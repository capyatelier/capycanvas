use crate::display::DisplayChar;
use crate::metrics::resolve_length;
use crate::paint::paints_differ;
use crate::result_wire::encode_style_bytes;
use crate::shape::find_replacement_at;
use icu_properties::{CodePointMapData, props::GeneralCategory};
use layer_core::authored::{
    Affine64,
    text::{
        CaretStop, CharStyle, CoverageRef, PivotAnchor, ResultCluster, ResultDraw,
        SpanBody, StepEntry, StepList, Story, TextRange, TextResult, TreatmentSpan, TreatmentUnit,
        canon_f64,
    },
    vector::{PaintEntry, Style},
};
use std::ops::Range;
use std::sync::Arc;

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

#[derive(Clone, Debug)]
pub struct SpanPaints {
    pub before: Option<(Arc<Style>, usize)>,
    pub after: Option<(Arc<Style>, usize)>,
}

fn split_step_list(steps: &StepList) -> SpanPaints {
    let (mut before, mut after, mut seen) = (Vec::new(), Vec::new(), false);
    for entry in steps.entries.iter() {
        match entry {
            StepEntry::Contents { .. } => seen = true,
            StepEntry::Paint(pe) => if seen { after.push(pe.clone()); } else { before.push(pe.clone()); },
            StepEntry::Map { .. } => {}
        }
    }
    let measured = |entries: Vec<PaintEntry>| {
        let style = Style { entries: entries.into() };
        let encoded = encode_style_bytes(&style).len();
        (encoded > 0).then(|| (Arc::new(style), encoded))
    };
    SpanPaints { before: measured(before), after: measured(after) }
}

pub fn is_hard_break_slice(slice: &str) -> bool {
    matches!(slice, "\n" | "\u{2028}")
}

pub fn cell_size(story: &Story, start: usize, end: usize) -> f64 {
    let size = |style: &CharStyle| style.size.unwrap_or(16.0);
    let base = size(story.base_char_style_at(first_base_byte(&story.text, start, end)));
    let largest = story.char_styles_in(start, end).map(size).fold(base, f64::max);
    if largest > base && find_replacement_at(story, start).is_none() { largest } else { base }
}

pub fn first_base_byte(text: &str, start: usize, end: usize) -> usize {
    let Some(slice) = text.get(start..end) else {
        return start;
    };
    if slice.as_bytes().first().is_some_and(|&b| (0x20..0x7F).contains(&b)) {
        return start;
    }
    let gc = CodePointMapData::<GeneralCategory>::new();
    for (rel, ch) in slice.char_indices() {
        if !matches!(
            gc.get(ch),
            GeneralCategory::NonspacingMark
                | GeneralCategory::SpacingMark
                | GeneralCategory::EnclosingMark
                | GeneralCategory::Format
                | GeneralCategory::Control
        ) {
            return start + rel;
        }
    }
    start
}

fn cells_by_first_base(story: &Story, cells: &[CellBox]) -> Vec<(usize, usize)> {
    let mut order: Vec<(usize, usize)> = cells
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let slice = story.text.get(c.story_start..c.story_end)?;
            (!is_hard_break_slice(slice)).then(|| (first_base_byte(&story.text, c.story_start, c.story_end), i))
        })
        .collect();
    let key = |&(fb, i): &(usize, usize)| (fb, cells[i].story_start, cells[i].story_end, i);
    if !order.is_sorted_by_key(key) {
        order.sort_by_key(key);
    }
    order
}

#[derive(Clone, Copy, Debug)]
pub struct SourceLetter {
    pub first_base: usize,
    pub story_start: usize,
    pub story_end: usize,
    pub bounds: [f64; 4],
    pub first_cell_idx: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct TreatmentApp {
    pub order: i64,
    pub opacity: f64,
    pub first_source: usize,
    pub bounds: [f64; 4],
    pub own_transform: Affine64,
    pub paint_spec: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LetterResolved {
    pub transform: Affine64,
    pub hidden: bool,
    pub piece_start: u32,
    pub piece_len: u16,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ReadingTreatment {
    pub transform: Affine64,
    pub hidden: bool,
    pub piece_start: u32,
    pub piece_len: u16,
    pub first_base: Option<usize>,
}

#[derive(Default)]
pub struct TreatmentPlan {
    pub letters: Vec<SourceLetter>,
    pub cell_to_letter: Vec<usize>,
    pub apps: Vec<TreatmentApp>,
    pub span_paints: Vec<SpanPaints>,
    pub piece_pool: Vec<u32>,
    pub resolved: Vec<LetterResolved>,
    all_app_affines: Vec<Affine64>,
    all_app_pool: Vec<u32>,
    letter_all_apps: Vec<(u32, u16)>,
}

fn cell_bounds(cell: &CellBox) -> [f64; 4] {
    cell.corners_frame().into_iter().fold(
        [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY],
        |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])],
    )
}

pub fn merge_bounds(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

fn letters_in(letters: &[SourceLetter], range: TextRange) -> Range<usize> {
    let at = |byte: u64| letters.partition_point(|l| (l.first_base as u64) < byte);
    at(range.start)..at(range.start.saturating_add(range.len))
}

fn pack_id_pool(len: usize, pairs: Vec<(u32, u32)>) -> (Vec<(u32, u16)>, Vec<u32>) {
    let mut ranges = vec![(0u32, 0u16); len];
    for &(li, _) in &pairs {
        ranges[li as usize].1 += 1;
    }
    let mut cursor = 0u32;
    for r in &mut ranges {
        r.0 = cursor;
        cursor += u32::from(r.1);
    }
    let mut write_pos: Vec<u32> = ranges.iter().map(|r| r.0).collect();
    let mut pool = vec![0u32; cursor as usize];
    for (li, id) in pairs {
        let p = &mut write_pos[li as usize];
        pool[*p as usize] = id;
        *p += 1;
    }
    (ranges, pool)
}

fn range_bounds_and_affine(
    tr: &TreatmentSpan,
    letters: &[SourceLetter],
    cells: &[CellBox],
    range: Range<usize>,
) -> ([f64; 4], Affine64) {
    let mut bounds = letters[range.start].bounds;
    for letter in &letters[(range.start + 1)..range.end] {
        bounds = merge_bounds(bounds, letter.bounds);
    }
    let affine = if tr.transform.is_some() || tr.offset.is_some() {
        let bc = &cells[letters[range.start].first_cell_idx];
        let pivot = match tr.pivot.map_or(PivotAnchor::BaselineStart, |p| p.anchor) {
            PivotAnchor::BaselineStart => bc.basis.origin,
            PivotAnchor::Center => [0.5 * (bounds[0] + bounds[2]), 0.5 * (bounds[1] + bounds[3])],
        };
        treatment_frame_affine(tr, bc.basis, pivot, bc.base_size)
    } else {
        Affine64::default()
    };
    (bounds, affine)
}

impl TreatmentPlan {
    pub fn build(story: &Story, cells: &[CellBox]) -> Self {
        if cells.is_empty() {
            return Self::default();
        }
        let order = cells_by_first_base(story, cells);
        let mut letters: Vec<SourceLetter> = Vec::with_capacity(order.len());
        let mut cell_to_letter = vec![usize::MAX; cells.len()];
        for (fb, ci) in order {
            let (c, cb) = (&cells[ci], cell_bounds(&cells[ci]));
            if let Some(last) = letters.last_mut()
                && last.story_start == c.story_start
                && last.story_end == c.story_end
            {
                last.bounds = merge_bounds(last.bounds, cb);
            } else {
                letters.push(SourceLetter {
                    first_base: fb,
                    story_start: c.story_start,
                    story_end: c.story_end,
                    bounds: cb,
                    first_cell_idx: ci,
                });
            }
            cell_to_letter[ci] = letters.len() - 1;
        }

        if !story.has_treatments() {
            return Self { letters, cell_to_letter, ..Self::default() };
        }

        let has_readings = story.spans.iter().any(|s| matches!(s.body, SpanBody::Reading(_)));
        let mut apps = Vec::new();
        let mut span_paints = Vec::new();
        let mut piece_pairs: Vec<(u32, u32)> = Vec::new();
        let mut resolved = vec![LetterResolved::default(); letters.len()];
        let mut all_app_affines = Vec::new();
        let mut all_pairs: Vec<(u32, u32)> = Vec::new();

        for sp in story.spans.iter() {
            let SpanBody::Treatment(tr) = &sp.body else { continue };
            let targets = letters_in(&letters, sp.range);
            if targets.is_empty() {
                continue;
            }
            let paint_spec = tr.paints.as_deref().filter(|_| tr.has_paint()).map(|st| {
                let idx = span_paints.len() as u32;
                span_paints.push(split_step_list(st));
                idx
            });
            let is_piece = tr.is_piece();
            let hidden = tr.hidden == Some(true);
            let has_motion = tr.transform.is_some() || tr.offset.is_some();
            let mut apply = |range: Range<usize>| {
                let (bounds, affine) = range_bounds_and_affine(tr, &letters, cells, range.clone());
                let own_transform = if has_motion {
                    resolved[range.start].transform.compose(affine).canonical()
                } else {
                    resolved[range.start].transform
                };
                let all_id = has_readings.then(|| {
                    let id = all_app_affines.len() as u32;
                    all_app_affines.push(own_transform);
                    id
                });
                let app_id = is_piece.then(|| {
                    let id = apps.len() as u32;
                    apps.push(TreatmentApp {
                        order: tr.order.unwrap_or(0),
                        opacity: tr.opacity.unwrap_or(1.0),
                        first_source: letters[range.start].story_start,
                        bounds,
                        own_transform,
                        paint_spec,
                    });
                    id
                });
                for li in range {
                    resolved[li].hidden |= hidden;
                    if has_motion {
                        resolved[li].transform = resolved[li].transform.compose(affine).canonical();
                    }
                    if let Some(id) = app_id {
                        piece_pairs.push((li as u32, id));
                    }
                    if let Some(id) = all_id {
                        all_pairs.push((li as u32, id));
                    }
                }
            };
            if tr.unit == Some(TreatmentUnit::EachLetter) {
                for li in targets {
                    apply(li..li + 1);
                }
            } else {
                apply(targets);
            }
        }

        let (piece_ranges, piece_pool) = pack_id_pool(letters.len(), piece_pairs);
        for (r, (s, n)) in resolved.iter_mut().zip(piece_ranges) {
            (r.piece_start, r.piece_len) = (s, n);
        }
        let (letter_all_apps, all_app_pool) = if has_readings {
            pack_id_pool(letters.len(), all_pairs)
        } else {
            (Vec::new(), Vec::new())
        };

        Self {
            letters,
            cell_to_letter,
            apps,
            span_paints,
            piece_pool,
            resolved,
            all_app_affines,
            all_app_pool,
            letter_all_apps,
        }
    }

    #[inline]
    pub fn cell_resolved(&self, cell_idx: usize) -> Option<&LetterResolved> {
        self.resolved.get(*self.cell_to_letter.get(cell_idx)?)
    }

    #[inline]
    pub fn letter_bounds(&self, cell_idx: usize) -> Option<[f64; 4]> {
        self.letters.get(*self.cell_to_letter.get(cell_idx)?).map(|l| l.bounds)
    }

    #[inline]
    pub fn cell_first_base(&self, cell_idx: usize) -> Option<usize> {
        self.letters.get(*self.cell_to_letter.get(cell_idx)?).map(|l| l.first_base)
    }

    pub fn whole_bounds(&self) -> Option<[f64; 4]> {
        self.letters.iter().map(|l| l.bounds).reduce(merge_bounds)
    }

    pub fn reading_treatment(&self, base_start: usize, base_end: usize) -> ReadingTreatment {
        let lo = self.letters.partition_point(|l| l.story_end <= base_start);
        let hi = self.letters.partition_point(|l| l.story_start < base_end);
        if lo >= hi {
            return ReadingTreatment::default();
        }
        let first_base = Some(self.letters[lo].story_start);
        if self.resolved.is_empty() {
            return ReadingTreatment { first_base, ..Default::default() };
        }
        if lo + 1 == hi {
            let r = self.resolved[lo];
            return ReadingTreatment {
                transform: r.transform,
                hidden: r.hidden,
                piece_start: r.piece_start,
                piece_len: r.piece_len,
                first_base,
            };
        }
        let hidden = self.resolved[lo..hi].iter().all(|r| r.hidden);
        let all_of = |li: usize| {
            let (s, n) = self.letter_all_apps[li];
            &self.all_app_pool[s as usize..s as usize + n as usize]
        };
        let a = all_of(lo);
        let b = all_of(hi - 1);
        let common_a = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let transform = if common_a > 0 {
            self.all_app_affines[a[common_a - 1] as usize]
        } else {
            Affine64::default()
        };
        let pa = self.pieces(self.resolved[lo].piece_start, self.resolved[lo].piece_len);
        let pb = self.pieces(self.resolved[hi - 1].piece_start, self.resolved[hi - 1].piece_len);
        let piece_len = pa.iter().zip(pb).take_while(|(x, y)| x == y).count() as u16;
        let piece_start = if piece_len > 0 { self.resolved[lo].piece_start } else { 0 };
        ReadingTreatment { transform, hidden, piece_start, piece_len, first_base }
    }

    pub fn stack_on(&self, story: &Story, cells: &[CellBox], part: TextRange, include_own: bool) -> (Affine64, Vec<usize>) {
        let on = letters_in(&self.letters, part);
        let mut stack = (Affine64::default(), Vec::new());
        if on.is_empty() {
            return stack;
        }
        for (idx, sp) in story.spans.iter().enumerate() {
            let SpanBody::Treatment(tr) = &sp.body else { continue };
            let each = tr.unit == Some(TreatmentUnit::EachLetter);
            let targets = letters_in(&self.letters, sp.range);
            let acts = if include_own {
                targets.start <= on.start && targets.end >= on.end && (!each || on.len() == 1)
            } else {
                !each && sp.range != part && sp.range.start <= part.start && sp.range.end() >= part.end()
            };
            if acts {
                let letters = if each { on.clone() } else { targets };
                let (_, affine) = range_bounds_and_affine(tr, &self.letters, cells, letters);
                stack.0 = stack.0.compose(affine).canonical();
                stack.1.push(idx);
            }
        }
        stack
    }

    #[inline]
    pub fn pieces(&self, start: u32, len: u16) -> &[u32] {
        &self.piece_pool[start as usize..start as usize + len as usize]
    }

    #[inline]
    pub fn piece_at(&self, start: u32, len: u16, depth: usize) -> Option<u32> {
        (depth < len as usize).then(|| self.piece_pool[start as usize + depth])
    }

    #[inline]
    pub fn app(&self, id: u32) -> &TreatmentApp {
        &self.apps[id as usize]
    }

    #[inline]
    pub fn span_paint(&self, idx: u32) -> &SpanPaints {
        &self.span_paints[idx as usize]
    }
}

fn flatten_draws<'a>(draws: &'a [ResultDraw], shown: bool, flat: &mut Vec<(&'a ResultDraw, bool)>) {
    for draw in draws {
        flat.push((draw, shown));
        if let ResultDraw::Group { opacity, children } = draw {
            flatten_draws(children, shown && *opacity > 0.0, flat);
        }
    }
}

pub fn uppermost_letter(result: Option<&TextResult>, letters: &[(usize, u64)]) -> Option<usize> {
    let mut flat = Vec::new();
    if let Some(result) = result { flatten_draws(&result.playback.ink, true, &mut flat); }
    let picture = |draw: &ResultDraw| match draw {
        ResultDraw::Image { cluster, .. } => *cluster,
        _ => None,
    };
    let covers = |draw: &ResultDraw, letter: usize| match draw {
        ResultDraw::Shape { coverage, .. } => coverage.iter().any(|part| Some(letter as u64) == match *part {
            CoverageRef::Instance(at) => result.and_then(|result| result.playback.instances.get(at as usize)?.cluster),
            CoverageRef::Image(at) => flat.get(at as usize).and_then(|&(image, _)| picture(image)),
        }),
        _ => picture(draw) == Some(letter as u64),
    };
    let mut left: Vec<usize> = (0..letters.len()).collect();
    for (draw, _) in flat.iter().rev().filter(|(_, shown)| *shown) {
        let covered: Vec<usize> = left.iter().copied().filter(|&at| covers(draw, letters[at].0)).collect();
        if !covered.is_empty() { left = covered; }
        if left.len() == 1 { break; }
    }
    left.into_iter().max_by_key(|&at| letters[at].1)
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
    let slice = story.text.get(story_start..story_end)?;
    if is_hard_break_slice(slice) { return None; }
    let len = cluster.advance[0].hypot(cluster.advance[1]);
    let (tangent, inline_len) = if len <= 1e-9 { (line.tangent, 0.0) }
        else if curved { (cluster.advance.map(|s| s / len), len) }
        else { (line.tangent, cluster.advance[0] * line.tangent[0] + cluster.advance[1] * line.tangent[1]) };
    Some(CellBox {
        story_start, story_end,
        base_size: cell_size(story, story_start, story_end) * result.fit,
        basis: LocalBasis::from_tangent(cluster.origin, tangent),
        inline_len, ascent: line.ascent, descent: line.descent,
    })
}

fn letter_cells(story: &Story, result: &TextResult) -> Vec<Option<CellBox>> {
    let mut curved = vec![false; result.fragments.len()];
    for c in result.clusters.iter().filter(|c| c.source.aux.is_none() && c.source.base.len > 0) {
        if let Some(line) = result.fragments.get(c.fragment as usize) && !curved[c.fragment as usize] && off_tangent(line, c) {
            curved[c.fragment as usize] = true;
        }
    }
    result.clusters.iter().map(|c| make_letter_cell(story, result, c, curved.get(c.fragment as usize).copied().unwrap_or(false))).collect()
}

const CARET_TOLERANCE: f64 = 1e-6;

pub fn caret_correction(rule: Affine64, origin: [f64; 2], advance: [f64; 2], stops: &[CaretStop]) -> Affine64 {
    let (Some(first), Some(last)) = (stops.first(), stops.last()) else { return Affine64::default() };
    let [start, end] = [origin, [origin[0] + advance[0], origin[1] + advance[1]]].map(|p| rule.map(p));
    let near = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) <= CARET_TOLERANCE;
    if near(start, first.caret) && near(end, last.caret) {
        return Affine64::default();
    }
    let along = |a: [f64; 2], b: [f64; 2]| [b[0] - a[0], b[1] - a[1]];
    let (ruled, stored) = (along(start, end), along(first.caret, last.caret));
    let [a, b] = if near(ruled, stored) || near(ruled, [0.0; 2]) || near(stored, [0.0; 2]) {
        [1.0, 0.0]
    } else {
        let square = ruled[0] * ruled[0] + ruled[1] * ruled[1];
        [
            (stored[0] * ruled[0] + stored[1] * ruled[1]) / square,
            (stored[1] * ruled[0] - stored[0] * ruled[1]) / square,
        ]
    };
    let [x, y] = first.caret;
    Affine64([a, b, -b, a, x - a * start[0] + b * start[1], y - b * start[0] - a * start[1]]).canonical()
}

#[derive(Default)]
pub struct DrawnLetters {
    pub plan: TreatmentPlan,
    pub cells: Vec<CellBox>,
    pub transforms: Vec<Affine64>,
    corrections: Vec<Affine64>,
    by_first_base: Vec<(usize, usize)>,
    cell_of_cluster: Vec<Option<usize>>,
}

impl DrawnLetters {
    pub fn read(story: &Story, result: &TextResult) -> Self {
        let (mut cells, mut clusters) = (Vec::with_capacity(result.clusters.len()), Vec::new());
        let cell_of_cluster = letter_cells(story, result)
            .into_iter()
            .zip(&result.clusters)
            .map(|(cell, cluster)| cell.map(|cell| { cells.push(cell); clusters.push(cluster); cells.len() - 1 }))
            .collect();
        let plan = TreatmentPlan::build(story, &cells);
        let (transforms, corrections) = clusters.iter().enumerate().map(|(i, cluster)| {
            let rule = plan.cell_resolved(i).map_or_else(Affine64::default, |r| r.transform);
            let correction = caret_correction(rule, cluster.origin, cluster.advance, &cluster.stops);
            (correction.compose(rule).canonical(), correction)
        }).unzip();
        Self { by_first_base: cells_by_first_base(story, &cells), plan, cells, transforms, corrections, cell_of_cluster }
    }

    pub fn cluster(&self, index: usize) -> Option<(&CellBox, Affine64)> {
        let cell = (*self.cell_of_cluster.get(index)?)?;
        Some((&self.cells[cell], self.transforms[cell]))
    }

    pub fn first_bases(&self) -> impl Iterator<Item = usize> {
        self.by_first_base.iter().map(|&(byte, _)| byte)
    }

    fn cells_on(&self, range: TextRange) -> impl Iterator<Item = usize> {
        let at = |byte: u64| self.by_first_base.partition_point(|&(first, _)| (first as u64) < byte);
        let hit = at(range.start)..at(range.start.saturating_add(range.len));
        self.by_first_base[hit].iter().map(|&(_, cell)| cell)
    }

    pub fn targets(&self, range: TextRange) -> impl Iterator<Item = (&CellBox, Affine64)> {
        self.cells_on(range).map(|cell| (&self.cells[cell], self.transforms[cell]))
    }

    pub fn correction_on(&self, range: TextRange) -> Affine64 {
        self.cells_on(range).next().map_or_else(Affine64::default, |cell| self.corrections[cell])
    }
}

pub fn trailing_advance_delta(
    story: &Story,
    unit_start: usize,
    unit_end: usize,
    next_non_break_first_base: Option<usize>,
    same_source_as_next: bool,
    em_size: f64,
) -> f64 {
    if same_source_as_next {
        return 0.0;
    }
    let fb = first_base_byte(&story.text, unit_start, unit_end);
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
        let sp_start = sp.range.start as usize;
        let sp_end = sp_start.saturating_add(sp.range.len as usize);
        if fb >= sp_start && fb < sp_end {
            let is_last = match next_non_break_first_base {
                Some(nb) => nb >= sp_end,
                None => story
                    .text
                    .get(unit_end..sp_end)
                    .is_none_or(|tail| tail.chars().all(|c| matches!(c, '\n' | '\u{2028}'))),
            };
            if is_last {
                delta += resolve_length(adv, em_size);
            }
        }
    }
    delta
}

pub fn paragraph_seams(story: &Story, display: &[DisplayChar]) -> Vec<bool> {
    let mut seams = vec![false; display.len()];
    let (Some(first), Some(last)) = (display.first(), display.last()) else { return seams };
    let (para_start, para_end) = (first.story_start, last.story_end);
    for (idx, pair) in display.windows(2).enumerate() {
        seams[idx + 1] = pair[0].char_style != pair[1].char_style
            && pair[1].is_grapheme_start
            && pair[0].story_start != pair[1].story_start
            && paints_differ(&story.chars[pair[0].char_style], &story.chars[pair[1].char_style]);
    }
    let mark_byte = |seams: &mut [bool], byte: usize| {
        if byte <= para_start || byte >= para_end {
            return;
        }
        let idx = display.partition_point(|d| d.story_start < byte);
        if idx > 0
            && idx < display.len()
            && display[idx].story_start == byte
            && display[idx].story_start != display[idx - 1].story_start
        {
            seams[idx] = true;
        }
    };
    for sp in &story.spans {
        let s = sp.range.start as usize;
        if s >= para_end {
            break;
        }
        let SpanBody::Treatment(tr) = &sp.body else {
            continue;
        };
        let e = s.saturating_add(sp.range.len as usize);
        if e <= para_start {
            continue;
        }
        mark_byte(&mut seams, s);
        mark_byte(&mut seams, e);
        if tr.unit == Some(TreatmentUnit::EachLetter) {
            let lo = display.partition_point(|d| d.story_start < s).max(1);
            let hi = display.partition_point(|d| d.story_start < e);
            for idx in lo..hi {
                if display[idx].is_grapheme_start
                    && display[idx].story_start != display[idx - 1].story_start
                {
                    seams[idx] = true;
                }
            }
        }
    }
    seams
}
