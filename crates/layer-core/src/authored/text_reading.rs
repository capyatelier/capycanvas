use crate::authored::{
    text::{ReadingLayout, ReadingPair},
    text_edits::is_combining_mark,
};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedReading {
    Empty,
    Pairs { pairs: Vec<ReadingPair>, layout: ReadingLayout },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadingMismatchHighlight {
    InputRange(usize, usize),
    BaseRange(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadingParseError {
    LineBreak,
    SpaceBetweenReadings,
    BadTone { input_range: (usize, usize) },
    CountMismatch { readings: usize, chars: usize, highlight: ReadingMismatchHighlight },
}

pub fn is_reading_space(ch: char) -> bool { matches!(ch, ' ' | '\u{3000}') }
pub fn is_reading_line_break(ch: char) -> bool { matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}') }

pub fn is_kana_letter(ch: char) -> bool {
    matches!(ch as u32,
        0x3041..=0x3096 | 0x309D..=0x309F | 0x30A1..=0x30FA | 0x30FC..=0x30FF
        | 0x31F0..=0x31FF | 0x1B132 | 0x1B150..=0x1B152 | 0x1B155 | 0x1B164..=0x1B167 | 0xFF66..=0xFF9F)
}

pub fn is_bopomofo_letter(ch: char) -> bool { matches!(ch as u32, 0x3105..=0x312F | 0x31A0..=0x31BF) }
pub fn is_zhuyin_tone(ch: char) -> bool { matches!(ch, '\u{02C9}' | '\u{02CA}' | '\u{02C7}' | '\u{02CB}' | '\u{02D9}') }

pub fn is_kana_part(s: &str) -> bool {
    !s.is_empty() && s.chars().any(is_kana_letter) && s.chars().all(|c| is_kana_letter(c) || is_combining_mark(c))
}

pub fn is_zhuyin_part(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| is_bopomofo_letter(c) || is_zhuyin_tone(c))
}

fn normalize_zhuyin_part(s: &str) -> Option<String> {
    let (mut letters, mut tone) = (String::with_capacity(s.len()), None);
    for ch in s.chars() {
        if is_bopomofo_letter(ch) { letters.push(ch); }
        else if is_zhuyin_tone(ch) { if tone.replace(ch).is_some() { return None; } }
        else { return None; }
    }
    if letters.is_empty() { return None; }
    match tone {
        None | Some('\u{02C9}') => Some(letters),
        Some('\u{02D9}') => Some(format!("\u{02D9}{letters}")),
        Some(t) => { letters.push(t); Some(letters) }
    }
}

pub fn base_grapheme_lens(base: &str) -> Vec<usize> {
    let (mut lens, mut join_next) = (Vec::new(), false);
    for ch in base.chars() {
        let len = ch.len_utf8();
        if let Some(last) = lens.last_mut() && (is_combining_mark(ch) || ch == '\u{200D}' || join_next) {
            *last += len;
        } else {
            lens.push(len);
        }
        join_next = ch == '\u{200D}';
    }
    lens
}

fn split_space_runs(input: &str) -> Vec<(usize, usize, &str)> {
    let (mut parts, mut start) = (Vec::new(), None);
    for (i, ch) in input.char_indices() {
        if is_reading_space(ch) {
            if let Some(s) = start.take() { parts.push((s, i, &input[s..i])); }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start { parts.push((s, input.len(), &input[s..])); }
    parts
}

fn count_mismatch(parts: &[(usize, usize, &str)], base_grapheme_lens: &[usize]) -> ReadingParseError {
    let chars = base_grapheme_lens.len();
    let highlight = if parts.len() > chars {
        let (s, e, _) = parts[chars];
        ReadingMismatchHighlight::InputRange(s, e)
    } else {
        let start: usize = base_grapheme_lens[..parts.len()].iter().sum();
        ReadingMismatchHighlight::BaseRange(start, start + base_grapheme_lens[parts.len()])
    };
    ReadingParseError::CountMismatch { readings: parts.len(), chars, highlight }
}

pub fn parse_reading_input(input: &str, base_grapheme_lens: &[usize]) -> Result<ParsedReading, ReadingParseError> {
    if input.chars().any(is_reading_line_break) { return Err(ReadingParseError::LineBreak); }
    let parts = split_space_runs(input);
    if parts.is_empty() { return Ok(ParsedReading::Empty); }
    if base_grapheme_lens.is_empty() { return Err(count_mismatch(&parts, base_grapheme_lens)); }

    if parts.iter().all(|(_, _, p)| is_zhuyin_part(p)) {
        if parts.len() == 1 && base_grapheme_lens.len() > 1 { return Err(ReadingParseError::SpaceBetweenReadings); }
        if parts.len() != base_grapheme_lens.len() { return Err(count_mismatch(&parts, base_grapheme_lens)); }
        let pairs = parts.iter().zip(base_grapheme_lens).map(|(&(s, e, p), &blen)| {
            let norm = normalize_zhuyin_part(p).ok_or(ReadingParseError::BadTone { input_range: (s, e) })?;
            Ok(ReadingPair { base_len: blen as u64, text: Arc::from(norm) })
        }).collect::<Result<Vec<_>, _>>()?;
        return Ok(ParsedReading::Pairs { pairs, layout: ReadingLayout::Zhuyin });
    }

    if parts.len() > 1 && parts.iter().all(|(_, _, p)| is_kana_part(p)) {
        if parts.len() != base_grapheme_lens.len() { return Err(count_mismatch(&parts, base_grapheme_lens)); }
        let pairs = parts.iter().zip(base_grapheme_lens)
            .map(|(&(_, _, p), &blen)| ReadingPair { base_len: blen as u64, text: Arc::from(p) })
            .collect();
        return Ok(ParsedReading::Pairs { pairs, layout: ReadingLayout::Apart });
    }

    let trimmed = &input[parts[0].0..parts.last().unwrap().1];
    let total_base: usize = base_grapheme_lens.iter().sum();
    Ok(ParsedReading::Pairs {
        pairs: vec![ReadingPair { base_len: total_base as u64, text: Arc::from(trimmed) }],
        layout: ReadingLayout::Apart,
    })
}

pub fn is_story_length_limit_error(err: &str) -> bool {
    matches!(err,
        "Story text exceeds 4 MiB admission" | "Story exceeds 16 MiB admission"
        | "story text limit" | "story exceeds 16 MiB" | "story text exceeds 4 MiB")
}
