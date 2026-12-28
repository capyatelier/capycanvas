//! Reads a type layer from its `TySh` block and the document's `Txt2` block.
//!
//! Field meanings follow PhotoCraft's reader (MIT or Apache-2.0, see THIRD_PARTY_NOTICES.md).

use super::envelope::{TySh, parse_tysh};
use super::model::{
    LINE_BREAK, RomanDirection, TYPE_LANGUAGES, TypeAlign, TypeCaps, TypeColor, TypeKerning, TypeLineRules, TypeLineUp, TypeOutline,
    TypeParagraph, TypePosition, TypePunctuation, TypeSetting, TypeShape, TypeStyle, TypeText, TypeWarp, WARP_STYLES, apply, compose, extent, inverse,
};
use super::path::{Frame, read_area, read_path};
use crate::descriptor::{Descriptor, Value as D};
use crate::engine_data::{self, Value};
use std::collections::BTreeSet;

const MAX_RUNS: usize = 65_536;
const MAX_FONT_NAME: usize = 1024;
const MAX_LENGTH: f64 = 100_000.0;
const SMALLEST_LEADING: f64 = 0.01;

pub(super) const ENGINE_FEATURES: [(&str, [u8; 4]); 8] = [
    ("ContextualLigatures", *b"calt"),
    ("Swash", *b"swsh"),
    ("OldStyle", *b"onum"),
    ("StylisticAlternates", *b"salt"),
    ("Titling", *b"titl"),
    ("Ornaments", *b"ornm"),
    ("Ordinals", *b"ordn"),
    ("Fractions", *b"frac"),
];
pub(super) const GLOBAL_FEATURES: [(&str, &str, [u8; 4]); 8] = [
    ("20", "ContextualLigatures", *b"calt"),
    ("23", "Fractions", *b"frac"),
    ("24", "Ordinals", *b"ordn"),
    ("25", "Swash", *b"swsh"),
    ("26", "Titling", *b"titl"),
    ("28", "StylisticAlternates", *b"salt"),
    ("29", "Ornaments", *b"ornm"),
    ("31", "ProportionalMetrics", *b"palt"),
];
pub(super) const GLOBAL_SETTINGS: [(&str, &str, &str); 24] = [
    ("Font", "0", "Font"),
    ("FontSize", "1", "FontSize"),
    ("FauxBold", "2", "FauxBold"),
    ("FauxItalic", "3", "FauxItalic"),
    ("AutoLeading", "4", "AutoLeading"),
    ("Leading", "5", "Leading"),
    ("HorizontalScale", "6", "HorizontalScale"),
    ("VerticalScale", "7", "VerticalScale"),
    ("Tracking", "8", "Tracking"),
    ("BaselineShift", "9", "BaselineShift"),
    ("FontCaps", "12", "FontCaps"),
    ("FontBaseline", "13", "FontBaseline"),
    ("Strikethrough", "15", "StrikethroughPosition"),
    ("Underline", "16", "UnderlinePosition"),
    ("Ligatures", "18", "Ligatures"),
    ("DLigatures", "19", "DiscretionaryLigatures"),
    ("OldStyle", "22", "OldStyle"),
    ("BaselineDirection", "35", "BaselineDirection"),
    ("StyleRunAlignment", "37", "StyleRunAlignment"),
    ("Language", "38", "Language"),
    ("FillFlag", "56", "FillFlag"),
    ("StrokeFlag", "57", "StrokeFlag"),
    ("FillFirst", "58", "FillFirst"),
    ("OutlineWidth", "63", "LineWidth"),
];
pub(super) const GLOBAL_LINES: [&str; 2] = ["Underline", "Strikethrough"];
pub(super) const GLOBAL_COLORS: [(&str, &str); 2] = [("FillColor", "53"), ("StrokeColor", "54")];
pub(super) const STYLISTIC_SETS: u32 = 20;
pub(super) const PUNCTUATION_SET: &str = "Photoshop6MojiKumiSet";

pub(super) fn stylistic_set(index: u32) -> [u8; 4] {
    let number = index + 1;
    [b's', b's', b'0' + (number / 10) as u8, b'0' + (number % 10) as u8]
}

/// The document's `Txt2` block: what Photoshop keeps once for all type layers.
#[derive(Clone, Debug, PartialEq)]
pub struct GlobalText(Value);

impl GlobalText {
    /// Reads the data of the block, which is a dictionary without its brackets.
    pub fn parse(data: &[u8]) -> Option<Self> {
        let wrapped = [b"<<".as_slice(), data, b">>"].concat();
        engine_data::parse(&wrapped).ok().filter(|v| matches!(v, Value::Dict(_))).map(Self)
    }

    fn list(&self, path: &[&str]) -> &[Value] {
        self.0.path(path).and_then(Value::as_array).unwrap_or(&[])
    }

    fn object(&self, index: usize) -> Option<GlobalObject<'_>> {
        let numbered = self.list(&["1", "1"]).get(index).map(|object| GlobalObject::Numbered { object });
        numbered.or_else(|| Some(GlobalObject::Named { object: self.list(&["DocumentObjects", "TextObjects"]).get(index)? }))
    }

    fn fonts(&self) -> Vec<[&str; 2]> {
        let numbered = self.list(&["0", "1", "0"]).iter().map(|font| ["0", "5"].map(|field| font_name(font.path(&["0", "0", field]))));
        let named = self.list(&["DocumentResources", "FontSet", "Resources"]).iter();
        numbered.chain(named.map(|font| [font_name(font.path(&["Resource", "Identifier", "Name"])), ""])).collect()
    }

    fn frame(&self, object: &GlobalObject) -> Option<Frame<'_>> {
        let found = |index: Option<&Value>| usize::try_from(index?.as_i64()?).ok();
        match object {
            GlobalObject::Numbered { object } => {
                let rendered = object
                    .path(&["1", "2"])
                    .and_then(|strikes| strikes.index(0)?.get("6")?.as_array())
                    .and_then(|parts| parts.iter().find_map(|part| part.get("10")));
                let index = found(rendered.or_else(|| object.path(&["1", "0"])?.index(0)?.get("0")))?;
                Some(Frame { value: self.list(&["0", "8", "0"]).get(index)?.get("0")?, named: false })
            }
            GlobalObject::Named { object } => {
                let index = found(object.path(&["View", "Frames"])?.index(0)?.get("Resource"))?;
                let value = self.list(&["DocumentResources", "TextFrameSet", "Resources"]).get(index)?.get("Resource")?;
                Some(Frame { value, named: true })
            }
        }
    }
}

enum GlobalObject<'a> {
    Numbered { object: &'a Value },
    Named { object: &'a Value },
}

fn font_name(name: Option<&Value>) -> &str {
    name.and_then(Value::as_str).map(|name| name.trim_end_matches('\0')).filter(|name| name.len() <= MAX_FONT_NAME).unwrap_or_default()
}

impl<'a> GlobalObject<'a> {
    fn words(&self) -> Option<&'a str> {
        match self {
            Self::Numbered { object } => object.path(&["0", "0"]),
            Self::Named { object } => object.path(&["Model", "Text"]),
        }
        .and_then(Value::as_str)
    }

    fn style_runs(&self) -> Runs<GlobalStyle<'a>> {
        match self {
            Self::Numbered { object } => Runs::new(object.path(&["0", "6", "0"]), "1", |run| {
                run.path(&["0", "0", "6"]).map(|style| GlobalStyle { style, numbered: true })
            }),
            Self::Named { object } => Runs::new(object.path(&["Model", "StyleRun", "RunArray"]), "Length", |run| {
                run.path(&["RunData", "StyleSheet", "Features"]).map(|style| GlobalStyle { style, numbered: false })
            }),
        }
    }

    fn paragraph_runs(&self) -> Runs<GlobalStyle<'a>> {
        match self {
            Self::Numbered { object } => Runs::new(object.path(&["0", "5", "0"]), "1", |run| {
                run.path(&["0", "0", "5"]).map(|style| GlobalStyle { style, numbered: true })
            }),
            Self::Named { object } => Runs::new(object.path(&["Model", "ParagraphRun", "RunArray"]), "Length", |run| {
                run.path(&["RunData", "ParagraphSheet", "Features"]).map(|style| GlobalStyle { style, numbered: false })
            }),
        }
    }

    fn alternates(&self) -> Runs<([u8; 4], u32)> {
        let Self::Numbered { object } = self else { return Runs::default() };
        Runs::new(object.path(&["0", "9", "0"]), "1", |run| {
            let pick = run.path(&["0", "0"])?;
            let tag = pick.get("1")?.as_str()?.as_bytes().try_into().ok()?;
            let number = pick.get("2")?.index(0)?.as_i64()?;
            Some((tag, u32::try_from(number).ok().filter(|n| *n > 0)?))
        })
    }
}

#[derive(Clone, Copy)]
struct GlobalStyle<'a> {
    style: &'a Value,
    numbered: bool,
}

impl<'a> GlobalStyle<'a> {
    fn get(&self, number: &str, name: &str) -> Option<&'a Value> {
        self.style.get(if self.numbered { number } else { name })
    }

    fn sheet(&self) -> Value {
        let mut sheet = Value::dict();
        for (key, number, name) in GLOBAL_SETTINGS {
            if let Some(value) = self.get(number, name) {
                let line = GLOBAL_LINES.contains(&key);
                sheet.set(key, if line { Value::Bool(value.as_i64() != Some(0)) } else { value.clone() });
            }
        }
        for (key, number) in GLOBAL_COLORS {
            let paint = self.get(number, key).and_then(|paint| paint.get(if self.numbered { "0" } else { "Color" }));
            let field = |number: &str, name: &str| paint.and_then(|paint| paint.get(if self.numbered { number } else { name }));
            if let (Some(kind), Some(values)) = (field("0", "Type"), field("1", "Values")) {
                let mut color = Value::dict();
                color.set("Type", kind.clone());
                color.set("Values", values.clone());
                sheet.set(key, color);
            }
        }
        sheet
    }

    fn add_paragraph(&self, paragraph: &mut TypeParagraph) {
        let off = |number: &str, name: &str| self.get(number, name).is_some_and(is_nil);
        if off("27", "Kinsoku") {
            paragraph.line_rules.get_or_insert(TypeLineRules::Off);
        }
        if off("28", "MojiKumiTable") {
            paragraph.punctuation.get_or_insert(TypePunctuation::Off);
        }
        paragraph.right_to_left = match self.get("33", "ParagraphDirection").and_then(Value::as_i64) {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        };
    }

    fn kerning(&self) -> Option<TypeKerning> {
        match self.get("11", "AutoKern")?.as_i64()? {
            0 => Some(TypeKerning::Off),
            1 => Some(TypeKerning::Metrics),
            2 => Some(TypeKerning::Optical),
            3 => Some(TypeKerning::LatinMetrics),
            _ => None,
        }
    }

    fn add_features(&self, style: &mut TypeStyle) {
        for (number, name, tag) in GLOBAL_FEATURES {
            let usual = tag == *b"calt";
            if let Some(on) = self.get(number, name).and_then(Value::as_bool).filter(|on| *on != usual) {
                style.set_feature(tag, u32::from(on));
            }
        }
        let sets = self.get("85", "StylisticSets").and_then(Value::as_i64).filter(|mask| (0..1 << STYLISTIC_SETS).contains(mask)).unwrap_or(0);
        for index in (0..STYLISTIC_SETS).filter(|index| sets & (1 << index) != 0) {
            style.set_feature(stylistic_set(index), 1);
        }
    }
}

struct Runs<T> {
    ends: Vec<usize>,
    values: Vec<Option<T>>,
}

impl<T> Default for Runs<T> {
    fn default() -> Self {
        Self { ends: Vec::new(), values: Vec::new() }
    }
}

impl<T: Copy> Runs<T> {
    fn new<'a>(runs: Option<&'a Value>, length: &str, value: impl Fn(&'a Value) -> Option<T>) -> Self {
        let runs = runs.and_then(Value::as_array).unwrap_or(&[]);
        Self::from_lengths(runs.iter().map(|run| (run.get(length).and_then(Value::as_f64), value(run))))
    }

    fn from_lengths(runs: impl Iterator<Item = (Option<f64>, Option<T>)>) -> Self {
        let mut out = Self::default();
        let mut end = 0usize;
        for (length, value) in runs.take(MAX_RUNS) {
            end = end.saturating_add(length.unwrap_or(0.0) as usize);
            out.ends.push(end);
            out.values.push(value);
        }
        out
    }

    fn index(&self, unit: usize) -> Option<usize> {
        let at = self.ends.partition_point(|end| *end <= unit);
        (at < self.ends.len()).then_some(at)
    }

    fn index_or_last(&self, unit: usize) -> Option<usize> {
        self.index(unit).or_else(|| self.ends.len().checked_sub(1))
    }

    fn value(&self, index: Option<usize>) -> Option<T> {
        self.values[index?]
    }
}

#[derive(Clone, Copy)]
struct Cascade<'a>([Option<&'a Value>; 4]);

impl<'a> Cascade<'a> {
    fn get(&self, key: &str) -> Option<&'a Value> {
        self.0.iter().flatten().find_map(|sheet| sheet.get(key))
    }

    fn number(&self, key: &str) -> Option<f64> {
        self.get(key)?.as_f64().filter(|v| v.abs() <= MAX_LENGTH)
    }

    fn whole(&self, key: &str) -> Option<i64> {
        self.get(key)?.as_i64()
    }

    fn flag(&self, key: &str) -> bool {
        self.get(key).and_then(Value::as_bool) == Some(true)
    }

    fn off(&self, key: &str) -> bool {
        self.get(key).and_then(Value::as_bool) == Some(false)
    }

    fn differs(&self, key: &str, usual: &[f64]) -> bool {
        self.get(key).and_then(Value::as_array).is_some_and(|values| {
            values.len() == usual.len() && values.iter().zip(usual).any(|(v, usual)| v.as_f64().is_some_and(|v| (v - usual).abs() > 0.05))
        })
    }
}

fn is_nil(value: &Value) -> bool {
    matches!(value, Value::Name(name) if &**name == "nil")
}

struct Sheets<'a> {
    fonts: [Vec<&'a str>; 2],
    styles: &'a [Value],
    paragraphs: &'a [Value],
    normal_style: Option<&'a Value>,
    normal_paragraph: Option<&'a Value>,
    line_rules: &'a [Value],
    punctuation: &'a [Value],
}

fn sheet_at<'a>(set: &'a [Value], index: Option<&Value>) -> Option<&'a Value> {
    set.get(usize::try_from(index?.as_i64()?).ok()?)
}

fn named_sheet<'a>(set: &'a [Value], run: &Value) -> Option<&'a Value> {
    sheet_at(set, run.get("Parent")).or_else(|| {
        let name = run.get("Name")?.as_str()?;
        set.iter().find(|sheet| sheet.get("Name").and_then(Value::as_str) == Some(name))
    })
}

fn properties(sheet: &Value) -> &Value {
    sheet.get("Properties").unwrap_or(sheet)
}

impl<'a> Sheets<'a> {
    fn new(engine: &'a Value) -> Self {
        let resources = engine.get("ResourceDict").or_else(|| engine.get("DocumentResources"));
        let list = |key: &str| resources.and_then(|r| r.get(key)).and_then(Value::as_array).unwrap_or(&[]);
        let normal = |key: &str, set: &'a [Value]| sheet_at(set, resources.and_then(|r| r.get(key))).or(set.first());
        let [styles, paragraphs] = [list("StyleSheetSet"), list("ParagraphSheetSet")];
        let fonts = |key: &str| {
            let set = engine.path(&[key, "FontSet"]).and_then(Value::as_array).unwrap_or(&[]);
            set.iter().map(|font| font_name(font.get("Name"))).collect()
        };
        Self {
            fonts: [fonts("ResourceDict"), fonts("DocumentResources")],
            styles,
            paragraphs,
            normal_style: normal("TheNormalStyleSheet", styles),
            normal_paragraph: normal("TheNormalParagraphSheet", paragraphs),
            line_rules: list("KinsokuSet"),
            punctuation: list("MojiKumiSet"),
        }
    }

    fn line_rules(&self, sheet: &Cascade) -> Result<Option<TypeLineRules>, ()> {
        let Some(picked) = sheet.get("Kinsoku") else { return Ok(None) };
        if is_nil(picked) {
            return Ok(Some(TypeLineRules::Off));
        }
        match sheet_at(self.line_rules, Some(picked)).and_then(|set| set.get("Name")?.as_str()) {
            Some("None") => Ok(Some(TypeLineRules::Off)),
            Some("PhotoshopKinsokuSoft" | "Soft") => Ok(Some(TypeLineRules::Soft)),
            Some("PhotoshopKinsokuHard" | "Hard") => Ok(Some(TypeLineRules::Hard)),
            _ => Err(()),
        }
    }

    fn punctuation(&self, sheet: &Cascade) -> Result<Option<TypePunctuation>, ()> {
        let Some(picked) = sheet.get("MojiKumi") else { return Ok(None) };
        if is_nil(picked) {
            return Ok(Some(TypePunctuation::Off));
        }
        let name = sheet_at(self.punctuation, Some(picked)).and_then(|set| set.get("InternalName")?.as_str());
        let number = name.and_then(|name| name.strip_prefix(PUNCTUATION_SET)?.parse::<usize>().ok()?.checked_sub(1));
        number.and_then(|number| TypePunctuation::SETS.get(number)).map(|set| Some(*set)).ok_or(())
    }

    fn paragraph(&self, run: Option<&'a Value>) -> Cascade<'a> {
        let named = run.and_then(|run| named_sheet(self.paragraphs, run));
        Cascade([run.map(properties), named.map(properties), self.normal_paragraph.map(properties), None])
    }

    fn character(&self, run: Option<&'a Value>, paragraph: Option<&'a Value>) -> Cascade<'a> {
        let named = run.and_then(|run| named_sheet(self.styles, run));
        let paragraph_sheet = paragraph.and_then(|run| named_sheet(self.paragraphs, run));
        let from_paragraph =
            [paragraph, paragraph_sheet].into_iter().flatten().find_map(|sheet| sheet_at(self.styles, sheet.get("DefaultStyleSheet")));
        let data = |sheet: Option<&'a Value>| sheet.and_then(|s| s.get("StyleSheetData"));
        Cascade([data(run), data(named), data(from_paragraph), data(self.normal_style)])
    }

    fn uses_named(&self, character: Option<&Value>, paragraph: Option<&Value>) -> bool {
        let other = |named: Option<&Value>, normal: Option<&Value>| named.is_some_and(|named| !normal.is_some_and(|normal| std::ptr::eq(named, normal)));
        other(character.and_then(|run| named_sheet(self.styles, run)), self.normal_style)
            || other(paragraph.and_then(|run| named_sheet(self.paragraphs, run)), self.normal_paragraph)
    }

    fn chosen(&self, sheet: &Cascade, key: &str) -> Option<i64> {
        let normal = sheet.0[3].map(std::ptr::from_ref);
        let own = sheet.0[..3].iter().flatten().filter(|sheet| Some(std::ptr::from_ref(**sheet)) != normal);
        own.filter_map(|sheet| sheet.get(key)?.as_i64()).next()
    }

    fn roman(&self, sheet: &Cascade) -> RomanDirection {
        match self.chosen(sheet, "BaselineDirection").or(sheet.whole("BaselineDirection").filter(|n| *n != 2)) {
            Some(1) => RomanDirection::Upright,
            Some(2) => RomanDirection::Sideways,
            Some(3) => RomanDirection::Combined,
            _ => RomanDirection::Mixed,
        }
    }

    fn style(&self, sheet: &Cascade) -> TypeStyle {
        let number = sheet.whole("Font").and_then(|number| usize::try_from(number).ok());
        let font = self.fonts.iter().filter_map(|fonts| fonts.get(number?)).find(|name| !name.is_empty()).copied().unwrap_or_default();
        let scale = |key: &str| sheet.number(key).filter(|v| *v > 0.0).unwrap_or(1.0);
        let mut style = TypeStyle {
            font: font.to_string(),
            size: sheet.number("FontSize").filter(|v| *v > 0.0).unwrap_or(12.0),
            leading: sheet.number("Leading").filter(|_| sheet.off("AutoLeading")).map(|v| v.max(SMALLEST_LEADING)),
            tracking: sheet.number("Tracking").unwrap_or(0.0),
            kerning: TypeKerning::Metrics,
            baseline_shift: sheet.number("BaselineShift").unwrap_or(0.0),
            scale: [scale("HorizontalScale"), scale("VerticalScale")],
            caps: match sheet.whole("FontCaps") {
                Some(1) => TypeCaps::Small,
                Some(2) => TypeCaps::All,
                _ => TypeCaps::Normal,
            },
            position: match sheet.whole("FontBaseline") {
                Some(1) => TypePosition::Superscript,
                Some(2) => TypePosition::Subscript,
                _ => TypePosition::Normal,
            },
            roman: self.roman(sheet),
            faux_bold: sheet.flag("FauxBold"),
            faux_italic: sheet.flag("FauxItalic"),
            underline: sheet.flag("Underline"),
            strikethrough: sheet.flag("Strikethrough"),
            hindi_digits: sheet.flag("HindiNumbers"),
            language: sheet.whole("Language").and_then(|n| usize::try_from(n).ok()).filter(|n| *n < TYPE_LANGUAGES.len()),
            filled: !sheet.off("FillFlag"),
            outline: sheet.flag("StrokeFlag").then(|| {
                let (color, alpha) = sheet.get("StrokeColor").and_then(read_color).unwrap_or((TypeColor::Rgb([0.0; 3]), 1.0));
                let width = sheet.number("OutlineWidth").filter(|v| *v >= 0.0).unwrap_or(1.0);
                TypeOutline { color, alpha, width, under_fill: sheet.off("FillFirst") }
            }),
            ..TypeStyle::default()
        };
        if sheet.off("Ligatures") {
            style.set_feature(*b"liga", 0);
        }
        if sheet.flag("DLigatures") {
            style.set_feature(*b"dlig", 1);
        }
        if sheet.off("ContextualLigatures") {
            style.set_feature(*b"calt", 0);
        }
        for (key, tag) in ENGINE_FEATURES {
            if sheet.flag(key) {
                style.set_feature(tag, 1);
            }
        }
        if let Some((color, alpha)) = sheet.get("FillColor").and_then(read_color) {
            style.color = color;
            style.alpha = alpha;
        }
        style
    }
}

fn read_color(fill: &Value) -> Option<(TypeColor, f64)> {
    let values: Vec<f64> = fill.get("Values")?.as_array()?.iter().map(Value::as_f64).collect::<Option<_>>()?;
    let unit = |v: f64| v.clamp(0.0, 1.0);
    let (alpha, channels) = values.split_first()?;
    let color = match (fill.get("Type").and_then(Value::as_i64), channels) {
        (Some(3), &[l, a, b]) => TypeColor::Lab([l.clamp(0.0, 100.0), a.clamp(-128.0, 127.0), b.clamp(-128.0, 127.0)]),
        (_, &[gray]) => TypeColor::Gray(unit(gray)),
        (_, &[r, g, b]) => TypeColor::Rgb([r, g, b].map(unit)),
        (_, &[c, m, y, k]) => TypeColor::Cmyk([c, m, y, k].map(unit)),
        _ => return None,
    };
    Some((color, unit(*alpha)))
}

fn read_paragraph(sheets: &Sheets, sheet: &Cascade, global: Option<GlobalStyle>) -> TypeParagraph {
    let number = |key: &str| sheet.number(key).unwrap_or(0.0);
    let mut out = TypeParagraph {
        align: sheet.whole("Justification").and_then(|n| TypeAlign::ALL.get(usize::try_from(n).ok()?).copied()).unwrap_or_default(),
        first_indent: number("FirstLineIndent"),
        start_indent: number("StartIndent"),
        end_indent: number("EndIndent"),
        space_before: number("SpaceBefore").max(0.0),
        space_after: number("SpaceAfter").max(0.0),
        auto_leading: sheet.number("AutoLeading").filter(|v| *v > 0.0).unwrap_or(1.2),
        hyphenate: sheet.flag("AutoHyphenate"),
        line_rules: sheets.line_rules(sheet).unwrap_or_default(),
        hanging_stops: sheet.flag("Burasagari"),
        punctuation: sheets.punctuation(sheet).unwrap_or_default(),
        right_to_left: None,
        line_up: None,
    };
    if let Some(global) = global {
        global.add_paragraph(&mut out);
    }
    out
}

/// Whether `c` is a letter or mark of Chinese, Japanese or Korean text.
pub fn is_east_asian(c: char) -> bool {
    matches!(u32::from(c), 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF)
}

fn note_paragraph(sheets: &Sheets, sheet: &Cascade, line_rules: Option<TypeLineRules>, east_asian: bool, notes: &mut BTreeSet<TypeSetting>) {
    let justified = sheet.whole("Justification").is_some_and(|n| n >= 3);
    let spacing = [("WordSpacing", [0.8, 1.0, 1.33]), ("LetterSpacing", [0.0; 3]), ("GlyphSpacing", [1.0; 3])];
    let sets_agree = matches!(sheets.punctuation(sheet), Ok(None | Some(TypePunctuation::Off | TypePunctuation::Half | TypePunctuation::Full)));
    let limited = justified && spacing.iter().any(|(key, usual)| sheet.differs(key, usual));
    if limited || sheet.whole("LeadingType") == Some(1) || east_asian && !sets_agree {
        notes.insert(TypeSetting::Spacing);
    }
    let limits = [("HyphenatedWordSize", 6), ("PreHyphen", 2), ("PostHyphen", 2), ("ConsecutiveHyphens", 8), ("Zone", 36)];
    let hyphens = sheet.flag("AutoHyphenate") && limits.iter().any(|(key, usual)| sheet.whole(key).is_some_and(|n| n != *usual));
    let ruled = sheets.line_rules(sheet).is_ok() && line_rules != Some(TypeLineRules::Off);
    if hyphens || east_asian && !ruled || sheet.flag("Hanging") {
        notes.insert(TypeSetting::LineBreaks);
    }
}

fn note_style(sheet: &Cascade, notes: &mut BTreeSet<TypeSetting>) {
    if sheet.number("Tsume").is_some_and(|v| v != 0.0) {
        notes.insert(TypeSetting::Spacing);
    }
    let known = 0..TYPE_LANGUAGES.len() as i64;
    if sheet.flag("NoBreak") || sheet.whole("Language").is_some_and(|n| !known.contains(&n)) {
        notes.insert(TypeSetting::LineBreaks);
    }
}

struct Letter {
    at: usize,
    style: usize,
    ends_line: bool,
}

struct Resolved {
    style: TypeStyle,
    kerning: Option<TypeKerning>,
    automatic: bool,
    kern: i64,
    line_up: Option<i64>,
}

fn drop_usual_language(words: &str, letters: &[Letter], resolved: &mut [Resolved]) {
    let latin = |c: char| matches!(c, '\0'..='\u{24f}' | '\u{1e00}'..='\u{1eff}');
    let mut written: Vec<Option<bool>> = vec![None; resolved.len()];
    for letter in letters {
        let c = words.get(letter.at..).and_then(|rest| rest.chars().next()).filter(|c| c.is_alphabetic());
        if let (Some(c), Some(run)) = (c, written.get_mut(letter.style)) {
            *run = Some(run.unwrap_or(true) && latin(c));
        }
    }
    let mut beside = written.iter().flatten().next().copied();
    for (run, own) in resolved.iter_mut().zip(written) {
        beside = own.or(beside);
        run.style.language = run.style.language.filter(|language| *language != 0 || beside != Some(false));
    }
}

fn plain_words(words: &str) -> String {
    words.trim_end_matches('\0').replace(['\n', '\u{2029}'], "\r").replace('\u{2028}', "\u{3}")
}

fn unset_words<'a>(words: &str, shown: Option<&str>, object: Option<&GlobalObject<'a>>) -> Option<&'a str> {
    let shown = shown.map(plain_words).filter(|shown| !shown.is_empty())?;
    let story = object?.words()?;
    let own = plain_words(story);
    let same = own == shown || own.strip_suffix('\r') == Some(&shown);
    (same && matches!(plain_words(words).as_str(), "" | "\r")).then_some(story)
}

fn read_words(
    words: &str,
    closed: bool,
    engine: &Value,
    shared: Option<(&GlobalText, &GlobalObject)>,
    unset: bool,
    vertical: bool,
    notes: &mut BTreeSet<TypeSetting>,
) -> TypeText {
    let mut sheets = Sheets::new(engine);
    let object = shared.map(|(_, object)| object);
    let shared_fonts = shared.map(|(global, _)| global.fonts()).unwrap_or_default();
    let list = |run: &str, key: &str| engine.path(&["EngineDict", run, key]).and_then(Value::as_array).unwrap_or(&[]);
    let runs = |run: &str, sheet: &str| {
        let sheets = list(run, "RunArray").iter().map(|r| r.get(sheet));
        Runs::from_lengths(list(run, "RunLengthArray").iter().map(Value::as_f64).zip(sheets))
    };
    let paragraph_runs = runs("ParagraphRun", "ParagraphSheet");
    let global = object.map(GlobalObject::style_runs).unwrap_or_default();
    let shared_sheets: Vec<Value> = if unset {
        let sheet = |style: &Option<GlobalStyle>| {
            let mut run = Value::dict();
            run.set("StyleSheetData", style.map_or_else(Value::dict, |style| style.sheet()));
            run
        };
        global.values.iter().map(sheet).collect()
    } else {
        Vec::new()
    };
    let own = if unset {
        sheets.fonts = [shared_fonts.iter().map(|[name, _]| *name).collect(), Vec::new()];
        Runs { ends: global.ends.clone(), values: shared_sheets.iter().map(Some).collect() }
    } else {
        runs("StyleRun", "StyleSheet")
    };
    let alternates = object.map(GlobalObject::alternates).unwrap_or_default();
    let global_paragraphs = object.map(GlobalObject::paragraph_runs).unwrap_or_default();
    let east_asian = words.chars().any(is_east_asian);

    let mut out = TypeText::default();
    let mut letters: Vec<Letter> = Vec::with_capacity(words.len());
    let mut resolved: Vec<Resolved> = Vec::new();
    let mut last_key = None;
    let mut unit = 0;
    let mut starts_paragraph = true;
    let mut after_return = false;
    for c in words.chars() {
        if c == '\n' && std::mem::take(&mut after_return) {
            unit += 1;
            continue;
        }
        after_return = c == '\r';
        let paragraph = paragraph_runs.index_or_last(unit);
        let paragraph_run = paragraph_runs.value(paragraph);
        if starts_paragraph {
            let sheet = sheets.paragraph(paragraph_run);
            let read = read_paragraph(&sheets, &sheet, global_paragraphs.value(global_paragraphs.index(unit)));
            note_paragraph(&sheets, &sheet, read.line_rules, east_asian, notes);
            out.paragraphs.push(read);
        }
        let key = (own.index_or_last(unit), paragraph, global.index(unit), alternates.index(unit));
        if last_key != Some(key) {
            let run = own.value(key.0);
            let sheet = sheets.character(run, paragraph_run);
            note_style(&sheet, notes);
            if sheets.uses_named(run, paragraph_run) {
                notes.insert(TypeSetting::NamedStyles);
            }
            let mut style = sheets.style(&sheet);
            let global = global.value(key.2);
            if let Some(global) = global {
                global.add_features(&mut style);
            }
            if let Some((tag, number)) = alternates.value(key.3) {
                if tag.iter().all(|byte| matches!(byte, b' '..=b'~')) {
                    style.set_feature(tag, number);
                } else {
                    notes.insert(TypeSetting::Alternates);
                }
            }
            let number = global.and_then(|global| usize::try_from(global.get("0", "Font")?.as_i64()?).ok());
            if let Some([name, version]) = number.and_then(|number| shared_fonts.get(number)) {
                if style.font.is_empty() {
                    style.font = name.to_string();
                }
                if style.font == *name {
                    style.font_version = version.to_string();
                }
            }
            if style.font.is_empty() {
                notes.insert(TypeSetting::Font);
            }
            resolved.push(Resolved {
                style,
                kerning: global.and_then(|g| g.kerning()).map(|kerning| match kerning {
                    TypeKerning::LatinMetrics if !east_asian => TypeKerning::Metrics,
                    kerning => kerning,
                }),
                automatic: !sheet.off("AutoKerning"),
                kern: sheet.number("Kerning").unwrap_or(0.0).round() as i64,
                line_up: sheets.chosen(&sheet, "StyleRunAlignment").or(sheet.whole("StyleRunAlignment").filter(|n| *n == 2)),
            });
            last_key = Some(key);
        }
        let (c, ends_line) = match c {
            '\r' | '\n' | '\u{2029}' => ('\n', true),
            LINE_BREAK | '\u{2028}' => ('\u{2028}', true),
            c => (c, false),
        };
        letters.push(Letter { at: out.text.len(), style: resolved.len() - 1, ends_line });
        out.text.push(c);
        starts_paragraph = c == '\n';
        unit += c.len_utf16();
    }
    if closed {
        out.text.pop();
    } else {
        letters.push(Letter { at: out.text.len(), style: resolved.len().saturating_sub(1), ends_line: true });
        if starts_paragraph {
            let sheet = sheets.paragraph(paragraph_runs.value(paragraph_runs.index_or_last(unit)));
            out.paragraphs.push(read_paragraph(&sheets, &sheet, global_paragraphs.value(global_paragraphs.index_or_last(unit))));
        }
    }
    drop_usual_language(&out.text, &letters, &mut resolved);
    set_line_up(&mut out, &letters, &resolved, vertical, notes);
    set_kerning(&mut out, &letters, &resolved);
    out
}

fn read_line_up(number: i64, upright: bool) -> Option<TypeLineUp> {
    match number {
        2 => Some(TypeLineUp::Baseline),
        0 | 1 if upright => Some(TypeLineUp::Bottom),
        4 if upright => Some(TypeLineUp::Top),
        _ => None,
    }
}

fn set_line_up(out: &mut TypeText, letters: &[Letter], resolved: &[Resolved], vertical: bool, notes: &mut BTreeSet<TypeSetting>) {
    let TypeText { text, paragraphs, .. } = out;
    let letter = |at: usize| text.get(at..).and_then(|rest| rest.chars().next());
    for (paragraph, line) in paragraphs.iter_mut().zip(letters.split_inclusive(|l| letter(l.at) == Some('\n'))) {
        let empty = line.iter().all(|l| l.ends_line);
        let shown = line.iter().filter(|l| empty || !l.ends_line);
        let drawn: Vec<(Option<char>, &Resolved)> = shown.filter_map(|l| Some((letter(l.at), resolved.get(l.style)?))).collect();
        let stands = |(c, run): &(Option<char>, &Resolved)| {
            matches!(run.style.roman, RomanDirection::Upright | RomanDirection::Combined) || c.is_none_or(|c| c.is_whitespace() || is_east_asian(c))
        };
        let upright = vertical && drawn.iter().all(stands);
        let numbers: BTreeSet<i64> = drawn.iter().filter_map(|(_, run)| run.line_up).collect();
        paragraph.line_up = numbers.first().filter(|_| numbers.len() == 1).and_then(|number| read_line_up(*number, upright));
        let one_size = drawn.windows(2).all(|pair| pair[0].1.style.size == pair[1].1.style.size);
        if paragraph.line_up.is_none() && !numbers.is_empty() && !one_size {
            notes.insert(TypeSetting::LineUp);
        }
    }
}

fn set_kerning(out: &mut TypeText, letters: &[Letter], resolved: &[Resolved]) {
    let mut manual = vec![false; letters.len()];
    let mut kerned = vec![false; letters.len()];
    for (at, letter) in letters.iter().enumerate() {
        let Some(style) = resolved.get(letter.style) else { return };
        if style.kern != 0
            && at > 0
            && !letter.ends_line
            && !letters[at - 1].ends_line
        {
            kerned[at - 1] = true;
            out.kerns.push((letter.at, style.kern));
        }
        if !style.automatic && at > 1 {
            manual[at - 2] = true;
        }
    }
    let seam = |at: usize| letters.get(at + 1).is_some_and(|next| !next.ends_line) && !letters[at].ends_line && !kerned[at];
    let mut has_seam = vec![false; resolved.len()];
    for at in (0..letters.len()).filter(|at| seam(*at)) {
        has_seam[letters[at].style] = true;
    }
    let kerning = |at: usize| {
        let style = letters[at].style;
        let automatic = if manual[at] { TypeKerning::Off } else { TypeKerning::Metrics };
        if seam(at) {
            return Some(resolved[style].kerning.unwrap_or(automatic));
        }
        resolved[style].kerning.filter(|_| !has_seam[style] && !kerned[at])
    };
    let mut current = (0..letters.len()).find_map(kerning).unwrap_or_default();
    let mut last_key = None;
    for (at, letter) in letters.iter().enumerate() {
        current = kerning(at).unwrap_or(current);
        let style = || TypeStyle { kerning: current, ..resolved[letter.style].style.clone() };
        let Some(next) = letters.get(at + 1) else {
            out.end_style = style();
            break;
        };
        let length = next.at - letter.at;
        let key = (letter.style, current);
        match out.runs.last_mut() {
            Some(run) if last_key == Some(key) => run.0 += length,
            _ => {
                let style = style();
                match out.runs.last_mut() {
                    Some(run) if run.1 == style => run.0 += length,
                    _ => out.runs.push((length, style)),
                }
            }
        }
        last_key = Some(key);
    }
}

fn enum_value<'a>(descriptor: &'a Descriptor, key: &str) -> Option<&'a str> {
    match descriptor.get(key)? {
        D::Enumerated { value, .. } => std::str::from_utf8(value.as_bytes()).ok(),
        _ => None,
    }
}

fn rect(text: &Descriptor, key: &str) -> Option<[f64; 4]> {
    let D::Descriptor(rect) = text.get(key)? else { return None };
    let side = |key: &str| rect.get_number(key).filter(|v| v.is_finite());
    let [l, t, r, b] = [side("Left")?, side("Top ")?, side("Rght")?, side("Btom")?];
    (r > l && b > t).then_some([l, t, r, b])
}

fn numbers<const N: usize>(value: Option<&Value>) -> Option<[f64; N]> {
    let values: Vec<f64> = value?.as_array()?.iter().map(Value::as_f64).collect::<Option<_>>()?;
    values.try_into().ok()
}

fn read_warp(warp: Option<&Descriptor>) -> Result<Option<TypeWarp>, ()> {
    let Some(warp) = warp else { return Ok(None) };
    let style = enum_value(warp, "warpStyle").unwrap_or("warpNone");
    if style == "warpNone" {
        return Ok(None);
    }
    let amount = |key: &str| warp.get_number(key).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-100.0, 100.0) / 100.0;
    Ok(Some(TypeWarp {
        style: WARP_STYLES.iter().position(|name| *name == style).ok_or(())?,
        vertical: enum_value(warp, "warpRotate") == Some("Vrtc"),
        bend: amount("warpValue"),
        horizontal: amount("warpPerspective"),
        perspective: amount("warpPerspectiveOther"),
    }))
}

fn point_placement(frame: Frame, bounds: Option<[f64; 4]>) -> Option<[f64; 6]> {
    let [x, y] = frame.anchor().unwrap_or_default();
    let placement = compose(frame.matrix()?, [1.0, 0.0, 0.0, 1.0, x, y]);
    let [l, t, r, b] = bounds?;
    let inside = |[x, y]: [f64; 2]| x >= l - 1.0 && x <= r + 1.0 && y >= t - 1.0 && y <= b + 1.0;
    (!inside([0.0; 2]) && inside(apply(placement, [0.0; 2]))).then_some(placement)
}

fn far_origin(envelope: &TySh, point_base: Option<[f64; 2]>) -> Option<[f64; 6]> {
    let ink = rect(&envelope.text, "boundingBox").filter(|_| point_base == Some([0.0; 2]))?;
    let shifted = apply(envelope.transform, [ink[0], ink[1]]);
    let distance = |x: f64, y: f64| x.abs().max(y.abs());
    let far = distance(envelope.transform[4], envelope.transform[5]);
    let same_box = rect(&envelope.text, "bounds").is_some_and(|set| set.iter().zip(ink).all(|(a, b)| (a - b).abs() < 0.01));
    (distance(ink[0], ink[1]) > 1024.0 && far > 4096.0 && distance(shifted[0], shifted[1]) < far && !same_box)
        .then_some([1.0, 0.0, 0.0, 1.0, ink[0], ink[1]])
}

/// Reads the `TySh` block `data`. `None` when its words, bend or curve can't be read.
pub fn read_type_layer(data: &[u8], global: Option<&GlobalText>) -> Option<TypeText> {
    let envelope = parse_tysh(data)?;
    let D::RawData(raw) = envelope.text.get("EngineData")? else { return None };
    let engine = engine_data::parse(raw).ok()?;
    let words = engine.path(&["EngineDict", "Editor", "Text"])?.as_str()?;
    let index = match envelope.text.get("TextIndex") {
        Some(D::Integer(index)) => usize::try_from(*index).ok(),
        _ => None,
    };
    let object = global.zip(index).and_then(|(global, index)| global.object(index));
    let shown = match envelope.text.get("Txt ") {
        Some(D::Text(shown)) => Some(shown.to_string_lossy()),
        _ => None,
    };
    let shown = shown.as_deref().map(|shown| shown.trim_end_matches('\0'));
    let unset = unset_words(words, shown, object.as_ref());
    let words = unset.unwrap_or(words);
    let closed = words.ends_with('\r') && shown != Some(words);
    let object = object.filter(|object| object.words() == Some(words));
    let frame = global.zip(object.as_ref()).and_then(|(global, object)| global.frame(object));

    let shapes = engine.path(&["EngineDict", "Rendered", "Shapes"]);
    let writing = shapes.and_then(|s| s.get("WritingDirection")).and_then(Value::as_i64);
    let vertical = enum_value(&envelope.text, "Ornt").map_or(writing == Some(2), |v| v == "Vrtc");
    let mut notes = BTreeSet::new();
    let mut out = read_words(words, closed, &engine, global.zip(object.as_ref()), unset.is_some(), vertical, &mut notes);
    out.no_room = unset.is_some();
    out.warp = read_warp(envelope.warp.as_ref()).ok()?;
    out.vertical = vertical;

    let child = shapes.and_then(|s| s.get("Children")?.index(0));
    let cookie = |key: &str| child.and_then(|c| c.path(&["Cookie", "Photoshop", key]));
    let written = envelope.bounds.map(f64::from);
    let bounds = rect(&envelope.text, "bounds")
        .or_else(|| rect(&envelope.text, "boundingBox"))
        .or(Some(written).filter(|[l, t, r, b]| r > l && b > t && written.iter().all(|v| v.abs() <= MAX_LENGTH)));
    if child.and_then(|c| c.get("ShapeType")).and_then(Value::as_i64) == Some(1)
        && let Some(area) = numbers::<4>(cookie("BoxBounds")).filter(|[l, t, r, b]| r > l && b > t)
    {
        out.shape = TypeShape::Box(area);
    }
    let mut inner = None;
    if let Some(frame) = frame.filter(|frame| frame.is_path()) {
        out.shape = TypeShape::Path(read_path(frame)?);
    } else if let Some(frame) = frame.filter(|frame| frame.is_shape() && out.shape != TypeShape::Point) {
        out.shape = TypeShape::Area(read_area(frame)?);
    } else if out.shape == TypeShape::Point {
        let base: Option<[f64; 2]> = numbers(cookie("PointBase"));
        let alone = bounds.is_none() || frame.and_then(Frame::anchor).is_none();
        inner = frame
            .and_then(|frame| point_placement(frame, bounds))
            .or_else(|| far_origin(&envelope, base))
            .or_else(|| base.filter(|_| alone).map(|[x, y]| [1.0, 0.0, 0.0, 1.0, x, y]));
    } else if let Some(frame) = frame {
        inner = Some(frame.matrix()?);
    }
    out.transform = inner.map_or(envelope.transform, |inner| compose(envelope.transform, inner));
    out.bounds = match (bounds, &out.shape) {
        (Some(bounds), _) => match inner.and_then(inverse) {
            Some(back) => {
                let [l, t, r, b] = bounds;
                extent([[l, t], [r, t], [r, b], [l, b]].map(|corner| apply(back, corner)))
            }
            None => bounds,
        },
        (None, TypeShape::Box(area)) => *area,
        (None, TypeShape::Area(sides)) => extent(sides.iter().flatten().copied()),
        (None, TypeShape::Point | TypeShape::Path(_)) => written,
    };

    let smoothing = enum_value(&envelope.text, "AntA").map_or(engine.path(&["EngineDict", "AntiAlias"]).and_then(Value::as_i64) == Some(0), |v| {
        v == "Anno" || v == "antiAliasNone"
    });
    if smoothing {
        notes.insert(TypeSetting::HardEdges);
    }
    out.not_kept = notes.into_iter().collect();
    Some(out)
}
