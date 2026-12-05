use atspi::proxy::bus::{BusProxy, StatusProxy};
use layer_core::DefaultBrushPreset;
use layer_ui::{CommandId, CustomizationAction, Panel, Theme, UiAction};
use layer_ui_app::{ElementKind, TargetQuery, WorkspaceInventory};
use layer_ui_driver::protocol::{DriverInput, InputDriver, wait_owner_quiet};
use layer_ui_driver::remote_input::RemoteInput;
use layer_ui_owner::app::GpuApp;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[path = "../../../tools/visual/parity_journey.rs"]
mod parity_journey;

struct ChildGuard(Vec<Child>);

impl ChildGuard {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn push(&mut self, child: Child) {
        self.0.push(child);
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        for child in self.0.iter_mut().rev() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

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

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_opt_str(value: Option<&str>) -> String {
    match value {
        Some(text) => json_escape(text),
        None => "null".to_string(),
    }
}

fn json_opt_bool(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "true",
        Some(false) => "false",
        None => "null",
    }
}

fn json_rect_f32(rect: [f32; 4]) -> String {
    format!("[{:.2}, {:.2}, {:.2}, {:.2}]", rect[0], rect[1], rect[2], rect[3])
}

fn json_opt_rect_f32(rect: Option<[f32; 4]>) -> String {
    match rect {
        Some(r) => json_rect_f32(r),
        None => "null".to_string(),
    }
}

fn json_opt_point(pt: Option<[f64; 2]>) -> String {
    match pt {
        Some([x, y]) => format!("[{x:.2}, {y:.2}]"),
        None => "null".to_string(),
    }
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

fn canonical_cursor_name(raw: &str) -> (&'static str, &'static str) {
    let cleaned = raw.trim().to_ascii_lowercase();
    let token = match cleaned.as_str() {
        "default" => Some("default"),
        "none" => Some("none"),
        "pointer" => Some("pointer"),
        "text" => Some("text"),
        "crosshair" => Some("crosshair"),
        "grab" => Some("grab"),
        "grabbing" => Some("grabbing"),
        "move" => Some("move"),
        "zoom-in" => Some("zoom-in"),
        "zoom-out" => Some("zoom-out"),
        "col-resize" => Some("col-resize"),
        "row-resize" => Some("row-resize"),
        "ew-resize" => Some("ew-resize"),
        "ns-resize" => Some("ns-resize"),
        "nwse-resize" => Some("nwse-resize"),
        "nesw-resize" => Some("nesw-resize"),
        "n-resize" => Some("n-resize"),
        "s-resize" => Some("s-resize"),
        "e-resize" => Some("e-resize"),
        "w-resize" => Some("w-resize"),
        "ne-resize" => Some("ne-resize"),
        "nw-resize" => Some("nw-resize"),
        "se-resize" => Some("se-resize"),
        "sw-resize" => Some("sw-resize"),
        "not-allowed" => Some("not-allowed"),
        "all-scroll" => Some("all-scroll"),
        "context-menu" => Some("context-menu"),
        "help" => Some("help"),
        "progress" => Some("progress"),
        "wait" => Some("wait"),
        "cell" => Some("cell"),
        "copy" => Some("copy"),
        "alias" => Some("alias"),
        "no-drop" => Some("no-drop"),
        _ => None,
    };
    match token {
        Some(name) => (name, "gpu_runtime_applied"),
        None => ("unavailable", "unavailable"),
    }
}

fn element_kind_str(kind: ElementKind) -> &'static str {
    match kind {
        ElementKind::TextRun => "text_run",
        ElementKind::Slider => "slider",
        ElementKind::Toggle => "toggle",
        ElementKind::Segmented => "segmented",
        ElementKind::MenuButton => "menu_button",
        ElementKind::Icon => "icon",
        ElementKind::ListRow => "list_row",
        ElementKind::Button => "button",
        ElementKind::CustomDrawing => "custom_drawing",
    }
}

fn serialize_inventory(inv: &WorkspaceInventory) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"viewport\":[{:.2},{:.2}],\"scale\":{:.2},\"work_area\":{},\"panels\":{{",
        inv.viewport[0],
        inv.viewport[1],
        inv.scale,
        json_rect_f32(inv.work_area)
    );
    for (p_idx, (name, panel)) in inv.panels.iter().enumerate() {
        if p_idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{}:{{\"panel\":{},\"rect\":{},\"elements\":[",
            json_escape(name),
            json_escape(&panel.panel),
            json_rect_f32(panel.rect)
        );
        for (e_idx, elem) in panel.elements.iter().enumerate() {
            if e_idx > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "{{\"kind\":{},\"rect\":{}",
                json_escape(element_kind_str(elem.kind)),
                json_rect_f32(elem.rect)
            );
            if let Some(text) = &elem.text {
                let _ = write!(out, ",\"text\":{}", json_escape(text));
            }
            out.push('}');
        }
        out.push_str("]}");
    }
    out.push_str("}}\n");
    out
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

fn enable_atspi(guards: &mut ChildGuard) -> String {
    let launcher = Command::new("/usr/libexec/at-spi-bus-launcher")
        .arg("--launch-immediately")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn at-spi-bus-launcher");
    guards.push(launcher);

    let address = pollster::block_on(async {
        let session = zbus::Connection::session()
            .await
            .expect("private session bus");
        let status = StatusProxy::new(&session)
            .await
            .expect("AT-SPI status proxy");
        let start = Instant::now();
        loop {
            if status.set_is_enabled(true).await.is_ok()
                && status.set_screen_reader_enabled(true).await.is_ok()
            {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(8), "AT-SPI bus not ready");
            std::thread::sleep(Duration::from_millis(25));
        }
        BusProxy::new(&session)
            .await
            .expect("AT-SPI bus proxy")
            .get_address()
            .await
            .expect("AT-SPI bus address")
    });

    let registry = Command::new("/usr/libexec/at-spi2-registryd")
        .env("AT_SPI_BUS_ADDRESS", &address)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn at-spi2-registryd");
    guards.push(registry);
    address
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

fn query_a11y_focused_editable(helper: &Path, bus_addr: &str, target: &str) -> (bool, bool) {
    let Ok(output) = Command::new("/usr/bin/python3")
        .arg(helper)
        .args(["query", &std::process::id().to_string(), target, "--wait", "1.0"])
        .env("AT_SPI_BUS_ADDRESS", bus_addr)
        .output()
    else {
        return (false, false);
    };
    if !output.status.success() {
        return (false, false);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let focused = text.contains("\"focused\": true");
    let editable = text.contains("\"editable\": true");
    (focused, editable)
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
    if let Some(rect) = app.target_rect(TargetQuery::LayerBlend)
        && valid_rect_f32(rect)
    {
        return Some(rect);
    }
    let inv = app.query_inventory()?;
    let layers = inv.panels.get("Layers")?;
    layers
        .elements
        .iter()
        .find(|e| e.kind == ElementKind::MenuButton && valid_rect_f32(e.rect))
        .map(|e| e.rect)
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
    while Instant::now() < deadline {
        app.sync_ui();
        if app.query_rename_text().is_some()
            && let Some(rect) = active_layer_rect(app, helper, bus_addr, "rename")
        {
            let (focused, editable) = query_a11y_focused_editable(helper, bus_addr, &target);
            if focused && editable { return (Some(rect), true, true); }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let rect = active_layer_rect(app, helper, bus_addr, "rename");
    let (focused, editable) = query_a11y_focused_editable(helper, bus_addr, &target);
    (rect, focused, editable)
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
    InputDriver::perform(
        input,
        &[
            DriverInput::WaitMs { ms: 100 },
            DriverInput::Capture { name: rec.state.to_string() },
        ],
    );
    let (cursor, cursor_source) = canonical_cursor_name(ctx.app.applied_cursor().css_name());
    let menu_mapped = ctx.app.menu_popup_mapped();
    let tooltip_mapped = ctx.app.tooltip_popup_mapped();
    let inv = ctx.app.query_inventory();
    let inv_path = ctx.out_dir.join(format!("{}.inventory.json", rec.state));
    if let Some(ref inventory) = inv {
        let _ = std::fs::write(&inv_path, serialize_inventory(inventory));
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
    let layers_rect = inv
        .as_ref()
        .and_then(|i| i.panels.get("Layers"))
        .map(|p| p.rect);
    let png = ctx.out_dir.join(format!("{}.png", rec.state));
    let panels_json = match layers_rect {
        Some(rect) => format!("{{\"Layers\":{}}}", json_rect_f32(rect)),
        None => "{}".to_string(),
    };
    let editing_json = editing_layer.map_or_else(|| "null".to_string(), |id| id.to_string());
    let meta = format!(
        "{{\"run_id\":{},\"state\":{},\"host\":\"gpu\",\"theme\":{},\"scale\":{:.2},\
         \"logical_size\":[{},{}],\"fixture\":{},\"reduced_motion\":{},\
         \"brush_preset\":{},\"brush_preset_id\":{},\"brush_diameter\":{:.2},\
         \"workspace_id\":{},\"editing_layer\":{},\"layer_count\":{},\
         \"png\":{},\"a11y\":{},\"a11y_ok\":{},\"inventory\":{},\
         \"work_area\":[{:.2},{:.2},{:.2},{:.2}],\"panels\":{},\
         \"opener_rect\":{},\"popup_rect\":{},\"rename_rect\":{},\
         \"target_rect\":{},\"target_name\":{},\"point\":{},\
         \"menu_popup_mapped\":{},\"tooltip_popup_mapped\":{},\
         \"rename_focused\":{},\"rename_editable\":{},\
         \"cursor\":{},\"cursor_source\":{},\"status\":{},\"step\":{},\"exists\":{}}}",
        json_escape(ctx.run_id),
        json_escape(rec.state),
        json_escape(ctx.theme),
        layout.scale,
        layout.logical_size[0],
        layout.logical_size[1],
        json_escape(ctx.fixture),
        ctx.reduced_motion,
        json_escape(ctx.brush_preset),
        brush_preset_id,
        brush_diameter,
        json_opt_str(workspace_id),
        editing_json,
        layer_count,
        json_escape(&png.to_string_lossy()),
        json_escape(&a11y_path.to_string_lossy()),
        a11y_ok,
        json_escape(&inv_path.to_string_lossy()),
        work_area[0],
        work_area[1],
        work_area[2],
        work_area[3],
        panels_json,
        json_opt_rect_f32(rec.opener_rect),
        json_opt_rect_f32(rec.popup_rect),
        json_opt_rect_f32(rec.rename_rect),
        json_opt_rect_f32(rec.target_rect),
        json_opt_str(rec.target_name),
        json_opt_point(rec.point),
        menu_mapped,
        tooltip_mapped,
        json_opt_bool(rec.rename_focused),
        json_opt_bool(rec.rename_editable),
        json_escape(cursor),
        json_escape(cursor_source),
        json_escape(rec.status),
        json_escape(rec.step),
        png.is_file(),
    );
    let _ = std::fs::write(
        ctx.out_dir.join(format!("{}.meta.json", rec.state)),
        format!("{meta}\n"),
    );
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
    assert_eq!(
        canonical_cursor_name("pointer"),
        ("pointer", "gpu_runtime_applied")
    );
    assert_eq!(
        canonical_cursor_name("unknown"),
        ("unavailable", "unavailable")
    );
    assert!(valid_rect_f32([10.0, 20.0, 100.0, 40.0]));
    assert!(!valid_rect_f32([10.0, 20.0, 0.0, 40.0]));
}

#[test]
#[ignore = "private Wayland display parity capture; invoke via tools/visual/parity.py"]
fn native_parity_capture() {
    let wayland = std::env::var("WAYLAND_DISPLAY").expect("WAYLAND_DISPLAY");
    assert!(wayland.starts_with("layer-bench-"), "expected isolated layer-bench-* display");
    let out_dir = PathBuf::from(
        std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").expect("LAYER_NATIVE_CAPTURE_DIR"),
    );
    std::fs::create_dir_all(&out_dir).expect("create capture dir");

    let run_id = std::env::var("CAPY_PARITY_RUN_ID").unwrap_or_default();
    let theme_str = std::env::var("CAPY_PARITY_THEME").unwrap_or_else(|_| "light".into());
    let theme = if theme_str == "dark" { Theme::Dark } else { Theme::Light };
    let reduced_motion = parse_env_bool("CAPY_PARITY_REDUCED_MOTION", true);
    let size = parse_size(
        &std::env::var("CAPY_PARITY_SIZE").unwrap_or_else(|_| "1280x800".into()),
    );
    let states_raw = std::env::var("CAPY_PARITY_STATES")
        .unwrap_or_else(|_| "default,hovered,pressed,blend-menu-open,rename-editor".into());
    let states: Vec<String> = states_raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let fixture = std::env::var("CAPY_PARITY_FIXTURE").unwrap_or_else(|_| "none".into());
    let a11y_helper = PathBuf::from(
        std::env::var_os("CAPY_PARITY_A11Y_HELPER").expect("CAPY_PARITY_A11Y_HELPER"),
    );

    let mut guards = ChildGuard::new();
    let bus_addr = enable_atspi(&mut guards);

    let mut input = RemoteInput::new().settle_ms(30).timeout_secs(60);
    let app = layer_linux_gpu::launch_app("art.capycanvas.ParityGpu", size)
        .expect("launch GPU app");
    app.wait_configured(Duration::from_secs(20))
        .expect("wait configured");
    app.maximize();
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

    if fixture != "none" && !fixture.is_empty() {
        app.open_photo(PathBuf::from(&fixture))
            .expect("open fixture photo");
        wait_owner_quiet(&app, Duration::from_secs(60), Duration::from_millis(150))
            .expect("wait photo quiet");
        let _ = app.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        quiet(&app);
        let _ = app.dispatch(UiAction::Invoke { command: CommandId::FitCanvas });
        quiet(&app);
    }

    let _ = app.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
    quiet(&app);
    let brush_preset = app
        .query_owner()
        .ok()
        .map_or_else(|| "unknown".to_string(), |q| brush_preset_label(q.active_brush_preset));

    assert!(show_panel(&app, Panel::Layers), "Layers panel not visible");
    move_neutral(&app, &mut input);

    let ctx = CaptureContext {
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

    for state in &states {
        match state.as_str() {
            "default" => {
                move_neutral(&app, &mut input);
                let layers_rect = app
                    .query_inventory()
                    .and_then(|i| i.panels.get("Layers").map(|p| p.rect));
                capture_and_record(
                    &ctx,
                    &mut input,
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
                    find_layers_blend_rect(&app).map(|r| (r, "Layer blend mode"))
                } else {
                    active_layer_rect(&app, &a11y_helper, &bus_addr, "row").map(|r| (r, "Active layer row"))
                };
                if let Some((rect, name)) = target {
                    let pt = center(rect);
                    InputDriver::perform(
                        &mut input,
                        &[
                            DriverInput::PointerMove { point: pt },
                            DriverInput::WaitMs { ms: 180 },
                        ],
                    );
                    app.sync_ui();
                    capture_and_record(
                        &ctx,
                        &mut input,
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
                    move_neutral(&app, &mut input);
                } else {
                    capture_and_record(
                        &ctx,
                        &mut input,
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
                    find_layers_blend_rect(&app).map(|r| (r, "Layer blend mode"))
                } else {
                    active_layer_rect(&app, &a11y_helper, &bus_addr, "row").map(|r| (r, "Active layer row"))
                };
                if let Some((rect, name)) = target {
                    let pt = center(rect);
                    InputDriver::perform(
                        &mut input,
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
                        &ctx,
                        &mut input,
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
                        &mut input,
                        &[
                            DriverInput::PointerButton { down: false },
                            DriverInput::WaitMs { ms: 100 },
                        ],
                    );
                    app.sync_ui();
                    if app.menu_popup_mapped() {
                        tap_escape(&mut input);
                    }
                    quiet(&app);
                    move_neutral(&app, &mut input);
                } else {
                    capture_and_record(
                        &ctx,
                        &mut input,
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
                if let Some(opener_rect) = find_layers_blend_rect(&app) {
                    let pt = center(opener_rect);
                    InputDriver::perform(
                        &mut input,
                        &[
                            DriverInput::PointerMove { point: pt },
                            DriverInput::PointerButton { down: true },
                            DriverInput::WaitMs { ms: 50 },
                            DriverInput::PointerButton { down: false },
                            DriverInput::WaitMs { ms: 260 },
                        ],
                    );
                    let popup_rect = wait_for_mapped_popup(&app);
                    let (status, step) = if popup_rect.is_some() {
                        ("captured", "verified mapped blend popup menu after clicking opener")
                    } else {
                        ("skipped", "Layers blend selector did not map popup menu")
                    };
                    capture_and_record(
                        &ctx,
                        &mut input,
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
                    tap_escape(&mut input);
                    quiet(&app);
                    move_neutral(&app, &mut input);
                } else {
                    capture_and_record(
                        &ctx,
                        &mut input,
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
                let label_rect = active_layer_rect(&app, &a11y_helper, &bus_addr, "name");
                let mut pt = None;
                if let Some(rect) = label_rect {
                    let p = center(rect);
                    pt = Some(p);
                    InputDriver::perform(
                        &mut input,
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
                    wait_for_rename_editor(&app, &a11y_helper, &bus_addr);
                let active = rename_rect.is_some() && focused && editable;
                let (status, step) = if active {
                    ("captured", "verified focused editable inline rename entry")
                } else {
                    ("skipped", "focused editable inline rename entry did not open")
                };
                capture_and_record(
                    &ctx,
                    &mut input,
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
                tap_escape(&mut input);
                quiet(&app);
                move_neutral(&app, &mut input);
            }
            other => {
                let query = |kind: &str| parity_journey::rect(&a11y_helper, &bus_addr, std::process::id(), kind);
                let native = |target| app.target_rect(target).map(|r| r.map(f64::from));
                let locate = |kind: &str| match kind {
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
                                _ => h.contains("toolsettings") && h.contains("size") && !h.contains("slider"),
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
                    |kind| kind == "open-second" && parity_journey::second_fixture(&fixture, &private_input).is_some_and(|path| app.open_photo(path).is_ok()),
                    |events| perform_journey(&mut input, events))
                    .unwrap_or_else(|| panic!("Unsupported parity capture state for GPU driver: {other}"));
                let motion_observed = app.shared.model.snapshot.load_full().as_ref().as_ref().map(|snapshot| snapshot.settings.reduced_motion);
                capture_and_record(&ctx, &mut input, &StateCapture {
                    state, opener_rect: journey.opener.map(|r| r.map(|v| v as f32)), popup_rect: journey.popup.map(|r| r.map(|v| v as f32)),
                    rename_rect: None, target_rect: journey.target.map(|r| r.map(|v| v as f32)), target_name: Some(state), point: journey.point,
                    rename_focused: None, rename_editable: None,
                    step: if journey.observed { "native journey observed" } else { "required native observation unavailable" }, status: "captured",
                });
                journey.finish(|events| perform_journey(&mut input, events));
                let restored = journey.before_value.and_then(|_| app.query_owner().ok().map(|q| f64::from(q.active_brush_diameter)));
                journey.write_observation(&out_dir, state, motion_observed, restored);
            }
        }
    }

    app.close();
    InputDriver::finish(&input);
}
