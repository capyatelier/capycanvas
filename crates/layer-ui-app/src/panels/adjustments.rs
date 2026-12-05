use std::cell::Cell;
use accesskit::NodeId;
use ctk::{ImeCursorState, InlineEditResult, Interaction, PointerPhase, ScrollAreaKey, ScrollView, Span, Update, hash_key, place};
use ctk_scene::{Rect, TextAlign};
use layer_ui::{ContextMenu, FilterPickerAction, MessageId, PanelScrollMeasurement, UiAction};
use layer_ui_kit::components::charts::{
    AdjustmentsLayout, CATEGORY_HEADING_HEIGHT, paint_adjustment_item_row, paint_category_heading,
    paint_flat_icon_button,
};
use layer_ui_kit::components::controls::TextRole;
use layer_ui_kit::metrics::adjustments::*;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    dispatch_standard_panel_event, menu_choice, paint_context_menu_button, bind_panel_button, PanelButtonOptions, PanelPartKey,
};

fn category_menu_key() -> u64 { hash_key((20u8, 0u64)) }
fn search_toggle_key() -> u64 { hash_key((21u8, 0u64)) }
fn search_field_key() -> u64 { hash_key("filter-search-field") }
use super::text_input::PanelTextInput;

pub struct AdjustmentsPanel {
    pub(crate) scroll: ScrollView,
    search: Option<PanelTextInput>,
    field: Cell<Option<(NodeId, Rect)>>,
    toggle_node: Cell<Option<NodeId>>,
    revision: u64,
}

impl AdjustmentsPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        Self { scroll: ScrollView::new(scroll_key), search: None, field: Cell::new(None), toggle_node: Cell::new(None), revision: 0 }
    }
    pub(crate) fn extra_revision(&self) -> u64 { self.revision }
    fn query_change(&mut self, before: String) -> Update<AppIntent> {
        self.bump();
        let query = self.search.as_ref().map(|s| s.editor.committed_text()).unwrap_or_default();
        let mut update = Update::consumed().with_rebuild().with_ime_changed();
        if query != before { update.push_intent(AppIntent::from(UiAction::FilterPicker { action: FilterPickerAction::Search { query } })); }
        update
    }
    fn toggle_search(&mut self, scale: f32) -> Update<AppIntent> {
        let action = AppIntent::from(UiAction::FilterPicker { action: FilterPickerAction::ToggleSearch });
        let mut update = Update::intent(action).with_rebuild().with_ime_changed();
        if self.search.take().is_none() && let Some((node, rect)) = self.field.get() {
            self.search = Some(PanelTextInput::new("", search_field_key(), node, rect, scale));
            update = update.with_focus(node);
        } else if let Some(node) = self.toggle_node.get() {
            update = update.with_focus(node);
        }
        self.bump();
        update
    }
    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }
}

impl PanelModule for AdjustmentsPanel {
    fn active_editor(&self, node: NodeId) -> Option<&ctk::InlineTextEditor> { self.search.as_ref()?.active_editor(node) }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.search.as_mut()?.ime_state() }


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
        self.field.set(ctx.button_node(&PanelPartKey::Local(search_field_key())).map(|node| (node, dd_r)));
        if let Some(search) = &self.search {
            search.paint(ctx, dd_r, picker.search_label.as_ref());
        } else {
            let model = ContextMenu { title: active_cat.into(), sections: vec![categories.iter().map(|cat| {
                menu_choice(cat.label.to_string(), UiAction::FilterPicker { action: FilterPickerAction::Category { category: cat.id.clone() } }, cat.id == picker.category)
            }).collect()] };
            paint_context_menu_button(ctx, dd_r, Some("layer-adjustments-symbolic"), active_cat, category_menu_key(), (!categories.is_empty()).then_some(model));
        }
        let search_r = Rect::new(dd_r.max_x() + m.spacing.sm, header.y, hdr_h, hdr_h);
        let search_k = search_toggle_key();
        let search_st = ctx.interaction_for_part(&PanelPartKey::Local(search_k), None).with(Interaction::SELECTED, self.search.is_some());
        paint_flat_icon_button(&mut ctx.paint, ctx.theme, search_r, "system-search-symbolic", m.icon.md, search_st);
        ctx.record(ElementKind::Button, search_r, Some("system-search-symbolic"));
        self.toggle_node.set(ctx.button_node(&PanelPartKey::Local(search_k)));
        bind_panel_button(ctx, search_r, search_k, None, picker.search_label.as_ref(), PanelButtonOptions { toggled: Some(self.search.is_some()), ..Default::default() });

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
                let (top, bot) = (scope.offset_y - row_stride, scope.offset_y + list_vp.height + row_stride);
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
                    let key = hash_key((1u8, item.id.as_ref()));
                    let selected = picker.selected.as_deref() == Some(item.id.as_ref());
                    let state = ctx.interaction_for_action(key, None).with(Interaction::SELECTED, selected);
                    if iy + ROW_HEIGHT > scope.offset_y && iy < scope.offset_y + list_vp.height {
                        ctx.output.requested_filter_previews.push(item.id.clone());
                    }
                    let texture = ctx.shared.filter_preview_texture(&item.id, item.bundled_preview);
                    let (prev_r, ir, tr) = paint_adjustment_item_row(&mut ctx.paint, ctx.theme, r, item.icon.as_ref(), item.label.as_ref(), state, texture, item.animated);
                    ctx.record(ElementKind::ListRow, r, None);
                    ctx.record(ElementKind::CustomDrawing, prev_r, None);
                    ctx.record(ElementKind::Icon, ir, Some(item.icon.as_ref()));
                    ctx.record(ElementKind::TextRun, tr, Some(item.label.as_ref()));
                    bind_panel_button(ctx, r, key, item.action.clone(), item.label.as_ref(), PanelButtonOptions { selected: Some(selected), ..Default::default() });
                }
            });
        }


    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part: Some(PanelPart::Local { key }), .. } if event.phase == PointerPhase::Down => {
                if *key == search_field_key() && let Some(s) = self.search.as_mut() {
                    s.click(event.pos);
                    let n = s.node();
                    self.bump();
                    return Update::consumed().with_focus(n).with_rebuild().with_ime_changed();
                }
                Update::ignored()
            }
            PanelEvent::Activate { key, ctx, .. } if key == search_toggle_key() => self.toggle_search(ctx.scale),
            PanelEvent::Key { key, focused, ctx } if self.search.as_ref().is_some_and(|s| s.has_focus(focused)) && !matches!(key.keysym, ctk::text_edit::KEYSYM_TAB | ctk::text_edit::KEYSYM_ISO_LEFT_TAB) => {
                let search = self.search.as_mut().unwrap();
                search.focus_gained();
                let before = search.editor.committed_text();
                match search.editor.handle_key(key) {
                    InlineEditResult::Cancel => {
                        self.toggle_search(ctx.scale)
                    }
                    _ => self.query_change(before),
                }
            }
            PanelEvent::SetText { key, text } if key == search_field_key() && self.search.is_some() => {
                let search = self.search.as_mut().unwrap();
                search.focus_gained();
                let before = search.editor.committed_text();
                search.editor.set_text_and_select_end(text);
                let node = search.node();
                self.query_change(before).with_focus(node)
            }
            PanelEvent::Ime(ime) if self.search.is_some() => {
                let search = self.search.as_mut().unwrap();
                search.focus_gained();
                let before = search.editor.committed_text();
                search.editor.apply_ime(ime);
                self.query_change(before)
            }
            PanelEvent::FocusLost(node) if self.search.as_ref().is_some_and(|s| s.has_focus(Some(node))) => {
                self.search.as_mut().unwrap().focus_lost();
                self.bump();
                Update::consumed().with_rebuild().with_ime_changed()
            }
            PanelEvent::Reconcile { snapshot, scale } => {
                if let Some(search) = self.search.as_mut() { search.set_scale(scale); }
                let query = &snapshot.document.filter_picker.search;
                if query.is_none() && self.search.take().is_some() { self.bump(); }
                else if let Some(query) = query && self.search.is_none() {
                    let (node, rect) = self.field.get().unwrap_or((NodeId(0), Rect::ZERO));
                    self.search = Some(PanelTextInput::new(query, search_field_key(), node, rect, scale));
                    self.search.as_mut().unwrap().focus_lost();
                    self.bump();
                }
                Update::ignored()
            }
            other => dispatch_standard_panel_event(Some(&mut self.scroll), None, other),
        }
    }
}
