#[path = "../examples/wasm_parity.rs"]
mod wasm_parity_native;

use layer_core::authored::{
    PortableId, Resource,
    text::{
        CharStyle, CoverageRef, DigitStyle, Emphasis, EmphasisKind, EmphasisSide, FontDescriptor,
        Frame, GlyphOrientation, HangingStops, Hyphens, Kerning, Length, LineBreaks, OpticalSize, OverlapMode, ParagraphStyle,
        PunctuationWidth, ReadingLayout, ReadingOverhang, ReadingPair, ReadingSpan, ResultDraw,
        Span, SpanBody, StandIn, StepEntry, StepList, Story, TextAlign, TextCase, TextDirection,
        Tag4, TextRange, TextResult, TextState, TreatmentSpan, UnderlineSide, UprightMode, UprightSpan,
        WritingMode,
    },
    vector::{Fill, ItemId, Paint, PaintEntry, Record, Slot, Stroke, Style, VectorObject},
};
use layer_core::color::{RgbColor, RgbSpace};
use layer_core::{Document, DocumentNames, Editor, package::codec};
use layer_text::{
    ComposeError, ComposeInput, Composer, FontOrigin, MemoryFontSource, Outcome, ProposalMedia,
    UnsupportedFeature, Work, encode_text_result,
};
use std::path::PathBuf;
use std::process::Command;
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

fn sfnt_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    for chunk in data.chunks(4) {
        let mut b = [0u8; 4];
        b[..chunk.len()].copy_from_slice(chunk);
        sum = sum.wrapping_add(u32::from_be_bytes(b));
    }
    sum
}

fn build_rect_glyph(x_min: i16, y_min: i16, x_max: i16, y_max: i16) -> Vec<u8> {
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

#[derive(Clone, Copy)]
struct SyntheticGlyphSpec {
    ch: char,
    h_adv: u16,
    v_adv: u16,
    rect: Option<[i16; 4]>,
}

struct SyntheticFontOpts {
    family: String,
    upem: u16,
    ascent: i16,
    descent: i16,
    ul_pos: i16,
    ul_thick: i16,
    strike_pos: i16,
    strike_size: i16,
    include_vmtx: bool,
    extra_tables: Vec<([u8; 4], Vec<u8>)>,
}

impl Default for SyntheticFontOpts {
    fn default() -> Self {
        Self {
            family: "TestFont".to_string(),
            upem: 1000,
            ascent: 800,
            descent: -200,
            ul_pos: 0,
            ul_thick: 0,
            strike_pos: 0,
            strike_size: 0,
            include_vmtx: false,
            extra_tables: Vec::new(),
        }
    }
}

fn build_synthetic_ttf(opts: &SyntheticFontOpts, glyphs: &[SyntheticGlyphSpec]) -> Arc<[u8]> {
    let mut sorted: Vec<SyntheticGlyphSpec> = glyphs.to_vec();
    sorted.sort_by_key(|g| g.ch);
    sorted.dedup_by_key(|g| g.ch);
    let num_glyphs = (sorted.len() + 1) as u16;

    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    let mut hmtx = Vec::new();
    let mut vmtx = Vec::new();

    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
    glyf.extend_from_slice(&build_rect_glyph(50, 0, 450, 700));
    hmtx.extend_from_slice(&500u16.to_be_bytes());
    hmtx.extend_from_slice(&50i16.to_be_bytes());
    vmtx.extend_from_slice(&opts.upem.to_be_bytes());
    vmtx.extend_from_slice(&100i16.to_be_bytes());

    for g in &sorted {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        if let Some([x0, y0, x1, y1]) = g.rect {
            glyf.extend_from_slice(&build_rect_glyph(x0, y0, x1, y1));
            hmtx.extend_from_slice(&g.h_adv.to_be_bytes());
            hmtx.extend_from_slice(&x0.to_be_bytes());
            vmtx.extend_from_slice(&g.v_adv.to_be_bytes());
            vmtx.extend_from_slice(&(opts.ascent - y1).to_be_bytes());
        } else {
            hmtx.extend_from_slice(&g.h_adv.to_be_bytes());
            hmtx.extend_from_slice(&0i16.to_be_bytes());
            vmtx.extend_from_slice(&g.v_adv.to_be_bytes());
            vmtx.extend_from_slice(&0i16.to_be_bytes());
        }
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());

    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[18..20].copy_from_slice(&opts.upem.to_be_bytes());
    head[36..38].copy_from_slice(&0i16.to_be_bytes());
    head[38..40].copy_from_slice(&opts.descent.to_be_bytes());
    head[40..42].copy_from_slice(&(opts.upem as i16).to_be_bytes());
    head[42..44].copy_from_slice(&opts.ascent.to_be_bytes());
    head[50..52].copy_from_slice(&1i16.to_be_bytes());

    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&opts.ascent.to_be_bytes());
    hhea[6..8].copy_from_slice(&opts.descent.to_be_bytes());
    hhea[10..12].copy_from_slice(&opts.upem.to_be_bytes());
    hhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes());

    let mut maxp = vec![0u8; 32];
    maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&num_glyphs.to_be_bytes());
    maxp[6..8].copy_from_slice(&8u16.to_be_bytes());
    maxp[8..10].copy_from_slice(&2u16.to_be_bytes());

    let mut os2 = vec![0u8; 96];
    os2[0..2].copy_from_slice(&4u16.to_be_bytes());
    os2[4..6].copy_from_slice(&400u16.to_be_bytes());
    os2[6..8].copy_from_slice(&5u16.to_be_bytes());
    os2[26..28].copy_from_slice(&opts.strike_size.to_be_bytes());
    os2[28..30].copy_from_slice(&opts.strike_pos.to_be_bytes());
    os2[62..64].copy_from_slice(&0x00C0u16.to_be_bytes());
    os2[68..70].copy_from_slice(&opts.ascent.to_be_bytes());
    os2[70..72].copy_from_slice(&opts.descent.to_be_bytes());
    os2[74..76].copy_from_slice(&(opts.ascent as u16).to_be_bytes());
    os2[76..78].copy_from_slice(&((-opts.descent) as u16).to_be_bytes());
    os2[86..88].copy_from_slice(&((opts.upem / 2) as i16).to_be_bytes());
    os2[88..90].copy_from_slice(&(opts.ascent - 100).to_be_bytes());

    let mut post = vec![0u8; 32];
    post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
    post[8..10].copy_from_slice(&opts.ul_pos.to_be_bytes());
    post[10..12].copy_from_slice(&opts.ul_thick.to_be_bytes());

    let utf16: Vec<u8> = opts
        .family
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
    for (idx, g) in sorted.iter().enumerate() {
        let cp = g.ch as u32;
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
    ];
    if opts.include_vmtx {
        let mut vhea = vec![0u8; 36];
        vhea[0..4].copy_from_slice(&0x0001_1000u32.to_be_bytes());
        let half = (opts.upem / 2) as i16;
        vhea[4..6].copy_from_slice(&half.to_be_bytes());
        vhea[6..8].copy_from_slice(&(-half).to_be_bytes());
        vhea[10..12].copy_from_slice(&opts.upem.to_be_bytes());
        vhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes());
        tables.push((*b"vhea", vhea));
        tables.push((*b"vmtx", vmtx));
    }
    for (tag, data) in &opts.extra_tables {
        tables.push((*tag, data.clone()));
    }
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

fn build_simple_specs(chars: &str, h_adv: u16) -> Vec<SyntheticGlyphSpec> {
    chars
        .chars()
        .enumerate()
        .map(|(i, ch)| {
            let rect = if ch == ' ' {
                None
            } else {
                let w = (h_adv as i16).saturating_sub(100).max(100);
                let top = (700 - ((i % 13) as i16) * 8).max(200);
                Some([50, 0, 50 + w, top])
            };
            SyntheticGlyphSpec {
                ch,
                h_adv,
                v_adv: 1000,
                rect,
            }
        })
        .collect()
}

fn roundtrip_through_layer_core(
    story: &Story,
    frame: &Frame,
    result: &TextResult,
    media: &[ProposalMedia],
) -> (Story, TextResult) {
    let sb = story.canonical_encode().expect("story encodes");
    let fb = frame.canonical_encode().expect("frame encodes");
    let rb = encode_text_result(result);

    let mut slots: Vec<Slot> = vec![
        Slot::TextStory(Resource::from(sb)),
        Slot::TextResult(Resource::from(rb)),
    ];
    let mut media_slot_indices: Vec<usize> = Vec::new();
    for m in media {
        let idx = slots.len();
        slots.push(Slot::Image(m.to_image().expect("media to image")));
        media_slot_indices.push(idx);
    }

    let mut item = layer_core::authored::text::TextItem::new(ItemId(1), 0, 1, fb.into());
    item.media = media_slot_indices.into();
    let vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(item))])
            .chunks()
            .to_vec(),
        slots.into(),
    );
    let doc = Document::new(
        PortableId::random(),
        512,
        512,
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
        .expect("prepare")
        .write(&mut pkg_bytes, &cancel)
        .expect("write");
    let backing =
        layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(pkg_bytes)))
            .expect("backing");
    let outcome = codec::open(backing, Default::default(), &cancel).expect("open");
    let codec::OpenOutcome::Candidate { artwork, .. } = outcome else {
        panic!("expected editable candidate");
    };
    let (_, _, vec_obj) = artwork.vectors.iter().next().unwrap();
    let (_, rec) = vec_obj.records().next().unwrap();
    let text_item = rec.text().unwrap();
    match text_item.state() {
        TextState::Editable {
            story: decoded_story,
            result: Some(decoded_res),
            ..
        } => ((**decoded_story).clone(), (**decoded_res).clone()),
        other => panic!("expected editable result, got {other:?}"),
    }
}

#[test]
fn review_trailing_spaces_alignment_english_and_arabic() {
    let specs = build_simple_specs("two words \u{0633}\u{0644}\u{0627}\u{0645}\u{0639}\u{064A}\u{0643}", 500);
    let ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "AlignMono".into(),
            ..Default::default()
        },
        &specs,
    );
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("align-mono"), FontOrigin::Library, false);

    let mut composer = Composer::new();
    let mut work = Work::default();
    let frame = Frame::box_frame(200.0, 80.0);

    let en_text = "two words ";
    for (align, want_left, want_right) in [
        (TextAlign::Center, 55.0, 145.0),
        (TextAlign::Right, 110.0, 200.0),
        (TextAlign::End, 110.0, 200.0),
        (TextAlign::Justify, 0.0, 200.0),
    ] {
        let story = Story {
            text: Arc::from(en_text),
            fonts: vec![FontDescriptor::new(vec![Arc::from("AlignMono")])].into(),
            chars: vec![CharStyle {
                face: 0,
                size: Some(20.0),
                language: Some(Arc::from("en")),
                ..CharStyle::default()
            }]
            .into(),
            paragraphs: vec![ParagraphStyle {
                alignment: Some(align),
                last_line: Some(align),
                direction: Some(TextDirection::Ltr),
                ..ParagraphStyle::default()
            }]
            .into(),
            runs: vec![(en_text.len() as u64, 0)].into(),
            para_rows: vec![(0, 0)].into(),
            spans: Vec::new().into(),
            writing: None,
            next_mark: None,
        };
        let Outcome::Ready(prop) = composer.compose(
            &ComposeInput::new(Arc::new(story.clone()), Arc::new(frame.clone())),
            &fonts,
            &mut work,
        ) else {
            panic!("expected EN {align:?} Ready");
        };
        let letters: Vec<_> = prop
            .result
            .clusters
            .iter()
            .filter(|c| c.source.base.start < 9)
            .collect();
        let left = letters.first().unwrap().origin[0];
        let right = letters.last().unwrap().origin[0] + letters.last().unwrap().advance[0];
        assert!(
            (left - want_left).abs() < 1e-6 && (right - want_right).abs() < 1e-6,
            "EN {align:?}: got [{left}, {right}], want [{want_left}, {want_right}]"
        );
        let trailing = prop
            .result
            .clusters
            .iter()
            .find(|c| c.source.base.start == 9)
            .expect("trailing space cluster preserved");
        assert!(!trailing.stops.is_empty());
        assert!((trailing.origin[0] - right).abs() < 1e-6);
        roundtrip_through_layer_core(&story, &frame, &prop.result, &prop.media);
    }

    let ar_text = "\u{0633}\u{0644}\u{0627}\u{0645} \u{0639}\u{0644}\u{064A}\u{0643}\u{0645} ";
    let trailing_byte = (ar_text.len() - 1) as u64;
    for (align, want_left, want_right) in [
        (TextAlign::Center, 50.0, 150.0),
        (TextAlign::Right, 100.0, 200.0),
        (TextAlign::End, 0.0, 100.0),
        (TextAlign::Justify, 0.0, 200.0),
    ] {
        let story = Story {
            text: Arc::from(ar_text),
            fonts: vec![FontDescriptor::new(vec![Arc::from("AlignMono")])].into(),
            chars: vec![CharStyle {
                face: 0,
                size: Some(20.0),
                language: Some(Arc::from("ar")),
                ..CharStyle::default()
            }]
            .into(),
            paragraphs: vec![ParagraphStyle {
                alignment: Some(align),
                last_line: Some(align),
                direction: Some(TextDirection::Rtl),
                ..ParagraphStyle::default()
            }]
            .into(),
            runs: vec![(ar_text.len() as u64, 0)].into(),
            para_rows: vec![(0, 0)].into(),
            spans: Vec::new().into(),
            writing: None,
            next_mark: None,
        };
        let Outcome::Ready(prop) = composer.compose(
            &ComposeInput::new(Arc::new(story.clone()), Arc::new(frame.clone())),
            &fonts,
            &mut work,
        ) else {
            panic!("expected AR {align:?} Ready");
        };
        let letters: Vec<_> = prop
            .result
            .clusters
            .iter()
            .filter(|c| c.source.base.start < trailing_byte)
            .collect();
        let left = letters
            .iter()
            .map(|c| c.origin[0])
            .fold(f64::INFINITY, f64::min);
        let right = letters
            .iter()
            .map(|c| c.origin[0] + c.advance[0])
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            (left - want_left).abs() < 1e-6 && (right - want_right).abs() < 1e-6,
            "AR {align:?}: got [{left}, {right}], want [{want_left}, {want_right}]"
        );
        let trailing = prop
            .result
            .clusters
            .iter()
            .find(|c| c.source.base.start == trailing_byte)
            .expect("trailing space cluster preserved in RTL");
        assert!(!trailing.stops.is_empty());
        assert!((trailing.origin[0] + trailing.advance[0] - left).abs() < 1e-6);
        roundtrip_through_layer_core(&story, &frame, &prop.result, &prop.media);
    }
}

#[test]
fn review_unbroken_decorations_and_font_post_os2_metrics() {
    let specs = build_simple_specs("two wordsABC ", 500);
    let ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "DecoFont".into(),
            ul_pos: -150,
            ul_thick: 80,
            strike_pos: 360,
            strike_size: 70,
            ..Default::default()
        },
        &specs,
    );
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("deco-font"), FontOrigin::Library, false);

    let story = Story {
        text: Arc::from("two words"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("DecoFont")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            tracking: Some(Length::px(2.0)),
            decoration: Some(7),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle {
            alignment: Some(TextAlign::Justify),
            last_line: Some(TextAlign::Justify),
            ..ParagraphStyle::default()
        }]
        .into(),
        runs: vec![(9, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    };
    let mut composer = Composer::new();
    let mut work = Work::default();
    let frame = Frame::box_frame(160.0, 60.0);
    let Outcome::Ready(prop) = composer.compose(
        &ComposeInput::new(Arc::new(story.clone()), Arc::new(frame.clone())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected deco Ready");
    };

    let bars: Vec<_> = prop
        .result
        .playback
        .instances
        .iter()
        .filter(|inst| inst.cluster.is_none())
        .collect();
    assert_eq!(bars.len(), 3, "expected 1 underline + 1 overline + 1 strike bar");
    for bar in &bars {
        assert!((bar.transform.0[0] - 160.0).abs() < 1e-6);
    }
    let ul = bars[0];
    assert!((ul.transform.0[3] - 1.6).abs() < 1e-6);
    let base_y = prop.result.fragments[0].origin[1];
    assert!((ul.transform.0[5] - (base_y + 3.0 + 0.8)).abs() < 1e-6);
    let st = bars[2];
    assert!((st.transform.0[3] - 1.4).abs() < 1e-6);
    assert!((st.transform.0[5] - (base_y - 7.2 + 0.7)).abs() < 1e-6);
    roundtrip_through_layer_core(&story, &frame, &prop.result, &prop.media);

    let mixed_story = Story {
        text: Arc::from("two words"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("DecoFont")])].into(),
        chars: vec![
            CharStyle {
                face: 0,
                size: Some(20.0),
                decoration: Some(1),
                ..CharStyle::default()
            },
            CharStyle {
                face: 0,
                size: Some(40.0),
                decoration: Some(1),
                ..CharStyle::default()
            },
        ]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(4, 0), (5, 1)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    };
    let Outcome::Ready(mixed_prop) = composer.compose(
        &ComposeInput::new(Arc::new(mixed_story), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected mixed-size deco Ready");
    };
    let mixed_bars: Vec<_> = mixed_prop
        .result
        .playback
        .instances
        .iter()
        .filter(|inst| inst.cluster.is_none())
        .collect();
    assert_eq!(mixed_bars.len(), 1);
    assert!((mixed_bars[0].transform.0[3] - 3.2).abs() < 1e-6);

    let moved_story = Story {
        text: Arc::from("ABC"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("DecoFont")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            decoration: Some(1),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(3, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: vec![Span {
            mark: 1,
            range: TextRange::new(1, 1),
            body: SpanBody::Treatment(Box::new(TreatmentSpan {
                offset: Some([Length::px(0.0), Length::px(-8.0)]),
                ..TreatmentSpan::default()
            })),
        }]
        .into(),
        writing: None,
        next_mark: Some(2),
    };
    let Outcome::Ready(moved_prop) = composer.compose(
        &ComposeInput::new(Arc::new(moved_story), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected moved deco Ready");
    };
    let moved_bars: Vec<_> = moved_prop
        .result
        .playback
        .instances
        .iter()
        .filter(|inst| inst.cluster.is_none())
        .collect();
    assert_eq!(moved_bars.len(), 3);
}

#[test]
fn review_photoshop_hyphens_and_optical_kerning_retype_and_preserve() {
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(
        load_kit_bytes("adwaita-sans/AdwaitaSans-Regular.ttf"),
        0,
        Some("adwaita-sans"),
        FontOrigin::Library,
        false,
    );

    let ps_text = "AVATAR internationalization";
    let base_story = Story {
        text: Arc::from(ps_text),
        fonts: vec![FontDescriptor::new(vec![Arc::from("Adwaita Sans")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            kerning: Some(Kerning::Metrics),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle {
            hyphens: Some(Hyphens::Off),
            ..ParagraphStyle::default()
        }]
        .into(),
        runs: vec![(ps_text.len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    };
    let mut ps_story = base_story.clone();
    ps_story.chars[0].kerning = Some(Kerning::Optical);
    ps_story.paragraphs[0].hyphens = Some(Hyphens::On);

    let frame = Frame::box_frame(160.0, 100.0);
    let mut composer = Composer::new();
    let mut work = Work::default();
    let Outcome::Ready(base_prop) = composer.compose(
        &ComposeInput::new(Arc::new(base_story), Arc::new(frame.clone())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected base Ready");
    };
    let Outcome::Ready(ps_prop) = composer.compose(
        &ComposeInput::new(Arc::new(ps_story.clone()), Arc::new(frame.clone())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Photoshop optical+hyphens Ready");
    };

    assert_eq!(
        encode_text_result(&base_prop.result),
        encode_text_result(&ps_prop.result)
    );

    let (reopened_story, _) =
        roundtrip_through_layer_core(&ps_story, &frame, &ps_prop.result, &ps_prop.media);
    assert_eq!(reopened_story.chars[0].kerning, Some(Kerning::Optical));
    assert_eq!(reopened_story.paragraphs[0].hyphens, Some(Hyphens::On));
}

#[test]
fn upright_cells_tatechuyoko_and_east_asian_rules() {
    let mut specs = build_simple_specs("第話1234!?！ABabc ", 500);
    for ch in ['山', '川', '日', '本', '第', '話', '한', '글'] {
        specs.push(SyntheticGlyphSpec {
            ch,
            h_adv: 1000,
            v_adv: 1000,
            rect: Some([100, 0, 900, 800]),
        });
    }
    specs.push(SyntheticGlyphSpec {
        ch: '。',
        h_adv: 1000,
        v_adv: 1000,
        rect: Some([400, 300, 600, 500]),
    });
    specs.push(SyntheticGlyphSpec {
        ch: '、',
        h_adv: 1000,
        v_adv: 1000,
        rect: Some([100, 50, 350, 300]),
    });
    let ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "EaTest".into(),
            include_vmtx: true,
            ..Default::default()
        },
        &specs,
    );
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("ea-test"), FontOrigin::Library, false);

    let mut composer = Composer::new();
    let mut work = Work::default();

    let s_1234 = Story {
        text: Arc::from("第1234話"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("EaTest")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            language: Some(Arc::from("ja")),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle {
            upright_numbers: Some((2, true)),
            ..ParagraphStyle::default()
        }]
        .into(),
        runs: vec![("第1234話".len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: Some(WritingMode::VerticalRl),
        next_mark: None,
    };
    let Outcome::Ready(p_1234) = composer.compose(
        &ComposeInput::new(Arc::new(s_1234.clone()), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected 1234 Ready");
    };
    assert_eq!(p_1234.result.clusters.len(), 6);

    let mut s_12_34 = s_1234.clone();
    s_12_34.spans = vec![Span {
        mark: 1,
        range: TextRange::new(3, 2),
        body: SpanBody::Upright(UprightSpan {
            mode: UprightMode::Combine,
        }),
    }]
    .into();
    s_12_34.next_mark = Some(2);
    let Outcome::Ready(p_12_34) = composer.compose(
        &ComposeInput::new(Arc::new(s_12_34), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected 12+34 Ready");
    };
    assert_eq!(p_12_34.result.clusters.len(), 4);
    assert_eq!(p_12_34.result.clusters[1].source.base, TextRange::new(3, 2));
    assert_eq!(p_12_34.result.clusters[2].source.base, TextRange::new(5, 2));
    assert_eq!(p_12_34.result.clusters[1].stops.len(), 3);

    let mut s_sep = s_1234;
    s_sep.text = Arc::from("第12話");
    s_sep.runs = vec![("第12話".len() as u64, 0)].into();
    s_sep.spans = vec![Span {
        mark: 1,
        range: TextRange::new(3, 2),
        body: SpanBody::Upright(UprightSpan {
            mode: UprightMode::Separate,
        }),
    }]
    .into();
    s_sep.next_mark = Some(2);
    let Outcome::Ready(p_sep) = composer.compose(
        &ComposeInput::new(Arc::new(s_sep), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected separate Ready");
    };
    assert_eq!(p_sep.result.clusters.len(), 4);

    let make_stop_story = |text: &str, lang: &str| Story {
        text: Arc::from(text),
        fonts: vec![FontDescriptor::new(vec![Arc::from("EaTest")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            language: Some(Arc::from(lang)),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(text.len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: Some(WritingMode::HorizontalTb),
        next_mark: None,
    };
    let Outcome::Ready(p_cn) = composer.compose(
        &ComposeInput::new(Arc::new(make_stop_story("。", "zh-hant-cn")), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("cn");
    };
    let Outcome::Ready(p_tw) = composer.compose(
        &ComposeInput::new(Arc::new(make_stop_story("。", "zh-hant-tw")), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("tw");
    };
    let Outcome::Ready(p_fe00) = composer.compose(
        &ComposeInput::new(Arc::new(make_stop_story("。\u{FE00}", "zh-hant-tw")), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("fe00");
    };
    let Outcome::Ready(p_fe01) = composer.compose(
        &ComposeInput::new(Arc::new(make_stop_story("、\u{FE01}", "ja")), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("fe01");
    };
    assert!(p_cn.result.playback.instances[0].transform.0[4] < p_tw.result.playback.instances[0].transform.0[4] - 2.0);
    assert!(p_fe00.result.playback.instances[0].transform.0[4] < p_tw.result.playback.instances[0].transform.0[4] - 2.0);
    assert!(p_fe01.result.playback.instances[0].transform.0[4] > 2.0);

    let make_gap = |text: &str, lang: &str, explicit: Option<Length>| Story {
        text: Arc::from(text),
        fonts: vec![FontDescriptor::new(vec![Arc::from("EaTest")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            language: Some(Arc::from(lang)),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle {
            gap_beside_latin: explicit,
            ..ParagraphStyle::default()
        }]
        .into(),
        runs: vec![(text.len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: Some(WritingMode::HorizontalTb),
        next_mark: None,
    };
    let Outcome::Ready(g_ja) = composer.compose(
        &ComposeInput::new(Arc::new(make_gap("山A", "ja", None)), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("ja gap");
    };
    let Outcome::Ready(g_zh) = composer.compose(
        &ComposeInput::new(Arc::new(make_gap("山A", "zh-hans-cn", None)), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("zh gap");
    };
    let Outcome::Ready(g_ko) = composer.compose(
        &ComposeInput::new(Arc::new(make_gap("한A", "ko", None)), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("ko gap");
    };
    let Outcome::Ready(g_zero) = composer.compose(
        &ComposeInput::new(
            Arc::new(make_gap("山A", "ja", Some(Length::px(0.0)))),
            Arc::new(Frame::point()),
        ),
        &fonts,
        &mut work,
    ) else {
        panic!("zero gap");
    };
    assert!((g_ja.result.clusters[1].origin[0] - 25.0).abs() < 1e-6);
    assert!((g_zh.result.clusters[1].origin[0] - 22.5).abs() < 1e-6);
    assert!((g_ko.result.clusters[1].origin[0] - 20.0).abs() < 1e-6);
    assert!((g_zero.result.clusters[1].origin[0] - 20.0).abs() < 1e-6);
}

#[test]
fn drawing_e_japanese_columns_readings_emphasis_and_hanging_stop() {
    let mut specs = Vec::new();
    for ch in ['山', '川', '東', '京', '日', '本', 'や', 'ま', 'か', 'わ', 'と', 'う', 'き', 'ょ'] {
        specs.push(SyntheticGlyphSpec {
            ch,
            h_adv: 1000,
            v_adv: 1000,
            rect: Some([100, 0, 900, 800]),
        });
    }
    for ch in ['2', '4', '!', '?', '\u{2022}'] {
        specs.push(SyntheticGlyphSpec {
            ch,
            h_adv: 500,
            v_adv: 500,
            rect: Some([50, 0, 450, 700]),
        });
    }
    specs.push(SyntheticGlyphSpec {
        ch: '、',
        h_adv: 1000,
        v_adv: 1000,
        rect: Some([550, 500, 850, 750]),
    });
    specs.push(SyntheticGlyphSpec {
        ch: '。',
        h_adv: 1000,
        v_adv: 1000,
        rect: Some([550, 400, 850, 650]),
    });

    let ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "JP".into(),
            include_vmtx: true,
            ..Default::default()
        },
        &specs,
    );
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("jp"), FontOrigin::Library, false);

    let text = "山川東京24!?\n日本、。";
    let p0 = ParagraphStyle {
        upright_numbers: Some((2, true)),
        hanging_stops: Some(HangingStops::WhenNeeded),
        punctuation_width: Some(PunctuationWidth::Half),
        ..ParagraphStyle::default()
    };
    let mut p1 = p0.clone();
    p1.end_indent = Some(Length::px(2.0));

    let story = Story {
        text: Arc::from(text),
        fonts: vec![FontDescriptor::new(vec![Arc::from("JP")])].into(),
        chars: vec![
            CharStyle {
                face: 0,
                size: Some(20.0),
                leading: Some(Length::px(40.0)),
                language: Some(Arc::from("ja")),
                decoration: Some(1),
                emphasis: Some(Emphasis {
                    kind: EmphasisKind::Dot,
                    side: EmphasisSide::Auto,
                }),
                underline_side: Some(UnderlineSide::Right),
                ..CharStyle::default()
            },
            CharStyle {
                face: 0,
                size: Some(6.0),
                leading: Some(Length::px(6.0)),
                language: Some(Arc::from("ja")),
                ..CharStyle::default()
            },
        ]
        .into(),
        paragraphs: vec![p0, p1].into(),
        runs: vec![(text.len() as u64, 0)].into(),
        para_rows: vec![(0, 0), (1, 0)].into(),
        spans: vec![
            Span {
                mark: 1,
                range: TextRange::new(0, 6),
                body: SpanBody::Reading(ReadingSpan {
                    pairs: vec![
                        ReadingPair {
                            base_len: 3,
                            text: Arc::from("やま"),
                        },
                        ReadingPair {
                            base_len: 3,
                            text: Arc::from("かわ"),
                        },
                    ]
                    .into(),
                    layout: Some(ReadingLayout::Apart),
                    style: None,
                    side: None,
                    overhang: None,
                }),
            },
            Span {
                mark: 2,
                range: TextRange::new(6, 6),
                body: SpanBody::Reading(ReadingSpan {
                    pairs: vec![
                        ReadingPair {
                            base_len: 3,
                            text: Arc::from("とう"),
                        },
                        ReadingPair {
                            base_len: 3,
                            text: Arc::from("きょう"),
                        },
                    ]
                    .into(),
                    layout: Some(ReadingLayout::Together),
                    style: Some(1),
                    side: None,
                    overhang: Some(ReadingOverhang::None),
                }),
            },
            Span {
                mark: 3,
                range: TextRange::new(12, 2),
                body: SpanBody::Upright(UprightSpan {
                    mode: UprightMode::Combine,
                }),
            },
        ]
        .into(),
        writing: Some(WritingMode::VerticalRl),
        next_mark: Some(4),
    };

    let frame = Frame::box_frame(160.0, 60.0);
    let mut composer = Composer::new();
    let mut work = Work::default();
    let Outcome::Ready(prop) = composer.compose(
        &ComposeInput::new(Arc::new(story.clone()), Arc::new(frame.clone())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Drawing (e) Ready");
    };

    let base_frags: Vec<_> = prop
        .result
        .fragments
        .iter()
        .filter(|f| f.source.aux.is_none())
        .collect();
    assert_eq!(base_frags.len(), 3);
    let (half_em, underline, dots, readings) = (10.0, 1.2, 6.0, 10.0);
    let first = 160.0 - (half_em + underline + dots + readings);
    for (column, line) in base_frags.iter().enumerate() {
        assert!((line.origin[0] - (first - 40.0 * column as f64)).abs() < 1e-6, "{column}: {:?}", line.origin);
    }
    assert_eq!(base_frags[0].source.base, TextRange::new(0, 9));
    assert_eq!(base_frags[1].source.base, TextRange::new(9, 8));
    assert_eq!(base_frags[2].source.base, TextRange::new(17, 12));

    let aux_frags: Vec<_> = prop
        .result
        .fragments
        .iter()
        .filter(|f| f.source.aux.is_some())
        .collect();
    assert_eq!(aux_frags.len(), 4);
    assert_eq!(aux_frags[0].source.aux, Some((1, TextRange::new(0, 6))));
    assert_eq!(aux_frags[1].source.aux, Some((1, TextRange::new(6, 6))));
    assert_eq!(aux_frags[2].source.aux, Some((2, TextRange::new(0, 6))));
    assert_eq!(aux_frags[2].row, 0);
    assert_eq!(aux_frags[3].source.aux, Some((2, TextRange::new(6, 9))));
    assert_eq!(aux_frags[3].row, 1);

    let cl_24 = prop
        .result
        .clusters
        .iter()
        .find(|c| c.source.aux.is_none() && c.source.base == TextRange::new(12, 2))
        .expect("24 combined cluster");
    assert!(cl_24.stops.iter().any(|s| s.offset == 13));
    let cl_eq = prop
        .result
        .clusters
        .iter()
        .find(|c| c.source.aux.is_none() && c.source.base == TextRange::new(14, 2))
        .expect("!? combined cluster");
    assert!(cl_eq.stops.iter().any(|s| s.offset == 15));

    let non_sil_count = prop.result.playback.instances.len() - prop.result.playback.silhouette.len();
    assert!(non_sil_count >= 10);

    roundtrip_through_layer_core(&story, &frame, &prop.result, &prop.media);

    let mut tall_stop_specs = specs.clone();
    if let Some(sp) = tall_stop_specs.iter_mut().find(|g| g.ch == '。') {
        sp.rect = Some([550, -400, 850, 600]);
    }
    let tall_ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "JP".into(),
            include_vmtx: true,
            ..Default::default()
        },
        &tall_stop_specs,
    );
    let mut tall_fonts = MemoryFontSource::new();
    tall_fonts.add_font_bytes(tall_ttf, 0, Some("jp-tall"), FontOrigin::Library, false);
    let mut tall_composer = Composer::new();
    let Outcome::Ready(tall_prop) = tall_composer.compose(
        &ComposeInput::new(Arc::new(story.clone()), Arc::new(frame.clone())),
        &tall_fonts,
        &mut work,
    ) else {
        panic!("expected tall stop Ready");
    };
    let tall_base_frags: Vec<_> = tall_prop
        .result
        .fragments
        .iter()
        .filter(|f| f.source.aux.is_none())
        .collect();
    assert_eq!(tall_base_frags.len(), 3);

    let overhang_story = Story {
        text: Arc::from("山川"),
        fonts: story.fonts.clone(),
        chars: vec![
            CharStyle {
                face: 0,
                size: Some(20.0),
                language: Some(Arc::from("ja")),
                ..CharStyle::default()
            },
            CharStyle {
                face: 0,
                size: Some(10.0),
                language: Some(Arc::from("ja")),
                ..CharStyle::default()
            },
        ]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(6, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: vec![Span {
            mark: 1,
            range: TextRange::new(0, 6),
            body: SpanBody::Reading(ReadingSpan {
                pairs: vec![ReadingPair {
                    base_len: 6,
                    text: Arc::from("やまかわと"),
                }]
                .into(),
                layout: Some(ReadingLayout::Apart),
                style: Some(1),
                side: None,
                overhang: Some(ReadingOverhang::None),
            }),
        }]
        .into(),
        writing: Some(WritingMode::HorizontalTb),
        next_mark: Some(2),
    };
    let Outcome::Ready(ov_prop) = composer.compose(
        &ComposeInput::new(
            Arc::new(overhang_story),
            Arc::new(Frame::box_frame(45.0, 60.0)),
        ),
        &fonts,
        &mut work,
    ) else {
        panic!("expected overhang None Ready");
    };
    assert_eq!(ov_prop.result.consumed, TextRange::new(0, 0));
}

#[test]
fn drawing_d_zhuyin_drawing_f_arabic_and_drawing_j_mongolian() {
    let mut specs = build_simple_specs("直骨門ㄓˊㄍㄨˇㄇㄣ سلام(123)hello۰۱۲۳پاکستانONE ", 1000);
    for s in &mut specs {
        if s.ch.is_ascii() || ('\u{06F0}'..='\u{06F9}').contains(&s.ch) {
            s.h_adv = 500;
        }
    }
    let ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "Multi".into(),
            ..Default::default()
        },
        &specs,
    );
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("multi"), FontOrigin::Library, false);

    let d_text = "直骨門\n直骨門";
    let d_story = Story {
        text: Arc::from(d_text),
        fonts: vec![FontDescriptor::new(vec![Arc::from("Multi")])].into(),
        chars: vec![
            CharStyle {
                face: 0,
                size: Some(20.0),
                language: Some(Arc::from("zh-hans-cn")),
                ..CharStyle::default()
            },
            CharStyle {
                face: 0,
                size: Some(20.0),
                language: Some(Arc::from("zh-hant-tw")),
                ..CharStyle::default()
            },
        ]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(10, 0), (9, 1)].into(),
        para_rows: vec![(0, 0), (0, 1)].into(),
        spans: vec![Span {
            mark: 1,
            range: TextRange::new(10, 9),
            body: SpanBody::Reading(ReadingSpan {
                pairs: vec![
                    ReadingPair {
                        base_len: 3,
                        text: Arc::from("ㄓˊ"),
                    },
                    ReadingPair {
                        base_len: 3,
                        text: Arc::from("ㄍㄨˇ"),
                    },
                    ReadingPair {
                        base_len: 3,
                        text: Arc::from("ㄇㄣˊ"),
                    },
                ]
                .into(),
                layout: Some(ReadingLayout::Zhuyin),
                style: None,
                side: None,
                overhang: None,
            }),
        }]
        .into(),
        writing: Some(WritingMode::HorizontalTb),
        next_mark: Some(2),
    };
    let mut composer = Composer::new();
    let mut work = Work::default();
    let d_frame = Frame::box_frame(120.0, 80.0);
    let Outcome::Ready(d_prop) = composer.compose(
        &ComposeInput::new(Arc::new(d_story.clone()), Arc::new(d_frame.clone())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Drawing (d) Ready");
    };
    let aux_d: Vec<_> = d_prop
        .result
        .fragments
        .iter()
        .filter(|f| f.source.aux.is_some())
        .collect();
    assert_eq!(aux_d.len(), 3);
    assert_eq!(aux_d[0].source.aux, Some((1, TextRange::new(0, 5))));
    assert_eq!(aux_d[1].source.aux, Some((1, TextRange::new(5, 8))));
    assert_eq!(aux_d[2].source.aux, Some((1, TextRange::new(13, 8))));
    assert_eq!(aux_d[0].tangent, [0.0, 1.0]);
    let second_para_clusters: Vec<_> = d_prop
        .result
        .clusters
        .iter()
        .filter(|c| c.source.aux.is_none() && c.source.base.start >= 10)
        .collect();
    assert!((second_para_clusters[0].advance[0] - 30.0).abs() < 1e-6);
    roundtrip_through_layer_core(&d_story, &d_frame, &d_prop.result, &d_prop.media);

    let f_text = "سلام (123) hello";
    let red = RgbColor::new(RgbSpace::Srgb, [1.0, 0.0, 0.0, 1.0]).unwrap();
    let red_style = Arc::new(Style {
        entries: vec![PaintEntry::Fill(Fill {
            paint: Paint::Color {
                color: red,
                unknown: None,
            },
            unknown: None,
        })]
        .into(),
    });
    let border_steps = Arc::new(StepList::new(vec![
        StepEntry::Paint(PaintEntry::Stroke(Stroke {
            paint: Paint::Color {
                color: RgbColor::BLACK,
                unknown: None,
            },
            width: 2.0,
            cap: Default::default(),
            join: Default::default(),
            miter_limit: Stroke::DEFAULT_MITER_LIMIT,
            profile: None,
            ink_profile: None,
            unknown: None,
        })),
        StepEntry::Contents { unknown: None },
    ]));
    let f_story = Story {
        text: Arc::from(f_text),
        fonts: vec![FontDescriptor::new(vec![Arc::from("Multi")])].into(),
        chars: vec![
            CharStyle {
                face: 0,
                size: Some(20.0),
                language: Some(Arc::from("ar")),
                tracking: Some(Length::px(2.0)),
                overlap: Some(OverlapMode::Joined),
                ..CharStyle::default()
            },
            CharStyle {
                face: 0,
                size: Some(20.0),
                language: Some(Arc::from("ar")),
                paint: Some(red_style),
                overlap: Some(OverlapMode::Joined),
                ..CharStyle::default()
            },
            CharStyle {
                face: 0,
                size: Some(20.0),
                language: Some(Arc::from("ar")),
                overlap: Some(OverlapMode::Joined),
                ..CharStyle::default()
            },
            CharStyle {
                face: 0,
                size: Some(20.0),
                language: Some(Arc::from("fa")),
                digits: Some(DigitStyle::Persian),
                overlap: Some(OverlapMode::Joined),
                ..CharStyle::default()
            },
            CharStyle {
                face: 0,
                size: Some(20.0),
                language: Some(Arc::from("en")),
                overlap: Some(OverlapMode::Joined),
                ..CharStyle::default()
            },
        ]
        .into(),
        paragraphs: vec![ParagraphStyle {
            alignment: Some(TextAlign::Justify),
            last_line: Some(TextAlign::Justify),
            direction: Some(TextDirection::Rtl),
            ..ParagraphStyle::default()
        }]
        .into(),
        runs: vec![(2, 0), (2, 1), (6, 2), (3, 3), (2, 2), (5, 4)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: vec![
            Span {
                mark: 1,
                range: TextRange::new(0, 8),
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    paints: Some(border_steps),
                    ..TreatmentSpan::default()
                })),
            },
            Span {
                mark: 2,
                range: TextRange::new(2, 4),
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    offset: Some([Length::px(0.0), Length::px(-8.0)]),
                    ..TreatmentSpan::default()
                })),
            },
        ]
        .into(),
        writing: Some(WritingMode::HorizontalTb),
        next_mark: Some(3),
    };
    let f_frame = Frame::box_frame(220.0, 40.0);
    let Outcome::Ready(f_prop) = composer.compose(
        &ComposeInput::new(Arc::new(f_story.clone()), Arc::new(f_frame.clone())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Drawing (f) Ready");
    };
    let split = f_prop.edit_map.carets_for_offset(10);
    assert!(split.secondary.is_some());
    roundtrip_through_layer_core(&f_story, &f_frame, &f_prop.result, &f_prop.media);

    let mong_story = Story {
        text: Arc::from("ᠮᠣᠩᠭᠣᠯ"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("Multi")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            language: Some(Arc::from("mn-mong")),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![("ᠮᠣᠩᠭᠣᠯ".len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: Some(WritingMode::VerticalLr),
        next_mark: None,
    };
    let mong_out = composer.compose(
        &ComposeInput::new(Arc::new(mong_story), Arc::new(Frame::box_frame(20.0, 120.0))),
        &fonts,
        &mut work,
    );
    assert_eq!(
        mong_out,
        Outcome::Failed(ComposeError::Unsupported(UnsupportedFeature::MongolianScript))
    );
}

fn build_colrv0_font() -> Arc<[u8]> {
    let glyphs = vec![
        SyntheticGlyphSpec {
            ch: '\u{E101}',
            h_adv: 1000,
            v_adv: 1000,
            rect: Some([100, 100, 900, 700]),
        },
        SyntheticGlyphSpec {
            ch: '\u{E102}',
            h_adv: 1000,
            v_adv: 1000,
            rect: Some([300, 200, 700, 600]),
        },
        SyntheticGlyphSpec {
            ch: '\u{1F31F}',
            h_adv: 1000,
            v_adv: 1000,
            rect: None,
        },
    ];
    let mut cpal = Vec::new();
    cpal.extend_from_slice(&0u16.to_be_bytes());
    cpal.extend_from_slice(&1u16.to_be_bytes());
    cpal.extend_from_slice(&1u16.to_be_bytes());
    cpal.extend_from_slice(&1u16.to_be_bytes());
    cpal.extend_from_slice(&14u32.to_be_bytes());
    cpal.extend_from_slice(&0u16.to_be_bytes());
    cpal.extend_from_slice(&[0u8, 200, 255, 255]);

    let mut colr = Vec::new();
    colr.extend_from_slice(&0u16.to_be_bytes());
    colr.extend_from_slice(&1u16.to_be_bytes());
    colr.extend_from_slice(&14u32.to_be_bytes());
    colr.extend_from_slice(&20u32.to_be_bytes());
    colr.extend_from_slice(&2u16.to_be_bytes());
    colr.extend_from_slice(&3u16.to_be_bytes());
    colr.extend_from_slice(&0u16.to_be_bytes());
    colr.extend_from_slice(&2u16.to_be_bytes());
    colr.extend_from_slice(&1u16.to_be_bytes());
    colr.extend_from_slice(&0u16.to_be_bytes());
    colr.extend_from_slice(&2u16.to_be_bytes());
    colr.extend_from_slice(&0xFFFFu16.to_be_bytes());

    build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "ColrEmoji".into(),
            extra_tables: vec![(*b"CPAL", cpal), (*b"COLR", colr)],
            ..Default::default()
        },
        &glyphs,
    )
}

fn build_cbdt_bitmap_emoji_font(emoji: &str) -> Arc<[u8]> {
    build_cbdt_font(emoji, 1, &[0u8, 220, 255, 255].repeat(400))
}

fn build_cbdt_font(emoji: &str, image_format: u16, picture: &[u8]) -> Arc<[u8]> {
    let mut glyphs = build_simple_specs(emoji, 1000);
    glyphs[0].rect = None;
    let w = 20u8;
    let h = 20u8;
    let mut cbdt = Vec::new();
    cbdt.extend_from_slice(&3u16.to_be_bytes());
    cbdt.extend_from_slice(&0u16.to_be_bytes());
    cbdt.push(h);
    cbdt.push(w);
    cbdt.push(0u8);
    cbdt.push(16u8);
    cbdt.push(20u8);
    cbdt.extend_from_slice(picture);
    let data_len = (5 + picture.len()) as u32;

    let mut cblc = Vec::new();
    cblc.extend_from_slice(&3u16.to_be_bytes());
    cblc.extend_from_slice(&0u16.to_be_bytes());
    cblc.extend_from_slice(&1u32.to_be_bytes());
    let index_subtable_array_off = 8u32 + 48u32;
    let subtable_len = 8u32 + 8u32 + 8u32;
    cblc.extend_from_slice(&index_subtable_array_off.to_be_bytes());
    cblc.extend_from_slice(&subtable_len.to_be_bytes());
    cblc.extend_from_slice(&1u32.to_be_bytes());
    cblc.extend_from_slice(&0u32.to_be_bytes());
    cblc.extend_from_slice(&[0u8; 24]);
    cblc.extend_from_slice(&1u16.to_be_bytes());
    cblc.extend_from_slice(&1u16.to_be_bytes());
    cblc.push(20u8);
    cblc.push(20u8);
    cblc.push(32u8);
    cblc.push(1u8);

    cblc.extend_from_slice(&1u16.to_be_bytes());
    cblc.extend_from_slice(&1u16.to_be_bytes());
    cblc.extend_from_slice(&8u32.to_be_bytes());

    cblc.extend_from_slice(&1u16.to_be_bytes());
    cblc.extend_from_slice(&image_format.to_be_bytes());
    cblc.extend_from_slice(&4u32.to_be_bytes());
    cblc.extend_from_slice(&0u32.to_be_bytes());
    cblc.extend_from_slice(&data_len.to_be_bytes());

    build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "BitmapEmoji".into(),
            extra_tables: vec![(*b"CBLC", cblc), (*b"CBDT", cbdt)],
            ..Default::default()
        },
        &glyphs,
    )
}

fn build_small_caps_font() -> Arc<[u8]> {
    let gsub: [u16; 36] = [
        1, 0, 10, 30, 44,
        1, 0x4446, 0x4C54, 8, 4, 0, 0, 0xFFFF, 1, 0,
        1, 0x736D, 0x6370, 8, 0, 1, 0,
        1, 4, 1, 0, 1, 8,
        1, 6, 1,
        2, 1, 1, 1, 0,
    ];
    build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "SmallCaps".into(),
            extra_tables: vec![(*b"GSUB", gsub.iter().flat_map(|v| v.to_be_bytes()).collect())],
            ..Default::default()
        },
        &build_simple_specs("a\u{F101}", 500),
    )
}

fn compose_a_letter_in_each_style(font: Arc<[u8]>, styles: Vec<CharStyle>) -> TextResult {
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(font, 0, Some("only"), FontOrigin::Library, false);
    let mut descriptor = FontDescriptor::new(vec![Arc::from("only")]);
    descriptor.catalog = Some(Arc::from("only"));
    let mut story = Story::plain(&"a".repeat(styles.len()), descriptor, CharStyle::new(0), ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
    story.runs = (0..styles.len() as u64).map(|style| (1, style)).collect();
    story.chars = styles.into();
    let input = ComposeInput::new(Arc::new(story), Arc::new(Frame::point()));
    let Outcome::Ready(laid) = Composer::new().compose(&input, &fonts, &mut Work::default()) else { panic!("the font is there") };
    laid.result
}

#[test]
fn small_caps_beside_normal_letters_keep_to_their_own_words() {
    let normal = CharStyle { size: Some(32.0), ..CharStyle::new(0) };
    let caps = CharStyle { case: Some(TextCase::SmallCaps), ..normal.clone() };
    let result = compose_a_letter_in_each_style(build_small_caps_font(), vec![normal.clone(), caps.clone(), normal, caps]);
    let glyphs: Vec<u32> = result.playback.instances.iter().filter_map(|i| i.glyph).map(|g| g.gid).collect();
    assert_eq!(glyphs, [1, 2, 1, 2]);
}

#[test]
fn letters_of_one_size_keep_their_own_optical_size() {
    let auto = CharStyle { size: Some(32.0), ..CharStyle::new(0) };
    let fixed = CharStyle { optical_size: Some(OpticalSize::FontDefault), ..auto.clone() };
    let result = compose_a_letter_in_each_style(load_kit_bytes("adwaita-sans/AdwaitaSans-Regular.ttf"), vec![auto.clone(), fixed.clone(), auto, fixed]);
    let optical: Vec<f32> = result.clusters.iter().map(|c| {
        let face = &result.faces[c.primary_face.unwrap() as usize];
        face.axes.iter().find(|(tag, _)| tag.0 == *b"opsz").unwrap().1
    }).collect();
    assert_eq!(optical, [24.0, 14.0, 24.0, 14.0]);
}

#[test]
fn a_stand_in_drawn_as_large_as_its_neighbour_keeps_its_own_letter_spacing() {
    let own = CharStyle { size: Some(20.0), tracking: Some(Length::em(1.0)), ..CharStyle::new(0) };
    let stand_in = StandIn { face: 0, size_ratio: 0.5, width_ratio: 1.0, axes: Box::default(), features: Box::default(), synthesis: 0, language: None, case: None };
    let halved = CharStyle { size: Some(40.0), stand_in: Some(Box::new(stand_in)), ..own.clone() };
    let result = compose_a_letter_in_each_style(build_small_caps_font(), vec![own.clone(), halved, own]);
    let starts: Vec<f64> = result.clusters.iter().map(|c| c.origin[0]).collect();
    assert_eq!([starts[1] - starts[0], starts[2] - starts[1]], [30.0, 50.0]);
}

#[test]
fn an_emoji_comes_from_the_chosen_font_only_when_that_draws_all_of_it_in_color() {
    let ink = |family: &str, letters: &str| build_synthetic_ttf(&SyntheticFontOpts { family: family.into(), ..Default::default() }, &build_simple_specs(letters, 500));
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ink("Plain", "A"), 0, Some("plain"), FontOrigin::Library, false);
    fonts.add_font_bytes(ink("Black", "A❤👩😀🚀"), 0, Some("black"), FontOrigin::Library, false);
    fonts.add_font_bytes(build_cbdt_bitmap_emoji_font("❤👩😀🚀"), 0, Some("noto-color-emoji"), FontOrigin::Library, false);
    fonts.add_font_bytes(build_cbdt_bitmap_emoji_font("👩😀🚀"), 0, Some("joinless"), FontOrigin::Library, false);
    fonts.add_font_bytes(build_cbdt_bitmap_emoji_font("😀"), 0, Some("own"), FontOrigin::Library, false);
    let mut composer = Composer::new();
    for (chosen, text, drawn) in [
        ("own", "😀", "own"),
        ("own", "😀\u{FE0F}", "own"),
        ("plain", "😀", "noto-color-emoji"),
        ("black", "😀", "noto-color-emoji"),
        ("black", "❤\u{FE0F}", "noto-color-emoji"),
        ("black", "❤", "black"),
        ("black", "😀\u{FE0E}", "black"),
        ("own", "👩\u{200D}🚀", "noto-color-emoji"),
        ("joinless", "👩", "joinless"),
        ("joinless", "👩\u{200D}🚀", "noto-color-emoji"),
    ] {
        let mut font = FontDescriptor::new(vec![Arc::from(chosen)]);
        font.catalog = Some(Arc::from(chosen));
        let story = Story::plain(text, font, CharStyle { size: Some(20.0), ..CharStyle::new(0) }, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
        let input = ComposeInput::new(Arc::new(story), Arc::new(Frame::point()));
        let Outcome::Ready(laid) = composer.compose(&input, &fonts, &mut Work::default()) else { panic!("{chosen} {text:?}") };
        let face = laid.result.clusters[0].primary_face.unwrap() as usize;
        assert_eq!(laid.result.faces[face].descriptor.catalog.as_deref(), Some(drawn), "{chosen} {text:?}");
    }
}

#[test]
fn letters_a_font_stores_as_png_pictures_are_drawn() {
    let (red, blue) = ([250, 40, 30], [20, 60, 240]);
    let picture = |color: png::ColorType, of: &dyn Fn([u8; 3]) -> Vec<u8>| {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 20, 20);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        if color == png::ColorType::Indexed { encoder.set_palette([red, blue].concat()); }
        encoder.write_header().unwrap().write_image_data(&[of(red).repeat(200), of(blue).repeat(200)].concat()).unwrap();
        [(bytes.len() as u32).to_be_bytes().to_vec(), bytes].concat()
    };
    let gray = |pixel: [u8; 3]| [pixel[0]; 3];
    for (png, wanted) in [
        (picture(png::ColorType::Rgba, &|c| [c.as_slice(), &[128]].concat()), Some([(red, 128), (blue, 128)])),
        (picture(png::ColorType::Rgb, &|c| c.to_vec()), Some([(red, 255), (blue, 255)])),
        (picture(png::ColorType::Indexed, &|c| vec![u8::from(c == blue)]), Some([(red, 255), (blue, 255)])),
        (picture(png::ColorType::Grayscale, &|c| vec![c[0]]), Some([(gray(red), 255), (gray(blue), 255)])),
        ([[0, 0, 0, 9].as_slice(), b"no pixels"].concat(), None),
    ] {
        let mut fonts = MemoryFontSource::new();
        fonts.add_font_bytes(build_cbdt_font("😀", 17, &png), 0, Some("pictures"), FontOrigin::Library, false);
        let mut font = FontDescriptor::new(vec![Arc::from("pictures")]);
        font.catalog = Some(Arc::from("pictures"));
        let story = Story::plain("😀", font, CharStyle { size: Some(40.0), ..CharStyle::new(0) }, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
        let input = ComposeInput::new(Arc::new(story), Arc::new(Frame::point()));
        let Outcome::Ready(laid) = Composer::new().compose(&input, &fonts, &mut Work::default()) else { panic!("the font is there") };
        let drawn = laid.media.first().map(|media| {
            assert_eq!([media.width, media.height], [20, 20]);
            [0, 399].map(|at| { let [r, g, b, a] = media.rgba8.as_chunks::<4>().0[at]; ([r, g, b], a) })
        });
        assert_eq!(drawn, wanted);
        assert_eq!(laid.result.playback.ink.len(), usize::from(wanted.is_some()));
    }
}

#[test]
fn color_colr_bitmap_emoji_flags_icons_and_drawing_g_ordinals() {
    let latin_ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "LatinBase".into(),
            ..Default::default()
        },
        &build_simple_specs("AfiHK\u{F004}", 500),
    );
    let device_ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "PatchedDev".into(),
            ..Default::default()
        },
        &build_simple_specs("A\u{F004}", 600),
    );
    let icon_ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "Symbols Nerd Font".into(),
            ..Default::default()
        },
        &build_simple_specs("\u{E0B0}\u{F004}\u{F0E7}\u{F02A0}", 1000),
    );
    let colr_ttf = build_colrv0_font();
    let bm_ttf = build_cbdt_bitmap_emoji_font("😀");

    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(Arc::clone(&latin_ttf), 0, Some("latin-base"), FontOrigin::Library, false);
    fonts.add_font_bytes(device_ttf, 0, None, FontOrigin::Device, false);
    fonts.add_font_bytes(icon_ttf, 0, Some("symbols-nerd-font"), FontOrigin::Library, false);
    fonts.add_font_bytes(colr_ttf, 0, Some("colr-emoji"), FontOrigin::Library, false);
    fonts.add_font_bytes(bm_ttf, 0, Some("noto-color-emoji"), FontOrigin::Library, false);

    let mut composer = Composer::new();
    let mut work = Work::default();

    let colr_story = Story {
        text: Arc::from("A\u{1F31F}"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("LatinBase")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![("A\u{1F31F}".len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    };
    let Outcome::Ready(colr_prop) = composer.compose(
        &ComposeInput::new(Arc::new(colr_story.clone()), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected COLRv0 Ready");
    };
    assert_eq!(colr_prop.result.playback.instances.len(), 3);
    assert_eq!(colr_prop.result.playback.silhouette.len(), 3);
    roundtrip_through_layer_core(&colr_story, &Frame::point(), &colr_prop.result, &colr_prop.media);

    let g_text = "A😀fi";
    let mut g_story = Story {
        text: Arc::from(g_text),
        fonts: vec![FontDescriptor::new(vec![Arc::from("LatinBase")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(g_text.len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: vec![
            Span {
                mark: 1,
                range: TextRange::new(0, g_text.len() as u64),
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    opacity: Some(0.5),
                    ..TreatmentSpan::default()
                })),
            },
            Span {
                mark: 3,
                range: TextRange::new(1, (g_text.len() - 1) as u64),
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    opacity: Some(0.6),
                    ..TreatmentSpan::default()
                })),
            },
        ]
        .into(),
        writing: None,
        next_mark: Some(4),
    };
    let Outcome::Ready(g_prop) = composer.compose(
        &ComposeInput::new(Arc::new(g_story.clone()), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Drawing (g) bitmap emoji Ready");
    };
    assert_eq!(g_prop.media.len(), 1);
    assert_eq!(g_prop.media[0].width, 20);
    assert_eq!(g_prop.media[0].height, 20);
    assert!(g_prop.result.playback.silhouette.contains(&CoverageRef::Image(3)));
    roundtrip_through_layer_core(&g_story, &Frame::point(), &g_prop.result, &g_prop.media);

    let stroke_steps = Arc::new(StepList::new(vec![
        StepEntry::Paint(PaintEntry::Stroke(Stroke {
            paint: Paint::Color {
                color: RgbColor::BLACK,
                unknown: None,
            },
            width: 2.0,
            cap: Default::default(),
            join: Default::default(),
            miter_limit: Stroke::DEFAULT_MITER_LIMIT,
            profile: None,
            ink_profile: None,
            unknown: None,
        })),
        StepEntry::Contents { unknown: None },
    ]));
    if let SpanBody::Treatment(tr) = &mut g_story.spans[1].body {
        tr.paints = Some(stroke_steps);
    }
    let Outcome::Ready(g_stroked) = composer.compose(
        &ComposeInput::new(Arc::new(g_story.clone()), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Drawing (g) stroked Ready");
    };
    assert!(g_stroked.result.playback.silhouette.contains(&CoverageRef::Image(4)));
    let ResultDraw::Group { children: outer_c, .. } = &g_stroked.result.playback.ink[0] else {
        panic!("expected outer group");
    };
    let ResultDraw::Group { children: inner_c, .. } = &outer_c[1] else {
        panic!("expected inner group");
    };
    let ResultDraw::Shape { coverage: stroke_cov, .. } = &inner_c[0] else {
        panic!("expected stroke shape");
    };
    assert!(stroke_cov.contains(&CoverageRef::Image(4)));
    roundtrip_through_layer_core(&g_story, &Frame::point(), &g_stroked.result, &g_stroked.media);

    let flag_text = "🇭🇰";
    let flag_story = Story {
        text: Arc::from(flag_text),
        fonts: vec![FontDescriptor::new(vec![Arc::from("LatinBase")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(flag_text.len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    };
    let Outcome::Ready(flag_prop) = composer.compose(
        &ComposeInput::new(Arc::new(flag_story.clone()), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected flag Ready");
    };
    assert_eq!(flag_prop.result.clusters.len(), 1);
    assert_eq!(flag_prop.result.clusters[0].source.base, TextRange::new(0, 8));
    assert_eq!(flag_prop.result.playback.instances.len(), 2);
    roundtrip_through_layer_core(&flag_story, &Frame::point(), &flag_prop.result, &flag_prop.media);

    let icon_lib_story = Story {
        text: Arc::from("\u{F004}\u{E0B0}\u{F0E7}\u{F02A0}"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("LatinBase")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![("\u{F004}\u{E0B0}\u{F0E7}\u{F02A0}".len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    };
    let Outcome::Ready(icon_lib) = composer.compose(
        &ComposeInput::new(Arc::new(icon_lib_story), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected library icon Ready");
    };
    assert_eq!(
        icon_lib.result.faces[icon_lib.result.clusters[0].primary_face.unwrap() as usize]
            .descriptor
            .catalog
            .as_deref(),
        Some("symbols-nerd-font")
    );

    let icon_dev_story = Story {
        text: Arc::from("\u{F004}"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("PatchedDev")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![("\u{F004}".len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    };
    let Outcome::Ready(icon_dev) = composer.compose(
        &ComposeInput::new(Arc::new(icon_dev_story), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected device icon Ready");
    };
    assert_eq!(
        icon_dev.result.faces[icon_dev.result.clusters[0].primary_face.unwrap() as usize]
            .descriptor
            .families[0]
            .as_ref(),
        "PatchedDev"
    );

    let mut dup_fonts = MemoryFontSource::new();
    dup_fonts.add_font_bytes(Arc::clone(&latin_ttf), 0, Some("latin-base"), FontOrigin::Library, false);
    dup_fonts.add_font_bytes(Arc::clone(&latin_ttf), 0, None, FontOrigin::Device, false);
    let icon_ttf2 = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "Symbols Nerd Font".into(),
            ..Default::default()
        },
        &build_simple_specs("\u{E0B0}\u{F004}\u{F0E7}\u{F02A0}\u{EC03}", 1000),
    );
    dup_fonts.add_font_bytes(icon_ttf2, 0, Some("symbols-nerd-font"), FontOrigin::Library, false);
    let ec03_story = Story {
        text: Arc::from("\u{EC03}"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("LatinBase")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![("\u{EC03}".len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    };
    let mut ec03_comp = Composer::new();
    let Outcome::Ready(ec03_prop) = ec03_comp.compose(
        &ComposeInput::new(Arc::new(ec03_story), Arc::new(Frame::point())),
        &dup_fonts,
        &mut work,
    ) else {
        panic!("expected EC03 Ready");
    };
    assert_eq!(ec03_prop.result.clusters.len(), 1);
    assert!(!layer_text::fonts::is_nerd_font_icon_pua('\u{EC03}'));
}

fn find_node_binary() -> PathBuf {
    if let Ok(p) = std::env::var("NODE_BIN") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return pb;
        }
    }
    for cand in [
        "/home/babymastodon/.local/share/mise/shims/node",
        "/usr/local/bin/node",
        "/usr/bin/node",
    ] {
        let pb = PathBuf::from(cand);
        if pb.is_file() {
            return pb;
        }
    }
    PathBuf::from("node")
}

#[test]
fn native_and_wasm32_produce_byte_for_byte_identical_results() {
    let native_bytes = wasm_parity_native::build_parity_corpus();
    assert!(!native_bytes.is_empty());

    let base_target = std::env::var("CARGO_TARGET_DIR")
        .unwrap_or_else(|_| "/mnt/localssd/capycanvas6-textlayout-target".to_string());
    let wasm_target = format!("{base_target}-wasm");

    let build_status = Command::new("cargo")
        .args([
            "build",
            "-p",
            "layer-text",
            "--example",
            "wasm_parity",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .env("CARGO_TARGET_DIR", &wasm_target)
        .env("CARGO_BUILD_JOBS", "2")
        .status()
        .expect("cargo build wasm_parity");
    assert!(build_status.success(), "wasm32 build failed");

    let wasm_path = PathBuf::from(&wasm_target)
        .join("wasm32-unknown-unknown/debug/examples/wasm_parity.wasm");
    let node_bin = find_node_binary();
    let js = r#"
const fs = require("fs");
const wasmPath = process.argv[1];
const bytes = fs.readFileSync(wasmPath);
const mod = new WebAssembly.Module(bytes);
const imports = {};
for (const imp of WebAssembly.Module.imports(mod)) {
  if (!imports[imp.module]) imports[imp.module] = {};
  imports[imp.module][imp.name] = () => {
    throw new Error("unexpected import " + imp.module + "." + imp.name);
  };
}
const inst = new WebAssembly.Instance(mod, imports);
const len = inst.exports.run_parity();
const ptr = inst.exports.result_ptr();
const out = Buffer.from(inst.exports.memory.buffer, ptr, len);
process.stdout.write(out);
"#;
    let output = Command::new(&node_bin)
        .args(["-e", js, wasm_path.to_str().unwrap()])
        .output()
        .expect("run node wasm parity");
    assert!(
        output.status.success(),
        "node failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let wasm_bytes = output.stdout;

    if native_bytes != wasm_bytes {
        let first_diff = native_bytes
            .iter()
            .zip(wasm_bytes.iter())
            .position(|(a, b)| a != b);
        panic!(
            "native ({} bytes) != wasm32 ({} bytes), first differing byte: {:?}",
            native_bytes.len(),
            wasm_bytes.len(),
            first_diff
        );
    }
}

#[test]
fn plain_box_hanging_stop_hangs_outside_box_across_and_down() {
    let mut specs = Vec::new();
    for ch in ['彼', 'は', '言', 'っ', 'た'] {
        specs.push(SyntheticGlyphSpec {
            ch,
            h_adv: 1000,
            v_adv: 1000,
            rect: Some([100, 0, 900, 800]),
        });
    }
    specs.push(SyntheticGlyphSpec {
        ch: '、',
        h_adv: 1000,
        v_adv: 1000,
        rect: Some([100, 0, 450, 350]),
    });
    let ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "HangJP".into(),
            include_vmtx: true,
            ..Default::default()
        },
        &specs,
    );
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("hang-jp"), FontOrigin::Library, false);

    let text = "彼は言った、";
    let mut composer = Composer::new();
    let mut work = Work::default();

    for (writing, frame, axis) in [
        (WritingMode::HorizontalTb, Frame::box_frame(100.0, 200.0), 0usize),
        (WritingMode::VerticalRl, Frame::box_frame(200.0, 100.0), 1usize),
    ] {
        let story = Story {
            text: Arc::from(text),
            fonts: vec![FontDescriptor::new(vec![Arc::from("HangJP")])].into(),
            chars: vec![CharStyle {
                face: 0,
                size: Some(20.0),
                language: Some(Arc::from("ja")),
                ..CharStyle::default()
            }]
            .into(),
            paragraphs: vec![ParagraphStyle {
                hanging_stops: Some(HangingStops::WhenNeeded),
                ..ParagraphStyle::default()
            }]
            .into(),
            runs: vec![(text.len() as u64, 0)].into(),
            para_rows: vec![(0, 0)].into(),
            spans: Vec::new().into(),
            writing: Some(writing),
            next_mark: None,
        };
        let Outcome::Ready(prop) = composer.compose(
            &ComposeInput::new(Arc::new(story), Arc::new(frame)),
            &fonts,
            &mut work,
        ) else {
            panic!("expected hanging stop compose Ready for {writing:?}");
        };
        assert_eq!(
            prop.result.fragments.len(),
            1,
            "plain box must hang the stop on one line for {writing:?}"
        );
        assert_eq!(prop.result.clusters.len(), 6);
        let stop_origin = prop.result.clusters[5].origin[axis];
        assert!(
            stop_origin >= 100.0 - 1e-6,
            "stop must hang past the 100 px box edge for {writing:?}, got {stop_origin}"
        );
    }
}

fn instance_x_bounds(res: &TextResult, idx: usize) -> [f64; 2] {
    instance_bounds_along(res, idx, 0)
}

fn instance_bounds_along(res: &TextResult, idx: usize, axis: usize) -> [f64; 2] {
    let inst = &res.playback.instances[idx];
    let outline = &res.playback.outlines[inst.outline as usize];
    let m = inst.transform.0;
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut visit = |p: [f32; 2]| {
        let at = m[axis] * f64::from(p[0]) + m[2 + axis] * f64::from(p[1]) + m[4 + axis];
        min = min.min(at);
        max = max.max(at);
    };
    for contour in outline.contours.iter() {
        visit(contour.start);
        for seg in contour.segments.iter() {
            match *seg {
                layer_core::authored::text::OutlineSegment::Line(p) => visit(p),
                layer_core::authored::text::OutlineSegment::Cubic(c1, c2, p) => {
                    visit(c1);
                    visit(c2);
                    visit(p);
                }
            }
        }
    }
    [min, max]
}

fn build_proportional_punctuation_font() -> Arc<[u8]> {
    let glyph = |ch, rect| SyntheticGlyphSpec { ch, h_adv: 1000, v_adv: 1000, rect: Some(rect) };
    let (opening, closing) = ([600, -100, 900, 200], [100, 400, 400, 700]);
    let centred = [400, 200, 600, 400];
    let glyphs = [
        glyph('、', [100, 450, 350, 700]),
        glyph('「', opening),
        glyph('」', closing),
        glyph('・', centred),
        glyph('漢', [50, -150, 950, 750]),
        glyph('\u{F101}', opening),
        glyph('\u{F102}', closing),
        glyph('！', centred),
    ];
    let vert: [u16; 38] = [
        1, 0, 10, 30, 44,
        1, 0x4446, 0x4C54, 8, 4, 0, 0, 0xFFFF, 1, 0,
        1, 0x7665, 0x7274, 8, 0, 1, 0,
        1, 4, 1, 0, 1, 8,
        1, 6, 4,
        1, 2, 2, 3, 0, 0, 0,
    ];
    let closed: [(u16, i16); 7] = [(1, 0), (2, -500), (3, 0), (4, -250), (6, -500), (7, 0), (8, -250)];
    let mut gpos: Vec<u16> = vec![
        1, 0, 10, 32, 58,
        1, 0x4446, 0x4C54, 8, 4, 0, 0, 0xFFFF, 2, 0, 1,
        2, 0x7061, 0x6C74, 14, 0x7670, 0x616C, 20, 0, 1, 0, 0, 1, 1,
        2, 6, 68,
    ];
    for (placement_and_advance, direction) in [(0x0005, 1), (0x000A, -1)] {
        gpos.extend([1, 0, 1, 8, 2, 36, placement_and_advance, 7]);
        gpos.extend(closed.iter().flat_map(|&(_, start)| [(start * direction) as u16, -500i16 as u16]));
        gpos.extend([1, 7]);
        gpos.extend(closed.iter().map(|&(glyph, _)| glyph));
    }
    let bytes = |words: &[u16]| words.iter().flat_map(|v| v.to_be_bytes()).collect();
    build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "Closing".into(),
            include_vmtx: true,
            extra_tables: vec![(*b"GSUB", bytes(&vert)), (*b"GPOS", bytes(&gpos))],
            ..Default::default()
        },
        &glyphs,
    )
}

#[test]
fn punctuation_stands_in_the_asked_width_also_when_the_font_closes_its_cells() {
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(build_proportional_punctuation_font(), 0, Some("closing"), FontOrigin::Library, false);
    let text = "漢「漢」漢、漢・漢！漢";
    let mut wrong = Vec::new();
    for (writing, orientation, closing, axis) in [
        (WritingMode::HorizontalTb, None, *b"palt", 0),
        (WritingMode::VerticalRl, None, *b"vpal", 1),
        (WritingMode::VerticalRl, Some(GlyphOrientation::Sideways), *b"palt", 1),
    ] {
        for closes in [false, true] {
            for width in [None, Some(PunctuationWidth::Full), Some(PunctuationWidth::Half)] {
                let chars = CharStyle {
                    size: Some(100.0),
                    language: Some("ja".into()),
                    orientation,
                    features: Some(closes.then_some((Tag4(closing), 1)).into_iter().collect()),
                    ..CharStyle::new(0)
                };
                let paragraph = ParagraphStyle { punctuation_width: width, ..ParagraphStyle::default() };
                let story = Story::plain(text, FontDescriptor::new(vec!["Closing".into()]), chars, paragraph, writing).unwrap();
                let Outcome::Ready(set) = Composer::new().compose(&ComposeInput::new(Arc::new(story), Arc::new(Frame::point())), &fonts, &mut Work::default()) else { panic!("laid out") };
                let halved = match width {
                    Some(PunctuationWidth::Full) => false,
                    Some(PunctuationWidth::Half) => true,
                    _ => closes,
                };
                for (at, letter) in text.chars().enumerate().filter(|(_, letter)| *letter != '漢') {
                    let expected = match (letter, if letter == '・' { closes } else { halved }) {
                        ('「', false) => [100.0, 60.0, 90.0],
                        ('」', false) => [100.0, 10.0, 40.0],
                        ('、', false) => [100.0, 10.0, 35.0],
                        (_, false) => [100.0, 40.0, 60.0],
                        ('「' | '」', true) => [50.0, 10.0, 40.0],
                        ('、', true) => [50.0, 10.0, 35.0],
                        (_, true) => [50.0, 15.0, 35.0],
                    };
                    let cluster = &set.result.clusters[at];
                    let [from, to] = instance_bounds_along(&set.result, at, axis).map(|ink| ink - cluster.origin[axis]);
                    let found = [cluster.advance[axis], from, to];
                    if found.iter().zip(expected).any(|(found, expected)| (found - expected).abs() > 0.1) {
                        wrong.push(format!("{letter} {writing:?} {orientation:?} closes {closes} {width:?}: {found:.1?}, not {expected:.1?}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "cell, ink start and ink end:\n{}", wrong.join("\n"));
}

fn instance_mid_x(res: &TextResult, idx: usize) -> f64 {
    let [a, b] = instance_x_bounds(res, idx);
    0.5 * (a + b)
}

#[test]
fn vertical_column_middle_sideways_and_mixed_size_alignments() {
    let jp_specs = [
        SyntheticGlyphSpec { ch: '東', h_adv: 1000, v_adv: 1000, rect: Some([100, 0, 900, 800]) },
        SyntheticGlyphSpec { ch: '京', h_adv: 1000, v_adv: 1000, rect: Some([100, 0, 900, 800]) },
        SyntheticGlyphSpec { ch: 'と', h_adv: 1000, v_adv: 1000, rect: Some([100, 0, 900, 800]) },
        SyntheticGlyphSpec { ch: 'う', h_adv: 1000, v_adv: 1000, rect: Some([100, 0, 900, 800]) },
        SyntheticGlyphSpec { ch: '\u{2022}', h_adv: 500, v_adv: 500, rect: Some([100, 200, 400, 500]) },
    ];
    let jp_ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "VertJP".into(),
            ascent: 880,
            descent: -120,
            include_vmtx: true,
            ..Default::default()
        },
        &jp_specs,
    );
    let lat_specs = [
        SyntheticGlyphSpec { ch: 'V', h_adv: 684, v_adv: 1000, rect: Some([50, 0, 634, 729]) },
        SyntheticGlyphSpec { ch: 'v', h_adv: 592, v_adv: 1000, rect: Some([40, 0, 552, 547]) },
        SyntheticGlyphSpec { ch: 'H', h_adv: 752, v_adv: 1000, rect: Some([60, 0, 692, 729]) },
        SyntheticGlyphSpec { ch: 'i', h_adv: 278, v_adv: 1000, rect: Some([60, 0, 218, 729]) },
        SyntheticGlyphSpec { ch: '2', h_adv: 636, v_adv: 1000, rect: Some([50, 0, 586, 729]) },
        SyntheticGlyphSpec { ch: '4', h_adv: 636, v_adv: 1000, rect: Some([50, 0, 586, 729]) },
    ];
    let lat_ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "DejaVuMetrics".into(),
            ascent: 928,
            descent: -236,
            include_vmtx: false,
            ..Default::default()
        },
        &lat_specs,
    );
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(jp_ttf, 0, Some("vert-jp"), FontOrigin::Library, false);
    fonts.add_font_bytes(lat_ttf, 0, Some("dejavu-metrics"), FontOrigin::Library, false);

    let big = 41.67;
    let small = 20.83;
    let d_asc = 0.928;
    let d_desc = 0.236;
    let mut composer = Composer::new();
    let mut work = Work::default();

    let font_list: Box<[FontDescriptor]> = vec![
        FontDescriptor::new(vec![Arc::from("VertJP")]),
        FontDescriptor::new(vec![Arc::from("DejaVuMetrics")]),
    ]
    .into();

    let compose_one = |composer: &mut Composer, story: Story, frame: Frame| -> layer_text::Proposal {
        let mut wk = Work::default();
        let Outcome::Ready(p) = composer.compose(
            &ComposeInput::new(Arc::new(story), Arc::new(frame)),
            &fonts,
            &mut wk,
        ) else {
            panic!("compose Ready expected");
        };
        *p
    };

    for mixed in [None, Some(layer_core::authored::text::MixedSizeAlign::Baseline)] {
        for frame in [Frame::point(), Frame::box_frame(200.0, 500.0)] {
            let jp_only = Story {
                text: Arc::from("東京"),
                fonts: font_list.clone(),
                chars: vec![CharStyle {
                    face: 0,
                    size: Some(big),
                    language: Some(Arc::from("ja")),
                    ..CharStyle::default()
                }]
                .into(),
                paragraphs: vec![ParagraphStyle {
                    mixed_sizes: mixed,
                    ..ParagraphStyle::default()
                }]
                .into(),
                runs: vec![("東京".len() as u64, 0)].into(),
                para_rows: vec![(0, 0)].into(),
                spans: Vec::new().into(),
                writing: Some(WritingMode::VerticalRl),
                next_mark: None,
            };
            let jp_plus_lat = Story {
                text: Arc::from("東京Hi"),
                fonts: font_list.clone(),
                chars: vec![
                    CharStyle {
                        face: 0,
                        size: Some(big),
                        language: Some(Arc::from("ja")),
                        ..CharStyle::default()
                    },
                    CharStyle {
                        face: 1,
                        size: Some(big),
                        language: Some(Arc::from("en")),
                        ..CharStyle::default()
                    },
                ]
                .into(),
                paragraphs: vec![ParagraphStyle {
                    mixed_sizes: mixed,
                    ..ParagraphStyle::default()
                }]
                .into(),
                runs: vec![("東京".len() as u64, 0), ("Hi".len() as u64, 1)].into(),
                para_rows: vec![(0, 0)].into(),
                spans: Vec::new().into(),
                writing: Some(WritingMode::VerticalRl),
                next_mark: None,
            };
            let p0 = compose_one(&mut composer, jp_only, frame.clone());
            let p1 = compose_one(&mut composer, jp_plus_lat, frame);
            for gi in 0..2 {
                let dx = (instance_mid_x(&p1.result, gi) - instance_mid_x(&p0.result, gi)).abs();
                assert!(dx < 0.01, "typing Latin into Japanese moved JP glyph {gi} by {dx} px (mixed={mixed:?})");
            }
        }
    }

    for mixed in [
        None,
        Some(layer_core::authored::text::MixedSizeAlign::Center),
        Some(layer_core::authored::text::MixedSizeAlign::Baseline),
    ] {
        let s = Story {
            text: Arc::from("東V"),
            fonts: font_list.clone(),
            chars: vec![
                CharStyle {
                    face: 0,
                    size: Some(big),
                    language: Some(Arc::from("ja")),
                    ..CharStyle::default()
                },
                CharStyle {
                    face: 1,
                    size: Some(big),
                    language: Some(Arc::from("en")),
                    ..CharStyle::default()
                },
            ]
            .into(),
            paragraphs: vec![ParagraphStyle {
                mixed_sizes: mixed,
                ..ParagraphStyle::default()
            }]
            .into(),
            runs: vec![("東".len() as u64, 0), (1, 1)].into(),
            para_rows: vec![(0, 0)].into(),
            spans: Vec::new().into(),
            writing: Some(WritingMode::VerticalRl),
            next_mark: None,
        };
        let prop = compose_one(&mut composer, s, Frame::point());
        let jp_mid = instance_mid_x(&prop.result, 0);
        let v_base_x = prop.result.playback.instances[1].transform.0[4];
        let v_band_mid = 0.5 * ((v_base_x + d_asc * big) + (v_base_x - d_desc * big));
        assert!(
            (jp_mid - v_band_mid).abs() < 0.01,
            "same-size upright ({jp_mid}) and sideways ({v_band_mid}) band middles must match (mixed={mixed:?})"
        );
        assert!(jp_mid.abs() < 0.01 && v_band_mid.abs() < 0.01);
        let anchor_v_ink_mid = 170.0 + instance_mid_x(&prop.result, 1);
        assert!(
            (anchor_v_ink_mid - 170.0).abs() <= 1.0,
            "sideways V at anchor 170 sits at {anchor_v_ink_mid}, expected 170 ± 1"
        );
    }

    use layer_core::authored::text::MixedSizeAlign;
    let make_two_size_upright = |align: MixedSizeAlign| Story {
        text: Arc::from("東京"),
        fonts: font_list.clone(),
        chars: vec![
            CharStyle { face: 0, size: Some(big), language: Some(Arc::from("ja")), ..CharStyle::default() },
            CharStyle { face: 0, size: Some(small), language: Some(Arc::from("ja")), ..CharStyle::default() },
        ]
        .into(),
        paragraphs: vec![ParagraphStyle { mixed_sizes: Some(align), ..ParagraphStyle::default() }].into(),
        runs: vec![("東".len() as u64, 0), ("京".len() as u64, 1)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: Some(WritingMode::VerticalRl),
        next_mark: None,
    };
    let make_two_size_sideways = |align: MixedSizeAlign| Story {
        text: Arc::from("Vv"),
        fonts: font_list.clone(),
        chars: vec![
            CharStyle { face: 1, size: Some(big), language: Some(Arc::from("en")), ..CharStyle::default() },
            CharStyle { face: 1, size: Some(small), language: Some(Arc::from("en")), ..CharStyle::default() },
        ]
        .into(),
        paragraphs: vec![ParagraphStyle { mixed_sizes: Some(align), ..ParagraphStyle::default() }].into(),
        runs: vec![(1, 0), (1, 1)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: Some(WritingMode::VerticalRl),
        next_mark: None,
    };

    for align in [
        MixedSizeAlign::Center,
        MixedSizeAlign::Baseline,
        MixedSizeAlign::Top,
        MixedSizeAlign::Bottom,
    ] {
        let up = compose_one(&mut composer, make_two_size_upright(align), Frame::point());
        let sw = compose_one(&mut composer, make_two_size_sideways(align), Frame::point());
        let big_up_mid = instance_mid_x(&up.result, 0);
        let small_up_mid = instance_mid_x(&up.result, 1);
        let big_sw_base = sw.result.playback.instances[0].transform.0[4];
        let small_sw_base = sw.result.playback.instances[1].transform.0[4];
        let big_sw_top = big_sw_base + d_asc * big;
        let big_sw_bot = big_sw_base - d_desc * big;
        let small_sw_top = small_sw_base + d_asc * small;
        let small_sw_bot = small_sw_base - d_desc * small;
        let big_sw_mid: f64 = 0.5 * (big_sw_top + big_sw_bot);
        let small_sw_mid: f64 = 0.5 * (small_sw_top + small_sw_bot);

        assert!(big_up_mid.abs() < 0.01);
        assert!(big_sw_mid.abs() < 0.01);

        match align {
            MixedSizeAlign::Center => {
                assert!(small_up_mid.abs() < 0.01, "Center keeps small upright on middle");
                assert!(small_sw_mid.abs() < 0.01, "Center keeps small sideways on middle");
            }
            MixedSizeAlign::Baseline => {
                assert!(small_up_mid.abs() < 0.01, "Baseline keeps small upright on middle");
                assert!(
                    (big_sw_base - small_sw_base).abs() < 0.01,
                    "Baseline aligns sideways letters to the largest sideways baseline"
                );
            }
            MixedSizeAlign::Top => {
                let expected_shift = 0.5 * (big - small);
                assert!(
                    (small_up_mid - expected_shift).abs() < 0.05,
                    "Top moves 20.83 beside 41.67 right by {expected_shift}, got {small_up_mid}"
                );
                assert!(
                    (small_sw_top - big_sw_top).abs() < 0.01,
                    "Top aligns sideways right edges: {small_sw_top} vs {big_sw_top}"
                );
            }
            MixedSizeAlign::Bottom => {
                let expected_shift = -0.5 * (big - small);
                assert!(
                    (small_up_mid - expected_shift).abs() < 0.05,
                    "Bottom moves 20.83 beside 41.67 left by {expected_shift}, got {small_up_mid}"
                );
                assert!(
                    (small_sw_bot - big_sw_bot).abs() < 0.01,
                    "Bottom aligns sideways left edges: {small_sw_bot} vs {big_sw_bot}"
                );
            }
        }
    }

    let rich = Story {
        text: Arc::from("東V24"),
        fonts: font_list.clone(),
        chars: vec![
            CharStyle {
                face: 0,
                size: Some(big),
                language: Some(Arc::from("ja")),
                decoration: Some(1 | 4),
                emphasis: Some(Emphasis {
                    kind: EmphasisKind::Dot,
                    side: EmphasisSide::Auto,
                }),
                ..CharStyle::default()
            },
            CharStyle {
                face: 1,
                size: Some(big),
                language: Some(Arc::from("en")),
                decoration: Some(1 | 4),
                ..CharStyle::default()
            },
        ]
        .into(),
        paragraphs: vec![ParagraphStyle {
            upright_numbers: Some((2, false)),
            ..ParagraphStyle::default()
        }]
        .into(),
        runs: vec![("東".len() as u64, 0), ("V24".len() as u64, 1)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: vec![Span {
            mark: 1,
            range: TextRange::new(0, "東".len() as u64),
            body: SpanBody::Reading(ReadingSpan {
                pairs: vec![ReadingPair {
                    base_len: "東".len() as u64,
                    text: Arc::from("とう"),
                }]
                .into(),
                layout: Some(ReadingLayout::Apart),
                style: None,
                side: None,
                overhang: Some(ReadingOverhang::None),
            }),
        }]
        .into(),
        writing: Some(WritingMode::VerticalRl),
        next_mark: Some(2),
    };
    let rich_prop = compose_one(&mut composer, rich, Frame::point());
    let frag = &rich_prop.result.fragments[0];
    assert!(
        (frag.ascent - frag.descent).abs() < 0.01,
        "vertical column fragment band must be symmetric: ascent={} descent={}",
        frag.ascent,
        frag.descent
    );
    let caret = rich_prop.edit_map.caret_at(layer_text::CaretPos::downstream(0));
    assert!((caret.ascent_vec[0] + caret.descent_vec[0]).abs() < 0.01);

    let path_geo = Arc::new(
        layer_core::authored::vector::PathGeometry::new(vec![
            layer_core::authored::vector::Subpath::new(
                &[
                    layer_core::authored::vector::Anchor::corner([170.0, 40.0]),
                    layer_core::authored::vector::Anchor::corner([170.0, 400.0]),
                ],
                false,
            ),
        ])
        .unwrap(),
    );
    let path_story = Story {
        text: Arc::from("東V"),
        fonts: font_list,
        chars: vec![
            CharStyle { face: 0, size: Some(big), language: Some(Arc::from("ja")), ..CharStyle::default() },
            CharStyle { face: 1, size: Some(big), language: Some(Arc::from("en")), ..CharStyle::default() },
        ]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![("東".len() as u64, 0), (1, 1)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: Some(WritingMode::VerticalRl),
        next_mark: None,
    };
    let Outcome::Ready(path_prop) = composer.compose(
        &ComposeInput::new(Arc::new(path_story), Arc::new(Frame::path(path_geo))),
        &fonts,
        &mut work,
    ) else {
        panic!("expected vertical path Ready");
    };
    let p_jp_mid = instance_mid_x(&path_prop.result, 0);
    let p_v_base = path_prop.result.playback.instances[1].transform.0[4];
    let p_v_band_mid = 0.5 * ((p_v_base + d_asc * big) + (p_v_base - d_desc * big));
    assert!((p_jp_mid - 170.0).abs() < 0.1, "vertical path upright centered at 170, got {p_jp_mid}");
    assert!((p_v_band_mid - 170.0).abs() < 0.1, "vertical path sideways centered at 170, got {p_v_band_mid}");
}

#[test]
fn explicit_default_16px_reading_style_uses_16px_em_room_and_overhang() {
    let mut specs = Vec::new();
    for ch in ['あ', '東', '台', 'と', 'う', 'き', 'ㄊ', 'ㄞ', 'ˊ'] {
        specs.push(SyntheticGlyphSpec {
            ch,
            h_adv: 1000,
            v_adv: 1000,
            rect: Some([100, 0, 900, 800]),
        });
    }
    let ttf = build_synthetic_ttf(
        &SyntheticFontOpts {
            family: "Ruby16".into(),
            include_vmtx: true,
            ..Default::default()
        },
        &specs,
    );
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("ruby16"), FontOrigin::Library, false);

    let make_story = |text: &str, range: TextRange, pair_text: &str, layout: ReadingLayout, explicit_size: Option<f64>| {
        Story {
            text: Arc::from(text),
            fonts: vec![FontDescriptor::new(vec![Arc::from("Ruby16")])].into(),
            chars: vec![
                CharStyle { face: 0, size: Some(20.0), language: Some(Arc::from("ja")), ..CharStyle::default() },
                CharStyle { face: 0, size: explicit_size, language: Some(Arc::from("ja")), ..CharStyle::default() },
            ].into(),
            paragraphs: vec![ParagraphStyle::default()].into(),
            runs: vec![(text.len() as u64, 0)].into(),
            para_rows: vec![(0, 0)].into(),
            spans: vec![Span {
                mark: 1,
                range,
                body: SpanBody::Reading(ReadingSpan {
                    pairs: Box::from([ReadingPair { base_len: range.len, text: Arc::from(pair_text) }]),
                    layout: Some(layout),
                    style: Some(1),
                    side: None,
                    overhang: None,
                }),
            }].into(),
            writing: Some(WritingMode::HorizontalTb),
            next_mark: Some(2),
        }
    };

    let mut composer = Composer::new();
    let mut work = Work::default();
    let compose = |composer: &mut Composer, work: &mut Work<'_>, story: Story| {
        let Outcome::Ready(prop) = composer.compose(&ComposeInput::new(Arc::new(story), Arc::new(Frame::point())), &fonts, work) else {
            panic!("expected Ready");
        };
        prop.result
    };

    let zh_omitted = compose(&mut composer, &mut work, make_story("台あ", TextRange::new(0, 3), "ㄊㄞˊ", ReadingLayout::Zhuyin, None));
    let zh_explicit = compose(&mut composer, &mut work, make_story("台あ", TextRange::new(0, 3), "ㄊㄞˊ", ReadingLayout::Zhuyin, Some(16.0)));
    assert_eq!(zh_omitted, zh_explicit, "omitted S3 size on Zhuyin reading must match explicit 16 px");
    let base_a = zh_omitted.clusters.iter().find(|c| c.source.aux.is_none() && c.source.base.start == 3).unwrap();
    assert!((base_a.origin[0] - (20.0 + 16.0 * 5.0 / 3.0)).abs() < 0.1, "Zhuyin reserved room must be 20 + 16*5/3 = 46.67 px, got {}", base_a.origin[0]);
    let zh_aux: Vec<_> = zh_omitted.clusters.iter().filter(|c| c.source.aux.is_some()).collect();
    assert!(zh_aux.len() >= 2);
    let pitch = (zh_aux[1].origin[1] - zh_aux[0].origin[1]).abs();
    assert!((pitch - 16.0).abs() < 0.1, "Zhuyin stack step must be 16 px, got {pitch}");

    let ap_omitted = compose(&mut composer, &mut work, make_story("あ東あ", TextRange::new(3, 3), "とうき", ReadingLayout::Apart, None));
    let ap_explicit = compose(&mut composer, &mut work, make_story("あ東あ", TextRange::new(3, 3), "とうき", ReadingLayout::Apart, Some(16.0)));
    assert_eq!(ap_omitted, ap_explicit, "omitted S3 size on Apart reading must match explicit 16 px");
    let ap_a2 = ap_omitted.clusters.iter().find(|c| c.source.aux.is_none() && c.source.base.start == 6).unwrap();
    assert!((ap_a2.origin[0] - 52.0).abs() < 0.1, "Apart overhang at 16 px borrows 8 px per side (20 + 32 = 52 px), got {}", ap_a2.origin[0]);
}

#[test]
fn zhuyin_clreq_size_tones_room_and_vertical_layout_table() {
    use layer_core::authored::Affine64;
    use layer_core::authored::text::{
        BalloonBody, BalloonBodyKind, Operand, OutlineSegment, Padding, ReadingSide, Region,
        TextOutline,
    };
    use layer_core::authored::vector::FillRule;

    let mut specs = Vec::new();
    for ch in ['一', '台', '灣', '轉', '的', 'ㄧ', 'ㄊ', 'ㄞ', 'ㄨ', 'ㄢ', 'ㄓ', 'ㄉ', 'ㄜ', '\u{2022}'] {
        specs.push(SyntheticGlyphSpec { ch, h_adv: 1000, v_adv: 1000, rect: Some([100, 0, 900, 800]) });
    }
    for ch in ['ˊ', 'ˇ', 'ˋ'] {
        specs.push(SyntheticGlyphSpec { ch, h_adv: 500, v_adv: 1000, rect: Some([100, 500, 500, 800]) });
    }
    specs.push(SyntheticGlyphSpec { ch: '˙', h_adv: 500, v_adv: 1000, rect: Some([150, 620, 350, 800]) });
    let ttf = build_synthetic_ttf(
        &SyntheticFontOpts { family: "ZhCLREQ".into(), include_vmtx: true, ..Default::default() },
        &specs,
    );
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("zhclreq"), FontOrigin::Library, false);

    let mut composer = Composer::new();
    let mut work = Work::default();
    let compose = |composer: &mut Composer, work: &mut Work<'_>, story: Story, frame: Frame| {
        let input = ComposeInput::new(Arc::new(story), Arc::new(frame));
        let Outcome::Ready(prop) = composer.compose(&input, &fonts, work) else { panic!("expected Ready"); };
        prop.result
    };
    let make_story = |text: &str, writing: WritingMode, base: CharStyle, read_size: Option<f64>, leading: Option<f64>, spans: Vec<Span>| {
        let mut chars = vec![CharStyle { leading: leading.map(Length::px), ..base }];
        if let Some(rs) = read_size {
            chars.push(CharStyle { face: 0, size: Some(rs), language: Some(Arc::from("zh-hant-tw")), ..CharStyle::default() });
        }
        let para_count = text.split('\n').count();
        Story {
            text: Arc::from(text),
            fonts: vec![FontDescriptor::new(vec![Arc::from("ZhCLREQ")])].into(),
            chars: chars.into(),
            paragraphs: vec![ParagraphStyle::default()].into(),
            runs: vec![(text.len() as u64, 0)].into(),
            para_rows: vec![(0, 0); para_count].into(),
            spans: spans.into(),
            writing: Some(writing),
            next_mark: Some(10),
        }
    };
    let zh_span = |mark: u64, start: u64, pairs: &[(&str, u64)], style: Option<u64>, side: Option<ReadingSide>| Span {
        mark,
        range: TextRange::new(start, pairs.iter().map(|(_, l)| *l).sum()),
        body: SpanBody::Reading(ReadingSpan {
            pairs: pairs.iter().map(|&(t, l)| ReadingPair { base_len: l, text: Arc::from(t) }).collect(),
            layout: Some(ReadingLayout::Zhuyin),
            style,
            side,
            overhang: None,
        }),
    };
    let inst_box = |outline: &TextOutline, m: Affine64| -> [f64; 4] {
        let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        let mut add = |p: [f32; 2]| {
            let (px, py) = (f64::from(p[0]), f64::from(p[1]));
            let (x, y) = (m.0[0] * px + m.0[2] * py + m.0[4], m.0[1] * px + m.0[3] * py + m.0[5]);
            x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y);
        };
        for c in outline.contours.iter() {
            add(c.start);
            for s in c.segments.iter() {
                match *s {
                    OutlineSegment::Line(p) => add(p),
                    OutlineSegment::Cubic(a, b, c) => { add(a); add(b); add(c); }
                }
            }
        }
        [x0, y0, x1, y1]
    };
    let boxes_overlap = |a: [f64; 4], b: [f64; 4]| {
        a[0] + 1e-4 < b[2] && b[0] + 1e-4 < a[2] && a[1] + 1e-4 < b[3] && b[1] + 1e-4 < a[3]
    };

    let base_plain = CharStyle { face: 0, size: Some(20.0), language: Some(Arc::from("zh-hant-tw")), ..CharStyle::default() };

    for &(wm, own_size, expected_em) in &[
        (WritingMode::HorizontalTb, None, 6.0),
        (WritingMode::HorizontalTb, Some(12.0), 12.0),
        (WritingMode::VerticalRl, None, 6.0),
        (WritingMode::VerticalRl, Some(12.0), 12.0),
        (WritingMode::VerticalLr, None, 6.0),
        (WritingMode::VerticalLr, Some(12.0), 12.0),
    ] {
        let room_w = expected_em * (5.0 / 3.0);
        let neutral_h = expected_em * (2.0 / 9.0);
        let style_idx = own_size.map(|_| 1);
        let pairs_row = [("ㄧ", 3), ("ㄊㄞˊ", 3), ("ㄓㄨㄢˇ", 3), ("˙ㄉㄜ", 3)];
        let res = compose(
            &mut composer,
            &mut work,
            make_story(
                "一台轉的\n一台轉的",
                wm,
                base_plain.clone(),
                own_size,
                Some(20.0),
                vec![
                    zh_span(1, 0, &pairs_row, style_idx, Some(ReadingSide::Under)),
                    zh_span(2, 13, &pairs_row, style_idx, None),
                ],
            ),
            Frame::point(),
        );
        let aux_boxes: Vec<(usize, u64, [f64; 4])> = res.playback.instances.iter().enumerate().filter_map(|(i, inst)| {
            let cl_idx = inst.cluster? as usize;
            let cl = &res.clusters[cl_idx];
            cl.source.aux.map(|_| (i, cl.source.base.start, inst_box(&res.playback.outlines[inst.outline as usize], inst.transform)))
        }).collect();
        assert_eq!(aux_boxes.len(), 22, "{wm:?} own={own_size:?}: 11 Zhuyin glyphs per row x 2 rows");
        for i in 0..aux_boxes.len() {
            for j in (i + 1)..aux_boxes.len() {
                assert!(!boxes_overlap(aux_boxes[i].2, aux_boxes[j].2),
                    "{wm:?} own={own_size:?}: Zhuyin glyphs {i} ({:?}) and {j} ({:?}) overlap", aux_boxes[i].2, aux_boxes[j].2);
            }
        }
        let base_clusters: Vec<_> = res.clusters.iter().filter(|c| c.source.aux.is_none() && c.source.base.len == 3).collect();
        for b in &base_clusters {
            let b_start = b.source.base.start;
            let cl_ids: Vec<usize> = res.clusters.iter().enumerate()
                .filter(|(_, c)| c.source.aux.is_some() && c.source.base.start == b_start)
                .map(|(idx, _)| idx)
                .collect();
            let main_cls: Vec<_> = cl_ids.iter().map(|&idx| &res.clusters[idx]).filter(|c| c.advance[1] > 0.0).collect();
            let stack_top = main_cls.first().unwrap().origin[1];
            let stack_bot = main_cls.last().unwrap().origin[1] + main_cls.last().unwrap().advance[1];
            let expected_mid = if wm == WritingMode::HorizontalTb {
                let frag = &res.fragments[b.fragment as usize];
                (b.origin[1] - frag.ascent + b.origin[1] + frag.descent) * 0.5
            } else {
                b.origin[1] + b.advance[1] * 0.5
            };
            assert!(((stack_top + stack_bot) * 0.5 - expected_mid).abs() < 1e-4,
                "{wm:?} own={own_size:?} byte {b_start}: stack mid {} != base mid {expected_mid}", (stack_top + stack_bot) * 0.5);

            let room_x0 = if wm == WritingMode::HorizontalTb {
                b.origin[0] + b.advance[0] - room_w
            } else {
                b.origin[0] + 10.0
            };
            let room_x1 = room_x0 + room_w;
            for &ci in &cl_ids {
                let inst = res.playback.instances.iter().find(|ins| ins.cluster == Some(ci as u64)).unwrap();
                let ib = inst_box(&res.playback.outlines[inst.outline as usize], inst.transform);
                assert!(ib[0] >= room_x0 - 1e-4 && ib[2] <= room_x1 + 1e-4,
                    "{wm:?} own={own_size:?} byte {b_start}: glyph box {ib:?} left room [{room_x0}, {room_x1}]");
                let cl = &res.clusters[ci];
                if cl.advance[1] == 0.0 {
                    let last_sym = main_cls.last().unwrap();
                    assert!(ib[0] >= room_x0 + expected_em - 1e-4, "side tone must stand outside right edge of last symbol");
                    assert!(((ib[1] + ib[3]) * 0.5 - last_sym.origin[1]).abs() < 1e-4,
                        "half of side tone must sit above top of last symbol: box={ib:?} top={}", last_sym.origin[1]);
                } else if (cl.advance[1] - neutral_h).abs() < 1e-4 {
                    assert!(((ib[2] - ib[0]) - 0.2 * expected_em).abs() < 1e-4, "light tone keeps its full width");
                    assert!(((ib[1] + ib[3]) * 0.5 - (cl.origin[1] + neutral_h * 0.5)).abs() < 1e-4, "light tone centered in 1/15 band");
                }
            }
        }
    }

    let decorated = CharStyle {
        decoration: Some(1),
        underline_side: Some(UnderlineSide::Right),
        emphasis: Some(Emphasis { kind: EmphasisKind::Dot, side: EmphasisSide::Auto }),
        ..base_plain.clone()
    };
    let dec_res = compose(&mut composer, &mut work, make_story(
        "台", WritingMode::VerticalRl, decorated, None, None,
        vec![zh_span(1, 0, &[("ㄊㄞˊ", 3)], None, None)],
    ), Frame::point());
    let dec_base = dec_res.clusters.iter().find(|c| c.source.aux.is_none()).unwrap();
    let dec_aux = dec_res.clusters.iter().find(|c| c.source.aux.is_some()).unwrap();
    assert!((dec_aux.origin[0] - (dec_base.origin[0] + 10.0 + 1.2 + 6.0 + 3.0)).abs() < 1e-6, "Zhuyin stands right of underline (1.2) and emphasis (6.0), got {}", dec_aux.origin[0]);

    let ul_only = CharStyle { decoration: Some(1), underline_side: Some(UnderlineSide::Right), ..base_plain.clone() };
    let ul_res = compose(&mut composer, &mut work, make_story(
        "台", WritingMode::VerticalRl, ul_only, None, None,
        vec![zh_span(1, 0, &[("ㄊㄞˊ", 3)], None, None)],
    ), Frame::point());
    let ul_base = ul_res.clusters.iter().find(|c| c.source.aux.is_none()).unwrap();
    let ul_aux = ul_res.clusters.iter().find(|c| c.source.aux.is_some()).unwrap();
    assert!((ul_aux.origin[0] - (ul_base.origin[0] + 10.0 + 1.2 + 3.0)).abs() < 1e-6, "Zhuyin alone preserves right underline lane");

    let two_cols_rl = compose(&mut composer, &mut work, make_story(
        "台\n台", WritingMode::VerticalRl, base_plain.clone(), None, Some(24.0),
        vec![zh_span(1, 0, &[("ㄊㄞˊ", 3)], None, None), zh_span(2, 4, &[("ㄊㄞˊ", 3)], None, None)],
    ), Frame::box_frame(160.0, 60.0));
    let rl_frags: Vec<_> = two_cols_rl.fragments.iter().filter(|f| f.source.aux.is_none()).collect();
    assert_eq!(rl_frags.len(), 2);
    assert!((rl_frags[0].origin[0] - (160.0 - 10.0 - 10.0)).abs() < 1e-6, "VerticalRl first col reserves 0.5 em Zhuyin room: {:?}", rl_frags[0].origin);
    assert!(((rl_frags[0].origin[0] - rl_frags[1].origin[0]) - (10.0 + 10.0 + 10.0)).abs() < 1e-6, "VerticalRl col step clears Zhuyin room");

    let two_cols_lr = compose(&mut composer, &mut work, make_story(
        "台\n台", WritingMode::VerticalLr, base_plain.clone(), None, Some(24.0),
        vec![zh_span(1, 0, &[("ㄊㄞˊ", 3)], None, None), zh_span(2, 4, &[("ㄊㄞˊ", 3)], None, None)],
    ), Frame::box_frame(160.0, 60.0));
    let lr_frags: Vec<_> = two_cols_lr.fragments.iter().filter(|f| f.source.aux.is_none()).collect();
    assert_eq!(lr_frags.len(), 2);
    assert!((lr_frags[0].origin[0] - 10.0).abs() < 1e-6);
    assert!(((lr_frags[1].origin[0] - lr_frags[0].origin[0]) - (10.0 + 10.0 + 10.0)).abs() < 1e-6, "VerticalLr col step clears col 0 Zhuyin room");
    let lr_tight_miss = compose(&mut composer, &mut work, make_story(
        "台\n台", WritingMode::VerticalLr, base_plain.clone(), None, Some(24.0),
        vec![zh_span(1, 0, &[("ㄊㄞˊ", 3)], None, None), zh_span(2, 4, &[("ㄊㄞˊ", 3)], None, None)],
    ), Frame::box_frame(58.0, 60.0));
    assert_eq!(lr_tight_miss.fragments.iter().filter(|f| f.source.aux.is_none()).count(), 1, "VerticalLr last column respects right Zhuyin room");
    let lr_tight_fit = compose(&mut composer, &mut work, make_story(
        "台\n台", WritingMode::VerticalLr, base_plain.clone(), None, Some(24.0),
        vec![zh_span(1, 0, &[("ㄊㄞˊ", 3)], None, None), zh_span(2, 4, &[("ㄊㄞˊ", 3)], None, None)],
    ), Frame::box_frame(61.0, 60.0));
    assert_eq!(lr_tight_fit.fragments.iter().filter(|f| f.source.aux.is_none()).count(), 2, "VerticalLr last column fits with 61px >= 60px");

    let mixed_line = compose(&mut composer, &mut work, make_story(
        "一台灣", WritingMode::VerticalRl, base_plain.clone(), None, None,
        vec![zh_span(1, 3, &[("ㄊㄞˊ", 3)], None, None)],
    ), Frame::box_frame(160.0, 100.0));
    let ml_frag = mixed_line.fragments.iter().find(|f| f.source.aux.is_none()).unwrap();
    assert!((ml_frag.origin[0] - (160.0 - 10.0 - 10.0)).abs() < 1e-6, "mixed column where only middle letter has Zhuyin still reserves room");
    let ml_aux: Vec<_> = mixed_line.clusters.iter().filter(|c| c.source.aux.is_some()).collect();
    assert_eq!(ml_aux.len(), 3);
    assert!((ml_aux[0].origin[1] - 24.0).abs() < 1e-6 && (ml_aux[1].origin[1] - 30.0).abs() < 1e-6, "Zhuyin centered on middle letter 台 (y=20..40)");

    let (cx, cy, rx, ry, pad) = (100.0, 130.0, 100.0, 130.0, 10.0);
    let oval = Arc::new(BalloonBody { key: 1, frame: [0.0, 0.0, 200.0, 260.0], rotation: 0.0, pin: [cx, cy], scale: 1.0, kind: BalloonBodyKind::Ellipse }.outline().unwrap().0);
    let balloon_frame = Frame::area(vec![Region {
        operands: vec![Operand::Owned { geometry: oval, rule: FillRule::NonZero, transform: Affine64::default() }].into(),
        padding: Padding::Disk(pad),
    }]);
    for wm in [WritingMode::VerticalRl, WritingMode::VerticalLr] {
        let b_res = compose(&mut composer, &mut work, make_story(
            "一台\n灣轉", wm, base_plain.clone(), None, Some(24.0),
            vec![zh_span(1, 3, &[("ㄊㄞˊ", 3)], None, None), zh_span(2, 7, &[("ㄨㄢ", 3), ("ㄓㄨㄢˇ", 3)], None, None)],
        ), balloon_frame.clone());
        let b_base: Vec<_> = b_res.fragments.iter().filter(|f| f.source.aux.is_none()).collect();
        assert_eq!(b_base.len(), 2, "{wm:?} balloon places both columns");
        for inst in b_res.playback.instances.iter() {
            if inst.cluster.is_some_and(|ci| b_res.clusters[ci as usize].source.aux.is_some()) {
                let ib = inst_box(&b_res.playback.outlines[inst.outline as usize], inst.transform);
                for [x, y] in [[ib[0], ib[1]], [ib[2], ib[1]], [ib[0], ib[3]], [ib[2], ib[3]]] {
                    let nx = (x - cx) / (rx - pad + 1.5);
                    let ny = (y - cy) / (ry - pad + 1.5);
                    assert!(nx * nx + ny * ny <= 1.0, "{wm:?} balloon Zhuyin corner ({x:.2}, {y:.2}) poked outside inset oval");
                }
            }
        }
    }
}

#[test]
fn readings_apart_together_wrap_long_overhang_emphasis_and_overflow() {
    use layer_core::authored::text::ReadingOverhang;

    let mut specs = Vec::new();
    for ch in ['あ', '東', '京', '今', '日', 'と', 'う', 'き', 'ょ', 'お', 'な', '\u{2022}'] {
        specs.push(SyntheticGlyphSpec { ch, h_adv: 1000, v_adv: 1000, rect: Some([100, 0, 900, 800]) });
    }
    let ttf = build_synthetic_ttf(
        &SyntheticFontOpts { family: "RubyE".into(), include_vmtx: true, ..Default::default() },
        &specs,
    );
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("rubye"), FontOrigin::Library, false);

    let mut composer = Composer::new();
    let mut work = Work::default();
    let compose = |composer: &mut Composer, work: &mut Work<'_>, story: Story, frame: Frame| {
        let Outcome::Ready(prop) = composer.compose(&ComposeInput::new(Arc::new(story), Arc::new(frame)), &fonts, work) else {
            panic!("expected Ready");
        };
        prop.result
    };
    let make_story = |text: &str, base: CharStyle, pairs: &[(&str, u64)], range: TextRange, layout: ReadingLayout, overhang: Option<ReadingOverhang>| Story {
        text: Arc::from(text),
        fonts: vec![FontDescriptor::new(vec![Arc::from("RubyE")])].into(),
        chars: vec![base].into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(text.len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: vec![Span {
            mark: 1,
            range,
            body: SpanBody::Reading(ReadingSpan {
                pairs: pairs.iter().map(|&(t, l)| ReadingPair { base_len: l, text: Arc::from(t) }).collect(),
                layout: Some(layout),
                style: None,
                side: None,
                overhang,
            }),
        }].into(),
        writing: Some(WritingMode::HorizontalTb),
        next_mark: Some(2),
    };
    let base = CharStyle { face: 0, size: Some(20.0), language: Some(Arc::from("ja")), ..CharStyle::default() };

    let apart_wrap = compose(
        &mut composer,
        &mut work,
        make_story("あ東京", base.clone(), &[("とう", 3), ("きょう", 3)], TextRange::new(3, 6), ReadingLayout::Apart, None),
        Frame::box_frame(50.0, 120.0),
    );
    let apart_base_frags: Vec<_> = apart_wrap.fragments.iter().filter(|f| f.source.aux.is_none()).collect();
    let apart_aux_frags: Vec<_> = apart_wrap.fragments.iter().filter(|f| f.source.aux.is_some()).collect();
    assert_eq!(apart_base_frags.len(), 2);
    assert_eq!(apart_aux_frags.len(), 2);
    assert!(apart_aux_frags[1].origin[1] > apart_aux_frags[0].origin[1] + 10.0);

    let together_line = compose(
        &mut composer,
        &mut work,
        make_story("東京", base.clone(), &[("とう", 3), ("きょう", 3)], TextRange::new(0, 6), ReadingLayout::Together, None),
        Frame::box_frame(200.0, 120.0),
    );
    let together_aux_frags: Vec<_> = together_line.fragments.iter().filter(|f| f.source.aux.is_some()).collect();
    assert_eq!(together_aux_frags.len(), 1);
    let together_wrap = compose(
        &mut composer,
        &mut work,
        make_story("あ東京", base.clone(), &[("とう", 3), ("きょう", 3)], TextRange::new(3, 6), ReadingLayout::Together, None),
        Frame::box_frame(50.0, 120.0),
    );
    let together_wrap_aux: Vec<_> = together_wrap.fragments.iter().filter(|f| f.source.aux.is_some()).collect();
    assert_eq!(together_wrap_aux.len(), 2);
    assert!(together_wrap_aux[1].origin[1] > together_wrap_aux[0].origin[1] + 10.0);

    let group_wrap = compose(
        &mut composer,
        &mut work,
        make_story("あ今日", base.clone(), &[("きょう", 6)], TextRange::new(3, 6), ReadingLayout::Apart, None),
        Frame::box_frame(50.0, 120.0),
    );
    let group_kyou: Vec<_> = group_wrap.clusters.iter().filter(|c| c.source.aux.is_none() && c.source.base.start >= 3).collect();
    assert_eq!(group_kyou.len(), 2);
    assert_eq!(group_kyou[0].fragment, group_kyou[1].fragment);

    let auto_overhang = compose(
        &mut composer,
        &mut work,
        make_story("あ東あ", base.clone(), &[("とうきょう", 3)], TextRange::new(3, 3), ReadingLayout::Apart, Some(ReadingOverhang::Auto)),
        Frame::point(),
    );
    let no_overhang = compose(
        &mut composer,
        &mut work,
        make_story("あ東あ", base.clone(), &[("とうきょう", 3)], TextRange::new(3, 3), ReadingLayout::Apart, Some(ReadingOverhang::None)),
        Frame::point(),
    );
    let auto_last_x = auto_overhang.clusters.iter().find(|c| c.source.aux.is_none() && c.source.base.start == 6).unwrap().origin[0];
    let no_last_x = no_overhang.clusters.iter().find(|c| c.source.aux.is_none() && c.source.base.start == 6).unwrap().origin[0];
    assert!(auto_last_x < no_last_x - 5.0);

    let emph_base = CharStyle {
        emphasis: Some(Emphasis { kind: EmphasisKind::Dot, side: EmphasisSide::Auto }),
        ..base.clone()
    };
    let with_emph = compose(
        &mut composer,
        &mut work,
        make_story("東", emph_base, &[("とう", 3)], TextRange::new(0, 3), ReadingLayout::Apart, None),
        Frame::point(),
    );
    let plain_read = compose(
        &mut composer,
        &mut work,
        make_story("東", base.clone(), &[("とう", 3)], TextRange::new(0, 3), ReadingLayout::Apart, None),
        Frame::point(),
    );
    let emph_ruby_y = with_emph.fragments.iter().find(|f| f.source.aux.is_some()).unwrap().origin[1];
    let plain_ruby_y = plain_read.fragments.iter().find(|f| f.source.aux.is_some()).unwrap().origin[1];
    assert!(emph_ruby_y < plain_ruby_y - 1.0);

    let overflowed = compose(
        &mut composer,
        &mut work,
        make_story("東京今日", base, &[("とう", 3), ("きょう", 3), ("きょう", 6)], TextRange::new(0, 12), ReadingLayout::Apart, None),
        Frame::box_frame(45.0, 26.0),
    );
    assert!(overflowed.consumed.len < "東京今日".len() as u64);
}

fn square_letters() -> (Composer, MemoryFontSource) {
    let mut fonts = MemoryFontSource::new();
    let specs: Vec<SyntheticGlyphSpec> = "あいうえ志東今日、12こころざしとうきょじゅにがつんてぶאבגדABCD "
        .chars()
        .map(|ch| SyntheticGlyphSpec { ch, h_adv: 1000, v_adv: 1000, rect: Some([100, 0, 900, 800]) })
        .collect();
    let opts = SyntheticFontOpts { family: "Edges".into(), include_vmtx: true, ..Default::default() };
    fonts.add_font_bytes(build_synthetic_ttf(&opts, &specs), 0, Some("edges"), FontOrigin::Library, false);
    (Composer::new(), fonts)
}

fn compose_words((composer, fonts): &mut (Composer, MemoryFontSource), words: &[(&str, &str)], layout: ReadingLayout, para: &ParagraphStyle, writing: WritingMode, frame: &Frame) -> TextResult {
    let text: String = words.iter().map(|(base, _)| *base).collect();
    let mut story = Story::plain(
        &text,
        FontDescriptor::new(vec![Arc::from("Edges")]),
        CharStyle { size: Some(20.0), language: Some(Arc::from("ja")), ..CharStyle::new(0) },
        ParagraphStyle { upright_numbers: Some((2, false)), ..para.clone() },
        writing,
    )
    .unwrap();
    if words.iter().any(|(_, reading)| !reading.is_empty()) {
        let pairs: Vec<ReadingPair> = words
            .iter()
            .map(|(base, reading)| ReadingPair { base_len: base.len() as u64, text: Arc::from(*reading) })
            .collect();
        story = story.set_reading_range(0, text.len(), &pairs, layout).unwrap();
    }
    match composer.compose(&ComposeInput::new(Arc::new(story), Arc::new(frame.clone())), fonts, &mut Work::default()) {
        Outcome::Ready(prop) => prop.result,
        other => panic!("expected Ready, got {other:?}"),
    }
}

fn base_letters(res: &TextResult) -> Vec<(usize, &layer_core::authored::text::ResultCluster)> {
    res.clusters.iter().enumerate().filter(|(_, c)| c.source.aux.is_none()).collect()
}

fn base_fragments(res: &TextResult) -> Vec<(u64, std::ops::Range<usize>)> {
    let ranges = res.fragments.iter().enumerate().filter(|(_, f)| f.source.aux.is_none());
    ranges.map(|(i, f)| (i as u64, f.source.base.start as usize..f.source.base.end().unwrap() as usize)).collect()
}

fn assert_readings_keep_to_their_words(label: &str, setup: &mut (Composer, MemoryFontSource), words: &[(&str, &str)], writing: WritingMode, res: &TextResult, rooms: &[[f64; 2]]) {
    let axis = usize::from(writing != WritingMode::HorizontalTb);
    let bare_words: Vec<_> = words.iter().map(|&(base, _)| (base, "")).collect();
    let bare = compose_words(setup, &bare_words, ReadingLayout::Apart, &ParagraphStyle::default(), writing, &Frame::point());
    let ink_at = |res: &TextResult, cluster: usize| {
        res.playback.instances.iter().find(|i| i.cluster == Some(cluster as u64)).unwrap().transform.0[4 + axis]
    };
    let letters: Vec<_> = base_letters(res)
        .into_iter()
        .map(|(i, c)| {
            let (bare_i, bare_c) = base_letters(&bare).into_iter().find(|(_, b)| b.source == c.source).unwrap();
            let low = ink_at(res, i) - (ink_at(&bare, bare_i) - bare_c.origin[axis]);
            (c.fragment, c.source.base, [low, low + 20.0])
        })
        .collect();
    let mut readings: Vec<(Vec<usize>, [f64; 2])> = Vec::new();
    let mut row_fragment = None;
    for c in res.clusters.iter().filter(|c| c.source.aux.is_some()) {
        let (from, to) = (c.source.base.start, c.source.base.end().unwrap());
        let bases: Vec<usize> = (0..letters.len()).filter(|&i| letters[i].1.start < to && letters[i].1.end().unwrap() > from).collect();
        let span = [c.origin[axis], c.origin[axis] + c.advance[axis]];
        match readings.last_mut().filter(|(last, _)| *last == bases || row_fragment == Some(c.fragment)) {
            Some((word, row)) => {
                word.extend(bases.into_iter().filter(|i| !word.contains(i)).collect::<Vec<_>>());
                *row = [row[0].min(span[0]), row[1].max(span[1])];
            }
            None => readings.push((bases, span)),
        }
        row_fragment = Some(c.fragment);
    }
    for (bases, [low, high]) in &readings {
        assert!(
            rooms.iter().any(|room| *low >= room[0] - 1e-3 && *high <= room[1] + 1e-3),
            "{label}: reading {low}..{high} leaves {rooms:?}"
        );
        let mut lows: Vec<f64> = bases.iter().map(|&i| letters[i].2[0]).collect();
        lows.sort_by(f64::total_cmp);
        assert!(lows.windows(2).all(|w| w[1] - w[0] < 20.0 + 1e-3), "{label}: the word under {low}..{high} is torn apart: {lows:?}");
        let word_low = bases.iter().map(|&i| letters[i].2[0]).fold(f64::INFINITY, f64::min);
        let word_high = bases.iter().map(|&i| letters[i].2[1]).fold(f64::NEG_INFINITY, f64::max);
        assert!((low + high - word_low - word_high).abs() < 2e-3, "{label}: reading {low}..{high} is not over {word_low}..{word_high}");
        for (i, (fragment, _, [letter_low, letter_high])) in letters.iter().enumerate() {
            if *fragment == letters[bases[0]].0 && !bases.contains(&i) {
                let may_cover = if readings.iter().any(|(other, _)| other.contains(&i)) { 0.0 } else { 5.0 };
                let covered = high.min(*letter_high) - low.max(*letter_low);
                assert!(covered <= may_cover + 1e-3, "{label}: reading {low}..{high} covers {covered} of {letter_low}..{letter_high}");
            }
        }
    }
}

#[test]
fn a_gap_stays_between_the_same_two_letters_where_a_line_runs_right_to_left() {
    let (mut composer, fonts) = square_letters();
    let mut place = |text: &str, gaps: &[f64], frame: Frame| -> Vec<(char, f64, layer_core::authored::text::ResultCluster)> {
        let style = CharStyle { size: Some(20.0), ..CharStyle::new(0) };
        let plain = Story::plain(text, FontDescriptor::new(vec![Arc::from("Edges")]), style, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
        let story = text.char_indices().zip(gaps).fold(plain, |story, ((at, ch), gap)| {
            story.restyle_chars(at, at + ch.len_utf8(), |c, _| c.tracking = Some(Length::em(gap / 20.0))).unwrap()
        });
        let res = match composer.compose(&ComposeInput::new(Arc::new(story), Arc::new(frame)), &fonts, &mut Work::default()) {
            Outcome::Ready(prop) => prop.result,
            other => panic!("expected Ready, got {other:?}"),
        };
        let mut letters: Vec<_> = res.playback.instances.iter().map(|glyph| {
            let cell = &res.clusters[glyph.cluster.unwrap() as usize];
            (text[cell.source.base.start as usize..].chars().next().unwrap(), glyph.transform.0[4], cell.clone())
        }).collect();
        letters.sort_by(|a, b| a.2.fragment.cmp(&b.2.fragment).then(a.1.total_cmp(&b.1)));
        letters
    };
    let path = layer_core::authored::vector::PathGeometry::new(vec![layer_core::authored::vector::Subpath::new(
        &[[0.0, 50.0], [300.0, 50.0]].map(layer_core::authored::vector::Anchor::corner),
        false,
    )]).unwrap();
    let frames = [("a point", Frame::point()), ("a box", Frame::box_frame(300.0, 100.0)), ("a path", Frame::path(Arc::new(path)))];
    let growing = [2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 14.0];
    for (text, gaps, shown, expected) in [
        ("אבגד", &[4.0; 4][..], "דגבא", &[4.0; 3][..]),
        ("אבגד", &[0.0, 4.0, 0.0, 0.0], "דגבא", &[0.0, 4.0, 0.0]),
        ("ABאבגCD", &growing, "ABגבאCD", &[2.0, 4.0, 8.0, 6.0, 10.0, 12.0]),
        ("אבABגד", &growing, "דגABבא", &[10.0, 8.0, 6.0, 4.0, 2.0]),
        ("Aאב12גB", &growing, "Aג12באB", &[2.0, 10.0, 8.0, 6.0, 4.0, 12.0]),
    ] {
        for sign in [1.0, -1.0] {
            let signed = |gaps: &[f64]| gaps.iter().map(|gap| sign * gap).collect::<Vec<f64>>();
            for (name, frame) in &frames {
                let letters = place(text, &signed(gaps), frame.clone());
                assert_eq!(letters.iter().map(|letter| letter.0).collect::<String>(), shown);
                let between: Vec<f64> = letters.windows(2).map(|pair| (pair[1].1 - pair[0].1 - 20.0).round()).collect();
                assert_eq!(between, signed(expected), "{text} on {name}");
                for ((_, low, cell), gap) in letters.iter().zip(between.iter().chain([&0.0])) {
                    let (source, [first, .., last]) = (cell.source.base, &cell.stops[..]) else { panic!("{:?}", cell.stops) };
                    let (left, right) = if cell.bidi_level % 2 == 1 { (source.end().unwrap(), source.start) } else { (source.start, source.end().unwrap()) };
                    assert_eq!((first.offset, last.offset), (left, right), "{text} on {name}");
                    assert!((first.caret[0] - low).abs() < 1e-3 && (last.caret[0] - low - 20.0 - gap).abs() < 1e-3, "{text} on {name}: {:?} around {low}", cell.stops);
                }
            }
        }
    }
    let wrapped = place("אב גד", &[4.0; 5], Frame::box_frame(60.0, 200.0));
    let at: Vec<_> = wrapped.iter().filter(|letter| letter.0 != ' ').map(|letter| (letter.0, letter.1)).collect();
    assert_eq!(at, [('ב', 16.0), ('א', 40.0), ('ד', 16.0), ('ג', 40.0)]);
}

const LONG_READING_LINES: [&[(&str, &str)]; 7] = [
    &[("志", "こころざし"), ("あ", ""), ("い", ""), ("う", ""), ("え", "")],
    &[("あ", ""), ("い", ""), ("志", "こころざし"), ("う", ""), ("え", "")],
    &[("あ", ""), ("い", ""), ("う", ""), ("え", ""), ("志", "こころざし")],
    &[("あ", ""), ("東", "とう"), ("志", "こころざし"), ("い", ""), ("志", "こころざし"), ("東", "とう")],
    &[("志", "こころざし"), ("志", "こころざし"), ("志", "こころざし")],
    &[("今日", "きょうきょうと"), ("あ", ""), ("今日", "きょうきょうと"), ("い", "")],
    &[("12", "じゅうにがつ"), ("あ", ""), ("い", ""), ("12", "じゅうにがつ"), ("う", ""), ("12", "に")],
];
const RIGHT_TO_LEFT_LINE: &[(&str, &str)] = &[("אב", "とうきょうと"), ("ג", ""), ("ד", ""), ("אב", "とうきょうと"), ("ג", "")];
const TWO_READINGS_IN_ONE_CELL: &[(&str, &str)] = &[("1", "いちい"), ("2", "にに"), ("あ", ""), ("い", ""), ("1", "いちい"), ("2", "にに")];

#[test]
fn a_reading_longer_than_its_word_stays_in_the_box_and_over_its_word() {
    let mut setup = square_letters();
    let width_of = |res: &TextResult, fragment: u64, axis: usize| -> f64 {
        base_letters(res).iter().filter(|(_, c)| c.fragment == fragment).map(|(_, c)| c.advance[axis]).sum()
    };
    for (writing, axis, own_line) in [
        (WritingMode::HorizontalTb, 0usize, RIGHT_TO_LEFT_LINE),
        (WritingMode::VerticalRl, 1, TWO_READINGS_IN_ONE_CELL),
    ] {
        for (words, layout) in LONG_READING_LINES.into_iter().chain([own_line]).flat_map(|w| [(w, ReadingLayout::Apart), (w, ReadingLayout::Together)]) {
            for (len, alignment, breaks) in (60..=200).step_by(5).flat_map(|len| {
                [TextAlign::Start, TextAlign::End].into_iter().flat_map(move |a| [LineBreaks::Ordinary, LineBreaks::Even].map(|b| (f64::from(len), a, b)))
            }) {
                let label = format!("{writing:?} {words:?} {layout:?} in {len} {alignment:?} {breaks:?}");
                let para = ParagraphStyle { alignment: Some(alignment), breaks: Some(breaks), ..ParagraphStyle::default() };
                let frame = if axis == 0 { Frame::box_frame(len, 4000.0) } else { Frame::box_frame(4000.0, len) };
                let res = compose_words(&mut setup, words, layout, &para, writing, &frame);
                assert_readings_keep_to_their_words(&label, &mut setup, words, writing, &res, &[[0.0, len]]);

                let mut at = 0usize;
                let starts: Vec<usize> = words.iter().map(|(base, _)| { at += base.len(); at - base.len() }).collect();
                let mut alone = |from: usize, to: usize| {
                    let line = compose_words(&mut setup, &words[from..to], layout, &para, writing, &Frame::point());
                    width_of(&line, 0, axis)
                };
                for (fragment, range) in base_fragments(&res) {
                    let (from, to) = (starts.partition_point(|&s| s < range.start), starts.partition_point(|&s| s < range.end));
                    let (width, by_itself) = (width_of(&res, fragment, axis), alone(from, to));
                    assert!(width <= len + 1e-3, "{label}: line {from}..{to} takes {width}");
                    assert!((width - by_itself).abs() < 1e-3, "{label}: line {from}..{to} takes {width}, by itself {by_itself}");
                    if breaks == LineBreaks::Ordinary && to < words.len() && words[to].0 != "2" {
                        let next = if words[to].0 == "1" { to + 2 } else { to + 1 };
                        assert!(alone(from, next) > len, "{label}: the next word still fits on line {from}..{to}");
                    }
                }
                if res.consumed.len < at as u64 {
                    let stopped = starts.partition_point(|&s| (s as u64) < res.consumed.len);
                    assert!(alone(stopped, stopped + 1) > len, "{label}: stopped before word {stopped}");
                }
            }
        }
    }
}

#[test]
fn a_long_reading_stays_in_its_piece_of_a_row_on_a_path_and_beside_a_hanging_stop() {
    use layer_core::authored::text::{Exclusion, Operand};
    use layer_core::authored::vector::{Anchor, FillRule, PathGeometry, Subpath};
    let shape = |points: &[[f64; 2]], closed| Arc::new(PathGeometry::new(vec![Subpath::new(&points.iter().map(|&p| Anchor::corner(p)).collect::<Vec<_>>(), closed)]).unwrap());
    let hanging = ParagraphStyle { hanging_stops: Some(HangingStops::WhenNeeded), ..ParagraphStyle::default() };
    let mut setup = square_letters();
    for (writing, axis) in [(WritingMode::HorizontalTb, 0usize), (WritingMode::VerticalRl, 1)] {
        let turned = |[along, across]: [f64; 2]| if axis == 0 { [along, across] } else { [across, along] };
        for words in LONG_READING_LINES {
            for len in (60..=200).step_by(5).map(f64::from) {
                let [w, h] = turned([2.0 * len + 30.0, 4000.0]);
                let mut split = Frame::box_frame(w, h);
                let hole = [[len, 0.0], [len + 30.0, 0.0], [len + 30.0, 4000.0], [len, 4000.0]].map(turned);
                split.exclusions = Some([Exclusion {
                    operand: Operand::Owned { geometry: shape(&hole, true), rule: FillRule::NonZero, transform: Default::default() },
                    distance: 0.0,
                }].into());
                let res = compose_words(&mut setup, words, ReadingLayout::Apart, &ParagraphStyle::default(), writing, &split);
                assert_readings_keep_to_their_words(&format!("{writing:?} {words:?} in two pieces of {len}"), &mut setup, words, writing, &res, &[[0.0, len], [len + 30.0, 2.0 * len + 30.0]]);

                let path = Frame::path(shape(&[[0.0, 50.0], [len, 50.0]].map(turned), false));
                let res = compose_words(&mut setup, words, ReadingLayout::Apart, &ParagraphStyle::default(), writing, &path);
                assert_readings_keep_to_their_words(&format!("{writing:?} {words:?} on a path of {len}"), &mut setup, words, writing, &res, &[[0.0, len]]);
            }
        }
        for words in [
            &[("あ", ""), ("東", "とう"), ("志", "こころざし"), ("、", ""), ("い", "")][..],
            &[("あ", ""), ("い", ""), ("う", ""), ("、", "てんてん"), ("え", "")],
        ] {
            for len in (60..=200).step_by(5).map(f64::from) {
                let [w, h] = turned([len, 4000.0]);
                let res = compose_words(&mut setup, words, ReadingLayout::Apart, &hanging, writing, &Frame::box_frame(w, h));
                assert_readings_keep_to_their_words(&format!("{writing:?} {words:?} hanging in {len}"), &mut setup, words, writing, &res, &[[0.0, len]]);
            }
        }
    }
}
