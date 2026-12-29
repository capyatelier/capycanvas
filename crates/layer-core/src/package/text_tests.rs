use super::text_wire::{SetReader, WireReader, WireWriter};
use std::sync::Arc;
use crate::authored::{
    Affine64,
    text::*,
    vector::{Anchor, AnchorKind, FillRule, PathGeometry, Slot, Subpath},
};
use crate::color::{RgbColor, RgbSpace};

pub(super) fn decode_story(data: &[u8], v19_len: usize, state: &mut CheckState) -> CheckResult<Option<Story>> {
    let (story, max_media) = super::text_story::decode_story_parsed(data, state);
    if max_media.is_some_and(|m| m >= v19_len as u64) {
        state.settle(30, "S paint media index outside V19");
        return Ok(None);
    }
    Ok(story)
}
pub(super) fn decode_frame(data: &[u8], v22_len: usize, state: &mut CheckState) -> CheckResult<Option<Frame>> {
    let (frame, max_link) = super::text_frame::decode_frame_parsed(data, state);
    if max_link.is_some_and(|m| m >= v22_len as u64) {
        state.settle(30, "F operand V22 index out of range");
        return Ok(None);
    }
    Ok(frame)
}
pub(super) fn decode_result(
    data: &[u8],
    media: &[usize],
    slots: &[Slot],
    story: Option<&Story>,
    frame: Option<&Frame>,
    state: &mut CheckState,
) -> CheckResult<super::text_result::DecodedResult> {
    let mut dec = super::text_result::decode_result_independent(data, state)?;
    super::text_result::check_result_media(&dec, media, slots)?;
    if !state.is_settled() && let (Some(r), Some(s), Some(f)) = (&dec.full, story, frame) {
        super::text_result::check_result_links(r, s, f, state);
        if state.is_settled() { dec.full = None; }
    }
    Ok(dec)
}

#[test]
fn step1_primitives_roundtrip_and_canonicalize_negative_zero() {
    let mut w = WireWriter::new();
    w.u(0);
    w.u(127);
    w.u(128);
    w.u(u64::MAX);
    w.z(0);
    w.z(-1);
    w.z(1);
    w.z(i64::MIN);
    w.z(i64::MAX);
    w.bool(false);
    w.bool(true);
    w.q(-0.0);
    w.h(-0.0);
    w.xy([-0.0, 12.5]);
    w.rect([1., 2., 16., 32.]);
    w.matrix(Affine64([1., -0.0, -0.0, 1., -0.0, -0.0]));
    w.tag4(Tag4(*b"liga"));
    w.hash(&[0xab; 32]);
    w.str("東京");
    w.range(TextRange::new(3, 6));
    w.length(Length::em(-0.0));
    w.rule(FillRule::EvenOdd);
    let geo = PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0., 0.]), Anchor::corner([10., 0.])], false)]).unwrap();
    w.geometry(&geo);
    let color = RgbColor::new(RgbSpace::Srgb, [-0.0, 0.5, 1.0, 1.0]).unwrap();
    w.color_18(&color);

    let bytes = w.into_bytes();
    let mut r = WireReader::new(&bytes);
    assert_eq!(r.u().unwrap(), 0);
    assert_eq!(r.u().unwrap(), 127);
    assert_eq!(r.u().unwrap(), 128);
    assert_eq!(r.u().unwrap(), u64::MAX);
    assert_eq!(r.z().unwrap(), 0);
    assert_eq!(r.z().unwrap(), -1);
    assert_eq!(r.z().unwrap(), 1);
    assert_eq!(r.z().unwrap(), i64::MIN);
    assert_eq!(r.z().unwrap(), i64::MAX);
    assert!(!r.bool().unwrap());
    assert!(r.bool().unwrap());
    let q = r.q().unwrap();
    assert_eq!(q.to_bits(), 0.0f64.to_bits());
    let h = r.h().unwrap();
    assert_eq!(h.to_bits(), 0.0f32.to_bits());
    assert_eq!(r.xy().unwrap().map(f64::to_bits), [0.0f64.to_bits(), 12.5f64.to_bits()]);
    assert_eq!(r.rect_raw().unwrap(), [1., 2., 16., 32.]);
    let m = r.matrix().unwrap();
    assert!(m.0.iter().all(|v| v.to_bits() != (-0.0f64).to_bits()));
    assert_eq!(Tag4(r.take(4).unwrap().try_into().unwrap()), Tag4(*b"liga"));
    assert_eq!(r.hash().unwrap(), [0xab; 32]);
    assert_eq!(r.str().unwrap(), "東京");
    assert_eq!(r.range().unwrap(), TextRange::new(3, 6));
    let (unit, val) = r.length_raw().unwrap();
    assert_eq!(LengthUnit::from_byte(unit), Some(LengthUnit::Em));
    assert_eq!(val.to_bits(), 0.0f64.to_bits());
    assert_eq!(r.rule(CheckOutcome::Picture, 56).unwrap(), FillRule::EvenOdd);
    assert_eq!(r.geometry_prefix(CheckError::invalid(19, "empty"), CheckError::picture(6, "limit"), CheckError::picture(21, "unsup"), None).unwrap(), geo);
    let c = r.color_18(CheckOutcome::Picture, 21).unwrap();
    assert_eq!(c.rgba[0].to_bits(), 0.0f32.to_bits());
    assert!(r.finish().is_ok());

    let neg_q_bytes = (-0.0f64).to_le_bytes();
    assert_eq!(WireReader::new(&neg_q_bytes).q().unwrap().to_bits(), 0.0f64.to_bits());
    let neg_h_bytes = (-0.0f32).to_le_bytes();
    assert_eq!(WireReader::new(&neg_h_bytes).h().unwrap().to_bits(), 0.0f32.to_bits());
    assert_eq!(canon_f64(-0.0).to_bits(), 0.0f64.to_bits());
    assert_eq!(canon_f32(-0.0).to_bits(), 0.0f32.to_bits());
}

#[test]
fn step1_rejects_malformed_primitives_sets_and_unbounded_counts() {
    assert_eq!(WireReader::new(&[0x80, 0x00]).u().unwrap_err().rule, 2);
    assert_eq!(WireReader::new(&[0xff; 10]).u().unwrap_err().rule, 2);
    assert_eq!(WireReader::new(&[0x80; 9]).u().unwrap_err().rule, 2);
    assert_eq!(WireReader::new(&[2]).bool().unwrap_err().rule, 2);
    assert_eq!(WireReader::new(&f64::NAN.to_le_bytes()).q().unwrap_err().rule, 2);
    assert_eq!(WireReader::new(&f64::INFINITY.to_le_bytes()).q().unwrap_err().rule, 2);
    assert_eq!(WireReader::new(&f32::NEG_INFINITY.to_le_bytes()).h().unwrap_err().rule, 2);
    assert_eq!(WireReader::new(&[2, 0xff, 0xfe]).str().unwrap_err().rule, 2);

    let mut over_container = WireWriter::new();
    over_container.u(10);
    over_container.raw(&[1, 2, 3]);
    assert_eq!(WireReader::new(&over_container.into_bytes()).blob().unwrap_err().rule, 3);

    let mut impossible_list = WireWriter::new();
    impossible_list.u(100);
    impossible_list.raw(&[0; 10]);
    assert_eq!(WireReader::new(&impossible_list.into_bytes()).list_count(1, MAX_LIST).unwrap_err().outcome, CheckOutcome::Invalid);

    let mut over_limit = WireWriter::new();
    over_limit.u((MAX_SMALL_TABLE + 1) as u64);
    over_limit.raw(&vec![0u8; MAX_SMALL_TABLE + 1]);
    let err = WireReader::new(&over_limit.into_bytes()).list_count(1, MAX_SMALL_TABLE).unwrap_err();
    assert_eq!((err.outcome, err.rule), (CheckOutcome::Picture, 6));

    let check_set = |data: &[u8]| -> CheckResult<()> {
        let mut s = SetReader::new(data);
        while s.next_attr()?.is_some() {}
        Ok(())
    };
    assert_eq!(check_set(&[0x00, 0x00]).unwrap_err().rule, 4);
    let mut dup_set = WireWriter::new();
    dup_set.attr(1, 0, &[1]);
    dup_set.attr(1, 0, &[2]);
    assert_eq!(check_set(&dup_set.into_bytes()).unwrap_err().rule, 4);
    let mut rev_set = WireWriter::new();
    rev_set.attr(2, 0, &[1]);
    rev_set.attr(1, 0, &[2]);
    assert_eq!(check_set(&rev_set.into_bytes()).unwrap_err().rule, 4);
    let mut dup_flag_set = WireWriter::new();
    dup_flag_set.attr(1, 0, &[]);
    dup_flag_set.attr(1, 1, &[]);
    assert_eq!(check_set(&dup_flag_set.into_bytes()).unwrap_err().rule, 4);
}

#[test]
fn step1_outcome_precedence_and_helpers() {
    let mut state = CheckState::default();
    state.settle(8, "unknown field");
    assert_eq!(state.resolve(), CheckOutcome::Settled);
    state.picture(6, "limit exceeded");
    assert_eq!(state.resolve(), CheckOutcome::Picture);
    state.invalid(3, "truncated");
    assert_eq!(state.resolve(), CheckOutcome::Invalid);

    assert!(check_invertible(Affine64::default()));
    assert!(!check_invertible(Affine64([1., 2., 2., 4., 0., 0.])));
    assert!(is_valid_catalog_id("noto-sans-cjk.1"));
    assert!(!is_valid_catalog_id("Noto"));
    assert!(!is_valid_catalog_id("-bad"));
    assert!(is_valid_language_tag("zh-Hant-TW"));
    assert!(!is_valid_language_tag(""));
    assert!(!is_valid_language_tag("toolongsubtag"));
    assert!(!is_valid_language_tag("en-"));
    assert!(Tag4(*b"Latn").is_script());
    assert!(!Tag4(*b"latn").is_script());
    assert!(!Tag4(*b"LATN").is_script());
    assert!(has_hard_break("a\nb"));
    assert!(has_hard_break("a\u{2028}b"));
    assert!(!has_hard_break("a\rb"));
    assert_eq!(max_compressed_text_bytes(100), 130);
    assert_eq!(max_compressed_text_bytes(16 << 20), 20 + (((16u128 << 20) * 110) / 100) as u64);
}

fn unhex(s: &str) -> Vec<u8> {
    let hex: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    hex.as_chunks::<2>().0.iter().map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect()
}

#[test]
fn step2_spec_section15_story_matches_exact_52_bytes() {
    use super::text_story::encode_story;
    use crate::authored::text::*;
    let expected = unhex(
        "20 01 41
         40 07 01 05 20 03 01 01 41
         60 05 01 03 20 01 00
         80 01 02 01 00
         a0 01 03 01 01 00
         c0 01 03 01 00 00
         e0 01 09 01 01 04 00 01 03 20 01 00
         a0 02 01 02",
    );
    assert_eq!(expected.len(), 52);
    let mut state = CheckState::default();
    let story = decode_story(&expected, 0, &mut state).unwrap().unwrap();
    assert_eq!(state.resolve(), CheckOutcome::Fine);
    assert_eq!(story.text.as_ref(), "A");
    assert_eq!(story.fonts.len(), 1);
    assert_eq!(story.fonts[0].families.as_ref(), &["A".into()]);
    assert_eq!(story.chars.len(), 1);
    assert_eq!(story.chars[0].face, 0);
    assert_eq!(story.paragraphs.len(), 1);
    assert_eq!(story.paragraphs[0], ParagraphStyle::default());
    assert_eq!(story.runs.as_ref(), &[(1, 0)]);
    assert_eq!(story.para_rows.as_ref(), &[(0, 0)]);
    assert_eq!(story.spans.len(), 1);
    assert_eq!(story.spans[0].mark, 1);
    assert_eq!(story.spans[0].range, TextRange::new(0, 1));
    assert_eq!(story.spans[0].body, SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }));
    assert_eq!(story.writing, None);
    assert_eq!(story.next_mark, Some(2));
    assert_eq!(encode_story(&story), expected);
}

#[test]
fn step2_story_all_fields_absent_zero_default_and_outcomes() {
    use super::text_story::encode_story;
    use crate::authored::{text::*, vector::*};
    let mut d0 = FontDescriptor::new(vec!["Noto Sans CJK JP".into(), "Sans".into()]);
    d0.subfamily = Some("Bold".into());
    d0.postscript = Some("NotoSansCJKjp-Bold".into());
    d0.version = Some("2.004".into());
    d0.weight = Some(700.);
    d0.width = Some(1.);
    d0.slant = Some(FontSlant::Oblique(0.));
    d0.face = Some(0);
    d0.digest = Some([0x11; 32]);
    d0.catalog = Some("noto-sans-cjk.1".into());

    let grad = Arc::new(Gradient {
        kind: GradientKind::Linear { start: [0., 0.], end: [1., 0.] },
        box_mode: GradientBox::WholeText,
        spread: GradientSpread::Pad,
        mix: GradientMix::Srgb,
        transform: Affine64::default(),
        stops: Box::from([(0., RgbColor::BLACK), (1., RgbColor::WHITE)]),
    });
    let mut c0 = CharStyle::new(0);
    c0.size = Some(24.);
    c0.paint = Some(Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::Gradient { gradient: grad, unknown: None }, unknown: None })])));
    c0.language = Some("zh-hant-tw".into());
    c0.tracking = Some(Length::px(0.));
    c0.kerning = Some(Kerning::Metrics);
    c0.leading = Some(Length::em(1.2));
    c0.baseline_shift = Some(Length::em(-0.1));
    c0.scale_x = Some(1.);
    c0.scale_y = Some(1.25);
    c0.case = Some(TextCase::SmallCaps);
    c0.position = Some(TextPosition::Superscript);
    c0.synthesis = Some(3);
    c0.decoration = Some(5);
    c0.orientation = Some(GlyphOrientation::Upright);
    c0.features = Some(Box::from([(Tag4(*b"kern"), 1), (Tag4(*b"liga"), 0)]));
    c0.axes = Some(Box::from([(Tag4(*b"wght"), 700.)]));
    c0.optical_size = Some(OpticalSize::FontDefault);
    c0.overlap = Some(OverlapMode::Stacked);
    c0.emphasis = Some(Emphasis { kind: EmphasisKind::Own("★".into()), side: EmphasisSide::Over });
    c0.digits = Some(DigitStyle::Persian);
    c0.underline_side = Some(UnderlineSide::Right);

    let mut c_empty_paint = CharStyle::new(0);
    c_empty_paint.paint = Some(Arc::new(Style::default()));

    let p0 = ParagraphStyle {
        alignment: Some(TextAlign::Justify),
        last_line: Some(TextAlign::Center),
        direction: Some(TextDirection::Rtl),
        first_indent: Some(Length::em(1.)),
        start_indent: Some(Length::px(6.)),
        end_indent: Some(Length::px(0.)),
        spacing: Some([Length::px(0.), Length::em(0.5)]),
        auto_leading: Some(1.2),
        breaks: Some(LineBreaks::Even),
        hyphens: Some(Hyphens::On),
        mixed_sizes: Some(MixedSizeAlign::Baseline),
        upright_numbers: Some((2, true)),
        break_rules: Some(BreakRules::Strict),
        hanging_stops: Some(HangingStops::WhenNeeded),
        punctuation_width: Some(PunctuationWidth::Half),
        gap_beside_latin: Some(Length::px(0.)),
        korean_breaks: Some(KoreanBreaks::Syllables),
        justification: Some(Justification::Spaces),
    };

    let outline = TextOutline {
        rule: FillRule::NonZero,
        contours: std::sync::Arc::from([OutlineContour {
            start: [0., 0.],
            segments: Box::from([OutlineSegment::Line([1., 0.]), OutlineSegment::Cubic([1., 0.5], [0.5, 1.], [0., 1.])]),
        }]),
    };
    let treat_paints = Arc::new(StepList::new(vec![
        StepEntry::Paint(PaintEntry::Stroke(Stroke::new(Paint::color(RgbColor::BLACK), 2.))),
        StepEntry::Contents { unknown: None },
    ]));
    let text: Arc<str> = "東京AB\nC".into();
    let story = Story {
        text: text.clone(),
        fonts: Box::from([d0]),
        chars: Box::from([c0, c_empty_paint]),
        paragraphs: Box::from([p0, ParagraphStyle::default()]),
        runs: Box::from([(6, 0), (4, 1)]),
        para_rows: Box::from([(0, 0), (1, 1)]),
        spans: Box::from([
            Span {
                mark: 1,
                range: TextRange::new(0, 6),
                body: SpanBody::Reading(ReadingSpan {
                    pairs: Box::from([
                        ReadingPair { base_len: 3, text: "とう".into() },
                        ReadingPair { base_len: 3, text: "きょう".into() },
                    ]),
                    layout: Some(ReadingLayout::Together),
                    style: Some(1),
                    side: Some(ReadingSide::Over),
                    overhang: Some(ReadingOverhang::None),
                }),
            },
            Span {
                mark: 2,
                range: TextRange::new(0, 3),
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    unit: Some(TreatmentUnit::Whole),
                    pivot: Some(TreatmentPivot { anchor: PivotAnchor::Center, inline: Length::em(0.), descent: Length::px(2.) }),
                    transform: Some(TreatmentTransform { scale_inline: 1.1, scale_descent: 0.9, shear: 0.1, turn: 0.2 }),
                    offset: Some([Length::em(0.1), Length::px(-2.)]),
                    advance: Some(Length::px(0.)),
                    hidden: Some(false),
                    order: Some(-1),
                    paints: Some(treat_paints),
                    replacement: Some(TreatmentReplacement::Glyph { face: 0, gid: 42 }),
                    opacity: Some(0.5),
                })),
            },
            Span {
                mark: 3,
                range: TextRange::new(3, 3),
                body: SpanBody::Treatment(Box::new(TreatmentSpan {
                    replacement: Some(TreatmentReplacement::Drawing { outline, advance: 1. }),
                    ..TreatmentSpan::default()
                })),
            },
            Span { mark: 4, range: TextRange::new(6, 2), body: SpanBody::Pair(PairSpan { seam: 1, kern: Some(Length::em(-0.05)) }) },
            Span { mark: 5, range: TextRange::new(6, 2), body: SpanBody::Fit(FitSpan { length: 40., adjust: Some(FitAdjust::Stretch) }) },
            Span { mark: 6, range: TextRange::new(6, 2), body: SpanBody::Upright(UprightSpan { mode: UprightMode::Separate }) },
            Span { mark: 7, range: TextRange::new(6, 1), body: SpanBody::Pen(PenSpan { x: Some(0.), y: Some(10.), dx: Some(Length::px(2.)), dy: Some(Length::em(0.5)), anchor: Some(PenAnchor::Center) }) },
        ]),
        writing: Some(WritingMode::VerticalRl),
        next_mark: Some(8),
    };
    let bytes = encode_story(&story);
    let mut state = CheckState::default();
    let decoded = decode_story(&bytes, 0, &mut state).unwrap().unwrap();
    assert_eq!(state.resolve(), CheckOutcome::Fine);
    assert_eq!(decoded, story);
    assert_eq!(encode_story(&decoded), bytes);
    assert!(decoded.chars[1].paint.as_ref().is_some_and(|s| s.entries.is_empty()));
    assert_eq!(decoded.paragraphs[0].gap_beside_latin, Some(Length::px(0.)));
    assert_eq!(decoded.paragraphs[1].gap_beside_latin, None);

    let mut bad_idx = story.clone();
    bad_idx.runs = Box::from([(6, 99), (4, 1)]);
    let mut state = CheckState::default();
    assert!(decode_story(&encode_story(&bad_idx), 0, &mut state).unwrap().is_none());
    assert_eq!(state.resolve(), CheckOutcome::Settled);

    let mut with_unknown = encode_story(&bad_idx);
    let mut w = WireWriter::new();
    w.raw(&with_unknown);
    w.attr(99, 0, &[1, 2, 3]);
    with_unknown = w.into_bytes();
    let mut state = CheckState::default();
    assert!(decode_story(&with_unknown, 0, &mut state).unwrap().is_none());
    assert_eq!(state.resolve(), CheckOutcome::Settled);

    let mut overrun = story.clone();
    overrun.runs = Box::from([(99, 0)]);
    let mut state = CheckState::default();
    assert!(decode_story(&encode_story(&overrun), 0, &mut state).unwrap().is_none());
    assert_eq!(state.resolve(), CheckOutcome::Settled);

    let crossing_spans: Vec<Span> = (0..70u64).map(|i| Span {
        mark: i + 1,
        range: TextRange::new(i, 2),
        body: SpanBody::Fit(FitSpan { length: 10., adjust: None }),
    }).collect();
    let crossing = Story {
        text: "a".repeat(80).into(),
        fonts: Box::from([FontDescriptor::new(vec!["A".into()])]),
        chars: Box::from([CharStyle::new(0)]),
        paragraphs: Box::from([ParagraphStyle::default()]),
        runs: Box::from([(80, 0)]),
        para_rows: Box::from([(0, 0)]),
        spans: crossing_spans.into(),
        writing: None,
        next_mark: Some(71),
    };
    let mut state = CheckState::default();
    assert!(decode_story(&encode_story(&crossing), 0, &mut state).unwrap().is_none());
    assert_eq!(state.resolve(), CheckOutcome::Settled);
}

#[test]
fn step3_spec_section15_frame_matches_exact_21_bytes() {
    use super::text_frame::encode_frame;
    let expected = unhex(
        "20 01 01 \
         40 10 00 00 00 00 00 00 30 40 00 00 00 00 00 00 40 40",
    );
    assert_eq!(expected.len(), 21);

    let mut state = CheckState::default();
    let frame = decode_frame(&expected, 0, &mut state).unwrap().unwrap();
    assert_eq!(state.resolve(), CheckOutcome::Fine);
    assert_eq!(frame, Frame::box_frame(16., 32.));
    assert_eq!(encode_frame(&frame), expected);
}

#[test]
fn step3_frame_all_kinds_operands_f4_f5_f12_and_balloons() {
    use super::text_frame::{decode_balloon, encode_balloon, encode_frame};
    use super::vector_records::{self, Reading};
    use crate::authored::vector::{ItemId, PathItem, Style};

    let closed_tri = Arc::new(PathGeometry::new(vec![Subpath::new(&[
        Anchor::corner([0., 0.]), Anchor::corner([40., 0.]), Anchor::corner([20., 30.]),
    ], true)]).unwrap());
    let open_line = Arc::new(PathGeometry::new(vec![Subpath::new(&[
        Anchor::corner([0., 0.]), Anchor::corner([50., 0.]),
    ], false)]).unwrap());

    let point = Frame::point();
    let mut state = CheckState::default();
    assert_eq!(decode_frame(&encode_frame(&point), 0, &mut state).unwrap(), Some(point));
    assert_eq!(state.resolve(), CheckOutcome::Fine);

    let mut path_f = Frame::path(open_line.clone());
    path_f.start = Some(Length::fraction(0.));
    path_f.end = Some(Length::px(-5.));
    path_f.path_flags = Some(3);
    path_f.path_align = Some(PathAlign::Center);
    let mut state = CheckState::default();
    assert_eq!(decode_frame(&encode_frame(&path_f), 0, &mut state).unwrap(), Some(path_f.clone()));
    assert_eq!(state.resolve(), CheckOutcome::Fine);

    let mut bad_end_same_unit = path_f.clone();
    bad_end_same_unit.end = Some(Length::fraction(-0.1));
    let mut state = CheckState::default();
    assert!(decode_frame(&encode_frame(&bad_end_same_unit), 0, &mut state).unwrap().is_none());
    assert_eq!(state.resolve(), CheckOutcome::Settled);

    let mut absent_f4_neg_px_f5 = Frame::path(open_line.clone());
    absent_f4_neg_px_f5.end = Some(Length::px(-1.));
    let mut state = CheckState::default();
    assert!(decode_frame(&encode_frame(&absent_f4_neg_px_f5), 0, &mut state).unwrap().is_none());
    assert_eq!(state.resolve(), CheckOutcome::Settled);

    let mut dot_f3 = Frame::path(Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::new([0., 0.], [5., 0.], [10., 0.], AnchorKind::CORNER)], true)]).unwrap()));
    dot_f3.start = None;
    let mut state = CheckState::default();
    assert!(decode_frame(&encode_frame(&dot_f3), 0, &mut state).unwrap().is_none());
    assert_eq!(state.resolve(), CheckOutcome::Settled);

    let area = Frame {
        kind: FrameKind::Area,
        block_align: Some(BlockAlign::Justify),
        regions: Some(Box::from([
            Region {
                operands: Box::from([
                    Operand::Owned { geometry: closed_tri.clone(), rule: FillRule::EvenOdd, transform: Affine64::default() },
                    Operand::Linked { link: 0, part_key: 1 },
                ]),
                padding: Padding::Edges([1., 2., 3., 4.]),
            },
            Region { operands: Box::from([Operand::Linked { link: 1, part_key: 0 }]), padding: Padding::Disk(0.) },
        ])),
        exclusions: Some(Box::from([Exclusion { operand: Operand::Linked { link: 1, part_key: 0 }, distance: 0. }])),
        fit: Some(FrameFit { mode: FitMode::Grow, min_ratio: 1., max_ratio: 2.5 }),
        ..Frame::point()
    };
    let area_bytes = encode_frame(&area);
    let mut state = CheckState::default();
    assert_eq!(decode_frame(&area_bytes, 2, &mut state).unwrap(), Some(area.clone()));
    assert_eq!(state.resolve(), CheckOutcome::Fine);

    let mut state = CheckState::default();
    assert!(decode_frame(&area_bytes, 1, &mut state).unwrap().is_none());
    assert_eq!(state.resolve(), CheckOutcome::Settled);

    let mut bad_auto_shrink = Frame::box_frame(100., 50.);
    bad_auto_shrink.sizing = Some(BoxSizing::AutoBlock);
    bad_auto_shrink.fit = Some(FrameFit { mode: FitMode::Shrink, min_ratio: 0.5, max_ratio: 1. });
    let mut state = CheckState::default();
    assert!(decode_frame(&encode_frame(&bad_auto_shrink), 0, &mut state).unwrap().is_none());
    assert_eq!(state.resolve(), CheckOutcome::Settled);

    let mut w = WireWriter::new();
    w.attr(1, 0, &[3]);
    w.attr_with(10, 0, |b| { b.u(1); b.u(1); b.byte(9); b.raw(&[0xaa, 0xbb]); });
    w.attr_with(12, 0, |b| { b.byte(0); b.q(1.); b.q(1.); });
    let mut state = CheckState::default();
    assert!(decode_frame(&w.into_bytes(), 0, &mut state).unwrap().is_none());
    assert_eq!(state.resolve(), CheckOutcome::Settled);

    let mut w = WireWriter::new();
    w.attr(1, 0, &[3]);
    w.attr_with(10, 0, |b| { b.u(1); b.u(1); b.byte(9); b.raw(&[0xaa]); });
    w.attr(12, 0, &[0, 1]);
    let mut state = CheckState::default();
    assert!(decode_frame(&w.into_bytes(), 0, &mut state).unwrap().is_none());
    assert_eq!(state.resolve(), CheckOutcome::Settled);

    let recipe = BalloonRecipe {
        next_key: 11,
        bodies: Box::from([
            BalloonBody { key: 1, frame: [0., 0., 100., 60.], rotation: 0., pin: [50., 30.], scale: 1., kind: BalloonBodyKind::Ellipse },
            BalloonBody { key: 2, frame: [10., 10., 80., 40.], rotation: 0.25, pin: [50., 30.], scale: 1.2, kind: BalloonBodyKind::RoundedRect([10., 10., 5., 5.]) },
            BalloonBody { key: 3, frame: [0., 0., 50., 50.], rotation: 0., pin: [25., 25.], scale: 1., kind: BalloonBodyKind::Burst { reps: 12, depth: 0.3, phase: 0. } },
            BalloonBody { key: 4, frame: [0., 0., 50., 50.], rotation: 0., pin: [25., 25.], scale: 1., kind: BalloonBodyKind::Cloud { reps: 8, depth: 0.2, phase: 0.5 } },
            BalloonBody { key: 5, frame: [0., 0., 50., 50.], rotation: 0., pin: [25., 25.], scale: 1., kind: BalloonBodyKind::Wavy { reps: 6, depth: 0.15, phase: -0.2 } },
            BalloonBody { key: 6, frame: [0., 0., 40., 30.], rotation: 0., pin: [20., 15.], scale: 1., kind: BalloonBodyKind::Drawn { geometry: closed_tri.clone(), rule: FillRule::NonZero } },
        ]),
        tails: Box::from([
            BalloonTail { key: 7, body_key: 1, attach: 0.25, centerline: open_line.clone(), base_width: 12., kind: BalloonTailKind::Pointed },
            BalloonTail { key: 8, body_key: 2, attach: 0.5, centerline: open_line.clone(), base_width: 8., kind: BalloonTailKind::Round },
            BalloonTail { key: 9, body_key: 3, attach: 0.75, centerline: open_line.clone(), base_width: 10., kind: BalloonTailKind::Bubbles { count: 3, last_fraction: 0.4 } },
            BalloonTail { key: 10, body_key: 1, attach: 0.1, centerline: open_line.clone(), base_width: 6., kind: BalloonTailKind::Link { other_body: 2, other_attach: 0.9, other_width: 5. } },
        ]),
    };
    let mut path = PathItem::new(ItemId(1), closed_tri.clone(), Arc::new(Style::default()));
    path.balloon = Some(Arc::new(recipe.clone()));
    let chunk = crate::authored::vector::VectorChunk::new(vec![crate::authored::vector::Record::Path(path.clone())]);
    let encoded = vector_records::encode_chunk(&chunk);
    let decoded = vector_records::decode_chunk(&encoded, 1, &mut Reading::default()).unwrap();
    let crate::authored::vector::Record::Path(got) = &decoded.records()[0] else { panic!("expected path") };
    assert_eq!(got.balloon.as_deref(), Some(&recipe));
    assert_eq!(vector_records::encode_chunk(&decoded), encoded);

    let stale_v14 = encode_balloon(&recipe, [0xee; 16]);
    assert!(decode_balloon(&stale_v14).is_some());
    let mut stale_path = PathItem::new(ItemId(1), closed_tri.clone(), Arc::new(Style::default()));
    stale_path.unknown = Some(Arc::from([crate::authored::vector::UnknownProperty { tag: vector_records::LIVE_SHAPE, value: stale_v14.clone().into() }]));
    let stale_bytes = vector_records::encode_chunk(&crate::authored::vector::VectorChunk::new(vec![crate::authored::vector::Record::Path(stale_path)]));
    let stale_dec = vector_records::decode_chunk(&stale_bytes, 1, &mut Reading::default()).unwrap();
    let crate::authored::vector::Record::Path(stale_got) = &stale_dec.records()[0] else { panic!("expected path") };
    assert!(stale_got.balloon.is_none());
    assert_eq!(stale_got.unknown.as_ref().unwrap()[0].value.as_ref(), stale_v14.as_slice());

    let mut bad_tail_link = recipe.clone();
    bad_tail_link.tails = Box::from([BalloonTail { key: 7, body_key: 1, attach: 0.1, centerline: open_line, base_width: 6., kind: BalloonTailKind::Link { other_body: 1, other_attach: 0.2, other_width: 5. } }]);
    assert!(decode_balloon(&encode_balloon(&bad_tail_link, [0; 16])).is_none());
}

#[test]
fn step4_spec_section15_k5_matches_exact_35_bytes_and_outer_rules() {
    use super::text_frame::encode_frame;
    use super::text_story::encode_story;
    use super::vector_records::{self, Reading};
    use crate::authored::{
        Resource,
        vector::{ItemId, PathItem, Record, Slot, Style, VectorChunk, VectorObject},
    };
    let expected_k5 = unhex(
        "50 01 20 e8 03 01 00 88 04 01 01 c0 04 15 \
         20 01 01 \
         40 10 00 00 00 00 00 00 30 40 00 00 00 00 00 00 40 40",
    );
    assert_eq!(expected_k5.len(), 35);

    let frame = Frame::box_frame(16., 32.);
    let text = TextItem::new(ItemId(1), 0, 1, encode_frame(&frame).into());
    let chunk = VectorChunk::new(vec![Record::Text(Box::new(text.clone()))]);
    let encoded = vector_records::encode_chunk(&chunk);
    assert_eq!(encoded, expected_k5);
    let mut reading = Reading::slots(2);
    let decoded = vector_records::decode_chunk(&encoded, 1, &mut reading).unwrap();
    assert_eq!(decoded.records()[0], Record::Text(Box::new(text)));

    let closed_tri = Arc::new(PathGeometry::new(vec![Subpath::new(&[
        Anchor::corner([0., 0.]), Anchor::corner([40., 0.]), Anchor::corner([20., 30.]),
    ], true)]).unwrap());
    let recipe = BalloonRecipe {
        next_key: 2,
        bodies: Box::from([BalloonBody { key: 1, frame: [0., 0., 40., 30.], rotation: 0., pin: [20., 15.], scale: 1., kind: BalloonBodyKind::Ellipse }]),
        tails: Box::default(),
    };
    let mut path = PathItem::new(ItemId(1), closed_tri.clone(), Arc::new(Style::default()));
    path.balloon = Some(Arc::new(recipe));
    let story = Story {
        text: "A".into(),
        fonts: Box::from([FontDescriptor::new(vec!["A".into()])]),
        chars: Box::from([CharStyle::new(0)]),
        paragraphs: Box::from([ParagraphStyle::default()]),
        runs: Box::from([(1, 0)]),
        para_rows: Box::from([(0, 0)]),
        spans: Box::default(),
        writing: None,
        next_mark: None,
    };
    let mut grow_frame = Frame::area(vec![Region { operands: Box::from([Operand::Linked { link: 0, part_key: 1 }]), padding: Padding::Disk(0.) }]);
    grow_frame.fit = Some(FrameFit { mode: FitMode::Grow, min_ratio: 1., max_ratio: 2. });
    let mut t1 = TextItem::new(ItemId(2), 0, 1, encode_frame(&grow_frame).into());
    t1.links = Box::from([ItemId(1)]);
    let mut t2 = TextItem::new(ItemId(3), 0, 1, encode_frame(&grow_frame).into());
    t2.links = Box::from([ItemId(1)]);
    let spec_r = unhex(
        "20 02 00 01 \
         40 05 01 00 00 00 00 \
         60 01 00 \
         80 01 01 00 \
         a0 01 01 00 \
         c0 01 1e 01 00 01 00 00 00 00 00 00 00 00 02 \
         00 00 00 80 3f 00 00 00 00 \
         00 00 00 00 00 00 00 80 3f \
         e0 01 34 01 00 00 00 \
         00 00 00 00 00 00 f0 3f 00 00 00 00 00 00 00 00 \
         00 00 00 00 00 00 00 00 00 00 00 00 00 00 f0 3f \
         00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
         80 02 25 01 00 22 01 00 00 1e 20 00 1b ec 01 18 40 00 15 a0 03 12 \
         00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 80 3f \
         a0 02 03 01 00 00 \
         c0 02 08 00 00 00 00 00 00 f0 3f",
    );
    let slots = Arc::from([
        Slot::TextStory(Resource::from(encode_story(&story))),
        Slot::TextResult(Resource::from(spec_r)),
    ]);
    let mut chunks = VectorObject::from_records(vec![Record::Path(path.clone()), Record::Text(Box::new(t1.clone()))]).chunks().to_vec();
    super::text_frame::resolve_vector_texts(&mut chunks, &slots).unwrap();
    assert!(!chunks[0].records()[1].text().unwrap().state.is_settled());

    let mut conflict = VectorObject::from_records(vec![Record::Path(path.clone()), Record::Text(Box::new(t1.clone())), Record::Text(Box::new(t2))]).chunks().to_vec();
    super::text_frame::resolve_vector_texts(&mut conflict, &slots).unwrap();
    assert!(conflict[0].records()[1].text().unwrap().state.is_settled());
    assert!(conflict[0].records()[2].text().unwrap().state.is_settled());
    let conflict_obj = VectorObject::with_slots(conflict, slots.clone());
    let pos1 = conflict_obj.find(ItemId(1)).unwrap();
    assert!(conflict_obj.replace([(pos1, None)]).validate_changed(&conflict_obj).is_err());
    let moved_path = path.transformed(Affine64([1., 0., 0., 1., 5., 5.]), false).unwrap();
    assert!(moved_path.balloon.is_some());
    assert!(conflict_obj.with_paths([(pos1, moved_path)]).unwrap().validate_changed(&conflict_obj).is_ok());
    assert!(path.transformed(Affine64([2., 0., 0., 1., 0., 0.]), false).unwrap().balloon.is_some());
    let plain_path = PathItem { balloon: None, ..path.clone() };
    assert!(conflict_obj.with_paths([(pos1, plain_path)]).unwrap().validate_changed(&conflict_obj).is_err());

    let mut nl_group = GroupItem::new(ItemId(4));
    nl_group.steps = Some(Arc::new(StepList::new(vec![
        StepEntry::Map { op: Arc::new(StepOp::Bend { style: 0, vertical: false, bend: 0., hd: 0., vd: 0., rect: [0., 0., 10., 10.] }), unknown: None },
        StepEntry::Contents { unknown: None },
    ])));
    let mut across_bend = VectorObject::from_records(vec![
        Record::Path(path),
        Record::Group(nl_group),
        Record::Text(Box::new(t1)),
        Record::End,
    ]).chunks().to_vec();
    super::text_frame::resolve_vector_texts(&mut across_bend, &slots).unwrap();
    assert!(across_bend[0].records()[2].text().unwrap().state.is_settled());
}

#[test]
fn step5_spec_section15_result_matches_exact_167_bytes() {
    use super::text_result::encode_result;
    let expected = unhex(
        "20 02 00 01 \
         40 05 01 00 00 00 00 \
         60 01 00 \
         80 01 01 00 \
         a0 01 01 00 \
         c0 01 1e 01 00 01 00 00 00 00 00 00 00 00 02 \
         00 00 00 80 3f 00 00 00 00 \
         00 00 00 00 00 00 00 80 3f \
         e0 01 34 01 00 00 00 \
         00 00 00 00 00 00 f0 3f 00 00 00 00 00 00 00 00 \
         00 00 00 00 00 00 00 00 00 00 00 00 00 00 f0 3f \
         00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
         80 02 25 01 00 22 01 00 00 1e 20 00 1b ec 01 18 40 00 15 a0 03 12 \
         00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 80 3f \
         a0 02 03 01 00 00 \
         c0 02 08 00 00 00 00 00 00 f0 3f",
    );
    assert_eq!(expected.len(), 167);
    let mut state = CheckState::default();
    let decoded = decode_result(&expected, &[], &[], None, None, &mut state).unwrap();
    assert_eq!(state.resolve(), CheckOutcome::Fine);
    let result = decoded.full.unwrap();
    assert_eq!(result.consumed, TextRange::new(0, 1));
    assert_eq!(result.mode(), ResultMode::SourceOutlines);
    assert_eq!(result.playback.outlines.len(), 1);
    assert_eq!(result.playback.instances.len(), 1);
    assert_eq!(result.playback.ink.len(), 1);
    assert_eq!(result.playback.silhouette.as_ref(), &[CoverageRef::Instance(0)]);
    assert_eq!(result.fit, 1.0);
    assert_eq!(encode_result(&result), expected);
}

#[test]
fn step5_review3_semantic_fault_plus_cut_byte_is_invalid() {
    use super::text_wire::{decode_gradient, decode_outline, decode_step_op, encode_gradient, encode_outline, encode_step_op};
    let bad_grad = Gradient {
        kind: GradientKind::Linear { start: [5., 5.], end: [5., 5.] },
        box_mode: GradientBox::Item,
        spread: GradientSpread::Pad,
        mix: GradientMix::Srgb,
        transform: Affine64::default(),
        stops: Box::from([(0., RgbColor::BLACK), (1., RgbColor::WHITE)]),
    };
    let grad_bytes = encode_gradient(&bad_grad);
    assert_eq!(decode_gradient(&grad_bytes, 0b11111, CheckOutcome::Picture).unwrap_err().outcome, CheckOutcome::Picture);
    assert_eq!(decode_gradient(&grad_bytes[..grad_bytes.len() - 1], 0b11111, CheckOutcome::Picture).unwrap_err().outcome, CheckOutcome::Picture);
    assert_eq!(decode_gradient(&grad_bytes[..10], 0b11111, CheckOutcome::Picture).unwrap_err().outcome, CheckOutcome::Invalid);

    let bad_persp = StepOp::Perspective { rect: [0., 0., -5., 10.], corners: [[0., 0.], [10., 0.], [10., 10.], [0., 10.]] };
    let mut persp_bytes = encode_step_op(&bad_persp);
    assert_eq!(decode_step_op(&persp_bytes).unwrap_err().outcome, CheckOutcome::Picture);
    persp_bytes.push(0x99);
    assert_eq!(decode_step_op(&persp_bytes).unwrap_err().outcome, CheckOutcome::Picture);
    assert_eq!(decode_step_op(&persp_bytes[..10]).unwrap_err().outcome, CheckOutcome::Invalid);

    let bad_bend = StepOp::Bend { style: 0, vertical: false, bend: 0.5, hd: 0., vd: 0., rect: [0., 0., 0., 10.] };
    let bend_bytes = encode_step_op(&bad_bend);
    assert_eq!(decode_step_op(&bend_bytes).unwrap_err().outcome, CheckOutcome::Picture);
    assert_eq!(decode_step_op(&bend_bytes[..bend_bytes.len() - 1]).unwrap_err().outcome, CheckOutcome::Invalid);

    let outline = TextOutline {
        rule: FillRule::NonZero,
        contours: std::sync::Arc::from([OutlineContour { start: [0., 0.], segments: Box::from([OutlineSegment::Line([1., 0.])]) }]),
    };
    let mut w = WireWriter::new();
    encode_outline(&mut w, &outline);
    let mut out_bytes = w.into_bytes();
    out_bytes[0] = 9;
    let (mut tc, mut ts) = (0, 0);
    assert_eq!(decode_outline(&mut WireReader::new(&out_bytes), &mut tc, &mut ts, CheckOutcome::Picture, 56).unwrap_err().outcome, CheckOutcome::Picture);
    let (mut tc, mut ts) = (0, 0);
    assert_eq!(decode_outline(&mut WireReader::new(&out_bytes[..out_bytes.len() - 1]), &mut tc, &mut ts, CheckOutcome::Picture, 56).unwrap_err().outcome, CheckOutcome::Picture);
}

#[test]
fn step5_result_all_fields_coverage_refs_hints_and_package_roundtrip() {
    use super::text_frame::encode_frame;
    use super::text_result::encode_result;
    use super::text_story::encode_story;
    use crate::authored::{
        Image, PortableId, Resource,
        vector::{Fill, ItemId, Paint, PaintEntry, Record, Slot, Style, VectorObject},
    };

    let digest = [0x42u8; 32];
    let mut d = FontDescriptor::new(vec!["TestSans".into()]);
    d.digest = Some(digest);
    let story = Story {
        text: "A".into(),
        fonts: Box::from([d.clone()]),
        chars: Box::from([CharStyle::new(0)]),
        paragraphs: Box::from([ParagraphStyle::default()]),
        runs: Box::from([(1, 0)]),
        para_rows: Box::from([(0, 0)]),
        spans: Box::default(),
        writing: None,
        next_mark: None,
    };
    let frame = Frame::box_frame(64., 32.);
    let outline = TextOutline {
        rule: FillRule::NonZero,
        contours: std::sync::Arc::from([OutlineContour {
            start: [0., 0.],
            segments: Box::from([OutlineSegment::Line([1., 0.]), OutlineSegment::Line([0., 1.])]),
        }]),
    };
    let black = Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })]));
    let result = TextResult {
        consumed: TextRange::new(0, 1),
        faces: Box::from([ActualFace { descriptor: d, axes: Box::from([(Tag4(*b"wght"), 400.)]), synthesis: 0, reason: MatchReason::Exact }]),
        fragments: Box::from([ResultFragment { source: ResultRef { base: TextRange::new(0, 1), aux: None }, origin: [0., 12.], tangent: [1., 0.], ascent: 10., descent: 2., row: 0, region: 0 }]),
        clusters: Box::from([ResultCluster {
            fragment: 0,
            source: ResultRef { base: TextRange::new(0, 1), aux: None },
            primary_face: Some(0),
            bidi_level: 0,
            origin: [0., 12.],
            advance: [8., 0.],
            stops: Box::from([
                CaretStop { offset: 0, caret: [0., 12.], affinity: CaretAffinity::Downstream },
                CaretStop { offset: 1, caret: [8., 12.], affinity: CaretAffinity::Upstream },
            ]),
        }]),
        playback: TextPlayback {
            stamp: ResultStamp { mode: ResultMode::Native, composer: "capy-1".into(), shaper: "hb-1".into(), unicode: "16.0".into(), data_hash: Some([0x11; 32]) },
            outlines: Box::from([outline]),
            instances: Box::from([ResultInstance { outline: 0, glyph: Some(GlyphProv { face: 0, gid: 65 }), cluster: Some(0), transform: Affine64::default() }]),
            ink: Box::from([
                ResultDraw::Shape { coverage: Box::from([CoverageRef::Instance(0), CoverageRef::Image(2)]), paints: black },
                ResultDraw::Group {
                    opacity: 0.75,
                    children: Box::from([ResultDraw::Image {
                        media_key: 0,
                        transform: Affine64::default(),
                        sampling: ImageSampling::Linear,
                        cluster: Some(0),
                        glyph: Some(GlyphProv { face: 0, gid: 1 }),
                    }]),
                },
            ]),
            silhouette: Box::from([CoverageRef::Instance(0), CoverageRef::Image(2)]),
        },
        fit: 1.0,
        hints: Box::from([FaceHint {
            digest,
            face: 0,
            axes: Box::from([(Tag4(*b"wght"), 400.)]),
            class: FamilyClass::Sans,
            x_height: Some(0.5),
            scripts: Box::from([Tag4(*b"Latn")]),
        }]),
        unknown_ignorable: Box::from([(31, Arc::from(&b"extra"[..]))]),
    };
    let img = Image::new(crate::color::source::rgba8_source([4, 4], |_, _| [255, 0, 0, 255]));
    let s_bytes = encode_story(&story);
    let r_bytes = encode_result(&result);
    let slots = vec![
        Slot::TextStory(Resource::from(s_bytes.clone())),
        Slot::TextResult(Resource::from(r_bytes.clone())),
        Slot::Image(img.clone()),
    ];
    let mut st = CheckState::default();
    let dec = decode_result(&r_bytes, &[2], &slots, Some(&story), Some(&frame), &mut st).unwrap();
    assert_eq!(st.resolve(), CheckOutcome::Ignore);
    let got = dec.full.unwrap();
    assert_eq!(*got, result);
    assert_eq!(encode_result(&got), r_bytes);

    let mut text_item = TextItem::new(ItemId(1), 0, 1, encode_frame(&frame).into());
    text_item.media = Box::from([2]);
    let vec_obj = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(text_item))]).chunks().to_vec(),
        Arc::from(slots),
    ).with_captured_fallback(img, Affine64::default()).unwrap();

    let mut doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let vh = doc.artwork.vectors.insert(PortableId::random(), vec_obj).unwrap();
    let occ = doc.artwork.occurrences.insert(PortableId::random(), crate::authored::Occurrence::new(crate::authored::OccurrenceContent::Vector(vh), "Text")).unwrap();
    let root_stack = doc.artwork.compositions.get(doc.artwork.root).unwrap().result;
    doc.artwork.stacks.get_mut(root_stack).unwrap().entries.insert(0, occ);
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let editor = crate::Editor::new(doc);
    let capture = editor.capture(1, Default::default()).unwrap();
    let mut zip_bytes = Vec::new();
    super::codec::PreparedPackage::prepare(&capture, None, &cancel).unwrap().write(&mut zip_bytes, &cancel).unwrap();
    let backing = super::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(zip_bytes))).unwrap();
    let super::codec::OpenOutcome::Candidate { artwork: loaded_art, .. } = super::codec::open(backing, Default::default(), &cancel).unwrap() else {
        panic!("expected editable artwork");
    };
    let loaded_vec = loaded_art.vectors.iter().next().unwrap().2;
    let loaded_text = loaded_vec.records().next().unwrap().1.text().unwrap();
    assert!(!loaded_text.state.is_settled());
    if let TextState::Editable { result: Some(loaded_r), .. } = &loaded_text.state {
        assert_eq!(loaded_r.as_ref(), &result);
    } else {
        panic!("expected editable text with decoded result");
    }
}
