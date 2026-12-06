use ctk::{ChoiceIndicator, Interaction, PaintCtx, PopoverBlock, PopoverMenu, PopupItemSpec};
use ctk_scene::{IconId, Rect};
use layer_ui::{CommandId, ContextMenuItem, Localizer, Platform, ZoomMenu};

use crate::{CapyMenu, CapyTheme};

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

const ZOOM_FIELD_WIDTH: f32 = 220.;

pub struct ZoomPopover<A> {
    pub menu: PopoverMenu<A>,
    pub fields: [Rect; 2],
    pub buttons: Vec<(CommandId, Rect)>,
    pub style: ctk::MenuStyle,
}

impl<A> ZoomPopover<A> {
    pub fn place(
        zoom: &ZoomMenu, platform: Platform, loc: &Localizer, theme: &CapyTheme, opener: Rect, viewport: Rect,
        bind: impl Fn(&ContextMenuItem) -> Option<A> + Copy,
    ) -> Self {
        let presentation = layer_ui::MenuTarget::ZoomReadout.presentation();
        let style = theme.popup_menu_style(CapyMenu::Context, Some(presentation));
        let mut head = menu_sections(&zoom.menu.sections, platform, loc, bind);
        let rotation = head.split_off(zoom.rotation_section.min(head.len()));
        let row = theme.metrics.control_height + theme.metrics.spacing.sm * 2.;
        let blocks = vec![PopoverBlock::Content(row), PopoverBlock::Items(head), PopoverBlock::Content(row),
            PopoverBlock::Items(rotation), PopoverBlock::Content(row)];
        let anchor = menu_anchor(presentation, opener, Some([opener.x + opener.width * 0.5, opener.y]));
        let menu = PopoverMenu::place(blocks, ZOOM_FIELD_WIDTH, anchor, viewport, theme.metrics.spacing.panel_inset, &style);
        let [zoom_field, rotation_field, strip] = [0, 1, 2].map(|i| menu.content[i].expand(-theme.metrics.spacing.sm).intersect(menu.content[i]));
        let size = theme.metrics.control_height.min(strip.height);
        let gap = ((strip.width - size * zoom.buttons.len() as f32) / (zoom.buttons.len() + 1) as f32).max(0.);
        let buttons = zoom.buttons.iter().enumerate().map(|(i, button)| (button.id,
            Rect::new(strip.x + gap + i as f32 * (size + gap), strip.y + (strip.height - size) * 0.5, size, size))).collect();
        Self { menu, fields: [zoom_field, rotation_field], buttons, style }
    }

    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row_state: impl Fn(usize) -> Interaction) {
        self.menu.paint(ctx, theme, CapyMenu::Context, &self.style, row_state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{MenuCatalog, MenuPopup, PopupModel, SurfaceTone};
    use ctk_scene::DrawCmd;

    #[test]
    fn contact_menus_centre_on_the_contact_like_gtk_popovers() {
        let theme = CapyTheme::default();
        for target in [layer_ui::MenuTarget::LayerRow, layer_ui::MenuTarget::TextEdit, layer_ui::MenuTarget::WorkspaceRow] {
            let style = theme.popup_menu_style(CapyMenu::Context, Some(target.presentation()));
            assert_eq!(style.anchor_align, ctk::PlacementAlign::Center, "{target:?}");
        }
    }

    #[test]
    fn keyboard_focused_menu_rows_show_the_libadwaita_fill_without_a_ring() {
        let theme = CapyTheme::default();
        let style = theme.menu_style(CapyMenu::Context, SurfaceTone::Opaque, Interaction::default());
        let model = PopupModel::from_sections(1, (), "Layer".into(), vec![vec![PopupItemSpec::command("New", Some(()))]], Rect::new(0., 0., 40., 24.), &style, 0);
        let mut focused = model.clone();
        focused.keyboard_focus = true;
        let scene = MenuPopup { class: CapyMenu::Context, popup: &focused, hovered_item: Some(0), scale: 1. }.scene(&theme);
        let hover = theme.menu_style(CapyMenu::Context, SurfaceTone::Opaque, Interaction::HOVER).item_fill;
        assert!(scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::QuadSdf { fill, .. } if *fill == hover.0)));
        assert!(!scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::StrokeQuad { .. })));
    }

    #[test]
    fn menu_choices_show_the_gtk_check_mark_and_choice_lists_keep_their_radio_ring() {
        let theme = CapyTheme::default();
        let mut choice = PopupItemSpec::command("Normal", Some(()));
        choice.selected = Some(ChoiceIndicator::Radio(true));
        for (class, checked) in [(CapyMenu::Context, true), (CapyMenu::Button, true), (CapyMenu::ChoiceList, false)] {
            let style = theme.menu_style(class, SurfaceTone::Opaque, Interaction::default());
            let model = PopupModel::from_sections(1, (), "Blend Mode".into(), vec![vec![choice.clone()]], Rect::new(0., 0., 40., 24.), &style, 0);
            let scene = MenuPopup { class, popup: &model, hovered_item: None, scale: 1. }.scene(&theme);
            let check = scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == style.check_icon));
            assert_eq!(check, checked, "{class:?}");
        }
    }
}
