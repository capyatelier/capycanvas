use accesskit::Role;
use ctk::a11y::focusable_node;
use ctk::{PointerPhase, Update, hash_key};
use ctk_scene::Rect;
use layer_ui::{
    ContactPhase, MessageId, NAVIGATOR_COMMANDS, NavigatorGeometry,
    UiAction,
};
use layer_ui_kit::components::charts::{
    paint_navigator_frame,
};
use layer_ui_kit::components::panel_layout::ListPanel;

use crate::a11y::NAVIGATOR_OVERVIEW_NODE_ID;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelModule, PanelPart, paint_panel_icon_button, PanelButtonOptions, PanelIcon,
};

pub use layer_ui_kit::components::charts::NavigatorOverviewSpec;

pub struct NavigatorPanel {
    overview_drag: Option<(ctk::PressId, Rect)>,
    pending_release_seq: Option<u64>,
    last_scale: f32,
}

fn nav_msg(phase: ContactPhase, rect: Rect, pos: [f32; 2]) -> AppIntent {
    AppIntent::from(UiAction::Navigator { phase, position: [pos[0] - rect.x, pos[1] - rect.y], viewport: [rect.width, rect.height] })
}

impl Default for NavigatorPanel { fn default() -> Self { Self::new() } }
impl NavigatorPanel {
    pub fn new() -> Self { Self { overview_drag: None, pending_release_seq: None, last_scale: 1.0 } }
}

impl PanelModule for NavigatorPanel {
    fn has_extra_interaction(&self) -> bool { self.overview_drag.is_some() || self.pending_release_seq.is_some() }


    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let (m, snapshot) = (ctx.theme.metrics, ctx.snapshot);
        let Some(panel) = ListPanel::Navigator.layout(ctx.fixed_body(body), &m) else { return };
        let overview_r = panel.content;
        let doc_size = super::panel_document_size(snapshot);
        let ov_part = PanelPart::NavigatorOverview;
        let overview_node = ctx.scoped_node(NAVIGATOR_OVERVIEW_NODE_ID);
        let ov_state = ctx.interaction_for(&ov_part, Some(overview_node));
        let geometry = NavigatorGeometry::new(&snapshot.camera, doc_size, [overview_r.width, overview_r.height]);
        let handoff = ctx.navigator_handoff.and_then(|handoff| {
            NavigatorGeometry::new(&snapshot.camera, handoff.document_size, [overview_r.width, overview_r.height])
                .map(|g| (handoff.texture_id, g))
        });
        let paper_fill = snapshot.gallery.active_paper_color.map_or(ctx.theme.palette.surface, ctk_scene::Color);
        let image = layer_ui_kit::components::charts::NavigatorImage {
            generation: ctx.navigator_generation, geometry, handoff, clip: ctx.visible_clip(), scale: self.last_scale,
            fallback_texture: ctx.document_stand_in_texture, paper_fill,
        };
        if let Some(overview) = paint_navigator_frame(&mut ctx.paint, ctx.theme, overview_r, ov_state, image) {
            ctx.output.navigator_overviews.push(overview);
        }
        let cursor = ctk::CursorRole::Handle { lifted: self.overview_drag.is_some() }.icon();
        if let Some(world) = ctx.push_part_cursor(overview_r, cursor, ov_part) {
            ctx.declare(None, overview_node, || {
                let title = snapshot.settings.localization.text(MessageId::NATIVE_COLOR_NAVIGATOR_OVERVIEW);
                focusable_node(Role::Canvas, "navigator-overview", title.as_ref(), world)
            });
        }
        ctx.record(ElementKind::CustomDrawing, overview_r, None);

        for (idx, (cmd, br)) in NAVIGATOR_COMMANDS.into_iter().zip(panel.navigator_buttons(&m)).enumerate() {
            let Some(command) = snapshot.commands.iter().find(|c| c.id == cmd) else { continue };
            let (enabled, selected) = (command.enabled, command.selected);
            let key = hash_key((1u8, idx));
            let Some(icon) = cmd.icon() else { continue };
            paint_panel_icon_button(ctx, br, key, UiAction::Invoke { command: cmd }, command.label.as_ref(), PanelButtonOptions {
                author_id: Some(&format!("navigator-{cmd:?}")), enabled, toggled: command.checkable.then_some(selected), ..Default::default()
            }, PanelIcon::Flat { icon, selected });
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => match event.phase {
                PointerPhase::Down => {
                    if let Some(PanelPart::NavigatorOverview) = part {
                        if self.overview_drag.is_some_and(|(press, _)| event.yields_to(press)) { return Update::consumed(); }
                        (self.overview_drag, self.pending_release_seq) = (Some((event.press_or_alloc(), hit_rect)), None);
                        return Update::intent(nav_msg(ContactPhase::Down, hit_rect, event.pos)).with_capture();
                    }
                    Update::ignored()
                }
                PointerPhase::Move => self.overview_drag.filter(|(press, _)| event.belongs_to(*press))
                    .map_or_else(Update::ignored, |(_, r)| Update::intent(nav_msg(ContactPhase::Move, r, event.pos))),
                PointerPhase::Up => self.overview_drag.take_if(|(press, _)| event.belongs_to(*press)).map_or_else(Update::ignored, |(_, r)| {
                    self.pending_release_seq = Some(ctx.alloc_action_seq());
                    Update::intent(nav_msg(ContactPhase::Up, r, event.pos)).with_release()
                }),
                PointerPhase::Cancel | PointerPhase::Leave => self.overview_drag.take_if(|(press, _)| event.belongs_to(*press)).map_or_else(Update::ignored, |_| {
                    self.pending_release_seq = None;
                    Update::intent(nav_msg(ContactPhase::Cancel, Rect::ZERO, [0.0, 0.0])).with_release()
                }),
            },

            PanelEvent::Reconcile { snapshot, scale } => {
                self.last_scale = scale.max(1.0);
                if self.pending_release_seq.is_some_and(|s| snapshot.acked_action_seq >= s) { self.pending_release_seq = None; }
                Update::ignored()
            }
            _ => Update::ignored(),
        }
    }
}
