use ctk::{Interaction, ScrollView, Span, Update, place};
use ctk_scene::{Rect, TextAlign};
use layer_ui::{MessageId, Panel, PanelScrollMeasurement};
use layer_ui_kit::CapySeparator;
use layer_ui_kit::components::charts::{paint_stats_memory_bar, paint_stats_plot_card};
use layer_ui_kit::components::controls::TextRole;

use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

use layer_ui_kit::metrics::panel::SEPARATOR_STEP;
use layer_ui_kit::metrics::stats::*;

pub struct StatsPanel {
    pub(crate) scroll: ScrollView<AppIntent>,
}

impl StatsPanel {
    pub fn new() -> Self {
        Self { scroll: ScrollView::new(scroll_keys::for_panel(Panel::Stats)) }
    }
}

impl PanelModule for StatsPanel {
    fn panel(&self) -> Panel { Panel::Stats }
    fn deps(&self) -> PanelDeps { PanelDeps::STATS }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let h = ctx.metrics.spacing.panel_inset * 2.0
            + MEASURE_METRICS_HEIGHT
            + MEASURE_PLOT_HEIGHT
            + MEASURE_MEMORY_HEIGHT
            + ctx.metrics.control_height
            + MEASURE_FOOTER_EXTRA;
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT {
            return;
        }
        let m = ctx.theme.metrics;
        let pad = m.spacing.panel_inset;
        let viewport = place(
            body,
            Span::inset(pad, MIN_VIEWPORT_SIZE),
            Span::inset(pad, MIN_VIEWPORT_SIZE),
        );
        let inner_w = viewport.width;
        let snapshot = ctx.snapshot;
        let loc = &snapshot.settings.localization;
        let stats_opt = snapshot.stats.as_ref().as_ref();

        ctx.with_scroll(scroll_keys::for_panel(Panel::Stats), viewport, CONTENT_HEIGHT, |ctx, _| {
            let mut y = viewport.y;
            let chart_after = stats_opt.map_or(2, |s| s.chart_after_rows);
            let fallback_rows = [("CPU · ms", "—"), ("GPU · ms", "—"), ("FPS", "—")];
            let row_count = stats_opt.map_or(fallback_rows.len(), |s| s.rows.len());
            for idx in 0..row_count {
                if idx == chart_after {
                    let plot_r = Rect::new(viewport.x, y, inner_w, PLOT_HEIGHT);
                    paint_stats_plot_card(&mut ctx.paint, ctx.theme, plot_r);
                    ctx.record(ElementKind::CustomDrawing, plot_r, None);
                    y += PLOT_HEIGHT + m.spacing.md;
                }
                let (label, value): (&str, &str) = match stats_opt.and_then(|s| s.rows.get(idx)) {
                    Some(row) => (row.label.as_str(), row.value.as_str()),
                    None => fallback_rows[idx.min(fallback_rows.len() - 1)],
                };
                let row_r = Rect::new(viewport.x, y, inner_w, m.typography.label.line_height);
                ctx.label_value_row(row_r, label, TextRole::CaptionSecondary, value, TextRole::Caption);
                y += ROW_HEIGHT;
            }

            ctx.separator(Rect::new(viewport.x, y, inner_w, m.spacing.separator), CapySeparator::Border);
            y += SEPARATOR_STEP;

            let fallback_mem = loc.text(MessageId::DIAGNOSTICS_MEMORY_TITLE);
            let mem_title = stats_opt
                .map(|s| s.memory.title.as_str())
                .filter(|t| !t.is_empty())
                .unwrap_or(fallback_mem.as_ref());
            let mtr = Rect::new(viewport.x, y, inner_w, m.typography.label.line_height);
            ctx.text(mtr, mem_title, TextRole::SectionHeadingBody, TextAlign::Start);
            y += m.typography.title.line_height;

            if let Some(stats) = stats_opt {
                for row in &stats.memory.rows {
                    let row_r = Rect::new(viewport.x, y, inner_w, m.typography.sm.line_height);
                    ctx.label_value_row(
                        row_r,
                        row.label.as_str(),
                        TextRole::SmallSecondary,
                        row.value.as_str(),
                        TextRole::Small,
                    );
                    y += m.typography.label.line_height;
                    let bar_r = Rect::new(viewport.x, y, inner_w, MEM_BAR_HEIGHT);
                    paint_stats_memory_bar(&mut ctx.paint, ctx.theme, bar_r);
                    ctx.record(ElementKind::CustomDrawing, bar_r, None);
                    y += m.typography.header.line_height;
                }
            }

            ctx.separator(Rect::new(viewport.x, y, inner_w, m.spacing.separator), CapySeparator::Border);
            y += SEPARATOR_STEP;

            let rec_label = loc.text(MessageId::NATIVE_COLOR_STROKE_RECORDING);
            let rec_r = Rect::new(viewport.x, y, inner_w, m.control_height);
            let rtr = place(
                rec_r,
                Span::inset(m.spacing.lg, REC_LABEL_MIN_WIDTH),
                Span::start(m.spacing.md, m.typography.label.line_height),
            );
            ctx.control_button(rec_r, rec_label.as_ref(), rtr, false, Interaction::NONE);
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}
