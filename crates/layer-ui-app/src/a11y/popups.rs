use accesskit::{Action, ActionData, ActionRequest, Node, NodeId, Role};
use ctk::a11y::{
    FocusPriority, Region, TreeBuilder, action_button, ak_rect, labeled_button, set_click_enabled,
    text_run_node, toggled,
};
use ctk_scene::Rect;
use layer_ui::{CloseDecision, CommandSearchAction, DrawerAnchor, MessageId, UiAction};

use crate::drawers::resolve_drawer_placement;
use crate::hit::HitTarget;
use crate::host::{UiEventOutcome, WorkspaceHost};
use crate::popup::{AppPopupItemLayout, AppPopupKind as PopupKind, AppPopupModel};
use crate::theme::bounds_to_rect;

use super::{
    ActionCtx, CLOSE_CONFIRM_CANCEL_NODE_ID, CLOSE_CONFIRM_DIALOG_NODE_ID,
    CLOSE_CONFIRM_DISCARD_NODE_ID, CLOSE_CONFIRM_SAVE_NODE_ID, COLUMN_DRAWER_BASE,
    COMMAND_BAR_NODE_ID, COMMAND_RESULT_BASE, COMMAND_RESULTS_NODE_ID,
    COMMAND_SEARCH_CLOSE_NODE_ID, COMMAND_SEARCH_NODE_ID, COMMAND_SEARCH_RUN_NODE_ID,
    DRAWING_WORKSPACE_ROOT_NODE_ID, EmitCtx, POPUP_ITEM_BASE, POPUP_MENU_NODE_ID, ROOT_NODE_ID,
    TOOL_DRAWER_NODE_ID, TOOLTIP_NODE_ID, WORKSPACE_CLOSE_DIALOG_NODE_ID,
    WORKSPACE_CLOSE_DISCARD_NODE_ID, WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID,
    WORKSPACE_CONTAINER_NODE_ID, action_outcome, command_id_slug, rect_from_arr, union_non_empty,
};

pub(super) struct PopupsRegion;

impl<'e, 'a> Region<EmitCtx<'e>, ActionCtx<'a>, UiEventOutcome> for PopupsRegion {
    fn emit(&self, ctx: &EmitCtx<'e>, tree: &mut TreeBuilder) {
        emit_drawers(ctx, tree);
        emit_command_search(ctx, tree);
        emit_overlays(ctx, tree);
    }

    fn action(&mut self, ctx: &mut ActionCtx<'a>, req: &ActionRequest) -> Option<UiEventOutcome> {
        apply_action(ctx.host, req)
    }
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

fn emit_drawer_node(tree: &mut TreeBuilder, rect: Rect, node_id: NodeId, author_id: String) {
    let mut node = Node::new(Role::Group);
    node.set_author_id(author_id);
    node.set_bounds(ak_rect(rect));
    tree.push_child(WORKSPACE_CONTAINER_NODE_ID, node_id, node);
}

fn emit_drawers(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder) {
    let Some(snap) = ctx.snap else {
        return;
    };
    let host = ctx.host;
    let vp = ctx.vp;
    let layout = &snap.layout.workspace.layout;

    if let Some(drawer) = snap.customization.drawer.as_ref()
        && let Some(placement) = resolve_drawer_placement(drawer, layout, vp, host.theme())
    {
        emit_drawer_node(
            tree,
            bounds_to_rect(placement.bounds),
            TOOL_DRAWER_NODE_ID,
            "tool-drawer".to_owned(),
        );
    }

    for drawer in &snap.customization.column_drawers {
        let DrawerAnchor::Column { group, .. } = drawer.anchor else {
            continue;
        };
        let Some(placement) = resolve_drawer_placement(drawer, layout, vp, host.theme()) else {
            continue;
        };
        emit_drawer_node(
            tree,
            bounds_to_rect(placement.bounds),
            NodeId(COLUMN_DRAWER_BASE + u64::from(group)),
            format!("column-drawer-{group}"),
        );
    }
}

fn emit_command_search(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder) {
    let Some(search) = ctx.snap.and_then(|s| s.command_search.as_ref().as_ref()) else {
        return;
    };
    let host = ctx.host;
    let vp = ctx.vp;

    let input_rect = host
        .hits()
        .find_rect(|t| matches!(t, HitTarget::CommandSearchInput))
        .unwrap_or_else(|| Rect::new((vp[0] - 480.0).max(12.0) * 0.5, 64.0, 440.0, 32.0));
    let close_rect = host
        .hits()
        .find_rect(|t| matches!(t, HitTarget::CommandSearchClose))
        .unwrap_or_else(|| Rect::new(input_rect.max_x() + 8.0, input_rect.y, 32.0, 32.0));
    let query_text = host.command_search_query().to_owned();

    tree.push_node(
        COMMAND_SEARCH_RUN_NODE_ID,
        text_run_node(query_text.clone(), input_rect),
    );

    let input_label: String = search
        .parameter
        .as_ref()
        .map(|p| p.label.clone())
        .unwrap_or_else(|| {
            ctx.loc
                .text(MessageId::NATIVE_SEARCH_SEARCH_COMMANDS)
                .to_string()
        });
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
        ctx.loc.text(MessageId::NATIVE_SEARCH_CLOSE_SEARCH).as_ref(),
        close_rect,
    );
    tree.push_node(COMMAND_SEARCH_CLOSE_NODE_ID, close_btn);

    let mut bar_children = vec![COMMAND_SEARCH_NODE_ID, COMMAND_SEARCH_CLOSE_NODE_ID];
    let mut bar_bounds = input_rect.union(close_rect);

    if search.parameter.is_none() {
        let mut result_ids = Vec::new();
        let mut results_bounds = Rect::ZERO;
        for (rect, target) in host.hits().iter() {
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
            list.set_label(ctx.loc.text(MessageId::COMMANDS_COMMANDS).as_ref());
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
    bar.set_label(ctx.loc.text(MessageId::NATIVE_SEARCH_TITLE).as_ref());
    bar.set_bounds(ak_rect(bar_bounds));
    bar.set_children(bar_children);
    tree.push_child(DRAWING_WORKSPACE_ROOT_NODE_ID, COMMAND_BAR_NODE_ID, bar);
    tree.request_focus(FocusPriority::SEARCH, COMMAND_SEARCH_NODE_ID);
}

fn emit_alert_dialog(
    ctx: &EmitCtx<'_>,
    tree: &mut TreeBuilder,
    dialog_id: NodeId,
    heading: &str,
    description: &str,
    focus_id: NodeId,
    buttons: &[(&str, NodeId, &str)],
) {
    let host = ctx.host;
    let mut dialog_children = Vec::new();
    for &(target_name, node_id, label) in buttons {
        if let Some(arr) = host.query_target(target_name)
            && tree.push_node(node_id, action_button(label, rect_from_arr(arr)))
        {
            dialog_children.push(node_id);
        }
    }
    if !dialog_children.is_empty() {
        let mut dialog = Node::new(Role::AlertDialog);
        dialog.set_label(heading);
        dialog.set_description(description);
        dialog.set_bounds(ctx.vp_rect);
        dialog.set_children(dialog_children);
        tree.push_child(ROOT_NODE_ID, dialog_id, dialog);
        tree.request_focus(FocusPriority::MODAL, focus_id);
    }
}

fn emit_overlays(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder) {
    let host = ctx.host;

    if let Some(popup) = host.active_menu_popup() {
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
        menu.set_bounds(popup_bounds(popup, ctx.vp));
        menu.set_expanded(true);
        menu.set_children(item_ids);
        tree.push_child(ROOT_NODE_ID, POPUP_MENU_NODE_ID, menu);
        tree.request_focus(FocusPriority::POPUP, POPUP_MENU_NODE_ID);
    }

    if let Some(tip) = host.active_tooltip_popup()
        && let PopupKind::Tooltip { text } = &tip.kind
    {
        let mut tooltip = Node::new(Role::Tooltip);
        tooltip.set_label(text.as_str());
        tooltip.set_bounds(popup_bounds(tip, ctx.vp));
        tree.push_child(ROOT_NODE_ID, TOOLTIP_NODE_ID, tooltip);
    }

    if let Some((_, heading)) = host.pending_close_confirm() {
        let spec = layer_ui::new_document_spec(&ctx.loc);
        let save_label = ctx.loc.text(MessageId::COMMON_SAVE);
        emit_alert_dialog(
            ctx,
            tree,
            CLOSE_CONFIRM_DIALOG_NODE_ID,
            heading,
            spec.unsaved_description.as_ref(),
            CLOSE_CONFIRM_SAVE_NODE_ID,
            &[
                ("close-confirm:cancel", CLOSE_CONFIRM_CANCEL_NODE_ID, spec.cancel.as_ref()),
                ("close-confirm:discard", CLOSE_CONFIRM_DISCARD_NODE_ID, spec.discard.as_ref()),
                ("close-confirm:save", CLOSE_CONFIRM_SAVE_NODE_ID, save_label.as_ref()),
            ],
        );
    }

    if host.workspace_close_recovery_open() {
        let copy = layer_ui::bootstrap_view(&ctx.loc);
        emit_alert_dialog(
            ctx,
            tree,
            WORKSPACE_CLOSE_DIALOG_NODE_ID,
            copy.recovery.workspace_not_saved.as_ref(),
            copy.recovery.close_save_failed.as_ref(),
            WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID,
            &[
                ("workspace-close:keep-open", WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID, copy.common.keep_open.as_ref()),
                ("workspace-close:discard", WORKSPACE_CLOSE_DISCARD_NODE_ID, copy.recovery.close_without_saving.as_ref()),
            ],
        );
    }
}

fn apply_action(host: &mut WorkspaceHost, req: &ActionRequest) -> Option<UiEventOutcome> {
    let raw = req.target_node.0;

    if req.target_node == COMMAND_SEARCH_NODE_ID && req.action == Action::SetValue {
        let mut out = UiEventOutcome::default();
        if let Some(ActionData::Value(val)) = req.data.as_ref() {
            let text = val.to_string();
            host.set_command_search_query(text.clone());
            let entering_param = host
                .snapshot()
                .and_then(|s| s.command_search.as_ref().as_ref())
                .is_some_and(|cs| cs.parameter.is_some());
            if !entering_param {
                out.actions.push(UiAction::CommandSearch {
                    action: CommandSearchAction::Query { text },
                });
            }
            out.consumed = true;
            out.needs_rebuild = true;
            out.a11y_changed = true;
        }
        return Some(out);
    }

    if req.action != Action::Click {
        return None;
    }

    if req.target_node == COMMAND_SEARCH_CLOSE_NODE_ID {
        return Some(action_outcome(UiAction::CommandSearch {
            action: CommandSearchAction::Close,
        }));
    }

    if (COMMAND_RESULT_BASE..COMMAND_RESULT_BASE + 100).contains(&raw) {
        let mut out = UiEventOutcome::default();
        let idx = (raw - COMMAND_RESULT_BASE) as usize;
        let target = host
            .snapshot()
            .and_then(|s| s.command_search.as_ref().as_ref())
            .and_then(|cs| {
                let cmd = cs.results.get(idx)?;
                let value = cs
                    .parameter
                    .as_ref()
                    .map(|_| host.command_search_query().to_owned());
                Some((cmd.id.clone(), cmd.enabled, value))
            });
        if let Some((id, enabled, value)) = target {
            if enabled {
                out.actions.push(UiAction::CommandSearch {
                    action: CommandSearchAction::Execute { id, value },
                });
                out.needs_rebuild = true;
                out.a11y_changed = true;
            }
            out.consumed = true;
        }
        return Some(out);
    }

    if let Some((req_id, _)) = host.pending_close_confirm() {
        let decision = match req.target_node {
            CLOSE_CONFIRM_CANCEL_NODE_ID => Some(CloseDecision::Cancel),
            CLOSE_CONFIRM_DISCARD_NODE_ID => Some(CloseDecision::Discard),
            CLOSE_CONFIRM_SAVE_NODE_ID => Some(CloseDecision::Save),
            _ => None,
        };
        if let Some(decision) = decision {
            return Some(UiEventOutcome {
                close_confirm_response: Some((req_id, decision)),
                consumed: true,
                needs_rebuild: true,
                a11y_changed: true,
                ..UiEventOutcome::default()
            });
        }
    }

    if host.workspace_close_recovery_open() {
        let discard = match req.target_node {
            WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID => Some(false),
            WORKSPACE_CLOSE_DISCARD_NODE_ID => Some(true),
            _ => None,
        };
        if let Some(discard) = discard {
            return Some(UiEventOutcome {
                workspace_close_recovery: Some(discard),
                consumed: true,
                needs_rebuild: true,
                a11y_changed: true,
                ..UiEventOutcome::default()
            });
        }
    }

    if (POPUP_ITEM_BASE..POPUP_ITEM_BASE + 512).contains(&raw) {
        let idx = (raw - POPUP_ITEM_BASE) as usize;
        return Some(host.activate_popup_item(idx));
    }

    None
}
