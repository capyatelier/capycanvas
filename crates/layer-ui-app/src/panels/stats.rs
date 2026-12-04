use layer_ui::{Panel, PanelScrollMeasurement};
use ctk_scene::{Rect, TextAlign};
use ctk::{Grid, ScrollView, Span, place};

use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, paint_separator_line, scroll_keys};
use crate::panels::{AppMsg, PanelDeps, PanelMeasureContext, PanelView};

pub struct StatsPanel {
    scroll: ScrollView<AppMsg>,
}

impl StatsPanel {
    pub fn new() -> Self {
        Self {
            scroll: ScrollView::new(scroll_keys::for_panel(Panel::Stats)),
        }
    }
}

impl PanelView for StatsPanel {
    fn panel(&self) -> Panel {
        Panel::Stats
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::STATS
    }

    fn scroll_view(&self) -> Option<&ScrollView<AppMsg>> {
        Some(&self.scroll)
    }

    fn scroll_view_mut(&mut self) -> Option<&mut ScrollView<AppMsg>> {
        Some(&mut self.scroll)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        (
            ctx.theme.spacing.panel_inset * 2.0 + 72.0 + 54.0 + 96.0 + ctx.theme.control_height + 24.0,
            Some(PanelScrollMeasurement {
                fixed_height: 0.0,
                unit_height: 0.0,
            }),
        )
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_stats_panel(ctx, body);
    }
}

pub fn paint_stats_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 32.0 || body.height < 48.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.spacing.panel_inset;
    let viewport = place(body, Span::inset(pad, 20.0), Span::inset(pad, 20.0));
    let inner_w = viewport.width;
    let stats_opt = ctx.snapshot.stats.as_ref().as_ref();
    let (_, scroll_tx, scroll_clip, _) =
        ctx.begin_vertical_scroll(scroll_keys::for_panel(Panel::Stats), viewport, theme.stats_content_height);
    let halves = Grid::new(2, 0.0);
    let pair = |y: f32, h: f32| {
        let row = Rect::new(viewport.x, y, inner_w, h);
        [0, 1].map(|i| { let c = halves.cell(inner_w, i); Rect::new(row.x + c.x, row.y, c.width, h) })
    };

    let mut y = viewport.y;
    let chart_after = stats_opt.map_or(2, |s| s.chart_after_rows);
    let fallback_rows = [("CPU · ms", "—"), ("GPU · ms", "—"), ("FPS", "—")];
    let row_count = stats_opt.map_or(fallback_rows.len(), |s| s.rows.len());
    for idx in 0..row_count {
        if idx == chart_after {
            let plot_r = Rect::new(viewport.x, y, inner_w, theme.stats_plot_height);
            ctx.bordered_quad(plot_r, theme.radius.md, ctx.colors.control_fill.0, ctx.colors.border.0, theme.border.standard, scroll_tx, scroll_clip);
            ctx.record(ElementKind::CustomDrawing, plot_r, None);
            y += theme.stats_plot_height + theme.spacing.md;
        }
        let (label, value): (&str, &str) = match stats_opt.and_then(|s| s.rows.get(idx)) {
            Some(row) => (row.label.as_str(), row.value.as_str()),
            None => fallback_rows[idx.min(fallback_rows.len() - 1)],
        };
        let [lr, vr] = pair(y, theme.typography.label.line_height);
        ctx.label(label, lr, theme.typography.caption.size, ctx.colors.secondary_text.0, scroll_tx, scroll_clip);
        ctx.text(value, vr, theme.typography.caption.size, ctx.colors.text.0, theme.typography.body.weight, TextAlign::End, Some(1), scroll_tx, scroll_clip);
        ctx.record(ElementKind::TextRun, lr, Some(label));
        ctx.record(ElementKind::TextRun, vr, Some(value));
        y += theme.stats_row_height;
    }

    paint_separator_line(ctx, Rect::new(viewport.x, y, inner_w, theme.spacing.separator), scroll_tx, scroll_clip);
    y += 7.0;

    let mem_title = stats_opt
        .map(|s| s.memory.title.as_str())
        .filter(|t| !t.is_empty())
        .unwrap_or("Memory");
    let mtr = Rect::new(viewport.x, y, inner_w, theme.typography.label.line_height);
    ctx.text(mem_title, mtr, theme.typography.body.size, ctx.colors.text.0, theme.typography.title.weight, TextAlign::Start, Some(1), scroll_tx, scroll_clip);
    ctx.record(ElementKind::TextRun, mtr, Some(mem_title));
    y += theme.typography.title.line_height;

    if let Some(stats) = stats_opt {
        for row in &stats.memory.rows {
            let [lr, vr] = pair(y, theme.typography.sm.line_height);
            ctx.label(row.label.as_str(), lr, theme.typography.sm.size, ctx.colors.secondary_text.0, scroll_tx, scroll_clip);
            ctx.text(row.value.as_str(), vr, theme.typography.sm.size, ctx.colors.text.0, theme.typography.body.weight, TextAlign::End, Some(1), scroll_tx, scroll_clip);
            ctx.record(ElementKind::TextRun, lr, Some(row.label.as_str()));
            ctx.record(ElementKind::TextRun, vr, Some(row.value.as_str()));
            y += theme.typography.label.line_height;
            let bar_r = Rect::new(viewport.x, y, inner_w, theme.stats_mem_bar_height);
            ctx.quad(bar_r, theme.radius.md, ctx.colors.control_fill.0, scroll_tx, scroll_clip);
            ctx.record(ElementKind::CustomDrawing, bar_r, None);
            y += theme.typography.header.line_height;
        }
    }

    paint_separator_line(ctx, Rect::new(viewport.x, y, inner_w, theme.spacing.separator), scroll_tx, scroll_clip);
    y += 7.0;

    let rec_r = Rect::new(viewport.x, y, inner_w, theme.control_height);
    ctx.quad(rec_r, theme.radius.control, ctx.colors.control_fill.0, scroll_tx, scroll_clip);
    let rtr = place(rec_r, Span::Fill { before: theme.spacing.lg, after: 16.0 - theme.spacing.lg, min: 12.0 }, Span::start(theme.spacing.md, theme.typography.label.line_height));
    ctx.text("Start stroke recording", rtr, theme.typography.body.size, ctx.colors.text.0, theme.typography.body.weight, TextAlign::Center, Some(1), scroll_tx, scroll_clip);
    ctx.record(ElementKind::Button, rec_r, None);
    ctx.record(ElementKind::TextRun, rtr, Some("Start stroke recording"));
}
