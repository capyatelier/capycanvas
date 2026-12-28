use layer_core::authored::{
    PortableId, Resource,
    text::{
        CharStyle, CoverageRef, FontDescriptor, Frame, Gradient, GradientBox, GradientKind,
        GradientMix, GradientSpread, Length, LineBreaks, OutlineContour, OutlineSegment,
        OverlapMode, PairSpan, ParagraphStyle, PathAlign, PivotAnchor, ResultDraw, Span, SpanBody,
        StepEntry, StepList, Story, TextAlign, TextDirection, TextOutline, TextRange, TextResult,
        TextState, TreatmentPivot, TreatmentReplacement, TreatmentSpan, TreatmentTransform,
    },
    vector::{
        Anchor, AnchorKind, Fill, FillRule, ItemId, Paint, PaintEntry, PathGeometry, Record, Slot,
        Stroke, Style, Subpath, VectorObject,
    },
};
use layer_core::color::{RgbColor, RgbSpace};
use layer_core::{Document, DocumentNames, Editor, package::codec};
use layer_text::{CaretPos, EditMap, 
    ComposeInput, Composer, FontOrigin, MemoryFontSource, Outcome, RequestKind, TextJobId, Work,
    WorkerSession, encode_text_result,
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
    glyphs: &[(char, u16, bool)],
) -> Arc<[u8]> {
    let mut sorted: Vec<(char, u16, bool)> = glyphs.to_vec();
    sorted.sort_by_key(|&(c, _, _)| c);
    sorted.dedup_by_key(|g| g.0);
    let num_glyphs = (sorted.len() + 1) as u16;

    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    let mut hmtx = Vec::new();

    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
    glyf.extend_from_slice(&build_simple_glyph(50, 0, 450, 700));
    hmtx.extend_from_slice(&500u16.to_be_bytes());
    hmtx.extend_from_slice(&50i16.to_be_bytes());

    for (idx, &(_, h_adv, visible)) in sorted.iter().enumerate() {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        if visible {
            let w = (h_adv as i16).saturating_sub(100).max(100);
            let h = ((ascent - 100) - ((idx % 17) as i16 * 10)).max(100);
            glyf.extend_from_slice(&build_simple_glyph(50, 0, 50 + w, h));
        }
        hmtx.extend_from_slice(&h_adv.to_be_bytes());
        hmtx.extend_from_slice(&50i16.to_be_bytes());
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
    for (idx, &(ch, _, _)) in sorted.iter().enumerate() {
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

fn roundtrip_through_layer_core(story: &Story, frame: &Frame, result: &TextResult) -> TextResult {
    let sb = story.canonical_encode().expect("story encodes");
    let fb = frame.canonical_encode().expect("frame encodes");
    let rb = encode_text_result(result);

    let item = layer_core::authored::text::TextItem::new(ItemId(1), 0, 1, fb.into());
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
            result: Some(decoded),
            ..
        } => (**decoded).clone(),
        other => panic!("expected editable result, got {other:?}"),
    }
}

#[test]
fn drawing_a_krakoom_treatments_order_and_whole_text_gradient() {
    let glyphs: Vec<(char, u16, bool)> = "KRAOM!-TH "
        .chars()
        .map(|c| (c, 500, c != ' '))
        .collect();
    let ttf = build_test_ttf("Display", 1000, 800, -200, &glyphs);
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("display"), FontOrigin::Library, false);

    let yellow = RgbColor::new(RgbSpace::Srgb, [1.0, 1.0, 0.0, 1.0]).unwrap();
    let red = RgbColor::new(RgbSpace::Srgb, [1.0, 0.0, 0.0, 1.0]).unwrap();
    let grad = Arc::new(Gradient {
        kind: GradientKind::Linear {
            start: [0.0, 0.0],
            end: [1.0, 0.0],
        },
        box_mode: GradientBox::WholeText,
        spread: GradientSpread::Pad,
        mix: GradientMix::Srgb,
        transform: Default::default(),
        stops: vec![(0.0, yellow), (1.0, red)].into(),
    });
    let paint = Arc::new(Style {
        entries: vec![PaintEntry::Fill(Fill {
            paint: Paint::Gradient {
                gradient: grad,
                unknown: None,
            },
            unknown: None,
        })]
        .into(),
    });

    let specs = [
        (-9.0f64, 1.1),
        (6.0, 0.9),
        (12.0, 1.2),
        (-6.0, 1.1),
        (8.0, 0.95),
        (-8.0, 1.15),
        (5.0, 0.9),
        (10.0, 1.2),
    ];
    let mut spans = Vec::new();
    for (i, &(deg, s)) in specs.iter().enumerate() {
        let mut tr = TreatmentSpan {
            transform: Some(TreatmentTransform {
                scale_inline: s,
                scale_descent: s,
                shear: 0.0,
                turn: deg.to_radians(),
            }),
            ..TreatmentSpan::default()
        };
        if i == 2 {
            tr.offset = Some([Length::em(0.3), Length::em(0.0)]);
            tr.order = Some(-1);
        }
        spans.push(Span {
            mark: (i + 1) as u64,
            range: TextRange::new(i as u64, 1),
            body: SpanBody::Treatment(Box::new(tr)),
        });
    }

    let story = Story {
        text: Arc::from("KRAKOOM!"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("Display")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(80.0),
            leading: Some(Length::px(80.0)),
            language: Some(Arc::from("en")),
            overlap: Some(OverlapMode::Stacked),
            paint: Some(paint),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(8, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: spans.into(),
        writing: None,
        next_mark: Some(9),
    };

    let mut composer = Composer::new();
    let mut work = Work::default();
    let Outcome::Ready(prop) = composer.compose(
        &ComposeInput::new(Arc::new(story.clone()), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected KRAKOOM! Ready");
    };

    assert_eq!(prop.result.playback.ink.len(), 8);
    assert_eq!(prop.result.playback.instances.len(), 8);
    assert_eq!(prop.result.playback.outlines.len(), 6);

    let first_draw = &prop.result.playback.ink[0];
    let ResultDraw::Shape { coverage, paints } = first_draw else {
        panic!("expected Shape");
    };
    let CoverageRef::Instance(first_inst_idx) = coverage[0] else {
        panic!("expected Instance");
    };
    let a_inst = &prop.result.playback.instances[first_inst_idx as usize];
    assert_eq!(a_inst.cluster, Some(2));
    assert!((a_inst.transform.0[4] - 104.0).abs() < 1e-6);

    let PaintEntry::Fill(f) = &paints.entries[0] else {
        panic!("expected fill");
    };
    let Paint::Gradient { gradient, .. } = &f.paint else {
        panic!("expected gradient");
    };
    assert_eq!(gradient.box_mode, GradientBox::Absolute);
    assert!((gradient.transform.0[0] - 320.0).abs() < 1e-6);
    assert!((gradient.transform.0[3] - 80.0).abs() < 1e-6);
    assert!((gradient.transform.0[5] - (-64.0)).abs() < 1e-6);

    roundtrip_through_layer_core(&story, &Frame::point(), &prop.result);

    let mut story_b = story.clone();
    story_b.text = Arc::from("KRAKA-THOOM");
    story_b.runs = vec![(11, 0)].into();
    story_b.spans = Vec::new().into();
    let Outcome::Ready(prop_b) = composer.compose(
        &ComposeInput::new(Arc::new(story_b.clone()), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected KRAKA-THOOM Ready");
    };
    let ResultDraw::Shape {
        paints: paints_b, ..
    } = &prop_b.result.playback.ink[0]
    else {
        panic!("expected Shape");
    };
    let PaintEntry::Fill(fb) = &paints_b.entries[0] else {
        panic!("expected fill");
    };
    let Paint::Gradient { gradient: gb, .. } = &fb.paint else {
        panic!("expected gradient");
    };
    assert_eq!(gb.box_mode, GradientBox::Absolute);
    assert!((gb.transform.0[0] - 440.0).abs() < 1e-6);
    roundtrip_through_layer_core(&story_b, &Frame::point(), &prop_b.result);
}

#[test]
fn shared_outline_nested_opacity_hidden_decorations_replacements_and_pair_kern() {
    let glyphs: Vec<(char, u16, bool)> = "ABCDE AV"
        .chars()
        .map(|c| (c, 500, c != ' '))
        .collect();
    let ttf = build_test_ttf("TreatFont", 1000, 800, -200, &glyphs);
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("treat-font"), FontOrigin::Library, false);

    let black = RgbColor::BLACK;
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
                color: black,
                unknown: None,
            },
            width: 2.0,
            cap: Default::default(),
            join: Default::default(),
            miter_limit: Stroke::DEFAULT_MITER_LIMIT,
            profile: None,
            unknown: None,
        })),
        StepEntry::Contents { unknown: None },
    ]));

    let triangle = TextOutline {
        rule: FillRule::NonZero,
        contours: vec![OutlineContour {
            start: [0.0, 0.0],
            segments: vec![
                OutlineSegment::Line([0.5, -0.8]),
                OutlineSegment::Line([1.0, 0.0]),
            ]
            .into(),
        }]
        .into(),
    };

    let story = Story {
        text: Arc::from("ABCDE"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("TreatFont")])].into(),
        chars: vec![
            CharStyle {
                face: 0,
                size: Some(20.0),
                decoration: Some(1),
                ..CharStyle::default()
            },
            CharStyle {
                face: 0,
                size: Some(20.0),
                paint: Some(red_style),
                synthesis: Some(3),
                ..CharStyle::default()
            },
        ]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(1, 0), (2, 1), (2, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: vec![
            Span {
                mark: 1,
                range: TextRange::new(0, 5),
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    opacity: Some(0.5),
                    ..TreatmentSpan::default()
                })),
            },
            Span {
                mark: 2,
                range: TextRange::new(0, 3),
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    paints: Some(border_steps),
                    opacity: Some(0.6),
                    ..TreatmentSpan::default()
                })),
            },
            Span {
                mark: 3,
                range: TextRange::new(1, 1),
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    offset: Some([Length::px(0.0), Length::px(-8.0)]),
                    ..TreatmentSpan::default()
                })),
            },
            Span {
                mark: 4,
                range: TextRange::new(3, 1),
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    hidden: Some(true),
                    ..TreatmentSpan::default()
                })),
            },
            Span {
                mark: 5,
                range: TextRange::new(4, 1),
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    replacement: Some(TreatmentReplacement::Drawing {
                        outline: triangle,
                        advance: 1.5,
                    }),
                    advance: Some(Length::px(4.0)),
                    pivot: Some(TreatmentPivot {
                        anchor: PivotAnchor::Center,
                        inline: Length::px(0.0),
                        descent: Length::px(0.0),
                    }),
                    ..TreatmentSpan::default()
                })),
            },
            Span {
                mark: 6,
                range: TextRange::new(0, 2),
                body: SpanBody::Pair(PairSpan {
                    seam: 1,
                    kern: Some(Length::px(5.0)),
                }),
            },
        ]
        .into(),
        writing: None,
        next_mark: Some(7),
    };

    let mut composer = Composer::new();
    let mut work = Work::default();
    let Outcome::Ready(prop) = composer.compose(
        &ComposeInput::new(Arc::new(story.clone()), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected treatment story Ready");
    };

    let ResultDraw::Group {
        opacity: outer_op,
        children: outer_ch,
    } = &prop.result.playback.ink[0]
    else {
        panic!("expected outer opacity group");
    };
    assert!((outer_op - 0.5).abs() < 1e-6);
    let ResultDraw::Group {
        opacity: inner_op,
        children: inner_ch,
    } = &outer_ch[0]
    else {
        panic!("expected inner opacity group");
    };
    assert!((inner_op - 0.6).abs() < 1e-6);
    let ResultDraw::Shape {
        coverage: border_cov,
        paints: border_paints,
    } = &inner_ch[0]
    else {
        panic!("expected enclosing shared border stroke");
    };
    assert!(matches!(border_paints.entries[0], PaintEntry::Stroke(_)));
    assert!(border_cov.len() >= 3);

    assert_eq!(prop.result.playback.silhouette.len(), 4);
    assert!((prop.result.clusters[1].origin[0] - 15.0).abs() < 1e-6);
    assert!((prop.result.clusters[1].stops[0].caret[1] - (-8.0)).abs() < 1e-6);
    assert!((prop.result.clusters[4].advance[0] - 30.0).abs() < 1e-6);

    roundtrip_through_layer_core(&story, &Frame::point(), &prop.result);
}

#[test]
fn even_lines_balance_ragged_paragraphs() {
    let glyphs: Vec<(char, u16, bool)> = "abcdefghijklmnopqrstuvwxyz "
        .chars()
        .map(|c| (c, 500, c != ' '))
        .collect();
    let ttf = build_test_ttf("Mono", 1000, 800, -200, &glyphs);
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("mono"), FontOrigin::Library, false);

    let text = "aaaa bbbb cccc dddd eeee ffff";
    let mut story_ord = Story {
        text: Arc::from(text),
        fonts: vec![FontDescriptor::new(vec![Arc::from("Mono")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle {
            breaks: Some(LineBreaks::Ordinary),
            ..ParagraphStyle::default()
        }]
        .into(),
        runs: vec![(text.len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    };
    let frame = Frame::box_frame(200.0, 200.0);
    let mut composer = Composer::new();
    let mut work = Work::default();
    let Outcome::Ready(ord) = composer.compose(
        &ComposeInput::new(Arc::new(story_ord.clone()), Arc::new(frame.clone())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected ordinary Ready");
    };

    story_ord.paragraphs[0].breaks = Some(LineBreaks::Even);
    let Outcome::Ready(even) = composer.compose(
        &ComposeInput::new(Arc::new(story_ord.clone()), Arc::new(frame.clone())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected even Ready");
    };

    assert_eq!(ord.result.fragments.len(), 2);
    assert_eq!(even.result.fragments.len(), 2);
    assert_eq!(ord.result.fragments[0].source.base.len, 20);
    assert_eq!(even.result.fragments[0].source.base.len, 15);
    assert_eq!(even.result.fragments[1].source.base.len, 14);

    roundtrip_through_layer_core(&story_ord, &frame, &even.result);
}

#[test]
fn path_text_reversed_rtl_circle_and_item_gradient() {
    let glyphs: Vec<(char, u16, bool)> = "ABCDORBITאבג "
        .chars()
        .map(|c| (c, 1500, c != ' '))
        .collect();
    let ttf = build_test_ttf("PathFont", 1000, 800, -200, &glyphs);
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("path-font"), FontOrigin::Library, false);

    let line_geo = Arc::new(
        PathGeometry::new(vec![Subpath::new(
            &[Anchor::corner([0.0, 80.0]), Anchor::corner([400.0, 80.0])],
            false,
        )])
        .unwrap(),
    );
    let mut path_frame = Frame::path(Arc::clone(&line_geo));
    path_frame.path_flags = Some(1);
    path_frame.start = Some(Length::fraction(0.25));
    path_frame.path_align = Some(PathAlign::Baseline);

    let item_grad = Arc::new(Gradient {
        kind: GradientKind::Linear {
            start: [0.0, 0.0],
            end: [1.0, 0.0],
        },
        box_mode: GradientBox::Item,
        spread: GradientSpread::Pad,
        mix: GradientMix::Srgb,
        transform: Default::default(),
        stops: vec![
            (0.0, RgbColor::new(RgbSpace::Srgb, [0.0, 0.0, 1.0, 1.0]).unwrap()),
            (1.0, RgbColor::new(RgbSpace::Srgb, [1.0, 0.0, 0.0, 1.0]).unwrap()),
        ]
        .into(),
    });
    let paint = Arc::new(Style {
        entries: vec![PaintEntry::Fill(Fill {
            paint: Paint::Gradient {
                gradient: item_grad,
                unknown: None,
            },
            unknown: None,
        })]
        .into(),
    });

    let story = Story {
        text: Arc::from("ABCD"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("PathFont")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            paint: Some(paint),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(4, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    };

    let mut composer = Composer::new();
    let mut work = Work::default();
    let Outcome::Ready(prop) = composer.compose(
        &ComposeInput::new(Arc::new(story.clone()), Arc::new(path_frame.clone())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected path Ready");
    };

    assert_eq!(prop.result.fragments.len(), 1);
    assert_eq!(prop.result.fragments[0].tangent, [-1.0, 0.0]);
    assert!((prop.result.fragments[0].origin[0] - 300.0).abs() < 1e-6);
    assert!((prop.result.fragments[0].origin[1] - 80.0).abs() < 1e-6);

    let centers: Vec<f64> = prop
        .result
        .clusters
        .iter()
        .map(|c| c.origin[0] + c.advance[0] * 0.5)
        .collect();
    for (got, want) in centers.iter().zip([285.0, 255.0, 225.0, 195.0]) {
        assert!((got - want).abs() < 1e-9, "got {got}, want {want}");
    }

    let ResultDraw::Shape { paints, .. } = &prop.result.playback.ink[0] else {
        panic!("expected shape");
    };
    let PaintEntry::Fill(f) = &paints.entries[0] else {
        panic!("expected fill");
    };
    let Paint::Gradient { gradient, .. } = &f.paint else {
        panic!("expected gradient");
    };
    assert_eq!(gradient.box_mode, GradientBox::Item);
    roundtrip_through_layer_core(&story, &path_frame, &prop.result);

    let rtl_story = Story {
        text: Arc::from("אבג"),
        fonts: story.fonts.clone(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            language: Some(Arc::from("he")),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle {
            direction: Some(TextDirection::Rtl),
            alignment: Some(TextAlign::Start),
            ..ParagraphStyle::default()
        }]
        .into(),
        runs: vec![("אבג".len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    };
    let mut rtl_path = Frame::path(Arc::clone(&line_geo));
    rtl_path.path_flags = Some(1);
    rtl_path.start = Some(Length::px(0.0));
    rtl_path.end = Some(Length::fraction(0.25));
    let Outcome::Ready(rtl_prop) = composer.compose(
        &ComposeInput::new(Arc::new(rtl_story.clone()), Arc::new(rtl_path.clone())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected rtl path Ready");
    };
    assert_eq!(rtl_prop.result.clusters.len(), 3);
    assert_eq!(rtl_prop.result.clusters[0].source.base.start, 4);
    assert_eq!(rtl_prop.result.clusters[2].source.base.start, 0);
    roundtrip_through_layer_core(&rtl_story, &rtl_path, &rtl_prop.result);

    let r = 60.0;
    let k = r * 0.552_284_749_8;
    let cx = 80.0;
    let cy = 80.0;
    let circle_geo = Arc::new(
        PathGeometry::new(vec![Subpath::new(
            &[
                Anchor::new([cx + r, cy], [0.0, -k], [0.0, k], AnchorKind::SYMMETRIC),
                Anchor::new([cx, cy + r], [k, 0.0], [-k, 0.0], AnchorKind::SYMMETRIC),
                Anchor::new([cx - r, cy], [0.0, k], [0.0, -k], AnchorKind::SYMMETRIC),
                Anchor::new([cx, cy - r], [-k, 0.0], [k, 0.0], AnchorKind::SYMMETRIC),
            ],
            true,
        )])
        .unwrap(),
    );
    let mut circle_frame = Frame::path(circle_geo);
    circle_frame.start = Some(Length::fraction(0.75));
    circle_frame.end = Some(Length::fraction(1.25));
    let orbit_story = Story {
        text: Arc::from("ORBIT"),
        fonts: story.fonts.clone(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(5, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    };
    let Outcome::Ready(orbit_prop) = composer.compose(
        &ComposeInput::new(Arc::new(orbit_story.clone()), Arc::new(circle_frame.clone())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected closed circle Ready");
    };
    assert_eq!(orbit_prop.result.consumed, TextRange::new(0, 5));
    roundtrip_through_layer_core(&orbit_story, &circle_frame, &orbit_prop.result);
    let saved = EditMap::from_result_for_frame(&orbit_story, &circle_frame, &orbit_prop.result);
    for map in [&orbit_prop.edit_map, &saved] {
        for (at, letter) in orbit_prop.result.clusters.iter().enumerate() {
            let [x, y] = letter.advance;
            let up = [y / x.hypot(y), -x / x.hypot(y)];
            let inside = |along: f64, high: f64| [0, 1].map(|i| letter.origin[i] + letter.advance[i] * along + up[i] * high);
            for high in [2.0, 12.0] {
                assert_eq!(map.hit_test(inside(0.2, high)).pos.offset, at as u64, "{at} {high}");
                assert!(map.hit_test(inside(0.2, high)).inside);
            }
            let caret = map.caret_at(CaretPos::downstream(at as u64)).ascent_vec;
            assert!((caret[0] * up[1] - caret[1] * up[0]).abs() < 1e-6 && caret[0] * up[0] + caret[1] * up[1] > 10.0);
        }
        assert_eq!(map.selection_shapes(0, 5).len(), 5);
        let [x0, y0, x1, y1] = map.text_bounds().unwrap();
        for quad in map.selection_shapes(0, 5) {
            assert!(quad.corners().iter().all(|[x, y]| (x0..=x1).contains(x) && (y0..=y1).contains(y)));
        }
    }

    let mut past_end = Frame::path(Arc::clone(&line_geo));
    past_end.start = Some(Length::fraction(1.2));
    let Outcome::Ready(empty_win) = composer.compose(
        &ComposeInput::new(Arc::new(orbit_story.clone()), Arc::new(past_end)),
        &fonts,
        &mut work,
    ) else {
        panic!("expected empty window Ready");
    };
    assert_eq!(empty_win.result.consumed, TextRange::new(0, 0));

    let mut asc_frame = Frame::path(Arc::clone(&line_geo));
    asc_frame.path_align = Some(PathAlign::Ascender);
    let Outcome::Ready(asc_prop) = composer.compose(
        &ComposeInput::new(Arc::new(orbit_story.clone()), Arc::new(asc_frame)),
        &fonts,
        &mut work,
    ) else {
        panic!("expected ascender path Ready");
    };
    let mut flip_frame = Frame::path(line_geo);
    flip_frame.path_align = Some(PathAlign::Ascender);
    flip_frame.path_flags = Some(2);
    let Outcome::Ready(flip_prop) = composer.compose(
        &ComposeInput::new(Arc::new(orbit_story), Arc::new(flip_frame)),
        &fonts,
        &mut work,
    ) else {
        panic!("expected flipped ascender path Ready");
    };
    assert!((asc_prop.result.fragments[0].origin[1] - 96.0).abs() < 1e-6);
    assert!((flip_prop.result.fragments[0].origin[1] - 64.0).abs() < 1e-6);
}

#[test]
fn glyph_replacement_requires_verified_face_and_tatweel_justifies_arabic() {
    let glyphs: Vec<(char, u16, bool)> = vec![
        ('A', 500, true),
        ('B', 500, true),
        ('\u{0633}', 1000, true),
        ('\u{0644}', 1000, true),
        ('\u{0627}', 1000, true),
        ('\u{0645}', 1000, true),
        ('\u{0640}', 500, true),
        (' ', 500, false),
    ];
    let ttf = build_test_ttf("ArGlyph", 1000, 800, -200, &glyphs);
    let digest: [u8; 32] = {
        use sha2::{Digest, Sha256};
        Sha256::digest(&ttf).into()
    };
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(ttf, 0, Some("ar-glyph"), FontOrigin::Library, false);

    let mut verified_desc = FontDescriptor::new(vec![Arc::from("ArGlyph")]);
    verified_desc.digest = Some(digest);
    verified_desc.face = Some(0);

    let story_verified = Story {
        text: Arc::from("AB"),
        fonts: vec![FontDescriptor::new(vec![Arc::from("ArGlyph")]), verified_desc].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(2, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: vec![Span {
            mark: 1,
            range: TextRange::new(0, 1),
            body: SpanBody::Treatment(Box::new(TreatmentSpan {
                replacement: Some(TreatmentReplacement::Glyph { face: 1, gid: 2 }),
                ..TreatmentSpan::default()
            })),
        }]
        .into(),
        writing: None,
        next_mark: Some(2),
    };
    let mut composer = Composer::new();
    let mut work = Work::default();
    let Outcome::Ready(rep_prop) = composer.compose(
        &ComposeInput::new(Arc::new(story_verified.clone()), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected verified glyph replacement Ready");
    };
    assert_eq!(rep_prop.result.playback.instances[0].glyph.unwrap().gid, 2);
    roundtrip_through_layer_core(&story_verified, &Frame::point(), &rep_prop.result);

    let mut bad_desc = FontDescriptor::new(vec![Arc::from("ArGlyph")]);
    bad_desc.digest = Some([0xAB; 32]);
    bad_desc.face = Some(0);
    let mut story_bad = story_verified;
    story_bad.fonts = vec![FontDescriptor::new(vec![Arc::from("ArGlyph")]), bad_desc].into();
    let out_bad = composer.compose(
        &ComposeInput::new(Arc::new(story_bad), Arc::new(Frame::point())),
        &fonts,
        &mut work,
    );
    assert!(matches!(out_bad, Outcome::NeedChoice(_)));

    let ar_text = "\u{0633}\u{0644}\u{0627}\u{0645} \u{0633}\u{0644}\u{0627}\u{0645}";
    let ar_story = Story {
        text: Arc::from(ar_text),
        fonts: vec![FontDescriptor::new(vec![Arc::from("ArGlyph")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            language: Some(Arc::from("ar")),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle {
            alignment: Some(TextAlign::Justify),
            last_line: Some(TextAlign::Justify),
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
    let ar_frame = Frame::box_frame(190.0, 80.0);
    let Outcome::Ready(ar_prop) = composer.compose(
        &ComposeInput::new(Arc::new(ar_story.clone()), Arc::new(ar_frame.clone())),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Arabic justified Ready");
    };
    let total_w: f64 = ar_prop.result.clusters.iter().map(|c| c.advance[0]).sum();
    assert!((total_w - 190.0).abs() < 1e-6);
    assert_eq!(ar_prop.result.clusters.len(), 9);
    roundtrip_through_layer_core(&ar_story, &ar_frame, &ar_prop.result);
}

#[test]
fn worker_coalescing_cancellation_and_warm_equals_cold_byte_for_byte() {
    let fonts = make_kit_source();
    let text = "We took the blue train over the hill before dawn. ".repeat(6);
    let story = Arc::new(Story {
        text: Arc::from(text.trim_end()),
        fonts: vec![FontDescriptor::new(vec![Arc::from("Adwaita Sans")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            language: Some(Arc::from("en")),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(text.trim_end().len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    });

    let mut worker = WorkerSession::new();
    let item = TextJobId(1);
    let mut in1 = ComposeInput::new(Arc::clone(&story), Arc::new(Frame::box_frame(300.0, 400.0)));
    in1.revision = 1;
    let mut in2 = ComposeInput::new(Arc::clone(&story), Arc::new(Frame::box_frame(350.0, 400.0)));
    in2.revision = 2;
    let mut in3 = ComposeInput::new(Arc::clone(&story), Arc::new(Frame::box_frame(440.0, 400.0)));
    in3.revision = 3;

    let c1 = worker.submit(item, RequestKind::ResizeDrag, in1);
    let c2 = worker.submit(item, RequestKind::ResizeDrag, in2);
    let _c3 = worker.submit(item, RequestKind::ResizeDrag, in3.clone());
    assert!(c1.load(std::sync::atomic::Ordering::Relaxed));
    assert!(c2.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(worker.pending_count(), 1);

    let done = worker.drain(&fonts);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].revision, 3);
    let Outcome::Ready(warm_prop) = &done[0].outcome else {
        panic!("expected worker Ready");
    };

    let mut cold = Composer::new();
    let mut work = Work::default();
    let Outcome::Ready(cold_prop) = cold.compose(&in3, &fonts, &mut work) else {
        panic!("expected cold Ready");
    };
    assert_eq!(
        encode_text_result(&warm_prop.result),
        encode_text_result(&cold_prop.result)
    );

    let mut in4 = ComposeInput::new(Arc::clone(&story), Arc::new(Frame::box_frame(420.0, 400.0)));
    in4.revision = 4;
    let _ = worker.submit(item, RequestKind::ResizeDrag, in4);
    let done2 = worker.drain(&fonts);
    let Outcome::Ready(drag_warm) = &done2[0].outcome else {
        panic!("expected drag warm Ready");
    };
    let mut cold2 = Composer::new();
    let mut work2 = Work::default();
    let mut in4_cold = ComposeInput::new(Arc::clone(&story), Arc::new(Frame::box_frame(420.0, 400.0)));
    in4_cold.revision = 4;
    let Outcome::Ready(drag_cold) = cold2.compose(&in4_cold, &fonts, &mut work2) else {
        panic!("expected drag cold Ready");
    };
    assert_eq!(
        encode_text_result(&drag_warm.result),
        encode_text_result(&drag_cold.result)
    );
}

#[test]
fn speed_milestone_b_warm_drag_and_even_lines() {
    let fonts = make_kit_source();
    let mut composer = Composer::new();
    let text = "We took the blue train over the hill before dawn. ".repeat(6);
    let story_ord = Arc::new(Story {
        text: Arc::from(text.trim_end()),
        fonts: vec![FontDescriptor::new(vec![Arc::from("Adwaita Sans")])].into(),
        chars: vec![CharStyle {
            face: 0,
            size: Some(20.0),
            language: Some(Arc::from("en")),
            ..CharStyle::default()
        }]
        .into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(text.trim_end().len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: None,
        next_mark: None,
    });
    let mut story_even_val = (*story_ord).clone();
    story_even_val.paragraphs[0].breaks = Some(LineBreaks::Even);
    let story_even = Arc::new(story_even_val);

    let mut work = Work::default();
    let _ = composer.compose(
        &ComposeInput::new(Arc::clone(&story_ord), Arc::new(Frame::box_frame(440.0, 400.0))),
        &fonts,
        &mut work,
    );
    let mut drag_us = Vec::with_capacity(40);
    for step in 0..40 {
        let w = 400.0 + (step % 31) as f64;
        let inp = ComposeInput::new(Arc::clone(&story_ord), Arc::new(Frame::box_frame(w, 400.0)));
        let t0 = std::time::Instant::now();
        let mut wk = Work::default();
        let Outcome::Ready(_) = composer.compose(&inp, &fonts, &mut wk) else {
            panic!("drag failed");
        };
        drag_us.push(t0.elapsed().as_micros() as u64);
    }
    drag_us.sort_unstable();
    let drag_med = drag_us[drag_us.len() / 2];
    let drag_p95 = drag_us[(drag_us.len() * 95) / 100];

    let mut even_us = Vec::with_capacity(40);
    let _ = composer.compose(
        &ComposeInput::new(Arc::clone(&story_even), Arc::new(Frame::box_frame(440.0, 400.0))),
        &fonts,
        &mut work,
    );
    for step in 0..40 {
        let w = 400.0 + (step % 31) as f64;
        let inp = ComposeInput::new(Arc::clone(&story_even), Arc::new(Frame::box_frame(w, 400.0)));
        let t0 = std::time::Instant::now();
        let mut wk = Work::default();
        let Outcome::Ready(_) = composer.compose(&inp, &fonts, &mut wk) else {
            panic!("even failed");
        };
        even_us.push(t0.elapsed().as_micros() as u64);
    }
    even_us.sort_unstable();
    let even_med = even_us[even_us.len() / 2];
    let even_p95 = even_us[(even_us.len() * 95) / 100];
    eprintln!(
        "Milestone B warm 60-word drag: ordinary median={drag_med}us p95={drag_p95}us | even median={even_med}us p95={even_p95}us"
    );
}

#[test]
fn path_text_overflow_drops_whole_words() {
    let mut glyphs: Vec<(char, u16, bool)> = "Hello wonderful worldABCDE "
        .chars()
        .map(|ch| (ch, 1000, ch != ' '))
        .collect();
    for ch in ['東', '京', '大', '阪', '「', '」', '。'] {
        glyphs.push((ch, 1000, true));
    }
    let bytes = build_test_ttf("PathWords", 1000, 800, -200, &glyphs);
    let mut fonts = MemoryFontSource::new();
    fonts
        .add_font_bytes(bytes, 0, None, FontOrigin::Library, true)
        .unwrap();

    let make_story = |text: &str, lang: &str| {
        Arc::new(Story {
            text: Arc::from(text),
            fonts: vec![FontDescriptor::new(vec![Arc::from("PathWords")])].into(),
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
            writing: None,
            next_mark: None,
        })
    };
    let make_path = |len: f64| {
        let geo = Arc::new(
            PathGeometry::new(vec![Subpath::new(
                &[Anchor::corner([0.0, 100.0]), Anchor::corner([len, 100.0])],
                false,
            )])
            .unwrap(),
        );
        Arc::new(Frame::path(geo))
    };

    let mut composer = Composer::new();
    let mut work = Work::default();

    let phrase = make_story("Hello wonderful world", "en");
    let Outcome::Ready(mid) = composer.compose(
        &ComposeInput::new(Arc::clone(&phrase), make_path(180.0)),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Ready");
    };
    assert_eq!(mid.result.consumed.start, 0);
    assert_eq!(mid.result.consumed.len, 6, "keeps 'Hello ' and drops 'wonderful world' whole");
    assert_eq!(mid.edit_map.overset.start, 6);
    assert_eq!(mid.edit_map.overset.len, 15);
    assert_eq!(mid.result.playback.instances.len(), 5, "only the five letters of Hello draw");

    let Outcome::Ready(exact) = composer.compose(
        &ComposeInput::new(Arc::clone(&phrase), make_path(100.0)),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Ready");
    };
    assert_eq!(exact.result.consumed.len, 6, "exact width for Hello fits even with following space");
    assert_eq!(exact.result.playback.instances.len(), 5);

    let Outcome::Ready(overlong) = composer.compose(
        &ComposeInput::new(Arc::clone(&phrase), make_path(80.0)),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Ready");
    };
    assert_eq!(overlong.result.consumed.len, 4, "when even the first word overflows, keeps safe letters that fit");
    assert_eq!(overlong.edit_map.overset.len, (phrase.text.len() - 4) as u64);
    assert_eq!(overlong.result.playback.instances.len(), 4);

    let Outcome::Ready(tiny) = composer.compose(
        &ComposeInput::new(Arc::clone(&phrase), make_path(10.0)),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Ready");
    };
    assert_eq!(tiny.result.consumed.len, 0, "when not even one letter fits nothing draws");
    assert!(tiny.result.playback.instances.is_empty());

    let leading_ws = make_story("  wonderful", "en");
    let Outcome::Ready(ws_none) = composer.compose(
        &ComposeInput::new(Arc::clone(&leading_ws), make_path(50.0)),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Ready");
    };
    assert_eq!(ws_none.result.consumed.len, 0, "leading spaces before an unplaceable first letter draw nothing");
    assert!(ws_none.result.playback.instances.is_empty());

    let cjk = make_story("東京。大阪", "ja");
    let Outcome::Ready(cjk_fit) = composer.compose(
        &ComposeInput::new(Arc::clone(&cjk), make_path(40.0)),
        &fonts,
        &mut work,
    ) else {
        panic!("expected Ready");
    };
    assert_eq!(cjk_fit.result.consumed.len, "東".len() as u64, "respects kinsoku ban before 。");
    assert_eq!(cjk_fit.result.playback.instances.len(), 1);
}
