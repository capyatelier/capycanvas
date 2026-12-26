use accesskit::{Action, ActionRequest, Role};
use ctk::Update;
use ctk::a11y::{TreeBuilder, labeled_node, viewport_ak_rect};
use layer_ui::UiSnapshot;

use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx};
use crate::panels::AppIntent;

use super::{
    CANVAS_VIEW_INFO_NODE_ID, DRAWING_CANVAS_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID,
};

const POLICY_PERCENT_SCALE: f32 = 100.0;
const POLICY_PERCENT_DEFAULT: i32 = 100;

pub(crate) fn emit(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let (state, bootstrap) = (ctx.state(), layer_ui::bootstrap_view(ctx.loc()));
    let modal_open = state.pending_close_confirm().is_some() || state.workspace_close_recovery_open || state.session_recovery.is_some();
    let mut canvas = labeled_node(Role::Pane, "drawing-canvas", bootstrap.drawing_canvas.as_ref(), None);
    canvas.set_bounds(viewport_ak_rect(state.last_viewport));
    if modal_open { canvas.set_disabled(); } else { canvas.add_action(Action::Focus); }
    if state.snapshot.as_deref().is_some_and(|s| s.brush_loading.is_some() || !s.workspace_ready)
        || state.launch.covers()
        || state.screen_switch.is_animating()
        || state.pending_open().is_some()
    {
        canvas.set_busy();
    }
    tree.push_child(DRAWING_WORKSPACE_ROOT_NODE_ID, DRAWING_CANVAS_NODE_ID, canvas);

}

pub(crate) fn camera_readout_key(snap: Option<&UiSnapshot>) -> (i32, i32) {
    let Some(s) = snap else { return (POLICY_PERCENT_DEFAULT, 0) };
    (
        (s.camera.zoom * POLICY_PERCENT_SCALE).round() as i32,
        s.camera.rotation.to_degrees().round() as i32,
    )
}

pub(crate) fn format_camera_readout(z: i32, deg: i32) -> String {
    format!("{z}% · {deg}°")
}

pub(crate) fn action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.action != Action::Click { return None; }
    if req.target_node == CANVAS_VIEW_INFO_NODE_ID {
        crate::targets::target_rect(ctx.state(), ctx.layout(), crate::TargetQuery::CanvasViewInfo)?;
        return Some(ctx.state_mut().workspace.zoom.toggle());
    }
    let layout = ctx.layout_arc();
    if let Some(part) = layout.hits.iter().find_map(|(_, hit)| layout.parts.workspace(*hit).filter(|part| crate::zoom::node(*part) == Some(req.target_node))) {
        let snap = ctx.state().snapshot.clone()?;
        return Some(ctx.state_mut().workspace.zoom.activate(part, &snap).unwrap_or_else(Update::consumed));
    }
    crate::overlays::overlay_click(ctx, req.target_node)
}
