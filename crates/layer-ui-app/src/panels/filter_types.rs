use layer_ui::{FilterPickerAction, Panel, PanelScrollMeasurement, UiAction};
use ctk_scene::{Rect, TextAlign};
use ctk::{ScrollView, VIRTUAL_OVERSCAN_ROWS, visible_row_range};

use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{AppMsg, PanelDeps, PanelMeasureContext, PanelView};

pub struct FilterTypesPanel {
    scroll: ScrollView<AppMsg>,
}

impl FilterTypesPanel {
    pub fn new() -> Self {
        Self {
            scroll: ScrollView::new(scroll_keys::for_panel(Panel::FilterTypes)),
        }
    }
}

impl PanelView for FilterTypesPanel {
    fn panel(&self) -> Panel {
        Panel::FilterTypes
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::DOCUMENT_FILTERS
    }

    fn scroll_view(&self) -> Option<&ScrollView<AppMsg>> {
        Some(&self.scroll)
    }

    fn scroll_view_mut(&mut self) -> Option<&mut ScrollView<AppMsg>> {
        Some(&mut self.scroll)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let h = ctx.theme.panel_content_inset * 2.0
            + ctx.snapshot.document.filter_categories.len() as f32
                * (ctx.theme.filter_type_row_height + ctx.theme.gap_xs)
            + ctx.theme.control_height
            + ctx.theme.gap_md;
        (h, None)
    }

    fn paint(&mut self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_filter_types_panel(ctx, body);
    }
}

pub fn paint_filter_types_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 32.0 || body.height < 40.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.panel_content_inset;
    let inner_w = (body.width - pad * 2.0).max(20.0);
    let categories = &ctx.snapshot.document.filter_categories;
    let cancel_h = theme.control_height + theme.gap_md;
    let list_vp = Rect::new(
        body.x + pad,
        body.y + pad,
        inner_w,
        (body.height - pad * 2.0 - cancel_h).max(24.0),
    );
    let row_h = theme.filter_type_row_height;
    let row_stride = row_h + theme.gap_xs;
    let content_h = (categories.len() as f32 * row_stride).max(list_vp.height);
    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::for_panel(Panel::FilterTypes), list_vp, content_h);
    let (start, end) =
        visible_row_range(categories.len(), scroll_y, list_vp.height, row_stride, VIRTUAL_OVERSCAN_ROWS);
    let active_cat = ctx.snapshot.document.filter_picker.category.as_deref();
    for idx in start..end {
        let cat = &categories[idx];
        let selected = cat.id.as_deref() == active_cat;
        let r = Rect::new(list_vp.x, list_vp.y + idx as f32 * row_stride, list_vp.width, row_h);
        ctx.selectable_quad(r, theme.control_radius, selected, theme.border_selected, scroll_tx, scroll_clip);
        let ir = Rect::new(r.x + theme.gap_xl, r.y + (r.height - theme.icon_md) * 0.5, theme.icon_md, theme.icon_md);
        let tint = if selected { ctx.colors.accent } else { ctx.colors.text };
        ctx.icon(ir, cat.icon, tint, scroll_tx, scroll_clip);
        let tr = Rect::new(
            r.x + 32.0,
            r.y + (r.height - theme.line_height_lg) * 0.5,
            (r.width - 40.0).max(16.0),
            theme.line_height_lg,
        );
        ctx.label(cat.label.as_ref(), tr, theme.font_label, ctx.colors.text, scroll_tx, scroll_clip);
        ctx.record(ElementKind::ListRow, r, None);
        ctx.record(ElementKind::Icon, ir, Some(cat.icon));
        ctx.record(ElementKind::TextRun, tr, Some(cat.label.as_ref()));
        ctx.push_scrolled_action_hit(
            r,
            list_vp,
            scroll_id,
            scroll_y,
            UiAction::FilterPicker {
                action: FilterPickerAction::Category {
                    category: cat.id.clone(),
                },
            },
        );
    }
    ctx.active_scroll_y = 0.0;
    ctx.visible_clip = body;
    let cancel_r = Rect::new(body.x + pad, list_vp.max_y() + theme.gap_md, inner_w, theme.control_height);
    ctx.quad(cancel_r, theme.control_radius, ctx.colors.control_fill, ctx.tx, ctx.clip);
    let ctr = Rect::new(
        cancel_r.x + theme.gap_md,
        cancel_r.y + theme.gap_md,
        (cancel_r.width - 12.0).max(12.0),
        theme.line_height_lg,
    );
    ctx.text(
        "Cancel",
        ctr,
        theme.font_body,
        ctx.colors.text,
        theme.weight_regular,
        TextAlign::Center,
        Some(1),
        ctx.tx,
        ctx.clip,
    );
    ctx.record(ElementKind::Button, cancel_r, None);
    ctx.record(ElementKind::TextRun, ctr, Some("Cancel"));
}
