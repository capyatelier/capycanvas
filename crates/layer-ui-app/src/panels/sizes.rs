use ctk::{Interaction, Span, hash_key, place};
use ctk_scene::Rect;
use layer_ui::{
    MessageId, Panel, PanelControl, ToolbarNumericBinding, UiAction,
};
use layer_ui_kit::components::charts::{
    BrushSizeGrid, paint_size_preset_tile_flat,
};
use layer_ui_kit::metrics::sizes::*;

use crate::SliderId;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{bind_panel_button, PanelButtonOptions};

pub(super) fn sizes_visibility(snapshot: &layer_ui::UiSnapshot) -> (bool, bool) {
    let cfg = snapshot.layout.workspace.layout.panel(Panel::Sizes).ok();
    let slider = cfg.is_some_and(|c| c.shows(PanelControl::BrushSize));
    let presets = cfg.is_none_or(|c| c.shows(PanelControl::SizePresets)) || !slider;
    (slider, presets)
}

pub(super) fn paint(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
    let m = ctx.theme.metrics;
    let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
    let viewport = place(body, inset, inset);
    let (show_slider, show_presets) = sizes_visibility(ctx.snapshot);
    let grid = BrushSizeGrid::new(viewport.width, show_slider, show_presets, &m);
    let brush = &ctx.snapshot.brush;
    let bound = ToolbarNumericBinding::BrushSize.bound_setting(&brush.tool_settings);
    let current = bound.map_or(brush.brush.diameter, |setting| setting.value);
    let numeric = ToolbarNumericBinding::BrushSize.numeric_in(&brush.tool_settings);
    let outline_label = ctx.snapshot.settings.localization.text(MessageId::RESOURCES_PATH_WIDTH);
    let size_label = brush.setting("size")
        .filter(|setting| setting.label == outline_label)
        .map(|setting| setting.label.clone())
        .unwrap_or_else(|| ctx.snapshot.settings.localization.text(MessageId::WORKSPACE_CONTROL_BRUSH_SIZE));
    ctx.with_scroll(viewport, grid.height().max(viewport.height), |ctx, scope| {
        if let Some(r) = grid.slider_rect(viewport) {
            ctx.numeric_slider(SliderId::ToolSetting(bound.map_or("size", |setting| setting.id)), size_label.as_ref(), &numeric, current, r, bound.is_some());
        }
        for (idx, preset, r) in grid.visible(viewport, scope.offset_y) {
            let layer_ui::SizePresetState { enabled, selected } = ToolbarNumericBinding::size_preset(&brush.tool_settings, brush.brush.diameter, preset.value);
            let key = hash_key((1u8, idx));
            let state = ctx.action_state(key, enabled).with(Interaction::SELECTED, selected);
            let label = preset.label.as_str();
            let (dot_r, label_r) = paint_size_preset_tile_flat(&mut ctx.paint, ctx.theme, r, preset.preview_diameter, label, selected, state);
            ctx.record(ElementKind::Button, r, None);
            ctx.record(ElementKind::CustomDrawing, dot_r, None);
            ctx.record(ElementKind::TextRun, label_r, Some(label));
            bind_panel_button(ctx, r, key, UiAction::SetBrushSize { value: preset.value }, &format!("{label} px"), PanelButtonOptions { enabled, author_id: Some(&format!("size-preset-{label}")), ..Default::default() });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WorkspaceHost;
    use crate::panels::PanelPart;
    use crate::tests::{apply_host_measurements, test_session_with_preset};
    use layer_ui::{CustomizationAction, PanelContent, Platform, WorkspacePreset, WorkspaceState};

    #[test]
    fn saved_sizes_visibility_keeps_slider_never_empties_panel_and_roundtrips_bytes() {
        let viewport = [1440.0_f32, 900.0_f32];
        let cases = [
            (vec![PanelControl::BrushSize, PanelControl::SizePresets], (true, true)),
            (vec![PanelControl::SizePresets], (false, true)),
            (vec![PanelControl::BrushSize], (true, false)),
            (Vec::new(), (false, true)),
        ];
        for (visible, expected) in cases {
            let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
            session.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Sizes, visible: true } }).unwrap();
            let group = session.state().workspace.layout.panel_group(Panel::Sizes).unwrap();
            session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Sizes }).unwrap();

            let mut saved = session.state().workspace.clone();
            saved.layout.panels.iter_mut().find(|p| p.id == Panel::Sizes).unwrap().content = PanelContent::Controls { visible: visible.clone() };
            let saved_bytes = serde_json::to_vec(&saved).unwrap();
            let saved_visible_bytes = serde_json::to_vec(&saved.layout.panel(Panel::Sizes).unwrap().content).unwrap();

            let restored: WorkspaceState = serde_json::from_slice(&saved_bytes).unwrap();
            restored.validate().unwrap();
            session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(restored) }).unwrap();

            let snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
            assert_eq!(sizes_visibility(&snap), expected, "visible={visible:?}");

            let mut host = WorkspaceHost::new();
            host.set_reduced_motion(true);
            host.update_snapshot(snap, 0);
            let _ = host.build_scene(viewport, 1.0, Some(true), 0);
            let has_slider = host.latest_layout().hits.iter().any(|(_, hit)| matches!(
                host.latest_layout().parts.panel(*hit),
                Some((Panel::Sizes, PanelPart::Slider { id: SliderId::ToolSetting("size"), .. }))
            ));
            let has_preset = host.latest_layout().hits.iter().any(|(_, hit)| matches!(
                host.latest_layout().parts.panel(*hit),
                Some((Panel::Sizes, PanelPart::Action { action: UiAction::SetBrushSize { .. }, .. }))
            ));
            assert_eq!((has_slider, has_preset), expected, "painted parts for visible={visible:?}");

            let resaved_visible_bytes = serde_json::to_vec(&session.state().workspace.layout.panel(Panel::Sizes).unwrap().content).unwrap();
            assert_eq!(resaved_visible_bytes, saved_visible_bytes, "resaved visible list changed for {visible:?}");
        }
    }
}
