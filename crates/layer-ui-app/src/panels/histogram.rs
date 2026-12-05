use ctk::{Checkbox, Grid, Interaction, Span, Update, hash_key, place};
use ctk_scene::{Rect, TextAlign};
use layer_ui::{ContextMenu, HistogramAction, MessageId, PanelScrollMeasurement, UiAction};
use layer_ui_kit::CapyCheckbox;
use layer_ui_kit::components::charts::{
    paint_flat_icon_button, paint_histogram_chart, paint_waveform_chart,
};
use layer_ui_kit::components::controls::TextRole;
use layer_ui_kit::metrics::histogram::*;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event, menu_choice, paint_context_menu_button,
};

pub struct HistogramPanel {
    pub waveform: bool,
}

impl HistogramPanel {
    pub fn new(waveform: bool) -> Self { Self { waveform } }
}

impl PanelModule for HistogramPanel {

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let t = ctx.metrics;
        let h = t.spacing.panel_inset * 2.0 + t.control_height * 2.0 + CHART_MAX_HEIGHT
            + t.typography.label.line_height + MEASURE_LOG_ROW_HEIGHT + t.spacing.sm * MEASURE_GAP_COUNT;
        (h, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return; }
        let (waveform, m) = (self.waveform, ctx.theme.metrics);
        let pad = m.spacing.panel_inset;
        let content = place(body, Span::inset(pad, MIN_CONTENT_WIDTH), Span::FILL);
        let inner_w = content.width;
        let halves = Grid::new(2, m.control_height).gap(m.spacing.sm, 0.0).min_cell(MIN_DROPDOWN_WIDTH);
        let loc = &ctx.snapshot.settings.localization;
        let view = if waveform { &ctx.snapshot.histograms.waveform } else { &ctx.snapshot.histograms.histogram };
        let shared_clip = &ctx.snapshot.histograms.histogram;
        let hist = |action| UiAction::Histogram { action };

        let mut y = body.y + pad;
        let fb_src = loc.text(MessageId::COMMANDS_CANVAS);
        let fb_ch = loc.text(MessageId::RESOURCES_PARAMETER_CURVES_CURVE_0);
        let src_label = view.sources.get(view.source as usize).map_or(&*fb_src, |s| s.as_ref());
        let ch_label = view.channels.get(view.channel as usize).map_or(&*fb_ch, |s| s.as_ref());
        let source_label = loc.text(MessageId::TOOLBAR_SOURCE);
        let channel_label = loc.text(MessageId::NATIVE_COLOR_CHANNEL);
        let source = ContextMenu { title: source_label.to_string(), sections: vec![view.sources.iter().enumerate().map(|(i, label)| menu_choice(label.to_string(), hist(HistogramAction::Source { index: i as u8 }), i == view.source as usize)).collect()] };
        let channel = ContextMenu { title: channel_label.to_string(), sections: vec![view.channels.iter().enumerate().map(|(i, label)| {
            let action = if waveform { HistogramAction::WaveformChannel { index: i as u8 } } else { HistogramAction::Channel { index: i as u8 } };
            menu_choice(label.to_string(), hist(action), i == view.channel as usize)
        }).collect()] };
        paint_context_menu_button(ctx, halves.cell(inner_w, 0).translate(content.x, y), None, src_label, hash_key(("scope-source", waveform)), (!view.sources.is_empty()).then_some(source));
        paint_context_menu_button(ctx, halves.cell(inner_w, 1).translate(content.x, y), None, ch_label, hash_key(("scope-channel", waveform)), (!view.channels.is_empty()).then_some(channel));
        y += m.control_height + m.spacing.sm;

        let footer_need = m.spacing.sm * 2.0 + FOOTER_LOG_RESERVE + m.control_height + pad;
        let chart_r = Rect::new(content.x, y, inner_w, (body.max_y() - y - footer_need).clamp(CHART_MIN_HEIGHT, CHART_MAX_HEIGHT));
        if waveform {
            ctx.output.waveform_request = ctx.snapshot.waveform_request(ctx.theme.palette.dark);
            let tex = ctx.output.waveform_request.as_ref().and_then(|source| {
                ctx.shared.waveform_texture.filter(|(rev, ..)| *rev == source.revision).map(|(_, tex, ..)| tex)
            });
            paint_waveform_chart(&mut ctx.paint, ctx.theme, chart_r, tex, &view.axis);
        } else {
            paint_histogram_chart(&mut ctx.paint, ctx.theme, chart_r, &view.histogram_plot(), &view.axis);
        }
        ctx.record(ElementKind::CustomDrawing, chart_r, None);
        y = chart_r.max_y() + m.spacing.sm;

        let fb_log = loc.text(MessageId::NATIVE_COLOR_LOG_COUNTS);
        let log_label = view.labels.first().map_or(&*fb_log, |s| s.as_ref());
        let log_r = Rect::new(content.x, y, inner_w, m.typography.title.line_height);
        let log_ui = hist(if waveform { HistogramAction::WaveformLogarithmic { enabled: !view.logarithmic } } else { HistogramAction::Logarithmic { enabled: !view.logarithmic } });
        let log_key = hash_key(3u8);
        let state = ctx.interaction_for_action(log_key, None);
        let box_r = Checkbox { class: CapyCheckbox::Standard, rect: log_r, checked: view.logarithmic, label: Some(log_label), state }
            .paint(&mut ctx.paint, ctx.theme);
        let log_tr = Rect::new(box_r.max_x() + m.spacing.md, log_r.y + m.spacing.xs, (inner_w - LOG_LABEL_OFFSET).max(LOG_LABEL_MIN_WIDTH), m.typography.label.line_height);
        ctx.record(ElementKind::Toggle, log_r, None);
        ctx.record(ElementKind::TextRun, log_tr, Some(log_label));
        ctx.push_action_hit(log_r, log_key, log_ui);
        y += LOG_ROW_STEP;

        let status_r = Rect::new(content.x, y + m.spacing.md, (inner_w - TOGGLE_WIDTH * 2.0 - m.spacing.lg).max(STATUS_MIN_WIDTH), m.typography.label.line_height);
        let status = if view.status.is_empty() { view.description.as_str() } else { view.status.as_ref() };
        ctx.text(status_r, status, TextRole::SmallSecondary, TextAlign::Start);

        let toggles = [
            (shared_clip.shadows, "layer-tonal-shadows-symbolic", HistogramAction::Shadows { enabled: !shared_clip.shadows }),
            (shared_clip.highlights, "layer-tonal-highlights-symbolic", HistogramAction::Highlights { enabled: !shared_clip.highlights }),
        ];
        for (idx, (active, icon, action)) in toggles.into_iter().enumerate() {
            let gap = if idx == 0 { m.spacing.xs } else { 0.0 };
            let br = Rect::new(body.max_x() - pad - TOGGLE_WIDTH * (2 - idx) as f32 - gap, y, TOGGLE_WIDTH, m.control_height);
            let key = hash_key((4u8, idx));
            let st = ctx.interaction_for_action(key, None).with(Interaction::SELECTED, active);
            paint_flat_icon_button(&mut ctx.paint, ctx.theme, br, icon, m.icon.md, st);
            ctx.record(ElementKind::Toggle, br, Some(icon));
            ctx.push_action_hit(br, key, hist(action));
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(None, None, event)
    }
}
