use ctk::{Grid, Interaction, ScrollAreaKey, ScrollView, SliderGroup, Span, Update, hash_key, place};
use ctk_scene::Rect;
use layer_ui::{
    MessageId, NumericControl, Panel, PanelControl, PanelScrollMeasurement, TileStyle, UiAction,
    brush_size_presets,
};
use layer_ui_kit::components::charts::{
    paint_size_preset_tile_flat, sizes_measured_height, sizes_preset_cols,
};
use layer_ui_kit::metrics::sizes::*;

use crate::SliderId;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

const POLICY_PRESET_MATCH_EPSILON: f32 = 0.05;

pub struct SizesPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView<AppIntent>,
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
    fn panel(&self) -> Panel { Panel::Sizes }
    fn deps(&self) -> PanelDeps { PanelDeps::BRUSH_STATE }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let (show_slider, show_presets) = sizes_visibility(ctx.snapshot);
        let h = sizes_measured_height(ctx.inner_width, show_slider, show_presets, ctx.metrics);
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
        let m = ctx.theme.metrics;
        let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
        let viewport = place(body, inset, inset);
        let (show_slider, show_presets) = sizes_visibility(ctx.snapshot);
        let presets: Vec<_> = if show_presets { brush_size_presets().collect() } else { Vec::new() };
        let gap = TileStyle::Small.gap();
        let grid = Grid::new(sizes_preset_cols(viewport.width, m.tile_size, gap), TILE_HEIGHT)
            .gap(gap, gap)
            .min_cell(MIN_CELL_WIDTH);
        let grid_y = if show_slider { SLIDER_HEIGHT + GRID_TOP_GAP } else { 0.0 };
        let current = ctx.snapshot.brush.brush.diameter;
        let size_label = ctx.snapshot.settings.localization.text(MessageId::WORKSPACE_CONTROL_BRUSH_SIZE);
        let content_h = (grid_y + if show_presets { grid.height(presets.len()) } else { 0.0 }).max(viewport.height);

        ctx.with_scroll(viewport, content_h, |ctx, scope| {
            if show_slider {
                let r = Rect::new(viewport.x, viewport.y, viewport.width, SLIDER_HEIGHT);
                ctx.numeric_slider(SliderId::ToolSetting("size"), size_label.as_ref(), &NumericControl::brush_size(), current, r);
            }
            if !show_presets { return; }
            for (idx, preset) in presets.iter().enumerate() {
                let r = grid.cell(viewport.width, idx).translate(viewport.x, viewport.y + grid_y);
                let sy = r.y - scope.offset_y;
                if sy + TILE_HEIGHT < viewport.y - TILE_HEIGHT || sy > viewport.max_y() + TILE_HEIGHT { continue; }
                let selected = (current - preset.value).abs() < POLICY_PRESET_MATCH_EPSILON;
                let key = hash_key((1u8, idx));
                let state = ctx.interaction_for_action(key, None).with(Interaction::SELECTED, selected);
                let label = preset.label.as_str();
                let (dot_r, label_r) = paint_size_preset_tile_flat(&mut ctx.paint, ctx.theme, r, preset.preview_diameter, label, selected, state);
                ctx.record(ElementKind::Button, r, None);
                ctx.record(ElementKind::CustomDrawing, dot_r, None);
                ctx.record(ElementKind::TextRun, label_r, Some(label));
                ctx.push_action_hit(r, key, UiAction::SetBrushSize { value: preset.value });
            }
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), event)
    }
}
