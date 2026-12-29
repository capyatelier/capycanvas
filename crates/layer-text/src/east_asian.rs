use crate::display::{DisplayChar, ResolvedOrientation};
use crate::metrics::resolve_length;
use crate::outlines::OutlineCache;
use crate::shape::{Unit, UnitKind};
use harfrust::GlyphId;
use icu_properties::{CodePointMapData, props::{GeneralCategory, Script}};
use layer_core::authored::text::{
    ParagraphStyle, PunctuationWidth, Story, Tag4, TextOutline, WritingMode,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EaPunctRegion {
    Japanese,
    MainlandChina,
    TaiwanHk,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EaPunctClass {
    FullStopComma,
    ExclQuest,
    ColonSemicolon,
    OpenBracket,
    CloseBracket,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PunctPlacement {
    Corner,
    Centre,
}

pub fn parse_ea_region(lang: &str) -> EaPunctRegion {
    let lower = lang.to_ascii_lowercase();
    let mut parts = lower.split('-');
    let primary = parts.next().unwrap_or("");
    if primary == "ja" {
        return EaPunctRegion::Japanese;
    }
    if primary == "zh" {
        let mut script: Option<&str> = None;
        let mut region: Option<&str> = None;
        for part in parts {
            if part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
                script = Some(part);
            } else if part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
                region = Some(part);
            }
        }
        if let Some(r) = region {
            return match r {
                "cn" | "sg" => EaPunctRegion::MainlandChina,
                "tw" | "hk" | "mo" => EaPunctRegion::TaiwanHk,
                _ => EaPunctRegion::MainlandChina,
            };
        }
        if script == Some("hant") {
            return EaPunctRegion::TaiwanHk;
        }
        return EaPunctRegion::MainlandChina;
    }
    EaPunctRegion::Other
}

pub fn shaping_language_for_c4(lang: &str) -> String {
    let lower = lang.to_ascii_lowercase();
    let mut parts = lower.split('-');
    let primary = parts.next().unwrap_or("");
    if primary == "zh" {
        let mut script: Option<&str> = None;
        let mut region: Option<&str> = None;
        for part in parts {
            if part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
                script = Some(part);
            } else if part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
                region = Some(part);
            }
        }
        if script == Some("hant") {
            return "zh-hant".to_string();
        }
        if region == Some("hk") || region == Some("mo") || region == Some("tw") {
            return "zh-hant".to_string();
        }
    }
    lower
}

pub fn classify_ea_punct(ch: char) -> Option<EaPunctClass> {
    if ch < '\u{3000}' {
        return None;
    }
    match ch {
        '\u{3001}' | '\u{3002}' | '\u{FF0C}' | '\u{FF0E}' => Some(EaPunctClass::FullStopComma),
        '\u{FF01}' | '\u{FF1F}' => Some(EaPunctClass::ExclQuest),
        '\u{FF1A}' | '\u{FF1B}' => Some(EaPunctClass::ColonSemicolon),
        '\u{3008}' | '\u{300A}' | '\u{300C}' | '\u{300E}' | '\u{3010}' | '\u{3014}'
        | '\u{3016}' | '\u{3018}' | '\u{301A}' | '\u{301D}' | '\u{FF08}' | '\u{FF3B}'
        | '\u{FF5B}' | '\u{FF5F}' => Some(EaPunctClass::OpenBracket),
        '\u{3009}' | '\u{300B}' | '\u{300D}' | '\u{300F}' | '\u{3011}' | '\u{3015}'
        | '\u{3017}' | '\u{3019}' | '\u{301B}' | '\u{301E}' | '\u{301F}' | '\u{FF09}'
        | '\u{FF3D}' | '\u{FF5D}' | '\u{FF60}' => Some(EaPunctClass::CloseBracket),
        _ => None,
    }
}

pub fn is_hanging_stop_or_comma(ch: char) -> bool {
    matches!(ch, '\u{3001}' | '\u{3002}' | '\u{FF0C}' | '\u{FF0E}' | '.' | ',')
}

pub fn unit_ea_punct_and_selector(
    unit: &Unit,
    display: &[DisplayChar],
) -> Option<(EaPunctClass, Option<char>)> {
    if unit.kind != UnitKind::Glyphs {
        return None;
    }
    let slice = &display[unit.display_range.0..unit.display_range.1];
    let first = slice.first()?;
    let class = classify_ea_punct(first.original_ch)?;
    let sel = slice
        .iter()
        .skip(1)
        .map(|d| d.original_ch)
        .find(|&c| c == '\u{FE00}' || c == '\u{FE01}');
    Some((class, sel))
}

pub fn unit_is_hanging_stop(unit: &Unit, display: &[DisplayChar]) -> bool {
    if unit.kind != UnitKind::Glyphs {
        return false;
    }
    let slice = &display[unit.display_range.0..unit.display_range.1];
    let Some(first) = slice.first() else {
        return false;
    };
    is_hanging_stop_or_comma(first.original_ch)
}

pub fn target_punct_placement(
    class: EaPunctClass,
    region: EaPunctRegion,
    selector: Option<char>,
) -> Option<PunctPlacement> {
    if selector == Some('\u{FE00}') {
        return Some(PunctPlacement::Corner);
    }
    if selector == Some('\u{FE01}') {
        return Some(PunctPlacement::Centre);
    }
    match class {
        EaPunctClass::FullStopComma => match region {
            EaPunctRegion::TaiwanHk => Some(PunctPlacement::Centre),
            EaPunctRegion::Japanese | EaPunctRegion::MainlandChina => Some(PunctPlacement::Corner),
            EaPunctRegion::Other => None,
        },
        EaPunctClass::ExclQuest | EaPunctClass::ColonSemicolon => match region {
            EaPunctRegion::MainlandChina => Some(PunctPlacement::Corner),
            EaPunctRegion::Japanese | EaPunctRegion::TaiwanHk => Some(PunctPlacement::Centre),
            EaPunctRegion::Other => None,
        },
        EaPunctClass::OpenBracket | EaPunctClass::CloseBracket => None,
    }
}

pub fn outline_bounds_em(outline: &TextOutline) -> Option<[f64; 4]> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut any = false;
    for c in outline.contours.iter() {
        let mut update = |p: [f32; 2]| {
            let x = f64::from(p[0]);
            let y = f64::from(p[1]);
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
            any = true;
        };
        update(c.start);
        for seg in c.segments.iter() {
            match *seg {
                layer_core::authored::text::OutlineSegment::Line(p) => update(p),
                layer_core::authored::text::OutlineSegment::Cubic(c1, c2, p) => {
                    update(c1);
                    update(c2);
                    update(p);
                }
            }
        }
    }
    any.then_some([min_x, min_y, max_x, max_y])
}

pub fn punct_placement_offset_em(
    unit: &Unit,
    display: &[DisplayChar],
    story: &Story,
    para_style: &ParagraphStyle,
    writing: WritingMode,
    outline: &TextOutline,
) -> [f64; 2] {
    let Some((class, selector)) = unit_ea_punct_and_selector(unit, display) else {
        return [0.0, 0.0];
    };
    let Some([min_x, min_y, max_x, max_y]) = outline_bounds_em(outline) else {
        return [0.0, 0.0];
    };
    let lang = story.chars[unit.first_char_style]
        .language
        .as_deref()
        .unwrap_or("und");
    let region = parse_ea_region(lang);
    let pw = para_style.punctuation_width.unwrap_or(PunctuationWidth::Auto);
    let upright_in_column = writing != WritingMode::HorizontalTb && unit.orientation != ResolvedOrientation::VerticalSideways;
    let along = usize::from(upright_in_column);
    let upem = unit.units_per_em();
    let by_font = unit.glyphs.first().map_or([0.0; 2], |g| [f64::from(g.x_offset) / upem, -f64::from(g.y_offset) / upem]);
    let start = [min_x, min_y][along] + by_font[along];
    let mut centre = [0.5 * (min_x + max_x) + by_font[0], 0.5 * (min_y + max_y) + by_font[1]];
    let cell = unit.raw_inline_advance() as f64 / upem;
    let wanted = match pw {
        PunctuationWidth::Auto => cell,
        PunctuationWidth::Full => 1.0,
        PunctuationWidth::Half => 0.5,
    };
    let missing = wanted - cell;

    let mut shift = [0.0; 2];
    shift[along] = match class {
        EaPunctClass::OpenBracket => missing.max(-start.max(0.0)),
        EaPunctClass::ExclQuest | EaPunctClass::ColonSemicolon if (centre[along] - 0.5 * cell).abs() <= 0.12 => 0.5 * missing,
        _ => 0.0,
    };
    centre[along] += shift[along];

    let is_stop = class == EaPunctClass::FullStopComma;
    match (target_punct_placement(class, region, selector), upright_in_column) {
        (Some(PunctPlacement::Corner), false) => {
            if centre[0] > 0.38 {
                shift[0] += 0.25 - centre[0];
            }
            if is_stop && centre[1] < -0.25 {
                shift[1] += -0.15 - centre[1];
            }
        }
        (Some(PunctPlacement::Centre), false) => {
            if (centre[0] - 0.5 * wanted).abs() > 0.12 {
                shift[0] += 0.5 * wanted - centre[0];
            }
            if is_stop && centre[1] > -0.22 {
                shift[1] += -0.35 - centre[1];
            }
        }
        (Some(PunctPlacement::Corner), true) => {
            if centre[0] < 0.12 {
                shift[0] += 0.25 - centre[0];
            }
            if is_stop && centre[1] > 0.38 {
                shift[1] += 0.25 - centre[1];
            }
        }
        (Some(PunctPlacement::Centre), true) => {
            if centre[0].abs() > 0.12 {
                shift[0] += -centre[0];
            }
            if is_stop && (centre[1] - 0.5 * wanted).abs() > 0.12 {
                shift[1] += 0.5 * wanted - centre[1];
            }
        }
        (None, _) => {}
    }
    shift
}

pub fn p15_punctuation_inline_advance(
    unit: &Unit,
    display: &[DisplayChar],
    para_style: &ParagraphStyle,
) -> Option<f64> {
    let (class, _) = unit_ea_punct_and_selector(unit, display)?;
    let _ = class;
    let pw = para_style.punctuation_width.unwrap_or(PunctuationWidth::Auto);
    let em = unit.base_size;
    match pw {
        PunctuationWidth::Full => Some(em),
        PunctuationWidth::Half => Some(0.5 * em),
        PunctuationWidth::Auto => None,
    }
}

fn is_ea_letter_unit(unit: &Unit, display: &[DisplayChar]) -> bool {
    if unit.kind != UnitKind::Glyphs || unit.is_whitespace {
        return false;
    }
    if unit_ea_punct_and_selector(unit, display).is_some() {
        return false;
    }
    let slice = &display[unit.display_range.0..unit.display_range.1];
    let Some(first) = slice.first() else {
        return false;
    };
    let gc = CodePointMapData::<GeneralCategory>::new().get(first.original_ch);
    if !matches!(
        gc,
        GeneralCategory::OtherLetter
            | GeneralCategory::ModifierLetter
            | GeneralCategory::LetterNumber
    ) {
        return false;
    }
    matches!(
        &unit.script_tag.0,
        b"Hani" | b"Hira" | b"Kana" | b"Bopo" | b"Hang"
    )
}

fn is_latin_or_digit_unit(unit: &Unit, display: &[DisplayChar]) -> bool {
    if unit.kind != UnitKind::Glyphs || unit.is_whitespace {
        return false;
    }
    let slice = &display[unit.display_range.0..unit.display_range.1];
    let Some(first) = slice.first() else {
        return false;
    };
    if unit.script_tag == Tag4(*b"Latn") {
        let gc = CodePointMapData::<GeneralCategory>::new().get(first.original_ch);
        return matches!(
            gc,
            GeneralCategory::UppercaseLetter
                | GeneralCategory::LowercaseLetter
                | GeneralCategory::TitlecaseLetter
                | GeneralCategory::ModifierLetter
                | GeneralCategory::OtherLetter
                | GeneralCategory::DecimalNumber
        );
    }
    first.original_ch.is_ascii_digit()
}

pub fn is_east_asian_script(script: Script) -> bool {
    matches!(
        script,
        Script::Han | Script::Hiragana | Script::Katakana | Script::Bopomofo | Script::Hangul
    )
}

pub fn is_east_asian_char(ch: char) -> bool {
    is_east_asian_script(CodePointMapData::<Script>::new().get(ch))
        || classify_ea_punct(ch).is_some()
}

pub fn default_gap_beside_latin_em(language: Option<&str>) -> f64 {
    let primary = language.unwrap_or("").split('-').next().unwrap_or("");
    if primary.eq_ignore_ascii_case("ja") {
        0.25
    } else if primary.eq_ignore_ascii_case("zh") {
        0.125
    } else {
        0.0
    }
}

pub fn story_default_gap_beside_latin_em(story: &Story, range: (usize, usize)) -> Option<f64> {
    let (a, b) = (range.0.min(story.text.len()), range.1.min(story.text.len()));
    let scripts = CodePointMapData::<Script>::new();
    let cats = CodePointMapData::<GeneralCategory>::new();
    let is_ea_letter = |ch: char, script: Script| {
        is_east_asian_script(script)
            && classify_ea_punct(ch).is_none()
            && matches!(
                cats.get(ch),
                GeneralCategory::OtherLetter
                    | GeneralCategory::ModifierLetter
                    | GeneralCategory::LetterNumber
            )
    };
    let is_latin_or_digit = |ch: char, script: Script| {
        if ch.is_ascii_digit() {
            return true;
        }
        script == Script::Latin
            && matches!(
                cats.get(ch),
                GeneralCategory::UppercaseLetter
                    | GeneralCategory::LowercaseLetter
                    | GeneralCategory::TitlecaseLetter
                    | GeneralCategory::ModifierLetter
                    | GeneralCategory::OtherLetter
                    | GeneralCategory::DecimalNumber
            )
    };

    let mut pair_gap: Option<f64> = None;
    let mut ea_gap: Option<f64> = None;
    let mut lang_gap: Option<f64> = None;
    let mut prev: Option<(char, Script, Option<&str>)> = None;
    let mut pos = 0usize;

    for &(len, ci) in story.runs.iter() {
        let next = pos + len as usize;
        if next > a
            && pos < b
            && let Some(style) = story.chars.get(ci as usize)
        {
            let lang = style.language.as_deref();
            if let Some(tag) = lang {
                let primary = tag.split('-').next().unwrap_or("");
                if primary.eq_ignore_ascii_case("ja")
                    || primary.eq_ignore_ascii_case("zh")
                    || primary.eq_ignore_ascii_case("ko")
                {
                    let g = default_gap_beside_latin_em(Some(tag));
                    if g > 0.0 || lang_gap.is_none() {
                        lang_gap = Some(g);
                    }
                }
            }
            let slice_start = pos.max(a);
            let slice_end = next.min(b);
            if story.text.is_char_boundary(slice_start) && story.text.is_char_boundary(slice_end) {
                for ch in story.text[slice_start..slice_end].chars() {
                    let script = scripts.get(ch);
                    if let Some((pch, pscript, plang)) = prev
                        && !pch.is_whitespace()
                        && !ch.is_whitespace()
                    {
                        let pair = if is_ea_letter(pch, pscript) && is_latin_or_digit(ch, script) {
                            Some(default_gap_beside_latin_em(plang))
                        } else if is_latin_or_digit(pch, pscript) && is_ea_letter(ch, script) {
                            Some(default_gap_beside_latin_em(lang))
                        } else {
                            None
                        };
                        if let Some(g) = pair {
                            if g > 0.0 {
                                return Some(g);
                            }
                            pair_gap.get_or_insert(g);
                        }
                    }
                    if is_east_asian_script(script) {
                        let g = default_gap_beside_latin_em(lang);
                        if g > 0.0 || ea_gap.is_none() {
                            ea_gap = Some(g);
                        }
                    }
                    prev = Some((ch, script, lang));
                }
            }
        }
        pos = next;
    }

    pair_gap.or(ea_gap).or(lang_gap)
}

pub fn p16_gap_beside_latin(
    unit: &Unit,
    next_unit: Option<&Unit>,
    display: &[DisplayChar],
    story: &Story,
    para_style: &ParagraphStyle,
) -> f64 {
    let Some(next) = next_unit else {
        return 0.0;
    };
    if unit.is_whitespace
        || next.is_whitespace
        || unit.kind == UnitKind::Tab
        || next.kind == UnitKind::Tab
        || unit.kind == UnitKind::HardBreak
        || next.kind == UnitKind::HardBreak
    {
        return 0.0;
    }
    let ea_unit = if is_ea_letter_unit(unit, display) && is_latin_or_digit_unit(next, display) {
        unit
    } else if is_latin_or_digit_unit(unit, display) && is_ea_letter_unit(next, display) {
        next
    } else {
        return 0.0;
    };

    let ea_em = ea_unit.base_size;
    if let Some(len) = para_style.gap_beside_latin {
        return resolve_length(len, ea_em).max(0.0);
    }

    default_gap_beside_latin_em(story.chars[ea_unit.first_char_style].language.as_deref()) * ea_em
}

pub fn unit_placed_ink_inline_end(
    unit: &Unit,
    display: &[DisplayChar],
    story: &Story,
    para_style: &ParagraphStyle,
    writing: WritingMode,
    outline_cache: &mut OutlineCache,
) -> Option<f64> {
    let face_inst = unit.face.as_ref()?;
    let upem = unit.units_per_em();
    let synth_bold = (face_inst.synthesis & 1) != 0;
    let is_vert = writing != WritingMode::HorizontalTb;
    let sc = if unit.reduced_small_cap { 0.75 } else { 1.0 };
    let sx = unit.face_size * unit.width_ratio * unit.scale_x * sc;
    let sy = unit.face_size * unit.scale_y * sc;

    let mut max_inline = f64::NEG_INFINITY;
    let mut pen_x = 0.0f64;
    let mut pen_y = 0.0f64;

    for g in &unit.glyphs {
        if let Some(outline) = outline_cache.get_or_extract(
            face_inst.loaded.key.0,
            face_inst.loaded.face_index,
            &face_inst.instance,
            synth_bold,
            GlyphId::new(g.gid),
        ) && let Some([min_x, min_y, max_x, max_y]) = outline_bounds_em(&outline)
        {
            let [adj_dx, adj_dy] =
                punct_placement_offset_em(unit, display, story, para_style, writing, &outline);
            let gx_off = f64::from(g.x_offset) / upem;
            let gy_off = f64::from(g.y_offset) / upem;
            if is_vert {
                let end_y = (-(pen_y + gy_off) + adj_dy + max_y) * sy;
                let _ = (min_x, min_y, max_x, sx);
                max_inline = max_inline.max(end_y);
            } else {
                let end_x = ((pen_x + gx_off) + adj_dx + max_x) * sx;
                max_inline = max_inline.max(end_x);
            }
        }
        pen_x += f64::from(g.x_advance) / upem;
        pen_y += f64::from(g.y_advance) / upem;
    }

    max_inline.is_finite().then_some(max_inline)
}
