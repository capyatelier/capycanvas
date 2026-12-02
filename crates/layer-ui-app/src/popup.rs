use layer_ui::{ApplicationMenu, ContextMenu, UiAction};
use ctk_scene::{Rect, SceneTransaction};
use ctk::{
    PopupItemLayout, PopupItemSpec, PopupKind, PopupModel, PopupSceneProps, ResolvedColors,
};

use crate::theme::UiTheme;

pub type AppPopupKind = PopupKind<ApplicationMenu>;
pub type AppPopupItemLayout = PopupItemLayout<UiAction>;
pub type AppPopupModel = PopupModel<ApplicationMenu, UiAction>;

pub fn menu_popup(
    id: u64,
    menu: ApplicationMenu,
    model: &ContextMenu,
    anchor_rect: Rect,
    theme: &UiTheme,
    opened_input_ns: u64,
) -> AppPopupModel {
    let sections: Vec<Vec<PopupItemSpec<UiAction>>> = model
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
        .collect();
    let style = theme.popup_style();
    PopupModel::from_sections(
        id,
        menu,
        model.title.clone(),
        sections,
        anchor_rect,
        &style,
        opened_input_ns,
    )
}

pub fn tooltip_popup(
    id: u64,
    text: String,
    anchor_rect: Rect,
    theme: &UiTheme,
    opened_input_ns: u64,
) -> AppPopupModel {
    let style = theme.popup_style();
    PopupModel::tooltip(id, text, anchor_rect, &style, opened_input_ns)
}

pub fn paint_app_popup_scene(
    popup: &AppPopupModel,
    colors: &ResolvedColors,
    theme: &UiTheme,
    scale: f32,
) -> SceneTransaction {
    let style = theme.popup_style();
    PopupSceneProps { popup, colors, style: &style, scale }.paint()
}
