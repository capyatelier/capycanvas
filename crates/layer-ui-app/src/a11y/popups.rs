use accesskit::{Action, ActionData, ActionRequest};
use ctk::a11y::{TreeBuilder, index_in_range, slugify_kebab};
use ctk::{PopupA11yIds, Update};
use layer_ui::{CloseDecision, CommandSearchAction, UiAction};

use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx};
use crate::panels::AppIntent;
use crate::popup::AppPopupItemLayout;

use super::{
    CLOSE_CONFIRM_CANCEL_NODE_ID, CLOSE_CONFIRM_DISCARD_NODE_ID, CLOSE_CONFIRM_SAVE_NODE_ID,
    COMMAND_RESULT_BASE, COMMAND_SEARCH_CLOSE_NODE_ID, COMMAND_SEARCH_NODE_ID, POPUP_ITEM_BASE,
    POPUP_MENU_NODE_ID, ROOT_NODE_ID, TOOLTIP_NODE_ID, WORKSPACE_CLOSE_DISCARD_NODE_ID,
    WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID, action_update, command_id_slug,
};

const POPUP_A11Y_IDS: PopupA11yIds = PopupA11yIds {
    root: ROOT_NODE_ID,
    menu: POPUP_MENU_NODE_ID,
    item_base: POPUP_ITEM_BASE,
    tooltip: TOOLTIP_NODE_ID,
};

pub(crate) fn emit(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    POPUP_A11Y_IDS.emit(&state.popups, state.last_viewport, popup_item_author_id, tree);
}

fn popup_item_author_id(item: &AppPopupItemLayout) -> String {
    if item.has_submenu {
        return slugify_kebab("menu-", &item.label);
    }
    match &item.action {
        Some(UiAction::Invoke { command }) => command_id_slug(*command),
        Some(UiAction::ColorSlotMenu { library, .. }) => {
            if *library { "color-swatch-palettes" } else { "color-swatch-edit" }.to_owned()
        }
        Some(UiAction::Color { action: layer_ui::ColorAction::Swap }) => {
            "color-swatch-swap".to_owned()
        }
        _ => slugify_kebab("menu-", &item.label),
    }
}

pub(crate) fn action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.target_node == COMMAND_SEARCH_NODE_ID && req.action == Action::SetValue {
        let mut upd = Update::ignored();
        if let Some(ActionData::Value(val)) = req.data.as_ref() {
            let text = val.to_string();
            let state = ctx.state_mut();
            state.command_search.query = text.clone();
            let entering_param = state
                .snapshot
                .as_deref()
                .and_then(|s| s.command_search.as_ref().as_ref())
                .is_some_and(|cs| cs.parameter.is_some());
            if !entering_param {
                upd.intents.push(AppIntent::Ui(UiAction::CommandSearch {
                    action: CommandSearchAction::Query { text },
                }));
            }
            upd.consumed = true;
        }
        return Some(upd);
    }
    if req.action != Action::Click {
        return None;
    }
    if req.target_node == COMMAND_SEARCH_CLOSE_NODE_ID {
        return Some(action_update(UiAction::CommandSearch { action: CommandSearchAction::Close }));
    }
    if let Some(idx) = index_in_range(req.target_node, COMMAND_RESULT_BASE, 100) {
        let mut upd = Update::ignored();
        let state = ctx.state();
        let target = state
            .snapshot
            .as_deref()
            .and_then(|s| s.command_search.as_ref().as_ref())
            .and_then(|cs| {
                let cmd = cs.results.get(idx)?;
                let value = cs.parameter.as_ref().map(|_| state.command_search.query.clone());
                Some((cmd.id.clone(), cmd.enabled, value))
            });
        if let Some((id, enabled, value)) = target {
            if enabled {
                upd.intents.push(AppIntent::Ui(UiAction::CommandSearch {
                    action: CommandSearchAction::Execute { id, value },
                }));
            }
            upd.consumed = true;
        }
        return Some(upd);
    }
    if let Some((req_id, _)) = ctx.state().pending_close_confirm() {
        let decision = match req.target_node {
            CLOSE_CONFIRM_CANCEL_NODE_ID => Some(CloseDecision::Cancel),
            CLOSE_CONFIRM_DISCARD_NODE_ID => Some(CloseDecision::Discard),
            CLOSE_CONFIRM_SAVE_NODE_ID => Some(CloseDecision::Save),
            _ => None,
        };
        if let Some(decision) = decision {
            return Some(Update::intent(AppIntent::CloseConfirm(req_id, decision)));
        }
    }
    if ctx.state().workspace_close_recovery_open {
        let discard = match req.target_node {
            WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID => Some(false),
            WORKSPACE_CLOSE_DISCARD_NODE_ID => Some(true),
            _ => None,
        };
        if let Some(discard) = discard {
            return Some(Update::intent(AppIntent::WorkspaceCloseRecovery(discard)));
        }
    }
    POPUP_A11Y_IDS.item_index(req.target_node).map(|idx| {
        let opener = ctx.state().popups.opener();
        let mut upd = ctx.state_mut().popups.activate_menu_item(idx, AppIntent::Ui);
        if ctx.state().popups.top_menu().is_none() {
            ctx.state_mut().epochs.bump_popup();
            if let Some((mount, Some(node))) = opener
                && ctx.state().parts.is_mount_live(mount)
            {
                upd = upd.with_focus(node);
            }
        }
        upd
    })
}
