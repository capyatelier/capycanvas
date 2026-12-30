use super::*;
use super::transform_frame::{Frame, FrameHandle, FrameTurn, about, translation};
use layer_core::authored::{
    Affine64,
    text::{
        CharStyle, Frame as TextFrame, Length, PivotAnchor, SpanBody, Story, TextRange, TextResult,
        TextState, TreatmentPivot, TreatmentSpan, TreatmentTransform, TreatmentUnit, WritingMode,
        canon_f64,
    },
    vector::{ItemId, Paint, Record, TextPlane},
};
use layer_text::{
    analyze::story_grapheme_ranges,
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

fn decompose_treatment_linear(m: Affine64, prev: TreatmentTransform) -> Option<TreatmentTransform> {
    let [r11, r21, r12, r22, _, _] = m.0;
    if !m.0.iter().all(|v| v.is_finite()) { return None; }
    let col0 = r11.hypot(r21);
    if col0 <= 1e-9 { return None; }
    let si_sign = if prev.scale_inline < 0.0 { -1.0 } else { 1.0 };
    let scale_inline = si_sign * col0;
    let turn = (r21 * si_sign).atan2(r11 * si_sign);
    let (sin_t, cos_t) = turn.sin_cos();
    let a12 = cos_t * r12 + sin_t * r22;
    let scale_descent = -sin_t * r12 + cos_t * r22;
    if scale_descent.abs() <= 1e-9 { return None; }
    let shear = a12 / scale_descent;
    if !scale_inline.is_finite() || !scale_descent.is_finite() || !shear.is_finite() || !turn.is_finite() {
        return None;
    }
    Some(TreatmentTransform {
        scale_inline: canon_f64(scale_inline),
        scale_descent: canon_f64(scale_descent),
        shear: canon_f64(shear),
        turn: canon_f64(turn),
    })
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
}

impl LetterGeometry {
    pub(super) fn new(story: &Story, result: &TextResult) -> Self {
        let all_cells = letter_cells(story, result);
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
        Self { all_cells, units }
    }

    fn units_in(&self, range: TextRange) -> Vec<&LetterUnit> {
        self.units.iter().filter(|unit| !unit.is_whitespace && overlap(unit.range, range)).collect()
    }

    fn cells_in(&self, range: TextRange) -> Vec<&CellBox> {
        let (start, end) = (range.start as usize, end_of(range) as usize);
        self.all_cells.iter().filter(|cell| cell.story_start < end && cell.story_end > start).collect()
    }

    pub(super) fn whole_letters(&self, highlighted: TextRange) -> Option<TextRange> {
        let units = self.units_in(highlighted);
        let (first, last) = (units.first()?, units.last()?);
        Some(TextRange::new(first.range.start, end_of(last.range) - first.range.start))
    }

    pub(super) fn letter_at(&self, plane: &TextPlane, point: [f64; 2], reach: f64) -> Option<TextRange> {
        hit_unit(self, plane, point, reach).map(|unit| self.units[unit].range)
    }

    pub(super) fn quads<'a>(&'a self, plane: &'a TextPlane) -> impl Iterator<Item = [[f64; 2]; 4]> + 'a {
        self.units.iter().filter(|unit| !unit.is_whitespace).flat_map(move |unit| unit_doc_quads(unit, plane))
    }
}

pub(super) fn end_of(range: TextRange) -> u64 { range.start + range.len }
pub(super) fn overlap(a: TextRange, b: TextRange) -> bool { a.start < end_of(b) && b.start < end_of(a) }

#[derive(Clone)]
struct LetterEntry {
    range: TextRange,
    basis: LocalBasis,
    em_size: f64,
    pivot_frame: [f64; 2],
    pre_pivot_old: [f64; 2],
    doc_pivot_old: [f64; 2],
    last_pre_pivot: [f64; 2],
    own_transform: TreatmentTransform,
    outer_affine: Affine64,
    outer_inv: Affine64,
    cell_corners_frame: Vec<[f64; 2]>,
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

fn own_treatment_to_center(
    tr: &TreatmentSpan,
    first: &CellBox,
    pivot_frame: [f64; 2],
) -> (TreatmentTransform, [f64; 2], Affine64) {
    let anchor = tr.pivot.map_or(PivotAnchor::BaselineStart, |p| p.anchor);
    let tr_pivot = match anchor {
        PivotAnchor::BaselineStart => first.basis.origin,
        PivotAnchor::Center => pivot_frame,
    };
    let own_m = treatment_frame_affine(tr, first.basis, tr_pivot, first.base_size);
    let moved_center = own_m.map(pivot_frame);
    let d_local = first.basis.matrix_frame_to_local().map_vector([
        moved_center[0] - pivot_frame[0],
        moved_center[1] - pivot_frame[1],
    ]);
    let em = first.base_size.max(1e-6);
    let offset_em = [canon_f64(d_local[0] / em), canon_f64(d_local[1] / em)];
    let transform = tr.transform.unwrap_or(TreatmentTransform {
        scale_inline: 1.0,
        scale_descent: 1.0,
        shear: 0.0,
        turn: 0.0,
    });
    (transform, offset_em, own_m)
}

fn outer_treatment_affine(story: &Story, picked: TextRange, first: &CellBox, all_cells: &[CellBox]) -> Affine64 {
    let a = picked.start as usize;
    let b = a + picked.len as usize;
    let mut enclosing = Vec::new();
    for (idx, sp) in story.spans.iter().enumerate() {
        let SpanBody::Treatment(tr) = &sp.body else { continue };
        let s = sp.range.start as usize;
        let e = s + sp.range.len as usize;
        if s <= a && e >= b && (s, e) != (a, b) && tr.unit != Some(TreatmentUnit::EachLetter) {
            enclosing.push(idx);
        }
    }
    if enclosing.is_empty() {
        return Affine64::default();
    }
    resolve_treatment_stack_transform(story, &enclosing, first, all_cells).0
}

pub(super) fn picked_frame(story: &Story, letters: &LetterGeometry, picked: TextRange, plane: &TextPlane) -> Option<Frame> {
    let units = letters.units_in(picked);
    if !plane.is_flat() && units.len() > 1 {
        let [x0, y0, x1, y1] = units_doc_bounds(&units, plane)?;
        return Some(Frame {
            unit: Affine64([(x1 - x0).max(1e-3), 0.0, 0.0, (y1 - y0).max(1e-3), x0, y0]),
            pivot: [0.5 * (x0 + x1), 0.5 * (y0 + y1)],
            corners: None,
        });
    }
    let cells = letters.cells_in(picked);
    let first = *cells.first()?;
    let bounds = union_frame_bounds(cells.iter().copied())?;
    let own_tr = story.treatment_at(picked).cloned().unwrap_or_default();
    let (_, _, own_m) = own_treatment_to_center(&own_tr, first, [0.5 * (bounds[0] + bounds[2]), 0.5 * (bounds[1] + bounds[3])]);
    let drawn = outer_treatment_affine(story, picked, first, &letters.all_cells).compose(own_m).canonical();

    let [x, y] = first.basis.inline_dir;
    let one_direction = cells.iter().all(|cell| (cell.basis.inline_dir[0] * x + cell.basis.inline_dir[1] * y) > 1.0 - 1e-6);
    let across = match (one_direction, story.writing.unwrap_or(WritingMode::HorizontalTb)) {
        (false, _) => [1.0, 0.0],
        (true, WritingMode::HorizontalTb) => [x, y],
        (true, WritingMode::VerticalRl | WritingMode::VerticalLr) => [y, -x],
    };
    let axes = LocalBasis::from_tangent(first.basis.origin, across);
    let to_axes = axes.matrix_frame_to_local().compose(drawn.inverse()?);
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

fn letter_entries(story: &Story, letters: &LetterGeometry, picked: TextRange, plane: &TextPlane) -> Option<Vec<LetterEntry>> {
    let ranges = if plane.is_flat() { vec![picked] } else { letters.units_in(picked).into_iter().map(|unit| unit.range).collect() };
    ranges.into_iter().map(|range| {
        let cells = letters.cells_in(range);
        let first = *cells.first()?;
        let bounds = union_frame_bounds(cells.iter().copied())?;
        let pivot_frame = [0.5 * (bounds[0] + bounds[2]), 0.5 * (bounds[1] + bounds[3])];
        let own_tr = story.treatment_at(range).cloned().unwrap_or_default();
        let (own_transform, _, own_m) = own_treatment_to_center(&own_tr, first, pivot_frame);
        let outer_affine = outer_treatment_affine(story, range, first, &letters.all_cells);
        let pre_pivot_old = outer_affine.compose(own_m).map(pivot_frame);
        Some(LetterEntry {
            range,
            basis: first.basis,
            em_size: first.base_size.max(1e-6),
            pivot_frame,
            pre_pivot_old,
            doc_pivot_old: plane.map(pre_pivot_old)?,
            last_pre_pivot: pre_pivot_old,
            own_transform,
            outer_affine,
            outer_inv: outer_affine.inverse()?,
            cell_corners_frame: cells.iter().flat_map(|cell| cell.corners_frame()).collect(),
        })
    }).collect()
}

fn apply_entries_with_delta(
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
    let mut next_story = base_story.clone();
    let mut new_pivots = Vec::with_capacity(entries.len());

    for entry in entries {
        let q_new = delta_doc.map(entry.doc_pivot_old);
        let p_new = plane.unmap_near(q_new, entry.last_pre_pivot)?;
        let j_old = plane.derivative(entry.pre_pivot_old)?;
        let j_new = plane.derivative(p_new)?;
        if affine_det(j_new) * affine_det(j_old) <= 0.0 {
            return None;
        }
        let b = linear_only(entry.basis.matrix_local_to_frame());
        let b_inv = linear_only(entry.basis.matrix_frame_to_local());
        let next_transform = if pure_translate && j_new == j_old {
            entry.own_transform
        } else {
            let j_new_inv = j_new.inverse()?;
            let o = linear_only(entry.outer_affine);
            let o_inv = linear_only(entry.outer_inv);
            let l_old = linear_of_treatment(entry.own_transform);
            let l_new = b_inv
                .compose(o_inv)
                .compose(j_new_inv)
                .compose(h_doc)
                .compose(j_old)
                .compose(o)
                .compose(b)
                .compose(l_old);
            decompose_treatment_linear(l_new, entry.own_transform)?
        };

        let own_target_frame = entry.outer_inv.map(p_new);
        let d_local = b_inv.map_vector([
            own_target_frame[0] - entry.pivot_frame[0],
            own_target_frame[1] - entry.pivot_frame[1],
        ]);
        let next_offset = [
            Length::em(canon_f64(d_local[0] / entry.em_size)),
            Length::em(canon_f64(d_local[1] / entry.em_size)),
        ];

        let tr_span = TreatmentSpan {
            pivot: Some(center_pivot()),
            offset: Some(next_offset),
            transform: Some(next_transform),
            ..TreatmentSpan::default()
        };
        let total_m = entry
            .outer_affine
            .compose(treatment_frame_affine(&tr_span, entry.basis, entry.pivot_frame, entry.em_size));
        let mut pre_bounds = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for &c in &entry.cell_corners_frame {
            let p = total_m.map(c);
            pre_bounds = [
                pre_bounds[0].min(p[0]),
                pre_bounds[1].min(p[1]),
                pre_bounds[2].max(p[0]),
                pre_bounds[3].max(p[1]),
            ];
        }
        if !plane.one_to_one(pre_bounds) {
            return None;
        }

        next_story = next_story
            .upsert_treatment(entry.range, |tr| {
                tr.pivot = Some(center_pivot());
                tr.offset = Some(next_offset);
                tr.transform = Some(next_transform);
            })
            .ok()?;
        new_pivots.push(p_new);
    }

    Some((next_story, new_pivots))
}

pub(super) struct LetterDrag {
    story: Arc<Story>,
    plane: TextPlane,
    entries: Vec<LetterEntry>,
    held: LetterBox,
    pub(super) shown: LetterBox,
    pub(super) handle: FrameHandle,
    press: [f64; 2],
}

impl LetterDrag {
    pub(super) fn new(story: &Arc<Story>, letters: &LetterGeometry, picked: TextRange, (plane, held): (TextPlane, LetterBox), (handle, press): (FrameHandle, [f64; 2])) -> Option<Self> {
        let entries = letter_entries(story, letters, picked, &plane)?;
        Some(Self { story: story.clone(), plane, entries, held, shown: held, handle, press })
    }

    pub(super) fn story(&self) -> &Arc<Story> { &self.story }

    pub(super) fn to(&mut self, point: [f64; 2], modifiers: Modifiers, unit: f64) -> Option<Story> {
        let delta = match self.handle {
            FrameHandle::Rotate => self.held.letters.delta(FrameHandle::Rotate, self.press, point, modifiers, false, FrameTurn { start: self.turned(), unit })?,
            FrameHandle::Scale(handle) => self.scaled(handle, point, modifiers)?,
            FrameHandle::Move | FrameHandle::Pivot => translation([point[0] - self.press[0], point[1] - self.press[1]]),
        };
        let (story, pivots) = apply_entries_with_delta(&self.entries, &self.plane, &self.story, delta)?;
        self.shown = LetterBox { letters: self.held.letters.moved(delta), ..self.held };
        for (entry, pivot) in self.entries.iter_mut().zip(pivots) { entry.last_pre_pivot = pivot; }
        Some(story)
    }

    fn turned(&self) -> f64 {
        let [entry] = self.entries.as_slice() else { return 0.0 };
        let drawn = self.plane.derivative(entry.pre_pivot_old).unwrap_or_default().compose(entry.outer_affine).compose(entry.basis.matrix_local_to_frame());
        entry.own_transform.turn * affine_det(drawn).signum()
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

pub(super) fn letter_adjustment(story: &Story, letters: &LetterGeometry, picked: TextRange) -> Option<LetterAdjustment> {
    let cells = letters.cells_in(picked);
    let first = *cells.first()?;
    let bounds = union_frame_bounds(cells.iter().copied())?;
    let own = story.treatment_at(picked).cloned().unwrap_or_default();
    let (transform, offset_em, _) = own_treatment_to_center(&own, first, [0.5 * (bounds[0] + bounds[2]), 0.5 * (bounds[1] + bounds[3])]);
    Some(LetterAdjustment { offset_em, transform, resettable: story.has_treatment_in(picked) })
}

pub(super) fn adjust_letters(story: &Story, letters: &LetterGeometry, picked: TextRange, change: impl FnOnce(&mut LetterAdjustment)) -> Option<Story> {
    let mut adjusted = letter_adjustment(story, letters, picked)?;
    change(&mut adjusted);
    story.upsert_treatment(picked, |tr| {
        tr.pivot = Some(center_pivot());
        tr.offset = Some(adjusted.offset_em.map(|em| Length::em(canon_f64(em))));
        tr.transform = Some(adjusted.transform);
    }).ok()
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
