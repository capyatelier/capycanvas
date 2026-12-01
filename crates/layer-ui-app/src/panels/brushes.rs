use layer_ui::{Panel, PanelScrollMeasurement};
use ctk_scene::{Color, Rect, TextAlign};
use ctk::{
    ScrollView, VIRTUAL_OVERSCAN_ROWS, in_scroll_hit_range, visible_row_range,
};

use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{AppMsg, PanelDeps, PanelMeasureContext, PanelView};

pub struct BrushesPanel {
    scroll: ScrollView<AppMsg>,
}

impl BrushesPanel {
    pub fn new() -> Self {
        Self {
            scroll: ScrollView::new(scroll_keys::BRUSHES),
        }
    }
}

impl PanelView for BrushesPanel {
    fn panel(&self) -> Panel {
        Panel::Brushes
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
        let pres = ctx.snapshot.brush.tool_set.presentation(Panel::Brushes, false);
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
            ctx.theme.panel_content_inset * 2.0 + groups_h + sub_h,
            Some(PanelScrollMeasurement {
                fixed_height: 0.0,
                unit_height: 0.0,
            }),
        )
    }

    fn paint(&mut self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_brushes_panel(ctx, body);
    }
}

pub fn paint_brushes_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 24.0 || body.height < 24.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.panel_content_inset;
    let inner_w = (body.width - pad * 2.0).max(16.0);
    let list_vp = Rect::new(body.x + pad, body.y + pad, inner_w, (body.height - pad * 2.0).max(16.0));
    let tool_set = &ctx.snapshot.brush.tool_set;
    let chip_h = theme.control_height;
    let chip_gap = theme.tile_gap;
    let cols = if tool_set.groups.is_empty() {
        1
    } else {
        ((inner_w / theme.brush_group_chip_target_width).floor() as usize)
            .clamp(1, tool_set.groups.len().min(3))
    };
    let chip_w = (inner_w - chip_gap * (cols.saturating_sub(1)) as f32) / cols as f32;
    let group_rows = if tool_set.groups.is_empty() { 0 } else { tool_set.groups.len().div_ceil(cols) };
    let groups_h = if group_rows > 0 {
        group_rows as f32 * chip_h + group_rows.saturating_sub(1) as f32 * chip_gap + theme.gap_xl
    } else {
        0.0
    };
    let subtools = &tool_set.subtools;
    let row_stride = theme.brush_row_stride();
    let content_h = (groups_h + subtools.len() as f32 * row_stride).max(list_vp.height);
    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::BRUSHES, list_vp, content_h);

    if group_rows > 0 {
        for (idx, group) in tool_set.groups.iter().enumerate() {
            let r = Rect::new(
                list_vp.x + (idx % cols) as f32 * (chip_w + chip_gap),
                list_vp.y + (idx / cols) as f32 * (chip_h + chip_gap),
                chip_w,
                chip_h,
            );
            let screen_y = r.y - scroll_y;
            if !in_scroll_hit_range(screen_y, r.height, list_vp) {
                continue;
            }
            ctx.selectable_quad(r, theme.control_radius, group.selected, theme.border_selected, scroll_tx, scroll_clip);
            let icon_r = Rect::new(r.x + theme.gap_md, r.y + (r.height - theme.icon_sm) * 0.5, theme.icon_sm, theme.icon_sm);
            let label_r = Rect::new(r.x + 24.0, r.y + (r.height - theme.line_height_md) * 0.5, (r.width - 28.0).max(8.0), theme.line_height_md);
            let icon_tint = if group.selected { ctx.colors.accent } else { ctx.colors.secondary_text };
            let text_col = if group.selected { ctx.colors.accent } else { ctx.colors.text };
            ctx.icon(icon_r, group.icon, icon_tint, scroll_tx, scroll_clip);
            ctx.label(group.label.as_ref(), label_r, theme.font_caption, text_col, scroll_tx, scroll_clip);
            ctx.record(ElementKind::Button, r, Some(group.label.as_ref()));
            ctx.record(ElementKind::Icon, icon_r, Some(group.icon));
            ctx.record(ElementKind::TextRun, label_r, Some(group.label.as_ref()));
            if group.enabled {
                ctx.push_scrolled_action_hit(r, list_vp, scroll_id, scroll_y, group.action.clone());
            }
        }
        if !subtools.is_empty() {
            ctx.quad(
                Rect::new(list_vp.x + theme.gap_sm, list_vp.y + groups_h - theme.pad_compact, (list_vp.width - theme.gap_lg).max(4.0), theme.separator_thickness),
                0.0,
                ctx.colors.border,
                scroll_tx,
                scroll_clip,
            );
        }
    }

    let list_scroll = (scroll_y - groups_h).max(0.0);
    let visible_h = (list_vp.height + groups_h - scroll_y).max(list_vp.height);
    let (start, end) =
        visible_row_range(subtools.len(), list_scroll, visible_h, row_stride, VIRTUAL_OVERSCAN_ROWS);

    for idx in start..end {
        let item = &subtools[idx];
        let row_r = Rect::new(list_vp.x, list_vp.y + groups_h + idx as f32 * row_stride, list_vp.width, theme.brush_row_height);
        ctx.selectable_quad(row_r, theme.control_radius, item.selected, theme.border_emphasis, scroll_tx, scroll_clip);
        let icon_r = Rect::new(row_r.x + theme.gap_lg, row_r.y + (row_r.height - theme.icon_lg) * 0.5, theme.icon_lg, theme.icon_lg);
        let icon_tint = if item.selected { ctx.colors.accent } else { ctx.colors.text };
        ctx.icon(icon_r, item.icon, icon_tint, scroll_tx, scroll_clip);
        let name_r = Rect::new(row_r.x + 32.0, row_r.y + theme.gap_md, (row_r.width - 40.0).max(16.0), theme.line_height_lg);
        let name_col = if item.enabled { ctx.colors.text } else { ctx.colors.secondary_text };
        let weight = if item.selected { theme.weight_semibold } else { theme.weight_regular };
        ctx.text(item.label.as_ref(), name_r, theme.font_label, name_col, weight, TextAlign::Start, Some(1), scroll_tx, scroll_clip);
        let stroke_bar = Rect::new(row_r.x + 32.0, row_r.y + 26.0, (row_r.width - 44.0).max(16.0), theme.brush_stroke_bar_height);
        let bar_base = if item.selected { ctx.colors.accent } else { ctx.colors.secondary_text };
        ctx.quad(stroke_bar, theme.radius_sm, Color(bar_base).with_alpha(0.32).to_array(), scroll_tx, scroll_clip);
        ctx.record(ElementKind::ListRow, row_r, Some(item.label.as_ref()));
        ctx.record(ElementKind::Icon, icon_r, Some(item.icon));
        ctx.record(ElementKind::TextRun, name_r, Some(item.label.as_ref()));
        if item.enabled {
            ctx.push_scrolled_action_hit(row_r, list_vp, scroll_id, scroll_y, item.action.clone());
        }
    }
}
