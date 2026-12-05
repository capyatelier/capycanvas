use ctk::{ScrollAreaKey, ScrollView, Span, Update, place};
use ctk_scene::Rect;
use layer_ui::PanelScrollMeasurement;
use layer_ui_kit::components::charts::{StatsRecord, paint_stats_panel, stats_content_height};
use layer_ui_kit::metrics::stats::*;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

pub struct StatsPanel {
    pub(crate) scroll: ScrollView,
}

impl StatsPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self { Self { scroll: ScrollView::new(scroll_key) } }
}

impl PanelModule for StatsPanel {

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let h = ctx.metrics.spacing.panel_inset * 2.0 + stats_content_height(ctx.snapshot.stats.as_ref().as_ref(), ctx.metrics);
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return; }
        let m = ctx.theme.metrics;
        let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
        let viewport = place(body, inset, inset);
        let loc = &ctx.snapshot.settings.localization;
        let stats_opt = ctx.snapshot.stats.as_ref().as_ref();
        let content_h = stats_content_height(stats_opt, &m).max(viewport.height);

        ctx.with_scroll(viewport, content_h, |ctx, _| {
            let (scroll, clip) = (ctx.paint.scroll_y(), ctx.visible_clip());
            let mut inventory = ctx.inventory.as_deref_mut();
            paint_stats_panel(&mut ctx.paint, ctx.theme, viewport, stats_opt, loc, |rect, item| {
                let (kind, text) = match item {
                    StatsRecord::Text(text) => (ElementKind::TextRun, Some(text)),
                    StatsRecord::Drawing => (ElementKind::CustomDrawing, None),
                    StatsRecord::Button => (ElementKind::Button, None),
                };
                if let Some(inv) = inventory.as_deref_mut() { inv.record_visible(kind, rect, text, scroll, clip); }
            });
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}
