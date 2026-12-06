use proc_macro2::{TokenStream, TokenTree};
use serde_json::Value;
use std::{collections::BTreeSet, fs, path::Path, process::Command, str::FromStr};

const SHELLS: &[&str] = &["ctk-wayland", "ctk-win32", "ctk-android", "ctk-apple", "ctk-web"];
const SHARED_LEAF_CRATES: &[&str] = &["content-input", "contact-gestures", "ctk-loop"];
const BINDING_CRATES: &[&str] = &["layer-ui-kit", "layer-ui-app", "layer-ui-owner", "layer-ui-driver"];
const POLICY_CRATES: &[&str] = &["layer-ui", "layer-host"];
const OPEN_AUDIT_FINDINGS: &[(&str, &str)] = &[
    ("finding 14, L-14: the Android shell names Capy file types", "crates/ctk-android/src/drag.rs"),
    ("finding 14, L-14: the Apple shell names its drop folder after Capy", "crates/ctk-apple/src/drop.rs"),
];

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

fn production_literals(stream: TokenStream, out: &mut Vec<String>) {
    let mut tokens = stream.into_iter().peekable();
    while let Some(token) = tokens.next() {
        match token {
            TokenTree::Punct(punct) if punct.as_char() == '#' => {
                let Some(TokenTree::Group(attribute)) = tokens.peek() else { continue };
                let attribute = attribute.stream().to_string().replace(' ', "");
                if attribute == "cfg(test)" || attribute.starts_with("cfg(all(test,") || attribute == "test" {
                    tokens.next();
                    for next in tokens.by_ref() {
                        if matches!(&next, TokenTree::Group(group) if group.delimiter() == proc_macro2::Delimiter::Brace)
                            || matches!(&next, TokenTree::Punct(p) if p.as_char() == ';') { break; }
                    }
                } else {
                    tokens.next();
                }
            }
            TokenTree::Group(group) => production_literals(group.stream(), out),
            TokenTree::Literal(literal) => out.push(literal.to_string()),
            _ => {}
        }
    }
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
            let mut literals = Vec::new();
            production_literals(TokenStream::from_str(&fs::read_to_string(&file).unwrap()).unwrap(), &mut literals);
            if literals.iter().any(|literal| literal.to_ascii_lowercase().contains("capy")) {
                named.insert(file.strip_prefix(workspace).unwrap().display().to_string());
            }
        }
    }
    named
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
    let mut literals = Vec::new();
    production_literals(TokenStream::from_str("const A: &str = \"app\"; #[cfg(test)] mod tests { const B: &str = \"capy\"; }").unwrap(), &mut literals);
    assert_eq!(literals, ["\"app\""]);
}
