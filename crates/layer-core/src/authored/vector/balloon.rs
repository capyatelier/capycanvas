use super::{
    Affine64, Anchor, AnchorKind, FillRule, IdBuild, ItemId, PathGeometry, PathItem, Record,
    Resource, Segment, Slot, Style, Subpath, VectorObject,
    outline::{add, arc, cross, dot, left_of, sub, unit},
    points::closest_segment,
    region::{
        LAYOUT_TOLERANCE, Ring, flatten_geometry, intersect_regions, normalize_shape, point_in_ring, rings_bounds, union_components,
        union_normalized,
    },
    retained,
    tree::{
        EncodedText, FlatTree, SlotUses, TreeMap, close_geometry, drop_slots, finalize_tree, finalize_tree_with_frames,
        group_at, link_chain_in, write_text,
    },
};
use crate::authored::{Image, text::*};
use crate::package::{
    text_frame::{has_nonconstant_segment, valid_affine},
    text_result::encode_result,
    vector_records::MAX_PATH_ANCHORS,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

const CIRCLE_ARC: f64 = 0.552_284_749_830_793_4;
const FLATTEN_TOL: f64 = 0.15;

pub fn baked_body_frame(body: &BalloonBody) -> [f64; 4] {
    let [x, y, w, h] = body.frame;
    let (cx, cy) = (x + w * 0.5, y + h * 0.5);
    let ncx = body.pin[0] + (cx - body.pin[0]) * body.scale;
    let ncy = body.pin[1] + (cy - body.pin[1]) * body.scale;
    let (nw, nh) = (w * body.scale, h * body.scale);
    [ncx - nw * 0.5, ncy - nh * 0.5, nw, nh]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedAttachment {
    pub point: [f64; 2],
    pub tangent: [f64; 2],
    pub outward: [f64; 2],
}

pub type BalloonMerge<T> = (T, BTreeMap<u64, u64>, Option<u64>);

#[derive(Clone, Debug, PartialEq)]
pub struct BalloonLinkSpec {
    pub from_body: u64,
    pub to_source_body: u64,
    pub from_attach: Option<f64>,
    pub to_attach: Option<f64>,
    pub from_width: f64,
    pub to_width: f64,
    pub bend: Option<[f64; 2]>,
}

#[derive(Clone, Debug)]
pub struct TextUpdate {
    pub id: ItemId,
    pub story: Option<Arc<Story>>,
    pub frame: Option<Arc<Frame>>,
    pub result: Arc<TextResult>,
    pub media: Option<Vec<Image>>,
    pub placement: Option<Affine64>,
}

impl TextUpdate {
    fn words(&self) -> TextWords<'_> {
        TextWords { id: self.id, story: self.story.as_deref(), frame: self.frame.as_deref(), result: &self.result, media: self.media.as_deref(), placement: self.placement, encoded: None }
    }
}

pub(super) struct TextWords<'a> {
    pub(super) id: ItemId,
    pub(super) story: Option<&'a Story>,
    pub(super) frame: Option<&'a Frame>,
    pub(super) result: &'a TextResult,
    pub(super) media: Option<&'a [Image]>,
    pub(super) placement: Option<Affine64>,
    pub(super) encoded: Option<&'a EncodedText>,
}

struct SubpathArc {
    segments: Vec<Segment>,
    samples: Vec<(f64, usize, f64, [f64; 2])>,
    closed: bool,
    outward_sign: f64,
}

fn dist2d(a: [f64; 2], b: [f64; 2]) -> f64 { (b[0] - a[0]).hypot(b[1] - a[1]) }
fn straight(from: [f64; 2], to: [f64; 2]) -> Segment { Segment { from, control: [from, to], to } }
fn reverse_segment(s: Segment) -> Segment { Segment { from: s.to, control: [s.control[1], s.control[0]], to: s.from } }
fn is_constant(s: &Segment) -> bool { s.from == s.control[0] && s.from == s.control[1] && s.from == s.to }

fn segment_tangent(s: &Segment, t: f64) -> [f64; 2] {
    let d = |u: f64| {
        let m = 1.0 - u;
        let [p0, p1, p2, p3] = [s.from, s.control[0], s.control[1], s.to];
        [
            3.0 * m * m * (p1[0] - p0[0]) + 6.0 * m * u * (p2[0] - p1[0]) + 3.0 * u * u * (p3[0] - p2[0]),
            3.0 * m * m * (p1[1] - p0[1]) + 6.0 * m * u * (p2[1] - p1[1]) + 3.0 * u * u * (p3[1] - p2[1]),
        ]
    };
    let alt = if t < 0.5 { (t + 1e-4).min(1.0) } else { (t - 1e-4).max(0.0) };
    unit(d(t)).or_else(|| unit(d(alt))).or_else(|| unit(sub(s.to, s.from))).unwrap_or([1.0, 0.0])
}

fn line_or_point(s: &Segment, t: f64) -> [f64; 2] {
    if s.is_line() { [s.from[0] + (s.to[0] - s.from[0]) * t, s.from[1] + (s.to[1] - s.from[1]) * t] } else { s.point(t) }
}

impl SubpathArc {
    fn from_subpath(subpath: &Subpath) -> Option<Self> {
        let segments: Vec<Segment> = subpath.segments().filter(|s| !is_constant(s)).collect();
        if segments.is_empty() { return None; }
        let (mut samples, mut s_len, mut last) = (Vec::with_capacity(segments.len() * 12), 0.0, segments[0].from);
        samples.push((0.0, 0, 0.0, last));
        for (si, seg) in segments.iter().enumerate() {
            if si > 0 { last = seg.from; samples.push((s_len, si, 0.0, last)); }
            if seg.is_line() {
                let d = dist2d(last, seg.to);
                if d > 0.0 { s_len += d; samples.push((s_len, si, 1.0, seg.to)); last = seg.to; }
            } else {
                seg.flatten(FLATTEN_TOL, |p, t| {
                    let d = dist2d(last, p);
                    if d > 0.0 { s_len += d; samples.push((s_len, si, t, p)); last = p; }
                });
            }
        }
        let area: f64 = samples.windows(2).map(|w| w[0].3[0] * w[1].3[1] - w[1].3[0] * w[0].3[1]).sum();
        (s_len > 0.0 && s_len.is_finite()).then_some(Self { segments, samples, closed: subpath.closed, outward_sign: if area >= 0.0 { 1.0 } else { -1.0 } })
    }

    fn total_length(&self) -> f64 { self.samples.last().unwrap().0 }

    fn sample_fraction(&self, frac: f64) -> ([f64; 2], [f64; 2]) {
        let total = self.total_length();
        let s = if self.closed { frac.rem_euclid(1.0) * total } else { frac.clamp(0.0, 1.0) * total };
        if !self.closed && s >= total { let l = self.segments.last().unwrap(); return (l.to, segment_tangent(l, 1.0)); }
        if s <= 0.0 { let f = &self.segments[0]; return (f.from, segment_tangent(f, 0.0)); }
        let hi = self.samples.partition_point(|x| x.0 < s).clamp(1, self.samples.len() - 1);
        let (a, b) = (self.samples[hi - 1], self.samples[hi]);
        let u = ((s - a.0) / (b.0 - a.0).max(1e-12)).clamp(0.0, 1.0);
        let t0 = if a.1 == b.1 { a.2 } else { 0.0 };
        let t = t0 + (b.2 - t0) * u;
        (line_or_point(&self.segments[b.1], t), segment_tangent(&self.segments[b.1], t))
    }

    fn nearest_fraction(&self, target: [f64; 2]) -> f64 {
        let mut best = (f64::INFINITY, 0.0);
        for w in self.samples.windows(2) {
            let (a, b) = (w[0], w[1]);
            if b.0 <= a.0 { continue; }
            let d = sub(b.3, a.3);
            let l2 = dot(d, d);
            let u = if l2 > 0.0 { (dot(sub(target, a.3), d) / l2).clamp(0.0, 1.0) } else { 0.0 };
            let chord_dist = dist2d([a.3[0] + d[0] * u, a.3[1] + d[1] * u], target);
            if self.segments[b.1].is_line() {
                if chord_dist < best.0 { best = (chord_dist, a.0 + (b.0 - a.0) * u); }
                continue;
            }
            if chord_dist - 0.1 > best.0 { continue; }
            let t0 = if a.1 == b.1 { a.2 } else { 0.0 };
            let (t, dist) = closest_segment(self.segments[b.1], target, t0, b.2);
            if dist < best.0 {
                let f = if b.2 > t0 { ((t - t0) / (b.2 - t0)).clamp(0.0, 1.0) } else { 0.0 };
                best = (dist, a.0 + (b.0 - a.0) * f);
            }
        }
        let mut frac = best.1 / self.total_length();
        frac = if self.closed { let f = frac.rem_euclid(1.0); if f >= 1.0 - 1e-12 { 0.0 } else { f } } else { frac.clamp(0.0, 1.0) };
        canon_f64(frac)
    }

    fn attachment(&self, attach: f64) -> ResolvedAttachment {
        let (point, tangent) = self.sample_fraction(attach);
        ResolvedAttachment { point, tangent, outward: [tangent[1] * self.outward_sign, -tangent[0] * self.outward_sign] }
    }
}

fn circle_subpath(center: [f64; 2], radius: f64) -> Subpath {
    let k = radius * CIRCLE_ARC;
    Subpath::new(&[
        Anchor::new([center[0], center[1] - radius], [-k, 0.0], [k, 0.0], AnchorKind::SYMMETRIC),
        Anchor::new([center[0] + radius, center[1]], [0.0, -k], [0.0, k], AnchorKind::SYMMETRIC),
        Anchor::new([center[0], center[1] + radius], [k, 0.0], [-k, 0.0], AnchorKind::SYMMETRIC),
        Anchor::new([center[0] - radius, center[1]], [0.0, k], [0.0, -k], AnchorKind::SYMMETRIC),
    ], true)
}

fn semicircle_segments(center: [f64; 2], dir: [f64; 2], radius: f64) -> [Segment; 2] {
    let n = left_of(dir);
    let (l, m, r, k) = (add(center, n, radius), add(center, dir, radius), add(center, n, -radius), radius * CIRCLE_ARC);
    [
        Segment { from: l, control: [add(l, dir, k), add(m, n, k)], to: m },
        Segment { from: m, control: [add(m, n, -k), add(r, dir, k)], to: r },
    ]
}

fn point_in_rings(p: [f64; 2], rings: &[Ring]) -> bool {
    rings.iter().fold(false, |inside, r| inside ^ point_in_ring(p, r))
}

fn min_dist_to_rings(p: [f64; 2], rings: &[Ring]) -> f64 {
    rings.iter().flat_map(|r| {
        let n = r.points.len();
        (0..n).map(move |i| (r.points[i], r.points[(i + 1) % n]))
    }).map(|(a, b)| {
        let d = sub(b, a);
        let l2 = dot(d, d);
        let t = if l2 > 0.0 { (dot(sub(p, a), d) / l2).clamp(0.0, 1.0) } else { 0.0 };
        dist2d(p, [a[0] + d[0] * t, a[1] + d[1] * t])
    }).fold(f64::INFINITY, f64::min)
}

fn first_bubble_fraction(arc: &SubpathArc, count: u64, base_width: f64, last_fraction: f64, rings: &[Ring]) -> f64 {
    if count <= 1 { return 1.0; }
    let n = count as f64;
    let f_nat = 1.0 / n;
    let r1 = 0.5 * base_width;
    let t2 = 1.0 / (n - 1.0);
    let r2 = r1 * ((1.0 - t2) + t2 * last_fraction);
    let f_cap = f_nat.max(1.0 - (n - 1.0) * (r1 + r2) / arc.total_length());
    let clear = |f: f64| {
        let p = arc.sample_fraction(f).0;
        !point_in_rings(p, rings) && min_dist_to_rings(p, rings) >= base_width
    };
    let f_clear = if clear(f_nat) {
        f_nat
    } else {
        let steps = 64u32;
        let mut found = 1.0;
        for k in 1..=steps {
            let f_hi = f_nat + (1.0 - f_nat) * (k as f64 / steps as f64);
            if clear(f_hi) {
                let mut lo = f_nat + (1.0 - f_nat) * ((k - 1) as f64 / steps as f64);
                let mut hi = f_hi;
                for _ in 0..14 {
                    let mid = 0.5 * (lo + hi);
                    if clear(mid) { hi = mid; } else { lo = mid; }
                }
                found = hi;
                break;
            }
        }
        found
    };
    f_clear.min(f_cap)
}

fn ray_hits(origin: [f64; 2], dir: [f64; 2], rings: &[Ring]) -> Vec<f64> {
    let mut ts = Vec::new();
    for ring in rings {
        let n = ring.points.len();
        for i in 0..n {
            let (a, b) = (ring.points[i], ring.points[(i + 1) % n]);
            let e = sub(b, a);
            let denom = cross(dir, e);
            if denom.abs() <= 1e-12 { continue; }
            let diff = sub(a, origin);
            let (t, u) = (cross(diff, e) / denom, cross(diff, dir) / denom);
            if t > 1e-9 && (-1e-9..=1.0 + 1e-9).contains(&u) { ts.push(t); }
        }
    }
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|a, b| (*a - *b).abs() <= 1e-7);
    ts
}

fn ray_enter(origin: [f64; 2], dir: [f64; 2], rings: &[Ring], max_d: f64, pen: f64) -> Option<[f64; 2]> {
    ray_hits(origin, dir, rings).windows(2).find_map(|w| {
        (w[0] <= max_d && point_in_rings(add(origin, dir, 0.5 * (w[0] + w[1])), rings))
            .then(|| add(origin, dir, w[0] + ((w[1] - w[0]) * 0.5).min(pen.max(1.0))))
    })
}

fn segment_crosses_rings(p0: [f64; 2], p1: [f64; 2], rings: &[Ring]) -> bool {
    let d = sub(p1, p0);
    for ring in rings {
        let n = ring.points.len();
        for i in 0..n {
            let (a, b) = (ring.points[i], ring.points[(i + 1) % n]);
            let e = sub(b, a);
            let denom = cross(d, e);
            if denom.abs() <= 1e-12 { continue; }
            let diff = sub(a, p0);
            let (t, u) = (cross(diff, e) / denom, cross(diff, d) / denom);
            if t > 1e-6 && t < 1.0 - 1e-6 && (-1e-6..=1.0 + 1e-6).contains(&u) { return true; }
        }
    }
    false
}

#[derive(Clone, Copy)]
struct TailEnd<'a> {
    att: ResolvedAttachment,
    rings: &'a [Ring],
    span: f64,
}

fn root_corner(corner: [f64; 2], dirs: [[f64; 2]; 2], side_n: [f64; 2], ain: [f64; 2], end: TailEnd<'_>, half_w: f64) -> [f64; 2] {
    let [edge_d, back_d] = dirs;
    let inward = [-end.att.outward[0], -end.att.outward[1]];
    let (pen, max_d) = ((half_w * 1.2).clamp(3.0, 16.0), (half_w * 6.0).max(end.span * 0.6));
    let own_side = |p: [f64; 2]| dot(sub(p, end.att.point), side_n) >= -0.5;
    if point_in_rings(corner, end.rings) {
        if let Some(&t) = ray_hits(corner, edge_d, end.rings).first() {
            let p = add(corner, edge_d, (t * 0.5).min(pen));
            if point_in_rings(p, end.rings) && own_side(p) { return p; }
        }
        return corner;
    }
    for (d, d_pen) in [(edge_d, pen), (back_d, pen), (inward, 2.0)] {
        if let Some(p) = ray_enter(corner, d, end.rings, max_d, d_pen) && own_side(p) {
            if !segment_crosses_rings(p, ain, end.rings) { return p; }
            if d != inward && let Some(deep) = ray_enter(corner, d, end.rings, max_d, half_w * 3.0) && own_side(deep) && !segment_crosses_rings(deep, ain, end.rings) { return deep; }
        }
    }
    ain
}

fn root_cap(
    ends: ([f64; 2], [f64; 2]), next: ([f64; 2], [f64; 2]), axes: ([f64; 2], [f64; 2]), end: TailEnd<'_>, half_w: f64,
) -> ([f64; 2], [f64; 2], [f64; 2]) {
    let ((l0, r0), (l1, r1), (back_d, n_left)) = (ends, next, axes);
    let surf_in = [-end.att.outward[0], -end.att.outward[1]];
    let mut dirs = vec![surf_in, back_d];
    if let Some([x0, y0, x1, y1]) = rings_bounds(end.rings)
        && let Some(to_c) = unit(sub([0.5 * (x0 + x1), 0.5 * (y0 + y1)], end.att.point))
    { dirs.push(to_c); }
    let ain = dirs.into_iter().filter_map(|d| {
        let mut hits = vec![0.0];
        hits.extend(ray_hits(end.att.point, d, end.rings));
        let (t0, t1) = hits.windows(2).find_map(|w| {
            (w[1] - w[0] > 1e-6 && point_in_rings(add(end.att.point, d, 0.5 * (w[0] + w[1])), end.rings)).then_some((w[0], w[1]))
        })?;
        let depth = t1 - t0;
        let p = add(end.att.point, d, t0 + (depth * 0.45).min((half_w * 2.5).max(8.0)));
        point_in_rings(p, end.rings).then_some((depth, p))
    }).max_by(|a, b| a.0.total_cmp(&b.0)).map_or(end.att.point, |(_, p)| p);
    let (ed_l, ed_r) = (unit(sub(l0, l1)).unwrap_or(back_d), unit(sub(r0, r1)).unwrap_or(back_d));
    let mut lc = root_corner(l0, [ed_l, back_d], n_left, ain, end, half_w);
    let mut rc = root_corner(r0, [ed_r, back_d], [-n_left[0], -n_left[1]], ain, end, half_w);
    if dot(sub(lc, rc), n_left) <= 1e-3 {
        let off = half_w.min(2.0);
        (lc, rc) = (add(ain, n_left, off), add(ain, n_left, -off));
    }
    (lc, rc, ain)
}

fn register_seg(segments: &mut Vec<Segment>, seg: Segment) -> u32 { segments.push(seg); segments.len() as u32 }

fn line_to(pts: &mut Vec<[f64; 2]>, ids: &mut Vec<u32>, to: [f64; 2], eid: u32) {
    if pts.last().is_some_and(|&p| dist2d(p, to) <= 1e-12) { return; }
    pts.push(to);
    ids.push(eid);
}

fn finish_ring(mut pts: Vec<[f64; 2]>, mut ids: Vec<u32>, close_eid: u32) -> Option<Ring> {
    if pts.len() < 2 { return None; }
    if dist2d(*pts.last().unwrap(), pts[0]) <= 1e-12 { pts.pop(); } else { ids.push(close_eid); }
    (pts.len() >= 3 && ids.len() == pts.len()).then(|| Ring::new(pts, ids)).filter(|r| r.signed_area() > 1e-9)
}

fn close_root(pts: &mut Vec<[f64; 2]>, ids: &mut Vec<u32>, from: [f64; 2], to: [f64; 2], ain: [f64; 2], rings: &[Ring]) {
    let mid = [0.5 * (from[0] + to[0]), 0.5 * (from[1] + to[1])];
    if !point_in_rings(mid, rings) || segment_crosses_rings(from, to, rings) {
        line_to(pts, ids, ain, 0);
    }
}

fn tail_rings(
    sp: &Subpath, kind: BalloonTailKind, base_w: f64, start: TailEnd<'_>, other: Option<TailEnd<'_>>, segments: &mut Vec<Segment>,
) -> Vec<Ring> {
    let r0 = base_w * 0.5;
    let r1 = match kind {
        BalloonTailKind::Pointed => 0.0,
        BalloonTailKind::Round => r0,
        BalloonTailKind::Link { other_width, .. } => other_width * 0.5,
        BalloonTailKind::Bubbles { .. } => return Vec::new(),
    };
    let is_straight = sp.segment_count() == 1 && sp.segment(0).is_line();
    let mut samples: Vec<([f64; 2], [f64; 2])> = Vec::new();
    for seg in sp.segments().filter(|s| !is_constant(s)) {
        if samples.is_empty() { samples.push((seg.from, segment_tangent(&seg, 0.0))); }
        else {
            let t0 = segment_tangent(&seg, 0.0);
            if dot(samples.last().unwrap().1, t0) < 0.999 { samples.push((seg.from, t0)); }
        }
        if is_straight {
            if dist2d(samples.last().unwrap().0, seg.to) > 1e-9 { samples.push((seg.to, segment_tangent(&seg, 1.0))); }
        } else {
            seg.flatten(FLATTEN_TOL, |p, t| {
                if dist2d(samples.last().unwrap().0, p) > 1e-6 { samples.push((p, segment_tangent(&seg, t))); }
            });
        }
    }
    if samples.len() < 2 { return Vec::new(); }
    let mut total = 0.0;
    let dists: Vec<f64> = std::iter::once(0.0).chain(samples.windows(2).map(|w| { total += dist2d(w[0].0, w[1].0); total })).collect();
    if total.is_nan() || total <= 1e-9 { return Vec::new(); }
    let radii: Vec<f64> = dists.iter().map(|&d| (r0 * (1.0 - d / total) + r1 * (d / total)).max(0.0)).collect();
    let m = samples.len();
    let left_pt = |i: usize| add(samples[i].0, left_of(samples[i].1), radii[i]);
    let right_pt = |i: usize| add(samples[i].0, left_of(samples[i].1), -radii[i]);
    let mut left_side: Vec<[f64; 2]> = Vec::with_capacity(m + 8);
    let mut right_side: Vec<[f64; 2]> = Vec::with_capacity(m + 8);
    for i in 0..m {
        if i > 0 && dist2d(samples[i].0, samples[i - 1].0) <= 1e-9 {
            let (p, r, d0, d1) = (samples[i].0, radii[i], samples[i - 1].1, samples[i].1);
            let c = cross(d0, d1);
            if r > 1e-9 && c.abs() > 1e-6 {
                let (n0, n1) = (left_of(d0), left_of(d1));
                let mut tips = Vec::new();
                if c > 0.0 {
                    arc(&mut tips, p, [n0[0] * r, n0[1] * r], [n1[0] * r, n1[1] * r], r, true, FLATTEN_TOL);
                    left_side.extend(tips);
                } else {
                    arc(&mut tips, p, [-n0[0] * r, -n0[1] * r], [-n1[0] * r, -n1[1] * r], r, false, FLATTEN_TOL);
                    right_side.extend(tips);
                }
            }
        }
        left_side.push(left_pt(i));
        right_side.push(right_pt(i));
    }
    let l1_ref = left_side.iter().skip(1).copied().find(|&p| dist2d(p, left_side[0]) > 1e-6).unwrap_or(left_side[1]);
    let r1_ref = right_side.iter().skip(1).copied().find(|&p| dist2d(p, right_side[0]) > 1e-6).unwrap_or(right_side[1]);
    let (ls, rs, a0_in) = root_cap((left_side[0], right_side[0]), (l1_ref, r1_ref), ([-samples[0].1[0], -samples[0].1[1]], left_of(samples[0].1)), start, r0);
    let end_cap = other.map(|end| {
        let (ll, rl) = (*left_side.last().unwrap(), *right_side.last().unwrap());
        let lp = left_side.iter().rev().skip(1).copied().find(|&p| dist2d(p, ll) > 1e-6).unwrap_or(left_side[0]);
        let rp = right_side.iter().rev().skip(1).copied().find(|&p| dist2d(p, rl) > 1e-6).unwrap_or(right_side[0]);
        let (le, re, ain) = root_cap((ll, rl), (lp, rp), (samples[m - 1].1, left_of(samples[m - 1].1)), end, r1);
        (le, re, ain, end.rings)
    });

    let (mut pts, mut ids) = (vec![ls], Vec::with_capacity(left_side.len() + right_side.len() + 16));
    if is_straight {
        let l_end = end_cap.map_or(*left_side.last().unwrap(), |(le, ..)| le);
        let e = register_seg(segments, straight(ls, l_end));
        line_to(&mut pts, &mut ids, l_end, e);
    } else {
        for &p in &left_side[1..left_side.len() - 1] { line_to(&mut pts, &mut ids, p, 0); }
        line_to(&mut pts, &mut ids, end_cap.map_or(*left_side.last().unwrap(), |(le, ..)| le), 0);
    }
    match kind {
        BalloonTailKind::Pointed => {}
        BalloonTailKind::Round => for q in semicircle_segments(samples[m - 1].0, samples[m - 1].1, r0) {
            let e = register_seg(segments, q);
            q.flatten(FLATTEN_TOL, |p, _| line_to(&mut pts, &mut ids, p, e));
        },
        BalloonTailKind::Link { .. } => {
            let (le, re, a1_in, orings) = end_cap.unwrap();
            close_root(&mut pts, &mut ids, le, re, a1_in, orings);
            line_to(&mut pts, &mut ids, re, 0);
        }
        BalloonTailKind::Bubbles { .. } => unreachable!(),
    }
    if is_straight {
        let e = register_seg(segments, straight(*pts.last().unwrap(), rs));
        line_to(&mut pts, &mut ids, rs, e);
    } else {
        for &p in right_side[1..right_side.len() - 1].iter().rev() { line_to(&mut pts, &mut ids, p, 0); }
        line_to(&mut pts, &mut ids, rs, 0);
    }
    close_root(&mut pts, &mut ids, rs, ls, a0_in, start.rings);
    finish_ring(pts, ids, 0).into_iter().collect()
}

fn project_on_segment(src: Segment, p: [f64; 2]) -> f64 {
    if dist2d(src.from, p) <= 1e-4 { return 0.0; }
    if dist2d(src.to, p) <= 1e-4 { return 1.0; }
    let best_i = (0u32..=8).min_by(|&a, &b| dist2d(src.point(a as f64 / 8.0), p).total_cmp(&dist2d(src.point(b as f64 / 8.0), p))).unwrap();
    let lo = (best_i.saturating_sub(1)) as f64 / 8.0;
    let hi = (best_i + 1).min(8) as f64 / 8.0;
    closest_segment(src, p, lo, hi).0
}

fn cut_cubic_at(src: Segment, run_pts: &[[f64; 2]]) -> Option<Segment> {
    let (p0, p1) = (*run_pts.first()?, *run_pts.last()?);
    if dist2d(src.from, p0) <= 1e-4 && dist2d(src.to, p1) <= 1e-4 { return Some(src); }
    if dist2d(src.to, p0) <= 1e-4 && dist2d(src.from, p1) <= 1e-4 { return Some(reverse_segment(src)); }
    let (t0, t1) = (project_on_segment(src, p0), project_on_segment(src, p1));
    if (t1 - t0).abs() <= 1e-6 { return None; }
    let (lo, hi, rev) = if t0 <= t1 { (t0, t1, false) } else { (t1, t0, true) };
    let right = if lo > 0.0 { src.split(lo).1 } else { src };
    let u = if lo < 1.0 { ((hi - lo) / (1.0 - lo)).clamp(0.0, 1.0) } else { 0.0 };
    let sub_s = if u < 1.0 { right.split(u).0 } else { right };
    let mut sub_s = if rev { reverse_segment(sub_s) } else { sub_s };
    if dist2d(sub_s.from, p0) > 0.35 || dist2d(sub_s.to, p1) > 0.35 { return None; }
    let (d0, d1) = (sub(p0, sub_s.from), sub(p1, sub_s.to));
    sub_s.from = p0;
    sub_s.control[0] = [sub_s.control[0][0] + d0[0], sub_s.control[0][1] + d0[1]];
    sub_s.control[1] = [sub_s.control[1][0] + d1[0], sub_s.control[1][1] + d1[1]];
    sub_s.to = p1;
    if run_pts.len() >= 3 {
        let mid = run_pts[run_pts.len() / 2];
        if dist2d(sub_s.point(project_on_segment(sub_s, mid)), mid) > 0.4 { return None; }
    }
    Some(sub_s)
}

fn ring_to_subpath(ring: &Ring, segments: &[Segment]) -> Option<Subpath> {
    let n = ring.points.len();
    if n < 3 { return None; }
    let has_ids = ring.edge_ids.len() == n;
    let start = if has_ids { (0..n).find(|&i| ring.edge_ids[i] != ring.edge_ids[(i + n - 1) % n]).unwrap_or(0) } else { 0 };
    let (mut contour, mut offset, mut run_pts) = (Vec::new(), 0, Vec::new());
    while offset < n {
        let eid = if has_ids { ring.edge_ids[(start + offset) % n] } else { 0 };
        run_pts.clear();
        run_pts.push(ring.points[(start + offset) % n]);
        let mut len = 0;
        while offset + len < n && (!has_ids || ring.edge_ids[(start + offset + len) % n] == eid) {
            len += 1;
            run_pts.push(ring.points[(start + offset + len) % n]);
        }
        offset += len;
        if eid > 0 && let Some(&src) = segments.get((eid - 1) as usize) {
            if src.is_line() { contour.push(straight(run_pts[0], *run_pts.last().unwrap())); continue; }
            if len < n && let Some(rebuilt) = cut_cubic_at(src, &run_pts) { contour.push(rebuilt); continue; }
        }
        for w in run_pts.windows(2) { contour.push(straight(w[0], w[1])); }
    }
    contour.retain(|s| !s.is_line() || Anchor::corner(s.from).point() != Anchor::corner(s.to).point());
    if contour.len() < 2 { return None; }
    let m = contour.len();
    let anchors: Vec<Anchor> = contour.iter().enumerate().map(|(i, s)| {
        let prev = &contour[(i + m - 1) % m];
        let (arr, lv) = (sub(prev.control[1], s.from), sub(s.control[0], s.from));
        let (la, lb) = (arr[0].hypot(arr[1]), lv[0].hypot(lv[1]));
        let smooth = la > 1e-6 && lb > 1e-6 && dot(arr, lv) < 0.0 && cross(arr, lv).abs() < la * lb * 0.02;
        let kind = if smooth && (la - lb).abs() <= 1.0 / 128.0 { AnchorKind::SYMMETRIC } else if smooth { AnchorKind::SMOOTH } else { AnchorKind::CORNER };
        Anchor::new(s.from, arr, lv, kind)
    }).collect();
    Some(Subpath::new(&anchors, true))
}

fn flatten_tagged(geo: &PathGeometry, rule: FillRule, simple_cw: bool, segments: &mut Vec<Segment>) -> Vec<Ring> {
    let mut next_edge = segments.len() as u32 + 1;
    segments.extend(geo.segments());
    let flat = flatten_geometry(geo, rule, |p| p, FLATTEN_TOL, &mut next_edge);
    while segments.len() + 1 < next_edge as usize { segments.push(straight([0.0; 2], [0.0; 2])); }
    if simple_cw && flat.rings.len() == 1 && flat.rings[0].signed_area() > 1e-9 { return flat.rings; }
    normalize_shape(&flat.rings, flat.rule)
}

enum PartSource { Body(PathGeometry, FillRule, Vec<Ring>), Exact(PathGeometry, FillRule), Rings(Vec<Ring>) }

impl BalloonBody {
    pub fn attachment(&self, attach: f64) -> Result<ResolvedAttachment, &'static str> {
        if !attach.is_finite() || !(0.0..1.0).contains(&attach) { return Err("Attachment fraction must be in [0, 1)"); }
        let (geo, _) = self.outline()?;
        Ok(SubpathArc::from_subpath(&geo.subpaths()[0]).ok_or("Balloon body contour has zero length")?.attachment(attach))
    }

    pub fn nearest_attachment(&self, point: [f64; 2]) -> Result<(f64, ResolvedAttachment), &'static str> {
        if !point.iter().all(|v| v.is_finite()) { return Err("Attachment query point must be finite"); }
        let (geo, _) = self.outline()?;
        let arc = SubpathArc::from_subpath(&geo.subpaths()[0]).ok_or("Balloon body contour has zero length")?;
        let frac = arc.nearest_fraction(point);
        Ok((frac, arc.attachment(frac)))
    }
}

fn resolve_endpoints(centerline: &PathGeometry, start: [f64; 2], end: Option<[f64; 2]>) -> Result<PathGeometry, &'static str> {
    if centerline.subpaths().len() != 1 || centerline.subpaths()[0].closed || centerline.subpaths()[0].len() < 2 {
        return Err("Balloon tail requires one open centerline with at least two anchors");
    }
    let mut anchors = centerline.subpaths()[0].to_vec();
    anchors[0] = Anchor::new(start, anchors[0].in_handle(), anchors[0].out_handle(), anchors[0].kind);
    if let Some(end_pt) = end {
        let last = anchors.len() - 1;
        anchors[last] = Anchor::new(end_pt, anchors[last].in_handle(), anchors[last].out_handle(), anchors[last].kind);
    }
    PathGeometry::new(vec![Subpath::new(&anchors, false)])
}

impl BalloonRecipe {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.next_key == 0 || self.bodies.is_empty() || self.bodies.len() > MAX_LIST || self.tails.len() > MAX_LIST {
            return Err("Invalid balloon recipe limits");
        }
        let (mut all, mut body_keys) = (HashSet::with_capacity(self.bodies.len() + self.tails.len()), HashSet::with_capacity(self.bodies.len()));
        for b in self.bodies.iter() {
            let [_, _, w, h] = b.frame;
            if b.key == 0 || b.key >= self.next_key || !all.insert(b.key)
                || !b.frame.iter().all(|v| v.is_finite()) || !(w > 0.0 && h > 0.0)
                || !(b.rotation.is_finite() && b.pin.iter().all(|v| v.is_finite()) && b.scale > 0.0 && b.scale.is_finite())
            { return Err("Invalid balloon body"); }
            match &b.kind {
                BalloonBodyKind::Ellipse => {}
                BalloonBodyKind::RoundedRect(r) if r.iter().all(|&v| v.is_finite() && v >= 0.0) && r[0] + r[1] <= w && r[1] + r[2] <= h && r[2] + r[3] <= w && r[3] + r[0] <= h => {}
                BalloonBodyKind::Burst { reps, depth, phase } | BalloonBodyKind::Cloud { reps, depth, phase } | BalloonBodyKind::Wavy { reps, depth, phase }
                    if *reps >= 3 && *reps <= MAX_LIST as u64 && phase.is_finite() && (0.0..1.0).contains(depth) => {}
                BalloonBodyKind::Drawn { geometry, .. } if geometry.anchor_count() <= MAX_PATH_ANCHORS && geometry.subpaths().iter().all(|s| s.closed) => {}
                _ => return Err("Invalid balloon body kind parameters"),
            }
            body_keys.insert(b.key);
        }
        for t in self.tails.iter() {
            if t.key == 0 || t.key >= self.next_key || !all.insert(t.key) || !body_keys.contains(&t.body_key)
                || !t.attach.is_finite() || !(0.0..1.0).contains(&t.attach) || !(t.base_width > 0.0 && t.base_width.is_finite())
                || t.centerline.subpaths().len() != 1 || t.centerline.subpaths()[0].closed || !has_nonconstant_segment(&t.centerline.subpaths()[0])
            { return Err("Invalid balloon tail"); }
            match t.kind {
                BalloonTailKind::Pointed | BalloonTailKind::Round => {}
                BalloonTailKind::Bubbles { count, last_fraction } if count > 0 && count <= MAX_LIST as u64 && last_fraction > 0.0 && last_fraction <= 1.0 && last_fraction.is_finite() => {}
                BalloonTailKind::Link { other_body, other_attach, other_width } if other_body != t.body_key && body_keys.contains(&other_body) && other_attach.is_finite() && (0.0..1.0).contains(&other_attach) && other_width > 0.0 && other_width.is_finite() => {}
                _ => return Err("Invalid balloon tail kind parameters"),
            }
        }
        Ok(())
    }

    pub fn tail(&self, key: u64) -> Option<&BalloonTail> { self.tails.iter().find(|t| t.key == key) }

    pub fn single(kind: BalloonBodyKind, frame: [f64; 4], rotation: f64, pin: Option<[f64; 2]>) -> Result<Self, &'static str> {
        let pin = pin.unwrap_or([frame[0] + frame[2] * 0.5, frame[1] + frame[3] * 0.5]);
        let r = Self {
            next_key: 2,
            bodies: Box::from([BalloonBody { key: 1, frame: frame.map(canon_f64), rotation: canon_f64(rotation), pin: pin.map(canon_f64), scale: 1.0, kind }]),
            tails: Box::default(),
        };
        r.validate()?;
        Ok(r)
    }

    pub fn from_closed_path(geometry: Arc<PathGeometry>, rule: FillRule) -> Result<Self, &'static str> {
        if !geometry.subpaths().iter().all(|s| s.closed) { return Err("A drawn balloon body must be closed"); }
        let [x0, y0, x1, y1] = geometry.hull();
        Self::single(BalloonBodyKind::Drawn { geometry, rule }, [x0, y0, x1 - x0, y1 - y0], 0.0, None)
    }

    pub fn every_body_touches(&self, (clip, rule): &(PathGeometry, FillRule)) -> Result<bool, &'static str> {
        for body in &self.bodies {
            let (outline, fill) = body.outline()?;
            if cut_outline((&outline, fill), &[(clip, *rule)], Affine64::default(), LAYOUT_TOLERANCE)?.is_none() { return Ok(false); }
        }
        Ok(true)
    }

    pub fn resolve_tail_centerline(&self, tail: &BalloonTail) -> Result<PathGeometry, &'static str> {
        let start = self.body(tail.body_key).ok_or("Balloon tail names a missing body")?.attachment(tail.attach)?;
        let end = match tail.kind {
            BalloonTailKind::Link { other_body, other_attach, .. } => {
                if other_body == tail.body_key { return Err("Balloon link tail must connect distinct bodies"); }
                Some(self.body(other_body).ok_or("Balloon link names a missing body")?.attachment(other_attach)?.point)
            }
            _ => None,
        };
        resolve_endpoints(&tail.centerline, start.point, end)
    }

    pub fn evaluate(&self) -> Result<(PathGeometry, FillRule), &'static str> {
        self.validate()?;
        if self.bodies.len() == 1 && self.tails.is_empty() && !matches!(self.bodies[0].kind, BalloonBodyKind::Wavy { depth, .. } if depth > 0.5) {
            return self.bodies[0].outline();
        }
        let (mut segments, mut body_data, mut parts) = (Vec::new(), HashMap::with_capacity(self.bodies.len()), Vec::with_capacity(self.bodies.len() + self.tails.len()));
        for body in self.bodies.iter() {
            let (geo, rule) = body.outline()?;
            let arc = SubpathArc::from_subpath(&geo.subpaths()[0]).ok_or("Balloon body contour has zero length")?;
            let simple_cw = matches!(body.kind, BalloonBodyKind::Ellipse | BalloonBodyKind::RoundedRect(_));
            let norm = flatten_tagged(&geo, rule, simple_cw, &mut segments);
            let bounds = rings_bounds(&norm).unwrap_or_else(|| geo.hull());
            let span = (bounds[2] - bounds[0]).hypot(bounds[3] - bounds[1]);
            parts.push((bounds, PartSource::Body(geo, rule, norm.clone())));
            body_data.insert(body.key, (arc, norm, span));
        }
        let mut bubble_anchors = 0usize;
        for tail in self.tails.iter() {
            let (start_arc, body_rings, body_span) = &body_data[&tail.body_key];
            let start_a = start_arc.attachment(tail.attach);
            let other = match tail.kind {
                BalloonTailKind::Link { other_body, other_attach, .. } => {
                    let (ea, orings, ospan) = &body_data[&other_body];
                    Some(TailEnd { att: ea.attachment(other_attach), rings: orings.as_slice(), span: *ospan })
                }
                _ => None,
            };
            let resolved = resolve_endpoints(&tail.centerline, start_a.point, other.map(|e| e.att.point))?;
            let sp = &resolved.subpaths()[0];
            match tail.kind {
                BalloonTailKind::Bubbles { count, last_fraction } => {
                    let n = usize::try_from(count).map_err(|_| "Balloon bubbles exceed admission")?;
                    bubble_anchors = bubble_anchors.checked_add(n.saturating_mul(4)).filter(|&v| v <= MAX_PATH_ANCHORS).ok_or("Balloon bubbles exceed anchor admission")?;
                    let arc = SubpathArc::from_subpath(sp);
                    let f_start = arc.as_ref().map_or(1.0, |a| first_bubble_fraction(a, count, tail.base_width, last_fraction, body_rings));
                    for i in 1..=count {
                        let frac = if count > 1 { f_start + (1.0 - f_start) * ((i - 1) as f64 / (count - 1) as f64) } else { 1.0 };
                        let c = arc.as_ref().map_or(start_a.point, |a| a.sample_fraction(frac).0);
                        let t = if count > 1 { (i - 1) as f64 / (count - 1) as f64 } else { 1.0 };
                        let r = 0.5 * tail.base_width * ((1.0 - t) + t * last_fraction);
                        if r > 1e-6 {
                            let geo = PathGeometry::new(vec![circle_subpath(c, r)])?;
                            parts.push(([c[0] - r, c[1] - r, c[0] + r, c[1] + r], PartSource::Exact(geo, FillRule::NonZero)));
                        }
                    }
                }
                BalloonTailKind::Pointed | BalloonTailKind::Round | BalloonTailKind::Link { .. } => {
                    if sp.segment_count() == 1 && is_constant(&sp.segment(0)) {
                        if matches!(tail.kind, BalloonTailKind::Round) {
                            let r = tail.base_width * 0.5;
                            let geo = PathGeometry::new(vec![circle_subpath(start_a.point, r)])?;
                            parts.push(([start_a.point[0] - r, start_a.point[1] - r, start_a.point[0] + r, start_a.point[1] + r], PartSource::Exact(geo, FillRule::NonZero)));
                        }
                    } else {
                        let start = TailEnd { att: start_a, rings: body_rings, span: *body_span };
                        let rings = tail_rings(sp, tail.kind, tail.base_width, start, other, &mut segments);
                        if let Some(bounds) = rings_bounds(&rings) { parts.push((bounds, PartSource::Rings(rings))); }
                    }
                }
            }
        }
        let boxes: Vec<[f64; 4]> = parts.iter().map(|(b, _)| *b).collect();
        let components = union_components(&boxes);
        let single_comp = components.len() == 1 && components[0].len() == 1;
        let (mut subpaths, mut out_rule) = (Vec::new(), FillRule::NonZero);
        for comp in components {
            if comp.len() == 1 {
                let single_exact = match &parts[comp[0]].1 {
                    PartSource::Body(geo, rule, _) | PartSource::Exact(geo, rule) if single_comp || *rule == FillRule::NonZero => Some((geo, *rule)),
                    _ => None,
                };
                if let Some((geo, rule)) = single_exact {
                    if single_comp { out_rule = rule; }
                    subpaths.extend(geo.subpaths().iter().cloned());
                    continue;
                }
            }
            let list: Vec<Vec<Ring>> = comp.iter().filter_map(|&idx| {
                let norm = match &parts[idx].1 {
                    PartSource::Body(_, _, norm) => norm.clone(),
                    PartSource::Exact(geo, rule) => flatten_tagged(geo, *rule, *rule == FillRule::NonZero, &mut segments),
                    PartSource::Rings(rings) => normalize_shape(rings, FillRule::NonZero),
                };
                (!norm.is_empty()).then_some(norm)
            }).collect();
            for ring in &union_normalized(&list) {
                if let Some(sp) = ring_to_subpath(ring, &segments) { subpaths.push(sp); }
            }
        }
        if subpaths.is_empty() { return Err("Evaluated balloon has no geometry"); }
        if subpaths.iter().map(Subpath::len).sum::<usize>() > MAX_PATH_ANCHORS { return Err("Evaluated balloon exceeds anchor admission"); }
        Ok((PathGeometry::new(subpaths)?, out_rule))
    }

    pub fn add_body(&self, kind: BalloonBodyKind, frame: [f64; 4], rotation: f64, pin: Option<[f64; 2]>, scale: f64) -> Result<(Self, u64), &'static str> {
        let key = self.next_key;
        let next_key = key.checked_add(1).ok_or("Balloon key counter exhausted")?;
        let pin = pin.unwrap_or([frame[0] + frame[2] * 0.5, frame[1] + frame[3] * 0.5]);
        let mut bodies = self.bodies.to_vec();
        bodies.push(BalloonBody { key, frame: frame.map(canon_f64), rotation: canon_f64(rotation), pin: pin.map(canon_f64), scale: canon_f64(scale), kind });
        let next = Self { next_key, bodies: bodies.into(), tails: self.tails.clone() };
        next.validate()?;
        Ok((next, key))
    }

    pub fn edit_body(&self, key: u64, edit: impl FnOnce(&mut BalloonBody)) -> Result<Self, &'static str> {
        let mut bodies = self.bodies.to_vec();
        let b = bodies.iter_mut().find(|b| b.key == key).ok_or("Balloon body not found")?;
        edit(b);
        (b.key, b.frame, b.rotation, b.pin, b.scale) = (key, b.frame.map(canon_f64), canon_f64(b.rotation), b.pin.map(canon_f64), canon_f64(b.scale));
        let next = Self { next_key: self.next_key, bodies: bodies.into(), tails: self.tails.clone() };
        next.validate()?;
        Ok(next)
    }

    pub fn resize_body(&self, key: u64, next_frame: [f64; 4]) -> Result<Self, &'static str> {
        let [nx, ny, nw, nh] = next_frame.map(canon_f64);
        if !(next_frame.iter().all(|v| v.is_finite()) && nw > 0.0 && nh > 0.0) {
            return Err("Invalid balloon body frame");
        }
        let mut bodies = self.bodies.to_vec();
        let b = bodies.iter_mut().find(|b| b.key == key).ok_or("Balloon body not found")?;
        let [ox, oy, ow, oh] = b.frame;
        if !(ow > 0.0 && oh > 0.0) {
            return Err("Invalid balloon body frame");
        }
        let (sx, sy) = (nw / ow, nh / oh);
        let ([bx, by, bw, bh], (sin, cos)) = (baked_body_frame(b), b.rotation.sin_cos());
        let turned = |[x, y]: [f64; 2], sin: f64| [cos * x - sin * y, sin * x + cos * y];
        let [across, down] = turned([b.pin[0] - bx - bw * 0.5, b.pin[1] - by - bh * 0.5], -sin);
        let from_middle = turned([across * nw / bw, down * nh / bh], sin);
        match &mut b.kind {
            BalloonBodyKind::Drawn { geometry, .. } => {
                *geometry = Arc::new(geometry.transformed(|p| [nx + (p[0] - ox) * sx, ny + (p[1] - oy) * sy])?);
            }
            BalloonBodyKind::RoundedRect(r) => {
                *r = crate::authored::text::clamp_rounded_radii(r.map(|v| v * b.scale), nw, nh);
            }
            _ => {}
        }
        b.frame = [nx, ny, nw, nh];
        b.pin = [canon_f64(nx + nw * 0.5 + from_middle[0]), canon_f64(ny + nh * 0.5 + from_middle[1])];
        b.scale = 1.0;
        let next = Self { next_key: self.next_key, bodies: bodies.into(), tails: self.tails.clone() };
        next.validate()?;
        Ok(next)
    }

    pub fn with_body_scales(&self, scales: &[(u64, f64)]) -> Result<Self, &'static str> {
        let mut bodies = self.bodies.to_vec();
        for &(key, scale) in scales {
            if !(scale > 0.0 && scale.is_finite()) { return Err("Balloon body scale must be positive"); }
            bodies.iter_mut().find(|b| b.key == key).ok_or("Balloon body not found")?.scale = canon_f64(scale);
        }
        let next = Self { next_key: self.next_key, bodies: bodies.into(), tails: self.tails.clone() };
        next.validate()?;
        Ok(next)
    }

    pub fn remove_body(&self, key: u64) -> Result<(Self, Vec<u64>), &'static str> {
        if !self.bodies.iter().any(|b| b.key == key) { return Err("Balloon body not found"); }
        if self.bodies.len() <= 1 { return Err("Cannot remove the last body of a balloon"); }
        let (gone, kept): (Vec<_>, Vec<_>) = self.tails.iter().cloned().partition(|t| {
            t.body_key == key || matches!(t.kind, BalloonTailKind::Link { other_body, .. } if other_body == key)
        });
        let next = Self { next_key: self.next_key, bodies: self.bodies.iter().filter(|b| b.key != key).cloned().collect(), tails: kept.into() };
        next.validate()?;
        Ok((next, gone.into_iter().map(|t| t.key).collect()))
    }

    pub fn add_tail(&self, body_key: u64, attach: f64, centerline: Arc<PathGeometry>, base_width: f64, kind: BalloonTailKind) -> Result<(Self, u64), &'static str> {
        let key = self.next_key;
        let next_key = key.checked_add(1).ok_or("Balloon key counter exhausted")?;
        let mut tails = self.tails.to_vec();
        tails.push(BalloonTail { key, body_key, attach: canon_f64(attach), centerline, base_width: canon_f64(base_width), kind });
        let next = Self { next_key, bodies: self.bodies.clone(), tails: tails.into() };
        next.validate()?;
        Ok((next, key))
    }

    pub fn edit_tail(&self, key: u64, edit: impl FnOnce(&mut BalloonTail)) -> Result<Self, &'static str> {
        let mut tails = self.tails.to_vec();
        let t = tails.iter_mut().find(|t| t.key == key).ok_or("Balloon tail not found")?;
        edit(t);
        (t.key, t.attach, t.base_width) = (key, canon_f64(t.attach), canon_f64(t.base_width));
        let next = Self { next_key: self.next_key, bodies: self.bodies.clone(), tails: tails.into() };
        next.validate()?;
        Ok(next)
    }

    pub fn remove_tail(&self, key: u64) -> Result<Self, &'static str> {
        if !self.tails.iter().any(|t| t.key == key) { return Err("Balloon tail not found"); }
        let next = Self { next_key: self.next_key, bodies: self.bodies.clone(), tails: self.tails.iter().filter(|t| t.key != key).cloned().collect() };
        next.validate()?;
        Ok(next)
    }

    pub fn merge(&self, other: &BalloonRecipe, link: Option<BalloonLinkSpec>) -> Result<BalloonMerge<Self>, &'static str> {
        self.validate()?;
        other.validate()?;
        let (mut next_key, mut bodies, mut tails, mut key_map) = (self.next_key, self.bodies.to_vec(), self.tails.to_vec(), BTreeMap::new());
        let mut alloc = || -> Result<u64, &'static str> { let k = next_key; next_key = k.checked_add(1).ok_or("Balloon key counter exhausted")?; Ok(k) };
        for body in other.bodies.iter() {
            let k = alloc()?;
            key_map.insert(body.key, k);
            bodies.push(BalloonBody { key: k, ..body.clone() });
        }
        for tail in other.tails.iter() {
            let k = alloc()?;
            let kind = match tail.kind {
                BalloonTailKind::Link { other_body, other_attach, other_width } => BalloonTailKind::Link { other_body: key_map[&other_body], other_attach, other_width },
                other_kind => other_kind,
            };
            tails.push(BalloonTail { key: k, body_key: key_map[&tail.body_key], kind, ..tail.clone() });
        }
        let mut link_key = None;
        if let Some(spec) = link {
            let to_key = *key_map.get(&spec.to_source_body).ok_or("Link target body not found")?;
            let from_b = bodies.iter().find(|b| b.key == spec.from_body).ok_or("Link source body not found")?;
            let to_b = bodies.iter().find(|b| b.key == to_key).ok_or("Link target body not found")?;
            let center = |b: &BalloonBody| [b.frame[0] + b.frame[2] * 0.5, b.frame[1] + b.frame[3] * 0.5];
            let (fa, fp) = match spec.from_attach { Some(f) => (f, from_b.attachment(f)?), None => from_b.nearest_attachment(center(to_b))? };
            let (ta, tp) = match spec.to_attach { Some(f) => (f, to_b.attachment(f)?), None => to_b.nearest_attachment(center(from_b))? };
            let anchors = match spec.bend {
                Some(mid) => [
                    Anchor::new(fp.point, [0.0; 2], [(mid[0] - fp.point[0]) * (2.0 / 3.0), (mid[1] - fp.point[1]) * (2.0 / 3.0)], AnchorKind::CORNER),
                    Anchor::new(tp.point, [(mid[0] - tp.point[0]) * (2.0 / 3.0), (mid[1] - tp.point[1]) * (2.0 / 3.0)], [0.0; 2], AnchorKind::CORNER),
                ],
                None => [Anchor::corner(fp.point), Anchor::corner(if dist2d(fp.point, tp.point) > 1.0 / 128.0 { tp.point } else { [fp.point[0] + 1.0, fp.point[1]] })],
            };
            let k = alloc()?;
            tails.push(BalloonTail {
                key: k, body_key: spec.from_body, attach: canon_f64(fa),
                centerline: Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)])?),
                base_width: canon_f64(spec.from_width),
                kind: BalloonTailKind::Link { other_body: to_key, other_attach: canon_f64(ta), other_width: canon_f64(spec.to_width) },
            });
            link_key = Some(k);
        }
        let merged = Self { next_key, bodies: bodies.into(), tails: tails.into() };
        merged.validate()?;
        Ok((merged, key_map, link_key))
    }

    pub fn partition(&self, extracted: &BTreeSet<u64>) -> Result<(Self, Self, Vec<u64>), &'static str> {
        self.validate()?;
        if extracted.is_empty() || extracted.len() >= self.bodies.len() || extracted.iter().any(|&k| self.body(k).is_none()) {
            return Err("Invalid balloon body partition");
        }
        let (mut rem_t, mut ext_t, mut gone) = (Vec::new(), Vec::new(), Vec::new());
        for t in self.tails.iter() {
            let a = extracted.contains(&t.body_key);
            let b = match t.kind { BalloonTailKind::Link { other_body, .. } => extracted.contains(&other_body), _ => a };
            if a && b { ext_t.push(t.clone()); } else if !a && !b { rem_t.push(t.clone()); } else { gone.push(t.key); }
        }
        let remaining = Self { next_key: self.next_key, bodies: self.bodies.iter().filter(|b| !extracted.contains(&b.key)).cloned().collect(), tails: rem_t.into() };
        let split = Self { next_key: self.next_key, bodies: self.bodies.iter().filter(|b| extracted.contains(&b.key)).cloned().collect(), tails: ext_t.into() };
        remaining.validate()?;
        split.validate()?;
        Ok((remaining, split, gone))
    }
}

impl PathItem {
    pub fn new_balloon(id: ItemId, recipe: BalloonRecipe, style: Arc<Style>) -> Result<Self, &'static str> {
        let (geometry, fill_rule) = recipe.evaluate()?;
        let path = Self { fill_rule, balloon: Some(Arc::new(recipe)), ..Self::new(id, Arc::new(geometry), style) };
        path.validate()?;
        Ok(path)
    }

    pub fn with_balloon(&self, recipe: BalloonRecipe) -> Result<Self, &'static str> {
        let (geometry, fill_rule) = recipe.evaluate()?;
        let next = Self { geometry: Arc::new(geometry), fill_rule, shape: None, balloon: Some(Arc::new(recipe)), unknown: retained(&self.unknown, true), ..self.clone() };
        next.validate()?;
        Ok(next)
    }
}

pub fn rect_clip(rect: [f64; 4]) -> Result<(PathGeometry, FillRule), &'static str> {
    let [x, y, w, h] = rect;
    if !(rect.iter().all(|v| v.is_finite()) && w > 0.0 && h > 0.0) { return Err("Clip rectangle requires positive finite dimensions"); }
    Ok((PathGeometry::new(vec![Subpath::new(&[[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(Anchor::corner), true)])?, FillRule::NonZero))
}

pub fn clip_geometry_for_path(panel_geo: &PathGeometry, panel_rule: FillRule, panel_to_layer: Affine64, path_to_layer: Affine64) -> Result<(PathGeometry, FillRule), &'static str> {
    let into_path = valid_affine(valid_affine(path_to_layer).and_then(Affine64::inverse).ok_or("Invalid balloon placement")?.compose(valid_affine(panel_to_layer).ok_or("Invalid panel placement")?))
        .ok_or("Invalid relative clip transform")?;
    let mapped = close_geometry(panel_geo)?.transformed(|p| into_path.map(p))?;
    if mapped.anchor_count() > MAX_PATH_ANCHORS { return Err("Clip exceeds anchor admission"); }
    Ok((mapped, panel_rule))
}

pub const OUTSIDE_CLIP: &str = "Nothing of the outline is inside its clip";

fn cut_outline(outline: (&PathGeometry, FillRule), cuts: &[(&PathGeometry, FillRule)], to_frame: Affine64, tolerance: f64) -> Result<Option<PathGeometry>, &'static str> {
    let mut edge = 1;
    let mut rings = |(geometry, rule): (&PathGeometry, FillRule)| {
        let flat = flatten_geometry(geometry, rule, |p| to_frame.map(p), tolerance, &mut edge);
        normalize_shape(&flat.rings, flat.rule)
    };
    let outline = rings(outline);
    let left = cuts.iter().fold(outline, |left, &cut| intersect_regions(&left, &rings(cut), FillRule::NonZero));
    let parts: Vec<_> = left.iter().map(|ring| Subpath::new(&ring.points.iter().copied().map(Anchor::corner).collect::<Vec<_>>(), true)).collect();
    (!parts.is_empty()).then(|| PathGeometry::new(parts)).transpose()
}

pub(super) enum LinkAction { Keep, Rebind(ItemId, u64), Detach, Drop }

#[derive(Clone, Copy)]
pub(super) struct LinkRewrite {
    pub(super) refresh_result: bool,
    pub(super) drop_links: bool,
}

pub(super) fn rewrite_text_links(
    src: &VectorObject,
    tree: &TreeMap,
    text: &mut TextItem,
    slots: &mut Vec<Slot>,
    opts: LinkRewrite,
    removable: impl Fn(ItemId) -> bool,
    mut action: impl FnMut(ItemId, u64) -> Result<LinkAction, &'static str>,
) -> Result<bool, &'static str> {
    let LinkRewrite { refresh_result, drop_links } = opts;
    if text.links.is_empty() { return Ok(false); }
    let TextState::Editable { frame, result, .. } = &text.state else { return Err("Cannot modify a balloon linked by a settled text"); };
    let orig_place = src.find(text.id).and_then(|p| src.record(p)).and_then(Record::text).map_or(text.placement, |t| t.placement);
    let (mut next_frame, mut links, mut touched, mut rebound) = ((**frame).clone(), text.links.to_vec(), false, false);

    let mut map_op = |op: Operand, region: bool| -> Result<Option<Operand>, &'static str> {
        let Operand::Linked { link, part_key } = op else { return Ok(Some(op)); };
        let Some(&pid) = usize::try_from(link).ok().and_then(|i| text.links.get(i)) else { return Ok(Some(op)); };
        match action(pid, part_key)? {
            LinkAction::Keep => Ok(Some(op)),
            LinkAction::Drop => { touched = true; Ok(None) }
            LinkAction::Rebind(new_pid, new_key) => {
                let idx = links.iter().position(|&id| id == new_pid).unwrap_or_else(|| { links.push(new_pid); links.len() - 1 }) as u64;
                (touched, rebound) = (true, true);
                Ok(Some(Operand::Linked { link: idx, part_key: new_key }))
            }
            LinkAction::Detach => {
                let path = src.path_item(pid).ok_or("Linked target is not a path")?;
                let (rel, _, pa_b, _) = link_chain_in(src, tree, text.id, orig_place, pid).ok_or("Cannot detach link across nonlinear group steps")?;
                if refresh_result && pa_b.iter().any(|&gid| group_at(src, tree, gid).is_some_and(|g| g.clip.is_some())) {
                    return Err("Cannot detach a clipped linked region without recomposing");
                }
                let (outline, core, scale) = if part_key == 0 { ((close_geometry(&path.geometry)?, path.fill_rule), None, 1.) } else {
                    let body = path.balloon.as_ref().and_then(|b| b.body(part_key)).ok_or("Linked balloon body is unavailable")?;
                    let (geometry, rule) = body.outline()?;
                    let grown = region && frame.fit.is_some_and(|fit| fit.mode == FitMode::Grow);
                    ((Arc::new(geometry), rule), if region { body.core()? } else { None }, if grown { body.scale } else { 1. })
                };
                touched = true;
                let cuts: Vec<_> = core.iter().map(|core| (core, FillRule::NonZero)).chain(path.clip.iter().map(|clip| (&clip.0, clip.1))).collect();
                if cuts.is_empty() { return Ok(Some(Operand::Owned { geometry: outline.0, rule: outline.1, transform: rel })); }
                rebound = true;
                let left = cut_outline((&outline.0, outline.1), &cuts, rel, LAYOUT_TOLERANCE * scale)?;
                if region && left.is_none() { return Err(OUTSIDE_CLIP); }
                Ok(left.map(|left| Operand::Owned { geometry: Arc::new(left), rule: FillRule::NonZero, transform: Affine64::default() }))
            }
        }
    };

    if let Some(regs) = &mut next_frame.regions {
        let mut kept = Vec::with_capacity(regs.len());
        for r in regs.iter() {
            let mut ops = Vec::with_capacity(r.operands.len());
            for op in r.operands.iter().cloned() { if let Some(o) = map_op(op, true)? { ops.push(o); } }
            if !ops.is_empty() { kept.push(Region { operands: ops.into(), padding: r.padding }); }
        }
        if kept.is_empty() { return Err("Removing the last region would strand the text"); }
        *regs = kept.into();
    }
    if let Some(exs) = &mut next_frame.exclusions {
        let mut kept = Vec::with_capacity(exs.len());
        for e in exs.iter() { if let Some(operand) = map_op(e.operand.clone(), false)? { kept.push(Exclusion { operand, distance: e.distance }); } }
        next_frame.exclusions = (!kept.is_empty()).then(|| kept.into());
    }
    if !touched && !drop_links { return Ok(false); }

    let has_growth = next_frame.regions.as_ref().is_some_and(|regs| regs.iter().any(|r| r.operands.iter().any(|o| matches!(*o, Operand::Linked { part_key, .. } if part_key > 0))));
    if !has_growth && next_frame.fit.is_some_and(|f| f.mode == FitMode::Grow) {
        (next_frame.fit, touched) = (None, true);
        if refresh_result && let Some(res) = result.as_ref() && res.fit != 1.0 {
            text.result_slot = slots.len();
            slots.push(ungrown_slot(res)?);
            rebound = false;
        }
    }
    if rebound && refresh_result {
        let Slot::TextResult(res) = src.slots().get(text.result_slot).ok_or("Missing text result slot")? else { return Err("Missing text result slot") };
        text.result_slot = slots.len();
        slots.push(Slot::TextResult(Resource::from(res.as_ref().to_vec())));
    }
    if drop_links {
        let mut used = vec![false; links.len()];
        for (link, _, _) in next_frame.linked_operands() { if let Ok(i) = usize::try_from(link) && i < used.len() { used[i] = true; } }
        let (mut remap, mut kept) = (vec![None; links.len()], Vec::new());
        for (i, &id) in links.iter().enumerate() {
            if !removable(id) || used[i] { remap[i] = Some(kept.len() as u64); kept.push(id); }
        }
        if kept.len() != links.len() || kept != text.links.as_ref() {
            for op in next_frame.regions.iter_mut().flat_map(|r| r.iter_mut()).flat_map(|r| r.operands.iter_mut())
                .chain(next_frame.exclusions.iter_mut().flat_map(|e| e.iter_mut()).map(|e| &mut e.operand))
            {
                if let Operand::Linked { link, .. } = op && let Ok(i) = usize::try_from(*link) && let Some(Some(ni)) = remap.get(i) { *link = *ni; }
            }
            (text.links, touched) = (kept.into(), true);
        }
    } else if rebound {
        text.links = links.into();
    }
    if touched {
        text.frame_bytes = next_frame.canonical_encode()?.into();
        text.unknown = retained(&text.unknown, true);
    }
    Ok(touched)
}

fn commit_with_updates(
    previous: &VectorObject,
    records: Vec<Record>,
    slots: Vec<Slot>,
    counter: u64,
    updates: &[TextUpdate],
) -> Result<VectorObject, &'static str> {
    commit_with_words(previous, records, slots, counter, &updates.iter().map(TextUpdate::words).collect::<Vec<_>>())
}

pub(super) fn ungrown_slot(result: &TextResult) -> Result<Slot, &'static str> {
    let bytes = encode_result(&TextResult { fit: 1.0, ..result.clone() });
    if bytes.len() > MAX_RESULT_BYTES { return Err("Text result exceeds 64 MiB admission"); }
    Ok(Slot::TextResult(Resource::from(bytes)))
}

pub(super) fn commit_with_words(
    previous: &VectorObject,
    mut records: Vec<Record>,
    mut slots: Vec<Slot>,
    counter: u64,
    texts: &[TextWords<'_>],
) -> Result<VectorObject, &'static str> {
    let mut frames = Vec::with_capacity(texts.len());
    if !texts.is_empty() {
        let (mut uses, mut spare) = (SlotUses::of(&records, previous.anchor_unknown(), slots.len()), BTreeSet::new());
        let mut waiting: HashMap<ItemId, &TextWords<'_>, IdBuild> = texts.iter().map(|words| (words.id, words)).collect();
        for record in &mut records {
            let Some(words) = record.id().and_then(|id| waiting.remove(&id)) else { continue };
            frames.extend(write_text(record, &mut uses, &mut slots, &mut spare, words)?);
            if waiting.is_empty() { break; }
        }
        if !waiting.is_empty() { return Err("Updated text item not found"); }
        if previous.holds_only_known_items() && !spare.is_empty() { drop_slots(&mut records, &mut slots, &spare); }
    }
    let next = finalize_tree_with_frames(previous, records, slots, counter, frames)?;
    if texts.iter().any(|words| next.text_item(words.id).is_none_or(|text| text.state.is_settled())) { return Err("Updated text story, frame and result do not match"); }
    Ok(next)
}

fn rewrite_linked_records(
    src: &VectorObject,
    tree: &TreeMap,
    records: &mut [Record],
    slots: &mut Vec<Slot>,
    watch_id: ItemId,
    updates: &[TextUpdate],
    mut action: impl FnMut(bool, ItemId, u64) -> Result<LinkAction, &'static str>,
) -> Result<(), &'static str> {
    let updated_ids = updates.iter().map(|u| u.id).collect::<HashSet<_>>();
    let mut uses = SlotUses::of(records, src.anchor_unknown(), slots.len());
    for record in records {
        let Record::Text(text) = record else { continue };
        if !text.links.contains(&watch_id) { continue; }
        let has_upd = updated_ids.contains(&text.id);
        uses.reuse_result(text, slots, |text, slots| rewrite_text_links(src, tree, text, slots, LinkRewrite { refresh_result: !has_upd, drop_links: true }, |id| id == watch_id, |pid, key| action(has_upd, pid, key)))?;
    }
    Ok(())
}

fn editable_path(flat: &FlatTree, id: ItemId) -> Result<(usize, PathItem), &'static str> {
    if flat.opaque_contained(id) { return Err("Cannot edit a balloon inside an opaque container"); }
    let idx = flat.span(id).ok_or("Balloon path not found")?.0;
    let Record::Path(path) = &flat.records[idx] else { return Err("Item is not a path"); };
    Ok((idx, path.clone()))
}

fn apply_grow_scales(flat: &mut FlatTree, frame: &Frame, links: &[ItemId], fit: f64) -> Result<(), &'static str> {
    if !frame.fit.is_some_and(|f| f.mode == FitMode::Grow) { return Ok(()); }
    let mut by_path: BTreeMap<ItemId, Vec<(u64, f64)>> = BTreeMap::new();
    for (link, key, in_regions) in frame.linked_operands() {
        if in_regions && key > 0 && let Some(&pid) = usize::try_from(link).ok().and_then(|i| links.get(i)) {
            let list = by_path.entry(pid).or_default();
            if !list.iter().any(|&(k, _)| k == key) { list.push((key, fit)); }
        }
    }
    for (pid, scales) in by_path {
        let (p_idx, path) = editable_path(flat, pid)?;
        let grown = path.balloon.as_ref().ok_or("Linked balloon has no recipe")?.with_body_scales(&scales)?;
        flat.records[p_idx] = Record::Path(path.with_balloon(grown)?);
    }
    Ok(())
}

fn apply_updates_grow_scales<'a>(flat: &mut FlatTree, updates: impl IntoIterator<Item = &'a TextUpdate>) -> Result<(), &'static str> {
    for upd in updates {
        let Some((idx, _)) = flat.span(upd.id) else { continue };
        let Record::Text(t) = &flat.records[idx] else { continue };
        let links = t.links.clone();
        let owned;
        let frame = if let Some(f) = upd.frame.as_deref() {
            f
        } else if let TextState::Editable { frame, .. } = t.state() {
            owned = (**frame).clone();
            &owned
        } else {
            continue;
        };
        apply_grow_scales(flat, frame, &links, upd.result.fit)?;
    }
    Ok(())
}

impl VectorObject {
    pub fn with_balloon(&self, recipe: BalloonRecipe, style: Arc<Style>, parent: Option<ItemId>) -> Result<(Self, ItemId), &'static str> {
        if self.next_item() == u64::MAX { return Err("No vector item identities remain"); }
        let (id, mut flat) = (self.allocate_id(), FlatTree::from_object(self));
        let at = match parent {
            None => 0,
            Some(gid) => {
                if flat.opaque_contained(gid) { return Err("Cannot insert into an opaque container"); }
                let (s, _) = flat.span(gid).ok_or("Parent group not found")?;
                if !matches!(flat.records[s], Record::Group(_)) { return Err("Parent is not a group"); }
                s + 1
            }
        };
        flat.records.insert(at, Record::Path(PathItem::new_balloon(id, recipe, style)?));
        Ok((finalize_tree(self, flat.records, self.slots().to_vec(), id.0 + 1)?, id))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_balloon_and_text(
        &self, recipe: BalloonRecipe, style: Arc<Style>, story: &Story, frame: &Frame,
        result: &TextResult, media: &[Image], text_placement: Affine64,
    ) -> Result<(Self, ItemId, ItemId), &'static str> {
        let placement = valid_affine(text_placement).ok_or("Invalid text placement")?;
        if u64::MAX - self.next_item() < 2 { return Err("No vector item identities remain"); }
        let (bid, tid) = (self.allocate_id(), ItemId(self.next_item() + 1));
        let path = PathItem::new_balloon(bid, recipe, style)?;
        let (sb, fb, rb) = (story.canonical_encode()?, frame.canonical_encode()?, encode_result(result));
        if rb.len() > MAX_RESULT_BYTES { return Err("Text result exceeds 64 MiB admission"); }
        let mut slots = self.slots().to_vec();
        let (s_slot, r_slot) = (slots.len(), slots.len() + 1);
        slots.extend([Slot::TextStory(Resource::from(sb)), Slot::TextResult(Resource::from(rb))]);
        let mut text = TextItem::new(tid, s_slot, r_slot, fb.into());
        text.placement = placement;
        text.media = (slots.len()..slots.len() + media.len()).collect();
        slots.extend(media.iter().cloned().map(Slot::Image));
        if frame.linked_operands().next().is_some() { text.links = Box::from([bid]); }
        let mut records = Vec::with_capacity(self.record_count() + 2);
        records.extend([Record::Text(Box::new(text)), Record::Path(path)]);
        records.extend(self.records().map(|(_, r)| r.clone()));
        let next = finalize_tree(self, records, slots, tid.0 + 1)?;
        if next.text_item(tid).is_none_or(|t| t.state.is_settled()) { return Err("Balloon text story, frame and result do not match"); }
        Ok((next, bid, tid))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_linked_text(
        &self, links: &[ItemId], insert_before: ItemId, story: &Story, frame: &Frame,
        result: &TextResult, media: &[Image], text_placement: Affine64,
    ) -> Result<(Self, ItemId), &'static str> {
        let placement = valid_affine(text_placement).ok_or("Invalid text placement")?;
        if self.next_item() == u64::MAX { return Err("No vector item identities remain"); }
        let mut flat = FlatTree::from_object(self);
        if flat.opaque_contained(insert_before) { return Err("Cannot insert text inside an opaque container"); }
        let at = flat.span(insert_before).ok_or("Linked path not found")?.0;
        let tid = self.allocate_id();
        let (sb, fb, rb) = (story.canonical_encode()?, frame.canonical_encode()?, encode_result(result));
        if rb.len() > MAX_RESULT_BYTES { return Err("Text result exceeds 64 MiB admission"); }
        let mut slots = self.slots().to_vec();
        let (s_slot, r_slot) = (slots.len(), slots.len() + 1);
        slots.extend([Slot::TextStory(Resource::from(sb)), Slot::TextResult(Resource::from(rb))]);
        let mut text = TextItem::new(tid, s_slot, r_slot, fb.into());
        text.placement = placement;
        text.media = (slots.len()..slots.len() + media.len()).collect();
        slots.extend(media.iter().cloned().map(Slot::Image));
        text.links = links.into();
        apply_grow_scales(&mut flat, frame, links, result.fit)?;
        flat.records.insert(at, Record::Text(Box::new(text)));
        let next = finalize_tree(self, flat.records, slots, tid.0 + 1)?;
        if next.text_item(tid).is_none_or(|t| t.state.is_settled()) { return Err("Linked text story, frame and result do not match"); }
        Ok((next, tid))
    }

    pub fn edit_balloon(&self, path_id: ItemId, recipe: BalloonRecipe, text_updates: &[TextUpdate]) -> Result<Self, &'static str> {
        let mut flat = FlatTree::from_object(self);
        let (idx, path) = editable_path(&flat, path_id)?;
        flat.records[idx] = Record::Path(path.with_balloon(recipe)?);
        apply_updates_grow_scales(&mut flat, text_updates)?;
        commit_with_updates(self, flat.records, self.slots().to_vec(), self.next_item(), text_updates)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn replace_linked_text(
        &self, text_id: ItemId, links: &[ItemId], story: &Story, frame: &Frame,
        result: &TextResult, media: &[Image], placement: Affine64,
    ) -> Result<Self, &'static str> {
        let mut flat = FlatTree::from_object(self);
        if flat.opaque_contained(text_id) { return Err("Cannot edit text inside an opaque container"); }
        let idx = flat.span(text_id).ok_or("Text item not found")?.0;
        if let Record::Text(t) = &mut flat.records[idx] {
            t.links = links.into();
        } else {
            return Err("Item is not a text");
        }
        apply_grow_scales(&mut flat, frame, links, result.fit)?;
        let words = TextWords { id: text_id, story: Some(story), frame: Some(frame), result, media: Some(media), placement: Some(placement), encoded: None };
        commit_with_words(self, flat.records, self.slots().to_vec(), self.next_item(), &[words])
    }

    #[allow(clippy::too_many_arguments)]
    pub fn grow_balloon_for_text(
        &self, text_id: ItemId, story: &Story, frame: &Frame, result: &TextResult,
        media: &[Image], placement: Affine64, extra_updates: &[TextUpdate],
    ) -> Result<Self, &'static str> {
        let mut flat = FlatTree::from_object(self);
        if flat.opaque_contained(text_id) { return Err("Cannot edit text inside an opaque container"); }
        let idx = flat.span(text_id).ok_or("Text item not found")?.0;
        let Record::Text(t) = &flat.records[idx] else { return Err("Item is not a text"); };
        let links = t.links.clone();
        apply_grow_scales(&mut flat, frame, &links, result.fit)?;
        let words = TextWords { id: text_id, story: Some(story), frame: Some(frame), result, media: Some(media), placement: Some(placement), encoded: None };
        let texts: Vec<_> = std::iter::once(words).chain(extra_updates.iter().map(TextUpdate::words)).collect();
        commit_with_words(self, flat.records, self.slots().to_vec(), self.next_item(), &texts)
    }

    pub fn replace_texts(&self, texts: &[(TextUpdate, EncodedText)], links: Option<&[ItemId]>) -> Result<Self, &'static str> {
        let mut flat = FlatTree::from_object(self);
        for (update, _) in texts {
            if flat.opaque_contained(update.id) { return Err("Cannot edit text inside an opaque container"); }
            let at = flat.span(update.id).ok_or("Text item not found")?.0;
            if let (Some(links), Record::Text(text)) = (links, &mut flat.records[at]) { text.links = links.into(); }
        }
        apply_updates_grow_scales(&mut flat, texts.iter().map(|(update, _)| update))?;
        let words: Vec<_> = texts.iter().map(|(update, encoded)| TextWords { encoded: Some(encoded), ..update.words() }).collect();
        commit_with_words(self, flat.records, self.slots().to_vec(), self.next_item(), &words)
    }

    pub fn join_balloons(
        &self, target_id: ItemId, source_id: ItemId, link: Option<BalloonLinkSpec>, text_updates: &[TextUpdate],
    ) -> Result<BalloonMerge<Self>, &'static str> {
        if target_id == source_id { return Err("Cannot join a balloon with itself"); }
        let mut flat = FlatTree::from_object(self);
        let ((t_idx, target_path), (s_idx, source_path)) = (editable_path(&flat, target_id)?, editable_path(&flat, source_id)?);
        let target_parent = flat.parent(target_id).ok_or("Balloon path not found")?;
        let source_parent = flat.parent(source_id).ok_or("Balloon path not found")?;
        let delta = valid_affine(
            flat.parent_affine(target_parent).and_then(Affine64::inverse).ok_or("Cannot join across nonlinear group steps")?
                .compose(flat.parent_affine(source_parent).ok_or("Cannot join across nonlinear group steps")?),
        ).ok_or("Invalid relative placement")?;
        let clips_ok = match (&target_path.clip, &source_path.clip) {
            (None, None) => true,
            (Some(a), Some(b)) => a.1 == b.1 && a.0 == b.0.transformed(|p| delta.map(p))?,
            _ => false,
        };
        if !clips_ok { return Err("Cannot join balloons with different panel cuts"); }
        let target_recipe = target_path.balloon.as_deref().cloned().map_or_else(|| BalloonRecipe::from_closed_path(target_path.geometry.clone(), target_path.fill_rule), Ok)?;
        let raw_source = source_path.balloon.as_deref().cloned().map_or_else(|| BalloonRecipe::from_closed_path(source_path.geometry.clone(), source_path.fill_rule), Ok)?;
        let single_key = (raw_source.bodies.len() == 1 && raw_source.tails.is_empty()).then(|| raw_source.bodies[0].key);
        let source_recipe = if delta.is_identity() { raw_source } else { raw_source.transformed(delta).ok_or("Cannot join across a non-similarity group transform")? };
        let (merged, key_map, link_key) = target_recipe.merge(&source_recipe, link)?;
        let mut slots = self.slots().to_vec();
        rewrite_linked_records(self, &flat.tree, &mut flat.records, &mut slots, source_id, text_updates, |has_upd, pid, key| {
            if pid != source_id { return Ok(LinkAction::Keep); }
            if key > 0 { Ok(LinkAction::Rebind(target_id, *key_map.get(&key).ok_or("Linked source balloon body missing")?)) }
            else if let Some(only_k) = single_key { Ok(LinkAction::Rebind(target_id, key_map[&only_k])) }
            else if has_upd { Ok(LinkAction::Rebind(target_id, 0)) }
            else { Err("Joining a tailed balloon referenced as a whole requires recomposing its text") }
        })?;
        flat.records[t_idx] = Record::Path(target_path.with_balloon(merged)?);
        let lift: Vec<usize> = flat.records.iter().enumerate().skip(t_idx + 1).filter_map(|(i, rec)| {
            let Record::Text(t) = rec else { return None };
            (flat.parent(t.id) == Some(target_parent) && t.links.contains(&target_id)).then_some(i)
        }).collect();
        let mut out = Vec::with_capacity(flat.records.len().saturating_sub(1));
        for (i, rec) in flat.records.iter().enumerate() {
            if i == t_idx { out.extend(lift.iter().map(|&li| flat.records[li].clone())); }
            if i != s_idx && !lift.contains(&i) { out.push(rec.clone()); }
        }
        Ok((commit_with_updates(self, out, slots, self.next_item(), text_updates)?, key_map, link_key))
    }

    pub fn separate_balloon_bodies(
        &self, path_id: ItemId, extracted_bodies: &BTreeSet<u64>, text_updates: &[TextUpdate],
    ) -> Result<(Self, ItemId, Vec<u64>), &'static str> {
        if self.next_item() == u64::MAX { return Err("No vector item identities remain"); }
        let mut flat = FlatTree::from_object(self);
        let (idx, path) = editable_path(&flat, path_id)?;
        let (remaining, extracted, removed_tails) = path.balloon.as_ref().ok_or("Path has no balloon recipe")?.partition(extracted_bodies)?;
        let new_id = self.allocate_id();
        let new_path = PathItem { clip: path.clip.clone(), hidden: path.hidden, locked: path.locked, ..PathItem::new_balloon(new_id, extracted, path.style.clone())? };
        let mut slots = self.slots().to_vec();
        rewrite_linked_records(self, &flat.tree, &mut flat.records, &mut slots, path_id, text_updates, |_, pid, key| {
            Ok(if pid == path_id && extracted_bodies.contains(&key) { LinkAction::Rebind(new_id, key) } else { LinkAction::Keep })
        })?;
        flat.records[idx] = Record::Path(path.with_balloon(remaining)?);
        flat.records.insert(idx + 1, Record::Path(new_path));
        Ok((commit_with_updates(self, flat.records, slots, new_id.0 + 1, text_updates)?, new_id, removed_tails))
    }

    pub fn remove_balloon_body(
        &self, path_id: ItemId, body_key: u64, remove_regions: bool, text_updates: &[TextUpdate],
    ) -> Result<(Self, Vec<u64>), &'static str> {
        let mut flat = FlatTree::from_object(self);
        let (idx, path) = editable_path(&flat, path_id)?;
        let (remaining, removed_tails) = path.balloon.as_ref().ok_or("Path has no balloon recipe")?.remove_body(body_key)?;
        let mut slots = self.slots().to_vec();
        rewrite_linked_records(self, &flat.tree, &mut flat.records, &mut slots, path_id, text_updates, |_, pid, key| {
            Ok(if pid == path_id && key == body_key { if remove_regions { LinkAction::Drop } else { LinkAction::Detach } } else { LinkAction::Keep })
        })?;
        flat.records[idx] = Record::Path(path.with_balloon(remaining)?);
        Ok((commit_with_updates(self, flat.records, slots, self.next_item(), text_updates)?, removed_tails))
    }

    pub fn copy_balloon_bodies_into(
        &self, path_id: ItemId, body_keys: &BTreeSet<u64>, text_ids: &BTreeSet<ItemId>,
        target: &VectorObject, affine: Option<Affine64>,
    ) -> Result<(ItemId, BTreeSet<ItemId>, VectorObject), &'static str> {
        if body_keys.is_empty() { return Err("Select at least one balloon body to copy"); }
        let mut flat = FlatTree::from_object(self);
        let (idx, path) = editable_path(&flat, path_id)?;
        let recipe = path.balloon.as_ref().ok_or("Path has no balloon recipe")?;
        let all_bodies = body_keys.len() == recipe.bodies.len() && recipe.bodies.iter().all(|b| body_keys.contains(&b.key));
        let (staged, copy_path_id) = if all_bodies {
            (self.clone(), path_id)
        } else {
            if self.next_item() == u64::MAX { return Err("No vector item identities remain"); }
            let (_, extracted, _) = recipe.partition(body_keys)?;
            let ext_id = self.allocate_id();
            let ext_path = PathItem { clip: path.clip.clone(), hidden: path.hidden, locked: path.locked, ..PathItem::new_balloon(ext_id, extracted, path.style.clone())? };
            let mut slots = self.slots().to_vec();
            for &tid in text_ids {
                if flat.opaque_contained(tid) { return Err("Copy the whole layer to include settled or opaque items"); }
                let t_idx = flat.span(tid).ok_or("Text item not found")?.0;
                let Record::Text(text) = &mut flat.records[t_idx] else { return Err("Item is not a text"); };
                rewrite_text_links(self, &flat.tree, text, &mut slots, LinkRewrite { refresh_result: true, drop_links: true }, |id| id == path_id, |pid, key| {
                    Ok(if pid == path_id && key > 0 && body_keys.contains(&key) { LinkAction::Rebind(ext_id, key) } else { LinkAction::Keep })
                })?;
            }
            flat.records.insert(idx + 1, Record::Path(ext_path));
            (finalize_tree(self, flat.records, slots, ext_id.0 + 1)?, ext_id)
        };
        let mut ids = text_ids.clone();
        ids.insert(copy_path_id);
        let (fresh, next_target) = staged.copy_items_into(&ids, target, affine)?;
        let new_path_id = fresh.iter().copied().find(|&id| next_target.path_item(id).is_some()).ok_or("Copied balloon path missing")?;
        let new_tids = fresh.into_iter().filter(|&id| id != new_path_id).collect();
        Ok((new_path_id, new_tids, next_target))
    }

    pub fn set_balloon_clip(&self, path_id: ItemId, clip: Option<(PathGeometry, FillRule)>, text_updates: &[TextUpdate]) -> Result<Self, &'static str> {
        if text_updates.is_empty() { return self.set_item_clip(path_id, clip.map(Arc::new)); }
        if let Some((geo, _)) = &clip && (geo.anchor_count() > MAX_PATH_ANCHORS || !geo.subpaths().iter().all(|s| s.closed)) {
            return Err("Clip must be closed and within anchor admission");
        }
        let mut flat = FlatTree::from_object(self);
        let (idx, mut path) = editable_path(&flat, path_id)?;
        (path.clip, path.unknown) = (clip.map(Arc::new), retained(&path.unknown, true));
        flat.records[idx] = Record::Path(path);
        apply_updates_grow_scales(&mut flat, text_updates)?;
        commit_with_updates(self, flat.records, self.slots().to_vec(), self.next_item(), text_updates)
    }
}

#[cfg(test)]
#[path = "balloon_tests.rs"]
mod tests;
