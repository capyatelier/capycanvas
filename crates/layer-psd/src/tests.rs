use crate::{
    BakedLayerPixels, DocumentExtrasCounts, ImportReport, PsdExportOptions, PsdImportError,
    PsdImportLimits, ReportGroup, ReportKind, StyleKind, SubstitutedBlend, analyze_psd_export,
    export_psd_bytes, import_psd_bytes, import_psd_flattened_image, import_psd_source, sniff_psd,
};
use layer_core::{
    Attachment, BlendSpace, LayerBlend, MemoryBudget, OccurrenceContent, ResolutionUnit,
    authored::vector::{PaintEntry, ShapeKind},
    color::{ColorProfile, ColorReduction, RgbSpace, SampleDepth},
    raster::{RasterPlane, TILE_SIZE, TileKey},
};
use psd_format::{
    BlendMode, ChannelData, ColorMode, Compression, Descriptor, GroupSpec, Header, ImageData,
    ImageResource, LayerInfo, LayerMask, LayerRecord, LayerSpec, MaskData, MaskParameters,
    PixelData, PsdBuilder, PsdFile, Rect, ResolutionInfo, SectionType, Source, TaggedBlock,
    Version, VersionedDescriptor,
    annotations::{self, Text as AnnotationText},
    channel_resources::DisplayInfo,
    descriptor::{Id, UnicodeString, Value as DVal},
    guides,
    layer::{CHANNEL_TRANSPARENCY, CHANNEL_USER_MASK},
    path::{PathData, PathRecord, f64_to_fixed, selector},
    resources::ids as res_ids,
};
use std::sync::atomic::AtomicBool;

pub(crate) fn default_import(bytes: &[u8]) -> crate::PsdImportOutcome {
    import_psd_bytes(
        bytes,
        "test.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .expect("import should succeed")
}

fn rgb_desc(r: f64, g: f64, b: f64) -> Descriptor {
    Descriptor::new("RGBC")
        .with("Rd  ", DVal::Double(r))
        .with("Grn ", DVal::Double(g))
        .with("Bl  ", DVal::Double(b))
}

fn soco_block(r: f64, g: f64, b: f64) -> TaggedBlock {
    let desc = Descriptor::new("null").with("Clr ", DVal::Descriptor(rgb_desc(r, g, b)));
    TaggedBlock::new(*b"SoCo", VersionedDescriptor::new(desc).to_bytes())
}

fn make_rect_path(left: f64, top: f64, right: f64, bottom: f64, operation: i16) -> PathData {
    PathData {
        records: make_rect_records(left, top, right, bottom, operation, false),
    }
}

fn polygon_records(corners: &[(f64, f64)], operation: i16, fill_rule: u16) -> Vec<PathRecord> {
    let mut records = Vec::new();
    let mut len_data = [0u8; 24];
    len_data[0..2].copy_from_slice(&(corners.len() as u16).to_be_bytes());
    len_data[2..4].copy_from_slice(&(operation as u16).to_be_bytes());
    len_data[4..6].copy_from_slice(&fill_rule.to_be_bytes());
    records.push(PathRecord {
        selector: selector::CLOSED_LENGTH,
        data: len_data,
    });
    for &(x, y) in corners {
        let mut data = [0u8; 24];
        let xf = f64_to_fixed(x).to_be_bytes();
        let yf = f64_to_fixed(y).to_be_bytes();
        for k in 0..3 {
            data[k * 8..k * 8 + 4].copy_from_slice(&yf);
            data[k * 8 + 4..k * 8 + 8].copy_from_slice(&xf);
        }
        records.push(PathRecord {
            selector: selector::CLOSED_KNOT_UNLINKED,
            data,
        });
    }
    records
}

fn vmsk_block(path: &PathData, flags: u32) -> TaggedBlock {
    let mut data = Vec::new();
    data.extend_from_slice(&3u32.to_be_bytes());
    data.extend_from_slice(&flags.to_be_bytes());
    data.extend_from_slice(&path.to_bytes());
    TaggedBlock::new(*b"vmsk", data)
}

pub(crate) fn synthetic_cmyk_icc() -> Vec<u8> {
    let mut lut = Vec::new();
    lut.extend_from_slice(b"mft2");
    lut.extend_from_slice(&0u32.to_be_bytes());
    lut.push(4);
    lut.push(3);
    lut.push(2);
    lut.push(0);
    for v in [0x0001_0000i32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x0001_0000] {
        lut.extend_from_slice(&v.to_be_bytes());
    }
    lut.extend_from_slice(&2u16.to_be_bytes());
    lut.extend_from_slice(&2u16.to_be_bytes());
    for _ in 0..4 {
        lut.extend_from_slice(&0u16.to_be_bytes());
        lut.extend_from_slice(&u16::MAX.to_be_bytes());
    }
    for ci in 0..2 {
        for mi in 0..2 {
            for yi in 0..2 {
                for ki in 0..2 {
                    let c = f64::from(ci);
                    let m = f64::from(mi);
                    let y = f64::from(yi);
                    let k = f64::from(ki);
                    let r = (1.0 - c) * (1.0 - k);
                    let g = (1.0 - m) * (1.0 - k);
                    let b = (1.0 - y) * (1.0 - k);
                    let xyz = layer_core::color::rgb::apply(RgbSpace::Srgb.to_xyz(), [r, g, b]);
                    for &comp in &xyz {
                        let fixed = (comp * 32768.0).round().clamp(0.0, 65535.0) as u16;
                        lut.extend_from_slice(&fixed.to_be_bytes());
                    }
                }
            }
        }
    }
    for _ in 0..3 {
        lut.extend_from_slice(&0u16.to_be_bytes());
        lut.extend_from_slice(&u16::MAX.to_be_bytes());
    }

    let mut wtpt = Vec::new();
    wtpt.extend_from_slice(b"XYZ ");
    wtpt.extend_from_slice(&0u32.to_be_bytes());
    for v in [0.9642f64, 1.0, 0.8249] {
        let fixed = (v * 65536.0).round() as i32;
        wtpt.extend_from_slice(&fixed.to_be_bytes());
    }

    let mut desc = Vec::new();
    desc.extend_from_slice(b"desc");
    desc.extend_from_slice(&0u32.to_be_bytes());
    let name = b"Test CMYK\0";
    desc.extend_from_slice(&(name.len() as u32).to_be_bytes());
    desc.extend_from_slice(name);
    desc.extend_from_slice(&[0u8; 75]);

    let mut cprt = Vec::new();
    cprt.extend_from_slice(b"text");
    cprt.extend_from_slice(&0u32.to_be_bytes());
    cprt.extend_from_slice(b"Test\0");

    let tags: [([u8; 4], &[u8]); 4] = [
        (*b"desc", &desc),
        (*b"cprt", &cprt),
        (*b"wtpt", &wtpt),
        (*b"A2B0", &lut),
    ];

    let header_len = 128usize;
    let table_len = 4 + tags.len() * 12;
    let mut offset = header_len + table_len;
    let mut offsets = Vec::new();
    for (_, payload) in &tags {
        let aligned = (offset + 3) & !3;
        offsets.push((aligned, payload.len()));
        offset = aligned + payload.len();
    }
    let total_size = (offset + 3) & !3;

    let mut profile = vec![0u8; total_size];
    profile[0..4].copy_from_slice(&(total_size as u32).to_be_bytes());
    profile[8..12].copy_from_slice(&0x0210_0000u32.to_be_bytes());
    profile[12..16].copy_from_slice(b"prtr");
    profile[16..20].copy_from_slice(b"CMYK");
    profile[20..24].copy_from_slice(b"XYZ ");
    profile[36..40].copy_from_slice(b"acsp");
    for (i, v) in [0.9642f64, 1.0, 0.8249].into_iter().enumerate() {
        let fixed = (v * 65536.0).round() as i32;
        profile[68 + i * 4..72 + i * 4].copy_from_slice(&fixed.to_be_bytes());
    }
    profile[header_len..header_len + 4].copy_from_slice(&(tags.len() as u32).to_be_bytes());
    for (i, ((sig, payload), (off, len))) in tags.iter().zip(offsets).enumerate() {
        let entry = header_len + 4 + i * 12;
        profile[entry..entry + 4].copy_from_slice(sig);
        profile[entry + 4..entry + 8].copy_from_slice(&(off as u32).to_be_bytes());
        profile[entry + 8..entry + 12].copy_from_slice(&(len as u32).to_be_bytes());
        profile[off..off + len].copy_from_slice(payload);
    }
    profile
}

pub(crate) fn single_layer_file_with_blocks(
    width: u32,
    height: u32,
    name: &str,
    blocks: Vec<TaggedBlock>,
    with_pixels: bool,
) -> PsdFile {
    let mut rec = LayerRecord {
        name: name.as_bytes().to_vec(),
        blocks,
        ..LayerRecord::default()
    };
    rec.blocks.push(TaggedBlock::unicode_name(name));
    if with_pixels {
        let n = (width * height) as usize;
        rec.rect = Rect::from_xywh(0, 0, width, height);
        for id in [0i16, 1, 2, CHANNEL_TRANSPARENCY] {
            let data = vec![200u8; n];
            rec.channels.push(
                ChannelData::encode(id, Compression::Raw, &data, width as usize, height as usize, 8, Version::Psd)
                    .unwrap(),
            );
        }
    }
    let header = Header {
        version: Version::Psd,
        reserved: [0; 6],
        channels: 4,
        height,
        width,
        depth: 8,
        color_mode: ColorMode::Rgb,
    };
    let merged = vec![200u8; (width * height * 4) as usize];
    let image_data = ImageData::encode(Compression::Raw, &merged, &header).unwrap();
    PsdFile {
        header,
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: Some(LayerInfo {
            merged_alpha: true,
            layers: vec![rec],
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data,
        write_as_psb: false,
    }
}

#[test]
fn pixel_layers_groups_masks_clipping_and_off_canvas_are_clean() {
    let mut builder = PsdBuilder::new(8, 8);
    let mut base = LayerSpec::new("OffCanvasBase", -4, -3, 10, 10, PixelData::Rgba8(vec![120; 10 * 10 * 4]));
    base.blend_mode = BlendMode::Multiply;
    base.opacity = 204;
    base.mask = Some(psd_format::MaskSpec {
        rect: Rect::from_xywh(-2, -1, 4, 4),
        default_color: 0,
        data: vec![255; 16],
        disabled: false,
    });
    builder.push_layer(base);

    let mut clipped = LayerSpec::new("ClippedTop", 1, 2, 4, 4, PixelData::Rgba8(vec![255; 4 * 4 * 4]));
    clipped.clipping = true;
    clipped.blend_mode = BlendMode::LinearDodge;
    builder.push_layer(clipped);

    let mut group = GroupSpec::new("GroupPassThrough");
    group.blend_mode = BlendMode::PassThrough;
    group.opacity = 128;
    builder.begin_group(group);
    let mut child = LayerSpec::new("Inner", 0, 0, 2, 2, PixelData::Rgba8(vec![50; 16]));
    child.visible = false;
    builder.push_layer(child);
    builder.end_group().unwrap();

    builder.composite(PixelData::Rgba8(vec![255; 8 * 8 * 4]));
    let bytes = builder.to_bytes().unwrap();
    assert!(sniff_psd(&bytes));

    let outcome = default_import(&bytes);
    assert!(outcome.report.is_clean(), "unexpected items: {:?}", outcome.report);
    assert!(outcome.report.has_saved_composite);
    assert!(outcome.saved_composite.is_some());

    let doc = &outcome.document;
    assert_eq!(doc.composition().size, [8, 8]);
    assert_eq!(doc.composition().blend, BlendSpace::Perceptual);
    assert_eq!(doc.composition().color.space, RgbSpace::Srgb);
    assert_eq!(doc.composition().color.depth, SampleDepth::U8);

    let root = doc.artwork.stacks.get(doc.composition().result).unwrap();
    assert_eq!(root.entries.len(), 3);
    let group_occ = doc.artwork.occurrences.get(root.entries[0]).unwrap();
    assert_eq!(group_occ.name.as_ref(), "GroupPassThrough");
    assert_eq!(group_occ.blend, LayerBlend::PassThrough);

    let clipped_occ = doc.artwork.occurrences.get(root.entries[1]).unwrap();
    assert_eq!(clipped_occ.name.as_ref(), "ClippedTop");
    assert_eq!(clipped_occ.attachment, Attachment::Clip);
    assert_eq!(clipped_occ.blend, LayerBlend::Add);
    assert_eq!(clipped_occ.offset, [1, 2]);

    let base_occ = doc.artwork.occurrences.get(root.entries[2]).unwrap();
    assert_eq!(base_occ.name.as_ref(), "OffCanvasBase");
    assert_eq!(base_occ.offset, [-4, -3]);
    let mask = base_occ.mask.as_ref().unwrap();
    assert!(mask.linked);
    assert_eq!(mask.offset, [2, 2]);
    let OccurrenceContent::Paint(ph) = base_occ.content else {
        panic!("expected paint");
    };
    let paint = doc.artwork.paint.get(ph).unwrap();
    assert_eq!(paint.domain, [10, 10]);
}

#[test]
fn clipped_layers_on_a_base_that_blends_them_separately_are_reported() {
    let import_with_base_clbl = |clbl: Option<bool>| {
        let mut builder = PsdBuilder::new(4, 4);
        let mut base = LayerSpec::new("Base", 0, 0, 4, 4, PixelData::Rgba8(vec![120; 4 * 4 * 4]));
        base.blend_mode = BlendMode::Multiply;
        base.extra_blocks.extend(clbl.map(TaggedBlock::blend_clipped_as_group));
        builder.push_layer(base);
        for name in ["Shade", "Light"] {
            let mut clipped = LayerSpec::new(name, 0, 0, 4, 4, PixelData::Rgba8(vec![200; 4 * 4 * 4]));
            clipped.clipping = true;
            builder.push_layer(clipped);
        }
        let mut lone = LayerSpec::new("Lone", 0, 0, 4, 4, PixelData::Rgba8(vec![90; 4 * 4 * 4]));
        lone.extra_blocks.push(TaggedBlock::blend_clipped_as_group(false));
        builder.push_layer(lone);
        default_import(&builder.to_bytes().unwrap()).report
    };
    let report = import_with_base_clbl(Some(false));
    let rows: Vec<Option<&str>> = report
        .items
        .iter()
        .filter(|i| i.kind == ReportKind::ClippedLayersBlendedAsGroup)
        .map(|i| i.layer_name.as_deref())
        .collect();
    assert_eq!(rows, [Some("Base")], "{:?}", report.items);
    assert!(import_with_base_clbl(Some(true)).is_clean());
    assert!(import_with_base_clbl(None).is_clean());
}

#[test]
fn all_26_exact_blend_modes_and_2_substituted_modes_map_accurately() {
    let exact_modes = [
        (BlendMode::Normal, LayerBlend::Normal),
        (BlendMode::Darken, LayerBlend::Darken),
        (BlendMode::Multiply, LayerBlend::Multiply),
        (BlendMode::ColorBurn, LayerBlend::ColorBurn),
        (BlendMode::LinearBurn, LayerBlend::LinearBurn),
        (BlendMode::DarkerColor, LayerBlend::DarkerColor),
        (BlendMode::Lighten, LayerBlend::Lighten),
        (BlendMode::Screen, LayerBlend::Screen),
        (BlendMode::ColorDodge, LayerBlend::ColorDodge),
        (BlendMode::LinearDodge, LayerBlend::Add),
        (BlendMode::LighterColor, LayerBlend::LighterColor),
        (BlendMode::Overlay, LayerBlend::Overlay),
        (BlendMode::SoftLight, LayerBlend::SoftLight),
        (BlendMode::HardLight, LayerBlend::HardLight),
        (BlendMode::VividLight, LayerBlend::VividLight),
        (BlendMode::LinearLight, LayerBlend::LinearLight),
        (BlendMode::PinLight, LayerBlend::PinLight),
        (BlendMode::HardMix, LayerBlend::HardMix),
        (BlendMode::Difference, LayerBlend::Difference),
        (BlendMode::Exclusion, LayerBlend::Exclusion),
        (BlendMode::Subtract, LayerBlend::Subtract),
        (BlendMode::Divide, LayerBlend::Divide),
        (BlendMode::Hue, LayerBlend::Hue),
        (BlendMode::Saturation, LayerBlend::Saturation),
        (BlendMode::Color, LayerBlend::Color),
        (BlendMode::Luminosity, LayerBlend::Luminosity),
    ];

    let mut builder = PsdBuilder::new(2, 2);
    for (idx, &(psd_blend, _)) in exact_modes.iter().enumerate() {
        let mut spec = LayerSpec::new(
            format!("B{idx}"),
            0,
            0,
            2,
            2,
            PixelData::Rgba8(vec![128; 16]),
        );
        spec.blend_mode = psd_blend;
        builder.push_layer(spec);
    }
    builder.composite(PixelData::Rgba8(vec![128; 16]));
    let outcome = default_import(&builder.to_bytes().unwrap());
    assert!(outcome.report.is_clean());
    let root = outcome
        .document
        .artwork
        .stacks
        .get(outcome.document.composition().result)
        .unwrap();
    for (idx, &(_, expected)) in exact_modes.iter().enumerate() {
        let occ = outcome
            .document
            .artwork
            .occurrences
            .get(root.entries[exact_modes.len() - 1 - idx])
            .unwrap();
        assert_eq!(occ.blend, expected);
    }

    let mut sub_builder = PsdBuilder::new(2, 2);
    for (name, mode) in [
        ("D", BlendMode::Dissolve),
        ("UK", BlendMode::Unknown(*b"xxxx")),
    ] {
        let mut spec = LayerSpec::new(name, 0, 0, 2, 2, PixelData::Rgba8(vec![128; 16]));
        spec.blend_mode = mode;
        sub_builder.push_layer(spec);
    }
    sub_builder.composite(PixelData::Rgba8(vec![128; 16]));
    let sub_outcome = default_import(&sub_builder.to_bytes().unwrap());
    assert!(sub_outcome.report.has_not_imported());
    let kinds: Vec<_> = sub_outcome.report.items.iter().map(|i| &i.kind).collect();
    assert!(kinds.contains(&&ReportKind::BlendModeSubstituted {
        original: SubstitutedBlend::Dissolve
    }));
    assert!(kinds.contains(&&ReportKind::BlendModeSubstituted {
        original: SubstitutedBlend::Unknown
    }));
}

pub(crate) fn exif_software_block(software: &str) -> Vec<u8> {
    let text = [software.as_bytes(), b"\0"].concat();
    let mut exif = b"II*\0\x08\0\0\0\x01\0\x31\x01\x02\0".to_vec();
    exif.extend_from_slice(&(text.len() as u32).to_le_bytes());
    exif.extend_from_slice(&26u32.to_le_bytes());
    exif.extend_from_slice(&0u32.to_le_bytes());
    exif.extend_from_slice(&text);
    exif
}

#[test]
fn clipped_group_keeps_its_leading_clipped_children_independent() {
    let attachments = |group_clipped: bool| {
        let layer = |name: &str, clipping: bool| LayerSpec {
            clipping,
            ..LayerSpec::new(name, 0, 0, 2, 2, PixelData::Rgba8(vec![128; 16]))
        };
        let mut builder = PsdBuilder::new(2, 2);
        builder.push_layer(layer("Base", false));
        builder.begin_group(GroupSpec::new("Hair"));
        builder.push_layer(layer("Light", true));
        builder.push_layer(layer("Shadow", true));
        builder.push_layer(layer("Paint", false));
        builder.push_layer(layer("Shine", true));
        builder.end_group().unwrap();
        builder.push_layer(layer("Light", true));
        builder.push_layer(layer("Shadow", true));
        builder.composite(PixelData::Rgba8(vec![128; 16]));
        let mut file = builder.build().unwrap();
        for rec in &mut file.layer_info.as_mut().unwrap().layers {
            if rec.name == b"Hair" {
                rec.clipping = u8::from(group_clipped);
            }
        }
        let out = default_import(&file.to_bytes().unwrap());
        let dropped = out.report.items.iter().filter(|i| i.kind == ReportKind::ClippingDropped).count();
        let doc = &out.document.artwork;
        let stack = |handle| {
            doc.stacks.get(handle).unwrap().entries.iter().rev().map(|&h| doc.occurrences.get(h).unwrap()).collect::<Vec<_>>()
        };
        let root = stack(out.document.composition().result);
        let OccurrenceContent::Stack(group) = root[1].content else {
            panic!("expected the group second from the bottom");
        };
        let names = |occs: Vec<&layer_core::Occurrence>| occs.iter().map(|o| (o.name.to_string(), o.attachment)).collect::<Vec<_>>();
        (dropped, names(root), names(stack(group)))
    };
    let named = |entries: &[(&str, Attachment)]| entries.iter().map(|&(n, a)| (n.to_string(), a)).collect::<Vec<_>>();
    let root = named(&[("Base", Attachment::None), ("Hair", Attachment::Clip), ("Light", Attachment::Clip), ("Shadow", Attachment::Clip)]);
    let inside = [("Paint", Attachment::None), ("Shine", Attachment::Clip)];
    let (dropped, outer, children) = attachments(true);
    assert_eq!((dropped, outer), (0, root));
    assert_eq!(children, named(&[[("Light", Attachment::None), ("Shadow", Attachment::None)].as_slice(), &inside].concat()));
    let (dropped, _, children) = attachments(false);
    assert_eq!(dropped, 1);
    assert_eq!(children, named(&[[("Light", Attachment::None), ("Shadow", Attachment::Clip)].as_slice(), &inside].concat()));
}

#[test]
fn linear_dodge_is_add_glow_only_in_files_paint_tool_sai_saved_last() {
    let mut builder = PsdBuilder::new(2, 2);
    builder.begin_group(GroupSpec { blend_mode: BlendMode::LinearDodge, ..GroupSpec::new("Lights") });
    let mut light = LayerSpec::new("Light", 0, 0, 2, 2, PixelData::Rgba8(vec![128; 16]));
    light.blend_mode = BlendMode::LinearDodge;
    light.opacity = 128;
    builder.push_layer(light);
    builder.end_group().unwrap();
    builder.composite(PixelData::Rgba8(vec![128; 16]));
    let photoshop = PsdFile::from_bytes(&builder.to_bytes().unwrap()).unwrap();
    let mut sai = photoshop.clone();
    sai.resources.retain(|r| r.id != res_ids::VERSION_INFO);
    sai.resources.push(ImageResource::new(res_ids::EXIF, exif_software_block("PaintTool SAI 1.0")));
    let mut resaved = sai.clone();
    resaved.resources.push(psd_format::resources::version_info_resource(true));
    let mut other = photoshop.clone();
    other.resources.retain(|r| r.id != res_ids::VERSION_INFO);
    other.resources.push(ImageResource::new(res_ids::EXIF, exif_software_block("GIMP 2.10")));
    for (file, expected) in [(&photoshop, LayerBlend::Add), (&sai, LayerBlend::AddGlow), (&resaved, LayerBlend::Add), (&other, LayerBlend::Add)] {
        let outcome = default_import(&file.to_bytes().unwrap());
        assert!(outcome.report.is_clean());
        let mut blends: Vec<_> = outcome.document.artwork.occurrences.iter().map(|(_, _, o)| (o.name.to_string(), o.blend)).collect();
        blends.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(blends, [("Light".to_string(), expected), ("Lights".to_string(), expected)]);
    }
}

#[test]
fn dodges_with_transparency_shapes_off_import_as_glow_modes_with_fill_as_opacity_and_report_partial_opacity() {
    let mut builder = PsdBuilder::new(2, 2);
    for (name, blend_mode, opacity, fill) in
        [("Light", BlendMode::LinearDodge, 255, Some(128)), ("Spark", BlendMode::ColorDodge, 200, None)]
    {
        let mut layer = LayerSpec::new(name, 0, 0, 2, 2, PixelData::Rgba8(vec![128; 16]));
        layer.blend_mode = blend_mode;
        layer.opacity = opacity;
        layer.fill_opacity = fill;
        layer.extra_blocks.push(TaggedBlock::transparency_shapes(false));
        builder.push_layer(layer);
    }
    builder.composite(PixelData::Rgba8(vec![128; 16]));
    let outcome = default_import(&builder.to_bytes().unwrap());
    let items: Vec<_> = outcome.report.items.iter().map(|i| (&i.kind, i.layer_name.as_deref())).collect();
    assert_eq!(items, [(&ReportKind::FillOpacityCombined, Some("Spark"))]);
    let mut layers: Vec<_> =
        outcome.document.artwork.occurrences.iter().map(|(_, _, o)| (o.name.to_string(), o.blend, o.opacity)).collect();
    layers.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(layers, [
        ("Light".to_string(), LayerBlend::AddGlow, f32::from(128u8) / 255.0),
        ("Spark".to_string(), LayerBlend::GlowDodge, f32::from(200u8) / 255.0),
    ]);
}

#[test]
fn depths_16bit_full_range_gray_and_32bit_float_hdr_preserve_values() {
    let mut b16 = PsdBuilder::new(2, 1).depth(16);
    let px16 = vec![65535u16, 32768, 0, 65535, 1000, 2000, 3000, 65535];
    b16.push_layer(LayerSpec::new("L16", 0, 0, 2, 1, PixelData::Rgba16(px16.clone())));
    b16.composite(PixelData::Rgba16(px16));
    let out16 = default_import(&b16.to_bytes().unwrap());
    assert!(out16.report.is_clean());
    assert_eq!(out16.document.composition().color.depth, SampleDepth::U16);
    assert_eq!(out16.document.composition().blend, BlendSpace::Perceptual);
    let root = out16
        .document
        .artwork
        .stacks
        .get(out16.document.composition().result)
        .unwrap();
    let occ = out16.document.artwork.occurrences.get(root.entries[0]).unwrap();
    let OccurrenceContent::Paint(ph) = occ.content else {
        panic!("expected paint");
    };
    let data = out16.document.artwork.paint.get(ph).unwrap().raster.try_data().unwrap().unwrap();
    let tile = data
        .tiles
        .get(&TileKey {
            plane: RasterPlane::Color,
            coordinate: [0, 0],
        })
        .unwrap()
        .wait_backing()
        .unwrap()
        .decode_on_worker()
        .unwrap();
    assert_eq!(u16::from_le_bytes([tile[0], tile[1]]), 65535);
    assert_eq!(u16::from_le_bytes([tile[2], tile[3]]), 32768);
    assert_eq!(u16::from_le_bytes([tile[6], tile[7]]), 65535);

    let mut bgray = PsdBuilder::new(2, 1).color_mode(ColorMode::Grayscale).depth(16);
    bgray.push_layer(LayerSpec::new(
        "Gray16",
        0,
        0,
        2,
        1,
        PixelData::GrayA16(vec![50000, 65535, 10000, 32768]),
    ));
    bgray.composite(PixelData::GrayA16(vec![50000, 65535, 10000, 32768]));
    let out_gray = default_import(&bgray.to_bytes().unwrap());
    assert!(out_gray.report.is_clean());
    let g_root = out_gray
        .document
        .artwork
        .stacks
        .get(out_gray.document.composition().result)
        .unwrap();
    let g_occ = out_gray.document.artwork.occurrences.get(g_root.entries[0]).unwrap();
    let OccurrenceContent::Paint(g_ph) = g_occ.content else {
        panic!("expected paint");
    };
    assert_eq!(g_occ.color_reduction, Some(ColorReduction::Grayscale));
    let gray = out_gray.document.artwork.paint.get(g_ph).unwrap().raster.wait_data().unwrap();
    let tile = gray.tiles.values().next().unwrap().wait_backing().unwrap().decode_on_worker().unwrap();
    let samples: Vec<u16> = tile[..16].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    assert_eq!(samples, [50000, 50000, 50000, 65535, 10000, 10000, 10000, 32768]);

    let hdr_header = Header {
        version: Version::Psd,
        reserved: [0; 6],
        channels: 4,
        height: 1,
        width: 2,
        depth: 32,
        color_mode: ColorMode::Rgb,
    };
    let mut hdr_rec = LayerRecord {
        name: b"Hdr".to_vec(),
        rect: Rect::from_xywh(0, 0, 2, 1),
        blocks: vec![TaggedBlock::unicode_name("Hdr")],
        ..LayerRecord::default()
    };
    let planes32: [[f32; 2]; 4] = [[2.5, 0.0], [0.5, 4.0], [0.1, 0.0], [1.0, 0.5]];
    let mut merged32 = Vec::new();
    for (idx, plane) in planes32.iter().enumerate() {
        let bytes: Vec<u8> = plane.iter().flat_map(|v| v.to_be_bytes()).collect();
        merged32.extend_from_slice(&bytes);
        let ch_id = if idx == 3 { CHANNEL_TRANSPARENCY } else { idx as i16 };
        hdr_rec.channels.push(
            ChannelData::encode(ch_id, Compression::Raw, &bytes, 2, 1, 32, Version::Psd).unwrap(),
        );
    }
    let image_data = ImageData::encode(Compression::Raw, &merged32, &hdr_header).unwrap();
    let hdr_file = PsdFile {
        header: hdr_header,
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: Some(LayerInfo {
            merged_alpha: true,
            layers: vec![hdr_rec],
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::GlobalBlock {
            index: 0,
            signature: *b"8BIM",
            key: *b"Lr32",
            padding: None,
        },
        global_layer_mask: Some(psd_format::GlobalLayerMask::photoshop_default()),
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data,
        write_as_psb: false,
    };
    let out32 = default_import(&hdr_file.to_bytes().unwrap());
    assert!(out32.report.is_clean());
    assert_eq!(out32.document.composition().color.depth, SampleDepth::F32);
    assert_eq!(out32.document.composition().blend, BlendSpace::Linear);
}

#[test]
fn builtin_icc_profiles_match_cleanly_while_cmyk_lab_and_custom_convert_or_refuse() {
    for space in RgbSpace::ALL {
        let icc = layer_color::profile_bytes(&ColorProfile::Builtin(space)).unwrap();
        let mut b = PsdBuilder::new(2, 2).icc_profile(icc);
        b.push_layer(LayerSpec::new("L", 0, 0, 2, 2, PixelData::Rgba8(vec![180; 16])));
        b.composite(PixelData::Rgba8(vec![180; 16]));
        let outcome = default_import(&b.to_bytes().unwrap());
        assert!(outcome.report.is_clean(), "{space:?}: {:?}", outcome.report);
        assert_eq!(outcome.document.composition().color.space, space);
    }

    let mut cmyk_untagged = PsdBuilder::new(2, 2).color_mode(ColorMode::Cmyk);
    cmyk_untagged.push_layer(LayerSpec::new(
        "C",
        0,
        0,
        2,
        2,
        PixelData::Cmyka8([0, 0, 0, 0, 255].repeat(4)),
    ));
    cmyk_untagged.composite(PixelData::Cmyka8([0, 0, 0, 0, 255].repeat(4)));
    let out_untagged = default_import(&cmyk_untagged.to_bytes().unwrap());
    assert_eq!(out_untagged.document.composition().color.space, RgbSpace::ProPhoto);
    assert_eq!(out_untagged.document.composition().color.depth, SampleDepth::U16);
    assert!(out_untagged.report.items.iter().any(|i| {
        i.kind == ReportKind::AssumedColorConverted {
            from: layer_color::DEFAULT_CMYK_PROFILE_NAME.into(),
            to: RgbSpace::ProPhoto.name().into(),
        }
    }));
    assert!(!out_untagged.report.items.iter().any(|i| matches!(i.kind, ReportKind::ColorConverted { .. })));

    let mut cmyk_empty_icc = PsdBuilder::new(2, 2)
        .color_mode(ColorMode::Cmyk)
        .icc_profile(Vec::new());
    cmyk_empty_icc.push_layer(LayerSpec::new(
        "C",
        0,
        0,
        2,
        2,
        PixelData::Cmyka8([0, 200, 200, 0, 255].repeat(4)),
    ));
    cmyk_empty_icc.composite(PixelData::Cmyka8([0, 200, 200, 0, 255].repeat(4)));
    let out_empty = default_import(&cmyk_empty_icc.to_bytes().unwrap());
    assert!(out_empty.report.items.iter().any(|i| {
        i.kind == ReportKind::AssumedColorConverted {
            from: layer_color::DEFAULT_CMYK_PROFILE_NAME.into(),
            to: RgbSpace::ProPhoto.name().into(),
        }
    }));

    let mut cmyk_psb = PsdBuilder::new(2, 2)
        .version(Version::Psb)
        .color_mode(ColorMode::Cmyk)
        .depth(16);
    cmyk_psb.push_layer(LayerSpec::new(
        "C16",
        0,
        0,
        2,
        2,
        PixelData::Cmyka16([0, 65535, 65535, 0, 65535].repeat(4)),
    ));
    cmyk_psb.composite(PixelData::Cmyka16([0, 65535, 65535, 0, 65535].repeat(4)));
    let out_psb = default_import(&cmyk_psb.to_bytes().unwrap());
    assert_eq!(out_psb.document.composition().color.space, RgbSpace::ProPhoto);
    assert_eq!(out_psb.document.composition().color.depth, SampleDepth::U16);
    assert!(out_psb.report.items.iter().any(|i| matches!(i.kind, ReportKind::AssumedColorConverted { .. })));

    let mut cmyk_corrupt = PsdBuilder::new(2, 2)
        .color_mode(ColorMode::Cmyk)
        .icc_profile(b"not a valid icc".to_vec());
    cmyk_corrupt.push_layer(LayerSpec::new("C", 0, 0, 2, 2, PixelData::Cmyka8([0, 0, 0, 0, 255].repeat(4))));
    assert!(matches!(
        import_psd_bytes(&cmyk_corrupt.to_bytes().unwrap(), "bad.psd", &PsdImportLimits::default(), &AtomicBool::new(false)),
        Err(PsdImportError::UnsupportedColorProfile(_))
    ));

    let srgb_icc = layer_color::profile_bytes(&layer_core::color::ColorProfile::Builtin(RgbSpace::Srgb)).unwrap();
    let mut cmyk_rgb_icc = PsdBuilder::new(2, 2)
        .color_mode(ColorMode::Cmyk)
        .icc_profile(srgb_icc);
    cmyk_rgb_icc.push_layer(LayerSpec::new("C", 0, 0, 2, 2, PixelData::Cmyka8([0, 0, 0, 0, 255].repeat(4))));
    assert!(matches!(
        import_psd_bytes(&cmyk_rgb_icc.to_bytes().unwrap(), "wrong.psd", &PsdImportLimits::default(), &AtomicBool::new(false)),
        Err(PsdImportError::UnsupportedColorProfile(_))
    ));

    for bad_depth in [1u16, 32] {
        let header = Header::new(Version::Psd, 2, 2, 4, bad_depth, ColorMode::Cmyk);
        assert!(matches!(
            crate::color::PsdColorPlan::from_header_and_icc(&header, None),
            Err(PsdImportError::UnsupportedDepth(d)) if d == bad_depth
        ));
    }

    for (mode, channels, expect_close_match) in [
        (ColorMode::Rgb, 3u16, false),
        (ColorMode::Grayscale, 1, false),
        (ColorMode::Cmyk, 4, true),
        (ColorMode::Lab, 3, true),
    ] {
        let mut file = single_layer_file_with_blocks(2, 2, "Invert", vec![TaggedBlock::new(*b"nvrt", Vec::new())], false);
        file.header.color_mode = mode;
        file.header.channels = channels;
        file.image_data = ImageData::encode(
            Compression::Raw,
            &vec![128u8; 4 * usize::from(channels)],
            &file.header,
        )
        .unwrap();
        let out = default_import(&file.to_bytes().unwrap());
        let has_close_match = out.report.items.iter().any(|i| i.kind == ReportKind::CloseMatchInvert);
        assert_eq!(has_close_match, expect_close_match, "mode={mode:?}");
    }

    let mut cmyk_tagged = PsdBuilder::new(2, 2)
        .color_mode(ColorMode::Cmyk)
        .icc_profile(synthetic_cmyk_icc());
    cmyk_tagged.push_layer(LayerSpec::new(
        "C",
        0,
        0,
        2,
        2,
        PixelData::Cmyka8([0, 0, 0, 0, 255].repeat(4)),
    ));
    cmyk_tagged.composite(PixelData::Cmyka8([0, 0, 0, 0, 255].repeat(4)));
    let out_cmyk = default_import(&cmyk_tagged.to_bytes().unwrap());
    assert_eq!(out_cmyk.document.composition().color.space, RgbSpace::ProPhoto);
    assert!(
        out_cmyk
            .report
            .items
            .iter()
            .any(|i| matches!(i.kind, ReportKind::ColorConverted { .. }))
    );

    let lab_header = Header {
        version: Version::Psd,
        reserved: [0; 6],
        channels: 3,
        height: 2,
        width: 2,
        depth: 16,
        color_mode: ColorMode::Lab,
    };
    let mut lab_merged = Vec::new();
    for val in [32768u16, 32768, 32768, 32768, 32768, 32768, 32768, 32768, 32768, 32768, 32768, 32768] {
        lab_merged.extend_from_slice(&val.to_be_bytes());
    }
    let lab_image = ImageData::encode(Compression::Raw, &lab_merged, &lab_header).unwrap();
    let lab_file = PsdFile {
        header: lab_header,
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: None,
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: lab_image,
        write_as_psb: false,
    };
    let out_lab = default_import(&lab_file.to_bytes().unwrap());
    assert_eq!(out_lab.document.composition().color.space, RgbSpace::ProPhoto);
    assert_eq!(out_lab.document.composition().color.depth, SampleDepth::U16);
    assert!(
        out_lab
            .report
            .items
            .iter()
            .any(|i| matches!(i.kind, ReportKind::ColorConverted { ref from, .. } if from == "Lab"))
    );

    let mut bad_icc = PsdBuilder::new(2, 2).icc_profile(vec![1, 2, 3, 4, 5]);
    bad_icc.push_layer(LayerSpec::new("L", 0, 0, 2, 2, PixelData::Rgba8(vec![100; 16])));
    bad_icc.composite(PixelData::Rgba8(vec![100; 16]));
    let icc_err = import_psd_bytes(
        &bad_icc.to_bytes().unwrap(),
        "bad.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(icc_err, PsdImportError::UnsupportedColorProfile(_)));
}

#[test]
fn all_16_adjustments_and_fills_map_with_expected_report_kinds() {
    let mut curv_data = vec![0u8, 0, 4];
    curv_data.extend_from_slice(&1u32.to_be_bytes());
    curv_data.extend_from_slice(&0u16.to_be_bytes());
    curv_data.extend_from_slice(&3u16.to_be_bytes());
    for (y, x) in [(0u16, 0u16), (160, 128), (255, 255)] {
        curv_data.extend_from_slice(&y.to_be_bytes());
        curv_data.extend_from_slice(&x.to_be_bytes());
    }

    let cged_modern = VersionedDescriptor::new(
        Descriptor::new("null")
            .with("Brgh", DVal::Integer(20))
            .with("Cntr", DVal::Integer(15))
            .with("useLegacy", DVal::Boolean(false)),
    )
    .to_bytes();

    let cged_extended = VersionedDescriptor::new(
        Descriptor::new("null")
            .with("Cntr", DVal::Integer(10))
            .with("unknownLightKey", DVal::Double(0.5)),
    )
    .to_bytes();

    let cged_named_class = VersionedDescriptor::new(Descriptor::new("BrgC").with("Brgh", DVal::Integer(20)).with("Cntr", DVal::Integer(15))).to_bytes();
    let cged_unrelated_class = VersionedDescriptor::new(Descriptor::new("other").with("Brgh", DVal::Integer(20)).with("Cntr", DVal::Integer(15))).to_bytes();

    let vib_data = VersionedDescriptor::new(
        Descriptor::new("null")
            .with("vibrance", DVal::Integer(35))
            .with("Strt", DVal::Integer(-10)),
    )
    .to_bytes();

    let mut blnc_data = Vec::new();
    for v in [10i16, -5, 2, 0, 15, -10, -4, 6, 8] {
        blnc_data.extend_from_slice(&v.to_be_bytes());
    }
    blnc_data.push(1);

    let blwh_data = VersionedDescriptor::new(
        Descriptor::new("null")
            .with("Rd  ", DVal::Integer(50))
            .with("Yllw", DVal::Integer(70))
            .with("Grn ", DVal::Integer(40))
            .with("Cyn ", DVal::Integer(60))
            .with("Bl  ", DVal::Integer(20))
            .with("Mgnt", DVal::Integer(80))
            .with("useTint", DVal::Boolean(true))
            .with("tintColor", DVal::Descriptor(rgb_desc(225.0, 211.0, 179.0))),
    )
    .to_bytes();
    let blwh_untinted = VersionedDescriptor::new(
        Descriptor::new("null")
            .with("Rd  ", DVal::Integer(50))
            .with("useTint", DVal::Boolean(false)),
    )
    .to_bytes();

    let mut phfl_data = vec![0, 3];
    for v in [15548i32, 12029, 0] {
        phfl_data.extend_from_slice(&v.to_be_bytes());
    }
    phfl_data.extend_from_slice(&25u32.to_be_bytes());
    phfl_data.push(1);

    let mut mixr_data = vec![0, 1, 0, 1];
    for v in [40i16, 40, 20, 0, 5] {
        mixr_data.extend_from_slice(&v.to_be_bytes());
    }
    mixr_data.resize(44, 0);

    let cube = b"TITLE \"Warm\"\nLUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
    let mut clrl_data = vec![0, 1];
    clrl_data.extend_from_slice(
        &VersionedDescriptor::new(
            Descriptor::new("colorLookup")
                .with("LUT3DFileName", DVal::Text(UnicodeString::new("Warm.cube")))
                .with(
                    "LUTFormat",
                    DVal::Enumerated {
                        type_id: Id::new("LUTFormatType"),
                        value: Id::new("LUTFormatCUBE"),
                    },
                )
                .with("LUT3DFileData", DVal::RawData(cube.to_vec())),
        )
        .to_bytes(),
    );

    let mut grdm_data = vec![0, 1, 0, 0];
    grdm_data.extend_from_slice(&0u32.to_be_bytes());
    grdm_data.extend_from_slice(&2u16.to_be_bytes());
    for (loc, c) in [(0u32, 0u16), (4096, 65535)] {
        grdm_data.extend_from_slice(&loc.to_be_bytes());
        grdm_data.extend_from_slice(&50u32.to_be_bytes());
        grdm_data.extend_from_slice(&0u16.to_be_bytes());
        grdm_data.extend_from_slice(&c.to_be_bytes());
        grdm_data.extend_from_slice(&c.to_be_bytes());
        grdm_data.extend_from_slice(&c.to_be_bytes());
        grdm_data.extend_from_slice(&0u16.to_be_bytes());
        grdm_data.extend_from_slice(&0u16.to_be_bytes());
    }
    grdm_data.extend_from_slice(&0u16.to_be_bytes());

    let mut selc_data = vec![0, 1, 0, 1];
    selc_data.resize(84, 0);
    selc_data[12..14].copy_from_slice(&25i16.to_be_bytes());

    let grad_desc = Descriptor::new("Grdn")
        .with(
            "GrdF",
            DVal::Enumerated {
                type_id: Id::new("GrdF"),
                value: Id::new("CstS"),
            },
        )
        .with("Intr", DVal::Double(4096.0))
        .with(
            "Clrs",
            DVal::List(vec![
                DVal::Descriptor(
                    Descriptor::new("Clrt")
                        .with("Lctn", DVal::Integer(0))
                        .with("Mdpn", DVal::Integer(50))
                        .with("Clr ", DVal::Descriptor(rgb_desc(255.0, 0.0, 0.0))),
                ),
                DVal::Descriptor(
                    Descriptor::new("Clrt")
                        .with("Lctn", DVal::Integer(4096))
                        .with("Mdpn", DVal::Integer(50))
                        .with("Clr ", DVal::Descriptor(rgb_desc(0.0, 0.0, 255.0))),
                ),
            ]),
        )
        .with("Trns", DVal::List(Vec::new()));

    let gdfl_linear = VersionedDescriptor::new(
        Descriptor::new("null")
            .with(
                "Type",
                DVal::Enumerated {
                    type_id: Id::new("GrdT"),
                    value: Id::new("Lnr "),
                },
            )
            .with(
                "Angl",
                DVal::UnitFloat {
                    unit: *b"#Ang",
                    value: 45.0,
                },
            )
            .with(
                "Scl ",
                DVal::UnitFloat {
                    unit: *b"#Prc",
                    value: 100.0,
                },
            )
            .with("Grad", DVal::Descriptor(grad_desc.clone())),
    )
    .to_bytes();

    let gdfl_angle = VersionedDescriptor::new(
        Descriptor::new("null")
            .with(
                "Type",
                DVal::Enumerated {
                    type_id: Id::new("GrdT"),
                    value: Id::new("Angl"),
                },
            )
            .with("Grad", DVal::Descriptor(grad_desc)),
    )
    .to_bytes();

    type AdjCase<'a> = (&'a str, TaggedBlock, Option<&'a str>, Option<ReportKind>, bool);
    let cases: Vec<AdjCase<'_>> = vec![
        ("Levels", psd_format::adjust::levels_block(10, 240, 0, 255, 110), Some("levels"), None, false),
        ("Curves", TaggedBlock::new(*b"curv", curv_data), Some("curves"), Some(ReportKind::CloseMatchCurves), false),
        ("BCModern", TaggedBlock::new(*b"CgEd", cged_modern), Some("brightness_contrast"), Some(ReportKind::CloseMatchBrightnessContrast), false),
        ("BCLegacy", psd_format::adjust::brightness_contrast_block(10, 5), Some("brightness_contrast"), Some(ReportKind::CloseMatchLegacyBrightnessContrast), false),
        ("BCExtended", TaggedBlock::new(*b"CgEd", cged_extended), None, Some(ReportKind::UnsupportedAdjustment { key: "CgEd".into() }), false),
        ("BCNamedClass", TaggedBlock::new(*b"CgEd", cged_named_class), Some("brightness_contrast"), Some(ReportKind::CloseMatchBrightnessContrast), false),
        ("BCUnrelatedClass", TaggedBlock::new(*b"CgEd", cged_unrelated_class), None, Some(ReportKind::UnsupportedAdjustment { key: "CgEd".into() }), false),
        ("Exposure", psd_format::adjust::exposure_block(1.0, 0.05, 1.2), Some("exposure"), Some(ReportKind::CloseMatchExposure), false),
        ("ExposureNeutral", psd_format::adjust::exposure_block(0.0, 0.0, 1.0), Some("exposure"), None, false),
        ("Vibrance", TaggedBlock::new(*b"vibA", vib_data), Some("vibrance"), Some(ReportKind::CloseMatchVibrance), false),
        ("HueSat", psd_format::adjust::hue_saturation_block(15, 20, -5), Some("hue_saturation"), Some(ReportKind::CloseMatchHueSaturation), false),
        ("ColorBalance", TaggedBlock::new(*b"blnc", blnc_data), Some("color_balance"), Some(ReportKind::CloseMatchColorBalance), false),
        ("BlackWhite", TaggedBlock::new(*b"blwh", blwh_data), Some("black_white"), Some(ReportKind::CloseMatchBlackWhite), false),
        ("BlackWhiteUntinted", TaggedBlock::new(*b"blwh", blwh_untinted), Some("black_white"), None, false),
        ("PhotoFilter", TaggedBlock::new(*b"phfl", phfl_data), Some("photo_filter"), Some(ReportKind::CloseMatchPhotoFilter), false),
        ("ChannelMixer", TaggedBlock::new(*b"mixr", mixr_data), Some("channel_mixer"), None, false),
        ("ColorLookup", TaggedBlock::new(*b"clrL", clrl_data), Some("color_lookup"), None, false),
        ("Invert", TaggedBlock::new(*b"nvrt", Vec::new()), Some("invert"), None, false),
        ("Posterize", TaggedBlock::new(*b"post", 4u16.to_be_bytes().to_vec()), Some("posterize"), Some(ReportKind::CloseMatchPosterize), false),
        ("Threshold", TaggedBlock::new(*b"thrs", 128u16.to_be_bytes().to_vec()), Some("threshold"), Some(ReportKind::CloseMatchThreshold), false),
        ("GradientMap", TaggedBlock::new(*b"grdm", grdm_data), Some("gradient_map"), Some(ReportKind::CloseMatchGradientMap), false),
        ("SelectiveColor", TaggedBlock::new(*b"selc", selc_data), Some("selective_color"), Some(ReportKind::CloseMatchSelectiveColor), false),
        ("SolidColor", soco_block(255.0, 128.0, 0.0), Some("solid_color"), None, false),
        ("GradientLinear", TaggedBlock::new(*b"GdFl", gdfl_linear), Some("gradient_fill"), None, false),
        ("GradientAngle", TaggedBlock::new(*b"GdFl", gdfl_angle), None, Some(ReportKind::GradientFillAsPixels), true),
        ("PatternPixels", TaggedBlock::new(*b"PtFl", Vec::new()), None, Some(ReportKind::PatternFillAsPixels), true),
        ("PatternNoPixels", TaggedBlock::new(*b"PtFl", Vec::new()), None, Some(ReportKind::UnsupportedFillWithoutPixels { key: "PtFl".into() }), false),
    ];

    for (name, block, expected_effect, expected_report, with_pixels) in cases {
        let file = single_layer_file_with_blocks(4, 4, name, vec![block], with_pixels);
        let outcome = default_import(&file.to_bytes().unwrap());
        if let Some(effect_id) = expected_effect {
            let root = outcome
                .document
                .artwork
                .stacks
                .get(outcome.document.composition().result)
                .unwrap();
            assert_eq!(root.entries.len(), 1, "{name}");
            let occ = outcome.document.artwork.occurrences.get(root.entries[0]).unwrap();
            let OccurrenceContent::Effect(eh) = occ.content else {
                panic!("{name}: expected effect");
            };
            let eff = outcome.document.artwork.effects.get(eh).unwrap();
            assert_eq!(eff.program.id.as_ref(), effect_id, "{name}");
        }
        if let Some(kind) = expected_report {
            assert!(
                outcome.report.items.iter().any(|i| i.kind == kind),
                "{name}: expected {kind:?}, got {:?}",
                outcome.report.items
            );
        } else {
            assert!(
                outcome.report.is_clean(),
                "{name}: expected clean, got {:?}",
                outcome.report.items
            );
        }
    }
}

#[test]
fn adjustment_presets_stored_in_cged_keep_their_adjustment_through_export() {
    let preset = |file_name: &str| {
        let desc = Descriptor::new("null")
            .with("Vrsn", DVal::Integer(1))
            .with("presetKind", DVal::Integer(1))
            .with("presetFileName", DVal::Text(UnicodeString::new(file_name)));
        TaggedBlock::new(*b"CgEd", VersionedDescriptor::new(desc).to_bytes())
    };
    let cases = [
        ("Exposure 1", psd_format::adjust::exposure_block(-2.0, 0.0, 1.0), "Minus 2.0", "exposure", "exposure", -2.0),
        ("Hue/Saturation 1", psd_format::adjust::hue_saturation_block(15, 20, -5), "Old Style", "hue_saturation", "hue", 15.0),
    ];
    for (name, block, preset_name, effect_id, key, value) in cases {
        let file = single_layer_file_with_blocks(4, 4, name, vec![block, preset(preset_name)], false);
        let imported = default_import(&file.to_bytes().unwrap());
        for outcome in [&imported, &export_and_reimport(&imported)] {
            let occ = single_root_occurrence(outcome);
            let OccurrenceContent::Effect(eh) = occ.content else {
                panic!("{name}: expected an adjustment");
            };
            let eff = outcome.document.artwork.effects.get(eh).unwrap();
            assert_eq!(eff.program.id.as_ref(), effect_id, "{name}");
            assert_eq!(
                effect_param(eff, key),
                Some(&layer_core::EffectValue::Number(value)),
                "{name}"
            );
        }
    }
}

#[test]
fn rgb_channel_mixer_ignores_the_black_ink_row_and_column() {
    let check = |monochrome: bool, rows: &[[i16; 5]], expected: &[(&str, f32)]| {
        let mut data = [1u16, u16::from(monochrome)].iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<_>>();
        data.extend(rows.iter().flatten().flat_map(|v| v.to_be_bytes()));
        let file = single_layer_file_with_blocks(4, 4, "Channel Mixer 1", vec![TaggedBlock::new(*b"mixr", data)], false);
        let imported = default_import(&file.to_bytes().unwrap());
        assert!(imported.report.is_clean(), "{:?}", imported.report.items);
        for outcome in [&imported, &export_and_reimport(&imported)] {
            let OccurrenceContent::Effect(eh) = single_root_occurrence(outcome).content else {
                panic!("expected a channel mixer");
            };
            let eff = outcome.document.artwork.effects.get(eh).unwrap();
            assert_eq!(eff.program.id.as_ref(), "channel_mixer");
            assert_eq!(effect_param(eff, "monochrome"), Some(&layer_core::EffectValue::Toggle(monochrome)));
            for &(key, value) in expected {
                assert_eq!(effect_param(eff, key), Some(&layer_core::EffectValue::Number(value)), "{key}");
            }
        }
    };
    check(
        false,
        &[[80, 10, 0, 20, 5], [0, 100, 0, 0, 0], [0, -6, 90, 0, 0], [0, 0, 0, 100, 0]],
        &[("red_red", 80.0), ("red_green", 10.0), ("red_constant", 5.0), ("blue_green", -6.0), ("blue_blue", 90.0)],
    );
    check(true, &[[45, 25, 30, 0, 3]], &[("gray_red", 45.0), ("gray_green", 25.0), ("gray_blue", 30.0), ("gray_constant", 3.0)]);
}

#[test]
fn color_lookup_without_a_table_stays_a_color_lookup_through_export() {
    let clrl = |desc: Descriptor| {
        let mut data = 1u16.to_be_bytes().to_vec();
        data.extend_from_slice(&VersionedDescriptor::new(desc).to_bytes());
        TaggedBlock::new(*b"clrL", data)
    };
    let file = single_layer_file_with_blocks(4, 4, "Color Lookup 1", vec![clrl(Descriptor::new("null"))], false);
    let imported = default_import(&file.to_bytes().unwrap());
    assert!(imported.report.is_clean(), "{:?}", imported.report.items);
    for outcome in [&imported, &export_and_reimport(&imported)] {
        let OccurrenceContent::Effect(eh) = single_root_occurrence(outcome).content else {
            panic!("expected a color lookup");
        };
        let eff = outcome.document.artwork.effects.get(eh).unwrap();
        assert_eq!(eff.program.id.as_ref(), "color_lookup");
        assert_eq!(effect_param(eff, "resource"), Some(&layer_core::EffectValue::Lut3d(None)));
    }

    let named_only = Descriptor::new("colorLookup").with("LUT3DFileName", DVal::Text(UnicodeString::new("Matrix.cube")));
    let file = single_layer_file_with_blocks(4, 4, "Color Lookup 2", vec![clrl(named_only)], false);
    let outcome = default_import(&file.to_bytes().unwrap());
    assert_eq!(
        outcome.report.items.iter().map(|i| &i.kind).collect::<Vec<_>>(),
        [&ReportKind::UnsupportedAdjustment { key: "clrL".into() }]
    );
}

#[test]
fn legacy_brightness_contrast_beside_an_unrelated_cged_descriptor_imports() {
    let unrelated = VersionedDescriptor::new(Descriptor::new("other").with("Brgh", DVal::Integer(37))).to_bytes();
    let blocks = vec![psd_format::adjust::brightness_contrast_block(10, -5), TaggedBlock::new(*b"CgEd", unrelated)];
    let file = single_layer_file_with_blocks(4, 4, "Brightness/Contrast 1", blocks, false);
    let outcome = default_import(&file.to_bytes().unwrap());
    assert_eq!(
        outcome.report.items.iter().map(|i| &i.kind).collect::<Vec<_>>(),
        [&ReportKind::CloseMatchLegacyBrightnessContrast]
    );
    let OccurrenceContent::Effect(eh) = single_root_occurrence(&outcome).content else {
        panic!("expected brightness and contrast");
    };
    let eff = outcome.document.artwork.effects.get(eh).unwrap();
    assert_eq!(eff.program.id.as_ref(), "brightness_contrast");
    assert_eq!(effect_param(eff, "brightness"), Some(&layer_core::EffectValue::Number(10.0)));
    assert_eq!(effect_param(eff, "contrast"), Some(&layer_core::EffectValue::Number(-5.0)));
}

#[test]
fn clipped_adjustment_fill_base_and_passthrough_isolation_produce_valid_groups() {
    let mut base = LayerRecord {
        name: b"Base".to_vec(),
        rect: Rect::from_xywh(0, 0, 4, 4),
        blend_mode: BlendMode::Multiply,
        opacity: 200,
        blocks: vec![TaggedBlock::unicode_name("Base")],
        ..LayerRecord::default()
    };
    for id in [0i16, 1, 2, CHANNEL_TRANSPARENCY] {
        base.channels.push(
            ChannelData::encode(id, Compression::Raw, &[200u8; 16], 4, 4, 8, Version::Psd)
                .unwrap(),
        );
    }

    let mut clipped_paint = LayerRecord {
        name: b"Clipped1".to_vec(),
        rect: Rect::from_xywh(0, 0, 4, 4),
        clipping: 1,
        blocks: vec![TaggedBlock::unicode_name("Clipped1")],
        ..LayerRecord::default()
    };
    for id in [0i16, 1, 2, CHANNEL_TRANSPARENCY] {
        clipped_paint.channels.push(
            ChannelData::encode(id, Compression::Raw, &[100u8; 16], 4, 4, 8, Version::Psd)
                .unwrap(),
        );
    }

    let clipped_adj = LayerRecord {
        name: b"ClippedInvert".to_vec(),
        clipping: 1,
        blocks: vec![
            TaggedBlock::unicode_name("ClippedInvert"),
            TaggedBlock::new(*b"nvrt", Vec::new()),
        ],
        ..LayerRecord::default()
    };

    let mut later_clipped = LayerRecord {
        name: b"LaterClipped".to_vec(),
        rect: Rect::from_xywh(0, 0, 4, 4),
        clipping: 1,
        blocks: vec![TaggedBlock::unicode_name("LaterClipped")],
        ..LayerRecord::default()
    };
    for id in [0i16, 1, 2, CHANNEL_TRANSPARENCY] {
        later_clipped.channels.push(
            ChannelData::encode(id, Compression::Raw, &[150u8; 16], 4, 4, 8, Version::Psd)
                .unwrap(),
        );
    }

    let fill_base = LayerRecord {
        name: b"FillBase".to_vec(),
        blocks: vec![
            TaggedBlock::unicode_name("FillBase"),
            soco_block(255.0, 0.0, 0.0),
        ],
        ..LayerRecord::default()
    };
    let mut clipped_to_fill = LayerRecord {
        name: b"OnFill".to_vec(),
        rect: Rect::from_xywh(0, 0, 4, 4),
        clipping: 1,
        blocks: vec![TaggedBlock::unicode_name("OnFill")],
        ..LayerRecord::default()
    };
    for id in [0i16, 1, 2, CHANNEL_TRANSPARENCY] {
        clipped_to_fill.channels.push(
            ChannelData::encode(id, Compression::Raw, &[255u8; 16], 4, 4, 8, Version::Psd)
                .unwrap(),
        );
    }

    let pt_end = LayerRecord {
        name: b"</Layer group>".to_vec(),
        blocks: vec![TaggedBlock::section_divider(
            SectionType::BoundingDivider,
            None,
            None,
        )],
        ..LayerRecord::default()
    };
    let pt_start = LayerRecord {
        name: b"PTGroup".to_vec(),
        blocks: vec![
            TaggedBlock::unicode_name("PTGroup"),
            TaggedBlock::section_divider(SectionType::OpenFolder, Some(BlendMode::PassThrough), None),
            TaggedBlock::fill_opacity(128),
        ],
        ..LayerRecord::default()
    };

    let header = Header {
        version: Version::Psd,
        reserved: [0; 6],
        channels: 4,
        height: 4,
        width: 4,
        depth: 8,
        color_mode: ColorMode::Rgb,
    };
    let image_data = ImageData::encode(Compression::Raw, &[255u8; 64], &header).unwrap();
    let file = PsdFile {
        header,
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: Some(LayerInfo {
            merged_alpha: true,
            layers: vec![
                base,
                clipped_paint,
                clipped_adj,
                later_clipped,
                fill_base,
                clipped_to_fill,
                pt_end,
                pt_start,
            ],
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data,
        write_as_psb: false,
    };

    let outcome = default_import(&file.to_bytes().unwrap());
    let kinds: Vec<_> = outcome.report.items.iter().map(|i| &i.kind).collect();
    assert!(kinds.contains(&&ReportKind::ClippedAdjustmentGrouped));
    assert!(kinds.contains(&&ReportKind::FillBaseGrouped));
    assert!(kinds.contains(&&ReportKind::PassThroughIsolated));
    assert!(kinds.contains(&&ReportKind::FillOpacityCombined));
}

#[test]
fn styles_blending_flags_and_fill_opacity_special_modes_are_reported() {
    let enabled_sub = || {
        DVal::Descriptor(
            Descriptor::new("null")
                .with("enab", DVal::Boolean(true))
                .with("present", DVal::Boolean(true)),
        )
    };
    let lfx_desc = Descriptor::new("null")
        .with("masterFXSwitch", DVal::Boolean(true))
        .with("DrSh", enabled_sub())
        .with("IrSh", enabled_sub())
        .with("OrGl", enabled_sub())
        .with("IrGl", enabled_sub())
        .with("ebbl", enabled_sub())
        .with("ChFX", enabled_sub())
        .with("SoFi", enabled_sub())
        .with("GrFl", enabled_sub())
        .with("patternFill", enabled_sub())
        .with("FrFX", enabled_sub());
    let mut lfx2 = 0u32.to_be_bytes().to_vec();
    lfx2.extend_from_slice(&VersionedDescriptor::new(lfx_desc).to_bytes());

    let mut file = single_layer_file_with_blocks(
        4,
        4,
        "StyledLayer",
        vec![
            TaggedBlock::new(*b"lfx2", lfx2),
            TaggedBlock::knockout(1),
            TaggedBlock::transparency_shapes(false),
            TaggedBlock::new(*b"brst", 0u32.to_be_bytes().to_vec()),
            TaggedBlock::fill_opacity(128),
        ],
        true,
    );
    let layer = &mut file.layer_info.as_mut().unwrap().layers[0];
    layer.blend_mode = BlendMode::ColorBurn;
    layer.blending_ranges.data = vec![0x10, 0x20, 0xff, 0xff, 0x00, 0x00, 0xff, 0xff];

    let outcome = default_import(&file.to_bytes().unwrap());
    assert!(outcome.report.has_not_imported());
    let kinds: Vec<_> = outcome.report.items.iter().map(|i| &i.kind).collect();
    for style in [
        StyleKind::DropShadow,
        StyleKind::InnerShadow,
        StyleKind::OuterGlow,
        StyleKind::InnerGlow,
        StyleKind::BevelEmboss,
        StyleKind::Satin,
        StyleKind::ColorOverlay,
        StyleKind::GradientOverlay,
        StyleKind::PatternOverlay,
        StyleKind::Stroke,
    ] {
        assert!(kinds.contains(&&ReportKind::LayerStyle { style }), "missing {style:?}");
    }
    assert!(kinds.contains(&&ReportKind::BlendIf));
    assert!(kinds.contains(&&ReportKind::Knockout));
    assert!(kinds.contains(&&ReportKind::TransparencyShapesLayerOff));
    assert!(kinds.contains(&&ReportKind::ChannelRestrictions));
    assert!(kinds.contains(&&ReportKind::FillOpacitySpecialBlend {
        blend: "Color Burn".into()
    }));
    assert_eq!(outcome.report.marked_occurrence_ids().len(), 1);
}

#[test]
fn stroke_drop_shadow_and_color_overlay_draw_as_layers_beside_their_source() {
    let unit = |unit: &[u8; 4], value: f64| DVal::UnitFloat { unit: *unit, value };
    let mode = |name: &str| DVal::Enumerated { type_id: Id::new("BlnM"), value: Id::new(name) };
    let effect = |color: Descriptor, blend: &str, opacity: f64| {
        Descriptor::new("null")
            .with("enab", DVal::Boolean(true))
            .with("present", DVal::Boolean(true))
            .with("Md  ", mode(blend))
            .with("Clr ", DVal::Descriptor(color))
            .with("Opct", unit(b"#Prc", opacity))
    };
    let lfx = Descriptor::new("null")
        .with("Scl ", unit(b"#Prc", 400.0))
        .with("masterFXSwitch", DVal::Boolean(true))
        .with(
            "DrSh",
            DVal::Descriptor(
                effect(rgb_desc(0.0, 0.0, 0.0), "Mltp", 50.0)
                    .with("uglg", DVal::Boolean(true))
                    .with("lagl", unit(b"#Ang", 0.0))
                    .with("Dstn", unit(b"#Pxl", 3.0))
                    .with("Ckmt", unit(b"#Pxl", 0.0))
                    .with("blur", unit(b"#Pxl", 0.0)),
            ),
        )
        .with("SoFi", DVal::Descriptor(effect(rgb_desc(0.0, 0.0, 255.0), "normal", 100.0)))
        .with(
            "FrFX",
            DVal::Descriptor(
                effect(rgb_desc(0.0, 255.0, 0.0), "Nrml", 100.0)
                    .with("Styl", DVal::Enumerated { type_id: Id::new("FStl"), value: Id::new("OutF") })
                    .with("PntT", DVal::Enumerated { type_id: Id::new("FrFl"), value: Id::new("SClr") })
                    .with("Sz  ", unit(b"#Pxl", 2.0)),
            ),
        );
    let mut lfx2 = 0u32.to_be_bytes().to_vec();
    lfx2.extend_from_slice(&VersionedDescriptor::new(lfx).to_bytes());

    let mut builder =
        PsdBuilder::new(24, 24).resource(ImageResource::new(res_ids::GLOBAL_ANGLE, 90i32.to_be_bytes().to_vec()));
    let mut shape = LayerSpec::new("Shape", 8, 8, 6, 6, PixelData::Rgba8(vec![200; 6 * 6 * 4]));
    shape.opacity = 204;
    shape.extra_blocks.push(TaggedBlock::new(*b"lfx2", lfx2));
    builder.push_layer(shape);
    let mut tint = LayerSpec::new("Tint", 8, 8, 6, 6, PixelData::Rgba8(vec![90; 6 * 6 * 4]));
    tint.clipping = true;
    builder.push_layer(tint);
    let source = Source::new(builder.to_bytes().unwrap());
    let outcome = import_psd_source(source, "test.psd", &PsdImportLimits::default(), &AtomicBool::new(false)).unwrap();

    let doc = &outcome.document;
    let root = doc.artwork.stacks.get(doc.composition().result).unwrap();
    let layers: Vec<_> = root.entries.iter().map(|h| doc.artwork.occurrences.get(*h).unwrap()).collect();
    let summary: Vec<_> = layers.iter().map(|o| (o.name.as_ref(), o.attachment, o.blend)).collect();
    assert_eq!(
        summary,
        [
            ("Tint", Attachment::Clip, LayerBlend::Normal),
            ("Shape Color Overlay", Attachment::Clip, LayerBlend::Normal),
            ("Shape", Attachment::None, LayerBlend::Normal),
            ("Shape Stroke", Attachment::None, LayerBlend::Normal),
            ("Shape Drop Shadow", Attachment::None, LayerBlend::Multiply),
        ]
    );
    let opacities: Vec<f32> = layers.iter().map(|o| (o.opacity * 100.0).round() / 100.0).collect();
    assert_eq!(opacities, [1.0, 1.0, 0.8, 0.8, 0.4]);
    assert_eq!(layers[3].offset, [4, 4]);
    assert_eq!(layers[4].offset, [6, 9]);
    assert_eq!(sample_paint_rgba(doc, layers[4], 10, 15), [0, 0, 0, 200]);
    assert_eq!(sample_paint_rgba(doc, layers[4], 10, 12)[3], 43);

    let drawn: Vec<_> = outcome
        .report
        .items
        .iter()
        .map(|i| (&i.kind, i.layer_name.as_deref()))
        .collect();
    assert_eq!(
        drawn,
        [
            (&ReportKind::EffectAsLayer { style: StyleKind::DropShadow }, Some("Shape")),
            (&ReportKind::EffectAsLayer { style: StyleKind::ColorOverlay }, Some("Shape")),
            (&ReportKind::EffectAsLayer { style: StyleKind::Stroke }, Some("Shape")),
        ]
    );
    assert!(!outcome.report.has_not_imported());

    let reimported = export_and_reimport(&outcome);
    let names: Vec<_> = root_occurrences(&reimported.document).iter().map(|o| o.name.to_string()).collect();
    assert_eq!(names, ["Tint", "Shape Color Overlay", "Shape", "Shape Stroke", "Shape Drop Shadow"]);
}

#[test]
fn a_raster_mask_shapes_a_stroke_and_hides_it_with_layer_mask_hides_effects() {
    let unit = |unit: &[u8; 4], value: f64| DVal::UnitFloat { unit: *unit, value };
    let stroke = Descriptor::new("null")
        .with("enab", DVal::Boolean(true))
        .with("Styl", DVal::Enumerated { type_id: Id::new("FStl"), value: Id::new("OutF") })
        .with("PntT", DVal::Enumerated { type_id: Id::new("FrFl"), value: Id::new("SClr") })
        .with("Md  ", DVal::Enumerated { type_id: Id::new("BlnM"), value: Id::new("Nrml") })
        .with("Opct", unit(b"#Prc", 100.0))
        .with("Sz  ", unit(b"#Pxl", 2.0))
        .with("Clr ", DVal::Descriptor(rgb_desc(0.0, 255.0, 0.0)));
    let lfx = Descriptor::new("null")
        .with("masterFXSwitch", DVal::Boolean(true))
        .with("FrFX", DVal::Descriptor(stroke));
    let mut lfx2 = 0u32.to_be_bytes().to_vec();
    lfx2.extend_from_slice(&VersionedDescriptor::new(lfx).to_bytes());
    for (hides, alpha) in [(false, 255), (true, 0)] {
        let mut builder = PsdBuilder::new(24, 24);
        let mut shape = LayerSpec::new("Shape", 8, 8, 6, 6, PixelData::Rgba8(vec![200; 6 * 6 * 4]));
        shape.mask = Some(psd_format::MaskSpec {
            rect: Rect::from_xywh(4, 4, 7, 16),
            default_color: 0,
            data: vec![255; 7 * 16],
            disabled: false,
        });
        shape.extra_blocks.push(TaggedBlock::new(*b"lfx2", lfx2.clone()));
        shape.extra_blocks.push(TaggedBlock::new(*b"lmgm", vec![u8::from(hides), 0, 0, 0]));
        builder.push_layer(shape);
        let outcome = default_import(&builder.to_bytes().unwrap());
        let doc = &outcome.document;
        let stroke = root_occurrences(doc).into_iter().find(|o| o.name.as_ref() == "Shape Stroke").unwrap();
        assert_eq!(sample_paint_rgba(doc, stroke, 6, 10), [0, 255, 0, 255]);
        assert_eq!(sample_paint_rgba(doc, stroke, 12, 10)[3], alpha, "hides {hides}");
    }
}

#[test]
fn a_gradient_overlay_becomes_a_gradient_fill_clipped_above_its_layer() {
    let stop = |loc: i32, value: f64| {
        DVal::Descriptor(
            Descriptor::new("Clrt")
                .with("Lctn", DVal::Integer(loc))
                .with("Mdpn", DVal::Integer(50))
                .with("Clr ", DVal::Descriptor(rgb_desc(value, value, value))),
        )
    };
    let grad = Descriptor::new("Grdn")
        .with("GrdF", DVal::Enumerated { type_id: Id::new("GrdF"), value: Id::new("CstS") })
        .with("Intr", DVal::Double(4096.0))
        .with("Clrs", DVal::List(vec![stop(0, 0.0), stop(4096, 255.0)]));
    for (aligned, center, scale) in [(true, 25.78, 25.0), (false, 50.78, 100.0)] {
        let overlay = Descriptor::new("null")
            .with("enab", DVal::Boolean(true))
            .with("Md  ", DVal::Enumerated { type_id: Id::new("BlnM"), value: Id::new("multiply") })
            .with("Opct", DVal::UnitFloat { unit: *b"#Prc", value: 50.0 })
            .with("Type", DVal::Enumerated { type_id: Id::new("GrdT"), value: Id::new("Lnr ") })
            .with("Angl", DVal::UnitFloat { unit: *b"#Ang", value: 90.0 })
            .with("Algn", DVal::Boolean(aligned))
            .with("Grad", DVal::Descriptor(grad.clone()));
        let lfx = Descriptor::new("null")
            .with("masterFXSwitch", DVal::Boolean(true))
            .with("GrFl", DVal::Descriptor(overlay));
        let mut lfx2 = 0u32.to_be_bytes().to_vec();
        lfx2.extend_from_slice(&VersionedDescriptor::new(lfx).to_bytes());
        let mut builder = PsdBuilder::new(64, 64);
        let mut shape = LayerSpec::new("Shape", 8, 8, 16, 16, PixelData::Rgba8(vec![255; 16 * 16 * 4]));
        shape.extra_blocks.push(TaggedBlock::new(*b"lfx2", lfx2));
        builder.push_layer(shape);
        let outcome = default_import(&builder.to_bytes().unwrap());

        let doc = &outcome.document;
        let layers = root_occurrences(doc);
        let summary: Vec<_> = layers.iter().map(|o| (o.name.as_ref(), o.attachment, o.blend, o.opacity)).collect();
        assert_eq!(
            summary,
            [
                ("Shape Gradient Overlay", Attachment::Clip, LayerBlend::Multiply, 0.5),
                ("Shape", Attachment::None, LayerBlend::Normal, 1.0),
            ]
        );
        let OccurrenceContent::Effect(handle) = layers[0].content else {
            panic!("expected a gradient fill");
        };
        let fill = doc.artwork.effects.get(handle).unwrap();
        assert_eq!(fill.program.id.as_ref(), "gradient_fill");
        let number = |key: &str| match effect_param(fill, key) {
            Some(layer_core::EffectValue::Number(v)) => *v,
            other => panic!("{key}: {other:?}"),
        };
        for (key, expected) in [("center_x", center), ("center_y", center), ("scale", scale)] {
            assert!((number(key) - expected).abs() < 0.01, "aligned {aligned}: {key} {}", number(key));
        }
        assert_eq!(
            outcome.report.items.iter().map(|i| &i.kind).collect::<Vec<_>>(),
            [&ReportKind::EffectAsLayer { style: StyleKind::GradientOverlay }]
        );
        let reimported = export_and_reimport(&outcome);
        let names: Vec<_> = root_occurrences(&reimported.document).iter().map(|o| (o.name.to_string(), o.attachment)).collect();
        assert_eq!(names, [("Shape Gradient Overlay".into(), Attachment::Clip), ("Shape".into(), Attachment::None)]);
    }
}

fn centered_stroke_vstk(fill_enabled: bool, width: DVal) -> TaggedBlock {
    let vstk = Descriptor::new("strokeStyle")
        .with("fillEnabled", DVal::Boolean(fill_enabled))
        .with("strokeEnabled", DVal::Boolean(true))
        .with("strokeStyleLineWidth", width)
        .with(
            "strokeStyleLineAlignment",
            DVal::Enumerated {
                type_id: Id::new("strokeStyleLineAlignment"),
                value: Id::new("strokeStyleAlignCenter"),
            },
        )
        .with(
            "strokeStyleContent",
            DVal::Descriptor(
                Descriptor::new("solidColorLayer")
                    .with("Clr ", DVal::Descriptor(rgb_desc(0.0, 0.0, 0.0))),
            ),
        );
    TaggedBlock::new(*b"vstk", VersionedDescriptor::new(vstk).to_bytes())
}

#[test]
fn shapes_become_native_vectors_with_live_shapes_or_fall_back_to_pixels() {
    let rect_path = make_rect_path(0.25, 0.25, 0.75, 0.75, 1);

    let vogk_desc = Descriptor::new("null").with(
        "keyDescriptorList",
        DVal::List(vec![DVal::Descriptor(
            Descriptor::new("null")
                .with("keyOriginType", DVal::Integer(1))
                .with(
                    "keyOriginShapeBBox",
                    DVal::Descriptor(
                        Descriptor::new("unitRect")
                            .with("Top ", DVal::Double(2.0))
                            .with("Left", DVal::Double(2.0))
                            .with("Btom", DVal::Double(6.0))
                            .with("Rght", DVal::Double(6.0)),
                    ),
                ),
        )]),
    );
    let mut vogk = 1u32.to_be_bytes().to_vec();
    vogk.extend_from_slice(&VersionedDescriptor::new(vogk_desc).to_bytes());

    let native_file = single_layer_file_with_blocks(
        8,
        8,
        "RectShape",
        vec![
            vmsk_block(&rect_path, 0),
            soco_block(255.0, 0.0, 0.0),
            centered_stroke_vstk(true, DVal::Double(2.0)),
            TaggedBlock::new(*b"vogk", vogk),
        ],
        true,
    );
    let native_out = default_import(&native_file.to_bytes().unwrap());
    assert!(native_out.report.is_clean(), "{:?}", native_out.report);
    let root = native_out
        .document
        .artwork
        .stacks
        .get(native_out.document.composition().result)
        .unwrap();
    let occ = native_out.document.artwork.occurrences.get(root.entries[0]).unwrap();
    let OccurrenceContent::Vector(vh) = occ.content else {
        panic!("expected vector occurrence");
    };
    let vector = native_out.document.artwork.vectors.get(vh).unwrap();
    let (_, path_item) = vector.paths().next().unwrap();
    assert_eq!(path_item.style.entries.len(), 2);
    assert!(matches!(path_item.style.entries[0], PaintEntry::Fill(_)));
    assert!(matches!(path_item.style.entries[1], PaintEntry::Stroke(_)));
    assert!(matches!(
        path_item.shape.as_deref().map(|s| s.kind),
        Some(ShapeKind::Rectangle { .. })
    ));

    let dashed_vstk = VersionedDescriptor::new(
        Descriptor::new("strokeStyle")
            .with("fillEnabled", DVal::Boolean(true))
            .with("strokeEnabled", DVal::Boolean(true))
            .with("strokeStyleLineDashSet", DVal::List(vec![DVal::Double(4.0)]))
            .with(
                "strokeStyleContent",
                DVal::Descriptor(
                    Descriptor::new("solidColorLayer")
                        .with("Clr ", DVal::Descriptor(rgb_desc(0.0, 0.0, 0.0))),
                ),
            ),
    )
    .to_bytes();
    let fallback_file = single_layer_file_with_blocks(
        8,
        8,
        "DashedShape",
        vec![
            vmsk_block(&rect_path, 0),
            soco_block(0.0, 255.0, 0.0),
            TaggedBlock::new(*b"vstk", dashed_vstk),
        ],
        true,
    );
    let fallback_out = default_import(&fallback_file.to_bytes().unwrap());
    assert!(
        fallback_out
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::ShapeAsPixels)
    );
}

fn export_and_reimport(outcome: &crate::PsdImportOutcome) -> crate::PsdImportOutcome {
    let artwork = &outcome.document.artwork;
    let comp = outcome.document.composition();
    let analysis = analyze_psd_export(artwork).unwrap();
    let solid = || {
        crate::export_tests::solid_source_image(
            comp.size,
            comp.color.space,
            comp.color.depth,
            [0.5, 0.5, 0.5, 1.0],
        )
    };
    let mut bakes = crate::export_tests::PsdBakedAssets {
        composite: solid(),
        layers: analysis
            .bakes
            .iter()
            .map(|req| (req.key, BakedLayerPixels { image: solid(), origin: [0, 0] }))
            .collect(),
    };
    let (bytes, _) = export_psd_bytes(
        artwork,
        &analysis,
        &mut bakes,
        &PsdExportOptions::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    default_import(&bytes)
}

fn single_root_occurrence(outcome: &crate::PsdImportOutcome) -> &layer_core::Occurrence {
    let doc = &outcome.document;
    let root = doc.artwork.stacks.get(doc.composition().result).unwrap();
    assert_eq!(root.entries.len(), 1);
    doc.artwork.occurrences.get(root.entries[0]).unwrap()
}

#[test]
fn vector_mask_drawn_with_a_shape_tool_on_a_pixel_layer_survives_export() {
    let mut vogk = 1u32.to_be_bytes().to_vec();
    vogk.extend_from_slice(&VersionedDescriptor::new(Descriptor::new("null")).to_bytes());
    let mut file = single_layer_file_with_blocks(
        8,
        8,
        "Masked pixels",
        vec![
            vmsk_block(&make_rect_path(0.25, 0.25, 0.75, 0.75, 1), 0),
            TaggedBlock::new(*b"vogk", vogk),
        ],
        true,
    );
    let rec = &mut file.layer_info.as_mut().unwrap().layers[0];
    let user_mask_from_render = 1 << 3;
    rec.mask = MaskData::Mask(LayerMask::new(Rect::from_xywh(2, 2, 4, 4), 0, user_mask_from_render));
    rec.channels.push(
        ChannelData::encode(CHANNEL_USER_MASK, Compression::Raw, &[255u8; 16], 4, 4, 8, Version::Psd)
            .unwrap(),
    );

    let imported = default_import(&file.to_bytes().unwrap());
    let kinds: Vec<_> = imported.report.items.iter().map(|i| &i.kind).collect();
    assert_eq!(kinds, [&ReportKind::VectorMaskAsPixels]);
    for outcome in [&imported, &export_and_reimport(&imported)] {
        let occ = single_root_occurrence(outcome);
        assert!(matches!(occ.content, OccurrenceContent::Paint(_)));
        let mask = occ.mask.as_ref().expect("the vector mask is kept as a layer mask");
        assert!(mask.enabled && !mask.inverted);
        assert_eq!(sample_mask_u8(&outcome.document, occ, 1, 1), 0);
        assert_eq!(sample_mask_u8(&outcome.document, occ, 4, 4), 255);
    }
}

#[test]
fn a_disabled_vector_mask_stays_disabled_or_is_reported_beside_a_pixel_mask() {
    let disabled = 1 << 2;
    let alone = single_layer_file_with_blocks(8, 8, "Masked pixels", vec![vmsk_block(&make_rect_path(0.25, 0.25, 0.75, 0.75, 1), disabled)], true);
    let imported = default_import(&alone.to_bytes().unwrap());
    let kinds: Vec<_> = imported.report.items.iter().map(|i| &i.kind).collect();
    assert_eq!(kinds, [&ReportKind::VectorMaskAsPixels]);
    for outcome in [&imported, &export_and_reimport(&imported)] {
        let occ = single_root_occurrence(outcome);
        let mask = occ.mask.as_ref().expect("the disabled vector mask is kept as a layer mask");
        assert!(!mask.enabled && !mask.inverted);
        assert_eq!(sample_mask_u8(&outcome.document, occ, 1, 1), 0);
        assert_eq!(sample_mask_u8(&outcome.document, occ, 4, 4), 255);
    }

    let mut beside_pixel_mask = alone;
    let rec = &mut beside_pixel_mask.layer_info.as_mut().unwrap().layers[0];
    rec.mask = MaskData::Mask(LayerMask::new(Rect::from_xywh(0, 0, 4, 4), 0, 0));
    rec.channels.push(
        ChannelData::encode(CHANNEL_USER_MASK, Compression::Raw, &[255u8; 16], 4, 4, 8, Version::Psd).unwrap(),
    );
    let imported = default_import(&beside_pixel_mask.to_bytes().unwrap());
    let kinds: Vec<_> = imported.report.items.iter().map(|i| &i.kind).collect();
    assert_eq!(kinds, [&ReportKind::UnrecognizedLayerDataKeptPixels { key: "vmsk".into() }]);
    let occ = single_root_occurrence(&imported);
    assert!(occ.mask.as_ref().expect("the pixel mask is kept").enabled);
    assert_eq!(sample_mask_u8(&imported.document, occ, 1, 1), 255);
    assert_eq!(sample_mask_u8(&imported.document, occ, 6, 6), 0);
}

#[test]
fn text_smart_filter_mask_3d_video_frame_vector_mask_and_feather_are_handled() {
    let engine_bytes = b"<< /EngineDict << /StyleRun << /RunArray [ << /StyleSheet << /StyleSheetData << /Font 0 >> >> >> ] >> >> /ResourceDict << /FontSet [ << /Name (Inter-Bold) >> ] >> >>";
    let mut tysh = Vec::new();
    tysh.extend_from_slice(&1u16.to_be_bytes());
    tysh.extend_from_slice(&[0u8; 48]);
    tysh.extend_from_slice(&50u16.to_be_bytes());
    tysh.extend_from_slice(
        &VersionedDescriptor::new(
            Descriptor::new("TxLr").with("EngineData", DVal::RawData(engine_bytes.to_vec())),
        )
        .to_bytes(),
    );

    let text_with_px = single_layer_file_with_blocks(
        4,
        4,
        "Title",
        vec![TaggedBlock::new(*b"TySh", tysh.clone())],
        true,
    );
    let out_text = default_import(&text_with_px.to_bytes().unwrap());
    let text_item = out_text
        .report
        .items
        .iter()
        .find(|i| i.kind == ReportKind::TextAsPixels)
        .unwrap();
    assert_eq!(text_item.fonts, vec!["Inter-Bold".to_string()]);

    let text_no_px = single_layer_file_with_blocks(
        4,
        4,
        "MissingText",
        vec![TaggedBlock::new(*b"TySh", tysh)],
        false,
    );
    let out_no_px = default_import(&text_no_px.to_bytes().unwrap());
    let miss_item = out_no_px
        .report
        .items
        .iter()
        .find(|i| i.kind == ReportKind::TextWithoutPixels)
        .unwrap();
    assert_eq!(miss_item.fonts, vec!["Inter-Bold".to_string()]);
    assert!(miss_item.occurrence_id.is_none());

    let mut sold_bytes = b"soLD".to_vec();
    sold_bytes.extend_from_slice(&4u32.to_be_bytes());
    let sold_desc = Descriptor::new("placedLayer")
        .with("placed", DVal::Text(UnicodeString::new("smart-1")))
        .with(
            "filterFX",
            DVal::Descriptor(
                Descriptor::new("filterFXStyle")
                    .with("enab", DVal::Boolean(true))
                    .with("filterMaskEnable", DVal::Boolean(true))
                    .with("filterMaskExtendWithWhite", DVal::Boolean(false))
                    .with(
                        "filterFXList",
                        DVal::List(vec![DVal::Descriptor(
                            Descriptor::new("filterFX").with("enab", DVal::Boolean(true)),
                        )]),
                    ),
            ),
        );
    sold_bytes.extend_from_slice(&VersionedDescriptor::new(sold_desc).to_bytes());

    let mut smart_file = single_layer_file_with_blocks(
        2,
        1,
        "Smart",
        vec![TaggedBlock::new(*b"SoLd", sold_bytes)],
        true,
    );
    let fe = psd_format::filter_effects::FilterEffects {
        version: 1,
        items: vec![psd_format::filter_effects::FilterEffectsItem {
            id: "smart-1".into(),
            version: 1,
            rect: Rect::from_xywh(0, 0, 2, 1),
            depth: 8,
            max_channels: 3,
            slots: vec![
                Some(
                    psd_format::filter_effects::EffectsPlane::encode(
                        Compression::Raw,
                        &[10, 10],
                        2,
                        1,
                        8,
                    )
                    .unwrap(),
                ),
                Some(
                    psd_format::filter_effects::EffectsPlane::encode(
                        Compression::Raw,
                        &[20, 20],
                        2,
                        1,
                        8,
                    )
                    .unwrap(),
                ),
                Some(
                    psd_format::filter_effects::EffectsPlane::encode(
                        Compression::Raw,
                        &[30, 30],
                        2,
                        1,
                        8,
                    )
                    .unwrap(),
                ),
                None,
                Some(
                    psd_format::filter_effects::EffectsPlane::encode(
                        Compression::Raw,
                        &[255, 255],
                        2,
                        1,
                        8,
                    )
                    .unwrap(),
                ),
            ],
            mask: Some((
                Rect::from_xywh(0, 0, 2, 1),
                psd_format::filter_effects::EffectsPlane::encode(
                    Compression::Raw,
                    &[255, 0],
                    2,
                    1,
                    8,
                )
                .unwrap(),
            )),
        }],
    };
    smart_file
        .global_blocks
        .push(TaggedBlock::new(*b"FEid", fe.to_bytes()));
    let out_smart = default_import(&smart_file.to_bytes().unwrap());
    assert!(
        out_smart
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::SmartObjectAsPixels)
    );
    let s_root = out_smart
        .document
        .artwork
        .stacks
        .get(out_smart.document.composition().result)
        .unwrap();
    let s_occ = out_smart.document.artwork.occurrences.get(s_root.entries[0]).unwrap();
    let OccurrenceContent::Paint(s_ph) = s_occ.content else {
        panic!("expected paint");
    };
    let tile = out_smart
        .document
        .artwork
        .paint
        .get(s_ph)
        .unwrap()
        .raster
        .try_data()
        .unwrap()
        .unwrap()
        .tiles
        .get(&TileKey {
            plane: RasterPlane::Color,
            coordinate: [0, 0],
        })
        .unwrap()
        .wait_backing()
        .unwrap()
        .decode_on_worker()
        .unwrap();
    assert_eq!(&tile[0..4], &[200, 200, 200, 200]);
    assert_eq!(&tile[4..8], &[10, 20, 30, 255]);

    for (key, expected) in [
        (*b"l3d ", ReportKind::ThreeDAsPixels),
        (*b"vdeo", ReportKind::VideoAsPixels),
        (*b"frgb", ReportKind::FrameAsPixels),
    ] {
        let f = single_layer_file_with_blocks(2, 2, "Special", vec![TaggedBlock::new(key, vec![0; 4])], true);
        let o = default_import(&f.to_bytes().unwrap());
        assert!(o.report.items.iter().any(|i| i.kind == expected));
    }

    let mut mask_file = single_layer_file_with_blocks(
        8,
        8,
        "Masked",
        vec![vmsk_block(&make_rect_path(0.25, 0.25, 0.75, 0.75, 1), 0)],
        true,
    );
    let rec = &mut mask_file.layer_info.as_mut().unwrap().layers[0];
    rec.mask = MaskData::Mask(LayerMask {
        rect: Rect::from_xywh(0, 0, 8, 8),
        default_color: 0,
        flags: LayerMask::FLAG_PARAMETERS,
        parameters: Some(MaskParameters {
            flags: 3,
            user_density: Some(128),
            user_feather: Some(1.5),
            vector_density: None,
            vector_feather: None,
        }),
        real: None,
        trailing: Vec::new(),
        real_first: true,
    });
    rec.channels.push(
        ChannelData::encode(CHANNEL_USER_MASK, Compression::Raw, &[255u8; 64], 8, 8, 8, Version::Psd)
            .unwrap(),
    );
    let out_mask = default_import(&mask_file.to_bytes().unwrap());
    let mkinds: Vec<_> = out_mask.report.items.iter().map(|i| &i.kind).collect();
    assert!(mkinds.contains(&&ReportKind::VectorMaskAsPixels));
    assert!(mkinds.contains(&&ReportKind::MaskFeatherOrDensityApplied));

    let unknown_no_px = single_layer_file_with_blocks(
        2,
        2,
        "Mystery",
        vec![TaggedBlock::new(*b"ZzZz", vec![1, 2, 3, 4])],
        false,
    );
    let out_unk = default_import(&unknown_no_px.to_bytes().unwrap());
    assert!(
        out_unk
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::UnrecognizedLayerData { key: "ZzZz".into() })
    );
}

#[test]
fn flattened_color_modes_bitmap_indexed_duotone_and_multichannel_import_cleanly() {
    let bm_header = Header {
        version: Version::Psd,
        reserved: [0; 6],
        channels: 1,
        height: 2,
        width: 8,
        depth: 1,
        color_mode: ColorMode::Bitmap,
    };
    let bm_img = ImageData::encode(Compression::Raw, &[0b1010_0000, 0b0101_0000], &bm_header).unwrap();
    let bm = PsdFile {
        header: bm_header,
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: None,
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: bm_img,
        write_as_psb: false,
    };
    let out_bm = default_import(&bm.to_bytes().unwrap());
    assert!(out_bm.report.items.iter().any(|i| {
        i.kind == ReportKind::FlattenedColorMode {
            mode: "Bitmap".into(),
        }
    }));

    let idx_header = Header {
        version: Version::Psd,
        reserved: [0; 6],
        channels: 1,
        height: 1,
        width: 2,
        depth: 8,
        color_mode: ColorMode::Indexed,
    };
    let mut palette = vec![0u8; 768];
    palette[0] = 255;
    palette[256] = 0;
    palette[512] = 0;
    palette[1] = 0;
    palette[257] = 255;
    palette[513] = 0;
    let idx_img = ImageData::encode(Compression::Raw, &[0, 1], &idx_header).unwrap();
    let idx = PsdFile {
        header: idx_header,
        color_mode_data: palette,
        resources: vec![ImageResource::new(1047, 1u16.to_be_bytes().to_vec())],
        layer_info: None,
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: idx_img,
        write_as_psb: false,
    };
    let out_idx = default_import(&idx.to_bytes().unwrap());
    assert!(out_idx.report.items.iter().any(|i| {
        i.kind == ReportKind::FlattenedColorMode {
            mode: "Indexed".into(),
        }
    }));
    let idx_root = out_idx
        .document
        .artwork
        .stacks
        .get(out_idx.document.composition().result)
        .unwrap();
    let idx_occ = out_idx.document.artwork.occurrences.get(idx_root.entries[0]).unwrap();
    let OccurrenceContent::Paint(idx_ph) = idx_occ.content else {
        panic!("expected paint");
    };
    let tile = out_idx
        .document
        .artwork
        .paint
        .get(idx_ph)
        .unwrap()
        .raster
        .try_data()
        .unwrap()
        .unwrap()
        .tiles
        .get(&TileKey {
            plane: RasterPlane::Color,
            coordinate: [0, 0],
        })
        .unwrap()
        .wait_backing()
        .unwrap()
        .decode_on_worker()
        .unwrap();
    assert_eq!(&tile[0..4], &[255, 0, 0, 255]);
    assert_eq!(tile[7], 0);

    for (mode, label, ch) in [
        (ColorMode::Duotone, "Duotone", 1u16),
        (ColorMode::Multichannel, "Multichannel", 3u16),
    ] {
        let h = Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: ch,
            height: 2,
            width: 2,
            depth: 8,
            color_mode: mode,
        };
        let img = ImageData::encode(Compression::Raw, &vec![128u8; 4 * usize::from(ch)], &h).unwrap();
        let f = PsdFile {
            header: h,
            color_mode_data: Vec::new(),
            resources: Vec::new(),
            layer_info: None,
            layer_info_placement: psd_format::LayerInfoPlacement::Section,
            global_layer_mask: None,
            global_blocks: Vec::new(),
            layer_mask_trailing: Vec::new(),
            image_data: img,
            write_as_psb: false,
        };
        let out = default_import(&f.to_bytes().unwrap());
        assert!(out.report.items.iter().any(|i| {
            i.kind == ReportKind::FlattenedColorMode {
                mode: label.into(),
            }
        }));
    }
}

#[test]
fn guides_resolution_metadata_locks_alpha_selections_and_all_extras_counts_work() {
    let mut b = PsdBuilder::new(16, 16);
    let l0 = LayerSpec::new("LockedFull", 0, 0, 4, 4, PixelData::Rgba8(vec![200; 64]));
    b.push_layer(l0);
    b.composite(PixelData::Rgba8(vec![200; 16 * 16 * 4]));
    let mut file = PsdFile::from_bytes(&b.to_bytes().unwrap()).unwrap();

    let mut merged = file.decode_merged().unwrap();
    merged.extend(vec![180u8; 16 * 16]);
    merged.extend(vec![255u8; 16 * 16]);
    file.header.channels = 6;
    file.image_data = ImageData::encode(Compression::Raw, &merged, &file.header).unwrap();

    let layer = &mut file.layer_info.as_mut().unwrap().layers[0];
    layer.blocks.push(TaggedBlock::protection(0x8000_0001));
    layer.blocks.push(TaggedBlock::sheet_color(2));

    let mut group_pix_locked = LayerRecord {
        name: b"GroupPixLocked".to_vec(),
        blocks: vec![
            TaggedBlock::unicode_name("GroupPixLocked"),
            TaggedBlock::new(*b"lsct", 1u32.to_be_bytes().to_vec()),
            TaggedBlock::protection(0x0000_0002),
        ],
        ..LayerRecord::default()
    };
    let group_end = LayerRecord {
        name: b"</Layer group>".to_vec(),
        blocks: vec![
            TaggedBlock::unicode_name("</Layer group>"),
            TaggedBlock::new(*b"lsct", 3u32.to_be_bytes().to_vec()),
        ],
        ..LayerRecord::default()
    };
    for rec in [&mut group_pix_locked] {
        for id in [0i16, 1, 2, CHANNEL_TRANSPARENCY] {
            rec.channels.push(
                ChannelData::encode(id, Compression::Raw, &[], 0, 0, 8, Version::Psd).unwrap(),
            );
        }
    }
    file.layer_info.as_mut().unwrap().layers.push(group_end);
    file.layer_info.as_mut().unwrap().layers.push(group_pix_locked);

    let mut guide_bytes = guides::header_v1(576, 576, 2).to_vec();
    guide_bytes.extend_from_slice(&guides::GuideV1 { location: 256, direction: 0 }.to_bytes());
    guide_bytes.extend_from_slice(&guides::GuideV1 { location: 128, direction: 1 }.to_bytes());
    file.resources.push(ImageResource::new(res_ids::GUIDES, guide_bytes));
    file.resources.push(ImageResource::new(
        res_ids::RESOLUTION_INFO,
        ResolutionInfo::from_dpi(300.0).to_bytes(),
    ));
    file.resources.push(ImageResource::new(res_ids::XMP, b"<x:xmpmeta/>".to_vec()));
    file.resources.push(ImageResource::new(1028, vec![0x1c, 0x02, 0x00, 0x00, 0x02, 0x00, 0x04]));

    let mut disp = 1u32.to_be_bytes().to_vec();
    disp.extend_from_slice(
        &DisplayInfo {
            space: 0,
            components: [65535, 0, 0, 0],
            opacity: 50,
            kind: 0,
        }
        .to_bytes(),
    );
    disp.extend_from_slice(
        &DisplayInfo {
            space: 0,
            components: [0, 65535, 0, 0],
            opacity: 100,
            kind: 2,
        }
        .to_bytes(),
    );
    file.resources.push(ImageResource::new(1077, disp));
    file.resources.push(ImageResource::new(
        res_ids::ALPHA_NAMES,
        psd_format::channel_resources::pascal_names(["SelectionA", "PantoneSpot"]),
    ));

    let comps = VersionedDescriptor::new(
        Descriptor::new("null").with("list", DVal::List(vec![DVal::Integer(1), DVal::Integer(2)])),
    )
    .to_bytes();
    file.resources.push(ImageResource::new(1065, comps));
    file.resources.push(ImageResource::new(2000, vec![0; 26]));
    file.resources.push(ImageResource::new(1050, vec![0; 32]));
    file.resources.push(ImageResource::new(1073, [0u32, 3].into_iter().flat_map(u32::to_be_bytes).collect()));
    file.resources.push(ImageResource::new(res_ids::TIMELINE_INFO, vec![0; 16]));
    file.resources.push(ImageResource::new(
        res_ids::LAYER_GROUP_INFO,
        [1u16, 1].into_iter().flat_map(u16::to_be_bytes).collect(),
    ));
    let anno_rec = annotations::write_text(
        &AnnotationText {
            open: 0,
            flags: 0,
            optional_blocks: 1,
            icon: [0, 0, 10, 10],
            popup: [0, 0, 50, 50],
            color_space: 0,
            color: [65535, 65535, 0, 0],
            author: b"Author",
            name: b"Note1",
            modified: b"D:2026",
            data_length: 5,
            data_key: *b"txtC",
            data: b"Hello",
        },
        annotations::Limits::default(),
    )
    .unwrap();
    file.global_blocks.push(TaggedBlock::new(
        *b"Anno",
        annotations::write(&[&anno_rec], annotations::Limits::default()).unwrap(),
    ));

    let outcome = default_import(&file.to_bytes().unwrap());
    let doc = &outcome.document;

    let res = doc.composition().resolution.unwrap();
    assert_eq!(res.unit, ResolutionUnit::Inch);
    assert_eq!(res.density, [[300, 1], [300, 1]]);
    assert!(doc.artwork.metadata.xmp.is_some());
    assert!(doc.artwork.metadata.iptc.is_some());
    assert_eq!(doc.artwork.guides.iter().next().unwrap().2.rulers.len(), 2);

    assert_eq!(doc.artwork.selections.len(), 1);
    let root = doc.artwork.stacks.get(doc.composition().result).unwrap();
    let sel_occ = doc
        .artwork
        .occurrences
        .get(*root.entries.last().unwrap())
        .unwrap();
    assert_eq!(sel_occ.name.as_ref(), "SelectionA");
    assert_eq!(doc.working.selection_overlays.visibility.get(root.entries.last().unwrap()), Some(&false));

    let locked_occ = doc.artwork.occurrences.get(root.entries[1]).unwrap();
    assert!(locked_occ.locked);
    assert!(locked_occ.alpha_locked);

    assert_eq!(
        outcome.report.extras,
        DocumentExtrasCounts {
            layer_comps: 2,
            paths: 1,
            slices: 1,
            notes: 1,
            samplers: 3,
            timeline: 1,
            spot_channels: 1,
            labels: 1,
            pixel_and_position_locks: 1,
            linked_layers: 2,
            dropped_guides: 0,
            drawing_guides: 0,
            reference_layers: 0,
            reference_images: 0,
        }
    );
}

#[test]
fn placeholder_composite_limits_budget_cancellation_and_source_import_work() {
    let mut b = PsdBuilder::new(4, 4);
    b.push_layer(LayerSpec::new("L", 0, 0, 4, 4, PixelData::Rgba8(vec![200; 64])));
    b.composite(PixelData::Rgba8(vec![200; 64]));
    let mut file = PsdFile::from_bytes(&b.to_bytes().unwrap()).unwrap();

    let mut vinfo = Vec::new();
    vinfo.extend_from_slice(&1u32.to_be_bytes());
    vinfo.push(0);
    vinfo.extend_from_slice(&0u32.to_be_bytes());
    vinfo.extend_from_slice(&0u32.to_be_bytes());
    vinfo.extend_from_slice(&1u32.to_be_bytes());
    file.resources.retain(|r| r.id != res_ids::VERSION_INFO);
    file.resources.push(ImageResource::new(res_ids::VERSION_INFO, vinfo));

    let placeholder_bytes = file.to_bytes().unwrap();
    let outcome = default_import(&placeholder_bytes);
    assert!(!outcome.report.has_saved_composite);
    assert!(outcome.saved_composite.is_none());

    let flat_err = import_psd_flattened_image(
        &placeholder_bytes,
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(flat_err, PsdImportError::NoMergedImage));
    assert_eq!(flat_err.to_string(), "The file has no saved image");

    let real_bytes = b.to_bytes().unwrap();
    let flat_ok = import_psd_flattened_image(
        &real_bytes,
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(flat_ok.image.extent, [4, 4]);

    let src = Source::new(real_bytes.clone());
    let from_src = import_psd_source(
        src,
        "stream.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(from_src.document.composition().size, [4, 4]);
    assert!(from_src.report.is_clean());

    let cancelled = AtomicBool::new(true);
    let cancel_err = import_psd_bytes(
        &real_bytes,
        "cancel.psd",
        &PsdImportLimits::default(),
        &cancelled,
    )
    .unwrap_err();
    assert!(matches!(cancel_err, PsdImportError::Cancelled));

    let mut small_dim = PsdImportLimits::default();
    small_dim.project.dimension = 2;
    let dim_err = import_psd_bytes(&real_bytes, "dim.psd", &small_dim, &AtomicBool::new(false))
        .unwrap_err();
    assert!(matches!(dim_err, PsdImportError::UnsupportedDimension { .. }));

    let mut small_layers = PsdImportLimits::default();
    small_layers.project.layers = 0;
    let layer_err = import_psd_bytes(
        &real_bytes,
        "layers.psd",
        &small_layers,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(layer_err, PsdImportError::UnsupportedLayerCount { .. }));

    let budget = MemoryBudget::new();
    let _drain = budget.admit_import(budget.import_headroom_bytes()).unwrap();
    let mem_limits = PsdImportLimits {
        memory_budget: Some(budget),
        ..PsdImportLimits::default()
    };
    let mem_err = import_psd_bytes(&real_bytes, "mem.psd", &mem_limits, &AtomicBool::new(false))
        .unwrap_err();
    assert!(matches!(mem_err, PsdImportError::MemoryLimitExceeded { .. }));

    let not_psd = import_psd_bytes(
        b"PNG\r\n\x1a\n",
        "not.png",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(not_psd, PsdImportError::NotPsd));
}

#[test]
fn report_json_round_trips_and_groups_every_kind() {
    let report = ImportReport {
        source_name: "hero.psb".into(),
        items: vec![
            crate::ReportItem {
                kind: ReportKind::LayerStyle {
                    style: StyleKind::DropShadow,
                },
                occurrence_id: Some(layer_core::PortableId::random()),
                layer_name: Some("Shadow".into()),
                hidden: false,
                fonts: Vec::new(),
            },
            crate::ReportItem {
                kind: ReportKind::TextAsPixels,
                occurrence_id: Some(layer_core::PortableId::random()),
                layer_name: Some("Title".into()),
                hidden: true,
                fonts: vec!["Helvetica".into()],
            },
            crate::ReportItem {
                kind: ReportKind::StandInFont {
                    wanted: "Brandon".into(),
                    used: "Oswald".into(),
                },
                occurrence_id: Some(layer_core::PortableId::random()),
                layer_name: Some("Headline".into()),
                hidden: false,
                fonts: Vec::new(),
            },
        ],
        extras: DocumentExtrasCounts {
            layer_comps: 1,
            ..DocumentExtrasCounts::default()
        },
        has_saved_composite: true,
    };
    assert_eq!(report.items_in(ReportGroup::NotImported).count(), 1);
    assert_eq!(report.items_in(ReportGroup::Converted).count(), 2);
    assert!(report.has_not_imported());
    assert!(!report.is_clean());
    assert_eq!(report.marked_occurrence_ids().len(), 1);
    let occ_id = report.items[0].occurrence_id.unwrap();
    assert_eq!(
        report.notes_for_occurrence(occ_id),
        vec![ReportKind::LayerStyle {
            style: StyleKind::DropShadow
        }]
    );

    let json = serde_json::to_string(&report).unwrap();
    let restored: ImportReport = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, report);
}

#[test]
fn damaged_layer_section_salvages_and_deep_groups_flatten() {
    let mut b = PsdBuilder::new(4, 4);
    b.push_layer(LayerSpec::new("Good", 0, 0, 4, 4, PixelData::Rgba8(vec![200; 64])));
    b.composite(PixelData::Rgba8(vec![200; 64]));
    let mut raw = b.to_bytes().unwrap();

    let layer_sec_offset = psd_format::Head::from_bytes(&raw).unwrap().layer_section_offset as usize;
    let sig_pos = raw[layer_sec_offset..]
        .windows(4)
        .position(|w| w == b"8BIM")
        .unwrap()
        + layer_sec_offset;
    raw[sig_pos..sig_pos + 4].copy_from_slice(b"XXXX");
    let salvaged = default_import(&raw);
    assert!(
        salvaged
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::DamagedLayersSalvaged)
    );

    let mut deep_layers = Vec::new();
    for _ in 0..8 {
        deep_layers.push(LayerRecord {
            name: b"</Layer group>".to_vec(),
            blocks: vec![TaggedBlock::section_divider(
                SectionType::BoundingDivider,
                None,
                None,
            )],
            ..LayerRecord::default()
        });
    }
    let mut leaf = LayerRecord {
        name: b"DeepLeaf".to_vec(),
        rect: Rect::from_xywh(0, 0, 2, 2),
        blocks: vec![TaggedBlock::unicode_name("DeepLeaf")],
        ..LayerRecord::default()
    };
    for id in [0i16, 1, 2, CHANNEL_TRANSPARENCY] {
        leaf.channels.push(
            ChannelData::encode(id, Compression::Raw, &[200u8; 4], 2, 2, 8, Version::Psd)
                .unwrap(),
        );
    }
    deep_layers.push(leaf);
    for i in 0..8 {
        deep_layers.push(LayerRecord {
            name: format!("G{i}").into_bytes(),
            blocks: vec![
                TaggedBlock::unicode_name(&format!("G{i}")),
                TaggedBlock::section_divider(SectionType::OpenFolder, Some(BlendMode::Normal), None),
            ],
            ..LayerRecord::default()
        });
    }
    let header = Header {
        version: Version::Psd,
        reserved: [0; 6],
        channels: 4,
        height: 4,
        width: 4,
        depth: 8,
        color_mode: ColorMode::Rgb,
    };
    let deep_img = ImageData::encode(Compression::Raw, &[200u8; 64], &header).unwrap();
    let deep_file = PsdFile {
        header,
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: Some(LayerInfo {
            merged_alpha: true,
            layers: deep_layers,
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: deep_img,
        write_as_psb: false,
    };
    let shallow_limits = PsdImportLimits {
        max_nesting_depth: 7,
        ..PsdImportLimits::default()
    };
    let out_deep = import_psd_bytes(
        &deep_file.to_bytes().unwrap(),
        "deep.psd",
        &shallow_limits,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(
        out_deep
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::DeepGroupFlattened)
    );
}

#[test]
fn an_invalid_group_divider_keeps_the_group_contents_without_empty_structural_layers() {
    let layer = |name: &str| LayerSpec::new(name, 0, 0, 1, 1, PixelData::Rgba8(vec![9, 8, 7, 255]));
    let mut b = PsdBuilder::new(1, 1);
    b.begin_group(GroupSpec::new("Group"));
    b.push_layer(layer("A"));
    b.push_layer(layer("B"));
    b.end_group().unwrap();
    b.composite(PixelData::Rgba8(vec![9, 8, 7, 255]));
    let mut file = b.build().unwrap();
    let divider = &mut file.layer_info.as_mut().unwrap().layers[0];
    assert_eq!(divider.section_type(), SectionType::BoundingDivider);
    divider.blocks.retain(|block| &block.key != b"lsct");
    divider.blocks.push(TaggedBlock::section_divider(SectionType::Unknown(0xcafe_babe), None, None));
    let divider_name = divider.name();

    let out = default_import(&file.to_bytes().unwrap());
    let names: Vec<String> = root_occurrences(&out.document).iter().map(|occ| occ.name.to_string()).collect();
    assert_eq!(names, ["B", "A"]);
    let skipped: Vec<_> = out.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.clone().unwrap_or_default())).collect();
    assert_eq!(skipped, [(ReportKind::DamagedLayerSkipped, divider_name), (ReportKind::DamagedLayerSkipped, "Group".to_string())]);
}

#[test]
fn a_group_without_its_divider_keeps_its_clipped_layers_off_the_layer_below() {
    let layer = |name: &str, clipping: bool| LayerSpec { clipping, ..LayerSpec::new(name, 0, 0, 1, 1, PixelData::Rgba8(vec![9, 8, 7, 255])) };
    let mut b = PsdBuilder::new(1, 1);
    b.push_layer(layer("Landscape", false));
    b.begin_group(GroupSpec::new("Group"));
    b.end_group().unwrap();
    b.push_layer(layer("Light", true));
    b.composite(PixelData::Rgba8(vec![9, 8, 7, 255]));
    let mut file = b.build().unwrap();
    file.layer_info.as_mut().unwrap().layers.retain(|rec| rec.section_type() != SectionType::BoundingDivider);

    let out = default_import(&file.to_bytes().unwrap());
    let root = root_occurrences(&out.document);
    let shown: Vec<_> = root.iter().map(|occ| (occ.name.to_string(), occ.attachment, occ.visible)).collect();
    assert_eq!(shown, [("Light".to_string(), Attachment::None, false), ("Landscape".to_string(), Attachment::None, true)]);
    let reported: Vec<_> = out.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.clone().unwrap_or_default())).collect();
    assert_eq!(reported, [(ReportKind::DamagedLayerSkipped, "Group".to_string()), (ReportKind::ClippingDropped, "Light".to_string())]);

    for rec in &mut file.layer_info.as_mut().unwrap().layers {
        if rec.name() == "Group" {
            rec.clipping = 1;
        }
    }
    let out = default_import(&file.to_bytes().unwrap());
    let root = root_occurrences(&out.document);
    let shown: Vec<_> = root.iter().map(|occ| (occ.name.to_string(), occ.attachment, occ.visible)).collect();
    assert_eq!(shown, [("Light".to_string(), Attachment::Clip, true), ("Landscape".to_string(), Attachment::None, true)]);
    let light = out.document.artwork.occurrences.iter().find_map(|(h, _, occ)| (occ.name.as_ref() == "Light").then_some(h)).unwrap();
    let landscape = out.document.artwork.occurrences.iter().find_map(|(h, _, occ)| (occ.name.as_ref() == "Landscape").then_some(h));
    assert_eq!(out.document.clipping_base(light), landscape);
    let reported: Vec<_> = out.report.items.iter().map(|i| (i.kind.clone(), i.layer_name.clone().unwrap_or_default())).collect();
    assert_eq!(reported, [(ReportKind::DamagedLayerSkipped, "Group".to_string())]);
}

#[test]
fn groups_nested_past_the_graph_depth_splice_their_contents_into_the_deepest_kept_group() {
    let layer = |name: &str| LayerSpec::new(name, 0, 0, 1, 1, PixelData::Rgba8(vec![9, 8, 7, 255]));
    let mut b = PsdBuilder::new(1, 1);
    for level in 1..=130 {
        b.begin_group(GroupSpec::new(format!("G{level}")));
        if level == 70 {
            b.push_layer(layer("Mid"));
        }
    }
    b.push_layer(layer("A"));
    b.push_layer(layer("B"));
    for _ in 0..130 {
        b.end_group().unwrap();
    }
    b.push_layer(layer("Outside"));
    b.composite(PixelData::Rgba8(vec![9, 8, 7, 255]));

    let out = default_import(&b.to_bytes().unwrap());
    assert!(out.report.items.iter().any(|i| i.kind == ReportKind::DeepGroupFlattened));
    let doc = &out.document;
    let entries = |stack| {
        doc.artwork.stacks.get(stack).unwrap().entries.iter().map(|&h| doc.artwork.occurrences.get(h).unwrap()).collect::<Vec<_>>()
    };
    let names = |stack| entries(stack).iter().map(|occ| occ.name.to_string()).collect::<Vec<_>>();
    assert_eq!(names(doc.composition().result), ["Outside", "G1"]);
    let mut stack = doc.composition().result;
    let mut depth = 0;
    while let Some(inner) = entries(stack).iter().find_map(|occ| match occ.content {
        OccurrenceContent::Stack(inner) => Some(inner),
        _ => None,
    }) {
        stack = inner;
        depth += 1;
    }
    assert_eq!(depth, crate::limits::max_kept_group_depth(&PsdImportLimits::default()));
    assert_eq!(names(stack), ["B", "A", "Mid"]);
}

#[test]
fn a_hidden_group_nested_past_the_depth_limit_keeps_its_layers_hidden() {
    let layer = |name: &str| LayerSpec::new(name, 0, 0, 1, 1, PixelData::Rgba8(vec![9, 8, 7, 255]));
    let mut b = PsdBuilder::new(1, 1);
    b.begin_group(GroupSpec::new("Outer"));
    b.begin_group(GroupSpec::new("Kept"));
    b.begin_group(GroupSpec { visible: false, ..GroupSpec::new("Hidden") });
    b.begin_group(GroupSpec::new("Deepest"));
    b.push_layer(layer("Inside"));
    for _ in 0..4 {
        b.end_group().unwrap();
    }
    b.push_layer(layer("Beside"));
    b.composite(PixelData::Rgba8(vec![9, 8, 7, 255]));
    let limits = PsdImportLimits { max_nesting_depth: 6, ..PsdImportLimits::default() };
    assert_eq!(crate::limits::max_kept_group_depth(&limits), 2);

    let out = import_psd_bytes(&b.to_bytes().unwrap(), "deep.psd", &limits, &AtomicBool::new(false)).unwrap();
    let visible = |name: &str| out.document.artwork.occurrences.iter().find_map(|(_, _, occ)| (occ.name.as_ref() == name).then_some(occ.visible)).unwrap();
    assert!(!visible("Inside"));
    assert!(visible("Beside") && visible("Kept"));
    let flattened: Vec<_> = out.report.items.iter().filter(|i| i.kind == ReportKind::DeepGroupFlattened).map(|i| (i.layer_name.clone().unwrap_or_default(), i.hidden)).collect();
    assert_eq!(flattened, [("Deepest".to_string(), false), ("Hidden".to_string(), true)]);
}

#[test]
fn a_clipped_group_nested_past_the_depth_limit_keeps_the_layers_above_it_on_the_same_base() {
    let layer = |name: &str, clipping: bool, rgba: [u8; 4]| LayerSpec { clipping, ..LayerSpec::new(name, 0, 0, 1, 1, PixelData::Rgba8(rgba.to_vec())) };
    for inner in ["nothing", "an empty folder", "a lost base"] {
        let mut b = PsdBuilder::new(1, 1);
        b.begin_group(GroupSpec::new("Outer"));
        b.begin_group(GroupSpec::new("Kept"));
        b.push_layer(layer("Base", false, [255, 0, 0, 255]));
        b.begin_group(GroupSpec { visible: false, ..GroupSpec::new("Hair") });
        b.push_layer(layer("Inside", false, [0, 0, 255, 255]));
        match inner {
            "an empty folder" => {
                b.begin_group(GroupSpec::new("Empty"));
                b.end_group().unwrap();
            }
            "a lost base" => {
                b.push_layer(LayerSpec::new("Lost", 0, 0, 0, 0, PixelData::Rgba8(Vec::new())));
                b.push_layer(layer("Shine", true, [255, 255, 0, 255]));
            }
            _ => {}
        }
        b.end_group().unwrap();
        b.push_layer(layer("Light", true, [0, 255, 0, 255]));
        b.end_group().unwrap();
        b.end_group().unwrap();
        b.composite(PixelData::Rgba8(vec![0, 255, 0, 255]));
        let mut file = b.build().unwrap();
        for rec in &mut file.layer_info.as_mut().unwrap().layers {
            match rec.name().as_str() {
                "Hair" => rec.clipping = 1,
                "Lost" => rec.blocks.push(TaggedBlock::section_divider(SectionType::Unknown(0xcafe_babe), None, None)),
                _ => {}
            }
        }
        let bytes = file.to_bytes().unwrap();

        for (max_nesting_depth, hair_kept) in [(7, true), (6, false)] {
            let label = format!("{inner} in Hair, depth {max_nesting_depth}");
            let limits = PsdImportLimits { max_nesting_depth, ..PsdImportLimits::default() };
            let out = import_psd_bytes(&bytes, "hair.psd", &limits, &AtomicBool::new(false)).unwrap();
            let doc = &out.document;
            let find = |name: &str| doc.artwork.occurrences.iter().find_map(|(handle, _, occ)| (occ.name.as_ref() == name).then_some((handle, occ)));
            let (light, light_occ) = find("Light").unwrap();
            let (base, base_occ) = find("Base").unwrap();
            assert_eq!(find("Hair").is_some(), hair_kept, "{label}");
            assert_eq!((light_occ.attachment, light_occ.visible), (Attachment::Clip, true), "{label}");
            assert_eq!(doc.clipping_base(light), Some(base), "{label}");
            assert!(base_occ.visible, "{label}");
            assert_eq!(sample_paint_rgba(doc, base_occ, 0, 0), [255, 0, 0, 255], "{label}");
            assert_eq!(sample_paint_rgba(doc, light_occ, 0, 0), [0, 255, 0, 255], "{label}");
            let (inside, inside_occ) = find("Inside").unwrap();
            if !hair_kept {
                assert_eq!((inside_occ.attachment, inside_occ.visible, doc.clipping_base(inside)), (Attachment::Clip, false, Some(base)), "{label}");
            }
            if let Some((_, shine)) = find("Shine") {
                assert!(!shine.visible, "{label}");
            }
            let dropped: Vec<_> = out.report.items.iter().filter(|item| item.kind == ReportKind::ClippingDropped).map(|item| item.layer_name.clone().unwrap_or_default()).collect();
            assert_eq!(dropped, if inner == "a lost base" { vec!["Shine".to_string()] } else { Vec::new() }, "{label}");
        }
    }
}

#[test]
fn artboards_psb_damaged_layer_lut_formats_and_txt2_fonts_work() {
    let artboard_end = LayerRecord {
        name: b"</Layer group>".to_vec(),
        blocks: vec![TaggedBlock::section_divider(
            SectionType::BoundingDivider,
            None,
            None,
        )],
        ..LayerRecord::default()
    };
    let artboard_start = LayerRecord {
        name: b"Artboard 1".to_vec(),
        blocks: vec![
            TaggedBlock::unicode_name("Artboard 1"),
            TaggedBlock::section_divider(SectionType::OpenFolder, Some(BlendMode::Normal), None),
            TaggedBlock::new(*b"artb", vec![0; 8]),
        ],
        ..LayerRecord::default()
    };
    let mut damaged = LayerRecord {
        name: b"BrokenLayer".to_vec(),
        rect: Rect::from_xywh(0, 0, 4, 4),
        blocks: vec![TaggedBlock::unicode_name("BrokenLayer")],
        ..LayerRecord::default()
    };
    damaged.channels.push(ChannelData::new(0, Some(Compression::Rle), vec![0xff, 0xff]));
    damaged.channels.push(ChannelData::new(1, Some(Compression::Rle), vec![0xff, 0xff]));
    damaged.channels.push(ChannelData::new(2, Some(Compression::Rle), vec![0xff, 0xff]));

    let header = Header {
        version: Version::Psb,
        reserved: [0; 6],
        channels: 4,
        height: 4,
        width: 4,
        depth: 8,
        color_mode: ColorMode::Rgb,
    };
    let img = ImageData::encode(Compression::Raw, &[255u8; 64], &header).unwrap();
    let psb = PsdFile {
        header,
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: Some(LayerInfo {
            merged_alpha: true,
            layers: vec![damaged, artboard_end, artboard_start],
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: img,
        write_as_psb: false,
    };
    let psb_bytes = psb.to_bytes().unwrap();
    assert!(sniff_psd(&psb_bytes));
    let out = default_import(&psb_bytes);
    let kinds: Vec<_> = out.report.items.iter().map(|i| &i.kind).collect();
    assert!(kinds.contains(&&ReportKind::ArtboardAsGroup));
    assert!(kinds.contains(&&ReportKind::DamagedLayerSkipped));

    let lut_3dl = b"0 1023\n0 0 0\n0 0 4095\n0 4095 0\n0 4095 4095\n4095 0 0\n4095 0 4095\n4095 4095 0\n4095 4095 4095\n";
    let mut clrl_3dl = vec![0, 1];
    clrl_3dl.extend_from_slice(
        &VersionedDescriptor::new(
            Descriptor::new("colorLookup")
                .with("LUT3DFileName", DVal::Text(UnicodeString::new("Film.3dl")))
                .with(
                    "LUTFormat",
                    DVal::Enumerated {
                        type_id: Id::new("LUTFormatType"),
                        value: Id::new("LUTFormat3DL"),
                    },
                )
                .with("LUT3DFileData", DVal::RawData(lut_3dl.to_vec())),
        )
        .to_bytes(),
    );
    let f_3dl = single_layer_file_with_blocks(
        2,
        2,
        "Lut3dl",
        vec![TaggedBlock::new(*b"clrL", clrl_3dl)],
        false,
    );
    let out_3dl = default_import(&f_3dl.to_bytes().unwrap());
    assert!(out_3dl.report.is_clean());

    let mut look_hex = String::new();
    for b in 0..2 {
        for g in 0..2 {
            for r in 0..2 {
                for v in [r as f32, g as f32, b as f32] {
                    look_hex.push_str(&format!("{:08x}", v.to_bits().swap_bytes()));
                }
            }
        }
    }
    let look_xml = format!("<look><LUT><size>2</size><data>{look_hex}</data></LUT></look>");
    let mut clrl_look = vec![0, 1];
    clrl_look.extend_from_slice(
        &VersionedDescriptor::new(
            Descriptor::new("colorLookup")
                .with("LUT3DFileName", DVal::Text(UnicodeString::new("Look.look")))
                .with(
                    "LUTFormat",
                    DVal::Enumerated {
                        type_id: Id::new("LUTFormatType"),
                        value: Id::new("LUTFormatLOOK"),
                    },
                )
                .with("LUT3DFileData", DVal::RawData(look_xml.into_bytes())),
        )
        .to_bytes(),
    );
    let f_look = single_layer_file_with_blocks(
        2,
        2,
        "LutLook",
        vec![TaggedBlock::new(*b"clrL", clrl_look)],
        false,
    );
    let out_look = default_import(&f_look.to_bytes().unwrap());
    assert!(out_look.report.is_clean());

    let engine_no_fontset = b"<< /EngineDict << /StyleRun << /RunArray [ << /StyleSheet << /StyleSheetData << /Font 0 >> >> >> ] >> >> >>";
    let mut tysh = Vec::new();
    tysh.extend_from_slice(&1u16.to_be_bytes());
    tysh.extend_from_slice(&[0u8; 48]);
    tysh.extend_from_slice(&50u16.to_be_bytes());
    tysh.extend_from_slice(
        &VersionedDescriptor::new(
            Descriptor::new("TxLr")
                .with("EngineData", DVal::RawData(engine_no_fontset.to_vec())),
        )
        .to_bytes(),
    );
    let mut f_txt2 = single_layer_file_with_blocks(
        2,
        2,
        "GlobalFontText",
        vec![TaggedBlock::new(*b"TySh", tysh)],
        true,
    );
    f_txt2.global_blocks.push(TaggedBlock::new(
        *b"Txt2",
        b"<< /DocumentResources << /FontSet [ << /Name (SourceSerif4) >> ] >> >>".to_vec(),
    ));
    let out_txt2 = default_import(&f_txt2.to_bytes().unwrap());
    let txt_item = out_txt2
        .report
        .items
        .iter()
        .find(|i| i.kind == ReportKind::TextAsPixels)
        .unwrap();
    assert_eq!(txt_item.fonts, vec!["SourceSerif4".to_string()]);
}

pub(crate) fn synthetic_rgb_lut_icc(
    name: &str,
    version: u32,
    tables: &[[u8; 4]],
    n: usize,
    xyz: impl Fn([f64; 3]) -> [f64; 3],
) -> Vec<u8> {
    let mut lut = Vec::new();
    lut.extend_from_slice(b"mft2");
    lut.extend_from_slice(&0u32.to_be_bytes());
    lut.push(3);
    lut.push(3);
    lut.push(n as u8);
    lut.push(0);
    for v in [0x0001_0000i32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x0001_0000] {
        lut.extend_from_slice(&v.to_be_bytes());
    }
    lut.extend_from_slice(&2u16.to_be_bytes());
    lut.extend_from_slice(&2u16.to_be_bytes());
    for _ in 0..3 {
        lut.extend_from_slice(&0u16.to_be_bytes());
        lut.extend_from_slice(&u16::MAX.to_be_bytes());
    }
    for ri in 0..n {
        for gi in 0..n {
            for bi in 0..n {
                for comp in xyz([ri, gi, bi].map(|i| i as f64 / (n - 1) as f64)) {
                    let fixed = (comp * 32768.0).round().clamp(0.0, 65535.0) as u16;
                    lut.extend_from_slice(&fixed.to_be_bytes());
                }
            }
        }
    }
    for _ in 0..3 {
        lut.extend_from_slice(&0u16.to_be_bytes());
        lut.extend_from_slice(&u16::MAX.to_be_bytes());
    }

    let mut wtpt = Vec::new();
    wtpt.extend_from_slice(b"XYZ ");
    wtpt.extend_from_slice(&0u32.to_be_bytes());
    for v in [0.9642f64, 1.0, 0.8249] {
        wtpt.extend_from_slice(&((v * 65536.0).round() as i32).to_be_bytes());
    }

    let mut desc = Vec::new();
    desc.extend_from_slice(b"desc");
    desc.extend_from_slice(&0u32.to_be_bytes());
    let name = [name.as_bytes(), b"\0"].concat();
    desc.extend_from_slice(&(name.len() as u32).to_be_bytes());
    desc.extend_from_slice(&name);
    desc.extend_from_slice(&[0u8; 75]);

    let mut cprt = Vec::new();
    cprt.extend_from_slice(b"text");
    cprt.extend_from_slice(&0u32.to_be_bytes());
    cprt.extend_from_slice(b"Test\0");

    let mut tags: Vec<([u8; 4], &[u8])> = vec![(*b"desc", &desc), (*b"cprt", &cprt), (*b"wtpt", &wtpt)];
    tags.extend(tables.iter().map(|&table| (table, lut.as_slice())));

    let header_len = 128usize;
    let table_len = 4 + tags.len() * 12;
    let mut offset = header_len + table_len;
    let mut offsets = Vec::new();
    for (_, payload) in &tags {
        let aligned = (offset + 3) & !3;
        offsets.push((aligned, payload.len()));
        offset = aligned + payload.len();
    }
    let total_size = (offset + 3) & !3;

    let mut profile = vec![0u8; total_size];
    profile[0..4].copy_from_slice(&(total_size as u32).to_be_bytes());
    profile[8..12].copy_from_slice(&version.to_be_bytes());
    profile[12..16].copy_from_slice(b"mntr");
    profile[16..20].copy_from_slice(b"RGB ");
    profile[20..24].copy_from_slice(b"XYZ ");
    profile[36..40].copy_from_slice(b"acsp");
    for (i, v) in [0.9642f64, 1.0, 0.8249].into_iter().enumerate() {
        profile[68 + i * 4..72 + i * 4]
            .copy_from_slice(&((v * 65536.0).round() as i32).to_be_bytes());
    }
    profile[header_len..header_len + 4].copy_from_slice(&(tags.len() as u32).to_be_bytes());
    for (i, ((sig, payload), (off, len))) in tags.iter().zip(offsets).enumerate() {
        let entry = header_len + 4 + i * 12;
        profile[entry..entry + 4].copy_from_slice(sig);
        profile[entry + 4..entry + 8].copy_from_slice(&(off as u32).to_be_bytes());
        profile[entry + 8..entry + 12].copy_from_slice(&(len as u32).to_be_bytes());
        profile[off..off + len].copy_from_slice(payload);
    }
    profile
}

pub(crate) fn prophoto_xyz(rgb: [f64; 3]) -> [f64; 3] {
    layer_core::color::rgb::apply(RgbSpace::ProPhoto.to_xyz(), rgb)
}

fn synthetic_nonlinear_rgb_lut_icc() -> Vec<u8> {
    synthetic_rgb_lut_icc("Nonlinear LUT RGB", 0x0210_0000, &[*b"A2B0"], 3, |rgb| {
        prophoto_xyz(if rgb == [0.5; 3] { [1.0, 0.0, 0.0] } else { rgb })
    })
}

#[test]
fn a_v4_lookup_profiles_raised_black_imports_as_black_only_when_its_colorimetric_table_detects_it() {
    let lift = 0.05;
    let white = prophoto_xyz([1.0; 3]);
    for (tables, black) in [(&[*b"A2B0", *b"A2B1"][..], 0), (&[*b"A2B0"], 48)] {
        let icc = synthetic_rgb_lut_icc("Raised Black v4 RGB", 0x0440_0000, tables, 2, |rgb| {
            let xyz = prophoto_xyz(rgb);
            std::array::from_fn(|i| lift * white[i] + (1.0 - lift) * xyz[i])
        });
        let pixels = vec![0, 0, 0, 255, 255, 255, 255, 255];
        let mut builder = PsdBuilder::new(2, 1).icc_profile(icc);
        builder.push_layer(LayerSpec::new("Paint", 0, 0, 2, 1, PixelData::Rgba8(pixels.clone())));
        builder.composite(PixelData::Rgba8(pixels));
        let out = default_import(&builder.to_bytes().unwrap());
        assert_eq!(out.document.composition().color.space, RgbSpace::ProPhoto);
        let root = out.document.artwork.stacks.get(out.document.composition().result).unwrap();
        let paint = out.document.artwork.occurrences.get(root.entries[0]).unwrap();
        assert_eq!(sample_paint_rgba(&out.document, paint, 0, 0), [black, black, black, 255], "{tables:?}");
        assert_eq!(sample_paint_rgba(&out.document, paint, 1, 0), [255, 255, 255, 255], "{tables:?}");
    }
}

fn primaries_xyz(primaries: [[f64; 2]; 3], white: [f64; 2], rgb: [f64; 3]) -> [f64; 3] {
    let to_prophoto = layer_core::color::rgb::linear_rgb_transform(primaries, white, RgbSpace::ProPhoto);
    prophoto_xyz(layer_core::color::rgb::apply(to_prophoto, rgb))
}

#[test]
fn the_import_working_space_holds_the_profile_after_black_point_compensation() {
    let (primaries, white) = (RgbSpace::Srgb.primaries(), RgbSpace::Srgb.white());
    let paper = primaries_xyz(primaries, white, [1.0; 3]);
    let icc = synthetic_rgb_lut_icc("Raised black, deep shadows", 0x0440_0000, &[*b"A2B0", *b"A2B1"], 17, |rgb| {
        let (max, mean) = (rgb[0].max(rgb[1]).max(rgb[2]), (rgb[0] + rgb[1] + rgb[2]) / 3.0);
        let shadows = primaries_xyz(primaries, white, rgb.map(|v| v + 0.1 * (v - mean) * (1.0 - max)));
        std::array::from_fn(|i| 0.05 * paper[i] + 0.95 * shadows[i])
    });
    let profile = ColorProfile::Icc(icc.clone().into());
    assert_eq!(layer_color::suggested_working_space(&profile, Default::default()).unwrap(), Some(RgbSpace::Srgb));
    let header = Header { version: Version::Psd, reserved: [0; 6], channels: 3, height: 1, width: 1, depth: 8, color_mode: ColorMode::Rgb };
    let plan = crate::color::PsdColorPlan::from_header_and_icc(&header, Some(&icc)).unwrap();
    assert_eq!(plan.document_color.space, RgbSpace::ProPhoto);
}

#[test]
fn a_lookup_profile_whose_ramps_match_srgb_still_converts_through_its_table() {
    let (primaries, white) = (RgbSpace::Srgb.primaries(), RgbSpace::Srgb.white());
    let icc = synthetic_rgb_lut_icc("sRGB with a magenta bump", 0x0440_0000, &[*b"A2B0", *b"A2B1"], 33, |rgb| {
        let [r, g, b] = rgb.map(|v| RgbSpace::Srgb.decode(v));
        primaries_xyz(primaries, white, [r, g + 0.125 * (r - g).max(0.0) * (b - g).max(0.0), b])
    });
    let mut builder = PsdBuilder::new(1, 1).icc_profile(icc);
    builder.push_layer(LayerSpec::new("Paint", 0, 0, 1, 1, PixelData::Rgba8(vec![255, 0, 255, 255])));
    builder.composite(PixelData::Rgba8(vec![255, 0, 255, 255]));
    let out = default_import(&builder.to_bytes().unwrap());
    assert_eq!(out.document.composition().color.space, RgbSpace::Srgb);
    let magenta = sample_paint_rgba(&out.document, root_occurrences(&out.document)[0], 0, 0);
    assert!(magenta[0] == 255 && magenta[1].abs_diff(99) <= 2 && magenta[2] == 255, "{magenta:?}");
}

#[test]
fn a_v4_lookup_profile_holding_srgb_imports_into_srgb() {
    let srgb = (RgbSpace::Srgb.primaries(), RgbSpace::Srgb.white());
    let icc = synthetic_rgb_lut_icc("sRGB v4 lookup", 0x0440_0000, &[*b"A2B0", *b"A2B1"], 2, |rgb| {
        primaries_xyz(srgb.0, srgb.1, rgb)
    });
    let pixels = vec![64, 128, 192, 255, 255, 0, 0, 255];
    let mut builder = PsdBuilder::new(2, 1).icc_profile(icc);
    builder.push_layer(LayerSpec::new("Paint", 0, 0, 2, 1, PixelData::Rgba8(pixels.clone())));
    builder.composite(PixelData::Rgba8(pixels));
    let out = default_import(&builder.to_bytes().unwrap());
    let color = out.document.composition().color;
    assert_eq!((color.space, color.depth), (RgbSpace::Srgb, SampleDepth::U8));
    let root = out.document.artwork.stacks.get(out.document.composition().result).unwrap();
    let paint = out.document.artwork.occurrences.get(root.entries[0]).unwrap();
    let encoded = [64., 128., 192.].map(|v: f64| (RgbSpace::Srgb.encode(v / 255.) * 255.).round());
    for (actual, expected) in sample_paint_rgba(&out.document, paint, 0, 0).into_iter().zip(encoded) {
        assert!((f64::from(actual) - expected).abs() <= 1., "{actual} {expected}");
    }
    assert_eq!(sample_paint_rgba(&out.document, paint, 1, 0), [255, 0, 0, 255]);
}

#[test]
fn float_documents_keep_samples_only_for_matrix_profiles_with_built_in_primaries() {
    let header = Header { version: Version::Psd, reserved: [0; 6], channels: 3, height: 1, width: 1, depth: 32, color_mode: ColorMode::Rgb };
    let p3 = RgbSpace::DisplayP3.primaries();
    let converted = |icc: &[u8], primaries: [[f64; 2]; 3], space: RgbSpace| {
        let plan = crate::color::PsdColorPlan::from_header_and_icc(&header, Some(icc)).unwrap();
        assert_eq!(plan.document_color.space, space, "{primaries:?}");
        let crate::color::PixelConverter::FloatMatrix { matrix } = plan.converter else { panic!("{primaries:?}") };
        let expected = layer_core::color::rgb::linear_rgb_transform(primaries, RgbSpace::DisplayP3.white(), space);
        assert!(matrix.iter().flatten().zip(expected.iter().flatten()).all(|(a, b)| (a - b).abs() < 2e-3), "{matrix:?} {expected:?}");
    };
    for (blue, space) in [([0.15, 0.06], RgbSpace::DisplayP3), ([0.15, 0.057], RgbSpace::DisplayP3), ([0.1484, 0.0469], RgbSpace::ProPhoto)] {
        let primaries = [p3[0], p3[1], blue];
        let icc = synthetic_rgb_lut_icc("Linear RGB", 0x0440_0000, &[*b"A2B0", *b"A2B1"], 2, |rgb| {
            primaries_xyz(primaries, RgbSpace::DisplayP3.white(), rgb)
        });
        converted(&icc, primaries, space);
    }
    let mut icc = layer_color::profile_bytes(&ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
    let exact = crate::color::PsdColorPlan::from_header_and_icc(&header, Some(&icc)).unwrap();
    assert!(matches!(exact.converter, crate::color::PixelConverter::DirectRgb));
    assert_eq!(exact.document_color.space, RgbSpace::DisplayP3);
    let primaries = [p3[0], p3[1], [0.15, 0.057]];
    let tags = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    for (channel, tag) in [b"rXYZ", b"gXYZ", b"bXYZ"].into_iter().enumerate() {
        let entry = (0..tags).map(|i| 132 + i * 12).find(|&at| &icc[at..at + 4] == tag).unwrap();
        let at = u32::from_be_bytes(icc[entry + 4..entry + 8].try_into().unwrap()) as usize + 8;
        let colorant = primaries_xyz(primaries, RgbSpace::DisplayP3.white(), std::array::from_fn(|c| f64::from(u8::from(c == channel))));
        for (i, v) in colorant.into_iter().enumerate() {
            icc[at + i * 4..at + i * 4 + 4].copy_from_slice(&((v * 65536.).round() as i32).to_be_bytes());
        }
    }
    converted(&icc, primaries, RgbSpace::DisplayP3);
}

#[test]
fn fills_in_a_linear_srgb_float_document_keep_their_linear_colors_through_export() {
    let mut icc = layer_color::profile_bytes(&ColorProfile::Builtin(RgbSpace::Srgb)).unwrap();
    let tags = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    for tag in [b"rTRC", b"gTRC", b"bTRC"] {
        let entry = (0..tags).map(|i| 132 + i * 12).find(|&at| &icc[at..at + 4] == tag).unwrap();
        let at = u32::from_be_bytes(icc[entry + 4..entry + 8].try_into().unwrap()) as usize;
        icc[entry + 8..entry + 12].copy_from_slice(&16u32.to_be_bytes());
        icc[at..at + 16].copy_from_slice(&[b'p', b'a', b'r', b'a', 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
    }
    let linear = [[0.05f32, 0.2, 0.6], [0.9, 0.4, 0.01]];
    let color = |rgb: [f32; 3]| DVal::Descriptor(rgb_desc(f64::from(rgb[0]) * 255.0, f64::from(rgb[1]) * 255.0, f64::from(rgb[2]) * 255.0));
    let stop = |loc: i32, rgb| {
        DVal::Descriptor(Descriptor::new("Clrt").with("Lctn", DVal::Integer(loc)).with("Mdpn", DVal::Integer(50)).with("Clr ", color(rgb)))
    };
    let gradient = Descriptor::new("Grdn")
        .with("GrdF", DVal::Enumerated { type_id: Id::new("GrdF"), value: Id::new("CstS") })
        .with("Intr", DVal::Double(4096.0))
        .with("Clrs", DVal::List(vec![stop(0, linear[0]), stop(4096, linear[1])]))
        .with("Trns", DVal::List(Vec::new()));
    let gradient_fill = Descriptor::new("null")
        .with("Type", DVal::Enumerated { type_id: Id::new("GrdT"), value: Id::new("Lnr ") })
        .with("Angl", DVal::UnitFloat { unit: *b"#Ang", value: 90.0 })
        .with("Grad", DVal::Descriptor(gradient));
    let fill = |name: &str, key: [u8; 4], desc: Descriptor| LayerRecord {
        name: name.as_bytes().to_vec(),
        blocks: vec![TaggedBlock::unicode_name(name), TaggedBlock::new(key, VersionedDescriptor::new(desc).to_bytes())],
        ..LayerRecord::default()
    };
    let file = PsdFile {
        header: Header { version: Version::Psd, reserved: [0; 6], channels: 3, height: 4, width: 4, depth: 32, color_mode: ColorMode::Rgb },
        color_mode_data: Vec::new(),
        resources: vec![ImageResource::new(res_ids::ICC_PROFILE, icc)],
        layer_info: Some(LayerInfo {
            layers: vec![
                fill("Solid", *b"SoCo", Descriptor::new("null").with("Clr ", color(linear[0]))),
                fill("Gradient", *b"GdFl", gradient_fill),
            ],
            merged_alpha: false,
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, [0.5f32; 48].iter().flat_map(|v| v.to_be_bytes()).collect()),
        write_as_psb: false,
    };
    let imported = default_import(&file.to_bytes().unwrap());
    let color = imported.document.composition().color;
    assert_eq!((color.space, color.depth), (RgbSpace::Srgb, SampleDepth::F32));
    let encoded = |rgb: [f32; 3]| rgb.map(|v| RgbSpace::Srgb.encode(f64::from(v)) as f32);
    for outcome in [&imported, &export_and_reimport(&imported)] {
        let effect = |name: &str, key: &str| {
            let occurrence = root_occurrences(&outcome.document).into_iter().find(|o| o.name.as_ref() == name).unwrap();
            let OccurrenceContent::Effect(handle) = occurrence.content else { panic!("{name}: {:?}", outcome.report.items) };
            effect_param(outcome.document.artwork.effects.get(handle).unwrap(), key).cloned().unwrap()
        };
        let layer_core::EffectValue::Color(solid) = effect("Solid", "color") else { panic!("solid fill color") };
        let layer_core::EffectValue::Gradient(ramp) = effect("Gradient", "gradient") else { panic!("gradient fill") };
        let ends = [ramp.sample(0.0, RgbSpace::Srgb).unwrap(), ramp.sample(1.0, RgbSpace::Srgb).unwrap()];
        for (rendered, expected) in [(solid, linear[0]), (ends[0], linear[0]), (ends[1], linear[1])] {
            let expected = encoded(expected);
            assert!(rendered.rgba[..3].iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-3), "{:?} vs {expected:?}", rendered.rgba);
        }
        let middle = ramp.sample(0.5, RgbSpace::Srgb).unwrap().linear_in(RgbSpace::Srgb).unwrap();
        let average: [f32; 3] = std::array::from_fn(|c| (linear[0][c] + linear[1][c]) / 2.0);
        assert!(middle[..3].iter().zip(average).all(|(a, b)| (a - b).abs() < 2e-3), "{middle:?} vs {average:?}");
    }
}

fn synthetic_linear_gray_icc() -> Vec<u8> {
    let mut ktrc = Vec::new();
    ktrc.extend_from_slice(b"curv");
    ktrc.extend_from_slice(&0u32.to_be_bytes());
    ktrc.extend_from_slice(&0u32.to_be_bytes());

    let mut wtpt = Vec::new();
    wtpt.extend_from_slice(b"XYZ ");
    wtpt.extend_from_slice(&0u32.to_be_bytes());
    for v in [0.9642f64, 1.0, 0.8249] {
        wtpt.extend_from_slice(&((v * 65536.0).round() as i32).to_be_bytes());
    }

    let mut desc = Vec::new();
    desc.extend_from_slice(b"desc");
    desc.extend_from_slice(&0u32.to_be_bytes());
    let name = b"Linear Gray\0";
    desc.extend_from_slice(&(name.len() as u32).to_be_bytes());
    desc.extend_from_slice(name);
    desc.extend_from_slice(&[0u8; 75]);

    let mut cprt = Vec::new();
    cprt.extend_from_slice(b"text");
    cprt.extend_from_slice(&0u32.to_be_bytes());
    cprt.extend_from_slice(b"Test\0");

    let tags: [([u8; 4], &[u8]); 4] = [
        (*b"desc", &desc),
        (*b"cprt", &cprt),
        (*b"wtpt", &wtpt),
        (*b"kTRC", &ktrc),
    ];
    let header_len = 128usize;
    let table_len = 4 + tags.len() * 12;
    let mut offset = header_len + table_len;
    let mut offsets = Vec::new();
    for (_, payload) in &tags {
        let aligned = (offset + 3) & !3;
        offsets.push((aligned, payload.len()));
        offset = aligned + payload.len();
    }
    let total_size = (offset + 3) & !3;

    let mut profile = vec![0u8; total_size];
    profile[0..4].copy_from_slice(&(total_size as u32).to_be_bytes());
    profile[8..12].copy_from_slice(&0x0210_0000u32.to_be_bytes());
    profile[12..16].copy_from_slice(b"mntr");
    profile[16..20].copy_from_slice(b"GRAY");
    profile[20..24].copy_from_slice(b"XYZ ");
    profile[36..40].copy_from_slice(b"acsp");
    for (i, v) in [0.9642f64, 1.0, 0.8249].into_iter().enumerate() {
        profile[68 + i * 4..72 + i * 4]
            .copy_from_slice(&((v * 65536.0).round() as i32).to_be_bytes());
    }
    profile[header_len..header_len + 4].copy_from_slice(&(tags.len() as u32).to_be_bytes());
    for (i, ((sig, payload), (off, len))) in tags.iter().zip(offsets).enumerate() {
        let entry = header_len + 4 + i * 12;
        profile[entry..entry + 4].copy_from_slice(sig);
        profile[entry + 4..entry + 8].copy_from_slice(&(off as u32).to_be_bytes());
        profile[entry + 8..entry + 12].copy_from_slice(&(len as u32).to_be_bytes());
        profile[off..off + len].copy_from_slice(payload);
    }
    profile
}

fn make_rect_records(
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
    operation: i16,
    ccw: bool,
) -> Vec<PathRecord> {
    let corners = if ccw {
        [(left, top), (left, bottom), (right, bottom), (right, top)]
    } else {
        [(left, top), (right, top), (right, bottom), (left, bottom)]
    };
    polygon_records(&corners, operation, 1)
}

fn effect_param<'a>(
    eff: &'a layer_core::EffectApplication,
    key: &str,
) -> Option<&'a layer_core::EffectValue> {
    let idx = eff
        .program
        .parameters
        .iter()
        .position(|p| p.key.as_ref() == key)?;
    eff.values.get(idx)
}

fn sample_mask_u8(
    doc: &layer_core::Document,
    occ: &layer_core::Occurrence,
    doc_x: i64,
    doc_y: i64,
) -> u8 {
    let mask_use = occ.mask.as_ref().expect("occurrence has mask");
    let cov = doc.artwork.coverage.get(mask_use.source).unwrap();
    let origin = if mask_use.linked {
        [
            occ.offset[0] + mask_use.offset[0],
            occ.offset[1] + mask_use.offset[1],
        ]
    } else {
        mask_use.offset
    };
    let lx = doc_x - origin[0];
    let ly = doc_y - origin[1];
    let default_q = (cov.default_coverage.clamp(0.0, 1.0) * 255.0).round() as u8;
    if lx < 0 || ly < 0 || lx >= i64::from(cov.domain[0]) || ly >= i64::from(cov.domain[1]) {
        return default_q;
    }
    let tx = (lx as u32) / layer_core::raster::TILE_SIZE;
    let ty = (ly as u32) / layer_core::raster::TILE_SIZE;
    let rx = (lx as usize) % (layer_core::raster::TILE_SIZE as usize);
    let ry = (ly as usize) % (layer_core::raster::TILE_SIZE as usize);
    let key = TileKey {
        plane: RasterPlane::Mask,
        coordinate: [tx, ty],
    };
    let Some(data) = cov.raster.try_data().map(|r| r.unwrap()) else {
        return default_q;
    };
    let Some(tile) = data.tiles.get(&key) else {
        return default_q;
    };
    let raw = tile.wait_backing().unwrap().decode_on_worker().unwrap();
    raw[ry * (layer_core::raster::TILE_SIZE as usize) + rx]
}

#[test]
fn b1_decoded_memory_admission_checks_smart_union_flattened_and_default_budget() {
    let default_limits = PsdImportLimits::default();
    let finite_budget = crate::limits::effective_memory_budget(&default_limits);
    assert!(finite_budget > 0 && finite_budget <= default_limits.project.raster_bytes);

    let mut sold_bytes = b"soLD".to_vec();
    sold_bytes.extend_from_slice(&4u32.to_be_bytes());
    let sold_desc = Descriptor::new("placedLayer")
        .with("placed", DVal::Text(UnicodeString::new("far-smart")))
        .with(
            "filterFX",
            DVal::Descriptor(
                Descriptor::new("filterFXStyle")
                    .with("enab", DVal::Boolean(true))
                    .with("filterMaskEnable", DVal::Boolean(true))
                    .with(
                        "filterFXList",
                        DVal::List(vec![DVal::Descriptor(
                            Descriptor::new("filterFX").with("enab", DVal::Boolean(true)),
                        )]),
                    ),
            ),
        );
    sold_bytes.extend_from_slice(&VersionedDescriptor::new(sold_desc).to_bytes());
    let mut smart_file = single_layer_file_with_blocks(
        64,
        64,
        "FarSmart",
        vec![TaggedBlock::new(*b"SoLd", sold_bytes)],
        true,
    );
    if let Some(li) = smart_file.layer_info.as_mut() {
        let rec = &mut li.layers[0];
        rec.rect = Rect::from_xywh(0, 0, 2, 2);
        for ch in &mut rec.channels {
            ch.data = vec![200; 4];
            ch.compression = Some(Compression::Raw);
        }
    }
    let plane_2x2 = |val: u8| {
        psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[val; 4], 2, 2, 8)
            .unwrap()
    };
    let fe = psd_format::filter_effects::FilterEffects {
        version: 1,
        items: vec![psd_format::filter_effects::FilterEffectsItem {
            id: "far-smart".into(),
            version: 1,
            rect: Rect::from_xywh(3000, 3000, 2, 2),
            depth: 8,
            max_channels: 3,
            slots: vec![
                Some(plane_2x2(10)),
                Some(plane_2x2(20)),
                Some(plane_2x2(30)),
                None,
                Some(plane_2x2(255)),
            ],
            mask: Some((Rect::from_xywh(0, 0, 2, 2), plane_2x2(128))),
        }],
    };
    smart_file
        .global_blocks
        .push(TaggedBlock::new(*b"FEid", fe.to_bytes()));
    let smart_bytes = smart_file.to_bytes().unwrap();

    let mut dim_limits = PsdImportLimits::default();
    dim_limits.project.dimension = 2048;
    let dim_err = import_psd_bytes(&smart_bytes, "far.psd", &dim_limits, &AtomicBool::new(false))
        .unwrap_err();
    assert!(matches!(dim_err, PsdImportError::UnsupportedDimension { .. }));

    let mut tight_mem = PsdImportLimits::default();
    tight_mem.project.raster_bytes = 2 * 1024 * 1024;
    let mem_err = import_psd_bytes(&smart_bytes, "far.psd", &tight_mem, &AtomicBool::new(false))
        .unwrap_err();
    assert!(matches!(mem_err, PsdImportError::MemoryLimitExceeded { .. }));

    let mut flat_b = PsdBuilder::new(64, 64);
    flat_b.push_layer(LayerSpec::new(
        "L",
        0,
        0,
        64,
        64,
        PixelData::Rgba8(vec![180; 64 * 64 * 4]),
    ));
    flat_b.composite(PixelData::Rgba8(vec![180; 64 * 64 * 4]));
    let flat_bytes = flat_b.to_bytes().unwrap();

    let tiny_file_limit = PsdImportLimits {
        max_file_bytes: 32,
        ..PsdImportLimits::default()
    };
    let file_err = import_psd_flattened_image(&flat_bytes, &tiny_file_limit, &AtomicBool::new(false))
        .unwrap_err();
    assert!(matches!(file_err, PsdImportError::MemoryLimitExceeded { .. }));

    let mut tiny_mem_limit = PsdImportLimits::default();
    tiny_mem_limit.project.raster_bytes = 1024;
    let flat_mem_err =
        import_psd_flattened_image(&flat_bytes, &tiny_mem_limit, &AtomicBool::new(false))
            .unwrap_err();
    assert!(matches!(
        flat_mem_err,
        PsdImportError::MemoryLimitExceeded { .. }
    ));
}

#[test]
fn b2_padded_soco_descriptor_imports_and_corrupt_soco_falls_back_to_pixels() {
    let mut padded_soco =
        VersionedDescriptor::new(Descriptor::new("null").with("Clr ", DVal::Descriptor(rgb_desc(255.0, 64.0, 0.0))))
            .to_bytes();
    padded_soco.extend_from_slice(&[0u8, 0u8]);
    let padded_file = single_layer_file_with_blocks(
        4,
        4,
        "PaddedFill",
        vec![TaggedBlock::new(*b"SoCo", padded_soco)],
        false,
    );
    let out = default_import(&padded_file.to_bytes().unwrap());
    assert!(out.report.is_clean());
    let root = out
        .document
        .artwork
        .stacks
        .get(out.document.composition().result)
        .unwrap();
    assert_eq!(root.entries.len(), 1);
    let occ = out.document.artwork.occurrences.get(root.entries[0]).unwrap();
    assert!(matches!(occ.content, OccurrenceContent::Effect(_)));

    let corrupt_with_px = single_layer_file_with_blocks(
        4,
        4,
        "CorruptFill",
        vec![TaggedBlock::new(*b"SoCo", vec![0, 0, 0, 16, 0xff, 0xff])],
        true,
    );
    let out_fb = default_import(&corrupt_with_px.to_bytes().unwrap());
    let root_fb = out_fb
        .document
        .artwork
        .stacks
        .get(out_fb.document.composition().result)
        .unwrap();
    assert_eq!(root_fb.entries.len(), 1);
    let occ_fb = out_fb
        .document
        .artwork
        .occurrences
        .get(root_fb.entries[0])
        .unwrap();
    assert!(matches!(occ_fb.content, OccurrenceContent::Paint(_)));
    assert!(
        out_fb
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::SolidFillAsPixels)
    );
}

#[test]
fn b3_masks_evaluate_enabled_inversion_and_damaged_channels_independently() {
    let left_half = make_rect_path(0.0, 0.0, 0.5, 1.0, 1);
    let mut disabled_user_file = single_layer_file_with_blocks(
        8,
        8,
        "DisabledUserWithVector",
        vec![vmsk_block(&left_half, 0)],
        true,
    );
    if let Some(li) = disabled_user_file.layer_info.as_mut() {
        let rec = &mut li.layers[0];
        rec.mask = MaskData::Mask(LayerMask {
            rect: Rect::from_xywh(0, 0, 8, 8),
            default_color: 0,
            flags: 2,
            parameters: None,
            real: None,
            trailing: Vec::new(),
            real_first: true,
        });
        rec.channels.push(
            ChannelData::encode(CHANNEL_USER_MASK, Compression::Raw, &[0u8; 64], 8, 8, 8, Version::Psd)
                .unwrap(),
        );
    }
    let out_dis = default_import(&disabled_user_file.to_bytes().unwrap());
    let root_dis = out_dis
        .document
        .artwork
        .stacks
        .get(out_dis.document.composition().result)
        .unwrap();
    let occ_dis = out_dis
        .document
        .artwork
        .occurrences
        .get(root_dis.entries[0])
        .unwrap();
    let mask_dis = occ_dis.mask.as_ref().unwrap();
    assert!(mask_dis.enabled);
    assert!(!mask_dis.inverted);
    assert_eq!(sample_mask_u8(&out_dis.document, occ_dis, 1, 4), 255);
    assert_eq!(sample_mask_u8(&out_dis.document, occ_dis, 6, 4), 0);

    let mut inv_user_pixels = vec![0u8; 64];
    for y in 0..4 {
        for x in 0..8 {
            inv_user_pixels[y * 8 + x] = 255;
        }
    }
    let mut inv_user_file = single_layer_file_with_blocks(
        8,
        8,
        "InvertedUserWithVector",
        vec![vmsk_block(&left_half, 0)],
        true,
    );
    if let Some(li) = inv_user_file.layer_info.as_mut() {
        let rec = &mut li.layers[0];
        rec.mask = MaskData::Mask(LayerMask {
            rect: Rect::from_xywh(0, 0, 8, 8),
            default_color: 0,
            flags: 4,
            parameters: None,
            real: None,
            trailing: Vec::new(),
            real_first: true,
        });
        rec.channels.push(
            ChannelData::encode(
                CHANNEL_USER_MASK,
                Compression::Raw,
                &inv_user_pixels,
                8,
                8,
                8,
                Version::Psd,
            )
            .unwrap(),
        );
    }
    let out_inv = default_import(&inv_user_file.to_bytes().unwrap());
    let root_inv = out_inv
        .document
        .artwork
        .stacks
        .get(out_inv.document.composition().result)
        .unwrap();
    let occ_inv = out_inv
        .document
        .artwork
        .occurrences
        .get(root_inv.entries[0])
        .unwrap();
    assert!(!occ_inv.mask.as_ref().unwrap().inverted);
    assert_eq!(sample_mask_u8(&out_inv.document, occ_inv, 1, 6), 255);
    assert_eq!(sample_mask_u8(&out_inv.document, occ_inv, 6, 6), 0);
    assert_eq!(sample_mask_u8(&out_inv.document, occ_inv, 1, 1), 0);

    let mut dmg_mask_file = single_layer_file_with_blocks(8, 8, "DamagedMask", Vec::new(), true);
    if let Some(li) = dmg_mask_file.layer_info.as_mut() {
        let rec = &mut li.layers[0];
        rec.mask = MaskData::Mask(LayerMask {
            rect: Rect::from_xywh(0, 0, 8, 8),
            default_color: 255,
            flags: 0,
            parameters: None,
            real: None,
            trailing: Vec::new(),
            real_first: true,
        });
        rec.channels.push(ChannelData {
            id: CHANNEL_USER_MASK,
            compression: Some(Compression::Rle),
            data: vec![0xff, 0xff],
            stored: None,
        });
    }
    let out_dmg = default_import(&dmg_mask_file.to_bytes().unwrap());
    let root_dmg = out_dmg
        .document
        .artwork
        .stacks
        .get(out_dmg.document.composition().result)
        .unwrap();
    let occ_dmg = out_dmg
        .document
        .artwork
        .occurrences
        .get(root_dmg.entries[0])
        .unwrap();
    assert!(occ_dmg.mask.is_none());
    assert!(
        out_dmg
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::DamagedMaskSkipped)
    );
}

#[test]
fn b4_vector_mask_intersect_compound_hole_and_off_canvas_feather_bounds() {
    let mut intersect_records = make_rect_records(0.0, 0.0, 1.0, 1.0, 1, false);
    intersect_records.extend(make_rect_records(0.25, 0.25, 0.75, 0.75, 3, false));
    let intersect_file = single_layer_file_with_blocks(
        16,
        16,
        "Intersect",
        vec![vmsk_block(&PathData { records: intersect_records }, 0)],
        true,
    );
    let out_int = default_import(&intersect_file.to_bytes().unwrap());
    let root_int = out_int
        .document
        .artwork
        .stacks
        .get(out_int.document.composition().result)
        .unwrap();
    let occ_int = out_int
        .document
        .artwork
        .occurrences
        .get(root_int.entries[0])
        .unwrap();
    assert_eq!(sample_mask_u8(&out_int.document, occ_int, 8, 1), 0);
    assert_eq!(sample_mask_u8(&out_int.document, occ_int, 8, 14), 0);
    assert_eq!(sample_mask_u8(&out_int.document, occ_int, 8, 8), 255);

    let mut hole_records = make_rect_records(0.125, 0.125, 0.875, 0.875, 1, false);
    hole_records.extend(make_rect_records(0.3125, 0.3125, 0.6875, 0.6875, -1, true));
    let hole_file = single_layer_file_with_blocks(
        16,
        16,
        "Donut",
        vec![vmsk_block(&PathData { records: hole_records }, 0)],
        true,
    );
    let out_hole = default_import(&hole_file.to_bytes().unwrap());
    let root_hole = out_hole
        .document
        .artwork
        .stacks
        .get(out_hole.document.composition().result)
        .unwrap();
    let occ_hole = out_hole
        .document
        .artwork
        .occurrences
        .get(root_hole.entries[0])
        .unwrap();
    assert_eq!(sample_mask_u8(&out_hole.document, occ_hole, 3, 8), 255);
    assert_eq!(sample_mask_u8(&out_hole.document, occ_hole, 8, 8), 0);

    let offcanvas_path = make_rect_path(-1.0, 0.125, -0.25, 0.625, 1);
    let mut offcanvas_file = single_layer_file_with_blocks(
        16,
        16,
        "OffCanvasFeather",
        vec![vmsk_block(&offcanvas_path, 0)],
        true,
    );
    if let Some(li) = offcanvas_file.layer_info.as_mut() {
        li.layers[0].mask = MaskData::Mask(LayerMask {
            rect: Rect::default(),
            default_color: 255,
            flags: 8 | LayerMask::FLAG_PARAMETERS,
            parameters: Some(MaskParameters {
                flags: 8,
                user_density: None,
                user_feather: None,
                vector_density: None,
                vector_feather: Some(2.0),
            }),
            real: None,
            trailing: Vec::new(),
            real_first: true,
        });
    }
    let out_off = default_import(&offcanvas_file.to_bytes().unwrap());
    let root_off = out_off
        .document
        .artwork
        .stacks
        .get(out_off.document.composition().result)
        .unwrap();
    let occ_off = out_off
        .document
        .artwork
        .occurrences
        .get(root_off.entries[0])
        .unwrap();
    let mask_use = occ_off.mask.as_ref().unwrap();
    assert!(mask_use.offset[0] <= -22);
    assert!(sample_mask_u8(&out_off.document, occ_off, -10, 6) > 200);
    let halo = sample_mask_u8(&out_off.document, occ_off, -17, 6);
    assert!(halo > 0 && halo < 255, "expected feathered halo, got {halo}");
}

pub(crate) fn sample_paint_rgba(doc: &layer_core::Document, occ: &layer_core::Occurrence, doc_x: i64, doc_y: i64) -> [u8; 4] {
    let OccurrenceContent::Paint(handle) = occ.content else { panic!("expected paint occurrence") };
    let paint = doc.artwork.paint.get(handle).unwrap();
    let lx = doc_x - occ.offset[0];
    let ly = doc_y - occ.offset[1];
    if lx < 0 || ly < 0 || lx >= i64::from(paint.domain[0]) || ly >= i64::from(paint.domain[1]) {
        return [0, 0, 0, 0];
    }
    let tx = (lx as u32) / TILE_SIZE;
    let ty = (ly as u32) / TILE_SIZE;
    let rx = (lx as usize) % (TILE_SIZE as usize);
    let ry = (ly as usize) % (TILE_SIZE as usize);
    let key = TileKey { plane: RasterPlane::Color, coordinate: [tx, ty] };
    let Some(data) = paint.raster.try_data().map(|r| r.unwrap()) else { return [0, 0, 0, 0] };
    let Some(tile) = data.tiles.get(&key) else { return [0, 0, 0, 0] };
    let raw = tile.wait_backing().unwrap().decode_on_worker().unwrap();
    let sample = doc.composition().color.depth.bytes();
    let idx = (ry * (TILE_SIZE as usize) + rx) * 4 * sample;
    std::array::from_fn(|c| match sample {
        1 => raw[idx + c],
        _ => ((u32::from(u16::from_le_bytes([raw[idx + 2 * c], raw[idx + 2 * c + 1]])) + 128) / 257) as u8,
    })
}

fn root_occurrences(doc: &layer_core::Document) -> Vec<&layer_core::Occurrence> {
    let root = doc.artwork.stacks.get(doc.composition().result).unwrap();
    root.entries
        .iter()
        .map(|&handle| doc.artwork.occurrences.get(handle).unwrap())
        .collect()
}

#[test]
fn shape_with_softened_vector_mask_keeps_its_fill_outside_the_path() {
    let import_softened = |vector_density: Option<u8>, vector_feather: Option<f64>| {
        let mut file = single_layer_file_with_blocks(
            8,
            8,
            "Softened",
            vec![
                vmsk_block(&make_rect_path(0.25, 0.25, 0.75, 0.75, 1), 0),
                soco_block(255.0, 0.0, 0.0),
            ],
            true,
        );
        file.layer_info.as_mut().unwrap().layers[0].mask = MaskData::Mask(LayerMask {
            rect: Rect::default(),
            default_color: 0,
            flags: 8 | LayerMask::FLAG_PARAMETERS,
            parameters: Some(MaskParameters {
                flags: u8::from(vector_density.is_some()) << 2
                    | u8::from(vector_feather.is_some()) << 3,
                user_density: None,
                user_feather: None,
                vector_density,
                vector_feather,
            }),
            real: None,
            trailing: Vec::new(),
            real_first: true,
        });
        let out = default_import(&file.to_bytes().unwrap());
        let kinds: Vec<_> = out.report.items.iter().map(|i| i.kind.clone()).collect();
        assert!(!kinds.contains(&ReportKind::ShapeAsPixels), "{kinds:?}");
        assert!(kinds.contains(&ReportKind::MaskFeatherOrDensityApplied), "{kinds:?}");
        assert!(matches!(
            root_occurrences(&out.document)[0].content,
            OccurrenceContent::Effect(_)
        ));
        out
    };

    let tinted = import_softened(Some(204), None);
    let occ = root_occurrences(&tinted.document)[0];
    assert_eq!(sample_mask_u8(&tinted.document, occ, 4, 4), 255);
    assert_eq!(sample_mask_u8(&tinted.document, occ, 0, 0), 51);
    assert_eq!(sample_mask_u8(&tinted.document, occ, -40, 30), 51);

    let feathered = import_softened(None, Some(1.0));
    let occ = root_occurrences(&feathered.document)[0];
    let edge = sample_mask_u8(&feathered.document, occ, 1, 4);
    assert!(edge > 0 && edge < 128, "expected a feathered edge, got {edge}");
}

fn shape_fill_covers(out: &crate::PsdImportOutcome, point: [f64; 2]) -> bool {
    let OccurrenceContent::Vector(handle) = root_occurrences(&out.document)[0].content else {
        panic!("expected a vector shape, report {:?}", out.report.items);
    };
    let vector = out.document.artwork.vectors.get(handle).unwrap();
    vector.paths().any(|(_, item)| item.hit(point, 0.0))
}

#[test]
fn combined_shape_components_fill_their_union() {
    let mut records = make_rect_records(0.125, 0.125, 0.625, 0.625, 1, false);
    records.extend(make_rect_records(0.375, 0.375, 0.875, 0.875, 1, true));
    let file = single_layer_file_with_blocks(
        16,
        16,
        "Combined",
        vec![vmsk_block(&PathData { records }, 0), soco_block(255.0, 0.0, 0.0)],
        true,
    );
    let out = default_import(&file.to_bytes().unwrap());
    assert!(out.report.is_clean(), "{:?}", out.report.items);
    for inside in [[4.0, 4.0], [8.0, 8.0], [12.0, 12.0]] {
        assert!(shape_fill_covers(&out, inside), "{inside:?} should be filled");
    }
    assert!(!shape_fill_covers(&out, [2.0, 14.0]));
}

#[test]
fn shape_whose_stored_pixels_lie_elsewhere_keeps_them_where_they_are() {
    let mut file = single_layer_file_with_blocks(
        16,
        16,
        "Moved",
        vec![
            vmsk_block(&make_rect_path(0.25, 0.25, 0.75, 0.75, 1), 0),
            soco_block(0.0, 0.0, 0.0),
        ],
        false,
    );
    let rec = &mut file.layer_info.as_mut().unwrap().layers[0];
    rec.rect = Rect::from_xywh(200, 120, 4, 4);
    for id in [0i16, 1, 2, CHANNEL_TRANSPARENCY] {
        rec.channels.push(
            ChannelData::encode(id, Compression::Raw, &[255u8; 16], 4, 4, 8, Version::Psd).unwrap(),
        );
    }
    let out = default_import(&file.to_bytes().unwrap());
    assert!(
        out.report.items.iter().any(|i| i.kind == ReportKind::ShapeAsPixels),
        "{:?}",
        out.report.items
    );
    let occ = root_occurrences(&out.document)[0];
    assert!(matches!(occ.content, OccurrenceContent::Paint(_)));
    assert_eq!(occ.offset, [200, 120]);
}

#[test]
fn shape_stroke_widths_in_points_follow_the_document_resolution() {
    let stroke_width = |width: DVal| {
        let mut file = single_layer_file_with_blocks(
            16,
            16,
            "Outlined",
            vec![
                vmsk_block(&make_rect_path(0.25, 0.25, 0.75, 0.75, 1), 0),
                soco_block(255.0, 0.0, 0.0),
                centered_stroke_vstk(true, width),
            ],
            true,
        );
        file.resources.push(ImageResource::new(
            res_ids::RESOLUTION_INFO,
            ResolutionInfo::from_dpi(300.0).to_bytes(),
        ));
        let out = default_import(&file.to_bytes().unwrap());
        let OccurrenceContent::Vector(handle) = root_occurrences(&out.document)[0].content else {
            panic!("expected a vector shape, report {:?}", out.report.items);
        };
        let vector = out.document.artwork.vectors.get(handle).unwrap();
        let (_, item) = vector.paths().next().unwrap();
        item.style.strokes().next().unwrap().width
    };
    let points = stroke_width(DVal::UnitFloat { unit: *b"#Pnt", value: 6.0 });
    assert!((points - 25.0).abs() < 1e-9, "{points}");
    assert_eq!(stroke_width(DVal::UnitFloat { unit: *b"#Pxl", value: 6.0 }), 6.0);
}

#[test]
fn lone_exclusion_paths_keep_their_strokes() {
    let rect = |l: f64, t: f64, r: f64, b: f64| polygon_records(&[(l, t), (r, t), (r, b), (l, b)], 0, 0);
    let open_line = polygon_records(&[(0.25, 0.5), (0.75, 0.5)], 0, 0)
        .into_iter()
        .map(|r| PathRecord {
            selector: if r.selector == selector::CLOSED_LENGTH { selector::OPEN_LENGTH } else { selector::OPEN_KNOT_UNLINKED },
            ..r
        })
        .collect();
    let compound = [rect(0.1, 0.1, 0.6, 0.6), rect(0.4, 0.4, 0.9, 0.9)].concat();
    let strokes = |records: Vec<PathRecord>, fill_enabled: bool| {
        let file = single_layer_file_with_blocks(
            16,
            16,
            "Panel",
            vec![
                vmsk_block(&PathData { records }, 0),
                soco_block(255.0, 255.0, 255.0),
                centered_stroke_vstk(fill_enabled, DVal::Double(2.0)),
            ],
            false,
        );
        let out = default_import(&file.to_bytes().unwrap());
        let OccurrenceContent::Vector(handle) = root_occurrences(&out.document)[0].content else {
            return None;
        };
        let vector = out.document.artwork.vectors.get(handle).unwrap();
        Some(vector.paths().map(|(_, item)| item.style.strokes().count()).sum::<usize>())
    };
    assert_eq!(strokes(open_line, false), Some(1));
    assert_eq!(strokes(rect(0.25, 0.25, 0.75, 0.75), true), Some(1));
    assert_eq!(strokes(compound, true), None);
}

#[test]
fn self_crossing_paths_use_the_recorded_fill_rule() {
    let star = [(0.5, 0.0), (0.2, 1.0), (1.0, 0.4), (0.0, 0.4), (0.8, 1.0)];
    let center = [16.0, 18.0];
    let tip = [16.0, 3.0];
    let star_file = |fill_rule: u16, blocks: Vec<TaggedBlock>| {
        let mut all = vec![vmsk_block(
            &PathData {
                records: polygon_records(&star, 1, fill_rule),
            },
            0,
        )];
        all.extend(blocks);
        default_import(&single_layer_file_with_blocks(32, 32, "Star", all, true).to_bytes().unwrap())
    };

    let even_odd = star_file(1, vec![soco_block(0.0, 0.0, 0.0)]);
    assert!(even_odd.report.is_clean(), "{:?}", even_odd.report.items);
    assert!(shape_fill_covers(&even_odd, tip));
    assert!(!shape_fill_covers(&even_odd, center));

    let nonzero = star_file(2, vec![soco_block(0.0, 0.0, 0.0)]);
    assert!(shape_fill_covers(&nonzero, tip));
    assert!(shape_fill_covers(&nonzero, center));

    let unrecorded = star_file(0, vec![soco_block(0.0, 0.0, 0.0)]);
    assert!(
        unrecorded
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::ShapeAsPixels)
    );

    let masked = star_file(1, Vec::new());
    let occ = root_occurrences(&masked.document)[0];
    assert_eq!(sample_mask_u8(&masked.document, occ, 16, 3), 255);
    assert_eq!(sample_mask_u8(&masked.document, occ, 16, 18), 0);
}

#[test]
fn b5_color_lookup_lut3d_fields_grayscale_levels_and_cmyk_adjustments() {
    let cube = b"TITLE \"Real\"\nLUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
    let mut clrl_real = vec![0, 1];
    clrl_real.extend_from_slice(
        &VersionedDescriptor::new(
            Descriptor::new("colorLookup")
                .with("LUT3DFileName", DVal::Text(UnicodeString::new("Real.cube")))
                .with(
                    "LUTFormat",
                    DVal::Enumerated {
                        type_id: Id::new("LUTFormatType"),
                        value: Id::new("LUTFormatCUBE"),
                    },
                )
                .with("LUT3DFileData", DVal::RawData(cube.to_vec())),
        )
        .to_bytes(),
    );
    let out_real = default_import(
        &single_layer_file_with_blocks(
            4,
            4,
            "LutReal",
            vec![TaggedBlock::new(*b"clrL", clrl_real)],
            false,
        )
        .to_bytes()
        .unwrap(),
    );
    assert!(out_real.report.is_clean());

    let mut clrl_profile_only = vec![0, 1];
    clrl_profile_only.extend_from_slice(
        &VersionedDescriptor::new(
            Descriptor::new("colorLookup").with("profile", DVal::RawData(cube.to_vec())),
        )
        .to_bytes(),
    );
    let out_prof = default_import(
        &single_layer_file_with_blocks(
            4,
            4,
            "LutProfile",
            vec![TaggedBlock::new(*b"clrL", clrl_profile_only)],
            false,
        )
        .to_bytes()
        .unwrap(),
    );
    assert!(out_prof.report.items.iter().any(|i| {
        i.kind == ReportKind::UnsupportedAdjustment {
            key: "clrL".into(),
        }
    }));

    let mut gray_levl = vec![0u8, 2];
    for rec in [
        [0i16, 255, 0, 255, 100],
        [51, 255, 0, 255, 100],
        [0, 255, 0, 255, 100],
        [0, 255, 0, 255, 100],
    ] {
        for v in rec {
            gray_levl.extend_from_slice(&v.to_be_bytes());
        }
    }
    let gray_file = PsdFile {
        header: Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: 1,
            height: 4,
            width: 4,
            depth: 8,
            color_mode: ColorMode::Grayscale,
        },
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: Some(LayerInfo {
            layers: vec![LayerRecord {
                name: b"GrayLevels".to_vec(),
                blocks: vec![
                    TaggedBlock::unicode_name("GrayLevels"),
                    TaggedBlock::new(*b"levl", gray_levl),
                ],
                ..LayerRecord::default()
            }],
            merged_alpha: false,
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, vec![128; 16]),
        write_as_psb: false,
    };
    let out_gray = default_import(&gray_file.to_bytes().unwrap());
    let root_g = out_gray
        .document
        .artwork
        .stacks
        .get(out_gray.document.composition().result)
        .unwrap();
    let occ_g = out_gray
        .document
        .artwork
        .occurrences
        .get(root_g.entries[0])
        .unwrap();
    let OccurrenceContent::Effect(eff_h) = occ_g.content else {
        panic!("expected levels effect");
    };
    let eff = out_gray.document.artwork.effects.get(eff_h).unwrap();
    for k in ["red_black", "green_black", "blue_black"] {
        let Some(layer_core::EffectValue::Number(v)) = effect_param(eff, k) else {
            panic!("missing {k}");
        };
        assert!((*v - 51.0 / 255.0).abs() < 1e-3, "{k} was {v}");
    }

    let mut cmyk_levl = vec![0u8, 2];
    for rec in [
        [0i16, 255, 0, 255, 100],
        [0, 255, 0, 255, 100],
        [0, 255, 0, 255, 100],
        [0, 255, 0, 255, 100],
        [40, 220, 0, 255, 100],
    ] {
        for v in rec {
            cmyk_levl.extend_from_slice(&v.to_be_bytes());
        }
    }
    let mut cmyk_mixr = vec![0, 1, 0, 0];
    for row in [
        [100i16, 0, 0, 0, 0],
        [0, 100, 0, 0, 0],
        [0, 0, 100, 0, 0],
        [0, 0, 0, 50, 10],
    ] {
        for v in row {
            cmyk_mixr.extend_from_slice(&v.to_be_bytes());
        }
    }
    let cmyk_file = PsdFile {
        header: Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: 4,
            height: 4,
            width: 4,
            depth: 8,
            color_mode: ColorMode::Cmyk,
        },
        color_mode_data: Vec::new(),
        resources: vec![ImageResource::new(res_ids::ICC_PROFILE, synthetic_cmyk_icc())],
        layer_info: Some(LayerInfo {
            layers: vec![
                LayerRecord {
                    name: b"CmykLevels".to_vec(),
                    blocks: vec![
                        TaggedBlock::unicode_name("CmykLevels"),
                        TaggedBlock::new(*b"levl", cmyk_levl),
                    ],
                    ..LayerRecord::default()
                },
                LayerRecord {
                    name: b"CmykMixer".to_vec(),
                    blocks: vec![
                        TaggedBlock::unicode_name("CmykMixer"),
                        TaggedBlock::new(*b"mixr", cmyk_mixr),
                    ],
                    ..LayerRecord::default()
                },
            ],
            merged_alpha: false,
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, vec![255; 64]),
        write_as_psb: false,
    };
    let out_cmyk = default_import(&cmyk_file.to_bytes().unwrap());
    assert!(out_cmyk.report.items.iter().any(|i| {
        i.kind == ReportKind::UnsupportedAdjustment {
            key: "levl".into(),
        }
    }));
    assert!(out_cmyk.report.items.iter().any(|i| {
        i.kind == ReportKind::UnsupportedAdjustment {
            key: "mixr".into(),
        }
    }));
}

#[test]
fn sf6_lab_merged_composite_unmattes_white_in_lab_space() {
    let mut lab_merged = Vec::new();
    lab_merged.extend_from_slice(&[127u8; 4]);
    lab_merged.extend_from_slice(&[128u8; 4]);
    lab_merged.extend_from_slice(&[128u8; 4]);
    lab_merged.extend_from_slice(&[128u8; 4]);
    let lab_layer = LayerRecord {
        rect: Rect::from_xywh(0, 0, 2, 2),
        channels: vec![
            ChannelData::encode(0, Compression::Raw, &[0u8; 4], 2, 2, 8, Version::Psd).unwrap(),
            ChannelData::encode(1, Compression::Raw, &[128u8; 4], 2, 2, 8, Version::Psd).unwrap(),
            ChannelData::encode(2, Compression::Raw, &[128u8; 4], 2, 2, 8, Version::Psd).unwrap(),
            ChannelData::encode(CHANNEL_TRANSPARENCY, Compression::Raw, &[128u8; 4], 2, 2, 8, Version::Psd).unwrap(),
        ],
        name: b"LabBlack".to_vec(),
        blocks: vec![TaggedBlock::unicode_name("LabBlack")],
        ..LayerRecord::default()
    };
    let lab_file = PsdFile {
        header: Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: 4,
            height: 2,
            width: 2,
            depth: 8,
            color_mode: ColorMode::Lab,
        },
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: Some(LayerInfo {
            layers: vec![lab_layer],
            merged_alpha: true,
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, lab_merged),
        write_as_psb: false,
    };
    let lab_bytes = lab_file.to_bytes().unwrap();
    let out = default_import(&lab_bytes);
    let saved = out.saved_composite.expect("has saved composite");
    let first_u16_pixel = |raw: Vec<u8>| -> [u16; 4] { std::array::from_fn(|i| u16::from_le_bytes([raw[2 * i], raw[2 * i + 1]])) };
    let raw = first_u16_pixel(saved.image.tiles.get(&[0, 0]).unwrap().decode_on_worker().unwrap());
    assert!(raw[..3].iter().all(|&v| v <= 3 * 257), "expected black unmatted Lab pixel, got {raw:?}");
    assert_eq!(raw[3], 128 * 257);

    let flat = import_psd_flattened_image(
        &lab_bytes,
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let flat_raw = first_u16_pixel(flat.image.tiles.get(&[0, 0]).unwrap().decode_on_worker().unwrap());
    assert!(flat_raw[..3].iter().all(|&v| v <= 3 * 257), "{flat_raw:?}");
    assert_eq!(flat_raw[3], 128 * 257);
}

fn lab8_ramps_file(width: u32) -> PsdFile {
    let ramp: Vec<u8> = (0..width).map(|x| (x * 255 / (width - 1)) as u8).collect();
    let flat = vec![128u8; width as usize];
    let planes = [[&ramp, &flat, &flat], [&flat, &ramp, &flat], [&flat, &flat, &ramp]];
    let header = Header { version: Version::Psd, reserved: [0; 6], channels: 3, height: 3, width, depth: 8, color_mode: ColorMode::Lab };
    let merged: Vec<u8> = (0..3).flat_map(|channel| planes.iter().flat_map(move |row| row[channel].iter().copied())).collect();
    PsdFile {
        image_data: ImageData::encode(Compression::Raw, &merged, &header).unwrap(),
        header,
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: None,
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        write_as_psb: false,
    }
}

#[test]
fn eight_bit_lab_ramps_keep_every_level_in_prophoto() {
    let flat = import_psd_flattened_image(&lab8_ramps_file(256).to_bytes().unwrap(), &PsdImportLimits::default(), &AtomicBool::new(false)).unwrap();
    let raw = flat.image.tiles.get(&[0, 0]).unwrap().decode_on_worker().unwrap();
    let sample = flat.color.depth.bytes();
    for (row, channel) in ["L*", "a*", "b*"].into_iter().enumerate() {
        let levels: std::collections::BTreeSet<&[u8]> = raw.chunks_exact(4 * sample).skip(row * 256).take(256).map(|px| &px[..3 * sample]).collect();
        assert_eq!(levels.len(), 256, "{channel} ramp in {:?}", flat.color);
    }
    assert_eq!(flat.color, layer_core::color::DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 });
}

#[test]
fn import_estimates_count_eight_bit_sources_stored_at_sixteen_bits() {
    let file = lab8_ramps_file(4096);
    let plan = crate::color::PsdColorPlan::from_header_and_icc(&file.header, None).unwrap();
    assert_eq!(plan.document_color.depth, SampleDepth::U16);
    let sixteen = Header { depth: 16, ..file.header };
    assert_eq!(
        crate::limits::estimate_merged_working_bytes(&file.header, plan.document_color.depth),
        crate::limits::estimate_merged_working_bytes(&sixteen, SampleDepth::U16) - 4096 * 3 * 3,
    );
    let needed = crate::limits::estimate_import_bytes(&file, plan.document_color.depth, true);
    assert!(needed > crate::limits::estimate_import_bytes(&file, SampleDepth::U8, true));
    let bytes = file.to_bytes().unwrap();
    let mut limits = PsdImportLimits::default();
    limits.project.raster_bytes = needed - 1;
    assert!(matches!(
        import_psd_bytes(&bytes, "lab.psd", &limits, &AtomicBool::new(false)),
        Err(PsdImportError::MemoryLimitExceeded { estimated_bytes, .. }) if estimated_bytes == needed
    ));
    limits.project.raster_bytes = needed;
    import_psd_bytes(&bytes, "lab.psd", &limits, &AtomicBool::new(false)).unwrap();

    let merged = crate::limits::estimate_merged_working_bytes(&file.header, SampleDepth::U16);
    let flattened = |raster_bytes| {
        let limits = PsdImportLimits { project: layer_core::ProjectLimits { raster_bytes, ..layer_core::ProjectLimits::for_import() }, ..PsdImportLimits::default() };
        crate::import_psd_flattened_image_from_reader(&mut std::io::Cursor::new(&bytes), &limits, &AtomicBool::new(false))
    };
    assert!(matches!(flattened(merged), Err(PsdImportError::MemoryLimitExceeded { .. })));
    assert_eq!(flattened(merged + bytes.len() as u64).unwrap().color.depth, SampleDepth::U16);
}

fn flat_rgb8_merge_second_pixel(planes: [[u8; 2]; 4], pairs: usize, resources: Vec<ImageResource>) -> [[u8; 4]; 2] {
    let file = PsdFile {
        header: Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: 4,
            height: 1,
            width: 2 * pairs as u32,
            depth: 8,
            color_mode: ColorMode::Rgb,
        },
        color_mode_data: Vec::new(),
        resources,
        layer_info: None,
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, planes.iter().flat_map(|pair| pair.repeat(pairs)).collect()),
        write_as_psb: false,
    };
    let out = default_import(&file.to_bytes().unwrap());
    let saved = out.saved_composite.expect("has saved composite").image.tiles.get(&[0, 0]).unwrap().decode_on_worker().unwrap();
    let root = out.document.artwork.stacks.get(out.document.composition().result).unwrap();
    let OccurrenceContent::Paint(paint) = out.document.artwork.occurrences.get(root.entries[0]).unwrap().content else {
        panic!("expected paint");
    };
    let layer = out.document.artwork.paint.get(paint).unwrap().raster.try_data().unwrap().unwrap().tiles
        .get(&TileKey { plane: RasterPlane::Color, coordinate: [0, 0] })
        .unwrap()
        .wait_backing()
        .unwrap()
        .decode_on_worker()
        .unwrap();
    [saved[4..8].try_into().unwrap(), layer[4..8].try_into().unwrap()]
}

#[test]
fn rgb8_merge_removes_white_matte_only_when_its_pixels_show_one() {
    let photoshop = || vec![psd_format::resources::version_info_resource(true)];
    let cases = [
        ("straight edge", [[80, 80], [80, 80], [80, 80], [255, 200]], 16, Vec::new(), [80, 80, 80, 200]),
        ("straight edge too short to tell", [[80, 80], [80, 80], [80, 80], [255, 200]], 15, Vec::new(), [32, 32, 32, 200]),
        ("Photoshop matte", [[80, 80], [80, 80], [80, 80], [255, 200]], 16, photoshop(), [32, 32, 32, 200]),
        ("matted edge", [[0, 55], [0, 55], [0, 55], [255, 200]], 16, Vec::new(), [0, 0, 0, 200]),
        ("darker than a matte", [[100, 100], [100, 100], [100, 100], [255, 64]], 1, photoshop(), [100, 100, 100, 64]),
    ];
    for (case, planes, pairs, resources, expected) in cases {
        assert_eq!(flat_rgb8_merge_second_pixel(planes, pairs, resources), [expected; 2], "{case}");
    }
}

#[test]
fn unmarked_fourth_plane_reads_as_transparency_only_without_channel_metadata() {
    let import = |planes: [[u8; 2]; 4], resources: Vec<ImageResource>| {
        let layer = LayerRecord {
            rect: Rect::from_xywh(1, 0, 1, 1),
            channels: [0i16, 1, 2, CHANNEL_TRANSPARENCY]
                .map(|id| ChannelData::encode(id, Compression::Raw, &[255], 1, 1, 8, Version::Psd).unwrap())
                .to_vec(),
            name: b"Sprite".to_vec(),
            blocks: vec![TaggedBlock::unicode_name("Sprite")],
            ..LayerRecord::default()
        };
        let file = PsdFile {
            header: Header {
                version: Version::Psd,
                reserved: [0; 6],
                channels: 4,
                height: 1,
                width: 2,
                depth: 8,
                color_mode: ColorMode::Rgb,
            },
            color_mode_data: Vec::new(),
            resources,
            layer_info: Some(LayerInfo {
                layers: vec![layer],
                merged_alpha: false,
                padding: None,
            }),
            layer_info_placement: psd_format::LayerInfoPlacement::Section,
            global_layer_mask: None,
            global_blocks: Vec::new(),
            layer_mask_trailing: Vec::new(),
            image_data: ImageData::new(Compression::Raw, planes.concat()),
            write_as_psb: false,
        };
        let out = default_import(&file.to_bytes().unwrap());
        let saved = out.saved_composite.expect("has saved composite").image.tiles.get(&[0, 0]).unwrap().decode_on_worker().unwrap();
        (saved[3], out.document.artwork.selections.len())
    };
    let sprite = [[0, 200], [0, 10], [0, 10], [0, 255]];
    let named = || vec![ImageResource::new(res_ids::ALPHA_NAMES, b"\x07Alpha 1".to_vec())];
    assert_eq!(import(sprite, Vec::new()), (0, 0));
    assert_eq!(import(sprite, named()), (255, 1));
    assert_eq!(import([[30, 0], [0, 0], [0, 0], [0, 0]], Vec::new()), (255, 1));
    assert_eq!(import([[0, 200], [0, 10], [0, 10], [255, 255]], Vec::new()), (255, 1));
}

#[test]
fn sf7_f32_preserves_values_above_65504_and_rejects_nonlinear_32bit_lut_profile() {
    let mut planes = Vec::new();
    for val in [100_000.0f32, 2.5, 0.5] {
        planes.extend_from_slice(&val.to_be_bytes());
    }
    let layer_32 = LayerRecord {
        rect: Rect::from_xywh(0, 0, 1, 1),
        channels: vec![
            ChannelData::encode(0, Compression::Raw, &100_000.0f32.to_be_bytes(), 1, 1, 32, Version::Psd).unwrap(),
            ChannelData::encode(1, Compression::Raw, &2.5f32.to_be_bytes(), 1, 1, 32, Version::Psd).unwrap(),
            ChannelData::encode(2, Compression::Raw, &0.5f32.to_be_bytes(), 1, 1, 32, Version::Psd).unwrap(),
            ChannelData::encode(CHANNEL_TRANSPARENCY, Compression::Raw, &1.0f32.to_be_bytes(), 1, 1, 32, Version::Psd).unwrap(),
        ],
        name: b"Bright".to_vec(),
        blocks: vec![TaggedBlock::unicode_name("Bright")],
        ..LayerRecord::default()
    };
    let hdr_file = PsdFile {
        header: Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: 3,
            height: 1,
            width: 1,
            depth: 32,
            color_mode: ColorMode::Rgb,
        },
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: Some(LayerInfo {
            layers: vec![layer_32],
            merged_alpha: false,
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, planes.clone()),
        write_as_psb: false,
    };
    let out_hdr = default_import(&hdr_file.to_bytes().unwrap());
    let root = out_hdr
        .document
        .artwork
        .stacks
        .get(out_hdr.document.composition().result)
        .unwrap();
    let occ = out_hdr
        .document
        .artwork
        .occurrences
        .get(root.entries[0])
        .unwrap();
    let OccurrenceContent::Paint(ph) = occ.content else {
        panic!("expected paint");
    };
    let paint = out_hdr.document.artwork.paint.get(ph).unwrap();
    let paint_data = paint.raster.try_data().unwrap().unwrap();
    let tile = paint_data
        .tiles
        .get(&TileKey {
            plane: RasterPlane::Color,
            coordinate: [0, 0],
        })
        .unwrap();
    let decoded = tile.wait_backing().unwrap().decode_on_worker().unwrap();
    let r = f32::from_le_bytes([decoded[0], decoded[1], decoded[2], decoded[3]]);
    assert!((r - 100_000.0).abs() < 1e-1, "expected 100000.0, got {r}");

    let lut_hdr_file = PsdFile {
        header: Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: 3,
            height: 1,
            width: 1,
            depth: 32,
            color_mode: ColorMode::Rgb,
        },
        color_mode_data: Vec::new(),
        resources: vec![ImageResource::new(
            res_ids::ICC_PROFILE,
            synthetic_nonlinear_rgb_lut_icc(),
        )],
        layer_info: None,
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, planes),
        write_as_psb: false,
    };
    let err = import_psd_bytes(
        &lut_hdr_file.to_bytes().unwrap(),
        "nonlinear.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(err, PsdImportError::UnsupportedColorProfile(_)));
}

#[test]
fn sf8_swatch_redfloat_tagged_gray_and_phfl_v3_d50_scale() {
    let float_soco = VersionedDescriptor::new(
        Descriptor::new("null").with(
            "Clr ",
            DVal::Descriptor(
                Descriptor::new("RGBC")
                    .with("redFloat", DVal::Double(0.25))
                    .with("greenFloat", DVal::Double(0.5))
                    .with("blueFloat", DVal::Double(0.75)),
            ),
        ),
    )
    .to_bytes();
    let out_rf = default_import(
        &single_layer_file_with_blocks(
            4,
            4,
            "FloatFill",
            vec![TaggedBlock::new(*b"SoCo", float_soco)],
            false,
        )
        .to_bytes()
        .unwrap(),
    );
    let root_rf = out_rf
        .document
        .artwork
        .stacks
        .get(out_rf.document.composition().result)
        .unwrap();
    let occ_rf = out_rf
        .document
        .artwork
        .occurrences
        .get(root_rf.entries[0])
        .unwrap();
    let OccurrenceContent::Effect(eh_rf) = occ_rf.content else {
        panic!("expected solid_color");
    };
    let Some(layer_core::EffectValue::Color(c_rf)) =
        effect_param(out_rf.document.artwork.effects.get(eh_rf).unwrap(), "color")
    else {
        panic!("missing color");
    };
    assert!((c_rf.rgba[0] - 0.25).abs() < 1e-3);
    assert!((c_rf.rgba[1] - 0.5).abs() < 1e-3);
    assert!((c_rf.rgba[2] - 0.75).abs() < 1e-3);

    let gray_soco = VersionedDescriptor::new(
        Descriptor::new("null").with(
            "Clr ",
            DVal::Descriptor(Descriptor::new("Grsc").with("Gry ", DVal::Double(50.0))),
        ),
    )
    .to_bytes();
    let tagged_gray_file = PsdFile {
        header: Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: 1,
            height: 2,
            width: 2,
            depth: 8,
            color_mode: ColorMode::Grayscale,
        },
        color_mode_data: Vec::new(),
        resources: vec![ImageResource::new(
            res_ids::ICC_PROFILE,
            synthetic_linear_gray_icc(),
        )],
        layer_info: Some(LayerInfo {
            layers: vec![LayerRecord {
                name: b"LinearGrayFill".to_vec(),
                blocks: vec![
                    TaggedBlock::unicode_name("LinearGrayFill"),
                    TaggedBlock::new(*b"SoCo", gray_soco),
                ],
                ..LayerRecord::default()
            }],
            merged_alpha: false,
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, vec![128; 4]),
        write_as_psb: false,
    };
    let out_gr = default_import(&tagged_gray_file.to_bytes().unwrap());
    let root_gr = out_gr
        .document
        .artwork
        .stacks
        .get(out_gr.document.composition().result)
        .unwrap();
    let occ_gr = out_gr
        .document
        .artwork
        .occurrences
        .get(root_gr.entries[0])
        .unwrap();
    let OccurrenceContent::Effect(eh_gr) = occ_gr.content else {
        panic!("expected solid_color");
    };
    let Some(layer_core::EffectValue::Color(c_gr)) =
        effect_param(out_gr.document.artwork.effects.get(eh_gr).unwrap(), "color")
    else {
        panic!("missing color");
    };
    let expected_srgb_mid = RgbSpace::Srgb.encode(0.5) as f32;
    assert!(
        (c_gr.rgba[0] - expected_srgb_mid).abs() < 0.03,
        "expected linear 0.5 encoded in sRGB (~{expected_srgb_mid}), got {}",
        c_gr.rgba[0]
    );

    let mut phfl = vec![0, 3];
    for v in [15548i32, 12029, 0] {
        phfl.extend_from_slice(&v.to_be_bytes());
    }
    phfl.extend_from_slice(&25u32.to_be_bytes());
    phfl.push(1);
    let out_pf = default_import(
        &single_layer_file_with_blocks(4, 4, "Warm85", vec![TaggedBlock::new(*b"phfl", phfl)], false)
            .to_bytes()
            .unwrap(),
    );
    let root_pf = out_pf
        .document
        .artwork
        .stacks
        .get(out_pf.document.composition().result)
        .unwrap();
    let occ_pf = out_pf
        .document
        .artwork
        .occurrences
        .get(root_pf.entries[0])
        .unwrap();
    let OccurrenceContent::Effect(eh_pf) = occ_pf.content else {
        panic!("expected photo_filter");
    };
    let Some(layer_core::EffectValue::Color(c_pf)) =
        effect_param(out_pf.document.artwork.effects.get(eh_pf).unwrap(), "color")
    else {
        panic!("missing color");
    };
    let r8 = (c_pf.rgba[0] * 255.0).round() as i32;
    let g8 = (c_pf.rgba[1] * 255.0).round() as i32;
    let b8 = (c_pf.rgba[2] * 255.0).round() as i32;
    assert!((r8 - 0xEC).abs() <= 2 && (g8 - 0x8A).abs() <= 2 && b8 <= 2, "got #{r8:02X}{g8:02X}{b8:02X}");
}

#[test]
fn sf9_close_match_bc_posterize_threshold_and_clamped_ranges_reported() {
    let bc_150 = VersionedDescriptor::new(
        Descriptor::new("BrgC")
            .with("Brgh", DVal::Integer(150))
            .with("Cntr", DVal::Integer(0))
            .with("useLegacy", DVal::Boolean(false)),
    )
    .to_bytes();
    let out_bc = default_import(
        &single_layer_file_with_blocks(4, 4, "BC150", vec![TaggedBlock::new(*b"CgEd", bc_150)], false)
            .to_bytes()
            .unwrap(),
    );
    assert!(
        out_bc
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::CloseMatchBrightnessContrast)
    );
    assert!(out_bc.report.items.iter().any(|i| {
        i.kind == ReportKind::AdjustmentRangeClamped {
            adjustment: "Brightness/Contrast".into(),
        }
    }));

    let bw_250 = VersionedDescriptor::new(
        Descriptor::new("BanW").with("Rd  ", DVal::Integer(250)),
    )
    .to_bytes();
    let out_bw = default_import(
        &single_layer_file_with_blocks(4, 4, "BW250", vec![TaggedBlock::new(*b"blwh", bw_250)], false)
            .to_bytes()
            .unwrap(),
    );
    assert!(out_bw.report.items.iter().any(|i| {
        i.kind == ReportKind::AdjustmentRangeClamped {
            adjustment: "Black & White".into(),
        }
    }));
}

#[test]
fn a_layer_with_only_alpha_and_one_color_plane_in_an_rgb_file_opens_as_gray() {
    let gray_alpha = [(0u8, 255u8), (90, 200), (180, 0), (255, 128), (40, 255), (220, 60)];
    let pixels: Vec<u8> = gray_alpha.iter().flat_map(|&(g, a)| [g, g, g, a]).collect();
    let mut b = PsdBuilder::new(3, 2);
    b.push_layer(LayerSpec::new("Sketch", 0, 0, 3, 2, PixelData::Rgba8(pixels.clone())));
    b.composite(PixelData::Rgba8(pixels));
    let rgb = b.build().unwrap();
    let with_layout = |keep: &[i16]| {
        let mut file = rgb.clone();
        file.layer_info.as_mut().unwrap().layers[0].channels.retain(|ch| keep.contains(&ch.id));
        file
    };
    let color_tile = |file: &PsdFile| {
        let out = default_import(&file.to_bytes().unwrap());
        let paint = root_occurrences(&out.document).iter().find_map(|occ| match occ.content {
            OccurrenceContent::Paint(handle) => Some(handle),
            _ => None,
        })?;
        let data = out.document.artwork.paint.get(paint).unwrap().raster.try_data().unwrap().unwrap();
        let tile = data.tiles.get(&TileKey { plane: RasterPlane::Color, coordinate: [0, 0] })?;
        let tile = tile.wait_backing().unwrap().decode_on_worker().unwrap();
        let row_bytes = layer_core::raster::TILE_SIZE as usize * 4;
        let layer_rows: Vec<u8> = tile.chunks(row_bytes).take(2).flat_map(|row| row[..12].to_vec()).collect();
        Some((layer_rows, out.report.items.len()))
    };

    assert_eq!(color_tile(&with_layout(&[-1, 0])), color_tile(&rgb));
    assert_eq!(color_tile(&with_layout(&[-1, 0, 1])), None);
    let mut broken = with_layout(&[-1, 0]);
    let gray_plane = broken.layer_info.as_mut().unwrap().layers[0].channels.iter_mut().find(|ch| ch.id == 0).unwrap();
    gray_plane.data.pop();
    assert_eq!(color_tile(&broken), None);
}

#[test]
fn sf10_missing_color_plane_damaged_merged_channels_and_unknown_blocks_on_typed_layers() {
    let mut sold_bytes = b"soLD".to_vec();
    sold_bytes.extend_from_slice(&4u32.to_be_bytes());
    sold_bytes.extend_from_slice(
        &VersionedDescriptor::new(Descriptor::new("placedLayer")).to_bytes(),
    );
    let mut smart_missing_b = single_layer_file_with_blocks(
        4,
        4,
        "BrokenSmart",
        vec![TaggedBlock::new(*b"SoLd", sold_bytes)],
        true,
    );
    if let Some(li) = smart_missing_b.layer_info.as_mut() {
        li.layers[0].channels.retain(|ch| ch.id != 2);
    }
    let out_sb = default_import(&smart_missing_b.to_bytes().unwrap());
    assert!(
        out_sb
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::DamagedLayerSkipped)
    );
    assert!(
        !out_sb
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::SmartObjectAsPixels)
    );

    let mut dmg_merged_file = single_layer_file_with_blocks(4, 4, "Paint", Vec::new(), true);
    dmg_merged_file.header.channels = 4;
    dmg_merged_file.image_data = ImageData::new(Compression::Rle, vec![0xff, 0xff]);
    let out_dm = default_import(&dmg_merged_file.to_bytes().unwrap());
    let root_dm = out_dm
        .document
        .artwork
        .stacks
        .get(out_dm.document.composition().result)
        .unwrap();
    assert_eq!(root_dm.entries.len(), 1);
    assert!(out_dm.report.items.iter().any(|i| {
        matches!(&i.kind, ReportKind::DamagedChannelsSkipped { count, channels } if *count >= 1 && !channels.is_empty())
    }));

    let unknown_on_soco = single_layer_file_with_blocks(
        4,
        4,
        "UnknownTyped",
        vec![soco_block(10.0, 20.0, 30.0), TaggedBlock::new(*b"zzZZ", vec![1, 2, 3, 4])],
        false,
    );
    let out_unk = default_import(&unknown_on_soco.to_bytes().unwrap());
    assert!(out_unk.report.items.iter().any(|i| {
        i.kind == ReportKind::UnrecognizedLayerDataKeptPixels {
            key: "zzZZ".into(),
        }
    }));
}

#[test]
fn sf11_feathered_mask_blur_honors_cancellation() {
    let mut samples = vec![0.5f32; 64 * 64];
    let cancelled = AtomicBool::new(true);
    let err = crate::vector::apply_mask_density_and_feather(
        &mut samples,
        64,
        64,
        0.0,
        1.0,
        4.0,
        1024 * 1024,
        &cancelled,
    )
    .unwrap_err();
    assert!(matches!(err, PsdImportError::Cancelled));
}

#[test]
fn sf12_gradient_map_decodes_lab_and_rejects_unknown_stop_spaces() {
    let mut grdm_lab = vec![0, 1, 0, 0];
    grdm_lab.extend_from_slice(&0u32.to_be_bytes());
    grdm_lab.extend_from_slice(&2u16.to_be_bytes());
    for (loc, l_val) in [(0u32, 0u16), (4096, 10000)] {
        grdm_lab.extend_from_slice(&loc.to_be_bytes());
        grdm_lab.extend_from_slice(&50u32.to_be_bytes());
        grdm_lab.extend_from_slice(&7u16.to_be_bytes());
        grdm_lab.extend_from_slice(&l_val.to_be_bytes());
        grdm_lab.extend_from_slice(&0u16.to_be_bytes());
        grdm_lab.extend_from_slice(&0u16.to_be_bytes());
        grdm_lab.extend_from_slice(&0u16.to_be_bytes());
        grdm_lab.extend_from_slice(&0u16.to_be_bytes());
    }
    grdm_lab.extend_from_slice(&0u16.to_be_bytes());

    let out_lab = default_import(
        &single_layer_file_with_blocks(
            4,
            4,
            "LabGrad",
            vec![TaggedBlock::new(*b"grdm", grdm_lab)],
            false,
        )
        .to_bytes()
        .unwrap(),
    );
    let root = out_lab
        .document
        .artwork
        .stacks
        .get(out_lab.document.composition().result)
        .unwrap();
    let occ = out_lab.document.artwork.occurrences.get(root.entries[0]).unwrap();
    let OccurrenceContent::Effect(eh) = occ.content else {
        panic!("expected gradient_map");
    };
    let Some(layer_core::EffectValue::Gradient(grad)) =
        effect_param(out_lab.document.artwork.effects.get(eh).unwrap(), "gradient")
    else {
        panic!("missing gradient");
    };
    let white_stop = grad.stops.last().unwrap().color.rgba;
    assert!(
        white_stop[0] > 0.95 && white_stop[1] > 0.95 && white_stop[2] > 0.95,
        "expected Lab white stop, got {white_stop:?}"
    );

    let mut grdm_unknown = vec![0, 1, 0, 0];
    grdm_unknown.extend_from_slice(&0u32.to_be_bytes());
    grdm_unknown.extend_from_slice(&2u16.to_be_bytes());
    for loc in [0u32, 4096] {
        grdm_unknown.extend_from_slice(&loc.to_be_bytes());
        grdm_unknown.extend_from_slice(&50u32.to_be_bytes());
        grdm_unknown.extend_from_slice(&99u16.to_be_bytes());
        grdm_unknown.extend_from_slice(&[0u8; 10]);
    }
    grdm_unknown.extend_from_slice(&0u16.to_be_bytes());
    let out_unk = default_import(
        &single_layer_file_with_blocks(
            4,
            4,
            "UnknownGrad",
            vec![TaggedBlock::new(*b"grdm", grdm_unknown)],
            false,
        )
        .to_bytes()
        .unwrap(),
    );
    assert!(out_unk.report.items.iter().any(|i| {
        i.kind == ReportKind::UnsupportedAdjustment {
            key: "grdm".into(),
        }
    }));
}

#[test]
fn sf13_smart_filter_defaults_to_enabled_and_reports_missing_cache() {
    let mut sold_defaults = b"soLD".to_vec();
    sold_defaults.extend_from_slice(&4u32.to_be_bytes());
    sold_defaults.extend_from_slice(
        &VersionedDescriptor::new(
            Descriptor::new("placedLayer")
                .with("placed", DVal::Text(UnicodeString::new("def-smart")))
                .with(
                    "filterFX",
                    DVal::Descriptor(
                        Descriptor::new("filterFXStyle")
                            .with("filterMaskExtendWithWhite", DVal::Boolean(false))
                            .with(
                                "filterFXList",
                                DVal::List(vec![DVal::Descriptor(Descriptor::new("filterFX"))]),
                            ),
                    ),
                ),
        )
        .to_bytes(),
    );
    let mut smart_file = single_layer_file_with_blocks(
        2,
        1,
        "SmartDefaults",
        vec![TaggedBlock::new(*b"SoLd", sold_defaults.clone())],
        true,
    );
    let fe = psd_format::filter_effects::FilterEffects {
        version: 1,
        items: vec![psd_format::filter_effects::FilterEffectsItem {
            id: "def-smart".into(),
            version: 1,
            rect: Rect::from_xywh(0, 0, 2, 1),
            depth: 8,
            max_channels: 3,
            slots: vec![
                Some(psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[15, 15], 2, 1, 8).unwrap()),
                Some(psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[25, 25], 2, 1, 8).unwrap()),
                Some(psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[35, 35], 2, 1, 8).unwrap()),
                None,
                Some(psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[255, 255], 2, 1, 8).unwrap()),
            ],
            mask: Some((
                Rect::from_xywh(0, 0, 2, 1),
                psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[255, 0], 2, 1, 8).unwrap(),
            )),
        }],
    };
    smart_file
        .global_blocks
        .push(TaggedBlock::new(*b"FEid", fe.to_bytes()));
    let out_mix = default_import(&smart_file.to_bytes().unwrap());
    let root = out_mix
        .document
        .artwork
        .stacks
        .get(out_mix.document.composition().result)
        .unwrap();
    let occ = out_mix.document.artwork.occurrences.get(root.entries[0]).unwrap();
    let OccurrenceContent::Paint(ph) = occ.content else {
        panic!("expected paint");
    };
    let tile = out_mix
        .document
        .artwork
        .paint
        .get(ph)
        .unwrap()
        .raster
        .try_data()
        .unwrap()
        .unwrap()
        .tiles
        .get(&TileKey {
            plane: RasterPlane::Color,
            coordinate: [0, 0],
        })
        .unwrap()
        .wait_backing()
        .unwrap()
        .decode_on_worker()
        .unwrap();
    assert_eq!(tile[4], 15);
    assert_eq!(tile[5], 25);
    assert_eq!(tile[6], 35);

    let missing_cache = single_layer_file_with_blocks(
        2,
        1,
        "MissingCacheSmart",
        vec![TaggedBlock::new(*b"SoLd", sold_defaults)],
        true,
    );
    let out_miss = default_import(&missing_cache.to_bytes().unwrap());
    assert!(
        out_miss
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::SmartFilterMaskNotApplied)
    );
}

#[test]
fn sf14_salvaged_placeholder_file_returns_no_merged_image() {
    let mut b = PsdBuilder::new(4, 4);
    b.push_layer(LayerSpec::new("L", 0, 0, 4, 4, PixelData::Rgba8(vec![100; 64])));
    b.composite(PixelData::Rgba8(vec![100; 64]));
    let mut file = PsdFile::from_bytes(&b.to_bytes().unwrap()).unwrap();
    let mut vinfo = Vec::new();
    vinfo.extend_from_slice(&1u32.to_be_bytes());
    vinfo.push(0);
    vinfo.extend_from_slice(&0u32.to_be_bytes());
    vinfo.extend_from_slice(&0u32.to_be_bytes());
    vinfo.extend_from_slice(&1u32.to_be_bytes());
    file.resources.retain(|r| r.id != res_ids::VERSION_INFO);
    file.resources
        .push(ImageResource::new(res_ids::VERSION_INFO, vinfo));
    let mut raw = file.to_bytes().unwrap();
    let cmd_len = u32::from_be_bytes(raw[26..30].try_into().unwrap()) as usize;
    let res_pos = 30 + cmd_len;
    let res_len = u32::from_be_bytes(raw[res_pos..res_pos + 4].try_into().unwrap()) as usize;
    let lm_pos = res_pos + 4 + res_len;
    let li_len_pos = lm_pos + 4;
    raw[li_len_pos..li_len_pos + 4].copy_from_slice(&0x00ff_ffffu32.to_be_bytes());

    let err = import_psd_bytes(
        &raw,
        "salvaged_placeholder.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(err, PsdImportError::NoMergedImage));
}

#[test]
fn m15_and_owner_excess_guides_counted_and_clipping_to_adjustment_reported() {
    let mut file = single_layer_file_with_blocks(100, 100, "Base", Vec::new(), true);
    let mut gdata = guides::header_v1(576, 576, 1030).to_vec();
    for i in 0..1030i32 {
        gdata.extend_from_slice(&((i % 100) * 32).to_be_bytes());
        gdata.push(0);
    }
    file.resources
        .push(ImageResource::new(res_ids::GUIDES, gdata));
    let out_g = default_import(&file.to_bytes().unwrap());
    assert_eq!(out_g.report.extras.dropped_guides, 6);
    assert_eq!(
        out_g
            .document
            .artwork
            .guides
            .iter()
            .next()
            .unwrap()
            .2
            .rulers
            .len(),
        1024
    );

    let clipped_to_adj = PsdFile {
        header: Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: 3,
            height: 4,
            width: 4,
            depth: 8,
            color_mode: ColorMode::Rgb,
        },
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: Some(LayerInfo {
            layers: vec![
                LayerRecord {
                    name: b"Invert".to_vec(),
                    blocks: vec![
                        TaggedBlock::unicode_name("Invert"),
                        TaggedBlock::new(*b"nvrt", Vec::new()),
                    ],
                    ..LayerRecord::default()
                },
                LayerRecord {
                    rect: Rect::from_xywh(0, 0, 4, 4),
                    channels: vec![
                        ChannelData::encode(0, Compression::Raw, &[200; 16], 4, 4, 8, Version::Psd).unwrap(),
                        ChannelData::encode(1, Compression::Raw, &[100; 16], 4, 4, 8, Version::Psd).unwrap(),
                        ChannelData::encode(2, Compression::Raw, &[50; 16], 4, 4, 8, Version::Psd).unwrap(),
                        ChannelData::encode(CHANNEL_TRANSPARENCY, Compression::Raw, &[255; 16], 4, 4, 8, Version::Psd).unwrap(),
                    ],
                    clipping: 1,
                    name: b"ClippedPaint".to_vec(),
                    blocks: vec![TaggedBlock::unicode_name("ClippedPaint")],
                    ..LayerRecord::default()
                },
            ],
            merged_alpha: false,
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, vec![128; 48]),
        write_as_psb: false,
    };
    let out_clip = default_import(&clipped_to_adj.to_bytes().unwrap());
    assert!(
        out_clip
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::ClippingDropped)
    );
    let root_c = out_clip
        .document
        .artwork
        .stacks
        .get(out_clip.document.composition().result)
        .unwrap();
    let paint_occ = out_clip
        .document
        .artwork
        .occurrences
        .get(root_c.entries[0])
        .unwrap();
    assert_eq!(paint_occ.attachment, Attachment::None);
}

fn synthetic_between_probes_rgb_lut_icc() -> Vec<u8> {
    synthetic_rgb_lut_icc("Between-Probes LUT RGB", 0x0210_0000, &[*b"A2B0"], 9, |rgb| {
        prophoto_xyz(if rgb == [0.125; 3] { [0.9, 0.1, 0.1] } else { rgb })
    })
}

#[test]
fn r1_indexed_psd_preserves_saved_alpha_channel_without_damage() {
    let mut palette = vec![0u8; 768];
    palette[0] = 200;
    palette[256] = 100;
    palette[512] = 50;
    let mut unicode_alpha = Vec::new();
    let sky_units: Vec<u16> = "Sky".encode_utf16().collect();
    unicode_alpha.extend_from_slice(&(sky_units.len() as u32).to_be_bytes());
    for u in sky_units {
        unicode_alpha.extend_from_slice(&u.to_be_bytes());
    }
    let mut planes = vec![0u8; 16];
    planes.extend_from_slice(&[255, 255, 0, 0, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let indexed = PsdFile {
        header: Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: 2,
            height: 4,
            width: 4,
            depth: 8,
            color_mode: ColorMode::Indexed,
        },
        color_mode_data: palette,
        resources: vec![ImageResource::new(res_ids::UNICODE_ALPHA_NAMES, unicode_alpha)],
        layer_info: None,
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, planes),
        write_as_psb: false,
    };
    let bytes = indexed.to_bytes().unwrap();
    let out = default_import(&bytes);
    assert!(
        !out.report
            .items
            .iter()
            .any(|i| matches!(i.kind, ReportKind::DamagedChannelsSkipped { .. })),
        "unexpected damage report: {:?}",
        out.report.items
    );
    assert_eq!(out.document.artwork.selections.len(), 1);
    let root = out
        .document
        .artwork
        .stacks
        .get(out.document.composition().result)
        .unwrap();
    let sel_occ = out
        .document
        .artwork
        .occurrences
        .get(*root.entries.last().unwrap())
        .unwrap();
    assert_eq!(sel_occ.name.as_ref(), "Sky");

    let out_src = import_psd_source(
        Source::new(bytes),
        "indexed.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .expect("source import should succeed");
    assert_eq!(out_src.document.artwork.selections.len(), 1);
    let root_src = out_src
        .document
        .artwork
        .stacks
        .get(out_src.document.composition().result)
        .unwrap();
    let sel_src = out_src
        .document
        .artwork
        .occurrences
        .get(*root_src.entries.last().unwrap())
        .unwrap();
    assert_eq!(sel_src.name.as_ref(), "Sky");
}

#[test]
fn r2_feathered_small_vector_mask_pads_own_bounds_not_canvas() {
    let path = make_rect_path(7.0 / 16.0, 7.0 / 16.0, 9.0 / 16.0, 9.0 / 16.0, 1);
    let mut file = single_layer_file_with_blocks(
        16,
        16,
        "SmallFeather",
        vec![vmsk_block(&path, 0)],
        true,
    );
    file.layer_info.as_mut().unwrap().layers[0].mask = MaskData::Mask(LayerMask {
        rect: Rect::default(),
        default_color: 255,
        flags: LayerMask::FLAG_PARAMETERS,
        parameters: Some(MaskParameters {
            flags: 8,
            user_density: None,
            user_feather: None,
            vector_density: None,
            vector_feather: Some(2.0),
        }),
        real: None,
        trailing: Vec::new(),
        real_first: true,
    });
    let mut limits = PsdImportLimits::default();
    limits.project.dimension = 16;
    let out = import_psd_bytes(
        &file.to_bytes().unwrap(),
        "small_feather.psd",
        &limits,
        &AtomicBool::new(false),
    )
    .expect("2x2 rect with 2px feather on 16x16 canvas fits in 14x14 <= 16");
    let root = out
        .document
        .artwork
        .stacks
        .get(out.document.composition().result)
        .unwrap();
    let occ = out.document.artwork.occurrences.get(root.entries[0]).unwrap();
    let mask_use = occ.mask.as_ref().unwrap();
    let cov = out.document.artwork.coverage.get(mask_use.source).unwrap();
    assert!(cov.domain[0] <= 16 && cov.domain[1] <= 16, "got {:?}", cov.domain);
    assert_eq!(cov.domain, [14, 14]);
}

#[test]
fn r3_non_uniform_3dl_shaper_honored_and_reported_close_match() {
    let mut lut_text = String::from("0 100 500 1023\n");
    for r in 0..4usize {
        for g in 0..4usize {
            for b in 0..4usize {
                let rv = (r * 4095) / 3;
                let gv = (g * 4095) / 3;
                let bv = (b * 4095) / 3;
                lut_text.push_str(&format!("{rv} {gv} {bv}\n"));
            }
        }
    }
    let mut clrl = vec![0, 1];
    clrl.extend_from_slice(
        &VersionedDescriptor::new(
            Descriptor::new("colorLookup")
                .with("LUT3DFileName", DVal::Text(UnicodeString::new("Shaped.3dl")))
                .with(
                    "LUTFormat",
                    DVal::Enumerated {
                        type_id: Id::new("LUTFormatType"),
                        value: Id::new("LUTFormat3DL"),
                    },
                )
                .with("LUT3DFileData", DVal::RawData(lut_text.into_bytes())),
        )
        .to_bytes(),
    );
    let out = default_import(
        &single_layer_file_with_blocks(4, 4, "ShapedLut", vec![TaggedBlock::new(*b"clrL", clrl)], false)
            .to_bytes()
            .unwrap(),
    );
    assert!(
        out.report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::CloseMatchColorLookup),
        "expected CloseMatchColorLookup report"
    );
    let root = out
        .document
        .artwork
        .stacks
        .get(out.document.composition().result)
        .unwrap();
    let occ = out.document.artwork.occurrences.get(root.entries[0]).unwrap();
    let OccurrenceContent::Effect(eh) = occ.content else {
        panic!("expected color_lookup effect");
    };
    let Some(layer_core::EffectValue::Lut3d(Some(lut))) =
        effect_param(out.document.artwork.effects.get(eh).unwrap(), "resource")
    else {
        panic!("missing resource");
    };
    let n = lut.size() as usize;
    assert!(n >= 33);
    let idx = ((100.0 / 1023.0) * (n - 1) as f32).round() as usize;
    let sample = lut.samples().unwrap().nth((idx * n + idx) * n + idx).unwrap();
    assert!(
        (sample[0] - 1.0 / 3.0).abs() < 0.04,
        "expected shaper to map ~0.098 near 0.333, got {}",
        sample[0]
    );
}

#[test]
fn f1_preflight_counts_smart_filter_mask_rect_and_feather_third_buffer() {
    let mut sold_bytes = b"soLD".to_vec();
    sold_bytes.extend_from_slice(&4u32.to_be_bytes());
    sold_bytes.extend_from_slice(
        &VersionedDescriptor::new(
            Descriptor::new("placedLayer")
                .with("placed", DVal::Text(UnicodeString::new("huge-mask")))
                .with(
                    "filterFX",
                    DVal::Descriptor(
                        Descriptor::new("filterFXStyle").with(
                            "filterFXList",
                            DVal::List(vec![DVal::Descriptor(Descriptor::new("filterFX"))]),
                        ),
                    ),
                ),
        )
        .to_bytes(),
    );
    let mut smart_file = single_layer_file_with_blocks(
        2,
        2,
        "BigSmartMask",
        vec![TaggedBlock::new(*b"SoLd", sold_bytes)],
        true,
    );
    let fe = psd_format::filter_effects::FilterEffects {
        version: 1,
        items: vec![psd_format::filter_effects::FilterEffectsItem {
            id: "huge-mask".into(),
            version: 1,
            rect: Rect::from_xywh(0, 0, 2, 2),
            depth: 8,
            max_channels: 3,
            slots: vec![
                Some(psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[10; 4], 2, 2, 8).unwrap()),
                Some(psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[20; 4], 2, 2, 8).unwrap()),
                Some(psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[30; 4], 2, 2, 8).unwrap()),
                None,
                Some(psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[255; 4], 2, 2, 8).unwrap()),
            ],
            mask: Some((
                Rect::from_xywh(0, 0, 4096, 4096),
                psd_format::filter_effects::EffectsPlane {
                    compression: Compression::Raw,
                    data: Vec::new(),
                },
            )),
        }],
    };
    smart_file
        .global_blocks
        .push(TaggedBlock::new(*b"FEid", fe.to_bytes()));
    let est = crate::limits::estimate_import_bytes(&smart_file, crate::limits::unconverted_depth(&smart_file.header), true);
    assert!(
        est >= 16 * 1024 * 1024,
        "preflight must include 4096x4096 smart-filter mask (16 MiB), got {est}"
    );
    let mut dim_limits = PsdImportLimits::default();
    dim_limits.project.dimension = 1024;
    let dim_err = import_psd_bytes(
        &smart_file.to_bytes().unwrap(),
        "big_smart_mask.psd",
        &dim_limits,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(dim_err, PsdImportError::UnsupportedDimension { .. }));

    let path = make_rect_path(0.0, 0.0, 1.0, 1.0, 1);
    let mut vec_file = single_layer_file_with_blocks(
        100,
        100,
        "FeatheredVec",
        vec![vmsk_block(&path, 0)],
        true,
    );
    vec_file.layer_info.as_mut().unwrap().layers[0].mask = MaskData::Mask(LayerMask {
        rect: Rect::default(),
        default_color: 255,
        flags: LayerMask::FLAG_PARAMETERS,
        parameters: Some(MaskParameters {
            flags: 8,
            user_density: None,
            user_feather: None,
            vector_density: None,
            vector_feather: Some(2.0),
        }),
        real: None,
        trailing: Vec::new(),
        real_first: true,
    });
    let (_, _, float_buffers) =
        crate::limits::estimate_layer_mask_bounds(&vec_file.layers()[0], [100, 100]).unwrap();
    assert_eq!(float_buffers, 3);
}

#[test]
fn f13_damaged_cached_smart_filter_mask_plane_reports_not_applied() {
    let mut sold = b"soLD".to_vec();
    sold.extend_from_slice(&4u32.to_be_bytes());
    sold.extend_from_slice(
        &VersionedDescriptor::new(
            Descriptor::new("placedLayer")
                .with("placed", DVal::Text(UnicodeString::new("corrupt-mask")))
                .with(
                    "filterFX",
                    DVal::Descriptor(
                        Descriptor::new("filterFXStyle")
                            .with("filterMaskExtendWithWhite", DVal::Boolean(false))
                            .with(
                                "filterFXList",
                                DVal::List(vec![DVal::Descriptor(Descriptor::new("filterFX"))]),
                            ),
                    ),
                ),
        )
        .to_bytes(),
    );
    let mut smart_file = single_layer_file_with_blocks(
        2,
        1,
        "CorruptSmartMask",
        vec![TaggedBlock::new(*b"SoLd", sold)],
        true,
    );
    let fe = psd_format::filter_effects::FilterEffects {
        version: 1,
        items: vec![psd_format::filter_effects::FilterEffectsItem {
            id: "corrupt-mask".into(),
            version: 1,
            rect: Rect::from_xywh(0, 0, 2, 1),
            depth: 8,
            max_channels: 3,
            slots: vec![
                Some(psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[10, 10], 2, 1, 8).unwrap()),
                Some(psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[20, 20], 2, 1, 8).unwrap()),
                Some(psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[30, 30], 2, 1, 8).unwrap()),
                None,
                Some(psd_format::filter_effects::EffectsPlane::encode(Compression::Raw, &[255, 255], 2, 1, 8).unwrap()),
            ],
            mask: Some((
                Rect::from_xywh(0, 0, 2, 1),
                psd_format::filter_effects::EffectsPlane {
                    compression: Compression::Rle,
                    data: vec![0xff, 0xff],
                },
            )),
        }],
    };
    smart_file
        .global_blocks
        .push(TaggedBlock::new(*b"FEid", fe.to_bytes()));
    let out = default_import(&smart_file.to_bytes().unwrap());
    assert!(
        out.report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::SmartFilterMaskNotApplied),
        "damaged cached smart-filter mask plane must report SmartFilterMaskNotApplied"
    );
}

#[test]
fn f4_subtract_then_intersect_feathered_has_zero_exterior() {
    let mut records = make_rect_path(12.0 / 32.0, 12.0 / 32.0, 20.0 / 32.0, 20.0 / 32.0, 2).records;
    records.extend(make_rect_path(10.0 / 32.0, 10.0 / 32.0, 22.0 / 32.0, 22.0 / 32.0, 3).records);
    let path = PathData { records };
    let mut file = single_layer_file_with_blocks(
        32,
        32,
        "SubIntFeather",
        vec![vmsk_block(&path, 0)],
        true,
    );
    file.layer_info.as_mut().unwrap().layers[0].mask = MaskData::Mask(LayerMask {
        rect: Rect::default(),
        default_color: 255,
        flags: LayerMask::FLAG_PARAMETERS,
        parameters: Some(MaskParameters {
            flags: 8,
            user_density: None,
            user_feather: None,
            vector_density: None,
            vector_feather: Some(2.0),
        }),
        real: None,
        trailing: Vec::new(),
        real_first: true,
    });
    let out = default_import(&file.to_bytes().unwrap());
    let root = out
        .document
        .artwork
        .stacks
        .get(out.document.composition().result)
        .unwrap();
    let occ = out.document.artwork.occurrences.get(root.entries[0]).unwrap();
    let mask_use = occ.mask.as_ref().unwrap();
    let cov = out.document.artwork.coverage.get(mask_use.source).unwrap();
    assert!(cov.default_coverage < 1e-4, "expected 0.0 exterior, got {}", cov.default_coverage);
    assert_eq!(sample_mask_u8(&out.document, occ, 4, 4), 0);
}

#[test]
fn f7_hdr_lut_profile_matching_probes_reports_approximation() {
    let mut planes = Vec::new();
    for val in [0.5f32, 0.25, 0.125] {
        planes.extend_from_slice(&val.to_be_bytes());
    }
    let file = PsdFile {
        header: Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: 3,
            height: 1,
            width: 1,
            depth: 32,
            color_mode: ColorMode::Rgb,
        },
        color_mode_data: Vec::new(),
        resources: vec![ImageResource::new(
            res_ids::ICC_PROFILE,
            synthetic_between_probes_rgb_lut_icc(),
        )],
        layer_info: None,
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, planes),
        write_as_psb: false,
    };
    let out = default_import(&file.to_bytes().unwrap());
    assert!(
        out.report
            .items
            .iter()
            .any(|i| matches!(i.kind, ReportKind::HdrLutProfileApproximated { .. })),
        "expected HdrLutProfileApproximated notice, got {:?}",
        out.report.items
    );
}

#[test]
fn f8_tagged_linear_f32_grayscale_fill_matches_linear_raster() {
    let gray_soco = VersionedDescriptor::new(
        Descriptor::new("null").with(
            "Clr ",
            DVal::Descriptor(Descriptor::new("Grsc").with("Gry ", DVal::Double(50.0))),
        ),
    )
    .to_bytes();
    let file = PsdFile {
        header: Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: 1,
            height: 2,
            width: 2,
            depth: 32,
            color_mode: ColorMode::Grayscale,
        },
        color_mode_data: Vec::new(),
        resources: vec![ImageResource::new(
            res_ids::ICC_PROFILE,
            synthetic_linear_gray_icc(),
        )],
        layer_info: Some(LayerInfo {
            layers: vec![LayerRecord {
                name: b"LinearF32Fill".to_vec(),
                blocks: vec![
                    TaggedBlock::unicode_name("LinearF32Fill"),
                    TaggedBlock::new(*b"SoCo", gray_soco),
                ],
                ..LayerRecord::default()
            }],
            merged_alpha: false,
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(
            Compression::Raw,
            [0.5f32; 4]
                .iter()
                .flat_map(|v| v.to_be_bytes())
                .collect(),
        ),
        write_as_psb: false,
    };
    let out = default_import(&file.to_bytes().unwrap());
    let root = out
        .document
        .artwork
        .stacks
        .get(out.document.composition().result)
        .unwrap();
    let occ = out.document.artwork.occurrences.get(root.entries[0]).unwrap();
    let OccurrenceContent::Effect(eh) = occ.content else {
        panic!("expected solid_color");
    };
    let Some(layer_core::EffectValue::Color(c)) =
        effect_param(out.document.artwork.effects.get(eh).unwrap(), "color")
    else {
        panic!("missing color");
    };
    let expected = RgbSpace::Srgb.encode(0.5) as f32;
    assert!(
        (c.rgba[0] - expected).abs() < 0.03,
        "expected sRGB-encoded linear 0.5 (~{expected}), got {}",
        c.rgba[0]
    );
}

#[test]
fn f10_zero_area_smart_object_and_named_lost_channels() {
    let mut sold_bytes = b"soLD".to_vec();
    sold_bytes.extend_from_slice(&4u32.to_be_bytes());
    sold_bytes.extend_from_slice(
        &VersionedDescriptor::new(Descriptor::new("placedLayer")).to_bytes(),
    );
    let zero_smart = single_layer_file_with_blocks(
        4,
        4,
        "EmptySmart",
        vec![TaggedBlock::new(*b"SoLd", sold_bytes)],
        false,
    );
    let out_z = default_import(&zero_smart.to_bytes().unwrap());
    assert!(
        out_z
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::SmartObjectWithoutPixels && i.occurrence_id.is_none()),
        "expected SmartObjectWithoutPixels, got {:?}",
        out_z.report.items
    );
    assert!(
        !out_z
            .report
            .items
            .iter()
            .any(|i| i.kind == ReportKind::SmartObjectAsPixels)
    );

    let sold = zero_smart.layers()[0].blocks.clone();
    let mut uncached = single_layer_file_with_blocks(4, 4, "Uncached", sold.clone(), false);
    uncached.layer_info.as_mut().unwrap().layers[0].rect = Rect::from_xywh(0, 0, 4, 4);
    let kinds = |file: &PsdFile| default_import(&file.to_bytes().unwrap()).report.items.into_iter().map(|i| i.kind).collect::<Vec<_>>();
    assert_eq!(kinds(&uncached), [ReportKind::SmartObjectWithoutPixels]);
    let mut partial = single_layer_file_with_blocks(4, 4, "Partial", sold, true);
    partial.layer_info.as_mut().unwrap().layers[0].channels.truncate(1);
    assert_eq!(kinds(&partial), [ReportKind::DamagedLayerSkipped]);

    let mut unicode_alpha = Vec::new();
    let sky_units: Vec<u16> = "Sky".encode_utf16().collect();
    unicode_alpha.extend_from_slice(&(sky_units.len() as u32).to_be_bytes());
    for u in sky_units {
        unicode_alpha.extend_from_slice(&u.to_be_bytes());
    }
    let mut dmg = single_layer_file_with_blocks(4, 4, "Base", Vec::new(), true);
    dmg.header.channels = 4;
    dmg.layer_info.as_mut().unwrap().merged_alpha = false;
    dmg.resources
        .push(ImageResource::new(res_ids::UNICODE_ALPHA_NAMES, unicode_alpha));
    dmg.image_data = ImageData::new(Compression::Rle, vec![0xff, 0xff]);
    let out_dmg = default_import(&dmg.to_bytes().unwrap());
    assert!(
        out_dmg.report.items.iter().any(|i| {
            matches!(&i.kind, ReportKind::DamagedChannelsSkipped { count: 1, channels } if channels == &["Sky"])
        }),
        "expected damaged channel named Sky, got {:?}",
        out_dmg.report.items
    );

    let mut dmg_rgb = single_layer_file_with_blocks(4, 4, "Base", Vec::new(), true);
    dmg_rgb.header.channels = 4;
    dmg_rgb.image_data = ImageData::new(Compression::Rle, vec![0xff, 0xff]);
    let out_dmg_rgb = default_import(&dmg_rgb.to_bytes().unwrap());
    assert!(
        out_dmg_rgb.report.items.iter().any(|i| {
            matches!(
                &i.kind,
                ReportKind::DamagedChannelsSkipped { count: 4, channels }
                    if channels == &["Red", "Green", "Blue", "Transparency"]
            )
        }),
        "expected named merged channels, got {:?}",
        out_dmg_rgb.report.items
    );
}

#[test]
fn oversized_4097_byte_layer_name_with_blend_if_saves_and_reopens_cleanly() {
    let long_name = "L".repeat(layer_core::MAX_NAME_BYTES + 1);
    let mut b = PsdBuilder::new(8, 8);
    let mut spec = LayerSpec::new(
        &long_name,
        0,
        0,
        8,
        8,
        PixelData::Rgba8([200, 40, 40, 255].repeat(64)),
    );
    spec.extra_blocks.push(TaggedBlock::knockout(1));
    b.push_layer(spec);
    b.composite(PixelData::Rgba8([200, 40, 40, 255].repeat(64)));
    let mut file = PsdFile::from_bytes(&b.to_bytes().unwrap()).unwrap();
    file.layer_info.as_mut().unwrap().layers[0]
        .blending_ranges
        .data = vec![0x10, 0x20, 0xff, 0xff, 0x00, 0x00, 0xff, 0xff];
    let psd_bytes = file.to_bytes().unwrap();

    let outcome = default_import(&psd_bytes);
    let report = outcome.document.import_report().expect("import report");
    assert!(
        report
            .items
            .iter()
            .any(|item| item.kind == ReportKind::BlendIf),
        "expected BlendIf item in report"
    );
    for item in &report.items {
        if let Some(name) = &item.layer_name {
            assert!(name.len() <= layer_core::MAX_NAME_BYTES);
        }
    }

    let editor = layer_core::Editor::new(outcome.document);
    let capture = editor.capture(1, Default::default()).unwrap();
    let cancel = AtomicBool::new(false);
    let prepared = layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancel)
        .expect("package save must accept imported report");
    let mut capy_bytes = Vec::new();
    prepared.write(&mut capy_bytes, &cancel).unwrap();
    let backing = layer_core::package::ImmutableBacking::new(std::sync::Arc::new(
        std::sync::Arc::<[u8]>::from(capy_bytes),
    ))
    .unwrap();
    let reopened =
        layer_core::package::codec::open(backing, layer_core::ProjectLimits::default(), &cancel)
            .unwrap();
    assert!(matches!(
        reopened,
        layer_core::package::codec::OpenOutcome::Candidate { .. }
    ));
}

#[test]
fn flattened_reader_skips_huge_layer_section_within_tight_memory_budget() {
    let mut b = PsdBuilder::new(8, 8);
    b.push_layer(LayerSpec::new(
        "Layer",
        0,
        0,
        8,
        8,
        PixelData::Rgba8([10, 20, 220, 255].repeat(64)),
    ));
    b.composite(PixelData::Rgba8([30, 180, 90, 255].repeat(64)));
    let mut file = PsdFile::from_bytes(&b.to_bytes().unwrap()).unwrap();
    let big_junk = vec![0x5Au8; 2 * 1024 * 1024];
    file.global_blocks.push(TaggedBlock::new(*b"JUNK", big_junk));
    let psd_bytes = file.to_bytes().unwrap();
    assert!(psd_bytes.len() > 2 * 1024 * 1024);

    let budget = MemoryBudget::new();
    let headroom = budget.import_headroom_bytes();
    let _drain = budget
        .admit_import(headroom.saturating_sub(1024 * 1024))
        .unwrap();
    assert!(budget.import_headroom_bytes() < psd_bytes.len() as u64);
    let limits = PsdImportLimits {
        memory_budget: Some(budget),
        ..PsdImportLimits::default()
    };
    let cancel = AtomicBool::new(false);
    let mut cursor = std::io::Cursor::new(&psd_bytes);
    let composite =
        crate::import_psd_flattened_image_from_reader(&mut cursor, &limits, &cancel)
            .expect("seekable reader must skip large layer section without exceeding budget");
    assert_eq!(composite.image.extent, [8, 8]);
}

#[test]
fn a_resource_missing_its_odd_pad_byte_imports_with_the_resources_after_it() {
    let mut b = PsdBuilder::new(8, 8);
    b.push_layer(LayerSpec::new("Layer", 0, 0, 8, 8, PixelData::Rgba8([10, 20, 220, 255].repeat(64))));
    b.composite(PixelData::Rgba8([30, 180, 90, 255].repeat(64)));
    let mut file = PsdFile::from_bytes(&b.to_bytes().unwrap()).unwrap();
    let xmp = b"<x:xmpmeta>odd</x:xmpmeta>!".to_vec();
    assert_eq!(xmp.len() % 2, 1);
    file.resources = vec![
        ImageResource::new(res_ids::XMP, xmp.clone()),
        ImageResource::new(res_ids::RESOLUTION_INFO, ResolutionInfo::from_dpi(300.0).to_bytes()),
    ];
    let mut bytes = file.to_bytes().unwrap();
    let res_len_at = 30 + u32::from_be_bytes(bytes[26..30].try_into().unwrap()) as usize;
    let res_len = u32::from_be_bytes(bytes[res_len_at..res_len_at + 4].try_into().unwrap());
    bytes[res_len_at..res_len_at + 4].copy_from_slice(&(res_len - 1).to_be_bytes());
    assert_eq!(bytes.remove(res_len_at + 4 + 12 + xmp.len()), 0);

    let outcome = default_import(&bytes);
    let resolution = outcome.document.composition().resolution.unwrap();
    assert_eq!(resolution.density, [[300, 1], [300, 1]]);
    assert!(outcome.document.artwork.metadata.xmp.is_some());
    let flat = crate::import_psd_flattened_image_from_reader(
        &mut std::io::Cursor::new(&bytes),
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .expect("the seekable reader accepts the unpadded boundary");
    assert_eq!(flat.image.extent, [8, 8]);
}

#[test]
fn a_layer_section_cut_inside_the_global_mask_length_leaves_no_raw_merged_image() {
    let noise: Vec<u8> = (0u32..16 * 16 * 4).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    let mut b = PsdBuilder::new(16, 16);
    b.push_layer(LayerSpec::new("Layer", 0, 0, 16, 16, PixelData::Rgba8(noise.clone())));
    b.composite(PixelData::Rgba8(noise));
    let mut file = b.build().unwrap();
    file.global_blocks.clear();
    let mut bytes = file.to_bytes().unwrap();
    let lm_at = psd_format::Head::from_bytes(&bytes).unwrap().layer_section_offset as usize;
    let lm_len = u32::from_be_bytes(bytes[lm_at..lm_at + 4].try_into().unwrap());
    bytes[lm_at..lm_at + 4].copy_from_slice(&(lm_len - 1).to_be_bytes());

    let out = default_import(&bytes);
    assert_eq!(root_occurrences(&out.document).len(), 1);
    assert!(out.report.items.iter().any(|i| matches!(i.kind, ReportKind::DamagedChannelsSkipped { .. })), "{:?}", out.report.items);
    let cancel = AtomicBool::new(false);
    let place = crate::import_psd_flattened_image_from_reader(&mut std::io::Cursor::new(&bytes), &PsdImportLimits::default(), &cancel);
    assert!(matches!(place, Err(PsdImportError::Parse(_))), "{:?}", place.map(|c| c.image.extent));
    assert!(import_psd_flattened_image(&bytes, &PsdImportLimits::default(), &cancel).is_err());
}

#[test]
fn memory_admission_covers_psd_head_and_seeks_past_unused_resources() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct CountingSource {
        data: Vec<u8>,
        bytes_read: Arc<AtomicUsize>,
    }
    impl psd_format::ReadAt for CountingSource {
        fn len(&self) -> u64 {
            self.data.len() as u64
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> psd_format::Result<()> {
            self.bytes_read.fetch_add(buf.len(), Ordering::Relaxed);
            self.data.as_slice().read_at(offset, buf)
        }
    }

    let make_base = || {
        let mut b = PsdBuilder::new(8, 8);
        b.push_layer(LayerSpec::new(
            "Layer",
            0,
            0,
            8,
            8,
            PixelData::Rgba8([10, 20, 220, 255].repeat(64)),
        ));
        b.composite(PixelData::Rgba8([30, 180, 90, 255].repeat(64)));
        PsdFile::from_bytes(&b.to_bytes().unwrap()).unwrap()
    };

    let tight_limits = || {
        let budget = MemoryBudget::new();
        let headroom = budget.import_headroom_bytes();
        let drain = budget
            .admit_import(headroom.saturating_sub(1024 * 1024))
            .unwrap();
        let limits = PsdImportLimits {
            memory_budget: Some(budget),
            ..PsdImportLimits::default()
        };
        (limits, drain)
    };

    let cancel = AtomicBool::new(false);

    let mut oversized_used = make_base();
    oversized_used
        .resources
        .push(ImageResource::new(res_ids::XMP, vec![b'x'; 2 * 1024 * 1024]));
    let used_bytes = oversized_used.to_bytes().unwrap();
    let (limits, _drain) = tight_limits();
    let read_count = Arc::new(AtomicUsize::new(0));
    let source = psd_format::Source::new(CountingSource {
        data: used_bytes,
        bytes_read: Arc::clone(&read_count),
    });
    let err = crate::import_psd_source(source, "huge-xmp.psd", &limits, &cancel)
        .expect_err("oversized used resource must be rejected before allocation");
    assert!(matches!(err, PsdImportError::MemoryLimitExceeded { .. }), "{err:?}");
    assert!(
        read_count.load(Ordering::Relaxed) < 4096,
        "oversized used resource body must not be read, read {} bytes",
        read_count.load(Ordering::Relaxed)
    );

    let mut oversized_unused = make_base();
    oversized_unused
        .resources
        .push(ImageResource::new(res_ids::THUMBNAIL, vec![0xAA; 2 * 1024 * 1024]));
    oversized_unused
        .resources
        .push(ImageResource::new(2000, vec![0xBB; 512 * 1024]));
    oversized_unused
        .resources
        .push(ImageResource::new(res_ids::TIMELINE_INFO, vec![0xCC; 512 * 1024]));
    let unused_bytes = oversized_unused.to_bytes().unwrap();
    let (limits, _drain2) = tight_limits();
    let read_count = Arc::new(AtomicUsize::new(0));
    let source = psd_format::Source::new(CountingSource {
        data: unused_bytes.clone(),
        bytes_read: Arc::clone(&read_count),
    });
    let outcome = crate::import_psd_source(source, "huge-thumb.psd", &limits, &cancel)
        .expect("unused oversized resources must be skipped without exceeding headroom");
    assert!(
        read_count.load(Ordering::Relaxed) < 64 * 1024,
        "unused resources must be seeked past, read {} bytes",
        read_count.load(Ordering::Relaxed)
    );
    assert_eq!(outcome.report.extras.paths, 1);
    assert_eq!(outcome.report.extras.timeline, 1);

    let mut cursor = std::io::Cursor::new(&unused_bytes);
    let flat = crate::import_psd_flattened_image_from_reader(&mut cursor, &limits, &cancel)
        .expect("flattened reader must skip oversized unused resources");
    assert_eq!(flat.image.extent, [8, 8]);

    let mut bad_header_with_huge_res = make_base();
    bad_header_with_huge_res
        .resources
        .push(ImageResource::new(res_ids::XMP, vec![b'z'; 2 * 1024 * 1024]));
    let mut bad_bytes = bad_header_with_huge_res.to_bytes().unwrap();
    let oversized_dim = layer_core::MAX_EXTENT + 1;
    bad_bytes[14..18].copy_from_slice(&oversized_dim.to_be_bytes());
    bad_bytes[18..22].copy_from_slice(&oversized_dim.to_be_bytes());
    let read_count = Arc::new(AtomicUsize::new(0));
    let source = psd_format::Source::new(CountingSource {
        data: bad_bytes,
        bytes_read: Arc::clone(&read_count),
    });
    let err = crate::import_psd_source(source, "bad-dim.psd", &PsdImportLimits::default(), &cancel)
        .expect_err("oversized header dimensions must fail before reading resource section");
    assert!(matches!(err, PsdImportError::UnsupportedDimension { .. }), "{err:?}");
    assert!(
        read_count.load(Ordering::Relaxed) <= 64,
        "header preflight must run before reading resources, read {} bytes",
        read_count.load(Ordering::Relaxed)
    );
}

#[test]
fn head_color_mode_and_retained_resources_share_one_memory_budget() {
    use std::io::{Read, Seek, SeekFrom};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct CountingSource {
        data: Vec<u8>,
        bytes_read: Arc<AtomicUsize>,
    }
    impl psd_format::ReadAt for CountingSource {
        fn len(&self) -> u64 {
            self.data.len() as u64
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> psd_format::Result<()> {
            self.bytes_read.fetch_add(buf.len(), Ordering::Relaxed);
            self.data.as_slice().read_at(offset, buf)
        }
    }

    struct CountingReader {
        inner: std::io::Cursor<Vec<u8>>,
        bytes_read: Arc<AtomicUsize>,
    }
    impl Read for CountingReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.bytes_read.fetch_add(n, Ordering::Relaxed);
            Ok(n)
        }
    }
    impl Seek for CountingReader {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    let make_base = || {
        let mut b = PsdBuilder::new(4, 4);
        b.push_layer(LayerSpec::new(
            "Layer",
            0,
            0,
            4,
            4,
            PixelData::Rgba8([10, 20, 220, 255].repeat(16)),
        ));
        b.composite(PixelData::Rgba8([30, 180, 90, 255].repeat(16)));
        PsdFile::from_bytes(&b.to_bytes().unwrap()).unwrap()
    };

    let make_limits = |headroom_bytes: u64| {
        let budget = MemoryBudget::new();
        let headroom = budget.import_headroom_bytes();
        let drain = budget
            .admit_import(headroom.saturating_sub(headroom_bytes))
            .unwrap();
        let limits = PsdImportLimits {
            memory_budget: Some(budget),
            ..PsdImportLimits::default()
        };
        (limits, drain)
    };

    let cancel = AtomicBool::new(false);
    let mut combined_xmp = make_base();
    combined_xmp.color_mode_data = vec![0x11; 768 * 1024];
    combined_xmp
        .resources
        .push(ImageResource::new(res_ids::XMP, vec![b'x'; 768 * 1024]));
    let combined_xmp_bytes = combined_xmp.to_bytes().unwrap();

    let (limits_1m, _drain1) = make_limits(1024 * 1024);
    let read_count = Arc::new(AtomicUsize::new(0));
    let source = psd_format::Source::new(CountingSource {
        data: combined_xmp_bytes.clone(),
        bytes_read: Arc::clone(&read_count),
    });
    let err = crate::import_psd_source(source, "combined-head.psd", &limits_1m, &cancel)
        .expect_err("768 KiB color-mode + 768 KiB XMP must exceed 1 MiB shared headroom");
    assert!(matches!(err, PsdImportError::MemoryLimitExceeded { .. }), "{err:?}");
    assert!(
        read_count.load(Ordering::Relaxed) < 800 * 1024,
        "exceeding retained resource body must not be read, read {} bytes",
        read_count.load(Ordering::Relaxed)
    );

    let err_bytes = crate::import_psd_bytes(&combined_xmp_bytes, "combined-head.psd", &limits_1m, &cancel)
        .expect_err("import_psd_bytes must also reject combined head over headroom");
    assert!(
        matches!(err_bytes, PsdImportError::MemoryLimitExceeded { .. }),
        "{err_bytes:?}"
    );

    let mut combined_icc = make_base();
    combined_icc.color_mode_data = vec![0x11; 768 * 1024];
    combined_icc
        .resources
        .push(ImageResource::new(res_ids::ICC_PROFILE, vec![0x33; 768 * 1024]));
    let combined_icc_bytes = combined_icc.to_bytes().unwrap();
    let (limits_flat, _drain2) = make_limits(1024 * 1024 + crate::limits::estimate_merged_working_bytes(&combined_icc.header, crate::limits::unconverted_depth(&combined_icc.header)));
    let flat_reads = Arc::new(AtomicUsize::new(0));
    let mut flat_reader = CountingReader {
        inner: std::io::Cursor::new(combined_icc_bytes.clone()),
        bytes_read: Arc::clone(&flat_reads),
    };
    let err_flat = crate::import_psd_flattened_image_from_reader(&mut flat_reader, &limits_flat, &cancel)
        .expect_err("flattened reader must share one budget across color-mode and retained resources");
    assert!(
        matches!(err_flat, PsdImportError::MemoryLimitExceeded { .. }),
        "{err_flat:?}"
    );
    assert!(
        flat_reads.load(Ordering::Relaxed) < 800 * 1024,
        "flattened reader must refuse before reading exceeding resource body, read {} bytes",
        flat_reads.load(Ordering::Relaxed)
    );

    let err_flat_bytes = crate::import_psd_flattened_image(&combined_icc_bytes, &limits_flat, &cancel)
        .expect_err("flattened bytes path must reject combined head over headroom");
    assert!(
        matches!(err_flat_bytes, PsdImportError::MemoryLimitExceeded { .. }),
        "{err_flat_bytes:?}"
    );
}

#[test]
fn pipe_backed_non_seekable_reader_imports_psd_and_flattened_image() {
    use std::io::{Read, Seek, SeekFrom};

    struct PipeReader {
        data: Vec<u8>,
        pos: usize,
    }
    impl Read for PipeReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let avail = (self.data.len() - self.pos).min(buf.len());
            buf[..avail].copy_from_slice(&self.data[self.pos..self.pos + avail]);
            self.pos += avail;
            Ok(avail)
        }
    }
    impl Seek for PipeReader {
        fn seek(&mut self, _pos: SeekFrom) -> std::io::Result<u64> {
            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "Illegal seek"))
        }
    }

    let mut b = PsdBuilder::new(8, 8);
    b.push_layer(LayerSpec::new(
        "PipeLayer",
        0,
        0,
        8,
        8,
        PixelData::Rgba8([12, 180, 90, 255].repeat(64)),
    ));
    b.composite(PixelData::Rgba8([12, 180, 90, 255].repeat(64)));
    let bytes = b.to_bytes().unwrap();

    let cancel = AtomicBool::new(false);
    let outcome = crate::import_psd_reader(
        PipeReader { data: bytes.clone(), pos: 0 },
        "pipe.psd",
        &PsdImportLimits::default(),
        &cancel,
    )
    .expect("pipe-backed PSD must import via bounded spooling");
    assert_eq!(outcome.document.composition().size, [8, 8]);

    let mut flat_pipe = PipeReader { data: bytes, pos: 0 };
    let flat = crate::import_psd_flattened_image_from_reader(
        &mut flat_pipe,
        &PsdImportLimits::default(),
        &cancel,
    )
    .expect("pipe-backed flattened PSD must import via bounded spooling");
    assert_eq!(flat.image.extent, [8, 8]);
}

#[test]
fn borrowed_non_send_seekable_reader_imports_psd() {
    use std::io::{Read, Seek, SeekFrom};
    use std::marker::PhantomData;

    struct BorrowedLocalReader<'a> {
        inner: std::io::Cursor<&'a [u8]>,
        _not_send: PhantomData<*const ()>,
    }
    impl Read for BorrowedLocalReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.inner.read(buf)
        }
    }
    impl Seek for BorrowedLocalReader<'_> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    let mut b = PsdBuilder::new(8, 8);
    b.push_layer(LayerSpec::new(
        "Borrowed",
        0,
        0,
        8,
        8,
        PixelData::Rgba8([40, 100, 220, 255].repeat(64)),
    ));
    b.composite(PixelData::Rgba8([40, 100, 220, 255].repeat(64)));
    let bytes = b.to_bytes().unwrap();

    let reader = BorrowedLocalReader {
        inner: std::io::Cursor::new(bytes.as_slice()),
        _not_send: PhantomData,
    };
    let outcome = crate::import_psd_reader(
        reader,
        "borrowed.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
    )
    .expect("borrowed non-Send seekable reader must import PSD");
    assert_eq!(outcome.document.composition().size, [8, 8]);
}

#[cfg(any(unix, windows))]
#[test]
fn pipe_psd_longer_than_reserved_space_refused_before_eof_and_leaves_no_temp_file() {
    use layer_core::package::spool::SPOOL_CHUNK_BYTES;
    use layer_core::package::storage_budget::{
        RESERVE_HEADROOM, STORAGE_UNAVAILABLE, StorageBudget, StorageFacts,
    };
    use std::io::Read;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct CountingPipe {
        header: [u8; 26],
        total_len: usize,
        pos: usize,
        bytes_read: Arc<AtomicUsize>,
    }
    impl Read for CountingPipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pos >= self.total_len {
                return Ok(0);
            }
            let take = (self.total_len - self.pos).min(buf.len());
            for (i, slot) in buf[..take].iter_mut().enumerate() {
                let at = self.pos + i;
                *slot = if at < self.header.len() {
                    self.header[at]
                } else {
                    0x42
                };
            }
            self.pos += take;
            self.bytes_read.fetch_add(take, Ordering::Relaxed);
            Ok(take)
        }
    }

    let mut b = PsdBuilder::new(8, 8);
    b.push_layer(LayerSpec::new(
        "Layer",
        0,
        0,
        8,
        8,
        PixelData::Rgba8([10, 20, 30, 255].repeat(64)),
    ));
    let sample = b.to_bytes().unwrap();
    let header: [u8; 26] = sample[..26].try_into().unwrap();

    let dir = std::env::temp_dir().join(format!(
        "capy-psd-pipe-budget-{}",
        layer_core::PortableId::random()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let chunk_bytes = 64 * 1024u64;
    let total_len = 256 * 1024usize;
    let budget = StorageBudget::default();
    let scope = "vol-psd-pipe-mid".to_string();
    let reads = Arc::new(AtomicUsize::new(0));
    let pipe = CountingPipe {
        header,
        total_len,
        pos: 0,
        bytes_read: Arc::clone(&reads),
    };
    let err = crate::import::import_psd_non_seekable_in(
        pipe,
        "pipe.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
        &dir,
        chunk_bytes,
        budget.clone(),
        |_| -> Result<StorageFacts, String> {
            Ok(StorageFacts {
                scope: scope.clone(),
                available_bytes: Some(RESERVE_HEADROOM + chunk_bytes),
                epoch: budget.sample_epoch(),
            })
        },
    )
    .expect_err("pipe PSD exceeding reserved space must fail");
    assert!(matches!(err, PsdImportError::StorageUnavailable), "{err:?}");
    assert_eq!(err.to_string(), STORAGE_UNAVAILABLE);
    assert!(
        reads.load(Ordering::Relaxed) < total_len,
        "pipe PSD must be refused before EOF, read {} of {total_len}",
        reads.load(Ordering::Relaxed)
    );
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    assert_eq!(budget.removal(&scope).0, chunk_bytes);

    let full_chunk_budget = StorageBudget::default();
    let reads_first = Arc::new(AtomicUsize::new(0));
    let pipe_first = CountingPipe {
        header,
        total_len,
        pos: 0,
        bytes_read: Arc::clone(&reads_first),
    };
    let err_first = crate::import::import_psd_non_seekable_in(
        pipe_first,
        "pipe-first.psd",
        &PsdImportLimits::default(),
        &AtomicBool::new(false),
        &dir,
        SPOOL_CHUNK_BYTES,
        full_chunk_budget.clone(),
        |_| -> Result<StorageFacts, String> {
            Ok(StorageFacts {
                scope: "vol-psd-pipe-first".into(),
                available_bytes: Some(RESERVE_HEADROOM + 128 * 1024),
                epoch: full_chunk_budget.sample_epoch(),
            })
        },
    )
    .expect_err("pipe PSD must refuse when first 64 MiB chunk cannot be reserved");
    assert!(matches!(err_first, PsdImportError::StorageUnavailable));
    assert_eq!(reads_first.load(Ordering::Relaxed), 26);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancel_while_a_large_merged_image_is_read_stops_the_import() {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };

    struct CancelOnReadPast {
        data: Vec<u8>,
        at: u64,
        cancel: Arc<AtomicBool>,
        requested: Arc<AtomicU64>,
    }
    impl psd_format::ReadAt for CancelOnReadPast {
        fn len(&self) -> u64 {
            self.data.len() as u64
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> psd_format::Result<()> {
            if offset >= self.at {
                self.cancel.store(true, Ordering::Release);
                self.requested.fetch_add(buf.len() as u64, Ordering::Relaxed);
            }
            self.data.as_slice().read_at(offset, buf)
        }
    }

    let (w, h) = (2400u32, 2400u32);
    let mut b = PsdBuilder::new(w, h)
        .version(Version::Psb)
        .compression(Compression::Raw);
    b.composite(PixelData::Rgba8([30, 180, 90, 255].repeat((w * h) as usize)));
    let bytes = b.to_bytes().unwrap();
    let merged = PsdFile::from_source(Source::new(bytes.clone()))
        .unwrap()
        .image_data
        .stored
        .unwrap();

    let cancel = Arc::new(AtomicBool::new(false));
    let requested = Arc::new(AtomicU64::new(0));
    let source = Source::new(CancelOnReadPast {
        data: bytes,
        at: merged.offset,
        cancel: Arc::clone(&cancel),
        requested: Arc::clone(&requested),
    });
    let result = import_psd_source(source, "large.psb", &PsdImportLimits::default(), &cancel);
    assert!(matches!(result, Err(PsdImportError::Cancelled)), "{:?}", result.map(drop));
    assert!(
        requested.load(Ordering::Relaxed) < merged.len,
        "read {} bytes of the {}-byte merged image after cancel",
        requested.load(Ordering::Relaxed),
        merged.len
    );
}

fn smooth_grdm_block(stops: &[(u32, [u16; 3])]) -> TaggedBlock {
    let mut data = vec![0, 1, 0, 0];
    data.extend_from_slice(&0u32.to_be_bytes());
    data.extend_from_slice(&(stops.len() as u16).to_be_bytes());
    for (loc, rgb) in stops {
        data.extend_from_slice(&loc.to_be_bytes());
        data.extend_from_slice(&50u32.to_be_bytes());
        data.extend_from_slice(&0u16.to_be_bytes());
        for c in rgb {
            data.extend_from_slice(&c.to_be_bytes());
        }
        data.extend_from_slice(&[0; 4]);
    }
    data.extend_from_slice(&0u16.to_be_bytes());
    data.extend_from_slice(&2u16.to_be_bytes());
    data.extend_from_slice(&4096u16.to_be_bytes());
    TaggedBlock::new(*b"grdm", data)
}

fn first_effect_gradient(outcome: &crate::PsdImportOutcome) -> layer_core::GradientDefinition {
    let artwork = &outcome.document.artwork;
    let root = artwork.stacks.get(outcome.document.composition().result).unwrap();
    let occ = artwork.occurrences.get(root.entries[0]).unwrap();
    let OccurrenceContent::Effect(eh) = occ.content else {
        panic!("expected a live effect, got {:?}", outcome.report.items);
    };
    let Some(layer_core::EffectValue::Gradient(grad)) =
        effect_param(artwork.effects.get(eh).unwrap(), "gradient")
    else {
        panic!("missing gradient");
    };
    grad.clone()
}

fn gradient_bytes(grad: &layer_core::GradientDefinition, t: f32) -> [f32; 4] {
    grad.sample(t, layer_core::color::RgbSpace::Srgb).unwrap().rgba.map(|v| v * 255.0)
}

#[test]
fn gradient_map_follows_photoshop_smooth_ramp_and_is_exact_on_gray_documents() {
    let chart = [
        (0, [5140, 2570, 20560]),
        (2048, [56539, 15420, 15420]),
        (4096, [65535, 61679, 41119]),
    ];
    let rgb = default_import(
        &single_layer_file_with_blocks(4, 4, "Map", vec![smooth_grdm_block(&chart)], false)
            .to_bytes()
            .unwrap(),
    );
    let ramp = first_effect_gradient(&rgb);
    for (t, saved) in [(0.30, [142.0, 28.0, 60.0]), (63.0 / 255.0, [116.0, 24.0, 64.0])] {
        let got = gradient_bytes(&ramp, t);
        for c in 0..3 {
            assert!((got[c] - saved[c]).abs() <= 1.0, "t {t}: {got:?} vs saved {saved:?}");
        }
    }
    assert!(rgb.report.items.iter().any(|i| i.kind == ReportKind::CloseMatchGradientMap));

    let neutral = [(0, [0; 3]), (2048, [40000; 3]), (4096, [65535; 3])];
    let gray_file = PsdFile {
        header: Header {
            version: Version::Psd,
            reserved: [0; 6],
            channels: 1,
            height: 4,
            width: 4,
            depth: 8,
            color_mode: ColorMode::Grayscale,
        },
        color_mode_data: Vec::new(),
        resources: Vec::new(),
        layer_info: Some(LayerInfo {
            layers: vec![LayerRecord {
                name: b"Map".to_vec(),
                blocks: vec![TaggedBlock::unicode_name("Map"), smooth_grdm_block(&neutral)],
                ..LayerRecord::default()
            }],
            merged_alpha: false,
            padding: None,
        }),
        layer_info_placement: psd_format::LayerInfoPlacement::Section,
        global_layer_mask: None,
        global_blocks: Vec::new(),
        layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, vec![128; 16]),
        write_as_psb: false,
    };
    let gray = default_import(&gray_file.to_bytes().unwrap());
    first_effect_gradient(&gray);
    assert!(gray.report.is_clean(), "{:?}", gray.report.items);
}

#[test]
fn color_to_transparent_fill_keeps_photoshop_smooth_opacity() {
    let stop = |loc: i32| {
        DVal::Descriptor(
            Descriptor::new("Clrt")
                .with("Lctn", DVal::Integer(loc))
                .with("Mdpn", DVal::Integer(50))
                .with("Clr ", DVal::Descriptor(rgb_desc(255.0, 0.0, 0.0))),
        )
    };
    let opacity = |loc: i32, value: f64| {
        DVal::Descriptor(
            Descriptor::new("TrnS")
                .with("Lctn", DVal::Integer(loc))
                .with("Mdpn", DVal::Integer(50))
                .with("Opct", DVal::UnitFloat { unit: *b"#Prc", value }),
        )
    };
    let grad = Descriptor::new("Grdn")
        .with("GrdF", DVal::Enumerated { type_id: Id::new("GrdF"), value: Id::new("CstS") })
        .with("Intr", DVal::Double(4096.0))
        .with("Clrs", DVal::List(vec![stop(0), stop(4096)]))
        .with("Trns", DVal::List(vec![opacity(0, 100.0), opacity(4096, 0.0)]));
    let fill = VersionedDescriptor::new(
        Descriptor::new("null")
            .with("Type", DVal::Enumerated { type_id: Id::new("GrdT"), value: Id::new("Lnr ") })
            .with("Angl", DVal::UnitFloat { unit: *b"#Ang", value: 90.0 })
            .with("Grad", DVal::Descriptor(grad)),
    )
    .to_bytes();
    let outcome = default_import(
        &single_layer_file_with_blocks(32, 32, "Fill", vec![TaggedBlock::new(*b"GdFl", fill)], false)
            .to_bytes()
            .unwrap(),
    );
    let ramp = first_effect_gradient(&outcome);
    for (row, saved) in [(0.0, 0.0), (8.0, 52.0), (16.0, 128.0), (30.0, 246.0)] {
        let t: f32 = 1.0 - row / 32.0;
        let photoshop = 255.0 * (1.0 - (0.5 * t + 1.5 * t * t - t * t * t));
        let alpha = gradient_bytes(&ramp, t)[3];
        assert_eq!(photoshop.round(), saved);
        assert!((alpha - photoshop).abs() <= 0.1, "row {row}: {alpha} vs {photoshop}");
    }
    assert!(outcome.report.is_clean(), "{:?}", outcome.report.items);
}

#[test]
fn gradient_fill_endpoints_land_on_photoshop_pixel_grid() {
    let stop = |loc: i32, rgb: Descriptor| {
        DVal::Descriptor(
            Descriptor::new("Clrt")
                .with("Lctn", DVal::Integer(loc))
                .with("Mdpn", DVal::Integer(50))
                .with("Clr ", DVal::Descriptor(rgb)),
        )
    };
    let geometry = |style: &str, angle: f64, size: u32| {
        let grad = Descriptor::new("Grdn")
            .with("GrdF", DVal::Enumerated { type_id: Id::new("GrdF"), value: Id::new("CstS") })
            .with("Intr", DVal::Double(4096.0))
            .with(
                "Clrs",
                DVal::List(vec![stop(0, rgb_desc(0.0, 0.0, 255.0)), stop(4096, rgb_desc(255.0, 0.0, 0.0))]),
            )
            .with("Trns", DVal::List(Vec::new()));
        let fill = VersionedDescriptor::new(
            Descriptor::new("null")
                .with("Type", DVal::Enumerated { type_id: Id::new("GrdT"), value: Id::new(style) })
                .with("Angl", DVal::UnitFloat { unit: *b"#Ang", value: angle })
                .with("Grad", DVal::Descriptor(grad)),
        )
        .to_bytes();
        let outcome = default_import(
            &single_layer_file_with_blocks(size, size, "Fill", vec![TaggedBlock::new(*b"GdFl", fill)], false)
                .to_bytes()
                .unwrap(),
        );
        let artwork = &outcome.document.artwork;
        let root = artwork.stacks.get(outcome.document.composition().result).unwrap();
        let OccurrenceContent::Effect(eh) = artwork.occurrences.get(root.entries[0]).unwrap().content else {
            panic!("expected a live gradient fill, got {:?}", outcome.report.items);
        };
        let effect = artwork.effects.get(eh).unwrap();
        ["angle", "scale", "center_x", "center_y"].map(|key| match effect_param(effect, key) {
            Some(layer_core::EffectValue::Number(v)) => *v,
            other => panic!("{key}: {other:?}"),
        })
    };
    let close = |got: [f32; 4], saved: [f32; 4]| {
        assert!(got.iter().zip(saved).all(|(g, s)| (g - s).abs() < 1e-3), "{got:?} vs {saved:?}");
    };
    close(geometry("Rflc", 30.0, 4), [45.0, 50.0, 62.5, 62.5]);
    close(geometry("Lnr ", 90.0, 32), [90.0, 100.0, 51.5625, 51.5625]);
}

#[test]
fn photoshop_automatic_slices_stay_clean_while_real_slices_report() {
    use psd_format::slices::{SLICES, SliceRecord, SlicesResource};

    let slice_v6 = |origins: &[u32]| {
        SlicesResource {
            version: 6,
            bounds: [0, 0, 8, 8],
            group_name: "canvas".into(),
            slices: origins
                .iter()
                .enumerate()
                .map(|(i, &origin)| SliceRecord {
                    id: i as u32,
                    origin,
                    layer_id: (origin == 1).then_some(42),
                    kind: 1,
                    rect: [0, 0, 8, 8],
                    ..SliceRecord::default()
                })
                .collect(),
        }
        .to_bytes()
    };

    let slice_v8 = |origins: &[&str]| {
        let items: Vec<DVal> = origins
            .iter()
            .enumerate()
            .map(|(i, origin)| {
                DVal::Descriptor(
                    Descriptor::new("slice")
                        .with("sliceID", DVal::Integer(i as i32))
                        .with(
                            "origin",
                            DVal::Enumerated {
                                type_id: Id::new("ESliceOrigin"),
                                value: Id::new(origin),
                            },
                        ),
                )
            })
            .collect();
        let mut out = 8u32.to_be_bytes().to_vec();
        out.extend_from_slice(
            &VersionedDescriptor::new(Descriptor::new("null").with("slices", DVal::List(items)))
                .to_bytes(),
        );
        out
    };

    let import_with_slices = |res_bytes: Vec<u8>| {
        let mut b = PsdBuilder::new(8, 8);
        b.push_layer(LayerSpec::new("Layer", 0, 0, 8, 8, PixelData::Rgba8([10, 20, 30, 255].repeat(64))));
        let mut file = b.build().unwrap();
        file.resources.push(ImageResource::new(SLICES, res_bytes));
        default_import(&file.to_bytes().unwrap())
    };

    for (label, bytes) in [
        ("v6 auto only", slice_v6(&[0])),
        ("v6 empty", slice_v6(&[])),
        ("v8 auto only", slice_v8(&["autoGenerated"])),
        ("v8 empty", slice_v8(&[])),
    ] {
        let outcome = import_with_slices(bytes);
        assert_eq!(outcome.report.extras.slices, 0, "{label}");
        assert!(outcome.report.is_clean(), "{label}: {:?}", outcome.report.extras);
    }

    for (label, bytes, expected) in [
        ("v6 single user slice", slice_v6(&[2]), 1),
        ("v6 mixed user, layer, and auto", slice_v6(&[1, 2, 2, 0, 0, 0]), 3),
        ("v8 single user slice", slice_v8(&["userGenerated"]), 1),
        ("v8 mixed user and auto", slice_v8(&["userGenerated", "layerGenerated", "autoGenerated"]), 2),
    ] {
        let outcome = import_with_slices(bytes);
        assert_eq!(outcome.report.extras.slices, expected, "{label}");
        assert!(!outcome.report.is_clean(), "{label}");
    }

    let mut b = PsdBuilder::new(8, 8);
    b.push_layer(LayerSpec::new("Layer", 0, 0, 8, 8, PixelData::Rgba8([10, 20, 30, 255].repeat(64))));
    let mut psd = b.build().unwrap();
    psd.resources.push(ImageResource::new(SLICES, slice_v6(&[0])));
    let tiff = crate::tiff_layered::test_support::tiff_from_psd(&psd.to_bytes().unwrap(), true, None, None);
    let tiff_outcome = default_import(&tiff);
    assert_eq!(tiff_outcome.report.extras.slices, 0);
    assert!(tiff_outcome.report.is_clean());
}

#[test]
fn lspf_position_and_pixel_locks_round_trip_on_layers_groups_and_isolation_wrappers() {
    use crate::export_tests::PsdBakedAssets;
    use layer_color::photo::{ExportMetadata, MetadataKeep};
    use psd_format::tagged::BlockData;
    use std::collections::BTreeMap;

    let lspf_of = |file: &PsdFile, name: &str| -> u32 {
        file.layers()
            .iter()
            .find(|rec| rec.name() == name)
            .and_then(|rec| rec.block(b"lspf"))
            .and_then(|b| b.parsed())
            .and_then(Result::ok)
            .map(|d| match d {
                BlockData::Protection(bits) => bits,
                _ => 0,
            })
            .unwrap_or(0)
    };
    let make_channels = |w: usize, h: usize| -> Vec<ChannelData> {
        let px = vec![120u8; w * h];
        [0i16, 1, 2, CHANNEL_TRANSPARENCY]
            .into_iter()
            .map(|id| ChannelData::encode(id, Compression::Raw, &px, w, h, 8, Version::Psd).unwrap())
            .collect()
    };

    let cases: &[u32] = &[
        0x0000_0000,
        0x0000_0001,
        0x0000_0002,
        0x0000_0004,
        0x0000_0006,
        0x0000_0007,
        0x0000_0008,
        0x8000_0000,
        0x8000_0001,
        0x8000_0002,
        0x8000_0004,
        0x8000_0006,
        0x8000_0007,
    ];

    let solid_composite = || {
        use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
        let mut b = SourceBuilder::new([8, 8], SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U8,
            profile: ColorProfile::Builtin(RgbSpace::Srgb),
            profile_assumed: false,
        }, 4096).unwrap();
        for _ in 0..8 { b.push_row(&[0, 0, 0, 255].repeat(8)).unwrap(); }
        std::sync::Arc::new(b.finish().unwrap())
    };

    for &bits in cases {
        let mut b = PsdBuilder::new(8, 8);
        b.push_layer(LayerSpec::new("Paint", 0, 0, 4, 4, PixelData::Rgba8(vec![200; 64])));
        let mut file = b.build().unwrap();
        file.layer_info.as_mut().unwrap().layers[0]
            .blocks
            .push(TaggedBlock::protection(bits));
        let outcome = default_import(&file.to_bytes().unwrap());
        assert_eq!(outcome.report.extras.pixel_and_position_locks, 0, "paint bits={bits:#x}");
        let occ = single_root_occurrence(&outcome);
        assert_eq!(occ.alpha_locked, bits & 0x1 != 0, "paint alpha bits={bits:#x}");
        assert_eq!(occ.pixels_locked, bits & 0x2 != 0, "paint pixels bits={bits:#x}");
        assert_eq!(occ.position_locked, bits & 0x4 != 0, "paint position bits={bits:#x}");
        assert_eq!(occ.locked, bits & 0x8000_0000 != 0, "paint full bits={bits:#x}");

        let analysis = analyze_psd_export(&outcome.document.artwork).unwrap();
        let composite = solid_composite();
        let mut bakes = PsdBakedAssets { composite, layers: BTreeMap::new() };
        let (exported, _) = export_psd_bytes(
            &outcome.document.artwork,
            &analysis,
            &mut bakes,
            &PsdExportOptions {
                metadata_policy: ExportMetadata { keep: MetadataKeep::All, remove_location: false },
                force_psb: false,
                memory_budget: None,
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        let reparsed = PsdFile::from_bytes(&exported).unwrap();
        assert_eq!(lspf_of(&reparsed, "Paint"), bits & 0x8000_0007, "paint export bits={bits:#x}");
    }

    for &bits in cases {
        let mut b = PsdBuilder::new(8, 8);
        b.push_layer(LayerSpec::new("Inner", 0, 0, 4, 4, PixelData::Rgba8(vec![180; 64])));
        let mut file = b.build().unwrap();
        let inner = file.layer_info.as_mut().unwrap().layers.pop().unwrap();
        let group_end = LayerRecord {
            name: b"</Layer group>".to_vec(),
            blocks: vec![
                TaggedBlock::unicode_name("</Layer group>"),
                TaggedBlock::new(*b"lsct", 3u32.to_be_bytes().to_vec()),
            ],
            ..LayerRecord::default()
        };
        let group_start = LayerRecord {
            name: b"Folder".to_vec(),
            channels: make_channels(0, 0),
            blocks: vec![
                TaggedBlock::unicode_name("Folder"),
                TaggedBlock::new(*b"lsct", 1u32.to_be_bytes().to_vec()),
                TaggedBlock::protection(bits),
            ],
            ..LayerRecord::default()
        };
        file.layer_info.as_mut().unwrap().layers = vec![group_end, inner, group_start];

        let outcome = default_import(&file.to_bytes().unwrap());
        let expected_reported = u32::from(bits & 0x2 != 0 && bits & 0x8000_0000 == 0);
        assert_eq!(outcome.report.extras.pixel_and_position_locks, expected_reported, "group bits={bits:#x}");
        let occ = single_root_occurrence(&outcome);
        assert_eq!(occ.position_locked, bits & 0x4 != 0, "group position bits={bits:#x}");
        assert!(!occ.pixels_locked, "group never stores pixels_locked bits={bits:#x}");
        assert_eq!(occ.locked, bits & 0x8000_0000 != 0, "group full bits={bits:#x}");

        let analysis = analyze_psd_export(&outcome.document.artwork).unwrap();
        let composite = solid_composite();
        let mut bakes = PsdBakedAssets { composite, layers: BTreeMap::new() };
        let (exported, _) = export_psd_bytes(
            &outcome.document.artwork,
            &analysis,
            &mut bakes,
            &PsdExportOptions {
                metadata_policy: ExportMetadata { keep: MetadataKeep::All, remove_location: false },
                force_psb: false,
                memory_budget: None,
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        let reparsed = PsdFile::from_bytes(&exported).unwrap();
        assert_eq!(lspf_of(&reparsed, "Folder"), bits & 0x8000_0004, "group export bits={bits:#x}");
    }

    let mut b = PsdBuilder::new(8, 8);
    b.push_layer(LayerSpec::new("Base", 0, 0, 4, 4, PixelData::Rgba8(vec![200; 64])));
    let mut file = b.build().unwrap();
    let base = &mut file.layer_info.as_mut().unwrap().layers[0];
    base.blend_mode = BlendMode::Multiply;
    base.blocks.push(TaggedBlock::protection(0x0000_0006));
    let mut adj = LayerRecord {
        name: b"InvertClip".to_vec(),
        clipping: 1,
        channels: make_channels(0, 0),
        blocks: vec![
            TaggedBlock::unicode_name("InvertClip"),
            TaggedBlock::new(*b"nvrt", Vec::new()),
        ],
        ..LayerRecord::default()
    };
    adj.blend_mode = BlendMode::Normal;
    file.layer_info.as_mut().unwrap().layers.push(adj);

    let wrapped = default_import(&file.to_bytes().unwrap());
    assert_eq!(wrapped.report.extras.pixel_and_position_locks, 0);
    let root = wrapped.document.artwork.stacks.get(wrapped.document.composition().result).unwrap();
    let wrapper_h = root.entries[0];
    let wrapper = wrapped.document.scene().occurrence(wrapper_h).unwrap();
    assert!(matches!(wrapper.content, OccurrenceContent::Stack(_)));
    assert!(wrapper.position_locked);
    assert!(!wrapper.pixels_locked);
    let inner_paint_h = wrapped.document.scene().children(Some(wrapper_h)).iter().copied()
        .find(|h| wrapped.document.scene().occurrence(*h).is_some_and(|o| matches!(o.content, OccurrenceContent::Paint(_))))
        .unwrap();
    let inner_paint = wrapped.document.scene().occurrence(inner_paint_h).unwrap();
    assert!(!inner_paint.position_locked);
    assert!(inner_paint.pixels_locked);
    assert!(wrapped.document.is_position_locked(inner_paint_h));
    assert!(wrapped.document.is_pixels_locked(inner_paint_h));
}
