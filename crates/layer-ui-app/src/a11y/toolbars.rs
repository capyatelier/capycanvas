use accesskit::{Action, ActionRequest};
use ctk::Update;
use layer_ui::{
    CommandId, Localizer, ToolVariant, ToolbarControl, UiAction, UiSnapshot, tool_choice_localized,
};

use crate::host::CapyEventCtx;
use crate::panels::{AppIntent, PanelPart};

use super::{action_update, toolbar_tile_node_id};

fn command_label(command: CommandId, snap: &UiSnapshot, loc: &Localizer) -> String {
    snap.commands
        .iter()
        .find(|c| c.id == command)
        .map(|c| c.label.to_string())
        .unwrap_or_else(|| command.localized_label(loc).to_string())
}

fn command_tooltip(command: CommandId, snap: &UiSnapshot, loc: &Localizer) -> String {
    if let Some(cmd) = snap.commands.iter().find(|c| c.id == command) {
        if !cmd.tooltip.is_empty() {
            return cmd.tooltip.clone();
        }
        if !cmd.shortcut.is_empty() {
            return format!("{} ({})", cmd.label, cmd.shortcut);
        }
        return cmd.label.to_string();
    }
    command.localized_label(loc).to_string()
}

pub(crate) fn toolbar_tile_label(
    control: ToolbarControl,
    snap: &UiSnapshot,
    loc: &Localizer,
) -> String {
    match control {
        ToolbarControl::Command { command } => command_label(command, snap, loc),
        ToolbarControl::ToolSlot { slot } => {
            let variants = slot.variants();
            let active = variants
                .iter()
                .copied()
                .find(|v| match v {
                    ToolVariant::BrushPreset { id } => snap.brush.brush.preset == *id,
                    ToolVariant::Command { command } => {
                        snap.commands.iter().any(|c| c.id == *command && c.selected)
                    }
                    _ => false,
                })
                .unwrap_or(variants[0]);
            match active {
                ToolVariant::Command { command } => command_label(command, snap, loc),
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

pub(crate) fn toolbar_tile_tooltip(
    control: ToolbarControl,
    snap: &UiSnapshot,
    loc: &Localizer,
) -> String {
    match control {
        ToolbarControl::Command { command } => command_tooltip(command, snap, loc),
        ToolbarControl::ToolSlot { slot } => {
            let variants = slot.variants();
            let active = variants
                .iter()
                .copied()
                .find(|v| match v {
                    ToolVariant::BrushPreset { id } => snap.brush.brush.preset == *id,
                    ToolVariant::Command { command } => {
                        snap.commands.iter().any(|c| c.id == *command && c.selected)
                    }
                    _ => false,
                })
                .unwrap_or(variants[0]);
            match active {
                ToolVariant::Command { command } => command_tooltip(command, snap, loc),
                _ => toolbar_tile_label(control, snap, loc),
            }
        }
        other => toolbar_tile_label(other, snap, loc),
    }
}

pub(crate) fn action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.action != Action::Click {
        return None;
    }
    let state = ctx.state();
    let (panel, tile) = state.hits.iter().find_map(|(_, hit)| match state.parts.resolve_panel(*hit) {
        Some((panel, PanelPart::ToolbarTile { tile_id, .. }))
            if toolbar_tile_node_id(panel, tile_id) == req.target_node =>
        {
            Some((panel, tile_id))
        }
        _ => None,
    })?;
    Some(action_update(UiAction::ActivateTile { panel, tile }))
}
