use ctk::{Grid, Interaction, ScrollView, SliderGroup, Span, Update, place};
use ctk_scene::Rect;
use layer_ui::{
    MessageId, NumericControl, Panel, PanelScrollMeasurement, TileStyle, UiAction,
    brush_size_presets,
};
use layer_ui_kit::components::controls::paint_size_preset_tile;

use crate::SliderId;
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

use layer_ui_kit::metrics::sizes::*;

const POLICY_PRESET_MATCH_EPSILON: f32 = 0.05;

pub struct SizesPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView<AppIntent>,
}

impl SizesPanel {
    pub fn new() -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| matches!(id, SliderId::ToolSetting("size"))),
            scroll: ScrollView::new(scroll_keys::SIZES),
        }
    }
}

impl PanelModule for SizesPanel {
    fn panel(&self) -> Panel { Panel::Sizes }
    fn deps(&self) -> PanelDeps { PanelDeps::BRUSH_STATE }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let m = ctx.metrics;
        let gap = TileStyle::Small.gap();
        let cols = ((ctx.inner_width + gap) / (m.tile_size + gap)).floor().max(1.0) as usize;
        let rows = 40usize.div_ceil(cols);
        let grid_h = rows as f32 * TILE_HEIGHT + rows.saturating_sub(1) as f32 * gap;
        let h = m.spacing.panel_inset * 2.0 + SLIDER_HEIGHT + MEASURE_GAP + grid_h;
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE {
            return;
        }
        let m = ctx.theme.metrics;
        let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
        let viewport = place(body, inset, inset);
        let presets: Vec<_> = brush_size_presets().collect();
        let gap = TileStyle::Small.gap();
        let tile_h = TILE_HEIGHT;
        let cols = ((viewport.width + gap) / (m.tile_size + gap)).floor().max(1.0) as usize;
        let grid = Grid::new(cols, tile_h).gap(gap, gap).min_cell(MIN_CELL_WIDTH);
        let slider_h = SLIDER_HEIGHT;
        let grid_y_off = slider_h + GRID_TOP_GAP;
        let current = ctx.snapshot.brush.brush.diameter;
        let size_label = ctx.snapshot.settings.localization.text(MessageId::TOOL_CONTROL_GROUP_SIZE);
        let content_h = grid_y_off + grid.height(presets.len());

        ctx.with_scroll(scroll_keys::SIZES, viewport, content_h, |ctx, scope| {
            let scroll_y = scope.offset_y;
            let slider_r = Rect::new(viewport.x, viewport.y, viewport.width, slider_h);
            ctx.numeric_slider(
                SliderId::ToolSetting("size"),
                size_label.as_ref(),
                &NumericControl::brush_size(),
                current,
                slider_r,
            );

            for (idx, preset) in presets.iter().enumerate() {
                let r = grid.cell(viewport.width, idx).translate(viewport.x, viewport.y + grid_y_off);
                let screen_y = r.y - scroll_y;
                if screen_y + tile_h < viewport.y - tile_h || screen_y > viewport.max_y() + tile_h {
                    continue;
                }
                let selected = (current - preset.value).abs() < POLICY_PRESET_MATCH_EPSILON;
                let action = UiAction::SetBrushSize { value: preset.value };
                let state = ctx
                    .interaction_for_action(&action, None)
                    .with(Interaction::SELECTED, selected);
                let (dot_r, label_r) = paint_size_preset_tile(
                    &mut ctx.paint,
                    ctx.theme,
                    r,
                    preset.preview_diameter,
                    preset.label.as_str(),
                    state,
                );
                ctx.record(ElementKind::Button, r, None);
                ctx.record(ElementKind::CustomDrawing, dot_r, None);
                ctx.record(ElementKind::TextRun, label_r, Some(preset.label.as_str()));
                ctx.push_action_hit(r, action);
            }
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), event)
    }
}
