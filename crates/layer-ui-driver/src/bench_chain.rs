pub use crate::protocol::AppLauncher;
use crate::protocol::wait_owner_quiet;
use crate::remote_input::RemoteInput;
use crate::timing::{
    StageFrameTiming, encode_stage_frames, encode_window_frames, percentile,
    summarize_window_range,
};
use layer_linux_common::clock::monotonic_ns;
use layer_canvas_host::timing::Stats;
use layer_ui::{CommandId, Panel, UiAction};
use layer_ui_app::TargetQuery;
use ctk_runtime::state::WindowFrameSample;
use layer_ui_owner::app::GpuApp;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

enum Stop {
    Skip(String),
    Fail(String),
}
type Outcome<T = ()> = Result<T, Stop>;

fn skip<T>(reason: impl Into<String>) -> Outcome<T> {
    Err(Stop::Skip(reason.into()))
}

fn fail<T>(reason: impl Into<String>) -> Outcome<T> {
    Err(Stop::Fail(reason.into()))
}

fn alias(name: &str) -> &str {
    match name {
        "transform" => "scale_rotate",
        "apply" => "apply_transform",
        "magic_wand" => "auto_select",
        other => other,
    }
}

const UI_CHANGE_MS: u64 = 50;
const TIER_PERIOD_MS: f64 = 1000.0 / 120.0;

fn within_two_periods(gap_ms: f64) -> bool {
    (gap_ms / TIER_PERIOD_MS).round() <= 2.0
}
const UI_CHANGE_COLORS: [[f32; 4]; 2] = [[0.08, 0.08, 0.1, 1.0], [0.1, 0.06, 0.06, 1.0]];

fn ui_change(kind: &str, change: u64) -> Option<UiAction> {
    match kind {
        "color" => Some(UiAction::SetColor { rgba: UI_CHANGE_COLORS[change as usize % 2] }),
        "theme" => Some(UiAction::SetTheme { theme: Some([layer_ui::Theme::Light, layer_ui::Theme::Dark][change as usize % 2]) }),
        _ => None,
    }
}

fn ui_change_reset(kind: &str) -> UiAction {
    match kind {
        "theme" => UiAction::SetTheme { theme: None },
        _ => UiAction::SetColor { rgba: UI_CHANGE_COLORS[0] },
    }
}

struct UiChange {
    kind: String,
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: std::thread::JoinHandle<u64>,
}

impl UiChange {
    fn start(app: &GpuApp, step: &Value) -> Outcome<Option<Self>> {
        let Some(kind) = step["ui_change"].as_str() else { return Ok(None) };
        if ui_change(kind, 0).is_none() {
            return skip(format!("unknown UI change {kind}"));
        }
        let owner = app.owner.clone();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let changing = kind.to_owned();
        let thread = std::thread::spawn(move || {
            let mut changes = 0u64;
            while !stopped.load(std::sync::atomic::Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(UI_CHANGE_MS));
                changes += 1;
                let (tx, rx) = std::sync::mpsc::channel();
                if let Some(action) = ui_change(&changing, changes) {
                    owner.send(layer_ui_owner::owner_state::OwnerMsg::Dispatch(action, tx));
                    let _ = rx.recv();
                }
            }
            changes
        });
        Ok(Some(Self { kind: kind.to_owned(), stop, thread }))
    }

    fn finish(self, app: &GpuApp) -> Outcome<u64> {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let changes = self.thread.join().map_err(|_| Stop::Fail("the UI change thread panicked".into()))?;
        app.dispatch(ui_change_reset(&self.kind)).map_err(Stop::Fail)?;
        Ok(changes)
    }
}

fn guarantee_size(pixels: u64) -> f64 {
    if pixels < 20_000_000 {
        1024.0
    } else if pixels < 40_000_000 {
        1536.0
    } else {
        2048.0
    }
}

fn stroke_point(zigzag: bool, progress: f64, duration_ms: f64) -> [f64; 2] {
    let t = progress * duration_ms / 1000.0;
    if zigzag {
        [
            0.5 + 0.3 * (1.0 - 4.0 * (t % 1.0 - 0.5).abs()),
            0.5 + 0.2 * (2.0 * progress - 1.0),
        ]
    } else {
        [
            0.5 + 0.3 * (2.0 * std::f64::consts::PI * t).cos(),
            0.5 + 0.2 * (2.0 * std::f64::consts::PI * t).sin(),
        ]
    }
}

fn stroke_pressure(progress: f64, duration_ms: f64) -> f64 {
    0.625 - 0.375 * (2.0 * std::f64::consts::PI * progress * duration_ms / 1000.0).cos()
}

fn gesture_points(kind: &str, area: [f64; 4], wave: f64, flick: f64) -> [[f64; 2]; 2] {
    let radius = 0.12 * area[2].min(area[3]);
    let center = [
        area[0] + area[2] * (0.5 + if kind == "pan" { 0.3 * wave } else { 0.0 }),
        area[1] + area[3] * 0.5,
    ];
    let spread =
        radius * if kind == "pinch" { 1.0 + 1.5 * wave } else { 1.0 } * (1.0 + 0.6 * flick);
    let angle = if kind == "rotate" {
        std::f64::consts::PI / 3.0 * wave
    } else {
        0.0
    };
    [-1.0, 1.0].map(|d| {
        [
            center[0] + d * spread * angle.cos(),
            center[1] + d * spread * angle.sin(),
        ]
    })
}

fn samples(duration_ms: f64, event_ms: f64, count: usize) -> usize {
    ((duration_ms / event_ms / count as f64).round() as usize).max(1)
}

struct Opened {
    paint: Option<u64>,
    photo: Option<u64>,
}

struct Bench {
    app_id: String,
    launch_app: AppLauncher,
    chain: Value,
    files: HashMap<String, PathBuf>,
    input: RemoteInput,
    event_ms: f64,
    app: Option<GpuApp>,
    record: Value,
    refresh_hz: f64,
    scale: Option<f64>,
    canvas: Option<[u32; 2]>,
    startup_camera: Option<Value>,
    startup_work_area: Option<[f64; 4]>,
    start_workspace: Option<String>,
    documents: HashMap<String, Opened>,
    active_doc: Option<String>,
    shown: Option<u64>,
    renderers: Vec<Arc<Mutex<Stats>>>,
    archived_window_frames: Vec<WindowFrameSample>,
}

impl Bench {
    fn app(&self) -> Outcome<&GpuApp> {
        match &self.app {
            Some(app) if app.is_open() => Ok(app),
            _ => fail("The app has no open window"),
        }
    }

    fn extra(&mut self) -> &mut serde_json::Map<String, Value> {
        self.record["extra"].as_object_mut().unwrap()
    }

    fn record_view_state(&mut self) {
        let Ok(app) = self.app() else { return };
        let Ok(q) = app.query_owner() else { return };
        let camera_json = json!({
            "zoom": q.camera_json["zoom"],
            "translation": q.camera_json["translation"],
            "rotation": q.camera_json["rotation"],
            "viewport": q.camera_json["viewport"],
            "work_area": q.camera_json["work_area"],
        });
        let work_area = q.work_area_logical;
        self.extra().insert("camera".into(), camera_json);
        self.extra().insert("work_area".into(), json!(work_area));
    }

    fn motion_ms(&self, step: &Value) -> f64 {
        step["duration_ms"].as_f64().unwrap_or_else(|| {
            step["frames"]
                .as_f64()
                .or(self.chain["motion_frames"].as_f64())
                .unwrap_or(150.0)
                * 1000.0
                / self.refresh_hz
        })
    }

    fn collect_renderer(&mut self) {
        let Ok(app) = self.app() else { return };
        let Ok(query) = app.query_owner() else { return };
        if !self
            .renderers
            .iter()
            .any(|known| Arc::ptr_eq(known, &query.stats))
        {
            self.renderers.push(query.stats);
        }
    }

    fn wait_until(
        &mut self,
        timeout_ms: u64,
        mut ready: impl FnMut(&Self, &layer_ui_owner::owner_state::OwnerQuery) -> Outcome<bool>,
    ) -> Outcome<Option<u64>> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let stable = (3e9 / self.refresh_hz) as u64;
        let mut since = None;
        self.shown = None;
        loop {
            let query = self.app()?.query_owner().map_err(Stop::Fail)?;
            if !self
                .renderers
                .iter()
                .any(|known| Arc::ptr_eq(known, &query.stats))
            {
                self.renderers.push(query.stats.clone());
            }
            if let Some(error) = &query.host_error {
                return fail(error.clone());
            }
            let met = ready(self, &query)?;
            let at = monotonic_ns();
            if met && self.shown.is_none() {
                self.shown = Some(at);
            }
            let quiet = query.frames_rendered > 0
                && query.startup_complete
                && query.paint_ready
                && query.frames_idle
                && query.workspace_ready
                && !query.workspace_busy
                && !query.pending_document_edits;
            if met && quiet {
                let idle = *since.get_or_insert(at);
                if at.saturating_sub(idle) >= stable {
                    return Ok(Some(idle));
                }
            } else {
                since = None;
            }
            if Instant::now() > deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait(
        &mut self,
        label: &str,
        timeout_ms: u64,
        ready: impl FnMut(&Self, &layer_ui_owner::owner_state::OwnerQuery) -> Outcome<bool>,
    ) -> Outcome<u64> {
        match self.wait_until(timeout_ms, ready)? {
            Some(settled) => Ok(settled),
            None => fail(format!(
                "Timed out waiting for {label}{}",
                if self.shown.is_some() {
                    " (shown, not settled)"
                } else {
                    ""
                }
            )),
        }
    }

    fn settle(&mut self, label: &str) -> Outcome<u64> {
        let settled = self.wait(label, 60_000, |_, _| Ok(true));
        self.shown = None;
        settled
    }

    fn latency(&mut self, name: &str, input: u64, settled: u64, surface: &str) {
        let ready = self.shown.take().unwrap_or(settled);
        self.record["latency"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": name,
                "input_ns": input,
                "ready_ns": ready,
                "settled_ns": settled,
                "surface": surface,
            }));
    }

    fn dispatch(&self, action: Value) -> Outcome {
        let parsed: UiAction = serde_json::from_value(action.clone())
            .map_err(|_| Stop::Skip(format!("this build has no {action} action")))?;
        self.app()?.dispatch(parsed).map_err(Stop::Fail)
    }

    fn command(&self, name: &str) -> Outcome {
        let id = alias(name);
        let Ok(command) = serde_json::from_value::<CommandId>(json!(id)) else {
            return skip(format!("command {id} is not in this build"));
        };
        self.app()?
            .dispatch(UiAction::Invoke { command })
            .map_err(Stop::Fail)
    }

    fn area(&self) -> Outcome<[f64; 4]> {
        let query = self.app()?.query_owner().map_err(Stop::Fail)?;
        let area = query.work_area_logical;
        if area[2] < 64.0 || area[3] < 64.0 {
            return fail(format!(
                "The canvas work area is {} x {}",
                area[2], area[3]
            ));
        }
        Ok(area)
    }

    fn perform(&mut self, events: Vec<Value>) -> Vec<u64> {
        let step_index = self.input.perform(Value::Array(events));
        self.input.trace_timestamps_ns(step_index)
    }

    fn tap(&mut self, point: [f64; 2], pen: bool) -> u64 {
        let events = if pen {
            vec![
                json!({ "pen": "down", "point": point, "pressure": 1.0 }),
                json!({ "wait_ms": 30 }),
                json!({ "pen": "up" }),
                json!({ "pen": "leave" }),
            ]
        } else {
            vec![
                json!({ "touch": "down", "point": point }),
                json!({ "wait_ms": 30 }),
                json!({ "touch": "up" }),
            ]
        };
        let before = monotonic_ns();
        self.perform(events)
            .first()
            .copied()
            .unwrap_or(before)
    }

    fn contacts(
        &mut self,
        pen: bool,
        duration_ms: f64,
        count: usize,
        pressure: impl Fn(f64) -> f64,
        point: impl Fn(f64) -> [f64; 2],
    ) -> Vec<[u64; 2]> {
        let sample_count = samples(duration_ms, self.event_ms, count);
        let tilt = self.record["extra"]["tilt"].clone();
        let mut windows = Vec::new();
        for contact in 0..count {
            let mut events = Vec::new();
            for sample in 0..=sample_count {
                let progress =
                    (contact as f64 + sample as f64 / sample_count as f64) / count as f64;
                let at = point(progress);
                let phase = if sample == 0 { "down" } else { "move" };
                events.push(if pen {
                    let mut event = json!({ "pen": phase, "point": at, "pressure": pressure(progress) });
                    if !tilt.is_null() {
                        event["tilt"] = tilt.clone();
                    }
                    event
                } else {
                    json!({ "touch": phase, "point": at })
                });
            }
            events.push(if pen {
                json!({ "pen": "up" })
            } else {
                json!({ "touch": "up" })
            });
            if pen {
                events.push(json!({ "pen": "leave" }));
            }
            let times = self.perform(events);
            let up = times
                .get(sample_count + 1)
                .or(times.last())
                .copied()
                .unwrap_or_else(monotonic_ns);
            self.extra()
                .entry("samples_ns")
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .unwrap()
                .extend(times.iter().take(sample_count + 1).map(|t| json!(t)));
            windows.push([times.first().copied().unwrap_or(up), up]);
        }
        windows
    }

    fn motion(&mut self, window: [u64; 2]) {
        self.record["motion"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "begin_ns": window[0], "end_ns": window[1] }));
    }

    fn select_layer(&mut self, label: Option<&str>) -> Outcome {
        let opened = self
            .active_doc
            .as_ref()
            .and_then(|name| self.documents.get(name));
        let id = match label {
            None => match opened.and_then(|o| o.paint) {
                Some(id) => Some(id),
                None => return Ok(()),
            },
            Some("Photo") => opened.and_then(|o| o.photo),
            Some(_) => None,
        };
        let id = match (id, label) {
            (Some(id), _) => id,
            (None, Some(label)) => {
                let query = self.app()?.query_owner().map_err(Stop::Fail)?;
                match query.layer_labels.iter().find(|(_, l)| l == label) {
                    Some((id, _)) => *id,
                    None => return skip(format!("no layer labelled {label}")),
                }
            }
            (None, None) => return Ok(()),
        };
        self.dispatch(json!({ "type": "select_layer", "id": id }))
    }

    fn launch(&mut self) -> Outcome {
        let input = monotonic_ns();
        let app = (self.launch_app)(&self.app_id, [1200, 900]).map_err(Stop::Fail)?;
        app.wait_configured(Duration::from_secs(30))
            .map_err(Stop::Fail)?;
        self.app = Some(app);
        let ready = self.wait("a ready brush", 120_000, |_, q| {
            Ok(q.startup_complete && q.paint_ready && q.frames_rendered > 0)
        })?;
        self.latency("launch", input, ready, "canvas");

        self.app()?.maximize();
        let max_deadline = Instant::now() + Duration::from_secs(10);
        while !self.app()?.layout().maximized && Instant::now() < max_deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.settle("the maximized window")?;

        let layout = self.app()?.layout();
        self.scale = Some(layout.scale);
        self.refresh_hz = if layout.refresh_hz >= 30.0 {
            layout.refresh_hz
        } else {
            60.0
        };
        if let Ok(q) = self.app()?.query_owner() {
            self.start_workspace = q.workspace_id.clone();
            self.startup_camera = Some(json!({
                "zoom": q.camera_json["zoom"],
                "translation": q.camera_json["translation"],
                "rotation": q.camera_json["rotation"],
                "viewport": q.camera_json["viewport"],
                "work_area": q.camera_json["work_area"],
            }));
            self.startup_work_area = Some(q.work_area_logical);
        }
        let start = self.start_workspace.clone();
        self.extra()
            .extend([("workspace".into(), json!(start)), ("tabs".into(), json!(1))]);
        Ok(())
    }

    fn open(&mut self, name: &str) -> Outcome {
        self.record["input"] = json!("dispatch");
        let Some(file) = self.files.get(name).cloned() else {
            return skip("fixture not provided");
        };
        let input = monotonic_ns();
        let pixels = self.app()?.open_photo(file).map_err(Stop::Fail)?;
        let ready = self.wait(&format!("{name} to open"), 120_000, |_, q| {
            Ok(q.startup_complete && q.paint_ready && q.frames_rendered > 0)
        })?;
        self.latency("open", input, ready, "canvas");

        let query = self.app()?.query_owner().map_err(Stop::Fail)?;
        let photo = if self.chain["documents"][name]["kind"] == "photo" {
            query.editing_layer
        } else {
            None
        };
        if photo.is_some() {
            self.command("add_layer")?;
            self.settle("the paint layer")?;
        }
        let paint = self.app()?.query_owner().map_err(Stop::Fail)?.editing_layer;
        self.documents.insert(name.into(), Opened { paint, photo });
        self.active_doc = Some(name.into());
        self.canvas = self.canvas.or(Some(pixels));
        self.extra().insert("canvas".into(), json!(pixels));
        Ok(())
    }

    fn stroke(&mut self, step: &Value) -> Outcome {
        let preset = step["preset"].as_u64().unwrap_or_default() as u32;
        self.select_layer(step["layer"].as_str())?;
        self.dispatch(json!({ "type": "select_brush", "id": preset }))?;
        let query = self.app()?.query_owner().map_err(Stop::Fail)?;
        if query.active_brush_preset != preset {
            return skip(format!("brush preset {preset} is not in this build"));
        }
        self.settle(&format!("brush {preset}"))?;
        let query = self.app()?.query_owner().map_err(Stop::Fail)?;
        let tool = query.brush_tool.clone();
        if matches!(tool.as_str(), "clone" | "heal" | "spot_heal") {
            self.command("use_reference_below")?;
        }
        let active_pixels = query
            .active_canvas
            .map(|[w, h]| w as u64 * h as u64)
            .ok_or_else(|| Stop::Fail("No active canvas".into()))?;
        let size = match &step["size"] {
            Value::String(text) if text == "guarantee" => guarantee_size(active_pixels),
            value => value.as_f64().unwrap_or(100.0),
        };
        self.dispatch(json!({ "type": "set_brush_size", "value": size }))?;
        match &step["zoom"] {
            Value::String(text) if text == "fit" => self.command("fit_canvas")?,
            Value::Number(zoom) => self.dispatch(json!({ "type": "set_zoom", "zoom": zoom }))?,
            _ => {}
        }
        self.settle("brush ready")?;
        let query = self.app()?.query_owner().map_err(Stop::Fail)?;
        self.extra().extend([
            ("size".into(), json!(query.active_brush_diameter)),
            ("zoom".into(), json!(query.camera_zoom)),
            ("tool".into(), json!(tool)),
        ]);
        let a = self.area()?;
        let at = |fx: f64, fy: f64| [a[0] + a[2] * fx, a[1] + a[3] * fy];
        if matches!(tool.as_str(), "clone" | "heal") {
            self.command("clone_source_arm")?;
            self.tap(at(0.25, 0.5), true);
            self.wait("clone source", 30_000, |bench, _| {
                Ok(!bench.app()?.shared.model.snapshot.load().as_deref().is_some_and(|s| {
                    s.commands.iter().any(|c| c.id == CommandId::CloneSourceArm && c.selected)
                }))
            })?;
        }
        let primed = self.app()?.query_owner().map_err(Stop::Fail)?.document_revision;
        let travel = if tool == "liquify" { 0.025 } else { 0.0 };
        self.contacts(true, 100.0, 1, |_| 1.0, |p| at(0.5 + travel * p, 0.5));
        self.wait("priming dab", 30_000, |_, q| {
            Ok(q.document_revision > primed)
        })?;
        self.extra().remove("samples_ns");

        let ui_presents_before = self.app()?.ui_presents();
        let duration = self.motion_ms(step);
        let zigzag = step["path"] == "zigzag";
        let count = step["contacts"].as_u64().unwrap_or(1).max(1) as usize;
        if !step["tilt"].is_null() {
            self.extra().insert("tilt".into(), step["tilt"].clone());
        }
        let ui_change = UiChange::start(self.app()?, step)?;
        let windows = self.contacts(
            true,
            duration,
            count,
            |p| stroke_pressure(p, duration),
            |p| {
                let [x, y] = stroke_point(zigzag, p, duration);
                at(x, y)
            },
        );
        let ui_presents_after = self.app()?.ui_presents();
        if let Some(change) = ui_change {
            let changes = change.finish(self.app()?)?;
            self.extra().insert("ui_changes".into(), json!(changes));
        }
        self.extra().insert(
            "ui_presents_during_stroke".into(),
            json!(ui_presents_after.saturating_sub(ui_presents_before)),
        );
        let settled = self.wait_until(
            step["catch_up_cap_ms"].as_u64().unwrap_or(3000),
            |_, _| Ok(true),
        )?;
        self.shown = None;
        self.record["settled_ns"] = json!(settled);
        if settled.is_none() {
            self.extra().insert("catch_up_capped".into(), json!(true));
        }
        self.settle("stroke catch-up")?;
        for window in windows {
            self.motion(window);
            self.record["contacts"]
                .as_array_mut()
                .unwrap()
                .push(json!({ "down_ns": window[0], "up_ns": window[1] }));
        }
        Ok(())
    }

    fn gesture(&mut self, step: &Value) -> Outcome {
        let kind = step["gesture"].as_str().unwrap_or_default().to_owned();
        if !matches!(kind.as_str(), "pan" | "pinch" | "rotate") {
            return skip(format!("unknown gesture {kind}"));
        }
        let quick = step["release"] == "quick";
        let a = self.area()?;
        let before = self.app()?.query_owner().map_err(Stop::Fail)?.camera_revision;
        let ui_presents_before = self.app()?.ui_presents();
        let duration = self.motion_ms(step);
        let frames = samples(duration, 2.0 * self.event_ms, 1);
        let flick = if quick {
            samples(100.0, 2.0 * self.event_ms, 1)
        } else {
            0
        };
        let at = |i: usize| {
            let s = (i as f64 / frames as f64).min(1.0);
            let f = if flick == 0 {
                0.0
            } else {
                (i as f64 - frames as f64).clamp(0.0, flick as f64) / flick as f64
            };
            gesture_points(&kind, a, (std::f64::consts::PI * s).sin(), f)
        };
        let first = at(0);
        let mut events = vec![
            json!({ "touch": "down", "slot": 0, "point": first[0] }),
            json!({ "touch": "down", "slot": 1, "point": first[1] }),
        ];
        for i in 1..=frames + flick {
            let points = at(i);
            events.extend((0..2).map(|slot| {
                json!({ "touch": "move", "slot": slot, "point": points[slot] })
            }));
        }
        events.extend([
            json!({ "touch": "up", "slot": 1 }),
            json!({ "touch": "up", "slot": 0 }),
        ]);
        let times = self.perform(events);
        let ui_presents_after = self.app()?.ui_presents();
        self.extra().insert(
            "ui_presents_during_gesture".into(),
            json!(ui_presents_after.saturating_sub(ui_presents_before)),
        );
        self.motion([
            times.first().copied().unwrap_or_else(monotonic_ns),
            times.last().copied().unwrap_or_else(monotonic_ns),
        ]);
        if quick {
            let deadline = Instant::now() + Duration::from_secs(30);
            let mut previous: Option<Value> = None;
            loop {
                let query = self.app()?.query_owner().map_err(Stop::Fail)?;
                if previous.as_ref() == Some(&query.camera_json)
                    && query.frames_idle
                    && !query.pending_document_edits
                {
                    break;
                }
                if Instant::now() > deadline {
                    return fail("The camera did not stop");
                }
                previous = Some(query.camera_json);
                std::thread::sleep(Duration::from_millis(4));
            }
            self.record["settled_ns"] = json!(monotonic_ns());
        }
        self.settle("gesture to settle")?;
        if self
            .app()?
            .query_owner()
            .map_err(Stop::Fail)?
            .camera_revision
            == before
        {
            return fail(format!("The {kind} gesture did not move the camera"));
        }
        Ok(())
    }

    fn touch_drag(&mut self, duration: f64, point: impl Fn(f64) -> [f64; 2]) {
        let window = self.contacts(false, duration, 1, |_| 1.0, point)[0];
        self.motion(window);
        self.record["contacts"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "down_ns": window[0], "up_ns": window[1] }));
    }

    fn drag(&mut self, step: &Value) -> Outcome {
        let target = step["target"].as_str().unwrap_or_default().to_owned();
        let duration = self.motion_ms(step);
        if target == "canvas" || target.starts_with("object:") {
            return skip(format!("L1b skips canvas drag target {target}"));
        }
        self.record["surface"] = json!("window");
        match target.as_str() {
            "slider:size" => self.slider_drag(duration),
            "list:brushes" => self.fling(duration),
            "grip:layers" => self.panel_drag(duration),
            "edge:right-column" => self.edge_drag(duration),
            "drawer:layers" => self.drawer_pull(duration),
            _ => skip(format!("L1b skips drag target {target}")),
        }
    }

    fn show_panel(&self, panel: &str, visible: bool) -> Outcome {
        self.dispatch(json!({
            "type": "customize",
            "action": {
                "type": "set_panel_visible",
                "panel": panel,
                "visible": visible
            }
        }))
    }

    fn slider_drag(&mut self, duration: f64) -> Outcome {
        let Some(slider) = self.app()?.target_rect(TargetQuery::SizeSlider) else {
            return skip("no brush size slider is visible in this workspace");
        };
        let cx = slider[0] as f64 + slider[2] as f64 * 0.5;
        let cy = slider[1] as f64 + slider[3] as f64 * 0.5;
        let vertical = slider[3] > slider[2];
        let span = if vertical {
            (slider[3] as f64 * 0.35).max(32.0)
        } else {
            (slider[2] as f64 * 0.42).min(120.0)
        };
        let before = self
            .app()?
            .query_owner()
            .map_err(Stop::Fail)?
            .active_brush_diameter;
        self.touch_drag(duration, |p| {
            let offset = span * (std::f64::consts::PI * p).sin();
            if vertical {
                [cx, cy - offset]
            } else {
                [cx + offset, cy]
            }
        });
        self.settle("slider release")?;
        let after = self
            .app()?
            .query_owner()
            .map_err(Stop::Fail)?
            .active_brush_diameter;
        self.extra()
            .extend([("size_before".into(), json!(before)), ("size_after".into(), json!(after))]);
        Ok(())
    }

    fn fling(&mut self, duration: f64) -> Outcome {
        let was_visible = self.app()?.target_rect(TargetQuery::BrushesList).is_some();
        if !was_visible {
            self.show_panel("brushes", true)?;
            if let Some(snap) = self.app()?.shared.model.snapshot.load_full().as_ref()
                && let Some(group) = snap.layout.workspace.layout.panel_group(layer_ui::Panel::Brushes)
                && snap.layout.workspace.layout.active_panel(layer_ui::Panel::Brushes)
                    != Some(layer_ui::Panel::Brushes)
            {
                let _ = self.dispatch(json!({
                    "type": "select_panel_tab",
                    "group": group,
                    "panel": "brushes"
                }));
            }
            self.settle("brushes panel")?;
        }
        let result = (|| {
            let Some(list) = self.app()?.target_rect(TargetQuery::BrushesList) else {
                return skip("the brushes panel does not scroll in this layout");
            };
            let x = list[0] as f64 + list[2] as f64 * 0.5;
            let top = list[1] as f64;
            let height = list[3] as f64;
            let begin = monotonic_ns();
            let started = Instant::now();
            let w0 = self.contacts(false, 120.0, 1, |_| 1.0, |p| {
                [x, top + height * (0.75 - 0.5 * p)]
            })[0];
            let half = (duration / 2.0) as u64;
            let elapsed = started.elapsed().as_millis() as u64;
            if half > elapsed {
                std::thread::sleep(Duration::from_millis(half - elapsed));
            }
            let w1 = self.contacts(false, 120.0, 1, |_| 1.0, |p| {
                [x, top + height * (0.25 + 0.5 * p)]
            })[0];
            let full = duration as u64;
            let elapsed = started.elapsed().as_millis() as u64;
            if full > elapsed {
                std::thread::sleep(Duration::from_millis(full - elapsed));
            }
            self.motion([begin, monotonic_ns()]);
            let contacts = self.record["contacts"].as_array_mut().unwrap();
            contacts.push(json!({ "down_ns": w0[0], "up_ns": w0[1] }));
            contacts.push(json!({ "down_ns": w1[0], "up_ns": w1[1] }));
            Ok(())
        })();
        if !was_visible {
            let _ = self.show_panel("brushes", false);
        }
        result
    }

    fn drawer_pull(&mut self, duration: f64) -> Outcome {
        let (column, group) = {
            let snap_guard = self.app()?.shared.model.snapshot.load_full();
            let Some(snap) = snap_guard.as_ref() else {
                return skip("no workspace snapshot available");
            };
            let Some(group) = snap.layout.workspace.layout.panel_group(layer_ui::Panel::Layers) else {
                return skip("Layers panel is not in any group");
            };
            let Some(column) = snap
                .layout
                .workspace
                .layout
                .column_for_group(group)
                .or_else(|| snap.layout.workspace.layout.collapsed_column_for_group(group))
            else {
                return skip("Layers panel is not in a column");
            };
            (column, group)
        };
        let was_drawers = self
            .app()?
            .shared
            .model
            .snapshot
            .load_full()
            .as_deref()
            .is_some_and(|s| s.layout.workspace.layout.column_stack(column).drawers);
        if !was_drawers {
            self.dispatch(json!({
                "type": "customize",
                "action": { "type": "set_column_drawers", "column": column, "drawers": true }
            }))?;
            self.settle("column drawer mode")?;
        }
        self.dispatch(json!({
            "type": "customize",
            "action": { "type": "toggle_column_drawer", "group": group, "panel": "layers" }
        }))?;
        self.wait("layers drawer open", 5_000, |this, _| {
            Ok(this.app()?.target_rect(TargetQuery::DrawerGrip(Panel::Layers)).is_some())
        })?;
        let result = (|| {
            let Some(grip) = self.app()?.target_rect(TargetQuery::DrawerGrip(Panel::Layers)) else {
                return skip("no Layers drawer grip visible");
            };
            let start = [
                grip[0] as f64 + grip[2] as f64 * 0.5,
                grip[1] as f64 + grip[3] as f64 * 0.5,
            ];
            let a = self.area()?;
            let center = [a[0] + a[2] * 0.5, a[1] + a[3] * 0.5];
            let lerp = |from: [f64; 2], to: [f64; 2], t: f64| {
                [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t]
            };
            self.touch_drag(duration, |p| {
                if p < 0.5 {
                    lerp(start, center, p / 0.5)
                } else {
                    lerp(center, start, (p - 0.5) / 0.5)
                }
            });
            self.settle("drawer pull settle")?;
            Ok(())
        })();
        if !was_drawers {
            let _ = self.dispatch(json!({
                "type": "customize",
                "action": { "type": "set_column_drawers", "column": column, "drawers": false }
            }));
            let _ = self.settle("restore column mode");
        }
        result
    }

    fn per_frame(&mut self, frames: usize, action: impl Fn(usize) -> Value) -> Outcome<[u64; 2]> {
        let fallback_period_ns = (1_000_000_000.0 / self.refresh_hz.max(30.0)) as u64;
        let begin = monotonic_ns();
        let mut last_slot_ns = 0u64;
        for i in 0..frames {
            let query = self.app()?.query_owner().map_err(Stop::Fail)?;
            let period_ns = query.frame_period_ns.max(fallback_period_ns);
            let now_ns = monotonic_ns();
            let vblank_slot = query.next_presentation_ns.saturating_add(500_000);
            let target_ns = if i == 0 {
                if vblank_slot > now_ns && vblank_slot.saturating_sub(now_ns) <= period_ns * 2 {
                    vblank_slot
                } else {
                    now_ns
                }
            } else {
                let min_next = last_slot_ns.saturating_add(period_ns / 2);
                if vblank_slot >= min_next
                    && vblank_slot.saturating_sub(last_slot_ns) <= period_ns * 2
                {
                    vblank_slot
                } else {
                    last_slot_ns.saturating_add(period_ns)
                }
            };
            let cur_ns = monotonic_ns();
            if target_ns > cur_ns {
                std::thread::sleep(Duration::from_nanos(target_ns - cur_ns));
            }
            last_slot_ns = target_ns;
            self.dispatch(action(i))?;
        }
        let end = monotonic_ns();
        Ok([begin, end])
    }

    fn scrub(&mut self, step: &Value) -> Outcome {
        self.record["input"] = json!("dispatch");
        let frames = step["frames"]
            .as_u64()
            .or(self.chain["motion_frames"].as_u64())
            .unwrap_or(150) as usize;
        if let Some(effect) = step["effect"].as_str() {
            if effect != "curves" {
                return skip(format!("no scrub value is defined for {effect}"));
            }
            self.select_layer(Some("Photo"))?;
            self.dispatch(json!({
                "type": "effect",
                "action": { "op": "insert", "effect": effect }
            }))?;
            self.settle("curves layer")?;
            let Some(layer) = self.app()?.query_owner().map_err(Stop::Fail)?.editing_layer else {
                return fail("Curves did not select its layer");
            };
            self.extra().insert("effect_layer".into(), json!(layer));
            let result = self
                .per_frame(frames, |i| {
                    let y = 0.5
                        + 0.25 * (2.0 * std::f64::consts::PI * i as f64 / frames.max(1) as f64).sin();
                    let phase = if i == 0 {
                        "down"
                    } else if i + 1 == frames {
                        "up"
                    } else {
                        "move"
                    };
                    json!({
                        "type": "effect",
                        "action": {
                            "op": "gesture",
                            "phase": phase,
                            "action": {
                                "op": "set",
                                "layer": layer,
                                "key": "rgb",
                                "value": { "kind": "curve", "value": [[0, 0], [0.5, y], [1, 1]] }
                            }
                        }
                    })
                })
                .and_then(|window| {
                    self.motion(window);
                    self.settle("curves to settle").map(|_| ())
                });
            let _ = self.dispatch(json!({
                "type": "layer",
                "action": { "op": "delete", "id": layer }
            }));
            let _ = self.settle("curves cleanup");
            return result;
        }
        let ramp: Vec<f64> = step["layer_opacity"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        if ramp.len() != 2 {
            return skip("no layer opacity ramp");
        }
        self.select_layer(None)?;
        let window = self.per_frame(frames, |i| {
            let opacity = ramp[0] + (ramp[1] - ramp[0]) * i as f64 / (frames.max(2) - 1) as f64;
            json!({ "type": "set_layer_opacity", "opacity": opacity })
        })?;
        self.motion(window);
        self.settle("opacity to settle")?;
        Ok(())
    }

    fn panel_drag(&mut self, duration: f64) -> Outcome {
        let Some(grip) = self.app()?.target_rect(TargetQuery::Grip(Panel::Layers)) else {
            return skip("the Layers panel has no drag handle in this workspace");
        };
        let start = [
            grip[0] as f64 + grip[2] as f64 * 0.25,
            grip[1] as f64 + grip[3] as f64 * 0.5,
        ];
        let before = self.app()?.query_owner().map_err(Stop::Fail)?.placement_json;
        let a = self.area()?;
        let float = [a[0] + a[2] * 0.5, a[1] + a[3] * 0.5];
        let radius = 0.1 * a[2].min(a[3]);
        let lerp = |from: [f64; 2], to: [f64; 2], t: f64| {
            [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t]
        };
        self.touch_drag(duration, |p| {
            if p < 0.25 {
                lerp(start, float, p / 0.25)
            } else if p < 0.75 {
                let q = 2.0 * std::f64::consts::PI * (p - 0.25) / 0.5;
                [float[0] + radius * q.sin(), float[1] - radius * (1.0 - q.cos())]
            } else {
                lerp(float, start, (p - 0.75) / 0.25)
            }
        });
        self.settle("panel drop")?;
        let after = self.app()?.query_owner().map_err(Stop::Fail)?.placement_json;
        let restored = after == before;
        self.extra().insert("returned_in_place".into(), json!(restored));
        if !restored {
            let _ = self.command("undo_workspace");
            let _ = self.settle("workspace undo");
            return fail("Layers did not return to its starting dock");
        }
        Ok(())
    }

    fn edge_drag(&mut self, duration: f64) -> Outcome {
        let Some(edge) = self.app()?.target_rect(TargetQuery::RightColumnEdge) else {
            return skip("no resizable column edge right of the canvas in this workspace");
        };
        let start = [
            edge[0] as f64 + edge[2] as f64 * 0.5,
            edge[1] as f64 + edge[3] as f64 * 0.5,
        ];
        self.touch_drag(duration, |p| {
            [start[0] - 120.0 * (std::f64::consts::PI * p).sin(), start[1]]
        });
        self.settle("edge resize settle")?;
        Ok(())
    }

    fn repeat(&mut self, step: &Value) -> Outcome {
        let count = step["count"].as_u64().unwrap_or(1) as usize;
        let surface = step["surface"].as_str().unwrap_or("canvas");
        if let Some(commands) = step["commands"].as_array() {
            for _ in 0..count {
                for cmd in commands {
                    let name = cmd.as_str().unwrap_or_default();
                    let input = monotonic_ns();
                    self.command(name)?;
                    let ready = self.settle(name)?;
                    self.latency(name, input, ready, surface);
                }
            }
            return Ok(());
        }
        if let Some(opens) = step["open"].as_array() {
            for _ in 0..count {
                for item in opens {
                    let spec = item.as_str().unwrap_or_default();
                    self.open_item(spec, surface)?;
                }
            }
            return Ok(());
        }
        if let Some(workspaces) = step["workspaces"].as_array() {
            const PHOTO_WORKSPACE: &str = "builtin:workspace:photographer";
            self.record["input"] = json!("dispatch");
            for _ in 0..count {
                for ws in workspaces {
                    let name = ws.as_str().unwrap_or_default();
                    let id = match name {
                        "start" => self
                            .start_workspace
                            .clone()
                            .map_or_else(|| skip("the start workspace is unknown"), Ok)?,
                        "photo" => PHOTO_WORKSPACE.to_owned(),
                        other => format!("builtin:workspace:{other}"),
                    };
                    if self.start_workspace.as_deref() == Some(PHOTO_WORKSPACE) {
                        return skip(
                            "Photo is already the starting workspace, so there is no other workspace to return to",
                        );
                    }
                    let input = monotonic_ns();
                    self.app()?
                        .switch_workspace(id.clone())
                        .map_err(Stop::Fail)?;
                    let ready = self.wait(&format!("workspace {name}"), 120_000, |_, q| {
                        Ok(q.workspace_id.as_deref() == Some(id.as_str())
                            && q.workspace_ready
                            && !q.workspace_busy)
                    })?;
                    self.latency(name, input, ready, surface);
                }
            }
            return Ok(());
        }
        skip("unsupported repeat target in L1d")
    }

    fn open_item(&mut self, spec: &str, surface: &str) -> Outcome {
        if spec == "menu:main" {
            let Some(menu_r) = self.app()?.target_rect(TargetQuery::MainMenu) else {
                return skip("no main menu control is visible");
            };
            let sibling_r = [layer_ui::ApplicationMenu::Edit, layer_ui::ApplicationMenu::View]
                .into_iter()
                .find_map(|m| self.app().ok()?.target_rect(TargetQuery::Menu(m)));
            let center = [
                menu_r[0] as f64 + menu_r[2] as f64 * 0.5,
                menu_r[1] as f64 + menu_r[3] as f64 * 0.5,
            ];
            let start_idx = self.app()?.window_frames().len();
            let input_ns = self.tap(center, false);
            let app = self.app.as_ref().ok_or_else(|| Stop::Fail("no active app".into()))?;
            let (ready, motion) = drive_menu_phases(
                app, &mut self.input, start_idx, input_ns, sibling_r, None, Duration::from_secs(10),
            ).map_err(Stop::Fail)?;
            let popup_ms = (ready.saturating_sub(input_ns)) as f64 / 1_000_000.0;
            self.extra()
                .entry("menu_press_to_popup_ms")
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .unwrap()
                .push(json!(popup_ms));
            self.extra()
                .entry("menu_motion")
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .unwrap()
                .push(menu_motion_json(popup_ms, &motion));
            self.latency(spec, input_ns, ready, surface);
            return Ok(());
        }
        let name = spec.strip_prefix("panel:").unwrap_or(spec);
        let panel: layer_ui::Panel = serde_json::from_value(json!(name))
            .map_err(|_| Stop::Skip(format!("unknown panel {name}")))?;
        let target = if panel == Panel::Brushes {
            TargetQuery::BrushesList
        } else {
            TargetQuery::Tab(panel)
        };
        let was_visible = self.app()?.target_rect(target).is_some();
        if was_visible {
            self.dispatch(json!({
                "type": "customize",
                "action": { "type": "set_panel_visible", "panel": name, "visible": false }
            }))?;
            self.settle(&format!("{name} hide"))?;
        }
        self.record["input"] = json!("dispatch");
        let presents_before = self.app()?.ui_presents();
        let input = monotonic_ns();
        self.dispatch(json!({
            "type": "customize",
            "action": { "type": "set_panel_visible", "panel": name, "visible": true }
        }))?;
        let layout = self
            .app()?
            .shared
            .model
            .snapshot
            .load_full()
            .as_deref()
            .map(|s| s.layout.workspace.layout.clone());
        if let Some(layout) = layout
            && layout.active_panel(panel) != Some(panel)
            && let Some(group) = layout.panel_group(panel)
        {
            let _ = self
                .app()?
                .dispatch(UiAction::SelectPanelTab { group, panel });
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        let ready = loop {
            let app = self.app()?;
            if app.ui_presents() > presents_before && app.target_rect(target).is_some() {
                break app
                    .window_frames()
                    .into_iter()
                    .rev()
                    .find(|f| f.presented_ns >= input)
                    .map_or_else(monotonic_ns, |f| f.presented_ns);
            }
            if Instant::now() >= deadline {
                return fail(format!("panel {name} did not open"));
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        self.latency(spec, input, ready, surface);
        if !was_visible {
            let _ = self.dispatch(json!({
                "type": "customize",
                "action": { "type": "set_panel_visible", "panel": name, "visible": false }
            }));
            let _ = self.settle(&format!("{name} restore"));
        }
        Ok(())
    }

    fn archive_window_frames(&mut self) {
        if let Some(app) = &self.app {
            let live = app.window_frames();
            if !live.is_empty() {
                self.archived_window_frames = live;
            }
        }
    }

    fn close(&mut self) -> Outcome {
        self.record["input"] = json!("dispatch");
        self.record["surface"] = json!("window");
        self.archive_window_frames();
        if let Some(app) = self.app.take() {
            let input = monotonic_ns();
            app.close();
            self.latency("close", input, monotonic_ns(), "window");
        }
        Ok(())
    }

    fn perform_step(&mut self, step: &Value) -> Outcome {
        match step["do"].as_str().unwrap_or_default() {
            "launch" => self.launch(),
            "open" => self.open(step["document"].as_str().unwrap_or_default()),
            "stroke" => self.stroke(step),
            "gesture" => self.gesture(step),
            "drag" => self.drag(step),
            "scrub" => self.scrub(step),
            "repeat" => self.repeat(step),
            "close" => self.close(),
            other => skip(format!("L1b skips step kind {other}")),
        }
    }

    fn canvas_frames(&self) -> Vec<Value> {
        let mut frames: Vec<Value> = self
            .renderers
            .iter()
            .flat_map(|stats| {
                let stats = stats.lock().unwrap();
                let queued: HashMap<u64, u64> = stats
                    .cpu
                    .iter()
                    .map(|row| (row[0] as u64, row[4] as u64))
                    .collect();
                let views: HashMap<u64, [f32; 6]> = stats
                    .camera_views
                    .iter()
                    .map(|view| (view.0, view.1))
                    .collect();
                stats
                    .presented
                    .iter()
                    .filter(|p| p[3] == 1 && p[1] > 0)
                    .map(|p| json!([p[1], queued.get(&p[0]).copied(), views.get(&p[0])]))
                    .collect::<Vec<_>>()
            })
            .collect();
        frames.sort_by_key(|row| row[0].as_u64());
        frames
    }

    fn window_frames_samples(&self) -> Vec<WindowFrameSample> {
        self.app
            .as_ref()
            .map(|app| app.window_frames())
            .filter(|live| !live.is_empty())
            .unwrap_or_else(|| self.archived_window_frames.clone())
    }

    fn window_frames_json(&self) -> Vec<Value> {
        encode_window_frames(&self.window_frames_samples())
    }

    fn window_stage_frames(&self) -> Vec<StageFrameTiming> {
        encode_stage_frames(&self.window_frames_samples())
    }
}

struct StressConfig {
    active_brush: bool,
    owner_stall_ms: u64,
    layers: usize,
    ui_scale: u32,
    glass_capture: bool,
}

impl StressConfig {
    fn from_env() -> Self {
        let active_brush = std::env::var("CAPY_STRESS_ACTIVE_BRUSH").as_deref() == Ok("1");
        let owner_stall_ms = std::env::var("CAPY_STRESS_OWNER_STALL_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let layers = std::env::var("CAPY_STRESS_LAYERS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let ui_scale = std::env::var("CAPY_STRESS_UI_SCALE")
            .ok()
            .and_then(|v| v.trim_end_matches(['x', 'X']).parse().ok())
            .unwrap_or(1);
        let glass_capture = std::env::var("CAPY_STRESS_GLASS_CAPTURE").as_deref() == Ok("1");
        Self {
            active_brush,
            owner_stall_ms,
            layers,
            ui_scale,
            glass_capture,
        }
    }
}

pub fn run_native_bench_chain(app_id: &str, launch_app: AppLauncher) {
    let stress = StressConfig::from_env();
    let mut stress_layers_seeded = false;
    let storage = PathBuf::from(std::env::var_os("CAPY_STORAGE_DIR").expect("CAPY_STORAGE_DIR"));
    if let Some(shaders) = std::env::var_os("CAPY_BENCH_SHADERS") {
        let _ = std::fs::create_dir_all(storage.join("cache"));
        let _ = std::os::unix::fs::symlink(shaders, storage.join("cache/shaders"));
    }
    let output = PathBuf::from(std::env::var_os("CAPY_BENCH_OUTPUT").expect("CAPY_BENCH_OUTPUT"));
    std::fs::create_dir_all(&output).unwrap();
    std::fs::write(output.join("pid"), std::process::id().to_string()).unwrap();
    let chain: Value = serde_json::from_slice(
        &std::fs::read(std::env::var_os("CAPY_BENCH_CHAIN").expect("CAPY_BENCH_CHAIN")).unwrap(),
    )
    .unwrap();
    assert_eq!(chain["schema"], 1, "unknown chain schema");
    let selected: Option<Vec<String>> = std::env::var("CAPY_BENCH_STEPS")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|steps| steps.split(',').map(str::to_owned).collect());
    let files = chain["documents"]
        .as_object()
        .unwrap()
        .keys()
        .filter_map(|name| {
            std::env::var_os(format!("CAPY_BENCH_{}", name.to_uppercase()))
                .map(|path| (name.clone(), path.into()))
        })
        .collect();
    let event_ms = std::env::var("LAYER_NATIVE_EVENT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4.0);
    let input = RemoteInput::new().settle_ms(0).timeout_secs(120);
    input.ready();

    let mut bench = Bench {
        app_id: app_id.to_owned(),
        launch_app,
        chain: chain.clone(),
        files,
        input,
        event_ms,
        app: None,
        record: Value::Null,
        refresh_hz: 60.0,
        scale: None,
        canvas: None,
        startup_camera: None,
        startup_work_area: None,
        start_workspace: None,
        documents: HashMap::new(),
        active_doc: None,
        shown: None,
        renderers: Vec::new(),
        archived_window_frames: Vec::new(),
    };

    let mut steps = Vec::new();
    let mut stuck: Option<String> = None;
    let mut opened: Option<String> = None;

    let write = |bench: &Bench, steps: &[Value]| {
        let journey = json!({
            "pid": std::process::id(),
            "refresh_hz": bench.refresh_hz,
            "canvas": bench.canvas,
            "event_ms": bench.event_ms,
            "scale": bench.scale,
            "startup_camera": bench.startup_camera,
            "startup_work_area": bench.startup_work_area,
            "steps": steps,
            "canvas_frames": bench.canvas_frames(),
            "window_frames": bench.window_frames_json(),
            "window_stage_frames": bench.window_stage_frames(),
        });
        let partial = output.join("journey.partial");
        std::fs::write(&partial, serde_json::to_vec(&journey).unwrap()).unwrap();
        std::fs::rename(partial, output.join("journey.json")).unwrap();
    };

    for step in chain["steps"].as_array().unwrap() {
        let id = step["id"].as_str().unwrap().to_owned();
        if selected.as_ref().is_some_and(|s| !s.contains(&id)) {
            continue;
        }
        bench.record = json!({
            "id": id,
            "status": "ok",
            "reason": null,
            "input": "real",
            "begin_ns": monotonic_ns(),
            "end_ns": null,
            "surface": step["surface"].as_str().unwrap_or("canvas"),
            "motion": [],
            "contacts": [],
            "completions": [],
            "settled_ns": null,
            "latency": [],
            "extra": {},
        });
        let kind = step["do"].as_str().unwrap_or_default();
        if kind == "open" {
            opened = step["document"].as_str().map(str::to_owned);
        }
        let needs: Vec<String> = opened
            .iter()
            .filter(|_| !matches!(kind, "launch" | "open" | "resume" | "close"))
            .cloned()
            .chain(
                step["document"]
                    .as_str()
                    .map(str::to_owned)
                    .filter(|_| kind != "open"),
            )
            .collect();
        let missing = needs
            .into_iter()
            .find(|name| !bench.documents.contains_key(name));
        let outcome = if let Some(reason) = &stuck {
            Err(Stop::Fail(format!("not run: {reason}")))
        } else if let Some(name) = missing {
            Err(Stop::Skip(format!("{name} did not open")))
        } else {
            let target_layers = stress
                .layers
                .max(if stress.ui_scale > 1 { (stress.ui_scale as usize) * 100 } else { 0 });
            if target_layers > 0
                && !stress_layers_seeded
                && !matches!(kind, "launch" | "open" | "close")
                && let Some(app) = bench.app.as_ref()
            {
                let current = app.query_owner().map(|q| q.layer_labels.len()).unwrap_or(0);
                let to_add = target_layers.saturating_sub(current);
                for _ in 0..to_add {
                    let _ = app.dispatch(UiAction::Invoke {
                        command: CommandId::AddLayer,
                    });
                }
                let _ = bench.settle("stress layers");
                stress_layers_seeded = true;
            }
            let is_ui_step = id.starts_with("ui.") || id == "layers.opacity";
            let stall_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stall_thread = if is_ui_step && stress.owner_stall_ms > 0 {
                bench.app.as_ref().map(|app| {
                    let owner = app.owner.clone();
                    let stop = Arc::clone(&stall_stop);
                    let ms = stress.owner_stall_ms;
                    std::thread::spawn(move || {
                        while !stop.load(std::sync::atomic::Ordering::Acquire) {
                            owner.send(layer_ui_owner::owner_state::OwnerMsg::InjectStallMs(ms));
                            std::thread::sleep(Duration::from_millis(160));
                        }
                    })
                })
            } else {
                None
            };
            let brush_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let brush_thread = if is_ui_step && stress.active_brush {
                bench.app.as_ref().and_then(|app| {
                    let area = app.query_owner().ok()?.work_area_logical;
                    let scale = app.layout().scale as f32;
                    let owner = app.owner.clone();
                    let stop = Arc::clone(&brush_stop);
                    Some(std::thread::spawn(move || {
                        let cx = (area[0] + area[2] * 0.5) as f32 * scale;
                        let cy = (area[1] + area[3] * 0.5) as f32 * scale;
                        let rx = (area[2] * 0.15) as f32 * scale;
                        let ry = (area[3] * 0.15) as f32 * scale;
                        let info = Arc::new(layer_ui::PenDeviceInfo {
                            id: 99,
                            key: "stress-pen".into(),
                            label: "Stress Pen".into(),
                            native_to_surface: layer_core::TiltAxes::default(),
                        });
                        let device = Arc::new(content_input::InputDevice {
                            id: 99,
                            class: content_input::DeviceClass::Pen,
                            identity: content_input::DeviceIdentity { name: "Stress Pen".into(), ..Default::default() },
                            axes: content_input::Axes::PRESSURE,
                            features: content_input::DeviceFeatures::default(),
                            buttons: 1,
                            tilt_frame: content_input::InputDevice::UPRIGHT_TILT,
                        });
                        let mut normalizer = content_input::ContactNormalizer::new();
                        let mut send = |phase, position: [f32; 2], pressure| {
                            let time_ns = monotonic_ns();
                            let sample = content_input::Sample { position, pressure, tilt: [0.; 2], twist: 0., distance: 0., time_ns, phase, estimate: None };
                            let meta = content_input::BatchMeta::new(Arc::clone(&device), 99, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, time_ns);
                            if let Some(batch) = normalizer.normalize_real_one(meta, sample) {
                                owner.send(layer_ui_owner::owner_state::OwnerMsg::Contact { batch, info: Arc::clone(&info) });
                            }
                        };
                        let mut seq = 1u64;
                        let mut phase = layer_engine::PenPhase::Down;
                        while !stop.load(std::sync::atomic::Ordering::Acquire) {
                            let a = seq as f32 * 0.08;
                            send(phase, [cx + rx * a.cos(), cy + ry * a.sin()], 0.65);
                            phase = layer_engine::PenPhase::Move;
                            seq += 1;
                            std::thread::sleep(Duration::from_millis(8));
                        }
                        send(layer_engine::PenPhase::Up, [cx, cy], 0.0);
                    }))
                })
            } else {
                None
            };
            if is_ui_step
                && (stress.active_brush || stress.owner_stall_ms > 0)
                && let Some(app) = bench.app.as_ref()
            {
                app.clear_action_to_snapshot_ns();
            }
            let res = catch_unwind(AssertUnwindSafe(|| {
                if kind != "launch" {
                    bench.app()?;
                    bench.settle(&format!("idle before {id}"))?;
                }
                bench.record["begin_ns"] = json!(monotonic_ns());
                let step_res = bench.perform_step(step);
                if stress.glass_capture
                    && is_ui_step
                    && std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some()
                {
                    let _ = bench.perform(vec![json!({ "capture": format!("stress-glass-{id}") })]);
                }
                step_res
            }))
            .unwrap_or_else(|panic| {
                Err(Stop::Fail(
                    panic
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_else(|| "panic".into()),
                ))
            });
            stall_stop.store(true, std::sync::atomic::Ordering::Release);
            brush_stop.store(true, std::sync::atomic::Ordering::Release);
            if let Some(t) = stall_thread {
                let _ = t.join();
            }
            if let Some(t) = brush_thread {
                let _ = t.join();
            }
            if is_ui_step
                && (stress.active_brush || stress.owner_stall_ms > 0)
                && let Some(app) = bench.app.as_ref()
            {
                let mut samples = app.action_to_snapshot_ns();
                samples.sort_unstable();
                if !samples.is_empty() {
                    let p95 = samples[(samples.len() - 1) * 95 / 100] as f64 / 1_000_000.0;
                    bench
                        .extra()
                        .insert("action_to_snapshot_p95_ms".into(), json!(p95));
                }
            }
            res
        };
        match outcome {
            Ok(()) => {}
            Err(Stop::Skip(reason)) => {
                bench.record["status"] = json!("skipped");
                bench.record["reason"] = json!(reason);
            }
            Err(Stop::Fail(reason)) => {
                if reason.starts_with("Timed out waiting for idle") || kind == "launch" {
                    stuck = Some(reason.clone());
                }
                bench.record["status"] = json!("error");
                bench.record["reason"] = json!(reason);
            }
        }
        let step_end_ns = monotonic_ns();
        bench.record["end_ns"] = json!(step_end_ns);
        if let Some(step_begin_ns) = bench.record["begin_ns"].as_u64() {
            let summary =
                summarize_window_range(&bench.window_frames_samples(), step_begin_ns, step_end_ns);
            if summary.frame_count > 0 {
                bench
                    .extra()
                    .insert("stage_timing".into(), json!(summary));
            }
        }
        bench.record_view_state();
        bench.collect_renderer();
        println!(
            "BENCH_STEP {id} {} {}",
            bench.record["status"].as_str().unwrap(),
            bench.record["reason"].as_str().unwrap_or("")
        );
        steps.push(std::mem::take(&mut bench.record));
        write(&bench, &steps);
    }

    bench.archive_window_frames();
    if let Some(app) = bench.app.take() {
        app.close();
    }
    write(&bench, &steps);
    bench.input.finish();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MenuPhaseBounds {
    open_input_ns: u64,
    open_end_ns: u64,
    switch_input_ns: Option<u64>,
    switch_end_ns: Option<u64>,
    switch_settled: bool,
    exit_input_ns: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct MenuPhaseCadence {
    moving_frames: usize,
    intervals: usize,
    moving_hz: f64,
    gap_p99_ms: f64,
    settled_ns: Option<u64>,
    qualified: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct MenuMotionReport {
    first_visible_ns: Option<u64>,
    closed_ns: Option<u64>,
    open: MenuPhaseCadence,
    switch: MenuPhaseCadence,
    exit: MenuPhaseCadence,
    heading_switch_qualified: bool,
    moving_frames: usize,
    moving_hz: f64,
    gap_p99_ms: f64,
}

fn phase_cadence(ts: &[u64], settled_ns: Option<u64>, qualified: bool) -> (MenuPhaseCadence, Vec<f64>) {
    let gaps_ms: Vec<f64> = ts.windows(2)
        .filter_map(|w| w[1].checked_sub(w[0]).filter(|&d| d > 0).map(|d| d as f64 / 1_000_000.0))
        .collect();
    let span_s = gaps_ms.iter().sum::<f64>() / 1000.0;
    let moving_hz = if span_s > 0.0 { gaps_ms.len() as f64 / span_s } else { 0.0 };
    let gap_p99_ms = percentile(&gaps_ms, 0.99);
    (
        MenuPhaseCadence {
            moving_frames: ts.len(),
            intervals: gaps_ms.len(),
            moving_hz,
            gap_p99_ms,
            settled_ns,
            qualified,
        },
        gaps_ms,
    )
}

fn menu_motion_json(first_response_ms: f64, motion: &MenuMotionReport) -> Value {
    let phase = |p: &MenuPhaseCadence| json!({
        "moving_frames": p.moving_frames,
        "intervals": p.intervals,
        "moving_hz": p.moving_hz,
        "gap_p99_ms": p.gap_p99_ms,
        "settled_ns": p.settled_ns,
        "qualified": p.qualified,
    });
    json!({
        "first_response_ms": first_response_ms,
        "heading_switch_qualified": motion.heading_switch_qualified,
        "moving_frames": motion.moving_frames,
        "moving_hz": motion.moving_hz,
        "gap_p99_ms": motion.gap_p99_ms,
        "open": phase(&motion.open),
        "switch": phase(&motion.switch),
        "exit": phase(&motion.exit),
    })
}

fn drive_menu_phases(
    app: &GpuApp,
    input: &mut RemoteInput,
    start_idx: usize,
    open_input_ns: u64,
    sibling_r: Option<[f32; 4]>,
    capture_open: Option<&str>,
    timeout: Duration,
) -> Result<(u64, MenuMotionReport), String> {
    let open_deadline = Instant::now() + timeout;
    let (ready, open_rows_id) = loop {
        let frames = app.window_frames();
        let first = frames[start_idx..].iter().find(|f| {
            f.presented_feedback && f.presented_ns >= open_input_ns && f.menu_visual.is_some_and(|v| v.visible)
        });
        if let Some(first) = first && app.ui_settled() {
            let rows_id = frames[start_idx..].iter().rev()
                .find(|f| f.presented_feedback && f.presented_ns >= open_input_ns)
                .and_then(|f| f.menu_visual.and_then(|v| v.rows_id));
            break (first.presented_ns, rows_id);
        }
        if Instant::now() >= open_deadline {
            return Err("in-window menu did not settle with real presentation feedback".into());
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let open_end_ns = monotonic_ns();
    if let Some(name) = capture_open {
        let _ = input.perform(json!([{ "capture": name }]));
    }
    let (switch_input_ns, switch_end_ns, switch_settled) = if let Some(sib) = sibling_r {
        let sc = [sib[0] as f64 + sib[2] as f64 * 0.5, sib[1] as f64 + sib[3] as f64 * 0.5];
        let switch_ns = monotonic_ns();
        let _ = input.perform(json!([{ "point": sc }]));
        let switch_deadline = Instant::now() + Duration::from_secs(5);
        let mut settled = false;
        while Instant::now() < switch_deadline {
            let frames = app.window_frames();
            let switched = frames[start_idx..].iter().any(|f| {
                f.presented_feedback
                    && f.presented_ns >= switch_ns
                    && f.menu_visual.is_some_and(|v| v.visible && v.rows_id.is_some() && v.rows_id != open_rows_id)
            });
            if switched && app.ui_settled() {
                settled = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        (Some(switch_ns), Some(monotonic_ns()), settled)
    } else {
        (None, None, false)
    };
    let exit_input_ns = monotonic_ns();
    let _ = input.perform(json!([
        { "key": 0xff1b, "down": true },
        { "key": 0xff1b, "down": false }
    ]));
    let close_deadline = Instant::now() + timeout;
    let motion = loop {
        let frames = app.window_frames();
        let motion = analyze_menu_phases(&frames, start_idx, MenuPhaseBounds {
            open_input_ns,
            open_end_ns,
            switch_input_ns,
            switch_end_ns,
            switch_settled,
            exit_input_ns,
        });
        if motion.closed_ns.is_some_and(|ns| ns >= exit_input_ns) {
            break motion;
        }
        if Instant::now() >= close_deadline {
            return Err("in-window menu exit fade did not reach layer removal".into());
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    Ok((ready, motion))
}

fn analyze_menu_phases(frames: &[WindowFrameSample], start_idx: usize, bounds: MenuPhaseBounds) -> MenuMotionReport {
    let mut report = MenuMotionReport::default();
    let real: Vec<&WindowFrameSample> = frames.get(start_idx..).unwrap_or(&[])
        .iter()
        .filter(|f| f.presented_feedback)
        .collect();

    let mut open_ts = Vec::new();
    let mut open_last_rev: Option<u64> = None;
    let mut open_rows_id: Option<u64> = None;
    for &f in &real {
        if f.presented_ns < bounds.open_input_ns || f.presented_ns > bounds.open_end_ns {
            continue;
        }
        let Some(v) = f.menu_visual else { continue };
        if !v.visible {
            continue;
        }
        if report.first_visible_ns.is_none() {
            report.first_visible_ns = Some(f.presented_ns);
        }
        if open_last_rev != Some(v.revision) {
            open_ts.push(f.presented_ns);
            open_last_rev = Some(v.revision);
        }
        if v.rows_id.is_some() {
            open_rows_id = v.rows_id;
        }
    }
    let (open_phase, open_gaps) = phase_cadence(&open_ts, open_ts.last().copied(), report.first_visible_ns.is_some());
    report.open = open_phase;

    let mut switch_ts = Vec::new();
    let mut saw_switched_rows = false;
    if let (Some(sw_in), Some(sw_end)) = (bounds.switch_input_ns, bounds.switch_end_ns) {
        let mut sw_last_rev = open_last_rev;
        for &f in &real {
            if f.presented_ns < sw_in || f.presented_ns > sw_end {
                continue;
            }
            let Some(v) = f.menu_visual else { continue };
            if !v.visible {
                continue;
            }
            if v.rows_id.is_some() && v.rows_id != open_rows_id {
                saw_switched_rows = true;
            }
            if sw_last_rev != Some(v.revision) {
                switch_ts.push(f.presented_ns);
                sw_last_rev = Some(v.revision);
            }
        }
    }
    let switch_qualified = bounds.switch_settled && saw_switched_rows && !switch_ts.is_empty();
    let (switch_phase, switch_gaps) = phase_cadence(&switch_ts, switch_ts.last().copied(), switch_qualified);
    report.switch = switch_phase;
    report.heading_switch_qualified = switch_qualified;

    let mut exit_ts = Vec::new();
    let mut exit_last_rev: Option<u64> = None;
    for &f in &real {
        if f.presented_ns < bounds.exit_input_ns {
            continue;
        }
        match f.menu_visual {
            Some(v) => {
                if v.exiting && exit_last_rev != Some(v.revision) {
                    exit_ts.push(f.presented_ns);
                    exit_last_rev = Some(v.revision);
                }
            }
            None => {
                report.closed_ns = Some(f.presented_ns);
                exit_ts.push(f.presented_ns);
                break;
            }
        }
    }
    let (exit_phase, exit_gaps) = phase_cadence(&exit_ts, report.closed_ns, report.closed_ns.is_some());
    report.exit = exit_phase;

    let mut all_gaps = Vec::with_capacity(open_gaps.len() + switch_gaps.len() + exit_gaps.len());
    all_gaps.extend_from_slice(&open_gaps);
    all_gaps.extend_from_slice(&switch_gaps);
    all_gaps.extend_from_slice(&exit_gaps);
    report.moving_frames = report.open.moving_frames + report.switch.moving_frames + report.exit.moving_frames;
    let total_s = all_gaps.iter().sum::<f64>() / 1000.0;
    if total_s > 0.0 {
        report.moving_hz = all_gaps.len() as f64 / total_s;
    }
    report.gap_p99_ms = percentile(&all_gaps, 0.99);
    report
}

#[test]
fn in_window_menu_motion_probe_computes_90hz_across_three_bursts_excludes_inter_gesture_waits_and_checks_removal() {
    use ctk_runtime::state::MenuFrameVisual;

    const TICK_NS: u64 = 11_111_111;
    let base = 1_000_000_000u64;
    let tick = |k: u64| base + k * TICK_NS;
    let frame = |presented_ns: u64, presented_feedback: bool, menu_visual: Option<MenuFrameVisual>| WindowFrameSample {
        presented_ns,
        newest_input_ns: presented_ns.saturating_sub(3_000_000),
        ui_build_ns: 0,
        frame_start_ns: presented_ns.saturating_sub(2_000_000),
        frame_end_ns: presented_ns.saturating_sub(500_000),
        logical_size: [1600, 1000],
        cpu_prepare_ns: 0,
        cpu_encode_ns: 0,
        cpu_submit_ns: 0,
        gpu_pass_ns: None,
        alloc_count: 0,
        swapchain_reconfigured: false,
        thread_cpu_ms: 0.0,
        presented_feedback,
        menu_visual,
    };
    let vis = |generation, rows_id, revision, visible, exiting| {
        Some(MenuFrameVisual { generation, rows_id, revision, visible, exiting })
    };

    let mut frames = vec![
        frame(base - 3 * TICK_NS, true, None),
        frame(base - 2 * TICK_NS, true, None),
        frame(base - 500_000, false, vis(Some(1), Some(10), 1, true, false)),
        frame(base - 100_000, true, vis(Some(1), Some(10), 0, false, false)),
    ];
    for k in 0..=13u64 {
        frames.push(frame(tick(k), true, vis(Some(1), Some(10), 100 + k, true, false)));
    }
    for k in 21..=39u64 {
        frames.push(frame(tick(k), true, vis(Some(1), Some(20), 200 + k, true, false)));
    }
    for k in 42..=49u64 {
        frames.push(frame(tick(k), true, vis(None, None, 300 + k, true, true)));
    }
    frames.push(frame(tick(50), true, vis(None, None, 350, false, true)));
    frames.push(frame(tick(51), true, None));

    let bounds = MenuPhaseBounds {
        open_input_ns: base - 1_000_000,
        open_end_ns: tick(20),
        switch_input_ns: Some(tick(20) + 1_000_000),
        switch_end_ns: Some(tick(41)),
        switch_settled: true,
        exit_input_ns: tick(41) + 1_000_000,
    };
    let report = analyze_menu_phases(&frames, 2, bounds);
    assert_eq!(report.first_visible_ns, Some(tick(0)), "fallback and opacity=0 frame must not count as first visible");
    assert_eq!(report.closed_ns, Some(tick(51)), "exit completes only on actual layer removal, not sub-0.001 tick 50");
    assert_eq!(report.open.moving_frames, 14);
    assert_eq!(report.switch.moving_frames, 19);
    assert_eq!(report.exit.moving_frames, 10);
    assert_eq!(report.open.intervals + report.switch.intervals + report.exit.intervals, 40);
    assert!((report.moving_hz - 90.0).abs() < 0.05, "expected 90 Hz across three bursts, got {}", report.moving_hz);
    assert!((report.gap_p99_ms - 11.111).abs() < 0.05, "expected 11.11 ms p99 without idle gaps, got {}", report.gap_p99_ms);
    assert!(report.heading_switch_qualified && report.open.qualified && report.exit.qualified);
    assert_eq!(frames[..2].len(), 2, "pre-menu journey samples survive untouched");

    let missing_switch = analyze_menu_phases(&frames, 2, MenuPhaseBounds {
        switch_input_ns: None, switch_end_ns: None, switch_settled: false, ..bounds
    });
    assert!(!missing_switch.heading_switch_qualified, "missing sibling switch must be unqualified");

    let timed_out_switch = analyze_menu_phases(&frames, 2, MenuPhaseBounds { switch_settled: false, ..bounds });
    assert!(!timed_out_switch.heading_switch_qualified, "timed-out switch must be unqualified");

    let mut stalled = frames.clone();
    stalled[4 + 5].presented_ns = tick(5) + 2 * TICK_NS;
    for f in &mut stalled[4 + 6..4 + 14] {
        f.presented_ns += 2 * TICK_NS;
    }
    let stall_report = analyze_menu_phases(&stalled, 2, MenuPhaseBounds { open_end_ns: tick(16), ..bounds });
    assert!(stall_report.open.gap_p99_ms > 30.0 && stall_report.gap_p99_ms > 30.0,
        "within-phase stalls must be preserved in phase and overall p99: {:?}", stall_report.open);
}

#[test]
fn archived_window_frames_survive_close_and_preserve_input_tags() {
    let sample = |presented_ns: u64, newest_input_ns: u64| ctk_runtime::state::WindowFrameSample {
        presented_ns,
        newest_input_ns,
        ui_build_ns: 0,
        frame_start_ns: presented_ns.saturating_sub(2_000_000),
        frame_end_ns: presented_ns.saturating_sub(500_000),
        logical_size: [1600, 1000],
        cpu_prepare_ns: 100_000,
        cpu_encode_ns: 100_000,
        cpu_submit_ns: 100_000,
        gpu_pass_ns: Some(300_000),
        alloc_count: 0,
        swapchain_reconfigured: false,
        thread_cpu_ms: 0.2,
        presented_feedback: true,
        menu_visual: None,
    };
    let mut bench = Bench {
        app_id: String::new(),
        launch_app: |_, _| Err("unused".into()),
        chain: json!({"schema": 1}),
        files: HashMap::new(),
        input: RemoteInput::with_dir(PathBuf::new()),
        event_ms: 4.0,
        app: None,
        record: json!({
            "id": "close",
            "surface": "window",
            "latency": [],
            "extra": {},
        }),
        refresh_hz: 120.0,
        scale: Some(1.0),
        canvas: None,
        startup_camera: None,
        startup_work_area: None,
        start_workspace: None,
        documents: HashMap::new(),
        active_doc: None,
        shown: None,
        renderers: Vec::new(),
        archived_window_frames: vec![
            sample(10_008_000_000, 0),
            sample(10_016_000_000, 10_004_999_999),
            sample(10_024_000_000, 10_012_999_999),
        ],
    };
    assert!(bench.close().is_ok());
    let encoded = bench.window_frames_json();
    assert_eq!(encoded.len(), 3);
    assert_eq!(encoded[0], json!(10_008_000_000u64));
    assert_eq!(encoded[1], json!([10_016_000_000u64, 10_004_999_999u64]));
    assert_eq!(encoded[2], json!([10_024_000_000u64, 10_012_999_999u64]));
}

#[test]
fn a_two_period_gap_passes_through_presentation_jitter() {
    assert!(within_two_periods(16.81));
    assert!(!within_two_periods(25.0));
}

#[cfg(test)]
#[derive(Default)]
struct DummyCanvas;

#[cfg(test)]
impl layer_render::CanvasRenderer for DummyCanvas {
    type Error = std::io::Error;
    fn wet_status(&mut self) -> layer_render::WetStatus {
        Default::default()
    }
    fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
    fn set_display_rate(&mut self, _: u32) {}
    fn resize_surface(&mut self, _width: u32, _height: u32) -> Result<(), Self::Error> {
        Ok(())
    }
    fn prepare_asset(
        &mut self,
        _asset: &layer_core::AssetId,
        _image: layer_render::HostImage<'_>,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
    fn release_asset(&mut self, _asset: &layer_core::AssetId) {}
    fn submit(&mut self, _packet: layer_render::FramePacket<'_>) -> Result<(), Self::Error> {
        Ok(())
    }
}

#[test]
fn stroke_ellipse_stays_inside_fitted_photo_and_clear_of_chrome_at_1x_and_2x() {
    use layer_ui_owner::owner::logical_work_area;
    use layer_ui::Camera;
    use crate::bench_scenes::g0_benchmark_scene;

    let doc = [9504u32, 6336u32];
    let mut layout = layer_ui::WorkspacePreset::initial(layer_ui::Platform::Gtk, false)
        .layout(layer_ui::Platform::Gtk);
    for stack in &mut layout.column_stacks {
        if layout.collapsed.iter().any(|c| c.root == stack.column) {
            stack.open_column = Some(stack.column);
        }
    }
    for (logical, scale) in [([1600.0f32, 1000.0f32], 1.0f64), ([800.0f32, 500.0f32], 2.0f64)] {
        let b = layout.resolve(logical[0], logical[1]).work_area;
        let physical = [
            (logical[0] as f64 * scale).round() as u32,
            (logical[1] as f64 * scale).round() as u32,
        ];
        let mut camera = Camera::new(doc, physical);
        camera.work_area = [
            b.x * scale as f32,
            b.y * scale as f32,
            b.width * scale as f32,
            b.height * scale as f32,
        ];
        camera.fit(doc);
        if (scale - 2.0).abs() < 1e-3 {
            assert!(
                camera.zoom * 1.6 < 0.0625,
                "2x fitted zoom {} crosses mip threshold under 1.6x pinch",
                camera.zoom
            );
        }
        let area = logical_work_area(camera.work_area, scale);
        let scene = g0_benchmark_scene(logical, scale as f32, true, [0.0, 0.0]).scene;
        let mut host = layer_ui_app::WorkspaceHost::new();
        let mut dummy_session = layer_ui::UiSession::blank_localized(
            DummyCanvas,
            physical,
            layer_ui::Platform::Gtk,
            layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
        )
        .unwrap();
        let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
        let prepared = layer_ui::PreparedWorkspace::new(capture).unwrap();
        let _ = dummy_session.adopt_workspace(prepared).unwrap();
        let _ = dummy_session.finish_workspace_startup();
        let init_change = layer_ui::UiChange {
            revision: dummy_session.state().revision,
            regions: layer_ui::regions::ALL,
            ..Default::default()
        };
        let mut snap = layer_ui::UiSnapshot::from_state(dummy_session.state(), init_change, 0)
            .publish_session(&mut dummy_session, init_change, 0);
        snap.launch = layer_ui::LaunchView::SETTLED;
        host.update_snapshot(Arc::new(snap), 0);
        let live_scene = host.build_scene(logical, scale as f32, Some(true), 0).scene;
        let inv = camera.input_transform().surface_to_document;
        for i in 0..=200 {
            let p = i as f64 / 200.0;
            let [fx, fy] = stroke_point(false, p, 1250.0);
            let lx = area[0] + area[2] * fx;
            let ly = area[1] + area[3] * fy;
            assert!(
                lx >= area[0] && lx <= area[0] + area[2] && ly >= area[1] && ly <= area[1] + area[3],
                "scale={scale} sample {i}: logical ({lx:.1}, {ly:.1}) outside work_area {area:?}"
            );
            assert!(
                !scene.hit_regions.opaque_at([lx as f32, ly as f32]),
                "scale={scale} sample {i}: logical ({lx:.1}, {ly:.1}) hit g0 chrome"
            );
            assert!(
                !live_scene.hit_regions.opaque_at([lx as f32, ly as f32]),
                "scale={scale} sample {i}: logical ({lx:.1}, {ly:.1}) hit L1a chrome"
            );
            let sx = (lx * scale) as f32;
            let sy = (ly * scale) as f32;
            let dx = inv[0] * sx + inv[2] * sy + inv[4];
            let dy = inv[1] * sx + inv[3] * sy + inv[5];
            assert!(
                dx >= 0.0 && dx <= doc[0] as f32,
                "scale={scale} sample {i}: doc x ({dx:.1}) outside [0, {}]",
                doc[0]
            );
            if (scale - 1.0).abs() < 1e-3 {
                assert!(
                    dy >= 0.0 && dy <= doc[1] as f32,
                    "scale={scale} sample {i}: doc y ({dy:.1}) outside [0, {}]",
                    doc[1]
                );
            }
        }
    }
}

pub fn run_native_pen_contact_crosses_panel_without_stall(app_id: &str, launch_app: AppLauncher) {
    let mut input = RemoteInput::new().settle_ms(0).timeout_secs(120);
    input.ready();
    let app = launch_app(app_id, [1100, 760]).unwrap();
    app.wait_configured(Duration::from_secs(30)).unwrap();
    let wait_quiet = |app: &GpuApp| {
        wait_owner_quiet(app, Duration::from_secs(30), Duration::from_millis(30))
            .expect("timed out waiting for idle canvas")
    };
    wait_quiet(&app);
    app.maximize();
    let max_deadline = Instant::now() + Duration::from_secs(10);
    while !app.layout().maximized && Instant::now() < max_deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    wait_quiet(&app);
    app.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
    app.dispatch(UiAction::SetBrushSize { value: 120.0 }).unwrap();
    app.dispatch(UiAction::SetZoom { zoom: 1.0 }).unwrap();
    assert!(crate::wait::wait_until(Duration::from_secs(30), &|| {}, || app.target_rect(TargetQuery::LaunchCover).is_none()),
        "the launch cover never revealed the workspace");
    crate::protocol::wait_owner_idle_stepping(&app, Duration::from_secs(30), |_| app.ui_settled(),
        "the workspace never settled before the stroke", &|| {}).unwrap();
    let before = wait_quiet(&app);
    let layout = app.layout();
    let area = before.work_area_logical;
    let start = [area[0] + area[2] * 0.5, area[1] + area[3] * 0.5];
    let over_panel = [layout.logical_size()[0] as f64 - 80.0, start[1]];
    assert!(
        !app.blocks_canvas([start[0] as f32, start[1] as f32]),
        "stroke start {start:?} must be on canvas"
    );
    assert!(
        app.blocks_canvas([over_panel[0] as f32, over_panel[1] as f32]),
        "stroke target {over_panel:?} must be over blocking panel"
    );

    app.clear_window_frames();
    let mut events = Vec::new();
    let sample_count = 250usize;
    for i in 0..=sample_count {
        let p = i as f64 / sample_count as f64;
        let phase = if i == 0 { "down" } else { "move" };
        let t = if p < 0.25 {
            p / 0.25
        } else {
            0.85 + 0.15 * ((p - 0.25) / 0.75 * 4.0 * std::f64::consts::PI).cos()
        };
        let x = start[0] + (over_panel[0] - start[0]) * t;
        let y = start[1] + 40.0 * (p * 4.0 * std::f64::consts::PI).sin();
        events.push(json!({ "pen": phase, "point": [x, y], "pressure": 0.75 }));
    }
    events.push(json!({ "pen": "up" }));
    events.push(json!({ "pen": "leave" }));

    let fallback_down = monotonic_ns();
    let step_index = input.perform(Value::Array(events));
    let fallback_up = monotonic_ns();
    let times = input.trace_timestamps_ns(step_index);
    let down_ns = times.first().copied().unwrap_or(fallback_down);
    let up_ns = times
        .get(sample_count + 1)
        .or(times.last())
        .copied()
        .unwrap_or(fallback_up);
    let over_panel_ns = times
        .get(sample_count / 4)
        .copied()
        .unwrap_or(down_ns + (up_ns.saturating_sub(down_ns)) / 4);
    let after = wait_quiet(&app);
    let ui_during = app
        .window_frames()
        .iter()
        .filter(|f| f.presented_ns >= over_panel_ns && f.presented_ns <= up_ns)
        .count();
    let stats = after.stats.lock().unwrap();
    let presented: Vec<u64> = stats
        .presented
        .iter()
        .filter(|row| row[3] == 1 && row[1] >= down_ns && row[1] <= up_ns)
        .map(|row| row[1])
        .collect();
    let over_panel_frames = presented.iter().filter(|&&t| t >= over_panel_ns).count();
    let mut gaps_ms: Vec<f64> = presented
        .windows(2)
        .map(|w| (w[1].saturating_sub(w[0])) as f64 / 1e6)
        .collect();
    gaps_ms.sort_by(|a, b| a.total_cmp(b));
    let span_s = (presented.last().unwrap().saturating_sub(*presented.first().unwrap())) as f64 / 1e9;
    let moving_hz = (presented.len() - 1) as f64 / span_s;
    let gap_p99 = gaps_ms[((gaps_ms.len() - 1) as f64 * 0.99).round() as usize];
    let gap_max = *gaps_ms.last().unwrap();
    println!(
        "PANEL_CROSS scale={} moving_hz={:.1} gap_p99_ms={:.2} gap_max_ms={:.2} over_panel_frames={} ui_presents={} rev={}->{}",
        layout.scale,
        moving_hz,
        gap_p99,
        gap_max,
        over_panel_frames,
        ui_during,
        before.document_revision,
        after.document_revision,
    );
    drop(stats);
    app.close();
    input.finish();

    assert!(after.document_revision > before.document_revision, "stroke was cancelled instead of committing");
    assert!(over_panel_frames >= 60, "expected >= 60 canvas frames while over panel, got {over_panel_frames}");
    assert!(moving_hz >= 114.0, "moving_hz {moving_hz:.1} fell below 114 Hz across panel");
    assert!(within_two_periods(gap_p99), "gap_p99_ms {gap_p99:.2} exceeded two periods across panel");
    assert_eq!(ui_during, 0, "panel stole {ui_during} UI presents while the stroke crossed it");
}

pub fn run_native_l1a_workspace_motion(app_id: &str, launch_app: AppLauncher) {
    let mut input = RemoteInput::new().settle_ms(0).timeout_secs(120);
    let app = launch_app(app_id, [1100, 760]).unwrap();
    app.wait_configured(Duration::from_secs(30)).unwrap();

    let wait_quiet = |app: &GpuApp| {
        wait_owner_quiet(app, Duration::from_secs(30), Duration::from_millis(40))
            .expect("timed out waiting for idle canvas")
    };
    let ui_stats = |app: &GpuApp, begin_ns: u64, end_ns: u64| -> (f64, f64, f64, f64, usize) {
        let s = summarize_window_range(&app.window_frames(), begin_ns, end_ns);
        if s.frame_count < 3 {
            return (0.0, 999.0, 0.0, 0.0, s.frame_count);
        }
        (
            s.moving_hz,
            s.gap_p99_ms,
            s.input_to_present_p50_ms.unwrap_or(0.0),
            s.input_to_present_p99_ms.unwrap_or(0.0),
            s.frame_count,
        )
    };

    wait_quiet(&app);
    app.maximize();
    let max_deadline = Instant::now() + Duration::from_secs(10);
    while !app.layout().maximized && Instant::now() < max_deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    wait_quiet(&app);
    input.ready();
    let _ = input.perform(json!([{ "wait_ms": 150 }]));
    let theme = std::env::var("CAPY_NATIVE_TEST_THEME").unwrap_or_else(|_| "dark".into());
    let scale = app.layout().scale;

    app.clear_window_frames();
    app.clear_action_to_snapshot_ns();
    let grip = app.target_rect(TargetQuery::Grip(Panel::Layers)).expect("grip:layers");
    let before_place = app.query_owner().unwrap().placement_json;
    let area = app.query_owner().unwrap().work_area_logical;
    let start = [grip[0] as f64 + grip[2] as f64 * 0.25, grip[1] as f64 + grip[3] as f64 * 0.5];
    let float = [area[0] + area[2] * 0.5, area[1] + area[3] * 0.5];
    let radius = 0.1 * area[2].min(area[3]);
    let lerp = |a: [f64; 2], b: [f64; 2], t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    let mut drag_events = Vec::new();
    let n_drag = 300usize;
    for i in 0..=n_drag {
        let p = i as f64 / n_drag as f64;
        let pt = if p < 0.25 {
            lerp(start, float, p / 0.25)
        } else if p < 0.75 {
            let q = 2.0 * std::f64::consts::PI * (p - 0.25) / 0.5;
            [float[0] + radius * q.sin(), float[1] - radius * (1.0 - q.cos())]
        } else {
            lerp(float, start, (p - 0.75) / 0.25)
        };
        let phase = if i == 0 { "down" } else { "move" };
        drag_events.push(json!({ "touch": phase, "point": pt }));
    }
    drag_events.push(json!({ "touch": "up" }));
    let t0 = monotonic_ns();
    let _ = input.perform(Value::Array(drag_events));
    let t1 = monotonic_ns();
    wait_quiet(&app);
    let after_place = app.query_owner().unwrap().placement_json;
    let (drag_hz, drag_p99, drag_lat50, drag_lat99, drag_frames) = ui_stats(&app, t0, t1);
    println!(
        "L1A_PANEL_DRAG theme={theme} scale={scale} hz={drag_hz:.1} gap_p99_ms={drag_p99:.2} lat_p50_ms={drag_lat50:.2} lat_p99_ms={drag_lat99:.2} frames={drag_frames} restored={}",
        after_place == before_place
    );

    app.clear_window_frames();
    let edge = app.target_rect(TargetQuery::RightColumnEdge).expect("edge:right-column");
    let edge_start = [edge[0] as f64 + edge[2] as f64 * 0.5, edge[1] as f64 + edge[3] as f64 * 0.5];
    let mut edge_events = Vec::new();
    let n_edge = 300usize;
    for i in 0..=n_edge {
        let p = i as f64 / n_edge as f64;
        let pt = [edge_start[0] - 120.0 * (std::f64::consts::PI * p).sin(), edge_start[1]];
        let phase = if i == 0 { "down" } else { "move" };
        edge_events.push(json!({ "touch": phase, "point": pt }));
    }
    edge_events.push(json!({ "touch": "up" }));
    let e0 = monotonic_ns();
    let _ = input.perform(Value::Array(edge_events));
    let e1 = monotonic_ns();
    wait_quiet(&app);
    let (edge_hz, edge_p99, edge_lat50, edge_lat99, edge_frames) = ui_stats(&app, e0, e1);
    println!(
        "L1A_EDGE_RESIZE theme={theme} scale={scale} hz={edge_hz:.1} gap_p99_ms={edge_p99:.2} lat_p50_ms={edge_lat50:.2} lat_p99_ms={edge_lat99:.2} frames={edge_frames}"
    );

    let snap_lat_ms: Vec<f64> = app
        .action_to_snapshot_ns()
        .into_iter()
        .map(|ns| ns as f64 / 1e6)
        .collect();
    let snap_p50 = percentile(&snap_lat_ms, 0.5);
    let snap_p95 = percentile(&snap_lat_ms, 0.95);
    println!(
        "L1A_ACTION_TO_SNAPSHOT theme={theme} scale={scale} samples={} p50_ms={snap_p50:.3} p95_ms={snap_p95:.3}",
        snap_lat_ms.len()
    );

    app.clear_window_frames();
    let stall_t0 = monotonic_ns();
    for cycle in 0..6 {
        app.dispatch(UiAction::Invoke {
            command: CommandId::ZenMode,
        })
        .unwrap();
        for _ in 0..4 {
            app.inject_owner_stall_ms(20);
            std::thread::sleep(Duration::from_millis(22));
        }
        let _ = cycle;
    }
    let stall_t1 = monotonic_ns();
    wait_quiet(&app);
    if app.query_owner().unwrap().zen_mode {
        app.dispatch(UiAction::Invoke {
            command: CommandId::ZenMode,
        })
        .unwrap();
        wait_quiet(&app);
    }
    let (stall_hz, stall_p99, _, _, stall_frames) = ui_stats(&app, stall_t0, stall_t1);
    println!(
        "L1A_OWNER_STALL_20MS theme={theme} scale={scale} comp_hz={stall_hz:.1} gap_p99_ms={stall_p99:.2} frames={stall_frames}"
    );

    app.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
    app.dispatch(UiAction::SetBrushSize { value: 120.0 }).unwrap();
    app.dispatch(UiAction::SetZoom { zoom: 1.0 }).unwrap();
    let zen_before = wait_quiet(&app);
    let mut pen_events = Vec::new();
    let n_pen = 260usize;
    for i in 0..=n_pen {
        let p = i as f64 / n_pen as f64;
        let [fx, fy] = stroke_point(false, p, 1040.0);
        let pt = [area[0] + area[2] * fx, area[1] + area[3] * fy];
        let phase = if i == 0 { "down" } else { "move" };
        pen_events.push(json!({ "pen": phase, "point": pt, "pressure": 0.75 }));
    }
    pen_events.push(json!({ "pen": "up" }));
    pen_events.push(json!({ "pen": "leave" }));
    let zen_owner = app.owner.clone();
    let zen_toggles = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(180));
        let (tx, rx) = std::sync::mpsc::channel();
        zen_owner.send(layer_ui_owner::owner_state::OwnerMsg::Dispatch(
            UiAction::Invoke {
                command: CommandId::ZenMode,
            },
            tx,
        ));
        let _ = rx.recv();
        std::thread::sleep(Duration::from_millis(300));
        let (tx2, rx2) = std::sync::mpsc::channel();
        zen_owner.send(layer_ui_owner::owner_state::OwnerMsg::Dispatch(
            UiAction::Invoke {
                command: CommandId::ZenMode,
            },
            tx2,
        ));
        let _ = rx2.recv();
    });
    let z0 = monotonic_ns();
    let _ = input.perform(Value::Array(pen_events));
    let z1 = monotonic_ns();
    let _ = zen_toggles.join();
    let zen_after = wait_quiet(&app);
    let stats = zen_after.stats.lock().unwrap();
    let z_presented: Vec<u64> = stats
        .presented
        .iter()
        .filter(|row| row[3] == 1 && row[1] >= z0 && row[1] <= z1)
        .map(|row| row[1])
        .collect();
    let z_gaps: Vec<f64> = z_presented
        .windows(2)
        .map(|w| w[1].saturating_sub(w[0]) as f64 / 1e6)
        .collect();
    let z_span_s = z_presented
        .last()
        .zip(z_presented.first())
        .map(|(b, a)| b.saturating_sub(*a) as f64 / 1e9)
        .unwrap_or(1.0);
    let z_hz = (z_presented.len().saturating_sub(1)) as f64 / z_span_s.max(1e-6);
    let z_p99 = percentile(&z_gaps, 0.99);
    println!(
        "L1A_ZEN_PLUS_INK theme={theme} scale={scale} canvas_hz={z_hz:.1} gap_p99_ms={z_p99:.2} frames={} rev={}->{}",
        z_presented.len(),
        zen_before.document_revision,
        zen_after.document_revision
    );
    drop(stats);

    app.close();
    input.finish();

    assert_eq!(after_place, before_place, "Layers did not return to its starting dock");
    assert!(drag_hz >= 114.0, "panel drag hz {drag_hz:.1} < 114");
    assert!(within_two_periods(drag_p99), "panel drag gap p99 {drag_p99:.2} ms > two periods");
    assert!(edge_hz >= 114.0, "edge resize hz {edge_hz:.1} < 114");
    assert!(within_two_periods(edge_p99), "edge resize gap p99 {edge_p99:.2} ms > two periods");
    assert!(snap_p50 <= 2.0, "still action-to-snapshot p50 {snap_p50:.3} ms > 2 ms");
    assert!(stall_hz >= 114.0, "compositor hz under 20 ms owner stall {stall_hz:.1} < 114");
    assert!(within_two_periods(stall_p99), "compositor gap p99 under 20 ms owner stall {stall_p99:.2} ms > two periods");
    assert!(zen_after.document_revision > zen_before.document_revision, "Zen+Ink stroke did not commit");
    assert!(z_hz >= 114.0, "Zen+Ink canvas hz {z_hz:.1} < 114");
    assert!(within_two_periods(z_p99), "Zen+Ink canvas gap p99 {z_p99:.2} ms > two periods");
}

pub fn run_native_l1b_widgets_motion(app_id: &str, launch_app: AppLauncher) {
    let mut input = RemoteInput::new().settle_ms(0).timeout_secs(120);
    let app = launch_app(app_id, [1100, 760]).unwrap();
    app.wait_configured(Duration::from_secs(30)).unwrap();

    let wait_quiet = |app: &GpuApp| {
        wait_owner_quiet(app, Duration::from_secs(30), Duration::from_millis(40))
            .expect("timed out waiting for idle canvas")
    };
    let ui_stats = |app: &GpuApp, begin_ns: u64, end_ns: u64| -> (f64, f64, usize, usize) {
        let s = summarize_window_range(&app.window_frames(), begin_ns, end_ns);
        if s.frame_count < 3 {
            return (0.0, 999.0, s.frame_count, s.tagged_input_frames);
        }
        (s.moving_hz, s.gap_p99_ms, s.frame_count, s.tagged_input_frames)
    };

    wait_quiet(&app);
    app.maximize();
    let max_deadline = Instant::now() + Duration::from_secs(10);
    while !app.layout().maximized && Instant::now() < max_deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    wait_quiet(&app);
    input.ready();
    let _ = input.perform(json!([{ "wait_ms": 150 }]));
    let theme = std::env::var("CAPY_NATIVE_TEST_THEME").unwrap_or_else(|_| "dark".into());
    let scale = app.layout().scale;

    app.clear_window_frames();
    app.clear_action_to_snapshot_ns();
    let slider = app.target_rect(TargetQuery::SizeSlider).expect("slider:size");
    let vertical = slider[3] > slider[2];
    let sx = slider[0] as f64 + slider[2] as f64 * 0.5;
    let sy = slider[1] as f64 + slider[3] as f64 * 0.5;
    let span = if vertical {
        (slider[3] as f64 * 0.35).max(32.0)
    } else {
        (slider[2] as f64 * 0.45).clamp(24.0, 120.0)
    };
    let mut slider_events = Vec::new();
    for i in 0..=250 {
        let p = i as f64 / 250.0;
        let off = span * (std::f64::consts::PI * p).sin();
        let pt = if vertical { [sx, sy - off] } else { [sx + off, sy] };
        slider_events.push(json!({ "touch": if i == 0 { "down" } else { "move" }, "point": pt }));
    }
    slider_events.push(json!({ "touch": "up" }));
    let s0 = monotonic_ns();
    let _ = input.perform(Value::Array(slider_events));
    let s1 = monotonic_ns();
    wait_quiet(&app);
    let (sl_hz, sl_p99, sl_frames, sl_tagged) = ui_stats(&app, s0, s1);
    println!(
        "L1B_SLIDER theme={theme} scale={scale} hz={sl_hz:.1} gap_p99_ms={sl_p99:.2} frames={sl_frames} tagged={sl_tagged}"
    );

    app.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
    app.dispatch(UiAction::Customize {
        action: layer_ui::CustomizationAction::SetPanelVisible {
            panel: layer_ui::Panel::Brushes,
            visible: true,
        },
    })
    .unwrap();
    if let Some(snap) = app.shared.model.snapshot.load_full().as_ref()
        && let Some(group) = snap.layout.workspace.layout.panel_group(layer_ui::Panel::Brushes)
    {
        let _ = app.dispatch(UiAction::SelectPanelTab {
            group,
            panel: layer_ui::Panel::Brushes,
        });
    }
    wait_quiet(&app);
    app.clear_window_frames();
    let list = app.target_rect(TargetQuery::BrushesList).expect("list:brushes");
    let lx = list[0] as f64 + list[2] as f64 * 0.5;
    let ltop = list[1] as f64;
    let lh = list[3] as f64;
    let mut fling_events = Vec::new();
    for i in 0..=30 {
        let p = i as f64 / 30.0;
        fling_events.push(json!({
            "touch": if i == 0 { "down" } else { "move" },
            "point": [lx, ltop + lh * (0.75 - 0.5 * p)]
        }));
    }
    fling_events.push(json!({ "touch": "up" }));
    let f0 = monotonic_ns();
    let _ = input.perform(Value::Array(fling_events));
    std::thread::sleep(Duration::from_millis(500));
    let f1 = monotonic_ns();
    wait_quiet(&app);
    let (fl_hz, fl_p99, fl_frames, fl_tagged) = ui_stats(&app, f0, f1);
    println!(
        "L1B_SCROLL_FLING theme={theme} scale={scale} hz={fl_hz:.1} gap_p99_ms={fl_p99:.2} frames={fl_frames} tagged={fl_tagged}"
    );

    let frames_before_close = app.window_frames().len();
    app.close();
    input.finish();

    assert!(frames_before_close > 0, "expected non-empty window_frames");
    assert!(sl_tagged > 0, "slider drag produced no tagged window frames");
    assert!(sl_hz >= 114.0, "slider drag hz {sl_hz:.1} < 114");
    assert!(within_two_periods(sl_p99), "slider drag p99 {sl_p99:.2} ms > two periods");
    assert!(fl_frames >= 20, "scroll fling produced only {fl_frames} frames");
    assert!(fl_tagged > 0, "scroll fling produced no tagged window frames");
}

pub fn run_native_l1e_gpu_inventory_and_captures(launch_app: AppLauncher) {
    let mut input = RemoteInput::new().settle_ms(120).timeout_secs(30);
    let app = launch_app("art.capycanvas.L1eGpuCapture", [1200, 900]).unwrap();
    app.wait_configured(Duration::from_secs(20)).unwrap();

    let wait_quiet = |app: &GpuApp| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let Ok(q) = app.query_owner()
                && q.startup_complete
                && q.paint_ready
                && q.frames_idle
                && q.workspace_ready
                && !q.workspace_busy
                && !q.pending_document_edits
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(180));
    };

    wait_quiet(&app);
    app.maximize();
    let max_deadline = Instant::now() + Duration::from_secs(10);
    while !app.layout().maximized && Instant::now() < max_deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    wait_quiet(&app);
    input.ready();
    let _ = input.perform(json!([{ "wait_ms": 200 }]));

    let theme = std::env::var("CAPY_NATIVE_TEST_THEME").unwrap_or_else(|_| "dark".into());
    let scale = app.layout().scale.round().max(1.0) as i32;
    let out_dir = std::env::var("LAYER_NATIVE_CAPTURE_DIR")
        .unwrap_or_else(|_| "/mnt/localssd/capycanvas9-gpu-ui/captures/l1e-side-by-side".into());
    std::fs::create_dir_all(&out_dir).unwrap();

    for (ws_name, id) in [
        ("paint", None),
        ("photo", Some("builtin:workspace:photographer")),
    ] {
        if let Some(ws_id) = id {
            app.switch_workspace(ws_id).unwrap();
            wait_quiet(&app);
            let _ = input.perform(json!([{ "wait_ms": 200 }]));
        }
        let owner = app.query_owner().unwrap();
        let inv = app.query_inventory().expect("workspace inventory");
        for i in 0..4 {
            assert!(
                (inv.work_area[i] as f64 - owner.work_area_logical[i]).abs() <= 0.5,
                "GPU resolved work_area {:?} != owner work_area_logical {:?} on {ws_name}",
                inv.work_area,
                owner.work_area_logical
            );
        }
        let tag = format!("gpu-{ws_name}-{theme}-{scale}x");
        let camera_json = json!({
            "zoom": owner.camera_json["zoom"],
            "translation": owner.camera_json["translation"],
            "rotation": owner.camera_json["rotation"],
            "viewport": owner.camera_json["viewport"],
            "work_area": owner.camera_json["work_area"],
        });
        let mut doc = serde_json::to_value(&inv).unwrap();
        for (name, panel) in &inv.panels {
            let mut counts = std::collections::BTreeMap::new();
            for element in &panel.elements { *counts.entry(element.kind).or_insert(0usize) += 1; }
            doc["panels"][name]["counts"] = json!(counts);
            doc["panels"][name]["texts"] = json!(panel.elements.iter().filter_map(|e| e.text.as_deref()).collect::<Vec<_>>());
        }
        doc["camera"] = camera_json;
        let json_path = PathBuf::from(&out_dir).join(format!("{tag}.inventory.json"));
        std::fs::write(&json_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
        let _ = input.perform(json!([{ "capture": tag }]));
        println!(
            "L1E_GPU_INVENTORY tag={tag} work_area={:?} zoom={:.6} translation={} panels={}",
            owner.work_area_logical,
            owner.camera_zoom,
            owner.camera_json["translation"],
            inv.panels.len()
        );
    }

    app.close();
    input.finish();
}

pub fn run_native_hdr_picker_intensity_shape_and_input(launch_app: AppLauncher) {
    let mut input = RemoteInput::new().settle_ms(120).timeout_secs(20);
    let app = launch_app("art.capycanvas.gpu.HdrPicker", [1200, 900])
        .expect("launch layer-linux-gpu");
    app.wait_configured(Duration::from_secs(20)).unwrap();

    let wait_quiet = |app: &GpuApp| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let Ok(q) = app.query_owner()
                && q.startup_complete
                && q.paint_ready
                && q.frames_idle
                && q.workspace_ready
                && !q.workspace_busy
                && !q.pending_document_edits
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(140));
    };

    wait_quiet(&app);
    app.maximize();
    let max_deadline = Instant::now() + Duration::from_secs(10);
    while !app.layout().maximized && Instant::now() < max_deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    wait_quiet(&app);
    input.ready();
    let _ = input.perform(json!([{ "wait_ms": 150 }]));

    let theme = std::env::var("CAPY_NATIVE_TEST_THEME").unwrap_or_else(|_| "dark".into());
    let scale = app.layout().scale;
    let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let layout_sz = app.layout().logical_size();
    let viewport = [layout_sz[0] as f32, layout_sz[1] as f32];

    let mut fixture = layer_ui::WorkspaceState::default();
    fixture
        .layout
        .set_panel_visible(layer_ui::Panel::Color, true)
        .unwrap();
    fixture
        .layout
        .move_panel(
            viewport,
            layer_ui::Panel::Color,
            layer_ui::DockTarget::Float {
                position: [480.0, 120.0],
            },
        )
        .unwrap();
    for f in &mut fixture.layout.floating {
        if let layer_ui::DockNode::Tabs { panels, .. } = &f.root
            && panels.contains(&layer_ui::Panel::Color)
        {
            f.width = 280.0;
            f.height = Some(400.0);
        }
    }

    let ui_stats = |app: &GpuApp, begin_ns: u64, end_ns: u64| -> (f64, f64, usize, usize) {
        let s = summarize_window_range(&app.window_frames(), begin_ns, end_ns);
        if s.frame_count < 3 {
            return (0.0, 999.0, s.frame_count, s.tagged_input_frames);
        }
        (s.moving_hz, s.gap_p99_ms, s.frame_count, s.tagged_input_frames)
    };
    let mut timing_rows = Vec::new();

    for hdr in [false, true] {
        let depth = if hdr {
            layer_core::color::SampleDepth::F16
        } else {
            layer_core::color::SampleDepth::U8
        };
        let doc = layer_ui::NewDocumentOptions {
            extent: [256, 256],
            color: layer_core::color::DocumentColor {
                depth,
                ..Default::default()
            },
            ..Default::default()
        }
        .project(&loc)
        .unwrap();
        app.open_project(doc).unwrap();
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(fixture.clone()),
        })
        .unwrap();
        app.dispatch(UiAction::SetColor {
            rgba: [0.3, 0.7, 0.5, 1.0],
        })
        .unwrap();
        wait_quiet(&app);
        let _ = input.perform(json!([{ "wait_ms": 150 }]));

        let q0 = app.query_owner().unwrap();
        assert_eq!(q0.is_float_document, hdr);
        assert!(app.target_rect(TargetQuery::ColorWheel).is_some());
        assert_eq!(app.target_rect(TargetQuery::ColorHdrArc).is_some(), hdr);

        for shape in [
            layer_ui::ColorShape::Circle,
            layer_ui::ColorShape::Square,
            layer_ui::ColorShape::Triangle,
        ] {
            app.dispatch(UiAction::Color {
                action: layer_ui::ColorAction::Shape { shape },
            })
            .unwrap();
            wait_quiet(&app);
            let wheel = app.target_rect(TargetQuery::ColorWheel).expect("color:wheel");
            let g = layer_ui::ColorWheelGeometry::new(wheel[2]).unwrap();
            let p0 = g.hue_marker(20.0);
            let p1 = g.hue_marker(180.0);
            let _ = input.perform(json!([
                { "point": [wheel[0] + p0[0], wheel[1] + p0[1]] },
                { "down": true },
                { "point": [wheel[0] + p1[0], wheel[1] + p1[1]] },
                { "down": false },
                { "wait_ms": 80 }
            ]));
            wait_quiet(&app);
            let qs = app.query_owner().unwrap();
            assert_eq!(qs.color_shape, shape);
        }

        let mode = if hdr { "hdr" } else { "sdr" };
        app.dispatch(UiAction::Color {
            action: layer_ui::ColorAction::Shape {
                shape: layer_ui::ColorShape::Circle,
            },
        })
        .unwrap();
        wait_quiet(&app);
        app.clear_window_frames();
        let wheel = app.target_rect(TargetQuery::ColorWheel).expect("color:wheel");
        let g = layer_ui::ColorWheelGeometry::new(wheel[2]).unwrap();
        let mut wheel_events = Vec::with_capacity(184);
        for i in 0..=180 {
            let deg = (i as f32 / 180.0) * 350.0 + 5.0;
            let p = g.hue_marker(deg);
            let pt = [wheel[0] + p[0], wheel[1] + p[1]];
            if i == 0 {
                wheel_events.push(json!({ "point": pt }));
                wheel_events.push(json!({ "down": true }));
            } else {
                wheel_events.push(json!({ "point": pt }));
            }
        }
        wheel_events.push(json!({ "down": false }));
        let w0 = monotonic_ns();
        let _ = input.perform(Value::Array(wheel_events));
        let w1 = monotonic_ns();
        wait_quiet(&app);
        let (wheel_hz, wheel_p99, wheel_frames, wheel_tagged) = ui_stats(&app, w0, w1);
        println!(
            "L1C_PICKER_DRAG mode={mode} target=wheel theme={theme} scale={scale} hz={wheel_hz:.2} gap_p99_ms={wheel_p99:.2} frames={wheel_frames} tagged={wheel_tagged}"
        );
        timing_rows.push(json!({
            "mode": mode,
            "target": "wheel",
            "theme": theme,
            "scale": scale,
            "hz": wheel_hz,
            "gap_p99_ms": wheel_p99,
            "frames": wheel_frames,
            "tagged": wheel_tagged,
        }));

        if hdr {
            let stage = app.target_rect(TargetQuery::ColorHdrArc).expect("color:hdr-arc");
            let arc = layer_ui::HdrIntensityArc::new(stage[2]).unwrap();
            let locate = |ev: f32| {
                let p = arc.point((ev + 2.0) / 8.0);
                [stage[0] + p[0], stage[1] + p[1]]
            };
            app.clear_window_frames();
            let mut ev_events = Vec::with_capacity(184);
            for i in 0..=180 {
                let t = i as f32 / 180.0;
                let ev = -1.5 + 4.5 * (std::f32::consts::PI * t).sin();
                let pt = locate(ev);
                if i == 0 {
                    ev_events.push(json!({ "point": pt }));
                    ev_events.push(json!({ "down": true }));
                } else {
                    ev_events.push(json!({ "point": pt }));
                }
            }
            ev_events.push(json!({ "down": false }));
            let e0 = monotonic_ns();
            let _ = input.perform(Value::Array(ev_events));
            let e1 = monotonic_ns();
            wait_quiet(&app);
            let (ev_hz, ev_p99, ev_frames, ev_tagged) = ui_stats(&app, e0, e1);
            println!(
                "L1C_PICKER_DRAG mode=hdr target=ev-arc theme={theme} scale={scale} hz={ev_hz:.2} gap_p99_ms={ev_p99:.2} frames={ev_frames} tagged={ev_tagged}"
            );
            timing_rows.push(json!({
                "mode": "hdr",
                "target": "ev-arc",
                "theme": theme,
                "scale": scale,
                "hz": ev_hz,
                "gap_p99_ms": ev_p99,
                "frames": ev_frames,
                "tagged": ev_tagged,
            }));
            let _ = input.perform(json!([
                { "wait_ms": 400 },
                { "point": locate(0.0) },
                { "down": true },
                { "down": false },
                { "wait_ms": 60 },
                { "down": true },
                { "down": false },
                { "wait_ms": 100 }
            ]));
            wait_quiet(&app);

            let base = app.query_owner().unwrap().color_linear_srgb;
            let _ = input.perform(json!([
                { "point": locate(0.0) },
                { "down": true },
                { "point": locate(2.0) },
                { "down": false },
                { "wait_ms": 100 }
            ]));
            wait_quiet(&app);
            let q_hi = app.query_owner().unwrap();
            assert!(
                (q_hi.hdr_intensity - 2.0).abs() < 0.15,
                "HDR mouse drag expected ~2.0 EV, got {}",
                q_hi.hdr_intensity
            );
            if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
                let _ = input.perform(json!([{ "capture": format!("l1c-hdr-{theme}-{scale}x") }]));
            }
            let gain = q_hi.hdr_intensity.exp2();
            for c in 0..3 {
                assert!(
                    (q_hi.color_linear_srgb[c] - base[c] * gain).abs() < 0.05,
                    "HDR channel {c}: {} vs {}",
                    q_hi.color_linear_srgb[c],
                    base[c] * gain
                );
            }

            let _ = input.perform(json!([
                { "touch": "down", "point": locate(2.0) },
                { "touch": "move", "point": locate(1.0) },
                { "touch": "up" },
                { "wait_ms": 100 }
            ]));
            wait_quiet(&app);
            let q_touch = app.query_owner().unwrap();
            assert!(
                (q_touch.hdr_intensity - 1.0).abs() < 0.18,
                "HDR touch drag expected ~1.0 EV, got {}",
                q_touch.hdr_intensity
            );

            let _ = input.perform(json!([
                { "wait_ms": 400 },
                { "point": locate(3.0) },
                { "down": true },
                { "down": false },
                { "wait_ms": 60 },
                { "down": true },
                { "down": false },
                { "wait_ms": 100 }
            ]));
            wait_quiet(&app);
            let q_reset = app.query_owner().unwrap();
            assert!(
                q_reset.hdr_intensity.abs() < 0.01,
                "HDR arc double-click reset expected 0.0 EV, got {}",
                q_reset.hdr_intensity
            );
        }
    }

    app.dispatch(UiAction::Customize {
        action: layer_ui::CustomizationAction::SetPanelVisible {
            panel: layer_ui::Panel::Navigator,
            visible: true,
        },
    })
    .unwrap();
    app.dispatch(UiAction::SetZoom { zoom: 2.5 }).unwrap();
    wait_quiet(&app);
    let _ = input.perform(json!([{ "wait_ms": 150 }]));
    let nav_rect = app
        .target_rect(TargetQuery::NavigatorOverview)
        .expect("navigator:overview");
    let before_nav = app.query_owner().unwrap();
    assert!(
        before_nav.overviews_count >= 1,
        "live GPU Navigator overview not registered"
    );
    let nc = [
        nav_rect[0] + nav_rect[2] * 0.5,
        nav_rect[1] + nav_rect[3] * 0.5,
    ];
    let _ = input.perform(json!([
        { "point": nc },
        { "down": true },
        { "point": [nc[0] + 28.0, nc[1] + 18.0] },
        { "down": false },
        { "wait_ms": 120 }
    ]));
    wait_quiet(&app);
    let after_nav = app.query_owner().unwrap();
    if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
        let _ = input.perform(json!([{ "capture": format!("l1c-nav-{theme}-{scale}x") }]));
    }
    assert!(
        after_nav.camera_revision > before_nav.camera_revision
            && ((after_nav.camera_translation[0] - before_nav.camera_translation[0]).abs() > 1.0
                || (after_nav.camera_translation[1] - before_nav.camera_translation[1]).abs() > 1.0),
        "Navigator drag did not pan live camera: before={:?} after={:?}",
        before_nav.camera_translation,
        after_nav.camera_translation
    );
    println!(
        "L1C_HDR_NAV theme={theme} scale={scale} overviews={} cam_rev={}->{} cam_t={:?}->{:?}",
        after_nav.overviews_count,
        before_nav.camera_revision,
        after_nav.camera_revision,
        before_nav.camera_translation,
        after_nav.camera_translation
    );

    if let Some(dir) = std::env::var_os("LAYER_TEST_ARTIFACTS") {
        let dir = std::path::PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            dir.join("picker-drag-timing.json"),
            serde_json::to_string_pretty(&timing_rows).unwrap_or_default(),
        );
    }

    app.close();
    input.finish();
}

fn run_genuine_ibus_cjk_composition() -> Result<(String, String), String> {
    let runtime = std::env::var("XDG_RUNTIME_DIR")
        .or_else(|_| std::env::var("CAPY_STORAGE_DIR"))
        .unwrap_or_else(|_| ".".into());
    let addr_arg = format!("--address=unix:tmpdir={runtime}");
    let daemon = std::process::Command::new("ibus-daemon")
        .args(["--replace", "--panel=disable", addr_arg.as_str()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn ibus-daemon: {e}"))?;

    struct KillOnDrop(std::process::Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _guard = KillOnDrop(daemon);

    let deadline = Instant::now() + Duration::from_secs(6);
    let addr = loop {
        let out = std::process::Command::new("ibus")
            .arg("address")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .filter(|s| s.starts_with("unix:"));
        if let Some(a) = out {
            break a;
        }
        if Instant::now() >= deadline {
            return Err("timed out waiting for ibus address".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };

    pollster::block_on(async move {
        let zaddr: zbus::Address = addr
            .as_str()
            .try_into()
            .map_err(|e| format!("parse ibus addr: {e}"))?;
        let conn = zbus::connection::Builder::address(zaddr)
            .map_err(|e| format!("ibus builder: {e}"))?
            .build()
            .await
            .map_err(|e| format!("ibus connect: {e}"))?;
        let ibus_proxy = zbus::Proxy::new(
            &conn,
            "org.freedesktop.IBus",
            "/org/freedesktop/IBus",
            "org.freedesktop.IBus",
        )
        .await
        .map_err(|e| format!("ibus proxy: {e}"))?;
        let ic_path: zbus::zvariant::OwnedObjectPath = ibus_proxy
            .call("CreateInputContext", &("capy-canvas-l1d",))
            .await
            .map_err(|e| format!("CreateInputContext: {e}"))?;
        let ic_proxy = zbus::Proxy::new(
            &conn,
            "org.freedesktop.IBus",
            ic_path.as_str(),
            "org.freedesktop.IBus.InputContext",
        )
        .await
        .map_err(|e| format!("ic proxy: {e}"))?;
        let _: () = ic_proxy
            .call("SetCapabilities", &(0x01u32 | 0x08u32,))
            .await
            .map_err(|e| format!("SetCapabilities: {e}"))?;
        let _: () = ic_proxy
            .call("FocusIn", &())
            .await
            .map_err(|e| format!("FocusIn: {e}"))?;
        let _: () = ibus_proxy
            .call("SetGlobalEngine", &("anthy",))
            .await
            .map_err(|e| format!("SetGlobalEngine(anthy): {e}"))?;

        let mut preedit_stream = ic_proxy
            .receive_signal("UpdatePreeditText")
            .await
            .map_err(|e| format!("UpdatePreeditText signal: {e}"))?;
        let mut commit_stream = ic_proxy
            .receive_signal("CommitText")
            .await
            .map_err(|e| format!("CommitText signal: {e}"))?;

        let keys: [(u32, u32); 7] = [
            (0x006e, 49),
            (0x0069, 23),
            (0x0068, 35),
            (0x006f, 24),
            (0x006e, 49),
            (0x0020, 57),
            (0xff0d, 28),
        ];
        for (sym, code) in keys {
            let _: bool = ic_proxy
                .call("ProcessKeyEvent", &(sym, code, 0u32))
                .await
                .map_err(|e| format!("ProcessKeyEvent {sym:#x}: {e}"))?;
            let _: bool = ic_proxy
                .call("ProcessKeyEvent", &(sym, code, 1u32 << 30))
                .await
                .map_err(|e| format!("ProcessKeyEvent release {sym:#x}: {e}"))?;
        }

        let extract_cjk = |text: &str| -> Option<String> {
            for segment in text.split('"') {
                if segment
                    .chars()
                    .any(|c| ('\u{3040}'..='\u{9fff}').contains(&c))
                {
                    return Some(segment.to_owned());
                }
            }
            None
        };
        let extract_preedit_text = |msg: &zbus::Message| -> Option<String> {
            let (val, _cursor, _visible): (zbus::zvariant::OwnedValue, u32, bool) =
                msg.body().deserialize().ok()?;
            extract_cjk(&format!("{val:?}"))
        };
        let extract_commit_text = |msg: &zbus::Message| -> Option<String> {
            let val: zbus::zvariant::OwnedValue = msg.body().deserialize().ok()?;
            extract_cjk(&format!("{val:?}"))
        };

        let mut preedit = String::new();
        let mut committed = String::new();
        let wait_deadline = Instant::now() + Duration::from_secs(4);
        use futures_lite::StreamExt;
        while (preedit.is_empty() || committed.is_empty()) && Instant::now() < wait_deadline {
            if preedit.is_empty()
                && let Ok(Some(msg)) = futures_lite::future::or(
                    async { Ok::<_, ()>(preedit_stream.next().await) },
                    async {
                        async_io::Timer::after(Duration::from_millis(80)).await;
                        Err(())
                    },
                )
                .await
                && let Some(t) = extract_preedit_text(&msg)
            {
                preedit = t;
            }
            if committed.is_empty()
                && let Ok(Some(msg)) = futures_lite::future::or(
                    async { Ok::<_, ()>(commit_stream.next().await) },
                    async {
                        async_io::Timer::after(Duration::from_millis(80)).await;
                        Err(())
                    },
                )
                .await
                && let Some(t) = extract_commit_text(&msg)
            {
                committed = t;
            }
        }
        if preedit.is_empty() || committed.is_empty() {
            return Err(format!(
                "ibus-engine-anthy produced incomplete CJK composition: preedit={preedit:?} committed={committed:?}"
            ));
        }
        Ok((preedit, committed))
    })
}

fn wait_l1d_quiet(app: &GpuApp) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if let Ok(q) = app.query_owner()
            && q.startup_complete
            && q.frames_idle
            && !q.pending_document_edits
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn run_native_l1d_popup_ime_ibus_and_scrub(launch_app: AppLauncher) {
    let mut input = RemoteInput::new().settle_ms(0).timeout_secs(60);
    input.ready();

    let scale: u32 = std::env::var("LAYER_MOTION_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let theme = std::env::var("CAPY_NATIVE_TEST_THEME").unwrap_or_else(|_| "dark".into());
    let initial_logical = if scale >= 2 { [800, 500] } else { [1600, 1000] };

    let app = launch_app("art.capycanvas.L1dJourney", initial_logical).expect("launch");
    app.wait_configured(Duration::from_secs(15))
        .expect("configured");
    app.maximize();
    wait_l1d_quiet(&app);
    let _ = input.perform(json!([{ "wait_ms": 200 }]));
    wait_l1d_quiet(&app);

    let menu_rect = app.target_rect(TargetQuery::MainMenu).expect("menu:main target");
    let mc = [
        menu_rect[0] as f64 + menu_rect[2] as f64 * 0.5,
        menu_rect[1] as f64 + menu_rect[3] as f64 * 0.5,
    ];
    let sibling_rect = [layer_ui::ApplicationMenu::Edit, layer_ui::ApplicationMenu::View]
        .into_iter()
        .find_map(|m| app.target_rect(TargetQuery::Menu(m)));
    let mut popup_latencies_ms = Vec::new();
    let mut menu_phase_reports = Vec::new();
    for iter in 0..6 {
        let start_idx = app.window_frames().len();
        let before_press_ns = monotonic_ns();
        let step_idx = input.perform(json!([
            { "point": mc },
            { "down": true },
            { "wait_ms": 25 },
            { "down": false }
        ]));
        let trace = input.trace_timestamps_ns(step_idx);
        let press_ns = trace.get(1).copied().unwrap_or(before_press_ns);
        let capture_name = (iter == 0 && std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some())
            .then(|| format!("l1d-menu-{theme}-{scale}x"));
        let (presented_ns, motion) = drive_menu_phases(
            &app, &mut input, start_idx, press_ns, sibling_rect, capture_name.as_deref(), Duration::from_secs(5),
        ).unwrap_or_else(|e| panic!("{e} (iter {iter})"));
        let first_response_ms = (presented_ns.saturating_sub(press_ns)) as f64 / 1_000_000.0;
        popup_latencies_ms.push(first_response_ms);
        menu_phase_reports.push(menu_motion_json(first_response_ms, &motion));
    }

    let zen_rect = app.target_rect(TargetQuery::Zen).expect("zen target");
    let zc = [
        zen_rect[0] as f64 + zen_rect[2] as f64 * 0.5,
        zen_rect[1] as f64 + zen_rect[3] as f64 * 0.5,
    ];
    let _ = input.perform(json!([{ "point": zc }, { "wait_ms": 120 }]));
    let tip_deadline = Instant::now() + Duration::from_secs(5);
    while !app.tooltip_popup_mapped() {
        assert!(Instant::now() < tip_deadline, "xdg_popup tooltip did not map");
        std::thread::sleep(Duration::from_millis(5));
    }
    if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
        let _ = input.perform(json!([{ "capture": format!("l1d-tooltip-{theme}-{scale}x") }]));
    }
    let q_area = app.query_owner().unwrap().work_area_logical;
    let _ = input.perform(json!([
        { "point": [q_area[0] + q_area[2] * 0.5, q_area[1] + q_area[3] * 0.5] },
        { "wait_ms": 80 }
    ]));
    let tip_close = Instant::now() + Duration::from_secs(5);
    while app.tooltip_popup_mapped() {
        assert!(
            Instant::now() < tip_close,
            "xdg_popup tooltip did not dismiss on leave"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    let (ibus_preedit, ibus_commit) =
        run_genuine_ibus_cjk_composition().expect("genuine ibus-engine-anthy CJK composition");
    let first_layer_id = app.query_owner().unwrap().layer_labels[0].0;
    let row_rect = app
        .target_rect(TargetQuery::LayerRow(first_layer_id))
        .expect("first layer row target");
    let rc = [
        row_rect[0] as f64 + row_rect[2] as f64 * 0.55,
        row_rect[1] as f64 + row_rect[3] as f64 * 0.5,
    ];
    let _ = input.perform(json!([
        { "point": rc },
        { "down": true },
        { "wait_ms": 15 },
        { "down": false },
        { "wait_ms": 40 },
        { "down": true },
        { "wait_ms": 15 },
        { "down": false },
        { "wait_ms": 80 }
    ]));
    let rename_deadline = Instant::now() + Duration::from_secs(5);
    while app.query_rename_text().is_none() {
        assert!(
            Instant::now() < rename_deadline,
            "double-click on layer row did not activate inline rename"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    app.inject_ime(ctk::ImeEvent {
        preedit: Some(ibus_preedit.clone()),
        preedit_cursor: Some((0, ibus_preedit.len() as i32)),
        ..Default::default()
    });
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(app.query_rename_text().as_deref(), Some(ibus_preedit.as_str()));
    if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
        let _ = input.perform(json!([{ "capture": format!("l1d-rename-{theme}-{scale}x") }]));
    }
    app.inject_ime(ctk::ImeEvent {
        commit: Some(ibus_commit.clone()),
        ..Default::default()
    });
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(app.query_rename_text().as_deref(), Some(ibus_commit.as_str()));
    let _ = input.perform(json!([
        { "key": 0xff0d, "down": true },
        { "key": 0xff0d, "down": false },
        { "wait_ms": 100 }
    ]));
    wait_l1d_quiet(&app);
    let renamed = app.query_owner().unwrap().layer_labels[0].1.clone();
    assert_eq!(
        renamed, ibus_commit,
        "inline rename Enter did not commit genuine IBus CJK text"
    );

    app.dispatch(UiAction::Layer {
        action: layer_ui::LayerAction::BeginRename { id: first_layer_id },
    })
    .unwrap();
    let esc_deadline = Instant::now() + Duration::from_secs(5);
    while app.query_rename_text().is_none() {
        assert!(Instant::now() < esc_deadline, "BeginRename did not reopen");
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = input.perform(json!([
        { "key": 0x0078, "down": true },
        { "key": 0x0078, "down": false },
        { "key": 0xff1b, "down": true },
        { "key": 0xff1b, "down": false },
        { "wait_ms": 80 }
    ]));
    wait_l1d_quiet(&app);
    assert_eq!(
        app.query_owner().unwrap().layer_labels[0].1,
        ibus_commit,
        "Escape during inline rename must preserve original CJK name"
    );

    let curves_insert: UiAction = serde_json::from_value(json!({
        "type": "effect",
        "action": { "op": "insert", "effect": "curves" }
    }))
    .unwrap();
    app.dispatch(curves_insert).unwrap();
    wait_l1d_quiet(&app);
    let curve_layer = app
        .query_owner()
        .unwrap()
        .editing_layer
        .expect("curves editing layer");
    let scrub_start = monotonic_ns();
    for i in 0..45 {
        let y = 0.5 + 0.25 * (2.0 * std::f64::consts::PI * i as f64 / 45.0).sin();
        let phase = if i == 0 {
            "down"
        } else if i == 44 {
            "up"
        } else {
            "move"
        };
        let act: UiAction = serde_json::from_value(json!({
            "type": "effect",
            "action": {
                "op": "gesture",
                "phase": phase,
                "action": {
                    "op": "set",
                    "layer": curve_layer,
                    "key": "rgb",
                    "value": { "kind": "curve", "value": [[0, 0], [0.5, y], [1, 1]] }
                }
            }
        }))
        .unwrap();
        app.dispatch(act).unwrap();
        std::thread::sleep(Duration::from_millis(8));
    }
    wait_l1d_quiet(&app);
    let scrub_ms = (monotonic_ns().saturating_sub(scrub_start)) as f64 / 1_000_000.0;
    app.dispatch(UiAction::Layer {
        action: layer_ui::LayerAction::Delete { id: curve_layer },
    })
    .unwrap();
    wait_l1d_quiet(&app);

    let measure_scroll_cpu = |app: &GpuApp, input: &mut RemoteInput| -> f64 {
        let list = app.target_rect(TargetQuery::LayersList).expect("list:layers");
        let cx = list[0] as f64 + list[2] as f64 * 0.5;
        let cy = list[1] as f64 + list[3] as f64 * 0.5;
        let run_pass = |input: &mut RemoteInput| {
            let mut events = Vec::new();
            events.push(json!({ "point": [cx, cy] }));
            for i in 0..30 {
                let dir = if i < 15 { 1 } else { -1 };
                events.push(json!({ "wheel": [0, dir] }));
                events.push(json!({ "wait_ms": 10 }));
            }
            let _ = input.perform(Value::Array(events));
            std::thread::sleep(Duration::from_millis(80));
        };
        run_pass(input);
        app.clear_window_frames();
        run_pass(input);
        let mut cpus: Vec<f64> = app
            .window_frames()
            .into_iter()
            .map(|f| f.thread_cpu_ms)
            .collect();
        cpus.sort_by(|a, b| a.total_cmp(b));
        if cpus.is_empty() {
            0.0
        } else {
            cpus[cpus.len() / 2]
        }
    };
    for _ in 0..100 {
        app.dispatch(UiAction::Invoke {
            command: CommandId::AddLayer,
        })
        .unwrap();
    }
    wait_l1d_quiet(&app);
    let cpu_1x = measure_scroll_cpu(&app, &mut input);
    for _ in 0..900 {
        app.dispatch(UiAction::Invoke {
            command: CommandId::AddLayer,
        })
        .unwrap();
    }
    wait_l1d_quiet(&app);
    let cpu_10x = measure_scroll_cpu(&app, &mut input);
    let scale_ratio = if cpu_1x > 0.01 {
        cpu_10x / cpu_1x
    } else {
        1.0
    };

    let mut warm_popups = popup_latencies_ms[1..].to_vec();
    warm_popups.sort_by(|a, b| a.total_cmp(b));
    let popup_p50 = warm_popups[warm_popups.len() / 2];
    let popup_p99 = warm_popups[warm_popups.len() - 1];
    println!(
        "L1D_JOURNEY theme={theme} scale={scale} popup_cold_ms={:.2} popup_warm_p50_ms={:.2} popup_warm_p99_ms={:.2} menu_phases={} ibus_preedit={ibus_preedit} ibus_commit={ibus_commit} curves_scrub_ms={:.1} cpu_1x_ms={:.3} cpu_10x_ms={:.3} ratio_10x={:.2}x",
        popup_latencies_ms[0], popup_p50, popup_p99, json!(menu_phase_reports), scrub_ms, cpu_1x, cpu_10x, scale_ratio
    );
    assert!(
        scale_ratio <= 1.25 || cpu_10x <= 0.5,
        "10x UI scale CPU exceeded 1.25x: 1x={cpu_1x:.3} ms 10x={cpu_10x:.3} ms ratio={scale_ratio:.2}x"
    );

    app.close();
    input.finish();
}
