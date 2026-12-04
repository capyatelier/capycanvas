use layer_ui::{FilterPickerAction, Panel, PanelScrollMeasurement, UiAction};
use ctk_scene::{Rect, TextAlign};
use ctk::{ScrollView, Span, SubtreePaint, VirtualList, place};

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
        let h = ctx.theme.spacing.panel_inset * 2.0
            + ctx.snapshot.document.filter_categories.len() as f32
                * (ctx.theme.filter_type_row_height + ctx.theme.spacing.xs)
            + ctx.theme.control_height
            + ctx.theme.spacing.md;
        (h, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_filter_types_panel(ctx, body);
    }
}

pub fn paint_filter_types_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 32.0 || body.height < 40.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.spacing.panel_inset;
    let categories = &ctx.snapshot.document.filter_categories;
    let cancel_h = theme.control_height + theme.spacing.md;
    let list_vp = place(body, Span::inset(pad, 20.0), Span::Fill { before: pad, after: pad + cancel_h, min: 24.0 });
    let list = VirtualList::new(categories.len(), theme.filter_type_row_height + theme.spacing.xs, theme.filter_type_row_height);
    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::for_panel(Panel::FilterTypes), list_vp, list.height());
    let active_cat = ctx.snapshot.document.filter_picker.category.as_deref();
    for idx in list.rows(-scroll_y, list_vp.height) {
        let cat = &categories[idx];
        let selected = cat.id.as_deref() == active_cat;
        let r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
        ctx.selectable_quad(r, theme.radius.control, selected, theme.border.selected, scroll_tx, scroll_clip);
        let ir = place(r, Span::start(theme.spacing.xl, theme.icon.md), Span::Center { size: theme.icon.md });
        let tint = if selected { ctx.colors.accent.0 } else { ctx.colors.text.0 };
        ctx.icon(ir, cat.icon, tint, scroll_tx, scroll_clip);
        let tr = place(r, Span::Fill { before: 32.0, after: 8.0, min: 16.0 }, Span::Center { size: theme.typography.label.line_height });
        ctx.label(cat.label.as_ref(), tr, theme.typography.label.size, ctx.colors.text.0, scroll_tx, scroll_clip);
        ctx.record(ElementKind::ListRow, r, None);
        ctx.record(ElementKind::Icon, ir, Some(cat.icon));
        ctx.record(ElementKind::TextRun, tr, Some(cat.label.as_ref()));
        let action = UiAction::FilterPicker { action: FilterPickerAction::Category { category: cat.id.clone() } };
        ctx.push_scrolled_action_hit(r, list_vp, scroll_id, scroll_y, action);
    }
    ctx.active_scroll_y = 0.0;
    ctx.visible_clip = body;
    let cancel_r = Rect::new(list_vp.x, list_vp.max_y() + theme.spacing.md, list_vp.width, theme.control_height);
    ctx.quad(cancel_r, theme.radius.control, ctx.colors.control_fill.0, ctx.tx, ctx.clip);
    let ctr = place(cancel_r, Span::Fill { before: theme.spacing.md, after: 12.0 - theme.spacing.md, min: 12.0 }, Span::start(theme.spacing.md, theme.typography.label.line_height));
    ctx.text("Cancel", ctr, theme.typography.body.size, ctx.colors.text.0, theme.typography.body.weight, TextAlign::Center, Some(1), ctx.tx, ctx.clip);
    ctx.record(ElementKind::Button, cancel_r, None);
    ctx.record(ElementKind::TextRun, ctr, Some("Cancel"));
}
