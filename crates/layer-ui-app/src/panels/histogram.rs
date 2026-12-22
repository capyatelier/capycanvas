use ctk::hash_key;
use ctk_scene::{Rect, TextAlign};
use layer_ui::UiAction;
use layer_ui_kit::components::charts::{
    ScopePanelRects, ScopeToggleKind, paint_histogram_chart, paint_waveform_chart,
};
use layer_ui_kit::components::controls::TextRole;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{paint_context_menu_button, bind_panel_button, PanelButtonOptions};

impl PanelContentContext<'_> {
    pub(super) fn status_label(&mut self, rect: Rect, base: u64, author: impl FnOnce() -> String, status: &str) {
        if !self.declares_a11y() { return; }
        let Some((world, _)) = self.paint.resolve_hit_rect(rect) else { return };
        let bounds = world.intersect(self.visible_clip());
        if bounds.is_empty() { return; }
        let node = self.scoped_node(accesskit::NodeId(base));
        self.declare(None, node, || ctk::a11y::label_node(author(), status, bounds));
    }
}

pub(super) fn paint(ctx: &mut PanelContentContext<'_>, body: Rect, waveform: bool) {
    let m = ctx.theme.metrics;
    let Some(rects) = ScopePanelRects::compute(body, &m, waveform) else { return; };
    ctx.with_scroll(body, ScopePanelRects::measured_height(&m, waveform).max(body.height), |ctx, _| {
        paint_scope(ctx, rects, waveform);
    });
}

fn paint_scope(ctx: &mut PanelContentContext<'_>, rects: ScopePanelRects, waveform: bool) {
    let loc = &ctx.snapshot.settings.localization;
    let view = if waveform { &ctx.snapshot.histograms.waveform } else { &ctx.snapshot.histograms.histogram };
    let shared_clip = &ctx.snapshot.histograms.histogram;
    let hist = |action| UiAction::Histogram { action };

    for menu in rects.menu_items(view, loc) {
        paint_context_menu_button(ctx, menu.rect, layer_ui_kit::CapyMenuButton::ChoiceField, None, &menu.label, menu.key(waveform),
            menu.kind.menu(waveform, &menu.title, menu.choices, menu.selected));
    }
    let chart_r = rects.chart;
    if waveform {
        let request = ctx.snapshot.waveform_request(ctx.theme.palette.dark);
        let waveform_texture = ctx.shared.waveform_texture.get().copied();
        let stand_in_tex = waveform_texture.map(|(_, tex, ..)| tex);
        let live_tex = request.as_ref().and_then(|source| {
            waveform_texture.filter(|(rev, ..)| *rev == source.revision).map(|(_, tex, ..)| tex)
        });
        let tex = if ctx.paint.surface_in_motion() { stand_in_tex } else { live_tex };
        paint_waveform_chart(&mut ctx.paint, ctx.theme, chart_r, tex, &view.axis);
        if let Some(request) = request {
            ctx.output.waveform_request = Some(ctx.paint.motion_content(chart_r, ctk::MotionStandIn::None, |_| request));
        }
    } else {
        let labels = paint_histogram_chart(&mut ctx.paint, ctx.theme, chart_r, view.histogram_plot(), &view.axis);
        for (index, (bounds, label)) in labels.into_iter().zip(&view.axis).enumerate() {
            if !label.is_empty() {
                ctx.record(ElementKind::TextRun, bounds, Some(label));
                ctx.status_label(bounds, hash_key(("histogram-axis", index)), || format!("histogram-axis-{index}"), label);
            }
        }
    }
    ctx.record(ElementKind::CustomDrawing, chart_r, None);

    let prefix = if waveform { "waveform" } else { "histogram" };
    let [log, shadows, highlights] = rects.toggle_items(view, shared_clip, loc);
    let paint_toggle = |ctx: &mut PanelContentContext<'_>, item: &layer_ui_kit::components::charts::ScopeToggle| {
        let key = item.key();
        let state = ctx.interaction_for_action(key, None);
        let text = rects.paint_toggle(&mut ctx.paint, ctx.theme, item, state);
        ctx.record(ElementKind::Toggle, item.rect, item.icon);
        if let Some(rect) = text { ctx.record(ElementKind::TextRun, rect, Some(&item.label)); }
        bind_panel_button(ctx, item.rect, key, hist(item.kind.action(waveform, !item.active)), &item.label, PanelButtonOptions {
            role: if item.kind == ScopeToggleKind::Logarithmic { accesskit::Role::CheckBox } else { accesskit::Role::Button },
            author_id: Some(&format!("{prefix}-{}", item.name())), toggled: Some(item.active), ..Default::default()
        });
    };
    paint_toggle(ctx, &log);
    let status = if view.status.is_empty() { view.description.as_str() } else { view.status.as_ref() };
    ctx.text(rects.status, status, TextRole::BodySecondary, TextAlign::Start);
    if !status.is_empty() {
        ctx.status_label(rects.status, hash_key(("scope-status", waveform)), || format!("{prefix}-status"), status);
    }
    paint_toggle(ctx, &shadows);
    paint_toggle(ctx, &highlights);
}
