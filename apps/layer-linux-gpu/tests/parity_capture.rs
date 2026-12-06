use layer_core::DefaultBrushPreset;
use layer_ui::{CommandId, CustomizationAction, Panel, Theme, UiAction};
use layer_ui_app::TargetQuery;
use layer_ui_driver::protocol::{DriverInput, InputDriver, wait_owner_quiet};
use layer_ui_driver::remote_input::RemoteInput;
use layer_ui_owner::app::GpuApp;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[path = "../../../tools/visual/parity_journey.rs"]
mod parity_journey;
#[path = "parity_capture/foreground.rs"]
mod foreground;
use parity_journey::workspace::drawing_state;

fn perform_journey(input: &mut RemoteInput, events: &[parity_journey::Event]) {
    use parity_journey::Event::*;
    let events: Vec<_> = events.iter().map(|event| {
        let mut payload = match *event {
            Point(point) => DriverInput::PointerMove { point }, Button(down) | Secondary(down) => DriverInput::PointerButton { down },
            Key(keysym, down) => DriverInput::Key { keysym, down }, Wheel(delta) => DriverInput::Wheel { delta: [0, delta] }, Wait(ms) => DriverInput::WaitMs { ms },
        }.to_remote_json();
        if matches!(event, Secondary(_)) { payload["button"] = 273.into(); }
        payload
    }).collect();
    input.perform(events.into());
}

struct CaptureContext<'a> {
    app: &'a GpuApp,
    size: [u32; 2],
    scale: f64,
    helper: &'a Path,
    bus_addr: &'a str,
    out_dir: &'a Path,
    run_id: &'a str,
    theme: &'a str,
    fixture: &'a str,
    reduced_motion: bool,
    brush_preset: &'a str,
}

struct StateCapture<'a> {
    state: &'a str,
    opener_rect: Option<[f32; 4]>,
    popup_rect: Option<[f32; 4]>,
    rename_rect: Option<[f32; 4]>,
    target_rect: Option<[f32; 4]>,
    target_name: Option<&'a str>,
    point: Option<[f64; 2]>,
    rename_focused: Option<bool>,
    rename_editable: Option<bool>,
    step: &'a str,
    status: &'a str,
}

fn valid_rect_f32(rect: [f32; 4]) -> bool {
    rect.iter().all(|v| v.is_finite()) && rect[2] > 0.0 && rect[3] > 0.0
}

fn parse_size(raw: &str) -> [u32; 2] {
    let (w, h) = raw.split_once('x').expect("CAPY_PARITY_SIZE WIDTHxHEIGHT");
    [w.parse().expect("width"), h.parse().expect("height")]
}

fn parse_env_bool(key: &str, default: bool) -> bool {
    match std::env::var(key) {
        Ok(raw) => !matches!(raw.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no"),
        Err(_) => default,
    }
}

fn brush_preset_label(preset_id: u32) -> String {
    if preset_id == DefaultBrushPreset::GPen as u32 {
        "G-Pen".to_string()
    } else if preset_id == DefaultBrushPreset::Pencil as u32 {
        "Pencil".to_string()
    } else {
        format!("preset-{preset_id}")
    }
}

fn center(rect: [f32; 4]) -> [f64; 2] {
    [
        f64::from(rect[0] + rect[2] * 0.5),
        f64::from(rect[1] + rect[3] * 0.5),
    ]
}

fn quiet(app: &GpuApp) {
    let _ = wait_owner_quiet(app, Duration::from_secs(10), Duration::from_millis(100));
    std::thread::sleep(Duration::from_millis(300));
    app.sync_ui();
}

fn dump_a11y(helper: &Path, bus_addr: &str, out_path: &Path) -> bool {
    Command::new("/usr/bin/python3")
        .arg(helper)
        .args(["dump", &std::process::id().to_string()])
        .arg(out_path)
        .args(["--wait", "5.0"])
        .env("AT_SPI_BUS_ADDRESS", bus_addr)
        .status()
        .is_ok_and(|s| s.success())
}

fn rename_editor_state(helper: &Path, bus_addr: &str, target: &str) -> (Option<[f32; 4]>, bool, bool) {
    let output = Command::new("/usr/bin/python3").arg(helper)
        .args(["query", &std::process::id().to_string(), target, "--wait", "1.0"])
        .env("AT_SPI_BUS_ADDRESS", bus_addr).output();
    let Some(node) = output.ok().filter(|out| out.status.success())
        .and_then(|out| serde_json::from_slice::<serde_json::Value>(&out.stdout).ok())
        .filter(|node| node["found"] == true)
    else { return (None, false, false); };
    let rect = serde_json::from_value(node["bounds"].clone()).ok().filter(|r| valid_rect_f32(*r));
    (rect, node["focused"] == true, node["editable"] == true)
}

fn show_panel(app: &GpuApp, panel: Panel) -> bool {
    let panel_key = format!("{panel:?}");
    if app
        .query_inventory()
        .is_some_and(|inv| inv.panels.contains_key(&panel_key))
    {
        return true;
    }
    let group = app
        .shared
        .model
        .snapshot
        .load_full()
        .as_ref()
        .as_ref()
        .and_then(|snap| snap.layout.workspace.layout.panel_group(panel));
    if group.is_none() {
        let _ = app.dispatch(UiAction::Customize {
            action: CustomizationAction::SetPanelVisible { panel, visible: true },
        });
        quiet(app);
    }
    let group = app
        .shared
        .model
        .snapshot
        .load_full()
        .as_ref()
        .as_ref()
        .and_then(|snap| snap.layout.workspace.layout.panel_group(panel));
    if let Some(g) = group {
        let _ = app.dispatch(UiAction::SelectPanelTab { group: g, panel });
        quiet(app);
    }
    app.query_inventory()
        .is_some_and(|inv| inv.panels.contains_key(&panel_key))
}

fn find_layers_blend_rect(app: &GpuApp) -> Option<[f32; 4]> {
    app.target_rect(TargetQuery::LayerBlend).filter(|rect| valid_rect_f32(*rect))
}

fn active_layer_rect(app: &GpuApp, helper: &Path, bus_addr: &str, control: &str) -> Option<[f32; 4]> {
    let layer = app.query_owner().ok()?.editing_layer?;
    let id = match control {
        "row" => format!("author-id:layer-row-{layer}"),
        "name" | "rename" => format!("author-id:layer-{layer}-{control}"),
        _ => return None,
    };
    parity_journey::rect(helper, bus_addr, std::process::id(), &id).map(|r| r.map(|v| v as f32))
}

fn wait_for_mapped_popup(app: &GpuApp) -> Option<[f32; 4]> {
    let deadline = Instant::now() + Duration::from_millis(800);
    while Instant::now() < deadline {
        app.sync_ui();
        if app.menu_popup_mapped()
            && let Some(rect) = app.target_rect(TargetQuery::PopupMenu)
            && valid_rect_f32(rect)
        {
            return Some(rect);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    None
}

fn wait_for_rename_editor(
    app: &GpuApp,
    helper: &Path,
    bus_addr: &str,
) -> (Option<[f32; 4]>, bool, bool) {
    let Ok(owner) = app.query_owner() else { return (None, false, false); };
    let Some(id) = owner.editing_layer else { return (None, false, false); };
    let target = format!("author-id:layer-{id}-rename");
    let deadline = Instant::now() + Duration::from_millis(800);
    loop {
        app.sync_ui();
        let state = rename_editor_state(helper, bus_addr, &target);
        if (state.0.is_some() && state.1 && state.2) || Instant::now() >= deadline { return state; }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn move_neutral(app: &GpuApp, input: &mut RemoteInput) {
    let area = app
        .query_owner()
        .map(|q| q.work_area_logical)
        .unwrap_or([320.0, 60.0, 640.0, 680.0]);
    let pt = [area[0] + area[2] * 0.5, area[1] + area[3] * 0.5];
    InputDriver::perform(
        input,
        &[
            DriverInput::PointerMove { point: pt },
            DriverInput::WaitMs { ms: 160 },
        ],
    );
}

fn tap_escape(input: &mut RemoteInput) {
    InputDriver::perform(
        input,
        &[
            DriverInput::Key { keysym: 0xff1b, down: true },
            DriverInput::Key { keysym: 0xff1b, down: false },
            DriverInput::WaitMs { ms: 200 },
        ],
    );
}

fn capture_and_record(ctx: &CaptureContext<'_>, input: &mut RemoteInput, rec: &StateCapture<'_>) {
    assert_eq!(ctx.foreground(), foreground::State::Ready, "private window unavailable before {}", rec.state);
    InputDriver::perform(
        input,
        &[
            DriverInput::WaitMs { ms: 100 },
            DriverInput::Capture { name: rec.state.to_string() },
        ],
    );
    assert_eq!(ctx.foreground(), foreground::State::Ready, "private window unavailable during {}", rec.state);
    let cursor = ctx.app.applied_cursor().css_name();
    let menu_mapped = ctx.app.menu_popup_mapped();
    let tooltip_mapped = ctx.app.tooltip_popup_mapped();
    let inv = ctx.app.query_inventory();
    let inv_path = ctx.out_dir.join(format!("{}.inventory.json", rec.state));
    if let Some(ref inventory) = inv {
        std::fs::write(&inv_path, serde_json::to_vec(inventory).expect("serialize panel inventory")).expect("write panel inventory");
    }
    let a11y_path = ctx.out_dir.join(format!("{}.a11y.json", rec.state));
    let a11y_ok = dump_a11y(ctx.helper, ctx.bus_addr, &a11y_path);
    let layout = ctx.app.layout();
    let owner_q = ctx.app.query_owner().ok();
    let work_area = owner_q
        .as_ref()
        .map(|q| q.work_area_logical)
        .unwrap_or([0.0; 4]);
    let workspace_id = owner_q.as_ref().and_then(|q| q.workspace_id.as_deref());
    let editing_layer = owner_q.as_ref().and_then(|q| q.editing_layer);
    let layer_count = owner_q.as_ref().map_or(0, |q| q.layer_labels.len());
    let brush_preset_id = owner_q.as_ref().map_or(0, |q| q.active_brush_preset);
    let brush_diameter = owner_q.as_ref().map_or(0.0, |q| q.active_brush_diameter);
    let png = ctx.out_dir.join(format!("{}.png", rec.state));
    let panels: std::collections::BTreeMap<_,_> = inv.iter().flat_map(|i| &i.panels).map(|(k,p)| (k,p.rect)).collect();
    let mut meta = serde_json::json!({
        "run_id": ctx.run_id, "state": rec.state, "host": "gpu", "theme": ctx.theme,
        "scale": layout.scale, "logical_size": layout.logical_size(), "fixture": ctx.fixture,
        "reduced_motion": ctx.reduced_motion, "brush_preset": ctx.brush_preset,
        "brush_preset_id": brush_preset_id, "brush_diameter": brush_diameter,
        "workspace_id": workspace_id, "editing_layer": editing_layer, "layer_count": layer_count,
        "png": png.to_string_lossy(), "a11y": a11y_path.to_string_lossy(),
        "a11y_ok": a11y_ok, "inventory": inv_path.to_string_lossy(), "work_area": work_area, "panels": panels,
        "opener_rect": rec.opener_rect, "popup_rect": rec.popup_rect, "rename_rect": rec.rename_rect,
        "target_rect": rec.target_rect, "target_name": rec.target_name, "point": rec.point,
        "menu_popup_mapped": menu_mapped, "tooltip_popup_mapped": tooltip_mapped,
        "rename_focused": rec.rename_focused, "rename_editable": rec.rename_editable,
        "cursor": cursor, "cursor_source": "gpu_runtime_applied", "status": rec.status,
        "step": rec.step, "exists": png.is_file(),
    });
    if drawing_state(rec.state) {
        parity_journey::workspace::metadata(&mut meta, &drawing_view(ctx.app), rec.state, &a11y_path);
    }
    std::fs::write(ctx.out_dir.join(format!("{}.meta.json", rec.state)), meta.to_string()).expect("write capture metadata");
    let mut manifest = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(ctx.out_dir.join("manifest.jsonl"))
        .expect("open manifest");
    let _ = writeln!(manifest, "{meta}");
    let _ = manifest.flush();
}

#[test]
fn gpu_parity_helpers_validate_cursor_brush_and_bounds() {
    assert_eq!(parse_size("1440x900"), [1440, 900]);
    assert_eq!(brush_preset_label(DefaultBrushPreset::GPen as u32), "G-Pen");
    assert_eq!(brush_preset_label(DefaultBrushPreset::Pencil as u32), "Pencil");
    assert_eq!(ctk_scene::CursorIcon::Pointer.css_name(), "pointer");
    assert!(valid_rect_f32([10.0, 20.0, 100.0, 40.0]));
    assert!(!valid_rect_f32([10.0, 20.0, 0.0, 40.0]));
}

#[test]
fn inventory_report_preserves_measured_bounds_and_element_labels() {
    let rect = ctk_scene::Rect::new(12.5, 18.25, 94.5, 22.0);
    let mut inventory: layer_ui_app::WorkspaceInventory = serde_json::from_value(serde_json::json!({
        "viewport": [640.0, 480.0], "scale": 1.5, "work_area": rect.to_array(),
        "panels": {"Layers": {"panel": "Layers", "rect": rect.to_array(), "elements": []}},
    })).unwrap();
    let panel = inventory.panels.get_mut("Layers").unwrap();
    panel.record(layer_ui_app::ElementKind::ListRow, rect, Some("Ink \"blue\""));
    panel.record(layer_ui_app::ElementKind::CustomDrawing, rect, None);
    assert_eq!(serde_json::to_value(inventory).unwrap()["panels"]["Layers"], serde_json::json!({
        "panel": "Layers", "rect": rect.to_array(), "elements": [
            {"kind": "list_row", "rect": rect.to_array(), "text": "Ink \"blue\""},
            {"kind": "custom_drawing", "rect": rect.to_array()},
        ],
    }));
}

fn with_native_workspace(run: impl FnOnce(&CaptureContext<'_>, &mut RemoteInput, [u32; 2])) {
    let wayland = std::env::var("WAYLAND_DISPLAY").expect("WAYLAND_DISPLAY");
    assert!(wayland.starts_with("layer-bench-"), "expected isolated layer-bench-* display");
    let out_dir = PathBuf::from(
        std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").or_else(|| std::env::var_os("LAYER_NATIVE_INPUT_DIR")).expect("private native fixture directory"),
    );
    std::fs::create_dir_all(&out_dir).expect("create capture dir");

    let run_id = std::env::var("CAPY_PARITY_RUN_ID").unwrap_or_default();
    let theme_str = std::env::var("CAPY_PARITY_THEME").or_else(|_| std::env::var("CAPY_NATIVE_TEST_THEME")).unwrap_or_else(|_| "light".into());
    let theme = if theme_str == "dark" { Theme::Dark } else { Theme::Light };
    let reduced_motion = parse_env_bool("CAPY_PARITY_REDUCED_MOTION", true);
    let size = parse_size(
        &std::env::var("CAPY_PARITY_SIZE").unwrap_or_else(|_| "1280x800".into()),
    );
    let fixture = std::env::var("CAPY_PARITY_FIXTURE").unwrap_or_else(|_| "none".into());
    let a11y_helper = std::env::var_os("CAPY_PARITY_A11Y_HELPER").map(PathBuf::from).unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/visual/parity_a11y.py")
    });

    let mut guards = parity_journey::ChildGuard::default();
    let bus_addr = parity_journey::enable_atspi(&mut guards, &a11y_helper);

    let mut input = RemoteInput::new().settle_ms(30).timeout_secs(60);
    let app = layer_linux_gpu::launch_app("art.capycanvas.ParityGpu", size)
        .expect("launch GPU app");
    app.wait_configured(Duration::from_secs(20))
        .expect("wait configured");
    let resize = parity_journey::resize::Plan::requested();
    if resize.is_none() { app.maximize(); }
    wait_owner_quiet(&app, Duration::from_secs(60), Duration::from_millis(200))
        .expect("wait initial quiet");
    let _ = app.dispatch(UiAction::SetTheme { theme: Some(theme) });
    let _ = app.dispatch(UiAction::SystemMotionChanged { reduced: reduced_motion });
    if app
        .query_owner()
        .ok()
        .and_then(|q| q.workspace_id)
        .as_deref()
        != Some("builtin:workspace:illustrator")
    {
        let _ = app.switch_workspace("builtin:workspace:illustrator");
    }
    quiet(&app);

    InputDriver::ready(&input);
    InputDriver::perform(&mut input, &[DriverInput::WaitMs { ms: 200 }]);
    let phone = app.shared.model.snapshot.load_full().as_ref().as_ref().is_some_and(|snapshot| snapshot.phone_bar.is_some());

    if fixture != "none" && !fixture.is_empty() {
        app.open_photo(PathBuf::from(&fixture))
            .expect("open fixture photo");
        wait_owner_quiet(&app, Duration::from_secs(60), Duration::from_millis(150))
            .expect("wait photo quiet");
        if resize.is_none() && !phone { let _ = app.dispatch(UiAction::Invoke { command: CommandId::AddLayer }); }
        quiet(&app);
        let _ = app.dispatch(UiAction::Invoke { command: CommandId::FitCanvas });
        quiet(&app);
    }

    if resize.is_none() && !phone { let _ = app.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }); }
    quiet(&app);
    let brush_preset = app
        .query_owner()
        .ok()
        .map_or_else(|| "unknown".to_string(), |q| brush_preset_label(q.active_brush_preset));

    let matrix = std::env::var("CAPY_PARITY_STATES").is_ok_and(|raw| raw.split(',').any(drawing_state));
    if !matrix && !phone { assert!(show_panel(&app, Panel::Layers), "Layers panel not visible"); }
    let scale = std::env::var("CAPY_PARITY_SCALE").map_or(1.0, |s| s.parse().expect("expected monitor scale"));
    let ctx = CaptureContext {
        size,
        scale,
        app: &app,
        helper: &a11y_helper,
        bus_addr: &bus_addr,
        out_dir: &out_dir,
        run_id: &run_id,
        theme: &theme_str,
        fixture: &fixture,
        reduced_motion,
        brush_preset: &brush_preset,
    };

    if let Some(plan) = resize {
        let (_, id) = parity_journey::workspace::workspace();
        let button = ctx.a11y_rect(&format!("author-id:workspace-switch-{id}"));
        plan.run(&out_dir,std::process::id(),|| {
            let mut view = drawing_view(&app);
            let layout = app.layout();
            let inv = app.query_inventory().expect("mounted workspace");
            let presented = app.shared.telemetry.window_frames.lock().unwrap().last().map(|f| f.logical_size);
            if layout.activated && presented==Some(layout.logical_size()) && inv.viewport==layout.logical_size().map(|v|v as f32) {
                view["viewport"] = serde_json::json!(layout.logical_size());
            }
            view["scale"] = serde_json::json!(layout.scale);
            view["work_area"] = serde_json::json!(inv.work_area);
            view["workspace_buttons"] = serde_json::json!({id:button});
            view
        },|| app.observed_pointer().map(|p|p.map(f64::from)),|events| { input.perform(events); });
        app.close();
        InputDriver::finish(&input);
        return;
    }
    foreground::activate(|| ctx.foreground(), || {
        use parity_journey::Event::Key;
        perform_journey(&mut input, &[Key(0xffe9, true), Key(0xff1b, true), Key(0xff1b, false), Key(0xffe9, false)]);
    }, Duration::from_secs(5)).unwrap_or_else(|state| panic!("private Mutter window unavailable: {state:?}"));
    move_neutral(&app, &mut input);
    run(&ctx, &mut input, size);

    app.close();
    InputDriver::finish(&input);
}

impl CaptureContext<'_> {
    fn foreground(&self) -> foreground::State {
        let layout = self.app.layout();
        let geometry = (layout.configured && (layout.maximized || layout.fullscreen))
            .then_some((layout.logical_size(), layout.scale));
        let presented = self.app.shared.compositor.ui_clock.refresh().and_then(|_| {
            self.app.shared.telemetry.window_frames.lock().unwrap().last().map(|frame| frame.logical_size)
        });
        foreground::State::for_window(layout.activated, geometry, presented, (self.size, self.scale))
    }

    fn a11y_rect(&self, kind: &str) -> Option<[f64; 4]> {
        parity_journey::rect(self.helper, self.bus_addr, std::process::id(), kind)
    }
}

fn empty_layers_rail(ctx: &CaptureContext<'_>) -> Option<[f64; 4]> {
    let rail = ctx.a11y_rect("rail:Layers")?;
    let viewport = ctx.app.shared.ui.presented_hits().viewport?;
    let cx = (rail[0] + rail[2] * 0.5) as f32;
    let start = (rail[1] + rail[3]) as u32 + 4;
    let points: Vec<_> = (start..viewport.height as u32).step_by(24)
        .map(|y| [cx, y as f32]).collect();
    let hits = ctx.app.query_hits(points.clone());
    points.into_iter().zip(hits).find_map(|(point, hit)| {
        hit.is_some_and(|h| h.contains("CollapsedColumnBody"))
            .then_some([f64::from(point[0]) - 0.5, f64::from(point[1]) - 0.5, 1.0, 1.0])
    })
}

#[test]
#[ignore = "private Wayland display parity capture; invoke via tools/visual/parity.py"]
fn native_parity_capture() {
    with_native_workspace(capture_states);
}

fn drawing_view(app: &GpuApp) -> serde_json::Value {
    let snapshot = app.shared.model.snapshot.load_full();
    let panels = snapshot.as_ref().as_ref().into_iter().flat_map(|s| &s.layout.workspace.layout.panels);
    let mut tabs = serde_json::Map::new();
    let mut rails = serde_json::Map::new();
    for panel in panels.map(|p| p.id) {
        for (query, result) in [(TargetQuery::Tab(panel), &mut tabs), (TargetQuery::Collapsed(panel), &mut rails)] {
            if let Some(rect) = app.target_rect(query) { result.insert(format!("{panel:?}"),serde_json::json!(rect)); }
        }
    }
    serde_json::json!({"workspace_id":app.query_owner().ok().and_then(|q| q.workspace_id),
        "panels":app.query_inventory().map(|i| i.panels),"tabs":tabs,"rails":rails})
}

fn capture_states(ctx: &CaptureContext<'_>, input: &mut RemoteInput, size: [u32; 2]) {
    let app = ctx.app;
    let states_raw = std::env::var("CAPY_PARITY_STATES")
        .unwrap_or_else(|_| "default,hovered,pressed,blend-menu-open,rename-editor".into());
    let states: Vec<String> = states_raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let states = if states.iter().any(|state| drawing_state(state)) {
        let (_, id) = parity_journey::workspace::workspace();
        let current = app.query_owner().ok().and_then(|q| q.workspace_id);
        let button = (current.as_deref() != Some(id)).then(|| ctx.a11y_rect(&format!("author-id:workspace-switch-{id}"))).flatten();
        let view = parity_journey::workspace::switch(|| drawing_view(app), button, &mut |e| perform_journey(input,e));
        parity_journey::workspace::expand(states, &view)
    } else { states };
    for state in &states {
        match state.as_str() {
            name if drawing_state(name) => {
                if let Some((_, panel)) = name.split_once("-panel-") {
                    parity_journey::workspace::activate(panel, || drawing_view(app), &mut |e| perform_journey(input,e));
                }
                move_neutral(app,input);
                quiet(app);
                capture_and_record(ctx,input,&StateCapture {state, opener_rect:None, popup_rect:None,
                    rename_rect:None, target_rect:None, target_name:Some(name), point:None, rename_focused:None,
                    rename_editable:None, step:"observed drawing workspace", status:"captured"});
            }
            "default" => {
                move_neutral(app, input);
                let layers_rect = app
                    .query_inventory()
                    .and_then(|i| i.panels.get("Layers").map(|p| p.rect));
                capture_and_record(
                    ctx,
                    input,
                    &StateCapture {
                        state,
                        opener_rect: None,
                        popup_rect: None,
                        rename_rect: None,
                        target_rect: layers_rect,
                        target_name: Some("Layers"),
                        point: None,
                        rename_focused: None,
                        rename_editable: None,
                        step: "neutral pointer on matched fixture",
                        status: "captured",
                    },
                );
            }
            "hovered" | "hovered-layer-row" => {
                let target = if state == "hovered" {
                    find_layers_blend_rect(app).map(|r| (r, "Layer blend mode"))
                } else {
                    active_layer_rect(app, ctx.helper, ctx.bus_addr, "row").map(|r| (r, "Active layer row"))
                };
                if let Some((rect, name)) = target {
                    let pt = center(rect);
                    InputDriver::perform(
                        input,
                        &[
                            DriverInput::PointerMove { point: pt },
                            DriverInput::WaitMs { ms: 180 },
                        ],
                    );
                    app.sync_ui();
                    capture_and_record(
                        ctx,
                        input,
                        &StateCapture {
                            state,
                            opener_rect: None,
                            popup_rect: None,
                            rename_rect: None,
                            target_rect: Some(rect),
                            target_name: Some(name),
                            point: Some(pt),
                            rename_focused: None,
                            rename_editable: None,
                            step: "pointer hover on target control",
                            status: "captured",
                        },
                    );
                    move_neutral(app, input);
                } else {
                    capture_and_record(
                        ctx,
                        input,
                        &StateCapture {
                            state,
                            opener_rect: None,
                            popup_rect: None,
                            rename_rect: None,
                            target_rect: None,
                            target_name: None,
                            point: None,
                            rename_focused: None,
                            rename_editable: None,
                            step: "target control unavailable",
                            status: "skipped",
                        },
                    );
                }
            }
            "pressed" | "pressed-layer-row" => {
                let target = if state == "pressed" {
                    find_layers_blend_rect(app).map(|r| (r, "Layer blend mode"))
                } else {
                    active_layer_rect(app, ctx.helper, ctx.bus_addr, "row").map(|r| (r, "Active layer row"))
                };
                if let Some((rect, name)) = target {
                    let pt = center(rect);
                    InputDriver::perform(
                        input,
                        &[
                            DriverInput::PointerMove { point: pt },
                            DriverInput::WaitMs { ms: 140 },
                            DriverInput::PointerButton { down: true },
                            DriverInput::WaitMs { ms: 80 },
                        ],
                    );
                    app.sync_ui();
                    let popup_mapped = app.menu_popup_mapped();
                    let (status, step) = if !popup_mapped {
                        ("captured", "primary button held on target control with popup closed")
                    } else {
                        ("skipped", "popup mapped during held press; expected held button")
                    };
                    capture_and_record(
                        ctx,
                        input,
                        &StateCapture {
                            state,
                            opener_rect: None,
                            popup_rect: None,
                            rename_rect: None,
                            target_rect: Some(rect),
                            target_name: Some(name),
                            point: Some(pt),
                            rename_focused: None,
                            rename_editable: None,
                            step,
                            status,
                        },
                    );
                    InputDriver::perform(
                        input,
                        &[
                            DriverInput::PointerButton { down: false },
                            DriverInput::WaitMs { ms: 100 },
                        ],
                    );
                    app.sync_ui();
                    if app.menu_popup_mapped() {
                        tap_escape(input);
                    }
                    quiet(app);
                    move_neutral(app, input);
                } else {
                    capture_and_record(
                        ctx,
                        input,
                        &StateCapture {
                            state,
                            opener_rect: None,
                            popup_rect: None,
                            rename_rect: None,
                            target_rect: None,
                            target_name: None,
                            point: None,
                            rename_focused: None,
                            rename_editable: None,
                            step: "target control unavailable",
                            status: "skipped",
                        },
                    );
                }
            }
            "blend-menu-open" => {
                if let Some(opener_rect) = find_layers_blend_rect(app) {
                    let pt = center(opener_rect);
                    InputDriver::perform(
                        input,
                        &[
                            DriverInput::PointerMove { point: pt },
                            DriverInput::PointerButton { down: true },
                            DriverInput::WaitMs { ms: 50 },
                            DriverInput::PointerButton { down: false },
                            DriverInput::WaitMs { ms: 260 },
                        ],
                    );
                    let popup_rect = wait_for_mapped_popup(app);
                    let (status, step) = if popup_rect.is_some() {
                        ("captured", "verified mapped blend popup menu after clicking opener")
                    } else {
                        ("skipped", "Layers blend selector did not map popup menu")
                    };
                    capture_and_record(
                        ctx,
                        input,
                        &StateCapture {
                            state,
                            opener_rect: Some(opener_rect),
                            popup_rect,
                            rename_rect: None,
                            target_rect: popup_rect,
                            target_name: Some("Blend menu"),
                            point: Some(pt),
                            rename_focused: None,
                            rename_editable: None,
                            step,
                            status,
                        },
                    );
                    tap_escape(input);
                    quiet(app);
                    move_neutral(app, input);
                } else {
                    capture_and_record(
                        ctx,
                        input,
                        &StateCapture {
                            state,
                            opener_rect: None,
                            popup_rect: None,
                            rename_rect: None,
                            target_rect: None,
                            target_name: None,
                            point: None,
                            rename_focused: None,
                            rename_editable: None,
                            step: "Layers blend selector unavailable",
                            status: "skipped",
                        },
                    );
                }
            }
            "rename-editor" => {
                let label_rect = active_layer_rect(app, ctx.helper, ctx.bus_addr, "name");
                let mut pt = None;
                if let Some(rect) = label_rect {
                    let p = center(rect);
                    pt = Some(p);
                    InputDriver::perform(
                        input,
                        &[
                            DriverInput::PointerMove { point: p },
                            DriverInput::PointerButton { down: true },
                            DriverInput::WaitMs { ms: 30 },
                            DriverInput::PointerButton { down: false },
                            DriverInput::WaitMs { ms: 60 },
                            DriverInput::PointerButton { down: true },
                            DriverInput::WaitMs { ms: 30 },
                            DriverInput::PointerButton { down: false },
                            DriverInput::WaitMs { ms: 260 },
                        ],
                    );
                }
                let (rename_rect, focused, editable) =
                    wait_for_rename_editor(app, ctx.helper, ctx.bus_addr);
                let active = rename_rect.is_some() && focused && editable;
                let (status, step) = if active {
                    ("captured", "verified focused editable inline rename entry")
                } else {
                    ("skipped", "focused editable inline rename entry did not open")
                };
                capture_and_record(
                    ctx,
                    input,
                    &StateCapture {
                        state,
                        opener_rect: label_rect,
                        popup_rect: None,
                        rename_rect,
                        target_rect: rename_rect,
                        target_name: Some("Layer rename input"),
                        point: pt,
                        rename_focused: Some(focused),
                        rename_editable: Some(editable),
                        step,
                        status,
                    },
                );
                tap_escape(input);
                quiet(app);
                move_neutral(app, input);
            }
            other => {
                let query = |kind: &str| ctx.a11y_rect(kind);
                let native = |target| app.target_rect(target).map(|r| r.map(f64::from));
                let locate = |kind: &str| match kind {
                    "header-zen" => native(TargetQuery::Zen),
                    "dock-right-edge" => native(TargetQuery::RightColumnEdge),
                    "layers-grip" => native(TargetQuery::GroupGrip(Panel::Layers)),
                    "brushes-list" => native(TargetQuery::BrushesList),
                    "button:G-Pen" => query(kind).filter(|r| {
                        let p = [(r[0] + r[2] * 0.5) as f32, (r[1] + r[3] * 0.5) as f32];
                        let preset = format!("BrushPreset {{ id: {} }}", DefaultBrushPreset::GPen as u32);
                        app.query_hits(vec![p]).into_iter().next().flatten().is_some_and(|hit| {
                            hit.contains("ToolChoice") && hit.contains(&preset)
                        })
                    }),
                    "native-bubble" => {
                        let snapshot = app.shared.model.snapshot.load_full();
                        let snapshot = snapshot.as_ref().as_ref()?;
                        let bubble = snapshot.bubbles.iter().find(|b| b.view.preview == Some(DefaultBrushPreset::GPen as u32))?;
                        query(&format!("author-id:bubble-{}", bubble.view.id)).and_then(|_| native(TargetQuery::Bubble(bubble.view.id)))
                    },
                    "rail-empty:Layers" => empty_layers_rail(ctx),
                    kind if kind.starts_with("mounted-panel:") => app.query_inventory()?.panels.get(&kind[14..]).map(|p| p.rect.map(f64::from)),
                    "native-drawer" => {
                        let snapshot = app.shared.model.snapshot.load_full();
                        let snapshot = snapshot.as_ref().as_ref()?;
                        let group = snapshot.customization.column_drawers.iter().find_map(|drawer| match drawer.anchor {
                            layer_ui::DrawerAnchor::Column { group, origin: Panel::Layers, .. } => Some(group),
                            _ => None,
                        })?;
                        query(&format!("author-id:column-drawer-{group}"))
                    },
                    "button:Foreground color" => native(TargetQuery::ColorSlot(layer_ui::ColorSlot::Foreground)),
                    "horizontal-size" | "vertical-size" | "size-readout" => query(kind).filter(|r| {
                        let p = [(r[0] + r[2] * 0.5) as f32, (r[1] + r[3] * 0.5) as f32];
                        app.query_hits(vec![p]).into_iter().next().flatten().is_some_and(|hit| {
                            let h = hit.to_lowercase();
                            match kind {
                                "horizontal-size" => h.contains("toolsettings") && h.contains("size") && h.contains("slider"),
                                "vertical-size" => h.contains("toolbar") && h.contains("size") && h.contains("slider"),
                                _ => h.contains("toolsettings::numericreadout {") && h.contains("toolsetting(\"size\")"),
                            }
                        })
                    }),
                    kind if kind.starts_with("popup:") => query(kind).and_then(|_| app.menu_popup_mapped().then(|| native(TargetQuery::PopupMenu)).flatten()),
                    kind if kind.starts_with("tooltip:") => query(kind).and_then(|_| app.tooltip_popup_mapped().then(|| native(TargetQuery::PopupTooltip)).flatten()),
                    _ => query(kind),
                };
                let neutral = [f64::from(size[0]) * 0.5, f64::from(size[1]) * 0.5];
                let private_input = input.dir.clone();
                let journey = parity_journey::run(other, neutral, locate,
                    || app.query_owner().ok().map(|q| f64::from(q.active_brush_diameter)),
                    |kind| kind == "open-second" && parity_journey::second_fixture(ctx.fixture, &private_input).is_some_and(|path| app.open_photo(path).is_ok()),
                    |events| perform_journey(input, events))
                    .unwrap_or_else(|| panic!("Unsupported parity capture state for GPU driver: {other}"));
                let motion_observed = app.shared.model.snapshot.load_full().as_ref().as_ref().map(|snapshot| snapshot.settings.reduced_motion);
                capture_and_record(ctx, input, &StateCapture {
                    state, opener_rect: journey.opener.map(|r| r.map(|v| v as f32)), popup_rect: journey.popup.map(|r| r.map(|v| v as f32)),
                    rename_rect: None, target_rect: journey.target.map(|r| r.map(|v| v as f32)), target_name: Some(state), point: journey.point,
                    rename_focused: None, rename_editable: None,
                    step: if journey.observed { "native journey observed" } else { "required native observation unavailable" }, status: "captured",
                });
                journey.finish(|events| perform_journey(input, events));
                let restored = journey.before_value.and_then(|_| app.query_owner().ok().map(|q| f64::from(q.active_brush_diameter)));
                journey.write_observation(ctx.out_dir, state, motion_observed, restored);
            }
        }
    }
}

#[test]
#[ignore = "private Wayland display and AT-SPI; workspace-motion.sh gpu-wayland --native-test=native_collapsed_rail_drawer"]
fn native_collapsed_rail_drawer() {
    with_native_workspace(|ctx, input, _| {
        use parity_journey::{center, Event::{Point, Secondary, Wait}};
        let app = ctx.app;
        let layers_rail = ctx.a11y_rect("rail:Layers").expect("Layers rail");
        let rail_center = center(layers_rail);
        let click = |input: &mut RemoteInput, point| parity_journey::click(&mut |events| perform_journey(input, events), point);
        let snap = || app.shared.model.snapshot.load_full().as_ref().clone().expect("workspace snapshot");
        let initial = snap();
        let layout = &initial.layout.workspace.layout;
        let group = layout.panel_group(Panel::Layers).expect("Layers group");
        let column = layout.collapsed_column_for_group(group).expect("collapsed Layers column");
        assert!(!layout.column_stack(column).drawers);
        assert!(app.target_rect(TargetQuery::LayersList).is_some(), "expected projected Layers panel");
        click(input, rail_center);
        assert!(app.target_rect(TargetQuery::LayersList).is_none(), "Layers rail did not close the projected panel");

        let empty = empty_layers_rail(ctx).expect("empty collapsed rail");
        perform_journey(input, &[Point(center(empty)), Secondary(true), Wait(50), Secondary(false), Wait(300)]);
        let option = ctx.a11y_rect("drawer-setting-off").expect("unchecked Open individual panels menu item");
        assert!(app.menu_popup_mapped(), "column context popup did not map");
        click(input, center(option));
        assert!(snap().layout.workspace.layout.column_stack(column).drawers, "native option click did not enable individual panels");
        assert!(!app.menu_popup_mapped(), "column context popup remained mapped");
        click(input, rail_center);
        assert!(snap().customization.column_drawers.iter().any(|d| matches!(d.anchor,
            layer_ui::DrawerAnchor::Column { group: g, origin: Panel::Layers, .. } if g == group)),
            "first rail click after the native popup did not open the Layers drawer");
        let drawer_node = format!("author-id:column-drawer-{group}");
        assert!(ctx.a11y_rect(&drawer_node).is_some(), "open Layers drawer has no accessible bounds");
        assert!(app.target_rect(TargetQuery::DrawerGrip(Panel::Layers)).is_some(), "opened drawer has no grip");
        tap_escape(input);
        assert!(app.target_rect(TargetQuery::Drawer).is_none() && app.target_rect(TargetQuery::DrawerGrip(Panel::Layers)).is_none(),
            "Escape left the drawer visible");
        assert!(snap().customization.column_drawers.is_empty(), "Escape left the drawer open");
        assert!(ctx.a11y_rect(&drawer_node).is_none(), "Escape left the drawer accessible");
    });
}

#[test]
#[ignore = "native font controls; use the private parity harness"]
fn native_parity_font_reference() {
    use layer_ui_driver::golden::font_reference;
    font_reference::with_private_target(|out, run_id, theme, scale| {
        let app = layer_linux_gpu::launch_app("art.capycanvas.ParityFontReference", [320, 320]).unwrap();
        app.wait_configured(Duration::from_secs(20)).unwrap();
        font_reference::capture(out, run_id, theme, scale);
        app.close();
    });
}
