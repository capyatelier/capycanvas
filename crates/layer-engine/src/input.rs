//! Platform-neutral input records and the engine ingress queue.
//!
//! A platform adapter pushes complete event-history batches into a bounded SPSC
//! queue without locking or allocating. The engine consumes those events,
//! maps physical-surface coordinates through the matching view transform, and
//! keeps predicted points separate from document truth.

use layer_core::{Point, StrokePoint};
use rtrb::{Consumer, Producer, PushError, RingBuffer};
use std::sync::Arc;

pub use content_input::{PenPhase, SampleFlags, ToolKind};

/// Stable C-compatible event written directly by platform adapters.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PenEvent {
    pub device_id: u64,
    pub sequence: u64,
    /// Monotonic platform timestamp converted to nanoseconds.
    pub timestamp_ns: u64,
    /// Identifies the exact screen-to-document transform seen by the callback.
    pub view_revision: u64,
    /// Position in physical surface pixels, never logical UI points.
    pub surface_position: Point,
    pub pressure: f32,
    /// Signed barrel angles projected onto the surface XZ and YZ planes.
    pub tilt_radians: [f32; 2],
    pub twist_radians: f32,
    pub distance: f32,
    pub phase: PenPhase,
    pub tool: ToolKind,
    pub flags: SampleFlags,
}
impl PenEvent {
    pub fn from_sample(batch: &content_input::ContentBatch, sample: &content_input::ValidatedSample, sequence: u64) -> Self {
        Self {
            device_id: batch.device().id,
            sequence: sample.estimate.map_or(sequence, |estimate| estimate.token.get()),
            timestamp_ns: sample.time_ns,
            view_revision: batch.view_revision(),
            surface_position: Point { x: sample.position[0], y: sample.position[1] },
            pressure: sample.pressure,
            tilt_radians: sample.tilt,
            twist_radians: sample.twist,
            distance: sample.distance,
            phase: sample.phase,
            tool: batch.tool(),
            flags: batch.sample_flags(sample),
        }
    }
    pub fn is_finite(self)->bool {
        [self.surface_position.x,self.surface_position.y,self.pressure,self.tilt_radians[0],self.tilt_radians[1],
            self.twist_radians,self.distance].into_iter().all(f32::is_finite)
    }
}

const TILTING_PENS: usize = 16;
const LEAN_SETTLE_SECONDS: f32 = 0.04;
const STEADY_LEAN: f32 = std::f32::consts::PI / 12.;

struct TiltingPen { device_id: u64, toward: [f32; 2], timestamp_ns: u64 }

impl TiltingPen {
    fn steady(&mut self, tilt_radians: [f32; 2], timestamp_ns: Option<u64>) -> [f32; 2] {
        let tilt = radial_tilt(tilt_radians);
        let lean = tilt[0].hypot(tilt[1]);
        if lean == 0. { return tilt_radians; }
        let along = tilt.map(|axis| axis / lean);
        if let Some(now) = timestamp_ns.filter(|now| *now > self.timestamp_ns) {
            let seconds = (now - self.timestamp_ns) as f32 * 1e-9;
            let follow = 1. - (-seconds * (lean / STEADY_LEAN).min(1.) / LEAN_SETTLE_SECONDS).exp();
            self.toward = std::array::from_fn(|axis| self.toward[axis] + follow * (along[axis] - self.toward[axis]));
            self.timestamp_ns = now;
        }
        let length = self.toward[0].hypot(self.toward[1]);
        if self.toward == along || length == 0. { return tilt_radians; }
        let (side, up) = lean.sin_cos();
        self.toward.map(|axis| (side * axis / length).atan2(up))
    }
}

pub struct PenInput {
    contacts: Box<[Option<PenEvent>]>,
    tilting: std::collections::VecDeque<TiltingPen>,
}
impl Default for PenInput {
    fn default()->Self {Self {contacts:vec![None;16].into_boxed_slice(),tilting:Default::default()}}
}
impl PenInput {
    pub fn take_held(&mut self) -> Vec<PenEvent> {self.take_held_if(|_| true)}
    pub fn take_held_if(&mut self, mut pred: impl FnMut(&PenEvent) -> bool) -> Vec<PenEvent> {
        self.contacts.iter_mut().filter_map(|slot| slot.filter(&mut pred).and_then(|_| slot.take())).collect()
    }
    pub fn cancel(&mut self, id:u64, tool:ToolKind) -> Option<PenEvent> {
        let slot=self.contacts.iter().position(|previous|previous.is_some_and(|p|p.device_id==id && p.tool.pointer_class()==tool.pointer_class()))?;
        self.contacts[slot].take().map(|previous|PenEvent {phase:PenPhase::Cancel,..previous})
    }
    pub fn filter(&mut self, mut event: PenEvent) -> Option<PenEvent> {
        let real=!event.flags.contains(SampleFlags::PREDICTED) && !event.flags.contains(SampleFlags::CORRECTION);
        let contact=self.contacts.iter().position(|previous| previous.is_some_and(|p|p.device_id==event.device_id
            && p.tool.pointer_class()==event.tool.pointer_class()));
        if !event.is_finite() {
            if !real || !matches!(event.phase,PenPhase::Up|PenPhase::Cancel) {return None;}
            let previous=self.contacts[contact?]?;
            event=PenEvent {phase:PenPhase::Cancel,sequence:event.sequence,
                timestamp_ns:event.timestamp_ns.max(previous.timestamp_ns),..previous};
        }
        if event.tool.is_pen() {
            if event.tilt_radians!=[0.;2] && !self.tilting.iter().any(|pen|pen.device_id==event.device_id) {
                if self.tilting.len()==TILTING_PENS {self.tilting.pop_front();}
                self.tilting.push_back(TiltingPen {device_id:event.device_id,toward:[0.;2],timestamp_ns:0});
            }
            if let Some(pen)=self.tilting.iter_mut().find(|pen|pen.device_id==event.device_id) {
                event.flags.0|=SampleFlags::MEASURED_TILT.0;
                event.tilt_radians=pen.steady(event.tilt_radians,real.then_some(event.timestamp_ns));
            }
        }
        if real {
            match event.phase {
                PenPhase::Down => {
                    let slot=contact.or_else(||self.contacts.iter().position(Option::is_none))?;
                    self.contacts[slot]=Some(event);
                },
                PenPhase::Move => if let Some(slot)=contact {
                    if let Some(previous)=self.contacts[slot] && event.timestamp_ns < previous.timestamp_ns {
                        return None;
                    }
                    self.contacts[slot]=Some(event);
                },
                PenPhase::Up => if let Some(slot)=contact
                    && let Some(previous)=self.contacts[slot].take()
                {
                    event.timestamp_ns=event.timestamp_ns.max(previous.timestamp_ns);
                },
                PenPhase::Cancel => if let Some(slot)=contact
                    && let Some(previous)=self.contacts[slot].take()
                {
                    event=PenEvent {phase:PenPhase::Cancel,sequence:event.sequence,
                        timestamp_ns:event.timestamp_ns.max(previous.timestamp_ns),..previous};
                },
                PenPhase::Hover=>{},
            }
        } else if event.flags.contains(SampleFlags::PREDICTED) {
            let previous=contact.and_then(|slot|self.contacts[slot])?;
            if event.timestamp_ns <= previous.timestamp_ns {
                return None;
            }
        }
        Some(event)
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(from = "layer_core::PressureResponse", into = "layer_core::PressureResponse")]
pub struct PressureCurve(Arc<PressureMapping>);

#[derive(Debug, PartialEq)]
struct PressureMapping { source: layer_core::PressureResponse, samples: Box<[f32]> }

impl Default for PressureCurve {
    fn default() -> Self {
        layer_core::PressureResponse::linear().into()
    }
}

impl PressureCurve {
    pub fn map(&self, raw: f32) -> f32 {
        let x = if raw.is_finite() { raw.clamp(0., 1.) * 1024. } else { 0. };
        let index = (x as usize).min(1023);
        let [a, b] = [self.0.samples[index], self.0.samples[index + 1]];
        if b - a > 0.001 { self.0.source.map(raw) } else { a + (b - a) * (x - index as f32) }
    }
}

impl From<layer_core::PressureResponse> for PressureCurve {
    fn from(source: layer_core::PressureResponse) -> Self {
        let samples = (0..=1024).map(|i| source.map(i as f32 / 1024.)).collect();
        Self(Arc::new(PressureMapping { source, samples }))
    }
}
impl From<PressureCurve> for layer_core::PressureResponse {
    fn from(curve: PressureCurve) -> Self { curve.0.source.clone() }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(from = "TiltWire", into = "TiltWire")]
pub struct TiltCurve {
    response: PressureCurve,
    extent: [f32; 2],
    axes: layer_core::TiltAxes,
    identity: bool,
}
#[derive(serde::Serialize, serde::Deserialize)]
struct TiltWire { response: PressureCurve, extent: [f32; 2], axes: layer_core::TiltAxes }
impl From<TiltWire> for TiltCurve {
    fn from(TiltWire { response, extent, axes }: TiltWire) -> Self { Self::settled(response, extent, axes) }
}
impl From<TiltCurve> for TiltWire {
    fn from(TiltCurve { response, extent, axes, .. }: TiltCurve) -> Self { Self { response, extent, axes } }
}
impl Default for TiltCurve {
    fn default() -> Self { Self::new(&layer_core::TiltCalibration::default(), layer_core::TiltAxes::default()) }
}
impl TiltCurve {
    pub fn new(source: &layer_core::TiltCalibration, frame: layer_core::TiltAxes) -> Self {
        Self {response:source.response.normalized().clone().into(),extent:source.response.extent(),axes:Default::default(),identity:false}
            .with_axes(source.axes,frame)
    }
    pub fn response_matches(&self,response:&layer_core::TiltResponse)->bool {
        self.extent==response.extent() && &self.response.0.source==response.normalized()
    }
    pub fn with_axes(&self,axes:layer_core::TiltAxes,frame:layer_core::TiltAxes)->Self {
        Self::settled(self.response.clone(),self.extent,axes.in_frame(frame))
    }
    fn settled(response:PressureCurve,extent:[f32;2],axes:layer_core::TiltAxes)->Self {
        let identity=axes==layer_core::TiltAxes::default() && extent==[1.,1.] && response.0.source.points()==[[0.,0.],[1.,1.]];
        Self {response,extent,axes,identity}
    }
    pub fn map(&self, radial: [f32; 2]) -> [f32; 2] {
        if self.identity { return radial; }
        let angle=radial[0].hypot(radial[1]);
        if angle == 0. { return [0.;2]; }
        let adjusted=self.response(angle/std::f32::consts::FRAC_PI_2)*std::f32::consts::FRAC_PI_2;
        self.axes.apply(radial.map(|v|v*adjusted/angle))
    }
    pub fn response(&self, input: f32) -> f32 { self.response.map(input/self.extent[0])*self.extent[1] }
    pub fn projected(&self, angles: [f32; 2]) -> [f32; 2] { self.map(radial_tilt(angles)) }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ViewTransform {
    pub revision: u64,
    /// Affine transform `[a, b, c, d, tx, ty]`.
    pub surface_to_document: [f32; 6],
}

impl ViewTransform {
    pub const IDENTITY: Self = Self {
        revision: 0,
        surface_to_document: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };

    pub fn map(self, point: Point) -> Point {
        let [a, b, c, d, tx, ty] = self.surface_to_document;
        Point {
            x: a.mul_add(point.x, c.mul_add(point.y, tx)),
            y: b.mul_add(point.x, d.mul_add(point.y, ty)),
        }
    }
}

pub fn to_stroke_point(
    event: PenEvent,
    transform: ViewTransform,
    curve: PressureCurve,
    stroke_start_ns: u64,
) -> StrokePoint {
    point_from_tilt(event, transform, curve, stroke_start_ns, radial_tilt(event.tilt_radians))
}

pub(crate) fn calibrated_stroke_point(event: PenEvent, transform: ViewTransform, curve: PressureCurve,
    tilt: &TiltCurve, stroke_start_ns: u64) -> StrokePoint {
    point_from_tilt(event, transform, curve, stroke_start_ns, tilt.projected(event.tilt_radians))
}

fn point_from_tilt(event: PenEvent, transform: ViewTransform, curve: PressureCurve,
    stroke_start_ns: u64, tilt: [f32; 2]) -> StrokePoint {
    // Stylus orientation lives in the document just like position. Preserve
    // tilt magnitude through zoom; rotate/reflect its direction with the view.
    let [a, b, c, d, _, _] = transform.surface_to_document;
    let map_direction = |vector: [f32; 2]| {
        let mapped = [
            a.mul_add(vector[0], c * vector[1]),
            b.mul_add(vector[0], d * vector[1]),
        ];
        let scale = vector[0].hypot(vector[1]) / mapped[0].hypot(mapped[1]).max(f32::MIN_POSITIVE);
        [mapped[0] * scale, mapped[1] * scale]
    };
    let twist_axis = map_direction([event.twist_radians.cos(), event.twist_radians.sin()]);
    StrokePoint {
        position: transform.map(event.surface_position),
        pressure: curve.map(event.pressure),
        tilt: map_direction(tilt),
        twist: twist_axis[1]
            .atan2(twist_axis[0])
            .rem_euclid(std::f32::consts::TAU),
        elapsed_micros: event
            .timestamp_ns
            .saturating_sub(stroke_start_ns)
            .saturating_div(1_000)
            .min(u32::MAX as u64) as u32,
    }
}

fn radial_tilt(angles: [f32; 2]) -> [f32; 2] {
    let [(sx, cx), (sy, cy)] = angles.map(|angle| {
        let (sin, cos) = angle.clamp(-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2).sin_cos();
        (sin, cos.max(0.))
    });
    let mut direction = [sx * cy, sy * cx];
    let mut length = direction[0].hypot(direction[1]);
    if length == 0. && cx == 0. && cy == 0. {
        direction = [sx, sy];
        length = direction[0].hypot(direction[1]);
    }
    let inclination = length.atan2(cx * cy);
    let scale = inclination / length.max(f32::MIN_POSITIVE);
    direction.map(|axis| axis * scale)
}

/// The input-adapter half of a bounded, allocation-free SPSC queue.
pub struct InputProducer<T> {
    inner: Producer<T>,
}

/// The engine-owner half of a bounded, allocation-free SPSC queue.
pub struct InputConsumer<T> {
    inner: std::cell::RefCell<Consumer<T>>,
}

pub fn input_queue<T>(capacity: usize) -> (InputProducer<T>, InputConsumer<T>) {
    let (producer, consumer) = RingBuffer::new(capacity.max(2));
    (
        InputProducer { inner: producer },
        InputConsumer { inner: consumer.into() },
    )
}

impl<T> InputProducer<T> {
    pub fn free_slots(&self) -> usize {
        self.inner.slots()
    }
    /// Returns the event to the adapter if the queue is full. Never blocks.
    pub fn push(&mut self, event: T) -> Result<(), T> {
        self.inner
            .push(event)
            .map_err(|PushError::Full(event)| event)
    }
}

impl<T> InputConsumer<T> {
    pub fn is_empty(&self) -> bool {
        self.inner.borrow().is_empty()
    }
    pub fn len(&self) -> usize {
        self.inner.borrow().slots()
    }
    pub fn pop(&mut self) -> Option<T> {
        self.inner.get_mut().pop().ok()
    }
    pub fn peek(&self) -> Option<std::cell::Ref<'_, T>> {
        std::cell::Ref::filter_map(self.inner.borrow(), |inner| inner.peek().ok()).ok()
    }
    pub fn contains(&self, found: impl Fn(&T) -> bool) -> bool {
        let mut inner = self.inner.borrow_mut();
        let slots = inner.slots();
        inner.read_chunk(slots).is_ok_and(|chunk| { let (first, second) = chunk.as_slices(); first.iter().chain(second).any(found) })
    }
    pub fn find(&self, found: impl Fn(&T) -> bool) -> Option<T> where T: Copy {
        let mut inner = self.inner.borrow_mut();
        let slots = inner.slots();
        inner.read_chunk(slots).ok().and_then(|chunk| { let (first, second) = chunk.as_slices(); first.iter().chain(second).find(|item| found(item)).copied() })
    }
    pub fn for_each(&self, mut visit: impl FnMut(&T)) {
        let mut inner = self.inner.borrow_mut();
        let slots = inner.slots();
        if let Ok(chunk) = inner.read_chunk(slots) {
            let (first, second) = chunk.as_slices();
            first.iter().chain(second).for_each(&mut visit);
        }
    }
}

const PREDICTED_POINTS: usize = 32;

pub(crate) fn extend_prediction(predicted: &mut Vec<StrokePoint>, point: StrokePoint) {
    if predicted.last().is_some_and(|last| point.elapsed_micros <= last.elapsed_micros) {
        predicted.clear();
    } else if predicted.len() == PREDICTED_POINTS {
        predicted.remove(0);
    }
    predicted.push(point);
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CurveStep { pub position: Point, pub fill: Option<(layer_core::GuideCurve, f64, f64, f64)> }
impl CurveStep {
    pub(crate) fn translated(self, delta: Point) -> Self {
        Self {
            position: Point { x: self.position.x + delta.x, y: self.position.y + delta.y },
            fill: self.fill.map(|(curve, from, to, tol)| (curve.translated(delta), from, to, tol)),
        }
    }
}

#[derive(Debug, Default)]
pub struct StrokeBuilder {
    real: Vec<StrokePoint>,
    filled: Option<Vec<f32>>,
    sample_ns: Option<Vec<u64>>,
    predicted: Vec<StrokePoint>,
    start_ns: Option<u64>,
    last_event: Option<PenEvent>,
    tilt: TiltCurve,
}

impl StrokeBuilder {
    pub fn with_capacity(samples: usize) -> Self {
        Self {
            real: Vec::with_capacity(samples),
            filled: None,
            sample_ns: None,
            predicted: Vec::with_capacity(PREDICTED_POINTS),
            start_ns: None,
            last_event: None,
            tilt: TiltCurve::default(),
        }
    }

    pub(crate) fn begin(
        &mut self,
        event: PenEvent,
        transform: ViewTransform,
        curve: PressureCurve,
        tilt: TiltCurve,
        step: Option<CurveStep>,
    ) {
        self.real.clear();
        self.filled = None;
        if let Some(sample_ns) = &mut self.sample_ns { sample_ns.clear(); }
        self.predicted.clear();
        self.start_ns = Some(event.timestamp_ns);
        self.tilt = tilt;
        self.push(event, transform, curve, step);
    }

    pub(crate) fn push(
        &mut self,
        event: PenEvent,
        transform: ViewTransform,
        curve: PressureCurve,
        step: Option<CurveStep>,
    ) {
        let Some(start_ns) = self.start_ns else {
            return;
        };
        if !event.is_finite() {
            return;
        }
        let mut point = calibrated_stroke_point(event, transform, curve, &self.tilt, start_ns);
        if let Some(step) = step { point.position = step.position; }
        if event.flags.contains(SampleFlags::PREDICTED) {
            if self.real.last().is_some_and(|last| point.elapsed_micros <= last.elapsed_micros) {
                return;
            }
            extend_prediction(&mut self.predicted, point);
        } else {
            if let Some(last) = self.real.last() {
                point.elapsed_micros = point.elapsed_micros.max(last.elapsed_micros);
            }
            self.predicted.clear();
            self.last_event = Some(event);
            let sample_time = self.sample_ns.as_ref().map(|ns| {
                let latest = ns.last().copied().unwrap_or(0);
                if matches!(event.phase, PenPhase::Down | PenPhase::Move) { latest.max(event.timestamp_ns) } else { latest }
            });
            if let Some(step) = step && let (Some(prev), Some((curve, from, to, tol))) = (self.real.last().copied(), step.fill)
                && curve.steps(from, to, tol) > 1
            {
                let filled = self.filled.get_or_insert_with(|| vec![0.; self.real.len()]);
                for (u, pos) in curve.between(from, to, tol) {
                    let mut mid = crate::brush::interpolate_point(prev, point, u);
                    mid.position = pos;
                    self.real.push(mid);
                    filled.push(u);
                    if let (Some(ns), Some(t)) = (&mut self.sample_ns, sample_time) { ns.push(t); }
                }
            }
            self.real.push(point);
            if let Some(filled) = &mut self.filled { filled.push(0.); }
            if let (Some(ns), Some(t)) = (&mut self.sample_ns, sample_time) { ns.push(t); }
        }
    }

    pub(crate) fn correct_curved(
        &mut self,
        indices: &[usize],
        consumed: usize,
        calibrated: StrokePoint,
        mut on_replace: impl FnMut(usize, StrokePoint),
    ) -> (bool, Option<usize>) {
        let (mut changed, mut first_index) = (false, None);
        for &index in indices {
            if index < consumed || index >= self.real.len() || self.filled.as_deref().and_then(|f| f.get(index)).is_some_and(|&u| u > 0.) { continue; }
            let old = self.real[index];
            let new = StrokePoint { position: old.position, elapsed_micros: old.elapsed_micros, ..calibrated };
            if new != old {
                self.real[index] = new;
                on_replace(index, new);
                changed = true;
                first_index = Some(first_index.map_or(index, |cur: usize| cur.min(index)));
            }
            let Some(filled) = self.filled.as_deref() else { continue };
            let (mut left, mut right) = (index, index + 1);
            while left > 0 && filled[left - 1] > 0. { left -= 1; }
            while right < self.real.len() && filled[right] > 0. { right += 1; }
            for (a_idx, b_idx) in [(left > 0 && left < index).then_some((left - 1, index)), (right < self.real.len() && right > index + 1).then_some((index, right))].into_iter().flatten() {
                let (a, b) = (self.real[a_idx], self.real[b_idx]);
                for idx in (a_idx + 1).max(consumed)..b_idx {
                    let old = self.real[idx];
                    let updated = StrokePoint { position: old.position, elapsed_micros: old.elapsed_micros, ..crate::brush::interpolate_point(a, b, filled[idx]) };
                    if updated != old { self.real[idx] = updated; on_replace(idx, updated); changed = true; }
                }
            }
        }
        (changed, first_index)
    }

    pub fn real_points(&self) -> &[StrokePoint] {
        &self.real
    }

    pub(crate) fn filled_fraction(&self, index: usize) -> Option<f32> {
        self.filled.as_deref().and_then(|filled| filled.get(index).copied()).filter(|&u| u > 0.0)
    }

    pub(crate) fn record_sample_times(&mut self, recorded: bool) {
        if recorded != self.sample_ns.is_some() {
            self.sample_ns = recorded.then(|| {
                let mut sample_ns = Vec::with_capacity(self.real.capacity());
                sample_ns.resize(self.real.len(), 0);
                sample_ns
            });
        }
    }

    #[cfg(test)]
    pub(crate) fn records_sample_times(&self) -> bool {
        self.sample_ns.is_some()
    }

    pub(crate) fn sample_ns_through(&self, index: usize) -> Option<u64> {
        self.sample_ns.as_ref()?.get(index).copied().filter(|&ns| ns != 0)
    }

    pub(crate) fn last_event(&self) -> Option<PenEvent> { self.last_event }

    pub(crate) fn ending(&self) -> bool {
        self.last_event
            .is_some_and(|event| event.phase == PenPhase::Up)
    }

    pub fn predicted_points(&self) -> &[StrokePoint] {
        &self.predicted
    }

    pub(crate) fn truncate_real(&mut self, len: usize) {
        if len >= self.real.len() { return; }
        self.real.truncate(len);
        if let Some(filled) = &mut self.filled { filled.truncate(len); }
        if let Some(sample_ns) = &mut self.sample_ns { sample_ns.truncate(len); }
        self.predicted.clear();
        self.last_event = None;
    }

    pub(crate) fn replace_real(&mut self, index: usize, point: StrokePoint) -> bool {
        let moved = self.real[index].position != point.position;
        if moved { self.predicted.clear(); }
        self.real[index] = point;
        moved
    }

    pub fn elapsed_micros_at(&self, timestamp_ns: u64) -> Option<u32> {
        let start_ns = self.start_ns?;
        Some(
            timestamp_ns
                .saturating_sub(start_ns)
                .saturating_div(1_000)
                .min(u32::MAX as u64) as u32,
        )
    }

    /// Predicted points are intentionally never returned as document data.
    pub fn finish(&mut self) -> Option<Arc<[StrokePoint]>> {
        self.start_ns.take()?;
        self.last_event=None;
        self.predicted.clear();
        let points = Arc::from(self.real.as_slice());
        self.real.clear();
        self.filled = None;
        if let Some(sample_ns) = &mut self.sample_ns { sample_ns.clear(); }
        Some(points)
    }

    pub fn cancel(&mut self) {
        self.real.clear();
        self.filled = None;
        if let Some(sample_ns) = &mut self.sample_ns { sample_ns.clear(); }
        self.predicted.clear();
        self.start_ns = None;
        self.last_event = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    fn event(sequence: u64, predicted: bool) -> PenEvent {
        PenEvent {
            flags: if predicted {
                SampleFlags::PREDICTED
            } else {
                SampleFlags::NONE
            },
            ..crate::test_support::event(sequence, PenPhase::Move, sequence as f32)
        }
    }

    fn leaning(sequence: u64, phase: PenPhase, lean: f32, toward: f32) -> PenEvent {
        let (lean, toward) = (lean.to_radians(), toward.to_radians());
        let whole_degrees = |along: f32| (lean.sin() * along).atan2(lean.cos()).to_degrees().round().to_radians();
        PenEvent {
            tool: ToolKind::Pen, timestamp_ns: 1_000_000_000 + sequence * 4_000_000,
            tilt_radians: [toward.cos(), toward.sin()].map(whole_degrees),
            ..crate::test_support::event(sequence, phase, sequence as f32)
        }
    }

    fn lean_and_direction(event: PenEvent) -> [f32; 2] {
        let [x, y] = radial_tilt(event.tilt_radians);
        [x.hypot(y), y.atan2(x)].map(f32::to_degrees)
    }

    #[test]
    fn the_direction_a_pen_leans_to_is_steady_and_follows_the_wrist() {
        for (lean, most_noise, most_delay) in [(6., 1.2, 17.), (10., 0.8, 11.), (15., 0.6, 8.), (20., 0.6, 8.), (45., 0.5, 8.)] {
            let mut input = PenInput::default();
            let mut before: Option<f32> = None;
            for i in 0..200u64 {
                let shake = [0.35f32, -0.45, 0.1, 0.45, -0.2, -0.4, 0.3][i as usize % 7];
                let phase = match i { 0..50 => PenPhase::Hover, 50 => PenPhase::Down, _ => PenPhase::Move };
                let raw = leaning(i, phase, lean, 33. + (shake / lean.to_radians().sin()));
                let steady = input.filter(raw).unwrap();
                assert!((lean_and_direction(steady)[0] - lean_and_direction(raw)[0]).abs() < 0.001, "the filter leaves the lean alone");
                let toward = lean_and_direction(steady)[1];
                if i > 20 { assert!((toward - before.unwrap()).abs() < most_noise, "{lean} degrees, sample {i}: the direction jumps from {before:?} to {toward}"); }
                before = Some(toward);
                assert!((lean_and_direction(input.filter(steady).unwrap())[1] - toward).abs() < 0.001, "a sample that is seen twice stays as it is");
                let predicted = PenEvent { flags: SampleFlags::PREDICTED, ..leaning(i + 1, PenPhase::Move, lean, 80.) };
                if i > 50 { assert!((lean_and_direction(input.filter(predicted).unwrap())[1] - toward).abs() < 0.001, "a guess can't turn the pen"); }
            }
            for i in 200..325u64 {
                let wrist = 33. + (i - 200) as f32 * 0.72;
                let toward = lean_and_direction(input.filter(leaning(i, PenPhase::Move, lean, wrist)).unwrap())[1];
                let behind = (wrist - toward + 180.).rem_euclid(360.) - 180.;
                assert!((-3. ..most_delay + 3.).contains(&behind), "{lean} degrees, sample {i}: {behind} degrees behind the wrist");
            }
        }
    }

    #[test]
    fn a_pen_flicked_over_to_its_other_side_turns_the_tip_at_once() {
        for (lean, flick) in [(20f32, 15u64), (30., 15), (30., 30), (45., 20), (45., 50)] {
            let mut input = PenInput::default();
            let (mut toward, mut turned, mut arrived) = (33f32, 0., None);
            for i in 0..flick + 100 {
                let across = lean * (1. - 2. * (i.saturating_sub(50) as f32 / flick as f32).min(1.));
                let pen = leaning(i, PenPhase::Move, across.hypot(1.), 33. + 1f32.atan2(across).to_degrees());
                let raw = lean_and_direction(pen);
                let now = lean_and_direction(input.filter(pen).unwrap())[1];
                if across < 0. && raw[0] >= 15. { arrived.get_or_insert(i + 10); }
                if arrived.is_some_and(|arrived| i >= arrived) {
                    assert!(((now - raw[1] + 180.).rem_euclid(360.) - 180.).abs() < 30., "{lean} degrees in {flick} samples: 40 ms after the flick the tip points to {now}, the pen to {}", raw[1]);
                }
                turned += ((now - toward + 180.).rem_euclid(360.) - 180.).abs();
                toward = now;
            }
            assert!(turned < 200., "{lean} degrees in {flick} samples: the tip turns {turned} degrees to reach the other side");
        }
    }

    #[test]
    fn invalid_predictions_and_corrections_cannot_replace_real_contact_data() {
        let mut input=PenInput::default();
        let down=crate::test_support::event(1,PenPhase::Down,16.);
        assert_eq!(input.filter(down),Some(down));
        for flag in [SampleFlags::PREDICTED,SampleFlags::CORRECTION] {
            let mut bad=crate::test_support::event(22,PenPhase::Up,32.);
            bad.flags=flag;bad.pressure=f32::NAN;
            assert!(input.filter(bad).is_none());
            let valid=PenEvent {pressure:0.6,..bad};
            assert_eq!(input.filter(valid),Some(valid));
        }
        let mut release=crate::test_support::event(40,PenPhase::Up,64.);
        release.surface_position.x=f32::NAN;
        let cancel=input.filter(release).unwrap();
        assert_eq!(cancel,PenEvent {phase:PenPhase::Cancel,sequence:release.sequence,timestamp_ns:release.timestamp_ns,..down});
        assert!(input.filter(release).is_none());
    }

    #[test]
    fn finite_cancel_uses_last_accepted_position_not_incoming_coordinates() {
        let mut input = PenInput::default();
        let down = PenEvent {
            surface_position: Point { x: 780.0, y: 1101.0 },
            ..crate::test_support::event(1, PenPhase::Down, 780.0)
        };
        let moved = PenEvent {
            surface_position: Point { x: 809.0, y: 1101.0 },
            ..crate::test_support::event(2, PenPhase::Move, 809.0)
        };
        assert_eq!(input.filter(down), Some(down));
        assert_eq!(input.filter(moved), Some(moved));
        let bogus_cancel = PenEvent {
            surface_position: Point { x: 791.0, y: 1459.0 },
            ..crate::test_support::event(3, PenPhase::Cancel, 791.0)
        };
        let filtered = input.filter(bogus_cancel).unwrap();
        assert_eq!(filtered.phase, PenPhase::Cancel);
        assert_eq!(filtered.surface_position, moved.surface_position);
    }

    #[test]
    fn numerical_admission_bounds_contacts_and_cancels_only_matching_identity() {
        let mut input=PenInput::default();
        for device_id in 0..16 {
            let down=PenEvent {device_id,..crate::test_support::event(1,PenPhase::Down,device_id as f32)};
            assert_eq!(input.filter(down),Some(down));
        }
        assert!(input.filter(PenEvent {device_id:16,..crate::test_support::event(1,PenPhase::Down,16.)}).is_none());
        assert_eq!(input.cancel(5,ToolKind::Pen).unwrap().device_id,5);
        assert!(input.cancel(5,ToolKind::Pen).is_none());
        assert!(input.filter(PenEvent {device_id:16,..crate::test_support::event(2,PenPhase::Down,16.)}).is_some());
        assert_eq!(input.cancel(6,ToolKind::Pen).unwrap().device_id,6);
        assert_eq!(input.take_held().len(),15);
        assert!(input.cancel(0,ToolKind::Pen).is_none());
    }

    #[test]
    fn pen_and_touch_contacts_with_the_same_id_keep_separate_valid_samples() {
        let mut input=PenInput::default();
        let pen=crate::test_support::event(1,PenPhase::Down,16.);
        let touch=PenEvent {tool:ToolKind::Finger,surface_position:Point{x:32.,y:32.},..pen};
        input.filter(pen).unwrap();input.filter(touch).unwrap();
        let up=PenEvent {phase:PenPhase::Up,pressure:f32::NAN,sequence:2,..pen};
        let cancel=input.filter(up).unwrap();
        assert_eq!(cancel.tool,pen.tool);assert_eq!(cancel.surface_position,pen.surface_position);
        let remaining=input.cancel(touch.device_id,touch.tool).unwrap();
        assert_eq!(remaining.tool,touch.tool);assert_eq!(remaining.surface_position,touch.surface_position);
    }

    #[test]
    fn a_pen_measures_tilt_once_any_of_its_samples_tilts_and_fingers_and_mice_never_do() {
        let mut input=PenInput::default();
        let measured=|event:Option<PenEvent>|event.unwrap().flags.contains(SampleFlags::MEASURED_TILT);
        let upright=crate::test_support::event(1,PenPhase::Hover,16.);
        assert!(!measured(input.filter(upright)));
        assert!(measured(input.filter(PenEvent {tilt_radians:[0.3,0.],..upright})));
        assert!(measured(input.filter(PenEvent {phase:PenPhase::Down,..upright})), "a tilting pen held upright still measures tilt");
        assert!(!measured(input.filter(PenEvent {device_id:2,phase:PenPhase::Down,..upright})), "a pen that never tilted has no tilt sensor");
        for tool in [ToolKind::Finger,ToolKind::Mouse] {
            assert!(!measured(input.filter(PenEvent {device_id:3,tool,phase:PenPhase::Down,tilt_radians:[0.3,0.],..upright})), "{tool:?}");
        }
    }

    #[test]
    fn queue_preserves_order_across_threads() {
        let (mut producer, mut consumer) = input_queue(64);
        let writer = thread::spawn(move || {
            for sequence in 0..20_000 {
                let mut pending = sequence;
                loop {
                    match producer.push(pending) {
                        Ok(()) => break,
                        Err(returned) => {
                            pending = returned;
                            thread::yield_now();
                        }
                    }
                }
            }
        });
        for expected in 0..20_000 {
            loop {
                if let Some(actual) = consumer.pop() {
                    assert_eq!(actual, expected);
                    break;
                }
                thread::yield_now();
            }
        }
        writer.join().unwrap();
    }

    #[test]
    fn tilt_direction_changes_share_the_compiled_response() {
        let mut source=layer_core::TiltCalibration::default();source.response.sensitivity(true);
        let original=TiltCurve::new(&source,Default::default());
        for turn in 0..4 {
            let axes=layer_core::TiltAxes{reverse_horizontal:true,..Default::default()};
            let mapped=original.with_axes(axes,layer_core::TiltAxes::quarter_turns(turn));
            assert!(Arc::ptr_eq(&original.response.0,&mapped.response.0));
            assert!(mapped.response_matches(&source.response));
            assert_eq!(mapped.map([0.3,0.]),axes.in_frame(layer_core::TiltAxes::quarter_turns(turn)).apply(original.map([0.3,0.])));
        }
        source.response.sensitivity(false);assert!(!original.response_matches(&source.response));
    }

    #[test]
    fn tilt_response_precedes_camera_rotation_reflection_and_zoom() {
        use layer_core::{TiltAxes,TiltCalibration,TiltResponse};
        let calibration=TiltCalibration{response:TiltResponse::try_from(vec![[0.,0.],[0.5,1.]]).unwrap(),axes:TiltAxes{swap:true,reverse_horizontal:true,reverse_vertical:false}};
        let curve=TiltCurve::new(&calibration,TiltAxes::default());
        let mut pen=event(1,false);pen.tilt_radians=[30f32.to_radians(),0.];
        let angle=60f32.to_radians();
        for (matrix,expected) in [([1.,0.,0.,1.,0.,0.],[0.,angle]),([0.,2.,-2.,0.,0.,0.],[-angle,0.]),([-3.,0.,0.,3.,0.,0.],[0.,angle])] {
            let point=calibrated_stroke_point(pen,ViewTransform{revision:0,surface_to_document:matrix},PressureCurve::default(),&curve,0);
            assert!((point.tilt[0]-expected[0]).abs()<1e-5 && (point.tilt[1]-expected[1]).abs()<1e-5,"{:?} vs {expected:?}",point.tilt);
        }
        assert_eq!(curve.projected([0.;2]),[0.;2]);
        assert!((curve.projected([60f32.to_radians(),0.])[1]-std::f32::consts::FRAC_PI_2).abs()<1e-6);
    }

    #[test]
    fn projected_tilt_angles_resolve_to_the_physical_pen_pose() {
        let mut pen = event(1, false);
        pen.tilt_radians = [0.75f32.atan2(0.5), (3f32.sqrt() / 4.).atan2(0.5)];
        let point = to_stroke_point(pen, ViewTransform::IDENTITY, PressureCurve::default(), 0);
        let inclination = point.tilt[0].hypot(point.tilt[1]);
        let azimuth = point.tilt[1].atan2(point.tilt[0]);
        assert!((inclination - std::f32::consts::PI / 3.).abs() < 1e-6,
            "60° physical inclination became {}°", inclination.to_degrees());
        assert!((azimuth - std::f32::consts::PI / 6.).abs() < 1e-6,
            "30° physical azimuth became {}°", azimuth.to_degrees());
    }

    #[test]
    fn projected_tilt_preserves_inclination_and_azimuth_through_every_quadrant() {
        for degrees in [0f32, 10., 40., 60., 89.9] {
            let inclination = degrees.to_radians();
            for azimuth in [-170f32, -135., -90., -30., 0., 30., 45., 90., 150.] {
                let (sin, cos) = azimuth.to_radians().sin_cos();
                let mut pen = event(1, false);
                pen.tilt_radians = [(inclination.sin() * cos).atan2(inclination.cos()),
                    (inclination.sin() * sin).atan2(inclination.cos())];
                let point = to_stroke_point(pen, ViewTransform::IDENTITY, PressureCurve::default(), 0);
                for (actual, expected) in point.tilt.into_iter().zip([inclination * cos, inclination * sin]) {
                    assert!((actual - expected).abs() < 5e-5,
                        "inclination={degrees} azimuth={azimuth}: {} != {}", actual, expected);
                }
            }
        }
        let right_angle = std::f32::consts::FRAC_PI_2;
        for (angles, expected) in [([0., 0.], [0., 0.]),
            ([right_angle, 0.], [right_angle, 0.]), ([0., -right_angle], [0., -right_angle]),
            ([right_angle, -right_angle], [right_angle / 2f32.sqrt(), -right_angle / 2f32.sqrt()])] {
            let mut pen = event(1, false);
            pen.tilt_radians = angles;
            let point = to_stroke_point(pen, ViewTransform::IDENTITY, PressureCurve::default(), 0);
            for (actual, expected) in point.tilt.into_iter().zip(expected) {
                assert!((actual - expected).abs() < 1e-6, "{angles:?}: {actual} != {expected}");
            }
        }
    }

    #[test]
    fn stylus_pose_rotates_and_reflects_with_the_document_without_zooming_tilt() {
        let mut pen = event(1, false);
        pen.tilt_radians = [(1f32.tan() * 0.6).atan(), (1f32.tan() * 0.8).atan()];
        pen.twist_radians = 0.;
        let rotated = to_stroke_point(
            pen,
            ViewTransform {
                revision: 1,
                surface_to_document: [0., 2., -2., 0., 10., 20.],
            },
            PressureCurve::default(),
            0,
        );
        assert!((rotated.tilt[0] + 0.8).abs() < 0.00001);
        assert!((rotated.tilt[1] - 0.6).abs() < 0.00001);
        assert!((rotated.twist - std::f32::consts::FRAC_PI_2).abs() < 0.00001);
        let reflected = to_stroke_point(
            pen,
            ViewTransform {
                revision: 2,
                surface_to_document: [-0.5, 0., 0., 0.5, 0., 0.],
            },
            PressureCurve::default(),
            0,
        );
        assert!((reflected.tilt[0] + 0.6).abs() < 0.00001);
        assert!((reflected.tilt[1] - 0.8).abs() < 0.00001);
        assert!((reflected.twist - std::f32::consts::PI).abs() < 0.00001);
    }

    #[test]
    fn full_queue_returns_the_unwritten_value() {
        let (mut producer, mut consumer) = input_queue(2);
        producer.push(1).unwrap();
        producer.push(2).unwrap();
        assert_eq!(producer.push(3), Err(3));
        assert_eq!(consumer.pop(), Some(1));
        producer.push(3).unwrap();
        assert_eq!(consumer.pop(), Some(2));
        assert_eq!(consumer.pop(), Some(3));
    }

    #[test]
    fn predicted_points_never_enter_committed_output() {
        let mut builder = StrokeBuilder::with_capacity(8);
        let mut first = event(1, false);
        first.phase = PenPhase::Down;
        builder.begin(first, ViewTransform::IDENTITY, PressureCurve::default(), TiltCurve::default(), None);
        builder.push(
            event(2, true),
            ViewTransform::IDENTITY,
            PressureCurve::default(),
            None,
        );
        assert_eq!(builder.predicted_points().len(), 1);
        builder.push(
            event(3, false),
            ViewTransform::IDENTITY,
            PressureCurve::default(),
            None,
        );
        assert!(builder.predicted_points().is_empty());
        assert_eq!(builder.finish().unwrap().len(), 2);
    }

    #[test]
    fn compiled_pressure_bounds_error_for_steep_and_collapsed_controls() {
        for source in [layer_core::PressureResponse::default(),
            layer_core::PressureResponse::try_from(vec![[0.,0.],[0.,1.],[0.,1.],[0.,1.],[1.,1.]]).unwrap(),
            layer_core::PressureResponse::try_from(vec![[0.,0.],[1e-8,0.8],[0.001,0.9],[1.,1.]]).unwrap()] {
            let curve=PressureCurve::from(source.clone());
            for input in (0..=10000).map(|i|i as f32/10000.).chain([1e-9,1e-6,0.0009]) {
                assert!((curve.map(input)-source.map(input)).abs()<=0.00101,"{input}");
            }
            assert_eq!(curve.map(0.),source.points()[0][1]); assert_eq!(curve.map(1.),1.);
            assert!(curve.map(f32::NAN).is_finite());
            let saved=serde_json::to_string(&curve).unwrap();
            let restored:PressureCurve=serde_json::from_str(&saved).unwrap();assert_eq!(curve,restored);
        }
    }
    #[test]
    fn predictions_retain_only_the_latest_bounded_tail() {
        let mut builder = StrokeBuilder::with_capacity(8);
        builder.begin(
            event(1, false),
            ViewTransform::IDENTITY,
            PressureCurve::default(),
            TiltCurve::default(),
            None,
        );
        for sequence in 2..102 {
            builder.push(
                event(sequence, true),
                ViewTransform::IDENTITY,
                PressureCurve::default(),
                None,
            );
        }
        assert_eq!(builder.predicted_points().len(), 32);
        assert_eq!(builder.predicted_points()[0].position.x, 70.);
        assert_eq!(builder.real_points().len(), 1);
        assert_eq!(builder.finish().unwrap().len(), 1);
    }

    #[test]
    fn a_prediction_delivered_without_a_new_real_sample_replaces_the_previous_one() {
        let mut builder = StrokeBuilder::with_capacity(8);
        builder.begin(PenEvent { phase: PenPhase::Down, ..event(1, false) }, ViewTransform::IDENTITY, PressureCurve::default(), TiltCurve::default(), None);
        let deliver = |builder: &mut StrokeBuilder, turn: f32| for sequence in 2..5 {
            let mut predicted = event(sequence, true);
            predicted.surface_position.y += turn * sequence as f32;
            builder.push(predicted, ViewTransform::IDENTITY, PressureCurve::default(), None);
        };
        deliver(&mut builder, 0.);
        deliver(&mut builder, 2.);
        let trajectory: Vec<_> = builder.predicted_points().iter().map(|p| (p.elapsed_micros, p.position.y)).collect();
        assert_eq!(trajectory, [(1000, 20.), (2000, 22.), (3000, 24.)],
            "the platform tip reads one ascending trajectory from the latest delivery");
        builder.push(event(5, false), ViewTransform::IDENTITY, PressureCurve::default(), None);
        assert!(builder.predicted_points().is_empty());
    }

    #[test]
    fn pen_input_and_stroke_builder_enforce_monotonic_time_and_future_only_predictions() {
        let mut input = PenInput::default();
        let down = PenEvent { phase: PenPhase::Down, timestamp_ns: 10_000_000, ..event(1, false) };
        assert!(input.filter(down).is_some());
        let backwards_move = PenEvent { phase: PenPhase::Move, timestamp_ns: 9_000_000, ..event(2, false) };
        assert!(input.filter(backwards_move).is_none());
        let stale_prediction = PenEvent { phase: PenPhase::Move, timestamp_ns: 10_000_000, ..event(3, true) };
        assert!(input.filter(stale_prediction).is_none());
        let future_prediction = PenEvent { phase: PenPhase::Move, timestamp_ns: 18_000_000, ..event(4, true) };
        assert!(input.filter(future_prediction).is_some());
        let backwards_up = PenEvent { phase: PenPhase::Up, timestamp_ns: 8_000_000, ..event(5, false) };
        let filtered_up = input.filter(backwards_up).expect("lift never drops");
        assert_eq!(filtered_up.timestamp_ns, 10_000_000);

        let mut builder = StrokeBuilder::with_capacity(8);
        builder.begin(down, ViewTransform::IDENTITY, PressureCurve::default(), TiltCurve::default(), None);
        builder.push(PenEvent { phase: PenPhase::Move, timestamp_ns: 15_000_000, ..event(6, false) }, ViewTransform::IDENTITY, PressureCurve::default(), None);
        builder.push(PenEvent { phase: PenPhase::Move, timestamp_ns: 12_000_000, ..event(7, false) }, ViewTransform::IDENTITY, PressureCurve::default(), None);
        builder.push(PenEvent { phase: PenPhase::Move, timestamp_ns: 14_000_000, ..event(8, true) }, ViewTransform::IDENTITY, PressureCurve::default(), None);
        assert!(builder.predicted_points().is_empty());
        assert!(builder.real_points().windows(2).all(|pair| pair[1].elapsed_micros >= pair[0].elapsed_micros));
    }
}
