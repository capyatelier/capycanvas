use layer_ui::{Panel, PanelScrollMeasurement, ToolSetItem, ToolSetView};
use ctk_scene::{Rect, TextAlign};
use ctk::{ScrollView, VIRTUAL_OVERSCAN_ROWS, visible_row_range};

use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{AppMsg, PanelDeps, PanelMeasureContext, PanelView, brushes::paint_brushes_panel};

pub struct ToolSetPanel {
    panel: Panel,
    scroll: ScrollView<AppMsg>,
}

impl ToolSetPanel {
    pub fn new(panel: Panel) -> Self {
        let key = if panel == Panel::Brushes {
            scroll_keys::BRUSHES
        } else {
            scroll_keys::for_panel(panel)
        };
        Self {
            panel,
            scroll: ScrollView::new(key),
        }
    }
}

impl PanelView for ToolSetPanel {
    fn panel(&self) -> Panel {
        self.panel
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::BRUSH_TOOL_SET
    }

    fn scroll_view(&self) -> Option<&ScrollView<AppMsg>> {
        Some(&self.scroll)
    }

    fn scroll_view_mut(&mut self) -> Option<&mut ScrollView<AppMsg>> {
        Some(&mut self.scroll)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let pad = ctx.theme.panel_content_inset;
        match self.panel {
            Panel::Tools => {
                let pres = ctx.snapshot.brush.tool_panels.tools.presentation(Panel::Tools, false);
                let cols = ((ctx.inner_width / ctx.theme.brush_group_chip_target_width).floor() as usize)
                    .clamp(1, pres.groups.len().clamp(1, 3));
                let groups_h = if pres.groups.is_empty() {
                    0.0
                } else {
                    pres.groups.len().div_ceil(cols) as f32 * (ctx.theme.control_height + ctx.theme.tile_gap)
                        + ctx.theme.gap_xl
                };
                let sub_h = pres.subtools.len() as f32 * ctx.theme.brush_row_stride();
                (
                    pad * 2.0 + groups_h + sub_h,
                    Some(PanelScrollMeasurement {
                        fixed_height: 0.0,
                        unit_height: 0.0,
                    }),
                )
            }
            Panel::BrushSets | Panel::SculptSets => {
                let view = if self.panel == Panel::BrushSets {
                    &ctx.snapshot.brush.tool_panels.brush_sets
                } else {
                    &ctx.snapshot.brush.tool_panels.sculpt_sets
                };
                let h = pad * 2.0
                    + view.groups.len() as f32 * (ctx.theme.tool_set_group_row_height + ctx.theme.gap_xs);
                (
                    h,
                    Some(PanelScrollMeasurement {
                        fixed_height: 0.0,
                        unit_height: 0.0,
                    }),
                )
            }
            _ => (200.0, None),
        }
    }

    fn paint(&mut self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_tool_set_panel(self.panel, ctx, body);
    }
}

pub fn paint_tool_set_panel(panel: Panel, ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 24.0 || body.height < 24.0 {
        return;
    }
    let view: &ToolSetView = match panel {
        Panel::BrushSets => &ctx.snapshot.brush.tool_panels.brush_sets,
        Panel::SculptSets => &ctx.snapshot.brush.tool_panels.sculpt_sets,
        Panel::Tools => &ctx.snapshot.brush.tool_panels.tools,
        _ => &ctx.snapshot.brush.tool_set,
    };
    let pres = view.presentation(panel, false);
    if !pres.groups_are_rows && pres.subtools_visible && panel == Panel::Brushes {
        paint_brushes_panel(ctx, body);
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.panel_content_inset;
    let inner_w = (body.width - pad * 2.0).max(16.0);
    let list_vp = Rect::new(body.x + pad, body.y + pad, inner_w, (body.height - pad * 2.0).max(16.0));
    let items: &[ToolSetItem] = if pres.groups_are_rows { pres.groups } else { pres.subtools };
    let row_h = if pres.groups_are_rows { theme.tool_set_group_row_height } else { theme.brush_row_height };
    let row_stride = row_h + theme.gap_xs;
    let content_h = (items.len() as f32 * row_stride).max(list_vp.height);
    let key = if panel == Panel::Brushes { scroll_keys::BRUSHES } else { scroll_keys::for_panel(panel) };
    let (scroll_id, scroll_tx, scroll_clip, scroll_y) = ctx.begin_vertical_scroll(key, list_vp, content_h);
    let (start, end) =
        visible_row_range(items.len(), scroll_y, list_vp.height, row_stride, VIRTUAL_OVERSCAN_ROWS);
    for idx in start..end {
        let item = &items[idx];
        let r = Rect::new(list_vp.x, list_vp.y + idx as f32 * row_stride, list_vp.width, row_h);
        ctx.selectable_quad(r, theme.control_radius, item.selected, theme.border_emphasis, scroll_tx, scroll_clip);
        let ir = Rect::new(r.x + theme.gap_lg, r.y + (r.height - theme.icon_lg) * 0.5, theme.icon_lg, theme.icon_lg);
        let tint = if item.selected { ctx.colors.accent } else { ctx.colors.text };
        ctx.icon(ir, item.icon, tint, scroll_tx, scroll_clip);
        let tr = Rect::new(
            r.x + 32.0,
            r.y + (r.height - theme.line_height_lg) * 0.5,
            (r.width - 40.0).max(16.0),
            theme.line_height_lg,
        );
        let weight = if item.selected { theme.weight_semibold } else { theme.weight_regular };
        let max_lines = Some(if pres.groups_are_rows { 2 } else { 1 });
        ctx.text(
            item.label.as_ref(),
            tr,
            theme.font_label,
            ctx.colors.text,
            weight,
            TextAlign::Start,
            max_lines,
            scroll_tx,
            scroll_clip,
        );
        ctx.record(ElementKind::ListRow, r, None);
        ctx.record(ElementKind::Icon, ir, Some(item.icon));
        ctx.record(ElementKind::TextRun, tr, Some(item.label.as_ref()));
        if item.enabled {
            ctx.push_scrolled_action_hit(r, list_vp, scroll_id, scroll_y, item.action.clone());
        }
    }
}
