use accesskit::{Action, ActionData, ActionRequest, Node, NodeId, Role};
use ctk::EventResponse;
use ctk::a11y::{
    FocusPriority, TreeBuilder, action_button, ak_rect, labeled_button, set_click_enabled,
    text_run_node, toggled,
};
use ctk_scene::Rect;
use layer_ui::{CloseDecision, CommandSearchAction, MessageId, UiAction};

use crate::hit::{ComponentKey, HitTarget, TargetQuery};
use crate::host::CapyCtx;
use crate::panels::AppMsg;
use crate::popup::{AppPopupItemLayout, AppPopupKind as PopupKind, AppPopupModel};

use super::{
    CLOSE_CONFIRM_CANCEL_NODE_ID, CLOSE_CONFIRM_DIALOG_NODE_ID, CLOSE_CONFIRM_DISCARD_NODE_ID,
    CLOSE_CONFIRM_SAVE_NODE_ID, COMMAND_BAR_NODE_ID, COMMAND_RESULT_BASE, COMMAND_RESULTS_NODE_ID,
    COMMAND_SEARCH_CLOSE_NODE_ID, COMMAND_SEARCH_NODE_ID, COMMAND_SEARCH_RUN_NODE_ID,
    DRAWING_WORKSPACE_ROOT_NODE_ID, POPUP_ITEM_BASE, POPUP_MENU_NODE_ID, ROOT_NODE_ID,
    TOOLTIP_NODE_ID, WORKSPACE_CLOSE_DIALOG_NODE_ID, WORKSPACE_CLOSE_DISCARD_NODE_ID,
    WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID, action_response, command_id_slug, union_non_empty,
    vp_ak_rect,
};

pub(crate) fn emit(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    emit_command_search(ctx, tree);
    emit_overlays(ctx, tree);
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

fn emit_command_search(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    let Some(search) = state
        .snapshot
        .as_deref()
        .and_then(|s| s.command_search.as_ref().as_ref())
    else {
        return;
    };
    let vp = state.last_viewport;
    let loc = ctx.loc();

    let input_rect = state
        .hits
        .find_rect(|t| matches!(t, HitTarget::CommandSearchInput))
        .unwrap_or_else(|| Rect::new((vp[0] - 480.0).max(12.0) * 0.5, 64.0, 440.0, 32.0));
    let close_rect = state
        .hits
        .find_rect(|t| matches!(t, HitTarget::CommandSearchClose))
        .unwrap_or_else(|| Rect::new(input_rect.max_x() + 8.0, input_rect.y, 32.0, 32.0));
    let query_text = state.command_search_query.clone();

    tree.push_node(
        COMMAND_SEARCH_RUN_NODE_ID,
        text_run_node(query_text.clone(), input_rect),
    );

    let input_label: String = search
        .parameter
        .as_ref()
        .map(|p| p.label.clone())
        .unwrap_or_else(|| loc.text(MessageId::NATIVE_SEARCH_SEARCH_COMMANDS).to_string());
    let mut input = Node::new(Role::SearchInput);
    input.set_author_id("command-search");
    input.set_label(input_label);
    input.set_value(query_text);
    input.set_bounds(ak_rect(input_rect));
    input.set_children(vec![COMMAND_SEARCH_RUN_NODE_ID]);
    input.add_action(Action::SetValue);
    input.add_action(Action::Focus);
    tree.push_node(COMMAND_SEARCH_NODE_ID, input);

    let close_btn = labeled_button(
        "command-search-close",
        loc.text(MessageId::NATIVE_SEARCH_CLOSE_SEARCH).as_ref(),
        close_rect,
    );
    tree.push_node(COMMAND_SEARCH_CLOSE_NODE_ID, close_btn);

    let mut bar_children = vec![COMMAND_SEARCH_NODE_ID, COMMAND_SEARCH_CLOSE_NODE_ID];
    let mut bar_bounds = input_rect.union(close_rect);

    if search.parameter.is_none() {
        let mut result_ids = Vec::new();
        let mut results_bounds = Rect::ZERO;
        for (rect, target) in state.hits.iter() {
            if let HitTarget::CommandSearchResult { index, enabled, .. } = target {
                let Some(cmd) = search.results.get(*index) else {
                    continue;
                };
                let rid = NodeId(COMMAND_RESULT_BASE + *index as u64);
                let mut row = Node::new(Role::Button);
                row.set_author_id(format!("command-result-{index}"));
                row.set_label(cmd.label.as_str());
                row.set_bounds(ak_rect(*rect));
                set_click_enabled(&mut row, *enabled);
                if tree.push_node(rid, row) {
                    result_ids.push(rid);
                    results_bounds = union_non_empty(results_bounds, *rect);
                }
            }
        }
        if !result_ids.is_empty() {
            let mut list = Node::new(Role::Group);
            list.set_author_id("command-results");
            list.set_label(loc.text(MessageId::COMMANDS_COMMANDS).as_ref());
            list.set_bounds(ak_rect(results_bounds));
            list.set_children(result_ids);
            if tree.push_node(COMMAND_RESULTS_NODE_ID, list) {
                bar_children.push(COMMAND_RESULTS_NODE_ID);
                bar_bounds = bar_bounds.union(results_bounds);
            }
        }
    }

    let mut bar = Node::new(Role::Dialog);
    bar.set_author_id("command-bar");
    bar.set_label(loc.text(MessageId::NATIVE_SEARCH_TITLE).as_ref());
    bar.set_bounds(ak_rect(bar_bounds));
    bar.set_children(bar_children);
    tree.push_child(DRAWING_WORKSPACE_ROOT_NODE_ID, COMMAND_BAR_NODE_ID, bar);
    tree.request_focus(FocusPriority::SEARCH, COMMAND_SEARCH_NODE_ID);
}

fn emit_alert_dialog(
    ctx: &CapyCtx<'_>,
    tree: &mut TreeBuilder<ComponentKey>,
    dialog_id: NodeId,
    heading: &str,
    description: &str,
    focus_id: NodeId,
    buttons: &[(TargetQuery, NodeId, &str)],
) {
    let state = ctx.state();
    let mut dialog_children = Vec::new();
    for &(target, node_id, label) in buttons {
        if let Some(rect) = state.target_rect(target)
            && tree.push_node(node_id, action_button(label, rect))
        {
            dialog_children.push(node_id);
        }
    }
    if !dialog_children.is_empty() {
        let mut dialog = Node::new(Role::AlertDialog);
        dialog.set_label(heading);
        dialog.set_description(description);
        dialog.set_bounds(vp_ak_rect(state.last_viewport));
        dialog.set_children(dialog_children);
        tree.push_child(ROOT_NODE_ID, dialog_id, dialog);
        tree.request_focus(FocusPriority::MODAL, focus_id);
    }
}

fn emit_overlays(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    let vp = state.last_viewport;
    let loc = ctx.loc();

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

    if let Some((_, heading)) = state.pending_close_confirm() {
        let spec = layer_ui::new_document_spec(loc);
        let save_label = loc.text(MessageId::COMMON_SAVE);
        emit_alert_dialog(
            ctx,
            tree,
            CLOSE_CONFIRM_DIALOG_NODE_ID,
            heading,
            spec.unsaved_description.as_ref(),
            CLOSE_CONFIRM_SAVE_NODE_ID,
            &[
                (TargetQuery::CloseConfirm(CloseDecision::Cancel), CLOSE_CONFIRM_CANCEL_NODE_ID, spec.cancel.as_ref()),
                (TargetQuery::CloseConfirm(CloseDecision::Discard), CLOSE_CONFIRM_DISCARD_NODE_ID, spec.discard.as_ref()),
                (TargetQuery::CloseConfirm(CloseDecision::Save), CLOSE_CONFIRM_SAVE_NODE_ID, save_label.as_ref()),
            ],
        );
    }

    if state.workspace_close_recovery_open {
        let copy = layer_ui::bootstrap_view(loc);
        emit_alert_dialog(
            ctx,
            tree,
            WORKSPACE_CLOSE_DIALOG_NODE_ID,
            copy.recovery.workspace_not_saved.as_ref(),
            copy.recovery.close_save_failed.as_ref(),
            WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID,
            &[
                (
                    TargetQuery::WorkspaceClose { discard: false },
                    WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID,
                    copy.common.keep_open.as_ref(),
                ),
                (
                    TargetQuery::WorkspaceClose { discard: true },
                    WORKSPACE_CLOSE_DISCARD_NODE_ID,
                    copy.recovery.close_without_saving.as_ref(),
                ),
            ],
        );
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
