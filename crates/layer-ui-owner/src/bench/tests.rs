use super::*;
use super::gesture::GestureKind;
use layer_canvas_host::frame_record::BENCH_FRAMES_HEADER;
use crate::owner_state::{BenchAdapter, BenchCommit, BenchDown, BenchLayer};
use std::cell::RefCell;

const PERIOD_NS: u64 = 8_333_333;

thread_local! {
    static READINGS: RefCell<VecDeque<Thermal>> = const { RefCell::new(VecDeque::new()) };
}

fn thermal() -> Thermal {
    READINGS.with(|readings| {
        let mut readings = readings.borrow_mut();
        match readings.len() {
            0 => Thermal::UNKNOWN,
            1 => readings[0],
            _ => readings.pop_front().unwrap(),
        }
    })
}

fn heat(state: &'static str) -> Thermal {
    Thermal { state, cool: matches!(state, "none" | "light") }
}

fn test_host() -> BenchHost {
    BenchHost { platform: "test", app_id: "art.capycanvas.bench".into(), thermal }
}

struct SentBatch {
    contact: u64,
    samples: Vec<(PenPhase, u64)>,
    sent_ns: u64,
}

#[derive(Default)]
struct FakeOwner {
    canvas: Option<[u32; 2]>,
    layers: Vec<BenchLayer>,
    editing: Option<u64>,
    preset: u32,
    diameter: f32,
    max_diameter: f32,
    zoom: f32,
    input_events: u64,
    committed: u64,
    commits: Vec<BenchCommit>,
    downs: Vec<BenchDown>,
    refuse_contact: Option<u64>,
    unrecorded_contact: Option<u64>,
    refusing: bool,
    checkpoint: u64,
    history: Vec<(u64, Vec<BenchLayer>)>,
    undos: usize,
    ignored_undo: Option<usize>,
    stale_content_undo: Option<usize>,
    source_arms: usize,
    arming_source: bool,
    sizes: std::collections::HashMap<u32, f32>,
    next_id: u64,
    next_layer: u64,
    photo_layers: u64,
    drop_sample: Option<u64>,
    batches: Vec<SentBatch>,
    arms: Vec<(u32, u32, usize, bool, bool)>,
    launching_queries: u32,
    device: BenchDevice,
    refresh_when_armed: Option<f64>,
    grid_epoch: u64,
    switch_grid_when_armed: bool,
    error_after_open: Option<String>,
    late_drain: bool,
    host_error: Option<String>,
}

fn stock_size(brush: u32) -> f32 {
    DefaultBrushPreset::ALL.iter().find(|preset| **preset as u32 == brush).map_or(14.0, |preset| layer_core::default_brush(*preset).diameter)
}

impl FakeOwner {
    fn new() -> Self {
        let mut owner = Self { max_diameter: 2000.0, zoom: 1.0, next_id: 100, ..Self::default() };
        owner.open(None);
        owner
    }

    fn open(&mut self, canvas: Option<[u32; 2]>) {
        self.canvas = canvas;
        self.history.clear();
        self.layers.clear();
        self.next_layer = 0;
        self.layer();
    }

    fn layer(&mut self) -> u64 {
        self.next_layer += 1;
        self.layers.push(BenchLayer { id: self.next_layer, opacity: 1.0, content: Some(self.next_layer), ..BenchLayer::default() });
        self.editing = Some(self.next_layer);
        self.next_layer
    }

    fn query(&self) -> OwnerQuery {
        OwnerQuery {
            startup_complete: true, paint_ready: true, frames_rendered: 1, frames_idle: true, frames_drawn: true, region_cache_prepared: true,
            compiling_shaders: false, navigator_resize_pending: false, workspace_save_pending: false, ui_snapshot_deferred: false,
            thumbnails_pending: false, pending_document_edits: false, document_revision: self.checkpoint, camera_revision: 0,
            active_canvas: self.canvas, active_brush_preset: self.preset, active_brush_diameter: self.diameter, camera_zoom: self.zoom,
            camera_translation: [0.0; 2], editing_layer: self.editing,
            layer_labels: self.layers.iter().map(|layer| (layer.id, format!("Layer {}", layer.id))).collect(),
            host_error: self.host_error.clone(), camera_json: Value::Null, work_area_logical: [0.0, 0.0, 1600.0, 1000.0],
            brush_tool: match DefaultBrushPreset::ALL.iter().find(|preset| **preset as u32 == self.preset) {
                Some(DefaultBrushPreset::Eraser) => "eraser".into(),
                Some(DefaultBrushPreset::CloneStamp) => "clone".into(),
                Some(DefaultBrushPreset::HealingBrush) => "heal".into(),
                _ => "pencil".into(),
            },
            zen_mode: false, placement_json: Value::Null, workspace_id: None, workspace_ready: true, workspace_busy: false, bubble_count: 0,
            color_shape: Default::default(), color_slot: Default::default(), hdr_intensity: 1.0, is_float_document: false,
            color_linear_srgb: [0.0; 4], overviews_count: 0, next_presentation_ns: 0, frame_period_ns: PERIOD_NS,
            workspace_images_pending: false, stats: Default::default(),
            bench: BenchFacts {
                launch_decided: self.launching_queries == 0, input_events: self.input_events, committed_strokes: self.committed, commits: self.commits.clone(), downs: self.downs.clone(), memory_refusals: 0,
                stroke_refusal: None, grid_epoch: self.grid_epoch, checkpoint: self.checkpoint, layers: self.layers.clone(),
                document_to_surface: [self.zoom * 0.25, 0.0, 0.0, self.zoom * 0.25, 20.0, 10.0], work_area: [0.0, 0.0, 1600.0, 1000.0],
                scale: 1.0, prediction: json!({ "feedback": true }), device: self.device.clone(),
            },
        }
    }

    fn handle(&mut self, msg: OwnerMsg, now: u64) {
        match msg {
            OwnerMsg::Query(reply) => {
                let _ = reply.send(self.query());
                self.launching_queries = self.launching_queries.saturating_sub(1);
            }
            OwnerMsg::BenchResetBrushes(reply) => {
                self.sizes.clear();
                self.diameter = stock_size(self.preset).min(self.max_diameter);
                let _ = reply.send(Ok(()));
            }
            OwnerMsg::Dispatch(action, reply) => {
                match action {
                    UiAction::SelectBrush { id } => (self.preset, self.diameter) = (id, self.sizes.get(&id).copied().unwrap_or_else(|| stock_size(id).min(self.max_diameter))),
                    UiAction::SetBrushSize { value } => {
                        self.diameter = value.min(self.max_diameter);
                        self.sizes.insert(self.preset, self.diameter);
                    }

                    UiAction::SelectLayer { id } => self.editing = Some(id),
                    UiAction::SetZoom { zoom } => self.zoom = zoom,
                    UiAction::Invoke { command: CommandId::FitCanvas } => self.zoom = 0.375,
                    UiAction::Invoke { command: CommandId::AddLayer } => drop(self.layer()),
                    UiAction::Invoke { command: CommandId::Undo } => {
                        self.undos += 1;
                        if self.ignored_undo != Some(self.undos) && let Some((checkpoint, layers)) = self.history.pop() {
                            self.checkpoint = checkpoint;
                            if self.stale_content_undo != Some(self.undos) {
                                self.layers = layers;
                            }
                        }
                    }
                    UiAction::Invoke { command: CommandId::CloneSourceArm } => (self.source_arms, self.arming_source) = (self.source_arms + 1, true),
                    UiAction::Layer { action: layer_ui::LayerAction::Blend { id, value } } => self.layers.iter_mut().filter(|l| l.id == id).for_each(|l| l.blend = value),
                    UiAction::SetLayerOpacity { id: Some(id), opacity } => self.layers.iter_mut().filter(|l| l.id == id).for_each(|l| l.opacity = opacity),
                    _ => {}
                }
                let _ = reply.send(Ok(()));
            }
            OwnerMsg::OpenProject(document, reply) => {
                assert_eq!(self.launching_queries, 0, "the bench opened its document before the app decided its launch screen");
                let size = document.composition().size;
                self.open(Some(size));
                self.host_error = self.error_after_open.clone();
                let _ = reply.send(Ok(size));
            }
            OwnerMsg::OpenPath(_, reply) => {
                self.open(Some([4000, 3000]));
                for _ in 1..self.photo_layers {
                    self.layer();
                }
                let _ = reply.send(Ok([4000, 3000]));
            }
            OwnerMsg::Contact { batch, .. } => {
                self.batches.push(SentBatch { contact: batch.contact(), samples: batch.samples().iter().map(|s| (s.phase, s.time_ns)).collect(), sent_ns: now });
                for sample in batch.samples() {
                    if self.arming_source {
                        self.arming_source = sample.phase != PenPhase::Up;
                        continue;
                    }
                    if sample.phase == PenPhase::Down {
                        let ordinal = self.downs.len() as u64 + 1;
                        self.refusing = self.refuse_contact == Some(batch.contact());
                        if self.unrecorded_contact != Some(batch.contact()) {
                            self.downs.push(BenchDown { ordinal, contact: batch.contact(), refusal: self.refusing.then(|| "LockedLayer".into()), memory_refusals: 0 });
                        }
                    }
                    if self.refusing {
                        continue;
                    }
                    if self.drop_sample == Some(self.input_events + 1) {
                        self.drop_sample = None;
                        continue;
                    }
                    self.input_events += 1;
                    if sample.phase == PenPhase::Up {
                        self.committed += 1;
                        self.next_id += 1;
                        self.commits.push(BenchCommit { ordinal: self.committed, stroke: 9000 + self.committed, input_events: self.input_events });
                        self.history.push((self.checkpoint, self.layers.clone()));
                        self.checkpoint = self.next_id;
                        if let Some(layer) = self.layers.iter_mut().find(|l| Some(l.id) == self.editing) {
                            (layer.paint_revision, layer.content) = (layer.paint_revision + 1, Some(self.next_id));
                        }
                    }
                }
            }
            OwnerMsg::BenchArm { run, repeat, capacity, detail, profile } => {
                self.arms.push((run, repeat, capacity, detail, profile));
                self.device.refresh_hz = self.refresh_when_armed.or(self.device.refresh_hz);
                self.grid_epoch += if self.switch_grid_when_armed { 2 } else { 0 };
            }
            OwnerMsg::BenchDrain(reply) => {
                let (run, repeat) = self.arms.last().map_or((0, 0), |arm| (arm.0, arm.1));
                let _ = reply.send(BenchDrain { frames_csv: format!("{run},{repeat},frame\n"), complete: !self.late_drain, overflow: false });
            }
            _ => {}
        }
    }
}

fn plan(document: &str, runs: &str) -> Plan {
    parse_plan(&format!(r#"{{"schema":"capy-brush-bench-plan/0","name":"unit","document":{document},"runs":[{runs}]}}"#)).unwrap()
}

fn drive(owner: &mut FakeOwner, plan: Plan, late_ns: u64) -> (Output, Finished) {
    drive_late(owner, plan, &|_| late_ns)
}

fn drive_late(owner: &mut FakeOwner, plan: Plan, late_ns: &dyn Fn(usize) -> u64) -> (Output, Finished) {
    let photo = plan.document.path.clone().map(|path| PhotoSource::Path(path.into()));
    let mut runner = BenchRunner::new(plan, photo, test_host(), "unit-1".into());
    let mut output = Output::default();
    let (mut now, mut contacts) = (1_000_000_000, 0);
    for _ in 0..2_000_000 {
        let step = runner.poll(now);
        for msg in step.send {
            let enqueued = if matches!(msg, OwnerMsg::Contact { .. }) { contacts += 1; now + late_ns(contacts) } else { now };
            owner.handle(msg, enqueued);
            runner.sent(enqueued);
        }
        let taken = runner.take_output();
        for (mine, (_, text)) in [&mut output.samples, &mut output.events, &mut output.frames].into_iter().zip(taken.streams()) {
            mine.push_str(text);
        }
        if let Some(finished) = runner.finished() {
            return (output, Finished { meta: finished.meta.clone(), done: finished.done.clone(), valid: finished.valid });
        }
        now = step.wake_at_ns.max(now + 1);
    }
    panic!("the runner never finished");
}

fn events(output: &Output, kind: &str) -> Vec<Value> {
    output.events.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).filter(|event| event["kind"] == kind).collect()
}

const BLANK: &str = r#"{"kind":"blank","w":4000,"h":3000}"#;

#[test]
fn a_plan_runs_every_repeat_with_paced_contacts_accounted_inputs_and_undone_strokes() {
    let mut owner = FakeOwner::new();
    let plan = plan(BLANK, r#"{"run":"pen-hatching","brush_id":2,"brush_name":"Pencil","size_px":40,"gesture":"hatching","duration_ms":1000,"repeats":2,"zoom":1.0}"#);
    let gesture = Gesture::generate(GestureKind::Hatching, 1000);
    let (output, finished) = drive(&mut owner, plan, 0);
    assert!(finished.valid, "{}", output.events);
    let done: Value = serde_json::from_str(&finished.done.to_json()).unwrap();
    assert_eq!((done["runs"].as_u64(), done["frames"].as_u64(), done["valid"].as_bool()), (Some(1), Some(2), Some(true)));
    assert_eq!(done["samples"].as_u64(), Some(2 * gesture.sample_count() as u64));
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    let run = &meta["runs"][0];
    assert_eq!((run["index"].as_u64(), run["run"].as_str(), run["brush_name"].as_str(), run["resolved_size_px"].as_f64()), (Some(0), Some("pen-hatching"), Some("Pencil"), Some(40.0)));
    assert_eq!((run["gesture"].as_str(), run["zoom"].as_f64(), run["repeats"].as_u64(), run["valid"].as_bool()), (Some("hatching"), Some(1.0), Some(2), Some(true)));
    assert_eq!(meta["pen_axes"], json!(["pressure", "tilt"]));
    assert_eq!(owner.arms.iter().map(|arm| (arm.0, arm.1, arm.3)).collect::<Vec<_>>(), [(0, 0, true), (0, 1, true)]);
    assert!(owner.arms[0].2 >= 2 * gesture.span_slots() as usize);
    assert_eq!(output.frames, format!("{BENCH_FRAMES_HEADER}0,0,frame\n0,1,frame\n"));
    assert_eq!(owner.history.len(), 0, "measured strokes and the prime were all undone");

    let rows: Vec<Vec<&str>> = output.samples.lines().skip(1).map(|line| line.split(',').collect()).collect();
    assert_eq!(rows.len(), 2 * gesture.sample_count());
    for row in &rows {
        let (scheduled, deadline, sent): (u64, u64, u64) = (row[6].parse().unwrap(), row[7].parse().unwrap(), row[8].parse().unwrap());
        assert!(scheduled <= deadline && deadline == sent, "{row:?}");
    }
    let first_repeat: Vec<_> = rows.iter().filter(|row| row[1] == "0").collect();
    let t0: u64 = first_repeat[0][6].parse().unwrap();
    for (row, slot) in first_repeat.iter().zip(gesture.strokes.iter().flat_map(|s| (0..s.samples() as u64).map(move |i| s.start_slot + i))) {
        assert_eq!(row[6].parse::<u64>().unwrap(), t0 + slot_ns(slot));
    }

    let measured: Vec<_> = owner.batches.iter().filter(|batch| first_repeat.iter().any(|row| row[3] == batch.contact.to_string())).collect();
    for stroke in measured.chunk_by(|a, b| a.contact == b.contact) {
        assert_eq!(stroke[0].samples.iter().map(|s| s.0).collect::<Vec<_>>(), [PenPhase::Down]);
        assert!(stroke[1..stroke.len() - 1].iter().all(|batch| batch.samples.len() == 2 && batch.samples.iter().all(|s| s.0 == PenPhase::Move)));
        assert_eq!(stroke.last().unwrap().samples.last().unwrap().0, PenPhase::Up);
        for batch in stroke {
            assert_eq!(batch.sent_ns, batch.samples.last().unwrap().1);
        }
    }

    let ends = events(&output, "contact_end");
    assert_eq!(ends.len(), 2 * gesture.strokes.len());
    for (end, stroke) in ends.iter().zip(gesture.strokes.iter().chain(&gesture.strokes)) {
        assert_eq!(end["detail"]["input_events_delta"].as_u64(), Some(stroke.samples() as u64));
        assert_eq!(end["detail"]["committed_strokes_delta"].as_u64(), Some(1));
        assert!(end["detail"]["stroke"].as_u64().unwrap() > 9000);
        assert!(rows.iter().any(|row| end["detail"]["contact"] == row[3].parse::<u64>().unwrap()));
    }
    let placement = &events(&output, "placement")[0]["detail"];
    let path: Vec<f64> = serde_json::from_value(placement["path"].clone()).unwrap();
    for row in &rows {
        let (x, y): (f64, f64) = (row[9].parse().unwrap(), row[10].parse().unwrap());
        assert!(x >= path[0] - 0.01 && x <= path[0] + path[2] + 0.01 && y >= path[1] - 0.01 && y <= path[1] + path[3] + 0.01);
    }
}

#[test]
fn meta_records_the_device_and_its_first_and_last_refresh_rate_and_only_profiled_runs_time_the_gpu() {
    let adapter = BenchAdapter { name: "Fake GPU".into(), vendor: 0x10de, device: 0x2684, driver: "1.0".into(), backend: "vulkan".into() };
    let device = BenchDevice { adapter, timestamp_queries: true, gpu_phases: false, present_mode: "fifo".into(), refresh_hz: Some(120.0), shown_source: "presentation".into() };
    let mut owner = FakeOwner { device, refresh_when_armed: Some(60.0), ..FakeOwner::new() };
    let runs = r#"{"run":"plain","brush_id":2,"gesture":"flicks","duration_ms":250,"profile":false,"detail":false},{"run":"timed","brush_id":2,"gesture":"flicks","duration_ms":250}"#;
    let text = format!(r#"{{"schema":"capy-brush-bench-plan/0","name":"unit","profile":true,"document":{BLANK},"runs":[{runs}]}}"#);
    let (output, finished) = drive(&mut owner, parse_plan(&text).unwrap(), 0);
    assert!(finished.valid, "{}", output.events);
    assert_eq!(owner.arms.iter().map(|arm| (arm.0, arm.3, arm.4)).collect::<Vec<_>>(), [(0, false, false), (1, true, true)]);
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    let device = &meta["device"];
    assert_eq!(device["adapter"], json!({ "name": "Fake GPU", "vendor": 0x10de, "device": 0x2684, "driver": "1.0", "backend": "vulkan" }));
    assert_eq!((device["timestamp_queries"].as_bool(), device["present_mode"].as_str(), device["shown_source"].as_str()), (Some(true), Some("fifo"), Some("presentation")));
    assert_eq!(device["phases_unavailable"].as_bool(), Some(true), "a device that cannot time phases says so instead of refusing the run");
    assert_eq!((device["refresh_hz_start"].as_f64(), device["refresh_hz_end"].as_f64(), meta["runs"][1]["refresh_hz_end"].as_f64()), (Some(120.0), Some(60.0), Some(60.0)));
    let flags = |run: &Value| (run["detail"].as_bool(), run["profile"].as_bool());
    assert_eq!((flags(&meta["runs"][0]), flags(&meta["runs"][1])), ((Some(false), Some(false)), (Some(true), Some(true))));
}

#[test]
fn ladder_rungs_with_one_fit_footprint_replay_one_trajectory() {
    let mut owner = FakeOwner::new();
    let rung = |size: u32| format!(r#"{{"run":"rung-{size}","brush_id":2,"size_px":{size},"fit_size_px":1024,"gesture":"long-sweep","duration_ms":300}}"#);
    let plan = plan(BLANK, &[rung(64), rung(512)].join(","));
    let (output, finished) = drive(&mut owner, plan, 0);
    assert!(finished.valid, "{}", output.events);
    let positions = |run: &str| output.samples.lines().skip(1).filter(|line| line.starts_with(&format!("{run},"))).map(|line| line.split(',').skip(9).take(2).collect::<Vec<_>>().join(",")).collect::<Vec<_>>();
    assert!(!positions("0").is_empty());
    assert_eq!(positions("0"), positions("1"));
}

#[test]
fn a_frame_drain_still_owed_callbacks_fails_its_run() {
    let mut owner = FakeOwner { late_drain: true, ..FakeOwner::new() };
    let (output, finished) = drive(&mut owner, plan(BLANK, r#"{"run":"late","brush_id":2,"gesture":"flicks","duration_ms":250}"#), 0);
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    assert_eq!((finished.valid, meta["runs"][0]["failure"]["kind"].as_str()), (false, Some("late_callbacks")), "{}", output.events);
}

#[test]
fn lost_input_fails_its_run_and_the_next_run_starts_on_a_rebuilt_document() {
    let mut owner = FakeOwner::new();
    let plan = plan(BLANK, r#"{"run":"lossy","brush_id":2,"gesture":"flicks","duration_ms":800},{"run":"clean","brush_id":2,"gesture":"flicks","duration_ms":800}"#);
    owner.drop_sample = Some(20);
    let (output, finished) = drive(&mut owner, plan, 0);
    assert!(!finished.valid);
    let mismatch = events(&output, "input_mismatch");
    assert_eq!(mismatch.len(), 1, "{}", output.events);
    let detail = &mismatch[0]["detail"];
    assert_eq!(detail["input_events"].as_u64().unwrap() + 1, detail["samples_sent"].as_u64().unwrap());
    assert_eq!(events(&output, "rebuild").len(), 1);
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    assert_eq!(meta["runs"][0]["failure"]["kind"], "input_mismatch");
    assert_eq!((meta["runs"][0]["valid"].as_bool(), meta["runs"][1]["valid"].as_bool()), (Some(false), Some(true)));
}

#[test]
fn each_run_waits_for_the_device_to_cool_for_at_most_a_minute_and_a_hot_start_fails_the_run() {
    READINGS.with(|readings| *readings.borrow_mut() = ["moderate", "light", "light", "light", "severe"].map(heat).into());
    let mut owner = FakeOwner::new();
    let plan = plan(BLANK, r#"{"run":"cooled","brush_id":2,"gesture":"flicks","duration_ms":250},{"run":"hot","brush_id":2,"gesture":"flicks","duration_ms":250}"#);
    let (output, finished) = drive(&mut owner, plan, 0);
    assert!(!finished.valid, "{}", output.events);
    let waits: Vec<_> = events(&output, "thermal_wait").into_iter().map(|event| (event["run"].clone(), event["detail"].clone())).collect();
    assert_eq!(waits, [
        (json!(0), json!({ "waited_ms": 1000, "state": "light", "cooled": true })),
        (json!(1), json!({ "waited_ms": 60_000, "state": "severe", "cooled": false })),
    ]);
    let changes: Vec<_> = events(&output, "thermal").into_iter().map(|event| event["detail"].clone()).collect();
    assert_eq!(changes, [json!({ "from": "moderate", "to": "light" }), json!({ "from": "light", "to": "severe" })]);
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    assert_eq!((meta["thermal_start"].as_str(), meta["thermal_end"].as_str()), (Some("light"), Some("severe")), "meta starts at the first measured reading");
    let heat_of = |run: &Value| (run["thermal_start"].clone(), run["thermal_end"].clone());
    assert_eq!(meta["runs"].as_array().unwrap().iter().map(heat_of).collect::<Vec<_>>(), [(json!("light"), json!("light")), (json!("severe"), json!("severe"))]);
    assert_eq!((meta["runs"][0]["valid"].as_bool(), &meta["runs"][1]["failure"]), (Some(true), &json!({ "kind": "too_hot", "detail": { "repeat": 0, "state": "severe" } })));
}

#[test]
fn a_run_that_heats_up_after_its_start_keeps_measuring_and_records_each_repeat() {
    READINGS.with(|readings| *readings.borrow_mut() = ["light", "light", "moderate", "severe"].map(heat).into());
    let mut owner = FakeOwner::new();
    let (output, finished) = drive(&mut owner, plan(BLANK, r#"{"run":"r","brush_id":2,"gesture":"flicks","duration_ms":250,"repeats":3}"#), 0);
    assert!(finished.valid, "{}", output.events);
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    assert_eq!((&meta["runs"][0]["thermal_repeats"], meta["runs"][0]["repeats_done"].as_u64()), (&json!(["light", "moderate", "severe"]), Some(3)));
}

#[test]
fn a_run_measured_at_another_refresh_rate_than_its_plan_fails_and_mode_changes_are_logged() {
    let mut owner = FakeOwner { device: BenchDevice { refresh_hz: Some(120.0), ..BenchDevice::default() }, refresh_when_armed: Some(60.0), ..FakeOwner::new() };
    let runs = r#"{"run":"a","brush_id":2,"gesture":"flicks","duration_ms":250},{"run":"b","brush_id":2,"gesture":"flicks","duration_ms":250}"#;
    let text = format!(r#"{{"schema":"capy-brush-bench-plan/0","name":"unit","refresh_hz":120,"document":{BLANK},"runs":[{runs}]}}"#);
    let (output, finished) = drive(&mut owner, parse_plan(&text).unwrap(), 0);
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    assert_eq!((meta["runs"][0]["valid"].as_bool(), meta["runs"][1]["failure"]["kind"].as_str()), (Some(true), Some("refresh_mismatch")));
    let changes: Vec<_> = events(&output, "refresh").into_iter().map(|event| event["detail"].clone()).collect();
    assert_eq!(changes, [json!({ "from": 120.0, "to": 60.0 })]);
}

#[test]
fn a_refresh_switch_and_back_during_a_gesture_fails_its_run() {
    let mut owner = FakeOwner { device: BenchDevice { refresh_hz: Some(120.0), ..BenchDevice::default() }, switch_grid_when_armed: true, ..FakeOwner::new() };
    let text = format!(r#"{{"schema":"capy-brush-bench-plan/0","name":"unit","refresh_hz":120,"document":{BLANK},"runs":[{{"run":"a","brush_id":2,"gesture":"flicks","duration_ms":250}}]}}"#);
    let (output, finished) = drive(&mut owner, parse_plan(&text).unwrap(), 0);
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    assert_eq!(meta["runs"][0]["failure"]["kind"].as_str(), Some("refresh_switch"), "{}", output.events);
    assert!(events(&output, "refresh").is_empty(), "the queries only ever saw 120 Hz");
}

thread_local! {
    static RAISED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn raise_this_thread() -> Result<String, String> {
    RAISED.with(|raised| raised.set(true));
    Err("nice -8: Permission denied".into())
}

fn plan_launch(name: &str) -> (std::path::PathBuf, BenchLaunch) {
    let dir = std::env::temp_dir().join(format!("capy-bench-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let plan_path = dir.join("plan.json");
    std::fs::write(&plan_path, format!(r#"{{"schema":"capy-brush-bench-plan/0","name":"unit","document":{BLANK},"runs":[{{"run":"r","brush_id":2,"gesture":"flicks"}}]}}"#)).unwrap();
    let launch = BenchLaunch { plan: PlanFile::Exact(plan_path), results: ResultsDir::Exact(dir.join("out")), close_when_done: true, replay: native::ReplayThread::sleeping(raise_this_thread) };
    (dir, launch)
}

#[test]
fn the_build_profile_is_the_cargo_profile_that_built_the_binary() {
    let exe = std::env::current_exe().unwrap();
    assert!(exe.ancestors().any(|dir| dir.file_name().is_some_and(|name| name == build_profile())), "{} built {}", build_profile(), exe.display());
}

#[test]
fn a_debug_build_refuses_its_plan_before_writing_a_run() {
    let (dir, launch) = plan_launch("debug");
    let Err((refused, kind, reason, echo)) = native::prepare(&launch, &test_host(), "debug") else { panic!("a debug build ran its plan") };
    assert_eq!((refused, kind, echo), (dir.join("out"), "debug_build", native::PlanEcho::default()), "a refusal before the plan is read names no plan");
    assert!(reason.contains("dev-perf"), "{reason}");
    assert!(!dir.join("out").exists());
    assert!(native::prepare(&launch, &test_host(), "dev-perf").is_ok());
    assert!(dir.join("out/meta.json").is_file());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_plan_under_a_root_must_be_a_relative_file_inside_it() {
    let (dir, _) = plan_launch("confined");
    std::fs::create_dir_all(dir.join("root/sub")).unwrap();
    std::fs::write(dir.join("root/sub/plan.json"), "{}").unwrap();
    let under = |relative: &str| PlanFile::Under { root: dir.join("root"), relative: relative.into() }.resolve();
    assert_eq!(under("sub/plan.json"), Ok(dir.join("root/sub/plan.json").canonicalize().unwrap()));
    for refused in ["", "sub", "../plan.json", "sub/../../plan.json", "missing.json", dir.join("root/sub/plan.json").to_str().unwrap()] {
        assert!(under(refused).unwrap_err().contains("is not a file under"), "{refused:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_refused_plan_echoes_the_run_id_and_digest_it_read_and_nothing_it_did_not() {
    let (dir, mut launch) = plan_launch("refused");
    let text = r#"{"schema":"capy-brush-bench-plan/0","name":"unit","run_id":"plan-7","document":{"kind":"photo","w":40,"h":30,"path":"missing.jpg"},"runs":[{"run":"r","brush_id":2,"gesture":"flicks"}]}"#;
    std::fs::write(dir.join("plan.json"), text).unwrap();
    launch.results = ResultsDir::Under(dir.join("results"));
    let Err((refused, kind, _, echo)) = native::prepare(&launch, &test_host(), "dev-perf") else { panic!("a plan with a missing fixture ran") };
    assert_eq!((kind, &echo), ("plan_refused", &native::PlanEcho { run_id: "plan-7".into(), sha256: parse_plan(text).unwrap().sha256 }));
    std::fs::write(dir.join("plan.json"), "changed after the refusal").unwrap();
    native::refuse(&refused, &test_host(), &echo, kind, json!("missing fixture")).unwrap();
    let read = |name: &str| serde_json::from_str::<Value>(&std::fs::read_to_string(refused.join(name)).unwrap()).unwrap();
    let (done, meta) = (read(RunDir::DONE), read("meta.json"));
    assert_eq!((done["run_id"].as_str(), done["plan_sha256"].as_str(), done["valid"].as_bool()), (Some("plan-7"), Some(echo.sha256.as_str()), Some(false)));
    assert_eq!((meta["refusal"].as_str(), meta["run_id"].as_str()), (Some("plan_refused"), Some("plan-7")));
    std::fs::write(dir.join("plan.json"), "not json").unwrap();
    let Err((_, _, _, unparsed)) = native::prepare(&launch, &test_host(), "dev-perf") else { panic!("an unparsable plan ran") };
    assert_eq!(unparsed, native::PlanEcho { run_id: String::new(), sha256: layer_ui::paper_library::sha256_hex(b"not json") });
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_replay_thread_raises_its_own_priority_before_the_plan_and_meta_records_the_outcome_and_its_wait() {
    let (dir, mut launch) = plan_launch("priority");
    launch.replay.wait = "test_deadline";
    assert!(native::prepare(&launch, &test_host(), "dev-perf").is_ok());
    assert!(RAISED.with(std::cell::Cell::get), "the thread that runs the plan raised itself");
    let meta: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("out/meta.json")).unwrap()).unwrap();
    assert_eq!(meta["replay_thread"], json!({ "refused": "nice -8: Permission denied", "wait": "test_deadline" }));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_run_that_ends_in_a_host_error_still_closes_the_app_after_writing_invalid_results() {
    let (dir, launch) = plan_launch("host-error");
    struct Idle;
    impl ctk_runtime::platform::LoopWaker for Idle {
        fn wake(&self) {}
        fn wait_until(&self, _: Option<u64>) {}
    }
    let (sender, inbox) = crate::owner::owner_channel(Arc::new(Idle));
    let outcome = native::BenchOutcome::default();
    let published = outcome.clone();
    let serving = std::thread::spawn(move || {
        let mut owner = FakeOwner { error_after_open: Some("Canvas stopped.".into()), ..FakeOwner::new() };
        let done = dir.join("out").join(RunDir::DONE);
        loop {
            match inbox.recv_timeout(std::time::Duration::from_secs(30)).expect("the bench asks the app to close") {
                OwnerMsg::BenchQuit => return (dir, done.is_file(), published.exit_code()),
                msg => owner.handle(msg, 0),
            }
        }
    });
    let started = std::time::Instant::now();
    let clock = move || 1_000_000_000 + started.elapsed().as_nanos() as u64;
    native::run_then_close(&sender, &clock, &launch, &test_host(), &outcome);
    let (dir, written, exit_at_close) = serving.join().unwrap();
    assert!(written, "the results were complete before the close");
    assert_eq!(exit_at_close, 1, "the invalid outcome was published before the close");
    let done: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("out").join(RunDir::DONE)).unwrap()).unwrap();
    assert_eq!(done["valid"], json!(false));
    std::fs::remove_dir_all(&dir).unwrap();
}

fn drive_served(name: &str, waker: Arc<dyn ctk_runtime::platform::LoopWaker>, wait_until: fn(&dyn Fn() -> u64, u64)) -> (bool, Value) {
    let (dir, launch) = plan_launch(name);
    std::fs::write(dir.join("plan.json"), format!(r#"{{"schema":"capy-brush-bench-plan/0","name":"unit","document":{BLANK},"runs":[{{"run":"r","brush_id":2,"gesture":"long-sweep","duration_ms":400}}]}}"#)).unwrap();
    let (sender, inbox) = crate::owner::owner_channel(waker);
    let serving = std::thread::spawn(move || {
        let mut owner = FakeOwner::new();
        loop {
            match inbox.recv_timeout(std::time::Duration::from_secs(60)).expect("the bench asks the app to close") {
                OwnerMsg::BenchQuit => return dir,
                msg => owner.handle(msg, 0),
            }
        }
    });
    let started = std::time::Instant::now();
    let clock = move || 1_000_000_000 + started.elapsed().as_nanos() as u64;
    let Ok((runner, results)) = native::prepare(&launch, &test_host(), "dev-perf") else { panic!("the plan was refused") };
    let valid = native::drive(&sender, &clock, wait_until, runner, results);
    sender.send(OwnerMsg::BenchQuit);
    let dir = serving.join().unwrap();
    let meta: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("out/meta.json")).unwrap()).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    (valid, meta)
}

#[test]
fn a_send_is_stamped_when_it_is_enqueued_not_when_the_owner_wake_returns() {
    struct SlowWake;
    impl ctk_runtime::platform::LoopWaker for SlowWake {
        fn wake(&self) {
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        fn wait_until(&self, _: Option<u64>) {}
    }
    let (valid, meta) = drive_served("enqueue", Arc::new(SlowWake), native::sleep_until);
    assert!(valid, "{}", meta["runs"][0]);
}

#[test]
fn the_replay_waits_for_each_step_through_the_host_wait() {
    thread_local! {
        static WAITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    fn counted(clock: &dyn Fn() -> u64, deadline_ns: u64) {
        WAITS.with(|waits| waits.set(waits.get() + 1));
        native::sleep_until(clock, deadline_ns);
    }
    struct Idle;
    impl ctk_runtime::platform::LoopWaker for Idle {
        fn wake(&self) {}
        fn wait_until(&self, _: Option<u64>) {}
    }
    let (valid, meta) = drive_served("host-wait", Arc::new(Idle), counted);
    assert!(valid, "{}", meta["runs"][0]);
    assert!(WAITS.with(std::cell::Cell::get) > 0);
}

#[test]
fn a_release_the_normalizer_empties_fails_instead_of_waiting_for_its_send() {
    let mut runner = BenchRunner::new(plan(BLANK, r#"{"run":"r","brush_id":2,"gesture":"flicks"}"#), None, test_host(), "unit-1".into());
    let unusable = Gesture::lines(&[([0.0, f32::NAN], [1.0, f32::NAN])], 50, 0);
    let mut paced = Paced::new(&unusable, &Placement { visible: [0.0, 0.0, 100.0, 100.0], path: [0.0, 0.0, 100.0, 100.0], inset: 0.0, clipped: false }, false);
    let Err(super::Failure::Run(kind, detail)) = runner.pace(&mut paced, &mut Vec::new()) else { panic!("an empty release was paced") };
    assert_eq!((kind, &detail["samples"][0]), ("empty_release", &json!(0)));
}

#[test]
fn a_check_timeout_reports_the_facts_its_check_saw() {
    let mut owner = FakeOwner { photo_layers: 2, ..FakeOwner::new() };
    let (output, finished) = drive(&mut owner, plan(r#"{"kind":"photo","w":4000,"h":3000,"path":"photo.jpg"}"#, r#"{"run":"r","brush_id":2,"gesture":"flicks","duration_ms":250}"#), 0);
    assert!(!finished.valid);
    let timeouts = events(&output, "check_timeout");
    assert_eq!(timeouts.len(), 1, "{}", output.events);
    let (waiting, seen) = (&timeouts[0]["detail"]["waiting_for"], &timeouts[0]["detail"]["seen"]);
    assert_eq!((waiting.as_str(), &seen["active_canvas"], &seen["editing_layer"]), (Some("the opened document"), &json!([4000, 3000]), &json!(2)));
    assert_eq!(seen["layer_labels"], json!([[1, "Layer 1"], [2, "Layer 2"]]));
    assert_eq!((seen["launch_decided"].as_bool(), seen["unsettled"].as_array().map(Vec::len)), (Some(true), Some(0)));
}

#[test]
fn the_bench_document_opens_once_the_app_has_decided_its_launch_screen() {
    let mut owner = FakeOwner { launching_queries: 20, ..FakeOwner::new() };
    let (output, finished) = drive(&mut owner, plan(BLANK, r#"{"run":"r","brush_id":2,"gesture":"flicks","duration_ms":250}"#), 0);
    assert!(finished.valid, "{}", output.events);
}

#[test]
fn a_resolved_size_that_differs_from_the_plan_fails_the_run() {
    let mut owner = FakeOwner { max_diameter: 1000.0, ..FakeOwner::new() };
    let (output, finished) = drive(&mut owner, plan(BLANK, r#"{"run":"huge","brush_id":2,"size_px":4096,"gesture":"flicks","duration_ms":500}"#), 0);
    assert!(!finished.valid);
    assert_eq!(events(&output, "size_mismatch")[0]["detail"], json!({ "requested": 4096.0, "resolved": 1000.0 }));
}

#[test]
fn each_repeat_passes_the_pacing_gate_on_its_own_sends() {
    let run = r#"{"run":"r","brush_id":2,"gesture":"block-in","duration_ms":1000,"repeats":3}"#;
    let mut clean = FakeOwner::new();
    assert!(drive(&mut clean, plan(BLANK, run), 0).1.valid);
    let gesture = Gesture::generate(GestureKind::BlockIn, 1000);
    let per_repeat = pacing::batch_ranges(&gesture.strokes.iter().map(Stroke::samples).collect::<Vec<_>>()).len();
    let (second, late) = (clean.batches.len() - 2 * per_repeat + 10, per_repeat / 50 + 1);
    assert!(late * 100 > per_repeat && late * 100 < 3 * per_repeat, "{late} of {per_repeat}");
    let mut owner = FakeOwner::new();
    let (_, finished) = drive_late(&mut owner, plan(BLANK, run), &|send| if (second..second + late).contains(&send) { 3_000_000 } else { 0 });
    assert!(!finished.valid);
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    let late_by_repeat: Vec<_> = meta["runs"][0]["pacing"].as_array().unwrap().iter().map(|repeat| repeat["late"].as_u64().unwrap()).collect();
    assert_eq!(late_by_repeat, [0, late as u64, 0]);
    assert_eq!((meta["runs"][0]["failure"]["kind"].as_str(), meta["runs"][0]["failure"]["detail"]["repeat"].as_u64()), (Some("pacing"), Some(1)));
}

#[test]
fn late_sends_fail_the_pacing_gate_and_content_tools_need_a_photo() {
    let mut owner = FakeOwner::new();
    let (_, finished) = drive(&mut owner, plan(BLANK, r#"{"run":"late","brush_id":2,"gesture":"block-in","duration_ms":500}"#), 3_000_000);
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    assert!(!finished.valid);
    assert_eq!(meta["runs"][0]["failure"]["kind"], "pacing");
    assert!(meta["runs"][0]["pacing"][0]["late"].as_u64().unwrap() > 0);

    let mut owner = FakeOwner::new();
    let (output, finished) = drive(&mut owner, plan(BLANK, r#"{"run":"erase","brush_id":3,"gesture":"flicks","duration_ms":500}"#), 0);
    assert!(!finished.valid);
    assert_eq!(events(&output, "needs_content")[0]["detail"]["tool"], "eraser");
}

#[test]
fn a_working_drawing_has_five_layers_with_multiply_and_seventy_percent_and_paints_on_the_third() {
    let mut owner = FakeOwner::new();
    let runs = r#"{"run":"w","brush_id":2,"gesture":"flicks","duration_ms":500},{"run":"e","brush_id":3,"gesture":"flicks","duration_ms":500}"#;
    let (output, finished) = drive(&mut owner, plan(r#"{"kind":"working","w":4000,"h":3000,"path":"photo.jpg"}"#, runs), 0);
    assert!(finished.valid, "{}", output.events);
    let ids: Vec<u64> = owner.layers.iter().map(|layer| layer.id).collect();
    assert_eq!(ids.len(), 5);
    assert_eq!(owner.layers[3].blend, layer_core::LayerBlend::Multiply.code());
    assert!((owner.layers[4].opacity - 0.7).abs() < 1e-6);
    assert!(owner.layers[1..].iter().all(|layer| layer.paint_revision > 0));
    assert_eq!(owner.editing, Some(ids[2]));
    let tested: Vec<_> = events(&output, "target_layer").iter().map(|event| (event["detail"]["tool"].clone(), event["detail"]["layer"].clone())).collect();
    assert_eq!(tested, [(json!("pencil"), json!(ids[2])), (json!("eraser"), json!(ids[2]))], "every tool works on the prepared third layer");
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    assert_eq!((meta["runs"][0]["layer"].as_u64(), meta["runs"][1]["layer"].as_u64()), (Some(ids[2]), Some(ids[2])));
}

#[test]
fn each_run_starts_from_stock_brushes_and_the_drawing_before_its_setup() {
    let mut owner = FakeOwner::new();
    let reconstruct = DefaultBrushPreset::LiquifyReconstruct as u32;
    let runs = format!(r#"{{"run":"big","brush_id":2,"size_px":300,"gesture":"flicks","duration_ms":250}},{{"run":"stock","brush_id":2,"gesture":"flicks","duration_ms":250}},{{"run":"rebuild","brush_id":{reconstruct},"gesture":"flicks","duration_ms":250}},{{"run":"after","brush_id":2,"gesture":"flicks","duration_ms":250}}"#);
    let (output, finished) = drive(&mut owner, plan(BLANK, &runs), 0);
    assert!(finished.valid, "{}", output.events);
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    let sizes: Vec<_> = meta["runs"].as_array().unwrap().iter().map(|run| run["resolved_size_px"].as_f64().unwrap()).collect();
    assert_eq!(sizes[..2], [300.0, stock_size(2) as f64], "a stock run is not left at the last run's size");
    assert!(owner.history.is_empty(), "the reconstruct setup push was undone with the run");
    assert!(events(&output, "rebuild").is_empty(), "{}", output.events);
}

#[test]
fn a_rebuilt_document_unwinds_only_its_own_setup_and_keeps_the_fixture() {
    let mut owner = FakeOwner { ignored_undo: Some(2), ..FakeOwner::new() };
    let reconstruct = DefaultBrushPreset::LiquifyReconstruct as u32;
    let run = format!(r#"{{"run":"r","brush_id":{reconstruct},"gesture":"long-sweep","duration_ms":250,"repeats":2}}"#);
    let (output, finished) = drive(&mut owner, plan(r#"{"kind":"working","w":4000,"h":3000,"path":"photo.jpg"}"#, &run), 0);
    assert_eq!(events(&output, "rebuild").len(), 1, "only the ignored undo rebuilt the document: {}", output.events);
    assert!(finished.valid, "{}", output.events);
    assert!(owner.layers[1..].iter().all(|layer| layer.paint_revision > 0), "no fixture stroke was undone");
}

#[test]
fn an_undo_that_restores_the_checkpoint_but_not_the_pixels_rebuilds_the_document() {
    let mut owner = FakeOwner { stale_content_undo: Some(2), ..FakeOwner::new() };
    let (output, _) = drive(&mut owner, plan(BLANK, r#"{"run":"r","brush_id":2,"gesture":"long-sweep","duration_ms":250,"repeats":2}"#), 0);
    let rebuilds = events(&output, "rebuild");
    assert_eq!(rebuilds.len(), 1, "{}", output.events);
    let detail = &rebuilds[0]["detail"];
    assert_eq!((&detail["expected"]["checkpoint"], &detail["expected"]["layer"]), (&detail["found"]["checkpoint"], &detail["found"]["layer"]));
    assert_ne!(detail["expected"]["content"], detail["found"]["content"]);
}

#[test]
fn clone_and_heal_runs_set_their_source_again_before_every_repeat() {
    for brush in [DefaultBrushPreset::HealingBrush, DefaultBrushPreset::CloneStamp] {
        let mut owner = FakeOwner::new();
        let run = format!(r#"{{"run":"r","brush_id":{},"gesture":"flicks","duration_ms":250,"repeats":3}}"#, brush as u32);
        let (output, finished) = drive(&mut owner, plan(r#"{"kind":"photo","w":4000,"h":3000,"path":"photo.jpg"}"#, &run), 0);
        assert!(finished.valid, "{}", output.events);
        assert_eq!(owner.source_arms, 4, "{brush:?}: one source for the prime and one before each repeat");
        assert!(owner.history.is_empty());
    }
}

#[test]
fn a_contact_refused_at_its_down_fails_the_run_and_its_end_names_the_refusal() {
    let run = r#"{"run":"r","brush_id":2,"gesture":"hatching","duration_ms":1000}"#;
    let mut clean = FakeOwner::new();
    let (output, finished) = drive(&mut clean, plan(BLANK, run), 0);
    assert!(finished.valid, "{}", output.events);
    let ends = events(&output, "contact_end");
    assert!(ends.iter().all(|end| end["detail"]["admission"] == json!("admitted") && end["detail"]["refusal"].is_null()));
    let refused = ends[1]["detail"]["contact"].as_u64().unwrap();
    let mut owner = FakeOwner { refuse_contact: Some(refused), ..FakeOwner::new() };
    let (output, finished) = drive(&mut owner, plan(BLANK, run), 0);
    assert!(!finished.valid);
    let ends = events(&output, "contact_end");
    assert_eq!((ends[1]["detail"]["admission"].as_str(), ends[1]["detail"]["refusal"].as_str()), (Some("refused"), Some("LockedLayer")));
    assert_eq!(ends[0]["detail"]["admission"].as_str(), Some("unknown"), "eligible, but its stroke cannot be matched once another contact is refused");
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    assert_eq!(meta["runs"][0]["failure"], json!({ "kind": "stroke_refused", "detail": { "contact": refused, "refusal": "LockedLayer" } }));
}

#[test]
fn a_contact_without_a_down_record_leaves_later_refusals_on_their_own_contacts() {
    let run = r#"{"run":"r","brush_id":2,"gesture":"hatching","duration_ms":3000}"#;
    let (output, _) = drive(&mut FakeOwner::new(), plan(BLANK, run), 0);
    let contacts: Vec<u64> = events(&output, "contact_end").iter().map(|end| end["detail"]["contact"].as_u64().unwrap()).collect();
    let mut owner = FakeOwner { unrecorded_contact: Some(contacts[0]), refuse_contact: Some(contacts[2]), ..FakeOwner::new() };
    let (output, finished) = drive(&mut owner, plan(BLANK, run), 0);
    let refusals: Vec<_> = events(&output, "contact_end").iter().map(|end| (end["detail"]["admission"].clone(), end["detail"]["refusal"].clone())).take(3).collect();
    assert_eq!(refusals, [(json!("unknown"), Value::Null), (json!("unknown"), Value::Null), (json!("refused"), json!("LockedLayer"))]);
    let meta: Value = serde_json::from_str(&finished.meta).unwrap();
    assert_eq!(meta["runs"][0]["failure"], json!({ "kind": "no_down", "detail": { "contact": contacts[0] } }));
}

#[test]
fn input_accounting_names_every_kind_of_mismatch() {
    let before = Counts { input_events: 10, committed_strokes: 2, memory_refusals: 0, downs: 0 };
    let facts = |inputs, committed, refusal: Option<&str>, memory| BenchFacts {
        input_events: inputs, committed_strokes: committed, stroke_refusal: refusal.map(str::to_owned), memory_refusals: memory, ..BenchFacts::default()
    };
    assert_eq!(account(before, &facts(30, 4, None, 0), 20, 2), Ok(()));
    assert_eq!(account(before, &facts(29, 4, None, 0), 20, 2).unwrap_err().0, "input_mismatch");
    assert_eq!(account(before, &facts(30, 3, None, 0), 20, 2).unwrap_err().1["committed_strokes"], 1);
    assert_eq!(account(before, &facts(30, 4, Some("NoCloneSource"), 0), 20, 2), Ok(()), "the current eligibility is no contact's refusal");
    assert_eq!(account(before, &facts(30, 4, None, 1), 20, 2).unwrap_err().0, "allocation_refusal");
}
