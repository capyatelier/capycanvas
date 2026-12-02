use accesskit::{Action, ActionRequest, NodeId};
use layer_ui::{
    Localizer, Panel, ToolVariant, ToolbarControl, UiAction, UiSnapshot, tool_choice_localized,
};

use crate::hit::HitTarget;
use crate::host::{UiEventOutcome, WorkspaceHost};

use super::{
    TOOLBAR_TILE_BASE, TreeBuilder, labeled_button, maybe_action_outcome, panel_slug,
};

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

pub(super) fn emit_toolbar_tiles(
    ctx: &mut TreeBuilder<'_>,
    snap: &UiSnapshot,
    panel: Panel,
    out_children: &mut Vec<NodeId>,
) {
    let host = ctx.host;
    let pslug = panel_slug(panel);
    for (rect, target) in host.hits().iter() {
        if let HitTarget::ToolbarTile {
            panel: tp,
            tile_id,
            control,
        } = target
        {
            if *tp != panel {
                continue;
            }
            let tid = NodeId(TOOLBAR_TILE_BASE + ctx.tile_seq);
            ctx.tile_seq += 1;
            let btn = labeled_button(
                format!("tile-{pslug}-{tile_id}"),
                toolbar_tile_label(*control, snap, &ctx.loc),
                *rect,
            );
            ctx.push_child(tid, btn, out_children);
        }
    }
}

pub(super) fn apply_action(
    host: &mut WorkspaceHost,
    req: &ActionRequest,
) -> Option<UiEventOutcome> {
    let raw = req.target_node.0;

    if (TOOLBAR_TILE_BASE..TOOLBAR_TILE_BASE + 2_000).contains(&raw) && req.action == Action::Click
    {
        let target_seq = (raw - TOOLBAR_TILE_BASE) as usize;
        let action = resolve_toolbar_tile_by_seq(host, target_seq)
            .map(|(panel, tile)| UiAction::ActivateTile { panel, tile });
        return Some(maybe_action_outcome(action));
    }

    None
}

fn resolve_toolbar_tile_by_seq(host: &WorkspaceHost, target_seq: usize) -> Option<(Panel, u32)> {
    let mut seq = 0usize;
    let mut scan_panel = |panel: Panel| -> Option<(Panel, u32)> {
        if !matches!(
            panel,
            Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_)
        ) {
            return None;
        }
        for (_, target) in host.hits().iter() {
            if let HitTarget::ToolbarTile {
                panel: tp, tile_id, ..
            } = target
            {
                if *tp != panel {
                    continue;
                }
                if seq == target_seq {
                    return Some((panel, *tile_id));
                }
                seq += 1;
            }
        }
        None
    };

    if let Some(resolved) = host.resolved_layout() {
        for group in &resolved.groups {
            if let Some(found) = scan_panel(group.active) {
                return Some(found);
            }
        }
    }
    if let Some(snap) = host.snapshot() {
        if let Some(drawer) = snap.customization.drawer.as_ref() {
            for col in &drawer.columns {
                for panel in col {
                    if let Some(found) = scan_panel(*panel) {
                        return Some(found);
                    }
                }
            }
        }
        for drawer in &snap.customization.column_drawers {
            for col in &drawer.columns {
                for panel in col {
                    if let Some(found) = scan_panel(*panel) {
                        return Some(found);
                    }
                }
            }
        }
    }
    None
}
