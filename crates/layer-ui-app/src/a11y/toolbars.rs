use accesskit::{Action, ActionRequest, NodeId};
use ctk::a11y::{Region, TreeBuilder, labeled_button};
use layer_ui::{
    DrawerAnchor, Localizer, Panel, ToolVariant, ToolbarControl, UiAction, UiSnapshot,
    tool_choice_localized,
};

use crate::hit::HitTarget;
use crate::host::{UiEventOutcome, WorkspaceHost};

use super::{
    ActionCtx, COLUMN_DRAWER_BASE, EmitCtx, PANEL_GROUP_BASE, TOOL_DRAWER_NODE_ID,
    TOOLBAR_TILE_BASE, maybe_action_outcome, panel_slug,
};

pub(super) struct ToolbarsRegion;

impl<'e, 'a> Region<EmitCtx<'e>, ActionCtx<'a>, UiEventOutcome> for ToolbarsRegion {
    fn emit(&self, ctx: &EmitCtx<'e>, tree: &mut TreeBuilder) {
        let Some(snap) = ctx.snap else {
            return;
        };
        let mut tile_seq = 0u64;
        for_each_toolbar_panel(ctx.host, |parent_id, panel| {
            if tree.contains(parent_id) {
                emit_toolbar_tiles(ctx, tree, snap, panel, parent_id, &mut tile_seq);
            }
            None::<()>
        });
    }

    fn action(&mut self, ctx: &mut ActionCtx<'a>, req: &ActionRequest) -> Option<UiEventOutcome> {
        let raw = req.target_node.0;
        if (TOOLBAR_TILE_BASE..TOOLBAR_TILE_BASE + 2_000).contains(&raw)
            && req.action == Action::Click
        {
            let target_seq = (raw - TOOLBAR_TILE_BASE) as usize;
            let action = resolve_toolbar_tile_by_seq(ctx.host, target_seq)
                .map(|(panel, tile)| UiAction::ActivateTile { panel, tile });
            return Some(maybe_action_outcome(action));
        }
        None
    }
}

fn is_toolbar_panel(panel: Panel) -> bool {
    matches!(panel, Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_))
}

fn for_each_toolbar_panel<T>(
    host: &WorkspaceHost,
    mut visit: impl FnMut(NodeId, Panel) -> Option<T>,
) -> Option<T> {
    if let Some(resolved) = host.resolved_layout() {
        for group in &resolved.groups {
            if is_toolbar_panel(group.active)
                && let Some(found) = visit(NodeId(PANEL_GROUP_BASE + u64::from(group.id)), group.active)
            {
                return Some(found);
            }
        }
    }
    if let Some(snap) = host.snapshot() {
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

fn emit_toolbar_tiles(
    ctx: &EmitCtx<'_>,
    tree: &mut TreeBuilder,
    snap: &UiSnapshot,
    panel: Panel,
    parent_id: NodeId,
    tile_seq: &mut u64,
) {
    let pslug = panel_slug(panel);
    for (rect, target) in ctx.host.hits().iter() {
        if let HitTarget::ToolbarTile {
            panel: tp,
            tile_id,
            control,
        } = target
            && *tp == panel
        {
            let tid = NodeId(TOOLBAR_TILE_BASE + *tile_seq);
            *tile_seq += 1;
            let btn = labeled_button(
                format!("tile-{pslug}-{tile_id}"),
                toolbar_tile_label(*control, snap, &ctx.loc),
                *rect,
            );
            tree.push_child(parent_id, tid, btn);
        }
    }
}

fn resolve_toolbar_tile_by_seq(host: &WorkspaceHost, target_seq: usize) -> Option<(Panel, u32)> {
    let mut seq = 0usize;
    for_each_toolbar_panel(host, |_, panel| {
        for (_, target) in host.hits().iter() {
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
