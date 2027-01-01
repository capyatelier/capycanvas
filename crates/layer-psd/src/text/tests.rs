use crate::{
    BakedLayerPixels, ExportChangeKind, ExportTextLoss, PsdBakeKind, PsdExportAnalysis,
    PsdExportOptions, PsdImportLimits, PsdImportOutcome, ReportKind, analyze_psd_export,
    export_psd_bytes, import_psd_bytes,
    export_tests::{PsdBakedAssets, solid_source_image},
    tests::{default_import, single_layer_file_with_blocks},
};
use layer_core::{
    Artwork, Attachment, BlendSpace, EffectApplication, EffectInstance, Occurrence,
    OccurrenceContent, PortableId,
    authored::{
        Affine64,
        text::{
            BreakRules, CharStyle, DigitStyle, FontDescriptor, FontSlant, Frame, FrameKind,
            GlyphOrientation, GroupItem, HangingStops, Length, MixedSizeAlign, ParagraphStyle,
            PunctuationWidth, ResultMode, SpanBody, StepEntry, StepList, StepOp, Story, TextAlign, TextCase,
            TextDirection, TextItem, TextResult, TextState, WritingMode,
        },
        vector::{
            Anchor, AnchorKind, Cap, ItemId, Join, Paint, PaintEntry, PathGeometry, PathItem, Record, Slot,
            Stroke, Style, Subpath, VectorObject,
        },
    },
    bundled_effect_catalog,
    color::{RgbColor, RgbSpace, SampleDepth, source::retained_source_bytes},
};
use psd_format::{
    LayerRecord, PsdFile, TaggedBlock, VersionedDescriptor,
    text::{
        GlobalText, RomanDirection, TypeAlign, TypeCaps, TypeColor, TypeKerning, TypeLineRules,
        TypeLineUp, TypeOutline, TypeParagraph, TypePath, TypePosition, TypePunctuation, TypeShape, TypeStyle, TypeText, TypeWarp,
        WARP_STYLES, read_type_layer, type_language, write_global_text, write_type_layer,
    },
};
use std::sync::{Arc, atomic::AtomicBool};

const SIZE: [u32; 2] = [64, 48];

fn words(text: &str) -> TypeText {
    let style = TypeStyle {
        font: "BangersCapy-Regular".into(),
        size: 24.0,
        color: TypeColor::Rgb([1.0, 0.0, 0.0]),
        ..TypeStyle::default()
    };
    TypeText {
        text: text.into(),
        runs: if text.is_empty() { Vec::new() } else { vec![(text.len(), style.clone())] },
        end_style: style,
        paragraphs: vec![TypeParagraph::default(); text.matches('\n').count() + 1],
        transform: [1.0, 0.0, 0.0, 1.0, 10.0, 30.0],
        ..TypeText::default()
    }
}

fn type_file(text: &TypeText, with_pixels: bool) -> PsdFile {
    let block = TaggedBlock::new(*b"TySh", write_type_layer(text, 0).unwrap());
    let mut file = single_layer_file_with_blocks(SIZE[0], SIZE[1], "Shout", vec![block], with_pixels);
    if let Some(global) = write_global_text(std::slice::from_ref(text)) {
        file.global_blocks.push(TaggedBlock::new(*b"Txt2", global));
    }
    file
}

fn opened(text: &TypeText) -> PsdImportOutcome {
    default_import(&type_file(text, true).to_bytes().unwrap())
}

fn vectors(artwork: &Artwork) -> Vec<&VectorObject> {
    artwork.vectors.iter().map(|(_, _, vector)| vector).collect()
}

fn text_item(artwork: &Artwork) -> &TextItem {
    let vectors = vectors(artwork);
    let [vector] = vectors[..] else { panic!("one layer of text") };
    vector.records().find_map(|(_, record)| record.text()).expect("a text")
}

fn editable(item: &TextItem) -> (&Story, &Frame, &TextResult) {
    match item.state() {
        TextState::Editable { story, frame, result: Some(result) } => (story, frame, result),
        state => panic!("{state:?}"),
    }
}

fn exported(artwork: &Artwork) -> (PsdFile, PsdExportAnalysis) {
    let analysis = analyze_psd_export(artwork).unwrap();
    let pixels = || solid_source_image(SIZE, RgbSpace::Srgb, SampleDepth::U8, [0.5, 0.5, 0.5, 1.0]);
    let layers = analysis.bakes.iter().map(|bake| {
        (bake.key, BakedLayerPixels { image: pixels(), origin: [0, 0] })
    });
    let mut baker = PsdBakedAssets { composite: pixels(), layers: layers.collect() };
    let options = PsdExportOptions::default();
    let cancelled = AtomicBool::new(false);
    let (bytes, _) = export_psd_bytes(artwork, &analysis, &mut baker, &options, &cancelled).unwrap();
    (PsdFile::from_bytes(&bytes).unwrap(), analysis)
}

fn layers(file: &PsdFile) -> &[LayerRecord] {
    &file.layer_info.as_ref().unwrap().layers
}

fn type_layers(file: &PsdFile) -> Vec<TypeText> {
    let global = file.global_block(b"Txt2").and_then(|block| GlobalText::parse(&block.data));
    layers(file)
        .iter()
        .filter_map(|layer| read_type_layer(&layer.block(b"TySh")?.data, global.as_ref()))
        .collect()
}

fn losses(analysis: &PsdExportAnalysis) -> Vec<ExportTextLoss> {
    let settings = analysis.report.items.iter().filter_map(|item| match &item.kind {
        ExportChangeKind::TextLosesWhenEdited { settings } => Some(settings.clone()),
        _ => None,
    });
    settings.flatten().collect()
}

fn vector_layer(object: VectorObject) -> Artwork {
    let mut artwork = Artwork::new(SIZE).unwrap();
    let vector = artwork.vectors.insert(PortableId::random(), object).unwrap();
    let layer = Occurrence::new(OccurrenceContent::Vector(vector), "Lettering");
    let layer = artwork.occurrences.insert(PortableId::random(), layer).unwrap();
    let composition = artwork.compositions.get_mut(artwork.root).unwrap();
    composition.blend = BlendSpace::Perceptual;
    let root = composition.result;
    artwork.stacks.get_mut(root).unwrap().entries = vec![layer];
    artwork
}

fn plain_story(text: &str, style: CharStyle, paragraph: ParagraphStyle, writing: WritingMode) -> Story {
    let font = FontDescriptor {
        postscript: Some("BangersCapy-Regular".into()),
        ..FontDescriptor::new(vec!["Bangers Capy".into()])
    };
    Story::plain(text, font, style, paragraph, writing).unwrap()
}

fn sized() -> CharStyle {
    CharStyle { size: Some(24.0), ..CharStyle::default() }
}

fn text_object(story: &Story, frame: &Frame) -> VectorObject {
    let result = super::import::picture_result(story.text.len(), None);
    let place = Affine64([1.0, 0.0, 0.0, 1.0, 10.0, 30.0]);
    VectorObject::default().with_text(story, frame, &result, &[], place).unwrap().0
}

fn stepped(object: &VectorObject, steps: Vec<StepEntry>) -> VectorObject {
    let records = object.records().map(|(_, record)| match record {
        Record::Text(text) => {
            let mut text = text.clone();
            text.steps = Some(Arc::new(StepList::new(steps.clone())));
            Record::Text(text)
        }
        record => record.clone(),
    });
    rebuilt(object, records.collect())
}

fn rebuilt(object: &VectorObject, records: Vec<Record>) -> VectorObject {
    let chunks = VectorObject::from_records(records).chunks().to_vec();
    VectorObject::with_slots(chunks, object.slots().clone())
}

fn stroke(paint: Paint, width: f64) -> Stroke {
    Stroke {
        paint,
        width,
        cap: Cap::Butt,
        join: Join::Miter,
        miter_limit: 4.0,
        profile: None,
        ink_profile: None,
        unknown: None,
    }
}

fn triangle(id: u64) -> Record {
    let corner = |x: f64, y: f64| Anchor::new([x, y], [0.0; 2], [0.0; 2], AnchorKind::CORNER);
    let subpath = Subpath::new(&[corner(0.0, 0.0), corner(20.0, 0.0), corner(0.0, 20.0)], true);
    let geometry = Arc::new(PathGeometry::new(vec![subpath]).unwrap());
    let blue = Paint::color(color([0.0, 0.0, 1.0, 1.0]));
    let style = Style::new(vec![PaintEntry::Stroke(stroke(blue, 2.0))]);
    Record::Path(PathItem::new(ItemId(id), geometry, Arc::new(style)))
}

fn color(rgba: [f32; 4]) -> RgbColor {
    RgbColor::new(RgbSpace::Srgb, rgba).unwrap()
}

fn outline(width: f64) -> StepEntry {
    let paint = Paint::color(color([0.0, 0.0, 1.0, 0.5]));
    StepEntry::Paint(PaintEntry::Stroke(stroke(paint, width)))
}

fn shout() -> VectorObject {
    let story = plain_story("POW", sized(), ParagraphStyle::default(), WritingMode::HorizontalTb);
    text_object(&story, &Frame::point())
}

fn stroke_effect(layer: &LayerRecord) -> Option<(String, f64, f64)> {
    let effects = VersionedDescriptor::from_bytes(&layer.block(b"lfx2")?.data[4..]).unwrap();
    let stroke = effects.descriptor.get_object("FrFX")?;
    Some((stroke.get_enum("Styl")?, stroke.get_number("Sz  ")?, stroke.get_number("Opct")?))
}

fn names(file: &PsdFile) -> Vec<String> {
    layers(file).iter().map(LayerRecord::name).collect()
}

fn contents() -> StepEntry {
    StepEntry::Contents { unknown: None }
}

fn map(op: StepOp) -> StepEntry {
    StepEntry::Map { op: Arc::new(op), unknown: None }
}

#[test]
fn a_type_layer_opens_as_live_text_showing_the_saved_picture() {
    let mut text = words("POW!\nBANG");
    text.runs = vec![(5, text.end_style.clone()), (4, TypeStyle { size: 40.0, ..text.end_style.clone() })];
    text.paragraphs[1].align = TypeAlign::Center;
    let outcome = opened(&text);
    assert_eq!(outcome.report.items, []);

    let item = text_item(&outcome.document.artwork);
    let (story, frame, result) = editable(item);
    assert_eq!(&*story.text, "POW!\nBANG");
    assert_eq!(story.runs.iter().map(|run| run.0).collect::<Vec<_>>(), [5, 4]);
    assert_eq!(story.chars.iter().map(|style| style.size.unwrap()).collect::<Vec<_>>(), [24.0, 40.0]);
    assert_eq!(story.fonts[0].postscript.as_deref(), Some("BangersCapy-Regular"));
    assert_eq!(&*story.fonts[0].families[0], "Bangers Capy");
    let second = story.para_rows[1].0 as usize;
    assert_eq!(story.paragraphs[second].alignment, Some(TextAlign::Center));
    assert_eq!(frame, &Frame::point());
    assert_eq!(item.placement, Affine64([1.0, 0.0, 0.0, 1.0, 10.0, 30.0]));
    assert_eq!(result.mode(), ResultMode::SourcePixels);
    assert_eq!(vectors(&outcome.document.artwork)[0].bounds(), Some([0.0, 0.0, 64.0, 48.0]));
}

#[test]
fn words_without_saved_pixels_stay_live_and_are_reported() {
    let outcome = default_import(&type_file(&words("Quiet"), false).to_bytes().unwrap());
    let (story, ..) = editable(text_item(&outcome.document.artwork));
    assert_eq!(&*story.text, "Quiet");
    let kinds: Vec<_> = outcome.report.items.iter().map(|item| &item.kind).collect();
    assert_eq!(kinds, [&ReportKind::TextWithoutPixels]);
}

#[test]
fn photoshop_text_saved_again_untouched_keeps_its_data() {
    let mut styled = words("Don’t STOP\u{2028}now 12\nLast line");
    let base = styled.end_style.clone();
    styled.runs = vec![
        (12, TypeStyle {
            leading: Some(30.0),
            tracking: -25.0,
            kerning: TypeKerning::Off,
            baseline_shift: 3.0,
            scale: [0.8, 1.1],
            caps: TypeCaps::Small,
            ..base.clone()
        }),
        (8, TypeStyle {
            position: TypePosition::Superscript,
            faux_bold: true,
            faux_italic: true,
            underline: true,
            strikethrough: true,
            features: vec![(*b"dlig", 1), (*b"liga", 0)],
            alpha: 0.5,
            ..base.clone()
        }),
        (styled.text.len() - 20, base.clone()),
    ];
    styled.kerns = vec![(1, -40), (8, 100)];
    styled.paragraphs = vec![
        TypeParagraph {
            align: TypeAlign::JustifyCenter,
            first_indent: 12.0,
            start_indent: 4.0,
            end_indent: 5.0,
            space_before: 6.0,
            space_after: 7.0,
            auto_leading: 1.4,
            hyphenate: true,
            ..TypeParagraph::default()
        },
        TypeParagraph { align: TypeAlign::Right, ..TypeParagraph::default() },
    ];
    let boxed = TypeText {
        shape: TypeShape::Box([0.0, 0.0, 50.0, 40.0]),
        bounds: [0.0, 0.0, 50.0, 40.0],
        transform: [0.8, 0.6, -0.6, 0.8, 12.0, 2.0],
        ..styled.clone()
    };
    let mut column = words("第12話ABC");
    column.vertical = true;
    column.runs = vec![
        (3, base.clone()),
        (2, TypeStyle { roman: RomanDirection::Combined, ..base.clone() }),
        (3, base.clone()),
        (3, TypeStyle { roman: RomanDirection::Upright, ..base.clone() }),
    ];
    let lying = TypeStyle { roman: RomanDirection::Sideways, ..base.clone() };
    let sideways = TypeText {
        vertical: true,
        runs: vec![(3, base.clone()), (5, lying.clone())],
        end_style: lying,
        ..words("話ABC12")
    };
    let mut ringed = words("Ring O");
    let blue = TypeOutline { color: TypeColor::Rgb([0.0, 0.0, 1.0]), alpha: 0.5, width: 2.0, under_fill: false };
    let hollow = TypeStyle { filled: false, color: TypeColor::Rgb([0.0; 3]), ..base.clone() };
    ringed.runs = vec![
        (1, TypeStyle { outline: Some(blue), ..base.clone() }),
        (1, TypeStyle { outline: Some(TypeOutline { under_fill: true, ..blue }), ..base.clone() }),
        (1, TypeStyle { outline: Some(blue), ..hollow.clone() }),
        (1, hollow),
        (1, TypeStyle { language: type_language("ja"), ..base.clone() }),
        (1, TypeStyle { features: vec![(*b"calt", 0), (*b"salt", 3)], ..base.clone() }),
    ];
    let on_path = TypeText {
        shape: TypeShape::Path(TypePath {
            segments: vec![[[0.0, 0.0], [10.0, -20.0], [30.0, -20.0], [40.0, 0.0]]],
            closed: false,
            start: 5.0,
            end: Some(30.0),
            reversed: false,
        }),
        ..words("Around")
    };
    for text in [words("One"), words(""), words("Two\n"), styled, boxed, column, sideways, ringed, on_path] {
        let outcome = opened(&text);
        assert_eq!(outcome.report.items, [], "{}", text.text);
        let (file, analysis) = exported(&outcome.document.artwork);
        assert_eq!(losses(&analysis), [], "{}", text.text);
        let mut before = type_layers(&type_file(&text, true));
        let after = type_layers(&file);
        if !matches!(text.shape, TypeShape::Box(_)) {
            before[0].bounds = after[0].bounds;
        }
        assert_eq!(after, before);
    }
}

#[test]
fn text_in_a_shape_keeps_the_shape_and_says_its_lines_may_change() {
    let corners = [[20.0, 0.0], [40.0, 30.0], [0.0, 30.0], [20.0, 0.0]];
    let sides = corners.windows(2).map(|side| [side[0], side[0], side[1], side[1]]).collect();
    let text = TypeText { shape: TypeShape::Area(sides), bounds: [0.0, 0.0, 40.0, 30.0], ..words("In a tent") };
    let outcome = opened(&text);
    let kinds: Vec<_> = outcome.report.items.iter().map(|item| &item.kind).collect();
    assert_eq!(kinds, [&ReportKind::TextInShape]);
    let (_, frame, _) = editable(text_item(&outcome.document.artwork));
    assert_eq!((frame.kind, frame.regions.as_ref().unwrap().len()), (FrameKind::Area, 1));
    let (file, analysis) = exported(&outcome.document.artwork);
    assert_eq!(losses(&analysis), []);
    assert_eq!(type_layers(&file), [text]);
}

#[test]
fn a_picture_over_the_limit_stays_a_paint_layer() {
    let mut file = type_file(&words("Big"), true);
    let layers = &mut file.layer_info.as_mut().unwrap().layers;
    layers.push(layers[0].clone());
    let bytes = file.to_bytes().unwrap();
    let opened = |asset_bytes: u64| {
        let mut limits = PsdImportLimits::default();
        limits.project.asset_bytes = asset_bytes;
        import_psd_bytes(&bytes, "test.psd", &limits, &AtomicBool::new(false)).unwrap()
    };
    let both = opened(u64::MAX).document.artwork;
    let [first, _] = vectors(&both)[..] else { panic!("two layers of text") };
    let Some(Slot::Image(image)) = first.slots().iter().find(|slot| matches!(slot, Slot::Image(_))) else { panic!() };
    let picture = retained_source_bytes([image.storage().as_ref()]) + image.owner_metadata_bytes();
    assert_eq!(vectors(&opened(picture as u64 * 2).document.artwork).len(), 2);
    let kept = opened(picture as u64 * 2 - 1);
    assert_eq!(vectors(&kept.document.artwork).len(), 1);
    assert_eq!(kept.report.items[0].kind, ReportKind::TextAsPixels);
}

#[test]
fn hand_kerning_covers_whole_letters() {
    let written = "Ae\u{301}V\u{308}👩\u{200d}🚀!";
    let mut text = words(written);
    text.kerns = vec![(1, -10), (4, -20), (7, -30), (18, -40)];
    let outcome = opened(&text);
    let (story, ..) = editable(text_item(&outcome.document.artwork));
    let pairs: Vec<_> = story
        .spans
        .iter()
        .map(|span| {
            let SpanBody::Pair(pair) = &span.body else { panic!() };
            let start = span.range.start as usize;
            (&written[start..start + span.range.len as usize], pair.seam)
        })
        .collect();
    let whole = [("Ae\u{301}", 1), ("e\u{301}V\u{308}", 3), ("V\u{308}👩\u{200d}🚀", 3), ("👩\u{200d}🚀!", 11)];
    assert_eq!(pairs, whole);
    for (written, seam, pairs) in [("AB\u{200d}\nC", 1, 1), ("AB\u{200d}\u{2028}C", 1, 1), ("A\u{200d}\n\u{301}B", 7, 1), ("A\u{200d}\n\u{301}B", 5, 0)] {
        let mut text = words(written);
        text.kerns = vec![(seam, -10)];
        let outcome = opened(&text);
        let (story, ..) = editable(text_item(&outcome.document.artwork));
        assert_eq!(story.spans.len(), pairs, "{written:?}");
        for span in &story.spans {
            let range = span.range.start as usize..(span.range.start + span.range.len) as usize;
            assert!(!written[range].contains(['\n', '\u{2028}']), "{written:?} {span:?}");
        }
    }
}

#[test]
fn many_kerned_letters_import_in_linear_time() {
    let build = |n: usize| {
        let mut text = words(&"a".repeat(n));
        text.kerns = (1..n).map(|seam| (seam, -10)).collect();
        text
    };
    let sample = |n: usize| {
        let text = build(n);
        let t0 = std::time::Instant::now();
        let outcome = opened(&text);
        let dt = t0.elapsed();
        let (story, ..) = editable(text_item(&outcome.document.artwork));
        assert_eq!(story.spans.len(), n - 1);
        dt
    };
    let _ = sample(500);
    let times = |n: usize| {
        let mut v = [sample(n), sample(n), sample(n)];
        v.sort();
        v[1]
    };
    let t10 = times(10_000);
    let t20 = times(20_000);
    assert!(t20 < t10 * 3, "20k kerned letters took {t20:?} vs 10k {t10:?}");
}

#[test]
fn what_only_the_file_knows_survives_both_ways() {
    let mut text = words("Riding along");
    let outline = TypeOutline { color: TypeColor::Rgb([0.0, 0.0, 1.0]), alpha: 1.0, width: 0.0, under_fill: false };
    text.runs[0].1 = TypeStyle { font_version: "Version 5.00x-4".into(), outline: Some(outline), ..text.end_style.clone() };
    text.end_style = text.runs[0].1.clone();
    text.shape = TypeShape::Path(TypePath {
        segments: vec![[[0.0, 0.0], [0.0, 0.0], [4.0, 0.0], [4.0, 0.0]]], closed: false, start: 0.0, end: None, reversed: false,
    });
    for no_room in [false, true] {
        text.no_room = no_room;
        let artwork = opened(&text).document.artwork;
        let (story, _, result) = editable(text_item(&artwork));
        assert_eq!(story.fonts[0].version.as_deref(), Some("Version 5.00x-4"));
        assert_eq!(story.chars[0].paint.as_ref().unwrap().strokes().map(|stroke| stroke.width).collect::<Vec<_>>(), [0.0]);
        assert_eq!(result.consumed.len, if no_room { 0 } else { 12 }, "the path shows its plus where words are cut");
        let written = &type_layers(&exported(&artwork).0)[0];
        assert_eq!((&written.runs, written.no_room), (&text.runs, no_room));
    }
}

#[test]
fn font_requests_say_only_what_the_name_does() {
    let request = |name: &str| {
        let mut text = words("Aa");
        text.runs[0].1.font = name.into();
        let outcome = opened(&text);
        let (story, ..) = editable(text_item(&outcome.document.artwork));
        story.fonts[story.chars[story.runs[0].1 as usize].face as usize].clone()
    };
    let narrow = request("Univers-SemiCondensedOblique");
    assert_eq!((narrow.width, narrow.slant), (Some(0.875), None), "a name holds no angle");
    assert_eq!(request("MyriadPro-BoldSemiExtendedIt").width, Some(1.125));
    assert_eq!(request("Univers-CondensedItalic").slant, Some(FontSlant::Italic));
    let weights = ["HiraginoSans-W6", "HiraKakuStdN-W8", "GillSans-UltraBold", "Lato-Light", "Georgia"].map(|name| request(name).weight);
    assert_eq!(weights, [Some(600.0), Some(800.0), Some(900.0), Some(300.0), None]);
    let unnamed = request("");
    assert_eq!((unnamed.postscript.as_deref(), &*unnamed.families[0]), (None, "sans-serif"));
}

#[test]
fn only_letters_that_lie_down_take_a_sideways_direction() {
    let mut text = words("話ABC、12");
    text.vertical = true;
    text.runs[0].1.roman = RomanDirection::Sideways;
    let directions = |text: &TypeText| {
        let outcome = opened(text);
        let (story, ..) = editable(text_item(&outcome.document.artwork));
        let direction = |&(len, style): &(u64, u64)| (len, story.chars[style as usize].orientation);
        story.runs.iter().map(direction).collect::<Vec<_>>()
    };
    let lying = Some(GlyphOrientation::Sideways);
    assert_eq!(directions(&text), [(3, None), (3, lying), (3, None), (2, lying)]);
    text.runs[0].1.roman = RomanDirection::Mixed;
    assert_eq!(directions(&text), [(11, None)]);
}

#[test]
fn a_bend_keeps_the_area_photoshop_measured() {
    let warp = TypeWarp { style: 0, vertical: false, bend: 0.5, horizontal: 0.0, perspective: 0.0 };
    let text = TypeText {
        shape: TypeShape::Box([5.0, 5.0, 45.0, 35.0]),
        bounds: [7.0, 6.0, 40.0, 20.0],
        warp: Some(warp),
        ..words("Bend")
    };
    let outcome = opened(&text);
    let steps = text_item(&outcome.document.artwork).steps.clone().unwrap();
    let StepEntry::Map { op, .. } = &steps.entries[0] else { panic!() };
    assert!(matches!(**op, StepOp::Bend { rect: [2.0, 1.0, 33.0, 14.0], .. }), "{op:?}");
}

#[test]
fn a_warp_beyond_numerical_support_is_dropped_and_the_psd_still_opens() {
    let text = TypeText {
        shape: TypeShape::Point,
        bounds: [0.0, -90.52734375, 1e-308, 21.19140625],
        warp: Some(TypeWarp { style: 0, vertical: false, bend: -1.0, horizontal: 0.0, perspective: 0.0 }),
        ..words("H")
    };
    let outcome = opened(&text);
    let item = text_item(&outcome.document.artwork);
    assert!(item.steps.is_none(), "unsupported warp step must be dropped");
    assert!(!item.media.is_empty(), "Photoshop pixel image must be kept");
    let (story, _, result) = editable(item);
    assert_eq!(&*story.text, "H");
    assert_eq!(result.playback.mode(), ResultMode::SourcePixels);
}

#[test]
fn every_preset_bend_survives_both_ways() {
    for style in 0..WARP_STYLES.len() {
        let mut text = words("Bend");
        text.warp = Some(TypeWarp { style, vertical: style % 2 == 1, bend: 0.5, horizontal: -0.25, perspective: 0.125 });
        text.bounds = [0.0, -20.0, 48.0, 5.0];
        let outcome = opened(&text);
        let steps = text_item(&outcome.document.artwork).steps.clone().unwrap();
        let bend = StepOp::Bend {
            style: style as u8 + 1,
            vertical: style % 2 == 1,
            bend: 0.5,
            hd: -0.25,
            vd: 0.125,
            rect: [0.0, -20.0, 48.0, 25.0],
        };
        assert_eq!(steps.entries.to_vec(), [map(bend), contents()]);
        let (file, analysis) = exported(&outcome.document.artwork);
        assert_eq!(losses(&analysis), []);
        assert_eq!(type_layers(&file), [text]);
    }
}

#[test]
fn capy_text_is_written_as_photoshop_type() {
    let style = CharStyle { case: Some(TextCase::Capitalize), digits: Some(DigitStyle::Arabic), ..sized() };
    let story = plain_story("ahoy there\u{2028}12\nend", style, ParagraphStyle::default(), WritingMode::HorizontalTb);
    let artwork = vector_layer(text_object(&story, &Frame::box_frame(100.0, 60.0)));
    let (file, analysis) = exported(&artwork);
    assert_eq!(analysis.report.items, []);
    assert_eq!(names(&file), ["Lettering"]);
    let [text] = &type_layers(&file)[..] else { panic!() };
    assert_eq!(text.text, "Ahoy There\u{2028}12\nEnd");
    assert!(text.runs[0].1.hindi_digits);
    assert_eq!(text.shape, TypeShape::Box([0.0, 0.0, 100.0, 60.0]));
    assert_eq!(text.transform, [1.0, 0.0, 0.0, 1.0, 10.0, 30.0]);
    assert_eq!(text.runs[0].1.font, "BangersCapy-Regular");
    assert_eq!(text.paragraphs[0].align, TypeAlign::Left);
}

#[test]
fn right_to_left_words_keep_their_order_and_side() {
    let story = plain_story("שלום\nHello", sized(), ParagraphStyle::default(), WritingMode::HorizontalTb);
    let (file, analysis) = exported(&vector_layer(text_object(&story, &Frame::point())));
    let [text] = &type_layers(&file)[..] else { panic!() };
    assert_eq!(text.text, "שלום\nHello");
    assert_eq!(text.paragraphs.iter().map(|p| p.align).collect::<Vec<_>>(), [TypeAlign::Right, TypeAlign::Left]);
    assert_eq!(text.paragraphs.iter().map(|p| p.right_to_left).collect::<Vec<_>>(), [Some(true), None]);
    assert_eq!(losses(&analysis), []);
}

#[test]
fn settings_for_asian_text_survive_both_ways() {
    let mut text = words("日本\nabc\n12");
    let paragraph = text.paragraphs[0];
    text.runs[0].1.hindi_digits = true;
    text.end_style.hindi_digits = true;
    text.paragraphs = vec![
        TypeParagraph { line_rules: Some(TypeLineRules::Hard), punctuation: Some(TypePunctuation::Half), hanging_stops: true, ..paragraph },
        TypeParagraph { line_rules: Some(TypeLineRules::Off), punctuation: Some(TypePunctuation::Off), right_to_left: Some(false), ..paragraph },
        TypeParagraph { line_rules: Some(TypeLineRules::Soft), punctuation: Some(TypePunctuation::Full), right_to_left: Some(true), ..paragraph },
    ];
    let artwork = opened(&text).document.artwork;
    let (story, ..) = editable(text_item(&artwork));
    let saved: Vec<_> = story.para_rows.iter().map(|&(row, _)| &story.paragraphs[row as usize]).collect();
    assert_eq!(saved.iter().map(|p| p.break_rules).collect::<Vec<_>>(), [Some(BreakRules::Strict), Some(BreakRules::Loose), Some(BreakRules::Normal)]);
    assert_eq!(saved.iter().map(|p| p.hanging_stops).collect::<Vec<_>>(), [Some(HangingStops::WhenNeeded), None, None]);
    assert_eq!(saved.iter().map(|p| p.punctuation_width).collect::<Vec<_>>(), [Some(PunctuationWidth::Half), None, Some(PunctuationWidth::Full)]);
    assert_eq!(saved.iter().map(|p| p.gap_beside_latin).collect::<Vec<_>>(), [None, Some(Length::em(0.0)), None]);
    assert_eq!(saved.iter().map(|p| p.direction).collect::<Vec<_>>(), [None, Some(TextDirection::Ltr), Some(TextDirection::Rtl)]);
    assert!(story.chars.iter().all(|style| style.digits == Some(DigitStyle::Arabic)));
    let (file, analysis) = exported(&artwork);
    assert_eq!(losses(&analysis), []);
    assert_eq!(type_layers(&file)[0].paragraphs, text.paragraphs);
    assert_eq!(type_layers(&file)[0].runs, text.runs);
}

#[test]
fn metric_kerning_closes_the_cells_of_east_asian_letters_both_ways() {
    let wanted = |kerning, own: &[(&[u8; 4], u32)], words_of: &str, vertical: bool, expected: &[(&[u8; 4], u32)]| {
        let mut text = TypeText { vertical, ..words(words_of) };
        for style in [&mut text.runs[0].1, &mut text.end_style] {
            style.kerning = kerning;
            style.features = own.iter().map(|&(tag, value)| (*tag, value)).collect();
        }
        let artwork = opened(&text).document.artwork;
        let (story, ..) = editable(text_item(&artwork));
        for style in &story.chars {
            let features: Vec<_> = style.features.iter().flatten().map(|(tag, value)| (&tag.0, *value)).collect();
            assert_eq!(features, expected, "{words_of} {kerning:?} {vertical}");
        }
        let saved = &type_layers(&exported(&artwork).0)[0];
        assert_eq!((&saved.runs, &saved.end_style), (&text.runs, &text.end_style), "{words_of} {kerning:?} {vertical}");
    };
    let (palt, vpal) = ((b"palt", 1), (b"vpal", 1));
    for (vertical, closed) in [(false, palt), (true, vpal)] {
        wanted(TypeKerning::Metrics, &[], "カーテン", vertical, &[closed]);
        wanted(TypeKerning::Metrics, &[(b"dlig", 1), palt], "カーテン", vertical, &[(b"dlig", 1), palt, vpal]);
        for kerning in [TypeKerning::LatinMetrics, TypeKerning::Optical, TypeKerning::Off] {
            wanted(kerning, &[], "カーテン", vertical, &[]);
        }
        wanted(TypeKerning::Off, &[palt], "カーテン", vertical, &[palt, vpal]);
        wanted(TypeKerning::Metrics, &[], "Curtain", vertical, &[]);
    }
    let artwork = vector_layer(text_object(&plain_story("カーテン", sized(), ParagraphStyle::default(), WritingMode::HorizontalTb), &Frame::point()));
    assert_eq!(type_layers(&exported(&artwork).0)[0].runs[0].1.kerning, TypeKerning::LatinMetrics, "our own letters keep their cells");
}

#[test]
fn letters_of_different_sizes_meet_on_the_same_side_both_ways() {
    let mut text = words("大小\n大小\n大小");
    let (large, small) = (text.end_style.clone(), TypeStyle { size: 9.0, ..text.end_style.clone() });
    text.runs = [3, 4, 3, 4, 3, 3].into_iter().zip([&large, &small].into_iter().cycle().cloned()).collect();
    text.vertical = true;
    for (paragraph, line_up) in text.paragraphs.iter_mut().zip([TypeLineUp::Baseline, TypeLineUp::Top, TypeLineUp::Bottom]) {
        paragraph.line_up = Some(line_up);
    }
    let artwork = opened(&text).document.artwork;
    let (story, ..) = editable(text_item(&artwork));
    let saved: Vec<_> = story.para_rows.iter().map(|&(row, _)| story.paragraphs[row as usize].mixed_sizes).collect();
    assert_eq!(saved, [Some(MixedSizeAlign::Baseline), Some(MixedSizeAlign::Top), Some(MixedSizeAlign::Bottom)]);
    let (file, analysis) = exported(&artwork);
    assert_eq!(losses(&analysis), []);
    assert_eq!((&type_layers(&file)[0].paragraphs, &type_layers(&file)[0].runs), (&text.paragraphs, &text.runs));

    let across = |mixed_sizes| {
        let paragraph = ParagraphStyle { mixed_sizes: Some(mixed_sizes), ..ParagraphStyle::default() };
        let (file, analysis) = exported(&vector_layer(text_object(&plain_story("Aa", sized(), paragraph, WritingMode::HorizontalTb), &Frame::point())));
        (type_layers(&file)[0].paragraphs[0].line_up, losses(&analysis))
    };
    assert_eq!(across(MixedSizeAlign::Baseline), (Some(TypeLineUp::Baseline), vec![]));
    assert_eq!(across(MixedSizeAlign::Top), (None, vec![ExportTextLoss::LineRules]));
}

#[test]
fn short_numbers_stand_upright_in_columns() {
    let numbers = ParagraphStyle { upright_numbers: Some((2, true)), ..ParagraphStyle::default() };
    let story = plain_story("第12話！？1234", sized(), numbers, WritingMode::VerticalRl);
    let (file, analysis) = exported(&vector_layer(text_object(&story, &Frame::point())));
    let [text] = &type_layers(&file)[..] else { panic!() };
    assert!(text.vertical);
    let combined: Vec<_> = text.runs.iter().map(|(len, style)| (*len, style.roman == RomanDirection::Combined)).collect();
    assert_eq!(combined, [(3, false), (2, true), (3, false), (6, true), (4, false)]);
    assert_eq!(losses(&analysis), []);
}

#[test]
fn settings_photoshop_lacks_are_named_and_the_words_stay_live() {
    let corners = [[0.0, 0.0], [50.0, 5.0], [45.0, 30.0], [0.0, 25.0]];
    let perspective = StepOp::Perspective { rect: [0.0, 0.0, 50.0, 25.0], corners };
    let object = stepped(&shout(), vec![outline(6.0), outline(2.0), contents(), map(perspective)]);
    let (file, analysis) = exported(&vector_layer(object));
    assert_eq!(type_layers(&file).len(), 1);
    assert_eq!(losses(&analysis), [ExportTextLoss::Outlines, ExportTextLoss::Perspective]);
    assert_eq!(stroke_effect(&layers(&file)[0]), None);
}

#[test]
fn one_plain_outline_becomes_a_layer_stroke_over_pixels_without_it() {
    for (steps, stroke) in [
        (vec![outline(6.0), contents()], ("OutF", 3.0)),
        (vec![contents(), outline(6.0)], ("CtrF", 6.0)),
    ] {
        let (file, analysis) = exported(&vector_layer(stepped(&shout(), steps)));
        assert_eq!(analysis.report.items, []);
        assert_eq!(stroke_effect(&layers(&file)[0]), Some((stroke.0.into(), stroke.1, 50.0)));
        let [bake] = &analysis.bakes[..] else { panic!() };
        let PsdBakeKind::VectorPart { content, .. } = &bake.kind else { panic!() };
        let drawn = content.records().find_map(|(_, record)| record.text()).unwrap();
        assert_eq!(drawn.steps.as_ref().unwrap().entries.to_vec(), [contents()]);
    }
}

#[test]
fn readings_record_psd_loss_and_keep_baked_appearance_plan() {
    use layer_core::authored::text::{ReadingLayout, ReadingPair, ReadingSpan, Span, SpanBody, TextRange};
    let mut story = plain_story("東京", sized(), ParagraphStyle::default(), WritingMode::HorizontalTb);
    story.spans = vec![Span {
        mark: 1,
        range: TextRange::new(0, 6),
        body: SpanBody::Reading(ReadingSpan {
            pairs: Box::from([
                ReadingPair { base_len: 3, text: Arc::from("とう") },
                ReadingPair { base_len: 3, text: Arc::from("きょう") },
            ]),
            layout: Some(ReadingLayout::Apart),
            style: None,
            side: None,
            overhang: None,
        }),
    }].into();
    story.next_mark = Some(2);
    let (file, analysis) = exported(&vector_layer(text_object(&story, &Frame::point())));
    assert_eq!(type_layers(&file).len(), 1, "PSD keeps live type layer");
    assert_eq!(losses(&analysis), [ExportTextLoss::Readings], "PSD report records reading loss on edit");
    assert!(!analysis.bakes.is_empty(), "PSD schedules baked appearance with readings");
    let PsdBakeKind::VectorPart { content, .. } = &analysis.bakes[0].kind else { panic!("expected baked vector part") };
    let drawn = content.records().find_map(|(_, record)| record.text()).unwrap();
    let layer_core::authored::text::TextState::Editable { story: baked_story, .. } = drawn.state() else { panic!("editable") };
    assert!(baked_story.spans.iter().any(|sp| matches!(sp.body, SpanBody::Reading(_))), "baked picture preserves readings");
}

#[test]
fn shapes_around_the_words_become_their_own_layers_in_order() {
    let object = shout();
    let mut records: Vec<Record> = object.records().map(|(_, record)| record.clone()).collect();
    records.insert(0, triangle(20));
    records.push(triangle(21));
    let (file, analysis) = exported(&vector_layer(rebuilt(&object, records)));
    assert_eq!(names(&file), ["</Layer group>", "Lettering", "POW", "Lettering", "Lettering"]);
    assert!(layers(&file)[2].block(b"TySh").is_some());
    let kinds: Vec<_> = analysis.report.items.iter().map(|item| &item.kind).collect();
    assert_eq!(kinds, [&ExportChangeKind::VectorAsPixels]);
    let shown = analysis.bakes.iter().map(|bake| match &bake.kind {
        PsdBakeKind::VectorPart { content, .. } => content.records().filter_map(|(_, record)| record.id()).collect(),
        kind => panic!("{kind:?}"),
    });
    let text = object.records().find_map(|(_, record)| record.id()).unwrap();
    assert_eq!(shown.collect::<Vec<Vec<_>>>(), [vec![ItemId(20)], vec![text], vec![ItemId(21)]]);
}

#[test]
fn one_bend_through_words_and_a_shape_is_saved_as_pixels() {
    let bend = StepOp::Bend { style: 1, vertical: false, bend: 0.5, hd: 0.0, vd: 0.0, rect: [0.0, 0.0, 50.0, 25.0] };
    let object = shout();
    let mut group = GroupItem::new(ItemId(30));
    group.steps = Some(Arc::new(StepList::new(vec![map(bend), contents()])));
    let mut records = vec![Record::Group(group), triangle(20)];
    records.extend(object.records().map(|(_, record)| record.clone()));
    records.push(Record::End);
    let (file, analysis) = exported(&vector_layer(rebuilt(&object, records)));
    assert_eq!(type_layers(&file), []);
    let kinds: Vec<_> = analysis.report.items.iter().map(|item| &item.kind).collect();
    assert_eq!(kinds, [&ExportChangeKind::VectorAsPixels, &ExportChangeKind::TextAsPixels]);
}

#[test]
fn words_under_an_attached_filter_stay_live() {
    let mut artwork = vector_layer(shout());
    let blur = EffectInstance::new(bundled_effect_catalog().get("gaussian_blur").unwrap().program());
    let blur = EffectApplication::new(blur.program, blur.values, SIZE);
    let blur = artwork.effects.insert(PortableId::random(), blur).unwrap();
    let mut layer = Occurrence::new(OccurrenceContent::Effect(blur), "Blur");
    layer.attachment = Attachment::Effect;
    let layer = artwork.occurrences.insert(PortableId::random(), layer).unwrap();
    let root = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(root).unwrap().entries.insert(0, layer);
    let (file, analysis) = exported(&artwork);
    assert_eq!(type_layers(&file).len(), 1);
    assert_eq!(losses(&analysis), [ExportTextLoss::Filters]);
}

#[test]
fn legacy_symbol_fonts_keep_raw_letters_font_name_and_kerning_through_psd_round_trip() {
    for (font, raw) in [
        ("Wingdings-Regular", "AQ\u{F041}\u{F020}C"),
        ("Wingdings2", "P\u{F052}"),
        ("Wingdings3", "D\u{F044}"),
        ("Webdings", "a\u{F061}"),
        ("SymbolMT", "ab\u{F061}\u{F0AE}"),
    ] {
        let mut text = words(raw);
        text.runs[0].1.font = font.into();
        text.end_style.font = font.into();
        text.kerns.push((1, -40));

        let artwork = opened(&text).document.artwork;
        let (story, ..) = editable(text_item(&artwork));
        assert_eq!(&*story.text, raw, "{font}");
        assert_eq!(story.fonts[0].postscript.as_deref(), Some(font));
        let pair = story.spans.iter().find_map(|s| match &s.body {
            SpanBody::Pair(pair) => Some((s.range, pair.seam, pair.kern)),
            _ => None,
        });
        assert_eq!(
            pair,
            Some((
                layer_core::authored::text::TextRange::new(0, raw.chars().take(2).map(char::len_utf8).sum::<usize>() as u64),
                1,
                Some(Length::em(-0.04)),
            )),
            "{font} kern seam"
        );

        let (file, _) = exported(&artwork);
        let [out_text] = &type_layers(&file)[..] else { panic!("one type layer") };
        assert_eq!(out_text.text, raw, "{font} round-trip text");
        assert_eq!(out_text.runs[0].1.font, font, "{font} round-trip font");
        assert_eq!(out_text.kerns, text.kerns, "{font} round-trip kerns");

        let reopened = default_import(&file.to_bytes().unwrap()).document.artwork;
        let (re_story, ..) = editable(text_item(&reopened));
        assert_eq!(story.canonical_encode().unwrap(), re_story.canonical_encode().unwrap(), "{font} story bytes");
    }
}
