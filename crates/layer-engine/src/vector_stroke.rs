use crate::input::{StrokeBuilder, to_stroke_point};
use crate::feedback::{PredictionState, PreviewTip, TipInput, finalized_count, tip_times};
use crate::{CanvasEngine, DabGenerator, InstantFeedbackConfig, PenEvent, PenPhase, PressureCurve, SampleFlags, ViewTransform};
use crate::brush::tapers;
use layer_core::authored::{Affine64, vector::{Anchor, AnchorKind, InkStop, PathGeometry, Subpath, WidthKnot, WidthProfile}};
use layer_core::{BrushSnapshot, RulerConstraint, StrokeId, StrokePoint};
use layer_render::{CanvasRenderer, Dab};
use std::collections::BTreeMap;

pub mod correct_line;
mod path_simplify;
pub use path_simplify::PathSimplify;

pub type Sample = ([f64; 2], f64);

type PaintSample = ([f32; 4], f32);

fn raw_paint(b: &BrushSnapshot) -> PaintSample { let [r, g, c, a] = b.color_rgba_linear; ([r, g, c, a.clamp(0., 1.)], b.flow.clamp(0., 1.)) }
fn lerp_paint(a: PaintSample, b: PaintSample, u: f32) -> PaintSample {
    let u = u.clamp(0., 1.);
    (std::array::from_fn(|i| a.0[i] + (b.0[i] - a.0[i]) * u), a.1 + (b.1 - a.1) * u)
}

pub struct VectorStroke {
    brush: BrushSnapshot,
    generator: DabGenerator,
    ordered_context: Option<layer_core::OrderedStrokeContext>,
    curve: PressureCurve,
    offset: [f32; 2],
    ruler: Option<RulerConstraint>,
    curve_tol_doc: f64,
    builder: StrokeBuilder,
    ink_changes: Vec<(u32, layer_core::StrokeInk)>,
    down_paint: PaintSample,
    down_opacity: f32,
    paint_changes: Vec<(u32, PaintSample)>,
    paint_revision: u64,
    max_diameter: f32,
    finalized: usize,
    estimates: BTreeMap<(u64, u64), (Vec<usize>, ViewTransform, bool)>,
    tip: PreviewTip,
    feedback: InstantFeedbackConfig,
    surface: [f32; 6],
    dabs: Vec<Dab>,
    fit: LineFit,
    id: u64,
}
impl VectorStroke {
    fn new(id: u64, mut brush: BrushSnapshot, curve: PressureCurve, offset: [f64; 2], feedback: InstantFeedbackConfig, surface: [f32; 6], tolerance: f64) -> Self {
        brush.corner_sharpness = 0.0;
        let mut generator = DabGenerator::new(layer_core::color::RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(id), &brush);
        let fit = LineFit::new(tolerance, (tolerance * 8.).max(f64::from(brush.diameter) * 0.5));
        let (max_diameter, down_paint, down_opacity) = (brush.diameter, raw_paint(&brush), brush.opacity.clamp(0., 1.));
        Self { brush, generator, ordered_context: None, curve, offset: offset.map(|v| v as f32), ruler: None, curve_tol_doc: layer_core::CURVE_FILL_TOLERANCE_PX, builder: StrokeBuilder::default(), ink_changes: Vec::new(), down_paint, down_opacity, paint_changes: Vec::new(), paint_revision: 0, max_diameter, finalized: 0, estimates: BTreeMap::new(),
            tip: PreviewTip::default(), feedback, surface, dabs: Vec::new(), fit, id }
    }
    pub fn brush(&self) -> &BrushSnapshot { &self.brush }
    pub fn max_diameter(&self) -> f32 { self.max_diameter }
    pub fn paint_revision(&self) -> u64 { self.paint_revision }
    pub fn ruler(&self) -> Option<RulerConstraint> { self.ruler }
    pub fn corrects(&self, event: &PenEvent) -> bool {
        event.flags.contains(SampleFlags::CORRECTION) && self.estimates.contains_key(&(event.device_id, event.sequence))
    }
    fn push(&mut self, event: PenEvent, transform: ViewTransform, step: Option<crate::input::CurveStep>, ink: Option<layer_core::StrokeInk>) -> bool {
        let position = step.map_or_else(|| transform.map(event.surface_position), |s| s.position);
        if !position.x.is_finite() || !position.y.is_finite() || self.builder.real_points().len() >= crate::canvas::MAX_CONTACT_POINTS { return false; }
        let prev_len = self.builder.real_points().len();
        if event.phase == PenPhase::Down {
            self.builder.begin(event, transform, self.curve.clone(), Default::default(), step);
        } else {
            self.builder.push(event, transform, self.curve.clone(), step);
        }
        if event.flags.contains(SampleFlags::PREDICTED) { return !self.builder.predicted_points().is_empty(); }
        let len = self.builder.real_points().len();
        if len == 0 { return false; }
        if matches!(event.phase, PenPhase::Move | PenPhase::Up)
            && !event.flags.contains(SampleFlags::CORRECTION)
            && len > prev_len
            && prev_len > 0
            && let Some(raw) = ink
        {
            if raw.diameter.is_finite() {
                let (lower, upper) = self.brush.size_bounds_for(raw.diameter);
                let mut next = layer_core::StrokeInk::from_brush(&self.brush);
                next.diameter = raw.diameter.clamp(lower, upper).clamp(0.01, layer_core::MAX_BRUSH_DIAMETER);
                if crate::canvas::append_ink_change(&mut self.ink_changes, &self.builder, prev_len, len, &self.brush, next, layer_core::color::RgbSpace::Srgb) {
                    self.max_diameter = self.max_diameter.max(next.diameter);
                }
            }
            let cur = self.paint_changes.last().map_or(self.down_paint, |&(_, v)| v);
            let rgba = if raw.color.iter().all(|v| v.is_finite()) { [raw.color[0], raw.color[1], raw.color[2], raw.color[3].clamp(0., 1.)] } else { cur.0 };
            let flow = if raw.flow.is_finite() { raw.flow.clamp(0., 1.) } else { cur.1 };
            if crate::canvas::append_change_with(&mut self.paint_changes, prev_len, len, self.down_paint, (rgba, flow), lerp_paint, |i| self.builder.filled_fraction(i).unwrap_or(0.)) {
                self.paint_revision = self.paint_revision.wrapping_add(1);
            }
        }
        if self.feedback.enabled { self.tip.prediction.observe(event); }
        if event.flags.contains(SampleFlags::ESTIMATED) {
            let curved = self.ordered_context.is_some_and(|ctx| ctx.guided);
            let entry = self.estimates.entry((event.device_id, event.sequence)).or_insert_with(|| (Vec::new(), transform, curved));
            entry.0.extend(if event.phase == PenPhase::Down { 0..len } else { prev_len..len });
        }
        self.finalize();
        true
    }
    fn finalize(&mut self) {
        let real = self.builder.real_points();
        let count = if self.feedback.enabled { finalized_count(real, self.finalized) } else { real.len() };
        let ending = count == real.len() && self.builder.ending();
        self.generator.append_points_with_ink_checked(
            &real[self.finalized..count],
            self.finalized,
            &self.ink_changes,
            &[],
            &self.brush,
            ending,
            &mut self.dabs,
            |_, _| true,
        );
        self.finalized = count;
    }
    fn correct(&mut self, event: PenEvent) -> bool {
        let key = (event.device_id, event.sequence);
        let Some((indices, transform, curved)) = self.estimates.get(&key) else { return false };
        let corrected = to_stroke_point(event, *transform, self.curve.clone(), 0);
        let (changed, moved) = if *curved {
            (self.builder.correct_curved(indices, 0, corrected, |_, _| {}).0, false)
        } else {
            let (mut changed, mut moved) = (false, false);
            for &index in indices {
                let point = StrokePoint { elapsed_micros: self.builder.real_points()[index].elapsed_micros, ..corrected };
                changed |= self.builder.real_points()[index] != point;
                moved |= self.builder.replace_real(index, point);
            }
            (changed, moved)
        };
        if !event.flags.contains(SampleFlags::ESTIMATED) { self.estimates.remove(&key); }
        if moved { self.tip.prediction = PredictionState::default(); if !self.paint_changes.is_empty() { self.paint_revision = self.paint_revision.wrapping_add(1); } }
        if changed {
            if let Some(ctx) = self.ordered_context { self.generator.reset_for_stroke_with_context(StrokeId(self.id), &self.brush, ctx); }
            else { self.generator.reset_for_stroke(StrokeId(self.id), &self.brush); }
            self.dabs.clear();
            self.finalized = 0;
            self.finalize();
            self.fit.extend(&samples(self.dabs.iter()));
        }
        changed
    }
    pub fn preview(&mut self, timestamp_ns: Option<u64>, presentation_timestamp_ns: Option<u64>) -> Vec<Sample> {
        let mut tail = Vec::new();
        if let Some(latest) = self.builder.real_points().last().copied() {
            let builder = &self.builder;
            let (now, requested) = tip_times(
                self.feedback,
                latest,
                |timestamp| {
                    builder
                        .elapsed_micros_at(timestamp)
                        .unwrap_or(latest.elapsed_micros)
                },
                timestamp_ns,
                presentation_timestamp_ns,
            );
            let real = builder.real_points();
            let shift = layer_core::Point { x: -self.offset[0], y: -self.offset[1] };
            let curve = self.ruler.and_then(|r| r.curve().map(|c| (c.translated(shift), r.progress(), self.curve_tol_doc)));
            self.tip.build(
                &self.generator,
                TipInput {
                    real,
                    pending: &real[self.finalized..],
                    ink_changes: &self.ink_changes,
                    platform: builder.predicted_points(),
                    brush: &self.brush,
                    feedback: self.feedback,
                    transform: self.surface,
                    now,
                    requested,
                    ending: builder.ending().then_some(latest.elapsed_micros),
                    boundary: false,
                    held: None,
                    landing: None,
                    curve,
                },
                0,
                &mut tail,
            );
        }
        let mut shown = samples(self.dabs.iter());
        self.fit.advance(&shown, FRAME_WORK);
        extend_samples(&mut shown, &tail);
        shown
    }
    pub fn fitted(&self) -> Option<(PathGeometry, Option<WidthProfile>, f64)> { self.fit.fitted(&self.samples()) }
    pub fn ink_stops(&self, geometry: &PathGeometry, preview: bool) -> Option<Vec<InkStop>> {
        let real = self.builder.real_points();
        if self.paint_changes.is_empty() || real.is_empty() { return None; }
        let pt = |p: StrokePoint| [f64::from(p.position.x), f64::from(p.position.y)];
        let (mut dist, mut prev, mut ci, mut events) = (0., pt(real[0]), 0usize, Vec::with_capacity(self.paint_changes.len()));
        for (i, &p) in real.iter().enumerate() {
            let q = pt(p);
            if i > 0 { dist += distance(prev, q); prev = q; }
            if ci < self.paint_changes.len() && self.paint_changes[ci].0 as usize == i { events.push((dist, q, self.paint_changes[ci].1)); ci += 1; }
        }
        let last_paint = self.paint_changes.last().unwrap().1;
        let to_stop = |segment: u32, t: f32, p: PaintSample| InkStop { segment, t: t + 0., rgba: [p.0[0], p.0[1], p.0[2], (p.0[3] * self.down_opacity).clamp(0., 1.)], flow: p.1 };
        let subpath = geometry.subpaths().first()?;
        let segs = subpath.segment_count();
        let Some(curve) = (segs > 0 && dist > 1e-9).then(|| correct_line::SubpathCurve::from_subpath(subpath, 0, 0, segs as u32, Affine64::default())).flatten() else {
            return Some(vec![to_stop(0, 0., last_paint)]);
        };
        let reach = (18. / f64::from(self.surface[0].hypot(self.surface[1]).max(1e-6))).max(3. * dist / (real.len().saturating_sub(1).max(1)) as f64);
        let track = |guess: f64, q: [f64; 2]| curve.track_along(guess, q, reach, reach).map_or(guess, |s| guess + curve.signed_arc_diff(guess, s));
        let end_s = if preview { track(dist.min(curve.total_len), pt(*real.last().unwrap())).clamp(0., curve.total_len) } else { curve.total_len };
        let (mut stops, mut floor_s) = (Vec::with_capacity(events.len() + 2), 0.);
        let push = |stops: &mut Vec<InkStop>, seg: u32, t: f32, p: PaintSample| {
            let next = to_stop(seg, t, p);
            if let Some(last) = stops.last_mut() && last.segment == seg && last.t == next.t { *last = next; } else { stops.push(next); }
        };
        push(&mut stops, 0, 0., self.down_paint);
        for (d, q, paint) in events {
            floor_s = track((d / dist) * end_s, q).clamp(floor_s, end_s);
            let (seg, t) = if floor_s <= 0. { (0, 0.) } else if floor_s >= curve.total_len { ((segs - 1) as u32, 1.) } else {
                let (seg, raw_t) = curve.seg_t_of(floor_s);
                let t = if subpath.segment(seg).is_line() && raw_t > 0. && raw_t < 1. { 0.5 - ((1. - 2. * raw_t).clamp(-1., 1.).asin() / 3.).sin() } else { raw_t };
                (seg as u32, (t.clamp(0., 1.) as f32) + 0.)
            };
            push(&mut stops, seg, t, paint);
        }
        push(&mut stops, (segs - 1) as u32, 1., last_paint);
        Some(stops)
    }
    pub fn samples(&self) -> Vec<Sample> {
        if tapers(&self.brush) && !self.builder.real_points().is_empty()
            && let Ok(mut stroke) = layer_core::Stroke::new_with_ink(
                StrokeId(self.id),
                layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(0)),
                layer_core::StrokeTool::Brush, self.brush.clone(), self.builder.real_points().to_vec(),
                (!self.ink_changes.is_empty()).then(|| self.ink_changes.as_slice().into()),
            ) {
            let mut dabs = Vec::new();
            stroke.ordered_context = self.ordered_context;
            stroke.pen_up = self.builder.ending();
            DabGenerator::generate(&stroke, layer_core::color::RgbSpace::Srgb, &mut dabs);
            return samples(dabs.iter());
        }
        let mut tail = Vec::new();
        let mut generator = self.generator.clone();
        generator.append_points_with_ink_checked(
            &self.builder.real_points()[self.finalized..],
            self.finalized,
            &self.ink_changes,
            &[],
            &self.brush,
            self.builder.ending(),
            &mut tail,
            |_, _| true,
        );
        generator.finish(&self.brush, &mut tail);
        samples(self.dabs.iter().chain(&tail))
    }
}

impl<B: CanvasRenderer> CanvasEngine<B> {
    fn push_vector_event(stroke: &mut VectorStroke, event: PenEvent, mut transform: ViewTransform, ruler: Option<RulerConstraint>, step: Option<crate::input::CurveStep>, ink: Option<layer_core::StrokeInk>) -> bool {
        stroke.ruler = ruler;
        if let Some(s) = step {
            stroke.curve_tol_doc = s.fill.map_or_else(|| layer_core::CURVE_FILL_TOLERANCE_PX * f64::from(transform.surface_to_document[0].hypot(transform.surface_to_document[1]).max(1e-6)), |(_, _, _, tol)| tol);
        }
        transform.surface_to_document[4] -= stroke.offset[0];
        transform.surface_to_document[5] -= stroke.offset[1];
        stroke.push(event, transform, step.map(|s| s.translated(layer_core::Point { x: -stroke.offset[0], y: -stroke.offset[1] })), ink)
    }
    pub fn begin_vector_stroke(&mut self, id: u64, event: PenEvent, offset: [f64; 2], tolerance: f64) -> VectorStroke {
        self.begin_vector_stroke_inner(id, event, offset, tolerance, None)
    }
    pub fn begin_vector_stroke_with(&mut self, id: u64, event: PenEvent, offset: [f64; 2], tolerance: f64, down: &crate::ContactSettings) -> VectorStroke {
        self.begin_vector_stroke_inner(id, event, offset, tolerance, Some(down))
    }
    fn begin_vector_stroke_inner(&mut self, id: u64, event: PenEvent, offset: [f64; 2], tolerance: f64, down: Option<&crate::ContactSettings>) -> VectorStroke {
        let mut transform = self.event_transform(&event);
        let (snap, guide, scale, fb) = { let s = down.unwrap_or_else(|| self.contact_settings_ref()); (s.ruler_snapping, s.active_guide, s.display_scale, s.instant_feedback) };
        let (ruler, step) = self.snap_to_ruler_with(&event, &mut transform, None, snap, guide, scale);
        let guided = ruler.is_some_and(|r| r.is_curved());
        let s = down.unwrap_or_else(|| self.contact_settings_ref());
        let (down_paint, down_opacity) = (raw_paint(&s.brush), s.brush.opacity.clamp(0., 1.));
        let brush = self.stroke_brush_with(&s.brush, &event, guided);
        let mut stroke = VectorStroke::new(id, brush, s.pressure.clone(), offset, fb, self.view().document_to_surface, tolerance);
        (stroke.down_paint, stroke.down_opacity) = (down_paint, down_opacity);
        if event.flags.contains(SampleFlags::EXACT) || guided {
            let mut ctx = layer_core::OrderedStrokeContext::for_view(true, stroke.brush.stabilization.input_scale, 1.0);
            (ctx.exact, ctx.guided) = (event.flags.contains(SampleFlags::EXACT), guided);
            stroke.ordered_context = Some(ctx);
            stroke.generator.reset_for_stroke_with_context(StrokeId(id), &stroke.brush, ctx);
        }
        Self::push_vector_event(&mut stroke, event, transform, ruler, step, None);
        stroke
    }
    pub fn push_vector_stroke(&mut self, stroke: &mut VectorStroke, event: PenEvent) -> bool {
        self.push_vector_stroke_with(stroke, event, None)
    }
    pub fn push_vector_stroke_with(&mut self, stroke: &mut VectorStroke, event: PenEvent, ink: Option<layer_core::StrokeInk>) -> bool {
        if event.flags.contains(SampleFlags::CORRECTION) { return stroke.correct(event); }
        if !matches!(event.phase, PenPhase::Down | PenPhase::Move | PenPhase::Up) { return false; }
        let mut transform = self.event_transform(&event);
        let (ruler, step) = self.snap_to_ruler(&event, &mut transform, stroke.ruler);
        Self::push_vector_event(stroke, event, transform, ruler, step, ink)
    }
}

pub(crate) fn samples<'a>(dabs: impl Iterator<Item = &'a Dab>) -> Vec<Sample> {
    let mut out: Vec<Sample> = Vec::new();
    extend_samples(&mut out, dabs);
    out
}
fn extend_samples<'a>(out: &mut Vec<Sample>, dabs: impl IntoIterator<Item = &'a Dab>) {
    for dab in dabs {
        let sample = ([f64::from(dab.center.x), f64::from(dab.center.y)], f64::from(dab.radii[0].max(0.)));
        if let Some(last) = out.last_mut() && distance(last.0, sample.0) < 1e-6 { *last = sample; continue; }
        out.push(sample);
    }
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] { [a[0] - b[0], a[1] - b[1]] }
fn add(a: [f64; 2], b: [f64; 2]) -> [f64; 2] { [a[0] + b[0], a[1] + b[1]] }
fn scale(a: [f64; 2], s: f64) -> [f64; 2] { [a[0] * s, a[1] * s] }
fn dot(a: [f64; 2], b: [f64; 2]) -> f64 { a[0] * b[0] + a[1] * b[1] }
fn distance(a: [f64; 2], b: [f64; 2]) -> f64 { let d = sub(a, b); dot(d, d).sqrt() }
fn unit(v: [f64; 2]) -> [f64; 2] { let l = dot(v, v).sqrt(); if l > 1e-12 { scale(v, 1. / l) } else { [0.; 2] } }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase { Turn, Samples, Fit, Anchors, Done }

pub struct PolylineFit {
    points: Vec<[f64; 2]>,
    closed: bool,
    fit: LineFit,
    cursor: usize,
    first: usize,
    turn: f64,
    phase: Phase,
    anchors: Vec<Anchor>,
    result: Option<Subpath>,
}
impl PolylineFit {
    pub fn new(mut points: Vec<[f64; 2]>, tolerance: f64, closed: bool) -> Self {
        if closed && points.first() == points.last() { points.pop(); }
        let invalid = !tolerance.is_finite() || tolerance <= 0. || points.len() < if closed { 3 } else { 2 };
        Self { points, closed, fit: LineFit::new(tolerance, tolerance * 8.), cursor: 0, first: 0, turn: f64::INFINITY,
            phase: if invalid { Phase::Done } else { Phase::Turn }, anchors: Vec::new(), result: None }
    }
    pub fn advance(&mut self, mut quota: usize) -> bool {
        while quota > 0 {
            match self.phase {
                Phase::Turn => {
                    quota -= 1;
                    let n = self.points.len();
                    let i = self.cursor;
                    if !self.points[i].iter().all(|v| v.is_finite()) { self.phase = Phase::Done; return true; }
                    if self.closed {
                        let a = unit(sub(self.points[i], self.points[(i + n - 1) % n]));
                        let b = unit(sub(self.points[(i + 1) % n], self.points[i]));
                        let turn = dot(a, b);
                        if turn < self.turn { self.turn = turn; self.first = i; }
                    }
                    self.cursor += 1;
                    if self.cursor == n { self.phase = Phase::Samples; self.cursor = 0; }
                }
                Phase::Samples => {
                    quota -= 1;
                    let n = self.points.len();
                    let point = self.points[(self.first + self.cursor) % n];
                    self.fit.push_sample((point, 1.));
                    self.cursor += 1;
                    if self.cursor == n + usize::from(self.closed) {
                        if self.closed && let Some(last) = self.fit.kept.last_mut() { last.0 = self.points[self.first]; *self.fit.points.last_mut().unwrap() = last.0; }
                        if self.fit.kept.len() < 2 { self.phase = Phase::Done; return true; }
                        self.phase = Phase::Fit;
                    }
                }
                Phase::Fit => {
                    let (ready, spent) = self.fit.prepare(false, quota);
                    quota = quota.saturating_sub(spent);
                    if !ready { break; }
                    quota = quota.saturating_sub(self.fit.progress(false, quota));
                    if self.fit.pieces.last().is_none_or(|piece| piece.end + 1 != self.fit.kept.len()) { break; }
                    self.phase = Phase::Anchors; self.cursor = 0;
                }
                Phase::Anchors => {
                    quota -= 1;
                    self.fit.push_anchors(self.cursor, &mut self.anchors);
                    self.cursor += 1;
                    if self.cursor == self.fit.pieces.len() {
                        if self.closed {
                            let last = self.anchors.pop().unwrap();
                            let first = &mut self.anchors[0];
                            *first = Anchor::new(first.point(), last.in_handle(), first.out_handle(), first.kind);
                        }
                        if self.anchors.len() >= 2 { self.result = Some(Subpath::new(&self.anchors, self.closed)); }
                        self.phase = Phase::Done; return true;
                    }
                }
                Phase::Done => return true,
            }
        }
        self.phase == Phase::Done
    }
    pub fn take(&mut self) -> Option<Subpath> { self.result.take() }
}

pub fn polyline(samples: &[Sample]) -> Option<(PathGeometry, Option<WidthProfile>, f64)> {
    let half = samples.iter().map(|s| s.1).fold(0., f64::max);
    if samples.is_empty() || half <= 0. { return None; }
    let anchors: Vec<Anchor> = samples.iter().map(|s| Anchor::corner(s.0)).collect();
    let geometry = PathGeometry::new(vec![Subpath::new(&anchors, false)]).ok()?;
    let segments = samples.len().saturating_sub(1).max(1);
    let knots = samples.iter().enumerate().map(|(i, s)| {
        let (segment, t) = if i < segments { (i as u32, 0.) } else { ((segments - 1) as u32, 1.) };
        WidthKnot::new(segment, t, s.1 / half, s.1 / half)
    }).collect();
    Some((geometry, WidthProfile::new(knots).ok(), half * 2.))
}

struct Segment { cubic: [[f64; 2]; 4], u: Vec<f64>, error: f64 }

fn chord_parameters(points: &[[f64; 2]]) -> Vec<f64> {
    let mut u = vec![0.; points.len()];
    for i in 1..points.len() { u[i] = u[i - 1] + distance(points[i], points[i - 1]); }
    let total = *u.last().unwrap();
    if total > 0. { for v in &mut u { *v /= total; } }
    u
}
fn bezier(c: &[[f64; 2]; 4], t: f64) -> [f64; 2] {
    let s = 1. - t;
    let [a, b, c2, d] = [s * s * s, 3. * s * s * t, 3. * s * t * t, t * t * t];
    std::array::from_fn(|i| a * c[0][i] + b * c[1][i] + c2 * c[2][i] + d * c[3][i])
}
fn solve<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> Option<[f64; N]> {
    let scale = a.iter().enumerate().map(|(i, row)| row[i].abs()).fold(0., f64::max);
    for column in 0..N {
        let pivot = (column..N).max_by(|&i, &j| a[i][column].abs().total_cmp(&a[j][column].abs()))?;
        if a[pivot][column].abs() <= scale * 1e-12 { return None; }
        a.swap(column, pivot);
        b.swap(column, pivot);
        let (pivot_row, pivot_value) = (a[column], b[column]);
        for (row, value) in a.iter_mut().zip(b.iter_mut()).skip(column + 1) {
            let f = row[column] / pivot_row[column];
            for (entry, pivot) in row.iter_mut().zip(pivot_row).skip(column) { *entry -= f * pivot; }
            *value -= f * pivot_value;
        }
    }
    let mut x = [0.; N];
    for row in (0..N).rev() { x[row] = (b[row] - (row + 1..N).map(|k| a[row][k] * x[k]).sum::<f64>()) / a[row][row]; }
    Some(x)
}
fn least_squares(points: &[[f64; 2]], u: &[f64], weights: &[f64], left: Option<[f64; 2]>, right: Option<[f64; 2]>) -> Option<[[f64; 2]; 4]> {
    let (first, last) = (points[0], points[points.len() - 1]);
    let n = 2 + usize::from(left.is_none()) + usize::from(right.is_none());
    let mut normal = [[0.; 4]; 4];
    let mut rhs = [0.; 4];
    for ((p, &t), &weight) in points.iter().zip(u).zip(weights) {
        let s = 1. - t;
        let (b1, b2) = (3. * s * s * t, 3. * s * t * t);
        let mut fixed = add(scale(first, s * s * s), scale(last, t * t * t));
        let mut columns = [[0.; 2]; 4];
        let mut k = 0;
        match left {
            Some(d) => { fixed = add(fixed, scale(first, b1)); columns[k] = scale(d, b1); k += 1; }
            None => { columns[k] = [b1, 0.]; columns[k + 1] = [0., b1]; k += 2; }
        }
        match right {
            Some(d) => { fixed = add(fixed, scale(last, b2)); columns[k] = scale(d, -b2); }
            None => { columns[k] = [b2, 0.]; columns[k + 1] = [0., b2]; }
        }
        let r = sub(*p, fixed);
        for i in 0..n {
            for j in 0..n { normal[i][j] += weight * dot(columns[i], columns[j]); }
            rhs[i] += weight * dot(columns[i], r);
        }
    }
    let x = match n {
        2 => solve([[normal[0][0], normal[0][1]], [normal[1][0], normal[1][1]]], [rhs[0], rhs[1]]).map(|x| [x[0], x[1], 0., 0.]),
        3 => solve(std::array::from_fn(|i| std::array::from_fn(|j| normal[i][j])), [rhs[0], rhs[1], rhs[2]]).map(|x| [x[0], x[1], x[2], 0.]),
        _ => solve(normal, rhs),
    }?;
    let (c1, k) = match left { Some(d) => { if x[0] <= 0. { return None; } (add(first, scale(d, x[0])), 1) } None => ([x[0], x[1]], 2) };
    let c2 = match right { Some(d) => { if x[k] <= 0. { return None; } sub(last, scale(d, x[k])) } None => [x[k], x[k + 1]] };
    let reach: f64 = points.windows(2).map(|w| distance(w[0], w[1])).sum::<f64>() * 2.;
    (distance(c1, first) <= reach && distance(c2, last) <= reach).then_some([first, c1, c2, last])
}
fn project(c: &[[f64; 2]; 4], points: &[[f64; 2]], u: &[f64]) -> Vec<f64> {
    let d1: [[f64; 2]; 3] = std::array::from_fn(|i| scale(sub(c[i + 1], c[i]), 3.));
    let d2: [[f64; 2]; 2] = std::array::from_fn(|i| scale(sub(d1[i + 1], d1[i]), 2.));
    let newton = |p: [f64; 2], t: f64| {
        let q = sub(bezier(c, t), p);
        let s = 1. - t;
        let q1 = add(add(scale(d1[0], s * s), scale(d1[1], 2. * s * t)), scale(d1[2], t * t));
        let q2 = add(scale(d2[0], s), scale(d2[1], t));
        let denominator = dot(q1, q1) + dot(q, q2);
        if denominator.abs() < 1e-12 { t } else { (t - dot(q, q1) / denominator).clamp(0., 1.) }
    };
    let mut next: Vec<f64> = points.iter().zip(u).map(|(p, t)| newton(*p, newton(*p, *t))).collect();
    (next[0], *next.last_mut().unwrap()) = (0., 1.);
    for i in 1..next.len() { next[i] = next[i].max(next[i - 1]); }
    next
}
fn chord_distance(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let ab = sub(b, a);
    let length = dot(ab, ab);
    let t = if length > 0. { (dot(sub(p, a), ab) / length).clamp(0., 1.) } else { 0. };
    distance(p, add(a, scale(ab, t)))
}
fn bulge(c: &[[f64; 2]; 4], a: [f64; 2], b: [f64; 2], from: f64, to: f64) -> f64 {
    let along = unit(sub(b, a));
    let [q0, q1, q2, q3] = c.map(|p| along[0] * p[1] - along[1] * p[0]);
    let (linear, square, cube) = (3. * (q1 - q0), 3. * (q2 - 2. * q1 + q0), q3 - 3. * q2 + 3. * q1 - q0);
    let discriminant = square * square - 3. * cube * linear;
    let turns = if cube.abs() > 1e-12 && discriminant >= 0. {
        let root = discriminant.sqrt();
        [(-square - root) / (3. * cube), (-square + root) / (3. * cube)]
    } else if square.abs() > 1e-12 { [-linear / (2. * square); 2] } else { [(from + to) * 0.5; 2] };
    let mut turns = turns.into_iter().filter(|t| *t > from && *t < to).peekable();
    if turns.peek().is_none() { return 0.; }
    turns.map(|t| chord_distance(bezier(c, t), a, b)).fold(0., f64::max)
}
fn worst(points: &[[f64; 2]], u: &[f64], c: &[[f64; 2]; 4]) -> f64 {
    let sharp = |i: usize| i > 0 && i + 1 < points.len() && dot(unit(sub(points[i], points[i - 1])), unit(sub(points[i + 1], points[i]))) < 0.85;
    let vertices = (1..points.len() - 1).map(|i| distance(bezier(c, u[i]), points[i]));
    let chords = (0..points.len() - 1).map(|i| {
        let overshoot = if sharp(i) || sharp(i + 1) {
            [0.25, 0.75].map(|f| chord_distance(bezier(c, u[i] + (u[i + 1] - u[i]) * f), points[i], points[i + 1])).into_iter().fold(0., f64::max)
        } else { 0. };
        bulge(c, points[i], points[i + 1], u[i], u[i + 1]).max(overshoot)
    });
    vertices.chain(chords).fold(0., f64::max)
}
fn segment(points: &[[f64; 2]], left: Option<[f64; 2]>, right: Option<[f64; 2]>, tolerance: f64) -> Option<Segment> {
    let (first, last) = (points[0], points[points.len() - 1]);
    let mut u = chord_parameters(points);
    let weights = vec![1.; points.len()];
    let mut best: Option<Segment> = None;
    for iteration in 0..6 {
        let Some(cubic) = least_squares(points, &u, &weights, left, right) else { break };
        u = project(&cubic, points, &u);
        let error = worst(points, &u, &cubic);
        if best.as_ref().is_none_or(|b| error < b.error) { best = Some(Segment { cubic, u: u.clone(), error }); }
        if error <= tolerance || (iteration > 0 && error > tolerance * 4.) { break; }
    }
    if best.is_none() && points.len() <= 3 {
        let start = left.unwrap_or_else(|| unit(sub(points[1], first)));
        let end = right.unwrap_or_else(|| unit(sub(last, points[points.len() - 2])));
        let handled = |span: f64| [first, add(first, scale(start, span)), sub(last, scale(end, span)), last];
        let mut span = distance(first, last) / 3.;
        while span > tolerance * 1e-3 && worst(points, &u, &handled(span)) > tolerance { span *= 0.5; }
        let cubic = handled(span);
        return Some(Segment { error: worst(points, &u, &cubic), cubic, u });
    }
    best
}
fn start_direction(c: &[[f64; 2]; 4]) -> [f64; 2] {
    unit([sub(c[1], c[0]), sub(c[2], c[0]), sub(c[3], c[0])].into_iter().find(|v| dot(*v, *v) > 1e-18).unwrap_or([1., 0.]))
}
fn end_direction(c: &[[f64; 2]; 4]) -> [f64; 2] {
    unit([sub(c[3], c[2]), sub(c[3], c[1]), sub(c[3], c[0])].into_iter().find(|v| dot(*v, *v) > 1e-18).unwrap_or([1., 0.]))
}
fn refined(points: &[[f64; 2]], left: Option<[f64; 2]>, right: Option<[f64; 2]>, tolerance: f64) -> Option<Segment> {
    let mut found = segment(points, left, right, tolerance)?;
    if found.error <= tolerance || found.error > tolerance * 2. || points.len() <= 3 { return Some(found); }
    let (mut cubic, mut u) = (found.cubic, found.u.clone());
    let mut weights = vec![1.; points.len()];
    for _ in 0..12 {
        let errors: Vec<f64> = points.iter().zip(&u).map(|(p, t)| distance(bezier(&cubic, *t), *p)).collect();
        let bound = (weights.iter().zip(&errors).map(|(w, e)| w * e * e).sum::<f64>() / weights.iter().sum::<f64>()).sqrt();
        if bound > tolerance { break; }
        let total = weights.iter().zip(&errors).map(|(w, e)| w * e).sum::<f64>().max(1e-12);
        for (w, e) in weights.iter_mut().zip(&errors) { *w = (*w * e * points.len() as f64 / total).max(1e-4); }
        let Some(next) = least_squares(points, &u, &weights, left, right) else { break };
        cubic = next;
        u = project(&cubic, points, &u);
        let error = worst(points, &u, &cubic);
        if error < found.error { found = Segment { cubic, u: u.clone(), error }; }
        if found.error <= tolerance { break; }
    }
    Some(found)
}
fn fits(points: &[[f64; 2]], left: Option<[f64; 2]>, right: Option<[f64; 2]>, tolerance: f64) -> bool {
    refined(points, left, right, tolerance).is_some_and(|s| s.error <= tolerance)
}

const BACKS: [usize; 5] = [0, 1, 2, 4, 8];
const FRAME_WORK: usize = 512;
const BLENDS: [f64; 5] = [0., 0.25, 0.5, 0.75, 1.];

#[derive(Clone, Debug)]
struct Piece { start: usize, end: usize, cubic: [[f64; 2]; 4], u: Vec<f64>, next: [f64; 2], hint: usize, seen: usize }

#[derive(Clone, Copy, Debug)]
struct Search { start: usize, left: Option<[f64; 2]>, from: usize, good: Option<usize>, step: usize, high: Option<usize>, retry: bool }
impl Search {
    fn new(start: usize, from: usize, left: Option<[f64; 2]>, retry: bool) -> Self { Self { start, left, from, good: None, step: 1, high: None, retry } }
}

#[derive(Clone, Debug)]
struct Decision {
    first: usize, start: usize, left: Option<[f64; 2]>, longest: Search, reach: Option<usize>, free: Option<Search>, leaving: Option<usize>, candidate: usize,
    sides: Option<(usize, [f64; 2], [f64; 2])>, trial: Option<(usize, [f64; 2], Search)>, best: Option<(usize, usize, [f64; 2])>, seen: usize,
}

struct Run<'a> { points: &'a [[f64; 2]], tolerance: f64, seen: std::cell::Cell<usize>, work: std::cell::Cell<usize> }
impl Run<'_> {
    fn last(&self) -> usize { self.points.len() - 1 }
    fn span(&self, start: usize, end: usize) -> &[[f64; 2]] {
        self.seen.set(self.seen.get().max(end));
        self.work.set(self.work.get() + end - start + 1);
        &self.points[start..=end]
    }
    fn beyond(&self, index: usize) -> bool {
        let beyond = index > self.last();
        if beyond { self.seen.set(self.last()); }
        beyond
    }
    fn fits(&self, start: usize, end: usize, left: Option<[f64; 2]>, right: Option<[f64; 2]>) -> bool { fits(self.span(start, end), left, right, self.tolerance) }
    fn search(&self, search: &mut Search) -> Option<Option<usize>> {
        let (last, start, left) = (self.last(), search.start, search.left);
        match (search.good, search.high) {
            (None, _) => {
                let from = search.from.clamp(start + 1, last);
                if from == start + 1 || self.fits(start, from, left, None) { search.good = Some(from); }
                else if search.retry { search.from = start + 1 + (from - start - 1) / 2; }
                else { return Some(None); }
            }
            (Some(good), None) => {
                if good == last { return Some(Some(good)); }
                let end = (good + search.step).min(last);
                if self.fits(start, end, left, None) { (search.good, search.step) = (Some(end), search.step * 2); } else { search.high = Some(end); }
            }
            (Some(good), Some(high)) => {
                if high - good <= 1 { return Some(Some(good)); }
                let middle = (good + high) / 2;
                if self.fits(start, middle, left, None) { search.good = Some(middle); } else { search.high = Some(middle); }
            }
        }
        None
    }
    fn step(&self, decision: &mut Decision) -> Option<Piece> {
        let (last, start, left) = (self.last(), decision.start, decision.left);
        let Some(longest) = decision.reach else {
            decision.reach = self.search(&mut decision.longest).flatten();
            return None;
        };
        if longest < last {
            let Some(free) = decision.leaving else {
                let search = decision.free.get_or_insert(Search::new(longest, 2 * longest - start, None, true));
                decision.leaving = self.search(search).flatten();
                return None;
            };
            if let Some((end, tangent, search)) = decision.trial.as_mut() {
                if let Some(found) = self.search(search) {
                    if let Some(next) = found { decision.best = Some((next, *end, *tangent)); }
                    decision.trial = None;
                }
                return None;
            }
            while decision.candidate < BACKS.len() * BLENDS.len() {
                let (back, blend) = (decision.candidate / BLENDS.len(), BLENDS[decision.candidate % BLENDS.len()]);
                decision.candidate += 1;
                let Some(end) = longest.checked_sub(BACKS[back]).filter(|end| *end > start) else { continue };
                let (arriving, leaving) = match decision.sides {
                    Some((at, arriving, leaving)) if at == end => (arriving, leaving),
                    _ => {
                        let Some(incoming) = segment(self.span(start, end), left, None, self.tolerance) else {
                            decision.candidate = (back + 1) * BLENDS.len();
                            continue;
                        };
                        let arriving = end_direction(&incoming.cubic);
                        let leaving = segment(self.span(end, free.max(end + 2).min(last)), None, None, self.tolerance).map_or(arriving, |s| start_direction(&s.cubic));
                        decision.sides = Some((end, arriving, leaving));
                        (arriving, leaving)
                    }
                };
                let tangent = unit(add(scale(leaving, 1. - blend), scale(arriving, blend)));
                let floor = decision.best.map_or(end + 1, |(next, _, _)| next + 1);
                if !self.beyond(floor) && self.fits(start, end, left, Some(tangent)) { decision.trial = Some((end, tangent, Search::new(end, floor, Some(tangent), false))); }
                return None;
            }
        }
        let (end, right, hint) = decision.best.map_or((longest, None, longest + 1), |(next, end, tangent)| (end, Some(tangent), next));
        let found = refined(self.span(start, end), left, right, self.tolerance).unwrap();
        Some(Piece { start, end, next: right.unwrap_or_else(|| end_direction(&found.cubic)), hint, cubic: found.cubic, u: found.u, seen: self.seen.get() })
    }
}

fn tangent_at(points: &[[f64; 2]], from: usize, toward: isize, reach: f64) -> [f64; 2] {
    let mut j = from as isize;
    loop {
        let next = j + toward;
        if next < 0 || next as usize >= points.len() { break; }
        j = next;
        if distance(points[j as usize], points[from]) >= reach { break; }
    }
    unit(sub(points[j as usize], points[from]))
}
fn ahead(points: &[[f64; 2]], from: usize, reach: f64, open: bool) -> Option<([f64; 2], usize)> {
    let found = (from + 1..points.len()).find(|&j| distance(points[j], points[from]) >= reach);
    let j = if open { found? } else { found.unwrap_or(points.len() - 1) };
    Some((unit(sub(points[j], points[from])), j))
}

#[derive(Clone, Debug)]
struct LineFit {
    tolerance: f64, reach: f64, kept: Vec<Sample>, points: Vec<[f64; 2]>, group: usize, angles: Vec<(f64, usize)>, corners: Vec<usize>, examined: usize,
    pieces: Vec<Piece>, pending: Option<Decision>, wait: usize,
}
impl LineFit {
    fn new(tolerance: f64, reach: f64) -> Self {
        Self { tolerance, reach, kept: Vec::new(), points: Vec::new(), group: 0, angles: vec![(0., 0)], corners: vec![0], examined: 1, pieces: Vec::new(), pending: None, wait: 0 }
    }
    fn take(&mut self, samples: &[Sample]) {
        if self.group > 0 && self.group >= samples.len() { return self.extend(samples); }
        self.kept.pop();
        self.points.pop();
        for (i, sample) in samples.iter().enumerate().skip(self.group) {
            if self.push_sample(*sample) { self.group = i; }
        }
    }
    fn push_sample(&mut self, sample: Sample) -> bool {
        if let Some(last) = self.kept.last_mut() && distance(last.0, sample.0) < self.tolerance * 0.25 { last.1 = last.1.max(sample.1); return false; }
        self.kept.push(sample); self.points.push(sample.0); true
    }
    fn push_anchors(&self, i: usize, anchors: &mut Vec<Anchor>) {
        let [from, out, into, to] = self.pieces[i].cubic;
        match anchors.last_mut() {
            Some(anchor) => *anchor = anchor.with_out_handle(sub(out, from)),
            None => anchors.push(Anchor::new(from, [0.; 2], sub(out, from), AnchorKind::CORNER)),
        }
        let kind = if self.pieces.get(i + 1).is_none_or(|next| self.corners.contains(&next.start)) { AnchorKind::CORNER } else { AnchorKind::SMOOTH };
        anchors.push(Anchor::new(to, sub(into, to), [0.; 2], kind));
    }
    fn extend(&mut self, samples: &[Sample]) {
        let earlier = std::mem::take(&mut self.kept);
        self.points.clear();
        self.group = 0;
        self.take(samples);
        let same = earlier.iter().zip(&self.kept).take_while(|(a, b)| a.0 == b.0).count();
        if same < earlier.len() { self.rollback(same); }
    }
    fn rollback(&mut self, changed: usize) {
        let angled = self.angles.iter().position(|&(_, seen)| seen >= changed).unwrap_or(self.angles.len()).min(changed);
        self.angles.truncate(angled.max(1));
        self.examined = self.examined.min(self.angles.len().saturating_sub(1).max(1));
        let examined = self.examined;
        self.corners.retain(|&corner| corner < examined);
        let cutoff = changed.min(examined);
        let valid = self.pieces.iter().position(|piece| piece.seen >= cutoff).unwrap_or(self.pieces.len());
        self.pieces.truncate(valid);
        if self.pending.as_ref().is_some_and(|decision| decision.first + decision.seen >= cutoff) { self.pending = None; }
        self.wait = 0;
    }
    fn advance(&mut self, samples: &[Sample], budget: usize) {
        self.take(samples);
        self.progress(true, budget);
    }
    fn prepare(&mut self, open: bool, budget: usize) -> (bool, usize) {
        let points = &self.points;
        let visible = if open { points.len().saturating_sub(1) } else { points.len() };
        let mut spent = 0;
        while self.angles.len() < visible && spent < budget {
            spent += 1;
            let i = self.angles.len();
            if i + 1 == visible && !open { self.angles.push((0., i)); continue; }
            let Some((forward, seen)) = ahead(&points[..visible], i, self.reach, open) else { break };
            let backward = tangent_at(points, i, -1, self.reach);
            self.angles.push(((-dot(backward, forward)).clamp(-1., 1.).acos(), seen));
        }
        let limit = 55f64.to_radians();
        while self.examined + 1 < self.angles.len() && spent < budget {
            spent += 1;
            let i = self.examined;
            let angle = self.angles[i].0;
            let previous = *self.corners.last().unwrap();
            if angle > limit && angle >= self.angles[i - 1].0 && angle > self.angles[i + 1].0 && distance(points[i], points[previous]) > self.reach * 0.5 { self.corners.push(i); }
            self.examined += 1;
        }
        (self.angles.len() >= visible && self.examined + 1 >= self.angles.len(), spent)
    }
    fn progress(&mut self, open: bool, budget: usize) -> usize {
        self.prepare(open, usize::MAX);
        let points = std::mem::take(&mut self.points);
        let visible = if open { points.len().saturating_sub(1) } else { points.len() };
        let mut spent = 0;
        while spent < budget && (!open || points.len() >= self.wait) {
            let cursor = self.pieces.last().map_or(0, |piece| piece.end);
            let first = *self.corners.iter().rev().find(|&&corner| corner <= cursor).unwrap();
            let (last, closed) = match self.corners.iter().find(|&&corner| corner > cursor) {
                Some(&corner) => (corner, true),
                None if open => (self.examined - 1, false),
                None => (visible.saturating_sub(1), true),
            };
            if last <= cursor { break; }
            let mut decision = match self.pending.take() {
                Some(decision) if decision.first == first && decision.start + first == cursor => decision,
                _ => {
                    let (left, hint) = match self.pieces.last() { Some(piece) if piece.end > first => (Some(piece.next), piece.hint), _ => (None, cursor + 1) };
                    Decision { first, start: cursor - first, left, longest: Search::new(cursor - first, hint - first, left, true), reach: None, free: None, leaving: None,
                        candidate: 0, sides: None, trial: None, best: None, seen: 0 }
                }
            };
            let run = Run { points: &points[first..=last], tolerance: self.tolerance, seen: std::cell::Cell::new(decision.seen), work: std::cell::Cell::new(0) };
            let piece = loop {
                let piece = run.step(&mut decision);
                if piece.is_some() || (!closed && run.seen.get() >= run.last()) || spent + run.work.get() >= budget { break piece; }
            };
            spent += run.work.get();
            decision.seen = run.seen.get();
            if !closed && decision.seen >= run.last() {
                self.wait = points.len() + 4.max((points.len() - cursor) / 4);
                break;
            }
            let Some(piece) = piece else {
                self.pending = Some(decision);
                break;
            };
            self.pieces.push(Piece { start: piece.start + first, end: piece.end + first, hint: piece.hint + first, seen: piece.seen + first, ..piece });
        }
        self.points = points;
        spent
    }
    fn fitted(&self, samples: &[Sample]) -> Option<(PathGeometry, Option<WidthProfile>, f64)> {
        let half = samples.iter().map(|s| s.1).fold(0., f64::max);
        if samples.is_empty() || half <= 0. { return None; }
        let mut fit = self.clone();
        fit.extend(samples);
        let last = fit.kept.len() - 1;
        let end = samples[samples.len() - 1].0;
        if last > 0 && fit.kept[last].0 != end {
            fit.rollback(last);
            fit.kept[last].0 = end;
            fit.points[last] = end;
        }
        if last == 0 {
            let geometry = PathGeometry::new(vec![Subpath::new(&[Anchor::corner(fit.kept[0].0)], false)]).ok()?;
            return Some((geometry, None, half * 2.));
        }
        fit.progress(false, usize::MAX);
        let mut anchors: Vec<Anchor> = Vec::with_capacity(fit.pieces.len() + 1);
        let mut params = vec![(0, 0.); fit.kept.len()];
        for (i, piece) in fit.pieces.iter().enumerate() {
            fit.push_anchors(i, &mut anchors);
            for (k, t) in piece.u.iter().enumerate().skip(1) { params[piece.start + k] = (i, *t); }
        }
        let geometry = PathGeometry::new(vec![Subpath::new(&anchors, false)]).ok()?;
        let widths: Vec<f64> = fit.kept.iter().map(|s| s.1).collect();
        let (low, high) = widths.iter().fold((f64::INFINITY, 0f64), |(l, h), w| (l.min(*w), h.max(*w)));
        if high - low <= fit.tolerance { return Some((geometry, None, high * 2.)); }
        let values: Vec<[f64; 2]> = params.iter().zip(&widths).map(|((segment, t), w)| [*segment as f64 + t, *w]).collect();
        let knots = fewest_knots(&values, fit.tolerance).into_iter().map(|i| {
            let (segment, t) = params[i];
            WidthKnot::new(segment as u32, t.clamp(0., 1.), widths[i] / high, widths[i] / high)
        }).collect();
        Some((geometry, WidthProfile::new(knots).ok(), high * 2.))
    }
}

fn fewest_knots(values: &[[f64; 2]], tolerance: f64) -> Vec<usize> {
    let mut places: Vec<(usize, [f64; 2])> = Vec::with_capacity(values.len());
    for (i, value) in values.iter().enumerate() {
        match places.last_mut() {
            Some((index, place)) if value[0] <= place[0] => if value[1] > place[1] { (*index, place[1]) = (i, value[1]) },
            _ => places.push((i, *value)),
        }
    }
    let n = places.len();
    let (mut count, mut previous) = (vec![usize::MAX; n], vec![0; n]);
    count[0] = 0;
    for i in 0..n - 1 {
        let [x, y] = places[i].1;
        let (mut low, mut high) = (f64::NEG_INFINITY, f64::INFINITY);
        for j in i + 1..n {
            let [xj, yj] = places[j].1;
            let run = xj - x;
            if (low..=high).contains(&((yj - y) / run)) && count[i] + 1 < count[j] { (count[j], previous[j]) = (count[i] + 1, i); }
            low = low.max((yj - tolerance - y) / run);
            high = high.min((yj + tolerance - y) / run);
            if low > high { break; }
        }
    }
    let mut kept = vec![n - 1];
    while let Some(&j) = kept.last() && j > 0 { kept.push(previous[j]); }
    kept.into_iter().rev().map(|j| places[j].0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fit_polyline(points: &[[f64; 2]], tolerance: f64, closed: bool) -> Option<Subpath> {
        let mut fit = PolylineFit::new(points.to_vec(), tolerance, closed);
        while !fit.advance(20_000) {}
        fit.take()
    }

    #[test]
    fn tapered_vector_lines_fit_pointed_ends() {
        for (preset, strength, feedback) in [
            (layer_core::DefaultBrushPreset::GPen, 0., false),
            (layer_core::DefaultBrushPreset::GPen, 0.38, true),
            (layer_core::DefaultBrushPreset::Monoline, 0.38, true),
        ] {
            let mut brush = layer_core::default_brush(preset);
            brush.diameter = 24.;
            brush.stabilization.strength = strength;
            brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [2., 3.], pointiness: 1., ..Default::default() };
            let feedback = InstantFeedbackConfig { enabled: feedback, use_platform_prediction: false, ..Default::default() };
            let mut stroke = VectorStroke::new(1, brush, PressureCurve::default(), [0.; 2], feedback, [1., 0., 0., 1., 0., 0.], 0.5);
            for i in 0..=60 {
                let phase = if i == 0 { PenPhase::Down } else if i == 60 { PenPhase::Up } else { PenPhase::Move };
                let mut pen = crate::test_support::event(i + 1, phase, 20. + i as f32 * 4.);
                pen.timestamp_ns = 1_000_000_000 + i * 4_000_000;
                stroke.push(pen, ViewTransform::IDENTITY, None, None);
            }
            let (_, profile, _) = stroke.fitted().unwrap();
            let profile = profile.expect("tapered ends vary the width");
            let knots = profile.knots();
            assert!(knots.first().unwrap().left() < 0.2 && knots.last().unwrap().left() < 0.2, "{preset:?} {strength}: {knots:?}");
        }
    }

    #[test]
    fn dry_vector_preview_freezes_without_samples_and_keeps_a_later_real_move() {
        for feedback in [false, true] {
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
            brush.diameter = 36.;
            brush.stabilization.strength = 0.;
            let mut stroke = VectorStroke::new(
                1,
                brush,
                PressureCurve::default(),
                [0.; 2],
                InstantFeedbackConfig {
                    enabled: feedback,
                    use_platform_prediction: false,
                    ..Default::default()
                },
                [1., 0., 0., 1., 0., 0.],
                0.5,
            );
            for i in 0..=13 {
                let mut pen = crate::test_support::event(
                    i + 1,
                    if i == 0 {
                        PenPhase::Down
                    } else {
                        PenPhase::Move
                    },
                    if i == 13 { 80.4 } else { 20. + i as f32 * 5. },
                );
                pen.timestamp_ns = 1_000_000_000 + i * 4_000_000;
                pen.pressure = 0.6;
                stroke.push(pen, ViewTransform::IDENTITY, None, None);
            }
            let frozen = stroke.preview(Some(1_152_000_000), Some(1_168_000_000));
            assert_eq!(frozen.last().unwrap().0[0], 80.);
            assert_eq!(
                stroke.preview(Some(3_000_000_000), Some(3_016_000_000)),
                frozen
            );
            let mut pen = crate::test_support::event(15, PenPhase::Move, 240.);
            pen.timestamp_ns = 4_000_000_000;
            pen.pressure = 0.6;
            stroke.push(pen, ViewTransform::IDENTITY, None, None);
            assert!(stroke.samples().iter().any(|sample| sample.0[0] > 200.));
        }
    }

    fn fit_line(samples: &[Sample], tolerance: f64) -> Option<(PathGeometry, Option<WidthProfile>, f64)> {
        let half = samples.iter().map(|s| s.1).fold(0., f64::max);
        LineFit::new(tolerance, (tolerance * 8.).max(half)).fitted(samples)
    }
    fn sample_curve(n: usize, radius: impl Fn(f64) -> f64) -> Vec<Sample> {
        (0..n).map(|i| { let t = i as f64 / (n - 1) as f64; ([t * 300., 80. * (t * 6.).sin() + t * t * 40.], radius(t)) }).collect()
    }
    fn deviation(geometry: &PathGeometry, samples: &[Sample]) -> f64 {
        let curve: Vec<[f64; 2]> = geometry.segments().flat_map(|s| (0..=1024).map(move |i| s.point(i as f64 / 1024.))).collect();
        samples.iter().map(|(p, _)| curve.iter().map(|q| distance(*p, *q)).fold(f64::INFINITY, f64::min)).fold(0., f64::max)
    }
    fn hand(kind: usize) -> Vec<PenEvent> {
        let mut seed = 0x2545_f491_4f6c_dd1du64 + kind as u64;
        let mut noise = move || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % 10_000) as f64 / 10_000. - 0.5 };
        let (seconds, path): (f64, Box<dyn Fn(f64) -> [f64; 2]>) = match kind {
            0 => (1.1, Box::new(|t: f64| [100. + 360. * t, 300. + 110. * (t * std::f64::consts::TAU).sin()])),
            1 => (1.3, Box::new(|t: f64| { let a = t * 5.9; [400. + 130. * a.cos() * (1. + 0.08 * t), 300. + 110. * a.sin()] })),
            2 => (0.14, Box::new(|t: f64| [200. + 160. * t, 200. + 30. * t + 6. * (t * 3.1).sin()])),
            _ => (1.2, Box::new(|t: f64| { let k = (t * 4.).min(3.9999); let up = k.floor() as i32 % 2 == 0; [100. + 80. * k, if up { 100. + 120. * k.fract() } else { 220. - 120. * k.fract() }] })),
        };
        let n = (seconds * 240.) as usize;
        (0..=n).map(|i| {
            let t = i as f64 / n as f64;
            let [x, y] = path(t);
            let pressure = ((t * std::f64::consts::PI).sin().powf(0.3) * 0.75 + 0.05 * noise()).clamp(0.02, 1.);
            PenEvent {
                device_id: 1, sequence: i as u64, timestamp_ns: (t * seconds * 1e9) as u64 + 1, view_revision: 0,
                surface_position: layer_core::Point { x: (x + 0.3 * noise()) as f32, y: (y + 0.3 * noise()) as f32 },
                pressure: pressure as f32, tilt_radians: [0.; 2], twist_radians: 0., distance: 0.,
                phase: if i == 0 { PenPhase::Down } else if i == n { PenPhase::Up } else { PenPhase::Move },
                tool: crate::ToolKind::Pen, flags: SampleFlags::PRIMARY,
            }
        }).collect()
    }
    fn drawn(events: &[PenEvent], strength: f32) -> VectorStroke {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.stabilization.strength = strength;
        let mut stroke = VectorStroke::new(1, brush, PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        for event in events {
            if event.flags.contains(SampleFlags::CORRECTION) { stroke.correct(*event); } else { stroke.push(*event, ViewTransform::IDENTITY, None, None); }
        }
        stroke
    }
    fn width_error(geometry: &PathGeometry, profile: Option<&WidthProfile>, width: f64, samples: &[Sample]) -> f64 {
        let fitted: Vec<([f64; 2], f64)> = geometry.segments().enumerate()
            .flat_map(|(s, seg)| { let n = 4096; (0..=n).map(move |i| (s, i as f64 / n as f64, seg.point(i as f64 / n as f64))) })
            .map(|(s, t, p)| (p, profile.map_or(1., |profile| profile.at(s as u32, t)[0]) * width * 0.5)).collect();
        let ends = [samples[0].0, samples[samples.len() - 1].0];
        let widest = |points: &mut dyn Iterator<Item = ([f64; 2], f64)>, at: [f64; 2]| points.filter(|(p, _)| distance(*p, at) <= 1.).map(|(_, r)| r).fold(0., f64::max);
        let tips = ends.map(|at| (widest(&mut samples.iter().copied(), at) - widest(&mut fitted.iter().copied(), at)).abs());
        samples.iter().filter(|(p, _)| ends.iter().all(|end| distance(*p, *end) > 1.)).map(|(p, r)| {
            let nearest = fitted.iter().min_by(|a, b| distance(a.0, *p).total_cmp(&distance(b.0, *p))).unwrap();
            (nearest.1 - r).abs()
        }).chain(tips).fold(0., f64::max)
    }
    #[test]
    fn hand_drawn_lines_keep_few_anchors_within_tolerance() {
        let tolerance = 0.5;
        for (kind, most) in [(0, 5), (1, 4), (2, 2), (3, 11)] {
            for strength in [0., 0.06, 0.4] {
                let samples = drawn(&hand(kind), strength).samples();
                let (geometry, profile, width) = fit_line(&samples, tolerance).unwrap();
                let knots = profile.as_ref().map_or(0, |p| p.knots().len());
                let label = format!("stroke {kind}, smoothing {strength}: {} anchors, {knots} knots, error {:.3}, width error {:.3}", geometry.anchor_count(), deviation(&geometry, &samples), width_error(&geometry, profile.as_ref(), width, &samples));
                assert!(geometry.anchor_count() <= most, "{label}");
                assert!(knots <= 9, "{label}");
                assert!(deviation(&geometry, &samples) <= tolerance * 1.02, "{label}");
                assert!(width_error(&geometry, profile.as_ref(), width, &samples) <= tolerance * 1.2, "{label}");
            }
        }
    }
    #[test]
    fn fitting_while_drawing_matches_fitting_at_pen_up() {
        for kind in 0..4 {
            for (strength, late) in [(0., 0), (0.06, 0), (0.4, 0), (0.06, 12), (0.06, 80)] {
                let events = hand(kind);
                let estimated = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
                let mut stroke = drawn(&[], strength);
                for (i, event) in events.iter().enumerate() {
                    if late > 0 { stroke.push(PenEvent { pressure: event.pressure * 0.4, flags: estimated, ..*event }, ViewTransform::IDENTITY, None, None); } else { stroke.push(*event, ViewTransform::IDENTITY, None, None); }
                    if late > 0 && i >= late { stroke.correct(PenEvent { flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0), ..events[i - late] }); }
                    if i % 2 == 1 { stroke.preview(Some(event.timestamp_ns), Some(event.timestamp_ns + 8_000_000)); }
                }
                for event in events.iter().skip(events.len().saturating_sub(late)).filter(|_| late > 0) { stroke.correct(PenEvent { flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0), ..*event }); }
                let label = format!("stroke {kind}, smoothing {strength}, pressure {late} samples late: {} pieces before pen-up", stroke.fit.pieces.len());
                assert!(late > 12 || stroke.fit.pieces.len() + 2 >= stroke.fitted().unwrap().0.anchor_count() / 2, "{label}");
                assert_eq!(stroke.fitted(), LineFit::new(0.5, stroke.fit.reach).fitted(&stroke.samples()), "{label}");
            }
        }
    }
    #[test]
    fn recorded_lines_stay_within_tolerance_between_samples() {
        let records = crate::recording::read(std::fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/movink14.capystrokes")).unwrap()).unwrap();
        let mut contact: Vec<(PenEvent, ViewTransform)> = Vec::new();
        let mut checked = 0;
        for record in records {
            let crate::recording::Record::Raw { event, transform, .. } = record else { continue };
            if event.phase == PenPhase::Hover || event.flags.contains(SampleFlags::PREDICTED) { continue; }
            if event.phase == PenPhase::Down { contact.clear(); }
            contact.push((event, transform));
            if event.phase != PenPhase::Up || contact[0].0.phase != PenPhase::Down || contact.len() > 250 { continue; }
            let tolerance = 0.5 * f64::from(transform.surface_to_document[0]).hypot(f64::from(transform.surface_to_document[1]));
            let mut stroke = drawn(&[], 0.);
            stroke.fit = LineFit::new(tolerance, stroke.fit.reach.max(tolerance * 8.));
            for (event, transform) in &contact {
                if event.flags.contains(SampleFlags::CORRECTION) { stroke.correct(*event); } else { stroke.push(*event, *transform, None, None); }
            }
            let samples = stroke.samples();
            let (geometry, _, _) = stroke.fitted().unwrap();
            let curve: Vec<[f64; 2]> = geometry.segments().flat_map(|s| (0..=128).map(move |i| s.point(i as f64 / 128.))).collect();
            let away = curve.iter().map(|q| samples.windows(2).map(|w| chord_distance(*q, w[0].0, w[1].0)).fold(f64::INFINITY, f64::min)).fold(0., f64::max);
            let label = format!("recorded contact ending at sample {}: {} segments, {away:.3} from the drawn line, {:.3} to the farthest sample, tolerance {tolerance:.3}", event.sequence, geometry.segment_count(), deviation(&geometry, &samples));
            assert!(away <= tolerance * 1.02 && deviation(&geometry, &samples) <= tolerance * 1.25, "{label}");
            checked += 1;
        }
        assert!(checked > 40, "{checked}");
    }
    #[test]
    fn late_pressure_corrections_replay_the_line() {
        let events = hand(0);
        let estimated: Vec<PenEvent> = events.iter().map(|e| PenEvent { pressure: e.pressure * 0.3, flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0), ..*e }).collect();
        let mut corrections: Vec<PenEvent> = events.iter().map(|e| PenEvent { flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0), ..*e }).collect();
        let half = corrections.len() / 2;
        let mut stroke = drawn(&estimated, 0.06);
        assert!(!stroke.estimates.is_empty());
        let unknown = PenEvent { sequence: 10_000, ..corrections[0] };
        assert!(!stroke.corrects(&unknown) && !stroke.correct(unknown));
        for event in corrections.drain(..half) { assert!(stroke.corrects(&event)); stroke.correct(event); }
        assert!(!stroke.estimates.is_empty());
        for event in corrections { stroke.correct(event); }
        assert!(stroke.estimates.is_empty());
        assert_eq!(stroke.samples(), drawn(&events, 0.06).samples());
        assert_ne!(drawn(&estimated, 0.06).samples(), drawn(&events, 0.06).samples());
    }
    #[test]
    fn fitted_lines_stay_within_tolerance_with_few_anchors() {
        let samples = sample_curve(400, |t| 2. + 3. * (t * std::f64::consts::PI).sin());
        let (geometry, profile, width) = fit_line(&samples, 0.25).unwrap();
        let error = deviation(&geometry, &samples);
        assert!(error < 0.26, "{error}");
        assert!(geometry.anchor_count() <= 8, "{}", geometry.anchor_count());
        assert!((width - 10.).abs() < 0.2);
        let profile = profile.unwrap();
        assert!(profile.knots().len() < 60);
        for (p, r) in samples.iter().step_by(23) {
            let nearest = geometry.segments().enumerate().flat_map(|(s, seg)| (0..=64).map(move |i| (s, i as f64 / 64., seg.point(i as f64 / 64.))))
                .min_by(|a, b| distance(a.2, *p).total_cmp(&distance(b.2, *p))).unwrap();
            let fitted = profile.at(nearest.0 as u32, nearest.1)[0] * width * 0.5;
            assert!((fitted - r).abs() < 0.6, "width {fitted} vs {r}");
        }
    }
    #[test]
    fn corners_stay_sharp_and_constant_widths_drop_the_profile() {
        let mut samples: Vec<Sample> = (0..100).map(|i| ([i as f64, 0.], 3.)).collect();
        samples.extend((1..100).map(|i| ([99., i as f64], 3.)));
        let (geometry, profile, _) = fit_line(&samples, 0.25).unwrap();
        assert!(profile.is_none());
        let corner = geometry.subpaths()[0].anchors().any(|a| a.kind == AnchorKind::CORNER && distance(a.point(), [99., 0.]) < 1.5);
        assert!(corner, "{:?}", geometry.subpaths()[0].to_vec());
        assert!(deviation(&geometry, &samples) < 0.5);
        let (dot, _, width) = fit_line(&[([5., 5.], 2.)], 0.25).unwrap();
        assert_eq!((dot.anchor_count(), width), (1, 4.));
    }
    fn coverage_disc(size: u32, radius: f64) -> layer_core::SelectionPixels {
        let stride = size.div_ceil(4) as usize;
        let mut words = vec![0; stride * size as usize];
        for y in 0..size { for x in 0..size {
            let d = (f64::from(x) + 0.5 - f64::from(size) * 0.5).hypot(f64::from(y) + 0.5 - f64::from(size) * 0.5);
            let value = ((radius + 0.5 - d).clamp(0., 1.) * 255.).round() as u32;
            words[y as usize * stride + (x / 4) as usize] |= value << (x % 4 * 8);
        } }
        layer_core::SelectionPixels::bytes([size; 2], [0, 0, size, size], words).unwrap()
    }
    fn traced(pixels: layer_core::SelectionPixels) -> Vec<Vec<[f64; 2]>> {
        let mut trace = layer_core::authored::vector::ContourTrace::new(pixels);
        loop { if let Some(contours) = trace.advance(262_144) { return contours; } }
    }
    #[test]
    fn fitted_contours_preserve_disc_accuracy_and_closed_handles() {
        let contours = traced(coverage_disc(128, 50.));
        assert_eq!(contours.len(), 1);
        let subpath = fit_polyline(&contours[0], 0.25, true).unwrap();
        assert!(subpath.closed);
        assert_ne!(subpath.anchor(0).point(), subpath.anchor(subpath.len() - 1).point());
        assert_ne!(subpath.anchor(0).in_handle(), [0.; 2]);
        let error = (0..subpath.segment_count()).flat_map(|i| (0..=256).map(move |j| (i, f64::from(j) / 256.)))
            .map(|(i, t)| { let p = subpath.segment(i).point(t); ((p[0] - 64.).hypot(p[1] - 64.) - 50.).abs() }).fold(0., f64::max);
        assert!(error <= 0.25, "circle error {error}");
        let path = layer_core::authored::vector::PathItem::new(layer_core::authored::vector::ItemId(1), std::sync::Arc::new(PathGeometry::new(vec![subpath]).unwrap()), std::sync::Arc::new(layer_core::authored::vector::Style::new(Vec::new())));
        let error = contours[0].iter().map(|p| path.nearest_segment(*p, 0.001).unwrap().distance).fold(0., f64::max);
        assert!(error <= 0.25, "iso-line error {error}");
        let error = path.geometry.segments().flat_map(|segment| (0..=256).map(move |i| segment.point(f64::from(i) / 256.)))
            .map(|p| contours[0].iter().zip(contours[0].iter().cycle().skip(1)).map(|(a, b)| chord_distance(p, *a, *b)).fold(f64::INFINITY, f64::min)).fold(0., f64::max);
        assert!(error <= 0.25, "curve to iso-line error {error}");
    }
    #[test]
    fn polyline_fit_quotas_keep_sharp_corners_and_the_same_geometry() {
        let mut points = Vec::new();
        for i in 0..100 { points.push([f64::from(i), 0.]); }
        for i in 0..100 { points.push([99., f64::from(i)]); }
        for i in 0..100 { points.push([99. - f64::from(i), 99.]); }
        for i in 0..100 { points.push([0., 99. - f64::from(i)]); }
        let expected = fit_polyline(&points, 0.25, true).unwrap();
        for quota in [1, 37, 20_000] {
            let mut fit = PolylineFit::new(points.clone(), 0.25, true);
            while !fit.advance(quota) {}
            assert_eq!(fit.take(), Some(expected.clone()));
        }
        for corner in [[0., 0.], [99., 0.], [99., 99.], [0., 99.]] {
            assert!(expected.anchors().any(|a| distance(a.point(), corner) <= 0.25));
        }
        assert!(fit_polyline(&[], 0.25, true).is_none());
        assert!(fit_polyline(&[[f64::NAN, 0.], [1., 1.]], 0.25, false).is_none());
    }
    #[test]
    fn trace_and_fit_large_region_budgeted() {
        let extent = [2000, 2000];
        let pixels = layer_core::SelectionPixels::new(extent, [0, 0, 2000, 2000], vec![0x4444_4444; 250 * 2000]).unwrap();
        let first_begin = std::time::Instant::now();
        let mut trace = Some(layer_core::authored::vector::ContourTrace::new(pixels));
        let mut first_begin = Some(first_begin);
        let mut calls = 0;
        let mut maximum = 0;
        let mut contours = loop {
            let begin = first_begin.take().unwrap_or_else(std::time::Instant::now);
            let result = trace.as_mut().unwrap().advance(262_144);
            let result = result.map(std::collections::VecDeque::from);
            if result.is_some() { trace = None; }
            let elapsed = begin.elapsed().as_micros();
            maximum = maximum.max(elapsed); calls += 1;
            eprintln!("trace_and_fit_large_region_budgeted phase=trace call={calls} quota=262144 elapsed_us={elapsed}");
            if let Some(contours) = result { break contours; }
        };
        assert_eq!(contours.len(), 1);
        let mut fit = None;
        let mut subpaths = Vec::new();
        let geometry = loop {
            let begin = std::time::Instant::now();
            let current = fit.get_or_insert_with(|| PolylineFit::new(contours.pop_front().unwrap(), 0.25, true));
            let done = current.advance(20_000);
            let mut geometry = None;
            if done {
                subpaths.push(current.take().unwrap());
                fit = None;
                if contours.is_empty() { geometry = Some(PathGeometry::new(std::mem::take(&mut subpaths)).unwrap()); }
            }
            let elapsed = begin.elapsed().as_micros();
            maximum = maximum.max(elapsed); calls += 1;
            eprintln!("trace_and_fit_large_region_budgeted phase=fit call={calls} quota=20000 elapsed_us={elapsed}");
            if let Some(geometry) = geometry { break geometry; }
        };
        assert_eq!(geometry.subpaths().len(), 1);
        assert!(geometry.subpaths()[0].closed);
        let iso = [[0., 0.5], [0.5, 0.], [1999.5, 0.], [2000., 0.5], [2000., 1999.5], [1999.5, 2000.], [0.5, 2000.], [0., 1999.5]];
        let error = geometry.segments().flat_map(|segment| (0..=1024).map(move |i| segment.point(f64::from(i) / 1024.)))
            .map(|p| iso.iter().zip(iso.iter().cycle().skip(1)).map(|(a, b)| chord_distance(p, *a, *b)).fold(f64::INFINITY, f64::min)).fold(0., f64::max);
        assert!(error <= 0.25, "square iso-line error {error}");
        eprintln!("trace_and_fit_large_region_budgeted complete calls={calls} maximum_us={maximum}");
    }

    #[test]
    fn small_closed_polylines_finish_within_one_available_quota() {
        let points = vec![[0., 0.], [3., 0.], [3., 3.], [0., 3.]];
        let expected = fit_polyline(&points, 0.25, true).unwrap();
        let mut fit = PolylineFit::new(points, 0.25, true);
        assert!(fit.advance(20_000));
        assert_eq!(fit.take(), Some(expected));
    }
    #[test]
    fn closed_polyline_retains_two_anchor_cubic_loops() {
        let points = (0..16).map(|i| { let angle = f64::from(i) * std::f64::consts::TAU / 16.; [8. + 3. * angle.cos(), 8. + 3. * angle.sin()] }).collect::<Vec<_>>();
        let subpath = fit_polyline(&points, 0.25, true).unwrap();
        assert!(subpath.closed);
        assert_eq!(subpath.len(), 2);
        let curve = subpath.segments().flat_map(|segment| (0..256).map(move |i| segment.point(f64::from(i) / 256.))).collect::<Vec<_>>();
        let area = curve.iter().zip(curve.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f64>().abs() * 0.5;
        assert!(area >= 4.);
        let error = curve.iter().map(|p| points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| chord_distance(*p, *a, *b)).fold(f64::INFINITY, f64::min)).fold(0., f64::max);
        assert!(error <= 0.25, "two-anchor curve error {error}");
        let path = layer_core::authored::vector::PathItem::new(layer_core::authored::vector::ItemId(1), std::sync::Arc::new(PathGeometry::new(vec![subpath]).unwrap()), std::sync::Arc::new(layer_core::authored::vector::Style::new(Vec::new())));
        assert!(points.iter().all(|p| path.nearest_segment(*p, 0.001).unwrap().distance <= 0.25));
    }

    #[test]
    fn vector_line_ignores_corner_sharpness() {
        let run = |sharpness: f32| {
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
            brush.diameter = 20.;
            brush.stabilization.strength = 0.;
            brush.taper.mode = layer_core::TaperMode::Off;
            brush.corner_sharpness = sharpness;
            let mut stroke = VectorStroke::new(
                1,
                brush,
                PressureCurve::default(),
                [0.; 2],
                InstantFeedbackConfig { enabled: false, use_platform_prediction: false, ..Default::default() },
                [1., 0., 0., 1., 0., 0.],
                0.5,
            );
            let total = 81usize;
            for i in 0..total {
                let seq = i as u64 + 1;
                let (x, y) = if i <= 40 { (80. + i as f32 * 3., 200. + (40 - i) as f32 * 1.5) }
                    else { (200. - (i - 40) as f32 * 3., 200. - (i - 40) as f32 * 1.5) };
                let phase = if i == 0 { PenPhase::Down } else if i + 1 == total { PenPhase::Up } else { PenPhase::Move };
                let mut ev = crate::test_support::event(seq, phase, x);
                ev.surface_position = layer_core::Point { x, y };
                ev.timestamp_ns = 1_000_000_000 + seq * 4_000_000;
                stroke.push(ev, ViewTransform::IDENTITY, None, None);
            }
            let samples = stroke.samples();
            let fitted = stroke.fitted().unwrap();
            (samples, fitted)
        };
        let (s0, (g0, p0, w0)) = run(0.0);
        let (s1, (g1, p1, w1)) = run(1.0);
        assert_eq!(s0, s1);
        assert_eq!(g0, g1);
        assert_eq!(p0, p1);
        assert_eq!(w0, w1);
    }

    #[test]
    fn live_size_fits_four_knots_monoline_guide_fill_correction_taper_and_edge_cases() {
        let collinear = [([0., 0.], 4.), ([40., 0.], 4.), ([80., 0.], 12.), ([120., 0.], 12.)];
        let (_, profile, peak) = fit_line(&collinear, 0.25).unwrap();
        assert!((peak - 24.).abs() < 1e-6, "peak width {peak}");
        let profile = profile.expect("step ramp keeps profile");
        let knots = profile.knots();
        assert_eq!(knots.len(), 4, "four knots on explicit step radii: {knots:?}");
        assert!((knots[0].left() - 1. / 3.).abs() < 1e-6 && (knots[1].left() - 1. / 3.).abs() < 1e-6);
        assert!((knots[2].left() - 1.).abs() < 1e-6 && (knots[3].left() - 1.).abs() < 1e-6);

        let mut mono = layer_core::default_brush(layer_core::DefaultBrushPreset::Monoline);
        mono.diameter = 8.;
        mono.stabilization.strength = 0.;
        let base_ink = layer_core::StrokeInk::from_brush(&mono);
        let mk = |seq: u64, phase: PenPhase, x: f32, y: f32, pressure: f32, flags: SampleFlags| PenEvent {
            surface_position: layer_core::Point { x, y },
            pressure,
            flags,
            timestamp_ns: 1_000_000_000 + seq * 8_000_000,
            ..crate::test_support::event(seq, phase, x)
        };
        let fb = InstantFeedbackConfig { enabled: true, use_platform_prediction: false, ..Default::default() };
        let mut stroke = VectorStroke::new(10, mono.clone(), PressureCurve::default(), [0.; 2], fb, [1., 0., 0., 1., 0., 0.], 0.5);
        let ramp = [
            (1, PenPhase::Down, 20., 100., Some(layer_core::StrokeInk { diameter: 50., ..base_ink })),
            (2, PenPhase::Move, 80., 100., None),
            (3, PenPhase::Move, 140., 100., Some(layer_core::StrokeInk { diameter: 24., flow: 0.2, color: [0., 1., 0., 1.], ..base_ink })),
            (4, PenPhase::Move, 200., 100., None),
            (5, PenPhase::Move, 260., 100., Some(layer_core::StrokeInk { diameter: f32::NAN, ..base_ink })),
            (6, PenPhase::Move, 320., 100., Some(layer_core::StrokeInk { diameter: 8., ..base_ink })),
            (7, PenPhase::Move, 380., 100., None),
            (8, PenPhase::Up, 380., 100., None),
        ];
        for (idx, &(seq, phase, x, y, ink)) in ramp.iter().enumerate() {
            stroke.push(mk(seq, phase, x, y, 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, ink);
            if idx == 2 {
                let pred = mk(90, PenPhase::Move, 160., 100., 0.8, SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::PREDICTED.0));
                stroke.push(pred, ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { diameter: 60., ..base_ink }));
                let bad_pos = mk(91, PenPhase::Move, f32::NAN, 100., 0.8, SampleFlags::PRIMARY);
                assert!(!stroke.push(bad_pos, ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { diameter: 70., ..base_ink })));
                let bad_p = mk(92, PenPhase::Move, 170., 100., f32::NAN, SampleFlags::PRIMARY);
                stroke.push(bad_p, ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { diameter: 80., ..base_ink }));
            }
            if idx % 2 == 1 {
                stroke.preview(Some(1_000_000_000 + seq * 8_000_000), Some(1_000_000_000 + seq * 8_000_000 + 8_000_000));
            }
        }
        assert_eq!(stroke.max_diameter(), 24.);
        assert!(stroke.ink_changes.iter().all(|&(_, ink)| ink.flow == base_ink.flow && ink.color == base_ink.color && ink.secondary == base_ink.secondary));
        let (ramp_geo, _, _) = stroke.fitted().unwrap();
        let ramp_ip = layer_core::authored::vector::InkProfile::new(stroke.ink_stops(&ramp_geo, false).unwrap()).unwrap();
        let ramp_curve = correct_line::SubpathCurve::from_subpath(&ramp_geo.subpaths()[0], 0, 0, ramp_geo.segment_count() as u32, Affine64::default()).unwrap();
        let ink_at_x = |x: f64| {
            let (s, _) = ramp_curve.nearest_point([x, 100.]);
            let (seg, raw_t) = ramp_curve.seg_t_of(s);
            let t = if ramp_geo.subpaths()[0].segment(seg).is_line() && raw_t > 0. && raw_t < 1. { 0.5 - ((1. - 2. * raw_t).clamp(-1., 1.).asin() / 3.).sin() } else { raw_t };
            ramp_ip.at(seg as u32, t)
        };
        let at_200 = ink_at_x(200.);
        assert!((at_200.rgba[1] - 1.).abs() < 1e-4 && at_200.rgba[0].abs() < 1e-4 && (at_200.flow - 0.2).abs() < 1e-4, "green at flow 0.2 through missing input at 200: {at_200:?}");
        let at_260 = ink_at_x(260.);
        assert!(at_260.rgba.iter().zip(base_ink.color).all(|(a, b)| (a - b).abs() < 1e-4), "Down color returns at 260 despite NaN diameter: {at_260:?}");
        assert!((at_260.flow - base_ink.flow).abs() < 1e-4, "Down flow returns at 260: {at_260:?}");
        let samps = stroke.samples();
        let near_width = |target_x: f64| samps.iter().min_by(|a, b| (a.0[0] - target_x).abs().total_cmp(&(b.0[0] - target_x).abs())).unwrap().1 * 2.;
        assert!((near_width(50.) - 8.).abs() < 0.5, "early stays at Down: {}", near_width(50.));
        assert!((near_width(200.) - 24.).abs() < 0.5, "missing keeps 24: {}", near_width(200.));
        assert!((near_width(260.) - 24.).abs() < 0.5, "NaN keeps 24: {}", near_width(260.));
        assert!((near_width(350.) - 8.).abs() < 0.5, "return to Down reaches 8: {}", near_width(350.));
        assert_eq!(stroke.fitted(), LineFit::new(0.5, stroke.fit.reach).fitted(&samps));

        let mut sec_only = VectorStroke::new(19, mono.clone(), PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        sec_only.push(mk(1, PenPhase::Down, 20., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        sec_only.push(mk(2, PenPhase::Move, 120., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { secondary: [1., 0., 0., 1.], tip: layer_core::StrokeInkTip::with_hardness(0.4), ..base_ink }));
        sec_only.push(mk(3, PenPhase::Up, 220., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        assert!(sec_only.paint_changes.is_empty() && sec_only.paint_changes.capacity() == 0);
        assert!(sec_only.ink_stops(&sec_only.fitted().unwrap().0, false).is_none());

        let mut stat = VectorStroke::new(11, mono.clone(), PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        stat.push(mk(1, PenPhase::Down, 20., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        stat.push(mk(2, PenPhase::Move, 80., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        stat.push(mk(3, PenPhase::Up, 80., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { diameter: 20., ..base_ink }));
        assert_eq!(stat.max_diameter(), 20.);
        let stat_s = stat.samples();
        let replay_stroke = layer_core::Stroke::new_with_ink(
            StrokeId(11),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(0)),
            layer_core::StrokeTool::Brush,
            stat.brush.clone(),
            stat.builder.real_points().to_vec(),
            Some(stat.ink_changes.as_slice().into()),
        ).unwrap();
        let mut replay_dabs = Vec::new();
        DabGenerator::generate(&replay_stroke, layer_core::color::RgbSpace::Srgb, &mut replay_dabs);
        assert_eq!(stat_s, samples(replay_dabs.iter()));
        assert_eq!(stat.fitted(), LineFit::new(0.5, stat.fit.reach).fitted(&stat_s));

        let mut lift = VectorStroke::new(11, mono.clone(), PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        lift.push(mk(1, PenPhase::Down, 20., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        lift.push(mk(2, PenPhase::Move, 70., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        lift.push(mk(3, PenPhase::Up, 80., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { diameter: 20., ..base_ink }));
        let lift_s = lift.samples();
        assert!((lift_s.first().unwrap().1 * 2. - 8.).abs() < 0.5);
        assert!((lift_s.last().unwrap().1 * 2. - 20.).abs() < 0.5, "moving Up closes at 20: {:?}", lift_s.last());
        assert_eq!(lift.fitted(), LineFit::new(0.5, lift.fit.reach).fitted(&lift_s));

        let curve = layer_core::GuideCurve::Ellipse { center: layer_core::Point { x: 200., y: 200. }, axis_a: layer_core::Point { x: 100., y: 0. }, axis_b: layer_core::Point { x: 0., y: 100. } };
        let (t0, t1) = (0.0, 0.8);
        let tol = 3.0;
        assert_eq!(curve.steps(t0, t1, tol), 2);
        let mut guided = VectorStroke::new(12, mono.clone(), PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        let mut ctx = layer_core::OrderedStrokeContext::for_view(true, mono.stabilization.input_scale, 1.0);
        ctx.guided = true;
        guided.ordered_context = Some(ctx);
        guided.generator.reset_for_stroke_with_context(StrokeId(12), &guided.brush, ctx);
        let p0 = curve.at(t0);
        let p1 = curve.at(t1);
        guided.push(mk(1, PenPhase::Down, p0.x, p0.y, 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, Some(crate::input::CurveStep { position: p0, fill: None }), None);
        guided.push(
            mk(2, PenPhase::Move, p1.x, p1.y, 0.8, SampleFlags::PRIMARY),
            ViewTransform::IDENTITY,
            Some(crate::input::CurveStep { position: p1, fill: Some((curve, t0, t1, tol)) }),
            Some(layer_core::StrokeInk { diameter: 24., ..base_ink }),
        );
        guided.push(mk(3, PenPhase::Up, p1.x, p1.y, 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, Some(crate::input::CurveStep { position: p1, fill: None }), None);
        assert_eq!(guided.ink_changes.len(), 3, "guide fills one midpoint: {:?}", guided.ink_changes);
        assert!((guided.ink_changes[1].1.diameter - 16.).abs() < 1e-4, "halfway guide fill diameter: {}", guided.ink_changes[1].1.diameter);
        let mid_pt = curve.at(0.4);
        let g_samps = guided.samples();
        let mid_w = g_samps.iter().min_by(|a, b| distance(a.0, [f64::from(mid_pt.x), f64::from(mid_pt.y)]).total_cmp(&distance(b.0, [f64::from(mid_pt.x), f64::from(mid_pt.y)]))).unwrap().1 * 2.;
        assert!((mid_w - 16.).abs() < 1.5, "guided midpoint width ~16: {mid_w}");
        assert_eq!(guided.paint_changes.capacity(), 0, "Size-only guided stroke allocates no paint list");

        let mut op_mono = mono.clone();
        op_mono.color_rgba_linear = [1., 0., 0., 0.5];
        op_mono.opacity = 0.4;
        op_mono.flow = 1.0;
        let op_base = layer_core::StrokeInk::from_brush(&op_mono);
        let mut g_paint = VectorStroke::new(14, op_mono, PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        g_paint.ordered_context = Some(ctx);
        g_paint.generator.reset_for_stroke_with_context(StrokeId(14), &g_paint.brush, ctx);
        g_paint.push(mk(1, PenPhase::Down, p0.x, p0.y, 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, Some(crate::input::CurveStep { position: p0, fill: None }), None);
        g_paint.push(
            mk(2, PenPhase::Move, p1.x, p1.y, 0.8, SampleFlags::PRIMARY),
            ViewTransform::IDENTITY,
            Some(crate::input::CurveStep { position: p1, fill: Some((curve, t0, t1, tol)) }),
            Some(layer_core::StrokeInk { color: [0., 0., 1., 0.5], flow: 0.6, ..op_base }),
        );
        g_paint.push(mk(3, PenPhase::Up, p1.x, p1.y, 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, Some(crate::input::CurveStep { position: p1, fill: None }), None);
        let g_stops = g_paint.ink_stops(&g_paint.fitted().unwrap().0, false).unwrap();
        assert_eq!(g_paint.paint_changes.len(), 3);
        let mid_raw = g_paint.paint_changes[1].1;
        assert!((mid_raw.0[0] - 0.5).abs() < 1e-5 && mid_raw.0[1].abs() < 1e-5 && (mid_raw.0[2] - 0.5).abs() < 1e-5);
        let mid_stop = g_stops.iter().find(|s| (s.rgba[0] - 0.5).abs() < 1e-4 && (s.rgba[2] - 0.5).abs() < 1e-4).expect("midpoint stop (0.5, 0, 0.5)");
        assert!((mid_stop.rgba[3] - 0.2).abs() < 1e-5 && (mid_stop.flow - 0.8).abs() < 1e-5, "Down Opacity 0.4 * alpha 0.5 = 0.2 before flow: {mid_stop:?}");

        let mut gpen = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        gpen.diameter = 10.;
        gpen.stabilization.strength = 0.06;
        gpen.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [2., 3.], pointiness: 1., ..Default::default() };
        let g_base = layer_core::StrokeInk::from_brush(&gpen);
        let turn_events: Vec<(PenEvent, Option<layer_core::StrokeInk>)> = (0..=40).map(|i| {
            let phase = if i == 0 { PenPhase::Down } else if i == 40 { PenPhase::Up } else { PenPhase::Move };
            let (x, y) = if i <= 20 { (40. + i as f32 * 8., 80.) } else { (200., 80. + (i - 20) as f32 * 8.) };
            let p = 0.35 + 0.55 * (i as f32 / 40. * std::f32::consts::PI).sin();
            let ink = match i {
                12 => Some(layer_core::StrokeInk { diameter: 26., ..g_base }),
                26 => Some(layer_core::StrokeInk { diameter: 14., ..g_base }),
                _ => None,
            };
            (mk(i as u64 + 1, phase, x, y, p, SampleFlags::PRIMARY), ink)
        }).collect();
        let mut live_t = VectorStroke::new(13, gpen.clone(), PressureCurve::default(), [0.; 2], fb, [1., 0., 0., 1., 0., 0.], 0.5);
        let mut fresh_t = VectorStroke::new(13, gpen.clone(), PressureCurve::default(), [0.; 2], fb, [1., 0., 0., 1., 0., 0.], 0.5);
        let est_flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
        let cor_flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0);
        for (i, &(ev, ink)) in turn_events.iter().enumerate() {
            fresh_t.push(ev, ViewTransform::IDENTITY, None, ink);
            live_t.push(PenEvent { pressure: ev.pressure * 0.4, flags: est_flags, ..ev }, ViewTransform::IDENTITY, None, ink);
            if i == 15 {
                let pred = PenEvent { sequence: 500, timestamp_ns: ev.timestamp_ns + 4_000_000, surface_position: layer_core::Point { x: ev.surface_position.x + 12., y: ev.surface_position.y }, flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::PREDICTED.0), ..ev };
                live_t.push(pred, ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { diameter: 70., ..g_base }));
            }
            if i >= 6 { live_t.correct(PenEvent { flags: cor_flags, ..turn_events[i - 6].0 }); }
            if i % 3 == 0 { live_t.preview(Some(ev.timestamp_ns), Some(ev.timestamp_ns + 8_000_000)); }
        }
        for &(ev, _) in &turn_events[turn_events.len() - 6..] {
            live_t.correct(PenEvent { flags: cor_flags, ..ev });
        }
        assert_eq!(live_t.max_diameter(), 26.);
        assert_eq!(live_t.samples(), fresh_t.samples());
        assert_eq!(live_t.fitted(), fresh_t.fitted());
        let (_, t_prof, _) = live_t.fitted().unwrap();
        let t_knots = t_prof.unwrap();
        assert!(t_knots.knots().first().unwrap().left() < 0.2 && t_knots.knots().last().unwrap().left() < 0.2);

        for preset in [layer_core::DefaultBrushPreset::Monoline, layer_core::DefaultBrushPreset::GPen] {
            let mut b = layer_core::default_brush(preset);
            b.diameter = 14.;
            let same_ink = layer_core::StrokeInk::from_brush(&b);
            let mut a = VectorStroke::new(20, b.clone(), PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
            let mut c = VectorStroke::new(20, b, PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
            for (i, &(ev, _)) in turn_events.iter().enumerate() {
                a.push(ev, ViewTransform::IDENTITY, None, None);
                c.push(ev, ViewTransform::IDENTITY, None, (i > 0).then_some(same_ink));
            }
            assert!(a.ink_changes.is_empty() && c.ink_changes.is_empty());
            assert_eq!(a.max_diameter(), 14.);
            assert_eq!(a.samples(), c.samples());
            assert_eq!(a.fitted(), c.fitted());
        }
    }

    #[test]
    fn live_paint_projection_prediction_withdrawal_correction_taper_stationary_dot_crossing_and_straight() {
        use layer_core::authored::vector::InkProfile;
        let mut mono = layer_core::default_brush(layer_core::DefaultBrushPreset::Monoline);
        mono.diameter = 10.;
        mono.stabilization.strength = 0.;
        mono.color_rgba_linear = [1., 0., 0., 1.];
        mono.opacity = 1.;
        mono.flow = 1.;
        let base = layer_core::StrokeInk::from_brush(&mono);
        let mk = |seq: u64, phase: PenPhase, x: f32, y: f32, pressure: f32, flags: SampleFlags| PenEvent {
            surface_position: layer_core::Point { x, y },
            pressure,
            flags,
            timestamp_ns: 1_000_000_000 + seq * 8_000_000,
            ..crate::test_support::event(seq, phase, x)
        };
        let eval_at_pt = |geo: &PathGeometry, stops: Vec<InkStop>, pt: [f64; 2]| {
            let ip = InkProfile::new(stops).unwrap();
            let sub = &geo.subpaths()[0];
            let curve = correct_line::SubpathCurve::from_subpath(sub, 0, 0, sub.segment_count() as u32, Affine64::default()).unwrap();
            let (s, _) = curve.nearest_point(pt);
            let (seg, raw_t) = curve.seg_t_of(s);
            let t = if sub.segment(seg).is_line() && raw_t > 0. && raw_t < 1. { 0.5 - ((1. - 2. * raw_t).clamp(-1., 1.).asin() / 3.).sin() } else { raw_t };
            ip.at(seg as u32, t)
        };

        let fb_pred = InstantFeedbackConfig { enabled: true, use_platform_prediction: true, ..Default::default() };
        let mut pred_s = VectorStroke::new(30, mono.clone(), PressureCurve::default(), [0.; 2], fb_pred, [1., 0., 0., 1., 0., 0.], 0.5);
        pred_s.push(mk(1, PenPhase::Down, 0., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        pred_s.push(mk(2, PenPhase::Move, 50., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { color: [0., 1., 0., 1.], flow: 0.4, ..base }));
        pred_s.push(mk(3, PenPhase::Move, 100., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { color: [0., 0., 1., 1.], flow: 0.8, ..base }));
        let pred_ev = mk(4, PenPhase::Move, 150., 50., 0.8, SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::PREDICTED.0));
        pred_s.push(pred_ev, ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { color: [1., 1., 0., 1.], flow: 0.1, ..base }));
        let prev_samps = pred_s.preview(Some(1_000_000_000 + 24_000_000), Some(1_000_000_000 + 32_000_000));
        assert!(prev_samps.last().unwrap().0[0] > 140., "preview extends through 50px prediction: {:?}", prev_samps.last());
        let (prev_geo, _, _) = polyline(&prev_samps).unwrap();
        let prev_stops = pred_s.ink_stops(&prev_geo, true).unwrap();
        let at50_pred = eval_at_pt(&prev_geo, prev_stops.clone(), [50., 50.]);
        let at100_pred = eval_at_pt(&prev_geo, prev_stops.clone(), [100., 50.]);
        let at150_pred = eval_at_pt(&prev_geo, prev_stops, [150., 50.]);
        assert!((at50_pred.rgba[1] - 1.).abs() < 0.05 && (at50_pred.flow - 0.4).abs() < 0.05, "halfway stays at 50px with prediction: {at50_pred:?}");
        assert!((at100_pred.rgba[2] - 1.).abs() < 0.05 && (at100_pred.flow - 0.8).abs() < 0.05, "real end at 100px: {at100_pred:?}");
        assert!((at150_pred.rgba[2] - 1.).abs() < 0.05 && (at150_pred.flow - 0.8).abs() < 0.05, "prediction holds last real paint: {at150_pred:?}");

        pred_s.push(mk(5, PenPhase::Move, 100., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        let withdrawn_samps = pred_s.preview(Some(1_000_000_000 + 40_000_000), Some(1_000_000_000 + 40_000_000));
        assert!((withdrawn_samps.last().unwrap().0[0] - 100.).abs() < 1., "withdrawn preview ends at 100px");
        let (w_geo, _, _) = polyline(&withdrawn_samps).unwrap();
        let at50_w = eval_at_pt(&w_geo, pred_s.ink_stops(&w_geo, true).unwrap(), [50., 50.]);
        assert!((at50_w.rgba[1] - 1.).abs() < 0.05 && (at50_w.flow - 0.4).abs() < 0.05, "withdrawn preview keeps halfway at 50px: {at50_w:?}");

        pred_s.push(mk(6, PenPhase::Up, 100., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        let (fit_geo, _, _) = pred_s.fitted().unwrap();
        let at50_lift = eval_at_pt(&fit_geo, pred_s.ink_stops(&fit_geo, false).unwrap(), [50., 50.]);
        assert!((at50_lift.rgba[1] - 1.).abs() < 0.05 && (at50_lift.flow - 0.4).abs() < 0.05, "lift keeps halfway at 50px: {at50_lift:?}");

        let est = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
        let cor = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0);
        let mut cor_s = VectorStroke::new(31, mono.clone(), PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        cor_s.push(mk(1, PenPhase::Down, 0., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        cor_s.push(mk(2, PenPhase::Move, 40., 50., 0.8, est), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { color: [0., 1., 0., 1.], flow: 0.5, ..base }));
        cor_s.push(mk(3, PenPhase::Up, 100., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { color: [0., 0., 1., 1.], flow: 1., ..base }));
        let rev_before = cor_s.paint_revision();
        assert!(cor_s.correct(mk(2, PenPhase::Move, 70., 50., 0.8, cor)));
        assert!(cor_s.paint_revision() > rev_before, "moving correction bumps paint_revision");
        let (c_geo, _, _) = cor_s.fitted().unwrap();
        let at70 = eval_at_pt(&c_geo, cor_s.ink_stops(&c_geo, false).unwrap(), [70., 50.]);
        assert!((at70.rgba[1] - 1.).abs() < 0.05 && (at70.flow - 0.5).abs() < 0.05, "correction moves green to 70px: {at70:?}");

        let mut gpen = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        gpen.diameter = 12.;
        gpen.color_rgba_linear = [1., 0., 0., 1.];
        gpen.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [2., 3.], pointiness: 1., ..Default::default() };
        let gp_base = layer_core::StrokeInk::from_brush(&gpen);
        let mut tap = VectorStroke::new(32, gpen, PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        for i in 0..=20 {
            let phase = if i == 0 { PenPhase::Down } else if i == 20 { PenPhase::Up } else { PenPhase::Move };
            let ink = match i { 10 => Some(layer_core::StrokeInk { color: [0., 1., 0., 1.], flow: 0.3, ..gp_base }), 20 => Some(layer_core::StrokeInk { color: [0., 0., 1., 1.], flow: 1., ..gp_base }), _ => None };
            tap.push(mk(i + 1, phase, i as f32 * 10., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, ink);
        }
        let (t_geo, _, _) = tap.fitted().unwrap();
        let t_stops = tap.ink_stops(&t_geo, false).unwrap();
        assert!(InkProfile::new(t_stops.clone()).unwrap().validate_for(t_geo.segment_count()).is_ok());
        assert!((eval_at_pt(&t_geo, t_stops, [100., 50.]).rgba[1] - 1.).abs() < 0.15);

        let mut stat = VectorStroke::new(33, mono.clone(), PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        stat.push(mk(1, PenPhase::Down, 0., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        stat.push(mk(2, PenPhase::Move, 50., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { color: [0., 1., 0., 1.], ..base }));
        stat.push(mk(3, PenPhase::Move, 50., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { color: [0., 0., 1., 1.], flow: 0.25, ..base }));
        stat.push(mk(4, PenPhase::Up, 100., 50., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { color: [1., 0., 0., 1.], flow: 1., ..base }));
        let (st_geo, _, _) = stat.fitted().unwrap();
        let st_stops = stat.ink_stops(&st_geo, false).unwrap();
        let at50_stat = eval_at_pt(&st_geo, st_stops.clone(), [50., 50.]);
        let at100_stat = eval_at_pt(&st_geo, st_stops, [100., 50.]);
        assert!((at50_stat.rgba[2] - 1.).abs() < 0.05 && (at50_stat.flow - 0.25).abs() < 0.05, "stationary replacement keeps last write blue: {at50_stat:?}");
        assert!((at100_stat.rgba[0] - 1.).abs() < 0.05 && (at100_stat.flow - 1.).abs() < 0.05, "return restores red at end: {at100_stat:?}");

        let mut dot_brush = mono.clone();
        dot_brush.opacity = 0.4;
        let dot_base = layer_core::StrokeInk::from_brush(&dot_brush);
        let mut dot = VectorStroke::new(34, dot_brush, PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        dot.push(mk(1, PenPhase::Down, 40., 40., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        dot.push(mk(2, PenPhase::Up, 40., 40., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { color: [0., 1., 0., 0.5], flow: 0.5, ..dot_base }));
        let dot_geo = PathGeometry::new(vec![Subpath::new(&[Anchor::corner([40., 40.])], false)]).unwrap();
        let dot_stops = dot.ink_stops(&dot_geo, false).unwrap();
        assert_eq!(dot_stops.len(), 1);
        assert!((dot_stops[0].rgba[1] - 1.).abs() < 1e-5 && (dot_stops[0].rgba[3] - 0.2).abs() < 1e-5 && (dot_stops[0].flow - 0.5).abs() < 1e-5);

        let mut cross_zero = VectorStroke::new(35, mono.clone(), PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        let mut cross_full = VectorStroke::new(35, mono.clone(), PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        let n_cross = 60usize;
        for i in 0..=n_cross {
            let phase = if i == 0 { PenPhase::Down } else if i == n_cross { PenPhase::Up } else { PenPhase::Move };
            let a = std::f32::consts::TAU * (i as f32 / n_cross as f32);
            let x = 200. + 80. * a.sin();
            let y = 200. + 50. * (2. * a).sin();
            let ev = mk(i as u64 + 1, phase, x, y, 0.8, SampleFlags::PRIMARY);
            let ink_zero = match i {
                0..=2 => None,
                3..=30 if i == 30 => Some(layer_core::StrokeInk { color: [0., 1., 0., 1.], flow: 0., ..base }),
                45 => Some(layer_core::StrokeInk { color: [0., 0., 1., 1.], flow: 1., ..base }),
                60 => Some(layer_core::StrokeInk { color: [1., 0., 0., 1.], flow: 0.5, ..base }),
                _ => None,
            };
            cross_zero.push(ev, ViewTransform::IDENTITY, None, ink_zero);
            cross_full.push(ev, ViewTransform::IDENTITY, None, None);
        }
        assert_eq!(cross_zero.samples(), cross_full.samples(), "zero flow at crossing keeps byte-for-byte identical samples");
        let (cz_fit, cf_fit) = (cross_zero.fitted().unwrap(), cross_full.fitted().unwrap());
        assert_eq!(cz_fit, cf_fit, "zero flow at crossing keeps byte-for-byte identical geometry and widths");
        let cz_stops = cross_zero.ink_stops(&cz_fit.0, false).unwrap();
        let cz_ip = InkProfile::new(cz_stops.clone()).unwrap();
        assert!(cz_ip.validate_for(cz_fit.0.segment_count()).is_ok());
        assert!(cz_stops.iter().any(|s| s.flow == 0. && (s.rgba[1] - 1.).abs() < 1e-4));
        assert!((cz_stops.last().unwrap().flow - 0.5).abs() < 1e-4);

        let mut st_15625 = VectorStroke::new(36, mono.clone(), PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        st_15625.push(mk(1, PenPhase::Down, 0., 0., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, None);
        st_15625.push(mk(2, PenPhase::Move, 25., 0., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { color: [0., 1., 0., 1.], flow: 0.5, ..base }));
        st_15625.push(mk(3, PenPhase::Up, 160., 0., 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, Some(layer_core::StrokeInk { color: [0., 0., 1., 1.], flow: 1., ..base }));
        let straight_geo = PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0., 0.]), Anchor::corner([160., 0.])], false)]).unwrap();
        let st_stops = st_15625.ink_stops(&straight_geo, false).unwrap();
        let green_stop = st_stops.iter().find(|s| (s.rgba[1] - 1.).abs() < 1e-4).expect("green stop at 15.625%");
        assert_eq!(green_stop.segment, 0);
        assert!((green_stop.t - 0.25).abs() < 1e-5, "15.625% on straight maps to cubic t=0.25: {green_stop:?}");

        let closed_sq = PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0., 0.]), Anchor::corner([100., 0.]), Anchor::corner([100., 100.]), Anchor::corner([0., 100.])], true)]).unwrap();
        let mut sq_s = VectorStroke::new(37, mono, PressureCurve::default(), [0.; 2], InstantFeedbackConfig::default(), [1., 0., 0., 1., 0., 0.], 0.5);
        for (seq, phase, x, y, ink) in [
            (1, PenPhase::Down, 0., 0., None),
            (2, PenPhase::Move, 100., 0., None),
            (3, PenPhase::Move, 100., 100., Some(layer_core::StrokeInk { color: [0., 1., 0., 1.], ..base })),
            (4, PenPhase::Move, 0., 100., None),
            (5, PenPhase::Up, 0., 0., Some(layer_core::StrokeInk { color: [0., 0., 1., 1.], flow: 0.25, ..base })),
        ] {
            sq_s.push(mk(seq, phase, x, y, 0.8, SampleFlags::PRIMARY), ViewTransform::IDENTITY, None, ink);
        }
        let sq_stops = sq_s.ink_stops(&closed_sq, false).unwrap();
        let last = sq_stops.last().unwrap();
        assert_eq!((last.segment, last.t), (3, 1.), "closed end pins (last_seg, 1.0) without wrapping: {sq_stops:?}");
        assert!((last.rgba[2] - 1.).abs() < 1e-4 && (last.flow - 0.25).abs() < 1e-4);
    }
}
