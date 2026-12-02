use accesskit::{Action, ActionRequest, HasPopup, Node, NodeId, Rect as AkRect, Role};
use ctk::a11y::{
    Region, TreeBuilder, action_button, ak_rect, labeled_button, set_click_enabled, toggled,
};
use ctk_scene::Rect;
use layer_ui::{ApplicationMenu, CommandId, Localizer, UiAction, UiSnapshot, WorkspaceCommand};

use crate::hit::{HitTarget, WindowCommand, WindowControlButton};
use crate::host::{UiEventOutcome, WorkspaceHost};

use super::{
    ActionCtx, DRAWING_TAB_BASE, DRAWING_TABS_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, EmitCtx,
    HEADER_MENU_BASE, HEADER_NODE_ID, WINDOW_CLOSE_NODE_ID, WINDOW_MAXIMIZE_NODE_ID,
    WINDOW_MINIMIZE_NODE_ID, WORKSPACE_SWITCH_BASE, ZEN_NODE_ID, action_outcome, labeled_tab,
    maybe_action_outcome, rect_from_arr, union_non_empty,
};

pub(super) struct HeaderRegion;

impl<'e, 'a> Region<EmitCtx<'e>, ActionCtx<'a>, UiEventOutcome> for HeaderRegion {
    fn emit(&self, ctx: &EmitCtx<'e>, tree: &mut TreeBuilder) {
        emit_header(ctx, tree);
    }

    fn action(&mut self, ctx: &mut ActionCtx<'a>, req: &ActionRequest) -> Option<UiEventOutcome> {
        apply_action(ctx.host, req, ctx.now_ns)
    }
}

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

fn emit_header(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder) {
    let host = ctx.host;
    let snap = ctx.snap;
    let mut header_children: Vec<NodeId> = Vec::new();

    if let Some(zen_rect) = host.query_target("zen").map(rect_from_arr) {
        let zen_on = snap.is_some_and(|s| s.layout.workspace.zen_mode);
        let mut zen = labeled_button("zen-capy", "Zen Mode", zen_rect);
        zen.set_toggled(toggled(zen_on));
        if tree.push_node(ZEN_NODE_ID, zen) {
            header_children.push(ZEN_NODE_ID);
        }
    }

    for (rect, target) in host.hits().iter() {
        if let HitTarget::HeaderMenuButton { menu } = target {
            let (idx, author_id) = menu_info(*menu);
            let id = NodeId(HEADER_MENU_BASE + idx);
            let mut btn = labeled_button(author_id, menu.localized_label(&ctx.loc).as_ref(), *rect);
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
            let Some(rect) = host
                .hits()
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
            let Some(rect) = host.hits().find_rect(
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

    let maximized = host.window_chrome().maximized;
    let control_labels = host.window_control_labels();
    for (target_name, id, button) in [
        ("window:minimize", WINDOW_MINIMIZE_NODE_ID, WindowControlButton::Minimize),
        ("window:maximize", WINDOW_MAXIMIZE_NODE_ID, WindowControlButton::Maximize),
        ("window:close", WINDOW_CLOSE_NODE_ID, WindowControlButton::Close),
    ] {
        if let Some(rect) = host.query_target(target_name).map(rect_from_arr) {
            let btn = action_button(control_labels.label_for(button, maximized), rect);
            if tree.push_node(id, btn) {
                header_children.push(id);
            }
        }
    }

    if !header_children.is_empty() {
        let header_h = host.header_geometry().map_or(44.0, |g| g.size.height());
        let mut header = Node::new(Role::Toolbar);
        header.set_author_id("title-bar");
        header.set_label("Application header");
        header.set_bounds(AkRect::new(0.0, 0.0, f64::from(ctx.vp[0]), f64::from(header_h)));
        header.set_children(header_children);
        tree.push_child(DRAWING_WORKSPACE_ROOT_NODE_ID, HEADER_NODE_ID, header);
    }
}

fn apply_action(
    host: &mut WorkspaceHost,
    req: &ActionRequest,
    now_ns: u64,
) -> Option<UiEventOutcome> {
    if req.action != Action::Click {
        return None;
    }
    let raw = req.target_node.0;

    if req.target_node == ZEN_NODE_ID {
        return Some(action_outcome(UiAction::Invoke {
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
        if host
            .hits()
            .find_rect(|t| matches!(t, HitTarget::WindowControl { button: b } if *b == button))
            .is_some()
        {
            return Some(UiEventOutcome {
                window_command: Some(window_cmd),
                consumed: true,
                ..UiEventOutcome::default()
            });
        }
        return Some(UiEventOutcome::default());
    }

    if (HEADER_MENU_BASE..HEADER_MENU_BASE + 16).contains(&raw) {
        let mut out = UiEventOutcome::default();
        if let Some(menu) = menu_from_index(raw - HEADER_MENU_BASE)
            && let Some(anchor) = host
                .hits()
                .find_rect(|t| matches!(t, HitTarget::HeaderMenuButton { menu: m } if *m == menu))
        {
            host.open_menu_popup(menu, anchor, now_ns);
            out.consumed = true;
            out.needs_rebuild = true;
            out.popup_changed = true;
            out.a11y_changed = true;
        }
        return Some(out);
    }

    if (DRAWING_TAB_BASE..DRAWING_TAB_BASE + 100).contains(&raw) {
        let idx = (raw - DRAWING_TAB_BASE) as usize;
        let select_drawing_tab = host
            .snapshot()
            .and_then(|s| s.document.tabs.get(idx))
            .map(|tab| tab.id.clone());
        return Some(UiEventOutcome {
            select_drawing_tab,
            consumed: true,
            ..UiEventOutcome::default()
        });
    }

    if (WORKSPACE_SWITCH_BASE..WORKSPACE_SWITCH_BASE + 100).contains(&raw) {
        let idx = (raw - WORKSPACE_SWITCH_BASE) as usize;
        let action = host
            .snapshot()
            .and_then(|s| s.layout.workspace_switcher.get(idx))
            .map(|choice| UiAction::WorkspaceManager {
                command: WorkspaceCommand::Switch {
                    id: choice.id.clone(),
                },
            });
        return Some(maybe_action_outcome(action));
    }

    None
}
