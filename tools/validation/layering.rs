use proc_macro2::{TokenStream, TokenTree};
use serde_json::Value;
use std::{collections::BTreeSet, fs, path::Path, process::Command, str::FromStr};

const SHELLS: &[&str] = &["ctk-wayland", "ctk-win32", "ctk-android", "ctk-apple", "ctk-web"];
const SHARED_LEAF_CRATES: &[&str] = &["content-input", "contact-gestures", "ctk-loop"];
const BINDING_CRATES: &[&str] = &["layer-ui-kit", "layer-ui-app", "layer-ui-owner", "layer-ui-driver"];
const POLICY_CRATES: &[&str] = &["layer-ui", "layer-host"];
const TIMER_ALLOWANCES: &[(&str, usize, &str)] = &[
    ("crates/ctk-apple/src/clock.rs", 2, "the brush bench replay thread's Mach time-constraint computation and constraint"),
    ("crates/ctk-loop/src/lib.rs", 1, "the loop waker's own deadline wait"),
    ("crates/ctk-runtime/src/app.rs", 1, "the compositor barrier deadline"),
    ("crates/ctk-runtime/src/state.rs", 1, "the caller's deadline for the first present"),
    ("crates/ctk-win32/src/shell.rs", 2, "the vblank stand-in when DwmFlush fails"),
    ("crates/ctk/src/style/mod.rs", 1, "motion tokens"),
    ("crates/layer-ui-kit/src/components/bubble.rs", 2, "bubble fade motion"),
    ("crates/layer-ui-kit/src/components/bubble/motion.rs", 2, "bubble motion"),
    ("crates/layer-ui-kit/src/components/swipe.rs", 1, "layer swipe settle motion"),
    ("crates/layer-ui-kit/src/theme.rs", 1, "panel expansion motion token"),
    ("crates/layer-ui-owner/src/app.rs", 4, "driver query and compositor sync deadlines"),
    ("crates/layer-ui-owner/src/bench/native.rs", 1, "the brush bench replay thread's wait for its next synthetic pen sample, which no event announces"),
    ("crates/layer-ui-owner/src/owner.rs", 2, "the workspace controller's reported due time and its minimum spacing"),
    ("crates/layer-ui-owner/src/owner/recovery.rs", 1, "the recovery checkpoint interval"),
    ("crates/layer-ui-owner/src/owner/fixture.rs", 3, "OwnerFixture settle waits"),
    ("crates/layer-ui-owner/src/system_status.rs", 1, "next wall-clock minute"),
];
const ID_ALLOWANCES: &[(&str, usize, &str)] = &[
    ("crates/layer-ui-kit/src/components/header/ids.rs", 34, "kit node ID bands"),
    ("crates/layer-ui-app/src/a11y/mod.rs", 16, "app node ID bands"),
    ("crates/layer-ui-app/src/panel_ctx.rs", 20, "panel scroll keys"),
    ("crates/ctk-runtime/src/component_app.rs", 3, "the single-window root node"),
    ("crates/ctk-win32/src/a11y.rs", 1, "the UIA root node"),
    ("crates/layer-ui-app/src/drawers.rs", 1, "P8-6: base plus runtime id, use keyed_node"),
    ("crates/layer-ui-app/src/panels/properties.rs", 1, "P8-6: base plus runtime id, use keyed_node"),
    ("crates/layer-ui-kit/src/components/bubble.rs", 1, "P8-6: bubble node band"),
    ("crates/layer-ui-kit/src/components/header/mounted.rs", 1, "P8-6: base plus menu index"),
    ("crates/layer-ui-kit/src/components/header/overlays.rs", 2, "P8-6: base plus retry flag"),
    ("crates/layer-ui-kit/src/components/header/phone.rs", 1, "P8-6: phone bar node outside ids.rs"),
    ("crates/layer-ui-kit/src/components/header/phone_menu.rs", 1, "P8-6: phone menu node outside ids.rs"),
];
const REPORT_ALLOWANCES: &[(&str, usize, &str)] = &[
    ("crates/layer-ui-app/src/host.rs", 1, "SessionReports, the single resolver of facts sent to the session"),
];
const TIMER_SCOPE: &[&str] = &["ctk", "ctk-scene", "ctk-render", "ctk-runtime", "ctk-loop", "ctk-wayland", "ctk-win32", "ctk-android",
    "ctk-apple", "ctk-web", "layer-ui-kit", "layer-ui-app", "layer-ui-owner"];
const OPEN_AUDIT_FINDINGS: &[(&str, &str)] = &[];

struct Package {
    name: String,
    root: String,
    deps: BTreeSet<String>,
}

fn is_ctk(name: &str) -> bool {
    (name == "ctk" || name.starts_with("ctk-")) && !SHARED_LEAF_CRATES.contains(&name)
}

fn is_layer(name: &str) -> bool {
    name.starts_with("layer-")
}

fn packages(workspace: &Path) -> Vec<Package> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let output = Command::new(cargo)
        .args(["metadata", "--no-deps", "--offline", "--format-version", "1"])
        .current_dir(workspace)
        .output()
        .expect("cargo metadata runs");
    assert!(output.status.success(), "cargo metadata: {}", String::from_utf8_lossy(&output.stderr));
    let metadata: Value = serde_json::from_slice(&output.stdout).expect("cargo metadata is JSON");
    let prefix = format!("{}/", workspace.display());
    metadata["packages"].as_array().expect("packages").iter().map(|package| {
        let manifest = package["manifest_path"].as_str().expect("manifest path");
        Package {
            name: package["name"].as_str().expect("name").to_owned(),
            root: manifest.strip_prefix(&prefix).unwrap_or(manifest).trim_end_matches("Cargo.toml").to_owned(),
            deps: package["dependencies"].as_array().expect("dependencies").iter()
                .filter_map(|dep| dep["name"].as_str().map(str::to_owned)).collect(),
        }
    }).collect()
}

fn binds_both_sides(package: &Package) -> bool {
    let layer_side = is_layer(&package.name) || package.deps.iter().any(|dep| is_layer(dep));
    layer_side && package.deps.iter().any(|dep| is_ctk(dep))
}

fn dependency_violations(packages: &[Package]) -> Vec<String> {
    let mut errors = Vec::new();
    for package in packages {
        let name = package.name.as_str();
        if is_ctk(name) {
            errors.extend(package.deps.iter().filter(|dep| is_layer(dep)).map(|dep| format!("{name}: a ctk crate depends on {dep}")));
        }
        if POLICY_CRATES.contains(&name) {
            errors.extend(package.deps.iter().filter(|dep| is_ctk(dep)).map(|dep| format!("{name}: shared policy depends on {dep}")));
        }
        let gpu_app = package.root.starts_with("apps/") && name.ends_with("-gpu");
        if binds_both_sides(package) && !BINDING_CRATES.contains(&name) && !gpu_app {
            errors.push(format!("{name}: only the kit, the app binding, the owner and the GPU apps bind ctk to layer crates"));
        }
        if name == "layer-ui-app" && package.deps.contains("ctk-render") {
            errors.push(format!("{name}: the app binding paints through the kit, not ctk-render"));
        }
    }
    errors
}

#[derive(Clone, Copy, PartialEq)]
enum Kind { Word, Literal, Punct, Open, Close }

fn production_tokens(stream: TokenStream, out: &mut Vec<(Kind, String)>) {
    let mut tokens = stream.into_iter().peekable();
    while let Some(token) = tokens.next() {
        match token {
            TokenTree::Punct(punct) if punct.as_char() == '#' => {
                let Some(TokenTree::Group(attribute)) = tokens.peek() else { continue };
                let attribute = attribute.stream().to_string().replace(' ', "");
                if attribute == "cfg(test)" || attribute.starts_with("cfg(all(test,") || attribute.starts_with("cfg(any(test,") || attribute == "test" {
                    tokens.next();
                    for next in tokens.by_ref() {
                        if matches!(&next, TokenTree::Group(group) if group.delimiter() == proc_macro2::Delimiter::Brace)
                            || matches!(&next, TokenTree::Punct(p) if p.as_char() == ';') { break; }
                    }
                } else {
                    tokens.next();
                }
            }
            TokenTree::Group(group) => {
                out.push((Kind::Open, String::new()));
                production_tokens(group.stream(), out);
                out.push((Kind::Close, String::new()));
            }
            TokenTree::Literal(literal) => out.push((Kind::Literal, literal.to_string())),
            TokenTree::Ident(ident) => out.push((Kind::Word, ident.to_string())),
            TokenTree::Punct(punct) => out.push((Kind::Punct, punct.as_char().to_string())),
        }
    }
}

fn file_tokens(path: &Path) -> Vec<(Kind, String)> {
    let mut tokens = Vec::new();
    production_tokens(TokenStream::from_str(&fs::read_to_string(path).unwrap()).unwrap(), &mut tokens);
    tokens
}

fn literal_ids(tokens: &[(Kind, String)]) -> usize {
    (0..tokens.len().saturating_sub(2)).filter(|&index| matches!(tokens[index].1.as_str(), "NodeId" | "ScrollAreaKey")
        && tokens[index + 1].0 == Kind::Open && (tokens[index + 2].0 == Kind::Literal
            || tokens.get(index + 3).is_some_and(|(_, text)| text == "+"))).count()
}

fn reported_fields(tokens: &[(Kind, String)]) -> usize {
    (1..tokens.len().saturating_sub(1)).filter(|&index| {
        let (kind, name) = &tokens[index];
        let reported = name.starts_with("reported") || name.starts_with("last_sent_") || (name.starts_with("last_") && name.ends_with("_measure"));
        *kind == Kind::Word && reported && tokens[index + 1].1 == ":"
            && (matches!(tokens[index - 1].0, Kind::Open | Kind::Close) || matches!(tokens[index - 1].1.as_str(), "," | "pub"))
    }).count()
}

fn timer_waits(tokens: &[(Kind, String)]) -> usize {
    let word = |index: usize| tokens.get(index).filter(|(kind, _)| *kind == Kind::Word).map(|(_, text)| text.as_str());
    let path_after = |index: usize, owner: &str| index >= 3 && word(index - 3) == Some(owner)
        && tokens[index - 2].1 == ":" && tokens[index - 1].1 == ":";
    (0..tokens.len()).filter(|&index| match word(index) {
        Some("recv_timeout" | "wait_timeout" | "wait_timeout_while") => true,
        Some("sleep") => path_after(index, "thread"),
        Some("from_millis" | "from_secs" | "from_micros" | "from_secs_f32" | "from_secs_f64") => path_after(index, "Duration"),
        _ => false,
    }).count()
}

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { rust_files(&path, out); } else if path.extension().is_some_and(|e| e == "rs") { out.push(path); }
    }
}

fn shell_files_naming_the_app(workspace: &Path, packages: &[Package]) -> BTreeSet<String> {
    let mut named = BTreeSet::new();
    for package in packages.iter().filter(|package| SHELLS.contains(&package.name.as_str())) {
        let mut files = Vec::new();
        rust_files(&workspace.join(&package.root).join("src"), &mut files);
        for file in files {
            if file_tokens(&file).iter().any(|(kind, text)| *kind == Kind::Literal && text.to_ascii_lowercase().contains("capy")) {
                named.insert(file.strip_prefix(workspace).unwrap().display().to_string());
            }
        }
    }
    named
}

fn guard_violations(workspace: &Path, packages: &[Package]) -> Vec<String> {
    let mut errors = Vec::new();
    for package in packages.iter().filter(|package| TIMER_SCOPE.contains(&package.name.as_str())) {
        let mut files = Vec::new();
        rust_files(&workspace.join(&package.root).join("src"), &mut files);
        for file in files {
            let name = file.strip_prefix(workspace).unwrap().display().to_string();
            if name.ends_with("tests.rs") || name.ends_with("_test.rs") || name.ends_with("_tests.rs") { continue; }
            let tokens = file_tokens(&file);
            let allowed = |table: &[(&str, usize, &str)]| table.iter().find(|(path, _, _)| *path == name).map_or(0, |(_, count, _)| *count);
            let waits = timer_waits(&tokens);
            if waits > allowed(TIMER_ALLOWANCES) {
                errors.push(format!("{name}: {waits} sleeps, timeouts or Duration literals; wake on the event that already exists"));
            }
            let reported = reported_fields(&tokens);
            if reported > allowed(REPORT_ALLOWANCES) {
                errors.push(format!("{name}: {reported} reported_*, last_sent_* or last_*_measure fields; report facts through the host's SessionReports"));
            }
            let ids = literal_ids(&tokens);
            if ids > allowed(ID_ALLOWANCES) {
                errors.push(format!("{name}: {ids} hand-numbered NodeId or ScrollAreaKey values; derive them from the owning key"));
            }
        }
    }
    errors
}

pub fn check() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let packages = packages(workspace);
    assert!(SHELLS.iter().chain(BINDING_CRATES).chain(POLICY_CRATES).all(|name| packages.iter().any(|p| p.name == *name)),
        "every crate the lint names is in the workspace");
    let mut errors = dependency_violations(&packages);
    let allowed: BTreeSet<String> = OPEN_AUDIT_FINDINGS.iter().map(|(_, file)| (*file).to_owned()).collect();
    let named = shell_files_naming_the_app(workspace, &packages);
    errors.extend(named.difference(&allowed).map(|file| format!("{file}: a shell names the app; pass app policy in from the binding")));
    errors.extend(OPEN_AUDIT_FINDINGS.iter().filter(|(_, file)| !named.contains(*file))
        .map(|(finding, file)| format!("{file}: fixed, so delete its allowance ({finding})")));
    errors.extend(guard_violations(workspace, &packages));
    assert!(errors.is_empty(), "layering violations:\n{}", errors.join("\n"));
}

#[test]
fn l0_dependency_rules_reject_each_kind_of_crossing() {
    let package = |name: &str, root: &str, deps: &[&str]| Package {
        name: name.into(), root: root.into(), deps: deps.iter().map(|dep| (*dep).to_owned()).collect(),
    };
    let packages = [
        package("ctk-android", "crates/ctk-android/", &["ctk-runtime", "layer-ui"]),
        package("layer-host", "crates/layer-host/", &["layer-core", "ctk-scene"]),
        package("layer-canvas-host", "crates/layer-canvas-host/", &["layer-core", "ctk-loop", "ctk-runtime"]),
        package("layer-ui-app", "crates/layer-ui-app/", &["ctk", "layer-ui", "ctk-render"]),
        package("layer-linux-gpu", "apps/layer-linux-gpu/", &["ctk-wayland", "layer-ui-owner"]),
        package("layer-linux", "apps/layer-linux/", &["ctk-loop", "contact-gestures", "layer-ui"]),
    ];
    let errors = dependency_violations(&packages);
    let crates: BTreeSet<_> = errors.iter().filter_map(|error| error.split(':').next()).collect();
    assert_eq!(crates, BTreeSet::from(["ctk-android", "layer-canvas-host", "layer-host", "layer-ui-app"]), "{errors:#?}");
    let mut tokens = Vec::new();
    production_tokens(TokenStream::from_str("const A: &str = \"app\"; #[cfg(test)] mod tests { const B: &str = \"capy\"; }").unwrap(), &mut tokens);
    let literals: Vec<_> = tokens.iter().filter(|(kind, _)| *kind == Kind::Literal).map(|(_, text)| text.as_str()).collect();
    assert_eq!(literals, ["\"app\""]);
}

#[test]
fn g5_scans_find_sleeps_timeouts_duration_literals_and_hand_numbered_ids_only_in_production_code() {
    let scan = |source: &str| {
        let mut tokens = Vec::new();
        production_tokens(TokenStream::from_str(source).unwrap(), &mut tokens);
        (timer_waits(&tokens), literal_ids(&tokens))
    };
    assert_eq!(scan("fn f(rx: R) { std::thread::sleep(Duration::from_millis(2)); rx.recv_timeout(d); cv.wait_timeout(g, d); }"), (4, 0));
    assert_eq!(scan("fn f() { let a = NodeId(7); let b = ScrollAreaKey(BASE + id); let c = NodeId(hash_key(k)); }"), (0, 2));
    let fields = |source: &str| {
        let mut tokens = Vec::new();
        production_tokens(TokenStream::from_str(source).unwrap(), &mut tokens);
        reported_fields(&tokens)
    };
    assert_eq!(fields("struct S { reported_open: bool, pub last_sent_size: u32, last_bar_measure: f32, last: u8 } fn f(reported: u8) { let reported_x: u8 = 1; }"), 4);
    assert_eq!(scan("fn sleep() {} fn f() { sleep(); later(Duration::ZERO); } #[cfg(test)] mod tests { fn t() { std::thread::sleep(Duration::from_secs(1)); NodeId(3); } }"), (0, 0));
}
