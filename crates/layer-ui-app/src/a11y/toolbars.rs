use accesskit::{Action, ActionRequest};
use ctk::EventResponse;
use layer_ui::{CommandId, Localizer, ToolVariant, ToolbarControl, UiAction, UiSnapshot, tool_choice_localized};

use crate::hit::HitTarget;
use crate::host::CapyEventCtx;
use crate::panels::AppMsg;

use super::{action_response, toolbar_tile_node_id};

fn command_label(command: CommandId, snap: &UiSnapshot, loc: &Localizer) -> String {
    snap.commands.iter().find(|c| c.id == command)
        .map(|c| c.label.to_string())
        .unwrap_or_else(|| command.localized_label(loc).to_string())
}

pub(crate) fn toolbar_tile_label(control: ToolbarControl, snap: &UiSnapshot, loc: &Localizer) -> String {
    match control {
        ToolbarControl::Command { command } => command_label(command, snap, loc),
        ToolbarControl::ToolSlot { slot } => {
            let variants = slot.variants();
            let active = variants.iter().copied().find(|v| match v {
                ToolVariant::BrushPreset { id } => snap.brush.brush.preset == *id,
                ToolVariant::Command { command } => snap.commands.iter().any(|c| c.id == *command && c.selected),
                _ => false,
            }).unwrap_or(variants[0]);
            match active {
                ToolVariant::Command { command } => command_label(command, snap, loc),
                ToolVariant::BrushGroup { group } => group.localized_label(loc).to_string(),
                ToolVariant::BrushPreset { id } => tool_choice_localized(ToolbarControl::Brush { id }, loc).label,
                ToolVariant::Figure { .. } | ToolVariant::Ruler { .. } | ToolVariant::Gradient { .. } => {
                    active.command().localized_label(loc).to_string()
                }
            }
        }
        other => tool_choice_localized(other, loc).label,
    }
}

pub(crate) fn action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<EventResponse<AppMsg>> {
    if req.action != Action::Click { return None; }
    let (panel, tile) = ctx.state().hits.iter().find_map(|(_, target)| match target {
        HitTarget::ToolbarTile { panel, tile_id, .. } if toolbar_tile_node_id(*panel, *tile_id) == req.target_node => Some((*panel, *tile_id)),
        _ => None,
    })?;
    Some(action_response(UiAction::ActivateTile { panel, tile }))
}
