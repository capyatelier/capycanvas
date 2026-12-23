#[path = "../../tools/build/filter_swatches.rs"]
mod filter_swatches;

fn main() {
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    filter_swatches::write_filter_swatches(std::path::Path::new("../../assets/filter-previews"), &output);
    let build = output.ancestors().find(|dir| dir.file_name().is_some_and(|name| name == "build"));
    let profile = build.and_then(std::path::Path::parent).and_then(|dir| dir.file_name()).and_then(|name| name.to_str()).unwrap_or("unknown");
    println!("cargo:rustc-env=CAPY_BUILD_PROFILE={profile}");
}
