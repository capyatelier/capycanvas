use accesskit::{Action, ActionRequest};
use ctk::EventResponse;
use layer_ui::{
    Localizer, ToolVariant, ToolbarControl, UiAction, UiSnapshot, tool_choice_localized,
};

use crate::hit::HitTarget;
use crate::host::CapyEventCtx;
use crate::panels::AppMsg;

use super::{maybe_action_response, toolbar_tile_node_id};

pub(crate) fn toolbar_tile_label(control: ToolbarControl, snap: &UiSnapshot, loc: &Localizer) -> String {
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

pub(crate) fn action(
    ctx: &mut CapyEventCtx<'_>,
    req: &ActionRequest,
) -> Option<EventResponse<AppMsg>> {
    if req.action != Action::Click {
        return None;
    }
    let (panel, tile) = ctx.state().hits.iter().find_map(|(_, target)| match target {
        HitTarget::ToolbarTile { panel, tile_id, .. }
            if toolbar_tile_node_id(*panel, *tile_id) == req.target_node =>
        {
            Some((*panel, *tile_id))
        }
        _ => None,
    })?;
    Some(maybe_action_response(Some(UiAction::ActivateTile { panel, tile })))
}
