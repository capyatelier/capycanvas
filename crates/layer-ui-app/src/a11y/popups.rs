use accesskit::{Action, ActionData, ActionRequest};
use ctk::a11y::{TreeBuilder, slugify_kebab};
use ctk::{PopupA11yIds, Update};
use layer_ui::UiAction;

use crate::hit::ComponentKey;
use crate::host::CapyEventCtx;
use crate::panels::AppIntent;
use crate::popup::AppPopupItemLayout;

use super::{COMMAND_SEARCH_NODE_ID, POPUP_ITEM_BASE, POPUP_MENU_NODE_ID, ROOT_NODE_ID, TOOLTIP_NODE_ID, command_id_slug};

const POPUP_A11Y_IDS: PopupA11yIds = PopupA11yIds {
    root: ROOT_NODE_ID, menu: POPUP_MENU_NODE_ID, item_base: POPUP_ITEM_BASE, tooltip: TOOLTIP_NODE_ID,
};

pub(crate) fn contains_native_node(state: &crate::host::HostState, node: accesskit::NodeId) -> bool {
    POPUP_A11Y_IDS.contains_node(&state.popups, node)
}

pub(crate) fn native_tree(state: &crate::host::HostState, focus: accesskit::NodeId) -> accesskit::TreeUpdate {
    let mut tree = TreeBuilder::<ComponentKey>::new(ROOT_NODE_ID, focus);
    let vp = state.popups.viewport();
    POPUP_A11Y_IDS.emit(&state.popups, [vp.width, vp.height], popup_item_author_id, &mut tree);
    tree.finish_update(accesskit::Node::new(accesskit::Role::Window))
}

pub(crate) fn append_native(update: &mut accesskit::TreeUpdate, popup: &accesskit::TreeUpdate) {
    let before_dialog = update.nodes.iter().find(|(id, _)| *id == ROOT_NODE_ID)
        .and_then(|(_, root)| root.children().iter().position(|child| {
            update.nodes.iter().any(|(id, node)| id == child && matches!(node.role(), accesskit::Role::Dialog | accesskit::Role::AlertDialog))
        }));
    for (id, node) in &popup.nodes {
        if *id == ROOT_NODE_ID {
            if let Some((_, root)) = update.nodes.iter_mut().find(|(id, _)| *id == ROOT_NODE_ID) {
                let mut children = root.children().to_vec();
                let index = before_dialog.unwrap_or(children.len());
                children.splice(index..index, node.children().iter().copied());
                root.set_children(children);
            }
        } else {
            update.nodes.push((*id, node.clone()));
        }
    }
    if popup.nodes.iter().any(|(id, _)| *id == popup.focus && *id != ROOT_NODE_ID) {
        update.focus = popup.focus;
    }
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
    if let Some(update) = POPUP_A11Y_IDS.handle_action(&mut state.popups, req.target_node, req.action, AppIntent::from) {
        if state.popups.content_rev() != before { state.epochs.bump_popup(); }
        return Some(update);
    }
    (req.action == Action::Click).then(|| crate::overlays::overlay_click(ctx, req.target_node)).flatten()
}
