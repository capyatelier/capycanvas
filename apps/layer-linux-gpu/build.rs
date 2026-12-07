#[path = "../../tools/build/app_icon.rs"]
mod app_icon;

fn main() {
    let source = "../../assets/icons/layer-zen-looking-up-symbolic.svg";
    println!("cargo:rerun-if-changed={source}");
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    app_icon::write_app_icon(std::path::Path::new("../../assets/icons"), &output);
}
