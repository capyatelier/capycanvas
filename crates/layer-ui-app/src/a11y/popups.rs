use accesskit::{Action, ActionData, ActionRequest};
use ctk::a11y::slugify_kebab;
use ctk::{PopupA11yIds, Update};
use layer_ui::UiAction;

use crate::host::CapyEventCtx;
use crate::panels::AppIntent;
use crate::popup::AppPopupItemLayout;

use super::{COMMAND_SEARCH_NODE_ID, POPUP_ITEM_BASE, POPUP_MENU_NODE_ID, ROOT_NODE_ID, TOOLTIP_NODE_ID, command_id_slug};

pub(crate) const POPUP_A11Y_IDS: PopupA11yIds = PopupA11yIds {
    root: ROOT_NODE_ID, menu: POPUP_MENU_NODE_ID, item_base: POPUP_ITEM_BASE, tooltip: TOOLTIP_NODE_ID,
};

pub(crate) fn popup_item_author_id(item: &AppPopupItemLayout) -> String {
    if item.has_submenu { return slugify_kebab("menu-", &item.label); }
    match item.action.as_ref().map(UiAction::unscoped) {
        Some(UiAction::Invoke { command }) => command_id_slug(*command),
        Some(UiAction::ColorSlotMenu { library, .. }) => {
            if *library { "color-swatch-palettes" } else { "color-swatch-edit" }.to_owned()
        }
        Some(UiAction::Color { action: layer_ui::ColorAction::Swap }) => "color-swatch-swap".to_owned(),
        _ => slugify_kebab("menu-", &item.label),
    }
}

pub(crate) fn action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.target_node == COMMAND_SEARCH_NODE_ID && req.action == Action::SetValue {
        let Some(ActionData::Value(value)) = req.data.as_ref() else { return None };
        let state = ctx.state_mut();
        let field = state.command_search.field_mut();
        if !field.is_open() { return None; }
        let _ = field.set_text(value);
        return Some(crate::overlays::search_update(state, Some(ctk::Update::intent(ctk::SearchKeyAction::QueryEdited))));
    }
    if req.action == Action::SetValue && let Some(ActionData::Value(value)) = req.data.as_ref()
        && let Some(form) = ctx.state_mut().dialogs.set_text(req.target_node, value) {
        return Some(crate::overlays::form_update(ctx, form));
    }
    let state = ctx.state_mut();
    if let Some(update) = POPUP_A11Y_IDS.handle_action(&mut state.popups, req.target_node, req.action, AppIntent::from) {
        return Some(update);
    }
    (req.action == Action::Click).then(|| crate::overlays::overlay_click(ctx, req.target_node)).flatten()
}
