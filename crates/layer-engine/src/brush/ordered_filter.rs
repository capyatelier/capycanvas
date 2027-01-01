use layer_core::{
    BrushSnapshot, CompiledCurveSet, MotionKernel, OrderedStrokeContext, Point, ResponseChannel,
    StrokePoint,
};
use std::collections::VecDeque;
use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_2};
use std::sync::Arc;

const DESTEP_SUPPORT_PX: f32 = 12.0;
const DESTEP_MAX_GAP_PX: f32 = 4.0;
const QUEUE_CHUNK: usize = 64;

pub fn is_exact_integer(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.x == p.x.trunc() && p.y == p.y.trunc()
}

#[derive(Debug)]
struct SharedQueue<T> { chunks: VecDeque<Arc<Vec<T>>>, tail: Vec<T>, head: usize }

impl<T> Default for SharedQueue<T> {
    fn default() -> Self { Self { chunks: VecDeque::new(), tail: Vec::new(), head: 0 } }
}

impl<T: Copy> Clone for SharedQueue<T> {
    fn clone(&self) -> Self {
        Self { chunks: self.chunks.clone(), tail: self.tail.clone(), head: self.head }
    }
    fn clone_from(&mut self, src: &Self) {
        self.chunks.clone_from(&src.chunks);
        self.tail.clone_from(&src.tail);
        self.head = src.head;
    }
}

impl<T: Copy> SharedQueue<T> {
    fn len(&self) -> usize { self.chunks.len() * QUEUE_CHUNK + self.tail.len() - self.head }
    fn is_empty(&self) -> bool { self.len() == 0 }
    fn push_back(&mut self, value: T) {
        self.tail.push(value);
        if self.tail.len() == QUEUE_CHUNK {
            let full = std::mem::replace(&mut self.tail, Vec::with_capacity(QUEUE_CHUNK));
            self.chunks.push_back(Arc::new(full));
        }
    }
    fn pop_front(&mut self) -> Option<T> {
        let value = self.get(0)?;
        self.head += 1;
        if !self.chunks.is_empty() && self.head == QUEUE_CHUNK {
            self.chunks.pop_front();
            self.head = 0;
        } else if self.chunks.is_empty() && self.head == self.tail.len() {
            self.tail.clear();
            self.head = 0;
        }
        Some(value)
    }
    fn get(&self, index: usize) -> Option<T> {
        let pos = self.head + index;
        let chunk = pos / QUEUE_CHUNK;
        if chunk < self.chunks.len() {
            Some(self.chunks[chunk][pos % QUEUE_CHUNK])
        } else {
            self.tail.get(pos - self.chunks.len() * QUEUE_CHUNK).copied()
        }
    }
    fn at(&self, index: usize) -> T { self.get(index).expect("shared queue index in bounds") }
    fn back(&self) -> Option<T> { self.len().checked_sub(1).and_then(|i| self.get(i)) }
    fn back_mut(&mut self) -> Option<&mut T> {
        if !self.tail.is_empty() { self.tail.last_mut() }
        else { self.chunks.back_mut().and_then(|c| Arc::make_mut(c).last_mut()) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LanePoint {
    xy_p: [f32; 3],
    time_ms: f64,
    source: f32,
    lean: f32,
    azimuth: f32,
    roll: f32,
    has_pressure: bool,
}

impl LanePoint {
    fn from_stroke_point(pt: StrokePoint, source: f32, ctx: OrderedStrokeContext) -> Option<Self> {
        let raw_p = match ctx.finger_force {
            Some(force) => force,
            None if ctx.is_pen => pt.pressure,
            None => 1.0,
        };
        let pressure = if raw_p.is_nan() { 0.0 } else { raw_p.clamp(0.0, 1.0) };
        if ![pt.position.x, pt.position.y, pressure].into_iter().all(f32::is_finite) {
            return None;
        }
        let fin = |v: f32| if v.is_finite() { v } else { 0.0 };
        let raw_lean = pt.tilt[0].hypot(pt.tilt[1]);
        let (lean, azimuth, roll) = if ctx.is_pen {
            (
                fin(raw_lean).clamp(0.0, FRAC_PI_2),
                if raw_lean > 0.0 { fin(pt.tilt[1].atan2(pt.tilt[0])) } else { 0.0 },
                fin(pt.twist),
            )
        } else {
            (0.0, 0.0, 0.0)
        };
        Some(Self {
            xy_p: [pt.position.x, pt.position.y, pressure],
            time_ms: f64::from(pt.elapsed_micros) * 1e-3,
            source,
            lean,
            azimuth,
            roll,
            has_pressure: ctx.has_pressure(),
        })
    }
    fn lerp(a: Self, b: Self, t: f32) -> Self {
        Self {
            xy_p: std::array::from_fn(|i| a.xy_p[i] + (b.xy_p[i] - a.xy_p[i]) * t),
            time_ms: a.time_ms + (b.time_ms - a.time_ms) * f64::from(t),
            source: a.source + (b.source - a.source) * t,
            lean: a.lean + (b.lean - a.lean) * t,
            ..b
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilteredSample {
    point: LanePoint,
    pub response_lanes: [f32; 5],
    pub dt_ms: Option<f64>,
}

impl FilteredSample {
    pub fn position(self) -> Point { Point { x: self.point.xy_p[0], y: self.point.xy_p[1] } }
    pub fn source(self) -> f32 { self.point.source }
    pub fn to_stroke_point(self) -> StrokePoint {
        let (s, c) = self.point.azimuth.sin_cos();
        StrokePoint {
            position: self.position(),
            pressure: self.point.xy_p[2],
            tilt: if self.point.lean > 0.0 { [self.point.lean * c, self.point.lean * s] } else { [0.0; 2] },
            twist: self.point.roll,
            elapsed_micros: (self.point.time_ms.max(0.0) * 1e3).round().min(f64::from(u32::MAX)) as u32,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct CenteredMeta {
    radius: usize, detached: bool, period_ms: f64, first_xy_p: Option<[f32; 3]>,
    last_raw: Option<LanePoint>, remainder: f64, total_travel: f32, base_index: usize, emitted: usize,
}

#[derive(Clone, Debug, Default)]
struct CenteredFilter { meta: CenteredMeta, kernel: Option<MotionKernel>, samples: SharedQueue<LanePoint> }

impl CenteredFilter {
    fn new(radius: usize, kernel: Option<MotionKernel>, detached: bool, period_ms: f64) -> Self {
        let meta = CenteredMeta { radius, detached, period_ms, ..CenteredMeta::default() };
        Self { meta, kernel, samples: SharedQueue::default() }
    }
    fn copy_from(&mut self, src: &Self) {
        self.meta = src.meta;
        self.kernel = src.kernel.clone();
        self.samples.clone_from(&src.samples);
    }
    fn sample_at(&self, index: usize) -> LanePoint {
        self.samples.at(index.saturating_sub(self.meta.base_index).min(self.samples.len() - 1))
    }
    fn reflected(&self, idx: isize) -> [f32; 3] {
        let total = self.meta.base_index + self.samples.len();
        if total <= 1 { return self.samples.at(0).xy_p; }
        let last = total - 1;
        if idx >= 0 && (idx as usize) <= last { return self.sample_at(idx as usize).xy_p; }
        if self.meta.detached {
            let period = (2 * last) as isize;
            let m = idx.rem_euclid(period);
            return self.sample_at(m.min(period - m) as usize).xy_p;
        }
        let (first, end, l) = (self.meta.first_xy_p.unwrap(), self.samples.back().unwrap().xy_p, last as isize);
        let (q, j) = (idx.div_euclid(l), idx.rem_euclid(l) as usize);
        let even = q.rem_euclid(2) == 0;
        let v = self.sample_at(if even { j } else { last - j }).xy_p;
        std::array::from_fn(|k| {
            let span = end[k] - first[k];
            if even { q as f32 * span + v[k] } else { (q + 1) as f32 * span + 2.0 * first[k] - v[k] }
        })
    }
    fn emit_to(&mut self, end: usize, emit: &mut impl FnMut(LanePoint, Option<f64>)) {
        if self.meta.emitted >= end { return; }
        let (h, start) = (self.meta.radius as isize, self.meta.emitted);
        let finish = |c: usize, mut p: [f32; 3]| {
            let mut out = self.sample_at(c);
            if self.meta.total_travel == 0.0 && let Some(first) = self.meta.first_xy_p {
                (p[0], p[1]) = (first[0], first[1]);
            }
            out.xy_p = [p[0], p[1], p[2].clamp(0.0, 1.0)];
            out
        };
        if let Some(kernel) = &self.kernel {
            for c in start..end {
                let mut sum = [0.0_f32; 3];
                for (tap, &w) in kernel.weights.iter().enumerate() {
                    let v = self.reflected(c as isize - h + tap as isize);
                    for k in 0..3 { sum[k] += v[k] * w; }
                }
                emit(finish(c, sum), Some(self.meta.period_ms));
            }
        } else {
            let denom = (2 * self.meta.radius + 1) as f32;
            let mut sum = [0.0_f32; 3];
            for off in -h..=h {
                let v = self.reflected(start as isize + off);
                for k in 0..3 { sum[k] += v[k]; }
            }
            for c in start..end {
                if c > start {
                    let (ov, iv) = (self.reflected((c - 1) as isize - h), self.reflected(c as isize + h));
                    for k in 0..3 { sum[k] += iv[k] - ov[k]; }
                }
                emit(finish(c, sum.map(|v| v / denom)), (c > 0).then_some(self.meta.period_ms));
            }
        }
        self.meta.emitted = end;
    }
    fn feed(&mut self, input: Option<(LanePoint, f64)>, emit: &mut impl FnMut(LanePoint, Option<f64>)) {
        if let Some((pt, steps)) = input {
            if let Some(prev) = self.meta.last_raw {
                self.meta.total_travel += (pt.xy_p[0] - prev.xy_p[0]).hypot(pt.xy_p[1] - prev.xy_p[1]);
                if steps > 0.0 {
                    let mut j = 0usize;
                    while (1.0 - self.meta.remainder) + j as f64 <= steps {
                        let frac = (((1.0 - self.meta.remainder) + j as f64) / steps) as f32;
                        self.samples.push_back(LanePoint::lerp(prev, pt, frac));
                        j += 1;
                    }
                    self.meta.remainder = (self.meta.remainder + steps) - j as f64;
                }
            } else {
                self.meta.first_xy_p = Some(pt.xy_p);
                self.meta.remainder = 0.0;
                self.samples.push_back(pt);
            }
            self.meta.last_raw = Some(pt);
            self.emit_to((self.meta.base_index + self.samples.len()).saturating_sub(self.meta.radius), emit);
            let keep = self.meta.emitted.saturating_sub(self.meta.radius + 1);
            while self.meta.base_index < keep && !self.samples.is_empty() {
                self.samples.pop_front();
                self.meta.base_index += 1;
            }
        } else {
            if self.meta.remainder > 0.001 && let Some(last) = self.meta.last_raw {
                self.samples.push_back(last);
                self.meta.remainder = 0.0;
            }
            self.emit_to(self.meta.base_index + self.samples.len(), emit);
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ClockStep { dt: Option<f64>, batched: bool, direct_steps: f64, resampler_steps: f64 }

#[derive(Clone, Copy, Debug, Default)]
struct StreamlineMeta {
    r_pos: f32, r_press: f32, period_ms: f64, use_queue: bool, direct_pressure_smooth: bool,
    pressure_enabled: bool, smoothed_pos: Option<[f32; 2]>, smoothed_p: Option<f32>, total_dt_ms: f64,
}

#[derive(Clone, Debug, Default)]
struct StreamlineStage { meta: StreamlineMeta, queue: SharedQueue<LanePoint>, batches: VecDeque<(usize, f64)> }

impl StreamlineStage {
    fn copy_from(&mut self, src: &Self) {
        self.meta = src.meta;
        self.batches.clone_from(&src.batches);
        self.queue.clone_from(&src.queue);
    }
    fn front_dt(&self) -> f64 { self.batches[0].1 / self.batches[0].0 as f64 }
    fn pop_front_entry(&mut self) -> (LanePoint, f64) {
        let dt = self.front_dt();
        let point = self.queue.pop_front().expect("streamline queue nonempty");
        let front = self.batches.front_mut().expect("streamline batch nonempty");
        front.0 -= 1;
        if front.0 == 0 {
            self.meta.total_dt_ms -= front.1;
            self.batches.pop_front();
        } else {
            front.1 = (front.1 - dt).max(0.0);
            self.meta.total_dt_ms -= dt;
        }
        self.meta.total_dt_ms = if self.batches.is_empty() { 0.0 } else { self.meta.total_dt_ms.max(0.0) };
        (point, dt)
    }
    fn apply_step(
        &mut self, mut pt: LanePoint, dt_ms: f64, drain_age: Option<f64>,
        emit: &mut impl FnMut(LanePoint, f64, Option<f64>),
    ) {
        let (period, win) = (self.meta.period_ms, (50.0 - self.meta.period_ms).max(0.0));
        let step = |prev: Option<f32>, target: f32, r: f32| {
            let (Some(prev), f) = (prev, 1.0 - r) else { return target; };
            if f >= 1.0 { return target; }
            let n = match drain_age {
                Some(age) if win > 0.0 => (1.0 - age / win).max(0.0).powf(f64::from(1.0 - f)) as f32,
                Some(_) => 1.0,
                None => 0.0,
            };
            let blend = 1.0 - (1.0 - (f + n * (n - f))).max(0.0).powf((dt_ms / period) as f32);
            prev + (target - prev) * blend
        };
        let nx = step(self.meta.smoothed_pos.map(|p| p[0]), pt.xy_p[0], self.meta.r_pos);
        let ny = step(self.meta.smoothed_pos.map(|p| p[1]), pt.xy_p[1], self.meta.r_pos);
        self.meta.smoothed_pos = Some([nx, ny]);
        (pt.xy_p[0], pt.xy_p[1]) = (nx, ny);
        if self.meta.pressure_enabled {
            let np = step(self.meta.smoothed_p, pt.xy_p[2], self.meta.r_press);
            self.meta.smoothed_p = Some(np);
            pt.xy_p[2] = np;
        }
        emit(pt, (dt_ms / period).min(24.0), Some(dt_ms));
    }
    fn feed(&mut self, input: Option<(LanePoint, ClockStep)>, emit: &mut impl FnMut(LanePoint, f64, Option<f64>)) {
        let Some((mut pt, timing)) = input else {
            while !self.queue.is_empty() {
                let (point, dt) = self.pop_front_entry();
                self.apply_step(point, dt, Some(self.meta.total_dt_ms), emit);
            }
            return;
        };
        if !self.meta.use_queue {
            if self.meta.direct_pressure_smooth {
                let factor = 1.0 - self.meta.r_press.powf(timing.direct_steps as f32);
                let np = self.meta.smoothed_p.map_or(pt.xy_p[2], |prev| prev + (pt.xy_p[2] - prev) * factor);
                self.meta.smoothed_p = Some(np);
                pt.xy_p[2] = np;
            }
            emit(pt, timing.resampler_steps, timing.dt);
            return;
        }
        let Some(dt) = timing.dt else {
            self.meta.smoothed_pos = Some([pt.xy_p[0], pt.xy_p[1]]);
            self.meta.smoothed_p = Some(pt.xy_p[2]);
            emit(pt, 0.0, None);
            return;
        };
        self.queue.push_back(pt);
        if timing.batched {
            if let Some(last) = self.batches.back_mut() {
                last.0 += 1;
                if last.1 == 0.0 && last.0 == 2 {
                    last.1 = 2.0 * self.meta.period_ms;
                    self.meta.total_dt_ms += last.1;
                }
            } else { self.batches.push_back((1, 0.0)); }
        } else {
            self.batches.push_back((1, dt));
            self.meta.total_dt_ms += dt;
        }
        let hold = (50.0 - self.meta.period_ms).max(0.0);
        while self.queue.len() > 1 && self.meta.total_dt_ms - self.front_dt() >= hold {
            let (point, entry_dt) = self.pop_front_entry();
            self.apply_step(point, entry_dt, None, emit);
        }
    }
}

#[derive(Clone, Debug, Default)]
struct PressureLaneStage {
    curves: Option<Arc<CompiledCurveSet>>,
    ctx: OrderedStrokeContext,
    lane_response: [f32; 5],
    prev_pos: Option<[f32; 2]>,
    prev_lanes: Option<[f32; 5]>,
    segments: u32,
}

pub(super) fn eval_response_lanes(curves: Option<&CompiledCurveSet>, p: f32) -> [f32; 5] {
    let curve = |ch: ResponseChannel, x: f32| CompiledCurveSet::sample_opt(curves, ch, x);
    let f0 = curve(ResponseChannel::PressureOverall, p.clamp(0.0, 1.0));
    [
        curve(ResponseChannel::PressureSize, f0), curve(ResponseChannel::PressureOpacity, f0),
        curve(ResponseChannel::Bleed, f0), curve(ResponseChannel::ShapeRoundness, f0), f0,
    ]
}

impl PressureLaneStage {
    fn evaluate(&mut self, pt: LanePoint, dt_ms: Option<f64>) -> FilteredSample {
        let mut raw = if !pt.has_pressure { [1.0; 5] } else { eval_response_lanes(self.curves.as_deref(), pt.xy_p[2]) };
        if self.ctx.is_pen && pt.has_pressure && self.ctx.pen_scale.is_finite() && self.ctx.pen_scale > 1.0 {
            for lane in &mut raw { *lane *= self.ctx.pen_scale; }
        }
        let pos = [pt.xy_p[0], pt.xy_p[1]];
        let lanes = match (self.prev_lanes, self.prev_pos) {
            (Some(old), Some(prev)) if !(self.ctx.steady || self.ctx.exact) => {
                self.segments = self.segments.saturating_add(1);
                let frames = match dt_ms {
                    Some(dt) if dt > 0.0 => (0.06 * dt) as f32,
                    _ => (60.0 / self.ctx.rate()) as f32,
                };
                let moved = (pos[0] - prev[0]).hypot(pos[1] - prev[1]);
                let pace = if moved > 0.0 { (frames / moved).clamp(0.2, 1.0) } else { 1.0 };
                let h = 2.0 / frames.max(0.001);
                let w = ((self.segments as f32) / h).clamp(0.0, 1.0) * h;
                std::array::from_fn(|i| {
                    let m = old[i] + (raw[i] - old[i]) * pace.powf(2.0 * self.lane_response[i].clamp(0.0, 1.0));
                    let value = ((m + w * old[i]) / (1.0 + w)).max(0.0);
                    if i == 4 { value.min(1.0) } else { value }
                })
            }
            _ => [raw[0].max(0.0), raw[1].max(0.0), raw[2].max(0.0), raw[3].max(0.0), raw[4].clamp(0.0, 1.0)],
        };
        self.prev_pos = Some(pos);
        self.prev_lanes = Some(lanes);
        FilteredSample { point: pt, response_lanes: lanes, dt_ms }
    }
}

#[derive(Clone, Copy, Debug)]
struct DestepEntry { sample: FilteredSample, depart: Option<FilteredSample>, gap_from_prev: f32, arc_screen: f32 }

#[derive(Clone, Copy, Debug, Default)]
struct DestepMeta { zoom: f32, active: bool, last_emitted_pos: Option<Point> }

#[derive(Clone, Debug, Default)]
struct PixelDestepStage { meta: DestepMeta, entries: SharedQueue<DestepEntry>, settled: usize }

impl PixelDestepStage {
    fn copy_from(&mut self, src: &Self) {
        self.meta = src.meta;
        self.settled = src.settled;
        self.entries.clone_from(&src.entries);
    }
    fn walk_side(&self, c: usize, dir: isize, limit: f32, mut visit: impl FnMut(Point, f32)) -> f32 {
        let (mut s, mut i) = (0.0_f32, c);
        while (dir < 0 && i > 0) || (dir > 0 && i + 1 < self.entries.len()) {
            s += self.entries.at(if dir < 0 { i } else { i + 1 }).gap_from_prev;
            if s > limit { return s; }
            i = (i as isize + dir) as usize;
            visit(self.entries.at(i).sample.position(), dir as f32 * s);
        }
        s
    }
    fn adjust_at(&self, c: usize) -> Point {
        let base = self.entries.at(c).sample.position();
        if c == 0 || c + 1 >= self.entries.len() { return base; }
        let behind = self.walk_side(c, -1, DESTEP_SUPPORT_PX, |_, _| {});
        let ahead = self.walk_side(c, 1, DESTEP_SUPPORT_PX, |_, _| {});
        let radius = DESTEP_SUPPORT_PX.min(behind).min(ahead);
        if radius <= 0.0 { return base; }
        let (mut a, mut bx, mut by, mut count) = ([[0.0_f64; 3]; 3], [0.0_f64; 3], [0.0_f64; 3], 0usize);
        let mut accumulate = |sample_pos: Point, sf: f32| {
            let (w, s) = (f64::from((1.0 - sf.abs() / (radius + 1.0)).max(0.0)), f64::from(sf));
            let sp = [1.0, s, s * s];
            let (ox, oy) = (f64::from(sample_pos.x - base.x), f64::from(sample_pos.y - base.y));
            for i in 0..3 {
                let wsi = w * sp[i];
                bx[i] += wsi * ox;
                by[i] += wsi * oy;
                for j in 0..3 { a[i][j] += wsi * sp[j]; }
            }
            count += 1;
        };
        self.walk_side(c, -1, radius, &mut accumulate);
        accumulate(base, 0.0);
        self.walk_side(c, 1, radius, &mut accumulate);
        if count < 4 { return base; }
        let det3 = |m: [[f64; 3]; 3]| {
            m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
        };
        let det = det3(a);
        let solve = |b: [f64; 3]| {
            if !det.is_finite() || det.abs() < 1e-9 { return None; }
            let rep = |col| std::array::from_fn(|r| std::array::from_fn(|k| if k == col { b[r] } else { a[r][k] }));
            let (c0, c1) = ((det3(rep(0)) / det) as f32, (det3(rep(1)) / det) as f32);
            (c0.is_finite() && c1.is_finite()).then_some((c0, c1))
        };
        let (Some((ix, tx)), Some((iy, ty))) = (solve(bx), solve(by)) else { return base; };
        let t_len = tx.hypot(ty);
        if !t_len.is_finite() || t_len <= 1e-6 { return base; }
        let ((ux, uy), (px, py)) = ((tx / t_len, ty / t_len), (ix * self.meta.zoom, iy * self.meta.zoom));
        let pt = (px * ux + py * uy).clamp(-FRAC_1_SQRT_2, FRAC_1_SQRT_2);
        let pn = (px * -uy + py * ux).clamp(-0.5, 0.5);
        let max_gap = self.entries.at(c).gap_from_prev.max(self.entries.at(c + 1).gap_from_prev);
        let scale = ((DESTEP_MAX_GAP_PX - max_gap) / 2.0).clamp(0.0, 1.0) / self.meta.zoom;
        Point { x: base.x + (ux * pt - uy * pn) * scale, y: base.y + (uy * pt + ux * pn) * scale }
    }
    fn settle_one(&mut self, emit: &mut impl FnMut(FilteredSample)) {
        let adj = self.adjust_at(self.settled);
        self.meta.last_emitted_pos = Some(adj);
        let entry = self.entries.at(self.settled);
        let mut emit_at = |mut s: FilteredSample| { (s.point.xy_p[0], s.point.xy_p[1]) = (adj.x, adj.y); emit(s); };
        emit_at(entry.sample);
        if let Some(depart) = entry.depart { emit_at(depart); }
        self.settled += 1;
        while self.settled > 2
            && self.entries.at(self.settled - 1).arc_screen - self.entries.at(1).arc_screen > DESTEP_SUPPORT_PX
        {
            self.entries.pop_front();
            self.settled -= 1;
        }
    }
    fn push(&mut self, sample: FilteredSample, split_rest: bool, emit: &mut impl FnMut(FilteredSample)) {
        if !self.meta.active { emit(sample); return; }
        let has_pending = self.entries.len() > self.settled;
        let pos = sample.position();
        let (gap_from_prev, arc_screen) = if let Some(last) = self.entries.back_mut() {
            let last_pos = last.sample.position();
            let d = (pos.x - last_pos.x).hypot(pos.y - last_pos.y);
            if d <= 1e-4 {
                let keep = if has_pending { last_pos } else { self.meta.last_emitted_pos.unwrap_or(pos) };
                let mut merged = sample;
                (merged.point.xy_p[0], merged.point.xy_p[1]) = (keep.x, keep.y);
                if has_pending {
                    if !split_rest || last.sample.point.source == merged.point.source { last.sample = merged; }
                    else { last.depart = Some(merged); }
                } else { emit(merged); }
                return;
            }
            let gap = d * self.meta.zoom;
            (gap, last.arc_screen + gap)
        } else { (0.0, 0.0) };
        self.entries.push_back(DestepEntry { sample, depart: None, gap_from_prev, arc_screen });
        while self.settled < self.entries.len() {
            let cur_arc = self.entries.at(self.settled).arc_screen;
            let behind = cur_arc - self.entries.at(0).arc_screen;
            let ahead = self.entries.back().unwrap().arc_screen - cur_arc;
            let next_gap = self.entries.get(self.settled + 1).map_or(0.0, |n| n.gap_from_prev);
            if self.entries.len() - self.settled < 64
                && ahead < behind.min(DESTEP_SUPPORT_PX)
                && next_gap < DESTEP_MAX_GAP_PX
            { break; }
            self.settle_one(emit);
            if self.settled == 1 && self.entries.len() == 1 { break; }
        }
    }
    fn drain(&mut self, emit: &mut impl FnMut(FilteredSample)) {
        while self.settled < self.entries.len() { self.settle_one(emit); }
    }
}

#[derive(Clone, Debug)]
pub struct OrderedInputPipeline {
    ctx: OrderedStrokeContext,
    sample_count: u32,
    last_time_ms: Option<f64>,
    history_time_ms: f64,
    motion: CenteredFilter,
    streamline: StreamlineStage,
    stabilization: CenteredFilter,
    lanes: PressureLaneStage,
    destep: PixelDestepStage,
}

impl OrderedInputPipeline {
    pub fn from_brush(brush: &BrushSnapshot, ctx: OrderedStrokeContext) -> Self {
        let (motion, lane_response) =
            brush.options.as_ref().map_or(([0.0; 3], [0.0; 5]), |opt| (opt.motion, opt.lane_response));
        let (period_ms, active) = (ctx.period_ms(), !ctx.exact && !ctx.steady);
        let pos_active = active && !ctx.guided;
        let motion_kernel = (pos_active && motion[0] > 0.0)
            .then(|| {
                brush.motion_kernels.0.as_deref()
                    .filter(|p| p.matches(motion[0], motion[1]))
                    .map(|p| p.for_pointer(ctx.is_pen).clone())
            })
            .flatten()
            .filter(|k| k.radius > 0);
        let stab_radius = if pos_active {
            (120.0_f64 * f64::from(motion[2].clamp(0.0, 1.0)).powf(2.2)).floor() as usize
        } else { 0 };
        let (s, p) = (
            brush.stabilization.strength.clamp(0.0, 1.0),
            brush.stabilization.pressure_smoothing.clamp(0.0, 1.0),
        );
        let pressure_enabled = ctx.pressure_active();
        let use_queue = active && (s > 0.0 || (pressure_enabled && p > 0.0));
        let destep_active = pos_active && ctx.zoom.is_finite() && ctx.zoom > 0.0 && ctx.destep_until > 0;
        Self {
            ctx, sample_count: 0, last_time_ms: None, history_time_ms: 0.0,
            motion: CenteredFilter::new(
                motion_kernel.as_ref().map_or(0, |k| k.radius), motion_kernel, ctx.detached_motion, period_ms,
            ),
            streamline: StreamlineStage {
                meta: StreamlineMeta {
                    r_pos: 0.96_f32 * s.powf(0.125), r_press: 0.999_f32 * p.powf(0.0625), period_ms, use_queue,
                    direct_pressure_smooth: !active && pressure_enabled && p > 0.0, pressure_enabled,
                    ..Default::default()
                },
                ..Default::default()
            },
            stabilization: CenteredFilter::new(stab_radius, None, false, period_ms),
            lanes: PressureLaneStage {
                curves: brush.natural_curves.clone(), ctx, lane_response, ..Default::default()
            },
            destep: PixelDestepStage {
                meta: DestepMeta { zoom: ctx.zoom, active: destep_active, ..Default::default() },
                ..Default::default()
            },
        }
    }
    pub fn copy_from(&mut self, src: &Self) {
        (self.ctx, self.sample_count, self.last_time_ms, self.history_time_ms) =
            (src.ctx, src.sample_count, src.last_time_ms, src.history_time_ms);
        self.motion.copy_from(&src.motion);
        self.streamline.copy_from(&src.streamline);
        self.stabilization.copy_from(&src.stabilization);
        self.lanes = src.lanes.clone();
        self.destep.copy_from(&src.destep);
    }
    pub fn context(&self) -> OrderedStrokeContext { self.ctx }
    pub fn destep_active(&self) -> bool { self.destep.meta.active && self.sample_count < self.ctx.destep_until }
    pub fn set_destep_until(&mut self, cut: u32) { self.ctx.destep_until = cut; }
    pub fn has_nonmirrored_endpoint(&self) -> bool {
        self.sample_count > 0 && !(self.motion.meta.radius > 0 && self.motion.meta.detached)
    }

    fn advance_clock(&mut self, time_ms: f64) -> ClockStep {
        let period_ms = self.ctx.period_ms();
        let Some(prev) = self.last_time_ms else {
            (self.last_time_ms, self.history_time_ms) = (Some(time_ms), time_ms);
            return ClockStep { dt: None, batched: false, direct_steps: 0.0, resampler_steps: 0.0 };
        };
        let signed = time_ms - prev;
        let batched = signed.abs() < 0.5;
        let dt = if batched { 0.0 } else { signed.clamp(0.5, 50.0) };
        let direct_steps = if batched { 1.0 } else { (signed.abs() / period_ms).min(24.0) };
        let next_hist = if time_ms > self.history_time_ms { time_ms } else { self.history_time_ms + 1000.0 / 120.0 };
        let resampler_steps = if batched { 1.0 } else { ((next_hist - self.history_time_ms) / period_ms).min(24.0) };
        (self.last_time_ms, self.history_time_ms) = (Some(time_ms), next_hist);
        ClockStep { dt: Some(dt), batched, direct_steps, resampler_steps }
    }
    #[cfg(test)]
    pub fn step(&mut self, point: Option<StrokePoint>, emit: impl FnMut(FilteredSample)) {
        let src = self.sample_count as f32;
        self.step_with_source(point.map(|pt| (pt, src)), false, emit);
    }
    pub fn step_with_source(&mut self, point: Option<(StrokePoint, f32)>, split_rest: bool, mut emit: impl FnMut(FilteredSample)) {
        let Some((pt, source)) = point else { return self.step_lane(None, split_rest, &mut emit); };
        if let Some(lane) = LanePoint::from_stroke_point(pt, source, self.ctx) {
            self.step_lane(Some(lane), split_rest, &mut emit);
        }
    }
    fn step_lane(&mut self, lane: Option<LanePoint>, split_rest: bool, emit: &mut impl FnMut(FilteredSample)) {
        let fixed = ClockStep {
            dt: Some(self.ctx.period_ms()), batched: false, direct_steps: 1.0, resampler_steps: 1.0,
        };
        let input = lane.map(|pt| {
            if self.destep.meta.active && self.sample_count >= self.ctx.destep_until {
                self.destep.drain(emit);
                self.destep.meta.active = false;
            }
            self.sample_count = self.sample_count.saturating_add(1);
            (pt, self.advance_clock(pt.time_ms))
        });
        let (motion, streamline, stab, lanes, destep) =
            (&mut self.motion, &mut self.streamline, &mut self.stabilization, &mut self.lanes, &mut self.destep);
        let mut after_sl = |pt, steps, dt| {
            if stab.meta.radius > 0 {
                stab.feed(Some((pt, steps)), &mut |sp, sdt| destep.push(lanes.evaluate(sp, sdt), split_rest, emit));
            } else { destep.push(lanes.evaluate(pt, dt), split_rest, emit); }
        };
        if motion.meta.radius > 0 {
            motion.feed(input.map(|(l, t)| (l, t.resampler_steps)), &mut |pt, _| {
                streamline.feed(Some((pt, fixed)), &mut after_sl);
            });
        } else if let Some(pair) = input {
            streamline.feed(Some(pair), &mut after_sl);
        }
        if input.is_none() {
            streamline.feed(None, &mut after_sl);
            if stab.meta.radius > 0 {
                stab.feed(None, &mut |sp, sdt| destep.push(lanes.evaluate(sp, sdt), split_rest, emit));
            }
            destep.drain(emit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::{BrushOptions, InputFilter, MotionKernels};

    #[derive(Clone, Copy, Debug, Default)]
    struct OrderedFilterConfig {
        ctx: OrderedStrokeContext,
        streamline: f32,
        pressure_smoothing: f32,
        motion_amount: f32,
        motion_expression: f32,
        stabilization: f32,
        lane_response: [f32; 5],
    }

    impl FilteredSample {
        fn pressure(self) -> f32 { self.point.xy_p[2] }
        fn lean(self) -> f32 { self.point.lean }
    }

    fn brush_for_config(cfg: OrderedFilterConfig, curves: Option<Arc<CompiledCurveSet>>) -> BrushSnapshot {
        let mut brush = BrushSnapshot::default();
        brush.stabilization.filter = InputFilter::Ordered;
        brush.stabilization.strength = cfg.streamline;
        brush.stabilization.pressure_smoothing = cfg.pressure_smoothing;
        brush.options = Some(Arc::new(BrushOptions {
            motion: [cfg.motion_amount, cfg.motion_expression, cfg.stabilization],
            lane_response: cfg.lane_response,
            ..Default::default()
        }));
        brush.natural_curves = curves;
        brush
    }

    impl OrderedInputPipeline {
        fn new(cfg: OrderedFilterConfig, curves: Option<Arc<CompiledCurveSet>>) -> Self {
            let mut brush = brush_for_config(cfg, curves);
            brush.prepare_motion_kernels(None);
            Self::from_brush(&brush, cfg.ctx)
        }
        fn with_kernels(
            cfg: OrderedFilterConfig,
            curves: Option<Arc<CompiledCurveSet>>,
            kernels: Option<&Arc<MotionKernels>>,
        ) -> Self {
            let mut brush = brush_for_config(cfg, curves);
            brush.motion_kernels.0 = kernels.cloned();
            Self::from_brush(&brush, cfg.ctx)
        }
        fn push(&mut self, lane: LanePoint, out: &mut Vec<FilteredSample>) {
            self.step_lane(Some(lane), false, &mut |s| out.push(s));
        }
        fn finish(&mut self, out: &mut Vec<FilteredSample>) {
            self.step_lane(None, false, &mut |s| out.push(s));
        }
        fn preview_suffix_into(
            &self,
            scratch: &mut Self,
            pending: &[LanePoint],
            predicted: &[LanePoint],
            out: &mut Vec<FilteredSample>,
        ) {
            out.clear();
            scratch.copy_from(self);
            for &s in pending.iter().chain(predicted) { scratch.push(s, out); }
            scratch.finish(out);
        }
        fn preview_suffix(&self, pending: &[LanePoint], predicted: &[LanePoint]) -> Vec<FilteredSample> {
            let (mut scratch, mut out) = (self.clone(), Vec::new());
            self.preview_suffix_into(&mut scratch, pending, predicted, &mut out);
            out
        }
    }

    fn sample(x: f32, y: f32, p: f32, time_ms: f64) -> LanePoint {
        LanePoint { xy_p: [x, y, p], time_ms, source: 0.0, lean: 0.2, azimuth: 0.5, roll: 0.1, has_pressure: true }
    }

    #[test]
    fn screen_diameter_factor_matches_equations() {
        let brush = BrushSnapshot { options: Some(Arc::new(layer_core::BrushOptions { screen_size: true, ..Default::default() })), ..BrushSnapshot::default() };
        let ctx = OrderedStrokeContext { zoom: 4.0, display_scale: 2.0, ..Default::default() };
        assert_eq!(ctx.diameter_scale(&brush), 0.25);
        assert_eq!(OrderedStrokeContext { in_pad: true, ..ctx }.diameter_scale(&brush), 1.0);
        assert_eq!(ctx.diameter_scale(&BrushSnapshot::default()), 1.0);
        let far = OrderedStrokeContext { zoom: 1e-6, ..ctx };
        let of_size = |diameter| BrushSnapshot { diameter, ..brush.clone() };
        assert_eq!([2.0, 20.0, 20_000.0].map(|diameter| far.diameter_scale(&of_size(diameter))), [1000.0, 500.0, 1.0]);
        assert_eq!(OrderedStrokeContext { zoom: 1e6, ..ctx }.diameter_scale(&brush), 0.001);
    }

    #[test]
    fn sanitation_finger_force_and_nonpen_pose_clear() {
        let nan_pen = StrokePoint {
            position: Point { x: 1.0, y: 2.0 }, pressure: f32::NAN,
            tilt: [1.0, 0.0], twist: 1.0, elapsed_micros: 0,
        };
        let nonpen = LanePoint::from_stroke_point(nan_pen, 0.0, OrderedStrokeContext { is_pen: false, ..Default::default() }).unwrap();
        assert_eq!((nonpen.xy_p[2], nonpen.lean, nonpen.azimuth, nonpen.roll), (1.0, 0.0, 0.0, 0.0));
        let pen_nan_p = LanePoint::from_stroke_point(nan_pen, 0.0, OrderedStrokeContext::default()).unwrap();
        assert_eq!(pen_nan_p.xy_p[2], 0.0);
        let bad = StrokePoint { position: Point { x: f32::NAN, y: 0.0 }, ..nan_pen };
        assert!(LanePoint::from_stroke_point(bad, 0.0, OrderedStrokeContext::default()).is_none());

        let mut pipe = OrderedInputPipeline::new(OrderedFilterConfig { streamline: 0.5, ..Default::default() }, None);
        let mut out = Vec::new();
        pipe.step(Some(StrokePoint { position: Point { x: 0.0, y: 0.0 }, pressure: 0.5, tilt: [0.0; 2], twist: 0.0, elapsed_micros: 0 }), |s| out.push(s));
        pipe.step(Some(StrokePoint { position: Point { x: 10.0, y: 0.0 }, pressure: 0.5, tilt: [0.0; 2], twist: 0.0, elapsed_micros: 4000 }), |s| out.push(s));
        assert_eq!(out.len(), 1);
        pipe.step(Some(bad), |s| out.push(s));
        assert_eq!(out.len(), 1);

        let pt = StrokePoint { position: Point { x: 4.0, y: 5.0 }, pressure: 0.9, tilt: [0.3, 0.0], twist: 0.5, elapsed_micros: 1000 };
        let forced = LanePoint::from_stroke_point(pt, 0.0, OrderedStrokeContext { is_pen: false, finger_force: Some(0.35), ..Default::default() }).unwrap();
        assert_eq!((forced.xy_p[2], forced.has_pressure, forced.lean, forced.roll), (0.35, true, 0.0, 0.0));
        let plain_touch = LanePoint::from_stroke_point(pt, 0.0, OrderedStrokeContext { is_pen: false, ..Default::default() }).unwrap();
        assert_eq!((plain_touch.xy_p[2], plain_touch.has_pressure), (1.0, false));
    }

    #[test]
    fn clock_separates_signed_dt_history_and_response_time() {
        let mut pipe = OrderedInputPipeline::new(OrderedFilterConfig::default(), None);
        let s0 = pipe.advance_clock(10.0);
        assert_eq!((s0.dt, s0.batched, s0.direct_steps, s0.resampler_steps), (None, false, 0.0, 0.0));
        let s1 = pipe.advance_clock(10.2);
        assert_eq!((s1.dt, s1.batched, s1.direct_steps, s1.resampler_steps), (Some(0.0), true, 1.0, 1.0));
        let s2 = pipe.advance_clock(5.0);
        assert!(!s2.batched && s2.dt == Some(0.5) && (s2.resampler_steps - 2.0).abs() < 1e-6);
        let s3 = pipe.advance_clock(200.0);
        assert_eq!((s3.dt, s3.batched, s3.direct_steps, s3.resampler_steps), (Some(50.0), false, 24.0, 24.0));
    }

    #[test]
    fn streamline_queue_batch_redistribution_and_steady_pressure() {
        let cfg = OrderedFilterConfig { streamline: 0.5, pressure_smoothing: 0.5, ..Default::default() };
        let (mut pipe, t_ms) = (OrderedInputPipeline::new(cfg, None), cfg.ctx.period_ms());
        let (r_pos, r_press) = (0.96_f32 * 0.5_f32.powf(0.125), 0.999_f32 * 0.5_f32.powf(0.0625));
        let mut out = Vec::new();
        pipe.push(sample(0.0, 0.0, 0.2, 0.0), &mut out);
        assert_eq!(out.len(), 1);
        for i in 1..=11 { pipe.push(sample(i as f32 * 10.0, 0.0, 0.8, i as f64 * 4.5), &mut out); }
        assert_eq!(out.len(), 1);
        pipe.push(sample(120.0, 0.0, 0.8, 12.0 * 4.5), &mut out);
        assert_eq!(out.len(), 2);
        let expected_x = 10.0 * (1.0 - r_pos.powf((4.5 / t_ms) as f32));
        assert!((out[1].position().x - expected_x).abs() < 1e-3);
        let mut drained = Vec::new();
        pipe.finish(&mut drained);
        assert!((drained.last().unwrap().position().x - 120.0).abs() < 1e-3);

        let mut batch_pipe = OrderedInputPipeline::new(OrderedFilterConfig { streamline: 0.5, ..Default::default() }, None);
        let mut b_out = Vec::new();
        for &(x, t) in &[(0.0, 0.0), (10.0, 12.0), (20.0, 12.0), (30.0, 12.0), (40.0, 62.0)] {
            batch_pipe.push(sample(x, 0.0, 0.5, t), &mut b_out);
        }
        assert!(b_out.len() >= 4);
        assert!((b_out[1].position().x - 10.0 * (1.0 - r_pos.powf((4.0 / t_ms) as f32))).abs() < 1e-3);

        let mut steady_pipe = OrderedInputPipeline::new(OrderedFilterConfig {
            ctx: OrderedStrokeContext { steady: true, ..Default::default() },
            pressure_smoothing: 0.5,
            ..Default::default()
        }, None);
        let mut s_out = Vec::new();
        steady_pipe.push(sample(0.0, 0.0, 0.2, 0.0), &mut s_out);
        steady_pipe.push(sample(10.0, 0.0, 1.0, 2.0 * t_ms), &mut s_out);
        assert!((s_out[1].pressure() - (0.2 + 0.8 * (1.0 - r_press.powf(2.0)))).abs() < 1e-5);
    }

    #[test]
    fn stabilization_radius_rolling_mean_and_zero_travel_hold() {
        let cfg = OrderedFilterConfig { stabilization: 0.25, ..Default::default() };
        assert_eq!((120.0_f64 * 0.25_f64.powf(2.2)).floor() as usize, 5);
        let (mut pipe, t_ms, mut out) = (OrderedInputPipeline::new(cfg, None), cfg.ctx.period_ms(), Vec::new());
        for i in 0..=4 { pipe.push(sample(7.0, 3.0, 0.5, i as f64 * t_ms), &mut out); }
        assert!(out.is_empty());
        pipe.push(sample(7.0, 3.0, 0.5, 5.0 * t_ms), &mut out);
        assert_eq!((out.len(), out[0].position()), (1, Point { x: 7.0, y: 3.0 }));
        for i in 6..=20 { pipe.push(sample(7.0 + (i - 5) as f32 * 2.0, 3.0, 0.5, i as f64 * t_ms), &mut out); }
        pipe.finish(&mut out);
        assert_eq!(out.len(), 21);
        assert!((out[12].position().x - 21.0).abs() < 1e-4);
    }

    #[test]
    fn motion_kernel_off_input_reuse_and_attached_vs_detached_reflection() {
        let k1 = MotionKernels::compile_reusing(None, 0.5, 0.25).unwrap();
        let k2 = MotionKernels::compile_reusing(Some(&k1), 0.5, 0.25).unwrap();
        assert!(Arc::ptr_eq(&k1, &k2));
        let pen = k1.for_pointer(true);
        assert!(pen.radius > 0 && pen.weights.len() == 2 * pen.radius + 1);
        assert!((pen.weights.iter().copied().sum::<f32>() - 1.0).abs() < 1e-4);
        for j in 0..pen.radius { assert!((pen.weights[j] - pen.weights[2 * pen.radius - j]).abs() < 1e-6); }
        let k_40 = MotionKernels::compile_reusing(None, 0.4, 0.0).unwrap();
        let uncached = OrderedInputPipeline::with_kernels(OrderedFilterConfig { motion_amount: 0.4, ..Default::default() }, None, None);
        assert_eq!(uncached.motion.meta.radius, 0);
        let mismatched = OrderedInputPipeline::with_kernels(OrderedFilterConfig { motion_amount: 0.4, ..Default::default() }, None, Some(&k1));
        assert_eq!(mismatched.motion.meta.radius, 0);
        let mut attached = OrderedInputPipeline::with_kernels(OrderedFilterConfig { motion_amount: 0.4, ..Default::default() }, None, Some(&k_40));
        let mut detached = OrderedInputPipeline::with_kernels(OrderedFilterConfig {
            ctx: OrderedStrokeContext { detached_motion: true, ..Default::default() },
            motion_amount: 0.4,
            ..Default::default()
        }, None, Some(&k_40));
        let (mut a_out, mut d_out) = (Vec::new(), Vec::new());
        for i in 0..40 {
            let s = sample(i as f32 * 5.0, 0.0, 0.7, i as f64 * (1000.0 / 240.0));
            attached.push(s, &mut a_out);
            detached.push(s, &mut d_out);
        }
        attached.finish(&mut a_out);
        detached.finish(&mut d_out);
        assert!((a_out.last().unwrap().position().x - 195.0).abs() < 1e-2);
        assert!(d_out.last().unwrap().position().x < a_out.last().unwrap().position().x - 0.5);
    }

    #[test]
    fn integer_screen_destep_smooths_staircase_and_flushes_on_fractional() {
        let cfg = OrderedFilterConfig {
            ctx: OrderedStrokeContext { destep_until: u32::MAX, ..Default::default() },
            ..Default::default()
        };
        let staircase = [
            (0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (2.0, 1.0), (3.0, 1.0), (4.0, 1.0),
            (4.0, 2.0), (5.0, 2.0), (6.0, 2.0), (6.0, 3.0), (7.0, 3.0), (8.0, 3.0),
            (8.0, 4.0), (9.0, 4.0), (10.0, 4.0), (10.0, 5.0), (11.0, 5.0), (12.0, 5.0),
        ];
        let (mut pipe, mut out) = (OrderedInputPipeline::new(cfg, None), Vec::new());
        for (i, &(x, y)) in staircase.iter().enumerate() { pipe.push(sample(x, y, 0.5, i as f64 * 4.0), &mut out); }
        pipe.finish(&mut out);
        assert_eq!(out.len(), staircase.len());
        let centerline = |x: f32| 0.5 * x - 0.5;
        assert!((out[9].position().y - centerline(out[9].position().x)).abs() < (staircase[9].1 - centerline(staircase[9].0)).abs() * 0.2);

        let (mut pipe2, mut out2) = (OrderedInputPipeline::new(cfg, None), Vec::new());
        for i in 0..4 { pipe2.push(sample(i as f32, 0.0, 0.5, i as f64 * 4.0), &mut out2); }
        pipe2.set_destep_until(4);
        pipe2.push(sample(4.25, 0.5, 0.5, 16.0), &mut out2);
        assert_eq!((out2.len(), out2.last().unwrap().position()), (5, Point { x: 4.25, y: 0.5 }));
    }

    #[test]
    fn five_response_lanes_and_pen_only_overrange() {
        let compiled = CompiledCurveSet::compile_updating(
            None,
            [
                (ResponseChannel::PressureOverall, &[[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]][..]),
                (ResponseChannel::PressureSize, &[[0.0, 0.0], [1.0, 1.0]][..]),
            ],
        );
        let cfg = OrderedFilterConfig {
            ctx: OrderedStrokeContext { pen_scale: 2.0, ..Default::default() },
            lane_response: [0.0, 0.5, 1.0, 0.25, 0.25],
            ..Default::default()
        };
        let (mut pipe, mut out) = (OrderedInputPipeline::new(cfg, Some(compiled.clone())), Vec::new());
        pipe.push(sample(0.0, 0.0, 0.5, 0.0), &mut out);
        let f0 = compiled.sample(ResponseChannel::PressureOverall, 0.5);
        assert!((out[0].response_lanes[0] - 2.0 * compiled.sample(ResponseChannel::PressureSize, f0)).abs() < 1e-5);
        assert_eq!(out[0].response_lanes[4], 1.0);
        assert!(out[0].response_lanes[0] > 1.0);
        pipe.push(sample(2.0, 0.0, 1.0, 1000.0 / 240.0), &mut out);
        let f = (0.06 * (1000.0 / 240.0)) as f32;
        let (pace, h) = ((f / 2.0).clamp(0.2, 1.0), 2.0 / f.max(0.001));
        let w = (1.0 / h).clamp(0.0, 1.0) * h;
        let old1 = out[0].response_lanes[1];
        let expected1 = ((old1 + (2.0 - old1) * pace + w * old1) / (1.0 + w)).max(0.0);
        assert!((out[1].response_lanes[1] - expected1).abs() < 1e-5);
        assert!(out[1].response_lanes[4] <= 1.0);

        let touch_cfg = OrderedFilterConfig {
            ctx: OrderedStrokeContext { is_pen: false, pen_scale: 2.0, ..Default::default() },
            ..Default::default()
        };
        let (mut touch_pipe, mut touch_out) = (OrderedInputPipeline::new(touch_cfg, Some(compiled.clone())), Vec::new());
        touch_pipe.push(sample(0.0, 0.0, 0.5, 0.0), &mut touch_out);
        assert!((touch_out[0].response_lanes[0] - compiled.sample(ResponseChannel::PressureSize, f0)).abs() < 1e-5);
    }

    #[test]
    fn duplicate_time_response_uses_a_frame() {
        let cfg = OrderedFilterConfig { lane_response: [1.0; 5], ..Default::default() };
        let mut pipe = OrderedInputPipeline::new(cfg, None);
        let mut out = Vec::new();
        pipe.push(sample(0., 0., 0.2, 1.), &mut out);
        pipe.push(sample(0.25, 0., 1., 1.), &mut out);
        assert!((out[1].response_lanes[4] - 0.6).abs() < 1e-5, "expected 0.6, got {}", out[1].response_lanes[4]);
        assert_eq!(out[1].pressure(), 1.0);

        let mut neg_pipe = OrderedInputPipeline::new(cfg, None);
        let mut neg_out = Vec::new();
        neg_pipe.push(sample(0., 0., 0.2, 10.), &mut neg_out);
        neg_pipe.push(sample(0.25, 0., 1., 5.), &mut neg_out);
        assert!((neg_out[1].response_lanes[4] - 0.216).abs() < 1e-5, "expected 0.216, got {}", neg_out[1].response_lanes[4]);
    }

    #[test]
    fn soften_before_coalescing() {
        let cfg = OrderedFilterConfig {
            ctx: OrderedStrokeContext { destep_until: u32::MAX, ..Default::default() },
            ..Default::default()
        };
        let mut pipe = OrderedInputPipeline::new(cfg, None);
        let mut out = Vec::new();
        for (i, (x, p)) in [(0., 0.), (1., 1.), (1., 0.), (2., 0.)].into_iter().enumerate() {
            pipe.push(sample(x, 0., p, 4. * i as f64), &mut out);
        }
        pipe.finish(&mut out);
        assert_eq!(out.len(), 3);
        assert!((out[1].response_lanes[4] - 1. / 3.).abs() < 1e-5, "expected 1/3, got {}", out[1].response_lanes[4]);
        assert_eq!(out[1].pressure(), 0.0);
    }

    #[test]
    fn zero_age_lead() {
        let cfg = OrderedFilterConfig { streamline: 0.5, ..Default::default() };
        let mut pipe = OrderedInputPipeline::new(cfg, None);
        let mut out = Vec::new();
        for i in 0..3 {
            pipe.push(sample(i as f32, 0., 1., 4.), &mut out);
        }
        pipe.finish(&mut out);
        assert_eq!(out[1].dt_ms, Some(cfg.ctx.period_ms()));
        assert_eq!(out[2].dt_ms, Some(cfg.ctx.period_ms()));
    }

    #[test]
    fn interpolated_tilt_keeps_new_direction() {
        let cfg = OrderedFilterConfig { stabilization: 0.25, ..Default::default() };
        let mut pipe = OrderedInputPipeline::new(cfg, None);
        let mut out = Vec::new();
        let mut left = sample(1., 0., 1., 0.);
        left.azimuth = 0.;
        let mut right = sample(3., 0., 1., 2. * cfg.ctx.period_ms());
        right.azimuth = std::f32::consts::PI;
        for s in [left, right] { pipe.push(s, &mut out); }
        pipe.finish(&mut out);
        let tip = out[1].to_stroke_point();
        assert!((out[1].lean() - 0.2).abs() < 1e-6);
        assert!((tip.tilt[0] + 0.2).abs() < 1e-5, "expected -0.2, got {}", tip.tilt[0]);
    }

    #[test]
    fn input_queue_growth_is_bounded() {
        let cfg = OrderedFilterConfig { streamline: 0.5, ..Default::default() };
        let mut pipe = OrderedInputPipeline::new(cfg, None);
        let mut out = Vec::new();
        for i in 0..1024 {
            pipe.push(sample(i as f32, 0., 1., if i == 0 { 0. } else { 4. }), &mut out);
        }
        assert!(std::mem::size_of::<(LanePoint, f64)>() <= 48);
        assert_eq!(pipe.preview_suffix(&[], &[]).len() + out.len(), 1024);
    }

    #[test]
    fn a_prefix_with_points_is_kept() {
        let cfg = OrderedFilterConfig {
            streamline: 0.4, pressure_smoothing: 0.3, motion_amount: 0.25,
            stabilization: 0.25, lane_response: [0.3; 5], ..Default::default()
        };
        let mut pipe = OrderedInputPipeline::new(cfg, None);
        let mut permanent = Vec::new();
        let mut control = pipe.clone();
        let mut clean = Vec::new();
        let mut scratch = pipe.clone();
        let (mut a, mut b, mut c) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..400 {
            let s = sample(i as f32, (i as f32 * 0.2).sin() * 2., 0.6, i as f64 * cfg.ctx.period_ms());
            pipe.push(s, &mut permanent);
            control.push(s, &mut clean);
            if i == 359 {
                assert!(!permanent.is_empty());
                let x = sample(364., 40., 1., 360. * cfg.ctx.period_ms());
                let y = sample(350., -40., 0., 360. * cfg.ctx.period_ms());
                pipe.preview_suffix_into(&mut scratch, &[], &[x], &mut a);
                pipe.preview_suffix_into(&mut scratch, &[], &[y], &mut b);
                pipe.preview_suffix_into(&mut scratch, &[], &[], &mut c);
                assert!(a != b && b != c && a != c);
            }
            assert_eq!(permanent, clean);
        }
        pipe.finish(&mut permanent);
        control.finish(&mut clean);
        assert_eq!(permanent, clean);
        assert!(pipe.motion.samples.len() <= 2 * pipe.motion.meta.radius + 4);
        assert!(pipe.stabilization.samples.len() <= 2 * pipe.stabilization.meta.radius + 4);
    }

    #[test]
    fn latency_zero_delay_and_prefix_invariant_with_predictions() {
        let (mut zero_pipe, mut out) = (OrderedInputPipeline::new(OrderedFilterConfig::default(), None), Vec::new());
        for i in 0..5 {
            zero_pipe.push(sample(i as f32 * 3.0, 0.0, 0.6, i as f64 * 4.0), &mut out);
            assert_eq!(out.len(), i + 1);
        }
    }

    #[test]
    fn recheck_p1b_single_zero_interval() {
        let mut p = OrderedInputPipeline::new(OrderedFilterConfig { streamline: 0.5, ..Default::default() }, None);
        let mut out = Vec::new();
        for x in [0., 1.] { p.push(sample(x, 0., 1., 4.), &mut out); }
        p.finish(&mut out);
        assert_eq!(out[1].dt_ms, Some(0.));
    }

    #[test]
    fn recheck_p1b_shared_intervals_keep_the_assigned_mass() {
        let cfg = OrderedFilterConfig { streamline: 0.5, ..Default::default() };
        let mut p = OrderedInputPipeline::new(cfg, None);
        let mut out = Vec::new();
        for x in [0., 1., 2., 3.] { p.push(sample(x, 0., 1., 4.), &mut out); }
        p.finish(&mut out);
        let dt = 2. * cfg.ctx.period_ms() / 3.;
        assert!((out[1].dt_ms.unwrap() - dt).abs() < 1e-7, "intervals {:?}, expected {dt}", out.iter().map(|s|s.dt_ms).collect::<Vec<_>>());
    }

    #[test]
    fn recheck_p1b_unforced_touch_bypasses_pressure_only_queue() {
        let mut brush = BrushSnapshot::default();
        brush.stabilization.filter = layer_core::InputFilter::Ordered;
        brush.stabilization.strength = 0.;
        brush.stabilization.pressure_smoothing = 0.5;
        let ctx = OrderedStrokeContext::for_view(false, 1., 1.);
        let mut p = OrderedInputPipeline::from_brush(&brush, ctx);
        let mut out = Vec::new();
        for i in 0..2 {
            let pt = crate::test_support::point(i as f32 + 0.25, 10., 0.6, i * 8000);
            let s = LanePoint::from_stroke_point(pt, i as f32, ctx).unwrap();
            assert!(!s.has_pressure);
            p.step(Some(pt), |s| out.push(s));
        }
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn recheck_p1b_preserves_raw_pressure_and_soft_lanes() {
        let mut p = OrderedInputPipeline::new(OrderedFilterConfig::default(), None);
        let mut out = Vec::new();
        for (x, pressure) in [(0.,0.2), (1.,1.)] { p.push(sample(x, 0., pressure, x as f64 * 4.), &mut out); }
        assert!((out[1].response_lanes[4] - 0.6).abs() < 1e-6);
        assert_eq!(out[1].pressure(), 1.);
    }

    #[test]
    fn recheck_p1b_no_fourth_point_outside_balanced_radius() {
        let mut p = OrderedInputPipeline::new(OrderedFilterConfig { ctx: OrderedStrokeContext { destep_until: u32::MAX, ..Default::default() }, ..Default::default() }, None);
        let mut out = Vec::new();
        for (i, (x, y)) in [(-2.00005,0.),(-1.,0.),(0.,0.),(0.,2.)].into_iter().enumerate() {
            p.push(sample(x, y, 1., i as f64 * 4.), &mut out);
        }
        p.finish(&mut out);
        assert_eq!(out[2].position(), Point { x: 0., y: 0. });
    }

    #[test]
    fn recheck_p1b_pending_storage() {
        for n in [1024, 8192] {
            let cfg = OrderedFilterConfig { streamline: 0.5, ..Default::default() };
            let mut p = OrderedInputPipeline::new(cfg, None);
            let mut out = Vec::new();
            for i in 0..n { p.push(sample(i as f32, 0., 1., if i == 0 { 0. } else { 4. }), &mut out); }
            let mut scratch = OrderedInputPipeline::new(cfg, None);
            scratch.copy_from(&p);
            let pending = p.streamline.queue.len();
            println!("burst {n} stored {pending} scratch {} bytes each {}",scratch.streamline.queue.len(),std::mem::size_of::<(LanePoint,f64)>());
            scratch.finish(&mut out);
            assert_eq!(out.len(), n);
        }
    }

    #[test]
    fn recheck_p1b_unbatched_signed_clock() {
        let mut p = OrderedInputPipeline::new(OrderedFilterConfig { lane_response: [1.; 5], ..Default::default() }, None);
        let mut out = Vec::new();
        for (x, force, t) in [(0., 0.2, 10.), (0.25, 1., 5.)] { p.push(sample(x, 0., force, t), &mut out); }
        let s = out[1];
        assert!((s.response_lanes[4] - 0.216).abs() < 1e-6 && s.dt_ms == Some(0.5), "lane {} interval {:?}",s.response_lanes[4],s.dt_ms);
    }

    #[test]
    fn recheck_p1b_dense_support() {
        for n in [1024, 4096] {
            let cfg = OrderedFilterConfig { ctx: OrderedStrokeContext { destep_until: u32::MAX, ..Default::default() }, ..Default::default() };
            let mut p = OrderedInputPipeline::new(cfg, None);
            let mut out = Vec::new();
            for i in 0..n { p.push(sample(i as f32 * 0.001, 0., 1., 4. * i as f64), &mut out); }
            let mut scratch = OrderedInputPipeline::new(cfg, None);
            scratch.copy_from(&p);
            println!("dense {n} retained {} pending {} scratch {} bytes each {}",p.destep.entries.len(),p.destep.entries.len()-p.destep.settled,scratch.destep.entries.len(),std::mem::size_of::<(FilteredSample,f32)>());
            scratch.finish(&mut out);
            assert_eq!(out.len(), n);
        }
    }

    #[test]
    fn recheck_p1b_duplicate_burst_cannot_settle() {
        let mut p = OrderedInputPipeline::new(OrderedFilterConfig { streamline: 0.5, ..Default::default() }, None);
        let mut out = Vec::new();
        for i in 0..64 { p.push(sample(i as f32, 0., 1., 4.), &mut out); }
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn recheck_p1b_ordered_completion_drains_real_tail() {
        use crate::brush::{DabGenerator, InputPipeline, has_completions};
        let mut b = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        b.stabilization.filter = layer_core::InputFilter::Ordered;
        b.stabilization.strength = 0.5;
        b.stabilization.input_scale = 1.;
        b.validate().unwrap();
        assert!(has_completions(&b));
        let mut g = DabGenerator::new(crate::brush::RgbSpace::Srgb);
        g.reset_for_stroke(layer_core::StrokeId(1), &b);
        let mut out = Vec::new();
        for (i,x) in [10.,40.,70.].into_iter().enumerate() {
            g.append(crate::test_support::point(x,20.,0.75,i as u32 * 4000), &b, &mut out);
        }
        g.finish(&b,&mut out);
        let InputPipeline::Ordered(p) = &g.input else { panic!() };
        assert_eq!(p.streamline.queue.len(), 0, "final centers {:?}",out.iter().map(|d|d.center).collect::<Vec<_>>());
    }

    #[test]
    fn p1c_shared_queue_shares_retained_chunks_and_bounds_suffix() {
        let cfg = OrderedFilterConfig { streamline: 0.5, ..Default::default() };
        let mut burst = OrderedInputPipeline::new(cfg, None);
        let mut out = Vec::new();
        for i in 0..8192 {
            burst.push(sample(i as f32, 0.0, 1.0, if i == 0 { 0.0 } else { 4.0 }), &mut out);
        }
        let mut scratch = OrderedInputPipeline::new(cfg, None);
        scratch.copy_from(&burst);
        assert!(burst.streamline.queue.chunks.len() > 100);
        assert!(scratch.streamline.queue.tail.len() < QUEUE_CHUNK);
        assert_eq!(burst.streamline.batches.len(), 1);
        for (a, b) in burst.streamline.queue.chunks.iter().zip(scratch.streamline.queue.chunks.iter()) {
            assert!(Arc::ptr_eq(a, b));
        }

        let dcfg = OrderedFilterConfig {
            ctx: OrderedStrokeContext { destep_until: u32::MAX, ..Default::default() },
            ..Default::default()
        };
        let mut dense = OrderedInputPipeline::new(dcfg, None);
        out.clear();
        for i in 0..4096 {
            dense.push(sample(i as f32 * 0.001, 0.0, 1.0, 4.0 * i as f64), &mut out);
        }
        let mut dscratch = OrderedInputPipeline::new(dcfg, None);
        dscratch.copy_from(&dense);
        assert!(dense.destep.entries.chunks.len() >= 60);
        assert!(dscratch.destep.entries.tail.len() < QUEUE_CHUNK);
        for (a, b) in dense.destep.entries.chunks.iter().zip(dscratch.destep.entries.chunks.iter()) {
            assert!(Arc::ptr_eq(a, b));
        }
    }
}
