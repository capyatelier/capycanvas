use super::{
    FillRule, Join, PathGeometry, Segment, Stroke,
    outline::{add, arc, cross, dot, left_of, sub, unit},
};
use crate::authored::text::{OutlineContour, OutlineSegment, TextOutline};
use i_overlay::core::edge_data::{EdgeDataMerge, OverlayEdgeData};
use i_overlay::core::edge_overlay::{EdgeOverlay, InputEdge};
use i_overlay::core::fill_rule::FillRule as OverlayFillRule;
use i_overlay::core::overlay::{ContourDirection, ShapeType};
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::i_float::int::point::IntPoint;
use i_overlay::segm::boolean::ShapeCountBoolean;
use std::sync::Arc;

pub const LAYOUT_TOLERANCE: f64 = 0.35;
const DEFAULT_SCALE: f64 = 65536.0;
const SAFE_SPAN: f64 = (1i64 << 61) as f64;
const COORD_BOUND: f64 = ((1i64 << 60) * 3) as f64;

#[derive(Clone, Debug, PartialEq)]
pub struct Ring {
    pub points: Vec<[f64; 2]>,
    pub edge_ids: Vec<u32>,
}

impl Ring {
    pub fn new(points: Vec<[f64; 2]>, edge_ids: Vec<u32>) -> Self {
        Self { points, edge_ids }
    }

    pub fn simple(points: Vec<[f64; 2]>) -> Self {
        let len = points.len();
        Self { points, edge_ids: vec![0; len] }
    }

    pub fn map_affine(&self, affine: super::Affine64) -> Self {
        self.map_affine_offset(affine, 0)
    }

    fn map_affine_offset(&self, affine: super::Affine64, edge_offset: u32) -> Self {
        let mirrored = mirrors(affine);
        let n = self.points.len();
        let shift_id = |id: u32| if id == 0 { 0 } else { id.wrapping_add(edge_offset).max(1) };
        let edge_ids = if self.edge_ids.len() == n {
            (0..n).map(|i| shift_id(self.edge_ids[if mirrored { n - 1 - i } else { i }])).collect()
        } else {
            vec![0; n]
        };
        Self { points: self.mapped_points(affine, mirrored).collect(), edge_ids }
    }

    #[inline]
    fn mapped_points(&self, affine: super::Affine64, reversed: bool) -> impl ExactSizeIterator<Item = [f64; 2]> {
        let n = self.points.len();
        (0..n).map(move |i| affine.map(self.points[if reversed && i > 0 { n - i } else { i }]))
    }

    pub fn signed_area(&self) -> f64 {
        let n = self.points.len();
        if n < 3 {
            return 0.0;
        }
        let mut sum = 0.0;
        for i in 0..n {
            let a = self.points[i];
            let b = self.points[(i + 1) % n];
            sum += a[0] * b[1] - b[0] * a[1];
        }
        sum * 0.5
    }

    fn bounds(&self) -> Option<[f64; 4]> {
        let mut b: Option<[f64; 4]> = None;
        for &p in &self.points {
            if !p[0].is_finite() || !p[1].is_finite() {
                return None;
            }
            b = Some(match b {
                Some([x0, y0, x1, y1]) => [x0.min(p[0]), y0.min(p[1]), x1.max(p[0]), y1.max(p[1])],
                None => [p[0], p[1], p[0], p[1]],
            });
        }
        b
    }
}

fn mirrors(affine: super::Affine64) -> bool {
    affine.mirror() != [1.; 2]
}

#[derive(Debug)]
pub struct NormalizedRings { rings: Vec<Ring>, bounds: [f64; 4], pub(super) last_edge: u32 }

impl NormalizedRings {
    fn new(rings: Vec<Ring>) -> Option<Self> {
        let bounds = rings_bounds(&rings)?;
        let last_edge = rings.iter().flat_map(|ring| &ring.edge_ids).copied().max().unwrap_or(0);
        Some(Self { rings, bounds, last_edge })
    }
}

#[derive(Clone, Debug)]
pub struct PlacedRings { pub(super) shape: Arc<NormalizedRings>, pub(super) transform: super::Affine64, pub(super) edge_offset: u32 }

impl PlacedRings {
    pub(super) fn in_place(rings: Vec<Ring>) -> Option<Self> {
        Some(Self { shape: Arc::new(NormalizedRings::new(rings)?), transform: Default::default(), edge_offset: 0 })
    }

    pub fn rings(&self) -> impl Iterator<Item = Ring> {
        self.shape.rings.iter().map(|ring| ring.map_affine_offset(self.transform, self.edge_offset))
    }

    #[inline]
    pub fn contours(&self, outer: super::Affine64) -> impl Iterator<Item = impl ExactSizeIterator<Item = [f64; 2]>> {
        let (affine, reversed) = (outer.compose(self.transform), mirrors(self.transform));
        self.shape.rings.iter().map(move |ring| ring.mapped_points(affine, reversed))
    }

    fn reach(&self) -> [f64; 4] {
        let [x0, y0, x1, y1] = self.transform.map_bounds(self.shape.bounds);
        [x0 - MEETING_DISTANCE, y0 - MEETING_DISTANCE, x1 + MEETING_DISTANCE, y1 + MEETING_DISTANCE]
    }

    fn edges_in(&self, room: [f64; 4]) -> Vec<[[f64; 2]; 2]> {
        let mut edges = Vec::new();
        for mut points in self.contours(Default::default()) {
            let Some(first) = points.next() else { continue };
            let mut from = first;
            for to in points.chain([first]) {
                if boxes_touch(edge_box([from, to]), room) { edges.push([from, to]); }
                from = to;
            }
        }
        edges
    }

    fn covers_a_ring_of(&self, other: &Self) -> bool {
        let Some(inverse) = self.transform.inverse() else { return true };
        let local = inverse.compose(other.transform);
        other.shape.rings.iter().filter_map(|ring| ring.points.first()).any(|&p| point_in_rings(local.map(p), &self.shape.rings))
    }

    fn meets(&self, other: &Self) -> bool {
        let (a, b) = (self.reach(), other.reach());
        let room = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
        let (ours, theirs) = (self.edges_in(room), other.edges_in(room));
        ours.len() * theirs.len() > COMPARED_EDGES
            || ours.iter().any(|&a| theirs.iter().any(|&b| edges_meet(a, b)))
            || self.covers_a_ring_of(other)
            || other.covers_a_ring_of(self)
    }
}

const MEETING_DISTANCE: f64 = 2.0 / DEFAULT_SCALE;
const COMPARED_EDGES: usize = 4096;

fn boxes_touch(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

fn edge_box([a, b]: [[f64; 2]; 2]) -> [f64; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])]
}

fn edges_meet(a: [[f64; 2]; 2], b: [[f64; 2]; 2]) -> bool {
    let [x0, y0, x1, y1] = edge_box(a);
    let near = [x0 - MEETING_DISTANCE, y0 - MEETING_DISTANCE, x1 + MEETING_DISTANCE, y1 + MEETING_DISTANCE];
    let apart = |[from, to]: [[f64; 2]; 2], ends: [[f64; 2]; 2]| {
        let along = sub(to, from);
        let [p, q] = ends.map(|end| cross(along, sub(end, from)));
        let least = MEETING_DISTANCE * along[0].hypot(along[1]);
        p.min(q) > least || p.max(q) < -least
    };
    boxes_touch(near, edge_box(b)) && !apart(a, b) && !apart(b, a)
}

#[derive(Clone, Debug, PartialEq)]
pub struct DirectedShape {
    pub rings: Vec<Ring>,
    pub rule: FillRule,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct EdgeTag(u32);

impl OverlayEdgeData for EdgeTag {
    type Store = ();

    fn merge(ctx: EdgeDataMerge<ShapeCountBoolean, Self>, _: &mut Self::Store) -> Self {
        if ctx.lhs_data == ctx.rhs_data {
            return ctx.lhs_data;
        }
        if ctx.lhs_count.subj == 0 && ctx.lhs_count.clip == 0 {
            return ctx.rhs_data;
        }
        if ctx.rhs_count.subj == 0 && ctx.rhs_count.clip == 0 {
            return ctx.lhs_data;
        }
        EdgeTag(0)
    }
}

struct Grid {
    origin: [f64; 2],
    scale: f64,
    inv_scale: f64,
}

impl Grid {
    fn from_bounds(bounds: [f64; 4]) -> Option<Self> {
        if !bounds.iter().all(|v| v.is_finite()) || bounds[0] > bounds[2] || bounds[1] > bounds[3] {
            return None;
        }
        let ox = (bounds[0] * 0.5 + bounds[2] * 0.5).round();
        let oy = (bounds[1] * 0.5 + bounds[3] * 0.5).round();
        if !ox.is_finite() || !oy.is_finite() {
            return None;
        }
        let hx = (bounds[2] - ox).abs().max((bounds[0] - ox).abs());
        let hy = (bounds[3] - oy).abs().max((bounds[1] - oy).abs());
        let half = hx.max(hy);
        if !half.is_finite() {
            return None;
        }
        let mut scale = DEFAULT_SCALE;
        while half * scale > SAFE_SPAN {
            scale *= 0.5;
            if scale == 0.0 || !scale.is_finite() {
                return None;
            }
        }
        Some(Self { origin: [ox, oy], scale, inv_scale: 1.0 / scale })
    }

    fn quantize(&self, p: [f64; 2]) -> Option<IntPoint<i64>> {
        let qx = ((p[0] - self.origin[0]) * self.scale).round();
        let qy = ((p[1] - self.origin[1]) * self.scale).round();
        if !qx.is_finite() || !qy.is_finite() || qx.abs() > COORD_BOUND || qy.abs() > COORD_BOUND {
            return None;
        }
        Some(IntPoint::new(qx as i64, qy as i64))
    }

    fn unquantize(&self, p: IntPoint<i64>) -> [f64; 2] {
        [
            self.origin[0] + (p.x as f64) * self.inv_scale,
            self.origin[1] + (p.y as f64) * self.inv_scale,
        ]
    }
}

fn overlay_fill_rule(rule: FillRule) -> OverlayFillRule {
    match rule {
        FillRule::NonZero => OverlayFillRule::NonZero,
        FillRule::EvenOdd => OverlayFillRule::EvenOdd,
    }
}

pub fn rings_bounds(rings: &[Ring]) -> Option<[f64; 4]> {
    let mut out: Option<[f64; 4]> = None;
    for ring in rings {
        let rb = ring.bounds()?;
        out = Some(match out {
            Some([x0, y0, x1, y1]) => [x0.min(rb[0]), y0.min(rb[1]), x1.max(rb[2]), y1.max(rb[3])],
            None => rb,
        });
    }
    out
}

fn add_rings(
    overlay: &mut EdgeOverlay<i64, EdgeTag>,
    grid: &Grid,
    rings: &[Ring],
    kind: ShapeType,
) -> bool {
    let mut quantized: Vec<(IntPoint<i64>, u32)> = Vec::new();
    for ring in rings {
        let n = ring.points.len();
        if n < 3 {
            continue;
        }
        let has_ids = ring.edge_ids.len() == n;
        quantized.clear();
        for i in 0..n {
            let Some(q) = grid.quantize(ring.points[i]) else {
                return false;
            };
            let id = if has_ids { ring.edge_ids[i] } else { 0 };
            if quantized.last().is_some_and(|&(prev, _)| prev == q) {
                if let Some(last) = quantized.last_mut() {
                    last.1 = id;
                }
            } else {
                quantized.push((q, id));
            }
        }
        if quantized.len() > 1 && quantized[0].0 == quantized[quantized.len() - 1].0 {
            quantized.pop();
        }
        if quantized.len() < 3 {
            continue;
        }
        let m = quantized.len();
        for i in 0..m {
            let (a, id) = quantized[i];
            let (b, _) = quantized[(i + 1) % m];
            if a != b {
                overlay.add_edge(InputEdge { a, b, data: EdgeTag(id) }, kind);
            }
        }
    }
    true
}

fn run_overlay(
    grid: &Grid,
    subj: &[Ring],
    clip: &[Ring],
    op: OverlayRule,
    rule: FillRule,
) -> Vec<Ring> {
    let cap: usize = subj.iter().chain(clip.iter()).map(|r| r.points.len()).sum();
    if cap < 3 {
        return Vec::new();
    }
    let mut overlay = EdgeOverlay::<i64, EdgeTag>::new(cap);
    overlay.options.min_output_area = 0;
    overlay.options.preserve_output_collinear = false;
    overlay.options.output_direction = ContourDirection::CounterClockwise;
    if !add_rings(&mut overlay, grid, subj, ShapeType::Subject) {
        return Vec::new();
    }
    if !clip.is_empty() && !add_rings(&mut overlay, grid, clip, ShapeType::Clip) {
        return Vec::new();
    }
    let shapes = overlay.build_vector_shapes(op, overlay_fill_rule(rule));
    let mut out = Vec::new();
    for shape in shapes {
        for contour in shape {
            if contour.len() < 3 {
                continue;
            }
            let mut points = Vec::with_capacity(contour.len());
            let mut edge_ids = Vec::with_capacity(contour.len());
            for edge in contour {
                points.push(grid.unquantize(edge.a));
                edge_ids.push(edge.data.0);
            }
            out.push(Ring { points, edge_ids });
        }
    }
    out
}

pub fn normalize_shape(rings: &[Ring], rule: FillRule) -> Vec<Ring> {
    let Some(bounds) = rings_bounds(rings) else {
        return Vec::new();
    };
    let Some(grid) = Grid::from_bounds(bounds) else {
        return Vec::new();
    };
    run_overlay(&grid, rings, &[], OverlayRule::Subject, rule)
}

fn find_root(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

pub(super) fn union_components(boxes: &[[f64; 4]]) -> Vec<Vec<usize>> {
    components_that_meet(boxes, |_, _| true)
}

fn components_that_meet(boxes: &[[f64; 4]], meet: impl Fn(usize, usize) -> bool) -> Vec<Vec<usize>> {
    let n = boxes.len();
    if n == 0 {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_unstable_by(|&a, &b| boxes[a][0].total_cmp(&boxes[b][0]));
    let mut parent: Vec<usize> = (0..n).collect();
    let mut active: Vec<usize> = Vec::new();
    for idx in order {
        let bx = boxes[idx];
        active.retain(|&other| boxes[other][2] >= bx[0]);
        let mut ra = find_root(&mut parent, idx);
        for &other in &active {
            let ob = boxes[other];
            if ob[1] <= bx[3] && bx[1] <= ob[3] {
                let rb = find_root(&mut parent, other);
                if ra != rb && meet(idx, other) {
                    parent[rb] = ra;
                    ra = find_root(&mut parent, idx);
                }
            }
        }
        active.push(idx);
    }
    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); n];
    for i in 0..n {
        let root = find_root(&mut parent, i);
        groups[root].push(i);
    }
    groups.into_iter().filter(|g| !g.is_empty()).collect()
}

pub fn union_normalized(shapes: &[Vec<Ring>]) -> Vec<Ring> {
    let placed = shapes.iter().filter_map(|rings| PlacedRings::in_place(rings.clone())).collect();
    union_placed(placed).iter().flat_map(PlacedRings::rings).collect()
}

pub(super) fn union_placed(shapes: Vec<PlacedRings>) -> Vec<PlacedRings> {
    let boxes: Vec<[f64; 4]> = shapes.iter().map(PlacedRings::reach).collect();
    components_that_meet(&boxes, |a, b| shapes[a].meets(&shapes[b])).into_iter().filter_map(|group| {
        if let [alone] = group[..] { return Some(shapes[alone].clone()); }
        let rings: Vec<Ring> = group.iter().flat_map(|&index| shapes[index].rings()).collect();
        PlacedRings::in_place(normalize_shape(&rings, FillRule::NonZero))
    }).collect()
}

pub fn union_shapes(shapes: &[DirectedShape]) -> Vec<Ring> {
    let normalized: Vec<Vec<Ring>> = shapes
        .iter()
        .map(|shape| normalize_shape(&shape.rings, shape.rule))
        .filter(|rings| !rings.is_empty())
        .collect();
    union_normalized(&normalized)
}

pub(super) fn point_in_ring(p: [f64; 2], ring: &Ring) -> bool {
    let n = ring.points.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    for i in 0..n {
        let a = ring.points[i];
        let b = ring.points[(i + 1) % n];
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if p[0] < x {
                inside = !inside;
            }
        }
    }
    inside
}

pub fn point_in_rings(p: [f64; 2], rings: &[Ring]) -> bool {
    rings.iter().fold(false, |inside, ring| inside ^ point_in_ring(p, ring))
}

fn group_normalized_shapes(rings: &[Ring]) -> Vec<Vec<usize>> {
    let mut outers: Vec<(usize, f64, [f64; 4])> = Vec::new();
    let mut holes: Vec<usize> = Vec::new();
    for (idx, ring) in rings.iter().enumerate() {
        let Some(bounds) = ring.bounds() else {
            continue;
        };
        let area = ring.signed_area();
        if area >= 0.0 {
            outers.push((idx, area, bounds));
        } else {
            holes.push(idx);
        }
    }
    if outers.is_empty() {
        return if holes.is_empty() { Vec::new() } else { vec![holes] };
    }
    let mut groups: Vec<Vec<usize>> = outers.iter().map(|&(idx, _, _)| vec![idx]).collect();
    if outers.len() == 1 {
        groups[0].extend(holes);
        return groups;
    }
    for hole_idx in holes {
        let Some(&pt) = rings[hole_idx].points.first() else {
            continue;
        };
        let mut best: Option<(usize, f64)> = None;
        for (gi, &(outer_idx, area, b)) in outers.iter().enumerate() {
            if pt[0] >= b[0]
                && pt[0] <= b[2]
                && pt[1] >= b[1]
                && pt[1] <= b[3]
                && point_in_ring(pt, &rings[outer_idx])
                && best.is_none_or(|(_, best_area)| area < best_area)
            {
                best = Some((gi, area));
            }
        }
        if let Some((gi, _)) = best {
            groups[gi].push(hole_idx);
        } else {
            groups.push(vec![hole_idx]);
        }
    }
    groups
}

fn reverse_ring(ring: &mut Ring) {
    let n = ring.points.len();
    if n < 2 {
        return;
    }
    ring.points.reverse();
    if ring.edge_ids.len() == n {
        let mut reversed_ids = Vec::with_capacity(n);
        for i in (0..n).rev() {
            reversed_ids.push(ring.edge_ids[(i + n - 1) % n]);
        }
        ring.edge_ids = reversed_ids;
    }
}

pub fn map_is_simple_on(map: &super::map::PlaneMap, bounds: [f64; 4]) -> bool {
    match map {
        super::map::PlaneMap::Affine(_) => true,
        super::map::PlaneMap::Perspective(h) => {
            let [x0, y0, x1, y1] = bounds;
            [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
                .iter()
                .all(|&p| h.weight(p) >= h.least)
        }
        super::map::PlaneMap::Patches(_) => map.one_to_one(bounds),
    }
}

pub fn map_region(rings: &[Ring], map: &super::map::PlaneMap, tolerance: f64) -> Vec<Ring> {
    if rings.is_empty() {
        return Vec::new();
    }
    if let super::map::PlaneMap::Affine(affine) = map {
        return rings.iter().map(|r| r.map_affine(*affine)).collect();
    }
    let tol = tolerance.max(1e-4);
    if let Some(bounds) = rings_bounds(rings)
        && map_is_simple_on(map, bounds)
    {
        let mut out = Vec::with_capacity(rings.len());
        for ring in rings {
            let orig_area = ring.signed_area();
            let mut mapped = map.map_ring(ring, tol);
            if mapped.points.len() >= 3 {
                if orig_area * mapped.signed_area() < 0.0 {
                    reverse_ring(&mut mapped);
                }
                out.push(mapped);
            }
        }
        return out;
    }
    let groups = group_normalized_shapes(rings);
    let mut normalized_parts: Vec<Vec<Ring>> = Vec::with_capacity(groups.len());
    for group in groups {
        let mut mapped_group = Vec::with_capacity(group.len());
        for idx in group {
            let mapped = map.map_ring(&rings[idx], tol);
            if mapped.points.len() >= 3 {
                mapped_group.push(mapped);
            }
        }
        if !mapped_group.is_empty() {
            let norm = normalize_shape(&mapped_group, FillRule::NonZero);
            if !norm.is_empty() {
                normalized_parts.push(norm);
            }
        }
    }
    union_normalized(&normalized_parts)
}

struct OutlineCacheEntry {
    _contours: Arc<[OutlineContour]>,
    shape: Option<Arc<NormalizedRings>>,
    bytes: usize,
    used: u64,
}

#[derive(Default)]
struct OutlineCache {
    entries: std::collections::HashMap<(usize, FillRule, i32), OutlineCacheEntry>,
    total_bytes: usize,
    clock: u64,
    #[cfg(test)]
    hits: u64,
    #[cfg(test)]
    misses: u64,
}

const OUTLINE_CACHE_BYTES: usize = 16 * 1024 * 1024;
const OUTLINE_CACHE_ENTRIES: usize = 4096;

static OUTLINE_CACHE: std::sync::LazyLock<std::sync::Mutex<OutlineCache>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(OutlineCache::default()));

fn rings_memory_bytes(rings: &[Ring]) -> usize {
    rings.iter().map(|r| r.points.len() * 16 + r.edge_ids.len() * 4 + 48).sum::<usize>() + 64
}

fn contours_memory_bytes(contours: &[OutlineContour]) -> usize {
    contours.iter().map(|contour| size_of_val(contour) + size_of_val(&*contour.segments)).sum()
}

pub(super) fn normalized_outline(outline: &TextOutline, max_scale: f64) -> Option<Arc<NormalizedRings>> {
    let bucket = max_scale.max(2.0f64.powi(-16)).log2().ceil().clamp(-16.0, 24.0) as i32;
    let key = (Arc::as_ptr(&outline.contours) as *const () as usize, outline.rule, bucket);
    {
        let mut cache = OUTLINE_CACHE.lock().unwrap();
        let next_clock = cache.clock + 1;
        if let Some(shape) = cache.entries.get_mut(&key).map(|entry| {
            entry.used = next_clock;
            entry.shape.clone()
        }) {
            cache.clock = next_clock;
            #[cfg(test)] { cache.hits += 1; }
            return shape;
        }
    }
    let tol = (0.25 / 2.0f64.powi(bucket)).clamp(1e-6, 0.25);
    let mut next_edge = 1u32;
    let shape = flatten_outline(outline, |p| p, tol, &mut next_edge);
    let shape = NormalizedRings::new(normalize_shape(&shape.rings, shape.rule)).map(Arc::new);
    let bytes = shape.as_ref().map_or(0, |shape| rings_memory_bytes(&shape.rings)) + contours_memory_bytes(&outline.contours);
    let mut cache = OUTLINE_CACHE.lock().unwrap();
    #[cfg(test)] { cache.misses += 1; }
    if bytes <= OUTLINE_CACHE_BYTES {
        if let Some(old) = cache.entries.remove(&key) {
            cache.total_bytes = cache.total_bytes.saturating_sub(old.bytes);
        }
        while (cache.total_bytes + bytes > OUTLINE_CACHE_BYTES || cache.entries.len() >= OUTLINE_CACHE_ENTRIES)
            && let Some(oldest) = cache.entries.iter().min_by_key(|(_, e)| e.used).map(|(k, _)| *k)
        {
            if let Some(removed) = cache.entries.remove(&oldest) {
                cache.total_bytes = cache.total_bytes.saturating_sub(removed.bytes);
            }
        }
        cache.clock += 1;
        let used = cache.clock;
        cache.total_bytes += bytes;
        cache.entries.insert(key, OutlineCacheEntry { _contours: outline.contours.clone(), shape: shape.clone(), bytes, used });
    }
    shape
}

pub fn intersect_regions(subject: &[Ring], cut: &[Ring], cut_rule: FillRule) -> Vec<Ring> {
    if subject.is_empty() || cut.is_empty() {
        return Vec::new();
    }
    let norm_cut = normalize_shape(cut, cut_rule);
    let (Some(sb), Some(cb)) = (rings_bounds(subject), rings_bounds(&norm_cut)) else {
        return Vec::new();
    };
    if sb[0] > cb[2] || cb[0] > sb[2] || sb[1] > cb[3] || cb[1] > sb[3] {
        return Vec::new();
    }
    let merged = [
        sb[0].min(cb[0]),
        sb[1].min(cb[1]),
        sb[2].max(cb[2]),
        sb[3].max(cb[3]),
    ];
    let Some(grid) = Grid::from_bounds(merged) else {
        return Vec::new();
    };
    run_overlay(&grid, subject, &norm_cut, OverlayRule::Intersect, FillRule::NonZero)
}

pub fn difference_regions(subject: &[Ring], cut: &[Ring], cut_rule: FillRule) -> Vec<Ring> {
    if subject.is_empty() {
        return Vec::new();
    }
    if cut.is_empty() {
        return subject.to_vec();
    }
    let norm_storage;
    let clip = if cut_rule == FillRule::NonZero {
        cut
    } else {
        norm_storage = normalize_shape(cut, cut_rule);
        &norm_storage
    };
    let (Some(sb), Some(cb)) = (rings_bounds(subject), rings_bounds(clip)) else {
        return subject.to_vec();
    };
    if sb[0] > cb[2] || cb[0] > sb[2] || sb[1] > cb[3] || cb[1] > sb[3] {
        return subject.to_vec();
    }
    let merged = [
        sb[0].min(cb[0]),
        sb[1].min(cb[1]),
        sb[2].max(cb[2]),
        sb[3].max(cb[3]),
    ];
    let Some(grid) = Grid::from_bounds(merged) else {
        return subject.to_vec();
    };
    run_overlay(&grid, subject, clip, OverlayRule::Difference, FillRule::NonZero)
}

fn next_edge_id(counter: &mut u32) -> u32 {
    let id = (*counter).max(1);
    *counter = id.wrapping_add(1).max(1);
    id
}

fn push_point(points: &mut Vec<[f64; 2]>, edge_ids: &mut Vec<u32>, pt: [f64; 2], edge_id: u32) {
    if let Some(&last) = points.last()
        && (pt[0] - last[0]).abs() <= 1e-12
        && (pt[1] - last[1]).abs() <= 1e-12
    {
        return;
    }
    points.push(pt);
    edge_ids.push(edge_id);
}

fn finish_contour(
    mut points: Vec<[f64; 2]>,
    mut edge_ids: Vec<u32>,
    next_edge: &mut u32,
) -> Option<Ring> {
    if points.len() < 2 {
        return None;
    }
    let first = points[0];
    let last = points[points.len() - 1];
    if (last[0] - first[0]).abs() <= 1e-12 && (last[1] - first[1]).abs() <= 1e-12 {
        points.pop();
    } else {
        edge_ids.push(next_edge_id(next_edge));
    }
    if points.len() < 3 || edge_ids.len() != points.len() {
        return None;
    }
    Some(Ring { points, edge_ids })
}

pub fn flatten_outline(
    outline: &TextOutline,
    transform: impl Fn([f64; 2]) -> [f64; 2],
    tolerance: f64,
    next_edge: &mut u32,
) -> DirectedShape {
    let tol = tolerance.max(1e-6);
    let mut rings = Vec::with_capacity(outline.contours.len());
    for contour in outline.contours.iter() {
        let start = transform([f64::from(contour.start[0]), f64::from(contour.start[1])]);
        let mut points = vec![start];
        let mut edge_ids = Vec::new();
        let mut cur = start;
        for seg in contour.segments.iter() {
            let eid = next_edge_id(next_edge);
            match *seg {
                OutlineSegment::Line(to) => {
                    let q = transform([f64::from(to[0]), f64::from(to[1])]);
                    push_point(&mut points, &mut edge_ids, q, eid);
                    cur = q;
                }
                OutlineSegment::Cubic(c0, c1, to) => {
                    let p1 = transform([f64::from(c0[0]), f64::from(c0[1])]);
                    let p2 = transform([f64::from(c1[0]), f64::from(c1[1])]);
                    let p3 = transform([f64::from(to[0]), f64::from(to[1])]);
                    let s = Segment { from: cur, control: [p1, p2], to: p3 };
                    s.flatten(tol, |p, _| push_point(&mut points, &mut edge_ids, p, eid));
                    cur = p3;
                }
            }
        }
        if let Some(ring) = finish_contour(points, edge_ids, next_edge) {
            rings.push(ring);
        }
    }
    DirectedShape { rings, rule: outline.rule }
}

pub fn flatten_geometry(
    geometry: &PathGeometry,
    rule: FillRule,
    transform: impl Fn([f64; 2]) -> [f64; 2],
    tolerance: f64,
    next_edge: &mut u32,
) -> DirectedShape {
    let tol = tolerance.max(1e-6);
    let mut rings = Vec::with_capacity(geometry.subpaths().len());
    for subpath in geometry.subpaths() {
        let start = transform(subpath.anchor(0).point());
        let mut points = vec![start];
        let mut edge_ids = Vec::new();
        for seg in subpath.segments() {
            let eid = next_edge_id(next_edge);
            let mapped = seg.map(&transform);
            mapped.flatten(tol, |p, _| push_point(&mut points, &mut edge_ids, p, eid));
        }
        if let Some(ring) = finish_contour(points, edge_ids, next_edge) {
            rings.push(ring);
        }
    }
    DirectedShape { rings, rule }
}

fn clean_ring_for_stroke(ring: &Ring) -> (Vec<[f64; 2]>, Vec<u32>) {
    let n = ring.points.len();
    let has_ids = ring.edge_ids.len() == n;
    let mut pts = Vec::with_capacity(n);
    let mut ids = Vec::with_capacity(n);
    for i in 0..n {
        let p = ring.points[i];
        if !p[0].is_finite() || !p[1].is_finite() {
            return (Vec::new(), Vec::new());
        }
        let id = if has_ids { ring.edge_ids[i] } else { 0 };
        if pts.last().is_some_and(|&prev| sub(p, prev).iter().all(|v| v.abs() < 1e-9)) {
            if let Some(last) = ids.last_mut() {
                *last = id;
            }
        } else {
            pts.push(p);
            ids.push(id);
        }
    }
    while pts.len() > 1 && sub(pts[0], pts[pts.len() - 1]).iter().all(|v| v.abs() < 1e-9) {
        pts.pop();
        ids.pop();
    }
    (pts, ids)
}

fn stroke_ring_pieces(ring: &Ring, stroke: &Stroke, r: f64, tol: f64, out: &mut Vec<Ring>) {
    let (pts, ids) = clean_ring_for_stroke(ring);
    let n = pts.len();
    if n < 2 {
        return;
    }
    let mut dirs = Vec::with_capacity(n);
    let mut normals = Vec::with_capacity(n);
    for i in 0..n {
        let d = unit(sub(pts[(i + 1) % n], pts[i])).unwrap_or([1.0, 0.0]);
        dirs.push(d);
        normals.push(left_of(d));
    }
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        let normal = normals[i];
        let quad = vec![
            add(a, normal, r),
            add(b, normal, r),
            add(b, normal, -r),
            add(a, normal, -r),
        ];
        out.push(Ring::simple(quad));
    }
    for i in 0..n {
        let prev = (i + n - 1) % n;
        let d0 = dirs[prev];
        let d1 = dirs[i];
        let c = cross(d0, d1);
        let dt = dot(d0, d1);
        if c.abs() <= 1e-12 && dt > 0.0 {
            continue;
        }
        let p = pts[i];
        let same_source = ids[prev] != 0 && ids[prev] == ids[i];
        let sign = if c >= 0.0 { 1.0 } else { -1.0 };
        let na = [sign * normals[prev][0], sign * normals[prev][1]];
        let nb = [sign * normals[i][0], sign * normals[i][1]];
        let ta = add(p, na, r);
        let tb = add(p, nb, r);
        let mut tips = Vec::new();
        if same_source && dt > 0.9995 {
            if let Some(m) = unit([na[0] + nb[0], na[1] + nb[1]]) {
                let q = 1.0 / dot(m, nb).max(0.5);
                tips.push(add(p, m, r * q));
            }
        } else if c.abs() <= 1e-12 && dt < 0.0 {
            if stroke.join == Join::Round {
                arc(&mut tips, p, [na[0] * r, na[1] * r], [nb[0] * r, nb[1] * r], r, true, tol);
                let mut wedge = Vec::with_capacity(tips.len() + 3);
                wedge.push(p);
                wedge.push(ta);
                wedge.extend(tips);
                wedge.push(tb);
                out.push(Ring::simple(wedge));
            }
            continue;
        } else {
            match stroke.join {
                Join::Bevel => {}
                Join::Round => {
                    arc(&mut tips, p, [na[0] * r, na[1] * r], [nb[0] * r, nb[1] * r], r, c > 0.0, tol);
                }
                Join::Miter => {
                    if let Some(m) = unit([na[0] + nb[0], na[1] + nb[1]]) {
                        let denom = dot(m, nb);
                        if denom > 0.0 {
                            let q = 1.0 / denom;
                            if q.is_finite() && q <= stroke.miter_limit {
                                tips.push(add(p, m, r * q));
                            }
                        }
                    }
                }
            }
        }
        let mut wedge = Vec::with_capacity(tips.len() + 3);
        wedge.push(p);
        if c >= 0.0 {
            wedge.push(ta);
            wedge.extend(tips);
            wedge.push(tb);
        } else {
            tips.reverse();
            wedge.push(tb);
            wedge.extend(tips);
            wedge.push(ta);
        }
        out.push(Ring::simple(wedge));
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct StrokeComponentKey {
    rings: Vec<Vec<([u64; 2], bool)>>,
    width: u64,
    join: u8,
    miter_limit: u64,
    tol: u64,
}

struct StrokeCacheEntry {
    rings: Vec<Ring>,
    bytes: usize,
    used: u64,
}

#[derive(Default)]
struct StrokeCache {
    entries: std::collections::HashMap<StrokeComponentKey, StrokeCacheEntry>,
    total_bytes: usize,
    clock: u64,
    #[cfg(test)]
    hits: u64,
    #[cfg(test)]
    misses: u64,
}

const STROKE_CACHE_BYTES: usize = 16 * 1024 * 1024;
const STROKE_CACHE_ENTRIES: usize = 4096;

static STROKE_CACHE: std::sync::LazyLock<std::sync::Mutex<StrokeCache>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(StrokeCache::default()));

fn canonical_coord(v: f64) -> u64 {
    if v == 0.0 { 0.0f64.to_bits() } else { v.to_bits() }
}

fn component_stroke_key(
    rings: &[&Ring],
    origin: [f64; 2],
    stroke: &Stroke,
    tol: f64,
) -> StrokeComponentKey {
    let mut encoded = Vec::with_capacity(rings.len());
    for ring in rings {
        let n = ring.points.len();
        let has_ids = ring.edge_ids.len() == n;
        let mut pts = Vec::with_capacity(n);
        for i in 0..n {
            let p = ring.points[i];
            let prev = (i + n - 1) % n;
            let same_source = has_ids && ring.edge_ids[prev] != 0 && ring.edge_ids[prev] == ring.edge_ids[i];
            pts.push(([canonical_coord(p[0] - origin[0]), canonical_coord(p[1] - origin[1])], same_source));
        }
        encoded.push(pts);
    }
    encoded.sort_unstable();
    let join = match stroke.join {
        Join::Miter => 0,
        Join::Round => 1,
        Join::Bevel => 2,
    };
    StrokeComponentKey {
        rings: encoded,
        width: stroke.width.to_bits(),
        join,
        miter_limit: stroke.miter_limit.to_bits(),
        tol: tol.to_bits(),
    }
}

fn shift_rings(rings: &[Ring], delta: [f64; 2]) -> Vec<Ring> {
    if delta == [0.0, 0.0] {
        return rings.to_vec();
    }
    rings
        .iter()
        .map(|r| Ring {
            points: r.points.iter().map(|&[x, y]| [x + delta[0], y + delta[1]]).collect(),
            edge_ids: r.edge_ids.clone(),
        })
        .collect()
}

pub fn stroke_rings_unjoined(rings: &[Ring], stroke: &Stroke, tolerance: f64) -> Vec<Ring> {
    if !(stroke.width > 0.0 && stroke.width.is_finite()) || rings.is_empty() {
        return Vec::new();
    }
    let r = stroke.width * 0.5;
    let tol = tolerance.max(1e-4);
    let mut out = Vec::with_capacity(rings.iter().map(|ring| ring.points.len() * 2).sum());
    for ring in rings {
        stroke_ring_pieces(ring, stroke, r, tol, &mut out);
    }
    out
}

pub fn stroke_rings_budgeted(
    rings: &[Ring],
    stroke: &Stroke,
    tolerance: f64,
    visible_bounds: Option<[f64; 4]>,
    deadline: Option<web_time::Instant>,
) -> (Vec<Ring>, bool) {
    stroke_rings_with_budget(rings, stroke, tolerance, visible_bounds, deadline, false)
}

pub fn stroke_rings_step(
    rings: &[Ring],
    stroke: &Stroke,
    tolerance: f64,
    visible_bounds: Option<[f64; 4]>,
    deadline: web_time::Instant,
) -> (Vec<Ring>, bool) {
    stroke_rings_with_budget(rings, stroke, tolerance, visible_bounds, Some(deadline), true)
}

fn stroke_rings_with_budget(
    rings: &[Ring],
    stroke: &Stroke,
    tolerance: f64,
    visible_bounds: Option<[f64; 4]>,
    deadline: Option<web_time::Instant>,
    step_only: bool,
) -> (Vec<Ring>, bool) {
    if !(stroke.width > 0.0 && stroke.width.is_finite()) || rings.is_empty() {
        return (Vec::new(), true);
    }
    let r = stroke.width * 0.5;
    let tol = tolerance.max(1e-4);
    let pad = match stroke.join {
        Join::Miter => r * stroke.miter_limit.max(1.0),
        Join::Round | Join::Bevel => r,
    };
    let mut valid_rings: Vec<(&Ring, [f64; 4])> = Vec::with_capacity(rings.len());
    for ring in rings {
        if ring.points.len() < 2 {
            continue;
        }
        if let Some([x0, y0, x1, y1]) = ring.bounds() {
            valid_rings.push((ring, [x0 - pad, y0 - pad, x1 + pad, y1 + pad]));
        }
    }
    if valid_rings.is_empty() {
        return (Vec::new(), true);
    }
    let boxes: Vec<[f64; 4]> = valid_rings.iter().map(|(_, b)| *b).collect();
    let components = union_components(&boxes);
    let mut out = Vec::new();
    let mut comp_rings: Vec<&Ring> = Vec::new();
    let mut complete = true;
    let mut remaining_verts: usize = valid_rings.iter().map(|(ring, _)| ring.points.len()).sum();
    let mut ns_per_piece: u64 = 9_000;
    let mut joined_any = false;
    let mut cached_any = false;
    for comp in components {
        let mut cb = boxes[comp[0]];
        comp_rings.clear();
        let mut comp_verts = 0usize;
        for &idx in &comp {
            let b = boxes[idx];
            cb = [cb[0].min(b[0]), cb[1].min(b[1]), cb[2].max(b[2]), cb[3].max(b[3])];
            let ring = valid_rings[idx].0;
            comp_verts += ring.points.len();
            comp_rings.push(ring);
        }
        remaining_verts = remaining_verts.saturating_sub(comp_verts);
        if let Some(vis) = visible_bounds
            && (cb[2] < vis[0] || cb[0] > vis[2] || cb[3] < vis[1] || cb[1] > vis[3])
        {
            continue;
        }
        let origin = [(cb[0] + pad).round(), (cb[1] + pad).round()];
        let key = component_stroke_key(&comp_rings, origin, stroke, tol);
        let cached = {
            let mut cache = STROKE_CACHE.lock().unwrap();
            let next_clock = cache.clock + 1;
            if let Some(hit) = cache.entries.get_mut(&key).map(|entry| {
                entry.used = next_clock;
                shift_rings(&entry.rings, origin)
            }) {
                cache.clock = next_clock;
                #[cfg(test)] { cache.hits += 1; }
                Some(hit)
            } else {
                None
            }
        };
        if let Some(hit) = cached {
            out.extend(hit);
            continue;
        }
        let mut pieces = Vec::new();
        for &ring in &comp_rings {
            stroke_ring_pieces(ring, stroke, r, tol, &mut pieces);
        }
        if let Some(limit) = deadline {
            if step_only {
                let est_join = std::time::Duration::from_nanos((pieces.len() as u64).saturating_mul(ns_per_piece));
                if joined_any && cached_any && web_time::Instant::now() + est_join >= limit {
                    return (Vec::new(), false);
                }
            } else {
                let reserve = std::time::Duration::from_nanos(
                    (remaining_verts as u64)
                        .saturating_mul(160)
                        .saturating_add((pieces.len() as u64).saturating_mul(ns_per_piece)),
                );
                if web_time::Instant::now() + reserve >= limit {
                    complete = false;
                    out.extend(pieces);
                    continue;
                }
            }
        }
        let Some(pbounds) = rings_bounds(&pieces) else {
            continue;
        };
        let Some(grid) = Grid::from_bounds(pbounds) else {
            continue;
        };
        let join_start = deadline.map(|_| web_time::Instant::now());
        let joined = run_overlay(&grid, &pieces, &[], OverlayRule::Subject, FillRule::NonZero);
        if let Some(start) = join_start {
            let per_piece = start.elapsed().as_nanos() as u64 / pieces.len().max(1) as u64;
            ns_per_piece = ns_per_piece.max(per_piece);
        }
        joined_any = true;
        let stored = shift_rings(&joined, [-origin[0], -origin[1]]);
        let bytes = rings_memory_bytes(&stored)
            + key.rings.iter().map(|r| r.len() * 24 + 24).sum::<usize>()
            + 64;
        if bytes <= STROKE_CACHE_BYTES / 4 {
            let mut cache = STROKE_CACHE.lock().unwrap();
            #[cfg(test)] { cache.misses += 1; }
            if let Some(old) = cache.entries.remove(&key) {
                cache.total_bytes = cache.total_bytes.saturating_sub(old.bytes);
            }
            while (cache.total_bytes + bytes > STROKE_CACHE_BYTES || cache.entries.len() >= STROKE_CACHE_ENTRIES)
                && let Some(oldest) = cache.entries.iter().min_by_key(|(_, e)| e.used).map(|(k, _)| k.clone())
            {
                if let Some(removed) = cache.entries.remove(&oldest) {
                    cache.total_bytes = cache.total_bytes.saturating_sub(removed.bytes);
                }
            }
            cache.clock += 1;
            let used = cache.clock;
            cache.total_bytes += bytes;
            cache.entries.insert(key, StrokeCacheEntry { rings: stored, bytes, used });
            cached_any = true;
        }
        out.extend(joined);
    }
    (out, complete)
}

pub fn stroke_rings(rings: &[Ring], stroke: &Stroke, tolerance: f64) -> Vec<Ring> {
    stroke_rings_budgeted(rings, stroke, tolerance, None, None).0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authored::vector::{Paint, Stroke};
    use crate::color::RgbColor;

    fn rect_ring(x0: f64, y0: f64, x1: f64, y1: f64, reverse: bool, base_id: u32) -> Ring {
        let mut pts = vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        if reverse {
            pts.reverse();
        }
        let ids = (0..4).map(|i| base_id + i).collect();
        Ring::new(pts, ids)
    }

    fn total_area(rings: &[Ring]) -> f64 {
        rings.iter().map(Ring::signed_area).sum()
    }

    fn stroke_with(width: f64, join: Join, miter_limit: f64) -> Stroke {
        let mut s = Stroke::new(Paint::color(RgbColor::BLACK), width);
        s.join = join;
        s.miter_limit = miter_limit;
        s
    }

    fn close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "expected {b}, got {a} (diff {})", (a - b).abs());
    }

    #[test]
    fn letters_join_only_where_their_outlines_meet() {
        let square = |from: f64, to: f64| vec![rect_ring(from, from, to, to, false, 1)];
        let ring = normalize_shape(&[square(0., 20.), square(5., 15.)].concat(), FillRule::EvenOdd);
        let corner = vec![Ring::simple(vec![[0., 0.], [20., 0.], [20., 2.], [2., 2.], [2., 20.], [0., 20.]])];
        let within_the_grid = 10. + 0.4 / DEFAULT_SCALE;
        let beside = |x: f64| vec![rect_ring(x, 0., 20., 10., false, 1)];
        let outlined = |rings: &[Ring]| total_area(&stroke_rings(rings, &stroke_with(1., Join::Miter, 4.), 0.05));
        for (name, shapes, joined) in [
            ("in a hole", [ring.clone(), square(8., 12.)], false),
            ("in the corner of an L", [corner, square(5., 15.)], false),
            ("a little apart", [square(0., 10.), beside(10.001)], false),
            ("in the filled part", [square(0., 20.), square(8., 12.)], true),
            ("in the filled part, listed first", [square(8., 12.), square(0., 20.)], true),
            ("in the filled part of a ring", [ring, square(1., 4.)], true),
            ("the same twice", [square(0., 10.), square(0., 10.)], true),
            ("side by side", [square(0., 10.), beside(10.)], true),
            ("side by side within the grid", [square(0., 10.), beside(within_the_grid)], true),
            ("crossing", [square(0., 10.), square(5., 15.)], true),
        ] {
            let union = union_normalized(&shapes);
            let everything = normalize_shape(&shapes.concat(), FillRule::NonZero);
            assert_eq!(union == shapes.concat(), !joined, "{name}");
            assert_eq!(union.len(), everything.len(), "{name}");
            close(total_area(&union), total_area(&everything), 1e-3);
            close(outlined(&union), outlined(&everything), 1e-3);
        }
    }

    #[test]
    fn normalized_unions_handle_reversed_shared_t_kiss_crossing_and_holes() {
        let cw_sq = DirectedShape {
            rings: vec![rect_ring(0., 0., 10., 10., false, 1)],
            rule: FillRule::NonZero,
        };
        let ccw_sq = DirectedShape {
            rings: vec![rect_ring(0., 0., 10., 10., true, 10)],
            rule: FillRule::NonZero,
        };
        let mirrored = union_shapes(&[cw_sq.clone(), ccw_sq]);
        assert_eq!(mirrored.len(), 1);
        close(total_area(&mirrored), 100.0, 1e-6);

        let right_sq = DirectedShape {
            rings: vec![rect_ring(10., 0., 20., 10., false, 20)],
            rule: FillRule::NonZero,
        };
        let shared = union_shapes(&[cw_sq.clone(), right_sq]);
        assert_eq!(shared.len(), 1);
        close(total_area(&shared), 200.0, 1e-6);

        let t_bar = DirectedShape {
            rings: vec![rect_ring(5., 5., 15., 15., false, 30)],
            rule: FillRule::NonZero,
        };
        let t_top = DirectedShape {
            rings: vec![rect_ring(0., 0., 20., 5., false, 40)],
            rule: FillRule::NonZero,
        };
        let t_union = union_shapes(&[t_top, t_bar]);
        assert_eq!(t_union.len(), 1);
        close(total_area(&t_union), 200.0, 1e-6);

        let t_stem = DirectedShape {
            rings: vec![rect_ring(0., 0., 10., 10., false, 50)],
            rule: FillRule::NonZero,
        };
        let t_arm = DirectedShape {
            rings: vec![rect_ring(5., 0., 15., 10., false, 60)],
            rule: FillRule::NonZero,
        };
        let overlap_150 = union_shapes(&[t_stem, t_arm]);
        assert_eq!(overlap_150.len(), 1);
        close(total_area(&overlap_150), 150.0, 1e-6);

        let kiss_b = DirectedShape {
            rings: vec![rect_ring(10., 10., 20., 20., false, 70)],
            rule: FillRule::NonZero,
        };
        let kiss = union_shapes(&[cw_sq.clone(), kiss_b]);
        assert_eq!(kiss.len(), 2);
        close(total_area(&kiss), 200.0, 1e-6);

        let offset_b = DirectedShape {
            rings: vec![rect_ring(5., 5., 15., 15., false, 80)],
            rule: FillRule::NonZero,
        };
        let crossing = union_shapes(&[cw_sq, offset_b]);
        assert_eq!(crossing.len(), 1);
        close(total_area(&crossing), 175.0, 1e-6);

        let eo_hole = DirectedShape {
            rings: vec![
                rect_ring(0., 0., 10., 10., false, 90),
                rect_ring(2., 2., 8., 8., false, 100),
            ],
            rule: FillRule::EvenOdd,
        };
        let norm_hole = union_shapes(&[eo_hole]);
        assert_eq!(norm_hole.len(), 2);
        close(total_area(&norm_hole), 64.0, 1e-6);
        assert!(norm_hole.iter().any(|r| r.signed_area() > 99.0));
        assert!(norm_hole.iter().any(|r| r.signed_area() < -35.0));
    }

    #[test]
    fn arabic_join_stroke_has_no_interior_seam_and_respects_exact_miter_and_holes() {
        let glyph_a = DirectedShape {
            rings: vec![rect_ring(0., 0., 20., 10., false, 1)],
            rule: FillRule::NonZero,
        };
        let glyph_b = DirectedShape {
            rings: vec![rect_ring(16., 0., 36., 10., true, 10)],
            rule: FillRule::NonZero,
        };
        let joined = union_shapes(&[glyph_a, glyph_b]);
        assert_eq!(joined.len(), 1);
        close(total_area(&joined), 360.0, 1e-6);
        let banded = stroke_rings(&joined, &stroke_with(4.0, Join::Miter, 4.0), 0.05);
        assert_eq!(banded.len(), 2);
        let expected_band = (40.0 * 14.0) - (32.0 * 6.0);
        close(total_area(&banded), expected_band, 1e-3);

        let sq = vec![rect_ring(0., 0., 20., 20., false, 1)];
        let mitered = stroke_rings(&sq, &stroke_with(4.0, Join::Miter, 1.42), 0.05);
        let miter_area = (24.0 * 24.0) - (16.0 * 16.0);
        close(total_area(&mitered), miter_area, 1e-3);

        let beveled = stroke_rings(&sq, &stroke_with(4.0, Join::Miter, 1.41), 0.05);
        let bevel_area = miter_area - 4.0 * (0.5 * 2.0 * 2.0);
        close(total_area(&beveled), bevel_area, 1e-3);

        let explicit_bevel = stroke_rings(&sq, &stroke_with(4.0, Join::Bevel, 4.0), 0.05);
        close(total_area(&explicit_bevel), bevel_area, 1e-3);

        let rounded = stroke_rings(&sq, &stroke_with(4.0, Join::Round, 4.0), 0.01);
        let round_area = (20.0 * 4.0 * 4.0) + std::f64::consts::PI * 4.0 - 4.0 * 4.0;
        close(total_area(&rounded), round_area, 0.25);

        let with_counter = DirectedShape {
            rings: vec![
                rect_ring(0., 0., 40., 40., false, 1),
                rect_ring(12., 12., 28., 28., false, 10),
            ],
            rule: FillRule::EvenOdd,
        };
        let norm_counter = union_shapes(&[with_counter]);
        let counter_miter = stroke_rings(&norm_counter, &stroke_with(4.0, Join::Miter, 4.0), 0.05);
        let outer_band = (44.0 * 44.0) - (36.0 * 36.0);
        let inner_band = (20.0 * 20.0) - (12.0 * 12.0);
        close(total_area(&counter_miter), outer_band + inner_band, 1e-3);

        let counter_bevel = stroke_rings(&norm_counter, &stroke_with(4.0, Join::Bevel, 4.0), 0.05);
        close(total_area(&counter_bevel), outer_band + inner_band - 8.0 * 2.0, 1e-3);
    }

    #[test]
    fn shallow_crossing_keeps_join_while_artificial_subdivision_smooths_and_cuts_intersect() {
        let a = DirectedShape {
            rings: vec![rect_ring(0., 0., 20., 20., false, 1)],
            rule: FillRule::NonZero,
        };
        let cut = vec![rect_ring(10., 0., 30., 20., false, 50)];
        let norm_a = union_shapes(&[a]);
        let cut_out = intersect_regions(&norm_a, &cut, FillRule::NonZero);
        assert_eq!(cut_out.len(), 1);
        close(total_area(&cut_out), 200.0, 1e-6);

        let shallow_subdiv = Ring::new(
            vec![[0., 0.], [50., 0.], [100., 1.0], [100., 40.], [0., 40.]],
            vec![7, 7, 8, 9, 10],
        );
        let shallow_corner = Ring::new(
            vec![[0., 0.], [50., 0.], [100., 1.0], [100., 40.], [0., 40.]],
            vec![1, 2, 3, 4, 5],
        );
        let tight_miter = stroke_with(10.0, Join::Miter, 1.00001);
        let sub_out = stroke_rings(&[shallow_subdiv], &tight_miter, 0.05);
        let cor_out = stroke_rings(&[shallow_corner], &tight_miter, 0.05);
        assert!(total_area(&sub_out) >= total_area(&cor_out));

        assert!(stroke_rings(&norm_a, &stroke_with(0.0, Join::Miter, 4.0), 0.05).is_empty());
    }

    #[test]
    fn outline_normalization_cache_reuses_bucketed_rings_across_placements_and_flips() {
        use crate::authored::text::OutlineSegment;
        use std::sync::Arc;

        let glyph = TextOutline {
            rule: FillRule::EvenOdd,
            contours: vec![
                OutlineContour {
                    start: [0., 0.],
                    segments: vec![
                        OutlineSegment::Line([20., 0.]),
                        OutlineSegment::Line([20., 20.]),
                        OutlineSegment::Line([0., 20.]),
                        OutlineSegment::Line([0., 0.]),
                    ]
                    .into(),
                },
                OutlineContour {
                    start: [6., 6.],
                    segments: vec![
                        OutlineSegment::Line([14., 6.]),
                        OutlineSegment::Line([14., 14.]),
                        OutlineSegment::Line([6., 14.]),
                        OutlineSegment::Line([6., 6.]),
                    ]
                    .into(),
                },
            ]
            .into(),
        };
        let first = normalized_outline(&glyph, 1.0).unwrap();
        let hits_before = OUTLINE_CACHE.lock().unwrap().hits;
        let second = normalized_outline(&glyph.clone(), 0.75).unwrap();
        let hits_after = OUTLINE_CACHE.lock().unwrap().hits;
        assert!(Arc::ptr_eq(&first, &second));
        assert!(hits_after > hits_before);
        let r0 = &first.rings;
        close(total_area(r0), 400.0 - 64.0, 1e-6);

        let flipped: Vec<Ring> = r0
            .iter()
            .map(|r| r.map_affine_offset(super::super::Affine64([-1., 0., 0., 1., 100., 0.]), 100))
            .collect();
        close(total_area(&flipped), 400.0 - 64.0, 1e-6);
        let combined = union_normalized(&[r0.to_vec(), flipped]);
        close(total_area(&combined), 2.0 * (400.0 - 64.0), 1e-6);

        for _ in 0..OUTLINE_CACHE_ENTRIES + 8 {
            normalized_outline(&TextOutline { contours: glyph.contours.to_vec().into(), ..glyph }, 1.0).unwrap();
        }
        let cache = OUTLINE_CACHE.lock().unwrap();
        assert!(cache.entries.len() <= OUTLINE_CACHE_ENTRIES && cache.total_bytes <= OUTLINE_CACHE_BYTES);
        assert_eq!(cache.total_bytes, cache.entries.values().map(|entry| entry.bytes).sum::<usize>());
    }

    #[test]
    fn balloon_60_word_stroke_component_cache_reuses_unchanged_words() {
        let make_letter = |cx: f64, cy: f64, rx: f64, ry: f64, sides: usize, base_id: u32| -> Ring {
            let mut pts = Vec::with_capacity(sides);
            let mut ids = Vec::with_capacity(sides);
            for i in 0..sides {
                let a = (i as f64 / sides as f64) * std::f64::consts::TAU;
                pts.push([cx + a.cos() * rx, cy + a.sin() * ry]);
                ids.push(base_id + (i / 4) as u32);
            }
            Ring::new(pts, ids)
        };
        let build_balloon = |extra_letter_on_word: Option<usize>| -> Vec<Ring> {
            let mut rings = Vec::with_capacity(370);
            let mut edge_base = 1u32;
            for line in 0..6usize {
                for word_in_line in 0..10usize {
                    let word = line * 10 + word_in_line;
                    let letters = if extra_letter_on_word == Some(word) { 7 } else { 6 };
                    let wx = 40.0 + word_in_line as f64 * 92.0;
                    let wy = 40.0 + line as f64 * 46.0;
                    for ch in 0..letters {
                        let cx = wx + ch as f64 * 11.5;
                        let h = ((word * 31 + ch * 17) % 13) as f64;
                        let rx = 4.8 + (h * 0.09);
                        let ry = 7.6 + (((word * 13 + ch * 7) % 11) as f64 * 0.14);
                        rings.push(make_letter(cx, wy, rx, ry, 36, edge_base));
                        edge_base += 16;
                    }
                }
            }
            rings
        };

        let outline = stroke_with(6.0, Join::Round, 4.0);
        {
            let mut cache = STROKE_CACHE.lock().unwrap();
            cache.entries.clear();
            cache.total_bytes = 0;
        }
        let rings_before = build_balloon(None);
        let misses_start = STROKE_CACHE.lock().unwrap().misses;
        let t0 = web_time::Instant::now();
        let cold_out = stroke_rings(&rings_before, &outline, 0.25);
        let cold_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let misses_cold = STROKE_CACHE.lock().unwrap().misses - misses_start;
        assert!(misses_cold >= 60, "60 separated distinct words form at least 60 components, got {misses_cold}");

        let rings_after = build_balloon(Some(59));
        let hits_before = STROKE_CACHE.lock().unwrap().hits;
        let misses_before = STROKE_CACHE.lock().unwrap().misses;
        let t1 = web_time::Instant::now();
        let warm_out = stroke_rings(&rings_after, &outline, 0.25);
        let warm_ms = t1.elapsed().as_secs_f64() * 1000.0;
        let hits_after = STROKE_CACHE.lock().unwrap().hits;
        let misses_after = STROKE_CACHE.lock().unwrap().misses;
        eprintln!(
            "60-word balloon (360 letters, ~25k pieces): cold={cold_ms:.2}ms warm_keypress={warm_ms:.2}ms hits={} misses={}",
            hits_after - hits_before,
            misses_after - misses_before
        );
        assert!(hits_after - hits_before >= 59, "59 unchanged words must reuse cached joined outlines, got {}", hits_after - hits_before);
        assert!(misses_after - misses_before <= 1, "at most 1 edited word must rebuild, got {}", misses_after - misses_before);
        assert!(total_area(&warm_out) > total_area(&cold_out));

        let unjoined = stroke_rings_unjoined(&rings_before, &outline, 0.25);
        assert!(unjoined.iter().all(|r| r.signed_area() >= -1e-9), "every unjoined outline piece must wind positively");
        let miter_with_hole = vec![
            rect_ring(0., 0., 40., 40., false, 1),
            rect_ring(12., 12., 28., 28., true, 10),
        ];
        for join in [Join::Miter, Join::Round, Join::Bevel] {
            let st = stroke_with(6.0, join, 4.0);
            let pieces = stroke_rings_unjoined(&miter_with_hole, &st, 0.1);
            assert!(pieces.iter().all(|r| r.signed_area() >= -1e-9), "join {join:?} with counter must wind positively");
            let joined = stroke_rings(&miter_with_hole, &st, 0.1);
            let normalized_pieces = normalize_shape(&pieces, FillRule::NonZero);
            close(total_area(&normalized_pieces), total_area(&joined), 1e-3);
        }

        let t_width = web_time::Instant::now();
        for step in 0..5 {
            let w_stroke = stroke_with(5.0 + step as f64 * 0.5, Join::Round, 4.0);
            let _ = stroke_rings_unjoined(&rings_before, &w_stroke, 0.25);
        }
        let width_step_ms = t_width.elapsed().as_secs_f64() * 1000.0 / 5.0;
        let t_budget = web_time::Instant::now();
        let translucent_stroke = stroke_with(6.25, Join::Round, 4.0);
        let (_, complete) = stroke_rings_budgeted(
            &rings_before,
            &translucent_stroke,
            0.25,
            None,
            Some(web_time::Instant::now() + std::time::Duration::from_millis(4)),
        );
        let budget_ms = t_budget.elapsed().as_secs_f64() * 1000.0;
        let bend = crate::authored::vector::map::PlaneMap::new(&crate::authored::text::StepOp::Bend {
            style: 4,
            vertical: false,
            bend: 0.35,
            hd: 0.0,
            vd: 0.0,
            rect: [40., 40., 920., 280.],
        })
        .unwrap();
        let t_bend = web_time::Instant::now();
        let bent_rings = map_region(&rings_before, &bend, 0.25);
        let _ = stroke_rings_unjoined(&bent_rings, &outline, 0.25);
        let bend_ms = t_bend.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "60-word drag timings: opaque_width_step={width_step_ms:.2}ms translucent_budget_4ms={budget_ms:.2}ms(complete={complete}) bend_plus_opaque_outline={bend_ms:.2}ms"
        );
    }
}
