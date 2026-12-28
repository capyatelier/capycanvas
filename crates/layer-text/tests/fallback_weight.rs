use layer_core::authored::text::{
    ActualFace, CharStyle, FontDescriptor, Frame, MatchReason, ParagraphStyle, Story, Tag4,
    TextOutline, TextRange, TextResult,
};
use layer_text::{
    ComposeInput, Composer, FontOrigin, MemoryFontSource, Outcome, PreviousComposition, Work,
};
use std::path::PathBuf;
use std::sync::Arc;

const WGHT: Tag4 = Tag4(*b"wght");
const CJK: &str = "noto-sans-cjk";
const ARABIC: &str = "noto-kufi-arabic";

fn library_file(name: &str) -> Arc<[u8]> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/library").join(name);
    font_library::library().unpack(&std::fs::read(path).unwrap()).unwrap().into()
}

fn fonts() -> MemoryFontSource {
    let cjk = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../layer-ui-kit/fonts/noto-sans-cjk/NotoSansCJK-VF-Subset.otf");
    let mut fonts = MemoryFontSource::new();
    for (id, bytes) in [
        ("comic-neue", library_file("comic-neue-regular.woff2")),
        ("comic-neue", library_file("comic-neue-bold.woff2")),
        ("fredoka", library_file("fredoka.woff2")),
        (ARABIC, library_file("noto-kufi-arabic.woff2")),
        (CJK, std::fs::read(cjk).unwrap().into()),
    ] {
        fonts.add_font_bytes(bytes, 0, Some(id), FontOrigin::Library, id == CJK).unwrap();
    }
    fonts
}

fn asked(fonts: &MemoryFontSource, id: &str, weight: f64) -> FontDescriptor {
    let of_font = |c: &&layer_text::Candidate| c.descriptor.catalog.as_deref() == Some(id);
    let distance = |c: &&layer_text::Candidate| (c.descriptor.weight.unwrap() - weight).abs() as u32;
    let nearest = fonts.candidates_slice().iter().filter(of_font).min_by_key(distance).unwrap();
    FontDescriptor { weight: Some(weight), ..nearest.descriptor.clone() }
}

fn story(text: &str, font: FontDescriptor, style: impl FnOnce(&mut CharStyle)) -> Story {
    let mut chars = CharStyle { size: Some(40.0), ..CharStyle::new(0) };
    style(&mut chars);
    Story {
        text: text.into(),
        fonts: [font].into(),
        chars: [chars].into(),
        paragraphs: [ParagraphStyle::default()].into(),
        runs: [(text.len() as u64, 0)].into(),
        para_rows: [(0, 0)].into(),
        spans: Box::default(),
        writing: None,
        next_mark: None,
    }
}

fn weighing(weight: f32) -> impl FnOnce(&mut CharStyle) {
    move |style| style.axes = Some([(WGHT, weight)].into())
}

fn bold(style: &mut CharStyle) {
    style.synthesis = Some(1);
}

fn compose(fonts: &MemoryFontSource, story: Story, kept: Option<&TextResult>) -> TextResult {
    let mut input = ComposeInput::new(Arc::new(story), Arc::new(Frame::point()));
    input.previous = kept.map(|result| {
        Arc::new(PreviousComposition::from_result(result, vec![result.consumed], Vec::new()))
    });
    let outcome = Composer::new().compose(&input, fonts, &mut Work::default());
    let Outcome::Ready(set) = outcome else { panic!("expected Ready") };
    set.result.clone()
}

type Letter = (TextRange, ActualFace, Vec<TextOutline>);

fn letters(result: &TextResult, font: &str) -> Vec<Letter> {
    let drawn_by = |face: u64| &result.faces[face as usize];
    let clusters = result.clusters.iter().enumerate().filter_map(|(index, cluster)| {
        let face = drawn_by(cluster.primary_face?);
        let outlines = result.playback.instances.iter().filter(|i| i.cluster == Some(index as u64));
        let outlines = outlines.map(|i| result.playback.outlines[i.outline as usize].clone()).collect();
        (face.descriptor.catalog.as_deref() == Some(font)).then(|| (cluster.source.base, face.clone(), outlines))
    });
    let mut letters: Vec<Letter> = clusters.collect();
    letters.sort_by_key(|(range, ..)| range.start);
    letters
}

fn weight_of(face: &ActualFace) -> Option<f32> {
    face.axes.iter().find(|(tag, _)| *tag == WGHT).map(|&(_, weight)| weight)
}

fn assert_drawn_at(fonts: &MemoryFontSource, story: Story, fallback: &str, words: &str, weight: f32) {
    let itself = self::story(words, asked(fonts, fallback, 400.0), weighing(weight));
    let expected = letters(&compose(fonts, itself, None), fallback);
    let drawn = letters(&compose(fonts, story, None), fallback);
    assert_eq!(drawn.len(), expected.len(), "every letter of {words} is drawn in {fallback}");
    for ((_, face, outlines), (_, _, same)) in drawn.iter().zip(&expected) {
        assert_eq!((weight_of(face), face.synthesis), (Some(weight), 0));
        assert_eq!(face.reason, MatchReason::ScriptFallback);
        assert!(!outlines.is_empty() && outlines == same, "{words} has the outlines of weight {weight}");
    }
}

#[test]
fn stand_in_letters_take_the_weight_of_the_font_asked_for() {
    let fonts = fonts();
    let regular = asked(&fonts, "comic-neue", 400.0);
    let heavy = asked(&fonts, "comic-neue", 700.0);
    let variable = asked(&fonts, "fredoka", 400.0);
    let unstated = FontDescriptor { weight: None, ..regular.clone() };
    for (fallback, words) in [(CJK, "漢字かな"), (ARABIC, "سلام")] {
        let text = format!("Hi {words}");
        let cases = [
            (story(&text, regular.clone(), |_| {}), 400.0),
            (story(&text, unstated.clone(), |_| {}), 400.0),
            (story(&text, heavy.clone(), |_| {}), 700.0),
            (story(&text, variable.clone(), weighing(650.0)), 650.0),
            (story(&text, variable.clone(), weighing(1000.0)), 900.0),
            (story(&text, regular.clone(), bold), 700.0),
            (story(&text, heavy.clone(), bold), 700.0),
            (story(&text, FontDescriptor { weight: Some(800.0), ..heavy.clone() }, bold), 800.0),
        ];
        for (story, weight) in cases {
            assert_drawn_at(&fonts, story, fallback, words, weight);
        }
    }
}

#[test]
fn a_stand_in_without_a_weight_axis_is_drawn_as_it_is() {
    let mut fonts = MemoryFontSource::new();
    let only = library_file("comic-neue-regular.woff2");
    fonts.add_font_bytes(only, 0, Some("comic-neue"), FontOrigin::Library, false).unwrap();
    let missing = FontDescriptor { weight: Some(700.0), ..FontDescriptor::new(vec!["Missing".into()]) };
    let itself = compose(&fonts, story("Hi", asked(&fonts, "comic-neue", 400.0), |_| {}), None);
    let drawn = compose(&fonts, story("Hi", missing, bold), None);
    let (drawn, itself) = (letters(&drawn, "comic-neue"), letters(&itself, "comic-neue"));
    assert_eq!((drawn.len(), itself.len()), (2, 2));
    for ((_, face, outlines), (_, _, same)) in drawn.iter().zip(&itself) {
        assert_eq!((face.axes.len(), face.synthesis, outlines), (0, 0, same));
    }
}

#[test]
fn typing_beside_stand_in_letters_keeps_their_weight() {
    let fonts = fonts();
    for (fallback, typed) in [(CJK, ["Hi漢字", "Hi漢字か", "Hi漢字かな"]), (ARABIC, ["Hi سلام", "Hi سلام س", "Hi سلام سل"])] {
        let write = |text: &str, kept: Option<&TextResult>| {
            compose(&fonts, story(text, asked(&fonts, "comic-neue", 700.0), |_| {}), kept)
        };
        let mut last = write(typed[0], None);
        let first = letters(&last, fallback);
        assert!(first.iter().all(|(_, face, _)| weight_of(face) == Some(700.0)));
        for text in &typed[1..] {
            last = write(text, Some(&last));
            let now = letters(&last, fallback);
            assert_eq!(now[..first.len()], first, "{text}");
            assert!(now.len() > first.len() && now.iter().all(|(_, face, _)| *face == first[0].1), "{text}");
        }
    }
}
