use ctk::{Span, place};
use ctk_scene::Rect;
use layer_ui_kit::components::charts::{paint_stats_panel, stats_content_height};
use layer_ui_kit::metrics::stats::*;

use crate::panel_ctx::PanelContentContext;

pub(super) fn paint(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return; }
    let m = ctx.theme.metrics;
    let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
    let viewport = place(body, inset, inset);
    let loc = &ctx.snapshot.settings.localization;
    let stats_opt = ctx.snapshot.stats.as_ref().as_ref();
    let content_h = stats_content_height(stats_opt, &m).max(viewport.height);

    ctx.with_scroll(viewport, content_h, |ctx, _| {
        let (scroll, clip) = (ctx.paint.scroll_y(), ctx.visible_clip());
        let record = crate::inventory::PanelInventory::recorder(ctx.output.inventory.as_mut(), scroll, clip);
        paint_stats_panel(&mut ctx.paint, ctx.theme, viewport, stats_opt, loc, ctx.a11y_parent, record);
    });
}
