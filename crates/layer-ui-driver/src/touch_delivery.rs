use crate::protocol::AppLauncher;
use crate::remote_input::RemoteInput;
use layer_ui::{ApplicationMenu, BubbleAction, BubbleGrab, ContactPhase, PanelContent, Platform, PreferenceAction, PreferenceId, PreferenceValue, ToolbarControl, UiAction, WorkspacePreset};
use layer_ui_app::TargetQuery;
use layer_ui_owner::app::GpuApp;
use layer_ui_owner::OwnerQuery;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const LANDS_WITHIN: Duration = Duration::from_millis(500);

fn center(rect: [f32; 4]) -> [f64; 2] {
    [(rect[0] + rect[2] * 0.5) as f64, (rect[1] + rect[3] * 0.5) as f64]
}

struct Smoke {
    app: GpuApp,
    input: RemoteInput,
}

impl Smoke {
    fn query(&self) -> OwnerQuery {
        self.app.query_owner().expect("owner query")
    }

    fn lands(&self, what: &str, mut done: impl FnMut(&GpuApp) -> bool) {
        let start = Instant::now();
        while !done(&self.app) {
            assert!(start.elapsed() < LANDS_WITHIN, "{what}: the finger input did not land within {LANDS_WITHIN:?}, with no further input");
            std::thread::sleep(Duration::from_millis(2));
        }
        eprintln!("touch-delivery: {what} landed {:?} after the last finger event", start.elapsed());
    }

    fn settle(&mut self) {
        self.input.perform(json!([{ "wait_ms": 250 }]));
        let start = Instant::now();
        while !self.app.query_owner().is_ok_and(|q| q.frames_idle && !q.pending_document_edits && !q.workspace_busy) {
            assert!(start.elapsed() < Duration::from_secs(10), "the app did not settle");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn target(&self, target: TargetQuery) -> [f64; 2] {
        center(self.app.target_rect(target).unwrap_or_else(|| panic!("{target:?} is not on screen")))
    }

    fn tap(&mut self, point: [f64; 2]) {
        self.input.perform(json!([
            { "touch": "down", "point": point },
            { "wait_ms": 40 },
            { "touch": "up" },
        ]));
    }

    fn hold(&mut self, point: [f64; 2], ms: u64) {
        self.input.perform(json!([
            { "touch": "down", "point": point },
            { "wait_ms": ms },
            { "touch": "up" },
        ]));
    }

    fn drag(&mut self, from: [f64; 2], to: [f64; 2]) {
        let mut events = vec![json!({ "touch": "down", "point": from }), json!({ "wait_ms": 40 })];
        events.extend((1..=24).map(|step| {
            let t = step as f64 / 24.0;
            json!({ "touch": "move", "point": [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t] })
        }));
        events.push(json!({ "touch": "up" }));
        self.input.perform(json!(events));
    }

    fn pair_drag(&mut self, from: [f64; 2], to: [f64; 2]) {
        let at = |t: f64, side: f64| [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t + side * 30.0];
        let mut events = vec![
            json!({ "touch": "down", "slot": 0, "point": at(0.0, -1.0) }),
            json!({ "touch": "down", "slot": 1, "point": at(0.0, 1.0) }),
            json!({ "wait_ms": 40 }),
        ];
        for step in 1..=24 {
            let t = step as f64 / 24.0;
            events.push(json!({ "touch": "move", "slot": 0, "point": at(t, -1.0) }));
            events.push(json!({ "touch": "move", "slot": 1, "point": at(t, 1.0) }));
        }
        events.push(json!({ "touch": "up", "slot": 0 }));
        events.push(json!({ "touch": "up", "slot": 1 }));
        self.input.perform(json!(events));
    }

    fn bubbles(&self) -> Vec<Value> {
        self.query().placement_json[3]["bubbles"].as_array().cloned().unwrap_or_default()
    }
}

pub fn run_native_touch_delivery(launch_app: AppLauncher) {
    let app = launch_app("art.capycanvas.TouchDelivery", [1400, 900]).unwrap();
    app.wait_configured(Duration::from_secs(30)).unwrap();
    app.maximize();
    let mut smoke = Smoke { app, input: RemoteInput::new().settle_ms(0).timeout_secs(30) };
    let ready = Instant::now();
    while !smoke.app.query_owner().is_ok_and(|q| q.startup_complete && q.frames_rendered > 0 && q.workspace_ready && !q.workspace_busy) {
        assert!(ready.elapsed() < Duration::from_secs(60), "startup");
        std::thread::sleep(Duration::from_millis(5));
    }
    smoke.app.dispatch(UiAction::Preferences { action: PreferenceAction::Edit { id: PreferenceId::FingerDrawing, value: PreferenceValue::Choice(1) } }).unwrap();
    smoke.input.ready();
    smoke.settle();

    let area = smoke.query().work_area_logical;
    let canvas = |x: f64, y: f64| [area[0] + area[2] * x, area[1] + area[3] * y];
    let revision = smoke.query().document_revision;
    smoke.drag(canvas(0.3, 0.6), canvas(0.5, 0.7));
    smoke.lands("a canvas stroke commits", |app| app.query_owner().is_ok_and(|q| q.document_revision != revision && !q.pending_document_edits));
    smoke.settle();

    let zoom = smoke.query().camera_zoom;
    smoke.tap(smoke.target(TargetQuery::Menu(ApplicationMenu::View)));
    smoke.lands("the View header menu opens", GpuApp::menu_popup_mapped);
    smoke.settle();
    smoke.tap(smoke.target(TargetQuery::PopupRow("Zoom out")));
    smoke.lands("the Zoom out menu row zooms out", |app| app.query_owner().is_ok_and(|q| q.camera_zoom < zoom) && !app.menu_popup_mapped());
    smoke.settle();
    let zoom = smoke.query().camera_zoom;
    smoke.tap(smoke.target(TargetQuery::Menu(ApplicationMenu::View)));
    smoke.lands("the View header menu opens again", GpuApp::menu_popup_mapped);
    smoke.settle();
    smoke.tap(smoke.target(TargetQuery::PopupRow("Zoom in")));
    smoke.lands("the Zoom in menu row zooms in, not the row pressed before", |app| app.query_owner().is_ok_and(|q| q.camera_zoom > zoom) && !app.menu_popup_mapped());
    smoke.settle();

    let color = smoke.query().color_linear_srgb;
    smoke.tap(smoke.target(TargetQuery::ColorSwap));
    smoke.lands("the panel's swap colors button swaps", |app| app.query_owner().is_ok_and(|q| q.color_linear_srgb != color));
    smoke.settle();

    let viewport = smoke.app.layout().logical_size().map(|v| v as f32);
    let tiles = [WorkspacePreset::Painter, WorkspacePreset::Illustrator, WorkspacePreset::Photographer].into_iter()
        .flat_map(|preset| preset.layout(Platform::Gtk).panels)
        .filter_map(|panel| match panel.content {
            PanelContent::Toolbar { tiles, .. } => tiles.iter().find(|t| t.control == ToolbarControl::Color).map(|t| BubbleGrab::Tile { panel: panel.id, tile: t.id }),
            _ => None,
        });
    let at = canvas(0.5, 0.45).map(|v| v as f32);
    for grab in tiles {
        for (phase, position) in [(ContactPhase::Down, [at[0] - 300.0, at[1]]), (ContactPhase::Move, at), (ContactPhase::Up, at)] {
            let _ = smoke.app.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab, phase, position, viewport } });
        }
        if smoke.query().bubble_count == 1 { break; }
    }
    assert_eq!(smoke.query().bubble_count, 1, "a color bubble for the bubble menu and drag checks");
    smoke.settle();
    let id = smoke.bubbles()[0]["id"].as_u64().unwrap() as u32;
    smoke.hold(smoke.target(TargetQuery::Bubble(id)), 900);
    smoke.lands("holding the bubble opens its menu", GpuApp::menu_popup_mapped);
    smoke.settle();
    smoke.tap(smoke.target(TargetQuery::PopupRow("Palette")));
    smoke.lands("the bubble menu's Palette row turns on the palette, not the row pressed before", |app|
        app.query_owner().is_ok_and(|q| q.placement_json[3]["bubbles"][0]["options"]["palette"] == json!(true)));
    let options = &smoke.bubbles()[0]["options"];
    assert_eq!([&options["recent"], &options["pair"], &options["swap"]], [&json!(false); 3], "only the pressed row changes: {options}");
    smoke.settle();
    smoke.tap(canvas(0.15, 0.2));
    smoke.lands("a tap outside closes the bubble menu, which a toggled option keeps open", |app| !app.menu_popup_mapped());
    smoke.settle();

    let placed = smoke.bubbles()[0].clone();
    let from = smoke.target(TargetQuery::Bubble(id));
    smoke.pair_drag(from, [from[0] - 240.0, from[1] + 120.0]);
    smoke.lands("a two-finger bubble drag settles where the fingers lift", |app| app.query_owner().is_ok_and(|q| {
        let now = &q.placement_json[3]["bubbles"][0];
        now["offset"] != placed["offset"] || now["corner"] != placed["corner"]
    }));
    smoke.settle();
    let edge = smoke.app.layout().logical_size();
    let from = smoke.target(TargetQuery::Bubble(id));
    smoke.pair_drag(from, [edge[0] as f64 - 2.0, from[1]]);
    smoke.lands("dragging the bubble past the window edge puts it back", |app| app.query_owner().is_ok_and(|q| q.bubble_count == 0));

    smoke.input.finish();
    smoke.app.close();
}
