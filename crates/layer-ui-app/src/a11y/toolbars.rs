use accesskit::{Action, ActionRequest, NodeId};
use ctk::EventResponse;
use ctk::a11y::{TreeBuilder, labeled_button};
use layer_ui::{
    DrawerAnchor, Localizer, Panel, ToolVariant, ToolbarControl, UiAction, UiSnapshot,
    tool_choice_localized,
};

use crate::hit::{ComponentKey, HitTarget};
use crate::host::{CapyCtx, HostState};
use crate::panels::AppMsg;

use super::{
    COLUMN_DRAWER_BASE, PANEL_GROUP_BASE, TOOL_DRAWER_NODE_ID, TOOLBAR_TILE_BASE,
    maybe_action_response, panel_slug,
};

pub(crate) fn is_toolbar_panel(panel: Panel) -> bool {
    matches!(panel, Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_))
}

fn for_each_toolbar_panel<T>(
    state: &HostState,
    mut visit: impl FnMut(NodeId, Panel) -> Option<T>,
) -> Option<T> {
    if let Some(resolved) = state.resolved.as_ref() {
        for group in &resolved.groups {
            if is_toolbar_panel(group.active)
                && let Some(found) =
                    visit(NodeId(PANEL_GROUP_BASE + u64::from(group.id)), group.active)
            {
                return Some(found);
            }
        }
    }
    if let Some(snap) = state.snapshot.as_deref() {
        if let Some(drawer) = snap.customization.drawer.as_ref() {
            for &panel in drawer.columns.iter().flatten() {
                if is_toolbar_panel(panel)
                    && let Some(found) = visit(TOOL_DRAWER_NODE_ID, panel)
                {
                    return Some(found);
                }
            }
        }
        for drawer in &snap.customization.column_drawers {
            let DrawerAnchor::Column { group, .. } = drawer.anchor else {
                continue;
            };
            let drawer_id = NodeId(COLUMN_DRAWER_BASE + u64::from(group));
            for &panel in drawer.columns.iter().flatten() {
                if is_toolbar_panel(panel)
                    && let Some(found) = visit(drawer_id, panel)
                {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn toolbar_tile_count(state: &HostState, panel: Panel) -> u64 {
    state
        .hits
        .iter()
        .filter(|(_, target)| matches!(target, HitTarget::ToolbarTile { panel: tp, .. } if *tp == panel))
        .count() as u64
}

fn toolbar_tile_base_seq(state: &HostState, target_parent: NodeId, target_panel: Panel) -> u64 {
    let mut seq = 0u64;
    for_each_toolbar_panel(state, |parent_id, panel| {
        if parent_id == target_parent && panel == target_panel {
            return Some(seq);
        }
        seq += toolbar_tile_count(state, panel);
        None
    })
    .unwrap_or(seq)
}

fn toolbar_tile_label(control: ToolbarControl, snap: &UiSnapshot, loc: &Localizer) -> String {
    match control {
        ToolbarControl::Command { command } => snap
            .commands
            .iter()
            .find(|c| c.id == command)
            .map(|c| c.label.to_string())
            .unwrap_or_else(|| command.localized_label(loc).to_string()),
        ToolbarControl::ToolSlot { slot } => {
            let variants = slot.variants();
            let active = variants
                .iter()
                .copied()
                .find(|variant| match variant {
                    ToolVariant::BrushPreset { id } => snap.brush.brush.preset == *id,
                    ToolVariant::Command { command } => snap
                        .commands
                        .iter()
                        .any(|c| c.id == *command && c.selected),
                    _ => false,
                })
                .unwrap_or(variants[0]);
            match active {
                ToolVariant::Command { command } => snap
                    .commands
                    .iter()
                    .find(|c| c.id == command)
                    .map(|c| c.label.to_string())
                    .unwrap_or_else(|| command.localized_label(loc).to_string()),
                ToolVariant::BrushGroup { group } => group.localized_label(loc).to_string(),
                ToolVariant::BrushPreset { id } => {
                    tool_choice_localized(ToolbarControl::Brush { id }, loc).label
                }
                ToolVariant::Figure { .. }
                | ToolVariant::Ruler { .. }
                | ToolVariant::Gradient { .. } => active.command().localized_label(loc).to_string(),
            }
        }
        other => tool_choice_localized(other, loc).label,
    }
}

pub(crate) fn emit_for_panel(
    ctx: &CapyCtx<'_>,
    tree: &mut TreeBuilder<ComponentKey>,
    snap: &UiSnapshot,
    panel: Panel,
    parent_id: NodeId,
) {
    let state = ctx.state();
    let mut tile_seq = toolbar_tile_base_seq(state, parent_id, panel);
    let pslug = panel_slug(panel);
    for (rect, target) in state.hits.iter() {
        if let HitTarget::ToolbarTile {
            panel: tp,
            tile_id,
            control,
        } = target
            && *tp == panel
        {
            let tid = NodeId(TOOLBAR_TILE_BASE + tile_seq);
            tile_seq += 1;
            let btn = labeled_button(
                format!("tile-{pslug}-{tile_id}"),
                toolbar_tile_label(*control, snap, ctx.loc()),
                *rect,
            );
            tree.push_child(parent_id, tid, btn);
        }
    }
}

fn resolve_toolbar_tile_by_seq(state: &HostState, target_seq: usize) -> Option<(Panel, u32)> {
    let mut seq = 0usize;
    for_each_toolbar_panel(state, |_, panel| {
        for (_, target) in state.hits.iter() {
            if let HitTarget::ToolbarTile {
                panel: tp, tile_id, ..
            } = target
                && *tp == panel
            {
                if seq == target_seq {
                    return Some((panel, *tile_id));
                }
                seq += 1;
            }
        }
        None
    })
}

pub(crate) fn action(
    ctx: &mut CapyCtx<'_>,
    req: &ActionRequest,
) -> Option<EventResponse<AppMsg>> {
    let raw = req.target_node.0;
    if (TOOLBAR_TILE_BASE..TOOLBAR_TILE_BASE + 2_000).contains(&raw) && req.action == Action::Click
    {
        let target_seq = (raw - TOOLBAR_TILE_BASE) as usize;
        let action = resolve_toolbar_tile_by_seq(ctx.state(), target_seq)
            .map(|(panel, tile)| UiAction::ActivateTile { panel, tile });
        return Some(maybe_action_response(action));
    }
    None
}
