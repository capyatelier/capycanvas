use std::collections::HashMap;
use std::sync::Arc;

use ctk_render::IconSet;
use ctk_scene::Rect;

const CAPY_ICONS: &[(&str, &str, &str)] = include!(concat!(env!("OUT_DIR"), "/capy_icons.rs"));
const ICON_VIEWBOX: f32 = 16.0;
const INK_BOXES: &[(&str, [f32; 4])] = &[("go-next", [4.0, 1.0, 12.0, 15.0])];

fn resolve_icon_alias(name: &str) -> &str {
    match name {
        "folder-new-symbolic" | "folder-symbolic" => "folder",
        "insert-image-symbolic" => "image",
        "user-trash-symbolic" => "delete",
        "input-keyboard-symbolic" => "keyboard",
        "dialog-information-symbolic" => "info",
        "dialog-warning-symbolic" => "warning",
        "object-select-symbolic" => "check",
        "system-search-symbolic" => "search",
        "edit-undo-symbolic" => "undo",
        "pan-down-symbolic" => "chevron-down",
        "pan-end-symbolic" => "go-next",
        "view-refresh-symbolic" => "rotate-right",
        "zoom-in-symbolic" => "zoom-in",
        "zoom-out-symbolic" => "zoom-out",
        other => other,
    }
}

fn icon_stem(alias: &str) -> &str {
    alias.strip_prefix("layer-").unwrap_or(alias).strip_suffix("-symbolic").unwrap_or(alias)
}

pub fn ink_rect(name: &str, icon: Rect) -> Rect {
    let stem = icon_stem(resolve_icon_alias(name));
    INK_BOXES.iter().find(|(ink, _)| *ink == stem).map_or(icon, |&(_, [x0, y0, x1, y1])| {
        let s = icon.width / ICON_VIEWBOX;
        Rect::new(icon.x + x0 * s, icon.y + y0 * s, (x1 - x0) * s, (y1 - y0) * s)
    })
}

struct CapyIcons(HashMap<&'static str, &'static str>);

impl IconSet for CapyIcons {
    fn svg(&self, name: &str) -> Option<&'static str> {
        let alias = resolve_icon_alias(name);
        let stripped = icon_stem(alias);
        self.0
            .get(alias)
            .or_else(|| self.0.get(stripped))
            .or_else(|| self.0.get(stripped.replace('_', "-").as_str()))
            .or_else(|| self.0.get(stripped.replace('-', "_").as_str()))
            .copied()
    }
}

pub fn capy_icons() -> Arc<dyn IconSet> {
    let mut svgs = HashMap::with_capacity(CAPY_ICONS.len() * 2);
    for &(short, stem, svg) in CAPY_ICONS {
        svgs.insert(short, svg);
        svgs.insert(stem, svg);
    }
    Arc::new(CapyIcons(svgs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_boundary::{sources, tokens};

    #[test]
    fn every_symbolic_name_in_the_code_has_a_picture() {
        let icons = capy_icons();
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut missing = Vec::new();
        for layer in ["ctk", "layer-ui", "layer-ui-kit", "layer-ui-app", "layer-ui-owner"] {
            for (path, source) in sources(&crates.join(layer).join("src")) {
                for token in tokens(&path, &source) {
                    let name = token.text.trim_matches('"');
                    if name.ends_with("-symbolic") && !name.starts_with('-') && !name.contains('{') && icons.svg(name).is_none() {
                        missing.push(format!("{layer}/{}:{}: {name}", path.display(), token.line));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "these names draw nothing:\n{}", missing.join("\n"));
    }

    #[test]
    fn symbolic_strokes_paint_at_the_native_weight() {
        let icons = capy_icons();
        for (name, start, step, width) in [
            ("layer-lasso-symbolic", (0, 11), (1, 0), 3.5),
            ("layer-minus-symbolic", (14, 10), (0, 1), 2.625),
        ] {
            let svg = icons.svg(name).unwrap().replace("currentColor", "#ffffff");
            let tree = resvg::usvg::Tree::from_str(&svg, &Default::default()).unwrap();
            let mut pixels = resvg::tiny_skia::Pixmap::new(28, 28).unwrap();
            let scale = resvg::tiny_skia::Transform::from_scale(1.75, 1.75);
            resvg::render(&tree, scale, &mut pixels.as_mut());
            let coverage: f32 = (0..8).map(|i| {
                let pixel = pixels.pixel(start.0 + i * step.0, start.1 + i * step.1).unwrap();
                f32::from(pixel.alpha()) / 255.0
            }).sum();
            assert!((coverage - width).abs() < 0.15, "{name} stroke covers {coverage} px, expected {width}");
        }
    }

    #[test]
    fn ink_boxes_match_the_drawn_glyph() {
        let icons = capy_icons();
        for &(name, _) in INK_BOXES {
            let svg = icons.svg(name).unwrap().replace("currentColor", "#ffffff");
            let tree = resvg::usvg::Tree::from_str(&svg, &Default::default()).unwrap();
            let px = 64;
            let mut pixels = resvg::tiny_skia::Pixmap::new(px, px).unwrap();
            resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(4.0, 4.0), &mut pixels.as_mut());
            let inked: Vec<(u32, u32)> = (0..px * px).filter(|i| pixels.pixels()[*i as usize].alpha() > 0).map(|i| (i % px, i / px)).collect();
            let span = |axis: fn(&(u32, u32)) -> u32| {
                let (lo, hi) = (inked.iter().map(axis).min().unwrap(), inked.iter().map(axis).max().unwrap() + 1);
                [lo as f32 * 0.25, hi as f32 * 0.25]
            };
            let ([x0, x1], [y0, y1]) = (span(|p| p.0), span(|p| p.1));
            let ink = ink_rect(name, Rect::new(0.0, 0.0, ICON_VIEWBOX, ICON_VIEWBOX));
            for (drawn, listed) in [(x0, ink.x), (y0, ink.y), (x1, ink.max_x()), (y1, ink.max_y())] {
                assert!((drawn - listed).abs() <= 0.25, "{name}: drawn ink {:?} vs listed {ink:?}", [x0, y0, x1, y1]);
            }
        }
        let plain = Rect::new(3.0, 4.0, 20.0, 20.0);
        assert_eq!(ink_rect("layer-plus-symbolic", plain), plain);
        assert_eq!(ink_rect("go-next-symbolic", plain), Rect::new(8.0, 5.25, 10.0, 17.5));
    }

    #[test]
    fn editing_a_color_uses_the_document_edit_glyph() {
        let icons = capy_icons();
        let edit = icons.svg("document-edit-symbolic").unwrap();
        assert_ne!(Some(edit), icons.svg("pencil"));
        assert_eq!(Some(edit), icons.svg("layer-document-edit-symbolic"));
    }

    #[test]
    fn capy_icons_resolve_toolkit_and_gnome_names() {
        let icons = capy_icons();
        for name in ["window-close", "go-next-symbolic", "pan-down-symbolic", "list-add-symbolic", "input-keyboard-symbolic", "dialog-information-symbolic",
            "dialog-warning-symbolic", "object-select-symbolic", "user-trash-symbolic"] {
            assert!(icons.svg(name).is_some(), "{name} missing");
        }
        assert_eq!(icons.svg("pan-down-symbolic"), icons.svg("chevron-down"));
        assert_eq!(icons.svg("window-minimize"), None);
    }

    #[test]
    fn every_brush_settings_section_icon_resolves_and_parses() {
        let icons = capy_icons();
        for section in layer_ui::BrushSettingsSection::ALL {
            let name = section.icon();
            let svg = icons.svg(name).unwrap_or_else(|| panic!("{section:?} icon {name} missing"));
            resvg::usvg::Tree::from_str(&svg.replace("currentColor", "#ffffff"), &Default::default())
                .unwrap_or_else(|err| panic!("{section:?} icon {name} invalid SVG: {err}"));
        }
    }

    #[test]
    fn color_mixing_icons_parse_and_rasterize_distinct_silhouettes() {
        let icons = capy_icons();
        let mut rendered = std::collections::BTreeSet::new();
        for name in [
            "layer-color-mix-paint-symbolic",
            "layer-color-mix-oklab-symbolic",
            "layer-color-mix-linear-symbolic",
            "layer-color-mix-classic-symbolic",
            "layer-blending-symbolic",
            "layer-deselect-symbolic",
            "layer-mask-symbolic",
            "layer-mask-hide-symbolic",
        ] {
            let svg = icons.svg(name).unwrap_or_else(|| panic!("{name} missing")).replace("currentColor", "#ffffff");
            let tree = resvg::usvg::Tree::from_str(&svg, &Default::default())
                .unwrap_or_else(|err| panic!("{name} invalid SVG: {err}"));
            let mut pixels = resvg::tiny_skia::Pixmap::new(16, 16).unwrap();
            resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixels.as_mut());
            let alphas: Vec<u8> = pixels.pixels().iter().map(|p| p.alpha()).collect();
            assert!(alphas.iter().any(|&a| a > 128), "{name} drew nothing");
            assert!(rendered.insert(alphas), "{name} duplicates another icon silhouette");
        }
    }
}
