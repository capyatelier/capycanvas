mod common;

use layer_core::authored::{
    Affine64, ArtworkCapture, CaptureCheckpoint,
    text::*,
    vector::{Anchor, Fill, Paint, PaintEntry, PathGeometry, Record, Stroke, Style, Subpath, VectorObject},
};
use layer_core::color::RgbColor;
use layer_core::package::{
    ImmutableBacking,
    codec::{OpenOutcome, PreparedPackage, open},
};
use layer_text::*;
use std::path::PathBuf;
use std::sync::{Arc, atomic::AtomicBool};

fn library_font(name: &str) -> Arc<[u8]> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/fonts/library")
        .join(name);
    font_library::library()
        .unpack(&std::fs::read(path).unwrap())
        .unwrap()
        .into()
}

fn shipped_fonts() -> MemoryFontSource {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut src = MemoryFontSource::new();
    for (bytes, id, fallback) in [
        (
            Arc::<[u8]>::from(
                std::fs::read(root.join("../layer-ui-kit/fonts/adwaita-sans/AdwaitaSans-Regular.ttf"))
                    .unwrap(),
            ),
            "adwaita-sans",
            true,
        ),
        (
            Arc::<[u8]>::from(
                std::fs::read(
                    root.join("../layer-ui-kit/fonts/noto-sans-cjk/NotoSansCJK-VF-Subset.otf"),
                )
                .unwrap(),
            ),
            "noto-sans-cjk",
            true,
        ),
        (library_font("amiri-regular.woff2"), "amiri", true),
        (library_font("eb-garamond-regular.woff2"), "eb-garamond", false),
        (library_font("noto-color-emoji.woff2"), "noto-color-emoji", true),
        (
            Arc::<[u8]>::from(std::fs::read(root.join("tests/fonts/bitmap-emoji.ttf")).unwrap()),
            "bitmap-emoji",
            false,
        ),
    ] {
        src.add_font_bytes(bytes, 0, Some(id), FontOrigin::Library, fallback)
            .unwrap();
    }
    src
}

fn color(r: f32, g: f32, b: f32, a: f32) -> RgbColor {
    let mut c = RgbColor::BLACK;
    c.rgba = [r, g, b, a];
    c
}

fn fill(paint: Paint) -> PaintEntry {
    PaintEntry::Fill(Fill { paint, unknown: None })
}

fn stroke_w(paint: Paint, width: f64) -> PaintEntry {
    PaintEntry::Stroke(Stroke {
        paint,
        width,
        cap: Default::default(),
        join: Default::default(),
        miter_limit: Stroke::DEFAULT_MITER_LIMIT,
        profile: None,
        unknown: None,
    })
}

fn stroke(paint: Paint) -> PaintEntry {
    stroke_w(paint, 3.0)
}

fn grad(box_mode: GradientBox) -> Paint {
    Paint::Gradient {
        gradient: Arc::new(Gradient {
            kind: GradientKind::Linear { start: [0.0, 0.0], end: [1.0, 0.0] },
            box_mode,
            spread: GradientSpread::Pad,
            mix: GradientMix::Srgb,
            transform: Affine64::default(),
            stops: Box::new([(0.0, RgbColor::BLACK), (1.0, color(1.0, 0.0, 0.0, 1.0))]),
        }),
        unknown: None,
    }
}

fn steps(before: Vec<PaintEntry>, after: Vec<PaintEntry>) -> Option<Arc<StepList>> {
    let mut all: Vec<StepEntry> = before.into_iter().map(StepEntry::Paint).collect();
    all.push(StepEntry::Contents { unknown: None });
    all.extend(after.into_iter().map(StepEntry::Paint));
    Some(Arc::new(StepList::new(all)))
}

fn turn(rad: f64, scale: f64) -> Option<TreatmentTransform> {
    Some(TreatmentTransform {
        scale_inline: scale,
        scale_descent: scale,
        shear: 0.0,
        turn: rad,
    })
}

fn center() -> Option<TreatmentPivot> {
    Some(TreatmentPivot {
        anchor: PivotAnchor::Center,
        inline: Length::px(0.0),
        descent: Length::px(0.0),
    })
}

fn plain(
    words: &str,
    face: &str,
    lang: &str,
    edit: impl FnOnce(&mut CharStyle),
    writing: WritingMode,
) -> Story {
    let mut c = CharStyle {
        face: 0,
        size: Some(40.0),
        language: Some(lang.into()),
        ..CharStyle::default()
    };
    edit(&mut c);
    Story::plain(
        words,
        FontDescriptor::new(vec![face.into()]),
        c,
        ParagraphStyle::default(),
        writing,
    )
    .unwrap()
}

fn circle_frame() -> Frame {
    let a = [[100.0, 0.0], [200.0, 100.0], [100.0, 200.0], [0.0, 100.0]].map(Anchor::corner);
    Frame::path(Arc::new(PathGeometry::new(vec![Subpath::new(&a, true)]).unwrap()))
}

fn compose_with(composer: &mut Composer, story: &Story, frame: &Frame, fonts: &MemoryFontSource) -> Proposal {
    match composer.compose(
        &ComposeInput::new(Arc::new(story.clone()), Arc::new(frame.clone())),
        fonts,
        &mut Work::default(),
    ) {
        Outcome::Ready(p) => *p,
        Outcome::Failed(e) => panic!("compose failed: {e:?}"),
        other => panic!("unexpected compose outcome: {other:?}"),
    }
}

fn describe_draws(draws: &[ResultDraw], instances: &[ResultInstance], clusters: &[ResultCluster], text: &str) -> String {
    draws
        .iter()
        .map(|d| match d {
            ResultDraw::Shape { coverage, paints } => {
                let parts: Vec<String> = coverage
                    .iter()
                    .map(|c| match *c {
                        CoverageRef::Instance(idx) => {
                            let inst = &instances[idx as usize];
                            if let Some(ci) = inst.cluster {
                                let cl = &clusters[ci as usize];
                                let s = cl.source.base.start as usize;
                                let e = cl.source.base.end().unwrap() as usize;
                                text[s..e].to_owned()
                            } else {
                                "deco".into()
                            }
                        }
                        CoverageRef::Image(ord) => format!("im{ord}"),
                    })
                    .collect();
                format!("S[{}]({})", parts.join("+"), paints.entries.len())
            }
            ResultDraw::Image { .. } => "Im".into(),
            ResultDraw::Group { opacity, children } => {
                format!("G{opacity}[{}]", describe_draws(children, instances, clusters, text))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn gids_of(result: &TextResult) -> Vec<u32> {
    result
        .playback
        .instances
        .iter()
        .filter_map(|i| i.glyph.map(|g| g.gid))
        .collect()
}

fn unit_spans_from_parts(text: &str, start: usize, parts: &[&str]) -> Vec<(usize, usize)> {
    let mut out = Vec::with_capacity(parts.len());
    let mut cur = start;
    for p in parts {
        assert_eq!(&text[cur..cur + p.len()], *p);
        out.push((cur, cur + p.len()));
        cur += p.len();
    }
    out
}

fn char_unit_spans(text: &str, start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (rel, ch) in text[start..end].char_indices() {
        out.push((start + rel, start + rel + ch.len_utf8()));
    }
    out
}

struct EquivCase {
    name: &'static str,
    story: Story,
    frame: Frame,
    picked: (usize, usize),
    units: Vec<(usize, usize)>,
}

fn equiv_cases() -> Vec<EquivCase> {
    let h = WritingMode::HorizontalTb;
    let v = WritingMode::VerticalRl;
    let latin = "Adwaita Sans";
    let cjk = "Noto Sans CJK JP";
    let mut out = Vec::new();
    let mut add = |name, story: Story, frame, sub: &str, parts: Option<&[&str]>| {
        let s = story.text.find(sub).unwrap();
        let e = s + sub.len();
        let units = match parts {
            Some(p) => unit_spans_from_parts(&story.text, s, p),
            None => char_unit_spans(&story.text, s, e),
        };
        assert_eq!(units.first().unwrap().0, s);
        assert_eq!(units.last().unwrap().1, e);
        out.push(EquivCase { name, story, frame, picked: (s, e), units });
    };

    add("latin", plain("xABCDy", latin, "en", |_| {}, h), Frame::point(), "ABCD", None);
    add(
        "latin tight half black",
        plain(
            "xABCDy",
            latin,
            "en",
            |c| {
                c.tracking = Some(Length::em(-0.3));
                c.paint = Some(Arc::new(Style::new(vec![fill(Paint::color(color(0.0, 0.0, 0.0, 0.5)))])));
            },
            h,
        ),
        Frame::point(),
        "ABCD",
        None,
    );
    add(
        "latin stacked",
        plain(
            "xABCDy",
            latin,
            "en",
            |c| {
                c.tracking = Some(Length::em(-0.3));
                c.overlap = Some(OverlapMode::Stacked);
            },
            h,
        ),
        Frame::point(),
        "ABCD",
        None,
    );
    add(
        "latin decorated",
        plain("xAB CDy", latin, "en", |c| c.decoration = Some(7), h),
        Frame::point(),
        "AB CD",
        None,
    );
    add(
        "latin run gradient",
        plain(
            "xABCDy",
            latin,
            "en",
            |c| c.paint = Some(Arc::new(Style::new(vec![fill(grad(GradientBox::Run))]))),
            h,
        ),
        Frame::point(),
        "ABCD",
        None,
    );
    add(
        "garamond optional ligature",
        plain("fi x office fit y", "EB Garamond", "en", |_| {}, h),
        Frame::point(),
        "office fit",
        None,
    );
    add(
        "arabic required ligature",
        plain(
            "سلام عليكم",
            "Amiri",
            "ar",
            |c| c.paint = Some(Arc::new(Style::new(vec![fill(Paint::color(color(0.0, 0.0, 0.0, 0.5)))]))),
            h,
        ),
        Frame::point(),
        "سلام",
        Some(&["س", "ل", "ا", "م"]),
    );
    add(
        "arabic decorated",
        plain("بِسْمِ سلام", "Amiri", "ar", |c| c.decoration = Some(1), h),
        Frame::point(),
        "بِسْمِ سلام",
        Some(&["بِ", "سْ", "مِ", " ", "س", "ل", "ا", "م"]),
    );
    add(
        "both directions",
        plain("abc سلام def", latin, "en", |_| {}, h),
        Frame::point(),
        "c سلام d",
        Some(&["c", " ", "س", "ل", "ا", "م", " ", "d"]),
    );
    add(
        "wrapped",
        plain("one two three four five", latin, "en", |c| c.decoration = Some(1), h),
        Frame::box_frame(150.0, 400.0),
        "two three four",
        None,
    );
    add(
        "circle",
        plain("ABCDEFG", latin, "en", |c| c.decoration = Some(1), h),
        circle_frame(),
        "BCDE",
        None,
    );
    add(
        "vertical",
        plain("第12話、東京", cjk, "ja", |_| {}, v),
        Frame::point(),
        "第12話、東",
        None,
    );
    add(
        "vertical dots",
        plain(
            "第話東京",
            cjk,
            "ja",
            |c| {
                c.emphasis = Some(Emphasis {
                    kind: EmphasisKind::Dot,
                    side: EmphasisSide::Auto,
                });
                c.decoration = Some(1);
            },
            v,
        ),
        Frame::point(),
        "話東",
        None,
    );
    let up = {
        let mut s = plain("第12話", cjk, "ja", |_| {}, v);
        s.spans = vec![Span {
            mark: 1,
            range: TextRange::new(3, 2),
            body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }),
        }]
        .into();
        s.next_mark = Some(2);
        s
    };
    add("vertical combined", up, Frame::point(), "第12話", Some(&["第", "12", "話"]));
    for (name, layout, pairs) in [
        ("reading apart", ReadingLayout::Apart, vec![(3u64, "とう"), (3, "きょう")]),
        ("reading together", ReadingLayout::Together, vec![(3, "とう"), (3, "きょう")]),
        ("reading group", ReadingLayout::Apart, vec![(6, "とうきょう")]),
        ("reading zhuyin", ReadingLayout::Zhuyin, vec![(3, "ㄉㄨㄥ"), (3, "ㄐㄧㄥ")]),
    ] {
        let pairs: Vec<ReadingPair> = pairs
            .into_iter()
            .map(|(base_len, text)| ReadingPair { base_len, text: text.into() })
            .collect();
        add(
            name,
            plain("新東京駅", cjk, "ja", |_| {}, h)
                .set_reading_range(3, 9, &pairs, layout)
                .unwrap(),
            Frame::point(),
            "東京",
            None,
        );
    }
    add(
        "color emoji",
        plain("a😀🎨b", "Noto Color Emoji", "en", |_| {}, h),
        Frame::point(),
        "😀🎨b",
        None,
    );
    add(
        "bitmap emoji",
        plain("a😀b", "BitmapEmoji", "en", |_| {}, h),
        Frame::point(),
        "😀b",
        None,
    );
    add(
        "combining marks",
        plain("xe\u{0301}a\u{0300}y", latin, "en", |_| {}, h),
        Frame::point(),
        "e\u{0301}a\u{0300}",
        Some(&["e\u{0301}", "a\u{0300}"]),
    );
    add(
        "case expansion eszett",
        plain("xßay", latin, "en", |c| c.case = Some(TextCase::Uppercase), h),
        Frame::point(),
        "ßa",
        Some(&["ß", "a"]),
    );
    add(
        "zwj emoji",
        plain("a👨\u{200d}👩\u{200d}👧b", "Noto Color Emoji", "en", |_| {}, h),
        Frame::point(),
        "👨\u{200d}👩\u{200d}👧b",
        Some(&["👨\u{200d}👩\u{200d}👧", "b"]),
    );
    out
}

fn equiv_settings() -> Vec<(&'static str, TreatmentSpan)> {
    let t = TreatmentSpan::default;
    vec![
        ("opacity", TreatmentSpan { opacity: Some(0.5), ..t() }),
        ("opacity0", TreatmentSpan { opacity: Some(0.0), ..t() }),
        ("order+1", TreatmentSpan { order: Some(1), ..t() }),
        ("order-2", TreatmentSpan { order: Some(-2), ..t() }),
        ("border", TreatmentSpan { paints: steps(vec![stroke(Paint::color(color(1.0, 0.0, 0.0, 0.5)))], vec![]), ..t() }),
        ("zero-width-stroke", TreatmentSpan { paints: steps(vec![stroke_w(Paint::color(RgbColor::BLACK), 0.0)], vec![]), ..t() }),
        ("transparent-fill", TreatmentSpan { paints: steps(vec![], vec![fill(Paint::color(color(1.0, 0.0, 0.0, 0.0)))]), ..t() }),
        ("contents-only-move", TreatmentSpan { paints: steps(vec![], vec![]), offset: Some([Length::px(2.0), Length::px(0.0)]), ..t() }),
        ("own gradient", TreatmentSpan { paints: steps(vec![], vec![fill(grad(GradientBox::OwnPiece))]), ..t() }),
        ("own+whole", TreatmentSpan { paints: steps(vec![stroke(grad(GradientBox::WholeText))], vec![fill(grad(GradientBox::OwnPiece))]), opacity: Some(0.4), ..t() }),
        ("turn", TreatmentSpan { transform: turn(0.3, 1.0), ..t() }),
        ("turn centre", TreatmentSpan { pivot: center(), transform: turn(0.3, 1.2), ..t() }),
        ("turn opacity", TreatmentSpan { transform: turn(0.3, 1.0), opacity: Some(0.5), ..t() }),
        ("move", TreatmentSpan { offset: Some([Length::em(0.1), Length::px(-4.0)]), ..t() }),
        ("move border", TreatmentSpan { offset: Some([Length::em(0.1), Length::px(-4.0)]), paints: steps(vec![stroke(grad(GradientBox::OwnPiece))], vec![]), ..t() }),
        ("turn order-1", TreatmentSpan { transform: turn(0.3, 1.0), order: Some(-1), ..t() }),
        ("hidden", TreatmentSpan { hidden: Some(true), ..t() }),
    ]
}

fn add_treatment_raw(story: &Story, range: TextRange, body: TreatmentSpan, outer_first: bool) -> Story {
    let mut out = story.clone();
    let mark = out.next_mark.unwrap_or(1);
    let new_span = Span { mark, range, body: SpanBody::Treatment(Box::new(body)) };
    let mut spans = out.spans.to_vec();
    let pos = spans
        .iter()
        .position(|s| {
            let key_new = (range.start, std::cmp::Reverse(range.len));
            let key_s = (s.range.start, std::cmp::Reverse(s.range.len));
            if outer_first { key_s >= key_new } else { key_s > key_new }
        })
        .unwrap_or(spans.len());
    spans.insert(pos, new_span);
    out.spans = spans.into();
    out.next_mark = Some(mark + 1);
    out
}

fn expand_each_with_units(story: &Story, units: &[(usize, usize)]) -> Story {
    let mut out = story.clone();
    let mut mark = out.next_mark.unwrap_or(1);
    let mut spans = Vec::new();
    for sp in out.spans.iter() {
        match &sp.body {
            SpanBody::Treatment(tr) if tr.unit == Some(TreatmentUnit::EachLetter) => {
                for &(u_s, u_e) in units {
                    let body = TreatmentSpan { unit: None, ..(**tr).clone() };
                    spans.push(Span {
                        mark,
                        range: TextRange::new(u_s as u64, (u_e - u_s) as u64),
                        body: SpanBody::Treatment(Box::new(body)),
                    });
                    mark += 1;
                }
            }
            _ => spans.push(sp.clone()),
        }
    }
    spans.sort_by_key(|s| (s.range.start, std::cmp::Reverse(s.range.len)));
    out.spans = spans.into();
    out.next_mark = Some(mark);
    out
}

fn assert_proposals_equal(label: &str, a: &Proposal, b: &Proposal) {
    assert_eq!(a.result.consumed, b.result.consumed, "{label}: consumed");
    assert_eq!(a.result.fit, b.result.fit, "{label}: fit");
    assert_eq!(a.result.faces, b.result.faces, "{label}: faces");
    assert_eq!(a.result.fragments, b.result.fragments, "{label}: fragments");
    assert_eq!(a.result.clusters, b.result.clusters, "{label}: clusters");
    assert_eq!(a.result.playback, b.result.playback, "{label}: playback");
    assert_eq!(a.result.hints, b.result.hints, "{label}: hints");
    assert_eq!(a.media, b.media, "{label}: media");
    assert_eq!(a.edit_map.overset, b.edit_map.overset, "{label}: overset");
}

fn assert_carets_follow_the_rule(label: &str, story: &Story, result: &TextResult) {
    let letters = layer_text::treat::DrawnLetters::read(story, result);
    for (cell, drawn) in letters.transforms.iter().enumerate() {
        let rule = letters.plan.cell_resolved(cell).map(|resolved| resolved.transform).unwrap_or_default();
        assert_eq!(*drawn, rule.canonical(), "{label}: letter {cell} is corrected");
    }
}

#[test]
fn each_letter_equals_per_letter_whole() {
    let fonts = shipped_fonts();
    let mut warm = Composer::new();
    type OuterEntry = (Option<TextRange>, TreatmentSpan);
    let outers: Vec<(&str, Vec<OuterEntry>)> = vec![
        ("alone", vec![]),
        ("in half", vec![(None, TreatmentSpan { opacity: Some(0.5), ..Default::default() })]),
        ("in raised", vec![(None, TreatmentSpan { order: Some(5), transform: turn(0.2, 1.0), ..Default::default() })]),
        ("in border", vec![(None, TreatmentSpan { paints: steps(vec![stroke(grad(GradientBox::OwnPiece))], vec![]), ..Default::default() })]),
        (
            "three levels",
            vec![
                (None, TreatmentSpan { order: Some(-3), ..Default::default() }),
                (None, TreatmentSpan { paints: steps(vec![stroke(Paint::color(color(0.0, 0.0, 1.0, 1.0)))], vec![]), opacity: Some(0.8), ..Default::default() }),
            ],
        ),
        (
            "equal range outer",
            vec![(Some(TextRange::new(0, 0)), TreatmentSpan { order: Some(2), opacity: Some(0.75), ..Default::default() })],
        ),
    ];

    let cases = equiv_cases();
    let settings = equiv_settings();
    let mut checked = 0usize;
    let mut cold_checked = 0usize;

    for case in &cases {
        let picked_range = TextRange::new(case.picked.0 as u64, (case.picked.1 - case.picked.0) as u64);
        let whole_range = TextRange::new(0, case.story.text.len() as u64);
        for (s_idx, (s_name, body)) in settings.iter().enumerate() {
            for (o_name, outer_stack) in &outers {
                let mut each_body = body.clone();
                each_body.unit = Some(TreatmentUnit::EachLetter);
                let mut each_story = add_treatment_raw(&case.story, picked_range, each_body, false);
                for (custom_range, outer_tr) in outer_stack.iter().rev() {
                    let r = match custom_range {
                        Some(_) => picked_range,
                        None => whole_range,
                    };
                    each_story = add_treatment_raw(&each_story, r, outer_tr.clone(), true);
                }
                let split_story = expand_each_with_units(&each_story, &case.units);

                let a = compose_with(&mut warm, &each_story, &case.frame, &fonts);
                let b = compose_with(&mut warm, &split_story, &case.frame, &fonts);
                if *s_name != "contents-only-move" && a.media.is_empty() {
                    VectorObject::default()
                        .with_text(&each_story, &case.frame, &a.result, &[], Affine64::default())
                        .unwrap_or_else(|e| panic!("each invalid {} {s_name} {o_name}: {e}", case.name));
                    VectorObject::default()
                        .with_text(&split_story, &case.frame, &b.result, &[], Affine64::default())
                        .unwrap_or_else(|e| panic!("split invalid {} {s_name} {o_name}: {e}", case.name));
                }
                let label = format!("{} / {s_name} / {o_name}", case.name);
                assert_proposals_equal(&label, &a, &b);
                assert_carets_follow_the_rule(&label, &each_story, &a.result);

                if case.name == "garamond optional ligature" {
                    let fi_cl = a
                        .result
                        .clusters
                        .iter()
                        .position(|c| c.source.aux.is_none() && c.source.base == TextRange::new(0, 2))
                        .expect("leading fi cluster");
                    let fi_gids: Vec<u32> = a
                        .result
                        .playback
                        .instances
                        .iter()
                        .filter(|i| i.cluster == Some(fi_cl as u64))
                        .filter_map(|i| i.glyph.map(|g| g.gid))
                        .collect();
                    assert_eq!(fi_gids, vec![997], "{label}: untouched leading fi must survive");
                }

                if s_idx == 0 && *o_name == "alone" {
                    let mut cold = Composer::new();
                    let a_cold = compose_with(&mut cold, &each_story, &case.frame, &fonts);
                    assert_proposals_equal(&format!("{label} (cold)"), &a, &a_cold);
                    cold_checked += 1;
                }
                checked += 1;
            }
        }
    }
    assert_eq!(checked, cases.len() * settings.len() * outers.len());
    assert_eq!(cold_checked, cases.len());
}

#[test]
fn fault2_nested_order_and_isolation_oracles() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();
    let base = plain(
        "ABC",
        "Adwaita Sans",
        "en",
        |c| c.overlap = Some(OverlapMode::Stacked),
        WritingMode::HorizontalTb,
    );

    let run = |composer: &mut Composer, outer_order: Option<i64>, inner_order: Option<i64>| {
        let mut s = base.clone();
        if outer_order.is_some() {
            s = add_treatment_raw(
                &s,
                TextRange::new(0, 3),
                TreatmentSpan { order: outer_order, opacity: Some(0.9), ..Default::default() },
                true,
            );
        }
        s = add_treatment_raw(
            &s,
            TextRange::new(1, 1),
            TreatmentSpan { order: inner_order, opacity: Some(0.5), ..Default::default() },
            false,
        );
        let p = compose_with(composer, &s, &Frame::point(), &fonts);
        describe_draws(&p.result.playback.ink, &p.result.playback.instances, &p.result.clusters, &s.text)
    };

    assert_eq!(run(&mut composer, Some(5), None), "G0.9[S[A](1) G0.5[S[B](1)] S[C](1)]");
    assert_eq!(run(&mut composer, Some(-5), None), "G0.9[S[A](1) G0.5[S[B](1)] S[C](1)]");
    assert_eq!(run(&mut composer, Some(5), Some(1)), "G0.9[S[A](1) S[C](1) G0.5[S[B](1)]]");
    assert_eq!(run(&mut composer, Some(5), Some(-1)), "G0.9[G0.5[S[B](1)] S[A](1) S[C](1)]");
    assert_eq!(run(&mut composer, None, Some(-1)), "G0.5[S[B](1)] S[A](1) S[C](1)");
    assert_eq!(run(&mut composer, None, Some(1)), "S[A](1) S[C](1) G0.5[S[B](1)]");

    let tight = plain(
        "AB",
        "Adwaita Sans",
        "en",
        |c| c.tracking = Some(Length::em(-0.35)),
        WritingMode::HorizontalTb,
    );
    let whole_half = add_treatment_raw(
        &tight,
        TextRange::new(0, 2),
        TreatmentSpan { opacity: Some(0.5), ..Default::default() },
        true,
    );
    let each_half = add_treatment_raw(
        &tight,
        TextRange::new(0, 2),
        TreatmentSpan { unit: Some(TreatmentUnit::EachLetter), opacity: Some(0.5), ..Default::default() },
        true,
    );
    let pw = compose_with(&mut composer, &whole_half, &Frame::point(), &fonts);
    let pe = compose_with(&mut composer, &each_half, &Frame::point(), &fonts);
    assert_eq!(
        describe_draws(&pw.result.playback.ink, &pw.result.playback.instances, &pw.result.clusters, "AB"),
        "G0.5[S[A+B](1)]"
    );
    assert_eq!(
        describe_draws(&pe.result.playback.ink, &pe.result.playback.instances, &pe.result.clusters, "AB"),
        "G0.5[S[A](1)] G0.5[S[B](1)]"
    );

    let tight_half_black = plain(
        "ABC",
        "Adwaita Sans",
        "en",
        |c| {
            c.tracking = Some(Length::em(-0.2));
            c.paint = Some(Arc::new(Style::new(vec![fill(Paint::color(color(0.0, 0.0, 0.0, 0.5)))])));
        },
        WritingMode::HorizontalTb,
    );
    let move_plain = add_treatment_raw(
        &tight_half_black,
        TextRange::new(1, 1),
        TreatmentSpan { offset: Some([Length::px(1.0), Length::px(0.0)]), ..Default::default() },
        false,
    );
    let move_contents_only = add_treatment_raw(
        &tight_half_black,
        TextRange::new(1, 1),
        TreatmentSpan {
            offset: Some([Length::px(1.0), Length::px(0.0)]),
            paints: steps(vec![], vec![]),
            ..Default::default()
        },
        false,
    );
    let p_plain = compose_with(&mut composer, &move_plain, &Frame::point(), &fonts);
    let p_contents = compose_with(&mut composer, &move_contents_only, &Frame::point(), &fonts);
    assert_eq!(p_plain.result.playback.ink.len(), 1);
    assert_eq!(p_plain.result.playback, p_contents.result.playback);

    let move_zero_stroke = add_treatment_raw(
        &tight_half_black,
        TextRange::new(1, 1),
        TreatmentSpan {
            paints: steps(vec![stroke_w(Paint::color(RgbColor::BLACK), 0.0)], vec![]),
            ..Default::default()
        },
        false,
    );
    let p_zs = compose_with(&mut composer, &move_zero_stroke, &Frame::point(), &fonts);
    assert!(p_zs.result.playback.ink.len() > 1, "zero-width stroke is an authored paint");

    let mut deco_story = plain(
        "ABC",
        "Adwaita Sans",
        "en",
        |c| {
            c.decoration = Some(1);
            c.emphasis = Some(Emphasis { kind: EmphasisKind::Dot, side: EmphasisSide::Auto });
        },
        WritingMode::HorizontalTb,
    );
    deco_story = add_treatment_raw(
        &deco_story,
        TextRange::new(0, 3),
        TreatmentSpan { paints: steps(vec![stroke(Paint::color(color(1.0, 0.0, 0.0, 1.0)))], vec![]), ..Default::default() },
        true,
    );
    deco_story = add_treatment_raw(
        &deco_story,
        TextRange::new(1, 1),
        TreatmentSpan { opacity: Some(0.0), ..Default::default() },
        false,
    );
    let p_deco = compose_with(&mut composer, &deco_story, &Frame::point(), &fonts);
    let ResultDraw::Shape { coverage: border_cov, .. } = &p_deco.result.playback.ink[0] else {
        panic!("expected outer border stroke first: {:?}", p_deco.result.playback.ink);
    };
    let covered_letters: Vec<&str> = border_cov
        .iter()
        .map(|c| {
            let CoverageRef::Instance(i) = *c else { panic!("expected instance") };
            let inst = &p_deco.result.playback.instances[i as usize];
            let ci = inst.cluster.expect("border must never cover decoration or emphasis");
            let cl = &p_deco.result.clusters[ci as usize];
            &deco_story.text[cl.source.base.start as usize..cl.source.base.end().unwrap() as usize]
        })
        .collect();
    assert_eq!(covered_letters, vec!["A", "B", "C"]);
}

fn build_liga_ss01_dlig_ttf() -> Arc<[u8]> {
    let base = common::build_test_ttf(
        "LigAlt",
        1000,
        800,
        -200,
        &[
            ('c', 500, true),
            ('f', 420, true),
            ('i', 300, true),
            ('t', 450, true),
            ('x', 460, true),
            ('y', 460, true),
            ('\u{E001}', 680, true),
            ('\u{E002}', 430, true),
            ('\u{E003}', 310, true),
            ('\u{E004}', 860, true),
            ('\u{E005}', 900, true),
        ],
    );
    let mut g = Vec::new();
    let push_u16 = |buf: &mut Vec<u8>, v: u16| buf.extend_from_slice(&v.to_be_bytes());
    let push_u32 = |buf: &mut Vec<u8>, v: u32| buf.extend_from_slice(&v.to_be_bytes());

    let gid_c = 1u16;
    let gid_f = 2u16;
    let gid_i = 3u16;
    let gid_t = 4u16;
    let gid_x = 5u16;
    let gid_y = 6u16;
    let gid_fi = 7u16;
    let gid_f_alt = 8u16;
    let gid_i_alt = 9u16;
    let gid_ct = 10u16;
    let gid_xy = 11u16;

    let mut script_list = Vec::new();
    push_u16(&mut script_list, 1);
    script_list.extend_from_slice(b"DFLT");
    push_u16(&mut script_list, 8);
    push_u16(&mut script_list, 4);
    push_u16(&mut script_list, 0);
    push_u16(&mut script_list, 0);
    push_u16(&mut script_list, 0xFFFF);
    push_u16(&mut script_list, 4);
    push_u16(&mut script_list, 0);
    push_u16(&mut script_list, 1);
    push_u16(&mut script_list, 2);
    push_u16(&mut script_list, 3);

    let mut feature_list = Vec::new();
    push_u16(&mut feature_list, 4);
    let f_off0 = 2u16 + 4 * 6;
    let f_off1 = f_off0 + 6;
    let f_off2 = f_off1 + 6;
    let f_off3 = f_off2 + 6;
    for (tag, off) in [(b"dlig", f_off0), (b"liga", f_off1), (b"rlig", f_off2), (b"ss01", f_off3)] {
        feature_list.extend_from_slice(tag);
        push_u16(&mut feature_list, off);
    }
    for lookup_idx in [2u16, 0u16, 3u16, 1u16] {
        push_u16(&mut feature_list, 0);
        push_u16(&mut feature_list, 1);
        push_u16(&mut feature_list, lookup_idx);
    }

    let make_lig_lookup = |first: u16, second: u16, lig: u16| -> Vec<u8> {
        let mut l = Vec::new();
        push_u16(&mut l, 4);
        push_u16(&mut l, 0);
        push_u16(&mut l, 1);
        push_u16(&mut l, 8);
        push_u16(&mut l, 1);
        push_u16(&mut l, 8);
        push_u16(&mut l, 1);
        push_u16(&mut l, 14);
        push_u16(&mut l, 1);
        push_u16(&mut l, 1);
        push_u16(&mut l, first);
        push_u16(&mut l, 1);
        push_u16(&mut l, 4);
        push_u16(&mut l, lig);
        push_u16(&mut l, 2);
        push_u16(&mut l, second);
        l
    };

    let mut ss01_lookup = Vec::new();
    push_u16(&mut ss01_lookup, 1);
    push_u16(&mut ss01_lookup, 0);
    push_u16(&mut ss01_lookup, 1);
    push_u16(&mut ss01_lookup, 8);
    push_u16(&mut ss01_lookup, 2);
    push_u16(&mut ss01_lookup, 10);
    push_u16(&mut ss01_lookup, 2);
    push_u16(&mut ss01_lookup, gid_f_alt);
    push_u16(&mut ss01_lookup, gid_i_alt);
    push_u16(&mut ss01_lookup, 1);
    push_u16(&mut ss01_lookup, 2);
    push_u16(&mut ss01_lookup, gid_f);
    push_u16(&mut ss01_lookup, gid_i);

    let l0 = make_lig_lookup(gid_f, gid_i, gid_fi);
    let l1 = ss01_lookup;
    let l2 = make_lig_lookup(gid_c, gid_t, gid_ct);
    let l3 = make_lig_lookup(gid_x, gid_y, gid_xy);

    let mut lookup_list = Vec::new();
    push_u16(&mut lookup_list, 4);
    let o0 = 2u16 + 8;
    let o1 = o0 + l0.len() as u16;
    let o2 = o1 + l1.len() as u16;
    let o3 = o2 + l2.len() as u16;
    push_u16(&mut lookup_list, o0);
    push_u16(&mut lookup_list, o1);
    push_u16(&mut lookup_list, o2);
    push_u16(&mut lookup_list, o3);
    lookup_list.extend_from_slice(&l0);
    lookup_list.extend_from_slice(&l1);
    lookup_list.extend_from_slice(&l2);
    lookup_list.extend_from_slice(&l3);

    push_u32(&mut g, 0x0001_0000);
    let sl_off = 10u16;
    let fl_off = sl_off + script_list.len() as u16;
    let ll_off = fl_off + feature_list.len() as u16;
    push_u16(&mut g, sl_off);
    push_u16(&mut g, fl_off);
    push_u16(&mut g, ll_off);
    g.extend_from_slice(&script_list);
    g.extend_from_slice(&feature_list);
    g.extend_from_slice(&lookup_list);

    let n = u16::from_be_bytes([base[4], base[5]]) as usize;
    let mut tables: Vec<([u8; 4], Vec<u8>)> = (0..n)
        .map(|i| {
            let rec = 12 + i * 16;
            let tag: [u8; 4] = base[rec..rec + 4].try_into().unwrap();
            let off = u32::from_be_bytes(base[rec + 8..rec + 12].try_into().unwrap()) as usize;
            let len = u32::from_be_bytes(base[rec + 12..rec + 16].try_into().unwrap()) as usize;
            (tag, base[off..off + len].to_vec())
        })
        .collect();
    tables.push((*b"GSUB", g));
    tables.sort_by_key(|(tag, _)| *tag);

    let num_tables = tables.len() as u16;
    let mut sfnt = Vec::new();
    push_u32(&mut sfnt, 0x0001_0000);
    push_u16(&mut sfnt, num_tables);
    let mut sr = 16u16;
    let mut es = 0u16;
    while sr * 2 <= num_tables * 16 {
        sr *= 2;
        es += 1;
    }
    push_u16(&mut sfnt, sr);
    push_u16(&mut sfnt, es);
    push_u16(&mut sfnt, num_tables * 16 - sr);

    let mut offset = 12 + tables.len() * 16;
    for (tag, data) in &tables {
        let mut sum = 0u32;
        for chunk in data.chunks(4) {
            let mut b = [0u8; 4];
            b[..chunk.len()].copy_from_slice(chunk);
            sum = sum.wrapping_add(u32::from_be_bytes(b));
        }
        sfnt.extend_from_slice(tag);
        push_u32(&mut sfnt, sum);
        push_u32(&mut sfnt, offset as u32);
        push_u32(&mut sfnt, data.len() as u32);
        offset += (data.len() + 3) & !3;
    }
    for (_, data) in &tables {
        sfnt.extend_from_slice(data);
        while sfnt.len() % 4 != 0 {
            sfnt.push(0);
        }
    }
    Arc::from(sfnt)
}

#[test]
fn fault6_local_optional_ligature_separation() {
    let mut fonts = shipped_fonts();
    fonts
        .add_font_bytes(build_liga_ss01_dlig_ttf(), 0, Some("lig-alt"), FontOrigin::Library, false)
        .unwrap();
    let mut composer = Composer::new();

    let fifi = plain("fifi", "EB Garamond", "en", |_| {}, WritingMode::HorizontalTb);
    assert_eq!(gids_of(&compose_with(&mut composer, &fifi, &Frame::point(), &fonts).result), vec![997, 997]);

    let whole_f = add_treatment_raw(
        &fifi,
        TextRange::new(0, 1),
        TreatmentSpan { opacity: Some(0.5), ..Default::default() },
        false,
    );
    assert_eq!(
        gids_of(&compose_with(&mut composer, &whole_f, &Frame::point(), &fonts).result),
        vec![452, 462, 997]
    );

    let whole_fi = add_treatment_raw(
        &fifi,
        TextRange::new(0, 2),
        TreatmentSpan { opacity: Some(0.5), ..Default::default() },
        false,
    );
    assert_eq!(
        gids_of(&compose_with(&mut composer, &whole_fi, &Frame::point(), &fonts).result),
        vec![997, 997]
    );

    let fi_each = add_treatment_raw(
        &plain("fi", "EB Garamond", "en", |_| {}, WritingMode::HorizontalTb),
        TextRange::new(0, 2),
        TreatmentSpan { unit: Some(TreatmentUnit::EachLetter), opacity: Some(0.5), ..Default::default() },
        false,
    );
    let p_fi_each = compose_with(&mut composer, &fi_each, &Frame::point(), &fonts);
    assert_eq!(gids_of(&p_fi_each.result), vec![452, 462]);
    assert_eq!(p_fi_each.result.playback.ink.len(), 2);

    let ffi = plain("ffi", "EB Garamond", "en", |_| {}, WritingMode::HorizontalTb);
    let ffi_split_first = add_treatment_raw(
        &ffi,
        TextRange::new(0, 1),
        TreatmentSpan { opacity: Some(0.5), ..Default::default() },
        false,
    );
    assert_eq!(
        gids_of(&compose_with(&mut composer, &ffi_split_first, &Frame::point(), &fonts).result),
        vec![452, 997]
    );

    let ctct_dlig = plain(
        "ctct",
        "LigAlt",
        "en",
        |c| c.features = Some(vec![(Tag4(*b"dlig"), 1)].into()),
        WritingMode::HorizontalTb,
    );
    assert_eq!(
        gids_of(&compose_with(&mut composer, &ctct_dlig, &Frame::point(), &fonts).result),
        vec![10, 10]
    );
    let ctct_split = add_treatment_raw(
        &ctct_dlig,
        TextRange::new(0, 1),
        TreatmentSpan { opacity: Some(0.5), ..Default::default() },
        false,
    );
    assert_eq!(
        gids_of(&compose_with(&mut composer, &ctct_split, &Frame::point(), &fonts).result),
        vec![1, 4, 10]
    );

    let fifi_ss01 = plain(
        "fifi",
        "LigAlt",
        "en",
        |c| c.features = Some(vec![(Tag4(*b"ss01"), 1)].into()),
        WritingMode::HorizontalTb,
    );
    let fifi_ss01_split = add_treatment_raw(
        &fifi_ss01,
        TextRange::new(0, 1),
        TreatmentSpan { opacity: Some(0.5), ..Default::default() },
        false,
    );
    assert_eq!(
        gids_of(&compose_with(&mut composer, &fifi_ss01_split, &Frame::point(), &fonts).result),
        vec![8, 9, 7]
    );

    let xy_rlig = add_treatment_raw(
        &plain("xyfi", "LigAlt", "en", |_| {}, WritingMode::HorizontalTb),
        TextRange::new(0, 4),
        TreatmentSpan { unit: Some(TreatmentUnit::EachLetter), opacity: Some(0.5), ..Default::default() },
        false,
    );
    assert_eq!(
        gids_of(&compose_with(&mut composer, &xy_rlig, &Frame::point(), &fonts).result),
        vec![11, 2, 3]
    );

    let salam_plain = plain("سلام", "Amiri", "ar", |_| {}, WritingMode::HorizontalTb);
    let p_salam_plain = compose_with(&mut composer, &salam_plain, &Frame::point(), &fonts);
    let plain_slices: Vec<&str> = p_salam_plain
        .result
        .clusters
        .iter()
        .map(|c| &salam_plain.text[c.source.base.start as usize..c.source.base.end().unwrap() as usize])
        .collect();
    let salam = add_treatment_raw(
        &salam_plain,
        TextRange::new(0, "سلام".len() as u64),
        TreatmentSpan { unit: Some(TreatmentUnit::EachLetter), opacity: Some(0.5), ..Default::default() },
        false,
    );
    let p_salam = compose_with(&mut composer, &salam, &Frame::point(), &fonts);
    let cluster_slices: Vec<&str> = p_salam
        .result
        .clusters
        .iter()
        .map(|c| &salam.text[c.source.base.start as usize..c.source.base.end().unwrap() as usize])
        .collect();
    assert_eq!(cluster_slices, plain_slices, "required shaping in Amiri salam must stay intact");
}

#[test]
fn a_letter_with_its_own_paint_leaves_the_ligature() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();
    let red = || Paint::color(color(1.0, 0.0, 0.0, 1.0));
    let outlined = |paint| vec![stroke(Paint::color(RgbColor::BLACK)), fill(paint)];
    let black = vec![fill(Paint::color(RgbColor::BLACK))];
    let cases = [
        ("outline only", None, vec![stroke(Paint::color(RgbColor::BLACK))]),
        ("no paint", None, vec![]),
        ("gradient", None, vec![fill(grad(GradientBox::Run))]),
        ("color", None, vec![fill(red())]),
        ("alpha", None, vec![fill(Paint::color(color(0.0, 0.0, 0.0, 0.5)))]),
        ("outline added", Some(black), outlined(Paint::color(RgbColor::BLACK))),
        ("color inside the same outline", Some(outlined(Paint::color(RgbColor::BLACK))), outlined(red())),
    ];
    for (name, all, letter) in cases {
        let story = plain("fifi", "EB Garamond", "en", |c| c.paint = all.map(|all| Arc::new(Style::new(all))), WritingMode::HorizontalTb);
        assert_eq!(gids_of(&compose_with(&mut composer, &story, &Frame::point(), &fonts).result), [997, 997]);
        let story = story.restyle_chars(1, 2, |c, _| c.paint = Some(Arc::new(Style::new(letter.clone())))).unwrap();
        let warm = compose_with(&mut composer, &story, &Frame::point(), &fonts);
        let mut letters: Vec<_> = warm.result.playback.instances.iter().map(|i| (i.cluster, i.glyph.unwrap().gid)).collect();
        letters.sort_unstable();
        assert!(letters.iter().map(|letter| letter.1).eq([452, 462, 997]), "{name}: {letters:?}");
        assert_proposals_equal(name, &warm, &compose_with(&mut Composer::new(), &story, &Frame::point(), &fonts));
    }
}

#[test]
fn letters_with_one_paint_or_joined_by_their_script_stay_together() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();
    let mut gids = |story: &Story| gids_of(&compose_with(&mut composer, story, &Frame::point(), &fonts).result);
    let solid = |paint| Some(Arc::new(Style::new(vec![fill(Paint::color(paint))])));
    let red = |c: &mut CharStyle| c.paint = solid(color(1.0, 0.0, 0.0, 1.0));
    let fifi = plain("fifi", "EB Garamond", "en", |_| {}, WritingMode::HorizontalTb);
    assert_eq!(gids(&fifi.restyle_chars(0, 4, |c, _| red(c)).unwrap()), [997, 997]);

    let mut black_beside_missing = fifi.clone();
    black_beside_missing.chars = vec![fifi.chars[0].clone(), CharStyle { paint: solid(RgbColor::BLACK), ..fifi.chars[0].clone() }].into();
    black_beside_missing.runs = vec![(1, 0), (1, 1), (2, 0)].into();
    assert_eq!(gids(&black_beside_missing), [997, 997]);

    let salam = plain("سلام", "Amiri", "ar", |_| {}, WritingMode::HorizontalTb);
    let joined = gids(&salam);
    for at in (0..salam.text.len()).step_by(2) {
        assert_eq!(gids(&salam.restyle_chars(at, at + 2, |c, _| red(c)).unwrap()), joined, "letter at {at}");
    }
}

#[test]
fn a_letter_taken_through_32_reds_matches_a_fresh_layout() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();
    let office = plain("office", "EB Garamond", "en", |_| {}, WritingMode::HorizontalTb);
    for shade in 1..=32u8 {
        let red = Arc::new(Style::new(vec![fill(Paint::color(color(f32::from(shade) / 32.0, 0.0, 0.0, 1.0)))]));
        let story = office.restyle_chars(2, 3, |c, _| c.paint = Some(red.clone())).unwrap();
        let warm = compose_with(&mut composer, &story, &Frame::point(), &fonts);
        assert_eq!(warm.result.playback.instances.len(), 6, "red {shade}");
        assert_proposals_equal("office", &warm, &compose_with(&mut Composer::new(), &story, &Frame::point(), &fonts));
    }
}

fn hit_offset(map: &EditMap, result: &TextResult) -> u64 {
    let hit = map.hit_test(Some(result), [5.0, -8.0]);
    assert!(hit.inside);
    hit.pos.offset
}

#[test]
fn a_letter_drawn_last_is_the_one_that_is_hit() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();
    let story = plain("AB", "Adwaita Sans", "en", |_| {}, WritingMode::HorizontalTb);
    let moved_story = add_treatment_raw(
        &story,
        TextRange::new(1, 1),
        TreatmentSpan { offset: Some([Length::px(-25.0), Length::px(0.0)]), ..Default::default() },
        false,
    );
    let base_prop = compose_with(&mut composer, &moved_story, &Frame::point(), &fonts);
    let inst_a = base_prop.result.playback.instances.iter().position(|i| i.cluster == Some(0)).unwrap() as u64;
    let inst_b = base_prop.result.playback.instances.iter().position(|i| i.cluster == Some(1)).unwrap() as u64;
    let red = Arc::new(Style::new(vec![fill(Paint::color(color(1.0, 0.0, 0.0, 1.0)))]));
    let blue = Arc::new(Style::new(vec![fill(Paint::color(color(0.0, 0.0, 1.0, 1.0)))]));
    let green = Arc::new(Style::new(vec![fill(Paint::color(color(0.0, 1.0, 0.0, 1.0)))]));

    let hit = |result: &TextResult| hit_offset(&EditMap::from_result(&moved_story, result), result);

    let mut r_aba = base_prop.result.clone();
    r_aba.playback.ink = vec![
        ResultDraw::Shape { coverage: vec![CoverageRef::Instance(inst_a)].into(), paints: red.clone() },
        ResultDraw::Shape { coverage: vec![CoverageRef::Instance(inst_b)].into(), paints: blue.clone() },
        ResultDraw::Shape { coverage: vec![CoverageRef::Instance(inst_a)].into(), paints: green.clone() },
    ]
    .into();
    assert_eq!(hit(&r_aba), 0);

    let mut r_shared_end = base_prop.result.clone();
    r_shared_end.playback.ink = vec![
        ResultDraw::Shape { coverage: vec![CoverageRef::Instance(inst_a)].into(), paints: red.clone() },
        ResultDraw::Shape { coverage: vec![CoverageRef::Instance(inst_b)].into(), paints: blue.clone() },
        ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(inst_a), CoverageRef::Instance(inst_b)].into(),
            paints: green.clone(),
        },
    ]
    .into();
    assert_eq!(hit(&r_shared_end), 1);

    let mut r_op0 = base_prop.result.clone();
    r_op0.playback.ink = vec![
        ResultDraw::Shape { coverage: vec![CoverageRef::Instance(inst_a)].into(), paints: red.clone() },
        ResultDraw::Group {
            opacity: 0.0,
            children: vec![ResultDraw::Shape {
                coverage: vec![CoverageRef::Instance(inst_b)].into(),
                paints: blue.clone(),
            }]
            .into(),
        },
    ]
    .into();
    assert_eq!(hit(&r_op0), 0);

    let mut r_outer_over_op0 = base_prop.result.clone();
    r_outer_over_op0.playback.ink = vec![
        ResultDraw::Shape { coverage: vec![CoverageRef::Instance(inst_a)].into(), paints: red },
        ResultDraw::Group {
            opacity: 0.0,
            children: vec![ResultDraw::Shape {
                coverage: vec![CoverageRef::Instance(inst_b)].into(),
                paints: blue,
            }]
            .into(),
        },
        ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(inst_a), CoverageRef::Instance(inst_b)].into(),
            paints: green,
        },
    ]
    .into();
    assert_eq!(hit(&r_outer_over_op0), 0);

    let hidden_b = add_treatment_raw(
        &moved_story,
        TextRange::new(1, 1),
        TreatmentSpan { hidden: Some(true), ..Default::default() },
        false,
    );
    let p_hidden = compose_with(&mut composer, &hidden_b, &Frame::point(), &fonts);
    assert_eq!(hit_offset(&p_hidden.edit_map, &p_hidden.result), 0);

    let mut r_img = base_prop.result.clone();
    let stroke_style = Arc::new(Style::new(vec![stroke(Paint::color(color(1.0, 0.0, 0.0, 1.0)))]));
    r_img.playback.ink = vec![
        ResultDraw::Shape { coverage: vec![CoverageRef::Image(2)].into(), paints: stroke_style.clone() },
        ResultDraw::Shape { coverage: vec![CoverageRef::Instance(inst_a)].into(), paints: stroke_style.clone() },
        ResultDraw::Image {
            media_key: 0,
            transform: Affine64::default(),
            sampling: ImageSampling::Linear,
            cluster: Some(1),
            glyph: None,
        },
        ResultDraw::Shape { coverage: vec![CoverageRef::Image(2)].into(), paints: stroke_style },
    ]
    .into();
    assert_eq!(hit(&r_img), 1, "a picture counts where a shape draws it again");
}

#[test]
fn an_outline_around_both_letters_leaves_the_upper_one_on_top() {
    let fonts = shipped_fonts();
    let onto_a = TreatmentSpan { offset: Some([Length::px(-26.0), Length::px(0.0)]), ..Default::default() };
    let above = TreatmentSpan { order: Some(2), ..Default::default() };
    let outline = TreatmentSpan { paints: steps(vec![], vec![stroke(Paint::color(RgbColor::BLACK))]), ..Default::default() };
    let story = plain("AB", "Adwaita Sans", "en", |_| {}, WritingMode::HorizontalTb);
    let bare = add_treatment_raw(&add_treatment_raw(&story, TextRange::new(1, 1), onto_a, false), TextRange::new(0, 1), above, false);
    for (label, story) in [("bare", &bare), ("outlined", &add_treatment_raw(&bare, TextRange::new(0, 2), outline, true))] {
        let made = compose_with(&mut Composer::new(), story, &Frame::point(), &fonts);
        for map in [&made.edit_map, &EditMap::from_result(story, &made.result)] {
            assert_eq!(hit_offset(map, &made.result), 0, "{label}");
        }
    }
}

#[test]
fn the_hit_letter_stays_when_another_letter_is_added() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();
    let story = plain("A\nB", "Adwaita Sans", "en", |c| c.leading = Some(Length::px(1.0)), WritingMode::HorizontalTb)
        .restyle_chars(2, 3, |c, _| c.paint = Some(Arc::new(Style::new(vec![]))))
        .unwrap();
    let red = CharStyle {
        paint: Some(Arc::new(Style::new(vec![fill(Paint::color(color(1.0, 0.0, 0.0, 1.0)))]))),
        leading: Some(Length::px(100.0)),
        ..story.chars[0].clone()
    };
    let longer = story.replace_range(3, 3, "\nC", Some(&red), &story.fonts).unwrap();
    for story in [&story, &longer] {
        let made = compose_with(&mut composer, story, &Frame::point(), &fonts);
        for map in [&made.edit_map, &EditMap::from_result(story, &made.result)] {
            assert_eq!(hit_offset(map, &made.result), 0, "{} draws", made.result.playback.ink.len());
        }
    }
}

#[test]
fn shared_limits_reject_depth_over_64_atomically() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();
    let mut s64 = plain("A", "Adwaita Sans", "en", |_| {}, WritingMode::HorizontalTb);
    for _ in 0..MAX_TEXT_DEPTH {
        s64 = add_treatment_raw(
            &s64,
            TextRange::new(0, 1),
            TreatmentSpan { opacity: Some(0.99), ..Default::default() },
            false,
        );
    }
    let ok = composer.compose(
        &ComposeInput::new(Arc::new(s64.clone()), Arc::new(Frame::point())),
        &fonts,
        &mut Work::default(),
    );
    assert!(matches!(ok, Outcome::Ready(_)));

    let s65 = add_treatment_raw(
        &s64,
        TextRange::new(0, 1),
        TreatmentSpan { opacity: Some(0.99), ..Default::default() },
        false,
    );
    let err = composer.compose(
        &ComposeInput::new(Arc::new(s65), Arc::new(Frame::point())),
        &fonts,
        &mut Work::default(),
    );
    assert!(matches!(err, Outcome::Failed(ComposeError::AdmissionExceeded(_))), "expected AdmissionExceeded, got {err:?}");
}

fn beta10_artwork(name: &str) -> layer_core::authored::Artwork {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.2.0-beta.10").join(name);
    open_artwork(std::fs::read(path).unwrap())
}

fn open_artwork(bytes: Vec<u8>) -> layer_core::authored::Artwork {
    let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
    match open(backing, Default::default(), &AtomicBool::new(false)).unwrap() {
        OpenOutcome::Candidate { artwork, .. } => artwork,
        _ => panic!("expected an editable drawing"),
    }
}

fn extract_texts(art: &layer_core::authored::Artwork) -> Vec<(Arc<Story>, Arc<Frame>, Arc<TextResult>)> {
    let (_, _, object) = art.vectors.iter().next().unwrap();
    object
        .records()
        .filter_map(|(_, record)| match record {
            Record::Text(t) => match t.state() {
                TextState::Editable { story, frame, result } => Some((story.clone(), frame.clone(), result.clone().unwrap())),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn a_picture_too_large_to_save_is_never_ready() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();
    let blend = |box_mode| {
        let Paint::Gradient { mut gradient, .. } = grad(box_mode) else { unreachable!() };
        Arc::get_mut(&mut gradient).unwrap().stops = (0..2600).map(|at| (f64::from(at) / 2599.0, RgbColor::BLACK)).collect();
        fill(Paint::Gradient { gradient, unknown: None })
    };
    let letters = TreatmentSpan { unit: Some(TreatmentUnit::EachLetter), opacity: Some(0.5), ..Default::default() };
    let own_paint = TreatmentSpan { paints: steps(vec![], vec![blend(GradientBox::OwnPiece)]), ..letters.clone() };
    for (count, treatment, fits) in [(980, &letters, true), (1024, &letters, false), (1024, &own_paint, false)] {
        let words = "I".repeat(count);
        let story = plain(&words, "Adwaita Sans", "en", |c| {
            if treatment.paints.is_none() { c.paint = Some(Arc::new(Style::new(vec![blend(GradientBox::Absolute)]))); }
        }, WritingMode::HorizontalTb);
        let story = add_treatment_raw(&story, TextRange::new(0, count as u64), treatment.clone(), false);
        let input = ComposeInput::new(Arc::new(story.clone()), Arc::new(Frame::point()));
        match composer.compose(&input, &fonts, &mut Work::default()) {
            Outcome::Ready(made) if fits => {
                VectorObject::default().with_text(&story, &Frame::point(), &made.result, &[], Affine64::default()).unwrap();
            }
            Outcome::Failed(ComposeError::AdmissionExceeded(reason)) if !fits => assert_eq!(reason, "Text result exceeds 64 MiB admission"),
            Outcome::Ready(made) => panic!("{count} letters are ready with {} bytes", encode_text_result(&made.result).len()),
            other => panic!("{count} letters: {other:?}"),
        }
    }
}

#[test]
fn a_move_too_far_to_write_down_is_never_ready() {
    let fonts = shipped_fonts();
    let letter = plain("A", "Adwaita Sans", "en", |_| {}, WritingMode::HorizontalTb);
    let moved = |by| add_treatment_raw(
        &letter,
        TextRange::new(0, 1),
        TreatmentSpan { offset: Some([Length::em(by), Length::em(0.0)]), ..Default::default() },
        false,
    );
    let spread = plain("AB", "Adwaita Sans", "en", |c| c.tracking = Some(Length::em(1e307)), WritingMode::HorizontalTb);
    for (story, fits) in [(moved(1e300), true), (moved(1e307), false), (spread, false)] {
        let input = ComposeInput::new(Arc::new(story.clone()), Arc::new(Frame::point()));
        match Composer::new().compose(&input, &fonts, &mut Work::default()) {
            Outcome::Ready(made) if fits => {
                VectorObject::default().with_text(&story, &Frame::point(), &made.result, &[], Affine64::default()).unwrap();
            }
            Outcome::Ready(made) => panic!("ready with {:?}", made.result.clusters),
            other => assert!(!fits && matches!(other, Outcome::Failed(ComposeError::NonFiniteGeometry(_))), "{other:?}"),
        }
    }
}

#[test]
fn beta10_released_fixture_opens_unchanged_and_recomposes_on_edit() {
    let cancel = AtomicBool::new(false);
    let artwork = beta10_artwork("text-treatments.capy");
    let before = extract_texts(&artwork);
    assert_eq!(before.len(), 2);
    for (_, _, res) in &before {
        assert_eq!(res.stamp().composer.as_ref(), "capy-text/1");
    }

    let nested_idx = before.iter().position(|(s, _, _)| s.text.as_ref() == "ABC").unwrap();
    assert_eq!(treat::uppermost_letter(Some(&before[nested_idx].2), &[(0, 0), (1, 1)]), Some(0));

    let doc_id = artwork.id;
    let capture = ArtworkCapture::new(
        Arc::new(artwork),
        CaptureCheckpoint {
            document: doc_id,
            owner: 0,
            session_generation: 0,
            artwork_generation: 1,
            working_generation: 0,
            edit_checkpoint: 0,
        },
    );
    let prepared = PreparedPackage::prepare(&capture, None, &cancel).unwrap();
    let mut saved = Vec::new();
    prepared.write(&mut saved, &cancel).unwrap();
    let after_reopen = extract_texts(&open_artwork(saved));
    assert_eq!(before.len(), after_reopen.len());
    for ((_, _, a), (_, _, b)) in before.iter().zip(&after_reopen) {
        assert_eq!(a.stamp().composer.as_ref(), "capy-text/1");
        assert_eq!(a, b);
    }

    let fonts = shipped_fonts();
    let mut composer = Composer::new();
    let edited_story = before[nested_idx].0.replace_range(3, 3, "D", None, &[]).unwrap();
    let recomposed = compose_with(&mut composer, &edited_story, &before[nested_idx].1, &fonts);
    assert_eq!(recomposed.result.stamp().composer.as_ref(), "capy-text/2");
    assert_eq!(
        describe_draws(
            &recomposed.result.playback.ink,
            &recomposed.result.playback.instances,
            &recomposed.result.clusters,
            &edited_story.text,
        ),
        "S[D](1) G0.9[S[A](1) G0.5[S[B](1)] S[C](1)]"
    );
}

#[test]
fn letters_of_a_beta_text_are_hit_where_the_beta_drew_them() {
    let texts = extract_texts(&beta10_artwork("rtl-treatment.capy"));
    let (story, _, result) = &texts[0];
    assert_eq!((story.text.as_ref(), result.stamp().composer.as_ref()), ("در", "capy-text/1"));
    let map = EditMap::from_result(story, result);
    for (letter, cluster) in map.lines[0].clusters.iter().zip(result.clusters.iter()) {
        let ends = [cluster.origin, [cluster.origin[0] + cluster.advance[0], cluster.origin[1] + cluster.advance[1]]];
        assert_eq!(ends.map(|end| letter.drawn.map(end)), [cluster.stops[0].caret, cluster.stops.last().unwrap().caret]);
    }
    assert!(!map.hit_test(Some(result), [-12.0, 52.0]).inside);
    assert!(map.hit_test(Some(result), [-12.0, 20.0]).inside);
}

#[test]
fn fault5_first_base_and_logical_source_order() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();

    let text = "دار دار دار";
    let mut c40 = CharStyle {
        face: 0,
        size: Some(40.0),
        language: Some("ar".into()),
        ..CharStyle::default()
    };
    let mut c20 = c40.clone();
    c20.size = Some(20.0);
    let mut rtl_story = Story::plain(
        text,
        FontDescriptor::new(vec!["Amiri".into()]),
        c40.clone(),
        ParagraphStyle { direction: Some(TextDirection::Rtl), ..ParagraphStyle::default() },
        WritingMode::HorizontalTb,
    )
    .unwrap();
    c40.size = Some(40.0);
    rtl_story.chars = vec![c40, c20].into();
    rtl_story.runs = vec![(7u64, 0u64), ((text.len() - 7) as u64, 1u64)].into();
    let rtl_moved = add_treatment_raw(
        &rtl_story,
        TextRange::new(0, text.len() as u64),
        TreatmentSpan { offset: Some([Length::px(0.0), Length::em(1.0)]), ..Default::default() },
        false,
    );

    for width in [1000.0, 150.0, 75.0] {
        let frame = Frame::box_frame(width, 400.0);
        let p_base = compose_with(&mut composer, &rtl_story, &frame, &fonts);
        let p_move = compose_with(&mut composer, &rtl_moved, &frame, &fonts);
        let first_base_inst = |p: &Proposal| {
            let ci = p.result.clusters.iter().position(|c| c.source.base.start == 0).unwrap() as u64;
            p.result.playback.instances.iter().find(|i| i.cluster == Some(ci)).unwrap().transform.0[5]
        };
        let dy = first_base_inst(&p_move) - first_base_inst(&p_base);
        assert!(
            (dy - 40.0).abs() < 1e-4,
            "width {width}: expected +40 px from first RTL base (40 px), got {dy}"
        );
    }

    let eszett = plain("ßa", "Adwaita Sans", "en", |c| c.case = Some(TextCase::Uppercase), WritingMode::HorizontalTb);
    let eszett_adv = add_treatment_raw(
        &eszett,
        TextRange::new(0, 2),
        TreatmentSpan { advance: Some(Length::px(10.0)), ..Default::default() },
        false,
    );
    let p_ez0 = compose_with(&mut composer, &eszett, &Frame::point(), &fonts);
    let p_ez1 = compose_with(&mut composer, &eszett_adv, &Frame::point(), &fonts);
    let a_x = |p: &Proposal| {
        p.result.clusters.iter().find(|c| c.source.base.start == 2).unwrap().origin[0]
    };
    let adv_delta = a_x(&p_ez1) - a_x(&p_ez0);
    assert!(
        (adv_delta - 10.0).abs() < 1e-4,
        "multi-cell eszett field 5 must apply once (+10 px), got {adv_delta}"
    );

    let mut comb = plain("第12話", "Noto Sans CJK JP", "ja", |_| {}, WritingMode::VerticalRl);
    comb.spans = vec![Span {
        mark: 1,
        range: TextRange::new(3, 2),
        body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }),
    }]
    .into();
    comb.next_mark = Some(2);
    let p_comb0 = compose_with(&mut composer, &comb, &Frame::point(), &fonts);
    let comb_second_digit = add_treatment_raw(
        &comb,
        TextRange::new(4, 1),
        TreatmentSpan {
            offset: Some([Length::px(50.0), Length::px(50.0)]),
            advance: Some(Length::px(20.0)),
            ..Default::default()
        },
        false,
    );
    let p_comb2 = compose_with(&mut composer, &comb_second_digit, &Frame::point(), &fonts);
    assert_eq!(p_comb0.result.playback, p_comb2.result.playback, "second digit of combined 12 must not target 12");
    assert_eq!(p_comb0.result.clusters, p_comb2.result.clusters);

    let comb_first_digit = add_treatment_raw(
        &comb,
        TextRange::new(3, 1),
        TreatmentSpan { offset: Some([Length::px(0.0), Length::px(30.0)]), ..Default::default() },
        false,
    );
    let p_comb1 = compose_with(&mut composer, &comb_first_digit, &Frame::point(), &fonts);
    assert_ne!(p_comb0.result.playback.instances, p_comb1.result.playback.instances);

    let two_lines = plain("A\nB", "Adwaita Sans", "en", |_| {}, WritingMode::HorizontalTb);
    let t_a = add_treatment_raw(
        &two_lines,
        TextRange::new(0, 1),
        TreatmentSpan { pivot: center(), transform: turn(0.4, 1.0), ..Default::default() },
        false,
    );
    let t_a_nl = add_treatment_raw(
        &two_lines,
        TextRange::new(0, 2),
        TreatmentSpan { pivot: center(), transform: turn(0.4, 1.0), ..Default::default() },
        false,
    );
    let p_ta = compose_with(&mut composer, &t_a, &Frame::point(), &fonts);
    let p_ta_nl = compose_with(&mut composer, &t_a_nl, &Frame::point(), &fonts);
    assert_eq!(p_ta.result.playback, p_ta_nl.result.playback, "hard break must be excluded from center pivot");

    let mut shrink_frame = Frame::box_frame(40.0, 20.0);
    shrink_frame.fit = Some(FrameFit {
        mode: FitMode::Shrink,
        min_ratio: 0.1,
        max_ratio: 1.0,
    });
    let shrink_story = add_treatment_raw(
        &plain("ABCDEF", "Adwaita Sans", "en", |_| {}, WritingMode::HorizontalTb),
        TextRange::new(0, 6),
        TreatmentSpan { offset: Some([Length::px(0.0), Length::em(1.0)]), ..Default::default() },
        false,
    );
    let p_shrink = compose_with(&mut composer, &shrink_story, &shrink_frame, &fonts);
    assert!(p_shrink.result.fit < 0.9, "expected shrunk fit ratio, got {}", p_shrink.result.fit);
    let drawn_from_result = treat::DrawnLetters::read(&shrink_story, &p_shrink.result).transforms[0];
    let drawn_composed = p_shrink.edit_map.lines[0].clusters[0].drawn;
    assert!(
        (drawn_from_result.0[5] - drawn_composed.0[5]).abs() < 1e-4,
        "a saved letter must use R10 shrunk effective C2: got {} vs composed {}",
        drawn_from_result.0[5],
        drawn_composed.0[5]
    );
}

#[test]
fn a_combined_cell_has_the_size_of_its_largest_character() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();
    let mut digits = plain("12", "Noto Sans CJK JP", "ja", |c| c.size = Some(20.0), WritingMode::VerticalRl)
        .restyle_chars(1, 2, |c, _| c.size = Some(40.0))
        .unwrap()
        .set_reading_range(
            0,
            2,
            &[ReadingPair { base_len: 1, text: Arc::from("い") }, ReadingPair { base_len: 1, text: Arc::from("に") }],
            ReadingLayout::Apart,
        )
        .unwrap();
    let upright = Span { mark: 90, range: TextRange::new(0, 2), body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }) };
    digits.spans = std::iter::once(upright).chain(digits.spans.iter().cloned()).collect();
    digits.next_mark = Some(91);
    let mut shrunk = Frame::box_frame(29.0, 55.0);
    shrunk.fit = Some(FrameFit { mode: FitMode::Shrink, min_ratio: 0.1, max_ratio: 1.0 });
    for (unit, frame) in [(TreatmentUnit::Whole, Frame::point()), (TreatmentUnit::EachLetter, shrunk)] {
        let down = TreatmentSpan {
            unit: Some(unit),
            offset: Some([Length::px(0.0), Length::em(0.5)]),
            paints: steps(vec![stroke(grad(GradientBox::OwnPiece))], vec![]),
            ..Default::default()
        };
        let story = add_treatment_raw(&digits, TextRange::new(0, 2), down, false);
        let made = compose_with(&mut composer, &story, &frame, &fonts);
        let half_em = 20.0 * made.result.fit;
        let saved = treat::DrawnLetters::read(&story, &made.result);
        assert_eq!(saved.cells[0].base_size, 40.0 * made.result.fit);
        for drawn in [made.edit_map.lines[0].clusters[0].drawn, saved.plan.cell_resolved(0).unwrap().transform] {
            assert!((drawn.0[4].hypot(drawn.0[5]) - half_em).abs() < 1e-6, "{unit:?}: {drawn:?} is not {half_em} px");
        }
        VectorObject::default().with_text(&story, &frame, &made.result, &[], Affine64::default()).unwrap();
    }
}
