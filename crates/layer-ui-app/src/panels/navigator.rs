use layer_ui::{
    CommandId, ContactPhase, NAVIGATOR_COMMANDS, NavigatorGeometry, Panel, PanelScrollMeasurement,
    UiAction, UiSnapshot,
};
use ctk_scene::{DrawCmd, Rect};
use ctk::{EventResponse, PointerEvent, PointerPhase};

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
        let fixed = ctx.theme.panel_content_inset * 2.0 + ctx.theme.gap_sm + ctx.theme.control_height;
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
    let pad = theme.panel_content_inset;
    let inner_w = (body.width - pad * 2.0).max(24.0);
    let ctrl_h = theme.control_height;
    let overview_h = (body.height - pad * 2.0 - ctrl_h - theme.gap_sm).max(24.0);
    let overview_r = Rect::new(body.x + pad, body.y + pad, inner_w, overview_h);

    ctx.bordered_quad(overview_r, theme.control_radius, ctx.colors.control_fill, ctx.colors.border, theme.border_standard, ctx.tx, ctx.clip);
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
        ctx.list.push(DrawCmd::PunchHole { rect: img_r, transform: ctx.tx, clip: Some(ctx.clip), effect: ctx.effect });
        let world_overview = overview_r.translate(ctx.translation[0], ctx.translation[1]);
        let world_clip = img_r
            .translate(ctx.translation[0], ctx.translation[1])
            .intersect(ctx.visible_clip.translate(ctx.translation[0], ctx.translation[1]));
        if !world_clip.is_empty() {
            let fg = ctx.snapshot.settings.palette.text.linear();
            ctx.navigator_overviews.push(NavigatorOverviewSpec {
                overview_rect: world_overview,
                clip_rect: world_clip,
                opacity: if ctx.interactive { 1.0 } else { 0.0 },
                outline_linear: [fg[0], fg[1], fg[2]],
            });
        }
    }
    if ctx.interactive {
        let world = overview_r.translate(ctx.translation[0], ctx.translation[1]);
        ctx.hits.push(world, true, None, HitTarget::NavigatorOverview { rect: world });
    }
    ctx.record(ElementKind::CustomDrawing, overview_r, None);

    let ctrl_y = overview_r.max_y() + theme.gap_sm;
    let gap = theme.gap_sm;
    let count = NAVIGATOR_COMMANDS.len();
    let btn_w = ((inner_w - gap * (count - 1) as f32) / count as f32).max(16.0);
    for (idx, cmd) in NAVIGATOR_COMMANDS.iter().enumerate() {
        let br = Rect::new(body.x + pad + idx as f32 * (btn_w + gap), ctrl_y, btn_w, ctrl_h);
        ctx.quad(br, theme.control_radius, ctx.colors.control_fill, ctx.tx, ctx.clip);
        let icon = command_icon(*cmd);
        let isz = (btn_w.min(ctrl_h) - theme.gap_xl).clamp(theme.icon_xs, theme.icon_md);
        let ir = Rect::new(br.x + (br.width - isz) * 0.5, br.y + (br.height - isz) * 0.5, isz, isz);
        ctx.icon(ir, icon, ctx.colors.text, ctx.tx, ctx.clip);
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
