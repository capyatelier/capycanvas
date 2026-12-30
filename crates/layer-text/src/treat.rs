use crate::metrics::resolve_length;
use layer_core::authored::{
    Affine64,
    text::{
        PivotAnchor, ResultCluster, Span, SpanBody, Story, TextResult, TreatmentSpan, TreatmentUnit, WritingMode,
        canon_f64,
    },
};

#[derive(Clone, Copy, Debug)]
pub struct LocalBasis {
    pub origin: [f64; 2],
    pub inline_dir: [f64; 2],
    pub descent_dir: [f64; 2],
}

impl LocalBasis {
    pub fn from_tangent(origin: [f64; 2], tangent: [f64; 2]) -> Self {
        Self {
            origin,
            inline_dir: tangent,
            descent_dir: [-tangent[1], tangent[0]],
        }
    }

    pub fn frame_from_local(&self, local: [f64; 2]) -> [f64; 2] {
        [
            self.origin[0] + self.inline_dir[0] * local[0] + self.descent_dir[0] * local[1],
            self.origin[1] + self.inline_dir[1] * local[0] + self.descent_dir[1] * local[1],
        ]
    }

    pub fn matrix_local_to_frame(&self) -> Affine64 {
        Affine64([
            canon_f64(self.inline_dir[0]),
            canon_f64(self.inline_dir[1]),
            canon_f64(self.descent_dir[0]),
            canon_f64(self.descent_dir[1]),
            canon_f64(self.origin[0]),
            canon_f64(self.origin[1]),
        ])
    }

    pub fn matrix_frame_to_local(&self) -> Affine64 {
        let [ix, iy] = self.inline_dir;
        let [dx, dy] = self.descent_dir;
        let [ox, oy] = self.origin;
        Affine64([
            canon_f64(ix),
            canon_f64(dx),
            canon_f64(iy),
            canon_f64(dy),
            canon_f64(-(ix * ox + iy * oy)),
            canon_f64(-(dx * ox + dy * oy)),
        ])
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CellBox {
    pub story_start: usize,
    pub story_end: usize,
    pub base_size: f64,
    pub basis: LocalBasis,
    pub inline_len: f64,
    pub ascent: f64,
    pub descent: f64,
}

impl CellBox {
    pub fn corners_frame(&self) -> [[f64; 2]; 4] {
        [
            self.basis.frame_from_local([0.0, -self.ascent]),
            self.basis.frame_from_local([self.inline_len, -self.ascent]),
            self.basis.frame_from_local([self.inline_len, self.descent]),
            self.basis.frame_from_local([0.0, self.descent]),
        ]
    }
}

pub fn union_frame_bounds<'a>(cells: impl IntoIterator<Item = &'a CellBox>) -> Option<[f64; 4]> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for cell in cells {
        for p in cell.corners_frame() {
            min_x = min_x.min(p[0]);
            min_y = min_y.min(p[1]);
            max_x = max_x.max(p[0]);
            max_y = max_y.max(p[1]);
        }
    }
    if min_x.is_finite() {
        Some([min_x, min_y, max_x, max_y])
    } else {
        None
    }
}

pub fn treatment_local_affine(
    tr: &TreatmentSpan,
    pivot_local: [f64; 2],
    em_size: f64,
) -> Affine64 {
    let (si, sd, shear, turn) = match tr.transform {
        Some(t) => (t.scale_inline, t.scale_descent, t.shear, t.turn),
        None => (1.0, 1.0, 0.0, 0.0),
    };
    let (mi, md) = match tr.offset {
        Some([li, ld]) => (resolve_length(li, em_size), resolve_length(ld, em_size)),
        None => (0.0, 0.0),
    };
    let (px, py) = (pivot_local[0], pivot_local[1]);

    let cos_t = libm::cos(turn);
    let sin_t = libm::sin(turn);

    let a11 = si;
    let a12 = shear * sd;
    let a21 = 0.0;
    let a22 = sd;

    let r11 = cos_t * a11 - sin_t * a21;
    let r12 = cos_t * a12 - sin_t * a22;
    let r21 = sin_t * a11 + cos_t * a21;
    let r22 = sin_t * a12 + cos_t * a22;

    let tx = px + mi - (r11 * px + r12 * py);
    let ty = py + md - (r21 * px + r22 * py);

    Affine64([
        canon_f64(r11),
        canon_f64(r21),
        canon_f64(r12),
        canon_f64(r22),
        canon_f64(tx),
        canon_f64(ty),
    ])
}

pub fn treatment_frame_affine(
    tr: &TreatmentSpan,
    basis: LocalBasis,
    pivot_frame: [f64; 2],
    em_size: f64,
) -> Affine64 {
    let to_local = basis.matrix_frame_to_local();
    let to_frame = basis.matrix_local_to_frame();
    let pivot_base_local = to_local.map(pivot_frame);
    let (pi_off, pd_off) = match tr.pivot {
        Some(p) => (
            resolve_length(p.inline, em_size),
            resolve_length(p.descent, em_size),
        ),
        None => (0.0, 0.0),
    };
    let pivot_local = [pivot_base_local[0] + pi_off, pivot_base_local[1] + pd_off];
    let local_m = treatment_local_affine(tr, pivot_local, em_size);
    to_frame.compose(local_m).compose(to_local).canonical()
}

pub fn resolve_treatment_stack_transform(
    story: &Story,
    span_indices: &[usize],
    cell: &CellBox,
    all_cells: &[CellBox],
) -> (Affine64, bool, i64) {
    let mut combined = Affine64::default();
    let mut hidden = false;
    let mut order = 0i64;

    for &sp_idx in span_indices.iter().rev() {
        let sp = &story.spans[sp_idx];
        let SpanBody::Treatment(tr) = &sp.body else {
            continue;
        };
        if tr.hidden == Some(true) {
            hidden = true;
        }
        if let Some(o) = tr.order {
            order = o;
        }
        let unit_mode = tr.unit.unwrap_or(TreatmentUnit::Whole);
        let anchor = tr
            .pivot
            .map_or(PivotAnchor::BaselineStart, |p| p.anchor);

        let (basis, em_size, pivot_frame) = match unit_mode {
            TreatmentUnit::EachLetter => {
                let pf = match anchor {
                    PivotAnchor::BaselineStart => cell.basis.origin,
                    PivotAnchor::Center => {
                        let b = union_frame_bounds(std::iter::once(cell))
                            .unwrap_or([cell.basis.origin[0], cell.basis.origin[1], cell.basis.origin[0], cell.basis.origin[1]]);
                        [0.5 * (b[0] + b[2]), 0.5 * (b[1] + b[3])]
                    }
                };
                (cell.basis, cell.base_size, pf)
            }
            TreatmentUnit::Whole => {
                let s = sp.range.start as usize;
                let e = s.saturating_add(sp.range.len as usize);
                let matching: Vec<&CellBox> = all_cells
                    .iter()
                    .filter(|c| c.story_start >= s && c.story_start < e)
                    .collect();
                let first = matching.iter().copied().min_by_key(|c| c.story_start).unwrap_or(cell);
                let pf = match anchor {
                    PivotAnchor::BaselineStart => first.basis.origin,
                    PivotAnchor::Center => {
                        let b = union_frame_bounds(matching)
                            .unwrap_or([first.basis.origin[0], first.basis.origin[1], first.basis.origin[0], first.basis.origin[1]]);
                        [0.5 * (b[0] + b[2]), 0.5 * (b[1] + b[3])]
                    }
                };
                (first.basis, first.base_size, pf)
            }
        };

        let m = treatment_frame_affine(tr, basis, pivot_frame, em_size);
        combined = m.compose(combined).canonical();
    }

    (combined, hidden, order)
}

pub fn enclosing_treatments_for_byte(story: &Story, byte: usize) -> Vec<usize> {
    let mut out = Vec::new();
    for (idx, sp) in story.spans.iter().enumerate() {
        if !matches!(sp.body, SpanBody::Treatment(_)) {
            continue;
        }
        let s = sp.range.start as usize;
        let e = s.saturating_add(sp.range.len as usize);
        if byte >= s && byte < e {
            out.push(idx);
        }
    }
    out
}

fn off_tangent(line: &layer_core::authored::text::ResultFragment, c: &ResultCluster) -> bool {
    let [tx, ty] = line.tangent;
    (tx * (c.origin[1] - line.origin[1]) - ty * (c.origin[0] - line.origin[0])).abs() > 1e-6
        || (tx * c.advance[1] - ty * c.advance[0]).abs() > 1e-6
}

fn make_letter_cell(story: &Story, result: &TextResult, cluster: &ResultCluster, curved: bool) -> Option<CellBox> {
    let base = cluster.source.base;
    if cluster.source.aux.is_some() || base.len == 0 { return None; }
    let line = result.fragments.get(cluster.fragment as usize)?;
    let (story_start, story_end) = (base.start as usize, base.end()? as usize);
    story.text.get(story_start..story_end)?;
    let len = cluster.advance[0].hypot(cluster.advance[1]);
    let (tangent, inline_len) = if len <= 1e-9 { (line.tangent, 0.0) }
        else if curved { (cluster.advance.map(|s| s / len), len) }
        else { (line.tangent, cluster.advance[0] * line.tangent[0] + cluster.advance[1] * line.tangent[1]) };
    Some(CellBox {
        story_start, story_end,
        base_size: story.base_char_style_at(story_start).size.unwrap_or(16.0) * result.fit,
        basis: LocalBasis::from_tangent(cluster.origin, tangent),
        inline_len, ascent: line.ascent, descent: line.descent,
    })
}

pub fn letter_cells(story: &Story, result: &TextResult) -> Vec<Option<CellBox>> {
    let mut curved = vec![false; result.fragments.len()];
    for c in result.clusters.iter().filter(|c| c.source.aux.is_none() && c.source.base.len > 0) {
        if let Some(line) = result.fragments.get(c.fragment as usize) && !curved[c.fragment as usize] && off_tangent(line, c) {
            curved[c.fragment as usize] = true;
        }
    }
    result.clusters.iter().map(|c| make_letter_cell(story, result, c, curved.get(c.fragment as usize).copied().unwrap_or(false))).collect()
}

pub fn letter_drawn(story: &Story, cell: &CellBox, cells: &[CellBox]) -> (Affine64, i64) {
    let treatments = enclosing_treatments_for_byte(story, cell.story_start);
    let (drawn, _, order) = resolve_treatment_stack_transform(story, &treatments, cell, cells);
    (drawn, order)
}

pub fn trailing_advance_delta(story: &Story, unit_start: usize, unit_end: usize, em_size: f64) -> f64 {
    let mut delta = 0.0f64;
    for sp in story.spans.iter() {
        let SpanBody::Treatment(tr) = &sp.body else {
            continue;
        };
        if tr.unit == Some(TreatmentUnit::EachLetter) {
            continue;
        }
        let Some(adv) = tr.advance else {
            continue;
        };
        let sp_end = (sp.range.start + sp.range.len) as usize;
        if unit_start < sp_end && unit_end >= sp_end {
            delta += resolve_length(adv, em_size);
        }
    }
    delta
}

pub fn span_requires_ligature_split(spans: &[Span], seam_byte: usize) -> bool {
    for sp in spans {
        let s = sp.range.start as usize;
        let e = s.saturating_add(sp.range.len as usize);
        match &sp.body {
            SpanBody::Treatment(tr) => {
                if tr.unit == Some(TreatmentUnit::EachLetter) && seam_byte > s && seam_byte < e {
                    let has_per_letter_pivot = tr.transform.is_some()
                        || tr.offset.is_some()
                        || tr.pivot.is_some();
                    if has_per_letter_pivot {
                        return true;
                    }
                }
                if s == seam_byte || e == seam_byte {
                    return true;
                }
            }
            SpanBody::Pair(p) if s + p.seam as usize == seam_byte => {
                return true;
            }
            _ => {}
        }
    }
    let _ = WritingMode::HorizontalTb;
    false
}
