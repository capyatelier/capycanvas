use ctk::{Interaction, ScrollAreaKey, ScrollView, SliderGroup, Span, Update, hash_key, place};
use ctk_scene::Rect;
use layer_ui::{
    MessageId, NumericControl, Panel, PanelControl, PanelScrollMeasurement, UiAction,
};
use layer_ui_kit::components::charts::{
    BrushSizeGrid, paint_size_preset_tile_flat,
};
use layer_ui_kit::metrics::sizes::*;

use crate::SliderId;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, AppSliderGroup, PanelEvent, PanelMeasureContext, PanelModule,
    bind_panel_button, PanelButtonOptions, dispatch_standard_panel_event,
};

const POLICY_PRESET_MATCH_EPSILON: f32 = 0.05;

pub struct SizesPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView,
}

impl SizesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        let sliders = SliderGroup::with_filter(|id| matches!(id, SliderId::ToolSetting("size")));
        Self { sliders, scroll: ScrollView::new(scroll_key) }
    }
}

fn sizes_visibility(snapshot: &layer_ui::UiSnapshot) -> (bool, bool) {
    let cfg = snapshot.layout.workspace.layout.panel(Panel::Sizes).ok();
    (cfg.is_some_and(|c| c.shows(PanelControl::BrushSize)), cfg.is_none_or(|c| c.shows(PanelControl::SizePresets)))
}

impl PanelModule for SizesPanel {

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let (show_slider, show_presets) = sizes_visibility(ctx.snapshot);
        let h = BrushSizeGrid::new(ctx.inner_width, show_slider, show_presets, ctx.metrics).height()
            + ctx.metrics.spacing.panel_inset * 2.0;
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
        let m = ctx.theme.metrics;
        let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
        let viewport = place(body, inset, inset);
        let (show_slider, show_presets) = sizes_visibility(ctx.snapshot);
        let grid = BrushSizeGrid::new(viewport.width, show_slider, show_presets, &m);
        let current = ctx.snapshot.brush.brush.diameter;
        let size_label = ctx.snapshot.settings.localization.text(MessageId::WORKSPACE_CONTROL_BRUSH_SIZE);
        ctx.with_scroll(viewport, grid.height().max(viewport.height), |ctx, scope| {
            if show_slider {
                let r = Rect::new(viewport.x, viewport.y, viewport.width, SLIDER_HEIGHT);
                ctx.numeric_slider(SliderId::ToolSetting("size"), size_label.as_ref(), &NumericControl::brush_size(), current, r);
            }
            for (idx, preset, r) in grid.visible(viewport, scope.offset_y) {
                let selected = (current - preset.value).abs() < POLICY_PRESET_MATCH_EPSILON;
                let key = hash_key((1u8, idx));
                let state = ctx.interaction_for_action(key, None).with(Interaction::SELECTED, selected);
                let label = preset.label.as_str();
                let (dot_r, label_r) = paint_size_preset_tile_flat(&mut ctx.paint, ctx.theme, r, preset.preview_diameter, label, selected, state);
                ctx.record(ElementKind::Button, r, None);
                ctx.record(ElementKind::CustomDrawing, dot_r, None);
                ctx.record(ElementKind::TextRun, label_r, Some(label));
                bind_panel_button(ctx, r, key, UiAction::SetBrushSize { value: preset.value }, &format!("{label} px"), PanelButtonOptions { author_id: Some(&format!("size-preset-{label}")), ..Default::default() });
            }
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), event)
    }
}
