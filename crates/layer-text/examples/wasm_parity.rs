use layer_core::authored::{
    text::{
        CharStyle, Emphasis, EmphasisKind, EmphasisSide, FontDescriptor, Frame, HangingStops,
        Length, LineBreaks, ParagraphStyle, PunctuationWidth, ReadingLayout, ReadingOverhang,
        ReadingPair, ReadingSpan, Span, SpanBody, Story, Tag4, TextAlign, TextDirection,
        TextRange, TreatmentSpan, TreatmentTransform, UnderlineSide, UprightMode, UprightSpan,
        WritingMode,
    },
};
use layer_text::{
    ComposeInput, Composer, FontOrigin, MemoryFontSource, Outcome, Work, encode_text_result,
};
use std::sync::Arc;

static ADWAITA_BYTES: &[u8] =
    include_bytes!("../../layer-ui-kit/fonts/adwaita-sans/AdwaitaSans-Regular.ttf");
static THAI_VF_BYTES: &[u8] =
    include_bytes!("../../layer-ui-kit/fonts/noto-sans-thai/NotoSansThai-VF.ttf");
static CJK_VF_BYTES: &[u8] =
    include_bytes!("../../layer-ui-kit/fonts/noto-sans-cjk/NotoSansCJK-VF-Subset.otf");

pub fn build_parity_corpus() -> Vec<u8> {
    let mut fonts = MemoryFontSource::new();
    fonts.add_font_bytes(
        Arc::from(ADWAITA_BYTES),
        0,
        Some("adwaita-sans"),
        FontOrigin::Library,
        false,
    );
    fonts.add_font_bytes(
        Arc::from(THAI_VF_BYTES),
        0,
        Some("noto-sans-thai"),
        FontOrigin::Library,
        false,
    );
    fonts.add_font_bytes(
        Arc::from(CJK_VF_BYTES),
        0,
        Some("noto-sans-cjk"),
        FontOrigin::Library,
        true,
    );

    let mut composer = Composer::new();
    let mut all_bytes = Vec::new();

    let cases: Vec<(Story, Frame)> = vec![
        (
            Story {
                text: Arc::from("We took the blue train over the hill before dawn. "),
                fonts: vec![FontDescriptor::new(vec![Arc::from("Adwaita Sans")])].into(),
                chars: vec![CharStyle {
                    face: 0,
                    size: Some(20.0),
                    language: Some(Arc::from("en")),
                    decoration: Some(5),
                    ..CharStyle::default()
                }]
                .into(),
                paragraphs: vec![ParagraphStyle {
                    alignment: Some(TextAlign::Center),
                    breaks: Some(LineBreaks::Even),
                    ..ParagraphStyle::default()
                }]
                .into(),
                runs: vec![(50, 0)].into(),
                para_rows: vec![(0, 0)].into(),
                spans: vec![Span {
                    mark: 1,
                    range: TextRange::new(3, 4),
                    body: SpanBody::Treatment(Box::new(TreatmentSpan {
                        transform: Some(TreatmentTransform {
                            scale_inline: 1.15,
                            scale_descent: 1.15,
                            shear: 0.0,
                            turn: 0.15,
                        }),
                        offset: Some([Length::px(2.0), Length::px(-4.0)]),
                        ..TreatmentSpan::default()
                    })),
                }]
                .into(),
                writing: Some(WritingMode::HorizontalTb),
                next_mark: Some(2),
            },
            Frame::box_frame(220.0, 200.0),
        ),
        (
            Story {
                text: Arc::from("山川24!?ABC"),
                fonts: vec![FontDescriptor::new(vec![Arc::from("Adwaita Sans")])].into(),
                chars: vec![CharStyle {
                    face: 0,
                    size: Some(20.0),
                    leading: Some(Length::px(40.0)),
                    language: Some(Arc::from("ja")),
                    axes: Some(vec![(Tag4(*b"wght"), 613.75)].into()),
                    decoration: Some(1),
                    emphasis: Some(Emphasis {
                        kind: EmphasisKind::Dot,
                        side: EmphasisSide::Auto,
                    }),
                    underline_side: Some(UnderlineSide::Right),
                    ..CharStyle::default()
                }]
                .into(),
                paragraphs: vec![ParagraphStyle {
                    upright_numbers: Some((2, true)),
                    hanging_stops: Some(HangingStops::WhenNeeded),
                    punctuation_width: Some(PunctuationWidth::Half),
                    ..ParagraphStyle::default()
                }]
                .into(),
                runs: vec![("山川24!?ABC".len() as u64, 0)].into(),
                para_rows: vec![(0, 0)].into(),
                spans: vec![
                    Span {
                        mark: 1,
                        range: TextRange::new(0, 6),
                        body: SpanBody::Reading(ReadingSpan {
                            pairs: vec![
                                ReadingPair {
                                    base_len: 3,
                                    text: Arc::from("ab"),
                                },
                                ReadingPair {
                                    base_len: 3,
                                    text: Arc::from("cd"),
                                },
                            ]
                            .into(),
                            layout: Some(ReadingLayout::Apart),
                            style: None,
                            side: None,
                            overhang: Some(ReadingOverhang::None),
                        }),
                    },
                    Span {
                        mark: 2,
                        range: TextRange::new(6, 2),
                        body: SpanBody::Upright(UprightSpan {
                            mode: UprightMode::Combine,
                        }),
                    },
                ]
                .into(),
                writing: Some(WritingMode::VerticalRl),
                next_mark: Some(3),
            },
            Frame::box_frame(160.0, 120.0),
        ),
        (
            Story {
                text: Arc::from("สวัสดี 123 hello "),
                fonts: vec![FontDescriptor::new(vec![Arc::from("Adwaita Sans")])].into(),
                chars: vec![CharStyle {
                    face: 0,
                    size: Some(22.0),
                    language: Some(Arc::from("th")),
                    axes: Some(vec![(Tag4(*b"wght"), 613.75)].into()),
                    ..CharStyle::default()
                }]
                .into(),
                paragraphs: vec![ParagraphStyle {
                    alignment: Some(TextAlign::Justify),
                    last_line: Some(TextAlign::Justify),
                    direction: Some(TextDirection::Ltr),
                    ..ParagraphStyle::default()
                }]
                .into(),
                runs: vec![("สวัสดี 123 hello ".len() as u64, 0)].into(),
                para_rows: vec![(0, 0)].into(),
                spans: Vec::new().into(),
                writing: Some(WritingMode::HorizontalTb),
                next_mark: None,
            },
            Frame::box_frame(260.0, 100.0),
        ),
    ];

    for (story, frame) in cases {
        let input = ComposeInput::new(Arc::new(story), Arc::new(frame));
        let Outcome::Ready(first) = composer.compose(&input, &fonts, &mut Work::default()) else {
            panic!("parity case failed");
        };
        let Outcome::Ready(warm) = composer.compose(&input, &fonts, &mut Work::default()) else {
            panic!("warm parity case failed");
        };
        let Outcome::Ready(cold) = Composer::new().compose(&input, &fonts, &mut Work::default()) else {
            panic!("cold parity case failed");
        };
        let encoded = encode_text_result(&first.result);
        assert_eq!(encoded, encode_text_result(&warm.result));
        assert_eq!(encoded, encode_text_result(&cold.result));
        assert_eq!(first.edit_map, warm.edit_map);
        assert_eq!(first.edit_map, cold.edit_map);
        all_bytes.extend_from_slice(&(encoded.len() as u32).to_le_bytes());
        all_bytes.extend_from_slice(&encoded);
    }

    all_bytes
}

static LAST_BUF: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());

#[unsafe(no_mangle)]
pub extern "C" fn run_parity() -> u32 {
    let data = build_parity_corpus();
    let len = data.len() as u32;
    *LAST_BUF.lock().unwrap() = data;
    len
}

#[unsafe(no_mangle)]
pub extern "C" fn result_ptr() -> *const u8 {
    LAST_BUF.lock().unwrap().as_ptr()
}
