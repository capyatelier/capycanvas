use gtk::prelude::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[path = "parity_capture/font_reference.rs"]
mod font_reference;

#[path = "parity_capture/widgets.rs"]
mod widgets;

#[path = "../../../tools/visual/parity_journey.rs"]
mod parity_journey;

struct RemoteInput {
    dir: PathBuf,
    step: usize,
    timeout: Duration,
}

impl RemoteInput {
    fn new() -> Self {
        Self {
            dir: PathBuf::from(
                std::env::var_os("LAYER_NATIVE_INPUT_DIR").expect("LAYER_NATIVE_INPUT_DIR"),
            ),
            step: 0,
            timeout: Duration::from_secs(60),
        }
    }

    fn ready(&self) {
        std::fs::write(self.dir.join("ready"), "ready").expect("write ready");
    }

    fn perform(&mut self, events: Value) -> usize {
        let index = self.step;
        let path = self.dir.join(format!("step-{index}.json"));
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(&events).expect("serialize events"))
            .expect("write step tmp");
        std::fs::rename(&tmp, &path).expect("publish step");
        let done = self.dir.join(format!("done-{index}"));
        let deadline = Instant::now() + self.timeout;
        while !done.exists() {
            assert!(Instant::now() < deadline, "native input step {index} timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
        self.step += 1;
        index
    }

    fn finish(&self) {
        let _ = std::fs::write(self.dir.join("finished"), "done");
    }
}

fn perform_journey(input: &mut RemoteInput, events: &[parity_journey::Event]) {
    use parity_journey::Event::*;
    let events: Vec<Value> = events.iter().map(|event| match *event {
        Point(point) => json!({"point": point}), Button(down) => json!({"down": down}),
        Secondary(down) => json!({"button": 273, "down": down}),
        Key(key, down) => json!({"key": key, "down": down}), Wheel(delta) => json!({"wheel": [0, delta]}), Wait(wait_ms) => json!({"wait_ms": wait_ms}),
    }).collect();
    input.perform(json!(events));
}

struct ReceiptConfig<'a> {
    out_dir: &'a Path,
    run_id: &'a str,
    theme: &'a str,
    width: u32,
    height: u32,
    scale: u32,
    fixture: &'a str,
    reduced_motion: bool,
    brush_preset: &'a str,
}

struct StateReceipt<'a> {
    state: &'a str,
    opener_rect: Option<[f64; 4]>,
    popup_rect: Option<[f64; 4]>,
    rename_rect: Option<[f64; 4]>,
    target_rect: Option<[f64; 4]>,
    target_name: Option<&'a str>,
    point: Option<[f64; 2]>,
    menu_popup_mapped: bool,
    rename_focused: Option<bool>,
    rename_editable: Option<bool>,
    cursor: &'a str,
    cursor_source: &'a str,
    a11y_ok: bool,
    status: &'a str,
    step: &'a str,
}

fn parse_size(raw: &str) -> (u32, u32) {
    let (w, h) = raw.split_once('x').expect("CAPY_PARITY_SIZE WIDTHxHEIGHT");
    (w.parse().expect("width"), h.parse().expect("height"))
}

fn parse_env_bool(key: &str, default: bool) -> bool {
    match std::env::var(key) {
        Ok(raw) => !matches!(raw.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no"),
        Err(_) => default,
    }
}

fn private_capture_input() -> PathBuf {
    assert!(std::env::var("WAYLAND_DISPLAY").is_ok_and(|v| v.starts_with("layer-bench-")));
    let directory = |key: &str| PathBuf::from(std::env::var_os(key).expect(key)).canonicalize().expect(key);
    let runtime = directory("XDG_RUNTIME_DIR");
    let input = directory("LAYER_NATIVE_INPUT_DIR");
    let storage = directory("CAPY_STORAGE_DIR");
    let root = runtime.parent().expect("private display root");
    assert_eq!(runtime, root.join("runtime"));
    assert_eq!(input, root.join("input"));
    assert_eq!(storage, root.join("storage"));
    assert_eq!(root.metadata().expect("private root").permissions().mode() & 0o077, 0);
    input
}

fn canonical_cursor_name(raw: Option<&str>) -> Option<&'static str> {
    let cleaned = raw?.trim().to_ascii_lowercase();
    match cleaned.as_str() {
        "default" | "left_ptr" | "arrow" | "top_left_arrow" => Some("default"),
        "none" | "blank" | "invisible" => Some("none"),
        "pointer" | "hand" | "hand1" | "hand2" => Some("pointer"),
        "text" | "xterm" | "ibeam" => Some("text"),
        "crosshair" => Some("crosshair"),
        "grab" => Some("grab"),
        "grabbing" => Some("grabbing"),
        "move" | "fleur" => Some("move"),
        "zoom-in" => Some("zoom-in"),
        "zoom-out" => Some("zoom-out"),
        "col-resize" => Some("col-resize"),
        "row-resize" => Some("row-resize"),
        "ew-resize" | "sb_h_double_arrow" => Some("ew-resize"),
        "ns-resize" | "sb_v_double_arrow" => Some("ns-resize"),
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
        "not-allowed" | "forbidden" | "crossed_circle" => Some("not-allowed"),
        "all-scroll" => Some("all-scroll"),
        "context-menu" => Some("context-menu"),
        "help" => Some("help"),
        "progress" => Some("progress"),
        "wait" | "watch" => Some("wait"),
        "cell" => Some("cell"),
        "copy" => Some("copy"),
        "alias" => Some("alias"),
        "no-drop" => Some("no-drop"),
        _ => None,
    }
}

fn observed_cursor() -> Option<&'static str> {
    if !gtk::is_initialized() { return None; }
    let pointer = gtk::gdk::Display::default()?.default_seat()?.pointer()?;
    let (mut surface, _, _) = pointer.surface_at_position();
    if !surface.as_ref().is_some_and(|surface| surface.is_mapped()) { return None; }
    while let Some(current) = surface {
        if let Some(cursor) = current.device_cursor(&pointer).or_else(|| current.cursor()) {
            return canonical_cursor_name(cursor.name().as_deref());
        }
        surface = current.dynamic_cast::<gtk::gdk::Popup>().ok().and_then(|popup| popup.parent());
    }
    Some("default")
}

fn active_in_process_window() -> Option<gtk::Window> {
    if !gtk::is_initialized() {
        return None;
    }
    let toplevels = gtk::Window::toplevels();
    let mapped: Vec<_> = (0..toplevels.n_items()).filter_map(|i| toplevels.item(i)?.downcast::<gtk::Window>().ok())
        .filter(|window| window.is_mapped()).collect();
    mapped.iter().find(|window| window.is_active()).cloned()
        .or_else(|| (mapped.len() == 1).then(|| mapped[0].clone()))
}

fn find_widgets(widget: &gtk::Widget, selector: &str, found: &mut Vec<gtk::Widget>) {
    if !widget.is_mapped() { return; }
    let matches = |name: &str| selector.strip_suffix('*').map_or(name == selector, |prefix| name.starts_with(prefix));
    if (matches(&widget.widget_name()) || matches(widget.type_().name())
        || widget.css_classes().iter().any(|class| matches(class))
        || selector.strip_prefix("label:").is_some_and(|text| widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.text() == text))
        || selector.split_once(':').is_some_and(|(query, text)|
            matches!(query, "model-button-checked" | "model-button-unchecked")
                && widget.type_().name() == "GtkModelButton" && widget.property::<String>("text") == text
                && widget.find_property("active").is_some() && widget.property::<bool>("active") == (query == "model-button-checked"))
        || selector == "column-drawer-root" && widget.widget_name().strip_prefix("column-drawer-").is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())))
        && widget.width() > 0 && widget.height() > 0
        && !found.contains(widget)
    {
        found.push(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(node) = child {
        find_widgets(&node, selector, found);
        child = node.next_sibling();
    }
}
fn window_rect(widget: gtk::Widget, window: &gtk::Window, popup_label: bool) -> Option<[f64; 4]> {
    let popup = widget.is::<gtk::Popover>() || widget.type_().name() == "GtkTooltipWindow";
    let widget = if widget.is::<gtk::Popover>() {
        widget.first_child().filter(|child| child.is_mapped())?
    } else { widget };
    let native = widget.native()?;
    let root_surface = window.surface()?;
    let mut surface = native.surface()?;
    if surface == root_surface {
        if popup || popup_label { return None; }
        let r = widget.compute_bounds(window)?;
        return Some([r.x().into(), r.y().into(), r.width().into(), r.height().into()]);
    }
    let native_widget = native.clone().dynamic_cast::<gtk::Widget>().ok()?;
    let rect = widget.compute_bounds(&native_widget)?;
    let (tx, ty) = native.surface_transform();
    let mut x = f64::from(rect.x()) + tx;
    let mut y = f64::from(rect.y()) + ty;
    let w = f64::from(rect.width());
    let h = f64::from(rect.height());
    if x < 0.0 || y < 0.0 || w <= 0.0 || h <= 0.0
        || x + w > f64::from(surface.width()) || y + h > f64::from(surface.height())
    { return None; }
    while surface != root_surface {
        let popup = surface.dynamic_cast::<gtk::gdk::Popup>().ok()?;
        x += f64::from(popup.position_x());
        y += f64::from(popup.position_y());
        surface = popup.parent()?;
    }
    if x < 0.0 || y < 0.0 || x + w > f64::from(root_surface.width())
        || y + h > f64::from(root_surface.height())
    { return None; }
    Some([x, y, w, h])
}

fn tooltip_observation(window: &gtk::Window) -> Option<Value> {
    let mut tooltips = Vec::new();
    find_widgets(window.upcast_ref(), "GtkTooltipWindow", &mut tooltips);
    if tooltips.is_empty() { return None; }
    let [tooltip] = tooltips.as_slice() else { return Some(json!({"mapped":true})); };
    let rect = window_rect(tooltip.clone(), window, true);
    let mut labels = Vec::new();
    find_widgets(tooltip, "GtkLabel", &mut labels);
    let mut labels = labels.iter().filter_map(|label| label.downcast_ref::<gtk::Label>())
        .filter(|label| !label.text().is_empty());
    let label = labels.next().filter(|_| labels.next().is_none());
    let label_rect = label.and_then(|label| window_rect(label.clone().upcast(), window, true));
    Some(json!({"text":label.map(|label|label.text().to_string()),"rect":rect,"label_rect":label_rect}))
}

fn widget_bounds(selector: &str) -> Vec<[f64; 4]> {
    let Some(window) = active_in_process_window() else { return Vec::new(); };
    let (name, descendant) = selector.split_once('>').map_or((selector, None), |(a, b)| (a, Some(b)));
    if let Some(text) = name.strip_prefix("tooltip:") {
        return tooltip_observation(&window).filter(|tooltip| tooltip["text"].as_str() == Some(text))
            .and_then(|tooltip| serde_json::from_value(tooltip["rect"].clone()).ok()).into_iter().collect();
    }
    let mut widgets = Vec::new();
    find_widgets(window.upcast_ref(), name, &mut widgets);
    if let Some(descendant) = descendant {
        let ancestors = std::mem::take(&mut widgets);
        for ancestor in ancestors { find_widgets(&ancestor, descendant, &mut widgets); }
    }
    widgets.into_iter().filter_map(|widget| window_rect(widget, &window, name.starts_with("label:") || name.starts_with("model-button-"))).collect()
}

struct CursorProbe(PathBuf);

impl CursorProbe {
    fn new(input_dir: &Path) -> Self { Self(input_dir.join("gtk-probe.sock")) }

    fn request(&self, query: &Value) -> Option<Value> {
        let mut stream = UnixStream::connect(&self.0).ok()?;
        let timeout = Some(Duration::from_secs(2));
        stream.set_read_timeout(timeout).ok()?;
        stream.set_write_timeout(timeout).ok()?;
        writeln!(stream, "{query}").ok()?;
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply).ok()?;
        serde_json::from_str(&reply).ok()
    }

    fn read(&self) -> (&'static str, &'static str) {
        let cursor = self.request(&json!({"type": "cursor"}))
            .and_then(|reply| canonical_cursor_name(reply.as_str()));
        cursor.map_or(("unavailable", "unavailable"), |cursor| (cursor, "gtk_device_surface"))
    }

    fn widget(&self, name: &str) -> Option<[f64; 4]> {
        self.widgets(name).into_iter().next()
    }

    fn widgets(&self, name: &str) -> Vec<[f64; 4]> {
        self.request(&json!({"type": "widget", "name": name}))
            .and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default()
    }

    fn drawing_view(&self, details: bool) -> Value {
        self.request(&json!({"type":"drawing_view","details":details})).unwrap_or(Value::Null)
    }

    fn reduced_motion(&self) -> Option<bool> {
        self.request(&json!({"type": "reduced_motion"}))?.as_bool()
    }

    fn open_fixture(&self, path: &Path) -> bool {
        path.to_str().and_then(|path| self.request(&json!({"type": "open_fixture", "path": path})))
            .and_then(|reply| reply.as_bool()).unwrap_or(false)
    }

    fn listen(&self) {
        let listener = UnixListener::bind(&self.0).expect("bind private GTK parity probe");
        let private_dir = self.0.parent().expect("private input dir").to_owned();
        std::thread::spawn(move || {
            for connection in listener.incoming() {
                let Ok(mut stream) = connection else { break };
                let timeout = Some(Duration::from_secs(2));
                if stream.set_read_timeout(timeout).is_err() || stream.set_write_timeout(timeout).is_err() { continue; }
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() { continue; }
                let Ok(query) = serde_json::from_str::<Value>(&line) else { continue; };
                let fixture = query.get("path").and_then(Value::as_str)
                    .and_then(|path| Path::new(path).canonicalize().ok())
                    .filter(|path| path.starts_with(&private_dir) && path.is_file());
                let (send, receive) = std::sync::mpsc::channel();
                gtk::glib::idle_add_once(move || {
                    let reply = match query.get("type").and_then(Value::as_str) {
                        Some("drawing_view") => {
                            let details = query["details"].as_bool().unwrap_or(false);
                            widgets::capture(details).map(|mut inventory| {
                                if details {
                                    inventory["native_tooltip"] = active_in_process_window().as_ref().and_then(tooltip_observation).unwrap_or(Value::Null);
                                }
                                inventory
                            }).unwrap_or(Value::Null)
                        }
                        Some("pointer") => json!(active_in_process_window().and_then(|w| {
                            let device = gtk::prelude::WidgetExt::display(&w).default_seat()?.pointer()?;
                            let (surface, x, y) = device.surface_at_position();
                            let (tx,ty) = w.surface_transform();
                            (surface? == w.surface()?).then_some([x-tx,y-ty])
                        })),
                        Some("cursor") => json!(observed_cursor()),
                        Some("widget") => json!(query.get("name").and_then(Value::as_str).map(widget_bounds)),
                        Some("reduced_motion") => json!(gtk::Settings::default().map(|s| !s.is_gtk_enable_animations())),
                        Some("open_fixture") => json!(fixture.zip(gtk::gio::Application::default()).is_some_and(|(path, app)| {
                            app.open(&[gtk::gio::File::for_path(path)], "");
                            true
                        })),
                        _ => Value::Null,
                    };
                    let _ = send.send(reply);
                });
                if let Ok(reply) = receive.recv_timeout(Duration::from_secs(2)) { let _ = writeln!(stream, "{reply}"); }
            }
        });
    }
}

fn query_a11y(helper: &Path, bus_addr: &str, pid: u32, kind: &str, wait_secs: &str) -> Option<Value> {
    let output = Command::new("/usr/bin/python3")
        .arg(helper)
        .args(["query", &pid.to_string(), kind, "--wait", wait_secs])
        .env("AT_SPI_BUS_ADDRESS", bus_addr)
        .output()
        .ok()?;
    let value: Value = serde_json::from_slice(&output.stdout).ok()?;
    value
        .get("found")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        .then_some(value)
}

fn dump_a11y(helper: &Path, bus_addr: &str, pid: u32, out_path: &Path) -> bool {
    let input = PathBuf::from(std::env::var_os("LAYER_NATIVE_INPUT_DIR").expect("private native input directory"));
    let inventory = CursorProbe::new(&input).drawing_view(true);
    let inventory_path = out_path.with_file_name(out_path.file_name().unwrap().to_str().unwrap().replace(".a11y.json",".inventory.json"));
    std::fs::write(inventory_path,serde_json::to_vec(&inventory).unwrap()).expect("write observed GTK widget allocation inventory");

    Command::new("/usr/bin/python3")
        .arg(helper)
        .args(["dump", &pid.to_string()])
        .arg(out_path)
        .args(["--wait", "5.0"])
        .env("AT_SPI_BUS_ADDRESS", bus_addr)
        .status()
        .is_ok_and(|s| s.success())
}

fn rect_array(node: &Value) -> Option<[f64; 4]> {
    let arr = node.get("bounds")?.as_array()?;
    if arr.len() != 4 {
        return None;
    }
    let rect = [
        arr[0].as_f64()?,
        arr[1].as_f64()?,
        arr[2].as_f64()?,
        arr[3].as_f64()?,
    ];
    (rect[2] > 0.0 && rect[3] > 0.0).then_some(rect)
}

fn center_array(node: &Value) -> Option<[f64; 2]> {
    let arr = node.get("center")?.as_array()?;
    if arr.len() != 2 {
        return None;
    }
    Some([arr[0].as_f64()?, arr[1].as_f64()?])
}

fn has_state(node: &Value, expected: &str) -> bool {
    node.get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(expected)))
}

fn node_is_mapped_menu(node: &Value) -> bool {
    let visible = has_state(node, "visible") && has_state(node, "showing");
    let items = node.get("menu_item_count").and_then(Value::as_u64).unwrap_or(0);
    visible && (node.get("role").and_then(Value::as_str) == Some("menu") || items > 0)
}

fn captured_menu_mapped(document: &Value) -> Option<bool> {
    let nodes = document.get("nodes")?.as_array()?;
    Some(nodes.iter().any(|node| {
        has_state(node, "visible") && has_state(node, "showing")
            && matches!(node.get("role").and_then(Value::as_str), Some("menu" | "popup menu" | "menu item" | "check menu item" | "radio menu item"))
    }))
}

fn observed_menu_rect(node: &Value, native_rect: Option<[f64; 4]>) -> Option<[f64; 4]> {
    node_is_mapped_menu(node).then_some(native_rect).flatten()
}

fn node_is_focused_editable(node: &Value) -> Option<[f64; 4]> {
    let rect = rect_array(node)?;
    let visible = has_state(node, "visible") && has_state(node, "showing");
    let focused = node
        .get("focused")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| has_state(node, "focused"));
    let editable = node
        .get("editable")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| has_state(node, "editable"));
    (visible && focused && editable).then_some(rect)
}

fn verify_mapped_popup(probe: &CursorProbe, helper: &Path, bus_addr: &str, pid: u32) -> (bool, Option<[f64; 4]>) {
    let deadline = Instant::now() + Duration::from_millis(1200);
    while Instant::now() < deadline {
        if let Some(menu) = query_a11y(helper, bus_addr, pid, "blend-menu", "0.4")
            && node_is_mapped_menu(&menu)
        {
            return (true, observed_menu_rect(&menu, probe.widget("GtkPopoverMenu").or_else(|| probe.widget("GtkPopover"))));
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    (false, None)
}

fn verify_focused_rename_entry(helper: &Path, bus_addr: &str, pid: u32) -> Option<[f64; 4]> {
    let deadline = Instant::now() + Duration::from_millis(1200);
    while Instant::now() < deadline {
        if let Some(entry) = query_a11y(helper, bus_addr, pid, "rename-entry", "0.4")
            && let Some(rect) = node_is_focused_editable(&entry)
        {
            return Some(rect);
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    None
}

fn select_gpen_brush(input: &mut RemoteInput, helper: &Path, bus_addr: &str, pid: u32) -> String {
    if let Some(pen) = query_a11y(helper, bus_addr, pid, "tool-pen", "2.0")
        && let Some(pt) = center_array(&pen)
    {
        input.perform(json!([
            {"point": pt},
            {"down": true},
            {"wait_ms": 40},
            {"down": false},
            {"wait_ms": 250}
        ]));
    }
    if let Some(gpen) = query_a11y(helper, bus_addr, pid, "brush-gpen", "2.0")
        && let Some(pt) = center_array(&gpen)
    {
        input.perform(json!([
            {"point": pt},
            {"down": true},
            {"wait_ms": 40},
            {"down": false},
            {"wait_ms": 200}
        ]));
    }
    query_a11y(helper, bus_addr, pid, "active-brush", "1.5")
        .and_then(|node| node.get("name").and_then(Value::as_str).map(ToOwned::to_owned))
        .unwrap_or_else(|| "unknown".to_string())
}

fn key_tap(input: &mut RemoteInput, keysym: u32, wait_ms: u64) {
    input.perform(json!([
        {"key": keysym, "down": true},
        {"key": keysym, "down": false},
        {"wait_ms": wait_ms}
    ]));
}

fn key_chord(input: &mut RemoteInput, modifier: u32, keysym: u32, wait_ms: u64) {
    input.perform(json!([
        {"key": modifier, "down": true},
        {"key": keysym, "down": true},
        {"key": keysym, "down": false},
        {"key": modifier, "down": false},
        {"wait_ms": wait_ms}
    ]));
}

fn move_neutral(input: &mut RemoteInput, width: u32, height: u32) {
    let pt = [f64::from(width) * 0.5, f64::from(height) * 0.5];
    input.perform(json!([{"point": pt}, {"wait_ms": 140}]));
}

fn write_state_receipt(cfg: &ReceiptConfig<'_>, rec: &StateReceipt<'_>) {
    let png = cfg.out_dir.join(format!("{}.png", rec.state));
    let a11y = cfg.out_dir.join(format!("{}.a11y.json", rec.state));
    let inventory_path = cfg.out_dir.join(format!("{}.inventory.json",rec.state));
    let inventory: Value = std::fs::read(&inventory_path).ok().and_then(|b|serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let panels: serde_json::Map<_,_> = inventory["panels"].as_object().into_iter().flatten().map(|(k,p)|(k.clone(),p["rect"].clone())).collect();
    let mut meta = json!({
        "inventory":inventory_path,
        "run_id": cfg.run_id,
        "state": rec.state,
        "host": "gtk",
        "theme": cfg.theme,
        "scale": cfg.scale,
        "logical_size": [cfg.width, cfg.height],
        "fixture": cfg.fixture,
        "reduced_motion": cfg.reduced_motion,
        "brush_preset": cfg.brush_preset,
        "png": png,
        "a11y": a11y,
        "a11y_ok": rec.a11y_ok,
        "panels": panels,
        "opener_rect": rec.opener_rect,
        "popup_rect": rec.popup_rect,
        "popup_rect_source": rec.popup_rect.map(|_| "gtk_gdk_popup_content"),
        "rename_rect": rec.rename_rect,
        "target_rect": rec.target_rect,
        "target_name": rec.target_name,
        "point": rec.point,
        "menu_popup_mapped": rec.menu_popup_mapped,
        "rename_focused": rec.rename_focused,
        "rename_editable": rec.rename_editable,
        "cursor": rec.cursor,
        "cursor_source": rec.cursor_source,
        "status": rec.status,
        "step": rec.step,
        "exists": png.is_file(),
    });
    parity_journey::workspace::metadata(&mut meta,&inventory,rec.state,&a11y);
    let meta_path = cfg.out_dir.join(format!("{}.meta.json", rec.state));
    std::fs::write(&meta_path, serde_json::to_vec_pretty(&meta).expect("serialize meta"))
        .expect("write meta");
    let mut manifest = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(cfg.out_dir.join("manifest.jsonl"))
        .expect("open manifest");
    writeln!(manifest, "{meta}").expect("append manifest");
    manifest.flush().expect("flush manifest");
}

#[test]
fn canonical_cursor_and_state_validators_cover_expected_contracts() {
    assert_eq!(canonical_cursor_name(Some("left_ptr")), Some("default"));
    assert_eq!(canonical_cursor_name(Some("hand2")), Some("pointer"));
    assert_eq!(canonical_cursor_name(Some("xterm")), Some("text"));
    assert_eq!(canonical_cursor_name(Some("none")), Some("none"));
    assert_eq!(canonical_cursor_name(Some("unknown")), None);
    assert_eq!(observed_cursor(), None);
    let absent = CursorProbe::new(Path::new("/dev/null"));
    assert_eq!(absent.read(), ("unavailable", "unavailable"));
    assert!(absent.widgets("GtkScale").is_empty());

    let menu = json!({
        "role": "menu",
        "bounds": [1109.0, -25.0, 194.0, 615.0],
        "states": ["visible", "showing"],
        "menu_item_count": 24,
    });
    assert_eq!(captured_menu_mapped(&json!({"nodes": [{"role": "button", "name": "G-Pen", "states": ["visible", "showing"]}]})), Some(false));
    assert_eq!(captured_menu_mapped(&json!({"nodes": [{"role": "menu", "states": ["visible", "showing"]}]})), Some(true));
    assert_eq!(captured_menu_mapped(&json!({"nodes": [{"role": "menu item", "states": ["visible"]}]})), Some(false));
    assert_eq!(captured_menu_mapped(&json!({})), None);
    assert!(node_is_mapped_menu(&menu));
    assert_eq!(observed_menu_rect(&menu, Some([1112.0, 96.0, 194.0, 615.0])), Some([1112.0, 96.0, 194.0, 615.0]));
    assert_eq!(observed_menu_rect(&menu, None), None);

    let hidden_menu = json!({
        "role": "menu",
        "bounds": [1109.0, -25.0, 194.0, 615.0],
        "states": ["visible"],
        "menu_item_count": 0,
    });
    assert!(!node_is_mapped_menu(&hidden_menu));
    assert_eq!(observed_menu_rect(&hidden_menu, Some([1112.0, 96.0, 194.0, 615.0])), None);

    let entry = json!({
        "role": "text",
        "bounds": [1249.0, 632.0, 99.0, 26.0],
        "states": ["visible", "showing", "focused", "editable"],
        "focused": true,
        "editable": true,
    });
    assert_eq!(
        node_is_focused_editable(&entry),
        Some([1249.0, 632.0, 99.0, 26.0])
    );

    let unfocused = json!({
        "role": "text",
        "bounds": [1249.0, 632.0, 99.0, 26.0],
        "states": ["visible", "showing", "editable"],
        "focused": false,
        "editable": true,
    });
    assert_eq!(node_is_focused_editable(&unfocused), None);
}

#[test]
#[ignore = "child application for native_parity_capture in its private display"]
fn parity_application() {
    let dir = private_capture_input();
    CursorProbe::new(&dir).listen();
    let mut args = vec!["layer-linux".into(), format!("--window-size={}", std::env::var("CAPY_PARITY_SIZE").unwrap_or_else(|_| "1280x800".into())).into()];
    if let Some(fixture) = std::env::var_os("CAPY_PARITY_FIXTURE").filter(|v| !v.is_empty() && v != "none") {
        args.push(fixture);
    }
    assert_eq!(layer_linux::run_with_args(&args), gtk::glib::ExitCode::SUCCESS);
}

#[test]
#[ignore = "private Wayland display parity capture; invoke via tools/visual/parity.py"]
fn native_parity_capture() {
    let private_input = private_capture_input();
    let storage = PathBuf::from(std::env::var_os("CAPY_STORAGE_DIR").expect("CAPY_STORAGE_DIR"));
    assert_ne!(storage, PathBuf::from("/tmp"));
    let out_dir = PathBuf::from(
        std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").expect("LAYER_NATIVE_CAPTURE_DIR"),
    );
    std::fs::create_dir_all(&out_dir).expect("create capture dir");

    let run_id = std::env::var("CAPY_PARITY_RUN_ID").unwrap_or_default();
    let theme = std::env::var("CAPY_PARITY_THEME").unwrap_or_else(|_| "light".into());
    let reduced_motion = parse_env_bool("CAPY_PARITY_REDUCED_MOTION", true);
    let (width, height) = parse_size(
        &std::env::var("CAPY_PARITY_SIZE").unwrap_or_else(|_| "1280x800".into()),
    );
    let scale: u32 = std::env::var("CAPY_PARITY_SCALE")
        .unwrap_or_else(|_| "1".into())
        .parse()
        .expect("scale");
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
    assert!(std::env::var_os("CAPY_PARITY_GTK_BIN").is_none(), "GTK parity capture requires the instrumented test child");

    let config_dir = storage.join("config");
    std::fs::create_dir_all(&config_dir).expect("create storage config dir");
    std::fs::write(
        config_dir.join("settings.json"),
        serde_json::to_vec_pretty(&json!({ "theme": theme })).expect("serialize settings"),
    )
    .expect("write settings.json");

    let mut guards = parity_journey::ChildGuard::default();
    let bus_addr = parity_journey::enable_atspi(&mut guards, &a11y_helper);

    let mut input = RemoteInput::new();
    let cursor_probe = CursorProbe::new(&private_input);
    input.ready();

    let mut cmd = Command::new(std::env::current_exe().expect("GTK parity test binary"));
    cmd.args(["--ignored", "--exact", "parity_application", "--test-threads=1", "--nocapture"])
        .env("GTK_A11Y", "atspi")
        .env("AT_SPI_BUS_ADDRESS", &bus_addr)
        .env("CAPY_NATIVE_TEST_THEME", &theme)
        .env_remove("G_DEBUG");
    let child = cmd.spawn().expect("spawn layer-linux");
    let pid = child.id();
    let child = guards.push(child);

    let ready_deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < ready_deadline {
        if let Ok(Some(status)) = child.try_wait() {
            panic!("layer-linux exited early before exposing Layers blend selector: {status}");
        }
        if ["layer-blend", "button:Main Menu"].iter().any(|kind| query_a11y(&a11y_helper, &bus_addr, pid, kind, "1.0").is_some()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(
        ["layer-blend", "button:Main Menu"].iter().any(|kind| query_a11y(&a11y_helper, &bus_addr, pid, kind, "2.0").is_some()),
        "GTK workspace did not expose Layers blend selector or the phone bars within 60s"
    );
    input.perform(json!([{"wait_ms": 200}]));

    if let Some(plan) = parity_journey::resize::Plan::requested() {
        plan.run(&out_dir,pid,|| cursor_probe.drawing_view(false),
            || serde_json::from_value(cursor_probe.request(&json!({"type":"pointer"}))?).ok(),
            |events| { input.perform(events); });
        key_chord(&mut input, 0xffe9, 0xffc1, 200);
        input.finish();
        return;
    }

    if let Some(frame) = query_a11y(&a11y_helper, &bus_addr, pid, "frame", "2.0")
        && let Some(bounds) = rect_array(&frame)
        && ((bounds[2] - f64::from(width)).abs() > 2.0
            || (bounds[3] - f64::from(height)).abs() > 2.0)
    {
        key_chord(&mut input, 0xffeb, 0xff52, 350);
    }

    if fixture != "none" && !fixture.is_empty() {
        if let Some(new_layer) = query_a11y(&a11y_helper, &bus_addr, pid, "new-layer", "2.0")
            && let Some(pt) = center_array(&new_layer)
        {
            input.perform(json!([
                {"point": pt},
                {"down": true},
                {"wait_ms": 40},
                {"down": false},
                {"wait_ms": 250}
            ]));
        }
        key_chord(&mut input, 0xffe3, 0x0030, 300);
    }

    let brush_preset = select_gpen_brush(&mut input, &a11y_helper, &bus_addr, pid);
    move_neutral(&mut input, width, height);
    input.perform(json!([{"wait_ms": 250}]));

    let cfg = ReceiptConfig {
        out_dir: &out_dir,
        run_id: &run_id,
        theme: &theme,
        width,
        height,
        scale,
        fixture: &fixture,
        reduced_motion,
        brush_preset: &brush_preset,
    };

    let (_, id) = parity_journey::workspace::workspace();
    let matrix = states.iter().any(|s|parity_journey::workspace::drawing_state(s));
    let states = if matrix {
        let observed = cursor_probe.drawing_view(false);
        let button = (observed["workspace_id"] != id).then(|| parity_journey::workspace::bounds(&observed["workspace_buttons"][id])).flatten();
        let view = parity_journey::workspace::switch(|| cursor_probe.drawing_view(false),button,&mut |e|perform_journey(&mut input,e));
        parity_journey::workspace::expand(states,&view)
    } else { states };
    for state in &states {
        if parity_journey::workspace::drawing_state(state) {
            if let Some((_,panel))=state.split_once("-panel-") {
                parity_journey::workspace::activate(panel,||cursor_probe.drawing_view(false),&mut |e|perform_journey(&mut input,e));
            }
            move_neutral(&mut input,width,height);
            input.perform(json!([{"capture":state}]));
            let ok=dump_a11y(&a11y_helper,&bus_addr,pid,&out_dir.join(format!("{state}.a11y.json")));
            let (cursor,cursor_source)=cursor_probe.read();
            write_state_receipt(&cfg,&StateReceipt {state,opener_rect:None,popup_rect:None,rename_rect:None,target_rect:None,target_name:Some(state),point:None,
                menu_popup_mapped:false,rename_focused:None,rename_editable:None,cursor,cursor_source,a11y_ok:ok,status:"captured",step:"observed drawing workspace"});
            continue;
        }
        let layers_rect = query_a11y(&a11y_helper, &bus_addr, pid, "layers-panel", "2.0")
            .and_then(|v| rect_array(&v));

        match state.as_str() {
            "default" => {
                move_neutral(&mut input, width, height);
                input.perform(json!([{"wait_ms": 120}, {"capture": state}]));
                let ok = dump_a11y(
                    &a11y_helper,
                    &bus_addr,
                    pid,
                    &out_dir.join(format!("{state}.a11y.json")),
                );
                let (cursor, cursor_source) = cursor_probe.read();
                write_state_receipt(
                    &cfg,
                    &StateReceipt {
                        state,
                        opener_rect: None,
                        popup_rect: None,
                        rename_rect: None,
                        target_rect: layers_rect,
                        target_name: Some("Layers"),
                        point: None,
                        menu_popup_mapped: false,
                        rename_focused: None,
                        rename_editable: None,
                        cursor,
                        cursor_source,
                        a11y_ok: ok,
                        status: "captured",
                        step: "neutral pointer on matched fixture",
                    },
                );
            }
            "hovered" | "hovered-layer-row" => {
                let primary = if state == "hovered" { "layer-blend" } else { "active-layer-row" };
                let target = query_a11y(&a11y_helper, &bus_addr, pid, primary, "2.0");
                if let Some(node) = target {
                    let pt = center_array(&node).unwrap();
                    let rect = rect_array(&node);
                    let name = node.get("name").and_then(Value::as_str);
                    input.perform(json!([{"point": pt}, {"wait_ms": 200}, {"capture": state}]));
                    let ok = dump_a11y(
                        &a11y_helper,
                        &bus_addr,
                        pid,
                        &out_dir.join(format!("{state}.a11y.json")),
                    );
                    let (cursor, cursor_source) = cursor_probe.read();
                    write_state_receipt(
                        &cfg,
                        &StateReceipt {
                            state,
                            opener_rect: None,
                            popup_rect: None,
                            rename_rect: None,
                            target_rect: rect,
                            target_name: name,
                            point: Some(pt),
                            menu_popup_mapped: false,
                            rename_focused: None,
                            rename_editable: None,
                            cursor,
                            cursor_source,
                            a11y_ok: ok,
                            status: "captured",
                            step: "pointer hover on target control",
                        },
                    );
                    move_neutral(&mut input, width, height);
                } else {
                    write_state_receipt(
                        &cfg,
                        &StateReceipt {
                            state,
                            opener_rect: None,
                            popup_rect: None,
                            rename_rect: None,
                            target_rect: None,
                            target_name: None,
                            point: None,
                            menu_popup_mapped: false,
                            rename_focused: None,
                            rename_editable: None,
                            cursor: "unavailable",
                            cursor_source: "unavailable",
                            a11y_ok: false,
                            status: "skipped",
                            step: "target control unavailable in AT-SPI",
                        },
                    );
                }
            }
            "pressed" | "pressed-layer-row" => {
                let primary = if state == "pressed" { "layer-blend" } else { "active-layer-row" };
                let target = query_a11y(&a11y_helper, &bus_addr, pid, primary, "2.0");
                if let Some(node) = target {
                    let pt = center_array(&node).unwrap();
                    let rect = rect_array(&node);
                    let name = node.get("name").and_then(Value::as_str);
                    input.perform(json!([
                        {"point": pt},
                        {"wait_ms": 140},
                        {"down": true},
                        {"wait_ms": 100}
                    ]));
                    let popup_mapped = query_a11y(&a11y_helper, &bus_addr, pid, "blend-menu", "0.3")
                            .is_some_and(|menu| node_is_mapped_menu(&menu));
                    let (status, step, ok) = if !popup_mapped {
                        input.perform(json!([{"capture": state}]));
                        let dumped = dump_a11y(
                            &a11y_helper,
                            &bus_addr,
                            pid,
                            &out_dir.join(format!("{state}.a11y.json")),
                        );
                        ("captured", "primary button held on target control with popup closed", dumped)
                    } else {
                        ("skipped", "popup mapped during held press; expected held button", false)
                    };
                    let (cursor, cursor_source) = cursor_probe.read();
                    input.perform(json!([{"down": false}, {"wait_ms": 120}]));
                    key_tap(&mut input, 0xff1b, 180);
                    move_neutral(&mut input, width, height);
                    write_state_receipt(
                        &cfg,
                        &StateReceipt {
                            state,
                            opener_rect: None,
                            popup_rect: None,
                            rename_rect: None,
                            target_rect: rect,
                            target_name: name,
                            point: Some(pt),
                            menu_popup_mapped: popup_mapped,
                            rename_focused: None,
                            rename_editable: None,
                            cursor,
                            cursor_source,
                            a11y_ok: ok,
                            status,
                            step,
                        },
                    );
                } else {
                    write_state_receipt(
                        &cfg,
                        &StateReceipt {
                            state,
                            opener_rect: None,
                            popup_rect: None,
                            rename_rect: None,
                            target_rect: None,
                            target_name: None,
                            point: None,
                            menu_popup_mapped: false,
                            rename_focused: None,
                            rename_editable: None,
                            cursor: "unavailable",
                            cursor_source: "unavailable",
                            a11y_ok: false,
                            status: "skipped",
                            step: "target control unavailable in AT-SPI",
                        },
                    );
                }
            }
            "blend-menu-open" => {
                if let Some(node) = query_a11y(&a11y_helper, &bus_addr, pid, "layer-blend", "2.0") {
                    let pt = center_array(&node).unwrap();
                    let opener_rect = rect_array(&node);
                    input.perform(json!([
                        {"point": pt},
                        {"down": true},
                        {"wait_ms": 50},
                        {"down": false},
                        {"wait_ms": 280}
                    ]));
                    let (mapped, popup_rect) = verify_mapped_popup(&cursor_probe, &a11y_helper, &bus_addr, pid);
                    input.perform(json!([{"capture": state}]));
                    let ok = dump_a11y(&a11y_helper, &bus_addr, pid, &out_dir.join(format!("{state}.a11y.json")));
                    let step = if !mapped { "blend popup menu did not map after clicking opener" }
                        else if popup_rect.is_none() { "mapped blend popup semantic content bounds unavailable" }
                        else { "verified mapped blend popup menu after clicking opener" };
                    let status = "captured";
                    let (cursor, cursor_source) = cursor_probe.read();
                    key_tap(&mut input, 0xff1b, 220);
                    move_neutral(&mut input, width, height);
                    write_state_receipt(
                        &cfg,
                        &StateReceipt {
                            state,
                            opener_rect,
                            popup_rect,
                            rename_rect: None,
                            target_rect: popup_rect,
                            target_name: Some("Blend menu"),
                            point: Some(pt),
                            menu_popup_mapped: mapped,
                            rename_focused: None,
                            rename_editable: None,
                            cursor,
                            cursor_source,
                            a11y_ok: ok,
                            status,
                            step,
                        },
                    );
                } else {
                    write_state_receipt(
                        &cfg,
                        &StateReceipt {
                            state,
                            opener_rect: None,
                            popup_rect: None,
                            rename_rect: None,
                            target_rect: None,
                            target_name: None,
                            point: None,
                            menu_popup_mapped: false,
                            rename_focused: None,
                            rename_editable: None,
                            cursor: "unavailable",
                            cursor_source: "unavailable",
                            a11y_ok: false,
                            status: "skipped",
                            step: "layer-blend unavailable in AT-SPI",
                        },
                    );
                }
            }
            "rename-editor" => {
                let target = query_a11y(&a11y_helper, &bus_addr, pid, "active-layer-name", "2.0");
                if let Some(node) = target {
                    let pt = center_array(&node).unwrap();
                    let label_rect = rect_array(&node);
                    input.perform(json!([
                        {"point": pt},
                        {"down": true},
                        {"wait_ms": 30},
                        {"down": false},
                        {"wait_ms": 60},
                        {"down": true},
                        {"wait_ms": 30},
                        {"down": false},
                        {"wait_ms": 280}
                    ]));
                    let rename_rect = verify_focused_rename_entry(&a11y_helper, &bus_addr, pid);
                    let active = rename_rect.is_some();
                    let (status, step, ok) = if active {
                        input.perform(json!([{"capture": state}]));
                        let dumped = dump_a11y(
                            &a11y_helper,
                            &bus_addr,
                            pid,
                            &out_dir.join(format!("{state}.a11y.json")),
                        );
                        ("captured", "verified focused editable rename entry", dumped)
                    } else {
                        ("skipped", "focused editable rename entry did not open", false)
                    };
                    let (cursor, cursor_source) = cursor_probe.read();
                    key_tap(&mut input, 0xff1b, 220);
                    move_neutral(&mut input, width, height);
                    write_state_receipt(
                        &cfg,
                        &StateReceipt {
                            state,
                            opener_rect: label_rect,
                            popup_rect: None,
                            rename_rect,
                            target_rect: rename_rect,
                            target_name: Some("Layer rename input"),
                            point: Some(pt),
                            menu_popup_mapped: false,
                            rename_focused: Some(active),
                            rename_editable: Some(active),
                            cursor,
                            cursor_source,
                            a11y_ok: ok,
                            status,
                            step,
                        },
                    );
                } else {
                    write_state_receipt(
                        &cfg,
                        &StateReceipt {
                            state,
                            opener_rect: None,
                            popup_rect: None,
                            rename_rect: None,
                            target_rect: None,
                            target_name: None,
                            point: None,
                            menu_popup_mapped: false,
                            rename_focused: Some(false),
                            rename_editable: Some(false),
                            cursor: "unavailable",
                            cursor_source: "unavailable",
                            a11y_ok: false,
                            status: "skipped",
                            step: "active-layer-name unavailable in AT-SPI",
                        },
                    );
                }
            }
            other => {
                let query = |kind: &str| parity_journey::rect(&a11y_helper, &bus_addr, pid, kind);
                let locate = |kind: &str| match kind {
                    "horizontal-size" => cursor_probe.widget("tool-setting-size>GtkScale").filter(|_| query(kind).is_some()),
                    "header-zen" => cursor_probe.widget("zen-capy"),
                    "native-bubble" => cursor_probe.widget("tool-bubble"),
                    "system-clock" => cursor_probe.widget("system-clock").filter(|_| query(kind).is_some()),
                    "document-tabs" => (cursor_probe.widgets("document-tab").len() >= 2).then(|| cursor_probe.widget("document-tabs")).flatten(),
                    "previous-document-tab" => {
                        let mut tabs = cursor_probe.widgets("document-tab");
                        tabs.sort_by(|a, b| a[0].total_cmp(&b[0]));
                        (tabs.len() >= 2).then(|| tabs[0])
                    },
                    "rail-empty:Layers" => parity_journey::empty_rail_below_icons(
                        cursor_probe.widget("column-icon-Layers")?,
                        &cursor_probe.widgets("column-scroll-*"),
                        &cursor_probe.widgets("column-icon-*"),
                    ),
                    kind if kind.starts_with("mounted-panel:") => parity_journey::workspace::bounds(&cursor_probe.drawing_view(false)["panels"][&kind[14..]]["rect"]),
                    "native-drawer" => {
                        let roots = cursor_probe.widgets("column-drawer-root");
                        (roots.len() == 1).then(|| roots[0])
                    },
                    "drawer-setting-off" | "drawer-setting-on" => {
                        let selector = if kind == "drawer-setting-on" { "model-button-checked:Open individual panels" }
                            else { "model-button-unchecked:Open individual panels" };
                        let buttons = cursor_probe.widgets(selector);
                        (buttons.len() == 1).then(|| buttons[0])
                    },
                    "dock-right-edge" => cursor_probe.widgets("drag-immediate").into_iter().filter(|r| r[0] > f64::from(width) * 0.5 && r[2] <= 10.0 && r[3] > 100.0).min_by(|a, b| a[0].total_cmp(&b[0])),
                    "layers-grip" => query("tab:Layers").and_then(|tab| cursor_probe.widgets("panel-tab-bar>layer-grip-symbolic").into_iter().find(|r| (r[1] - tab[1]).abs() < 24.0 && r[0] > tab[0])),
                    kind if kind.starts_with("popup:") => query(kind).and_then(|_| cursor_probe.widget("GtkPopoverMenu").or_else(|| cursor_probe.widget("GtkPopover"))),
                    kind if kind.starts_with("tooltip:") => cursor_probe.widget(kind),
                    _ => query(kind),
                };
                let journey = parity_journey::run(other, [f64::from(width) * 0.5, f64::from(height) * 0.5], locate,
                    || parity_journey::value(&a11y_helper, &bus_addr, pid),
                    |kind| kind == "open-second" && parity_journey::second_fixture(&fixture, &private_input).is_some_and(|path| cursor_probe.open_fixture(&path)),
                    |events| perform_journey(&mut input, events))
                    .unwrap_or_else(|| panic!("Unsupported parity capture state for GTK driver: {other}"));
                input.perform(json!([{"capture": state}]));
                let (cursor, cursor_source) = cursor_probe.read();
                let motion_observed = cursor_probe.reduced_motion();
                let a11y_path = out_dir.join(format!("{state}.a11y.json"));
                let a11y_ok = dump_a11y(&a11y_helper, &bus_addr, pid, &a11y_path);
                let menu_mapped = std::fs::read(&a11y_path).ok()
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                    .and_then(|doc| captured_menu_mapped(&doc));
                write_state_receipt(&cfg, &StateReceipt {
                    state, opener_rect: journey.opener, popup_rect: journey.popup,
                    rename_rect: None, target_rect: journey.target, target_name: Some(state), point: journey.point,
                    menu_popup_mapped: menu_mapped.unwrap_or(false), rename_focused: None, rename_editable: None,
                    cursor, cursor_source, a11y_ok: a11y_ok && menu_mapped.is_some(), status: "captured",
                    step: if journey.observed { "native journey observed" } else { "required native observation unavailable" },
                });
                journey.finish(|events| perform_journey(&mut input, events));
                let restored = journey.before_value.and_then(|_| parity_journey::value(&a11y_helper, &bus_addr, pid));
                journey.write_observation(&out_dir, state, motion_observed, restored);
            }
        }
    }

    key_chord(&mut input, 0xffe9, 0xffc1, 200);
    input.finish();
}

#[test]
#[ignore = "native font controls; use the private parity harness"]
fn native_parity_font_reference() {
    font_reference::capture_only();
}
