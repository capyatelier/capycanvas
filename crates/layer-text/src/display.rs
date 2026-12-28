use crate::analyze::{Paragraph, script_to_tag4};
use crate::fonts::resolve_effective_style;
use crate::symbol_encoding::SymbolEncoding;
use icu_properties::{
    CodePointMapData,
    props::{GeneralCategory, NumericType, Script, VerticalOrientation},
};
use layer_core::authored::text::{
    DigitStyle, GlyphOrientation, Story, TextCase, WritingMode,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolMode {
    None,
    Device,
    Map(SymbolEncoding),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResolvedOrientation {
    Horizontal,
    VerticalUpright,
    VerticalSideways,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayChar {
    pub ch: char,
    pub original_ch: char,
    pub scalar_index: usize,
    pub local_start: usize,
    pub local_end: usize,
    pub story_start: usize,
    pub story_end: usize,
    pub char_style: usize,
    pub bidi_level: u8,
    pub script_tag: layer_core::authored::text::Tag4,
    pub orientation: ResolvedOrientation,
    pub reduced_small_cap: bool,
    pub is_tab: bool,
    pub is_hard_break: bool,
    pub is_grapheme_start: bool,
    pub is_first_of_expansion: bool,
}

fn decimal_block_start(ch: char) -> Option<u32> {
    let cp = ch as u32;
    let nt = CodePointMapData::<NumericType>::new();
    let gc = CodePointMapData::<GeneralCategory>::new();
    if nt.get(ch) != NumericType::Decimal || gc.get(ch) != GeneralCategory::DecimalNumber {
        return None;
    }
    let mut start = cp;
    while start > 0 {
        let prev_cp = start - 1;
        let Some(prev_ch) = char::from_u32(prev_cp) else {
            break;
        };
        if nt.get(prev_ch) == NumericType::Decimal
            && gc.get(prev_ch) == GeneralCategory::DecimalNumber
        {
            start = prev_cp;
        } else {
            break;
        }
    }
    Some(start)
}

pub fn map_digit_style(ch: char, style: DigitStyle) -> char {
    if style == DigitStyle::AsTyped {
        return ch;
    }
    let Some(block_start) = decimal_block_start(ch) else {
        return ch;
    };
    let digit = ((ch as u32) - block_start) % 10;
    let target_base = match style {
        DigitStyle::AsTyped => return ch,
        DigitStyle::Western => 0x0030u32,
        DigitStyle::Arabic => 0x0660u32,
        DigitStyle::Persian => 0x06F0u32,
    };
    char::from_u32(target_base + digit).unwrap_or(ch)
}

fn is_cased_letter(ch: char) -> bool {
    ch.is_uppercase() || ch.is_lowercase()
}

fn is_case_ignorable(ch: char) -> bool {
    let gc = CodePointMapData::<GeneralCategory>::new().get(ch);
    matches!(
        gc,
        GeneralCategory::NonspacingMark
            | GeneralCategory::EnclosingMark
            | GeneralCategory::Format
            | GeneralCategory::ModifierLetter
            | GeneralCategory::ModifierSymbol
    ) || matches!(ch, '\'' | ':' | '.' | '\u{2019}' | '\u{00AD}')
}

fn is_final_sigma(scalars: &[crate::analyze::ScalarRow], idx: usize) -> bool {
    let mut prev_cased = false;
    for row in scalars[..idx].iter().rev() {
        if is_case_ignorable(row.ch) {
            continue;
        }
        prev_cased = is_cased_letter(row.ch);
        break;
    }
    if !prev_cased {
        return false;
    }
    for row in scalars[idx + 1..].iter() {
        if is_case_ignorable(row.ch) {
            continue;
        }
        if is_cased_letter(row.ch) {
            return false;
        }
        break;
    }
    true
}

fn is_turkic_lang(lang: &str) -> bool {
    let primary = lang.split('-').next().unwrap_or("");
    primary == "tr" || primary == "az"
}

fn is_lithuanian_lang(lang: &str) -> bool {
    lang.split('-').next().unwrap_or("") == "lt"
}

fn map_char_uppercase(ch: char, lang: &str, out: &mut Vec<char>) {
    if is_turkic_lang(lang) && ch == 'i' {
        out.push('\u{0130}');
        return;
    }
    if ch == 'ß' {
        out.push('S');
        out.push('S');
        return;
    }
    for uc in ch.to_uppercase() {
        out.push(uc);
    }
}

fn map_char_lowercase(
    ch: char,
    lang: &str,
    scalars: &[crate::analyze::ScalarRow],
    idx: usize,
    out: &mut Vec<char>,
) {
    if is_turkic_lang(lang) {
        if ch == 'I' {
            out.push('\u{0131}');
            return;
        }
        if ch == '\u{0130}' {
            out.push('i');
            return;
        }
    }
    if is_lithuanian_lang(lang) && matches!(ch, 'I' | 'J' | '\u{012E}') {
        let has_above_mark = scalars
            .get(idx + 1)
            .is_some_and(|next| next.ch == '\u{0307}' || next.ch == '\u{0300}' || next.ch == '\u{0301}' || next.ch == '\u{0303}');
        if has_above_mark {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            out.push('\u{0307}');
            return;
        }
    }
    if ch == 'Σ' {
        if is_final_sigma(scalars, idx) {
            out.push('ς');
        } else {
            out.push('σ');
        }
        return;
    }
    for lc in ch.to_lowercase() {
        out.push(lc);
    }
}

pub fn vertical_orientation_for(ch: char, pref: GlyphOrientation, writing: WritingMode) -> ResolvedOrientation {
    if writing == WritingMode::HorizontalTb {
        return ResolvedOrientation::Horizontal;
    }
    match pref {
        GlyphOrientation::Upright => ResolvedOrientation::VerticalUpright,
        GlyphOrientation::Sideways => ResolvedOrientation::VerticalSideways,
        GlyphOrientation::Mixed => {
            let vo = CodePointMapData::<VerticalOrientation>::new().get(ch);
            match vo {
                VerticalOrientation::Upright | VerticalOrientation::TransformedUpright => {
                    ResolvedOrientation::VerticalUpright
                }
                VerticalOrientation::Rotated | VerticalOrientation::TransformedRotated => {
                    ResolvedOrientation::VerticalSideways
                }
                _ => ResolvedOrientation::VerticalUpright,
            }
        }
    }
}

pub fn build_display_chars(
    story: &Story,
    para: &Paragraph,
    shrink: f64,
    use_small_caps_fallback: &impl Fn(usize) -> bool,
    symbol_mode: &impl Fn(usize) -> SymbolMode,
) -> Vec<DisplayChar> {
    let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
    let mut out = Vec::with_capacity(para.scalars.len());
    let mut mapped_buf: Vec<char> = Vec::with_capacity(4);
    let mut in_word_cased = false;

    for (s_idx, row) in para.scalars.iter().enumerate() {
        if row.is_word_boundary {
            in_word_cased = false;
        }
        let style = &story.chars[row.char_style];
        let eff = resolve_effective_style(style, shrink, None);
        let digits = style.digits.unwrap_or(DigitStyle::AsTyped);
        let orient_pref = style.orientation.unwrap_or(GlyphOrientation::Mixed);
        let sym = symbol_mode(row.char_style);

        mapped_buf.clear();
        let mut reduced_small_cap = false;

        if row.is_tab || row.is_hard_break {
            mapped_buf.push(row.ch);
        } else {
            match sym {
                SymbolMode::Device => mapped_buf.push(row.ch),
                SymbolMode::Map(enc) => mapped_buf.push(enc.map_char(row.ch)),
                SymbolMode::None if row.is_control => mapped_buf.push(row.ch),
                SymbolMode::None => match eff.display_case {
                    TextCase::Normal => mapped_buf.push(row.ch),
                    TextCase::Uppercase => map_char_uppercase(row.ch, &eff.language, &mut mapped_buf),
                    TextCase::Lowercase => {
                        map_char_lowercase(row.ch, &eff.language, &para.scalars, s_idx, &mut mapped_buf)
                    }
                    TextCase::Capitalize => {
                        if !in_word_cased && is_cased_letter(row.ch) {
                            map_char_uppercase(row.ch, &eff.language, &mut mapped_buf);
                            in_word_cased = true;
                        } else {
                            if is_cased_letter(row.ch) {
                                in_word_cased = true;
                            }
                            mapped_buf.push(row.ch);
                        }
                    }
                    TextCase::SmallCaps => {
                        if row.ch.is_lowercase() && use_small_caps_fallback(row.char_style) {
                            map_char_uppercase(row.ch, &eff.language, &mut mapped_buf);
                            reduced_small_cap = true;
                        } else {
                            mapped_buf.push(row.ch);
                        }
                    }
                },
            }
        }

        for (exp_i, &ch) in mapped_buf.iter().enumerate() {
            let final_ch = if sym == SymbolMode::None {
                map_digit_style(ch, digits)
            } else {
                ch
            };
            let orientation = vertical_orientation_for(final_ch, orient_pref, writing);
            let script_tag = if sym != SymbolMode::None && final_ch != row.ch {
                script_to_tag4(CodePointMapData::<Script>::new().get(final_ch))
            } else {
                row.script_tag
            };
            out.push(DisplayChar {
                ch: final_ch,
                original_ch: row.ch,
                scalar_index: s_idx,
                local_start: row.local_start,
                local_end: row.local_end,
                story_start: row.story_start,
                story_end: row.story_end,
                char_style: row.char_style,
                bidi_level: row.bidi_level,
                script_tag,
                orientation,
                reduced_small_cap,
                is_tab: row.is_tab,
                is_hard_break: row.is_hard_break,
                is_grapheme_start: row.is_grapheme_start && exp_i == 0,
                is_first_of_expansion: exp_i == 0,
            });
        }
    }

    out
}
