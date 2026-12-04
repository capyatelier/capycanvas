use ctk::{Interaction, ScrollView, Span, Update, VirtualList, place};
use ctk_scene::Rect;
use layer_ui::{MessageId, Panel, PanelScrollMeasurement};
use layer_ui_kit::components::controls::paint_adjustment_row;

use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

use layer_ui_kit::metrics::adjustments::*;

pub struct AdjustmentsPanel {
    pub(crate) scroll: ScrollView<AppIntent>,
}

impl AdjustmentsPanel {
    pub fn new() -> Self { Self { scroll: ScrollView::new(scroll_keys::ADJUSTMENTS) } }
}

impl PanelModule for AdjustmentsPanel {
    fn panel(&self) -> Panel { Panel::Adjustments }

    fn deps(&self) -> PanelDeps {
        PanelDeps::DOCUMENT_ADJUSTMENTS.union(PanelDeps::DOCUMENT_FILTERS)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let m = ctx.metrics;
        let fixed = m.spacing.panel_inset * 2.0 + m.control_height + m.spacing.md;
        let h = fixed + ctx.snapshot.document.adjustments.len() as f32 * MEASURE_UNIT;
        (h, Some(PanelScrollMeasurement { fixed_height: fixed, unit_height: MEASURE_UNIT }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT {
            return;
        }
        let snapshot = ctx.snapshot;
        let m = ctx.theme.metrics;
        let pad = m.spacing.panel_inset;
        let picker = &snapshot.document.filter_picker;
        let categories = &snapshot.document.filter_categories;
        let default_cat;
        let active_cat_label = match picker
            .category
            .as_deref()
            .and_then(|id| categories.iter().find(|c| c.id.as_deref() == Some(id)))
            .map(|c| c.label.as_ref())
            .or_else(|| categories.first().map(|c| c.label.as_ref()))
        {
            Some(label) => label,
            None => {
                default_cat = snapshot
                    .settings
                    .localization
                    .text(MessageId::COLOR_FEATURES_EXPORT_METADATA_ALL);
                default_cat.as_ref()
            }
        };

        let hdr_h = m.control_height;
        let header = place(body, Span::inset(pad, MIN_HEADER_WIDTH), Span::start(pad, hdr_h));
        let dd_r = place(
            header,
            Span::Fill { before: 0.0, after: hdr_h + m.spacing.sm, min: MIN_DROPDOWN_WIDTH },
            Span::FILL,
        );
        ctx.menu_button(dd_r, Some("layer-adjustments-symbolic"), active_cat_label, None);
        let search_r = Rect::new(dd_r.max_x() + m.spacing.sm, header.y, hdr_h, hdr_h);
        ctx.icon_button(
            ElementKind::Button,
            search_r,
            m.radius.control,
            "system-search-symbolic",
            m.icon.sm,
            Interaction::NONE,
            false,
        );

        let list_y = dd_r.max_y() + m.spacing.md;
        let list_vp = Rect::new(
            header.x,
            list_y,
            header.width,
            (body.max_y() - list_y - pad).max(MIN_LIST_HEIGHT),
        );
        let adjustments = &snapshot.document.adjustments;
        let stride = ROW_HEIGHT + m.spacing.xs;
        let list = VirtualList::new(adjustments.len(), stride, ROW_HEIGHT);
        ctx.with_scroll(scroll_keys::ADJUSTMENTS, list_vp, list.height(), |ctx, scope| {
            for idx in list.rows(-scope.offset_y, list_vp.height) {
                let item = &adjustments[idx];
                let r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
                let state = ctx.interaction_for_action(&item.action, None);
                let (prev_r, ir, tr) = paint_adjustment_row(
                    &mut ctx.paint,
                    ctx.theme,
                    r,
                    item.category_icon,
                    item.label.as_ref(),
                    state,
                );
                ctx.record(ElementKind::ListRow, r, None);
                ctx.record(ElementKind::CustomDrawing, prev_r, None);
                ctx.record(ElementKind::Icon, ir, Some(item.category_icon));
                ctx.record(ElementKind::TextRun, tr, Some(item.label.as_ref()));
                ctx.push_action_hit(r, item.action.clone());
            }
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}
