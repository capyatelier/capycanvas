use crate::api::ComposeError;
use icu_properties::{
    CodePointMapData, CodePointSetData, PropertyNamesShort,
    props::{BidiClass, BidiMirroringGlyph, BidiPairedBracketType, EmojiPresentation, GeneralCategory, Script},
};
use layer_core::authored::text::{
    BreakRules, KoreanBreaks, ParagraphStyle, Span, SpanBody, Story, Tag4, TextDirection, TextRange,
};
use parlance::{BaseDirection, Language, LineBreak, WordBreak};
use parley_engine::{Analysis, AnalysisDataSources, AnalysisOptions, Analyzer, LineBreakConfig};
use std::ops::Range;
use std::sync::Arc;

type ScriptChunk = (usize, usize, Option<Script>, Option<Arc<str>>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BreakKind {
    Forbidden,
    Emergency,
    Allowed,
    Hard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScalarRow {
    pub ch: char,
    pub local_start: usize,
    pub local_end: usize,
    pub story_start: usize,
    pub story_end: usize,
    pub char_style: usize,
    pub raw_script: Script,
    pub resolved_script: Script,
    pub script_tag: Tag4,
    pub bidi_level: u8,
    pub is_grapheme_start: bool,
    pub is_word_boundary: bool,
    pub is_soft_wrap: bool,
    pub is_control: bool,
    pub is_default_ignorable: bool,
    pub is_emoji: bool,
    pub is_emoji_presentation: bool,
    pub is_emoji_modifier: bool,
    pub is_emoji_modifier_base: bool,
    pub is_variation_selector: bool,
    pub is_region_indicator: bool,
    pub contributes_to_shaping: bool,
    pub is_tab: bool,
    pub is_hard_break: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpanEvent {
    pub mark: u64,
    pub span_index: usize,
    pub local_start: usize,
    pub local_end: usize,
}

#[derive(Clone, Debug)]
pub struct Paragraph {
    pub index: usize,
    pub story_start: usize,
    pub story_end: usize,
    pub text: String,
    pub para_style: usize,
    pub insertion_style: usize,
    pub paragraph_level: u8,
    pub scalars: Vec<ScalarRow>,
    pub breaks: Vec<BreakKind>,
    pub treatments: Vec<SpanEvent>,
    pub pairs: Vec<SpanEvent>,
    pub uprights: Vec<SpanEvent>,
    pub readings: Vec<SpanEvent>,
}

#[derive(Clone, Debug, Default)]
pub struct AnalyzedStory {
    pub paragraphs: Vec<Paragraph>,
}

pub(crate) struct Boundaries { pub paragraphs: Vec<TextRange>, pub words: Vec<u64>, pub graphemes: Vec<u64> }
impl Boundaries {
    pub fn of(paragraphs: &[Paragraph], story_len: u64) -> Self {
        let mut found = Self { paragraphs: Vec::with_capacity(paragraphs.len()), words: vec![0], graphemes: vec![0] };
        let push_uniq = |v: &mut Vec<u64>, x: u64| if v.last() != Some(&x) { v.push(x); };
        for p in paragraphs {
            found.paragraphs.push(TextRange::new(p.story_start as u64, (p.story_end - p.story_start) as u64));
            for s in &p.scalars {
                if s.is_grapheme_start { push_uniq(&mut found.graphemes, s.story_start as u64); }
                if s.is_word_boundary { push_uniq(&mut found.words, s.story_start as u64); }
            }
            push_uniq(&mut found.graphemes, p.story_end as u64);
            push_uniq(&mut found.words, p.story_end as u64);
        }
        push_uniq(&mut found.graphemes, story_len);
        push_uniq(&mut found.words, story_len);
        found
    }
}

pub fn is_emoji_by_itself(letter: char) -> bool { CodePointSetData::new::<EmojiPresentation>().contains(letter) }

pub fn script_to_tag4(script: Script) -> Tag4 {
    let names = PropertyNamesShort::<Script>::new();
    if let Some(s) = names.get(script)
        && s.len() == 4
    {
        let b = s.as_bytes();
        return Tag4([b[0], b[1], b[2], b[3]]);
    }
    Tag4(*b"Zyyy")
}

pub fn script_for_language(lang: &str) -> Script {
    let primary = lang.split('-').next().unwrap_or("und");
    for subtag in lang.split('-').skip(1) {
        if subtag.len() == 4 {
            match subtag.to_ascii_lowercase().as_str() {
                "arab" | "aran" => return Script::Arabic,
                "hebr" => return Script::Hebrew,
                "hani" | "hans" | "hant" => return Script::Han,
                "hira" => return Script::Hiragana,
                "kana" => return Script::Katakana,
                "hang" | "jamo" => return Script::Hangul,
                "cyrl" => return Script::Cyrillic,
                "grek" => return Script::Greek,
                "thai" => return Script::Thai,
                "deva" => return Script::Devanagari,
                "latn" => return Script::Latin,
                "mong" => return Script::Mongolian,
                _ => {}
            }
        }
    }
    match primary {
        "ja" => Script::Hiragana,
        "zh" => Script::Han,
        "ko" => Script::Hangul,
        "ar" | "fa" | "ur" | "ps" | "sd" | "ku" => Script::Arabic,
        "he" | "iw" | "yi" => Script::Hebrew,
        "ru" | "uk" | "bg" | "sr" | "be" | "mk" | "kk" | "mn" => Script::Cyrillic,
        "el" => Script::Greek,
        "th" => Script::Thai,
        "hi" | "mr" | "ne" | "sa" => Script::Devanagari,
        _ => Script::Latin,
    }
}

fn is_cjk_punctuation(ch: char) -> bool {
    let c = ch as u32;
    matches!(
        c,
        0x3000..=0x303F | 0xFE10..=0xFE1F | 0xFE30..=0xFE4F | 0xFF01..=0xFF0F
            | 0xFF1A..=0xFF20 | 0xFF3B..=0xFF40 | 0xFF5B..=0xFF65
    )
}

fn is_opener_ban(ch: char) -> bool {
    matches!(
        ch,
        '(' | '[' | '{' | '‘' | '“' | '〈' | '《' | '「' | '『' | '【' | '〔' | '〖' | '〘' | '〚'
            | '（' | '［' | '｛' | '｟' | '｢' | '«' | '‹'
    )
}

fn is_closer_ban(ch: char) -> bool {
    matches!(
        ch,
        ')' | ']' | '}' | '’' | '”' | '〉' | '》' | '」' | '』' | '】' | '〕' | '〗' | '〙' | '〛'
            | '）' | '］' | '｝' | '｠' | '｣' | '»' | '›' | '、' | '。' | '，' | '．' | '！' | '？'
            | '：' | '；' | '｡' | '､' | '・' | '･' | 'ヽ' | 'ヾ' | 'ゝ' | 'ゞ' | '々' | '〻'
    )
}

fn is_strict_japanese_no_line_head(ch: char) -> bool {
    matches!(
        ch,
        'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'っ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ' | 'ゕ' | 'ゖ'
            | 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ッ' | 'ャ' | 'ュ' | 'ョ' | 'ヮ' | 'ヵ' | 'ヶ'
            | 'ㇰ' | 'ㇱ' | 'ㇲ' | 'ㇳ' | 'ㇴ' | 'ㇵ' | 'ㇶ' | 'ㇷ' | 'ㇸ' | 'ㇹ' | 'ㇺ' | 'ㇻ'
            | 'ㇼ' | 'ㇽ' | 'ㇾ' | 'ㇿ' | 'ー' | 'ｰ' | '‐' | '゠' | '–' | '〜' | '～'
    )
}

fn is_paired_inseparable_punctuation(prev: char, curr: char) -> bool {
    matches!(
        (prev, curr),
        ('…', '…') | ('‥', '‥') | ('—', '—') | ('―', '―') | ('─', '─')
    )
}

fn is_hangul_char(ch: char) -> bool {
    let c = ch as u32;
    matches!(
        c,
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7AF | 0xD7B0..=0xD7FF
    )
}

fn is_isolate_initiator(ch: char) -> bool {
    matches!(ch, '\u{2066}' | '\u{2067}' | '\u{2068}')
}

fn is_isolate_terminator(ch: char) -> bool {
    ch == '\u{2069}'
}

fn parse_parlance_language(tag: &str) -> Option<Language> {
    if let Ok(lang) = Language::parse(tag) {
        return Some(lang);
    }
    let primary = tag.split('-').next()?;
    Language::parse(primary).ok()
}

fn resolve_line_break_mode(rules: BreakRules, lang: &str) -> LineBreak {
    match rules {
        BreakRules::Auto => {
            if lang == "ja" || lang.starts_with("ja-") {
                LineBreak::Strict
            } else {
                LineBreak::Normal
            }
        }
        BreakRules::Strict => LineBreak::Strict,
        BreakRules::Normal => LineBreak::Normal,
        BreakRules::Loose => LineBreak::Loose,
    }
}

fn is_strict_japanese(rules: BreakRules, lang: &str) -> bool {
    match rules {
        BreakRules::Strict => true,
        BreakRules::Auto => lang == "ja" || lang.starts_with("ja-"),
        BreakRules::Normal | BreakRules::Loose => false,
    }
}

pub fn paragraph_is_rtl(text: &str, direction: Option<TextDirection>) -> bool {
    match direction.unwrap_or(TextDirection::Auto) {
        TextDirection::Ltr => false,
        TextDirection::Rtl => true,
        TextDirection::Auto => {
            let classes = CodePointMapData::<BidiClass>::new();
            let mut isolate_depth = 0usize;
            for ch in text.chars() {
                if is_isolate_initiator(ch) {
                    isolate_depth += 1;
                    continue;
                }
                if is_isolate_terminator(ch) {
                    isolate_depth = isolate_depth.saturating_sub(1);
                    continue;
                }
                if isolate_depth > 0 {
                    continue;
                }
                match classes.get(ch) {
                    BidiClass::LeftToRight => return false,
                    BidiClass::RightToLeft | BidiClass::ArabicLetter => return true,
                    _ => {}
                }
            }
            false
        }
    }
}

pub fn story_paragraph_bounds(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (idx, b) in text.bytes().enumerate() {
        if b == b'\n' {
            out.push((start, idx + 1));
            start = idx + 1;
        }
    }
    out.push((start, text.len()));
    out
}

pub(crate) fn build_char_style_lookup(story: &Story) -> Result<Vec<(usize, usize, usize)>, ComposeError> {
    let mut out = Vec::with_capacity(story.runs.len());
    let mut pos = 0usize;
    for &(len, style_idx) in story.runs.iter() {
        let len = usize::try_from(len).map_err(|_| ComposeError::InvalidStory("Run length overflow"))?;
        let end = pos.checked_add(len).ok_or(ComposeError::InvalidStory("Run offset overflow"))?;
        if end > story.text.len() || !story.text.is_char_boundary(end) {
            return Err(ComposeError::InvalidStory("Run exceeds story text or splits scalar"));
        }
        let s_idx = usize::try_from(style_idx).map_err(|_| ComposeError::InvalidStory("Char style index overflow"))?;
        if s_idx >= story.chars.len() {
            return Err(ComposeError::InvalidStory("Char style index out of bounds"));
        }
        out.push((pos, end, s_idx));
        pos = end;
    }
    if pos != story.text.len() {
        return Err(ComposeError::InvalidStory("Runs do not cover story text"));
    }
    Ok(out)
}

fn style_at_byte(runs: &[(usize, usize, usize)], byte: usize) -> usize {
    let idx = runs.partition_point(|&(_, end, _)| end <= byte);
    runs.get(idx).map_or(0, |&(_, _, style)| style)
}

fn resolve_scripts(scalars: &mut [ScalarRow], fallback_script: Script) {
    let brackets = CodePointMapData::<BidiMirroringGlyph>::new();
    let mut isolate_depth = 0usize;
    let mut strong_stack: Vec<Option<Script>> = vec![None];
    let mut bracket_stack: Vec<(usize, usize, char)> = Vec::new();

    for i in 0..scalars.len() {
        let ch = scalars[i].ch;
        if is_isolate_initiator(ch) {
            isolate_depth += 1;
            strong_stack.push(None);
            continue;
        }
        if is_isolate_terminator(ch) {
            if isolate_depth > 0 {
                isolate_depth -= 1;
                strong_stack.pop();
            }
            continue;
        }
        let raw = scalars[i].raw_script;
        if raw == Script::Inherited {
            if let Some(prev) = strong_stack.last().copied().flatten() {
                scalars[i].resolved_script = prev;
            }
            continue;
        }
        if raw == Script::Common {
            let bmg = brackets.get(ch);
            match bmg.paired_bracket_type {
                BidiPairedBracketType::Open => {
                    let close_ch = bmg.mirroring_glyph.unwrap_or(ch);
                    bracket_stack.push((isolate_depth, i, close_ch));
                }
                BidiPairedBracketType::Close => {
                    if let Some(pos) = bracket_stack
                        .iter()
                        .rposition(|&(d, _, expected)| d == isolate_depth && expected == ch)
                    {
                        let (_, open_idx, _) = bracket_stack.remove(pos);
                        if let Some(s) = strong_stack.last().copied().flatten() {
                            scalars[open_idx].resolved_script = s;
                            scalars[i].resolved_script = s;
                        }
                    }
                }
                BidiPairedBracketType::None | _ => {}
            }
            if let Some(prev) = strong_stack.last().copied().flatten() {
                scalars[i].resolved_script = prev;
            }
            continue;
        }
        scalars[i].resolved_script = raw;
        if let Some(slot) = strong_stack.last_mut() {
            *slot = Some(raw);
        }
    }

    let mut next_strong: Option<Script> = None;
    for row in scalars.iter_mut().rev() {
        if is_isolate_initiator(row.ch) || is_isolate_terminator(row.ch) {
            next_strong = None;
            continue;
        }
        if row.resolved_script != Script::Common && row.resolved_script != Script::Inherited {
            next_strong = Some(row.resolved_script);
        } else if let Some(ns) = next_strong {
            row.resolved_script = ns;
        } else if is_cjk_punctuation(row.ch) {
            row.resolved_script = match fallback_script {
                Script::Hiragana | Script::Katakana | Script::Hangul | Script::Han => fallback_script,
                _ => Script::Han,
            };
        } else {
            row.resolved_script = fallback_script;
        }
    }

    for row in scalars.iter_mut() {
        row.script_tag = script_to_tag4(row.resolved_script);
    }
}

pub fn analyze_story(
    story: &Story,
    analyzer: &mut Analyzer,
    analysis: &mut Analysis,
) -> Result<AnalyzedStory, ComposeError> {
    let bounds = story_paragraph_bounds(&story.text);
    if story.para_rows.len() != bounds.len() {
        return Err(ComposeError::InvalidStory("Paragraph row count does not match LFs"));
    }
    let runs = build_char_style_lookup(story)?;
    let mut paragraphs = Vec::with_capacity(bounds.len());
    for (p_idx, &(story_start, story_end)) in bounds.iter().enumerate() {
        let (p_style_u64, ins_style_u64) = story.para_rows[p_idx];
        let para_style = usize::try_from(p_style_u64)
            .ok()
            .filter(|&i| i < story.paragraphs.len())
            .ok_or(ComposeError::InvalidStory("Paragraph style index out of bounds"))?;
        let insertion_style = usize::try_from(ins_style_u64)
            .ok()
            .filter(|&i| i < story.chars.len())
            .ok_or(ComposeError::InvalidStory("Insertion char style index out of bounds"))?;
        let para = analyze_paragraph(
            story,
            p_idx,
            story_start,
            story_end,
            para_style,
            insertion_style,
            &runs,
            analyzer,
            analysis,
        );
        paragraphs.push(para);
    }
    Ok(AnalyzedStory { paragraphs })
}

#[allow(clippy::too_many_arguments)]
pub fn analyze_paragraph(
    story: &Story,
    index: usize,
    story_start: usize,
    story_end: usize,
    para_style: usize,
    insertion_style: usize,
    runs: &[(usize, usize, usize)],
    analyzer: &mut Analyzer,
    analysis: &mut Analysis,
) -> Paragraph {
    let text = &story.text[story_start..story_end];
    let p: &ParagraphStyle = &story.paragraphs[para_style];
    let ins_lang_raw = story.chars[insertion_style]
        .language
        .as_deref()
        .unwrap_or("und");
    let ins_lang = ins_lang_raw.to_ascii_lowercase();
    let break_rules = p.break_rules.unwrap_or(BreakRules::Auto);
    let korean_breaks = p.korean_breaks.unwrap_or(KoreanBreaks::Words);
    let base_direction = match p.direction.unwrap_or(TextDirection::Auto) {
        TextDirection::Auto => BaseDirection::Auto,
        TextDirection::Ltr => BaseDirection::Ltr,
        TextDirection::Rtl => BaseDirection::Rtl,
    };

    let mut lb_ranges: Vec<(Range<usize>, LineBreakConfig)> = Vec::new();
    let mut seg_start: Option<usize> = None;
    let mut seg_cfg: Option<LineBreakConfig> = None;

    for (local_off, ch) in text.char_indices() {
        let story_off = story_start + local_off;
        let c_idx = style_at_byte(runs, story_off);
        let run_lang = story.chars[c_idx]
            .language
            .as_deref()
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| ins_lang.clone());
        let lb = resolve_line_break_mode(break_rules, &run_lang);
        let wb = if is_hangul_char(ch) {
            match korean_breaks {
                KoreanBreaks::Words => WordBreak::KeepAll,
                KoreanBreaks::Syllables => WordBreak::Normal,
            }
        } else {
            WordBreak::Normal
        };
        let cfg = LineBreakConfig {
            word_break: wb,
            line_break: lb,
            language: parse_parlance_language(&run_lang),
        };
        let end = local_off + ch.len_utf8();
        match (seg_start, seg_cfg) {
            (Some(s), Some(prev)) if prev == cfg => {
                if let Some(last) = lb_ranges.last_mut() {
                    last.0 = s..end;
                }
            }
            _ => {
                seg_start = Some(local_off);
                seg_cfg = Some(cfg);
                lb_ranges.push((local_off..end, cfg));
            }
        }
    }

    let options = AnalysisOptions {
        base_direction,
        line_break: &lb_ranges,
        ..AnalysisOptions::default()
    };
    analyzer.analyze(text, &options, analysis, &AnalysisDataSources::default());

    let paragraph_level = analysis.paragraph_level().to_u8();
    let char_info = analysis.char_info();
    let bidi_levels = analysis.bidi_levels();
    let mut scalars = Vec::with_capacity(char_info.len());

    for (idx, (local_start, ch)) in text.char_indices().enumerate() {
        let local_end = local_start + ch.len_utf8();
        let story_off = story_start + local_start;
        let char_style = style_at_byte(runs, story_off);
        let info = char_info[idx];
        let bidi_level = bidi_levels
            .get(idx)
            .map_or(0, |lvl| lvl.to_u8());
        let is_tab = ch == '\t';
        let is_hard_break = ch == '\n' || ch == '\u{2028}';
        scalars.push(ScalarRow {
            ch,
            local_start,
            local_end,
            story_start: story_off,
            story_end: story_start + local_end,
            char_style,
            raw_script: info.script,
            resolved_script: info.script,
            script_tag: Tag4(*b"Zyyy"),
            bidi_level,
            is_grapheme_start: info.is_grapheme_start(),
            is_word_boundary: info.is_word_boundary(),
            is_soft_wrap: info.is_soft_wrap_opportunity(),
            is_control: info.is_control(),
            is_default_ignorable: info.is_default_ignorable(),
            is_emoji: info.is_emoji(),
            is_emoji_presentation: info.is_emoji_presentation(),
            is_emoji_modifier: info.is_emoji_modifier(),
            is_emoji_modifier_base: info.is_emoji_modifier_base(),
            is_variation_selector: info.is_variation_selector(),
            is_region_indicator: info.is_region_indicator(),
            contributes_to_shaping: info.contributes_to_shaping(),
            is_tab,
            is_hard_break,
        });
    }

    let fallback_script = script_for_language(&ins_lang);
    resolve_scripts(&mut scalars, fallback_script);

    let mut breaks = vec![BreakKind::Forbidden; scalars.len() + 1];
    let gc_map = CodePointMapData::<GeneralCategory>::new();
    for i in 1..scalars.len() {
        let prev = &scalars[i - 1];
        let curr = &scalars[i];

        if prev.is_hard_break {
            breaks[i] = BreakKind::Hard;
            continue;
        }
        if !curr.is_grapheme_start {
            breaks[i] = BreakKind::Forbidden;
            continue;
        }

        let mut kind = if curr.is_soft_wrap || prev.is_tab {
            BreakKind::Allowed
        } else {
            BreakKind::Emergency
        };

        if korean_breaks == KoreanBreaks::Syllables
            && is_hangul_char(prev.ch)
            && is_hangul_char(curr.ch)
        {
            kind = BreakKind::Allowed;
        }

        let curr_lang = story.chars[curr.char_style]
            .language
            .as_deref()
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| ins_lang.clone());

        if is_opener_ban(prev.ch) || is_closer_ban(curr.ch) {
            kind = BreakKind::Forbidden;
        }
        if is_strict_japanese(break_rules, &curr_lang) && is_strict_japanese_no_line_head(curr.ch) {
            kind = BreakKind::Forbidden;
        }
        if is_paired_inseparable_punctuation(prev.ch, curr.ch) {
            kind = BreakKind::Forbidden;
        }
        if gc_map.get(curr.ch) == GeneralCategory::NonspacingMark
            || gc_map.get(curr.ch) == GeneralCategory::SpacingMark
            || gc_map.get(curr.ch) == GeneralCategory::EnclosingMark
        {
            kind = BreakKind::Forbidden;
        }

        breaks[i] = kind;
    }
    if let Some(last) = scalars.last() {
        breaks[scalars.len()] = if last.is_hard_break {
            BreakKind::Hard
        } else {
            BreakKind::Allowed
        };
    }

    let mut treatments = Vec::new();
    let mut pairs = Vec::new();
    let mut uprights = Vec::new();
    let mut readings = Vec::new();

    for (span_index, sp) in story.spans.iter().enumerate() {
        collect_span_event(
            sp,
            span_index,
            story_start,
            story_end,
            &mut treatments,
            &mut pairs,
            &mut uprights,
            &mut readings,
        );
    }

    Paragraph {
        index,
        story_start,
        story_end,
        text: text.to_string(),
        para_style,
        insertion_style,
        paragraph_level,
        scalars,
        breaks,
        treatments,
        pairs,
        uprights,
        readings,
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_span_event(
    sp: &Span,
    span_index: usize,
    para_start: usize,
    para_end: usize,
    treatments: &mut Vec<SpanEvent>,
    pairs: &mut Vec<SpanEvent>,
    uprights: &mut Vec<SpanEvent>,
    readings: &mut Vec<SpanEvent>,
) {
    let s = sp.range.start as usize;
    let e = s.saturating_add(sp.range.len as usize);
    let a = s.max(para_start);
    let b = e.min(para_end);
    if a >= b {
        return;
    }
    let event = SpanEvent {
        mark: sp.mark,
        span_index,
        local_start: a - para_start,
        local_end: b - para_start,
    };
    match &sp.body {
        SpanBody::Treatment(_) => treatments.push(event),
        SpanBody::Pair(_) => pairs.push(event),
        SpanBody::Upright(_) => uprights.push(event),
        SpanBody::Reading(_) => readings.push(event),
        SpanBody::Pen(_) | SpanBody::Fit(_) => {}
    }
}

pub fn story_grapheme_ranges(story: &Story) -> Vec<(usize, usize)> {
    let mut analyzer = Analyzer::new();
    let mut analysis = Analysis::new();
    let mut out = Vec::new();
    if let Ok(analyzed) = analyze_story(story, &mut analyzer, &mut analysis) {
        for para in &analyzed.paragraphs {
            let mut cur_start: Option<usize> = None;
            let mut cur_end = 0usize;
            for sc in &para.scalars {
                if sc.is_hard_break {
                    if let Some(s) = cur_start.take() {
                        out.push((s, cur_end));
                    }
                    continue;
                }
                if sc.is_grapheme_start || cur_start.is_none() {
                    if let Some(s) = cur_start.take() {
                        out.push((s, cur_end));
                    }
                    cur_start = Some(sc.story_start);
                }
                cur_end = sc.story_end;
            }
            if let Some(s) = cur_start {
                out.push((s, cur_end));
            }
        }
    } else {
        for (i, ch) in story.text.char_indices() {
            if !matches!(ch, '\n' | '\r' | '\u{2028}') {
                out.push((i, i + ch.len_utf8()));
            }
        }
    }
    out
}

pub fn language_uses_script(language: &str, script: Script) -> bool {
    let lower = language.to_ascii_lowercase();
    let mut parts = lower.split('-');
    let primary = parts.next().unwrap_or("");
    for subtag in parts {
        if subtag.len() == 4 && subtag.bytes().all(|b| b.is_ascii_alphabetic()) {
            return match subtag {
                "latn" => script == Script::Latin,
                "hans" | "hani" => matches!(script, Script::Han | Script::Latin),
                "hant" => matches!(script, Script::Han | Script::Bopomofo | Script::Latin),
                "jpan" => matches!(script, Script::Han | Script::Hiragana | Script::Katakana | Script::Latin),
                "kore" => matches!(script, Script::Hangul | Script::Han | Script::Latin),
                "cyrl" => script == Script::Cyrillic,
                "arab" | "aran" => script == Script::Arabic,
                "hebr" => script == Script::Hebrew,
                "thai" => script == Script::Thai,
                "grek" => script == Script::Greek,
                "deva" => script == Script::Devanagari,
                "mong" => script == Script::Mongolian,
                "hira" => script == Script::Hiragana,
                "kana" => script == Script::Katakana,
                "hang" => script == Script::Hangul,
                "bopo" => script == Script::Bopomofo,
                _ => false,
            };
        }
    }
    match primary {
        "ja" => matches!(script, Script::Han | Script::Hiragana | Script::Katakana | Script::Latin),
        "zh" => matches!(script, Script::Han | Script::Bopomofo | Script::Latin),
        "ko" => matches!(script, Script::Hangul | Script::Han | Script::Latin),
        "ar" | "fa" | "ur" | "ps" | "sd" | "ku" => script == Script::Arabic,
        "he" | "iw" | "yi" => script == Script::Hebrew,
        "ru" | "uk" | "bg" | "sr" | "be" | "mk" | "kk" | "mn" => script == Script::Cyrillic,
        "el" => script == Script::Greek,
        "th" => script == Script::Thai,
        "hi" | "mr" | "ne" | "sa" => script == Script::Devanagari,
        "en" | "es" | "pt" | "id" | "fr" | "de" | "vi" | "tr" | "it" | "nl" | "pl" | "sv" | "da"
        | "nb" | "nn" | "no" | "fi" | "cs" | "sk" | "hu" | "ro" | "hr" | "sl" | "ca" | "eu"
        | "gl" | "ms" | "tl" | "fil" | "sw" | "af" | "az" | "et" | "lv" | "lt" | "is" | "ga"
        | "cy" | "sq" | "bs" | "mt" => script == Script::Latin,
        _ => false,
    }
}

fn default_language_for_script(script: Script, has_kana: bool) -> Option<&'static str> {
    match script {
        Script::Hiragana | Script::Katakana => Some("ja"),
        Script::Hangul => Some("ko"),
        Script::Bopomofo => Some("zh-hant"),
        Script::Thai => Some("th"),
        Script::Hebrew => Some("he"),
        Script::Han if has_kana => Some("ja"),
        _ => None,
    }
}

fn is_neutral_script(script: Script) -> bool {
    matches!(script, Script::Common | Script::Inherited | Script::Unknown)
}

fn is_kana_script(script: Script) -> bool {
    matches!(script, Script::Hiragana | Script::Katakana)
}

pub fn run_language_at(story: &Story, byte: usize) -> Option<&str> {
    let mut pos = 0usize;
    for &(len, ci) in story.runs.iter() {
        let next = pos + len as usize;
        if byte >= pos && byte < next {
            return story.chars.get(ci as usize).and_then(|c| c.language.as_deref());
        }
        pos = next;
    }
    None
}

fn paragraph_bounds_at(text: &str, byte: usize) -> (usize, usize) {
    let b = byte.min(text.len());
    let start = text[..b].rfind('\n').map_or(0, |i| i + 1);
    let end = text[b..].find('\n').map_or(text.len(), |i| b + i);
    (start, end)
}

fn neighbor_lang_before(story: &Story, byte: usize) -> Option<&str> {
    let scripts = CodePointMapData::<Script>::new();
    let (p_start, _) = paragraph_bounds_at(&story.text, byte);
    let b = byte.min(story.text.len());
    if !story.text.is_char_boundary(b) || b <= p_start {
        return None;
    }
    for (rel, ch) in story.text[p_start..b].char_indices().rev() {
        if !is_neutral_script(scripts.get(ch)) {
            return run_language_at(story, p_start + rel);
        }
    }
    story.text[p_start..b]
        .char_indices()
        .next_back()
        .and_then(|(rel, _)| run_language_at(story, p_start + rel))
}

fn neighbor_lang_after(story: &Story, byte: usize) -> Option<&str> {
    let scripts = CodePointMapData::<Script>::new();
    let (_, p_end) = paragraph_bounds_at(&story.text, byte);
    let b = byte.min(story.text.len());
    if !story.text.is_char_boundary(b) || b >= p_end {
        return None;
    }
    for (rel, ch) in story.text[b..p_end].char_indices() {
        if !is_neutral_script(scripts.get(ch)) {
            return run_language_at(story, b + rel);
        }
    }
    run_language_at(story, b)
}

pub fn apply_typed_languages(
    before_story: &Story,
    start: usize,
    end: usize,
    mut story: Story,
    written: usize,
    caret_lang: Option<&str>,
    app_lang: &str,
) -> Result<Story, &'static str> {
    if written == 0 {
        return Ok(story);
    }
    let ins_start = start.min(story.text.len());
    let ins_end = (start + written).min(story.text.len());
    if ins_start >= ins_end
        || !story.text.is_char_boundary(ins_start)
        || !story.text.is_char_boundary(ins_end)
    {
        return Ok(story);
    }

    let scripts = CodePointMapData::<Script>::new();
    let app = (!app_lang.is_empty() && !app_lang.eq_ignore_ascii_case("und")).then_some(app_lang);
    let before_lang = neighbor_lang_before(before_story, start);
    let after_lang = neighbor_lang_after(before_story, end);
    let input_has_kana = story.text[ins_start..ins_end]
        .chars()
        .any(|ch| is_kana_script(scripts.get(ch)));

    let mut lang_edits: Vec<(usize, usize, Option<Arc<str>>)> = Vec::new();
    let mut para_first_lang: Vec<(usize, Arc<str>)> = Vec::new();
    let mut kana_para_starts: Vec<usize> = Vec::new();

    let mut seg_start = ins_start;
    while seg_start < ins_end {
        let rel_nl = story.text[seg_start..ins_end].find('\n');
        let seg_end = rel_nl.map_or(ins_end, |off| seg_start + off);
        let nl_end = rel_nl.map_or(seg_end, |_| seg_end + 1);
        let p_before = if seg_start == ins_start { before_lang } else { None };
        let p_after = if seg_end == ins_end { after_lang } else { None };

        if seg_start < seg_end {
            let (p_start, p_end) = paragraph_bounds_at(&story.text, seg_start);
            let para_has_kana = story.text[p_start..p_end]
                .chars()
                .any(|ch| is_kana_script(scripts.get(ch)));
            if story.text[seg_start..seg_end]
                .chars()
                .any(|ch| is_kana_script(scripts.get(ch)))
            {
                kana_para_starts.push(p_start);
            }
            let has_kana = input_has_kana || para_has_kana;
            let candidates = [caret_lang, p_before, p_after, app];

            let mut chunks: Vec<ScriptChunk> = Vec::new();
            for (rel, ch) in story.text[seg_start..seg_end].char_indices() {
                let cs = seg_start + rel;
                let ce = cs + ch.len_utf8();
                let sc = scripts.get(ch);
                let key = (!is_neutral_script(sc)).then_some(sc);
                if let Some(last) = chunks.last_mut()
                    && last.2 == key
                {
                    last.1 = ce;
                } else {
                    chunks.push((cs, ce, key, None));
                }
            }

            let mut any_scripted = false;
            for chunk in &mut chunks {
                if let Some(sc) = chunk.2 {
                    any_scripted = true;
                    let picked = candidates
                        .into_iter()
                        .flatten()
                        .find(|tag| language_uses_script(tag, sc))
                        .or_else(|| default_language_for_script(sc, has_kana));
                    chunk.3 = picked.map(|s| Arc::from(s.to_ascii_lowercase()));
                }
            }

            for i in 0..chunks.len() {
                if chunks[i].2.is_some() {
                    continue;
                }
                let beside = chunks[..i]
                    .iter()
                    .rev()
                    .find(|c| c.2.is_some())
                    .and_then(|c| c.3.clone())
                    .or_else(|| {
                        chunks[i + 1..]
                            .iter()
                            .find(|c| c.2.is_some())
                            .and_then(|c| c.3.clone())
                    })
                    .or_else(|| {
                        if any_scripted {
                            None
                        } else {
                            caret_lang
                                .or(p_before)
                                .or(p_after)
                                .map(|s| Arc::from(s.to_ascii_lowercase()))
                        }
                    });
                chunks[i].3 = beside;
            }

            if nl_end > seg_end
                && let Some(last) = chunks.last_mut()
            {
                last.1 = nl_end;
            }
            if let Some(first) = chunks.iter().find_map(|c| c.3.clone()) {
                para_first_lang.push((p_start, first));
            }
            for (cs, ce, _, lang) in chunks {
                if let Some(last) = lang_edits.last_mut()
                    && last.1 == cs
                    && last.2 == lang
                {
                    last.1 = ce;
                } else {
                    lang_edits.push((cs, ce, lang));
                }
            }
        } else if nl_end > seg_end {
            let nl_lang = caret_lang
                .or(p_before)
                .map(|s| Arc::from(s.to_ascii_lowercase()));
            if let Some(last) = lang_edits.last_mut()
                && last.1 == seg_start
                && last.2 == nl_lang
            {
                last.1 = nl_end;
            } else {
                lang_edits.push((seg_start, nl_end, nl_lang));
            }
        }
        seg_start = nl_end;
    }

    for (cs, ce, lang) in lang_edits {
        story = story.restyle_chars(cs, ce, |c, _| c.language = lang.clone())?;
    }

    let ja: Arc<str> = Arc::from("ja");
    for p_start in kana_para_starts {
        let (ps, pe) = paragraph_bounds_at(&story.text, p_start);
        let mut han_ranges: Vec<(usize, usize)> = Vec::new();
        let mut pos = 0usize;
        for &(len, ci) in story.runs.iter() {
            let next = pos + len as usize;
            if next > ps
                && pos < pe
                && story
                    .chars
                    .get(ci as usize)
                    .is_some_and(|c| c.language.is_none())
            {
                let rs = pos.max(ps);
                let re = next.min(pe);
                let mut cur: Option<(usize, usize)> = None;
                for (rel, ch) in story.text[rs..re].char_indices() {
                    let cs = rs + rel;
                    let ce = cs + ch.len_utf8();
                    if scripts.get(ch) == Script::Han {
                        match &mut cur {
                            Some((_, end_ref)) => *end_ref = ce,
                            None => cur = Some((cs, ce)),
                        }
                    } else if let Some(r) = cur.take() {
                        han_ranges.push(r);
                    }
                }
                if let Some(r) = cur {
                    han_ranges.push(r);
                }
            }
            pos = next;
        }
        for (hs, he) in han_ranges {
            story = story.restyle_chars(hs, he, |c, _| {
                if c.language.is_none() {
                    c.language = Some(ja.clone());
                }
            })?;
        }
    }

    for (p_start, lang) in para_first_lang {
        story = story.restyle_chars(p_start, p_start, |c, _| {
            if c.language.is_none() {
                c.language = Some(lang.clone());
            }
        })?;
    }

    Ok(story)
}
