use super::*;
use super::effects::{PropertyControl, PropertyKind};
use super::text_layout_queue::{TextChange, TextEditMode};
use super::text_letter_properties::{PAIR_KERN_STEP_EM, PAIR_KERNING, PairKernSnapshot, letter_rows, mixed_label};
use super::text_letters::{LetterAdjustment, fill_style_for_color, letter_adjustment, letter_paint_color};
use super::text_look::{Shown, overlapping_char_styles, resolve_align};
use super::vector_properties::{OutlineSpec, edit_stroke_property, outline_values, push_outline_controls};
use crate::{font_replacements::{MissingFont, device_font_note, is_renamed_font, use_original_font}, fonts::{Emphasis, FontShelf, drawn_by}};
use layer_core::{
    EffectValue,
    authored::{
        OccurrenceHandle,
        text::{
            BlockAlign, BoxSizing, CharStyle, Emphasis as CharEmphasis, EmphasisKind,
            EmphasisSide, FontDescriptor, Frame as TextFrame, FrameKind, HangingStops, Length,
            LineBreaks, ParagraphStyle, PunctuationWidth, ReadingLayout, ReadingSide, ResultMode,
            SpanBody, Story, TextAlign, TextCase, TextDirection, TextItem, TextPosition, TextResult,
            TextState, WritingMode, canon_f64,
        },
        vector::{ItemId, Join, Paint, Stroke},
    },
    color::RgbColor,
};
use layer_text::{
    FontSource,
    analyze::paragraph_is_rtl,
    east_asian::{is_east_asian_char, story_default_gap_beside_latin_em},
    fonts::{ReplacedFont, replaced_font_uses},
    metrics::resolve_length,
};
use std::{collections::BTreeSet, sync::Arc};

const TEXT_FONT: &str = "text_font";
pub(super) const TEXT_ORIGINAL_FONT: &str = "text_original_font";
const TEXT_BOLD: &str = "text_bold";
const TEXT_ITALIC: &str = "text_italic";
const TEXT_SIZE: &str = "text_size";
const TEXT_COLOR: &str = "text_color";
const TEXT_OUTLINE: &str = "text_outline";
const TEXT_OUTLINE_COLOR: &str = "text_outline_color";
const TEXT_OUTLINE_WIDTH: &str = "text_outline_width";
const TEXT_OUTLINE_CORNERS: &str = "text_outline_corners";
const TEXT_OUTLINE_MITER: &str = "text_outline_miter_limit";
const TEXT_TRACKING: &str = "text_tracking";
const TEXT_LEADING_AUTO: &str = "text_leading_auto";
const TEXT_LEADING: &str = "text_leading";
const TEXT_SCALE_X: &str = "text_scale_x";
const TEXT_SCALE_Y: &str = "text_scale_y";
const TEXT_BASELINE: &str = "text_baseline";
const TEXT_CASE: &str = "text_case";
const TEXT_POSITION: &str = "text_position";
const TEXT_UNDERLINE: &str = "text_underline";
const TEXT_STRIKE: &str = "text_strike";
const TEXT_LANGUAGE: &str = "text_language";
const TEXT_EMPHASIS_DOTS: &str = "text_emphasis_dots";
const TEXT_READING: &str = "text_reading";
const TEXT_READING_SIDE: &str = "text_reading_side";
const TEXT_READING_SIZE: &str = "text_reading_size";

const TEXT_FLOW: &str = "text_flow";
const TEXT_ALIGN: &str = "text_align";
const TEXT_LAST_LINE: &str = "text_last_line";
const TEXT_FIRST_INDENT: &str = "text_first_indent";
const TEXT_START_INDENT: &str = "text_start_indent";
const TEXT_END_INDENT: &str = "text_end_indent";
const TEXT_SPACE_BEFORE: &str = "text_space_before";
const TEXT_SPACE_AFTER: &str = "text_space_after";
const TEXT_LINE_BREAKS: &str = "text_line_breaks";
const TEXT_DIRECTION: &str = "text_direction";
const TEXT_UPRIGHT_DIGITS: &str = "text_upright_digits";
const TEXT_HANGING_STOPS: &str = "text_hanging_stops";
const TEXT_PUNCTUATION_WIDTH: &str = "text_punctuation_width";
const TEXT_GAP_BESIDE_LATIN: &str = "text_gap_beside_latin";

const TEXT_BOX_WIDTH: &str = "text_box_width";
const TEXT_BOX_SIZING: &str = "text_box_sizing";
const TEXT_BOX_HEIGHT: &str = "text_box_height";
const TEXT_BOX_ALIGN: &str = "text_box_align";

const DECO_UNDERLINE: u8 = 1;
const DECO_STRIKE: u8 = 4;
const MAX_PIXEL_PROP: f64 = 4096.0;
const MAX_BOX_DIM: f64 = layer_core::MAX_EXTENT as f64;

const CASES: [TextCase; 5] = [
    TextCase::Normal,
    TextCase::Uppercase,
    TextCase::SmallCaps,
    TextCase::Lowercase,
    TextCase::Capitalize,
];
const ALIGNS: [TextAlign; 4] = [TextAlign::Start, TextAlign::Center, TextAlign::End, TextAlign::Justify];
const DIRECTIONS: [TextDirection; 3] = [TextDirection::Auto, TextDirection::Ltr, TextDirection::Rtl];
const BREAKS: [LineBreaks; 2] = [LineBreaks::Ordinary, LineBreaks::Even];
const PUNCT_WIDTHS: [PunctuationWidth; 3] = [PunctuationWidth::Auto, PunctuationWidth::Full, PunctuationWidth::Half];
const BLOCK_ALIGNS: [BlockAlign; 4] = [BlockAlign::Start, BlockAlign::Center, BlockAlign::End, BlockAlign::Justify];
const EXTRA_LANGUAGES: [(&str, &str); 2] = [("ar", "العربية"), ("he", "עברית")];

const TEXT_OUTLINE_SPEC: OutlineSpec = OutlineSpec {
    toggle: TEXT_OUTLINE, color: TEXT_OUTLINE_COLOR, width: TEXT_OUTLINE_WIDTH, ends: None, corners: TEXT_OUTLINE_CORNERS, miter: TEXT_OUTLINE_MITER, width_scale: 0.5,
};
const POSITIONS: [TextPosition; 3] = [TextPosition::Normal, TextPosition::Superscript, TextPosition::Subscript];

pub(super) fn is_text_outline_property(key: &str) -> bool {
    matches!(key, TEXT_OUTLINE | TEXT_OUTLINE_COLOR | TEXT_OUTLINE_WIDTH | TEXT_OUTLINE_CORNERS | TEXT_OUTLINE_MITER)
}

pub(super) fn is_story_text_property(key: &str) -> bool {
    if is_text_outline_property(key) { return true; }
    matches!(
        key,
        TEXT_ORIGINAL_FONT
            | TEXT_BOLD
            | TEXT_ITALIC
            | TEXT_SIZE
            | TEXT_COLOR
            | TEXT_TRACKING
            | TEXT_LEADING_AUTO
            | TEXT_LEADING
            | TEXT_SCALE_X
            | TEXT_SCALE_Y
            | TEXT_BASELINE
            | TEXT_CASE
            | TEXT_POSITION
            | TEXT_UNDERLINE
            | TEXT_STRIKE
            | TEXT_LANGUAGE
            | TEXT_EMPHASIS_DOTS
            | TEXT_READING_SIDE
            | TEXT_READING_SIZE
            | TEXT_FLOW
            | TEXT_ALIGN
            | TEXT_LAST_LINE
            | TEXT_FIRST_INDENT
            | TEXT_START_INDENT
            | TEXT_END_INDENT
            | TEXT_SPACE_BEFORE
            | TEXT_SPACE_AFTER
            | TEXT_LINE_BREAKS
            | TEXT_DIRECTION
            | TEXT_UPRIGHT_DIGITS
            | TEXT_HANGING_STOPS
            | TEXT_PUNCTUATION_WIDTH
            | TEXT_GAP_BESIDE_LATIN
            | TEXT_BOX_WIDTH
            | TEXT_BOX_SIZING
            | TEXT_BOX_HEIGHT
            | TEXT_BOX_ALIGN
    )
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct TextPropertiesSnapshot {
    pub(super) layer: OccurrenceHandle,
    pub(super) desktop: bool,
    pub(super) is_box: bool,
    pub(super) writing: Shown<WritingMode>,
    pub(super) needs_east_asian: bool,
    pub(super) has_reading: bool,
    pub(super) needs_upright_digits: bool,
    pub(super) font: Shown<Arc<str>>,
    pub(super) missing_font: Option<MissingFont>,
    pub(super) device_note: Option<Arc<str>>,
    pub(super) bold: Shown<bool>,
    pub(super) italic: Shown<bool>,
    pub(super) size: Shown<f64>,
    pub(super) color: Shown<RgbColor>,
    pub(super) can_outline: bool,
    pub(super) outline_on: Shown<bool>,
    pub(super) outline: Option<Stroke>,
    pub(super) outline_mixed: [bool; 6],
    pub(super) tracking_em: Shown<f64>,
    pub(super) leading_auto: Shown<bool>,
    pub(super) leading_px: Shown<f64>,
    pub(super) pair_kern: Option<PairKernSnapshot>,
    pub(super) letters: Option<LetterAdjustment>,
    pub(super) scale_x: Shown<f64>,
    pub(super) scale_y: Shown<f64>,
    pub(super) baseline_px: Shown<f64>,
    pub(super) case: Shown<TextCase>,
    pub(super) position: Shown<TextPosition>,
    pub(super) underline: Shown<bool>,
    pub(super) strike: Shown<bool>,
    pub(super) languages: Vec<(Option<Arc<str>>, Arc<str>)>,
    pub(super) language_idx: Shown<u32>,
    pub(super) emphasis_dots: Shown<u32>,
    pub(super) reading_side: Option<Shown<u32>>,
    pub(super) reading_size_px: Option<Shown<f64>>,
    pub(super) reading_size_explicit: bool,
    pub(super) align: Shown<TextAlign>,
    pub(super) last_line: Shown<TextAlign>,
    pub(super) first_indent_px: Shown<f64>,
    pub(super) start_indent_px: Shown<f64>,
    pub(super) end_indent_px: Shown<f64>,
    pub(super) space_before_px: Shown<f64>,
    pub(super) space_after_px: Shown<f64>,
    pub(super) line_breaks: Shown<LineBreaks>,
    pub(super) direction: Shown<TextDirection>,
    pub(super) upright_digits: Shown<u32>,
    pub(super) hanging_stops: Shown<bool>,
    pub(super) punctuation_width: Shown<PunctuationWidth>,
    pub(super) gap_beside_latin_em: Shown<f64>,
    pub(super) box_width: Shown<f64>,
    pub(super) box_height: Shown<f64>,
    pub(super) box_sizing: Shown<BoxSizing>,
    pub(super) box_align: Shown<BlockAlign>,
    pub(super) balloon: Option<super::text_balloon_properties::BalloonPropertiesSnapshot>,
}

fn is_east_asian_lang(lang: Option<&Arc<str>>) -> bool {
    let Some(lang) = lang.map(|s| s.as_ref()) else { return false };
    let primary = lang.split('-').next().unwrap_or("");
    primary.eq_ignore_ascii_case("ja")
        || primary.eq_ignore_ascii_case("zh")
        || primary.eq_ignore_ascii_case("ko")
}

fn align_index(align: TextAlign) -> u32 {
    ALIGNS.iter().position(|x| *x == align).unwrap_or(0) as u32
}

fn emphasis_code(e: Option<&CharEmphasis>) -> u32 {
    match e.map(|em| &em.kind) {
        None => 0,
        Some(EmphasisKind::Dot | EmphasisKind::Own(_)) => 1,
        Some(EmphasisKind::Sesame) => 2,
    }
}

fn upright_code(u: Option<(u8, bool)>) -> u32 {
    match u.map_or(0, |(d, _)| d) {
        0 => 0,
        1..=2 => 1,
        3 => 2,
        _ => 3,
    }
}

struct Letters<'a> {
    story: &'a Story,
    style: &'a CharStyle,
    auto_leading: f64,
}

impl Letters<'_> {
    fn fonts(&self) -> [Option<&layer_core::authored::text::FontDescriptor>; 2] { [self.style.face, drawn_by(self.style)].map(|face| self.story.fonts.get(face as usize)) }
    fn size(&self) -> f64 { self.style.size.unwrap_or(16.0) }
    fn em(&self) -> f64 { self.size().max(1e-6) }
    fn leading_px(&self) -> f64 {
        self.style.leading.map_or_else(|| canon_f64((self.em() * self.auto_leading * 10.0).round() / 10.0), |len| canon_f64(resolve_length(len, self.em())))
    }
}

fn overlapping_letters(story: &Story, range: (usize, usize)) -> Vec<Letters<'_>> {
    let auto_leading = overlapping_paragraphs(story, range).first().and_then(|p| p.style.auto_leading).unwrap_or(1.2);
    overlapping_char_styles(story, range).into_iter().map(|style| Letters { story, style, auto_leading }).collect()
}

struct ParaEntry<'a> {
    story: &'a Story,
    em: f64,
    style: &'a ParagraphStyle,
    range: (usize, usize),
    rtl: bool,
}

fn overlapping_paragraphs(story: &Story, range: (usize, usize)) -> Vec<ParaEntry<'_>> {
    let (a, b) = range;
    let em = overlapping_char_styles(story, range).first().and_then(|style| style.size).unwrap_or(16.0).max(1e-6);
    let mut out = Vec::new();
    let mut p_start = 0usize;
    for (p_idx, part) in story.text.split('\n').enumerate() {
        let p_end = p_start + part.len();
        let hits = if a == b { a >= p_start && a <= p_end } else { p_end >= a && p_start < b };
        if hits
            && let Some(&(pi, _)) = story.para_rows.get(p_idx)
            && let Some(style) = story.paragraphs.get(pi as usize)
        {
            out.push(ParaEntry {
                story,
                em,
                style,
                range: (p_start, p_end),
                rtl: paragraph_is_rtl(part, style.direction),
            });
        }
        p_start = p_end + 1;
    }
    if out.is_empty()
        && let Some(&(pi, _)) = story.para_rows.first()
        && let Some(style) = story.paragraphs.get(pi as usize)
    {
        let part = story.text.split('\n').next().unwrap_or("");
        out.push(ParaEntry {
            story,
            em,
            style,
            range: (0, part.len()),
            rtl: paragraph_is_rtl(part, style.direction),
        });
    }
    out
}

struct TextPart<'a> {
    story: &'a Story,
    frame: &'a TextFrame,
    result: Option<&'a TextResult>,
    range: (usize, usize),
    can_outline: bool,
    outline: Option<&'a Stroke>,
    reading_range: Option<(usize, usize)>,
}

fn font_display_name(descriptor: &FontDescriptor, shelf: &FontShelf, language: UiLanguage) -> Arc<str> {
    let raw = shelf
        .worn(descriptor)
        .or_else(|| descriptor.families.first().cloned())
        .or_else(|| descriptor.postscript.clone())
        .unwrap_or_default();
    shelf.name(&raw, language)
}

fn missing_font_for_parts(texts: &[TextPart<'_>], fonts: Fonts<'_>) -> Option<MissingFont> {
    let lang = fonts.localization.language();
    let mut missing = Vec::new();
    for part in texts {
        if part.result.is_some_and(|r| r.mode() != ResultMode::Native) {
            continue;
        }
        for used in replaced_font_uses(part.story, part.result, part.range, fonts.source, is_renamed_font, |_| false) {
            let ReplacedFont::StandIn { wanted, drawn, here } = used else { continue };
            let drawn_as = font_display_name(drawn, fonts.shelf, lang);
            if !drawn_as.is_empty() && !drawn_as.eq_ignore_ascii_case(wanted) {
                missing.push(MissingFont { name: Arc::from(wanted), drawn_as, here });
            }
        }
    }
    missing.sort_by_key(|font| !font.here);
    missing.into_iter().next()
}

#[derive(Clone, Copy)]
struct Fonts<'a> {
    shelf: &'a FontShelf,
    source: &'a dyn FontSource,
    localization: &'a Localizer,
}

fn build_snapshot(
    layer: OccurrenceHandle,
    texts: &[TextPart<'_>],
    Fonts { shelf, source, localization }: Fonts<'_>,
    pair_kern: Option<PairKernSnapshot>,
    desktop: bool,
) -> Option<TextPropertiesSnapshot> {
    let chars: Vec<_> = texts.iter().flat_map(|text| overlapping_letters(text.story, text.range)).collect();
    let paras: Vec<_> = texts.iter().flat_map(|text| overlapping_paragraphs(text.story, text.range)).collect();
    let c0 = chars.first()?.style;

    let writing = Shown::of(texts, |text| text.story.writing.unwrap_or(WritingMode::HorizontalTb))?;
    let vertical = texts.iter().any(|text| text.story.writing.is_some_and(|writing| writing != WritingMode::HorizontalTb));
    let is_box = texts.iter().all(|text| text.frame.kind == FrameKind::Box);

    let font_of = |c: &Letters| -> Arc<str> {
        let font = c.story.fonts.get(drawn_by(c.style) as usize);
        font.and_then(|font| shelf.worn(font).or_else(|| font.families.first().cloned())).unwrap_or_default()
    };
    let font = Shown::of(&chars, font_of)?;
    let font = Shown { value: shelf.name(&font.value, localization.language()), ..font };
    let mut styles: Vec<&Letters> = Vec::new();
    for c in &chars { if !styles.iter().any(|seen| seen.fonts() == c.fonts()) { styles.push(c); } }
    let missing_font = missing_font_for_parts(texts, Fonts { shelf, source, localization });
    let device_note = styles.iter().find_map(|c| device_font_note(c.style, &c.story.fonts, source, localization));

    let emp_of = |c: &Letters| shelf.emphasis(c.style, &c.story.fonts);
    let bold = Shown::of(&chars, |c| emp_of(c).bold)?;
    let italic = Shown::of(&chars, |c| emp_of(c).italic)?;

    let size = Shown::of_f64(&chars, 1e-6, Letters::size)?;
    let color = Shown::of(&chars, |c| letter_paint_color(c.style))?;
    let can_outline = texts.iter().any(|text| text.can_outline);
    let outline_on = Shown::of(texts, |text| text.outline.is_some())?;
    let outline = texts.first().and_then(|text| text.outline).cloned();
    let front_outline = outline_values(outline.as_ref());
    let mut outline_mixed = [false; 6];
    for text in texts.iter().skip(1) {
        for (flag, (a, b)) in outline_mixed.iter_mut().zip(front_outline.iter().zip(outline_values(text.outline))) {
            *flag |= *a != b;
        }
    }
    let tracking_em = Shown::of_f64(&chars, 1e-5, |c| c.style.tracking.map_or(0.0, |len| canon_f64(resolve_length(len, c.em()) / c.em())))?;

    let leading_auto = Shown::of(&chars, |c| c.style.leading.is_none())?;
    let leading_px = Shown::of_f64(&chars, 1e-4, Letters::leading_px)?;

    let scale_x = Shown::of_f64(&chars, 1e-6, |c| c.style.scale_x.unwrap_or(1.0))?;
    let scale_y = Shown::of_f64(&chars, 1e-6, |c| c.style.scale_y.unwrap_or(1.0))?;
    let baseline_px = Shown::of_f64(&chars, 1e-4, |c| c.style.baseline_shift.map_or(0.0, |len| canon_f64(resolve_length(len, c.em()))))?;
    let case = Shown::of(&chars, |c| c.style.case.unwrap_or(TextCase::Normal))?;
    let position = Shown::of(&chars, |c| c.style.position.unwrap_or(TextPosition::Normal))?;
    let underline = Shown::of(&chars, |c| (c.style.decoration.unwrap_or(0) & DECO_UNDERLINE) != 0)?;
    let strike = Shown::of(&chars, |c| (c.style.decoration.unwrap_or(0) & DECO_STRIKE) != 0)?;

    let mut languages: Vec<(Option<Arc<str>>, Arc<str>)> = Vec::with_capacity(1 + UiLanguage::ALL.len() + EXTRA_LANGUAGES.len());
    languages.push((None, Arc::from("")));
    for lang in UiLanguage::ALL {
        languages.push((Some(Arc::from(lang.tag())), Arc::from(lang.native_name())));
    }
    for &(tag, label) in &EXTRA_LANGUAGES {
        languages.push((Some(Arc::from(tag)), Arc::from(label)));
    }
    let same_tag = |a: Option<&str>, b: Option<&str>| match (a, b) {
        (Some(x), Some(y)) => x.eq_ignore_ascii_case(y),
        (None, None) => true,
        _ => false,
    };
    if let Some(tag) = &c0.language
        && !languages.iter().any(|(t, _)| same_tag(t.as_deref(), Some(tag.as_ref())))
    {
        languages.push((Some(tag.clone()), tag.clone()));
    }
    let lang_shown = Shown::from_items(&chars, |c| c.style.language.as_deref(), |a, b| same_tag(*a, *b))?;
    let language_idx = Shown {
        value: languages
            .iter()
            .position(|(t, _)| same_tag(t.as_deref(), lang_shown.value))
            .unwrap_or(0) as u32,
        mixed: lang_shown.mixed,
    };
    let emphasis_dots = Shown::of(&chars, |c| emphasis_code(c.style.emphasis.as_ref()))?;

    let align = Shown::of(&paras, |p| resolve_align(p.style.alignment.unwrap_or(TextAlign::Start), p.rtl))?;
    let last_line = Shown::of(&paras, |p| resolve_align(p.style.last_line.unwrap_or(TextAlign::Start), p.rtl))?;
    let px_of = |p: &ParaEntry, len: Option<Length>| len.map_or(0.0, |l| canon_f64(resolve_length(l, p.em)));
    let first_indent_px = Shown::of_f64(&paras, 1e-4, |p| px_of(p, p.style.first_indent))?;
    let start_indent_px = Shown::of_f64(&paras, 1e-4, |p| px_of(p, p.style.start_indent))?;
    let end_indent_px = Shown::of_f64(&paras, 1e-4, |p| px_of(p, p.style.end_indent))?;
    let space_before_px = Shown::of_f64(&paras, 1e-4, |p| px_of(p, p.style.spacing.map(|s| s[0])))?;
    let space_after_px = Shown::of_f64(&paras, 1e-4, |p| px_of(p, p.style.spacing.map(|s| s[1])))?;
    let line_breaks = Shown::of(&paras, |p| p.style.breaks.unwrap_or(LineBreaks::Ordinary))?;
    let direction = Shown::of(&paras, |p| p.style.direction.unwrap_or(TextDirection::Auto))?;
    let upright_digits = Shown::of(&paras, |p| upright_code(p.style.upright_numbers))?;
    let hanging_stops = Shown::of(&paras, |p| p.style.hanging_stops == Some(HangingStops::WhenNeeded))?;
    let punctuation_width = Shown::of(&paras, |p| p.style.punctuation_width.unwrap_or(PunctuationWidth::Auto))?;
    let gap_values: Vec<f64> = paras
        .iter()
        .filter_map(|p| {
            p.style
                .gap_beside_latin
                .map(|len| canon_f64(resolve_length(len, p.em) / p.em))
                .or_else(|| story_default_gap_beside_latin_em(p.story, p.range))
        })
        .collect();
    let gap_beside_latin_em = Shown::of_f64(&gap_values, 1e-5, |&v| v)
        .unwrap_or(Shown { value: 0.0, mixed: false });

    let has_reading = texts.iter().any(|t| t.story.spans.iter().any(|sp| matches!(sp.body, SpanBody::Reading(_))));
    let (mut side_vals, mut size_vals, mut reading_size_explicit) = (Vec::new(), Vec::new(), false);
    for text in texts {
        let Some((ra, rb)) = text.reading_range else { continue };
        for sp in text.story.spans.iter() {
            let SpanBody::Reading(r) = &sp.body else { continue };
            let mut cur = sp.range.start as usize;
            for pair in r.pairs.iter() {
                let nxt = cur + pair.base_len as usize;
                if cur < rb && nxt > ra {
                    if r.layout != Some(ReadingLayout::Zhuyin) { side_vals.push(u32::from(r.side == Some(ReadingSide::Under))); }
                    size_vals.push(text.story.reading_pair_size_px(r.style, r.layout.unwrap_or(ReadingLayout::Apart), cur));
                    reading_size_explicit |= r.style.is_some();
                }
                cur = nxt;
            }
        }
    }
    let reading_side = Shown::of(&side_vals, |&v| v);
    let reading_size_px = Shown::of_f64(&size_vals, 1e-4, |&v| v);

    let needs_east_asian = vertical
        || texts.iter().any(|text| text.story.text.chars().any(is_east_asian_char))
        || chars.iter().any(|c| is_east_asian_lang(c.style.language.as_ref()) || c.style.emphasis.is_some())
        || paras.iter().any(|p| p.style.hanging_stops.is_some() || p.style.punctuation_width.is_some() || p.style.gap_beside_latin.is_some());
    let needs_upright_digits = vertical || paras.iter().any(|p| p.style.upright_numbers.is_some());

    let [box_width, box_height] = [0, 1].map(|side| Shown::of_f64(texts, 1e-4, |text| text.frame.size.unwrap_or([240.0, 120.0])[side]));
    let (box_width, box_height) = (box_width?, box_height?);
    let box_sizing = Shown::of(texts, |text| text.frame.sizing.unwrap_or(BoxSizing::Fixed))?;
    let box_align = Shown::of(texts, |text| text.frame.block_align.unwrap_or(BlockAlign::Start))?;

    Some(TextPropertiesSnapshot {
        layer,
        desktop,
        is_box,
        writing,
        needs_east_asian,
        has_reading,
        needs_upright_digits,
        font,
        missing_font,
        device_note,
        bold,
        italic,
        size,
        color,
        can_outline,
        outline_on,
        outline,
        outline_mixed,
        tracking_em,
        leading_auto,
        leading_px,
        pair_kern,
        letters: None,
        scale_x,
        scale_y,
        baseline_px,
        case,
        position,
        underline,
        strike,
        languages,
        language_idx,
        emphasis_dots,
        reading_side,
        reading_size_px,
        reading_size_explicit,
        align,
        last_line,
        first_indent_px,
        start_indent_px,
        end_indent_px,
        space_before_px,
        space_after_px,
        line_breaks,
        direction,
        upright_digits,
        hanging_stops,
        punctuation_width,
        gap_beside_latin_em,
        box_width,
        box_height,
        box_sizing,
        box_align,
        balloon: None,
    })
}

pub(super) fn controls(tp: &TextPropertiesSnapshot, l: &Localizer) -> Vec<PropertyControl> {
    let sec_char = l.text(MessageId::RESOURCES_TEXT_SECTION_CHARACTER).to_string();
    let sec_letters = l.text(MessageId::TEXT_LETTERS).to_string();
    let sec_para = l.text(MessageId::RESOURCES_TEXT_SECTION_PARAGRAPH).to_string();
    let sec_box = l.text(MessageId::RESOURCES_TEXT_SECTION_BOX).to_string();
    let layer_token = occurrence_token(tp.layer);
    let name = tp.font.value.clone();
    let shown_instead = tp.missing_font.as_ref().map(|font| {
        let mut args = FluentArgs::new();
        args.set("name", font.name.as_ref());
        args.set("drawn", font.drawn_as.as_ref());
        Arc::from(l.format(MessageId::FONTS_INSTEAD, &args))
    });
    let mut out = vec![PropertyControl {
        section: Some(sec_char.clone()),
        font: Some(FontRowView {
            notes: shown_instead.into_iter().chain(tp.device_note.clone()).collect(),
            original: tp.missing_font.as_ref().filter(|font| font.here).map(|_| l.text(MessageId::FONTS_USE_ORIGINAL)),
        }),
        ..PropertyControl::new(TEXT_FONT, &mixed_label(MessageId::TEXT_FONT, tp.font.mixed, l), PropertyKind::Choice { options: [name].into() }, EffectValue::Choice(0), EffectValue::Choice(0))
    }];

    let make = |section: &str, key: &str, label_id: MessageId, mixed: bool, kind: PropertyKind, value: EffectValue, default: EffectValue, disabled: bool| -> Option<PropertyControl> {
        if disabled && !tp.desktop {
            return None;
        }
        let color_action = matches!(kind, PropertyKind::Color { .. }).then(|| UiAction::Effect {
            action: EffectAction::UseCurrentColor { layer: layer_token, key: key.into() },
        });
        let mut c = PropertyControl::new(key, &mixed_label(label_id, mixed, l), kind, value, default);
        c.section = Some(section.to_string());
        c.color_action = color_action;
        c.disabled = disabled;
        Some(c)
    };

    out.extend(make(&sec_char, TEXT_BOLD, MessageId::TEXT_BOLD, tp.bold.mixed, PropertyKind::Toggle, EffectValue::Toggle(tp.bold.switch_on()), EffectValue::Toggle(false), false));
    out.extend(make(&sec_char, TEXT_ITALIC, MessageId::TEXT_ITALIC, tp.italic.mixed, PropertyKind::Toggle, EffectValue::Toggle(tp.italic.switch_on()), EffectValue::Toggle(false), false));

    let size_control = NumericControl { min: 1.0, max: MAX_PIXEL_PROP, soft_min: 4.0, soft_max: 400.0, ..NumericControl::outline_width() };
    out.extend(make(&sec_char, TEXT_SIZE, MessageId::TEXT_SIZE, tp.size.mixed, PropertyKind::Number { numeric: size_control.clone() }, EffectValue::Number(tp.size.value as f32), EffectValue::Number(tp.size.value as f32), false));
    out.extend(make(&sec_char, TEXT_COLOR, MessageId::RESOURCES_TEXT_LETTER_COLOR, tp.color.mixed, PropertyKind::Color { opaque: false }, EffectValue::Color(tp.color.value), EffectValue::Color(tp.color.value), false));
    if tp.can_outline {
        push_outline_controls(&mut out, tp.outline.as_ref().filter(|_| tp.outline_on.switch_on()), tp.outline_mixed, tp.outline_on.switch_on(), TEXT_OUTLINE_SPEC, Some((&sec_char, layer_token)), l);
    } else {
        out.extend(make(&sec_char, TEXT_OUTLINE, MessageId::RESOURCES_PATH_OUTLINE, false, PropertyKind::Toggle, EffectValue::Toggle(false), EffectValue::Toggle(false), true));
    }

    let mut push = |section: &str, key: &str, label_id: MessageId, mixed: bool, kind: PropertyKind, value: EffectValue, default: EffectValue, disabled: bool| {
        out.extend(make(section, key, label_id, mixed, kind, value, default, disabled));
    };

    let tracking_control = NumericControl {
        min: -0.5, max: 2.0, soft_min: -0.2, soft_max: 0.5, step: 0.01, resolution: 0.001, digits: 0, scale: 1000.0, unit: String::new(), default_value: Some(0.0),
        ..NumericControl::number(-0.5, 2.0, 0.01, 0)
    };
    push(&sec_char, TEXT_TRACKING, MessageId::RESOURCES_TEXT_LETTER_SPACING, tp.tracking_em.mixed, PropertyKind::Number { numeric: tracking_control }, EffectValue::Number(tp.tracking_em.value as f32), EffectValue::Number(0.0), false);

    push(&sec_char, TEXT_LEADING_AUTO, MessageId::RESOURCES_TEXT_LINE_SPACING_AUTO, tp.leading_auto.mixed, PropertyKind::Toggle, EffectValue::Toggle(tp.leading_auto.switch_on()), EffectValue::Toggle(true), false);
    let leading_control = NumericControl { min: 1.0, max: MAX_PIXEL_PROP, soft_min: 8.0, soft_max: 400.0, ..NumericControl::outline_width() };
    push(&sec_char, TEXT_LEADING, MessageId::RESOURCES_TEXT_LINE_SPACING, tp.leading_px.mixed, PropertyKind::Number { numeric: leading_control }, EffectValue::Number(tp.leading_px.value as f32), EffectValue::Number(tp.leading_px.value as f32), tp.leading_auto.value && !tp.leading_auto.mixed);

    let kern_control = NumericControl {
        min: -1.0, max: 1.0, soft_min: -0.5, soft_max: 0.5, step: PAIR_KERN_STEP_EM, resolution: 0.001, digits: 0, scale: 1000.0, unit: String::new(), default_value: Some(0.0),
        ..NumericControl::number(-1.0, 1.0, PAIR_KERN_STEP_EM, 0)
    };
    let kern_val = tp.pair_kern.as_ref().map_or(0.0, |pk| pk.kern_em) as f32;
    push(&sec_char, PAIR_KERNING, MessageId::RESOURCES_TEXT_KERNING, false, PropertyKind::Number { numeric: kern_control }, EffectValue::Number(kern_val), EffectValue::Number(0.0), tp.pair_kern.is_none());

    let scale_control = NumericControl {
        min: 0.25, max: 4.0, soft_min: 0.5, soft_max: 2.0, step: 0.05, resolution: 0.001, digits: 0, scale: 100.0, unit: "%".into(), default_value: Some(1.0),
        ..NumericControl::percent()
    };
    push(&sec_char, TEXT_SCALE_X, MessageId::RESOURCES_TEXT_WIDTH, tp.scale_x.mixed, PropertyKind::Number { numeric: scale_control.clone() }, EffectValue::Number(tp.scale_x.value as f32), EffectValue::Number(1.0), false);
    push(&sec_char, TEXT_SCALE_Y, MessageId::RESOURCES_TEXT_HEIGHT, tp.scale_y.mixed, PropertyKind::Number { numeric: scale_control }, EffectValue::Number(tp.scale_y.value as f32), EffectValue::Number(1.0), false);

    let baseline_control = NumericControl {
        min: -MAX_PIXEL_PROP, max: MAX_PIXEL_PROP, soft_min: -100.0, soft_max: 100.0, step: 1.0, resolution: 0.1, digits: 1, unit: "px".into(), default_value: Some(0.0),
        ..NumericControl::number(-MAX_PIXEL_PROP, MAX_PIXEL_PROP, 1.0, 1)
    };
    push(&sec_char, TEXT_BASELINE, MessageId::RESOURCES_TEXT_BASELINE, tp.baseline_px.mixed, PropertyKind::Number { numeric: baseline_control }, EffectValue::Number(tp.baseline_px.value as f32), EffectValue::Number(0.0), false);

    let case_opts: Arc<[Arc<str>]> = [
        MessageId::RESOURCES_TEXT_CASE_NORMAL,
        MessageId::RESOURCES_TEXT_CASE_UPPER,
        MessageId::RESOURCES_TEXT_CASE_SMALL_CAPS,
        MessageId::RESOURCES_TEXT_CASE_LOWER,
        MessageId::RESOURCES_TEXT_CASE_TITLE,
    ]
    .map(|id| l.text(id))
    .into();
    let case_idx = CASES.iter().position(|c| *c == tp.case.value).unwrap_or(0) as u32;
    push(&sec_char, TEXT_CASE, MessageId::RESOURCES_TEXT_CAPITALS, tp.case.mixed, PropertyKind::Choice { options: case_opts }, EffectValue::Choice(case_idx), EffectValue::Choice(0), false);
    let pos_opts: Arc<[Arc<str>]> = [MessageId::RESOURCES_TEXT_POSITION_NORMAL, MessageId::RESOURCES_TEXT_POSITION_RAISED, MessageId::RESOURCES_TEXT_POSITION_LOWERED]
        .map(|id| l.text(id)).into();
    let pos_idx = POSITIONS.iter().position(|p| *p == tp.position.value).unwrap_or(0) as u32;
    push(&sec_char, TEXT_POSITION, MessageId::RESOURCES_TEXT_POSITION, tp.position.mixed, PropertyKind::Choice { options: pos_opts }, EffectValue::Choice(pos_idx), EffectValue::Choice(0), false);
    push(&sec_char, TEXT_UNDERLINE, MessageId::RESOURCES_TEXT_UNDERLINE, tp.underline.mixed, PropertyKind::Toggle, EffectValue::Toggle(tp.underline.switch_on()), EffectValue::Toggle(false), false);
    push(&sec_char, TEXT_STRIKE, MessageId::RESOURCES_TEXT_STRIKE, tp.strike.mixed, PropertyKind::Toggle, EffectValue::Toggle(tp.strike.switch_on()), EffectValue::Toggle(false), false);

    let lang_opts: Arc<[Arc<str>]> = tp
        .languages
        .iter()
        .map(|(tag, label)| if tag.is_none() { l.text(MessageId::RESOURCES_TEXT_LANGUAGE_AUTO) } else { label.clone() })
        .collect();
    push(&sec_char, TEXT_LANGUAGE, MessageId::RESOURCES_TEXT_LANGUAGE, tp.language_idx.mixed, PropertyKind::Choice { options: lang_opts }, EffectValue::Choice(tp.language_idx.value), EffectValue::Choice(0), false);

    if tp.needs_east_asian {
        let dot_opts: Arc<[Arc<str>]> = [MessageId::RESOURCES_TEXT_EMPHASIS_NONE, MessageId::RESOURCES_TEXT_EMPHASIS_DOT, MessageId::RESOURCES_TEXT_EMPHASIS_SESAME]
            .map(|id| l.text(id))
            .into();
        push(&sec_char, TEXT_EMPHASIS_DOTS, MessageId::RESOURCES_TEXT_EMPHASIS_DOTS, tp.emphasis_dots.mixed, PropertyKind::Choice { options: dot_opts }, EffectValue::Choice(tp.emphasis_dots.value), EffectValue::Choice(0), false);
    }
    if tp.needs_east_asian || tp.has_reading {
        push(&sec_char, TEXT_READING, MessageId::TEXT_READING_ACTION, false, PropertyKind::Action { action: Box::new(UiAction::Text { action: TextAction::OpenReading }) }, EffectValue::Toggle(false), EffectValue::Toggle(false), false);
    }
    if let Some(side) = tp.reading_side {
        let opts: Arc<[Arc<str>]> = if tp.writing.value != WritingMode::HorizontalTb {
            [MessageId::RESOURCES_TEXT_READING_SIDE_RIGHT, MessageId::RESOURCES_TEXT_READING_SIDE_LEFT]
        } else {
            [MessageId::RESOURCES_TEXT_READING_SIDE_ABOVE, MessageId::RESOURCES_TEXT_READING_SIDE_BELOW]
        }.map(|id| l.text(id)).into();
        push(&sec_char, TEXT_READING_SIDE, MessageId::RESOURCES_TEXT_READING_SIDE, side.mixed, PropertyKind::Choice { options: opts }, EffectValue::Choice(side.value), EffectValue::Choice(0), false);
    }
    if let Some(rsize) = tp.reading_size_px {
        push(&sec_char, TEXT_READING_SIZE, MessageId::RESOURCES_TEXT_READING_SIZE, rsize.mixed, PropertyKind::Number { numeric: size_control }, EffectValue::Number(rsize.value as f32), EffectValue::Number(rsize.value as f32), false);
    }

    for (key, label, kind, value, rest, disabled) in letter_rows(tp.letters.as_ref()) {
        push(&sec_letters, key, label, false, kind, value, rest, disabled);
    }

    let flow_opts: Arc<[Arc<str>]> = [MessageId::TEXT_FLOW_HORIZONTAL, MessageId::TEXT_FLOW_VERTICAL].map(|id| l.text(id)).into();
    push(&sec_para, TEXT_FLOW, MessageId::TEXT_FLOW, tp.writing.mixed, PropertyKind::Choice { options: flow_opts }, EffectValue::Choice(u32::from(tp.writing.value != WritingMode::HorizontalTb)), EffectValue::Choice(0), false);

    let align_opts: Arc<[Arc<str>]> = [MessageId::TEXT_ALIGN_START, MessageId::TEXT_ALIGN_CENTER, MessageId::TEXT_ALIGN_END, MessageId::TEXT_ALIGN_JUSTIFY]
        .map(|id| l.text(id))
        .into();
    push(&sec_para, TEXT_ALIGN, MessageId::TEXT_ALIGN, tp.align.mixed, PropertyKind::Choice { options: align_opts.clone() }, EffectValue::Choice(align_index(tp.align.value)), EffectValue::Choice(0), false);
    push(&sec_para, TEXT_LAST_LINE, MessageId::RESOURCES_TEXT_LAST_LINE, tp.last_line.mixed, PropertyKind::Choice { options: align_opts }, EffectValue::Choice(align_index(tp.last_line.value)), EffectValue::Choice(0), tp.align.value != TextAlign::Justify && !tp.align.mixed);

    let first_indent_control = NumericControl {
        min: -MAX_PIXEL_PROP, max: MAX_PIXEL_PROP, soft_min: -100.0, soft_max: 200.0, step: 1.0, resolution: 0.1, digits: 1, unit: "px".into(), default_value: Some(0.0),
        ..NumericControl::number(-MAX_PIXEL_PROP, MAX_PIXEL_PROP, 1.0, 1)
    };
    let pos_px_control = NumericControl {
        min: 0.0, max: MAX_PIXEL_PROP, soft_min: 0.0, soft_max: 120.0, step: 1.0, resolution: 0.1, digits: 1, unit: "px".into(), default_value: Some(0.0),
        ..NumericControl::number(0.0, MAX_PIXEL_PROP, 1.0, 1)
    };
    push(&sec_para, TEXT_FIRST_INDENT, MessageId::RESOURCES_TEXT_FIRST_INDENT, tp.first_indent_px.mixed, PropertyKind::Number { numeric: first_indent_control }, EffectValue::Number(tp.first_indent_px.value as f32), EffectValue::Number(0.0), false);
    push(&sec_para, TEXT_START_INDENT, MessageId::RESOURCES_TEXT_START_INDENT, tp.start_indent_px.mixed, PropertyKind::Number { numeric: pos_px_control.clone() }, EffectValue::Number(tp.start_indent_px.value as f32), EffectValue::Number(0.0), false);
    push(&sec_para, TEXT_END_INDENT, MessageId::RESOURCES_TEXT_END_INDENT, tp.end_indent_px.mixed, PropertyKind::Number { numeric: pos_px_control.clone() }, EffectValue::Number(tp.end_indent_px.value as f32), EffectValue::Number(0.0), false);
    push(&sec_para, TEXT_SPACE_BEFORE, MessageId::RESOURCES_TEXT_SPACE_BEFORE, tp.space_before_px.mixed, PropertyKind::Number { numeric: pos_px_control.clone() }, EffectValue::Number(tp.space_before_px.value as f32), EffectValue::Number(0.0), false);
    push(&sec_para, TEXT_SPACE_AFTER, MessageId::RESOURCES_TEXT_SPACE_AFTER, tp.space_after_px.mixed, PropertyKind::Number { numeric: pos_px_control }, EffectValue::Number(tp.space_after_px.value as f32), EffectValue::Number(0.0), false);

    let break_opts: Arc<[Arc<str>]> = [MessageId::RESOURCES_TEXT_LINE_BREAKS_ORDINARY, MessageId::RESOURCES_TEXT_LINE_BREAKS_EVEN].map(|id| l.text(id)).into();
    let break_idx = BREAKS.iter().position(|b| *b == tp.line_breaks.value).unwrap_or(0) as u32;
    push(&sec_para, TEXT_LINE_BREAKS, MessageId::RESOURCES_TEXT_LINE_BREAKS, tp.line_breaks.mixed, PropertyKind::Choice { options: break_opts }, EffectValue::Choice(break_idx), EffectValue::Choice(0), !tp.is_box);

    let dir_opts: Arc<[Arc<str>]> = [MessageId::RESOURCES_TEXT_DIRECTION_AUTO, MessageId::RESOURCES_TEXT_DIRECTION_LTR, MessageId::RESOURCES_TEXT_DIRECTION_RTL]
        .map(|id| l.text(id))
        .into();
    let dir_idx = DIRECTIONS.iter().position(|d| *d == tp.direction.value).unwrap_or(0) as u32;
    push(&sec_para, TEXT_DIRECTION, MessageId::RESOURCES_TEXT_DIRECTION, tp.direction.mixed, PropertyKind::Choice { options: dir_opts }, EffectValue::Choice(dir_idx), EffectValue::Choice(0), false);

    if tp.needs_upright_digits {
        let up_opts: Arc<[Arc<str>]> = [
            MessageId::RESOURCES_TEXT_UPRIGHT_OFF,
            MessageId::RESOURCES_TEXT_UPRIGHT_2,
            MessageId::RESOURCES_TEXT_UPRIGHT_3,
            MessageId::RESOURCES_TEXT_UPRIGHT_4,
        ]
        .map(|id| l.text(id))
        .into();
        push(&sec_para, TEXT_UPRIGHT_DIGITS, MessageId::RESOURCES_TEXT_UPRIGHT_DIGITS, tp.upright_digits.mixed, PropertyKind::Choice { options: up_opts }, EffectValue::Choice(tp.upright_digits.value), EffectValue::Choice(0), false);
    }

    if tp.needs_east_asian {
        push(&sec_para, TEXT_HANGING_STOPS, MessageId::RESOURCES_TEXT_HANGING_STOPS, tp.hanging_stops.mixed, PropertyKind::Toggle, EffectValue::Toggle(tp.hanging_stops.switch_on()), EffectValue::Toggle(false), false);
        let punct_opts: Arc<[Arc<str>]> = [MessageId::RESOURCES_TEXT_PUNCTUATION_AUTO, MessageId::RESOURCES_TEXT_PUNCTUATION_FULL, MessageId::RESOURCES_TEXT_PUNCTUATION_HALF]
            .map(|id| l.text(id))
            .into();
        let punct_idx = PUNCT_WIDTHS.iter().position(|p| *p == tp.punctuation_width.value).unwrap_or(0) as u32;
        push(&sec_para, TEXT_PUNCTUATION_WIDTH, MessageId::RESOURCES_TEXT_PUNCTUATION_WIDTH, tp.punctuation_width.mixed, PropertyKind::Choice { options: punct_opts }, EffectValue::Choice(punct_idx), EffectValue::Choice(0), false);
        let gap_control = NumericControl {
            min: 0.0, max: 0.5, soft_min: 0.0, soft_max: 0.5, step: 0.025, resolution: 0.001, digits: 0, scale: 100.0, unit: "%".into(), default_value: Some(0.25),
            ..NumericControl::percent()
        };
        push(&sec_para, TEXT_GAP_BESIDE_LATIN, MessageId::RESOURCES_TEXT_GAP_BESIDE_LATIN, tp.gap_beside_latin_em.mixed, PropertyKind::Number { numeric: gap_control }, EffectValue::Number(tp.gap_beside_latin_em.value as f32), EffectValue::Number(0.25), false);
    }

    if tp.is_box {
        let dim_control = NumericControl {
            min: 16.0, max: MAX_BOX_DIM, soft_min: 16.0, soft_max: 1600.0, step: 1.0, resolution: 0.5, digits: 0, unit: "px".into(), default_value: None,
            ..NumericControl::number(16.0, MAX_BOX_DIM, 1.0, 0)
        };
        let auto_block = tp.box_sizing.value == BoxSizing::AutoBlock && !tp.box_sizing.mixed;
        let vert = tp.writing.value != WritingMode::HorizontalTb;
        push(&sec_box, TEXT_BOX_WIDTH, MessageId::RESOURCES_TEXT_BOX_WIDTH, tp.box_width.mixed, PropertyKind::Number { numeric: dim_control.clone() }, EffectValue::Number(tp.box_width.value as f32), EffectValue::Number(tp.box_width.value as f32), vert && auto_block);
        let sizing_opts: Arc<[Arc<str>]> = [MessageId::RESOURCES_TEXT_BOX_SIZING_AUTO, MessageId::RESOURCES_TEXT_BOX_SIZING_FIXED].map(|id| l.text(id)).into();
        push(&sec_box, TEXT_BOX_SIZING, MessageId::RESOURCES_TEXT_BOX_SIZING, tp.box_sizing.mixed, PropertyKind::Choice { options: sizing_opts }, EffectValue::Choice(u32::from(tp.box_sizing.value == BoxSizing::Fixed)), EffectValue::Choice(0), false);
        push(&sec_box, TEXT_BOX_HEIGHT, MessageId::RESOURCES_TEXT_BOX_HEIGHT, tp.box_height.mixed, PropertyKind::Number { numeric: dim_control }, EffectValue::Number(tp.box_height.value as f32), EffectValue::Number(tp.box_height.value as f32), !vert && auto_block);
        let box_align_opts: Arc<[Arc<str>]> = if vert {
            [MessageId::RESOURCES_TEXT_BOX_ALIGN_RIGHT, MessageId::RESOURCES_TEXT_BOX_ALIGN_MIDDLE, MessageId::RESOURCES_TEXT_BOX_ALIGN_LEFT, MessageId::TEXT_ALIGN_JUSTIFY]
        } else {
            [MessageId::RESOURCES_TEXT_BOX_ALIGN_TOP, MessageId::RESOURCES_TEXT_BOX_ALIGN_MIDDLE, MessageId::RESOURCES_TEXT_BOX_ALIGN_BOTTOM, MessageId::TEXT_ALIGN_JUSTIFY]
        }
        .map(|id| l.text(id))
        .into();
        let box_align_idx = BLOCK_ALIGNS.iter().position(|a| *a == tp.box_align.value).unwrap_or(0) as u32;
        push(&sec_box, TEXT_BOX_ALIGN, MessageId::RESOURCES_TEXT_BOX_ALIGN, tp.box_align.mixed, PropertyKind::Choice { options: box_align_opts }, EffectValue::Choice(box_align_idx), EffectValue::Choice(0), auto_block);
    }

    if let Some(bp) = &tp.balloon {
        out.extend(super::text_balloon_properties::balloon_property_controls(bp, l));
    }

    if tp.reading_size_explicit && let Some(c) = out.iter_mut().find(|c| c.key == TEXT_READING_SIZE) {
        c.modified = true;
        c.reset = Some(crate::ToolPanelReset {
            tooltip: l.text(MessageId::RESOURCES_TEXT_READING_SIZE_AUTO),
            action: UiAction::Effect { action: EffectAction::Reset { layer: layer_token, key: TEXT_READING_SIZE.into() } },
        });
    }
    out
}

fn restyle_chars(
    s: &Story,
    range: (usize, usize),
    f: impl Fn(&mut CharStyle, &mut Vec<layer_core::authored::text::FontDescriptor>),
) -> Option<Story> {
    if s.text.is_empty() {
        let mut st = s.clone();
        let mut fonts = st.fonts.to_vec();
        let mut chars = st.chars.to_vec();
        let ci = st.para_rows.first().map_or(0, |&(_, c)| c as usize);
        if let Some(c) = chars.get_mut(ci) {
            f(c, &mut fonts);
        }
        st.fonts = fonts.into();
        st.chars = chars.into();
        Some(st)
    } else {
        s.restyle_chars(range.0, range.1, f).ok()
    }
}

fn mutate_story_and_frame(
    story: &Story,
    frame: &TextFrame,
    (range, reading_range): ((usize, usize), Option<(usize, usize)>),
    key: &str,
    value: &EffectValue,
    languages: &[(Option<Arc<str>>, Arc<str>)],
    Fonts { shelf, source, .. }: Fonts<'_>,
) -> Option<(Story, TextFrame)> {
    let (a, b) = range;
    let mut next_story = story.clone();
    let mut next_frame = frame.clone();

    match (key, value) {
        (TEXT_ORIGINAL_FONT, EffectValue::Toggle(true)) => {
            next_story = restyle_chars(story, range, |c, fonts| use_original_font(c, fonts, source))?;
        }
        (TEXT_BOLD, EffectValue::Toggle(bold)) => {
            next_story = restyle_chars(story, range, |c, fonts| shelf.emphasize(&|e| Emphasis { bold: *bold, ..e }, c, fonts))?;
        }
        (TEXT_ITALIC, EffectValue::Toggle(italic)) => {
            next_story = restyle_chars(story, range, |c, fonts| shelf.emphasize(&|e| Emphasis { italic: *italic, ..e }, c, fonts))?;
        }
        (TEXT_SIZE, EffectValue::Number(size)) if size.is_finite() && *size > 0.0 => {
            next_story = restyle_chars(story, range, |c, _| c.size = Some(canon_f64(f64::from(*size).clamp(1.0, MAX_PIXEL_PROP))))?;
        }
        (TEXT_COLOR, EffectValue::Color(color)) => {
            let style = fill_style_for_color(*color);
            next_story = restyle_chars(story, range, |c, _| c.paint = Some(style.clone()))?;
        }
        (TEXT_TRACKING, EffectValue::Number(em)) if em.is_finite() => {
            let v = (f64::from(*em).clamp(-0.5, 2.0) * 1000.0).round() / 1000.0;
            next_story = restyle_chars(story, range, |c, _| c.tracking = (v != 0.0).then_some(Length::em(v)))?;
        }
        (TEXT_LEADING_AUTO, EffectValue::Toggle(auto)) => {
            let fallback = overlapping_letters(story, range).first()?.leading_px().max(1.0);
            next_story = restyle_chars(story, range, |c, _| {
                c.leading = (!*auto).then_some(Length::px(canon_f64(fallback)));
            })?;
        }
        (TEXT_LEADING, EffectValue::Number(px)) if px.is_finite() && *px > 0.0 => {
            let v = canon_f64(f64::from(*px).clamp(1.0, MAX_PIXEL_PROP));
            next_story = restyle_chars(story, range, |c, _| c.leading = Some(Length::px(v)))?;
        }
        (TEXT_SCALE_X, EffectValue::Number(s)) if s.is_finite() => {
            let v = canon_f64(f64::from(*s).clamp(0.25, 4.0));
            next_story = restyle_chars(story, range, |c, _| c.scale_x = ((v - 1.0).abs() > 1e-6).then_some(v))?;
        }
        (TEXT_SCALE_Y, EffectValue::Number(s)) if s.is_finite() => {
            let v = canon_f64(f64::from(*s).clamp(0.25, 4.0));
            next_story = restyle_chars(story, range, |c, _| c.scale_y = ((v - 1.0).abs() > 1e-6).then_some(v))?;
        }
        (TEXT_BASELINE, EffectValue::Number(px)) if px.is_finite() => {
            let v = canon_f64(f64::from(*px).clamp(-MAX_PIXEL_PROP, MAX_PIXEL_PROP));
            next_story = restyle_chars(story, range, |c, _| c.baseline_shift = (v != 0.0).then_some(Length::px(v)))?;
        }
        (TEXT_CASE, EffectValue::Choice(idx)) => {
            let case = *CASES.get(*idx as usize)?;
            next_story = restyle_chars(story, range, |c, _| c.case = (case != TextCase::Normal).then_some(case))?;
        }
        (TEXT_POSITION, EffectValue::Choice(idx)) => {
            let pos = *POSITIONS.get(*idx as usize)?;
            next_story = restyle_chars(story, range, |c, _| c.position = (pos != TextPosition::Normal).then_some(pos))?;
        }
        (TEXT_UNDERLINE, EffectValue::Toggle(on)) => {
            next_story = restyle_chars(story, range, |c, _| {
                let next = if *on { c.decoration.unwrap_or(0) | DECO_UNDERLINE } else { c.decoration.unwrap_or(0) & !DECO_UNDERLINE };
                c.decoration = (next != 0).then_some(next);
            })?;
        }
        (TEXT_STRIKE, EffectValue::Toggle(on)) => {
            next_story = restyle_chars(story, range, |c, _| {
                let next = if *on { c.decoration.unwrap_or(0) | DECO_STRIKE } else { c.decoration.unwrap_or(0) & !DECO_STRIKE };
                c.decoration = (next != 0).then_some(next);
            })?;
        }
        (TEXT_LANGUAGE, EffectValue::Choice(idx)) => {
            let (tag, _) = languages.get(*idx as usize)?;
            next_story = restyle_chars(story, range, |c, _| c.language = tag.clone())?;
        }
        (TEXT_EMPHASIS_DOTS, EffectValue::Choice(idx)) => {
            let em = match *idx {
                0 => None,
                1 => Some(CharEmphasis { kind: EmphasisKind::Dot, side: EmphasisSide::Auto }),
                2 => Some(CharEmphasis { kind: EmphasisKind::Sesame, side: EmphasisSide::Auto }),
                _ => return None,
            };
            next_story = restyle_chars(story, range, |c, _| c.emphasis = em.clone())?;
        }
        (TEXT_READING_SIDE, EffectValue::Choice(idx)) => {
            let (ra, rb) = reading_range?;
            let side = match *idx { 0 => ReadingSide::Auto, 1 => ReadingSide::Under, _ => return None };
            next_story = story.set_reading_side(ra, rb, side).ok()?;
        }
        (TEXT_READING_SIZE, EffectValue::Number(px)) if px.is_finite() && *px > 0.0 => {
            let (ra, rb) = reading_range?;
            next_story = story.set_reading_size(ra, rb, Some(canon_f64(f64::from(*px).clamp(1.0, MAX_PIXEL_PROP)))).ok()?;
        }
        (TEXT_FLOW, EffectValue::Choice(idx)) => {
            let writing = match *idx {
                0 => WritingMode::HorizontalTb,
                1 => WritingMode::VerticalRl,
                _ => return None,
            };
            next_story.writing = Some(writing);
        }
        (TEXT_ALIGN, EffectValue::Choice(idx)) => {
            let align = *ALIGNS.get(*idx as usize)?;
            next_story = story.restyle_paragraphs(a, b, |p| p.alignment = Some(align)).ok()?;
        }
        (TEXT_LAST_LINE, EffectValue::Choice(idx)) => {
            let last = *ALIGNS.get(*idx as usize)?;
            next_story = story.restyle_paragraphs(a, b, |p| p.last_line = Some(last)).ok()?;
        }
        (TEXT_FIRST_INDENT, EffectValue::Number(px)) if px.is_finite() => {
            let v = canon_f64(f64::from(*px).clamp(-MAX_PIXEL_PROP, MAX_PIXEL_PROP));
            next_story = story.restyle_paragraphs(a, b, |p| p.first_indent = (v != 0.0).then_some(Length::px(v))).ok()?;
        }
        (TEXT_START_INDENT, EffectValue::Number(px)) if px.is_finite() => {
            let v = canon_f64(f64::from(*px).clamp(0.0, MAX_PIXEL_PROP));
            next_story = story.restyle_paragraphs(a, b, |p| p.start_indent = (v != 0.0).then_some(Length::px(v))).ok()?;
        }
        (TEXT_END_INDENT, EffectValue::Number(px)) if px.is_finite() => {
            let v = canon_f64(f64::from(*px).clamp(0.0, MAX_PIXEL_PROP));
            next_story = story.restyle_paragraphs(a, b, |p| p.end_indent = (v != 0.0).then_some(Length::px(v))).ok()?;
        }
        (TEXT_SPACE_BEFORE, EffectValue::Number(px)) if px.is_finite() => {
            let v = canon_f64(f64::from(*px).clamp(0.0, MAX_PIXEL_PROP));
            next_story = story.restyle_paragraphs(a, b, |p| {
                let after = p.spacing.map_or(Length::px(0.0), |s| s[1]);
                p.spacing = (v != 0.0 || after.value != 0.0).then_some([Length::px(v), after]);
            }).ok()?;
        }
        (TEXT_SPACE_AFTER, EffectValue::Number(px)) if px.is_finite() => {
            let v = canon_f64(f64::from(*px).clamp(0.0, MAX_PIXEL_PROP));
            next_story = story.restyle_paragraphs(a, b, |p| {
                let before = p.spacing.map_or(Length::px(0.0), |s| s[0]);
                p.spacing = (before.value != 0.0 || v != 0.0).then_some([before, Length::px(v)]);
            }).ok()?;
        }
        (TEXT_LINE_BREAKS, EffectValue::Choice(idx)) => {
            let br = *BREAKS.get(*idx as usize)?;
            next_story = story.restyle_paragraphs(a, b, |p| p.breaks = Some(br)).ok()?;
        }
        (TEXT_DIRECTION, EffectValue::Choice(idx)) => {
            let dir = *DIRECTIONS.get(*idx as usize)?;
            next_story = story.restyle_paragraphs(a, b, |p| p.direction = Some(dir)).ok()?;
        }
        (TEXT_UPRIGHT_DIGITS, EffectValue::Choice(idx)) => {
            let digits = match *idx {
                0 => 0u8,
                1 => 2,
                2 => 3,
                3 => 4,
                _ => return None,
            };
            next_story = story
                .restyle_paragraphs(a, b, |p| {
                    let pairs = p.upright_numbers.is_some_and(|(_, pairs)| pairs);
                    p.upright_numbers = (digits != 0 || pairs).then_some((digits, pairs));
                })
                .ok()?;
        }
        (TEXT_HANGING_STOPS, EffectValue::Toggle(on)) => {
            let hs = if *on { HangingStops::WhenNeeded } else { HangingStops::Off };
            next_story = story.restyle_paragraphs(a, b, |p| p.hanging_stops = Some(hs)).ok()?;
        }
        (TEXT_PUNCTUATION_WIDTH, EffectValue::Choice(idx)) => {
            let pw = *PUNCT_WIDTHS.get(*idx as usize)?;
            next_story = story.restyle_paragraphs(a, b, |p| p.punctuation_width = Some(pw)).ok()?;
        }
        (TEXT_GAP_BESIDE_LATIN, EffectValue::Number(em)) if em.is_finite() => {
            let v = (f64::from(*em).clamp(0.0, 0.5) * 1000.0).round() / 1000.0;
            next_story = story.restyle_paragraphs(a, b, |p| p.gap_beside_latin = Some(Length::em(v))).ok()?;
        }
        (TEXT_BOX_WIDTH, EffectValue::Number(w)) if w.is_finite() && *w >= 16.0 && next_frame.kind == FrameKind::Box => {
            let [_, h] = next_frame.size.unwrap_or([240.0, 120.0]);
            next_frame.size = Some([canon_f64(f64::from(*w).clamp(16.0, MAX_BOX_DIM)), h]);
        }
        (TEXT_BOX_HEIGHT, EffectValue::Number(h)) if h.is_finite() && *h >= 16.0 && next_frame.kind == FrameKind::Box => {
            let [w, _] = next_frame.size.unwrap_or([240.0, 120.0]);
            next_frame.size = Some([w, canon_f64(f64::from(*h).clamp(16.0, MAX_BOX_DIM))]);
        }
        (TEXT_BOX_SIZING, EffectValue::Choice(idx)) if next_frame.kind == FrameKind::Box => {
            next_frame.sizing = Some(match *idx {
                0 => BoxSizing::AutoBlock,
                1 => BoxSizing::Fixed,
                _ => return None,
            });
        }
        (TEXT_BOX_ALIGN, EffectValue::Choice(idx)) if next_frame.kind == FrameKind::Box => {
            next_frame.block_align = Some(*BLOCK_ALIGNS.get(*idx as usize)?);
        }
        _ => return None,
    }
    Some((next_story, next_frame))
}

fn default_text_outline(story: &Story) -> Stroke {
    let em = overlapping_char_styles(story, (0, story.text.len())).first().and_then(|s| s.size).unwrap_or(16.0);
    let shown = canon_f64((em / 20.0).max(1.0));
    let mut stroke = Stroke::new(Paint::color(RgbColor::WHITE), canon_f64(shown / TEXT_OUTLINE_SPEC.width_scale));
    stroke.join = Join::Round;
    stroke
}

impl<R: CanvasRenderer> UiSession<R> {
    fn property_fonts(&self) -> Option<Fonts<'_>> {
        Some(Fonts { shelf: self.font_shelf(), source: self.text_layout_ref()?.fonts(), localization: self.localization() })
    }
    fn texts_for_properties(&self, layer: OccurrenceHandle) -> Vec<(layer_core::authored::vector::ItemId, super::text_letters::EditableTextItem)> {
        let texts = self.texts_to_set(layer);
        if !texts.is_empty() {
            return texts;
        }
        self.selected_balloon_text()
            .filter(|(l, _, _)| *l == layer)
            .and_then(|(l, tid, _)| Some(vec![(tid, self.editable_text_with_transforms(l, tid)?)]))
            .unwrap_or_default()
    }
    pub(super) fn story_text_properties(&self, active: OccurrenceHandle) -> Option<TextPropertiesSnapshot> {
        let desktop = self.device_class() == DeviceClass::Desktop;
        let fonts = self.property_fonts()?;
        let object = self.engine.document().scene().vector_layer(active);
        let outline_of = |item| object.and_then(|obj| obj.text_item(item)).and_then(TextItem::outline_stroke);
        if let Some(typed) = self.typing_property_target().filter(|typed| typed.layer == active) {
            let mut snap = build_snapshot(active, &[TextPart { story: &typed.story, frame: &typed.frame, result: typed.result.as_deref(), range: typed.range, can_outline: typed.item.is_some(), outline: typed.item.and_then(outline_of), reading_range: typed.reading_range }], fonts, self.typing_pair_kern_snapshot(), desktop)?;
            snap.balloon = self.balloon_properties_for_text(active, typed.item, &typed.story, &typed.frame);
            snap.letters = self.highlighted_letters().and_then(|(letters, picked)| letter_adjustment(&typed.story, letters, picked));
            return Some(snap);
        }
        let texts = self.texts_for_properties(active);
        let parts: Vec<_> = texts.iter().map(|(item, text)| TextPart { story: &text.story, frame: &text.frame, result: Some(&text.result), range: (0, text.story.text.len()), can_outline: true, outline: outline_of(*item), reading_range: Some((0, text.story.text.len())) }).collect();
        let mut snap = build_snapshot(active, &parts, fonts, None, desktop)?;
        if texts.len() == 1 {
            snap.balloon = self.balloon_properties_for_text(active, Some(texts[0].0), &texts[0].1.story, &texts[0].1.frame);
        }
        Some(snap)
    }

    fn set_text_outline_property(&mut self, layer: OccurrenceHandle, key: &str, value: &EffectValue) -> Result<(), String> {
        let invalid = || self.localization().text(MessageId::RESOURCES_ERROR_INVALID_LAYER_PROPERTY).to_string();
        let items: Vec<_> = match self.typing_property_target().filter(|typed| typed.layer == layer) {
            Some(typed) => typed.item.into_iter().collect(),
            None if self.typing.open() => Vec::new(),
            None => self.texts_for_properties(layer).into_iter().map(|(item, _)| item).collect(),
        };
        let document = self.engine.document();
        let object = document.scene().vector_layer(layer).ok_or_else(invalid)?;
        let (mut outlines, mut matched) = (Vec::with_capacity(items.len()), false);
        for item in items {
            let Some(text) = object.text_item(item) else { continue };
            let TextState::Editable { story, .. } = text.state() else { continue };
            let existing = text.outline_stroke().cloned();
            let next = match (key, value) {
                (TEXT_OUTLINE, EffectValue::Toggle(true)) => { matched = true; if existing.is_some() { continue; } Some(default_text_outline(story)) }
                (TEXT_OUTLINE, EffectValue::Toggle(false)) => { matched = true; None }
                (TEXT_OUTLINE_COLOR, EffectValue::Color(color)) => {
                    matched = true;
                    let mut stroke = existing.unwrap_or_else(|| default_text_outline(story));
                    stroke.paint = Paint::color(*color);
                    Some(stroke)
                }
                _ => {
                    let Some(mut stroke) = existing else { continue };
                    edit_stroke_property(&mut stroke, key, value, TEXT_OUTLINE_SPEC).ok_or_else(invalid)?;
                    matched = true;
                    Some(stroke)
                }
            };
            outlines.push((item, next));
        }
        if !matched { return Err(invalid()); }
        let updated = object.set_text_outlines(outlines).map_err(str::to_string)?;
        if updated == *object { return Ok(()); }
        let edit = document.vector_object_edit(layer, updated).map_err(|e| e.to_string())?;
        if self.effect_gesture.is_some() { self.engine.preview_edit(edit).map_err(error) } else { self.layer_edit(edit) }
    }

    fn whole_text_changes(
        &self,
        texts: Vec<(ItemId, super::text_letters::EditableTextItem)>,
        change: impl Fn(&Self, &Story, &TextFrame, (usize, usize), Option<(usize, usize)>) -> Option<(Story, TextFrame)>,
    ) -> Option<Vec<TextChange>> {
        let changes: Option<Vec<_>> = texts.into_iter().map(|(item, text)| {
            let len = text.story.text.len();
            let (story, frame) = change(self, &text.story, &text.frame, (0, len), Some((0, len)))?;
            Some(TextChange { item, story: Arc::new(story), frame: Arc::new(frame), placement: text.placement, first_baseline: None })
        }).collect();
        changes.filter(|changes| !changes.is_empty())
    }

    pub(super) fn recolored_texts(&self, layer: OccurrenceHandle, items: &BTreeSet<ItemId>) -> Option<Vec<TextChange>> {
        let texts = items.iter().filter_map(|item| Some((*item, self.editable_text_with_transforms(layer, *item)?))).collect();
        let color = EffectValue::Color(self.state.colors.foreground);
        self.whole_text_changes(texts, |session, story, frame, range, reading_range| mutate_story_and_frame(story, frame, (range, reading_range), TEXT_COLOR, &color, &[], session.property_fonts()?))
    }

    fn change_texts(
        &mut self,
        layer: OccurrenceHandle,
        mode: TextEditMode,
        change: impl Fn(&Self, &Story, &TextFrame, (usize, usize), Option<(usize, usize)>) -> Option<(Story, TextFrame)>,
    ) -> Result<bool, String> {
        self.settle_queued_text()?;
        if let Some(typed) = self.typing_property_target().filter(|typed| typed.layer == layer) {
            let Some((story, frame)) = change(self, &typed.story, &typed.frame, typed.range, typed.reading_range) else { return Ok(false) };
            let letter = self.next_typed_letter().and_then(|letter| change(self, &letter, &typed.frame, (0, letter.text.len()), None));
            self.apply_typing_property_edit(story, frame, mode == TextEditMode::Preview);
            if let Some((letter, _)) = letter { self.dress_next_typed_letter(&letter); }
            return Ok(true);
        }
        let Some(changes) = self.whole_text_changes(self.texts_for_properties(layer), change) else { return Ok(false) };
        self.queue_text_edits(layer, changes, mode, true)?;
        Ok(true)
    }

    pub(super) fn set_story_text_property(&mut self, layer: OccurrenceHandle, key: &str, value: &EffectValue) -> Result<(), String> {
        if is_text_outline_property(key) {
            return self.set_text_outline_property(layer, key, value);
        }
        let languages = if key == TEXT_LANGUAGE {
            self.story_text_properties(layer).map(|shown| shown.languages).unwrap_or_default()
        } else {
            Vec::new()
        };
        let mode = if self.effect_gesture.is_some() { TextEditMode::Preview } else { TextEditMode::Commit };
        let changed = self.change_texts(layer, mode, |session, story, frame, range, reading_range| mutate_story_and_frame(story, frame, (range, reading_range), key, value, &languages, session.property_fonts()?))?;
        changed.then_some(()).ok_or_else(|| self.localization().text(MessageId::RESOURCES_ERROR_INVALID_LAYER_PROPERTY).to_string())
    }

    pub(super) fn reset_story_text_property(&mut self, layer: OccurrenceHandle, key: &str) -> Result<bool, String> {
        match key {
            TEXT_LEADING => {
                self.set_story_text_property(layer, TEXT_LEADING_AUTO, &EffectValue::Toggle(true))?;
                Ok(true)
            }
            TEXT_GAP_BESIDE_LATIN => self.change_texts(layer, TextEditMode::Commit, |_, story, frame, (from, to), _| {
                Some((story.restyle_paragraphs(from, to, |p| p.gap_beside_latin = None).ok()?, frame.clone()))
            }),
            TEXT_READING_SIZE => self.change_texts(layer, TextEditMode::Commit, |_, story, frame, _, reading_range| {
                let (ra, rb) = reading_range?;
                Some((story.set_reading_size(ra, rb, None).ok()?, frame.clone()))
            }),
            _ => Ok(false),
        }
    }
}
