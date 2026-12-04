use ctk::{Checkbox, Grid, Interaction, Span, Update, hash_key, place};
use ctk_scene::{Rect, TextAlign};
use layer_ui::{HistogramAction, MessageId, Panel, PanelScrollMeasurement, UiAction};
use layer_ui_kit::CapyCheckbox;
use layer_ui_kit::components::charts::paint_histogram_chart;
use layer_ui_kit::components::controls::TextRole;
use layer_ui_kit::metrics::histogram::*;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

pub struct HistogramPanel { pub waveform: bool }

impl HistogramPanel {
    pub fn new(waveform: bool) -> Self { Self { waveform } }
}

impl PanelModule for HistogramPanel {
    fn panel(&self) -> Panel { if self.waveform { Panel::Waveform } else { Panel::Histogram } }
    fn deps(&self) -> PanelDeps { PanelDeps::HISTOGRAMS }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let t = ctx.metrics;
        let h = t.spacing.panel_inset * 2.0 + t.control_height * 2.0 + CHART_MAX_HEIGHT
            + t.typography.label.line_height + MEASURE_LOG_ROW_HEIGHT
            + t.spacing.sm * MEASURE_GAP_COUNT;
        (h, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return; }
        let waveform = self.waveform;
        let m = ctx.theme.metrics;
        let pad = m.spacing.panel_inset;
        let content = place(body, Span::inset(pad, MIN_CONTENT_WIDTH), Span::FILL);
        let inner_w = content.width;
        let halves = Grid::new(2, m.control_height).gap(m.spacing.sm, 0.0).min_cell(MIN_DROPDOWN_WIDTH);
        let loc = &ctx.snapshot.settings.localization;
        let view = if waveform { &ctx.snapshot.histograms.waveform }
            else { &ctx.snapshot.histograms.histogram };
        let shared_clip = &ctx.snapshot.histograms.histogram;
        let hist = |action| UiAction::Histogram { action };
        let next_idx = |cur: u8, len: usize| if len == 0 { 0 } else { ((cur as usize + 1) % len) as u8 };

        let mut y = body.y + pad;
        let fb_src = loc.text(MessageId::COMMANDS_CANVAS);
        let fb_ch = loc.text(MessageId::RESOURCES_PARAMETER_CURVES_CURVE_0);
        let src_label = view.sources.get(view.source as usize).map_or(&*fb_src, |s| s.as_ref());
        let ch_label = view.channels.get(view.channel as usize).map_or(&*fb_ch, |s| s.as_ref());
        let src_ui = hist(HistogramAction::Source { index: next_idx(view.source, view.sources.len()) });
        ctx.menu_button(
            halves.cell(inner_w, 0).translate(content.x, y), None, src_label,
            Some((hash_key(1u8), src_ui)),
        );
        let next_ch = next_idx(view.channel, view.channels.len());
        let ch_action = if waveform { HistogramAction::WaveformChannel { index: next_ch } }
            else { HistogramAction::Channel { index: next_ch } };
        ctx.menu_button(
            halves.cell(inner_w, 1).translate(content.x, y), None, ch_label,
            Some((hash_key(2u8), hist(ch_action))),
        );
        y += m.control_height + m.spacing.sm;

        let footer_need = m.typography.label.line_height
            + m.spacing.sm * 2.0 + FOOTER_LOG_RESERVE + m.control_height + pad;
        let chart_h = (body.max_y() - y - footer_need).clamp(CHART_MIN_HEIGHT, CHART_MAX_HEIGHT);
        let chart_r = Rect::new(content.x, y, inner_w, chart_h);
        let bins = view.data.as_ref()
            .map(|h| h.channels[(view.channel as usize).min(3)].bins.as_slice());
        paint_histogram_chart(&mut ctx.paint, ctx.theme, chart_r, bins, view.logarithmic);
        ctx.record(ElementKind::CustomDrawing, chart_r, None);
        y = chart_r.max_y() + m.spacing.sm;

        let ax0 = if view.axis[0].is_empty() { "0" } else { view.axis[0].as_str() };
        let ax1 = if view.axis[1].is_empty() { "1" } else { view.axis[1].as_str() };
        let axis_r = Rect::new(content.x, y, inner_w, m.typography.sm.line_height);
        ctx.label_value_row(axis_r, ax0, TextRole::TinySecondary, ax1, TextRole::TinySecondary);
        y += m.typography.header.line_height;

        let fb_log = loc.text(MessageId::NATIVE_COLOR_LOG_COUNTS);
        let log_label = view.labels.first().map_or(&*fb_log, |s| s.as_ref());
        let log_r = Rect::new(content.x, y, inner_w, m.typography.title.line_height);
        let log_ui = hist(if waveform {
            HistogramAction::WaveformLogarithmic { enabled: !view.logarithmic }
        } else { HistogramAction::Logarithmic { enabled: !view.logarithmic } });
        let log_key = hash_key(3u8);
        let state = ctx.interaction_for_action(log_key, None);
        let box_r = Checkbox {
            class: CapyCheckbox::Compact, rect: log_r, checked: view.logarithmic,
            label: Some(log_label), state,
        }.paint(&mut ctx.paint, ctx.theme);
        let log_tr = Rect::new(
            box_r.max_x() + m.spacing.md, log_r.y + m.spacing.xs,
            (inner_w - LOG_LABEL_OFFSET).max(LOG_LABEL_MIN_WIDTH), m.typography.label.line_height,
        );
        ctx.record(ElementKind::Toggle, log_r, None);
        ctx.record(ElementKind::TextRun, log_tr, Some(log_label));
        ctx.push_action_hit(log_r, log_key, log_ui);
        y += LOG_ROW_STEP;

        let status_r = Rect::new(
            content.x, y + m.spacing.md,
            (inner_w - TOGGLE_WIDTH * 2.0 - m.spacing.lg).max(STATUS_MIN_WIDTH),
            m.typography.label.line_height,
        );
        let status = if view.status.is_empty() { view.description.as_str() } else { view.status.as_ref() };
        ctx.text(status_r, status, TextRole::SmallSecondary, TextAlign::Start);

        let toggles = [
            (shared_clip.shadows, "layer-shadows-symbolic",
                HistogramAction::Shadows { enabled: !shared_clip.shadows }),
            (shared_clip.highlights, "layer-highlights-symbolic",
                HistogramAction::Highlights { enabled: !shared_clip.highlights }),
        ];
        for (idx, (active, icon, action)) in toggles.into_iter().enumerate() {
            let gap = if idx == 0 { m.spacing.xs } else { 0.0 };
            let x = body.max_x() - pad - TOGGLE_WIDTH * (2 - idx) as f32 - gap;
            let br = Rect::new(x, y, TOGGLE_WIDTH, m.control_height);
            let ui_action = hist(action);
            let key = hash_key((4u8, idx));
            let state = ctx.interaction_for_action(key, None).with(Interaction::SELECTED, active);
            ctx.icon_button(ElementKind::Toggle, br, m.radius.control, icon, m.icon.sm, state, false);
            ctx.push_action_hit(br, key, ui_action);
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(None, None, event)
    }
}
