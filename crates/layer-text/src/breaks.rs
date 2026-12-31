use crate::analyze::{BreakKind, Paragraph};
use crate::annotations::close_up_together_words;
use crate::api::{AutoBlockAdjustment, ComposeError, Work};
use crate::curve::{CurveSample, MeasuredCurve, frame_curve, path_alignment_shift, path_anchor_offset};
use crate::east_asian::{unit_is_hanging_stop, unit_placed_ink_inline_end};
use crate::metrics::{
    LineBandMetrics, UnitMetrics, apply_annotation_unit_widths, compute_band_metrics,
    first_line_inset_of_units, first_line_inset_when_empty, insertion_band_metrics, measure_unit,
    paragraph_indents, paragraph_spacing,
};
use crate::outlines::OutlineCache;
use crate::shape::{ShapedGlyph, ShapedParagraph, Unit, UnitKind, probe_tatweel_growth};
use icu_properties::{CodePointMapData, props::GeneralCategory};
use layer_core::authored::{
    Affine64,
    text::{
        BlockAlign, BoxSizing, Frame, FrameKind, HangingStops, Justification, LineBreaks,
        ParagraphStyle, PathAlign, Story, TextAlign, WritingMode, canon_f64,
    },
};

use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct PlacedUnit {
    pub para_index: usize,
    pub unit_index: usize,
    pub bidi_level: u8,
    pub inline_offset: f64,
    pub inline_advance: f64,
    pub tracking_after: f64,
    pub extra_justify: f64,
    pub is_trailing_ws: bool,
    pub metrics: UnitMetrics,
    pub path_sample: Option<CurveSample>,
    pub path_normal_shift: f64,
    pub override_glyphs: Option<Vec<ShapedGlyph>>,
}

#[derive(Clone, Debug)]
pub struct PlacedLine {
    pub row: u64,
    pub region: u64,
    pub para_index: usize,
    pub story_start: usize,
    pub story_end: usize,
    pub content_end: usize,
    pub unit_range: (usize, usize),
    pub baseline_origin: [f64; 2],
    pub tangent: [f64; 2],
    pub band: LineBandMetrics,
    pub paragraph_level: u8,
    pub inline_start: f64,
    pub inline_end: f64,
    pub is_last_line_of_para: bool,
    pub visual_units: Vec<PlacedUnit>,
}

#[derive(Clone, Debug)]
pub struct FlowLayout {
    pub lines: Vec<PlacedLine>,
    pub consumed_end: usize,
    pub auto_block: Option<AutoBlockAdjustment>,
    pub has_single_letter_line: bool,
    pub path_curve: Option<(Arc<MeasuredCurve>, f64, f64)>,
}

pub(crate) struct LineStack {
    writing: WritingMode,
    in_box: bool,
    pub(crate) baselines: Vec<f64>,
    last_letters_and_lanes: [f64; 2],
    pub(crate) end: f64,
}

impl LineStack {
    pub(crate) fn new(writing: WritingMode, in_box: bool) -> Self {
        Self { writing, in_box, baselines: Vec::new(), last_letters_and_lanes: [0.0; 2], end: 0.0 }
    }

    pub(crate) fn wanted_baseline(
        &self,
        band: &LineBandMetrics,
        gap: f64,
        first_line_inset: impl FnOnce() -> f64,
    ) -> f64 {
        let (over, under) = ([band.ascent, band.over_lanes()], [band.descent, band.under_lanes()]);
        let [letters_before, lanes_before] =
            if self.writing == WritingMode::VerticalLr { under } else { over };
        let [last_letters, last_lanes] = self.last_letters_and_lanes;
        gap + match self.baselines.last() {
            None if self.in_box => lanes_before + first_line_inset(),
            None => 0.0,
            Some(last) if last_lanes + lanes_before > 0.0 => {
                last + band.leading.max(last_letters + last_lanes + lanes_before + letters_before)
            }
            Some(last) => last + band.leading,
        }
    }

    pub(crate) fn push_at(&mut self, baseline: f64, band: &LineBandMetrics) {
        let after = if self.writing == WritingMode::VerticalLr {
            [band.ascent, band.over_lanes()]
        } else {
            [band.descent, band.under_lanes()]
        };
        let end = baseline + after[0] + after[1];
        self.baselines.push(baseline);
        (self.last_letters_and_lanes, self.end) = (after, self.end.max(end));
    }

    pub(crate) fn push_unless_beyond(
        &mut self,
        limit: Option<f64>,
        band: &LineBandMetrics,
        gap: f64,
        first_line_inset: impl FnOnce() -> f64,
    ) -> bool {
        let baseline = self.wanted_baseline(band, gap, first_line_inset);
        let after = if self.writing == WritingMode::VerticalLr {
            band.ascent + band.over_lanes()
        } else {
            band.descent + band.under_lanes()
        };
        if limit.is_some_and(|limit| baseline + after > limit + 1e-6) {
            return false;
        }
        self.push_at(baseline, band);
        true
    }
}

pub(crate) struct ParaMetrics {
    pub(crate) unit_metrics: Vec<UnitMetrics>,
    pub(crate) stop_ink_ends: Vec<Option<f64>>,
    pub(crate) letter_prefix: Vec<u32>,
    pub(crate) hard_breaks: Vec<usize>,
    pub(crate) fallback_band: LineBandMetrics,
    pub(crate) p_before: f64,
    pub(crate) p_after: f64,
    pub(crate) hanging_stops: HangingStops,
}

impl ParaMetrics {
    pub(crate) fn letters_in(&self, start: usize, end: usize) -> u32 {
        self.letter_prefix[end] - self.letter_prefix[start]
    }

    pub(crate) fn segment_bounds(&self, unit_idx: usize, unit_count: usize) -> (usize, usize) {
        if self.hard_breaks.is_empty() {
            return (0, unit_count);
        }
        let pos = self.hard_breaks.partition_point(|&hb| hb < unit_idx);
        let start = if pos == 0 { 0 } else { self.hard_breaks[pos - 1] + 1 };
        let end = self.hard_breaks.get(pos).copied().unwrap_or(unit_count);
        (start, end)
    }
}

fn is_letter_scalar(row: &crate::analyze::ScalarRow, gc: GeneralCategory) -> bool {
    !row.ch.is_whitespace()
        && !row.is_control
        && !row.is_default_ignorable
        && !matches!(
            gc,
            GeneralCategory::SpaceSeparator
                | GeneralCategory::LineSeparator
                | GeneralCategory::ParagraphSeparator
                | GeneralCategory::Control
                | GeneralCategory::Format
                | GeneralCategory::Surrogate
                | GeneralCategory::Unassigned
                | GeneralCategory::ConnectorPunctuation
                | GeneralCategory::DashPunctuation
                | GeneralCategory::OpenPunctuation
                | GeneralCategory::ClosePunctuation
                | GeneralCategory::InitialPunctuation
                | GeneralCategory::FinalPunctuation
                | GeneralCategory::OtherPunctuation
        )
}

fn compute_letter_prefix(para: &Paragraph, sp: &ShapedParagraph) -> (Vec<u32>, Vec<usize>) {
    let gc_map = CodePointMapData::<GeneralCategory>::new();
    let mut prefix = Vec::with_capacity(sp.units.len() + 1);
    let mut hard_breaks = Vec::new();
    prefix.push(0);
    let mut acc = 0u32;
    let mut s_cursor = 0usize;
    let scalars = &para.scalars;
    for (u_idx, u) in sp.units.iter().enumerate() {
        if u.kind == UnitKind::HardBreak {
            hard_breaks.push(u_idx);
            prefix.push(acc);
            continue;
        }
        if matches!(u.kind, UnitKind::Tab) || u.is_whitespace || u.is_default_ignorable {
            prefix.push(acc);
            continue;
        }
        if s_cursor > 0 && scalars.get(s_cursor).is_none_or(|s| s.local_start > u.local_start) {
            s_cursor = scalars.partition_point(|s| s.local_end <= u.local_start);
        }
        while s_cursor < scalars.len() && scalars[s_cursor].local_end <= u.local_start {
            s_cursor += 1;
        }
        let mut i = s_cursor;
        let mut unit_letters = 0u32;
        let mut in_grapheme = false;
        let mut grapheme_is_letter = false;
        while i < scalars.len() && scalars[i].local_start < u.local_end {
            let row = &scalars[i];
            if !in_grapheme || row.is_grapheme_start {
                if in_grapheme && grapheme_is_letter {
                    unit_letters += 1;
                }
                in_grapheme = true;
                grapheme_is_letter = false;
            }
            if !grapheme_is_letter && is_letter_scalar(row, gc_map.get(row.ch)) {
                grapheme_is_letter = true;
            }
            i += 1;
        }
        if in_grapheme && grapheme_is_letter {
            unit_letters += 1;
        }
        s_cursor = i;
        acc += unit_letters;
        prefix.push(acc);
    }
    (prefix, hard_breaks)
}

pub(crate) fn prepare_para_metrics(
    story: &Story,
    para: &Paragraph,
    sp: &ShapedParagraph,
    writing: WritingMode,
    has_drawn_edge: bool,
    outline_cache: &mut OutlineCache,
) -> ParaMetrics {
    let para_style = &story.paragraphs[para.para_style];
    let (p_before, p_after) = paragraph_spacing(para_style, sp.insertion_base_size);
    let fallback_band =
        insertion_band_metrics(sp, story, para.para_style, para.insertion_style, writing);
    let mut unit_metrics: Vec<UnitMetrics> = sp
        .units
        .iter()
        .enumerate()
        .map(|(i, u)| measure_unit(u, sp.units.get(i + 1), &sp.display, story, para_style, writing))
        .collect();
    apply_annotation_unit_widths(&sp.units, &mut unit_metrics, &sp.annotations, writing);
    let hanging_stops = para_style.hanging_stops.unwrap_or(HangingStops::Off);
    let stop_ink_ends: Vec<Option<f64>> = if hanging_stops == HangingStops::WhenNeeded {
        sp.units
            .iter()
            .map(|u| {
                let has_reading = || sp.annotations.reading_pairs.iter().any(|rp| rp.base_start < u.story_end && rp.base_end > u.story_start);
                if unit_is_hanging_stop(u, &sp.display) && !has_reading() {
                    if has_drawn_edge {
                        unit_placed_ink_inline_end(
                            u,
                            &sp.display,
                            story,
                            para_style,
                            writing,
                            outline_cache,
                        )
                    } else {
                        Some(0.0)
                    }
                } else {
                    None
                }
            })
            .collect()
    } else {
        vec![None; sp.units.len()]
    };
    let (letter_prefix, hard_breaks) = compute_letter_prefix(para, sp);
    ParaMetrics {
        unit_metrics,
        stop_ink_ends,
        letter_prefix,
        hard_breaks,
        fallback_band,
        p_before,
        p_after,
        hanging_stops,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_placed_line(
    row: u64,
    region: u64,
    para_index: usize,
    para: &Paragraph,
    sp: &ShapedParagraph,
    unit_metrics: &[UnitMetrics],
    story: &Story,
    start: usize,
    end: usize,
    is_last: bool,
    measure: Option<f64>,
    indents: (f64, f64),
    baseline_origin: [f64; 2],
    tangent: [f64; 2],
    band: LineBandMetrics,
) -> PlacedLine {
    let para_style = &story.paragraphs[para.para_style];
    let trimmed_end = logical_trimmed_end(&sp.units, start, end);
    let avail = measure.map(|w| w - indents.0 - indents.1);
    let visual_raw = reorder_line_visual(sp, unit_metrics, start, end, para.paragraph_level, avail);
    let mut visual_units: Vec<PlacedUnit> = visual_raw
        .into_iter()
        .map(|(u_idx, lvl, um)| PlacedUnit {
            para_index,
            unit_index: u_idx,
            bidi_level: lvl,
            inline_offset: 0.0,
            inline_advance: um.inline_advance,
            tracking_after: um.tracking_after,
            extra_justify: 0.0,
            is_trailing_ws: u_idx >= trimmed_end,
            metrics: um,
            path_sample: None,
            path_normal_shift: 0.0,
            override_glyphs: None,
        })
        .collect();
    let align = resolve_effective_align(para_style, is_last, measure.is_some());
    let (inline_start, inline_end) = apply_alignment_and_justify(
        &mut visual_units,
        sp,
        story,
        para_style,
        align,
        para.paragraph_level,
        measure,
        indents.0,
        indents.1,
    );
    let story_start = sp.units[start].story_start;
    let story_end = sp.units[end - 1].story_end;
    let content_end = if sp.units[end - 1].kind == UnitKind::HardBreak {
        sp.units[end - 1].story_start
    } else {
        story_end
    };
    PlacedLine {
        row,
        region,
        para_index,
        story_start,
        story_end,
        content_end,
        unit_range: (start, end),
        baseline_origin,
        tangent,
        band,
        paragraph_level: para.paragraph_level,
        inline_start,
        inline_end,
        is_last_line_of_para: is_last,
        visual_units,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_empty_placed_line(
    row: u64,
    region: u64,
    para_index: usize,
    para: &Paragraph,
    sp: &ShapedParagraph,
    story: &Story,
    story_at: (usize, usize),
    unit_at: usize,
    measure: Option<f64>,
    align_empty: bool,
    baseline_origin: [f64; 2],
    tangent: [f64; 2],
    band: LineBandMetrics,
) -> PlacedLine {
    let (inline_start, inline_end) = if align_empty {
        let para_style = &story.paragraphs[para.para_style];
        let (s_ind, e_ind) = paragraph_indents(para_style, sp.insertion_base_size, true);
        let align = resolve_effective_align(para_style, true, measure.is_some());
        let mut empty_vis = Vec::new();
        apply_alignment_and_justify(
            &mut empty_vis,
            sp,
            story,
            para_style,
            align,
            para.paragraph_level,
            measure,
            s_ind,
            e_ind,
        )
    } else {
        (0.0, 0.0)
    };
    PlacedLine {
        row,
        region,
        para_index,
        story_start: story_at.0,
        story_end: story_at.1,
        content_end: story_at.1,
        unit_range: (unit_at, unit_at),
        baseline_origin,
        tangent,
        band,
        paragraph_level: para.paragraph_level,
        inline_start,
        inline_end,
        is_last_line_of_para: true,
        visual_units: Vec::new(),
    }
}

fn is_formatting_or_ws_for_l1(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
        )
}

pub(crate) fn reorder_line_visual(
    shaped: &ShapedParagraph,
    unit_metrics: &[UnitMetrics],
    start: usize,
    end: usize,
    para_level: u8,
    avail: Option<f64>,
) -> Vec<(usize, u8, UnitMetrics)> {
    if start >= end {
        return Vec::new();
    }
    let mut items: Vec<(usize, u8, UnitMetrics)> = (start..end)
        .map(|u_idx| {
            let u = &shaped.units[u_idx];
            (u_idx, u.bidi_level, unit_metrics[u_idx])
        })
        .collect();

    let last_visible = |end: usize| (start..end).rev().find(|&i| is_visible(&shaped.units[i]));
    let last_stop_hangs = avail.is_some_and(|w| measure_span_trimmed(&shaped.units, unit_metrics, start, end) > w + 1e-6);
    let last = last_visible(end).and_then(|i| if last_stop_hangs { last_visible(i) } else { Some(i) });
    items[0].2.stand_at_line_edge(0);
    if let Some(i) = last {
        items[i - start].2.stand_at_line_edge(1);
    }
    close_up_together_words(&shaped.units[start..end], &mut items, &shaped.annotations.reading_pairs);

    for item in items.iter_mut().rev() {
        let u = &shaped.units[item.0];
        let all_resettable = shaped.display[u.display_range.0..u.display_range.1]
            .iter()
            .all(|d| is_formatting_or_ws_for_l1(d.original_ch));
        if all_resettable || u.kind == UnitKind::HardBreak || u.kind == UnitKind::Tab {
            item.1 = para_level;
        } else {
            break;
        }
    }

    let mut max_level = 0u8;
    let mut min_odd = u8::MAX;
    for &(_, lvl, _) in &items {
        if lvl > max_level {
            max_level = lvl;
        }
        if lvl % 2 == 1 && lvl < min_odd {
            min_odd = lvl;
        }
    }
    if min_odd <= max_level {
        for (_, _, um) in items.iter_mut().filter(|(_, lvl, _)| lvl % 2 == 1) {
            um.reading_pad.swap(0, 1);
            um.reading_over.swap(0, 1);
        }
        for lvl in (min_odd..=max_level).rev() {
            let mut i = 0usize;
            while i < items.len() {
                if items[i].1 >= lvl {
                    let s = i;
                    while i < items.len() && items[i].1 >= lvl {
                        i += 1;
                    }
                    let run = &mut items[s..i];
                    let mut gap = run[run.len() - 1].2.tracking_after;
                    for (_, _, um) in run.iter_mut() {
                        std::mem::swap(&mut gap, &mut um.tracking_after);
                    }
                    run.reverse();
                } else {
                    i += 1;
                }
            }
        }
    }
    items
}

fn is_visible(unit: &Unit) -> bool {
    !unit.is_whitespace && unit.kind != UnitKind::HardBreak
}

#[derive(Clone, Copy, Default)]
struct LineExtent {
    pen: f64,
    visible: f64,
}

impl LineExtent {
    fn with_unit(self, units: &[Unit], unit_metrics: &[UnitMetrics], start: usize, i: usize) -> Self {
        let um = &unit_metrics[i];
        let gap = if i > start { unit_metrics[i - 1].tracking_after } else { um.reading_over[0] };
        let pen = self.pen + gap + um.inline_advance;
        let visible = if is_visible(&units[i]) { self.visible.max(pen + um.reading_over[1]) } else { self.visible };
        Self { pen, visible }
    }
}

fn measure_span_trimmed(
    units: &[Unit],
    unit_metrics: &[UnitMetrics],
    start: usize,
    end: usize,
) -> f64 {
    (start..end).fold(LineExtent::default(), |line, i| line.with_unit(units, unit_metrics, start, i)).visible
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn find_next_line_break(
    units: &[Unit],
    unit_metrics: &[UnitMetrics],
    start: usize,
    first_end: usize,
    measure: Option<f64>,
    box_edge_inline: Option<f64>,
    hanging_stops: HangingStops,
    stop_ink_ends: &[Option<f64>],
    allow_emergency: bool,
) -> Option<(usize, bool)> {
    let n = units.len();
    if start >= n {
        return None;
    }

    if let Some(lim) = measure
        && lim < 0.0
    {
        return None;
    }

    if measure.is_none() {
        for (i, u) in units.iter().enumerate().skip(start) {
            if u.kind == UnitKind::HardBreak {
                return Some((i + 1, true));
            }
        }
        return Some((n, false));
    }

    let max_w = measure.unwrap();
    let mut last_allowed_end: Option<usize> = None;
    let mut last_emergency_end: Option<usize> = None;
    let mut line = LineExtent::default();

    for i in start..n {
        let u = &units[i];
        if u.kind == UnitKind::HardBreak {
            return Some((i + 1, true));
        }

        if i >= first_end {
            match u.break_before {
                BreakKind::Allowed => {
                    if line.visible <= max_w + 1e-6 {
                        last_allowed_end = Some(i);
                    }
                }
                BreakKind::Emergency => {
                    if allow_emergency && line.visible <= max_w + 1e-6 {
                        last_emergency_end = Some(i);
                    }
                }
                BreakKind::Hard => {
                    return Some((i, true));
                }
                BreakKind::Forbidden => {}
            }
        }

        let longer = line.with_unit(units, unit_metrics, start, i);

        if !u.is_whitespace && longer.visible > max_w + 1e-6 {
            let gap = if i > start { unit_metrics[i - 1].reading_over[1] + unit_metrics[i - 1].tracking_after } else { 0.0 };
            let can_hang = hanging_stops == HangingStops::WhenNeeded
                && line.visible <= max_w + 1e-6
                && stop_ink_ends[i].is_some_and(|ink_end| {
                    box_edge_inline.is_none_or(|edge| line.pen + gap + ink_end <= edge + 1e-6)
                })
                && (i + 1 == n
                    || units[i + 1].kind == UnitKind::HardBreak
                    || units[i + 1].is_whitespace
                    || units[i + 1].break_before == BreakKind::Allowed);
            if can_hang {
                let mut end = i + 1;
                while end < n && units[end].is_whitespace && units[end].kind != UnitKind::HardBreak
                {
                    end += 1;
                }
                if end < n && units[end].kind == UnitKind::HardBreak {
                    return Some((end + 1, true));
                }
                return Some((end, false));
            }
            if let Some(allowed) = last_allowed_end {
                let mut end = allowed;
                while end < n && units[end].is_whitespace && units[end].kind != UnitKind::HardBreak
                {
                    end += 1;
                }
                if end < n && units[end].kind == UnitKind::HardBreak {
                    return Some((end + 1, true));
                }
                return Some((end, false));
            }
            if let Some(emerg) = last_emergency_end {
                return Some((emerg, false));
            }
            return None;
        }

        line = longer;
    }

    if line.visible <= max_w + 1e-6 {
        return Some((n, false));
    }
    if let Some(allowed) = last_allowed_end {
        let mut end = allowed;
        while end < n && units[end].is_whitespace && units[end].kind != UnitKind::HardBreak {
            end += 1;
        }
        return Some((end, false));
    }
    last_emergency_end.map(|e| (e, false))
}

#[derive(Clone, Copy)]
pub(crate) struct EvenSlot {
    pub(crate) measure: f64,
    pub(crate) edge: Option<f64>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn find_even_breaks_for_slots(
    units: &[Unit],
    unit_metrics: &[UnitMetrics],
    seg_start: usize,
    seg_end: usize,
    slots: &[EvenSlot],
    hanging_stops: HangingStops,
    stop_ink_ends: &[Option<f64>],
    min_letters: Option<(&[u32], u32)>,
    work: &mut Work<'_>,
) -> Result<Option<Vec<(usize, usize)>>, ComposeError> {
    let k_target = slots.len();
    if k_target <= 1 || seg_start >= seg_end {
        return Ok(None);
    }
    let has_trailing_hard = units[seg_end - 1].kind == UnitKind::HardBreak;
    let content_end = if has_trailing_hard {
        seg_end - 1
    } else {
        seg_end
    };
    if seg_start >= content_end {
        return Ok(None);
    }

    let mut break_pts: Vec<usize> = vec![seg_start];
    for (i, u) in units.iter().enumerate().take(content_end).skip(seg_start + 1) {
        if u.break_before == BreakKind::Allowed {
            break_pts.push(i);
        }
    }
    if break_pts.last().copied() != Some(content_end) {
        break_pts.push(content_end);
    }
    let m = break_pts.len();
    if m <= 2 || k_target > m - 1 {
        return Ok(None);
    }

    work.charge_states((k_target * m) as u64)?;

    let mut best_cost = vec![vec![f64::INFINITY; m]; k_target + 1];
    let mut pred = vec![vec![usize::MAX; m]; k_target + 1];
    best_cost[0][0] = 0.0;

    for (k, slot) in slots.iter().enumerate() {
        let w = slot.measure;
        if w <= 0.0 {
            return Ok(None);
        }
        for i in 0..(m - 1) {
            let base_cost = best_cost[k][i];
            if !base_cost.is_finite() {
                continue;
            }
            let u_start = break_pts[i];
            for j in (i + 1)..m {
                work.charge_transitions(1)?;
                let u_end = break_pts[j];
                let used_raw = measure_span_trimmed(units, unit_metrics, u_start, u_end);
                let used = if used_raw > w + 1e-6 {
                    let trimmed_end = logical_trimmed_end(units, u_start, u_end);
                    if hanging_stops == HangingStops::WhenNeeded
                        && trimmed_end > u_start
                        && let Some(ink_end) = stop_ink_ends[trimmed_end - 1]
                    {
                        let prev_end = trimmed_end - 1;
                        let prev_w = measure_span_trimmed(units, unit_metrics, u_start, prev_end);
                        let trk = if prev_end > u_start {
                            unit_metrics[prev_end - 1].tracking_after
                        } else {
                            0.0
                        };
                        if prev_w <= w + 1e-6
                            && slot.edge.is_none_or(|e| prev_w + trk + ink_end <= e + 1e-6)
                        {
                            prev_w
                        } else {
                            break;
                        }
                    } else {
                        break;
                    }
                } else {
                    used_raw
                };
                if let Some((prefix, min_l)) = min_letters
                    && prefix[u_end] - prefix[u_start] < min_l
                {
                    continue;
                }
                let slack_frac = (1.0 - used / w).max(0.0);
                let cand = base_cost + slack_frac * slack_frac;
                let prev_best = best_cost[k + 1][j];
                if cand < prev_best - 1e-12
                    || ((cand - prev_best).abs() <= 1e-12
                        && pred[k + 1][j] != usize::MAX
                        && i > pred[k + 1][j])
                {
                    best_cost[k + 1][j] = cand;
                    pred[k + 1][j] = i;
                }
            }
        }
    }

    if !best_cost[k_target][m - 1].is_finite() {
        return Ok(None);
    }

    let mut ranges = Vec::with_capacity(k_target);
    let mut j = m - 1;
    for k in (1..=k_target).rev() {
        let i = pred[k][j];
        if i == usize::MAX {
            return Ok(None);
        }
        let s = break_pts[i];
        let e = if k == k_target { seg_end } else { break_pts[j] };
        ranges.push((s, e));
        j = i;
    }
    ranges.reverse();
    Ok(Some(ranges))
}

#[allow(clippy::too_many_arguments)]
fn find_even_segment_breaks(
    units: &[Unit],
    unit_metrics: &[UnitMetrics],
    seg_start: usize,
    seg_end: usize,
    first_w: f64,
    rest_w: f64,
    first_edge: Option<f64>,
    rest_edge: Option<f64>,
    hanging_stops: HangingStops,
    stop_ink_ends: &[Option<f64>],
    allow_emergency: bool,
    work: &mut Work<'_>,
) -> Result<Option<Vec<(usize, usize)>>, ComposeError> {
    if seg_start >= seg_end {
        return Ok(Some(Vec::new()));
    }
    let has_trailing_hard = units[seg_end - 1].kind == UnitKind::HardBreak;
    let content_end = if has_trailing_hard {
        seg_end - 1
    } else {
        seg_end
    };
    if seg_start == content_end {
        return Ok(Some(vec![(seg_start, seg_end)]));
    }

    let mut greedy_lines: Vec<(usize, usize)> = Vec::new();
    let mut cur = seg_start;
    let mut is_first = true;
    while cur < seg_end {
        let w = if is_first { first_w } else { rest_w };
        let edge = if is_first { first_edge } else { rest_edge };
        let Some((end, _)) = find_next_line_break(
            units,
            unit_metrics,
            cur,
            cur + 1,
            Some(w),
            edge,
            hanging_stops,
            stop_ink_ends,
            allow_emergency,
        ) else {
            return Ok(None);
        };
        let end = end.min(seg_end);
        greedy_lines.push((cur, end));
        cur = end;
        is_first = false;
    }
    let k_target = greedy_lines.len();
    if k_target <= 1 {
        return Ok(Some(greedy_lines));
    }

    let slots: Vec<EvenSlot> = (0..k_target)
        .map(|k| EvenSlot {
            measure: if k == 0 { first_w } else { rest_w },
            edge: if k == 0 { first_edge } else { rest_edge },
        })
        .collect();
    Ok(Some(
        find_even_breaks_for_slots(
            units,
            unit_metrics,
            seg_start,
            seg_end,
            &slots,
            hanging_stops,
            stop_ink_ends,
            None,
            work,
        )?
        .unwrap_or(greedy_lines),
    ))
}

pub(crate) fn resolve_effective_align(
    para: &ParagraphStyle,
    is_last_line: bool,
    is_bounded: bool,
) -> TextAlign {
    let base = para.alignment.unwrap_or(TextAlign::Start);
    if base == TextAlign::Justify {
        if !is_bounded {
            return TextAlign::Start;
        }
        if is_last_line {
            return para.last_line.unwrap_or(TextAlign::Start);
        }
    }
    base
}

pub(crate) fn logical_trimmed_end(units: &[Unit], start: usize, end: usize) -> usize {
    let mut trimmed = end;
    while trimmed > start {
        let u = &units[trimmed - 1];
        if u.kind == UnitKind::HardBreak || (u.is_whitespace && u.kind != UnitKind::Tab) {
            trimmed -= 1;
        } else {
            break;
        }
    }
    trimmed
}

fn visual_visible_span(visual: &[PlacedUnit]) -> (usize, usize, f64) {
    let Some(first_vis) = visual.iter().position(|pu| !pu.is_trailing_ws) else {
        return (0, 0, 0.0);
    };
    let last_vis = visual.iter().rposition(|pu| !pu.is_trailing_ws).unwrap();
    let mut w = 0.0f64;
    for (i, pu) in visual.iter().enumerate().take(last_vis + 1).skip(first_vis) {
        w += pu.inline_advance + pu.extra_justify;
        if i < last_vis {
            w += pu.tracking_after;
        }
    }
    (first_vis, last_vis + 1, w)
}

fn units_joined(units: &[Unit], left_u: usize, right_u: usize) -> bool {
    if right_u == left_u + 1 {
        units[left_u].joins_next || units[right_u].joins_prev
    } else if left_u == right_u + 1 {
        units[right_u].joins_next || units[left_u].joins_prev
    } else {
        false
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_alignment_and_justify(
    visual: &mut [PlacedUnit],
    shaped: &ShapedParagraph,
    story: &Story,
    para_style: &ParagraphStyle,
    align: TextAlign,
    para_level: u8,
    measure: Option<f64>,
    start_indent: f64,
    end_indent: f64,
) -> (f64, f64) {
    let units = &shaped.units;
    let is_rtl_para = para_level % 2 == 1;
    let Some(box_w) = measure else {
        let (first_vis, vis_end, vis_total) = visual_visible_span(visual);
        let vis_origin = match align {
            TextAlign::Start | TextAlign::Justify => {
                if is_rtl_para {
                    -start_indent - vis_total
                } else {
                    start_indent
                }
            }
            TextAlign::End => {
                if is_rtl_para {
                    end_indent
                } else {
                    -end_indent - vis_total
                }
            }
            TextAlign::Center => -vis_total * 0.5,
            TextAlign::Left => start_indent,
            TextAlign::Right => -end_indent - vis_total,
        };
        let mut leading_w = 0.0f64;
        if vis_end > first_vis {
            for pu in visual.iter().take(first_vis) {
                leading_w += pu.inline_advance + pu.extra_justify + pu.tracking_after;
            }
        }
        let v_len = visual.len();
        let start_cursor = vis_origin - leading_w;
        let mut cursor = start_cursor;
        for (i, pu) in visual.iter_mut().enumerate() {
            pu.inline_offset = cursor;
            cursor += pu.inline_advance + pu.extra_justify;
            if i + 1 < v_len {
                cursor += pu.tracking_after;
            }
        }
        return (start_cursor, cursor);
    };

    let low = if is_rtl_para { end_indent } else { start_indent };
    let high = box_w - if is_rtl_para { start_indent } else { end_indent };
    let avail = (high - low).max(0.0);

    if align == TextAlign::Justify && visual.len() > 1 {
        let (first_vis, vis_end, trimmed_total) = visual_visible_span(visual);
        let mut slack = avail - trimmed_total;

        if slack > 1e-6
            && vis_end > first_vis
            && para_style.justification.unwrap_or(Justification::Auto) == Justification::Auto
        {
            let mut candidates: Vec<(usize, usize)> = (first_vis..vis_end)
                .filter_map(|i| {
                    let u_idx = visual[i].unit_index;
                    let prev_u = u_idx.checked_sub(1)?;
                    if !units[u_idx].safe_to_insert_tatweel
                        || !units[prev_u].joins_next
                        || !units[u_idx].joins_prev
                    {
                        return None;
                    }
                    let prev_vis = [i.wrapping_sub(1), i + 1]
                        .into_iter()
                        .find(|j| (first_vis..vis_end).contains(j) && visual[*j].unit_index == prev_u)?;
                    Some((prev_u, prev_vis))
                })
                .collect();
            candidates.sort_by_key(|&(u_idx, _)| u_idx);

            for &(u_idx, vis_idx) in &candidates {
                if slack <= 1e-6 {
                    break;
                }
                let u = &units[u_idx];
                let lang = story.chars[u.first_char_style]
                    .language
                    .as_deref()
                    .unwrap_or("und");
                if let Some((raw_growth, new_glyphs)) = probe_tatweel_growth(u, &shaped.display, lang) {
                    let growth = raw_growth * visual[vis_idx].metrics.position_scale;
                    if growth <= slack + 1e-6 {
                        visual[vis_idx].extra_justify += growth;
                        visual[vis_idx].override_glyphs = Some(new_glyphs);
                        slack -= growth;
                    }
                }
            }
        }

        if slack > 1e-6 && vis_end > first_vis + 1 {
            let space_sites: Vec<usize> = (first_vis..vis_end)
                .filter(|&i| {
                    let u = &units[visual[i].unit_index];
                    u.is_whitespace && u.kind != UnitKind::Tab && u.kind != UnitKind::HardBreak
                })
                .collect();
            if !space_sites.is_empty() {
                let add = slack / space_sites.len() as f64;
                for &idx in &space_sites {
                    visual[idx].extra_justify += add;
                }
            } else {
                let gap_sites: Vec<usize> = (first_vis..(vis_end - 1))
                    .filter(|&i| {
                        let li = visual[i].unit_index;
                        let ri = visual[i + 1].unit_index;
                        units[li].kind != UnitKind::Tab
                            && units[ri].kind != UnitKind::Tab
                            && !units_joined(units, li, ri)
                    })
                    .collect();
                if !gap_sites.is_empty() {
                    let add = slack / gap_sites.len() as f64;
                    for &idx in &gap_sites {
                        visual[idx].extra_justify += add;
                    }
                }
            }
        }
    }

    let (first_vis, vis_end, final_vis_total) = visual_visible_span(visual);

    let vis_origin = match align {
        TextAlign::Left => low,
        TextAlign::Right => high - final_vis_total,
        TextAlign::Center => low + (avail - final_vis_total) * 0.5,
        TextAlign::Start => {
            if is_rtl_para {
                high - final_vis_total
            } else {
                low
            }
        }
        TextAlign::End => {
            if is_rtl_para {
                low
            } else {
                high - final_vis_total
            }
        }
        TextAlign::Justify => {
            if is_rtl_para && (avail - final_vis_total).abs() > 1e-4 {
                high - final_vis_total
            } else {
                low
            }
        }
    };

    let mut leading_w = 0.0f64;
    if vis_end > first_vis {
        for pu in visual.iter().take(first_vis) {
            leading_w += pu.inline_advance + pu.extra_justify + pu.tracking_after;
        }
    }

    let v_len = visual.len();
    let start_pos = vis_origin - leading_w;
    let mut cursor = start_pos;
    for (i, pu) in visual.iter_mut().enumerate() {
        pu.inline_offset = cursor;
        cursor += pu.inline_advance + pu.extra_justify;
        if i + 1 < v_len {
            cursor += pu.tracking_after;
        }
    }

    (start_pos, cursor)
}

fn flow_path(
    story: &Story,
    frame: &Frame,
    paragraphs: &[Paragraph],
    shaped: &[ShapedParagraph],
) -> Result<FlowLayout, ComposeError> {
    let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
    let curve = frame_curve(frame)?;
    let (win_start, win_len) = curve.resolve_window(frame.start, frame.end);
    let flip_normal = (frame.path_flags.unwrap_or(0) & 2) != 0;
    let path_align = frame.path_align.unwrap_or(PathAlign::Baseline);

    let Some(para) = paragraphs.first() else {
        return Ok(FlowLayout {
            lines: Vec::new(),
            consumed_end: 0,
            auto_block: None,
            has_single_letter_line: false,
            path_curve: None,
        });
    };
    let sp = &shaped[0];
    let para_style = &story.paragraphs[para.para_style];
    let fallback_band =
        insertion_band_metrics(sp, story, para.para_style, para.insertion_style, writing);
    let mut unit_metrics: Vec<UnitMetrics> = sp
        .units
        .iter()
        .enumerate()
        .map(|(i, u)| measure_unit(u, sp.units.get(i + 1), &sp.display, story, para_style, writing))
        .collect();
    apply_annotation_unit_widths(&sp.units, &mut unit_metrics, &sp.annotations, writing);
    let (s_ind, e_ind) = paragraph_indents(para_style, sp.insertion_base_size, true);
    let avail = (win_len - s_ind - e_ind).max(0.0);

    if sp.units.is_empty() || win_len <= 0.0 {
        let sample = curve.sample(win_start);
        let shift = path_alignment_shift(
            path_align,
            flip_normal,
            fallback_band.ascent,
            fallback_band.descent,
        );
        let orig = [
            canon_f64(sample.pos[0] + sample.tangent[1] * shift),
            canon_f64(sample.pos[1] - sample.tangent[0] * shift),
        ];
        if sp.units.is_empty() {
            return Ok(FlowLayout {
                lines: vec![PlacedLine {
                    row: 0,
                    region: 0,
                    para_index: 0,
                    story_start: 0,
                    story_end: 0,
                    content_end: 0,
                    unit_range: (0, 0),
                    baseline_origin: orig,
                    tangent: sample.tangent,
                    band: fallback_band,
                    paragraph_level: para.paragraph_level,
                    inline_start: 0.0,
                    inline_end: 0.0,
                    is_last_line_of_para: true,
                    visual_units: Vec::new(),
                }],
                consumed_end: 0,
                auto_block: None,
                has_single_letter_line: false,
                path_curve: None,
            });
        }
        return Ok(FlowLayout {
            lines: Vec::new(),
            consumed_end: 0,
            auto_block: None,
            has_single_letter_line: false,
            path_curve: None,
        });
    }

    let first_letter = sp.units.iter().position(|u| !u.is_whitespace).unwrap_or(0);
    let Some((end, _)) =
        find_next_line_break(&sp.units, &unit_metrics, 0, first_letter + 1, Some(avail), None, HangingStops::Off, &[], true)
    else {
        return Ok(FlowLayout {
            lines: Vec::new(),
            consumed_end: 0,
            auto_block: None,
            has_single_letter_line: false,
            path_curve: None,
        });
    };

    let band = compute_band_metrics(
        &sp.units,
        &unit_metrics,
        0,
        end,
        story,
        &sp.annotations,
        writing,
        fallback_band,
    );
    let normal_shift = path_alignment_shift(path_align, flip_normal, band.ascent, band.descent);

    let trimmed_end = logical_trimmed_end(&sp.units, 0, end);
    let visual_raw = reorder_line_visual(sp, &unit_metrics, 0, end, para.paragraph_level, None);
    let mut visual_units: Vec<PlacedUnit> = visual_raw
        .into_iter()
        .map(|(u_idx, lvl, um)| PlacedUnit {
            para_index: 0,
            unit_index: u_idx,
            bidi_level: lvl,
            inline_offset: 0.0,
            inline_advance: um.inline_advance,
            tracking_after: um.tracking_after,
            extra_justify: 0.0,
            is_trailing_ws: u_idx >= trimmed_end,
            metrics: um,
            path_sample: None,
            path_normal_shift: normal_shift,
            override_glyphs: None,
        })
        .collect();

    let (first_vis, vis_end, total_adv) = visual_visible_span(&visual_units);
    let v_len = visual_units.len();

    let align = resolve_effective_align(para_style, true, true);
    let anchor_off = path_anchor_offset(
        align,
        para.paragraph_level,
        win_len,
        total_adv,
        s_ind,
        e_ind,
    );

    let mut leading_w = 0.0f64;
    if vis_end > first_vis {
        for pu in visual_units.iter().take(first_vis) {
            leading_w += pu.inline_advance + pu.extra_justify + pu.tracking_after;
        }
    }
    let mut cursor = anchor_off - leading_w;
    for (i, pu) in visual_units.iter_mut().enumerate() {
        let cell_adv = pu.inline_advance
            + if i + 1 < v_len {
                pu.tracking_after
            } else {
                0.0
            };
        let s_mid = win_start + cursor + cell_adv * 0.5;
        pu.inline_offset = cursor;
        pu.path_sample = Some(curve.sample(s_mid));
        cursor += cell_adv;
    }

    let first_station = win_start + anchor_off;
    let first_sample = curve.sample(first_station);
    let frag_origin = [
        canon_f64(first_sample.pos[0] + first_sample.tangent[1] * normal_shift),
        canon_f64(first_sample.pos[1] - first_sample.tangent[0] * normal_shift),
    ];

    let line_story_start = sp.units[0].story_start;
    let line_story_end = sp.units[end - 1].story_end;
    let content_end = if sp.units[end - 1].kind == UnitKind::HardBreak {
        sp.units[end - 1].story_start
    } else {
        line_story_end
    };

    Ok(FlowLayout {
        lines: vec![PlacedLine {
            row: 0,
            region: 0,
            para_index: 0,
            story_start: line_story_start,
            story_end: line_story_end,
            content_end,
            unit_range: (0, end),
            baseline_origin: frag_origin,
            tangent: visual_units[0].path_sample.unwrap_or(first_sample).tangent,
            band,
            paragraph_level: para.paragraph_level,
            inline_start: 0.0,
            inline_end: total_adv,
            is_last_line_of_para: true,
            visual_units,
        }],
        consumed_end: line_story_end,
        auto_block: None,
        has_single_letter_line: false,
        path_curve: Some((Arc::new(curve), win_start, normal_shift)),
    })
}

#[allow(clippy::too_many_arguments)]
pub fn flow_story(
    story: &Story,
    frame: &Frame,
    placement: Affine64,
    area_sources: Option<&crate::area::AreaSources>,
    paragraphs: &[Paragraph],
    shaped: &[ShapedParagraph],
    outline_cache: &mut OutlineCache,
    work: &mut Work<'_>,
) -> Result<FlowLayout, ComposeError> {
    flow_story_opts(
        story,
        frame,
        placement,
        area_sources,
        None,
        true,
        true,
        false,
        paragraphs,
        shaped,
        None,
        None,
        outline_cache,
        work,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn flow_story_opts(
    story: &Story,
    frame: &Frame,
    placement: Affine64,
    area_sources: Option<&crate::area::AreaSources>,
    body_scale: Option<f64>,
    allow_emergency: bool,
    balance_even: bool,
    avoid_single_letter: bool,
    paragraphs: &[Paragraph],
    shaped: &[ShapedParagraph],
    precomputed_preps: Option<&[ParaMetrics]>,
    area_cache: Option<&mut crate::area::AreaCache>,
    outline_cache: &mut OutlineCache,
    work: &mut Work<'_>,
) -> Result<FlowLayout, ComposeError> {
    if frame.kind == FrameKind::Path {
        return flow_path(story, frame, paragraphs, shaped);
    }
    let has_exclusions = frame.exclusions.as_ref().is_some_and(|ex| !ex.is_empty());
    if frame.kind == FrameKind::Area || (frame.kind == FrameKind::Box && has_exclusions) {
        return crate::area::flow_area_or_excluded_box_opts(
            story,
            frame,
            placement,
            area_sources,
            body_scale,
            allow_emergency,
            balance_even,
            avoid_single_letter,
            paragraphs,
            shaped,
            precomputed_preps,
            area_cache,
            outline_cache,
            work,
        );
    }

    let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
    let is_vertical = writing != WritingMode::HorizontalTb;

    let (box_inline, box_block, is_auto_block) = match frame.kind {
        FrameKind::Point => (None, None, false),
        FrameKind::Box => {
            let [w, h] = frame
                .size
                .ok_or(ComposeError::InvalidFrame("Box frame missing size"))?;
            let auto_block = frame.sizing == Some(BoxSizing::AutoBlock);
            if is_vertical {
                (Some(h), (!auto_block).then_some(w), auto_block)
            } else {
                (Some(w), (!auto_block).then_some(h), auto_block)
            }
        }
        FrameKind::Path => unreachable!(),
        FrameKind::Area => {
            return Err(ComposeError::Unsupported(
                crate::api::UnsupportedFeature::AreaFrame,
            ));
        }
    };

    let tangent = if is_vertical { [0.0, 1.0] } else { [1.0, 0.0] };
    let mut lines: Vec<PlacedLine> = Vec::new();
    let mut stack = LineStack::new(writing, frame.kind == FrameKind::Box);
    let mut prev_para_after = 0.0f64;
    let mut consumed_end = 0usize;
    let mut overset = false;

    for (p_idx, (para, sp)) in paragraphs.iter().zip(shaped.iter()).enumerate() {
        if work.is_cancelled() {
            return Ok(FlowLayout {
                lines: Vec::new(),
                consumed_end: 0,
                auto_block: None,
                has_single_letter_line: false,
                path_curve: None,
            });
        }
        if overset {
            break;
        }
        let para_style = &story.paragraphs[para.para_style];
        let insertion_style = &story.chars[para.insertion_style];
        let has_drawn_edge = frame.kind == FrameKind::Area
            || frame.exclusions.as_ref().is_some_and(|e| !e.is_empty());
        let pm = prepare_para_metrics(story, para, sp, writing, has_drawn_edge, outline_cache);
        let (unit_metrics, stop_ink_ends, fallback_band, p_before, p_after, hanging_stops) = (
            pm.unit_metrics,
            pm.stop_ink_ends,
            pm.fallback_band,
            pm.p_before,
            pm.p_after,
            pm.hanging_stops,
        );

        let para_gap = if p_idx == 0 {
            p_before
        } else {
            prev_para_after + p_before
        };

        if sp.units.is_empty() {
            if !stack.push_unless_beyond(box_block, &fallback_band, para_gap, || {
                first_line_inset_when_empty(sp, insertion_style, writing, outline_cache)
            }) {
                break;
            }
            lines.push(build_empty_placed_line(
                lines.len() as u64,
                0,
                p_idx,
                para,
                sp,
                story,
                (para.story_start, para.story_end),
                0,
                box_inline,
                true,
                [0.0, 0.0],
                tangent,
                fallback_band,
            ));
            consumed_end = para.story_end;
            prev_para_after = p_after;
            continue;
        }

        let use_even =
            box_inline.is_some() && para_style.breaks.unwrap_or(LineBreaks::Ordinary) == LineBreaks::Even;

        let mut planned_ranges: Vec<(usize, usize, bool)> = Vec::new();
        if use_even {
            let w_box = box_inline.unwrap();
            let (s0, e0) = paragraph_indents(para_style, sp.insertion_base_size, true);
            let (s1, e1) = paragraph_indents(para_style, sp.insertion_base_size, false);
            let mut seg_start = 0usize;
            let mut is_first_seg = true;
            while seg_start < sp.units.len() {
                let mut seg_end = seg_start;
                while seg_end < sp.units.len() {
                    let is_hb = sp.units[seg_end].kind == UnitKind::HardBreak;
                    seg_end += 1;
                    if is_hb {
                        break;
                    }
                }
                let fw = if is_first_seg { w_box - s0 - e0 } else { w_box - s1 - e1 };
                let rw = w_box - s1 - e1;
                let fe = has_drawn_edge.then_some(if is_first_seg { w_box - s0 } else { w_box - s1 });
                let re = has_drawn_edge.then_some(w_box - s1);
                if let Some(seg_lines) = find_even_segment_breaks(
                    &sp.units,
                    &unit_metrics,
                    seg_start,
                    seg_end,
                    fw,
                    rw,
                    fe,
                    re,
                    hanging_stops,
                    &stop_ink_ends,
                    allow_emergency,
                    work,
                )? {
                    let slen = seg_lines.len();
                    for (li, (s, e)) in seg_lines.into_iter().enumerate() {
                        let ended_hard = li + 1 == slen
                            && e > s
                            && sp.units[e - 1].kind == UnitKind::HardBreak;
                        planned_ranges.push((s, e, ended_hard));
                    }
                } else {
                    overset = true;
                    break;
                }
                seg_start = seg_end;
                is_first_seg = false;
            }
        } else {
            let mut cursor = 0usize;
            let mut is_first_line = true;
            while cursor < sp.units.len() {
                work.charge_transitions(1)?;
                let (s_ind, e_ind) =
                    paragraph_indents(para_style, sp.insertion_base_size, is_first_line);
                let avail_inline = box_inline.map(|w| w - s_ind - e_ind);
                let edge_inline = if has_drawn_edge {
                    box_inline.map(|w| w - s_ind)
                } else {
                    None
                };
                let Some((end, ended_hard)) = find_next_line_break(
                    &sp.units,
                    &unit_metrics,
                    cursor,
                    cursor + 1,
                    avail_inline,
                    edge_inline,
                    hanging_stops,
                    &stop_ink_ends,
                    allow_emergency,
                ) else {
                    overset = true;
                    break;
                };
                planned_ranges.push((cursor, end, ended_hard));
                cursor = end;
                is_first_line = false;
            }
        }

        let mut is_first_line = true;
        for (start, end, ended_hard) in planned_ranges {
            let band = compute_band_metrics(
                &sp.units,
                &unit_metrics,
                start,
                end,
                story,
                &sp.annotations,
                writing,
                fallback_band,
            );
            let extra_gap = if is_first_line { para_gap } else { 0.0 };
            if !stack.push_unless_beyond(box_block, &band, extra_gap, || {
                let (units, metrics) = (&sp.units[start..end], &unit_metrics[start..end]);
                first_line_inset_of_units(units, metrics, writing, outline_cache)
            }) {
                overset = true;
                break;
            }

            let is_last = end >= sp.units.len() || ended_hard;
            let indents = paragraph_indents(para_style, sp.insertion_base_size, is_first_line);
            let line = build_placed_line(
                lines.len() as u64,
                0,
                p_idx,
                para,
                sp,
                &unit_metrics,
                story,
                start,
                end,
                is_last,
                box_inline,
                indents,
                [0.0, 0.0],
                tangent,
                band,
            );
            let line_story_end = line.story_end;
            lines.push(line);
            consumed_end = line_story_end;
            is_first_line = false;

            if ended_hard
                && end == sp.units.len()
                && sp.units[end - 1].kind == UnitKind::HardBreak
                && para.text.ends_with('\u{2028}')
                && stack.push_unless_beyond(box_block, &fallback_band, 0.0, || {
                    first_line_inset_when_empty(sp, insertion_style, writing, outline_cache)
                })
            {
                lines.push(build_empty_placed_line(
                    lines.len() as u64,
                    0,
                    p_idx,
                    para,
                    sp,
                    story,
                    (line_story_end, line_story_end),
                    end,
                    box_inline,
                    false,
                    [0.0, 0.0],
                    tangent,
                    fallback_band,
                ));
            }
        }

        if !overset {
            prev_para_after = p_after;
        }
    }

    let total_block_h = if lines.is_empty() {
        0.0
    } else {
        stack.end + prev_para_after
    };

    let auto_block = if is_auto_block && frame.kind == FrameKind::Box {
        let [old_w, old_h] = frame.size.unwrap_or([1.0, 1.0]);
        let measured = total_block_h.max(1.0);
        match writing {
            WritingMode::HorizontalTb => Some(AutoBlockAdjustment {
                new_size: [canon_f64(old_w), canon_f64(measured)],
                new_placement: placement.canonical(),
            }),
            WritingMode::VerticalRl => {
                let dx = old_w - measured;
                let shift = Affine64([1.0, 0.0, 0.0, 1.0, dx, 0.0]);
                Some(AutoBlockAdjustment {
                    new_size: [canon_f64(measured), canon_f64(old_h)],
                    new_placement: placement.compose(shift).canonical(),
                })
            }
            WritingMode::VerticalLr => Some(AutoBlockAdjustment {
                new_size: [canon_f64(measured), canon_f64(old_h)],
                new_placement: placement.canonical(),
            }),
        }
    } else {
        None
    };

    let effective_block = match (frame.kind, box_block, auto_block) {
        (FrameKind::Box, Some(b), _) => Some(b),
        (FrameKind::Box, None, Some(adj)) => {
            if is_vertical {
                Some(adj.new_size[0])
            } else {
                Some(adj.new_size[1])
            }
        }
        _ => None,
    };

    let mut block_shift = 0.0f64;
    let mut extra_between_rows = 0.0f64;
    if let Some(b) = effective_block
        && !lines.is_empty()
    {
        let spare = (b - stack.end).max(0.0);
        match frame.block_align.unwrap_or(BlockAlign::Start) {
            BlockAlign::Start => {}
            BlockAlign::Center => block_shift = spare * 0.5,
            BlockAlign::End => block_shift = spare,
            BlockAlign::Justify => {
                if lines.len() > 1 {
                    extra_between_rows = spare / (lines.len() - 1) as f64;
                }
            }
        }
    }

    let far_edge = effective_block.unwrap_or(0.0);
    for (i, (line, baseline)) in lines.iter_mut().zip(&stack.baselines).enumerate() {
        let at = baseline + block_shift + extra_between_rows * i as f64;
        line.baseline_origin = match writing {
            WritingMode::HorizontalTb => [0.0, canon_f64(at)],
            WritingMode::VerticalRl => [canon_f64(far_edge - at), 0.0],
            WritingMode::VerticalLr => [canon_f64(at), 0.0],
        };
    }

    Ok(FlowLayout {
        lines,
        consumed_end,
        auto_block,
        has_single_letter_line: false,
        path_curve: None,
    })
}
