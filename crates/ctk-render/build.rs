use std::path::PathBuf;

fn main() {
    let source = PathBuf::from("../../apps/layer-web/icons");
    println!("cargo:rerun-if-changed={}", source.display());
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let mut files: Vec<PathBuf> = std::fs::read_dir(&source)
        .expect("apps/layer-web/icons directory")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|ext| ext == "svg"))
        .collect();
    files.sort();
    let mut entries = String::from("&[\n");
    for path in files {
        let stem = path.file_stem().unwrap().to_str().unwrap();
        let abs = path.canonicalize().unwrap();
        let short = stem
            .strip_prefix("layer-")
            .unwrap_or(stem)
            .strip_suffix("-symbolic")
            .unwrap_or(stem);
        entries.push_str(&format!(
            "    ({short:?}, {stem:?}, include_str!({abs:?})),\n"
        ));
    }
    entries.push_str("]\n");
    std::fs::write(out_dir.join("builtin_icons.rs"), entries).unwrap();
}
