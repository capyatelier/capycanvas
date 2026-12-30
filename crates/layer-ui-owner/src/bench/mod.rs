mod gesture;
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod pacing;
mod plan;
mod results;
#[cfg(test)]
mod tests;

use gesture::{Gesture, PenPoint, Placement, Stroke, ViewFacts, slot_ns, tilt_radians};
pub use gesture::RATE_HZ;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{BenchLaunch, BenchOutcome, PlanFile, ReplayThread, ResultsDir, refuse_forwarded, start};
use pacing::PaceGate;
pub use plan::{DocumentKind, parse_plan};
use plan::{Plan, Zoom};
#[cfg(not(target_arch = "wasm32"))]
use results::RunDir;
pub use results::Output;
use results::{RESULTS_SCHEMA, Summary};
pub use layer_canvas_host::frame_record::BenchDrain;

use crate::owner_state::{BenchDevice, BenchFacts, OwnerMsg, OwnerQuery};
use content_input::{Axes, BatchMeta, ContactNormalizer, ContentBatch, DeviceFeatures, InputDevice, Sample, SampleFlags, ToolKind};
use ctk_runtime::services::FileHandle;
use layer_core::DefaultBrushPreset;
use layer_engine::PenPhase;
use layer_ui::{CommandId, PenDeviceInfo, UiAction};
use pacing::{Pacer, Release};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

const POLL_NS: u64 = 2_000_000;
const PREPARE_NS: u64 = 10_000_000;
const STALL_NS: u64 = 5_000_000_000;
const OPEN_NS: u64 = 120_000_000_000;
const DRAIN_NS: u64 = 10_000_000_000;
const CHECK_NS: u64 = 10_000_000_000;
const QUIET_NS: u64 = 60_000_000_000;
const SETTLE_NS: u64 = 1_000_000_000;
const COOL_NS: u64 = 60_000_000_000;
const THERMAL_POLL_NS: u64 = 1_000_000_000;
const QUIET_PERIODS: u64 = 3;
const SIZE_TOLERANCE_PX: f32 = 0.5;
const REFRESH_TOLERANCE_HZ: f64 = 0.5;
const SETUP_COLORS: [[f32; 4]; 4] = [[0.85, 0.55, 0.35, 1.0], [0.3, 0.5, 0.8, 1.0], [0.6, 0.6, 0.3, 1.0], [0.2, 0.7, 0.5, 1.0]];
const CONTENT_TOOLS: [&str; 6] = ["eraser", "blend", "liquify", "clone", "heal", "spot_heal"];
pub const PEN_KEY: &str = "bench:pen";

pub enum PhotoSource {
    Path(PathBuf),
    File(FileHandle),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Thermal {
    pub state: &'static str,
    pub cool: bool,
}

impl Thermal {
    pub const UNKNOWN: Self = Self { state: "unknown", cool: true };
}

#[derive(Clone, Debug)]
pub struct BenchHost {
    pub platform: &'static str,
    pub app_id: String,
    pub thermal: fn() -> Thermal,
}

pub struct Step {
    pub send: Vec<OwnerMsg>,
    pub wake_at_ns: u64,
}

pub struct Finished {
    pub meta: String,
    pub done: Summary,
    pub valid: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub input_events: u64,
    pub committed_strokes: u64,
    pub memory_refusals: u64,
    pub downs: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Restore {
    checkpoint: u64,
    editing: Option<u64>,
    content: Option<u64>,
}

impl Restore {
    fn of(q: &OwnerQuery, layer: Option<u64>) -> Self {
        let content = q.bench.layers.iter().find(|candidate| Some(candidate.id) == layer).and_then(|layer| layer.content);
        Self { checkpoint: q.bench.checkpoint, editing: q.editing_layer, content }
    }

    fn json(&self) -> Value {
        json!({ "checkpoint": self.checkpoint, "layer": self.editing, "content": self.content })
    }
}

impl Counts {
    pub fn of(facts: &BenchFacts) -> Self {
        Self {
            input_events: facts.input_events, committed_strokes: facts.committed_strokes, memory_refusals: facts.memory_refusals,
            downs: facts.downs.last().map_or(0, |down| down.ordinal),
        }
    }
}

pub fn account(before: Counts, after: &BenchFacts, samples: usize, strokes: usize) -> Result<(), (&'static str, Value)> {
    let now = Counts::of(after);
    if now.memory_refusals > before.memory_refusals {
        return Err(("allocation_refusal", json!({ "refusals": now.memory_refusals - before.memory_refusals })));
    }
    let (inputs, committed) = (now.input_events.wrapping_sub(before.input_events), now.committed_strokes.wrapping_sub(before.committed_strokes));
    if inputs != samples as u64 || committed != strokes as u64 {
        return Err(("input_mismatch", json!({ "samples_sent": samples, "input_events": inputs, "strokes_sent": strokes, "committed_strokes": committed })));
    }
    Ok(())
}

enum Failure {
    Run(&'static str, Value),
    Fatal(&'static str, Value),
}

fn run_failure(kind: &'static str, detail: Value) -> Failure {
    Failure::Run(kind, detail)
}

type Test = Box<dyn Fn(&OwnerQuery) -> bool + Send>;
type Expand = Box<dyn FnOnce(&mut BenchRunner, &OwnerQuery) -> Result<Vec<Op>, Failure> + Send>;

enum Opening {
    Project(Box<layer_core::Document>),
    Path(PathBuf),
}

enum Op {
    Send(Box<OwnerMsg>),
    Dispatch(UiAction),
    ResetBrushes,
    Open(Opening),
    Until { label: &'static str, test: Test, timeout_ns: u64, deadline: Option<u64> },
    Quiet { since: Option<u64>, deadline: Option<u64> },
    Pause { ns: u64, until: Option<u64> },
    Then(Expand),
    Paced(Box<Paced>),
    Drain,
    Cool { since: Option<u64> },
}

fn then(expand: impl FnOnce(&mut BenchRunner, &OwnerQuery) -> Result<Vec<Op>, Failure> + Send + 'static) -> Op {
    Op::Then(Box::new(expand))
}

fn until(label: &'static str, test: impl Fn(&OwnerQuery) -> bool + Send + 'static) -> Op {
    Op::Until { label, test: Box::new(test), timeout_ns: CHECK_NS, deadline: None }
}

fn until_opened(test: impl Fn(&OwnerQuery) -> bool + Send + 'static) -> Op {
    Op::Until { label: "the opened document", test: Box::new(test), timeout_ns: OPEN_NS, deadline: None }
}

fn quiet() -> Op {
    Op::Quiet { since: None, deadline: None }
}

fn invoke(command: CommandId) -> Op {
    Op::Dispatch(UiAction::Invoke { command })
}

enum Pending {
    Query(mpsc::Receiver<OwnerQuery>),
    Reply(mpsc::Receiver<Result<(), String>>),
    Opened(mpsc::Receiver<Result<[u32; 2], String>>),
    Drain(mpsc::Receiver<BenchDrain>),
}

struct Planned {
    stroke: usize,
    index: usize,
    slot: u64,
    phase: PenPhase,
    position: [f32; 2],
    pressure: f32,
    altitude_deg: f32,
    azimuth_deg: f32,
}

struct Prepared {
    pacer: Pacer,
    times: Vec<u64>,
    contacts: Vec<u64>,
    releases: VecDeque<Vec<ContentBatch>>,
    released: Vec<Release>,
    sent: Vec<Option<u64>>,
}

struct Paced {
    measured: bool,
    samples: Vec<Planned>,
    stroke_samples: Vec<usize>,
    prepared: Option<Prepared>,
}

impl Paced {
    fn new(gesture: &Gesture, placement: &Placement, measured: bool) -> Self {
        let mut samples = Vec::with_capacity(gesture.sample_count());
        for (stroke, item) in gesture.strokes.iter().enumerate() {
            let planned = |index: usize, phase, point: &PenPoint, pressure| Planned {
                stroke, index, slot: item.start_slot + index as u64, phase, position: placement.map(point.at), pressure,
                altitude_deg: point.altitude_deg, azimuth_deg: point.azimuth_deg,
            };
            for (index, point) in item.points.iter().enumerate() {
                samples.push(planned(index, if index == 0 { PenPhase::Down } else { PenPhase::Move }, point, point.pressure));
            }
            if let Some(last) = item.points.last() {
                samples.push(planned(item.points.len(), PenPhase::Up, last, 0.0));
            }
        }
        Self { measured, samples, stroke_samples: gesture.strokes.iter().map(Stroke::samples).collect(), prepared: None }
    }
}

struct Pen {
    device: Arc<InputDevice>,
    info: Arc<PenDeviceInfo>,
    normalizer: ContactNormalizer,
    next_contact: u64,
}

impl Pen {
    fn new() -> Self {
        let mut device = InputDevice::pen(0xbe_c4, Axes(Axes::PRESSURE.0 | Axes::TILT.0), DeviceFeatures::default(), 1);
        device.identity.name = "Bench Pen".into();
        let info = PenDeviceInfo { id: device.id, key: PEN_KEY.into(), label: "Bench Pen".into(), native_to_surface: layer_core::TiltAxes::default() };
        Self { device: Arc::new(device), info: Arc::new(info), normalizer: ContactNormalizer::new(), next_contact: 0 }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct DocumentState {
    photo: Option<u64>,
    paint: Option<u64>,
    added: Vec<u64>,
}

struct RunState {
    index: usize,
    repeat: u32,
    gesture: Gesture,
    contacts: Vec<u64>,
    tool: String,
    resolved_size: f32,
    zoom: f32,
    placement: Option<Placement>,
    gate: PaceGate,
    pacing: Vec<Value>,
    baseline: Counts,
    setup: Vec<Restore>,
    restore: Restore,
    layer: Option<u64>,
    rebuilt: bool,
    thermal_start: Option<&'static str>,
    heat: Vec<&'static str>,
    grid_epoch: u64,
    failure: Option<Value>,
}

pub struct BenchRunner {
    plan: Plan,
    host: BenchHost,
    run_id: String,
    photo: Option<PhotoSource>,
    ops: VecDeque<Op>,
    pending: Option<(Pending, u64, u64)>,
    resume_at: u64,
    now: u64,
    next_run: usize,
    rebuild_document: bool,
    document: DocumentState,
    run: Option<RunState>,
    pen: Pen,
    output: Output,
    samples: u64,
    frames: u64,
    run_records: Vec<Value>,
    started: Value,
    device: Value,
    refresh_hz_start: Option<f64>,
    refresh_hz_end: Option<f64>,
    startup_error: Option<Option<String>>,
    finished: Option<Finished>,
    in_gesture: bool,
    enqueued: usize,
    stamps: Vec<(usize, usize)>,
    thermal: Option<Thermal>,
    thermal_start: Option<&'static str>,
    thermal_end: Option<&'static str>,
    replay_thread: Value,
}

impl BenchRunner {
    pub fn new(plan: Plan, photo: Option<PhotoSource>, host: BenchHost, run_id: String) -> Self {
        let mut runner = Self {
            plan, host, run_id, photo,
            ops: VecDeque::new(), pending: None, resume_at: 0, now: 0, next_run: 0, rebuild_document: false,
            document: DocumentState::default(), run: None, pen: Pen::new(), output: Output::started(),
            samples: 0, frames: 0, run_records: Vec::new(), started: Value::Null, device: Value::Null, refresh_hz_start: None, refresh_hz_end: None, startup_error: None,
            finished: None, in_gesture: false, enqueued: 0, stamps: Vec::new(), thermal: None, thermal_start: None, thermal_end: None,
            replay_thread: Value::Null,
        };
        runner.ops.extend([
            Op::Until {
                label: "the app to finish launching",
                test: Box::new(|q| q.startup_complete && q.paint_ready && q.frames_rendered > 0 && q.bench.launch_decided),
                timeout_ns: OPEN_NS,
                deadline: None,
            },
            then(|runner, q| {
                runner.started = json!({ "prediction": q.bench.prediction, "scale": q.bench.scale });
                runner.event("bench_begin", json!({ "plan": runner.plan.name, "run_id": runner.run_id }));
                Ok(runner.document_ops())
            }),
        ]);
        runner
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    pub fn in_gesture(&self) -> bool {
        self.in_gesture
    }

    pub fn finished(&self) -> Option<&Finished> {
        self.finished.as_ref()
    }

    pub fn take_output(&mut self) -> Output {
        self.output.take()
    }

    pub fn meta(&self, complete: bool) -> String {
        json!({
            "schema": RESULTS_SCHEMA,
            "run_id": self.run_id,
            "complete": complete,
            "build": build_info(&self.host),
            "device": self.device(),
            "clock": "monotonic_ns",
            "pen_axes": ["pressure", "tilt"],
            "pen": { "key": PEN_KEY, "flags": ["measured_tilt"], "rate_hz": RATE_HZ, "tilt": "altitude from the surface, azimuth" },
            "prediction": self.started["prediction"],
            "thermal_start": self.thermal_start,
            "thermal_end": self.thermal_end,
            "replay_thread": self.replay_thread,
            "plan": self.plan.source,
            "runs": self.run_records,
        }).to_string()
    }

    fn device(&self) -> Value {
        let mut device = json!({
            "platform": self.host.platform, "app_id": self.host.app_id, "scale": self.started["scale"],
            "refresh_hz_start": self.refresh_hz_start, "refresh_hz_end": self.refresh_hz_end,
            "adapter": Value::Null, "timestamp_queries": Value::Null, "phases_unavailable": Value::Null, "present_mode": Value::Null, "shown_source": Value::Null,
        });
        if let (Some(device), Some(recorded)) = (device.as_object_mut(), self.device.as_object()) {
            device.extend(recorded.clone());
        }
        device
    }

    fn read_thermal(&mut self) -> Thermal {
        let reading = (self.host.thermal)();
        if let Some(last) = self.thermal.replace(reading) && last != reading {
            self.event("thermal", json!({ "from": last.state, "to": reading.state }));
        }
        reading
    }

    pub fn sent(&mut self, sent_ns: u64) {
        let at = self.enqueued;
        self.enqueued += 1;
        let Some(&(_, release)) = self.stamps.iter().find(|(position, _)| *position == at) else { return };
        if let Some(Op::Paced(paced)) = self.ops.front_mut() && let Some(prepared) = paced.prepared.as_mut() {
            prepared.sent[release] = Some(sent_ns);
        }
    }

    pub fn poll(&mut self, now_ns: u64) -> Step {
        self.now = now_ns;
        (self.enqueued, self.stamps) = (0, Vec::new());
        let mut send = Vec::new();
        loop {
            if self.finished.is_some() {
                return Step { send, wake_at_ns: u64::MAX };
            }
            match self.advance(&mut send) {
                Ok(Some(wake_at_ns)) => return Step { send, wake_at_ns },
                Ok(None) => {}
                Err(failure) => self.fail(failure),
            }
        }
    }

    fn advance(&mut self, send: &mut Vec<OwnerMsg>) -> Result<Option<u64>, Failure> {
        let now = self.now;
        if let Some((pending, since, limit)) = self.pending.take() {
            let waited = now.saturating_sub(since);
            macro_rules! receive {
                ($rx:expr, $wrap:expr) => {
                    match $rx.try_recv() {
                        Ok(value) => value,
                        Err(mpsc::TryRecvError::Empty) if waited < limit => {
                            self.pending = Some(($wrap($rx), since, limit));
                            return Ok(Some(now + POLL_NS / 2));
                        }
                        Err(mpsc::TryRecvError::Empty) => return Err(Failure::Fatal("owner_stalled", json!({ "waited_ms": waited / 1_000_000 }))),
                        Err(mpsc::TryRecvError::Disconnected) => return Err(Failure::Fatal("owner_closed", Value::Null)),
                    }
                };
            }
            return match pending {
                Pending::Query(rx) => {
                    let query = receive!(rx, Pending::Query);
                    self.answer(query).map(|()| None)
                }
                Pending::Reply(rx) => receive!(rx, Pending::Reply).map(|()| None).map_err(|error| run_failure("dispatch_refused", json!(error))),
                Pending::Opened(rx) => {
                    let size = receive!(rx, Pending::Opened).map_err(|error| Failure::Fatal("open_failed", json!(error)))?;
                    if size != self.plan.document.size {
                        return Err(Failure::Fatal("document_mismatch", json!({ "plan": self.plan.document.size, "opened": size })));
                    }
                    Ok(None)
                }
                Pending::Drain(rx) => {
                    let drain = receive!(rx, Pending::Drain);
                    self.drained(drain).map(|()| None)
                }
            };
        }
        if now < self.resume_at {
            return Ok(Some(self.resume_at));
        }
        let Some(op) = self.ops.pop_front() else {
            self.next_stage();
            return Ok(None);
        };
        let awaiting = Some(now + POLL_NS / 2);
        match op {
            Op::Send(msg) => {
                send.push(*msg);
                Ok(None)
            }
            Op::Dispatch(action) => {
                let (tx, rx) = mpsc::channel();
                send.push(OwnerMsg::Dispatch(action, tx));
                self.pending = Some((Pending::Reply(rx), now, STALL_NS));
                Ok(awaiting)
            }
            Op::ResetBrushes => {
                let (tx, rx) = mpsc::channel();
                send.push(OwnerMsg::BenchResetBrushes(tx));
                self.pending = Some((Pending::Reply(rx), now, STALL_NS));
                Ok(awaiting)
            }
            Op::Open(opening) => {
                let (tx, rx) = mpsc::channel();
                send.push(match opening {
                    Opening::Project(document) => OwnerMsg::OpenProject(document, tx),
                    Opening::Path(path) => OwnerMsg::OpenPath(path, tx),
                });
                self.pending = Some((Pending::Opened(rx), now, OPEN_NS));
                Ok(awaiting)
            }
            Op::Drain => {
                let (tx, rx) = mpsc::channel();
                send.push(OwnerMsg::BenchDrain(tx));
                self.pending = Some((Pending::Drain(rx), now, DRAIN_NS));
                Ok(awaiting)
            }
            Op::Pause { ns, until } => {
                let due = until.unwrap_or(now + ns);
                if now >= due {
                    return Ok(None);
                }
                self.ops.push_front(Op::Pause { ns, until: Some(due) });
                Ok(Some(due))
            }
            Op::Paced(mut paced) => {
                self.in_gesture = true;
                if let Some(deadline) = self.pace(&mut paced, send)? {
                    self.ops.push_front(Op::Paced(paced));
                    return Ok(Some(deadline));
                }
                self.in_gesture = false;
                if paced.measured {
                    self.record_paced(&paced);
                }
                Ok(None)
            }
            Op::Cool { since } => {
                let (reading, since) = (self.read_thermal(), since.unwrap_or(now));
                if !reading.cool && now < since + COOL_NS {
                    self.ops.push_front(Op::Cool { since: Some(since) });
                    return Ok(Some(now + THERMAL_POLL_NS));
                }
                if now > since {
                    self.event("thermal_wait", json!({ "waited_ms": (now - since) / 1_000_000, "state": reading.state, "cooled": reading.cool }));
                }
                Ok(None)
            }
            op @ (Op::Until { .. } | Op::Quiet { .. } | Op::Then(_)) => {
                self.ops.push_front(op);
                let (tx, rx) = mpsc::channel();
                send.push(OwnerMsg::Query(tx));
                self.pending = Some((Pending::Query(rx), now, STALL_NS));
                Ok(awaiting)
            }
        }
    }

    fn pace(&mut self, paced: &mut Paced, send: &mut Vec<OwnerMsg>) -> Result<Option<u64>, Failure> {
        let now = self.now;
        let pen = &mut self.pen;
        let fresh = paced.prepared.is_none();
        let prepared = paced.prepared.get_or_insert_with(|| {
            let start = now + PREPARE_NS;
            let times = paced.samples.iter().map(|sample| start + slot_ns(sample.slot)).collect::<Vec<_>>();
            let contacts: Vec<u64> = paced.stroke_samples.iter().map(|_| { pen.next_contact += 1; pen.next_contact }).collect();
            let pacer = Pacer::new(&times, &paced.stroke_samples);
            let releases = pacer.batches().iter().map(|release| {
                let raw: Vec<Sample> = paced.samples[release.range.clone()].iter().zip(&times[release.range.clone()]).map(|(p, &time_ns)| Sample {
                    position: p.position, pressure: p.pressure, tilt: tilt_radians(p.altitude_deg, p.azimuth_deg), twist: 0.0, distance: 0.0,
                    time_ns, phase: p.phase, estimate: None,
                }).collect();
                let meta = BatchMeta::new(Arc::clone(&pen.device), contacts[paced.samples[release.range.start].stroke], ToolKind::Pen, SampleFlags::MEASURED_TILT, release.deadline_ns);
                pen.normalizer.normalize_real(meta, &raw)
            }).collect();
            Prepared { sent: vec![None; pacer.batches().len()], pacer, times, contacts, releases, released: Vec::new() }
        });
        if fresh && let Some(empty) = prepared.releases.iter().position(Vec::is_empty) {
            let release = &prepared.pacer.batches()[empty];
            return Err(run_failure("empty_release", json!({ "samples": [release.range.start, release.range.end] })));
        }
        for release in prepared.pacer.release(now) {
            for batch in prepared.releases.pop_front().unwrap_or_default() {
                self.stamps.push((send.len(), prepared.released.len()));
                send.push(OwnerMsg::Contact { batch, info: Arc::clone(&pen.info), dismiss_surfaces: Arc::from([]) });
            }
            prepared.released.push(release);
        }
        Ok(match prepared.pacer.next_deadline() {
            Some(deadline) => Some(deadline),
            None if prepared.sent.contains(&None) => Some(now),
            None => None,
        })
    }

    fn record_paced(&mut self, paced: &Paced) {
        let (Some(prepared), Some(run)) = (paced.prepared.as_ref(), self.run.as_mut()) else { return };
        let gesture = self.plan.runs[run.index].gesture.name();
        for (release, sent_ns) in prepared.released.iter().zip(&prepared.sent) {
            let sent_ns = sent_ns.unwrap_or(u64::MAX);
            run.gate.record(release.deadline_ns, sent_ns);
            for (p, time_ns) in paced.samples[release.range.clone()].iter().zip(&prepared.times[release.range.clone()]) {
                self.output.samples.push_str(&format!(
                    "{},{},{},{},{},{},{},{},{},{:.3},{:.3},{:.4},{:.2},{:.2}\n",
                    run.index, run.repeat, gesture, prepared.contacts[p.stroke], p.index, phase_name(p.phase),
                    time_ns, release.deadline_ns, sent_ns, p.position[0], p.position[1], p.pressure, p.altitude_deg, p.azimuth_deg,
                ));
            }
        }
        run.pacing.push(json!({
            "repeat": run.repeat, "sends": run.gate.sends, "late": run.gate.late, "early": run.gate.early,
            "worst_late_ms": run.gate.worst_late_ns as f64 / 1e6, "verdict": run.gate.verdict().err(),
        }));
        if let Err(reason) = run.gate.verdict() {
            run.failure.get_or_insert_with(|| json!({ "kind": "pacing", "detail": { "repeat": run.repeat, "reason": reason } }));
        }
        run.gate = PaceGate::default();
        run.contacts = prepared.contacts.clone();
        self.samples += paced.samples.len() as u64;
    }

    fn answer(&mut self, query: OwnerQuery) -> Result<(), Failure> {
        let now = self.now;
        if let Some(hz) = query.bench.device.refresh_hz {
            self.refresh_hz_start.get_or_insert(hz);
            if let Some(last) = self.refresh_hz_end.replace(hz) && (last - hz).abs() > REFRESH_TOLERANCE_HZ {
                self.event("refresh", json!({ "from": last, "to": hz }));
            }
        }
        self.device = device_facts(&query.bench.device);
        let startup_error = self.startup_error.get_or_insert_with(|| query.host_error.clone());
        if query.host_error.is_some() && query.host_error != *startup_error {
            return Err(Failure::Fatal("host_error", json!(query.host_error)));
        }
        match self.ops.front_mut() {
            Some(Op::Until { label, test, timeout_ns, deadline }) => {
                if test(&query) {
                    self.ops.pop_front();
                } else if now >= *deadline.get_or_insert(now + *timeout_ns) {
                    return Err(run_failure("check_timeout", json!({ "waiting_for": label, "seen": seen(&query) })));
                } else {
                    self.resume_at = now + POLL_NS;
                }
            }
            Some(Op::Quiet { since, deadline }) => {
                let deadline = *deadline.get_or_insert(now + QUIET_NS);
                let period = if query.frame_period_ns > 0 { query.frame_period_ns } else { 16_666_667 };
                if query.settled() {
                    if now.saturating_sub(*since.get_or_insert(now)) >= QUIET_PERIODS * period {
                        self.ops.pop_front();
                        return Ok(());
                    }
                } else {
                    *since = None;
                }
                if now >= deadline {
                    let unsettled: Vec<_> = query.unsettled().collect();
                    return Err(run_failure("quiet_timeout", json!({ "waited_ms": QUIET_NS / 1_000_000, "unsettled": unsettled })));
                }
                self.resume_at = now + POLL_NS;
            }
            Some(Op::Then(_)) => {
                let Some(Op::Then(expand)) = self.ops.pop_front() else { unreachable!() };
                for op in expand(self, &query)?.into_iter().rev() {
                    self.ops.push_front(op);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn drained(&mut self, drain: BenchDrain) -> Result<(), Failure> {
        self.frames += drain.frames_csv.lines().filter(|line| !line.is_empty()).count() as u64;
        self.output.frames.push_str(&drain.frames_csv);
        if !drain.complete {
            return Err(run_failure("late_callbacks", Value::Null));
        }
        if drain.overflow {
            return Err(run_failure("overflow", Value::Null));
        }
        Ok(())
    }

    fn event(&mut self, kind: &str, detail: Value) {
        let (run, repeat) = self.run.as_ref().map_or((None, None), |run| (Some(run.index), Some(run.repeat)));
        self.output.event(self.now, run, repeat, kind, detail);
    }

    fn fail(&mut self, failure: Failure) {
        self.pending = None;
        self.resume_at = 0;
        self.ops.clear();
        self.in_gesture = false;
        match failure {
            Failure::Run(kind, detail) if self.run.is_some() => {
                self.event(kind, detail.clone());
                if let Some(run) = self.run.as_mut() {
                    run.failure = Some(json!({ "kind": kind, "detail": detail }));
                }
                self.rebuild_document = true;
                self.end_run();
            }
            Failure::Run(kind, detail) | Failure::Fatal(kind, detail) => {
                self.event(kind, detail.clone());
                if let Some(run) = self.run.as_mut() {
                    run.failure = Some(json!({ "kind": kind, "detail": detail }));
                    self.end_run();
                }
                self.finish(false);
            }
        }
    }

    fn next_stage(&mut self) {
        let index = self.next_run;
        if index >= self.plan.runs.len() {
            let valid = self.run_records.iter().all(|record| record["valid"] == true);
            self.finish(valid);
            return;
        }
        self.next_run += 1;
        let mut ops = Vec::new();
        if std::mem::take(&mut self.rebuild_document) {
            self.event("rebuild", json!({ "before_run": index }));
            ops.extend(self.document_ops());
        }
        let spec = &self.plan.runs[index];
        let gesture = Gesture::generate(spec.gesture, spec.duration_ms);
        let begin = json!({ "run": spec.name, "brush_id": spec.brush_id, "gesture": spec.gesture.name() });
        ops.push(then(move |runner, _| {
            runner.run = Some(RunState {
                index, repeat: 0, gesture, contacts: Vec::new(), tool: String::new(), resolved_size: 0.0, zoom: 0.0, placement: None,
                gate: PaceGate::default(), pacing: Vec::new(), baseline: Counts::default(), setup: Vec::new(), restore: Restore::default(), layer: None, rebuilt: false, thermal_start: None, heat: Vec::new(), grid_epoch: 0, failure: None,
            });
            runner.event("run_begin", begin);
            Ok([Op::Cool { since: None }].into_iter().chain(runner.run_setup_ops(0)).collect())
        }));
        self.ops.extend(ops);
    }

    fn finish(&mut self, valid: bool) {
        self.ops.clear();
        self.thermal_end = Some(self.read_thermal().state);
        self.event("bench_end", json!({ "valid": valid }));
        let summary = Summary {
            run_id: self.run_id.clone(), build: build_info(&self.host), plan_sha256: self.plan.sha256.clone(),
            runs: self.run_records.len(), frames: self.frames, samples: self.samples, valid, refusal: None, error: None,
        };
        self.finished = Some(Finished { meta: self.meta(true), done: summary, valid });
    }

    fn end_run(&mut self) {
        let thermal_end = self.run.is_some().then(|| self.read_thermal().state);
        let (Some(run), Some(thermal_end)) = (self.run.take(), thermal_end) else { return };
        let spec = &self.plan.runs[run.index];
        let failure = run.failure;
        let record = json!({
            "index": run.index, "run": spec.name, "brush_id": spec.brush_id, "brush_name": spec.brush_name, "size_px": spec.size_px,
            "resolved_size_px": run.resolved_size, "gesture": spec.gesture.name(), "zoom": run.zoom, "repeats": spec.repeats,
            "repeats_done": run.repeat, "tool": run.tool, "layer": run.layer, "fit_size_px": spec.fit_size_px.unwrap_or(run.resolved_size),
            "placement": run.placement.map(|p| json!({ "visible": p.visible, "path": p.path, "inset": p.inset, "footprint_clipped": p.clipped })),
            "pacing": run.pacing,
            "rebuilt": run.rebuilt, "detail": spec.detail, "profile": spec.profile, "thermal_start": run.thermal_start, "thermal_repeats": run.heat, "thermal_end": thermal_end, "refresh_hz_end": self.refresh_hz_end, "valid": failure.is_none(), "failure": failure,
        });
        self.output.event(self.now, Some(run.index), None, "run_end", json!({ "valid": failure.is_none(), "repeats_done": run.repeat }));
        self.run_records.push(record);
    }

    fn document_ops(&self) -> Vec<Op> {
        let spec = &self.plan.document;
        let size = spec.size;
        if spec.kind == DocumentKind::Blank {
            let names = layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() };
            let document = layer_core::Document::new(layer_core::PortableId::random(), size[0], size[1], names);
            return vec![
                Op::Open(Opening::Project(Box::new(document))),
                until_opened(move |q| q.active_canvas == Some(size) && q.editing_layer.is_some()),
                quiet(),
                then(|runner, q| {
                    runner.document = DocumentState { photo: None, paint: q.editing_layer, added: Vec::new() };
                    Ok(vec![])
                }),
            ];
        }
        vec![then(move |runner, _| {
            let open = match &runner.photo {
                Some(PhotoSource::Path(path)) => Op::Open(Opening::Path(path.clone())),
                Some(PhotoSource::File(file)) => Op::Send(Box::new(OwnerMsg::OpenFiles(vec![file.clone()]))),
                None => return Err(Failure::Fatal("no_photo", Value::Null)),
            };
            let working = runner.plan.document.kind == DocumentKind::Working;
            Ok(vec![
                open,
                until_opened(move |q| q.active_canvas == Some(size) && q.editing_layer.is_some() && q.layer_labels.len() == 1),
                quiet(),
                then(move |runner, q| {
                    runner.document = DocumentState { photo: q.editing_layer, paint: None, added: Vec::new() };
                    let layers = if working { 4 } else { 1 };
                    let mut ops = Vec::new();
                    for added in 0..layers {
                        ops.push(invoke(CommandId::AddLayer));
                        ops.push(then(move |runner, q| {
                            let id = q.editing_layer.filter(|id| Some(*id) != runner.document.photo && q.layer_labels.len() == added + 2)
                                .ok_or_else(|| Failure::Fatal("add_layer", json!({ "layers": q.layer_labels.len() })))?;
                            runner.document.paint = Some(id);
                            runner.document.added.push(id);
                            Ok(vec![])
                        }));
                    }
                    if working {
                        ops.push(then(|runner, q| runner.working_ops(q)));
                    }
                    Ok(ops)
                }),
            ])
        })]
    }

    fn working_ops(&mut self, q: &OwnerQuery) -> Result<Vec<Op>, Failure> {
        let &[base, paint, multiply, faded] = self.document.added.as_slice() else {
            return Err(Failure::Fatal("working_layers", json!({ "layers": q.bench.layers.len() })));
        };
        let above = [base, paint, multiply, faded];
        let blend = layer_core::LayerBlend::Multiply.code();
        let short = self.plan.document.size[0].min(self.plan.document.size[1]) as f32;
        let mut ops = vec![
            Op::Dispatch(UiAction::Layer { action: layer_ui::LayerAction::Blend { id: multiply, value: blend } }),
            Op::Dispatch(UiAction::SetLayerOpacity { id: None, opacity: 0.7 }),
            until("the working layer properties", move |q| q.bench.layers.iter().any(|l| l.id == multiply && l.blend == blend)
                && q.bench.layers.iter().any(|l| l.id == faded && (l.opacity - 0.7).abs() < 1e-3)),
            invoke(CommandId::FitCanvas),
            quiet(),
        ];
        let bands: [&[([f32; 2], [f32; 2])]; 4] = [
            &[([0.05, 0.1], [0.95, 0.9]), ([0.05, 0.9], [0.95, 0.1])],
            &[([0.05, 0.35], [0.95, 0.35]), ([0.05, 0.65], [0.95, 0.65])],
            &[([0.02, 0.03], [0.98, 0.03])],
            &[([0.02, 0.97], [0.98, 0.97])],
        ];
        for ((layer, lines), color) in above.iter().copied().zip(bands).zip(SETUP_COLORS) {
            let gesture = Gesture::lines(lines, 600, 100);
            ops.extend([
                Op::Dispatch(UiAction::SelectLayer { id: layer }),
                until("the setup layer", move |q| q.editing_layer == Some(layer)),
                Op::Dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }),
                Op::Dispatch(UiAction::SetBrushSize { value: (short * 0.06).max(8.0) }),
                Op::Dispatch(UiAction::SetColor { rgba: color }),
                quiet(),
                then(move |_, q| {
                    let placement = Placement::fit(&view_facts(q), 0.0, 1.0).map_err(|e| Failure::Fatal("setup_view", json!(e)))?.whole_visible();
                    let (before, strokes) = (Counts::of(&q.bench), gesture.strokes.len());
                    let painted = q.bench.layers.iter().find(|l| l.id == layer).map(|l| l.paint_revision);
                    Ok(vec![
                        Op::Paced(Box::new(Paced::new(&gesture, &placement, false))),
                        quiet(),
                        then(move |_, q| {
                            let now = q.bench.layers.iter().find(|l| l.id == layer).map(|l| l.paint_revision);
                            if q.bench.committed_strokes != before.committed_strokes + strokes as u64 || now == painted {
                                return Err(Failure::Fatal("setup_strokes", json!({ "layer": layer, "committed": q.bench.committed_strokes - before.committed_strokes })));
                            }
                            Ok(vec![])
                        }),
                    ])
                }),
            ]);
        }
        ops.push(Op::Dispatch(UiAction::SelectLayer { id: paint }));
        ops.push(until("the painting layer", move |q| q.editing_layer == Some(paint)));
        self.document.paint = Some(paint);
        Ok(ops)
    }

    fn run_index(&self) -> usize {
        self.run.as_ref().map_or(0, |run| run.index)
    }

    fn run_setup_ops(&mut self, first_repeat: u32) -> Vec<Op> {
        let spec = self.plan.runs[self.run_index()].clone();
        let brush = spec.brush_id;
        let stock = DefaultBrushPreset::ALL.iter().find(|preset| **preset as u32 == brush).map(|preset| layer_core::default_brush(*preset).diameter);
        vec![
            Op::ResetBrushes,
            quiet(),
            Op::Dispatch(UiAction::SelectBrush { id: brush }),
            quiet(),
            then(move |runner, q| {
                if q.active_brush_preset != brush {
                    return Err(run_failure("brush_missing", json!({ "brush_id": brush, "active": q.active_brush_preset })));
                }
                if let Some(stock) = stock && (q.active_brush_diameter - stock).abs() > SIZE_TOLERANCE_PX {
                    return Err(run_failure("not_stock", json!({ "brush_id": brush, "stock_size_px": stock, "size_px": q.active_brush_diameter })));
                }
                let tool = q.brush_tool.clone();
                let layer = match runner.plan.document.kind {
                    DocumentKind::Working => runner.document.paint,
                    _ if CONTENT_TOOLS.contains(&tool.as_str()) => Some(runner.document.photo.ok_or_else(|| run_failure("needs_content", json!({ "tool": tool })))?),
                    _ => runner.document.paint,
                }.ok_or(Failure::Fatal("no_paint_layer", Value::Null))?;
                let label = q.layer_labels.iter().find(|(id, _)| *id == layer).map(|(_, label)| label.clone());
                runner.event("target_layer", json!({ "layer": layer, "label": label, "tool": tool }));
                if let Some(run) = runner.run.as_mut() {
                    (run.tool, run.layer) = (tool, Some(layer));
                }
                let mut ops = vec![Op::Dispatch(UiAction::SelectLayer { id: layer }), until("the target layer", move |q| q.editing_layer == Some(layer))];
                if let Some(size) = spec.size_px {
                    ops.push(Op::Dispatch(UiAction::SetBrushSize { value: size }));
                }
                ops.push(Op::Dispatch(UiAction::SetColor { rgba: spec.color }));
                ops.push(match spec.zoom {
                    Zoom::Fit => invoke(CommandId::FitCanvas),
                    Zoom::Scale(zoom) => Op::Dispatch(UiAction::SetZoom { zoom }),
                });
                ops.push(quiet());
                ops.push(then(move |runner, q| runner.prepare(q, first_repeat)));
                Ok(ops)
            }),
        ]
    }

    fn prepare(&mut self, q: &OwnerQuery, first_repeat: u32) -> Result<Vec<Op>, Failure> {
        let spec = self.plan.runs[self.run_index()].clone();
        let resolved = q.active_brush_diameter;
        if let Some(size) = spec.size_px && (resolved - size).abs() > SIZE_TOLERANCE_PX {
            return Err(run_failure("size_mismatch", json!({ "requested": size, "resolved": resolved })));
        }
        if let Zoom::Scale(zoom) = spec.zoom && (q.camera_zoom - zoom).abs() > zoom * 1e-3 {
            return Err(run_failure("zoom_mismatch", json!({ "requested": zoom, "resolved": q.camera_zoom })));
        }
        let Some(run) = self.run.as_mut() else { return Ok(vec![]) };
        let placement = Placement::fit(&view_facts(q), spec.fit_size_px.unwrap_or(resolved), run.gesture.aspect)
            .map_err(|error| run_failure("no_visible_path", json!(error)))?;
        (run.resolved_size, run.zoom, run.placement, run.setup) = (resolved, q.camera_zoom, Some(placement), vec![Restore::of(q, run.layer)]);
        let tool = run.tool.clone();
        self.event("placement", json!({
            "visible": placement.visible, "path": placement.path, "inset": placement.inset, "footprint_clipped": placement.clipped,
            "path_document": [view_facts(q).surface_to_document([placement.path[0], placement.path[1]]),
                view_facts(q).surface_to_document([placement.path[0] + placement.path[2], placement.path[1] + placement.path[3]])],
        }));
        let mut ops = Vec::new();
        if spec.brush_id == DefaultBrushPreset::LiquifyReconstruct as u32 {
            let push = Gesture::lines(&[([0.2, 0.5], [0.8, 0.5])], 500, 0);
            ops.extend([
                Op::Dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::LiquifyPush as u32 }),
                Op::Dispatch(UiAction::SetBrushSize { value: resolved }),
                quiet(),
                self.counted(&push, &placement, "reconstruct_push"),
                then(|runner, q| {
                    if let Some(run) = runner.run.as_mut() {
                        run.setup.push(Restore::of(q, run.layer));
                    }
                    Ok(vec![])
                }),
                Op::Dispatch(UiAction::SelectBrush { id: spec.brush_id }),
                Op::Dispatch(UiAction::SetBrushSize { value: resolved }),
                until("the reconstruct brush", move |q| q.active_brush_preset == spec.brush_id),
            ]);
        }
        ops.extend(source_ops(&tool, &placement));
        let reach = placement.visible[2] * 0.01;
        let prime = Gesture::lines(&[([0.0, 0.5], [1.0, 0.5])], 50, 0);
        ops.extend([
            then(move |runner, q| {
                let (before, committed) = (Restore::of(q, runner.run.as_ref().and_then(|run| run.layer)), q.bench.committed_strokes);
                Ok(vec![
                    Op::Paced(Box::new(Paced::new(&prime, &point_placement(placement.margin_point(0), reach), false))),
                    quiet(),
                    then(move |_, after| {
                        if after.bench.committed_strokes != committed + 1 || after.bench.checkpoint == before.checkpoint {
                            return Err(run_failure("prime_failed", json!({ "committed_strokes": after.bench.committed_strokes })));
                        }
                        Ok(vec![
                            invoke(CommandId::Undo),
                            quiet(),
                            then(move |runner, undone| {
                                let found = Restore::of(undone, runner.run.as_ref().and_then(|run| run.layer));
                                if found != before {
                                    return Err(run_failure("prime_undo", json!({ "expected": before.json(), "found": found.json() })));
                                }
                                Ok(vec![])
                            }),
                        ])
                    }),
                ])
            }),
            then(move |runner, _| Ok(runner.repeat_ops(first_repeat))),
        ]);
        Ok(ops)
    }

    fn counted(&self, gesture: &Gesture, placement: &Placement, label: &'static str) -> Op {
        let (gesture, placement) = (gesture.clone(), *placement);
        then(move |_, q| {
            let before = q.bench.committed_strokes;
            let strokes = gesture.strokes.len() as u64;
            Ok(vec![
                Op::Paced(Box::new(Paced::new(&gesture, &placement, false))),
                quiet(),
                then(move |_, q| {
                    if q.bench.committed_strokes != before + strokes {
                        return Err(run_failure(label, json!({ "committed": q.bench.committed_strokes - before, "expected": strokes })));
                    }
                    Ok(vec![])
                }),
            ])
        })
    }

    fn repeat_ops(&mut self, repeat: u32) -> Vec<Op> {
        let mut ops = self.run.as_ref().and_then(|run| Some(source_ops(&run.tool, &run.placement?))).unwrap_or_default();
        ops.extend([
            quiet(),
            Op::Pause { ns: SETTLE_NS, until: None },
            then(move |runner, q| {
                let (thermal, refresh_hz, planned_hz) = (runner.read_thermal(), q.bench.device.refresh_hz, runner.plan.source["refresh_hz"].as_f64());
                let Some(run) = runner.run.as_mut() else { return Ok(vec![]) };
                run.repeat = repeat;
                (run.baseline, run.restore) = (Counts::of(&q.bench), Restore::of(q, run.layer));
                let run_start = run.heat.is_empty();
                (run.grid_epoch, run.thermal_start) = (q.bench.grid_epoch, run.thermal_start.or(Some(thermal.state)));
                run.heat.push(thermal.state);
                runner.thermal_start.get_or_insert(thermal.state);
                runner.event("repeat_begin", json!({ "checkpoint": q.bench.checkpoint, "thermal": thermal.state, "refresh_hz": refresh_hz }));
                if run_start && !thermal.cool {
                    return Err(run_failure("too_hot", json!({ "repeat": repeat, "state": thermal.state })));
                }
                if let (Some(planned), Some(hz)) = (planned_hz, refresh_hz) && (planned - hz).abs() > REFRESH_TOLERANCE_HZ {
                    return Err(run_failure("refresh_mismatch", json!({ "repeat": repeat, "planned_hz": planned, "refresh_hz": hz })));
                }
                let Some(run) = runner.run.as_mut() else { return Ok(vec![]) };
                let placement = run.placement.ok_or_else(|| run_failure("no_visible_path", Value::Null))?;
                let paced = Paced::new(&run.gesture, &placement, true);
                let (samples, strokes) = (run.gesture.sample_count(), run.gesture.strokes.len());
                let capacity = 2 * (run.gesture.span_slots() as usize + 3 * RATE_HZ as usize);
                let (detail, profile) = (runner.plan.runs[run.index].detail, runner.plan.runs[run.index].profile);
                let arm = OwnerMsg::BenchArm { run: run.index as u32, repeat, capacity, detail, profile };
                let mut ops = vec![Op::Send(Box::new(arm)), Op::Paced(Box::new(paced)), quiet(), then(move |runner, q| {
                    let Some(run) = runner.run.as_ref() else { return Ok(vec![]) };
                    if q.bench.grid_epoch != run.grid_epoch {
                        return Err(run_failure("refresh_switch", json!({ "repeat": repeat, "grid_epoch": [run.grid_epoch, q.bench.grid_epoch] })));
                    }
                    let (baseline, (ends, refused)) = (run.baseline, contact_ends(run, &q.bench));
                    for end in ends {
                        runner.event("contact_end", end);
                    }
                    if let Some((kind, detail)) = refused {
                        return Err(run_failure(kind, detail));
                    }
                    account(baseline, &q.bench, samples, strokes).map_err(|(kind, detail)| run_failure(kind, detail))?;
                    Ok(vec![])
                }), Op::Drain];
                ops.extend((0..strokes).map(|_| invoke(CommandId::Undo)));
                ops.push(quiet());
                ops.push(then(move |runner, q| Ok(runner.after_repeat(q, repeat))));
                Ok(ops)
            }),
        ]);
        ops
    }

    fn after_repeat(&mut self, q: &OwnerQuery, repeat: u32) -> Vec<Op> {
        let Some(run) = self.run.as_mut() else { return vec![] };
        let repeats = self.plan.runs[run.index].repeats;
        let found = Restore::of(q, run.layer);
        run.repeat = repeat + 1;
        if found != run.restore {
            let (expected, rebuilt) = (run.restore.json(), run.rebuilt);
            run.rebuilt = true;
            self.event("rebuild", json!({ "expected": expected, "found": found.json() }));
            if rebuilt {
                if let Some(run) = self.run.as_mut() {
                    run.failure = Some(json!({ "kind": "undo_mismatch", "detail": { "expected": expected, "found": found.json() } }));
                }
                self.rebuild_document = true;
                self.end_run();
                return vec![];
            }
            if repeat + 1 < repeats {
                let mut ops = self.document_ops();
                ops.push(then(move |runner, _| Ok(runner.run_setup_ops(repeat + 1))));
                return ops;
            }
            self.rebuild_document = true;
            self.end_run();
            return vec![];
        }
        if repeat + 1 < repeats {
            return self.repeat_ops(repeat + 1);
        }
        unwind_setup()
    }
}

fn unwind_setup() -> Vec<Op> {
    vec![quiet(), then(|runner, q| {
        let Some(run) = runner.run.as_mut() else { return Ok(vec![]) };
        let found = Restore::of(q, run.layer);
        match run.setup.last().copied() {
            Some(expected) if expected != found => {
                let left = run.setup.len() - 1;
                runner.event("rebuild", json!({ "expected": expected.json(), "found": found.json(), "setup_left": left }));
                runner.rebuild_document = true;
            }
            Some(_) if run.setup.len() > 1 => {
                run.setup.pop();
                let mut ops = vec![invoke(CommandId::Undo)];
                ops.extend(unwind_setup());
                return Ok(ops);
            }
            _ => {}
        }
        runner.end_run();
        Ok(vec![])
    })]
}

fn source_ops(tool: &str, placement: &Placement) -> Vec<Op> {
    if !matches!(tool, "clone" | "heal") {
        return Vec::new();
    }
    vec![
        invoke(CommandId::CloneSourceArm),
        Op::Paced(Box::new(Paced::new(&Gesture::tap([0.5, 0.5]), &point_placement(placement.margin_point(1), 0.0), false))),
        quiet(),
        then(|_, q| match &q.bench.stroke_refusal {
            Some(refusal) => Err(run_failure("no_clone_source", json!(refusal))),
            None => Ok(vec![]),
        }),
    ]
}

fn contact_ends(run: &RunState, facts: &BenchFacts) -> (Vec<Value>, Option<(&'static str, Value)>) {
    let commits: Vec<_> = facts.commits.iter().filter(|commit| commit.ordinal > run.baseline.committed_strokes).collect();
    let downs: Vec<_> = facts.downs.iter().filter(|down| down.ordinal > run.baseline.downs).collect();
    let matched = commits.len() == run.contacts.len();
    let mut refused = None;
    let mut inputs = run.baseline.input_events;
    let ends = run.contacts.iter().enumerate().map(|(index, contact)| {
        let commit = commits.get(index).filter(|_| matched);
        let delta = commit.map(|commit| commit.input_events - std::mem::replace(&mut inputs, commit.input_events));
        let at = downs.iter().position(|down| down.contact == *contact);
        let refusal = at.and_then(|at| downs[at].refusal.clone());
        let memory = at.map(|at| downs.get(at + 1).map_or(facts.memory_refusals, |next| next.memory_refusals).saturating_sub(downs[at].memory_refusals));
        let admission = match (at, &refusal, commit) {
            (Some(_), Some(_), _) => "refused",
            (Some(_), None, Some(_)) => "admitted",
            _ => "unknown",
        };
        let samples = run.gesture.strokes[index].samples();
        refused = refused.take().or_else(|| match (at, &refusal, memory, delta) {
            (None, ..) => Some(("no_down", json!({ "contact": contact }))),
            (_, Some(refusal), ..) => Some(("stroke_refused", json!({ "contact": contact, "refusal": refusal }))),
            (_, None, Some(refusals @ 1..), _) => Some(("allocation_refusal", json!({ "contact": contact, "refusals": refusals }))),
            (_, None, _, Some(delta)) if delta != samples as u64 => Some(("input_mismatch", json!({ "contact": contact, "samples_sent": samples, "input_events": delta }))),
            _ => None,
        });
        json!({
            "contact": contact, "stroke": commit.map(|commit| commit.stroke), "input_events_delta": delta,
            "committed_strokes_delta": if matched { json!(1) } else { Value::Null }, "admission": admission,
            "refusal": refusal, "memory_refusals": memory, "samples": samples,
        })
    }).collect();
    (ends, refused)
}

fn point_placement([x, y]: [f32; 2], reach: f32) -> Placement {
    Placement { visible: [x - reach, y - reach, 2.0 * reach, 2.0 * reach], path: [x - reach, y - reach, 2.0 * reach, 2.0 * reach], inset: 0.0, clipped: false }
}

fn view_facts(q: &OwnerQuery) -> ViewFacts {
    ViewFacts { document: q.active_canvas.unwrap_or([0, 0]), document_to_surface: q.bench.document_to_surface, work_area: q.bench.work_area }
}

fn seen(q: &OwnerQuery) -> Value {
    json!({
        "startup_complete": q.startup_complete, "paint_ready": q.paint_ready, "frames_rendered": q.frames_rendered,
        "launch_decided": q.bench.launch_decided, "host_error": q.host_error, "unsettled": q.unsettled().collect::<Vec<_>>(),
        "active_canvas": q.active_canvas, "editing_layer": q.editing_layer, "layer_labels": q.layer_labels,
        "layers": q.bench.layers.iter().map(|l| json!({ "id": l.id, "blend": l.blend, "opacity": l.opacity })).collect::<Vec<_>>(),
        "active_brush_preset": q.active_brush_preset,
    })
}

fn device_facts(device: &BenchDevice) -> Value {
    let adapter = &device.adapter;
    json!({
        "adapter": { "name": adapter.name, "vendor": adapter.vendor, "device": adapter.device, "driver": adapter.driver, "backend": adapter.backend },
        "timestamp_queries": device.timestamp_queries, "phases_unavailable": !device.gpu_phases, "present_mode": device.present_mode, "shown_source": device.shown_source,
    })
}

fn phase_name(phase: PenPhase) -> &'static str {
    match phase {
        PenPhase::Down => "down",
        PenPhase::Move => "move",
        PenPhase::Up => "up",
        PenPhase::Cancel => "cancel",
        PenPhase::Hover => "hover",
    }
}

pub fn build_profile() -> &'static str {
    env!("CAPY_BUILD_PROFILE")
}

pub fn measurable(profile: &str) -> Result<(), String> {
    match profile {
        "debug" => Err("a debug build is too slow to measure; build with --profile dev-perf or --release".into()),
        _ => Ok(()),
    }
}

pub fn build_info(host: &BenchHost) -> Value {
    json!({
        "version": env!("CARGO_PKG_VERSION"), "commit": layer_build_info::revision(), "profile": build_profile(), "features": ["bench"],
        "app_id": host.app_id,
    })
}
