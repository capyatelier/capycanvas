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
            if start.elapsed() >= LANDS_WITHIN {
                let pointer = self.app.observed_pointer();
                let hit = pointer.map(|at| self.app.query_hits(vec![at]));
                panic!("{what}: the finger input did not land within {LANDS_WITHIN:?}, with no further input; \
                    ui presents {}, settled {}, menu popup {}, tooltip popup {}, popup frames {:?}, pointer {pointer:?} over {hit:?}, cursor {:?}",
                    self.app.ui_presents(), self.app.ui_settled(), self.app.menu_popup_mapped(), self.app.tooltip_popup_mapped(),
                    self.app.popup_frames().iter().rev().take(3).collect::<Vec<_>>(), self.app.applied_cursor());
            }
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

    fn trackpad_swipe(&mut self, step: [f64; 2], rest_ms: u64) -> (f32, usize) {
        const FINISH: u32 = 1;
        const FINGERS: u32 = 4;
        let [x, y, width, height] = self.query().work_area_logical;
        let mut events = vec![json!({ "point": [x + width * 0.5, y + height * 0.5] }), json!({ "wait_ms": 100 })];
        events.extend((0..16).map(|_| json!({ "scroll": [step[0], step[1], FINGERS] })));
        events.extend([json!({ "wait_ms": rest_ms }), json!({ "scroll": [0., 0., FINGERS | FINISH] })]);
        let from = self.query().camera_translation;
        self.input.perform(json!(events));
        let mut path = vec![self.query().camera_translation];
        let (lifted, mut moved) = (Instant::now(), Instant::now());
        while moved.elapsed() < Duration::from_millis(300) {
            assert!(lifted.elapsed() < Duration::from_secs(8), "the canvas never comes to rest: {path:?}");
            let at = self.query().camera_translation;
            if path.last() != Some(&at) { path.push(at); moved = Instant::now(); }
            std::thread::sleep(Duration::from_millis(2));
        }
        let to = path[path.len() - 1];
        ((to[0] - from[0]).hypot(to[1] - from[1]), path.len() - 1)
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

    fn press(&mut self, mouse: bool, point: [f64; 2]) {
        if mouse {
            self.input.perform(json!([{ "point": point }, { "wait_ms": 40 }, { "down": true }, { "wait_ms": 40 }, { "down": false }]));
        } else {
            self.tap(point);
        }
    }

    fn header_parts(&self, row: f64, kind: &str) -> Vec<(String, [f64; 2])> {
        let width = self.app.layout().logical_size()[0] as f32;
        let probes: Vec<_> = (0..(width / 2.0) as usize).map(|i| [i as f32 * 2.0, row as f32]).collect();
        let mut parts: Vec<(String, [f64; 2])> = Vec::new();
        for label in self.app.query_hits(probes).into_iter().flatten().filter(|label| label.contains(kind)) {
            let Some((part, rect)) = label.rsplit_once('[') else { continue };
            let rect: Vec<f32> = rect.trim_end_matches(']').split(',').filter_map(|v| v.trim().parse().ok()).collect();
            let id = part.split('"').nth(1).unwrap_or_default().to_string();
            if rect.len() == 4 && !parts.iter().any(|(known, _)| *known == id) {
                parts.push((id, center([rect[0], rect[1], rect[2], rect[3]])));
            }
        }
        parts
    }

    fn choice(&self, row: f64, id: &str) -> [f64; 2] {
        self.header_parts(row, "WorkspaceSwitch").into_iter().find(|(known, _)| known == id).unwrap_or_else(|| panic!("workspace choice {id}")).1
    }

    fn header_switcher(&mut self, outside: [f64; 2]) {
        let row = self.target(TargetQuery::Menu(ApplicationMenu::View))[1];
        let [(_, options)] = self.header_parts(row, "WorkspaceOptions")[..] else { panic!("one workspace options button") };
        let choices = self.header_parts(row, "WorkspaceSwitch");
        assert!(choices.len() >= 2, "two workspace choices: {choices:?}");
        let view = self.target(TargetQuery::Menu(ApplicationMenu::View));
        let file = self.target(TargetQuery::Menu(ApplicationMenu::File));
        for (mouse, device) in [(true, "mouse"), (false, "finger")] {
            let home = self.query().workspace_id.expect("an active workspace");
            let away = choices.iter().map(|(id, _)| id.clone()).find(|id| *id != home).unwrap();
            for id in [&away, &home] {
                let at = self.choice(row, id);
                self.press(mouse, at);
                self.lands(&format!("a {device} press on workspace choice {id} switches to it"), |app| app.query_owner().is_ok_and(|q| q.workspace_id.as_deref() == Some(id.as_str())));
                self.settle();
            }
            for (name, owner) in [("workspace options", options), ("View menu", view)] {
                self.press(mouse, owner);
                self.lands(&format!("a {device} press on the {name} button opens its menu"), GpuApp::menu_popup_mapped);
                self.settle();
                self.press(mouse, owner);
                self.lands(&format!("a {device} press on the {name} button closes its menu"), |app| !app.menu_popup_mapped());
                self.settle();
                self.press(mouse, owner);
                self.lands(&format!("a {device} press on the {name} button opens its menu again"), GpuApp::menu_popup_mapped);
                self.settle();
                self.press(mouse, outside);
                self.lands(&format!("a {device} press outside closes the {name} menu"), |app| !app.menu_popup_mapped());
                self.settle();
            }
            self.press(mouse, options);
            self.lands(&format!("a {device} press opens the workspace options again"), GpuApp::menu_popup_mapped);
            self.settle();
            let (id, at) = (&away, self.choice(row, &away));
            self.press(mouse, at);
            self.lands(&format!("a {device} press on workspace choice {id} beside the open options menu closes it"), |app| !app.menu_popup_mapped());
            self.settle();
            self.press(mouse, at);
            self.lands(&format!("the next {device} press on workspace choice {id} switches to it"), |app| app.query_owner().is_ok_and(|q| q.workspace_id.as_deref() == Some(id.as_str())));
            self.settle();
            let at = self.choice(row, &home);
            self.press(mouse, at);
            self.lands(&format!("a {device} press switches back to workspace {home}"), |app| app.query_owner().is_ok_and(|q| q.workspace_id.as_deref() == Some(home.as_str())));
            self.settle();
            self.press(mouse, file);
            self.lands(&format!("a {device} press on File opens it"), GpuApp::menu_popup_mapped);
            self.settle();
            self.press(mouse, view);
            if mouse {
                self.lands("a mouse press on View after hovering it from the open File menu closes the menu", |app| !app.menu_popup_mapped());
            } else {
                self.lands("a finger press on View beside the open File menu switches to it", GpuApp::menu_popup_mapped);
                self.settle();
                self.press(mouse, outside);
                self.lands("a finger press outside closes the switched menu", |app| !app.menu_popup_mapped());
            }
            self.settle();
        }
    }

    fn bubbles(&self) -> Vec<Value> {
        self.query().placement_json[3]["bubbles"].as_array().cloned().unwrap_or_default()
    }
}

fn open_drawing(launch_app: AppLauncher, app_id: &'static str) -> Smoke {
    let storage = std::env::var_os("CAPY_STORAGE_DIR").expect("a private storage folder");
    std::fs::create_dir_all(layer_ui_owner::StorageRoots::within(storage.as_ref()).workspaces()).unwrap();
    let app = launch_app(app_id, [1400, 900]).unwrap();
    app.wait_configured(Duration::from_secs(30)).unwrap();
    app.maximize();
    let smoke = Smoke { app, input: RemoteInput::new().settle_ms(0).timeout_secs(30) };
    let ready = Instant::now();
    while !smoke.app.query_owner().is_ok_and(|q| q.startup_complete && q.frames_rendered > 0 && q.workspace_ready && q.workspace_id.is_some() && !q.workspace_busy) {
        assert!(ready.elapsed() < Duration::from_secs(60), "startup");
        std::thread::sleep(Duration::from_millis(5));
    }
    smoke.app.dispatch(UiAction::Gallery { action: layer_ui::gallery::GalleryAction::CreateQuick { preset: None } }).unwrap();
    crate::protocol::wait_owner_idle_stepping(&smoke.app, Duration::from_secs(30),
        |q| q.paint_ready && smoke.app.target_rect(TargetQuery::MainMenu).is_some(), "opening the canvas", &|| {}).unwrap();
    smoke
}

pub fn run_native_trackpad_glide(launch_app: AppLauncher) {
    let mut smoke = open_drawing(launch_app, "art.capycanvas.TrackpadGlide");
    smoke.input.ready();
    smoke.app.dispatch(UiAction::SetZoom { zoom: smoke.query().camera_zoom * 4. }).unwrap();
    smoke.settle();
    let (fingers, steps) = smoke.trackpad_swipe([6., 8.], 150);
    eprintln!("trackpad-glide: fingers that rested before they lifted moved the canvas {fingers} px, and it took {steps} steps after that");
    assert!(fingers > 0. && steps == 0, "the canvas stays under fingers that rest before they lift");
    let (travel, steps) = smoke.trackpad_swipe([-6., -8.], 0);
    eprintln!("trackpad-glide: the same swipe without the rest moved the canvas {travel} px, with {steps} steps after the fingers lifted");
    assert!(travel > 1.5 * fingers && steps > 10, "the canvas glides on after the fingers lift");
    smoke.input.finish();
    smoke.app.close();
}

pub fn run_native_touch_delivery(launch_app: AppLauncher) {
    let mut smoke = open_drawing(launch_app, "art.capycanvas.TouchDelivery");
    smoke.app.dispatch(UiAction::Preferences { action: PreferenceAction::Edit { id: PreferenceId::FingerDrawing, value: PreferenceValue::Choice(1) } }).unwrap();
    smoke.input.ready();
    smoke.settle();

    let area = smoke.query().work_area_logical;
    let canvas = |x: f64, y: f64| [area[0] + area[2] * x, area[1] + area[3] * y];
    let revision = smoke.query().document_revision;
    smoke.drag(canvas(0.3, 0.6), canvas(0.5, 0.7));
    smoke.lands("a canvas stroke commits", |app| app.query_owner().is_ok_and(|q| q.document_revision != revision && !q.pending_document_edits));
    smoke.settle();

    let [x, y] = canvas(0.5, 0.5);
    smoke.app.dispatch(UiAction::SetRotation { rotation: 1.1 }).unwrap();
    smoke.app.dispatch(UiAction::SetZoom { zoom: smoke.query().camera_zoom * 4. }).unwrap();
    smoke.settle();
    let before = smoke.query();
    let shown = |smoke: &Smoke| {
        let image = smoke.app.readback_canvas().unwrap();
        let scale = image.width as f64 / smoke.app.layout().logical_size()[0] as f64;
        let [left, top, width, height] = area.map(|side| (side * scale) as usize);
        image.bytes.chunks_exact(image.stride as usize).skip(top).take(height)
            .flat_map(|row| &row[left * 4..(left + width) * 4]).copied().collect::<Vec<_>>()
    };
    let painted = shown(&smoke);
    for (from, to, angle) in [(100., 50., std::f32::consts::FRAC_PI_2), (50., 100., 1.1)] {
        smoke.input.perform(json!([
            { "touch": "down", "slot": 0, "point": [x - from, y] },
            { "touch": "down", "slot": 1, "point": [x + from, y] },
            { "touch": "move", "slot": 0, "point": [x - to, y] },
            { "touch": "move", "slot": 1, "point": [x + to, y] },
            { "touch": "up", "slot": 0 },
            { "touch": "up", "slot": 1 },
        ]));
        let after = crate::protocol::wait_owner_idle_stepping(&smoke.app, Duration::from_secs(2),
            |q| q.camera_json["rotation"] == json!(angle), "quick pinch did not settle", &|| {}).unwrap();
        if to > from {
            assert_eq!(after.camera_zoom, before.camera_zoom);
            assert_eq!(after.camera_translation, before.camera_translation);
        }
        assert_eq!(shown(&smoke) == painted, to > from, "the first quick pinch leaves the painted view and the second returns to it");
    }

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

    smoke.header_switcher(canvas(0.5, 0.5));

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
            let _ = smoke.app.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab, phase, position, viewport, velocity: None, drop_under: layer_ui::DropSurface::Canvas } });
        }
        if smoke.query().bubble_count == 1 { break; }
    }
    assert_eq!(smoke.query().bubble_count, 1, "a color bubble for the bubble menu and drag checks");
    smoke.settle();
    let id = smoke.bubbles()[0]["id"].as_u64().unwrap() as u32;
    let [left, top, _, height] = smoke.app.target_rect(TargetQuery::Bubble(id)).expect("the color bubble is on screen").map(f64::from);
    smoke.hold([left + 3.0, top + height * 0.5], 900);
    smoke.lands("holding the bubble's rim opens its menu", GpuApp::menu_popup_mapped);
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
