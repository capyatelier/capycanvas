//! Writes a type layer as its `TySh` block and all of a document's type layers as its `Txt2` block.
//!
//! Field meanings and the smallest `Txt2` other programs open follow PhotoCraft's writer (MIT or
//! Apache-2.0, see THIRD_PARTY_NOTICES.md).

use super::envelope::{TySh, write_tysh};
use super::model::{
    IDENTITY, LINE_BREAK, RomanDirection, TypeAlign, TypeCaps, TypeColor, TypeKerning, TypeLineRules, TypeLineUp, TypeOutline, TypeParagraph,
    TypePosition, TypePunctuation, TypeShape, TypeStyle, TypeText, WARP_STYLES, extent,
};
use super::path::write_path;
use super::read::{ENGINE_FEATURES, GLOBAL_COLORS, GLOBAL_FEATURES, GLOBAL_LINES, GLOBAL_SETTINGS, PUNCTUATION_SET, STYLISTIC_SETS, stylistic_set};
use crate::descriptor::{Descriptor, Id, UnicodeString, Value as D};
use crate::engine_data::{self, Value};
use crate::error::Result;

const LINE_RULES: [(TypeLineRules, [&str; 5]); 2] = [
    (TypeLineRules::Hard, [
        "PhotoshopKinsokuHard",
        "!),.:;?]}¢—’”‰℃℉、。々〉》」』】〕ぁぃぅぇぉっゃゅょゎ゛゜ゝゞァィゥェォッャュョヮヵヶ・ーヽヾ！％），．：；？］｝",
        "([{£§‘“〈《「『【〒〔＃＄（＠［｛￥",
        "—‥…",
        "、。，．",
    ]),
    (TypeLineRules::Soft, ["PhotoshopKinsokuSoft", "’”、。々〉》」』】〕ゝゞ・ヽヾ！），．：；？］｝", "‘“〈《「『【〔（［｛", "—‥…", "、。，．"]),
];

/// The most type layers one document can number.
pub const MAX_TYPE_LAYERS: usize = 0x1_0000;

fn dict<const N: usize>(items: [(&str, Value); N]) -> Value {
    Value::Dict(items.into_iter().map(|(key, value)| (key.to_string(), value)).collect())
}

fn reals(values: &[f64]) -> Value {
    Value::Array(values.iter().copied().map(Value::Real).collect())
}

fn units(c: char) -> i64 {
    c.len_utf16() as i64
}

fn engine_words(text: &str) -> String {
    let mut words: String = text
        .chars()
        .map(|c| match c {
            '\n' => '\r',
            '\u{2028}' => LINE_BREAK,
            c => c,
        })
        .collect();
    words.push('\r');
    words
}

fn color(color: &TypeColor, alpha: f64) -> (Value, Value) {
    let (kind, values): (i64, &[f64]) = match color {
        TypeColor::Gray(gray) => (0, std::slice::from_ref(gray)),
        TypeColor::Rgb(rgb) => (1, rgb),
        TypeColor::Cmyk(cmyk) => (2, cmyk),
        TypeColor::Lab(lab) => (3, lab),
    };
    (Value::Int(kind), reals(&[&[alpha], values].concat()))
}

fn kerning_mode(kerning: TypeKerning) -> i64 {
    match kerning {
        TypeKerning::Off => 0,
        TypeKerning::Metrics => 1,
        TypeKerning::Optical => 2,
        TypeKerning::LatinMetrics => 3,
    }
}

fn roman_number(roman: RomanDirection) -> Option<i64> {
    match roman {
        RomanDirection::Mixed => None,
        RomanDirection::Upright => Some(1),
        RomanDirection::Sideways => Some(2),
        RomanDirection::Combined => Some(3),
    }
}

struct Letter<'a> {
    units: i64,
    style: &'a TypeStyle,
    kern_before: i64,
    manual: bool,
    kern_after: i64,
    line_up: Option<TypeLineUp>,
}

fn letters(text: &TypeText) -> Vec<Letter<'_>> {
    let mut runs = text.runs.iter();
    let mut run = runs.next();
    let mut run_end = run.map_or(0, |(length, _)| *length);
    let mut paragraphs = text.paragraphs.iter().map(|paragraph| paragraph.line_up);
    let mut line_up = paragraphs.next().flatten();
    let kern_at = |at: usize| text.kerns.binary_search_by_key(&at, |(at, _)| *at).map_or(0, |i| text.kerns[i].1);
    let mut out: Vec<Letter> = text
        .text
        .char_indices()
        .map(|(at, c)| {
            while at >= run_end
                && let Some(next) = runs.next()
            {
                run_end += next.0;
                run = Some(next);
            }
            let style = run.map_or(&text.end_style, |(_, style)| style);
            let kern_after = kern_at(at + c.len_utf8());
            let own = line_up;
            if c == '\n' {
                line_up = paragraphs.next().flatten();
            }
            Letter { units: units(c), style, kern_before: kern_at(at), manual: kern_after != 0 || style.kerning == TypeKerning::Off, kern_after, line_up: own }
        })
        .collect();
    out.push(Letter { units: 1, style: &text.end_style, kern_before: 0, manual: false, kern_after: 0, line_up });
    out
}

fn style_sheet(style: &TypeStyle, font: usize, line_up: Option<TypeLineUp>, automatic_kerning: bool, kern: i64) -> Value {
    let on = |tag: &[u8; 4]| style.feature(tag).is_some_and(|value| value > 0);
    let engine_color = |of: &TypeColor, alpha: f64| {
        let (kind, values) = color(of, alpha);
        dict([("Type", kind), ("Values", values)])
    };
    let mut sheet = dict([
        ("Font", Value::Int(font as i64)),
        ("FontSize", Value::Real(style.size)),
        ("FauxBold", Value::Bool(style.faux_bold)),
        ("FauxItalic", Value::Bool(style.faux_italic)),
        ("AutoLeading", Value::Bool(style.leading.is_none())),
        ("Leading", Value::Real(style.leading.unwrap_or(0.0))),
        ("HorizontalScale", Value::Real(style.scale[0])),
        ("VerticalScale", Value::Real(style.scale[1])),
        ("Tracking", Value::Int(style.tracking.round() as i64)),
        ("AutoKerning", Value::Bool(automatic_kerning)),
        ("Kerning", Value::Int(kern)),
        ("BaselineShift", Value::Real(style.baseline_shift)),
        ("FontCaps", Value::Int(match style.caps {
            TypeCaps::Normal => 0,
            TypeCaps::Small => 1,
            TypeCaps::All => 2,
        })),
        ("FontBaseline", Value::Int(match style.position {
            TypePosition::Normal => 0,
            TypePosition::Superscript => 1,
            TypePosition::Subscript => 2,
        })),
        ("Underline", Value::Bool(style.underline)),
        ("Strikethrough", Value::Bool(style.strikethrough)),
        ("Ligatures", Value::Bool(style.feature(b"liga") != Some(0))),
        ("DLigatures", Value::Bool(on(b"dlig"))),
        ("FillFlag", Value::Bool(style.filled)),
        ("FillColor", engine_color(&style.color, style.alpha)),
        ("StrokeFlag", Value::Bool(style.outline.is_some())),
    ]);
    if let Some(direction) = roman_number(style.roman) {
        sheet.set("BaselineDirection", Value::Int(direction));
    }
    if let Some(line_up) = line_up {
        let number = match line_up {
            TypeLineUp::Bottom => 0,
            TypeLineUp::Baseline => 2,
            TypeLineUp::Top => 4,
        };
        sheet.set("StyleRunAlignment", Value::Int(number));
    }
    if style.hindi_digits {
        sheet.set("HindiNumbers", Value::Bool(true));
    }
    if let Some(language) = style.language {
        sheet.set("Language", Value::Int(language as i64));
    }
    if let Some(TypeOutline { color, alpha, width, under_fill }) = &style.outline {
        sheet.set("StrokeColor", engine_color(color, *alpha));
        sheet.set("OutlineWidth", Value::Real(*width));
        sheet.set("FillFirst", Value::Bool(!under_fill));
    }
    for (key, tag) in ENGINE_FEATURES {
        if on(&tag) {
            sheet.set(key, Value::Bool(true));
        }
    }
    sheet
}

fn paragraph_sheet(paragraph: &TypeParagraph) -> Value {
    let align = TypeAlign::ALL.iter().position(|align| *align == paragraph.align).unwrap_or(0);
    let mut sheet = dict([
        ("Justification", Value::Int(align as i64)),
        ("FirstLineIndent", Value::Real(paragraph.first_indent)),
        ("StartIndent", Value::Real(paragraph.start_indent)),
        ("EndIndent", Value::Real(paragraph.end_indent)),
        ("SpaceBefore", Value::Real(paragraph.space_before)),
        ("SpaceAfter", Value::Real(paragraph.space_after)),
        ("AutoHyphenate", Value::Bool(paragraph.hyphenate)),
        ("AutoLeading", Value::Real(paragraph.auto_leading)),
        ("LeadingType", Value::Int(0)),
    ]);
    if paragraph.hanging_stops {
        sheet.set("Burasagari", Value::Bool(true));
    }
    let picked = |index: Option<usize>| index.map(|index| Value::Int(index as i64));
    if let Some(rules) = picked(LINE_RULES.iter().position(|(rules, _)| Some(*rules) == paragraph.line_rules)) {
        sheet.set("Kinsoku", rules);
    }
    if let Some(set) = picked(TypePunctuation::SETS.iter().position(|set| Some(*set) == paragraph.punctuation)) {
        sheet.set("MojiKumi", set);
    }
    sheet
}

fn global_paragraph(paragraph: &TypeParagraph) -> Value {
    let mut sheet = Value::dict();
    let nil = || Value::Name("nil".into());
    if paragraph.line_rules == Some(TypeLineRules::Off) {
        sheet.set("27", nil());
    }
    if paragraph.punctuation == Some(TypePunctuation::Off) {
        sheet.set("28", nil());
    }
    if let Some(right_to_left) = paragraph.right_to_left {
        sheet.set("33", Value::Int(i64::from(right_to_left)));
        if right_to_left {
            sheet.set("35", Value::Int(1));
        }
    }
    sheet
}

fn run_dict(runs: Vec<(i64, Value)>, joinable: i64) -> Value {
    let (lengths, runs): (Vec<_>, Vec<_>) = runs.into_iter().map(|(length, run)| (Value::Int(length), run)).unzip();
    dict([("RunArray", Value::Array(runs)), ("RunLengthArray", Value::Array(lengths)), ("IsJoinable", Value::Int(joinable))])
}

fn push_run(runs: &mut Vec<(i64, Value)>, length: i64, run: Value) {
    match runs.last_mut() {
        Some(last) if last.1 == run => last.0 += length,
        _ => runs.push((length, run)),
    }
}

fn paragraph_lengths(words: &str) -> impl Iterator<Item = i64> {
    words.split_inclusive('\r').map(|paragraph| paragraph.chars().map(units).sum())
}

fn font_index<T: Copy + PartialEq>(fonts: &mut Vec<T>, name: T) -> usize {
    fonts.iter().position(|font| *font == name).unwrap_or_else(|| {
        fonts.push(name);
        fonts.len() - 1
    })
}

fn engine_document(text: &TypeText, words: &str) -> Value {
    let letters = letters(text);
    let mut fonts = Vec::new();
    let mut styles = Vec::new();
    let mut last = None;
    for (at, letter) in letters.iter().enumerate() {
        let manual = match at.checked_sub(2) {
            Some(before) => letters[before].manual && (letters[before].kern_after == 0 || letter.kern_before != 0),
            None => letter.kern_before != 0,
        };
        let key = (std::ptr::from_ref(letter.style), letter.line_up, manual, letter.kern_before);
        if last == Some(key)
            && let Some((length, _)) = styles.last_mut()
        {
            *length += letter.units;
            continue;
        }
        last = Some(key);
        let font = font_index(&mut fonts, letter.style.font.as_str());
        let sheet = style_sheet(letter.style, font, letter.line_up, !manual, letter.kern_before);
        push_run(&mut styles, letter.units, dict([("StyleSheet", dict([("StyleSheetData", sheet)]))]));
    }
    let paragraphs = text.paragraphs.iter().zip(paragraph_lengths(words)).map(|(paragraph, length)| {
        let sheet = dict([("DefaultStyleSheet", Value::Int(0)), ("Properties", paragraph_sheet(paragraph))]);
        (length, dict([("ParagraphSheet", sheet)]))
    });

    let (kind, place) = match &text.shape {
        TypeShape::Point => (0, ("PointBase", reals(&[0.0; 2]))),
        TypeShape::Box(area) => (1, ("BoxBounds", reals(area))),
        TypeShape::Area(sides) => (1, ("BoxBounds", reals(&extent(sides.iter().flatten().copied())))),
        TypeShape::Path(_) => (1, ("BoxBounds", reals(&text.bounds))),
    };
    let writing = |vertical: i64| Value::Int(if text.vertical { vertical } else { 0 });
    let photoshop = dict([
        ("ShapeType", Value::Int(kind)),
        place,
        (
            "Base",
            dict([
                ("ShapeType", Value::Int(kind)),
                ("TransformPoint0", reals(&IDENTITY[..2])),
                ("TransformPoint1", reals(&IDENTITY[2..4])),
                ("TransformPoint2", reals(&IDENTITY[4..])),
            ]),
        ),
    ]);
    let shape = dict([
        ("ShapeType", Value::Int(kind)),
        ("Procession", writing(1)),
        ("Lines", dict([("WritingDirection", writing(2)), ("Children", Value::Array(Vec::new()))])),
        ("Cookie", dict([("Photoshop", photoshop)])),
    ]);
    let shapes = dict([("WritingDirection", writing(2)), ("Children", Value::Array(vec![shape]))]);

    let fonts = fonts
        .iter()
        .map(|name| {
            dict([
                ("Name", Value::String(name.to_string())),
                ("Script", Value::Int(0)),
                ("FontType", Value::Int(1)),
                ("Synthetic", Value::Int(0)),
            ])
        })
        .collect();
    let normal = || Value::String("Normal RGB".into());
    let normal_style = style_sheet(&TypeStyle { roman: RomanDirection::Sideways, ..TypeStyle::default() }, 0, None, true, 0);
    let line_rules = LINE_RULES
        .iter()
        .map(|(_, texts)| {
            let [name, start, end, keep, hanging] = texts.map(|text| Value::String(text.into()));
            dict([("Name", name), ("NoStart", start), ("NoEnd", end), ("Keep", keep), ("Hanging", hanging)])
        })
        .collect();
    let punctuation =
        (1..=TypePunctuation::SETS.len()).map(|number| dict([("InternalName", Value::String(format!("{PUNCTUATION_SET}{number}")))])).collect();
    let resources = dict([
        ("KinsokuSet", Value::Array(line_rules)),
        ("MojiKumiSet", Value::Array(punctuation)),
        ("FontSet", Value::Array(fonts)),
        ("StyleSheetSet", Value::Array(vec![dict([("Name", normal()), ("StyleSheetData", normal_style)])])),
        (
            "ParagraphSheetSet",
            Value::Array(vec![dict([
                ("Name", normal()),
                ("DefaultStyleSheet", Value::Int(0)),
                ("Properties", paragraph_sheet(&TypeParagraph::default())),
            ])]),
        ),
        ("TheNormalStyleSheet", Value::Int(0)),
        ("TheNormalParagraphSheet", Value::Int(0)),
    ]);
    dict([
        (
            "EngineDict",
            dict([
                ("Editor", dict([("Text", Value::String(words.to_string()))])),
                ("ParagraphRun", run_dict(paragraphs.collect(), 1)),
                ("StyleRun", run_dict(styles, 2)),
                ("AntiAlias", Value::Int(3)),
                ("UseFractionalGlyphWidths", Value::Bool(true)),
                ("Rendered", dict([("Version", Value::Int(1)), ("Shapes", shapes)])),
            ]),
        ),
        ("ResourceDict", resources.clone()),
        ("DocumentResources", resources),
    ])
}

fn enumerated(kind: &str, value: &str) -> D {
    D::Enumerated { type_id: Id::new(kind), value: Id::new(value) }
}

fn rect(class: &str, sides: [f64; 4]) -> D {
    let point = |value: f64| D::UnitFloat { unit: *b"#Pnt", value };
    let [l, t, r, b] = sides.map(point);
    D::Descriptor(Descriptor::new(class).with("Left", l).with("Top ", t).with("Rght", r).with("Btom", b))
}

/// The `TySh` block of `text`, numbered `index` among the document's type layers.
pub fn write_type_layer(text: &TypeText, index: usize) -> Result<Vec<u8>> {
    let words = engine_words(&text.text);
    let direction = |vertical: bool| enumerated("Ornt", if vertical { "Vrtc" } else { "Hrzn" });
    let emptied = text.no_room.then(|| TypeText {
        text: String::new(),
        runs: Vec::new(),
        kerns: Vec::new(),
        paragraphs: text.paragraphs.iter().take(1).copied().collect(),
        ..text.clone()
    });
    let engine = engine_data::write(&match &emptied {
        Some(emptied) => engine_document(emptied, &engine_words("")),
        None => engine_document(text, &words),
    });
    let descriptor = Descriptor::new("TxLr")
        .with("Txt ", D::Text(UnicodeString::new_nul(words.strip_suffix('\r').unwrap_or(&words))))
        .with("textGridding", enumerated("textGridding", "None"))
        .with("Ornt", direction(text.vertical))
        .with("AntA", enumerated("Annt", "AnSm"))
        .with("bounds", rect("bounds", text.bounds))
        .with("boundingBox", rect("boundingBox", text.bounds))
        .with("TextIndex", D::Integer(index as i32))
        .with("EngineData", D::RawData(engine));
    let warp = text.warp.map(|warp| {
        Descriptor::new("warp")
            .with("warpStyle", enumerated("warpStyle", WARP_STYLES[warp.style]))
            .with("warpValue", D::Double(warp.bend * 100.0))
            .with("warpPerspective", D::Double(warp.horizontal * 100.0))
            .with("warpPerspectiveOther", D::Double(warp.perspective * 100.0))
            .with("warpRotate", direction(warp.vertical))
    });
    let bounds = if warp.is_some() { text.bounds.map(|v| v as f32) } else { [0.0; 4] };
    write_tysh(&TySh { transform: text.transform, text: descriptor, warp, bounds })
}

fn needs_global(text: &TypeText) -> bool {
    let only_global = |(tag, value): &([u8; 4], u32)| match tag {
        b"calt" => *value == 0,
        b"palt" => *value > 0,
        tag => *value > 1 || *value > 0 && (0..STYLISTIC_SETS).any(|index| stylistic_set(index) == *tag),
    };
    let style = |style: &TypeStyle| {
        matches!(style.kerning, TypeKerning::Optical | TypeKerning::LatinMetrics) || !style.font_version.is_empty() || style.features.iter().any(only_global)
    };
    let mut rest = text.text.as_str();
    text.no_room
        || matches!(text.shape, TypeShape::Path(_) | TypeShape::Area(_))
        || text.paragraphs.iter().any(|paragraph| global_paragraph(paragraph) != Value::dict())
        || text.runs.iter().any(|(length, run)| {
            let alone = !has_pair(rest, *length);
            rest = rest.get(*length..).unwrap_or_default();
            style(run) || run.kerning == TypeKerning::Off && alone
        })
}

fn has_pair(text: &str, length: usize) -> bool {
    let next = text.chars().skip(1);
    let in_line = |letter: char| !matches!(letter, '\n' | '\u{2028}');
    text.char_indices().zip(next).take_while(|((at, _), _)| *at < length).any(|((_, letter), next)| in_line(letter) && in_line(next))
}

fn global_style(letter: &Letter, font: usize, kerning: i64) -> Value {
    let style = letter.style;
    let feature = |tag: &[u8; 4]| style.feature(tag).map(|value| value > 0);
    let engine = style_sheet(style, font, letter.line_up, true, 0);
    let mut sheet = dict([("11", Value::Int(kerning))]);
    for (key, number, _) in GLOBAL_SETTINGS {
        match engine.get(key) {
            Some(Value::Bool(on)) if GLOBAL_LINES.contains(&key) => sheet.set(number, Value::Int(i64::from(*on))),
            Some(value) => sheet.set(number, value.clone()),
            None => {}
        }
    }
    for (key, number) in GLOBAL_COLORS {
        if let Some(color) = engine.get(key)
            && let (Some(kind), Some(values)) = (color.get("Type"), color.get("Values"))
        {
            let color = dict([("0", kind.clone()), ("1", values.clone())]);
            sheet.set(number, dict([("99", Value::Name("SimplePaint".into())), ("0", color)]));
        }
    }
    for (key, _, tag) in GLOBAL_FEATURES {
        sheet.set(key, Value::Bool(feature(&tag).unwrap_or(tag == *b"calt")));
    }
    let sets = (0..STYLISTIC_SETS).filter(|index| feature(&stylistic_set(*index)) == Some(true)).fold(0, |mask, index| mask | 1 << index);
    sheet.set("85", Value::Int(sets));
    sheet
}

fn alternates(text: &TypeText) -> Value {
    let mut runs = Vec::new();
    for letter in letters(text) {
        let pick = letter.style.features.iter().find(|(_, value)| *value > 1).map(|(tag, value)| {
            let tag = tag.iter().map(|byte| char::from(*byte)).collect();
            dict([("1", Value::String(tag)), ("2", Value::Array(vec![Value::Int(i64::from(*value))]))])
        });
        push_run(&mut runs, letter.units, dict([("0", dict([("0", pick.unwrap_or_else(Value::dict))]))]));
    }
    Value::Array(runs.into_iter().map(measured).collect())
}

fn measured((length, mut run): (i64, Value)) -> Value {
    run.set("1", Value::Int(length));
    run
}

fn global_object<'a>(text: &'a TypeText, index: usize, fonts: &mut Vec<[&'a str; 2]>) -> Value {
    let words = engine_words(&text.text);
    let mut runs = Vec::new();
    let mut last = None;
    for letter in letters(text) {
        let mode = if letter.manual { 0 } else { kerning_mode(letter.style.kerning) };
        let key = (std::ptr::from_ref(letter.style), letter.line_up, mode);
        if last == Some(key)
            && let Some((length, _)) = runs.last_mut()
        {
            *length += letter.units;
            continue;
        }
        last = Some(key);
        let style = global_style(&letter, font_index(fonts, [&letter.style.font, &letter.style.font_version]), mode);
        push_run(&mut runs, letter.units, dict([("0", dict([("0", dict([("0", Value::String(String::new())), ("6", style)]))]))]));
    }
    let paragraphs = paragraph_lengths(&words)
        .zip(&text.paragraphs)
        .map(|(length, paragraph)| {
            let sheet = global_paragraph(paragraph);
            let own = if sheet == Value::dict() { sheet } else { dict([("0", dict([("0", Value::String(String::new())), ("5", sheet)]))]) };
            measured((length, dict([("0", own)])))
        })
        .collect();
    let mut model = dict([
        ("0", Value::String(words)),
        ("5", dict([("0", Value::Array(paragraphs))])),
        ("6", dict([("0", Value::Array(runs.into_iter().map(measured).collect()))])),
    ]);
    if text.runs.iter().any(|(_, style)| style.features.iter().any(|(_, value)| *value > 1)) {
        model.set("9", dict([("0", alternates(text))]));
    }
    let view = dict([("0", Value::Array(vec![dict([("0", Value::Int(index as i64))])]))]);
    dict([("0", model), ("1", view)])
}

fn point_frame() -> Value {
    dict([("2", dict([("6", reals(&[-1.0; 2])), ("11", dict([("4", Value::Int(-1)), ("7", Value::Bool(false))]))]))])
}

fn box_sides([l, t, r, b]: [f64; 4]) -> Vec<[[f64; 2]; 4]> {
    let corners = [[l, t], [r, t], [r, b], [l, b], [l, t]];
    corners.windows(2).map(|side| [side[0], side[0], side[1], side[1]]).collect()
}

fn area_frame(sides: &[[[f64; 2]; 4]]) -> Value {
    let sides = sides.as_flattened().as_flattened();
    let kind = dict([("4", Value::Int(-2)), ("18", Value::Real(-2.0)), ("22", Value::Real(0.025))]);
    dict([("1", dict([("0", reals(sides))])), ("2", dict([("0", Value::Int(1)), ("6", reals(&[-2.0; 2])), ("11", kind)]))])
}

/// The `Txt2` block for all of a document's type layers in the order they are numbered. `None` when
/// their own blocks say everything: an empty one stops some programs from opening the file.
pub fn write_global_text(texts: &[TypeText]) -> Option<Vec<u8>> {
    if !texts.iter().any(needs_global) {
        return None;
    }
    let mut fonts = Vec::new();
    let objects = texts.iter().enumerate().map(|(index, text)| global_object(text, index, &mut fonts)).collect();
    let frames = texts.iter().map(|text| {
        let frame = match &text.shape {
            TypeShape::Point => point_frame(),
            TypeShape::Box(area) => area_frame(&box_sides(*area)),
            TypeShape::Area(sides) => area_frame(sides),
            TypeShape::Path(path) => write_path(path),
        };
        dict([("0", frame)])
    });
    let font = |[name, version]: &[&str; 2]| {
        let mut font = dict([("0", Value::String(name.to_string())), ("2", Value::Int(0))]);
        if !version.is_empty() {
            font.set("5", Value::String(version.to_string()));
        }
        dict([("0", dict([("99", Value::Name("CoolTypeFont".into())), ("0", font)]))])
    };
    let resources = dict([
        ("1", dict([("0", Value::Array(fonts.iter().map(font).collect()))])),
        ("8", dict([("0", Value::Array(frames.collect()))])),
    ]);
    let block = [("98", dict([("0", Value::Int(14))])), ("0", resources), ("1", dict([("1", Value::Array(objects))]))];
    Some(engine_data::write_bare(&block.map(|(key, value)| (key.to_string(), value))))
}
