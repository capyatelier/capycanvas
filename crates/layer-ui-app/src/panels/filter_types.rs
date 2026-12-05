use ctk::{Interaction, ScrollAreaKey, ScrollView, Span, Update, VirtualList, hash_key, place};
use ctk_scene::Rect;
use layer_ui::{EffectAction, FilterPickerAction, MessageId, Panel, PanelScrollMeasurement, UiAction};
use layer_ui_kit::components::charts::paint_flat_text_button;
use layer_ui_kit::components::controls::paint_filter_type_row;
use layer_ui_kit::metrics::filter_types::*;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

pub struct FilterTypesPanel {
    pub(crate) scroll: ScrollView<AppIntent>,
}

impl FilterTypesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self { Self { scroll: ScrollView::new(scroll_key) } }
}

fn cancel_button_key() -> u64 { hash_key((2u8, 0u64)) }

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
        let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
        let (pad, categories) = (m.spacing.panel_inset, &snapshot.document.filter_categories);
        let list_vp = place(body, Span::inset(pad, MIN_LIST_WIDTH), Span::Fill { before: pad, after: pad + m.control_height + m.spacing.md, min: MIN_LIST_HEIGHT });
        let list = VirtualList::new(categories.len(), ROW_HEIGHT + m.spacing.xs, ROW_HEIGHT);
        let active_cat = snapshot.document.filter_picker.category.as_deref();
        ctx.with_scroll(list_vp, list.height(), |ctx, scope| {
            for idx in list.rows(-scope.offset_y, list_vp.height) {
                let cat = &categories[idx];
                let r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
                let action = UiAction::FilterPicker { action: FilterPickerAction::Category { category: cat.id.clone() } };
                let key = hash_key((1u8, idx));
                let state = ctx.interaction_for_action(key, None).with(Interaction::SELECTED, cat.id.as_deref() == active_cat);
                let (ir, tr) = paint_filter_type_row(&mut ctx.paint, ctx.theme, r, cat.icon, cat.label.as_ref(), state);
                ctx.record(ElementKind::ListRow, r, None);
                ctx.record(ElementKind::Icon, ir, Some(cat.icon));
                ctx.record(ElementKind::TextRun, tr, Some(cat.label.as_ref()));
                ctx.push_action_hit(r, key, action);
            }
        });
        let cancel_label = snapshot.settings.localization.text(MessageId::COMMON_CANCEL);
        let tw = ctx.paint.measure_text(cancel_label.as_ref(), m.typography.label, Some(list_vp.width)).width;
        let cancel_w = (tw + m.spacing.xl * 2.0).clamp(CANCEL_LABEL_MIN_WIDTH, list_vp.width);
        let cancel_r = Rect::new(list_vp.x, list_vp.max_y() + m.spacing.md, cancel_w, m.control_height);
        let cancel_k = cancel_button_key();
        let st = ctx.interaction_for_action(cancel_k, None);
        paint_flat_text_button(&mut ctx.paint, ctx.theme, cancel_r, cancel_label.as_ref(), st);
        ctx.record(ElementKind::Button, cancel_r, Some(cancel_label.as_ref()));
        ctx.record(ElementKind::TextRun, cancel_r, Some(cancel_label.as_ref()));
        ctx.push_action_hit(cancel_r, cancel_k, UiAction::Effect { action: EffectAction::CancelFilter });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), None, event)
    }
}

#[cfg(test)]
mod tests {
    use ctk::{MountGeneration, MountId, MouseButton, PointerEvent, PointerPhase, ScrollAreaKey, UpdateOp, WidgetId};
    use super::*;

    #[test]
    fn cancel_button_dispatches_cancel_filter_action() {
        let mut panel = FilterTypesPanel::new(ScrollAreaKey(5));
        let (mut seq, parts, hits, nodes) = (1u64, crate::targets::ScenePartTables::new(), crate::hit::SceneHits::new(), crate::property_nodes::ScenePropertyNodes::default());
        let mut pctx = crate::panels::PanelEventCtx {
            panel_mount: MountId::new(WidgetId::next(), MountGeneration::INITIAL), snapshot: None,
            hits: &hits, parts: &parts, scroll_offsets: &[], property_nodes: &nodes, scale: 1.0, next_action_seq: &mut seq,
        };
        let part = crate::panels::PanelPart::Action { key: cancel_button_key(), action: UiAction::Effect { action: EffectAction::CancelFilter } };
        let ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [10.0, 10.0], [400.0, 400.0], 0);
        let upd = panel.event(PanelEvent::Pointer { event: &ev, part: Some(&part), hit_rect: Rect::ZERO, ctx: &mut pctx });
        assert!(upd.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Ui(UiAction::Effect { action: EffectAction::CancelFilter })))));
    }
}
