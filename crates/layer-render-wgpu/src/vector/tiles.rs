use super::bent_gradient::BendField;
use super::material::{self, PlannedGradient};
use layer_core::authored::{
    Affine64, Image,
    text::{GradientBox, ImageSampling},
    vector::{
        Cap, DrawPlan, FillRule, InkProfile, ItemId, Join, Mask, MaskCache, MaskId, OutlineBudget, Paint,
        PaintEntry, PathGeometry, PathItem, PlanOp, Stroke, Style, Subpath, chain_is_simple,
        chain_stretch, map::PlaneMap, map_rings_through_chain, normalize_outline_points, region,
        resolve_mapped_mask, resolve_mask, resolve_mask_rings, rings_bounds_opt,
    },
};

pub(crate) const TILE: i32 = 16;
const UNITS: f64 = 2048.;
const SPAN: i64 = TILE as i64 * 2048;
pub(crate) const TOLERANCE: f64 = 0.25;

pub(crate) const SOLID: u32 = 0;
pub(crate) const NONZERO: u32 = 1;
pub(crate) const EVEN_ODD: u32 = 2;
pub(crate) const STROKE: u32 = 3;
pub(crate) const BEGIN: u32 = 4;
pub(crate) const END: u32 = 5;
pub(crate) const IMAGE: u32 = 6;

pub(crate) const CONTINUE: u32 = 16;
pub(crate) const INK_PAINT: u32 = 1 << 5;
pub(crate) const CUT_NONZERO: u32 = 1 << 5;
pub(crate) const CUT_EVEN_ODD: u32 = 2 << 5;
pub(crate) const GRADIENT_PAINT: u32 = 1 << 7;
pub(crate) fn is_ink_paint(kind: u32) -> bool { (kind & 15) <= STROKE && (kind & INK_PAINT) != 0 }

#[derive(Clone, Debug)]
pub(crate) struct PlannedImage {
    pub image: Image,
    pub sampling: ImageSampling,
    pub inverse: Affine64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ItemTile {
    pub tile: [i32; 2],
    pub entry: u32,
    pub kind: u32,
    pub backdrop: i32,
    pub start: u32,
    pub count: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LevelGeometry {
    pub tiles: Vec<ItemTile>,
    pub words: Vec<u32>,
    pub images: Vec<PlannedImage>,
    pub gradients: Vec<PlannedGradient>,
    pub has_rich: bool,
    pub incomplete_outline: bool,
}
impl LevelGeometry {
    pub fn bytes(&self) -> usize {
        self.tiles.len() * std::mem::size_of::<ItemTile>()
            + self.words.len() * 4
            + self.gradients.len() * std::mem::size_of::<PlannedGradient>()
            + 64
    }
    pub fn tile_range(&self, rows: std::ops::Range<i32>, columns: std::ops::Range<i32>) -> impl Iterator<Item = &ItemTile> {
        let start = self.tiles.partition_point(|t| (t.tile[1], t.tile[0]) < (rows.start, i32::MIN));
        self.tiles[start..].iter().take_while(move |t| t.tile[1] < rows.end).filter(move |t| columns.contains(&t.tile[0]))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Frame { pub scale: f64, pub origin: [f64; 2], pub transform: Affine64, pub clip: [i32; 4] }
impl Frame {
    pub(crate) fn map(&self, p: [f64; 2]) -> [f64; 2] {
        let p = self.transform.map(p);
        [(p[0] + self.origin[0]) * self.scale, (p[1] + self.origin[1]) * self.scale]
    }
    pub(crate) fn max_scale(&self) -> f64 {
        self.scale * self.transform.max_scale()
    }
}

/// Working buffers that derivations of many paths on one thread share.
#[derive(Default)]
pub(crate) struct Scratch { touches: Vec<([i32; 2], u32)>, solids: Vec<[i32; 2]>, runs: Vec<(u32, u32)>, centerline: Vec<([f64; 2], [f64; 2])>, fill: FillBins }

pub(crate) fn derive(path: &PathItem, frame: &Frame) -> LevelGeometry {
    let mut out = LevelGeometry::default();
    derive_into(path, frame, &mut out, &mut Scratch::default());
    out
}
/// Derive `path` into `out`, reusing its buffers and `scratch`.
pub(crate) fn derive_into(path: &PathItem, frame: &Frame, out: &mut LevelGeometry, scratch: &mut Scratch) {
    out.tiles.clear();
    out.words.clear();
    out.images.clear();
    out.gradients.clear();
    out.has_rich = false;
    out.incomplete_outline = false;
    if path.hidden { return; }
    let mut local_bounds: Option<Option<[f64; 4]>> = None;
    let level_from_local = frame_affine(frame);
    let local_tol = TOLERANCE / frame.max_scale().max(1e-6);
    for (entry, paint) in path.style.entries.iter().enumerate() {
        let (is_fill, paint_ref, stroke_ref) = match paint {
            PaintEntry::Fill(f) => (true, &f.paint, None),
            PaintEntry::Stroke(s) if s.width > 0. => (false, &s.paint, Some(s)),
            _ => continue,
        };
        let tile_start = out.tiles.len();
        let (tile_entry, is_grad) = match paint_ref {
            Paint::Gradient { gradient, .. } => {
                let bounds = if gradient.box_mode == GradientBox::Absolute {
                    None
                } else {
                    *local_bounds.get_or_insert_with(|| geometry_local_bounds(&path.geometry, local_tol))
                };
                let Some(inv) = material::gradient_inverse(level_from_local, gradient, bounds) else {
                    continue;
                };
                let idx = out.gradients.len() as u32;
                out.gradients.push(PlannedGradient { gradient: gradient.clone(), inverse: inv, twist: [0.; 2] });
                out.has_rich = true;
                (idx, true)
            }
            _ => (entry as u32, false),
        };
        if is_fill {
            fill_geometry(out, tile_entry, &path.geometry, path.fill_rule, frame, &mut scratch.fill);
        } else if let Some(s) = stroke_ref {
            stroke_with_ink(out, tile_entry, tile_start, path, s, frame, scratch);
        }
        if is_grad {
            for tile in &mut out.tiles[tile_start..] {
                tile.kind |= GRADIENT_PAINT;
            }
        }
    }
    out.tiles.sort_by_key(|t| (t.tile[1], t.tile[0]));
}

fn frame_affine(frame: &Frame) -> Affine64 {
    Affine64([
        frame.scale,
        0.0,
        0.0,
        frame.scale,
        frame.origin[0] * frame.scale,
        frame.origin[1] * frame.scale,
    ])
    .compose(frame.transform)
}

fn geometry_local_bounds(geometry: &PathGeometry, tolerance: f64) -> Option<[f64; 4]> {
    let tol = tolerance.max(1e-6);
    let mut bounds: Option<[f64; 4]> = None;
    let mut add_pt = |p: [f64; 2]| {
        if p[0].is_finite() && p[1].is_finite() {
            bounds = Some(match bounds {
                Some([x0, y0, x1, y1]) => [x0.min(p[0]), y0.min(p[1]), x1.max(p[0]), y1.max(p[1])],
                None => [p[0], p[1], p[0], p[1]],
            });
        }
    };
    for subpath in geometry.subpaths() {
        add_pt(subpath.anchor(0).point());
        for seg in subpath.segments() {
            seg.flatten(tol, |p, _| add_pt(p));
        }
    }
    bounds
}

fn segment_bounds(segment: &layer_core::authored::vector::Segment) -> [f64; 4] {
    let pts = [segment.from, segment.control[0], segment.control[1], segment.to];
    [
        pts.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min),
        pts.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min),
        pts.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max),
        pts.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max),
    ]
}

fn clip_rect(clip: [i32; 4]) -> ([f64; 2], [f64; 2]) {
    ([f64::from(clip[0] * TILE), f64::from(clip[1] * TILE)], [f64::from(clip[2] * TILE), f64::from(clip[3] * TILE)])
}

fn polylines(geometry: &PathGeometry, frame: &Frame) -> Vec<Vec<[f64; 2]>> {
    let cull = frame.max_scale() > 1.;
    let (clip_lo, clip_hi) = clip_rect(frame.clip);
    geometry.subpaths().iter().map(|subpath| {
        let mut points = vec![frame.map(subpath.anchor(0).point())];
        for segment in subpath.segments() {
            let mapped = segment.map(|p| frame.map(p));
            if cull {
                let b = segment_bounds(&mapped);
                if b[3] <= clip_lo[1] || b[1] >= clip_hi[1] || b[2] < clip_lo[0] - 1. || b[0] >= clip_hi[0] {
                    points.push(mapped.to);
                    continue;
                }
            }
            mapped.flatten(TOLERANCE, |p, _| points.push(p));
        }
        points
    }).collect()
}

fn odd(value: f64) -> i64 {
    let half = (value - 1.) * 0.5;
    let whole = half as i64;
    let rest = half - whole as f64;
    2 * (whole + i64::from(rest >= 0.5) - i64::from(rest <= -0.5)) + 1
}
fn quantize(p: [f64; 2]) -> [i64; 2] { p.map(|v| odd(v.clamp(-1e12, 1e12) * UNITS)) }

#[derive(Default)]
struct RowBins<T> { found: Vec<(i32, T)>, sorted: Vec<T>, ends: Vec<usize> }
impl<T: Copy + Default> RowBins<T> {
    fn sort(&mut self, rows: std::ops::Range<i32>) {
        self.ends.clear();
        self.ends.resize(rows.len() + 1, 0);
        for (row, _) in &self.found { self.ends[(row - rows.start) as usize + 1] += 1; }
        for row in 1..self.ends.len() { self.ends[row] += self.ends[row - 1]; }
        self.sorted.clear();
        self.sorted.resize(self.found.len(), T::default());
        for (row, value) in self.found.drain(..) {
            let next = &mut self.ends[(row - rows.start) as usize];
            self.sorted[*next] = value;
            *next += 1;
        }
    }
    fn row(&self, index: usize) -> &[T] {
        &self.sorted[index.checked_sub(1).map_or(0, |above| self.ends[above])..self.ends[index]]
    }
}

#[derive(Default)]
struct FillBins {
    points: Vec<[i64; 2]>,
    rings: Vec<usize>,
    cuts: Vec<(f64, [i64; 2])>,
    pieces: RowBins<(u32, [u32; 2])>,
    turns: RowBins<(u32, i32)>,
    columns: Vec<(u32, i32)>,
}
fn clip_edge(bins: &mut FillBins, a: [i64; 2], b: [i64; 2], clip: [i32; 4]) {
    let [left, top, right, bottom] = clip.map(i64::from);
    let tile = |p: [i64; 2]| p.map(|v| v.div_euclid(SPAN));
    let mut piece = |tile: [i64; 2], from: [i64; 2], to: [i64; 2]| {
        if (left..right).contains(&tile[0]) && (top..bottom).contains(&tile[1]) {
            let local = |p: [i64; 2]| [0, 1].map(|axis| (p[axis] - tile[axis] * SPAN).clamp(0, SPAN) as u32);
            let [s, e] = [local(from), local(to)];
            bins.pieces.found.push((tile[1] as i32, ((tile[0] - left) as u32, [s[0] | s[1] << 16, e[0] | e[1] << 16])));
        }
    };
    if tile(a) == tile(b) {
        piece(tile(a), a, b);
        return;
    }
    let [x0, y0] = a.map(|v| v as f64);
    let [dx, dy] = [(b[0] - a[0]) as f64, (b[1] - a[1]) as f64];
    let (lo_y, hi_y) = (a[1].min(b[1]), a[1].max(b[1]));
    let (lo_x, hi_x) = (a[0].min(b[0]), a[0].max(b[0]));
    if hi_y <= top * SPAN || lo_y >= bottom * SPAN { return; }
    bins.cuts.clear();
    let first_row = lo_y.div_euclid(SPAN) + 1;
    let last_row = (hi_y - 1).div_euclid(SPAN);
    for row in first_row.max(top)..=last_row.min(bottom) {
        let y = row * SPAN;
        let t = (y as f64 - y0) / dy;
        let x = odd(x0 + t * dx);
        if row < bottom {
            let column = (x.div_euclid(SPAN) + 1).max(left);
            if column < right { bins.turns.found.push((row as i32, ((column - left) as u32, if dy < 0. { 1 } else { -1 }))); }
        }
        bins.cuts.push((t, [x, y]));
    }
    if hi_x > left * SPAN && lo_x < right * SPAN {
        let first = lo_x.div_euclid(SPAN) + 1;
        let last = (hi_x - 1).div_euclid(SPAN);
        for column in first.max(left)..=last.min(right) {
            let x = column * SPAN;
            let t = (x as f64 - x0) / dx;
            bins.cuts.push((t, [x, odd(y0 + t * dy)]));
        }
    }
    bins.cuts.sort_by(|p, q| p.0.total_cmp(&q.0));
    let mut previous = a;
    for point in bins.cuts.iter().map(|(_, p)| *p).chain(std::iter::once(b)) {
        piece(tile([0, 1].map(|axis| (previous[axis] + point[axis]).div_euclid(2))), previous, point);
        previous = point;
    }
}

fn emit_fill(out: &mut LevelGeometry, entry: u32, rule: FillRule, bins: &mut FillBins, clip: [i32; 4]) {
    let FillBins { pieces, turns, columns, .. } = bins;
    pieces.sort(clip[1]..clip[3]);
    turns.sort(clip[1]..clip[3]);
    let kind = if rule == FillRule::EvenOdd { EVEN_ODD } else { NONZERO };
    for (index, row) in (clip[1]..clip[3]).enumerate() {
        let (pieces, turns) = (pieces.row(index), turns.row(index));
        if pieces.is_empty() && turns.is_empty() { continue; }
        columns.clear();
        columns.resize((clip[2] - clip[0]) as usize, (0, 0));
        for (column, _) in pieces { columns[*column as usize].0 += 1; }
        for (column, turn) in turns { columns[*column as usize].1 += turn; }
        let (mut winding, mut start) = (0, out.words.len() as u32);
        for (column, (words, turn)) in (clip[0]..clip[2]).zip(columns.iter_mut()) {
            winding += *turn;
            let count = std::mem::replace(words, start);
            let inside = if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 };
            if count > 0 || inside {
                out.tiles.push(ItemTile { tile: [column, row], entry, kind: if count > 0 { kind } else { SOLID }, backdrop: winding, start, count });
            }
            start += 2 * count;
        }
        out.words.resize(start as usize, 0);
        for (column, piece) in pieces {
            let next = &mut columns[*column as usize].0;
            out.words[*next as usize..][..2].copy_from_slice(piece);
            *next += 2;
        }
    }
}

fn bin_rings(out: &mut LevelGeometry, entry: u32, rule: FillRule, rings: impl IntoIterator<Item = impl IntoIterator<Item = [f64; 2]>>, clip: [i32; 4], bins: &mut FillBins) {
    bins.points.clear();
    bins.rings.clear();
    for ring in rings {
        bins.points.extend(ring.into_iter().map(quantize));
        bins.rings.push(bins.points.len());
    }
    let Some(&first) = bins.points.first() else { return };
    let (low, high) = bins.points.iter().fold((first, first), |(low, high), p| ([low[0].min(p[0]), low[1].min(p[1])], [high[0].max(p[0]), high[1].max(p[1])]));
    let [left, top, right, bottom] = clip.map(i64::from);
    let ([x0, y0], [x1, y1]) = (low.map(|v| v.div_euclid(SPAN)), high.map(|v| v.div_euclid(SPAN) + 1));
    let clip = [x0.max(left), y0.max(top), x1.min(right), y1.min(bottom)];
    if clip[0] >= clip[2] || clip[1] >= clip[3] { return; }
    let clip = clip.map(|v| v as i32);
    let (points, rings) = (std::mem::take(&mut bins.points), std::mem::take(&mut bins.rings));
    bins.pieces.found.reserve(points.len());
    let mut start = 0;
    for &end in &rings {
        let ring = &points[start..end];
        let closing = ring.last().zip(ring.first()).map(|(&a, &b)| [a, b]);
        for [a, b] in ring.array_windows().copied().chain(closing) {
            if a != b { clip_edge(bins, a, b, clip); }
        }
        start = end;
    }
    (bins.points, bins.rings) = (points, rings);
    emit_fill(out, entry, rule, bins, clip);
}

fn fill_geometry(out: &mut LevelGeometry, entry: u32, geometry: &PathGeometry, rule: FillRule, frame: &Frame, bins: &mut FillBins) {
    bin_rings(out, entry, rule, polylines(geometry, frame), frame.clip, bins);
}

fn mask_local_bounds(
    plan: &DrawPlan,
    box_mask: MaskId,
    tolerance: f64,
    next_edge: &mut u32,
    cache: &mut MaskCache,
    budget: &mut OutlineBudget,
) -> Option<[f64; 4]> {
    if let Mask::Path { geometry, .. } = plan.mask(box_mask) {
        return geometry_local_bounds(geometry, tolerance);
    }
    rings_bounds_opt(&resolve_mask_rings(plan, box_mask, tolerance, next_edge, cache, budget))
}

struct PlanScope {
    seq_begin: u32,
    emitted_start: usize,
    tiles: std::collections::HashSet<[i32; 2]>,
}

pub(crate) fn derive_plan_range(plan: &DrawPlan, op_range: std::ops::Range<u32>, frame: &Frame) -> LevelGeometry {
    derive_plan_range_inner(plan, op_range, frame, None, false)
}

pub(crate) fn derive_plan_range_budgeted(
    plan: &DrawPlan,
    op_range: std::ops::Range<u32>,
    frame: &Frame,
    outline_deadline: Option<web_time::Instant>,
) -> LevelGeometry {
    derive_plan_range_inner(plan, op_range, frame, outline_deadline, false)
}

pub(crate) fn derive_plan_range_step(
    plan: &DrawPlan,
    op_range: std::ops::Range<u32>,
    frame: &Frame,
    outline_deadline: web_time::Instant,
) -> Option<LevelGeometry> {
    let out = derive_plan_range_inner(plan, op_range, frame, Some(outline_deadline), true);
    (!out.incomplete_outline).then_some(out)
}

fn derive_plan_range_inner(
    plan: &DrawPlan,
    op_range: std::ops::Range<u32>,
    frame: &Frame,
    outline_deadline: Option<web_time::Instant>,
    step_only: bool,
) -> LevelGeometry {
    let ops = &plan.ops[op_range.start as usize..op_range.end as usize];
    let has_rich_ops = ops.iter().any(|op| {
        matches!(
            op,
            PlanOp::Begin { .. }
                | PlanOp::End { .. }
                | PlanOp::Image { .. }
                | PlanOp::Paint { paint: Paint::Gradient { .. }, .. }
        )
    });
    let mut out = LevelGeometry::default();
    let mut scratch = Scratch::default();
    let mut mask_cache = MaskCache::new();
    let mut budget = OutlineBudget { deadline: outline_deadline, visible: None, incomplete: false, step_only };
    let mut bin_cache: std::collections::HashMap<(MaskId, Option<layer_core::authored::vector::SuffixId>, bool), Vec<ItemTile>> =
        std::collections::HashMap::new();
    let mut entry = 0u32;
    let mut next_edge = 1u32;

    if !has_rich_ops {
        for op in ops {
            let PlanOp::Paint { mask, paint, stroke: paint_stroke, suffix, .. } = op else {
                continue;
            };
            let cur_entry = entry;
            entry = entry.saturating_add(1);
            let opaque_direct = matches!(paint, Paint::Color { color, .. } if color.rgba[3] >= 1.0);
            if paint_stroke.is_none() && let Some(reused) = bin_cache.get(&(*mask, *suffix, opaque_direct)) {
                for tile in reused {
                    out.tiles.push(ItemTile { entry: cur_entry, ..*tile });
                }
                continue;
            }
            let tile_start = out.tiles.len();
            emit_plan_paint(&mut out, plan, cur_entry, *mask, paint_stroke.as_ref(), opaque_direct, *suffix, frame, &mut scratch, &mut next_edge, &mut mask_cache, &mut budget);
            if step_only && budget.incomplete {
                out.incomplete_outline = true;
                return out;
            }
            if paint_stroke.is_none() {
                bin_cache.insert((*mask, *suffix, opaque_direct), out.tiles[tile_start..].to_vec());
            }
        }
        out.incomplete_outline = budget.incomplete;
        out.tiles.sort_by_key(|t| (t.tile[1], t.tile[0], t.entry));
        return out;
    }

    let mut emitted: Vec<(u32, ItemTile)> = Vec::new();
    let mut scopes: Vec<PlanScope> = Vec::new();
    let mut seq = 0u32;
    let mut temp = LevelGeometry::default();
    let mut bend_fields = std::collections::HashMap::new();

    for op in ops {
        match op {
            PlanOp::Begin { .. } => {
                let seq_begin = seq;
                seq = seq.saturating_add(1);
                scopes.push(PlanScope {
                    seq_begin,
                    emitted_start: emitted.len(),
                    tiles: std::collections::HashSet::new(),
                });
            }
            PlanOp::Paint { mask, paint, stroke: paint_stroke, box_mask, suffix, .. } => {
                let cur_entry = entry;
                entry = entry.saturating_add(1);
                let cur_seq = seq;
                seq = seq.saturating_add(1);
                let opaque_direct = matches!(paint, Paint::Color { color, .. } if color.rgba[3] >= 1.0);
                let mut bent = None;
                let (tile_entry, grad_flag) = match paint {
                    Paint::Gradient { gradient, .. } => {
                        let affine = plan.suffix_affine(*suffix);
                        let op_frame = Frame { transform: frame.transform.compose(affine.unwrap_or_default()), ..*frame };
                        let local_tol = TOLERANCE / op_frame.max_scale().max(1e-6);
                        let bounds = if gradient.box_mode == GradientBox::Absolute {
                            None
                        } else {
                            mask_local_bounds(plan, *box_mask, local_tol, &mut next_edge, &mut mask_cache, &mut budget)
                        };
                        let plane = affine.map_or_else(Affine64::default, |_| frame_affine(&op_frame));
                        let Some(inv) = material::gradient_inverse(plane, gradient, bounds) else {
                            continue;
                        };
                        out.has_rich = true;
                        let idx = out.gradients.len() as u32;
                        if affine.is_some() {
                            out.gradients.push(PlannedGradient { gradient: gradient.clone(), inverse: inv, twist: [0.; 2] });
                        } else {
                            bent = Some((gradient, inv));
                        }
                        (idx, GRADIENT_PAINT)
                    }
                    _ => (cur_entry, 0),
                };
                let reused = paint_stroke.is_none().then(|| bin_cache.get(&(*mask, *suffix, opaque_direct))).flatten();
                let mut tiles = if let Some(reused) = reused {
                    reused.iter().map(|tile| ItemTile { entry: tile_entry, ..*tile }).collect()
                } else {
                    temp.tiles.clear();
                    temp.words.clear();
                    temp.has_rich = false;
                    emit_plan_paint(&mut temp, plan, tile_entry, *mask, paint_stroke.as_ref(), opaque_direct, *suffix, frame, &mut scratch, &mut next_edge, &mut mask_cache, &mut budget);
                    if step_only && budget.incomplete {
                        out.incomplete_outline = true;
                        return out;
                    }
                    out.has_rich |= temp.has_rich;
                    let word_base = out.words.len() as u32;
                    out.words.extend_from_slice(&temp.words);
                    let tiles: Vec<ItemTile> = temp.tiles.iter().map(|tile| ItemTile { start: if tile.count > 0 || is_ink_paint(tile.kind) { tile.start + word_base } else { tile.start }, ..*tile }).collect();
                    if paint_stroke.is_none() {
                        bin_cache.insert((*mask, *suffix, opaque_direct), tiles.clone());
                    }
                    tiles
                };
                if let Some((gradient, inverse)) = bent {
                    let field = bend_fields.entry(*suffix).or_insert_with(|| {
                        let maps = plan.suffix_maps(*suffix)?;
                        let tolerance = TOLERANCE / frame.max_scale().max(1e-6);
                        let painted = ops
                            .iter()
                            .filter_map(|op| match op {
                                PlanOp::Paint { mask, paint: Paint::Gradient { .. }, suffix: same, .. } if same == suffix => {
                                    mask_local_bounds(plan, *mask, tolerance, &mut next_edge, &mut mask_cache, &mut budget)
                                }
                                _ => None,
                            })
                            .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])?;
                        BendField::new(painted, frame.clip, &|p| maps.iter().try_fold(p, |p, map| map.map(p)).map(|p| frame.map(p)))
                    });
                    let Some(field) = field else {
                        continue;
                    };
                    field.paint(&mut tiles, gradient, inverse, &mut out.gradients);
                }
                for tile in tiles {
                    if let Some(scope) = scopes.last_mut() {
                        scope.tiles.insert(tile.tile);
                    }
                    emitted.push((cur_seq, ItemTile { kind: tile.kind | grad_flag, ..tile }));
                }
            }
            PlanOp::Image { binding, placement, .. } => {
                let cur_seq = seq;
                seq = seq.saturating_add(1);
                let Some(b) = plan.bindings.get(binding.0 as usize) else {
                    continue;
                };
                let fwd = Affine64([
                    frame.scale,
                    0.0,
                    0.0,
                    frame.scale,
                    frame.origin[0] * frame.scale,
                    frame.origin[1] * frame.scale,
                ])
                .compose(frame.transform)
                .compose(*placement);
                let Some(inverse) = fwd.inverse() else {
                    continue;
                };
                let [iw, ih] = b.image.extent;
                if iw == 0 || ih == 0 {
                    continue;
                }
                let quad = [
                    fwd.map([0.0, 0.0]),
                    fwd.map([f64::from(iw), 0.0]),
                    fwd.map([f64::from(iw), f64::from(ih)]),
                    fwd.map([0.0, f64::from(ih)]),
                ];
                temp.tiles.clear();
                temp.words.clear();
                bin_rings(&mut temp, 0, FillRule::NonZero, [quad], frame.clip, &mut scratch.fill);
                if temp.tiles.is_empty() {
                    continue;
                }
                out.has_rich = true;
                let image_idx = out.images.len() as u32;
                out.images.push(PlannedImage {
                    image: b.image.clone(),
                    sampling: b.sampling,
                    inverse,
                });
                let word_base = out.words.len() as u32;
                out.words.extend_from_slice(&temp.words);
                for ct in temp.tiles.drain(..) {
                    if let Some(scope) = scopes.last_mut() {
                        scope.tiles.insert(ct.tile);
                    }
                    let (kind, start, count, backdrop) = if ct.kind == SOLID {
                        (IMAGE, 0, 0, 0)
                    } else {
                        (IMAGE | CUT_NONZERO, word_base + ct.start, ct.count, ct.backdrop)
                    };
                    emitted.push((cur_seq, ItemTile {
                        tile: ct.tile,
                        entry: image_idx,
                        kind,
                        backdrop,
                        start,
                        count,
                    }));
                }
            }
            PlanOp::End { cut, opacity } => {
                let Some(scope) = scopes.pop() else {
                    continue;
                };
                let seq_end = seq;
                seq = seq.saturating_add(1);
                if scope.tiles.is_empty() || *opacity <= 0.0 {
                    emitted.truncate(scope.emitted_start);
                    continue;
                }
                let opacity_bits = (*opacity as f32).to_bits();
                let mut surviving = std::collections::HashSet::new();
                if let Some(cut_mask) = cut {
                    temp.tiles.clear();
                    temp.words.clear();
                    if let Some(cut_aff) = plan.suffix_affine(cut_mask.suffix) {
                        let cut_frame = Frame { transform: frame.transform.compose(cut_aff), ..*frame };
                        fill_geometry(&mut temp, 0, &cut_mask.geometry, cut_mask.rule, &cut_frame, &mut scratch.fill);
                    } else if let Some(cut_maps) = plan.suffix_maps(cut_mask.suffix) {
                        let base_tol = TOLERANCE / frame.max_scale().max(1e-6);
                        let rough_b = geometry_local_bounds(&cut_mask.geometry, base_tol);
                        let total_stretch = rough_b.map_or(1.0, |b| chain_stretch(&cut_maps, b));
                        let cut_tol = (base_tol / total_stretch.max(1.0)).max(1e-5);
                        let shape = region::flatten_geometry(&cut_mask.geometry, cut_mask.rule, |p| p, cut_tol, &mut next_edge);
                        let mut rings = region::normalize_shape(&shape.rings, shape.rule);
                        rings = map_rings_through_chain(&rings, &cut_maps, base_tol);
                        bin_rings(&mut temp, 0, FillRule::NonZero, rings.iter().map(|ring| ring.points.iter().map(|&p| frame.map(p))), frame.clip, &mut scratch.fill);
                    } else {
                        emitted.truncate(scope.emitted_start);
                        continue;
                    }
                    let mut cut_map: std::collections::HashMap<[i32; 2], ItemTile> =
                        std::collections::HashMap::with_capacity(temp.tiles.len());
                    for ct in temp.tiles.drain(..) {
                        cut_map.insert(ct.tile, ct);
                    }
                    let mut clipped_out = std::collections::HashSet::new();
                    for &tile_pos in &scope.tiles {
                        match cut_map.get(&tile_pos) {
                            None => {
                                clipped_out.insert(tile_pos);
                            }
                            Some(ct) if ct.kind == SOLID => {
                                surviving.insert(tile_pos);
                                if *opacity < 1.0 {
                                    out.has_rich = true;
                                    emitted.push((scope.seq_begin, ItemTile {
                                        tile: tile_pos,
                                        entry: 0,
                                        kind: BEGIN,
                                        backdrop: 0,
                                        start: 0,
                                        count: 0,
                                    }));
                                    emitted.push((seq_end, ItemTile {
                                        tile: tile_pos,
                                        entry: opacity_bits,
                                        kind: END,
                                        backdrop: 0,
                                        start: 0,
                                        count: 0,
                                    }));
                                }
                            }
                            Some(ct) => {
                                surviving.insert(tile_pos);
                                out.has_rich = true;
                                let w_start = out.words.len() as u32;
                                let s = ct.start as usize;
                                let e = s + (ct.count as usize) * 2;
                                out.words.extend_from_slice(&temp.words[s..e]);
                                let cut_flag = if ct.kind == EVEN_ODD { CUT_EVEN_ODD } else { CUT_NONZERO };
                                emitted.push((scope.seq_begin, ItemTile {
                                    tile: tile_pos,
                                    entry: 0,
                                    kind: BEGIN,
                                    backdrop: 0,
                                    start: 0,
                                    count: 0,
                                }));
                                emitted.push((seq_end, ItemTile {
                                    tile: tile_pos,
                                    entry: opacity_bits,
                                    kind: END | cut_flag,
                                    backdrop: ct.backdrop,
                                    start: w_start,
                                    count: ct.count,
                                }));
                            }
                        }
                    }
                    if !clipped_out.is_empty() {
                        let tail = emitted.split_off(scope.emitted_start);
                        emitted.extend(tail.into_iter().filter(|(_, t)| !clipped_out.contains(&t.tile)));
                    }
                } else {
                    surviving = scope.tiles;
                    if *opacity < 1.0 {
                        out.has_rich = true;
                        for &tile_pos in &surviving {
                            emitted.push((scope.seq_begin, ItemTile {
                                tile: tile_pos,
                                entry: 0,
                                kind: BEGIN,
                                backdrop: 0,
                                start: 0,
                                count: 0,
                            }));
                            emitted.push((seq_end, ItemTile {
                                tile: tile_pos,
                                entry: opacity_bits,
                                kind: END,
                                backdrop: 0,
                                start: 0,
                                count: 0,
                            }));
                        }
                    }
                }
                if let Some(parent) = scopes.last_mut() {
                    parent.tiles.extend(surviving);
                }
            }
        }
    }

    out.incomplete_outline = budget.incomplete;
    emitted.sort_by_key(|(rank, t)| (t.tile[1], t.tile[0], *rank));
    out.tiles = emitted.into_iter().map(|(_, t)| t).collect();
    out
}

#[expect(clippy::too_many_arguments, reason = "Plan paint emission forwards the geometry target, plan, entry, mask, stroke, suffix, frame, scratch, mask cache and outline budget")]
fn emit_plan_paint(
    out: &mut LevelGeometry,
    plan: &DrawPlan,
    entry: u32,
    mask: MaskId,
    paint_stroke: Option<&Stroke>,
    opaque_direct: bool,
    suffix: Option<layer_core::authored::vector::SuffixId>,
    frame: &Frame,
    scratch: &mut Scratch,
    next_edge: &mut u32,
    mask_cache: &mut MaskCache,
    budget: &mut OutlineBudget,
) {
    if let Some(aff) = plan.suffix_affine(suffix) {
        let op_frame = Frame { transform: frame.transform.compose(aff), ..*frame };
        if let (Some(st), Mask::PathStroke { geometry, .. }) = (paint_stroke, plan.mask(mask)) {
            let tmp = PathItem::new(
                ItemId(1),
                geometry.clone(),
                std::sync::Arc::new(Style::new(vec![PaintEntry::Stroke(st.clone())])),
            );
            stroke_with_ink(out, entry, out.tiles.len(), &tmp, st, &op_frame, scratch);
            return;
        }
        if let Mask::Path { geometry, rule } = plan.mask(mask) {
            fill_geometry(out, entry, geometry, *rule, &op_frame, &mut scratch.fill);
            return;
        }
        let local_tol = TOLERANCE / op_frame.max_scale().max(1e-6);
        let prev_vis = budget.visible;
        if budget.deadline.is_some()
            && let Some(inv) = frame_affine(&op_frame).inverse()
        {
            let (lo, hi) = clip_rect(frame.clip);
            budget.visible = Some(inv.map_bounds([lo[0], lo[1], hi[0], hi[1]]));
        }
        if opaque_direct
            && let Mask::ClosedStroke { mask: inner, stroke: st } = plan.mask(mask)
        {
            let base = resolve_mask_rings(plan, *inner, local_tol, next_edge, mask_cache, budget);
            let rings = region::stroke_rings_unjoined(&base, st, local_tol);
            bin_rings(out, entry, FillRule::NonZero, rings.iter().map(|ring| ring.points.iter().map(|&p| op_frame.map(p))), frame.clip, &mut scratch.fill);
        } else {
            let placed = resolve_mask(plan, mask, local_tol, next_edge, mask_cache, budget);
            let to_level = frame_affine(&op_frame);
            bin_rings(out, entry, FillRule::NonZero, placed.iter().flat_map(|one| one.contours(to_level)), frame.clip, &mut scratch.fill);
        }
        budget.visible = prev_vis;
        return;
    }
    let Some(maps) = plan.suffix_maps(suffix) else {
        return;
    };
    let final_tol = TOLERANCE / frame.max_scale().max(1e-6);
    if opaque_direct
        && let Mask::ClosedStroke { mask: inner, stroke: st } = plan.mask(mask)
    {
        let initial_inner = resolve_mask_rings(plan, *inner, final_tol, next_edge, mask_cache, budget);
        if initial_inner.is_empty() {
            return;
        }
        let r = st.width * 0.5;
        let pad = match st.join {
            Join::Miter => r * st.miter_limit.max(1.0),
            Join::Round | Join::Bevel => r,
        };
        if let Some([x0, y0, x1, y1]) = rings_bounds_opt(&initial_inner) {
            let expanded = [x0 - pad, y0 - pad, x1 + pad, y1 + pad];
            if chain_is_simple(&maps, expanded) {
                let stretch = chain_stretch(&maps, expanded);
                let step_tol = if stretch > 1.25 { (final_tol / stretch).max(1e-5) } else { final_tol };
                let base_inner = if stretch > 1.25 {
                    resolve_mask_rings(plan, *inner, step_tol, next_edge, mask_cache, budget)
                } else {
                    initial_inner
                };
                let unjoined = region::stroke_rings_unjoined(&base_inner, st, step_tol);
                let mapped_rings = map_rings_through_chain(&unjoined, &maps, final_tol);
                bin_rings(out, entry, FillRule::NonZero, mapped_rings.iter().map(|ring| ring.points.iter().map(|&p| frame.map(p))), frame.clip, &mut scratch.fill);
                return;
            }
        }
    }
    let mapped_rings = resolve_mapped_mask(plan, mask, &maps, final_tol, next_edge, mask_cache, budget);
    if mapped_rings.is_empty() {
        return;
    }
    let tile_start = out.tiles.len();
    bin_rings(out, entry, FillRule::NonZero, mapped_rings.iter().map(|ring| ring.points.iter().map(|&p| frame.map(p))), frame.clip, &mut scratch.fill);
    if let (Some(st), Mask::PathStroke { geometry, .. }) = (paint_stroke, plan.mask(mask))
        && let Some((color, ink)) = st.paint.rgb().zip(st.ink_profile.as_deref())
    {
        let bounds = mask_local_bounds(plan, mask, final_tol, next_edge, mask_cache, budget);
        let stretch = bounds.map_or(1., |b| chain_stretch(&maps, b));
        let src_tol = if stretch > 1.25 { (final_tol / stretch).max(1e-5) } else { final_tol };
        let is_proj = maps.iter().all(|m| !matches!(m, PlaneMap::Patches(_)));
        let proj = is_proj.then(|| projective_inverse(&maps, frame)).flatten();
        let field = (!is_proj).then(|| bounds.and_then(|painted| BendField::new(painted, frame.clip, &|p| maps.iter().try_fold(p, |p, map| map.map(p)).map(|p| frame.map(p))))).flatten();
        let inv = |tile| proj.or_else(|| field.as_ref().map(|f| { let (m, t) = f.tile_inverse(tile); (m, t, 0) }));
        decorate_ink_slice(out, tile_start, None, &[], geometry, st, color, ink, frame, scratch, Some((src_tol, frame.max_scale() * stretch, &inv)));
    }
}

fn stroke_with_ink(out: &mut LevelGeometry, entry: u32, tile_start: usize, path: &PathItem, stroke: &Stroke, frame: &Frame, scratch: &mut Scratch) {
    if let Some((color, ink)) = stroke.paint.rgb().zip(stroke.ink_profile.as_deref()) {
        let mut ink_caps = Vec::new();
        let cov = self::stroke::<true>(out, entry, path, stroke, frame, scratch, &mut ink_caps);
        decorate_ink_slice(out, tile_start, cov, &ink_caps, &path.geometry, stroke, color, ink, frame, scratch, None);
    } else {
        self::stroke::<false>(out, entry, path, stroke, frame, scratch, &mut Vec::new());
    }
}

#[inline(always)]
fn shifted_disk(line: &[([f64; 2], [f64; 2])], i: usize) -> ([f64; 2], f64, f64) {
    let (p, [left, right]) = line[i];
    let shift = (left - right) * 0.5;
    let center = if shift == 0. { p } else {
        let (before, after) = (line[i.saturating_sub(1)].0, line[(i + 1).min(line.len() - 1)].0);
        let d = [after[0] - before[0], after[1] - before[1]];
        let length = (d[0] * d[0] + d[1] * d[1]).sqrt();
        if length > 0. { [p[0] + d[1] / length * shift, p[1] - d[0] / length * shift] } else { p }
    };
    (center, (left + right) * 0.5, shift.abs())
}

type TileMap = (Affine64, [f64; 2], u32);
type SourceMap<'a> = (f64, f64, &'a dyn Fn([i32; 2]) -> Option<TileMap>);

fn projective_inverse(maps: &[PlaneMap], frame: &Frame) -> Option<TileMap> {
    let mul = |a: [f64; 9], b: [f64; 9]| std::array::from_fn(|k| { let (r, c) = (k / 3, k % 3); a[r * 3] * b[c] + a[r * 3 + 1] * b[3 + c] + a[r * 3 + 2] * b[6 + c] });
    let aff3 = |m: Affine64| { let [a, b, c, d, tx, ty] = m.0; [a, c, tx, b, d, ty, 0., 0., 1.] };
    let mut fwd = [1., 0., 0., 0., 1., 0., 0., 0., 1.];
    for map in maps {
        let step = match map { PlaneMap::Affine(a) => aff3(*a), PlaneMap::Perspective(h) => h.matrix, PlaneMap::Patches(_) => return None };
        fwd = mul(step, fwd);
    }
    let inv = layer_core::Projective::invert(mul(aff3(frame_affine(frame)), fwd))?;
    let (g, h, i) = (inv[6], inv[7], inv[8]);
    let (mode, norm, tw) = if i.abs() >= g.abs().max(h.abs()) { (1, i, [g / i, h / i]) }
        else if g.abs() >= h.abs() { (2, g, [h / g, i / g]) } else { (3, h, [g / h, i / h]) };
    let m = inv.map(|v| v / norm);
    let aff = Affine64([m[0], m[3], m[1], m[4], m[2], m[5]]);
    (aff.0.iter().chain(&tw).all(|v| v.is_finite() && (*v as f32).is_finite())).then_some((aff, tw, mode))
}
fn map_ink_point(inv: Affine64, tw: [f64; 2], mode: u32, p: [f64; 2]) -> ([f64; 2], f64) {
    let [a, b, c, d, tx, ty] = inv.0;
    if mode == 0 { return ([(a + tw[0] * p[1]) * p[0] + c * p[1] + tx, (b + tw[1] * p[1]) * p[0] + d * p[1] + ty], 1.); }
    let w = match mode { 2 => p[0] + tw[0] * p[1] + tw[1], 3 => tw[0] * p[0] + p[1] + tw[1], _ => tw[0] * p[0] + tw[1] * p[1] + 1. };
    let s = if w.abs() > 1e-12 { w.recip() } else { 0. };
    ([(a * p[0] + c * p[1] + tx) * s, (b * p[0] + d * p[1] + ty) * s], w)
}

#[expect(clippy::too_many_arguments, reason = "Ink decoration forwards target geometry, slice start, round coverage info, caps, path geometry, stroke, color, profile, frame, scratch and optional source map")]
fn decorate_ink_slice(
    out: &mut LevelGeometry, tile_start: usize, cov: Option<(u32, u32)>, ink_caps: &[(u32, u32, f64, bool)],
    geometry: &PathGeometry, stroke: &Stroke, color: layer_core::color::RgbColor, ink: &InkProfile, frame: &Frame, scratch: &mut Scratch,
    source_map: Option<SourceMap<'_>>,
) {
    if out.tiles.len() == tile_start { return; }
    let (dot_ink, space_code, scale, base_reach) = ((color.linear_in(color.space).unwrap_or([0.; 4]), 1.), color.space.shader_code(), frame.max_scale(), stroke.reach());
    let cap_code = match stroke.cap { Cap::Round => 0u32, Cap::Butt => 1, Cap::Square => 2 };
    let Scratch { touches, centerline: line, .. } = scratch;
    let push_stop = |words: &mut Vec<u32>, t: f32, rgba: [f32; 4], flow: f32| {
        let pos = words.len() as u32;
        words.extend_from_slice(&[t, rgba[0], rgba[1], rgba[2], rgba[3], flow].map(f32::to_bits));
        pos
    };
    let mut chords = Vec::new();
    let (mut cur_seg, mut stops, mut cursor, mut last_stop) = (u32::MAX, &[][..], 0usize, 0u32);
    let mut add_chord = |out: &mut LevelGeometry, seg: u32, t_b: f64, is_line: bool, caps: u32, a: [f64; 3], b: [f64; 3], reach: f64| {
        let (stop_pos, stop_count) = if seg == u32::MAX { (push_stop(&mut out.words, 0., dot_ink.0, dot_ink.1), 1u32) } else {
            if cur_seg != seg {
                (cur_seg, stops) = (seg, ink.segment_stops(seg));
                let s = ink.at(seg, 0.);
                (last_stop, cursor) = (push_stop(&mut out.words, 0., s.rgba, s.flow), stops.partition_point(|s| s.t <= 0.));
            }
            let (start_pos, mut count) = (last_stop, 1u32);
            while cursor < stops.len() && f64::from(stops[cursor].t) < t_b {
                let s = stops[cursor];
                push_stop(&mut out.words, s.t, s.rgba, s.flow);
                (count, cursor) = (count + 1, cursor + 1);
            }
            let end = if cursor < stops.len() && f64::from(stops[cursor].t) == t_b { let s = stops[cursor]; cursor += 1; (s.rgba, s.flow) } else { let s = ink.at(seg, t_b); (s.rgba, s.flow) };
            last_stop = push_stop(&mut out.words, t_b as f32, end.0, end.1);
            (start_pos, count + 1)
        };
        chords.push((a, b, stop_pos, u32::from(is_line) | (caps << 1) | (stop_count << 5), reach));
    };
    if let Some((cov_base, _)) = cov {
        for &(cap, seg, t_b, is_line) in ink_caps {
            let [ax, ay, ra, bx, by, rb] = std::array::from_fn(|i| f64::from(f32::from_bits(out.words[(cov_base + cap * 3) as usize + i])));
            add_chord(out, seg, t_b, is_line, 0, [ax, ay, ra], [bx, by, rb], 0.);
        }
    } else {
        let (local, tol, half, mut seg_base, mut disks, mut ink_params) = (Frame { scale: 1., origin: [0.; 2], transform: Affine64::default(), clip: frame.clip }, source_map.map_or(TOLERANCE / scale.max(1e-6), |m| m.0), stroke.width * 0.5, 0u32, Vec::new(), Vec::new());
        for subpath in geometry.subpaths() {
            centerline::<true>(subpath, seg_base, stroke, half, &local, tol, line, &mut ink_params);
            let segs = subpath.segment_count() as u32;
            seg_base += segs;
            let mut pts: Vec<_> = line.drain(..).enumerate().map(|(i, (p, w))| (p, w, i.checked_sub(1).map(|k| ink_params[k]))).collect();
            let (closed, popped) = normalize_outline_points(&mut pts, subpath.closed, |pt| pt.0);
            if pts.len() == 1 && stroke.cap == Cap::Butt { continue; }
            line.extend(pts.iter().map(|&(p, w, _)| (p, w)));
            disks.clear();
            disks.extend((0..line.len()).map(|i| { let (c, r, sh) = shifted_disk(line, i); ([c[0], c[1], r], sh) }));
            if pts.len() == 1 { let (seg, t_b, l) = if segs == 0 { (u32::MAX, 0., false) } else { ink_params[0] }; add_chord(out, seg, t_b, l, cap_code | (cap_code << 2), disks[0].0, disks[0].0, base_reach + disks[0].1); continue; }
            let mut edges: Vec<_> = (0..pts.len() - 1).filter_map(|i| Some((disks[i], disks[i + 1], pts[i + 1].2?))).chain(closed.then(|| popped.and_then(|p| p.2).map(|p| (disks[pts.len() - 1], disks[0], p))).flatten()).filter(|(a, b, _)| a.0[0] as f32 != b.0[0] as f32 || a.0[1] as f32 != b.0[1] as f32).collect();
            if edges.is_empty() { edges.push((disks[0], disks[0], ink_params[0])); }
            let open_cap = if closed { 0 } else { cap_code };
            for (idx, &(a, b, (seg, t_b, is_line))) in edges.iter().enumerate() {
                let caps = (if idx == 0 { open_cap } else { 3 }) | ((if idx + 1 == edges.len() { open_cap } else { 3 }) << 2);
                add_chord(out, seg, t_b, is_line, caps, a.0, b.0, base_reach + a.1.max(b.1));
            }
        }
    }
    let chords_base = out.words.len() as u32;
    for &(a, b, stop_pos, meta, _) in &chords {
        let p = out.words.len() as u32;
        out.words.extend_from_slice(&[(a[0] as f32).to_bits(), (a[1] as f32).to_bits(), (a[2] as f32).to_bits(), (b[0] as f32).to_bits(), (b[1] as f32).to_bits(), (b[2] as f32).to_bits(), p - stop_pos, meta]);
    }
    let push_tile = |words: &mut Vec<u32>, tile: &mut ItemTile, iter: &mut dyn Iterator<Item = u32>, mapped: Option<TileMap>| {
        let (cand_start, mut run_count, mut run_w, mut run_n) = (words.len() as u32, 0u32, 0u32, 0u32);
        for w in iter {
            if run_n > 0 && run_w + run_n * 8 == w { run_n += 1; } else {
                if run_n > 0 { words.extend_from_slice(&[cand_start - run_w, run_n]); run_count += 1; }
                (run_w, run_n) = (w, 1);
            }
        }
        if run_n > 0 { words.extend_from_slice(&[cand_start - run_w, run_n]); run_count += 1; }
        let header_pos = words.len() as u32;
        let map_bits = mapped.map_or(0, |(_, _, mode)| 4 | (mode << 3));
        words.extend_from_slice(&[if tile.count > 0 { header_pos - tile.start } else { 0 }, header_pos - cand_start, run_count, space_code | map_bits]);
        if let Some((inv, tw, _)) = mapped { words.extend_from_slice(&[inv.0[0], inv.0[1], inv.0[2], inv.0[3], inv.0[4], inv.0[5], tw[0], tw[1]].map(|v| (v as f32).to_bits())); }
        (tile.start, tile.kind) = (header_pos, tile.kind | INK_PAINT);
    };
    if let Some((_, point_count)) = cov {
        let mut cap_word = vec![0u32; point_count as usize];
        for (i, &(cap, ..)) in ink_caps.iter().enumerate() { cap_word[cap as usize] = chords_base + i as u32 * 8; }
        let mut p_idx = 0usize;
        for tile in &mut out.tiles[tile_start..] {
            if (tile.kind & 15) == STROKE && (tile.kind & CONTINUE) != 0 { continue; }
            let key = (tile.tile[1], tile.tile[0]);
            while p_idx < touches.len() && (touches[p_idx].0[1], touches[p_idx].0[0]) < key { p_idx += 1; }
            let start = p_idx;
            while p_idx < touches.len() && (touches[p_idx].0[1], touches[p_idx].0[0]) == key { p_idx += 1; }
            push_tile(&mut out.words, tile, &mut touches[start..p_idx].iter().map(|&(_, cap)| cap_word[cap as usize]), None);
        }
    } else {
        let (mut smin, mut smax) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for &(a, b, _, _, reach) in &chords {
            for ax in 0..2 { (smin[ax], smax[ax]) = (smin[ax].min(a[ax].min(b[ax]) - reach), smax[ax].max(a[ax].max(b[ax]) + reach)); }
        }
        let scale_hint = source_map.map_or(scale, |m| m.1);
        let cell = (f64::from(TILE) / scale_hint.max(1e-6)).max((smax[0] - smin[0]).max(smax[1] - smin[1]) / 256.).max(1e-6);
        let half_diag = cell * std::f64::consts::FRAC_1_SQRT_2;
        let (mut src_bins, mut bmin, mut bmax) = (Vec::new(), [i32::MAX; 2], [i32::MIN; 2]);
        for (i, &(a, b, _, _, reach)) in chords.iter().enumerate() {
            let (w, d) = (chords_base + i as u32 * 8, [b[0] - a[0], b[1] - a[1]]);
            let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
            let u = if len > 0. { [d[0] / len, d[1] / len] } else { [1., 0.] };
            let b0 = [0, 1].map(|ax| ((a[ax].min(b[ax]) - reach - smin[ax]) / cell).floor().max(0.) as i32);
            let b1 = [0, 1].map(|ax| ((a[ax].max(b[ax]) + reach - smin[ax]) / cell).floor().max(0.) as i32);
            for by in b0[1]..=b1[1] {
                for bx in b0[0]..=b1[0] {
                    if segment_distance([smin[0] + (bx as f64 + 0.5) * cell, smin[1] + (by as f64 + 0.5) * cell], [a[0], a[1]], u, len) <= reach + half_diag {
                        src_bins.push(([bx, by], w));
                        for ax in 0..2 { (bmin[ax], bmax[ax]) = (bmin[ax].min([bx, by][ax]), bmax[ax].max([bx, by][ax])); }
                    }
                }
            }
        }
        src_bins.sort_unstable_by_key(|(b, w)| (b[1], b[0], *w));
        let affine_inv = source_map.is_none().then(|| frame_affine(frame).inverse().map(|m| (m, [0.; 2], 0))).flatten();
        let (mut cands, mut base_dot) = (Vec::new(), None);
        for tile in &mut out.tiles[tile_start..] {
            if (tile.kind & 15) == STROKE && (tile.kind & CONTINUE) != 0 { continue; }
            let mapped = source_map.map_or(affine_inv, |m| m.2(tile.tile)).filter(|(m, t, _)| m.0.iter().chain(t).all(|v| v.is_finite()));
            if let Some((inv, tw, mode)) = mapped && !src_bins.is_empty() {
                let (x0, x1) = (f64::from(tile.tile[0] * TILE) - 1., f64::from((tile.tile[0] + 1) * TILE) + 1.);
                let (y0, y1) = (f64::from(tile.tile[1] * TILE) - 1., f64::from((tile.tile[1] + 1) * TILE) + 1.);
                let (mut q0, mut q1, mut w0, mut w1) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2], f64::INFINITY, f64::NEG_INFINITY);
                for c in [[x0, y0], [x1, y0], [x0, y1], [x1, y1]] {
                    let (q, w) = map_ink_point(inv, tw, mode, c);
                    (w0, w1) = (w0.min(w), w1.max(w));
                    for ax in 0..2 { (q0[ax], q1[ax]) = (q0[ax].min(q[ax]), q1[ax].max(q[ax])); }
                }
                if mode != 0 && w0 <= 1e-12 && w1 >= -1e-12 { (q0, q1) = (smin, smax); }
                cands.clear();
                if q1[0] >= smin[0] && q1[1] >= smin[1] {
                    let [bx0, by0] = [0, 1].map(|ax| ((q0[ax] - smin[ax]) / cell).floor().clamp(bmin[ax] as f64, (bmax[ax] + 1) as f64) as i32);
                    let [bx1, by1] = [0, 1].map(|ax| ((q1[ax] - smin[ax]) / cell).floor().clamp((bmin[ax] - 1) as f64, bmax[ax] as f64) as i32);
                    for by in by0..=by1 {
                        let mut i = src_bins.partition_point(|&(b, _)| (b[1], b[0]) < (by, bx0));
                        while i < src_bins.len() && src_bins[i].0[1] == by && src_bins[i].0[0] <= bx1 { cands.push(src_bins[i].1); i += 1; }
                    }
                }
                cands.sort_unstable();
                cands.dedup();
                if cands.is_empty() {
                    let mid = map_ink_point(inv, tw, mode, [(x0 + x1) * 0.5, (y0 + y1) * 0.5]).0;
                    let dist = |a: [f64; 3], b: [f64; 3]| { let v = [b[0] - a[0], b[1] - a[1]]; let l = (v[0] * v[0] + v[1] * v[1]).sqrt(); segment_distance(mid, [a[0], a[1]], if l > 0. { [v[0] / l, v[1] / l] } else { [1., 0.] }, l) };
                    if let Some((i, _)) = chords.iter().enumerate().min_by(|(_, c1), (_, c2)| dist(c1.0, c1.1).total_cmp(&dist(c2.0, c2.1))) { cands.push(chords_base + i as u32 * 8); }
                }
                push_tile(&mut out.words, tile, &mut cands.iter().copied(), Some((inv, tw, mode)));
            } else {
                let dot_w = *base_dot.get_or_insert_with(|| {
                    let sp = push_stop(&mut out.words, 0., dot_ink.0, dot_ink.1);
                    let cp = out.words.len() as u32;
                    out.words.extend_from_slice(&[0, 0, 0, 0, 0, 0, cp - sp, 1 << 5]);
                    cp
                });
                push_tile(&mut out.words, tile, &mut std::iter::once(dot_w), None);
            }
        }
    }
    out.has_rich = true;
}

fn stroke<const COLLECT: bool>(out: &mut LevelGeometry, entry: u32, path: &PathItem, stroke: &Stroke, frame: &Frame, scratch: &mut Scratch, ink_caps: &mut Vec<(u32, u32, f64, bool)>) -> Option<(u32, u32)> {
    if frame.clip[0] >= frame.clip[2] || frame.clip[1] >= frame.clip[3] { return None; }
    if stroke.join != Join::Round || stroke.cap != Cap::Round || !frame.transform.is_identity() {
        let outline = path.stroke_outline(stroke, TOLERANCE / frame.max_scale());
        bin_rings(out, entry, FillRule::NonZero, outline.iter().map(|ring| ring.iter().map(|&p| frame.map(p))), frame.clip, &mut scratch.fill);
        return None;
    }
    let half = stroke.width * 0.5 * frame.scale;
    let Scratch { touches, solids, runs, centerline: line, .. } = scratch;
    touches.clear();
    solids.clear();
    let mut ink_params = Vec::new();
    let base = out.words.len() as u32;
    let mut point = 0u32;
    let mut segment_base = 0u32;
    for subpath in path.geometry.subpaths() {
        centerline::<COLLECT>(subpath, segment_base, stroke, half, frame, TOLERANCE, line, &mut ink_params);
        segment_base += subpath.segment_count() as u32;
        let first = point;
        for i in 0..line.len() {
            let (center, radius, _) = shifted_disk(line, i);
            out.words.extend_from_slice(&[(center[0] as f32).to_bits(), (center[1] as f32).to_bits(), (radius as f32).to_bits()]);
            point += 1;
        }
        if line.len() == 1 {
            out.words.extend_from_within(out.words.len() - 3..);
            point += 1;
            if COLLECT { ink_caps.push((first, u32::MAX, 0., false)); }
        } else if COLLECT {
            ink_caps.extend(ink_params.iter().enumerate().map(|(k, &(s, t, l))| (first + k as u32, s, t, l)));
        }
        for capsule in first..point - 1 { capsule_tiles(&out.words[(base + capsule * 3) as usize..], capsule, frame.clip, touches, solids); }
    }
    solids.sort_unstable_by_key(|t| (t[1], t[0]));
    solids.dedup();
    touches.sort_unstable_by_key(|(t, c)| (t[1], t[0], *c));
    let mut index = 0;
    while index < touches.len() {
        let tile = touches[index].0;
        runs.clear();
        while index < touches.len() && touches[index].0 == tile {
            let capsule = touches[index].1;
            match runs.last_mut() { Some((start, count)) if *start + *count == capsule => *count += 1, _ => runs.push((capsule, 1)) }
            index += 1;
        }
        if solids.binary_search_by_key(&(tile[1], tile[0]), |t| (t[1], t[0])).is_ok() {
            out.tiles.push(ItemTile { tile, entry, kind: SOLID, backdrop: 0, start: 0, count: 0 });
            continue;
        }
        let last = runs.len() - 1;
        for (i, &(start, count)) in runs.iter().enumerate() {
            out.tiles.push(ItemTile { tile, entry, kind: STROKE | if i < last { CONTINUE } else { 0 }, backdrop: 0, start: base + start * 3, count });
        }
    }
    Some((base, point))
}

#[expect(clippy::too_many_arguments, reason = "Centerline walk forwards subpath, segment base, stroke, half width, frame, tolerance and output buffers")]
fn centerline<const COLLECT: bool>(subpath: &Subpath, segment_base: u32, stroke: &Stroke, half: f64, frame: &Frame, tolerance: f64, points: &mut Vec<([f64; 2], [f64; 2])>, params: &mut Vec<(u32, f64, bool)>) {
    let width = |segment: u32, t: f64| stroke.profile.as_ref().map_or([half; 2], |p| p.at(segment, t).map(|f| f * half));
    points.clear();
    points.push((frame.map(subpath.anchor(0).point()), width(segment_base, 0.)));
    if COLLECT { params.clear(); }
    for (index, segment) in subpath.segments().enumerate() {
        let global = segment_base + index as u32;
        if COLLECT {
            let line = segment.is_line();
            stroke.flatten_segment(&segment.map(|p| frame.map(p)), global, tolerance, frame.scale, |p, t| { points.push((p, width(global, t))); params.push((global, t, line)); });
        } else {
            stroke.flatten_segment(&segment.map(|p| frame.map(p)), global, tolerance, frame.scale, |p, t| points.push((p, width(global, t))));
        }
    }
}

pub(crate) fn capsule(words: &[u32]) -> [f64; 8] {
    let [ax, ay, ra, bx, by, rb] = std::array::from_fn(|i| f64::from(f32::from_bits(words[i])));
    let d = [bx - ax, by - ay];
    let length = (d[0] * d[0] + d[1] * d[1]).sqrt();
    let u = if length > 0. { [d[0] / length, d[1] / length] } else { [1., 0.] };
    [ax, ay, u[0], u[1], length, ra, rb, 0.]
}
fn capsule_tiles(words: &[u32], index: u32, clip: [i32; 4], touches: &mut Vec<([i32; 2], u32)>, solids: &mut Vec<[i32; 2]>) {
    let c = capsule(words);
    let (start, u, length) = ([c[0], c[1]], [c[2], c[3]], c[4]);
    let reach = c[5].max(c[6]).max(0.5) + 1.;
    let end = [start[0] + u[0] * length, start[1] + u[1] * length];
    let lo = [start[0].min(end[0]) - reach, start[1].min(end[1]) - reach];
    let hi = [start[0].max(end[0]) + reach, start[1].max(end[1]) + reach];
    let t0 = [((lo[0] / f64::from(TILE)).floor() as i32).max(clip[0]), ((lo[1] / f64::from(TILE)).floor() as i32).max(clip[1])];
    let t1 = [((hi[0] / f64::from(TILE)).floor() as i32 + 1).min(clip[2]), ((hi[1] / f64::from(TILE)).floor() as i32 + 1).min(clip[3])];
    let half_diagonal = f64::from(TILE) * std::f64::consts::FRAC_1_SQRT_2;
    let wide = c[5].min(c[6]) > half_diagonal;
    for y in t0[1]..t1[1] {
        for x in t0[0]..t1[0] {
            let origin = [f64::from(x * TILE), f64::from(y * TILE)];
            let center = [origin[0] + 0.5 * f64::from(TILE), origin[1] + 0.5 * f64::from(TILE)];
            if segment_distance(center, start, u, length) > reach + half_diagonal { continue; }
            touches.push(([x, y], index));
            if wide && covers_tile(&c, origin) { solids.push([x, y]); }
        }
    }
}
fn segment_distance(p: [f64; 2], a: [f64; 2], u: [f64; 2], length: f64) -> f64 {
    let d = [p[0] - a[0], p[1] - a[1]];
    let t = (d[0] * u[0] + d[1] * u[1]).clamp(0., length);
    ((d[0] - u[0] * t).powi(2) + (d[1] - u[1] * t).powi(2)).sqrt()
}
pub(crate) fn capsule_distance(p: [f64; 2], c: &[f64; 8]) -> f64 {
    let (a, u, length, ra, rb) = ([c[0], c[1]], [c[2], c[3]], c[4], c[5].max(0.5), c[6].max(0.5));
    let d = [p[0] - a[0], p[1] - a[1]];
    let x = d[0] * u[0] + d[1] * u[1];
    let y = (d[0] * u[1] - d[1] * u[0]).abs();
    if length <= (ra - rb).abs() {
        return if ra >= rb { x.hypot(y) - ra } else { (x - length).hypot(y) - rb };
    }
    let s = (ra - rb) / length;
    let cos = (1. - s * s).max(0.).sqrt();
    let k = x * cos - y * s;
    if k < 0. { (x * x + y * y).sqrt() - ra }
    else if k > length * cos { ((x - length).powi(2) + y * y).sqrt() - rb }
    else { x * s + y * cos - ra }
}
fn covers_tile(c: &[f64; 8], origin: [f64; 2]) -> bool {
    if c[5].min(c[6]) < 0.5 { return false; }
    let side = f64::from(TILE);
    [[0., 0.], [side, 0.], [0., side], [side, side]].iter().all(|o| capsule_distance([origin[0] + o[0], origin[1] + o[1]], c) <= -0.5)
}
