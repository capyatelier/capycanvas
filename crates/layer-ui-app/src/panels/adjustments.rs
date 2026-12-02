use layer_ui::{Panel, PanelScrollMeasurement};
use ctk_scene::{Color, Rect};
use ctk::{ScrollView, VIRTUAL_OVERSCAN_ROWS, visible_row_range};

use crate::inventory::ElementKind;
use crate::panel_ctx::{
    MenuButtonRowProps, PaintTarget, PanelContentContext, paint_menu_button_row, scroll_keys,
};
use crate::panels::{AppMsg, PanelDeps, PanelMeasureContext, PanelView};

pub struct AdjustmentsPanel {
    scroll: ScrollView<AppMsg>,
}

impl AdjustmentsPanel {
    pub fn new() -> Self {
        Self {
            scroll: ScrollView::new(scroll_keys::ADJUSTMENTS),
        }
    }
}

impl PanelView for AdjustmentsPanel {
    fn panel(&self) -> Panel {
        Panel::Adjustments
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::DOCUMENT_ADJUSTMENTS.union(PanelDeps::DOCUMENT_FILTERS)
    }

    fn scroll_view(&self) -> Option<&ScrollView<AppMsg>> {
        Some(&self.scroll)
    }

    fn scroll_view_mut(&mut self) -> Option<&mut ScrollView<AppMsg>> {
        Some(&mut self.scroll)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let fixed = ctx.theme.panel_content_inset * 2.0 + ctx.theme.control_height + ctx.theme.gap_md;
        let unit = ctx.theme.adjustment_measure_unit;
        let h = fixed + ctx.snapshot.document.adjustments.len() as f32 * unit;
        (
            h,
            Some(PanelScrollMeasurement {
                fixed_height: fixed,
                unit_height: unit,
            }),
        )
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_adjustments_panel(ctx, body);
    }
}

pub fn paint_adjustments_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 32.0 || body.height < 40.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.panel_content_inset;
    let inner_w = (body.width - pad * 2.0).max(20.0);
    let picker = &ctx.snapshot.document.filter_picker;
    let categories = &ctx.snapshot.document.filter_categories;
    let active_cat_label = picker
        .category
        .as_deref()
        .and_then(|id| categories.iter().find(|c| c.id.as_deref() == Some(id)))
        .map(|c| c.label.as_ref())
        .or_else(|| categories.first().map(|c| c.label.as_ref()))
        .unwrap_or("All");

    let hdr_h = theme.control_height;
    let dd_w = (inner_w - hdr_h - theme.gap_sm).max(40.0);
    let dd_r = Rect::new(body.x + pad, body.y + pad, dd_w, hdr_h);
    let target = PaintTarget::static_in(ctx);
    paint_menu_button_row(
        ctx,
        MenuButtonRowProps {
            rect: dd_r,
            icon: Some("layer-adjustments-symbolic"),
            label: active_cat_label,
            target,
            viewport: body,
            action: None,
        },
    );
    let search_r = Rect::new(dd_r.max_x() + theme.gap_sm, body.y + pad, hdr_h, hdr_h);
    ctx.quad(search_r, theme.control_radius, ctx.colors.control_fill, ctx.tx, ctx.clip);
    let sir = Rect::new(
        search_r.x + (search_r.width - theme.icon_sm) * 0.5,
        search_r.y + (search_r.height - theme.icon_sm) * 0.5,
        theme.icon_sm,
        theme.icon_sm,
    );
    ctx.icon(sir, "system-search-symbolic", ctx.colors.text, ctx.tx, ctx.clip);
    ctx.record(ElementKind::Button, search_r, None);
    ctx.record(ElementKind::Icon, sir, Some("system-search-symbolic"));

    let list_y = dd_r.max_y() + theme.gap_md;
    let list_vp = Rect::new(body.x + pad, list_y, inner_w, (body.max_y() - list_y - pad).max(20.0));
    let adjustments = &ctx.snapshot.document.adjustments;
    let row_h = theme.adjustment_row_height;
    let row_stride = row_h + theme.gap_xs;
    let content_h = (adjustments.len() as f32 * row_stride).max(list_vp.height);
    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::ADJUSTMENTS, list_vp, content_h);
    let (start, end) =
        visible_row_range(adjustments.len(), scroll_y, list_vp.height, row_stride, VIRTUAL_OVERSCAN_ROWS);
    for idx in start..end {
        let item = &adjustments[idx];
        let r = Rect::new(list_vp.x, list_vp.y + idx as f32 * row_stride, list_vp.width, row_h);
        ctx.quad(r, theme.control_radius, ctx.colors.control_fill, scroll_tx, scroll_clip);
        let prev_r = Rect::new(
            r.x + theme.gap_sm,
            r.y + theme.gap_sm,
            (r.width - theme.gap_lg).max(12.0),
            theme.adjustment_preview_height,
        );
        ctx.bordered_quad(
            prev_r,
            theme.radius_input,
            Color(ctx.colors.accent).with_alpha(0.18).to_array(),
            ctx.colors.border,
            theme.border_thin,
            scroll_tx,
            scroll_clip,
        );
        let ir = Rect::new(r.x + theme.gap_lg, r.max_y() - 20.0, theme.icon_sm, theme.icon_sm);
        ctx.icon(ir, item.category_icon, ctx.colors.text, scroll_tx, scroll_clip);
        let tr = Rect::new(r.x + 26.0, r.max_y() - 21.0, (r.width - 34.0).max(16.0), theme.line_height_lg);
        ctx.label(item.label.as_ref(), tr, theme.font_body, ctx.colors.text, scroll_tx, scroll_clip);
        ctx.record(ElementKind::ListRow, r, None);
        ctx.record(ElementKind::CustomDrawing, prev_r, None);
        ctx.record(ElementKind::Icon, ir, Some(item.category_icon));
        ctx.record(ElementKind::TextRun, tr, Some(item.label.as_ref()));
        ctx.push_scrolled_action_hit(r, list_vp, scroll_id, scroll_y, item.action.clone());
    }
}
