use accesskit::{Action, ActionData, ActionRequest, NodeId};
use ctk::Update;
use ctk::a11y::{
    FocusPriority, TreeBuilder, index_in_range, parse_scaled_number, resolve_slider_action,
};
use layer_ui::{
    CommandId, ContactPhase, CustomizationAction, DrawerAnchor, LayerAction, NumericOperation,
    Panel, UiAction, UiSnapshot,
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
    BRUSH_ROW_BASE, BRUSHES_LIST_NODE_ID, COLUMN_DRAWER_BASE, LAYER_BLEND_NODE_ID,
    LAYER_DELETE_NODE_ID, LAYER_NAME_BASE, LAYER_NEW_NODE_ID, LAYER_RENAME_NODE_ID,
    LAYER_RENAME_RUN_NODE_ID, LAYER_ROW_BASE, LAYER_SELECTION_BASE, LAYER_VISIBILITY_BASE,
    PANEL_GROUP_BASE, TOOL_DRAWER_NODE_ID, TOOL_GROUP_BASE, action_update, column_icon_node_id,
    maybe_action_update, panel_tab_node_id, slider_input_node_id, slider_node_id, toolbars,
};

pub(crate) fn emit_group(id: u32, ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    let Some(group) = state.resolved.as_ref().and_then(|r| r.groups.iter().find(|g| g.id == id))
    else {
        return;
    };
    let group_node_id = NodeId(PANEL_GROUP_BASE + u64::from(group.id));
    if !tree.contains(group_node_id) {
        return;
    }
    if let Some(snap) = state.snapshot.as_deref() {
        tree.emit_keyed(ComponentKey::Panel(group.active), |t| {
            emit_panel_content(ctx, t, snap, group.active, group_node_id)
        });
    }
}

pub(crate) fn action_group(
    id: u32,
    ctx: &mut CapyEventCtx<'_>,
    req: &ActionRequest,
) -> Option<Update<AppIntent>> {
    if req.action != Action::Click {
        return None;
    }
    let group = ctx.state().resolved.as_ref()?.groups.iter().find(|g| g.id == id)?;
    let panel = group
        .panels
        .iter()
        .copied()
        .find(|&p| panel_tab_node_id(group.id, p) == req.target_node)?;
    Some(action_update(UiAction::SelectPanelTab { group: group.id, panel }))
}

pub(crate) fn action_collapsed_column(
    column_id: u32,
    ctx: &mut CapyEventCtx<'_>,
    req: &ActionRequest,
) -> Option<Update<AppIntent>> {
    if req.action != Action::Click {
        return None;
    }
    let state = ctx.state();
    let (group, panel) = state.hits.iter().find_map(|(_, hit)| match state.parts.resolve_workspace(*hit) {
        Some(WorkspacePart::CollapsedColumnIcon { column, group, panel })
            if column == column_id && column_icon_node_id(column, group, panel) == req.target_node =>
        {
            Some((group, panel))
        }
        _ => None,
    })?;
    Some(action_update(UiAction::Customize {
        action: CustomizationAction::ToggleColumnDrawer { group, panel },
    }))
}

pub(crate) fn emit_drawer(id: DrawerId, ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    let Some(snap) = state.snapshot.as_deref() else { return };
    let found = snap
        .customization
        .drawer
        .as_ref()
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
    let Some((drawer, drawer_id)) = found else { return };
    if resolve_drawer_placement(
        drawer,
        &snap.layout.workspace.layout,
        state.last_viewport,
        &CAPY_METRICS,
    )
    .is_none()
        || !tree.contains(drawer_id)
    {
        return;
    }
    for &panel in drawer.columns.iter().flatten() {
        tree.emit_keyed(ComponentKey::Panel(panel), |t| {
            emit_panel_content(ctx, t, snap, panel, drawer_id)
        });
    }
}

fn emit_panel_content(
    ctx: &CapyCtx<'_>,
    tree: &mut TreeBuilder<ComponentKey>,
    snap: &UiSnapshot,
    panel: Panel,
    parent_id: NodeId,
) {
    tree.emit_deferred(&ComponentKey::Panel(panel));
    match panel {
        Panel::Brushes | Panel::Tools => {
            tree.push_child(
                parent_id,
                BRUSHES_LIST_NODE_ID,
                tool_set_list(ctx.loc(), ctx.state().target_rect(TargetQuery::BrushesList)),
            );
        }
        Panel::Layers => {
            if let Some((layer_id, editor)) = ctx.state().panels.inline_rename_editor()
                && let Some(idx) = snap.document.layers.iter().take(512).position(|l| l.id == layer_id)
            {
                let (input, run) = editor.accessibility(
                    format!("layer-{layer_id}-rename"),
                    "Rename layer",
                    LAYER_RENAME_RUN_NODE_ID,
                );
                tree.push_node(LAYER_RENAME_RUN_NODE_ID, run);
                tree.push_child(NodeId(LAYER_ROW_BASE + idx as u64), LAYER_RENAME_NODE_ID, input);
                tree.request_focus(FocusPriority::INLINE_EDIT, LAYER_RENAME_NODE_ID);
            }
        }
        _ => {}
    }
}

pub(crate) fn action_panel(
    ctx: &mut CapyEventCtx<'_>,
    req: &ActionRequest,
) -> Option<Update<AppIntent>> {
    let target = req.target_node;
    if req.action == Action::Click {
        if target == LAYER_BLEND_NODE_ID {
            let (layer_id, container_mount, anchor) = find_blend_button(ctx.state())?;
            return Some(Update::intent(AppIntent::OpenLayerBlendMenu {
                layer_id,
                anchor,
                opener: Some((container_mount, Some(LAYER_BLEND_NODE_ID))),
            }));
        }
        if target == LAYER_NEW_NODE_ID {
            let state = ctx.state();
            let action = state
                .hits
                .iter()
                .find_map(|(_, hit)| match state.parts.resolve_panel(*hit) {
                    Some((
                        _,
                        PanelPart::Action(
                            a @ (UiAction::Layer { action: LayerAction::New { group: false, .. } }
                            | UiAction::Invoke { command: CommandId::AddLayer }),
                        ),
                    )) => Some(a),
                    _ => None,
                })
                .unwrap_or(UiAction::Invoke { command: CommandId::AddLayer });
            return Some(action_update(action));
        }
        if target == LAYER_DELETE_NODE_ID {
            return Some(action_update(UiAction::Layer { action: LayerAction::DeleteSelected }));
        }
        if let Some(idx) = index_in_range(target, TOOL_GROUP_BASE, 512) {
            return Some(maybe_action_update(
                ctx.state()
                    .snapshot
                    .as_deref()
                    .and_then(|s| s.brush.tool_set.groups.get(idx))
                    .filter(|g| g.enabled)
                    .map(|g| g.action.clone()),
            ));
        }
        if let Some(idx) = index_in_range(target, BRUSH_ROW_BASE, 1_000) {
            return Some(maybe_action_update(
                ctx.state()
                    .snapshot
                    .as_deref()
                    .and_then(|s| s.brush.tool_set.subtools.get(idx))
                    .filter(|p| p.enabled)
                    .map(|p| p.action.clone()),
            ));
        }
        if let Some(idx) = index_in_range(target, LAYER_NAME_BASE, 1_900) {
            return Some(layer_action_update(ctx.state(), idx, |l| LayerAction::Select {
                id: l.id,
                mask: false,
            }));
        }
        if let Some(idx) = index_in_range(target, LAYER_SELECTION_BASE, 1_900) {
            return Some(layer_action_update(ctx.state(), idx, |l| LayerAction::ToggleSelection {
                id: l.id,
            }));
        }
        if let Some(idx) = index_in_range(target, LAYER_VISIBILITY_BASE, 1_900) {
            return Some(layer_action_update(ctx.state(), idx, |l| LayerAction::Visibility {
                id: l.id,
                value: !l.visible,
            }));
        }
    }
    if let Some(idx) = index_in_range(target, LAYER_ROW_BASE, 1_900) {
        if let Some(layer_id) =
            ctx.state().snapshot.as_deref().and_then(|s| s.document.layers.get(idx)).map(|l| l.id)
        {
            match req.action {
                Action::Click => {
                    return Some(action_update(UiAction::Layer {
                        action: LayerAction::Select { id: layer_id, mask: false },
                    }));
                }
                Action::ScrollIntoView => {
                    let _ = ctx.state_mut().scroll_layer_into_view(layer_id);
                    return Some(Update::consumed());
                }
                _ => {}
            }
        }
        return Some(Update::ignored());
    }
    if target == LAYER_RENAME_NODE_ID && req.action == Action::SetValue {
        if let Some(ActionData::Value(val)) = req.data.as_ref() {
            ctx.state_mut().set_inline_rename_text(val);
            return Some(Update::consumed());
        }
        return Some(Update::ignored());
    }
    apply_slider_action(ctx.state_mut(), req).or_else(|| toolbars::action(ctx, req))
}

fn layer_action_update(
    state: &HostState,
    idx: usize,
    build: impl FnOnce(&layer_ui::LayerState) -> LayerAction,
) -> Update<AppIntent> {
    maybe_action_update(
        state
            .snapshot
            .as_deref()
            .and_then(|s| s.document.layers.get(idx))
            .map(|l| UiAction::Layer { action: build(l) }),
    )
}

struct SliderEntry {
    id: SliderId,
    numeric: layer_ui::NumericControl,
    value: f32,
}

fn slider_hit(
    state: &HostState,
    matches: impl Fn(Panel, &SliderId) -> bool,
) -> Option<SliderEntry> {
    state.hits.iter().find_map(|(_, hit)| match state.parts.resolve_panel(*hit) {
        Some((panel, PanelPart::Slider { id, numeric, value, .. })) if matches(panel, &id) => {
            Some(SliderEntry { id, numeric, value })
        }
        _ => None,
    })
}

fn apply_slider_action(state: &mut HostState, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.action == Action::SetValue
        && let Some(entry) =
            slider_hit(state, |panel, id| slider_input_node_id(panel, id) == req.target_node)
    {
        if let Some(ActionData::Value(text)) = req.data.as_ref() {
            let live = state.panels.optimistic_slider(&entry.id).unwrap_or(entry.value);
            let parsed = entry
                .numeric
                .resolve(f64::from(live), NumericOperation::Expression { text: text.to_string() })
                .map(|r| r.value as f32)
                .ok()
                .or_else(|| {
                    parse_scaled_number(
                        text,
                        entry.numeric.scale,
                        entry.numeric.min as f32,
                        entry.numeric.max as f32,
                    )
                });
            if let Some(next) = parsed {
                return Some(apply_slider_a11y_value(state, &entry.id, next));
            }
        }
        return Some(Update::ignored());
    }
    let entry = slider_hit(state, |panel, id| slider_node_id(panel, id) == req.target_node)?;
    let live = state.panels.optimistic_slider(&entry.id).unwrap_or(entry.value);
    let Some(next) = resolve_slider_action(
        req,
        live,
        entry.numeric.min as f32,
        entry.numeric.max as f32,
        |frac| resolve_slider_position(&entry.numeric, live, frac),
    ) else {
        return Some(Update::ignored());
    };
    Some(apply_slider_a11y_value(state, &entry.id, next))
}

fn apply_slider_a11y_value(
    state: &mut HostState,
    slider_id: &SliderId,
    value: f32,
) -> Update<AppIntent> {
    let release_seq = Some(state.next_action_seq());
    let mut upd = state.panels.set_slider_value(slider_id, value, ContactPhase::Up, release_seq);
    match slider_id {
        SliderId::LayerOpacity(layer_id) => {
            upd.intents.retain(|m| {
                !matches!(m, AppIntent::Ui(UiAction::Effect { action: layer_ui::EffectAction::Gesture { .. } }))
            });
            upd.intents.push(AppIntent::Ui(UiAction::SetLayerOpacity {
                id: Some(*layer_id),
                opacity: value,
            }));
        }
        SliderId::ToolSetting(name) => {
            upd.intents.retain(|m| !matches!(m, AppIntent::Ui(UiAction::ToolSettingContact { .. })));
            upd.intents.push(AppIntent::Ui(UiAction::SetToolSetting { id: (*name).into(), value }));
        }
        _ => {}
    }
    upd.consumed = true;
    upd
}
