use ctk::{Interaction, ScrollAreaKey, ScrollView, Span, Update, VirtualList, hash_key, place};
use ctk_scene::Rect;
use layer_ui::{FilterPickerAction, MessageId, Panel, PanelScrollMeasurement, UiAction};
use layer_ui_kit::components::controls::paint_filter_type_row;
use layer_ui_kit::metrics::filter_types::*;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

pub struct FilterTypesPanel { pub(crate) scroll: ScrollView<AppIntent> }

impl FilterTypesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self { Self { scroll: ScrollView::new(scroll_key) } }
}

impl PanelModule for FilterTypesPanel {
    fn panel(&self) -> Panel { Panel::FilterTypes }
    fn deps(&self) -> PanelDeps { PanelDeps::DOCUMENT_FILTERS }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let m = ctx.metrics;
        let h = m.spacing.panel_inset * 2.0
            + ctx.snapshot.document.filter_categories.len() as f32 * (ROW_HEIGHT + m.spacing.xs)
            + m.control_height + m.spacing.md;
        (h, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return; }
        let snapshot = ctx.snapshot;
        let m = ctx.theme.metrics;
        let pad = m.spacing.panel_inset;
        let categories = &snapshot.document.filter_categories;
        let cancel_h = m.control_height + m.spacing.md;
        let list_vp = place(
            body, Span::inset(pad, MIN_LIST_WIDTH),
            Span::Fill { before: pad, after: pad + cancel_h, min: MIN_LIST_HEIGHT },
        );
        let list = VirtualList::new(categories.len(), ROW_HEIGHT + m.spacing.xs, ROW_HEIGHT);
        let active_cat = snapshot.document.filter_picker.category.as_deref();
        ctx.with_scroll(list_vp, list.height(), |ctx, scope| {
            for idx in list.rows(-scope.offset_y, list_vp.height) {
                let cat = &categories[idx];
                let r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
                let action = UiAction::FilterPicker {
                    action: FilterPickerAction::Category { category: cat.id.clone() },
                };
                let key = hash_key((1u8, idx));
                let state = ctx.interaction_for_action(key, None)
                    .with(Interaction::SELECTED, cat.id.as_deref() == active_cat);
                let (ir, tr) = paint_filter_type_row(
                    &mut ctx.paint, ctx.theme, r, cat.icon, cat.label.as_ref(), state,
                );
                ctx.record(ElementKind::ListRow, r, None);
                ctx.record(ElementKind::Icon, ir, Some(cat.icon));
                ctx.record(ElementKind::TextRun, tr, Some(cat.label.as_ref()));
                ctx.push_action_hit(r, key, action);
            }
        });
        let cancel_label = snapshot.settings.localization.text(MessageId::COMMON_CANCEL);
        let cancel_r =
            Rect::new(list_vp.x, list_vp.max_y() + m.spacing.md, list_vp.width, m.control_height);
        ctx.control_button(cancel_r, cancel_label.as_ref(), false, Interaction::NONE);
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}
