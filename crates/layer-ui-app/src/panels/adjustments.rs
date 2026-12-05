use ctk::{Interaction, PointerPhase, ScrollAreaKey, ScrollView, Span, Update, hash_key, place};
use ctk_scene::{Rect, TextAlign};
use layer_ui::{FilterPickerAction, MessageId, Panel, PanelScrollMeasurement, UiAction};
use layer_ui_kit::components::charts::{
    ADJUSTMENTS_CATEGORY_ROW_HEIGHT, AdjustmentsLayout, CATEGORY_HEADING_HEIGHT,
    overlay_menu_rect, overlay_menu_row_rect, paint_adjustment_item_row, paint_category_heading,
    paint_flat_icon_button, paint_overlay_menu_frame, paint_overlay_menu_row,
};
use layer_ui_kit::components::controls::TextRole;
use layer_ui_kit::metrics::adjustments::*;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    dispatch_standard_panel_event,
};

fn category_menu_key() -> u64 { hash_key((20u8, 0u64)) }
fn search_toggle_key() -> u64 { hash_key((21u8, 0u64)) }
fn category_choice_key(idx: usize) -> u64 { hash_key((22u8, idx)) }

pub struct AdjustmentsPanel {
    pub(crate) scroll: ScrollView<AppIntent>,
    category_menu_open: bool,
    revision: u64,
}

impl AdjustmentsPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        Self { scroll: ScrollView::new(scroll_key), category_menu_open: false, revision: 0 }
    }
    pub(crate) fn extra_revision(&self) -> u64 { self.revision }
    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }
}

impl PanelModule for AdjustmentsPanel {
    fn panel(&self) -> Panel { Panel::Adjustments }
    fn deps(&self) -> PanelDeps { PanelDeps::DOCUMENT_ADJUSTMENTS.union(PanelDeps::DOCUMENT_FILTERS) }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let m = ctx.metrics;
        let fixed = m.spacing.panel_inset * 2.0 + m.control_height + m.spacing.md;
        let h = fixed + ctx.snapshot.document.adjustments.len() as f32 * MEASURE_UNIT;
        (h, Some(PanelScrollMeasurement { fixed_height: fixed, unit_height: MEASURE_UNIT }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return; }
        let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
        let (pad, categories, picker) = (m.spacing.panel_inset, &snapshot.document.filter_categories, &snapshot.document.filter_picker);
        let default_cat = snapshot.settings.localization.text(MessageId::COLOR_FEATURES_EXPORT_METADATA_ALL);
        let active_cat = picker.category.as_deref()
            .and_then(|id| categories.iter().find(|c| c.id.as_deref() == Some(id)))
            .or_else(|| categories.first())
            .map_or(default_cat.as_ref(), |c| c.label.as_ref());

        let hdr_h = m.control_height;
        let header = place(body, Span::inset(pad, MIN_HEADER_WIDTH), Span::start(pad, hdr_h));
        let dd_r = place(header, Span::Fill { before: 0.0, after: hdr_h + m.spacing.sm, min: MIN_DROPDOWN_WIDTH }, Span::FILL);
        let toggle_search = UiAction::FilterPicker { action: FilterPickerAction::ToggleSearch };
        ctx.menu_button(dd_r, Some("layer-adjustments-symbolic"), active_cat, Some((category_menu_key(), toggle_search.clone())));
        let search_r = Rect::new(dd_r.max_x() + m.spacing.sm, header.y, hdr_h, hdr_h);
        let search_k = search_toggle_key();
        let search_st = ctx.interaction_for_action(search_k, None).with(Interaction::SELECTED, picker.search.is_some());
        paint_flat_icon_button(&mut ctx.paint, ctx.theme, search_r, "system-search-symbolic", m.icon.md, search_st);
        ctx.record(ElementKind::Button, search_r, Some("system-search-symbolic"));
        ctx.push_action_hit(search_r, search_k, toggle_search);

        let list_y = dd_r.max_y() + m.spacing.md;
        let list_vp = Rect::new(header.x, list_y, header.width, (body.max_y() - list_y - pad).max(MIN_LIST_HEIGHT));
        let adjustments = &snapshot.document.adjustments;
        if adjustments.is_empty() {
            let empty_r = Rect::new(list_vp.x, list_vp.y + m.spacing.md, list_vp.width, m.typography.body.line_height);
            ctx.text(empty_r, picker.empty_label.as_ref(), TextRole::CaptionSecondary, TextAlign::Center);
        } else {
            let layout = AdjustmentsLayout::compute(adjustments, picker.category.is_none(), m.spacing.xs);
            let row_stride = ROW_HEIGHT + m.spacing.xs;
            ctx.with_scroll(list_vp, layout.content_height.max(list_vp.height), |ctx, scope| {
                let (top, bot) = (-scope.offset_y - row_stride, -scope.offset_y + list_vp.height + row_stride);
                for &(hy, hlabel) in &layout.headings {
                    if hy + CATEGORY_HEADING_HEIGHT < top || hy > bot { continue; }
                    let hr = Rect::new(list_vp.x, list_vp.y + hy, list_vp.width, CATEGORY_HEADING_HEIGHT);
                    paint_category_heading(&mut ctx.paint, ctx.theme, hr, hlabel);
                    ctx.record(ElementKind::TextRun, hr, Some(hlabel));
                }
                for (idx, item) in adjustments.iter().enumerate() {
                    let iy = layout.item_ys[idx];
                    if iy + ROW_HEIGHT < top || iy > bot { continue; }
                    let r = Rect::new(list_vp.x, list_vp.y + iy, list_vp.width, ROW_HEIGHT);
                    let key = hash_key((1u8, idx));
                    let selected = picker.selected.as_deref() == Some(item.id.as_ref());
                    let state = ctx.interaction_for_action(key, None).with(Interaction::SELECTED, selected);
                    if iy + ROW_HEIGHT > scope.offset_y && iy < scope.offset_y + list_vp.height {
                        ctx.requested_filter_previews.push(item.id.clone());
                    }
                    let texture = ctx.shared.filter_preview_texture(&item.id, item.bundled_preview);
                    let (prev_r, ir, tr) = paint_adjustment_item_row(&mut ctx.paint, ctx.theme, r, item.icon.as_ref(), item.label.as_ref(), state, texture, item.animated);
                    ctx.record(ElementKind::ListRow, r, None);
                    ctx.record(ElementKind::CustomDrawing, prev_r, None);
                    ctx.record(ElementKind::Icon, ir, Some(item.icon.as_ref()));
                    ctx.record(ElementKind::TextRun, tr, Some(item.label.as_ref()));
                    ctx.push_action_hit(r, key, item.action.clone());
                }
            });
        }

        if self.category_menu_open && !categories.is_empty() {
            let menu_r = overlay_menu_rect(dd_r.x, dd_r.max_y() + m.spacing.xs, dd_r.width, ADJUSTMENTS_CATEGORY_ROW_HEIGHT, categories.len(), list_vp.height, m.spacing.sm);
            paint_overlay_menu_frame(&mut ctx.paint, ctx.theme, menu_r);
            for (idx, cat) in categories.iter().enumerate() {
                let Some(row_r) = overlay_menu_row_rect(menu_r, idx, ADJUSTMENTS_CATEGORY_ROW_HEIGHT, m.spacing.sm, MIN_DROPDOWN_WIDTH) else { break };
                let ck = category_choice_key(idx);
                let active = picker.category.as_deref() == cat.id.as_deref();
                let st = ctx.interaction_for_action(ck, None).with(Interaction::SELECTED, active);
                paint_overlay_menu_row(&mut ctx.paint, ctx.theme, row_r, cat.label.as_ref(), active, st);
                ctx.record(ElementKind::ListRow, row_r, Some(cat.label.as_ref()));
                ctx.push_action_hit(row_r, ck, UiAction::FilterPicker { action: FilterPickerAction::Category { category: cat.id.clone() } });
            }
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if event.phase == PointerPhase::Down {
                    if let Some(PanelPart::Action { key, action }) = part {
                        if *key == category_menu_key() {
                            self.category_menu_open = !self.category_menu_open;
                            self.bump();
                            return Update::consumed().with_rebuild();
                        }
                        if matches!(action, UiAction::FilterPicker { action: FilterPickerAction::Category { .. } }) {
                            self.category_menu_open = false;
                            self.bump();
                            return Update::intent(AppIntent::Ui(action.clone())).with_rebuild();
                        }
                    }
                    if self.category_menu_open {
                        self.category_menu_open = false;
                        self.bump();
                        return Update::consumed().with_rebuild();
                    }
                }
                dispatch_standard_panel_event(Some(&mut self.scroll), None, PanelEvent::Pointer { event, part, hit_rect, ctx })
            }
            other => dispatch_standard_panel_event(Some(&mut self.scroll), None, other),
        }
    }
}

#[cfg(test)]
mod tests {
    use ctk::{MountGeneration, MountId, MouseButton, PointerEvent, PointerPhase, ScrollAreaKey, UpdateOp, WidgetId};
    use crate::panels::PanelEventCtx;
    use super::*;

    #[test]
    fn category_dropdown_opens_and_dispatches_category_selection() {
        let mut panel = AdjustmentsPanel::new(ScrollAreaKey(4));
        let (mut seq, parts, hits, nodes) = (1u64, crate::targets::ScenePartTables::new(), crate::hit::SceneHits::new(), crate::property_nodes::ScenePropertyNodes::default());
        let mut pctx = PanelEventCtx {
            panel_mount: MountId::new(WidgetId::next(), MountGeneration::INITIAL), snapshot: None,
            hits: &hits, parts: &parts, scroll_offsets: &[], property_nodes: &nodes, scale: 1.0, next_action_seq: &mut seq,
        };
        let ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [10.0, 10.0], [400.0, 400.0], 0);
        let cat_btn = PanelPart::Action { key: category_menu_key(), action: UiAction::FilterPicker { action: FilterPickerAction::ToggleSearch } };
        let _ = panel.event(PanelEvent::Pointer { event: &ev, part: Some(&cat_btn), hit_rect: Rect::ZERO, ctx: &mut pctx });
        assert!(panel.category_menu_open);

        let choice = PanelPart::Action { key: category_choice_key(1), action: UiAction::FilterPicker { action: FilterPickerAction::Category { category: Some("blur".into()) } } };
        let upd = panel.event(PanelEvent::Pointer { event: &ev, part: Some(&choice), hit_rect: Rect::ZERO, ctx: &mut pctx });
        assert!(!panel.category_menu_open);
        assert!(upd.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Ui(UiAction::FilterPicker { action: FilterPickerAction::Category { category: Some(c) } })) if c.as_ref() == "blur")));
    }
}
