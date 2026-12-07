#[path = "../../tools/build/filter_swatches.rs"]
mod filter_swatches;
#[path = "../../tools/build/app_icon.rs"]
mod app_icon;

fn main() {
    let source = "../../assets/icons";
    println!("cargo:rerun-if-changed={source}");
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    filter_swatches::write_filter_swatches(std::path::Path::new("../../assets/filter-previews"), &output);
    let mut names: Vec<_> = std::fs::read_dir(source)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".svg"))
        .collect();
    names.sort();
    let mut xml = String::from("<gresources><gresource prefix=\"/dev/layer/icons\">");
    let icon = app_icon::write_app_icon(std::path::Path::new(source), &output);
    xml.push_str(&format!(
        "<file alias=\"scalable/apps/art.capycanvas.CapyCanvas.svg\">{}</file>",
        icon.display()
    ));
    for name in names {
        xml.push_str(&format!(
            "<file alias=\"scalable/actions/{name}\">{name}</file>"
        ));
    }
    xml.push_str("</gresource></gresources>");
    let manifest = output.join("icons.gresource.xml");
    std::fs::write(&manifest, xml).unwrap();
    let target = output.join("layer-icons.gresource");
    let result = std::process::Command::new("glib-compile-resources")
        .arg(manifest)
        .args(["--sourcedir=../../assets/icons", "--target"])
        .arg(target)
        .status()
        .expect("glib-compile-resources is required by the GTK build");
    assert!(result.success(), "compile bundled symbolic icons");
}
