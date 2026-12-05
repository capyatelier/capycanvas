#[path = "../../../../tools/visual/parity_font.rs"]
mod spec;

use gtk::{gdk, graphene, pango, prelude::*};
use std::path::Path;

pub fn capture_only() { spec::capture_only(capture); }

pub fn capture(out: &Path, run_id: &str, theme: &str, scale: u32) {
    gtk::init().expect("initialize GTK calibration renderer");
    let window = gtk::Window::new();
    WidgetExt::realize(&window);
    let renderer = window.renderer().expect("GTK native renderer");
    let (background, foreground) = spec::colours(theme);
    let solid = |value: u8| {
        let c = f32::from(value) / 255.0;
        gdk::RGBA::new(c, c, c, 1.0)
    };
    assert_eq!(pango::SCALE as u32, spec::UNITS);
    let spec = spec::Spec::load();
    let [w, h] = spec.size().map(|side| (side * scale) as f32);
    let bounds = graphene::Rect::new(0.0, 0.0, w, h);
    let snapshot = gtk::Snapshot::new();
    snapshot.append_color(&solid(background), &bounds);
    let samples = spec.styles.iter().enumerate().map(|(row, &[units, weight])| {
        let layout = window.create_pango_layout(Some("A"));
        let mut desc = pango::FontDescription::new();
        desc.set_family(&spec.family);
        desc.set_absolute_size(f64::from(units * scale));
        desc.set_weight(match weight {
            400 => pango::Weight::Normal, 500 => pango::Weight::Medium,
            600 => pango::Weight::Semibold, 700 => pango::Weight::Bold, _ => unreachable!(),
        });
        layout.set_font_description(Some(&desc));
        let face = layout.line_readonly(0).unwrap().runs()[0].item().analysis().font();
        let actual = face.describe_with_absolute_size();
        let identity: serde_json::Value = serde_json::from_slice(&face.serialize()).unwrap();
        let mut verified = String::new();
        for (index, glyph) in spec.glyphs.chars().enumerate() {
            layout.set_text(glyph.encode_utf8(&mut [0; 4]));
            let runs = layout.line_readonly(0).unwrap().runs();
            if layout.unknown_glyphs_count() == 0 && matches!(&runs[..], [run] if run.item().analysis().font() == face) {
                verified.push(glyph);
            }
            let [x, y] = spec.origin(row, index).map(|v| (v * scale) as f32);
            snapshot.save();
            snapshot.translate(&graphene::Point::new(x, y - layout.baseline() as f32 / pango::SCALE as f32));
            snapshot.append_layout(&layout, &solid(foreground));
            snapshot.restore();
        }
        spec::FontFace {
            family: actual.family().map(|name| name.to_string()),
            sha256: identity["checksum"].as_str().map(str::to_owned), verified_chars: verified,
            resolved_style: actual.weight() == desc.weight() && actual.size() == (units * scale) as i32,
        }
    }).collect();
    let node = snapshot.to_node().expect("GTK calibration render node");
    let texture = renderer.render_texture(&node, Some(&bounds));
    assert_eq!([texture.width(), texture.height()], [w as i32, h as i32]);
    texture.save_to_png(out.join(spec::PNG)).expect("write GTK calibration PNG");
    window.destroy();
    spec.receipt(out, run_id, ("gtk", &spec.family), theme, scale, samples);
}
