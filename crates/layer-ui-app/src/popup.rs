use ctk::{PopupItemLayout, PopupItemSpec, PopupKind, PopupModel, PopupStack};
use layer_ui::{ApplicationMenu, ContextMenu, UiAction};

pub type AppPopupKind = PopupKind<ApplicationMenu>;
pub type AppPopupItemLayout = PopupItemLayout<UiAction>;
pub type AppPopupModel = PopupModel<ApplicationMenu, UiAction>;
pub type AppPopupStack = PopupStack<ApplicationMenu, UiAction>;

pub fn menu_sections(model: &ContextMenu) -> Vec<Vec<PopupItemSpec<UiAction>>> {
    model
        .sections
        .iter()
        .map(|section| {
            section
                .iter()
                .map(|item| PopupItemSpec {
                    label: item.label.clone(),
                    shortcut: (!item.hint.is_empty()).then(|| item.hint.clone()),
                    enabled: item.enabled,
                    selected: item.selected,
                    has_submenu: !item.sections.is_empty(),
                    action: item.action.clone(),
                })
                .collect()
        })
        .collect()
}
