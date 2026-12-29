use layer_ui::{
    ContextMenu, PreferenceAction, PreferencesView, QuickMenuAction, QuickMenuTabKey, SettingsPage,
    UiAction, UiSnapshot,
};
use layer_ui_kit::components::form::{
    Form, FormBlock, FormControl, FormEntry, FormHost, FormOrdered, FormQuickMenus, FormRow,
    FormTarget, FormToggle, ToggleInk,
};

use super::{Activation, DialogItem as D, add_button, entry, remove_row, row, shortcuts};

fn preference(action: PreferenceAction) -> UiAction {
    UiAction::Preferences { action }
}

fn quick_menu(action: QuickMenuAction) -> UiAction {
    UiAction::QuickMenu { action }
}

pub(super) fn shown(view: &PreferencesView) -> bool {
    view.page == SettingsPage::QuickMenus && !view.showing_results
}

pub(super) fn form<'a>(view: &'a PreferencesView, fields: &'a FormHost<D>) -> Option<Form<'a, D>> {
    if !shown(view) {
        return None;
    }
    let page = &view.quick_menus;
    let copy = &page.copy;
    let mut blocks = Vec::new();
    let Some(detail) = &page.detail else {
        if !page.menus.is_empty() {
            blocks.push(FormBlock::QuickMenus {
                id: D::QuickMenuList,
                list: FormQuickMenus {
                    menus: &page.menus,
                    opens_with: &copy.opens_with,
                    not_set: &copy.not_set,
                },
            });
        }
        blocks.push(FormBlock::Row(FormRow {
            id: D::QuickMenuNew,
            label: "",
            description: "",
            control: add_button(&copy.new_menu),
            enabled: page.can_create,
        }));
        if page.show_restore_starter {
            blocks.push(FormBlock::Row(FormRow {
                id: D::QuickMenuRestoreStarter,
                label: "",
                description: "",
                control: FormControl::Action(&copy.restore_starter),
                enabled: page.can_create,
            }));
        }
        return Some(Form { blocks });
    };

    blocks.push(FormBlock::Heading(&copy.opens_with));
    for (index, opener) in detail.openers.iter().enumerate() {
        blocks.push(remove_row(D::QuickMenuOpener(index as u8), &opener.label, &copy.remove_opener));
    }
    if detail.adding_opener
        && let Some(capture) = view
            .capture
            .as_ref()
            .filter(|c| c.id == layer_ui::quick_menu_action_id(detail.id))
    {
        shortcuts::capture_blocks(view, capture, &mut blocks);
        if !detail.opener_choices.is_empty() {
            blocks.push(FormBlock::Choices {
                id: D::QuickMenuOpenerChoices,
                entries: detail
                    .opener_choices
                    .iter()
                    .map(|choice| FormEntry {
                        detail: &choice.detail,
                        ..entry(&choice.label)
                    })
                    .collect(),
            });
        }
    } else {
        blocks.push(row(D::QuickMenuAddOpener, "", add_button(&copy.add_opener)));
        blocks.extend(view.error.as_deref().map(FormBlock::Error));
    }

    blocks.push(FormBlock::Heading(&copy.tabs));
    blocks.push(FormBlock::Ordered {
        id: D::QuickMenuTabs,
        rows: detail
            .tabs
            .iter()
            .map(|tab| FormOrdered {
                entry: FormEntry {
                    icon: Some(tab.icon),
                    ..entry(&tab.title)
                },
                action: tab.is_toolbar.then_some((copy.edit_tools.as_str(), tab.can_edit_tools)),
                toggle: tab.can_remove.then_some(FormToggle {
                    icon: "user-trash-symbolic",
                    label: &copy.remove_tab,
                    on: None,
                    enabled: true,
                    ink: ToggleInk::Plain,
                }),
                grip: detail.tabs.len() > 1,
                editor: None,
            })
            .collect(),
        drag: fields.ordered(D::QuickMenuTabs),
    });
    blocks.push(FormBlock::Row(FormRow {
        id: D::QuickMenuAddTab,
        label: "",
        description: "",
        control: add_button(&copy.add_tab),
        enabled: detail.can_add_tab,
    }));
    blocks.push(FormBlock::Break);
    blocks.push(row(
        D::QuickMenuDelete,
        "",
        FormControl::Button {
            label: &copy.delete_menu,
            icon: Some("user-trash-symbolic"),
            destructive: true,
            tip: "",
        },
    ));
    Some(Form { blocks })
}

pub(super) fn activate(
    view: &PreferencesView,
    item: D,
    target: FormTarget,
    snapshot: &UiSnapshot,
) -> Option<Activation> {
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
        (D::QuickMenuNew, _) if page.can_create => {
            let sections = snapshot.settings.settings.quick_menu_add_tab_sections(
                &snapshot.layout.workspace.layout,
                None,
                &snapshot.settings.localization,
            );
            Some(Activation::Menu(ContextMenu {
                title: copy.new_menu.clone(),
                sections,
            }))
        }
        (D::QuickMenuRestoreStarter, _) if page.show_restore_starter && page.can_create => {
            Some(Activation::Action(quick_menu(QuickMenuAction::RestoreStarter)))
        }
        (D::QuickMenuOpener(index), _) => {
            let detail = page.detail.as_ref()?;
            let opener = detail.openers.get(usize::from(index))?.opener.clone();
            Some(Activation::Action(quick_menu(QuickMenuAction::RemoveOpener {
                menu: detail.id,
                opener,
            })))
        }
        (D::QuickMenuAddOpener, _) => {
            let detail = page.detail.as_ref()?;
            Some(Activation::Action(preference(PreferenceAction::BeginQuickMenuOpener {
                menu: detail.id,
            })))
        }
        (D::QuickMenuOpenerChoices, FormTarget::Option(index)) => {
            let detail = page.detail.as_ref()?;
            let choice = detail.opener_choices.get(index)?;
            Some(Activation::Action(preference(PreferenceAction::PickQuickMenuOpener {
                menu: detail.id,
                opener: choice.opener.clone(),
            })))
        }
        (D::QuickMenuTabs, FormTarget::Action(index)) => {
            let detail = page.detail.as_ref()?;
            let tab = detail.tabs.get(index).filter(|t| t.can_edit_tools)?;
            Some(Activation::Action(quick_menu(QuickMenuAction::EditTools {
                menu: detail.id,
                tab: tab.key,
            })))
        }
        (D::QuickMenuTabs, FormTarget::Toggle(index)) => {
            let detail = page.detail.as_ref()?;
            let tab = detail.tabs.get(index).filter(|t| t.can_remove)?;
            Some(Activation::Action(quick_menu(QuickMenuAction::RemoveTab {
                menu: detail.id,
                panel: tab.panel,
            })))
        }
        (D::QuickMenuAddTab, _) => {
            let detail = page.detail.as_ref().filter(|d| d.can_add_tab)?;
            let sections = snapshot.settings.settings.quick_menu_add_tab_sections(
                &snapshot.layout.workspace.layout,
                Some(detail.id),
                &snapshot.settings.localization,
            );
            Some(Activation::Menu(ContextMenu {
                title: copy.add_tab.clone(),
                sections,
            }))
        }
        (D::QuickMenuDelete, _) => {
            let detail = page.detail.as_ref()?;
            Some(Activation::Action(quick_menu(QuickMenuAction::DeleteMenu {
                menu: detail.id,
            })))
        }
        _ => None,
    }
}

pub(super) fn reorderable(view: &PreferencesView, item: D) -> Option<usize> {
    if !shown(view) || item != D::QuickMenuTabs {
        return None;
    }
    view.quick_menus
        .detail
        .as_ref()
        .filter(|detail| detail.tabs.len() > 1)
        .map(|detail| detail.tabs.len())
}

pub(super) fn reorder(view: &PreferencesView, from: usize, to: usize) -> Option<UiAction> {
    if !shown(view) {
        return None;
    }
    let detail = view.quick_menus.detail.as_ref()?;
    if from >= detail.tabs.len() || to > detail.tabs.len() {
        return None;
    }
    let mut order: Vec<QuickMenuTabKey> = detail.tabs.iter().map(|t| t.key).collect();
    let moved = order.remove(from);
    let target = if to > from { to - 1 } else { to }.min(order.len());
    if target == from {
        return None;
    }
    order.insert(target, moved);
    Some(quick_menu(QuickMenuAction::ReorderTabs {
        menu: detail.id,
        order,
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

    #[test]
    fn quick_menu_preferences_desktop_and_phone_light_and_dark_end_to_end() {
        for (platform, viewport) in [(Platform::Gtk, [1400.0, 900.0]), (Platform::Android, [390.0, 844.0])] {
            for dark in [false, true] {
                let mut m = Mounted::open(platform, viewport, dark);
                let list_row = m.hit(D::QuickMenuList, FormTarget::Option(0)).expect("starter row");
                assert!(m.hit(D::QuickMenuNew, FormTarget::Activate).is_some());
                assert!(m.hit(D::QuickMenuRestoreStarter, FormTarget::Activate).is_none());
                if viewport[0] <= 400.0 {
                    let built = m.host.build_scene(viewport, 1.0, Some(dark), m.t + 1);
                    let mut title_rect = None;
                    let mut openers_rect = None;
                    for (run, rect) in built.scene.text_runs_in_view() {
                        if rect.y >= list_row.y && rect.y < list_row.max_y() {
                            if run.text.contains("Quick Menu") {
                                title_rect = Some(rect);
                            } else if run.text.contains("Right-click") || run.text.contains("Upper") || run.text.starts_with("Y") {
                                openers_rect = Some(rect);
                            }
                        }
                    }
                    let tr = title_rect.expect("390px row paints menu title");
                    let or = openers_rect.expect("390px row paints openers");
                    assert!(tr.width > 120.0 && or.width > 60.0, "both lines have readable width: title={tr:?}, openers={or:?}");
                    assert!(or.y > tr.y, "openers sit below menu name on narrow screens: title={tr:?}, openers={or:?}");
                }

                let open_detail = m.click(D::QuickMenuList, FormTarget::Option(0));
                m.sync(open_detail);
                assert!(m.hit(D::QuickMenuAddOpener, FormTarget::Activate).is_some());
                assert!(m.hit(D::QuickMenuTabs, FormTarget::Action(0)).is_some(), "toolbar tab has Edit Tools");
                assert!(m.hit(D::QuickMenuTabs, FormTarget::Action(1)).is_none(), "panel tab omits Edit Tools");
                assert!(m.hit(D::QuickMenuTabs, FormTarget::Toggle(0)).is_some(), "multi-tab menu shows remove");

                let begin = m.click(D::QuickMenuAddOpener, FormTarget::Activate);
                m.sync(begin);
                assert!(m.hit(D::CaptureShortcut, FormTarget::Activate).is_some() || m.hit(D::CancelCapture, FormTarget::Activate).is_some());
                let choices = &m.session.preferences().unwrap().quick_menus.detail.unwrap().opener_choices;
                assert!(
                    !choices.iter().any(|c| c.opener == layer_ui::QuickMenuOpener::RightClick
                        || c.opener == layer_ui::QuickMenuOpener::Gesture { trigger: "pen.button.secondary".into() }),
                    "already-assigned buttons are omitted from Add choices"
                );
                assert!(m.hit(D::QuickMenuOpenerChoices, FormTarget::Option(0)).is_some(), "first remaining choice is clickable");
                let cancel = m.click(D::CancelCapture, FormTarget::Activate);
                m.sync(cancel);
                assert!(m.hit(D::QuickMenuAddOpener, FormTarget::Activate).is_some());

                let grip = m.hit(D::QuickMenuTabs, FormTarget::Grip(0)).expect("reorder grip");
                let row2 = m.hit(D::QuickMenuTabs, FormTarget::Option(2)).expect("target row");
                let g_pt = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
                let d_pt = [g_pt[0], row2.y + row2.height * 0.8];
                let _ = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, g_pt, viewport, m.t + 10);
                let _ = m.host.pointer_event(ContactPhase::Move, PointerButton::Primary, d_pt, viewport, m.t + 20);
                let dropped: Vec<_> = m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, d_pt, viewport, m.t + 30).into_ui_actions().collect();
                assert!(dropped.iter().any(|a| matches!(a, UiAction::QuickMenu { action: QuickMenuAction::ReorderTabs { menu, .. } } if *menu == STARTER_QUICK_MENU_ID)));
                m.sync(dropped);

                let delete = m.click(D::QuickMenuDelete, FormTarget::Activate);
                m.sync(delete);
                assert!(m.hit(D::QuickMenuRestoreStarter, FormTarget::Activate).is_some(), "Restore Starter appears when starter is gone");

                let _ = m.click(D::QuickMenuNew, FormTarget::Activate);
                let menu_popup = m.host.active_menu_popup().expect("New Quick Menu opens tab choices menu");
                let create_action = menu_popup.items.iter().find_map(|i| i.action.clone()).expect("New Toolbar choice");
                m.sync([create_action]);
                assert!(m.hit(D::CancelCapture, FormTarget::Activate).is_some(), "New Quick Menu lands waiting for a key");
                assert!(m.hit(D::QuickMenuTabs, FormTarget::Toggle(0)).is_none(), "single tab omits remove button");
                let cancel_new = m.click(D::CancelCapture, FormTarget::Activate);
                m.sync(cancel_new);

                m.sync([preference(PreferenceAction::CloseQuickMenu)]);
                for _ in 1..layer_ui::MAX_QUICK_MENUS {
                    m.session.dispatch(quick_menu(QuickMenuAction::CreateMenu {
                        tab: layer_ui::QuickMenuNewTab::Panel { panel: layer_ui::Panel::Layers },
                    })).unwrap();
                }
                m.sync([preference(PreferenceAction::CloseQuickMenu)]);
                assert!(m.hit(D::QuickMenuNew, FormTarget::Activate).is_none(), "New Quick Menu disabled at cap");
                assert!(m.hit(D::QuickMenuRestoreStarter, FormTarget::Activate).is_none(), "Restore Starter disabled at cap");
                let extra_id = m.session.preferences().unwrap().quick_menus.menus.last().unwrap().id;
                m.sync([quick_menu(QuickMenuAction::DeleteMenu { menu: extra_id })]);
                let restore = m.click(D::QuickMenuRestoreStarter, FormTarget::Activate);
                m.sync(restore);
                assert!(m.hit(D::QuickMenuRestoreStarter, FormTarget::Activate).is_none());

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
        use layer_ui::{Localizer, Panel, QuickMenuNewTab, UiLanguage};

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
                let row0 = m.hit(D::QuickMenuList, FormTarget::Option(0)).expect("lone starter row");
                let built = m.host.build_scene(viewport, 1.0, Some(dark), m.t + 1);
                assert!(has_polyline(&built, row0), "lone menu paints paper brush strokes");
                let title_r = built.scene.text_runs_in_view().into_iter().find(|(run, r)| in_box(*r, row0) && run.text.as_ref() == "Quick Menu").unwrap().1;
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
                assert!(tree.nodes.iter().any(|(_, n)| n.label().is_some_and(|l| l.starts_with("Quick Menu, Tool Set, Tools, Color, Palettes. Opens with Y"))));
            }
        }

        let mut m = Mounted::open(Platform::Gtk, [1400.0, 900.0], false);
        for tab in [QuickMenuNewTab::Panel { panel: Panel::Color }, QuickMenuNewTab::Panel { panel: Panel::Layers }, QuickMenuNewTab::NewToolbar] {
            m.session.dispatch(quick_menu(QuickMenuAction::CreateMenu { tab })).unwrap();
        }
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
        let de_loc = Localizer::shared(UiLanguage::German);
        de.session.set_localization(de_loc.clone());
        de.session.dispatch(quick_menu(QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::NewToolbar })).unwrap();
        let new_id = de.session.preferences().unwrap().quick_menus.menus.last().unwrap().id;
        let tb_id = match de.session.state().settings.effective_quick_menus(&de_loc).last().unwrap().tabs[0].key() {
            QuickMenuTabKey::Toolbar { id } => id,
            _ => unreachable!(),
        };
        de.session.dispatch(quick_menu(QuickMenuAction::RenameToolbar { menu: new_id, toolbar: tb_id, name: "Schnellauswahlwerkzeuge".into() })).unwrap();
        de.session.dispatch(quick_menu(QuickMenuAction::AddTab { menu: new_id, tab: QuickMenuNewTab::Panel { panel: Panel::ToolSettings } })).unwrap();
        de.sync([preference(PreferenceAction::CloseQuickMenu)]);
        let built_de = de.host.build_scene([390.0, 844.0], 1.0, Some(false), de.t + 1);
        for index in 0..2 {
            let row = de.hit(D::QuickMenuList, FormTarget::Option(index)).unwrap();
            for (run, rect) in built_de.scene.text_runs_in_view() {
                if rect.y >= row.y - 1.0 && rect.y < row.max_y() {
                    assert!(rect.x >= row.x && rect.max_x() <= row.max_x() + 0.5 && rect.max_y() <= row.max_y() + 1.0,
                        "German text {:?} clipped at 390px: {rect:?} vs {row:?}", run.text);
                }
            }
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
}
