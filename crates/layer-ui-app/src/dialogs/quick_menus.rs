use layer_ui::{
    ContextMenu, ContextMenuItem, PreferenceAction, PreferencesView, QuickMenuAction,
    QuickMenuPickerMode, QuickMenuTabKey, SettingsPage, UiAction, UiSnapshot,
};
use layer_ui_kit::components::card_grid::FormCardGrid;
use layer_ui_kit::components::form::{
    CardGridKind, CardPicture, Form, FormBlock, FormCard, FormControl, FormHost, FormQuickMenus, FormRow,
    FormSetting, FormTarget, FormToggle, QuickMenuVisuals, ToggleInk,
};

use super::{Activation, DialogItem as D, add_button};

fn preference(action: PreferenceAction) -> UiAction {
    UiAction::Preferences { action }
}

fn quick_menu(action: QuickMenuAction) -> UiAction {
    UiAction::QuickMenu { action }
}

pub(super) fn shown(view: &PreferencesView) -> bool {
    view.page == SettingsPage::QuickMenus && !view.showing_results
}

fn card<'a>(id: u64, picture: CardPicture<'a>, title: &'a str) -> FormCard<'a> {
    FormCard {
        id,
        picture,
        icon: None,
        title,
        subtitle: "",
        tip: "",
        button: None,
        actions: None,
        grip: false,
        remove: None,
        checked: false,
        enabled: true,
        destructive: false,
        pulse: None,
    }
}

fn tab_card_id(menu: u32, key: QuickMenuTabKey) -> u64 {
    ctk::hash_key(("qm-tab", menu, key))
}

pub(super) fn form<'a>(snap: &'a UiSnapshot, view: &'a PreferencesView, fields: &'a FormHost<D>, open_menu: Option<D>) -> Option<Form<'a, D>> {
    if !shown(view) {
        return None;
    }
    let (headroom, rendition) = crate::panels::color::snapshot_color_display(snap, None);
    let palette = snap.brush.color_library.active_palette().swatches.as_slice();
    let visuals = QuickMenuVisuals {
        colors: &snap.brush.colors,
        headroom,
        rendition,
        palette,
        loc: &snap.settings.localization,
        highlights: Some(fields.highlights()),
    };
    let page = &view.quick_menus;
    let copy = &page.copy;
    let mut blocks = Vec::new();

    if let Some(picker) = &page.picker {
        for (gi, group) in picker.groups.iter().enumerate() {
            blocks.push(FormBlock::Heading(&group.title));
            blocks.push(FormBlock::Cards {
                id: D::QuickMenuPickerGroup(gi as u8),
                grid: Box::new(FormCardGrid {
                    kind: CardGridKind::Pictures,
                    cards: group.items.iter().enumerate().map(|(ii, item)| FormCard {
                        icon: Some(item.icon),
                        checked: item.already_added,
                        enabled: !item.already_added,
                        ..card(ctk::hash_key(("qm-pick", gi, ii)), CardPicture::TabPreview(&item.preview), &item.title)
                    }).collect(),
                    trailing: None,
                    visuals,
                    drag: None,
                }),
            });
        }
        return Some(Form { blocks });
    }

    if let Some(opener_page) = &page.opener_page {
        let box_card = if let Some(conflict) = &opener_page.conflict {
            FormCard {
                subtitle: &conflict.detail,
                tip: &conflict.label,
                actions: Some([(&copy.cancel, true), (&copy.replace, true)]),
                ..card(
                    ctk::hash_key(("qm-conflict", opener_page.menu)),
                    CardPicture::Opener { opener: &conflict.opener, key_parts: &conflict.key_parts },
                    if conflict.key_parts.is_empty() { &conflict.label } else { "" },
                )
            }
        } else {
            card(
                ctk::hash_key(("qm-listen", opener_page.menu)),
                CardPicture::ListenDevices { pen_buttons: opener_page.has_pen_buttons },
                opener_page.message.as_deref().unwrap_or(&opener_page.prompt),
            )
        };
        blocks.push(FormBlock::Cards {
            id: D::QuickMenuOpenerBox,
            grid: Box::new(FormCardGrid { kind: CardGridKind::Single, cards: vec![box_card], trailing: None, visuals, drag: None }),
        });
        blocks.push(FormBlock::Row(FormRow {
            id: D::QuickMenuOpenerWhileHeld,
            label: &copy.show_only_while_held,
            description: "",
            control: FormControl::Switch(opener_page.while_held),
            enabled: opener_page.while_held_enabled,
        }));
        for (id, heading, key_tag, choices) in [
            (D::QuickMenuOpenerTaps, &copy.or_finger_tap, "qm-tap", &opener_page.finger_taps),
            (D::QuickMenuOpenerPencil, &copy.or_apple_pencil, "qm-pencil", &opener_page.pencil_gestures),
        ] {
            if !choices.is_empty() {
                blocks.push(FormBlock::Heading(heading));
                blocks.push(FormBlock::Cards {
                    id,
                    grid: Box::new(FormCardGrid {
                        kind: CardGridKind::Taps,
                        cards: choices.iter().enumerate().map(|(i, choice)| FormCard {
                            subtitle: &choice.detail,
                            enabled: choice.enabled,
                            ..card(
                                ctk::hash_key((key_tag, i)),
                                CardPicture::Opener { opener: &choice.opener, key_parts: &[] },
                                &choice.label,
                            )
                        }).collect(),
                        trailing: None,
                        visuals,
                        drag: None,
                    }),
                });
            }
        }
        if opener_page.has_pen_buttons {
            blocks.push(FormBlock::Note(&copy.pen_button_note));
        }
        return Some(Form { blocks });
    }

    if let Some(detail) = &page.detail {
        blocks.push(FormBlock::Heading(&copy.opens_with));
        blocks.push(FormBlock::Cards {
            id: D::QuickMenuOpeners,
            grid: Box::new(FormCardGrid {
                kind: CardGridKind::Keys,
                cards: detail.openers.iter().map(|opener| FormCard {
                    subtitle: &opener.detail,
                    tip: &opener.label,
                    remove: Some(&opener.remove_label),
                    pulse: opener.highlight,
                    ..card(
                        ctk::hash_key(("qm-opener", detail.id, &opener.opener)),
                        CardPicture::Opener { opener: &opener.opener, key_parts: &opener.key_parts },
                        if opener.key_parts.is_empty() { &opener.label } else { "" },
                    )
                }).collect(),
                trailing: Some(card(ctk::hash_key(("qm-add-opener", detail.id)), CardPicture::Plus, &copy.add_opener)),
                visuals,
                drag: None,
            }),
        });
        blocks.push(FormBlock::Heading(&copy.tabs));
        blocks.push(FormBlock::Cards {
            id: D::QuickMenuTabs,
            grid: Box::new(FormCardGrid {
                kind: CardGridKind::Tabs,
                cards: detail.tabs.iter().map(|tab| FormCard {
                    icon: Some(tab.icon),
                    button: tab.is_toolbar.then_some((copy.edit_tools.as_str(), tab.can_edit_tools)),
                    grip: detail.tabs.len() > 1,
                    remove: tab.can_remove.then_some(tab.remove_label.as_str()),
                    pulse: tab.highlight,
                    ..card(
                        tab_card_id(detail.id, tab.key),
                        CardPicture::TabPreview(&tab.preview),
                        &tab.title,
                    )
                }).collect(),
                trailing: detail.can_add_tab.then(|| card(ctk::hash_key(("qm-add-tab", detail.id)), CardPicture::Plus, &copy.add_tab)),
                visuals,
                drag: Some(fields.card_drag()),
            }),
        });
        blocks.push(FormBlock::Break);
        blocks.push(FormBlock::Cards {
            id: D::QuickMenuDelete,
            grid: Box::new(FormCardGrid {
                kind: CardGridKind::Single,
                cards: vec![FormCard {
                    icon: Some("user-trash-symbolic"),
                    destructive: true,
                    ..card(ctk::hash_key(("qm-delete", detail.id)), CardPicture::None, &copy.delete_menu)
                }],
                trailing: None,
                visuals,
                drag: None,
            }),
        });
        return Some(Form { blocks });
    }

    if !page.menus.is_empty() {
        blocks.push(FormBlock::QuickMenus {
            id: D::QuickMenuList,
            list: FormQuickMenus {
                menus: &page.menus,
                opens_with: &copy.opens_with,
                not_set: &copy.not_set,
                visuals,
            },
        });
    }
    blocks.push(FormBlock::Setting(FormSetting {
        row: FormRow {
            id: D::QuickMenuNew,
            label: "",
            description: "",
            control: add_button(&copy.new_menu),
            enabled: page.can_create,
        },
        eye: None,
        reset: None,
        toggles: vec![FormToggle {
            icon: "layer-more-symbolic",
            label: &copy.options,
            on: None,
            enabled: true,
            ink: ToggleInk::Menu(open_menu == Some(D::QuickMenuNew)),
        }],
    }));
    Some(Form { blocks })
}

pub(super) fn activate(view: &PreferencesView, item: D, target: FormTarget) -> Option<Activation> {
    if !shown(view) {
        return None;
    }
    let page = &view.quick_menus;
    let copy = &page.copy;
    match (item, target) {
        (D::QuickMenuList, FormTarget::Option(index)) => {
            let menu = page.menus.get(index)?.id;
            Some(Activation::Action(preference(PreferenceAction::EditQuickMenu { menu })))
        }
        (D::QuickMenuNew, FormTarget::Toggle(0)) => Some(Activation::Menu(ContextMenu {
            title: copy.options.clone(),
            sections: vec![vec![ContextMenuItem {
                enabled: page.can_restore_starter,
                ..ContextMenuItem::command(copy.restore_starter.clone(), quick_menu(QuickMenuAction::RestoreStarter))
            }]],
        })),
        (D::QuickMenuNew, FormTarget::Activate) if page.can_create => {
            Some(Activation::Action(preference(PreferenceAction::OpenQuickMenuPicker { menu: None })))
        }
        (D::QuickMenuPickerGroup(gi), FormTarget::Option(ii)) => {
            let picker = page.picker.as_ref()?;
            let item = picker.groups.get(usize::from(gi))?.items.get(ii)?;
            if item.already_added {
                return None;
            }
            let action = match picker.mode {
                QuickMenuPickerMode::NewMenu => QuickMenuAction::CreateMenu { tab: item.tab.clone() },
                QuickMenuPickerMode::AddTab { menu } => QuickMenuAction::AddTab { menu, tab: item.tab.clone() },
            };
            Some(Activation::Action(quick_menu(action)))
        }
        (D::QuickMenuOpenerBox, FormTarget::Action(0)) => {
            Some(Activation::Action(preference(PreferenceAction::DismissQuickMenuOpenerConflict)))
        }
        (D::QuickMenuOpenerBox, FormTarget::Action(1)) => {
            let capture = view.capture.as_ref().filter(|c| c.conflict.is_some())?;
            Some(Activation::Action(preference(capture.confirm_action())))
        }
        (D::QuickMenuOpenerWhileHeld, FormTarget::Activate) => {
            let opener_page = page.opener_page.as_ref().filter(|p| p.while_held_enabled)?;
            Some(Activation::Action(preference(PreferenceAction::SetQuickMenuOpenerWhileHeld {
                menu: opener_page.menu,
                while_held: !opener_page.while_held,
            })))
        }
        (D::QuickMenuOpenerTaps | D::QuickMenuOpenerPencil, FormTarget::Option(index)) => {
            let opener_page = page.opener_page.as_ref()?;
            let choices = if item == D::QuickMenuOpenerTaps { &opener_page.finger_taps } else { &opener_page.pencil_gestures };
            let choice = choices.get(index).filter(|c| c.enabled)?;
            Some(Activation::Action(preference(PreferenceAction::PickQuickMenuOpener {
                menu: opener_page.menu,
                opener: choice.opener.clone(),
            })))
        }
        (D::QuickMenuOpeners, FormTarget::Option(index)) => {
            let detail = page.detail.as_ref()?;
            let opener = detail.openers.get(index)?.opener.clone();
            Some(Activation::Action(preference(PreferenceAction::BeginQuickMenuOpener {
                menu: detail.id,
                replace: Some(opener),
            })))
        }
        (D::QuickMenuOpeners, FormTarget::Toggle(index)) => {
            let detail = page.detail.as_ref()?;
            let opener = detail.openers.get(index)?.opener.clone();
            Some(Activation::Action(quick_menu(QuickMenuAction::RemoveOpener { menu: detail.id, opener })))
        }
        (D::QuickMenuOpeners, FormTarget::Activate) => {
            let detail = page.detail.as_ref()?;
            Some(Activation::Action(preference(PreferenceAction::BeginQuickMenuOpener {
                menu: detail.id,
                replace: None,
            })))
        }
        (D::QuickMenuTabs, FormTarget::Action(index)) => {
            let detail = page.detail.as_ref()?;
            let tab = detail.tabs.get(index).filter(|t| t.can_edit_tools)?;
            Some(Activation::Action(quick_menu(QuickMenuAction::EditTools { menu: detail.id, tab: tab.key })))
        }
        (D::QuickMenuTabs, FormTarget::Toggle(index)) => {
            let detail = page.detail.as_ref()?;
            let tab = detail.tabs.get(index).filter(|t| t.can_remove)?;
            Some(Activation::Action(quick_menu(QuickMenuAction::RemoveTab { menu: detail.id, panel: tab.panel })))
        }
        (D::QuickMenuTabs, FormTarget::Activate) => {
            let detail = page.detail.as_ref().filter(|d| d.can_add_tab)?;
            Some(Activation::Action(preference(PreferenceAction::OpenQuickMenuPicker { menu: Some(detail.id) })))
        }
        (D::QuickMenuDelete, FormTarget::Option(0)) => {
            let detail = page.detail.as_ref()?;
            Some(Activation::Action(quick_menu(QuickMenuAction::DeleteMenu { menu: detail.id })))
        }
        _ => None,
    }
}

pub(super) fn card_keys(view: &PreferencesView, item: D) -> Option<Vec<u64>> {
    if !shown(view) || item != D::QuickMenuTabs {
        return None;
    }
    let detail = view.quick_menus.detail.as_ref()?;
    Some(detail.tabs.iter().map(|tab| tab_card_id(detail.id, tab.key)).collect())
}

pub(super) fn reorder_cards(view: &PreferencesView, item: D, order: &[u64]) -> Option<UiAction> {
    if !shown(view) || item != D::QuickMenuTabs {
        return None;
    }
    let detail = view.quick_menus.detail.as_ref()?;
    let mapped: Vec<QuickMenuTabKey> = order
        .iter()
        .filter_map(|&id| detail.tabs.iter().find(|t| tab_card_id(detail.id, t.key) == id).map(|t| t.key))
        .collect();
    Some(quick_menu(QuickMenuAction::ReorderTabs {
        menu: detail.id,
        order: mapped,
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use layer_ui::{
        ContactPhase, Platform, PointerButton, SettingsPage,
        STARTER_QUICK_MENU_ID, UiAction, UiSession,
    };
    use layer_ui_kit::components::form::FormPart;
    use crate::overlays::OverlayPart;
    use crate::tests::{DummyRenderer, OutcomeActions, snapshot_of, test_session_for_viewport};
    use crate::WorkspaceHost;
    use super::*;

    struct Mounted {
        session: UiSession<DummyRenderer>,
        host: WorkspaceHost,
        t: u64,
        viewport: [f32; 2],
        dark: bool,
    }

    impl Mounted {
        fn open(platform: Platform, viewport: [f32; 2], dark: bool) -> Self {
            let mut m = Self {
                session: test_session_for_viewport(platform, viewport.map(|v| v as u32)),
                host: WorkspaceHost::new(),
                t: 0,
                viewport,
                dark,
            };
            m.sync([UiAction::OpenSettings { page: SettingsPage::QuickMenus }]);
            m.t += 600_000_000;
            let _ = m.host.build_scene(viewport, 1.0, Some(dark), m.t);
            m
        }
        fn sync(&mut self, actions: impl IntoIterator<Item = UiAction>) {
            for action in actions {
                self.session.dispatch(action).unwrap();
            }
            self.t += 1_000_000;
            self.host.update_snapshot(Arc::new(snapshot_of(&mut self.session)), self.t);
            let _ = self.host.build_scene(self.viewport, 1.0, Some(self.dark), self.t);
            self.t += 600_000_000;
            let _ = self.host.build_scene(self.viewport, 1.0, Some(self.dark), self.t);
        }
        fn hit(&self, item: D, target: FormTarget) -> Option<ctk_scene::Rect> {
            let layout = self.host.latest_layout();
            layout.hits.iter().find_map(|(rect, hit)| {
                layout.parts.with_overlay(*hit, |part| {
                    (*part == OverlayPart::Form(FormPart { item, target })).then_some(*rect)
                }).flatten()
            })
        }
        fn tab_id(&self, index: usize) -> u64 {
            let detail = self.session.preferences().unwrap().quick_menus.detail.unwrap();
            tab_card_id(detail.id, detail.tabs[index].key)
        }
        fn tab_card(&self, index: usize) -> Option<ctk_scene::Rect> {
            self.hit(D::QuickMenuTabs, FormTarget::Card(self.tab_id(index)))
        }
        fn tab_grip(&self, index: usize) -> Option<ctk_scene::Rect> {
            self.hit(D::QuickMenuTabs, FormTarget::CardGrip(self.tab_id(index)))
        }
        fn click(&mut self, item: D, target: FormTarget) -> Vec<UiAction> {
            let vp = self.viewport;
            for delta in std::iter::repeat_n(60.0_f32, 50).chain(std::iter::repeat_n(-80.0_f32, 80)) {
                if let Some(r) = self.hit(item, target) {
                    let pt = [r.x + r.width * 0.5, r.y + r.height * 0.5];
                    if self.host.latest_layout().hits.hit_test_owned_scrolled(pt, &[]).is_some_and(|(_, _, h, _)| {
                        self.host.latest_layout().parts.with_overlay(*h, |p| *p == OverlayPart::Form(FormPart { item, target })) == Some(true)
                    }) {
                        self.t += 1_000;
                        let mut out: Vec<_> = self.host.pointer_event(ContactPhase::Down, PointerButton::Primary, pt, vp, self.t).into_ui_actions().collect();
                        out.extend(self.host.pointer_event(ContactPhase::Up, PointerButton::Primary, pt, vp, self.t + 1).into_ui_actions());
                        return out;
                    }
                }
                self.t += 1_000;
                let _ = self.host.scroll_event([vp[0] * 0.5, vp[1] * 0.5], [0.0, delta], self.t);
                let _ = self.host.build_scene(vp, 1.0, Some(self.dark), self.t);
            }
            panic!("missing hit for {item:?} {target:?}");
        }
    }

    fn escape_key() -> ctk::text_edit::KeyPress {
        ctk::text_edit::KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE,
            utf8: String::new(),
            modifiers: ctk::text_edit::KeyModifiers::default(),
        }
    }

    fn key_input(key: &str, pressed: bool) -> layer_ui::UiInput {
        layer_ui::UiInput::Key {
            key: key.to_owned(),
            latin: None,
            pressed,
            repeat: false,
            modifiers: layer_ui::Modifiers::default(),
            editing: false,
            divider: None,
        }
    }

    fn shadows(m: &mut Mounted, alpha: f32) -> Vec<(ctk_scene::Rect, ctk_scene::Radii, [f32; 2], f32)> {
        let built = m.host.build_scene(m.viewport, 1.0, Some(m.dark), m.t);
        built.scene.display_list.commands.iter().filter_map(|cmd| match *cmd {
            ctk_scene::DrawCmd::ShadowSdf { rect, radii, color, offset, blur_radius, .. } if (color[3] - alpha).abs() < 1e-4 =>
                Some((rect, radii, offset, blur_radius)),
            _ => None,
        }).collect()
    }

    #[test]
    fn quick_menu_cards_and_pictures_cast_the_same_soft_shadow_in_light_and_dark() {
        let [light, dark] = [false, true].map(|dark| {
            let mut m = Mounted::open(Platform::Gtk, [1400.0, 1400.0], dark);
            let menus = m.session.preferences().unwrap().quick_menus.menus.len();
            let pictures = shadows(&mut m, 0.27);
            assert_eq!(pictures.len(), menus, "dark={dark}");
            let actions = m.click(D::QuickMenuList, FormTarget::Option(0));
            m.sync(actions);
            let card = m.tab_card(0).expect("first tab card");
            let cards = shadows(&mut m, 0.2);
            let &(_, radii, offset, blur) = cards.iter().find(|(rect, ..)| *rect == card).expect("card shadow");
            assert_eq!((radii, offset, blur), (ctk_scene::Radii::uniform(layer_ui::squircle_radius(14.0)), [0.0, 2.0], 7.0), "dark={dark}");
            (pictures, cards)
        });
        assert_eq!(light, dark);
    }

    #[test]
    fn quick_menu_preferences_desktop_and_phone_light_and_dark_end_to_end() {
        for (platform, viewport) in [(Platform::Gtk, [1400.0, 900.0]), (Platform::Android, [390.0, 844.0])] {
            for dark in [false, true] {
                let mut m = Mounted::open(platform, viewport, dark);
                let list_row = m.hit(D::QuickMenuList, FormTarget::Option(0)).expect("starter row");
                assert!(m.hit(D::QuickMenuNew, FormTarget::Activate).is_some());
                let more_btn = m.hit(D::QuickMenuNew, FormTarget::Toggle(0)).expect("more button");
                let expected_side = layer_ui_kit::CapyTheme::light_default().metrics.form.field_height;
                assert_eq!((more_btn.width, more_btn.height), (expected_side, expected_side));
                let _ = m.click(D::QuickMenuNew, FormTarget::Toggle(0));
                let more = m.host.active_menu_popup().expect("options menu");
                assert!(!more.items[0].enabled, "Restore Essentials disabled when unchanged");
                let gap = layer_ui_kit::CapyTheme::light_default().popup_menu_style(layer_ui_kit::CapyMenu::Value, None).anchor_gap;
                let row_r = m.hit(D::QuickMenuNew, FormTarget::Activate).expect("new row");
                let card_right = more_btn.max_x() + (row_r.height - more_btn.height) * 0.5;
                let menu_r = more.placed_rect(ctk_scene::Rect::from_size(viewport));
                assert!((menu_r.max_x() - card_right).abs() < 1.5, "menu right-aligned with card: menu={menu_r:?}, card_right={card_right}");
                assert!((menu_r.y - (row_r.max_y() + gap)).abs() < 1.5, "menu sits below row with shared gap: menu={menu_r:?}, row={row_r:?}, gap={gap}");
                let built_open = m.host.build_scene(viewport, 1.0, Some(dark), m.t + 1);
                let has_pressed_fill = built_open.scene.display_list.commands.iter().any(|cmd| matches!(cmd,
                    ctk_scene::DrawCmd::QuadSdf { fill, .. } if fill[3] > 0.05 && {
                        let r = cmd.world_bounds(&built_open.scene.transforms);
                        (r.x - more_btn.x).abs() < 1.0 && (r.y - more_btn.y).abs() < 1.0
                            && (r.width - more_btn.width).abs() < 1.0 && (r.height - more_btn.height).abs() < 1.0
                    }
                ));
                assert!(has_pressed_fill, "more button keeps pressed fill while menu is open");
                let _ = m.host.key_event(&escape_key(), m.t + 2);
                if viewport[0] <= 400.0 {
                    let built = m.host.build_scene(viewport, 1.0, Some(dark), m.t + 2);
                    let mut title_rect = None;
                    let mut openers_rect = None;
                    for (run, rect) in built.scene.text_runs_in_view() {
                        if rect.y >= list_row.y && rect.y < list_row.max_y() {
                            if run.text.contains("Essentials") {
                                title_rect = Some(rect);
                            } else if run.text.contains("Right-click") || run.text.contains("Pen button") || run.text.starts_with("Y") {
                                openers_rect = Some(rect);
                            }
                        }
                    }
                    let tr = title_rect.expect("390px row paints menu title");
                    let or = openers_rect.expect("390px row paints openers");
                    assert!(tr.width > 100.0 && or.width > 60.0, "both lines have readable width: title={tr:?}, openers={or:?}");
                    assert!(or.y > tr.y, "openers sit below menu name on narrow screens: title={tr:?}, openers={or:?}");
                }

                let open_detail = m.click(D::QuickMenuList, FormTarget::Option(0));
                m.sync(open_detail);
                assert!(m.hit(D::QuickMenuOpeners, FormTarget::Activate).is_some());
                assert!(m.hit(D::QuickMenuOpeners, FormTarget::Option(0)).is_some());
                assert!(m.hit(D::QuickMenuTabs, FormTarget::Action(0)).is_some(), "toolbar tab has Edit Tools");
                assert!(m.hit(D::QuickMenuTabs, FormTarget::Action(1)).is_none(), "panel tab omits Edit Tools");
                assert!(m.hit(D::QuickMenuTabs, FormTarget::Toggle(0)).is_some(), "multi-tab menu shows remove");

                let begin = m.click(D::QuickMenuOpeners, FormTarget::Activate);
                m.sync(begin);
                assert!(m.session.preferences().unwrap().quick_menus.opener_page.is_some());
                assert!(m.hit(D::QuickMenuOpenerTaps, FormTarget::Option(0)).is_some());
                let host_esc = m.host.key_event(&escape_key(), m.t + 5);
                assert!(!host_esc.consumed, "Key page lets shell forward Escape to session");
                let _ = m.session.input(key_input("escape", true)).unwrap();
                m.sync([]);
                let _ = m.session.input(key_input("escape", false)).unwrap();
                assert!(m.session.preferences().unwrap().quick_menus.opener_page.is_none());
                assert!(m.hit(D::QuickMenuOpeners, FormTarget::Activate).is_some());

                let grip = m.tab_grip(0).expect("reorder grip");
                let card2 = m.tab_card(2).expect("target card");
                let g_pt = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
                let d_pt = [card2.x + card2.width * 0.5, card2.y + card2.height * 0.5];
                let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, g_pt, viewport, m.t + 10);
                let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, d_pt, viewport, m.t + 20);
                let dropped: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, d_pt, viewport, m.t + 30).into_ui_actions().collect();
                assert!(dropped.iter().any(|a| matches!(a, UiAction::QuickMenu { action: QuickMenuAction::ReorderTabs { menu, .. } } if *menu == STARTER_QUICK_MENU_ID)));
                m.sync(dropped);

                let delete = m.click(D::QuickMenuDelete, FormTarget::Option(0));
                m.sync(delete);
                let _ = m.click(D::QuickMenuNew, FormTarget::Toggle(0));
                let more = m.host.active_menu_popup().expect("options menu");
                assert!(more.items[0].enabled, "Restore Essentials enabled when starter is gone");
                let _ = m.host.key_event(&escape_key(), m.t + 40);

                let open_picker = m.click(D::QuickMenuNew, FormTarget::Activate);
                m.sync(open_picker);
                assert!(m.session.preferences().unwrap().quick_menus.picker.is_some());
                assert!(m.hit(D::QuickMenuPickerGroup(0), FormTarget::Option(0)).is_some());
                let back: Vec<_> = m.host.key_event(&escape_key(), m.t + 50).into_ui_actions().collect();
                m.sync(back);
                assert_eq!(m.session.preferences().unwrap().quick_menus.menus.len(), 2, "backing out of picker creates nothing");

                let open_picker = m.click(D::QuickMenuNew, FormTarget::Activate);
                m.sync(open_picker);
                let pick = m.click(D::QuickMenuPickerGroup(0), FormTarget::Option(0));
                m.sync(pick);
                assert!(m.session.preferences().unwrap().quick_menus.opener_page.is_some(), "New Quick Menu lands on Key page");
                let _ = m.session.input(key_input("escape", true)).unwrap();
                m.sync([]);
                let _ = m.session.input(key_input("escape", false)).unwrap();
                assert!(m.hit(D::QuickMenuTabs, FormTarget::Toggle(0)).is_none(), "single tab omits remove button");

                m.sync([preference(PreferenceAction::CloseQuickMenu)]);
                for _ in 3..layer_ui::MAX_QUICK_MENUS {
                    m.session.dispatch(quick_menu(QuickMenuAction::CreateMenu {
                        tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Layers },
                    })).unwrap();
                }
                m.sync([preference(PreferenceAction::CloseQuickMenu)]);
                assert!(m.hit(D::QuickMenuNew, FormTarget::Activate).is_none(), "New Quick Menu disabled at cap");
                let _ = m.click(D::QuickMenuNew, FormTarget::Toggle(0));
                let more_full = m.host.active_menu_popup().expect("options menu");
                assert!(!more_full.items[0].enabled, "Restore Essentials disabled at cap");
                let _ = m.host.key_event(&escape_key(), m.t + 70);

                let extra_id = m.session.preferences().unwrap().quick_menus.menus.last().unwrap().id;
                m.sync([quick_menu(QuickMenuAction::DeleteMenu { menu: extra_id })]);
                let _ = m.click(D::QuickMenuNew, FormTarget::Toggle(0));
                let restore_action = m.host.active_menu_popup().unwrap().items[0].action.clone().unwrap();
                assert!(m.host.close_menu_popup().needs_rebuild);
                m.sync([restore_action]);
                assert!(!m.session.preferences().unwrap().quick_menus.can_restore_starter);

                let open_starter = m.click(D::QuickMenuList, FormTarget::Option(0));
                m.sync(open_starter);
                m.session.set_gallery_shown(true);
                m.sync([]);
                assert!(m.hit(D::QuickMenuTabs, FormTarget::Action(0)).is_none(), "Edit Tools dimmed/unclickable when no drawing open");
                m.session.set_gallery_shown(false);
                m.sync([]);
                let edit_tools = m.click(D::QuickMenuTabs, FormTarget::Action(0));
                m.sync(edit_tools);
                assert!(m.session.preferences().is_none(), "Edit Tools closes Preferences");
                assert!(m.session.state().customization.quick_menu.is_some(), "Edit Tools opens menu on canvas");
            }
        }
    }

    #[test]
    fn quick_menu_list_pictures_layout_a11y_scroll_and_german() {
        use ctk_scene::DrawCmd;
        use layer_ui::{COLOR_QUICK_MENU_ID, LAYERS_QUICK_MENU_ID, Localizer, Panel, QuickMenuNewTab, UiLanguage};

        let in_box = |b: ctk_scene::Rect, row: ctk_scene::Rect| {
            b.x >= row.x - 1.0 && b.max_x() <= row.max_x() + 1.0 && b.y >= row.y - 1.0 && b.max_y() <= row.max_y() + 1.0
        };
        let has_polyline = |built: &crate::BuiltScene, row: ctk_scene::Rect| {
            built.scene.display_list.commands.iter().any(|c| {
                matches!(c, DrawCmd::Polyline { .. }) && {
                    let b = c.world_bounds(&built.scene.transforms);
                    b.x < row.max_x() && b.max_x() > row.x && b.y < row.max_y() && b.max_y() > row.y
                }
            })
        };

        for (platform, viewport) in [(Platform::Gtk, [1400.0, 900.0]), (Platform::Android, [390.0, 844.0])] {
            for dark in [false, true] {
                let mut m = Mounted::open(platform, viewport, dark);
                m.sync([COLOR_QUICK_MENU_ID, LAYERS_QUICK_MENU_ID].map(|menu| quick_menu(QuickMenuAction::DeleteMenu { menu })));
                let row0 = m.hit(D::QuickMenuList, FormTarget::Option(0)).expect("lone starter row");
                let built = m.host.build_scene(viewport, 1.0, Some(dark), m.t + 1);
                assert!(has_polyline(&built, row0), "lone menu paints paper brush strokes");
                let title_r = built.scene.text_runs_in_view().into_iter().find(|(run, r)| in_box(*r, row0) && run.text.as_ref() == "Essentials").unwrap().1;
                let pic_r = built.scene.display_list.commands.iter().filter_map(|c| match c {
                    DrawCmd::Icon { icon, .. } if icon.as_str() == "pencil" => {
                        let r = c.world_bounds(&built.scene.transforms);
                        in_box(r, row0).then_some(r)
                    }
                    _ => None,
                }).next().expect("toolbar tile icon");
                if viewport[0] <= 400.0 {
                    assert!(pic_r.max_y() < title_r.y, "phone lone menu puts picture above text");
                } else {
                    assert!(pic_r.max_x() < title_r.x, "desktop lone menu puts picture left of text");
                }
                let layout = m.host.latest_layout();
                let hits_in_row = layout.hits.iter().filter(|(r, h)| {
                    layout.parts.with_overlay(**h, |_| true) == Some(true) && in_box(**r, row0)
                }).count();
                assert_eq!(hits_in_row, 1, "picture adds no hit targets");
                let tree = m.host.build_accessibility_tree();
                assert!(tree.nodes.iter().any(|(_, n)| n.label().is_some_and(|l| l.starts_with("Essentials, Tool Set, Tools, Color, Palettes. Opens with Y"))));
            }
        }

        let mut m = Mounted::open(Platform::Gtk, [1400.0, 900.0], false);
        m.session.dispatch(quick_menu(QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::NewToolbar })).unwrap();
        m.sync([preference(PreferenceAction::CloseQuickMenu)]);
        let built = m.host.build_scene([1400.0, 900.0], 1.0, Some(false), m.t + 1);
        let strip_fill = layer_ui_kit::CapyTheme::light_default().palette.tabbar_opaque.0;
        let has_strip = |row: ctk_scene::Rect| built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::QuadSdf { fill, .. } if *fill == strip_fill && in_box(c.world_bounds(&built.scene.transforms), row)));
        let row0 = m.hit(D::QuickMenuList, FormTarget::Option(0)).unwrap();
        let row1 = m.hit(D::QuickMenuList, FormTarget::Option(1)).unwrap();
        let row2 = m.hit(D::QuickMenuList, FormTarget::Option(2)).unwrap();
        let row3 = m.hit(D::QuickMenuList, FormTarget::Option(3)).unwrap();
        assert!([row0, row1, row2, row3].into_iter().all(|row| !has_polyline(&built, row)), "multi-menu list omits paper strokes");
        assert!(has_strip(row0), "5-tab menu draws tab strip");
        assert!(!has_strip(row1) && !has_strip(row2) && !has_strip(row3), "single-tab menus draw no tab strip");
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Custom(_)) && in_box(c.world_bounds(&built.scene.transforms), row1)), "Color menu paints color wheel");
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-plus-symbolic") && in_box(c.world_bounds(&built.scene.transforms), row3)), "empty toolbar paints placeholder icon");

        for _ in 4..layer_ui::MAX_QUICK_MENUS {
            m.session.dispatch(quick_menu(QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } })).unwrap();
        }
        m.sync([preference(PreferenceAction::CloseQuickMenu)]);
        assert!(!m.click(D::QuickMenuList, FormTarget::Option(layer_ui::MAX_QUICK_MENUS - 1)).is_empty(), "32 menus scroll to the last row");

        let mut de = Mounted::open(Platform::Android, [390.0, 844.0], false);
        de.session.set_localization(Localizer::shared(UiLanguage::German));
        de.session.dispatch(quick_menu(QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::StarterToolbar })).unwrap();
        let new_id = de.session.preferences().unwrap().quick_menus.menus.last().unwrap().id;
        de.session.dispatch(quick_menu(QuickMenuAction::AddTab { menu: new_id, tab: QuickMenuNewTab::Panel { panel: Panel::ToolSettings } })).unwrap();
        de.sync([preference(PreferenceAction::CloseQuickMenu)]);
        let built_de = de.host.build_scene([390.0, 844.0], 1.0, Some(false), de.t + 1);
        for index in [0, 3] {
            let row = de.hit(D::QuickMenuList, FormTarget::Option(index)).unwrap();
            for (run, rect) in built_de.scene.text_runs_in_view() {
                if rect.y >= row.y - 1.0 && rect.y < row.max_y() {
                    assert!(rect.x >= row.x && rect.max_x() <= row.max_x() + 0.5 && rect.max_y() <= row.max_y() + 1.0,
                        "German text {:?} clipped at 390px: {rect:?} vs {row:?}", run.text);
                }
            }
        }
    }

    #[test]
    fn quick_menu_tab_card_drag_mouse_touch_pen_grip_smooth_slide_and_glide() {
        for (platform, viewport) in [(Platform::Gtk, [1400.0, 900.0]), (Platform::Android, [390.0, 844.0])] {
            let mut m = Mounted::open(platform, viewport, false);
            m.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);

            let id0 = m.tab_id(0);
            let id1 = m.tab_id(1);
            let card0 = m.hit(D::QuickMenuTabs, FormTarget::Card(id0)).unwrap();
            let card1 = m.hit(D::QuickMenuTabs, FormTarget::Card(id1)).unwrap();
            let start = [card0.x + card0.width * 0.5, card0.y + card0.height * 0.4];
            let over1 = [card1.x + card1.width * 0.5, card1.y + card1.height * 0.4];

            m.t += 16_000_000;
            let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, viewport, m.t);
            m.t += 16_000_000;
            let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, [start[0] + 16.0, start[1]], viewport, m.t);
            let _ = m.host.build_scene(viewport, 1.0, Some(false), m.t);
            m.t += 16_000_000;
            let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, over1, viewport, m.t);
            let _ = m.host.build_scene(viewport, 1.0, Some(false), m.t);
            m.t += 50_000_000;
            let _ = m.host.build_scene(viewport, 1.0, Some(false), m.t);
            let mid_card1 = m.hit(D::QuickMenuTabs, FormTarget::Card(id1)).unwrap();
            assert!(
                mid_card1.x > card0.x + 2.0 && mid_card1.x < card1.x - 2.0,
                "neighbour must slide smoothly mid-drag on {platform:?}: start={}, mid={}, target={}",
                card1.x, mid_card1.x, card0.x
            );

            let release_pos = [over1[0] + 24.0, over1[1] + 20.0];
            m.t += 16_000_000;
            let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, release_pos, viewport, m.t);
            let _ = m.host.build_scene(viewport, 1.0, Some(false), m.t);
            m.t += 16_000_000;
            let dropped: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, release_pos, viewport, m.t).into_ui_actions().collect();
            assert!(dropped.iter().any(|a| matches!(a, UiAction::QuickMenu { action: QuickMenuAction::ReorderTabs { .. } })));
            for a in dropped {
                m.session.dispatch(a).unwrap();
            }
            m.host.update_snapshot(Arc::new(snapshot_of(&mut m.session)), m.t);
            let _ = m.host.build_scene(viewport, 1.0, Some(false), m.t);
            m.t += 50_000_000;
            let _ = m.host.build_scene(viewport, 1.0, Some(false), m.t);
            let landing_card = m.hit(D::QuickMenuTabs, FormTarget::Card(id0)).unwrap();
            assert!(
                (landing_card.x - card1.x).abs() > 2.0 || (landing_card.y - card1.y).abs() > 2.0,
                "dropped card must glide on release instead of snapping: landing={landing_card:?}, slot={card1:?}"
            );
            m.t += 400_000_000;
            let _ = m.host.build_scene(viewport, 1.0, Some(false), m.t);
            let settled_card = m.hit(D::QuickMenuTabs, FormTarget::Card(id0)).unwrap();
            assert!((settled_card.x - card1.x).abs() < 1.0 && (settled_card.y - card1.y).abs() < 1.0);

            for use_pen in [false, true] {
                let c0 = m.tab_card(0).unwrap();
                let c1 = m.tab_card(1).unwrap();
                let p0 = [c0.x + c0.width * 0.5, c0.y + c0.height * 0.4];
                let p1 = [c1.x + c1.width * 0.5, c1.y + c1.height * 0.4];
                m.t += 16_000_000;
                if use_pen {
                    let _ = m.host.pen_event_with_tool(1, ContactPhase::Down, p0, viewport, m.t);
                } else {
                    let _ = m.host.touch_event(1, ContactPhase::Down, p0, viewport, m.t);
                }
                let _ = m.host.next_timer_ns().expect("hold drag timer");
                m.t += 600_000_000;
                let _ = m.host.tick_timers(m.t);
                let _ = m.host.build_scene(viewport, 1.0, Some(false), m.t);
                m.t += 16_000_000;
                let _ = if use_pen {
                    m.host.pen_event_with_tool(1, ContactPhase::Move, p1, viewport, m.t)
                } else {
                    m.host.touch_event(1, ContactPhase::Move, p1, viewport, m.t)
                };
                let _ = m.host.build_scene(viewport, 1.0, Some(false), m.t);
                m.t += 16_000_000;
                let out: Vec<_> = (if use_pen {
                    m.host.pen_event_with_tool(1, ContactPhase::Up, p1, viewport, m.t)
                } else {
                    m.host.touch_event(1, ContactPhase::Up, p1, viewport, m.t)
                }).into_ui_actions().collect();
                assert!(out.iter().any(|a| matches!(a, UiAction::QuickMenu { action: QuickMenuAction::ReorderTabs { .. } })),
                    "hold body drag reorders (pen={use_pen})");
                m.sync(out);

                let g0 = m.tab_grip(0).unwrap();
                let c1 = m.tab_card(1).unwrap();
                let gp = [g0.x + g0.width * 0.5, g0.y + g0.height * 0.5];
                let dp = [c1.x + c1.width * 0.5, c1.y + c1.height * 0.5];
                m.t += 16_000_000;
                let _ = if use_pen {
                    m.host.pen_event_with_tool(2, ContactPhase::Down, gp, viewport, m.t)
                } else {
                    m.host.touch_event(2, ContactPhase::Down, gp, viewport, m.t)
                };
                m.t += 16_000_000;
                let _ = if use_pen {
                    m.host.pen_event_with_tool(2, ContactPhase::Move, dp, viewport, m.t)
                } else {
                    m.host.touch_event(2, ContactPhase::Move, dp, viewport, m.t)
                };
                let _ = m.host.build_scene(viewport, 1.0, Some(false), m.t);
                m.t += 16_000_000;
                let out: Vec<_> = (if use_pen {
                    m.host.pen_event_with_tool(2, ContactPhase::Up, dp, viewport, m.t)
                } else {
                    m.host.touch_event(2, ContactPhase::Up, dp, viewport, m.t)
                }).into_ui_actions().collect();
                assert!(out.iter().any(|a| matches!(a, UiAction::QuickMenu { action: QuickMenuAction::ReorderTabs { .. } })),
                    "immediate grip drag reorders ({platform:?} pen={use_pen})");
                m.sync(out);
            }
        }
    }

    #[test]
    fn quick_menu_tab_card_drag_escape_scroll_and_remove_mid_landing() {
        let vp = [1200.0, 520.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        for panel in [layer_ui::Panel::Sizes, layer_ui::Panel::Brushes, layer_ui::Panel::Navigator, layer_ui::Panel::Histogram] {
            m.session.dispatch(quick_menu(QuickMenuAction::AddTab {
                menu: STARTER_QUICK_MENU_ID,
                tab: layer_ui::QuickMenuNewTab::Panel { panel },
            })).unwrap();
        }
        m.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);

        let initial_order: Vec<_> = m.session.preferences().unwrap().quick_menus.detail.unwrap().tabs.iter().map(|t| t.key).collect();
        let c0 = m.tab_card(0).unwrap();
        let c1 = m.tab_card(1).unwrap();
        let p0 = [c0.x + c0.width * 0.5, c0.y + c0.height * 0.4];
        let p1 = [c1.x + c1.width * 0.5, c1.y + c1.height * 0.4];
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, p0, vp, m.t);
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, p1, vp, m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        m.t += 16_000_000;
        let esc = m.host.key_event(&escape_key(), m.t);
        assert!(esc.consumed && esc.into_ui_actions().next().is_none(), "Escape cancels drag without leaving page");
        assert!(m.session.preferences().unwrap().quick_menus.detail.is_some());
        let _ = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, p1, vp, m.t + 16_000_000);
        m.t += 400_000_000;
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        let after_cancel: Vec<_> = m.session.preferences().unwrap().quick_menus.detail.unwrap().tabs.iter().map(|t| t.key).collect();
        assert_eq!(after_cancel, initial_order);

        let c0 = m.tab_card(0).unwrap();
        let c1 = m.tab_card(1).unwrap();
        let p0 = [c0.x + c0.width * 0.5, c0.y + c0.height * 0.4];
        let p1 = [c1.x + c1.width * 0.5, c1.y + c1.height * 0.4];
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, p0, vp, m.t);
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, p1, vp, m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        assert!(m.host.has_pointer_capture());
        m.t += 16_000_000;
        let cancel_out = m.host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, p1, vp, m.t);
        assert!(!m.host.has_pointer_capture(), "router cancel on blur/rotation releases drag capture");
        assert!(cancel_out.into_ui_actions().next().is_none(), "router cancel cancels drag without reordering");
        m.t += 400_000_000;
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        let after_blur: Vec<_> = m.session.preferences().unwrap().quick_menus.detail.unwrap().tabs.iter().map(|t| t.key).collect();
        assert_eq!(after_blur, initial_order);

        let c0 = m.tab_card(0).unwrap();
        let c1 = m.tab_card(1).unwrap();
        let p0 = [c0.x + c0.width * 0.5, c0.y + c0.height * 0.4];
        let p1 = [c1.x + c1.width * 0.5, c1.y + c1.height * 0.4];
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, p0, vp, m.t);
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, p1, vp, m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        let dragged_panel = m.session.preferences().unwrap().quick_menus.detail.unwrap().tabs[0].panel;
        m.session.dispatch(quick_menu(QuickMenuAction::RemoveTab { menu: STARTER_QUICK_MENU_ID, panel: dragged_panel })).unwrap();
        m.t += 16_000_000;
        m.host.update_snapshot(Arc::new(snapshot_of(&mut m.session)), m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        let release_removed: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, p1, vp, m.t + 16_000_000).into_ui_actions().collect();
        assert!(release_removed.is_empty(), "removing dragged tab mid-drag drops no reorder");
        m.t += 400_000_000;
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        let after_held_remove = m.session.preferences().unwrap().quick_menus.detail.unwrap().tabs.len();
        assert_eq!(after_held_remove, initial_order.len() - 1);

        let (scroll_key, _) = content_scroll(&m.host);
        let c0 = m.tab_card(0).unwrap();
        let p0 = [c0.x + c0.width * 0.5, c0.y + c0.height * 0.4];
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, p0, vp, m.t);
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, [p0[0] + 18.0, p0[1]], vp, m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        m.t += 16_000_000;
        let _ = m.host.scroll_event(p0, [0.0, 260.0], m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        assert!(m.host.scroll_offset(scroll_key) > 50.0, "wheel scrolls mid-drag");
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, [p0[0] + 18.0, p0[1] + 20.0], vp, m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        m.t += 16_000_000;
        let dropped: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, [p0[0] + 18.0, p0[1] + 20.0], vp, m.t).into_ui_actions().collect();
        assert!(dropped.iter().any(|a| matches!(a, UiAction::QuickMenu { action: QuickMenuAction::ReorderTabs { .. } })),
            "scrolled drag drops into scrolled slot");
        for a in dropped {
            m.session.dispatch(a).unwrap();
        }
        m.host.update_snapshot(Arc::new(snapshot_of(&mut m.session)), m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        let removed_panel = m.session.preferences().unwrap().quick_menus.detail.unwrap().tabs.iter()
            .find(|t| t.can_remove).unwrap().panel;
        m.session.dispatch(quick_menu(QuickMenuAction::RemoveTab { menu: STARTER_QUICK_MENU_ID, panel: removed_panel })).unwrap();
        m.t += 40_000_000;
        m.host.update_snapshot(Arc::new(snapshot_of(&mut m.session)), m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        m.t += 400_000_000;
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        assert_eq!(m.session.preferences().unwrap().quick_menus.detail.unwrap().tabs.len(), after_held_remove - 1);
    }

    #[test]
    fn quick_menu_key_page_capture_conflicts_replace_change_mac_and_suppression() {
        let vp = [1400.0, 900.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        m.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);

        let add = m.click(D::QuickMenuOpeners, FormTarget::Activate);
        m.sync(add);
        let same = m.session.input(key_input("y", true)).unwrap();
        assert!(same.handled);
        m.sync([]);
        let page = m.session.preferences().unwrap().quick_menus.opener_page.unwrap();
        assert!(page.message.as_deref().is_some_and(|msg| msg.contains("Y")), "same-menu message shown: {:?}", page.message);
        let _ = m.session.input(key_input("y", false)).unwrap();

        let tap_conflict = m.click(D::QuickMenuOpenerTaps, FormTarget::Option(0));
        m.sync(tap_conflict);
        assert!(m.session.preferences().unwrap().quick_menus.opener_page.as_ref().and_then(|p| p.conflict.as_ref()).is_some());
        let cancel = m.click(D::QuickMenuOpenerBox, FormTarget::Action(0));
        m.sync(cancel);
        assert!(m.session.preferences().unwrap().quick_menus.opener_page.as_ref().unwrap().conflict.is_none());
        let tap_again = m.click(D::QuickMenuOpenerTaps, FormTarget::Option(0));
        m.sync(tap_again);
        let replace = m.click(D::QuickMenuOpenerBox, FormTarget::Action(1));
        m.sync(replace);
        assert!(m.session.preferences().unwrap().quick_menus.opener_page.is_none(), "Replace saves and closes Key page");
        assert!(m.session.preferences().unwrap().quick_menus.detail.as_ref().unwrap().openers.iter().any(|o| o.highlight.is_some()));

        let change = m.click(D::QuickMenuOpeners, FormTarget::Option(0));
        m.sync(change);
        assert!(m.session.preferences().unwrap().quick_menus.opener_page.as_ref().unwrap().title.starts_with("Change"));
        let before_len = m.session.preferences().unwrap().quick_menus.detail.as_ref().unwrap().openers.len();
        let _ = m.session.input(key_input("f6", true)).unwrap();
        m.sync([]);
        let _ = m.session.input(key_input("f6", false)).unwrap();
        assert!(m.session.preferences().unwrap().quick_menus.opener_page.is_none());
        let prefs = m.session.preferences().unwrap();
        let openers = &prefs.quick_menus.detail.as_ref().unwrap().openers;
        assert_eq!(openers.len(), before_len, "Change replaces opener in place");
        assert!(openers.iter().any(|o| matches!(&o.opener, layer_ui::QuickMenuOpener::Key { chord } if chord.key == "f6")));

        let remove_rc = m.click(D::QuickMenuOpeners, FormTarget::Toggle(1));
        m.sync(remove_rc);
        let add_rc = m.click(D::QuickMenuOpeners, FormTarget::Activate);
        m.sync(add_rc);
        let down_actions: Vec<_> = m.host.pointer_event(ContactPhase::Down, PointerButton::Secondary, [700.0, 450.0], vp, m.t + 10).into_ui_actions().collect();
        assert!(!down_actions.is_empty(), "bare right-click captured immediately on Down");
        m.sync(down_actions);
        assert!(m.session.preferences().unwrap().quick_menus.opener_page.is_none(), "right-click saved and closed Key page");
        assert!(m.session.preferences().unwrap().quick_menus.detail.as_ref().unwrap().openers.iter().any(|o| o.opener == layer_ui::QuickMenuOpener::RightClick));

        m.sync([UiAction::CloseSettings]);
        let up_actions: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Secondary, [700.0, 450.0], vp, m.t + 20).into_ui_actions().collect();
        for a in up_actions {
            m.session.dispatch(a).unwrap();
        }
        assert!(m.session.state().customization.quick_menu.is_none(), "releasing captured right-click must not open quick menu");
        let fresh_down = m.session.input(layer_ui::UiInput::Pointer {
            id: 1,
            kind: layer_ui::PointerKind::Mouse,
            phase: ContactPhase::Down,
            button: PointerButton::Secondary,
            position: [400.0, 300.0],
            time_ns: 100_000_000,
        }).unwrap();
        assert!(fresh_down.handled);
        let fresh_up = m.session.input(layer_ui::UiInput::Pointer {
            id: 1,
            kind: layer_ui::PointerKind::Mouse,
            phase: ContactPhase::Up,
            button: PointerButton::Secondary,
            position: [400.0, 300.0],
            time_ns: 120_000_000,
        }).unwrap();
        assert!(fresh_up.handled);
        assert!(m.session.state().customization.quick_menu.is_some(), "next fresh right-click on canvas opens quick menu");

        m.sync([UiAction::OpenSettings { page: SettingsPage::Shortcuts }]);
        let undo_id = m.session.preferences().unwrap().shortcuts.iter()
            .find(|i| !i.bindings.is_empty()).unwrap().id.clone();
        m.sync([preference(PreferenceAction::BeginShortcut { id: undo_id })]);
        let ignored_rc = m.host.pointer_event(ContactPhase::Down, PointerButton::Secondary, [700.0, 450.0], vp, m.t + 30);
        assert!(ignored_rc.into_ui_actions().next().is_none(), "ordinary shortcut capture ignores right-click");

        m.sync([UiAction::OpenSettings { page: SettingsPage::QuickMenus }]);
        m.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);
        let add_pen = m.click(D::QuickMenuOpeners, FormTarget::Activate);
        m.sync(add_pen);
        let pen_add = m.session.input(layer_ui::UiInput::PenButton { button: layer_ui::PenButton::Tertiary, pressed: true, position: None }).unwrap();
        assert!(pen_add.handled);
        m.sync([]);
        assert!(m.session.preferences().unwrap().quick_menus.opener_page.is_none());
        let _ = m.session.input(layer_ui::UiInput::PenButton { button: layer_ui::PenButton::Tertiary, pressed: false, position: None }).unwrap();

        let mut mac = Mounted::open(Platform::Mac, vp, false);
        mac.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);
        let mac_add = mac.click(D::QuickMenuOpeners, FormTarget::Activate);
        mac.sync(mac_add);
        assert!(mac.session.preferences().unwrap().quick_menus.opener_page.as_ref().unwrap().finger_taps.is_empty());
        assert!(mac.hit(D::QuickMenuOpenerTaps, FormTarget::Option(0)).is_none());
    }

    #[test]
    fn quick_menu_restore_essentials_undo_and_picker_dimming() {
        let mut m = Mounted::open(Platform::Gtk, [1400.0, 900.0], false);
        m.sync([quick_menu(QuickMenuAction::CreateMenu { tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Sizes } })]);
        let custom_id = m.session.preferences().unwrap().quick_menus.detail.as_ref().unwrap().id;
        m.sync([preference(PreferenceAction::CloseQuickMenu)]);
        m.sync([quick_menu(QuickMenuAction::RemoveTab { menu: STARTER_QUICK_MENU_ID, panel: layer_ui::Panel::Palettes })]);
        assert!(m.session.preferences().unwrap().quick_menus.can_restore_starter);

        let _ = m.click(D::QuickMenuNew, FormTarget::Toggle(0));
        let restore = m.host.active_menu_popup().unwrap().items[0].action.clone().unwrap();
        assert!(m.host.close_menu_popup().needs_rebuild);
        m.sync([restore]);
        assert!(!m.session.preferences().unwrap().quick_menus.can_restore_starter);
        assert!(m.session.preferences().unwrap().quick_menus.menus.iter().any(|menu| menu.id == custom_id), "other menus kept");
        assert!(m.session.preferences().unwrap().quick_menus.menus[0].highlight.is_some());
        let undo_id = snapshot_of(&mut m.session).host.notice.as_ref().expect("restore notice").id;
        m.sync([UiAction::Notice { id: undo_id, accept: true, action: Some(layer_ui::NoticeActionId::Undo) }]);
        assert!(m.session.preferences().unwrap().quick_menus.can_restore_starter, "Undo reverts Restore Essentials");

        m.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);
        let open_add_tab = m.click(D::QuickMenuTabs, FormTarget::Activate);
        m.sync(open_add_tab);
        let prefs = m.session.preferences().unwrap();
        let picker = prefs.quick_menus.picker.as_ref().unwrap();
        let color_pos = picker.groups.iter().enumerate().find_map(|(gi, g)| {
            g.items.iter().position(|i| i.already_added).map(|ii| (gi, ii))
        }).expect("already-added panel in Add Tab picker");
        assert!(m.hit(D::QuickMenuPickerGroup(color_pos.0 as u8), FormTarget::Option(color_pos.1)).is_none(), "checked panel is unclickable");
        assert!(m.hit(D::QuickMenuPickerGroup(0), FormTarget::Option(0)).is_some(), "New Toolbar remains enabled");
    }

    #[test]
    fn a_lone_tab_card_is_the_same_size_as_one_of_several() {
        for (platform, viewport) in [(Platform::Gtk, [1400.0, 900.0]), (Platform::Android, [390.0, 844.0])] {
            let mut m = Mounted::open(platform, viewport, false);
            m.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);
            let one_of_several = m.tab_card(0).unwrap();
            m.sync([preference(PreferenceAction::CloseQuickMenu)]);
            m.sync([quick_menu(QuickMenuAction::CreateMenu { tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Color } })]);
            m.sync([preference(PreferenceAction::CancelShortcut)]);
            let add = m.hit(D::QuickMenuTabs, FormTarget::Activate).unwrap();
            let lone = shadows(&mut m, 0.2).into_iter().map(|(rect, ..)| rect).find(|rect| rect.y == add.y && rect.x < add.x).expect("lone card beside Add Tab");
            assert_eq!([lone.width, lone.height], [one_of_several.width, one_of_several.height], "{platform:?}");
            assert_eq!([add.width, add.height, add.y], [lone.width, lone.height, lone.y], "{platform:?}");
        }
    }

    fn tab_key(shift: bool) -> ctk::text_edit::KeyPress {
        ctk::text_edit::KeyPress {
            keysym: ctk::text_edit::KEYSYM_TAB,
            utf8: String::new(),
            modifiers: ctk::text_edit::KeyModifiers { shift, ..ctk::text_edit::KeyModifiers::default() },
        }
    }

    fn content_scroll(host: &WorkspaceHost) -> (ctk::ScrollAreaKey, ctk::ScrollBinding) {
        host.latest_layout()
            .scroll_bindings
            .iter()
            .filter(|(_, b)| b.viewport_rect.width > 300.0 && b.max_scroll_y > 0.0)
            .max_by(|a, b| a.1.max_scroll_y.total_cmp(&b.1.max_scroll_y))
            .map(|(&k, &b)| (k, b))
            .expect("dialog content scroll binding")
    }

    fn open_twelve_quick_menus(vp: [f32; 2]) -> Mounted {
        let mut qm = Mounted::open(Platform::Gtk, vp, false);
        for _ in 1..12 {
            qm.session.dispatch(UiAction::QuickMenu {
                action: layer_ui::QuickMenuAction::CreateMenu {
                    tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Layers },
                },
            }).unwrap();
        }
        qm.sync([UiAction::Preferences { action: layer_ui::PreferenceAction::CloseQuickMenu }]);
        qm
    }

    #[test]
    fn preferences_appearance_tab_walks_forward_and_wraps_without_wheel() {
        let vp = [1000.0, 280.0];
        let mut m = Mounted {
            session: test_session_for_viewport(Platform::Gtk, vp.map(|v| v as u32)),
            host: WorkspaceHost::new(),
            t: 0,
            viewport: vp,
            dark: false,
        };
        m.sync([UiAction::OpenSettings { page: SettingsPage::Appearance }]);
        let (scroll_key, binding) = content_scroll(&m.host);
        assert!(binding.max_scroll_y >= binding.viewport_rect.height * 1.5);
        assert_eq!(m.host.scroll_offset(scroll_key), 0.0);

        let mut seen = Vec::new();
        let mut max_seen_scroll = 0.0_f32;
        for _ in 0..80 {
            m.t += 16_000_000;
            let out = m.host.key_event(&tab_key(false), m.t);
            assert!(out.consumed);
            let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
            let node = m.host.focused_a11y_node().expect("focused node");
            max_seen_scroll = max_seen_scroll.max(m.host.scroll_offset(scroll_key));
            if seen.first() == Some(&node) && seen.len() > 5 {
                break;
            }
            seen.push(node);
        }
        let zen_icon_last = OverlayPart::Form(FormPart {
            item: D::Preference(layer_ui::PreferenceId::ZenIcon),
            target: FormTarget::Option(3),
        }).node().unwrap();
        assert!(seen.len() > 10);
        assert!(seen.contains(&zen_icon_last), "Tab must reach last Appearance control (ZenIcon)");
        assert!(max_seen_scroll >= binding.max_scroll_y - 48.0, "max_seen_scroll={max_seen_scroll}, max_scroll_y={}", binding.max_scroll_y);
        assert_eq!(m.host.focused_a11y_node(), seen.first().copied());
    }

    #[test]
    fn preferences_appearance_shift_tab_wraps_back_to_last() {
        let vp = [1000.0, 280.0];
        let mut m = Mounted {
            session: test_session_for_viewport(Platform::Gtk, vp.map(|v| v as u32)),
            host: WorkspaceHost::new(),
            t: 0,
            viewport: vp,
            dark: false,
        };
        m.sync([UiAction::OpenSettings { page: SettingsPage::Appearance }]);
        let (scroll_key, binding) = content_scroll(&m.host);

        let mut seen = Vec::new();
        for _ in 0..80 {
            m.t += 16_000_000;
            let _ = m.host.key_event(&tab_key(false), m.t);
            let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
            let node = m.host.focused_a11y_node().expect("focused node");
            if seen.first() == Some(&node) && seen.len() > 5 {
                break;
            }
            seen.push(node);
        }
        let last_node = *seen.last().unwrap();
        let zen_icon_last = OverlayPart::Form(FormPart {
            item: D::Preference(layer_ui::PreferenceId::ZenIcon),
            target: FormTarget::Option(3),
        }).node().unwrap();
        m.t += 16_000_000;
        let _ = m.host.key_event(&tab_key(true), m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        assert_eq!(m.host.focused_a11y_node(), Some(last_node));
        for _ in 0..8 {
            if m.host.focused_a11y_node() == Some(zen_icon_last) {
                break;
            }
            m.t += 16_000_000;
            let _ = m.host.key_event(&tab_key(true), m.t);
            let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        }
        assert_eq!(m.host.focused_a11y_node(), Some(zen_icon_last));
        assert!(m.host.scroll_offset(scroll_key) >= binding.max_scroll_y - 48.0);
    }

    #[test]
    fn preferences_quick_menus_list_taller_than_pane_walks_all_rows_with_tab() {
        let vp = [1000.0, 420.0];
        let mut qm = open_twelve_quick_menus(vp);
        let (scroll_key, binding) = content_scroll(&qm.host);
        assert!(binding.max_scroll_y >= binding.viewport_rect.height * 1.5);
        let last_menu = OverlayPart::Form(FormPart { item: D::QuickMenuList, target: FormTarget::Option(11) }).node().unwrap();
        let new_menu = OverlayPart::Form(FormPart { item: D::QuickMenuNew, target: FormTarget::Activate }).node().unwrap();

        let mut seen = Vec::new();
        for _ in 0..40 {
            qm.t += 16_000_000;
            let _ = qm.host.key_event(&tab_key(false), qm.t);
            let _ = qm.host.build_scene(vp, 1.0, Some(false), qm.t);
            let node = qm.host.focused_a11y_node().expect("focused node");
            if seen.first() == Some(&node) && seen.len() > 12 {
                break;
            }
            seen.push(node);
        }
        assert!(seen.contains(&last_menu));
        assert!(seen.contains(&new_menu));
        assert!(qm.host.scroll_offset(scroll_key) < binding.max_scroll_y);
    }

    #[test]
    fn preferences_quick_menus_first_tab_after_wheel_scroll() {
        let vp = [1000.0, 420.0];
        let mut qm = open_twelve_quick_menus(vp);
        let (scroll_key, binding) = content_scroll(&qm.host);
        let center = [binding.viewport_rect.x + binding.viewport_rect.width * 0.5, binding.viewport_rect.y + binding.viewport_rect.height * 0.5];
        qm.t += 16_000_000;
        let scrolled = qm.host.scroll_event(center, [0.0, binding.viewport_rect.height * 1.5], qm.t);
        assert!(scrolled.consumed);
        let _ = qm.host.build_scene(vp, 1.0, Some(false), qm.t);
        assert!(qm.host.scroll_offset(scroll_key) > binding.viewport_rect.height * 0.8);

        qm.t += 16_000_000;
        let out = qm.host.key_event(&tab_key(true), qm.t);
        assert!(out.consumed);
        let _ = qm.host.build_scene(vp, 1.0, Some(false), qm.t);
        let new_menu = OverlayPart::Form(FormPart { item: D::QuickMenuNew, target: FormTarget::Activate }).node().unwrap();
        let last_menu = OverlayPart::Form(FormPart { item: D::QuickMenuList, target: FormTarget::Option(11) }).node().unwrap();
        assert!(qm.host.focused_a11y_node().is_some());
        let mut hit_bottom = false;
        for _ in 0..4 {
            if qm.host.focused_a11y_node() == Some(last_menu) || qm.host.focused_a11y_node() == Some(new_menu) {
                hit_bottom = true;
                break;
            }
            qm.t += 16_000_000;
            let _ = qm.host.key_event(&tab_key(true), qm.t);
            let _ = qm.host.build_scene(vp, 1.0, Some(false), qm.t);
        }
        assert!(hit_bottom);
        assert!(qm.host.scroll_offset(scroll_key) > binding.max_scroll_y - 40.0);
    }

    #[test]
    fn preferences_quick_menus_screen_reader_sees_all_rows_at_scroll_zero() {
        let vp = [1000.0, 420.0];
        let mut qm = open_twelve_quick_menus(vp);
        qm.host.set_accessibility_active(true);
        qm.t += 16_000_000;
        let _ = qm.host.build_scene(vp, 1.0, Some(false), qm.t);
        let (scroll_key, _) = content_scroll(&qm.host);
        assert_eq!(qm.host.scroll_offset(scroll_key), 0.0);
        let tree = qm.host.build_accessibility_tree();
        for i in 0..12 {
            let node = OverlayPart::Form(FormPart { item: D::QuickMenuList, target: FormTarget::Option(i) }).node().unwrap();
            assert!(tree.nodes.iter().any(|(id, _)| *id == node), "missing a11y node for menu {i}");
        }
        let new_menu = OverlayPart::Form(FormPart { item: D::QuickMenuNew, target: FormTarget::Activate }).node().unwrap();
        assert!(tree.nodes.iter().any(|(id, _)| *id == new_menu));

        let twelfth_id = snapshot_of(&mut qm.session).preferences.as_ref().as_ref().unwrap().quick_menus.menus[11].id;
        let twelfth_node = OverlayPart::Form(FormPart { item: D::QuickMenuList, target: FormTarget::Option(11) }).node().unwrap();
        qm.t += 16_000_000;
        let clicked = qm.host.apply_accessibility_action(
            accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: twelfth_node,
                data: None,
            },
            qm.t,
        );
        assert!(clicked.consumed, "screen reader Click on offscreen 12th menu must be handled");
        let actions: Vec<_> = clicked.into_ui_actions().collect();
        assert!(!actions.is_empty());
        qm.sync(actions);
        let detail = snapshot_of(&mut qm.session).preferences.as_ref().as_ref().unwrap().quick_menus.detail.as_ref().map(|d| d.id);
        assert_eq!(detail, Some(twelfth_id), "offscreen 12th menu page must open");
    }

    #[test]
    fn preferences_disabled_form_control_in_view_ignores_screen_reader_click() {
        let vp = [1000.0, 900.0];
        let mut m = Mounted {
            session: test_session_for_viewport(Platform::Gtk, vp.map(|v| v as u32)),
            host: WorkspaceHost::new(),
            t: 0,
            viewport: vp,
            dark: false,
        };
        m.host.set_accessibility_active(true);
        m.sync([UiAction::OpenSettings { page: SettingsPage::Input }]);
        let node = OverlayPart::Form(FormPart {
            item: D::Preference(layer_ui::PreferenceId::PlatformPrediction),
            target: FormTarget::Activate,
        })
        .node()
        .unwrap();
        let tree = m.host.build_accessibility_tree();
        let (_, a11y_node) = tree.nodes.iter().find(|(id, _)| *id == node).expect("disabled control in a11y tree");
        assert!(a11y_node.is_disabled());
        assert!(!a11y_node.supports_action(accesskit::Action::Click));
        assert!(!a11y_node.is_hidden());
        let bounds = a11y_node.bounds().expect("visible control bounds");
        assert!(bounds.y1 <= f64::from(vp[1]));

        m.t += 16_000_000;
        let clicked = m.host.apply_accessibility_action(
            accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: node,
                data: None,
            },
            m.t,
        );
        assert!(!clicked.consumed, "disabled in-view form control must ignore Click");
        assert!(clicked.into_ui_actions().next().is_none());
    }

    #[test]
    fn preferences_disabled_form_control_scrolled_out_of_view_ignores_screen_reader_click() {
        let vp = [1000.0, 240.0];
        let mut m = Mounted {
            session: test_session_for_viewport(Platform::Gtk, vp.map(|v| v as u32)),
            host: WorkspaceHost::new(),
            t: 0,
            viewport: vp,
            dark: false,
        };
        m.host.set_accessibility_active(true);
        m.sync([UiAction::OpenSettings { page: SettingsPage::Input }]);
        let (scroll_key, _) = content_scroll(&m.host);
        assert_eq!(m.host.scroll_offset(scroll_key), 0.0);
        let node = OverlayPart::Form(FormPart {
            item: D::Preference(layer_ui::PreferenceId::PlatformPrediction),
            target: FormTarget::Activate,
        })
        .node()
        .unwrap();
        let tree = m.host.build_accessibility_tree();
        let (_, a11y_node) = tree.nodes.iter().find(|(id, _)| *id == node).expect("offscreen disabled control in a11y tree");
        assert!(a11y_node.is_disabled());
        assert!(!a11y_node.supports_action(accesskit::Action::Click));
        assert!(a11y_node.bounds().is_none());

        m.t += 16_000_000;
        let clicked = m.host.apply_accessibility_action(
            accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: node,
                data: None,
            },
            m.t,
        );
        assert!(!clicked.consumed, "disabled offscreen form control must ignore Click");
        assert!(clicked.into_ui_actions().next().is_none());
    }

    #[test]
    fn quick_menu_tab_quick_second_drop_before_ack_keeps_both_moves() {
        let vp = [1200.0, 900.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        m.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);
        let initial: Vec<_> = m.session.preferences().unwrap().quick_menus.detail.unwrap().tabs.iter().map(|t| t.key).collect();
        assert_eq!(initial.len(), 5);
        let [a, b, c, d, e] = [initial[0], initial[1], initial[2], initial[3], initial[4]];

        let r0 = m.hit(D::QuickMenuTabs, FormTarget::Card(tab_card_id(STARTER_QUICK_MENU_ID, a))).unwrap();
        let r2 = m.hit(D::QuickMenuTabs, FormTarget::Card(tab_card_id(STARTER_QUICK_MENU_ID, c))).unwrap();
        let p0 = [r0.x + r0.width * 0.5, r0.y + r0.height * 0.4];
        let p2 = [r2.x + r2.width * 0.5, r2.y + r2.height * 0.4];
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, p0, vp, m.t);
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, p2, vp, m.t);
        m.t += 16_000_000;
        let first_actions: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, p2, vp, m.t).into_ui_actions().collect();
        assert_eq!(
            first_actions,
            [quick_menu(QuickMenuAction::ReorderTabs { menu: STARTER_QUICK_MENU_ID, order: vec![b, c, a, d, e] })]
        );

        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        m.t += 400_000_000;
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        let c_rect = m.hit(D::QuickMenuTabs, FormTarget::Card(tab_card_id(STARTER_QUICK_MENU_ID, c))).unwrap();
        let b_rect = m.hit(D::QuickMenuTabs, FormTarget::Card(tab_card_id(STARTER_QUICK_MENU_ID, b))).unwrap();
        let pc = [c_rect.x + c_rect.width * 0.5, c_rect.y + c_rect.height * 0.4];
        let pb = [b_rect.x + b_rect.width * 0.5, b_rect.y + b_rect.height * 0.4];
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, pc, vp, m.t);
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, pb, vp, m.t);
        m.t += 16_000_000;
        let second_actions: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, pb, vp, m.t).into_ui_actions().collect();
        assert_eq!(
            second_actions,
            [quick_menu(QuickMenuAction::ReorderTabs { menu: STARTER_QUICK_MENU_ID, order: vec![c, b, a, d, e] })]
        );

        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        m.t += 400_000_000;
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        let a_rect = m.hit(D::QuickMenuTabs, FormTarget::Card(tab_card_id(STARTER_QUICK_MENU_ID, a))).unwrap();
        let slot0_rect = m.hit(D::QuickMenuTabs, FormTarget::Card(tab_card_id(STARTER_QUICK_MENU_ID, c))).unwrap();
        let pa = [a_rect.x + a_rect.width * 0.5, a_rect.y + a_rect.height * 0.4];
        let pslot0 = [slot0_rect.x + slot0_rect.width * 0.5, slot0_rect.y + slot0_rect.height * 0.4];
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, pa, vp, m.t);
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, pslot0, vp, m.t);
        m.t += 16_000_000;
        let third_actions: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, pslot0, vp, m.t).into_ui_actions().collect();
        assert_eq!(
            third_actions,
            [quick_menu(QuickMenuAction::ReorderTabs { menu: STARTER_QUICK_MENU_ID, order: vec![a, c, b, d, e] })]
        );
    }

    #[test]
    fn quick_menu_tab_drag_ends_cleanly_when_other_tab_disappears_or_grid_unmounts() {
        let vp = [1200.0, 900.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        m.sync([
            quick_menu(QuickMenuAction::CreateMenu { tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Sizes } }),
            preference(PreferenceAction::CancelShortcut),
        ]);
        let menu_id = m.session.preferences().unwrap().quick_menus.detail.unwrap().id;
        m.sync([
            quick_menu(QuickMenuAction::AddTab { menu: menu_id, tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Brushes } }),
        ]);
        let r0 = m.tab_card(0).unwrap();
        let r1 = m.tab_card(1).unwrap();
        let p0 = [r0.x + r0.width * 0.5, r0.y + r0.height * 0.4];
        let p1 = [r1.x + r1.width * 0.5, r1.y + r1.height * 0.4];
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, p0, vp, m.t);
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, p1, vp, m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        assert!(m.host.has_pointer_capture());

        m.session.dispatch(quick_menu(QuickMenuAction::RemoveTab { menu: menu_id, panel: layer_ui::Panel::Brushes })).unwrap();
        m.t += 16_000_000;
        m.host.update_snapshot(Arc::new(snapshot_of(&mut m.session)), m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);

        m.t += 16_000_000;
        let up_actions: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, p1, vp, m.t).into_ui_actions().collect();
        assert!(up_actions.is_empty());
        assert!(!m.host.has_pointer_capture(), "releasing after peer tab disappears must release capture");
        m.t += 400_000_000;
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        assert!(!m.host.has_active_drag(), "card must not stay lifted after peer disappears");
    }

    #[test]
    fn quick_menu_tab_drop_over_header_cancels_without_reordering_hidden_tab() {
        let vp = [1200.0, 420.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        for panel in [layer_ui::Panel::Sizes, layer_ui::Panel::Brushes, layer_ui::Panel::Navigator, layer_ui::Panel::Histogram] {
            m.session.dispatch(quick_menu(QuickMenuAction::AddTab {
                menu: STARTER_QUICK_MENU_ID,
                tab: layer_ui::QuickMenuNewTab::Panel { panel },
            })).unwrap();
        }
        m.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);
        let (scroll_key, binding) = content_scroll(&m.host);
        let center = [binding.viewport_rect.x + binding.viewport_rect.width * 0.5, binding.viewport_rect.y + binding.viewport_rect.height * 0.5];
        m.t += 16_000_000;
        let _ = m.host.scroll_event(center, [0.0, 260.0], m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        assert!(m.host.scroll_offset(scroll_key) > 150.0);

        let visible_card = (3..7).find_map(|i| {
            let r = m.tab_card(i)?;
            (r.y >= binding.viewport_rect.y && r.y + 40.0 < binding.viewport_rect.max_y()).then_some(r)
        }).expect("visible scrolled tab card");
        let start = [visible_card.x + visible_card.width * 0.5, visible_card.y + 30.0];
        let over_header = [start[0], (binding.viewport_rect.y - 24.0).max(4.0)];
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, m.t);
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, over_header, vp, m.t);
        m.t += 16_000_000;
        let actions: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, over_header, vp, m.t).into_ui_actions().collect();
        assert!(actions.is_empty(), "dropping over the header must cancel without reordering hidden tabs: {actions:?}");
    }

    #[test]
    fn quick_menu_screen_reader_and_keyboard_focus_rings() {
        let vp = [1200.0, 900.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        m.host.set_accessibility_active(true);
        m.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);

        let tree = m.host.build_accessibility_tree();
        let node_of = |item: D, target: FormTarget| -> accesskit::Node {
            let id = OverlayPart::Form(FormPart { item, target }).node().unwrap();
            tree.nodes.iter().find(|(n, _)| *n == id).map(|(_, node)| node.clone())
                .unwrap_or_else(|| panic!("missing a11y node for {item:?} {target:?}"))
        };
        assert!(!node_of(D::QuickMenuOpeners, FormTarget::Option(0)).label().unwrap_or("").is_empty());
        assert!(!node_of(D::QuickMenuOpeners, FormTarget::Toggle(0)).label().unwrap_or("").is_empty());
        assert!(!node_of(D::QuickMenuOpeners, FormTarget::Activate).label().unwrap_or("").is_empty());
        let grip0_target = FormTarget::CardGrip(m.tab_id(0));
        assert!(!node_of(D::QuickMenuTabs, grip0_target).label().unwrap_or("").is_empty());
        assert!(!node_of(D::QuickMenuTabs, FormTarget::Action(0)).label().unwrap_or("").is_empty());
        assert!(!node_of(D::QuickMenuTabs, FormTarget::Toggle(0)).label().unwrap_or("").is_empty());
        assert!(!node_of(D::QuickMenuTabs, FormTarget::Activate).label().unwrap_or("").is_empty());
        assert!(!node_of(D::QuickMenuDelete, FormTarget::Option(0)).label().unwrap_or("").is_empty());

        let targets = [
            OverlayPart::Form(FormPart { item: D::QuickMenuOpeners, target: FormTarget::Option(0) }).node().unwrap(),
            OverlayPart::Form(FormPart { item: D::QuickMenuOpeners, target: FormTarget::Toggle(0) }).node().unwrap(),
            OverlayPart::Form(FormPart { item: D::QuickMenuTabs, target: grip0_target }).node().unwrap(),
            OverlayPart::Form(FormPart { item: D::QuickMenuTabs, target: FormTarget::Action(0) }).node().unwrap(),
            OverlayPart::Form(FormPart { item: D::QuickMenuDelete, target: FormTarget::Option(0) }).node().unwrap(),
        ];
        for target_node in targets {
            m.host.set_focused_a11y_node_keyboard(Some(target_node));
            m.t += 16_000_000;
            let frame = m.host.build_scene(vp, 1.0, Some(false), m.t);
            let has_focus_ring = frame.scene.display_list.commands.iter().any(|cmd| {
                matches!(cmd, ctk_scene::DrawCmd::StrokeQuad { width, .. } if (*width - 2.0).abs() < 0.2)
            });
            assert!(has_focus_ring, "focused node {target_node:?} must draw a visible focus ring");
        }

        m.sync([preference(PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None })]);
        let listen_tree = m.host.build_accessibility_tree();
        let label_id = OverlayPart::Form(FormPart { item: D::QuickMenuOpenerBox, target: FormTarget::Label }).node().unwrap();
        let prompt_node = listen_tree.nodes.iter().find(|(n, _)| *n == label_id).map(|(_, n)| n).expect("listen prompt a11y node");
        assert!(prompt_node.label().is_some_and(|l| !l.is_empty()));

        let _ = m.session.input(key_input("y", true)).unwrap();
        let _ = m.session.input(key_input("y", false)).unwrap();
        m.sync([]);
        let dup_tree = m.host.build_accessibility_tree();
        let dup_node = dup_tree.nodes.iter().find(|(n, _)| *n == label_id).map(|(_, n)| n).expect("already-opens a11y node");
        assert!(dup_node.label().is_some_and(|l| l.contains("already opens")));

        let tap_click = m.click(D::QuickMenuOpenerTaps, FormTarget::Option(0));
        m.sync(tap_click);
        let conflict_tree = m.host.build_accessibility_tree();
        let conflict_node = conflict_tree.nodes.iter().find(|(n, _)| *n == label_id).map(|(_, n)| n).expect("conflict a11y node");
        assert!(conflict_node.label().is_some_and(|l| l.contains("Now")));
        assert!(conflict_node.description().is_some_and(|d| !d.is_empty()));
        let cancel_id = OverlayPart::Form(FormPart { item: D::QuickMenuOpenerBox, target: FormTarget::Action(0) }).node().unwrap();
        let replace_id = OverlayPart::Form(FormPart { item: D::QuickMenuOpenerBox, target: FormTarget::Action(1) }).node().unwrap();
        assert!(conflict_tree.nodes.iter().any(|(n, node)| *n == cancel_id && node.label().is_some_and(|l| !l.is_empty())));
        assert!(conflict_tree.nodes.iter().any(|(n, node)| *n == replace_id && node.label().is_some_and(|l| !l.is_empty())));
        m.host.set_focused_a11y_node_keyboard(Some(cancel_id));
        m.t += 16_000_000;
        let cancel_frame = m.host.build_scene(vp, 1.0, Some(false), m.t);
        assert!(cancel_frame.scene.display_list.commands.iter().any(|cmd| {
            matches!(cmd, ctk_scene::DrawCmd::StrokeQuad { width, .. } if (*width - 2.0).abs() < 0.2)
        }));
    }

    #[test]
    fn quick_menu_highlight_fires_again_after_reopening_preferences() {
        let vp = [1200.0, 900.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        let accent = layer_ui_kit::CapyTheme::light_default().palette.accent.0;
        let has_highlight_tint = |cmds: &[ctk_scene::DrawCmd]| {
            cmds.iter().any(|cmd| {
                matches!(cmd, ctk_scene::DrawCmd::QuadSdf { fill, shape: ctk_scene::ShapeKind::Squircle, .. }
                    if (fill[0] - accent[0]).abs() < 0.05
                        && (fill[1] - accent[1]).abs() < 0.05
                        && (fill[2] - accent[2]).abs() < 0.05
                        && fill[3] > 0.08 && fill[3] <= 0.17)
            })
        };

        m.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);
        m.sync([preference(PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None })]);
        let _ = m.session.input(key_input("f6", true)).unwrap();
        let _ = m.session.input(key_input("f6", false)).unwrap();
        m.t += 16_000_000;
        m.host.update_snapshot(Arc::new(snapshot_of(&mut m.session)), m.t);
        let first_frame = m.host.build_scene(vp, 1.0, Some(false), m.t);
        assert!(has_highlight_tint(&first_frame.scene.display_list.commands), "first highlight must paint");

        m.sync([UiAction::CloseSettings]);
        m.sync([UiAction::OpenSettings { page: SettingsPage::QuickMenus }]);
        m.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);
        m.sync([preference(PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None })]);
        let _ = m.session.input(key_input("f7", true)).unwrap();
        let _ = m.session.input(key_input("f7", false)).unwrap();
        m.t += 16_000_000;
        m.host.update_snapshot(Arc::new(snapshot_of(&mut m.session)), m.t);
        let second_frame = m.host.build_scene(vp, 1.0, Some(false), m.t);
        assert!(has_highlight_tint(&second_frame.scene.display_list.commands), "highlight must fire again after Preferences is reopened");
    }

    #[test]
    fn quick_menu_dimmed_picture_cards_fade_under_one_veil() {
        use ctk_scene::DrawCmd;
        let vp = [1200.0, 900.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        m.sync([
            preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID }),
            preference(PreferenceAction::OpenQuickMenuPicker { menu: Some(STARTER_QUICK_MENU_ID) }),
        ]);
        let built = m.host.build_scene(vp, 1.0, Some(false), m.t + 1);
        let commands = &built.scene.display_list.commands;
        let bounds = |c: &DrawCmd| c.world_bounds(&built.scene.transforms);
        let theme = layer_ui_kit::CapyTheme::light_default();
        let veil = theme.with_opaque_panels().palette.panel_opaque.with_alpha(1.0 - theme.metrics.form.disabled_opacity).0;
        let veiled_strokes = commands.iter().enumerate().filter(|(at, c)| matches!(c, DrawCmd::Polyline { .. })
            && commands[*at..].iter().any(|over| matches!(over, DrawCmd::QuadSdf { fill, .. } if *fill == veil)
                && [[bounds(c).x, bounds(c).y], [bounds(c).max_x(), bounds(c).max_y()]].into_iter().all(|p| bounds(over).contains(p)))).count();
        assert_eq!(veiled_strokes, 2, "both brush strokes of the added Tool Set card");
    }

    #[test]
    fn quick_menu_card_labels_are_shown_whole_in_every_language() {
        let mut cut = Vec::new();
        for viewport in [[390.0, 3000.0], [1280.0, 3000.0]] {
            for &language in layer_ui::localization::SHIPPED_LANGUAGES {
                let mut m = Mounted::open(Platform::Ios, viewport, false);
                m.session.set_localization(layer_ui::Localizer::shared(language));
                let settings = layer_ui::PencilSettings { double_tap: layer_ui::PencilPreferredAction::SwitchEraser, squeeze: layer_ui::PencilPreferredAction::Ignore };
                m.session.input(layer_ui::UiInput::PencilSettings { settings }).unwrap();
                let menu = STARTER_QUICK_MENU_ID;
                m.sync([preference(PreferenceAction::EditQuickMenu { menu }), preference(PreferenceAction::BeginQuickMenuOpener { menu, replace: None })]);
                let page = m.session.preferences().unwrap().quick_menus.opener_page.unwrap();
                let choices: Vec<_> = page.finger_taps.into_iter().chain(page.pencil_gestures).collect();
                let mut labels: std::collections::BTreeSet<String> = choices.iter().flat_map(|choice| [choice.label.clone(), choice.detail.clone()]).collect();
                assert!(choices.iter().any(|choice| matches!(&choice.opener, layer_ui::QuickMenuOpener::Gesture { trigger } if trigger == layer_ui::PENCIL_SQUEEZE_TRIGGER)));
                let mut shown = std::collections::BTreeSet::new();
                for added in [false, true] {
                    if added {
                        m.sync(choices.iter().map(|choice| quick_menu(QuickMenuAction::AddOpener { menu, opener: choice.opener.clone(), replace: true })));
                        m.sync([preference(PreferenceAction::EditQuickMenu { menu })]);
                        let page = m.session.preferences().unwrap().quick_menus;
                        labels.extend([page.copy.add_opener, page.copy.add_tab, page.copy.edit_tools]);
                        let detail = page.detail.unwrap();
                        labels.extend(detail.openers.into_iter().flat_map(|opener| [opener.label, opener.detail]).chain(detail.tabs.into_iter().map(|tab| tab.title)));
                    }
                    let built = m.host.build_scene(viewport, 1.0, Some(false), m.t + 1);
                    for (run, rect) in built.scene.text_runs_in_view().filter(|(run, _)| labels.contains(run.text.as_ref())) {
                        shown.insert(run.text.to_string());
                        let style = ctk::TypeStyle { size: run.font_size, line_height: run.font_size * run.line_height.unwrap(), weight: run.font_weight };
                        let size = ctk::with_shared_measurer(|measurer| measurer.measure(ctk_scene::TextMeasureRequest::new(&run.text, style.into()).with_max_width(Some(rect.width))));
                        if size.height > rect.height + 0.5 || size.width > rect.width + 0.5 {
                            cut.push(format!("{language:?} {viewport:?} {:?} needs {:?} in {:?}", run.text, [size.width, size.height], [rect.width, rect.height]));
                        }
                    }
                }
                assert!(choices.iter().all(|choice| shown.contains(&choice.label)), "{language:?}: every gesture's card is painted");
            }
        }
        assert!(cut.is_empty(), "cut card labels:\n{}", cut.join("\n"));
    }

    #[test]
    fn quick_menu_already_assigned_finger_tap_is_disabled_and_dimmed() {
        let vp = [1200.0, 900.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        m.host.set_accessibility_active(true);
        m.sync([
            preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID }),
            preference(PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None }),
        ]);
        let pick = m.click(D::QuickMenuOpenerTaps, FormTarget::Option(0));
        m.sync(pick);
        let confirm = m.click(D::QuickMenuOpenerBox, FormTarget::Action(1));
        m.sync(confirm);

        m.sync([preference(PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None })]);
        assert!(m.hit(D::QuickMenuOpenerTaps, FormTarget::Option(0)).is_none(), "assigned finger tap must not be clickable");
        assert!(m.hit(D::QuickMenuOpenerTaps, FormTarget::Option(1)).is_some(), "unassigned finger tap remains clickable");
        let tree = m.host.build_accessibility_tree();
        let tap0 = OverlayPart::Form(FormPart { item: D::QuickMenuOpenerTaps, target: FormTarget::Option(0) }).node().unwrap();
        let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tap0).expect("disabled tap in a11y tree");
        assert!(node.is_disabled(), "assigned finger tap must be disabled in a11y tree");
        assert!(!node.supports_action(accesskit::Action::Click));
    }

    #[test]
    fn quick_menu_tab_drop_after_another_tab_disappears_reorders_remaining_tabs() {
        let vp = [1200.0, 900.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        m.sync([
            quick_menu(QuickMenuAction::CreateMenu { tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Sizes } }),
            preference(PreferenceAction::CancelShortcut),
        ]);
        let menu_id = m.session.preferences().unwrap().quick_menus.detail.unwrap().id;
        m.sync([
            quick_menu(QuickMenuAction::AddTab { menu: menu_id, tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Brushes } }),
            quick_menu(QuickMenuAction::AddTab { menu: menu_id, tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Color } }),
        ]);
        let a_rect = m.tab_card(0).unwrap();
        let b_rect = m.tab_card(1).unwrap();
        let pa = [a_rect.x + a_rect.width * 0.5, a_rect.y + a_rect.height * 0.4];
        let pb = [b_rect.x + b_rect.width * 0.5, b_rect.y + b_rect.height * 0.4];

        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, pa, vp, m.t);
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, [pa[0] + 18.0, pa[1]], vp, m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);

        m.session.dispatch(quick_menu(QuickMenuAction::RemoveTab { menu: menu_id, panel: layer_ui::Panel::Brushes })).unwrap();
        m.t += 16_000_000;
        m.host.update_snapshot(Arc::new(snapshot_of(&mut m.session)), m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);

        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, pb, vp, m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        m.t += 16_000_000;
        let dropped: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, pb, vp, m.t).into_ui_actions().collect();
        assert_eq!(
            dropped,
            [quick_menu(QuickMenuAction::ReorderTabs {
                menu: menu_id,
                order: vec![
                    QuickMenuTabKey::Panel { panel: layer_ui::Panel::Color },
                    QuickMenuTabKey::Panel { panel: layer_ui::Panel::Sizes },
                ],
            })]
        );
        m.sync(dropped);
        m.sync([
            preference(PreferenceAction::CloseQuickMenu),
            preference(PreferenceAction::EditQuickMenu { menu: menu_id }),
        ]);
        let keys: Vec<_> = m.session.preferences().unwrap().quick_menus.detail.unwrap().tabs.iter().map(|t| t.key).collect();
        assert_eq!(
            keys,
            vec![
                QuickMenuTabKey::Panel { panel: layer_ui::Panel::Color },
                QuickMenuTabKey::Panel { panel: layer_ui::Panel::Sizes },
            ]
        );
    }

    #[test]
    fn quick_menu_second_pickup_hold_lifts_same_card_after_confirmation_repaints() {
        let vp = [1200.0, 900.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        m.sync([
            quick_menu(QuickMenuAction::CreateMenu { tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Sizes } }),
            preference(PreferenceAction::CancelShortcut),
        ]);
        let menu_id = m.session.preferences().unwrap().quick_menus.detail.unwrap().id;
        m.sync([
            quick_menu(QuickMenuAction::AddTab { menu: menu_id, tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Brushes } }),
            quick_menu(QuickMenuAction::AddTab { menu: menu_id, tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Color } }),
        ]);
        let a = QuickMenuTabKey::Panel { panel: layer_ui::Panel::Sizes };
        let b = QuickMenuTabKey::Panel { panel: layer_ui::Panel::Brushes };
        let c = QuickMenuTabKey::Panel { panel: layer_ui::Panel::Color };

        let slot0 = m.tab_card(0).unwrap();
        let slot1 = m.tab_card(1).unwrap();
        let slot2 = m.tab_card(2).unwrap();
        let p0 = [slot0.x + slot0.width * 0.5, slot0.y + slot0.height * 0.4];
        let p1 = [slot1.x + slot1.width * 0.5, slot1.y + slot1.height * 0.4];
        let p2 = [slot2.x + slot2.width * 0.5, slot2.y + slot2.height * 0.4];

        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, p0, vp, m.t);
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, p2, vp, m.t);
        m.t += 16_000_000;
        let first_drop: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, p2, vp, m.t).into_ui_actions().collect();
        assert_eq!(first_drop, [quick_menu(QuickMenuAction::ReorderTabs { menu: menu_id, order: vec![b, c, a] })]);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        m.t += 400_000_000;
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);

        let a_now = m.hit(D::QuickMenuTabs, FormTarget::Card(tab_card_id(menu_id, a))).unwrap();
        let pa_now = [a_now.x + a_now.width * 0.5, a_now.y + a_now.height * 0.4];
        m.t += 16_000_000;
        let _ = m.host.touch_event(1, ContactPhase::Down, pa_now, vp, m.t);
        let _ = m.host.next_timer_ns().expect("hold timer armed");
        m.t += 600_000_000;
        let _ = m.host.tick_timers(m.t);

        for action in first_drop {
            m.session.dispatch(action).unwrap();
        }
        m.t += 16_000_000;
        m.host.update_snapshot(Arc::new(snapshot_of(&mut m.session)), m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);

        m.t += 16_000_000;
        let _ = m.host.touch_event(1, ContactPhase::Move, p1, vp, m.t);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t);
        m.t += 16_000_000;
        let second_drop: Vec<_> = m.host.touch_event(1, ContactPhase::Up, p1, vp, m.t).into_ui_actions().collect();
        assert_eq!(second_drop, [quick_menu(QuickMenuAction::ReorderTabs { menu: menu_id, order: vec![b, a, c] })]);
    }

    #[test]
    fn quick_menu_right_click_in_focused_search_field_records_while_listening_and_opens_menu_otherwise() {
        let vp = [1200.0, 900.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        m.sync([
            quick_menu(QuickMenuAction::CreateMenu { tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Sizes } }),
            preference(PreferenceAction::ToggleSearch { open: true }),
        ]);
        let field = m.hit(D::Search, FormTarget::Field).expect("sidebar search field");
        let pt = [field.x + field.width * 0.5, field.y + field.height * 0.5];
        m.t += 16_000_000;
        let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, pt, vp, m.t);
        let _ = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, pt, vp, m.t + 1);
        let _ = m.host.build_scene(vp, 1.0, Some(false), m.t + 2);

        m.t += 16_000_000;
        let sec = ctk::SecondaryClickEvent {
            source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Secondary },
            pos: pt,
            modifiers: ctk::KeyModifiers::default(),
            now_ns: m.t,
        };
        let while_listening = m.host.secondary_click_for_scene(sec, 0, None);
        assert!(m.host.active_menu_popup().is_none(), "no text context menu while listening");
        let actions: Vec<_> = while_listening.into_ui_actions().collect();
        assert_eq!(
            actions,
            [preference(PreferenceAction::RecordShortcut {
                chord: layer_ui::KeyChord::new(layer_ui::RIGHT_MOUSE_BUTTON, layer_ui::Modifiers::default()),
            })]
        );

        m.sync([preference(PreferenceAction::CancelShortcut)]);
        m.t += 16_000_000;
        let sec2 = ctk::SecondaryClickEvent { now_ns: m.t, ..sec };
        let _ = m.host.secondary_click_for_scene(sec2, 0, None);
        assert!(m.host.active_menu_popup().is_some(), "text context menu opens when not listening");
    }

    #[test]
    fn quick_menu_escape_closes_conflict_while_right_button_held_and_later_release_does_nothing() {
        let vp = [1200.0, 900.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        m.sync([
            quick_menu(QuickMenuAction::CreateMenu { tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Sizes } }),
        ]);
        let box_rect = m.hit(D::QuickMenuOpenerTaps, FormTarget::Option(0)).expect("opener page");
        let pt = [box_rect.x + 20.0, box_rect.y - 60.0];

        m.t += 16_000_000;
        let down: Vec<_> = m.host.pointer_event(ContactPhase::Down, PointerButton::Secondary, pt, vp, m.t).into_ui_actions().collect();
        assert!(!down.is_empty());
        m.sync(down);
        assert!(m.session.preferences().unwrap().quick_menus.opener_page.unwrap().conflict.is_some());
        assert!(m.host.has_pointer_capture());

        m.t += 16_000_000;
        let esc = m.host.key_event(&escape_key(), m.t);
        assert!(!esc.consumed, "Escape must reach the listening session instead of cancelling the held right button");
        assert!(m.host.has_pointer_capture(), "ctk keeps the secondary press until release");
        let _ = m.session.input(key_input("escape", true)).unwrap();
        let _ = m.session.input(key_input("escape", false)).unwrap();
        m.sync([]);
        assert!(m.session.preferences().unwrap().quick_menus.opener_page.is_none(), "conflict page closed on Escape");

        m.t += 16_000_000;
        let up: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Secondary, pt, vp, m.t).into_ui_actions().collect();
        assert!(!m.host.has_pointer_capture(), "secondary release clears capture");
        m.sync(up);
        assert!(m.session.preferences().unwrap().quick_menus.opener_page.is_none());
        assert!(m.session.state().customization.quick_menu.is_none(), "late release does not open a quick menu");
    }

    #[test]
    fn quick_menu_replace_button_carries_displayed_shortcut_and_owner() {
        let vp = [1200.0, 900.0];
        let mut m = Mounted::open(Platform::Gtk, vp, false);
        m.sync([
            preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID }),
            preference(PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None }),
        ]);
        let pick = m.click(D::QuickMenuOpenerTaps, FormTarget::Option(0));
        m.sync(pick);
        let confirm = m.click(D::QuickMenuOpenerBox, FormTarget::Action(1));
        assert_eq!(
            confirm,
            vec![preference(PreferenceAction::ConfirmShortcut {
                replace: true,
                shown: Some(layer_ui::ShownConflict {
                    shortcut: "Two-finger tap".into(),
                    owner: "Now used for Undo".into(),
                }),
            })]
        );
    }

    #[test]
    fn apple_pencil_preferences_picker_and_opener_page_on_ipad_light_and_dark() {
        let vp = [1100.0, 820.0];
        for dark in [false, true] {
            let mut m = Mounted::open(Platform::Ios, vp, dark);
            m.session.input(layer_ui::UiInput::PencilSettings {
                settings: layer_ui::PencilSettings {
                    double_tap: layer_ui::PencilPreferredAction::SwitchEraser,
                    squeeze: layer_ui::PencilPreferredAction::ShowToolPalette,
                },
            }).unwrap();
            m.sync([preference(PreferenceAction::Page { page: SettingsPage::Input })]);
            let snap = snapshot_of(&mut m.session);
            let prefs = m.session.preferences().unwrap();
            let fields = FormHost::default();
            let input_form = super::super::preferences_form(&snap, &prefs, &fields, None, None);
            let headings: Vec<&str> = input_form.blocks.iter().filter_map(|b| match b {
                FormBlock::Heading(h) => Some(*h),
                _ => None,
            }).collect();
            assert!(headings.contains(&"Apple Pencil"));
            assert!(!headings.contains(&"Eraser end"), "empty Eraser end heading is hidden on iPad");

            let open_sq = m.click(D::Trigger(0, 1), FormTarget::Activate);
            assert_eq!(open_sq, [preference(PreferenceAction::OpenActionPicker { trigger: layer_ui::PENCIL_SQUEEZE_TRIGGER.into() })]);
            m.sync(open_sq);
            assert!(m.hit(D::PickerNothing, FormTarget::Option(0)).is_some(), "iPad setting option");
            assert!(m.hit(D::PickerNothing, FormTarget::Option(1)).is_some(), "Nothing option");
            let pick_essentials = m.click(D::PickerSection(0), FormTarget::Option(0));
            assert_eq!(pick_essentials, [preference(PreferenceAction::ChooseAction { id: layer_ui::quick_menu_action_id(STARTER_QUICK_MENU_ID) })]);
            m.sync(pick_essentials);

            m.sync([
                preference(PreferenceAction::Page { page: SettingsPage::QuickMenus }),
                preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID }),
            ]);
            let detail = m.session.preferences().unwrap().quick_menus.detail.unwrap();
            assert!(detail.openers.iter().any(|o| o.label == "Pencil squeeze"));

            m.session.input(layer_ui::UiInput::PencilSettings {
                settings: layer_ui::PencilSettings {
                    double_tap: layer_ui::PencilPreferredAction::SwitchEraser,
                    squeeze: layer_ui::PencilPreferredAction::Ignore,
                },
            }).unwrap();
            m.sync([]);
            let sq_card = m.hit(D::QuickMenuOpeners, FormTarget::Option(2)).expect("Pencil squeeze opener card");
            let built_blocked = m.host.build_scene(vp, 1.0, Some(dark), m.t + 1);
            let off_run = built_blocked.scene.text_runs_in_view().into_iter().find(|(run, r)| {
                run.text.as_ref() == "Off in iPad Settings"
                    && r.x >= sq_card.x && r.max_x() <= sq_card.max_x() + 0.5
                    && r.y >= sq_card.y && r.max_y() <= sq_card.max_y() + 0.5
            });
            assert!(off_run.is_some(), "Opens with card paints Off in iPad Settings inside card bounds");

            m.session.input(layer_ui::UiInput::PencilSettings {
                settings: layer_ui::PencilSettings {
                    double_tap: layer_ui::PencilPreferredAction::SwitchEraser,
                    squeeze: layer_ui::PencilPreferredAction::ShowToolPalette,
                },
            }).unwrap();
            m.sync([preference(PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None })]);
            let view = m.session.preferences().unwrap();
            assert_eq!(view.quick_menus.opener_page.as_ref().unwrap().title, "Add Shortcut");
            let snap = snapshot_of(&mut m.session);
            let opener_fields = FormHost::default();
            let opener_form = form(&snap, &view, &opener_fields, None).unwrap();
            assert!(!opener_form.blocks.iter().any(|b| matches!(b, FormBlock::Note(_))), "pen button note omitted on iPad");
            assert!(m.hit(D::QuickMenuOpenerPencil, FormTarget::Option(0)).is_some());
            let pick_dt = m.click(D::QuickMenuOpenerPencil, FormTarget::Option(0));
            m.sync(pick_dt);
            assert_eq!(m.session.preferences().unwrap().quick_menus.opener_page.unwrap().conflict.unwrap().label, "Pencil double-tap");
        }
    }

    #[test]
    fn quick_menu_while_held_switch_and_card_subtitle_desktop_phone_themes_and_locales() {
        let y = layer_ui::QuickMenuOpener::Key { chord: layer_ui::KeyChord::new("y", layer_ui::Modifiers::default()) };
        let pen2 = layer_ui::QuickMenuOpener::Gesture { trigger: "pen.button.secondary".into() };
        let run_in_card = |m: &mut Mounted, text: &str, viewport, dark| {
            let card = m.hit(D::QuickMenuOpeners, FormTarget::Option(2)).expect("Pen button 2 card");
            let built = m.host.build_scene(viewport, 1.0, Some(dark), m.t + 1);
            built.scene.text_runs_in_view()
                .find(|(run, r)| run.text.as_ref() == text && r.x >= card.x - 0.5 && r.max_x() <= card.max_x() + 0.5)
                .map(|(_, r)| (r.y - card.y, card.max_y() - r.max_y()))
        };
        for (platform, viewport) in [(Platform::Gtk, [1280.0, 900.0]), (Platform::Android, [390.0, 844.0])] {
            for dark in [false, true] {
                let mut m = Mounted::open(platform, viewport, dark);
                m.host.set_accessibility_active(true);
                m.sync([preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID })]);
                let name_alone = run_in_card(&mut m, "Pen button 2", viewport, dark).expect("card name");
                assert!(run_in_card(&mut m, "While held", viewport, dark).is_none());
                m.sync([preference(PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: Some(pen2.clone()) })]);
                let switch_rect = m.hit(D::QuickMenuOpenerWhileHeld, FormTarget::Activate).expect("while held switch");
                let tap_rect = m.hit(D::QuickMenuOpenerTaps, FormTarget::Option(0)).expect("finger tap card");
                assert!(switch_rect.max_y() < tap_rect.y, "switch sits above finger taps");
                let toggle_on = m.click(D::QuickMenuOpenerWhileHeld, FormTarget::Activate);
                assert_eq!(
                    toggle_on,
                    [preference(PreferenceAction::SetQuickMenuOpenerWhileHeld { menu: STARTER_QUICK_MENU_ID, while_held: true })]
                );
                m.sync(toggle_on);
                assert!(m.session.preferences().unwrap().quick_menus.opener_page.unwrap().while_held);
                m.sync([preference(PreferenceAction::CancelShortcut)]);
                let name = run_in_card(&mut m, "Pen button 2", viewport, dark).expect("card name");
                let label = run_in_card(&mut m, "While held", viewport, dark).expect("card label");
                assert!((name.0 - name_alone.0).abs() < 0.5, "{platform:?} dark={dark}: the label leaves the picture and name in place: {name_alone:?} {name:?}");
                assert!((label.1 - name_alone.1).abs() < 0.5, "{platform:?} dark={dark}: the label keeps the margin below: {name_alone:?} {label:?}");

                m.sync([preference(PreferenceAction::BeginQuickMenuOpener {
                    menu: STARTER_QUICK_MENU_ID,
                    replace: Some(layer_ui::QuickMenuOpener::RightClick),
                })]);
                assert!(m.hit(D::QuickMenuOpenerWhileHeld, FormTarget::Activate).is_none());
                let tree = m.host.build_accessibility_tree();
                let node_id = OverlayPart::Form(FormPart { item: D::QuickMenuOpenerWhileHeld, target: FormTarget::Activate }).node().unwrap();
                let (_, node) = tree.nodes.iter().find(|(id, _)| *id == node_id).expect("disabled switch in a11y");
                assert!(node.is_disabled());
            }
        }

        let mut cut = Vec::new();
        for viewport in [[390.0, 2000.0], [1280.0, 2000.0]] {
            for &language in layer_ui::localization::SHIPPED_LANGUAGES {
                let mut m = Mounted::open(Platform::Gtk, viewport, false);
                m.session.set_localization(layer_ui::Localizer::shared(language));
                m.sync([
                    preference(PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID }),
                    preference(PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: Some(y.clone()) }),
                    preference(PreferenceAction::SetQuickMenuOpenerWhileHeld { menu: STARTER_QUICK_MENU_ID, while_held: true }),
                ]);
                let switch_label = m.session.preferences().unwrap().quick_menus.copy.show_only_while_held;
                let opener_built = m.host.build_scene(viewport, 1.0, Some(false), m.t + 1);
                let mut found_row = false;
                for (run, rect) in opener_built.scene.text_runs_in_view().filter(|(run, _)| run.text.as_ref() == switch_label) {
                    found_row = true;
                    let style = ctk::TypeStyle { size: run.font_size, line_height: run.font_size * run.line_height.unwrap(), weight: run.font_weight };
                    let size = ctk::with_shared_measurer(|measurer| measurer.measure(ctk_scene::TextMeasureRequest::new(&run.text, style.into()).with_max_width(Some(rect.width))));
                    if size.height > rect.height + 0.5 || size.width > rect.width + 0.5 {
                        cut.push(format!("row {language:?} {viewport:?} {:?} needs {:?} in {:?}", run.text, [size.width, size.height], [rect.width, rect.height]));
                    }
                }
                assert!(found_row, "{language:?} {viewport:?}: switch row label painted");

                m.sync([preference(PreferenceAction::CancelShortcut)]);
                let subtitle = m.session.preferences().unwrap().quick_menus.detail.unwrap().openers[0].detail.clone();
                let card_built = m.host.build_scene(viewport, 1.0, Some(false), m.t + 1);
                let mut found_card = false;
                for (run, rect) in card_built.scene.text_runs_in_view().filter(|(run, _)| run.text.as_ref() == subtitle) {
                    found_card = true;
                    let style = ctk::TypeStyle { size: run.font_size, line_height: run.font_size * run.line_height.unwrap(), weight: run.font_weight };
                    let size = ctk::with_shared_measurer(|measurer| measurer.measure(ctk_scene::TextMeasureRequest::new(&run.text, style.into()).with_max_width(Some(rect.width))));
                    if size.height > rect.height + 0.5 || size.width > rect.width + 0.5 {
                        cut.push(format!("card {language:?} {viewport:?} {:?} needs {:?} in {:?}", run.text, [size.width, size.height], [rect.width, rect.height]));
                    }
                }
                assert!(found_card, "{language:?} {viewport:?}: card subtitle painted");
            }
        }
        assert!(cut.is_empty(), "clipped translations:\n{}", cut.join("\n"));
    }
}
