use std::collections::HashSet;

use accesskit::{Action, ActionData, ActionRequest, Node, NodeId, Rect as AkRect, Role};
use ctk::SliderId;
use ctk::a11y::{
    FocusPriority, Region, TreeBuilder, ak_rect, labeled_button, rect_from_ak, set_click_enabled,
    text_run_node,
};
use ctk_scene::Rect;
use layer_ui::{
    CommandId, ContactPhase, CustomizationAction, DrawerAnchor, LayerAction, MessageId,
    NativeCaption, NumericOperation, Panel, ToolSetItem, UiAction, UiSnapshot,
};

use crate::hit::HitTarget;
use crate::host::{UiEventOutcome, WorkspaceHost};
use crate::panel_ctx::{resolve_slider_fill_and_text, resolve_slider_position};
use crate::theme::bounds_to_rect;

use super::{
    ActionCtx, BRUSH_ROW_BASE, BRUSHES_LIST_NODE_ID, COLOR_WHEEL_NODE_ID, COLUMN_DRAWER_BASE,
    COLUMN_ICON_BASE, CURVE_PLOT_BASE, DIVIDER_BASE, EmitCtx, GROUP_GRIP_BASE, HDR_ARC_NODE_ID,
    LAYER_DELETE_NODE_ID, LAYER_NAME_BASE, LAYER_NEW_NODE_ID, LAYER_RENAME_NODE_ID,
    LAYER_RENAME_RUN_NODE_ID, LAYER_ROW_BASE, LAYER_SELECTION_BASE, LAYER_VISIBILITY_BASE,
    LAYERS_LIST_NODE_ID, NAVIGATOR_OVERVIEW_NODE_ID, PANEL_GROUP_BASE, PANEL_TAB_BASE,
    PANEL_TABLIST_OFFSET, SLIDER_BASE, SLIDER_INPUT_BASE, TOOL_DRAWER_NODE_ID, TOOL_GROUP_BASE,
    WORKSPACE_CONTAINER_NODE_ID, action_outcome, labeled_tab, maybe_action_outcome, panel_slug,
    rect_from_arr,
};

pub(super) struct PanelsRegion;

impl<'e, 'a> Region<EmitCtx<'e>, ActionCtx<'a>, UiEventOutcome> for PanelsRegion {
    fn emit(&self, ctx: &EmitCtx<'e>, tree: &mut TreeBuilder) {
        let mut sliders = SliderPool::new(ctx.host);
        emit_workspace_panels(ctx, tree, &mut sliders);
        emit_drawer_panels(ctx, tree, &mut sliders);
        emit_remaining_sliders(ctx, tree, &mut sliders);
    }

    fn action(&mut self, ctx: &mut ActionCtx<'a>, req: &ActionRequest) -> Option<UiEventOutcome> {
        apply_action(ctx.host, req)
    }
}

struct SliderEntry {
    seq: usize,
    hit_rect: Rect,
    track: Rect,
    id: SliderId,
    numeric: layer_ui::NumericControl,
    value: f32,
}

struct SliderPool {
    entries: Vec<SliderEntry>,
    emitted: HashSet<usize>,
}

impl SliderPool {
    fn new(host: &WorkspaceHost) -> Self {
        Self {
            entries: collect_sliders(host),
            emitted: HashSet::new(),
        }
    }
}

fn collect_sliders(host: &WorkspaceHost) -> Vec<SliderEntry> {
    host.hits()
        .iter()
        .filter_map(|(rect, target)| match target {
            HitTarget::Slider {
                id,
                track,
                numeric,
                value,
                ..
            } => Some((rect, track, id, numeric, *value)),
            _ => None,
        })
        .enumerate()
        .map(|(seq, (hit_rect, track, id, numeric, value))| SliderEntry {
            seq,
            hit_rect: *hit_rect,
            track: *track,
            id: id.clone(),
            numeric: numeric.clone(),
            value,
        })
        .collect()
}

fn slider_author_ids(id: &SliderId) -> (String, Option<String>) {
    match id {
        SliderId::ToolSetting(name) => (
            format!("tool-setting-{name}-slider"),
            Some(format!("tool-setting-{name}")),
        ),
        SliderId::LayerOpacity(_) => (
            "layer-opacity-slider".to_owned(),
            Some("layer-opacity".to_owned()),
        ),
        SliderId::ToolbarSize(tile) => (format!("toolbar-size-{tile}-slider"), None),
        SliderId::ToolbarStrength(tile) => (format!("toolbar-strength-{tile}-slider"), None),
        SliderId::LayerProperty { key, .. } => (format!("layer-property-{key}-slider"), None),
        SliderId::ProofNumber(key) => (format!("proof-{key}-slider"), None),
    }
}

fn slider_label(id: &SliderId, snap: Option<&UiSnapshot>) -> String {
    match id {
        SliderId::ToolbarSize(_) => "Brush Size".to_owned(),
        SliderId::ToolbarStrength(_) => "Brush Opacity".to_owned(),
        SliderId::ToolSetting(name) => snap
            .and_then(|s| s.brush.tool_settings.iter().find(|ts| ts.id == *name))
            .map(|ts| ts.label.to_string())
            .unwrap_or_else(|| format!("Tool {name}")),
        SliderId::LayerOpacity(_) => "Opacity".to_owned(),
        SliderId::LayerProperty { key, .. } => format!("Layer {key}"),
        SliderId::ProofNumber(key) => format!("Proof {key}"),
    }
}

fn slider_belongs_to_panel(id: &SliderId, panel: Panel) -> bool {
    match id {
        SliderId::ToolSetting(_) => matches!(
            panel,
            Panel::ToolSettings | Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_)
        ),
        SliderId::LayerOpacity(_) => panel == Panel::Layers,
        SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) => {
            matches!(panel, Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_))
        }
        SliderId::LayerProperty { .. } => panel == Panel::Properties,
        SliderId::ProofNumber(_) => panel == Panel::Proof,
    }
}

fn emit_slider_at(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder, entry: &SliderEntry, parent_id: NodeId) {
    let host = ctx.host;
    let snap = ctx.snap;
    let live_val = host.optimistic_slider(&entry.id).unwrap_or(entry.value);
    let (slider_id_str, input_id_opt) = slider_author_ids(&entry.id);
    let label = slider_label(&entry.id, snap);
    let seq = entry.seq as u64;

    if let Some(input_author_id) = input_id_opt {
        let (_, formatted) = resolve_slider_fill_and_text(&entry.numeric, live_val);
        let readout_w = 68.0_f32.min(entry.hit_rect.width);
        let readout_h = (entry.hit_rect.height * 0.5)
            .max(16.0)
            .min(entry.hit_rect.height);
        let readout_rect = Rect::new(
            entry.hit_rect.max_x() - readout_w,
            entry.hit_rect.y,
            readout_w,
            readout_h,
        );
        let mut input = Node::new(Role::TextInput);
        input.set_author_id(input_author_id);
        input.set_label(format!("Edit {label}"));
        input.set_value(formatted);
        input.set_bounds(ak_rect(readout_rect));
        input.add_action(Action::SetValue);
        input.add_action(Action::Focus);
        tree.push_child(parent_id, NodeId(SLIDER_INPUT_BASE + seq), input);
    }

    let track_h = entry.track.height.max(16.0);
    let track_y = entry.track.y + (entry.track.height - track_h) * 0.5;
    let slider_bounds = if entry.track.is_empty() {
        entry.hit_rect
    } else {
        Rect::new(entry.track.x, track_y, entry.track.width, track_h)
    };
    let mut slider = Node::new(Role::Slider);
    slider.set_author_id(slider_id_str);
    slider.set_label(label);
    slider.set_bounds(ak_rect(slider_bounds));
    slider.set_numeric_value(f64::from(live_val));
    slider.set_min_numeric_value(entry.numeric.min);
    slider.set_max_numeric_value(entry.numeric.max);
    slider.set_numeric_value_step(entry.numeric.step.max(0.01));
    slider.add_action(Action::SetValue);
    slider.add_action(Action::Increment);
    slider.add_action(Action::Decrement);
    slider.add_action(Action::Focus);
    tree.push_child(parent_id, NodeId(SLIDER_BASE + seq), slider);
}

fn emit_remaining_sliders(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder, sliders: &mut SliderPool) {
    for entry in &sliders.entries {
        if sliders.emitted.insert(entry.seq) {
            emit_slider_at(ctx, tree, entry, WORKSPACE_CONTAINER_NODE_ID);
        }
    }
}

fn emit_workspace_panels(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder, sliders: &mut SliderPool) {
    let host = ctx.host;
    let snap = ctx.snap;

    if let Some(resolved) = host.resolved_layout() {
        let mut tab_seq = 0u64;
        for group in &resolved.groups {
            let group_node_id = NodeId(PANEL_GROUP_BASE + u64::from(group.id));
            let tablist_id = NodeId(PANEL_TABLIST_OFFSET + u64::from(group.id));
            let group_rect = Rect::new(
                group.bounds.x,
                group.bounds.y,
                group.bounds.width,
                group.bounds.height,
            );
            let tabbar_ak = AkRect::new(
                f64::from(group.bounds.x),
                f64::from(group.bounds.y),
                f64::from(group.bounds.x + group.bounds.width),
                f64::from(group.bounds.y + 28.0),
            );
            let active_title = group.active.localized_label(&ctx.loc).to_string();

            let mut region = Node::new(Role::Group);
            region.set_author_id(format!("workspace-group-{}", group.id));
            region.set_label(active_title.clone());
            region.set_bounds(ak_rect(group_rect));
            if !tree.push_child(WORKSPACE_CONTAINER_NODE_ID, group_node_id, region) {
                tab_seq += group.panels.len() as u64;
                continue;
            }

            if let Some(grip_r) = host.hits().find_rect(
                |t| matches!(t, HitTarget::GroupGrip { group: g, .. } if *g == group.id),
            ) {
                let grip_id = NodeId(GROUP_GRIP_BASE + u64::from(group.id));
                let mut grip = Node::new(Role::Button);
                grip.set_author_id(format!("group-grip-{}", group.id));
                grip.set_label(ctx.loc.text(MessageId::DOCUMENTS_DELIVERY_MOVE_GROUP).as_ref());
                grip.set_bounds(ak_rect(grip_r));
                grip.add_action(Action::Focus);
                tree.push_child(group_node_id, grip_id, grip);
            }

            let mut tab_ids = Vec::new();
            for panel in &group.panels {
                let tid = NodeId(PANEL_TAB_BASE + tab_seq);
                tab_seq += 1;
                let bounds = host
                    .hits()
                    .find_rect(|t| {
                        matches!(
                            t,
                            HitTarget::PanelTab { group: g, panel: p, .. }
                                if *g == group.id && *p == *panel
                        )
                    })
                    .map(ak_rect)
                    .unwrap_or(tabbar_ak);
                let tab = labeled_tab(
                    format!("panel-tab-{}", panel_slug(*panel)),
                    panel.localized_label(&ctx.loc).as_ref(),
                    bounds,
                );
                if tree.push_node(tid, tab) {
                    tab_ids.push(tid);
                }
            }
            if !tab_ids.is_empty() {
                let mut tablist = Node::new(Role::TabList);
                tablist.set_label(format!("{active_title} Tabs"));
                tablist.set_bounds(tabbar_ak);
                tablist.set_children(tab_ids);
                tree.push_child(group_node_id, tablist_id, tablist);
            }

            if let Some(snap) = snap {
                emit_panel_content(ctx, tree, sliders, snap, group.active, group_rect, group_node_id);
            }
        }

        for divider in &resolved.dividers {
            if divider.fixed {
                continue;
            }
            let did = NodeId(DIVIDER_BASE + u64::from(divider.id));
            let div_rect = host
                .hits()
                .find_rect(|t| matches!(t, HitTarget::Divider { id, .. } if *id == divider.id))
                .unwrap_or_else(|| bounds_to_rect(divider.bounds));
            if div_rect.is_empty() {
                continue;
            }
            let mut node = Node::new(Role::Splitter);
            node.set_author_id(format!("divider-{}", divider.id));
            node.set_bounds(ak_rect(div_rect));
            node.add_action(Action::Focus);
            tree.push_child(WORKSPACE_CONTAINER_NODE_ID, did, node);
        }
    }

    let mut col_icon_seq = 0u64;
    for (rect, target) in host.hits().iter() {
        if let HitTarget::CollapsedColumnIcon { panel, .. } = target {
            let cid = NodeId(COLUMN_ICON_BASE + col_icon_seq);
            col_icon_seq += 1;
            let btn = labeled_button(
                format!("column-icon-{}", panel_slug(*panel)),
                panel.localized_label(&ctx.loc).as_ref(),
                *rect,
            );
            tree.push_child(WORKSPACE_CONTAINER_NODE_ID, cid, btn);
        }
    }
}

fn emit_drawer_panels(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder, sliders: &mut SliderPool) {
    let Some(snap) = ctx.snap else {
        return;
    };
    let drawers = snap
        .customization
        .drawer
        .iter()
        .map(|d| (TOOL_DRAWER_NODE_ID, &d.columns))
        .chain(snap.customization.column_drawers.iter().filter_map(|d| {
            let DrawerAnchor::Column { group, .. } = d.anchor else {
                return None;
            };
            Some((NodeId(COLUMN_DRAWER_BASE + u64::from(group)), &d.columns))
        }));
    for (drawer_id, columns) in drawers {
        let Some(bounds) = tree.node(drawer_id).and_then(Node::bounds) else {
            continue;
        };
        let rect = rect_from_ak(bounds);
        for panel in columns.iter().flatten() {
            emit_panel_content(ctx, tree, sliders, snap, *panel, rect, drawer_id);
        }
    }
}

fn emit_panel_content(
    ctx: &EmitCtx<'_>,
    tree: &mut TreeBuilder,
    sliders: &mut SliderPool,
    snap: &UiSnapshot,
    panel: Panel,
    panel_bounds: Rect,
    parent_id: NodeId,
) {
    for entry in &sliders.entries {
        if !sliders.emitted.contains(&entry.seq)
            && slider_belongs_to_panel(&entry.id, panel)
            && (panel_bounds.is_empty()
                || !panel_bounds.intersect(entry.hit_rect).is_empty()
                || panel == Panel::Layers
                || panel == Panel::ToolSettings)
        {
            sliders.emitted.insert(entry.seq);
            emit_slider_at(ctx, tree, entry, parent_id);
        }
    }

    match panel {
        Panel::Layers => emit_layers_panel(ctx, tree, snap, parent_id),
        Panel::Color => emit_color_panel(ctx, tree, snap, parent_id),
        Panel::Brushes | Panel::Tools => {
            emit_brushes_panel(ctx, tree, snap, panel, panel_bounds, parent_id);
        }
        Panel::Navigator => emit_navigator_panel(ctx, tree, parent_id),
        Panel::Properties => emit_properties_panel(ctx, tree, parent_id),
        _ => {}
    }
}

fn emit_layers_panel(
    ctx: &EmitCtx<'_>,
    tree: &mut TreeBuilder,
    snap: &UiSnapshot,
    parent_id: NodeId,
) {
    let host = ctx.host;
    let mut list = Node::new(Role::List);
    list.set_author_id("layer-list");
    list.set_label(ctx.loc.text(MessageId::WORKSPACE_PANEL_LAYERS).as_ref());
    if let Some(r) = host.query_target("list:layers").map(rect_from_arr) {
        list.set_bounds(ak_rect(r));
    }
    if tree.push_child(parent_id, LAYERS_LIST_NODE_ID, list) {
        for (idx, layer) in snap.document.layers.iter().take(512).enumerate() {
            let rid = NodeId(LAYER_ROW_BASE + idx as u64);
            let mut row = Node::new(Role::ListItem);
            row.set_author_id(format!("layer-row-{}", layer.id));
            row.set_label(
                NativeCaption::LayerRow {
                    title: layer.label.clone(),
                }
                .message(&ctx.loc),
            );
            row.add_action(Action::Click);
            row.add_action(Action::ScrollIntoView);
            row.add_action(Action::Focus);

            let hit_entry = host.hits().iter().find_map(|(r, t)| match t {
                HitTarget::LayerRow { id, row_rect, .. } if *id == layer.id => Some((*r, *row_rect)),
                _ => None,
            });
            if let Some((_, full_row_rect)) = hit_entry {
                row.set_bounds(ak_rect(full_row_rect));
            }
            if !tree.push_child(LAYERS_LIST_NODE_ID, rid, row) {
                continue;
            }

            if let Some((body_hit, _)) = hit_entry {
                if let Some(vis_r) = host.hits().find_rect(|t| {
                    matches!(
                        t,
                        HitTarget::ActionButton {
                            action: UiAction::Layer {
                                action: LayerAction::Visibility { id, .. }
                            }
                        } if *id == layer.id
                    )
                }) {
                    let vis = labeled_button(
                        format!("layer-{}-visibility", layer.id),
                        ctx.loc.text(MessageId::RESOURCES_LAYER_MENU_VISIBILITY).as_ref(),
                        vis_r,
                    );
                    tree.push_child(rid, NodeId(LAYER_VISIBILITY_BASE + idx as u64), vis);
                }

                if let Some(sel_r) = host.hits().find_rect(|t| {
                    matches!(
                        t,
                        HitTarget::ActionButton {
                            action: UiAction::Layer {
                                action: LayerAction::ToggleSelection { id }
                            }
                        } if *id == layer.id
                    )
                }) {
                    let selected_label = ctx.loc.text(MessageId::NATIVE_SEARCH_SELECTED);
                    let mut sel = labeled_button(
                        format!("layer-{}-selection", layer.id),
                        selected_label.as_ref(),
                        sel_r,
                    );
                    if layer.selected {
                        sel.set_state_description(selected_label.as_ref());
                    }
                    tree.push_child(rid, NodeId(LAYER_SELECTION_BASE + idx as u64), sel);
                }

                let name_btn = labeled_button(
                    format!("layer-{}-name", layer.id),
                    layer.label.as_str(),
                    body_hit,
                );
                tree.push_child(rid, NodeId(LAYER_NAME_BASE + idx as u64), name_btn);
            }

            if let Some(editor) = host.inline_rename_editor()
                && editor.layer_id == layer.id
            {
                let text = editor.display_text();
                tree.push_node(
                    LAYER_RENAME_RUN_NODE_ID,
                    text_run_node(text.clone(), editor.box_rect),
                );
                let mut input = Node::new(Role::TextInput);
                input.set_author_id(format!("layer-{}-rename", layer.id));
                input.set_label("Rename layer");
                input.set_value(text);
                input.set_bounds(ak_rect(editor.box_rect));
                input.set_children(vec![LAYER_RENAME_RUN_NODE_ID]);
                input.add_action(Action::Focus);
                input.add_action(Action::SetValue);
                tree.push_child(rid, LAYER_RENAME_NODE_ID, input);
                tree.request_focus(FocusPriority::INLINE_EDIT, LAYER_RENAME_NODE_ID);
            }
        }
    }

    if let Some(new_r) = host.hits().find_rect(|t| {
        matches!(
            t,
            HitTarget::ActionButton {
                action: UiAction::Layer {
                    action: LayerAction::New { group: false, .. }
                }
            } | HitTarget::ActionButton {
                action: UiAction::Invoke {
                    command: CommandId::AddLayer
                }
            }
        )
    }) {
        let btn = labeled_button("layer-new", ctx.loc.text(MessageId::COMMAND_ADD_LAYER).as_ref(), new_r);
        tree.push_child(parent_id, LAYER_NEW_NODE_ID, btn);
    }

    if let Some(del_r) = host.hits().find_rect(|t| {
        matches!(
            t,
            HitTarget::ActionButton {
                action: UiAction::Layer {
                    action: LayerAction::DeleteSelected
                }
            } | HitTarget::ActionButton {
                action: UiAction::Invoke {
                    command: CommandId::DeleteLayer
                }
            }
        )
    }) {
        let btn = labeled_button(
            "layer-delete",
            ctx.loc.text(MessageId::RESOURCES_LAYER_MENU_DELETE_SELECTED_LAYERS).as_ref(),
            del_r,
        );
        tree.push_child(parent_id, LAYER_DELETE_NODE_ID, btn);
    }
}

fn emit_color_panel(
    ctx: &EmitCtx<'_>,
    tree: &mut TreeBuilder,
    snap: &UiSnapshot,
    parent_id: NodeId,
) {
    let host = ctx.host;
    if let Some(wheel_r) = host.query_target("color:wheel").map(rect_from_arr) {
        let mut wheel = Node::new(Role::ColorWell);
        wheel.set_label("Color Wheel");
        wheel.set_bounds(ak_rect(wheel_r));
        wheel.add_action(Action::Focus);
        tree.push_child(parent_id, COLOR_WHEEL_NODE_ID, wheel);
    }
    if let Some(arc_r) = host.query_target("color:hdr-arc").map(rect_from_arr) {
        let ev = snap.brush.colors.hdr_intensity();
        let mut hdr = Node::new(Role::Slider);
        hdr.set_label("HDR Intensity");
        hdr.set_bounds(ak_rect(arc_r));
        hdr.set_numeric_value(f64::from(ev));
        hdr.set_min_numeric_value(-4.0);
        hdr.set_max_numeric_value(4.0);
        hdr.set_numeric_value_step(0.1);
        hdr.add_action(Action::SetValue);
        tree.push_child(parent_id, HDR_ARC_NODE_ID, hdr);
    }
}

fn build_tool_set_button(
    ctx: &EmitCtx<'_>,
    item: &ToolSetItem,
    author_id: String,
    fallback_bounds: Option<Rect>,
) -> Node {
    let mut btn = Node::new(Role::Button);
    btn.set_author_id(author_id);
    btn.set_label(item.label.as_ref());
    if item.selected {
        btn.set_state_description(ctx.loc.text(MessageId::NATIVE_SEARCH_SELECTED).as_ref());
    }
    if let Some(r) = ctx
        .host
        .hits()
        .find_rect(|t| matches!(t, HitTarget::ActionButton { action } if *action == item.action))
        .or(fallback_bounds)
    {
        btn.set_bounds(ak_rect(r));
    }
    set_click_enabled(&mut btn, item.enabled);
    btn
}

fn emit_brushes_panel(
    ctx: &EmitCtx<'_>,
    tree: &mut TreeBuilder,
    snap: &UiSnapshot,
    panel: Panel,
    panel_bounds: Rect,
    parent_id: NodeId,
) {
    let host = ctx.host;
    let tool_set = if panel == Panel::Tools {
        &snap.brush.tool_panels.tools
    } else {
        &snap.brush.tool_set
    };
    let group_fallback = (!panel_bounds.is_empty()).then_some(panel_bounds);
    for (idx, group) in tool_set.groups.iter().take(128).enumerate() {
        let btn = build_tool_set_button(ctx, group, format!("tool-group-{idx}"), group_fallback);
        tree.push_child(parent_id, NodeId(TOOL_GROUP_BASE + idx as u64), btn);
    }
    let mut list = Node::new(Role::List);
    list.set_label(ctx.loc.text(MessageId::WORKSPACE_PANEL_BRUSHES).as_ref());
    if let Some(r) = host.query_target("list:brushes").map(rect_from_arr) {
        list.set_bounds(ak_rect(r));
    }
    if tree.push_child(parent_id, BRUSHES_LIST_NODE_ID, list) {
        for (idx, preset) in tool_set.subtools.iter().take(512).enumerate() {
            let btn = build_tool_set_button(ctx, preset, format!("tool-subtool-{idx}"), None);
            tree.push_child(BRUSHES_LIST_NODE_ID, NodeId(BRUSH_ROW_BASE + idx as u64), btn);
        }
    }
}

fn emit_navigator_panel(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder, parent_id: NodeId) {
    if let Some(nav_r) = ctx.host.query_target("navigator:overview").map(rect_from_arr) {
        let mut nav = Node::new(Role::Canvas);
        nav.set_author_id("navigator-overview");
        nav.set_label(ctx.loc.text(MessageId::NATIVE_COLOR_NAVIGATOR_OVERVIEW).as_ref());
        nav.set_bounds(ak_rect(nav_r));
        nav.add_action(Action::Focus);
        tree.push_child(parent_id, NAVIGATOR_OVERVIEW_NODE_ID, nav);
    }
}

fn emit_properties_panel(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder, parent_id: NodeId) {
    let host = ctx.host;
    let mut curve_seq = 0u64;
    for (rect, target) in host.hits().iter() {
        if let HitTarget::CurvePlot { key, label, .. } = target {
            let cid = NodeId(CURVE_PLOT_BASE + curve_seq);
            curve_seq += 1;
            let mut curve = Node::new(Role::Canvas);
            curve.set_author_id(format!("property-{key}-curve"));
            curve.set_label(label.as_str());
            curve.set_bounds(ak_rect(*rect));
            curve.add_action(Action::Focus);
            tree.push_child(parent_id, cid, curve);
        }
    }
}

fn apply_action(host: &mut WorkspaceHost, req: &ActionRequest) -> Option<UiEventOutcome> {
    let raw = req.target_node.0;

    if req.action == Action::Click {
        if req.target_node == LAYER_NEW_NODE_ID {
            let action = host
                .hits()
                .iter()
                .find_map(|(_, t)| match t {
                    HitTarget::ActionButton {
                        action:
                            a @ (UiAction::Layer {
                                action: LayerAction::New { group: false, .. },
                            }
                            | UiAction::Invoke {
                                command: CommandId::AddLayer,
                            }),
                    } => Some(a.clone()),
                    _ => None,
                })
                .unwrap_or(UiAction::Invoke {
                    command: CommandId::AddLayer,
                });
            return Some(action_outcome(action));
        }

        if req.target_node == LAYER_DELETE_NODE_ID {
            return Some(action_outcome(UiAction::Layer {
                action: LayerAction::DeleteSelected,
            }));
        }

        if (PANEL_TAB_BASE..PANEL_TAB_BASE + 5_000).contains(&raw) {
            let target_seq = (raw - PANEL_TAB_BASE) as usize;
            let action = host.resolved_layout().and_then(|resolved| {
                let mut seq = 0usize;
                for group in &resolved.groups {
                    for panel in &group.panels {
                        if seq == target_seq {
                            return Some(UiAction::SelectPanelTab {
                                group: group.id,
                                panel: *panel,
                            });
                        }
                        seq += 1;
                    }
                }
                None
            });
            return Some(maybe_action_outcome(action));
        }

        if (COLUMN_ICON_BASE..COLUMN_ICON_BASE + 1_000).contains(&raw) {
            let idx = (raw - COLUMN_ICON_BASE) as usize;
            let action = host
                .hits()
                .iter()
                .filter_map(|(_, t)| match t {
                    HitTarget::CollapsedColumnIcon { group, panel, .. } => {
                        Some(UiAction::Customize {
                            action: CustomizationAction::ToggleColumnDrawer {
                                group: *group,
                                panel: *panel,
                            },
                        })
                    }
                    _ => None,
                })
                .nth(idx);
            return Some(maybe_action_outcome(action));
        }

        if (TOOL_GROUP_BASE..TOOL_GROUP_BASE + 512).contains(&raw) {
            let idx = (raw - TOOL_GROUP_BASE) as usize;
            return Some(maybe_action_outcome(
                host.snapshot()
                    .and_then(|s| s.brush.tool_set.groups.get(idx))
                    .filter(|g| g.enabled)
                    .map(|g| g.action.clone()),
            ));
        }

        if (BRUSH_ROW_BASE..BRUSH_ROW_BASE + 1_000).contains(&raw) {
            let idx = (raw - BRUSH_ROW_BASE) as usize;
            return Some(maybe_action_outcome(
                host.snapshot()
                    .and_then(|s| s.brush.tool_set.subtools.get(idx))
                    .filter(|p| p.enabled)
                    .map(|p| p.action.clone()),
            ));
        }

        if (LAYER_NAME_BASE..LAYER_NAME_BASE + 1_900).contains(&raw) {
            let idx = (raw - LAYER_NAME_BASE) as usize;
            return Some(layer_action_outcome(host, idx, |l| LayerAction::Select {
                id: l.id,
                mask: false,
            }));
        }

        if (LAYER_SELECTION_BASE..LAYER_SELECTION_BASE + 1_900).contains(&raw) {
            let idx = (raw - LAYER_SELECTION_BASE) as usize;
            return Some(layer_action_outcome(host, idx, |l| {
                LayerAction::ToggleSelection { id: l.id }
            }));
        }

        if (LAYER_VISIBILITY_BASE..LAYER_VISIBILITY_BASE + 1_900).contains(&raw) {
            let idx = (raw - LAYER_VISIBILITY_BASE) as usize;
            return Some(layer_action_outcome(host, idx, |l| {
                LayerAction::Visibility {
                    id: l.id,
                    value: !l.visible,
                }
            }));
        }
    }

    if (LAYER_ROW_BASE..LAYER_ROW_BASE + 1_900).contains(&raw) {
        let mut out = UiEventOutcome::default();
        let idx = (raw - LAYER_ROW_BASE) as usize;
        if let Some(layer_id) = host
            .snapshot()
            .and_then(|s| s.document.layers.get(idx))
            .map(|l| l.id)
        {
            match req.action {
                Action::Click => {
                    return Some(action_outcome(UiAction::Layer {
                        action: LayerAction::Select {
                            id: layer_id,
                            mask: false,
                        },
                    }));
                }
                Action::ScrollIntoView => {
                    let changed = host.scroll_layer_into_view(layer_id);
                    out.consumed = true;
                    out.needs_rebuild |= changed;
                    out.a11y_changed |= changed;
                }
                _ => {}
            }
        }
        return Some(out);
    }

    if req.target_node == LAYER_RENAME_NODE_ID && req.action == Action::SetValue {
        let mut out = UiEventOutcome::default();
        if let Some(ActionData::Value(val)) = req.data.as_ref() {
            host.set_inline_rename_text(val);
            out.consumed = true;
            out.needs_rebuild = true;
            out.a11y_changed = true;
        }
        return Some(out);
    }

    apply_slider_action(host, req)
}

fn layer_action_outcome(
    host: &WorkspaceHost,
    idx: usize,
    build: impl FnOnce(&layer_ui::LayerState) -> LayerAction,
) -> UiEventOutcome {
    let action = host
        .snapshot()
        .and_then(|s| s.document.layers.get(idx))
        .map(|l| UiAction::Layer { action: build(l) });
    maybe_action_outcome(action)
}

fn apply_slider_action(host: &mut WorkspaceHost, req: &ActionRequest) -> Option<UiEventOutcome> {
    let raw = req.target_node.0;

    if (SLIDER_INPUT_BASE..SLIDER_INPUT_BASE + 1_000).contains(&raw)
        && req.action == Action::SetValue
    {
        let mut out = UiEventOutcome::default();
        let idx = (raw - SLIDER_INPUT_BASE) as usize;
        let slider_info = collect_sliders(host).into_iter().nth(idx);
        if let (Some(entry), Some(ActionData::Value(text))) = (slider_info, req.data.as_ref()) {
            let live = host.optimistic_slider(&entry.id).unwrap_or(entry.value);
            let parsed = entry
                .numeric
                .resolve(
                    f64::from(live),
                    NumericOperation::Expression {
                        text: text.to_string(),
                    },
                )
                .map(|r| r.value as f32)
                .ok()
                .or_else(|| {
                    let trimmed: String = text
                        .chars()
                        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))
                        .collect();
                    trimmed.parse::<f64>().ok().map(|v| {
                        let unscaled = if entry.numeric.scale.abs() > 1e-9 {
                            v / entry.numeric.scale
                        } else {
                            v
                        };
                        (unscaled as f32).clamp(entry.numeric.min as f32, entry.numeric.max as f32)
                    })
                });
            if let Some(next) = parsed {
                apply_slider_a11y_value(host, &entry.id, next, &mut out);
            }
        }
        return Some(out);
    }

    if (SLIDER_BASE..SLIDER_BASE + 1_000).contains(&raw) {
        let mut out = UiEventOutcome::default();
        let idx = (raw - SLIDER_BASE) as usize;
        let slider_info = collect_sliders(host).into_iter().nth(idx);
        if let Some(entry) = slider_info {
            let live = host.optimistic_slider(&entry.id).unwrap_or(entry.value);
            let min = entry.numeric.min as f32;
            let max = entry.numeric.max as f32;
            let next = match req.action {
                Action::SetValue => match req.data.as_ref() {
                    Some(ActionData::NumericValue(v)) => (*v as f32).clamp(min, max),
                    _ => return Some(out),
                },
                Action::Increment => {
                    let frac = ((live - min) / (max - min).max(1e-6) + 0.05).clamp(0.0, 1.0);
                    resolve_slider_position(&entry.numeric, live, frac)
                }
                Action::Decrement => {
                    let frac = ((live - min) / (max - min).max(1e-6) - 0.05).clamp(0.0, 1.0);
                    resolve_slider_position(&entry.numeric, live, frac)
                }
                _ => return Some(out),
            };
            apply_slider_a11y_value(host, &entry.id, next, &mut out);
        }
        return Some(out);
    }

    None
}

fn apply_slider_a11y_value(
    host: &mut WorkspaceHost,
    slider_id: &SliderId,
    value: f32,
    out: &mut UiEventOutcome,
) {
    match slider_id {
        SliderId::LayerOpacity(layer_id) => {
            host.set_slider_value(slider_id, value, ContactPhase::Up, out);
            out.actions.retain(|a| {
                !matches!(
                    a,
                    UiAction::Effect {
                        action: layer_ui::EffectAction::Gesture { .. }
                    }
                )
            });
            out.actions.push(UiAction::SetLayerOpacity {
                id: Some(*layer_id),
                opacity: value,
            });
        }
        SliderId::ToolSetting(name) => {
            host.set_slider_value(slider_id, value, ContactPhase::Up, out);
            out.actions
                .retain(|a| !matches!(a, UiAction::ToolSettingContact { .. }));
            out.actions.push(UiAction::SetToolSetting {
                id: (*name).into(),
                value,
            });
        }
        _ => {
            host.set_slider_value(slider_id, value, ContactPhase::Up, out);
        }
    }
    out.consumed = true;
    out.needs_rebuild = true;
    out.a11y_changed = true;
}
