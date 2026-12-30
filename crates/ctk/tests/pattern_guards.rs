use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const SCOPE: [&str; 12] = [
    "ctk", "ctk-runtime", "ctk-scene", "ctk-render", "ctk-wayland", "ctk-win32", "ctk-android", "ctk-apple", "ctk-web",
    "layer-ui-kit", "layer-ui-app", "layer-ui-owner",
];

const CURSOR_WRITERS: [&str; 4] = ["set_hovered_cursor(", "set_capture_cursor(", "set_capture_cursor_mode(", "set_canvas_cursor_hint("];

const CURSOR_WRITER_ALLOW: [(&str, usize, &str); 5] = [
    ("ctk/src/host.rs", 11, "INP-3: WindowShell caches the hovered and capture cursor; compute them in the per-frame resolver"),
    ("layer-ui-app/src/bubbles.rs", 1, "sweep #14: the capturing part declares Grabbing"),
    ("layer-ui-app/src/header.rs", 1, "sweep #14: the capturing part declares Grabbing"),
    ("layer-ui-app/src/host.rs", 1, "P3-5: the owner's canvas cursor hint becomes a resolver input"),
    ("layer-ui-app/src/workspace.rs", 2, "sweep #14: the capturing part declares Grabbing"),
];

const STORED_INTERACTION: [&str; 10] = ["hover", "hovered", "pressed", "armed", "inside", "entered", "over", "dragging", "highlight", "highlighted"];

const STORED_INTERACTION_ALLOW: [(&str, usize, &str); 16] = [
    ("ctk-apple/src/pencil.rs", 1, "hover_roll: whether this hover reports barrel roll, device evidence rather than interaction state"),
    ("ctk-apple/src/shell.rs", 1, "P2-7: pointer_inside, use the capture-lost input"),
    ("ctk-runtime/src/router.rs", 4, "INP-2 next: pointer_over_chrome, content_hover and pen_over_chrome from the sample and presented hits; RouterInput::PointerButton.pressed is input"),
    ("ctk-runtime/src/state.rs", 2, "P7-4: the one pointer sample; ctk's copy goes"),
    ("ctk-wayland/src/shell.rs", 1, "not interaction state: IME enter"),
    ("ctk/src/component.rs", 2, "INP-2 resolver output: hovered, and pressed scoped to the capture"),
    ("ctk/src/host.rs", 2, "INP-3 and P7-4: hovered_cursor and the second hover sample"),
    ("ctk/src/interaction.rs", 2, "INP-2 resolver snapshot type"),
    ("ctk/src/overlay/stack.rs", 1, "rule (b): single menu highlight owner on PopupModel"),
    ("ctk/src/pointer.rs", 1, "INP-3 resolver input"),
    ("ctk/src/widget/tab_bar.rs", 2, "presentation inputs: hover edge and drag flag passed into paint"),
    ("layer-ui-app/src/panels/color.rs", 1, "P1-2: press tracker onto ctk button press"),
    ("layer-ui-kit/src/components/layer_row.rs", 1, "presentation input: drag flag passed into paint"),
    ("layer-ui-kit/src/components/surface.rs", 1, "presentation input: drag flag passed into paint"),
    ("layer-ui-kit/src/theme.rs", 3, "not interaction state: the title bar's and dock tabs' hover glass materials"),
    ("layer-ui-owner/src/owner_state.rs", 1, "input, not state: OwnerMsg::Key carries whether the key is pressed"),
];

const PHASE_AND_DEVICE_ALLOW: [(&str, usize, &str); 24] = [
    ("layer-ui-app/src/brush_settings.rs", 1, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/bubbles.rs", 1, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/calibration.rs", 2, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/dialogs.rs", 4, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/header.rs", 11, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/host.rs", 1, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/overlays.rs", 3, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/panels/color.rs", 5, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/panels/gradient.rs", 5, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/panels/layers.rs", 9, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/panels/mod.rs", 4, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/panels/navigator.rs", 5, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/panels/palettes.rs", 1, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/panels/proof.rs", 5, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/panels/properties.rs", 5, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/panels/tool_settings.rs", 1, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/panels/toolbar.rs", 5, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/phone.rs", 9, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/scene.rs", 3, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/workspace.rs", 11, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-app/src/zoom.rs", 1, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-kit/src/components/bubble/contact.rs", 7, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-kit/src/components/curve.rs", 6, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
    ("layer-ui-kit/src/components/form.rs", 18, "audit 2-3: per-phase and per-device branches move onto ctk claims and gesture tokens"),
];

const APP_THRESHOLD_ALLOW: [(&str, usize, &str); 2] = [
    ("layer-ui-app/src/host.rs", 1, "audit 2b/5: the notice timeout and canvas-bar delay move into shared policy"),
    ("layer-ui-app/src/overlays.rs", 1, "audit 2b/5: the notice timeout and canvas-bar delay move into shared policy"),
];

const RECT_LOOKUP_ALLOW: [(&str, usize, &str); 8] = [
    ("layer-ui-app/src/a11y/canvas.rs", 1, "audit 7: rect lookups use the scroll-aware rect_of"),
    ("layer-ui-app/src/a11y/panels.rs", 1, "audit 7: rect lookups use the scroll-aware rect_of"),
    ("layer-ui-app/src/brush_settings.rs", 1, "audit 7: rect lookups use the scroll-aware rect_of"),
    ("layer-ui-app/src/calibration.rs", 1, "audit 7: rect lookups use the scroll-aware rect_of"),
    ("layer-ui-app/src/header.rs", 1, "audit 7: rect lookups use the scroll-aware rect_of"),
    ("layer-ui-app/src/host.rs", 1, "audit 7: rect lookups use the scroll-aware rect_of"),
    ("layer-ui-app/src/overlays.rs", 3, "audit 7: rect lookups use the scroll-aware rect_of"),
    ("layer-ui-app/src/workspace.rs", 2, "audit 7: rect lookups use the scroll-aware rect_of"),
];

const APP_DEADLINE_ALLOW: [(&str, usize, &str); 1] = [
    ("layer-ui-app/src/host.rs", 6, "audit 5: held-key repeat moves onto ctk deadlines"),
];

const APP_TWEEN_ALLOW: [(&str, usize, &str); 2] = [
    ("layer-ui-app/src/scene.rs", 1, "audit 6: drawer and progress tweens move onto ctk Transition"),
    ("layer-ui-app/src/workspace.rs", 2, "audit 6: drawer and progress tweens move onto ctk Transition"),
];

const ESTIMATED_WIDTH_ALLOW: [(&str, usize, &str); 0] = [];

const APP_AND_KIT: [&str; 2] = ["layer-ui-app", "layer-ui-kit"];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "tests" { sources(&path, out); }
        } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") && !name.ends_with("_test.rs") {
            out.push(path);
        }
    }
}

fn production_lines(path: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap();
    let mut lines = Vec::new();
    let mut test_module = false;
    for line in text.lines() {
        if line.starts_with("#[cfg(test)]") { test_module = true; }
        if !test_module { lines.push(line.to_owned()); }
    }
    lines
}

fn scan(matches: impl Fn(&str) -> usize) -> BTreeMap<String, usize> { scan_in(&SCOPE, matches) }

fn scan_in(scope: &[&str], matches: impl Fn(&str) -> usize) -> BTreeMap<String, usize> {
    scan_workspace(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap(), scope, matches)
}

fn scan_workspace(workspace: &Path, scope: &[&str], matches: impl Fn(&str) -> usize) -> BTreeMap<String, usize> {
    let mut found = BTreeMap::new();
    for krate in scope {
        let mut files = Vec::new();
        sources(&workspace.join(krate).join("src"), &mut files);
        for file in files {
            let count: usize = production_lines(&file).iter().map(|line| matches(line.trim_start())).sum();
            if count > 0 {
                found.insert(file.strip_prefix(workspace).unwrap().to_string_lossy().into_owned(), count);
            }
        }
    }
    found
}

fn assert_allowed(rule: &str, found: BTreeMap<String, usize>, allowed: &[(&str, usize, &str)]) {
    let allowed: BTreeMap<String, usize> = allowed.iter().map(|(file, count, _)| ((*file).to_owned(), *count)).collect();
    assert!(found == allowed, "{rule}: production sites changed. Move new sites onto the INP model instead of adding them; \
        shrink the allow-list when a row removes some.\nfound:   {found:?}\nallowed: {allowed:?}");
}

#[test]
fn g1_only_the_cursor_resolver_writes_the_cursor() {
    let found = scan(|line| if line.starts_with("pub fn") || line.starts_with("fn") || line.starts_with("pub(crate) fn") { 0 }
        else { CURSOR_WRITERS.iter().map(|writer| line.matches(writer).count()).sum() });
    assert_allowed("G1 cursor writers", found, &CURSOR_WRITER_ALLOW);
}

#[test]
fn g2a_interaction_state_is_derived_not_stored_in_fields() {
    let found = scan(|line| {
        let Some((name, ty)) = line.trim_start_matches("pub(crate) ").trim_start_matches("pub ").split_once(": ") else { return 0 };
        let primitive = ["bool,", "u8,", "u16,", "u32,", "u64,", "usize,", "i32,", "i64,", "f32,", "f64,"].contains(&ty);
        let field = !name.contains([' ', '(', '.', '=']) && ty.ends_with(',')
            && (primitive || ty.starts_with(|c: char| c.is_ascii_uppercase() || c == '(' || c == '[' || c == '&'))
            && !["None", "Some(", "Default::", "Vec::new", "HashMap::new", "Self"].iter().any(|value| ty.starts_with(value));
        usize::from(field && !ty.starts_with("Color") && name.split('_').any(|word| STORED_INTERACTION.contains(&word)))
    });
    assert_allowed("G2a stored interaction fields", found, &STORED_INTERACTION_ALLOW);
}

fn count(line: &str, patterns: &[&str]) -> usize { patterns.iter().map(|pattern| line.matches(pattern).count()).sum() }

#[test]
fn g3_phase_and_device_branches_live_in_ctk_claims() {
    let found = scan_in(&APP_AND_KIT, |line| count(line, &["PointerPhase::", "PointerSource::", ".is_touch()", ".is_pen()"]));
    assert_allowed("G3 per-phase and per-device branches", found, &PHASE_AND_DEVICE_ALLOW);
}

#[test]
fn g4_the_app_declares_no_thresholds_or_delays() {
    let found = scan_in(&APP_AND_KIT[..1], |line| {
        let declared = line.trim_start_matches("pub(crate) ").trim_start_matches("pub ").strip_prefix("const ").and_then(|rest| rest.split_once(':'));
        usize::from(declared.is_some_and(|(name, _)| ["SLOP", "THRESHOLD", "_NS"].iter().any(|word| name.contains(word))))
    });
    assert_allowed("G4 app thresholds and delays", found, &APP_THRESHOLD_ALLOW);
}

#[test]
fn g5_double_clicks_come_from_ctk() {
    let found = scan_in(&APP_AND_KIT, |line| {
        count(line, &["DoubleClickTracker", "TapSequence"])
            + if line.to_lowercase().contains("click") { count(line, &[".record("]) } else { 0 }
    });
    assert_allowed("G5 app and kit click trackers", found, &[]);
}

#[test]
fn g6_rect_lookups_use_rect_of() {
    let found = scan_in(&APP_AND_KIT[..1], |line| count(line, &["hits().iter()", ".hits.iter()", ".iter().find_map(|(rect"]));
    assert_allowed("G6 rect lookups that ignore scrolling; use rect_of", found, &RECT_LOOKUP_ALLOW);
}

#[test]
fn g7_deadlines_are_scheduled_through_ctk() {
    let found = scan_in(&APP_AND_KIT[..1], |line| count(line, &["now_ns >=", "now_ns.saturating_sub(", "deadline", "next_timer_ns"])
        + usize::from(line.contains("saturating_add(") && line.contains("_000_000")));
    assert_allowed("G7 app deadlines", found, &APP_DEADLINE_ALLOW);
}

#[test]
fn g8_animation_progress_comes_from_ctk_transitions() {
    let found = scan_in(&APP_AND_KIT[..1], |line| count(line, &["elapsed", "start_ns", ".sample("]));
    assert_allowed("G8 app animation progress", found, &APP_TWEEN_ALLOW);
}

#[test]
fn g9_label_widths_are_measured() {
    let found = scan_in(&APP_AND_KIT[1..], |line| count(line, &[".chars().count() as f32 *"]));
    assert_allowed("G9 estimated label widths", found, &ESTIMATED_WIDTH_ALLOW);
}

const MODIFIER_POLICY: &str = "ctk/src/text_edit.rs";

fn modifier_reads(line: &str) -> usize {
    ["ctrl", "logo"].iter().map(|field| {
        let read = format!(".{field}");
        let reads = line.match_indices(&read)
            .filter(|(at, _)| !line[at + read.len()..].starts_with(|next: char| next.is_alphanumeric() || next == '_'))
            .count();
        reads + line.matches(&format!("{field}: true")).count()
    }).sum()
}

#[test]
fn g11_shortcuts_and_text_editing_ask_the_primary_modifier() {
    let mut found = scan(modifier_reads);
    found.remove(MODIFIER_POLICY);
    assert_allowed("G11 direct Ctrl or Command reads; ask KeyModifiers::primary, word or shortcut", found, &[]);
}

#[test]
fn g11_finds_planted_direct_modifier_checks() {
    for planted in ["if key.modifiers.ctrl && !key.modifiers.alt { select_all() }", "let held = modifiers.logo;",
        "KeyModifiers { ctrl: true, ..Default::default() }", "KeyModifiers { logo: true, shift, ..plain }"] {
        assert_eq!(modifier_reads(planted), 1, "{planted}");
    }
    assert_eq!(modifier_reads("key.modifiers.ctrl || key.modifiers.logo"), 2);
    let workspace = Path::new(env!("CARGO_TARGET_TMPDIR")).join("g11-planted");
    let source = workspace.join("planted/src");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("lib.rs"), "fn select_all(key: &KeyPress) -> bool { key.modifiers.ctrl }\n#[cfg(test)]\nmod tests { fn t(m: KeyModifiers) { m.logo; } }\n").unwrap();
    let found = scan_workspace(&workspace, &["planted"], modifier_reads);
    std::fs::remove_dir_all(&workspace).unwrap();
    assert_eq!(found, BTreeMap::from([("planted/src/lib.rs".to_owned(), 1)]));
    for allowed in ["event.ctrl_key()", "modifiers.primary_chord()", "ctrl: down(VK_CONTROL.0 as i32),", "let ctrl_tab = tab.clone();", "modifiers.logo_hint"] {
        assert_eq!(modifier_reads(allowed), 0, "{allowed}");
    }
}

const SHELLS: [&str; 5] = ["ctk-apple", "ctk-android", "ctk-wayland", "ctk-web", "ctk-win32"];

fn shells_without_modifier_state<'a>(workspace: &Path, shells: &[&'a str]) -> Vec<&'a str> {
    let found = scan_workspace(workspace, shells, |line| line.matches("KeyEvent::Modifiers(").count());
    shells.iter().copied().filter(|shell| !found.keys().any(|file| file.starts_with(&format!("{shell}/")))).collect()
}

#[test]
fn g12_every_shell_reports_its_modifier_keys_as_modifier_state() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    assert_eq!(shells_without_modifier_state(workspace, &SHELLS), Vec::<&str>::new(),
        "G12: a shell that never sends KeyEvent::Modifiers leaves ctk unable to hold Shift, Ctrl, Alt or the logo key");
    let planted = Path::new(env!("CARGO_TARGET_TMPDIR")).join("g12-planted");
    for (shell, source) in [("reports", "fn modifier(state: KeyModifiers) { route(KeyEvent::Modifiers(state)); }\n"),
        ("drops", "fn modifier(key: u16) -> bool { key == VK_MENU }\n#[cfg(test)]\nmod tests { fn t() { KeyEvent::Modifiers(state); } }\n")] {
        std::fs::create_dir_all(planted.join(shell).join("src")).unwrap();
        std::fs::write(planted.join(shell).join("src/lib.rs"), source).unwrap();
    }
    let missing = shells_without_modifier_state(&planted, &["reports", "drops"]);
    std::fs::remove_dir_all(&planted).unwrap();
    assert_eq!(missing, ["drops"]);
}

const BROWSER_GRAPH: [&str; 22] = [
    "apps/layer-web-gpu", "crates/contact-gestures", "crates/content-input", "crates/ctk", "crates/ctk-loop", "crates/ctk-render",
    "crates/ctk-runtime", "crates/ctk-scene", "crates/ctk-web", "crates/display-geometry", "crates/layer-canvas-host", "crates/layer-color",
    "crates/layer-core", "crates/layer-engine", "crates/layer-host", "crates/layer-render", "crates/layer-render-wgpu", "crates/layer-ui",
    "crates/layer-ui-app", "crates/layer-ui-kit", "crates/layer-ui-owner", "crates/layer-workspace",
];

const BLOCKING_WAITS: [&str; 6] = ["block_on(", ".recv()", "recv_timeout(", ".wait()", "wait_timeout(", "Condvar"];

const BROWSER_BLOCKING_ALLOW: [(&str, usize, &str); 10] = [
    ("crates/ctk-loop/src/lib.rs", 1, "ExitWait::join: the browser host's exit signal is Detached; only thread hosts join"),
    ("crates/ctk-runtime/src/app.rs", 2, "wait_closed and sync_compositor: native launcher and test helpers; no browser caller"),
    ("crates/ctk-runtime/src/platform.rs", 1, "ShellExit::join: native shells only; the browser shell is Detached"),
    ("crates/ctk-runtime/src/state.rs", 3, "PresentCount and WindowClosed condvars: waited only by native test helpers"),
    ("crates/ctk/src/style/text_measure.rs", 4, "the font loader thread's receive loop and idle condvar; the browser loads fonts without the thread"),
    ("crates/layer-core/src/raster.rs", 5, "Publication::wait for native workers; browser readers take the outcome or register a waker"),
    ("crates/layer-host/src/session_stores.rs", 1, "StoreReply::wait_on_worker: native storage workers; browser callers await the reply"),
    ("crates/layer-render-wgpu/src/compile/web.rs", 2, "Shared::wait returns the queue-change future the driver awaits"),
    ("crates/layer-ui-owner/src/app.rs", 6, "GpuApp request helpers for native drivers and tests; no browser caller"),
    ("crates/layer-ui/src/document_sessions.rs", 1, "trim_wait returns the pressure trim to await; it does not block"),
];

fn browser_cfg(predicate: &str) -> bool {
    let predicate = predicate.trim();
    let arguments = |name: &str| predicate.strip_prefix(name).and_then(|rest| rest.strip_prefix('(')).and_then(|rest| rest.strip_suffix(')')).map(split_cfg);
    if let Some(items) = arguments("all") { return items.iter().all(|item| browser_cfg(item)); }
    if let Some(items) = arguments("any") { return items.iter().any(|item| browser_cfg(item)); }
    if let Some(items) = arguments("not") { return !browser_cfg(&items[0]); }
    match predicate.split_once('=').map(|(key, value)| (key.trim(), value.trim().trim_matches('"'))) {
        Some(("target_arch", arch)) => arch == "wasm32",
        Some(("target_family", family)) => family == "wasm",
        Some(("target_os" | "target_vendor" | "target_env", _)) => false,
        Some(("feature", feature)) => !matches!(feature, "test-support" | "native"),
        _ => !matches!(predicate, "test" | "unix" | "windows" | "debug_assertions"),
    }
}

fn split_cfg(list: &str) -> Vec<String> {
    let (mut items, mut depth, mut current) = (Vec::new(), 0, String::new());
    for character in list.chars() {
        match character {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => { items.push(std::mem::take(&mut current)); continue; }
            _ => {}
        }
        current.push(character);
    }
    if !current.trim().is_empty() { items.push(current); }
    items
}

fn cfg_lines(path: &Path, modules: &mut Vec<PathBuf>, keep_cfg: fn(&str) -> bool) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap();
    let dir = if path.file_name().is_some_and(|name| name == "lib.rs" || name == "mod.rs" || name == "main.rs") {
        path.parent().unwrap().to_path_buf()
    } else {
        path.with_extension("")
    };
    let (mut lines, mut skipping, mut excluded, mut module_path, mut depth, mut header) = (Vec::new(), None, false, None, 0i64, false);
    for line in text.lines() {
        let trimmed = line.trim();
        let opened = line.matches('{').count() as i64 - line.matches('}').count() as i64;
        if let Some(start) = skipping {
            depth += opened;
            if depth <= start { skipping = None; }
            continue;
        }
        if let Some(predicate) = trimmed.strip_prefix("#[cfg(").and_then(|rest| rest.strip_suffix(")]")) {
            excluded |= !keep_cfg(predicate);
            continue;
        }
        if let Some(file) = trimmed.strip_prefix("#[path").and_then(|rest| rest.split('"').nth(1)) {
            module_path = Some(path.parent().unwrap().join(file));
            continue;
        }
        if trimmed.starts_with("#[") { continue; }
        let item_excluded = std::mem::take(&mut excluded);
        let declared = std::mem::take(&mut module_path);
        if item_excluded {
            if opened > 0 { skipping = Some(depth); depth += opened; }
            else if !trimmed.ends_with(';') && !(trimmed.ends_with(',') && !header) { excluded = true; header = true; continue; }
            header = false;
            continue;
        }
        let module = trimmed.trim_start_matches("pub(crate) ").trim_start_matches("pub(super) ").trim_start_matches("pub ").strip_prefix("mod ");
        if let Some(name) = module.and_then(|rest| rest.strip_suffix(';')) {
            let named = [dir.join(format!("{name}.rs")), dir.join(name).join("mod.rs")];
            modules.extend(declared.into_iter().chain(named.into_iter().filter(|file| file.exists())).take(1));
        }
        depth += opened;
        lines.push(trimmed.to_owned());
    }
    lines
}

#[test]
fn g10_no_browser_turn_blocks_on_work_a_later_turn_does() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let mut found = BTreeMap::new();
    for krate in BROWSER_GRAPH {
        let source = root.join(krate).join("src");
        let mut modules = vec![if source.join("lib.rs").exists() { source.join("lib.rs") } else { source.join("main.rs") }];
        while let Some(file) = modules.pop() {
            let hits: usize = cfg_lines(&file, &mut modules, browser_cfg).iter().map(|line| count(line, &BLOCKING_WAITS)).sum();
            if hits > 0 { found.insert(file.strip_prefix(root).unwrap().to_string_lossy().into_owned(), hits); }
        }
        let manifest = std::fs::read_to_string(root.join(krate).join("Cargo.toml")).unwrap();
        let mut section = String::new();
        for line in manifest.lines() {
            if line.starts_with('[') { section = line.to_owned(); }
            let browser_section = !section.contains("dev-dependencies") && !section.contains("not(target_arch = \"wasm32\")") && section != "[features]";
            assert!(!(browser_section && line.starts_with("pollster") && !line.contains("optional = true")), "{krate}: pollster is a native-only dependency, found in {section}");
        }
    }
    let allowed: BTreeMap<String, usize> = BROWSER_BLOCKING_ALLOW.iter().map(|(file, count, _)| ((*file).to_owned(), *count)).collect();
    assert!(found == allowed, "G10 blocking waits compiled for the browser: register the wait's producer and return instead.\nfound:   {found:?}\nallowed: {allowed:?}");
}

const OPTIMISTIC_FIELD_ALLOW: [(&str, usize, &str); 2] = [
    ("layer-ui-app/src/host.rs", 1, "per-frame layout projection resolved from DirectDrag"),
    ("layer-ui-app/src/panel_ctx.rs", 1, "per-frame proof projection resolved from OptimisticValue"),
];

fn unsequenced_optimistic_field(line: &str) -> usize {
    let Some((name, ty)) = line.trim_start_matches("pub(crate) ").trim_start_matches("pub(super) ").trim_start_matches("pub ").split_once(": ") else { return 0 };
    let field = !name.contains([' ', '(', '.', '=']) && ty.ends_with(',')
        && (ty.starts_with(|c: char| c.is_ascii_uppercase() || c == '(' || c == '[' || c == '&')
            || ty.starts_with("ctk::"))
        && !["None", "Some(", "Default::", "Vec::new", "HashMap::new", "Self"].iter().any(|value| ty.starts_with(value));
    let uses_ctk = ty.starts_with("Optimistic") || ty.starts_with("ctk::Optimistic")
        || ty.starts_with("DirectDrag") || ty.starts_with("ctk::DirectDrag");
    usize::from(field && name.starts_with("optimistic_") && !uses_ctk)
}

#[test]
fn g13_optimistic_state_is_sequence_gated_through_ctk() {
    let found = scan_in(&APP_AND_KIT, unsequenced_optimistic_field);
    assert_allowed("G13 unsequenced optimistic fields; use ctk::OptimisticValue or ctk::DirectDrag", found, &OPTIMISTIC_FIELD_ALLOW);
    assert_eq!(unsequenced_optimistic_field("optimistic_rename_layer: Option<u64>,"), 1);
    assert_eq!(unsequenced_optimistic_field("optimistic_sdr: ctk::OptimisticValue<SdrRendition>,"), 0);
    assert_eq!(unsequenced_optimistic_field("optimistic_drag: DirectDrag<Kind>,"), 0);
}

#[test]
fn g14_apple_presents_immediately_without_low_latency_events() {
    let uses = |call| scan_in(&["ctk-apple"], move |line| count(line, &[call]));
    let view_links = uses("UIUpdateLink::updateLinkForView(");
    assert!(view_links.is_empty(), "G14 view-bound update links: {view_links:?}");
    assert_eq!(uses("setWantsImmediatePresentation("), BTreeMap::from([("ctk-apple/src/uikit.rs".into(), 1)]));
    let low_latency = uses("setWantsLowLatencyEventDispatch(");
    assert!(low_latency.is_empty(), "G14 low-latency events beside immediate presentation crash iPadOS when the screen keyboard opens: {low_latency:?}");
}

#[test]
fn g15_web_non_text_surface_policy_is_centralized_with_webkit_guards() {
    let raw_selection_styles = scan_in(&["ctk-web"], |line| count(line, &["\"user-select\"", "\"-webkit-user-select\"", "\"-webkit-touch-callout\"", "\"touch-action\""]));
    assert_eq!(
        raw_selection_styles,
        BTreeMap::from([("ctk-web/src/surface_policy.rs".into(), 7)]),
        "G15 selection and touch-action styles in ctk-web must live in surface_policy.rs"
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let html = std::fs::read_to_string(root.join("apps/layer-web-gpu/index.html")).unwrap();
    for selector in ["html, body {", "#capy {"] {
        let line = html.lines().find(|line| line.trim_start().starts_with(selector)).unwrap_or_else(|| panic!("missing {selector} in index.html"));
        for property in ["user-select: none", "-webkit-user-select: none", "-webkit-touch-callout: none", "touch-action: none"] {
            assert!(line.contains(property), "G15 index.html {selector} missing {property}");
        }
    }
}

#[test]
fn g16_web_pointer_uses_client_coordinates_and_all_hosts_normalize_contacts() {
    let offset_reads = scan_in(&["ctk-web"], |line| count(line, &[".offset_x(", ".offset_y(", "js_name = offsetX", "js_name = offsetY"]));
    assert!(offset_reads.is_empty(), "G16 ctk-web must derive pointer coordinates from clientX/clientY minus root rect, never offsetX/offsetY: {offset_reads:?}");
    let raw_batches = scan_in(&SCOPE, |line| count(line, &["ContentBatch::new(", "SampleRun::new("]));
    assert!(raw_batches.is_empty(), "G16 hosts must construct ContentBatch exclusively through content_input::ContactNormalizer: {raw_batches:?}");
    for host in ["ctk-web", "ctk-apple", "ctk-android", "ctk-wayland", "ctk-win32", "ctk-headless"] {
        let uses = scan_in(&[host], |line| count(line, &["ContactNormalizer"]));
        assert!(!uses.is_empty(), "G16 host {host} must normalize contact input through content_input::ContactNormalizer");
    }
}

fn single_clock_settle_calls(line: &str) -> usize {
    count(line, &["settle.press(", "settle.drag(", "settle.release("])
}

fn split_owner_swipe_settle(line: &str) -> usize {
    usize::from(line.contains("settle_value(") && (line.contains("\"sheet-pull\"") || line.contains("\"swipe\"")))
}

#[test]
fn g17_drag_release_handoff_uses_shared_dual_clock_ctk_primitives() {
    let single_clock = scan_in(&APP_AND_KIT, single_clock_settle_calls);
    assert_allowed("G17 single-clock DragSettle calls; use *_at or DirectSwipe::pointer", single_clock, &[]);
    let split_owner = scan_in(&["ctk", "layer-ui-kit", "layer-ui-app"], split_owner_swipe_settle);
    assert_allowed("G17 split-owner swipe through settle_value; pass DragSettle to present_settle", split_owner, &[]);
    let bubble_frozen = scan_in(&["layer-ui-kit"], |line| usize::from(line.contains("drag.release(")));
    assert_allowed("G17 frozen bubble OptimisticDrag::release; use ctk::DragGlide", bubble_frozen, &[]);
    for planted in [
        "self.settle.press(now_ns);",
        "self.settle.drag(&spec, at[0], now_ns, reduced)",
        "self.settle.release(&spec, now_ns, reduced)",
    ] {
        assert_eq!(single_clock_settle_calls(planted), 1, "{planted}");
    }
    assert_eq!(split_owner_swipe_settle("out.settle_value((\"sheet-pull\", dialog.0), target, held, spring);"), 1);
    assert_eq!(split_owner_swipe_settle("ctx.settle_value((self.stack, \"swipe\"), target, held, motion.navigation);"), 1);
    assert_eq!(single_clock_settle_calls("self.settle.release_at(&spec, raw, device_ns, now_ns, reduced)"), 0);
    assert_eq!(split_owner_swipe_settle("out.present_settle((\"sheet-pull\", dialog.0), settle);"), 0);
}

const CIRCLE_SHAPE_ALLOW: [(&str, usize, &str); 7] = [
    ("ctk/src/hit.rs", 3, "circle hit-shape geometry"),
    ("ctk/src/paint.rs", 2, "circle_hit and Element::circle/pill opt-in"),
    ("ctk/src/widget/button.rs", 2, "Button::circle opt-in and IconButton circle clamping"),
    ("layer-ui-kit/src/color_shaders.rs", 1, "circular HDR swatch shader dispatch"),
    ("layer-ui-kit/src/components/bubble.rs", 14, "tool bubbles intentional circle motif"),
    ("layer-ui-kit/src/components/charts.rs", 10, "circular swatches, color wheel markers, proof dial, dab preview"),
    ("layer-ui-kit/src/theme.rs", 3, "intentional circle/pill classes: CircleIcon, Chip, and the window outline on the desktop's circular window corner"),
];

#[test]
fn g18_only_circles_pills_and_bubbles_use_circle_corners() {
    let mut found = scan_in(&["ctk", "layer-ui-kit", "layer-ui-app"], |line| count(line, &["ShapeKind::Circle"]));
    found.retain(|path, _| !path.starts_with("layer-ui-kit/src/style_parity/"));
    assert_allowed(
        "G18 direct ShapeKind::Circle outside allowed circle/pill/bubble opt-ins; use default Squircle or Element::circle()/pill()",
        found,
        &CIRCLE_SHAPE_ALLOW,
    );
    assert_eq!(count("ctx.declare(card).shape(ShapeKind::Circle).radius(15.0)", &["ShapeKind::Circle"]), 1);
    assert_eq!(count("ctx.declare(card).radius(15.0).fill(bg).finish()", &["ShapeKind::Circle"]), 0);
    assert_eq!(count("ctx.declare(dot).circle().fill(accent).finish()", &["ShapeKind::Circle"]), 0);
}

fn call_arg(after: &str) -> &str {
    let mut depth = 1usize;
    for (idx, ch) in after.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 { return &after[..idx]; }
            }
            _ => {}
        }
    }
    after
}

fn is_theme_radius_token(arg: &str) -> bool {
    let arg = arg.trim();
    arg.contains(".radius.")
        && !arg.starts_with('.')
        && !arg.ends_with('.')
        && !arg.contains("..")
        && arg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}

fn app_corner_shape_or_radius(line: &str) -> usize {
    let shapes = count(line, &["ShapeKind::Squircle", "ShapeKind::Circle", "ShapeKind::Superellipse"]);
    let raw_radii = count(line, &["Radii::new(", "Radii(["]);
    let non_token = ["Radii::uniform(", ".radius("]
        .into_iter()
        .map(|pat| {
            line.split(pat)
                .skip(1)
                .filter(|after| !is_theme_radius_token(call_arg(after)))
                .count()
        })
        .sum::<usize>();
    shapes + raw_radii + non_token
}

#[test]
fn g18b_app_never_computes_corner_radii_or_rounded_shape_literals() {
    let found = scan_in(&["layer-ui-app"], app_corner_shape_or_radius);
    assert_allowed(
        "G18b rounded-corner ShapeKind literal or non-token corner radius in layer-ui-app; forward a theme token or move radius rules into layer-ui-kit",
        found,
        &[],
    );
    for planted in [
        "out.hit_unconditional_shaped(r, ShapeKind::Squircle, radii, CursorIcon::Default, hit);",
        "let s = ctk_scene::ShapeKind::Superellipse;",
        "let s = ShapeKind::Circle;",
        "Radii::new(r, r, 0.0, 0.0)",
        "Radii([r, r, 0.0, 0.0])",
        "(rect, Radii::uniform(r))",
        "paint_canvas_bar_button(paint, ctx.theme, more_r, Radii::uniform(more_r.height * 0.5), draw, state);",
        "let r = Radii::uniform(theme.metrics.radius.control.min(rect.height * 0.5));",
        "ctx.declare(rect).radius(m.radius.surface - 1.0).fill(fill).finish();",
        "ctx.declare(rect).radius(12.0).fill(fill).finish();",
    ] {
        assert!(app_corner_shape_or_radius(planted) > 0, "{planted}");
    }
    for allowed in [
        "ctx.gradient_bar_geometry(geometry, Radii::uniform(m.radius.control), gradient, Some(model.selected), bar_state);",
        "ctx.declare(rect).radius(theme.metrics.radius.surface).fill(fill).finish();",
        "let body_region = local.hit_body(out, body_hit);",
        "ctx.push_part_shaped_cursor(pl.outline.rect, pl.outline.shape, pl.outline.radii(), CursorIcon::Default, part);",
        "Radii::ZERO",
    ] {
        assert_eq!(app_corner_shape_or_radius(allowed), 0, "{allowed}");
    }
}

#[test]
fn g19_apple_ipad_controller_hides_system_overlays_and_defers_top_edge() {
    let overrides = scan_in(&["ctk-apple"], |line| {
        count(
            line,
            &[
                "method(prefersStatusBarHidden)",
                "method(prefersHomeIndicatorAutoHidden)",
                "method(preferredScreenEdgesDeferringSystemGestures)",
                "method(viewDidAppear:)",
            ],
        )
    });
    assert_eq!(
        overrides,
        BTreeMap::from([("ctk-apple/src/uikit.rs".into(), 4)]),
        "G19 ctk-apple view controller must override status bar, home indicator, deferred screen edges, and viewDidAppear:"
    );
    let updates = scan_in(&["ctk-apple"], |line| {
        count(
            line,
            &[
                "setNeedsStatusBarAppearanceUpdate(",
                "setNeedsUpdateOfHomeIndicatorAutoHidden(",
                "setNeedsUpdateOfScreenEdgesDeferringSystemGestures(",
            ],
        )
    });
    assert_eq!(
        updates,
        BTreeMap::from([("ctk-apple/src/uikit.rs".into(), 3)]),
        "G19 ctk-apple must invalidate status bar, home indicator, and deferred screen edges on lifecycle changes"
    );
    let policy_uses = scan_in(&["ctk-apple"], |line| count(line, &["SystemOverlayPolicy::for_idiom("]));
    assert_eq!(
        policy_uses,
        BTreeMap::from([("ctk-apple/src/uikit.rs".into(), 1)]),
        "G19 ctk-apple controller must derive overlay preferences from SystemOverlayPolicy::for_idiom"
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let plist = std::fs::read_to_string(root.join("apps/layer-apple-gpu/iOS/Info.plist")).unwrap();
    for (key, expected) in [("<key>UIStatusBarHidden</key>", "<true/>"), ("<key>UIRequiresFullScreen</key>", "<false/>")] {
        let value = plist
            .lines()
            .skip_while(|line| line.trim() != key)
            .nth(1)
            .map(str::trim)
            .unwrap_or_else(|| panic!("G19 missing {key} in apps/layer-apple-gpu/iOS/Info.plist"));
        assert_eq!(value, expected, "G19 apps/layer-apple-gpu/iOS/Info.plist {key} must be {expected}");
    }
}

#[test]
fn g20_baked_panel_content_uses_ctk_motion_stand_in() {
    let direct_nav_texture_line = |line: &str| {
        usize::from(line.contains("NAVIGATOR_TEXTURE_ID") && line.contains(".image("))
    };
    let direct_nav_texture = scan_in(&APP_AND_KIT, direct_nav_texture_line);
    assert_allowed(
        "G20 direct NAVIGATOR_TEXTURE_ID draw outside paint_navigator_frame; use ctk::PaintCtx::motion_content",
        direct_nav_texture,
        &[("layer-ui-kit/src/components/charts.rs", 1, "paint_navigator_frame inside motion_content live closure")],
    );
    let crates_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let panel_hosts = scan_in(&["layer-ui-app"], |line| {
        usize::from(line.contains("paint_mounted_panel(") && !line.contains("pub(crate) fn paint_mounted_panel"))
    });
    assert!(!panel_hosts.is_empty());
    for path in panel_hosts.keys() {
        let source = std::fs::read_to_string(crates_root.join(path)).expect("read panel host file");
        assert!(
            source.contains("with_surface_motion("),
            "G20 panel host {path} calls paint_mounted_panel without ctk::PaintCtx::with_surface_motion"
        );
    }
    assert_eq!(direct_nav_texture_line("ctx.declare(bounds).image(NAVIGATOR_TEXTURE_ID, [0., 0., 1., 1.], Color::WHITE)"), 1);
    assert_eq!(direct_nav_texture_line("ctx.paint_stand_in(bounds, MotionStandIn::Texture { id: NAVIGATOR_STAND_IN_TEXTURE_ID, uv, tint })"), 0);
}

fn drag_ack_or_raw_primitive(line: &str) -> usize {
    count(line, &["DragGlide", "OptimisticDrag"])
        + usize::from(
            line.contains("acked_action_seq")
                && (line.contains("placement_for(") || line.contains("visual_state(") || line.contains("started_seq")),
        )
        + usize::from(line.contains("is_acknowledged(") && !line.contains("reconcile"))
}

fn app_raw_pull_out(line: &str) -> usize {
    count(line, &["PullOut::press("])
}

#[test]
fn g21_drag_visuals_use_ctk_direct_manipulation_and_never_gate_on_owner_acks() {
    let found = scan_in(&APP_AND_KIT, drag_ack_or_raw_primitive);
    assert_allowed(
        "G21 raw DragGlide/OptimisticDrag or ack-gated drag visuals; use ctk::DirectDrag / DirectSwipe / DirectGlides",
        found,
        &[],
    );
    let raw_pull = scan_in(&APP_AND_KIT[..1], app_raw_pull_out);
    assert_allowed(
        "G21 app-layer PullOut::press outside kit/ctk direct-manipulation ownership",
        raw_pull,
        &[],
    );
    for planted in [
        "let glide = ctk::DragGlide::at(event.pos);",
        "drag: Option<OptimisticDrag<WorkspaceDrag>>,",
        "s.bubbles.interaction.placement_for(id, &snap.bubble_placements, snap.acked_action_seq)",
        "if *item == presentation.item && snap.acked_action_seq >= *started_seq",
        "if !drag.is_acknowledged(acked) { return Some(drag); }",
    ] {
        assert_eq!(drag_ack_or_raw_primitive(planted), 1, "{planted}");
    }
    assert_eq!(app_raw_pull_out("pull: ctk::PullOut::press(event, source),"), 1);
    for allowed in [
        "DirectDrag::reconcile_slot(&mut self.drag, now_ns, next.acked_action_seq)",
        "s.bubbles.interaction.placement_for(id, &snap.bubble_placements).center",
        "DirectSwipe::press((id, panel), origin, inward, 0.0, device_ns, now_ns)",
    ] {
        assert_eq!(drag_ack_or_raw_primitive(allowed), 0, "{allowed}");
    }
}

const RAW_DRAG_ALLOW: [(&str, usize, &str); 1] = [
    ("layer-ui-kit/src/drag_roles.rs", 29, "kit-defined named drag roles for Capy controls"),
];

const DIRECT_SURFACE_ALLOW: [(&str, usize, &str); 4] = [
    ("layer-ui-app/src/phone.rs", 1, "phone floating slider thumb and track press directly"),
    ("layer-ui-app/src/scene.rs", 4, "active regions of color wheel, curve/dial/navigator, proof dial and color stage"),
    ("layer-ui-kit/src/components/bubble/contact.rs", 1, "active color/size/opacity bubble adjust hit"),
    ("layer-ui-kit/src/components/header/overlays.rs", 1, "curve and picker form surfaces"),
];

fn raw_drag_claim(line: &str) -> usize {
    count(line, &["GestureOffers::drag(", "G::drag(", "GestureOffers::adjust(", "G::adjust(", "DragClaim::"])
}

fn direct_surface_claim(line: &str) -> usize {
    count(line, &["direct_surface(", "direct_slider("])
}

#[test]
fn g22_drag_claims_use_named_roles() {
    let raw = scan_in(&APP_AND_KIT, raw_drag_claim);
    assert_allowed("G22 raw DragClaim/GestureOffers::drag outside kit drag_roles; declare a named role instead", raw, &RAW_DRAG_ALLOW);
    let direct = scan_in(&APP_AND_KIT, direct_surface_claim);
    assert_allowed("G22 direct_surface claims are limited to named direct-manipulation resolvers", direct, &DIRECT_SURFACE_ALLOW);
    for planted in [
        "Some(GestureOffers::drag(DragClaim::Both))",
        "G::TAP | G::drag(DragClaim::Horizontal)",
        "let claim = DragClaim::Direct;",
    ] {
        assert!(raw_drag_claim(planted) > 0, "{planted}");
    }
    assert_eq!(direct_surface_claim("Some(G::direct_surface())"), 1);
    assert_eq!(direct_surface_claim("Some(G::direct_slider(axis))"), 1);
    for allowed in [
        "R::slider(ev.source, *vertical)?",
        "R::readout(ev.source, bar_track.is_some())?",
        "R::plot_x(ev.source)?",
        "R::sheet_grip()",
        "G::list_row(ev.source, true)?",
    ] {
        assert_eq!(raw_drag_claim(allowed), 0, "{allowed}");
        assert_eq!(direct_surface_claim(allowed), 0, "{allowed}");
    }
}

const ASSET_AND_PIPELINE_SCOPE: [&str; 10] = [
    "layer-ui", "layer-ui-owner", "layer-ui-kit", "layer-ui-app", "layer-canvas-host",
    "layer-core", "layer-host", "layer-render", "layer-render-wgpu", "ctk-render",
];

const ASSET_AND_PIPELINE_ALLOW: [(&str, usize, &str); 13] = [
    ("layer-ui/src/paper_library.rs", 3, "stored_tip, stored_tip_picture and stored_strip_picture host storage helpers"),
    ("layer-ui/src/proof_workflow.rs", 1, "native ProofPreparation::build and web worker proof_lut_worker_job"),
    ("layer-core/src/paper/import.rs", 1, "paper PNG decoder applies paper size limits"),
    ("layer-core/src/tip_masks.rs", 1, "shared PNG row decoder for built-in, tip and strip PNGs"),
    ("layer-host/src/papers.rs", 1, "host storage worker decodes stored tip PNGs"),
    ("layer-host/src/brush_files/abr.rs", 1, "host ABR export worker decodes tip PNGs"),
    ("layer-render-wgpu/src/builtin_masks.rs", 1, "builtin tip preparation traces mask_outline once"),
    ("layer-render-wgpu/src/lib.rs", 2, "GPU worker traces MaskAsset::outline and copies raw prepare_asset rows"),
    ("layer-render-wgpu/src/deferred.rs", 2, "native immediate pipeline compiler"),
    ("layer-render-wgpu/src/pipeline_device.rs", 4, "native immediate pipeline device wrapper"),
    ("layer-render-wgpu/src/present.rs", 1, "desktop rounded-window CornerMask pipeline"),
    ("ctk-render/src/composed.rs", 1, "native immediate composed pipeline fallback"),
    ("ctk-render/src/pipeline_host.rs", 1, "native ImmediatePipelines compiler"),
];

fn non_test_cfg(predicate: &str) -> bool {
    let predicate = predicate.trim();
    let args = |name: &str| predicate.strip_prefix(name).and_then(|r| r.strip_prefix('(')).and_then(|r| r.strip_suffix(')')).map(split_cfg);
    if let Some(items) = args("all") { return items.iter().all(|item| non_test_cfg(item)); }
    if let Some(items) = args("any") { return items.iter().any(|item| non_test_cfg(item)); }
    !matches!(predicate, "test" | "feature = \"test-support\"")
}

fn asset_or_sync_pipeline_calls(line: &str) -> usize {
    let code = line.split("//").next().unwrap_or(line).trim_start();
    if code.starts_with("pub fn ") || code.starts_with("fn ") || code.starts_with("pub(crate) fn ") || code.starts_with("pub(super) fn ") { 0 }
    else { count(code, &["decode_tip_png(", "decode_tip_picture_png(", "decode_strip_picture_png(", "decode_png_rows(", "mask_outline(", "copy_rows(", ".create_compute_pipeline(", "::create_compute_pipeline(", ".create_render_pipeline(", "::create_render_pipeline(", "ProofLut::build(", "proof_lut_worker_job("]) }
}

#[test]
fn g23_ui_owner_and_proxy_never_run_asset_cpu_work_or_sync_pipelines() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = BTreeMap::new();
    for krate in ASSET_AND_PIPELINE_SCOPE {
        let src = workspace.join(krate).join("src");
        let mut modules = vec![if src.join("lib.rs").exists() { src.join("lib.rs") } else { src.join("main.rs") }];
        while let Some(file) = modules.pop() {
            let hits: usize = cfg_lines(&file, &mut modules, non_test_cfg).iter().map(|line| asset_or_sync_pipeline_calls(line)).sum();
            if hits > 0 { found.insert(file.strip_prefix(workspace).unwrap().to_string_lossy().into_owned(), hits); }
        }
    }
    assert_allowed("G23 decode_tip_png, mask_outline, copy_rows, ProofLut::build, or sync pipeline creation outside worker/preparation files", found, &ASSET_AND_PIPELINE_ALLOW);
    let mut owner_proof = BTreeMap::new();
    let owner_src = workspace.join("layer-ui-owner/src");
    let mut owner_modules = vec![owner_src.join("lib.rs")];
    while let Some(file) = owner_modules.pop() {
        let hits: usize = cfg_lines(&file, &mut owner_modules, non_test_cfg).iter()
            .map(|line| count(line, &["ProofLut::build(", "proof_lut_worker_job(", ".preparation.build(", "ProofPreparation::build("])).sum();
        if hits > 0 { owner_proof.insert(file.strip_prefix(workspace).unwrap().to_string_lossy().into_owned(), hits); }
    }
    assert!(owner_proof.is_empty(), "G23 layer-ui-owner must build proof LUTs only through WorkerLane: {owner_proof:?}");
    for krate in ["layer-ui", "layer-ui-app"] {
        let manifest = std::fs::read_to_string(workspace.join(krate).join("Cargo.toml")).unwrap();
        let mut section = String::new();
        for line in manifest.lines() {
            if line.starts_with('[') { section = line.to_owned(); }
            let dep_section = section == "[dependencies]" || (section.ends_with(".dependencies]") && !section.contains("dev-dependencies") && !section.contains("build-dependencies"));
            assert!(!(dep_section && (line.starts_with("wgpu") || line.starts_with("layer-render-wgpu"))), "G23 {krate} must not depend on wgpu or layer-render-wgpu in {section}");
        }
    }
    for planted in ["layer_core::tip_masks::decode_tip_png(b)?;", "decode_png_rows(b, true, false, u32::MAX, 0, u64::MAX, \"\", |_, _, _, _| Ok(()))?;", "layer_render::mask_outline(w, h, w, &p);", "ProjectAsset::copy_rows([w, h], fmt, w, b)?;", "device.create_compute_pipeline(&desc);", "device.create_render_pipeline(&desc);", "layer_color::ProofLut::build(space, &recipe, cancelled)?;", "proof_lut_worker_job(request)?;"] {
        assert_eq!(asset_or_sync_pipeline_calls(planted), 1, "{planted}");
    }
    for allowed in ["device.create_compute_pipeline_async(&desc);", "device.create_render_pipeline_async(&desc);", "ProjectAsset::from_packed([w, h], fmt, pixels)?;", "pub fn decode_tip_png(bytes: &[u8]) -> Result<(), String> {", "layer_color::ProofLut::from_worker_samples(space, edge, dark, samples)?;", "lane.request(cancelled, proof_lut_worker_job, request, done);"] {
        assert_eq!(asset_or_sync_pipeline_calls(allowed), 0, "{allowed}");
    }
}

const ASYNC_RESULT_WORDS: [&str; 13] = ["texture", "textures", "thumb", "thumbs", "thumbnail", "thumbnails", "swatch", "swatches", "image", "images", "stamp", "stamps", "pad"];

fn untracked_async_result_store(line: &str) -> usize {
    let field = line.trim_start_matches("pub(crate) ").trim_start_matches("pub ");
    let Some((name, ty)) = field.split_once(": ") else { return 0 };
    let ty = ty.trim_start_matches("std::collections::").trim_start_matches("RefCell<").trim_start_matches("std::collections::");
    let map = ["HashMap<", "BTreeMap<"].iter().any(|kind| ty.starts_with(kind));
    usize::from(map && !name.contains([' ', '(', '.', '=']) && name.split('_').any(|word| ASYNC_RESULT_WORDS.contains(&word)))
}

fn async_result_copy_or_readiness_field(line: &str) -> usize {
    let field = line.trim_start_matches("pub(crate) ").trim_start_matches("pub ");
    let Some((name, ty)) = field.split_once(": ") else { return 0 };
    if name.contains([' ', '(', '.', '=', ',']) || !name.split('_').any(|word| ASYNC_RESULT_WORDS.contains(&word)) { return 0 }
    let copied_id = ["Option<u64>", "Option<(u64", "Cell<Option<u64>>"].iter().any(|kind| ty.starts_with(kind));
    usize::from(copied_id || name.ends_with("_ready") && ty.starts_with("bool"))
}

fn untracked_async_result_reads(line: &str) -> usize { count(line, &[".peek(&"]) }

#[test]
fn g24_async_results_reach_the_ui_through_ctk_async_results() {
    let found = scan_in(&APP_AND_KIT, untracked_async_result_store);
    assert!(found.is_empty(), "G24 keep textures, thumbnails, swatches, images and stamps that arrive from jobs in ctk::AsyncResults, \
        so every component that paints one is rebuilt when it arrives: {found:?}");
    for planted in ["pub layer_thumbnails: HashMap<(u64, bool), (u64, u64)>,", "brush_swatches: HashMap<u32, BrushSwatch>,",
        "pub(crate) gallery_thumbs: std::collections::HashMap<u64, (u64, u64, [u32; 2])>,", "images: RefCell<HashMap<u64, u64>>,"] {
        assert_eq!(untracked_async_result_store(planted), 1, "{planted}");
    }
    for allowed in ["pub layer_thumbnails: ctk::AsyncResults<(u64, bool), (u64, u64)>,", "brush_request_generations: HashMap<u32, u64>,",
        "pub texture_id: Option<u64>,", "let images: HashMap<u64, u64> = HashMap::new();"] {
        assert_eq!(untracked_async_result_store(allowed), 0, "{allowed}");
    }
    assert_allowed("G24 copied async result IDs and readiness flags", scan_in(&APP_AND_KIT, async_result_copy_or_readiness_field), &[
        ("layer-ui-app/src/panel_ctx.rs", 1, "the navigator stand-in, resolved inside tracked panel paint"),
        ("layer-ui-app/src/panels/palettes.rs", 1, "a colour swatch ID, not a texture"),
        ("layer-ui-kit/src/components/brush_slider.rs", 1, "paint spec filled during tracked paint"),
        ("layer-ui-kit/src/components/charts.rs", 4, "paint specs filled during tracked paint"),
        ("layer-ui-kit/src/components/form.rs", 2, "tile paint spec and its image key"),
        ("layer-ui-kit/src/components/header/overlays.rs", 1, "paint spec filled during tracked paint"),
        ("layer-ui-kit/src/components/header/phone.rs", 1, "paint spec filled during tracked paint"),
        ("layer-ui-kit/src/components/layer_row.rs", 2, "paint spec and paint arguments filled during tracked paint"),
    ]);
    for planted in ["pub(crate) proof_texture_ready: bool,", "pub(crate) document_stand_in_texture: Option<u64>,", "swatch_texture: Cell<Option<u64>>,",
        "pub stamp_texture: Option<(u64, u32, u32, f32, f32)>,"] {
        assert_eq!(async_result_copy_or_readiness_field(planted), 1, "{planted}");
    }
    for allowed in ["pub proof_texture: AsyncResult<()>,", "pub(crate) glass_ready: bool,", "let thumb: Option<u64> = None;"] {
        assert_eq!(async_result_copy_or_readiness_field(allowed), 0, "{allowed}");
    }
    assert_allowed("G24 untracked async result reads", scan_in(&APP_AND_KIT, untracked_async_result_reads), &[
        ("layer-ui-app/src/gallery.rs", 1, "untracked gallery item picture lookup for opening and stand-in snapshots"),
        ("layer-ui-app/src/host.rs", 1, "filter preview demand bookkeeping"),
        ("layer-ui-app/src/panels/mod.rs", 2, "swatch revision and request bookkeeping"),
    ]);
    assert_eq!(untracked_async_result_reads("self.state.gallery_thumbs.peek(&key).map(|(_, tex, _)| *tex)"), 1);
    assert_eq!(untracked_async_result_reads("while let Some(next) = chars.peek() {"), 0);
}

const APP_ROW_DRAG_ALLOW: [(&str, usize, &str); 5] = [
    ("layer-ui-app/src/panels/gradient.rs", 1, "a colour stop's press becomes a drag"),
    ("layer-ui-app/src/panels/layers.rs", 1, "layer rows tell a swipe from a drag; moves with multiple selection"),
    ("layer-ui-app/src/phone.rs", 1, "which contacts scroll a phone sheet's content"),
    ("layer-ui-app/src/scene.rs", 1, "the settings bar's press becomes a move"),
    ("layer-ui-app/src/workspace.rs", 1, "a dock tab's press becomes a drag"),
];

fn app_row_drag(line: &str) -> usize { count(line, &[".moved_past(", "allows_drag_scroll("]) }

fn app_spring_opening(line: &str) -> usize { count(line, &["SPRING_LOAD_NS", "SpringLoad"]) }

fn cached_hit_rects(line: &str) -> usize {
    let cell = line.split_once("Cell<").is_some_and(|(before, kept)| {
        kept.contains("Rect") && !before.trim_end_matches("Ref").ends_with(|c: char| c.is_ascii_alphanumeric())
    });
    usize::from(cell && !line.starts_with("let "))
}

fn unscrolled_lookup(line: &str) -> usize {
    if line.contains("&[]") { count(line, &["hit_path(", "rect_of(", "visible_rect(", "drop_target_at("]) } else { 0 }
}

#[test]
fn g25_row_drags_find_their_targets_and_open_them_through_ctk() {
    let app = &APP_AND_KIT[..1];
    assert_allowed("G25 app drag thresholds; use layer-ui-kit's RowDrag or a ctk drag", scan_in(app, app_row_drag), &APP_ROW_DRAG_ALLOW);
    assert_allowed("G25 app spring opening; use ctk::GridHit::Opens", scan_in(app, app_spring_opening), &[
        ("layer-ui-app/src/host.rs", 1, "Quick Menu tabs open under a held pen, not under a dragged row"),
    ]);
    assert_allowed("G25 hit rectangles kept from paint; use rect_of or ctk::drop_target_at", scan_in(app, cached_hit_rects), &[
        ("layer-ui-app/src/host.rs", 2, "where a tool bar's More menu and an opening Gallery drawing start from"),
    ]);
    assert_allowed("G25 hit tests that ignore scrolling", scan_in(app, unscrolled_lookup), &[
        ("layer-ui-app/src/brush_settings.rs", 1, "the pen button opened from a command, before any scroll offset is presented"),
    ]);
    for planted in ["|| event.moved_past(press.reorder.press()))", "if allows_drag_scroll(ev.source) && policy.can_reveal() {"] {
        assert_eq!(app_row_drag(planted), 1, "{planted}");
    }
    for planted in ["now_ns.saturating_add(ctk::SPRING_LOAD_NS),", "AppIntent::ScheduleLibrarySpringLoad(target) => {"] {
        assert_eq!(app_spring_opening(planted), 1, "{planted}");
    }
    for planted in ["chip_rects: RefCell<Vec<(usize, SetKey, Rect)>>,", "panel_bounds: Cell<Rect>,"] {
        assert_eq!(cached_hit_rects(planted), 1, "{planted}");
    }
    assert_eq!(cached_hit_rects("ctx: &mut PanelContentContext<'_>, rect: Rect, cell: PaletteCell<'_>, rows: &[Rect],"), 0);
    assert_eq!(unscrolled_lookup("let (routed, _) = ctx.hits().hit_path(pos, &[]).find(|(routed, _)| {"), 1);
    assert_eq!(unscrolled_lookup("ctx.hits.hit_path(event.pos, ctx.scroll_offsets).find(|(r, _)| r.owner == *source)"), 0);
}

fn direct_drawer_open_assignment(line: &str) -> usize {
    let code = line.split("//").next().unwrap_or(line).trim();
    if let Some((_, rhs)) = code.split_once(".drawer =") {
        let rhs = rhs.trim();
        let closes = rhs == "None;" || rhs == "None," || rhs == "None";
        return usize::from(!closes);
    }
    0
}

#[test]
fn g26_drawers_open_through_open_drawer() {
    let mut found = scan_in(&["layer-ui"], direct_drawer_open_assignment);
    found.remove("layer-ui/src/new_drawing_dialog.rs");
    assert_allowed(
        "G26 open content drawers only through UiSession::open_drawer so the opener surface is always recorded",
        found,
        &[("layer-ui/src/surfaces.rs", 1, "UiSession::open_drawer")],
    );
    for planted in [
        "self.state.customization.drawer = Some(drawer);",
        "self.drawer = (!close).then_some(drawer);",
        "self.state.customization.drawer = if open { None } else { Some(d) };",
    ] {
        assert_eq!(direct_drawer_open_assignment(planted), 1, "{planted}");
    }
    for allowed in [
        "self.state.customization.drawer = None;",
        "self.drawer = None;",
        "if self.state.customization.drawer.is_some() {}",
    ] {
        assert_eq!(direct_drawer_open_assignment(allowed), 0, "{allowed}");
    }
}
