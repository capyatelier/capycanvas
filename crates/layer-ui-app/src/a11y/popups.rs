use accesskit::{Action, ActionData, ActionRequest};
use ctk::a11y::{TreeBuilder, slugify_kebab};
use ctk::{PopupA11yIds, Update};
use layer_ui::UiAction;

use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx};
use crate::panels::AppIntent;
use crate::popup::AppPopupItemLayout;

use super::{COMMAND_SEARCH_NODE_ID, POPUP_ITEM_BASE, POPUP_MENU_NODE_ID, ROOT_NODE_ID, TOOLTIP_NODE_ID, command_id_slug};

const POPUP_A11Y_IDS: PopupA11yIds = PopupA11yIds {
    root: ROOT_NODE_ID, menu: POPUP_MENU_NODE_ID, item_base: POPUP_ITEM_BASE, tooltip: TOOLTIP_NODE_ID,
};

pub(crate) fn emit(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    POPUP_A11Y_IDS.emit(&state.popups, state.last_viewport, popup_item_author_id, tree);
}

fn popup_item_author_id(item: &AppPopupItemLayout) -> String {
    if item.has_submenu { return slugify_kebab("menu-", &item.label); }
    match &item.action {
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
        state.command_search.editor_mut()?.set_text_and_select_end(value);
        return Some(crate::overlays::search_update(state, Some(ctk::SearchKeyAction::QueryEdited)));
    }
    let state = ctx.state_mut();
    let before = state.popups.content_rev();
    if let Some(update) = POPUP_A11Y_IDS.handle_action(&mut state.popups, req.target_node, req.action, AppIntent::Ui) {
        if state.popups.content_rev() != before { state.epochs.bump_popup(); }
        return Some(update);
    }
    (req.action == Action::Click).then(|| crate::overlays::overlay_click(state, req.target_node)).flatten()
}
