use ctk::{Interaction, ScrollAreaKey, ScrollView, Span, Update, place};
use ctk_scene::Rect;
use layer_ui::{MessageId, Panel, PanelScrollMeasurement};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::charts::{
    STATS_SECTION_HEADER_HEIGHT, paint_stats_memory_bar, paint_stats_metric_row,
    paint_stats_metrics_and_plot, paint_stats_section_header, stats_content_height,
};
use layer_ui_kit::metrics::panel::SEPARATOR_STEP;
use layer_ui_kit::metrics::stats::*;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

pub struct StatsPanel {
    pub(crate) scroll: ScrollView<AppIntent>,
}

impl StatsPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self { Self { scroll: ScrollView::new(scroll_key) } }
}

impl PanelModule for StatsPanel {
    fn panel(&self) -> Panel { Panel::Stats }
    fn deps(&self) -> PanelDeps { PanelDeps::STATS }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let h = ctx.metrics.spacing.panel_inset * 2.0 + stats_content_height(ctx.snapshot.stats.as_ref().as_ref(), ctx.metrics);
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return; }
        let m = ctx.theme.metrics;
        let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
        let viewport = place(body, inset, inset);
        let (inner_w, loc) = (viewport.width, &ctx.snapshot.settings.localization);
        let stats_opt = ctx.snapshot.stats.as_ref().as_ref();
        let content_h = stats_content_height(stats_opt, &m).max(viewport.height);

        ctx.with_scroll(viewport, content_h, |ctx, _| {
            let full = |y: f32, h: f32| Rect::new(viewport.x, y, inner_w, h);
            let (mut y, plot_r, records) = paint_stats_metrics_and_plot(&mut ctx.paint, ctx.theme, viewport.x, viewport.y, inner_w, stats_opt);
            if let Some(pr) = plot_r { ctx.record(ElementKind::CustomDrawing, pr, None); }
            for (r, v) in records { ctx.record(ElementKind::TextRun, r, Some(v.as_str())); }
            ctx.separator(full(y, m.spacing.separator), CapySeparator::Border);
            y += SEPARATOR_STEP;

            let fb_mem = loc.text(MessageId::DIAGNOSTICS_MEMORY_TITLE);
            let mem_title = stats_opt.map(|s| s.memory.title.as_str()).filter(|t| !t.is_empty()).unwrap_or(fb_mem.as_ref());
            let mem_chip = stats_opt.and_then(|s| s.memory.chip.as_ref()).map(|ch| (ch.label.as_ref(), ch.warning));
            let hdr_r = full(y, STATS_SECTION_HEADER_HEIGHT);
            paint_stats_section_header(&mut ctx.paint, ctx.theme, hdr_r, mem_title, mem_chip);
            ctx.record(ElementKind::TextRun, hdr_r, Some(mem_title));
            y += STATS_SECTION_HEADER_HEIGHT + m.spacing.xs;

            if let Some(stats) = stats_opt {
                for row in &stats.memory.rows {
                    let r = full(y, m.typography.label.line_height);
                    let chip = row.chip.as_ref().map(|ch| (ch.label.as_ref(), ch.warning));
                    paint_stats_metric_row(&mut ctx.paint, ctx.theme, r, row.label.as_str(), row.value.as_str(), chip, row.warning);
                    ctx.record(ElementKind::TextRun, r, Some(row.value.as_str()));
                    y += m.typography.label.line_height;
                    if let Some(meter) = &row.meter {
                        let bar_r = full(y, MEM_BAR_HEIGHT);
                        paint_stats_memory_bar(&mut ctx.paint, ctx.theme, bar_r, meter);
                        ctx.record(ElementKind::CustomDrawing, bar_r, None);
                    }
                    y += MEM_BAR_HEIGHT + m.spacing.md;
                }
            }
            ctx.separator(full(y, m.spacing.separator), CapySeparator::Border);
            y += SEPARATOR_STEP;
            let rec_label = loc.text(MessageId::NATIVE_COLOR_STROKE_RECORDING);
            ctx.control_button(full(y, m.control_height), rec_label.as_ref(), false, Interaction::DISABLED);
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}
