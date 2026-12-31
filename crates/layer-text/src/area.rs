use crate::analyze::{BreakKind, Paragraph};
use crate::api::{AutoBlockAdjustment, ComposeError, Work};
use crate::breaks::{
    EvenSlot, FlowLayout, LineStack, ParaMetrics, PlacedLine, build_empty_placed_line,
    build_placed_line, find_even_breaks_for_slots, find_next_line_break, prepare_para_metrics,
};
use crate::metrics::{
    LineBandMetrics, compute_band_metrics, first_line_inset_of_units, first_line_inset_when_empty,
    paragraph_indents,
};
use crate::outlines::OutlineCache;
use crate::shape::{ShapedParagraph, UnitKind};
use layer_core::authored::{
    Affine64,
    text::{
        BalloonBody, BalloonBodyKind, BlockAlign, BoxSizing, Frame, FrameKind, LineBreaks, Operand,
        Padding, Story, WritingMode, canon_f64,
    },
    vector::{
        AreaCut, Cap, FillRule, ItemId, Join, LinkedAreaShape, PathGeometry, ResolvedAreaContext,
        Stroke, Subpath, VectorObject,
        map::PlaneMap,
        region::{
            DirectedShape, LAYOUT_TOLERANCE, Ring, difference_regions, flatten_geometry, intersect_regions,
            normalize_shape, point_in_rings, rings_bounds, stroke_rings_unjoined, union_normalized,
        },
    },
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

const EPS: f64 = 1e-6;
const STATIC_CACHE_LIMIT: usize = 16;
const PREPARED_CACHE_LIMIT: usize = 64;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AreaSources {
    pub context: ResolvedAreaContext,
}

impl AreaSources {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn from_object(
        object: &VectorObject,
        text_id: ItemId,
        frame: &Frame,
        placement: Affine64,
        links: &[ItemId],
    ) -> Result<Self, ComposeError> {
        let context = object
            .resolve_area_context(text_id, frame, placement, links)
            .map_err(ComposeError::InvalidFrame)?;
        Ok(Self { context })
    }
}

#[derive(Clone)]
struct CompiledForwardCut {
    maps: Vec<PlaneMap>,
    rings: Vec<Ring>,
}

#[derive(Clone)]
pub(crate) struct PreparedRegion {
    pub(crate) rings: Vec<Ring>,
    pub(crate) bounds: Option<[f64; 4]>,
    forward_cuts: Vec<CompiledForwardCut>,
    padding: Padding,
}

#[derive(Clone)]
enum CachedRegionOp {
    Static(Vec<Ring>),
    GrowingBody {
        master_rings: Vec<Ring>,
        pin_in_frame: [f64; 2],
        default_scale: f64,
        own_affine_cuts: Vec<Vec<Ring>>,
    },
}

#[derive(Clone)]
struct StaticRegionSpec {
    operands: Vec<CachedRegionOp>,
    padding: Padding,
}

#[derive(Clone)]
struct StaticAreaData {
    combined_exclusions: Vec<Ring>,
    text_affine_cuts: Vec<Vec<Ring>>,
    text_forward_cuts: Vec<CompiledForwardCut>,
    regions: Vec<StaticRegionSpec>,
    box_size: Option<[f64; 2]>,
}

struct StaticAreaEntry {
    id: u64,
    hash: [u8; 32],
    forward_maps: Vec<Vec<PlaneMap>>,
    data: Arc<StaticAreaData>,
}

#[derive(Default)]
pub(crate) struct AreaCache {
    next_id: u64,
    static_entries: VecDeque<StaticAreaEntry>,
    prepared: HashMap<(u64, Option<u64>), Arc<Vec<PreparedRegion>>>,
    prepared_lru: VecDeque<(u64, Option<u64>)>,
}

impl AreaCache {
    pub(crate) fn clear(&mut self) {
        self.static_entries.clear();
        self.prepared.clear();
        self.prepared_lru.clear();
    }

    fn get_or_prepare(
        &mut self,
        frame: &Frame,
        sources: Option<&AreaSources>,
        body_scale: Option<f64>,
    ) -> Result<Arc<Vec<PreparedRegion>>, ComposeError> {
        let has_scale = body_scale.is_some();
        let (hash, fwd_maps) = area_static_fingerprint(frame, sources, has_scale);
        let (static_id, static_data) = if let Some(entry) = self
            .static_entries
            .iter()
            .find(|e| e.hash == hash && e.forward_maps == fwd_maps)
        {
            (entry.id, Arc::clone(&entry.data))
        } else {
            let data = Arc::new(build_static_area_data(frame, sources, has_scale)?);
            self.next_id = self.next_id.wrapping_add(1);
            let id = self.next_id;
            if self.static_entries.len() >= STATIC_CACHE_LIMIT
                && let Some(evicted) = self.static_entries.pop_front()
            {
                self.prepared.retain(|&(sid, _), _| sid != evicted.id);
                self.prepared_lru.retain(|&(sid, _)| sid != evicted.id);
            }
            self.static_entries.push_back(StaticAreaEntry {
                id,
                hash,
                forward_maps: fwd_maps,
                data: Arc::clone(&data),
            });
            (id, data)
        };

        let key = (static_id, body_scale.map(|s| canon_f64(s).to_bits()));
        if let Some(hit) = self.prepared.get(&key) {
            return Ok(Arc::clone(hit));
        }

        let built = Arc::new(materialize_regions(&static_data, body_scale)?);
        if self.prepared_lru.len() >= PREPARED_CACHE_LIMIT
            && let Some(evict) = self.prepared_lru.pop_front()
        {
            self.prepared.remove(&evict);
        }
        self.prepared_lru.push_back(key);
        self.prepared.insert(key, Arc::clone(&built));
        Ok(built)
    }
}

fn hash_f64(h: &mut Sha256, v: f64) {
    h.update(canon_f64(v).to_bits().to_le_bytes());
}

fn hash_affine(h: &mut Sha256, m: Affine64) {
    for v in m.0 {
        hash_f64(h, v);
    }
}

fn hash_geometry(h: &mut Sha256, geo: &PathGeometry) {
    let subs = geo.subpaths();
    h.update((subs.len() as u64).to_le_bytes());
    for sub in subs {
        h.update([u8::from(sub.closed)]);
        let anchors = sub.to_vec();
        h.update((anchors.len() as u64).to_le_bytes());
        for a in anchors {
            for v in a.point() {
                hash_f64(h, v);
            }
            for v in a.in_handle() {
                hash_f64(h, v);
            }
            for v in a.out_handle() {
                hash_f64(h, v);
            }
            h.update([a.kind.0]);
        }
    }
}

fn hash_body_master(h: &mut Sha256, body: &BalloonBody) {
    h.update(body.key.to_le_bytes());
    for v in body.frame {
        hash_f64(h, v);
    }
    hash_f64(h, body.rotation);
    for v in body.pin {
        hash_f64(h, v);
    }
    match &body.kind {
        BalloonBodyKind::Ellipse => h.update([0]),
        BalloonBodyKind::RoundedRect(r) => {
            h.update([1]);
            for v in *r {
                hash_f64(h, v);
            }
        }
        BalloonBodyKind::Burst { reps, depth, phase } => {
            h.update([2]);
            h.update(reps.to_le_bytes());
            hash_f64(h, *depth);
            hash_f64(h, *phase);
        }
        BalloonBodyKind::Cloud { reps, depth, phase } => {
            h.update([3]);
            h.update(reps.to_le_bytes());
            hash_f64(h, *depth);
            hash_f64(h, *phase);
        }
        BalloonBodyKind::Wavy { reps, depth, phase } => {
            h.update([4]);
            h.update(reps.to_le_bytes());
            hash_f64(h, *depth);
            hash_f64(h, *phase);
        }
        BalloonBodyKind::Drawn { geometry, rule } => {
            h.update([5, *rule as u8]);
            hash_geometry(h, geometry);
        }
    }
}

fn hash_cuts(h: &mut Sha256, cuts: &[AreaCut], fwd_out: &mut Vec<Vec<PlaneMap>>) {
    h.update((cuts.len() as u64).to_le_bytes());
    for cut in cuts {
        hash_geometry(h, &cut.geometry);
        h.update([cut.rule as u8]);
        if let Some(inv) = cut.inverse_affine {
            h.update([1]);
            hash_affine(h, inv);
        } else {
            h.update([0]);
            fwd_out.push(cut.forward_maps.clone());
        }
    }
}

fn hash_operand(
    h: &mut Sha256,
    op: &Operand,
    sources: Option<&AreaSources>,
    is_region: bool,
    has_scale: bool,
    fwd_out: &mut Vec<Vec<PlaneMap>>,
) {
    match op {
        Operand::Owned { geometry, rule, transform } => {
            h.update([0, *rule as u8]);
            hash_geometry(h, geometry);
            hash_affine(h, *transform);
        }
        Operand::Linked { link, part_key } => {
            h.update([1]);
            h.update(link.to_le_bytes());
            h.update(part_key.to_le_bytes());
            if let Some(shape) = sources.and_then(|s| s.context.linked.get(&(*link, *part_key))) {
                h.update([1]);
                hash_affine(h, shape.transform);
                hash_cuts(h, &shape.own_cuts, fwd_out);
                if is_region && *part_key > 0 && let Some(body) = &shape.body {
                    if has_scale {
                        h.update([2]);
                        hash_body_master(h, body);
                    } else {
                        h.update([4, shape.rule as u8]);
                        hash_geometry(h, &shape.geometry);
                        hash_body_master(h, body);
                        hash_f64(h, body.scale);
                    }
                } else {
                    h.update([3, shape.rule as u8]);
                    hash_geometry(h, &shape.geometry);
                }
            } else {
                h.update([0]);
            }
        }
    }
}

fn area_static_fingerprint(
    frame: &Frame,
    sources: Option<&AreaSources>,
    has_scale: bool,
) -> ([u8; 32], Vec<Vec<PlaneMap>>) {
    let mut h = Sha256::new();
    let mut fwd_maps = Vec::new();
    h.update([frame.kind as u8, u8::from(has_scale)]);
    if let Some([w, hh]) = frame.size {
        h.update([1]);
        hash_f64(&mut h, w);
        hash_f64(&mut h, hh);
    } else {
        h.update([0]);
    }
    let exs = frame.exclusions.as_deref().unwrap_or(&[]);
    h.update((exs.len() as u64).to_le_bytes());
    for ex in exs {
        hash_f64(&mut h, ex.distance);
        hash_operand(&mut h, &ex.operand, sources, false, false, &mut fwd_maps);
    }
    if let Some(src) = sources {
        hash_cuts(&mut h, &src.context.text_cuts, &mut fwd_maps);
    }
    let regs = frame.regions.as_deref().unwrap_or(&[]);
    h.update((regs.len() as u64).to_le_bytes());
    for reg in regs {
        match reg.padding {
            Padding::Disk(r) => {
                h.update([1]);
                hash_f64(&mut h, r);
            }
            Padding::Edges(e) => {
                h.update([0]);
                for v in e {
                    hash_f64(&mut h, v);
                }
            }
        }
        h.update((reg.operands.len() as u64).to_le_bytes());
        for op in reg.operands.iter() {
            hash_operand(&mut h, op, sources, true, has_scale, &mut fwd_maps);
        }
    }
    (h.finalize().into(), fwd_maps)
}

fn close_for_fill(geo: &PathGeometry) -> Result<PathGeometry, ComposeError> {
    if geo.subpaths().iter().all(|s| s.closed) {
        return Ok(geo.clone());
    }
    let subs: Vec<Subpath> = geo.subpaths().iter().map(|s| Subpath::new(&s.to_vec(), true)).collect();
    PathGeometry::new(subs).map_err(ComposeError::InvalidFrame)
}

fn flatten_and_normalize(
    geo: &PathGeometry,
    rule: FillRule,
    transform: Affine64,
) -> Result<Vec<Ring>, ComposeError> {
    let closed = close_for_fill(geo)?;
    let mut next_edge = 1u32;
    let DirectedShape { rings, rule } =
        flatten_geometry(&closed, rule, |p| transform.map(p), LAYOUT_TOLERANCE, &mut next_edge);
    Ok(normalize_shape(&rings, rule))
}

fn cross2(o: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn convex_hull(mut pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    pts.dedup_by(|a, b| (a[0] - b[0]).abs() <= 1e-12 && (a[1] - b[1]).abs() <= 1e-12);
    if pts.len() < 3 {
        return Vec::new();
    }
    let mut lower = Vec::with_capacity(pts.len());
    for &p in &pts {
        while lower.len() >= 2 && cross2(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 1e-12 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper = Vec::with_capacity(pts.len());
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross2(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 1e-12 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn round_stroke(width: f64) -> Stroke {
    let mut s = Stroke::new(
        layer_core::authored::vector::Paint::color(layer_core::color::RgbColor::BLACK),
        width,
    );
    s.cap = Cap::Round;
    s.join = Join::Round;
    s
}

fn disk_erosion_cuts(rings: &[Ring], r: f64) -> Vec<Ring> {
    let mut out = Vec::new();
    let eps = 0.02_f64.min(r * 0.5);
    for ring in rings {
        let pts = &ring.points;
        let n = pts.len();
        if n < 3 {
            continue;
        }
        let mut dirs: Vec<[f64; 2]> = Vec::with_capacity(n);
        let mut inwards: Vec<[f64; 2]> = Vec::with_capacity(n);
        for i in 0..n {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len = dx.hypot(dy);
            if len <= 1e-12 {
                dirs.push([1.0, 0.0]);
                inwards.push([0.0, 1.0]);
            } else {
                let d = [dx / len, dy / len];
                dirs.push(d);
                inwards.push([-d[1], d[0]]);
            }
        }
        for i in 0..n {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            if (b[0] - a[0]).hypot(b[1] - a[1]) <= 1e-12 {
                continue;
            }
            let d = dirs[i];
            let nrm = inwards[i];
            out.push(Ring::simple(vec![
                [a[0] - nrm[0] * eps - d[0] * eps, a[1] - nrm[1] * eps - d[1] * eps],
                [b[0] - nrm[0] * eps + d[0] * eps, b[1] - nrm[1] * eps + d[1] * eps],
                [b[0] + nrm[0] * r, b[1] + nrm[1] * r],
                [a[0] + nrm[0] * r, a[1] + nrm[1] * r],
            ]));
        }
        for i in 0..n {
            let prev = (i + n - 1) % n;
            let d0 = dirs[prev];
            let d1 = dirs[i];
            let turn = d0[0] * d1[1] - d0[1] * d1[0];
            if turn >= -1e-9 {
                continue;
            }
            let n0 = inwards[prev];
            let n1 = inwards[i];
            let a_start = n1[1].atan2(n1[0]);
            let a_end = n0[1].atan2(n0[0]);
            let mut sweep = a_end - a_start;
            while sweep <= 0.0 {
                sweep += std::f64::consts::TAU;
            }
            let max_step = if r > LAYOUT_TOLERANCE {
                2.0 * (1.0 - LAYOUT_TOLERANCE / r).clamp(-1.0, 1.0).acos()
            } else {
                std::f64::consts::FRAC_PI_3
            };
            let steps = ((sweep / max_step.max(0.2)).ceil() as usize).clamp(2, 16);
            let p = pts[i];
            let mut wedge = Vec::with_capacity(steps + 2);
            wedge.push(p);
            for k in 0..=steps {
                let ang = a_start + sweep * (k as f64 / steps as f64);
                let (s, c) = ang.sin_cos();
                wedge.push([p[0] + c * r, p[1] + s * r]);
            }
            out.push(Ring::simple(wedge));
        }
    }
    out
}

fn padding_cut_rings(rings: &[Ring], padding: Padding) -> Vec<Ring> {
    if rings.is_empty() {
        return Vec::new();
    }
    match padding {
        Padding::Disk(r) if r > 0.0 => disk_erosion_cuts(rings, r),
        Padding::Edges([l, t, r, b]) if l > 0.0 || t > 0.0 || r > 0.0 || b > 0.0 => {
            let corners = [[-r, -b], [l, -b], [l, t], [-r, t]];
            let mut sweeps = Vec::new();
            for ring in rings {
                let n = ring.points.len();
                for i in 0..n {
                    let (a, bb) = (ring.points[i], ring.points[(i + 1) % n]);
                    let mut pts = Vec::with_capacity(8);
                    for [cx, cy] in corners {
                        pts.push([a[0] + cx, a[1] + cy]);
                        pts.push([bb[0] + cx, bb[1] + cy]);
                    }
                    let hull = convex_hull(pts);
                    if hull.len() >= 3 {
                        sweeps.push(Ring::simple(hull));
                    }
                }
            }
            sweeps
        }
        _ => Vec::new(),
    }
}

fn expand_exclusion(rings: Vec<Ring>, distance: f64) -> Vec<Ring> {
    if rings.is_empty() || distance <= 0.0 {
        return rings;
    }
    let rim = stroke_rings_unjoined(&rings, &round_stroke(2.0 * distance), LAYOUT_TOLERANCE);
    union_normalized(&[rings, rim])
}

fn compile_cuts(
    cuts: &[AreaCut],
    collect_forward: bool,
) -> Result<(Vec<Vec<Ring>>, Vec<CompiledForwardCut>), ComposeError> {
    let mut affine_cuts = Vec::new();
    let mut forward_cuts = Vec::new();
    for cut in cuts {
        if let Some(inv) = cut.inverse_affine {
            affine_cuts.push(flatten_and_normalize(&cut.geometry, cut.rule, inv)?);
        } else if collect_forward {
            let rings = flatten_and_normalize(&cut.geometry, cut.rule, Affine64::default())?;
            forward_cuts.push(CompiledForwardCut { maps: cut.forward_maps.clone(), rings });
        }
    }
    Ok((affine_cuts, forward_cuts))
}

fn intersect_compiled_cuts(mut rings: Vec<Ring>, cuts: &[Vec<Ring>]) -> Vec<Ring> {
    for cut_rings in cuts {
        if rings.is_empty() {
            break;
        }
        rings = intersect_regions(&rings, cut_rings, FillRule::NonZero);
    }
    rings
}

fn clip_body_core(rings: Vec<Ring>, body: &BalloonBody, transform: Affine64) -> Result<Vec<Ring>, ComposeError> {
    let Some(core) = body.core().map_err(ComposeError::InvalidFrame)? else {
        return Ok(rings);
    };
    let core_rings = flatten_and_normalize(&core, FillRule::NonZero, transform)?;
    Ok(intersect_regions(&rings, &core_rings, FillRule::NonZero))
}

fn resolve_static_operand(
    op: &Operand,
    sources: Option<&AreaSources>,
    is_region: bool,
    has_scale: bool,
) -> Result<CachedRegionOp, ComposeError> {
    match op {
        Operand::Owned { geometry, rule, transform } => {
            Ok(CachedRegionOp::Static(flatten_and_normalize(geometry, *rule, *transform)?))
        }
        Operand::Linked { link, part_key } => {
            let src = sources.ok_or(ComposeError::InvalidFrame("Linked area operand missing resolved sources"))?;
            let shape: &LinkedAreaShape = src
                .context
                .linked
                .get(&(*link, *part_key))
                .ok_or(ComposeError::InvalidFrame("Linked area operand not resolved"))?;
            let (own_affine_cuts, _) = compile_cuts(&shape.own_cuts, false)?;
            if is_region && *part_key > 0 && has_scale && let Some(body) = &shape.body {
                let master = BalloonBody { scale: 1.0, ..body.clone() };
                let (geo, rule) = master.outline().map_err(ComposeError::InvalidFrame)?;
                let master_rings = clip_body_core(flatten_and_normalize(&geo, rule, shape.transform)?, &master, shape.transform)?;
                Ok(CachedRegionOp::GrowingBody {
                    master_rings,
                    pin_in_frame: shape.transform.map(body.pin),
                    default_scale: body.scale,
                    own_affine_cuts,
                })
            } else {
                let mut rings = flatten_and_normalize(&shape.geometry, shape.rule, shape.transform)?;
                if is_region && *part_key > 0 && let Some(body) = &shape.body {
                    rings = clip_body_core(rings, body, shape.transform)?;
                }
                Ok(CachedRegionOp::Static(intersect_compiled_cuts(rings, &own_affine_cuts)))
            }
        }
    }
}

fn build_static_area_data(
    frame: &Frame,
    sources: Option<&AreaSources>,
    has_scale: bool,
) -> Result<StaticAreaData, ComposeError> {
    let mut exclusion_shapes = Vec::new();
    for ex in frame.exclusions.as_deref().unwrap_or(&[]) {
        let CachedRegionOp::Static(rings) = resolve_static_operand(&ex.operand, sources, false, false)? else {
            unreachable!();
        };
        let expanded = expand_exclusion(rings, ex.distance);
        if !expanded.is_empty() {
            exclusion_shapes.push(expanded);
        }
    }
    let combined_exclusions = union_normalized(&exclusion_shapes);
    let text_cuts: &[AreaCut] = sources.map_or(&[], |s| s.context.text_cuts.as_slice());
    let (text_affine_cuts, text_forward_cuts) = compile_cuts(text_cuts, true)?;

    match frame.kind {
        FrameKind::Area => {
            let raw_regions = frame.regions.as_deref().ok_or(ComposeError::InvalidFrame("Area frame missing regions"))?;
            let mut regions = Vec::with_capacity(raw_regions.len());
            for region in raw_regions {
                let mut operands = Vec::with_capacity(region.operands.len());
                for op in region.operands.iter() {
                    operands.push(resolve_static_operand(op, sources, true, has_scale)?);
                }
                regions.push(StaticRegionSpec { operands, padding: region.padding });
            }
            Ok(StaticAreaData {
                combined_exclusions,
                text_affine_cuts,
                text_forward_cuts,
                regions,
                box_size: None,
            })
        }
        FrameKind::Box => {
            let size = frame.size.ok_or(ComposeError::InvalidFrame("Box frame missing size"))?;
            Ok(StaticAreaData {
                combined_exclusions,
                text_affine_cuts: Vec::new(),
                text_forward_cuts: Vec::new(),
                regions: Vec::new(),
                box_size: Some(size),
            })
        }
        _ => Err(ComposeError::InvalidFrame("Expected area or box frame")),
    }
}

fn materialize_regions(
    data: &StaticAreaData,
    body_scale: Option<f64>,
) -> Result<Vec<PreparedRegion>, ComposeError> {
    if let Some([w, h]) = data.box_size {
        let rect = vec![Ring::simple(vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]])];
        let rings = if data.combined_exclusions.is_empty() {
            rect
        } else {
            difference_regions(&rect, &data.combined_exclusions, FillRule::NonZero)
        };
        return Ok(vec![PreparedRegion {
            rings,
            bounds: Some([0.0, 0.0, w, h]),
            forward_cuts: Vec::new(),
            padding: Padding::Disk(0.0),
        }]);
    }

    let mut out = Vec::with_capacity(data.regions.len());
    for reg in &data.regions {
        let mut parts = Vec::with_capacity(reg.operands.len());
        for op in &reg.operands {
            let rings = match op {
                CachedRegionOp::Static(r) => r.clone(),
                CachedRegionOp::GrowingBody {
                    master_rings,
                    pin_in_frame: [px, py],
                    default_scale,
                    own_affine_cuts,
                } => {
                    let scale = body_scale.unwrap_or(*default_scale);
                    let scaled: Vec<Ring> = if (scale - 1.0).abs() <= 1e-12 {
                        master_rings.clone()
                    } else {
                        master_rings
                            .iter()
                            .map(|ring| Ring {
                                points: ring
                                    .points
                                    .iter()
                                    .map(|&[x, y]| [px + (x - px) * scale, py + (y - py) * scale])
                                    .collect(),
                                edge_ids: ring.edge_ids.clone(),
                            })
                            .collect()
                    };
                    intersect_compiled_cuts(scaled, own_affine_cuts)
                }
            };
            if !rings.is_empty() {
                parts.push(rings);
            }
        }
        let mut rings = if parts.len() == 1 {
            parts.into_iter().next().unwrap()
        } else {
            union_normalized(&parts)
        };
        rings = intersect_compiled_cuts(rings, &data.text_affine_cuts);
        let mut subtract = padding_cut_rings(&rings, reg.padding);
        if !data.combined_exclusions.is_empty() {
            subtract.extend(data.combined_exclusions.iter().cloned());
        }
        if !subtract.is_empty() && !rings.is_empty() {
            rings = difference_regions(&rings, &subtract, FillRule::NonZero);
        }
        let bounds = rings_bounds(&rings);
        out.push(PreparedRegion {
            rings,
            bounds,
            forward_cuts: data.text_forward_cuts.clone(),
            padding: reg.padding,
        });
    }
    Ok(out)
}

fn to_in_blk(p: [f64; 2], is_vertical: bool) -> [f64; 2] {
    if is_vertical { [p[1], p[0]] } else { [p[0], p[1]] }
}

fn from_in_blk(u: f64, v: f64, is_vertical: bool) -> [f64; 2] {
    if is_vertical { [v, u] } else { [u, v] }
}

fn forward_cuts_admit_column(
    cuts: &[CompiledForwardCut],
    padding: Padding,
    u: f64,
    b0: f64,
    b1: f64,
    is_vertical: bool,
) -> bool {
    let (v_lo, v_hi, u_offsets): (f64, f64, &[[f64; 2]]) = match padding {
        Padding::Edges([l, t, r, b]) if is_vertical => (b0 - l, b1 + r, &[[0.0, 0.0], [-t, 0.0], [b, 0.0]]),
        Padding::Edges([l, t, r, b]) => (b0 - t, b1 + b, &[[0.0, 0.0], [-l, 0.0], [r, 0.0]]),
        Padding::Disk(rad) if rad > 0.0 => {
            let d = rad * std::f64::consts::FRAC_1_SQRT_2;
            (b0 - rad, b1 + rad, &[[0.0, 0.0], [-rad, 0.0], [rad, 0.0], [-d, -d], [d, -d], [-d, d], [d, d]])
        }
        Padding::Disk(_) => (b0, b1, &[[0.0, 0.0]]),
    };
    let v_steps = (((v_hi - v_lo).abs() / 4.0).ceil() as usize).clamp(2, 16);
    for cut in cuts {
        for k in 0..=v_steps {
            let v = v_lo + (v_hi - v_lo) * (k as f64 / v_steps as f64);
            for &[du, dv] in u_offsets {
                let pt = from_in_blk(u + du, (v + dv).clamp(v_lo, v_hi), is_vertical);
                let Some(mapped) = cut.maps.iter().try_fold(pt, |cur, m| m.map(cur)) else {
                    return false;
                };
                if !point_in_rings(mapped, &cut.rings) {
                    return false;
                }
            }
        }
    }
    true
}

fn refine_interval_forward_cuts(
    [u0, u1]: [f64; 2],
    cuts: &[CompiledForwardCut],
    padding: Padding,
    b0: f64,
    b1: f64,
    is_vertical: bool,
    out: &mut Vec<[f64; 2]>,
) {
    let span = u1 - u0;
    if span <= 1e-4 {
        return;
    }
    let steps = ((span / 2.0).ceil() as usize).clamp(8, 256);
    let admits = |u: f64| forward_cuts_admit_column(cuts, padding, u, b0, b1, is_vertical);
    let bisect = |mut lo: f64, mut hi: f64, lo_in: bool| -> f64 {
        for _ in 0..10 {
            let mid = 0.5 * (lo + hi);
            if admits(mid) == lo_in { lo = mid; } else { hi = mid; }
        }
        if lo_in { lo } else { hi }
    };
    let (mut prev_u, mut prev_in) = (u0, admits(u0));
    let mut run_start = prev_in.then_some(u0);
    for k in 1..=steps {
        let u = u0 + span * (k as f64 / steps as f64);
        let cur_in = admits(u);
        if cur_in != prev_in {
            let edge = bisect(prev_u, u, prev_in);
            if prev_in {
                if let Some(s) = run_start.take() && edge - s > 1e-3 {
                    out.push([s, edge]);
                }
            } else {
                run_start = Some(edge);
            }
        }
        (prev_u, prev_in) = (u, cur_in);
    }
    if let Some(s) = run_start && u1 - s > 1e-3 {
        out.push([s, u1]);
    }
}

pub(crate) fn free_intervals_in_band(
    region: &PreparedRegion,
    b0: f64,
    b1: f64,
    writing: WritingMode,
) -> Vec<[f64; 2]> {
    let Some([bx0, by0, bx1, by1]) = region.bounds else {
        return Vec::new();
    };
    let is_vertical = writing != WritingMode::HorizontalTb;
    let (u_min, u_max, v_min, v_max) = if is_vertical { (by0, by1, bx0, bx1) } else { (bx0, bx1, by0, by1) };
    if b0 > v_max + 1e-9 || b1 < v_min - 1e-9 {
        return Vec::new();
    }

    if (b1 - b0).abs() <= 1e-9 {
        let mut xs = Vec::new();
        for ring in &region.rings {
            let n = ring.points.len();
            for i in 0..n {
                let [u0, v0] = to_in_blk(ring.points[i], is_vertical);
                let [u1, v1] = to_in_blk(ring.points[(i + 1) % n], is_vertical);
                if (v0 > b0) != (v1 > b0) {
                    xs.push(u0 + (b0 - v0) * (u1 - u0) / (v1 - v0));
                }
            }
        }
        xs.sort_by(f64::total_cmp);
        return xs.as_chunks::<2>().0.iter().copied().filter(|&[a, b]| b - a > EPS).collect();
    }

    let mut forbidden: Vec<[f64; 2]> = Vec::new();
    for ring in &region.rings {
        let n = ring.points.len();
        for i in 0..n {
            let [u0, v0] = to_in_blk(ring.points[i], is_vertical);
            let [u1, v1] = to_in_blk(ring.points[(i + 1) % n], is_vertical);
            if v0.max(v1) <= b0 + 1e-9 || v0.min(v1) >= b1 - 1e-9 {
                continue;
            }
            let dv = v1 - v0;
            if dv.abs() <= 1e-12 {
                forbidden.push([u0.min(u1), u0.max(u1)]);
            } else {
                let (mut t0, mut t1) = ((b0 - v0) / dv, (b1 - v0) / dv);
                if t0 > t1 {
                    std::mem::swap(&mut t0, &mut t1);
                }
                let (ta, tb) = (t0.clamp(0.0, 1.0), t1.clamp(0.0, 1.0));
                if tb >= ta {
                    let (ua, ub) = (u0 + (u1 - u0) * ta, u0 + (u1 - u0) * tb);
                    forbidden.push([ua.min(ub), ua.max(ub)]);
                }
            }
        }
    }
    forbidden.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    let mut merged: Vec<[f64; 2]> = Vec::with_capacity(forbidden.len());
    for seg in forbidden {
        if let Some(last) = merged.last_mut() && seg[0] <= last[1] + 1e-9 {
            last[1] = last[1].max(seg[1]);
        } else {
            merged.push(seg);
        }
    }

    let mid_v = 0.5 * (b0 + b1);
    let mut raw = Vec::new();
    let mut cursor = u_min;
    for [f0, f1] in merged {
        if f0 > cursor + EPS && point_in_rings(from_in_blk(0.5 * (cursor + f0), mid_v, is_vertical), &region.rings) {
            raw.push([cursor, f0]);
        }
        cursor = cursor.max(f1);
    }
    if u_max > cursor + EPS && point_in_rings(from_in_blk(0.5 * (cursor + u_max), mid_v, is_vertical), &region.rings) {
        raw.push([cursor, u_max]);
    }
    if region.forward_cuts.is_empty() {
        return raw;
    }
    let mut refined = Vec::new();
    for iv in raw {
        refine_interval_forward_cuts(iv, &region.forward_cuts, region.padding, b0, b1, is_vertical, &mut refined);
    }
    refined
}

#[derive(Clone, Copy)]
struct BlockAxis {
    writing: WritingMode,
    is_box: bool,
    start: f64,
    extent: f64,
    sign: f64,
}

impl BlockAxis {
    fn from_bounds([x0, y0, x1, y1]: [f64; 4], writing: WritingMode, is_box: bool) -> Self {
        match writing {
            WritingMode::HorizontalTb => Self { writing, is_box, start: y0, extent: (y1 - y0).max(0.0), sign: 1.0 },
            WritingMode::VerticalRl => Self { writing, is_box, start: x1, extent: (x1 - x0).max(0.0), sign: -1.0 },
            WritingMode::VerticalLr => Self { writing, is_box, start: x0, extent: (x1 - x0).max(0.0), sign: 1.0 },
        }
    }

    fn coord(&self, offset: f64) -> f64 {
        self.start + self.sign * offset
    }

    fn band_before(&self, band: &LineBandMetrics) -> f64 {
        if self.writing == WritingMode::VerticalLr { band.descent + band.under_lanes() } else { band.ascent + band.over_lanes() }
    }

    fn band_after(&self, band: &LineBandMetrics) -> f64 {
        if self.writing == WritingMode::VerticalLr { band.ascent + band.over_lanes() } else { band.descent + band.under_lanes() }
    }

    fn band_span(&self, baseline_off: f64, band: &LineBandMetrics) -> [f64; 2] {
        let mut lo_off = baseline_off - self.band_before(band);
        let hi_off = baseline_off + self.band_after(band);
        if self.is_box {
            lo_off = lo_off.max(0.0);
        }
        let (a, b) = (self.coord(lo_off), self.coord(hi_off));
        [a.min(b), a.max(b)]
    }

    fn baseline_origin(&self, inline_origin: f64, baseline_off: f64) -> [f64; 2] {
        let (blk, inl) = (canon_f64(self.coord(baseline_off)), canon_f64(inline_origin));
        if self.writing == WritingMode::HorizontalTb { [inl, blk] } else { [blk, inl] }
    }

    fn tangent(&self) -> [f64; 2] {
        if self.writing == WritingMode::HorizontalTb { [1.0, 0.0] } else { [0.0, 1.0] }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StoryCursor {
    para: usize,
    unit: usize,
    is_first_line_of_para: bool,
    trailing_empty_line_after_lsep: bool,
    prev_para_after_bits: u64,
}

impl StoryCursor {
    fn start() -> Self {
        Self { para: 0, unit: 0, is_first_line_of_para: true, trailing_empty_line_after_lsep: false, prev_para_after_bits: 0.0f64.to_bits() }
    }
    fn prev_para_after(self) -> f64 { f64::from_bits(self.prev_para_after_bits) }
    fn set_prev_para_after(&mut self, v: f64) { self.prev_para_after_bits = v.to_bits(); }
}

struct FlowCtx<'a> {
    story: &'a Story,
    paragraphs: &'a [Paragraph],
    shaped: &'a [ShapedParagraph],
    preps: &'a [ParaMetrics],
}

struct RegionTarget<'a> {
    region: &'a PreparedRegion,
    region_idx: u64,
    axis: BlockAxis,
}

#[derive(Clone, Copy)]
struct PieceMeta {
    row_slot: usize,
    iv: [f64; 2],
    indents: (f64, f64),
    slot: EvenSlot,
    ended_hard: bool,
}

struct RowFill {
    lines: Vec<PlacedLine>,
    meta: Vec<PieceMeta>,
    band: LineBandMetrics,
    next: StoryCursor,
    consumed_end: usize,
}

fn row_candidate_offsets(
    target: &RegionTarget<'_>,
    from_off: f64,
    before: f64,
    after: f64,
) -> Vec<f64> {
    let mut keys = BTreeSet::new();
    let max_b = target.axis.extent - after;
    let min_b = if target.axis.is_box { from_off.max(0.0) } else { from_off.max(before) };
    if min_b > max_b + EPS {
        return Vec::new();
    }
    let max_b = max_b.max(min_b);
    let mut push = |off: f64| {
        if off >= min_b - EPS && off <= max_b + EPS {
            keys.insert((off.clamp(min_b, max_b) * 2.0).round() as u64);
        }
    };
    push(min_b);
    let is_vertical = target.axis.writing != WritingMode::HorizontalTb;
    for ring in &target.region.rings {
        let n = ring.points.len();
        for i in 0..n {
            let v_prev = to_in_blk(ring.points[(i + n - 1) % n], is_vertical)[1];
            let v_cur = to_in_blk(ring.points[i], is_vertical)[1];
            let v_next = to_in_blk(ring.points[(i + 1) % n], is_vertical)[1];
            if (v_cur - v_prev) * (v_next - v_cur) <= 1e-12 {
                let off = (v_cur - target.axis.start) * target.axis.sign;
                push(off + before + 0.05);
                push(off - after - 0.05);
            }
        }
    }
    let step = ((before + after).max(2.0) * 0.25).clamp(1.5, 4.0);
    let mut cur = min_b;
    while cur < max_b {
        push(cur);
        cur += step;
    }
    push(max_b);
    keys.into_iter().map(|k| k as f64 * 0.5).collect()
}

fn ordered_intervals(intervals: &[[f64; 2]], writing: WritingMode, para_level: u8) -> Vec<[f64; 2]> {
    let mut list = intervals.to_vec();
    if writing == WritingMode::HorizontalTb && para_level % 2 == 1 {
        list.reverse();
    }
    list
}

#[allow(clippy::too_many_arguments)]
fn try_fill_row_at(
    target: &RegionTarget<'_>,
    row_num: u64,
    row_slot: usize,
    baseline_off: f64,
    ctx: &FlowCtx<'_>,
    cursor: StoryCursor,
    allow_emergency: bool,
    avoid_single_letter: bool,
    work: &mut Work<'_>,
) -> Result<Option<RowFill>, ComposeError> {
    let p_idx = cursor.para;
    let (para, sp, prep) = (&ctx.paragraphs[p_idx], &ctx.shaped[p_idx], &ctx.preps[p_idx]);
    let para_style = &ctx.story.paragraphs[para.para_style];
    let (writing, tangent) = (target.axis.writing, target.axis.tangent());

    if cursor.trailing_empty_line_after_lsep || sp.units.is_empty() {
        let band = prep.fallback_band;
        let [b0, b1] = target.axis.band_span(baseline_off, &band);
        let intervals = ordered_intervals(&free_intervals_in_band(target.region, b0, b1, writing), writing, para.paragraph_level);
        let Some(&iv) = intervals.first() else { return Ok(None); };
        let (story_at, unit_at, align_empty) = if cursor.trailing_empty_line_after_lsep {
            let at = sp.units.last().map_or(para.story_end, |u| u.story_end);
            ((at, at), sp.units.len(), false)
        } else {
            ((para.story_start, para.story_end), 0, true)
        };
        let piece = build_empty_placed_line(
            row_num, target.region_idx, p_idx, para, sp, ctx.story, story_at, unit_at,
            Some(iv[1] - iv[0]), align_empty, target.axis.baseline_origin(iv[0], baseline_off), tangent, band,
        );
        let meta = PieceMeta {
            row_slot,
            iv,
            indents: (0.0, 0.0),
            slot: EvenSlot { measure: iv[1] - iv[0], edge: Some(iv[1] - iv[0]) },
            ended_hard: false,
        };
        let mut next = StoryCursor { para: p_idx + 1, unit: 0, is_first_line_of_para: true, trailing_empty_line_after_lsep: false, prev_para_after_bits: 0 };
        next.set_prev_para_after(prep.p_after);
        return Ok(Some(RowFill { lines: vec![piece], meta: vec![meta], band, next, consumed_end: para.story_end }));
    }

    let box_inline_end = target.region.bounds.map_or(0.0, |b| {
        if writing == WritingMode::HorizontalTb { b[2] } else { b[3] }
    });
    let is_rtl_h = writing == WritingMode::HorizontalTb && para.paragraph_level % 2 == 1;

    let mut row_band = compute_band_metrics(
        &sp.units, &prep.unit_metrics, cursor.unit, (cursor.unit + 1).min(sp.units.len()),
        ctx.story, &sp.annotations, writing, prep.fallback_band,
    );

    for _ in 0..4 {
        let [b0, b1] = target.axis.band_span(baseline_off, &row_band);
        let intervals = ordered_intervals(&free_intervals_in_band(target.region, b0, b1, writing), writing, para.paragraph_level);
        if intervals.is_empty() {
            return Ok(None);
        }
        let (mut u_cur, mut row_ended_hard) = (cursor.unit, false);
        let mut pieces_spec = Vec::new();
        for (iv_idx, &iv) in intervals.iter().enumerate() {
            if u_cur >= sp.units.len() || row_ended_hard {
                break;
            }
            work.charge_transitions(1)?;
            let iv_w = iv[1] - iv[0];
            let (s_raw, e_raw) = paragraph_indents(para_style, sp.insertion_base_size, cursor.is_first_line_of_para && pieces_spec.is_empty());
            let (s_ind, e_ind) = (if iv_idx == 0 { s_raw } else { 0.0 }, if iv_idx + 1 == intervals.len() { e_raw } else { 0.0 });
            let avail = iv_w - s_ind - e_ind;
            if avail <= EPS {
                continue;
            }
            let at_box_outer = target.axis.is_box
                && if is_rtl_h { iv[0].abs() <= EPS } else { (iv[1] - box_inline_end).abs() <= EPS };
            let edge = if at_box_outer { None } else { Some(iv_w - s_ind) };
            let piece_emergency = allow_emergency
                && (pieces_spec.is_empty()
                    || (target.axis.is_box && sp.units[u_cur].break_before == BreakKind::Emergency));
            let Some((end, ended_hard)) = find_next_line_break(
                &sp.units, &prep.unit_metrics, u_cur, u_cur + 1, Some(avail), edge, prep.hanging_stops,
                &prep.stop_ink_ends, piece_emergency,
            ) else {
                continue;
            };
            if end == u_cur {
                continue;
            }
            if avoid_single_letter
                && !target.axis.is_box
                && para_style.breaks.unwrap_or(LineBreaks::Ordinary) == LineBreaks::Even
            {
                let (seg_start, seg_end) = prep.segment_bounds(u_cur, sp.units.len());
                if prep.letters_in(seg_start, seg_end) >= 2
                    && prep.letters_in(u_cur, end) <= 1
                    && !ended_hard
                    && prep.letters_in(end, seg_end) > 0
                {
                    continue;
                }
            }
            pieces_spec.push((iv, u_cur, end, ended_hard, s_ind, e_ind, avail, edge));
            u_cur = end;
            if ended_hard {
                row_ended_hard = true;
                break;
            }
            if !target.axis.is_box
                && end < sp.units.len()
                && sp.units[end].break_before == BreakKind::Emergency
            {
                break;
            }
        }
        if pieces_spec.is_empty() {
            return Ok(None);
        }

        let actual_band = compute_band_metrics(
            &sp.units, &prep.unit_metrics, pieces_spec[0].1, pieces_spec.last().unwrap().2,
            ctx.story, &sp.annotations, writing, prep.fallback_band,
        );
        if target.axis.band_before(&actual_band) > target.axis.band_before(&row_band) + 1e-4
            || target.axis.band_after(&actual_band) > target.axis.band_after(&row_band) + 1e-4
        {
            row_band = LineBandMetrics {
                ascent: row_band.ascent.max(actual_band.ascent),
                descent: row_band.descent.max(actual_band.descent),
                leading: row_band.leading.max(actual_band.leading),
                sideways_baseline_shift: actual_band.sideways_baseline_shift,
                over_underline: row_band.over_underline.max(actual_band.over_underline),
                over_emphasis: row_band.over_emphasis.max(actual_band.over_emphasis),
                over_reading: row_band.over_reading.max(actual_band.over_reading),
                under_underline: row_band.under_underline.max(actual_band.under_underline),
                under_emphasis: row_band.under_emphasis.max(actual_band.under_emphasis),
                under_reading: row_band.under_reading.max(actual_band.under_reading),
            };
            continue;
        }

        let mut placed = Vec::with_capacity(pieces_spec.len());
        let mut meta = Vec::with_capacity(pieces_spec.len());
        let mut last_story_end = para.story_start;
        for (i, &(iv, start, end, ended_hard, s_ind, e_ind, avail, edge)) in pieces_spec.iter().enumerate() {
            let is_last = (i + 1 == pieces_spec.len()) && (end >= sp.units.len() || ended_hard);
            let line = build_placed_line(
                row_num, target.region_idx, p_idx, para, sp, &prep.unit_metrics, ctx.story,
                start, end, is_last, Some(iv[1] - iv[0]), (s_ind, e_ind),
                target.axis.baseline_origin(iv[0], baseline_off), tangent, actual_band,
            );
            last_story_end = line.story_end;
            placed.push(line);
            meta.push(PieceMeta {
                row_slot,
                iv,
                indents: (s_ind, e_ind),
                slot: EvenSlot { measure: avail, edge },
                ended_hard,
            });
        }

        let final_end = pieces_spec.last().unwrap().2;
        let mut next = cursor;
        if final_end >= sp.units.len() {
            if row_ended_hard && sp.units[final_end - 1].kind == UnitKind::HardBreak && para.text.ends_with('\u{2028}') {
                (next.unit, next.is_first_line_of_para, next.trailing_empty_line_after_lsep) = (final_end, false, true);
            } else {
                (next.para, next.unit, next.is_first_line_of_para, next.trailing_empty_line_after_lsep) = (p_idx + 1, 0, true, false);
                next.set_prev_para_after(prep.p_after);
                last_story_end = para.story_end;
            }
        } else {
            (next.unit, next.is_first_line_of_para) = (final_end, false);
        }
        return Ok(Some(RowFill { lines: placed, meta, band: actual_band, next, consumed_end: last_story_end }));
    }
    Ok(None)
}

fn any_region_fits_intact(
    regions: &[PreparedRegion],
    axis_template: BlockAxis,
    ctx: &FlowCtx<'_>,
    cursor: StoryCursor,
    seed_band: &LineBandMetrics,
    avoid_single_letter: bool,
    work: &mut Work<'_>,
) -> Result<bool, ComposeError> {
    if regions.is_empty() || cursor.para >= ctx.paragraphs.len() {
        return Ok(false);
    }
    for region in regions {
        let Some(bounds) = region.bounds else { continue };
        let axis = BlockAxis::from_bounds(bounds, axis_template.writing, axis_template.is_box);
        if axis.extent <= EPS {
            continue;
        }
        let target = RegionTarget { region, region_idx: 0, axis };
        let (before, after) = (axis.band_before(seed_band), axis.band_after(seed_band));
        for cand in row_candidate_offsets(&target, before, before, after) {
            if try_fill_row_at(&target, 0, 0, cand, ctx, cursor, false, avoid_single_letter, work)?.is_some() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[derive(Clone)]
struct RegionFlowPass {
    lines: Vec<PlacedLine>,
    piece_meta: Vec<PieceMeta>,
    row_baselines: Vec<f64>,
    row_bands: Vec<LineBandMetrics>,
    start_offset: f64,
    stack_end: f64,
    end_cursor: StoryCursor,
    consumed_end: usize,
}

fn interval_covered(intervals: &[[f64; 2]], iv: [f64; 2]) -> bool {
    intervals.iter().any(|&[a, b]| a <= iv[0] + 1e-3 && b >= iv[1] - 1e-3)
}

fn lines_have_single_letter(lines: &[PlacedLine], ctx: &FlowCtx<'_>) -> bool {
    let mut i = 0usize;
    while i < lines.len() {
        let p_idx = lines[i].para_index;
        let (para, sp, prep) = (&ctx.paragraphs[p_idx], &ctx.shaped[p_idx], &ctx.preps[p_idx]);
        let mut end = i + 1;
        while end < lines.len() && lines[end].para_index == p_idx {
            let (ps, pe) = lines[end - 1].unit_range;
            if pe > ps && sp.units[pe - 1].kind == UnitKind::HardBreak {
                break;
            }
            end += 1;
        }
        if end - i >= 2
            && ctx.story.paragraphs[para.para_style].breaks.unwrap_or(LineBreaks::Ordinary) == LineBreaks::Even
        {
            let seg_start = lines[i].unit_range.0;
            let seg_end = lines[end - 1].unit_range.1;
            if prep.letters_in(seg_start, seg_end) >= 2
                && lines[i..end].iter().any(|l| prep.letters_in(l.unit_range.0, l.unit_range.1) <= 1)
            {
                return true;
            }
        }
        i = end;
    }
    false
}

fn balance_even_lines(
    target: &RegionTarget<'_>,
    ctx: &FlowCtx<'_>,
    pass: &mut RegionFlowPass,
    avoid_single_letter: bool,
    work: &mut Work<'_>,
) -> Result<(), ComposeError> {
    let writing = target.axis.writing;
    let tangent = target.axis.tangent();
    let mut seg_pi_start = 0usize;
    while seg_pi_start < pass.lines.len() {
        let p_idx = pass.lines[seg_pi_start].para_index;
        let (para, sp, prep) = (&ctx.paragraphs[p_idx], &ctx.shaped[p_idx], &ctx.preps[p_idx]);
        let para_style = &ctx.story.paragraphs[para.para_style];
        let mut seg_pi_end = seg_pi_start + 1;
        while seg_pi_end < pass.lines.len()
            && pass.lines[seg_pi_end].para_index == p_idx
            && !pass.piece_meta[seg_pi_end - 1].ended_hard
        {
            seg_pi_end += 1;
        }

        let k_pieces = seg_pi_end - seg_pi_start;
        let seg_start = pass.lines[seg_pi_start].unit_range.0;
        let seg_end = pass.lines[seg_pi_end - 1].unit_range.1;
        let seg_ended_hard = pass.piece_meta[seg_pi_end - 1].ended_hard;
        let seg_complete = seg_end >= sp.units.len() || seg_ended_hard;
        let seg_starts_clean = seg_start == 0
            || sp.units[seg_start - 1].kind == UnitKind::HardBreak;

        if para_style.breaks.unwrap_or(LineBreaks::Ordinary) == LineBreaks::Even
            && k_pieces >= 2
            && seg_complete
            && seg_starts_clean
            && seg_end > seg_start
        {
            let slots: Vec<EvenSlot> = pass.piece_meta[seg_pi_start..seg_pi_end]
                .iter()
                .map(|m| m.slot)
                .collect();
            let try_min = if avoid_single_letter && !target.axis.is_box && prep.letters_in(seg_start, seg_end) >= 2 {
                find_even_breaks_for_slots(
                    &sp.units,
                    &prep.unit_metrics,
                    seg_start,
                    seg_end,
                    &slots,
                    prep.hanging_stops,
                    &prep.stop_ink_ends,
                    Some((&prep.letter_prefix, 2)),
                    work,
                )?
            } else {
                None
            };
            let chosen = match try_min {
                Some(ranges) => Some(ranges),
                None => find_even_breaks_for_slots(
                    &sp.units,
                    &prep.unit_metrics,
                    seg_start,
                    seg_end,
                    &slots,
                    prep.hanging_stops,
                    &prep.stop_ink_ends,
                    None,
                    work,
                )?,
            };
            if let Some(new_ranges) = chosen {
                let mut touched_rows: Vec<(usize, LineBandMetrics)> = Vec::new();
                let mut valid = true;
                let mut idx = 0usize;
                while idx < k_pieces {
                    let row_slot = pass.piece_meta[seg_pi_start + idx].row_slot;
                    let mut end_idx = idx + 1;
                    while end_idx < k_pieces && pass.piece_meta[seg_pi_start + end_idx].row_slot == row_slot {
                        end_idx += 1;
                    }
                    let row_u_start = new_ranges[idx].0;
                    let row_u_end = new_ranges[end_idx - 1].1;
                    let new_band = compute_band_metrics(
                        &sp.units, &prep.unit_metrics, row_u_start, row_u_end,
                        ctx.story, &sp.annotations, writing, prep.fallback_band,
                    );
                    let orig_band = pass.row_bands[row_slot];
                    let before_grew = target.axis.band_before(&new_band) > target.axis.band_before(&orig_band) + 1e-4;
                    let after_grew = target.axis.band_after(&new_band) > target.axis.band_after(&orig_band) + 1e-4;
                    if before_grew || after_grew {
                        let base = pass.row_baselines[row_slot];
                        if (!target.axis.is_box && base - target.axis.band_before(&new_band) < -EPS)
                            || base + target.axis.band_after(&new_band) > target.axis.extent + EPS
                        {
                            valid = false;
                            break;
                        }
                        if row_slot > 0 {
                            let prev_base = pass.row_baselines[row_slot - 1];
                            let prev_after = target.axis.band_after(&pass.row_bands[row_slot - 1]);
                            if prev_base + prev_after > base - target.axis.band_before(&new_band) + 1e-4 {
                                valid = false;
                                break;
                            }
                        }
                        if row_slot + 1 < pass.row_baselines.len() {
                            let next_base = pass.row_baselines[row_slot + 1];
                            let next_before = target.axis.band_before(&pass.row_bands[row_slot + 1]);
                            if base + target.axis.band_after(&new_band) > next_base - next_before + 1e-4 {
                                valid = false;
                                break;
                            }
                        }
                        let [b0, b1] = target.axis.band_span(base, &new_band);
                        let ivs = free_intervals_in_band(target.region, b0, b1, writing);
                        if !(idx..end_idx).all(|j| interval_covered(&ivs, pass.piece_meta[seg_pi_start + j].iv)) {
                            valid = false;
                            break;
                        }
                    }
                    touched_rows.push((row_slot, new_band));
                    idx = end_idx;
                }

                if valid {
                    for (row_slot, new_band) in touched_rows {
                        pass.row_bands[row_slot] = new_band;
                        let end = pass.row_baselines[row_slot] + target.axis.band_after(&new_band);
                        if end > pass.stack_end {
                            pass.stack_end = end;
                        }
                    }
                    for (j, &(s, e)) in new_ranges.iter().enumerate() {
                        let pi = seg_pi_start + j;
                        let meta = pass.piece_meta[pi];
                        let row_num = pass.lines[pi].row;
                        let band = pass.row_bands[meta.row_slot];
                        let base = pass.row_baselines[meta.row_slot];
                        let is_last = (j + 1 == k_pieces) && (e >= sp.units.len() || seg_ended_hard);
                        pass.lines[pi] = build_placed_line(
                            row_num, target.region_idx, p_idx, para, sp, &prep.unit_metrics, ctx.story,
                            s, e, is_last, Some(meta.iv[1] - meta.iv[0]), meta.indents,
                            target.axis.baseline_origin(meta.iv[0], base), tangent, band,
                        );
                    }
                }
            }
        }
        seg_pi_start = seg_pi_end;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn flow_single_region(
    target: &RegionTarget<'_>,
    regions_after: &[PreparedRegion],
    first_row_num: u64,
    ctx: &FlowCtx<'_>,
    start_cursor: StoryCursor,
    start_consumed: usize,
    start_block_offset: f64,
    forced_baselines: Option<&[f64]>,
    allow_region_emergency: bool,
    avoid_single_letter: bool,
    outline_cache: &mut OutlineCache,
    work: &mut Work<'_>,
) -> Result<RegionFlowPass, ComposeError> {
    let mut lines = Vec::new();
    let mut piece_meta = Vec::new();
    let mut row_bands = Vec::new();
    let mut stack = LineStack::new(target.axis.writing, true);
    let mut cursor = start_cursor;
    let mut consumed_end = start_consumed;

    while cursor.para < ctx.paragraphs.len() && !work.is_cancelled() {
        let p_idx = cursor.para;
        let (para, sp, prep) = (&ctx.paragraphs[p_idx], &ctx.shaped[p_idx], &ctx.preps[p_idx]);
        let seed_band = if cursor.trailing_empty_line_after_lsep || sp.units.is_empty() {
            prep.fallback_band
        } else {
            compute_band_metrics(
                &sp.units, &prep.unit_metrics, cursor.unit, (cursor.unit + 1).min(sp.units.len()),
                ctx.story, &sp.annotations, target.axis.writing, prep.fallback_band,
            )
        };
        let para_gap = if cursor.is_first_line_of_para && !cursor.trailing_empty_line_after_lsep {
            if p_idx == 0 { prep.p_before } else { cursor.prev_para_after() + prep.p_before }
        } else {
            0.0
        };
        let row_slot = stack.baselines.len();
        let wanted_baseline = if let Some(&forced) = forced_baselines.and_then(|f| f.get(row_slot)) {
            forced
        } else {
            let first_gap = if row_slot == 0 { start_block_offset + para_gap } else { para_gap };
            stack.wanted_baseline(&seed_band, first_gap, || {
                if !target.axis.is_box {
                    if target.axis.writing == WritingMode::VerticalLr { seed_band.descent } else { seed_band.ascent }
                } else if cursor.trailing_empty_line_after_lsep || sp.units.is_empty() {
                    first_line_inset_when_empty(sp, &ctx.story.chars[para.insertion_style], target.axis.writing, outline_cache)
                } else {
                    first_line_inset_of_units(&sp.units[cursor.unit..cursor.unit + 1], &prep.unit_metrics[cursor.unit..cursor.unit + 1], target.axis.writing, outline_cache)
                }
            })
        };

        let (before, after) = (target.axis.band_before(&seed_band), target.axis.band_after(&seed_band));
        if wanted_baseline + after > target.axis.extent + EPS {
            break;
        }
        let row_num = first_row_num + row_slot as u64;
        let can_try_wanted = target.axis.is_box || wanted_baseline - before >= -EPS;
        let mut hit = if can_try_wanted {
            try_fill_row_at(target, row_num, row_slot, wanted_baseline, ctx, cursor, false, avoid_single_letter, work)?
        } else {
            None
        };
        let mut chosen_baseline = wanted_baseline;
        let mut used_emergency = false;

        if hit.is_none() {
            let cands = if forced_baselines.is_none() {
                row_candidate_offsets(target, wanted_baseline, before, after)
            } else {
                Vec::new()
            };
            for &cand in &cands {
                if (cand - wanted_baseline).abs() <= 1e-6 {
                    continue;
                }
                if let Some(found) = try_fill_row_at(target, row_num, row_slot, cand, ctx, cursor, false, avoid_single_letter, work)? {
                    (chosen_baseline, hit) = (cand, Some(found));
                    break;
                }
            }
            if hit.is_none() && allow_region_emergency {
                let continuing_broken_word = !cursor.trailing_empty_line_after_lsep
                    && sp.units.get(cursor.unit).is_some_and(|u| u.break_before == BreakKind::Emergency);
                let fits_elsewhere = !continuing_broken_word
                    && ((!target.axis.is_box
                        && any_region_fits_intact(std::slice::from_ref(target.region), target.axis, ctx, cursor, &seed_band, false, work)?)
                        || any_region_fits_intact(regions_after, target.axis, ctx, cursor, &seed_band, avoid_single_letter, work)?);
                if !fits_elsewhere {
                    if can_try_wanted
                        && let Some(found) = try_fill_row_at(target, row_num, row_slot, wanted_baseline, ctx, cursor, true, avoid_single_letter, work)?
                    {
                        (chosen_baseline, hit, used_emergency) = (wanted_baseline, Some(found), true);
                    }
                    if hit.is_none() {
                        for &cand in &cands {
                            if (cand - wanted_baseline).abs() <= 1e-6 {
                                continue;
                            }
                            if let Some(found) = try_fill_row_at(target, row_num, row_slot, cand, ctx, cursor, true, avoid_single_letter, work)? {
                                (chosen_baseline, hit, used_emergency) = (cand, Some(found), true);
                                break;
                            }
                        }
                    }
                }
            }
        }
        let Some(mut filled) = hit else { break; };

        if forced_baselines.is_none() && !sp.units.is_empty() && !cursor.trailing_empty_line_after_lsep {
            let first_gap = if row_slot == 0 { start_block_offset + para_gap } else { para_gap };
            let exact_base = stack.wanted_baseline(&filled.band, first_gap, || {
                if !target.axis.is_box {
                    if target.axis.writing == WritingMode::VerticalLr { filled.band.descent } else { filled.band.ascent }
                } else {
                    let (s, e) = (filled.lines[0].unit_range.0, filled.lines.last().unwrap().unit_range.1);
                    first_line_inset_of_units(&sp.units[s..e], &prep.unit_metrics[s..e], target.axis.writing, outline_cache)
                }
            });
            let needs_refit = if target.axis.is_box && row_slot == 0 {
                (exact_base - chosen_baseline).abs() > 1e-4
            } else {
                exact_base > chosen_baseline + 1e-4
            };
            if needs_refit
                && exact_base + target.axis.band_after(&filled.band) <= target.axis.extent + EPS
                && let Some(refit) = try_fill_row_at(target, row_num, row_slot, exact_base, ctx, cursor, used_emergency, avoid_single_letter, work)?
            {
                (chosen_baseline, filled) = (exact_base, refit);
            }
        }

        stack.push_at(chosen_baseline, &filled.band);
        row_bands.push(filled.band);
        lines.extend(filled.lines);
        piece_meta.extend(filled.meta);
        (cursor, consumed_end) = (filled.next, filled.consumed_end);
    }

    Ok(RegionFlowPass {
        lines,
        piece_meta,
        row_baselines: stack.baselines,
        row_bands,
        start_offset: start_block_offset,
        stack_end: stack.end,
        end_cursor: cursor,
        consumed_end,
    })
}

fn occupied_span(axis: &BlockAxis, pass: &RegionFlowPass) -> Option<(f64, f64)> {
    let first_b = *pass.row_baselines.first()?;
    let last_b = *pass.row_baselines.last()?;
    let (first_band, last_band) = (pass.row_bands.first()?, pass.row_bands.last()?);
    if axis.is_box {
        Some((pass.start_offset, pass.stack_end))
    } else {
        Some((first_b - axis.band_before(first_band), last_b + axis.band_after(last_band)))
    }
}

fn center_err(axis: &BlockAxis, pass: &RegionFlowPass) -> f64 {
    occupied_span(axis, pass).map_or(f64::INFINITY, |(t, b)| ((t + b) * 0.5 - axis.extent * 0.5).abs())
}

fn better_centered(axis: &BlockAxis, cand: &RegionFlowPass, best: &RegionFlowPass) -> bool {
    if cand.lines.is_empty() {
        return false;
    }
    let (ce, be) = (center_err(axis, cand), center_err(axis, best));
    if (ce <= 0.5) != (be <= 0.5) {
        return ce <= 0.5;
    }
    cand.consumed_end > best.consumed_end || (cand.consumed_end == best.consumed_end && ce + 1e-6 < be)
}

fn try_balance_extra_row(
    target: &RegionTarget<'_>,
    first_row_num: u64,
    ctx: &FlowCtx<'_>,
    pass: &RegionFlowPass,
    avoid_single_letter: bool,
    work: &mut Work<'_>,
) -> Result<Option<RegionFlowPass>, ComposeError> {
    let (Some(last), Some(meta), Some(&base), Some(&band)) =
        (pass.lines.last(), pass.piece_meta.last(), pass.row_baselines.last(), pass.row_bands.last())
    else {
        return Ok(None);
    };
    let (para, sp) = (&ctx.paragraphs[last.para_index], &ctx.shaped[last.para_index]);
    let style = &ctx.story.paragraphs[para.para_style];
    if style.breaks.unwrap_or(LineBreaks::Ordinary) != LineBreaks::Even
        || (last.unit_range.1 < sp.units.len() && !meta.ended_hard)
    {
        return Ok(None);
    }
    let gap = if band.over_lanes() + band.under_lanes() > 0.0 {
        band.leading.max(target.axis.band_after(&band) + target.axis.band_before(&band))
    } else {
        band.leading
    };
    let next_base = base + gap;
    if next_base + target.axis.band_after(&band) > target.axis.extent + EPS {
        return Ok(None);
    }
    let [b0, b1] = target.axis.band_span(next_base, &band);
    let intervals = ordered_intervals(&free_intervals_in_band(target.region, b0, b1, target.axis.writing), target.axis.writing, para.paragraph_level);
    let (s_raw, e_raw) = paragraph_indents(style, sp.insertion_base_size, false);
    let mut cand = pass.clone();
    let (orig_len, slot, seg_end) = (cand.lines.len(), cand.row_baselines.len(), last.unit_range.1);
    let prev_hard = std::mem::replace(&mut cand.piece_meta[orig_len - 1].ended_hard, false);
    for (i, &iv) in intervals.iter().enumerate() {
        let (iv_w, s_ind, e_ind) = (iv[1] - iv[0], if i == 0 { s_raw } else { 0.0 }, if i + 1 == intervals.len() { e_raw } else { 0.0 });
        if iv_w - s_ind - e_ind <= EPS { continue; }
        let mut line = last.clone();
        (line.row, line.unit_range) = (first_row_num + slot as u64, (seg_end, seg_end));
        line.visual_units.clear();
        cand.lines.push(line);
        cand.piece_meta.push(PieceMeta {
            row_slot: slot, iv, indents: (s_ind, e_ind),
            slot: EvenSlot { measure: iv_w - s_ind - e_ind, edge: Some(iv_w - s_ind) }, ended_hard: false,
        });
    }
    if cand.lines.len() == orig_len {
        return Ok(None);
    }
    cand.piece_meta.last_mut().unwrap().ended_hard = prev_hard;
    cand.row_baselines.push(next_base);
    cand.row_bands.push(band);
    cand.stack_end = cand.stack_end.max(next_base + target.axis.band_after(&band));
    balance_even_lines(target, ctx, &mut cand, avoid_single_letter, work)?;
    Ok(cand.lines[orig_len..].iter().all(|l| l.unit_range.1 > l.unit_range.0).then_some(cand))
}

#[allow(clippy::too_many_arguments)]
fn align_and_refit_region(
    target: &RegionTarget<'_>,
    regions_after: &[PreparedRegion],
    first_row_num: u64,
    block_align: BlockAlign,
    ctx: &FlowCtx<'_>,
    start_cursor: StoryCursor,
    start_consumed: usize,
    initial: RegionFlowPass,
    allow_region_emergency: bool,
    balance_even: bool,
    avoid_single_letter: bool,
    outline_cache: &mut OutlineCache,
    work: &mut Work<'_>,
) -> Result<RegionFlowPass, ComposeError> {
    if block_align == BlockAlign::Start || initial.row_baselines.is_empty()
        || (block_align == BlockAlign::Justify && initial.row_baselines.len() <= 1)
    {
        return Ok(initial);
    }
    let current = initial;
    match block_align {
        BlockAlign::Start => Ok(current),
        BlockAlign::Center => {
            let flow_at = |offset: f64, oc: &mut OutlineCache, w: &mut Work<'_>| {
                flow_single_region(
                    target, regions_after, first_row_num, ctx, start_cursor, start_consumed,
                    offset, None, allow_region_emergency, avoid_single_letter, oc, w,
                )
            };
            let mut best = current;
            let mut span = occupied_span(&target.axis, &best);
            let mut tried = Vec::with_capacity(4);
            let mut short_pass: Option<RegionFlowPass> = None;
            let mut narrow_drop: Option<(f64, f64)> = None;
            for _ in 0..4 {
                let Some((top, bottom)) = span else { break; };
                let target_top = (target.axis.extent - (bottom - top).max(0.0)).max(0.0) * 0.5;
                if (target_top - top).abs() < 1e-3 || tried.iter().any(|&t: &f64| (t - target_top).abs() < 1e-3) {
                    break;
                }
                tried.push(target_top);
                let cand = flow_at(target_top, outline_cache, work)?;
                if cand.lines.is_empty() {
                    break;
                }
                if center_err(&target.axis, &cand) < 1e-3 && (cand.consumed_end >= best.consumed_end || center_err(&target.axis, &best) > 0.5) {
                    best = cand;
                    break;
                }
                if cand.consumed_end < best.consumed_end && center_err(&target.axis, &best) <= 0.5
                    && let Some((bt, _)) = occupied_span(&target.axis, &best)
                {
                    narrow_drop = Some((bt, target_top));
                    break;
                }
                span = occupied_span(&target.axis, &cand);
                if let Some((ct, cb)) = span && (ct + cb) * 0.5 < target.axis.extent * 0.5 - 0.5 {
                    short_pass = Some(cand.clone());
                }
                if better_centered(&target.axis, &cand, &best) {
                    best = cand;
                }
            }
            if let Some((mut lo, mut hi)) = narrow_drop {
                for _ in 0..4 {
                    if (hi - lo).abs() <= 0.05 { break; }
                    let mid = 0.5 * (lo + hi);
                    let cand = flow_at(mid, outline_cache, work)?;
                    if cand.consumed_end >= best.consumed_end && !cand.lines.is_empty() {
                        lo = mid;
                        if better_centered(&target.axis, &cand, &best) { best = cand; }
                    } else {
                        hi = mid;
                    }
                }
            }
            if best.end_cursor.para < ctx.paragraphs.len()
                && let Some((top, bottom)) = occupied_span(&target.axis, &best)
                && let Some(band) = best.row_bands.last()
                && top >= band.leading * 0.5 - EPS
                && bottom + band.leading * 0.5 <= target.axis.extent + EPS
            {
                let more = flow_at((top - band.leading * 0.5).max(0.0), outline_cache, work)?;
                if better_centered(&target.axis, &more, &best) {
                    best = more;
                }
            }
            if balance_even
                && let Some(ref sp) = short_pass
                && (center_err(&target.axis, &best) > 0.5 || best.consumed_end < sp.consumed_end)
                && let Some(ext) = try_balance_extra_row(target, first_row_num, ctx, sp, avoid_single_letter, work)?
                && better_centered(&target.axis, &ext, &best)
            {
                best = ext;
            }
            Ok(best)
        }
        BlockAlign::End => {
            let Some((top, bottom)) = occupied_span(&target.axis, &current) else { return Ok(current); };
            let full_target = (target.axis.extent - (bottom - top).max(0.0)).max(0.0);
            let full_cand = flow_single_region(
                target, regions_after, first_row_num, ctx, start_cursor, start_consumed,
                full_target, None, allow_region_emergency, avoid_single_letter, outline_cache, work,
            )?;
            if full_cand.consumed_end >= current.consumed_end && !full_cand.lines.is_empty() {
                return Ok(full_cand);
            }
            let (mut lo, mut hi, mut best) = (top, full_target, current);
            for _ in 0..7 {
                if hi - lo < 0.5 {
                    break;
                }
                let mid = 0.5 * (lo + hi);
                let cand = flow_single_region(
                    target, regions_after, first_row_num, ctx, start_cursor, start_consumed,
                    mid, None, allow_region_emergency, avoid_single_letter, outline_cache, work,
                )?;
                if cand.consumed_end >= best.consumed_end && !cand.lines.is_empty() {
                    (lo, best) = (mid, cand);
                } else {
                    hi = mid;
                }
            }
            Ok(best)
        }
        BlockAlign::Justify => {
            let Some((top, bottom)) = occupied_span(&target.axis, &current) else { return Ok(current); };
            let spare = (target.axis.extent - bottom).max(0.0);
            let n = current.row_baselines.len();
            if spare <= 0.5 || n <= 1 {
                return Ok(current);
            }
            let step = spare / (n - 1) as f64;
            let forced: Vec<f64> = current.row_baselines.iter().enumerate().map(|(i, &b)| b + step * i as f64).collect();
            let cand = flow_single_region(
                target, regions_after, first_row_num, ctx, start_cursor, start_consumed,
                top, Some(&forced), allow_region_emergency, avoid_single_letter, outline_cache, work,
            )?;
            Ok(if cand.lines.is_empty() { current } else { cand })
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn flow_area_or_excluded_box_opts(
    story: &Story,
    frame: &Frame,
    placement: Affine64,
    sources: Option<&AreaSources>,
    body_scale: Option<f64>,
    allow_emergency: bool,
    balance_even: bool,
    avoid_single_letter: bool,
    paragraphs: &[Paragraph],
    shaped: &[ShapedParagraph],
    precomputed_preps: Option<&[ParaMetrics]>,
    area_cache: Option<&mut AreaCache>,
    outline_cache: &mut OutlineCache,
    work: &mut Work<'_>,
) -> Result<FlowLayout, ComposeError> {
    let writing = story.writing.unwrap_or(WritingMode::HorizontalTb);
    let is_box = frame.kind == FrameKind::Box;
    let is_auto_box = is_box && frame.sizing == Some(BoxSizing::AutoBlock);
    let effective_frame;
    let frame_ref = if is_auto_box && let Some([w, h]) = frame.size {
        let mut f = frame.clone();
        f.size = Some(match writing {
            WritingMode::HorizontalTb => [w, 1.0e6],
            WritingMode::VerticalRl | WritingMode::VerticalLr => [1.0e6, h],
        });
        effective_frame = f;
        &effective_frame
    } else {
        frame
    };
    let regions: Arc<Vec<PreparedRegion>> = match area_cache {
        Some(cache) => cache.get_or_prepare(frame_ref, sources, body_scale)?,
        None => {
            let static_data = build_static_area_data(frame_ref, sources, body_scale.is_some())?;
            Arc::new(materialize_regions(&static_data, body_scale)?)
        }
    };
    let owned_preps;
    let preps: &[ParaMetrics] = if let Some(p) = precomputed_preps {
        p
    } else {
        owned_preps = paragraphs
            .iter()
            .zip(shaped.iter())
            .map(|(p, sp)| prepare_para_metrics(story, p, sp, writing, true, outline_cache))
            .collect::<Vec<_>>();
        &owned_preps
    };
    let ctx = FlowCtx { story, paragraphs, shaped, preps };
    let block_align = if is_auto_box { BlockAlign::Start } else { frame.block_align.unwrap_or(BlockAlign::Start) };

    let (mut all_lines, mut next_row_num, mut cursor, mut consumed_end, mut measured_block) =
        (Vec::new(), 0u64, StoryCursor::start(), 0usize, 0.0f64);

    for (r_idx, region) in regions.iter().enumerate() {
        if cursor.para >= paragraphs.len() || work.is_cancelled() {
            break;
        }
        let Some(bounds) = region.bounds else { continue; };
        let axis = BlockAxis::from_bounds(bounds, writing, is_box);
        if axis.extent <= EPS {
            continue;
        }
        let target = RegionTarget { region, region_idx: r_idx as u64, axis };
        let regions_after = &regions[r_idx + 1..];
        let initial = flow_single_region(
            &target, regions_after, next_row_num, &ctx, cursor, consumed_end,
            0.0, None, allow_emergency, avoid_single_letter, outline_cache, work,
        )?;
        let mut aligned = align_and_refit_region(
            &target, regions_after, next_row_num, block_align, &ctx, cursor, consumed_end,
            initial, allow_emergency, balance_even, avoid_single_letter, outline_cache, work,
        )?;
        if balance_even || (avoid_single_letter && !is_box && lines_have_single_letter(&aligned.lines, &ctx)) {
            balance_even_lines(&target, &ctx, &mut aligned, avoid_single_letter, work)?;
        }
        if !aligned.row_baselines.is_empty() {
            measured_block = measured_block.max(aligned.stack_end + aligned.end_cursor.prev_para_after());
            next_row_num += aligned.row_baselines.len() as u64;
            all_lines.extend(aligned.lines);
            (cursor, consumed_end) = (aligned.end_cursor, aligned.consumed_end);
        }
    }

    let auto_block = if is_auto_box {
        let [old_w, old_h] = frame.size.unwrap_or([1.0, 1.0]);
        let measured = measured_block.max(1.0);
        match writing {
            WritingMode::HorizontalTb => Some(AutoBlockAdjustment { new_size: [canon_f64(old_w), canon_f64(measured)], new_placement: placement.canonical() }),
            WritingMode::VerticalRl => {
                let shift_x = measured - 1.0e6;
                for line in &mut all_lines {
                    line.baseline_origin[0] = canon_f64(line.baseline_origin[0] + shift_x);
                }
                let shift = Affine64([1.0, 0.0, 0.0, 1.0, old_w - measured, 0.0]);
                Some(AutoBlockAdjustment { new_size: [canon_f64(measured), canon_f64(old_h)], new_placement: placement.compose(shift).canonical() })
            }
            WritingMode::VerticalLr => Some(AutoBlockAdjustment { new_size: [canon_f64(measured), canon_f64(old_h)], new_placement: placement.canonical() }),
        }
    } else {
        None
    };

    let has_single_letter_line = !is_box && lines_have_single_letter(&all_lines, &ctx);
    Ok(FlowLayout { lines: all_lines, consumed_end, auto_block, has_single_letter_line, path_curve: None })
}
