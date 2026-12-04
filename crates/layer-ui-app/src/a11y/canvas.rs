use accesskit::{Action, ActionRequest, Node, Role};
use ctk::EventResponse;
use ctk::a11y::{TreeBuilder, labeled_button};
use layer_ui::{CommandId, MessageId, UiAction, UiSnapshot};

use crate::hit::{ComponentKey, HitTarget};
use crate::host::{CapyCtx, CapyEventCtx};
use crate::panels::AppMsg;

use super::{
    CANVAS_BAR_ITEM_BASE, CANVAS_CAMERA_NODE_ID, CANVAS_VIEW_INFO_NODE_ID, DRAWING_CANVAS_NODE_ID,
    DRAWING_WORKSPACE_ROOT_NODE_ID, WORKSPACE_CONTAINER_NODE_ID, label_node, vp_ak_rect,
};

pub(crate) fn emit(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    let bootstrap = layer_ui::bootstrap_view(ctx.loc());
    let modal_open =
        state.pending_close_confirm().is_some() || state.workspace_close_recovery_open;
    emit_drawing_canvas(ctx, tree, bootstrap.drawing_canvas.as_ref(), modal_open);
    emit_view_info(ctx, tree);
}

fn camera_readout(snap: Option<&UiSnapshot>) -> String {
    let Some(snap) = snap else {
        return "100% · 0°".to_owned();
    };
    let zoom_pct = (snap.camera.zoom * 100.0).round() as i32;
    let rot_deg = snap.camera.rotation.to_degrees().round() as i32;
    format!("{zoom_pct}% · {rot_deg}°")
}

fn emit_drawing_canvas(
    ctx: &CapyCtx<'_>,
    tree: &mut TreeBuilder<ComponentKey>,
    label: &str,
    modal_open: bool,
) {
    let mut canvas = Node::new(Role::Pane);
    canvas.set_author_id("drawing-canvas");
    canvas.set_label(label);
    canvas.set_bounds(vp_ak_rect(ctx.state().last_viewport));
    if modal_open {
        canvas.set_disabled();
    } else {
        canvas.add_action(Action::Focus);
    }
    tree.push_child(DRAWING_WORKSPACE_ROOT_NODE_ID, DRAWING_CANVAS_NODE_ID, canvas);
}

fn emit_view_info(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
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

pub(crate) fn action(
    ctx: &mut CapyEventCtx<'_>,
    req: &ActionRequest,
) -> Option<EventResponse<AppMsg>> {
    if req.action != Action::Click {
        return None;
    }
    let raw = req.target_node.0;

    if req.target_node == CANVAS_VIEW_INFO_NODE_ID {
        return Some(EventResponse::action(AppMsg::Ui(UiAction::Invoke {
            command: CommandId::FitCanvas,
        })));
    }

    if (CANVAS_BAR_ITEM_BASE..CANVAS_BAR_ITEM_BASE + 100).contains(&raw) {
        let idx = (raw - CANVAS_BAR_ITEM_BASE) as usize;
        let hit = ctx
            .state()
            .hits
            .iter()
            .filter_map(|(_, t)| match t {
                HitTarget::CanvasBarAction {
                    context,
                    action,
                    enabled,
                    ..
                } => Some((*context, action.clone(), *enabled)),
                _ => None,
            })
            .nth(idx);
        let mut resp = EventResponse::default();
        if let Some((context, action, enabled)) = hit {
            if enabled {
                resp.messages.push(AppMsg::Ui(UiAction::CanvasBarEdit {
                    context,
                    action: Box::new(action),
                }));
                resp.needs_rebuild = true;
                resp.a11y_changed = true;
            }
            resp.consumed = true;
        }
        return Some(resp);
    }

    None
}
