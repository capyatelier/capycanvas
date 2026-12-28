use super::bent_gradient::BendField;
use super::material::{self, PlannedGradient};
use layer_core::authored::{
    Affine64, Image,
    text::{GradientBox, ImageSampling},
    vector::{
        Cap, DrawPlan, FillRule, ItemId, Join, Mask, MaskCache, MaskId, OutlineBudget, Paint,
        PaintEntry, PathGeometry, PathItem, PlanOp, Stroke, Style, Subpath, chain_stretch,
        map::PlaneMap, map_rings_through_chain, region, resolve_mask_rings, rings_bounds_opt,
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
pub(crate) const CUT_NONZERO: u32 = 1 << 5;
pub(crate) const CUT_EVEN_ODD: u32 = 2 << 5;
pub(crate) const GRADIENT_PAINT: u32 = 1 << 7;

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
pub(crate) struct Scratch { touches: Vec<([i32; 2], u32)>, solids: Vec<[i32; 2]>, runs: Vec<(u32, u32)>, centerline: Vec<([f64; 2], [f64; 2])> }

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
            fill(out, tile_entry, path, frame);
        } else if let Some(s) = stroke_ref {
            self::stroke(out, tile_entry, path, s, frame, scratch);
        }
        if is_grad {
            for tile in &mut out.tiles[tile_start..] {
                tile.kind |= GRADIENT_PAINT;
            }
        }
    }
    out.tiles.sort_by_key(|t| (t.tile[1], t.tile[0], t.entry));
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

fn polylines(path: &PathItem, frame: &Frame) -> Vec<Vec<[f64; 2]>> {
    let cull = frame.max_scale() > 1.;
    let (clip_lo, clip_hi) = clip_rect(frame.clip);
    path.geometry.subpaths().iter().map(|subpath| {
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

fn odd(value: f64) -> i64 { 2 * ((value - 1.) * 0.5).round() as i64 + 1 }
fn quantize(p: [f64; 2]) -> [i64; 2] { p.map(|v| odd(v.clamp(-1e12, 1e12) * UNITS)) }

struct FillBins { pieces: Vec<([i32; 2], [u32; 2])>, crossings: Vec<(i32, i64, i32)> }
fn clip_edge(bins: &mut FillBins, a: [i64; 2], b: [i64; 2], clip: [i32; 4]) {
    if clip[0] >= clip[2] || clip[1] >= clip[3] { return; }
    let [x0, y0] = a.map(|v| v as f64);
    let [dx, dy] = [(b[0] - a[0]) as f64, (b[1] - a[1]) as f64];
    let (lo_y, hi_y) = (a[1].min(b[1]), a[1].max(b[1]));
    let (lo_x, hi_x) = (a[0].min(b[0]), a[0].max(b[0]));
    let [cx0, cy0, cx1, cy1] = clip.map(|v| i64::from(v) * SPAN);
    if hi_y <= cy0 || lo_y >= cy1 { return; }
    let mut events: Vec<(f64, [i64; 2])> = Vec::new();
    let first_row = lo_y.div_euclid(SPAN) + 1;
    let last_row = (hi_y - 1).div_euclid(SPAN);
    for row in first_row.max(clip[1] as i64)..=last_row.min(clip[3] as i64) {
        let y = row * SPAN;
        let t = (y as f64 - y0) / dy;
        let x = odd(x0 + t * dx);
        if row < clip[3] as i64 {
            bins.crossings.push((row as i32, x, if dy < 0. { 1 } else { -1 }));
        }
        events.push((t, [x, y]));
    }
    if hi_x > cx0 && lo_x < cx1 {
        let first = lo_x.div_euclid(SPAN) + 1;
        let last = (hi_x - 1).div_euclid(SPAN);
        for column in first.max(clip[0] as i64)..=last.min(clip[2] as i64) {
            let x = column * SPAN;
            let t = (x as f64 - x0) / dx;
            events.push((t, [x, odd(y0 + t * dy)]));
        }
    }
    events.sort_by(|p, q| p.0.total_cmp(&q.0));
    let mut previous = a;
    for point in events.into_iter().map(|(_, p)| p).chain(std::iter::once(b)) {
        let mid = [(previous[0] + point[0]).div_euclid(2), (previous[1] + point[1]).div_euclid(2)];
        let tile = mid.map(|v| v.div_euclid(SPAN) as i32);
        if (clip[0]..clip[2]).contains(&tile[0]) && (clip[1]..clip[3]).contains(&tile[1]) {
            let origin = tile.map(|v| i64::from(v) * SPAN);
            let local = |p: [i64; 2]| [(p[0] - origin[0]).clamp(0, SPAN) as u32, (p[1] - origin[1]).clamp(0, SPAN) as u32];
            let [s, e] = [local(previous), local(point)];
            bins.pieces.push((tile, [s[0] | s[1] << 16, e[0] | e[1] << 16]));
        }
        previous = point;
    }
}

fn emit_fill(out: &mut LevelGeometry, entry: u32, rule: FillRule, mut bins: FillBins, columns: [i32; 2]) {
    bins.pieces.sort_by_key(|(tile, _)| (tile[1], tile[0]));
    bins.crossings.sort_unstable();
    let rows: std::collections::BTreeSet<i32> = bins.pieces.iter().map(|(t, _)| t[1]).chain(bins.crossings.iter().map(|c| c.0)).collect();
    let (mut piece, mut crossing) = (0usize, 0usize);
    let kind = if rule == FillRule::EvenOdd { EVEN_ODD } else { NONZERO };
    for row in rows {
        while crossing < bins.crossings.len() && bins.crossings[crossing].0 < row { crossing += 1; }
        while piece < bins.pieces.len() && bins.pieces[piece].0[1] < row { piece += 1; }
        let mut winding = 0;
        for column in columns[0]..columns[1] {
            let left = i64::from(column) * SPAN;
            while crossing < bins.crossings.len() && bins.crossings[crossing].0 == row && bins.crossings[crossing].1 < left {
                winding += bins.crossings[crossing].2;
                crossing += 1;
            }
            let start = out.words.len() as u32;
            while piece < bins.pieces.len() && bins.pieces[piece].0 == [column, row] { out.words.extend_from_slice(&bins.pieces[piece].1); piece += 1; }
            let count = (out.words.len() as u32 - start) / 2;
            let inside = if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 };
            if count > 0 { out.tiles.push(ItemTile { tile: [column, row], entry, kind, backdrop: winding, start, count }); }
            else if inside { out.tiles.push(ItemTile { tile: [column, row], entry, kind: SOLID, backdrop: winding, start, count: 0 }); }
        }
        while crossing < bins.crossings.len() && bins.crossings[crossing].0 == row { crossing += 1; }
    }
}

fn bin_rings(out: &mut LevelGeometry, entry: u32, rule: FillRule, rings: &[Vec<[f64; 2]>], clip: [i32; 4]) {
    let mut bins = FillBins { pieces: Vec::new(), crossings: Vec::new() };
    let mut bounds = [f64::INFINITY, f64::NEG_INFINITY];
    for ring in rings {
        let points: Vec<[i64; 2]> = ring.iter().map(|p| quantize(*p)).collect();
        for p in ring {
            bounds = [bounds[0].min(p[0]), bounds[1].max(p[0])];
        }
        for i in 0..points.len() {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            if a != b {
                clip_edge(&mut bins, a, b, clip);
            }
        }
    }
    if bounds[0] > bounds[1] {
        return;
    }
    let columns = [
        ((bounds[0] / f64::from(TILE)).floor() as i32).max(clip[0]),
        ((bounds[1] / f64::from(TILE)).floor() as i32 + 1).min(clip[2]),
    ];
    if columns[0] < columns[1] {
        emit_fill(out, entry, rule, bins, columns);
    }
}

fn fill(out: &mut LevelGeometry, entry: u32, path: &PathItem, frame: &Frame) {
    let lines = polylines(path, frame);
    bin_rings(out, entry, path.fill_rule, &lines, frame.clip);
}

fn fill_geometry(out: &mut LevelGeometry, entry: u32, geometry: &PathGeometry, rule: FillRule, frame: &Frame) {
    let cull = frame.max_scale() > 1.;
    let (clip_lo, clip_hi) = clip_rect(frame.clip);
    let lines: Vec<Vec<[f64; 2]>> = geometry
        .subpaths()
        .iter()
        .map(|subpath| {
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
        })
        .collect();
    bin_rings(out, entry, rule, &lines, frame.clip);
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
    if let Some(rings) = cache.get(&(box_mask, tolerance.to_bits())) {
        return rings_bounds_opt(rings);
    }
    let rings = resolve_mask_rings(plan, box_mask, tolerance, next_edge, cache, budget);
    rings_bounds_opt(&rings)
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
                    emit_plan_paint(&mut temp, plan, tile_entry, *mask, paint_stroke.as_ref(), opaque_direct, *suffix, frame, &mut scratch, &mut next_edge, &mut mask_cache, &mut budget);
                    if step_only && budget.incomplete {
                        out.incomplete_outline = true;
                        return out;
                    }
                    let word_base = out.words.len() as u32;
                    out.words.extend_from_slice(&temp.words);
                    let tiles: Vec<ItemTile> = temp.tiles.iter().map(|tile| ItemTile { start: if tile.count > 0 { tile.start + word_base } else { tile.start }, ..*tile }).collect();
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
            PlanOp::Image { binding, suffix, .. } => {
                let cur_seq = seq;
                seq = seq.saturating_add(1);
                let Some(b) = plan.bindings.get(binding.0 as usize) else {
                    continue;
                };
                let Some(aff) = plan.suffix_affine(*suffix) else {
                    continue;
                };
                let op_frame = Frame { transform: frame.transform.compose(aff), ..*frame };
                let level_from_local = Affine64([
                    op_frame.scale,
                    0.0,
                    0.0,
                    op_frame.scale,
                    op_frame.origin[0] * op_frame.scale,
                    op_frame.origin[1] * op_frame.scale,
                ])
                .compose(op_frame.transform);
                let fwd = level_from_local.compose(b.transform);
                let Some(inverse) = fwd.inverse() else {
                    continue;
                };
                let [iw, ih] = b.image.extent;
                if iw == 0 || ih == 0 {
                    continue;
                }
                let quad = vec![vec![
                    fwd.map([0.0, 0.0]),
                    fwd.map([f64::from(iw), 0.0]),
                    fwd.map([f64::from(iw), f64::from(ih)]),
                    fwd.map([0.0, f64::from(ih)]),
                ]];
                temp.tiles.clear();
                temp.words.clear();
                bin_rings(&mut temp, 0, FillRule::NonZero, &quad, frame.clip);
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
                        fill_geometry(&mut temp, 0, &cut_mask.geometry, cut_mask.rule, &cut_frame);
                    } else if let Some(cut_maps) = plan.suffix_maps(cut_mask.suffix) {
                        let base_tol = TOLERANCE / frame.max_scale().max(1e-6);
                        let rough_b = geometry_local_bounds(&cut_mask.geometry, base_tol);
                        let total_stretch = rough_b.map_or(1.0, |b| chain_stretch(&cut_maps, b));
                        let cut_tol = (base_tol / total_stretch.max(1.0)).max(1e-5);
                        let shape = region::flatten_geometry(&cut_mask.geometry, cut_mask.rule, |p| p, cut_tol, &mut next_edge);
                        let mut rings = region::normalize_shape(&shape.rings, shape.rule);
                        rings = map_rings_through_chain(&rings, &cut_maps, base_tol);
                        if !rings.is_empty() {
                            let mapped: Vec<Vec<[f64; 2]>> = rings
                                .iter()
                                .map(|ring| ring.points.iter().map(|&p| frame.map(p)).collect())
                                .collect();
                            bin_rings(&mut temp, 0, FillRule::NonZero, &mapped, frame.clip);
                        }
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

fn chain_is_simple(maps: &[PlaneMap], bounds: [f64; 4]) -> bool {
    let mut cur = bounds;
    for map in maps {
        if !region::map_is_simple_on(map, cur) {
            return false;
        }
        let [x0, y0, x1, y1] = cur;
        let span = (x1 - x0).abs().max((y1 - y0).abs()).max(1.0);
        let mapped = map.map_ring(
            &region::Ring::simple(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]),
            span / 32.0,
        );
        if let Some(next) = rings_bounds_opt(&[mapped]) {
            cur = next;
        }
    }
    true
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
            stroke(out, entry, &tmp, st, &op_frame, scratch);
            return;
        }
        if let Mask::Path { geometry, rule } = plan.mask(mask) {
            fill_geometry(out, entry, geometry, *rule, &op_frame);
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
        let rings = if opaque_direct
            && let Mask::ClosedStroke { mask: inner, stroke: st } = plan.mask(mask)
        {
            let base = resolve_mask_rings(plan, *inner, local_tol, next_edge, mask_cache, budget);
            region::stroke_rings_unjoined(&base, st, local_tol)
        } else {
            resolve_mask_rings(plan, mask, local_tol, next_edge, mask_cache, budget)
        };
        budget.visible = prev_vis;
        if !rings.is_empty() {
            let mapped: Vec<Vec<[f64; 2]>> = rings
                .iter()
                .map(|ring| ring.points.iter().map(|&p| op_frame.map(p)).collect())
                .collect();
            bin_rings(out, entry, FillRule::NonZero, &mapped, frame.clip);
        }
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
                if !mapped_rings.is_empty() {
                    let mapped: Vec<Vec<[f64; 2]>> = mapped_rings
                        .iter()
                        .map(|ring| ring.points.iter().map(|&p| frame.map(p)).collect())
                        .collect();
                    bin_rings(out, entry, FillRule::NonZero, &mapped, frame.clip);
                }
                return;
            }
        }
    }
    let initial = resolve_mask_rings(plan, mask, final_tol, next_edge, mask_cache, budget);
    if initial.is_empty() {
        return;
    }
    let base_rings = if let Some(b) = rings_bounds_opt(&initial) {
        let stretch = chain_stretch(&maps, b);
        if stretch > 1.25 {
            resolve_mask_rings(plan, mask, (final_tol / stretch).max(1e-5), next_edge, mask_cache, budget)
        } else {
            initial
        }
    } else {
        initial
    };
    let mapped_rings = map_rings_through_chain(&base_rings, &maps, final_tol);
    if !mapped_rings.is_empty() {
        let mapped: Vec<Vec<[f64; 2]>> = mapped_rings
            .iter()
            .map(|ring| ring.points.iter().map(|&p| frame.map(p)).collect())
            .collect();
        bin_rings(out, entry, FillRule::NonZero, &mapped, frame.clip);
    }
}

fn stroke(out: &mut LevelGeometry, entry: u32, path: &PathItem, stroke: &Stroke, frame: &Frame, scratch: &mut Scratch) {
    if frame.clip[0] >= frame.clip[2] || frame.clip[1] >= frame.clip[3] { return; }
    if stroke.join != Join::Round || stroke.cap != Cap::Round || !frame.transform.is_identity() {
        let outline: Vec<Vec<[f64; 2]>> = path
            .stroke_outline(stroke, TOLERANCE / frame.max_scale())
            .into_iter()
            .map(|ring| ring.into_iter().map(|p| frame.map(p)).collect())
            .collect();
        bin_rings(out, entry, FillRule::NonZero, &outline, frame.clip);
        return;
    }
    let half = stroke.width * 0.5 * frame.scale;
    let max_reach = (half * stroke.profile.as_ref().map_or(1., |p| p.max_factor())).max(0.5) + 1.;
    let (clip_lo, clip_hi) = clip_rect(frame.clip);
    let Scratch { touches, solids, runs, centerline: line } = scratch;
    touches.clear();
    solids.clear();
    let base = out.words.len() as u32;
    let mut point = 0u32;
    let mut segment_base = 0u32;
    for subpath in path.geometry.subpaths() {
        emit_subpath_stroke(subpath, segment_base, stroke, half, max_reach, frame, clip_lo, clip_hi, line, base, &mut point, out, touches, solids);
        segment_base += subpath.segment_count() as u32;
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
}

#[expect(clippy::too_many_arguments, reason = "Subpath stroke emission reuses caller scratch buffers and clip bounds")]
fn emit_subpath_stroke(
    subpath: &Subpath, segment_base: u32, stroke: &Stroke, half: f64, max_reach: f64, frame: &Frame,
    clip_lo: [f64; 2], clip_hi: [f64; 2], line: &mut Vec<([f64; 2], [f64; 2])>,
    base: u32, point: &mut u32, out: &mut LevelGeometry, touches: &mut Vec<([i32; 2], u32)>, solids: &mut Vec<[i32; 2]>,
) {
    let cull = frame.scale > 1.;
    let width = |segment: u32, t: f64| stroke.profile.as_ref().map_or([half; 2], |p| p.at(segment, t).map(|f| f * half));
    let flush = |line: &mut Vec<([f64; 2], [f64; 2])>, point: &mut u32, out: &mut LevelGeometry, touches: &mut Vec<([i32; 2], u32)>, solids: &mut Vec<[i32; 2]>| {
        if line.is_empty() { return; }
        let vertex = |i: usize| -> ([f64; 2], f64) {
            let (p, [left, right]) = line[i];
            let shift = (left - right) * 0.5;
            let center = if shift == 0. { p } else {
                let before = line[i.saturating_sub(1)].0;
                let after = line[(i + 1).min(line.len() - 1)].0;
                let d = [after[0] - before[0], after[1] - before[1]];
                let length = (d[0] * d[0] + d[1] * d[1]).sqrt();
                let normal = if length > 0. { [d[1] / length, -d[0] / length] } else { [0.; 2] };
                [p[0] + normal[0] * shift, p[1] + normal[1] * shift]
            };
            (center, (left + right) * 0.5)
        };
        if !cull {
            let first = *point;
            for i in 0..line.len() {
                let (center, radius) = vertex(i);
                out.words.extend_from_slice(&[(center[0] as f32).to_bits(), (center[1] as f32).to_bits(), (radius as f32).to_bits()]);
            }
            if line.len() == 1 {
                let word = [out.words[out.words.len() - 3], out.words[out.words.len() - 2], out.words[out.words.len() - 1]];
                out.words.extend_from_slice(&word);
                *point += 2;
                capsule_tiles(&out.words[(base + first * 3) as usize..], first, frame.clip, touches, solids);
            } else {
                *point += line.len() as u32;
                for i in 0..line.len() - 1 {
                    let capsule = first + i as u32;
                    capsule_tiles(&out.words[(base + capsule * 3) as usize..], capsule, frame.clip, touches, solids);
                }
            }
            line.clear();
            return;
        }
        if line.len() == 1 {
            let (center, radius) = vertex(0);
            let reach = radius.max(0.5) + 1.;
            if center[0] + reach >= clip_lo[0] && center[0] - reach <= clip_hi[0]
                && center[1] + reach >= clip_lo[1] && center[1] - reach <= clip_hi[1]
            {
                let capsule = *point;
                let word = [(center[0] as f32).to_bits(), (center[1] as f32).to_bits(), (radius as f32).to_bits()];
                out.words.extend_from_slice(&word);
                out.words.extend_from_slice(&word);
                *point += 2;
                capsule_tiles(&out.words[(base + capsule * 3) as usize..], capsule, frame.clip, touches, solids);
            }
            line.clear();
            return;
        }
        let mut last_emitted: Option<usize> = None;
        let mut prev = vertex(0);
        for i in 0..line.len() - 1 {
            let next = vertex(i + 1);
            let ((c0, r0), (c1, r1)) = (prev, next);
            prev = next;
            let reach = r0.max(r1).max(0.5) + 1.;
            if c0[0].max(c1[0]) + reach < clip_lo[0] || c0[0].min(c1[0]) - reach > clip_hi[0]
                || c0[1].max(c1[1]) + reach < clip_lo[1] || c0[1].min(c1[1]) - reach > clip_hi[1]
            {
                continue;
            }
            if last_emitted != Some(i) {
                out.words.extend_from_slice(&[(c0[0] as f32).to_bits(), (c0[1] as f32).to_bits(), (r0 as f32).to_bits()]);
                *point += 1;
            }
            let capsule = *point - 1;
            out.words.extend_from_slice(&[(c1[0] as f32).to_bits(), (c1[1] as f32).to_bits(), (r1 as f32).to_bits()]);
            *point += 1;
            last_emitted = Some(i + 1);
            capsule_tiles(&out.words[(base + capsule * 3) as usize..], capsule, frame.clip, touches, solids);
        }
        line.clear();
    };
    line.clear();
    if subpath.segment_count() == 0 {
        line.push((frame.map(subpath.anchor(0).point()), width(segment_base, 0.)));
        flush(line, point, out, touches, solids);
        return;
    }
    for (index, segment) in subpath.segments().enumerate() {
        let global = segment_base + index as u32;
        let mapped = segment.map(|p| frame.map(p));
        if cull {
            let b = segment_bounds(&mapped);
            if b[2] + max_reach < clip_lo[0] || b[0] - max_reach > clip_hi[0]
                || b[3] + max_reach < clip_lo[1] || b[1] - max_reach > clip_hi[1]
            {
                flush(line, point, out, touches, solids);
                continue;
            }
        }
        if line.is_empty() {
            line.push((mapped.from, width(global, 0.)));
        }
        stroke.flatten_segment(&mapped, global, TOLERANCE, frame.scale, |p, t| line.push((p, width(global, t))));
    }
    flush(line, point, out, touches, solids);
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
