use accesskit::{Action, ActionRequest, Role};
use ctk::Update;
use ctk::a11y::{TreeBuilder, labeled_button, labeled_node, viewport_ak_rect};
use ctk_scene::Rect;
use layer_ui::{CommandId, MessageId, ResolvedLayout, UiAction, UiSnapshot};
use layer_ui_kit::metrics::overlay as om;

use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx};
use crate::panels::AppIntent;

use super::{
    CANVAS_CAMERA_NODE_ID, CANVAS_VIEW_INFO_NODE_ID, DRAWING_CANVAS_NODE_ID,
    DRAWING_WORKSPACE_ROOT_NODE_ID, WORKSPACE_CONTAINER_NODE_ID, label_node,
};

const POLICY_PERCENT_SCALE: f32 = 100.0;
const POLICY_PERCENT_DEFAULT: i32 = 100;

pub(crate) fn canvas_view_info_rect_for(resolved: Option<&ResolvedLayout>, viewport: [f32; 2]) -> Rect {
    let (w, h) = (om::CAMERA_BADGE_WIDTH, om::CAMERA_BADGE_HEIGHT);
    if let Some(s) = resolved.map(|r| r.status)
        && s.width >= om::CAMERA_BADGE_STATUS_MIN_WIDTH
        && s.height >= om::CAMERA_BADGE_STATUS_MIN_HEIGHT
    {
        let (bw, bh) = (w.min(s.width), h.min(s.height));
        return Rect::new(
            (s.x + s.width - bw - om::CAMERA_BADGE_STATUS_INSET_X).max(s.x),
            (s.y + s.height - bh - om::CAMERA_BADGE_STATUS_INSET_Y).max(s.y),
            bw,
            bh,
        );
    }
    let i = om::CAMERA_BADGE_VIEWPORT_INSET;
    Rect::new(
        (viewport[0] - w - i).max(0.0),
        (viewport[1] - h - i).max(0.0),
        w.min(viewport[0]),
        h.min(viewport[1]),
    )
}

pub(crate) fn emit(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let (state, bootstrap) = (ctx.state(), layer_ui::bootstrap_view(ctx.loc()));
    let modal_open = state.pending_close_confirm().is_some() || state.workspace_close_recovery_open;
    let mut canvas = labeled_node(Role::Pane, "drawing-canvas", bootstrap.drawing_canvas.as_ref(), None);
    canvas.set_bounds(viewport_ak_rect(state.last_viewport));
    if modal_open { canvas.set_disabled(); } else { canvas.add_action(Action::Focus); }
    tree.push_child(DRAWING_WORKSPACE_ROOT_NODE_ID, DRAWING_CANVAS_NODE_ID, canvas);

    let r = state.canvas_view_info_rect();
    let zoom_lbl = ctx.loc().text(MessageId::COMMAND_ZOOM);
    let btn = labeled_button("canvas-view-info", zoom_lbl.as_ref(), r);
    tree.push_child(WORKSPACE_CONTAINER_NODE_ID, CANVAS_VIEW_INFO_NODE_ID, btn);
    let readout = camera_readout(state.snapshot.as_deref());
    let cam = label_node("canvas-camera", &readout, r);
    tree.push_child(CANVAS_VIEW_INFO_NODE_ID, CANVAS_CAMERA_NODE_ID, cam);
}

pub(crate) fn camera_readout_key(snap: Option<&UiSnapshot>) -> (i32, i32) {
    let Some(s) = snap else { return (POLICY_PERCENT_DEFAULT, 0) };
    (
        (s.camera.zoom * POLICY_PERCENT_SCALE).round() as i32,
        s.camera.rotation.to_degrees().round() as i32,
    )
}

pub(crate) fn camera_readout(snap: Option<&UiSnapshot>) -> String {
    let (z, deg) = camera_readout_key(snap);
    format!("{z}% · {deg}°")
}

pub(crate) fn action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.action != Action::Click { return None; }
    if req.target_node == CANVAS_VIEW_INFO_NODE_ID {
        return Some(Update::intent(AppIntent::Ui(UiAction::Invoke { command: CommandId::FitCanvas })));
    }
    let state = ctx.state();
    state.hits.iter().find_map(|(_, hit)| state.parts.with_canvas(*hit, |part| {
        (part.canvas_node() == Some(req.target_node)).then(|| {
            crate::overlays::canvas_part_intent(state, part, *hit).map_or_else(Update::consumed, Update::intent)
        })
    }).flatten())
}
