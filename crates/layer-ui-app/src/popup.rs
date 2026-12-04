use layer_ui::{ApplicationMenu, ContextMenu, UiAction};
use ctk_scene::{Rect, SceneTransaction};
use ctk::{PopupItemLayout, PopupItemSpec, PopupKind, PopupModel, PopupStyle, PopupView};

use crate::theme::CapyTokens;

pub type AppPopupKind = PopupKind<ApplicationMenu>;
pub type AppPopupItemLayout = PopupItemLayout<UiAction>;
pub type AppPopupModel = PopupModel<ApplicationMenu, UiAction>;

pub fn menu_popup(
    id: u64,
    menu: ApplicationMenu,
    model: &ContextMenu,
    anchor_rect: Rect,
    theme: &CapyTokens,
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
    let style = PopupStyle::new(theme);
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
    theme: &CapyTokens,
    opened_input_ns: u64,
) -> AppPopupModel {
    let style = PopupStyle::new(theme);
    PopupModel::tooltip(id, text, anchor_rect, &style, opened_input_ns)
}

pub fn paint_app_popup_scene(
    popup: &AppPopupModel,
    hovered_item: Option<usize>,
    theme: &CapyTokens,
    scale: f32,
) -> SceneTransaction {
    let style = PopupStyle::new(theme);
    PopupView { popup, hovered_item, colors: &theme.color, style: &style, scale }.scene()
}
