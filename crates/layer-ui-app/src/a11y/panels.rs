use accesskit::{Action, ActionData, ActionRequest, NodeId};
use ctk::EventResponse;
use crate::SliderId;
use ctk::a11y::{FocusPriority, TreeBuilder};
use layer_ui::{
    CommandId, ContactPhase, CustomizationAction, DrawerAnchor, LayerAction, NumericOperation,
    Panel, UiAction, UiSnapshot,
};

use crate::drawers::{drawer_key, resolve_drawer_placement};
use crate::hit::{ComponentKey, HitTarget, TargetQuery};
use crate::host::{CapyCtx, HostState};
use crate::panel_ctx::resolve_slider_position;
use crate::panels::AppMsg;
use crate::panels::brushes::tool_set_list;
use crate::theme::CAPY_TOKENS;

use super::{
    BRUSH_ROW_BASE, BRUSHES_LIST_NODE_ID, COLUMN_DRAWER_BASE, COLUMN_ICON_BASE, LAYER_DELETE_NODE_ID, LAYER_NAME_BASE,
    LAYER_NEW_NODE_ID, LAYER_RENAME_NODE_ID, LAYER_RENAME_RUN_NODE_ID, LAYER_ROW_BASE,
    LAYER_SELECTION_BASE, LAYER_VISIBILITY_BASE, PANEL_GROUP_BASE, PANEL_TAB_BASE,
    TOOL_DRAWER_NODE_ID, TOOL_GROUP_BASE, action_response, maybe_action_response,
    slider_input_node_id, slider_node_id, toolbars,
};

pub(crate) fn emit_group(id: u32, ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    let Some(resolved) = state.resolved.as_ref() else {
        return;
    };
    let Some(group) = resolved.groups.iter().find(|g| g.id == id) else {
        return;
    };
    let group_node_id = NodeId(PANEL_GROUP_BASE + u64::from(group.id));
    if !tree.contains(group_node_id) {
        return;
    }
    if let Some(snap) = state.snapshot.as_deref() {
        tree.emit_keyed(ComponentKey::Panel(group.active), |t| {
            emit_panel_content(ctx, t, snap, group.active, group_node_id);
        });
    }
}

pub(crate) fn action_group(
    id: u32,
    ctx: &mut CapyCtx<'_>,
    req: &ActionRequest,
) -> Option<EventResponse<AppMsg>> {
    if req.action != Action::Click {
        return None;
    }
    let raw = req.target_node.0;
    if !(PANEL_TAB_BASE..PANEL_TAB_BASE + 5_000).contains(&raw) {
        return None;
    }
    let target_seq = (raw - PANEL_TAB_BASE) as usize;
    let resolved = ctx.state().resolved.as_ref()?;
    let mut seq = 0usize;
    for group in &resolved.groups {
        let len = group.panels.len();
        if group.id == id {
            if target_seq >= seq && target_seq < seq + len {
                let panel = group.panels[target_seq - seq];
                return Some(action_response(UiAction::SelectPanelTab {
                    group: group.id,
                    panel,
                }));
            }
            return None;
        }
        seq += len;
    }
    None
}

pub(crate) fn action_collapsed_column(
    column_id: u32,
    ctx: &mut CapyCtx<'_>,
    req: &ActionRequest,
) -> Option<EventResponse<AppMsg>> {
    if req.action != Action::Click {
        return None;
    }
    let raw = req.target_node.0;
    if !(COLUMN_ICON_BASE..COLUMN_ICON_BASE + 1_000).contains(&raw) {
        return None;
    }
    let idx = (raw - COLUMN_ICON_BASE) as usize;
    let found = ctx
        .state()
        .hits
        .iter()
        .filter_map(|(_, t)| match t {
            HitTarget::CollapsedColumnIcon { column, group, panel } => Some((*column, *group, *panel)),
            _ => None,
        })
        .nth(idx)?;
    if found.0 != column_id {
        return None;
    }
    Some(action_response(UiAction::Customize {
        action: CustomizationAction::ToggleColumnDrawer {
            group: found.1,
            panel: found.2,
        },
    }))
}

pub(crate) fn emit_drawer(key: u32, ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    let Some(snap) = state.snapshot.as_deref() else {
        return;
    };
    let layout = &snap.layout.workspace.layout;
    let vp = state.last_viewport;

    let found = snap
        .customization
        .drawer
        .as_ref()
        .filter(|d| drawer_key(d.anchor) == key)
        .map(|d| (d, TOOL_DRAWER_NODE_ID))
        .or_else(|| {
            snap.customization.column_drawers.iter().find_map(|d| {
                if drawer_key(d.anchor) != key {
                    return None;
                }
                let DrawerAnchor::Column { group, .. } = d.anchor else {
                    return None;
                };
                Some((d, NodeId(COLUMN_DRAWER_BASE + u64::from(group))))
            })
        });
    let Some((drawer, drawer_id)) = found else {
        return;
    };
    if resolve_drawer_placement(drawer, layout, vp, &CAPY_TOKENS).is_none() || !tree.contains(drawer_id) {
        return;
    }
    for &panel in drawer.columns.iter().flatten() {
        tree.emit_keyed(ComponentKey::Panel(panel), |t| {
            emit_panel_content(ctx, t, snap, panel, drawer_id);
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
            let bounds = ctx.state().target_rect(TargetQuery::BrushesList);
            tree.push_child(parent_id, BRUSHES_LIST_NODE_ID, tool_set_list(ctx.loc(), bounds));
        }
        Panel::Layers => emit_layer_rename(ctx, tree, snap),
        _ => {}
    }
}

fn emit_layer_rename(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>, snap: &UiSnapshot) {
    let Some((layer_id, editor)) = ctx.state().panels.inline_rename_editor() else {
        return;
    };
    let Some(idx) = snap.document.layers.iter().take(512).position(|l| l.id == layer_id) else {
        return;
    };
    let (input, run) =
        editor.accessibility(format!("layer-{layer_id}-rename"), "Rename layer", LAYER_RENAME_RUN_NODE_ID);
    tree.push_node(LAYER_RENAME_RUN_NODE_ID, run);
    tree.push_child(NodeId(LAYER_ROW_BASE + idx as u64), LAYER_RENAME_NODE_ID, input);
    tree.request_focus(FocusPriority::INLINE_EDIT, LAYER_RENAME_NODE_ID);
}

pub(crate) fn action_panel(
    ctx: &mut CapyCtx<'_>,
    req: &ActionRequest,
) -> Option<EventResponse<AppMsg>> {
    let raw = req.target_node.0;

    if req.action == Action::Click {
        if req.target_node == LAYER_NEW_NODE_ID {
            let action = ctx
                .state()
                .hits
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
            return Some(action_response(action));
        }

        if req.target_node == LAYER_DELETE_NODE_ID {
            return Some(action_response(UiAction::Layer {
                action: LayerAction::DeleteSelected,
            }));
        }

        if (TOOL_GROUP_BASE..TOOL_GROUP_BASE + 512).contains(&raw) {
            let idx = (raw - TOOL_GROUP_BASE) as usize;
            return Some(maybe_action_response(
                ctx.state()
                    .snapshot
                    .as_deref()
                    .and_then(|s| s.brush.tool_set.groups.get(idx))
                    .filter(|g| g.enabled)
                    .map(|g| g.action.clone()),
            ));
        }

        if (BRUSH_ROW_BASE..BRUSH_ROW_BASE + 1_000).contains(&raw) {
            let idx = (raw - BRUSH_ROW_BASE) as usize;
            return Some(maybe_action_response(
                ctx.state()
                    .snapshot
                    .as_deref()
                    .and_then(|s| s.brush.tool_set.subtools.get(idx))
                    .filter(|p| p.enabled)
                    .map(|p| p.action.clone()),
            ));
        }

        if (LAYER_NAME_BASE..LAYER_NAME_BASE + 1_900).contains(&raw) {
            let idx = (raw - LAYER_NAME_BASE) as usize;
            return Some(layer_action_response(ctx.state(), idx, |l| LayerAction::Select {
                id: l.id,
                mask: false,
            }));
        }

        if (LAYER_SELECTION_BASE..LAYER_SELECTION_BASE + 1_900).contains(&raw) {
            let idx = (raw - LAYER_SELECTION_BASE) as usize;
            return Some(layer_action_response(ctx.state(), idx, |l| {
                LayerAction::ToggleSelection { id: l.id }
            }));
        }

        if (LAYER_VISIBILITY_BASE..LAYER_VISIBILITY_BASE + 1_900).contains(&raw) {
            let idx = (raw - LAYER_VISIBILITY_BASE) as usize;
            return Some(layer_action_response(ctx.state(), idx, |l| {
                LayerAction::Visibility {
                    id: l.id,
                    value: !l.visible,
                }
            }));
        }
    }

    if (LAYER_ROW_BASE..LAYER_ROW_BASE + 1_900).contains(&raw) {
        let mut resp = EventResponse::default();
        let idx = (raw - LAYER_ROW_BASE) as usize;
        if let Some(layer_id) = ctx
            .state()
            .snapshot
            .as_deref()
            .and_then(|s| s.document.layers.get(idx))
            .map(|l| l.id)
        {
            match req.action {
                Action::Click => {
                    return Some(action_response(UiAction::Layer {
                        action: LayerAction::Select {
                            id: layer_id,
                            mask: false,
                        },
                    }));
                }
                Action::ScrollIntoView => {
                    let changed = ctx.state_mut().scroll_layer_into_view(layer_id);
                    resp.consumed = true;
                    resp.needs_rebuild |= changed;
                    resp.a11y_changed |= changed;
                }
                _ => {}
            }
        }
        return Some(resp);
    }

    if req.target_node == LAYER_RENAME_NODE_ID && req.action == Action::SetValue {
        let mut resp = EventResponse::default();
        if let Some(ActionData::Value(val)) = req.data.as_ref() {
            ctx.state_mut().set_inline_rename_text(val);
            resp.consumed = true;
            resp.needs_rebuild = true;
            resp.a11y_changed = true;
        }
        return Some(resp);
    }

    if let Some(resp) = apply_slider_action(ctx.state_mut(), req) {
        return Some(resp);
    }

    toolbars::action(ctx, req)
}

fn layer_action_response(
    state: &HostState,
    idx: usize,
    build: impl FnOnce(&layer_ui::LayerState) -> LayerAction,
) -> EventResponse<AppMsg> {
    let action = state
        .snapshot
        .as_deref()
        .and_then(|s| s.document.layers.get(idx))
        .map(|l| UiAction::Layer { action: build(l) });
    maybe_action_response(action)
}

struct SliderEntry {
    id: SliderId,
    numeric: layer_ui::NumericControl,
    value: f32,
}

fn slider_hit(state: &HostState, matches: impl Fn(Panel, &SliderId) -> bool) -> Option<SliderEntry> {
    state.hits.iter().find_map(|(_, target)| match target {
        HitTarget::Slider { panel, id, numeric, value, .. } if matches(*panel, id) => {
            Some(SliderEntry { id: id.clone(), numeric: numeric.clone(), value: *value })
        }
        _ => None,
    })
}

fn apply_slider_action(
    state: &mut HostState,
    req: &ActionRequest,
) -> Option<EventResponse<AppMsg>> {
    if req.action == Action::SetValue
        && let Some(entry) = slider_hit(state, |panel, id| slider_input_node_id(panel, id) == req.target_node)
    {
        if let Some(ActionData::Value(text)) = req.data.as_ref() {
            let live = state.panels.optimistic_slider(&entry.id).unwrap_or(entry.value);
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
                        (unscaled as f32)
                            .clamp(entry.numeric.min as f32, entry.numeric.max as f32)
                    })
                });
            if let Some(next) = parsed {
                return Some(apply_slider_a11y_value(state, &entry.id, next));
            }
        }
        return Some(EventResponse::default());
    }

    let entry = slider_hit(state, |panel, id| slider_node_id(panel, id) == req.target_node)?;
    let live = state.panels.optimistic_slider(&entry.id).unwrap_or(entry.value);
    let min = entry.numeric.min as f32;
    let max = entry.numeric.max as f32;
    let next = match req.action {
        Action::SetValue => match req.data.as_ref() {
            Some(ActionData::NumericValue(v)) => (*v as f32).clamp(min, max),
            _ => return Some(EventResponse::default()),
        },
        Action::Increment => {
            let frac = ((live - min) / (max - min).max(1e-6) + 0.05).clamp(0.0, 1.0);
            resolve_slider_position(&entry.numeric, live, frac)
        }
        Action::Decrement => {
            let frac = ((live - min) / (max - min).max(1e-6) - 0.05).clamp(0.0, 1.0);
            resolve_slider_position(&entry.numeric, live, frac)
        }
        _ => return Some(EventResponse::default()),
    };
    Some(apply_slider_a11y_value(state, &entry.id, next))
}

fn apply_slider_a11y_value(
    state: &mut HostState,
    slider_id: &SliderId,
    value: f32,
) -> EventResponse<AppMsg> {
    let release_seq = Some(state.next_action_seq());
    let mut resp = state
        .panels
        .set_slider_value(slider_id, value, ContactPhase::Up, release_seq);
    match slider_id {
        SliderId::LayerOpacity(layer_id) => {
            resp.messages.retain(|m| {
                !matches!(
                    m,
                    AppMsg::Ui(UiAction::Effect {
                        action: layer_ui::EffectAction::Gesture { .. }
                    })
                )
            });
            resp.messages.push(AppMsg::Ui(UiAction::SetLayerOpacity {
                id: Some(*layer_id),
                opacity: value,
            }));
        }
        SliderId::ToolSetting(name) => {
            resp.messages
                .retain(|m| !matches!(m, AppMsg::Ui(UiAction::ToolSettingContact { .. })));
            resp.messages.push(AppMsg::Ui(UiAction::SetToolSetting {
                id: (*name).into(),
                value,
            }));
        }
        _ => {}
    }
    resp.consumed = true;
    resp.needs_rebuild = true;
    resp.a11y_changed = true;
    resp
}
