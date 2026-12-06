use ctk::TextFieldEvent;
use layer_ui::{
    ContextMenu, ContextMenuItem, MODIFIER_SECTION, PreferenceAction, PreferencesView, SettingsPage, ShortcutEditor, ShortcutRow, UiAction,
};
use layer_ui_kit::components::form::{Form, FormBlock, FormControl, FormEntry, FormHost, FormRow, FormTarget, FormValue};

use super::{Activation, DialogItem as D, entry, row};

fn preference(action: PreferenceAction) -> UiAction { UiAction::Preferences { action } }

pub(super) fn shown(view: &PreferencesView) -> bool { view.page == SettingsPage::Shortcuts && view.query.is_empty() }

pub(super) fn editor(view: &PreferencesView) -> Option<&ShortcutEditor> { view.shortcut_editor.as_ref().filter(|_| shown(view)) }

pub(super) fn field_values(view: &PreferencesView) -> Option<(D, FormValue<'_>)> {
    (shown(view) && view.shortcut_editor.is_none()).then(|| (D::ShortcutSearch, FormValue::Search(&view.shortcut_query)))
}

fn groups(view: &PreferencesView) -> Vec<(&str, Vec<&ShortcutRow>)> {
    let page = &view.shortcut_page;
    let mut groups: Vec<(&str, Vec<&ShortcutRow>)> = Vec::new();
    for spec in view.shortcuts.iter().filter(|spec| spec.visible) {
        let title = if page.category.is_some() && !page.filtering { spec.subgroup.as_str() } else { spec.group.as_str() };
        match groups.last_mut() {
            Some((last, rows)) if *last == title => rows.push(spec),
            _ => groups.push((title, vec![spec])),
        }
    }
    groups
}

fn menu<T: Clone + PartialEq>(title: &str, choices: impl IntoIterator<Item = (T, String)>, current: &T, action: impl Fn(T) -> PreferenceAction) -> Activation {
    let items = choices.into_iter().map(|(value, label)| {
        let selected = &value == current;
        ContextMenuItem::command(label, preference(action(value))).radio(selected)
    }).collect();
    Activation::Menu(ContextMenu { title: title.to_owned(), sections: vec![items] })
}

pub(super) fn activate(view: &PreferencesView, item: D, target: FormTarget) -> Option<Activation> {
    let page = &view.shortcut_page;
    let copy = &view.shortcut_copy;
    let action = |action| Some(Activation::Action(preference(action)));
    match (item, target) {
        (D::ShortcutKeymap, _) => Some(menu(&copy.keymap, view.keymap.presets.iter().map(|p| (p.id.clone(), p.title.clone())), &view.keymap.selected,
            |id| PreferenceAction::SelectKeymap { id })),
        (D::ShortcutContext, _) => Some(menu(&copy.tool_shortcuts, page.contexts.iter().map(|c| (c.category, c.label.clone())), &page.context,
            |category| PreferenceAction::ShortcutContext { category })),
        (D::ShortcutShow, _) => Some(menu(&copy.choose_actions, page.shows.iter().map(|c| (c.show, c.label.clone())), &page.show,
            |show| PreferenceAction::ShortcutShow { show })),
        (D::ShortcutCategories, FormTarget::Option(index)) => action(PreferenceAction::ShortcutCategory { id: Some(page.categories.get(index)?.id.clone()) }),
        (D::ShortcutGroup(group), FormTarget::Option(index)) => {
            let groups = groups(view);
            action(PreferenceAction::EditShortcut { id: groups.get(usize::from(group))?.1.get(index)?.id.clone() })
        }
        (D::ResetAllShortcuts, _) => action(PreferenceAction::ResetAllShortcuts),
        (D::ShortcutBinding(index), _) => action(PreferenceAction::RemoveShortcut { id: editor(view)?.id.clone(), index: usize::from(index) }),
        (D::AddShortcut, _) => action(PreferenceAction::BeginShortcut { id: editor(view)?.id.clone() }),
        (D::ResetShortcut, _) => action(PreferenceAction::ResetShortcut { id: editor(view)?.id.clone() }),
        (D::CancelCapture, _) => action(PreferenceAction::CancelShortcut),
        (D::ConfirmCapture, _) => {
            let capture = view.capture.as_ref().filter(|capture| capture.chord.is_some() && capture.error.is_none())?;
            action(PreferenceAction::ConfirmShortcut { replace: capture.conflict.is_some() })
        }
        _ => None,
    }
}

pub(super) fn commit(item: D, event: &TextFieldEvent) -> Option<UiAction> {
    match (item, event) {
        (D::ShortcutSearch, TextFieldEvent::Edited(query)) => Some(preference(PreferenceAction::SearchShortcuts { query: query.clone() })),
        _ => None,
    }
}

pub(super) fn form<'a>(view: &'a PreferencesView, fields: &'a FormHost<D>) -> Form<'a, D> {
    match editor(view) {
        Some(editor) => editor_form(view, editor),
        None => page_form(view, fields),
    }
}

fn label<'a>(view: &'a PreferencesView, spec: &'a ShortcutRow) -> &'a str {
    if spec.shortcut.is_empty() && spec.modified { &view.shortcut_copy.disabled } else { &spec.shortcut }
}

fn page_form<'a>(view: &'a PreferencesView, fields: &'a FormHost<D>) -> Form<'a, D> {
    let (page, copy) = (&view.shortcut_page, &view.shortcut_copy);
    let mut blocks = Vec::new();
    if page.category.is_none() {
        let preset = view.keymap.presets.iter().find(|p| p.id == view.keymap.selected).map_or("", |p| p.title.as_str());
        blocks.push(FormBlock::Heading(&copy.keymap));
        blocks.push(row(D::ShortcutKeymap, &copy.preset, FormControl::Menu(preset)));
        blocks.push(row(D::ResetAllShortcuts, "", FormControl::Action(&copy.reset_all)));
        blocks.push(FormBlock::Heading(&copy.title));
        blocks.push(row(D::ShortcutSearch, "", FormControl::Field { field: fields.field(D::ShortcutSearch), placeholder: &copy.search_or_press, unit: "", steps: false }));
        let context = page.contexts.iter().find(|c| c.category == page.context).map_or("", |c| c.label.as_str());
        let show = page.shows.iter().find(|c| c.show == page.show).map_or("", |c| c.label.as_str());
        blocks.push(row(D::ShortcutContext, &copy.tool_shortcuts, FormControl::Menu(context)));
        blocks.push(row(D::ShortcutShow, &copy.choose_actions, FormControl::Menu(show)));
    }
    if let Some(empty) = &page.empty {
        blocks.push(FormBlock::Heading(&empty.title));
        blocks.push(FormBlock::Note(&empty.description));
    } else if page.category.as_deref() == Some(MODIFIER_SECTION) {
        blocks.extend(page.modifiers.iter().filter(|m| m.visible).map(|m| FormBlock::Row(FormRow {
            id: D::ShortcutModifier, label: &m.label, description: &m.detail, control: FormControl::Value(&m.action), enabled: true,
        })));
    } else if page.category.is_some() || page.filtering {
        for (index, (title, rows)) in groups(view).into_iter().enumerate() {
            if !title.is_empty() { blocks.push(FormBlock::Heading(title)); }
            blocks.push(FormBlock::List { id: D::ShortcutGroup(index as u16), entries: rows.into_iter().map(|spec| FormEntry {
                detail: label(view, spec), ..entry(&spec.label)
            }).collect() });
        }
    } else {
        blocks.push(FormBlock::List { id: D::ShortcutCategories, entries: page.categories.iter().map(|category| FormEntry {
            detail: "", ..entry(&category.label)
        }).collect() });
    }
    Form { blocks }
}

fn editor_form<'a>(view: &'a PreferencesView, editor: &'a ShortcutEditor) -> Form<'a, D> {
    let copy = &view.shortcut_copy;
    let mut blocks = vec![FormBlock::Note(&editor.description), FormBlock::Note(&editor.caption)];
    for (index, binding) in editor.bindings.iter().enumerate() {
        blocks.push(row(D::ShortcutBinding(index as u8), binding, FormControl::Action(&copy.remove_shortcut)));
    }
    match view.capture.as_ref().filter(|capture| capture.id == editor.id) {
        Some(capture) => {
            blocks.push(FormBlock::Heading(&capture.shortcut));
            if !capture.notice.is_empty() { blocks.push(FormBlock::Note(&capture.notice)); }
            blocks.push(row(D::CancelCapture, "", FormControl::Action(&copy.cancel)));
            blocks.push(FormBlock::Row(FormRow { id: D::ConfirmCapture, label: "", description: "", control: FormControl::Action(copy.confirm(capture)),
                enabled: capture.chord.is_some() && capture.error.is_none() }));
        }
        None => {
            if editor.can_add { blocks.push(row(D::AddShortcut, "", FormControl::Action(&copy.add_shortcut))); }
            blocks.extend(view.error.as_deref().map(FormBlock::Note));
        }
    }
    if editor.modified { blocks.push(row(D::ResetShortcut, "", FormControl::Action(&copy.reset_default))); }
    if !editor.gestures.is_empty() {
        blocks.push(FormBlock::Heading(&copy.pen_touch));
        blocks.extend(editor.gestures.iter().map(|gesture| FormBlock::Note(gesture)));
    }
    Form { blocks }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use ctk::{KeyModifiers, KeyPress};
    use layer_ui::{ContactPhase, Modifiers, Platform, PointerButton, UiInput, UiSession};
    use crate::overlays::OverlayPart;
    use crate::tests::{DummyRenderer, OutcomeActions, snapshot_of, test_session_for_viewport};
    use crate::WorkspaceHost;
    use layer_ui_kit::components::form::FormPart;
    use super::*;

    const VIEWPORT: [f32; 2] = [1400.0, 900.0];

    struct Mounted { session: UiSession<DummyRenderer>, host: WorkspaceHost, t: u64 }

    impl Mounted {
        fn sync(&mut self, actions: impl IntoIterator<Item = UiAction>) {
            for action in actions { self.session.dispatch(action).unwrap(); }
            self.t += 1_000_000;
            self.host.update_snapshot(Arc::new(snapshot_of(&mut self.session)), self.t);
            let _ = self.host.build_scene(VIEWPORT, 1.0, Some(true), self.t);
        }
        fn view(&mut self) -> PreferencesView { snapshot_of(&mut self.session).preferences.as_ref().clone().unwrap() }
        fn click(&mut self, item: D, target: FormTarget) -> Vec<UiAction> {
            let layout = self.host.latest_layout();
            let rect = layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part|
                (*part == OverlayPart::Form(FormPart { item, target })).then_some(*rect)).flatten()).unwrap_or_else(|| panic!("{item:?} {target:?}"));
            let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            self.t += 1_000;
            let mut actions: Vec<_> = self.host.pointer_event(ContactPhase::Down, PointerButton::Primary, center, VIEWPORT, self.t).into_ui_actions().collect();
            actions.extend(self.host.pointer_event(ContactPhase::Up, PointerButton::Primary, center, VIEWPORT, self.t + 1).into_ui_actions());
            actions
        }
    }

    #[test]
    fn shortcut_editor_records_a_key_through_the_session_and_saves_it() {
        let mut m = Mounted { session: test_session_for_viewport(Platform::Gtk, [1400, 900]), host: WorkspaceHost::new(), t: 0 };
        m.sync([UiAction::OpenSettings { page: SettingsPage::Shortcuts }]);
        let category = m.click(D::ShortcutCategories, FormTarget::Option(1));
        assert!(matches!(&category[..], [UiAction::Preferences { action: PreferenceAction::ShortcutCategory { id: Some(_) } }]));
        m.sync(category);
        let edit = m.click(D::ShortcutGroup(0), FormTarget::Option(0));
        let [UiAction::Preferences { action: PreferenceAction::EditShortcut { id } }] = &edit[..] else { panic!("{edit:?}") };
        let id = id.clone();
        m.sync(edit);
        let bindings = |m: &mut Mounted| m.view().shortcut_editor.map(|editor| (editor.id, editor.bindings.len()));
        let (editing, before) = bindings(&mut m).unwrap();
        assert_eq!(editing, id);
        let begin = m.click(D::AddShortcut, FormTarget::Activate);
        m.sync(begin);
        assert!(m.view().capture.is_some());
        let press = KeyPress { keysym: 'j' as u32, utf8: "j".into(), modifiers: KeyModifiers { ctrl: true, shift: true, ..Default::default() } };
        assert!(m.host.key_event(&press, m.t + 10).ui_actions().next().is_none());
        assert!(!m.host.control_takes_key(&press), "the recorded key goes on to the session");
        m.session.input(UiInput::Key { key: "j".into(), latin: None, pressed: true, repeat: false,
            modifiers: Modifiers { command: true, shift: true, alt: false }, editing: false, divider: None }).unwrap();
        m.sync([]);
        assert!(m.view().capture.as_ref().is_some_and(|capture| capture.chord.is_some()));
        let confirm = m.click(D::ConfirmCapture, FormTarget::Activate);
        assert!(matches!(&confirm[..], [UiAction::Preferences { action: PreferenceAction::ConfirmShortcut { .. } }]));
        m.sync(confirm);
        assert_eq!(bindings(&mut m), Some((id, before + 1)), "the recorded shortcut is saved");
        let back = m.click(D::Header(layer_ui::DialogHeaderAction::Back), FormTarget::Activate);
        assert!(matches!(&back[..], [UiAction::Preferences { action: PreferenceAction::CloseShortcutEditor }]));
    }
}
