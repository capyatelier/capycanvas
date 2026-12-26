use std::{env, path::PathBuf, process::Command};

fn beta_version() -> String {
    println!("cargo:rerun-if-env-changed=CAPY_BETA_VERSION");
    let Ok(value) = env::var("CAPY_BETA_VERSION") else { return String::new(); };
    if value.is_empty() { return String::new(); }
    let package = env!("CARGO_PKG_VERSION");
    let prefix = format!("{package}-beta.");
    let valid = value.strip_prefix(&prefix).is_some_and(|number| {
        !number.is_empty()
            && !number.starts_with('0')
            && number.bytes().all(|byte| byte.is_ascii_digit())
            && number.parse::<u16>().is_ok_and(|n| (1..=989).contains(&n))
    });
    assert!(valid, "Invalid CAPY_BETA_VERSION {value:?} for package version {package}");
    value
}

fn source_revision(beta: &str) -> String {
    println!("cargo:rerun-if-env-changed=CAPY_PUBLIC_RELEASE");
    println!("cargo:rerun-if-env-changed=CAPY_SOURCE_REVISION");
    if !beta.is_empty() || env::var("CAPY_PUBLIC_RELEASE").is_ok_and(|public| public == "true") {
        return String::new();
    }
    if let Ok(revision) = env::var("CAPY_SOURCE_REVISION") { return revision; }
    let run = |directory: &PathBuf, args: &[&str]| Command::new("git").arg("-C").arg(directory).args(args).output().ok()
        .filter(|output| output.status.success()).map(|output| String::from_utf8(output.stdout).unwrap().trim_end().to_owned());
    let workspace = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..").canonicalize().unwrap();
    let Some(top) = run(&workspace, &["rev-parse", "--show-toplevel"]).map(PathBuf::from)
        .filter(|top| top.canonicalize().is_ok_and(|top| top == workspace)) else { return String::new() };
    let Some(commit) = run(&top, &["rev-parse", "--short=9", "HEAD"]) else { return String::new() };
    let git = |args: &[&str]| run(&top, args).unwrap();
    for state in ["HEAD", "logs/HEAD"] {
        let path = PathBuf::from(git(&["rev-parse", "--path-format=absolute", "--git-path", state]));
        if path.exists() { println!("cargo:rerun-if-changed={}", path.display()); }
    }
    let changed = git(&["diff", "--name-only", "-z", "HEAD"]);
    let watched = if changed.is_empty() { git(&["ls-files", "-z"]) } else { changed.clone() };
    for path in watched.split('\0').map(|path| top.join(path)).filter(|path| path.is_file()) {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    commit + if changed.is_empty() { "" } else { "*" }
}

fn main() {
    let beta = beta_version();
    let version = if beta.is_empty() { env!("CARGO_PKG_VERSION") } else { &beta };
    println!("cargo:rustc-env=CAPY_BUILD_BETA_VERSION={beta}");
    println!("cargo:rustc-env=CAPY_BUILD_VERSION={version}");
    println!("cargo:rustc-env=CAPY_BUILD_REVISION={}", source_revision(&beta));
}
