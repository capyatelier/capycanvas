use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const SCOPE: [&str; 12] = [
    "ctk", "ctk-runtime", "ctk-scene", "ctk-render", "ctk-wayland", "ctk-win32", "ctk-android", "ctk-apple", "ctk-web",
    "layer-ui-kit", "layer-ui-app", "layer-ui-owner",
];

const CURSOR_WRITERS: [&str; 4] = ["set_hovered_cursor(", "set_capture_cursor(", "set_capture_cursor_mode(", "set_canvas_cursor_hint("];

const CURSOR_WRITER_ALLOW: [(&str, usize, &str); 6] = [
    ("ctk/src/host.rs", 11, "INP-3: WindowShell caches the hovered and capture cursor; compute them in the per-frame resolver"),
    ("layer-ui-app/src/bubbles.rs", 1, "sweep #14: the capturing part declares Grabbing"),
    ("layer-ui-app/src/header.rs", 1, "sweep #14: the capturing part declares Grabbing"),
    ("layer-ui-app/src/host.rs", 1, "P3-5: the owner's canvas cursor hint becomes a resolver input"),
    ("layer-ui-app/src/phone.rs", 1, "sweep #14: the capturing part declares Grabbing"),
    ("layer-ui-app/src/workspace.rs", 2, "sweep #14: the capturing part declares Grabbing"),
];

const STORED_INTERACTION: [&str; 10] = ["hover", "hovered", "pressed", "armed", "inside", "entered", "over", "dragging", "highlight", "highlighted"];

const STORED_INTERACTION_ALLOW: [(&str, usize, &str); 23] = [
    ("ctk-apple/src/shell.rs", 1, "P2-7: pointer_inside, use the capture-lost input"),
    ("ctk-runtime/src/linux.rs", 2, "not interaction state: the waker's armed deadline"),
    ("ctk-runtime/src/router.rs", 5, "INP-2 next: pointer_over_chrome, content_hover, pen_over_chrome and pinch_over_ui from the sample and presented hits; RouterInput::PointerButton.pressed is input"),
    ("ctk-runtime/src/state.rs", 2, "P7-4: the one pointer sample; ctk's copy goes"),
    ("ctk-wayland/src/shell.rs", 1, "not interaction state: IME enter"),
    ("ctk/src/component.rs", 2, "INP-2 resolver output: hovered, and pressed scoped to the capture"),
    ("ctk/src/dispatch.rs", 1, "P2-8: touch capture ends on Up or Cancel"),
    ("ctk/src/host.rs", 2, "INP-3 and P7-4: hovered_cursor and the second hover sample"),
    ("ctk/src/interaction.rs", 2, "INP-2 resolver snapshot type"),
    ("ctk/src/overlay/menu.rs", 1, "rule (b): menu highlight from the last input source"),
    ("ctk/src/overlay/stack.rs", 2, "rule (b) and P2-10: menu highlight from the last input source"),
    ("ctk/src/pointer.rs", 1, "INP-3 resolver input"),
    ("ctk/src/widget/tab_bar.rs", 2, "presentation inputs: hover edge and drag flag passed into paint"),
    ("layer-ui-app/src/brush_settings.rs", 1, "P1-3: grip drag from the capture"),
    ("layer-ui-app/src/calibration.rs", 1, "P1-3: grip drag from the capture"),
    ("layer-ui-app/src/panels/color.rs", 1, "P1-2: press tracker onto ctk button press"),
    ("layer-ui-app/src/panels/layers.rs", 1, "drag session id, owned by the drag"),
    ("layer-ui-app/src/panels/mod.rs", 1, "INP-2: hovered mount from the resolver"),
    ("layer-ui-app/src/workspace.rs", 1, "P1-2: canvas view info press tracker"),
    ("layer-ui-app/src/zoom.rs", 1, "P1-2: zoom press tracker"),
    ("layer-ui-kit/src/components/layer_row.rs", 1, "presentation input: drag flag passed into paint"),
    ("layer-ui-kit/src/components/surface.rs", 1, "presentation input: drag flag passed into paint"),
    ("layer-ui-owner/src/owner_state.rs", 1, "input, not state: OwnerMsg::Key carries whether the key is pressed"),
];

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

fn scan(matches: impl Fn(&str) -> usize) -> BTreeMap<String, usize> {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = BTreeMap::new();
    for krate in SCOPE {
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
