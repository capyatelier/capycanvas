use layer_ui::{Panel, PanelScrollMeasurement};
use ctk_scene::Rect;
use ctk::{ScrollView, Span, SubtreePaint, VirtualList, place};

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
        let fixed = ctx.theme.spacing.panel_inset * 2.0 + ctx.theme.control_height + ctx.theme.spacing.md;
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
    let pad = theme.spacing.panel_inset;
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
    let header = place(body, Span::inset(pad, 20.0), Span::start(pad, hdr_h));
    let dd_r = place(header, Span::Fill { before: 0.0, after: hdr_h + theme.spacing.sm, min: 40.0 }, Span::FILL);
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
    let search_r = Rect::new(dd_r.max_x() + theme.spacing.sm, header.y, hdr_h, hdr_h);
    ctx.quad(search_r, theme.radius.control, ctx.colors.control_fill.0, ctx.tx, ctx.clip);
    let sir = place(search_r, Span::Center { size: theme.icon.sm }, Span::Center { size: theme.icon.sm });
    ctx.icon(sir, "system-search-symbolic", ctx.colors.text.0, ctx.tx, ctx.clip);
    ctx.record(ElementKind::Button, search_r, None);
    ctx.record(ElementKind::Icon, sir, Some("system-search-symbolic"));

    let list_y = dd_r.max_y() + theme.spacing.md;
    let list_vp = Rect::new(header.x, list_y, header.width, (body.max_y() - list_y - pad).max(20.0));
    let adjustments = &ctx.snapshot.document.adjustments;
    let list = VirtualList::new(adjustments.len(), theme.adjustment_row_height + theme.spacing.xs, theme.adjustment_row_height);
    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::ADJUSTMENTS, list_vp, list.height());
    for idx in list.rows(-scroll_y, list_vp.height) {
        let item = &adjustments[idx];
        let r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
        ctx.quad(r, theme.radius.control, ctx.colors.control_fill.0, scroll_tx, scroll_clip);
        let prev_r = place(
            r,
            Span::Fill { before: theme.spacing.sm, after: theme.spacing.lg - theme.spacing.sm, min: 12.0 },
            Span::start(theme.spacing.sm, theme.adjustment_preview_height),
        );
        ctx.bordered_quad(
            prev_r,
            theme.radius.input,
            ctx.colors.accent.with_alpha(0.18).to_array(),
            ctx.colors.border.0,
            theme.border.thin,
            scroll_tx,
            scroll_clip,
        );
        let ir = place(r, Span::start(theme.spacing.lg, theme.icon.sm), Span::End { inset: 20.0 - theme.icon.sm, size: theme.icon.sm });
        ctx.icon(ir, item.category_icon, ctx.colors.text.0, scroll_tx, scroll_clip);
        let tr = place(r, Span::Fill { before: 26.0, after: 8.0, min: 16.0 }, Span::End { inset: 21.0 - theme.typography.label.line_height, size: theme.typography.label.line_height });
        ctx.label(item.label.as_ref(), tr, theme.typography.body.size, ctx.colors.text.0, scroll_tx, scroll_clip);
        ctx.record(ElementKind::ListRow, r, None);
        ctx.record(ElementKind::CustomDrawing, prev_r, None);
        ctx.record(ElementKind::Icon, ir, Some(item.category_icon));
        ctx.record(ElementKind::TextRun, tr, Some(item.label.as_ref()));
        ctx.push_scrolled_action_hit(r, list_vp, scroll_id, scroll_y, item.action.clone());
    }
}
