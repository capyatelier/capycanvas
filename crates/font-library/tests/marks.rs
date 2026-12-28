use font_library::library;
use harfrust::{Buffer, Direction, Feature, Font, GlyphId, Script, ShapeOptions, ShaperFont, Tag, shape};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, pen::SvgPen};
use skrifa::{FontRef, MetadataProvider};

const FAMILIES: [&str; 9] = [
    "bakudai",
    "chillroundf",
    "fusion-pixel-12px-mono-sc",
    "lxgw-marker-gothic",
    "lxgw-wenkai-gb-lite",
    "mantou-sans",
    "noto-sans-cjk",
    "noto-serif-cjk",
    "wdxl-lubrifont-sc",
];
const STOPS: &str = "、。，．";
const MARKS: &str = "、。，．！？：；";
const CORNER: char = '\u{FE00}';
const CENTRE: char = '\u{FE01}';

fn file(family: &str) -> Vec<u8> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    match &library().font(family).unwrap().faces[0].packed {
        Some(packed) => library().unpack(&std::fs::read(format!("{root}/assets/fonts/library/{}", packed.file)).unwrap()).unwrap(),
        None => std::fs::read(format!("{root}/crates/layer-ui-kit/fonts/noto-sans-cjk/NotoSansCJK-VF-Subset.otf")).unwrap(),
    }
}

struct Ink {
    glyph: GlyphId,
    x: f32,
    y: f32,
    left: f32,
    lies_flat: bool,
}

fn advance(font: &ShaperFont, em: f32, text: &str, language: &str, direction: Direction, feature: &[u8; 4]) -> f32 {
    let mut buffer = Buffer::new();
    buffer.push_str(text);
    buffer.set_direction(direction);
    buffer.set_language(Some(language.parse().unwrap()));
    buffer.set_script(Some(Script::HAN));
    let features = [Feature::new(Tag::new(feature), 1, ..)];
    shape(font, &mut buffer, ShapeOptions::new().features(&features)).unwrap();
    let [place] = buffer.glyph_positions() else { panic!("{text:?} in {language} is {} glyphs", buffer.len()) };
    if direction == Direction::TopToBottom { -place.y_advance as f32 / em } else { place.x_advance as f32 / em }
}

fn ink(font: &ShaperFont, em: f32, text: &str, language: &str, direction: Direction) -> Ink {
    let mut buffer = Buffer::new();
    buffer.push_str(text);
    buffer.set_direction(direction);
    buffer.set_language(Some(language.parse().unwrap()));
    buffer.set_script(Some(Script::HAN));
    shape(font, &mut buffer, ShapeOptions::default()).unwrap();
    let [info] = buffer.glyph_infos() else { panic!("{text:?} in {language} is {} glyphs", buffer.len()) };
    let place = buffer.glyph_positions()[0];
    let glyph = GlyphId::new(info.glyph_id);
    let extents = font.glyph_extents(glyph).unwrap();
    let left = (place.x_offset + extents.x_bearing) as f32 / em;
    let middle = left + extents.width as f32 / em / 2.0;
    let cell = if direction == Direction::TopToBottom { 0.0 } else { place.x_advance as f32 / em / 2.0 };
    Ink {
        glyph,
        x: middle - cell,
        y: (place.y_offset + extents.y_bearing) as f32 / em + extents.height as f32 / em / 2.0,
        left,
        lies_flat: extents.width > extents.height.abs(),
    }
}

fn with_font(family: &str, check: impl FnOnce(&ShaperFont, f32, &FontRef)) {
    let data = file(family);
    let tables = FontRef::new(&data).unwrap();
    let em = f32::from(tables.metrics(Size::unscaled(), LocationRef::default()).units_per_em);
    check(&ShaperFont::new(&Font::new(data.clone(), 0).unwrap()), em, &tables);
}

#[test]
fn marks_sit_where_each_language_puts_them() {
    for family in FAMILIES {
        with_font(family, |font, em, _| {
            for (language, stops, others) in [
                ("ja", CORNER, CENTRE),
                ("zh-Hans", CORNER, CORNER),
                ("zh-Hant", CENTRE, CENTRE),
                ("zh-Hant-HK", CENTRE, CENTRE),
                ("zh-Hant-MO", CENTRE, CENTRE),
            ] {
                for mark in MARKS.chars() {
                    let is_stop = STOPS.contains(mark);
                    let usual = if is_stop { stops } else { others };
                    for (typed, place) in [(None, usual), (Some(CORNER), CORNER), (Some(CENTRE), CENTRE)] {
                        let text: String = [mark].into_iter().chain(typed).collect();
                        let across = ink(font, em, &text, language, Direction::LeftToRight);
                        let down = ink(font, em, &text, language, Direction::TopToBottom);
                        let at = format!("{family} {language} {mark} {typed:?}");
                        if place == CENTRE {
                            assert!(across.x.abs() < 0.07 && (0.15..0.5).contains(&across.y), "{at} across {}, {}", across.x, across.y);
                            assert!(down.x.abs() < 0.07 && (-0.64..-0.36).contains(&down.y), "{at} down {}, {}", down.x, down.y);
                        } else {
                            assert!(across.left < 0.34 && across.x <= 0.01, "{at} across {}", across.x);
                            assert!(!is_stop || across.y < 0.2, "{at} across {}", across.y);
                            assert!((0.14..0.46).contains(&down.x), "{at} down {}", down.x);
                            let heights = if is_stop { -0.34..-0.04 } else { -0.71..-0.29 };
                            assert!(heights.contains(&down.y), "{at} down {}", down.y);
                        }
                        if mark == '：' {
                            assert!(!across.lies_flat, "{at} across");
                            assert_eq!(down.lies_flat, language == "ja" && typed.is_none(), "{at} down");
                        }
                    }
                }
            }
        });
    }
}

#[test]
fn letters_brackets_and_stops_close_up_in_both_directions() {
    for (family, languages, narrow) in [
        ("noto-sans-cjk", &["ja", "ko", "zh-Hans", "zh-Hant"][..], "いうしっょトリ"),
        ("noto-serif-cjk", &["zh-Hans", "zh-Hant"], ""),
    ] {
        with_font(family, |font, em, _| {
            for language in languages {
                for (direction, close, half) in [(Direction::LeftToRight, b"palt", b"halt"), (Direction::TopToBottom, b"vpal", b"vhal")] {
                    for mark in STOPS.chars().chain("「」（）".chars()) {
                        for feature in [close, half] {
                            let wide = advance(font, em, &mark.to_string(), language, direction, feature);
                            assert!((wide - 0.5).abs() < 0.01, "{family} {language} {mark} {direction:?} {} {wide}", feature.escape_ascii());
                        }
                    }
                }
                for letter in narrow.chars() {
                    let across = advance(font, em, &letter.to_string(), language, Direction::LeftToRight, b"palt");
                    let down = advance(font, em, &letter.to_string(), language, Direction::TopToBottom, b"vpal");
                    assert!(across.min(down) < 0.96, "{family} {language} {letter} {across} {down}");
                }
            }
        });
    }
}

#[test]
fn different_characters_never_look_the_same() {
    let lubrifont = ["丟丢", "値值", "內内", "別别", "卽即", "吳吴", "塡填", "娛娱", "愼慎", "戶户", "漑溉", "眞真", "鎭鎮", "靑青", "鷆鷏"];
    for (family, languages, groups) in [
        ("wdxl-lubrifont-sc", &["zh-Hant", "zh-Hant-HK"][..], &lubrifont[..]),
        ("wdxl-lubrifont-sc", &["ja", "zh-Hans"], &["卽即", "靑青"]),
        ("noto-serif-cjk", &["zh-Hant", "zh-Hans", "ja"], &["户戶"]),
        ("noto-sans-cjk", &["zh-Hant", "zh-Hans", "ja", "ko"], &["戸户戶", "郎郞", "晚晩"]),
    ] {
        with_font(family, |font, em, tables| {
            let drawn = |letter: char, language: &str| {
                let glyph = ink(font, em, &letter.to_string(), language, Direction::LeftToRight).glyph;
                let mut pen = SvgPen::new();
                let outline = tables.outline_glyphs().get(glyph).unwrap();
                outline.draw(DrawSettings::unhinted(Size::unscaled(), LocationRef::default()), &mut pen).unwrap();
                pen.to_string()
            };
            for language in languages {
                for group in groups {
                    let mut shapes: Vec<_> = group.chars().map(|letter| drawn(letter, language)).collect();
                    shapes.sort();
                    shapes.dedup();
                    assert_eq!(shapes.len(), group.chars().count(), "{family} {language} {group}");
                }
            }
        });
    }
}

#[test]
fn quotes_and_long_marks_turn_down_the_page() {
    for family in ["mantou-sans", "noto-sans-cjk"] {
        with_font(family, |font, em, _| {
            let down = |mark: &str| ink(font, em, mark, "ja", Direction::TopToBottom);
            for (open, close) in [("「", "」"), ("『", "』")] {
                assert!(down(open).y < down(close).y - 0.3, "{family} {open}{close}");
            }
            assert!(!down("ー").lies_flat, "{family}");
        });
    }
}

#[test]
fn letters_left_out_are_not_in_the_list() {
    let has = |family: &str, letter: char| {
        let font = library().font(family).unwrap();
        library().letters(&font.faces[0]).contains(letter)
    };
    assert!(!has("bakudai", '撚') && !has("mantou-sans", '户') && !has("gungsuh", '漢'));
    assert!(!has("nanum-gothic", '`') && !has("gungsuh", '\u{115A}') && has("gungsuh", '\u{1160}'));
    for icons in ["symbols-nerd-font", "symbols-nerd-font-ofl", "symbols-nerd-font-cc-by", "symbols-nerd-font-apache"] {
        for logo in ['\u{E635}', '\u{E711}', '\u{F179}', '\u{F302}', '\u{F0035}'] {
            assert!(!has(icons, logo), "{icons} {logo:?}");
        }
    }
}
