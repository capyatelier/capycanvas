mod common;

use common::build_test_ttf;
use layer_core::{
    Document, DocumentNames, Editor, PortableId,
    authored::{
        Affine64, Resource,
        text::{
            BalloonBody, BalloonBodyKind, BalloonRecipe, BlockAlign, BoxSizing, CharStyle,
            Exclusion, FitMode, FontDescriptor, Frame, FrameFit, GroupItem, KoreanBreaks, Length,
            LineBreaks, Operand, Padding, PairSpan, ParagraphStyle, ReadingPair, ReadingSpan,
            Region, Span, SpanBody, StepEntry, StepList, StepOp, Story, TextAlign, TextDirection,
            TextItem, TextRange, TextState, UprightMode, UprightSpan, WritingMode,
        },
        vector::{
            Anchor, FillRule, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Slot,
            Style, Subpath, VectorObject,
        },
    },
    color::RgbColor,
    package::codec,
};
use layer_text::{
    AreaSources, CaretPos, ComposeInput, Composer, EditMap, FontOrigin, MemoryFontSource,
    MoveDirection, MoveUnit, Outcome, Work, encode_text_result,
};
use std::path::PathBuf;
use std::sync::{Arc, atomic::AtomicBool};

fn load_kit_font(rel: &str) -> Arc<[u8]> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../layer-ui-kit/fonts")
        .join(rel);
    Arc::from(std::fs::read(path).expect("kit font readable"))
}

fn test_fonts() -> MemoryFontSource {
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(
        load_kit_font("adwaita-sans/AdwaitaSans-Regular.ttf"),
        0,
        Some("adwaita-sans"),
        FontOrigin::Library,
        true,
    );
    fonts.add_font_bytes(
        load_kit_font("noto-sans-cjk/NotoSansCJK-VF-Subset.otf"),
        0,
        Some("noto-sans-cjk"),
        FontOrigin::Library,
        true,
    );
    fonts
}

fn make_story(
    text: &str,
    family: &str,
    lang: &str,
    size: f64,
    writing: WritingMode,
    leading: Option<Length>,
) -> Story {
    let desc = FontDescriptor::new(vec![Arc::from(family)]);
    let cs = CharStyle {
        face: 0,
        size: Some(size),
        language: Some(Arc::from(lang)),
        leading,
        ..CharStyle::new(0)
    };
    let para_count = text.bytes().filter(|&b| b == b'\n').count() + 1;
    let runs = if text.is_empty() {
        Vec::new()
    } else {
        vec![(text.len() as u64, 0u64)]
    };
    Story {
        text: Arc::from(text),
        fonts: vec![desc].into(),
        chars: vec![cs].into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: runs.into(),
        para_rows: vec![(0, 0); para_count].into(),
        spans: Vec::new().into(),
        writing: Some(writing),
        next_mark: Some(1),
    }
}

fn rect_geo(x0: f64, y0: f64, x1: f64, y1: f64) -> Arc<PathGeometry> {
    Arc::new(
        PathGeometry::new(vec![Subpath::new(
            &[
                Anchor::corner([x0, y0]),
                Anchor::corner([x1, y0]),
                Anchor::corner([x1, y1]),
                Anchor::corner([x0, y1]),
            ],
            true,
        )])
        .unwrap(),
    )
}

fn oval_geo(cx: f64, cy: f64, rx: f64, ry: f64) -> Arc<PathGeometry> {
    let body = BalloonBody {
        key: 1,
        frame: [cx - rx, cy - ry, 2.0 * rx, 2.0 * ry],
        rotation: 0.0,
        pin: [cx, cy],
        scale: 1.0,
        kind: BalloonBodyKind::Ellipse,
    };
    Arc::new(body.outline().unwrap().0)
}

fn l_shape_geo() -> Arc<PathGeometry> {
    Arc::new(
        PathGeometry::new(vec![Subpath::new(
            &[
                Anchor::corner([0.0, 0.0]),
                Anchor::corner([200.0, 0.0]),
                Anchor::corner([200.0, 100.0]),
                Anchor::corner([100.0, 100.0]),
                Anchor::corner([100.0, 200.0]),
                Anchor::corner([0.0, 200.0]),
            ],
            true,
        )])
        .unwrap(),
    )
}

fn owned(geo: Arc<PathGeometry>) -> Operand {
    Operand::Owned {
        geometry: geo,
        rule: FillRule::NonZero,
        transform: Affine64::default(),
    }
}

fn compose_ok(
    story: Story,
    frame: Frame,
    sources: Option<Arc<AreaSources>>,
    fonts: &MemoryFontSource,
) -> layer_text::Proposal {
    let mut composer = Composer::new();
    let mut input = ComposeInput::new(Arc::new(story), Arc::new(frame));
    if let Some(s) = sources {
        input = input.with_area_sources(s);
    }
    match composer.compose(&input, fonts, &mut Work::default()) {
        Outcome::Ready(p) => *p,
        other => panic!("expected Ready, got {other:?}"),
    }
}

#[test]
fn oval_with_disk_and_edges_padding_keeps_every_cluster_inside() {
    let fonts = test_fonts();
    let (cx, cy, rx, ry) = (150.0, 90.0, 140.0, 80.0);
    let pad = 12.0;
    let words = "Inside a smooth oval speech balloon every line wraps cleanly around the curved wall without poking outside.";
    let story = make_story(words, "Adwaita Sans", "en", 15.0, WritingMode::HorizontalTb, None);
    let frame = Frame::area(vec![Region {
        operands: vec![owned(oval_geo(cx, cy, rx, ry))].into(),
        padding: Padding::Disk(pad),
    }]);

    let prop = compose_ok(story.clone(), frame.clone(), None, &fonts);
    assert_eq!(prop.result.consumed.len as usize, words.len());
    assert!(prop.result.fragments.len() >= 3);
    let (obj, tid) = VectorObject::default()
        .with_text(&story, &frame, &prop.result, &[], Affine64::default())
        .expect("layer-core validates composed area TextResult");
    assert!(obj.text_item(tid).is_some());

    for cl in prop.result.clusters.iter() {
        let frag = &prop.result.fragments[cl.fragment as usize];
        let s = cl.source.base.start as usize;
        let e = s + cl.source.base.len as usize;
        if words[s..e].trim().is_empty() {
            continue;
        }
        let corners = [
            [cl.origin[0], cl.origin[1] - frag.ascent],
            [cl.origin[0] + cl.advance[0], cl.origin[1] - frag.ascent],
            [cl.origin[0] + cl.advance[0], cl.origin[1] + frag.descent],
            [cl.origin[0], cl.origin[1] + frag.descent],
        ];
        for [x, y] in corners {
            let nx = (x - cx) / (rx - pad + 1.5);
            let ny = (y - cy) / (ry - pad + 1.5);
            assert!(
                nx * nx + ny * ny <= 1.0,
                "cluster {:?} corner ({x:.2}, {y:.2}) poked outside inset oval",
                &words[s..e]
            );
        }
    }

    let edge_frame = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 200.0, 120.0))].into(),
        padding: Padding::Edges([24.0, 14.0, 10.0, 18.0]),
    }]);
    let edge_prop = compose_ok(
        make_story(
            "One two three four five six seven eight nine ten eleven twelve",
            "Adwaita Sans",
            "en",
            14.0,
            WritingMode::HorizontalTb,
            None,
        ),
        edge_frame,
        None,
        &fonts,
    );
    for cl in edge_prop.result.clusters.iter() {
        let frag = &edge_prop.result.fragments[cl.fragment as usize];
        if cl.advance[0] <= 0.0 {
            continue;
        }
        let x0 = cl.origin[0];
        let x1 = cl.origin[0] + cl.advance[0];
        let y0 = cl.origin[1] - frag.ascent;
        let y1 = cl.origin[1] + frag.descent;
        assert!(x0 >= 24.0 - 0.25 && x1 <= 190.0 + 0.25, "x bounds [{x0:.2}, {x1:.2}]");
        assert!(y0 >= 14.0 - 0.25 && y1 <= 102.0 + 0.25, "y bounds [{y0:.2}, {y1:.2}]");
    }

    let l_frame = Frame::area(vec![Region {
        operands: vec![owned(l_shape_geo())].into(),
        padding: Padding::Disk(15.0),
    }]);
    let l_prop = compose_ok(
        make_story(
            "Alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau",
            "Adwaita Sans",
            "en",
            14.0,
            WritingMode::HorizontalTb,
            None,
        ),
        l_frame,
        None,
        &fonts,
    );
    for cl in l_prop.result.clusters.iter() {
        let frag = &l_prop.result.fragments[cl.fragment as usize];
        let x1 = cl.origin[0] + cl.advance[0];
        let y1 = cl.origin[1] + frag.descent;
        if x1 > 85.0 && y1 > 85.0 {
            let d = (x1 - 100.0).hypot(y1 - 100.0);
            assert!(
                d >= 14.5 || (x1 <= 100.0 && y1 <= 100.0 && d >= 14.5),
                "reflex corner disk padding violated at ({x1:.2}, {y1:.2}), dist={d:.2}"
            );
        }
    }
}

#[test]
fn holes_and_exclusions_split_rows_in_area_and_box_horizontal_and_vertical() {
    let fonts = test_fonts();
    let hole_geo = Arc::new(
        PathGeometry::new(vec![
            Subpath::new(
                &[
                    Anchor::corner([0.0, 0.0]),
                    Anchor::corner([260.0, 0.0]),
                    Anchor::corner([260.0, 140.0]),
                    Anchor::corner([0.0, 140.0]),
                ],
                true,
            ),
            Subpath::new(
                &[
                    Anchor::corner([110.0, 35.0]),
                    Anchor::corner([110.0, 105.0]),
                    Anchor::corner([150.0, 105.0]),
                    Anchor::corner([150.0, 35.0]),
                ],
                true,
            ),
        ])
        .unwrap(),
    );
    let area_hole = Frame::area(vec![Region {
        operands: vec![Operand::Owned {
            geometry: hole_geo,
            rule: FillRule::EvenOdd,
            transform: Affine64::default(),
        }]
        .into(),
        padding: Padding::Disk(0.0),
    }]);
    let words = "Left side and right side flow cleanly around a rectangular hole in the middle of the area across many short words.";
    let prop = compose_ok(
        make_story(words, "Adwaita Sans", "en", 14.0, WritingMode::HorizontalTb, None),
        area_hole,
        None,
        &fonts,
    );
    let split_row = prop
        .result
        .fragments
        .windows(2)
        .find(|w| w[0].row == w[1].row)
        .expect("hole splits at least one row into two fragments");
    assert!(split_row[0].origin[0] < 110.0 && split_row[1].origin[0] >= 150.0 - 0.5);
    for cl in prop.result.clusters.iter() {
        let frag = &prop.result.fragments[cl.fragment as usize];
        let x0 = cl.origin[0];
        let x1 = x0 + cl.advance[0];
        let y0 = cl.origin[1] - frag.ascent;
        let y1 = cl.origin[1] + frag.descent;
        let overlaps_hole = x1 > 110.5 && x0 < 149.5 && y1 > 35.5 && y0 < 104.5;
        assert!(!overlaps_hole, "cluster [{x0:.1}..{x1:.1}] x [{y0:.1}..{y1:.1}] entered hole");
    }

    let mut box_excl = Frame::box_frame(260.0, 140.0);
    box_excl.exclusions = Some(
        vec![Exclusion {
            operand: owned(rect_geo(110.0, 35.0, 150.0, 105.0)),
            distance: 10.0,
        }]
        .into(),
    );
    let box_prop = compose_ok(
        make_story(words, "Adwaita Sans", "en", 14.0, WritingMode::HorizontalTb, None),
        box_excl,
        None,
        &fonts,
    );
    assert!(box_prop.result.fragments.windows(2).any(|w| w[0].row == w[1].row));
    for cl in box_prop.result.clusters.iter() {
        let frag = &box_prop.result.fragments[cl.fragment as usize];
        let x0 = cl.origin[0];
        let x1 = x0 + cl.advance[0];
        let y0 = cl.origin[1] - frag.ascent;
        let y1 = cl.origin[1] + frag.descent;
        let dx = (110.0 - x1).max(x0 - 150.0).max(0.0);
        let dy = (35.0 - y1).max(y0 - 105.0).max(0.0);
        let dist = dx.hypot(dy);
        assert!(
            dist >= 10.0 - 0.5,
            "box cluster [{x0:.1}..{x1:.1}] x [{y0:.1}..{y1:.1}] entered exclusion+distance (dist={dist:.2})"
        );
    }

    let mut box_auto = Frame::box_frame(220.0, 40.0);
    box_auto.sizing = Some(BoxSizing::AutoBlock);
    box_auto.exclusions = Some(
        vec![Exclusion {
            operand: owned(rect_geo(80.0, 0.0, 140.0, 50.0)),
            distance: 4.0,
        }]
        .into(),
    );
    let auto_prop = compose_ok(
        make_story(words, "Adwaita Sans", "en", 14.0, WritingMode::HorizontalTb, None),
        box_auto,
        None,
        &fonts,
    );
    assert_eq!(auto_prop.result.consumed.len as usize, words.len());
    assert!(auto_prop.auto_block.is_some_and(|a| a.new_size[1] > 50.0));

    let mut v_frame = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 180.0, 240.0))].into(),
        padding: Padding::Disk(6.0),
    }]);
    v_frame.exclusions = Some(
        vec![Exclusion {
            operand: owned(rect_geo(0.0, 95.0, 180.0, 145.0)),
            distance: 5.0,
        }]
        .into(),
    );
    let ja_words = "縦書きの文章が中央の禁止領域を避けて上下に分かれて流れることを確かめます。さらに二列目も右から左へ進みます。";
    let v_prop = compose_ok(
        make_story(ja_words, "Noto Sans CJK", "ja", 16.0, WritingMode::VerticalRl, None),
        v_frame,
        None,
        &fonts,
    );
    assert!(v_prop.result.fragments.windows(2).any(|w| w[0].row == w[1].row));
    let mut prev_col_x = f64::INFINITY;
    let mut last_row = u64::MAX;
    for frag in v_prop.result.fragments.iter() {
        if frag.row != last_row {
            assert!(frag.origin[0] <= prev_col_x + 0.1, "VerticalRl columns progress right-to-left");
            prev_col_x = frag.origin[0];
            last_row = frag.row;
        }
    }
    for cl in v_prop.result.clusters.iter() {
        let y0 = cl.origin[1];
        let y1 = y0 + cl.advance[1];
        assert!(!(y1 > 90.5 && y0 < 149.5), "vertical cluster [{y0:.1}..{y1:.1}] entered exclusion");
    }
}

#[test]
fn multi_region_flow_and_f8_block_alignment_refit_at_aligned_bands() {
    let fonts = test_fonts();
    let multi = Frame::area(vec![
        Region {
            operands: vec![owned(rect_geo(0.0, 200.0, 120.0, 248.0))].into(),
            padding: Padding::Disk(0.0),
        },
        Region {
            operands: vec![owned(rect_geo(0.0, 0.0, 120.0, 120.0))].into(),
            padding: Padding::Disk(0.0),
        },
    ]);
    let words = "First region sits lower physically yet receives words before second region starts filling cleanly.";
    let prop = compose_ok(
        make_story(words, "Adwaita Sans", "en", 15.0, WritingMode::HorizontalTb, None),
        multi,
        None,
        &fonts,
    );
    assert_eq!(prop.result.consumed.len as usize, words.len());
    assert!(prop.result.fragments.iter().any(|f| f.region == 0));
    assert!(prop.result.fragments.iter().any(|f| f.region == 1));
    let first_r1 = prop.result.fragments.iter().position(|f| f.region == 1).unwrap();
    assert!(prop.result.fragments[..first_r1].iter().all(|f| f.region == 0));
    assert!(prop.result.fragments[0].origin[1] >= 200.0);
    assert!(prop.result.fragments[first_r1].origin[1] < 120.0);

    let mut split_on_center = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 260.0, 140.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    split_on_center.exclusions = Some(
        vec![Exclusion {
            operand: owned(rect_geo(100.0, 50.0, 160.0, 90.0)),
            distance: 0.0,
        }]
        .into(),
    );
    let one_line = "Left part right part";
    split_on_center.block_align = Some(BlockAlign::Start);
    let p_start = compose_ok(
        make_story(one_line, "Adwaita Sans", "en", 16.0, WritingMode::HorizontalTb, None),
        split_on_center.clone(),
        None,
        &fonts,
    );
    assert_eq!(p_start.result.fragments.len(), 1, "Start places single continuous line above exclusion");

    split_on_center.block_align = Some(BlockAlign::Center);
    let p_center = compose_ok(
        make_story(one_line, "Adwaita Sans", "en", 16.0, WritingMode::HorizontalTb, None),
        split_on_center.clone(),
        None,
        &fonts,
    );
    assert!(
        p_center.result.fragments.windows(2).any(|w| w[0].row == w[1].row),
        "Center refits at middle band and splits line around exclusion: {:?}",
        p_center.result.fragments
    );
    for cl in p_center.result.clusters.iter() {
        let frag = &p_center.result.fragments[cl.fragment as usize];
        let x0 = cl.origin[0];
        let x1 = x0 + cl.advance[0];
        let y0 = cl.origin[1] - frag.ascent;
        let y1 = cl.origin[1] + frag.descent;
        assert!(!(x1 > 100.5 && x0 < 159.5 && y1 > 50.5 && y0 < 89.5));
    }

    let mut end_oval = Frame::area(vec![Region {
        operands: vec![owned(oval_geo(120.0, 70.0, 110.0, 65.0))].into(),
        padding: Padding::Disk(6.0),
    }]);
    end_oval.block_align = Some(BlockAlign::End);
    let p_end = compose_ok(
        make_story("Bottom words", "Adwaita Sans", "en", 15.0, WritingMode::HorizontalTb, None),
        end_oval,
        None,
        &fonts,
    );
    assert!(p_end.result.fragments[0].origin[1] > 85.0, "End pushes words near bottom of oval");

    let mut just_frame = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 200.0, 140.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    just_frame.block_align = Some(BlockAlign::Justify);
    let p_just1 = compose_ok(
        make_story("Only one row", "Adwaita Sans", "en", 14.0, WritingMode::HorizontalTb, None),
        just_frame.clone(),
        None,
        &fonts,
    );
    assert!(p_just1.result.fragments[0].origin[1] < 25.0, "One row justified acts as Start");
    let p_just3 = compose_ok(
        make_story("Row one\nRow two\nRow three", "Adwaita Sans", "en", 14.0, WritingMode::HorizontalTb, None),
        just_frame,
        None,
        &fonts,
    );
    assert_eq!(p_just3.result.fragments.len(), 3);
    assert!(p_just3.result.fragments[0].origin[1] < 25.0);
    assert!(p_just3.result.fragments[2].origin[1] > 125.0);
}

#[test]
fn band_height_not_leading_governs_fit_and_baseline_step_equals_leading() {
    let fonts = test_fonts();
    let opening_20 = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 240.0, 20.0))].into(),
        padding: Padding::Disk(0.0),
    }]);

    let wide_leading = make_story(
        "Fits opening",
        "Adwaita Sans",
        "en",
        14.0,
        WritingMode::HorizontalTb,
        Some(Length::px(30.0)),
    );
    let p_fits = compose_ok(wide_leading, opening_20.clone(), None, &fonts);
    assert_eq!(p_fits.result.consumed.len as usize, "Fits opening".len());

    let tall_ideograph = make_story(
        "漢",
        "Noto Sans CJK",
        "ja",
        32.0,
        WritingMode::HorizontalTb,
        Some(Length::px(8.0)),
    );
    let p_no_fit = compose_ok(tall_ideograph, opening_20, None, &fonts);
    assert_eq!(p_no_fit.result.consumed.len, 0, "32px ideograph with 8px leading must not fit 20px opening");

    let tall_box = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 240.0, 120.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    let two_lines = make_story(
        "First\nSecond",
        "Adwaita Sans",
        "en",
        14.0,
        WritingMode::HorizontalTb,
        Some(Length::px(30.0)),
    );
    let p_step = compose_ok(two_lines, tall_box.clone(), None, &fonts);
    assert_eq!(p_step.result.fragments.len(), 2);
    let delta = p_step.result.fragments[1].origin[1] - p_step.result.fragments[0].origin[1];
    assert!((delta - 30.0).abs() < 1e-4, "baseline step must equal leading 30px, got {delta}");

    let mut ruby_story = make_story(
        "漢字",
        "Noto Sans CJK",
        "ja",
        16.0,
        WritingMode::HorizontalTb,
        Some(Length::px(18.0)),
    );
    ruby_story.spans = vec![Span {
        mark: 1,
        range: TextRange::new(0, "漢字".len() as u64),
        body: SpanBody::Reading(ReadingSpan {
            pairs: vec![
                ReadingPair { base_len: "漢".len() as u64, text: Arc::from("かん") },
                ReadingPair { base_len: "字".len() as u64, text: Arc::from("じ") },
            ]
            .into(),
            layout: None,
            style: None,
            side: None,
            overhang: None,
        }),
    }]
    .into();
    let opening_22 = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 200.0, 22.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    let p_ruby_tight = compose_ok(ruby_story.clone(), opening_22, None, &fonts);
    assert_eq!(p_ruby_tight.result.consumed.len, 0, "16px base + reading band exceeds 22px opening");
    let p_ruby_room = compose_ok(ruby_story, tall_box, None, &fonts);
    assert_eq!(p_ruby_room.result.consumed.len as usize, "漢字".len());
}

#[test]
fn linked_balloon_body_own_cuts_and_nonlinear_shared_group_cut_work() {
    let fonts = test_fonts();
    let black = Arc::new(Style::new(vec![PaintEntry::Fill(layer_core::authored::vector::Fill {
        paint: Paint::color(layer_core::color::RgbColor::BLACK),
        unknown: None,
    })]));

    let body = BalloonBody {
        key: 1,
        frame: [20.0, 20.0, 220.0, 120.0],
        rotation: 0.0,
        pin: [130.0, 80.0],
        scale: 1.0,
        kind: BalloonBodyKind::Ellipse,
    };
    let recipe = BalloonRecipe {
        next_key: 2,
        bodies: vec![body.clone()].into(),
        tails: Vec::new().into(),
    };
    let (body_geo, _) = body.outline().unwrap();
    let mut balloon_path = PathItem::new(ItemId(10), Arc::new(body_geo), black.clone());
    balloon_path.balloon = Some(Arc::new(recipe));
    balloon_path.clip = Some(Arc::new(((*rect_geo(20.0, 20.0, 160.0, 140.0)).clone(), FillRule::NonZero)));

    let extra_path = PathItem::new(ItemId(11), rect_geo(165.0, 40.0, 250.0, 120.0), black.clone());

    let obj = VectorObject::from_records(vec![
        Record::Path(balloon_path),
        Record::Path(extra_path),
    ]);
    let mut frame = Frame::area(vec![Region {
        operands: vec![
            Operand::Linked { link: 0, part_key: 1 },
            Operand::Linked { link: 1, part_key: 0 },
        ]
        .into(),
        padding: Padding::Disk(4.0),
    }]);
    frame.block_align = Some(BlockAlign::Center);
    let links = [ItemId(10), ItemId(11)];
    let placement = Affine64([1.0, 0.0, 0.0, 1.0, 10.0, 5.0]);
    let sources = Arc::new(
        AreaSources::from_object(&obj, ItemId(99), &frame, placement, &links).unwrap(),
    );

    let mut story = make_story(
        "Clipped balloon left and unclipped extra right keep own cuts separate.",
        "Adwaita Sans",
        "en",
        14.0,
        WritingMode::HorizontalTb,
        None,
    );
    story.paragraphs = vec![ParagraphStyle {
        alignment: Some(TextAlign::Left),
        ..ParagraphStyle::default()
    }]
    .into();
    let prop = compose_ok(story.clone(), frame.clone(), Some(sources), &fonts);
    assert!(prop.result.consumed.len > 0);
    assert!(
        prop.result.clusters.iter().any(|c| c.origin[0] > 155.0),
        "own cut on operand 0 must not clip operand 1"
    );
    let encoded_res = layer_text::encode_text_result(&prop.result);
    assert!(!encoded_res.is_empty());

    let bend = StepOp::Bend {
        style: 1,
        vertical: false,
        bend: 0.25,
        hd: 0.0,
        vd: 0.0,
        rect: [0.0, 0.0, 220.0, 120.0],
    };
    let group_cut = (*rect_geo(0.0, 0.0, 110.0, 200.0)).clone();
    let group = GroupItem {
        id: ItemId(20),
        name: None,
        placement: Affine64::default(),
        opacity: 1.0,
        hidden: false,
        locked: false,
        clip: Some(Arc::new((group_cut, FillRule::NonZero))),
        steps: Some(Arc::new(StepList::new(vec![
            StepEntry::Contents { unknown: None },
            StepEntry::Map { op: Arc::new(bend.clone()), unknown: None },
        ]))),
        unknown: None,
    };
    let area_path = PathItem::new(ItemId(21), rect_geo(0.0, 0.0, 220.0, 120.0), black);
    let dummy_frame = Frame::area(vec![Region {
        operands: vec![Operand::Linked { link: 0, part_key: 0 }].into(),
        padding: Padding::Disk(0.0),
    }]);
    let mut text_item = layer_core::authored::text::TextItem::new(
        ItemId(22),
        0,
        1,
        dummy_frame.canonical_encode().unwrap().into(),
    );
    text_item.links = vec![ItemId(21)].into();
    let grouped_obj = VectorObject::from_records(vec![
        Record::Group(group),
        Record::Path(area_path),
        Record::Text(Box::new(text_item)),
        Record::End,
    ]);
    let nl_sources = Arc::new(
        AreaSources::from_object(
            &grouped_obj,
            ItemId(22),
            &dummy_frame,
            Affine64::default(),
            &[ItemId(21)],
        )
        .unwrap(),
    );
    let nl_story = make_story(
        "Forward mapped cut after bend keeps all text inside left half",
        "Adwaita Sans",
        "en",
        14.0,
        WritingMode::HorizontalTb,
        None,
    );
    let nl_prop = compose_ok(nl_story, dummy_frame, Some(nl_sources), &fonts);
    let plane_map = layer_core::authored::vector::map::PlaneMap::new(&bend).unwrap();
    assert!(nl_prop.result.clusters.len() > 5);
    for cl in nl_prop.result.clusters.iter() {
        let mapped_end = plane_map.map([cl.origin[0] + cl.advance[0], cl.origin[1]]).unwrap();
        assert!(
            mapped_end[0] <= 111.5,
            "forward-mapped cluster point {mapped_end:?} exceeded bent group cut x <= 110"
        );
    }
}

#[test]
fn rtl_split_row_fills_rightmost_interval_first_and_vertical_lr_progresses_left_to_right() {
    let fonts = test_fonts();
    let mut rtl_frame = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 260.0, 100.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    rtl_frame.exclusions = Some(
        vec![Exclusion {
            operand: owned(rect_geo(110.0, 0.0, 150.0, 100.0)),
            distance: 0.0,
        }]
        .into(),
    );
    let mut rtl_story = make_story(
        "FirstSecond ThirdFourth",
        "Adwaita Sans",
        "ar",
        14.0,
        WritingMode::HorizontalTb,
        None,
    );
    rtl_story.paragraphs = vec![ParagraphStyle {
        direction: Some(layer_core::authored::text::TextDirection::Rtl),
        ..ParagraphStyle::default()
    }]
    .into();
    let rtl_prop = compose_ok(rtl_story, rtl_frame, None, &fonts);
    let split = rtl_prop
        .result
        .fragments
        .windows(2)
        .find(|w| w[0].row == w[1].row)
        .expect("RTL row splits around center exclusion");
    assert!(
        split[0].origin[0] > split[1].origin[0],
        "RTL fills rightmost interval first: {:?}",
        [split[0].origin, split[1].origin]
    );

    let vlr_frame = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 180.0, 100.0))].into(),
        padding: Padding::Disk(6.0),
    }]);
    let vlr_prop = compose_ok(
        make_story(
            "縦書き左から右へ列が進むことを確認するための十分に長い日本語の文章です。",
            "Noto Sans CJK",
            "ja",
            16.0,
            WritingMode::VerticalLr,
            None,
        ),
        vlr_frame,
        None,
        &fonts,
    );
    assert!(vlr_prop.result.fragments.len() >= 2);
    assert!(
        vlr_prop.result.fragments[1].origin[0] > vlr_prop.result.fragments[0].origin[0],
        "VerticalLr columns progress left-to-right"
    );
}

#[test]
fn box_with_far_exclusion_matches_plain_box_lines_exactly() {
    let fonts = test_fonts();
    let story = make_story(
        "The first lines in a box sit at the height of the letter d, identical with or without a distant exclusion.",
        "Adwaita Sans",
        "en",
        16.0,
        WritingMode::HorizontalTb,
        None,
    );
    for (align, excl_rect) in [
        (BlockAlign::Start, [0.0, 165.0, 240.0, 180.0]),
        (BlockAlign::Center, [0.0, 165.0, 240.0, 180.0]),
        (BlockAlign::End, [0.0, 200.0, 240.0, 220.0]),
        (BlockAlign::Justify, [0.0, 200.0, 240.0, 220.0]),
    ] {
        let mut plain = Frame::box_frame(240.0, 180.0);
        plain.block_align = Some(align);
        let mut with_far_excl = plain.clone();
        with_far_excl.exclusions = Some(
            vec![Exclusion {
                operand: owned(rect_geo(excl_rect[0], excl_rect[1], excl_rect[2], excl_rect[3])),
                distance: 0.0,
            }]
            .into(),
        );
        let p_plain = compose_ok(story.clone(), plain, None, &fonts);
        let p_excl = compose_ok(story.clone(), with_far_excl, None, &fonts);
        assert_eq!(p_plain.result.fragments.len(), p_excl.result.fragments.len(), "{align:?}");
        for (a, b) in p_plain.result.fragments.iter().zip(p_excl.result.fragments.iter()) {
            assert_eq!(a.source, b.source, "{align:?}");
            assert!((a.origin[0] - b.origin[0]).abs() < 1e-6 && (a.origin[1] - b.origin[1]).abs() < 1e-6, "{align:?}: {:?} vs {:?}", a.origin, b.origin);
        }
    }
}

fn diamond_geo(cx: f64, cy: f64, rx: f64, ry: f64) -> Arc<PathGeometry> {
    Arc::new(
        PathGeometry::new(vec![Subpath::new(
            &[
                Anchor::corner([cx, cy - ry]),
                Anchor::corner([cx + rx, cy]),
                Anchor::corner([cx, cy + ry]),
                Anchor::corner([cx - rx, cy]),
            ],
            true,
        )])
        .unwrap(),
    )
}

fn frag_text<'a>(story: &'a Story, frag: &layer_core::authored::text::ResultFragment) -> &'a str {
    let s = frag.source.base.start as usize;
    let e = frag.source.base.end().unwrap_or(frag.source.base.start) as usize;
    &story.text[s..e]
}

fn frag_visible_width(prop: &layer_text::Proposal, frag_idx: usize) -> f64 {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    for cl in prop.result.clusters.iter() {
        if cl.fragment as usize != frag_idx || cl.source.aux.is_some() {
            continue;
        }
        min_x = min_x.min(cl.origin[0]);
        max_x = max_x.max(cl.origin[0] + cl.advance[0]);
    }
    if min_x.is_finite() { max_x - min_x } else { 0.0 }
}

#[test]
fn even_lines_balance_in_oval_split_shape_and_with_f8_center() {
    let fonts = test_fonts();
    let text = "We have been over this ridge twice already, and I am telling you the pond was right here!";

    for block_align in [BlockAlign::Start, BlockAlign::Center] {
        let mut frame = Frame::area(vec![Region {
            operands: vec![owned(oval_geo(120.0, 70.0, 120.0, 70.0))].into(),
            padding: Padding::Disk(8.0),
        }]);
        frame.block_align = Some(block_align);

        let mut ord_story = make_story(text, "Adwaita Sans", "en", 13.0, WritingMode::HorizontalTb, None);
        ord_story.paragraphs[0].alignment = Some(TextAlign::Center);
        ord_story.paragraphs[0].breaks = Some(LineBreaks::Ordinary);
        let mut even_story = ord_story.clone();
        even_story.paragraphs[0].breaks = Some(LineBreaks::Even);

        let ord = compose_ok(ord_story, frame.clone(), None, &fonts);
        let even = compose_ok(even_story, frame, None, &fonts);
        assert_eq!(ord.result.consumed.len as usize, text.len());
        assert_eq!(even.result.consumed.len as usize, text.len());
        assert_eq!(ord.result.fragments.len(), even.result.fragments.len());
        assert!(even.result.fragments.len() >= 3);

        let ord_last = frag_visible_width(&ord, ord.result.fragments.len() - 1);
        let even_last = frag_visible_width(&even, even.result.fragments.len() - 1);
        assert!(
            even_last > ord_last + 10.0,
            "{block_align:?}: even lines should lift short last line ({ord_last:.1} -> {even_last:.1})"
        );

        for cl in even.result.clusters.iter() {
            let frag = &even.result.fragments[cl.fragment as usize];
            for (x, y) in [
                (cl.origin[0], cl.origin[1] - frag.ascent),
                (cl.origin[0] + cl.advance[0], cl.origin[1] + frag.descent),
            ] {
                let d = ((x - 120.0) / 112.5).powi(2) + ((y - 70.0) / 62.5).powi(2);
                assert!(d <= 1.03, "{block_align:?}: cluster ({x:.1},{y:.1}) left padded oval");
            }
        }
    }

    let mut split_frame = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 260.0, 120.0))].into(),
        padding: Padding::Disk(4.0),
    }]);
    split_frame.exclusions = Some(
        vec![Exclusion {
            operand: owned(rect_geo(115.0, 20.0, 145.0, 75.0)),
            distance: 4.0,
        }]
        .into(),
    );
    let split_text = "Short words split around an obstacle cleanly across pieces and balance well.";
    let mut ord_s = make_story(split_text, "Adwaita Sans", "en", 14.0, WritingMode::HorizontalTb, None);
    ord_s.paragraphs[0].breaks = Some(LineBreaks::Ordinary);
    let mut even_s = ord_s.clone();
    even_s.paragraphs[0].breaks = Some(LineBreaks::Even);
    let ord_p = compose_ok(ord_s, split_frame.clone(), None, &fonts);
    let even_p = compose_ok(even_s, split_frame, None, &fonts);
    assert_eq!(even_p.result.consumed.len as usize, split_text.len());
    assert!(even_p.result.fragments.windows(2).any(|w| w[0].row == w[1].row));
    let ord_last = frag_visible_width(&ord_p, ord_p.result.fragments.len() - 1);
    let even_last = frag_visible_width(&even_p, even_p.result.fragments.len() - 1);
    assert!(even_last >= ord_last, "split even last piece {even_last:.1} >= greedy {ord_last:.1}");
}

#[test]
fn narrow_tip_skipped_for_intact_word_and_split_row_tries_next_interval_first() {
    let fonts = test_fonts();

    let diamond = Frame::area(vec![Region {
        operands: vec![owned(diamond_geo(100.0, 100.0, 100.0, 100.0))].into(),
        padding: Padding::Disk(2.0),
    }]);
    let s_word = make_story("Balloon", "Adwaita Sans", "en", 16.0, WritingMode::HorizontalTb, None);
    let p_diamond = compose_ok(s_word.clone(), diamond, None, &fonts);
    assert_eq!(p_diamond.result.fragments.len(), 1, "intact word skips narrow top tip");
    assert_eq!(frag_text(&s_word, &p_diamond.result.fragments[0]), "Balloon");

    let mut split_frame = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 220.0, 80.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    split_frame.exclusions = Some(
        vec![Exclusion {
            operand: owned(rect_geo(25.0, 0.0, 75.0, 80.0)),
            distance: 0.0,
        }]
        .into(),
    );
    let p_split = compose_ok(s_word.clone(), split_frame, None, &fonts);
    assert_eq!(p_split.result.fragments.len(), 1);
    assert!(
        p_split.result.fragments[0].origin[0] >= 74.5,
        "intact word tries wider next interval on split row first: {:?}",
        p_split.result.fragments[0].origin
    );
    assert_eq!(frag_text(&s_word, &p_split.result.fragments[0]), "Balloon");

    let two_regions = Frame::area(vec![
        Region {
            operands: vec![owned(rect_geo(0.0, 0.0, 30.0, 60.0))].into(),
            padding: Padding::Disk(0.0),
        },
        Region {
            operands: vec![owned(rect_geo(50.0, 0.0, 200.0, 60.0))].into(),
            padding: Padding::Disk(0.0),
        },
    ]);
    let p_two = compose_ok(s_word.clone(), two_regions, None, &fonts);
    assert_eq!(p_two.result.fragments.len(), 1);
    assert_eq!(p_two.result.fragments[0].region, 1);
    assert_eq!(frag_text(&s_word, &p_two.result.fragments[0]), "Balloon");
}

#[test]
fn overlong_word_emergency_breaks_keep_safe_boundaries_and_korean_words_mode() {
    let fonts = test_fonts();

    let narrow = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 48.0, 200.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    let long_word = "Supercalifragilistic";
    let mut s_pair = make_story(long_word, "Adwaita Sans", "en", 14.0, WritingMode::HorizontalTb, None);
    let p_plain = compose_ok(s_pair.clone(), narrow.clone(), None, &fonts);
    assert_eq!(p_plain.result.consumed.len as usize, long_word.len());
    assert!(p_plain.result.fragments.len() >= 3);
    let first_break = p_plain.result.fragments[0].source.base.end().unwrap();
    let prev_char_start = long_word[..first_break as usize]
        .char_indices()
        .next_back()
        .unwrap()
        .0 as u64;
    let next_char_end = first_break
        + long_word[first_break as usize..]
            .chars()
            .next()
            .unwrap()
            .len_utf8() as u64;
    s_pair.spans = vec![Span {
        mark: 1,
        range: TextRange::new(prev_char_start, next_char_end - prev_char_start),
        body: SpanBody::Pair(PairSpan {
            seam: first_break - prev_char_start,
            kern: Some(Length::px(0.0)),
        }),
    }]
    .into();
    let p_pair = compose_ok(s_pair, narrow.clone(), None, &fonts);
    assert_eq!(p_pair.result.consumed.len as usize, long_word.len());
    assert!(
        p_pair
            .result
            .fragments
            .iter()
            .all(|f| f.source.base.end().unwrap() != first_break),
        "emergency break must not split S7.0 pair seam at byte {first_break}"
    );

    let tiny = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 2.0, 80.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    let p_tiny = compose_ok(
        make_story("Word", "Adwaita Sans", "en", 16.0, WritingMode::HorizontalTb, None),
        tiny,
        None,
        &fonts,
    );
    assert_eq!(p_tiny.result.consumed.len, 0);
    assert!(p_tiny.result.fragments.is_empty());

    let ar_ttf = build_test_ttf("ArArea", 1000, 800, -200, &[('\u{0628}', 700, true), ('\u{0627}', 700, true)]);
    let mut ar_fonts = MemoryFontSource::new();
    ar_fonts.add_font_bytes(ar_ttf, 0, Some("ar-area"), FontOrigin::Library, false);

    let ar_joined = "بببببببب";
    let mut s_ar = make_story(ar_joined, "ArArea", "ar", 14.0, WritingMode::HorizontalTb, None);
    s_ar.paragraphs[0].direction = Some(TextDirection::Rtl);
    let narrow_ar = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 35.0, 120.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    let p_ar = compose_ok(s_ar, narrow_ar, None, &ar_fonts);
    assert_eq!(p_ar.result.consumed.len, 0, "connected Arabic cursive join must not split mid-join");

    let ar_break_after_alef = "بببابببا";
    let mut s_ar2 = make_story(ar_break_after_alef, "ArArea", "ar", 14.0, WritingMode::HorizontalTb, None);
    s_ar2.paragraphs[0].direction = Some(TextDirection::Rtl);
    let mid_ar = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 45.0, 120.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    let p_ar2 = compose_ok(s_ar2.clone(), mid_ar, None, &ar_fonts);
    assert_eq!(p_ar2.result.consumed.len as usize, ar_break_after_alef.len());
    assert_eq!(p_ar2.result.fragments.len(), 2);
    assert_eq!(frag_text(&s_ar2, &p_ar2.result.fragments[0]), "بببا");
    assert_eq!(frag_text(&s_ar2, &p_ar2.result.fragments[1]), "بببا");

    let ja_text = "漢字漢字。";
    let mut s_ja = make_story(ja_text, "Noto Sans CJK", "ja", 16.0, WritingMode::VerticalRl, None);
    s_ja.spans = vec![Span {
        mark: 1,
        range: TextRange::new(0, "漢字".len() as u64),
        body: SpanBody::Reading(ReadingSpan {
            pairs: vec![ReadingPair {
                base_len: "漢字".len() as u64,
                text: Arc::from("かんじ"),
            }]
            .into(),
            layout: None,
            style: None,
            side: None,
            overhang: None,
        }),
    }]
    .into();
    let narrow_ja = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 140.0, 38.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    let p_ja = compose_ok(s_ja.clone(), narrow_ja, None, &fonts);
    let base_frags: Vec<_> = p_ja
        .result
        .fragments
        .iter()
        .filter(|f| f.source.aux.is_none())
        .collect();
    assert_eq!(frag_text(&s_ja, base_frags[0]), "漢字", "reading pair must not split across columns");
    for f in &base_frags {
        let t = frag_text(&s_ja, f);
        assert!(!t.starts_with('。'), "closer punctuation must not start line: {t:?}");
    }

    let up_text = "12あいう";
    let mut s_up = make_story(up_text, "Noto Sans CJK", "ja", 16.0, WritingMode::VerticalRl, None);
    s_up.spans = vec![Span {
        mark: 1,
        range: TextRange::new(0, 2),
        body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }),
    }]
    .into();
    let narrow_up = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 120.0, 24.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    let p_up = compose_ok(s_up.clone(), narrow_up, None, &fonts);
    assert_eq!(frag_text(&s_up, &p_up.result.fragments[0]), "12");

    let ko_word = "대한민국만세";
    let mut s_ko = make_story(ko_word, "Noto Sans CJK", "ko", 16.0, WritingMode::HorizontalTb, None);
    s_ko.paragraphs[0].korean_breaks = Some(KoreanBreaks::Words);
    let narrow_ko = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 40.0, 160.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    let p_ko = compose_ok(s_ko.clone(), narrow_ko, None, &fonts);
    assert_eq!(p_ko.result.consumed.len as usize, ko_word.len());
    assert!(p_ko.result.fragments.len() >= 2, "overlong Korean word splits across syllables in words mode");
    let joined: String = p_ko.result.fragments.iter().map(|f| frag_text(&s_ko, f)).collect();
    assert_eq!(joined, ko_word);
}

#[test]
fn f12_shrink_scales_em_lengths_only_keeps_px_and_respects_min_limit_with_overset() {
    let fonts = test_fonts();

    let text = "Speech balloon text shrinks smoothly inside a tight oval while explicit pixel leading stays fixed.";
    let mut story = make_story(text, "Adwaita Sans", "en", 18.0, WritingMode::HorizontalTb, Some(Length::px(22.0)));
    story.chars[0].tracking = Some(Length::em(0.05));

    let mut oval = Frame::area(vec![Region {
        operands: vec![owned(oval_geo(110.0, 65.0, 110.0, 65.0))].into(),
        padding: Padding::Disk(8.0),
    }]);
    oval.fit = Some(FrameFit {
        mode: FitMode::Shrink,
        min_ratio: 0.4,
        max_ratio: 1.0,
    });

    let prop = compose_ok(story.clone(), oval.clone(), None, &fonts);
    assert_eq!(prop.result.consumed.len as usize, text.len());
    assert!(prop.result.fit >= 0.4 && prop.result.fit < 0.99, "expected shrink ratio < 1, got {}", prop.result.fit);
    assert!(prop.result.fragments.len() >= 2);
    let step = prop.result.fragments[1].origin[1] - prop.result.fragments[0].origin[1];
    assert!((step - 22.0).abs() < 0.05, "explicit px leading must not scale with shrink (got {step:.3})");

    let mut tight_min = oval.clone();
    tight_min.fit = Some(FrameFit {
        mode: FitMode::Shrink,
        min_ratio: 0.85,
        max_ratio: 1.0,
    });
    let overset_prop = compose_ok(story.clone(), tight_min, None, &fonts);
    assert_eq!(overset_prop.result.fit, 0.85);
    assert!((overset_prop.result.consumed.len as usize) < text.len());
    assert!(overset_prop.edit_map.overset.len > 0);

    let mut word_box = Frame::box_frame(62.0, 62.0);
    word_box.fit = Some(FrameFit {
        mode: FitMode::Shrink,
        min_ratio: 0.5,
        max_ratio: 1.0,
    });
    let s_word = make_story("Balloon", "Adwaita Sans", "en", 24.0, WritingMode::HorizontalTb, None);
    let p_word = compose_ok(s_word.clone(), word_box, None, &fonts);
    assert_eq!(p_word.result.consumed.len as usize, "Balloon".len());
    assert_eq!(p_word.result.fragments.len(), 1, "shrink keeps intact word instead of emergency-splitting");
    assert!(p_word.result.fit < 1.0 && p_word.result.fit >= 0.5);
}

#[test]
fn f12_grow_scales_linked_balloon_bodies_about_pin_once_keeps_others_fixed_and_roundtrips() {
    let fonts = test_fonts();

    let build_balloon_obj = |body_scale: f64, frame: &Frame, text_result: Option<&layer_core::authored::text::TextResult>, story: &Story| -> (VectorObject, ItemId, Vec<ItemId>) {
        let body = BalloonBody {
            key: 1,
            frame: [0.0, 0.0, 120.0, 64.0],
            rotation: 0.0,
            pin: [35.0, 20.0],
            scale: body_scale,
            kind: BalloonBodyKind::Ellipse,
        };
        let (geo, rule) = body.outline().unwrap();
        let recipe = BalloonRecipe {
            next_key: 2,
            bodies: vec![body].into(),
            tails: Vec::new().into(),
        };
        let mut path = PathItem::new(
            ItemId(10),
            Arc::new(geo),
            Arc::new(Style::new(vec![PaintEntry::Fill(layer_core::authored::vector::Fill {
                paint: Paint::color(RgbColor::WHITE),
                unknown: None,
            })])),
        );
        path.fill_rule = rule;
        path.balloon = Some(Arc::new(recipe));

        let frame_bytes = frame.canonical_encode().unwrap();
        let mut text_item = TextItem::new(ItemId(20), 0, 1, frame_bytes.into());
        text_item.links = vec![ItemId(10)].into();
        let base = VectorObject::from_records(vec![
            Record::Path(path),
            Record::Text(Box::new(text_item)),
        ]);
        let story_bytes = story.canonical_encode().unwrap();
        let res_bytes = text_result.map(encode_text_result).unwrap_or_default();
        let obj = VectorObject::with_slots(
            base.chunks().to_vec(),
            Arc::from([
                Slot::TextStory(Resource::from(story_bytes)),
                Slot::TextResult(Resource::from(res_bytes)),
            ]),
        );
        (obj, ItemId(20), vec![ItemId(10)])
    };

    let text = "A speech balloon grows around its pin until every word fits cleanly inside.";
    let mut story = make_story(text, "Adwaita Sans", "en", 15.0, WritingMode::HorizontalTb, None);
    story.paragraphs[0].alignment = Some(TextAlign::Center);
    story.paragraphs[0].breaks = Some(LineBreaks::Even);

    let mut grow_frame = Frame::area(vec![Region {
        operands: vec![Operand::Linked { link: 0, part_key: 1 }].into(),
        padding: Padding::Disk(8.0),
    }]);
    grow_frame.block_align = Some(BlockAlign::Center);
    grow_frame.exclusions = Some(
        vec![Exclusion {
            operand: owned(rect_geo(90.0, 10.0, 110.0, 35.0)),
            distance: 4.0,
        }]
        .into(),
    );
    grow_frame.fit = Some(FrameFit {
        mode: FitMode::Grow,
        min_ratio: 1.0,
        max_ratio: 3.0,
    });

    let (obj1, text_id, links) = build_balloon_obj(1.0, &grow_frame, None, &story);
    let src1 = AreaSources::from_object(&obj1, text_id, &grow_frame, Affine64::default(), &links).unwrap();
    let prop1 = compose_ok(story.clone(), grow_frame.clone(), Some(Arc::new(src1)), &fonts);
    assert_eq!(prop1.result.consumed.len as usize, text.len());
    assert!(prop1.result.fit > 1.05 && prop1.result.fit < 3.0, "expected growth ratio in (1, 3), got {}", prop1.result.fit);
    for cl in prop1.result.clusters.iter() {
        let s = cl.source.base.start as usize;
        let e = (cl.source.base.start + cl.source.base.len) as usize;
        if text[s..e].trim().is_empty() {
            continue;
        }
        let frag = &prop1.result.fragments[cl.fragment as usize];
        let x0 = cl.origin[0];
        let x1 = x0 + cl.advance[0];
        let y0 = cl.origin[1] - frag.ascent;
        let y1 = cl.origin[1] + frag.descent;
        let dx = (90.0 - x1).max(x0 - 110.0).max(0.0);
        let dy = (10.0 - y1).max(y0 - 35.0).max(0.0);
        assert!(dx.hypot(dy) >= 4.0 - 0.5, "exclusion must stay fixed while balloon grows");
    }

    let (obj_reopened, _, _) = build_balloon_obj(prop1.result.fit, &grow_frame, Some(&prop1.result), &story);
    let src_reopened = AreaSources::from_object(&obj_reopened, text_id, &grow_frame, Affine64::default(), &links).unwrap();
    let prop_reopened = compose_ok(story.clone(), grow_frame.clone(), Some(Arc::new(src_reopened)), &fonts);
    assert!(
        (prop_reopened.result.fit - prop1.result.fit).abs() < 1e-6,
        "reopened body scale {} must not become a new master (got {})",
        prop1.result.fit,
        prop_reopened.result.fit
    );

    let mut dup_frame = grow_frame.clone();
    dup_frame.regions = Some(
        vec![Region {
            operands: vec![
                Operand::Linked { link: 0, part_key: 1 },
                Operand::Linked { link: 0, part_key: 1 },
            ]
            .into(),
            padding: Padding::Disk(8.0),
        }]
        .into(),
    );
    let (obj_dup, _, _) = build_balloon_obj(1.0, &dup_frame, None, &story);
    let src_dup = AreaSources::from_object(&obj_dup, text_id, &dup_frame, Affine64::default(), &links).unwrap();
    let prop_dup = compose_ok(story.clone(), dup_frame, Some(Arc::new(src_dup)), &fonts);
    assert!(
        (prop_dup.result.fit - prop1.result.fit).abs() < 1e-6,
        "duplicate body reference must apply ratio once ({} vs {})",
        prop_dup.result.fit,
        prop1.result.fit
    );

    let mut capped_frame = grow_frame.clone();
    capped_frame.fit = Some(FrameFit {
        mode: FitMode::Grow,
        min_ratio: 1.0,
        max_ratio: 1.15,
    });
    let (obj_cap, _, _) = build_balloon_obj(1.0, &capped_frame, None, &story);
    let src_cap = AreaSources::from_object(&obj_cap, text_id, &capped_frame, Affine64::default(), &links).unwrap();
    let prop_cap = compose_ok(story.clone(), capped_frame, Some(Arc::new(src_cap)), &fonts);
    assert_eq!(prop_cap.result.fit, 1.15);
    assert!((prop_cap.result.consumed.len as usize) < text.len());
    assert!(prop_cap.edit_map.overset.len > 0);

    let doc = Document::new(
        PortableId::random(),
        400,
        300,
        DocumentNames {
            paint: "p".into(),
            paper: "bg".into(),
        },
    );
    let mut editor = Editor::new(doc);
    let (_, edit) = editor
        .document()
        .create_vector_layer_edit("Balloons", obj_reopened, None, 0)
        .expect("create vector layer edit");
    editor.perform(edit).expect("perform edit");
    let cancel = AtomicBool::new(false);
    let capture = editor.capture(1, Default::default()).expect("capture");
    let mut pkg_bytes = Vec::new();
    codec::PreparedPackage::prepare(&capture, None, &cancel)
        .expect("prepare")
        .write(&mut pkg_bytes, &cancel)
        .expect("write");
    let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(pkg_bytes)))
        .expect("backing");
    let opened = codec::open(backing, Default::default(), &cancel).expect("open");
    let codec::OpenOutcome::Candidate { artwork, .. } = opened else {
        panic!("expected clean Candidate open");
    };
    let (_, _, vo) = artwork.vectors.iter().next().unwrap();
    let loaded_text = vo
        .find(ItemId(20))
        .and_then(|p| vo.record(p))
        .and_then(Record::text)
        .expect("text item present");
    match loaded_text.state() {
        TextState::Editable { result: Some(decoded), .. } => {
            assert_eq!(decoded.fit, prop1.result.fit);
        }
        other => panic!("grown balloon must roundtrip as Editable without settling, got {other:?}"),
    }
}

#[test]
fn edit_map_split_row_and_multi_region_hit_test_carets_selection_and_arrows() {
    let fonts = test_fonts();
    let mut frame = Frame::area(vec![
        Region {
            operands: vec![owned(rect_geo(0.0, 0.0, 260.0, 96.0))].into(),
            padding: Padding::Disk(4.0),
        },
        Region {
            operands: vec![owned(rect_geo(310.0, 0.0, 460.0, 96.0))].into(),
            padding: Padding::Disk(4.0),
        },
    ]);
    frame.exclusions = Some(
        vec![Exclusion {
            operand: owned(rect_geo(110.0, 22.0, 150.0, 62.0)),
            distance: 4.0,
        }]
        .into(),
    );
    let text = "Top line goes wide across the first region. Split words flow past the center hole cleanly. Bottom line finishes region zero and spills over into region one on the right side.";
    let story = make_story(text, "Adwaita Sans", "en", 14.0, WritingMode::HorizontalTb, None);
    let prop = compose_ok(story.clone(), frame, None, &fonts);
    assert_eq!(prop.result.consumed.len as usize, text.len());

    let reopened_map = EditMap::from_result(&story, &prop.result);
    for (label, map) in [("live", &prop.edit_map), ("from_result", &reopened_map)] {
        assert!(map.row_count() < map.rows().len(), "{label}: split row means fewer logical rows than fragments");
        let split_pair = map
            .rows()
            .windows(2)
            .find(|w| w[0].row == w[1].row)
            .expect("has split row");
        let (left_f, right_f) = (&split_pair[0], &split_pair[1]);
        let split_row = left_f.row;
        let seam_off = right_f.source_range.start;

        let left_mid = [
            left_f.baseline_origin[0] + 0.5 * (left_f.inline_start + left_f.inline_end),
            left_f.baseline_origin[1],
        ];
        let right_mid = [
            right_f.baseline_origin[0] + 0.5 * (right_f.inline_start + right_f.inline_end),
            right_f.baseline_origin[1],
        ];
        let hit_l = map.hit_test(Some(&prop.result), left_mid);
        let hit_r = map.hit_test(Some(&prop.result), right_mid);
        assert!(hit_l.inside && hit_l.row == split_row, "{label}: left hit {hit_l:?}");
        assert!(hit_r.inside && hit_r.row == split_row, "{label}: right hit {hit_r:?}");
        assert!(
            hit_l.pos.offset <= seam_off && hit_r.pos.offset >= seam_off,
            "{label}: split hit offsets L={} R={} seam={seam_off}",
            hit_l.pos.offset,
            hit_r.pos.offset
        );
        assert!(
            hit_r.pos.offset > left_f.source_range.start,
            "{label}: right piece hit must not snap back to left piece"
        );

        let r1_first = map.rows().iter().find(|l| l.region == 1).expect("has region 1");
        let r1_last = map.rows().iter().rfind(|l| l.region == 1).expect("has region 1");
        let below_r1 = [
            r1_last.baseline_origin[0] + 0.5 * (r1_last.inline_start + r1_last.inline_end),
            r1_last.baseline_origin[1] + r1_last.descent + 12.0,
        ];
        let hit_r1 = map.hit_test(Some(&prop.result), below_r1);
        assert!(
            hit_r1.pos.offset >= r1_first.source_range.start,
            "{label}: click below region 1 must hit region 1, got {hit_r1:?}"
        );

        let seam_carets = map.carets_for_offset(seam_off);
        let sec = seam_carets.secondary.expect("split-row seam has primary and secondary carets");
        assert!(
            (seam_carets.primary.origin[0] - sec.origin[0]).abs() > 30.0,
            "{label}: seam carets span hole ({:.1} vs {:.1})",
            seam_carets.primary.origin[0],
            sec.origin[0]
        );

        let full_row_range = map.line_range_at(hit_r.pos);
        assert_eq!(full_row_range.start, left_f.source_range.start, "{label}");
        assert_eq!(full_row_range.end(), right_f.source_range.end(), "{label}");
        assert_eq!(map.line_start(hit_r.pos).offset, left_f.content_range.start, "{label}");
        assert_eq!(map.line_end(hit_l.pos).offset, right_f.content_range.end().unwrap(), "{label}");

        let quads = map.selection_shapes(left_f.source_range.start, right_f.source_range.end().unwrap());
        assert_eq!(quads.len(), 2, "{label}: selection across split row emits 2 separate quads");
        for q in &quads {
            let [x0, _, x1, _] = q.bounds();
            assert!(!(x1 > 107.0 && x0 < 153.0), "{label}: selection quad [{x0:.1}..{x1:.1}] crossed exclusion");
        }

        let mut pos = CaretPos::downstream(0);
        let mut saw_right_piece = false;
        let mut saw_region1 = false;
        for _ in 0..(text.len() + 64) {
            let next = map.move_letter(pos, MoveDirection::Right);
            if next == pos {
                break;
            }
            pos = next;
            if pos.offset > seam_off && pos.offset < right_f.source_range.end().unwrap() {
                saw_right_piece = true;
            }
            if pos.offset >= r1_first.source_range.start {
                saw_region1 = true;
            }
        }
        assert_eq!(pos.offset as usize, text.len(), "{label}: Right arrow reaches story end");
        assert!(saw_right_piece && saw_region1, "{label}: Right arrow visited split right piece and region 1");
        for _ in 0..(text.len() + 64) {
            let prev = map.move_letter(pos, MoveDirection::Left);
            if prev == pos {
                break;
            }
            pos = prev;
        }
        assert_eq!(pos.offset, 0, "{label}: Left arrow returns cleanly to start");

        let down_from_split = map.move_row(hit_l.pos, MoveDirection::Down, None);
        assert_eq!(
            map.row_of(down_from_split.pos),
            Some(split_row + 1),
            "{label}: Down on split row must leave split row"
        );

        let below_split = map.row(split_row + 1).expect("row below split");
        let up_right = map.move_row(
            CaretPos::downstream(below_split.source_range.start),
            MoveDirection::Up,
            Some(right_mid[0]),
        );
        assert!(
            up_right.pos.offset >= seam_off,
            "{label}: Up with right preferred_cross lands on right piece ({:?}, seam={seam_off})",
            up_right.pos
        );
        let up_left = map.move_row(
            CaretPos::downstream(below_split.source_range.start),
            MoveDirection::Up,
            Some(left_mid[0]),
        );
        assert!(
            up_left.pos.offset <= seam_off,
            "{label}: Up with left preferred_cross lands on left piece ({:?}, seam={seam_off})",
            up_left.pos
        );

        let mut row_pos = CaretPos::downstream(0);
        let mut pref = None;
        let mut visited_rows = vec![map.row_of(row_pos).unwrap()];
        for _ in 0..(map.row_count() + 4) {
            let mv = map.move_caret(row_pos, MoveDirection::Down, MoveUnit::Row, pref);
            row_pos = mv.pos;
            pref = mv.preferred_cross;
            let r = map.row_of(row_pos).unwrap();
            if visited_rows.last().copied() != Some(r) {
                visited_rows.push(r);
            }
            if row_pos.offset as usize == text.len() {
                break;
            }
        }
        assert_eq!(visited_rows.len(), map.row_count(), "{label}: Down visits every logical row across regions");
        assert!(row_pos.offset >= r1_first.source_range.start, "{label}: Down enters region 1");
    }
}

#[test]
fn edit_map_rtl_and_vertical_split_row_navigation() {
    let fonts = test_fonts();
    let ar_ttf = build_test_ttf(
        "ArNav",
        1000,
        800,
        -200,
        &[('\u{0627}', 600, true), ('\u{0628}', 600, true), (' ', 400, false)],
    );
    let mut ar_fonts = MemoryFontSource::new();
    ar_fonts.add_font_bytes(ar_ttf, 0, Some("ar-nav"), FontOrigin::Library, false);

    let mut rtl_frame = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 220.0, 90.0))].into(),
        padding: Padding::Disk(4.0),
    }]);
    rtl_frame.exclusions = Some(
        vec![Exclusion {
            operand: owned(rect_geo(95.0, 0.0, 125.0, 50.0)),
            distance: 4.0,
        }]
        .into(),
    );
    let rtl_text = "اباب اباب اباب اباب اباب اباب اباب";
    let mut rtl_story = make_story(rtl_text, "ArNav", "ar", 14.0, WritingMode::HorizontalTb, None);
    rtl_story.paragraphs[0].direction = Some(TextDirection::Rtl);
    let rtl_prop = compose_ok(rtl_story.clone(), rtl_frame, None, &ar_fonts);
    let rtl_reopened = EditMap::from_result(&rtl_story, &rtl_prop.result);
    for (label, map) in [("live", &rtl_prop.edit_map), ("from_result", &rtl_reopened)] {
        let split = map.rows().windows(2).find(|w| w[0].row == w[1].row).expect("RTL split row");
        assert!(split[0].baseline_origin[0] > split[1].baseline_origin[0], "{label}");
        let mut pos = CaretPos::downstream(0);
        let mut visited_left = false;
        for _ in 0..(rtl_text.len() + 64) {
            let next = map.move_letter(pos, MoveDirection::Left);
            if next == pos {
                break;
            }
            pos = next;
            if pos.offset >= split[1].source_range.start {
                visited_left = true;
            }
        }
        assert!(visited_left, "{label}: RTL Left traverses from right piece across hole into left piece");
        assert_eq!(pos.offset, rtl_prop.result.consumed.len, "{label}: RTL Left reaches end");
        for _ in 0..(rtl_text.len() + 64) {
            let prev = map.move_letter(pos, MoveDirection::Right);
            if prev == pos {
                break;
            }
            pos = prev;
        }
        assert_eq!(pos.offset, 0, "{label}: RTL Right returns cleanly to start");
    }

    let mut v_frame = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 160.0, 220.0))].into(),
        padding: Padding::Disk(6.0),
    }]);
    v_frame.exclusions = Some(
        vec![Exclusion {
            operand: owned(rect_geo(0.0, 85.0, 160.0, 130.0)),
            distance: 5.0,
        }]
        .into(),
    );
    let v_text = "縦書きの文章が禁止領域を避けて上下に分割され、次の列へも進みます。";
    let v_story = make_story(v_text, "Noto Sans CJK", "ja", 16.0, WritingMode::VerticalRl, None);
    let v_prop = compose_ok(v_story.clone(), v_frame, None, &fonts);
    let v_reopened = EditMap::from_result(&v_story, &v_prop.result);
    for (label, map) in [("live", &v_prop.edit_map), ("from_result", &v_reopened)] {
        let split = map.rows().windows(2).find(|w| w[0].row == w[1].row).expect("vertical split col");
        let split_col = split[0].row;
        let seam = split[1].source_range.start;

        let mut pos = CaretPos::downstream(0);
        let mut saw_bottom = false;
        for _ in 0..(v_text.len() + 64) {
            let next = map.move_letter(pos, MoveDirection::Down);
            if next == pos {
                break;
            }
            pos = next;
            if pos.offset > seam {
                saw_bottom = true;
            }
        }
        assert!(saw_bottom && pos.offset == v_prop.result.consumed.len, "{label}: vertical Down crosses split gap to end");

        let mv_left = map.move_row(CaretPos::downstream(split[0].source_range.start), MoveDirection::Left, None);
        assert_eq!(map.row_of(mv_left.pos), Some(split_col + 1), "{label}: VerticalRl Left advances to next column");

        let bot_y = split[1].baseline_origin[1] + 0.5 * (split[1].inline_start + split[1].inline_end);
        let mv_right = map.move_row(mv_left.pos, MoveDirection::Right, Some(bot_y));
        assert!(
            mv_right.pos.offset >= seam,
            "{label}: VerticalRl Right with bottom preferred_cross lands on bottom piece"
        );
    }
}

#[test]
fn speed_60_word_growing_balloon() {
    let fonts = test_fonts();
    let full_text = "We have been over this ridge twice already and I am telling you the pond was right here this morning before the fog rolled down from the northern hills and hid every trail marker along the creek bank so nobody could find the wooden bridge or the old stone lantern that used to guide travelers safely back home before sunset.";
    assert_eq!(full_text.split_whitespace().count(), 60);

    let run_bench = |label: &str, kind: BalloonBodyKind| {
        let mut frame = Frame::area(vec![Region {
            operands: vec![Operand::Linked { link: 0, part_key: 1 }].into(),
            padding: Padding::Disk(10.0),
        }]);
        frame.block_align = Some(BlockAlign::Center);
        frame.exclusions = Some(
            vec![Exclusion {
                operand: owned(oval_geo(250.0, 60.0, 28.0, 28.0)),
                distance: 6.0,
            }]
            .into(),
        );
        frame.fit = Some(FrameFit {
            mode: FitMode::Grow,
            min_ratio: 1.0,
            max_ratio: 3.0,
        });
        let frame_arc = Arc::new(frame.clone());
        let frame_bytes: Arc<[u8]> = frame.canonical_encode().unwrap().into();

        let make_sources = |scale: f64| {
            let body = BalloonBody {
                key: 1,
                frame: [0.0, 0.0, 220.0, 120.0],
                rotation: 0.0,
                pin: [110.0, 60.0],
                scale,
                kind: kind.clone(),
            };
            let (geo, rule) = body.outline().unwrap();
            let recipe = BalloonRecipe {
                next_key: 2,
                bodies: vec![body].into(),
                tails: Vec::new().into(),
            };
            let mut path = PathItem::new(
                ItemId(10),
                Arc::new(geo),
                Arc::new(Style::new(vec![PaintEntry::Fill(layer_core::authored::vector::Fill {
                    paint: Paint::color(RgbColor::WHITE),
                    unknown: None,
                })])),
            );
            path.fill_rule = rule;
            path.balloon = Some(Arc::new(recipe));
            let mut text_item = TextItem::new(ItemId(20), 0, 1, Arc::clone(&frame_bytes));
            text_item.links = vec![ItemId(10)].into();
            let obj = VectorObject::from_records(vec![Record::Path(path), Record::Text(Box::new(text_item))]);
            Arc::new(
                AreaSources::from_object(&obj, ItemId(20), &frame, Affine64::default(), &[ItemId(10)])
                    .unwrap(),
            )
        };

        let build_story = |prefix: &str| {
            let mut s = make_story(prefix, "Adwaita Sans", "en", 14.0, WritingMode::HorizontalTb, None);
            s.paragraphs[0].alignment = Some(TextAlign::Center);
            s.paragraphs[0].breaks = Some(LineBreaks::Even);
            Arc::new(s)
        };

        let mut composer = Composer::new();
        let base_len = full_text.len() - 20;
        let init_sources = make_sources(1.0);
        let init_input = ComposeInput::new(build_story(&full_text[..base_len]), Arc::clone(&frame_arc))
            .with_area_sources(init_sources);
        let Outcome::Ready(init_prop) = composer.compose(&init_input, &fonts, &mut Work::default()) else {
            panic!("{label}: warm-up compose failed");
        };
        assert!(init_prop.result.fit > 1.0);
        assert_eq!(init_prop.result.consumed.len as usize, base_len);

        let mut samples_ms = Vec::with_capacity(20);
        let mut cur_fit = init_prop.result.fit;
        let mut last_prop = init_prop;
        for end in (base_len + 1)..=full_text.len() {
            let src = make_sources(cur_fit);
            let input = ComposeInput::new(build_story(&full_text[..end]), Arc::clone(&frame_arc))
                .with_area_sources(src);
            let t0 = std::time::Instant::now();
            let Outcome::Ready(prop) = composer.compose(&input, &fonts, &mut Work::default()) else {
                panic!("{label}: compose failed at len {end}");
            };
            let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(prop.result.consumed.len as usize, end);
            assert!(prop.result.fit >= 1.0);
            cur_fit = prop.result.fit;
            last_prop = prop;
            samples_ms.push(dt_ms);
        }

        let cold_input = ComposeInput::new(build_story(full_text), Arc::clone(&frame_arc))
            .with_area_sources(make_sources(cur_fit));
        let Outcome::Ready(cold_prop) = Composer::new().compose(&cold_input, &fonts, &mut Work::default()) else {
            panic!("{label}: cold compose failed");
        };
        assert_eq!(
            encode_text_result(&last_prop.result),
            encode_text_result(&cold_prop.result),
            "{label}: warm cached result must equal cold byte-for-byte"
        );

        samples_ms.sort_by(f64::total_cmp);
        let median = samples_ms[samples_ms.len() / 2];
        let p95 = samples_ms[(samples_ms.len() * 95) / 100];
        let max = *samples_ms.last().unwrap();
        eprintln!(
            "speed_60_word_growing_balloon[{label}] (fit={cur_fit:.4}): median={median:.3} ms, p95={p95:.3} ms, max={max:.3} ms"
        );
        if !cfg!(debug_assertions) {
            assert!(
                median < 8.0 && p95 < 8.0,
                "{label} exceeded 8 ms target: median={median:.3} ms, p95={p95:.3} ms, max={max:.3} ms"
            );
        }
    };

    run_bench("ellipse+exclusion", BalloonBodyKind::Ellipse);
    run_bench("cloud+exclusion", BalloonBodyKind::Cloud { reps: 12, depth: 0.25, phase: 0.0 });
}

#[test]
fn warm_assembly_cache_matches_cold_across_split_rows_and_multi_region_areas() {
    let fonts = test_fonts();
    let frame = Arc::new(Frame {
        exclusions: Some(vec![Exclusion {
            operand: owned(rect_geo(115.0, 20.0, 165.0, 120.0)),
            distance: 4.0,
        }].into()),
        ..Frame::area(vec![
            Region { operands: vec![owned(rect_geo(0.0, 0.0, 280.0, 140.0))].into(), padding: Padding::Disk(6.0) },
            Region { operands: vec![owned(rect_geo(320.0, 0.0, 560.0, 160.0))].into(), padding: Padding::Disk(6.0) },
        ])
    });
    let mut composer = Composer::new();
    let mut p0 = String::from("First paragraph wraps around the center exclusion splitting rows into two fragments.");
    let p1 = "Second paragraph spills across both regions with unchanged words while the first changes above it.";
    let p2 = "Third paragraph stays in the second region and shifts its row numbers on every edit.";
    let mut saw_split_row = false;
    let mut saw_second_region = false;
    for extra in ["", " more", " text", " pushes", " lines", " down", " into", " region", " two!"] {
        p0.push_str(extra);
        let text = format!("{p0}\n{p1}\n{p2}");
        let story = Arc::new(make_story(&text, "Adwaita Sans", "en", 15.0, WritingMode::HorizontalTb, None));
        let Outcome::Ready(warm) = composer.compose(&ComposeInput::new(Arc::clone(&story), Arc::clone(&frame)), &fonts, &mut Work::default()) else {
            panic!("warm compose failed");
        };
        let Outcome::Ready(cold) = Composer::new().compose(&ComposeInput::new(story, Arc::clone(&frame)), &fonts, &mut Work::default()) else {
            panic!("cold compose failed");
        };
        assert_eq!(encode_text_result(&warm.result), encode_text_result(&cold.result), "wire mismatch for {extra:?}");
        assert_eq!(warm.edit_map, cold.edit_map, "edit_map mismatch for {extra:?}");
        if warm.result.fragments.windows(2).any(|w| w[0].row == w[1].row && w[0].region == w[1].region) {
            saw_split_row = true;
        }
        if warm.result.fragments.iter().any(|f| f.region == 1) {
            saw_second_region = true;
        }
    }
    assert!(saw_split_row && saw_second_region, "expected both split rows and second region");
}

#[test]
fn patterned_balloon_cores_keep_rows_unsplit_and_center_empty_caret() {
    let fonts = test_fonts();
    let make_obj = |body: BalloonBody, frame: &Frame, story: &Story| {
        let recipe = BalloonRecipe {
            next_key: body.key + 1,
            bodies: Box::from([body]),
            tails: Box::default(),
        };
        let (geo, rule) = recipe.evaluate().unwrap();
        let mut path = PathItem::new(
            ItemId(10),
            Arc::new(geo),
            Arc::new(Style::new(vec![PaintEntry::Fill(layer_core::authored::vector::Fill {
                paint: Paint::color(RgbColor::WHITE),
                unknown: None,
            })])),
        );
        path.fill_rule = rule;
        path.balloon = Some(Arc::new(recipe));
        let mut text_item = TextItem::new(ItemId(20), 0, 1, frame.canonical_encode().unwrap().into());
        text_item.links = vec![ItemId(10)].into();
        let base = VectorObject::from_records(vec![Record::Path(path), Record::Text(Box::new(text_item))]);
        let obj = VectorObject::with_slots(
            base.chunks().to_vec(),
            Arc::from([
                Slot::TextStory(Resource::from(story.canonical_encode().unwrap())),
                Slot::TextResult(Resource::from(Vec::new())),
            ]),
        );
        (obj, ItemId(20), vec![ItemId(10)])
    };

    let kinds = [
        ("cloud", BalloonBodyKind::Cloud { reps: 10, depth: 0.9, phase: 0.0 }),
        ("burst", BalloonBodyKind::Burst { reps: 12, depth: 0.25, phase: 0.0 }),
        ("wavy", BalloonBodyKind::Wavy { reps: 8, depth: 0.35, phase: 0.0 }),
    ];
    for (name, kind) in kinds {
        for (writing, rect) in [
            (WritingMode::HorizontalTb, [0.0, 0.0, 260.0, 160.0]),
            (WritingMode::VerticalRl, [0.0, 0.0, 160.0, 260.0]),
        ] {
            for (lang_tag, text, font, lang) in [
                ("latin", "Do not look down! You might fall.", "Adwaita Sans", "en"),
                ("ja", "下を見ないで！\n落ちるぞ", "Adwaita Sans", "ja"),
            ] {
                for (fit_tag, fit) in [
                    ("fixed", None),
                    ("grow", Some(FrameFit { mode: FitMode::Grow, min_ratio: 1.0, max_ratio: 4.0 })),
                ] {
                    let mut story = make_story(text, font, lang, 16.0, writing, None);
                    for p in story.paragraphs.iter_mut() {
                        p.alignment = Some(TextAlign::Center);
                    }
                    let mut frame = Frame::area(vec![Region {
                        operands: vec![Operand::Linked { link: 0, part_key: 1 }].into(),
                        padding: Padding::Disk(4.0),
                    }]);
                    frame.block_align = Some(BlockAlign::Center);
                    frame.fit = fit;
                    let body = BalloonBody {
                        key: 1,
                        frame: rect,
                        rotation: 0.2,
                        pin: [rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5],
                        scale: 1.0,
                        kind: kind.clone(),
                    };
                    let (obj, tid, links) = make_obj(body, &frame, &story);
                    let src = AreaSources::from_object(&obj, tid, &frame, Affine64::default(), &links).unwrap();
                    let prop = compose_ok(story, frame, Some(Arc::new(src)), &fonts);
                    assert!(!prop.result.fragments.is_empty(), "{name}/{writing:?}/{lang_tag}/{fit_tag}: no fragments");
                    let mut seen = std::collections::BTreeSet::new();
                    for f in prop.result.fragments.iter() {
                        assert!(
                            seen.insert((f.region, f.row)),
                            "{name}/{writing:?}/{lang_tag}/{fit_tag}: row {} split into multiple pieces: {:?}",
                            f.row,
                            prop.result.fragments
                        );
                    }
                }
            }
        }
    }

    let cloud_body = BalloonBody {
        key: 1,
        frame: [0.0, 0.0, 220.0, 128.0],
        rotation: 0.0,
        pin: [110.0, 64.0],
        scale: 1.0,
        kind: BalloonBodyKind::Cloud { reps: 10, depth: 0.9, phase: 0.0 },
    };
    let mut empty_story = make_story("", "Adwaita Sans", "en", 16.0, WritingMode::HorizontalTb, None);
    empty_story.paragraphs[0].alignment = Some(TextAlign::Center);
    let mut empty_frame = Frame::area(vec![Region {
        operands: vec![Operand::Linked { link: 0, part_key: 1 }].into(),
        padding: Padding::Disk(4.0),
    }]);
    empty_frame.block_align = Some(BlockAlign::Center);
    let (obj, tid, links) = make_obj(cloud_body.clone(), &empty_frame, &empty_story);
    let src = AreaSources::from_object(&obj, tid, &empty_frame, Affine64::default(), &links).unwrap();
    let prop = compose_ok(empty_story, empty_frame, Some(Arc::new(src)), &fonts);
    let caret = prop.edit_map.caret_at(layer_text::CaretPos::downstream(0));
    assert!(
        (caret.origin[0] - 110.0).abs() < 2.0,
        "empty centered cloud caret should stand in the middle (x=110), got {:?}",
        caret.origin
    );

    let mut ex_frame = Frame::area(vec![Region {
        operands: vec![owned(rect_geo(0.0, 0.0, 220.0, 128.0))].into(),
        padding: Padding::Disk(0.0),
    }]);
    ex_frame.exclusions = Some(vec![Exclusion {
        operand: Operand::Linked { link: 0, part_key: 1 },
        distance: 0.0,
    }].into());
    let ex_story = make_story("A B C D E F G H I J K L M N O P Q R S T U V W X Y Z", "Adwaita Sans", "en", 14.0, WritingMode::HorizontalTb, None);
    let (ex_obj, ex_tid, ex_links) = make_obj(cloud_body.clone(), &ex_frame, &ex_story);
    let ex_src = AreaSources::from_object(&ex_obj, ex_tid, &ex_frame, Affine64::default(), &ex_links).unwrap();
    let ex_prop = compose_ok(ex_story, ex_frame, Some(Arc::new(ex_src)), &fonts);
    let (cloud_geo, cloud_rule) = cloud_body.outline().unwrap();
    let mut edge = 1u32;
    let cloud_rings = layer_core::authored::vector::region::normalize_shape(
        &layer_core::authored::vector::region::flatten_geometry(&cloud_geo, cloud_rule, |p| p, 0.25, &mut edge).rings,
        cloud_rule,
    );
    for cl in ex_prop.result.clusters.iter() {
        let frag = &ex_prop.result.fragments[cl.fragment as usize];
        let mid = [cl.origin[0] + cl.advance[0] * 0.5, cl.origin[1] - (frag.ascent - frag.descent) * 0.5];
        assert!(
            !layer_core::authored::vector::region::point_in_rings(mid, &cloud_rings),
            "cloud exclusion must exclude full outline including puffs, hit at {mid:?}"
        );
    }

    let mut key0_frame = Frame::area(vec![Region {
        operands: vec![Operand::Linked { link: 0, part_key: 0 }].into(),
        padding: Padding::Disk(0.0),
    }]);
    key0_frame.block_align = Some(BlockAlign::Center);
    let key0_story = make_story(&"W ".repeat(60), "Adwaita Sans", "en", 16.0, WritingMode::HorizontalTb, None);
    let (k0_obj, k0_tid, k0_links) = make_obj(cloud_body.clone(), &key0_frame, &key0_story);
    let k0_src = AreaSources::from_object(&k0_obj, k0_tid, &key0_frame, Affine64::default(), &k0_links).unwrap();
    let k0_prop = compose_ok(key0_story.clone(), key0_frame, Some(Arc::new(k0_src)), &fonts);
    let mut key1_frame = Frame::area(vec![Region {
        operands: vec![Operand::Linked { link: 0, part_key: 1 }].into(),
        padding: Padding::Disk(0.0),
    }]);
    key1_frame.block_align = Some(BlockAlign::Center);
    let (k1_obj, k1_tid, k1_links) = make_obj(cloud_body, &key1_frame, &key0_story);
    let k1_src = AreaSources::from_object(&k1_obj, k1_tid, &key1_frame, Affine64::default(), &k1_links).unwrap();
    let k1_prop = compose_ok(key0_story, key1_frame, Some(Arc::new(k1_src)), &fonts);
    assert!(
        k0_prop.result.consumed.len > k1_prop.result.consumed.len,
        "part_key 0 must use the full cloud outline ({} vs core {})",
        k0_prop.result.consumed.len,
        k1_prop.result.consumed.len
    );

    let measure_hello = |kind: BalloonBodyKind, pad: f64| {
        let em = 40.0;
        let (w, h) = (5.5 * em, 3.2 * em);
        let mut s = make_story("Hello there", "Adwaita Sans", "en", em, WritingMode::HorizontalTb, None);
        s.paragraphs[0].alignment = Some(TextAlign::Center);
        s.paragraphs[0].breaks = Some(LineBreaks::Even);
        let mut f = Frame::area(vec![Region {
            operands: vec![Operand::Linked { link: 0, part_key: 1 }].into(),
            padding: Padding::Disk(pad),
        }]);
        f.block_align = Some(BlockAlign::Center);
        f.fit = Some(FrameFit { mode: FitMode::Grow, min_ratio: 1.0, max_ratio: 8.0 });
        let body = BalloonBody { key: 1, frame: [0.0, 0.0, w, h], rotation: 0.0, pin: [w * 0.5, h * 0.5], scale: 1.0, kind };
        let (o, t, l) = make_obj(body, &f, &s);
        let src = AreaSources::from_object(&o, t, &f, Affine64::default(), &l).unwrap();
        let p = compose_ok(s, f, Some(Arc::new(src)), &fonts);
        w * p.result.fit
    };
    let oval_w = measure_hello(BalloonBodyKind::Ellipse, 20.0);
    let cloud_w = measure_hello(BalloonBodyKind::Cloud { reps: 10, depth: 0.9, phase: 0.0 }, 8.0);
    assert!(cloud_w <= oval_w * 1.15, "cloud width {cloud_w} should stay close to oval {oval_w}");
}

#[test]
fn even_area_avoids_single_letter_edge_lines_and_falls_back_cleanly() {
    let fonts = test_fonts();
    let count_letters = |s: &str| -> usize {
        use icu_properties::{CodePointMapData, props::GeneralCategory};
        let gc = CodePointMapData::<GeneralCategory>::new();
        s.chars()
            .filter(|&c| {
                !c.is_whitespace()
                    && !matches!(
                        gc.get(c),
                        GeneralCategory::Control
                            | GeneralCategory::Format
                            | GeneralCategory::SpaceSeparator
                            | GeneralCategory::LineSeparator
                            | GeneralCategory::ParagraphSeparator
                            | GeneralCategory::ConnectorPunctuation
                            | GeneralCategory::DashPunctuation
                            | GeneralCategory::OpenPunctuation
                            | GeneralCategory::ClosePunctuation
                            | GeneralCategory::InitialPunctuation
                            | GeneralCategory::FinalPunctuation
                            | GeneralCategory::OtherPunctuation
                    )
            })
            .count()
    };
    let build_oval_obj = |w: f64, h: f64, frame: &Frame, story: &Story| {
        let body = BalloonBody {
            key: 1,
            frame: [0.0, 0.0, w, h],
            rotation: 0.0,
            pin: [w * 0.5, h * 0.5],
            scale: 1.0,
            kind: BalloonBodyKind::Ellipse,
        };
        let recipe = BalloonRecipe { next_key: 2, bodies: Box::from([body]), tails: Box::default() };
        let (geo, rule) = recipe.evaluate().unwrap();
        let mut path = PathItem::new(
            ItemId(10),
            Arc::new(geo),
            Arc::new(Style::new(vec![PaintEntry::Fill(layer_core::authored::vector::Fill {
                paint: Paint::color(RgbColor::WHITE),
                unknown: None,
            })])),
        );
        path.fill_rule = rule;
        path.balloon = Some(Arc::new(recipe));
        let mut text_item = TextItem::new(ItemId(20), 0, 1, frame.canonical_encode().unwrap().into());
        text_item.links = vec![ItemId(10)].into();
        let base = VectorObject::from_records(vec![Record::Path(path), Record::Text(Box::new(text_item))]);
        let obj = VectorObject::with_slots(
            base.chunks().to_vec(),
            Arc::from([
                Slot::TextStory(Resource::from(story.canonical_encode().unwrap())),
                Slot::TextResult(Resource::from(Vec::new())),
            ]),
        );
        (obj, ItemId(20), vec![ItemId(10)])
    };
    let assert_no_single_letter_lines = |story: &Story, res: &layer_core::authored::text::TextResult, tag: &str| {
        let mut by_para: std::collections::BTreeMap<usize, Vec<String>> = std::collections::BTreeMap::new();
        let mut para_starts = vec![0usize];
        for (i, b) in story.text.bytes().enumerate() {
            if b == b'\n' { para_starts.push(i + 1); }
        }
        for f in res.fragments.iter() {
            let s = f.source.base.start as usize;
            let e = (f.source.base.start + f.source.base.len) as usize;
            let p_idx = para_starts.partition_point(|&ps| ps <= s).saturating_sub(1);
            by_para.entry(p_idx).or_default().push(story.text[s..e].to_string());
        }
        for (p_idx, lines) in &by_para {
            if lines.len() >= 2 {
                for line in lines {
                    assert!(
                        count_letters(line) >= 2,
                        "{tag}: paragraph {p_idx} has single-letter line {line:?} in {lines:?}"
                    );
                }
            }
        }
    };

    for (tag, writing, w, h) in [
        ("ja-vertical", WritingMode::VerticalRl, 800.0, 600.0),
        ("ja-horizontal", WritingMode::HorizontalTb, 800.0, 600.0),
    ] {
        let text = "下を見ないで！\n落ちるぞ";
        let mut story = make_story(text, "Adwaita Sans", "ja", 113.0, writing, None);
        for p in story.paragraphs.iter_mut() {
            p.alignment = Some(TextAlign::Center);
            p.breaks = Some(LineBreaks::Even);
        }
        let mut frame = Frame::area(vec![Region {
            operands: vec![Operand::Linked { link: 0, part_key: 1 }].into(),
            padding: Padding::Disk(57.0),
        }]);
        frame.block_align = Some(BlockAlign::Center);
        frame.fit = Some(FrameFit { mode: FitMode::Grow, min_ratio: 1.0, max_ratio: 4.0 });
        let (obj, tid, links) = build_oval_obj(w, h, &frame, &story);
        let src = AreaSources::from_object(&obj, tid, &frame, Affine64::default(), &links).unwrap();
        let prop = compose_ok(story.clone(), frame, Some(Arc::new(src)), &fonts);
        assert_eq!(prop.result.consumed.len as usize, text.len(), "{tag}: must consume all words");
        assert_no_single_letter_lines(&story, &prop.result, tag);
    }

    {
        let text = "I am not going there";
        let mut story = make_story(text, "Adwaita Sans", "en", 20.0, WritingMode::HorizontalTb, None);
        story.paragraphs[0].alignment = Some(TextAlign::Center);
        story.paragraphs[0].breaks = Some(LineBreaks::Even);
        let mut frame = Frame::area(vec![Region {
            operands: vec![Operand::Linked { link: 0, part_key: 1 }].into(),
            padding: Padding::Disk(8.0),
        }]);
        frame.block_align = Some(BlockAlign::Center);
        frame.fit = Some(FrameFit { mode: FitMode::Grow, min_ratio: 1.0, max_ratio: 4.0 });
        let (obj, tid, links) = build_oval_obj(110.0, 95.0, &frame, &story);
        let src = AreaSources::from_object(&obj, tid, &frame, Affine64::default(), &links).unwrap();
        let prop = compose_ok(story.clone(), frame, Some(Arc::new(src)), &fonts);
        assert_eq!(prop.result.consumed.len as usize, text.len());
        assert_no_single_letter_lines(&story, &prop.result, "latin-I-oval");
    }

    for (tag, ch, writing) in [
        ("one-letter-ja", "あ", WritingMode::VerticalRl),
        ("one-letter-en", "I", WritingMode::HorizontalTb),
    ] {
        let mut story = make_story(ch, "Adwaita Sans", "ja", 24.0, writing, None);
        story.paragraphs[0].alignment = Some(TextAlign::Center);
        story.paragraphs[0].breaks = Some(LineBreaks::Even);
        let mut frame = Frame::area(vec![Region {
            operands: vec![Operand::Linked { link: 0, part_key: 1 }].into(),
            padding: Padding::Disk(6.0),
        }]);
        frame.block_align = Some(BlockAlign::Center);
        frame.fit = Some(FrameFit { mode: FitMode::Grow, min_ratio: 1.0, max_ratio: 4.0 });
        let (obj, tid, links) = build_oval_obj(120.0, 120.0, &frame, &story);
        let src = AreaSources::from_object(&obj, tid, &frame, Affine64::default(), &links).unwrap();
        let prop = compose_ok(story, frame, Some(Arc::new(src)), &fonts);
        assert_eq!(prop.result.consumed.len as usize, ch.len(), "{tag}: single-letter story must fit");
        assert_eq!(prop.result.fragments.len(), 1, "{tag}: single-letter story stays on one line");
    }

    {
        let text = "落ちるぞ";
        let mut story = make_story(text, "Adwaita Sans", "ja", 24.0, WritingMode::HorizontalTb, None);
        story.paragraphs[0].alignment = Some(TextAlign::Center);
        story.paragraphs[0].breaks = Some(LineBreaks::Even);
        let frame = Frame::area(vec![Region {
            operands: vec![owned(rect_geo(0.0, 0.0, 32.0, 400.0))].into(),
            padding: Padding::Disk(0.0),
        }]);
        let prop = compose_ok(story, frame, None, &fonts);
        assert_eq!(prop.result.consumed.len as usize, text.len(), "narrow shape fallback must still lay out all letters");
    }
}

#[test]
fn shape_never_tears_word_that_fits_whole_and_breaks_overlong_to_next_row() {
    let fonts = test_fonts();
    let star_geo = |cx: f64, cy: f64, r_out: f64, r_in: f64| -> Arc<PathGeometry> {
        let mut anchors = Vec::with_capacity(10);
        for i in 0..10 {
            let angle = -std::f64::consts::FRAC_PI_2 + (i as f64) * std::f64::consts::PI / 5.0;
            let r = if i % 2 == 0 { r_out } else { r_in };
            anchors.push(Anchor::corner([cx + r * angle.cos(), cy + r * angle.sin()]));
        }
        Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, true)]).unwrap())
    };

    enum Expect {
        StopsBefore(&'static str),
        BrokenOnePiecePerRow,
        SingleWholeLine,
    }

    let cases = [
        (
            "star-keeps-roar-whole",
            "What a mighty roar",
            18.0,
            star_geo(120.0, 120.0, 96.0, 42.0),
            6.0,
            Expect::StopsBefore("roar"),
        ),
        (
            "overlong-breaks-to-next-row-only",
            "Supercalifragilisticexpialidocious",
            18.0,
            star_geo(120.0, 120.0, 96.0, 42.0),
            6.0,
            Expect::BrokenOnePiecePerRow,
        ),
        (
            "scream-finds-widest-oval-row",
            "AAAAAAAA!",
            18.0,
            oval_geo(110.0, 70.0, 100.0, 62.0),
            8.0,
            Expect::SingleWholeLine,
        ),
    ];

    for (name, text, size, geo, pad, expect) in cases {
        let mut story = make_story(text, "Adwaita Sans", "en", size, WritingMode::HorizontalTb, None);
        story.paragraphs[0].alignment = Some(TextAlign::Center);
        story.paragraphs[0].breaks = Some(LineBreaks::Even);
        let mut frame = Frame::area(vec![Region {
            operands: vec![owned(geo)].into(),
            padding: Padding::Disk(pad),
        }]);
        frame.block_align = Some(BlockAlign::Center);
        let prop = compose_ok(story.clone(), frame, None, &fonts);
        let consumed = &text[..prop.result.consumed.len as usize];
        let frags: Vec<&str> = prop.result.fragments.iter().map(|f| frag_text(&story, f)).collect();
        match expect {
            Expect::StopsBefore(word) => {
                let word_start = text.find(word).unwrap();
                assert!(
                    (prop.result.consumed.len as usize) <= word_start,
                    "{name}: tore {word:?} — consumed={consumed:?}, frags={frags:?}"
                );
                assert!(
                    !consumed.is_empty() && consumed.trim_end().ends_with("mighty"),
                    "{name}: expected stop right before {word:?}, got consumed={consumed:?}, frags={frags:?}"
                );
            }
            Expect::BrokenOnePiecePerRow => {
                assert!(prop.result.fragments.len() >= 2, "{name}: expected broken across rows, got {frags:?}");
                let mut rows = std::collections::BTreeSet::new();
                for f in &prop.result.fragments {
                    assert!(
                        rows.insert(f.row),
                        "{name}: broken word continued into second piece of row {}: {frags:?}",
                        f.row
                    );
                }
            }
            Expect::SingleWholeLine => {
                assert_eq!(prop.result.consumed.len as usize, text.len(), "{name}: scream cut off: {frags:?}");
                assert_eq!(prop.result.fragments.len(), 1, "{name}: scream broke across lines: {frags:?}");
            }
        }
    }
}

#[test]
fn balloons_keep_words_centered_without_jumps_across_half_pixel_sweeps() {
    let fonts = test_fonts();
    let story = |text: &str, fam: &str, lang: &str, size: f64, writing: WritingMode| {
        let mut s = make_story(text, fam, lang, size, writing, None);
        s.paragraphs[0].alignment = Some(TextAlign::Center);
        s.paragraphs[0].breaks = Some(LineBreaks::Even);
        Arc::new(s)
    };
    let h_short = story("Hello there my friend", "Adwaita Sans", "en", 68.0, WritingMode::HorizontalTb);
    let h_small = story("Hello there my friend", "Adwaita Sans", "en", 28.0, WritingMode::HorizontalTb);
    let h_long = story(
        "Hello there my friend, how are you doing on this fine sunny afternoon?",
        "Adwaita Sans",
        "en",
        24.0,
        WritingMode::HorizontalTb,
    );
    let v_rl = story(
        "こんにちは友達、今日はいい天気ですね。一緒に絵を描きましょう。",
        "Capy Sans CJK",
        "ja",
        24.0,
        WritingMode::VerticalRl,
    );
    let v_lr = story(
        "こんにちは友達、今日はいい天気ですね。一緒に絵を描きましょう。",
        "Capy Sans CJK",
        "ja",
        24.0,
        WritingMode::VerticalLr,
    );
    let v_short = story("こんにちは友達！", "Capy Sans CJK", "ja", 28.0, WritingMode::VerticalRl);

    let oval = |_: f64, _: f64| BalloonBodyKind::Ellipse;
    let rounded = |w: f64, h: f64| BalloonBodyKind::RoundedRect([14.0_f64.min(w * 0.45).min(h * 0.45); 4]);
    let cloud = |_: f64, _: f64| BalloonBodyKind::Cloud { reps: 10, depth: 0.9, phase: 0.0 };
    let burst = |_: f64, _: f64| BalloonBodyKind::Burst { reps: 12, depth: 0.25, phase: 0.0 };

    let mut seen_lines = std::collections::BTreeSet::new();
    let mut sweep = |name: &str, st: &Arc<Story>, writing: WritingMode, kind: &dyn Fn(f64, f64) -> BalloonBodyKind, pad: f64, w0: f64, h0: f64, dw: f64, dh: f64| {
        let mut comp = Composer::new();
        let mut prev: Option<(Vec<(u64, u64)>, f64)> = None;
        let step_blk = if writing == WritingMode::HorizontalTb { dh.abs() } else { dw.abs() };
        for i in 0..=400 {
            let (w, h) = (w0 + dw * i as f64, h0 + dh * i as f64);
            let (geo, rule) = BalloonBody { key: 1, frame: [0.0, 0.0, w, h], rotation: 0.0, pin: [w * 0.5, h * 0.5], scale: 1.0, kind: kind(w, h) }.outline().unwrap();
            let mut frame = Frame::area(vec![Region {
                operands: vec![Operand::Owned { geometry: Arc::new(geo), rule, transform: Affine64::default() }].into(),
                padding: Padding::Disk(pad),
            }]);
            frame.block_align = Some(BlockAlign::Center);
            let Outcome::Ready(prop) = comp.compose(&ComposeInput::new(Arc::clone(st), Arc::new(frame)), &fonts, &mut Work::default()) else {
                panic!("{name} failed at {w}x{h}");
            };
            let (Some(first), Some(last)) = (prop.result.fragments.first(), prop.result.fragments.last()) else {
                prev = None;
                continue;
            };
            let (lo, hi) = match writing {
                WritingMode::HorizontalTb => (first.origin[1] - first.ascent, last.origin[1] + last.descent),
                WritingMode::VerticalRl => (last.origin[0] - last.descent, first.origin[0] + first.ascent),
                WritingMode::VerticalLr => (first.origin[0] - first.descent, last.origin[0] + last.ascent),
            };
            let shape_mid = if writing == WritingMode::HorizontalTb { h * 0.5 } else { w * 0.5 };
            let mid = 0.5 * (lo + hi);
            let sig: Vec<(u64, u64)> = prop.result.fragments.iter().map(|f| (f.source.base.start, f.source.base.len)).collect();
            seen_lines.insert(sig.len());
            assert!(
                (mid - shape_mid).abs() <= 0.5,
                "{name} at {w:.2}x{h:.2} ({} lines): mid={mid:.2} shape_mid={shape_mid:.2} err={:+.2}",
                sig.len(), mid - shape_mid
            );
            if let Some((ref ps, pm)) = prev && *ps == sig {
                assert!(
                    (mid - pm).abs() <= step_blk + 1e-6,
                    "{name} at {w:.2}x{h:.2} ({} lines): jumped {:.2} > {step_blk:.2}",
                    sig.len(), (mid - pm).abs()
                );
            }
            prev = Some((sig, mid));
        }
    };

    let z = 1.0 / 0.45;
    sweep("oval-bcorner", &h_short, WritingMode::HorizontalTb, &oval, 34.0, 240.0 * z, 170.0 * z, 0.5 * z, 0.5 * z);
    sweep("oval-h-short", &h_small, WritingMode::HorizontalTb, &oval, 14.0, 150.0, 110.0, 0.5, 0.5);
    sweep("oval-h-long", &h_long, WritingMode::HorizontalTb, &oval, 12.0, 160.0, 180.0, 0.5, 0.5);
    sweep("rounded-h", &h_long, WritingMode::HorizontalTb, &rounded, 12.0, 160.0, 180.0, 0.5, 0.5);
    sweep("cloud-h", &h_long, WritingMode::HorizontalTb, &cloud, 5.0, 200.0, 200.0, 0.5, 0.5);
    sweep("burst-h", &h_long, WritingMode::HorizontalTb, &burst, 12.0, 200.0, 200.0, 0.5, 0.5);
    sweep("oval-v-rl", &v_rl, WritingMode::VerticalRl, &oval, 12.0, 160.0, 240.0, 0.5, 0.5);
    sweep("oval-v-lr", &v_lr, WritingMode::VerticalLr, &oval, 12.0, 160.0, 240.0, 0.5, 0.5);
    sweep("oval-v-short", &v_short, WritingMode::VerticalRl, &oval, 14.0, 120.0, 160.0, 0.5, 0.5);
    sweep("rounded-v", &v_rl, WritingMode::VerticalRl, &rounded, 12.0, 160.0, 240.0, 0.5, 0.5);
    sweep("cloud-v", &v_rl, WritingMode::VerticalRl, &cloud, 5.0, 200.0, 240.0, 0.25, 0.5);
    sweep("burst-v", &v_rl, WritingMode::VerticalRl, &burst, 12.0, 180.0, 260.0, 0.5, 0.5);
    for lines in 1..=6 {
        assert!(seen_lines.contains(&lines), "expected sweep to cover {lines} lines, saw {seen_lines:?}");
    }
}
