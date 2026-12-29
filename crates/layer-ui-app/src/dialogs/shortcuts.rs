use ctk::{StableTransformPool, TextFieldEvent};
use layer_ui::{
    ActionPickerView, ContextMenu, ContextMenuItem, DialogHeaderAction, DialogPresentation, GESTURE_TRIGGERS, KeyChord, MODIFIER_CAPTURE, MODIFIER_SECTION, ModifierKeyEditor, PenButtonEditor,
    PreferenceAction, PreferencesView, SettingsPage, ShortcutCapture, ShortcutEditor, ShortcutKeyInput, ShortcutRow, TriggerRow, UiAction,
};
use layer_ui_kit::{CapyButton, CapyDialog};
use layer_ui_kit::components::form::{Caption, Form, FormBlock, FormControl, FormEntry, FormHost, FormPart, FormRow, FormSetting, FormStyle, FormTarget, FormToggle, FormValue, ToggleInk};
use layer_ui_kit::components::header::{ids::page_dialog_node, overlays::{PageButton, PageButtonKind, PageDialog, PageHeight, PageSidebar, PaneKind}};

use crate::panel_ctx::scroll_keys::OverlayScroll;
use crate::property_nodes::PropertyTarget;

use super::{Activation, DialogItem as D, add_button, cell, cells, entry, remove_row, row};

fn preference(action: PreferenceAction) -> UiAction { UiAction::Preferences { action } }

pub(super) fn shown(view: &PreferencesView) -> bool { view.page == SettingsPage::Shortcuts && !view.showing_results }

pub(super) fn editor(view: &PreferencesView) -> Option<&ShortcutEditor> { view.shortcut_editor.as_ref().filter(|_| shown(view)) }

fn trigger_page(view: &PreferencesView) -> bool { matches!(view.page, SettingsPage::Touch | SettingsPage::Input) && !view.showing_results }

pub(super) fn picker(view: &PreferencesView) -> Option<&ActionPickerView> {
    view.shortcut_page.picker.as_ref().filter(|_| shown(view) || trigger_page(view))
}

fn pen(view: &PreferencesView) -> Option<&PenButtonEditor> { view.pen_button_editor.as_ref().filter(|_| view.page == SettingsPage::Input && !view.showing_results) }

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

pub(super) fn has_trigger_rows(view: &PreferencesView, section: &str) -> bool {
    trigger_page(view) && trigger_groups(view).iter().any(|(title, rows)| *title == section && !rows.is_empty())
}

pub(super) fn trigger_rows<'a>(view: &'a PreferencesView, section: &str, blocks: &mut Vec<FormBlock<'a, D>>) {
    if !trigger_page(view) { return; }
    for (index, (_, rows)) in trigger_groups(view).into_iter().enumerate().filter(|(_, (title, _))| *title == section) {
        blocks.extend(rows.into_iter().enumerate().map(|(row, trigger)| FormBlock::Row(FormRow {
            id: D::Trigger(index as u16, row as u16), label: &trigger.label, description: &trigger.detail,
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

fn modifier_capture(view: &PreferencesView) -> Option<&ShortcutCapture> { view.capture.as_ref().filter(|capture| shown(view) && capture.id == MODIFIER_CAPTURE) }

pub(super) fn title(view: &PreferencesView) -> Option<&str> {
    picker(view).map(|picker| picker.title.as_str()).or_else(|| editor(view).map(|editor| editor.label.as_str()))
        .or_else(|| details(view).then_some(view.keymap.title.as_str())).or_else(|| modifier_capture(view).map(|capture| capture.label.as_str()))
}

pub(super) fn back(view: &PreferencesView) -> Option<PreferenceAction> {
    if picker(view).is_some() { Some(PreferenceAction::CloseActionPicker) }
    else if editor(view).is_some() { Some(PreferenceAction::CloseShortcutEditor) }
    else if details(view) { Some(PreferenceAction::KeymapDetails { open: false }) }
    else if modifier_capture(view).is_some() { Some(PreferenceAction::CancelShortcut) } else { None }
}

pub(super) fn field_values(view: &PreferencesView) -> Option<(D, FormValue<'_>)> {
    if let Some(picker) = picker(view) { return Some((D::PickerSearch, FormValue::FocusedSearch(&picker.query))); }
    (shown(view) && view.shortcut_editor.is_none() && view.modifier_editor.is_none()).then(|| (D::ShortcutSearch, FormValue::KeySearch(&view.shortcut_query)))
}

fn visible_modifiers(view: &PreferencesView) -> impl Iterator<Item = &layer_ui::ModifierKeyRow> { view.shortcut_page.modifiers.iter().filter(|m| m.visible) }

fn picker_ids(picker: &ActionPickerView) -> impl Iterator<Item = (Option<u16>, usize, &str)> {
    picker.leading.iter().enumerate().map(|(index, action)| (None, index, action.id.as_str()))
        .chain(picker.sections.iter().enumerate()
            .flat_map(|(section, s)| s.actions.iter().enumerate().map(move |(index, action)| (Some(section as u16), index, action.id.as_str()))))
}

fn groups(view: &PreferencesView) -> Vec<(&str, Vec<&ShortcutRow>)> {
    let page = &view.shortcut_page;
    let mut groups: Vec<(&str, Vec<&ShortcutRow>)> = Vec::new();
    for spec in view.shortcuts.iter().filter(|spec| spec.visible) {
        let title = if page.category.is_some() && !page.filtering { spec.subgroup.as_str() } else {
            page.categories.iter().find(|category| category.id == spec.group).map_or("", |category| &category.label)
        };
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
        (D::ShortcutKeymap, FormTarget::Toggle(_)) => Some(Activation::Menu(ContextMenu { title: copy.keymap_options.to_string(), sections: vec![
            [(&copy.import_menu, PreferenceAction::ChooseKeymapFile), (&copy.export_menu, PreferenceAction::ExportKeymap),
                (&copy.differences, PreferenceAction::KeymapDetails { open: true }), (&copy.reset_all, PreferenceAction::ResetAllShortcuts)]
                .into_iter().map(|(label, action)| ContextMenuItem::command(label.to_string(), preference(action))).collect()] })),
        (D::ShortcutSheetClose, _) => back(view).map(|close| Activation::Action(preference(close))),
        (D::KeymapLink(index), _) => Some(Activation::Effect(ctk::Effect::OpenUri(view.keymap.links.get(usize::from(index))?.url.clone()))),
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
        (D::PromptHeader(DialogHeaderAction::Primary), _) if view.keymap.import.is_some() => action(PreferenceAction::ConfirmKeymapImport),
        (D::PromptHeader(_), _) if view.keymap.import.is_some() => action(PreferenceAction::CancelKeymapImport),
        (D::ShortcutModifier(index), _) => action(PreferenceAction::EditModifierKey { key: visible_modifiers(view).nth(usize::from(index))?.key.clone() }),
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
        (D::PickerNothing, FormTarget::Option(index)) => {
            action(PreferenceAction::ChooseAction { id: picker(view)?.leading.get(index)?.id.clone() })
        }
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
            action(capture.confirm_action())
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

pub(super) fn search_key(item: D, key: &ctk::KeyPress) -> Option<UiAction> {
    let ctk::KeyName { name, latin } = key.name().filter(|_| item == D::ShortcutSearch)?;
    let chord = KeyChord::new(&name, crate::command_modifiers(key.modifiers));
    Some(preference(PreferenceAction::SearchShortcutKey { chord: ShortcutKeyInput { chord, latin } }))
}

pub(super) fn form<'a>(view: &'a PreferencesView, fields: &'a FormHost<D>, open_menu: Option<D>) -> Option<Form<'a, D>> {
    if let Some(editor) = pen(view) { return Some(pen_form(view, editor)); }
    if !shown(view) { return None; }
    if let Some(editor) = modifier(view) { return Some(modifier_form(view, editor)); }
    Some(page_form(view, fields, open_menu))
}

pub(super) fn sheet<'a>(
    view: &'a PreferencesView, fields: &'a FormHost<D>, presentation: DialogPresentation, pool: &'a StableTransformPool<PropertyTarget>, scrollbars: &'a ctk::ScrollbarReveal,
) -> Option<PageDialog<'a, D, PropertyTarget>> {
    let (intent, form, height) = if let Some(picker) = picker(view) { (picker.dialog, picker_form(view, picker), PageHeight::Natural) }
        else if let Some(editor) = editor(view) { (editor.dialog, editor_form(view, editor), PageHeight::Content) }
        else if details(view) { (view.keymap.dialog, details_form(view), PageHeight::Natural) }
        else {
            let capture = modifier_capture(view)?;
            let mut blocks = vec![FormBlock::Lead(&view.shortcut_copy.press_hold_key)];
            capture_blocks(view, capture, &mut blocks);
            (view.dialog, Form { blocks }, PageHeight::Content)
        };
    let side = picker(view).map(|picker| PageSidebar { kind: PaneKind::TopBar, title: "", start: None, bar: None, form: picker_search(view, picker, fields) });
    let title = title(view)?;
    let close = PageButton { item: FormPart { item: D::ShortcutSheetClose, target: FormTarget::Activate }, label: &view.close_label, icon: None,
        kind: PageButtonKind::Close, class: CapyButton::Standard, enabled: true };
    let layer = page_dialog_node(1);
    Some(PageDialog {
        class: CapyDialog::Modal, name: title, title, subtitle: None, intent, natural: layer_ui::SHORTCUT_SHEET_SIZE, presentation,
        start: None, end: Some(close), footer: Default::default(), height, side,
        form, style: FormStyle::Preferences,
        scroll: fields.layer_scroll(), pool, scroll_key: PropertyTarget::Scroll(OverlayScroll::ShortcutSheet.key()), slider_key: PropertyTarget::FormSlider, scrollbars,
        page: ctk::DialogPage { key: ctk::hash_key(("shortcut-sheet", title)), direction: std::cmp::Ordering::Equal,
            transform: pool.id_for(PropertyTarget::DialogPage(layer)) }, stack: None,
    })
}

fn label<'a>(view: &'a PreferencesView, spec: &'a ShortcutRow) -> &'a str {
    if spec.shortcut.is_empty() && spec.modified { &view.shortcut_copy.disabled } else { &spec.shortcut }
}

fn page_form<'a>(view: &'a PreferencesView, fields: &'a FormHost<D>, open_menu: Option<D>) -> Form<'a, D> {
    let (page, copy) = (&view.shortcut_page, &view.shortcut_copy);
    let mut blocks = Vec::new();
    if page.category.is_none() {
        let preset = view.keymap.presets.iter().find(|p| p.id == view.keymap.selected).map_or("", |p| p.title.as_str());
        blocks.push(FormBlock::Heading(&copy.keymap));
        blocks.push(FormBlock::Setting(FormSetting {
            row: FormRow { id: D::ShortcutKeymap, label: &copy.preset, description: if view.keymap.outdated { &copy.updated } else { "" },
                control: FormControl::Menu(preset), enabled: true },
            eye: None,
            reset: None,
            toggles: vec![FormToggle { icon: "layer-more-symbolic", label: &copy.keymap_options, on: None, enabled: true, ink: ToggleInk::Menu(open_menu == Some(D::ShortcutKeymap)) }],
        }));
        blocks.push(FormBlock::Heading(&copy.title));
        let context = page.contexts.iter().find(|c| c.category == page.context).map_or("", |c| c.label.as_str());
        let show = page.shows.iter().find(|c| c.show == page.show).map_or("", |c| c.label.as_str());
        blocks.push(cells(vec![
            cell(D::ShortcutSearch, "", FormControl::Field { field: fields.field(D::ShortcutSearch), placeholder: &copy.search_or_press, unit: "", steps: false },
                Caption::Hidden, 1.0),
            cell(D::ShortcutContext, &copy.tool_shortcuts, FormControl::Menu(context), Caption::Hidden, 0.0),
            cell(D::ShortcutShow, &copy.choose_actions, FormControl::Menu(show), Caption::Hidden, 0.0),
        ]));
    }
    if let Some(empty) = &page.empty {
        blocks.push(FormBlock::Heading(&empty.title));
        blocks.push(FormBlock::Note(&empty.description));
    } else if page.category.as_deref() == Some(MODIFIER_SECTION) {
        blocks.push(FormBlock::Note(&copy.hold_key_help));
        blocks.extend(modifier_list(view));
        blocks.push(row(D::AddModifier, "", add_button(&copy.add_modifier)));
    } else if page.category.is_some() || page.filtering {
        if page.filtering && visible_modifiers(view).next().is_some() {
            blocks.extend(page.categories.iter().find(|c| c.id == MODIFIER_SECTION).map(|c| FormBlock::Heading(&c.label)));
            blocks.extend(modifier_list(view));
        }
        for (index, (title, rows)) in groups(view).into_iter().enumerate() {
            if !title.is_empty() { blocks.push(FormBlock::Heading(title)); }
            blocks.extend(rows.into_iter().enumerate().map(|(row, spec)| FormBlock::Setting(FormSetting {
                row: FormRow {
                    id: D::Shortcut(index as u16, row as u16), label: &spec.label, description: &spec.subtitle,
                    control: FormControl::Detail { value: label(view, spec), next: false }, enabled: true,
                },
                eye: None,
                reset: spec.modified.then_some(&*copy.reset_default),
                toggles: Vec::new(),
            })));
        }
    } else {
        blocks.push(FormBlock::Links { id: D::ShortcutCategories, entries: page.categories.iter().map(|category| FormEntry {
            detail: &category.count_label, ..entry(&category.label)
        }).collect() });
    }
    Form { blocks }
}

pub(super) fn import_prompt<'a>(
    view: &'a PreferencesView, fields: &'a FormHost<D>, presentation: DialogPresentation, pool: &'a StableTransformPool<PropertyTarget>, scrollbars: &'a ctk::ScrollbarReveal,
) -> Option<PageDialog<'a, D, PropertyTarget>> {
    let preview = view.keymap.import.as_ref().filter(|_| shown(view))?;
    let intent = view.keymap.import_dialog;
    let header = intent.header(false);
    let button = |action: DialogHeaderAction| {
        let (label, class) = match action {
            DialogHeaderAction::Primary => (&*preview.import_label, CapyButton::Accent),
            _ => (&*preview.cancel_label, CapyButton::Standard),
        };
        PageButton { item: FormPart { item: D::PromptHeader(action), target: FormTarget::Activate }, label, icon: None, kind: PageButtonKind::Text, class, enabled: true }
    };
    let layer = page_dialog_node(1);
    Some(PageDialog {
        class: CapyDialog::Modal, name: &preview.heading, title: &preview.heading, subtitle: None, intent, natural: [0.0; 2], presentation,
        start: header.start.map(button), end: header.end.map(button), footer: Default::default(), height: Default::default(), side: None,
        form: Form { blocks: vec![FormBlock::Note(&preview.body)] }, style: FormStyle::Compact,
        scroll: fields.layer_scroll(), pool, scroll_key: PropertyTarget::Scroll(OverlayScroll::KeymapImport.key()), slider_key: PropertyTarget::FormSlider, scrollbars,
        page: ctk::DialogPage { key: ctk::hash_key(("keymap-import", &preview.title)), direction: std::cmp::Ordering::Equal,
            transform: pool.id_for(PropertyTarget::DialogPage(layer)) }, stack: None,
    })
}

fn modifier_list(view: &PreferencesView) -> impl Iterator<Item = FormBlock<'_, D>> {
    visible_modifiers(view).enumerate().map(|(index, m)| FormBlock::Row(FormRow {
        id: D::ShortcutModifier(index as u16), label: &m.label, description: &m.detail,
        control: FormControl::Detail { value: &m.action, next: true }, enabled: true,
    }))
}

fn caption<'a>(id: D, text: &'a str, modified: bool, copy: &'a layer_ui::ShortcutCopy) -> FormBlock<'a, D> {
    if modified { FormBlock::Caption { id, text, reset: &copy.reset_default } } else { FormBlock::Note(text) }
}

fn editor_form<'a>(view: &'a PreferencesView, editor: &'a ShortcutEditor) -> Form<'a, D> {
    let copy = &view.shortcut_copy;
    let mut blocks = vec![FormBlock::Lead(&editor.description), caption(D::ResetShortcut, &editor.caption, editor.modified, copy)];
    for (index, binding) in editor.bindings.iter().enumerate() {
        blocks.push(remove_row(D::ShortcutBinding(index as u8), binding, &copy.remove_shortcut));
    }
    match view.capture.as_ref().filter(|capture| capture.id == editor.id) {
        Some(capture) => capture_blocks(view, capture, &mut blocks),
        None => {
            if editor.can_add { blocks.push(row(D::AddShortcut, "", add_button(&copy.add_shortcut))); }
            blocks.extend(view.error.as_deref().map(FormBlock::Error));
        }
    }
    if !editor.gestures.is_empty() {
        blocks.push(FormBlock::Heading(&copy.pen_touch));
        blocks.push(FormBlock::Note(&copy.pen_page_help));
        blocks.push(FormBlock::Choices { id: D::EditorGestures, entries: editor.gestures.iter().map(|gesture| entry(gesture)).collect() });
    }
    Form { blocks }
}

pub(super) fn capture_blocks<'a>(view: &'a PreferencesView, capture: &'a ShortcutCapture, blocks: &mut Vec<FormBlock<'a, D>>) {
    let copy = &view.shortcut_copy;
    let prompt = FormEntry { detail: &capture.notice, icon: view.capture_icon.map(layer_ui::ShortcutCaptureIcon::icon_name),
        warning: view.capture_icon == Some(layer_ui::ShortcutCaptureIcon::Warning), ..entry(&capture.shortcut) };
    let confirm = cell(D::ConfirmCapture, copy.confirm(capture), FormControl::Accent(copy.confirm(capture)), Caption::Hidden, 0.0);
    let ready = capture.chord.is_some() && capture.error.is_none();
    blocks.push(cells(vec![cell(D::CaptureShortcut, "", FormControl::Card(prompt), Caption::Hidden, 1.0),
        cell(D::CancelCapture, &copy.cancel, FormControl::Action(&copy.cancel), Caption::Hidden, 0.0),
        layer_ui_kit::components::form::FormCell { row: FormRow { enabled: ready, ..confirm.row }, ..confirm }]));
}

fn details_form(view: &PreferencesView) -> Form<'_, D> {
    let (keymap, copy) = (&view.keymap, &view.shortcut_copy);
    let mut blocks = vec![FormBlock::Note(&keymap.source)];
    blocks.extend(keymap.links.iter().enumerate().map(|(index, link)| FormBlock::Row(FormRow {
        id: D::KeymapLink(index as u8), label: &link.label, description: "", control: FormControl::Next, enabled: true,
    })));
    blocks.push(if keymap.differences.is_empty() {
        FormBlock::Choices { id: D::KeymapDifferences, entries: vec![FormEntry { detail: &copy.defaults_help, ..entry(&copy.no_differences) }] }
    } else {
        FormBlock::Choices { id: D::KeymapDifferences, entries: keymap.differences.iter().map(|difference| FormEntry {
            detail: &difference.note, ..entry(&difference.trigger)
        }).collect() }
    });
    Form { blocks }
}

fn modifier_form<'a>(view: &'a PreferencesView, editor: &'a ModifierKeyEditor) -> Form<'a, D> {
    let copy = &view.shortcut_copy;
    let mut blocks = vec![caption(D::ResetModifier, &editor.summary, editor.modified, copy), row(D::ModifierSame, &copy.same_all_tools, FormControl::Switch(!editor.per_tool))];
    blocks.push(FormBlock::Links { id: D::ModifierActions, entries: editor.actions.iter().map(|action| FormEntry {
        detail: &action.action, ..entry(&action.label)
    }).collect() });
    blocks.push(FormBlock::Break);
    blocks.push(row(D::RemoveModifier, "", FormControl::Button { label: &copy.remove_modifier, icon: Some("user-trash-symbolic"), destructive: true, tip: "" }));
    Form { blocks }
}

fn pen_form<'a>(view: &'a PreferencesView, editor: &'a PenButtonEditor) -> Form<'a, D> {
    let copy = &view.shortcut_copy;
    let mut blocks = vec![caption(D::ResetPen, &copy.pen_action_help, editor.modified, copy), row(D::PenSame, &copy.same_all_tools, FormControl::Switch(!editor.per_tool))];
    blocks.push(FormBlock::Links { id: D::PenActions, entries: editor.actions.iter().map(|action| FormEntry {
        detail: &action.action, ..entry(&action.label)
    }).collect() });
    Form { blocks }
}

fn picker_search<'a>(view: &'a PreferencesView, picker: &'a ActionPickerView, fields: &'a FormHost<D>) -> Form<'a, D> {
    let copy = &view.shortcut_copy;
    let search = cell(D::PickerSearch, "", FormControl::Field { field: fields.field(D::PickerSearch), placeholder: &copy.search_actions, unit: "", steps: false },
        Caption::Hidden, 1.0);
    let reset = picker.modified.then(|| cell(D::PickerReset, "", FormControl::Icon { icon: "edit-undo-symbolic", label: &copy.reset_default }, Caption::Hidden, 0.0));
    let mut blocks = Vec::new();
    if !picker.description.is_empty() {
        blocks.push(FormBlock::Lead(&picker.description));
    }
    blocks.push(cells(std::iter::once(search).chain(reset).collect()));
    Form { blocks }
}

fn picker_form<'a>(view: &'a PreferencesView, picker: &'a ActionPickerView) -> Form<'a, D> {
    let copy = &view.shortcut_copy;
    let mut blocks = Vec::new();
    if !picker.leading.is_empty() {
        blocks.push(FormBlock::Picks {
            id: D::PickerNothing,
            entries: picker.leading.iter().map(|a| FormEntry { selected: a.selected, ..entry(&a.label) }).collect(),
        });
    }
    if picker.is_empty() {
        blocks.push(FormBlock::Heading(&copy.no_results));
        blocks.push(FormBlock::Note(&copy.search_help));
    }
    for (index, section) in picker.sections.iter().enumerate() {
        blocks.push(FormBlock::Heading(&section.title));
        blocks.push(FormBlock::Picks { id: D::PickerSection(index as u16), entries: section.actions.iter().map(|action| FormEntry {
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
            m.settle();
            m
        }
        fn settle(&mut self) {
            self.t += 600_000_000;
            let _ = self.host.build_scene(self.viewport, 1.0, Some(true), self.t);
        }
        fn sync(&mut self, actions: impl IntoIterator<Item = UiAction>) {
            for action in actions { self.session.dispatch(action).unwrap(); }
            self.t += 1_000_000;
            self.host.update_snapshot(Arc::new(snapshot_of(&mut self.session)), self.t);
            let _ = self.host.build_scene(self.viewport, 1.0, Some(true), self.t);
        }
        fn view(&mut self) -> PreferencesView { snapshot_of(&mut self.session).preferences.as_ref().clone().unwrap() }
        fn sheet(&self) -> ctk_scene::Rect {
            let layout = self.host.latest_layout();
            layout.hits.iter().filter_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part| (*part == OverlayPart::DialogCard).then_some(*rect)).flatten())
                .min_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height))).expect("a sheet card")
        }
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
        assert!(m.click(D::ShortcutKeymap, FormTarget::Toggle(0)).is_empty());
        let menu: Vec<_> = m.host.active_menu_popup().expect("the keymap options menu").items.iter().filter_map(|item| item.action.clone()).collect();
        assert_eq!(menu, [PreferenceAction::ChooseKeymapFile, PreferenceAction::ExportKeymap, PreferenceAction::KeymapDetails { open: true },
            PreferenceAction::ResetAllShortcuts].map(preference), "S-9: keymap actions sit in the preset row's options menu");
        let _ = m.host.key_event(&KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() }, m.t + 5);
        assert!(m.host.active_menu_popup().is_none());
        m.sync([preference(PreferenceAction::KeymapDetails { open: true })]);
        assert!(m.hit(D::KeymapDifferences, FormTarget::Option(0)).is_some(), "the keymap differences sheet lists its rows");
        let back = m.click(D::ShortcutSheetClose, FormTarget::Activate);
        assert_eq!(back, [preference(PreferenceAction::KeymapDetails { open: false })], "SE-1: keymap details is a sheet that closes itself");
        m.sync(back);
        let category = m.click(D::ShortcutCategories, FormTarget::Option(1));
        assert!(matches!(&category[..], [UiAction::Preferences { action: PreferenceAction::ShortcutCategory { id: Some(_) } }]));
        m.sync(category);
        m.settle();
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
        let view = m.view();
        assert!(form(&view, &FormHost::default(), None).is_some_and(|page| page.blocks.iter().any(|block| matches!(block, FormBlock::Setting(_)))),
            "SE-1: the shortcut list stays under the editor sheet");
        let back = m.click(D::ShortcutSheetClose, FormTarget::Activate);
        assert!(matches!(&back[..], [UiAction::Preferences { action: PreferenceAction::CloseShortcutEditor }]));
    }

    #[test]
    fn a_category_press_released_after_moving_away_activates_nothing() {
        let mut m = Mounted { session: test_session_for_viewport(Platform::Gtk, [1400, 900]), host: WorkspaceHost::new(), t: 0, viewport: [1400.0, 900.0] };
        m.sync([UiAction::OpenSettings { page: SettingsPage::Shortcuts }]);
        let row = m.hit(D::ShortcutCategories, FormTarget::Option(1)).unwrap();
        let center = [row.x + row.width * 0.5, row.y + row.height * 0.5];
        let mut drift_actions: Vec<UiAction> = Vec::new();
        let on_row = [center[0] + 12.0, center[1]];
        for (phase, at) in [(ContactPhase::Down, center), (ContactPhase::Move, on_row), (ContactPhase::Up, on_row)] {
            m.t += 1_000_000;
            drift_actions.extend(m.host.pointer_event(phase, PointerButton::Primary, at, VIEWPORT, m.t).into_ui_actions());
        }
        assert!(!drift_actions.is_empty(), "a press drifting inside the row still activates");
        for (label, release) in [("far away", [center[0] + 400.0, center[1]]), ("past the expanded row bounds", [row.max_x() + 12.0, center[1]])] {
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
        m.settle();
        let edit = m.click(D::ShortcutModifier(0), FormTarget::Activate);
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
        let snap = snapshot_of(&mut m.session);
        let view = m.view();
        let fields = FormHost::default();
        let form = super::super::preferences_form(&snap, &view, &fields, None, None);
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
        m.settle();
        let pick = m.click(D::PenActions, FormTarget::Option(0));
        assert!(matches!(&pick[..], [UiAction::Preferences { action: PreferenceAction::OpenPenButtonPicker { trigger: t, .. } }] if *t == trigger));
        m.sync(pick);
        assert!(m.view().shortcut_page.picker.is_some(), "the pen button picker opens on the Input page");
        let back = m.click(D::ShortcutSheetClose, FormTarget::Activate);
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
        let edit = m.click(D::ShortcutModifier(0), FormTarget::Activate);
        assert!(matches!(&edit[..], [UiAction::Preferences { action: PreferenceAction::EditModifierKey { .. } }]), "{edit:?}");
    }

    #[test]
    fn s3_the_modifier_page_keeps_add_and_the_recorder_with_no_modifier_keys() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let removals: Vec<_> = m.view().shortcut_page.modifiers.iter().map(|row| preference(PreferenceAction::RemoveModifierKey { key: row.key.clone() })).collect();
        m.sync(removals.into_iter().chain([modifier_category()]));
        m.settle();
        assert!(m.view().shortcut_page.modifiers.is_empty());
        let add = m.click(D::AddModifier, FormTarget::Activate);
        assert_eq!(add, [preference(PreferenceAction::AddModifierKey)]);
        m.sync(add);
        assert!(m.hit(D::CancelCapture, FormTarget::Activate).is_some(), "the recorder shows");
        let view = m.view();
        let capture = view.capture.as_ref().unwrap();
        assert_eq!(title(&view), Some(capture.label.as_str()), "SE-10: the modifier capture is its own sheet titled by the key");
        assert!(!form(&view, &FormHost::default(), None).unwrap().blocks.iter().any(|block| matches!(block, FormBlock::Row(FormRow { id: D::CaptureShortcut, .. }))),
            "the recorder is not inline on the modifier page");
        assert_eq!(m.click(D::ShortcutSheetClose, FormTarget::Activate), [preference(PreferenceAction::CancelShortcut)]);
    }

    #[test]
    fn d2_the_tool_and_action_filters_are_standalone_dropdown_buttons_as_in_gtk() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let view = m.view();
        let page = &view.shortcut_page;
        let theme = layer_ui_kit::CapyTheme::light_default();
        for (item, label) in [(D::ShortcutContext, page.contexts.iter().find(|c| c.category == page.context).unwrap().label.as_str()),
            (D::ShortcutShow, page.shows.iter().find(|c| c.show == page.show).unwrap().label.as_str())] {
            let rect = m.hit(item, FormTarget::Activate).unwrap();
            let button = theme.menu_button_natural_width(layer_ui_kit::CapyMenuButton::AlertChoice, ctk::SurfaceTone::Opaque, false, theme.metrics.form.field_height,
                |style| ctk::with_shared_measurer(|text| text.measure_simple(label, style.size, style.weight, None).width.ceil()));
            assert!((rect.width - button).abs() <= 1.0, "{item:?} is a dropdown button {button} wide, not {}", rect.width);
        }
    }

    #[test]
    fn d3_a_search_with_text_clears_from_the_icon_at_its_end() {
        use ctk::TextInputCatalog;
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        m.sync([preference(PreferenceAction::SearchShortcuts { query: "Undo".into() })]);
        let field = m.hit(D::ShortcutSearch, FormTarget::Field).unwrap();
        let style = layer_ui_kit::CapyTheme::light_default().text_input_style(layer_ui_kit::CapyTextInput::Page, ctk::TextFieldKind::Search,
            ctk::SurfaceTone::Opaque, ctk::Interaction::FOCUSED);
        let (_, size) = style.clear.expect("search fields have a clear icon");
        let icon = [field.max_x() - style.pad_x - size * 0.5, field.y + field.height * 0.5];
        let press = |m: &mut Mounted, at: [f32; 2]| {
            m.t += 1_000;
            let mut actions: Vec<_> = m.host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, m.viewport, m.t).into_ui_actions().collect();
            actions.extend(m.host.pointer_event(ContactPhase::Up, PointerButton::Primary, at, m.viewport, m.t + 1).into_ui_actions());
            actions
        };
        assert!(press(&mut m, [field.x + 60.0, icon[1]]).is_empty(), "a press on the text places the caret and edits nothing");
        assert_eq!(press(&mut m, icon), [preference(PreferenceAction::SearchShortcuts { query: String::new() })]);
    }

    #[test]
    fn d6_the_header_raises_a_shade_once_the_page_scrolls_under_it() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let raised = |m: &mut Mounted| {
            m.t += 1_000_000;
            let built = m.host.build_scene(m.viewport, 1.0, Some(true), m.t);
            built.scene.display_list.commands.iter().any(|cmd| matches!(cmd,
                ctk_scene::DrawCmd::ShadowSdf { offset: [0.0, 2.0], blur_radius: 4.0, spread: 0.0, .. }))
        };
        assert!(!raised(&mut m), "a page at its top has a flat header");
        let card = m.sheet();
        m.t += 1_000;
        let _ = m.host.scroll_event([card.x + card.width * 0.6, card.y + card.height * 0.6], [0.0, 200.0], m.t);
        assert!(raised(&mut m), "scrolled content passes under a raised header, as libadwaita's toolbar view shows");
    }

    #[test]
    fn settings_header_edge_rule_and_shadow_track_zero_crossings_without_forced_builds() {
        for dark in [false, true] {
            let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
            let build = |m: &mut Mounted| {
                m.t += 1_000_000;
                m.host.build_scene(m.viewport, 1.0, Some(dark), m.t)
            };
            let inspect = |built: &crate::BuiltScene, body: ctk_scene::Rect| {
                let mut rule_idx = None;
                let mut shadow_idx = None;
                let mut has_flat_shadow = false;
                let mut last_body_text = None;
                for (i, cmd) in built.scene.display_list.commands.iter().enumerate() {
                    match cmd {
                        ctk_scene::DrawCmd::TextRun(run) => {
                            if let Some(clip) = run.clip.and_then(|id| built.scene.clips.get(id))
                                && (clip.rect.y - body.y).abs() < 1.0
                                && (clip.rect.x - body.x).abs() < 1.0
                            {
                                last_body_text = Some(i);
                            }
                        }
                        ctk_scene::DrawCmd::QuadSdf { rect, fill, border_width, .. }
                            if *border_width == 0.0
                                && (rect.y - body.y).abs() < 0.5
                                && (rect.height - 1.0).abs() < 0.5
                                && (rect.width - body.width).abs() < 1.0
                                && fill[3] >= 0.999 =>
                        {
                            rule_idx = Some(i);
                        }
                        ctk_scene::DrawCmd::ShadowSdf { offset: [0.0, 1.0], blur_radius: 0.0, spread: 0.0, .. } => {
                            has_flat_shadow = true;
                        }
                        ctk_scene::DrawCmd::ShadowSdf { offset: [0.0, 2.0], blur_radius: 4.0, spread: 0.0, clip, .. } => {
                            let clip_rect = built.scene.clips.get(clip.expect("shadow clip id")).expect("shadow clip").rect;
                            assert!(clip_rect.y >= body.y + 0.9, "dark={dark}: shadow must clip below the 1 px solid rule ({} vs {})", clip_rect.y, body.y);
                            shadow_idx = Some(i);
                        }
                        _ => {}
                    }
                }
                assert!(!has_flat_shadow, "dark={dark}: translucent 1 px shadow must be replaced by a solid rule");
                (rule_idx, shadow_idx, last_body_text)
            };

            let mut built = build(&mut m);
            let card = m.sheet();
            let target = m.host.direct_scroll_targets().into_iter()
                .find(|t| {
                    t.max_scroll_y > 100.0
                        && t.viewport_rect.x >= card.x - 1.0
                        && t.viewport_rect.max_x() <= card.max_x() + 1.0
                        && t.viewport_rect.y >= card.y - 1.0
                        && t.viewport_rect.max_y() <= card.max_y() + 1.0
                })
                .expect("settings scroll target");
            let body = target.viewport_rect;
            let pt = [body.x + body.width * 0.5, body.y + body.height * 0.5];
            assert_eq!(inspect(&built, body).0, None, "dark={dark}: no rule at offset 0");
            assert_eq!(inspect(&built, body).1, None, "dark={dark}: no shadow at offset 0");

            m.t += 1_000_000;
            let down12 = m.host.scroll_event(pt, [0.0, 12.0], m.t);
            assert!(down12.needs_rebuild, "dark={dark}: 0 -> 12 must trigger rebuild without forced build");
            built = build(&mut m);
            let (rule, shadow, text) = inspect(&built, body);
            assert!(rule.is_some() && shadow.is_some(), "dark={dark}: 0 -> 12 shows solid rule and separate shadow");
            assert!(rule.unwrap() > text.unwrap_or(0), "dark={dark}: solid rule paints after scrolled body text");

            m.t += 1_000_000;
            let down24 = m.host.scroll_event(pt, [0.0, 12.0], m.t);
            assert!(!down24.needs_rebuild, "dark={dark}: 12 -> 24 stays positive below threshold without extra rebuild");

            m.t += 1_000_000;
            let back0 = m.host.scroll_event(pt, [0.0, -24.0], m.t);
            assert!(back0.needs_rebuild, "dark={dark}: 24 -> 0 must trigger rebuild without forced build");
            built = build(&mut m);
            assert_eq!(inspect(&built, body).0, None, "dark={dark}: 12 -> 0 clears solid rule");
            assert_eq!(inspect(&built, body).1, None, "dark={dark}: 12 -> 0 clears shadow");

            m.t += 1_000_000;
            let _ = m.host.dispatch_pointer(ctk::PointerEvent::touch(1, ctk::PointerPhase::Down, pt, m.viewport, m.t));
            let mut drag_rebuilt = false;
            for step in 1..=3 {
                m.t += 8_000_000;
                let mv = m.host.dispatch_pointer(ctk::PointerEvent::touch(1, ctk::PointerPhase::Move, [pt[0], pt[1] - step as f32 * 8.0], m.viewport, m.t));
                if mv.needs_rebuild {
                    drag_rebuilt = true;
                    built = build(&mut m);
                }
            }
            assert!(drag_rebuilt, "dark={dark}: touch drag past zero must trigger rebuild via show_held");
            assert!(inspect(&built, body).0.is_some(), "dark={dark}: touch drag shows solid rule");
            let mut drag_back_rebuilt = false;
            for step in (0..=2).rev() {
                m.t += 8_000_000;
                let mv = m.host.dispatch_pointer(ctk::PointerEvent::touch(1, ctk::PointerPhase::Move, [pt[0], pt[1] - step as f32 * 8.0], m.viewport, m.t));
                if mv.needs_rebuild {
                    drag_back_rebuilt = true;
                    built = build(&mut m);
                }
            }
            assert!(drag_back_rebuilt, "dark={dark}: touch drag back to zero must trigger rebuild via show_held");
            assert_eq!(inspect(&built, body).0, None, "dark={dark}: touch drag back to zero clears solid rule");
            m.t += 8_000_000;
            let up = m.host.dispatch_pointer(ctk::PointerEvent::touch(1, ctk::PointerPhase::Up, pt, m.viewport, m.t));
            if up.needs_rebuild { let _ = build(&mut m); }

            m.t += 20_000_000;
            let big = m.host.scroll_event(pt, [0.0, 180.0], m.t);
            assert!(big.needs_rebuild, "dark={dark}: large scroll must trigger rebuild");
            built = build(&mut m);
            let (rule, shadow, text) = inspect(&built, body);
            assert!(rule.is_some() && shadow.is_some() && text.is_some(), "dark={dark}: large scroll keeps solid rule and shadow over scrolled text");
            assert!(rule.unwrap() > text.unwrap(), "dark={dark}: solid rule paints above bright scrolled text");

            m.t += 10_000_000;
            let _ = m.host.dispatch_pointer(ctk::PointerEvent::touch(2, ctk::PointerPhase::Down, pt, m.viewport, m.t));
            for step in 1..=3 {
                m.t += 8_000_000;
                let mv = m.host.dispatch_pointer(ctk::PointerEvent::touch(2, ctk::PointerPhase::Move, [pt[0], pt[1] + step as f32 * 45.0], m.viewport, m.t));
                if mv.needs_rebuild { built = build(&mut m); }
            }
            m.t += 8_000_000;
            let up = m.host.dispatch_pointer(ctk::PointerEvent::touch(2, ctk::PointerPhase::Up, [pt[0], pt[1] + 150.0], m.viewport, m.t));
            let fling = up.ops.iter().find_map(|op| match op {
                crate::AppOutputOp::Effect(ctk::Effect::StartFling(f)) => Some(*f),
                _ => None,
            });
            if up.needs_rebuild { built = build(&mut m); }
            if let Some(fling) = fling {
                let mut motion = ctk::CompositorMotionState::new();
                motion.start_scroll_fling(fling);
                let mut scene = built.scene.clone();
                let mut crossed = false;
                for _ in 0..240 {
                    m.t += 16_000_000;
                    let step = motion.apply_and_step(m.t, &mut scene);
                    for (key, offset_y) in step.scroll_updates {
                        if m.host.sync_scroll_offset(key, offset_y) {
                            built = build(&mut m);
                            scene = built.scene.clone();
                            if offset_y <= 0.0 { crossed = true; }
                        }
                    }
                    if !step.any_active { break; }
                }
                assert!(crossed || inspect(&built, body).0.is_none(), "dark={dark}: fling crossing zero rebuilds without forced build");
            }
            assert_eq!(inspect(&built, body).0, None, "dark={dark}: fling back to zero clears solid rule");
            assert_eq!(inspect(&built, body).1, None, "dark={dark}: fling back to zero clears shadow");
        }
    }

    #[test]
    fn d11_the_action_picker_search_stays_pinned_while_its_list_scrolls() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        m.sync([preference(PreferenceAction::OpenActionPicker { trigger: "touch.tap.2".into() })]);
        m.settle();
        let before = m.hit(D::PickerSearch, FormTarget::Field).expect("the picker search");
        let card = m.sheet();
        assert!(before.width <= layer_ui_kit::CapyTheme::light_default().metrics.form.top_bar_width, "GTK clamps the search bar to 400 px");
        m.t += 1_000;
        let _ = m.host.scroll_event([card.x + card.width * 0.5, card.y + card.height * 0.7], [0.0, 300.0], m.t);
        m.t += 1_000_000;
        let _ = m.host.build_scene(m.viewport, 1.0, Some(true), m.t);
        assert_eq!(m.hit(D::PickerSearch, FormTarget::Field), Some(before), "the search is a top bar, not part of the scrolling list");
        let press = KeyPress { keysym: 'p' as u32, utf8: "p".into(), modifiers: KeyModifiers::default() };
        let typed: Vec<_> = m.host.key_event(&press, m.t + 10).into_ui_actions().collect();
        assert_eq!(typed, [preference(PreferenceAction::SearchActionPicker { query: "p".into() })], "the picker opens with its search focused, as GTK grabs it");
    }

    #[test]
    fn the_category_list_sits_one_group_child_gap_below_the_search_row() {
        let m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let search = m.hit(D::ShortcutSearch, FormTarget::Field).unwrap();
        let first = m.hit(D::ShortcutCategories, FormTarget::Option(0)).unwrap();
        assert_eq!(first.y - search.max_y(), layer_ui_kit::CapyTheme::light_default().metrics.form.sheet_gap, "GTK spaces a preferences group's children 12 px apart");
    }

    #[test]
    fn d5_keymap_options_is_a_plain_menu_button_not_an_unset_toggle() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let label = m.view().shortcut_copy.keymap_options.to_string();
        m.host.set_accessibility_active(true);
        let _ = m.host.build_scene(m.viewport, 1.0, Some(true), m.t + 1);
        let tree = m.host.build_accessibility_tree();
        let (_, node) = tree.nodes.iter().find(|(_, n)| n.label() == Some(label.as_str())).expect("keymap options button");
        assert_eq!((node.role(), node.toggled()), (accesskit::Role::Button, None));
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
    fn s4_a_pressed_shortcut_shows_its_chord_selected_in_the_search_field() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let focus = m.click(D::ShortcutSearch, FormTarget::Field);
        m.sync(focus);
        let typed = |m: &mut Mounted, utf8: &str, ctrl: bool| {
            let press = KeyPress { keysym: utf8.chars().next().unwrap() as u32, utf8: utf8.into(), modifiers: KeyModifiers { ctrl, ..Default::default() } };
            m.t += 1_000;
            let actions: Vec<_> = m.host.key_event(&press, m.t).into_ui_actions().collect();
            m.sync(actions.clone());
            actions
        };
        typed(&mut m, "a", false);
        typed(&mut m, "b", false);
        typed(&mut m, "s", true);
        assert_ne!(m.view().shortcut_query, "ab");
        assert_eq!(typed(&mut m, "x", false), [preference(PreferenceAction::SearchShortcuts { query: "x".into() })],
            "the chord label is selected, so typing replaces it");
    }

    #[test]
    fn s10_s17_the_keymap_row_says_updated_and_search_shares_a_line_with_its_filters() {
        let m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let mut view = snapshot_of(&mut { m }.session).preferences.as_ref().clone().unwrap();
        view.keymap.outdated = true;
        let fields = FormHost::default();
        let form = page_form(&view, &fields, None);
        assert!(form.blocks.iter().any(|block| matches!(block, FormBlock::Setting(FormSetting { row: FormRow { id: D::ShortcutKeymap, description, .. }, toggles, .. })
            if *description == &*view.shortcut_copy.updated && toggles.len() == 1)), "S-10: an outdated preset says Updated beside its options button");
        assert!(form.blocks.iter().any(|block| matches!(block, FormBlock::Inline { cells, .. }
            if cells.iter().map(|cell| (cell.row.id, cell.caption)).eq([(D::ShortcutSearch, Caption::Hidden), (D::ShortcutContext, Caption::Hidden), (D::ShortcutShow, Caption::Hidden)]))),
            "S-17: search, context and show sit on one wrapping line without labels");
    }

    #[test]
    fn s11_a_keymap_import_asks_in_an_alert_over_the_page() {
        let m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let mut view = snapshot_of(&mut { m }.session).preferences.as_ref().clone().unwrap();
        view.keymap.import = Some(layer_ui::keymaps::KeymapImportPreview { title: "Import".into(), heading: "Import keymap?".into(), body: "Adds 2 shortcuts".into(),
            cancel_label: "Cancel".into(), import_label: "Import".into(), added: Vec::new(), changed: Vec::new(), removed: Vec::new(), unavailable: Vec::new() });
        let (fields, pool) = (FormHost::default(), ctk::StableTransformPool::default());
        assert!(!page_form(&view, &fields, None).blocks.iter().any(|block| matches!(block, FormBlock::Note(text) if *text == "Adds 2 shortcuts")));
        let scrollbars = ctk::ScrollbarReveal::default();
        let prompt = import_prompt(&view, &fields, layer_ui::DialogPresentation::Floating(layer_ui::Bounds { x: 0.0, y: 0.0, width: VIEWPORT[0], height: VIEWPORT[1] }), &pool, &scrollbars).expect("an alert layer");
        assert_eq!((prompt.title, prompt.end.map(|end| end.label)), ("Import keymap?", Some("Import")));
        assert_eq!(activate(&view, D::PromptHeader(DialogHeaderAction::Primary), FormTarget::Activate).map(|a| matches!(a,
            Activation::Action(UiAction::Preferences { action: PreferenceAction::ConfirmKeymapImport }))), Some(true));
    }

    #[test]
    fn s12_the_modifier_page_explains_holding_a_key() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        m.sync([modifier_category()]);
        let view = m.view();
        let fields = FormHost::default();
        assert!(page_form(&view, &fields, None).blocks.iter().any(|block| matches!(block, FormBlock::Note(text) if *text == &*view.shortcut_copy.hold_key_help)));
    }

    #[test]
    fn s8_back_while_recording_a_modifier_key_ends_the_recording() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        m.sync([modifier_category()]);
        m.settle();
        let add = m.click(D::AddModifier, FormTarget::Activate);
        m.sync(add);
        assert!(m.view().capture.is_some());
        let back = m.view().navigation.back.clone().expect("the category page goes back");
        m.sync([preference(back)]);
        assert!(m.view().capture.is_none(), "keys no longer go to a hidden recorder");
    }

    #[test]
    fn shortcut_search_headings_follow_the_language() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        assert!(m.session.set_localization(layer_ui::Localizer::shared(layer_ui::UiLanguage::German)));
        m.sync([preference(PreferenceAction::SearchShortcuts { query: "ansicht vertikal".into() })]);
        let (view, fields) = (m.view(), FormHost::default());
        let form = page_form(&view, &fields, None);
        let first = form.blocks.iter().position(|block| matches!(block, FormBlock::Setting(FormSetting { row: FormRow { id: D::Shortcut(..), .. }, .. }))).unwrap();
        assert!(matches!(form.blocks[first - 1], FormBlock::Heading("Ansicht")));
    }

    #[test]
    fn s13_a_changed_shortcut_row_resets_from_the_list() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let category = m.view().shortcut_page.categories.iter().find(|c| c.id != MODIFIER_SECTION).unwrap().id.clone();
        m.sync([preference(PreferenceAction::ShortcutCategory { id: Some(category) })]);
        m.settle();
        let id = m.view().shortcuts.iter().find(|row| row.visible && !row.bindings.is_empty()).unwrap().id.clone();
        m.sync([PreferenceAction::EditShortcut { id: id.clone() }, PreferenceAction::RemoveShortcut { id: id.clone(), index: 0 },
            PreferenceAction::CloseShortcutEditor].map(preference));
        let view = m.view();
        let (group, index) = groups(&view).iter().enumerate().find_map(|(g, (_, rows))| rows.iter().position(|row| row.id == id).map(|i| (g, i))).unwrap();
        assert_eq!(m.click(D::Shortcut(group as u16, index as u16), FormTarget::Reset), [preference(PreferenceAction::ResetShortcut { id })]);
    }

    #[test]
    fn refused_list_reset_opens_action_editor_and_shows_reason() {
        let undo_id = layer_ui::CommandId::Undo.shortcut_id();
        let redo_id = layer_ui::CommandId::Redo.shortcut_id();

        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let undo_key = KeyChord::new("z", layer_ui::Modifiers { command: true, ..Default::default() });
        m.sync([UiAction::QuickMenu {
            action: layer_ui::QuickMenuAction::AddOpener {
                menu: layer_ui::STARTER_QUICK_MENU_ID,
                opener: layer_ui::QuickMenuOpener::Key { chord: undo_key.clone() },
                replace: true,
            },
        }]);
        m.sync([preference(PreferenceAction::SearchShortcuts { query: "Undo".into() })]);
        let view = m.view();
        assert!(view.shortcut_editor.is_none());
        let (group, index) = groups(&view).iter().enumerate()
            .find_map(|(g, (_, rows))| rows.iter().position(|row| row.id == undo_id).map(|i| (g, i)))
            .expect("Undo row in search results");
        let reset = m.click(D::Shortcut(group as u16, index as u16), FormTarget::Reset);
        m.sync(reset);
        let view = m.view();
        let ed = view.shortcut_editor.as_ref().expect("refused list reset opens Undo editor");
        assert_eq!(ed.id, undo_id);
        let form = editor_form(&view, ed);
        assert!(
            form.blocks.iter().any(|b| matches!(b, FormBlock::Error(msg) if msg.contains("Essentials"))),
            "Undo editor shows Quick Menu refusal reason: {:?}",
            view.error
        );

        let mut m2 = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        m2.sync([
            preference(PreferenceAction::BeginShortcut { id: redo_id.clone() }),
            preference(PreferenceAction::RecordShortcut { chord: undo_key }),
        ]);
        let confirm = m2.view().capture.as_ref().unwrap().confirm_action();
        m2.sync([
            preference(confirm),
            preference(PreferenceAction::CloseShortcutEditor),
            preference(PreferenceAction::SearchShortcuts { query: "Undo".into() }),
        ]);
        let view2 = m2.view();
        assert!(view2.shortcut_editor.is_none());
        let (g2, i2) = groups(&view2).iter().enumerate()
            .find_map(|(g, (_, rows))| rows.iter().position(|row| row.id == undo_id).map(|i| (g, i)))
            .expect("Undo row in search results");
        let reset2 = m2.click(D::Shortcut(g2 as u16, i2 as u16), FormTarget::Reset);
        m2.sync(reset2);
        let view2 = m2.view();
        let ed2 = view2.shortcut_editor.as_ref().expect("refused list reset opens Undo editor for ordinary conflict");
        assert_eq!(ed2.id, undo_id);
        let form2 = editor_form(&view2, ed2);
        assert!(
            form2.blocks.iter().any(|b| matches!(b, FormBlock::Error(msg) if msg.contains("Redo"))),
            "Undo editor shows Redo refusal reason: {:?}",
            view2.error
        );
    }

    #[test]
    fn s12_rows_show_their_scope_and_an_empty_picker_says_nothing_matches() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let row = m.view().shortcuts.iter().find(|row| !row.scope_caption.is_empty()).expect("a scoped shortcut").clone();
        assert!(row.subtitle.ends_with(&row.scope_caption));
        m.sync([preference(PreferenceAction::ShortcutCategory { id: Some(row.group.clone()) })]);
        let (view, fields) = (m.view(), FormHost::default());
        assert!(page_form(&view, &fields, None).blocks.iter().any(|block| matches!(block,
            FormBlock::Setting(FormSetting { row: FormRow { label, description, .. }, .. }) if *label == row.label && *description == row.subtitle)));
        let mut m = Mounted::open(SettingsPage::Touch, VIEWPORT);
        let pick = m.click(D::Trigger(0, 0), FormTarget::Activate);
        m.sync(pick.into_iter().chain([preference(PreferenceAction::SearchActionPicker { query: "zzqxv".into() })]));
        let view = m.view();
        let picker = view.shortcut_page.picker.as_ref().unwrap();
        assert!(picker.is_empty());
        assert!(picker_form(&view, picker).blocks.iter().any(|block| matches!(block, FormBlock::Heading(text) if *text == &*view.shortcut_copy.no_results)));
    }

    #[test]
    fn s14_s15_a_changed_shortcut_resets_from_its_header_and_records_in_a_row_with_its_actions() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let category = m.view().shortcut_page.categories.iter().find(|c| c.id != MODIFIER_SECTION).unwrap().id.clone();
        m.sync([preference(PreferenceAction::ShortcutCategory { id: Some(category) })]);
        let id = m.view().shortcuts.iter().find(|row| row.visible && !row.bindings.is_empty()).unwrap().id.clone();
        m.sync([PreferenceAction::EditShortcut { id: id.clone() }, PreferenceAction::RemoveShortcut { id: id.clone(), index: 0 }].map(preference));
        let view = m.view();
        let editor = view.shortcut_editor.as_ref().unwrap();
        let form = editor_form(&view, editor);
        assert!(matches!(form.blocks.get(1), Some(FormBlock::Caption { id: D::ResetShortcut, .. })), "Reset sits beside the caption as GTK's header icon");
        assert!(!form.blocks.iter().any(|block| matches!(block, FormBlock::Row(FormRow { id: D::ResetShortcut, .. }))));
        assert_eq!(m.click(D::ResetShortcut, FormTarget::Reset), [preference(PreferenceAction::ResetShortcut { id: id.clone() })]);
        assert_eq!(super::super::OpenDialog::Preferences(&m.view()).escape(false, None), Some(preference(PreferenceAction::CloseShortcutEditor)),
            "SE-1: Escape closes the editor sheet before Preferences");
        let begin = m.click(D::AddShortcut, FormTarget::Activate);
        m.sync(begin);
        let view = m.view();
        let capture = view.capture.as_ref().unwrap();
        let form = editor_form(&view, view.shortcut_editor.as_ref().unwrap());
        let icon = view.capture_icon.map(layer_ui::ShortcutCaptureIcon::icon_name);
        assert!(icon.is_some());
        assert!(form.blocks.iter().any(|block| matches!(block, FormBlock::Inline { cells, .. }
            if cells.iter().map(|cell| cell.row.id).collect::<Vec<_>>() == [D::CaptureShortcut, D::CancelCapture, D::ConfirmCapture]
                && matches!(cells[0].row.control, FormControl::Card(FormEntry { label, detail, icon: shown, .. })
                    if label == capture.shortcut && detail == capture.notice && shown == icon)
                && matches!(cells[2].row.control, FormControl::Accent(_)))),
            "the recorder card shows the shared capture icon, the shortcut and its notice, with Cancel and an accent Add on its line");
    }

    #[test]
    fn d1_categories_are_a_boxed_list_with_the_count_beside_a_chevron() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let view = m.view();
        let category = &view.shortcut_page.categories[1];
        let fields = FormHost::default();
        let form = page_form(&view, &fields, None);
        assert!(form.blocks.iter().any(|block| matches!(block, FormBlock::Links { id: D::ShortcutCategories, entries }
            if entries[1].label == category.label && entries[1].detail == category.count_label)));
        let row = m.hit(D::ShortcutCategories, FormTarget::Option(1)).expect("category row");
        m.t += 2_000_000_000;
        m.host.update_snapshot(Arc::new(snapshot_of(&mut m.session)), m.t);
        let built = m.host.build_scene(m.viewport, 1.0, Some(true), m.t);
        let run = |text: &str| built.scene.text_runs_in_view().find(|(run, rect)| *run.text == *text && rect.y >= row.y && rect.y < row.max_y())
            .map(|(_, rect)| [rect.x, rect.y, rect.width, rect.height]).unwrap_or_else(|| panic!("{text} painted in its row"));
        let (label, count) = (run(&category.label), run(&category.count_label));
        let theme = layer_ui_kit::CapyTheme::light_default();
        let f = theme.metrics.form;
        assert_eq!(row.height, f.row_height, "a category is one boxed row with its count beside the label line");
        assert_eq!(label[0], row.x + f.row_pad[0]);
        assert_eq!(count[0] + count[2], row.max_x() - f.row_pad[0] - theme.metrics.icon.md - f.suffix_gap, "the count sits right, before the chevron");
        assert_eq!(label[1], count[1]);
    }

    #[test]
    fn d10_each_shortcut_sheet_follows_its_content_up_to_the_shared_size() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let [width, tallest] = layer_ui::SHORTCUT_SHEET_SIZE;
        m.sync([preference(PreferenceAction::EditShortcut { id: layer_ui::CommandId::Redo.shortcut_id() })]);
        m.settle();
        assert!(!m.view().shortcut_editor.as_ref().unwrap().gestures.is_empty());
        let editor = m.sheet();
        let id = m.view().shortcuts.iter().find(|row| !row.bindings.is_empty() && row.id != layer_ui::CommandId::Redo.shortcut_id()
            && !row.shortcut.contains('·')).unwrap().id.clone();
        m.sync([PreferenceAction::CloseShortcutEditor, PreferenceAction::EditShortcut { id }].map(preference));
        m.settle();
        let plain = m.sheet();
        assert_eq!([editor.width, plain.width], [width; 2]);
        assert!(plain.height < editor.height && editor.height < tallest, "the editor grows with its gesture group: {plain:?} {editor:?}");
        m.sync([PreferenceAction::CloseShortcutEditor, PreferenceAction::AddModifierKey].map(preference));
        m.settle();
        let capture = m.sheet();
        assert!(capture.width == width && capture.height < plain.height, "the modifier recorder is only its prompt: {capture:?}");
        m.sync([PreferenceAction::CloseModifierKey, PreferenceAction::OpenActionPicker { trigger: "touch.tap.2".into() }].map(preference));
        m.settle();
        assert_eq!([m.sheet().width, m.sheet().height], [width, tallest], "the action list fills the shared sheet size");
        m.sync([PreferenceAction::CloseActionPicker, PreferenceAction::KeymapDetails { open: true }].map(preference));
        m.settle();
        assert_eq!([m.sheet().width, m.sheet().height], [width, tallest]);
    }

    #[test]
    fn s5_keymap_details_open_the_source_links() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        let preset = m.view().keymap.presets.iter().find(|preset| preset.id != "capy").expect("a borrowed keymap").id.clone();
        m.sync([PreferenceAction::SelectKeymap { id: preset }, PreferenceAction::KeymapDetails { open: true }].map(preference));
        let link = m.view().keymap.links.first().expect("a source link").clone();
        assert!(!link.label.contains('/') && !link.label.is_empty());
        let view = m.view();
        let (item, target) = (D::KeymapLink(0), FormTarget::Activate);
        assert!(matches!(activate(&view, item, target), Some(Activation::Effect(ctk::Effect::OpenUri(url))) if url == link.url));
        assert!(m.hit(item, target).is_some(), "the link is a row in the details sheet");
    }

    #[test]
    fn p15_the_phone_page_list_keeps_the_search_button() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, [412.0, 860.0]);
        m.sync([preference(PreferenceAction::PageList)]);
        assert_eq!(m.click(D::Search, FormTarget::Activate), [preference(PreferenceAction::ToggleSearch { open: true })]);
    }

    #[test]
    fn right_click_records_in_modifier_capture() {
        let mut m = Mounted::open(SettingsPage::Shortcuts, VIEWPORT);
        m.sync([preference(PreferenceAction::AddModifierKey)]);
        m.settle();
        let now_ns = m.t;
        let event = |modifiers| ctk::SecondaryClickEvent {
            source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Secondary },
            pos: [VIEWPORT[0] * 0.5, VIEWPORT[1] * 0.5],
            modifiers,
            now_ns,
        };
        let bare = m.host.secondary_click_for_scene(event(ctk::KeyModifiers::default()), 0, None);
        assert!(bare.consumed);
        let bare_actions: Vec<_> = bare.into_ui_actions().collect();
        assert_eq!(
            bare_actions,
            [preference(PreferenceAction::RecordShortcut {
                chord: KeyChord::new(layer_ui::RIGHT_MOUSE_BUTTON, layer_ui::Modifiers::default()),
            })]
        );
        m.sync(bare_actions);
        assert_eq!(m.view().capture.as_ref().unwrap().shortcut, "Right button");
        let alt_click = m.host.secondary_click_for_scene(
            event(ctk::KeyModifiers { alt: true, ..Default::default() }),
            0,
            None,
        );
        let alt_actions: Vec<_> = alt_click.into_ui_actions().collect();
        m.sync(alt_actions);
        let view = m.view();
        let capture = view.capture.as_ref().unwrap();
        assert_eq!(capture.shortcut, "Alt+Right button");
        assert!(capture.error.is_none());
    }
}
