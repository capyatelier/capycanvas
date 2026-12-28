#[path = "../../tools/build/embedded_pictures.rs"]
mod embedded_pictures;

fn main() {
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    embedded_pictures::write_embedded_pictures(std::path::Path::new("../../assets/filter-previews"), &output.join("filter_swatches.rs"));
    embedded_pictures::write_embedded_pictures(std::path::Path::new("../../assets/font-previews"), &output.join("font_previews.rs"));
    let build = output.ancestors().find(|dir| dir.file_name().is_some_and(|name| name == "build"));
    let profile = build.and_then(std::path::Path::parent).and_then(|dir| dir.file_name()).and_then(|name| name.to_str()).unwrap_or("unknown");
    println!("cargo:rustc-env=CAPY_BUILD_PROFILE={profile}");
}
