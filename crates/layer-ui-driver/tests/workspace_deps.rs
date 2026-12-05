use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::process::Command;

use serde_json::Value;

struct PackageDeps {
    normal: Vec<String>,
    all: Vec<String>,
    targeted: Vec<(String, String, String)>,
}

fn load_workspace_deps() -> BTreeMap<String, PackageDeps> {
    let output = Command::new("cargo")
        .args(["metadata", "--locked", "--no-deps", "--format-version", "1"])
        .output()
        .expect("run cargo metadata");
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: Value = serde_json::from_slice(&output.stdout).expect("parse metadata JSON");
    let packages = metadata["packages"].as_array().expect("packages array");
    let mut map = BTreeMap::new();
    for pkg in packages {
        let name = pkg["name"].as_str().expect("package name").to_owned();
        let mut normal = Vec::new();
        let mut all = Vec::new();
        let mut targeted = Vec::new();
        for dep in pkg["dependencies"].as_array().expect("dependencies array") {
            let dep_name = dep["name"].as_str().expect("dep name").to_owned();
            if dep["kind"].is_null() {
                normal.push(dep_name.clone());
            }
            if let Some(target) = dep["target"].as_str() {
                targeted.push((dep_name.clone(), target.to_owned(), dep["kind"].as_str().unwrap_or("normal").to_owned()));
            }
            all.push(dep_name);
        }
        map.insert(name, PackageDeps { normal, all, targeted });
    }
    map
}

fn transitive_deps(
    packages: &BTreeMap<String, PackageDeps>,
    root: &str,
    normal_only: bool,
) -> BTreeSet<String> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(root.to_owned());
    while let Some(current) = queue.pop_front() {
        let Some(deps) = packages.get(&current) else {
            continue;
        };
        let list = if normal_only { &deps.normal } else { &deps.all };
        for dep in list {
            if visited.insert(dep.clone()) && packages.contains_key(dep) {
                queue.push_back(dep.clone());
            }
        }
    }
    visited
}

fn is_forbidden_display_crate(name: &str) -> bool {
    name == "calloop"
        || name == "accesskit_unix"
        || name == "accesskit_windows"
        || name == "accesskit_macos"
        || name == "xkbcommon"
        || name == "atspi"
        || name == "zbus"
        || name == "layer-linux-common"
        || name == "layer-windows-common"
        || name.starts_with("wayland-")
        || name.starts_with("calloop-")
}

fn is_forbidden_os_crate(name: &str) -> bool {
    name == "libc" || name == "windows" || is_forbidden_display_crate(name)
}

#[test]
fn gesture_recognition_is_shared_below_ctk_and_the_existing_hosts() {
    let packages = load_workspace_deps();
    assert!(packages["contact-gestures"].all.is_empty());
    for consumer in ["ctk", "layer-ui"] {
        assert!(packages[consumer].normal.iter().any(|name| name == "contact-gestures"), "{consumer}");
    }
}

#[test]
fn old_hosts_do_not_depend_on_ctk_or_layer_ui_crates() {
    let packages = load_workspace_deps();
    let old_hosts = [
        "layer-linux",
        "layer-windows",
        "layer-android",
        "layer-apple",
        "layer-web",
    ];
    for host in old_hosts {
        assert!(
            packages.contains_key(host),
            "expected workspace package {host}"
        );
        let deps = transitive_deps(&packages, host, false);
        let offending: Vec<&String> = deps
            .iter()
            .filter(|dep| {
                dep.as_str() == "ctk"
                    || dep.starts_with("ctk-")
                    || dep.starts_with("layer-ui-")
            })
            .collect();
        assert!(
            offending.is_empty(),
            "old host {host} must not depend on ctk* or layer-ui-* crates, found {offending:?}"
        );
    }
}

#[test]
fn ctk_crates_do_not_depend_on_layer_crates() {
    let packages = load_workspace_deps();
    let ctk_crates = [
        "ctk-scene",
        "ctk-render",
        "ctk",
        "ctk-runtime",
        "ctk-wayland",
        "ctk-win32",
        "ctk-headless",
    ];
    for crate_name in ctk_crates {
        let pkg = packages
            .get(crate_name)
            .unwrap_or_else(|| panic!("expected workspace package {crate_name}"));
        let direct_layer: Vec<&str> = pkg
            .all
            .iter()
            .filter(|dep| dep.starts_with("layer-"))
            .map(String::as_str)
            .collect();
        assert!(
            direct_layer.is_empty(),
            "{crate_name} must not depend directly on layer-* crates, found {direct_layer:?}"
        );

        let transitive = transitive_deps(&packages, crate_name, false);
        let disallowed: Vec<&String> = transitive
            .iter()
            .filter(|dep| dep.starts_with("layer-"))
            .collect();
        assert!(
            disallowed.is_empty(),
            "{crate_name} must not depend transitively on layer-* crates, found {disallowed:?}"
        );
    }
}

#[test]
fn portable_ui_crates_do_not_depend_on_os_crates() {
    let packages = load_workspace_deps();
    let portable = [
        "ctk-scene",
        "ctk-render",
        "ctk",
        "ctk-runtime",
        "ctk-headless",
        "layer-ui-app",
        "layer-ui-owner",
        "layer-canvas-host",
    ];
    for crate_name in portable {
        let pkg = packages
            .get(crate_name)
            .unwrap_or_else(|| panic!("expected workspace package {crate_name}"));
        let normal_offending: Vec<&String> = pkg
            .normal
            .iter()
            .filter(|dep| is_forbidden_os_crate(dep))
            .collect();
        assert!(
            normal_offending.is_empty(),
            "{crate_name} must not have normal OS/display dependencies, found {normal_offending:?}"
        );
        let target_offending: Vec<_> = pkg.targeted.iter().filter(|(name, _, kind)| {
            is_forbidden_os_crate(name)
                && !(crate_name == "layer-ui-app" && name == "libc" && kind == "dev")
        }).collect();
        assert!(target_offending.is_empty(),
            "{crate_name} must not have target-specific OS/display dependencies, found {target_offending:?}");
        let deps = transitive_deps(&packages, crate_name, false);
        let display_offending: Vec<&String> = deps
            .iter()
            .filter(|dep| is_forbidden_display_crate(dep))
            .collect();
        assert!(
            display_offending.is_empty(),
            "{crate_name} must not depend transitively on display/OS-shell crates, found {display_offending:?}"
        );
    }
}

#[test]
fn scene_and_render_dependency_boundaries() {
    let packages = load_workspace_deps();

    assert!(
        packages["ctk-scene"].normal.is_empty(),
        "ctk-scene must have zero normal dependencies, found {:?}",
        packages["ctk-scene"].normal
    );

    let render_deps = transitive_deps(&packages, "ctk-render", false);
    for forbidden in ["layer-core", "layer-color", "layer-ui", "layer-render-wgpu"] {
        assert!(
            !render_deps.contains(forbidden),
            "ctk-render must not depend on {forbidden}"
        );
    }

    for (host, common) in [("ctk-wayland", "layer-linux-common"), ("ctk-win32", "layer-windows-common")] {
        let deps = transitive_deps(&packages, host, false);
        assert!(!deps.contains(common), "{host} must not depend on {common}");
    }
}
