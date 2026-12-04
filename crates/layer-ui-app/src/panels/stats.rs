use ctk::{Interaction, ScrollView, Span, Update, place};
use ctk_scene::{Rect, TextAlign};
use layer_ui::{MessageId, Panel, PanelScrollMeasurement};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::charts::{paint_stats_memory_bar, paint_stats_plot_card};
use layer_ui_kit::components::controls::TextRole;
use layer_ui_kit::metrics::panel::SEPARATOR_STEP;
use layer_ui_kit::metrics::stats::*;

use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

pub struct StatsPanel { pub(crate) scroll: ScrollView<AppIntent> }

impl StatsPanel {
    pub fn new() -> Self { Self { scroll: ScrollView::new(scroll_keys::for_panel(Panel::Stats)) } }
}

impl PanelModule for StatsPanel {
    fn panel(&self) -> Panel { Panel::Stats }
    fn deps(&self) -> PanelDeps { PanelDeps::STATS }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let h = ctx.metrics.spacing.panel_inset * 2.0 + MEASURE_METRICS_HEIGHT + MEASURE_PLOT_HEIGHT
            + MEASURE_MEMORY_HEIGHT + ctx.metrics.control_height + MEASURE_FOOTER_EXTRA;
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return; }
        let m = ctx.theme.metrics;
        let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
        let viewport = place(body, inset, inset);
        let inner_w = viewport.width;
        let loc = &ctx.snapshot.settings.localization;
        let stats_opt = ctx.snapshot.stats.as_ref().as_ref();

        ctx.with_scroll(scroll_keys::for_panel(Panel::Stats), viewport, CONTENT_HEIGHT, |ctx, _| {
            let mut y = viewport.y;
            let full = |y: f32, h: f32| Rect::new(viewport.x, y, inner_w, h);
            let chart_after = stats_opt.map_or(2, |s| s.chart_after_rows);
            let fallback_rows = [("CPU · ms", "—"), ("GPU · ms", "—"), ("FPS", "—")];
            let row_count = stats_opt.map_or(fallback_rows.len(), |s| s.rows.len());
            for idx in 0..row_count {
                if idx == chart_after {
                    let plot_r = full(y, PLOT_HEIGHT);
                    paint_stats_plot_card(&mut ctx.paint, ctx.theme, plot_r);
                    ctx.record(ElementKind::CustomDrawing, plot_r, None);
                    y += PLOT_HEIGHT + m.spacing.md;
                }
                let (label, value) = match stats_opt.and_then(|s| s.rows.get(idx)) {
                    Some(row) => (row.label.as_str(), row.value.as_str()),
                    None => fallback_rows[idx.min(fallback_rows.len() - 1)],
                };
                let r = full(y, m.typography.label.line_height);
                ctx.label_value_row(r, label, TextRole::CaptionSecondary, value, TextRole::Caption);
                y += ROW_HEIGHT;
            }
            ctx.separator(full(y, m.spacing.separator), CapySeparator::Border);
            y += SEPARATOR_STEP;

            let fb_mem = loc.text(MessageId::DIAGNOSTICS_MEMORY_TITLE);
            let mem_title = stats_opt.map(|s| s.memory.title.as_str())
                .filter(|t| !t.is_empty())
                .unwrap_or(fb_mem.as_ref());
            let mtr = full(y, m.typography.label.line_height);
            ctx.text(mtr, mem_title, TextRole::SectionHeadingBody, TextAlign::Start);
            y += m.typography.title.line_height;

            if let Some(stats) = stats_opt {
                for row in &stats.memory.rows {
                    let r = full(y, m.typography.sm.line_height);
                    ctx.label_value_row(
                        r, row.label.as_str(), TextRole::SmallSecondary,
                        row.value.as_str(), TextRole::Small,
                    );
                    y += m.typography.label.line_height;
                    let bar_r = full(y, MEM_BAR_HEIGHT);
                    paint_stats_memory_bar(&mut ctx.paint, ctx.theme, bar_r);
                    ctx.record(ElementKind::CustomDrawing, bar_r, None);
                    y += m.typography.header.line_height;
                }
            }
            ctx.separator(full(y, m.spacing.separator), CapySeparator::Border);
            y += SEPARATOR_STEP;

            let rec_label = loc.text(MessageId::NATIVE_COLOR_STROKE_RECORDING);
            let rec_r = full(y, m.control_height);
            let rtr = place(
                rec_r, Span::inset(m.spacing.lg, REC_LABEL_MIN_WIDTH),
                Span::start(m.spacing.md, m.typography.label.line_height),
            );
            ctx.control_button(rec_r, rec_label.as_ref(), rtr, false, Interaction::NONE);
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}
