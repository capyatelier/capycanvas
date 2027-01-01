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
        ink_profile: None,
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

fn gradient_box_of(style: &Style) -> Option<[f64; 4]> {
    for e in style.entries.iter() {
        let p = match e {
            PaintEntry::Fill(f) => &f.paint,
            PaintEntry::Stroke(s) => &s.paint,
            PaintEntry::Opaque(_) => continue,
        };
        if let Paint::Gradient { gradient, .. } = p {
            let [a, _, _, d, tx, ty] = gradient.transform.0;
            return Some([tx, ty, a, d]);
        }
    }
    None
}

fn aux_instances(p: &Proposal) -> Vec<(usize, &ResultCluster, &ResultInstance)> {
    p.result
        .playback
        .instances
        .iter()
        .enumerate()
        .filter_map(|(i, inst)| {
            let ci = inst.cluster? as usize;
            let cl = &p.result.clusters[ci];
            cl.source.aux.is_some().then_some((i, cl, inst))
        })
        .collect()
}

fn aux_clusters(p: &Proposal) -> Vec<&ResultCluster> {
    p.result.clusters.iter().filter(|c| c.source.aux.is_some()).collect()
}

#[test]
fn fault3_readings_follow_common_treatments_and_hide() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();

    let base_apart = plain("東京", "Noto Sans CJK JP", "ja", |c| c.size = Some(40.0), WritingMode::HorizontalTb)
        .set_reading_range(
            0,
            6,
            &[
                ReadingPair { base_len: 3, text: Arc::from("とう") },
                ReadingPair { base_len: 3, text: Arc::from("きょう") },
            ],
            ReadingLayout::Apart,
        )
        .unwrap();
    let p0 = compose_with(&mut composer, &base_apart, &Frame::point(), &fonts);
    let aux0 = aux_instances(&p0);
    assert_eq!(aux0.len(), 5, "expected 5 reading glyphs for とう+きょう");

    let moved = add_treatment_raw(
        &base_apart,
        TextRange::new(0, 6),
        TreatmentSpan { offset: Some([Length::px(0.0), Length::px(100.0)]), ..Default::default() },
        false,
    );
    let p_moved = compose_with(&mut composer, &moved, &Frame::point(), &fonts);
    let aux_m = aux_instances(&p_moved);
    assert_eq!(aux_m.len(), 5);
    for ((_, c0, i0), (_, cm, im)) in aux0.iter().zip(&aux_m) {
        assert!((im.transform.0[5] - i0.transform.0[5] - 100.0).abs() < 1e-4, "reading ink must move +100 px");
        assert_eq!(cm.origin, c0.origin, "R5 reading cluster origin must stay in untreated coords");
        assert_eq!(cm.advance, c0.advance, "R5 reading cluster advance must stay in untreated coords");
        for (s0, sm) in c0.stops.iter().zip(cm.stops.iter()) {
            assert!((sm.caret[1] - s0.caret[1] - 100.0).abs() < 1e-4, "reading caret stops must move +100 px");
        }
    }

    let turned = add_treatment_raw(
        &base_apart,
        TextRange::new(0, 6),
        TreatmentSpan { pivot: center(), transform: turn(0.4, 1.0), ..Default::default() },
        false,
    );
    let p_turned = compose_with(&mut composer, &turned, &Frame::point(), &fonts);
    let base_m = p_turned.edit_map.lines[0].clusters[0].drawn;
    for ((_, c0, i0), (_, ct, it)) in aux0.iter().zip(aux_instances(&p_turned)) {
        let expected = base_m.compose(i0.transform).canonical();
        for k in 0..6 {
            assert!((it.transform.0[k] - expected.0[k]).abs() < 1e-4, "reading turn matrix mismatch at {k}");
        }
        assert_eq!(ct.origin, c0.origin);
        for (s0, st) in c0.stops.iter().zip(ct.stops.iter()) {
            let exp_pt = base_m.map(s0.caret);
            assert!((st.caret[0] - exp_pt[0]).abs() < 1e-4 && (st.caret[1] - exp_pt[1]).abs() < 1e-4);
        }
    }

    let faded = add_treatment_raw(
        &base_apart,
        TextRange::new(0, 6),
        TreatmentSpan { opacity: Some(0.5), ..Default::default() },
        false,
    );
    let p_faded = compose_with(&mut composer, &faded, &Frame::point(), &fonts);
    assert_eq!(p_faded.result.playback.ink.len(), 1, "reading must share whole opacity group");
    assert!(matches!(p_faded.result.playback.ink[0], ResultDraw::Group { opacity, .. } if (opacity - 0.5).abs() < 1e-6));

    let bordered = add_treatment_raw(
        &base_apart,
        TextRange::new(0, 6),
        TreatmentSpan { paints: steps(vec![stroke(Paint::color(color(1.0, 0.0, 0.0, 1.0)))], vec![]), ..Default::default() },
        false,
    );
    let p_border = compose_with(&mut composer, &bordered, &Frame::point(), &fonts);
    let ResultDraw::Shape { coverage, .. } = &p_border.result.playback.ink[0] else { panic!("expected border shape") };
    assert_eq!(coverage.len(), 7, "whole border must cover 2 bases + 5 reading glyphs");

    let hidden = add_treatment_raw(
        &base_apart,
        TextRange::new(0, 6),
        TreatmentSpan { hidden: Some(true), ..Default::default() },
        false,
    );
    let p_hidden = compose_with(&mut composer, &hidden, &Frame::point(), &fonts);
    assert!(aux_instances(&p_hidden).is_empty(), "hidden base must suppress reading ink");
    assert!(p_hidden.result.playback.silhouette.is_empty(), "hidden base must suppress reading silhouette");
    assert_eq!(aux_clusters(&p_hidden).len(), 5, "hidden base must keep reading R5 clusters and stops");

    let mut red_blue = plain("新東京駅", "Noto Sans CJK JP", "ja", |c| {
        c.size = Some(40.0);
        c.paint = Some(Arc::new(Style::new(vec![fill(Paint::color(color(1.0, 0.0, 0.0, 1.0)))])));
    }, WritingMode::HorizontalTb);
    let mut blue_style = red_blue.chars[0].clone();
    blue_style.paint = Some(Arc::new(Style::new(vec![fill(Paint::color(color(0.0, 0.0, 1.0, 1.0)))])));
    red_blue.chars = vec![red_blue.chars[0].clone(), blue_style].into();
    red_blue.runs = vec![(6, 0), (6, 1)].into();
    let together = red_blue
        .set_reading_range(
            3,
            9,
            &[
                ReadingPair { base_len: 3, text: Arc::from("とう") },
                ReadingPair { base_len: 3, text: Arc::from("きょう") },
            ],
            ReadingLayout::Together,
        )
        .unwrap();
    let p_tog0 = compose_with(&mut composer, &together, &Frame::point(), &fonts);
    let style_of_inst = |p: &Proposal, target: usize| -> Option<Arc<Style>> {
        fn find(draws: &[ResultDraw], target: usize) -> Option<Arc<Style>> {
            for d in draws {
                match d {
                    ResultDraw::Shape { coverage, paints } => {
                        if coverage.iter().any(|c| matches!(c, CoverageRef::Instance(i) if *i as usize == target)) {
                            return Some(Arc::clone(paints));
                        }
                    }
                    ResultDraw::Group { children, .. } => {
                        if let Some(s) = find(children, target) { return Some(s); }
                    }
                    ResultDraw::Image { .. } => {}
                }
            }
            None
        }
        find(&p.result.playback.ink, target)
    };
    let tog_aux0 = aux_instances(&p_tog0);
    assert_eq!(tog_aux0.len(), 5);
    assert_eq!(style_of_inst(&p_tog0, tog_aux0[0].0), red_blue.chars[0].paint, "Together pair 0 must keep its own red style");
    assert_eq!(style_of_inst(&p_tog0, tog_aux0[2].0), red_blue.chars[1].paint, "Together pair 1 must keep its own blue style");

    let tog_hide_first = add_treatment_raw(
        &together,
        TextRange::new(3, 3),
        TreatmentSpan { hidden: Some(true), ..Default::default() },
        false,
    );
    let p_thf = compose_with(&mut composer, &tog_hide_first, &Frame::point(), &fonts);
    let thf_aux = aux_instances(&p_thf);
    assert_eq!(thf_aux.len(), 3, "hiding 東 in Together must suppress とう alone and keep きょう");
    assert_eq!(aux_clusters(&p_thf).len(), 5, "hiding 東 in Together must retain all 5 reading clusters");
    assert!((thf_aux[0].2.transform.0[4] - tog_aux0[2].2.transform.0[4]).abs() < 1e-4, "きょう must not shift when とう is hidden");

    let tog_zero_op = add_treatment_raw(
        &add_treatment_raw(
            &together,
            TextRange::new(3, 6),
            TreatmentSpan { paints: steps(vec![stroke(Paint::color(RgbColor::BLACK))], vec![]), ..Default::default() },
            true,
        ),
        TextRange::new(3, 3),
        TreatmentSpan { opacity: Some(0.0), ..Default::default() },
        false,
    );
    let p_tz0 = compose_with(&mut composer, &tog_zero_op, &Frame::point(), &fonts);
    assert_eq!(aux_instances(&p_tz0).len(), 5, "opacity 0 is not Hide and keeps reading geometry");

    let shared = plain("新東京駅", "Noto Sans CJK JP", "ja", |c| c.size = Some(40.0), WritingMode::HorizontalTb)
        .set_reading_range(
            3,
            9,
            &[ReadingPair { base_len: 6, text: Arc::from("とうきょう") }],
            ReadingLayout::Apart,
        )
        .unwrap();
    let p_sh0 = compose_with(&mut composer, &shared, &Frame::point(), &fonts);
    let sh_aux0 = aux_instances(&p_sh0);
    assert_eq!(sh_aux0.len(), 5);

    let sh_each_move = add_treatment_raw(
        &shared,
        TextRange::new(3, 6),
        TreatmentSpan {
            unit: Some(TreatmentUnit::EachLetter),
            offset: Some([Length::px(0.0), Length::px(100.0)]),
            opacity: Some(0.5),
            ..Default::default()
        },
        false,
    );
    let p_she = compose_with(&mut composer, &sh_each_move, &Frame::point(), &fonts);
    for ((_, _, i0), (_, _, ie)) in sh_aux0.iter().zip(aux_instances(&p_she)) {
        assert!((ie.transform.0[5] - i0.transform.0[5]).abs() < 1e-4, "EachLetter on shared base must leave shared reading in place");
    }

    let sh_nested = add_treatment_raw(
        &sh_each_move,
        TextRange::new(0, 12),
        TreatmentSpan { offset: Some([Length::px(0.0), Length::px(50.0)]), ..Default::default() },
        true,
    );
    let p_shn = compose_with(&mut composer, &sh_nested, &Frame::point(), &fonts);
    for ((_, _, i0), (_, _, inn)) in sh_aux0.iter().zip(aux_instances(&p_shn)) {
        assert!((inn.transform.0[5] - i0.transform.0[5] - 50.0).abs() < 1e-4, "shared reading must follow common enclosing Whole (+50) only");
    }

    let sh_hide_one = add_treatment_raw(
        &shared,
        TextRange::new(3, 3),
        TreatmentSpan { hidden: Some(true), ..Default::default() },
        false,
    );
    assert_eq!(aux_instances(&compose_with(&mut composer, &sh_hide_one, &Frame::point(), &fonts)).len(), 5, "hiding one base of shared reading keeps it");

    let sh_hide_both_sep = add_treatment_raw(
        &sh_hide_one,
        TextRange::new(6, 3),
        TreatmentSpan { hidden: Some(true), ..Default::default() },
        false,
    );
    let p_shb = compose_with(&mut composer, &sh_hide_both_sep, &Frame::point(), &fonts);
    assert!(aux_instances(&p_shb).is_empty(), "hiding all bases separately must suppress shared reading");
    assert_eq!(aux_clusters(&p_shb).len(), 5, "suppressed shared reading keeps R5 clusters");

    let zhuyin = plain("中", "Noto Sans CJK TC", "zh-Hant", |c| c.size = Some(40.0), WritingMode::VerticalRl)
        .set_reading_range(
            0,
            3,
            &[ReadingPair { base_len: 3, text: Arc::from("ㄓㄨㄥ") }],
            ReadingLayout::Zhuyin,
        )
        .unwrap();
    let p_zh0 = compose_with(&mut composer, &zhuyin, &Frame::point(), &fonts);
    let zh_aux0 = aux_instances(&p_zh0);
    assert_eq!(zh_aux0.len(), 3);
    let zh_moved = add_treatment_raw(
        &zhuyin,
        TextRange::new(0, 3),
        TreatmentSpan { offset: Some([Length::px(25.0), Length::px(80.0)]), opacity: Some(0.5), ..Default::default() },
        false,
    );
    let p_zhm = compose_with(&mut composer, &zh_moved, &Frame::point(), &fonts);
    let zh_auxm = aux_instances(&p_zhm);
    assert_eq!(zh_auxm.len(), 3);
    assert_eq!(p_zhm.result.playback.ink.len(), 1, "Zhuyin must join base opacity group");
    for ((_, c0, i0), (_, cm, im)) in zh_aux0.iter().zip(&zh_auxm) {
        assert!((im.transform.0[4] - i0.transform.0[4] - (-80.0)).abs() < 1e-4, "Zhuyin x follows vertical basis descent offset");
        assert!((im.transform.0[5] - i0.transform.0[5] - 25.0).abs() < 1e-4, "Zhuyin y follows vertical basis inline offset");
        assert_eq!(cm.origin, c0.origin);
    }
    let zh_hidden = add_treatment_raw(
        &zhuyin,
        TextRange::new(0, 3),
        TreatmentSpan { hidden: Some(true), ..Default::default() },
        false,
    );
    let p_zhh = compose_with(&mut composer, &zh_hidden, &Frame::point(), &fonts);
    assert!(aux_instances(&p_zhh).is_empty(), "hidden base must suppress Zhuyin ink");
    assert_eq!(aux_clusters(&p_zhh).len(), 3, "hidden base must keep Zhuyin R5 clusters");
}

#[test]
fn fault3_combined_cell_multiple_reading_pairs() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();

    let mut base = plain("第12話", "Noto Sans CJK JP", "ja", |c| c.size = Some(40.0), WritingMode::VerticalRl);
    base.paragraphs[0].upright_numbers = Some((2, true));

    for layout in [ReadingLayout::Apart, ReadingLayout::Together] {
        let s = base
            .set_reading_range(
                3,
                5,
                &[
                    ReadingPair { base_len: 1, text: Arc::from("一") },
                    ReadingPair { base_len: 1, text: Arc::from("二") },
                ],
                layout,
            )
            .unwrap();
        let p = compose_with(&mut composer, &s, &Frame::point(), &fonts);
        let aux_c = aux_clusters(&p);
        assert_eq!(aux_c.len(), 2, "{layout:?}: expected 2 aux clusters on combined 12");
        assert_eq!(aux_c[0].source.base, TextRange::new(3, 1));
        assert_eq!(aux_c[1].source.base, TextRange::new(4, 1));
        assert_eq!(aux_c[0].source.aux.unwrap().1, TextRange::new(0, 3));
        assert_eq!(aux_c[1].source.aux.unwrap().1, TextRange::new(3, 3));
        assert_ne!(aux_c[0].fragment, aux_c[1].fragment, "{layout:?}: each pair on combined cell keeps its own fragment");

        let f0 = &p.result.fragments[aux_c[0].fragment as usize];
        let f1 = &p.result.fragments[aux_c[1].fragment as usize];
        assert_eq!(f0.source.base, TextRange::new(3, 1));
        assert_eq!(f1.source.base, TextRange::new(4, 1));
        assert_eq!(f0.source.aux.unwrap().1, TextRange::new(0, 3));
        assert_eq!(f1.source.aux.unwrap().1, TextRange::new(3, 3));
        let cell_12 = p.result.clusters.iter().find(|c| c.source.aux.is_none() && c.source.base == TextRange::new(3, 2)).unwrap();
        let c0_center = aux_c[0].origin[1] + aux_c[0].advance[1] * 0.5 - cell_12.origin[1];
        let c1_center = aux_c[1].origin[1] + aux_c[1].advance[1] * 0.5 - cell_12.origin[1];
        assert!((c0_center - 10.0).abs() < 1e-4, "{layout:?}: first reading center expected 10 px, got {c0_center}");
        assert!((c1_center - 30.0).abs() < 1e-4, "{layout:?}: second reading center expected 30 px, got {c1_center}");
        let cell_mid_y = cell_12.origin[1] + cell_12.advance[1] * 0.5;
        let seam_y = aux_c[0].origin[1] + aux_c[0].advance[1];
        assert!((aux_c[1].origin[1] - seam_y).abs() < 1e-4, "{layout:?}: pair readings must touch");
        let row_mid_y = 0.5 * (aux_c[0].origin[1] + aux_c[1].origin[1] + aux_c[1].advance[1]);
        assert!((row_mid_y - cell_mid_y).abs() < 1e-4, "{layout:?}: reading row must center on combined cell");

        let hide_first = add_treatment_raw(&s, TextRange::new(3, 1), TreatmentSpan { hidden: Some(true), ..Default::default() }, false);
        let p_hf = compose_with(&mut composer, &hide_first, &Frame::point(), &fonts);
        assert!(aux_instances(&p_hf).is_empty(), "{layout:?}: hiding first digit of 12 suppresses both readings");
        assert_eq!(aux_clusters(&p_hf).len(), 2);

        let hide_second = add_treatment_raw(&s, TextRange::new(4, 1), TreatmentSpan { hidden: Some(true), ..Default::default() }, false);
        let p_hs = compose_with(&mut composer, &hide_second, &Frame::point(), &fonts);
        assert_eq!(aux_instances(&p_hs).len(), 2, "{layout:?}: hiding second digit alone does not target 12");

        let move_first = add_treatment_raw(&s, TextRange::new(3, 1), TreatmentSpan { offset: Some([Length::px(60.0), Length::px(0.0)]), ..Default::default() }, false);
        let p_mf = compose_with(&mut composer, &move_first, &Frame::point(), &fonts);
        for ((_, _, i0), (_, _, im)) in aux_instances(&p).iter().zip(aux_instances(&p_mf)) {
            assert!((im.transform.0[5] - i0.transform.0[5] - 60.0).abs() < 1e-4);
        }
    }

    let mut unequal = base
        .set_reading_range(
            3,
            5,
            &[
                ReadingPair { base_len: 1, text: Arc::from("いち") },
                ReadingPair { base_len: 1, text: Arc::from("に") },
            ],
            ReadingLayout::Apart,
        )
        .unwrap();
    let mut spans = unequal.spans.to_vec();
    for sp in &mut spans {
        if let SpanBody::Reading(r) = &mut sp.body {
            r.overhang = Some(ReadingOverhang::None);
        }
    }
    unequal.spans = spans.into();
    let p_un = compose_with(&mut composer, &unequal, &Frame::point(), &fonts);
    let aux_un = aux_clusters(&p_un);
    assert_eq!(aux_un.len(), 3);
    let w0 = aux_un[0].advance[1] + aux_un[1].advance[1];
    let w1 = aux_un[2].advance[1];
    assert!(w0 > w1 * 1.5, "first pair reading must be wider than second");
    let cell_12_un = p_un.result.clusters.iter().find(|c| c.source.aux.is_none() && c.source.base == TextRange::new(3, 2)).unwrap();
    let cell_12_base = compose_with(&mut composer, &base, &Frame::point(), &fonts)
        .result.clusters.into_iter().find(|c| c.source.aux.is_none() && c.source.base == TextRange::new(3, 2)).unwrap();
    assert!(cell_12_un.advance[1] > cell_12_base.advance[1] + 5.0, "combined cell must widen for sum of its pair readings");
    let seam = aux_un[1].origin[1] + aux_un[1].advance[1];
    assert!((aux_un[2].origin[1] - seam).abs() < 1e-4, "unequal pairs must touch at actual seam");
    let cell_mid = cell_12_un.origin[1] + cell_12_un.advance[1] * 0.5;
    assert!((seam - cell_mid).abs() > 5.0, "seam between unequal pairs must not stay at cell midpoint");

    let mut two_sides = base.clone();
    two_sides.spans = vec![
        Span {
            mark: 1,
            range: TextRange::new(3, 1),
            body: SpanBody::Reading(ReadingSpan {
                pairs: vec![ReadingPair { base_len: 1, text: Arc::from("いち") }].into(),
                layout: Some(ReadingLayout::Apart),
                style: None,
                side: Some(ReadingSide::Over),
                overhang: Some(ReadingOverhang::None),
            }),
        },
        Span {
            mark: 2,
            range: TextRange::new(4, 1),
            body: SpanBody::Reading(ReadingSpan {
                pairs: vec![ReadingPair { base_len: 1, text: Arc::from("に") }].into(),
                layout: Some(ReadingLayout::Apart),
                style: None,
                side: Some(ReadingSide::Under),
                overhang: Some(ReadingOverhang::None),
            }),
        },
    ]
    .into();
    two_sides.next_mark = Some(3);
    let p_ts = compose_with(&mut composer, &two_sides, &Frame::point(), &fonts);
    let cell_12_ts = p_ts.result.clusters.iter().find(|c| c.source.aux.is_none() && c.source.base == TextRange::new(3, 2)).unwrap();
    assert!(
        (cell_12_ts.advance[1] - cell_12_base.advance[1]).abs() < 1e-3,
        "opposite-side readings on combined 12 must not sum for widening: got {} vs base {}",
        cell_12_ts.advance[1],
        cell_12_base.advance[1]
    );

    let mut three_digits = plain("第123話", "Noto Sans CJK JP", "ja", |c| c.size = Some(40.0), WritingMode::VerticalRl);
    three_digits.paragraphs[0].upright_numbers = Some((3, true));
    three_digits.spans = vec![
        Span {
            mark: 1,
            range: TextRange::new(3, 1),
            body: SpanBody::Reading(ReadingSpan {
                pairs: vec![ReadingPair { base_len: 1, text: Arc::from("一") }].into(),
                layout: Some(ReadingLayout::Apart),
                style: None,
                side: Some(ReadingSide::Over),
                overhang: Some(ReadingOverhang::None),
            }),
        },
        Span {
            mark: 2,
            range: TextRange::new(4, 1),
            body: SpanBody::Reading(ReadingSpan {
                pairs: vec![ReadingPair { base_len: 1, text: Arc::from("二") }].into(),
                layout: Some(ReadingLayout::Apart),
                style: None,
                side: Some(ReadingSide::Under),
                overhang: Some(ReadingOverhang::None),
            }),
        },
        Span {
            mark: 3,
            range: TextRange::new(5, 1),
            body: SpanBody::Reading(ReadingSpan {
                pairs: vec![ReadingPair { base_len: 1, text: Arc::from("三") }].into(),
                layout: Some(ReadingLayout::Apart),
                style: None,
                side: Some(ReadingSide::Over),
                overhang: Some(ReadingOverhang::None),
            }),
        },
    ]
    .into();
    three_digits.next_mark = Some(4);
    let p_3d = compose_with(&mut composer, &three_digits, &Frame::point(), &fonts);
    let aux_3d = aux_clusters(&p_3d);
    assert_eq!(aux_3d.len(), 3);
    let c_over1 = aux_3d.iter().find(|c| c.source.base == TextRange::new(3, 1)).unwrap();
    let c_under2 = aux_3d.iter().find(|c| c.source.base == TextRange::new(4, 1)).unwrap();
    let c_over3 = aux_3d.iter().find(|c| c.source.base == TextRange::new(5, 1)).unwrap();
    assert!(
        (c_over3.origin[1] - (c_over1.origin[1] + c_over1.advance[1])).abs() < 1e-4,
        "non-adjacent over readings on combined 123 must form one consecutive row: over1={:?} over3={:?}",
        c_over1.origin,
        c_over3.origin
    );
    let cell_123 = p_3d.result.clusters.iter().find(|c| c.source.aux.is_none() && c.source.base == TextRange::new(3, 3)).unwrap();
    let under2_center = c_under2.origin[1] + c_under2.advance[1] * 0.5 - cell_123.origin[1];
    assert!((under2_center - cell_123.advance[1] * 0.5).abs() < 1e-4, "sole under reading centers on combined 123");
    assert!(c_over1.origin[0] > c_under2.origin[0] + 20.0, "over and under readings sit on opposite sides");
}

#[test]
fn fault3_a6_reading_and_base_gradient_boxes() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();

    let grad_style = |mode: GradientBox| Arc::new(Style::new(vec![fill(grad(mode))]));

    let inst_grad_box = |p: &Proposal, target: usize| -> [f64; 4] {
        for d in p.result.playback.ink.iter() {
            if let ResultDraw::Shape { coverage, paints } = d
                && coverage.iter().any(|c| matches!(c, CoverageRef::Instance(i) if *i as usize == target))
            {
                return gradient_box_of(paints).expect("expected baked gradient");
            }
        }
        panic!("instance {target} not found in ink");
    };

    for mode in [GradientBox::OwnPiece, GradientBox::Run, GradientBox::WholeText] {
        let s = plain("新東京駅", "Noto Sans CJK JP", "ja", |c| {
            c.size = Some(40.0);
            c.paint = Some(grad_style(mode));
        }, WritingMode::HorizontalTb)
            .set_reading_range(
                3,
                9,
                &[
                    ReadingPair { base_len: 3, text: Arc::from("とう") },
                    ReadingPair { base_len: 3, text: Arc::from("き") },
                ],
                ReadingLayout::Together,
            )
            .unwrap();
        let p = compose_with(&mut composer, &s, &Frame::point(), &fonts);
        let aux = aux_instances(&p);
        assert_eq!(aux.len(), 3);
        let b_to = inst_grad_box(&p, aux[0].0);
        let b_u = inst_grad_box(&p, aux[1].0);
        let b_ki = inst_grad_box(&p, aux[2].0);
        let base0_i = p.result.playback.instances.iter().position(|inst| inst.cluster == Some(0)).unwrap();
        let b_base0 = inst_grad_box(&p, base0_i);

        match mode {
            GradientBox::OwnPiece => {
                assert!((b_to[2] - 20.0).abs() < 2.0, "reading OwnPiece width must be its own cell (~20), got {b_to:?}");
                assert!((b_u[2] - 20.0).abs() < 2.0, "reading OwnPiece width must be its own cell (~20), got {b_u:?}");
                assert!((b_u[0] - b_to[0]).abs() > 10.0, "adjacent reading letters must have distinct OwnPiece x");
                assert!((b_ki[0] - b_u[0]).abs() > 10.0);
            }
            GradientBox::Run => {
                assert_eq!(b_to, b_u, "both letters of pair 0 must share pair 0 Run box");
                let expected_w0 = aux[1].1.origin[0] + aux[1].1.advance[0] - aux[0].1.origin[0];
                assert!((b_to[0] - aux[0].1.origin[0]).abs() < 1e-4);
                assert!((b_to[2] - expected_w0).abs() < 1e-4, "pair 0 Run box width must equal union of とう cells ({expected_w0}), got {b_to:?}");
                assert!((b_ki[0] - aux[2].1.origin[0]).abs() < 1e-4);
                assert!((b_ki[2] - aux[2].1.advance[0]).abs() < 1e-4, "pair 1 Run box spans き even in Together, got {b_ki:?}");
                assert_ne!(b_to, b_ki, "Together must not merge Run boxes across pairs");
            }
            GradientBox::WholeText => {
                assert_eq!(b_to, b_base0, "WholeText box on reading must match base-only WholeText box");
                assert_eq!(b_ki, b_base0);
                assert!((b_base0[2] - 160.0).abs() < 4.0, "base-only WholeText width for 4x40 kanji ~160, got {b_base0:?}");
                let s_wide = plain("新東京駅", "Noto Sans CJK JP", "ja", |c| {
                    c.size = Some(40.0);
                    c.paint = Some(grad_style(GradientBox::WholeText));
                }, WritingMode::HorizontalTb)
                    .set_reading_range(
                        3,
                        9,
                        &[
                            ReadingPair { base_len: 3, text: Arc::from("とうとうとう") },
                            ReadingPair { base_len: 3, text: Arc::from("き") },
                        ],
                        ReadingLayout::Together,
                    )
                    .unwrap();
                let p_wide = compose_with(&mut composer, &s_wide, &Frame::point(), &fonts);
                let bw = inst_grad_box(&p_wide, 0);
                assert!(bw[2] > b_base0[2] + 50.0, "widened base cell from reading reservation must widen WholeText box: {bw:?} vs {b_base0:?}");
                assert!((bw[1] - b_base0[1]).abs() < 1e-4 && (bw[3] - b_base0[3]).abs() < 1e-4, "WholeText y/h must stay base-only");
            }
            _ => unreachable!(),
        }
    }

    let eszett = plain("ßa", "Adwaita Sans", "en", |c| {
        c.size = Some(40.0);
        c.case = Some(TextCase::Uppercase);
        c.paint = Some(grad_style(GradientBox::OwnPiece));
    }, WritingMode::HorizontalTb);
    let p_ez = compose_with(&mut composer, &eszett, &Frame::point(), &fonts);
    let s_insts: Vec<usize> = p_ez.result.playback.instances.iter().enumerate()
        .filter_map(|(i, inst)| {
            let cl = &p_ez.result.clusters[inst.cluster? as usize];
            (cl.source.base == TextRange::new(0, 2)).then_some(i)
        })
        .collect();
    assert_eq!(s_insts.len(), 2, "uppercase ß expands to two S glyphs");
    let bs0 = inst_grad_box(&p_ez, s_insts[0]);
    let bs1 = inst_grad_box(&p_ez, s_insts[1]);
    assert_eq!(bs0, bs1, "both S cells of source letter ß must share one OwnPiece box");
    let c0_w = p_ez.result.clusters[0].advance[0];
    let c1_w = p_ez.result.clusters[1].advance[0];
    assert!((bs0[2] - (c0_w + c1_w)).abs() < 1e-3, "ß OwnPiece width must span both S cells");

    let one_line = plain("A", "Adwaita Sans", "en", |c| {
        c.size = Some(40.0);
        c.paint = Some(grad_style(GradientBox::WholeText));
    }, WritingMode::HorizontalTb);
    let with_break = plain("A\n", "Adwaita Sans", "en", |c| {
        c.size = Some(40.0);
        c.paint = Some(grad_style(GradientBox::WholeText));
    }, WritingMode::HorizontalTb);
    let p_ol = compose_with(&mut composer, &one_line, &Frame::point(), &fonts);
    let p_wb = compose_with(&mut composer, &with_break, &Frame::point(), &fonts);
    assert_eq!(inst_grad_box(&p_ol, 0), inst_grad_box(&p_wb, 0), "hard break must be excluded from WholeText box");

    let many_text = "ab ".repeat(700);
    let many_base = plain(&many_text, "Adwaita Sans", "en", |c| c.size = Some(16.0), WritingMode::HorizontalTb);
    let many_treated = add_treatment_raw(
        &many_base,
        TextRange::new(0, many_text.len() as u64),
        TreatmentSpan {
            unit: Some(TreatmentUnit::EachLetter),
            pivot: center(),
            transform: turn(0.2, 1.0),
            offset: Some([Length::px(4.0), Length::px(-3.0)]),
            ..Default::default()
        },
        false,
    );
    let p_many = compose_with(&mut composer, &many_treated, &Frame::box_frame(600.0, 20000.0), &fonts);
    let t0 = std::time::Instant::now();
    let reopened_many = EditMap::from_result(&many_treated, &p_many.result);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert!(elapsed_ms < 2000.0, "EditMap::from_result on 2100 treated letters must stay linear, took {elapsed_ms:.1} ms");
    for (la, lb) in p_many.edit_map.lines.iter().zip(&reopened_many.lines) {
        assert_eq!(la.clusters.len(), lb.clusters.len());
        for (ca, cb) in la.clusters.iter().zip(&lb.clusters) {
            for k in 0..6 {
                assert!((ca.drawn.0[k] - cb.drawn.0[k]).abs() < 1e-4, "reopened drawn must match composed");
            }
        }
    }
}

#[test]
fn a_ligature_in_a_reading_keeps_its_inner_stop() {
    let story = plain("A", "EB Garamond", "en", |_| {}, WritingMode::HorizontalTb)
        .set_reading_range(0, 1, &[ReadingPair { base_len: 1, text: Arc::from("fi") }], ReadingLayout::Apart)
        .unwrap();
    let made = compose_with(&mut Composer::new(), &story, &Frame::point(), &shipped_fonts());
    let cells = aux_clusters(&made);
    assert_eq!(cells.len(), 1, "one ligature");
    let [start, middle, end] = cells[0].stops[..] else { panic!("{:?}", cells[0].stops) };
    assert_eq!([start.offset, middle.offset, end.offset], [0, 1, 2]);
    assert!((middle.caret[0] - 13.84).abs() < 1e-3, "{middle:?}");
    VectorObject::default().with_text(&story, &Frame::point(), &made.result, &[], Affine64::default()).unwrap();
}

fn gradient_of_style(style: &Style) -> Option<&Gradient> {
    for e in style.entries.iter() {
        let p = match e {
            PaintEntry::Fill(f) => &f.paint,
            PaintEntry::Stroke(s) => &s.paint,
            PaintEntry::Opaque(_) => continue,
        };
        if let Paint::Gradient { gradient, .. } = p {
            return Some(gradient);
        }
    }
    None
}

fn grad_with_m(box_mode: GradientBox, transform: Affine64) -> Paint {
    Paint::Gradient {
        gradient: Arc::new(Gradient {
            kind: GradientKind::Linear { start: [0.0, 0.0], end: [1.0, 0.0] },
            box_mode,
            spread: GradientSpread::Pad,
            mix: GradientMix::Srgb,
            transform,
            stops: Box::new([(0.0, RgbColor::BLACK), (1.0, color(1.0, 0.0, 0.0, 1.0))]),
        }),
        unknown: None,
    }
}

#[test]
fn fault4_own_piece_gradient_follows_piece_transform() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();

    fn style_for_inst(p: &Proposal, target_inst: usize) -> &Style {
        fn find(draws: &[ResultDraw], target: usize) -> Option<&Style> {
            for d in draws {
                match d {
                    ResultDraw::Shape { coverage, paints } => {
                        if coverage.iter().any(|c| matches!(c, CoverageRef::Instance(i) if *i as usize == target)) {
                            return Some(paints);
                        }
                    }
                    ResultDraw::Group { children, .. } => {
                        if let Some(s) = find(children, target) { return Some(s); }
                    }
                    ResultDraw::Image { .. } => {}
                }
            }
            None
        }
        find(&p.result.playback.ink, target_inst).expect("instance draw not found")
    }

    let abc_own = plain("ABC", "Adwaita Sans", "en", |c| {
        c.size = Some(40.0);
        c.paint = Some(Arc::new(Style::new(vec![fill(grad(GradientBox::OwnPiece))])));
    }, WritingMode::HorizontalTb);
    let p_base = compose_with(&mut composer, &abc_own, &Frame::point(), &fonts);
    let b_inst0 = p_base.result.playback.instances.iter().position(|i| i.cluster == Some(1)).unwrap();
    let b_gx0 = p_base.result.playback.instances[b_inst0].transform.0[4];
    let b_grad0 = gradient_of_style(style_for_inst(&p_base, b_inst0)).unwrap().transform;

    let b_moved = add_treatment_raw(
        &abc_own,
        TextRange::new(1, 1),
        TreatmentSpan { offset: Some([Length::px(200.0), Length::px(0.0)]), ..Default::default() },
        false,
    );
    let p_bm = compose_with(&mut composer, &b_moved, &Frame::point(), &fonts);
    let b_inst_m = p_bm.result.playback.instances.iter().position(|i| i.cluster == Some(1)).unwrap();
    let b_gx_m = p_bm.result.playback.instances[b_inst_m].transform.0[4];
    let b_grad_m = gradient_of_style(style_for_inst(&p_bm, b_inst_m)).unwrap().transform;
    assert!((b_gx_m - (b_gx0 + 200.0)).abs() < 1e-3);
    assert!(
        (b_grad_m.0[4] - (b_grad0.0[4] + 200.0)).abs() < 1e-3,
        "C3 OwnPiece gradient x must move +200 px with B: expected {}, got {}",
        b_grad0.0[4] + 200.0,
        b_grad_m.0[4]
    );

    let abc_plain = plain("ABC", "Adwaita Sans", "en", |c| c.size = Some(40.0), WritingMode::HorizontalTb);
    let f8_b_moved = add_treatment_raw(
        &abc_plain,
        TextRange::new(1, 1),
        TreatmentSpan {
            offset: Some([Length::px(200.0), Length::px(0.0)]),
            paints: steps(vec![stroke(grad(GradientBox::OwnPiece))], vec![]),
            ..Default::default()
        },
        false,
    );
    let p_f8 = compose_with(&mut composer, &f8_b_moved, &Frame::point(), &fonts);
    let f8_grad = p_f8.result.playback.ink.iter().find_map(|d| match d {
        ResultDraw::Shape { paints, .. } => gradient_of_style(paints).map(|g| g.transform),
        _ => None,
    }).expect("expected field 8 gradient shape");
    assert!(
        (f8_grad.0[4] - (b_grad0.0[4] + 200.0)).abs() < 1e-3,
        "S7.1 field 8 OwnPiece gradient x must move +200 px with B: expected {}, got {}",
        b_grad0.0[4] + 200.0,
        f8_grad.0[4]
    );

    let ab_border_inner_b_moved = add_treatment_raw(
        &add_treatment_raw(
            &abc_plain,
            TextRange::new(0, 2),
            TreatmentSpan {
                paints: steps(vec![stroke(grad(GradientBox::OwnPiece))], vec![]),
                ..Default::default()
            },
            true,
        ),
        TextRange::new(1, 1),
        TreatmentSpan { offset: Some([Length::px(200.0), Length::px(0.0)]), ..Default::default() },
        false,
    );
    let p_ab = compose_with(&mut composer, &ab_border_inner_b_moved, &Frame::point(), &fonts);
    let ResultDraw::Shape { paints: ab_paints, .. } = &p_ab.result.playback.ink[0] else { panic!("expected AB border") };
    let ab_g = gradient_of_style(ab_paints).unwrap().transform;
    assert!(ab_g.0[4].abs() < 1e-3, "moving inner B must leave AB field 8 gradient in AB owner coords, got {:?}", ab_g);

    let nested_ab = add_treatment_raw(
        &ab_border_inner_b_moved,
        TextRange::new(0, 3),
        TreatmentSpan { offset: Some([Length::px(50.0), Length::px(-15.0)]), ..Default::default() },
        true,
    );
    let p_nab = compose_with(&mut composer, &nested_ab, &Frame::point(), &fonts);
    let ResultDraw::Shape { paints: nab_paints, .. } = &p_nab.result.playback.ink[0] else { panic!("expected nested AB border") };
    let nab_g = gradient_of_style(nab_paints).unwrap().transform;
    assert!((nab_g.0[4] - 50.0).abs() < 1e-3 && (nab_g.0[5] - (ab_g.0[5] - 15.0)).abs() < 1e-3, "AB field 8 gradient includes enclosing ABC (+50,-15) and excludes inner B");

    let custom_m = Affine64([0.5, 0.3, -0.2, 0.7, 0.1, -0.15]);
    let noncomm_story = plain("AB", "Adwaita Sans", "en", |c| {
        c.size = Some(40.0);
        c.paint = Some(Arc::new(Style::new(vec![fill(grad_with_m(GradientBox::OwnPiece, custom_m))])));
    }, WritingMode::HorizontalTb);
    let p_nc0 = compose_with(&mut composer, &noncomm_story, &Frame::point(), &fonts);
    let bm_expected = gradient_of_style(style_for_inst(&p_nc0, 1)).unwrap().transform;
    let noncomm_tr = TreatmentSpan {
        pivot: center(),
        transform: Some(TreatmentTransform { scale_inline: 1.5, scale_descent: 0.8, shear: 0.4, turn: 0.6 }),
        offset: Some([Length::px(30.0), Length::px(-20.0)]),
        ..Default::default()
    };
    let noncomm_moved = add_treatment_raw(&noncomm_story, TextRange::new(1, 1), noncomm_tr, false);
    let p_nc = compose_with(&mut composer, &noncomm_moved, &Frame::point(), &fonts);
    let t_b = p_nc.edit_map.lines[0].clusters[1].drawn;
    let expected_nc = t_b.compose(bm_expected).canonical();
    let got_nc = gradient_of_style(style_for_inst(&p_nc, 1)).unwrap().transform;
    for k in 0..6 {
        assert!((got_nc.0[k] - expected_nc.0[k]).abs() < 1e-5, "T x B x M mismatch at {k}: got {got_nc:?} vs {expected_nc:?}");
    }
    assert!(got_nc.0[1].abs() > 1.0 && got_nc.0[2].abs() > 1.0, "rotated/sheared gradient must not be re-axis-aligned");

    let reflected = add_treatment_raw(
        &abc_own,
        TextRange::new(1, 1),
        TreatmentSpan {
            pivot: center(),
            transform: Some(TreatmentTransform { scale_inline: -1.0, scale_descent: 1.0, shear: 0.0, turn: 0.0 }),
            ..Default::default()
        },
        false,
    );
    let p_ref = compose_with(&mut composer, &reflected, &Frame::point(), &fonts);
    let ref_g = gradient_of_style(style_for_inst(&p_ref, 1)).unwrap().transform;
    let ref_det = ref_g.0[0] * ref_g.0[3] - ref_g.0[1] * ref_g.0[2];
    assert!(ref_det < 0.0, "negative scale must reflect OwnPiece gradient, det={ref_det}");
    assert!(check_invertible(ref_g));

    let collapsed = add_treatment_raw(
        &abc_own,
        TextRange::new(1, 1),
        TreatmentSpan {
            pivot: center(),
            transform: Some(TreatmentTransform { scale_inline: 0.0, scale_descent: 1.0, shear: 0.0, turn: 0.0 }),
            ..Default::default()
        },
        false,
    );
    let p_col = compose_with(&mut composer, &collapsed, &Frame::point(), &fonts);
    let col_g = gradient_of_style(style_for_inst(&p_col, 1)).unwrap().transform;
    assert_eq!(col_g, b_grad0, "collapsed T must keep untreated B x M");
    assert!(check_invertible(col_g));

    for mode in [GradientBox::Run, GradientBox::WholeText] {
        let s = plain("ABC", "Adwaita Sans", "en", |c| {
            c.size = Some(40.0);
            c.paint = Some(Arc::new(Style::new(vec![fill(grad(mode))])));
        }, WritingMode::HorizontalTb);
        let p0 = compose_with(&mut composer, &s, &Frame::point(), &fonts);
        let g0 = gradient_of_style(style_for_inst(&p0, 1)).unwrap().transform;
        let sm = add_treatment_raw(&s, TextRange::new(1, 1), TreatmentSpan { offset: Some([Length::px(200.0), Length::px(0.0)]), ..Default::default() }, false);
        let pm = compose_with(&mut composer, &sm, &Frame::point(), &fonts);
        let gm = gradient_of_style(style_for_inst(&pm, 1)).unwrap().transform;
        assert_eq!(gm, g0, "{mode:?} gradient must stay fixed in frame coords");
    }

    let item_story = plain("A", "Adwaita Sans", "en", |c| {
        c.size = Some(40.0);
        c.paint = Some(Arc::new(Style::new(vec![fill(grad(GradientBox::Item))])));
    }, WritingMode::HorizontalTb);
    let item_moved = add_treatment_raw(&item_story, TextRange::new(0, 1), TreatmentSpan { offset: Some([Length::px(150.0), Length::px(0.0)]), ..Default::default() }, false);
    let p_item = compose_with(&mut composer, &item_moved, &Frame::point(), &fonts);
    assert_eq!(gradient_of_style(style_for_inst(&p_item, 0)).unwrap().box_mode, GradientBox::Item);

    let read_own = plain("東", "Noto Sans CJK JP", "ja", |c| {
        c.size = Some(40.0);
        c.paint = Some(Arc::new(Style::new(vec![fill(grad(GradientBox::OwnPiece))])));
    }, WritingMode::HorizontalTb)
        .set_reading_range(0, 3, &[ReadingPair { base_len: 3, text: Arc::from("とう") }], ReadingLayout::Apart)
        .unwrap();
    let p_r0 = compose_with(&mut composer, &read_own, &Frame::point(), &fonts);
    let r_aux0 = aux_instances(&p_r0);
    let r_g0 = gradient_of_style(style_for_inst(&p_r0, r_aux0[0].0)).unwrap().transform;
    let read_moved = add_treatment_raw(&read_own, TextRange::new(0, 3), TreatmentSpan { offset: Some([Length::px(0.0), Length::px(100.0)]), ..Default::default() }, false);
    let p_rm = compose_with(&mut composer, &read_moved, &Frame::point(), &fonts);
    let r_auxm = aux_instances(&p_rm);
    let r_gm = gradient_of_style(style_for_inst(&p_rm, r_auxm[0].0)).unwrap().transform;
    assert!((r_gm.0[5] - (r_g0.0[5] + 100.0)).abs() < 1e-3, "reading OwnPiece gradient must follow common treatment T (+100 y)");

    let overflow_m = Affine64([1e200, 0.0, 0.0, 1e200, 0.0, 0.0]);
    let bad_story = add_treatment_raw(
        &plain("A", "Adwaita Sans", "en", |c| {
            c.size = Some(40.0);
            c.paint = Some(Arc::new(Style::new(vec![fill(grad_with_m(GradientBox::OwnPiece, overflow_m))])));
        }, WritingMode::HorizontalTb),
        TextRange::new(0, 1),
        TreatmentSpan {
            transform: Some(TreatmentTransform { scale_inline: 1e200, scale_descent: 1e200, shear: 0.0, turn: 0.0 }),
            ..Default::default()
        },
        false,
    );
    let bad_out = composer.compose(&ComposeInput::new(Arc::new(bad_story), Arc::new(Frame::point())), &fonts, &mut Work::default());
    assert!(matches!(bad_out, Outcome::Failed(ComposeError::AdmissionExceeded(_))), "unrepresentable V27 bake must fail atomically: {bad_out:?}");
}

fn semicircle_frame(flags: u8) -> Frame {
    let anchors: Vec<Anchor> = (0..=48)
        .map(|i| {
            let t = std::f64::consts::PI * (1.0 - i as f64 / 48.0);
            Anchor::corner([200.0 + 200.0 * t.cos(), 200.0 - 200.0 * t.sin()])
        })
        .collect();
    let mut f = Frame::path(Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()));
    if flags != 0 {
        f.path_flags = Some(flags);
    }
    f
}

fn straight_path_frame(from: [f64; 2], to: [f64; 2], flags: u8) -> Frame {
    let mut f = Frame::path(Arc::new(
        PathGeometry::new(vec![Subpath::new(&[Anchor::corner(from), Anchor::corner(to)], false)]).unwrap(),
    ));
    if flags != 0 {
        f.path_flags = Some(flags);
    }
    f
}

fn angle_diff_deg(a: f64, b: f64) -> f64 {
    let mut d = (a - b) % 360.0;
    if d > 180.0 { d -= 360.0; }
    if d < -180.0 { d += 360.0; }
    d.abs()
}

#[test]
fn a_line_on_a_path_points_along_its_first_letter() {
    let corner = [[0.0, 0.0], [10.0, 0.0], [10.0, 300.0]].map(Anchor::corner);
    let bent = Frame::path(Arc::new(PathGeometry::new(vec![Subpath::new(&corner, false)]).unwrap()));
    let mut digits = plain("12", "Noto Sans CJK JP", "ja", |_| {}, WritingMode::VerticalRl);
    digits.spans = [Span { mark: 1, range: TextRange::new(0, 2), body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }) }].into();
    digits.next_mark = Some(2);
    let round = plain("AB", "Adwaita Sans", "en", |_| {}, WritingMode::HorizontalTb);
    for (story, frame) in [(digits, bent), (round, semicircle_frame(0))] {
        let made = compose_with(&mut Composer::new(), &story, &frame, &shipped_fonts());
        let first = &made.result.clusters[0];
        let length = first.advance[0].hypot(first.advance[1]);
        let tangent = made.result.fragments[0].tangent;
        assert!((0..2).all(|axis| (tangent[axis] - first.advance[axis] / length).abs() < 1e-9), "{}: {tangent:?}", story.text);
        assert_eq!(made.edit_map.lines[0].tangent, tangent);
        VectorObject::default().with_text(&story, &frame, &made.result, &[], Affine64::default()).unwrap();
    }
}

#[test]
fn the_caret_between_combined_digits_stays_between_them_when_letters_are_spaced() {
    for tracking in [0.0, 1.0] {
        let mut digits = plain("12A", "Noto Sans CJK JP", "ja", |c| c.tracking = Some(Length::em(tracking)), WritingMode::VerticalRl);
        digits.paragraphs[0].upright_numbers = Some((2, false));
        let readings = ["一一一", "二二二", "三"].map(|text| ReadingPair { base_len: 1, text: Arc::from(text) });
        for layout in [ReadingLayout::Apart, ReadingLayout::Together] {
            let story = digits.set_reading_range(0, 3, &readings, layout).unwrap();
            for (place, frame) in [
                ("straight", Frame::point()),
                ("on a path", straight_path_frame([0.0, 0.0], [0.0, 500.0], 0)),
                ("on a curve", semicircle_frame(0)),
                ("on a curve, reversed", semicircle_frame(1)),
            ] {
                let made = compose_with(&mut Composer::new(), &story, &frame, &shipped_fonts());
                let cell = &made.result.clusters[0];
                let inner = cell.stops[1].caret;
                let along = (0..2).map(|axis| (inner[axis] - cell.origin[axis]) * cell.advance[axis]).sum::<f64>() / cell.advance[0].hypot(cell.advance[1]);
                assert!((along - 60.0).abs() < 1e-6, "{layout:?} {place}, {tracking} em: inner stop at {along}");
            }
        }
    }
}

#[test]
fn stage5_curved_readings_combined_digits_and_color_glyphs() {
    let fonts = shipped_fonts();
    let mut composer = Composer::new();

    let h_reading = plain("東京新聞", "Noto Sans CJK JP", "ja", |c| c.size = Some(40.0), WritingMode::HorizontalTb)
        .set_reading_range(
            0,
            12,
            &[
                ReadingPair { base_len: 3, text: Arc::from("とう") },
                ReadingPair { base_len: 3, text: Arc::from("きょう") },
                ReadingPair { base_len: 3, text: Arc::from("しん") },
                ReadingPair { base_len: 3, text: Arc::from("ぶん") },
            ],
            ReadingLayout::Apart,
        )
        .unwrap();
    let p_point = compose_with(&mut composer, &h_reading, &Frame::point(), &fonts);
    let p_straight = compose_with(&mut composer, &h_reading, &straight_path_frame([0.0, 0.0], [500.0, 0.0], 0), &fonts);
    let dy_pt = p_straight.result.fragments[0].origin[1] - p_point.result.fragments[0].origin[1];
    assert_eq!(p_point.result.playback.instances.len(), p_straight.result.playback.instances.len());
    for (a, b) in p_point.result.playback.instances.iter().zip(&p_straight.result.playback.instances) {
        assert_eq!(a.glyph, b.glyph);
        for k in 0..4 {
            assert!((a.transform.0[k] - b.transform.0[k]).abs() < 1e-4, "straight path linear mismatch at {k}");
        }
        assert!((a.transform.0[4] - b.transform.0[4]).abs() < 1e-3);
        assert!(((a.transform.0[5] + dy_pt) - b.transform.0[5]).abs() < 1e-3);
    }

    let p_rev_straight = compose_with(&mut composer, &h_reading, &straight_path_frame([0.0, 0.0], [500.0, 0.0], 1), &fonts);
    for (_, _, inst) in aux_instances(&p_rev_straight) {
        let ang = inst.transform.0[1].atan2(inst.transform.0[0]).to_degrees();
        assert!(angle_diff_deg(ang, 180.0) < 0.5, "reversed straight path reading must turn 180 deg, got {ang}");
    }

    let h_group = plain("東京新聞", "Noto Sans CJK JP", "ja", |c| c.size = Some(40.0), WritingMode::HorizontalTb)
        .set_reading_range(0, 12, &[ReadingPair { base_len: 12, text: Arc::from("とうきょうしんぶん") }], ReadingLayout::Apart)
        .unwrap();
    let h_together = plain("東京新聞", "Noto Sans CJK JP", "ja", |c| c.size = Some(40.0), WritingMode::HorizontalTb)
        .set_reading_range(
            0,
            12,
            &[
                ReadingPair { base_len: 3, text: Arc::from("とう") },
                ReadingPair { base_len: 3, text: Arc::from("きょう") },
                ReadingPair { base_len: 3, text: Arc::from("しん") },
                ReadingPair { base_len: 3, text: Arc::from("ぶん") },
            ],
            ReadingLayout::Together,
        )
        .unwrap();
    for flags in [0u8, 1u8] {
        let mut frame = semicircle_frame(flags);
        let curve = layer_text::curve::frame_curve(&frame).unwrap();
        for story in [&h_reading, &h_group, &h_together] {
            let p = compose_with(&mut composer, story, &frame, &fonts);
            let aux = aux_instances(&p);
            assert_eq!(aux.len(), 9);
            let mut seen_angles = Vec::new();
            for (_, cl, inst) in &aux {
                let g_ang = inst.transform.0[1].atan2(inst.transform.0[0]).to_degrees();
                let c_ang = cl.advance[1].atan2(cl.advance[0]).to_degrees();
                assert!(
                    angle_diff_deg(g_ang, c_ang) < 0.5,
                    "flags={flags}: reading glyph angle {g_ang} must match its own cell tangent {c_ang}"
                );
                let s0 = cl.stops.first().unwrap().caret;
                let s1 = cl.stops.last().unwrap().caret;
                let stop_ang = (s1[1] - s0[1]).atan2(s1[0] - s0[0]).to_degrees();
                assert!(angle_diff_deg(stop_ang, c_ang) < 0.5, "reading stops must align with cell tangent");
                seen_angles.push(g_ang);
            }
            let spread = angle_diff_deg(*seen_angles.first().unwrap(), *seen_angles.last().unwrap());
            assert!(spread > 30.0, "flags={flags}: reading glyphs must turn along semicircle, got {seen_angles:?}");

            if std::ptr::eq(story, &h_group) {
                let mut cur = 0.0f64;
                for (_, cl, inst) in &aux {
                    let adv = cl.advance[0].hypot(cl.advance[1]);
                    let s = cur + adv * 0.5;
                    cur += adv;
                    let sample = curve.sample(s);
                    let expected = sample.tangent[1].atan2(sample.tangent[0]).to_degrees();
                    let got = inst.transform.0[1].atan2(inst.transform.0[0]).to_degrees();
                    assert!(
                        angle_diff_deg(got, expected) < 1.5,
                        "flags={flags} station={s:.1}: reading glyph angle {got:.2} vs path tangent {expected:.2}"
                    );
                }
            }
        }
        frame.start = Some(Length::px(80.0));
        let p_off = compose_with(&mut composer, &h_group, &frame, &fonts);
        let aux_off = aux_instances(&p_off);
        let mut cur = 0.0f64;
        for (_, cl, inst) in &aux_off {
            let adv = cl.advance[0].hypot(cl.advance[1]);
            let sample = curve.sample(80.0 + cur + adv * 0.5);
            cur += adv;
            let expected = sample.tangent[1].atan2(sample.tangent[0]).to_degrees();
            let got = inst.transform.0[1].atan2(inst.transform.0[0]).to_degrees();
            assert!(angle_diff_deg(got, expected) < 1.5, "flags={flags} with F4=80: got {got:.2} vs {expected:.2}");
        }
    }

    let mut v_comb = plain("東12京", "Noto Sans CJK JP", "ja", |c| c.size = Some(40.0), WritingMode::VerticalRl);
    v_comb.paragraphs[0].upright_numbers = Some((2, true));
    let p_v_pt = compose_with(&mut composer, &v_comb, &Frame::point(), &fonts);
    let p_v_str = compose_with(&mut composer, &v_comb, &straight_path_frame([0.0, 0.0], [0.0, 500.0], 0), &fonts);
    let dx_v = p_v_str.result.fragments[0].origin[0] - p_v_pt.result.fragments[0].origin[0];
    for (a, b) in p_v_pt.result.playback.instances.iter().zip(&p_v_str.result.playback.instances) {
        for k in 0..4 {
            assert!((a.transform.0[k] - b.transform.0[k]).abs() < 1e-4);
        }
        assert!(((a.transform.0[4] + dx_v) - b.transform.0[4]).abs() < 1e-3);
        assert!((a.transform.0[5] - b.transform.0[5]).abs() < 1e-3);
    }

    for flags in [0u8, 1u8] {
        let frame = semicircle_frame(flags);
        let p = compose_with(&mut composer, &v_comb, &frame, &fonts);
        let comb_ci = p.result.clusters.iter().position(|c| c.source.base == TextRange::new(3, 2)).unwrap() as u64;
        let comb_cl = &p.result.clusters[comb_ci as usize];
        let tan_len = comb_cl.advance[0].hypot(comb_cl.advance[1]);
        let [tx, ty] = [comb_cl.advance[0] / tan_len, comb_cl.advance[1] / tan_len];
        let expected_ang = (-tx).atan2(ty).to_degrees();
        let comb_insts: Vec<&ResultInstance> = p.result.playback.instances.iter().filter(|i| i.cluster == Some(comb_ci)).collect();
        assert_eq!(comb_insts.len(), 2);
        for inst in &comb_insts {
            let got = inst.transform.0[1].atan2(inst.transform.0[0]).to_degrees();
            assert!(
                angle_diff_deg(got, expected_ang) < 1.0,
                "flags={flags}: combined 12 glyph must rotate rigidly to {expected_ang:.2}, got {got:.2}"
            );
        }
        assert_eq!(comb_cl.stops.len(), 3, "combined 12 must have start, internal and end stops");
        let cell_mid = [
            comb_cl.origin[0] + comb_cl.advance[0] * 0.5,
            comb_cl.origin[1] + comb_cl.advance[1] * 0.5,
        ];
        let mid_stop = comb_cl.stops[1].caret;
        let offset = [mid_stop[0] - cell_mid[0], mid_stop[1] - cell_mid[1]];
        let along_tan = offset[0] * tx + offset[1] * ty;
        assert!(along_tan.abs() < 1e-2, "flags={flags}: internal stop of curved combined 12 must rotate rigidly around midpoint, along_tan={along_tan}");
    }

    let colr_reading = plain("東", "Noto Sans CJK JP", "ja", |c| c.size = Some(40.0), WritingMode::HorizontalTb)
        .set_reading_range(0, 3, &[ReadingPair { base_len: 3, text: Arc::from("😀") }], ReadingLayout::Apart)
        .unwrap();
    let p_colr = compose_with(&mut composer, &colr_reading, &Frame::point(), &fonts);
    assert!(!aux_instances(&p_colr).is_empty(), "COLR emoji reading 😀 must emit color vector instances");
    let p_colr_curved = compose_with(&mut composer, &colr_reading, &semicircle_frame(0), &fonts);
    let colr_aux = aux_instances(&p_colr_curved);
    assert!(!colr_aux.is_empty());
    let colr_cl_ang = colr_aux[0].1.advance[1].atan2(colr_aux[0].1.advance[0]).to_degrees();
    let colr_g_ang = colr_aux[0].2.transform.0[1].atan2(colr_aux[0].2.transform.0[0]).to_degrees();
    assert!(angle_diff_deg(colr_g_ang, colr_cl_ang) < 1.0, "curved COLR emoji reading must turn with station tangent");

    let mut bmp_story = Story::plain(
        "東",
        FontDescriptor::new(vec!["Noto Sans CJK JP".into()]),
        CharStyle { face: 0, size: Some(40.0), language: Some("ja".into()), ..CharStyle::default() },
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
    )
    .unwrap();
    bmp_story.fonts = vec![
        FontDescriptor::new(vec!["Noto Sans CJK JP".into()]),
        FontDescriptor::new(vec!["BitmapEmoji".into()]),
    ]
    .into();
    bmp_story.chars = vec![
        bmp_story.chars[0].clone(),
        CharStyle { face: 1, size: Some(20.0), ..CharStyle::default() },
    ]
    .into();
    bmp_story.spans = vec![Span {
        mark: 1,
        range: TextRange::new(0, 3),
        body: SpanBody::Reading(ReadingSpan {
            pairs: vec![ReadingPair { base_len: 3, text: Arc::from("😀") }].into(),
            layout: Some(ReadingLayout::Apart),
            style: Some(1),
            side: None,
            overhang: None,
        }),
    }]
    .into();
    bmp_story.next_mark = Some(2);
    let p_bmp = compose_with(&mut composer, &bmp_story, &Frame::point(), &fonts);
    let has_aux_image = p_bmp.result.playback.ink.iter().any(|d| matches!(
        d,
        ResultDraw::Image { cluster: Some(ci), .. } if p_bmp.result.clusters[*ci as usize].source.aux.is_some()
    ));
    assert!(has_aux_image, "bitmap emoji reading 😀 must emit R8 Image draw");
    assert!(
        p_bmp.result.playback.silhouette.iter().any(|c| matches!(c, CoverageRef::Image(_))),
        "bitmap emoji reading 😀 must contribute image coverage to R9 silhouette"
    );

    let mut comb_emoji = plain("東😀1京", "Noto Sans CJK JP", "ja", |c| c.size = Some(40.0), WritingMode::VerticalRl);
    comb_emoji.spans = vec![Span {
        mark: 1,
        range: TextRange::new(3, 5),
        body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }),
    }]
    .into();
    comb_emoji.next_mark = Some(2);
    let p_ce = compose_with(&mut composer, &comb_emoji, &Frame::point(), &fonts);
    let ce_ci = p_ce.result.clusters.iter().position(|c| c.source.base == TextRange::new(3, 5)).unwrap() as u64;
    let ce_inst_count = p_ce.result.playback.instances.iter().filter(|i| i.cluster == Some(ce_ci)).count();
    assert!(ce_inst_count > 2, "COLR emoji 😀 inside combined cell must emit its color layers, got {ce_inst_count}");

    let mut h_sym = plain("東京", "Noto Sans CJK JP", "ja", |c| c.size = Some(40.0), WritingMode::HorizontalTb)
        .set_reading_range(0, 6, &[ReadingPair { base_len: 6, text: Arc::from("とうとう") }], ReadingLayout::Apart)
        .unwrap();
    h_sym.paragraphs[0].alignment = Some(TextAlign::Center);
    let p_fwd = compose_with(&mut composer, &h_sym, &semicircle_frame(0), &fonts);
    let p_rev = compose_with(&mut composer, &h_sym, &semicircle_frame(1), &fonts);
    let aux_fwd = aux_instances(&p_fwd);
    let aux_rev = aux_instances(&p_rev);
    assert_eq!(aux_fwd.len(), aux_rev.len());
    for (i, (_, _, a)) in aux_fwd.iter().enumerate() {
        let (_, _, b) = aux_rev[aux_rev.len() - 1 - i];
        let ang_a = a.transform.0[1].atan2(a.transform.0[0]).to_degrees();
        let ang_b = b.transform.0[1].atan2(b.transform.0[0]).to_degrees();
        assert!(
            angle_diff_deg(ang_a + 180.0, ang_b) < 1.5,
            "reversed semicircle must add 180 deg at same point {i}: fwd={ang_a:.2}, rev={ang_b:.2}"
        );
    }

    let v_reading = plain("東京", "Noto Sans CJK JP", "ja", |c| c.size = Some(40.0), WritingMode::VerticalRl)
        .set_reading_range(
            0,
            6,
            &[
                ReadingPair { base_len: 3, text: Arc::from("とう") },
                ReadingPair { base_len: 3, text: Arc::from("きょう") },
            ],
            ReadingLayout::Apart,
        )
        .unwrap();
    let p_vr_pt = compose_with(&mut composer, &v_reading, &Frame::point(), &fonts);
    let p_vr_str = compose_with(&mut composer, &v_reading, &straight_path_frame([0.0, 0.0], [0.0, 500.0], 0), &fonts);
    let dx_vr = p_vr_str.result.fragments[0].origin[0] - p_vr_pt.result.fragments[0].origin[0];
    assert_eq!(p_vr_pt.result.playback.instances.len(), p_vr_str.result.playback.instances.len());
    for (a, b) in p_vr_pt.result.playback.instances.iter().zip(&p_vr_str.result.playback.instances) {
        for k in 0..4 { assert!((a.transform.0[k] - b.transform.0[k]).abs() < 1e-4); }
        assert!(((a.transform.0[4] + dx_vr) - b.transform.0[4]).abs() < 1e-3);
        assert!((a.transform.0[5] - b.transform.0[5]).abs() < 1e-3);
    }
    let p_vr_cur = compose_with(&mut composer, &v_reading, &semicircle_frame(0), &fonts);
    for (_, cl, inst) in aux_instances(&p_vr_cur) {
        let [tx, ty] = [cl.advance[0], cl.advance[1]];
        let expected = (-tx).atan2(ty).to_degrees();
        let got = inst.transform.0[1].atan2(inst.transform.0[0]).to_degrees();
        assert!(angle_diff_deg(got, expected) < 1.0, "vertical curved reading glyph {got:.2} vs {expected:.2}");
    }

    for wm in [WritingMode::HorizontalTb, WritingMode::VerticalRl] {
        let zh = plain("臺", "Noto Sans CJK JP", "zh-hant", |c| c.size = Some(40.0), wm)
            .set_reading_range(0, 3, &[ReadingPair { base_len: 3, text: Arc::from("ㄊㄞˊ") }], ReadingLayout::Zhuyin)
            .unwrap();
        let end = if wm == WritingMode::HorizontalTb { [500.0, 0.0] } else { [0.0, 500.0] };
        let p_z_pt = compose_with(&mut composer, &zh, &Frame::point(), &fonts);
        let p_z_str = compose_with(&mut composer, &zh, &straight_path_frame([0.0, 0.0], end, 0), &fonts);
        assert_eq!(p_z_pt.result.playback.instances.len(), p_z_str.result.playback.instances.len());
        let d_off = [
            p_z_str.result.fragments[0].origin[0] - p_z_pt.result.fragments[0].origin[0],
            p_z_str.result.fragments[0].origin[1] - p_z_pt.result.fragments[0].origin[1],
        ];
        for (a, b) in p_z_pt.result.playback.instances.iter().zip(&p_z_str.result.playback.instances) {
            for k in 0..4 { assert!((a.transform.0[k] - b.transform.0[k]).abs() < 1e-4); }
            assert!(((a.transform.0[4] + d_off[0]) - b.transform.0[4]).abs() < 1e-3);
            assert!(((a.transform.0[5] + d_off[1]) - b.transform.0[5]).abs() < 1e-3);
        }
    }

    let colr_empty_c3 = plain("東", "Noto Sans CJK JP", "ja", |c| {
        c.size = Some(40.0);
        c.paint = Some(Arc::new(Style::new(vec![])));
    }, WritingMode::HorizontalTb)
        .set_reading_range(0, 3, &[ReadingPair { base_len: 3, text: Arc::from("😀") }], ReadingLayout::Apart)
        .unwrap();
    let p_colr_empty = compose_with(&mut composer, &colr_empty_c3, &Frame::point(), &fonts);
    assert!(!aux_instances(&p_colr_empty).is_empty(), "COLR emoji reading must keep font colors with empty C3");

    let mut comb_bmp = Story::plain(
        "東😀1京",
        FontDescriptor::new(vec!["Noto Sans CJK JP".into()]),
        CharStyle { face: 0, size: Some(40.0), language: Some("ja".into()), ..CharStyle::default() },
        ParagraphStyle::default(),
        WritingMode::VerticalRl,
    )
    .unwrap();
    comb_bmp.fonts = vec![
        FontDescriptor::new(vec!["Noto Sans CJK JP".into()]),
        FontDescriptor::new(vec!["BitmapEmoji".into()]),
    ]
    .into();
    comb_bmp.chars = vec![
        comb_bmp.chars[0].clone(),
        CharStyle { face: 1, size: Some(40.0), ..CharStyle::default() },
    ]
    .into();
    comb_bmp.runs = vec![(3, 0), (4, 1), (4, 0)].into();
    comb_bmp.spans = vec![Span {
        mark: 1,
        range: TextRange::new(3, 5),
        body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }),
    }]
    .into();
    comb_bmp.next_mark = Some(2);
    let p_cb = compose_with(&mut composer, &comb_bmp, &Frame::point(), &fonts);
    let cb_ci = p_cb.result.clusters.iter().position(|c| c.source.base == TextRange::new(3, 5)).unwrap() as u64;
    assert!(
        p_cb.result.playback.ink.iter().any(|d| matches!(d, ResultDraw::Image { cluster: Some(c), .. } if *c == cb_ci)),
        "bitmap emoji 😀 inside combined cell must emit R8 Image draw"
    );
}

#[test]
fn spaces_before_the_first_letter_do_not_empty_a_path() {
    let path = straight_path_frame([0.0, 0.0], [75.0, 0.0], 0);
    for (words, placed) in [("ABCD", 2), (" ABCD", 3), ("  ABCD", 4), (" ", 1), ("  ", 2)] {
        let story = plain(words, "Adwaita Sans", "en", |_| {}, WritingMode::HorizontalTb);
        let made = compose_with(&mut Composer::new(), &story, &path, &shipped_fonts());
        assert_eq!((made.result.consumed.len, made.result.clusters.len()), (placed, placed as usize), "{words:?}");
    }
}

#[test]
fn a_reading_counts_the_spacing_between_the_letters_of_its_word() {
    let pair = |base_len, text| ReadingPair { base_len, text: Arc::from(text) };
    let (whole, split) = ([pair(6, "一二三四五六")], [pair(3, "一二三"), pair(3, "四五六")]);
    for (writing, axis) in [(WritingMode::HorizontalTb, 0usize), (WritingMode::VerticalRl, 1)] {
        for (tracking, len, lines) in [(-0.2, 112.0, [0, 2]), (-0.2, 120.0, [1, 1]), (0.2, 118.0, [0, 2]), (0.2, 120.0, [1, 1])] {
            for (reading, layout, lines) in [(&whole[..], ReadingLayout::Apart, lines[0]), (&split, ReadingLayout::Together, lines[1])] {
                let story = plain("東京", "Noto Sans CJK JP", "ja", |c| c.tracking = Some(Length::em(tracking)), writing)
                    .set_reading_range(0, 6, reading, layout)
                    .unwrap();
                let frame = if axis == 0 { Frame::box_frame(len, 4000.0) } else { Frame::box_frame(4000.0, len) };
                let made = compose_with(&mut Composer::new(), &story, &frame, &shipped_fonts());
                let (mut low, mut high) = (0.0f64, 0.0f64);
                for cell in aux_clusters(&made) {
                    low = low.min(cell.origin[axis]);
                    high = high.max(cell.origin[axis] + cell.advance[axis]);
                }
                let placed = made.result.fragments.iter().filter(|line| line.source.aux.is_none()).count();
                let label = format!("{writing:?} {layout:?} {tracking} em in {len}: {placed} lines, reading {low}..{high}");
                assert_eq!(placed, lines, "{label}");
                assert!(low >= -1e-6 && high <= len + 1e-6, "{label}");
            }
        }
    }
}

#[test]
fn a_reading_over_spaced_right_to_left_letters_stays_in_the_box_and_over_them() {
    for tracking in [0.2, -0.2] {
        let story = plain("در", "Amiri", "ar", |c| c.tracking = Some(Length::em(tracking)), WritingMode::HorizontalTb)
            .set_reading_range(0, 4, &[ReadingPair { base_len: 4, text: Arc::from("一二三四") }], ReadingLayout::Apart)
            .unwrap();
        let made = compose_with(&mut Composer::new(), &story, &Frame::box_frame(120.0, 200.0), &shipped_fonts());
        let span = |cells: Vec<&ResultCluster>| {
            let ends = cells.iter().map(|cell| [cell.origin[0], cell.origin[0] + cell.advance[0]]);
            ends.reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])]).unwrap()
        };
        let reading = span(aux_clusters(&made));
        let word = span(made.result.clusters.iter().filter(|cell| cell.source.aux.is_none()).collect());
        assert!((reading[0] - 40.0).abs() < 1e-6 && (reading[1] - 120.0).abs() < 1e-6, "{tracking} em: reading at {reading:?}");
        assert!((word[0] - 40.0).abs() < 1e-6 && (word[1] - 120.0).abs() < 1e-6, "{tracking} em: letters with their room at {word:?}");
    }
}
