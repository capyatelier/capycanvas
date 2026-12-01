use std::collections::HashSet;

use accesskit::{
    Action, ActionData, ActionRequest, HasPopup, Node, NodeId, Rect as AkRect, Role, Toggled,
    TreeId, TreeInfo, TreeUpdate,
};
use layer_ui::{
    ApplicationMenu, CloseDecision, CommandId, ContactPhase, LayerAction, Localizer, MessageId,
    Panel, UiAction, UiLanguage,
};
use ctk_scene::Rect;

use ctk::SliderId;

use crate::hit::{HitTarget, WindowCommand, WindowControlButton};
use crate::host::{UiEventOutcome, WorkspaceHost};
use crate::panel_ctx::resolve_slider_position;
use crate::popup::AppPopupKind as PopupKind;

pub const ROOT_NODE_ID: NodeId = NodeId(1);
pub const HEADER_NODE_ID: NodeId = NodeId(2);
pub const ZEN_NODE_ID: NodeId = NodeId(3);
pub const WINDOW_MINIMIZE_NODE_ID: NodeId = NodeId(4);
pub const WINDOW_MAXIMIZE_NODE_ID: NodeId = NodeId(5);
pub const WINDOW_CLOSE_NODE_ID: NodeId = NodeId(6);
pub const HEADER_MENU_BASE: u64 = 100;
pub const PANEL_GROUP_BASE: u64 = 1_000;
pub const PANEL_TABLIST_OFFSET: u64 = 10_000;
pub const PANEL_TAB_BASE: u64 = 20_000;
pub const SLIDER_BASE: u64 = 30_000;
pub const LAYERS_LIST_NODE_ID: NodeId = NodeId(40_000);
pub const LAYER_ROW_BASE: u64 = 40_100;
pub const LAYER_RENAME_RUN_NODE_ID: NodeId = NodeId(49_998);
pub const LAYER_RENAME_NODE_ID: NodeId = NodeId(49_999);
pub const COLOR_WHEEL_NODE_ID: NodeId = NodeId(50_000);
pub const HDR_ARC_NODE_ID: NodeId = NodeId(50_001);
pub const BRUSHES_LIST_NODE_ID: NodeId = NodeId(60_000);
pub const BRUSH_ROW_BASE: u64 = 60_100;
pub const POPUP_MENU_NODE_ID: NodeId = NodeId(70_000);
pub const POPUP_ITEM_BASE: u64 = 70_100;
pub const TOOLTIP_NODE_ID: NodeId = NodeId(79_000);
pub const CLOSE_CONFIRM_DIALOG_NODE_ID: NodeId = NodeId(80_000);
pub const CLOSE_CONFIRM_CANCEL_NODE_ID: NodeId = NodeId(80_001);
pub const CLOSE_CONFIRM_DISCARD_NODE_ID: NodeId = NodeId(80_002);
pub const CLOSE_CONFIRM_SAVE_NODE_ID: NodeId = NodeId(80_003);
pub const WORKSPACE_CLOSE_DIALOG_NODE_ID: NodeId = NodeId(80_100);
pub const WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID: NodeId = NodeId(80_101);
pub const WORKSPACE_CLOSE_DISCARD_NODE_ID: NodeId = NodeId(80_102);
pub const HOST_ALERT_NODE_ID: NodeId = NodeId(80_200);

fn ak_rect(r: Rect) -> AkRect {
    AkRect::new(
        f64::from(r.x),
        f64::from(r.y),
        f64::from(r.max_x()),
        f64::from(r.max_y()),
    )
}

fn rect_from_arr(a: [f32; 4]) -> Rect {
    Rect::new(a[0], a[1], a[2], a[3])
}

fn menu_index(menu: ApplicationMenu) -> u64 {
    match menu {
        ApplicationMenu::File => 0,
        ApplicationMenu::Edit => 1,
        ApplicationMenu::Image => 2,
        ApplicationMenu::Layer => 3,
        ApplicationMenu::Select => 4,
        ApplicationMenu::Filter => 5,
        ApplicationMenu::View => 6,
        ApplicationMenu::Window => 7,
        ApplicationMenu::Primary => 8,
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

fn slider_label(id: &SliderId) -> String {
    match id {
        SliderId::ToolbarSize(_) => "Brush Size".to_owned(),
        SliderId::ToolbarStrength(_) => "Brush Opacity".to_owned(),
        SliderId::ToolSetting(name) => format!("Tool {name}"),
        SliderId::LayerOpacity(_) => "Layer Opacity".to_owned(),
        SliderId::LayerProperty { key, .. } => format!("Layer {key}"),
        SliderId::ProofNumber(key) => format!("Proof {key}"),
    }
}

pub fn build_tree_update(host: &WorkspaceHost) -> TreeUpdate {
    let vp = host.last_viewport();
    let mut nodes: Vec<(NodeId, Node)> = Vec::new();
    let mut seen: HashSet<NodeId> = HashSet::new();
    let mut push_node = |id: NodeId, node: Node| -> bool {
        if seen.insert(id) {
            nodes.push((id, node));
            true
        } else {
            false
        }
    };

    let mut root_children: Vec<NodeId> = Vec::new();
    let mut focus = ROOT_NODE_ID;

    let mut header_children: Vec<NodeId> = Vec::new();
    if let Some(zen_rect) = host.query_target("zen").map(rect_from_arr) {
        let zen_on = host
            .snapshot()
            .is_some_and(|s| s.layout.workspace.zen_mode);
        let mut zen = Node::new(Role::Button);
        zen.set_label("Zen Mode");
        zen.set_bounds(ak_rect(zen_rect));
        zen.set_toggled(if zen_on { Toggled::True } else { Toggled::False });
        zen.add_action(Action::Click);
        zen.add_action(Action::Focus);
        push_node(ZEN_NODE_ID, zen);
        header_children.push(ZEN_NODE_ID);
    }

    let loc = host.snapshot().map(|s| s.settings.localization.clone());
    for (rect, target) in host.hits().iter() {
        if let HitTarget::HeaderMenuButton { menu } = target {
            let id = NodeId(HEADER_MENU_BASE + menu_index(*menu));
            let label = loc
                .as_ref()
                .map(|l| menu.localized_label(l).to_string())
                .unwrap_or_else(|| format!("{menu:?}"));
            let mut btn = Node::new(Role::Button);
            btn.set_label(label);
            btn.set_bounds(ak_rect(*rect));
            btn.set_has_popup(HasPopup::Menu);
            btn.add_action(Action::Click);
            btn.add_action(Action::Focus);
            if push_node(id, btn) {
                header_children.push(id);
            }
        }
    }

    let maximized = host.window_chrome().maximized;
    let control_labels = host.window_control_labels();
    for (target_name, id, button) in [
        (
            "window:minimize",
            WINDOW_MINIMIZE_NODE_ID,
            WindowControlButton::Minimize,
        ),
        (
            "window:maximize",
            WINDOW_MAXIMIZE_NODE_ID,
            WindowControlButton::Maximize,
        ),
        (
            "window:close",
            WINDOW_CLOSE_NODE_ID,
            WindowControlButton::Close,
        ),
    ] {
        if let Some(rect) = host.query_target(target_name).map(rect_from_arr) {
            let mut btn = Node::new(Role::Button);
            btn.set_label(control_labels.label_for(button, maximized));
            btn.set_bounds(ak_rect(rect));
            btn.add_action(Action::Click);
            btn.add_action(Action::Focus);
            if push_node(id, btn) {
                header_children.push(id);
            }
        }
    }

    if !header_children.is_empty() {
        let mut header = Node::new(Role::Toolbar);
        header.set_label("Header");
        header.set_bounds(AkRect::new(0.0, 0.0, f64::from(vp[0]), 44.0));
        header.set_children(header_children);
        push_node(HEADER_NODE_ID, header);
        root_children.push(HEADER_NODE_ID);
    }

    let mut sliders_emitted = 0u64;
    for (rect, target) in host.hits().iter() {
        if let HitTarget::Slider {
            id: slider_id,
            numeric,
            value,
            ..
        } = target
        {
            let node_id = NodeId(SLIDER_BASE + sliders_emitted);
            sliders_emitted += 1;
            let live_val = host.optimistic_slider(slider_id).unwrap_or(*value);
            let mut slider = Node::new(Role::Slider);
            slider.set_label(slider_label(slider_id));
            slider.set_bounds(ak_rect(*rect));
            slider.set_numeric_value(f64::from(live_val));
            slider.set_min_numeric_value(numeric.min);
            slider.set_max_numeric_value(numeric.max);
            slider.set_numeric_value_step(numeric.step.max(0.01));
            slider.add_action(Action::SetValue);
            slider.add_action(Action::Increment);
            slider.add_action(Action::Decrement);
            slider.add_action(Action::Focus);
            push_node(node_id, slider);
            root_children.push(node_id);
        }
    }

    if let Some(resolved) = host.resolved_layout() {
        let mut tab_seq = 0u64;
        for group in &resolved.groups {
            let group_node_id = NodeId(PANEL_GROUP_BASE + u64::from(group.id));
            let tablist_id = NodeId(PANEL_TABLIST_OFFSET + u64::from(group.id));
            let panel_title = |panel: Panel| {
                loc.as_ref()
                    .map(|l| panel.localized_label(l).to_string())
                    .unwrap_or_else(|| format!("{panel:?}"))
            };
            let active_title = panel_title(group.active);
            let mut tab_ids = Vec::new();
            for panel in &group.panels {
                let tid = NodeId(PANEL_TAB_BASE + tab_seq);
                tab_seq += 1;
                let mut tab = Node::new(Role::Tab);
                tab.set_label(panel_title(*panel));
                tab.set_selected(*panel == group.active);
                tab.add_action(Action::Click);
                tab.add_action(Action::Focus);
                if let Some(r) = host.hits().find_rect(|t| {
                    matches!(t, HitTarget::PanelTab { group: g, panel: p, .. } if *g == group.id && *p == *panel)
                }) {
                    tab.set_bounds(ak_rect(r));
                } else {
                    tab.set_bounds(AkRect::new(
                        f64::from(group.bounds.x),
                        f64::from(group.bounds.y),
                        f64::from(group.bounds.x + group.bounds.width),
                        f64::from(group.bounds.y + 28.0),
                    ));
                }
                push_node(tid, tab);
                tab_ids.push(tid);
            }
            let mut region_children = Vec::new();
            if !tab_ids.is_empty() {
                let mut tablist = Node::new(Role::TabList);
                tablist.set_label(format!("{active_title} Tabs"));
                tablist.set_children(tab_ids);
                push_node(tablist_id, tablist);
                region_children.push(tablist_id);
            }

            if group.active == Panel::Layers {
                if let Some(snap) = host.snapshot() {
                    let mut row_ids = Vec::new();
                    for (idx, layer) in snap.document.layers.iter().take(48).enumerate() {
                        let rid = NodeId(LAYER_ROW_BASE + idx as u64);
                        let mut row = Node::new(Role::ListItem);
                        row.set_label(layer.label.as_str());
                        row.set_selected(layer.selected || layer.editing);
                        row.add_action(Action::Click);
                        row.add_action(Action::Focus);
                        if let Some(r) = host.hits().find_rect(
                            |t| matches!(t, HitTarget::LayerRow { id, .. } if *id == layer.id),
                        ) {
                            row.set_bounds(ak_rect(r));
                        }
                        if let Some(editor) = host.inline_rename_editor() {
                            if editor.layer_id == layer.id {
                                let text = editor.display_text();
                                let lengths: Vec<u8> =
                                    text.chars().map(|c| c.len_utf8() as u8).collect();
                                let mut run = Node::new(Role::TextRun);
                                run.set_value(text.clone());
                                run.set_character_lengths(lengths);
                                run.set_bounds(ak_rect(editor.box_rect));
                                push_node(LAYER_RENAME_RUN_NODE_ID, run);

                                let mut input = Node::new(Role::TextInput);
                                input.set_label("Rename layer");
                                input.set_value(text);
                                input.set_bounds(ak_rect(editor.box_rect));
                                input.set_children(vec![LAYER_RENAME_RUN_NODE_ID]);
                                input.add_action(Action::Focus);
                                input.add_action(Action::SetValue);
                                push_node(LAYER_RENAME_NODE_ID, input);
                                row.push_child(LAYER_RENAME_NODE_ID);
                                focus = LAYER_RENAME_NODE_ID;
                            }
                        }
                        push_node(rid, row);
                        row_ids.push(rid);
                    }
                    let mut list = Node::new(Role::List);
                    list.set_label("Layers");
                    if let Some(r) = host.query_target("list:layers").map(rect_from_arr) {
                        list.set_bounds(ak_rect(r));
                    }
                    list.set_children(row_ids);
                    push_node(LAYERS_LIST_NODE_ID, list);
                    region_children.push(LAYERS_LIST_NODE_ID);
                }
            } else if group.active == Panel::Color {
                if let Some(wheel_r) = host.query_target("color:wheel").map(rect_from_arr) {
                    let mut wheel = Node::new(Role::ColorWell);
                    wheel.set_label("Color Wheel");
                    wheel.set_bounds(ak_rect(wheel_r));
                    wheel.add_action(Action::Focus);
                    push_node(COLOR_WHEEL_NODE_ID, wheel);
                    region_children.push(COLOR_WHEEL_NODE_ID);
                }
                if let Some(arc_r) = host.query_target("color:hdr-arc").map(rect_from_arr) {
                    let ev = host
                        .snapshot()
                        .map_or(0.0, |s| s.brush.colors.hdr_intensity());
                    let mut hdr = Node::new(Role::Slider);
                    hdr.set_label("HDR Intensity");
                    hdr.set_bounds(ak_rect(arc_r));
                    hdr.set_numeric_value(f64::from(ev));
                    hdr.set_min_numeric_value(-4.0);
                    hdr.set_max_numeric_value(4.0);
                    hdr.set_numeric_value_step(0.1);
                    hdr.add_action(Action::SetValue);
                    push_node(HDR_ARC_NODE_ID, hdr);
                    region_children.push(HDR_ARC_NODE_ID);
                }
            } else if group.active == Panel::Brushes {
                if let Some(snap) = host.snapshot() {
                    let mut brush_ids = Vec::new();
                    for (idx, preset) in snap.brush.tool_set.subtools.iter().take(32).enumerate() {
                        let bid = NodeId(BRUSH_ROW_BASE + idx as u64);
                        let mut item = Node::new(Role::ListItem);
                        item.set_label(preset.label.as_ref());
                        item.set_selected(preset.selected);
                        item.add_action(Action::Click);
                        push_node(bid, item);
                        brush_ids.push(bid);
                    }
                    let mut list = Node::new(Role::List);
                    list.set_label("Brushes");
                    if let Some(r) = host.query_target("list:brushes").map(rect_from_arr) {
                        list.set_bounds(ak_rect(r));
                    }
                    list.set_children(brush_ids);
                    push_node(BRUSHES_LIST_NODE_ID, list);
                    region_children.push(BRUSHES_LIST_NODE_ID);
                }
            }

            let mut region = Node::new(Role::Region);
            region.set_label(active_title);
            region.set_bounds(AkRect::new(
                f64::from(group.bounds.x),
                f64::from(group.bounds.y),
                f64::from(group.bounds.x + group.bounds.width),
                f64::from(group.bounds.y + group.bounds.height),
            ));
            region.set_children(region_children);
            push_node(group_node_id, region);
            root_children.push(group_node_id);
        }
    }

    if let Some(popup) = host.active_menu_popup() {
        let mut item_ids = Vec::new();
        for item in &popup.items {
            let iid = NodeId(POPUP_ITEM_BASE + item.index as u64);
            let mut node = Node::new(Role::MenuItem);
            node.set_label(item.label.as_str());
            node.set_bounds(ak_rect(item.rect));
            if !item.enabled {
                node.set_disabled();
            }
            if let Some(sel) = item.selected {
                node.set_toggled(if sel { Toggled::True } else { Toggled::False });
            }
            if item.enabled {
                node.add_action(Action::Click);
                node.add_action(Action::Focus);
            }
            push_node(iid, node);
            item_ids.push(iid);
        }
        let title = match &popup.kind {
            PopupKind::Menu { title, .. } => title.as_str(),
            PopupKind::Tooltip { .. } => "Menu",
        };
        let mut menu = Node::new(Role::Menu);
        menu.set_label(title);
        menu.set_bounds(AkRect::new(
            f64::from(popup.anchor_rect.x),
            f64::from(popup.anchor_rect.max_y()),
            f64::from(popup.anchor_rect.x + popup.logical_size[0] as f32),
            f64::from(popup.anchor_rect.max_y() + popup.logical_size[1] as f32),
        ));
        menu.set_expanded(true);
        menu.set_children(item_ids);
        push_node(POPUP_MENU_NODE_ID, menu);
        root_children.push(POPUP_MENU_NODE_ID);
        focus = POPUP_MENU_NODE_ID;
    }

    if let Some(tip) = host.active_tooltip_popup() {
        if let PopupKind::Tooltip { text } = &tip.kind {
            let mut tooltip = Node::new(Role::Tooltip);
            tooltip.set_label(text.as_str());
            tooltip.set_bounds(AkRect::new(
                f64::from(tip.anchor_rect.x),
                f64::from(tip.anchor_rect.max_y()),
                f64::from(tip.anchor_rect.x + tip.logical_size[0] as f32),
                f64::from(tip.anchor_rect.max_y() + tip.logical_size[1] as f32),
            ));
            push_node(TOOLTIP_NODE_ID, tooltip);
            root_children.push(TOOLTIP_NODE_ID);
        }
    }

    if let Some(snap) = host.snapshot() {
        if let Some(message) = snap
            .host
            .host_error
            .as_deref()
            .or_else(|| snap.host.notice.as_ref().map(|n| n.text.as_str()))
        {
            let mut alert = Node::new(if snap.host.host_error.is_some() {
                Role::Alert
            } else {
                Role::Status
            });
            alert.set_label(message);
            push_node(HOST_ALERT_NODE_ID, alert);
            root_children.push(HOST_ALERT_NODE_ID);
        }
    }

    if let Some((_, heading)) = host.pending_close_confirm() {
        let loc_arc = loc
            .clone()
            .unwrap_or_else(|| Localizer::shared(UiLanguage::English));
        let spec = layer_ui::new_document_spec(&loc_arc);
        let save_label = loc_arc.text(MessageId::COMMON_SAVE);
        let mut dialog_children = Vec::new();
        for (target_name, node_id, label) in [
            ("close-confirm:cancel", CLOSE_CONFIRM_CANCEL_NODE_ID, spec.cancel.as_ref()),
            ("close-confirm:discard", CLOSE_CONFIRM_DISCARD_NODE_ID, spec.discard.as_ref()),
            ("close-confirm:save", CLOSE_CONFIRM_SAVE_NODE_ID, save_label.as_ref()),
        ] {
            if let Some(arr) = host.query_target(target_name) {
                let mut btn = Node::new(Role::Button);
                btn.set_label(label);
                btn.set_bounds(ak_rect(rect_from_arr(arr)));
                btn.add_action(Action::Click);
                btn.add_action(Action::Focus);
                if push_node(node_id, btn) {
                    dialog_children.push(node_id);
                }
            }
        }
        if !dialog_children.is_empty() {
            let mut dialog = Node::new(Role::AlertDialog);
            dialog.set_label(heading);
            dialog.set_description(spec.unsaved_description.as_ref());
            dialog.set_bounds(AkRect::new(0.0, 0.0, f64::from(vp[0]), f64::from(vp[1])));
            dialog.set_children(dialog_children);
            push_node(CLOSE_CONFIRM_DIALOG_NODE_ID, dialog);
            root_children.push(CLOSE_CONFIRM_DIALOG_NODE_ID);
            focus = CLOSE_CONFIRM_SAVE_NODE_ID;
        }
    }

    if host.workspace_close_recovery_open() {
        let loc_arc = loc
            .clone()
            .unwrap_or_else(|| Localizer::shared(UiLanguage::English));
        let copy = layer_ui::bootstrap_view(&loc_arc);
        let mut dialog_children = Vec::new();
        for (target_name, node_id, label) in [
            (
                "workspace-close:keep-open",
                WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID,
                copy.common.keep_open.as_ref(),
            ),
            (
                "workspace-close:discard",
                WORKSPACE_CLOSE_DISCARD_NODE_ID,
                copy.recovery.close_without_saving.as_ref(),
            ),
        ] {
            if let Some(arr) = host.query_target(target_name) {
                let mut btn = Node::new(Role::Button);
                btn.set_label(label);
                btn.set_bounds(ak_rect(rect_from_arr(arr)));
                btn.add_action(Action::Click);
                btn.add_action(Action::Focus);
                if push_node(node_id, btn) {
                    dialog_children.push(node_id);
                }
            }
        }
        if !dialog_children.is_empty() {
            let mut dialog = Node::new(Role::AlertDialog);
            dialog.set_label(copy.recovery.workspace_not_saved.as_ref());
            dialog.set_description(copy.recovery.close_save_failed.as_ref());
            dialog.set_bounds(AkRect::new(0.0, 0.0, f64::from(vp[0]), f64::from(vp[1])));
            dialog.set_children(dialog_children);
            push_node(WORKSPACE_CLOSE_DIALOG_NODE_ID, dialog);
            root_children.push(WORKSPACE_CLOSE_DIALOG_NODE_ID);
            focus = WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID;
        }
    }

    let mut root = Node::new(Role::Window);
    root.set_label("Capy Canvas");
    root.set_bounds(AkRect::new(0.0, 0.0, f64::from(vp[0]), f64::from(vp[1])));
    root.set_children(root_children);
    push_node(ROOT_NODE_ID, root);

    let mut tree = TreeInfo::new(ROOT_NODE_ID);
    tree.toolkit_name = Some("Capy Canvas".to_owned());
    tree.toolkit_version = Some(env!("CARGO_PKG_VERSION").to_owned());

    TreeUpdate {
        nodes,
        tree: Some(tree),
        tree_id: TreeId::ROOT,
        focus,
    }
}

pub fn apply_accessibility_action(
    host: &mut WorkspaceHost,
    req: ActionRequest,
    now_ns: u64,
) -> UiEventOutcome {
    let mut out = UiEventOutcome::default();
    let raw = req.target_node.0;

    if req.target_node == ZEN_NODE_ID && req.action == Action::Click {
        out.actions.push(UiAction::Invoke {
            command: CommandId::ZenMode,
        });
        out.consumed = true;
        out.needs_rebuild = true;
        return out;
    }

    if req.action == Action::Click {
        if let Some((req_id, _)) = host.pending_close_confirm() {
            let decision = match req.target_node {
                CLOSE_CONFIRM_CANCEL_NODE_ID => Some(CloseDecision::Cancel),
                CLOSE_CONFIRM_DISCARD_NODE_ID => Some(CloseDecision::Discard),
                CLOSE_CONFIRM_SAVE_NODE_ID => Some(CloseDecision::Save),
                _ => None,
            };
            if let Some(decision) = decision {
                out.close_confirm_response = Some((req_id, decision));
                out.consumed = true;
                out.needs_rebuild = true;
                out.a11y_changed = true;
                return out;
            }
        }
        if host.workspace_close_recovery_open() {
            let discard = match req.target_node {
                WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID => Some(false),
                WORKSPACE_CLOSE_DISCARD_NODE_ID => Some(true),
                _ => None,
            };
            if let Some(discard) = discard {
                out.workspace_close_recovery = Some(discard);
                out.consumed = true;
                out.needs_rebuild = true;
                out.a11y_changed = true;
                return out;
            }
        }
        let cmd = match req.target_node {
            WINDOW_MINIMIZE_NODE_ID => Some(WindowCommand::Minimize),
            WINDOW_MAXIMIZE_NODE_ID => Some(WindowCommand::ToggleMaximize),
            WINDOW_CLOSE_NODE_ID => Some(WindowCommand::Close),
            _ => None,
        };
        if let Some(window_cmd) = cmd {
            let button = match window_cmd {
                WindowCommand::Minimize => WindowControlButton::Minimize,
                WindowCommand::ToggleMaximize => WindowControlButton::Maximize,
                WindowCommand::Close => WindowControlButton::Close,
                _ => unreachable!(),
            };
            if host
                .hits()
                .find_rect(|t| matches!(t, HitTarget::WindowControl { button: b } if *b == button))
                .is_some()
            {
                out.window_command = Some(window_cmd);
                out.consumed = true;
                return out;
            }
        }
    }

    if (HEADER_MENU_BASE..HEADER_MENU_BASE + 16).contains(&raw) && req.action == Action::Click {
        if let Some(menu) = menu_from_index(raw - HEADER_MENU_BASE) {
            if let Some(anchor) = host.hits().find_rect(
                |t| matches!(t, HitTarget::HeaderMenuButton { menu: m } if *m == menu),
            ) {
                host.open_menu_popup(menu, anchor, now_ns);
                out.consumed = true;
                out.needs_rebuild = true;
                out.popup_changed = true;
            }
        }
        return out;
    }

    if (POPUP_ITEM_BASE..POPUP_ITEM_BASE + 512).contains(&raw) && req.action == Action::Click {
        let idx = (raw - POPUP_ITEM_BASE) as usize;
        return host.activate_popup_item(idx);
    }

    if (LAYER_ROW_BASE..LAYER_ROW_BASE + 1000).contains(&raw) && req.action == Action::Click {
        let idx = (raw - LAYER_ROW_BASE) as usize;
        if let Some(layer_id) = host
            .snapshot()
            .and_then(|s| s.document.layers.get(idx))
            .map(|l| l.id)
        {
            out.actions.push(UiAction::Layer {
                action: LayerAction::Select {
                    id: layer_id,
                    mask: false,
                },
            });
            out.consumed = true;
            out.needs_rebuild = true;
        }
        return out;
    }

    if req.target_node == LAYER_RENAME_NODE_ID && req.action == Action::SetValue {
        if let Some(ActionData::Value(val)) = req.data {
            host.set_inline_rename_text(&val);
            out.consumed = true;
            out.needs_rebuild = true;
        }
        return out;
    }

    if (SLIDER_BASE..SLIDER_BASE + 1000).contains(&raw) {
        let idx = (raw - SLIDER_BASE) as usize;
        let slider_info = host
            .hits()
            .iter()
            .filter_map(|(_, t)| match t {
                HitTarget::Slider {
                    id, numeric, value, ..
                } => Some((id.clone(), numeric.clone(), *value)),
                _ => None,
            })
            .nth(idx);
        if let Some((slider_id, numeric, current)) = slider_info {
            let live = host.optimistic_slider(&slider_id).unwrap_or(current);
            let min = numeric.min as f32;
            let max = numeric.max as f32;
            let next = match req.action {
                Action::SetValue => match req.data {
                    Some(ActionData::NumericValue(v)) => (v as f32).clamp(min, max),
                    _ => return out,
                },
                Action::Increment => {
                    let frac = ((live - min) / (max - min).max(1e-6) + 0.05).clamp(0.0, 1.0);
                    resolve_slider_position(&numeric, live, frac)
                }
                Action::Decrement => {
                    let frac = ((live - min) / (max - min).max(1e-6) - 0.05).clamp(0.0, 1.0);
                    resolve_slider_position(&numeric, live, frac)
                }
                _ => return out,
            };
            host.set_slider_value(&slider_id, next, ContactPhase::Up, &mut out);
            out.consumed = true;
            out.needs_rebuild = true;
        }
    }

    out
}
