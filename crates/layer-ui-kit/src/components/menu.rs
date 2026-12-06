use ctk::{PopupItemSpec, ChoiceIndicator};
use ctk_scene::IconId;
use layer_ui::{ContextMenuItem, Localizer, Platform};

pub fn menu_sections<A>(
    sections: &[Vec<ContextMenuItem>], platform: Platform, loc: &Localizer,
    bind: impl Fn(&ContextMenuItem) -> Option<A> + Copy,
) -> Vec<Vec<PopupItemSpec<A>>> {
    let row = |item: &ContextMenuItem| {
        if item.is_heading() { return PopupItemSpec::heading(item.label.clone()); }
        let submenu = menu_sections(&item.sections, platform, loc, bind);
        let shortcut = item.bindings.first().map(|binding| binding.localized_label(platform, loc))
            .or_else(|| (!item.hint.is_empty()).then(|| item.hint.clone()));
        PopupItemSpec {
            label: item.label.clone(), icon: item.icon.as_deref().filter(|s| !s.is_empty()).map(IconId::intern),
            shortcut, enabled: item.enabled, selected: item.selected.map(if item.exclusive { ChoiceIndicator::Radio } else { ChoiceIndicator::Check }),
            heading: false, keep_open: item.keep_open(),
            has_submenu: !submenu.is_empty(), submenu, action: bind(item),
        }
    };
    sections.iter().map(|section| section.iter().map(row).collect()).collect()
}

pub fn menu_anchor(presentation: layer_ui::MenuPresentation, widget: ctk_scene::Rect, contact: Option<[f32; 2]>) -> ctk_scene::Rect {
    match (presentation.anchor, contact) {
        (layer_ui::MenuAnchor::Contact, Some(point)) => ctk::overlay::pointer_anchor(point),
        _ => widget,
    }
}
