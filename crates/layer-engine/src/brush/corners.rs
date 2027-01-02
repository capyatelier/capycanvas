use super::taper::ContactRecord;
use layer_core::{BrushExecution, BrushSnapshot, BrushTip, Point};
use layer_render::Dab;
use std::{collections::VecDeque, sync::Arc};

const BEFORE: f64 = 2.0;
const CORE: f64 = 0.3;
const LOW: f64 = 0.5;
const HIGH: f64 = 0.65;
const MAX_REACH: f64 = 4.0;
const SETTLE: f64 = 1.0;
const READY: f64 = 0.95;
const FLOOR: f64 = 5.0;
const LEAST: f64 = 0.35;
const MERGE: f64 = 0.05;
const ROOM: f64 = 0.75;
const WAIT: f64 = 4.0;
const KEEP: f64 = 8.0;
const MIN_RADIUS: f64 = 0.005;
const LEAST_STEP: f64 = 1e-3;

pub fn can_sharpen(brush: &BrushSnapshot) -> bool {
    brush.execution == BrushExecution::Dry && brush.transport.is_none()
        && brush.tip == BrushTip::AnalyticEllipse && brush.aspect == 1.0
        && brush.contact.is_some_and(|c| c.dry.is_none() && !c.rectangular && !c.has_strands() && c.paper == 0.0)
}
pub(crate) fn sharpens(brush: &BrushSnapshot) -> bool { can_sharpen(brush) && brush.corner_sharpness > 0.0 }
pub(crate) fn is_corner_dab(dab: &Dab) -> bool { dab.motion != [0.0; 2] && dab.previous_contact[2] == dab.contact[2] }

fn vector(a: Point, b: Point) -> [f64; 2] { [f64::from(b.x) - f64::from(a.x), f64::from(b.y) - f64::from(a.y)] }
fn length(v: [f64; 2]) -> f64 { v[0].hypot(v[1]) }
fn unit(v: [f64; 2]) -> [f64; 2] { let n = length(v).max(1e-12); [v[0] / n, v[1] / n] }
fn visible(dab: &Dab) -> f64 { 0.5 + 0.5 * f64::from(dab.hardness).clamp(0.0, 1.0) }
fn width(dab: &Dab) -> f64 { f64::from(dab.radii[0]) * visible(dab) }
fn smooth(x: f64) -> f64 { let t = x.clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }
fn cross(a: [f64; 2], b: [f64; 2]) -> f64 { a[0] * b[1] - a[1] * b[0] }
fn dot(a: [f64; 2], b: [f64; 2]) -> f64 { a[0] * b[0] + a[1] * b[1] }

pub(super) fn bullet(far: f64, sharpness: f64) -> [[f64; 2]; 4] {
    let (tip, round) = (1.0 + sharpness * (far - 1.0), (1.0 - sharpness) / (1.0 + sharpness * far));
    std::array::from_fn(|i| {
        let left = (1.0 - i as f64 / 3.0).powi(2);
        let along = 1.0 - left;
        [along * (tip - round), (left * left + 2.0 * tip * round * along * left + round * round * along * along).sqrt()]
    })
}

#[derive(Clone, Copy, Debug)]
struct Vertex { dab: Dab, record: Option<ContactRecord>, at: f64, turn: f64, anchor: Point }

#[derive(Clone, Copy, Debug)]
pub(super) struct CornerPoint {
    pub(super) dab: Dab,
    pub(super) record: Option<ContactRecord>,
    corner: [f64; 2],
    shift: [f64; 2],
    out: [f64; 2],
    circles: [[f64; 2]; 4],
}

impl CornerPoint {
    pub(super) fn push_dabs(&self, scale: f64, pressure: Option<f32>, mut push: impl FnMut(Dab) -> bool) {
        let full = f64::from(self.dab.radii[0]) * scale;
        let size = full * visible(&self.dab);
        if !size.is_finite() || size <= 0.0 { return; }
        let base = [self.corner[0] + self.shift[0] * scale, self.corner[1] + self.shift[1] * scale];
        let mut template = self.dab;
        if let Some(p) = pressure { template.contact[0] = p; }
        let circle = |i: usize| {
            let [along, radius] = self.circles[i];
            (Point { x: (base[0] + self.out[0] * along * size) as f32, y: (base[1] + self.out[1] * along * size) as f32 },
                (radius * full).max(MIN_RADIUS) as f32)
        };
        let mut prev = (Point { x: self.corner[0] as f32, y: self.corner[1] as f32 }, full.max(MIN_RADIUS) as f32);
        for i in 0..4 {
            let next = circle(i);
            let motion = [next.0.x - prev.0.x, next.0.y - prev.0.y];
            if f64::from(motion[0].hypot(motion[1])) > LEAST_STEP * full {
                let dab = Dab {
                    center: next.0, radii: [next.1; 2], motion,
                    previous: [prev.1, prev.1, template.rotation[0], template.rotation[1]],
                    previous_contact: template.contact, ..template
                };
                if !push(dab) { return; }
                prev = next;
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Corners { path: Arc<VecDeque<Vertex>>, settled: f64 }

impl Corners {
    pub(super) fn append(&mut self, dab: Dab, record: Option<ContactRecord>, live_flat: bool, slider: f64, out: &mut Vec<CornerPoint>) {
        if live_flat && (dab.radii[0] - dab.radii[1]).abs() > 1e-4 * dab.radii[0].max(dab.radii[1]) {
            self.finish(slider, out);
            Arc::make_mut(&mut self.path).clear();
            self.settled = 0.0;
            return;
        }
        let wide = width(&dab);
        if self.path.is_empty() {
            Arc::make_mut(&mut self.path).push_back(Vertex { dab, record, at: 0.0, turn: 0.0, anchor: dab.center });
            return;
        }
        let path = Arc::make_mut(&mut self.path);
        let mut anchor = dab.center;
        if path.len() > 1 && length(vector(path.back().unwrap().anchor, dab.center)) < MERGE * wide.max(FLOOR) {
            anchor = path.back().unwrap().anchor;
            path.pop_back();
            path.back_mut().unwrap().turn = 0.0;
        }
        let last = *path.back().unwrap();
        let step = vector(last.dab.center, dab.center);
        let dist = length(step);
        if dist < 1e-3 {
            let back = path.back_mut().unwrap();
            if dab.radii[0] > back.dab.radii[0] {
                back.dab.radii = [dab.radii[0]; 2];
                back.dab.contact = dab.contact;
                back.record = record;
            }
            return;
        }
        if path.len() > 1 {
            let prior = vector(path[path.len() - 2].dab.center, last.dab.center);
            path.back_mut().unwrap().turn = cross(prior, step).atan2(dot(prior, step));
        }
        path.push_back(Vertex { dab, record, at: last.at + dist, turn: 0.0, anchor });
        self.scan(false, slider, out);
        let limit = (last.at + dist - KEEP * wide.max(FLOOR)).min(self.settled);
        let path = Arc::make_mut(&mut self.path);
        while path.len() > 3 && path[1].at < limit { path.pop_front(); }
    }

    pub(super) fn finish(&mut self, slider: f64, out: &mut Vec<CornerPoint>) { self.scan(true, slider, out); }

    fn sum(&self, from: f64, to: f64, abs: bool) -> f64 {
        self.path.iter().skip_while(|v| v.at < from).take_while(|v| v.at <= to)
            .map(|v| if abs { v.turn.abs() } else { v.turn }).sum()
    }

    fn sample(&self, at: f64) -> ([f64; 2], f64) {
        let next = self.path.partition_point(|v| v.at < at).clamp(1, self.path.len() - 1);
        let (a, b) = (&self.path[next - 1], &self.path[next]);
        let t = ((at - a.at) / (b.at - a.at).max(1e-12)).clamp(0.0, 1.0);
        let d = vector(a.dab.center, b.dab.center);
        ([f64::from(a.dab.center.x) + d[0] * t, f64::from(a.dab.center.y) + d[1] * t],
            width(&a.dab) * (1.0 - t) + width(&b.dab) * t)
    }

    fn straight(&self, at: f64, side: f64, radius: f64, room: f64) -> f64 {
        let bent = |away: f64| {
            let (near, far) = (at + side * radius, at + side * away);
            self.sum(near.min(far), near.max(far), true) >= LEAST
        };
        self.path.iter().map(|v| (v.at - at) * side)
            .filter(|away| (radius..BEFORE * radius).contains(away) && bent(*away))
            .fold(BEFORE * radius, f64::min).min(room)
    }

    fn leg(&self, from: f64, to: f64) -> ([f64; 2], f64) {
        let ((a, wa), (b, wb)) = (self.sample(from), self.sample(to));
        let run = [b[0] - a[0], b[1] - a[1]];
        (unit(run), ((wa - wb) / length(run).max(1e-9)).clamp(-0.98, 0.98))
    }

    fn scan(&mut self, end: bool, slider: f64, out: &mut Vec<CornerPoint>) {
        let Some((start, head)) = self.path.front().zip(self.path.back()).map(|(a, b)| (a.at, b.at)) else { return; };
        loop {
            let mut best: Option<(usize, f64, f64)> = None;
            for (i, v) in self.path.iter().enumerate() {
                if v.at <= self.settled || v.turn == 0.0 { continue; }
                let radius = width(&v.dab).max(FLOOR);
                if best.is_some_and(|(_, _, at)| v.at > at + radius) { break; }
                let core = self.sum(v.at - CORE * radius, v.at + CORE * radius, false).abs();
                if core >= LEAST
                    && best.is_none_or(|(bi, most, _)| core > most + 1e-6 || (core > most - 1e-6 && v.turn.abs() > self.path[bi].turn.abs()))
                { best = Some((i, core, v.at)); }
            }
            let Some((i, core, at)) = best else {
                self.settled = self.settled.max(head - WAIT * width(&self.path.back().unwrap().dab).max(FLOOR));
                return;
            };
            let vertex = self.path[i];
            let radius = width(&vertex.dab).max(FLOOR);
            if !end && head - at < WAIT * radius { return; }
            if let Some(point) = self.point_for(vertex, core, at - start, head - at, radius, slider) {
                out.push(point);
            }
            self.settled = at + SETTLE * radius;
        }
    }

    fn point_for(&self, vertex: Vertex, core: f64, behind: f64, ahead: f64, radius: f64, slider: f64) -> Option<CornerPoint> {
        let (behind_near, ahead_near) = (behind.min(radius), ahead.min(radius));
        let total = self.sum(vertex.at - BEFORE * radius, vertex.at + ahead_near, true).max(core);
        let sharp = smooth((core / total - LOW) / (HIGH - LOW));
        if sharp <= 0.0 { return None; }
        let (corner, size) = (self.sample(vertex.at).0, width(&vertex.dab));
        let away = |s: f64| { let p = self.sample(s).0; length([p[0] - corner[0], p[1] - corner[1]]) / radius };
        let weight = sharp * smooth(away(vertex.at + ahead_near) / READY) * smooth(away(vertex.at - behind_near) / READY);
        if weight <= 0.0 || size <= 0.0 { return None; }
        let (back, on) = (self.straight(vertex.at, -1.0, radius, behind), self.straight(vertex.at, 1.0, radius, ahead));
        let (before, after) = (vertex.at - back * 0.5, vertex.at + on * 0.5);
        let ((into, slope_in), (from, slope_out)) = (self.leg(vertex.at - back, before), self.leg(after, vertex.at + on));
        let weight = weight * smooth((1.0 - slope_in.abs().max(slope_out.abs())) / 0.3);
        if weight * slider <= 0.0 { return None; }
        let bisector = unit([into[0] - from[0], into[1] - from[1]]);
        let outer = |along: [f64; 2], slope: f64| {
            let s = [-along[1], along[0]];
            let side = if dot(s, bisector) < 0.0 { [-s[0], -s[1]] } else { s };
            let rise = (1.0 - slope * slope).sqrt();
            [along[0] * slope + side[0] * rise, along[1] * slope + side[1] * rise]
        };
        let (first, second) = (outer(into, slope_in), outer(from, slope_out));
        let sum = [first[0] + second[0], first[1] + second[1]];
        let out = if dot(sum, bisector) > 1e-6 { unit(sum) } else { bisector };
        let edge = |n: [f64; 2], at: f64| { let (p, w) = self.sample(at); dot(n, p) + w - size };
        let (left, right, spread) = (edge(first, before), edge(second, after), cross(first, second));
        let shift = if spread.abs() < 1e-6 { [0.0; 2] } else {
            [(left * second[1] - right * first[1]) / spread - corner[0], (right * first[0] - left * second[0]) / spread - corner[1]]
        };
        let limit = (0.5 * size / length(shift).max(1e-12)).min(1.0)
            * weight * smooth(spread.abs() / 0.2) * (slider / 0.25).min(1.0);
        let shift = [shift[0] * limit, shift[1] * limit];
        let far = (1.0 / (length(sum) * 0.5).max(1e-6)).min(MAX_REACH - length(shift) / size).max(1.0 + 1e-6);
        let sharpness = (slider * weight).min(ROOM * behind.min(ahead) / (radius * (far - 1.0)));
        (sharpness > 0.0).then(|| CornerPoint {
            dab: vertex.dab, record: vertex.record, corner, shift, out, circles: bullet(far, sharpness),
        })
    }
}
