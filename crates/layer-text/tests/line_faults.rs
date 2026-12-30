use layer_core::authored::text::{
    CharStyle, FontDescriptor, Frame, ParagraphStyle, Story, TextAlign, TextDirection, TextResult,
    WritingMode,
};
use layer_text::{ComposeInput, Composer, FontOrigin, MemoryFontSource, Outcome, Work};
use std::path::PathBuf;
use std::sync::Arc;

fn library_file(name: &str) -> Arc<[u8]> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/fonts/library")
        .join(name);
    font_library::library()
        .unpack(&std::fs::read(path).unwrap())
        .unwrap()
        .into()
}

fn kit_file(rel: &str) -> Arc<[u8]> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../layer-ui-kit/fonts")
        .join(rel);
    std::fs::read(path).unwrap().into()
}

fn test_fonts() -> MemoryFontSource {
    let mut fonts = MemoryFontSource::new();
    fonts
        .add_font_bytes(library_file("amiri-regular.woff2"), 0, Some("amiri"), FontOrigin::Library, false)
        .unwrap();
    fonts
        .add_font_bytes(kit_file("adwaita-sans/AdwaitaSans-Regular.ttf"), 0, Some("adwaita-sans"), FontOrigin::Library, false)
        .unwrap();
    fonts
        .add_font_bytes(kit_file("noto-sans-cjk/NotoSansCJK-VF-Subset.otf"), 0, Some("noto-sans-cjk"), FontOrigin::Library, true)
        .unwrap();
    fonts
}

fn compose(story: &Story, frame: &Frame, fonts: &MemoryFontSource) -> TextResult {
    let mut composer = Composer::new();
    let mut work = Work::default();
    match composer.compose(&ComposeInput::new(Arc::new(story.clone()), Arc::new(frame.clone())), fonts, &mut work) {
        Outcome::Ready(prop) => prop.result,
        other => panic!("expected Ready, got {other:?}"),
    }
}

fn ar_story(text: &str, align: TextAlign, last_line: Option<TextAlign>, dir: TextDirection) -> Story {
    let mut s = Story::plain(
        text,
        FontDescriptor::new(vec![Arc::from("Amiri")]),
        CharStyle { size: Some(24.0), language: Some(Arc::from("ar")), ..CharStyle::new(0) },
        ParagraphStyle { alignment: Some(align), last_line, direction: Some(dir), ..ParagraphStyle::default() },
        WritingMode::HorizontalTb,
    )
    .unwrap();
    s.fonts = vec![
        FontDescriptor::new(vec![Arc::from("Amiri")]),
        FontDescriptor::new(vec![Arc::from("Adwaita Sans")]),
    ]
    .into();
    s
}

fn cluster_glyph_counts(res: &TextResult) -> Vec<usize> {
    let mut counts = vec![0usize; res.clusters.len()];
    for inst in &res.playback.instances {
        if let Some(ci) = inst.cluster {
            counts[ci as usize] += 1;
        }
    }
    counts
}

fn line_visible_width(story: &Story, res: &TextResult, frag_idx: u64) -> f64 {
    let mut cs: Vec<_> = res
        .clusters
        .iter()
        .filter(|c| c.fragment == frag_idx && c.source.aux.is_none())
        .collect();
    while cs.last().is_some_and(|c| {
        let s = c.source.base.start as usize;
        let e = c.source.base.end().unwrap_or(c.source.base.start) as usize;
        story.text[s..e].chars().all(char::is_whitespace)
    }) {
        cs.pop();
    }
    while cs.first().is_some_and(|c| {
        let s = c.source.base.start as usize;
        let e = c.source.base.end().unwrap_or(c.source.base.start) as usize;
        story.text[s..e].chars().all(char::is_whitespace)
    }) {
        cs.remove(0);
    }
    if cs.is_empty() {
        return 0.0;
    }
    let lo = cs.iter().map(|c| c.origin[0].min(c.origin[0] + c.advance[0])).fold(f64::INFINITY, f64::min);
    let hi = cs.iter().map(|c| c.origin[0].max(c.origin[0] + c.advance[0])).fold(f64::NEG_INFINITY, f64::max);
    hi - lo
}

fn is_dual_joining(ch: char) -> bool {
    matches!(ch, 'ب' | 'ت' | 'ث' | 'ج' | 'ح' | 'خ' | 'س' | 'ش' | 'ص' | 'ض' | 'ط' | 'ظ' | 'ع' | 'غ' | 'ف' | 'ق' | 'ك' | 'ل' | 'م' | 'ن' | 'ه' | 'ي' | 'ئ')
}

fn assert_no_gap_inside_join(story: &Story, plain: &TextResult, just: &TextResult, label: &str) {
    let plain_adv: std::collections::HashMap<u64, f64> = plain
        .clusters
        .iter()
        .filter(|c| c.source.aux.is_none())
        .map(|c| (c.source.base.start, c.advance[0].abs()))
        .collect();
    let plain_g = cluster_glyph_counts(plain);
    let just_g = cluster_glyph_counts(just);
    let plain_gc: std::collections::HashMap<u64, usize> = plain
        .clusters
        .iter()
        .enumerate()
        .filter(|(_, c)| c.source.aux.is_none())
        .map(|(i, c)| (c.source.base.start, plain_g[i]))
        .collect();

    for (frag_idx, _) in just.fragments.iter().enumerate() {
        let mut line_cs: Vec<(usize, &layer_core::authored::text::ResultCluster)> = just
            .clusters
            .iter()
            .enumerate()
            .filter(|(_, c)| c.fragment == frag_idx as u64 && c.source.aux.is_none())
            .collect();
        line_cs.sort_by(|a, b| a.1.origin[0].total_cmp(&b.1.origin[0]));
        for win in line_cs.windows(2) {
            let (li, lc) = win[0];
            let (_, rc) = win[1];
            let l_start = lc.source.base.start as usize;
            let r_start = rc.source.base.start as usize;
            let r_end = rc.source.base.end().unwrap_or(rc.source.base.start) as usize;
            if r_end == l_start {
                let r_ch = story.text[r_start..].chars().next().unwrap();
                let l_ch = story.text[l_start..].chars().next().unwrap();
                if is_dual_joining(r_ch) && !l_ch.is_whitespace() && l_ch.is_alphabetic() {
                    let grew = lc.advance[0].abs() - plain_adv[&lc.source.base.start];
                    assert!(
                        grew.abs() <= 1e-3 || just_g[li] > plain_gc[&lc.source.base.start],
                        "{label}: gap of {grew:.2} px opened inside join between {r_ch}@{r_start} and {l_ch}@{l_start}"
                    );
                }
            }
        }
    }
}

fn tatweel_grown_starts(story: &Story, plain: &TextResult, just: &TextResult) -> Vec<(usize, char)> {
    let plain_g = cluster_glyph_counts(plain);
    let just_g = cluster_glyph_counts(just);
    let plain_by_start: std::collections::HashMap<u64, (f64, usize)> = plain
        .clusters
        .iter()
        .enumerate()
        .filter(|(_, c)| c.source.aux.is_none())
        .map(|(i, c)| (c.source.base.start, (c.advance[0].abs(), plain_g[i])))
        .collect();
    let mut out = Vec::new();
    for (i, c) in just.clusters.iter().enumerate() {
        if c.source.aux.is_some() { continue; }
        let st = c.source.base.start as usize;
        let ch = story.text[st..].chars().next().unwrap();
        if ch.is_whitespace() { continue; }
        let (pa, pg) = plain_by_start[&c.source.base.start];
        if just_g[i] > pg && c.advance[0].abs() > pa + 0.01 {
            out.push((st, ch));
        }
    }
    out.sort_by_key(|&(st, _)| st);
    out
}

#[test]
fn justified_arabic_lengthens_preceding_joined_letters_and_keeps_joins_intact() {
    let fonts = test_fonts();

    let nun_text = "نون نون";
    let nun_plain = compose(&ar_story(nun_text, TextAlign::Start, None, TextDirection::Rtl), &Frame::box_frame(160.0, 200.0), &fonts);
    let nun_just = compose(&ar_story(nun_text, TextAlign::Justify, Some(TextAlign::Justify), TextDirection::Rtl), &Frame::box_frame(160.0, 200.0), &fonts);
    assert_eq!(tatweel_grown_starts(&ar_story(nun_text, TextAlign::Justify, Some(TextAlign::Justify), TextDirection::Rtl), &nun_plain, &nun_just), vec![(0, 'ن'), (7, 'ن')]);
    assert!((line_visible_width(&ar_story(nun_text, TextAlign::Justify, Some(TextAlign::Justify), TextDirection::Rtl), &nun_just, 0) - 160.0).abs() < 1e-4);
    assert_no_gap_inside_join(&ar_story(nun_text, TextAlign::Justify, Some(TextAlign::Justify), TextDirection::Rtl), &nun_plain, &nun_just, "نون نون");

    let madrasa = "مدرسة";
    let m_story = ar_story(madrasa, TextAlign::Justify, Some(TextAlign::Justify), TextDirection::Rtl);
    let m_plain = compose(&ar_story(madrasa, TextAlign::Start, None, TextDirection::Rtl), &Frame::box_frame(140.0, 200.0), &fonts);
    let m_just = compose(&m_story, &Frame::box_frame(140.0, 200.0), &fonts);
    assert_eq!(tatweel_grown_starts(&m_story, &m_plain, &m_just), vec![(0, 'م'), (6, 'س')]);
    assert!((line_visible_width(&m_story, &m_just, 0) - 140.0).abs() < 1e-4);
    assert_no_gap_inside_join(&m_story, &m_plain, &m_just, "مدرسة no-space");

    let arabiya = "العربية جميلة";
    let a_story = ar_story(arabiya, TextAlign::Justify, Some(TextAlign::Justify), TextDirection::Rtl);
    let a_plain = compose(&ar_story(arabiya, TextAlign::Start, None, TextDirection::Rtl), &Frame::box_frame(220.0, 200.0), &fonts);
    let a_just = compose(&a_story, &Frame::box_frame(220.0, 200.0), &fonts);
    let a_grown = tatweel_grown_starts(&a_story, &a_plain, &a_just);
    assert!(!a_grown.is_empty());
    assert!(a_grown.iter().all(|&(_, ch)| is_dual_joining(ch)), "non-joining letter grew in العربية جميلة: {a_grown:?}");
    assert!((line_visible_width(&a_story, &a_just, 0) - 220.0).abs() < 1e-4);
    assert_no_gap_inside_join(&a_story, &a_plain, &a_just, "العربية جميلة");

    for dir in [TextDirection::Rtl, TextDirection::Ltr] {
        let mixed = "مدرسة hello نون";
        let mix_story = ar_story(mixed, TextAlign::Justify, Some(TextAlign::Justify), dir);
        let mix_plain = compose(&ar_story(mixed, TextAlign::Start, None, dir), &Frame::box_frame(260.0, 200.0), &fonts);
        let mix_just = compose(&mix_story, &Frame::box_frame(260.0, 200.0), &fonts);
        let grown = tatweel_grown_starts(&mix_story, &mix_plain, &mix_just);
        assert_eq!(grown, vec![(0, 'م'), (6, 'س'), (17, 'ن')], "mixed {dir:?}");
        assert!((line_visible_width(&mix_story, &mix_just, 0) - 260.0).abs() < 1e-4);
        assert_no_gap_inside_join(&mix_story, &mix_plain, &mix_just, "mixed");
    }

    let bb = "بب";
    let bb_story = ar_story(bb, TextAlign::Justify, Some(TextAlign::Justify), TextDirection::Rtl);
    let bb_plain = compose(&ar_story(bb, TextAlign::Start, None, TextDirection::Rtl), &Frame::box_frame(140.0, 200.0), &fonts);
    let bb_just = compose(&bb_story, &Frame::box_frame(140.0, 200.0), &fonts);
    assert_no_gap_inside_join(&bb_story, &bb_plain, &bb_just, "بب");
    let bb_w = line_visible_width(&bb_story, &bb_just, 0);
    assert!(bb_w < 60.0, "connected بب must not stretch across 140 px with a gap, got {bb_w:.2}");
    let bb_grown = tatweel_grown_starts(&bb_story, &bb_plain, &bb_just);
    assert!(bb_grown.is_empty() || bb_grown == vec![(0, 'ب')], "unexpected bb growth: {bb_grown:?}");

    let broken = "مدرسة كبيرة في المدينة";
    let br_story = ar_story(broken, TextAlign::Justify, Some(TextAlign::Justify), TextDirection::Rtl);
    let br_plain = compose(&ar_story(broken, TextAlign::Start, None, TextDirection::Rtl), &Frame::box_frame(44.0, 400.0), &fonts);
    let br_just = compose(&br_story, &Frame::box_frame(44.0, 400.0), &fonts);
    assert!(br_just.fragments.len() >= 4, "expected word broken across lines, got {} frags", br_just.fragments.len());
    let br_grown = tatweel_grown_starts(&br_story, &br_plain, &br_just);
    assert!(br_grown.iter().all(|&(_, ch)| is_dual_joining(ch)), "non-joining grew in broken lines: {br_grown:?}");
    assert_no_gap_inside_join(&br_story, &br_plain, &br_just, "broken word");

    let latin_story = Story::plain(
        "Hello",
        FontDescriptor::new(vec![Arc::from("Adwaita Sans")]),
        CharStyle { size: Some(20.0), language: Some(Arc::from("en")), ..CharStyle::new(0) },
        ParagraphStyle { alignment: Some(TextAlign::Justify), last_line: Some(TextAlign::Justify), ..ParagraphStyle::default() },
        WritingMode::HorizontalTb,
    ).unwrap();
    let lat_res = compose(&latin_story, &Frame::box_frame(140.0, 100.0), &fonts);
    assert!((line_visible_width(&latin_story, &lat_res, 0) - 140.0).abs() < 1e-4);

    let ja_story = Story::plain(
        "日本語文章",
        FontDescriptor::new(vec![Arc::from("Noto Sans CJK")]),
        CharStyle { size: Some(20.0), language: Some(Arc::from("ja")), ..CharStyle::new(0) },
        ParagraphStyle { alignment: Some(TextAlign::Justify), last_line: Some(TextAlign::Justify), ..ParagraphStyle::default() },
        WritingMode::HorizontalTb,
    ).unwrap();
    let ja_res = compose(&ja_story, &Frame::box_frame(180.0, 100.0), &fonts);
    assert!((line_visible_width(&ja_story, &ja_res, 0) - 180.0).abs() < 1e-4);
}
