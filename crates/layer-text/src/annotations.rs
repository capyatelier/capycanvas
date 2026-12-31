use crate::analyze::{Paragraph, analyze_story};
use crate::api::{
    AssetTicket, ChoiceReason, ComposeError, FontSource, SubstitutionConsent, Work,
};
use crate::combine::is_punctuation_only_str;
use crate::display::DisplayChar;
use crate::fonts::FontSession;
use crate::metrics::{UnitMetrics, face_line_metrics};
use crate::shape::{ShapeOutcome, Unit, UnitKind, shape_paragraph_inner};
use layer_core::authored::text::{
    CharStyle, EmphasisKind, EmphasisSide, ParagraphStyle, ReadingLayout, ReadingOverhang,
    ReadingSide, SpanBody, Story, WritingMode,
};
use parley_engine::{Analysis, Analyzer};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct ShapedEmphasis {
    pub unit: Unit,
    pub display: Vec<DisplayChar>,
    pub mark_size: f64,
    pub is_over: bool,
}

#[derive(Clone, Debug)]
pub struct ShapedReadingPair {
    pub mark: u64,
    pub pair_index: usize,
    pub base_start: usize,
    pub base_end: usize,
    pub aux_start: usize,
    pub aux_end: usize,
    pub text: Arc<str>,
    pub layout: ReadingLayout,
    pub overhang: ReadingOverhang,
    pub is_over: bool,
    pub reading_style: CharStyle,
    pub units: Vec<Unit>,
    pub display: Vec<DisplayChar>,
    pub natural_inline_len: f64,
    pub reading_em: f64,
    pub ascent: f64,
    pub descent: f64,
}

#[derive(Clone, Debug, Default)]
pub struct ParagraphAnnotations {
    pub reading_pairs: Vec<ShapedReadingPair>,
    pub emphasis_by_style: HashMap<usize, ShapedEmphasis>,
}

pub enum AnnotationsOutcome {
    Ready(ParagraphAnnotations),
    Pending(Vec<AssetTicket>),
    NeedChoice(Vec<ChoiceReason>),
    Cancelled,
}

pub fn resolve_emphasis_over(side: EmphasisSide, lang: &str, writing: WritingMode) -> bool {
    match side {
        EmphasisSide::Over => true,
        EmphasisSide::Under => false,
        EmphasisSide::Auto => {
            if writing == WritingMode::HorizontalTb {
                let l = lang.to_ascii_lowercase();
                !(l == "zh" || l.starts_with("zh-"))
            } else {
                true
            }
        }
    }
}

pub fn unit_eligible_for_emphasis(unit: &Unit, story: &Story) -> bool {
    if unit.is_whitespace || unit.is_default_ignorable {
        return false;
    }
    match &unit.kind {
        UnitKind::Tab | UnitKind::HardBreak => false,
        UnitKind::Combined(comb) => !comb.is_punctuation_only,
        UnitKind::Glyphs | UnitKind::MissingBox | UnitKind::Drawing(_, _) => {
            let slice = story
                .text
                .get(unit.story_start..unit.story_end)
                .unwrap_or("");
            !slice.is_empty() && !is_punctuation_only_str(slice)
        }
    }
}

pub const ZHUYIN_ROOM_OVER_EM: f64 = 5.0 / 3.0;
pub const ZHUYIN_NEUTRAL_HEIGHT_OVER_EM: f64 = 2.0 / 9.0;

pub fn is_zhuyin_neutral_tone(ch: char) -> bool {
    ch == '\u{02D9}'
}

pub fn is_zhuyin_side_tone(ch: char) -> bool {
    matches!(ch, '\u{02CA}' | '\u{02C7}' | '\u{02CB}')
}

pub fn zhuyin_room_px(reading_em: f64) -> f64 {
    reading_em * ZHUYIN_ROOM_OVER_EM
}

pub fn zhuyin_stack_metrics(units: &[Unit], display: &[DisplayChar], reading_em: f64) -> (f64, f64) {
    let mut body_h = 0.0f64;
    let mut letter_count = 0usize;
    let mut has_neutral = false;
    let mut has_side = false;
    for u in units {
        let ch = display[u.display_range.0].original_ch;
        if is_zhuyin_side_tone(ch) {
            has_side = true;
        } else if is_zhuyin_neutral_tone(ch) {
            has_neutral = true;
            body_h += reading_em * ZHUYIN_NEUTRAL_HEIGHT_OVER_EM;
        } else {
            letter_count += 1;
            body_h += reading_em;
        }
    }
    if body_h == 0.0 {
        body_h = reading_em;
    }
    let top_tone_over = if letter_count == 1 && !has_neutral && has_side {
        reading_em * 0.5
    } else {
        0.0
    };
    (body_h, body_h + top_tone_over * 2.0)
}

#[allow(clippy::too_many_arguments)]
fn shape_auxiliary_string(
    base_story: &Story,
    text: &str,
    char_style: CharStyle,
    writing: WritingMode,
    shrink: f64,
    fonts: &dyn FontSource,
    session: &mut FontSession,
    consent: SubstitutionConsent,
    work: &mut Work<'_>,
) -> Result<ShapeOutcome, ComposeError> {
    let mini_story = Story {
        text: Arc::from(text),
        fonts: base_story.fonts.clone(),
        chars: vec![char_style].into(),
        paragraphs: vec![ParagraphStyle::default()].into(),
        runs: vec![(text.len() as u64, 0)].into(),
        para_rows: vec![(0, 0)].into(),
        spans: Vec::new().into(),
        writing: Some(writing),
        next_mark: None,
    };
    let mut analyzer = Analyzer::new();
    let mut analysis = Analysis::new();
    let analyzed = analyze_story(&mini_story, &mut analyzer, &mut analysis)?;
    let Some(para) = analyzed.paragraphs.first() else {
        return Ok(ShapeOutcome::Ready(crate::shape::ShapedParagraph {
            para_index: 0,
            display: Vec::new(),
            units: Vec::new(),
            insertion_face: None,
            insertion_base_size: 16.0,
            insertion_face_size: 16.0,
            annotations: ParagraphAnnotations::default(),
        }));
    };
    shape_paragraph_inner(
        &mini_story,
        para,
        shrink,
        fonts,
        session,
        None,
        consent,
        work,
        false,
    )
}

pub(crate) fn resolve_reading_style(
    story: &Story,
    para: &Paragraph,
    explicit: Option<u64>,
    base_start: usize,
    base_end: usize,
    layout: ReadingLayout,
) -> Result<CharStyle, ComposeError> {
    if let Some(idx) = explicit {
        return story
            .chars
            .get(idx as usize)
            .cloned()
            .ok_or(ComposeError::InvalidStory("Reading style index out of bounds"));
    }
    let base_ci = para
        .scalars
        .iter()
        .find(|s| s.story_start >= base_start && s.story_start < base_end)
        .map_or(para.insertion_style, |s| s.char_style);
    let mut inherited = story.chars[base_ci].clone();
    inherited.size = Some(layer_core::authored::text::default_reading_size_px(
        inherited.size.unwrap_or(16.0),
        layout,
    ));
    (inherited.decoration, inherited.emphasis, inherited.position, inherited.leading, inherited.baseline_shift) =
        (None, None, None, None, None);
    Ok(inherited)
}

impl ShapedReadingPair {
    pub(crate) fn refresh_metrics(&mut self, writing: WritingMode, shrink: f64) {
        self.reading_em = self.reading_style.size.unwrap_or(16.0) * shrink;
        self.natural_inline_len = match self.layout {
            ReadingLayout::Zhuyin => zhuyin_stack_metrics(&self.units, &self.display, self.reading_em).1,
            ReadingLayout::Apart | ReadingLayout::Together => self.units.iter().map(Unit::natural_inline_px).sum(),
        };
        let first_face = self.units.iter().find_map(|u| u.face.as_deref());
        let first_orient = self
            .units
            .first()
            .map_or(crate::display::ResolvedOrientation::Horizontal, |u| u.orientation);
        let reading_writing = match self.layout {
            ReadingLayout::Zhuyin => WritingMode::HorizontalTb,
            ReadingLayout::Apart | ReadingLayout::Together => writing,
        };
        let fm = face_line_metrics(
            first_face,
            self.reading_em,
            self.reading_style.scale_x.unwrap_or(1.0),
            self.reading_style.scale_y.unwrap_or(1.0),
            reading_writing,
            first_orient,
        );
        (self.ascent, self.descent) = (fm.ascent, fm.descent);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn shape_paragraph_annotations(
    story: &Story,
    para: &Paragraph,
    shrink: f64,
    fonts: &dyn FontSource,
    session: &mut FontSession,
    consent: SubstitutionConsent,
    work: &mut Work<'_>,
) -> Result<AnnotationsOutcome, ComposeError> {
    let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
    let mut pending: BTreeSet<AssetTicket> = BTreeSet::new();
    let mut choices: Vec<ChoiceReason> = Vec::new();
    let mut out = ParagraphAnnotations::default();

    let used_styles: BTreeSet<usize> = para.scalars.iter().map(|s| s.char_style).collect();
    for &c_idx in &used_styles {
        let style = &story.chars[c_idx];
        let Some(ref emph) = style.emphasis else {
            continue;
        };
        let mark_str = match &emph.kind {
            EmphasisKind::Dot => "\u{2022}",
            EmphasisKind::Sesame => "\u{FE45}",
            EmphasisKind::Own(s) => s.as_ref(),
        };
        if mark_str.is_empty() {
            continue;
        }
        let base_size = style.size.unwrap_or(16.0) * shrink;
        let mark_size = (base_size * 0.5).max(1.0);
        let lang = style.language.as_deref().unwrap_or("und");
        let is_over = resolve_emphasis_over(emph.side, lang, writing);

        let mut em_style = style.clone();
        em_style.size = Some(mark_size / shrink.max(1e-6));
        em_style.decoration = None;
        em_style.emphasis = None;
        em_style.position = None;
        em_style.leading = None;
        em_style.baseline_shift = None;

        match shape_auxiliary_string(
            story,
            mark_str,
            em_style,
            WritingMode::HorizontalTb,
            shrink,
            fonts,
            session,
            consent,
            work,
        )? {
            ShapeOutcome::Ready(sp) => {
                if let Some(unit) = sp.units.into_iter().next() {
                    out.emphasis_by_style.insert(
                        c_idx,
                        ShapedEmphasis {
                            unit,
                            display: sp.display,
                            mark_size,
                            is_over,
                        },
                    );
                }
            }
            ShapeOutcome::Pending(tickets) => {
                for t in tickets {
                    pending.insert(t);
                }
            }
            ShapeOutcome::NeedChoice(rs) => choices.extend(rs),
            ShapeOutcome::Cancelled => return Ok(AnnotationsOutcome::Cancelled),
        }
    }

    for sp in story.spans.iter() {
        let SpanBody::Reading(ref reading) = sp.body else {
            continue;
        };
        let sp_start = sp.range.start as usize;
        let sp_end = sp.range.end().unwrap_or(sp.range.start) as usize;
        if sp_end <= para.story_start || sp_start >= para.story_end {
            continue;
        }

        let layout = reading.layout.unwrap_or(ReadingLayout::Apart);
        let side = reading.side.unwrap_or(ReadingSide::Auto);
        let overhang = reading.overhang.unwrap_or(ReadingOverhang::Auto);
        let is_over = side != ReadingSide::Under;

        let mut b_cursor = sp_start;
        let mut a_cursor = 0usize;
        for (p_idx, pair) in reading.pairs.iter().enumerate() {
            let b_start = b_cursor;
            let b_end = b_cursor + pair.base_len as usize;
            let a_start = a_cursor;
            let a_end = a_cursor + pair.text.len();
            b_cursor = b_end;
            a_cursor = a_end;

            if b_end <= para.story_start || b_start >= para.story_end {
                continue;
            }
            if pair.text.is_empty() {
                continue;
            }

            let reading_style = resolve_reading_style(story, para, reading.style, b_start, b_end, layout)?;
            let reading_writing = match layout {
                ReadingLayout::Zhuyin => WritingMode::HorizontalTb,
                ReadingLayout::Apart | ReadingLayout::Together => writing,
            };

            match shape_auxiliary_string(
                story,
                &pair.text,
                reading_style.clone(),
                reading_writing,
                shrink,
                fonts,
                session,
                consent,
                work,
            )? {
                ShapeOutcome::Ready(sp_read) => {
                    let mut rp = ShapedReadingPair {
                        mark: sp.mark,
                        pair_index: p_idx,
                        base_start: b_start,
                        base_end: b_end,
                        aux_start: a_start,
                        aux_end: a_end,
                        text: Arc::clone(&pair.text),
                        layout,
                        overhang,
                        is_over,
                        reading_style,
                        units: sp_read.units,
                        display: sp_read.display,
                        natural_inline_len: 0.0,
                        reading_em: 0.0,
                        ascent: 0.0,
                        descent: 0.0,
                    };
                    rp.refresh_metrics(writing, shrink);
                    out.reading_pairs.push(rp);
                }
                ShapeOutcome::Pending(tickets) => {
                    for t in tickets {
                        pending.insert(t);
                    }
                }
                ShapeOutcome::NeedChoice(rs) => choices.extend(rs),
                ShapeOutcome::Cancelled => return Ok(AnnotationsOutcome::Cancelled),
            }
        }
    }

    if !pending.is_empty() {
        return Ok(AnnotationsOutcome::Pending(pending.into_iter().collect()));
    }
    if !choices.is_empty() {
        return Ok(AnnotationsOutcome::NeedChoice(choices));
    }
    Ok(AnnotationsOutcome::Ready(out))
}

pub fn unit_zhuyin_extra_advance(
    unit: &Unit,
    annotations: &ParagraphAnnotations,
    writing: WritingMode,
) -> f64 {
    if writing != WritingMode::HorizontalTb {
        return 0.0;
    }
    for rp in &annotations.reading_pairs {
        if rp.layout == ReadingLayout::Zhuyin && unit.story_end == rp.base_end {
            return zhuyin_room_px(rp.reading_em);
        }
    }
    0.0
}

pub struct CombinedSideRow<'a> {
    pub is_over: bool,
    pub pairs: Vec<&'a ShapedReadingPair>,
    pub total_len: f64,
}

pub fn combined_cell_side_rows<'a>(
    pairs: &'a [ShapedReadingPair],
    u_start: usize,
    u_end: usize,
) -> Vec<CombinedSideRow<'a>> {
    let mut sides: [Vec<&'a ShapedReadingPair>; 2] = [Vec::new(), Vec::new()];
    for rp in pairs {
        if rp.layout != ReadingLayout::Zhuyin && rp.base_start >= u_start && rp.base_end <= u_end {
            sides[usize::from(!rp.is_over)].push(rp);
        }
    }
    sides
        .into_iter()
        .zip([true, false])
        .filter(|(ps, _)| !ps.is_empty())
        .map(|(ps, is_over)| {
            let total_len = ps.iter().map(|rp| rp.natural_inline_len).sum();
            CombinedSideRow { is_over, pairs: ps, total_len }
        })
        .collect()
}

pub fn widen_for_readings(
    units: &[Unit],
    unit_metrics: &mut [UnitMetrics],
    annotations: &ParagraphAnnotations,
    writing: WritingMode,
) {
    let is_vert = writing != WritingMode::HorizontalTb;
    let pairs = &annotations.reading_pairs;
    let advances: Vec<f64> = unit_metrics.iter().map(|m| m.inline_advance).collect();
    for (at, rp) in pairs.iter().enumerate().filter(|(_, rp)| is_vert || rp.layout != ReadingLayout::Zhuyin) {
        let first = units.partition_point(|u| u.story_end <= rp.base_start);
        let end = units.partition_point(|u| u.story_start < rp.base_end);
        if first >= end {
            continue;
        }
        let cell = &units[first];
        let cell_rows = if matches!(cell.kind, UnitKind::Combined(_)) {
            combined_cell_side_rows(pairs, cell.story_start, cell.story_end)
        } else {
            Vec::new()
        };
        let row = cell_rows
            .into_iter()
            .find(|row| row.pairs.iter().any(|&p| std::ptr::eq(p, rp)))
            .unwrap_or_else(|| CombinedSideRow {
                is_over: rp.layout == ReadingLayout::Zhuyin || rp.is_over,
                pairs: vec![rp],
                total_len: rp.natural_inline_len,
            });
        let spacing: f64 = unit_metrics[first..end - 1].iter().map(|m| m.tracking_after).sum();
        let excess = row.total_len - advances[first..end].iter().sum::<f64>() - spacing;
        let joined = first.checked_sub(1).filter(|_| at > 0 && continues_reading(&pairs[at - 1], rp) && cell.story_start == rp.base_start);
        let gap_before = joined.map_or(0.0, |i| unit_metrics[i].tracking_after);
        if excess.max(excess - gap_before) <= 1e-6 {
            continue;
        }
        let half_excess = 0.5 * excess.max(0.0);
        let may_overhang = row.pairs.iter().all(|p| p.overhang == ReadingOverhang::Auto);
        let ends = [
            (first, first.checked_sub(1), row.pairs[0]),
            (end - 1, Some(end), row.pairs[row.pairs.len() - 1]),
        ];
        for (side, (unit, beside, outer)) in ends.into_iter().enumerate() {
            let over = beside
                .filter(|&i| {
                    may_overhang
                        && units.get(i).is_some_and(|adj| {
                            adj.bidi_level == units[unit].bidi_level
                                && !unit_has_same_side_reading(adj.story_start, adj.story_end, row.is_over, is_vert, annotations)
                        })
                })
                .map_or(0.0, |i| half_excess.min(0.5 * outer.reading_em).min(0.5 * advances[i]));
            let over = if joined.is_some() && side == 0 { half_excess - (excess - gap_before - half_excess).max(0.0) } else { over };
            unit_metrics[unit].reserve_reading_side(side, half_excess, over);
        }
    }
}

fn continues_reading(before: &ShapedReadingPair, pair: &ShapedReadingPair) -> bool {
    pair.layout == ReadingLayout::Together && before.mark == pair.mark && before.base_end == pair.base_start
}

pub fn close_up_together_words(units: &[Unit], line: &mut [(usize, u8, UnitMetrics)], pairs: &[ShapedReadingPair]) {
    for row in pairs.chunk_by(continues_reading) {
        let (from, to) = (row[0].base_start, row[row.len() - 1].base_end);
        let word = units.partition_point(|u| u.story_end <= from)..units.partition_point(|u| u.story_start < to);
        let stands_apart = |u: &Unit| {
            u.bidi_level != units[word.start].bidi_level
                || pairs.iter().filter(|p| p.base_start < u.story_end && p.base_end > u.story_start).count() > 1
        };
        if row.len() < 2 || word.is_empty() || units[word.clone()].iter().any(stands_apart) {
            continue;
        }
        let letters = &mut line[word];
        let last = letters.len() - 1;
        let mut reach = letters[0].2.reading_over[0] + letters[last].2.reading_over[1];
        for (_, _, um) in letters.iter_mut() {
            reach += um.reading_pad[0] + um.reading_pad[1];
            um.set_reading_pad(0, 0.0);
            um.set_reading_pad(1, 0.0);
        }
        for (side, i) in [0, last].into_iter().enumerate() {
            let um = &mut letters[i].2;
            um.set_reading_pad(side, 0.5 * reach - um.reading_over[side]);
        }
    }
}

fn unit_has_same_side_reading(
    u_start: usize,
    u_end: usize,
    is_over: bool,
    is_vert: bool,
    annotations: &ParagraphAnnotations,
) -> bool {
    annotations.reading_pairs.iter().any(|rp| {
        (is_vert || rp.layout != ReadingLayout::Zhuyin)
            && (rp.layout == ReadingLayout::Zhuyin || rp.is_over) == is_over
            && u_start < rp.base_end
            && u_end > rp.base_start
    })
}
