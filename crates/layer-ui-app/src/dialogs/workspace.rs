use ctk::{TextField, TextFieldEvent};
use layer_ui::{
    ContextMenu, ContextMenuItem, DialogEscape, DialogHeaderAction, DialogIntent, ManagerAction, ManagerCopy, ManagerPage, UiAction,
    WorkspaceInput, WorkspaceView, workspace_input_action as input, workspace_name_valid,
};
use layer_ui_kit::CapyButton;
use layer_ui_kit::components::form::{
    Form, FormBlock, FormControl, FormEntry, FormHost, FormOption, FormOrdered, FormPart, FormRow, FormTarget, FormToggle, FormValue,
};

use layer_ui_kit::components::header::overlays::{PageSidebar, PaneKind};

use super::{Activation, DialogItem as D, entry, row};

type Side<'a> = Option<PageSidebar<'a, D>>;

fn draft(fields: &FormHost<D>, item: D) -> String { fields.field(item).map(TextField::value).unwrap_or_default() }

fn name_valid(view: &WorkspaceView, fields: &FormHost<D>) -> bool {
    view.prompt.as_ref().is_some_and(|prompt| prompt.name.is_none() || workspace_name_valid(draft(fields, D::PromptName).trim()))
}

fn submit(view: &WorkspaceView, fields: &FormHost<D>) -> Option<UiAction> {
    name_valid(view, fields).then(|| input(WorkspaceInput::Submit {
        name: draft(fields, D::PromptName).trim().to_owned(),
        description: Some(draft(fields, D::PromptDescription)),
        choice: view.prompt.as_ref().and_then(|prompt| prompt.selected.clone()),
    }))
}

fn selected_delete(view: &WorkspaceView) -> Option<&ManagerAction> {
    view.rows.iter().find(|row| view.selected.as_ref() == Some(&row.id))?
        .options.iter().find(|button| button.enabled && matches!(button.action, ManagerAction::Delete(_))).map(|button| &button.action)
}

fn actions_menu<'b>(title: &str, buttons: impl IntoIterator<Item = &'b layer_ui::ManagerButton>) -> Activation {
    let items = buttons.into_iter().map(|button| {
        let mut item = ContextMenuItem::command(button.label.clone(), input(WorkspaceInput::Action { action: button.action.clone() }));
        item.enabled = button.enabled;
        item
    }).collect();
    Activation::Menu(ContextMenu { title: title.to_owned(), sections: vec![items] })
}

pub(super) fn subpage(view: &WorkspaceView, single_pane: bool) -> bool {
    view.prompt.is_none() && view.dialog_layout(single_pane).subpage
}

pub(super) fn page_key(view: &WorkspaceView, single_pane: bool) -> u64 {
    ctk::hash_key(("workspace-manager", view.page, view.prompt.as_ref().map(|prompt| prompt.title.as_str()), subpage(view, single_pane)))
}

pub(super) fn field_values(view: &WorkspaceView) -> Vec<(D, FormValue<'_>)> {
    match &view.prompt {
        Some(prompt) => prompt.name.as_deref().map(|name| (D::PromptName, FormValue::Draft(name))).into_iter()
            .chain(prompt.description.as_deref().map(|description| (D::PromptDescription, FormValue::Draft(description)))).collect(),
        None if view.page.is_some_and(ManagerPage::toolbar) => vec![(D::WorkspaceSearch, FormValue::Search(&view.query))],
        None => Vec::new(),
    }
}

pub(super) fn escape(view: &WorkspaceView, single_pane: bool, focused: Option<(D, String)>) -> UiAction {
    if view.prompt.is_some() { return input(WorkspaceInput::Cancel); }
    let search = focused.filter(|(item, _)| *item == D::WorkspaceSearch).map(|(_, text)| text);
    input(match layer_ui::dialog_escape(subpage(view, single_pane), search.is_some(), search.is_some_and(|text| !text.is_empty())) {
        DialogEscape::ClearSearch => WorkspaceInput::Search { query: String::new() },
        DialogEscape::Back => WorkspaceInput::PageList,
        DialogEscape::Cancel => WorkspaceInput::Dismiss,
    })
}

pub(super) fn header(view: &WorkspaceView, action: DialogHeaderAction, fields: &FormHost<D>) -> Option<UiAction> {
    match (view.prompt.is_some(), action) {
        (true, DialogHeaderAction::Primary) => submit(view, fields),
        (true, _) => Some(input(WorkspaceInput::Cancel)),
        (false, DialogHeaderAction::Back) => Some(input(WorkspaceInput::PageList)),
        (false, DialogHeaderAction::Primary) => view.enabled.then(|| input(WorkspaceInput::Confirm)),
        (false, DialogHeaderAction::Cancel | DialogHeaderAction::Close) => Some(input(WorkspaceInput::Dismiss)),
    }
}

pub(super) fn header_label<'a>(
    view: &'a WorkspaceView, action: DialogHeaderAction, back: &'a str, fields: &FormHost<D>,
) -> (&'a str, bool, CapyButton) {
    let copy = &view.copy;
    match (&view.prompt, action) {
        (_, DialogHeaderAction::Back) => (back, true, CapyButton::Standard),
        (Some(prompt), DialogHeaderAction::Primary) => (&prompt.confirm, !view.busy && name_valid(view, fields),
            if prompt.destructive { CapyButton::Destructive } else { CapyButton::Accent }),
        (Some(prompt), _) => (prompt.cancel.as_deref().unwrap_or(&copy.cancel), true, CapyButton::Standard),
        (None, DialogHeaderAction::Primary) => (&view.primary, view.enabled && !view.busy, CapyButton::Accent),
        (None, DialogHeaderAction::Close) => (&copy.close, true, CapyButton::Standard),
        (None, DialogHeaderAction::Cancel) => (&copy.cancel, true, CapyButton::Standard),
    }
}

pub(super) fn activate(view: &WorkspaceView, part: FormPart<D>, single_pane: bool) -> Option<Activation> {
    let action = |value| Some(Activation::Action(input(value)));
    match (part.item, part.target) {
        (D::WorkspaceRows, FormTarget::Option(index)) => {
            let select = input(WorkspaceInput::Select { id: Some(view.rows.get(index)?.id.clone()) });
            Some(if view.page.is_some_and(ManagerPage::toolbar) && single_pane {
                Activation::Sequence(vec![select, input(WorkspaceInput::OpenDetails)])
            } else { Activation::Action(select) })
        }
        (D::WorkspaceRows, FormTarget::Toggle(index)) => {
            let pin = view.rows.get(index)?.pin.as_ref().filter(|pin| pin.enabled && !view.switcher_busy)?;
            action(WorkspaceInput::EditSwitcher { edit: pin.edit.clone() })
        }
        (D::WorkspaceTabs, FormTarget::Option(index)) => action(WorkspaceInput::Open { page: *ManagerCopy::TOOLBAR_PAGES.get(index)? }),
        (D::NewWorkspace, _) => action(WorkspaceInput::Form { action: ManagerAction::New }),
        (D::NewToolbar, _) => action(WorkspaceInput::Form { action: ManagerAction::NewToolbar(None) }),
        (D::DeleteWorkspace, _) => action(WorkspaceInput::Action { action: selected_delete(view)?.clone() }),
        (D::DetailAction(index), _) => {
            let button = view.details.as_ref()?.actions.get(usize::from(index)).filter(|button| button.enabled && !view.busy)?;
            action(WorkspaceInput::Action { action: button.action.clone() })
        }
        (D::DetailMore, _) => {
            let details = view.details.as_ref()?;
            Some(actions_menu(&view.copy.more, details.actions.iter().filter(|button| !button.primary)))
        }
        (D::PromptChoice, _) => {
            let prompt = view.prompt.as_ref()?;
            let items = prompt.choices.iter().map(|choice| ContextMenuItem::command(choice.label.clone(),
                input(WorkspaceInput::Choose { choice: choice.id.clone() })).radio(prompt.selected.as_ref() == Some(&choice.id))).collect();
            Some(Activation::Menu(ContextMenu { title: prompt.choice_label.clone().unwrap_or_default(), sections: vec![items] }))
        }
        _ => None,
    }
}

pub(super) fn reorderable(view: &WorkspaceView, item: D) -> bool {
    item == D::WorkspaceRows && view.page == Some(ManagerPage::Workspaces) && view.prompt.is_none() && !view.switcher_busy
}

pub(super) fn reorder(view: &WorkspaceView, from: usize, to: usize) -> Option<UiAction> {
    let id = view.rows.get(from)?.id.clone();
    let before = view.rows.get(to).map(|row| row.id.clone());
    reorderable(view, D::WorkspaceRows).then(|| input(WorkspaceInput::EditSwitcher { edit: layer_ui::SwitcherEdit::Move { id, before } }))
}

pub(super) fn commit(view: &WorkspaceView, item: D, event: &TextFieldEvent, fields: &FormHost<D>) -> Option<UiAction> {
    match (item, event) {
        (D::WorkspaceSearch, TextFieldEvent::Edited(query)) => Some(input(WorkspaceInput::Search { query: query.clone() })),
        (D::PromptName | D::PromptDescription, TextFieldEvent::Submitted(_)) => submit(view, fields),
        _ => None,
    }
}

pub(super) fn page<'a>(
    view: &'a WorkspaceView, fields: &'a FormHost<D>, single_pane: bool,
) -> (DialogIntent, &'a str, [f32; 2], Side<'a>, Form<'a, D>) {
    if let Some(prompt) = &view.prompt {
        return (prompt.dialog_intent(), &prompt.title, layer_ui::WORKSPACE_MANAGER_DIALOG_SIZE, None, prompt_form(view, fields));
    }
    let page = view.page.unwrap_or(ManagerPage::Workspaces);
    let intent = view.dialog.unwrap_or_else(|| page.dialog());
    if !page.toolbar() {
        return (intent, &view.title, layer_ui::WORKSPACE_MANAGER_DIALOG_SIZE, None, list_form(view, page, fields));
    }
    let title = match &view.details { Some(details) if subpage(view, single_pane) => details.title.as_str(), _ => view.title.as_str() };
    let (side, main) = match (single_pane, subpage(view, single_pane)) {
        (true, true) => (None, details_form(view)),
        (true, false) => (None, toolbar_list_form(view, page, fields)),
        (false, _) => (Some(PageSidebar { kind: PaneKind::Sidebar, title: &view.title, start: None, form: toolbar_list_form(view, page, fields) }), details_form(view)),
    };
    (intent, title, layer_ui::WORKSPACE_TOOLBARS_DIALOG_SIZE, side, main)
}

fn notes(view: &WorkspaceView) -> impl Iterator<Item = FormBlock<'_, D>> {
    [Some(view.intro.as_str()).filter(|intro| !intro.is_empty()), view.error.as_deref().or(view.switcher_error.as_deref())]
        .into_iter().flatten().map(FormBlock::Note)
}

fn list_form<'a>(view: &'a WorkspaceView, page: ManagerPage, fields: &FormHost<D>) -> Form<'a, D> {
    let copy = &view.copy;
    let mut blocks: Vec<_> = notes(view).collect();
    let selected = |id: &String| view.selected.as_ref() == Some(id);
    if page == ManagerPage::Workspaces {
        blocks.push(FormBlock::Ordered { id: D::WorkspaceRows, rows: view.rows.iter().map(|item| FormOrdered {
            entry: FormEntry { detail: &item.subtitle, selected: selected(&item.id), ..entry(&item.title) },
            toggle: item.pin.as_ref().map(|pin| FormToggle {
                icon: if pin.selected { "layer-pin-symbolic" } else { "layer-pin-outline-symbolic" },
                label: &pin.label, on: pin.selected, enabled: pin.enabled && !view.switcher_busy,
            }),
            grip: true,
        }).collect(), drag: fields.ordered(D::WorkspaceRows) });
        blocks.push(row(D::NewWorkspace, "", FormControl::Action(&copy.new_workspace)));
        blocks.push(FormBlock::Row(FormRow { id: D::DeleteWorkspace, label: "", description: "", control: FormControl::Action(&copy.delete),
            enabled: selected_delete(view).is_some() }));
    } else if view.rows.is_empty() {
        blocks.push(FormBlock::Note(&copy.no_items));
    } else {
        blocks.push(FormBlock::List { id: D::WorkspaceRows, entries: view.rows.iter().map(|item| FormEntry {
            detail: &item.subtitle, icon: item.current.then_some("layer-check-symbolic"), selected: selected(&item.id), ..entry(&item.title)
        }).collect() });
    }
    Form { blocks }
}

fn toolbar_list_form<'a>(view: &'a WorkspaceView, page: ManagerPage, fields: &'a FormHost<D>) -> Form<'a, D> {
    let copy = &view.copy;
    let tabs = ManagerCopy::TOOLBAR_PAGES.iter().zip(&copy.pages)
        .map(|(tab, label)| FormOption { label, icon: None, selected: *tab == page }).collect();
    let mut blocks = vec![row(D::WorkspaceTabs, "", FormControl::Options(tabs))];
    blocks.extend(notes(view));
    blocks.push(row(D::WorkspaceSearch, "", FormControl::Field { field: fields.field(D::WorkspaceSearch), placeholder: "", unit: "", steps: false }));
    if page == ManagerPage::ThisWorkspace { blocks.push(row(D::NewToolbar, "", FormControl::Action(&copy.new_toolbar))); }
    blocks.push(if view.rows.is_empty() { FormBlock::Note(&copy.no_items) } else {
        FormBlock::List { id: D::WorkspaceRows, entries: view.rows.iter().map(|item| FormEntry {
            detail: &item.subtitle, selected: view.selected.as_ref() == Some(&item.id), ..entry(&item.title)
        }).collect() }
    });
    Form { blocks }
}

fn details_form(view: &WorkspaceView) -> Form<'_, D> {
    let Some(details) = &view.details else {
        return Form { blocks: view.rows.is_empty().then_some(FormBlock::Note(&view.copy.no_items)).into_iter().collect() };
    };
    let mut blocks = vec![FormBlock::Heading(&details.title), FormBlock::Note(&details.description)];
    for (index, button) in details.actions.iter().enumerate().filter(|(_, button)| button.primary) {
        blocks.push(FormBlock::Row(FormRow { id: D::DetailAction(index as u8), label: "", description: "", control: FormControl::Action(&button.label),
            enabled: button.enabled && !view.busy }));
    }
    if details.actions.iter().any(|button| !button.primary) {
        blocks.push(row(D::DetailMore, "", FormControl::Action(&view.copy.more)));
    }
    Form { blocks }
}

fn prompt_form<'a>(view: &'a WorkspaceView, fields: &'a FormHost<D>) -> Form<'a, D> {
    let Some(prompt) = &view.prompt else { return Form { blocks: Vec::new() } };
    let copy = &view.copy;
    let field = |item, placeholder: &'a str| FormControl::Field { field: fields.field(item), placeholder, unit: "", steps: false };
    let mut blocks: Vec<_> = Some(prompt.message.as_str()).filter(|message| !message.is_empty()).map(FormBlock::Note).into_iter().collect();
    if prompt.name.is_some() { blocks.push(row(D::PromptName, &copy.name, field(D::PromptName, &copy.name))); }
    if prompt.description.is_some() { blocks.push(row(D::PromptDescription, &copy.description, field(D::PromptDescription, &copy.description))); }
    if !prompt.choices.is_empty() {
        let current = prompt.choices.iter().find(|choice| prompt.selected.as_ref() == Some(&choice.id)).map_or("", |choice| choice.label.as_str());
        blocks.push(row(D::PromptChoice, prompt.choice_label.as_deref().unwrap_or(""), FormControl::Menu(current)));
    }
    let invalid = prompt.name.is_some() && fields.field(D::PromptName).is_some_and(|name| !workspace_name_valid(name.value().trim()));
    blocks.extend(view.error.as_deref().or(invalid.then_some(copy.name_invalid.as_str())).map(FormBlock::Note));
    Form { blocks }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use ctk::{KeyModifiers, KeyPress};
    use layer_ui::{
        ContactPhase, DialogHeaderAction, Localizer, ManagerButton, ManagerPrompt, Platform, PointerButton, SwitcherEdit, UiLanguage,
        WorkspaceCommand, WorkspacePin, WorkspaceRow,
    };
    use crate::overlays::OverlayPart;
    use crate::tests::{OutcomeActions, snapshot_of, test_session_for_viewport};
    use crate::{WorkspaceHost, popup::AppPopupKey};
    use super::*;

    const VIEWPORT: [f32; 2] = [1400.0, 900.0];

    fn workspace_row(loc: &Localizer, id: &str, title: &str, pinned: bool) -> WorkspaceRow {
        let button = |action: ManagerAction| ManagerButton { label: action.label(loc), action, enabled: true, primary: false };
        WorkspaceRow {
            id: id.into(), title: title.into(), subtitle: String::new(), current: false, actions: Vec::new(),
            options: vec![button(ManagerAction::Rename(id.into())), button(ManagerAction::Delete(id.into()))],
            pin: Some(WorkspacePin { label: "Show in Top Bar".into(), icon: "pin".into(), selected: pinned, enabled: true,
                edit: SwitcherEdit::Toggle { id: id.into() } }),
        }
    }

    fn manager(loc: &Localizer) -> WorkspaceView {
        WorkspaceView {
            ready: true, page: Some(ManagerPage::Workspaces), dialog: Some(ManagerPage::Workspaces.dialog()), title: "Workspaces".into(),
            rows: vec![workspace_row(loc, "painter", "Painter", true), workspace_row(loc, "photo", "Photo", false)],
            order: vec!["painter".into(), "photo".into()], selected: Some("photo".into()), primary: "Switch".into(), enabled: true,
            copy: ManagerCopy::new(loc), ..Default::default()
        }
    }

    struct Mounted { host: WorkspaceHost, snap: layer_ui::UiSnapshot, t: u64 }

    impl Mounted {
        fn new(view: WorkspaceView) -> Self {
            let mut session = test_session_for_viewport(Platform::Gtk, [1400, 900]);
            let mut snap = snapshot_of(&mut session);
            snap.workspace_manager = Some(Arc::new(view));
            let mut mounted = Self { host: WorkspaceHost::new(), snap, t: 0 };
            mounted.show(|_| {});
            mounted
        }
        fn show(&mut self, edit: impl FnOnce(&mut WorkspaceView)) {
            edit(Arc::make_mut(self.snap.workspace_manager.as_mut().unwrap()));
            self.t += 1_000_000;
            self.host.update_snapshot(Arc::new(self.snap.clone()), self.t);
            let _ = self.host.build_scene(VIEWPORT, 1.0, Some(false), self.t);
        }
        fn hit(&self, item: D, target: FormTarget) -> Option<ctk_scene::Rect> {
            let layout = self.host.latest_layout();
            layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part|
                (*part == OverlayPart::Form(FormPart { item, target })).then_some(*rect)).flatten())
        }
        fn rect(&self, item: D, target: FormTarget) -> ctk_scene::Rect { self.hit(item, target).unwrap() }
        fn click(&mut self, item: D, target: FormTarget) -> Vec<UiAction> {
            let rect = self.rect(item, target);
            let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            self.t += 1_000;
            let mut actions: Vec<_> = self.host.pointer_event(ContactPhase::Down, PointerButton::Primary, center, VIEWPORT, self.t).into_ui_actions().collect();
            actions.extend(self.host.pointer_event(ContactPhase::Up, PointerButton::Primary, center, VIEWPORT, self.t + 1).into_ui_actions());
            actions
        }
    }

    fn inputs(actions: Vec<UiAction>) -> Vec<WorkspaceInput> {
        actions.into_iter().filter_map(|action| match action {
            UiAction::WorkspaceManager { command: WorkspaceCommand::Input { input } } => Some(input),
            _ => None,
        }).collect()
    }

    #[test]
    fn workspace_manager_selects_pins_switches_and_opens_a_row_menu() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut dialog = Mounted::new(manager(&loc));
        assert_eq!(inputs(dialog.click(D::WorkspaceRows, FormTarget::Option(0))), [WorkspaceInput::Select { id: Some("painter".into()) }]);
        assert_eq!(inputs(dialog.click(D::WorkspaceRows, FormTarget::Toggle(1))),
            [WorkspaceInput::EditSwitcher { edit: SwitcherEdit::Toggle { id: "photo".into() } }]);
        assert_eq!(inputs(dialog.click(D::Header(DialogHeaderAction::Primary), FormTarget::Activate)), [WorkspaceInput::Confirm]);
        assert_eq!(inputs(dialog.click(D::DeleteWorkspace, FormTarget::Activate)),
            [WorkspaceInput::Action { action: ManagerAction::Delete("photo".into()) }]);
        dialog.show(|view| view.switcher_busy = true);
        assert!(dialog.hit(D::WorkspaceRows, FormTarget::Toggle(1)).is_none(), "a pending switcher edit holds the pins");

        let row = dialog.rect(D::WorkspaceRows, FormTarget::Option(0));
        dialog.t += 1_000;
        assert!(dialog.host.secondary_click([row.x + 8.0, row.y + row.height * 0.5], dialog.t).popup_changed);
        let menu = dialog.host.active_menu_popup().expect("the row menu opens");
        assert!(matches!(&menu.kind, ctk::PopupKind::Menu { menu: AppPopupKey::Context { target: layer_ui::ContextTarget::WorkspaceRow { row: 0 }, .. }, .. }));
        let labels: Vec<_> = menu.items.iter().map(|item| (item.label.as_str(), item.enabled)).collect();
        assert_eq!(labels, [("Rename…", true), ("Delete…", true), ("Move Up", false), ("Move Down", false)], "moves wait for the switcher edit");
        assert!(menu.items.iter().any(|item| item.action == Some(input(WorkspaceInput::EditSwitcher {
            edit: SwitcherEdit::Move { id: "painter".into(), before: None } }))));
        assert!(dialog.host.close_menu_popup());
        let escape = KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() };
        assert_eq!(inputs(dialog.host.key_event(&escape, dialog.t + 10).into_ui_actions().collect()), [WorkspaceInput::Dismiss]);
    }

    #[test]
    fn dragging_a_workspace_grip_moves_the_row_in_the_switcher_order() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut dialog = Mounted::new(manager(&loc));
        let grip = dialog.rect(D::WorkspaceRows, FormTarget::Grip(0));
        let last = dialog.rect(D::WorkspaceRows, FormTarget::Option(1));
        let start = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
        let mut t = dialog.t;
        let mut send = |dialog: &mut Mounted, phase, y: f32| {
            t += 16_000_000;
            let out = dialog.host.pointer_event(phase, PointerButton::Primary, [start[0], y], VIEWPORT, t);
            let _ = dialog.host.build_scene(VIEWPORT, 1.0, Some(false), t);
            inputs(out.into_ui_actions().collect())
        };
        assert!(send(&mut dialog, ContactPhase::Down, start[1]).is_empty());
        for y in [start[1] + 12.0, last.y + last.height * 0.75, last.max_y() + 4.0] {
            assert!(send(&mut dialog, ContactPhase::Move, y).is_empty(), "the order changes only on release");
        }
        assert_eq!(send(&mut dialog, ContactPhase::Up, last.max_y() + 4.0),
            [WorkspaceInput::EditSwitcher { edit: SwitcherEdit::Move { id: "painter".into(), before: None } }]);
    }

    #[test]
    fn workspace_name_prompt_validates_the_draft_and_submits_it() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut view = manager(&loc);
        let mut prompt = ManagerPrompt::confirm("New Workspace", "", "Create");
        prompt.name = Some(String::new());
        view.prompt = Some(prompt);
        view.prompt_action = Some(ManagerAction::New);
        let mut dialog = Mounted::new(view);
        assert!(dialog.click(D::Header(DialogHeaderAction::Primary), FormTarget::Activate).is_empty(), "an empty name cannot be saved");
        assert!(inputs(dialog.click(D::PromptName, FormTarget::Field)).is_empty());
        let typed: Vec<_> = "Inks".chars().flat_map(|c| dialog.host.key_event(&KeyPress { keysym: c as u32, utf8: c.to_string(),
            modifiers: KeyModifiers::default() }, dialog.t + 5).into_ui_actions().collect::<Vec<_>>()).collect();
        assert!(typed.is_empty(), "the draft stays in the field");
        dialog.show(|view| view.prompt.as_mut().unwrap().title = "New Workspace".into());
        assert_eq!(inputs(dialog.click(D::Header(DialogHeaderAction::Primary), FormTarget::Activate)),
            [WorkspaceInput::Submit { name: "Inks".into(), description: Some(String::new()), choice: None }]);
        assert_eq!(inputs(dialog.click(D::Header(DialogHeaderAction::Cancel), FormTarget::Activate)), [WorkspaceInput::Cancel]);
    }
}
