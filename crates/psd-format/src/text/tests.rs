use super::envelope::{TySh, parse_tysh, write_tysh};
use super::model::IDENTITY;
use super::*;
use crate::descriptor::{Descriptor, Id, UnicodeString, Value as D};
use crate::engine_data::{self, Value};

fn style(font: &str, size: f64) -> TypeStyle {
    TypeStyle { font: font.into(), size, ..TypeStyle::default() }
}

fn words(text: &str) -> TypeText {
    TypeText {
        text: text.into(),
        runs: vec![(text.len(), style("Lato-Regular", 40.0))],
        end_style: style("Lato-Regular", 40.0),
        paragraphs: vec![TypeParagraph::default(); text.matches('\n').count() + 1],
        transform: [1.0, 0.0, 0.0, 1.0, 30.0, 50.0],
        bounds: [0.0, -30.0, 200.0, 10.0],
        ..TypeText::default()
    }
}

fn reopened(text: &TypeText) -> TypeText {
    let texts = [words("first layer"), text.clone()];
    let global = write_global_text(&texts).map(|block| GlobalText::parse(&block).unwrap());
    read_type_layer(&write_type_layer(text, 1).unwrap(), global.as_ref()).unwrap()
}

#[test]
fn words_styles_paragraphs_and_placement_come_back() {
    let mut text = words("Big 日😀\nsmall\u{2028}end\n");
    let mut loud = TypeStyle {
        leading: Some(52.5),
        tracking: 25.0,
        baseline_shift: -3.5,
        scale: [1.25, 0.75],
        caps: TypeCaps::All,
        position: TypePosition::Superscript,
        faux_bold: true,
        faux_italic: true,
        underline: true,
        strikethrough: true,
        color: TypeColor::Cmyk([0.1, 0.2, 0.3, 0.4]),
        alpha: 0.5,
        ..style("NotoSansJP-Bold", 62.5)
    };
    for (tag, value) in [(*b"liga", 0), (*b"dlig", 1), (*b"onum", 1), (*b"frac", 1)] {
        loud.set_feature(tag, value);
    }
    let gray = TypeStyle { caps: TypeCaps::Small, color: TypeColor::Gray(0.25), ..style("Lato-Regular", 18.0) };
    let plain = TypeStyle { position: TypePosition::Subscript, color: TypeColor::Rgb([0.5, 0.25, 0.75]), ..style("Lato-Regular", 18.0) };
    text.runs = vec![(11, loud), (6, gray), (text.text.len() - 17, plain)];
    text.end_style = style("Lato-Black", 9.0);
    text.paragraphs = vec![
        TypeParagraph { align: TypeAlign::JustifyCenter, first_indent: 12.0, start_indent: 3.0, end_indent: 4.0, ..TypeParagraph::default() },
        TypeParagraph { align: TypeAlign::Right, space_before: 5.0, space_after: 6.0, auto_leading: 1.5, hyphenate: true, ..TypeParagraph::default() },
        TypeParagraph { align: TypeAlign::JustifyAll, ..TypeParagraph::default() },
    ];
    text.shape = TypeShape::Box([2.0, 3.0, 180.0, 90.0]);
    text.transform = [0.5, 0.25, -0.25, 0.5, 100.0, 200.0];
    assert_eq!(reopened(&text), text);
}

#[test]
fn kerning_set_by_hand_stays_between_the_same_letters() {
    let mut text = words("AVA To\nWe");
    text.kerns = vec![(1, -80), (2, 40), (5, -120), (8, 15)];
    assert_eq!(reopened(&text), text);
    text.runs[0].1.kerning = TypeKerning::Optical;
    text.end_style.kerning = TypeKerning::Optical;
    assert_eq!(reopened(&text), text);
    text.kerns.clear();
    text.runs[0].1.kerning = TypeKerning::Off;
    text.end_style.kerning = TypeKerning::Off;
    assert_eq!(reopened(&text), text);
}

#[test]
fn the_width_of_east_asian_letters_comes_back() {
    for (kerning, proportional) in [(TypeKerning::Metrics, true), (TypeKerning::LatinMetrics, false), (TypeKerning::Off, true)] {
        let mut text = words("カーテン");
        for style in [&mut text.runs[0].1, &mut text.end_style] {
            style.kerning = kerning;
            if proportional { style.set_feature(*b"palt", 1); }
        }
        assert_eq!(reopened(&text), text);
    }
    assert!(write_global_text(&[words("カーテン")]).is_none(), "the usual kerning needs no shared block");
}

#[test]
fn choices_only_the_shared_block_holds_come_back() {
    let mut text = words("Fancy 1st");
    for (tag, value) in [(*b"calt", 0), (*b"ordn", 1), (*b"salt", 3), (*b"ss02", 1), (*b"ss20", 1)] {
        text.runs[0].1.set_feature(tag, value);
        text.end_style.set_feature(tag, value);
    }
    assert_eq!(reopened(&text), text);
    assert!(write_global_text(&[words("Plain")]).is_none());
}

#[test]
fn a_font_version_belongs_to_the_font_of_its_run() {
    let mut text = words("Old and new");
    text.runs[0] = (4, TypeStyle { font_version: "Version 5.00x-4".into(), ..text.end_style.clone() });
    text.runs.push((7, TypeStyle { font_version: "20.0d1e1".into(), ..text.end_style.clone() }));
    text.end_style = text.runs[1].1.clone();
    assert_eq!(reopened(&text), text);
    let global = GlobalText::parse(&write_global_text(std::slice::from_ref(&text)).unwrap()).unwrap();
    text.runs[1].1.font = "Lato-Black".into();
    let read = read_type_layer(&write_type_layer(&text, 0).unwrap(), Some(&global)).unwrap();
    assert_eq!(read.runs.iter().map(|(_, style)| style.font_version.as_str()).collect::<Vec<_>>(), ["Version 5.00x-4", ""]);
}

#[test]
fn an_alternate_with_an_impossible_tag_is_left_out_and_named() {
    let mut text = words("Fancy");
    text.runs[0].1.set_feature(*b"salt", 3);
    let read = |tag: &str| {
        let written = [b"<<".as_slice(), &write_global_text(std::slice::from_ref(&text)).unwrap(), b">>"].concat();
        let mut global = engine_data::parse(&written).unwrap();
        let Value::Array(objects) = global.get_mut("1").unwrap().get_mut("1").unwrap() else { panic!("objects") };
        let Value::Array(runs) = objects[0].get_mut("0").unwrap().get_mut("9").unwrap().get_mut("0").unwrap() else { panic!("runs") };
        runs[0].get_mut("0").unwrap().get_mut("0").unwrap().set("1", Value::String(tag.into()));
        let Value::Dict(items) = global else { panic!("block") };
        let global = GlobalText::parse(&engine_data::write_bare(&items)).unwrap();
        let read = read_type_layer(&write_type_layer(&text, 0).unwrap(), Some(&global)).unwrap();
        (read.runs[0].1.features.iter().filter(|(_, value)| *value > 1).count(), read.not_kept)
    };
    assert_eq!(read("cv05"), (1, vec![]));
    assert_eq!(read("éé"), (0, vec![TypeSetting::Alternates]));
}

#[test]
fn a_shared_block_for_other_words_is_ignored() {
    let mut text = words("Before");
    text.runs[0].1.kerning = TypeKerning::Optical;
    let global = GlobalText::parse(&write_global_text(&[text.clone()]).unwrap()).unwrap();
    text.text = "Edited".into();
    let read = read_type_layer(&write_type_layer(&text, 0).unwrap(), Some(&global)).unwrap();
    assert_eq!(read.runs[0].1.kerning, TypeKerning::Metrics);
}

#[test]
fn vertical_words_keep_how_latin_letters_stand() {
    let mut text = words("第12話OK");
    text.vertical = true;
    let upright = TypeStyle { roman: RomanDirection::Upright, ..text.end_style.clone() };
    let combined = TypeStyle { roman: RomanDirection::Combined, ..text.end_style.clone() };
    text.runs = vec![(3, text.end_style.clone()), (2, combined), (3, text.end_style.clone()), (2, upright)];
    assert_eq!(reopened(&text), text);
}

#[test]
fn a_direction_and_a_language_count_only_where_the_file_chose_them() {
    let mut text = words("Vertical");
    text.vertical = true;
    assert_eq!(reopened(&text).runs[0].1.roman, RomanDirection::Mixed);
    text.runs[0].1.roman = RomanDirection::Sideways;
    text.runs[0].1.language = type_language("fr-BE");
    let read = reopened(&text);
    assert_eq!(read, text);
    assert_eq!(TYPE_LANGUAGES[read.runs[0].1.language.unwrap()], "fr");
    let usual = |written: &str| {
        let mut text = words(written);
        text.runs[0].1.language = Some(0);
        reopened(&text).runs[0].1.language
    };
    assert_eq!([usual("Café, 12"), usual("第12話")], [Some(0), None]);
    let mut mixed = words("Hello\n第12話");
    let english = TypeStyle { language: Some(0), ..mixed.end_style.clone() };
    mixed.runs = vec![(6, TypeStyle { size: 20.0, ..english.clone() }), (3, TypeStyle { size: 30.0, ..english.clone() }), (2, english.clone()), (3, english.clone())];
    mixed.end_style = TypeStyle { size: 50.0, ..english };
    let read = reopened(&mixed);
    assert_eq!(read.runs.iter().map(|(_, style)| style.language).collect::<Vec<_>>(), [Some(0), None, None]);
    assert_eq!(read.end_style.language, None, "what is typed next goes on in Japanese");
}

#[test]
fn fill_and_outline_of_the_letters_come_back_in_their_order() {
    let mut text = words("Ring");
    for (under_fill, width) in [(false, 2.0), (true, 2.0), (false, 0.0)] {
        for filled in [false, true] {
            let blue = TypeOutline { color: TypeColor::Rgb([0.0, 0.0, 1.0]), alpha: 0.5, width, under_fill };
            text.runs[0].1 = TypeStyle { filled, outline: Some(blue), ..text.end_style.clone() };
            assert_eq!(reopened(&text), text);
        }
    }
    text.runs[0].1 = TypeStyle { filled: false, ..text.end_style.clone() };
    assert_eq!(reopened(&text), text);
    let unmeasured = SHEETS.replace("/Tracking 50", "/StrokeFlag true");
    let read = read_type_layer(&layer(&unmeasured, IDENTITY, |d| d), None).unwrap();
    assert_eq!(read.runs[0].1.outline.unwrap().width, 1.0);
}

#[test]
fn a_letter_alone_keeps_its_kerning() {
    let mut text = words("Q");
    for kerning in [TypeKerning::Optical, TypeKerning::Off] {
        text.runs[0].1.kerning = kerning;
        text.end_style.kerning = kerning;
        assert_eq!(reopened(&text), text);
    }
}

#[test]
fn lines_inside_a_shape_keep_the_shape() {
    let mut text = words("The quick fox");
    let sides = line(&[[50.0, 0.0], [100.0, 40.0], [80.0, 90.0], [20.0, 90.0], [0.0, 40.0], [50.0, 0.0]]);
    text.shape = TypeShape::Area(sides);
    assert_eq!(reopened(&text), text);
}

#[test]
fn words_that_found_no_room_come_back_from_the_rest_of_the_file() {
    let mut text = words("Riding along\na wavy path");
    let marked = TypeStyle {
        baseline_shift: -2.0,
        caps: TypeCaps::Small,
        position: TypePosition::Subscript,
        underline: true,
        leading: Some(22.0),
        ..style("Lato-Black", 20.0)
    };
    text.runs = vec![(7, marked), (17, TypeStyle { color: TypeColor::Gray(0.5), ..style("Lato-Regular", 12.0) })];
    text.end_style = text.runs[1].1.clone();
    text.shape = TypeShape::Path(along(line(&[[0.0, 0.0], [10.0, 0.0]]), false, 0.0, None));
    let global = GlobalText::parse(&write_global_text(std::slice::from_ref(&text)).unwrap()).unwrap();
    let emptied = |shown: &str| {
        let mut envelope = parse_tysh(&write_type_layer(&words(""), 0).unwrap()).unwrap();
        envelope.text.items.retain(|(key, _)| !key.is("Txt "));
        envelope.text = envelope.text.with("Txt ", D::Text(UnicodeString::new_nul(shown)));
        write_tysh(&envelope).unwrap()
    };
    let read = read_type_layer(&emptied("Riding along\ra wavy path"), Some(&global)).unwrap();
    assert_eq!((&read.text, &read.runs, &read.shape, read.no_room), (&text.text, &text.runs, &text.shape, true));
    assert_eq!(reopened(&read), read);
    let other = read_type_layer(&emptied("Other words"), Some(&global)).unwrap();
    assert_eq!((other.text.as_str(), other.no_room), ("", false));
    text.text.push('\n');
    text.runs[1].0 += 1;
    text.paragraphs.push(text.paragraphs[1]);
    let global = GlobalText::parse(&write_global_text(std::slice::from_ref(&text)).unwrap()).unwrap();
    let read = read_type_layer(&emptied("Riding along\ra wavy path\r"), Some(&global)).unwrap();
    assert_eq!((&read.text, read.no_room), (&text.text, true), "a return at the end is part of the words");
}

#[test]
fn only_the_closing_mark_is_left_out() {
    let read = |words: &str| {
        let engine = SHEETS.replace("Hi you\r", words);
        read_type_layer(&layer(&engine, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], |d| d), None).unwrap()
    };
    for (written, text) in [("A\r", "A"), ("A\r\r", "A\n"), ("A\n", "A\n"), ("A", "A"), ("", ""), ("\r", "")] {
        let read = read(written);
        assert_eq!((read.text.as_str(), read.paragraphs.len()), (text, text.matches('\n').count() + 1), "{written:?}");
    }
    let shown = |shown: &str| {
        let engine = SHEETS.replace("Hi you\r", "A\r");
        read_type_layer(&layer(&engine, IDENTITY, |d| d.with("Txt ", D::Text(UnicodeString::new_nul(shown)))), None).unwrap().text
    };
    assert_eq!([shown("A"), shown("A\r")], ["A", "A\n"], "the layer's name for its words tells the mark from a return");
}

#[test]
fn a_font_the_file_does_not_name_stays_unnamed() {
    let read = |engine: &str| read_type_layer(&layer(engine, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], |d| d), None).unwrap();
    let lost = SHEETS.replace("/Font 1", "/Font 5");
    let unnamed = read(&lost);
    assert_eq!(unnamed.runs[0].1.font, "");
    assert!(unnamed.not_kept.contains(&TypeSetting::Font));
    let fonts = "/DocumentResources << /FontSet [ 0 0 0 0 0 << /Name (Lato-Thin) >> ] >> /ResourceDict";
    let named = read(&lost.replace("/ResourceDict", fonts));
    assert_eq!(named.runs[0].1.font, "Lato-Thin");
    assert!(!named.not_kept.contains(&TypeSetting::Font));
}

#[test]
fn a_leading_of_zero_stays_fixed() {
    let engine = SHEETS.replace("/Leading 14.5", "/Leading 0.0");
    let read = read_type_layer(&layer(&engine, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], |d| d), None).unwrap();
    assert_eq!(read.runs[0].1.leading, Some(0.01));
}

#[test]
fn a_damaged_layer_never_stops_the_file() {
    let empty = SHEETS.replace("/Tracking 50", "/FillColor << /Type 1 /Values [ ] >> /StrokeFlag true /StrokeColor << /Values [ ] >>");
    assert!(read_type_layer(&layer(&empty, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], |d| d), None).is_some());
    let mut text = words("Broken\nletters");
    text.runs[0].1.kerning = TypeKerning::Optical;
    text.kerns = vec![(2, 40)];
    text.shape = TypeShape::Path(along(line(&[[0.0, 0.0], [10.0, 0.0]]), false, 2.0, Some(8.0)));
    let (block, global) = (write_type_layer(&text, 0).unwrap(), write_global_text(std::slice::from_ref(&text)).unwrap());
    for at in (0..block.len().max(global.len())).step_by(5) {
        for byte in [b' ', b'9', b']', 0xff] {
            let damaged = |data: &[u8]| {
                let mut data = data.to_vec();
                if let Some(slot) = data.get_mut(at) {
                    *slot = byte;
                }
                data
            };
            let _ = read_type_layer(&damaged(&block), GlobalText::parse(&damaged(&global)).as_ref());
        }
        let _ = read_type_layer(&block[..at.min(block.len())], GlobalText::parse(&global[..at.min(global.len())]).as_ref());
    }
}

#[test]
fn every_preset_bend_comes_back() {
    for bend in 0..WARP_STYLES.len() {
        let mut text = words("Bent");
        text.warp = Some(TypeWarp { style: bend, vertical: bend % 2 == 1, bend: 0.5, horizontal: -0.25, perspective: 0.75 });
        assert_eq!(reopened(&text), text);
    }
}

fn line(points: &[[f64; 2]]) -> Vec<[[f64; 2]; 4]> {
    points.windows(2).map(|w| [w[0], w[0], w[1], w[1]]).collect()
}

fn along(segments: Vec<[[f64; 2]; 4]>, closed: bool, start: f64, end: Option<f64>) -> TypePath {
    TypePath { segments, closed, start, end, reversed: false }
}

fn reopened_path(path: &TypePath) -> TypePath {
    let mut text = words("Around");
    text.shape = TypeShape::Path(path.clone());
    let TypeShape::Path(read) = reopened(&text).shape else { panic!("the words left the curve") };
    read
}

#[test]
fn words_on_an_open_curve_keep_the_curve_and_the_stretch() {
    let curve = line(&[[0.0, 0.0], [100.0, 0.0], [100.0, 60.0]]);
    for (start, end) in [(0.0, None), (25.0, None), (25.0, Some(130.0)), (0.0, Some(160.0))] {
        let read = reopened_path(&along(curve.clone(), false, start, end));
        assert_eq!(read.segments, curve);
        assert!((read.start - start).abs() < 1e-3, "{read:?}");
        assert_eq!(read.end.is_some(), end.is_some());
        assert!((read.end.unwrap_or(0.0) - end.unwrap_or(0.0)).abs() < 1e-3, "{read:?}");
    }
}

#[test]
fn words_on_a_closed_curve_begin_at_the_same_point() {
    let square = line(&[[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0], [0.0, 0.0]]);
    let whole = reopened_path(&along(square.clone(), true, 0.0, None));
    assert_eq!(whole, along(square.clone(), true, 0.0, None));
    let moved = reopened_path(&along(square.clone(), true, 150.0, Some(250.0)));
    assert_eq!((moved.segments[0][0], moved.closed), ([100.0, 50.0], true));
    assert!(moved.start.abs() < 1e-3 && (moved.end.unwrap() - 100.0).abs() < 1e-3, "{moved:?}");
    let halfway = reopened_path(&along(line(&[[0.0, 0.0], [100.0, 0.0]]), false, 50.0, None));
    assert_eq!((halfway.start.round(), halfway.end), (50.0, None));
    let backwards = reopened_path(&TypePath { reversed: true, ..along(square, true, 0.0, None) });
    assert_eq!(backwards.segments[0], [[0.0, 0.0], [0.0, 0.0], [0.0, 100.0], [0.0, 100.0]]);
    assert!(!backwards.reversed);
}

fn number(value: f64) -> D {
    D::UnitFloat { unit: *b"#Pnt", value }
}

fn bounds(sides: [f64; 4]) -> D {
    let [l, t, r, b] = sides.map(number);
    D::Descriptor(Descriptor::new("bounds").with("Left", l).with("Top ", t).with("Rght", r).with("Btom", b))
}

fn layer(engine: &(impl AsRef<[u8]> + ?Sized), transform: [f64; 6], extra: impl Fn(Descriptor) -> Descriptor) -> Vec<u8> {
    let text = Descriptor::new("TxLr").with("EngineData", D::RawData(engine.as_ref().to_vec()));
    write_tysh(&TySh { transform, text: extra(text), warp: None, bounds: [0.0; 4] }).unwrap()
}

const SHEETS: &str = "<< /EngineDict << /Editor << /Text (Hi you\r) >>
    /ParagraphRun << /RunArray [ << /ParagraphSheet << /DefaultStyleSheet 1 /Properties << /StartIndent 7.0 >> >> >> ] /RunLengthArray [ 7 ] >>
    /StyleRun << /RunArray [ << /StyleSheet << /StyleSheetData << /FauxBold true >> >> >> << /StyleSheet << /StyleSheetData << /NoBreak true >> >> >> ]
        /RunLengthArray [ 3 4 ] >> >>
    /ResourceDict << /FontSet [ << /Name (Lato-Regular) >> << /Name (Lato-Black) >> ]
        /StyleSheetSet [ << /StyleSheetData << /Font 0 /FontSize 12.0 /Tracking 50 /AutoLeading false /Leading 14.5 >> >> << /StyleSheetData << /Font 1 >> >> ]
        /ParagraphSheetSet [ << /Properties << /Justification 1 >> >> ] /TheNormalStyleSheet 0 /TheNormalParagraphSheet 0 >> >>";

#[test]
fn settings_for_asian_text_come_back() {
    let paragraph = TypeParagraph::default();
    let mut text = words("1\n2\n3\n4\n5\n6");
    text.runs[0].1.hindi_digits = true;
    text.paragraphs = vec![
        TypeParagraph { line_rules: Some(TypeLineRules::Hard), punctuation: Some(TypePunctuation::Half), hanging_stops: true, ..paragraph },
        TypeParagraph { line_rules: Some(TypeLineRules::Soft), punctuation: Some(TypePunctuation::Full), ..paragraph },
        TypeParagraph { line_rules: Some(TypeLineRules::Off), punctuation: Some(TypePunctuation::Off), ..paragraph },
        TypeParagraph { right_to_left: Some(true), ..paragraph },
        TypeParagraph { right_to_left: Some(false), line_up: Some(TypeLineUp::Baseline), ..paragraph },
        paragraph,
    ];
    let back = reopened(&text);
    assert_eq!((back.paragraphs, back.not_kept), (text.paragraphs.clone(), vec![]));
    assert!(back.runs[0].1.hindi_digits);
    text.paragraphs.truncate(2);
    text.text = "1\n2".into();
    text.runs[0].0 = 3;
    assert_eq!(write_global_text(&[text]), None);
}

#[test]
fn asian_sets_someone_made_are_reported_and_photoshops_own_are_not() {
    let sheet = |paragraph: &str| {
        let sets = "/KinsokuSet [ << /Name (PhotoshopKinsokuHard) >> << /Name (Manga) >> ]
            /MojiKumiSet [ << /InternalName (Photoshop6MojiKumiSet1) >> << /InternalName (Photoshop6MojiKumiSet2) >> << /InternalName (Manga) >> ]";
        let engine = SHEETS.replace("/NoBreak true", "").replace("/StartIndent 7.0", paragraph).replace("/ResourceDict <<", &format!("/ResourceDict << {sets}"));
        let mut engine = engine_data::parse(engine.as_bytes()).unwrap();
        engine.get_mut("EngineDict").unwrap().get_mut("Editor").unwrap().set("Text", Value::String("日本\r".into()));
        let read = read_type_layer(&layer(&engine_data::write(&engine), IDENTITY, |d| d), None).unwrap();
        (read.paragraphs[0].line_rules, read.paragraphs[0].punctuation, read.not_kept)
    };
    assert_eq!(sheet("/Kinsoku 0 /MojiKumi 0"), (Some(TypeLineRules::Hard), Some(TypePunctuation::Half), vec![]));
    assert_eq!(sheet("/Kinsoku /nil /MojiKumi 1"), (Some(TypeLineRules::Off), Some(TypePunctuation::FullInside), vec![TypeSetting::Spacing, TypeSetting::LineBreaks]));
    assert_eq!(sheet("/Kinsoku 1 /MojiKumi 2"), (None, None, vec![TypeSetting::Spacing, TypeSetting::LineBreaks]));
    assert_eq!(sheet("/Kinsoku 9"), (None, None, vec![TypeSetting::LineBreaks]));
    assert_eq!(sheet(""), (None, None, vec![]));
}

#[test]
fn letters_of_different_sizes_meet_where_photoshops_pictures_show_them() {
    let read = |words: &str, vertical: bool, numbers: [&str; 2], sizes: [f64; 2]| {
        let [first, second] = [0, 1].map(|run| format!("/FontSize {:.1} {}", sizes[run], numbers[run]));
        let engine = SHEETS.replace("/FauxBold true", &first).replace("/NoBreak true", &second);
        let mut engine = engine_data::parse(engine.as_bytes()).unwrap();
        engine.get_mut("EngineDict").unwrap().get_mut("Editor").unwrap().set("Text", Value::String(format!("{words}\r")));
        let way = D::Enumerated { type_id: Id::new("Ornt"), value: Id::new(if vertical { "Vrtc" } else { "Hrzn" }) };
        let read = read_type_layer(&layer(&engine_data::write(&engine), IDENTITY, |d| d.with("Ornt", way.clone())), None).unwrap();
        assert!(read.not_kept.iter().all(|setting| *setting == TypeSetting::LineUp), "{:?}", read.not_kept);
        (read.paragraphs[0].line_up, !read.not_kept.is_empty())
    };
    let (kanji, mixed) = ("大文字小文字", [40.0, 20.0]);
    let every = |number: &'static str| [number; 2];
    let [bottom, icf_bottom, baseline, unproven, top] =
        ["/StyleRunAlignment 0", "/StyleRunAlignment 1", "/StyleRunAlignment 2", "/StyleRunAlignment 3", "/StyleRunAlignment 4"];
    assert_eq!(read(kanji, true, every(baseline), mixed), (Some(TypeLineUp::Baseline), false));
    assert_eq!(read("Letter", false, every(baseline), mixed), (Some(TypeLineUp::Baseline), false));
    assert_eq!(read(kanji, true, every(bottom), mixed), (Some(TypeLineUp::Bottom), false));
    assert_eq!(read(kanji, true, every(icf_bottom), mixed), (Some(TypeLineUp::Bottom), false));
    assert_eq!(read(kanji, true, every(top), mixed), (Some(TypeLineUp::Top), false));
    for (words, vertical, numbers) in
        [(kanji, true, every(unproven)), (kanji, true, [baseline, top]), (kanji, false, every(top)), ("Letter", true, every(bottom))]
    {
        assert_eq!(read(words, vertical, numbers, mixed), (None, true), "{words} {vertical} {numbers:?}");
        assert_eq!(read(words, vertical, numbers, [20.0; 2]), (None, false), "one size shows no difference");
    }
    assert_eq!(read(kanji, true, every(""), mixed), (None, false));
    assert_eq!(read("", true, every(baseline), mixed), (Some(TypeLineUp::Baseline), false));
    let template = |number: &str| {
        let engine = SHEETS.replace("/Tracking 50", number).replace("/FauxBold true", "/FontSize 40.0").replace("/NoBreak true", "");
        let read = read_type_layer(&layer(&engine, IDENTITY, |d| d), None).unwrap();
        (read.paragraphs[0].line_up, read.not_kept)
    };
    assert_eq!(template(baseline), (Some(TypeLineUp::Baseline), vec![]));
    assert_eq!(template(bottom), (None, vec![]), "Krita's template says it and nobody chose it");
}

#[test]
fn a_run_takes_what_it_leaves_out_from_its_sheets() {
    let read = read_type_layer(&layer(SHEETS, [1.0, 0.0, 0.0, 1.0, 5.0, 6.0], |d| d), None).unwrap();
    assert_eq!(read.text, "Hi you");
    let sheet = TypeStyle { tracking: 50.0, leading: Some(14.5), ..style("Lato-Black", 12.0) };
    assert_eq!(read.runs, [(3, TypeStyle { faux_bold: true, ..sheet.clone() }), (3, sheet)]);
    assert_eq!(read.paragraphs, [TypeParagraph { align: TypeAlign::Right, start_indent: 7.0, ..TypeParagraph::default() }]);
    assert_eq!(read.not_kept, [TypeSetting::LineBreaks]);
}

#[test]
fn words_far_from_their_origin_land_where_photoshop_draws_them() {
    let remote = |d: Descriptor| d.with("bounds", bounds([4990.0, 5990.0, 5200.0, 6100.0])).with("boundingBox", bounds([5000.0, 6000.0, 5190.0, 6050.0]));
    let point = "/EngineDict << /Rendered << /Shapes << /Children [ << /ShapeType 0 /Cookie << /Photoshop << /PointBase [ 0.0 0.0 ] >> >> >> ] >> >>";
    let engine = SHEETS.replace("/EngineDict <<", point);
    let read = read_type_layer(&layer(&engine, [1.0, 0.0, 0.0, 1.0, -4900.0, -5900.0], remote), None).unwrap();
    assert_eq!(read.transform, [1.0, 0.0, 0.0, 1.0, 100.0, 100.0]);
    let near = engine.replace("0.0 0.0 ] >> >> >>", "12.0 8.0 ] >> >> >>");
    let read = read_type_layer(&layer(&near, [2.0, 0.0, 0.0, 2.0, 100.0, 40.0], |d| d.with("bounds", bounds([12.0, -2.0, 52.0, 18.0]))), None).unwrap();
    assert_eq!((read.transform, read.bounds), ([2.0, 0.0, 0.0, 2.0, 124.0, 56.0], [0.0, -10.0, 40.0, 10.0]));
}

#[test]
fn a_moved_frame_moves_the_words() {
    let mut text = words("Moved");
    text.runs[0].1.kerning = TypeKerning::Optical;
    text.bounds = [90.0, 170.0, 300.0, 210.0];
    let mut global = engine_data::parse(&[b"<<".as_slice(), &write_global_text(&[text.clone()]).unwrap(), b">>"].concat()).unwrap();
    let frame = global.get_mut("0").unwrap().get_mut("8").unwrap().get_mut("0").unwrap();
    let Value::Array(frames) = frame else { panic!("frames") };
    let frame = frames[0].get_mut("0").unwrap();
    frame.set("0", Value::Array(vec![Value::Real(10.0), Value::Real(20.0)]));
    frame.get_mut("2").unwrap().set("2", Value::Array([1.0, 0.0, 0.0, 1.0, 90.0, 180.0].map(Value::Real).to_vec()));
    let Value::Dict(items) = global else { panic!("block") };
    let global = GlobalText::parse(&engine_data::write_bare(&items)).unwrap();
    let read = read_type_layer(&write_type_layer(&text, 0).unwrap(), Some(&global)).unwrap();
    assert_eq!(read.transform, [1.0, 0.0, 0.0, 1.0, 130.0, 250.0]);
    assert_eq!(read.bounds, [-10.0, -30.0, 200.0, 10.0]);
}

#[test]
fn the_point_stands_in_for_an_anchor_without_bounds() {
    let mut text = words("Moved");
    text.runs[0].1.kerning = TypeKerning::Optical;
    let mut global = engine_data::parse(&[b"<<".as_slice(), &write_global_text(&[text.clone()]).unwrap(), b">>"].concat()).unwrap();
    let Value::Array(frames) = global.get_mut("0").unwrap().get_mut("8").unwrap().get_mut("0").unwrap() else { panic!("frames") };
    frames[0].get_mut("0").unwrap().set("0", Value::Array(vec![Value::Real(10.0), Value::Real(20.0)]));
    let Value::Dict(items) = global else { panic!("block") };
    let global = GlobalText::parse(&engine_data::write_bare(&items)).unwrap();
    let mut envelope = parse_tysh(&write_type_layer(&text, 0).unwrap()).unwrap();
    let Some(D::RawData(engine)) = envelope.text.get("EngineData").cloned() else { panic!("words") };
    let moved = String::from_utf8_lossy(&engine).replacen("/PointBase [ 0.0 0.0 ]", "/PointBase [ 12.0 8.0 ]", 1);
    assert_ne!(moved.as_bytes(), engine);
    envelope.text.items.retain(|(key, _)| !["EngineData", "bounds", "boundingBox"].iter().any(|name| key.is(name)));
    envelope.text = envelope.text.with("EngineData", D::RawData(moved.into_bytes()));
    let read = read_type_layer(&write_tysh(&envelope).unwrap(), Some(&global)).unwrap();
    assert_eq!(read.transform, [1.0, 0.0, 0.0, 1.0, 42.0, 58.0]);
}

const OLDER_GLOBAL: &str = "/DocumentObjects << /TextObjects [ << /Model << /Text (Hi you\r) >> /View << /Frames [ << /Resource 1 >> ] >> >> ] >>
    /DocumentResources << /TextFrameSet << /Resources [ << /Resource << >> >> << /Resource << /Bezier << /Points [ POINTS ] >>
        /Data << /Type KIND /FrameMatrix [ 1.0 0.0 0.0 1.0 -40.0 -60.0 ] /TextOnPathTRange [ 0.5 2.0 ] >> >> >> ] >> >>";

fn older_file(kind: u8, points: &str) -> TypeText {
    let cookie = "/EngineDict << /Rendered << /Shapes << /Children [ << /ShapeType 1 /Cookie << /Photoshop << /BoxBounds [ 40.0 60.0 140.0 90.0 ] >> >> >> ] >> >>";
    let engine = SHEETS.replace("/EngineDict <<", cookie);
    let global = OLDER_GLOBAL.replace("POINTS", points).replace("KIND", &kind.to_string());
    let index = |d: Descriptor| d.with("TextIndex", D::Integer(0));
    read_type_layer(&layer(&engine, [2.0, 0.0, 0.0, 2.0, 40.0, 60.0], index), GlobalText::parse(global.as_bytes()).as_ref()).unwrap()
}

#[test]
fn older_files_keep_words_on_their_curve() {
    let read = older_file(2, "40.0 90.0 40.0 90.0 90.0 90.0 90.0 90.0 90.0 90.0 90.0 90.0 140.0 60.0 140.0 60.0");
    let TypeShape::Path(path) = read.shape else { panic!("the words left the curve") };
    assert_eq!((path.segments[0][0], path.segments[1][3]), ([0.0, 30.0], [100.0, 0.0]));
    assert!((path.start - 25.0).abs() < 1e-3 && (path.end.unwrap() - path.length()).abs() < 1e-3, "{path:?}");
}

#[test]
fn a_box_lands_where_its_frame_puts_it() {
    let read = older_file(1, "40.0 60.0 40.0 60.0 140.0 60.0 140.0 60.0 140.0 60.0 140.0 60.0 140.0 90.0 140.0 90.0");
    assert_eq!((read.shape, read.transform), (TypeShape::Box([40.0, 60.0, 140.0, 90.0]), [2.0, 0.0, 0.0, 2.0, -40.0, -60.0]));
    let triangle = "90.0 60.0 90.0 60.0 140.0 90.0 140.0 90.0 140.0 90.0 140.0 90.0 40.0 90.0 40.0 90.0 40.0 90.0 40.0 90.0 90.0 60.0 90.0 60.0";
    let read = older_file(1, triangle);
    assert_eq!(read.shape, TypeShape::Area(line(&[[50.0, 0.0], [100.0, 30.0], [0.0, 30.0], [50.0, 0.0]])));
    assert_eq!(read.transform, [2.0, 0.0, 0.0, 2.0, 40.0, 60.0]);
}

#[test]
fn damaged_numbers_after_the_words_do_not_cost_the_words() {
    let mut damaged = write_type_layer(&words("Still here"), 0).unwrap();
    let bounds = damaged.len() - 16;
    damaged[bounds..].fill(0xff);
    assert_eq!(read_type_layer(&damaged, None).unwrap().text, "Still here");
}

#[test]
fn a_layer_without_readable_words_or_bend_is_refused() {
    let mut bent = parse_tysh(&write_type_layer(&words("Bent"), 0).unwrap()).unwrap();
    bent.warp = Some(Descriptor::new("warp").with("warpStyle", D::Enumerated { type_id: Id::new("warpStyle"), value: Id::new("warpCustom") }));
    assert!(read_type_layer(&write_tysh(&bent).unwrap(), None).is_none());
    assert!(read_type_layer(&layer("<< /EngineDict", [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], |d| d), None).is_none());
    assert!(read_type_layer(&[], None).is_none());
}
