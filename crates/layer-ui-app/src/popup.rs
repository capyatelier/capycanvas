use ctk::{PopupItemLayout, PopupItemSpec, PopupKind, PopupModel, PopupStack};
use ctk_scene::IconId;
use layer_ui::{ApplicationMenu, ContextMenu, ContextMenuItem, UiAction};

#[derive(Clone, Debug, PartialEq)]
pub enum AppPopupKey {
    Application(ApplicationMenu),
    LayerBlend { layer_id: u64, original_action: Option<UiAction> },
    ContextMenu(u64),
}

pub type AppPopupKind = PopupKind<AppPopupKey>;
pub type AppPopupItemLayout = PopupItemLayout<UiAction>;
pub type AppPopupModel = PopupModel<AppPopupKey, UiAction>;
pub type AppPopupStack = PopupStack<AppPopupKey, UiAction>;

pub fn menu_sections(model: &ContextMenu) -> Vec<Vec<PopupItemSpec<UiAction>>> {
    convert_sections(&model.sections)
}

fn convert_sections(sections: &[Vec<ContextMenuItem>]) -> Vec<Vec<PopupItemSpec<UiAction>>> {
    sections
        .iter()
        .map(|section| {
            section
                .iter()
                .map(|item| {
                    let heading = item.is_heading();
                    let submenu = convert_sections(&item.sections);
                    PopupItemSpec {
                        label: item.label.clone(),
                        icon: item
                            .icon
                            .as_deref()
                            .filter(|name| !name.is_empty())
                            .map(IconId::intern),
                        shortcut: (!item.hint.is_empty()).then(|| item.hint.clone()),
                        enabled: item.enabled && !heading,
                        selected: item.selected,
                        heading,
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

pub fn selected_menu_action(model: &ContextMenu) -> Option<UiAction> {
    model
        .sections
        .iter()
        .flatten()
        .find(|item| item.selected == Some(true))
        .and_then(|item| item.action.clone())
}
