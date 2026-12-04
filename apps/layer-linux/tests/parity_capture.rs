use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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

struct RemoteInput {
    dir: PathBuf,
    step: usize,
    timeout: Duration,
}

impl RemoteInput {
    fn new() -> Self {
        Self {
            dir: PathBuf::from(std::env::var_os("LAYER_NATIVE_INPUT_DIR").expect("LAYER_NATIVE_INPUT_DIR")),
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
        std::fs::write(&tmp, serde_json::to_vec(&events).expect("serialize events")).expect("write step tmp");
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

fn parse_size(raw: &str) -> (u32, u32) {
    let (w, h) = raw.split_once('x').expect("CAPY_PARITY_SIZE WIDTHxHEIGHT");
    (w.parse().expect("width"), h.parse().expect("height"))
}

fn enable_atspi(guards: &mut ChildGuard, helper: &Path) -> String {
    let launcher = Command::new("/usr/libexec/at-spi-bus-launcher")
        .arg("--launch-immediately")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn at-spi-bus-launcher");
    guards.push(launcher);

    let output = Command::new("/usr/bin/python3")
        .arg(helper)
        .arg("enable")
        .output()
        .expect("enable AT-SPI bus");
    assert!(
        output.status.success(),
        "parity_a11y.py enable failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let address = String::from_utf8(output.stdout).expect("utf8 bus address").trim().to_string();
    assert!(!address.is_empty(), "empty AT-SPI bus address");

    let registry = Command::new("/usr/libexec/at-spi2-registryd")
        .env("AT_SPI_BUS_ADDRESS", &address)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn at-spi2-registryd");
    guards.push(registry);
    address
}

fn query_a11y(helper: &Path, bus_addr: &str, pid: u32, kind: &str, wait_secs: &str) -> Option<Value> {
    let output = Command::new("/usr/bin/python3")
        .arg(helper)
        .args(["query", &pid.to_string(), kind, "--wait", wait_secs])
        .env("AT_SPI_BUS_ADDRESS", bus_addr)
        .output()
        .ok()?;
    let value: Value = serde_json::from_slice(&output.stdout).ok()?;
    value.get("found").and_then(Value::as_bool).unwrap_or(false).then_some(value)
}

fn dump_a11y(helper: &Path, bus_addr: &str, pid: u32, out_path: &Path) -> bool {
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
    Some([arr[0].as_f64()?, arr[1].as_f64()?, arr[2].as_f64()?, arr[3].as_f64()?])
}

fn center_array(node: &Value) -> Option<[f64; 2]> {
    let arr = node.get("center")?.as_array()?;
    if arr.len() != 2 {
        return None;
    }
    Some([arr[0].as_f64()?, arr[1].as_f64()?])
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

fn write_state_receipt(
    out_dir: &Path,
    state: &str,
    theme: &str,
    width: u32,
    height: u32,
    scale: u32,
    fixture: &str,
    layers_rect: Option<[f64; 4]>,
    target_rect: Option<[f64; 4]>,
    target_name: Option<&str>,
    point: Option<[f64; 2]>,
    a11y_ok: bool,
    status: &str,
    step: &str,
) {
    let png = out_dir.join(format!("{state}.png"));
    let a11y = out_dir.join(format!("{state}.a11y.json"));
    let mut panels = serde_json::Map::new();
    if let Some(rect) = layers_rect {
        panels.insert("Layers".into(), json!(rect));
    }
    let meta = json!({
        "state": state,
        "host": "gtk",
        "theme": theme,
        "scale": scale,
        "logical_size": [width, height],
        "fixture": fixture,
        "png": png,
        "a11y": a11y,
        "a11y_ok": a11y_ok,
        "panels": panels,
        "target_rect": target_rect,
        "target_name": target_name,
        "point": point,
        "cursor": "unknown",
        "status": status,
        "step": step,
        "exists": png.is_file(),
    });
    let meta_path = out_dir.join(format!("{state}.meta.json"));
    std::fs::write(&meta_path, serde_json::to_vec_pretty(&meta).expect("serialize meta")).expect("write meta");
    let mut manifest = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out_dir.join("manifest.jsonl"))
        .expect("open manifest");
    writeln!(manifest, "{meta}").expect("append manifest");
    manifest.flush().expect("flush manifest");
}

#[test]
#[ignore = "private Wayland display parity capture; invoke via tools/visual/parity.py"]
fn native_parity_capture() {
    let wayland = std::env::var("WAYLAND_DISPLAY").expect("WAYLAND_DISPLAY");
    assert!(wayland.starts_with("layer-bench-"), "expected isolated layer-bench-* display");
    let storage = PathBuf::from(std::env::var_os("CAPY_STORAGE_DIR").expect("CAPY_STORAGE_DIR"));
    assert_ne!(storage, PathBuf::from("/tmp"));
    let out_dir = PathBuf::from(std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").expect("LAYER_NATIVE_CAPTURE_DIR"));
    std::fs::create_dir_all(&out_dir).expect("create capture dir");

    let theme = std::env::var("CAPY_PARITY_THEME").unwrap_or_else(|_| "light".into());
    let (width, height) = parse_size(&std::env::var("CAPY_PARITY_SIZE").unwrap_or_else(|_| "1280x800".into()));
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
    let a11y_helper = PathBuf::from(std::env::var_os("CAPY_PARITY_A11Y_HELPER").expect("CAPY_PARITY_A11Y_HELPER"));
    let gtk_bin = std::env::var_os("CAPY_PARITY_GTK_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_layer-linux")));

    let config_dir = storage.join("config");
    std::fs::create_dir_all(&config_dir).expect("create storage config dir");
    std::fs::write(
        config_dir.join("settings.json"),
        serde_json::to_vec_pretty(&json!({ "theme": theme })).expect("serialize settings"),
    )
    .expect("write settings.json");

    let mut guards = ChildGuard::new();
    let bus_addr = enable_atspi(&mut guards, &a11y_helper);

    let mut input = RemoteInput::new();
    input.ready();

    let mut cmd = Command::new(&gtk_bin);
    cmd.arg(format!("--window-size={width}x{height}"))
        .env("GTK_A11Y", "atspi")
        .env("AT_SPI_BUS_ADDRESS", &bus_addr)
        .env_remove("G_DEBUG");
    if fixture != "none" && !fixture.is_empty() {
        cmd.arg(&fixture);
    }
    let child = cmd.spawn().expect("spawn layer-linux");
    let pid = child.id();
    guards.push(child);

    let ready_deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < ready_deadline {
        if let Some(child) = guards.0.last_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            panic!("layer-linux exited early before exposing Layers blend selector: {status}");
        }
        if query_a11y(&a11y_helper, &bus_addr, pid, "layer-blend", "1.0").is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(
        query_a11y(&a11y_helper, &bus_addr, pid, "layer-blend", "2.0").is_some(),
        "GTK workspace did not expose Layers blend selector within 60s"
    );

    if let Some(frame) = query_a11y(&a11y_helper, &bus_addr, pid, "frame", "2.0") {
        if let Some(bounds) = rect_array(&frame) {
            if (bounds[2] - f64::from(width)).abs() > 2.0 || (bounds[3] - f64::from(height)).abs() > 2.0 {
                key_chord(&mut input, 0xffeb, 0xff52, 350);
            }
        }
    }

    if fixture != "none" && !fixture.is_empty() {
        if let Some(new_layer) = query_a11y(&a11y_helper, &bus_addr, pid, "new-layer", "2.0") {
            if let Some(pt) = center_array(&new_layer) {
                input.perform(json!([
                    {"point": pt},
                    {"down": true},
                    {"wait_ms": 40},
                    {"down": false},
                    {"wait_ms": 250}
                ]));
            }
        }
        key_chord(&mut input, 0xffe3, 0x0030, 300);
    }

    move_neutral(&mut input, width, height);
    input.perform(json!([{"wait_ms": 250}]));

    for state in &states {
        let layers_rect = query_a11y(&a11y_helper, &bus_addr, pid, "layers-panel", "2.0")
            .and_then(|v| rect_array(&v));

        match state.as_str() {
            "default" => {
                move_neutral(&mut input, width, height);
                input.perform(json!([{"wait_ms": 120}, {"capture": state}]));
                let ok = dump_a11y(&a11y_helper, &bus_addr, pid, &out_dir.join(format!("{state}.a11y.json")));
                write_state_receipt(
                    &out_dir, state, &theme, width, height, scale, &fixture, layers_rect,
                    layers_rect, Some("Layers"), None, ok, "captured", "neutral pointer on matched fixture",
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
                    let ok = dump_a11y(&a11y_helper, &bus_addr, pid, &out_dir.join(format!("{state}.a11y.json")));
                    write_state_receipt(
                        &out_dir, state, &theme, width, height, scale, &fixture, layers_rect,
                        rect, name, Some(pt), ok, "captured", "pointer hover on target control",
                    );
                    move_neutral(&mut input, width, height);
                } else {
                    write_state_receipt(
                        &out_dir, state, &theme, width, height, scale, &fixture, layers_rect,
                        None, None, None, false, "skipped", "target control unavailable in AT-SPI",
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
                        {"wait_ms": 100},
                        {"capture": state}
                    ]));
                    let ok = dump_a11y(&a11y_helper, &bus_addr, pid, &out_dir.join(format!("{state}.a11y.json")));
                    input.perform(json!([{"down": false}, {"wait_ms": 120}]));
                    key_tap(&mut input, 0xff1b, 180);
                    move_neutral(&mut input, width, height);
                    write_state_receipt(
                        &out_dir, state, &theme, width, height, scale, &fixture, layers_rect,
                        rect, name, Some(pt), ok, "captured", "primary button held on target control",
                    );
                } else {
                    write_state_receipt(
                        &out_dir, state, &theme, width, height, scale, &fixture, layers_rect,
                        None, None, None, false, "skipped", "target control unavailable in AT-SPI",
                    );
                }
            }
            "blend-menu-open" => {
                if let Some(node) = query_a11y(&a11y_helper, &bus_addr, pid, "layer-blend", "2.0") {
                    let pt = center_array(&node).unwrap();
                    let rect = rect_array(&node);
                    let name = node.get("name").and_then(Value::as_str);
                    input.perform(json!([
                        {"point": pt},
                        {"down": true},
                        {"wait_ms": 50},
                        {"down": false},
                        {"wait_ms": 280},
                        {"capture": state}
                    ]));
                    let ok = dump_a11y(&a11y_helper, &bus_addr, pid, &out_dir.join(format!("{state}.a11y.json")));
                    key_tap(&mut input, 0xff1b, 220);
                    move_neutral(&mut input, width, height);
                    write_state_receipt(
                        &out_dir, state, &theme, width, height, scale, &fixture, layers_rect,
                        rect, name, Some(pt), ok, "captured", "clicked Layers blend selector to open menu",
                    );
                } else {
                    write_state_receipt(
                        &out_dir, state, &theme, width, height, scale, &fixture, layers_rect,
                        None, None, None, false, "skipped", "layer-blend unavailable in AT-SPI",
                    );
                }
            }
            "rename-editor" => {
                let target = query_a11y(&a11y_helper, &bus_addr, pid, "active-layer-name", "2.0")
                    .or_else(|| query_a11y(&a11y_helper, &bus_addr, pid, "active-layer-row", "2.0"));
                if let Some(node) = target {
                    let pt = center_array(&node).unwrap();
                    let rect = rect_array(&node);
                    let name = node.get("name").and_then(Value::as_str);
                    input.perform(json!([
                        {"point": pt},
                        {"down": true},
                        {"wait_ms": 30},
                        {"down": false},
                        {"wait_ms": 60},
                        {"down": true},
                        {"wait_ms": 30},
                        {"down": false},
                        {"wait_ms": 280},
                        {"capture": state}
                    ]));
                    let ok = dump_a11y(&a11y_helper, &bus_addr, pid, &out_dir.join(format!("{state}.a11y.json")));
                    key_tap(&mut input, 0xff1b, 220);
                    move_neutral(&mut input, width, height);
                    write_state_receipt(
                        &out_dir, state, &theme, width, height, scale, &fixture, layers_rect,
                        rect, name, Some(pt), ok, "captured", "double-clicked active layer name to open inline rename",
                    );
                } else {
                    write_state_receipt(
                        &out_dir, state, &theme, width, height, scale, &fixture, layers_rect,
                        None, None, None, false, "skipped", "active-layer-name unavailable in AT-SPI",
                    );
                }
            }
            other => panic!("Unsupported parity capture state for GTK driver: {other}"),
        }
    }

    key_chord(&mut input, 0xffe9, 0xffc1, 200);
    input.finish();
}
