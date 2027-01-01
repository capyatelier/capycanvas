use super::{DynamicPoint, wrap_pi};
use layer_core::{BrushSnapshot, InputFilter, OrderedStrokeContext, Point, StrokePoint, TaperClock};
use std::collections::VecDeque;

const TIMED_SPAN_MS: f64 = 83.34;
const REPAIR_STEP_MS: f64 = 1000.0 / 120.0;
const CLASSIC_SPAN_PX: f32 = 512.0;

#[derive(Clone, Copy, Debug)]
pub(super) struct OrderedTaperPlan {
    pub clock: TaperClock,
    pub start: f32, pub end: f32, pub size: f32, pub opacity: f32, pub shape: f32, pub fade: f32,
    pub is_pen: bool, pub pressure_active: bool, pub animate_tip: bool,
}

impl OrderedTaperPlan {
    pub(super) fn from_brush(brush: &BrushSnapshot, ctx: OrderedStrokeContext) -> Option<Self> {
        if !brush.is_stamp() || brush.stabilization.filter != InputFilter::Ordered { return None; }
        let def = layer_core::BrushOptions::default();
        let o = brush.options.as_deref().unwrap_or(&def);
        let profile = if ctx.is_pen { o.pen_taper } else { o.touch_taper }.unwrap_or([0.0; 5]);
        let [start, end, size, opacity, shape] = profile;
        let plan = Self {
            clock: o.taper_clock.unwrap_or(TaperClock::Timed), start, end, size, opacity, shape,
            fade: if ctx.is_pen { o.taper_pressure.clamp(0.0, 1.0) } else { 0.0 },
            is_pen: ctx.is_pen, pressure_active: ctx.pressure_active(), animate_tip: o.animate_tip,
        };
        (start > 0.0 || plan.has_end_effect()).then_some(plan)
    }

    pub(super) fn fading(self) -> bool { self.pressure_active && self.fade > 0.0 }
    pub(super) fn has_end_effect(self) -> bool {
        let transfer = self.size > 0.0 || self.opacity > 0.0
            || (self.pressure_active && self.fade > 0.0) || self.clock == TaperClock::Classic;
        self.end > 0.0 && transfer
    }
    pub(super) fn end_rewalks(self) -> bool {
        self.end > 0.0 && (self.size > 0.0 || (self.pressure_active && self.fade > 0.0))
    }
    pub(super) fn needs_rewalk(self) -> bool {
        (self.start > 0.0 && (self.size > 0.0 || (self.pressure_active && self.fade > 0.0)))
            || self.end_rewalks()
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct TaperHit {
    pub d: f32, pub s: f32, pub o_mult: f32, pub k: f32, pub fading: bool, pub round_out: f32,
}

#[derive(Clone, Copy)]
pub(super) struct TaperQuery<'a> {
    pub plan: OrderedTaperPlan, pub knots: &'a [f32],
    pub length: f32, pub start_px: f32, pub end_px: f32, pub end_active: bool,
}

impl TaperQuery<'_> {
    pub(super) fn raw_triple(self, x: f32) -> [f32; 3] {
        if self.end_active && self.length <= 0.0 { return [1.0; 3]; }
        let g = |d: f32, s: f32| if s > 0.0 { (d / s).clamp(0.0, 1.0) } else { 1.0 };
        let u = g(x, self.start_px);
        let v = if self.end_active { g(self.length - x, self.end_px) } else { 1.0 };
        let q = 1.0 - 0.984375 * self.plan.shape.clamp(0.0, 1.0);
        let (zu, zv) = (1.0 - u.powf(q), 1.0 - v.powf(q));
        let s = (1.0 - self.plan.size * zu) * (1.0 - self.plan.size * zv);
        let o = (1.0 - (self.plan.opacity * zu).powf(2.5)) * (1.0 - (self.plan.opacity * zv).powf(2.5));
        [s, o, 1.0 - self.plan.fade + self.plan.fade * (u * v).powf(q)]
    }

    pub(super) fn eased_triple(self, x: f32) -> [f32; 3] {
        if self.knots.len() < 2 || x > *self.knots.last().unwrap() { return self.raw_triple(x); }
        let i = self.knots.partition_point(|&k| k <= x).saturating_sub(1).min(self.knots.len() - 2);
        let (l, r) = (self.knots[i], self.knots[i + 1]);
        let (b, c) = (self.raw_triple(l), self.raw_triple(r));
        let a = if i == 0 { std::array::from_fn(|m| 2.0 * b[m] - c[m]) } else { self.raw_triple(self.knots[i - 1]) };
        let e = self.knots.get(i + 2)
            .map_or_else(|| std::array::from_fn(|m| 2.0 * c[m] - b[m]), |&k| self.raw_triple(k));
        let (sin, cos) = (std::f32::consts::FRAC_PI_2 * if r > l { ((x - l) / (r - l)).clamp(0.0, 1.0) } else { 0.0 })
            .sin_cos();
        std::array::from_fn(|m| {
            ((a[m] + b[m] + c[m] + e[m]) + sin * (c[m] - a[m]) + cos * (b[m] - e[m])).mul_add(0.25, 0.0).clamp(0.0, 1.0)
        })
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct RawTrack {
    t0: Option<f64>, last_time_ms: Option<f64>, last_pos: Option<Point>,
    last_step: Option<[f32; 2]>, prev_heading: Option<f32>,
    total_x: f32, anchor_t: f64, locked_start: Option<f32>,
    samples: VecDeque<(f64, f32)>, dropped_prev_x: f32,
}

impl RawTrack {
    pub(super) fn push(&mut self, pt: StrokePoint, plan: OrderedTaperPlan) {
        if !pt.position.x.is_finite() || !pt.position.y.is_finite() { return; }
        let raw_t = f64::from(pt.elapsed_micros) * 1e-3;
        let t = self.last_time_ms.filter(|&prev| raw_t <= prev).map_or(raw_t, |prev| prev + REPAIR_STEP_MS);
        self.last_time_ms = Some(t);
        let t0 = *self.t0.get_or_insert(t);
        if let Some(prev_pos) = self.last_pos {
            let step = [pt.position.x - prev_pos.x, pt.position.y - prev_pos.y];
            let len = step[0].hypot(step[1]);
            self.prev_heading = self.last_step.map(|s| s[1].atan2(s[0]));
            self.last_step = Some(step);
            if len > 0.0 && len.is_finite() { self.total_x += len; self.anchor_t = t; }
        } else { self.anchor_t = t; }
        self.last_pos = Some(pt.position);
        if plan.clock == TaperClock::Timed && plan.start > 0.0 && self.locked_start.is_none()
            && (t - t0) > TIMED_SPAN_MS * f64::from(plan.start)
        {
            self.locked_start = Some(self.total_x);
        }
        if plan.clock == TaperClock::Timed && plan.end > 0.0 { self.samples.push_back((t, self.total_x)); }
    }

    pub(super) fn start_settled(&self, plan: OrderedTaperPlan) -> bool {
        plan.start <= 0.0 || plan.clock == TaperClock::Classic || self.locked_start.is_some()
    }
    fn path_scale(&self, x: f32, walked: f32) -> f32 {
        if self.total_x > 0.0 { x * (walked / self.total_x).min(1.0) } else { x }
    }
    pub(super) fn start_span(&self, plan: OrderedTaperPlan, walked: f32) -> f32 {
        if plan.start <= 0.0 { 0.0 }
        else if plan.clock == TaperClock::Classic { CLASSIC_SPAN_PX * plan.start }
        else { self.locked_start.unwrap_or_else(|| self.path_scale(self.total_x, walked)) }
    }
    pub(super) fn end_span(&self, plan: OrderedTaperPlan, walked: f32, ext_len: f32, end_active: bool) -> f32 {
        if !end_active || plan.end <= 0.0 { return 0.0; }
        if plan.clock == TaperClock::Classic { return (CLASSIC_SPAN_PX * plan.end).min(ext_len); }
        let cutoff = self.anchor_t - TIMED_SPAN_MS * f64::from(plan.end);
        let j = self.samples.partition_point(|&(t, _)| t < cutoff);
        let prev_x = if j == 0 { self.dropped_prev_x } else { self.samples[j - 1].1 };
        self.path_scale((self.total_x - prev_x).max(0.0), walked)
    }
    pub(super) fn prune(&mut self, plan: OrderedTaperPlan) {
        if plan.clock != TaperClock::Timed || plan.end <= 0.0 || !self.start_settled(plan) { return; }
        let cutoff = self.anchor_t - TIMED_SPAN_MS * f64::from(plan.end);
        while self.samples.len() > 2 && self.samples[1].0 < cutoff {
            self.dropped_prev_x = self.samples.pop_front().unwrap().1;
        }
    }
    pub(super) fn classic_extension(&self, plan: OrderedTaperPlan) -> Option<(f32, f32, f32, usize)> {
        if plan.clock != TaperClock::Classic || plan.end <= 0.0 { return None; }
        let step = self.last_step?;
        let h = step[0].hypot(step[1]);
        if !h.is_finite() || h <= 1e-3 { return None; }
        let theta = step[1].atan2(step[0]);
        Some((h, theta, self.prev_heading.map_or(0.0, |ph| wrap_pi(theta - ph)), if plan.is_pen { 1 } else { 4 }))
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PendingPose {
    pub pose: DynamicPoint, pub chord: [f32; 2],
    pub heading_rad: Option<f32>, pub initial_direction: Option<f32>, pub first: bool, pub run_start: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct WalkCheckpoint {
    pub heading_vec: [f32; 2], pub heading_rad: Option<f32>, pub initial_direction: Option<f32>,
    pub pending_gap: Option<f32>, pub gap_index: u32, pub moved: bool, pub pose_ordinal: usize, pub pending_start: bool,
    pub credit: Option<f64>, pub gap_mult: Option<f32>, pub last_gap: f32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RecordedChord {
    pub p0: Option<DynamicPoint>, pub p1: DynamicPoint, pub p2: DynamicPoint, pub p3: Option<DynamicPoint>,
    pub end_distance: f32, pub cp: WalkCheckpoint, pub depart_silent: bool,
}

#[derive(Clone, Debug)]
pub(super) struct OrderedTaper {
    pub plan: OrderedTaperPlan, pub raw: RawTrack, pub knots: Vec<f32>,
    pub poses: VecDeque<PendingPose>, pub emitted_poses: usize, pub start_walked: bool,
    pub chords: VecDeque<RecordedChord>, pub extension_len: f32, pub emit_pending_start: bool,
}

impl OrderedTaper {
    pub(super) fn new(plan: OrderedTaperPlan) -> Self {
        Self {
            plan, raw: RawTrack::default(), knots: vec![0.0], poses: VecDeque::new(), emitted_poses: 0,
            start_walked: plan.start <= 0.0 || plan.clock == TaperClock::Classic,
            chords: VecDeque::new(), extension_len: 0.0, emit_pending_start: false,
        }
    }
    pub(super) fn pose_end(&self) -> usize { self.emitted_poses + self.poses.len() }
    pub(super) fn push_knot(&mut self, end_distance: f32) {
        if end_distance - *self.knots.last().unwrap_or(&0.0) > 0.001 { self.knots.push(end_distance); }
    }
    pub(super) fn push_chord(&mut self, chord: RecordedChord) {
        self.push_knot(chord.end_distance);
        self.chords.push_back(chord);
    }
    pub(super) fn query(&self, walked: f32, end_active: bool) -> TaperQuery<'_> {
        TaperQuery {
            plan: self.plan, knots: &self.knots, length: walked,
            start_px: self.raw.start_span(self.plan, walked),
            end_px: self.raw.end_span(self.plan, walked, self.extension_len, end_active),
            end_active,
        }
    }
    pub(super) fn safe_emit_plan(&self, walked: f32) -> (usize, usize) {
        if !self.raw.start_settled(self.plan) { return (0, 0); }
        let limit = if self.plan.has_end_effect() {
            walked - self.raw.end_span(self.plan, walked, 0.0, true)
        } else { f32::INFINITY };
        let cut = knot_safe_boundary(&self.knots, limit);
        if cut <= f32::NEG_INFINITY { return (0, 0); }
        let mut emit = self.poses.iter().take_while(|p| p.pose.stroke_distance < cut).count();
        let mut drop_chords = 0usize;
        if self.plan.end_rewalks() {
            while drop_chords + 1 < self.chords.len()
                && self.chords[drop_chords + 1].p1.stroke_distance <= cut
                && self.chords[drop_chords + 1].cp.pose_ordinal <= self.emitted_poses + emit
            {
                drop_chords += 1;
            }
            emit = self.chords.get(drop_chords)
                .map_or(0, |c| c.cp.pose_ordinal.saturating_sub(self.emitted_poses)).min(emit);
        }
        (emit, drop_chords)
    }
    pub(super) fn rewalk_index(&self, walked: f32) -> usize {
        let end = self.raw.end_span(self.plan, walked, self.extension_len, true);
        let cut = knot_safe_boundary(&self.knots, walked - end);
        let mut idx = self.chords.iter().rposition(|c| c.p1.stroke_distance <= cut).unwrap_or(0);
        while idx > 0 {
            let prev = self.chords[idx].cp.pose_ordinal.saturating_sub(self.emitted_poses);
            if prev > 0 && self.poses.get(prev - 1).is_some_and(|p| p.pose.stroke_distance >= cut) {
                idx -= 1;
            } else { break; }
        }
        idx
    }
    pub(super) fn prune(&mut self, walked: f32) {
        self.raw.prune(self.plan);
        if self.emitted_poses == 0 { return; }
        let anchor = self.chords.front().map(|c| c.p1.stroke_distance).into_iter()
            .chain(self.poses.front().map(|p| p.pose.stroke_distance)).fold(walked, f32::min);
        let drop_knots = self.knots.partition_point(|&k| k < anchor).saturating_sub(2);
        if drop_knots > 0 { self.knots.drain(..drop_knots); }
    }
}

pub(super) fn knot_safe_boundary(knots: &[f32], y: f32) -> f32 {
    if !y.is_finite() {
        return if y.is_sign_positive() && knots.len() >= 2 { knots[knots.len() - 2] } else { f32::NEG_INFINITY };
    }
    let count = knots.partition_point(|&k| k <= y);
    if count >= 2 { knots[count - 2] } else { f32::NEG_INFINITY }
}
