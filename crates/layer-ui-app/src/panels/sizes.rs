use layer_ui::{NumericControl, Panel, PanelScrollMeasurement, TileStyle, UiAction, brush_size_presets};
use ctk_scene::{Color, Rect, TextAlign};
use ctk::{Grid, ScrollView, SliderGroup, Span, SubtreePaint, place};

use crate::SliderId;
use crate::inventory::ElementKind;
use crate::panel_ctx::{
    NumericSliderProps, PaintTarget, PanelContentContext, paint_numeric_slider, scroll_keys,
};
use crate::panels::{AppMsg, AppSliderGroup, PanelDeps, PanelMeasureContext, PanelView};

pub struct SizesPanel {
    sliders: AppSliderGroup,
    scroll: ScrollView<AppMsg>,
}

impl SizesPanel {
    pub fn new() -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| matches!(id, SliderId::ToolSetting("size"))),
            scroll: ScrollView::new(scroll_keys::SIZES),
        }
    }
}

impl PanelView for SizesPanel {
    fn panel(&self) -> Panel {
        Panel::Sizes
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::BRUSH_STATE
    }

    fn scroll_view(&self) -> Option<&ScrollView<AppMsg>> {
        Some(&self.scroll)
    }

    fn scroll_view_mut(&mut self) -> Option<&mut ScrollView<AppMsg>> {
        Some(&mut self.scroll)
    }

    fn slider_group(&self) -> Option<&AppSliderGroup> {
        Some(&self.sliders)
    }

    fn slider_group_mut(&mut self) -> Option<&mut AppSliderGroup> {
        Some(&mut self.sliders)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let gap = TileStyle::Small.gap();
        let cols = ((ctx.inner_width + gap) / (ctx.theme.tile_size + gap)).floor().max(1.0) as usize;
        let rows = 40usize.div_ceil(cols);
        let grid_h = rows as f32 * ctx.theme.size_tile_height + rows.saturating_sub(1) as f32 * gap;
        let h = ctx.theme.spacing.panel_inset * 2.0 + ctx.theme.size_slider_height + 12.0 + grid_h;
        (
            h,
            Some(PanelScrollMeasurement {
                fixed_height: 0.0,
                unit_height: 0.0,
            }),
        )
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_sizes_panel(ctx, body);
    }
}

pub fn paint_sizes_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 24.0 || body.height < 24.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.spacing.panel_inset;
    let viewport = place(body, Span::inset(pad, 16.0), Span::inset(pad, 16.0));
    let presets: Vec<_> = brush_size_presets().collect();
    let gap = TileStyle::Small.gap();
    let tile_h = theme.size_tile_height;
    let cols = ((viewport.width + gap) / (theme.tile_size + gap)).floor().max(1.0) as usize;
    let grid = Grid::new(cols, tile_h).gap(gap, gap).min_cell(28.0);
    let slider_h = theme.size_slider_height;
    let grid_y_off = slider_h + theme.size_grid_top_gap;

    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::SIZES, viewport, grid_y_off + grid.height(presets.len()));

    let current = ctx.snapshot.brush.brush.diameter;
    paint_numeric_slider(
        ctx,
        NumericSliderProps {
            id: SliderId::ToolSetting("size"),
            label: "Size",
            numeric: &NumericControl::brush_size(),
            base_value: current,
            rect: Rect::new(viewport.x, viewport.y, viewport.width, slider_h),
            target: PaintTarget::scrolled(scroll_tx, scroll_clip, scroll_id, scroll_y),
        },
    );

    for (idx, preset) in presets.iter().enumerate() {
        let r = grid.cell(viewport.width, idx).translate(viewport.x, viewport.y + grid_y_off);
        let screen_y = r.y - scroll_y;
        if screen_y + tile_h < viewport.y - tile_h || screen_y > viewport.max_y() + tile_h {
            continue;
        }
        let selected = (current - preset.value).abs() < 0.05;
        ctx.selectable_quad(r, theme.radius.control, selected, theme.border.emphasis, scroll_tx, scroll_clip);
        let dot_d = preset.preview_diameter.clamp(2.0, (r.width - theme.spacing.lg).min(24.0));
        let dot_r = Rect::new(r.x + (r.width - dot_d) * 0.5, r.y + (26.0 - dot_d) * 0.5 + theme.spacing.xs, dot_d, dot_d);
        let fg = if selected { ctx.colors.accent.0 } else { ctx.colors.text.0 };
        ctx.circle(dot_r, Color(fg).with_alpha(0.75).to_array(), [0.0; 4], 0.0, scroll_tx, scroll_clip);
        let label_r = place(
            r,
            Span::Fill { before: theme.spacing.xs, after: theme.spacing.sm - theme.spacing.xs, min: 8.0 },
            Span::End { inset: theme.typography.body.line_height - theme.typography.xs.line_height, size: theme.typography.xs.line_height },
        );
        ctx.text(preset.label.as_str(), label_r, theme.typography.xs.size, fg, theme.typography.body.weight, TextAlign::Center, Some(1), scroll_tx, scroll_clip);
        ctx.record(ElementKind::Button, r, None);
        ctx.record(ElementKind::CustomDrawing, dot_r, None);
        ctx.record(ElementKind::TextRun, label_r, Some(preset.label.as_str()));
        ctx.push_scrolled_action_hit(r, viewport, scroll_id, scroll_y, UiAction::SetBrushSize { value: preset.value });
    }
}
