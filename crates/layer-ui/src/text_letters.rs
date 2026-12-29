use super::*;
use super::text_layout_queue::TextEditMode;
use super::text_letter_properties::TextPropertySnapshot;
use super::transform_frame::{Frame, FrameHandle, about, translation};
use layer_core::authored::{
    Affine64,
    text::{
        CharStyle, Frame as TextFrame, Length, PivotAnchor, SpanBody, Story, TextRange, TextResult,
        TextState, TreatmentPivot, TreatmentSpan, TreatmentTransform, TreatmentUnit, WritingMode,
        canon_f64,
    },
    vector::{Cap, ItemId, Join, Paint, Record, TextPlane},
};
use layer_core::Point;
use layer_render::CursorSegment;
use layer_text::{
    analyze::story_grapheme_ranges,
    metrics::resolve_length,
    treat::{
        CellBox, LocalBasis, enclosing_treatments_for_byte, resolve_treatment_stack_transform,
        treatment_frame_affine, union_frame_bounds,
    },
};
use std::collections::BTreeSet;
use std::sync::Arc;

const MIN_LETTER_SCALE: f64 = 0.05;
const MAX_LETTER_SCALE: f64 = 20.0;
const KEY_NUDGE_EM: f64 = 0.02;
const KEY_NUDGE_BIG_EM: f64 = 0.1;
const OUTSIDE_EXIT_MULTIPLIER: f64 = 2.0;
const BOX_CORNERS: [[f64; 2]; 4] = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LetterBarAction {
    SendBack,
    BringForward,
    Reset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LettersBarKey {
    pub(super) layer: OccurrenceHandle,
    pub(super) item: ItemId,
    pub(super) picked: Option<TextRange>,
    pub(super) has_treatment: bool,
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

struct LetterState {
    target: LetterTarget,
    item: EditableTextItem,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LetterTarget {
    layer: OccurrenceHandle,
    item: ItemId,
    picked: Option<TextRange>,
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

pub(super) struct PickedFrameInfo {
    pub(super) frame: Frame,
    pub(super) em_size: f64,
}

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

struct DragBaseline {
    layer: OccurrenceHandle,
    item: ItemId,
    original_story: Arc<Story>,
    text_frame: Arc<TextFrame>,
    item_placement: Affine64,
    plane: TextPlane,
    entries: Vec<LetterEntry>,
    frame: Frame,
    live_frame: Frame,
    press: [f64; 2],
    moved: bool,
}

enum LetterGesture {
    Move(Box<DragBaseline>),
    Transform {
        base: Box<DragBaseline>,
        handle: FrameHandle,
    },
    Pick {
        start: [f64; 2],
        current: [f64; 2],
        start_unit: Option<usize>,
        dragged: bool,
        shift: bool,
        reach: f64,
    },
}

#[derive(Default)]
pub(super) struct TextLetters {
    target: Option<LetterTarget>,
    gesture: Option<LetterGesture>,
    pub(super) shown_properties: Option<TextPropertySnapshot>,
    color_scrub_active: bool,
    color_scrub_last: Option<layer_core::color::RgbColor>,
    size_scrub_id: Option<u64>,
    size_scrub_value: Option<f32>,
}

impl TextLetters {
    pub(super) fn open(&self) -> bool { self.target.is_some() }
    pub(super) fn gesturing(&self) -> bool { self.gesture.is_some() }
    pub(super) fn working_on_object(&self) -> bool {
        matches!(&self.gesture, Some(LetterGesture::Transform { .. })) || matches!(&self.gesture, Some(LetterGesture::Move(b)) if b.moved)
    }
    pub(super) fn dragging(&self) -> bool {
        matches!(self.gesture, Some(LetterGesture::Move(_) | LetterGesture::Transform { .. }))
    }
    pub(super) fn picked(&self) -> Option<TextRange> { self.target.as_ref()?.picked }
    pub(super) fn target_ids(&self) -> Option<(OccurrenceHandle, ItemId)> {
        let t = self.target.as_ref()?;
        Some((t.layer, t.item))
    }
    pub(super) fn color_scrub_active(&self) -> bool { self.color_scrub_active }
    pub(super) fn size_scrub_active(&self) -> bool { self.size_scrub_id.is_some() }
    pub(super) fn size_scrub_matches(&self, gesture_id: u64) -> bool { self.size_scrub_id == Some(gesture_id) }
}

pub(super) fn center_pivot() -> TreatmentPivot {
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

pub(super) fn build_letter_geometry(story: &Story, result: &TextResult) -> LetterGeometry {
    let mut all_cells = Vec::new();
    for cl in result.clusters.iter() {
        if cl.source.aux.is_some() || cl.source.base.len == 0 {
            continue;
        }
        let Some(frag) = result.fragments.get(cl.fragment as usize) else { continue };
        let s = cl.source.base.start as usize;
        let e = s.saturating_add(cl.source.base.len as usize);
        if e > story.text.len() || !story.text.is_char_boundary(s) || !story.text.is_char_boundary(e) {
            continue;
        }
        let inline_len = cl.advance[0].hypot(cl.advance[1]);
        let tan = if inline_len > 1e-9 {
            [cl.advance[0] / inline_len, cl.advance[1] / inline_len]
        } else {
            frag.tangent
        };
        let base_size = char_style_at(story, s).size.unwrap_or(16.0);
        all_cells.push(CellBox {
            story_start: s,
            story_end: e,
            base_size,
            basis: LocalBasis::from_tangent(cl.origin, tan),
            inline_len,
            ascent: frag.ascent,
            descent: frag.descent,
        });
    }

    let atomic = atomic_story_ranges(story, Some(result));
    let mut units = Vec::with_capacity(atomic.len());
    for (u_start, u_end) in atomic {
        let mut quads = Vec::new();
        let mut unit_order = 0i64;
        for cell in &all_cells {
            if cell.story_start < u_end && cell.story_end > u_start {
                let chain = enclosing_treatments_for_byte(story, cell.story_start);
                let (treat_m, _hidden, order) =
                    resolve_treatment_stack_transform(story, &chain, cell, &all_cells);
                unit_order = order;
                quads.push(cell.corners_frame().map(|p| treat_m.map(p)));
            }
        }
        if quads.is_empty() { continue; }
        let is_whitespace = story.text[u_start..u_end].chars().all(char::is_whitespace);
        units.push(LetterUnit {
            range: TextRange::new(u_start as u64, (u_end - u_start) as u64),
            is_whitespace,
            order: unit_order,
            treated_quads: quads,
        });
    }
    LetterGeometry { all_cells, units }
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

fn rect_intersects_rect(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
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

pub(super) fn compute_picked_frame(
    story: &Story,
    geom: &LetterGeometry,
    picked: TextRange,
    plane: &TextPlane,
) -> Option<PickedFrameInfo> {
    let a = picked.start as usize;
    let b = a.saturating_add(picked.len as usize);
    let matching: Vec<&CellBox> = geom.all_cells.iter().filter(|c| c.story_start < b && c.story_end > a).collect();
    let first = *matching.first()?;
    let frame_bounds = union_frame_bounds(matching.iter().copied())?;
    let pivot_frame = [0.5 * (frame_bounds[0] + frame_bounds[2]), 0.5 * (frame_bounds[1] + frame_bounds[3])];

    let picked_units: Vec<&LetterUnit> = geom
        .units
        .iter()
        .filter(|u| !u.is_whitespace && (u.range.start as usize) < b && ((u.range.start + u.range.len) as usize) > a)
        .collect();
    let frame = if !plane.is_flat()
        && picked_units.len() > 1
        && let Some(db) = units_doc_bounds(&picked_units, plane)
    {
        Frame {
            unit: Affine64([(db[2] - db[0]).max(1e-3), 0.0, 0.0, (db[3] - db[1]).max(1e-3), db[0], db[1]]),
            pivot: [0.5 * (db[0] + db[2]), 0.5 * (db[1] + db[3])],
            corners: None,
        }
    } else {
        let to_local = first.basis.matrix_frame_to_local();
        let (mut u0, mut v0, mut u1, mut v1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for cell in &matching {
            for corner in cell.corners_frame() {
                let loc = to_local.map(corner);
                (u0, v0, u1, v1) = (u0.min(loc[0]), v0.min(loc[1]), u1.max(loc[0]), v1.max(loc[1]));
            }
        }
        let own_tr = story.treatment_at(picked).cloned().unwrap_or_default();
        let (_, _, own_m) = own_treatment_to_center(&own_tr, first, pivot_frame);
        let outer_affine = outer_treatment_affine(story, picked, first, &geom.all_cells);
        let total_m = outer_affine.compose(own_m).canonical();
        let pre_pivot = total_m.map(pivot_frame);
        let q = plane.map(pre_pivot)?;
        let j = plane.derivative(pre_pivot)?;
        let [a0, b0, c0, d0, _, _] = j.0;
        let local_aff = Affine64([
            a0,
            b0,
            c0,
            d0,
            q[0] - a0 * pre_pivot[0] - c0 * pre_pivot[1],
            q[1] - b0 * pre_pivot[0] - d0 * pre_pivot[1],
        ]);
        let box_to_frame = first
            .basis
            .matrix_local_to_frame()
            .compose(Affine64([(u1 - u0).max(1e-3), 0.0, 0.0, (v1 - v0).max(1e-3), u0, v0]));
        let drawn = BOX_CORNERS.map(|corner| plane.map(total_m.compose(box_to_frame).map(corner)));
        let corners = if let [Some(a), Some(b), Some(c), Some(d)] = drawn { Some([a, b, c, d]) } else { None };
        Frame {
            unit: local_aff.compose(total_m).compose(box_to_frame),
            pivot: q,
            corners: corners.filter(|_| !plane.is_flat()),
        }
    };
    Some(PickedFrameInfo { frame, em_size: first.base_size.max(1e-6) })
}

fn build_letter_entries(
    story: &Story,
    geom: &LetterGeometry,
    picked: TextRange,
    plane: &TextPlane,
) -> Option<Vec<LetterEntry>> {
    let a = picked.start as usize;
    let b = a.saturating_add(picked.len as usize);
    let ranges: Vec<TextRange> = if plane.is_flat() {
        vec![picked]
    } else {
        let per_unit: Vec<TextRange> = geom
            .units
            .iter()
            .filter(|u| !u.is_whitespace && (u.range.start as usize) < b && ((u.range.start + u.range.len) as usize) > a)
            .map(|u| u.range)
            .collect();
        if per_unit.is_empty() { vec![picked] } else { per_unit }
    };

    let mut entries = Vec::with_capacity(ranges.len());
    for range in ranges {
        let ra = range.start as usize;
        let rb = ra.saturating_add(range.len as usize);
        let matching: Vec<&CellBox> = geom.all_cells.iter().filter(|c| c.story_start < rb && c.story_end > ra).collect();
        let first = *matching.first()?;
        let bounds = union_frame_bounds(matching.iter().copied())?;
        let pivot_frame = [0.5 * (bounds[0] + bounds[2]), 0.5 * (bounds[1] + bounds[3])];
        let own_tr = story.treatment_at(range).cloned().unwrap_or_default();
        let (own_transform, _, own_m) = own_treatment_to_center(&own_tr, first, pivot_frame);
        let outer_affine = outer_treatment_affine(story, range, first, &geom.all_cells);
        let outer_inv = outer_affine.inverse()?;
        let pre_pivot_old = outer_affine.compose(own_m).map(pivot_frame);
        let doc_pivot_old = plane.map(pre_pivot_old)?;
        let cell_corners_frame = matching.iter().flat_map(|c| c.corners_frame()).collect();
        entries.push(LetterEntry {
            range,
            basis: first.basis,
            em_size: first.base_size.max(1e-6),
            pivot_frame,
            pre_pivot_old,
            doc_pivot_old,
            last_pre_pivot: pre_pivot_old,
            own_transform,
            outer_affine,
            outer_inv,
            cell_corners_frame,
        });
    }
    Some(entries)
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

pub(super) fn treatment_offset_em(story: &Story, geom: &LetterGeometry, picked: TextRange) -> ([f64; 2], TreatmentTransform, i64) {
    let Some(tr) = story.treatment_at(picked) else {
        return ([0.0, 0.0], TreatmentTransform { scale_inline: 1.0, scale_descent: 1.0, shear: 0.0, turn: 0.0 }, 0);
    };
    let a = picked.start as usize;
    let b = a.saturating_add(picked.len as usize);
    let matching: Vec<&CellBox> = geom.all_cells.iter().filter(|c| c.story_start < b && c.story_end > a).collect();
    if let Some(&first) = matching.first()
        && let Some(bounds) = union_frame_bounds(matching.iter().copied())
    {
        let pivot_frame = [0.5 * (bounds[0] + bounds[2]), 0.5 * (bounds[1] + bounds[3])];
        let (transform, offset_em, _) = own_treatment_to_center(tr, first, pivot_frame);
        return (offset_em, transform, tr.order.unwrap_or(0));
    }
    let em = char_style_at(story, a).size.unwrap_or(16.0).max(1e-6);
    let offset_em = tr.offset.map_or([0.0, 0.0], |[a, b]| [resolve_length(a, em) / em, resolve_length(b, em) / em]);
    let transform = tr.transform.unwrap_or(TreatmentTransform { scale_inline: 1.0, scale_descent: 1.0, shear: 0.0, turn: 0.0 });
    (offset_em, transform, tr.order.unwrap_or(0))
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

fn extend_pick(old: Option<TextRange>, add: TextRange, shift: bool) -> TextRange {
    if shift && let Some(old) = old {
        let s = old.start.min(add.start);
        let e = (old.start + old.len).max(add.start + add.len);
        TextRange::new(s, e - s)
    } else {
        add
    }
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

    pub(super) fn adjust_letters_enabled(&self) -> bool {
        if self.require_document_idle().is_err() { return false; }
        if self.letters.open() { return true; }
        if self.typing.open() { return true; }
        let Some((layer, item)) = self.selected_text() else { return false };
        !self.engine.document().is_locked(layer) && self.editable_text_with_transforms(layer, item).is_some()
    }

    pub(super) fn adjust_letters_disabled_reason(&self) -> Option<Arc<str>> {
        if self.adjust_letters_enabled() || self.require_document_idle().is_err() { return None; }
        let l = self.localization();
        if let Some((layer, _)) = self.selected_text() && self.engine.document().is_locked(layer) {
            return Some(l.text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED));
        }
        Some(l.text(MessageId::COMMANDS_SELECT_TEXT_TO_ADJUST_LETTERS))
    }

    pub(super) fn enter_adjust_letters(&mut self) -> Result<(), String> {
        if self.typing.open() {
            self.leave_text()?;
        }
        if self.letters.open() { return Ok(()); }
        let (layer, item) = self.selected_text().ok_or_else(|| {
            self.localization().text(MessageId::COMMANDS_SELECT_TEXT_TO_ADJUST_LETTERS).to_string()
        })?;
        if self.engine.document().is_locked(layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        if self.editable_text_with_transforms(layer, item).is_none() {
            return Err(self.localization().text(MessageId::COMMANDS_SELECT_TEXT_TO_ADJUST_LETTERS).to_string());
        }
        if self.layer_interaction.tool != LayerCanvasTool::Move {
            self.object_tool(LayerCanvasTool::Move)?;
        }
        self.select_vector_items(layer, BTreeSet::from([item]))?;
        self.letters.target = Some(LetterTarget { layer, item, picked: None });
        self.letters.gesture = None;
        self.preload_text_fonts(layer, &[item]);
        self.layer_interaction.changed = true;
        self.refresh_tools();
        self.refresh_commands();
        Ok(())
    }

    pub(super) fn leave_letters(&mut self) -> Result<(), String> {
        let _ = self.commit_letter_color_scrub();
        let _ = self.commit_letter_size_scrub();
        self.cancel_letter_gesture();
        self.settle_pending_text_edit()?;
        let Some(target) = self.letters.target.take() else { return Ok(()) };
        self.layer_interaction.changed = true;
        if self.engine.document().scene().vector_layer(target.layer).and_then(|o| o.find(target.item)).is_some() {
            let _ = self.select_vector_items(target.layer, BTreeSet::from([target.item]));
        }
        self.refresh_tools();
        self.refresh_commands();
        Ok(())
    }

    fn current_letter_state(&self) -> Option<LetterState> {
        let target = self.letters.target.as_ref()?;
        let item = self.editable_text_with_transforms(target.layer, target.item)?;
        let picked = target.picked.filter(|r| {
            let end = (r.start + r.len) as usize;
            !r.is_empty()
                && end <= item.story.text.len()
                && item.story.text.is_char_boundary(r.start as usize)
                && item.story.text.is_char_boundary(end)
        });
        Some(LetterState { target: LetterTarget { picked, ..*target }, item })
    }

    pub(super) fn letters_bar_key(&self) -> Option<LettersBarKey> {
        let state = self.current_letter_state()?;
        let has_treatment = state.target.picked.is_some_and(|r| state.item.story.has_treatment_in(r));
        Some(LettersBarKey {
            layer: state.target.layer,
            item: state.target.item,
            picked: state.target.picked,
            has_treatment,
        })
    }

    pub(super) fn letters_bar_item_enabled(&self, kind: LetterBarAction) -> bool {
        let Some(state) = self.current_letter_state() else { return false };
        if self.engine.document().is_locked(state.target.layer) { return false; }
        let Some(picked) = state.target.picked else { return false };
        match kind {
            LetterBarAction::SendBack | LetterBarAction::BringForward => true,
            LetterBarAction::Reset => state.item.story.has_treatment_in(picked),
        }
    }

    pub(super) fn letters_bar_bounds(&self) -> Option<[f32; 4]> {
        let state = self.current_letter_state()?;
        let mut bounds = self.selected_vector_bounds();
        if let Some(picked) = state.target.picked {
            let geom = build_letter_geometry(&state.item.story, &state.item.result);
            if let Some(info) = compute_picked_frame(&state.item.story, &geom, picked, &state.item.plane) {
                for corner in BOX_CORNERS {
                    let p = info.frame.at(corner);
                    bounds = Some(match bounds {
                        Some([x0, y0, x1, y1]) => [x0.min(p[0] as f32), y0.min(p[1] as f32), x1.max(p[0] as f32), y1.max(p[1] as f32)],
                        None => [p[0] as f32, p[1] as f32, p[0] as f32, p[1] as f32],
                    });
                }
            }
        }
        bounds
    }

    pub(super) fn letters_hit_frame(&self) -> Option<(Frame, f64)> {
        if let Some(LetterGesture::Move(base) | LetterGesture::Transform { base, .. }) = &self.letters.gesture {
            return Some((base.live_frame, f64::from(self.ruler_reach())));
        }
        let state = self.current_letter_state()?;
        let picked = state.target.picked?;
        let geom = build_letter_geometry(&state.item.story, &state.item.result);
        let info = compute_picked_frame(&state.item.story, &geom, picked, &state.item.plane)?;
        Some((info.frame, f64::from(self.ruler_reach())))
    }

    pub(super) fn letter_settings(&self) -> Vec<ToolSetting> {
        let value = self.picked_letter_size().unwrap_or_else(|| self.default_text_size() as f32);
        let label = MessageId::TEXT_SIZE;
        vec![ToolSetting {
            preview: false,
            id: "size",
            label: self.localization().text(label),
            label_id: label,
            group_id: "",
            group: Arc::from(""),
            numeric: NumericControl { soft_max: 400., ..NumericControl::outline_width() },
            value,
            details: Default::default(),
        }]
    }

    pub(super) fn picked_letter_size(&self) -> Option<f32> {
        if let Some(size) = self.letters.size_scrub_value {
            return Some(size);
        }
        let state = self.current_letter_state()?;
        let at = state.target.picked.map_or(0, |r| r.start as usize);
        Some(char_style_at(&state.item.story, at).size.unwrap_or(16.0) as f32)
    }

    pub(super) fn step_picked_letter_order(&mut self, delta: i64) -> Result<(), String> {
        let Some(state) = self.current_letter_state() else { return Ok(()) };
        if self.engine.document().is_locked(state.target.layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let Some(picked) = state.target.picked else { return Ok(()) };
        let Ok(next) = state.item.story.upsert_treatment(picked, |tr| {
            let cur = tr.order.unwrap_or(0);
            tr.order = Some(cur.saturating_add(delta));
        }) else {
            return Ok(());
        };
        let _ = self.queue_text_edit(
            (state.target.layer, state.target.item),
            next,
            state.item.frame,
            state.item.placement,
            TextEditMode::Commit,
            false,
        )?;
        Ok(())
    }

    pub(super) fn reset_picked_letters(&mut self) -> Result<(), String> {
        let Some(state) = self.current_letter_state() else { return Ok(()) };
        if self.engine.document().is_locked(state.target.layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let Some(picked) = state.target.picked else { return Ok(()) };
        let Ok(next) = state.item.story.reset_treatment(picked) else { return Ok(()) };
        let _ = self.queue_text_edit(
            (state.target.layer, state.target.item),
            next,
            state.item.frame,
            state.item.placement,
            TextEditMode::Commit,
            false,
        )?;
        Ok(())
    }

    pub(super) fn set_picked_letter_size(&mut self, size: f32) -> Result<UiChange, String> {
        NumericControl { soft_max: 400., ..NumericControl::outline_width() }
            .validate(size, MessageId::TEXT_SIZE)
            .map_err(|reason| reason.message(&self.state.localization))?;
        let Some(state) = self.current_letter_state() else {
            return Ok(UiChange::default());
        };
        if self.engine.document().is_locked(state.target.layer) {
            return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
        }
        let Some(picked) = state.target.picked else { return Ok(UiChange::default()) };
        let (a, b) = (picked.start as usize, (picked.start + picked.len) as usize);
        let Ok(next) = state.item.story.restyle_chars(a, b, |c, _| c.size = Some(f64::from(size))) else {
            return Ok(UiChange::default());
        };
        let changed = self.queue_text_edit(
            (state.target.layer, state.target.item),
            next,
            state.item.frame,
            state.item.placement,
            TextEditMode::Commit,
            true,
        )?;
        Ok(self.changed(regions::BRUSH | if changed { regions::DOCUMENT | regions::COMMANDS | regions::CANVAS_BAR } else { 0 }, changed))
    }

    pub(super) fn edit_picked_letter_size(
        &mut self,
        value: Option<f32>,
        phase: Option<ContactPhase>,
        gesture_id: u64,
    ) -> Result<Option<(u32, bool)>, String> {
        if !self.letters.open() { return Ok(None); }
        let mut doc_changed = false;
        match phase {
            Some(ContactPhase::Down) => {
                self.cancel_letter_size_scrub();
                if let Some(state) = self.current_letter_state()
                    && state.target.picked.is_some()
                    && !self.engine.document().is_locked(state.target.layer)
                {
                    self.letters.size_scrub_id = Some(gesture_id);
                    self.letters.size_scrub_value = None;
                }
            }
            Some(ContactPhase::Cancel) => {
                let cancelled = if gesture_id == 0 || self.letters.size_scrub_id == Some(gesture_id) {
                    self.cancel_letter_size_scrub()
                } else {
                    false
                };
                return Ok(Some((regions::BRUSH | if cancelled { regions::DOCUMENT } else { 0 }, cancelled)));
            }
            Some(ContactPhase::Move | ContactPhase::Up)
                if gesture_id != 0
                    && self.letters.size_scrub_id.is_some_and(|id| id != 0 && id != gesture_id) =>
            {
                return Ok(Some((0, false)));
            }
            _ => {}
        }
        if let Some(size) = value {
            NumericControl { soft_max: 400., ..NumericControl::outline_width() }
                .validate(size, MessageId::TEXT_SIZE)
                .map_err(|reason| reason.message(&self.state.localization))?;
            if self.letters.size_scrub_id.is_some() {
                self.letters.size_scrub_value = Some(size);
                if let Some(state) = self.current_letter_state()
                    && let Some(picked) = state.target.picked
                {
                    let (a, b) = (picked.start as usize, (picked.start + picked.len) as usize);
                    if let Ok(next) = state.item.story.restyle_chars(a, b, |c, _| c.size = Some(f64::from(size))) {
                        let _ = self.queue_text_edit(
                            (state.target.layer, state.target.item),
                            next,
                            state.item.frame,
                            state.item.placement,
                            TextEditMode::Preview,
                            true,
                        )?;
                    }
                }
                if !self.quiet_preview_active() {
                    self.refresh_tools();
                }
            } else {
                let change = self.set_picked_letter_size(size)?;
                doc_changed |= (change.regions & regions::DOCUMENT) != 0;
            }
        }
        if phase == Some(ContactPhase::Up) {
            doc_changed |= self.commit_letter_size_scrub()?;
        }
        let wake = doc_changed || value.is_some();
        let brush = if self.quiet_preview_active() { 0 } else { regions::BRUSH };
        Ok(Some((brush | if doc_changed { regions::DOCUMENT | regions::COMMANDS | regions::CANVAS_BAR } else { 0 }, wake)))
    }

    pub(super) fn commit_letter_size_scrub(&mut self) -> Result<bool, String> {
        if self.letters.size_scrub_id.take().is_none() { return Ok(false); }
        self.letters.size_scrub_value = None;
        let committed = self.commit_pending_text_edit()?;
        self.refresh_tools();
        Ok(committed)
    }

    pub(super) fn cancel_letter_size_scrub(&mut self) -> bool {
        if self.letters.size_scrub_id.take().is_none() { return false; }
        self.letters.size_scrub_value = None;
        let _ = self.cancel_pending_text_edit();
        self.refresh_tools();
        true
    }

    pub(super) fn begin_letter_color_scrub(&mut self) {
        self.cancel_letter_color_scrub();
        let Some(state) = self.current_letter_state() else { return };
        if state.target.picked.is_none() || self.engine.document().is_locked(state.target.layer) { return; }
        self.letters.color_scrub_active = true;
        self.letters.color_scrub_last = None;
    }

    pub(super) fn commit_letter_color_scrub(&mut self) -> Result<bool, String> {
        if !self.letters.color_scrub_active { return Ok(false); }
        self.letters.color_scrub_active = false;
        self.letters.color_scrub_last = None;
        self.commit_pending_text_edit()
    }

    pub(super) fn cancel_letter_color_scrub(&mut self) -> bool {
        if !self.letters.color_scrub_active { return false; }
        self.letters.color_scrub_active = false;
        self.letters.color_scrub_last = None;
        self.cancel_pending_text_edit()
    }

    pub(super) fn recolor_picked_letters(&mut self) -> Result<bool, String> {
        let color = self.state.colors.foreground;
        let paint = Arc::new(self.vector_figure_style(FigurePaint::Fill, Cap::Butt, Join::Miter)?);
        let scrubbing = self.letters.color_scrub_active;
        if scrubbing {
            if self.letters.color_scrub_last == Some(color) { return Ok(false); }
            self.letters.color_scrub_last = Some(color);
        }
        let Some(state) = self.current_letter_state() else { return Ok(false) };
        if self.engine.document().is_locked(state.target.layer) { return Ok(false); }
        let Some(picked) = state.target.picked else { return Ok(false) };
        let (a, b) = (picked.start as usize, (picked.start + picked.len) as usize);
        let Ok(next) = state.item.story.restyle_chars(a, b, |c, _| c.paint = Some(paint.clone())) else {
            return Ok(false);
        };
        let mode = if scrubbing { TextEditMode::Preview } else { TextEditMode::Commit };
        self.queue_text_edit(
            (state.target.layer, state.target.item),
            next,
            state.item.frame,
            state.item.placement,
            mode,
            false,
        )
    }

    pub(super) fn cancel_letter_gesture(&mut self) -> bool {
        let Some(gesture) = self.letters.gesture.take() else { return false };
        match gesture {
            LetterGesture::Move(_) | LetterGesture::Transform { .. } => {
                self.cancel_pending_text_edit();
            }
            LetterGesture::Pick { .. } => {}
        }
        self.layer_interaction.changed = true;
        true
    }

    fn build_drag_baseline(
        &self,
        state: LetterState,
        geom: &LetterGeometry,
        info: PickedFrameInfo,
        press: [f64; 2],
    ) -> Option<DragBaseline> {
        let picked = state.target.picked?;
        let entries = build_letter_entries(&state.item.story, geom, picked, &state.item.plane)?;
        Some(DragBaseline {
            layer: state.target.layer,
            item: state.target.item,
            original_story: state.item.story,
            text_frame: state.item.frame,
            item_placement: state.item.placement,
            plane: state.item.plane,
            entries,
            frame: info.frame,
            live_frame: info.frame,
            press,
            moved: false,
        })
    }

    fn apply_drag_delta(&mut self, delta_doc: Affine64) -> Result<(), String> {
        let base = match self.letters.gesture.as_mut() {
            Some(LetterGesture::Move(base) | LetterGesture::Transform { base, .. }) => base,
            _ => return Ok(()),
        };
        let Some((next, new_pivots)) = apply_entries_with_delta(&base.entries, &base.plane, &base.original_story, delta_doc) else {
            return Ok(());
        };
        base.live_frame = base.frame.moved(delta_doc);
        for (entry, p) in base.entries.iter_mut().zip(new_pivots) {
            entry.last_pre_pivot = p;
        }
        let (layer, item, frame, placement) = (base.layer, base.item, base.text_frame.clone(), base.item_placement);
        let _ = self.queue_text_edit((layer, item), next, frame, placement, TextEditMode::Preview, false)?;
        Ok(())
    }

    fn preview_drag_move(&mut self, point: [f64; 2]) -> Result<(), String> {
        let Some(LetterGesture::Move(base)) = self.letters.gesture.as_ref() else { return Ok(()) };
        let delta = [point[0] - base.press[0], point[1] - base.press[1]];
        self.apply_drag_delta(translation(delta))
    }

    fn preview_drag_transform(&mut self, point: [f64; 2], modifiers: Modifiers) -> Result<(), String> {
        let Some(LetterGesture::Transform { base, handle }) = self.letters.gesture.as_ref() else { return Ok(()) };
        let delta_doc = match *handle {
            FrameHandle::Rotate => {
                let start = match base.entries.as_slice() {
                    [entry] => {
                        let j = base.plane.derivative(entry.pre_pivot_old).unwrap_or_default();
                        let m = j.compose(entry.outer_affine).compose(entry.basis.matrix_local_to_frame());
                        let sign = if affine_det(m) < 0.0 { -1.0 } else { 1.0 };
                        sign * entry.own_transform.turn
                    }
                    _ => 0.0,
                };
                let Some(delta) = base.frame.delta(FrameHandle::Rotate, base.press, point, modifiers, false, super::transform_frame::FrameTurn { start, unit: f64::from(self.ruler_unit()) }) else { return Ok(()) };
                delta
            }
            FrameHandle::Scale(h) => {
                let Some(inv) = base.frame.unit.inverse() else { return Ok(()) };
                let anchor = if modifiers.alt { inv.map(base.frame.pivot) } else { h.map(|v| 1.0 - v) };
                let (rest, straight) = (base.frame.at(h), base.frame.unit.map(h));
                let q = inv.map([point[0] + straight[0] - rest[0], point[1] + straight[1] - rest[1]]);
                let mut scale = [0, 1].map(|axis| {
                    let span = h[axis] - anchor[axis];
                    if h[axis] == 0.5 || span == 0.0 { 1.0 } else { (q[axis] - anchor[axis]) / span }
                });
                if modifiers.shift && h[0] != 0.5 && h[1] != 0.5 {
                    let factor = if (scale[0] - 1.0).abs() >= (scale[1] - 1.0).abs() { scale[0] } else { scale[1] };
                    scale = [factor; 2];
                }
                if scale.iter().any(|v| !v.is_finite()) { return Ok(()); }
                let sc = scale.map(|v| v.clamp(MIN_LETTER_SCALE, MAX_LETTER_SCALE));
                base.frame.unit.compose(about(anchor, [sc[0], 0.0, 0.0, sc[1]])).compose(inv)
            }
            FrameHandle::Move | FrameHandle::Pivot => return Ok(()),
        };
        self.apply_drag_delta(delta_doc)
    }

    fn sweep_picked_range(
        geom: &LetterGeometry,
        plane: &TextPlane,
        start_doc: [f64; 2],
        end_doc: [f64; 2],
        start_unit: Option<usize>,
        reach_doc: f64,
    ) -> Option<TextRange> {
        let end_unit = hit_unit(geom, plane, end_doc, reach_doc);
        let sweep_rect = [
            start_doc[0].min(end_doc[0]) - reach_doc * 0.25,
            start_doc[1].min(end_doc[1]) - reach_doc * 0.25,
            start_doc[0].max(end_doc[0]) + reach_doc * 0.25,
            start_doc[1].max(end_doc[1]) + reach_doc * 0.25,
        ];
        let mut min_start: Option<u64> = None;
        let mut max_end: Option<u64> = None;
        let mut include = |u: &LetterUnit| {
            let s = u.range.start;
            let e = s + u.range.len;
            min_start = Some(min_start.map_or(s, |cur| cur.min(s)));
            max_end = Some(max_end.map_or(e, |cur| cur.max(e)));
        };
        if let Some(i) = start_unit { include(&geom.units[i]); }
        if let Some(j) = end_unit { include(&geom.units[j]); }
        for unit in &geom.units {
            if unit.is_whitespace { continue; }
            let hits = unit_doc_quads(unit, plane)
                .iter()
                .any(|q| rect_intersects_rect(quad_bounds(q), sweep_rect));
            if hits { include(unit); }
        }
        match (min_start, max_end) {
            (Some(s), Some(e)) if e > s => Some(TextRange::new(s, e - s)),
            _ => None,
        }
    }

    fn finish_letter_gesture(&mut self) -> Result<(), String> {
        let Some(gesture) = self.letters.gesture.take() else { return Ok(()) };
        match gesture {
            LetterGesture::Move(base) | LetterGesture::Transform { base, .. } => {
                if base.moved {
                    let _ = self.commit_pending_text_edit()?;
                }
            }
            LetterGesture::Pick { start, current, start_unit, dragged, shift, reach } => {
                let Some(state) = self.current_letter_state() else {
                    return self.leave_letters();
                };
                let geom = build_letter_geometry(&state.item.story, &state.item.result);
                if dragged {
                    if let Some(swept) = Self::sweep_picked_range(&geom, &state.item.plane, start, current, start_unit, reach) {
                        let next_picked = extend_pick(state.target.picked, swept, shift);
                        if let Some(t) = self.letters.target.as_mut() {
                            t.picked = Some(next_picked);
                        }
                    }
                } else {
                    let clicked = hit_unit(&geom, &state.item.plane, current, reach).or(start_unit);
                    if let Some(idx) = clicked {
                        let next_picked = extend_pick(state.target.picked, geom.units[idx].range, shift);
                        if let Some(t) = self.letters.target.as_mut() {
                            t.picked = Some(next_picked);
                        }
                    } else {
                        let margin = reach * OUTSIDE_EXIT_MULTIPLIER;
                        let outside = self.letters_bar_bounds().is_none_or(|[x0, y0, x1, y1]| {
                            current[0] < f64::from(x0) - margin
                                || current[0] > f64::from(x1) + margin
                                || current[1] < f64::from(y0) - margin
                                || current[1] > f64::from(y1) + margin
                        });
                        if outside {
                            return self.leave_letters();
                        }
                        if let Some(t) = self.letters.target.as_mut() {
                            t.picked = None;
                        }
                    }
                }
                self.refresh_tools();
                self.refresh_document();
                self.refresh_commands();
            }
        }
        self.layer_interaction.changed = true;
        Ok(())
    }

    pub(super) fn text_letters_pen(&mut self, event: PenEvent, p: Point) -> Result<bool, String> {
        if !self.letters.open() { return Ok(false); }
        let point = [f64::from(p.x), f64::from(p.y)];
        match event.phase {
            PenPhase::Down => {
                self.cancel_letter_gesture();
                let Some(state) = self.current_letter_state() else {
                    self.leave_letters()?;
                    return Ok(true);
                };
                if self.engine.document().is_locked(state.target.layer) {
                    return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
                }
                let geom = build_letter_geometry(&state.item.story, &state.item.result);
                let handle_reach = f64::from(self.ruler_reach());
                let pick_reach = self.vector_pick_reach(event.tool);

                if let Some(picked) = state.target.picked
                    && let Some(info) = compute_picked_frame(&state.item.story, &geom, picked, &state.item.plane)
                {
                    if let Some(handle) = info.frame.hit(point, handle_reach)
                        .filter(|h| matches!(h, FrameHandle::Scale(_) | FrameHandle::Rotate))
                    {
                        if let Some(base) = self.build_drag_baseline(state, &geom, info, point) {
                            self.letters.gesture = Some(LetterGesture::Transform { base: Box::new(base), handle });
                        }
                        return Ok(true);
                    }
                    let hit_is_picked = |idx: usize| {
                        let u = &geom.units[idx];
                        u.range.start >= picked.start && u.range.start + u.range.len <= picked.start + picked.len
                    };
                    let direct_hit = hit_unit(&geom, &state.item.plane, point, 0.0);
                    let in_picked_unit = !self.interaction.modifiers.shift
                        && hit_unit(&geom, &state.item.plane, point, pick_reach).is_some_and(hit_is_picked);
                    let in_picked_box = !self.interaction.modifiers.shift
                        && direct_hit.is_none_or(hit_is_picked)
                        && {
                            point_in_quad(point, &BOX_CORNERS.map(|corner| info.frame.at(corner)))
                        };
                    if in_picked_unit || in_picked_box {
                        if let Some(base) = self.build_drag_baseline(state, &geom, info, point) {
                            self.letters.gesture = Some(LetterGesture::Move(Box::new(base)));
                        }
                        return Ok(true);
                    }
                }

                let start_unit = hit_unit(&geom, &state.item.plane, point, pick_reach);
                self.letters.gesture = Some(LetterGesture::Pick {
                    start: point,
                    current: point,
                    start_unit,
                    dragged: false,
                    shift: self.interaction.modifiers.shift,
                    reach: pick_reach,
                });
                Ok(true)
            }
            PenPhase::Move => {
                let threshold = self.vector_drag_threshold();
                let modifiers = self.interaction.modifiers;
                enum Step { None, Move, Transform, PickSweep([f64; 2], [f64; 2], Option<usize>, bool, f64) }
                let step = match self.letters.gesture.as_mut() {
                    Some(LetterGesture::Move(base)) => {
                        if !base.moved && (point[0] - base.press[0]).hypot(point[1] - base.press[1]) > threshold {
                            base.moved = true;
                        }
                        if base.moved { Step::Move } else { Step::None }
                    }
                    Some(LetterGesture::Transform { base, .. }) => {
                        if !base.moved && (point[0] - base.press[0]).hypot(point[1] - base.press[1]) > threshold {
                            base.moved = true;
                        }
                        if base.moved { Step::Transform } else { Step::None }
                    }
                    Some(LetterGesture::Pick { start, current, start_unit, dragged, shift, reach }) => {
                        *current = point;
                        if !*dragged && (point[0] - start[0]).hypot(point[1] - start[1]) > threshold {
                            *dragged = true;
                        }
                        if *dragged {
                            Step::PickSweep(*start, *current, *start_unit, *shift, *reach)
                        } else {
                            Step::None
                        }
                    }
                    None => Step::None,
                };
                match step {
                    Step::None => {}
                    Step::Move => self.preview_drag_move(point)?,
                    Step::Transform => self.preview_drag_transform(point, modifiers)?,
                    Step::PickSweep(start, current, start_unit, shift, reach) => {
                        if let Some(state) = self.current_letter_state() {
                            let geom = build_letter_geometry(&state.item.story, &state.item.result);
                            if let Some(swept) = Self::sweep_picked_range(&geom, &state.item.plane, start, current, start_unit, reach) {
                                let next_picked = extend_pick(state.target.picked, swept, shift);
                                if let Some(t) = self.letters.target.as_mut() {
                                    t.picked = Some(next_picked);
                                }
                            }
                        }
                        self.layer_interaction.changed = true;
                    }
                }
                Ok(true)
            }
            PenPhase::Up => {
                let modifiers = self.interaction.modifiers;
                let threshold = self.vector_drag_threshold();
                let mut finish_move = false;
                let mut finish_transform = false;
                match self.letters.gesture.as_mut() {
                    Some(LetterGesture::Move(base)) => {
                        if !base.moved && (point[0] - base.press[0]).hypot(point[1] - base.press[1]) > threshold {
                            base.moved = true;
                        }
                        finish_move = base.moved;
                    }
                    Some(LetterGesture::Transform { base, .. }) => {
                        if !base.moved && (point[0] - base.press[0]).hypot(point[1] - base.press[1]) > threshold {
                            base.moved = true;
                        }
                        finish_transform = base.moved;
                    }
                    Some(LetterGesture::Pick { start, current, dragged, .. }) => {
                        *current = point;
                        if !*dragged && (point[0] - start[0]).hypot(point[1] - start[1]) > threshold {
                            *dragged = true;
                        }
                    }
                    None => {}
                }
                if finish_move { self.preview_drag_move(point)?; }
                if finish_transform { self.preview_drag_transform(point, modifiers)?; }
                self.finish_letter_gesture()?;
                Ok(true)
            }
            PenPhase::Cancel => {
                self.cancel_letter_gesture();
                Ok(true)
            }
            PenPhase::Hover => Ok(true),
        }
    }

    pub(super) fn text_letters_key(&mut self, key: &str, pressed: bool, allowed: bool, modifiers: Modifiers) -> Result<bool, String> {
        if !self.letters.open() { return Ok(false); }
        if !pressed { return Ok(false); }
        if !allowed { return Ok(false); }
        if key == "escape" && !modifiers.command && !modifiers.alt && !modifiers.shift {
            if self.letters.gesturing() {
                self.cancel_letter_gesture();
            } else {
                self.leave_letters()?;
            }
            return Ok(true);
        }
        if key == "enter" && !modifiers.command && !modifiers.alt && !modifiers.shift {
            return Ok(true);
        }
        let step = if modifiers.shift { KEY_NUDGE_BIG_EM } else { KEY_NUDGE_EM };
        let delta_doc_unit = match key {
            "arrowleft" => [-step, 0.0],
            "arrowright" => [step, 0.0],
            "arrowup" => [0.0, -step],
            "arrowdown" => [0.0, step],
            _ => return Ok(false),
        };
        if modifiers.command || modifiers.alt { return Ok(false); }
        let Some(state) = self.current_letter_state() else {
            return Ok(true);
        };
        if self.engine.document().is_locked(state.target.layer) { return Ok(true); }
        let Some(picked) = state.target.picked else { return Ok(true) };
        let geom = build_letter_geometry(&state.item.story, &state.item.result);
        let Some(info) = compute_picked_frame(&state.item.story, &geom, picked, &state.item.plane) else { return Ok(true) };
        let Some(entries) = build_letter_entries(&state.item.story, &geom, picked, &state.item.plane) else { return Ok(true) };
        let scale = info.em_size * state.item.to_doc.max_scale().max(1e-6);
        let delta_doc = [delta_doc_unit[0] * scale, delta_doc_unit[1] * scale];
        let Some((next, _)) = apply_entries_with_delta(
            &entries,
            &state.item.plane,
            &state.item.story,
            translation(delta_doc),
        ) else {
            return Ok(true);
        };
        let _ = self.queue_text_edit(
            (state.target.layer, state.target.item),
            next,
            state.item.frame,
            state.item.placement,
            TextEditMode::Commit,
            false,
        )?;
        Ok(true)
    }

    pub(super) fn append_letter_overlay(&self, segments: &mut Vec<CursorSegment>) {
        let Some(state) = self.current_letter_state() else { return };
        let map = self.document_to_logical();
        let point = |p: [f64; 2]| map(Point { x: p[0] as f32, y: p[1] as f32 });
        if let Some(LetterGesture::Pick { start, current, dragged: true, .. }) = &self.letters.gesture {
            let corners = [
                point([start[0].min(current[0]), start[1].min(current[1])]),
                point([start[0].max(current[0]), start[1].min(current[1])]),
                point([start[0].max(current[0]), start[1].max(current[1])]),
                point([start[0].min(current[0]), start[1].max(current[1])]),
            ];
            for i in 0..4 {
                segments.push(CursorSegment { from: corners[i], to: corners[(i + 1) % 4], distance: 0., marker: 0., scale: 1. });
            }
        }
        let frame = match &self.letters.gesture {
            Some(LetterGesture::Move(base) | LetterGesture::Transform { base, .. }) => base.live_frame,
            _ => {
                let Some(picked) = state.target.picked else { return };
                let geom = build_letter_geometry(&state.item.story, &state.item.result);
                let Some(info) = compute_picked_frame(&state.item.story, &geom, picked, &state.item.plane) else { return };
                info.frame
            }
        };
        let corners = BOX_CORNERS.map(|corner| point(frame.at(corner)));
        for i in 0..4 {
            segments.push(CursorSegment { from: corners[i], to: corners[(i + 1) % 4], distance: 0., marker: 0., scale: 1. });
        }
        let idle = !matches!(self.letters.gesture, Some(LetterGesture::Move(_) | LetterGesture::Transform { .. }));
        if idle && !self.engine.document().is_locked(state.target.layer) {
            frame.append_handles(f64::from(self.ruler_reach()), point, true, segments);
        }
    }

    pub(super) fn sync_letters_after_edit(&mut self) {
        let Some(target) = self.letters.target else { return };
        if self.editable_text_with_transforms(target.layer, target.item).is_none() {
            self.letters.target = None;
            self.letters.gesture = None;
            self.letters.color_scrub_active = false;
            self.letters.color_scrub_last = None;
            self.letters.size_scrub_id = None;
            self.letters.size_scrub_value = None;
        }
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
