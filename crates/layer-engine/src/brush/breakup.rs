use super::taper::can_taper;
use layer_core::{BrushSnapshot, BrushTarget, CONTACT_POOL_EDGE, MAX_BRUSH_DIAMETER, OrderedStrokeContext, Point};
use layer_render::Dab;
use std::collections::VecDeque;

const BREAKUP_RAMP_DIAMETERS: f32 = 1.05;
const BREAKUP_REST_REFILL_SECONDS: f32 = 0.12;
const MAX_REAR_REACH: f32 = 1020.0;
const CORNER_TAG: u32 = 1 << 23;

#[derive(Clone, Copy, Debug)]
pub(super) struct BreakupResponse {
    amount: f32,
    inv_threshold: f32,
    pub(super) diameter: f32,
    pub(super) inv_diameter: f32,
    pub(super) max_boundary: f32,
    pub(super) retain_diam: f32,
    pub(super) level: f32,
}

impl BreakupResponse {
    #[cold]
    #[inline(never)]
    pub(super) fn new(brush: &BrushSnapshot, diameter_scale: f32) -> Self {
        let contact = brush.contact.unwrap();
        let diameter = OrderedStrokeContext::apply_diameter_scale(brush.resolved_diameter(), diameter_scale).max(0.01);
        let threshold = (contact.breakup_speed * diameter).max(1e-4);
        let max_boundary = 1.0 + 0.75 * contact.edge_roughness + CONTACT_POOL_EDGE * contact.pooling;
        let retain_diam = breakup_retain_diameters(brush, diameter_scale, diameter, max_boundary);
        Self {
            amount: contact.breakup,
            inv_threshold: threshold.recip(),
            diameter,
            inv_diameter: diameter.recip(),
            max_boundary,
            retain_diam,
            level: 0.0,
        }
    }

    pub(super) fn target(self, speed: f32) -> f32 {
        let t = ((speed * self.inv_threshold - 0.15) / 0.85).clamp(0.0, 1.0);
        (t * t * (3.0 - 2.0 * t) * self.amount).clamp(0.0, 1.0)
    }

    pub(super) fn advance(self, current: f32, speed: f32, distance: f32, seconds: f32) -> f32 {
        let target = self.target(speed);
        let retained = if distance > f32::EPSILON {
            (-distance * self.inv_diameter / BREAKUP_RAMP_DIAMETERS).exp()
        } else if seconds > 0.0 && target < current {
            (-seconds / BREAKUP_REST_REFILL_SECONDS).exp()
        } else {
            return current;
        };
        let next = retained.mul_add(current, (1.0 - retained) * target);
        if (next - target).abs() < 1e-3 { target } else { next }
    }
}

#[cold]
#[inline(never)]
fn breakup_retain_diameters(brush: &BrushSnapshot, diameter_scale: f32, ref_diameter: f32, max_boundary: f32) -> f32 {
    let (lower, upper) = brush.resolved_size_bounds();
    let (_, raw_max_diam) = brush.mapped_target_range(BrushTarget::Diameter, can_taper(brush));
    let clamped_diam = if raw_max_diam.is_finite() { raw_max_diam } else { brush.resolved_diameter() }
        .clamp(lower, upper)
        .clamp(0.01, MAX_BRUSH_DIAMETER);
    let max_diam = OrderedStrokeContext::apply_diameter_scale(clamped_diam, diameter_scale);
    let (raw_min_aspect, _) = brush.mapped_target_range(BrushTarget::Aspect, false);
    let min_aspect = if raw_min_aspect.is_finite() { raw_min_aspect } else { brush.aspect }.clamp(0.02, 50.0);
    let jitter = 1.0 + brush.shape.size_jitter.clamp(0.0, 1.0);
    let max_semi_diam = 0.5 * (max_diam / ref_diameter).max(1.0) * jitter * min_aspect.recip().max(1.0) * max_boundary;
    (max_semi_diam * 2.0).clamp(4.0, MAX_REAR_REACH)
}

fn pack_breakup_pair(hi: u32, lo: u32) -> f32 { (((hi & 0x7ff) << 11) | (lo & 0x7ff)) as f32 }

pub(super) fn decode_rear_reach(code: u32) -> f32 {
    if code == 0 { return 0.0; }
    let (exp, mant) = (code >> 7, code & 0x7f);
    if exp == 0 { mant as f32 * (1.0 / 4096.0) } else { f32::from_bits(((exp + 121) << 23) | (mant << 16)) }
}

pub(super) fn encode_rear_reach_ceil(span: f32) -> (u32, f32) {
    if !span.is_finite() || span <= 0.0 { return (0, 0.0); }
    let code = if span < (1.0 / 32.0) {
        ((span * 4096.0).ceil() as u32).clamp(1, 128)
    } else if span >= MAX_REAR_REACH {
        2047
    } else {
        let rounded = span.to_bits() + 0xffff;
        ((((rounded >> 23) & 0xff).saturating_sub(121) << 7) | ((rounded >> 16) & 0x7f)).clamp(128, 2047)
    };
    (code, decode_rear_reach(code))
}

fn unit_or(v: [f32; 2], fallback: [f32; 2], min_len2: f32) -> [f32; 2] {
    let len2 = v[0] * v[0] + v[1] * v[1];
    if len2 > min_len2 { let inv = len2.sqrt().recip(); [v[0] * inv, v[1] * inv] } else { fallback }
}

pub(super) fn dab_start_frame(dab: &Dab) -> ([f32; 2], [f32; 2]) {
    let orient = unit_or([dab.previous[2], dab.previous[3]], dab.rotation, 1e-10);
    let end_heading = unit_or(dab.motion, orient, 1e-12);
    (orient, unit_or([dab.previous_contact[1], dab.previous_contact[3]], end_heading, 0.25))
}

pub(super) fn ellipse_reach(axes: [f32; 2], orient: [f32; 2], dir: [f32; 2]) -> f32 {
    let (ax, ay) = (axes[0].max(0.005), axes[1].max(0.005));
    if (ax - ay).abs() <= 1e-6 { return ax; }
    ((dir[0] * orient[0] + dir[1] * orient[1]) * ax).hypot((dir[1] * orient[0] - dir[0] * orient[1]) * ay)
}

#[derive(Clone, Copy)]
enum KnotSource<'a> {
    Slice(&'a [(f32, f32)]),
    History { hist: &'a BreakupHistory, s_start: f32, b_start: f32, s_far_q: f32, inv_rq: f32, run_knot: Option<(f32, f32)> },
}

impl KnotSource<'_> {
    #[inline(always)]
    fn visit(self, mut f: impl FnMut(usize, f32, f32)) {
        match self {
            Self::Slice(slice) => {
                for (i, &(t, b)) in slice.iter().enumerate() { f(i, t, b); }
            }
            Self::History { hist, s_start, b_start, s_far_q, inv_rq, run_knot } => {
                hist.visit_interior(s_start, b_start, s_far_q, inv_rq, run_knot, f);
            }
        }
    }
}

fn fit_two_knots(b_start: f32, b_far: f32, src: KnotSource<'_>) -> ((f32, f32), (f32, f32)) {
    let (mut best_a, mut best_err_a, db) = ((0usize, 0.0_f32, b_start), -1.0_f32, b_far - b_start);
    src.visit(|i, t, b| {
        let err = (b - (b_start + db * t)).abs();
        if err > best_err_a { best_err_a = err; best_a = (i, t, b); }
    });
    let (idx_a, ta, ba) = best_a;
    let (mut best_b, mut best_err_b) = ((usize::from(idx_a == 0), 0.0_f32, b_start), -1.0_f32);
    src.visit(|i, t, b| {
        if i == idx_a { return; }
        let pred = if t <= ta {
            if ta > 1e-6 { b_start + (ba - b_start) * (t / ta) } else { ba }
        } else {
            let dt = 1.0 - ta;
            if dt > 1e-6 { ba + (b_far - ba) * ((t - ta) / dt) } else { b_far }
        };
        let err = (b - pred).abs();
        if err > best_err_b { best_err_b = err; best_b = (i, t, b); }
    });
    if best_a.0 < best_b.0 { ((best_a.1, best_a.2), (best_b.1, best_b.2)) } else { ((best_b.1, best_b.2), (best_a.1, best_a.2)) }
}

#[derive(Clone, Copy, Debug)]
struct CornerAnchor { pos: Point, s: f32, heading: [f32; 2], reach: f32, back_reach: f32 }

#[derive(Clone, Debug, Default)]
pub(super) struct BreakupHistory {
    pub(super) knots: VecDeque<(f32, f32)>,
    run_start: f32,
    last_heading: [f32; 2],
    corner: Option<CornerAnchor>,
}

impl BreakupHistory {
    pub(super) fn clear(&mut self) {
        self.knots.clear();
        self.run_start = 0.0;
        self.last_heading = [0.0; 2];
        self.corner = None;
    }

    pub(super) fn clear_lanes(dab: &mut Dab) {
        dab.material[0] = 0.0;
        dab.material[3] = 0.0;
        dab.contact[1] = 0.0;
        dab.texture_sign = [1.0, 1.0];
    }

    pub(super) fn sample_right(&self, s: f32) -> f32 {
        let len = self.knots.len();
        if len == 0 { return 0.0; }
        let (last_s, last_b) = self.knots[len - 1];
        if s + 1e-6 >= last_s { return last_b; }
        for i in (0..len - 1).rev() {
            let (s0, b0) = self.knots[i];
            if s + 1e-6 >= s0 {
                let (s1, b1) = self.knots[i + 1];
                let ds = s1 - s0;
                return if ds <= 1e-6 { b1 } else { b0 + (b1 - b0) * ((s - s0) / ds).clamp(0.0, 1.0) };
            }
        }
        self.knots[0].1
    }

    #[inline(always)]
    fn for_each_interior(&self, s_start: f32, b_start: f32, s_limit: f32, mut f: impl FnMut(f32, f32) -> bool) {
        for (idx, &(sk, bk)) in self.knots.iter().enumerate().rev() {
            if sk <= s_limit + 1e-6 { break; }
            let left_limit = (sk - s_start).abs() <= 1e-6 && (idx == 0 || self.knots[idx - 1].0 < s_start - 1e-6);
            if (sk < s_start - 1e-6 || (left_limit && (bk - b_start).abs() > 1e-5)) && !f(sk, bk) { break; }
        }
    }

    #[inline(always)]
    fn visit_interior(
        &self, s_start: f32, b_start: f32, s_far_q: f32, inv_rq: f32, run_knot: Option<(f32, f32)>,
        mut f: impl FnMut(usize, f32, f32),
    ) {
        let (mut count, mut last_t) = (0usize, -1.0_f32);
        self.for_each_interior(s_start, b_start, s_far_q, |sk, bk| {
            let t = ((s_start - sk) * inv_rq).clamp(0.0, 1.0);
            f(count, t, bk);
            last_t = t;
            count += 1;
            true
        });
        if let Some((t_run, b_run)) = run_knot && (count == 0 || (t_run - last_t).abs() > 1e-5) {
            f(count, t_run, b_run);
        }
    }

    pub(super) fn push_knot(&mut self, s: f32, b: f32, retain_diam: f32) {
        let b = b.clamp(0.0, 1.0);
        if self.knots.is_empty() {
            self.knots.reserve(32);
        } else if let Some(&(last_s, last_b)) = self.knots.back() {
            if (s - last_s).abs() <= 1e-6 {
                if (b - last_b).abs() <= 1e-6 { return; }
                let len = self.knots.len();
                if len >= 2 && (self.knots[len - 2].0 - last_s).abs() <= 1e-6 {
                    if (b - self.knots[len - 2].1).abs() <= 1e-6 { self.knots.pop_back(); } else { self.knots[len - 1] = (s, b); }
                } else {
                    self.knots.push_back((s, b));
                }
                return;
            }
            if self.knots.len() >= 2 {
                let (s0, b0) = self.knots[self.knots.len() - 2];
                let (ds_prev, ds_full) = (last_s - s0, s - s0);
                if ds_prev > 1e-6 && ds_full > ds_prev + 1e-6
                    && (last_b - (b0 + (b - b0) * (ds_prev / ds_full))).abs() <= 1e-5
                {
                    self.knots.pop_back();
                }
            }
        }
        self.knots.push_back((s, b));
        let cutoff = (s - retain_diam).max(0.0);
        while self.knots.len() >= 3 && self.knots[1].0 <= cutoff { self.knots.pop_front(); }
    }

    #[cold]
    #[inline(never)]
    fn encode_corner(&self, corner: CornerAnchor, dab: &mut Dab, response: BreakupResponse, s_start: f32) -> f32 {
        let start = Point { x: dab.center.x - dab.motion[0], y: dab.center.y - dab.motion[1] };
        let (_, start_heading) = dab_start_frame(dab);
        let (dx, dy) = (start.x - corner.pos.x, start.y - corner.pos.y);
        let along = dx * start_heading[0] + dy * start_heading[1];
        let perp = -dx * start_heading[1] + dy * start_heading[0];
        let reach_scale = dab.radii[0].max(dab.radii[1]).max(dab.previous[0]).max(dab.previous[1]).max(0.005)
            * response.max_boundary;
        if along <= 1e-4 || along >= reach_scale || perp.abs() >= reach_scale { return 0.0; }
        let need = along.max(perp.abs()).max(corner.reach * 0.5) * response.inv_diameter;
        let exp = if need <= (1.0 / 16.0) { 0i32 } else { need.log2().ceil() as i32 + 4 };
        if exp > 15 { return 0.0; }
        let scale = response.diameter * 2.0_f32.powi(exp - 4);
        let theta = corner.heading[1].atan2(corner.heading[0]).rem_euclid(std::f32::consts::TAU);
        let theta_12 = ((theta / std::f32::consts::TAU) * 4096.0).round() as u32 & 4095;
        let perp_11 = (((perp / scale).clamp(-1.0, 1.0) * 0.5 + 0.5) * 2046.0).round() as u32;
        let along_10 = ((along / scale).clamp(0.0, 1.0) * 1023.0).round() as u32;
        let reach_10 = ((corner.reach / (scale * 2.0)).clamp(0.0, 1.0) * 1023.0).round() as u32;
        dab.texture_sign[0] = (CORNER_TAG | (theta_12 << 11) | (perp_11 & 0x7ff)) as f32;
        dab.texture_sign[1] = ((((exp as u32) & 0xf) << 20) | ((along_10 & 0x3ff) << 10) | (reach_10 & 0x3ff)) as f32;
        (s_start - corner.s).max(0.0) + corner.back_reach * response.inv_diameter
    }

    #[cold]
    #[inline(never)]
    fn record_corner(&mut self, dab: &Dab, response: BreakupResponse, start: Point, s_start: f32) {
        let orient = unit_or([dab.previous[2], dab.previous[3]], dab.rotation, 1e-10);
        let normal = [-self.last_heading[1], self.last_heading[0]];
        let axes = [dab.previous[0], dab.previous[1]];
        self.corner = Some(CornerAnchor {
            pos: start,
            s: s_start,
            heading: self.last_heading,
            reach: ellipse_reach(axes, orient, normal),
            back_reach: ellipse_reach(axes, orient, self.last_heading) * response.max_boundary,
        });
    }

    pub(super) fn stamp_readonly(&self, dab: &mut Dab, response: BreakupResponse) {
        Self::clear_lanes(dab);
        let len = self.knots.len();
        let (s_start, b_start) = (dab.previous_contact[2], dab.material[2].clamp(0.0, 1.0));
        let available = (s_start - self.run_start).max(0.0);
        if len == 0 || available <= 1e-5 { return; }
        let corner_reach = self.corner.map_or(0.0, |c| self.encode_corner(c, dab, response, s_start));
        if len <= 2 && (self.knots[0].1 - b_start).abs() <= 1e-5 && (self.knots[len - 1].1 - b_start).abs() <= 1e-5 {
            return;
        }
        self.stamp_non_trivial(dab, response, s_start, b_start, available, corner_reach);
    }

    #[inline(never)]
    fn stamp_non_trivial(
        &self, dab: &mut Dab, response: BreakupResponse, s_start: f32, b_start: f32, available: f32, corner_reach: f32,
    ) {
        let (ax, ay) = (dab.previous[0].max(0.005), dab.previous[1].max(0.005));
        let base_reach = if (ax - ay).abs() <= 1e-6 {
            ax * response.max_boundary * response.inv_diameter
        } else {
            let (orient, start_heading) = dab_start_frame(dab);
            ellipse_reach([ax, ay], orient, start_heading) * response.max_boundary * response.inv_diameter
        };
        let r_rear = base_reach.max(corner_reach).min(available);
        if r_rear <= 1e-5 { return; }
        let s_far = (s_start - r_rear).max(self.run_start);
        let mut constant = (self.sample_right(s_far) - b_start).abs() <= 1e-5;
        if constant {
            self.for_each_interior(s_start, b_start, s_far, |_, bk| {
                if (bk - b_start).abs() > 1e-5 { constant = false; false } else { true }
            });
        }
        if constant { return; }
        let (r_code, r_q) = encode_rear_reach_ceil(r_rear);
        if r_code == 0 { return; }
        let inv_rq = r_q.recip();
        let s_far_q = (s_start - r_q).max(self.run_start);
        let b_far = self.sample_right(s_far_q);
        let run_knot = (s_start - r_q < self.run_start - 1e-6)
            .then(|| (((s_start - self.run_start) * inv_rq).clamp(0.0, 1.0), b_far));
        let (mut buf, mut n) = ([(0.0_f32, 0.0_f32); 64], 0usize);
        self.visit_interior(s_start, b_start, s_far_q, inv_rq, run_knot, |i, t, b| {
            if i < buf.len() { buf[i] = (t, b); }
            n = i + 1;
        });
        let ((t1, b1), (t2, b2)) = match n {
            0 => ((1.0, b_far), (1.0, b_far)),
            1 => (buf[0], (1.0, b_far)),
            2 => (buf[0], buf[1]),
            _ => fit_two_knots(
                b_start,
                b_far,
                if n <= buf.len() {
                    KnotSource::Slice(&buf[..n])
                } else {
                    KnotSource::History { hist: self, s_start, b_start, s_far_q, inv_rq, run_knot }
                },
            ),
        };
        let t1_code = (t1.clamp(0.0, 1.0) * 2047.0).round() as u32;
        let t2_code = ((t2.clamp(0.0, 1.0) * 2047.0).round() as u32).max(t1_code);
        let q_b = |v: f32| (v.clamp(0.0, 1.0) * 2047.0).floor() as u32;
        dab.material[0] = pack_breakup_pair(t1_code, q_b(b1));
        dab.material[3] = pack_breakup_pair(t2_code, q_b(b2));
        dab.contact[1] = pack_breakup_pair(r_code, q_b(b_far));
    }

    pub(super) fn stamp_and_push(&mut self, dab: &mut Dab, response: BreakupResponse) {
        self.stamp_readonly(dab, response);
        let (s_start, b_start) = (dab.previous_contact[2], dab.material[2].clamp(0.0, 1.0));
        self.push_knot(s_start, b_start, response.retain_diam);
        let (mx, my) = (dab.motion[0], dab.motion[1]);
        let len2 = mx * mx + my * my;
        if len2 > 1e-8 {
            let inv = len2.sqrt().recip();
            let dir = [mx * inv, my * inv];
            if self.last_heading != [0.0; 2] {
                let dot = self.last_heading[0] * dir[0] + self.last_heading[1] * dir[1];
                if dot <= -0.5 {
                    self.corner = None;
                    self.run_start = s_start;
                } else if dot < 0.707 || (self.corner.is_none() && dot < 0.92) {
                    let start = Point { x: dab.center.x - mx, y: dab.center.y - my };
                    self.record_corner(dab, response, start, s_start);
                } else if let Some(corner) = self.corner {
                    let max_r = dab.radii[0].max(dab.radii[1]).max(dab.previous[0]).max(dab.previous[1])
                        * response.max_boundary;
                    let ds_start = (dab.center.x - mx - corner.pos.x) * dir[0] + (dab.center.y - my - corner.pos.y) * dir[1];
                    let ds_end = (dab.center.x - corner.pos.x) * dir[0] + (dab.center.y - corner.pos.y) * dir[1];
                    if ds_start > max_r && ds_end > max_r { self.corner = None; }
                }
            }
            self.last_heading = dir;
        }
        self.push_knot(dab.contact[2], dab.material[1].clamp(0.0, 1.0), response.retain_diam);
    }
}

#[derive(Clone, Debug)]
pub(super) struct BreakupState {
    pub(super) response: BreakupResponse,
    pub(super) history: BreakupHistory,
    pub(super) rest_start: Option<f32>,
}

impl BreakupState {
    #[cold]
    #[inline(never)]
    pub(super) fn new(brush: &BrushSnapshot, diameter_scale: f32) -> Box<Self> {
        Box::new(Self {
            response: BreakupResponse::new(brush, diameter_scale),
            history: BreakupHistory::default(),
            rest_start: None,
        })
    }
}

#[cold]
#[inline(never)]
pub(super) fn breakup_pose_changed(
    start_b: f32, last_b: f32, curr_b: f32, start_d: f32, last_d: f32, curr_d: f32,
) -> bool {
    let span = curr_d - start_d;
    let frac = if span > 1e-6 { ((last_d - start_d) / span).clamp(0.0, 1.0) } else { 0.0 };
    let chord = start_b + (curr_b - start_b) * frac;
    (curr_b - start_b).abs() > 0.015
        || (last_b - start_b).abs() > 0.015
        || (last_b - chord).abs() > 0.008
        || (curr_b > 0.0) != (start_b > 0.0)
        || (last_b > 0.0) != (start_b > 0.0)
}
