use ctk::{ChoiceIndicator, Interaction, PaintCtx, PopoverBlock, PopoverMenu, PopupItemSpec};
use ctk_scene::{IconId, Rect};
use layer_ui::{CommandId, ContextMenuItem, Localizer, Platform, ZoomMenu};

use crate::{CapyMenu, CapyTheme};

pub const MODE_PICTURE_SIZES: [[f32; 2]; 2] = [[84.0, 42.0], [112.0, 40.0]];

pub fn menu_sections<A>(
    sections: &[Vec<ContextMenuItem>], platform: Platform, loc: &Localizer,
    bind: impl Fn(&ContextMenuItem) -> Option<A> + Copy,
) -> Vec<Vec<PopupItemSpec<A>>> {
    let row = |item: &ContextMenuItem| {
        if item.is_heading() { return PopupItemSpec::heading(item.label.clone()); }
        let submenu = menu_sections(&item.sections, platform, loc, bind);
        let shortcut = item.bindings.first().map(|binding| binding.localized_label(platform, loc))
            .or_else(|| (!item.hint.is_empty()).then(|| item.hint.clone()));
        let tooltip = item.tooltip.as_deref().filter(|s| !s.is_empty()).map(|text| ctk::TooltipContent::titled(item.label.as_str(), text));
        PopupItemSpec {
            label: item.label.clone(), detail: item.detail.as_deref().map(str::to_owned), picture: None, icon: item.icon.as_deref().filter(|s| !s.is_empty()).map(IconId::intern),
            icon_mark: item.icon_mark.as_deref().map(str::to_owned), filled_icon_choice: item.filled_icon_choice,
            shortcut, tooltip, enabled: item.enabled, selected: item.selected.map(if item.exclusive { ChoiceIndicator::Radio } else { ChoiceIndicator::Check }),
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

    pub fn paint_surface<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>) {
        self.menu.paint_surface(ctx, &self.style);
    }

    pub fn paint_body<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row_state: impl Fn(usize) -> Interaction) {
        self.menu.paint_body(ctx, theme, CapyMenu::Context, &self.style, row_state);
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
        let mut stack = ctk::PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(Rect::new(0., 0., 400., 300.));
        stack.open_menu((), "Layer".into(), vec![vec![PopupItemSpec::command("New", Some(()))]], Rect::new(0., 0., 40., 24.), &style, 0);
        let key = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_HOME, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };
        stack.handle_menu_key(&key, &style, Rect::new(0., 0., 400., 300.), 1);
        let scene = stack.menu_scene(CapyMenu::Context, 1., &theme).unwrap();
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
            let scene = MenuPopup { class, popup: &model, scale: 1. }.scene(&theme, ctk_scene::CornerCurve::SQUIRCLE);
            let check = scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == style.check_icon));
            assert_eq!(check, checked, "{class:?}");
        }
    }

    #[test]
    fn filled_icon_choices_have_no_check_mark_and_still_show_the_pointer_and_the_keyboard() {
        for theme in [CapyTheme::dark_default(), CapyTheme::light_default()] {
            for class in [CapyMenu::Context, CapyMenu::Button, CapyMenu::Dropdown, CapyMenu::Phone] {
                let fill = |state| theme.menu_style(class, SurfaceTone::Opaque, state).chosen_fill;
                assert_eq!(fill(Interaction::SELECTED), theme.palette.selection, "{class:?}");
                assert_ne!(fill(Interaction::HOVER), theme.palette.selection, "{class:?}");
                assert_ne!(fill(Interaction::PRESSED), fill(Interaction::HOVER), "{class:?}");

                let icon = Some(IconId::from_static("layer-hand-symbolic"));
                let choice = |chosen| PopupItemSpec { icon, filled_icon_choice: true, selected: Some(ChoiceIndicator::Radio(chosen)), ..PopupItemSpec::command("Hand", Some(())) };
                let style = theme.popup_menu_style(class, None);
                let viewport = Rect::new(0., 0., 400., 300.);
                let mut stack = ctk::PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
                stack.set_viewport(viewport);
                stack.open_menu((), "Finger tool".into(), vec![vec![choice(true), choice(false), PopupItemSpec { icon, ..PopupItemSpec::command("More", Some(())) }]],
                    Rect::new(0., 0., 40., 24.), &style, 0);
                let quads = |stack: &ctk::PopupStack<(), ()>, color: ctk_scene::Color| stack.menu_scene(class, 1., &theme).unwrap().display_list.commands.iter()
                    .filter(|c| matches!(c, DrawCmd::QuadSdf { fill, .. } if *fill == color.0)).count();
                assert_eq!((quads(&stack, fill(Interaction::NONE)), quads(&stack, fill(Interaction::HOVER))), (1, 0), "{class:?}");
                let icons: Vec<_> = stack.menu_scene(class, 1., &theme).unwrap().display_list.commands.iter()
                    .filter_map(|c| match c { DrawCmd::Icon { rect, .. } => Some(rect.x), _ => None }).collect();
                assert_eq!(icons, [icons[0]; 3], "{class:?}: no row has a check mark or its room");

                let key = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_HOME, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };
                stack.handle_menu_key(&key, &style, viewport, 1);
                assert_eq!((quads(&stack, fill(Interaction::NONE)), quads(&stack, fill(Interaction::HOVER))), (0, 1), "{class:?}: the keyboard shows on the chosen row");
            }
        }
    }

    #[test]
    fn hoverable_kit_components_resolve_single_consistent_hover_state_in_light_and_dark() {
        use ctk::{
            ButtonCatalog, CheckboxCatalog, InlineMenu, MenuButtonCatalog, PopupStack,
            ScrollbarCatalog, SegmentedCatalog, SliderCatalog, TabBarCatalog, ToggleCatalog,
        };
        use crate::{
            CapyButton, CapyCheckbox, CapyClass, CapyMenuButton, CapySegmented, CapySlider,
            CapyTabBar, CapyToggle,
        };

        for theme in [CapyTheme::dark_default(), CapyTheme::light_default()] {
            let rest = theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, Interaction::NONE);
            let hover = theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, Interaction::HOVER);
            assert!(rest.transition.is_none() && hover.transition.is_none());
            assert_ne!(hover.item_fill.0, rest.item_fill.0);
            assert!(hover.item_fill.0[3] > 0.0);

            let mut checked = PopupItemSpec::command("Checked", Some(0usize));
            checked.selected = Some(ChoiceIndicator::Check(true));
            let disabled = PopupItemSpec { enabled: false, ..PopupItemSpec::command("Disabled", None) };
            let second = PopupItemSpec::command("Second", Some(1usize));
            let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
            stack.set_viewport(Rect::new(0., 0., 400., 300.));
            stack.open_menu(
                (),
                "Menu".into(),
                vec![vec![PopupItemSpec::heading("Section"), checked.clone(), disabled.clone(), second.clone()]],
                Rect::new(0., 0., 60., 24.),
                &rest,
                0,
            );
            let row_fills = |scene: &ctk_scene::SceneTransaction| -> Vec<[f32; 4]> {
                scene.display_list.commands.iter().filter_map(|c| match c {
                    DrawCmd::QuadSdf { fill, .. } if *fill == hover.item_fill.0 => Some(*fill),
                    _ => None,
                }).collect()
            };

            let open_scene = stack.menu_scene(CapyMenu::Button, 1., &theme).unwrap();
            assert!(row_fills(&open_scene).is_empty(), "anchor highlight must not paint hover fill");

            let pane_rect = stack.top_menu().unwrap().placed_rect(Rect::new(0., 0., 400., 300.));
            let row_pt = |rect: Rect| [pane_rect.x + rect.x + rect.width * 0.5, pane_rect.y + rect.y + rect.height * 0.5];

            let disabled_rect = stack.top_menu().unwrap().items[2].rect;
            stack.pointer_moved(row_pt(disabled_rect));
            let disabled_scene = stack.menu_scene(CapyMenu::Button, 1., &theme).unwrap();
            assert!(row_fills(&disabled_scene).is_empty(), "disabled row must never paint hover fill");

            let second_rect = stack.top_menu().unwrap().items[3].rect;
            stack.pointer_moved(row_pt(second_rect));
            let hovered_scene = stack.menu_scene(CapyMenu::Button, 1., &theme).unwrap();
            assert_eq!(row_fills(&hovered_scene), vec![hover.item_fill.0]);

            let paint_cmds = |paint_fn: &mut dyn FnMut(&mut PaintCtx<'_, (), u8>)| -> Vec<DrawCmd> {
                struct Probe<'a>(&'a mut dyn FnMut(&mut PaintCtx<'_, (), u8>));
                impl ctk::Component for Probe<'_> {
                    type Key = u8;
                    type BuildCtx<'a> = ();
                    type EventCtx<'a> = ();
                    type Target = ();
                    type Msg = ();
                    fn key(&self) -> u8 { 0 }
                    fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
                        (self.0)(out);
                    }
                }
                let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                comps.push(Probe(paint_fn));
                let mut assembly = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), [400., 300.], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
                let mut target = assembly.splice_target();
                comps.build_scene(&(), [400., 300.], 1.0, &mut target);
                assembly.list.commands
            };

            let popover = PopoverMenu::place(
                vec![PopoverBlock::Items(vec![vec![disabled.clone(), second.clone()]])],
                180., Rect::new(0., 0., 60., 24.), Rect::new(0., 0., 400., 300.), 6., &rest,
            );
            let popover_cmds = paint_cmds(&mut |paint| popover.paint(paint, &theme, CapyMenu::Button, &rest, |_| Interaction::HOVER));
            let popover_hovers: Vec<_> = popover_cmds.iter().filter(|c| matches!(c, DrawCmd::QuadSdf { fill, .. } if *fill == hover.item_fill.0)).collect();
            assert_eq!(popover_hovers.len(), 1, "PopoverMenu must gate hover on interactive rows via shared resolver");

            let inline = InlineMenu::place(vec![vec![disabled, second]], [0., 0.], Some(180.), &rest);
            let inline_cmds = paint_cmds(&mut |paint| inline.paint(paint, &theme, CapyMenu::Button, &rest, [0., 0.], |_| Interaction::HOVER));
            let inline_hovers: Vec<_> = inline_cmds.iter().filter(|c| matches!(c, DrawCmd::QuadSdf { fill, .. } if *fill == hover.item_fill.0)).collect();
            assert_eq!(inline_hovers.len(), 1, "InlineMenu must gate hover on interactive rows via shared resolver");

            assert_ne!(
                theme.button_style(CapyButton::default(), SurfaceTone::Opaque, Interaction::HOVER).fill,
                theme.button_style(CapyButton::default(), SurfaceTone::Opaque, Interaction::NONE).fill,
            );
            assert_ne!(
                theme.menu_button_style(CapyMenuButton::Standard, SurfaceTone::Opaque, Interaction::HOVER).fill,
                theme.menu_button_style(CapyMenuButton::Standard, SurfaceTone::Opaque, Interaction::NONE).fill,
            );
            assert_ne!(
                theme.toggle_style(CapyToggle::default(), SurfaceTone::Opaque, Interaction::HOVER).track_fill,
                theme.toggle_style(CapyToggle::default(), SurfaceTone::Opaque, Interaction::NONE).track_fill,
            );
            let cb_hover = theme.checkbox_style(CapyCheckbox::default(), SurfaceTone::Opaque, Interaction::HOVER);
            let cb_rest = theme.checkbox_style(CapyCheckbox::default(), SurfaceTone::Opaque, Interaction::NONE);
            assert_ne!((cb_hover.box_fill, cb_hover.box_border.color), (cb_rest.box_fill, cb_rest.box_border.color));
            assert_ne!(
                theme.segmented_style(CapySegmented::default(), SurfaceTone::Opaque, Interaction::HOVER).item_fill,
                theme.segmented_style(CapySegmented::default(), SurfaceTone::Opaque, Interaction::NONE).item_fill,
            );
            assert_ne!(
                theme.tab_bar_style(CapyTabBar::Document, SurfaceTone::Opaque, Interaction::HOVER).tab_fill,
                theme.tab_bar_style(CapyTabBar::Document, SurfaceTone::Opaque, Interaction::NONE).tab_fill,
            );
            let sl_hover = theme.slider_style(CapySlider::default(), SurfaceTone::Opaque, Interaction::HOVER);
            let sl_rest = theme.slider_style(CapySlider::default(), SurfaceTone::Opaque, Interaction::NONE);
            assert_ne!((sl_hover.thumb_fill, sl_hover.bg_fill, sl_hover.track_fill), (sl_rest.thumb_fill, sl_rest.bg_fill, sl_rest.track_fill));
            assert_ne!(
                theme.scrollbar_style(CapyClass, SurfaceTone::Opaque, Interaction::HOVER).thumb_fill,
                theme.scrollbar_style(CapyClass, SurfaceTone::Opaque, Interaction::NONE).thumb_fill,
            );
        }
    }

    #[test]
    fn menu_sections_maps_item_tooltips_to_titled_popup_tooltips() {
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let item = ContextMenuItem::command("Dry media", layer_ui::UiAction::Invoke { command: CommandId::EditBrush })
            .radio(false)
            .with_tooltip("Graphite simulation.");
        let sections = menu_sections(&[vec![item]], Platform::Gtk, &loc, |_| Some(1usize));
        assert_eq!(
            sections[0][0].tooltip,
            Some(ctk::TooltipContent::titled("Dry media", "Graphite simulation.")),
        );
    }
}
