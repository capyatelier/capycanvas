use super::{
    add, bezier, chord_parameters, distance, dot, end_direction, project, solve, start_direction, sub, unit,
    path_simplify::{Fit, corner},
};
use layer_core::authored::{
    Affine64,
    vector::{
        AnchorKind, InkStop, Origin, PaintEntry, PathGeometry, PathItem, Segment, Stroke, Style, Subpath, WidthKnot,
        WidthProfile, build_subpath, carry_ink, closest_segment, portion, remap_origin_knots,
    },
};
use std::{collections::BTreeMap, sync::Arc};

pub const WIDTH_FACTOR_BASE: f64 = 1.25;
const WIDTH_TOL_SCREEN_PX: f64 = 0.1;
const SHAPE_TOL_SCREEN_PX: f64 = 0.5;
const GL5_T: [f64; 5] = [0.04691007703066802, 0.23076534494715845, 0.5, 0.7692346550528415, 0.9530899229693319];
const GL5_W: [f64; 5] = [0.11846344252809454, 0.23931433524968324, 0.28444444444444444, 0.23931433524968324, 0.11846344252809454];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrabbedTip { Start, End }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RedrawEnd { Join { end_s: f64 }, FreeTip(GrabbedTip) }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RedrawSpan {
    pub s_a: f64,
    pub span_len: f64,
    pub reversed: bool,
    pub start_free: bool,
    pub end_free: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpliceTangents { KeepOutsideSmooth, FollowTraceIfSmooth }

pub fn smoothstep_falloff(dist: f64, radius: f64) -> f64 {
    if radius <= 0.0 { return 0.0; }
    let u = (1.0 - (dist / radius).clamp(0.0, 1.0)).clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

fn seg_cubic(s: Segment) -> [[f64; 2]; 4] { [s.from, s.control[0], s.control[1], s.to] }
pub(super) fn cubic_seg(c: [[f64; 2]; 4]) -> Segment { Segment { from: c[0], control: [c[1], c[2]], to: c[3] } }
fn seg_start_dir(s: Segment) -> [f64; 2] { start_direction(&seg_cubic(s)) }
fn seg_end_dir(s: Segment) -> [f64; 2] { end_direction(&seg_cubic(s)) }

fn box_dist_sq(b: [f64; 4], p: [f64; 2]) -> f64 {
    let dx = (b[0] - p[0]).max(p[0] - b[2]).max(0.0);
    let dy = (b[1] - p[1]).max(p[1] - b[3]).max(0.0);
    dx * dx + dy * dy
}

fn seg_speed(s: Segment, t: f64) -> f64 {
    let m = 1.0 - t;
    let [a, b, c] = [3.0 * m * m, 6.0 * m * t, 3.0 * t * t];
    let dx = a * (s.control[0][0] - s.from[0]) + b * (s.control[1][0] - s.control[0][0]) + c * (s.to[0] - s.control[1][0]);
    let dy = a * (s.control[0][1] - s.from[1]) + b * (s.control[1][1] - s.control[0][1]) + c * (s.to[1] - s.control[1][1]);
    dx.hypot(dy)
}

fn seg_arc_len_to(s: Segment, t: f64) -> f64 {
    if t <= 0.0 { return 0.0; }
    if s.is_line() { return distance(s.from, s.to) * t; }
    let half = 0.5 * t;
    let panel = |base: f64| GL5_T.iter().zip(GL5_W).map(|(&u, w)| w * seg_speed(s, base + half * u)).sum::<f64>() * half;
    panel(0.0) + panel(half)
}

fn closest_on_segment_within(seg: Segment, pt: [f64; 2], limit: f64, mut accept: impl FnMut(f64, f64)) {
    if seg.is_line() {
        let d = sub(seg.to, seg.from);
        let len2 = dot(d, d);
        let u = if len2 > 0.0 { (dot(sub(pt, seg.from), d) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let dist = distance([seg.from[0] + d[0] * u, seg.from[1] + d[1] * u], pt);
        if dist <= limit { accept(u, dist); }
        return;
    }
    let (mut last_p, mut last_t) = (seg.from, 0.0);
    seg.flatten(0.5, |p, t| {
        let d = sub(p, last_p);
        let len2 = dot(d, d);
        let u = if len2 > 0.0 { (dot(sub(pt, last_p), d) / len2).clamp(0.0, 1.0) } else { 0.0 };
        if distance([last_p[0] + d[0] * u, last_p[1] + d[1] * u], pt) - 0.5 <= limit {
            let (at, exact_d) = closest_segment(seg, pt, last_t, t);
            if exact_d <= limit { accept(at, exact_d); }
        }
        (last_p, last_t) = (p, t);
    });
}

#[derive(Clone, Debug)]
pub struct SubpathCurve {
    pub subpath_index: usize,
    pub seg_base: u32,
    pub total_segments: u32,
    pub closed: bool,
    pub total_len: f64,
    pub plane: Affine64,
    pub inv_plane: Affine64,
    segments: Vec<Segment>,
    seg_boxes: Vec<[f64; 4]>,
    seg_start_s: Vec<f64>,
    anchor_kinds: Vec<AnchorKind>,
}

impl SubpathCurve {
    pub fn from_subpath(
        subpath: &Subpath,
        subpath_index: usize,
        seg_base: u32,
        total_segments: u32,
        plane: Affine64,
    ) -> Option<Self> {
        let seg_count = subpath.segment_count();
        if seg_count == 0 { return None; }
        let inv_plane = plane.inverse()?;
        let mut segments = Vec::with_capacity(seg_count);
        let mut seg_boxes = Vec::with_capacity(seg_count);
        let mut seg_start_s = Vec::with_capacity(seg_count + 1);
        let mut cursor_s = 0.0;
        for raw in subpath.segments() {
            let seg = raw.map(|p| plane.map(p));
            seg_start_s.push(cursor_s);
            cursor_s += seg_arc_len_to(seg, 1.0);
            seg_boxes.push(seg.bounds());
            segments.push(seg);
        }
        seg_start_s.push(cursor_s);
        if cursor_s <= 1e-9 { return None; }

        let anchor_kinds: Vec<AnchorKind> = subpath.anchors().map(|a| a.kind).collect();
        Some(Self {
            subpath_index, seg_base, total_segments, closed: subpath.closed, total_len: cursor_s,
            plane, inv_plane, segments, seg_boxes, seg_start_s, anchor_kinds,
        })
    }

    pub fn is_anchor_corner(&self, s: f64) -> bool {
        let ns = self.normalize_s(s);
        let idx = self.seg_start_s.partition_point(|&v| v < ns);
        let n_seg = self.segments.len();
        let check = |i: usize| -> bool {
            if i >= self.seg_start_s.len() || self.arc_dist(ns, self.seg_start_s[i]) > 1e-3 { return false; }
            let a = if self.closed { i % n_seg } else { i };
            if !self.closed && (a == 0 || a + 1 == self.anchor_kinds.len()) { return true; }
            self.anchor_kinds.get(a).copied() == Some(AnchorKind::CORNER) && {
                let prev = if a == 0 { n_seg - 1 } else { a - 1 };
                corner(dot(seg_end_dir(self.segments[prev]), seg_start_dir(self.segments[a % n_seg])))
            }
        };
        check(idx) || (idx > 0 && check(idx - 1)) || (self.closed && (check(0) || check(n_seg)))
    }

    fn mean_dir(&self, s0: f64, s1: f64) -> Option<[f64; 2]> {
        let span = s1 - s0;
        if span <= 1e-6 { return None; }
        let steps = 8usize;
        let mut sum = [0.0; 2];
        for k in 0..=steps {
            let u = k as f64 / steps as f64;
            let w = u - 0.5;
            let p = self.point_at_s(s0 + span * u);
            sum[0] += w * p[0];
            sum[1] += w * p[1];
        }
        let dir = unit(sum);
        (dot(dir, dir) > 0.25).then_some(dir)
    }

    fn is_corner_at_scale(&self, c: f64, radius: f64) -> bool {
        if !self.closed && (c <= 1e-4 || c >= self.total_len - 1e-4) { return true; }
        let span_b = radius.min(if self.closed { self.total_len * 0.5 } else { c });
        let span_f = radius.min(if self.closed { self.total_len * 0.5 } else { self.total_len - c });
        let (Some(before), Some(after)) = (self.mean_dir(c - span_b, c), self.mean_dir(c, c + span_f)) else {
            return false;
        };
        corner(dot(before, after))
    }

    fn detect_smooth_corners(&self, lo: f64, hi: f64, radius: f64, line_w: f64, out: &mut Vec<f64>) {
        let short = (radius * 0.25).max(line_w.max(1.0)).min(radius);
        let (scan_lo, scan_hi) = if self.closed { (lo, hi) } else { (lo.max(0.0), hi.min(self.total_len)) };
        let span = scan_hi - scan_lo;
        if span <= 1e-3 { return; }

        let target_step = (short / 6.0).clamp(1.0, 4.0);
        let n_inner = ((span / target_step).ceil() as usize).clamp(4, 8192);
        let h = span / n_inner as f64;
        let half_k = ((short * 0.5) / h).round().max(1.0) as usize;
        let grid_start = scan_lo - half_k as f64 * h;
        let dirs: Vec<[f64; 2]> = (0..=n_inner + 2 * half_k).map(|j| {
            let s = grid_start + j as f64 * h;
            self.tangent_at_s(s, self.closed || s < self.total_len - 1e-6)
        }).collect();

        let mut i = 0;
        while i <= n_inner {
            if !corner(dot(dirs[i], dirs[i + 2 * half_k])) { i += 1; continue; }
            let a = i;
            while i <= n_inner && corner(dot(dirs[i], dirs[i + 2 * half_k])) { i += 1; }
            let b = i - 1;
            if (b - a) as f64 * h > short * 2.0 { continue; }
            let best = (a..=b).min_by(|&u, &v| {
                dot(dirs[u + half_k - 1], dirs[u + half_k + 1])
                    .total_cmp(&dot(dirs[v + half_k - 1], dirs[v + half_k + 1]))
            }).unwrap();
            let c = best + half_k;
            let inner_turn = dot(dirs[c - 1], dirs[c + 1]).clamp(-1.0, 1.0).acos();
            let short_turn = dot(dirs[c - half_k], dirs[c + half_k]).clamp(-1.0, 1.0).acos();
            if half_k > 1 && inner_turn * (half_k as f64) < short_turn * 1.5 { continue; }
            let mut apex = scan_lo + best as f64 * h;
            let ns = self.normalize_s(apex);
            let ai = self.seg_start_s.partition_point(|&v| v < ns);
            let mut near = (h * 1.1, 0.0);
            for k in [ai.saturating_sub(1), ai, 0, self.seg_start_s.len() - 1] {
                if let Some(&anchor_s) = self.seg_start_s.get(k) {
                    let diff = self.signed_arc_diff(ns, anchor_s);
                    if diff.abs() <= near.0 { near = (diff.abs(), diff); }
                }
            }
            apex += near.1;
            if !self.closed && (apex <= 1e-4 || apex >= self.total_len - 1e-4) { continue; }
            if self.is_corner_at_scale(apex, radius) { out.push(apex); }
        }
    }

    pub fn endpoints(&self) -> Option<([f64; 2], [f64; 2])> {
        (!self.closed).then(|| (self.segments[0].from, self.segments.last().unwrap().to))
    }

    pub fn segment_count(&self) -> usize { self.segments.len() }

    pub fn normalize_s(&self, s: f64) -> f64 {
        if self.closed { s.rem_euclid(self.total_len) } else { s.clamp(0.0, self.total_len) }
    }

    pub fn signed_arc_diff(&self, from: f64, to: f64) -> f64 {
        if self.closed {
            let d = (to - from).rem_euclid(self.total_len);
            if d > self.total_len * 0.5 { d - self.total_len } else { d }
        } else {
            to - from
        }
    }

    pub fn arc_dist(&self, a: f64, b: f64) -> f64 { self.signed_arc_diff(a, b).abs() }

    pub fn window_span(&self, s: f64, radius: f64) -> (f64, f64) {
        if self.closed {
            let len = (radius * 2.0).min(self.total_len);
            ((s - len * 0.5).rem_euclid(self.total_len), len)
        } else {
            let lo = (s - radius).max(0.0);
            (lo, ((s + radius).min(self.total_len) - lo).max(0.0))
        }
    }

    pub fn s_of(&self, seg: usize, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        self.seg_start_s[seg] + seg_arc_len_to(self.segments[seg], t)
    }

    pub fn seg_t_of(&self, s: f64) -> (usize, f64) {
        let s = self.normalize_s(s);
        let seg = self.seg_start_s.partition_point(|&v| v <= s).saturating_sub(1).min(self.segments.len() - 1);
        let seg_len = self.seg_start_s[seg + 1] - self.seg_start_s[seg];
        let target = s - self.seg_start_s[seg];
        if target <= 0.0 { return (seg, 0.0); }
        if target >= seg_len || seg_len <= 1e-12 { return (seg, 1.0); }
        let curve = self.segments[seg];
        if curve.is_line() { return (seg, (target / seg_len).clamp(0.0, 1.0)); }
        let (mut lo, mut hi, mut t) = (0.0, 1.0, (target / seg_len).clamp(0.0, 1.0));
        for _ in 0..8 {
            let err = seg_arc_len_to(curve, t) - target;
            if err.abs() <= 1e-6 * seg_len.max(1e-6) { break; }
            if err < 0.0 { lo = t; } else { hi = t; }
            let spd = seg_speed(curve, t);
            let next = if spd > 1e-9 { t - err / spd } else { (lo + hi) * 0.5 };
            t = if next > lo && next < hi { next } else { (lo + hi) * 0.5 };
        }
        (seg, t)
    }

    pub fn point_at_s(&self, s: f64) -> [f64; 2] {
        let (seg, t) = self.seg_t_of(s);
        self.segments[seg].point(t)
    }

    fn tangent_at_s(&self, s: f64, leaving: bool) -> [f64; 2] {
        let (seg, t) = self.seg_t_of(s);
        let n = self.segments.len();
        if leaving {
            if t >= 1.0 - 1e-6 {
                if self.closed || seg + 1 < n { seg_start_dir(self.segments[(seg + 1) % n]) }
                else { seg_end_dir(self.segments[seg]) }
            } else if t <= 1e-6 {
                seg_start_dir(self.segments[seg])
            } else {
                seg_start_dir(self.segments[seg].split(t).1)
            }
        } else if t <= 1e-6 {
            if self.closed || seg > 0 { seg_end_dir(self.segments[(seg + n - 1) % n]) }
            else { seg_start_dir(self.segments[0]) }
        } else if t >= 1.0 - 1e-6 {
            seg_end_dir(self.segments[seg])
        } else {
            seg_end_dir(self.segments[seg].split(t).0)
        }
    }

    fn for_each_seg_in_arc(&self, s0: f64, arc_len: f64, mut f: impl FnMut(usize)) {
        let n = self.segments.len();
        if arc_len <= 0.0 || n == 0 { return; }
        if self.closed && arc_len >= self.total_len - 1e-6 {
            for i in 0..n { f(i); }
            return;
        }
        let (a, _) = self.seg_t_of(s0);
        let (b, _) = self.seg_t_of(s0 + arc_len);
        f(a);
        if a == b && (!self.closed || arc_len <= self.seg_start_s[a + 1] - self.seg_start_s[a] + 1e-6) { return; }
        let mut i = (a + 1) % n;
        while i != b {
            f(i);
            i = (i + 1) % n;
        }
        if b != a { f(b); }
    }

    pub fn sample_span(&self, s_start: f64, span_len: f64, step: f64) -> Vec<[f64; 2]> {
        self.sample_span_with_s(s_start, span_len, step).into_iter().map(|(_, p)| p).collect()
    }

    pub fn sample_span_with_s(&self, s_start: f64, span_len: f64, step: f64) -> Vec<(f64, [f64; 2])> {
        if span_len <= 0.0 { return Vec::new(); }
        let count = ((span_len / step.max(1.0)).ceil() as usize).clamp(2, 512);
        (0..=count).map(|i| {
            let s = s_start + span_len * (i as f64 / count as f64);
            (s, self.point_at_s(s))
        }).collect()
    }

    pub fn nearest_point(&self, pt: [f64; 2]) -> (f64, f64) {
        let mut best = (0usize, 0.0f64, f64::INFINITY);
        for (i, seg) in self.segments.iter().enumerate() {
            let d = distance(seg.from, pt);
            if d < best.2 { best = (i, 0.0, d); }
        }
        if !self.closed {
            let last = self.segments.len() - 1;
            let d = distance(self.segments[last].to, pt);
            if d < best.2 { best = (last, 1.0, d); }
        }
        for (seg_idx, &seg) in self.segments.iter().enumerate() {
            if box_dist_sq(self.seg_boxes[seg_idx], pt) > best.2 * best.2 + 1e-12 { continue; }
            closest_on_segment_within(seg, pt, best.2, |t, exact_d| {
                if exact_d < best.2 { best = (seg_idx, t, exact_d); }
            });
        }
        (self.s_of(best.0, best.1), best.2)
    }

    pub fn track_along(&self, last_s: f64, pt: [f64; 2], max_window: f64, reach: f64) -> Option<f64> {
        let s0 = if self.closed { (last_s - max_window).rem_euclid(self.total_len) } else { (last_s - max_window).max(0.0) };
        let len = if self.closed { (max_window * 2.0).min(self.total_len) } else { (last_s + max_window).min(self.total_len) - s0 };
        let mut best: Option<(f64, f64)> = None;
        self.for_each_seg_in_arc(s0, len, |seg_idx| {
            if box_dist_sq(self.seg_boxes[seg_idx], pt) > reach * reach + 1e-12 { return; }
            let cap = best.map_or(reach, |(_, bd)| bd);
            closest_on_segment_within(self.segments[seg_idx], pt, cap, |t, exact_d| {
                let cand_s = self.s_of(seg_idx, t);
                if exact_d <= reach && self.arc_dist(last_s, cand_s) <= max_window && best.is_none_or(|(_, bd)| exact_d < bd) {
                    best = Some((cand_s, exact_d));
                }
            });
        });
        best.map(|(s, _)| s)
    }
}

#[derive(Clone, Debug)]
pub struct ArcWeights {
    pub total_len: f64,
    pub closed: bool,
    pub radius: f64,
    step: f64,
    values: Vec<f64>,
    touched_lo: usize,
    touched_hi: usize,
}

impl ArcWeights {
    pub fn new(curve: &SubpathCurve, radius: f64) -> Self {
        let radius = radius.max(0.5);
        let desired_step = (radius / 8.0).clamp(0.5, 4.0);
        let count = ((curve.total_len / desired_step).ceil() as usize).clamp(2, 16384);
        let step = curve.total_len / count as f64;
        Self {
            total_len: curve.total_len,
            closed: curve.closed,
            radius,
            step,
            values: vec![0.0; if curve.closed { count } else { count + 1 }],
            touched_lo: usize::MAX,
            touched_hi: 0,
        }
    }

    pub fn is_empty(&self) -> bool { self.touched_lo > self.touched_hi }

    fn signed_diff(&self, from: f64, to: f64) -> f64 {
        if self.closed {
            let d = (to - from).rem_euclid(self.total_len);
            if d > self.total_len * 0.5 { d - self.total_len } else { d }
        } else {
            to - from
        }
    }

    pub fn sweep(&mut self, s0: f64, p0: f64, s1: f64, p1: f64) {
        let (p0, p1) = (p0.clamp(0.0, 1.0), p1.clamp(0.0, 1.0));
        if p0 <= 0.0 && p1 <= 0.0 { return; }
        let ds = self.signed_diff(s0, s1);
        let const_p = (p1 - p0).abs() <= 1e-6;
        let sub_steps = if const_p { 1 } else { ((ds.abs() / (self.radius * 0.1)).ceil() as usize).clamp(1, 32) };
        let n = self.values.len();
        let half = ((ds.abs() * 0.5 + self.radius + self.step) / self.step).ceil() as isize + 1;
        let center = ((s0 + ds * 0.5) / self.step).round() as isize;
        let half = half.min((n as isize) / 2 + 1);

        for raw_i in (center - half)..=(center + half) {
            let idx = if self.closed {
                raw_i.rem_euclid(n as isize) as usize
            } else if raw_i < 0 || raw_i >= n as isize {
                continue;
            } else {
                raw_i as usize
            };
            let s = idx as f64 * self.step;
            let w = if const_p {
                let d_rel = self.signed_diff(s0, s);
                let dist_to_seg = if (ds >= 0.0 && (0.0..=ds).contains(&d_rel)) || (ds < 0.0 && (ds..=0.0).contains(&d_rel)) {
                    0.0
                } else {
                    d_rel.abs().min(self.signed_diff(s1, s).abs())
                };
                p0 * smoothstep_falloff(dist_to_seg, self.radius)
            } else {
                (0..=sub_steps).map(|k| {
                    let u = k as f64 / sub_steps as f64;
                    (p0 + (p1 - p0) * u) * smoothstep_falloff(self.signed_diff(s0 + ds * u, s).abs(), self.radius)
                }).fold(0.0, f64::max)
            };
            if w > self.values[idx] {
                self.values[idx] = w;
                if w > 1e-9 {
                    self.touched_lo = self.touched_lo.min(idx);
                    self.touched_hi = self.touched_hi.max(idx);
                }
            }
        }
    }

    pub fn weight_at(&self, s: f64) -> f64 {
        if self.is_empty() { return 0.0; }
        let n = self.values.len();
        let (pos, i0, i1) = if self.closed {
            let pos = s.rem_euclid(self.total_len) / self.step;
            let i0 = (pos.floor() as usize) % n;
            (pos - pos.floor(), i0, (i0 + 1) % n)
        } else {
            let pos = (s.clamp(0.0, self.total_len) / self.step).clamp(0.0, (n - 1) as f64);
            let i0 = (pos.floor() as usize).min(n - 1);
            (pos - i0 as f64, i0, (i0 + 1).min(n - 1))
        };
        self.values[i0] + (self.values[i1] - self.values[i0]) * pos
    }

    pub fn affected_spans(&self) -> Vec<(f64, f64)> {
        if self.is_empty() { return Vec::new(); }
        let n = self.values.len();
        let mut spans = Vec::new();
        let mut i = self.touched_lo;
        while i <= self.touched_hi {
            if self.values[i] <= 1e-7 { i += 1; continue; }
            let start_i = i;
            while i <= self.touched_hi && self.values[i] > 1e-7 { i += 1; }
            let lo = if start_i == 0 && !self.closed { 0.0 } else { (start_i as f64 - 1.0).max(0.0) * self.step };
            let hi = if i >= n && !self.closed { self.total_len } else { (i as f64 * self.step).min(self.total_len) };
            spans.push((lo, hi));
        }
        spans
    }

    pub fn wrapped_spans(&self) -> Vec<(f64, f64)> {
        let mut spans = self.affected_spans();
        if self.closed && spans.len() >= 2 && spans[0].0 <= 1e-6 && spans.last().unwrap().1 >= self.total_len - 1e-6 {
            let first = spans.remove(0);
            let last = spans.pop().unwrap();
            spans.push((last.0, self.total_len + first.1));
        }
        spans
    }
}

fn dedup_polyline(raw: &[[f64; 2]]) -> Vec<[f64; 2]> {
    if raw.len() <= 2 { return raw.to_vec(); }
    let mut out = Vec::with_capacity(raw.len());
    out.push(raw[0]);
    for &p in &raw[1..raw.len() - 1] {
        if distance(*out.last().unwrap(), p) > 1e-5 { out.push(p); }
    }
    let last = *raw.last().unwrap();
    if out.len() > 1 && distance(*out.last().unwrap(), last) <= 1e-5 { *out.last_mut().unwrap() = last; } else { out.push(last); }
    out
}

fn fit_polyline_inner(pts: &[[f64; 2]], tangents: [Option<[f64; 2]>; 2], tol: f64, depth: u32, out: &mut Vec<Segment>) {
    let n = pts.len();
    if n < 2 { return; }
    if n == 2 {
        let (a, b) = (pts[0], pts[1]);
        if tangents == [None, None] {
            out.push(Segment { from: a, control: [a, b], to: b });
        } else {
            let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
            out.push(cubic_seg(Fit::closest(&[a, mid, b], tangents).cubic));
        }
        return;
    }
    let fit = Fit::closest(pts, tangents);
    if fit.error <= tol || n <= 3 || depth >= 12 {
        out.push(cubic_seg(fit.cubic));
        return;
    }
    let u = project(&fit.cubic, pts, &chord_parameters(pts));
    let margin = (n / 4).max(1);
    let split = (margin..n - margin).max_by(|&a, &b| distance(pts[a], bezier(&fit.cubic, u[a])).total_cmp(&distance(pts[b], bezier(&fit.cubic, u[b])))).unwrap();
    let d_prev = unit(sub(pts[split], pts[split - 1]));
    let d_next = unit(sub(pts[split + 1], pts[split]));
    let t_mid = (!corner(dot(d_prev, d_next))).then(|| unit(add(d_prev, d_next))).filter(|v| dot(*v, *v) > 0.25);
    fit_polyline_inner(&pts[..=split], [tangents[0], t_mid], tol, depth + 1, out);
    fit_polyline_inner(&pts[split..], [t_mid, tangents[1]], tol, depth + 1, out);
}

pub(crate) fn fit_polyline_cubics(raw_pts: &[[f64; 2]], tangents: [Option<[f64; 2]>; 2], tol: f64, detect_corners: bool) -> Vec<Segment> {
    let pts = dedup_polyline(raw_pts);
    if pts.len() < 2 { return Vec::new(); }
    let mut splits = vec![0usize];
    if detect_corners && pts.len() >= 5 {
        let stride = 2;
        let turn_at = |k: usize| {
            let (b, f) = (unit(sub(pts[k], pts[k - stride])), unit(sub(pts[k + stride], pts[k])));
            (dot(b, b) > 0.5 && dot(f, f) > 0.5).then(|| dot(b, f))
        };
        let mut i = stride;
        while i + stride < pts.len() {
            if turn_at(i).is_some_and(corner) {
                let best_k = (i.saturating_sub(1)..=(i + 1).min(pts.len() - 1 - stride))
                    .min_by(|&a, &b| turn_at(a).unwrap_or(1.0).total_cmp(&turn_at(b).unwrap_or(1.0)))
                    .unwrap();
                if best_k > *splits.last().unwrap() + 1 {
                    splits.push(best_k);
                    i = best_k + stride;
                    continue;
                }
            }
            i += 1;
        }
    }
    splits.push(pts.len() - 1);
    let mut out = Vec::new();
    for (idx, pair) in splits.windows(2).enumerate() {
        let t0 = (idx == 0).then_some(tangents[0]).flatten();
        let t1 = (idx + 2 == splits.len()).then_some(tangents[1]).flatten();
        fit_polyline_inner(&pts[pair[0]..=pair[1]], [t0, t1], tol, 0, &mut out);
    }
    out
}

#[derive(Clone, Copy)]
enum OutSeg {
    Orig(Origin),
    Fitted { seg: Segment, s_a: f64, span_len: f64, u0: f64, u1: f64 },
}

fn push_orig_arc(curve: &SubpathCurve, s_from: f64, s_to: f64, out: &mut Vec<OutSeg>) {
    let eps = 1e-6;
    let len = if curve.closed { (s_to - s_from).rem_euclid(curve.total_len) } else { s_to - s_from };
    if len <= 1e-5 { return; }
    let n = curve.segments.len();
    let (seg_a, t_a) = curve.seg_t_of(s_from);
    let (seg_b, t_b) = curve.seg_t_of(s_to);
    let push = |out: &mut Vec<OutSeg>, seg: usize, from: f64, to: f64| {
        out.push(OutSeg::Orig(Origin { segment: curve.seg_base + seg as u32, from, to }));
    };
    if seg_a == seg_b && (!curve.closed || (t_a < t_b - eps && len < curve.total_len * 0.99)) {
        if t_a < t_b - eps { push(out, seg_a, t_a, t_b); }
        return;
    }
    if t_a < 1.0 - eps { push(out, seg_a, t_a, 1.0); }
    let mut cur = (seg_a + 1) % n;
    while cur != seg_b {
        push(out, cur, 0.0, 1.0);
        cur = (cur + 1) % n;
    }
    if t_b > eps { push(out, seg_b, 0.0, t_b); }
}

pub(crate) struct ReplacementSpan {
    pub s_a: f64,
    pub span_len: f64,
    pub pts: Vec<[f64; 2]>,
    pub start_free: bool,
    pub end_free: bool,
    pub tangents: SpliceTangents,
    pub detect_corners: bool,
}

fn push_fitted_segs(span: &ReplacementSpan, t_left: Option<[f64; 2]>, t_right: Option<[f64; 2]>, tol: f64, out: &mut Vec<OutSeg>) {
    let fitted = fit_polyline_cubics(&span.pts, [t_left, t_right], tol, span.detect_corners);
    if fitted.is_empty() { return; }
    let lens: Vec<f64> = fitted.iter().map(|&s| seg_arc_len_to(s, 1.0)).collect();
    let total_fit: f64 = lens.iter().sum::<f64>().max(1e-9);
    let mut cum = 0.0;
    for (seg, len) in fitted.into_iter().zip(lens) {
        let u0 = cum / total_fit;
        cum += len;
        out.push(OutSeg::Fitted { seg, s_a: span.s_a, span_len: span.span_len, u0, u1: (cum / total_fit).min(1.0) });
    }
}

fn boundary_tangent(outside_dir: Option<[f64; 2]>, trace_dir: [f64; 2], at_s: f64, free_end: bool, mode: SpliceTangents, curve: &SubpathCurve) -> Option<[f64; 2]> {
    let dir = (!free_end).then_some(outside_dir).flatten().filter(|d| dot(*d, *d) > 0.25)?;
    match mode {
        SpliceTangents::KeepOutsideSmooth => (!curve.is_anchor_corner(at_s)).then_some(dir),
        SpliceTangents::FollowTraceIfSmooth => (dot(trace_dir, trace_dir) > 0.25 && !corner(dot(dir, trace_dir))).then_some(dir),
    }
}

fn remap_profiles_after_splice(orig: &PathItem, curve: &SubpathCurve, emitted: &[OutSeg]) -> Option<Arc<Style>> {
    let old_count = curve.segment_count() as u32;
    let delta = emitted.len() as i64 - old_count as i64;
    let (sub_lo, sub_hi) = (curve.seg_base, curve.seg_base + old_count);
    orig.restyled_profiles((orig.geometry.segment_count() as i64 + delta).max(0) as usize, |prof| {
        let mut knots: Vec<WidthKnot> = Vec::with_capacity(prof.knots().len() + 16);
        let start_k = prof.knots().partition_point(|k| k.segment() < sub_lo);
        knots.extend_from_slice(&prof.knots()[..start_k]);
        let mut push = |k: WidthKnot| {
            if knots.last().is_none_or(|last| last.segment() < k.segment() || (last.segment() == k.segment() && k.t() - last.t() > 1e-6)) {
                knots.push(k);
            }
        };
        let m = emitted.len();
        for (j, &out_seg) in emitted.iter().enumerate() {
            let new_seg = sub_lo + j as u32;
            match out_seg {
                OutSeg::Orig(origin) => {
                    let prev_fit = j > 0 && matches!(emitted[j - 1], OutSeg::Fitted { .. });
                    let next_fit = j + 1 < m && matches!(emitted[j + 1], OutSeg::Fitted { .. });
                    remap_origin_knots(prof, origin, new_seg, prev_fit || next_fit || j == 0 || j + 1 == m, &mut push);
                }
                OutSeg::Fitted { s_a, span_len, u0, u1, .. } => {
                    let eval_u = |u: f64| {
                        let (os, ot) = curve.seg_t_of(s_a + u * span_len);
                        prof.at(sub_lo + os as u32, ot)
                    };
                    let [l0, r0] = eval_u(u0);
                    push(WidthKnot::new(new_seg, 0.0, l0, r0));
                    if span_len > 1e-6 {
                        let du = (u1 - u0).max(1e-9);
                        let (s0, s1) = (s_a + u0 * span_len, s_a + u1 * span_len);
                        let mut mapped = Vec::new();
                        curve.for_each_seg_in_arc(s0, s1 - s0, |local_seg| {
                            for k in prof.segment_knots(sub_lo + local_seg as u32) {
                                let ks = curve.s_of(local_seg, k.t());
                                let rel = if curve.closed { (ks - s_a).rem_euclid(curve.total_len) } else { ks - s_a };
                                if (0.0..=span_len).contains(&rel) {
                                    let uk = rel / span_len;
                                    if uk > u0 + 1e-6 && uk < u1 - 1e-6 {
                                        mapped.push(((uk - u0) / du, k.left(), k.right()));
                                    }
                                }
                            }
                        });
                        mapped.sort_by(|a, b| a.0.total_cmp(&b.0));
                        for (t, l, r) in mapped { push(WidthKnot::new(new_seg, t, l, r)); }
                    }
                    let [l1, r1] = eval_u(u1);
                    push(WidthKnot::new(new_seg, 1.0, l1, r1));
                }
            }
        }
        let end_k = prof.knots().partition_point(|k| k.segment() < sub_hi);
        for &k in &prof.knots()[end_k..] {
            push(WidthKnot::new((k.segment() as i64 + delta).max(0) as u32, k.t(), k.left(), k.right()));
        }
        WidthProfile::new(knots).ok()
    }, |ip| {
        let mut stops = ip.stops()[..ip.stops().partition_point(|s| s.segment < sub_lo)].to_vec();
        if sub_lo > 0 && stops.last().is_none_or(|s| (s.segment, s.t) != (sub_lo - 1, 1.0)) { stops.push(InkStop { segment: sub_lo - 1, t: 1.0, ..ip.at(sub_lo - 1, 1.0) }); }
        let (m, n, mut i) = (emitted.len(), curve.segments.len(), 0usize);
        while i < m {
            let i0 = i;
            if matches!(emitted[i], OutSeg::Orig(_)) {
                let mut run = Vec::new();
                while let Some(OutSeg::Orig(o)) = emitted.get(i).copied() { run.push(o); i += 1; }
                carry_ink(ip, &run, sub_lo + i0 as u32, None, &mut stops);
            } else if let OutSeg::Fitted { s_a, span_len, .. } = emitted[i] {
                let mut new_segs = Vec::new();
                while let Some(OutSeg::Fitted { seg, s_a: sa, span_len: sl, .. }) = emitted.get(i).copied() && sa == s_a && sl == span_len { new_segs.push(seg); i += 1; }
                let prev = if i0 > 0 { Some(emitted[i0 - 1]) } else if curve.closed && i < m { Some(emitted[m - 1]) } else { None };
                let next = if i < m { Some(emitted[i]) } else if curve.closed && i0 > 0 { Some(emitted[0]) } else { None };
                let (seg_a, t_a) = if let Some(OutSeg::Orig(o)) = prev { ((o.segment - sub_lo) as usize, o.to) } else { curve.seg_t_of(s_a) };
                let (seg_b, t_b) = if let Some(OutSeg::Orig(o)) = next { ((o.segment - sub_lo) as usize, o.from) } else { curve.seg_t_of(s_a + span_len) };
                let mut pieces = Vec::new();
                if span_len <= 0.0 { pieces.push((seg_a, t_a, t_a)); }
                else if seg_a == seg_b && t_a < t_b && (!curve.closed || span_len < curve.total_len - 1e-4) { pieces.push((seg_a, t_a, t_b)); }
                else {
                    if t_a < 1.0 { pieces.push((seg_a, t_a, 1.0)); }
                    let mut cur = (seg_a + 1) % n;
                    while cur != seg_b { pieces.push((cur, 0.0, 1.0)); cur = (cur + 1) % n; }
                    if t_b > 0.0 { pieces.push((seg_b, 0.0, t_b)); }
                    if pieces.is_empty() { pieces.push((seg_a, t_a, t_a)); }
                }
                let (old_src, old_segs): (Vec<_>, Vec<_>) = pieces.into_iter().map(|(l, a, b)| (Origin { segment: sub_lo + l as u32, from: a, to: b }, portion(curve.segments[l], a, b))).unzip();
                carry_ink(ip, &old_src, sub_lo + i0 as u32, Some((&old_segs, &new_segs)), &mut stops);
            }
        }
        if (sub_hi as usize) < orig.geometry.segment_count() {
            let rest = &ip.stops()[ip.stops().partition_point(|s| s.segment < sub_hi)..];
            if rest.first().is_none_or(|s| (s.segment, s.t) != (sub_hi, 0.0)) { stops.push(InkStop { segment: (sub_hi as i64 + delta).max(0) as u32, t: 0.0, ..ip.at(sub_hi, 0.0) }); }
            stops.extend(rest.iter().map(|s| InkStop { segment: (s.segment as i64 + delta).max(0) as u32, ..*s }));
        }
        stops
    }).ok()
}

pub(crate) fn splice_subpath_spans(orig: &PathItem, curve: &SubpathCurve, spans: &[ReplacementSpan], screen_scale: f64) -> Option<PathItem> {
    if spans.is_empty() { return None; }
    let tol = SHAPE_TOL_SCREEN_PX / screen_scale.max(1e-3);
    let mut emitted: Vec<OutSeg> = Vec::with_capacity(curve.segments.len() + 8);

    if curve.closed && spans.len() == 1 && spans[0].span_len >= curve.total_len - 1e-4 {
        let pts = dedup_polyline(&spans[0].pts);
        if pts.len() < 3 { return None; }
        let (d_prev, d_next) = (unit(sub(pts[0], pts[pts.len() - 2])), unit(sub(pts[1], pts[0])));
        let t_seam = (!corner(dot(d_prev, d_next))).then(|| unit(add(d_prev, d_next))).filter(|v| dot(*v, *v) > 0.25);
        push_fitted_segs(&spans[0], t_seam, t_seam, tol, &mut emitted);
    } else {
        let n_spans = spans.len();
        for idx in 0..n_spans {
            let span = &spans[idx];
            let span_start = curve.normalize_s(span.s_a);
            let span_end = curve.normalize_s(span.s_a + span.span_len);
            let prev_end = if idx > 0 {
                curve.normalize_s(spans[idx - 1].s_a + spans[idx - 1].span_len)
            } else if curve.closed {
                curve.normalize_s(spans[n_spans - 1].s_a + spans[n_spans - 1].span_len)
            } else {
                0.0
            };
            let next_start = if idx + 1 < n_spans {
                curve.normalize_s(spans[idx + 1].s_a)
            } else if curve.closed {
                curve.normalize_s(spans[0].s_a)
            } else {
                curve.total_len
            };
            let before_len = emitted.len();
            if !span.start_free { push_orig_arc(curve, prev_end, span_start, &mut emitted); }
            let arriving = (emitted.len() > before_len).then(|| curve.tangent_at_s(span_start, false));
            let after_arc = if curve.closed { (next_start - span_end).rem_euclid(curve.total_len) } else { next_start - span_end };
            let leaving = (!span.end_free && after_arc > 1e-5).then(|| curve.tangent_at_s(span_end, true));
            let trace_start = if span.pts.len() >= 2 { unit(sub(span.pts[1], span.pts[0])) } else { [0.0; 2] };
            let trace_end = if span.pts.len() >= 2 { unit(sub(span.pts[span.pts.len() - 1], span.pts[span.pts.len() - 2])) } else { [0.0; 2] };
            let t_left = boundary_tangent(arriving, trace_start, span_start, span.start_free, span.tangents, curve);
            let t_right = boundary_tangent(leaving, trace_end, span_end, span.end_free, span.tangents, curve);
            push_fitted_segs(span, t_left, t_right, tol, &mut emitted);
        }
        if !curve.closed && let Some(last) = spans.last().filter(|s| !s.end_free) {
            push_orig_arc(curve, curve.normalize_s(last.s_a + last.span_len), curve.total_len, &mut emitted);
        }
    }
    if emitted.is_empty() { return None; }

    let orig_sub = &orig.geometry.subpaths()[curve.subpath_index];
    let local_segs: Vec<Segment> = emitted.iter().map(|&out_seg| match out_seg {
        OutSeg::Orig(o) => portion(orig_sub.segment((o.segment - curve.seg_base) as usize), o.from, o.to),
        OutSeg::Fitted { seg, .. } => seg.map(|p| curve.inv_plane.map(p)),
    }).collect();
    let m = local_segs.len();
    let next_sub = build_subpath(&local_segs, curve.closed, |k, into, out| {
        if !curve.closed && (k == 0 || k == m) { return AnchorKind::CORNER; }
        let prev_i = if k == 0 { m - 1 } else { k - 1 };
        if let (OutSeg::Orig(p), OutSeg::Orig(n)) = (emitted[prev_i], emitted[k])
            && p.to >= 1.0 - 1e-6 && n.from <= 1e-6
        {
            let a = (n.segment - curve.seg_base) as usize;
            if a < curve.anchor_kinds.len() { return curve.anchor_kinds[a]; }
        }
        let (ui, uo) = (unit(into), unit(out));
        if dot(ui, ui) > 0.25 && dot(uo, uo) > 0.25 && dot(ui, uo) < -0.995 { AnchorKind::SMOOTH } else { AnchorKind::CORNER }
    });
    let mut subpaths = orig.geometry.subpaths().to_vec();
    subpaths[curve.subpath_index] = next_sub;
    let next_geo = PathGeometry::new(subpaths).ok()?;
    Some(PathItem { style: remap_profiles_after_splice(orig, curve, &emitted)?, ..orig.with_geometry(Arc::new(next_geo)) })
}

fn quadratic_fit_at_zero(samples: &[(f64, [f64; 2])]) -> Option<[f64; 2]> {
    if samples.len() < 3 { return None; }
    let (mut s, mut bx, mut by) = ([0.0; 5], [0.0; 3], [0.0; 3]);
    for &(u, p) in samples {
        let mut uk = (1.0 - u * u).max(1e-6);
        for k in 0..5 {
            s[k] += uk;
            if k < 3 { bx[k] += uk * p[0]; by[k] += uk * p[1]; }
            uk *= u;
        }
    }
    let m = [[s[0], s[1], s[2]], [s[1], s[2], s[3]], [s[2], s[3], s[4]]];
    Some([solve(m, bx)?[0], solve(m, by)?[0]])
}

pub fn apply_smooth(orig: &PathItem, curve: &SubpathCurve, weights: &ArcWeights, screen_scale: f64) -> Option<PathItem> {
    if weights.is_empty() { return None; }
    let raw_spans = weights.wrapped_spans();
    if raw_spans.is_empty() { return None; }
    let radius = weights.radius.max(1.0);
    let step = (radius / 8.0).clamp(0.75, 2.5);
    let line_w = orig.style.strokes().last().map_or(1.0, |s| (s.width * curve.plane.max_scale()).max(1.0));

    let mut pinned = Vec::new();
    for &(lo, hi) in &raw_spans {
        curve.detect_smooth_corners(lo - radius, hi + radius, radius, line_w, &mut pinned);
    }
    if !curve.closed {
        pinned.push(0.0);
        pinned.push(curve.total_len);
    }
    pinned.sort_by(f64::total_cmp);
    pinned.dedup_by(|a, b| (*a - *b).abs() <= 1e-4);

    let is_pinned = |s: f64| {
        let idx = pinned.partition_point(|&c| c < s);
        (idx < pinned.len() && (pinned[idx] - s).abs() <= 1e-3)
            || (idx > 0 && (s - pinned[idx - 1]).abs() <= 1e-3)
    };
    let clamp_bounds = |s: f64| {
        let mut w_lo = if curve.closed { s - radius } else { (s - radius).max(0.0) };
        let mut w_hi = if curve.closed { s + radius } else { (s + radius).min(curve.total_len) };
        let idx = pinned.partition_point(|&c| c < s);
        if idx < pinned.len() && (pinned[idx] - s).abs() <= 1e-9 { return (s, s); }
        if idx > 0 { w_lo = w_lo.max(pinned[idx - 1]); }
        if idx < pinned.len() { w_hi = w_hi.min(pinned[idx]); }
        (w_lo, w_hi)
    };

    let mut sub_spans = Vec::new();
    let mut cuts = Vec::new();
    for (lo, hi) in raw_spans {
        cuts.clear();
        cuts.push(lo);
        let start = pinned.partition_point(|&c| c <= lo + 1e-4);
        let end = pinned.partition_point(|&c| c < hi - 1e-4);
        cuts.extend_from_slice(&pinned[start..end]);
        cuts.push(hi);
        cuts.dedup_by(|a, b| (*a - *b).abs() <= 1e-4);
        for pair in cuts.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if b - a <= 1e-3 { continue; }
            sub_spans.push((a, b, is_pinned(a), is_pinned(b)));
        }
    }
    if sub_spans.is_empty() { return None; }

    let mut replacements = Vec::with_capacity(sub_spans.len());
    let mut win_buf = Vec::with_capacity(49);
    for (a, b, pin_a, pin_b) in sub_spans {
        let span_len = b - a;
        let count = ((span_len / step).ceil() as usize).clamp(4, 1024);
        let h = span_len / count as f64;
        let pad_l = if pin_a { 0 } else { (radius / h).ceil() as usize };
        let pad_r = if pin_b { 0 } else { (radius / h).ceil() as usize };
        let grid_start = a - pad_l as f64 * h;
        let grid_len = count + pad_l + pad_r + 1;
        let grid: Vec<[f64; 2]> = (0..grid_len).map(|j| curve.point_at_s(grid_start + j as f64 * h)).collect();
        let mut pts = Vec::with_capacity(count + 1);
        let pin_fade = radius.min(span_len * 0.45).max(1e-3);
        let mut max_move = 0.0f64;

        for i in 0..=count {
            let s = a + i as f64 * h;
            let orig_p = grid[pad_l + i];
            if (i == 0 && pin_a) || (i == count && pin_b) { pts.push(orig_p); continue; }
            let mut w = weights.weight_at(s);
            if pin_a && s - a < pin_fade { w *= smoothstep_falloff(pin_fade - (s - a), pin_fade); }
            if pin_b && b - s < pin_fade { w *= smoothstep_falloff(pin_fade - (b - s), pin_fade); }
            if w <= 1e-6 { pts.push(orig_p); continue; }
            let (w_lo, w_hi) = clamp_bounds(s);
            let w_span = w_hi - w_lo;
            if w_span <= 1e-4 { pts.push(orig_p); continue; }
            win_buf.clear();
            let j_lo = ((w_lo - grid_start) / h).ceil().max(0.0) as usize;
            let j_hi = ((w_hi - grid_start) / h).floor().min((grid_len - 1) as f64) as usize;
            if j_hi >= j_lo + 3 {
                let stride = ((j_hi - j_lo) / 48).max(1);
                let mut j = j_lo;
                while j <= j_hi {
                    win_buf.push((((grid_start + j as f64 * h) - s) / radius, grid[j]));
                    j += stride;
                }
                if j - stride < j_hi {
                    win_buf.push((((grid_start + j_hi as f64 * h) - s) / radius, grid[j_hi]));
                }
            } else {
                for k in 0..=4 {
                    let sk = w_lo + w_span * (k as f64 * 0.25);
                    win_buf.push(((sk - s) / radius, curve.point_at_s(sk)));
                }
            }
            let target = quadratic_fit_at_zero(&win_buf).unwrap_or(orig_p);
            let next_p = [orig_p[0] + (target[0] - orig_p[0]) * w, orig_p[1] + (target[1] - orig_p[1]) * w];
            max_move = max_move.max(distance(orig_p, next_p));
            pts.push(next_p);
        }
        if max_move > 1e-4 {
            replacements.push(ReplacementSpan {
                s_a: a, span_len, pts, start_free: false, end_free: false,
                tangents: SpliceTangents::KeepOutsideSmooth, detect_corners: false,
            });
        }
    }
    splice_subpath_spans(orig, curve, &replacements, screen_scale)
}

pub fn apply_pinch(
    orig: &PathItem,
    curve: &SubpathCurve,
    grab_s: f64,
    grabbed_tip: Option<GrabbedTip>,
    delta: [f64; 2],
    radius: f64,
    screen_scale: f64,
) -> Option<PathItem> {
    if delta[0].hypot(delta[1]) <= 1e-4 { return None; }
    let radius = radius.max(1.0);
    let l = curve.total_len;
    let (s_a, span_len, start_free, end_free) = if curve.closed {
        let (s_a, len) = curve.window_span(grab_s, radius);
        (s_a, len, false, false)
    } else {
        match grabbed_tip {
            Some(GrabbedTip::Start) => (0.0, radius.min(l), true, false),
            Some(GrabbedTip::End) => { let lo = (l - radius).max(0.0); (lo, l - lo, false, true) }
            None => { let (lo, len) = curve.window_span(grab_s, radius); (lo, len, false, false) }
        }
    };
    if span_len <= 1e-4 { return None; }

    let step = (radius / 12.0).clamp(0.75, 2.5);
    let count = ((span_len / step).ceil() as usize).clamp(6, 512);
    let s_hi = s_a + span_len;
    let mut pts: Vec<[f64; 2]> = (0..=count).map(|i| {
        let s = s_a + span_len * (i as f64 / count as f64);
        let orig_p = curve.point_at_s(s);
        let mut w = smoothstep_falloff(curve.arc_dist(grab_s, s), radius);
        if !curve.closed {
            if !start_free && s_a <= 1e-5 && grab_s > 1e-5 && s < grab_s { w *= smoothstep_falloff(grab_s - s, grab_s); }
            if !end_free && s_hi >= l - 1e-5 && l - grab_s > 1e-5 && s > grab_s { w *= smoothstep_falloff(s - grab_s, l - grab_s); }
            if i == 0 { w = f64::from(u8::from(start_free)); }
            if i == count { w = f64::from(u8::from(end_free)); }
        }
        [orig_p[0] + delta[0] * w, orig_p[1] + delta[1] * w]
    }).collect();
    if curve.closed && span_len >= l - 1e-4 && let Some(&first) = pts.first() { *pts.last_mut().unwrap() = first; }

    splice_subpath_spans(orig, curve, &[ReplacementSpan {
        s_a, span_len, pts, start_free, end_free, tangents: SpliceTangents::KeepOutsideSmooth, detect_corners: false,
    }], screen_scale)
}

pub fn redraw_span(curve: &SubpathCurve, start_s: f64, end: RedrawEnd) -> Option<RedrawSpan> {
    let l = curve.total_len;
    if l <= 1e-6 { return None; }
    match end {
        RedrawEnd::FreeTip(tip) => (!curve.closed).then(|| {
            let s = start_s.clamp(0.0, l);
            match tip {
                GrabbedTip::End => RedrawSpan { s_a: s, span_len: (l - s).max(0.0), reversed: false, start_free: false, end_free: true },
                GrabbedTip::Start => RedrawSpan { s_a: 0.0, span_len: s.max(0.0), reversed: true, start_free: true, end_free: false },
            }
        }),
        RedrawEnd::Join { end_s } if !curve.closed => {
            let (s0, s1) = (start_s.clamp(0.0, l), end_s.clamp(0.0, l));
            let diff = (s1 - s0).abs();
            (diff > 1e-3).then(|| RedrawSpan { s_a: s0.min(s1), span_len: diff, reversed: s1 < s0, start_free: false, end_free: false })
        }
        RedrawEnd::Join { end_s } => {
            let (s0, s1) = (start_s.rem_euclid(l), end_s.rem_euclid(l));
            let (fwd, bwd) = ((s1 - s0).rem_euclid(l), (s0 - s1).rem_euclid(l));
            let span = if fwd < bwd {
                RedrawSpan { s_a: s0, span_len: fwd, reversed: false, start_free: false, end_free: false }
            } else {
                RedrawSpan { s_a: s1, span_len: bwd, reversed: true, start_free: false, end_free: false }
            };
            (fwd > 1e-3 && bwd > 1e-3 && (fwd - bwd).abs() > (l * 1e-3).max(1.0)).then_some(span)
        }
    }
}

pub fn apply_redraw(orig: &PathItem, curve: &SubpathCurve, start_s: f64, end: RedrawEnd, trace: &[[f64; 2]], screen_scale: f64) -> Option<PathItem> {
    if trace.len() < 2 { return None; }
    let span = redraw_span(curve, start_s, end)?;
    let mut pts = trace.to_vec();
    pts[0] = curve.point_at_s(start_s);
    if let RedrawEnd::Join { end_s } = end { *pts.last_mut().unwrap() = curve.point_at_s(end_s); }
    if span.reversed { pts.reverse(); }
    splice_subpath_spans(orig, curve, &[ReplacementSpan {
        s_a: span.s_a, span_len: span.span_len, pts, start_free: span.start_free, end_free: span.end_free,
        tangents: SpliceTangents::FollowTraceIfSmooth, detect_corners: true,
    }], screen_scale)
}

fn eval_existing(profile: Option<&WidthProfile>, seg: u32, t: f64) -> [f64; 2] {
    profile.map_or([1.0, 1.0], |p| p.at(seg, t))
}

fn refine_segment_knots(
    seg: u32,
    a: (f64, [f64; 2]),
    b: (f64, [f64; 2]),
    tol_factor: f64,
    depth: u32,
    eval: &impl Fn(f64) -> [f64; 2],
    out: &mut Vec<WidthKnot>,
) {
    let ((t0, f0), (t1, f1)) = (a, b);
    if depth >= 12 || (t1 - t0) <= 1e-4 {
        out.push(WidthKnot::new(seg, t1, f1[0], f1[1]));
        return;
    }
    let worst_err = [0.25, 0.5, 0.75].into_iter().map(|frac| {
        let target = eval(t0 + (t1 - t0) * frac);
        (target[0] - (f0[0] + (f1[0] - f0[0]) * frac)).abs().max((target[1] - (f0[1] + (f1[1] - f0[1]) * frac)).abs())
    }).fold(0.0, f64::max);
    if worst_err <= tol_factor {
        out.push(WidthKnot::new(seg, t1, f1[0], f1[1]));
        return;
    }
    let tm = (t0 + t1) * 0.5;
    let fm = eval(tm);
    refine_segment_knots(seg, a, (tm, fm), tol_factor, depth + 1, eval, out);
    refine_segment_knots(seg, (tm, fm), b, tol_factor, depth + 1, eval, out);
}

pub fn apply_width_weights(path: &PathItem, curve: &SubpathCurve, weights: &ArcWeights, thicken: bool, screen_scale: f64) -> Option<PathItem> {
    if weights.is_empty() { return None; }
    let top_stroke_idx = path.style.entries.iter().rposition(|e| matches!(e, PaintEntry::Stroke(_)))?;
    let PaintEntry::Stroke(stroke) = &path.style.entries[top_stroke_idx] else { return None };
    if stroke.width <= 0.0 { return None; }
    let spans = weights.affected_spans();
    if spans.is_empty() { return None; }

    let sign = if thicken { 1.0 } else { -1.0 };
    let existing = stroke.profile.as_deref();
    let n = curve.segment_count();
    let (sub_lo, sub_hi) = (curve.seg_base, curve.seg_base + n as u32);
    let tol_factor = WIDTH_TOL_SCREEN_PX / (stroke.width * 0.5 * screen_scale.max(1e-3)).max(1e-4);

    let mut boundaries: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for &(s_lo, s_hi) in &spans {
        for bs in [s_lo, s_hi] {
            let (seg, t) = curve.seg_t_of(bs);
            boundaries.entry(seg).or_default().push(t);
        }
        let r_lo = curve.seg_start_s.partition_point(|&v| v < s_lo - 1e-6).saturating_sub(1).min(n - 1);
        let r_hi = curve.seg_start_s.partition_point(|&v| v <= s_hi + 1e-6).saturating_sub(1).min(n - 1);
        if let Some(last) = ranges.last_mut() && r_lo <= last.1 + 1 {
            last.1 = last.1.max(r_hi);
        } else {
            ranges.push((r_lo, r_hi));
        }
    }

    let mut knots: Vec<WidthKnot> = Vec::with_capacity(existing.map_or(32, |p| p.knots().len() + 32));
    let push_knot = |knots: &mut Vec<WidthKnot>, k: WidthKnot| {
        if let Some(last) = knots.last_mut() && last.segment() == k.segment() && (last.t() - k.t()).abs() <= 1e-6 {
            *last = k;
        } else {
            knots.push(k);
        }
    };
    let extend_existing = |knots: &mut Vec<WidthKnot>, from_seg: u32, to_seg: u32| {
        let Some(prof) = existing else { return };
        if from_seg >= to_seg { return; }
        let all = prof.knots();
        let a = all.partition_point(|k| k.segment() < from_seg);
        let b = if to_seg == u32::MAX { all.len() } else { all.partition_point(|k| k.segment() < to_seg) };
        if a < b {
            push_knot(knots, all[a]);
            knots.extend_from_slice(&all[a + 1..b]);
        }
    };

    extend_existing(&mut knots, 0, sub_lo);
    if sub_lo > 0 {
        let [l, r] = eval_existing(existing, sub_lo - 1, 1.0);
        push_knot(&mut knots, WidthKnot::new(sub_lo - 1, 1.0, l, r));
    }

    let mut cursor_local = 0usize;
    let mut refined = Vec::new();
    let mut stops = Vec::new();
    for (r_lo, r_hi) in ranges {
        if existing.is_some() {
            extend_existing(&mut knots, sub_lo + cursor_local as u32, sub_lo + r_lo as u32);
        } else {
            if cursor_local > 0 { push_knot(&mut knots, WidthKnot::new(sub_lo + cursor_local as u32, 0.0, 1.0, 1.0)); }
            if r_lo > cursor_local { push_knot(&mut knots, WidthKnot::new(sub_lo + (r_lo - 1) as u32, 1.0, 1.0, 1.0)); }
        }
        for local_seg in r_lo..=r_hi {
            let seg = sub_lo + local_seg as u32;
            let eval = |t: f64| {
                let [l0, r0] = eval_existing(existing, seg, t);
                let mul = WIDTH_FACTOR_BASE.powf(sign * weights.weight_at(curve.s_of(local_seg, t)));
                [l0 * mul, r0 * mul]
            };
            stops.clear();
            stops.extend([0.0, 1.0]);
            if let Some(prof) = existing { stops.extend(prof.segment_knots(seg).iter().map(WidthKnot::t)); }
            if let Some(bs) = boundaries.get(&local_seg) { stops.extend(bs.iter().copied()); }
            stops.sort_by(f64::total_cmp);
            stops.dedup_by(|a, b| (*a - *b).abs() <= 1e-5);
            let f_start = eval(stops[0]);
            push_knot(&mut knots, WidthKnot::new(seg, stops[0], f_start[0], f_start[1]));
            for pair in stops.windows(2) {
                refined.clear();
                refine_segment_knots(seg, (pair[0], eval(pair[0])), (pair[1], eval(pair[1])), tol_factor, 0, &eval, &mut refined);
                for k in refined.drain(..) { push_knot(&mut knots, k); }
            }
        }
        cursor_local = r_hi + 1;
    }

    if existing.is_some() {
        extend_existing(&mut knots, sub_lo + cursor_local as u32, sub_hi);
    } else if cursor_local < n && cursor_local > 0 {
        push_knot(&mut knots, WidthKnot::new(sub_lo + cursor_local as u32, 0.0, 1.0, 1.0));
    }
    if sub_hi < curve.total_segments {
        let [l, r] = eval_existing(existing, sub_hi, 0.0);
        push_knot(&mut knots, WidthKnot::new(sub_hi, 0.0, l, r));
        extend_existing(&mut knots, sub_hi, u32::MAX);
    }

    let next_profile = WidthProfile::new(knots).ok()?;
    if existing.is_some_and(|old| *old == next_profile) { return None; }
    let mut entries = path.style.entries.to_vec();
    entries[top_stroke_idx] = PaintEntry::Stroke(Stroke { profile: Some(Arc::new(next_profile)), ..stroke.clone() });
    Some(PathItem { style: Arc::new(Style::new(entries)), ..path.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::authored::vector::{Anchor, ItemId, Paint, PathGeometry};
    use layer_core::color::RgbColor;

    fn make_stroked_path(subpaths: Vec<Subpath>, width: f64, profile: Option<WidthProfile>) -> PathItem {
        let mut stroke = Stroke::new(Paint::color(RgbColor::BLACK), width);
        stroke.profile = profile.map(Arc::new);
        PathItem::new(
            ItemId(1),
            Arc::new(PathGeometry::new(subpaths).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])),
        )
    }

    #[test]
    fn slow_fast_and_paused_passes_on_tapered_cubic_agree_and_keep_zeros_and_asymmetry() {
        let sub = Subpath::new(
            &[
                Anchor::new([0.0, 0.0], [0.0, 0.0], [80.0, -40.0], AnchorKind::SMOOTH),
                Anchor::new([240.0, 0.0], [-80.0, 40.0], [0.0, 0.0], AnchorKind::SMOOTH),
            ],
            false,
        );
        let orig_profile = WidthProfile::new(vec![
            WidthKnot::new(0, 0.0, 0.0, 0.0),
            WidthKnot::new(0, 0.5, 1.2, 0.6),
            WidthKnot::new(0, 1.0, 0.0, 0.0),
        ]).unwrap();
        let path = make_stroked_path(vec![sub.clone()], 20.0, Some(orig_profile));
        let curve = SubpathCurve::from_subpath(&sub, 0, 0, 1, Affine64::default()).unwrap();
        let radius = 25.0;
        let (s_a, s_b) = (curve.total_len * 0.25, curve.total_len * 0.75);

        let mut fast = ArcWeights::new(&curve, radius);
        fast.sweep(s_a, 1.0, s_b, 1.0);

        let mut slow = ArcWeights::new(&curve, radius);
        for i in 0..80 {
            let a = s_a + (s_b - s_a) * (i as f64 / 80.0);
            let b = s_a + (s_b - s_a) * ((i + 1) as f64 / 80.0);
            slow.sweep(a, 1.0, b, 1.0);
        }

        let mut paused = slow.clone();
        let mid = curve.total_len * 0.5;
        for _ in 0..30 { paused.sweep(mid, 1.0, mid, 1.0); }

        let p_fast = apply_width_weights(&path, &curve, &fast, true, 1.0).unwrap();
        let p_slow = apply_width_weights(&path, &curve, &slow, true, 1.0).unwrap();
        let p_paused = apply_width_weights(&path, &curve, &paused, true, 1.0).unwrap();

        fn prof_of(p: &PathItem) -> &WidthProfile {
            p.style.strokes().next().unwrap().profile.as_deref().unwrap()
        }
        assert_eq!(p_fast.style.strokes().next().unwrap().width, 20.0);
        for k in 0..=40 {
            let t = k as f64 / 40.0;
            let [lf, rf] = prof_of(&p_fast).at(0, t);
            let [ls, rs] = prof_of(&p_slow).at(0, t);
            let [lp, rp] = prof_of(&p_paused).at(0, t);
            assert!((lf - ls).abs() < 0.02 && (rf - rs).abs() < 0.02, "t={t}: fast={lf},{rf} slow={ls},{rs}");
            assert!((lf - lp).abs() < 0.02 && (rf - rp).abs() < 0.02, "t={t}: fast={lf},{rf} paused={lp},{rp}");
        }
        assert_eq!(prof_of(&p_fast).at(0, 0.0), [0.0, 0.0]);
        assert_eq!(prof_of(&p_fast).at(0, 1.0), [0.0, 0.0]);
        let [lm, rm] = prof_of(&p_fast).at(0, 0.5);
        assert!((lm - 1.2 * 1.25).abs() < 0.02 && (rm - 0.6 * 1.25).abs() < 0.02);
        assert!((lm / rm - 2.0).abs() < 1e-3);

        let thinned = apply_width_weights(&p_fast, &curve, &fast, false, 1.0).unwrap();
        let [lt, rt] = prof_of(&thinned).at(0, 0.5);
        assert!((lt - 1.2).abs() < 0.02 && (rt - 0.6).abs() < 0.02);
    }

    #[test]
    fn figure_eight_tracking_stays_on_grabbed_branch_and_other_subpath_unchanged() {
        let fig8 = Subpath::new(
            &[
                Anchor::new([0.0, 0.0], [-40.0, -40.0], [40.0, 40.0], AnchorKind::SMOOTH),
                Anchor::new([100.0, 0.0], [0.0, 50.0], [0.0, -50.0], AnchorKind::SMOOTH),
                Anchor::new([0.0, 0.0], [40.0, -40.0], [-40.0, 40.0], AnchorKind::SMOOTH),
                Anchor::new([-100.0, 0.0], [0.0, 50.0], [0.0, -50.0], AnchorKind::SMOOTH),
            ],
            true,
        );
        let neighbor = Subpath::new(&[Anchor::corner([-100.0, 1.0]), Anchor::corner([100.0, 1.0])], false);
        let path = make_stroked_path(vec![fig8.clone(), neighbor], 10.0, None);
        let curve = SubpathCurve::from_subpath(&fig8, 0, 0, 5, Affine64::default()).unwrap();

        let start_s = curve.s_of(0, 0.05);
        let cross_pt = curve.point_at_s(curve.s_of(0, 0.15));
        let tracked = curve.track_along(start_s, cross_pt, 30.0, 12.0).unwrap();
        assert_eq!(curve.seg_t_of(tracked).0, 0, "must stay on grabbed branch across self-intersection");

        let mut w = ArcWeights::new(&curve, 15.0);
        w.sweep(start_s, 1.0, tracked, 1.0);
        let edited = apply_width_weights(&path, &curve, &w, true, 1.0).unwrap();
        let prof = edited.style.strokes().next().unwrap().profile.as_deref().unwrap();
        assert_eq!(prof.at(4, 0.0), [1.0, 1.0]);
        assert_eq!(prof.at(4, 1.0), [1.0, 1.0]);
    }

    #[test]
    fn smooth_reduces_wobble_pins_corners_and_ends_and_remaps_later_subpath_widths() {
        let anchors: Vec<Anchor> = (0..=20).map(|i| {
            let x = i as f64 * 12.0;
            let y = if i == 10 { 30.0 } else if i == 0 || i == 20 { 0.0 } else if i % 2 == 0 { 5.0 } else { -5.0 };
            Anchor::new([x, y], [0.0, 0.0], [0.0, 0.0], if i == 10 { AnchorKind::CORNER } else { AnchorKind::SMOOTH })
        }).collect();
        let sub0 = Subpath::new(&anchors, false);
        let sub1 = Subpath::new(&[Anchor::corner([0.0, 100.0]), Anchor::corner([100.0, 100.0])], false);
        let profile = WidthProfile::new(vec![
            WidthKnot::new(0, 0.0, 0.5, 0.5),
            WidthKnot::new(10, 0.0, 1.4, 0.8),
            WidthKnot::new(19, 1.0, 0.5, 0.5),
            WidthKnot::new(20, 0.0, 1.8, 0.9),
            WidthKnot::new(20, 1.0, 1.8, 0.9),
        ]).unwrap();
        let path = make_stroked_path(vec![sub0.clone(), sub1], 10.0, Some(profile));
        let curve = SubpathCurve::from_subpath(&sub0, 0, 0, 21, Affine64::default()).unwrap();

        let mut w = ArcWeights::new(&curve, 36.0);
        w.sweep(0.0, 1.0, curve.total_len, 1.0);
        let smoothed = apply_smooth(&path, &curve, &w, 1.0).unwrap();
        let new_sub0 = &smoothed.geometry.subpaths()[0];
        assert_eq!(new_sub0.anchor(0).point(), [0.0, 0.0]);
        assert_eq!(new_sub0.anchor(new_sub0.len() - 1).point(), [240.0, 0.0]);
        assert!(new_sub0.anchors().any(|a| (a.point()[0] - 120.0).abs() < 0.5 && (a.point()[1] - 30.0).abs() < 0.5));

        let new_curve = SubpathCurve::from_subpath(new_sub0, 0, 0, new_sub0.segment_count() as u32 + 1, Affine64::default()).unwrap();
        let max_wobble = (1..20).map(|k| new_curve.point_at_s(new_curve.total_len * (k as f64 / 40.0)))
            .filter(|p| p[0] > 24.0 && p[0] < 84.0).map(|p| p[1].abs()).fold(0.0f64, f64::max);
        assert!(max_wobble < 2.2, "wobble must drop significantly, got {max_wobble}");

        let prof = smoothed.style.strokes().next().unwrap().profile.as_deref().unwrap();
        let second_seg = new_sub0.segment_count() as u32;
        let [sl0, sr0] = prof.at(second_seg, 0.0);
        let [sl1, sr1] = prof.at(second_seg, 1.0);
        assert!((sl0 - 1.8).abs() < 1e-5 && (sr0 - 0.9).abs() < 1e-5);
        assert!((sl1 - 1.8).abs() < 1e-5 && (sr1 - 0.9).abs() < 1e-5);
    }

    #[test]
    fn pinch_interior_fixes_ends_and_pinch_tip_moves_to_exact_snap_target() {
        let sub = Subpath::new(&[Anchor::corner([0.0, 0.0]), Anchor::corner([200.0, 0.0])], false);
        let path = make_stroked_path(vec![sub.clone()], 8.0, None);
        let curve = SubpathCurve::from_subpath(&sub, 0, 0, 1, Affine64::default()).unwrap();

        let pulled = apply_pinch(&path, &curve, 100.0, None, [0.0, 30.0], 60.0, 1.0).unwrap();
        let s_pulled = &pulled.geometry.subpaths()[0];
        assert_eq!(s_pulled.anchor(0).point(), [0.0, 0.0]);
        assert_eq!(s_pulled.anchor(s_pulled.len() - 1).point(), [200.0, 0.0]);
        let c_pulled = SubpathCurve::from_subpath(s_pulled, 0, 0, s_pulled.segment_count() as u32, Affine64::default()).unwrap();
        assert!((c_pulled.point_at_s(c_pulled.total_len * 0.5)[1] - 30.0).abs() < 1.0);

        let snapped = apply_pinch(&path, &curve, 200.0, Some(GrabbedTip::End), [15.0, -25.0], 80.0, 1.0).unwrap();
        let s_snapped = &snapped.geometry.subpaths()[0];
        assert_eq!(s_snapped.anchor(0).point(), [0.0, 0.0]);
        let end = s_snapped.anchor(s_snapped.len() - 1).point();
        assert!((end[0] - 215.0).abs() < 1e-3 && (end[1] + 25.0).abs() < 1e-3);

        let short_sub = Subpath::new(&[Anchor::corner([0.0, 0.0]), Anchor::corner([30.0, 0.0])], false);
        let short_path = make_stroked_path(vec![short_sub.clone()], 8.0, None);
        let short_curve = SubpathCurve::from_subpath(&short_sub, 0, 0, 1, Affine64::default()).unwrap();
        let short_pulled = apply_pinch(&short_path, &short_curve, 15.0, None, [0.0, 12.0], 80.0, 1.0).unwrap();
        let sp = &short_pulled.geometry.subpaths()[0];
        assert_eq!(sp.anchor(0).point(), [0.0, 0.0]);
        assert_eq!(sp.anchor(sp.len() - 1).point(), [30.0, 0.0]);

        let circle = Subpath::new(
            &[
                Anchor::new([100.0, 0.0], [0.0, -55.2], [0.0, 55.2], AnchorKind::SYMMETRIC),
                Anchor::new([0.0, 100.0], [55.2, 0.0], [-55.2, 0.0], AnchorKind::SYMMETRIC),
                Anchor::new([-100.0, 0.0], [0.0, 55.2], [0.0, -55.2], AnchorKind::SYMMETRIC),
                Anchor::new([0.0, -100.0], [-55.2, 0.0], [55.2, 0.0], AnchorKind::SYMMETRIC),
            ],
            true,
        );
        let cpath = make_stroked_path(vec![circle.clone()], 6.0, None);
        let ccurve = SubpathCurve::from_subpath(&circle, 0, 0, 4, Affine64::default()).unwrap();
        let seam_pulled = apply_pinch(&cpath, &ccurve, 0.0, None, [20.0, 0.0], 60.0, 1.0).unwrap();
        let cs = &seam_pulled.geometry.subpaths()[0];
        assert!(cs.closed);
        let sc = SubpathCurve::from_subpath(cs, 0, 0, cs.segment_count() as u32, Affine64::default()).unwrap();
        assert!(sc.nearest_point([120.0, 0.0]).1 < 1.5);
    }

    #[test]
    fn redraw_backwards_across_closed_seam_keeps_tangents_hole_and_next_subpath_widths_and_cancels_tie() {
        let outer = Subpath::new(
            &[
                Anchor::new([100.0, 0.0], [0.0, -55.228], [0.0, 55.228], AnchorKind::SYMMETRIC),
                Anchor::new([0.0, 100.0], [55.228, 0.0], [-55.228, 0.0], AnchorKind::SYMMETRIC),
                Anchor::new([-100.0, 0.0], [0.0, 55.228], [0.0, -55.228], AnchorKind::SYMMETRIC),
                Anchor::new([0.0, -100.0], [-55.228, 0.0], [55.228, 0.0], AnchorKind::SYMMETRIC),
            ],
            true,
        );
        let hole = Subpath::new(
            &[Anchor::corner([-20.0, -20.0]), Anchor::corner([-20.0, 20.0]), Anchor::corner([20.0, 20.0]), Anchor::corner([20.0, -20.0])],
            true,
        );
        let tail = Subpath::new(&[Anchor::corner([200.0, 0.0]), Anchor::corner([300.0, 0.0])], false);
        let profile = WidthProfile::new(vec![
            WidthKnot::new(0, 0.0, 1.5, 1.5),
            WidthKnot::new(2, 0.5, 0.6, 0.6),
            WidthKnot::new(8, 0.0, 2.0, 0.7),
            WidthKnot::new(8, 1.0, 2.0, 0.7),
        ]).unwrap();
        let path = make_stroked_path(vec![outer.clone(), hole.clone(), tail], 8.0, Some(profile));
        let curve = SubpathCurve::from_subpath(&outer, 0, 0, 9, Affine64::default()).unwrap();

        assert!(redraw_span(&curve, 0.0, RedrawEnd::Join { end_s: (curve.total_len * 0.5).rem_euclid(curve.total_len) }).is_none());

        let (start_s, end_s) = (40.0, curve.total_len - 40.0);
        let span = redraw_span(&curve, start_s, RedrawEnd::Join { end_s }).unwrap();
        assert!(span.reversed);
        let mut trace: Vec<[f64; 2]> = (0..=16).map(|i| {
            let u = i as f64 / 16.0;
            let a = 0.4 - 0.8 * u;
            let r = 100.0 + 18.0 * (std::f64::consts::PI * u).sin();
            [r * a.cos(), r * a.sin()]
        }).collect();
        trace[0] = curve.point_at_s(start_s);
        *trace.last_mut().unwrap() = curve.point_at_s(end_s);

        let redrawn = apply_redraw(&path, &curve, start_s, RedrawEnd::Join { end_s }, &trace, 1.0).unwrap();
        assert_eq!(redrawn.geometry.subpaths()[1], hole);
        let new_outer = &redrawn.geometry.subpaths()[0];
        assert!(new_outer.closed);
        let new_c = SubpathCurve::from_subpath(new_outer, 0, 0, new_outer.segment_count() as u32, Affine64::default()).unwrap();
        assert!(new_c.nearest_point([118.0, 0.0]).1 < 1.5);
        assert!(new_c.nearest_point([-100.0, 0.0]).1 < 0.05);

        let prof = redrawn.style.strokes().next().unwrap().profile.as_deref().unwrap();
        let [tl, tr] = prof.at((new_outer.segment_count() + hole.segment_count()) as u32, 0.5);
        assert!((tl - 2.0).abs() < 1e-5 && (tr - 0.7).abs() < 1e-5);
    }

    #[test]
    fn redraw_free_tip_replaces_tail_from_good_ink_to_new_tip() {
        let sub = Subpath::new(&[Anchor::corner([0.0, 0.0]), Anchor::corner([200.0, 0.0])], false);
        let path = make_stroked_path(vec![sub.clone()], 8.0, None);
        let curve = SubpathCurve::from_subpath(&sub, 0, 0, 1, Affine64::default()).unwrap();

        let redrawn = apply_redraw(&path, &curve, 100.0, RedrawEnd::FreeTip(GrabbedTip::End), &[[100.0, 0.0], [140.0, -20.0], [180.0, -50.0]], 1.0).unwrap();
        let s = &redrawn.geometry.subpaths()[0];
        assert_eq!(s.anchor(0).point(), [0.0, 0.0]);
        let end = s.anchor(s.len() - 1).point();
        assert!((end[0] - 180.0).abs() < 1e-3 && (end[1] + 50.0).abs() < 1e-3);

        let redrawn_s = apply_redraw(&path, &curve, 100.0, RedrawEnd::FreeTip(GrabbedTip::Start), &[[100.0, 0.0], [50.0, 30.0], [10.0, 60.0]], 1.0).unwrap();
        let ss = &redrawn_s.geometry.subpaths()[0];
        let start = ss.anchor(0).point();
        assert!((start[0] - 10.0).abs() < 1e-3 && (start[1] - 60.0).abs() < 1e-3);
        assert_eq!(ss.anchor(ss.len() - 1).point(), [200.0, 0.0]);
    }

    #[test]
    fn long_pen_line_and_many_corner_outline_preserve_untouched_stretches() {
        let anchors: Vec<Anchor> = (0..3000).map(|i| {
            let x = i as f64 * 4.0;
            let y = 200.0 + (i as f64 * 0.15).sin() * 12.0 + if i % 2 == 0 { 1.5 } else { -1.5 };
            Anchor::new([x, y], [-1.0, 0.0], [1.0, 0.0], AnchorKind::SMOOTH)
        }).collect();
        let sub = Subpath::new(&anchors, false);
        let knots: Vec<WidthKnot> = (0..2999u32).flat_map(|seg| {
            let f = 0.4 + 0.6 * ((seg as f64 * 0.05).sin().abs());
            [WidthKnot::new(seg, 0.0, f, f * 0.8), WidthKnot::new(seg, 0.5, f * 1.1, f * 0.85)]
        }).chain([WidthKnot::new(2998, 1.0, 0.5, 0.4)]).collect();
        let path = make_stroked_path(vec![sub.clone()], 8.0, Some(WidthProfile::new(knots).unwrap()));
        let curve = SubpathCurve::from_subpath(&sub, 0, 0, 2999, Affine64::default()).unwrap();

        let mid_s = curve.total_len * 0.5;
        let mut w = ArcWeights::new(&curve, 30.0);
        w.sweep(mid_s - 40.0, 1.0, mid_s + 40.0, 1.0);
        let thick = apply_width_weights(&path, &curve, &w, true, 1.0).unwrap();
        let orig_p = path.style.strokes().next().unwrap().profile.as_deref().unwrap();
        let new_p = thick.style.strokes().next().unwrap().profile.as_deref().unwrap();
        assert_eq!(new_p.at(10, 0.25), orig_p.at(10, 0.25));
        assert_eq!(new_p.at(2950, 0.25), orig_p.at(2950, 0.25));
        assert!(new_p.at(1500, 0.0)[0] > orig_p.at(1500, 0.0)[0] * 1.15);

        let smoothed = apply_smooth(&path, &curve, &w, 1.0).unwrap();
        let sm_sub = &smoothed.geometry.subpaths()[0];
        assert_eq!(sm_sub.anchor(0).point(), sub.anchor(0).point());
        assert_eq!(sm_sub.anchor(sm_sub.len() - 1).point(), sub.anchor(sub.len() - 1).point());

        let ring: Vec<Anchor> = (0..1000).map(|i| {
            let a = std::f64::consts::TAU * (i as f64 / 1000.0);
            let r = if i % 2 == 0 { 400.0 } else { 370.0 };
            Anchor::corner([r * a.cos(), r * a.sin()])
        }).collect();
        let closed = Subpath::new(&ring, true);
        let cpath = make_stroked_path(vec![closed.clone()], 4.0, None);
        let ccurve = SubpathCurve::from_subpath(&closed, 0, 0, 1000, Affine64::default()).unwrap();
        let pinched = apply_pinch(&cpath, &ccurve, 100.0, None, [20.0, 0.0], 30.0, 1.0).unwrap();
        assert!(pinched.geometry.subpaths()[0].closed);
    }

    #[test]
    fn smooth_clears_corner_tremble_under_20_percent_and_keeps_90_degree_corner_exact() {
        let wobble_period = 24.0;
        let amp = 8.0;
        let anchors: Vec<Anchor> = (0..=40).map(|i| {
            let x = i as f64 * (wobble_period * 0.5);
            let y = if i == 0 || i == 40 { 0.0 } else if i % 2 == 1 { amp } else { -amp };
            Anchor::corner([x, y])
        }).collect();
        let sub = Subpath::new(&anchors, false);
        let path = make_stroked_path(vec![sub.clone()], 6.0, None);
        let curve = SubpathCurve::from_subpath(&sub, 0, 0, sub.segment_count() as u32, Affine64::default()).unwrap();

        let radius = wobble_period * 2.0;
        let mut w = ArcWeights::new(&curve, radius);
        w.sweep(0.0, 1.0, curve.total_len, 1.0);
        let smoothed = apply_smooth(&path, &curve, &w, 1.0).unwrap();
        let new_sub = &smoothed.geometry.subpaths()[0];
        let new_curve = SubpathCurve::from_subpath(new_sub, 0, 0, new_sub.segment_count() as u32, Affine64::default()).unwrap();
        let max_wobble = (1..80).map(|k| new_curve.point_at_s(new_curve.total_len * (k as f64 / 80.0)))
            .filter(|p| p[0] > 120.0 && p[0] < 360.0)
            .map(|p| p[1].abs())
            .fold(0.0f64, f64::max);
        assert!(max_wobble < amp * 0.20, "corner tremble must drop under 20% after one pass, got {max_wobble} / {amp}");
        for i in 1..new_sub.len().saturating_sub(1) {
            let p = new_sub.anchor(i).point();
            if p[0] > 100.0 && p[0] < 380.0 {
                assert_eq!(new_sub.anchor(i).kind, AnchorKind::SMOOTH, "smoothed corner anchor at {p:?} must be smooth");
            }
        }

        let side = 200.0;
        let corner_sub = Subpath::new(&[
            Anchor::corner([0.0, 0.0]),
            Anchor::corner([100.0, 6.0]),
            Anchor::corner([side, 0.0]),
            Anchor::corner([side + 6.0, 100.0]),
            Anchor::corner([side, side]),
        ], false);
        let corner_path = make_stroked_path(vec![corner_sub.clone()], 6.0, None);
        let corner_curve = SubpathCurve::from_subpath(&corner_sub, 0, 0, corner_sub.segment_count() as u32, Affine64::default()).unwrap();
        for ring_diam in [40.0, 100.0, 180.0, 200.0] {
            let mut cw = ArcWeights::new(&corner_curve, ring_diam * 0.5);
            cw.sweep(0.0, 1.0, corner_curve.total_len, 1.0);
            let out = apply_smooth(&corner_path, &corner_curve, &cw, 1.0).unwrap();
            let os = &out.geometry.subpaths()[0];
            assert!(
                os.anchors().any(|a| (a.point()[0] - side).abs() <= 1e-6 && a.point()[1].abs() <= 1e-6),
                "90 degree corner must stay exact at ring diameter {ring_diam}"
            );
        }

        let sq = Subpath::new(&[
            Anchor::corner([0.0, 0.0]),
            Anchor::corner([side, 0.0]),
            Anchor::corner([side, side]),
            Anchor::corner([0.0, side]),
        ], true);
        let sq_curve = SubpathCurve::from_subpath(&sq, 0, 0, 4, Affine64::default()).unwrap();
        for ring_diam in [40.0, 100.0, 200.0, 400.0] {
            for c in [0.0, side, 2.0 * side, 3.0 * side] {
                assert!(sq_curve.is_corner_at_scale(c, ring_diam * 0.5), "box corner at {c} pinned at diameter {ring_diam}");
            }
        }
    }

    #[test]
    fn smooth_keeps_all_pen_fitted_zigzag_corners_flattens_tremble_and_ignores_circle_and_s_bend() {
        let line_w = 10.0;
        let leg = 260.0;
        let half_turn = (41.5_f64).to_radians();
        let (dx, dy) = (leg * half_turn.cos(), leg * half_turn.sin());
        let mut vertices = vec![[40.0, 400.0]];
        for i in 0..7 {
            let prev = *vertices.last().unwrap();
            let sign = if i % 2 == 0 { -1.0 } else { 1.0 };
            vertices.push([prev[0] + dx, prev[1] + sign * dy]);
        }
        let corners = &vertices[1..7];
        let mut raw_samples: Vec<super::super::Sample> = Vec::new();
        let fillet = 8.0;
        for seg_i in 0..vertices.len() - 1 {
            let (p0, p1) = (vertices[seg_i], vertices[seg_i + 1]);
            let d = unit(sub(p1, p0));
            let trim_start = if seg_i > 0 && seg_i % 2 == 1 { fillet } else { 0.0 };
            let trim_end = if seg_i + 2 < vertices.len() && seg_i % 2 == 0 { fillet } else { 0.0 };
            let a = [p0[0] + d[0] * trim_start, p0[1] + d[1] * trim_start];
            let b = [p1[0] - d[0] * trim_end, p1[1] - d[1] * trim_end];
            let steps = 44usize;
            for k in 0..steps {
                let u = k as f64 / steps as f64;
                raw_samples.push(([a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u], line_w * 0.5));
            }
            if trim_end > 0.0 {
                let d_next = unit(sub(vertices[seg_i + 2], p1));
                let c = [p1[0] + d_next[0] * fillet, p1[1] + d_next[1] * fillet];
                for k in 0..8 {
                    let t = k as f64 / 8.0;
                    let mt = 1.0 - t;
                    let q = [
                        mt * mt * b[0] + 2.0 * mt * t * p1[0] + t * t * c[0],
                        mt * mt * b[1] + 2.0 * mt * t * p1[1] + t * t * c[1],
                    ];
                    raw_samples.push((q, line_w * 0.5));
                }
            }
        }
        raw_samples.push((*vertices.last().unwrap(), line_w * 0.5));
        let fit = super::super::LineFit::new(0.5, 4.0);
        let (geo, _, _) = fit.fitted(&raw_samples).unwrap();
        let sub = &geo.subpaths()[0];
        let interior_corner_anchors = (1..sub.len().saturating_sub(1))
            .filter(|&i| sub.anchor(i).kind == AnchorKind::CORNER)
            .count();
        assert!(
            interior_corner_anchors < corners.len(),
            "pen fit must contain tight smooth bends as well as corner anchors (got {interior_corner_anchors} corner anchors)"
        );
        let path = make_stroked_path(vec![sub.clone()], line_w, None);
        let curve = SubpathCurve::from_subpath(sub, 0, 0, sub.segment_count() as u32, Affine64::default()).unwrap();

        for size in [100.0, 274.0, 500.0] {
            let mut w = ArcWeights::new(&curve, size * 0.5);
            w.sweep(0.0, 1.0, curve.total_len, 1.0);
            let out = apply_smooth(&path, &curve, &w, 1.0).unwrap_or_else(|| path.clone());
            let os = &out.geometry.subpaths()[0];
            let oc = SubpathCurve::from_subpath(os, 0, 0, os.segment_count() as u32, Affine64::default()).unwrap();
            for (ci, &corner_pt) in corners.iter().enumerate() {
                let (_, dist_after) = oc.nearest_point(corner_pt);
                assert!(
                    dist_after < line_w,
                    "size {size}: zigzag corner {ci} at {corner_pt:?} moved {dist_after:.2} px (limit {line_w})"
                );
            }
        }

        let tremble_samples: Vec<super::super::Sample> = (0..=240).map(|i| {
            let x = 40.0 + i as f64 * 4.0;
            let y = 300.0 + if i == 0 || i == 240 { 0.0 } else { (i as f64 * 0.65).sin() * 12.0 };
            ([x, y], line_w * 0.5)
        }).collect();
        let tfit = super::super::LineFit::new(0.5, 4.0);
        let (tgeo, _, _) = tfit.fitted(&tremble_samples).unwrap();
        let tsub = &tgeo.subpaths()[0];
        let tpath = make_stroked_path(vec![tsub.clone()], line_w, None);
        let tcurve = SubpathCurve::from_subpath(tsub, 0, 0, tsub.segment_count() as u32, Affine64::default()).unwrap();
        let mut tw = ArcWeights::new(&tcurve, 274.0 * 0.5);
        tw.sweep(0.0, 1.0, tcurve.total_len, 1.0);
        let t_out = apply_smooth(&tpath, &tcurve, &tw, 1.0).unwrap();
        let ts = &t_out.geometry.subpaths()[0];
        let tc = SubpathCurve::from_subpath(ts, 0, 0, ts.segment_count() as u32, Affine64::default()).unwrap();
        let max_dev = (1..120).map(|k| tc.point_at_s(tc.total_len * (k as f64 / 120.0)))
            .filter(|p| p[0] > 200.0 && p[0] < 800.0)
            .map(|p| (p[1] - 300.0).abs())
            .fold(0.0f64, f64::max);
        assert!(max_dev < 2.5, "trembling pen line must flatten at Size 274, got max_dev={max_dev}");

        let circle = Subpath::new(&[
            Anchor::new([200.0, 0.0], [0.0, -110.457], [0.0, 110.457], AnchorKind::SYMMETRIC),
            Anchor::new([0.0, 200.0], [110.457, 0.0], [-110.457, 0.0], AnchorKind::SYMMETRIC),
            Anchor::new([-200.0, 0.0], [0.0, 110.457], [0.0, -110.457], AnchorKind::SYMMETRIC),
            Anchor::new([0.0, -200.0], [-110.457, 0.0], [110.457, 0.0], AnchorKind::SYMMETRIC),
        ], true);
        let ccurve = SubpathCurve::from_subpath(&circle, 0, 0, 4, Affine64::default()).unwrap();
        let s_bend = Subpath::new(&[
            Anchor::new([0.0, 0.0], [0.0, 0.0], [120.0, -160.0], AnchorKind::SMOOTH),
            Anchor::new([360.0, 0.0], [-120.0, 160.0], [0.0, 0.0], AnchorKind::SMOOTH),
        ], false);
        let scurve = SubpathCurve::from_subpath(&s_bend, 0, 0, 1, Affine64::default()).unwrap();
        for size in [100.0, 274.0, 500.0] {
            let r = size * 0.5;
            let mut cp = Vec::new();
            ccurve.detect_smooth_corners(-r, ccurve.total_len + r, r, line_w, &mut cp);
            assert!(cp.is_empty(), "circle must not pin at size {size}, pinned={cp:?}");
            let mut sp = Vec::new();
            scurve.detect_smooth_corners(-r, scurve.total_len + r, r, line_w, &mut sp);
            assert!(sp.is_empty(), "S-bend must not pin at size {size}, pinned={sp:?}");
        }
    }

    fn wave_subpath(half_waves: usize) -> Subpath {
        let anchors: Vec<Anchor> = (0..=half_waves).map(|i| {
            let p = [200.0 + 46.0 * i as f64, 980.0 - 3.0 * i as f64];
            let h_in = if i == 0 { [0.0, 0.0] } else if i % 2 == 1 { [-46.0 / 3.0, -49.0 / 3.0] } else { [-46.0 / 3.0, 55.0 / 3.0] };
            let h_out = if i == half_waves { [0.0, 0.0] } else if i % 2 == 0 { [46.0 / 3.0, -55.0 / 3.0] } else { [46.0 / 3.0, 49.0 / 3.0] };
            let kind = if i == 0 || i == half_waves { AnchorKind::CORNER } else { AnchorKind::SMOOTH };
            Anchor::new(p, h_in, h_out, kind)
        }).collect();
        Subpath::new(&anchors, false)
    }

    #[test]
    fn smooth_treats_every_crest_of_a_wave_alike_and_keeps_curved_tips() {
        let wave_w = 18.0;
        let svg_sub = wave_subpath(26);
        let svg_curve = SubpathCurve::from_subpath(&svg_sub, 0, 0, svg_sub.segment_count() as u32, Affine64::default()).unwrap();
        let samples: Vec<super::super::Sample> = (0..=400).map(|k| {
            (svg_curve.point_at_s(svg_curve.total_len * (k as f64 / 400.0)), wave_w * 0.5)
        }).collect();
        let (fit_geo, _, _) = super::super::LineFit::new(0.5, 4.0).fitted(&samples).unwrap();
        let fit_sub = fit_geo.subpaths()[0].clone();

        for (label, sub) in [("svg", svg_sub), ("pen-fit", fit_sub)] {
            let wpath = make_stroked_path(vec![sub.clone()], wave_w, None);
            let wcurve = SubpathCurve::from_subpath(&sub, 0, 0, sub.segment_count() as u32, Affine64::default()).unwrap();
            for size in [60.0, 100.0, 140.0, 180.0, 274.0] {
                let mut ww = ArcWeights::new(&wcurve, size * 0.5);
                ww.sweep(0.0, 1.0, wcurve.total_len, 1.0);
                let out = apply_smooth(&wpath, &wcurve, &ww, 1.0).unwrap_or_else(|| wpath.clone());
                let os = &out.geometry.subpaths()[0];
                let oc = SubpathCurve::from_subpath(os, 0, 0, os.segment_count() as u32, Affine64::default()).unwrap();
                let mut heights = [0.0f64; 26];
                for k in 0..=1560usize {
                    let p = oc.point_at_s(oc.total_len * (k as f64 / 1560.0));
                    let slot = ((p[0] - 200.0) / 46.0).floor() as isize;
                    if (0..26).contains(&slot) {
                        let base_y = 980.0 - (3.0 / 46.0) * (p[0] - 200.0);
                        heights[slot as usize] = heights[slot as usize].max((p[1] - base_y).abs());
                    }
                }
                let interior = &heights[4..22];
                let lo = interior.iter().copied().fold(f64::INFINITY, f64::min);
                let hi = interior.iter().copied().fold(0.0f64, f64::max);
                if size < 274.0 {
                    assert!(hi <= 1e-6 || (hi - lo) <= hi * 0.15,
                        "wave {label} size {size}: interior crests uneven min={lo:.3} max={hi:.3}");
                } else {
                    assert!(hi < 3.0, "wave {label} size {size}: expected flat (<3 px), got max={hi:.3}");
                }
            }
        }

        let leaf = Subpath::new(&[
            Anchor::new([300.0, 760.0], [500.0, 120.0], [120.0, -340.0], AnchorKind::CORNER),
            Anchor::new([1120.0, 330.0], [-360.0, -30.0], [-40.0, 310.0], AnchorKind::CORNER),
        ], true);
        let leaf_path = make_stroked_path(vec![leaf.clone()], 14.0, None);
        let leaf_curve = SubpathCurve::from_subpath(&leaf, 0, 0, 2, Affine64::default()).unwrap();
        for size in [60.0, 100.0, 140.0, 180.0, 274.0] {
            let mut lw = ArcWeights::new(&leaf_curve, size * 0.5);
            lw.sweep(0.0, 1.0, leaf_curve.total_len, 1.0);
            let out = apply_smooth(&leaf_path, &leaf_curve, &lw, 1.0).unwrap_or_else(|| leaf_path.clone());
            let os = &out.geometry.subpaths()[0];
            for tip in [[300.0, 760.0], [1120.0, 330.0]] {
                let d = os.anchors().map(|a| distance(a.point(), tip)).fold(f64::INFINITY, f64::min);
                assert!(d < 1e-3, "leaf tip {tip:?} moved {d:.3} px at size {size}");
            }
        }

        for arc_r in [200.0, 140.0, 100.0, 70.0] {
            let k = arc_r * 0.5522847498;
            let almond = Subpath::new(&[
                Anchor::new([-arc_r, arc_r], [0.0, 0.0], [0.0, -k], AnchorKind::CORNER),
                Anchor::new([0.0, 0.0], [-k, 0.0], [0.0, k], AnchorKind::CORNER),
                Anchor::new([-arc_r, arc_r], [k, 0.0], [0.0, 0.0], AnchorKind::CORNER),
            ], false);
            let apath = make_stroked_path(vec![almond.clone()], 10.0, None);
            let acurve = SubpathCurve::from_subpath(&almond, 0, 0, 2, Affine64::default()).unwrap();
            for size in [60.0, 100.0, 140.0, 180.0, 274.0] {
                let mut aw = ArcWeights::new(&acurve, size * 0.5);
                aw.sweep(0.0, 1.0, acurve.total_len, 1.0);
                let out = apply_smooth(&apath, &acurve, &aw, 1.0).unwrap_or_else(|| apath.clone());
                let os = &out.geometry.subpaths()[0];
                let d = os.anchors().map(|a| distance(a.point(), [0.0, 0.0])).fold(f64::INFINITY, f64::min);
                assert!(d < 1e-3, "90 degree arc corner (r={arc_r}) moved {d:.3} px at size {size}");
            }
        }
    }

    #[test]
    fn correct_line_carries_ink_across_cuts_jumps_wraps_zero_segs_tiny_stops_curves_and_dense_zigzags() {
        use layer_core::authored::vector::InkProfile;
        use layer_core::color::RgbSpace;
        use layer_core::package::vector_records::MAX_PROPERTY_BYTES;

        let red = [1., 0., 0., 1.];
        let blue = [0., 0., 1., 1.];
        let green = [0., 1., 0., 1.];
        let stop = |segment, t, rgba, flow| InkStop { segment, t, rgba, flow };
        let make_ink = |id: u64, subpaths: Vec<Subpath>, width: f64, profile: Option<WidthProfile>, stops: Vec<InkStop>| {
            let geom = PathGeometry::new(subpaths).unwrap();
            let mut stroke = Stroke::new(Paint::color(RgbColor::new(RgbSpace::Srgb, red).unwrap()), width);
            stroke.profile = profile.map(Arc::new);
            stroke.set_ink(stops, geom.segment_count()).unwrap();
            PathItem::new(ItemId(id), Arc::new(geom), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])))
        };
        fn ink_of(p: &PathItem) -> &InkProfile { p.style.strokes().next().unwrap().ink_profile.as_deref().unwrap() }
        let near = |actual: InkStop, rgba: [f32; 4], flow: f32| {
            for i in 0..4 { assert!((actual.rgba[i] - rgba[i]).abs() < 2e-3, "ch {i}: actual={actual:?} want={rgba:?}"); }
            assert!((actual.flow - flow).abs() < 2e-3, "flow: actual={actual:?} want={flow}");
        };

        let straight = Subpath::new(&[Anchor::corner([0.0, 0.0]), Anchor::corner([100.0, 0.0])], false);
        let straight_curve = SubpathCurve::from_subpath(&straight, 0, 0, 1, Affine64::default()).unwrap();

        let band_path = make_ink(1, vec![straight.clone()], 8.0, None, vec![
            stop(0, 0.0, red, 1.0),
            stop(0, 0.26, red, 1.0),
            stop(0, 0.29, blue, 0.0),
            stop(0, 0.32, red, 1.0),
            stop(0, 1.0, red, 1.0),
        ]);
        let cut_band = apply_redraw(&band_path, &straight_curve, 25.0, RedrawEnd::FreeTip(GrabbedTip::End), &[[25.0, 0.0], [60.0, -20.0], [100.0, -30.0]], 1.0).unwrap();
        let cb_ip = ink_of(&cut_band);
        near(cb_ip.at(0, 1.0), red, 1.0);
        assert!(cb_ip.segment_stops(1).iter().any(|s| s.rgba == blue && s.flow == 0.0 && s.t > 0.0 && s.t < 0.25), "band at .29 must survive on fitted side: {:?}", cb_ip.stops());

        let fine_path = make_ink(2, vec![straight.clone()], 8.0, None, vec![
            stop(0, 0.0, red, 1.0),
            stop(0, 0.0005, red, 0.0),
            stop(0, 1.0, red, 1.0),
        ]);
        let fine_refit = splice_subpath_spans(&fine_path, &straight_curve, &[ReplacementSpan {
            s_a: 0.0, span_len: straight_curve.total_len, pts: vec![[0.0, 0.0], [100.0, 0.0]],
            start_free: true, end_free: true, tangents: SpliceTangents::KeepOutsideSmooth, detect_corners: false,
        }], 1.0).unwrap();
        assert!(ink_of(&fine_refit).segment_stops(0).iter().any(|s| (s.t - 0.0005).abs() < 1e-6 && s.flow == 0.0), "{:?}", ink_of(&fine_refit).stops());
        assert!((ink_of(&fine_refit).at(0, 0.5).flow - 0.5).abs() < 1e-2);

        let two_seg = Subpath::new(&[Anchor::corner([0.0, 0.0]), Anchor::corner([100.0, 0.0]), Anchor::corner([200.0, 0.0])], false);
        let jump_path = make_ink(3, vec![two_seg.clone()], 8.0, None, vec![
            stop(0, 0.0, red, 1.0), stop(0, 1.0, red, 1.0),
            stop(1, 0.0, blue, 0.25), stop(1, 1.0, blue, 0.25),
        ]);
        let two_curve = SubpathCurve::from_subpath(&two_seg, 0, 0, 2, Affine64::default()).unwrap();
        let jump_e2e = splice_subpath_spans(&jump_path, &two_curve, &[ReplacementSpan {
            s_a: 0.0, span_len: two_curve.total_len, pts: vec![[0.0, 0.0], [200.0, 0.0]],
            start_free: true, end_free: true, tangents: SpliceTangents::KeepOutsideSmooth, detect_corners: false,
        }], 1.0).unwrap();
        near(ink_of(&jump_e2e).at(0, 0.25), red, 1.0);
        near(ink_of(&jump_e2e).at(0, f64::from(0.5f32.next_down())), red, 1.0);
        near(ink_of(&jump_e2e).at(0, 0.5), blue, 0.25);
        near(ink_of(&jump_e2e).at(0, 0.75), blue, 0.25);

        let loop_sub = Subpath::new(&[
            Anchor::new([0.0, 0.0], [0.0, 0.0], [100.0, 100.0], AnchorKind::CORNER),
            Anchor::new([10.0, 0.0], [-100.0, 100.0], [0.0, 0.0], AnchorKind::CORNER),
        ], true);
        let loop_curve = SubpathCurve::from_subpath(&loop_sub, 0, 0, 2, Affine64::default()).unwrap();
        let cubic_len = loop_curve.seg_start_s[1];
        let loop_path = make_ink(4, vec![loop_sub], 8.0, None, vec![
            stop(0, 0.0, red, 1.0), stop(0, 1.0, red, 1.0),
            stop(1, 0.0, red, 1.0), stop(1, 0.5, blue, 0.0), stop(1, 1.0, red, 1.0),
        ]);
        let s_start = cubic_len - 20.0;
        let s_end = 20.0;
        let wrapped_redraw = apply_redraw(
            &loop_path, &loop_curve, s_start, RedrawEnd::Join { end_s: s_end },
            &[loop_curve.point_at_s(s_start), loop_curve.point_at_s(s_end)], 1.0,
        ).unwrap();
        let wr_ip = ink_of(&wrapped_redraw);
        assert!(wr_ip.stops().iter().any(|s| s.rgba == blue && s.flow == 0.0), "return dip must survive wrapped redraw: {:?}", wr_ip.stops());

        let zero_sub = Subpath::new(&[Anchor::corner([0.0, 0.0]), Anchor::corner([100.0, 0.0]), Anchor::corner([100.0, 0.0]), Anchor::corner([200.0, 0.0])], false);
        let zero_curve = SubpathCurve::from_subpath(&zero_sub, 0, 0, 3, Affine64::default()).unwrap();
        let zero_path = make_ink(5, vec![zero_sub], 8.0, None, vec![
            stop(0, 0.0, red, 1.0), stop(0, 1.0, red, 1.0),
            stop(1, 0.0, green, 0.5), stop(1, 1.0, green, 0.5),
            stop(2, 0.0, blue, 0.25), stop(2, 1.0, blue, 0.25),
        ]);
        let refit_first = splice_subpath_spans(&zero_path, &zero_curve, &[ReplacementSpan {
            s_a: 0.0, span_len: 100.0, pts: vec![[0.0, 0.0], [50.0, 10.0], [100.0, 0.0]],
            start_free: true, end_free: false, tangents: SpliceTangents::KeepOutsideSmooth, detect_corners: false,
        }], 1.0).unwrap();
        near(ink_of(&refit_first).at(0, 0.0), red, 1.0);
        near(ink_of(&refit_first).at(0, 0.5), red, 1.0);
        near(ink_of(&refit_first).at(0, f64::from(1.0f32.next_down())), red, 1.0);
        near(ink_of(&refit_first).at(0, 1.0), green, 0.5);
        let last_seg = refit_first.geometry.subpaths()[0].segment_count() as u32 - 1;
        near(ink_of(&refit_first).at(last_seg, 0.0), blue, 0.25);

        let zig_stops: Vec<_> = (0..20_000).map(|i| stop(0, i as f32 / 20_000., [i as f32 / 20_000., 0., 1. - i as f32 / 20_000., 1.], 1.)).collect();
        let zig_path = make_ink(6, vec![straight.clone()], 8.0, None, zig_stops);
        let mut zig_pts = vec![[0.0, 0.0]];
        for leg in 0..1000 {
            let dy = if leg % 2 == 0 { 4.0 } else { -4.0 };
            for _ in 0..4 {
                let p = *zig_pts.last().unwrap();
                zig_pts.push([p[0] + 4.0, p[1] + dy]);
            }
        }
        let zig_out = splice_subpath_spans(&zig_path, &straight_curve, &[ReplacementSpan {
            s_a: 0.0, span_len: straight_curve.total_len, pts: zig_pts,
            start_free: true, end_free: true, tangents: SpliceTangents::KeepOutsideSmooth, detect_corners: true,
        }], 1.0).unwrap();
        let zig_segs = zig_out.geometry.subpaths()[0].segment_count();
        assert!(zig_segs >= 500, "zigzag should split into many fitted legs, got {zig_segs}");
        assert!(ink_of(&zig_out).stops().len() >= 20_000);
        let zig_mid = ink_of(&zig_out).at((zig_segs / 2) as u32, 0.0);
        assert!((zig_mid.rgba[0] - 0.5).abs() < 0.02, "zigzag midpoint color: {zig_mid:?}");

        let curved_sub = Subpath::new(&[
            Anchor::new([0.0, 0.0], [0.0, 0.0], [0.0, 100.0], AnchorKind::CORNER),
            Anchor::new([100.0, 0.0], [0.0, 100.0], [0.0, 0.0], AnchorKind::CORNER),
        ], false);
        let curved_curve = SubpathCurve::from_subpath(&curved_sub, 0, 0, 1, Affine64::default()).unwrap();
        let curved_path = make_ink(7, vec![curved_sub.clone()], 8.0, None, vec![
            stop(0, 0.0, red, 1.0), stop(0, 0.5, green, 0.25), stop(0, 1.0, blue, 1.0),
        ]);
        let mut unequal_pts: Vec<[f64; 2]> = (0..=12).map(|k| curved_sub.segment(0).point(k as f64 / 40.0)).collect();
        unequal_pts.extend((1..=16).map(|k| {
            let p = curved_sub.segment(0).point(0.3 + 0.7 * k as f64 / 16.0);
            [p[0], p[1] + 20.0 * (std::f64::consts::PI * k as f64 / 16.0).sin()]
        }));
        let curved_out = splice_subpath_spans(&curved_path, &curved_curve, &[ReplacementSpan {
            s_a: 0.0, span_len: curved_curve.total_len, pts: unequal_pts,
            start_free: true, end_free: true, tangents: SpliceTangents::KeepOutsideSmooth, detect_corners: true,
        }], 1.0).unwrap();
        let co_sub = &curved_out.geometry.subpaths()[0];
        let co_curve = SubpathCurve::from_subpath(co_sub, 0, 0, co_sub.segment_count() as u32, Affine64::default()).unwrap();
        let (mid_seg, mid_t) = co_curve.seg_t_of(co_curve.total_len * 0.5);
        near(ink_of(&curved_out).at(mid_seg as u32, mid_t), green, 0.25);

        let prefix = Subpath::new(&[Anchor::corner([-300.0, 0.0]), Anchor::corner([-200.0, 0.0])], false);
        let outer = Subpath::new(&[
            Anchor::new([100.0, 0.0], [0.0, -55.228], [0.0, 55.228], AnchorKind::SYMMETRIC),
            Anchor::new([0.0, 100.0], [55.228, 0.0], [-55.228, 0.0], AnchorKind::SYMMETRIC),
            Anchor::new([-100.0, 0.0], [0.0, 55.228], [0.0, -55.228], AnchorKind::SYMMETRIC),
            Anchor::new([0.0, -100.0], [-55.228, 0.0], [55.228, 0.0], AnchorKind::SYMMETRIC),
        ], true);
        let hole = Subpath::new(&[Anchor::corner([-20.0, -20.0]), Anchor::corner([-20.0, 20.0]), Anchor::corner([20.0, 20.0]), Anchor::corner([20.0, -20.0])], true);
        let tail = Subpath::new(&[Anchor::corner([200.0, 0.0]), Anchor::corner([300.0, 0.0])], false);
        let w_prof = WidthProfile::new(vec![
            WidthKnot::new(0, 0.0, 1.2, 1.2), WidthKnot::new(1, 0.0, 1.5, 1.5),
            WidthKnot::new(3, 0.5, 0.6, 0.6), WidthKnot::new(9, 0.0, 2.0, 0.7), WidthKnot::new(9, 1.0, 2.0, 0.7),
        ]).unwrap();
        let multi_stops = vec![stop(0, 0.0, red, 1.0), stop(2, 0.5, green, 0.0), stop(9, 1.0, blue, 0.5)];
        let multi_plain_w = make_stroked_path(vec![prefix.clone(), outer.clone(), hole.clone(), tail.clone()], 8.0, Some(w_prof.clone()));
        let multi_ink = make_ink(8, vec![prefix.clone(), outer.clone(), hole.clone(), tail.clone()], 8.0, Some(w_prof), multi_stops.clone());
        let multi_ink_only = make_ink(9, vec![prefix.clone(), outer.clone(), hole.clone(), tail.clone()], 8.0, None, multi_stops);
        let (orig_prefix_end, orig_tail_start, orig_tail_end) = (ink_of(&multi_ink_only).at(0, 1.0), ink_of(&multi_ink_only).at(9, 0.0), ink_of(&multi_ink_only).at(9, 1.0));
        let ocurve = SubpathCurve::from_subpath(&outer, 1, 1, 10, Affine64::default()).unwrap();

        for backwards in [true, false] {
            let (start_s, end_s) = if backwards { (40.0, ocurve.total_len - 40.0) } else { (ocurve.total_len - 40.0, 40.0) };
            let mut trace: Vec<[f64; 2]> = (0..=16).map(|i| {
                let u = i as f64 / 16.0;
                let a = if backwards { 0.4 - 0.8 * u } else { -0.4 + 0.8 * u };
                let r = 100.0 + 18.0 * (std::f64::consts::PI * u).sin();
                [r * a.cos(), r * a.sin()]
            }).collect();
            trace[0] = ocurve.point_at_s(start_s);
            *trace.last_mut().unwrap() = ocurve.point_at_s(end_s);

            let res_w = apply_redraw(&multi_plain_w, &ocurve, start_s, RedrawEnd::Join { end_s }, &trace, 1.0).unwrap();
            let res_wi = apply_redraw(&multi_ink, &ocurve, start_s, RedrawEnd::Join { end_s }, &trace, 1.0).unwrap();
            let res_io = apply_redraw(&multi_ink_only, &ocurve, start_s, RedrawEnd::Join { end_s }, &trace, 1.0).unwrap();

            assert_eq!(res_wi.geometry, res_w.geometry);
            assert!(res_io.style.strokes().next().unwrap().profile.is_none());
            assert_eq!(res_wi.style.strokes().next().unwrap().profile.as_deref().unwrap().knots(), res_w.style.strokes().next().unwrap().profile.as_deref().unwrap().knots());
            let tail_seg = (1 + res_io.geometry.subpaths()[1].segment_count() + hole.segment_count()) as u32;
            near(ink_of(&res_io).at(0, 0.0), red, 1.0);
            near(ink_of(&res_io).at(0, 1.0), orig_prefix_end.rgba, orig_prefix_end.flow);
            near(ink_of(&res_io).at(tail_seg, 0.0), orig_tail_start.rgba, orig_tail_start.flow);
            near(ink_of(&res_io).at(tail_seg, 1.0), orig_tail_end.rgba, orig_tail_end.flow);
            assert!(ink_of(&res_io).stops().iter().any(|s| s.rgba == green && s.flow == 0.0), "edited subpath stop must survive");
        }

        let cap = MAX_PROPERTY_BYTES / 25;
        let dense: Vec<_> = (0..cap).map(|i| stop(0, 0.8 * i as f32 / cap as f32, [i as f32 / cap as f32, 0., 1. - i as f32 / cap as f32, 1.], 1.)).collect();
        let full = make_ink(10, vec![straight], 8.0, None, dense);
        assert!(apply_redraw(&full, &straight_curve, 90.0, RedrawEnd::FreeTip(GrabbedTip::End), &[[90.0, 0.0], [100.0, 10.0]], 1.0).is_none());
    }
}
