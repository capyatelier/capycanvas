use ctk::{Interaction, hash_key};
use ctk_scene::Rect;
use layer_ui::{FilterPickerAction, UiAction};
use layer_ui_kit::components::controls::paint_filter_type_row;
use layer_ui_kit::components::panel_layout::ListPanel;

use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{bind_panel_button, PanelButtonOptions};

pub(super) fn paint(ctx: &mut PanelContentContext<'_>, body: Rect) {
    let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
    let Some(panel) = ListPanel::FilterTypes.layout(body, &m) else { return };
    let categories = &snapshot.document.filter_categories;
    let list_vp = panel.content;
    let list = panel.filter_rows(categories.len(), &m);
    let active_cat = snapshot.document.filter_picker.category.as_deref();
    ctx.with_scroll(list_vp, ListPanel::filter_list_height(categories.len(), &m), |ctx, scope| {
        for idx in list.rows(-scope.offset_y, list_vp.height) {
            let cat = &categories[idx];
            let r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
            let action = UiAction::FilterPicker { action: FilterPickerAction::Category { category: cat.id.clone() } };
            let key = hash_key((1u8, cat.id.as_deref()));
            let selected = cat.id.as_deref() == active_cat;
            let state = ctx.interaction_for_action(key, None).with(Interaction::SELECTED, selected);
            let (ir, tr) = paint_filter_type_row(&mut ctx.paint, ctx.theme, key, r, cat.icon, cat.label.as_ref(), state);
            ctx.record(ElementKind::ListRow, r, None);
            ctx.record(ElementKind::Icon, ir, Some(cat.icon));
            ctx.record(ElementKind::TextRun, tr, Some(cat.label.as_ref()));
            let author = ctx.declares_a11y().then(|| cat.widget_id());
            bind_panel_button(ctx, r, key, action, &cat.label, PanelButtonOptions {
                author_id: author.as_deref(), selected: Some(selected), ..Default::default()
            });
        }
    });
}
