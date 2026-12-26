use crate::timing::{
    FrameInspection, StageTimingSummary, encode_stage_frames, summarize_window_frames,
    summarize_window_range,
};
use layer_canvas_host::timing::Stats;
use layer_ui::{CommandId, ContactPhase, UiAction};
use layer_ui_app::TargetQuery;
use ctk_runtime::state::{PopupFrameSample, WindowFrameSample};
use layer_ui_owner::app::GpuApp;
use layer_ui_owner::owner_state::OwnerQuery;
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub type AppLauncher = fn(&str, [u32; 2]) -> Result<GpuApp, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PenInputPhase {
    Down,
    Move,
    Up,
    Leave,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DriverInput {
    PointerMove {
        point: [f64; 2],
    },
    PointerButton {
        down: bool,
    },
    Touch {
        phase: ContactPhase,
        slot: Option<i32>,
        point: Option<[f64; 2]>,
    },
    Pen {
        phase: PenInputPhase,
        point: Option<[f64; 2]>,
        pressure: Option<f64>,
    },
    Wheel {
        delta: [i32; 2],
    },
    Key {
        keysym: u32,
        down: bool,
    },
    WaitMs {
        ms: u64,
    },
    Capture {
        name: String,
    },
}

impl DriverInput {
    pub fn to_remote_json(&self) -> Value {
        match self {
            Self::PointerMove { point } => json!({ "point": point }),
            Self::PointerButton { down } => json!({ "down": down }),
            Self::Touch { phase, slot, point } => {
                let phase_str = match phase {
                    ContactPhase::Down => "down",
                    ContactPhase::Move => "move",
                    ContactPhase::Up => "up",
                    ContactPhase::Cancel => "up",
                };
                let mut obj = serde_json::Map::new();
                obj.insert("touch".into(), json!(phase_str));
                if let Some(s) = slot {
                    obj.insert("slot".into(), json!(s));
                }
                if let Some(pt) = point {
                    obj.insert("point".into(), json!(pt));
                }
                Value::Object(obj)
            }
            Self::Pen {
                phase,
                point,
                pressure,
            } => {
                let phase_str = match phase {
                    PenInputPhase::Down => "down",
                    PenInputPhase::Move => "move",
                    PenInputPhase::Up => "up",
                    PenInputPhase::Leave => "leave",
                };
                let mut obj = serde_json::Map::new();
                obj.insert("pen".into(), json!(phase_str));
                if let Some(pt) = point {
                    obj.insert("point".into(), json!(pt));
                }
                if let Some(p) = pressure {
                    obj.insert("pressure".into(), json!(p));
                }
                Value::Object(obj)
            }
            Self::Wheel { delta } => json!({ "wheel": delta }),
            Self::Key { keysym, down } => json!({ "key": keysym, "down": down }),
            Self::WaitMs { ms } => json!({ "wait_ms": ms }),
            Self::Capture { name } => json!({ "capture": name }),
        }
    }
}

pub trait InputDriver {
    fn ready(&self) {}
    fn perform(&mut self, events: &[DriverInput]) -> Vec<u64>;
    fn finish(&self) {}
}

pub fn open_new_drawing(app: &GpuApp, timeout: Duration) -> Result<OwnerQuery, String> {
    use layer_ui::gallery::{GalleryAction, ScreenMode};
    let screen = || app.shared.model.snapshot.load().as_ref().as_ref().map(|snap| snap.gallery.screen);
    app.wait_configured(timeout)?;
    if !crate::wait::wait_until(timeout, &|| {}, || screen() == Some(ScreenMode::Gallery)
        && app.query_owner().is_ok_and(|q| q.startup_complete && q.workspace_ready && !q.workspace_busy)) {
        return Err("the launch gallery never opened".into());
    }
    app.dispatch(UiAction::Gallery { action: GalleryAction::CreateQuick { preset: None } })?;
    if !crate::wait::wait_until(timeout, &|| {}, || screen() == Some(ScreenMode::Canvas)) {
        return Err("a new drawing never left the gallery".into());
    }
    wait_owner_idle_stepping(app, timeout, |_| app.ui_settled(), "the new drawing never settled", &|| {})
}

const COMPILE_LIMIT: Duration = Duration::from_secs(240);

pub fn wait_owner_idle_stepping(app: &GpuApp, timeout: Duration, settled: impl Fn(&OwnerQuery) -> bool, timed_out: &str,
    step: &dyn Fn()) -> Result<OwnerQuery, String> {
    let mut polled = Instant::now();
    let (mut deadline, limit) = (polled + timeout, polled + timeout + COMPILE_LIMIT);
    app.sync_ui();
    loop {
        let query = app.query_owner()?;
        if let Some(error) = &query.host_error {
            return Err(error.clone());
        }
        let now = Instant::now();
        if query.compiling_shaders { deadline = (deadline + (now - polled)).min(limit); }
        polled = now;
        let idle = |query: &OwnerQuery| (query.frames_idle || query.only_moving_effects) && !query.pending_document_edits && !query.workspace_busy
            && !query.workspace_save_pending && !query.ui_snapshot_deferred && !query.thumbnails_pending
            && !query.navigator_resize_pending && settled(query);
        if idle(&query) && app.sync_compositor() {
            app.sync_ui();
            let flushed = app.query_owner()?;
            if idle(&flushed) { return Ok(flushed); }
        }
        if Instant::now() >= deadline {
            return Err(timed_out.into());
        }
        if !query.only_moving_effects || query.compiling_shaders || !app.ui_settled() { step(); }
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub fn wait_owner_quiet(
    app: &GpuApp,
    timeout: Duration,
    stable: Duration,
) -> Result<OwnerQuery, String> {
    let deadline = Instant::now() + timeout;
    let mut since = None;
    loop {
        let query = app.query_owner()?;
        if let Some(error) = &query.host_error {
            return Err(error.clone());
        }
        let quiet = query.frames_rendered > 0
            && query.startup_complete
            && query.paint_ready
            && query.frames_idle
            && query.workspace_ready
            && !query.workspace_busy
            && !query.pending_document_edits;
        if quiet {
            let start = *since.get_or_insert_with(Instant::now);
            if start.elapsed() >= stable {
                return Ok(query);
            }
        } else {
            since = None;
        }
        if Instant::now() >= deadline {
            return Err("Timed out waiting for quiet canvas".into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub struct JourneySession<I: InputDriver> {
    app: Option<GpuApp>,
    input: I,
    renderers: Vec<Arc<Mutex<Stats>>>,
    archived_window_frames: Vec<WindowFrameSample>,
    archived_popup_frames: Vec<PopupFrameSample>,
    archived_action_to_snapshot_ns: Vec<u64>,
    archived_ui_presents: u64,
    archived_swapchain_reconfigures: u64,
}

impl<I: InputDriver> JourneySession<I> {
    pub fn launch(
        app_id: &str,
        initial_size: [u32; 2],
        launcher: impl FnOnce(&str, [u32; 2]) -> Result<GpuApp, String>,
        input: I,
        configure_timeout: Duration,
    ) -> Result<Self, String> {
        let app = launcher(app_id, initial_size)?;
        app.wait_configured(configure_timeout)?;
        Ok(Self::from_parts(app, input))
    }

    pub fn from_parts(app: GpuApp, input: I) -> Self {
        let mut session = Self {
            app: Some(app),
            input,
            renderers: Vec::new(),
            archived_window_frames: Vec::new(),
            archived_popup_frames: Vec::new(),
            archived_action_to_snapshot_ns: Vec::new(),
            archived_ui_presents: 0,
            archived_swapchain_reconfigures: 0,
        };
        session.collect_renderer();
        session
    }

    pub fn app(&self) -> Result<&GpuApp, String> {
        match &self.app {
            Some(app) if app.is_open() => Ok(app),
            _ => Err("The app has no open window".into()),
        }
    }

    pub fn input(&self) -> &I {
        &self.input
    }

    pub fn input_mut(&mut self) -> &mut I {
        &mut self.input
    }

    pub fn query_owner(&mut self) -> Result<OwnerQuery, String> {
        let query = self.app()?.query_owner()?;
        self.register_stats(&query.stats);
        Ok(query)
    }

    pub fn target_rect(&self, target: TargetQuery) -> Result<Option<[f32; 4]>, String> {
        Ok(self.app()?.target_rect(target))
    }

    pub fn dispatch(&self, action: UiAction) -> Result<(), String> {
        self.app()?.dispatch(action)
    }

    pub fn dispatch_command(&self, command: CommandId) -> Result<(), String> {
        self.dispatch(UiAction::Invoke { command })
    }

    pub fn inject(&mut self, events: &[DriverInput]) -> Vec<u64> {
        self.input.perform(events)
    }

    pub fn wait_quiet(&mut self, timeout: Duration, stable: Duration) -> Result<OwnerQuery, String> {
        let app = self.app()?;
        let query = wait_owner_quiet(app, timeout, stable)?;
        self.register_stats(&query.stats);
        Ok(query)
    }

    pub fn clear_frames(&self) -> Result<(), String> {
        let app = self.app()?;
        app.clear_window_frames();
        app.clear_popup_frames();
        app.clear_action_to_snapshot_ns();
        Ok(())
    }

    pub fn collect_renderer(&mut self) {
        if let Ok(query) = self.app().and_then(GpuApp::query_owner) {
            self.register_stats(&query.stats);
        }
    }

    fn register_stats(&mut self, stats: &Arc<Mutex<Stats>>) {
        if !self.renderers.iter().any(|known| Arc::ptr_eq(known, stats)) {
            self.renderers.push(stats.clone());
        }
    }

    fn archive(&mut self) {
        self.collect_renderer();
        if let Some(app) = &self.app {
            let live_window = app.window_frames();
            if !live_window.is_empty() {
                self.archived_window_frames = live_window;
            }
            let live_popup = app.popup_frames();
            if !live_popup.is_empty() {
                self.archived_popup_frames = live_popup;
            }
            let live_snap = app.action_to_snapshot_ns();
            if !live_snap.is_empty() {
                self.archived_action_to_snapshot_ns = live_snap;
            }
            self.archived_ui_presents = app.ui_presents();
            self.archived_swapchain_reconfigures = app.swapchain_reconfigures();
        }
    }

    pub fn inspect_frames(&mut self) -> FrameInspection {
        self.collect_renderer();
        let (window_raw, popup_frames, action_to_snapshot_ns, ui_presents, swapchain_reconfigures) =
            match &self.app {
                Some(app) => (
                    app.window_frames(),
                    app.popup_frames(),
                    app.action_to_snapshot_ns(),
                    app.ui_presents(),
                    app.swapchain_reconfigures(),
                ),
                None => (
                    self.archived_window_frames.clone(),
                    self.archived_popup_frames.clone(),
                    self.archived_action_to_snapshot_ns.clone(),
                    self.archived_ui_presents,
                    self.archived_swapchain_reconfigures,
                ),
            };
        let mut canvas_presented: Vec<[u64; 4]> = self
            .renderers
            .iter()
            .flat_map(|stats| stats.lock().unwrap().presented.clone())
            .collect();
        canvas_presented.sort_by_key(|row| row[1]);
        let summary = summarize_window_frames(&window_raw);
        let window_frames = encode_stage_frames(&window_raw);
        FrameInspection {
            window_frames,
            summary,
            popup_frames,
            canvas_presented,
            action_to_snapshot_ns,
            ui_presents,
            swapchain_reconfigures,
        }
    }

    pub fn inspect_window_range(&self, begin_ns: u64, end_ns: u64) -> StageTimingSummary {
        let frames = match &self.app {
            Some(app) => app.window_frames(),
            None => self.archived_window_frames.clone(),
        };
        summarize_window_range(&frames, begin_ns, end_ns)
    }

    pub fn close(mut self) -> FrameInspection {
        self.archive();
        if let Some(app) = self.app.take() {
            app.close();
        }
        self.input.finish();
        self.inspect_frames()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_input_serializes_to_remote_input_wire_format() {
        assert_eq!(
            DriverInput::PointerMove { point: [12.5, 34.0] }.to_remote_json(),
            json!({ "point": [12.5, 34.0] })
        );
        assert_eq!(
            DriverInput::PointerButton { down: true }.to_remote_json(),
            json!({ "down": true })
        );
        assert_eq!(
            DriverInput::Touch {
                phase: ContactPhase::Down,
                slot: Some(1),
                point: Some([50.0, 60.0]),
            }
            .to_remote_json(),
            json!({ "touch": "down", "slot": 1, "point": [50.0, 60.0] })
        );
        assert_eq!(
            DriverInput::Pen {
                phase: PenInputPhase::Move,
                point: Some([100.0, 200.0]),
                pressure: Some(0.75),
            }
            .to_remote_json(),
            json!({ "pen": "move", "point": [100.0, 200.0], "pressure": 0.75 })
        );
        assert_eq!(
            DriverInput::Wheel { delta: [0, 1] }.to_remote_json(),
            json!({ "wheel": [0, 1] })
        );
        assert_eq!(
            DriverInput::Key {
                keysym: 0xff1b,
                down: true,
            }
            .to_remote_json(),
            json!({ "key": 0xff1b, "down": true })
        );
        assert_eq!(
            DriverInput::WaitMs { ms: 25 }.to_remote_json(),
            json!({ "wait_ms": 25 })
        );
        assert_eq!(
            DriverInput::Capture {
                name: "frame-0".into()
            }
            .to_remote_json(),
            json!({ "capture": "frame-0" })
        );
    }
}
