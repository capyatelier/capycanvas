use std::path::Path;

pub fn write_filter_swatches(previews: &Path, output: &Path) {
    println!("cargo:rerun-if-changed={}", previews.display());
    let mut swatches: Vec<_> = std::fs::read_dir(previews).unwrap().map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "webp")).collect();
    swatches.sort();
    let entries = swatches.iter().map(|path| format!("({:?}, include_bytes!({:?}) as &'static [u8])",
        path.file_stem().unwrap().to_str().unwrap(), path.canonicalize().unwrap())).collect::<Vec<_>>().join(",\n");
    std::fs::write(output.join("filter_swatches.rs"), format!("&[{entries}]")).unwrap();
}
