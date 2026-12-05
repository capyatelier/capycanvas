use std::collections::HashMap;
use std::sync::Arc;

use ctk_render::IconSet;

const CAPY_ICONS: &[(&str, &str, &str)] = include!(concat!(env!("OUT_DIR"), "/capy_icons.rs"));

fn resolve_icon_alias(name: &str) -> &str {
    match name {
        "folder-new-symbolic" | "folder-symbolic" => "folder",
        "insert-image-symbolic" => "image",
        "user-trash-symbolic" => "delete",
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

struct CapyIcons(HashMap<&'static str, &'static str>);

impl IconSet for CapyIcons {
    fn svg(&self, name: &str) -> Option<&'static str> {
        let alias = resolve_icon_alias(name);
        let stripped = alias
            .strip_prefix("layer-")
            .unwrap_or(alias)
            .strip_suffix("-symbolic")
            .unwrap_or(alias);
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
        for name in ["window-close", "go-next-symbolic", "pan-down-symbolic", "list-add-symbolic"] {
            assert!(icons.svg(name).is_some(), "{name} missing");
        }
        assert_eq!(icons.svg("pan-down-symbolic"), icons.svg("chevron-down"));
        assert_eq!(icons.svg("window-minimize"), None);
    }
}
