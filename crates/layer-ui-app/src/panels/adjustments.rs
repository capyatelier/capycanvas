use std::cell::Cell;
use accesskit::NodeId;
use ctk::{ImeCursorState, Interaction, ScrollAreaKey, ScrollView, TextFieldEvent, Update, hash_key};
use ctk_scene::{Rect, TextAlign};
use layer_ui::{ContextMenu, FilterPickerAction, MessageId, UiAction};
use layer_ui_kit::components::charts::{
    AdjustmentRow, AdjustmentsLayout, paint_adjustment_item_row, paint_category_heading, paint_category_icon,
    paint_flat_icon_button,
};
use layer_ui_kit::components::controls::TextRole;
use layer_ui_kit::components::panel_layout::ListPanel;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelModule,
    dispatch_standard_panel_event, menu_choice, paint_context_menu_button, bind_panel_button, PanelButtonOptions, PanelPart, PanelPartKey,
};

fn category_menu_key() -> u64 { hash_key((20u8, 0u64)) }
fn search_toggle_key() -> u64 { hash_key((21u8, 0u64)) }
fn search_field_key() -> u64 { hash_key("filter-search-field") }
use super::text_input::PanelTextInput;

pub struct AdjustmentsPanel {
    pub(crate) scroll: ScrollView,
    search: PanelTextInput,
    toggle_node: Cell<Option<NodeId>>,
    document_epoch: Option<u64>,
}

impl AdjustmentsPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        Self { scroll: ScrollView::new(scroll_key), search: PanelTextInput::new(search_field_key(), ctk::TextFieldKind::Search), toggle_node: Cell::new(None), document_epoch: None }
    }
    fn toggle_search(&mut self, scale: Option<f32>) -> Update<AppIntent> {
        let action = AppIntent::from(UiAction::FilterPicker { action: FilterPickerAction::ToggleSearch });
        let mut update = Update::intent(action).with_rebuild().with_ime_changed();
        match scale {
            Some(scale) if !self.search.opened() => {
                if let Some(node) = self.search.begin("", scale, None) { update = update.with_initial_text_focus(node); }
            }
            _ => {
                self.search.close();
                if let Some(node) = self.toggle_node.get() { update = update.with_focus(node); }
            }
        }
        update
    }
}

impl PanelModule for AdjustmentsPanel {
    fn extra_revision(&self) -> u64 { self.search.revision() }
    fn active_editor(&self, node: NodeId) -> Option<&ctk::TextField> { self.search.active_editor(node) }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.search.ime_state() }



    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
        let split = matches!(ctx.slot, crate::hit::PanelSlot::Drawer(id) if crate::drawers::find_drawer(snapshot, id)
            .is_some_and(|drawer| drawer.columns.iter().flatten().any(|panel| *panel == layer_ui::Panel::FilterTypes)));
        let Some(panel) = (ListPanel::Adjustments { split }).layout(body, &m) else { return };
        let picker = &snapshot.document.filter_picker;
        if !split {
            let categories = &snapshot.document.filter_categories;
            let default_cat = snapshot.settings.localization.text(MessageId::COLOR_FEATURES_EXPORT_METADATA_ALL);
            let selected = picker.category.as_deref()
                .and_then(|id| categories.iter().find(|c| c.id.as_deref() == Some(id)))
                .or_else(|| categories.first());
            let active_cat = selected.map_or(default_cat.as_ref(), |c| c.label.as_ref());

            let (dd_r, search_r) = panel.adjustment_fields(&m);
            if !self.search.paint(ctx, dd_r, picker.search_label.as_ref(), None) {
                let model = ContextMenu { title: active_cat.into(), sections: vec![categories.iter().map(|cat| {
                    menu_choice(cat.label.to_string(), UiAction::FilterPicker { action: FilterPickerAction::Category { category: cat.id.clone() } }, cat.id == picker.category)
                }).collect()] };
                let dropdown = if let Some(category) = selected {
                    let (icon, field) = paint_category_icon(&mut ctx.paint, ctx.theme, dd_r, category.icon, m.spacing.sm);
                    ctx.record(ElementKind::Icon, icon, Some(category.icon));
                    field
                } else { dd_r };
                paint_context_menu_button(ctx, dropdown, layer_ui_kit::CapyMenuButton::ChoiceField, None, active_cat, category_menu_key(), (!categories.is_empty()).then_some(model));
            }
            let search_k = search_toggle_key();
            let search_st = ctx.interaction_for_part(&PanelPartKey::Local(search_k), None).with(Interaction::SELECTED, self.search.opened());
            paint_flat_icon_button(&mut ctx.paint, ctx.theme, search_r, "system-search-symbolic", m.icon.md, search_st);
            ctx.record(ElementKind::Button, search_r, Some("system-search-symbolic"));
            self.toggle_node.set(ctx.button_node(&PanelPartKey::Local(search_k)));
            bind_panel_button(ctx, search_r, search_k, None, picker.search_label.as_ref(), PanelButtonOptions { toggled: Some(self.search.opened()), icon_only: true, ..Default::default() });
        }
        let adjustments = &snapshot.document.adjustments;
        if adjustments.is_empty() {
            ctx.text(panel.empty_label(&m), picker.empty_label.as_ref(), TextRole::CaptionSecondary, TextAlign::Center);
        } else {
            let layout = AdjustmentsLayout::compute(adjustments, !split, panel.content.width, &m);
            ctx.with_scroll(panel.viewport, panel.scroll_height(layout.content_height), |ctx, scope| {
                for (row, r, visible) in layout.rows(panel.content, panel.viewport, scope.offset_y) {
                    let item = match row {
                        AdjustmentRow::Category(item) => {
                            let (icon, label) = paint_category_heading(&mut ctx.paint, ctx.theme, r, item);
                            ctx.record(ElementKind::Icon, icon, Some(item.category_icon));
                            ctx.record(ElementKind::TextRun, label, Some(&item.category_label));
                            continue;
                        }
                        AdjustmentRow::Filter(item) => item,
                    };
                    let key = hash_key((1u8, item.id.as_ref()));
                    let selected = picker.selected.as_deref() == Some(item.id.as_ref());
                    let state = ctx.interaction_for_action(key, None).with(Interaction::SELECTED, selected);
                    if visible {
                        ctx.output.requested_filter_previews.push(item.id.clone());
                    }
                    let texture = ctx.shared.filter_preview_texture(&item.id);
                    let (prev_r, ir, tr) = paint_adjustment_item_row(&mut ctx.paint, ctx.theme, r, item, state, texture);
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
        if let Some(edit) = self.search.event(&event) {
            return edit.flat_map(|event| match event {
                TextFieldEvent::Cancelled => self.toggle_search(None),
                TextFieldEvent::Edited(query) => Update::intent(AppIntent::from(UiAction::FilterPicker { action: FilterPickerAction::Search { query } })),
                _ => Update::ignored(),
            });
        }
        match event {
            PanelEvent::Activate { part: PanelPart::LocalButton { key }, ctx, .. } if *key == search_toggle_key() => self.toggle_search(Some(ctx.scale)),
            PanelEvent::Reconcile { snapshot, scale } => {
                let epoch = snapshot.document.document_file.epoch;
                if self.document_epoch.replace(epoch).is_some_and(|old| old != epoch) { self.search.close(); }
                self.search.set_scale(scale);
                match &snapshot.document.filter_picker.search {
                    None => { self.search.close(); }
                    Some(query) if !self.search.opened() => { self.search.begin(query, scale, None); }
                    _ => {}
                }
                Update::ignored()
            }
            other => dispatch_standard_panel_event(Some(&mut self.scroll), None, other),
        }
    }
}
