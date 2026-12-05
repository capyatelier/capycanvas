use accesskit::Role;
use ctk::a11y::focusable_node;
use ctk::{Grid, Interaction, PointerPhase, Span, Update, hash_key, place};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    CommandId, ContactPhase, MessageId, NAVIGATOR_COMMANDS, NavigatorGeometry, Panel,
    PanelScrollMeasurement, UiAction,
};
use layer_ui_kit::components::charts::{
    paint_flat_icon_button, paint_navigator_frame, snap_rect_inward,
};
use layer_ui_kit::metrics::navigator::*;

use crate::a11y::NAVIGATOR_OVERVIEW_NODE_ID;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    handle_action_button_pointer,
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
    last_scale: f32,
}

fn nav_msg(phase: ContactPhase, rect: Rect, pos: [f32; 2]) -> AppIntent {
    AppIntent::Ui(UiAction::Navigator { phase, position: [pos[0] - rect.x, pos[1] - rect.y], viewport: [rect.width, rect.height] })
}

impl Default for NavigatorPanel { fn default() -> Self { Self::new() } }
impl NavigatorPanel {
    pub fn new() -> Self { Self { overview_drag: None, pending_release_seq: None, last_scale: 1.0 } }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.overview_drag.is_some() || self.pending_release_seq.is_some() }

    fn cancel_interaction(&mut self) -> Update<AppIntent> {
        self.pending_release_seq = None;
        if self.overview_drag.take().is_none() { return Update::ignored(); }
        Update::intent(nav_msg(ContactPhase::Cancel, Rect::ZERO, [0.0, 0.0])).with_release()
    }
}

impl PanelModule for NavigatorPanel {
    fn panel(&self) -> Panel { Panel::Navigator }
    fn deps(&self) -> PanelDeps { PanelDeps::CAMERA.union(PanelDeps::DOCUMENT_TABS).union(PanelDeps::COMMANDS) }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let m = ctx.metrics;
        let fixed = m.spacing.panel_inset * 2.0 + m.spacing.sm + m.control_height;
        let overview_h = (ctx.inner_width * NavigatorGeometry::overview_aspect(ctx.doc_size)).round();
        (fixed + overview_h, Some(PanelScrollMeasurement { fixed_height: fixed, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return; }
        let (m, snapshot) = (ctx.theme.metrics, ctx.snapshot);
        let (pad, ctrl_h) = (m.spacing.panel_inset, m.control_height);
        let overview_r = place(body, Span::inset(pad, MIN_OVERVIEW_SIZE), Span::Fill { before: pad, after: pad + ctrl_h + m.spacing.sm, min: MIN_OVERVIEW_SIZE });
        let doc_size = snapshot.document.tabs.iter().find(|t| t.active).or_else(|| snapshot.document.tabs.first()).map_or([2048, 1536], |t| [t.width, t.height]);
        let hole_rect = NavigatorGeometry::new(&snapshot.camera, doc_size, [overview_r.width, overview_r.height])
            .map(|g| snap_rect_inward(Rect::new(overview_r.x + g.image.x, overview_r.y + g.image.y, g.image.width, g.image.height), self.last_scale));
        let ov_part = PanelPart::NavigatorOverview;
        let ov_state = ctx.interaction_for(&ov_part, Some(NAVIGATOR_OVERVIEW_NODE_ID));
        paint_navigator_frame(&mut ctx.paint, ctx.theme, overview_r, ov_state);
        if let Some(img_r) = hole_rect {
            let clip_rect = img_r.intersect(ctx.visible_clip);
            if !clip_rect.is_empty() {
                let fg = snapshot.settings.palette.text.linear();
                ctx.paint.punch_hole(clip_rect);
                ctx.navigator_overviews.push(NavigatorOverviewSpec {
                    overview_rect: overview_r, clip_rect,
                    opacity: if ctx.interactive() { 1.0 } else { 0.0 },
                    outline_linear: [fg[0], fg[1], fg[2]],
                });
            }
        }
        let cursor = if self.overview_drag.is_some() { CursorIcon::Grabbing } else { CursorIcon::Grab };
        if ctx.push_part_cursor(overview_r, cursor, ov_part).is_some() {
            ctx.declare(None, NAVIGATOR_OVERVIEW_NODE_ID, || {
                let title = snapshot.settings.localization.text(MessageId::NATIVE_COLOR_NAVIGATOR_OVERVIEW);
                focusable_node(Role::Canvas, "navigator-overview", title.as_ref(), overview_r)
            });
        }
        ctx.record(ElementKind::CustomDrawing, overview_r, None);

        let buttons = Rect::new(overview_r.x, overview_r.max_y() + m.spacing.sm, overview_r.width, ctrl_h);
        let grid = Grid::new(NAVIGATOR_COMMANDS.len(), ctrl_h).gap(m.spacing.xs, 0.0).min_cell(MIN_BUTTON_WIDTH);
        for (idx, cmd) in NAVIGATOR_COMMANDS.into_iter().enumerate() {
            let cell = grid.cell(buttons.width, idx).translate(buttons.x, buttons.y);
            let br = place(cell, Span::Center { size: ctrl_h.min(cell.width) }, Span::Center { size: ctrl_h });
            let cs = snapshot.commands.iter().find(|c| c.id == cmd);
            let (enabled, selected) = (cs.is_none_or(|c| c.enabled), cs.is_some_and(|c| c.selected));
            let key = hash_key((1u8, idx));
            let st = ctx.action_state(key, enabled).with(Interaction::SELECTED, selected);
            let icon = command_icon(cmd);
            paint_flat_icon_button(&mut ctx.paint, ctx.theme, br, icon, m.icon.md, st);
            ctx.record(ElementKind::Button, br, Some(icon));
            ctx.record(ElementKind::Icon, br, Some(icon));
            if enabled { ctx.push_action_hit(br, key, UiAction::Invoke { command: cmd }); }
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => match event.phase {
                PointerPhase::Down => {
                    if let Some(PanelPart::NavigatorOverview) = part {
                        (self.overview_drag, self.pending_release_seq) = (Some(hit_rect), None);
                        return Update::intent(nav_msg(ContactPhase::Down, hit_rect, event.pos)).with_capture();
                    }
                    handle_action_button_pointer(event, part)
                }
                PointerPhase::Move => self.overview_drag.map_or_else(Update::ignored, |r| Update::intent(nav_msg(ContactPhase::Move, r, event.pos))),
                PointerPhase::Up => self.overview_drag.take().map_or_else(Update::ignored, |r| {
                    self.pending_release_seq = Some(ctx.alloc_action_seq());
                    Update::intent(nav_msg(ContactPhase::Up, r, event.pos)).with_release()
                }),
                PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(),
            },
            PanelEvent::Cancel => self.cancel_interaction(),
            PanelEvent::Reconcile { snapshot, scale } => {
                self.last_scale = scale.max(1.0);
                if self.pending_release_seq.is_some_and(|s| snapshot.acked_action_seq >= s) { self.pending_release_seq = None; }
                Update::ignored()
            }
            _ => Update::ignored(),
        }
    }
}

fn command_icon(command: CommandId) -> &'static str {
    const FALLBACK: &str = "brush";
    command.icon().unwrap_or(FALLBACK)
}
