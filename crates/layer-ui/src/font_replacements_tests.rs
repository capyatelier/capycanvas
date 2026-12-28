use super::*;
use crate::{font_files::LibraryFonts, fonts::tests::MENU_FONT_FILE};
use layer_core::authored::text::{ParagraphStyle, WritingMode};
use layer_text::{Candidate, Candidates, FaceKey, Load, Query};

struct Installed(LibraryFonts, Vec<&'static str>);
impl FontSource for Installed {
    fn candidates(&self, query: &Query) -> Candidates {
        let mut known = self.0.candidates(query);
        let installed = self.1.iter().filter(|name| query.descriptor.families.iter().any(|family| **family == ***name));
        let like = self.0.candidates(&Query { descriptor: FontDescriptor::new(vec!["Carlito".into()]), ..query.clone() }).entries.swap_remove(0);
        known.entries.extend(installed.map(|name| Candidate { descriptor: FontDescriptor::new(vec![(*name).into()]), origin: FontOrigin::Device, ..like.clone() }));
        known
    }
    fn load(&self, key: FaceKey) -> Load { self.0.load(key) }
    fn covers(&self, key: FaceKey, sequence: &str) -> Option<bool> { self.0.covers(key, sequence) }
}
fn installed(names: &[&'static str]) -> Installed { Installed(LibraryFonts::new(MENU_FONT_FILE), names.to_vec()) }

fn asked(family: &str, subfamily: &str) -> FontDescriptor {
    FontDescriptor { subfamily: (!subfamily.is_empty()).then(|| subfamily.into()), ..FontDescriptor::new(vec![family.into()]) }
}
fn story(words: &str, font: FontDescriptor) -> Arc<Story> {
    let chars = CharStyle { size: Some(100.), ..CharStyle::new(0) };
    Arc::new(Story::plain(words, font, chars, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap())
}
fn replaced(words: &str, font: FontDescriptor) -> (Arc<Story>, StandIn) {
    let story = replaced_fonts(&story(words, font), &installed(&[])).unwrap();
    let stand_in = (**story.chars[0].stand_in.as_ref().expect("a font stands in")).clone();
    (story, stand_in)
}
fn drawn(words: &str, font: FontDescriptor) -> (String, StandIn) {
    let (story, stand_in) = replaced(words, font);
    (story.fonts[stand_in.face as usize].catalog.as_deref().unwrap().to_owned(), stand_in)
}
fn axis(stand_in: &StandIn, tag: &[u8; 4]) -> Option<f32> { stand_in.axes.iter().find(|(known, _)| known.0 == *tag).map(|(_, value)| *value) }

#[test]
fn a_known_name_brings_its_font_size_width_weight_and_region() {
    let (font, lato) = drawn("Dear Reader", asked("Lato", ""));
    assert_eq!((font.as_str(), lato.size_ratio, lato.width_ratio), ("carlito", f64::from(110f32) / 100., 1.));
    let (font, condensed) = drawn("NEWS", FontDescriptor { weight: Some(700.), width: Some(0.75), ..asked("Helvetica", "Bold Condensed") });
    assert_eq!((font.as_str(), axis(&condensed, b"wght"), axis(&condensed, b"wdth")), ("arimo", Some(700.), None));
    assert!((condensed.width_ratio - 0.75).abs() < 0.01, "{condensed:?}");
    let (font, cooper) = drawn("Boogie", asked("Cooper Black", ""));
    assert_eq!((font.as_str(), axis(&cooper, b"wght"), axis(&cooper, b"SOFT"), axis(&cooper, b"opsz")), ("fraunces", Some(900.), Some(100.), Some(9.)));
    let (font, consolas) = drawn("let a = b;", asked("Consolas", ""));
    assert_eq!((font.as_str(), &*consolas.features), ("jetbrains-mono", &[(Tag4(*b"calt"), 0)][..]));
    for (name, region) in [("メイリオ", "ja"), ("맑은 고딕", "ko")] {
        let (font, stand_in) = drawn("A", asked(name, ""));
        assert_eq!((font.as_str(), stand_in.language.as_deref()), ("noto-sans-cjk", Some(region)), "{name}");
    }
    assert_eq!(drawn("4", asked("Wingdings", "")).0, "noto-sans-symbols-2");
}

#[test]
fn comic_capitals_without_the_letters_of_the_text_are_drawn_in_shantell_sans() {
    assert_eq!(drawn("WHAT?!", asked("CC Wild Words", "")).0, "troubleside");
    let (font, vietnamese) = drawn("MẸ ƠI!", asked("CC Wild Words", ""));
    assert_eq!((font.as_str(), axis(&vietnamese, b"wght"), vietnamese.case), ("shantell-sans", Some(700.), Some(TextCase::Uppercase)));
}

#[test]
fn a_name_nobody_knows_gets_a_font_for_its_letters() {
    for (name, words, font) in [
        ("Font Nobody Has", "Hello", "arimo"), ("Font Nobody Has Serif", "Hello", "tinos"), ("Font Nobody Has Mono", "Hello", "jetbrains-mono"),
        ("Font Nobody Has", "こんにちは", "noto-sans-cjk"), ("誰も知らない明朝", "こんにちは", "zen-old-mincho"),
        ("Font Nobody Has", "안녕하세요", "noto-sans-cjk"), ("Font Nobody Has", "مرحبا", "noto-kufi-arabic"), ("Font Nobody Has", "สวัสดี", "sarabun"),
    ] {
        assert_eq!(drawn(words, asked(name, "")).0, font, "{name}: {words}");
    }
}

#[test]
fn a_photoshop_name_keeps_its_weight_in_the_font_that_stands_in() {
    let weight = |name: &str, family: &str, words: &str, weight: f64| {
        let (font, stand_in) = drawn(words, FontDescriptor { postscript: Some(name.into()), weight: Some(weight), ..asked(family, "") });
        (font, axis(&stand_in, b"wght"), stand_in.synthesis & 1)
    };
    assert_eq!(weight("HiraginoSans-W6", "Hiragino Sans", "太い", 600.), ("noto-sans-cjk".into(), Some(700.), 0));
    assert_eq!(weight("HiraginoSans-W3", "Hiragino Sans", "細い", 300.), ("noto-sans-cjk".into(), Some(400.), 0));
}

#[test]
fn an_oblique_name_leans_without_an_angle_and_a_version_turns_no_font_down() {
    for (name, family) in [("Helvetica-Oblique", "Helvetica"), ("GillSans-BoldOblique", "Gill Sans"), ("NobodysFont-Oblique", "Nobodys Font"), ("SnellRoundhand-Oblique", "Snell Roundhand")] {
        let request = FontDescriptor { postscript: Some(name.into()), version: Some("Version 0.1".into()), ..asked(family, "") };
        let (story, stand_in) = replaced("Lean", request);
        let drawn = &story.fonts[stand_in.face as usize];
        assert!(stand_in.synthesis & 2 != 0 || !matches!(drawn.slant, None | Some(FontSlant::Upright)), "{name} is drawn by {drawn:?} with {stand_in:?}");
    }
    let here = story("Dear Reader", FontDescriptor { version: Some("Version 0.1".into()), ..asked("Lato", "") });
    assert!(Arc::ptr_eq(&replaced_fonts(&here, &installed(&["Lato"])).unwrap(), &here));
}

#[test]
fn what_stands_in_is_never_looked_up_again() {
    let (saved, lato) = replaced("Dear Reader", asked("Lato", ""));
    assert_eq!(&*saved.fonts[saved.chars[0].face as usize].families[0], "Lato", "the story keeps the name it asked for");
    let missing = |fonts: &Installed| missing_font(&saved.chars[0], &saved.fonts, fonts);
    assert_eq!(missing(&installed(&[])), Some(MissingFont { name: "Lato".into(), drawn_as: "Carlito".into(), here: false }));
    let later = installed(&["Lato"]);
    assert!(Arc::ptr_eq(&replaced_fonts(&saved, &later).unwrap(), &saved));
    assert_eq!(missing(&later), Some(MissingFont { name: "Lato".into(), drawn_as: "Carlito".into(), here: true }));

    let other = StandIn { size_ratio: 1.25, ..lato };
    let older_table = Arc::new(saved.restyle_chars(0, saved.text.len(), |chars, _| chars.stand_in = Some(Box::new(other.clone()))).unwrap());
    assert!(Arc::ptr_eq(&replaced_fonts(&older_table, &installed(&[])).unwrap(), &older_table));

    let original = Arc::new(saved.restyle_chars(0, saved.text.len(), |chars, table| use_original_font(chars, table, &later)).unwrap());
    let original = replaced_fonts(&original, &later).unwrap();
    assert!(original.runs.iter().map(|&(_, style)| &original.chars[style as usize]).all(|chars| chars.stand_in.is_none() && chars.size == Some(100.)));
}

#[test]
fn only_the_letters_of_a_missing_font_change() {
    let ours = crate::fonts::described("bangers", "Bangers", &library().font("bangers").unwrap().faces[0]);
    let plain = story("Boom", ours);
    assert!(Arc::ptr_eq(&replaced_fonts(&plain, &installed(&[])).unwrap(), &plain));
    let mixed = Arc::new(plain.restyle_chars(0, 2, |chars, fonts| { fonts.push(asked("Lato", "")); chars.face = fonts.len() as u64 - 1; }).unwrap());
    let replaced = replaced_fonts(&mixed, &installed(&[])).unwrap();
    assert_eq!(replaced.runs.iter().map(|&(length, style)| (length, replaced.chars[style as usize].stand_in.is_some())).collect::<Vec<_>>(), [(2, true), (2, false)]);
    let here = story("Dear Reader", asked("Lato", ""));
    assert!(Arc::ptr_eq(&replaced_fonts(&here, &installed(&["Lato"])).unwrap(), &here), "a font of the device is used as it is");
}

#[test]
fn a_font_that_may_still_turn_up_is_waited_for() {
    let fonts = installed(&[]);
    fonts.0.expect_fonts();
    assert_eq!(replaced_fonts(&story("Dear Reader", asked("Lato", "")), &fonts), None);
    fonts.0.all_known();
    assert!(replaced_fonts(&story("Dear Reader", asked("Lato", "")), &fonts).unwrap().chars[0].stand_in.is_some());
}

#[test]
fn a_weight_of_our_own_font_is_drawn_from_its_file_name() {
    let (story, bold) = replaced("Bold", FontDescriptor { postscript: Some("Montserrat-Bold".into()), weight: Some(700.), ..asked("Montserrat", "Bold") });
    assert_eq!(axis(&bold, b"wght"), Some(700.));
    assert_eq!(missing_font(&story.chars[0], &story.fonts, &installed(&[])), None, "it is the font that was asked for");
}
