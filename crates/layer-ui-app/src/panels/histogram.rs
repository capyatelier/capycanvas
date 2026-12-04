use layer_ui::{HistogramAction, Panel, PanelScrollMeasurement, UiAction};
use ctk::{Grid, Span, SubtreePaint, place};
use ctk_scene::{Rect, TextAlign};

use crate::inventory::ElementKind;
use crate::panel_ctx::{
    MenuButtonRowProps, PaintTarget, PanelContentContext, paint_menu_button_row,
};
use crate::panels::{PanelDeps, PanelMeasureContext, PanelView};

pub struct HistogramPanel {
    pub waveform: bool,
}

impl HistogramPanel {
    pub fn new(waveform: bool) -> Self {
        Self { waveform }
    }
}

impl PanelView for HistogramPanel {
    fn panel(&self) -> Panel {
        if self.waveform { Panel::Waveform } else { Panel::Histogram }
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::HISTOGRAMS
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let t = ctx.theme;
        let h = t.spacing.panel_inset * 2.0
            + t.control_height * 2.0
            + t.histogram_chart_max_height
            + t.typography.label.line_height
            + 24.0
            + t.spacing.sm * 5.0;
        (h, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_histogram_panel(ctx, body, self.waveform);
    }
}

pub fn paint_histogram_panel(ctx: &mut PanelContentContext<'_>, body: Rect, waveform: bool) {
    if body.width < 32.0 || body.height < 64.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.spacing.panel_inset;
    let content = place(body, Span::inset(pad, 24.0), Span::FILL);
    let inner_w = content.width;
    let halves = Grid::new(2, theme.control_height).gap(theme.spacing.sm, 0.0).min_cell(32.0);
    let view = if waveform {
        &ctx.snapshot.histograms.waveform
    } else {
        &ctx.snapshot.histograms.histogram
    };
    let shared_clip = &ctx.snapshot.histograms.histogram;

    let mut y = body.y + pad;
    let src_label = view.sources.get(view.source as usize).map(|s| s.as_ref()).unwrap_or("Canvas");
    let ch_label = view.channels.get(view.channel as usize).map(|s| s.as_ref()).unwrap_or("RGB");
    let next_src = if view.sources.is_empty() { 0 } else { ((view.source as usize + 1) % view.sources.len()) as u8 };
    let next_ch = if view.channels.is_empty() { 0 } else { ((view.channel as usize + 1) % view.channels.len()) as u8 };
    let target = PaintTarget::static_in(ctx);
    paint_menu_button_row(
        ctx,
        MenuButtonRowProps {
            rect: halves.cell(inner_w, 0).translate(content.x, y),
            icon: None,
            label: src_label,
            target,
            viewport: body,
            action: Some(UiAction::Histogram { action: HistogramAction::Source { index: next_src } }),
        },
    );
    let ch_action = if waveform {
        HistogramAction::WaveformChannel { index: next_ch }
    } else {
        HistogramAction::Channel { index: next_ch }
    };
    paint_menu_button_row(
        ctx,
        MenuButtonRowProps {
            rect: halves.cell(inner_w, 1).translate(content.x, y),
            icon: None,
            label: ch_label,
            target,
            viewport: body,
            action: Some(UiAction::Histogram { action: ch_action }),
        },
    );
    y += theme.control_height + theme.spacing.sm;

    let footer_need = theme.typography.label.line_height + theme.spacing.sm * 2.0 + 22.0 + theme.control_height + pad;
    let chart_h = (body.max_y() - y - footer_need)
        .clamp(theme.histogram_chart_min_height, theme.histogram_chart_max_height);
    let chart_r = Rect::new(content.x, y, inner_w, chart_h);
    ctx.bordered_quad(chart_r, theme.radius.control, ctx.colors.control_fill.0, ctx.colors.border.0, theme.border.standard, ctx.tx, ctx.clip);
    let bars = theme.histogram_bars;
    let bar_w = ((chart_r.width - theme.spacing.lg) / bars as f32).max(2.0);
    if let Some(hist) = &view.data {
        let bins = &hist.channels[(view.channel as usize).min(3)].bins;
        let group = (bins.len() / bars).max(1);
        let mut peaks = [0u64; 32];
        let mut max_peak = 1u64;
        for (i, peak) in peaks.iter_mut().take(bars).enumerate() {
            let sum: u64 = bins[i * group..((i + 1) * group).min(bins.len())].iter().copied().sum();
            *peak = sum;
            max_peak = max_peak.max(sum);
        }
        let bar_color = ctx.colors.accent.with_alpha(0.65).to_array();
        for (i, &peak) in peaks.iter().take(bars).enumerate() {
            let frac = if view.logarithmic {
                ((peak as f32 + 1.0).ln() / (max_peak as f32 + 1.0).ln()).clamp(0.0, 1.0)
            } else {
                (peak as f32 / max_peak as f32).clamp(0.0, 1.0)
            };
            let bh = (frac * (chart_r.height - theme.spacing.lg)).max(1.0);
            ctx.quad(
                Rect::new(chart_r.x + theme.spacing.sm + i as f32 * bar_w, chart_r.max_y() - theme.spacing.sm - bh, (bar_w - 1.0).max(1.0), bh),
                0.0,
                bar_color,
                ctx.tx,
                ctx.clip,
            );
        }
    }
    ctx.record(ElementKind::CustomDrawing, chart_r, None);
    y = chart_r.max_y() + theme.spacing.sm;

    let ax0 = if view.axis[0].is_empty() { "0" } else { view.axis[0].as_str() };
    let ax1 = if view.axis[1].is_empty() { "1" } else { view.axis[1].as_str() };
    let axes = Grid::new(2, theme.typography.sm.line_height);
    let [ax0_r, ax1_r] = [0, 1].map(|i| axes.cell(inner_w, i).translate(content.x, y));
    ctx.label(ax0, ax0_r, theme.typography.xs.size, ctx.colors.secondary_text.0, ctx.tx, ctx.clip);
    ctx.text(ax1, ax1_r, theme.typography.xs.size, ctx.colors.secondary_text.0, theme.typography.body.weight, TextAlign::End, Some(1), ctx.tx, ctx.clip);
    ctx.record(ElementKind::TextRun, ax0_r, Some(ax0));
    ctx.record(ElementKind::TextRun, ax1_r, Some(ax1));
    y += theme.typography.header.line_height;

    let log_r = Rect::new(content.x, y, inner_w, theme.typography.title.line_height);
    let box_sz = theme.histogram_checkbox_size;
    let box_r = place(log_r, Span::start(0.0, box_sz), Span::start(3.0, box_sz));
    let box_fill = if view.logarithmic { ctx.colors.accent.0 } else { ctx.colors.control_fill.0 };
    ctx.bordered_quad(box_r, theme.radius.sm, box_fill, ctx.colors.border.0, theme.border.standard, ctx.tx, ctx.clip);
    let log_label = view.labels.first().map(|s| s.as_ref()).unwrap_or("Log counts");
    let log_tr = Rect::new(box_r.max_x() + theme.spacing.md, log_r.y + theme.spacing.xs, (inner_w - 22.0).max(16.0), theme.typography.label.line_height);
    ctx.label(log_label, log_tr, theme.typography.caption.size, ctx.colors.text.0, ctx.tx, ctx.clip);
    ctx.record(ElementKind::Toggle, log_r, None);
    ctx.record(ElementKind::TextRun, log_tr, Some(log_label));
    let log_action = if waveform {
        HistogramAction::WaveformLogarithmic { enabled: !view.logarithmic }
    } else {
        HistogramAction::Logarithmic { enabled: !view.logarithmic }
    };
    ctx.push_action_hit(log_r, UiAction::Histogram { action: log_action });
    y += 24.0;

    let foot_h = theme.control_height;
    let tog_w = theme.histogram_toggle_width;
    let status_r = Rect::new(content.x, y + theme.spacing.md, (inner_w - tog_w * 2.0 - theme.spacing.lg).max(20.0), theme.typography.label.line_height);
    let status_text = if view.status.is_empty() { view.description.as_str() } else { view.status.as_ref() };
    ctx.label(status_text, status_r, theme.typography.sm.size, ctx.colors.secondary_text.0, ctx.tx, ctx.clip);
    ctx.record(ElementKind::TextRun, status_r, Some(status_text));

    let toggles = [
        (shared_clip.shadows, "layer-shadows-symbolic", HistogramAction::Shadows { enabled: !shared_clip.shadows }),
        (shared_clip.highlights, "layer-highlights-symbolic", HistogramAction::Highlights { enabled: !shared_clip.highlights }),
    ];
    for (idx, (active, icon, action)) in toggles.into_iter().enumerate() {
        let br = Rect::new(
            body.max_x() - pad - tog_w * (2 - idx) as f32 - if idx == 0 { theme.spacing.xs } else { 0.0 },
            y,
            tog_w,
            foot_h,
        );
        let fill = if active { ctx.colors.accent.0 } else { ctx.colors.control_fill.0 };
        let tint = if active { ctx.colors.accent_fg.0 } else { ctx.colors.text.0 };
        ctx.quad(br, theme.radius.control, fill, ctx.tx, ctx.clip);
        let ir = place(br, Span::Center { size: theme.icon.sm }, Span::Center { size: theme.icon.sm });
        ctx.icon(ir, icon, tint, ctx.tx, ctx.clip);
        ctx.record(ElementKind::Toggle, br, None);
        ctx.record(ElementKind::Icon, ir, Some(icon));
        ctx.push_action_hit(br, UiAction::Histogram { action });
    }
}
