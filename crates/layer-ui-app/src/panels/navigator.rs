use accesskit::{Action, Node, Role};
use ctk::a11y::ak_rect;
use ctk::{EventResponse, Grid, PointerEvent, PointerPhase, Span, place};
use ctk_scene::{DrawCmd, Rect};
use layer_ui::{
    CommandId, ContactPhase, MessageId, NAVIGATOR_COMMANDS, NavigatorGeometry, Panel,
    PanelScrollMeasurement, UiAction, UiSnapshot,
};

use crate::a11y::NAVIGATOR_OVERVIEW_NODE_ID;
use crate::inventory::ElementKind;
use crate::hit::HitTarget;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppMsg, PanelDeps, PanelEventCtx, PanelMeasureContext, PanelView, handle_action_button_pointer,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavigatorOverviewSpec {
    pub overview_rect: Rect,
    pub clip_rect: Rect,
    pub opacity: f32,
    pub outline_linear: [f32; 3],
}

pub struct NavigatorPanel {
    overview_drag: Option<Rect>,
    pending_release_seq: Option<u64>,
}

impl NavigatorPanel {
    pub fn new() -> Self {
        Self {
            overview_drag: None,
            pending_release_seq: None,
        }
    }
}

impl PanelView for NavigatorPanel {
    fn panel(&self) -> Panel {
        Panel::Navigator
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::CAMERA.union(PanelDeps::DOCUMENT_TABS)
    }

    fn has_extra_interaction(&self) -> bool {
        self.overview_drag.is_some() || self.pending_release_seq.is_some()
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let fixed = ctx.theme.spacing.panel_inset * 2.0 + ctx.theme.spacing.sm + ctx.theme.control_height;
        let overview_h = (ctx.inner_width * NavigatorGeometry::overview_aspect(ctx.doc_size)).round();
        (
            fixed + overview_h,
            Some(PanelScrollMeasurement {
                fixed_height: fixed,
                unit_height: 0.0,
            }),
        )
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_navigator_panel(ctx, body);
    }

    fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        hit: Option<&HitTarget>,
        ctx: &mut PanelEventCtx<'_>,
    ) -> EventResponse<AppMsg> {
        let nav_msg = |phase, rect: Rect, pos: [f32; 2]| {
            AppMsg::Ui(UiAction::Navigator {
                phase,
                position: [pos[0] - rect.x, pos[1] - rect.y],
                viewport: [rect.width, rect.height],
            })
        };
        match event.phase {
            PointerPhase::Down => {
                if let Some(HitTarget::NavigatorOverview { rect }) = hit {
                    self.overview_drag = Some(*rect);
                    self.pending_release_seq = None;
                    return EventResponse::consumed()
                        .with_msg(nav_msg(ContactPhase::Down, *rect, event.pos))
                        .with_capture();
                }
                handle_action_button_pointer(event, hit)
            }
            PointerPhase::Move => self.overview_drag.map_or_else(EventResponse::default, |rect| {
                EventResponse::consumed().with_msg(nav_msg(ContactPhase::Move, rect, event.pos))
            }),
            PointerPhase::Up => self.overview_drag.take().map_or_else(EventResponse::default, |rect| {
                self.pending_release_seq = Some(ctx.alloc_action_seq());
                EventResponse::action(nav_msg(ContactPhase::Up, rect, event.pos)).with_release()
            }),
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(ctx),
        }
    }

    fn cancel_interaction(&mut self, _ctx: &mut PanelEventCtx<'_>) -> EventResponse<AppMsg> {
        self.pending_release_seq = None;
        if self.overview_drag.take().is_none() {
            return EventResponse::default();
        }
        EventResponse::action(AppMsg::Ui(UiAction::Navigator {
            phase: ContactPhase::Cancel,
            position: [0.0, 0.0],
            viewport: [0.0, 0.0],
        }))
        .with_release()
    }

    fn reconcile(&mut self, snapshot: &UiSnapshot, _scale: f32) -> bool {
        if self.pending_release_seq.is_some_and(|seq| snapshot.acked_action_seq >= seq) {
            self.pending_release_seq = None;
        }
        false
    }
}

pub fn paint_navigator_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 32.0 || body.height < 40.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.spacing.panel_inset;
    let ctrl_h = theme.control_height;
    let overview_r = place(body, Span::inset(pad, 24.0), Span::Fill { before: pad, after: pad + ctrl_h + theme.spacing.sm, min: 24.0 });

    ctx.bordered_quad(overview_r, theme.radius.control, ctx.colors.control_fill.0, ctx.colors.border.0, theme.border.standard, ctx.tx, ctx.clip);
    let doc_size = ctx
        .snapshot
        .document
        .tabs
        .iter()
        .find(|t| t.active)
        .or_else(|| ctx.snapshot.document.tabs.first())
        .map(|t| [t.width, t.height])
        .unwrap_or([2048, 1536]);
    if let Some(geom) = NavigatorGeometry::new(&ctx.snapshot.camera, doc_size, [overview_r.width, overview_r.height]) {
        let img_r = Rect::new(overview_r.x + geom.image.x, overview_r.y + geom.image.y, geom.image.width, geom.image.height);
        ctx.out.list.push(DrawCmd::PunchHole { rect: img_r, transform: ctx.tx, clip: Some(ctx.clip), effect: ctx.effect });
        let world_clip = img_r.intersect(ctx.visible_clip);
        if !world_clip.is_empty() {
            let fg = ctx.snapshot.settings.palette.text.linear();
            ctx.navigator_overviews.push(NavigatorOverviewSpec {
                overview_rect: overview_r,
                clip_rect: world_clip,
                opacity: if ctx.interactive { 1.0 } else { 0.0 },
                outline_linear: [fg[0], fg[1], fg[2]],
            });
        }
    }
    if ctx.interactive {
        ctx.out.hits.push(overview_r, true, None, HitTarget::NavigatorOverview { rect: overview_r });
        let snapshot = ctx.snapshot;
        ctx.declare(None, NAVIGATOR_OVERVIEW_NODE_ID, || {
            let mut nav = Node::new(Role::Canvas);
            nav.set_author_id("navigator-overview");
            nav.set_label(snapshot.settings.localization.text(MessageId::NATIVE_COLOR_NAVIGATOR_OVERVIEW).as_ref());
            nav.set_bounds(ak_rect(overview_r));
            nav.add_action(Action::Focus);
            nav
        });
    }
    ctx.record(ElementKind::CustomDrawing, overview_r, None);

    let buttons = Rect::new(overview_r.x, overview_r.max_y() + theme.spacing.sm, overview_r.width, ctrl_h);
    let grid = Grid::new(NAVIGATOR_COMMANDS.len(), ctrl_h).gap(theme.spacing.sm, 0.0).min_cell(16.0);
    for (idx, cmd) in NAVIGATOR_COMMANDS.iter().enumerate() {
        let br = grid.cell(buttons.width, idx).translate(buttons.x, buttons.y);
        ctx.quad(br, theme.radius.control, ctx.colors.control_fill.0, ctx.tx, ctx.clip);
        let icon = command_icon(*cmd);
        let isz = (br.width.min(ctrl_h) - theme.spacing.xl).clamp(theme.icon.xs, theme.icon.md);
        let ir = place(br, Span::Center { size: isz }, Span::Center { size: isz });
        ctx.icon(ir, icon, ctx.colors.text.0, ctx.tx, ctx.clip);
        ctx.record(ElementKind::Button, br, None);
        ctx.record(ElementKind::Icon, ir, Some(icon));
        ctx.push_action_hit(br, UiAction::Invoke { command: *cmd });
    }
}

fn command_icon(command: CommandId) -> &'static str {
    match command {
        CommandId::ZoomOut => "minus",
        CommandId::ZoomIn => "plus",
        CommandId::RotateLeft => "rotate-left",
        CommandId::RotateRight => "rotate-right",
        CommandId::FlipHorizontal => "flip-horizontal",
        CommandId::FlipVertical => "flip-vertical",
        _ => "brush",
    }
}
