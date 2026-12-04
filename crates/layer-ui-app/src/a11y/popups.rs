use accesskit::{Action, ActionData, ActionRequest, Node, NodeId, Role};
use ctk::EventResponse;
use ctk::a11y::{FocusPriority, TreeBuilder, ak_rect, set_click_enabled, toggled};
use ctk_scene::Rect;
use layer_ui::{CloseDecision, CommandSearchAction, UiAction};

use crate::hit::ComponentKey;
use crate::host::CapyCtx;
use crate::panels::AppMsg;
use crate::popup::{AppPopupItemLayout, AppPopupKind as PopupKind, AppPopupModel};

use super::{
    CLOSE_CONFIRM_CANCEL_NODE_ID, CLOSE_CONFIRM_DISCARD_NODE_ID, CLOSE_CONFIRM_SAVE_NODE_ID,
    COMMAND_RESULT_BASE, COMMAND_SEARCH_CLOSE_NODE_ID, COMMAND_SEARCH_NODE_ID, POPUP_ITEM_BASE,
    POPUP_MENU_NODE_ID, ROOT_NODE_ID, TOOLTIP_NODE_ID, WORKSPACE_CLOSE_DISCARD_NODE_ID,
    WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID, action_response, command_id_slug,
};

pub(crate) fn emit(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    emit_popup_surfaces(ctx, tree);
}

fn menu_slug_from_label(text: &str) -> String {
    let mut slug = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                slug.push(lower);
            }
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    format!("menu-{slug}")
}

fn popup_item_author_id(item: &AppPopupItemLayout) -> String {
    if item.has_submenu {
        return menu_slug_from_label(&item.label);
    }
    match &item.action {
        Some(UiAction::Invoke { command }) => command_id_slug(*command),
        Some(UiAction::ColorSlotMenu { library, .. }) => {
            if *library {
                "color-swatch-palettes".to_owned()
            } else {
                "color-swatch-edit".to_owned()
            }
        }
        Some(UiAction::Color {
            action: layer_ui::ColorAction::Swap,
        }) => "color-swatch-swap".to_owned(),
        _ => menu_slug_from_label(&item.label),
    }
}

fn popup_bounds(popup: &AppPopupModel, vp: [f32; 2]) -> accesskit::Rect {
    ak_rect(popup.placed_rect(Rect::new(0.0, 0.0, vp[0], vp[1])))
}

fn emit_popup_surfaces(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    let vp = state.last_viewport;

    if let Some(popup) = state.active_menu_popup.as_ref() {
        let mut item_ids = Vec::new();
        for item in &popup.items {
            let iid = NodeId(POPUP_ITEM_BASE + item.index as u64);
            let mut node = Node::new(Role::MenuItem);
            node.set_author_id(popup_item_author_id(item));
            node.set_label(item.label.as_str());
            node.set_bounds(ak_rect(item.rect));
            set_click_enabled(&mut node, item.enabled);
            if let Some(sel) = item.selected {
                node.set_toggled(toggled(sel));
            }
            if tree.push_node(iid, node) {
                item_ids.push(iid);
            }
        }
        let title = match &popup.kind {
            PopupKind::Menu { title, .. } => title.as_str(),
            PopupKind::Tooltip { .. } => "Menu",
        };
        let mut menu = Node::new(Role::Menu);
        menu.set_label(title);
        menu.set_bounds(popup_bounds(popup, vp));
        menu.set_expanded(true);
        menu.set_children(item_ids);
        tree.push_child(ROOT_NODE_ID, POPUP_MENU_NODE_ID, menu);
        tree.request_focus(FocusPriority::POPUP, POPUP_MENU_NODE_ID);
    }

    if let Some(tip) = state.active_tooltip_popup.as_ref()
        && let PopupKind::Tooltip { text } = &tip.kind
    {
        let mut tooltip = Node::new(Role::Tooltip);
        tooltip.set_label(text.as_str());
        tooltip.set_bounds(popup_bounds(tip, vp));
        tree.push_child(ROOT_NODE_ID, TOOLTIP_NODE_ID, tooltip);
    }
}

pub(crate) fn action(
    ctx: &mut CapyCtx<'_>,
    req: &ActionRequest,
) -> Option<EventResponse<AppMsg>> {
    let raw = req.target_node.0;

    if req.target_node == COMMAND_SEARCH_NODE_ID && req.action == Action::SetValue {
        let mut resp = EventResponse::default();
        if let Some(ActionData::Value(val)) = req.data.as_ref() {
            let text = val.to_string();
            let state = ctx.state_mut();
            state.command_search_query = text.clone();
            let entering_param = state
                .snapshot
                .as_deref()
                .and_then(|s| s.command_search.as_ref().as_ref())
                .is_some_and(|cs| cs.parameter.is_some());
            if !entering_param {
                resp.messages.push(AppMsg::Ui(UiAction::CommandSearch {
                    action: CommandSearchAction::Query { text },
                }));
            }
            resp.consumed = true;
            resp.needs_rebuild = true;
            resp.a11y_changed = true;
        }
        return Some(resp);
    }

    if req.action != Action::Click {
        return None;
    }

    if req.target_node == COMMAND_SEARCH_CLOSE_NODE_ID {
        return Some(action_response(UiAction::CommandSearch {
            action: CommandSearchAction::Close,
        }));
    }

    if (COMMAND_RESULT_BASE..COMMAND_RESULT_BASE + 100).contains(&raw) {
        let mut resp = EventResponse::default();
        let idx = (raw - COMMAND_RESULT_BASE) as usize;
        let state = ctx.state();
        let target = state
            .snapshot
            .as_deref()
            .and_then(|s| s.command_search.as_ref().as_ref())
            .and_then(|cs| {
                let cmd = cs.results.get(idx)?;
                let value = cs
                    .parameter
                    .as_ref()
                    .map(|_| state.command_search_query.clone());
                Some((cmd.id.clone(), cmd.enabled, value))
            });
        if let Some((id, enabled, value)) = target {
            if enabled {
                resp.messages.push(AppMsg::Ui(UiAction::CommandSearch {
                    action: CommandSearchAction::Execute { id, value },
                }));
                resp.needs_rebuild = true;
                resp.a11y_changed = true;
            }
            resp.consumed = true;
        }
        return Some(resp);
    }

    if let Some((req_id, _)) = ctx.state().pending_close_confirm() {
        let decision = match req.target_node {
            CLOSE_CONFIRM_CANCEL_NODE_ID => Some(CloseDecision::Cancel),
            CLOSE_CONFIRM_DISCARD_NODE_ID => Some(CloseDecision::Discard),
            CLOSE_CONFIRM_SAVE_NODE_ID => Some(CloseDecision::Save),
            _ => None,
        };
        if let Some(decision) = decision {
            let mut resp = EventResponse::action(AppMsg::CloseConfirm(req_id, decision));
            resp.a11y_changed = true;
            return Some(resp);
        }
    }

    if ctx.state().workspace_close_recovery_open {
        let discard = match req.target_node {
            WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID => Some(false),
            WORKSPACE_CLOSE_DISCARD_NODE_ID => Some(true),
            _ => None,
        };
        if let Some(discard) = discard {
            let mut resp = EventResponse::action(AppMsg::WorkspaceCloseRecovery(discard));
            resp.a11y_changed = true;
            return Some(resp);
        }
    }

    if (POPUP_ITEM_BASE..POPUP_ITEM_BASE + 512).contains(&raw) {
        let idx = (raw - POPUP_ITEM_BASE) as usize;
        return Some(ctx.state_mut().activate_popup_item_response(idx));
    }

    None
}
