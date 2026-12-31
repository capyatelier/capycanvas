use crate::annotations::{
    ParagraphAnnotations, unit_eligible_for_emphasis, unit_zhuyin_extra_advance, widen_for_readings,
};
use crate::display::{DisplayChar, ResolvedOrientation};
use crate::east_asian::{p15_punctuation_inline_advance, p16_gap_beside_latin};
use crate::fonts::InstantiatedFace;
use crate::outlines::{OutlineCache, outline_bounds};
use crate::shape::{ShapedParagraph, Unit, UnitKind};
use crate::treat::{first_base_byte, trailing_advance_delta};
use layer_core::authored::text::{
    CharStyle, Length, LengthUnit, MixedSizeAlign, ParagraphStyle, ReadingLayout, SpanBody, Story,
    TextPosition, UnderlineSide, WritingMode,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceMetrics {
    pub ascent: f64,
    pub descent: f64,
    pub line_gap: f64,
    pub sideways_center_shift: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitMetrics {
    pub inline_advance: f64,
    pub tracking_after: f64,
    pub ascent: f64,
    pub descent: f64,
    pub baseline_shift: f64,
    pub sideways_center_shift: f64,
    pub position_scale: f64,
    pub leading: f64,
    pub reading_pad: [f64; 2],
    pub reading_over: [f64; 2],
    pub zhuyin_extra: f64,
}

impl UnitMetrics {
    pub(crate) fn reserve_reading_side(&mut self, side: usize, needed: f64, over: f64) {
        let reach = needed.max(self.reading_pad[side] + self.reading_over[side]);
        self.set_reading_pad(side, self.reading_pad[side].max(needed - over));
        self.reading_over[side] = reach - self.reading_pad[side];
    }

    pub(crate) fn set_reading_pad(&mut self, side: usize, pad: f64) {
        self.inline_advance += pad - self.reading_pad[side];
        self.reading_pad[side] = pad;
    }

    pub(crate) fn stand_at_line_edge(&mut self, side: usize) {
        let over = std::mem::take(&mut self.reading_over[side]);
        self.set_reading_pad(side, self.reading_pad[side] + over);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineBandMetrics {
    pub ascent: f64,
    pub descent: f64,
    pub leading: f64,
    pub sideways_baseline_shift: f64,
    pub over_underline: f64,
    pub over_emphasis: f64,
    pub over_reading: f64,
    pub under_underline: f64,
    pub under_emphasis: f64,
    pub under_reading: f64,
}

impl LineBandMetrics {
    pub fn over_lanes(&self) -> f64 {
        self.over_underline + self.over_emphasis + self.over_reading
    }

    pub fn under_lanes(&self) -> f64 {
        self.under_underline + self.under_emphasis + self.under_reading
    }
}

pub fn resolve_length(len: Length, em_size: f64) -> f64 {
    match len.unit {
        LengthUnit::Px => len.value,
        LengthUnit::Em => len.value * em_size,
        LengthUnit::Fraction => len.value,
    }
}

pub fn face_line_metrics(
    face: Option<&InstantiatedFace>,
    face_size: f64,
    scale_x: f64,
    scale_y: f64,
    writing: WritingMode,
    orientation: ResolvedOrientation,
) -> FaceMetrics {
    let Some(f) = face else {
        return match writing {
            WritingMode::HorizontalTb => FaceMetrics {
                ascent: face_size * 0.8 * scale_y,
                descent: face_size * 0.2 * scale_y,
                line_gap: 0.0,
                sideways_center_shift: 0.0,
            },
            WritingMode::VerticalRl | WritingMode::VerticalLr => {
                if orientation == ResolvedOrientation::VerticalSideways {
                    let a = face_size * 0.8 * scale_y;
                    let d = face_size * 0.2 * scale_y;
                    let half = 0.5 * (a + d);
                    FaceMetrics {
                        ascent: half,
                        descent: half,
                        line_gap: 0.0,
                        sideways_center_shift: 0.5 * (d - a),
                    }
                } else {
                    FaceMetrics {
                        ascent: face_size * 0.5 * scale_x,
                        descent: face_size * 0.5 * scale_x,
                        line_gap: 0.0,
                        sideways_center_shift: 0.0,
                    }
                }
            }
        };
    };

    let upem = f64::from(f.instance.units_per_em().max(1));
    let m = f.instance.metrics();

    if writing != WritingMode::HorizontalTb {
        if orientation == ResolvedOrientation::VerticalSideways {
            let (a, d, g) = if let Some(hl) = m.h_line() {
                let a = (f64::from(hl.ascender.to_f32()) / upem).max(0.0) * face_size * scale_y;
                let d = (-f64::from(hl.descender.to_f32()) / upem).max(0.0) * face_size * scale_y;
                let g = (f64::from(hl.line_gap.to_f32()) / upem).max(0.0) * face_size * scale_y;
                if a + d > 0.0 {
                    (a, d, g)
                } else {
                    (face_size * 0.8 * scale_y, face_size * 0.2 * scale_y, 0.0)
                }
            } else {
                (face_size * 0.8 * scale_y, face_size * 0.2 * scale_y, 0.0)
            };
            let half = 0.5 * (a + d);
            return FaceMetrics {
                ascent: half,
                descent: half,
                line_gap: g,
                sideways_center_shift: 0.5 * (d - a),
            };
        }
        if let Some(vl) = m.vhea_line {
            let a = (f64::from(vl.ascender.to_f32()) / upem).max(0.0) * face_size * scale_x;
            let d = (-f64::from(vl.descender.to_f32()) / upem).max(0.0) * face_size * scale_x;
            let g = (f64::from(vl.line_gap.to_f32()) / upem).max(0.0) * face_size * scale_x;
            if a + d > 0.0 {
                return FaceMetrics {
                    ascent: a,
                    descent: d,
                    line_gap: g,
                    sideways_center_shift: 0.0,
                };
            }
        }
        return FaceMetrics {
            ascent: face_size * 0.5 * scale_x,
            descent: face_size * 0.5 * scale_x,
            line_gap: 0.0,
            sideways_center_shift: 0.0,
        };
    }

    if let Some(hl) = m.h_line() {
        let a = (f64::from(hl.ascender.to_f32()) / upem).max(0.0) * face_size * scale_y;
        let d = (-f64::from(hl.descender.to_f32()) / upem).max(0.0) * face_size * scale_y;
        let g = (f64::from(hl.line_gap.to_f32()) / upem).max(0.0) * face_size * scale_y;
        if a + d > 0.0 {
            return FaceMetrics {
                ascent: a,
                descent: d,
                line_gap: g,
                sideways_center_shift: 0.0,
            };
        }
    }

    FaceMetrics {
        ascent: face_size * 0.8 * scale_y,
        descent: face_size * 0.2 * scale_y,
        line_gap: 0.0,
        sideways_center_shift: 0.0,
    }
}

fn first_line_inset(
    face: Option<&InstantiatedFace>,
    size: f64,
    [scale_x, scale_y]: [f64; 2],
    writing: WritingMode,
    orientation: ResolvedOrientation,
    outlines: &mut OutlineCache,
) -> f64 {
    if writing != WritingMode::HorizontalTb {
        let sideways = orientation == ResolvedOrientation::VerticalSideways;
        return 0.5 * size * if sideways { scale_y } else { scale_x };
    }
    let height = face.and_then(|face| {
        let font = &face.instance;
        let d = font
            .charmap()
            .map_unicode('d')
            .and_then(|d| outlines.get_or_extract(face.loaded.key.0, face.loaded.face_index, font, false, d))
            .and_then(|outline| outline_bounds(&outline));
        d.map(|[_, top, _, _]| -top).or_else(|| {
            let metrics = font.metrics();
            let line = metrics.typo_line.or_else(|| metrics.h_line())?;
            Some(f64::from(line.ascender.to_f32()) / f64::from(font.units_per_em().max(1)))
        })
    });
    height.filter(|height| *height > 0.0).unwrap_or(0.8) * size * scale_y
}

pub fn first_line_inset_of_units(
    units: &[Unit],
    unit_metrics: &[UnitMetrics],
    writing: WritingMode,
    outlines: &mut OutlineCache,
) -> f64 {
    units.iter().zip(unit_metrics).fold(0.0, |most: f64, (unit, metrics)| {
        most.max(match &unit.kind {
            UnitKind::Combined(cell) => 0.5 * cell.em_size,
            _ => first_line_inset(
                unit.face.as_deref(),
                unit.face_size * metrics.position_scale,
                [unit.scale_x, unit.scale_y],
                writing,
                unit.orientation,
                outlines,
            ),
        })
    })
}

pub fn first_line_inset_when_empty(
    shaped: &ShapedParagraph,
    style: &CharStyle,
    writing: WritingMode,
    outlines: &mut OutlineCache,
) -> f64 {
    first_line_inset(
        shaped.insertion_face.as_deref(),
        shaped.insertion_face_size,
        [style.scale_x.unwrap_or(1.0), style.scale_y.unwrap_or(1.0)],
        writing,
        ResolvedOrientation::VerticalUpright,
        outlines,
    )
}

pub fn position_adjustments(
    face: Option<&InstantiatedFace>,
    position: TextPosition,
    base_size: f64,
) -> (f64, f64) {
    if position == TextPosition::Normal {
        return (1.0, 0.0);
    }
    if let Some(f) = face {
        let upem = f64::from(f.instance.units_per_em().max(1));
        let sm = f.instance.style_metrics();
        match position {
            TextPosition::Superscript => {
                if let Some(sup) = sm.superscript {
                    let sy = (f64::from(sup.y_size.to_f32()) / upem).clamp(0.2, 1.0);
                    let off = (f64::from(sup.y_offset.to_f32()) / upem) * base_size;
                    return (sy, off);
                }
            }
            TextPosition::Subscript => {
                if let Some(sub) = sm.subscript {
                    let sy = (f64::from(sub.y_size.to_f32()) / upem).clamp(0.2, 1.0);
                    let off = -(f64::from(sub.y_offset.to_f32()) / upem) * base_size;
                    return (sy, off);
                }
            }
            TextPosition::Normal => {}
        }
    }
    match position {
        TextPosition::Normal => (1.0, 0.0),
        TextPosition::Superscript => (0.62, base_size * 0.35),
        TextPosition::Subscript => (0.62, -base_size * 0.18),
    }
}

pub fn resolve_leading(style: &CharStyle, para: &ParagraphStyle, base_size: f64) -> f64 {
    match style.leading {
        Some(len) => resolve_length(len, base_size).max(0.01),
        None => (para.auto_leading.unwrap_or(1.2) * base_size).max(0.01),
    }
}

pub fn measure_unit(
    unit: &Unit,
    next_unit: Option<&Unit>,
    display: &[DisplayChar],
    story: &Story,
    para_style: &ParagraphStyle,
    writing: WritingMode,
) -> UnitMetrics {
    let style = &story.chars[unit.first_char_style];
    let pos = style.position.unwrap_or(TextPosition::Normal);
    let (pos_scale, pos_shift) = position_adjustments(unit.face.as_deref(), pos, unit.base_size);
    let base_shift = style
        .baseline_shift
        .map_or(0.0, |l| resolve_length(l, unit.base_size));
    let total_shift = base_shift + pos_shift;

    let fm = if let UnitKind::Combined(cell) = &unit.kind {
        FaceMetrics {
            ascent: cell.em_size * 0.5,
            descent: cell.em_size * 0.5,
            line_gap: 0.0,
            sideways_center_shift: 0.0,
        }
    } else {
        face_line_metrics(
            unit.face.as_deref(),
            unit.face_size * pos_scale,
            unit.scale_x,
            unit.scale_y,
            writing,
            unit.orientation,
        )
    };

    let inline_advance = match &unit.kind {
        UnitKind::Glyphs => {
            if let Some(p15) = p15_punctuation_inline_advance(unit, display, para_style) {
                p15 * pos_scale
            } else {
                unit.natural_inline_px() * pos_scale
            }
        }
        UnitKind::MissingBox => unit.natural_inline_px() * pos_scale,
        UnitKind::Drawing(_, _) => unit.natural_inline_px(),
        UnitKind::Combined(cell) => cell.em_size,
        UnitKind::Tab => unit.natural_inline_px(),
        UnitKind::HardBreak => 0.0,
    };

    let tracking_eligible = unit.kind != UnitKind::Tab
        && unit.kind != UnitKind::HardBreak
        && !unit.joins_next
        && next_unit.is_some_and(|nu| {
            nu.kind != UnitKind::Tab && nu.kind != UnitKind::HardBreak && !nu.joins_prev
        });

    let mut tracking_after = if tracking_eligible {
        style
            .tracking
            .map_or(0.0, |t| resolve_length(t, unit.base_size))
    } else {
        0.0
    };

    tracking_after += p16_gap_beside_latin(unit, next_unit, display, story, para_style);

    if !unit.joins_next && unit.kind != UnitKind::Tab && unit.kind != UnitKind::HardBreak {
        if story.has_treatments() {
            let same_source_as_next = next_unit
                .is_some_and(|nu| nu.story_start == unit.story_start && nu.story_end == unit.story_end);
            let next_non_break_fb = next_unit
                .filter(|nu| nu.kind != UnitKind::HardBreak)
                .map(|nu| first_base_byte(&story.text, nu.story_start, nu.story_end));
            tracking_after += trailing_advance_delta(
                story,
                unit.story_start,
                unit.story_end,
                next_non_break_fb,
                same_source_as_next,
                unit.base_size,
            );
        }
        if next_unit.is_some_and(|nu| !nu.joins_prev && nu.kind != UnitKind::Tab && nu.kind != UnitKind::HardBreak) {
            for sp in story.spans.iter() {
                if let SpanBody::Pair(pair) = &sp.body {
                    let seam_abs = (sp.range.start + pair.seam) as usize;
                    if seam_abs == unit.story_end {
                        let kern_len = pair.kern.unwrap_or_else(|| Length::em(0.0));
                        tracking_after += resolve_length(kern_len, unit.base_size);
                    }
                }
            }
        }
    }

    let leading = resolve_leading(style, para_style, unit.base_size);
    let ascent = (fm.ascent + total_shift).max(0.0);
    let descent = (fm.descent - total_shift).max(0.0);

    UnitMetrics {
        inline_advance,
        tracking_after,
        ascent,
        descent,
        baseline_shift: total_shift,
        sideways_center_shift: fm.sideways_center_shift,
        position_scale: pos_scale,
        leading,
        reading_pad: [0.0; 2],
        reading_over: [0.0; 2],
        zhuyin_extra: 0.0,
    }
}

pub fn apply_annotation_unit_widths(
    units: &[Unit],
    unit_metrics: &mut [UnitMetrics],
    annotations: &ParagraphAnnotations,
    writing: WritingMode,
) {
    if annotations.reading_pairs.is_empty() {
        return;
    }
    for (i, u) in units.iter().enumerate() {
        let z = unit_zhuyin_extra_advance(u, annotations, writing);
        if z > 0.0 {
            unit_metrics[i].zhuyin_extra = z;
            unit_metrics[i].inline_advance += z;
        }
    }
    widen_for_readings(units, unit_metrics, annotations, writing);
}

fn underline_side_is_right(side: UnderlineSide, lang: &str) -> bool {
    match side {
        UnderlineSide::Right => true,
        UnderlineSide::Left => false,
        UnderlineSide::Auto => {
            let l = lang.to_ascii_lowercase();
            l == "ja" || l.starts_with("ja-") || l == "ko" || l.starts_with("ko-")
        }
    }
}

pub fn insertion_band_metrics(
    shaped: &ShapedParagraph,
    story: &Story,
    para_style_idx: usize,
    insertion_style_idx: usize,
    writing: WritingMode,
) -> LineBandMetrics {
    let style = &story.chars[insertion_style_idx];
    let para = &story.paragraphs[para_style_idx];
    let orient = if writing == WritingMode::HorizontalTb {
        ResolvedOrientation::Horizontal
    } else {
        ResolvedOrientation::VerticalUpright
    };
    let fm = face_line_metrics(
        shaped.insertion_face.as_deref(),
        shaped.insertion_face_size,
        style.scale_x.unwrap_or(1.0),
        style.scale_y.unwrap_or(1.0),
        writing,
        orient,
    );
    LineBandMetrics {
        ascent: fm.ascent,
        descent: fm.descent,
        leading: resolve_leading(style, para, shaped.insertion_base_size),
        sideways_baseline_shift: 0.0,
        over_underline: 0.0,
        over_emphasis: 0.0,
        over_reading: 0.0,
        under_underline: 0.0,
        under_emphasis: 0.0,
        under_reading: 0.0,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn compute_band_metrics(
    units: &[Unit],
    unit_metrics: &[UnitMetrics],
    start: usize,
    end: usize,
    story: &Story,
    annotations: &ParagraphAnnotations,
    writing: WritingMode,
    fallback: LineBandMetrics,
) -> LineBandMetrics {
    if start >= end {
        return fallback;
    }
    let is_vert = writing != WritingMode::HorizontalTb;
    let mut ascent = 0.0f64;
    let mut descent = 0.0f64;
    let mut leading = 0.0f64;
    let mut sideways_baseline_shift = 0.0f64;
    let mut best_sideways_band = -1.0f64;
    let mut best_sideways_non_ws = false;
    let mut over_underline = 0.0f64;
    let mut over_emphasis = 0.0f64;
    let mut over_reading = 0.0f64;
    let mut under_underline = 0.0f64;
    let mut under_emphasis = 0.0f64;
    let mut under_reading = 0.0f64;

    for i in start..end {
        let um = &unit_metrics[i];
        let u = &units[i];
        ascent = ascent.max(um.ascent);
        descent = descent.max(um.descent);
        leading = leading.max(um.leading);
        if is_vert && u.orientation == ResolvedOrientation::VerticalSideways && u.kind != UnitKind::HardBreak {
            let non_ws = !u.is_whitespace;
            let band = um.ascent + um.descent;
            let better = (non_ws && !best_sideways_non_ws)
                || (non_ws == best_sideways_non_ws && band > best_sideways_band);
            if better {
                best_sideways_non_ws = non_ws;
                best_sideways_band = band;
                sideways_baseline_shift = um.sideways_center_shift;
            }
        }

        let style = &story.chars[u.first_char_style];
        if (style.decoration.unwrap_or(0) & 1) != 0 && u.kind != UnitKind::HardBreak {
            let ul_h = (u.base_size * 0.06).max(0.5);
            if is_vert {
                let lang = style.language.as_deref().unwrap_or("und");
                if underline_side_is_right(style.underline_side.unwrap_or(UnderlineSide::Auto), lang) {
                    over_underline = over_underline.max(ul_h);
                } else {
                    under_underline = under_underline.max(ul_h);
                }
            } else {
                under_underline = under_underline.max(ul_h);
            }
        }

        if let Some(emph) = annotations.emphasis_by_style.get(&u.first_char_style)
            && unit_eligible_for_emphasis(u, story)
        {
            let lane_h = (emph.mark_size * 0.6).max(1.0);
            if emph.is_over {
                over_emphasis = over_emphasis.max(lane_h);
            } else {
                under_emphasis = under_emphasis.max(lane_h);
            }
        }
    }

    let line_start_b = units[start].story_start;
    let line_end_b = units[end - 1].story_end;
    for rp in &annotations.reading_pairs {
        if rp.base_start >= line_start_b && rp.base_end <= line_end_b {
            if rp.layout == ReadingLayout::Zhuyin {
                if is_vert {
                    over_reading = over_reading.max(crate::annotations::zhuyin_room_px(rp.reading_em));
                } else {
                    let excess = (rp.natural_inline_len - (ascent + descent)).max(0.0);
                    if excess > 0.0 {
                        over_reading = over_reading.max(excess * 0.5);
                        under_reading = under_reading.max(excess * 0.5);
                    }
                }
                continue;
            }
            let rh = (rp.ascent + rp.descent).max(rp.reading_em);
            if rp.is_over {
                over_reading = over_reading.max(rh);
            } else {
                under_reading = under_reading.max(rh);
            }
        }
    }

    if over_emphasis + over_reading == 0.0 {
        over_underline = 0.0;
    }
    if under_emphasis + under_reading == 0.0 {
        under_underline = 0.0;
    }

    if ascent == 0.0 && descent == 0.0 {
        return fallback;
    }

    LineBandMetrics {
        ascent,
        descent,
        leading,
        sideways_baseline_shift,
        over_underline,
        over_emphasis,
        over_reading,
        under_underline,
        under_emphasis,
        under_reading,
    }
}

pub fn mixed_size_baseline_offset(
    align: MixedSizeAlign,
    line: LineBandMetrics,
    unit: UnitMetrics,
    writing: WritingMode,
    is_sideways: bool,
) -> f64 {
    if writing == WritingMode::HorizontalTb {
        return match align {
            MixedSizeAlign::Baseline => unit.baseline_shift,
            MixedSizeAlign::Top => unit.baseline_shift + (line.ascent - unit.ascent),
            MixedSizeAlign::Bottom => unit.baseline_shift - (line.descent - unit.descent),
            MixedSizeAlign::Center => {
                let line_mid = (line.ascent - line.descent) * 0.5;
                let unit_mid = (unit.ascent - unit.descent) * 0.5;
                unit.baseline_shift + (line_mid - unit_mid)
            }
        };
    }
    match align {
        MixedSizeAlign::Baseline => {
            unit.baseline_shift + if is_sideways { line.sideways_baseline_shift } else { 0.0 }
        }
        MixedSizeAlign::Center => unit.baseline_shift + unit.sideways_center_shift,
        MixedSizeAlign::Top => {
            unit.baseline_shift + (line.ascent - unit.ascent) + unit.sideways_center_shift
        }
        MixedSizeAlign::Bottom => {
            unit.baseline_shift - (line.descent - unit.descent) + unit.sideways_center_shift
        }
    }
}

pub fn default_mixed_size_align(para: &ParagraphStyle, writing: WritingMode) -> MixedSizeAlign {
    para.mixed_sizes.unwrap_or(match writing {
        WritingMode::HorizontalTb => MixedSizeAlign::Baseline,
        WritingMode::VerticalRl | WritingMode::VerticalLr => MixedSizeAlign::Center,
    })
}

pub fn paragraph_indents(
    para: &ParagraphStyle,
    insertion_em: f64,
    is_first_line: bool,
) -> (f64, f64) {
    let start_base = para
        .start_indent
        .map_or(0.0, |l| resolve_length(l, insertion_em));
    let first_extra = if is_first_line {
        para.first_indent
            .map_or(0.0, |l| resolve_length(l, insertion_em))
    } else {
        0.0
    };
    let end_indent = para
        .end_indent
        .map_or(0.0, |l| resolve_length(l, insertion_em));
    (start_base + first_extra, end_indent)
}

pub fn paragraph_spacing(para: &ParagraphStyle, insertion_em: f64) -> (f64, f64) {
    match para.spacing {
        Some([before, after]) => (
            resolve_length(before, insertion_em).max(0.0),
            resolve_length(after, insertion_em).max(0.0),
        ),
        None => (0.0, 0.0),
    }
}
