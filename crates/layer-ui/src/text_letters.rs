use super::*;
use super::transform_frame::{Frame, FrameHandle, FrameTurn, about, translation};
use layer_core::authored::{
    Affine64,
    text::{
        CharStyle, Frame as TextFrame, Length, PivotAnchor, Span, SpanBody, Story,
        TextRange, TextResult, TextState, TreatmentPivot, TreatmentSpan, TreatmentTransform,
        TreatmentUnit, WritingMode, canon_f64,
    },
    vector::{ItemId, Paint, Record, TextPlane},
};
use layer_text::{
    analyze::story_grapheme_ranges,
    metrics::resolve_length,
    treat::{
        CellBox, LocalBasis, letter_cells, letter_drawn, resolve_treatment_stack_transform,
        treatment_frame_affine, union_frame_bounds,
    },
};
use std::sync::Arc;

pub(super) const MIN_LETTER_SCALE: f64 = 0.05;
pub(super) const MAX_LETTER_SCALE: f64 = 20.0;
const BOX_CORNERS: [[f64; 2]; 4] = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BoxSize { least: f64, gap: f64, turn: f64, pub(super) reach: f64 }
pub(super) const FINGER_BOX: BoxSize = BoxSize { least: 72., gap: 24., turn: 32., reach: 22. };
pub(super) const POINTER_BOX: BoxSize = BoxSize { least: 40., gap: 12., turn: 24., reach: 10. };

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LetterBox {
    pub(super) letters: Frame,
    pad: [f64; 2],
    turn: f64,
    grips: Option<[[f64; 2]; 2]>,
}

impl LetterBox {
    pub(super) fn new(letters: Frame, size: BoxSize, logical_point: f64, grips: Option<bool>) -> Self {
        let [a, b, c, d, _, _] = letters.unit.0;
        let area = affine_det(letters.unit).abs();
        let pad = [c.hypot(d), a.hypot(b)].map(|other| (size.gap * logical_point).max((size.least * logical_point - area / other.max(1e-9)) * 0.5));
        let grips = grips.map(|starts_right| if starts_right { [[1., 0.], [0., 1.]] } else { [[0., 0.], [1., 1.]] });
        Self { letters, pad, turn: size.turn * logical_point, grips }
    }
    pub(super) fn turned_from_below(self) -> Self { Self { turn: -self.turn, ..self } }
    pub(super) fn frame(self) -> Frame { self.letters.padded(self.pad) }
    pub(super) fn grip(self, end: bool) -> Option<[f64; 2]> { Some(self.frame().at(self.grips?[usize::from(end)])) }
    pub(super) fn turn_stem(self) -> [[f64; 2]; 2] {
        let frame = self.frame();
        let (from, middle) = (frame.at([0.5, if self.turn < 0. { 1. } else { 0. }]), frame.at([0.5, 0.5]));
        let out = [from[0] - middle[0], from[1] - middle[1]];
        let length = self.turn.abs() / out[0].hypot(out[1]).max(f64::MIN_POSITIVE);
        [from, [from[0] + out[0] * length, from[1] + out[1] * length]]
    }
    pub(super) fn resize_handles(self) -> impl Iterator<Item = ([f64; 2], [f64; 2])> {
        let frame = self.frame();
        BOX_CORNERS.into_iter().filter(move |corner| self.grips.is_none_or(|grips| !grips.contains(corner))).map(move |corner| (corner, frame.at(corner)))
    }
    pub(super) fn hit(self, [x, y]: [f64; 2], reach: f64) -> Option<FrameHandle> {
        let far = |[hx, hy]: [f64; 2]| (hx - x).hypot(hy - y);
        let resize = self.resize_handles().map(|(corner, at)| (far(at), corner)).min_by(|a, b| a.0.total_cmp(&b.0)).filter(|(far, _)| *far <= reach);
        resize.map(|(_, corner)| FrameHandle::Scale(corner)).or_else(|| (far(self.turn_stem()[1]) <= reach).then_some(FrameHandle::Rotate))
    }
}

fn linear_only(m: Affine64) -> Affine64 {
    Affine64([m.0[0], m.0[1], m.0[2], m.0[3], 0.0, 0.0])
}

fn affine_det(m: Affine64) -> f64 {
    m.0[0] * m.0[3] - m.0[1] * m.0[2]
}

fn linear_of_treatment(tr: TreatmentTransform) -> Affine64 {
    let (sin_t, cos_t) = tr.turn.sin_cos();
    let a11 = tr.scale_inline;
    let a12 = tr.shear * tr.scale_descent;
    let a22 = tr.scale_descent;
    Affine64([
        canon_f64(cos_t * a11),
        canon_f64(sin_t * a11),
        canon_f64(cos_t * a12 - sin_t * a22),
        canon_f64(sin_t * a12 + cos_t * a22),
        0.0,
        0.0,
    ])
}

const ID_TRANSFORM: TreatmentTransform = TreatmentTransform { scale_inline: 1.0, scale_descent: 1.0, shear: 0.0, turn: 0.0 };

fn decompose_treatment_linear(m: Affine64, prev: TreatmentTransform) -> Option<TreatmentTransform> {
    let [r11, r21, r12, r22, _, _] = m.0;
    if !m.0.iter().all(|v| v.is_finite()) { return None; }
    let col0 = r11.hypot(r21);
    if col0 <= 1e-15 { return None; }
    let si_sign = if prev.scale_inline < 0.0 { -1.0 } else { 1.0 };
    let (scale_inline, turn) = (si_sign * col0, (r21 * si_sign).atan2(r11 * si_sign));
    let (cos_t, sin_t) = ((r11 * si_sign) / col0, (r21 * si_sign) / col0);
    let scale_descent = -sin_t * r12 + cos_t * r22;
    if scale_descent.abs() <= 1e-15 { return None; }
    let shear = (cos_t * r12 + sin_t * r22) / scale_descent;
    if !scale_inline.is_finite() || !scale_descent.is_finite() || !shear.is_finite() || !turn.is_finite() { return None; }
    let tr = TreatmentTransform { scale_inline: canon_f64(scale_inline), scale_descent: canon_f64(scale_descent), shear: canon_f64(shear), turn: canon_f64(turn) };
    let back = linear_of_treatment(tr);
    let scale = r11.abs().max(r21.abs()).max(r12.abs()).max(r22.abs()).max(1.0);
    (0..4).all(|i| (back.0[i] - m.0[i]).abs() <= 1e-7 * scale).then_some(tr)
}

fn is_whole_treatment(sp: &Span) -> bool {
    matches!(&sp.body, SpanBody::Treatment(t) if t.unit != Some(TreatmentUnit::EachLetter))
}

fn first_logical_cell<'a>(cells: &[&'a CellBox]) -> Option<&'a CellBox> {
    cells.iter().copied().min_by_key(|cell| cell.story_start)
}

fn is_identity_affine(m: Affine64, pivot: [f64; 2]) -> bool {
    let q = m.map(pivot);
    (m.0[0] - 1.0).abs() <= 1e-6 && m.0[1].abs() <= 1e-6 && m.0[2].abs() <= 1e-6
        && (m.0[3] - 1.0).abs() <= 1e-6 && (q[0] - pivot[0]).hypot(q[1] - pivot[1]) <= 1e-5
}

fn flat_identity_plane() -> TextPlane {
    TextPlane::new(Vec::new(), [0.0; 4], Affine64::default())
}

pub(super) struct EditableTextItem {
    pub(super) story: Arc<Story>,
    pub(super) frame: Arc<TextFrame>,
    pub(super) result: Arc<TextResult>,
    pub(super) placement: Affine64,
    pub(super) to_doc: Affine64,
    pub(super) plane: TextPlane,
}

#[derive(Clone)]
pub(super) struct LetterUnit {
    pub(super) range: TextRange,
    pub(super) is_whitespace: bool,
    pub(super) order: i64,
    pub(super) treated_quads: Vec<[[f64; 2]; 4]>,
}

pub(super) struct LetterGeometry {
    pub(super) all_cells: Vec<CellBox>,
    pub(super) units: Vec<LetterUnit>,
    letter_starts: Vec<usize>,
}

impl LetterGeometry {
    pub(super) fn new(story: &Story, result: &TextResult) -> Self {
        let all_cells: Vec<_> = letter_cells(story, result).into_iter().flatten().collect();
        let mut letter_starts: Vec<usize> = all_cells.iter().map(|cell| cell.story_start).collect();
        letter_starts.sort_unstable();
        let mut units: Vec<_> = atomic_story_ranges(story, Some(result)).into_iter().map(|(start, end)| LetterUnit {
            range: TextRange::new(start as u64, (end - start) as u64),
            is_whitespace: story.text[start..end].chars().all(char::is_whitespace),
            order: 0,
            treated_quads: Vec::new(),
        }).collect();
        for cell in &all_cells {
            let at = units.partition_point(|unit| end_of(unit.range) <= cell.story_start as u64);
            let Some(unit) = units.get_mut(at) else { continue };
            let (drawn, order) = letter_drawn(story, cell, &all_cells);
            unit.order = order;
            unit.treated_quads.push(cell.corners_frame().map(|p| drawn.map(p)));
        }
        units.retain(|unit| !unit.treated_quads.is_empty());
        Self { all_cells, units, letter_starts }
    }

    fn units_in(&self, range: TextRange) -> Vec<&LetterUnit> {
        self.units.iter().filter(|unit| !unit.is_whitespace && overlap(unit.range, range)).collect()
    }

    fn cells_in(&self, range: TextRange) -> Vec<&CellBox> {
        let (start, end) = (range.start as usize, end_of(range) as usize);
        self.all_cells.iter().filter(|cell| cell.story_start >= start && cell.story_start < end).collect()
    }

    pub(super) fn letter_starts(&self) -> &[usize] { &self.letter_starts }

    pub(super) fn whole_letters(&self, highlighted: TextRange) -> Option<TextRange> {
        let units = self.units_in(highlighted);
        let (first, last) = (units.first()?, units.last()?);
        Some(TextRange::new(first.range.start, end_of(last.range) - first.range.start))
    }

    pub(super) fn letter_at(&self, plane: &TextPlane, point: [f64; 2], reach: f64) -> Option<TextRange> {
        hit_unit(self, plane, point, reach).map(|unit| self.units[unit].range)
    }
}

fn end_of(range: TextRange) -> u64 { range.start + range.len }
pub(super) fn overlap(a: TextRange, b: TextRange) -> bool { a.start < end_of(b) && b.start < end_of(a) }

#[derive(Clone)]
pub(super) struct LetterEntry {
    pub(super) range: TextRange,
    basis: LocalBasis,
    em_size: f64,
    pivot_frame: [f64; 2],
    pre_pivot_old: [f64; 2],
    doc_pivot_old: [f64; 2],
    last_pre_pivot: [f64; 2],
    own_transform: TreatmentTransform,
    own_affine: Affine64,
    outer_affine: Affine64,
    outer_inv: Affine64,
    treated_corners_frame: Vec<[f64; 2]>,
}

fn center_pivot() -> TreatmentPivot {
    TreatmentPivot {
        anchor: PivotAnchor::Center,
        inline: Length::px(0.0),
        descent: Length::px(0.0),
    }
}

pub(super) fn char_style_at(story: &Story, byte: usize) -> &CharStyle {
    let mut pos = 0usize;
    for &(len, idx) in story.runs.iter() {
        let next = pos + len as usize;
        if byte < next {
            return &story.chars[idx as usize];
        }
        pos = next;
    }
    let idx = story.para_rows.first().map_or(0, |&(_, c)| c as usize);
    &story.chars[idx]
}

pub(super) fn atomic_story_ranges(story: &Story, result: Option<&TextResult>) -> Vec<(usize, usize)> {
    let mut intervals = story_grapheme_ranges(story);
    if let Some(res) = result {
        for cl in res.clusters.iter() {
            if cl.source.aux.is_some() || cl.source.base.len == 0 {
                continue;
            }
            let s = cl.source.base.start as usize;
            let e = s.saturating_add(cl.source.base.len as usize);
            if e <= story.text.len()
                && story.text.is_char_boundary(s)
                && story.text.is_char_boundary(e)
                && !story.text[s..e].chars().any(|c| matches!(c, '\n' | '\r' | '\u{2028}'))
            {
                intervals.push((s, e));
            }
        }
    }
    intervals.sort_by_key(|&(s, e)| (s, e));
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(intervals.len());
    for (s, e) in intervals {
        if s >= e { continue; }
        if let Some(last) = merged.last_mut() && s < last.1 {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }
    merged
}

fn quad_bounds(quad: &[[f64; 2]; 4]) -> [f64; 4] {
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for p in quad {
        b[0] = b[0].min(p[0]);
        b[1] = b[1].min(p[1]);
        b[2] = b[2].max(p[0]);
        b[3] = b[3].max(p[1]);
    }
    b
}

fn point_in_quad(p: [f64; 2], q: &[[f64; 2]; 4]) -> bool {
    let mut pos = false;
    let mut neg = false;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) % 4];
        let cross = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        if cross > 1e-9 { pos = true; }
        else if cross < -1e-9 { neg = true; }
        if pos && neg { return false; }
    }
    pos || neg
}

fn dist_to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-18 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
    (p[0] - (a[0] + dx * t)).hypot(p[1] - (a[1] + dy * t))
}

fn dist_to_quad(p: [f64; 2], q: &[[f64; 2]; 4]) -> f64 {
    if point_in_quad(p, q) { return 0.0; }
    (0..4).map(|i| dist_to_segment(p, q[i], q[(i + 1) % 4])).fold(f64::INFINITY, f64::min)
}

fn unit_doc_quads(unit: &LetterUnit, plane: &TextPlane) -> Vec<[[f64; 2]; 4]> {
    unit.treated_quads
        .iter()
        .filter_map(|q| Some([plane.map(q[0])?, plane.map(q[1])?, plane.map(q[2])?, plane.map(q[3])?]))
        .collect()
}

fn units_doc_bounds(units: &[&LetterUnit], plane: &TextPlane) -> Option<[f64; 4]> {
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for u in units {
        for q in unit_doc_quads(u, plane) {
            let qb = quad_bounds(&q);
            b = [b[0].min(qb[0]), b[1].min(qb[1]), b[2].max(qb[2]), b[3].max(qb[3])];
        }
    }
    b.iter().all(|v| v.is_finite()).then_some(b)
}

fn hit_unit(geom: &LetterGeometry, plane: &TextPlane, doc_pt: [f64; 2], reach_doc: f64) -> Option<usize> {
    let mut best: Option<(usize, f64, i64)> = None;
    for (idx, unit) in geom.units.iter().enumerate() {
        if unit.is_whitespace { continue; }
        let quads = unit_doc_quads(unit, plane);
        let dist = quads.iter().map(|q| dist_to_quad(doc_pt, q)).fold(f64::INFINITY, f64::min);
        if dist > reach_doc { continue; }
        let wins = match best {
            None => true,
            Some((best_idx, best_d, best_ord)) => {
                if dist + 1e-6 < best_d {
                    true
                } else if (dist - best_d).abs() <= 1e-6 {
                    unit.order > best_ord || (unit.order == best_ord && idx > best_idx)
                } else {
                    false
                }
            }
        };
        if wins {
            best = Some((idx, dist, unit.order));
        }
    }
    best.map(|(idx, _, _)| idx)
}

fn own_treatment_to_center(tr: &TreatmentSpan, first: &CellBox, pivot_frame: [f64; 2]) -> (TreatmentTransform, [f64; 2], Affine64) {
    let tr_pivot = if tr.pivot.is_some_and(|p| p.anchor == PivotAnchor::Center) { pivot_frame } else { first.basis.origin };
    let own_m = treatment_frame_affine(tr, first.basis, tr_pivot, first.base_size);
    let moved = own_m.map(pivot_frame);
    let d_local = first.basis.matrix_frame_to_local().map_vector([moved[0] - pivot_frame[0], moved[1] - pivot_frame[1]]);
    let em = first.base_size.max(1e-6);
    (tr.transform.unwrap_or(ID_TRANSFORM), [canon_f64(d_local[0] / em), canon_f64(d_local[1] / em)], own_m)
}

fn part_ref(letters: &LetterGeometry, part: TextRange) -> Option<(Vec<&CellBox>, &CellBox, [f64; 2], bool)> {
    let cells = letters.cells_in(part);
    let first = first_logical_cell(&cells)?;
    let b = union_frame_bounds(cells.iter().copied())?;
    let one_letter = cells.iter().all(|c| c.story_start == first.story_start);
    Some((cells, first, [0.5 * (b[0] + b[2]), 0.5 * (b[1] + b[3])], one_letter))
}

fn part_stack_affine(story: &Story, part: TextRange, part_cells: &[&CellBox], first: &CellBox, one_letter: bool, include_own: bool, all_cells: &[CellBox]) -> (Affine64, Vec<usize>) {
    let (a, b) = (part.start as usize, end_of(part) as usize);
    let chain: Vec<usize> = story.spans.iter().enumerate().filter_map(|(idx, sp)| {
        let SpanBody::Treatment(t) = &sp.body else { return None };
        let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
        let covers = part_cells.iter().all(|c| c.story_start >= s && c.story_start < e);
        let hit = if t.unit == Some(TreatmentUnit::EachLetter) {
            include_own && one_letter && covers
        } else if include_own {
            covers
        } else {
            s <= a && e >= b && (s, e) != (a, b)
        };
        hit.then_some(idx)
    }).collect();
    let affine = if chain.is_empty() { Affine64::default() } else { resolve_treatment_stack_transform(story, &chain, first, all_cells).0 };
    (affine, chain)
}

pub(super) fn picked_frame(story: &Story, letters: &LetterGeometry, picked: TextRange, plane: &TextPlane) -> Option<Frame> {
    let units = letters.units_in(picked);
    if !plane.is_flat() && units.len() > 1 {
        let [x0, y0, x1, y1] = units_doc_bounds(&units, plane)?;
        return Some(Frame { unit: Affine64([(x1 - x0).max(1e-3), 0.0, 0.0, (y1 - y0).max(1e-3), x0, y0]), pivot: [0.5 * (x0 + x1), 0.5 * (y0 + y1)], corners: None });
    }
    let cells = letters.cells_in(picked);
    let first = first_logical_cell(&cells)?;
    let part0 = story.treatment_parts(picked, letters.letter_starts()).first().copied().unwrap_or(picked);
    let (pcells0, first0, _, one0) = part_ref(letters, part0)?;
    let raw_drawn = part_stack_affine(story, part0, &pcells0, first0, one0, true, &letters.all_cells).0;
    let (drawn, drawn_inv) = raw_drawn.inverse().map_or((Affine64::default(), Affine64::default()), |inv| (raw_drawn, inv));

    let [x, y] = first.basis.inline_dir;
    let one_direction = cells.iter().all(|cell| (cell.basis.inline_dir[0] * x + cell.basis.inline_dir[1] * y) > 1.0 - 1e-6);
    let across = match (one_direction, story.writing.unwrap_or(WritingMode::HorizontalTb)) {
        (false, _) => [1.0, 0.0],
        (true, WritingMode::HorizontalTb) => [x, y],
        (true, WritingMode::VerticalRl | WritingMode::VerticalLr) => [y, -x],
    };
    let axes = LocalBasis::from_tangent(first.basis.origin, across);
    let to_axes = axes.matrix_frame_to_local().compose(drawn_inv);
    let (mut least, mut most) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for corner in units.iter().flat_map(|unit| &unit.treated_quads).flatten() {
        let at = to_axes.map(*corner);
        least = [0, 1].map(|axis| least[axis].min(at[axis]));
        most = [0, 1].map(|axis| most[axis].max(at[axis]));
    }
    let sides = [0, 1].map(|axis| (most[axis] - least[axis]).max(1e-3));
    let box_to_frame = drawn.compose(axes.matrix_local_to_frame()).compose(Affine64([sides[0], 0.0, 0.0, sides[1], least[0], least[1]]));
    let centre = box_to_frame.map([0.5, 0.5]);
    let pivot = plane.map(centre)?;
    let [a, b, c, d, _, _] = plane.derivative(centre)?.0;
    let near_centre = Affine64([a, b, c, d, pivot[0] - a * centre[0] - c * centre[1], pivot[1] - b * centre[0] - d * centre[1]]);
    let corners = BOX_CORNERS.map(|corner| plane.map(box_to_frame.map(corner)));
    Some(Frame {
        unit: near_centre.compose(box_to_frame),
        pivot,
        corners: match corners { [Some(a), Some(b), Some(c), Some(d)] if !plane.is_flat() => Some([a, b, c, d]), _ => None },
    })
}

fn bent_entry_ranges(story: &Story, letters: &LetterGeometry, picked: TextRange, letter_starts: &[usize]) -> Vec<TextRange> {
    let (pa, pb) = (picked.start, end_of(picked));
    let mut groups = Vec::new();
    for sp in story.spans.iter() {
        let SpanBody::Reading(r) = &sp.body else { continue };
        let mut cur = sp.range.start;
        for pair in r.pairs.iter() {
            if cur >= pa && cur + pair.base_len <= pb { groups.push((cur, cur + pair.base_len)); }
            cur += pair.base_len;
        }
    }
    let (units, mut raw, mut ui) = (letters.units_in(picked), Vec::new(), 0);
    while ui < units.len() {
        let s = units[ui].range.start;
        let ge = groups.iter().find(|&&(gs, ge)| s >= gs && s < ge).map_or(end_of(units[ui].range), |&(_, ge)| ge);
        let mut e = end_of(units[ui].range);
        ui += 1;
        while ui < units.len() && units[ui].range.start < ge { e = end_of(units[ui].range); ui += 1; }
        raw.push(TextRange::new(s, e - s));
    }
    raw.into_iter().flat_map(|r| story.treatment_parts(r, letter_starts)).collect()
}

pub(super) fn letter_entries(story: &Story, letters: &LetterGeometry, picked: TextRange, plane: &TextPlane) -> Option<Vec<LetterEntry>> {
    let letter_starts = letters.letter_starts();
    let ranges = if plane.is_flat() { story.treatment_parts(picked, letter_starts) } else { bent_entry_ranges(story, letters, picked, letter_starts) };
    if ranges.is_empty() { return None; }
    ranges.into_iter().map(|range| {
        let (pcells, first, pivot_frame, one_letter) = part_ref(letters, range)?;
        let own_tr = story.treatment_at(range).cloned().unwrap_or_default();
        let (own_transform, _, own_affine) = own_treatment_to_center(&own_tr, first, pivot_frame);
        let outer_affine = part_stack_affine(story, range, &pcells, first, one_letter, false, &letters.all_cells).0;
        let outer_inv = outer_affine.inverse()?;
        let (pre_pivot_old, treated_corners_frame) = if plane.is_flat() {
            (outer_affine.compose(own_affine).map(pivot_frame), Vec::new())
        } else {
            let corners: Vec<[f64; 2]> = letters.cells_in(range).into_iter().flat_map(|cell| {
                let drawn = letter_drawn(story, cell, &letters.all_cells).0;
                cell.corners_frame().map(|p| drawn.map(p))
            }).collect();
            let b = corners.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |a, p| [a[0].min(p[0]), a[1].min(p[1]), a[2].max(p[0]), a[3].max(p[1])]);
            (if b[0].is_finite() { [0.5 * (b[0] + b[2]), 0.5 * (b[1] + b[3])] } else { outer_affine.compose(own_affine).map(pivot_frame) }, corners)
        };
        Some(LetterEntry {
            range, basis: first.basis, em_size: first.base_size.max(1e-6), pivot_frame,
            pre_pivot_old, doc_pivot_old: plane.map(pre_pivot_old)?, last_pre_pivot: pre_pivot_old,
            own_transform, own_affine, outer_affine, outer_inv, treated_corners_frame,
        })
    }).collect()
}

fn apply_to_parts(
    entries: &[LetterEntry],
    story: &Story,
    mut want_m: impl FnMut(&LetterEntry) -> Option<(Affine64, bool)>,
) -> Option<Story> {
    let mut planned = Vec::with_capacity(entries.len());
    for entry in entries {
        let (m_want, keep_transform) = want_m(entry)?;
        let b = linear_only(entry.basis.matrix_local_to_frame());
        let b_inv = linear_only(entry.basis.matrix_frame_to_local());
        let next_transform = if keep_transform {
            entry.own_transform
        } else {
            let x_lin = linear_only(entry.outer_inv).compose(linear_only(m_want));
            decompose_treatment_linear(b_inv.compose(x_lin).compose(b), entry.own_transform)?
        };
        let target = m_want.map(entry.pivot_frame);
        let moved = entry.outer_inv.map_vector([target[0] - entry.outer_affine.0[4], target[1] - entry.outer_affine.0[5]]);
        let d_local = b_inv.map_vector([moved[0] - entry.pivot_frame[0], moved[1] - entry.pivot_frame[1]]);
        if !d_local[0].is_finite() || !d_local[1].is_finite() { return None; }
        let next_offset_em = d_local.map(|px| canon_f64(px / entry.em_size));
        let check = TreatmentSpan { pivot: Some(center_pivot()), offset: Some(next_offset_em.map(Length::em)), transform: Some(next_transform), ..TreatmentSpan::default() };
        let got = entry.outer_affine.compose(treatment_frame_affine(&check, entry.basis, entry.pivot_frame, entry.em_size));
        let got_p = got.map(entry.pivot_frame);
        let scale = (0..4).map(|i| m_want.0[i].abs()).fold(1.0_f64, f64::max);
        if !(0..4).all(|i| (got.0[i] - m_want.0[i]).abs() <= 1e-6 * scale)
            || (got_p[0] - target[0]).hypot(got_p[1] - target[1]) > 1e-5
        {
            return None;
        }
        planned.push((entry.range, entry.em_size, next_offset_em, next_transform));
    }
    let ranges: Vec<TextRange> = planned.iter().map(|&(r, _, _, _)| r).collect();
    story.upsert_treatments(&ranges, |i, tr| write_motion(tr, planned[i].1, planned[i].2, planned[i].3)).ok()
}

fn same_value(a: f64, b: f64, eps: f64) -> bool { (a - b).abs() <= eps || (a as f32) == (b as f32) }

fn write_motion(tr: &mut TreatmentSpan, em: f64, next_em: [f64; 2], next_tf: TreatmentTransform) {
    let at_center = tr.pivot.is_some_and(|p| p.anchor == PivotAnchor::Center && p.inline.value == 0.0 && p.descent.value == 0.0);
    if next_tf != ID_TRANSFORM && !at_center { tr.pivot = Some(center_pivot()); }
    tr.offset = Some([0, 1].map(|axis| match tr.offset.map(|o| o[axis]) {
        Some(old) if same_value(next_em[axis], resolve_length(old, em) / em, 1e-7) => old,
        _ => Length::em(canon_f64(next_em[axis])),
    }));
    tr.transform = Some(next_tf);
}

pub(super) fn apply_entries_with_delta(
    entries: &[LetterEntry],
    plane: &TextPlane,
    base_story: &Story,
    delta_doc: Affine64,
) -> Option<(Story, Vec<[f64; 2]>)> {
    let h_doc = linear_only(delta_doc);
    let pure_translate = (h_doc.0[0] - 1.0).abs() <= 1e-12
        && h_doc.0[1].abs() <= 1e-12
        && h_doc.0[2].abs() <= 1e-12
        && (h_doc.0[3] - 1.0).abs() <= 1e-12;
    let flat_d_frame = if plane.is_flat() {
        let j = plane.derivative([0.0, 0.0])?;
        let o0 = plane.map([0.0, 0.0])?;
        let plane_affine = Affine64([j.0[0], j.0[1], j.0[2], j.0[3], o0[0], o0[1]]);
        Some(plane_affine.inverse()?.compose(delta_doc).compose(plane_affine))
    } else {
        None
    };

    let mut new_pivots = Vec::with_capacity(entries.len());
    let next_story = apply_to_parts(entries, base_story, |entry| {
        if let Some(df) = flat_d_frame {
            new_pivots.push(df.map(entry.pre_pivot_old));
            return Some((df.compose(entry.outer_affine).compose(entry.own_affine), pure_translate));
        }
        let p_new = plane.unmap_near(delta_doc.map(entry.doc_pivot_old), entry.last_pre_pivot)?;
        let (j_old, j_new) = (plane.derivative(entry.pre_pivot_old)?, plane.derivative(p_new)?);
        if affine_det(j_new) * affine_det(j_old) <= 0.0 { return None; }
        let same_j = pure_translate && j_new == j_old;
        let l_frame = if same_j { Affine64::default() } else { j_new.inverse()?.compose(h_doc).compose(j_old) };
        let df = translation(p_new).compose(l_frame).compose(translation([-entry.pre_pivot_old[0], -entry.pre_pivot_old[1]]));
        let mut pre_bounds = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for &c in &entry.treated_corners_frame {
            let p = df.map(c);
            pre_bounds = [pre_bounds[0].min(p[0]), pre_bounds[1].min(p[1]), pre_bounds[2].max(p[0]), pre_bounds[3].max(p[1])];
        }
        if !plane.one_to_one(pre_bounds) { return None; }
        new_pivots.push(p_new);
        Some((df.compose(entry.outer_affine).compose(entry.own_affine), same_j))
    })?;
    Some((next_story, new_pivots))
}

pub(super) struct LetterDrag {
    story: Arc<Story>,
    plane: TextPlane,
    entries: Vec<LetterEntry>,
    start_turn: f64,
    held: LetterBox,
    pub(super) shown: LetterBox,
    pub(super) handle: FrameHandle,
    press: [f64; 2],
}

impl LetterDrag {
    pub(super) fn new(story: &Arc<Story>, letters: &LetterGeometry, picked: TextRange, (plane, held): (TextPlane, LetterBox), (handle, press): (FrameHandle, [f64; 2])) -> Option<Self> {
        let entries = letter_entries(story, letters, picked, &plane)?;
        let start_turn = entries.first().and_then(|entry| {
            let adj = letter_adjustment(story, letters, picked)?;
            let drawn = plane.derivative(entry.pre_pivot_old).unwrap_or_default().compose(entry.basis.matrix_local_to_frame());
            Some(adj.transform.turn * affine_det(drawn).signum())
        }).unwrap_or(0.0);
        Some(Self { story: story.clone(), plane, entries, start_turn, held, shown: held, handle, press })
    }

    pub(super) fn story(&self) -> &Arc<Story> { &self.story }

    pub(super) fn to(&mut self, point: [f64; 2], modifiers: Modifiers, unit: f64) -> Option<Story> {
        let delta = match self.handle {
            FrameHandle::Rotate => self.held.letters.delta(FrameHandle::Rotate, self.press, point, modifiers, false, FrameTurn { start: self.start_turn, unit })?,
            FrameHandle::Scale(handle) => self.scaled(handle, point, modifiers)?,
            FrameHandle::Move | FrameHandle::Pivot => translation([point[0] - self.press[0], point[1] - self.press[1]]),
        };
        let (story, pivots) = apply_entries_with_delta(&self.entries, &self.plane, &self.story, delta)?;
        self.shown = LetterBox { letters: self.held.letters.moved(delta), ..self.held };
        for (entry, pivot) in self.entries.iter_mut().zip(pivots) { entry.last_pre_pivot = pivot; }
        Some(story)
    }

    fn scaled(&self, handle: [f64; 2], point: [f64; 2], modifiers: Modifiers) -> Option<Affine64> {
        let unit = self.held.letters.unit;
        let inverse = unit.inverse()?;
        let anchor = if modifiers.alt { inverse.map(self.held.letters.pivot) } else { handle.map(|v| 1.0 - v) };
        let held = unit.map(handle);
        let at = inverse.map([held[0] + point[0] - self.press[0], held[1] + point[1] - self.press[1]]);
        let mut scale = [0, 1].map(|axis| {
            let span = handle[axis] - anchor[axis];
            if handle[axis] == 0.5 || span == 0.0 { 1.0 } else { (at[axis] - anchor[axis]) / span }
        });
        if modifiers.shift && handle[0] != 0.5 && handle[1] != 0.5 {
            scale = [if (scale[0] - 1.0).abs() >= (scale[1] - 1.0).abs() { scale[0] } else { scale[1] }; 2];
        }
        if scale.iter().any(|v| !v.is_finite()) { return None; }
        let scale = scale.map(|v| v.clamp(MIN_LETTER_SCALE, MAX_LETTER_SCALE));
        Some(unit.compose(about(anchor, [scale[0], 0.0, 0.0, scale[1]])).compose(inverse))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct LetterAdjustment { pub(super) offset_em: [f64; 2], pub(super) transform: TreatmentTransform, pub(super) resettable: bool }

#[derive(Clone, Copy, Debug)]
pub(super) enum LetterField { OffsetX(f64), OffsetY(f64), ScaleX(f64), ScaleY(f64), TurnDeg(f64) }

fn is_resettable_parts(story: &Story, letters: &LetterGeometry, picked: TextRange, parts: &[TextRange]) -> bool {
    let (a, b) = (picked.start as usize, end_of(picked) as usize);
    let has_visual = |t: &TreatmentSpan| t.order.is_some_and(|o| o != 0) || t.opacity.is_some_and(|o| o < 1.0) || t.paints.is_some() || t.hidden == Some(true);
    let has_any = |t: &TreatmentSpan| t.transform.is_some() || t.offset.is_some() || has_visual(t);
    for sp in story.spans.iter() {
        let SpanBody::Treatment(t) = &sp.body else { continue };
        let (s, e) = (sp.range.start as usize, (sp.range.start + sp.range.len) as usize);
        if t.unit == Some(TreatmentUnit::EachLetter) {
            if s < b && e > a && has_any(t) { return true; }
        } else if s >= a && e <= b {
            let on_part = parts.binary_search_by_key(&sp.range.start, |p| p.start).ok().is_some_and(|k| parts[k] == sp.range);
            if if on_part { has_visual(t) } else { has_any(t) } { return true; }
        }
    }
    parts.iter().any(|&part| {
        part_ref(letters, part).is_some_and(|(pcells, first, pivot, one)| {
            let (m, chain) = part_stack_affine(story, part, &pcells, first, one, true, &letters.all_cells);
            !chain.is_empty() && !is_identity_affine(m, pivot)
        })
    })
}

pub(super) fn is_resettable(story: &Story, letters: &LetterGeometry, picked: TextRange) -> bool {
    is_resettable_parts(story, letters, picked, &story.treatment_parts(picked, letters.letter_starts()))
}

pub(super) fn reset_letters(story: &Story, letters: &LetterGeometry, picked: TextRange) -> Result<Story, &'static str> {
    if !is_resettable(story, letters, picked) { return Ok(story.clone()); }
    let cleared = story.reset_treatment(picked)?;
    let entries: Vec<_> = letter_entries(&cleared, letters, picked, &flat_identity_plane())
        .ok_or("Cannot invert enclosing treatment")?
        .into_iter().filter(|e| !is_identity_affine(e.outer_affine, e.pivot_frame)).collect();
    if entries.is_empty() { return Ok(cleared); }
    apply_to_parts(&entries, &cleared, |_| Some((Affine64::default(), false))).ok_or("Cannot invert enclosing treatment")
}

pub(super) fn letter_adjustment(story: &Story, letters: &LetterGeometry, picked: TextRange) -> Option<LetterAdjustment> {
    let parts = story.treatment_parts(picked, letters.letter_starts());
    let part0 = *parts.first()?;
    let (pcells0, first0, pivot0, one0) = part_ref(letters, part0)?;
    let (m, chain0) = part_stack_affine(story, part0, &pcells0, first0, one0, true, &letters.all_cells);
    let simple = chain0.is_empty() || (chain0.len() == 1 && story.spans[chain0[0]].range == part0 && is_whole_treatment(&story.spans[chain0[0]]));
    let (transform, offset_em) = if simple {
        let (tr, off, _) = own_treatment_to_center(&story.treatment_at(part0).cloned().unwrap_or_default(), first0, pivot0);
        (tr, off)
    } else {
        let em0 = first0.base_size.max(1e-6);
        let moved = m.map(pivot0);
        let d_local = first0.basis.matrix_frame_to_local().map_vector([moved[0] - pivot0[0], moved[1] - pivot0[1]]);
        let (b, b_inv) = (linear_only(first0.basis.matrix_local_to_frame()), linear_only(first0.basis.matrix_frame_to_local()));
        let m_local = b_inv.compose(linear_only(m)).compose(b);
        let prev = story.treatment_at(part0).and_then(|t| t.transform).unwrap_or(ID_TRANSFORM);
        let tr = decompose_treatment_linear(m_local, prev).unwrap_or_else(|| {
            let [r11, r21, r12, r22, _, _] = m_local.0;
            TreatmentTransform { scale_inline: canon_f64(r11.hypot(r21)), scale_descent: canon_f64(r12.hypot(r22)), shear: 0.0, turn: 0.0 }
        });
        (tr, [canon_f64(d_local[0] / em0), canon_f64(d_local[1] / em0)])
    };
    Some(LetterAdjustment { offset_em, transform, resettable: is_resettable_parts(story, letters, picked, &parts) })
}

pub(super) fn adjust_letters(story: &Story, letters: &LetterGeometry, picked: TextRange, field: LetterField) -> Option<Story> {
    let before = letter_adjustment(story, letters, picked)?;
    let unchanged = match field {
        LetterField::OffsetX(v) => same_value(v, before.offset_em[0], 1e-7),
        LetterField::OffsetY(v) => same_value(v, before.offset_em[1], 1e-7),
        LetterField::ScaleX(v) => same_value(v, before.transform.scale_inline, 1e-7),
        LetterField::ScaleY(v) => same_value(v, before.transform.scale_descent, 1e-7),
        LetterField::TurnDeg(v) => same_value(v, canon_f64(before.transform.turn.to_degrees()), 1e-5),
    };
    if unchanged { return Some(story.clone()); }

    let mut after = before;
    match field {
        LetterField::OffsetX(v) => after.offset_em[0] = canon_f64(v),
        LetterField::OffsetY(v) => after.offset_em[1] = canon_f64(v),
        LetterField::ScaleX(v) => after.transform.scale_inline = canon_f64(v.clamp(MIN_LETTER_SCALE, MAX_LETTER_SCALE)),
        LetterField::ScaleY(v) => after.transform.scale_descent = canon_f64(v.clamp(MIN_LETTER_SCALE, MAX_LETTER_SCALE)),
        LetterField::TurnDeg(v) => after.transform.turn = canon_f64(v.to_radians()),
    }

    let entries = letter_entries(story, letters, picked, &flat_identity_plane())?;
    let part0 = entries[0].range;
    let (pcells0, first0, _, one0) = part_ref(letters, part0)?;
    let (m_old, chain0) = part_stack_affine(story, part0, &pcells0, first0, one0, true, &letters.all_cells);
    if entries.len() == 1 && (chain0.is_empty() || (chain0.len() == 1 && story.spans[chain0[0]].range == part0 && is_whole_treatment(&story.spans[chain0[0]]))) {
        return story.upsert_treatment(part0, |tr| write_motion(tr, entries[0].em_size, after.offset_em, after.transform)).ok();
    }
    let tr_after = TreatmentSpan { pivot: Some(center_pivot()), offset: Some(after.offset_em.map(|em| Length::em(canon_f64(em)))), transform: Some(after.transform), ..TreatmentSpan::default() };
    let m_after = treatment_frame_affine(&tr_after, entries[0].basis, entries[0].pivot_frame, entries[0].em_size);
    let direct_part0 = chain0.iter().all(|&i| {
        let sp = &story.spans[i];
        is_whole_treatment(sp) && sp.range.start <= part0.start && end_of(sp.range) >= end_of(part0)
    }) && chain0.iter().filter(|&&i| story.spans[i].range == part0).count() <= 1;
    let d_frame = if direct_part0 && entries.len() == 1 { Affine64::default() } else { m_after.compose(m_old.inverse()?) };
    let keep = matches!(field, LetterField::OffsetX(_) | LetterField::OffsetY(_));
    apply_to_parts(&entries, story, |e| {
        Some((if direct_part0 && e.range == part0 { m_after } else { d_frame.compose(e.outer_affine).compose(e.own_affine) }, keep))
    })
}

pub(super) fn letter_paint_color(style: &CharStyle) -> layer_core::color::RgbColor {
    style.paint.as_ref().and_then(|s| {
        s.entries.iter().find_map(|e| match e {
            layer_core::authored::vector::PaintEntry::Fill(f) => f.paint.rgb(),
            _ => None,
        })
    }).unwrap_or(layer_core::color::RgbColor::BLACK)
}

pub(super) fn fill_style_for_color(color: layer_core::color::RgbColor) -> Arc<layer_core::authored::vector::Style> {
    Arc::new(layer_core::authored::vector::Style::new(vec![
        layer_core::authored::vector::PaintEntry::Fill(layer_core::authored::vector::Fill {
            paint: Paint::color(color),
            unknown: None,
        }),
    ]))
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn editable_text_with_transforms(
        &self,
        layer: OccurrenceHandle,
        item: ItemId,
    ) -> Option<EditableTextItem> {
        let doc = self.engine.document();
        let object = doc.scene().vector_layer(layer)?;
        let (mut story, mut frame, result, mut placement, maps) = {
            let Record::Text(text) = object.record(object.find(item)?)? else { return None };
            let TextState::Editable { story, frame, result } = text.state() else { return None };
            (story.clone(), frame.clone(), result.clone()?, text.placement, text.maps())
        };
        if let Some((pending_story, pending_frame, pending_placement)) = self.text_edits.pending_for(layer, item) {
            story = pending_story.clone();
            frame = pending_frame.clone();
            placement = pending_placement;
        }
        let effective = object.effective_placement(item)?;
        let offset = doc.scene().occurrence_offset64(layer);
        let to_doc = translation(offset).compose(object.transform()).compose(effective);
        let room = if maps.is_empty() { [0.; 4] } else { object.text_room(item).unwrap_or([0.; 4]) };
        let plane = TextPlane::new(maps, room, to_doc);
        Some(EditableTextItem { story, frame, result, placement, to_doc, plane })
    }

    pub(super) fn pair_kern_direction_sign(writing: WritingMode, is_rtl: bool, to: TextMove) -> Option<f64> {
        match writing {
            WritingMode::HorizontalTb => match to {
                TextMove::Right => Some(if is_rtl { -1.0 } else { 1.0 }),
                TextMove::Left => Some(if is_rtl { 1.0 } else { -1.0 }),
                TextMove::Up | TextMove::Down | TextMove::Start | TextMove::End => None,
            },
            WritingMode::VerticalRl | WritingMode::VerticalLr => match to {
                TextMove::Down => Some(1.0),
                TextMove::Up => Some(-1.0),
                TextMove::Left | TextMove::Right | TextMove::Start | TextMove::End => None,
            },
        }
    }
}
