use accesskit::{Action, ActionData, ActionRequest, NodeId};
use ctk::Update;
use ctk::a11y::{FocusPriority, TreeBuilder, index_in_range, parse_scaled_number, resolve_slider_action};
use layer_ui::{
    CommandId, ContactPhase, CustomizationAction, DrawerAnchor, LayerAction, NumericOperation, Panel,
    UiAction, UiSnapshot,
};
use layer_ui_kit::CAPY_METRICS;

use crate::SliderId;
use crate::drawers::resolve_drawer_placement;
use crate::hit::{ComponentKey, DrawerId, TargetQuery};
use crate::host::{CapyCtx, CapyEventCtx, HostState};
use crate::panel_ctx::resolve_slider_position;
use crate::panels::brushes::tool_set_list;
use crate::panels::{AppIntent, PanelPart};
use crate::targets::find_blend_button;
use crate::workspace::WorkspacePart;

use super::{
    BRUSH_ROW_BASE, BRUSHES_LIST_NODE_ID, COLUMN_DRAWER_BASE, LAYER_BLEND_NODE_ID, LAYER_DELETE_NODE_ID,
    LAYER_NAME_BASE, LAYER_NEW_NODE_ID, LAYER_RENAME_NODE_ID, LAYER_RENAME_RUN_NODE_ID, LAYER_ROW_BASE,
    LAYER_SELECTION_BASE, LAYER_VISIBILITY_BASE, PANEL_GROUP_BASE, TOOL_DRAWER_NODE_ID, TOOL_GROUP_BASE,
    action_update, column_icon_node_id, maybe_action_update, panel_tab_node_id, slider_input_node_id,
    slider_node_id, toolbar_tile_node_id,
};

pub(crate) fn emit_group(id: u32, ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let s = ctx.state();
    let Some(g) = s.resolved.as_ref().and_then(|r| r.groups.iter().find(|g| g.id == id)) else { return };
    let gid = NodeId(PANEL_GROUP_BASE + u64::from(g.id));
    if !tree.contains(gid) { return; }
    if let Some(snap) = s.snapshot.as_deref() {
        tree.emit_keyed(ComponentKey::Panel(g.active), |t| emit_panel_content(ctx, t, snap, g.active, gid));
    }
}

pub(crate) fn action_group(
    id: u32, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest,
) -> Option<Update<AppIntent>> {
    if req.action != Action::Click { return None; }
    let g = ctx.state().resolved.as_ref()?.groups.iter().find(|g| g.id == id)?;
    let panel = g.panels.iter().copied().find(|&p| panel_tab_node_id(g.id, p) == req.target_node)?;
    Some(action_update(UiAction::SelectPanelTab { group: g.id, panel }))
}

pub(crate) fn action_collapsed_column(
    col_id: u32, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest,
) -> Option<Update<AppIntent>> {
    if req.action != Action::Click { return None; }
    let s = ctx.state();
    let (group, panel) = s.hits.iter().find_map(|(_, h)| match s.parts.resolve_workspace(*h) {
        Some(WorkspacePart::CollapsedColumnIcon { column, group, panel })
            if column == col_id && column_icon_node_id(column, group, panel) == req.target_node =>
        {
            Some((group, panel))
        }
        _ => None,
    })?;
    let action = CustomizationAction::ToggleColumnDrawer { group, panel };
    Some(action_update(UiAction::Customize { action }))
}

pub(crate) fn emit_drawer(id: DrawerId, ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let s = ctx.state();
    let Some(snap) = s.snapshot.as_deref() else { return };
    let found = snap.customization.drawer.as_ref()
        .filter(|d| DrawerId::from_anchor(d.anchor) == id)
        .map(|d| (d, TOOL_DRAWER_NODE_ID))
        .or_else(|| {
            snap.customization.column_drawers.iter().find_map(|d| match d.anchor {
                DrawerAnchor::Column { group, .. } if DrawerId::from_anchor(d.anchor) == id => {
                    Some((d, NodeId(COLUMN_DRAWER_BASE + u64::from(group))))
                }
                _ => None,
            })
        });
    let Some((drawer, did)) = found else { return };
    let placed =
        resolve_drawer_placement(drawer, &snap.layout.workspace.layout, s.last_viewport, &CAPY_METRICS);
    if placed.is_none() || !tree.contains(did) { return; }
    for &panel in drawer.columns.iter().flatten() {
        tree.emit_keyed(ComponentKey::Panel(panel), |t| emit_panel_content(ctx, t, snap, panel, did));
    }
}

fn emit_panel_content(
    ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>, snap: &UiSnapshot,
    panel: Panel, parent: NodeId,
) {
    tree.emit_deferred(&ComponentKey::Panel(panel));
    match panel {
        Panel::Brushes | Panel::Tools => {
            let list = tool_set_list(ctx.loc(), ctx.state().target_rect(TargetQuery::BrushesList));
            tree.push_child(parent, BRUSHES_LIST_NODE_ID, list);
        }
        Panel::Layers => {
            if let Some((lid, editor)) = ctx.state().panels.inline_rename_editor()
                && let Some(idx) = snap.document.layers.iter().take(512).position(|l| l.id == lid)
            {
                let aid = format!("layer-{lid}-rename");
                let (input, run) = editor.accessibility(aid, "Rename layer", LAYER_RENAME_RUN_NODE_ID);
                tree.push_node(LAYER_RENAME_RUN_NODE_ID, run);
                tree.push_child(NodeId(LAYER_ROW_BASE + idx as u64), LAYER_RENAME_NODE_ID, input);
                tree.request_focus(FocusPriority::INLINE_EDIT, LAYER_RENAME_NODE_ID);
            }
        }
        _ => {}
    }
}

pub(crate) fn action_panel(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    let t = req.target_node;
    if req.action == Action::Click {
        if t == LAYER_BLEND_NODE_ID {
            let (layer_id, mount, anchor) = find_blend_button(ctx.state())?;
            return Some(Update::intent(AppIntent::OpenLayerBlendMenu {
                layer_id, anchor, opener: Some((mount, Some(LAYER_BLEND_NODE_ID))),
            }).with_focus(LAYER_BLEND_NODE_ID));
        }
        if t == LAYER_NEW_NODE_ID {
            let s = ctx.state();
            let act = s.hits.iter().find_map(|(_, h)| match s.parts.resolve_panel(*h) {
                Some((_, PanelPart::Action(
                    a @ (UiAction::Layer { action: LayerAction::New { group: false, .. } }
                    | UiAction::Invoke { command: CommandId::AddLayer }),
                ))) => Some(a),
                _ => None,
            }).unwrap_or(UiAction::Invoke { command: CommandId::AddLayer });
            return Some(action_update(act));
        }
        if t == LAYER_DELETE_NODE_ID {
            return Some(action_update(UiAction::Layer { action: LayerAction::DeleteSelected }));
        }
        if let Some(i) = index_in_range(t, TOOL_GROUP_BASE, 512) {
            let act = ctx.state().snapshot.as_deref()
                .and_then(|s| s.brush.tool_set.groups.get(i))
                .filter(|g| g.enabled).map(|g| g.action.clone());
            return Some(maybe_action_update(act));
        }
        if let Some(i) = index_in_range(t, BRUSH_ROW_BASE, 1_000) {
            let act = ctx.state().snapshot.as_deref()
                .and_then(|s| s.brush.tool_set.subtools.get(i))
                .filter(|p| p.enabled).map(|p| p.action.clone());
            return Some(maybe_action_update(act));
        }
        if let Some(i) = index_in_range(t, LAYER_NAME_BASE, 1_900) {
            return Some(layer_action(ctx.state(), i, |l| LayerAction::Select { id: l.id, mask: false }));
        }
        if let Some(i) = index_in_range(t, LAYER_SELECTION_BASE, 1_900) {
            return Some(layer_action(ctx.state(), i, |l| LayerAction::ToggleSelection { id: l.id }));
        }
        if let Some(i) = index_in_range(t, LAYER_VISIBILITY_BASE, 1_900) {
            return Some(layer_action(ctx.state(), i, |l| {
                LayerAction::Visibility { id: l.id, value: !l.visible }
            }));
        }
    }
    if let Some(i) = index_in_range(t, LAYER_ROW_BASE, 1_900) {
        let lid = ctx.state().snapshot.as_deref().and_then(|s| s.document.layers.get(i)).map(|l| l.id);
        if let Some(id) = lid {
            match req.action {
                Action::Click => {
                    return Some(action_update(UiAction::Layer {
                        action: LayerAction::Select { id, mask: false },
                    }));
                }
                Action::ScrollIntoView => {
                    let _ = ctx.state_mut().scroll_layer_into_view(id);
                    return Some(Update::consumed());
                }
                _ => {}
            }
        }
        return Some(Update::ignored());
    }
    if t == LAYER_RENAME_NODE_ID && req.action == Action::SetValue {
        if let Some(ActionData::Value(v)) = req.data.as_ref() {
            ctx.state_mut().set_inline_rename_text(v);
            return Some(Update::consumed());
        }
        return Some(Update::ignored());
    }
    apply_slider_action(ctx.state_mut(), req).or_else(|| action_toolbar_tile(ctx, req))
}

fn action_toolbar_tile(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.action != Action::Click { return None; }
    let s = ctx.state();
    let (panel, tile) = s.hits.iter().find_map(|(_, h)| match s.parts.resolve_panel(*h) {
        Some((p, PanelPart::ToolbarTile { tile_id, .. }))
            if toolbar_tile_node_id(p, tile_id) == req.target_node => Some((p, tile_id)),
        _ => None,
    })?;
    Some(action_update(UiAction::ActivateTile { panel, tile }))
}

fn layer_action(
    s: &HostState, idx: usize, f: impl FnOnce(&layer_ui::LayerState) -> LayerAction,
) -> Update<AppIntent> {
    let act = s.snapshot.as_deref().and_then(|sn| sn.document.layers.get(idx))
        .map(|l| UiAction::Layer { action: f(l) });
    maybe_action_update(act)
}

fn slider_hit(
    s: &HostState, matches: impl Fn(Panel, &SliderId) -> bool,
) -> Option<(SliderId, layer_ui::NumericControl, f32)> {
    s.hits.iter().find_map(|(_, h)| match s.parts.resolve_panel(*h) {
        Some((p, PanelPart::Slider { id, numeric, value, .. })) if matches(p, &id) => {
            Some((id, numeric, value))
        }
        _ => None,
    })
}

fn apply_slider_action(s: &mut HostState, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.action == Action::SetValue
        && let Some((id, num, val)) = slider_hit(s, |p, id| slider_input_node_id(p, id) == req.target_node)
    {
        if let Some(ActionData::Value(text)) = req.data.as_ref() {
            let live = s.panels.optimistic_slider(&id).unwrap_or(val);
            let expr = NumericOperation::Expression { text: text.to_string() };
            let parsed = num.resolve(f64::from(live), expr).map(|r| r.value as f32).ok()
                .or_else(|| parse_scaled_number(text, num.scale, num.min as f32, num.max as f32));
            if let Some(next) = parsed { return Some(apply_slider_a11y_value(s, &id, next)); }
        }
        return Some(Update::ignored());
    }
    let (id, num, val) = slider_hit(s, |p, id| slider_node_id(p, id) == req.target_node)?;
    let live = s.panels.optimistic_slider(&id).unwrap_or(val);
    let next = resolve_slider_action(
        req, live, num.min as f32, num.max as f32, |f| resolve_slider_position(&num, live, f),
    );
    match next {
        Some(v) => Some(apply_slider_a11y_value(s, &id, v)),
        None => Some(Update::ignored()),
    }
}

fn apply_slider_a11y_value(s: &mut HostState, slider_id: &SliderId, value: f32) -> Update<AppIntent> {
    let seq = Some(s.next_action_seq());
    let mut upd = s.panels.set_slider_value(slider_id, value, ContactPhase::Up, seq);
    match slider_id {
        SliderId::LayerOpacity(id) => {
            upd.retain_intents(|m| !matches!(
                m, AppIntent::Ui(UiAction::Effect { action: layer_ui::EffectAction::Gesture { .. } })
            ));
            upd.push_intent(AppIntent::Ui(UiAction::SetLayerOpacity { id: Some(*id), opacity: value }));
        }
        SliderId::ToolSetting(name) => {
            upd.retain_intents(|m| !matches!(m, AppIntent::Ui(UiAction::ToolSettingContact { .. })));
            upd.push_intent(AppIntent::Ui(UiAction::SetToolSetting { id: (*name).into(), value }));
        }
        _ => {}
    }
    upd.consumed = true;
    upd
}
