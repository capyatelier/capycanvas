use ctk::{Interaction, Span, hash_key, place};
use ctk_scene::Rect;
use layer_ui::{
    MessageId, Panel, PanelControl, ToolbarNumericBinding, UiAction,
};
use layer_ui_kit::components::brush_slider::toolbar_binding_value;
use layer_ui_kit::components::charts::{
    BrushSizeGrid, paint_size_preset_tile_flat,
};
use layer_ui_kit::metrics::sizes::*;

use crate::SliderId;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{bind_panel_button, PanelButtonOptions};

pub(super) const POLICY_PRESET_MATCH_EPSILON: f32 = 0.05;

pub(super) fn sizes_visibility(snapshot: &layer_ui::UiSnapshot) -> (bool, bool) {
    let cfg = snapshot.layout.workspace.layout.panel(Panel::Sizes).ok();
    (cfg.is_some_and(|c| c.shows(PanelControl::BrushSize)), cfg.is_none_or(|c| c.shows(PanelControl::SizePresets)))
}

pub(super) fn paint(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
    let m = ctx.theme.metrics;
    let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
    let viewport = place(body, inset, inset);
    let (show_slider, show_presets) = sizes_visibility(ctx.snapshot);
    let grid = BrushSizeGrid::new(viewport.width, show_slider, show_presets, &m);
    let brush = &ctx.snapshot.brush;
    let current = toolbar_binding_value(ToolbarNumericBinding::BrushSize, &brush.tool_settings, brush.brush.diameter, brush.brush.opacity);
    let numeric = ToolbarNumericBinding::BrushSize.numeric_in(&brush.tool_settings);
    let outline_label = ctx.snapshot.settings.localization.text(MessageId::RESOURCES_PATH_WIDTH);
    let size_label = brush.setting("size")
        .filter(|setting| setting.label == outline_label)
        .map(|setting| setting.label.clone())
        .unwrap_or_else(|| ctx.snapshot.settings.localization.text(MessageId::WORKSPACE_CONTROL_BRUSH_SIZE));
    ctx.with_scroll(viewport, grid.height().max(viewport.height), |ctx, scope| {
        if let Some(r) = grid.slider_rect(viewport) {
            ctx.numeric_slider(SliderId::ToolSetting("size"), size_label.as_ref(), &numeric, current, r, true);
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
