use accesskit::{Action, ActionRequest, HasPopup, Node, NodeId, Rect as AkRect, Role};
use ctk::EventResponse;
use ctk::a11y::{TreeBuilder, action_button, ak_rect, labeled_button, set_click_enabled, toggled};
use ctk_scene::Rect;
use layer_ui::{ApplicationMenu, CommandId, Localizer, UiAction, UiSnapshot, WorkspaceCommand};

use crate::hit::{ComponentKey, HitTarget, TargetQuery, WindowCommand, WindowControlButton};
use crate::host::CapyCtx;
use crate::panels::AppMsg;

use super::{
    DRAWING_TAB_BASE, DRAWING_TABS_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, HEADER_MENU_BASE,
    HEADER_NODE_ID, WINDOW_CLOSE_NODE_ID, WINDOW_MAXIMIZE_NODE_ID, WINDOW_MINIMIZE_NODE_ID,
    WORKSPACE_SWITCH_BASE, ZEN_NODE_ID, action_response, labeled_tab, maybe_action_response,
    union_non_empty,
};

fn menu_info(menu: ApplicationMenu) -> (u64, &'static str) {
    match menu {
        ApplicationMenu::File => (0, "application-menu-file"),
        ApplicationMenu::Edit => (1, "application-menu-edit"),
        ApplicationMenu::Image => (2, "application-menu-image"),
        ApplicationMenu::Layer => (3, "application-menu-layer"),
        ApplicationMenu::Select => (4, "application-menu-select"),
        ApplicationMenu::Filter => (5, "application-menu-filter"),
        ApplicationMenu::View => (6, "application-menu-view"),
        ApplicationMenu::Window => (7, "application-menu-window"),
        ApplicationMenu::Primary => (8, "application-primary-menu"),
    }
}

fn menu_from_index(idx: u64) -> Option<ApplicationMenu> {
    match idx {
        0 => Some(ApplicationMenu::File),
        1 => Some(ApplicationMenu::Edit),
        2 => Some(ApplicationMenu::Image),
        3 => Some(ApplicationMenu::Layer),
        4 => Some(ApplicationMenu::Select),
        5 => Some(ApplicationMenu::Filter),
        6 => Some(ApplicationMenu::View),
        7 => Some(ApplicationMenu::Window),
        8 => Some(ApplicationMenu::Primary),
        _ => None,
    }
}

pub(super) fn window_title(snap: Option<&UiSnapshot>, loc: &Localizer) -> String {
    let app_name = layer_ui::bootstrap_view(loc).app_name;
    let Some(snap) = snap else {
        return app_name.to_string();
    };
    match snap
        .document
        .tabs
        .iter()
        .find(|t| t.active)
        .or_else(|| snap.document.tabs.first())
    {
        Some(tab) => {
            let mark = if snap.document.document_file.modified {
                "• "
            } else {
                ""
            };
            format!("{mark}{} · {app_name}", tab.title)
        }
        None => app_name.to_string(),
    }
}

pub(crate) fn emit(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    let snap = state.snapshot.as_deref();
    let loc = ctx.loc();
    let mut header_children: Vec<NodeId> = Vec::new();

    if let Some(zen_rect) = state.target_rect(TargetQuery::Zen) {
        let zen_on = snap.is_some_and(|s| s.layout.workspace.zen_mode);
        let mut zen = labeled_button("zen-capy", "Zen Mode", zen_rect);
        zen.set_toggled(toggled(zen_on));
        if tree.push_node(ZEN_NODE_ID, zen) {
            header_children.push(ZEN_NODE_ID);
        }
    }

    for (rect, target) in state.hits.iter() {
        if let HitTarget::HeaderMenuButton { menu } = target {
            let (idx, author_id) = menu_info(*menu);
            let id = NodeId(HEADER_MENU_BASE + idx);
            let mut btn = labeled_button(author_id, menu.localized_label(loc).as_ref(), *rect);
            btn.set_has_popup(HasPopup::Menu);
            if tree.push_node(id, btn) {
                header_children.push(id);
            }
        }
    }

    if let Some(snap) = snap {
        let mut tab_ids = Vec::new();
        let mut tabs_bounds = Rect::ZERO;
        for (idx, tab) in snap.document.tabs.iter().take(96).enumerate() {
            let Some(rect) = state
                .hits
                .find_rect(|t| matches!(t, HitTarget::DrawingTab { id } if *id == tab.id))
            else {
                continue;
            };
            let tid = NodeId(DRAWING_TAB_BASE + idx as u64);
            let name = if tab.active && snap.document.document_file.modified {
                format!("• {}", tab.title)
            } else {
                tab.title.clone()
            };
            let tab_node = labeled_tab(format!("drawing-tab-{}", tab.id), name, ak_rect(rect));
            if tree.push_node(tid, tab_node) {
                tab_ids.push(tid);
                tabs_bounds = union_non_empty(tabs_bounds, rect);
            }
        }
        if !tab_ids.is_empty() {
            let mut strip = Node::new(Role::TabList);
            strip.set_author_id("drawing-tabs");
            strip.set_label("Drawings");
            strip.set_bounds(ak_rect(tabs_bounds));
            strip.set_children(tab_ids);
            if tree.push_node(DRAWING_TABS_NODE_ID, strip) {
                header_children.push(DRAWING_TABS_NODE_ID);
            }
        }
        let active_ws = snap.layout.workspace_id.as_deref();
        for (idx, choice) in snap.layout.workspace_switcher.iter().take(100).enumerate() {
            let Some(rect) = state.hits.find_rect(
                |t| matches!(t, HitTarget::WorkspaceSwitch { id } if *id == choice.id),
            ) else {
                continue;
            };
            let wid = NodeId(WORKSPACE_SWITCH_BASE + idx as u64);
            let mut btn = Node::new(Role::Button);
            btn.set_author_id(format!("workspace-switch-{}", choice.id));
            btn.set_label(choice.name.as_str());
            btn.set_bounds(ak_rect(rect));
            btn.set_toggled(toggled(active_ws == Some(choice.id.as_str())));
            set_click_enabled(&mut btn, snap.layout.workspace_ready);
            if tree.push_node(wid, btn) {
                header_children.push(wid);
            }
        }
    }

    let maximized = state.window_chrome.chrome().maximized;
    let control_labels = state.window_control_labels();
    for (id, button) in [
        (WINDOW_MINIMIZE_NODE_ID, WindowControlButton::Minimize),
        (WINDOW_MAXIMIZE_NODE_ID, WindowControlButton::Maximize),
        (WINDOW_CLOSE_NODE_ID, WindowControlButton::Close),
    ] {
        if let Some(rect) = state.target_rect(TargetQuery::WindowControl(button)) {
            let btn = action_button(control_labels.label_for(button, maximized), rect);
            if tree.push_node(id, btn) {
                header_children.push(id);
            }
        }
    }

    if !header_children.is_empty() {
        let header_h = state.header_geometry.as_ref().map_or(44.0, |g| g.size.height());
        let mut header = Node::new(Role::Toolbar);
        header.set_author_id("title-bar");
        header.set_label("Application header");
        header.set_bounds(AkRect::new(
            0.0,
            0.0,
            f64::from(state.last_viewport[0]),
            f64::from(header_h),
        ));
        header.set_children(header_children);
        tree.push_child(DRAWING_WORKSPACE_ROOT_NODE_ID, HEADER_NODE_ID, header);
    }
}

pub(crate) fn action(
    ctx: &mut CapyCtx<'_>,
    req: &ActionRequest,
) -> Option<EventResponse<AppMsg>> {
    if req.action != Action::Click {
        return None;
    }
    let state = ctx.state();
    let raw = req.target_node.0;

    if req.target_node == ZEN_NODE_ID {
        return Some(action_response(UiAction::Invoke {
            command: CommandId::ZenMode,
        }));
    }

    let window_control = match req.target_node {
        WINDOW_MINIMIZE_NODE_ID => Some((WindowCommand::Minimize, WindowControlButton::Minimize)),
        WINDOW_MAXIMIZE_NODE_ID => {
            Some((WindowCommand::ToggleMaximize, WindowControlButton::Maximize))
        }
        WINDOW_CLOSE_NODE_ID => Some((WindowCommand::Close, WindowControlButton::Close)),
        _ => None,
    };
    if let Some((window_cmd, button)) = window_control {
        if state
            .hits
            .find_rect(|t| matches!(t, HitTarget::WindowControl { button: b } if *b == button))
            .is_some()
        {
            let mut r = EventResponse::consumed();
            r.messages.push(AppMsg::Window(window_cmd));
            return Some(r);
        }
        return Some(EventResponse::default());
    }

    if (HEADER_MENU_BASE..HEADER_MENU_BASE + 16).contains(&raw) {
        let mut r = EventResponse::default();
        if let Some(menu) = menu_from_index(raw - HEADER_MENU_BASE)
            && let Some(anchor) = state
                .hits
                .find_rect(|t| matches!(t, HitTarget::HeaderMenuButton { menu: m } if *m == menu))
        {
            r.messages.push(AppMsg::OpenMenu(menu, anchor));
            r.consumed = true;
            r.needs_rebuild = true;
            r.popup_changed = true;
            r.a11y_changed = true;
        }
        return Some(r);
    }

    if (DRAWING_TAB_BASE..DRAWING_TAB_BASE + 100).contains(&raw) {
        let idx = (raw - DRAWING_TAB_BASE) as usize;
        let mut r = EventResponse::consumed();
        if let Some(id) = state
            .snapshot
            .as_deref()
            .and_then(|s| s.document.tabs.get(idx))
            .map(|tab| tab.id.clone())
        {
            r.messages.push(AppMsg::SelectDrawingTab(id));
        }
        return Some(r);
    }

    if (WORKSPACE_SWITCH_BASE..WORKSPACE_SWITCH_BASE + 100).contains(&raw) {
        let idx = (raw - WORKSPACE_SWITCH_BASE) as usize;
        let action = state
            .snapshot
            .as_deref()
            .and_then(|s| s.layout.workspace_switcher.get(idx))
            .map(|choice| UiAction::WorkspaceManager {
                command: WorkspaceCommand::Switch {
                    id: choice.id.clone(),
                },
            });
        return Some(maybe_action_response(action));
    }

    None
}
