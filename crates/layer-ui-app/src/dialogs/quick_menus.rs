use layer_ui::{
    ContextMenu, PreferenceAction, PreferencesView, QuickMenuAction, QuickMenuTabKey, SettingsPage,
    UiAction, UiSnapshot,
};
use layer_ui_kit::components::form::{
    Form, FormBlock, FormControl, FormEntry, FormHost, FormOrdered, FormRow, FormTarget, FormToggle,
    ToggleInk,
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
            blocks.push(FormBlock::Destinations {
                id: D::QuickMenuList,
                entries: page
                    .menus
                    .iter()
                    .map(|menu| FormEntry {
                        detail: &menu.openers,
                        ..entry(&menu.title)
                    })
                    .collect(),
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
}
