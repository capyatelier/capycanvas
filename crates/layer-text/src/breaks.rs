use crate::analyze::{BreakKind, Paragraph};
use crate::api::{AutoBlockAdjustment, ComposeError, Work};
use crate::curve::{CurveSample, frame_curve, path_alignment_shift, path_anchor_offset};
use crate::east_asian::{unit_is_hanging_stop, unit_placed_ink_inline_end};
use crate::metrics::{
    LineBandMetrics, UnitMetrics, apply_annotation_unit_widths, compute_band_metrics,
    first_line_inset_of_units, first_line_inset_when_empty, insertion_band_metrics, measure_unit,
    paragraph_indents, paragraph_spacing,
};
use crate::outlines::OutlineCache;
use crate::shape::{ShapedGlyph, ShapedParagraph, Unit, UnitKind, probe_tatweel_growth};
use layer_core::authored::{
    Affine64,
    text::{
        BlockAlign, BoxSizing, Frame, FrameKind, HangingStops, Justification, LineBreaks,
        ParagraphStyle, PathAlign, Story, TextAlign, WritingMode, canon_f64,
    },
};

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
}

struct LineStack {
    writing: WritingMode,
    in_box: bool,
    baselines: Vec<f64>,
    last_letters_and_lanes: [f64; 2],
    end: f64,
}

impl LineStack {
    fn new(writing: WritingMode, in_box: bool) -> Self {
        Self { writing, in_box, baselines: Vec::new(), last_letters_and_lanes: [0.0; 2], end: 0.0 }
    }

    fn push_unless_beyond(
        &mut self,
        limit: Option<f64>,
        band: &LineBandMetrics,
        gap: f64,
        first_line_inset: impl FnOnce() -> f64,
    ) -> bool {
        let (over, under) = ([band.ascent, band.over_lanes()], [band.descent, band.under_lanes()]);
        let ([letters_before, lanes_before], after) =
            if self.writing == WritingMode::VerticalLr { (under, over) } else { (over, under) };
        let [last_letters, last_lanes] = self.last_letters_and_lanes;
        let baseline = gap
            + match self.baselines.last() {
                None if self.in_box => lanes_before + first_line_inset(),
                None => 0.0,
                Some(last) if last_lanes + lanes_before > 0.0 => {
                    last + band.leading.max(last_letters + last_lanes + lanes_before + letters_before)
                }
                Some(last) => last + band.leading,
            };
        let end = baseline + after[0] + after[1];
        if limit.is_some_and(|limit| end > limit + 1e-6) {
            return false;
        }
        self.baselines.push(baseline);
        (self.last_letters_and_lanes, self.end) = (after, self.end.max(end));
        true
    }
}

fn is_formatting_or_ws_for_l1(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
        )
}

fn reorder_line_visual(
    shaped: &ShapedParagraph,
    unit_metrics: &[UnitMetrics],
    start: usize,
    end: usize,
    para_level: u8,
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
        for lvl in (min_odd..=max_level).rev() {
            let mut i = 0usize;
            while i < items.len() {
                if items[i].1 >= lvl {
                    let s = i;
                    while i < items.len() && items[i].1 >= lvl {
                        i += 1;
                    }
                    items[s..i].reverse();
                } else {
                    i += 1;
                }
            }
        }
    }
    items
}

fn measure_span_trimmed(
    units: &[Unit],
    unit_metrics: &[UnitMetrics],
    start: usize,
    end: usize,
) -> f64 {
    let mut acc = 0.0f64;
    let mut max_ext = 0.0f64;
    for i in start..end {
        if i > start {
            acc += unit_metrics[i - 1].tracking_after;
        }
        acc += unit_metrics[i].inline_advance;
        if !units[i].is_whitespace && units[i].kind != UnitKind::HardBreak {
            max_ext = max_ext.max(acc);
        }
    }
    max_ext
}

#[allow(clippy::too_many_arguments)]
fn find_next_line_break(
    units: &[Unit],
    unit_metrics: &[UnitMetrics],
    start: usize,
    measure: Option<f64>,
    box_edge_inline: Option<f64>,
    hanging_stops: HangingStops,
    stop_ink_ends: &[Option<f64>],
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
    let mut acc = 0.0f64;
    let mut max_ext = 0.0f64;

    for i in start..n {
        let u = &units[i];
        if u.kind == UnitKind::HardBreak {
            return Some((i + 1, true));
        }

        if i > start {
            match u.break_before {
                BreakKind::Allowed => {
                    if max_ext <= max_w + 1e-6 {
                        last_allowed_end = Some(i);
                    }
                }
                BreakKind::Emergency => {
                    if max_ext <= max_w + 1e-6 {
                        last_emergency_end = Some(i);
                    }
                }
                BreakKind::Hard => {
                    return Some((i, true));
                }
                BreakKind::Forbidden => {}
            }
        }

        let trk = if i > start {
            unit_metrics[i - 1].tracking_after
        } else {
            0.0
        };
        let next_acc = acc + trk + unit_metrics[i].inline_advance;
        let next_ext = if u.is_whitespace {
            max_ext
        } else {
            max_ext.max(next_acc)
        };

        if !u.is_whitespace && next_ext > max_w + 1e-6 {
            let can_hang = hanging_stops == HangingStops::WhenNeeded
                && max_ext <= max_w + 1e-6
                && stop_ink_ends[i].is_some_and(|ink_end| {
                    box_edge_inline.is_none_or(|edge| acc + trk + ink_end <= edge + 1e-6)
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

        acc = next_acc;
        max_ext = next_ext;
    }

    if max_ext <= max_w + 1e-6 {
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
            Some(w),
            edge,
            hanging_stops,
            stop_ink_ends,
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
        return Ok(Some(greedy_lines));
    }

    work.charge_states((k_target * m) as u64)?;

    let mut best_cost = vec![vec![f64::INFINITY; m]; k_target + 1];
    let mut pred = vec![vec![usize::MAX; m]; k_target + 1];
    best_cost[0][0] = 0.0;

    for k in 0..k_target {
        let w = if k == 0 { first_w } else { rest_w };
        if w <= 0.0 {
            return Ok(Some(greedy_lines));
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
                    let edge = if k == 0 { first_edge } else { rest_edge };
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
                        if prev_w <= w + 1e-6 && edge.is_none_or(|e| prev_w + trk + ink_end <= e + 1e-6) {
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
                let slack_frac = (1.0 - used / w).max(0.0);
                let cand = base_cost + slack_frac * slack_frac;
                let prev_best = best_cost[k + 1][j];
                if cand < prev_best - 1e-12
                    || ((cand - prev_best).abs() <= 1e-12 && pred[k + 1][j] != usize::MAX && i > pred[k + 1][j])
                {
                    best_cost[k + 1][j] = cand;
                    pred[k + 1][j] = i;
                }
            }
        }
    }

    if !best_cost[k_target][m - 1].is_finite() {
        return Ok(Some(greedy_lines));
    }

    let mut ranges = Vec::with_capacity(k_target);
    let mut j = m - 1;
    for k in (1..=k_target).rev() {
        let i = pred[k][j];
        if i == usize::MAX {
            return Ok(Some(greedy_lines));
        }
        let s = break_pts[i];
        let e = if k == k_target { seg_end } else { break_pts[j] };
        ranges.push((s, e));
        j = i;
    }
    ranges.reverse();
    Ok(Some(ranges))
}

fn resolve_effective_align(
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

fn logical_trimmed_end(units: &[Unit], start: usize, end: usize) -> usize {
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

#[allow(clippy::too_many_arguments)]
fn apply_alignment_and_justify(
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
                .filter(|&i| units[visual[i].unit_index].safe_to_insert_tatweel)
                .map(|i| (visual[i].unit_index, i))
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
                if let Some((growth, new_glyphs)) = probe_tatweel_growth(u, &shaped.display, lang)
                    && growth <= slack + 1e-6
                {
                    visual[vis_idx].extra_justify += growth;
                    visual[vis_idx].override_glyphs = Some(new_glyphs);
                    slack -= growth;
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
                        let u = &units[visual[i].unit_index];
                        let nu = &units[visual[i + 1].unit_index];
                        u.kind != UnitKind::Tab
                            && nu.kind != UnitKind::Tab
                            && !u.joins_next
                            && !nu.joins_prev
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
            });
        }
        return Ok(FlowLayout {
            lines: Vec::new(),
            consumed_end: 0,
            auto_block: None,
        });
    }

    let mut end = 0usize;
    let mut last_allowed_end: Option<usize> = None;
    let mut last_emergency_end: Option<usize> = None;
    let mut has_non_ws = false;
    let mut acc = 0.0f64;
    let mut max_ext = 0.0f64;
    for (i, u) in sp.units.iter().enumerate() {
        if u.kind == UnitKind::HardBreak {
            end = i + 1;
            break;
        }
        if i > 0 && has_non_ws && max_ext <= avail + 1e-6 {
            match u.break_before {
                BreakKind::Allowed => last_allowed_end = Some(i),
                BreakKind::Emergency => last_emergency_end = Some(i),
                BreakKind::Forbidden | BreakKind::Hard => {}
            }
        }
        let trk = if i > 0 {
            unit_metrics[i - 1].tracking_after
        } else {
            0.0
        };
        let next_acc = acc + trk + unit_metrics[i].inline_advance;
        let next_ext = if u.is_whitespace {
            max_ext
        } else {
            max_ext.max(next_acc)
        };
        if !u.is_whitespace && next_ext > avail + 1e-6 {
            end = last_allowed_end.or(last_emergency_end).unwrap_or(0);
            break;
        }
        if !u.is_whitespace {
            has_non_ws = true;
        }
        acc = next_acc;
        max_ext = next_ext;
        end = i + 1;
    }

    if end == 0 {
        return Ok(FlowLayout {
            lines: Vec::new(),
            consumed_end: 0,
            auto_block: None,
        });
    }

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
    let visual_raw = reorder_line_visual(sp, &unit_metrics, 0, end, para.paragraph_level);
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
            tangent: first_sample.tangent,
            band,
            paragraph_level: para.paragraph_level,
            inline_start: 0.0,
            inline_end: total_adv,
            is_last_line_of_para: true,
            visual_units,
        }],
        consumed_end: line_story_end,
        auto_block: None,
    })
}

pub fn flow_story(
    story: &Story,
    frame: &Frame,
    placement: Affine64,
    paragraphs: &[Paragraph],
    shaped: &[ShapedParagraph],
    outline_cache: &mut OutlineCache,
    work: &mut Work<'_>,
) -> Result<FlowLayout, ComposeError> {
    if frame.kind == FrameKind::Path {
        return flow_path(story, frame, paragraphs, shaped);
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
            });
        }
        if overset {
            break;
        }
        let para_style = &story.paragraphs[para.para_style];
        let (p_before, p_after) = paragraph_spacing(para_style, sp.insertion_base_size);
        let fallback_band =
            insertion_band_metrics(sp, story, para.para_style, para.insertion_style, writing);
        let insertion_style = &story.chars[para.insertion_style];

        let mut unit_metrics: Vec<UnitMetrics> = sp
            .units
            .iter()
            .enumerate()
            .map(|(i, u)| measure_unit(u, sp.units.get(i + 1), &sp.display, story, para_style, writing))
            .collect();
        apply_annotation_unit_widths(&sp.units, &mut unit_metrics, &sp.annotations, writing);
        let has_drawn_edge = frame.kind == FrameKind::Area
            || frame.exclusions.as_ref().is_some_and(|e| !e.is_empty());
        let hanging_stops = para_style.hanging_stops.unwrap_or(HangingStops::Off);
        let stop_ink_ends: Vec<Option<f64>> = if hanging_stops == HangingStops::WhenNeeded {
            sp.units
                .iter()
                .map(|u| {
                    if unit_is_hanging_stop(u, &sp.display) {
                        if has_drawn_edge {
                            unit_placed_ink_inline_end(u, &sp.display, story, para_style, writing, outline_cache)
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
            let (s_ind, e_ind) = paragraph_indents(para_style, sp.insertion_base_size, true);
            let align = resolve_effective_align(para_style, true, box_inline.is_some());
            let mut empty_vis = Vec::new();
            let (i_start, i_end) = apply_alignment_and_justify(
                &mut empty_vis,
                sp,
                story,
                para_style,
                align,
                para.paragraph_level,
                box_inline,
                s_ind,
                e_ind,
            );
            let row = lines.len() as u64;
            lines.push(PlacedLine {
                row,
                region: 0,
                para_index: p_idx,
                story_start: para.story_start,
                story_end: para.story_end,
                content_end: para.story_end,
                unit_range: (0, 0),
                baseline_origin: [0.0, 0.0],
                tangent,
                band: fallback_band,
                paragraph_level: para.paragraph_level,
                inline_start: i_start,
                inline_end: i_end,
                is_last_line_of_para: true,
                visual_units: Vec::new(),
            });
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
                    avail_inline,
                    edge_inline,
                    hanging_stops,
                    &stop_ink_ends,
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
            let trimmed_end = logical_trimmed_end(&sp.units, start, end);
            let visual_raw =
                reorder_line_visual(sp, &unit_metrics, start, end, para.paragraph_level);
            let mut visual_units: Vec<PlacedUnit> = visual_raw
                .into_iter()
                .map(|(u_idx, lvl, um)| PlacedUnit {
                    para_index: p_idx,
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

            let (s_ind, e_ind) =
                paragraph_indents(para_style, sp.insertion_base_size, is_first_line);
            let align = resolve_effective_align(para_style, is_last, box_inline.is_some());
            let (i_start, i_end) = apply_alignment_and_justify(
                &mut visual_units,
                sp,
                story,
                para_style,
                align,
                para.paragraph_level,
                box_inline,
                s_ind,
                e_ind,
            );

            let line_story_start = sp.units[start].story_start;
            let line_story_end = sp.units[end - 1].story_end;
            let content_end = if sp.units[end - 1].kind == UnitKind::HardBreak {
                sp.units[end - 1].story_start
            } else {
                line_story_end
            };

            let row = lines.len() as u64;
            lines.push(PlacedLine {
                row,
                region: 0,
                para_index: p_idx,
                story_start: line_story_start,
                story_end: line_story_end,
                content_end,
                unit_range: (start, end),
                baseline_origin: [0.0, 0.0],
                tangent,
                band,
                paragraph_level: para.paragraph_level,
                inline_start: i_start,
                inline_end: i_end,
                is_last_line_of_para: is_last,
                visual_units,
            });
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
                let row = lines.len() as u64;
                lines.push(PlacedLine {
                    row,
                    region: 0,
                    para_index: p_idx,
                    story_start: line_story_end,
                    story_end: line_story_end,
                    content_end: line_story_end,
                    unit_range: (end, end),
                    baseline_origin: [0.0, 0.0],
                    tangent,
                    band: fallback_band,
                    paragraph_level: para.paragraph_level,
                    inline_start: 0.0,
                    inline_end: 0.0,
                    is_last_line_of_para: true,
                    visual_units: Vec::new(),
                });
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
    })
}
