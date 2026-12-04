use accesskit::Role;
use ctk::a11y::focusable_node;
use ctk::{Grid, PointerPhase, Span, Update, place};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    CommandId, ContactPhase, MessageId, NAVIGATOR_COMMANDS, NavigatorGeometry, Panel,
    PanelScrollMeasurement, UiAction,
};
use layer_ui_kit::components::charts::paint_navigator_frame;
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
}

impl NavigatorPanel {
    pub fn new() -> Self {
        Self { overview_drag: None, pending_release_seq: None }
    }

    pub(crate) fn has_extra_interaction(&self) -> bool {
        self.overview_drag.is_some() || self.pending_release_seq.is_some()
    }

    fn cancel_interaction(&mut self) -> Update<AppIntent> {
        self.pending_release_seq = None;
        if self.overview_drag.take().is_none() {
            return Update::ignored();
        }
        Update::intent(AppIntent::Ui(UiAction::Navigator {
            phase: ContactPhase::Cancel,
            position: [0.0, 0.0],
            viewport: [0.0, 0.0],
        }))
        .with_release()
    }
}

impl PanelModule for NavigatorPanel {
    fn panel(&self) -> Panel { Panel::Navigator }
    fn deps(&self) -> PanelDeps { PanelDeps::CAMERA.union(PanelDeps::DOCUMENT_TABS) }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let m = ctx.metrics;
        let fixed = m.spacing.panel_inset * 2.0 + m.spacing.sm + m.control_height;
        let overview_h = (ctx.inner_width * NavigatorGeometry::overview_aspect(ctx.doc_size)).round();
        (fixed + overview_h, Some(PanelScrollMeasurement { fixed_height: fixed, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT {
            return;
        }
        let m = ctx.theme.metrics;
        let pad = m.spacing.panel_inset;
        let ctrl_h = m.control_height;
        let overview_r = place(
            body,
            Span::inset(pad, MIN_OVERVIEW_SIZE),
            Span::Fill { before: pad, after: pad + ctrl_h + m.spacing.sm, min: MIN_OVERVIEW_SIZE },
        );

        let snapshot = ctx.snapshot;
        let doc_size = snapshot
            .document
            .tabs
            .iter()
            .find(|t| t.active)
            .or_else(|| snapshot.document.tabs.first())
            .map_or([2048, 1536], |t| [t.width, t.height]);
        let hole_rect = NavigatorGeometry::new(
            &snapshot.camera,
            doc_size,
            [overview_r.width, overview_r.height],
        )
        .map(|g| {
            Rect::new(overview_r.x + g.image.x, overview_r.y + g.image.y, g.image.width, g.image.height)
        });
        paint_navigator_frame(&mut ctx.paint, ctx.theme, overview_r, hole_rect);
        if let Some(img_r) = hole_rect {
            let world_clip = img_r.intersect(ctx.visible_clip);
            if !world_clip.is_empty() {
                let fg = snapshot.settings.palette.text.linear();
                ctx.navigator_overviews.push(NavigatorOverviewSpec {
                    overview_rect: overview_r,
                    clip_rect: world_clip,
                    opacity: if ctx.interactive() { 1.0 } else { 0.0 },
                    outline_linear: [fg[0], fg[1], fg[2]],
                });
            }
        }
        if ctx.push_part_cursor(overview_r, CursorIcon::Grab, PanelPart::NavigatorOverview).is_some()
        {
            ctx.declare(None, NAVIGATOR_OVERVIEW_NODE_ID, || {
                let title = snapshot
                    .settings
                    .localization
                    .text(MessageId::NATIVE_COLOR_NAVIGATOR_OVERVIEW);
                focusable_node(Role::Canvas, "navigator-overview", title.as_ref(), overview_r)
            });
        }
        ctx.record(ElementKind::CustomDrawing, overview_r, None);

        let buttons = Rect::new(overview_r.x, overview_r.max_y() + m.spacing.sm, overview_r.width, ctrl_h);
        let grid = Grid::new(NAVIGATOR_COMMANDS.len(), ctrl_h)
            .gap(m.spacing.sm, 0.0)
            .min_cell(MIN_BUTTON_WIDTH);
        for (idx, cmd) in NAVIGATOR_COMMANDS.iter().enumerate() {
            let br = grid.cell(buttons.width, idx).translate(buttons.x, buttons.y);
            let icon = command_icon(*cmd);
            let isz = (br.width.min(ctrl_h) - m.spacing.xl).clamp(m.icon.xs, m.icon.md);
            let action = UiAction::Invoke { command: *cmd };
            let state = ctx.interaction_for_action(&action, None);
            ctx.icon_button(ElementKind::Button, br, m.radius.control, icon, isz, state, false);
            ctx.push_action_hit(br, action);
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                let nav_msg = |phase, rect: Rect, pos: [f32; 2]| {
                    AppIntent::Ui(UiAction::Navigator {
                        phase,
                        position: [pos[0] - rect.x, pos[1] - rect.y],
                        viewport: [rect.width, rect.height],
                    })
                };
                match event.phase {
                    PointerPhase::Down => {
                        if let Some(PanelPart::NavigatorOverview) = part {
                            self.overview_drag = Some(hit_rect);
                            self.pending_release_seq = None;
                            return Update::intent(nav_msg(ContactPhase::Down, hit_rect, event.pos))
                                .with_capture();
                        }
                        handle_action_button_pointer(event, part)
                    }
                    PointerPhase::Move => self.overview_drag.map_or_else(Update::ignored, |r| {
                        Update::intent(nav_msg(ContactPhase::Move, r, event.pos))
                    }),
                    PointerPhase::Up => self.overview_drag.take().map_or_else(
                        Update::ignored,
                        |rect| {
                            self.pending_release_seq = Some(ctx.alloc_action_seq());
                            Update::intent(nav_msg(ContactPhase::Up, rect, event.pos))
                                .with_release()
                        },
                    ),
                    PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(),
                }
            }
            PanelEvent::Cancel => self.cancel_interaction(),
            PanelEvent::Reconcile { snapshot, .. } => {
                if self.pending_release_seq.is_some_and(|seq| snapshot.acked_action_seq >= seq) {
                    self.pending_release_seq = None;
                }
                Update::ignored()
            }
            PanelEvent::Scroll { .. }
            | PanelEvent::Key(_)
            | PanelEvent::Ime(_)
            | PanelEvent::FocusLost
            | PanelEvent::Host(_) => Update::ignored(),
        }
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
