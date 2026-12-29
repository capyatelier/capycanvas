use crate::analyze::Paragraph;
use crate::fonts::InstantiatedFace;
use crate::shape::ShapedGlyph;
use icu_properties::{CodePointMapData, props::GeneralCategory};
use layer_core::authored::text::{SpanBody, Story, UprightMode, WritingMode};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CombinedRange {
    pub local_start: usize,
    pub local_end: usize,
    pub story_start: usize,
    pub story_end: usize,
}

#[derive(Clone, Debug)]
pub struct CombinedSubUnit {
    pub story_start: usize,
    pub story_end: usize,
    pub first_char_style: usize,
    pub bidi_level: u8,
    pub face: Option<Arc<InstantiatedFace>>,
    pub base_size: f64,
    pub face_size: f64,
    pub width_ratio: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub reduced_small_cap: bool,
    pub glyphs: Vec<ShapedGlyph>,
    pub h_advance_px: f64,
    pub h_ascent_px: f64,
    pub h_descent_px: f64,
    pub is_missing: bool,
}

#[derive(Clone, Debug)]
pub struct CombinedCell {
    pub em_size: f64,
    pub total_h_advance: f64,
    pub compress_x: f64,
    pub baseline_y_frac: f64,
    pub sub_units: Vec<CombinedSubUnit>,
    pub stop_x_offsets: Vec<(usize, f64)>,
    pub is_punctuation_only: bool,
}

impl CombinedCell {
    pub(crate) fn layout_metrics(&mut self, em_size: f64, story_start: usize, story_end: usize) {
        let total_h: f64 = self.sub_units.iter().map(|s| s.h_advance_px).sum();
        let compress_x = if total_h > em_size && total_h > 0.0 { em_size / total_h } else { 1.0 };
        let max_ha = self.sub_units.iter().map(|s| s.h_ascent_px).fold(0.0f64, f64::max);
        let max_hd = self.sub_units.iter().map(|s| s.h_descent_px).fold(0.0f64, f64::max);
        self.em_size = em_size;
        self.total_h_advance = total_h;
        self.compress_x = compress_x;
        self.baseline_y_frac = if max_ha + max_hd > 0.0 { (max_ha / (max_ha + max_hd)).clamp(0.5, 0.95) } else { 0.8 };
        self.stop_x_offsets.clear();
        let mut acc_x = 0.0f64;
        for (si, su) in self.sub_units.iter().enumerate() {
            if si > 0 && su.story_start > story_start && su.story_start < story_end {
                self.stop_x_offsets.push((su.story_start, acc_x * compress_x));
            }
            acc_x += su.h_advance_px;
        }
    }
}

pub fn is_punctuation_only_str(s: &str) -> bool {
    let gc = CodePointMapData::<GeneralCategory>::new();
    let mut has_any = false;
    for ch in s.chars() {
        if ch.is_whitespace() || ch.is_control() {
            continue;
        }
        has_any = true;
        let cat = gc.get(ch);
        if !matches!(
            cat,
            GeneralCategory::ConnectorPunctuation
                | GeneralCategory::DashPunctuation
                | GeneralCategory::OpenPunctuation
                | GeneralCategory::ClosePunctuation
                | GeneralCategory::InitialPunctuation
                | GeneralCategory::FinalPunctuation
                | GeneralCategory::OtherPunctuation
        ) {
            return false;
        }
    }
    has_any
}

fn is_excl_or_quest(ch: char) -> bool {
    matches!(ch, '!' | '?' | '\u{FF01}' | '\u{FF1F}')
}

pub fn resolve_upright_combined_ranges(story: &Story, para: &Paragraph) -> Vec<CombinedRange> {
    let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
    if writing == WritingMode::HorizontalTb || para.scalars.is_empty() {
        return Vec::new();
    }

    let n = para.scalars.len();
    let mut claimed = vec![false; n];
    let mut result: Vec<CombinedRange> = Vec::new();

    for sp in story.spans.iter() {
        let SpanBody::Upright(up) = sp.body else {
            continue;
        };
        let sp_start = sp.range.start as usize;
        let sp_end = sp.range.end().unwrap_or(sp.range.start) as usize;
        if sp_end <= para.story_start || sp_start >= para.story_end {
            continue;
        }
        let mut s_first: Option<usize> = None;
        let mut s_last: Option<usize> = None;
        let mut has_break = false;
        for (idx, row) in para.scalars.iter().enumerate() {
            if row.story_start >= sp_start && row.story_end <= sp_end {
                if row.is_hard_break || row.is_tab {
                    has_break = true;
                }
                if s_first.is_none() {
                    s_first = Some(idx);
                }
                s_last = Some(idx);
            }
        }
        let (Some(a), Some(b)) = (s_first, s_last) else {
            continue;
        };
        if has_break {
            continue;
        }
        match up.mode {
            UprightMode::Separate => {
                for flag in &mut claimed[a..=b] {
                    *flag = true;
                }
            }
            UprightMode::Combine => {
                if claimed[a..=b].iter().any(|&c| c) {
                    continue;
                }
                for flag in &mut claimed[a..=b] {
                    *flag = true;
                }
                result.push(CombinedRange {
                    local_start: para.scalars[a].local_start,
                    local_end: para.scalars[b].local_end,
                    story_start: para.scalars[a].story_start,
                    story_end: para.scalars[b].story_end,
                });
            }
        }
    }

    let (digit_limit, combine_pairs) = story.paragraphs[para.para_style]
        .upright_numbers
        .unwrap_or((0, false));
    if digit_limit == 0 && !combine_pairs {
        result.sort_by_key(|r| r.local_start);
        return result;
    }

    let mut graphemes: Vec<(usize, usize)> = Vec::new();
    let mut g = 0usize;
    while g < n {
        let mut e = g + 1;
        while e < n && !para.scalars[e].is_grapheme_start {
            e += 1;
        }
        graphemes.push((g, e));
        g = e;
    }

    let g_unclaimed = |claimed: &[bool], gi: usize| -> bool {
        let (a, b) = graphemes[gi];
        !claimed[a..b].iter().any(|&c| c)
            && !para.scalars[a..b].iter().any(|r| r.is_hard_break || r.is_tab)
    };

    if digit_limit > 0 {
        let limit = usize::from(digit_limit);
        let mut gi = 0usize;
        while gi < graphemes.len() {
            let (a, b) = graphemes[gi];
            let is_single_ascii_digit =
                b == a + 1 && g_unclaimed(&claimed, gi) && para.scalars[a].ch.is_ascii_digit();
            if !is_single_ascii_digit {
                gi += 1;
                continue;
            }
            let run_start = gi;
            let mut run_end = gi + 1;
            while run_end < graphemes.len() {
                let (ra, rb) = graphemes[run_end];
                if rb == ra + 1
                    && g_unclaimed(&claimed, run_end)
                    && para.scalars[ra].ch.is_ascii_digit()
                {
                    run_end += 1;
                } else {
                    break;
                }
            }
            let run_len = run_end - run_start;
            if run_len >= 1 && run_len <= limit {
                let sa = graphemes[run_start].0;
                let sb = graphemes[run_end - 1].1 - 1;
                for flag in &mut claimed[sa..=sb] {
                    *flag = true;
                }
                result.push(CombinedRange {
                    local_start: para.scalars[sa].local_start,
                    local_end: para.scalars[sb].local_end,
                    story_start: para.scalars[sa].story_start,
                    story_end: para.scalars[sb].story_end,
                });
            }
            gi = run_end;
        }
    }

    if combine_pairs {
        let mut gi = 0usize;
        while gi < graphemes.len() {
            let (a, b) = graphemes[gi];
            let is_ep = b == a + 1 && g_unclaimed(&claimed, gi) && is_excl_or_quest(para.scalars[a].ch);
            if !is_ep {
                gi += 1;
                continue;
            }
            let run_start = gi;
            let mut run_end = gi + 1;
            while run_end < graphemes.len() {
                let (ra, rb) = graphemes[run_end];
                if rb == ra + 1
                    && g_unclaimed(&claimed, run_end)
                    && is_excl_or_quest(para.scalars[ra].ch)
                {
                    run_end += 1;
                } else {
                    break;
                }
            }
            if run_end - run_start == 2 {
                let sa = graphemes[run_start].0;
                let sb = graphemes[run_end - 1].1 - 1;
                for flag in &mut claimed[sa..=sb] {
                    *flag = true;
                }
                result.push(CombinedRange {
                    local_start: para.scalars[sa].local_start,
                    local_end: para.scalars[sb].local_end,
                    story_start: para.scalars[sa].story_start,
                    story_end: para.scalars[sb].story_end,
                });
            }
            gi = run_end;
        }
    }

    result.sort_by_key(|r| r.local_start);
    result
}
