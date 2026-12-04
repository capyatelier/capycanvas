use accesskit::{Action, ActionRequest, Role};
use ctk::Update;
use ctk::a11y::{TreeBuilder, index_in_range, labeled_button, labeled_node, viewport_ak_rect};
use layer_ui::{CommandId, MessageId, UiAction, UiSnapshot};

use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx};
use crate::overlays::OverlayPart;
use crate::panels::AppIntent;

use super::{
    CANVAS_BAR_ITEM_BASE, CANVAS_CAMERA_NODE_ID, CANVAS_VIEW_INFO_NODE_ID, DRAWING_CANVAS_NODE_ID,
    DRAWING_WORKSPACE_ROOT_NODE_ID, WORKSPACE_CONTAINER_NODE_ID, label_node,
};

pub(crate) fn emit(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    let bootstrap = layer_ui::bootstrap_view(ctx.loc());
    let modal_open = state.pending_close_confirm().is_some() || state.workspace_close_recovery_open;
    let mut canvas = labeled_node(Role::Pane, "drawing-canvas", bootstrap.drawing_canvas.as_ref(), None);
    canvas.set_bounds(viewport_ak_rect(state.last_viewport));
    if modal_open {
        canvas.set_disabled();
    } else {
        canvas.add_action(Action::Focus);
    }
    tree.push_child(DRAWING_WORKSPACE_ROOT_NODE_ID, DRAWING_CANVAS_NODE_ID, canvas);

    let view_info_rect = state.canvas_view_info_rect();
    let readout = camera_readout(state.snapshot.as_deref());
    let view_info = labeled_button(
        "canvas-view-info",
        ctx.loc().text(MessageId::COMMAND_ZOOM).as_ref(),
        view_info_rect,
    );
    tree.push_child(WORKSPACE_CONTAINER_NODE_ID, CANVAS_VIEW_INFO_NODE_ID, view_info);
    tree.push_child(
        CANVAS_VIEW_INFO_NODE_ID,
        CANVAS_CAMERA_NODE_ID,
        label_node("canvas-camera", &readout, view_info_rect),
    );
}

const POLICY_PERCENT_SCALE: f32 = 100.0;

fn camera_readout(snap: Option<&UiSnapshot>) -> String {
    let Some(snap) = snap else { return "100% · 0°".to_owned() };
    let zoom_pct = (snap.camera.zoom * POLICY_PERCENT_SCALE).round() as i32;
    let deg = snap.camera.rotation.to_degrees().round() as i32;
    format!("{zoom_pct}% · {deg}°")
}

pub(crate) fn action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.action != Action::Click {
        return None;
    }
    if req.target_node == CANVAS_VIEW_INFO_NODE_ID {
        return Some(Update::intent(AppIntent::Ui(UiAction::Invoke { command: CommandId::FitCanvas })));
    }
    let idx = index_in_range(req.target_node, CANVAS_BAR_ITEM_BASE, 100)?;
    let state = ctx.state();
    let hit = state
        .hits
        .iter()
        .filter_map(|(_, hit)| match state.parts.resolve_canvas(*hit) {
            Some(OverlayPart::CanvasBarAction { context, action, enabled }) => {
                Some((context, action, enabled))
            }
            _ => None,
        })
        .nth(idx);
    let mut upd = Update::ignored();
    if let Some((context, action, enabled)) = hit {
        if enabled {
            upd.intents.push(AppIntent::Ui(UiAction::CanvasBarEdit {
                context,
                action: Box::new(action),
            }));
        }
        upd.consumed = true;
    }
    Some(upd)
}
