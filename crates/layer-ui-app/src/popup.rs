use ctk::{MountId, PopupItemLayout, PopupItemSpec, PopupKind, PopupModel, PopupStack};
use ctk_scene::IconId;
use layer_ui::{ApplicationMenu, ContextMenu, ContextMenuItem, Localizer, Platform, UiAction, UiSnapshot};

#[derive(Clone, Debug, PartialEq)]
pub enum AppPopupKey {
    Application(ApplicationMenu),
    LayerBlend { document_id: Option<String>, layer_id: u64, opener_mount: MountId },
    WorkspaceSwitcher,
    WorkspaceOptions,
    DrawingSelector,
    HeaderOverflow { zone: usize },
    CanvasBarMenu { context: layer_ui::CanvasBarContext, id: layer_ui::CanvasBarMenuId },
    ColorContext { target: layer_ui::ContextTarget, context: layer_ui::ColorEditContext },
    ContextMenu(u64),
    PanelContext { key: u64, panel: layer_ui::Panel, stamp: u64 },
    LayerContext { request: u64, target: layer_ui::LayerContextTarget },
}

impl AppPopupKey {
    pub(crate) fn published_model<'a>(&self, snap: &'a UiSnapshot) -> Option<&'a ContextMenu> {
        match self {
            Self::Application(menu) => snap.application_menu(*menu)
                .or_else(|| snap.application_menu(ApplicationMenu::File)).or_else(|| snap.application_menu(ApplicationMenu::Primary)),
            Self::WorkspaceSwitcher => snap.workspace_switcher_menu.as_deref(),
            Self::WorkspaceOptions => snap.workspace_switcher_options.as_deref(),
            Self::DrawingSelector => snap.drawing_selector_menu.as_deref(),
            Self::CanvasBarMenu { context, id } => snap.canvas_bar_menu(*context, *id),
            Self::LayerBlend { .. } => snap.document.layer_tools.blend_menu.as_ref(),
            _ => None,
        }
    }
}

pub type AppPopupKind = PopupKind<AppPopupKey>;
pub type AppPopupItemLayout = PopupItemLayout<UiAction>;
pub type AppPopupModel = PopupModel<AppPopupKey, UiAction>;
pub type AppPopupStack = PopupStack<AppPopupKey, UiAction>;

pub fn active_document_id_str(snap: &UiSnapshot) -> Option<&str> {
    layer_ui::DocumentTab::active_or_first(&snap.document.tabs).map(|tab| tab.id.as_str())
}

pub fn menu_sections(model: &ContextMenu, platform: Platform, localization: &Localizer) -> Vec<Vec<PopupItemSpec<UiAction>>> {
    convert_sections(&model.sections, platform, localization)
}

fn convert_sections(sections: &[Vec<ContextMenuItem>], platform: Platform, localization: &Localizer) -> Vec<Vec<PopupItemSpec<UiAction>>> {
    sections
        .iter()
        .map(|sec| {
            sec.iter()
                .map(|item| {
                    if item.is_heading() {
                        return PopupItemSpec::heading(item.label.clone());
                    }
                    let submenu = convert_sections(&item.sections, platform, localization);
                    PopupItemSpec {
                        label: item.label.clone(),
                        icon: item.icon.as_deref().filter(|n| !n.is_empty()).map(IconId::intern),
                        shortcut: item.bindings.first().map(|binding| binding.localized_label(platform, localization))
                            .or_else(|| (!item.hint.is_empty()).then(|| item.hint.clone())),
                        enabled: item.enabled,
                        selected: item.selected,
                        heading: false,
                        keep_open: item.keep_open(),
                        has_submenu: !submenu.is_empty(),
                        submenu,
                        action: item.action.clone(),
                    }
                })
                .collect()
        })
        .collect()
}

pub(crate) fn panel_context_stamp(snap: &UiSnapshot, panel: layer_ui::Panel) -> u64 {
    use layer_ui::Panel;
    let layer = snap.document.layer_tools.editing_layer.as_ref().map(|l| (l.id, l.mask_selected));
    let target = match panel {
        Panel::Layers => ctk::hash_key(layer),
        Panel::Properties => ctk::hash_key((snap.document.layer_properties.layer, snap.document.layer_properties.epoch)),
        Panel::ToolSettings | Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_) => snap.toolbar_context_generation,
        Panel::Adjustments | Panel::FilterTypes => snap.filter_catalog_revision,
        _ => 0,
    };
    ctk::hash_key((snap.document.document_file.epoch, snap.layout.workspace_id.as_deref(), target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_ui::{CommandId, WorkspaceCommand};

    #[test]
    fn menu_sections_preserves_headings_icons_keep_open_checks_and_recursive_submenus() {
        let leaf = ContextMenuItem {
            page: None,
            label: "Gaussian Blur".into(),
            hint: "Ctrl+B".into(),
            icon: Some(std::sync::Arc::from("blur")),
            enabled: true,
            selected: Some(true),
            action: Some(UiAction::Invoke { command: CommandId::Settings }),
            bindings: Vec::new(),
            sections: Vec::new(),
        };
        let heading = ContextMenuItem {
            page: None,
            label: "Filters".into(),
            hint: String::new(),
            icon: None,
            enabled: true,
            selected: None,
            action: None,
            bindings: Vec::new(),
            sections: Vec::new(),
        };
        let keep_open_item = ContextMenuItem {
            page: None,
            label: "Show in Switcher".into(),
            hint: String::new(),
            icon: None,
            enabled: true,
            selected: Some(true),
            action: Some(UiAction::WorkspaceManager {
                command: WorkspaceCommand::ShowInSwitcher { id: "painter".into(), visible: true },
            }),
            bindings: Vec::new(),
            sections: Vec::new(),
        };
        let parent = ContextMenuItem {
            page: None,
            label: "Blur".into(),
            hint: String::new(),
            icon: None,
            enabled: true,
            selected: None,
            action: None,
            bindings: Vec::new(),
            sections: vec![vec![leaf]],
        };
        let model = ContextMenu {
            title: "Filter".into(),
            sections: vec![vec![heading, keep_open_item, parent]],
        };
        let converted = menu_sections(&model, Platform::Gtk, &Localizer::shared(layer_ui::UiLanguage::English));
        assert_eq!(converted.len(), 1);
        assert_eq!(converted[0].len(), 3);
        assert!(converted[0][0].heading);
        assert!(!converted[0][0].enabled);
        assert!(converted[0][1].keep_open);
        assert!(converted[0][2].has_submenu);
        assert_eq!(converted[0][2].submenu.len(), 1);
        let child = &converted[0][2].submenu[0][0];
        assert_eq!(child.label, "Gaussian Blur");
        assert_eq!(child.shortcut.as_deref(), Some("Ctrl+B"));
        assert_eq!(child.selected, Some(true));
        assert!(child.icon.is_some());
    }
}
