use accesskit::{Action, ActionRequest, Node, NodeId, Role};
use ctk::a11y::{Region, TreeBuilder, ak_rect, labeled_button, set_click_enabled, toggled};
use ctk_scene::Rect;
use layer_ui::{CommandId, MessageId, UiAction, UiSnapshot};

use crate::hit::HitTarget;
use crate::host::{UiEventOutcome, WorkspaceHost};

use super::{
    ActionCtx, CANVAS_ACTION_BAR_NODE_ID, CANVAS_BAR_ITEM_BASE, CANVAS_CAMERA_NODE_ID,
    CANVAS_NOTICE_NODE_ID, CANVAS_NOTICE_TEXT_NODE_ID, CANVAS_STATUS_NODE_ID,
    CANVAS_VIEW_INFO_NODE_ID, DRAWING_CANVAS_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, EmitCtx,
    WORKSPACE_CONTAINER_NODE_ID, union_non_empty,
};

pub(super) struct CanvasRegion;

impl<'e, 'a> Region<EmitCtx<'e>, ActionCtx<'a>, UiEventOutcome> for CanvasRegion {
    fn emit(&self, ctx: &EmitCtx<'e>, tree: &mut TreeBuilder) {
        let bootstrap = layer_ui::bootstrap_view(&ctx.loc);
        let modal_open = ctx.host.pending_close_confirm().is_some()
            || ctx.host.workspace_close_recovery_open();
        emit_drawing_canvas(ctx, tree, bootstrap.drawing_canvas.as_ref(), modal_open);
        emit_view_info(ctx, tree);
        emit_canvas_bar_and_notice(ctx, tree);
        emit_host_status(ctx, tree);
    }

    fn action(&mut self, ctx: &mut ActionCtx<'a>, req: &ActionRequest) -> Option<UiEventOutcome> {
        apply_action(ctx.host, req)
    }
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
    ctx: &EmitCtx<'_>,
    tree: &mut TreeBuilder,
    label: &str,
    modal_open: bool,
) {
    let mut canvas = Node::new(Role::Pane);
    canvas.set_author_id("drawing-canvas");
    canvas.set_label(label);
    canvas.set_bounds(ctx.vp_rect);
    if modal_open {
        canvas.set_disabled();
    } else {
        canvas.add_action(Action::Focus);
    }
    tree.push_child(DRAWING_WORKSPACE_ROOT_NODE_ID, DRAWING_CANVAS_NODE_ID, canvas);
}

fn label_node(author_id: &str, text: &str, bounds: Rect) -> Node {
    let mut node = Node::new(Role::Label);
    node.set_author_id(author_id);
    node.set_value(text);
    node.set_label(text);
    node.set_bounds(ak_rect(bounds));
    node
}

fn emit_view_info(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder) {
    let view_info_rect = ctx.host.canvas_view_info_rect();
    let readout = camera_readout(ctx.snap);
    let view_info = labeled_button(
        "canvas-view-info",
        ctx.loc.text(MessageId::COMMAND_ZOOM).as_ref(),
        view_info_rect,
    );
    tree.push_child(WORKSPACE_CONTAINER_NODE_ID, CANVAS_VIEW_INFO_NODE_ID, view_info);
    tree.push_child(
        CANVAS_VIEW_INFO_NODE_ID,
        CANVAS_CAMERA_NODE_ID,
        label_node("canvas-camera", &readout, view_info_rect),
    );
}

fn emit_canvas_bar_and_notice(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder) {
    let host = ctx.host;
    let Some(snap) = ctx.snap else {
        return;
    };

    if snap.canvas_bar.is_some() {
        let mut bar_children = Vec::new();
        let mut bar_bounds = Rect::ZERO;
        let mut bar_seq = 0u64;
        for (rect, target) in host.hits().iter() {
            if let HitTarget::CanvasBarAction {
                author_id,
                label,
                enabled,
                checkable,
                selected,
                ..
            } = target
            {
                let bid = NodeId(CANVAS_BAR_ITEM_BASE + bar_seq);
                bar_seq += 1;
                let mut btn = Node::new(Role::Button);
                btn.set_author_id(author_id.as_str());
                btn.set_label(label.as_str());
                btn.set_bounds(ak_rect(*rect));
                if *checkable {
                    btn.set_toggled(toggled(*selected));
                }
                set_click_enabled(&mut btn, *enabled);
                if tree.push_node(bid, btn) {
                    bar_children.push(bid);
                    bar_bounds = union_non_empty(bar_bounds, *rect);
                }
            }
        }
        if !bar_children.is_empty() {
            let mut bar = Node::new(Role::Toolbar);
            bar.set_author_id("canvas-action-bar");
            bar.set_label("Canvas actions");
            bar.set_bounds(ak_rect(bar_bounds));
            bar.set_children(bar_children);
            tree.push_child(WORKSPACE_CONTAINER_NODE_ID, CANVAS_ACTION_BAR_NODE_ID, bar);
        }
    }

    if let Some(notice) = snap.host.notice.as_ref() {
        let banner_rect = host.host_banner_rect();
        let mut frame = Node::new(Role::Status);
        frame.set_author_id("canvas-notice");
        frame.set_label(notice.text.as_str());
        frame.set_bounds(ak_rect(banner_rect));
        tree.push_child(WORKSPACE_CONTAINER_NODE_ID, CANVAS_NOTICE_NODE_ID, frame);
        tree.push_child(
            CANVAS_NOTICE_NODE_ID,
            CANVAS_NOTICE_TEXT_NODE_ID,
            label_node("canvas-notice-text", notice.text.as_str(), banner_rect),
        );
    }
}

fn emit_host_status(ctx: &EmitCtx<'_>, tree: &mut TreeBuilder) {
    let Some(err) = ctx.snap.and_then(|s| s.host.host_error.as_deref()) else {
        return;
    };
    let banner_rect = ctx.host.host_banner_rect();
    tree.push_child(
        DRAWING_WORKSPACE_ROOT_NODE_ID,
        CANVAS_STATUS_NODE_ID,
        label_node("canvas-status", err, banner_rect),
    );
}

fn apply_action(host: &mut WorkspaceHost, req: &ActionRequest) -> Option<UiEventOutcome> {
    if req.action != Action::Click {
        return None;
    }
    let raw = req.target_node.0;

    if req.target_node == CANVAS_VIEW_INFO_NODE_ID {
        return Some(UiEventOutcome {
            actions: vec![UiAction::Invoke {
                command: CommandId::FitCanvas,
            }],
            consumed: true,
            needs_rebuild: true,
            ..UiEventOutcome::default()
        });
    }

    if (CANVAS_BAR_ITEM_BASE..CANVAS_BAR_ITEM_BASE + 100).contains(&raw) {
        let mut out = UiEventOutcome::default();
        let idx = (raw - CANVAS_BAR_ITEM_BASE) as usize;
        let hit = host
            .hits()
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
        if let Some((context, action, enabled)) = hit {
            if enabled {
                out.actions.push(UiAction::CanvasBarEdit {
                    context,
                    action: Box::new(action),
                });
                out.needs_rebuild = true;
                out.a11y_changed = true;
            }
            out.consumed = true;
        }
        return Some(out);
    }

    None
}
