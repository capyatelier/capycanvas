use super::{
    is_procreate, may_be_procreate,
    test_support::{Primary, TestCodec, TestDocument, TestItem, TestTile, apple_lz4, layer, procreate_file, solid_tile, stored_zip, test_procreate_sample},
    tiles::{Orientation, decode_apple_lz4},
};
use crate::{
    PsdImportError, PsdImportLimits, ReportKind, SavedComposite, import_psd_bytes, import_psd_flattened_image,
    import_psd_flattened_image_from_reader, plist::Value, tests::{sample_paint_rgba, synthetic_cmyk_icc},
};
use layer_core::{LayerBlend, Occurrence, authored::{Attachment, OccurrenceContent}, color::{RgbSpace, SampleDepth}};
use std::sync::atomic::AtomicBool;

const INK: &str = "A0000000-0000-0000-0000-000000000001";
const PAPER: &str = "A0000000-0000-0000-0000-000000000002";
const MASK: &str = "A0000000-0000-0000-0000-000000000003";

fn import(bytes: &[u8]) -> crate::PsdImportOutcome {
    import_psd_bytes(bytes, "Sketch.procreate", &PsdImportLimits::default(), &AtomicBool::new(false)).unwrap()
}

fn occurrence<'a>(outcome: &'a crate::PsdImportOutcome, name: &str) -> &'a Occurrence {
    outcome.document.artwork.occurrences.iter().map(|(_, _, o)| o).find(|o| o.name.as_ref() == name).unwrap_or_else(|| panic!("no layer {name}: {:?}", outcome.report.items))
}

fn doc(size: (u32, u32), codec: TestCodec, items: Vec<TestItem>) -> TestDocument {
    TestDocument { size, tile: 16, codec, fields: Vec::new(), objects: Vec::new(), items, thumbnail: None, composite: None, primary: None, reference_image: None }
}

fn place(bytes: &[u8]) -> Result<SavedComposite, PsdImportError> {
    let (limits, cancel) = (PsdImportLimits::default(), AtomicBool::new(false));
    let saved = import_psd_flattened_image(bytes, &limits, &cancel)?;
    let from_reader = import_psd_flattened_image_from_reader(&mut std::io::Cursor::new(bytes), &limits, &cancel)?;
    assert_eq!(saved.image.extent, from_reader.image.extent);
    assert_eq!(saved_rgba(&saved, 0, 0), saved_rgba(&from_reader, 0, 0));
    Ok(saved)
}

fn saved_rgba(saved: &SavedComposite, x: u32, y: u32) -> [u8; 4] {
    let mut row = vec![0u8; saved.image.row_bytes()];
    saved.image.rows().read(y, &mut row).unwrap();
    let at = x as usize * 4;
    [row[at], row[at + 1], row[at + 2], row[at + 3]]
}

fn near(actual: [u8; 4], expected: [u8; 4]) -> bool {
    actual.iter().zip(expected).all(|(&a, e)| a.abs_diff(e) <= 1)
}

const THUMBNAIL_BLUE: [u8; 4] = [30, 140, 220, 255];

fn detailed_composite() -> Vec<TestTile> {
    vec![
        gradient_tile(0, 0, (16, 16)),
        gradient_tile(1, 0, (16, 16)),
        solid_tile(2, 0, (8, 16), [64, 32, 0, 128]),
        gradient_tile(0, 1, (16, 8)),
        gradient_tile(2, 1, (8, 8)),
    ]
}

fn gradient_tile(col: u32, row: u32, (w, h): (u32, u32)) -> TestTile {
    let mut stored = Vec::new();
    for r in 0..h {
        for c in 0..w {
            stored.extend_from_slice(&[(col * 16 + c) as u8 * 5, (row * 16 + r) as u8 * 5, 0, 255]);
        }
    }
    TestTile { col, row, stored }
}

#[test]
fn lzo_and_lz4_tiles_place_edge_tiles_bottom_up_and_leave_missing_tiles_empty() {
    for codec in [TestCodec::Lzo, TestCodec::Lz4] {
        let tiles = vec![gradient_tile(0, 0, (16, 16)), gradient_tile(2, 1, (8, 8))];
        let bytes = procreate_file(&doc((40, 24), codec, vec![TestItem::Layer(layer(INK, "Ink", tiles))]));
        assert!(may_be_procreate(&bytes));
        let outcome = import(&bytes);
        assert_eq!(outcome.document.composition().size, [40, 24]);
        let ink = occurrence(&outcome, "Ink");
        assert_eq!(sample_paint_rgba(&outcome.document, ink, 0, 23), [0, 0, 0, 255], "{codec:?}");
        assert_eq!(sample_paint_rgba(&outcome.document, ink, 15, 8), [75, 75, 0, 255], "{codec:?}");
        assert_eq!(sample_paint_rgba(&outcome.document, ink, 32, 7), [160, 80, 0, 255], "{codec:?}");
        assert_eq!(sample_paint_rgba(&outcome.document, ink, 39, 0), [195, 115, 0, 255], "{codec:?}");
        assert_eq!(sample_paint_rgba(&outcome.document, ink, 20, 12)[3], 0, "{codec:?}");
        assert_eq!(sample_paint_rgba(&outcome.document, ink, 24, 4)[3], 0, "{codec:?}");
        assert!(outcome.report.items.is_empty(), "{codec:?}: {:?}", outcome.report.items);
    }
}

#[test]
fn apple_lz4_blocks_reach_back_into_earlier_blocks_and_refuse_damage() {
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8 ^ (i / 4096) as u8).collect();
    let framed = apple_lz4(&data);
    assert_eq!(decode_apple_lz4(&framed, data.len()).as_deref(), Some(&data[..]));
    let mut stored = b"bv4-".to_vec();
    stored.extend_from_slice(&4u32.to_le_bytes());
    stored.extend_from_slice(b"abcdbv4$");
    assert_eq!(decode_apple_lz4(&stored, 4).as_deref(), Some(&b"abcd"[..]));
    assert_eq!(decode_apple_lz4(&framed, data.len() - 1), None);
    assert_eq!(decode_apple_lz4(&framed[..framed.len() - 4], data.len()), None);
    assert_eq!(decode_apple_lz4(b"bvx2", 0), None);
}

#[test]
fn premultiplied_pixels_import_unpremultiplied_with_layer_settings() {
    let mut ink = layer(INK, "Ink", vec![solid_tile(0, 0, (8, 8), [64, 32, 0, 128])]);
    ink.fields = vec![
        ("opacity", Value::Real(0.5)),
        ("hidden", Value::Bool(true)),
        ("preserve", Value::Bool(true)),
        ("locked", Value::Bool(true)),
        ("clipped", Value::Bool(true)),
        ("blend", Value::Int(11)),
    ];
    let mut paper = layer(PAPER, "Paper", vec![solid_tile(0, 0, (8, 8), [255, 255, 255, 255])]);
    paper.fields = vec![("extendedBlend2", Value::Int(25))];
    let mut document = doc((8, 8), TestCodec::Lzo, vec![TestItem::Layer(ink), TestItem::Layer(paper)]);
    document.fields = vec![("backgroundColor", Value::Data([0.5f32, 0.25, 1.0, 1.0].iter().flat_map(|c| c.to_le_bytes()).collect())), ("backgroundHidden", Value::Bool(true))];
    let outcome = import(&procreate_file(&document));
    let ink = occurrence(&outcome, "Ink");
    assert_eq!(sample_paint_rgba(&outcome.document, ink, 3, 3), [128, 64, 0, 128]);
    assert!((ink.opacity - 128.0 / 255.0).abs() < 0.01);
    assert!(!ink.visible && ink.alpha_locked && ink.locked);
    assert_eq!(ink.attachment, Attachment::Clip);
    assert_eq!(ink.blend, LayerBlend::Overlay);
    let paper = occurrence(&outcome, "Paper");
    assert_eq!(paper.blend, LayerBlend::DarkerColor);
    assert!(!outcome.report.items.iter().any(|item| matches!(item.kind, ReportKind::BlendModeSubstituted { .. })));
    let background = occurrence(&outcome, "Background color");
    assert!(!background.visible);
    assert!(matches!(background.content, OccurrenceContent::Effect(_)));
}

#[test]
fn hue_saturation_and_hard_mix_layers_are_reported_as_close_matches() {
    let modes = [(15, "Hue"), (16, "Saturation"), (20, "Hard Mix"), (13, "Color"), (11, "Overlay"), (24, "Lighter Color")];
    let uuids: Vec<String> = (1..=modes.len()).map(|n| format!("B0000000-0000-0000-0000-00000000000{n}")).collect();
    let items = modes.iter().zip(&uuids).map(|((mode, name), uuid)| {
        let mut item = layer(uuid, name, vec![solid_tile(0, 0, (8, 8), [64, 32, 0, 255])]);
        item.fields = vec![("blend", Value::Int(*mode))];
        TestItem::Layer(item)
    }).collect();
    let outcome = import(&procreate_file(&doc((8, 8), TestCodec::Lzo, items)));
    let mut close: Vec<_> = outcome.report.items.iter().filter_map(|item| match &item.kind {
        ReportKind::CloseMatchBlend { blend } => Some((item.layer_name.clone()?, blend.clone())),
        _ => None,
    }).collect();
    close.sort();
    assert_eq!(close, [("Hard Mix", "Hard Mix"), ("Hue", "Hue"), ("Saturation", "Saturation")].map(|(layer, blend)| (layer.to_string(), blend.to_string())));
    assert_eq!(occurrence(&outcome, "Saturation").blend, LayerBlend::Saturation);
    assert_eq!(occurrence(&outcome, "Lighter Color").blend, LayerBlend::LighterColor);
}

#[test]
fn groups_masks_and_text_layers_keep_their_structure_and_report_text() {
    let mut masked = layer(INK, "Masked", vec![solid_tile(0, 0, (16, 8), [0, 0, 255, 255])]);
    masked.mask = Some((MASK.into(), vec![TestTile { col: 0, row: 0, stored: [0u8; 128].to_vec() }], false));
    let mut words = layer(PAPER, "", vec![solid_tile(0, 0, (16, 8), [255, 0, 0, 255])]);
    words.text = Some("Hello".into());
    let group = TestItem::Group {
        name: "Figure".into(),
        fields: vec![("isHidden", Value::Bool(true)), ("opacity", Value::Real(0.25))],
        children: vec![TestItem::Layer(masked), TestItem::Layer(words)],
    };
    let outcome = import(&procreate_file(&doc((16, 8), TestCodec::Lz4, vec![group])));
    let figure = occurrence(&outcome, "Figure");
    assert!(matches!(figure.content, OccurrenceContent::Stack(_)));
    assert!(!figure.visible);
    assert!((figure.opacity - 64.0 / 255.0).abs() < 0.01);
    let masked = occurrence(&outcome, "Masked");
    assert!(masked.mask.as_ref().is_some_and(|m| m.enabled));
    let text = occurrence(&outcome, "Hello");
    assert_eq!(sample_paint_rgba(&outcome.document, text, 2, 2), [255, 0, 0, 255]);
    assert!(outcome.report.items.iter().any(|item| item.kind == ReportKind::TextAsPixels && item.layer_name.as_deref() == Some("Hello")));
}

#[test]
fn groups_pass_their_layers_blending_through_to_the_layers_below() {
    let mut shadow = layer(INK, "Shadow", vec![solid_tile(0, 0, (8, 8), [64, 64, 128, 255])]);
    shadow.fields = vec![("blend", Value::Int(1))];
    let lighting = TestItem::Group { name: "Lighting".into(), fields: Vec::new(), children: vec![TestItem::Layer(shadow)] };
    let paper = TestItem::Layer(layer(PAPER, "Paper", vec![solid_tile(0, 0, (8, 8), [240, 230, 200, 255])]));
    let outcome = import(&procreate_file(&doc((8, 8), TestCodec::Lzo, vec![lighting, paper])));
    assert_eq!(occurrence(&outcome, "Lighting").blend, LayerBlend::PassThrough);
    assert_eq!(occurrence(&outcome, "Shadow").blend, LayerBlend::Multiply);
    assert!(outcome.report.items.is_empty(), "{:?}", outcome.report.items);
}

#[test]
fn orientation_turns_and_flips_place_the_stored_canvas_upright() {
    let marked = |orientation: i64, flip_x: bool| {
        let mut document = doc((32, 16), TestCodec::Lzo, vec![TestItem::Layer(layer(INK, "Ink", vec![gradient_tile(0, 0, (16, 16))]))]);
        document.fields = vec![("orientation", Value::Int(orientation)), ("flippedHorizontally", Value::Bool(flip_x))];
        let outcome = import(&procreate_file(&document));
        let ink = occurrence(&outcome, "Ink").clone();
        (outcome, ink)
    };
    let (upright, ink) = marked(1, false);
    assert_eq!(upright.document.composition().size, [32, 16]);
    assert_eq!(sample_paint_rgba(&upright.document, &ink, 0, 15), [0, 0, 0, 255]);
    let (turned, ink) = marked(4, false);
    assert_eq!(turned.document.composition().size, [16, 32]);
    assert_eq!(sample_paint_rgba(&turned.document, &ink, 0, 0), [0, 0, 0, 255]);
    assert_eq!(sample_paint_rgba(&turned.document, &ink, 0, 15), [75, 0, 0, 255]);
    assert_eq!(sample_paint_rgba(&turned.document, &ink, 15, 0), [0, 75, 0, 255]);
    let (other_way, ink) = marked(3, false);
    assert_eq!(other_way.document.composition().size, [16, 32]);
    assert_eq!(sample_paint_rgba(&other_way.document, &ink, 15, 31), [0, 0, 0, 255]);
    let (upside_down, ink) = marked(2, false);
    assert_eq!(sample_paint_rgba(&upside_down.document, &ink, 31, 0), [0, 0, 0, 255]);
    let (mirrored, ink) = marked(1, true);
    assert_eq!(sample_paint_rgba(&mirrored.document, &ink, 31, 15), [0, 0, 0, 255]);
    let (mirrored_turned, ink) = marked(3, true);
    assert_eq!(sample_paint_rgba(&mirrored_turned.document, &ink, 15, 0), [0, 0, 0, 255]);
    assert_eq!(Orientation::from_archive(4, false, false).shown_size((32, 16)), (16, 32));
}

#[test]
fn a_display_p3_canvas_imports_in_display_p3() {
    let mut document = doc((8, 8), TestCodec::Lzo, vec![TestItem::Layer(layer(INK, "Ink", vec![solid_tile(0, 0, (8, 8), [255, 0, 0, 255])]))]);
    document.objects = vec![("colorProfile", vec![("SiColorProfileArchiveICCNameKey", Value::String("Display P3".into()))])];
    document.composite = Some(vec![solid_tile(0, 0, (8, 8), [255, 0, 0, 255])]);
    document.thumbnail = Some(crate::clip::test_support::solid_png(8, 8, [255, 0, 0, 255]));
    let bytes = procreate_file(&document);
    let outcome = import(&bytes);
    assert_eq!(outcome.document.composition().color.space, RgbSpace::DisplayP3);
    for saved in [place(&bytes).unwrap(), outcome.saved_composite.unwrap()] {
        assert_eq!(saved.color.space, RgbSpace::DisplayP3);
        assert_eq!(saved_rgba(&saved, 4, 4), [255, 0, 0, 255]);
    }
}

#[test]
fn a_cmyk_canvas_profile_is_refused_as_an_unsupported_profile() {
    let mut document = doc((8, 8), TestCodec::Lzo, vec![TestItem::Layer(layer(INK, "Ink", vec![solid_tile(0, 0, (8, 8), [255, 0, 0, 255])]))]);
    document.objects = vec![("colorProfile", vec![("SiColorProfileArchiveICCDataKey", Value::Data(synthetic_cmyk_icc()))])];
    document.composite = Some(vec![solid_tile(0, 0, (8, 8), [255, 0, 0, 255])]);
    let bytes = procreate_file(&document);
    let (limits, cancel) = (PsdImportLimits::default(), AtomicBool::new(false));
    assert!(matches!(import_psd_bytes(&bytes, "Proof.procreate", &limits, &cancel), Err(PsdImportError::UnsupportedColorProfile(_))));
    assert!(matches!(import_psd_flattened_image(&bytes, &limits, &cancel), Err(PsdImportError::UnsupportedColorProfile(_))));
}

#[test]
fn place_checks_the_composite_and_its_sixteen_bit_copy_together_against_the_budget() {
    let mut document = doc((64, 64), TestCodec::Lzo, vec![TestItem::Layer(layer(INK, "Ink", vec![solid_tile(0, 0, (16, 16), [255, 0, 0, 255])]))]);
    let wide = crate::tests::synthetic_rgb_lut_icc("Wide", 0x0440_0000, &[*b"A2B0", *b"A2B1"], 2, crate::tests::prophoto_xyz);
    document.objects = vec![("colorProfile", vec![("SiColorProfileArchiveICCDataKey", Value::Data(wide))])];
    document.composite = Some(vec![solid_tile(0, 0, (16, 16), [255, 0, 0, 255])]);
    let bytes = procreate_file(&document);
    let needed = crate::limits::estimate_merged_working_bytes(&super::map::rgb_header(64, 64, 4), SampleDepth::U16);
    let place = |raster_bytes| {
        let limits = PsdImportLimits { project: layer_core::ProjectLimits { raster_bytes, ..layer_core::ProjectLimits::for_import() }, ..PsdImportLimits::default() };
        import_psd_flattened_image(&bytes, &limits, &AtomicBool::new(false))
    };
    assert!(matches!(place(needed - 1), Err(PsdImportError::MemoryLimitExceeded { estimated_bytes, .. }) if estimated_bytes == needed));
    assert_eq!(place(needed).unwrap().color.depth, SampleDepth::U16);
}

#[test]
fn the_saved_thumbnail_is_the_flattened_image_at_canvas_size() {
    let bytes = test_procreate_sample();
    let outcome = import(&bytes);
    assert!(outcome.report.has_saved_composite);
    let flattened = import_psd_flattened_image(&bytes, &PsdImportLimits::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(flattened.image.extent, [16, 16]);
    let from_reader = import_psd_flattened_image_from_reader(&mut std::io::Cursor::new(&bytes), &PsdImportLimits::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(from_reader.image.extent, [16, 16]);
    let png = super::read_procreate_thumbnail(&mut std::io::Cursor::new(&bytes), 1 << 20, &AtomicBool::new(false)).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
}

#[test]
fn the_saved_image_comes_from_the_full_size_composite_not_the_thumbnail() {
    for codec in [TestCodec::Lzo, TestCodec::Lz4] {
        let mut document = doc((40, 24), codec, vec![TestItem::Layer(layer(INK, "Ink", vec![solid_tile(0, 0, (16, 16), [0, 0, 0, 255])]))]);
        document.thumbnail = Some(crate::clip::test_support::solid_png(20, 12, THUMBNAIL_BLUE));
        document.composite = Some(detailed_composite());
        let bytes = procreate_file(&document);
        let outcome = import(&bytes);
        assert!(outcome.report.has_saved_composite);
        for saved in [place(&bytes).unwrap(), outcome.saved_composite.unwrap()] {
            assert_eq!(saved.image.extent, [40, 24]);
            assert_eq!(saved_rgba(&saved, 0, 23), [0, 0, 0, 255], "{codec:?}");
            assert_eq!(saved_rgba(&saved, 15, 8), [75, 75, 0, 255], "{codec:?}");
            assert_eq!(saved_rgba(&saved, 16, 8), [80, 75, 0, 255], "{codec:?}");
            assert_eq!(saved_rgba(&saved, 39, 0), [195, 115, 0, 255], "{codec:?}");
            assert!(near(saved_rgba(&saved, 36, 12), [128, 64, 0, 128]), "{codec:?}: {:?}", saved_rgba(&saved, 36, 12));
            assert_eq!(saved_rgba(&saved, 20, 4)[3], 0, "{codec:?}");
        }
    }
}

#[test]
fn place_reads_the_composite_when_the_thumbnail_is_missing() {
    let mut document = doc((8, 8), TestCodec::Lz4, vec![TestItem::Layer(layer(INK, "Ink", vec![solid_tile(0, 0, (8, 8), [0, 0, 0, 255])]))]);
    document.composite = Some(vec![solid_tile(0, 0, (8, 8), [10, 200, 60, 255])]);
    let bytes = procreate_file(&document);
    let saved = place(&bytes).unwrap();
    assert_eq!(saved.image.extent, [8, 8]);
    assert_eq!(saved_rgba(&saved, 7, 7), [10, 200, 60, 255]);
    assert!(import(&bytes).report.has_saved_composite);
}

#[test]
fn the_thumbnail_stands_in_only_when_the_composite_is_missing_or_unreadable() {
    let green = [10, 200, 60, 255];
    let damaged = vec![solid_tile(0, 0, (8, 16), green), TestTile { col: 0, row: 1, stored: vec![1, 2, 3] }];
    for (composite, expected) in [
        (Some(vec![solid_tile(0, 0, (8, 16), green), solid_tile(0, 1, (8, 4), green)]), green),
        (None, THUMBNAIL_BLUE),
        (Some(damaged), THUMBNAIL_BLUE),
    ] {
        let mut document = doc((8, 20), TestCodec::Lzo, vec![TestItem::Layer(layer(INK, "Ink", vec![solid_tile(0, 0, (8, 16), [0, 0, 0, 255])]))]);
        document.thumbnail = Some(crate::clip::test_support::solid_png(4, 10, THUMBNAIL_BLUE));
        let fallback = expected == THUMBNAIL_BLUE;
        document.composite = composite;
        let bytes = procreate_file(&document);
        let saved = place(&bytes).unwrap();
        assert_eq!((saved_rgba(&saved, 0, 0), saved_rgba(&saved, 7, 19)), (expected, expected), "fallback {fallback}");
        let layered = import(&bytes).saved_composite.unwrap();
        assert_eq!((saved_rgba(&layered, 0, 0), saved_rgba(&layered, 7, 19)), (expected, expected), "fallback {fallback}");
        document.thumbnail = None;
        let without_thumbnail = procreate_file(&document);
        assert_eq!(place(&without_thumbnail).is_ok(), !fallback);
    }
}

#[test]
fn an_enlarged_thumbnail_blends_colour_by_coverage_without_dark_fringes() {
    let mut document = doc((3, 1), TestCodec::Lzo, vec![TestItem::Layer(layer(INK, "Ink", vec![solid_tile(0, 0, (3, 1), [255, 0, 0, 255])]))]);
    document.thumbnail = Some(crate::clip::test_support::rgba_png(2, 1, &[[255, 0, 0, 255], [0, 0, 0, 0]]));
    let bytes = procreate_file(&document);
    for saved in [place(&bytes).unwrap(), import(&bytes).saved_composite.unwrap()] {
        assert_eq!(saved_rgba(&saved, 0, 0), [255, 0, 0, 255]);
        assert!(near(saved_rgba(&saved, 1, 0), [255, 0, 0, 128]), "{:?}", saved_rgba(&saved, 1, 0));
        assert_eq!(saved_rgba(&saved, 2, 0)[3], 0);
    }
}

#[test]
fn the_composite_turns_and_flips_with_the_layers() {
    for (orientation, flip_x, flip_y) in [(1, false, false), (2, false, false), (3, false, false), (4, false, false), (1, true, false), (3, true, false), (4, true, true)] {
        let mut document = doc((32, 16), TestCodec::Lzo, vec![TestItem::Layer(layer(INK, "Ink", vec![gradient_tile(0, 0, (16, 16))]))]);
        document.fields = vec![("orientation", Value::Int(orientation)), ("flippedHorizontally", Value::Bool(flip_x)), ("flippedVertically", Value::Bool(flip_y))];
        document.composite = Some(vec![gradient_tile(0, 0, (16, 16))]);
        let bytes = procreate_file(&document);
        let outcome = import(&bytes);
        let ink = occurrence(&outcome, "Ink");
        let [w, h] = outcome.document.composition().size;
        for saved in [place(&bytes).unwrap(), outcome.saved_composite.clone().unwrap()] {
            assert_eq!(saved.image.extent, [w, h]);
            for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1), (3, 9), (12, 5), (5, 12)] {
                let painted = sample_paint_rgba(&outcome.document, ink, i64::from(x), i64::from(y));
                let shown = saved_rgba(&saved, x, y);
                let label = format!("orientation {orientation} flips {flip_x}/{flip_y} at ({x}, {y})");
                if painted[3] == 0 { assert_eq!(shown[3], 0, "{label}") } else { assert_eq!(shown, painted, "{label}") }
            }
        }
    }
}

#[test]
fn darken_saved_as_19_or_34_stays_darken_and_newer_blend_keys_win() {
    let cases = [
        ("Shade", vec![("extendedBlend2", Value::Int(19)), ("extendedBlend", Value::Int(19)), ("blend", Value::Int(19))], LayerBlend::Darken),
        ("Old darken", vec![("blend", Value::Int(19))], LayerBlend::Darken),
        ("New darken", vec![("extendedBlend2", Value::Int(34)), ("blend", Value::Int(19))], LayerBlend::Darken),
        ("Newest key wins", vec![("extendedBlend2", Value::Int(1)), ("extendedBlend", Value::Int(2)), ("blend", Value::Int(19))], LayerBlend::Multiply),
        ("Extended key wins", vec![("extendedBlend", Value::Int(2)), ("blend", Value::Int(19))], LayerBlend::Screen),
        ("Explicit normal", vec![("extendedBlend2", Value::Int(0)), ("blend", Value::Int(19))], LayerBlend::Normal),
    ];
    let items = cases.iter().enumerate().map(|(i, (name, fields, _))| {
        let mut l = layer(&format!("B0000000-0000-0000-0000-{i:012}"), name, vec![solid_tile(0, 0, (8, 8), [40, 40, 40, 255])]);
        l.fields = fields.clone();
        TestItem::Layer(l)
    }).collect();
    let outcome = import(&procreate_file(&doc((8, 8), TestCodec::Lzo, items)));
    for (name, _, blend) in &cases {
        assert_eq!(occurrence(&outcome, name).blend, *blend, "{name}");
    }
    assert!(!outcome.report.items.iter().any(|item| matches!(item.kind, ReportKind::BlendModeSubstituted { .. })), "{:?}", outcome.report.items);
}

#[test]
fn add_adds_the_layers_paint_at_its_opacity_like_add_glow() {
    let items = [("Faint light", 0.4), ("Light", 1.0)].iter().enumerate().map(|(i, (name, opacity))| {
        let mut light = layer(&format!("E0000000-0000-0000-0000-{i:012}"), name, vec![solid_tile(0, 0, (8, 8), [60, 40, 20, 128])]);
        light.fields = vec![("extendedBlend2", Value::Int(3)), ("opacity", Value::Real(*opacity))];
        TestItem::Layer(light)
    }).collect();
    let outcome = import(&procreate_file(&doc((8, 8), TestCodec::Lzo, items)));
    for (name, opacity) in [("Faint light", 0.4), ("Light", 1.0)] {
        let light = occurrence(&outcome, name);
        assert_eq!(light.blend, LayerBlend::AddGlow, "{name}");
        assert!((light.opacity - opacity).abs() < 0.01, "{name}: {}", light.opacity);
    }
    assert!(outcome.report.items.is_empty(), "{:?}", outcome.report.items);
}

#[test]
fn damaged_and_truncated_files_are_refused_without_panicking() {
    let bytes = test_procreate_sample();
    let limits = PsdImportLimits::default();
    let cancel = AtomicBool::new(false);
    for cut in [bytes.len() / 2, bytes.len() - 10, 40] {
        assert!(import_psd_bytes(&bytes[..cut], "Cut.procreate", &limits, &cancel).is_err());
    }
    let not_procreate = stored_zip(&[("notes.txt".into(), b"hello".to_vec())]);
    assert!(matches!(import_psd_bytes(&not_procreate, "notes.zip", &limits, &cancel), Err(PsdImportError::NotPsd)));
    let bad_archive = stored_zip(&[("Document.archive".into(), b"bplist00 not really".to_vec())]);
    assert!(import_psd_bytes(&bad_archive, "Bad.procreate", &limits, &cancel).is_err());
    let damaged_tile = procreate_file(&doc((8, 8), TestCodec::Lzo, vec![TestItem::Layer(layer(INK, "Ink", vec![TestTile { col: 0, row: 0, stored: vec![1, 2, 3] }]))]));
    let outcome = import(&damaged_tile);
    assert!(outcome.report.items.iter().any(|item| item.kind == ReportKind::DamagedLayerSkipped));
}

#[test]
fn a_layer_with_one_damaged_tile_keeps_its_readable_paint() {
    for codec in [TestCodec::Lzo, TestCodec::Lz4] {
        let tiles = vec![solid_tile(0, 0, (16, 16), [0, 0, 255, 255]), TestTile { col: 1, row: 0, stored: vec![1, 2, 3] }];
        let mut document = doc((32, 16), codec, vec![TestItem::Layer(layer(INK, "Ink", tiles))]);
        document.composite = Some(vec![solid_tile(0, 0, (16, 16), [0, 0, 255, 255]), solid_tile(1, 0, (16, 16), [255, 0, 0, 255])]);
        let outcome = import(&procreate_file(&document));
        let ink = occurrence(&outcome, "Ink");
        assert_eq!(sample_paint_rgba(&outcome.document, ink, 4, 4), [0, 0, 255, 255], "{codec:?}");
        assert_eq!(sample_paint_rgba(&outcome.document, ink, 20, 4)[3], 0, "{codec:?}");
        let reported: Vec<_> = outcome.report.items.iter().map(|item| (&item.kind, item.layer_name.as_deref(), item.occurrence_id.is_some())).collect();
        assert_eq!(reported, [(&ReportKind::DamagedLayerAreasCleared, Some("Ink"), true)], "{codec:?}");
        let saved = outcome.saved_composite.expect("saved image");
        assert_eq!(saved_rgba(&saved, 20, 4), [255, 0, 0, 255], "{codec:?}");
    }
}

#[test]
fn only_zips_with_a_document_archive_are_procreate_files() {
    let capy = stored_zip(&[("mimetype".into(), b"application/x-capy".to_vec())]);
    let krita = stored_zip(&[("mimetype".into(), b"application/x-krita".to_vec()), ("maindoc.xml".into(), b"<DOC/>".to_vec())]);
    let plain = stored_zip(&[("notes.txt".into(), b"hello".to_vec())]);
    let (limits, cancel) = (PsdImportLimits::default(), AtomicBool::new(false));
    for (name, bytes) in [("Drawing.capy", &capy), ("Painting.kra", &krita), ("notes.zip", &plain)] {
        assert!(!is_procreate(&mut std::io::Cursor::new(bytes)), "{name}");
        assert!(matches!(import_psd_bytes(bytes, name, &limits, &cancel), Err(PsdImportError::NotPsd)), "{name}");
    }
    assert!(!may_be_procreate(&capy) && !may_be_procreate(&krita) && may_be_procreate(&plain));
    assert!(!may_be_procreate(b"8BPS\x00\x01"));
    let mut sample = std::io::Cursor::new(test_procreate_sample());
    sample.set_position(5);
    assert!(is_procreate(&mut sample));
    assert_eq!(sample.position(), 0);
}

#[test]
fn animation_guides_and_reference_layers_are_named_in_the_report_extras() {
    let mut document = doc((8, 8), TestCodec::Lzo, vec![TestItem::Layer(layer(INK, "Frame 1", vec![solid_tile(0, 0, (8, 8), [0, 0, 0, 255])]))]);
    document.objects = vec![
        ("animation", vec![("animationMode", Value::Int(1))]),
        ("drawingguide", vec![("active", Value::Bool(true))]),
        ("selectedSamplerLayer", vec![("UUID", Value::String(INK.into()))]),
    ];
    let outcome = import(&procreate_file(&document));
    assert_eq!(outcome.report.extras.timeline, 1);
    assert_eq!(outcome.report.extras.drawing_guides, 1);
    assert_eq!(outcome.report.extras.reference_layers, 1);
}

#[test]
fn an_embedded_reference_image_is_named_in_the_report_extras_and_adds_no_layer() {
    let mut document = doc((8, 8), TestCodec::Lzo, vec![TestItem::Layer(layer(INK, "Ink", vec![solid_tile(0, 0, (8, 8), [0, 0, 0, 255])]))]);
    document.reference_image = Some(crate::clip::test_support::solid_png(4, 4, THUMBNAIL_BLUE));
    let outcome = import(&procreate_file(&document));
    assert_eq!(outcome.report.extras.reference_images, 1);
    let names: Vec<_> = outcome.document.artwork.occurrences.iter().map(|(_, _, o)| o.name.to_string()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn an_animation_shows_its_current_frame_and_keeps_the_other_frames_as_hidden_layers() {
    let frame = |i: u32, name: &str| layer(&format!("F0000000-0000-0000-0000-{i:012}"), name, vec![solid_tile(0, 0, (8, 8), [0, 0, 0, 255])]);
    let cases = [
        (Primary::Item(3), (false, false), [false, false, false, true, true, false]),
        (Primary::Item(1), (true, false), [true, true, true, false, true, false]),
        (Primary::MaskOf(2), (false, true), [false, true, true, false, true, true]),
    ];
    for (primary, (foreground, background), shown) in cases {
        let mut tint = frame(5, "Tint");
        tint.fields = vec![("clipped", Value::Bool(true))];
        let mut base = frame(3, "Frame 3");
        base.mask = Some((MASK.into(), vec![TestTile { col: 0, row: 0, stored: vec![255; 64] }], false));
        let current = TestItem::Group { name: "Frame 2".into(), fields: Vec::new(), children: vec![TestItem::Layer(frame(2, "Ink"))] };
        let items = vec![TestItem::Layer(frame(4, "Frame 4")), TestItem::Layer(tint), TestItem::Layer(base), current, TestItem::Layer(frame(1, "Frame 1"))];
        let mut document = doc((8, 8), TestCodec::Lzo, items);
        document.objects = vec![("animation", vec![("animationMode", Value::Int(1))])];
        document.fields = vec![("isFirstItemAnimationForeground", Value::Bool(foreground)), ("isLastItemAnimationBackground", Value::Bool(background))];
        document.primary = Some(primary);
        let outcome = import(&procreate_file(&document));
        let visible = ["Frame 4", "Tint", "Frame 3", "Frame 2", "Ink", "Frame 1"].map(|name| occurrence(&outcome, name).visible);
        assert_eq!(visible, shown, "{primary:?}");
        let scene = outcome.document.scene();
        let handle = |name: &str| scene.order().iter().copied().find(|h| scene.occurrence(*h).is_some_and(|o| o.name.as_ref() == name));
        assert_eq!(outcome.document.clipping_base(handle("Tint").unwrap()), handle("Frame 3"), "{primary:?}");
        assert_eq!(outcome.report.extras.timeline, 1);
    }
}

#[test]
fn a_broken_layer_list_reports_each_lost_layer_and_opens_flattened_when_unreadable() {
    let ink = || layer(INK, "Ink", vec![solid_tile(0, 0, (8, 8), [0, 0, 0, 255])]);
    let listed = vec![TestItem::Layer(ink()), TestItem::Unresolved, TestItem::Layer(layer(PAPER, "Blank", Vec::new()))];
    let outcome = import(&procreate_file(&doc((8, 8), TestCodec::Lzo, listed)));
    assert_eq!(sample_paint_rgba(&outcome.document, occurrence(&outcome, "Ink"), 3, 3), [0, 0, 0, 255]);
    assert!(matches!(occurrence(&outcome, "Blank").content, OccurrenceContent::Paint(_)));
    assert_eq!(outcome.report.items.iter().map(|item| &item.kind).collect::<Vec<_>>(), [&ReportKind::DamagedLayerSkipped]);

    let mut unreadable = doc((8, 8), TestCodec::Lzo, vec![TestItem::Layer(ink())]);
    unreadable.fields = vec![("unwrappedLayers", Value::Int(1))];
    unreadable.objects = vec![("layers", unresolved_list())];
    unreadable.composite = Some(vec![solid_tile(0, 0, (8, 8), [10, 200, 60, 255])]);
    let salvaged = import(&procreate_file(&unreadable));
    let names: Vec<_> = salvaged.document.artwork.occurrences.iter().map(|(_, _, o)| o.name.to_string()).collect();
    assert_eq!(names, ["Background"]);
    assert_eq!(sample_paint_rgba(&salvaged.document, occurrence(&salvaged, "Background"), 3, 3), [10, 200, 60, 255]);
    assert!(salvaged.report.items.iter().any(|item| item.kind == ReportKind::DamagedLayersSalvaged));
    unreadable.composite = None;
    assert!(import_psd_bytes(&procreate_file(&unreadable), "Sketch.procreate", &PsdImportLimits::default(), &AtomicBool::new(false)).is_err());

    let mut empty = doc((8, 8), TestCodec::Lzo, Vec::new());
    empty.composite = Some(vec![solid_tile(0, 0, (8, 8), [10, 200, 60, 255])]);
    let outcome = import(&procreate_file(&empty));
    assert_eq!(root_names(&outcome), ["Background color"]);
    assert!(outcome.report.items.is_empty(), "{:?}", outcome.report.items);
}

fn unresolved_list() -> Vec<(&'static str, Value)> {
    vec![("NS.objects", Value::Array(vec![Value::Uid(u64::from(u32::MAX))]))]
}

fn root_names(outcome: &crate::PsdImportOutcome) -> Vec<String> {
    let doc = &outcome.document;
    doc.artwork.stacks.get(doc.composition().result).unwrap().entries.iter().map(|&h| doc.artwork.occurrences.get(h).unwrap().name.to_string()).collect()
}

#[test]
fn a_broken_layer_tree_opens_the_flat_layer_list_and_reports_the_lost_groups() {
    let hidden = || TestItem::Group {
        name: "Hidden".into(),
        fields: vec![("isHidden", Value::Bool(true))],
        children: vec![TestItem::Layer(layer(INK, "Ink", vec![solid_tile(0, 0, (8, 8), [0, 0, 0, 255])]))],
    };
    let paper = || TestItem::Layer(layer(PAPER, "Paper", vec![solid_tile(0, 0, (8, 8), [255, 255, 255, 255])]));
    let masked = || {
        let mut ink = layer(INK, "Ink", vec![solid_tile(0, 0, (8, 8), [0, 0, 0, 255])]);
        ink.mask = Some((MASK.into(), Vec::new(), false));
        TestItem::Layer(ink)
    };
    let childless = |child: TestItem| TestItem::Group { name: "Lost".into(), fields: vec![("children", Value::Uid(0))], children: vec![child] };
    for tree in ["not a list", "unresolved", "null", "not layers", "only a mask", "groups without children"] {
        for composite in [false, true] {
            let mut document = doc((8, 8), TestCodec::Lzo, vec![hidden(), paper()]);
            match tree {
                "not a list" => document.fields = vec![("unwrappedLayers", Value::Int(1))],
                "unresolved" => document.objects = vec![("unwrappedLayers", unresolved_list())],
                "null" => document.fields = vec![("unwrappedLayers", Value::Uid(0))],
                "only a mask" => document.items = vec![TestItem::Foreign(vec![masked(), paper()]), TestItem::MaskOf(0)],
                "groups without children" => document.items = vec![childless(hidden()), childless(paper())],
                _ => document.items = vec![TestItem::Foreign(vec![hidden(), paper()])],
            }
            document.composite = composite.then(|| vec![solid_tile(0, 0, (8, 8), [10, 200, 60, 255])]);
            let outcome = import(&procreate_file(&document));
            let label = format!("tree {tree}, saved image {composite}");
            assert_eq!(root_names(&outcome), ["Ink", "Paper", "Background color"], "{label}");
            assert_eq!(sample_paint_rgba(&outcome.document, occurrence(&outcome, "Ink"), 3, 3), [0, 0, 0, 255], "{label}");
            let reported: Vec<_> = outcome.report.items.iter().map(|item| (&item.kind, item.occurrence_id.is_some())).collect();
            assert_eq!(reported, [(&ReportKind::DamagedGroupsSkipped, false)], "{label}");
            assert_eq!(outcome.saved_composite.is_some(), composite, "{label}");
        }
    }

    let mut legacy = doc((8, 8), TestCodec::Lzo, vec![paper()]);
    legacy.fields = vec![("unwrappedLayers", Value::Null)];
    let outcome = import(&procreate_file(&legacy));
    assert_eq!(root_names(&outcome), ["Paper", "Background color"]);
    assert!(outcome.report.items.is_empty(), "{:?}", outcome.report.items);

    let mut lost = layer(INK, "Lost", Vec::new());
    lost.fields = vec![("UUID", Value::Uid(0))];
    let mut unusable = doc((8, 8), TestCodec::Lzo, vec![TestItem::Layer(lost)]);
    unusable.fields = vec![("unwrappedLayers", Value::Int(1))];
    unusable.composite = Some(vec![solid_tile(0, 0, (8, 8), [10, 200, 60, 255])]);
    let salvaged = import(&procreate_file(&unusable));
    assert_eq!(sample_paint_rgba(&salvaged.document, occurrence(&salvaged, "Background"), 3, 3), [10, 200, 60, 255]);
    assert!(salvaged.report.items.iter().any(|item| item.kind == ReportKind::DamagedLayersSalvaged));
}

#[test]
fn a_skipped_layer_keeps_its_clipped_layers_off_the_layer_below() {
    let painted = |i: u32, name: &str, clipped: bool, readable: bool| {
        let tile = if readable { solid_tile(0, 0, (8, 8), [200, 200, 200, 255]) } else { TestTile { col: 0, row: 0, stored: vec![1, 2, 3] } };
        let mut item = layer(&format!("D0000000-0000-0000-0000-{i:012}"), name, vec![tile]);
        item.fields = vec![("clipped", Value::Bool(clipped))];
        TestItem::Layer(item)
    };
    let lost_shading = || {
        let mut item = layer("D0000000-0000-0000-0000-000000000008", "Lost shading", Vec::new());
        item.fields = vec![("clipped", Value::Bool(true)), ("UUID", Value::Uid(0))];
        TestItem::Layer(item)
    };
    let lost_folder = || TestItem::Group { name: "Lost folder".into(), fields: vec![("isClipped", Value::Bool(true)), ("children", Value::Int(1))], children: Vec::new() };
    let stack = || vec![
        painted(1, "Shine", true, true),
        painted(2, "Broken shine", true, false),
        lost_folder(),
        lost_shading(),
        painted(3, "Figure", false, true),
        painted(4, "Highlight 2", true, true),
        painted(5, "Highlight 1", true, true),
        painted(6, "Broken figure", false, false),
        painted(7, "Landscape", false, true),
    ];
    let in_folder = TestItem::Group { name: "Scene".into(), fields: Vec::new(), children: stack() };
    for (place, items) in [("root", stack()), ("folder", vec![in_folder])] {
        let outcome = import(&procreate_file(&doc((8, 8), TestCodec::Lzo, items)));
        for name in ["Highlight 1", "Highlight 2"] {
            let highlight = occurrence(&outcome, name);
            assert_eq!((highlight.attachment, highlight.visible), (Attachment::None, false), "{place}: {name}");
        }
        let shine = occurrence(&outcome, "Shine");
        assert_eq!((shine.attachment, shine.visible), (Attachment::Clip, true), "{place}");
        let handle = |name: &str| outcome.document.artwork.occurrences.iter().find_map(|(h, _, occ)| (occ.name.as_ref() == name).then_some(h));
        assert_eq!(outcome.document.clipping_base(handle("Shine").unwrap()), handle("Figure"), "{place}");
        for name in ["Landscape", "Figure"] {
            assert_eq!(occurrence(&outcome, name).attachment, Attachment::None, "{place}: {name}");
        }
        let mut reported: Vec<_> = outcome.report.items.iter().map(|item| (item.kind.clone(), item.layer_name.clone().unwrap_or_default(), item.hidden)).collect();
        reported.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(reported, [
            (ReportKind::DamagedLayerSkipped, "Broken figure".into(), false),
            (ReportKind::DamagedLayerSkipped, "Broken shine".into(), false),
            (ReportKind::ClippingDropped, "Highlight 1".into(), true),
            (ReportKind::ClippingDropped, "Highlight 2".into(), true),
            (ReportKind::DamagedLayerSkipped, "Lost folder".into(), false),
            (ReportKind::DamagedLayerSkipped, "Lost shading".into(), false),
        ], "{place}");
    }
}

#[test]
fn missing_group_contents_blank_ids_and_broken_mask_references_are_reported() {
    let painted = |i: u32, name: &str| layer(&format!("E0000000-0000-0000-0000-{i:012}"), name, vec![solid_tile(0, 0, (8, 8), [0, 0, 255, 255])]);
    let mut blank_id = painted(1, "Blank ID");
    blank_id.fields = vec![("UUID", Value::String(String::new()))];
    let mut broken_mask = painted(2, "Broken mask");
    broken_mask.fields = vec![("mask", Value::Uid(u64::from(u32::MAX)))];
    let mut no_mask = painted(3, "No mask");
    no_mask.fields = vec![("mask", Value::Uid(0))];
    let mut spaced_id = painted(5, "Spaced ID");
    spaced_id.fields = vec![("UUID", Value::String(" \t ".into()))];
    let mut spaced_mask = painted(6, "Spaced mask");
    spaced_mask.mask = Some(("  ".into(), Vec::new(), false));
    let tileless = layer("E0000000-0000-0000-0000-000000000007", "Tileless", Vec::new());
    let theme = TestItem::Group { name: "Theme".into(), fields: vec![("children", Value::Uid(0))], children: vec![TestItem::Layer(painted(4, "Layer 5"))] };
    let unlisted = TestItem::Group { name: "Unlisted".into(), fields: vec![("children", Value::Null)], children: vec![TestItem::Layer(painted(8, "Layer 9"))] };
    let empty = TestItem::Group { name: "Empty".into(), fields: Vec::new(), children: Vec::new() };
    let items = [theme, unlisted, empty].into_iter().chain([blank_id, spaced_id, broken_mask, no_mask, spaced_mask, tileless].map(TestItem::Layer)).collect();
    let outcome = import(&procreate_file(&doc((8, 8), TestCodec::Lzo, items)));
    assert_eq!(root_names(&outcome), ["Empty", "Broken mask", "No mask", "Spaced mask", "Tileless", "Background color"]);
    for name in ["Broken mask", "No mask", "Spaced mask"] {
        let kept = occurrence(&outcome, name);
        assert_eq!(sample_paint_rgba(&outcome.document, kept, 3, 3), [0, 0, 255, 255], "{name}");
        assert!(kept.mask.is_none(), "{name}");
    }
    let mut reported: Vec<_> = outcome.report.items.iter().map(|item| (item.kind.clone(), item.layer_name.clone().unwrap_or_default(), item.occurrence_id.is_some())).collect();
    reported.sort_by(|a, b| a.1.cmp(&b.1));
    assert_eq!(reported, [
        (ReportKind::DamagedLayerSkipped, "Blank ID".into(), false),
        (ReportKind::DamagedMaskSkipped, "Broken mask".into(), true),
        (ReportKind::DamagedLayerSkipped, "Spaced ID".into(), false),
        (ReportKind::DamagedMaskSkipped, "Spaced mask".into(), true),
        (ReportKind::DamagedLayerSkipped, "Theme".into(), false),
        (ReportKind::DamagedLayerSkipped, "Unlisted".into(), false),
    ]);
}

#[test]
fn the_layer_limit_counts_each_layer_and_folder_once() {
    let ink = TestItem::Layer(layer(INK, "Ink", vec![solid_tile(0, 0, (16, 16), [200, 30, 30, 255])]));
    let folder = TestItem::Group { name: "Folder".into(), fields: Vec::new(), children: vec![ink] };
    let bytes = procreate_file(&doc((16, 16), TestCodec::Lz4, vec![folder]));
    let (mut limits, cancel) = (PsdImportLimits::default(), AtomicBool::new(false));
    limits.project.layers = 3;
    let outcome = import_psd_bytes(&bytes, "Folder.procreate", &limits, &cancel).unwrap();
    assert!(occurrence(&outcome, "Ink").visible);
    limits.project.layers = 2;
    assert!(matches!(import_psd_bytes(&bytes, "Folder.procreate", &limits, &cancel), Err(PsdImportError::UnsupportedLayerCount { max: 2, .. })));
}

#[test]
fn an_unusable_tile_size_is_damage_while_a_missing_one_means_256() {
    let ink = || vec![TestItem::Layer(layer(INK, "Ink", vec![solid_tile(0, 0, (16, 16), [200, 30, 30, 255])]))];
    let (limits, cancel) = (PsdImportLimits::default(), AtomicBool::new(false));
    for (label, size) in [("zero", Value::Int(0)), ("fractional", Value::Real(4096.5)), ("dangling", Value::Uid(u64::from(u32::MAX)))] {
        let mut unusable = doc((16, 16), TestCodec::Lz4, ink());
        unusable.fields = vec![("tileSize", size)];
        assert!(matches!(import_psd_bytes(&procreate_file(&unusable), "Tiles.procreate", &limits, &cancel), Err(PsdImportError::Parse(_))), "{label}");
    }
    let tiles = vec![solid_tile(0, 0, (256, 16), [200, 30, 30, 255]), solid_tile(1, 0, (4, 16), [30, 200, 30, 255])];
    let mut missing = doc((260, 16), TestCodec::Lz4, vec![TestItem::Layer(layer(INK, "Ink", tiles))]);
    missing.tile = 256;
    missing.fields = vec![("tileSize", Value::Uid(0))];
    let outcome = import(&procreate_file(&missing));
    assert!(outcome.report.items.is_empty(), "{:?}", outcome.report.items);
    let ink = occurrence(&outcome, "Ink");
    assert_eq!(sample_paint_rgba(&outcome.document, ink, 255, 0), [200, 30, 30, 255]);
    assert_eq!(sample_paint_rgba(&outcome.document, ink, 256, 0), [30, 200, 30, 255]);
}

#[test]
fn an_archive_or_nesting_past_the_reader_limits_is_too_large_rather_than_damaged() {
    let mut crowded = doc((16, 16), TestCodec::Lz4, Vec::new());
    crowded.fields = vec![("notes", Value::Array(vec![Value::Int(0); 70_000]))];
    let (mut limits, cancel) = (PsdImportLimits::default(), AtomicBool::new(false));
    assert!(matches!(import_psd_bytes(&procreate_file(&crowded), "Crowded.procreate", &limits, &cancel), Err(PsdImportError::StructureLimitExceeded)));

    let folder = |children| TestItem::Group { name: "Folder".into(), fields: Vec::new(), children };
    let ink = TestItem::Layer(layer(INK, "Ink", vec![solid_tile(0, 0, (16, 16), [200, 30, 30, 255])]));
    let nested = procreate_file(&doc((16, 16), TestCodec::Lz4, vec![folder(vec![folder(vec![folder(vec![ink])])])]));
    limits.max_nesting_depth = 3;
    assert!(import_psd_bytes(&nested, "Nested.procreate", &limits, &cancel).is_ok());
    limits.max_nesting_depth = 2;
    assert!(matches!(import_psd_bytes(&nested, "Nested.procreate", &limits, &cancel), Err(PsdImportError::StructureLimitExceeded)));
}
