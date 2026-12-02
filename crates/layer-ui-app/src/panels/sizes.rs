use layer_ui::{NumericControl, Panel, PanelScrollMeasurement, TileStyle, UiAction, brush_size_presets};
use ctk_scene::{Color, Rect, TextAlign};
use ctk::{ScrollView, SliderGroup, SliderId};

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
        let h = ctx.theme.panel_content_inset * 2.0 + ctx.theme.size_slider_height + 12.0 + grid_h;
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
    let pad = theme.panel_content_inset;
    let inner_w = (body.width - pad * 2.0).max(16.0);
    let viewport = Rect::new(body.x + pad, body.y + pad, inner_w, (body.height - pad * 2.0).max(16.0));
    let presets: Vec<_> = brush_size_presets().collect();
    let gap = TileStyle::Small.gap();
    let tile_h = theme.size_tile_height;
    let cols = ((inner_w + gap) / (theme.tile_size + gap)).floor().max(1.0) as usize;
    let rows = presets.len().div_ceil(cols);
    let slider_h = theme.size_slider_height;
    let grid_y_off = slider_h + theme.size_grid_top_gap;
    let grid_h = rows as f32 * tile_h + rows.saturating_sub(1) as f32 * gap;
    let content_h = (grid_y_off + grid_h).max(viewport.height);

    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::SIZES, viewport, content_h);

    let current = ctx.snapshot.brush.brush.diameter;
    paint_numeric_slider(
        ctx,
        NumericSliderProps {
            id: SliderId::ToolSetting("size"),
            label: "Size",
            numeric: &NumericControl::brush_size(),
            base_value: current,
            rect: Rect::new(viewport.x, viewport.y, inner_w, slider_h),
            target: PaintTarget::scrolled(scroll_tx, scroll_clip, scroll_id, scroll_y),
        },
    );

    let cell_w = ((inner_w - gap * (cols.saturating_sub(1)) as f32) / cols as f32).max(28.0);
    for (idx, preset) in presets.iter().enumerate() {
        let rx = viewport.x + (idx % cols) as f32 * (cell_w + gap);
        let ry = viewport.y + grid_y_off + (idx / cols) as f32 * (tile_h + gap);
        let screen_y = ry - scroll_y;
        if screen_y + tile_h < viewport.y - tile_h || screen_y > viewport.max_y() + tile_h {
            continue;
        }
        let r = Rect::new(rx, ry, cell_w, tile_h);
        let selected = (current - preset.value).abs() < 0.05;
        ctx.selectable_quad(r, theme.control_radius, selected, theme.border_emphasis, scroll_tx, scroll_clip);
        let dot_d = preset.preview_diameter.clamp(2.0, (cell_w - theme.gap_lg).min(24.0));
        let dot_r = Rect::new(r.x + (r.width - dot_d) * 0.5, r.y + (26.0 - dot_d) * 0.5 + theme.gap_xs, dot_d, dot_d);
        let fg = if selected { ctx.colors.accent } else { ctx.colors.text };
        ctx.circle(dot_r, Color(fg).with_alpha(0.75).to_array(), [0.0; 4], 0.0, scroll_tx, scroll_clip);
        let label_r = Rect::new(r.x + theme.gap_xs, r.max_y() - theme.line_height_md, (r.width - theme.gap_sm).max(8.0), theme.line_height_xs);
        ctx.text(preset.label.as_str(), label_r, theme.font_xs, fg, theme.weight_regular, TextAlign::Center, Some(1), scroll_tx, scroll_clip);
        ctx.record(ElementKind::Button, r, None);
        ctx.record(ElementKind::CustomDrawing, dot_r, None);
        ctx.record(ElementKind::TextRun, label_r, Some(preset.label.as_str()));
        if ctx.interactive {
            ctx.hits.push(
                Rect::new(r.x + ctx.translation[0], screen_y + ctx.translation[1], r.width, r.height),
                true,
                Some(scroll_id),
                crate::hit::HitTarget::ActionButton {
                    action: UiAction::SetBrushSize { value: preset.value },
                },
            );
        }
    }
}
