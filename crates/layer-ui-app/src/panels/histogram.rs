use ctk::{Checkbox, Grid, Interaction, Span, Update, place};
use ctk_scene::{Rect, TextAlign};
use layer_ui::{HistogramAction, MessageId, Panel, PanelScrollMeasurement, UiAction};
use layer_ui_kit::CapyCheckbox;
use layer_ui_kit::components::charts::paint_histogram_chart;
use layer_ui_kit::components::controls::TextRole;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

use layer_ui_kit::metrics::histogram::*;

pub struct HistogramPanel {
    pub waveform: bool,
}

impl HistogramPanel {
    pub fn new(waveform: bool) -> Self { Self { waveform } }
}

impl PanelModule for HistogramPanel {
    fn panel(&self) -> Panel {
        if self.waveform { Panel::Waveform } else { Panel::Histogram }
    }

    fn deps(&self) -> PanelDeps { PanelDeps::HISTOGRAMS }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let t = ctx.metrics;
        let h = t.spacing.panel_inset * 2.0
            + t.control_height * 2.0
            + CHART_MAX_HEIGHT
            + t.typography.label.line_height
            + MEASURE_LOG_ROW_HEIGHT
            + t.spacing.sm * MEASURE_GAP_COUNT;
        (h, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT {
            return;
        }
        let waveform = self.waveform;
        let m = ctx.theme.metrics;
        let pad = m.spacing.panel_inset;
        let content = place(body, Span::inset(pad, MIN_CONTENT_WIDTH), Span::FILL);
        let inner_w = content.width;
        let halves = Grid::new(2, m.control_height).gap(m.spacing.sm, 0.0).min_cell(MIN_DROPDOWN_WIDTH);
        let snapshot = ctx.snapshot;
        let loc = &snapshot.settings.localization;
        let view = if waveform {
            &snapshot.histograms.waveform
        } else {
            &snapshot.histograms.histogram
        };
        let shared_clip = &snapshot.histograms.histogram;

        let mut y = body.y + pad;
        let fallback_src = loc.text(MessageId::COMMANDS_CANVAS);
        let fallback_ch = loc.text(MessageId::RESOURCES_PARAMETER_CURVES_CURVE_0);
        let src_label = view.sources.get(view.source as usize).map_or(&*fallback_src, |s| s.as_ref());
        let ch_label = view.channels.get(view.channel as usize).map_or(&*fallback_ch, |s| s.as_ref());
        let next_src = if view.sources.is_empty() {
            0
        } else {
            ((view.source as usize + 1) % view.sources.len()) as u8
        };
        let next_ch = if view.channels.is_empty() {
            0
        } else {
            ((view.channel as usize + 1) % view.channels.len()) as u8
        };
        let src_action = UiAction::Histogram { action: HistogramAction::Source { index: next_src } };
        ctx.menu_button(halves.cell(inner_w, 0).translate(content.x, y), None, src_label, Some(src_action));
        let ch_action = if waveform {
            HistogramAction::WaveformChannel { index: next_ch }
        } else {
            HistogramAction::Channel { index: next_ch }
        };
        let ch_ui = UiAction::Histogram { action: ch_action };
        ctx.menu_button(halves.cell(inner_w, 1).translate(content.x, y), None, ch_label, Some(ch_ui));
        y += m.control_height + m.spacing.sm;

        let footer_need = m.typography.label.line_height
            + m.spacing.sm * 2.0
            + FOOTER_LOG_RESERVE
            + m.control_height
            + pad;
        let chart_h = (body.max_y() - y - footer_need).clamp(CHART_MIN_HEIGHT, CHART_MAX_HEIGHT);
        let chart_r = Rect::new(content.x, y, inner_w, chart_h);
        let bins = view
            .data
            .as_ref()
            .map(|hist| hist.channels[(view.channel as usize).min(3)].bins.as_slice());
        paint_histogram_chart(&mut ctx.paint, ctx.theme, chart_r, bins, view.logarithmic);
        ctx.record(ElementKind::CustomDrawing, chart_r, None);
        y = chart_r.max_y() + m.spacing.sm;

        let ax0 = if view.axis[0].is_empty() { "0" } else { view.axis[0].as_str() };
        let ax1 = if view.axis[1].is_empty() { "1" } else { view.axis[1].as_str() };
        let axis_r = Rect::new(content.x, y, inner_w, m.typography.sm.line_height);
        ctx.label_value_row(axis_r, ax0, TextRole::TinySecondary, ax1, TextRole::TinySecondary);
        y += m.typography.header.line_height;

        let fallback_log = loc.text(MessageId::NATIVE_COLOR_LOG_COUNTS);
        let log_label = view.labels.first().map_or(&*fallback_log, |s| s.as_ref());
        let log_r = Rect::new(content.x, y, inner_w, m.typography.title.line_height);
        let log_action = UiAction::Histogram {
            action: if waveform {
                HistogramAction::WaveformLogarithmic { enabled: !view.logarithmic }
            } else {
                HistogramAction::Logarithmic { enabled: !view.logarithmic }
            },
        };
        let log_state = ctx.interaction_for_action(&log_action, None);
        let box_r = Checkbox {
            class: CapyCheckbox::Compact,
            rect: log_r,
            checked: view.logarithmic,
            label: Some(log_label),
            state: log_state,
        }
        .paint(&mut ctx.paint, ctx.theme);
        let log_tr = Rect::new(
            box_r.max_x() + m.spacing.md,
            log_r.y + m.spacing.xs,
            (inner_w - LOG_LABEL_OFFSET).max(LOG_LABEL_MIN_WIDTH),
            m.typography.label.line_height,
        );
        ctx.record(ElementKind::Toggle, log_r, None);
        ctx.record(ElementKind::TextRun, log_tr, Some(log_label));
        ctx.push_action_hit(log_r, log_action);
        y += LOG_ROW_STEP;

        let foot_h = m.control_height;
        let tog_w = TOGGLE_WIDTH;
        let status_r = Rect::new(
            content.x,
            y + m.spacing.md,
            (inner_w - tog_w * 2.0 - m.spacing.lg).max(STATUS_MIN_WIDTH),
            m.typography.label.line_height,
        );
        let status_text = if view.status.is_empty() {
            view.description.as_str()
        } else {
            view.status.as_ref()
        };
        ctx.text(status_r, status_text, TextRole::SmallSecondary, TextAlign::Start);

        let toggles = [
            (
                shared_clip.shadows,
                "layer-shadows-symbolic",
                HistogramAction::Shadows { enabled: !shared_clip.shadows },
            ),
            (
                shared_clip.highlights,
                "layer-highlights-symbolic",
                HistogramAction::Highlights { enabled: !shared_clip.highlights },
            ),
        ];
        for (idx, (active, icon, action)) in toggles.into_iter().enumerate() {
            let gap = if idx == 0 { m.spacing.xs } else { 0.0 };
            let x = body.max_x() - pad - tog_w * (2 - idx) as f32 - gap;
            let br = Rect::new(x, y, tog_w, foot_h);
            let ui_action = UiAction::Histogram { action };
            let state = ctx
                .interaction_for_action(&ui_action, None)
                .with(Interaction::SELECTED, active);
            ctx.icon_button(ElementKind::Toggle, br, m.radius.control, icon, m.icon.sm, state, false);
            ctx.push_action_hit(br, ui_action);
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(None, None, event)
    }
}
