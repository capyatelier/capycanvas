use layer_ui::{Panel, PanelScrollMeasurement};
use ctk_scene::{Rect, TextAlign};
use ctk::{ScrollView};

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
            ctx.theme.panel_content_inset * 2.0 + 72.0 + 54.0 + 96.0 + ctx.theme.control_height + 24.0,
            Some(PanelScrollMeasurement {
                fixed_height: 0.0,
                unit_height: 0.0,
            }),
        )
    }

    fn paint(&mut self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_stats_panel(ctx, body);
    }
}

pub fn paint_stats_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 32.0 || body.height < 48.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.panel_content_inset;
    let inner_w = (body.width - pad * 2.0).max(20.0);
    let viewport = Rect::new(body.x + pad, body.y + pad, inner_w, (body.height - pad * 2.0).max(20.0));
    let stats_opt = ctx.snapshot.stats.as_ref().as_ref();
    let content_h = theme.stats_content_height.max(viewport.height);
    let (_, scroll_tx, scroll_clip, _) =
        ctx.begin_vertical_scroll(scroll_keys::for_panel(Panel::Stats), viewport, content_h);

    let mut y = viewport.y;
    let chart_after = stats_opt.map_or(2, |s| s.chart_after_rows);
    let fallback_rows = [("CPU · ms", "—"), ("GPU · ms", "—"), ("FPS", "—")];
    let row_count = stats_opt.map_or(fallback_rows.len(), |s| s.rows.len());
    for idx in 0..row_count {
        if idx == chart_after {
            let plot_r = Rect::new(viewport.x, y, inner_w, theme.stats_plot_height);
            ctx.bordered_quad(plot_r, theme.radius_md, ctx.colors.control_fill, ctx.colors.border, theme.border_standard, scroll_tx, scroll_clip);
            ctx.record(ElementKind::CustomDrawing, plot_r, None);
            y += theme.stats_plot_height + theme.gap_md;
        }
        let (label, value): (&str, &str) = match stats_opt.and_then(|s| s.rows.get(idx)) {
            Some(row) => (row.label.as_str(), row.value.as_str()),
            None => fallback_rows[idx.min(fallback_rows.len() - 1)],
        };
        let lr = Rect::new(viewport.x, y, inner_w * 0.5, theme.line_height_lg);
        let vr = Rect::new(viewport.x + inner_w * 0.5, y, inner_w * 0.5, theme.line_height_lg);
        ctx.label(label, lr, theme.font_caption, ctx.colors.secondary_text, scroll_tx, scroll_clip);
        ctx.text(value, vr, theme.font_caption, ctx.colors.text, theme.weight_regular, TextAlign::End, Some(1), scroll_tx, scroll_clip);
        ctx.record(ElementKind::TextRun, lr, Some(label));
        ctx.record(ElementKind::TextRun, vr, Some(value));
        y += theme.stats_row_height;
    }

    paint_separator_line(ctx, Rect::new(viewport.x, y, inner_w, theme.separator_thickness), scroll_tx, scroll_clip);
    y += 7.0;

    let mem_title = stats_opt
        .map(|s| s.memory.title.as_str())
        .filter(|t| !t.is_empty())
        .unwrap_or("Memory");
    let mtr = Rect::new(viewport.x, y, inner_w, theme.line_height_lg);
    ctx.text(mem_title, mtr, theme.font_body, ctx.colors.text, theme.weight_semibold, TextAlign::Start, Some(1), scroll_tx, scroll_clip);
    ctx.record(ElementKind::TextRun, mtr, Some(mem_title));
    y += theme.line_height_heading;

    if let Some(stats) = stats_opt {
        for row in &stats.memory.rows {
            let lr = Rect::new(viewport.x, y, inner_w * 0.5, theme.line_height_sm);
            let vr = Rect::new(viewport.x + inner_w * 0.5, y, inner_w * 0.5, theme.line_height_sm);
            ctx.label(row.label.as_str(), lr, theme.font_sm, ctx.colors.secondary_text, scroll_tx, scroll_clip);
            ctx.text(row.value.as_str(), vr, theme.font_sm, ctx.colors.text, theme.weight_regular, TextAlign::End, Some(1), scroll_tx, scroll_clip);
            ctx.record(ElementKind::TextRun, lr, Some(row.label.as_str()));
            ctx.record(ElementKind::TextRun, vr, Some(row.value.as_str()));
            y += theme.line_height_lg;
            let bar_r = Rect::new(viewport.x, y, inner_w, theme.stats_mem_bar_height);
            ctx.quad(bar_r, theme.radius_md, ctx.colors.control_fill, scroll_tx, scroll_clip);
            ctx.record(ElementKind::CustomDrawing, bar_r, None);
            y += theme.line_height_title;
        }
    }

    paint_separator_line(ctx, Rect::new(viewport.x, y, inner_w, theme.separator_thickness), scroll_tx, scroll_clip);
    y += 7.0;

    let rec_r = Rect::new(viewport.x, y, inner_w, theme.control_height);
    ctx.quad(rec_r, theme.control_radius, ctx.colors.control_fill, scroll_tx, scroll_clip);
    let rtr = Rect::new(rec_r.x + theme.gap_lg, rec_r.y + theme.gap_md, (rec_r.width - 16.0).max(12.0), theme.line_height_lg);
    ctx.text("Start stroke recording", rtr, theme.font_body, ctx.colors.text, theme.weight_regular, TextAlign::Center, Some(1), scroll_tx, scroll_clip);
    ctx.record(ElementKind::Button, rec_r, None);
    ctx.record(ElementKind::TextRun, rtr, Some("Start stroke recording"));
}
