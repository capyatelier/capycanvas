use layer_core::authored::{
    Affine64, PortableId, Resource,
    text::{
        BlockAlign, BoxSizing, CharStyle, Emphasis, EmphasisKind, EmphasisSide, FontDescriptor, Frame, GlyphOrientation, KoreanBreaks, Length,
        ParagraphStyle, Story, Tag4, TextAlign, TextDirection, TextItem, TextPosition, TextRange, TextResult,
        TextState, WritingMode,
    },
    vector::{ItemId, Record, Slot, VectorObject},
};
use layer_core::{Document, DocumentNames, Editor, package::codec};
use layer_text::{
    CaretPos, ComposeInput, Composer, EditMap, FontOrigin, MemoryFontSource, MoveDirection,
    MoveUnit, Outcome, Work, encode_text_result,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

fn kit_font_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../layer-ui-kit/fonts")
        .join(rel)
}

fn load_kit_bytes(rel: &str) -> Arc<[u8]> {
    Arc::from(std::fs::read(kit_font_path(rel)).expect("kit font readable"))
}

fn make_kit_source() -> MemoryFontSource {
    let mut src = MemoryFontSource::new();
    src.add_font_bytes(
        load_kit_bytes("adwaita-sans/AdwaitaSans-Regular.ttf"),
        0,
        Some("adwaita-sans"),
        FontOrigin::Library,
        false,
    );
    src.add_font_bytes(
        load_kit_bytes("adwaita-sans/AdwaitaSans-Italic.ttf"),
        0,
        Some("adwaita-sans"),
        FontOrigin::Library,
        false,
    );
    src.add_font_bytes(
        load_kit_bytes("noto-sans-cjk/NotoSansCJK-VF-Subset.otf"),
        0,
        Some("noto-sans-cjk"),
        FontOrigin::Library,
        true,
    );
    src.add_font_bytes(
        load_kit_bytes("noto-sans-thai/NotoSansThai-VF.ttf"),
        0,
        Some("noto-sans-thai"),
        FontOrigin::Library,
        false,
    );
    src
}

fn sfnt_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    for chunk in data.chunks(4) {
        let mut b = [0u8; 4];
        b[..chunk.len()].copy_from_slice(chunk);
        sum = sum.wrapping_add(u32::from_be_bytes(b));
    }
    sum
}

fn build_simple_glyph(x_min: i16, y_min: i16, x_max: i16, y_max: i16) -> Vec<u8> {
    let mut g = Vec::new();
    g.extend_from_slice(&1i16.to_be_bytes());
    g.extend_from_slice(&x_min.to_be_bytes());
    g.extend_from_slice(&y_min.to_be_bytes());
    g.extend_from_slice(&x_max.to_be_bytes());
    g.extend_from_slice(&y_max.to_be_bytes());
    g.extend_from_slice(&3u16.to_be_bytes());
    g.extend_from_slice(&0u16.to_be_bytes());
    g.extend_from_slice(&[1u8, 1, 1, 1]);
    let dx = [x_min, x_max - x_min, 0, -(x_max - x_min)];
    let dy = [y_min, 0, y_max - y_min, 0];
    for v in dx {
        g.extend_from_slice(&v.to_be_bytes());
    }
    for v in dy {
        g.extend_from_slice(&v.to_be_bytes());
    }
    while g.len() % 4 != 0 {
        g.push(0);
    }
    g
}

fn build_test_ttf(
    family: &str,
    upem: u16,
    ascent: i16,
    descent: i16,
    glyphs: &[(char, u16, u16, bool)],
) -> Arc<[u8]> {
    let mut sorted: Vec<(char, u16, u16, bool)> = glyphs.to_vec();
    sorted.sort_by_key(|&(c, _, _, _)| c);
    sorted.dedup_by_key(|g| g.0);
    let num_glyphs = (sorted.len() + 1) as u16;

    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    let mut hmtx = Vec::new();
    let mut vmtx = Vec::new();

    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
    let notdef = build_simple_glyph(50, 0, 450, 700);
    glyf.extend_from_slice(&notdef);
    hmtx.extend_from_slice(&500u16.to_be_bytes());
    hmtx.extend_from_slice(&50i16.to_be_bytes());
    vmtx.extend_from_slice(&upem.to_be_bytes());
    vmtx.extend_from_slice(&100i16.to_be_bytes());

    for &(_, h_adv, v_adv, visible) in &sorted {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        if visible {
            let w = (h_adv as i16).saturating_sub(100).max(100);
            let box_g = build_simple_glyph(50, 0, 50 + w, (ascent - 100).max(100));
            glyf.extend_from_slice(&box_g);
        }
        hmtx.extend_from_slice(&h_adv.to_be_bytes());
        hmtx.extend_from_slice(&50i16.to_be_bytes());
        vmtx.extend_from_slice(&v_adv.to_be_bytes());
        vmtx.extend_from_slice(&100i16.to_be_bytes());
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());

    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[18..20].copy_from_slice(&upem.to_be_bytes());
    head[36..38].copy_from_slice(&0i16.to_be_bytes());
    head[38..40].copy_from_slice(&descent.to_be_bytes());
    head[40..42].copy_from_slice(&(upem as i16).to_be_bytes());
    head[42..44].copy_from_slice(&ascent.to_be_bytes());
    head[50..52].copy_from_slice(&1i16.to_be_bytes());

    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&ascent.to_be_bytes());
    hhea[6..8].copy_from_slice(&descent.to_be_bytes());
    hhea[10..12].copy_from_slice(&upem.to_be_bytes());
    hhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes());

    let mut vhea = vec![0u8; 36];
    vhea[0..4].copy_from_slice(&0x0001_1000u32.to_be_bytes());
    let half = (upem / 2) as i16;
    vhea[4..6].copy_from_slice(&half.to_be_bytes());
    vhea[6..8].copy_from_slice(&(-half).to_be_bytes());
    vhea[10..12].copy_from_slice(&upem.to_be_bytes());
    vhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes());

    let mut maxp = vec![0u8; 32];
    maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&num_glyphs.to_be_bytes());
    maxp[6..8].copy_from_slice(&8u16.to_be_bytes());
    maxp[8..10].copy_from_slice(&2u16.to_be_bytes());

    let mut os2 = vec![0u8; 96];
    os2[0..2].copy_from_slice(&4u16.to_be_bytes());
    os2[4..6].copy_from_slice(&400u16.to_be_bytes());
    os2[6..8].copy_from_slice(&5u16.to_be_bytes());
    os2[62..64].copy_from_slice(&0x00C0u16.to_be_bytes());
    os2[68..70].copy_from_slice(&ascent.to_be_bytes());
    os2[70..72].copy_from_slice(&descent.to_be_bytes());
    os2[74..76].copy_from_slice(&(ascent as u16).to_be_bytes());
    os2[76..78].copy_from_slice(&((-descent) as u16).to_be_bytes());
    os2[86..88].copy_from_slice(&((upem / 2) as i16).to_be_bytes());
    os2[88..90].copy_from_slice(&(ascent - 100).to_be_bytes());

    let mut post = vec![0u8; 32];
    post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());

    let utf16: Vec<u8> = family
        .encode_utf16()
        .flat_map(|u| u.to_be_bytes())
        .collect();
    let sub_utf16: Vec<u8> = "Regular"
        .encode_utf16()
        .flat_map(|u| u.to_be_bytes())
        .collect();
    let mut name = Vec::new();
    let count = 2u16;
    let str_off = 6u16 + count * 12;
    name.extend_from_slice(&0u16.to_be_bytes());
    name.extend_from_slice(&count.to_be_bytes());
    name.extend_from_slice(&str_off.to_be_bytes());
    for (name_id, off, len) in [
        (1u16, 0u16, utf16.len() as u16),
        (2u16, utf16.len() as u16, sub_utf16.len() as u16),
    ] {
        name.extend_from_slice(&3u16.to_be_bytes());
        name.extend_from_slice(&1u16.to_be_bytes());
        name.extend_from_slice(&0x0409u16.to_be_bytes());
        name.extend_from_slice(&name_id.to_be_bytes());
        name.extend_from_slice(&len.to_be_bytes());
        name.extend_from_slice(&off.to_be_bytes());
    }
    name.extend_from_slice(&utf16);
    name.extend_from_slice(&sub_utf16);

    let mut cmap12 = Vec::new();
    cmap12.extend_from_slice(&12u16.to_be_bytes());
    cmap12.extend_from_slice(&0u16.to_be_bytes());
    let groups_len = (sorted.len() * 12) as u32;
    cmap12.extend_from_slice(&(16u32 + groups_len).to_be_bytes());
    cmap12.extend_from_slice(&0u32.to_be_bytes());
    cmap12.extend_from_slice(&(sorted.len() as u32).to_be_bytes());
    for (idx, &(ch, _, _, _)) in sorted.iter().enumerate() {
        let cp = ch as u32;
        let gid = (idx + 1) as u32;
        cmap12.extend_from_slice(&cp.to_be_bytes());
        cmap12.extend_from_slice(&cp.to_be_bytes());
        cmap12.extend_from_slice(&gid.to_be_bytes());
    }
    let mut cmap = Vec::new();
    cmap.extend_from_slice(&0u16.to_be_bytes());
    cmap.extend_from_slice(&1u16.to_be_bytes());
    cmap.extend_from_slice(&3u16.to_be_bytes());
    cmap.extend_from_slice(&10u16.to_be_bytes());
    cmap.extend_from_slice(&12u32.to_be_bytes());
    cmap.extend_from_slice(&cmap12);

    let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"OS/2", os2),
        (*b"cmap", cmap),
        (*b"glyf", glyf),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
        (*b"name", name),
        (*b"post", post),
        (*b"vhea", vhea),
        (*b"vmtx", vmtx),
    ];
    tables.sort_by_key(|(t, _)| *t);

    let num_tables = tables.len() as u16;
    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    out.extend_from_slice(&num_tables.to_be_bytes());
    let entry_sel = (num_tables as u32).ilog2() as u16;
    let search_range = (1u16 << entry_sel) * 16;
    let range_shift = num_tables * 16 - search_range;
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_sel.to_be_bytes());
    out.extend_from_slice(&range_shift.to_be_bytes());

    let mut offset = 12u32 + u32::from(num_tables) * 16;
    for (tag, data) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&sfnt_checksum(data).to_be_bytes());
        out.extend_from_slice(&offset.to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        offset += ((data.len() + 3) & !3) as u32;
    }
    for (_, data) in &tables {
        out.extend_from_slice(data);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    Arc::from(out)
}

fn plain_story(text: &str, family: &str, size: f64, lang: &str) -> Story {
    let para_count = text.bytes().filter(|&b| b == b'\n').count() + 1;
    let runs = if text.is_empty() {
        Vec::new()
    } else {
        vec![(text.len() as u64, 0)]
    };
    Story {
        text: Arc::from(text),
        fonts: vec![FontDescriptor::new(vec![Arc::from(family)])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(size),
            language: Some(Arc::from(lang)),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: runs.into(),
        para_rows: vec![(0, 0); para_count].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    }
}

fn roundtrip_through_layer_core(story: &Story, frame: &Frame, result: &TextResult) -> TextResult {
    let sb = story.canonical_encode().expect("story encodes");
    let fb = frame.canonical_encode().expect("frame encodes");
    let rb = encode_text_result(result);

    let item = TextItem::new(ItemId(1), 0, 1, fb.into());
    let vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(item))])
            .chunks()
            .to_vec(),
        Arc::from([
            Slot::TextStory(Resource::from(sb)),
            Slot::TextResult(Resource::from(rb)),
        ]),
    );
    let doc = Document::new(
        PortableId::random(),
        256,
        256,
        DocumentNames {
            paint: "p".into(),
            paper: "bg".into(),
        },
    );
    let mut editor = Editor::new(doc);
    let (_, edit) = editor
        .document()
        .create_vector_layer_edit("Text", vo, None, 0)
        .expect("create vector layer edit");
    editor.perform(edit).expect("perform vector layer edit");

    let cancel = AtomicBool::new(false);
    let capture = editor.capture(1, Default::default()).expect("capture");
    let mut pkg_bytes = Vec::new();
    codec::PreparedPackage::prepare(&capture, None, &cancel)
        .expect("prepare package")
        .write(&mut pkg_bytes, &cancel)
        .expect("write package");

    let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(pkg_bytes)))
        .expect("backing");
    let outcome = codec::open(backing, Default::default(), &cancel).expect("open package");
    let codec::OpenOutcome::Candidate { artwork, .. } = outcome else {
        panic!("expected editable candidate outcome");
    };
    let (_, _, vec_obj) = artwork.vectors.iter().next().expect("one vector object");
    let (_, rec) = vec_obj.records().next().expect("one record");
    let text_item = rec.text().expect("text record");
    match text_item.state() {
        TextState::Editable {
            result: Some(decoded),
            ..
        } => (**decoded).clone(),
        other => panic!("expected editable result from layer-core, got {other:?}"),
    }
}

#[test]
fn plain_latin_point_box_wrap_align_empty_and_core_roundtrip() {
    let fonts = make_kit_source();
    let mut composer = Composer::new();
    let mut work = Work::default();

    let empty = plain_story("", "Adwaita Sans", 24.0, "en");
    let box_frame = Frame::box_frame(200.0, 100.0);
    let Outcome::Ready(empty_prop) =
        composer.compose(&ComposeInput::new(Arc::new(empty.clone()), Arc::new(box_frame.clone())), &fonts, &mut work)
    else {
        panic!("expected empty story Ready");
    };
    assert_eq!(empty_prop.result.consumed, TextRange::new(0, 0));
    assert_eq!(empty_prop.edit_map.row_count(), 1);
    let empty_caret = empty_prop.edit_map.caret_at(CaretPos::downstream(0));
    assert!(empty_caret.origin[1] > 10.0);
    assert!(empty_caret.ascent_vec[1] < -10.0);
    let reopened_empty = roundtrip_through_layer_core(&empty, &box_frame, &empty_prop.result);
    let fontless_empty = EditMap::from_result_for_frame(&empty, &box_frame, &reopened_empty);
    assert_eq!(fontless_empty.row_count(), 1);

    let mut wrapped = plain_story("The quick brown fox jumps over the lazy dog.\nSecond line\u{2028}third", "Adwaita Sans", 20.0, "en");
    wrapped.paragraphs[0].alignment = Some(TextAlign::Center);
    wrapped.paragraphs[0].first_indent = Some(Length::px(10.0));
    let mut wrap_frame = Frame::box_frame(160.0, 400.0);
    wrap_frame.block_align = Some(BlockAlign::Center);
    let Outcome::Ready(prop) =
        composer.compose(&ComposeInput::new(Arc::new(wrapped.clone()), Arc::new(wrap_frame.clone())), &fonts, &mut work)
    else {
        panic!("expected wrapped Ready");
    };
    assert_eq!(prop.result.consumed, TextRange::new(0, wrapped.text.len() as u64));
    assert!(prop.edit_map.row_count() >= 5);
    assert!(prop.edit_map.rows()[0].baseline_origin[1] > 20.0);
    let decoded = roundtrip_through_layer_core(&wrapped, &wrap_frame, &prop.result);
    assert_eq!(decoded.fragments.len(), prop.result.fragments.len());
    assert_eq!(decoded.clusters.len(), prop.result.clusters.len());
    assert!(!decoded.playback.outlines.is_empty());
    assert!(!decoded.playback.ink.is_empty());
    assert!(!decoded.playback.silhouette.is_empty());

    let fontless = EditMap::from_result_for_frame(&wrapped, &wrap_frame, &decoded);
    let mid_caret = fontless.caret_at(CaretPos::downstream(10));
    let hit = fontless.hit_test(Some(&decoded), mid_caret.origin);
    assert_eq!(hit.pos.offset, 10);
    let quads = prop.edit_map.selection_shapes(4, 25);
    assert!(!quads.is_empty());
    let next = prop
        .edit_map
        .move_caret(CaretPos::downstream(0), MoveDirection::Right, MoveUnit::Letter, None);
    assert_eq!(next.pos.offset, 1);
    let down = prop
        .edit_map
        .move_caret(CaretPos::downstream(4), MoveDirection::Down, MoveUnit::Row, None);
    assert!(down.pos.offset > 4);
    assert_eq!(prop.edit_map.erase_range(4, true, false), TextRange::new(3, 1));
    assert_eq!(prop.edit_map.erase_range(0, false, true).len, 3);

    let scream = plain_story("AAAAAAAAAAAAAAAAAAAAAAAAAAAA", "Adwaita Sans", 20.0, "en");
    let narrow = Frame::box_frame(70.0, 200.0);
    let Outcome::Ready(scream_prop) =
        composer.compose(&ComposeInput::new(Arc::new(scream.clone()), Arc::new(narrow.clone())), &fonts, &mut work)
    else {
        panic!("expected scream Ready");
    };
    assert!(scream_prop.edit_map.row_count() >= 3);
    assert_eq!(scream_prop.result.consumed.len, scream.text.len() as u64);
    roundtrip_through_layer_core(&scream, &narrow, &scream_prop.result);

    let tiny = Frame::box_frame(8.0, 8.0);
    let Outcome::Ready(overset_prop) =
        composer.compose(&ComposeInput::new(Arc::new(scream.clone()), Arc::new(tiny.clone())), &fonts, &mut work)
    else {
        panic!("expected overset Ready");
    };
    assert_eq!(overset_prop.result.consumed, TextRange::new(0, 0));
    assert_eq!(overset_prop.edit_map.overset.len, scream.text.len() as u64);
    roundtrip_through_layer_core(&scream, &tiny, &overset_prop.result);

    let fallback_story = plain_story("Hello สวัสดี 世界", "Adwaita Sans", 20.0, "en");
    let pt = Frame::point();
    let Outcome::Ready(fb_prop) =
        composer.compose(&ComposeInput::new(Arc::new(fallback_story.clone()), Arc::new(pt.clone())), &fonts, &mut work)
    else {
        panic!("expected fallback Ready");
    };
    assert!(fb_prop.result.faces.len() >= 2);
    roundtrip_through_layer_core(&fallback_story, &pt, &fb_prop.result);
}

fn line_story(second: impl FnOnce(&mut CharStyle)) -> Story {
    let mut story = plain_story("one\u{2028}two\u{2028}one", "LineTest", 20.0, "en");
    (story.chars[0].leading, story.chars[0].orientation) = (Some(Length::px(12.0)), Some(GlyphOrientation::Upright));
    let mut style = story.chars[0].clone();
    second(&mut style);
    story.chars = vec![story.chars[0].clone(), style].into();
    story.runs = vec![(6, 0), (6, 1), (3, 0)].into();
    story
}

fn line_font(letters: &str, typographic_ascender: i16) -> Arc<[u8]> {
    let glyphs: Vec<(char, u16, u16, bool)> = letters.chars().map(|ch| (ch, 500, 1000, ch != ' ')).collect();
    let mut bytes = build_test_ttf("LineTest", 1000, 800, -200, &glyphs).to_vec();
    let entry = (12..).step_by(16).find(|&at| bytes[at..at + 4] == *b"OS/2").unwrap();
    let table = u32::from_be_bytes(bytes[entry + 8..entry + 12].try_into().unwrap()) as usize;
    bytes[table + 68..table + 70].copy_from_slice(&typographic_ascender.to_be_bytes());
    bytes.into()
}

fn baselines(story: &Story, frame: Frame) -> Vec<f64> { baselines_in(line_font("one two•", 800), story, frame) }

fn baselines_in(font: Arc<[u8]>, story: &Story, frame: Frame) -> Vec<f64> {
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(font, 0, Some("line-test"), FontOrigin::Library, false);
    let axis = usize::from(story.writing.unwrap_or(WritingMode::HorizontalTb) == WritingMode::HorizontalTb);
    let input = ComposeInput::new(Arc::new(story.clone()), Arc::new(frame));
    let Outcome::Ready(set) = Composer::new().compose(&input, &fonts, &mut Work::default()) else { panic!("expected Ready") };
    set.edit_map.lines.iter().map(|line| line.baseline_origin[axis]).collect()
}

fn line_steps(story: &Story, frame: Frame) -> Vec<f64> {
    baselines(story, frame).windows(2).map(|pair| (pair[1] - pair[0]).abs()).collect()
}

#[test]
fn lines_stand_their_leading_apart_also_closer_than_the_font() {
    let mut story = line_story(|wide| wide.leading = Some(Length::px(60.0)));
    for writing in [WritingMode::HorizontalTb, WritingMode::VerticalRl, WritingMode::VerticalLr] {
        story.writing = Some(writing);
        for frame in [Frame::point(), Frame::box_frame(400.0, 400.0)] {
            assert_eq!(line_steps(&story, frame), [60.0, 12.0], "{writing:?}");
        }
    }
}

#[test]
fn the_first_line_of_a_box_stands_at_the_height_of_its_tallest_d() {
    let first = |font: &Arc<[u8]>, writing: WritingMode, change: &dyn Fn(&mut CharStyle)| {
        let mut story = plain_story("one two", "LineTest", 20.0, "en");
        (story.writing, story.chars[0].orientation) = (Some(writing), Some(GlyphOrientation::Upright));
        let mut style = story.chars[0].clone();
        change(&mut style);
        (story.chars, story.runs) = (vec![story.chars[0].clone(), style].into(), vec![(3, 0), (4, 1)].into());
        assert_eq!(baselines_in(font.clone(), &story, Frame::point()), [0.0]);
        (baselines_in(font.clone(), &story, Frame::box_frame(400.0, 400.0))[0] * 1e4).round() / 1e4
    };
    let marks = |side| move |style: &mut CharStyle| style.emphasis = Some(Emphasis { kind: EmphasisKind::Dot, side });
    let [with_d, without_d] = ["one two•d", "one two•"].map(|letters| line_font(letters, 880));
    let same: [&dyn Fn(&mut CharStyle); 4] = [
        &|style| style.leading = Some(Length::px(90.0)),
        &|style| style.baseline_shift = Some(Length::px(9.0)),
        &|style| style.position = Some(TextPosition::Superscript),
        &marks(EmphasisSide::Under),
    ];
    for change in same {
        assert_eq!(first(&with_d, WritingMode::HorizontalTb, change), 14.0);
        assert_eq!(first(&without_d, WritingMode::HorizontalTb, change), 17.6);
        assert_eq!(first(&with_d, WritingMode::VerticalRl, change), 390.0);
    }
    assert_eq!(first(&with_d, WritingMode::HorizontalTb, &|style| style.size = Some(40.0)), 28.0);
    assert_eq!(first(&with_d, WritingMode::HorizontalTb, &|style| style.scale_y = Some(1.5)), 21.0);
    assert_eq!(first(&with_d, WritingMode::HorizontalTb, &marks(EmphasisSide::Over)), 20.0);
    assert_eq!(first(&with_d, WritingMode::VerticalRl, &marks(EmphasisSide::Over)), 384.0);
    let empty = plain_story("", "LineTest", 20.0, "en");
    assert!((baselines_in(with_d, &empty, Frame::box_frame(400.0, 400.0))[0] - 14.0).abs() < 1e-4);
}

#[test]
fn a_reopened_text_keeps_the_words_and_letters_of_a_fresh_one() {
    let (fonts, frame) = (make_kit_source(), Arc::new(Frame::point()));
    for words in ["Hello Capy, cafe\u{301} bar.\nSecond line\u{2028}third", "e\u{301}", ""] {
        let story = Arc::new(plain_story(words, "Adwaita Sans", 24.0, "en"));
        let Outcome::Ready(fresh) = Composer::new().compose(&ComposeInput::new(story.clone(), frame.clone()), &fonts, &mut Work::default()) else { panic!("laid out") };
        let reopened = EditMap::from_result_for_frame(&story, &frame, &fresh.result);
        assert_eq!(reopened.word_boundaries, fresh.edit_map.word_boundaries);
        assert_eq!(reopened.grapheme_boundaries, fresh.edit_map.grapheme_boundaries);
        assert_eq!(reopened.paragraph_ranges, fresh.edit_map.paragraph_ranges);
        if words.len() > 10 { assert_eq!([0, 1, 14].map(|at| reopened.word_range_at(at)), [TextRange::new(0, 5), TextRange::new(0, 5), TextRange::new(12, 6)]); }
    }
}

#[test]
fn raised_and_shifted_letters_stay_on_their_straight_line() {
    let changes: [&dyn Fn(&mut CharStyle); 4] = [
        &|_| {},
        &|style| style.position = Some(TextPosition::Superscript),
        &|style| style.baseline_shift = Some(Length::px(9.0)),
        &|style| (style.baseline_shift, style.size) = (Some(Length::px(-7.0)), Some(11.0)),
    ];
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(line_font("one two•", 800), 0, Some("line-test"), FontOrigin::Library, false);
    for writing in [WritingMode::HorizontalTb, WritingMode::VerticalRl] {
        for change in changes {
            let mut story = plain_story("one two", "LineTest", 20.0, "en");
            let mut style = story.chars[0].clone();
            change(&mut style);
            (story.chars, story.runs) = (vec![story.chars[0].clone(), style].into(), vec![(2, 0), (3, 1), (2, 0)].into());
            story.writing = Some(writing);
            let (story, frame) = (Arc::new(story), Arc::new(Frame::point()));
            let Outcome::Ready(set) = Composer::new().compose(&ComposeInput::new(story.clone(), frame.clone()), &fonts, &mut Work::default()) else { panic!("laid out") };
            for map in [&set.edit_map, &EditMap::from_result_for_frame(&story, &frame, &set.result)] {
                let across = usize::from(writing == WritingMode::HorizontalTb);
                assert!(map.lines[0].clusters.iter().all(|letter| letter.origin[across] == 0.0 && letter.advance[across] == 0.0));
                assert_eq!(map.selection_shapes(0, 7).len(), 1);
            }
        }
    }
}

#[test]
fn marks_above_letters_get_their_room_and_an_underline_gets_none() {
    let dot = |leading: f64| line_story(|style| {
        (style.leading, style.emphasis) = (Some(Length::px(leading)), Some(Emphasis { kind: EmphasisKind::Dot, side: EmphasisSide::Over }));
    });
    for writing in [WritingMode::HorizontalTb, WritingMode::VerticalRl] {
        for (story, steps) in [(line_story(|style| style.decoration = Some(1)), [12.0, 12.0]), (dot(12.0), [26.0, 12.0]), (dot(30.0), [30.0, 12.0])] {
            assert_eq!(line_steps(&Story { writing: Some(writing), ..story }, Frame::box_frame(400.0, 400.0)), steps, "{writing:?}");
        }
    }
}

#[test]
fn a_row_of_kana_in_the_plain_east_asian_font_closes_up() {
    let fonts = make_kit_source();
    let words = "ちょっと、トリ。";
    for (writing, closing) in [(WritingMode::HorizontalTb, *b"palt"), (WritingMode::VerticalRl, *b"vpal")] {
        let [open, closed] = [0, 1].map(|on| {
            let mut story = plain_story(words, "Capy Sans CJK", 100.0, "ja");
            (story.writing, story.chars[0].features) = (Some(writing), Some([(Tag4(closing), on)].into()));
            let input = ComposeInput::new(Arc::new(story), Arc::new(Frame::point()));
            let Outcome::Ready(set) = Composer::new().compose(&input, &fonts, &mut Work::default()) else { panic!("expected Ready") };
            let [x, y] = set.edit_map.caret_at(CaretPos::downstream(words.len() as u64)).origin;
            x.hypot(y)
        });
        assert!(open > 780.0 && closed < 650.0, "{writing:?} {open} {closed}");
    }
}

#[test]
fn made_up_bold_widens_a_letter_only_where_nothing_joins_on() {
    let glyphs: Vec<(char, u16, u16, bool)> = "ab سلام川".chars().map(|ch| (ch, 500, 1000, ch != ' ')).collect();
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(build_test_ttf("BoldTest", 1000, 800, -200, &glyphs), 0, Some("bold-test"), FontOrigin::Library, false);
    let extra = |words: &str, lang: &str, writing: WritingMode| -> Vec<f64> {
        let widths = [None, Some(1)].map(|synthesis| {
            let mut story = plain_story(words, "BoldTest", 100.0, lang);
            story.chars[0].synthesis = synthesis;
            story.writing = Some(writing);
            let input = ComposeInput::new(Arc::new(story), Arc::new(Frame::point()));
            let Outcome::Ready(set) = Composer::new().compose(&input, &fonts, &mut Work::default()) else { panic!("expected Ready") };
            let ends = words.char_indices().map(|(at, _)| at as u64).chain([words.len() as u64]);
            let places: Vec<[f64; 2]> = ends.map(|at| set.edit_map.caret_at(CaretPos::downstream(at)).origin).collect();
            places.windows(2).map(|pair| (pair[0][0] - pair[1][0]).hypot(pair[0][1] - pair[1][1])).collect::<Vec<_>>()
        });
        widths[0].iter().zip(&widths[1]).map(|(plain, bold)| ((bold - plain) * 100.0).round() / 100.0).collect()
    };
    assert_eq!(extra("ab a", "en", WritingMode::HorizontalTb), [2.75, 2.75, 0.0, 2.75]);
    assert_eq!(extra("سلام", "ar", WritingMode::HorizontalTb), [0.0, 0.0, 2.75, 2.75]);
    assert_eq!(extra("川川", "ja", WritingMode::VerticalRl), [2.75, 2.75]);
}

#[test]
fn korean_words_vs_syllables_and_arabic_mixed_bidi_split_carets() {
    let mut glyph_specs: Vec<(char, u16, u16, bool)> = Vec::new();
    for ch in "hello ()123".chars() {
        glyph_specs.push((ch, 500, 1000, ch != ' '));
    }
    for ch in "سلام".chars() {
        glyph_specs.push((ch, 1000, 1000, true));
    }
    for ch in "오늘만나자".chars() {
        glyph_specs.push((ch, 1000, 1000, true));
    }
    for ch in "۱۲۳".chars() {
        glyph_specs.push((ch, 500, 1000, true));
    }
    let test_ttf = build_test_ttf("MetricTest", 1000, 800, -200, &glyph_specs);
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(test_ttf, 0, Some("metric-test"), FontOrigin::Library, false);

    let mut composer = Composer::new();
    let mut work = Work::default();

    let mut ko_w = plain_story("오늘 만나자", "MetricTest", 20.0, "ko");
    ko_w.chars[0].leading = Some(Length::px(20.0));
    ko_w.paragraphs[0].korean_breaks = Some(KoreanBreaks::Words);
    let ko_box = Frame::box_frame(70.0, 40.0);
    let Outcome::Ready(prop_w) =
        composer.compose(&ComposeInput::new(Arc::new(ko_w.clone()), Arc::new(ko_box.clone())), &fonts, &mut work)
    else {
        panic!("expected korean words Ready");
    };
    assert_eq!(prop_w.result.fragments.len(), 2);
    assert_eq!(prop_w.result.fragments[0].source.base, TextRange::new(0, 7));
    assert_eq!(prop_w.result.fragments[1].source.base, TextRange::new(7, 9));
    roundtrip_through_layer_core(&ko_w, &ko_box, &prop_w.result);

    let mut ko_s = ko_w.clone();
    ko_s.paragraphs[0].korean_breaks = Some(KoreanBreaks::Syllables);
    let Outcome::Ready(prop_s) =
        composer.compose(&ComposeInput::new(Arc::new(ko_s.clone()), Arc::new(ko_box.clone())), &fonts, &mut work)
    else {
        panic!("expected korean syllables Ready");
    };
    assert_eq!(prop_s.result.fragments.len(), 2);
    assert_eq!(prop_s.result.fragments[0].source.base, TextRange::new(0, 10));
    assert_eq!(prop_s.result.fragments[1].source.base, TextRange::new(10, 6));
    roundtrip_through_layer_core(&ko_s, &ko_box, &prop_s.result);

    let mut bidi = plain_story("سلام (123) hello", "MetricTest", 20.0, "ar");
    bidi.chars[0].leading = Some(Length::px(20.0));
    bidi.paragraphs[0].direction = Some(TextDirection::Rtl);
    bidi.paragraphs[0].alignment = Some(TextAlign::Justify);
    bidi.paragraphs[0].last_line = Some(TextAlign::Justify);
    let bidi_box = Frame::box_frame(200.0, 20.0);
    let Outcome::Ready(prop_bidi) =
        composer.compose(&ComposeInput::new(Arc::new(bidi.clone()), Arc::new(bidi_box.clone())), &fonts, &mut work)
    else {
        panic!("expected bidi Ready");
    };
    assert_eq!(prop_bidi.result.fragments.len(), 1);
    let clusters = &prop_bidi.result.clusters;
    let first_cluster = &clusters[0];
    let last_cluster = clusters.last().unwrap();
    assert_eq!(first_cluster.source.base.start, 15);
    assert_eq!(last_cluster.source.base.start, 0);

    let pair_10 = prop_bidi.edit_map.carets_for_offset(10);
    assert!(pair_10.secondary.is_some());
    let c_down = prop_bidi.edit_map.caret_at(CaretPos::downstream(10));
    let c_up = prop_bidi.edit_map.caret_at(CaretPos::upstream(10));
    assert!(c_up.origin[0] > c_down.origin[0] + 10.0);

    let sel_mixed = prop_bidi.edit_map.selection_shapes(6, 17);
    assert!(sel_mixed.len() >= 2);
    roundtrip_through_layer_core(&bidi, &bidi_box, &prop_bidi.result);
}

#[test]
fn vertical_rl_lr_columns_auto_block_and_arrow_navigation() {
    let mut glyph_specs: Vec<(char, u16, u16, bool)> = Vec::new();
    for ch in "山川東京日本、。".chars() {
        glyph_specs.push((ch, 1000, 1000, true));
    }
    for ch in "AB12 ".chars() {
        glyph_specs.push((ch, 500, 1000, ch != ' '));
    }
    let vert_ttf = build_test_ttf("VertTest", 1000, 800, -200, &glyph_specs);
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(vert_ttf, 0, Some("vert-test"), FontOrigin::Library, false);

    let mut composer = Composer::new();
    let mut work = Work::default();

    let mut v_rl = plain_story("山川東京\n日本", "VertTest", 20.0, "ja");
    v_rl.writing = Some(WritingMode::VerticalRl);
    v_rl.chars[0].leading = Some(Length::px(32.0));
    let mut v_box = Frame::box_frame(40.0, 100.0);
    v_box.sizing = Some(BoxSizing::AutoBlock);
    let mut input = ComposeInput::new(Arc::new(v_rl.clone()), Arc::new(v_box.clone()));
    input.placement = Affine64([1.0, 0.0, 0.0, 1.0, 100.0, 0.0]);

    let Outcome::Ready(prop_rl) = composer.compose(&input, &fonts, &mut work) else {
        panic!("expected vertical-rl Ready");
    };
    assert_eq!(prop_rl.result.fragments.len(), 2);
    assert_eq!(prop_rl.result.fragments[0].tangent, [0.0, 1.0]);
    assert!(prop_rl.result.fragments[0].origin[0] > prop_rl.result.fragments[1].origin[0]);

    let adj = prop_rl.auto_block.expect("auto-block adjustment");
    assert!((adj.new_size[0] - 52.0).abs() < 1e-6);
    assert!((adj.new_placement.0[4] - 88.0).abs() < 1e-6);
    roundtrip_through_layer_core(&v_rl, &v_box, &prop_rl.result);

    let down = prop_rl
        .edit_map
        .move_caret(CaretPos::downstream(0), MoveDirection::Down, MoveUnit::Letter, None);
    assert_eq!(down.pos.offset, 3);
    let next_col = prop_rl
        .edit_map
        .move_caret(CaretPos::downstream(0), MoveDirection::Left, MoveUnit::Row, None);
    assert_eq!(next_col.pos.offset, 13);
    let prev_col = prop_rl
        .edit_map
        .move_caret(next_col.pos, MoveDirection::Right, MoveUnit::Row, next_col.preferred_cross);
    assert_eq!(prev_col.pos.offset, 0);

    let mut v_lr = v_rl.clone();
    v_lr.writing = Some(WritingMode::VerticalLr);
    let v_lr_box = Frame::box_frame(100.0, 100.0);
    let Outcome::Ready(prop_lr) =
        composer.compose(&ComposeInput::new(Arc::new(v_lr.clone()), Arc::new(v_lr_box.clone())), &fonts, &mut work)
    else {
        panic!("expected vertical-lr Ready");
    };
    assert!(prop_lr.result.fragments[0].origin[0] < prop_lr.result.fragments[1].origin[0]);
    let lr_next = prop_lr
        .edit_map
        .move_caret(CaretPos::downstream(0), MoveDirection::Right, MoveUnit::Row, None);
    assert_eq!(lr_next.pos.offset, 13);
    roundtrip_through_layer_core(&v_lr, &v_lr_box, &prop_lr.result);

    let mut v_mixed = plain_story("山A川", "VertTest", 20.0, "ja");
    v_mixed.writing = Some(WritingMode::VerticalRl);
    let Outcome::Ready(prop_vm) = composer.compose(
        &ComposeInput::new(Arc::new(v_mixed.clone()), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected vertical mixed Ready");
    };
    assert_eq!(prop_vm.result.playback.instances.len(), 3);
    let a_inst = &prop_vm.result.playback.instances[1];
    assert_eq!(a_inst.transform.0[0], 0.0);
    assert!(a_inst.transform.0[1] > 0.0);
    roundtrip_through_layer_core(&v_mixed, &Frame::point(), &prop_vm.result);
}

#[test]
fn speed_warm_keypress_on_balloon_page() {
    let fonts = make_kit_source();
    let mut composer = Composer::new();
    let text_60_words = "We took the blue train over the hill before dawn. ".repeat(6);
    let story = Arc::new(plain_story(text_60_words.trim_end(), "Adwaita Sans", 20.0, "en"));
    let frame = Arc::new(Frame::box_frame(440.0, 400.0));
    let input = ComposeInput::new(Arc::clone(&story), Arc::clone(&frame));

    for _ in 0..5 {
        let mut work = Work::default();
        let Outcome::Ready(_) = composer.compose(&input, &fonts, &mut work) else {
            panic!("warmup failed");
        };
    }

    let mut times_us = Vec::with_capacity(40);
    for _ in 0..40 {
        let t0 = std::time::Instant::now();
        let mut work = Work::default();
        let Outcome::Ready(_) = composer.compose(&input, &fonts, &mut work) else {
            panic!("bench failed");
        };
        times_us.push(t0.elapsed().as_micros() as u64);
    }
    times_us.sort_unstable();
    let median = times_us[times_us.len() / 2];
    let p95 = times_us[(times_us.len() * 95) / 100];
    eprintln!("Milestone A warm 60-word balloon compose: median={median}us p95={p95}us");
}

#[test]
fn never_crashes_or_hangs_on_arbitrary_pasted_text() {
    let fonts = make_kit_source();
    let mut composer = Composer::new();
    let samples = [
        "",
        "   ",
        "\n\n\n",
        "\u{2028}\u{2028}",
        "\t\t\t",
        "e\u{0301}\u{0302}\u{0303}\u{0304}\u{0308}",
        "\u{2067}\u{2066}\u{2068}abc\u{2069}\u{2069}\u{2069}",
        "a\u{200D}b\u{200C}c\u{FE0F}\u{FE0E}\u{00AD}",
        "\u{0000}\u{0007}\u{001B}",
        "   \n   \u{2028}   ",
        "אב\t12\nمرحبا\u{2028}日本語\t한국어",
    ];
    let frames = [
        Frame::point(),
        Frame::box_frame(1.0, 1.0),
        Frame::box_frame(20.0, 20.0),
        Frame::box_frame(200.0, 200.0),
    ];
    for &sample in &samples {
        for writing in [WritingMode::HorizontalTb, WritingMode::VerticalRl, WritingMode::VerticalLr] {
            let mut s = plain_story(sample, "Adwaita Sans", 16.0, "en");
            s.writing = Some(writing);
            s.chars[0].tracking = Some(Length::px(-4.0));
            let s_arc = Arc::new(s);
            for frame in &frames {
                let mut work = Work::default();
                let out = composer.compose(
                    &ComposeInput::new(Arc::clone(&s_arc), Arc::new(frame.clone())),
                    &fonts,
                    &mut work,
                );
                let Outcome::Ready(prop) = out else {
                    panic!("unexpected non-ready outcome on sample {sample:?}: {out:?}");
                };
                let _ = prop.edit_map.caret_at(CaretPos::downstream(0));
                let _ = prop.edit_map.hit_test(Some(&prop.result), [5.0, 5.0]);
                let _ = prop.edit_map.selection_shapes(0, sample.len() as u64);
                roundtrip_through_layer_core(&s_arc, frame, &prop.result);
            }
        }
    }
}

#[test]
fn filtering_font_source_lookup_cache_is_order_independent_for_kana_and_latin() {
    use layer_text::{Candidates, FaceKey, FontSource, Load, Query};
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FilteringFontSource {
        inner: MemoryFontSource,
        letters: HashMap<FaceKey, HashSet<char>>,
        report_covers: bool,
        candidate_calls: AtomicUsize,
    }

    impl FontSource for FilteringFontSource {
        fn candidates(&self, query: &Query) -> Candidates {
            self.candidate_calls.fetch_add(1, Ordering::Relaxed);
            let mut c = self.inner.candidates(query);
            if !query.sequence.is_empty() {
                c.entries.retain(|entry| {
                    self.letters.get(&entry.key).is_some_and(|set| {
                        query.sequence.chars().all(|ch| set.contains(&ch))
                    })
                });
            }
            c
        }

        fn load(&self, key: FaceKey) -> Load {
            self.inner.load(key)
        }

        fn covers(&self, key: FaceKey, sequence: &str) -> Option<bool> {
            if !self.report_covers {
                return None;
            }
            self.letters
                .get(&key)
                .map(|set| sequence.chars().all(|ch| set.contains(&ch)))
        }
    }

    let make_glyphs = |chars: &[char]| -> Vec<(char, u16, u16, bool)> {
        chars.iter().map(|&c| (c, 600, 1000, c != ' ')).collect()
    };

    let ascii_only: Vec<char> = ('a'..='z').chain([' ']).collect();
    let partial_kana: Vec<char> = vec![' ', 'い', 'う', 'え', 'お'];
    let full_kana: Vec<char> = vec![' ', 'あ', 'い', 'う', 'え', 'お'];
    let partial_latin: Vec<char> = vec![' ', 'a', 'b', 'é', 'è', 'ê'];
    let full_latin: Vec<char> = vec![' ', 'a', 'b', 'é', 'è', 'ê', 'ű'];

    let mut inner = MemoryFontSource::new();
    let mut letters = HashMap::new();

    let k_base = inner
        .add_font_bytes(
            build_test_ttf("BaseAscii", 1000, 800, -200, &make_glyphs(&ascii_only)),
            0,
            Some("base-ascii"),
            FontOrigin::Library,
            false,
        )
        .unwrap();
    letters.insert(k_base, ascii_only.iter().copied().collect());

    let k_pkana = inner
        .add_font_bytes(
            build_test_ttf("Zen Old Mincho", 1000, 800, -200, &make_glyphs(&partial_kana)),
            0,
            Some("zen-old-mincho"),
            FontOrigin::Library,
            false,
        )
        .unwrap();
    letters.insert(k_pkana, partial_kana.iter().copied().collect());

    let k_fkana = inner
        .add_font_bytes(
            build_test_ttf("Mantou Sans", 1000, 800, -200, &make_glyphs(&full_kana)),
            0,
            Some("mantou-sans"),
            FontOrigin::Library,
            false,
        )
        .unwrap();
    letters.insert(k_fkana, full_kana.iter().copied().collect());

    let k_platin = inner
        .add_font_bytes(
            build_test_ttf("Arimo", 1000, 800, -200, &make_glyphs(&partial_latin)),
            0,
            Some("arimo"),
            FontOrigin::Library,
            false,
        )
        .unwrap();
    letters.insert(k_platin, partial_latin.iter().copied().collect());

    let k_flatin = inner
        .add_font_bytes(
            build_test_ttf("Open Sans", 1000, 800, -200, &make_glyphs(&full_latin)),
            0,
            Some("open-sans"),
            FontOrigin::Library,
            false,
        )
        .unwrap();
    letters.insert(k_flatin, full_latin.iter().copied().collect());

    for report_covers in [true, false] {
        let source = FilteringFontSource {
            inner: inner.clone(),
            letters: letters.clone(),
            report_covers,
            candidate_calls: AtomicUsize::new(0),
        };

        let cluster_families = |composer: &mut Composer, text: &str, lang: &str| -> Vec<String> {
            let story = Arc::new(plain_story(text, "BaseAscii", 20.0, lang));
            let frame = Arc::new(Frame::point());
            let Outcome::Ready(prop) = composer.compose(
                &ComposeInput::new(story, frame),
                &source,
                &mut Work::default(),
            ) else {
                panic!("compose failed for {text:?}");
            };
            prop.result
                .clusters
                .iter()
                .filter(|c| c.source.aux.is_none())
                .map(|c| {
                    let f = c.primary_face.expect("cluster has face") as usize;
                    prop.result.faces[f].descriptor.families[0].to_string()
                })
                .collect()
        };

        let fresh_family = |ch: char, lang: &str| -> String {
            let s = ch.to_string();
            cluster_families(&mut Composer::new(), &s, lang).remove(0)
        };

        assert_eq!(fresh_family('あ', "ja"), "Mantou Sans");
        assert_eq!(fresh_family('い', "ja"), "Zen Old Mincho");
        for sample in ["あい", "いあ", "あいうえおあいうえお"] {
            let mut comp = Composer::new();
            let got = cluster_families(&mut comp, sample, "ja");
            let expected: Vec<String> = sample.chars().map(|c| fresh_family(c, "ja")).collect();
            assert_eq!(
                got, expected,
                "kana font choice depended on order for {sample:?} (report_covers={report_covers})"
            );
        }

        assert_eq!(fresh_family('ű', "en"), "Open Sans");
        assert_eq!(fresh_family('é', "en"), "Arimo");
        for sample in ["űé", "éű", "űéèêűé"] {
            let mut comp = Composer::new();
            let got = cluster_families(&mut comp, sample, "en");
            let expected: Vec<String> = sample.chars().map(|c| fresh_family(c, "en")).collect();
            assert_eq!(
                got, expected,
                "latin font choice depended on order for {sample:?} (report_covers={report_covers})"
            );
        }

        let mut session = layer_text::fonts::FontSession::new();
        let make_q = |family: &str, script: [u8; 4], lang: &str, ch: char| Query {
            descriptor: FontDescriptor::new(vec![Arc::from(family)]),
            axes: Vec::new(),
            language: lang.to_string(),
            script: layer_core::authored::text::Tag4(script),
            sequence: ch.to_string(),
            presentation: layer_text::GlyphPresentation::Text,
            allow_fallback: true,
            require_verified: false,
        };
        for &(ch, expected_fam) in &[('あ', "Mantou Sans"), ('い', "Zen Old Mincho")] {
            let q = make_q("Zen Old Mincho", *b"Hira", "ja", ch);
            let layer_text::fonts::FaceLookup::Ready(face, _) = session.resolve_face(
                &q,
                &source,
                layer_text::SubstitutionConsent::AllowFallback,
                layer_core::authored::text::TextRange::new(0, 1),
            ) else {
                panic!("expected ready face for {ch}");
            };
            assert_eq!(face.descriptor.families[0].as_ref(), expected_fam);
        }
        for &(ch, expected_fam) in &[('ű', "Open Sans"), ('é', "Arimo")] {
            let q = make_q("Arimo", *b"Latn", "en", ch);
            let layer_text::fonts::FaceLookup::Ready(face, _) = session.resolve_face(
                &q,
                &source,
                layer_text::SubstitutionConsent::AllowFallback,
                layer_core::authored::text::TextRange::new(0, 1),
            ) else {
                panic!("expected ready face for {ch}");
            };
            assert_eq!(face.descriptor.families[0].as_ref(), expected_fam);
        }

        if report_covers {
            source.candidate_calls.store(0, Ordering::Relaxed);
            let long_kana = "ああああああああああああああああああああいいいいいいいいいいいいいいいいいいいい";
            let mut comp = Composer::new();
            let got = cluster_families(&mut comp, long_kana, "ja");
            let calls = source.candidate_calls.load(Ordering::Relaxed);
            assert!(got.iter().take(20).all(|f| f == "Mantou Sans"));
            assert!(got.iter().skip(20).all(|f| f == "Zen Old Mincho"));
            assert!(
                calls <= 10,
                "expected low candidate lookup count with covers(), got {calls} for {} chars",
                long_kana.chars().count()
            );
        }
    }
}
