use ctk::TextFieldEvent;
use layer_ui::{
    ActionPickerView, ContextMenu, ContextMenuItem, GESTURE_TRIGGERS, KeyChord, MODIFIER_CAPTURE, MODIFIER_SECTION, ModifierKeyEditor, PenButtonEditor,
    Platform, PreferenceAction, PreferencesView, SettingsPage, ShortcutCapture, ShortcutEditor, ShortcutKeyInput, ShortcutRow, TriggerRow, UiAction,
};
use layer_ui_kit::components::form::{Form, FormBlock, FormControl, FormEntry, FormHost, FormRow, FormSetting, FormTarget, FormValue};

use super::{Activation, DialogItem as D, entry, row};

fn preference(action: PreferenceAction) -> UiAction { UiAction::Preferences { action } }

pub(super) fn shown(view: &PreferencesView) -> bool { view.page == SettingsPage::Shortcuts && view.query.is_empty() }

pub(super) fn editor(view: &PreferencesView) -> Option<&ShortcutEditor> { view.shortcut_editor.as_ref().filter(|_| shown(view)) }

fn trigger_page(view: &PreferencesView) -> bool { matches!(view.page, SettingsPage::Touch | SettingsPage::Input) && view.query.is_empty() }

pub(super) fn picker(view: &PreferencesView) -> Option<&ActionPickerView> {
    view.shortcut_page.picker.as_ref().filter(|_| shown(view) || trigger_page(view))
}

fn pen(view: &PreferencesView) -> Option<&PenButtonEditor> { view.pen_button_editor.as_ref().filter(|_| view.page == SettingsPage::Input && view.query.is_empty()) }

fn trigger_groups(view: &PreferencesView) -> Vec<(&str, Vec<&TriggerRow>)> {
    let mut groups: Vec<(&str, Vec<&TriggerRow>)> = Vec::new();
    for trigger in view.shortcut_page.triggers.iter().filter(|trigger| trigger.page == view.page) {
        match groups.iter_mut().find(|(section, _)| *section == trigger.section) {
            Some((_, rows)) => rows.push(trigger),
            None => groups.push((&trigger.section, vec![trigger])),
        }
    }
    groups
}

pub(super) fn trigger_rows<'a>(view: &'a PreferencesView, section: &str, blocks: &mut Vec<FormBlock<'a, D>>) {
    if !trigger_page(view) { return; }
    for (index, (_, rows)) in trigger_groups(view).into_iter().enumerate().filter(|(_, (title, _))| *title == section) {
        blocks.extend(rows.into_iter().enumerate().map(|(row, trigger)| FormBlock::Row(FormRow {
            id: D::Trigger(index as u16, row as u16), label: &trigger.label, description: "",
            control: FormControl::Detail { value: &trigger.action, next: true }, enabled: true,
        })));
    }
}

pub(super) fn trigger_blocks<'a>(view: &'a PreferencesView, grouped: &[&str], blocks: &mut Vec<FormBlock<'a, D>>) {
    if !trigger_page(view) { return; }
    for (section, _) in trigger_groups(view).into_iter().filter(|(section, _)| !grouped.contains(section)) {
        blocks.push(FormBlock::Heading(section));
        trigger_rows(view, section, blocks);
    }
}

fn modifier(view: &PreferencesView) -> Option<&ModifierKeyEditor> { view.modifier_editor.as_ref().filter(|_| shown(view)) }

fn details(view: &PreferencesView) -> bool { shown(view) && view.keymap.details }

pub(super) fn title(view: &PreferencesView) -> Option<&str> {
    picker(view).map(|picker| picker.title.as_str()).or_else(|| editor(view).map(|editor| editor.label.as_str()))
        .or_else(|| details(view).then_some(view.keymap.title.as_str()))
}

pub(super) fn back(view: &PreferencesView) -> Option<PreferenceAction> {
    if picker(view).is_some() { Some(PreferenceAction::CloseActionPicker) }
    else if editor(view).is_some() { Some(PreferenceAction::CloseShortcutEditor) }
    else if details(view) { Some(PreferenceAction::KeymapDetails { open: false }) } else { None }
}

pub(super) fn field_values(view: &PreferencesView) -> Option<(D, FormValue<'_>)> {
    if let Some(picker) = picker(view) { return Some((D::PickerSearch, FormValue::Search(&picker.query))); }
    (shown(view) && view.shortcut_editor.is_none() && view.modifier_editor.is_none()).then(|| (D::ShortcutSearch, FormValue::KeySearch(&view.shortcut_query)))
}

fn visible_modifiers(view: &PreferencesView) -> impl Iterator<Item = &layer_ui::ModifierKeyRow> { view.shortcut_page.modifiers.iter().filter(|m| m.visible) }

fn picker_ids(picker: &ActionPickerView) -> impl Iterator<Item = (Option<u16>, usize, &str)> {
    picker.nothing_visible.then_some((None, 0, "")).into_iter().chain(picker.sections.iter().enumerate()
        .flat_map(|(section, s)| s.actions.iter().enumerate().map(move |(index, action)| (Some(section as u16), index, action.id.as_str()))))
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
        (D::Shortcut(group, index), target) => {
            let id = groups(view).get(usize::from(group))?.1.get(usize::from(index))?.id.clone();
            action(if target == FormTarget::Reset { PreferenceAction::ResetShortcut { id } } else { PreferenceAction::EditShortcut { id } })
        }
        (D::ResetAllShortcuts, _) => action(PreferenceAction::ResetAllShortcuts),
        (D::ImportKeymap, _) => action(PreferenceAction::ChooseKeymapFile),
        (D::ExportKeymap, _) => action(PreferenceAction::ExportKeymap),
        (D::CancelKeymapImport, _) => action(PreferenceAction::CancelKeymapImport),
        (D::ConfirmKeymapImport, _) => action(PreferenceAction::ConfirmKeymapImport),
        (D::KeymapDetails, _) => action(PreferenceAction::KeymapDetails { open: true }),
        (D::ShortcutModifiers, FormTarget::Option(index)) => action(PreferenceAction::EditModifierKey { key: visible_modifiers(view).nth(index)?.key.clone() }),
        (D::AddModifier, _) => action(PreferenceAction::AddModifierKey),
        (D::ModifierSame, _) => {
            let editor = modifier(view)?;
            action(PreferenceAction::ModifierKeyPerTool { key: editor.key.clone(), per_tool: !editor.per_tool })
        }
        (D::ModifierActions, FormTarget::Option(index)) => {
            let editor = modifier(view)?;
            action(PreferenceAction::OpenModifierPicker { key: editor.key.clone(), category: editor.actions.get(index)?.category })
        }
        (D::ResetModifier, _) => action(PreferenceAction::ResetModifierKey { key: modifier(view)?.key.clone() }),
        (D::RemoveModifier, _) => action(PreferenceAction::RemoveModifierKey { key: modifier(view)?.key.clone() }),
        (D::Trigger(group, index), _) if trigger_page(view) => {
            let groups = trigger_groups(view);
            let trigger = groups.get(usize::from(group))?.1.get(usize::from(index))?.id.clone();
            let pen = GESTURE_TRIGGERS.iter().any(|t| t.id == trigger && t.held);
            action(if pen { PreferenceAction::EditPenButton { trigger } } else { PreferenceAction::OpenActionPicker { trigger } })
        }
        (D::PenSame, _) => {
            let editor = pen(view)?;
            action(PreferenceAction::PenButtonPerTool { trigger: editor.trigger.clone(), per_tool: !editor.per_tool })
        }
        (D::PenActions, FormTarget::Option(index)) => {
            let editor = pen(view)?;
            action(PreferenceAction::OpenPenButtonPicker { trigger: editor.trigger.clone(), category: editor.actions.get(index)?.category })
        }
        (D::ResetPen, _) => action(PreferenceAction::ResetTrigger { trigger: pen(view)?.trigger.clone() }),
        (D::PickerNothing, _) => action(PreferenceAction::ChooseAction { id: String::new() }),
        (D::PickerReset, _) => action(PreferenceAction::ResetTrigger { trigger: picker(view).filter(|picker| picker.modified)?.trigger.clone() }),
        (D::PickerSection(section), FormTarget::Option(index)) => {
            let id = picker_ids(picker(view)?).find(|(s, i, _)| *s == Some(section) && *i == index)?.2.to_owned();
            action(PreferenceAction::ChooseAction { id })
        }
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
        (D::PickerSearch, TextFieldEvent::Edited(query)) => Some(preference(PreferenceAction::SearchActionPicker { query: query.clone() })),
        _ => None,
    }
}

pub(super) fn search_key(item: D, key: &ctk::KeyPress, platform: Platform) -> Option<UiAction> {
    let ctk::KeyName { name, latin } = key.name().filter(|_| item == D::ShortcutSearch)?;
    let chord = KeyChord::new(&name, crate::key_modifiers_for_platform(key.modifiers, platform));
    Some(preference(PreferenceAction::SearchShortcutKey { chord: ShortcutKeyInput { chord, latin } }))
}

pub(super) fn form<'a>(view: &'a PreferencesView, fields: &'a FormHost<D>) -> Option<Form<'a, D>> {
    if let Some(picker) = picker(view) { return Some(picker_form(view, picker, fields)); }
    if let Some(editor) = pen(view) { return Some(pen_form(view, editor)); }
    if !shown(view) { return None; }
    if details(view) { return Some(details_form(view)); }
    if let Some(editor) = modifier(view) { return Some(modifier_form(view, editor)); }
    Some(match editor(view) {
        Some(editor) => editor_form(view, editor),
        None => page_form(view, fields),
    })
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
        match &view.keymap.import {
            Some(preview) => {
                blocks.push(FormBlock::Heading(&preview.heading));
                blocks.push(FormBlock::Note(&preview.body));
                blocks.push(row(D::CancelKeymapImport, "", FormControl::Action(&preview.cancel_label)));
                blocks.push(row(D::ConfirmKeymapImport, "", FormControl::Action(&preview.import_label)));
            }
            None => {
                blocks.push(row(D::KeymapDetails, "", FormControl::Action(&copy.differences)));
                blocks.push(row(D::ImportKeymap, "", FormControl::Action(&copy.import_menu)));
                blocks.push(row(D::ExportKeymap, "", FormControl::Action(&copy.export_menu)));
            }
        }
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
        blocks.push(modifier_list(view));
        match view.capture.as_ref().filter(|capture| capture.id == MODIFIER_CAPTURE) {
            Some(capture) => capture_blocks(view, capture, &mut blocks),
            None => blocks.push(row(D::AddModifier, "", FormControl::Action(&copy.add_modifier))),
        }
    } else if page.category.is_some() || page.filtering {
        if page.filtering && visible_modifiers(view).next().is_some() {
            blocks.extend(page.categories.iter().find(|c| c.id == MODIFIER_SECTION).map(|c| FormBlock::Heading(&c.label)));
            blocks.push(modifier_list(view));
        }
        for (index, (title, rows)) in groups(view).into_iter().enumerate() {
            if !title.is_empty() { blocks.push(FormBlock::Heading(title)); }
            blocks.extend(rows.into_iter().enumerate().map(|(row, spec)| FormBlock::Setting(FormSetting {
                row: FormRow {
                    id: D::Shortcut(index as u16, row as u16), label: &spec.label, description: &spec.detail,
                    control: FormControl::Detail { value: label(view, spec), next: false }, enabled: true,
                },
                reset: spec.modified.then_some(&*copy.reset_default),
                toggles: Vec::new(),
            })));
        }
    } else {
        blocks.push(FormBlock::List { id: D::ShortcutCategories, entries: page.categories.iter().map(|category| FormEntry {
            detail: &category.count_label, ..entry(&category.label)
        }).collect() });
    }
    Form { blocks }
}

fn modifier_list(view: &PreferencesView) -> FormBlock<'_, D> {
    FormBlock::List { id: D::ShortcutModifiers, entries: visible_modifiers(view).map(|m| FormEntry { detail: &m.action, ..entry(&m.label) }).collect() }
}

fn editor_form<'a>(view: &'a PreferencesView, editor: &'a ShortcutEditor) -> Form<'a, D> {
    let copy = &view.shortcut_copy;
    let mut blocks = vec![FormBlock::Note(&editor.description), FormBlock::Note(&editor.caption)];
    for (index, binding) in editor.bindings.iter().enumerate() {
        blocks.push(row(D::ShortcutBinding(index as u8), binding, FormControl::Action(&copy.remove_shortcut)));
    }
    match view.capture.as_ref().filter(|capture| capture.id == editor.id) {
        Some(capture) => capture_blocks(view, capture, &mut blocks),
        None => {
            if editor.can_add { blocks.push(row(D::AddShortcut, "", FormControl::Action(&copy.add_shortcut))); }
            blocks.extend(view.error.as_deref().map(FormBlock::Error));
        }
    }
    if editor.modified { blocks.push(row(D::ResetShortcut, "", FormControl::Action(&copy.reset_default))); }
    if !editor.gestures.is_empty() {
        blocks.push(FormBlock::Heading(&copy.pen_touch));
        blocks.extend(editor.gestures.iter().map(|gesture| FormBlock::Note(gesture)));
    }
    Form { blocks }
}

fn capture_blocks<'a>(view: &'a PreferencesView, capture: &'a ShortcutCapture, blocks: &mut Vec<FormBlock<'a, D>>) {
    let copy = &view.shortcut_copy;
    blocks.push(FormBlock::Heading(&capture.shortcut));
    if !capture.notice.is_empty() { blocks.push(FormBlock::Note(&capture.notice)); }
    blocks.push(row(D::CancelCapture, "", FormControl::Action(&copy.cancel)));
    blocks.push(FormBlock::Row(FormRow { id: D::ConfirmCapture, label: "", description: "", control: FormControl::Action(copy.confirm(capture)),
        enabled: capture.chord.is_some() && capture.error.is_none() }));
}

fn details_form(view: &PreferencesView) -> Form<'_, D> {
    let (keymap, copy) = (&view.keymap, &view.shortcut_copy);
    let mut blocks = vec![FormBlock::Note(&keymap.source)];
    blocks.extend(keymap.links.iter().map(|link| FormBlock::Note(link)));
    blocks.push(if keymap.differences.is_empty() {
        FormBlock::List { id: D::KeymapDifferences, entries: vec![FormEntry { detail: &copy.defaults_help, ..entry(&copy.no_differences) }] }
    } else {
        FormBlock::List { id: D::KeymapDifferences, entries: keymap.differences.iter().map(|difference| FormEntry {
            detail: &difference.note, ..entry(&difference.trigger)
        }).collect() }
    });
    Form { blocks }
}

fn modifier_form<'a>(view: &'a PreferencesView, editor: &'a ModifierKeyEditor) -> Form<'a, D> {
    let copy = &view.shortcut_copy;
    let mut blocks = vec![FormBlock::Note(&editor.summary), row(D::ModifierSame, &copy.same_all_tools, FormControl::Switch(!editor.per_tool))];
    blocks.push(FormBlock::List { id: D::ModifierActions, entries: editor.actions.iter().map(|action| FormEntry {
        detail: &action.action, ..entry(&action.label)
    }).collect() });
    if editor.modified { blocks.push(row(D::ResetModifier, "", FormControl::Action(&copy.reset_default))); }
    blocks.push(row(D::RemoveModifier, "", FormControl::Action(&copy.remove_modifier)));
    Form { blocks }
}

fn pen_form<'a>(view: &'a PreferencesView, editor: &'a PenButtonEditor) -> Form<'a, D> {
    let copy = &view.shortcut_copy;
    let mut blocks = vec![FormBlock::Note(&copy.pen_action_help), row(D::PenSame, &copy.same_all_tools, FormControl::Switch(!editor.per_tool))];
    blocks.push(FormBlock::List { id: D::PenActions, entries: editor.actions.iter().map(|action| FormEntry {
        detail: &action.action, ..entry(&action.label)
    }).collect() });
    if editor.modified { blocks.push(row(D::ResetPen, "", FormControl::Action(&copy.reset_default))); }
    Form { blocks }
}

fn picker_form<'a>(view: &'a PreferencesView, picker: &'a ActionPickerView, fields: &'a FormHost<D>) -> Form<'a, D> {
    let copy = &view.shortcut_copy;
    let mut blocks = vec![
        FormBlock::Note(&picker.description),
        row(D::PickerSearch, "", FormControl::Field { field: fields.field(D::PickerSearch), placeholder: &copy.search_actions, unit: "", steps: false }),
    ];
    if picker.modified { blocks.push(row(D::PickerReset, "", FormControl::Action(&copy.reset_default))); }
    if picker.nothing_visible {
        blocks.push(FormBlock::List { id: D::PickerNothing, entries: vec![FormEntry { selected: picker.nothing, ..entry(&picker.nothing_label) }] });
    }
    for (index, section) in picker.sections.iter().enumerate() {
        blocks.push(FormBlock::Heading(&section.title));
        blocks.push(FormBlock::List { id: D::PickerSection(index as u16), entries: section.actions.iter().map(|action| FormEntry {
            detail: &action.detail, selected: action.selected, ..entry(&action.label)
        }).collect() });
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

    struct Mounted { session: UiSession<DummyRenderer>, host: WorkspaceHost, t: u64, viewport: [f32; 2] }

    impl Mounted {
        fn open(page: SettingsPage, viewport: [f32; 2]) -> Self {
            let mut m = Mounted { session: test_session_for_viewport(Platform::Gtk, viewport.map(|v| v as u32)), host: WorkspaceHost::new(), t: 0, viewport };
            m.sync([UiAction::OpenSettings { page }]);
            m
        }
        fn sync(&mut self, actions: impl IntoIterator<Item = UiAction>) {
            for action in actions { self.session.dispatch(action).unwrap(); }
            self.t += 1_000_000;
            self.host.update_snapshot(Arc::new(snapshot_of(&mut self.session)), self.t);
            let _ = self.host.build_scene(self.viewport, 1.0, Some(true), self.t);
        }
        fn view(&mut self) -> PreferencesView { snapshot_of(&mut self.session).preferences.as_ref().clone().unwrap() }
        fn hit(&self, item: D, target: FormTarget) -> Option<ctk_scene::Rect> {
            let layout = self.host.latest_layout();
            layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part|
                (*part == OverlayPart::Form(FormPart { item, target })).then_some(*rect)).flatten())
        }
        fn click(&mut self, item: D, target: FormTarget) -> Vec<UiAction> {
            let find = |host: &WorkspaceHost| {
                let layout = host.latest_layout();
                let part = OverlayPart::Form(FormPart { item, target });
                layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |p| (*p == part).then_some(*rect)).flatten())
                    .filter(|rect| layout.hits.hit_test_owned_scrolled([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5], &[])
                        .is_some_and(|(_, _, hit, _)| layout.parts.with_overlay(*hit, |p| *p == part) == Some(true)))
            };
            let viewport = self.viewport;
            for _ in 0..40 {
                if find(&self.host).is_some() { break; }
                self.t += 1_000;
                let _ = self.host.scroll_event([viewport[0] * 0.5, viewport[1] * 0.5], [0.0, 40.0], self.t);
                let _ = self.host.build_scene(viewport, 1.0, Some(true), self.t);
            }
            let rect = find(&self.host).unwrap_or_else(|| panic!("{item:?} {target:?}"));
            let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            self.t += 1_000;
            let mut actions: Vec<_> = self.host.pointer_event(ContactPhase::Down, PointerButton::Primary, center, viewport, self.t).into_ui_actions().collect();
            actions.extend(self.host.pointer_event(ContactPhase::Up, PointerButton::Primary, center, viewport, self.t + 1).into_ui_actions());
            actions
        }
    }

    #[test]
    fn shortcut_editor_records_a_key_through_the_session_and_saves_it() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        assert_eq!(m.click(D::ImportKeymap, FormTarget::Activate), [preference(PreferenceAction::ChooseKeymapFile)]);
        assert_eq!(m.click(D::ExportKeymap, FormTarget::Activate), [preference(PreferenceAction::ExportKeymap)]);
        let details = m.click(D::KeymapDetails, FormTarget::Activate);
        assert_eq!(details, [preference(PreferenceAction::KeymapDetails { open: true })]);
        m.sync(details);
        assert!(m.hit(D::KeymapDifferences, FormTarget::Option(0)).is_some(), "the keymap differences sheet lists its rows");
        let back = m.click(D::Header(layer_ui::DialogHeaderAction::Back), FormTarget::Activate);
        assert_eq!(back, [preference(PreferenceAction::KeymapDetails { open: false })]);
        m.sync(back);
        let category = m.click(D::ShortcutCategories, FormTarget::Option(1));
        assert!(matches!(&category[..], [UiAction::Preferences { action: PreferenceAction::ShortcutCategory { id: Some(_) } }]));
        m.sync(category);
        let edit = m.click(D::Shortcut(0, 0), FormTarget::Activate);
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

    #[test]
    fn a_category_press_released_after_moving_away_activates_nothing() {
        let mut m = Mounted { session: test_session_for_viewport(Platform::Gtk, [1400, 900]), host: WorkspaceHost::new(), t: 0, viewport: [1400.0, 900.0] };
        m.sync([UiAction::OpenSettings { page: SettingsPage::Shortcuts }]);
        let row = m.hit(D::ShortcutCategories, FormTarget::Option(1)).unwrap();
        let center = [row.x + row.width * 0.5, row.y + row.height * 0.5];
        for (label, release) in [("far away", [center[0] + 400.0, center[1]]), ("past the drag threshold on the row", [center[0] + 12.0, center[1]])] {
            let mut actions: Vec<UiAction> = Vec::new();
            for (phase, at) in [(ContactPhase::Down, center), (ContactPhase::Move, release), (ContactPhase::Up, release)] {
                m.t += 1_000_000;
                actions.extend(m.host.pointer_event(phase, PointerButton::Primary, at, VIEWPORT, m.t).into_ui_actions());
            }
            assert!(actions.is_empty(), "a press released {label} activates nothing: {actions:?}");
        }
    }

    #[test]
    fn modifier_key_page_opens_its_per_tool_editor_and_the_action_picker() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let index = m.view().shortcut_page.categories.iter().position(|c| c.id == MODIFIER_SECTION).unwrap();
        let open = m.click(D::ShortcutCategories, FormTarget::Option(index));
        m.sync(open);
        let edit = m.click(D::ShortcutModifiers, FormTarget::Option(0));
        assert!(matches!(&edit[..], [UiAction::Preferences { action: PreferenceAction::EditModifierKey { .. } }]));
        m.sync(edit);
        let editor = m.view().modifier_editor.unwrap();
        let same = m.click(D::ModifierSame, FormTarget::Activate);
        assert_eq!(same, [preference(PreferenceAction::ModifierKeyPerTool { key: editor.key.clone(), per_tool: !editor.per_tool })]);
        let pick = m.click(D::ModifierActions, FormTarget::Option(0));
        m.sync(pick);
        let picker = m.view().shortcut_page.picker.expect("the action picker opens");
        let (section, index) = picker.sections.iter().enumerate().find_map(|(s, section)| section.actions.iter().position(|a| !a.selected).map(|i| (s, i))).unwrap();
        let id = picker.sections[section].actions[index].id.clone();
        let choose = m.click(D::PickerSection(section as u16), FormTarget::Option(index));
        assert_eq!(choose, [preference(PreferenceAction::ChooseAction { id })]);
        m.sync(choose);
        assert!(m.view().shortcut_page.picker.is_none());
        assert_ne!(m.view().modifier_editor.unwrap().actions[0].action, editor.actions[0].action, "the chosen action is set");
    }

    #[test]
    fn touch_trigger_rows_join_their_preference_group_like_gtk() {
        let mut m = Mounted::open(SettingsPage::Touch, VIEWPORT);
        let view = m.view();
        let fields = FormHost::default();
        let form = super::super::preferences_form(&view, &fields);
        let names: Vec<String> = form.blocks.iter().map(|block| match block {
            FormBlock::Heading(title) => format!("# {title}"),
            FormBlock::Row(row) => row.label.to_string(),
            _ => String::new(),
        }).collect();
        let groups = trigger_groups(&view);
        let (section, rows) = groups.first().expect("touch triggers");
        let heading = format!("# {section}");
        assert_eq!(names.iter().filter(|name| **name == heading).count(), 1, "one {section} group");
        let start = names.iter().position(|name| *name == heading).unwrap();
        let end = names.iter().skip(start + 1).position(|name| name.starts_with("# ")).map_or(names.len(), |at| at + start + 1);
        assert!(rows.iter().all(|trigger| names[start..end].contains(&trigger.label)), "trigger rows sit in the {section} group: {names:?}");
        assert_eq!(m.click(D::Trigger(0, 0), FormTarget::Activate).len(), 1, "a trigger row opens its action picker");
    }

    #[test]
    fn pen_button_rows_open_their_per_tool_page_and_the_action_picker() {
        let mut m = Mounted::open(SettingsPage::Input, VIEWPORT);
        let view = m.view();
        let groups = trigger_groups(&view);
        let (group, index) = groups.iter().enumerate().find_map(|(g, (_, rows))| rows.iter()
            .position(|t| GESTURE_TRIGGERS.iter().any(|known| known.id == t.id && known.held)).map(|i| (g, i))).expect("a pen button row");
        let trigger = groups[group].1[index].id.clone();
        let edit = m.click(D::Trigger(group as u16, index as u16), FormTarget::Activate);
        assert_eq!(edit, [preference(PreferenceAction::EditPenButton { trigger: trigger.clone() })]);
        m.sync(edit);
        let pick = m.click(D::PenActions, FormTarget::Option(0));
        assert!(matches!(&pick[..], [UiAction::Preferences { action: PreferenceAction::OpenPenButtonPicker { trigger: t, .. } }] if *t == trigger));
        m.sync(pick);
        assert!(m.view().shortcut_page.picker.is_some(), "the pen button picker opens on the Input page");
        let back = m.click(D::Header(layer_ui::DialogHeaderAction::Back), FormTarget::Activate);
        assert_eq!(back, [preference(PreferenceAction::CloseActionPicker)]);
    }

    fn modifier_category() -> UiAction { preference(PreferenceAction::ShortcutCategory { id: Some(MODIFIER_SECTION.into()) }) }

    #[test]
    fn s1_a_changed_touch_gesture_resets_from_its_action_picker() {
        let mut m = Mounted::open(SettingsPage::Touch, VIEWPORT);
        let pick = m.click(D::Trigger(0, 0), FormTarget::Activate);
        m.sync(pick.clone());
        assert!(m.hit(D::PickerReset, FormTarget::Activate).is_none(), "an unchanged gesture offers no reset");
        let trigger = m.view().shortcut_page.picker.unwrap().trigger;
        let nothing = m.click(D::PickerNothing, FormTarget::Option(0));
        m.sync(nothing.into_iter().chain(pick));
        assert_eq!(m.click(D::PickerReset, FormTarget::Activate), [preference(PreferenceAction::ResetTrigger { trigger })]);
    }

    #[test]
    fn s2_a_search_that_matches_only_modifier_keys_lists_them() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let query = m.view().shortcut_page.categories.iter().find(|c| c.id == MODIFIER_SECTION).unwrap().label.clone();
        m.sync([preference(PreferenceAction::SearchShortcuts { query })]);
        let view = m.view();
        assert!(view.shortcuts.iter().all(|row| !row.visible) && view.shortcut_page.modifiers.iter().any(|row| row.visible));
        let edit = m.click(D::ShortcutModifiers, FormTarget::Option(0));
        assert!(matches!(&edit[..], [UiAction::Preferences { action: PreferenceAction::EditModifierKey { .. } }]), "{edit:?}");
    }

    #[test]
    fn s3_the_modifier_page_keeps_add_and_the_recorder_with_no_modifier_keys() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let removals: Vec<_> = m.view().shortcut_page.modifiers.iter().map(|row| preference(PreferenceAction::RemoveModifierKey { key: row.key.clone() })).collect();
        m.sync(removals.into_iter().chain([modifier_category()]));
        assert!(m.view().shortcut_page.modifiers.is_empty());
        let add = m.click(D::AddModifier, FormTarget::Activate);
        assert_eq!(add, [preference(PreferenceAction::AddModifierKey)]);
        m.sync(add);
        assert!(m.hit(D::CancelCapture, FormTarget::Activate).is_some(), "the recorder shows");
    }

    #[test]
    fn s4_pressing_a_shortcut_in_the_search_field_searches_by_key() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let focus = m.click(D::ShortcutSearch, FormTarget::Field);
        m.sync(focus);
        let press = KeyPress { keysym: 's' as u32, utf8: "s".into(), modifiers: KeyModifiers { ctrl: true, ..Default::default() } };
        let actions: Vec<_> = m.host.key_event(&press, m.t + 10).into_ui_actions().collect();
        let chord = KeyChord::new("s", Modifiers { command: true, shift: false, alt: false });
        assert_eq!(actions, [preference(PreferenceAction::SearchShortcutKey { chord: ShortcutKeyInput { chord, latin: None } })]);
        let select_all = KeyPress { keysym: 'a' as u32, utf8: "a".into(), modifiers: KeyModifiers { ctrl: true, ..Default::default() } };
        assert!(m.host.key_event(&select_all, m.t + 20).ui_actions().next().is_none(), "text editing keys stay in the field");
    }

    #[test]
    fn s8_back_while_recording_a_modifier_key_ends_the_recording() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        m.sync([modifier_category()]);
        let add = m.click(D::AddModifier, FormTarget::Activate);
        m.sync(add);
        assert!(m.view().capture.is_some());
        let back = m.click(D::Header(layer_ui::DialogHeaderAction::Back), FormTarget::Activate);
        m.sync(back);
        assert!(m.view().capture.is_none(), "keys no longer go to a hidden recorder");
    }

    #[test]
    fn s13_a_changed_shortcut_row_resets_from_the_list() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let category = m.view().shortcut_page.categories.iter().find(|c| c.id != MODIFIER_SECTION).unwrap().id.clone();
        m.sync([preference(PreferenceAction::ShortcutCategory { id: Some(category) })]);
        let id = m.view().shortcuts.iter().find(|row| row.visible && !row.bindings.is_empty()).unwrap().id.clone();
        m.sync([PreferenceAction::EditShortcut { id: id.clone() }, PreferenceAction::RemoveShortcut { id: id.clone(), index: 0 },
            PreferenceAction::CloseShortcutEditor].map(preference));
        let view = m.view();
        let (group, index) = groups(&view).iter().enumerate().find_map(|(g, (_, rows))| rows.iter().position(|row| row.id == id).map(|i| (g, i))).unwrap();
        assert_eq!(m.click(D::Shortcut(group as u16, index as u16), FormTarget::Reset), [preference(PreferenceAction::ResetShortcut { id })]);
    }

    #[test]
    fn p15_the_phone_page_list_keeps_the_search_button() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, [412.0, 860.0]);
        m.sync([preference(PreferenceAction::PageList)]);
        assert_eq!(m.click(D::Search, FormTarget::Activate), [preference(PreferenceAction::ToggleSearch { open: true })]);
    }
}
