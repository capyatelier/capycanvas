#[path = "parity_resize.rs"]
pub mod resize;
#[path = "parity_workspace.rs"]
pub mod workspace;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::process::{Child, Command, Stdio};

#[derive(Default)]
pub struct ChildGuard {
    children: Vec<Child>,
    atspi_launcher: Option<Child>,
}

impl ChildGuard {
    pub fn push(&mut self, child: Child) -> &mut Child {
        self.children.push(child);
        self.children.last_mut().unwrap()
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        for child in self.children.iter_mut().rev() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(launcher) = self.atspi_launcher.as_mut() {
            if launcher.try_wait().ok().flatten().is_none() {
                let _ = Command::new("/usr/bin/kill").args(["-TERM", &launcher.id().to_string()]).status();
            }
            let _ = launcher.wait();
        }
    }
}

pub fn enable_atspi(guards: &mut ChildGuard, helper: &Path) -> String {
    let launcher = Command::new("/usr/libexec/at-spi-bus-launcher")
        .arg("--launch-immediately")
        .env("ATSPI_DBUS_IMPLEMENTATION", "dbus-daemon")
        .env_remove("G_DEBUG")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn private AT-SPI launcher");
    let pid = launcher.id();
    guards.atspi_launcher = Some(launcher);
    let output = Command::new("/usr/bin/python3").arg(helper)
        .args(["enable", "--launcher-pid", &pid.to_string()])
        .output().expect("enable private AT-SPI bus");
    assert!(output.status.success(), "AT-SPI enable failed: {}", String::from_utf8_lossy(&output.stderr));
    let address = String::from_utf8(output.stdout).expect("utf8 AT-SPI address").trim().to_string();
    assert!(!address.is_empty(), "empty AT-SPI address");
    eprintln!("AT-SPI private launcher {pid}: {address}");

    let registry = Command::new("/usr/libexec/at-spi2-registryd")
        .env("AT_SPI_BUS_ADDRESS", &address)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn at-spi2-registryd");
    guards.push(registry);
    address
}

pub type Rect = [f64; 4];

#[derive(Clone, Copy)]
pub enum Event {
    Point([f64; 2]),
    Button(bool),
    Secondary(bool),
    Key(u32, bool),
    Wheel(i32),
    Wait(u64),
}

pub struct Journey {
    pub target: Option<Rect>,
    pub opener: Option<Rect>,
    pub popup: Option<Rect>,
    pub point: Option<[f64; 2]>,
    pub observed: bool,
    pub before_value: Option<f64>,
    pub after_value: Option<f64>,
    bubble_before: Option<Rect>,
    bubble_drag_from: Option<Rect>,
    bubble_drag_to: Option<[f64; 2]>,
    bubble_after: Option<Rect>,
    captured_unix_ms: u128,
    cleanup: Vec<Event>,
}

impl Journey {
    pub fn finish(&self, perform: impl FnOnce(&[Event])) { perform(&self.cleanup); }

    pub fn write_observation(&self, dir: &Path, state: &str, reduced_motion: Option<bool>, restored_value: Option<f64>) {
        fn number(value: Option<f64>) -> String {
            value.filter(|v| v.is_finite()).map_or_else(|| "null".into(), |v| v.to_string())
        }
        fn coordinates<const N: usize>(value: Option<[f64; N]>) -> String {
            value.filter(|v| v.iter().all(|n| n.is_finite())).map_or_else(|| "null".into(), |v| format!("{v:?}"))
        }
        let run_id = std::env::var("CAPY_PARITY_RUN_ID").unwrap_or_default();
        assert!(run_id.bytes().all(|v| v.is_ascii_alphanumeric() || matches!(v, b'-' | b'_' | b'.')));
        std::fs::write(dir.join(format!("{state}.journey.json")), format!(
            "{{\"run_id\":\"{run_id}\",\"state\":\"{state}\",\"observed\":{},\"before_value\":{},\"after_value\":{},\"restored_value\":{},\"reduced_motion\":{},\"captured_unix_ms\":{},\"target_rect\":{},\"opener_rect\":{},\"input_point\":{},\"bubble_before\":{},\"bubble_drag_from\":{},\"bubble_drag_to\":{},\"bubble_after\":{}}}\n",
            self.observed, number(self.before_value), number(self.after_value), number(restored_value), reduced_motion.map_or("null", |v| if v { "true" } else { "false" }), self.captured_unix_ms,
            coordinates(self.target), coordinates(self.opener), coordinates(self.point), coordinates(self.bubble_before), coordinates(self.bubble_drag_from), coordinates(self.bubble_drag_to), coordinates(self.bubble_after),
        )).expect("write journey observation");
    }
}

pub(crate) fn center(r: Rect) -> [f64; 2] { [r[0] + r[2] * 0.5, r[1] + r[3] * 0.5] }

#[allow(dead_code)]
pub fn empty_rail_below_icons(rail_icon: Rect, panes: &[Rect], icons: &[Rect]) -> Option<Rect> {
    let contains = |r: Rect, p: [f64; 2]| p[0] >= r[0] && p[0] < r[0] + r[2] && p[1] >= r[1] && p[1] < r[1] + r[3];
    let pane = panes.iter().copied().find(|r| contains(*r, center(rail_icon)))?;
    let end = icons.iter().copied().filter(|r| contains(pane, center(*r)))
        .fold(pane[1], |bottom, icon| bottom.max(icon[1] + icon[3]));
    let height = pane[1] + pane[3] - end;
    (height > 8.0).then_some([pane[0], end, pane[2], height])
}

fn query(helper: &Path, bus: &str, pid: u32, kind: &str, format: &str) -> Option<Vec<f64>> {
    let output = Command::new("/usr/bin/python3").arg(helper)
        .args(["query", &pid.to_string(), kind, "--wait", "1.5", "--format", format])
        .env("AT_SPI_BUS_ADDRESS", bus).output().ok()?;
    if !output.status.success() { return None; }
    String::from_utf8(output.stdout).ok()?.split_whitespace().map(|v| v.parse::<f64>().ok().filter(|v| v.is_finite())).collect()
}

pub fn rect(helper: &Path, bus: &str, pid: u32, kind: &str) -> Option<Rect> {
    let r: Rect = query(helper, bus, pid, kind, "rect")?.try_into().ok()?;
    (r[2] > 0.0 && r[3] > 0.0).then_some(r)
}

#[allow(dead_code)]
pub fn value(helper: &Path, bus: &str, pid: u32) -> Option<f64> {
    query(helper, bus, pid, "brush-size-value", "value")?.first().copied()
}

pub(crate) fn click(perform: &mut impl FnMut(&[Event]), point: [f64; 2]) {
    perform(&[Event::Point(point), Event::Wait(100), Event::Button(true), Event::Wait(50), Event::Button(false), Event::Wait(300)]);
}

fn fullscreen() -> [Event; 3] { [Event::Key(0xffc8, true), Event::Key(0xffc8, false), Event::Wait(500)] }

fn escape() -> [Event; 3] { [Event::Key(0xff1b, true), Event::Key(0xff1b, false), Event::Wait(200)] }

pub fn second_fixture(fixture: &str, directory: &Path) -> Option<PathBuf> {
    let source = Path::new(fixture);
    let extension = source.extension()?.to_str()?;
    let target = directory.join(format!("second-parity-photo.{extension}"));
    std::fs::copy(source, &target).ok()?;
    Some(target)
}

pub fn run(
    state: &str,
    neutral: [f64; 2],
    locate: impl FnMut(&str) -> Option<Rect>,
    read_value: impl FnMut() -> Option<f64>,
    prepare: impl FnMut(&str) -> bool,
    perform: impl FnMut(&[Event]),
) -> Option<Journey> {
    let recipes = std::env::var("CAPY_PARITY_JOURNEYS").ok()?;
    let row = recipes.lines().find(|line| line.split('\t').next() == Some(state))?;
    run_recipe(state, row, neutral, locate, read_value, prepare, perform)
}

fn run_recipe(
    state: &str,
    row: &str,
    neutral: [f64; 2],
    mut locate: impl FnMut(&str) -> Option<Rect>,
    mut read_value: impl FnMut() -> Option<f64>,
    mut prepare: impl FnMut(&str) -> bool,
    mut perform: impl FnMut(&[Event]),
) -> Option<Journey> {
    let fields: Vec<_> = row.split('\t').collect();
    let [_, setup, query, action, verify, cleanup, numeric] = fields.as_slice() else { panic!("invalid parity journey {state}") };
    let mut outcome = Journey { target: None, opener: None, popup: None, point: None, observed: false, before_value: None, after_value: None, bubble_before: None, bubble_drag_from: None, bubble_drag_to: None, bubble_after: None, captured_unix_ms: 0, cleanup: vec![Event::Point(neutral), Event::Wait(180)] };
    for step in cleanup.split('|').rev() {
        if step == "escape" { outcome.cleanup.splice(..0, escape()); }
        if step == "fullscreen" { outcome.cleanup.splice(..0, fullscreen()); }
    }
    for setup in setup.split('|').filter(|s| !s.is_empty()) {
        let Some((kind, target)) = setup.split_once(':') else { panic!("invalid parity setup {setup}") };
        if kind == "open-second" {
            if locate("document-tabs").is_none() {
                if !prepare(kind) { return Some(outcome); }
                let deadline = Instant::now() + Duration::from_secs(40);
                while locate("document-tabs").is_none() {
                    if Instant::now() >= deadline { return Some(outcome); }
                    std::thread::sleep(Duration::from_millis(100));
                }
                perform(&[Event::Key(0xffe3, true), Event::Key(0x30, true), Event::Key(0x30, false), Event::Key(0xffe3, false), Event::Wait(400)]);
            }
            continue;
        }
        if kind == "show-panel" || kind == "command" {
            let (tab, label) = if kind == "command" { ("", target) } else { target.split_once('/').expect("panel search recipe") };
            if kind == "show-panel" && locate(query).is_some() { continue; }
            if let Some(rect) = (!tab.is_empty()).then(|| locate(&format!("tab:{tab}"))).flatten() {
                click(&mut perform, center(rect));
                continue;
            }
            perform(&[Event::Key(0xffe3, true), Event::Key(0xffe1, true), Event::Key(0x70, true), Event::Key(0x70, false), Event::Key(0xffe1, false), Event::Key(0xffe3, false), Event::Wait(300)]);
            if locate("command-search").is_none() { return Some(outcome) }
            let mut keys = Vec::new();
            for ch in label.to_lowercase().chars().filter(char::is_ascii) {
                keys.push(Event::Key(ch as u32, true));
                keys.push(Event::Key(ch as u32, false));
            }
            keys.push(Event::Wait(350));
            perform(&keys);
            let Some(rect) = locate(&format!("search-result:{label}")) else { outcome.cleanup.splice(..0, escape()); return Some(outcome) };
            click(&mut perform, center(rect));
            perform(&[Event::Wait(400)]);
            continue;
        }
        if kind == "activate" {
            if locate(&format!("activate:{target}")).is_none() { return Some(outcome); }
            perform(&[Event::Wait(400)]);
            continue;
        }
        if kind == "key" {
            if target == "fullscreen" { perform(&fullscreen()); continue; }
            let (key, shift) = match target { "select-all" => (0x61, false), "close-document" => (0x77, false), "preferences" => (0x2c, false),
                "new-document" => (0x6e, false), "export" => (0x65, true), "command-search" => (0x70, true), _ => panic!("invalid parity shortcut {target}") };
            let modifiers: &[u32] = if shift { &[0xffe3, 0xffe1] } else { &[0xffe3] };
            let mut keys: Vec<Event> = modifiers.iter().map(|&m| Event::Key(m, true)).collect();
            keys.extend([Event::Key(key, true), Event::Key(key, false)]);
            keys.extend(modifiers.iter().rev().map(|&m| Event::Key(m, false)));
            keys.push(Event::Wait(400));
            perform(&keys);
            continue;
        }
        if kind == "collapse-open" {
            let panel = target.strip_prefix("rail:").expect("collapsed panel rail");
            let Some(rail) = locate(target) else { return Some(outcome) };
            let mounted = format!("mounted-panel:{panel}");
            if locate(&mounted).is_some() {
                click(&mut perform, center(rail));
                if locate(&mounted).is_some() { return Some(outcome); }
            }
            continue;
        }
        if kind == "enable-drawer" {
            let Some(rect) = locate(target) else { return Some(outcome); };
            perform(&[Event::Point(center(rect)), Event::Secondary(true), Event::Wait(50), Event::Secondary(false), Event::Wait(300)]);
            if let Some(option) = locate("drawer-setting-off") {
                click(&mut perform, center(option));
            } else if locate("drawer-setting-on").is_some() {
                perform(&escape());
            } else {
                outcome.cleanup.splice(..0, escape());
                return Some(outcome);
            }
            continue;
        }
        if kind == "ensure-bubble" {
            outcome.bubble_before = locate("native-bubble");
            if outcome.bubble_before.is_some() {
                outcome.bubble_after = outcome.bubble_before;
                continue;
            }
        }
        let Some(rect) = locate(target) else { return Some(outcome) };
        match kind {
            "click" => click(&mut perform, center(rect)),
            "drag" | "ensure-bubble" => {
                let p = center(rect);
                perform(&[Event::Point(p), Event::Button(true), Event::Wait(50), Event::Point([(p[0] + neutral[0]) * 0.5, (p[1] + neutral[1]) * 0.5]), Event::Wait(80), Event::Point(neutral), Event::Wait(150), Event::Button(false), Event::Wait(300)]);
                if kind == "ensure-bubble" {
                    outcome.bubble_drag_from = Some(rect);
                    outcome.bubble_drag_to = Some(neutral);
                    outcome.bubble_after = locate("native-bubble");
                }
            }
            _ => panic!("invalid parity setup action {kind}"),
        }
    }
    let Some(rect) = locate(query) else { return Some(outcome) };
    outcome.opener = Some(rect);
    outcome.target = Some(rect);
    let point = center(rect);
    outcome.point = Some(point);
    if *numeric == "1" { outcome.before_value = read_value(); }
    match *action {
        "view" => {
            let p = if (neutral[0] - point[0]).abs() < rect[2] * 0.5 && (neutral[1] - point[1]).abs() < rect[3] * 0.5 { [neutral[0], neutral[1] + rect[3] * 0.5 + 60.0] } else { neutral };
            perform(&[Event::Point(p), Event::Wait(250)]); outcome.point = None;
        }
        "hover" | "switch-menu" => perform(&[Event::Point(point), Event::Wait(250)]),
        "tooltip" => perform(&[Event::Point(point), Event::Wait(750)]),
        "hold" => perform(&[Event::Point(point), Event::Wait(140), Event::Button(true), Event::Wait(800), Event::Button(false), Event::Wait(400)]),
        "menu" | "click" => click(&mut perform, point),
        "context" => perform(&[Event::Point(point), Event::Wait(100), Event::Secondary(true), Event::Wait(50), Event::Secondary(false), Event::Wait(300)]),
        "press" | "drag-size" | "scrub-size" => {
            perform(&[Event::Point(point), Event::Wait(140), Event::Button(true), Event::Wait(100)]);
            outcome.cleanup.insert(0, Event::Button(false));
            if *numeric == "1" && !cleanup.split('|').any(|step| step == "escape") { outcome.cleanup.splice(..0, escape()); }
            if *action != "press" {
                let to = if *action == "drag-size" { [point[0] + rect[2] * 0.2, point[1]] } else { [point[0], point[1] - 16.0] };
                perform(&[Event::Point(to), Event::Wait(180)]);
                outcome.point = Some(to);
            }
        }
        "wheel" => {
            perform(&[Event::Point(point), Event::Wheel(4), Event::Wait(550)]);
            outcome.cleanup.splice(..0, [Event::Wheel(-4), Event::Wait(450)]);
        }
        _ => panic!("invalid parity action {action}"),
    }
    if *numeric == "1" { outcome.after_value = read_value(); }
    if !verify.is_empty() {
        let verified = locate(verify);
        if matches!(*action, "menu" | "switch-menu" | "tooltip" | "context") {
            outcome.popup = verified;
            outcome.target = verified;
        } else { outcome.target = verified; }
        outcome.observed = verified.is_some();
    } else { outcome.observed = locate(query).is_some(); }
    for rect in cleanup.split('|').rev().filter_map(|step| step.strip_prefix("click:")).filter_map(&mut locate).collect::<Vec<_>>() {
        outcome.cleanup.splice(..0, [Event::Point(center(rect)), Event::Wait(100), Event::Button(true), Event::Wait(50), Event::Button(false), Event::Wait(300)]);
    }
    outcome.captured_unix_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |v| v.as_millis());
    Some(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_unavailable_records_actual_drag_and_failed_observation() {
        let source = [12.0, 30.0, 36.0, 36.0];
        let center = [720.0, 450.0];
        let result = run_recipe("bubbles", "bubbles\tensure-bubble:button:G-Pen\tnative-bubble\tview\t\t\t0", center,
            |kind| (kind == "button:G-Pen").then_some(source), || None, |_| false, |_| {},
        ).unwrap();
        assert_eq!(result.bubble_before, None);
        assert_eq!(result.bubble_drag_from, Some(source));
        assert_eq!(result.bubble_drag_to, Some(center));
        assert_eq!(result.bubble_after, None);
        assert!(!result.observed);
        assert_eq!(result.target, None);
    }

    #[test]
    fn held_readout_releases_before_dismissing_the_editor_but_drag_cancels_before_release() {
        let rect = [268.0, 386.0, 52.0, 26.0];
        for (action, cleanup, expected) in [("press", "escape", "release"), ("scrub-size", "", "escape")] {
            let row = format!("number\t\tsize-readout\t{action}\t\t{cleanup}\t1");
            let outcome = run_recipe("number", &row, [720.0, 450.0],
                |_| Some(rect), || Some(18.0), |_| false, |_| {}).unwrap();
            assert!(outcome.observed);
            outcome.finish(|events| match expected {
                "release" => assert!(matches!(events, [Event::Button(false), Event::Key(0xff1b, true), ..])),
                _ => assert!(matches!(events, [Event::Key(0xff1b, true), Event::Key(0xff1b, false), Event::Wait(_), Event::Button(false), ..])),
            });
        }
    }

    #[test]
    fn chained_cleanup_escapes_every_open_layer_before_returning_to_neutral() {
        let row = "nested\t\tdialog:Edit Color\tview\t\tescape|escape\t0";
        let outcome = run_recipe("nested", row, [720.0, 450.0], |_| Some([360.0, 150.0, 720.0, 600.0]), || None, |_| false, |_| {}).unwrap();
        outcome.finish(|events| assert!(matches!(events, [
            Event::Key(0xff1b, true), Event::Key(0xff1b, false), Event::Wait(_),
            Event::Key(0xff1b, true), Event::Key(0xff1b, false), Event::Wait(_), Event::Point(_), Event::Wait(_),
        ])));
    }

    #[test]
    fn context_action_secondary_clicks_the_target_and_records_the_open_menu() {
        let row = [1150.0, 627.0, 242.0, 40.0];
        let menu = [1170.0, 37.0, 203.0, 610.0];
        let mut secondary = Vec::new();
        let result = run_recipe("ctx-layer-row", "ctx-layer-row\t\tactive-layer-row\tcontext\tpopup:\tescape\t0", [720.0, 450.0],
            |kind| match kind { "active-layer-row" => Some(row), "popup:" => Some(menu), _ => None },
            || None, |_| false, |events| secondary.extend(events.iter().filter_map(|e| match e { Event::Secondary(down) => Some(*down), _ => None })),
        ).unwrap();
        assert_eq!(secondary, vec![true, false]);
        assert_eq!((result.opener, result.popup, result.point), (Some(row), Some(menu), Some(center(row))));
        assert!(result.observed);
    }

    #[test]
    fn empty_rail_excludes_other_columns_and_mounted_icons() {
        let rail = [1398.0, 182.0, 36.0, 36.0];
        let pane = [1398.0, 48.0, 36.0, 820.0];
        let other = [0.0, 48.0, 36.0, 820.0];
        assert_eq!(empty_rail_below_icons(rail, &[other, pane], &[rail, [1398.0, 220.0, 36.0, 36.0], [0.0, 700.0, 36.0, 36.0]]),
            Some([1398.0, 256.0, 36.0, 612.0]));
        assert!(empty_rail_below_icons(rail, &[pane], &[rail, [1398.0, 830.0, 36.0, 36.0]]).is_none());
    }

    #[test]
    fn collapsed_columns_setup_closes_an_open_projection_once() {
        use std::cell::Cell;
        let rail = [200., 60., 32., 32.];
        let body = [48., 60., 152., 220.];
        let open = Cell::new(true);
        let clicks = Cell::new(0);
        for _ in 0..2 {
            let r = run_recipe("collapsed-columns", "collapsed-columns\tcollapse-open:rail:Layers\trail:Layers\tview\t\t\t0", [0.,0.],
                |k| match k { "rail:Layers" => Some(rail), "mounted-panel:Layers" => open.get().then_some(body), _ => None },
                || None, |_| false, |events| if events.iter().any(|e|matches!(e,Event::Button(true))) { clicks.set(clicks.get()+1); open.set(!open.get()); });
            assert!(r.unwrap().observed && !open.get());
        }
        assert_eq!(clicks.get(), 1);
    }

    #[test]
    fn drawer_setup_uses_secondary_native_option_before_rail_click() {
        let rail = [1398.0, 182.0, 36.0, 36.0];
        let empty = [1398.0, 270.0, 36.0, 550.0];
        let option = [1200.0, 200.0, 150.0, 30.0];
        let drawer = [1100.0, 150.0, 292.0, 500.0];
        let mut points = Vec::new();
        let mut secondary = Vec::new();
        let result = run_recipe("drawer", "drawer\tenable-drawer:rail-empty:Layers\trail:Layers\tclick\tnative-drawer\tescape\t0", [720.0, 450.0],
            |kind| match kind { "rail-empty:Layers" => Some(empty), "rail:Layers" => Some(rail), "drawer-setting-off" => Some(option), "native-drawer" => Some(drawer), _ => None },
            || None, |_| false, |events| for event in events { match event { Event::Point(p) => points.push(*p), Event::Secondary(down) => secondary.push(*down), _ => {} } },
        ).unwrap();
        assert_eq!(secondary, vec![true, false]);
        assert_eq!(points, vec![center(empty), center(option), center(rail)]);
        assert_eq!(result.opener, Some(rail));
        assert_eq!(result.target, Some(drawer));
        assert!(result.observed);
    }

    #[test]
    fn drawer_unavailable_retains_clicked_opener_not_as_target() {
        let rail = [1398.0, 182.0, 36.0, 36.0];
        let result = run_recipe("drawer", "drawer\t\trail:Layers\tclick\tnative-drawer\tescape\t0", [720.0, 450.0],
            |kind| (kind == "rail:Layers").then_some(rail), || None, |_| false, |_| {},
        ).unwrap();
        assert_eq!(result.opener, Some(rail));
        assert_eq!(result.point, Some([1416.0, 200.0]));
        assert_eq!(result.target, None);
        assert!(!result.observed);
    }
}
