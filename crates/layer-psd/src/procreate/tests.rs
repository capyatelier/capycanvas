use super::{
    is_procreate, may_be_procreate,
    test_support::{TestCodec, TestDocument, TestItem, TestTile, apple_lz4, layer, procreate_file, solid_tile, stored_zip, test_procreate_sample},
    tiles::{Orientation, decode_apple_lz4},
};
use crate::{
    PsdImportError, PsdImportLimits, ReportKind, SubstitutedBlend, import_psd_bytes, import_psd_flattened_image,
    import_psd_flattened_image_from_reader, plist::Value, tests::sample_paint_rgba,
};
use layer_core::{LayerBlend, Occurrence, authored::{Attachment, OccurrenceContent}, color::RgbSpace};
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
    TestDocument { size, tile: 16, codec, fields: Vec::new(), objects: Vec::new(), items, thumbnail: None }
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
    assert_eq!(paper.blend, LayerBlend::Darken);
    assert!(outcome.report.items.iter().any(|item| item.kind == ReportKind::BlendModeSubstituted { original: SubstitutedBlend::DarkerColor }));
    let background = occurrence(&outcome, "Background color");
    assert!(!background.visible);
    assert!(matches!(background.content, OccurrenceContent::Effect(_)));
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
    let outcome = import(&procreate_file(&document));
    assert_eq!(outcome.document.composition().color.space, RgbSpace::DisplayP3);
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
