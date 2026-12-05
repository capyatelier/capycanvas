#[path = "../../tools/build/filter_swatches.rs"]
mod filter_swatches;

fn main() {
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    filter_swatches::write_filter_swatches(std::path::Path::new("../../apps/layer-web/filter-previews"), &output);
}
