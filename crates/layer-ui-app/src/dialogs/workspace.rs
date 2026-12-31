use ctk::{StableTransformPool, TextField, TextFieldEvent};
use layer_ui::{
    ContextMenu, ContextMenuItem, DialogEscape, DialogHeaderAction, DialogIntent, DialogPresentation, ManagerAction, ManagerCopy, ManagerPage, UiAction,
    WorkspaceInput, WorkspaceView, workspace_input_action as input, workspace_name_valid,
};
use layer_ui_kit::{CapyButton, CapyDialog};
use layer_ui_kit::components::form::{
    Caption, Form, FormAction, FormBlock, FormControl, FormEditor, FormEntry, FormHost, FormOrdered, FormPart, FormRow, FormStyle, FormTarget, FormToggle, FormValue, ToggleInk,
};
use layer_ui_kit::components::header::{ids::page_dialog_node, overlays::{PageButton, PageButtonKind, PageDialog}};

use crate::panel_ctx::scroll_keys::OverlayScroll;
use crate::property_nodes::PropertyTarget;

use layer_ui_kit::components::header::overlays::PageSidebar;

use super::{Activation, DialogItem as D, entry, row};

type Layer<'a> = (DialogIntent, &'a str, [f32; 2], Option<PageSidebar<'a, D>>, Form<'a, D>);

fn draft(fields: &FormHost<D>, item: D) -> String { fields.field(item).map(TextField::value).unwrap_or_default() }

fn name_field(view: &WorkspaceView) -> D { if inline_rename(view) { D::RowName } else { D::PromptName } }

fn name_valid(view: &WorkspaceView, fields: &FormHost<D>) -> bool {
    view.prompt.as_ref().is_some_and(|prompt| prompt.name.is_none() || workspace_name_valid(draft(fields, name_field(view)).trim()))
}

fn submit(view: &WorkspaceView, fields: &FormHost<D>) -> Option<UiAction> {
    (name_valid(view, fields) && !view.busy).then(|| input(WorkspaceInput::Submit {
        prompt: view.prompt_id,
        name: draft(fields, name_field(view)).trim().to_owned(),
        description: (!inline_rename(view)).then(|| draft(fields, D::PromptDescription)),
        choice: view.prompt.as_ref().and_then(|prompt| prompt.selected.clone()),
    }))
}

pub(super) fn prompt<'a>(
    view: &'a WorkspaceView, fields: &'a FormHost<D>, presentation: DialogPresentation, pool: &'a StableTransformPool<PropertyTarget>, scrollbars: &'a ctk::ScrollbarReveal,
) -> Option<PageDialog<'a, D, PropertyTarget>> {
    let prompt = view.prompt.as_ref().filter(|_| !inline_rename(view))?;
    let intent = prompt.dialog_intent();
    let header = intent.header(false);
    let button = |action: DialogHeaderAction| {
        let (label, enabled, class) = match action {
            DialogHeaderAction::Primary => (prompt.confirm.as_str(), !view.busy && name_valid(view, fields),
                if prompt.destructive { CapyButton::Destructive } else { CapyButton::Accent }),
            _ => (prompt.cancel.as_deref().unwrap_or(&view.copy.cancel), true, CapyButton::Standard),
        };
        PageButton { item: FormPart { item: D::PromptHeader(action), target: FormTarget::Activate }, label, icon: None, kind: PageButtonKind::Text, class, enabled }
    };
    let layer = page_dialog_node(1);
    Some(PageDialog {
        class: CapyDialog::Manager, name: &prompt.title, title: &prompt.title, subtitle: None, intent, natural: layer_ui::WORKSPACE_MANAGER_DIALOG_SIZE, presentation,
        start: header.start.map(button), end: header.end.map(button), footer: Default::default(), height: Default::default(), side: None, form: prompt_form(view, fields), style: FormStyle::Sheet,
        scroll: fields.layer_scroll(), pool, scroll_key: PropertyTarget::Scroll(OverlayScroll::WorkspacePrompt.key()), slider_key: PropertyTarget::FormSlider, scrollbars,
        page: ctk::DialogPage { key: ctk::hash_key(("workspace-prompt", view.prompt_id)), direction: std::cmp::Ordering::Equal,
            transform: pool.id_for(PropertyTarget::DialogPage(layer)) }, stack: None,
    })
}

fn selected_delete(view: &WorkspaceView) -> Option<&ManagerAction> {
    view.rows.iter().find(|row| view.selected.as_ref() == Some(&row.id))?
        .options.iter().find(|button| button.enabled && matches!(button.action, ManagerAction::Delete(_))).map(|button| &button.action)
}

fn actions_menu<'b>(workspace: &str, title: &str, buttons: impl IntoIterator<Item = &'b layer_ui::ManagerButton>) -> Activation {
    let items = buttons.into_iter().map(|button| {
        let mut item = ContextMenuItem::command(
            button.label.clone(),
            input(WorkspaceInput::Action { workspace: workspace.to_owned(), action: button.action.clone() }),
        );
        item.enabled = button.enabled;
        item
    }).collect();
    Activation::Menu(ContextMenu { title: title.to_owned(), sections: vec![items] })
}

pub(super) fn subpage(view: &WorkspaceView, single_pane: bool) -> bool { view.dialog_layout(single_pane).subpage }

pub(super) fn page_key(view: &WorkspaceView, single_pane: bool) -> u64 {
    ctk::hash_key(("workspace-manager", view.page, subpage(view, single_pane)))
}

pub(super) fn field_values(view: &WorkspaceView) -> Vec<(D, FormValue<'_>)> {
    let search = view.page.filter(|page| page.toolbar()).map(|_| (D::WorkspaceSearch, FormValue::Search(&view.query)));
    let prompt = view.prompt.as_ref().filter(|_| !inline_rename(view));
    search.into_iter()
        .chain(prompt.and_then(|prompt| prompt.name.as_deref()).map(|name| (D::PromptName, FormValue::Draft(name))))
        .chain(prompt.and_then(|prompt| prompt.description.as_deref()).map(|description| (D::PromptDescription, FormValue::Draft(description))))
        .chain(inline_rename(view).then(|| view.prompt.as_ref()?.name.as_deref()).flatten().map(|name| (D::RowName, FormValue::Draft(name))))
        .collect()
}

pub(super) fn inline_rename(view: &WorkspaceView) -> bool {
    view.page == Some(ManagerPage::Workspaces) && matches!(view.prompt_action, Some(ManagerAction::Rename(_)))
}

fn renamed_row(view: &WorkspaceView) -> Option<&str> {
    match &view.prompt_action { Some(ManagerAction::Rename(id)) if inline_rename(view) => Some(id), _ => None }
}

pub(super) fn escape(view: &WorkspaceView, single_pane: bool, focused: Option<(D, String)>) -> UiAction {
    if view.prompt.is_some() { return input(WorkspaceInput::Cancel { prompt: view.prompt_id }); }
    let search = focused.filter(|(item, _)| *item == D::WorkspaceSearch).map(|(_, text)| text);
    input(match layer_ui::dialog_escape(subpage(view, single_pane), search.is_some(), search.is_some_and(|text| !text.is_empty())) {
        DialogEscape::ClearSearch => WorkspaceInput::Search { query: String::new() },
        DialogEscape::Back => WorkspaceInput::PageList,
        DialogEscape::Cancel => WorkspaceInput::Dismiss,
    })
}

pub(super) fn header(view: &WorkspaceView, action: DialogHeaderAction) -> Option<UiAction> {
    match action {
        DialogHeaderAction::Back => Some(input(WorkspaceInput::PageList)),
        DialogHeaderAction::Primary => view.enabled
            .then(|| view.id.as_ref().zip(view.page).zip(view.selected.as_ref()))
            .flatten()
            .map(|((workspace, page), id)| input(WorkspaceInput::Confirm {
                workspace: workspace.clone(),
                page,
                id: id.clone(),
            })),
        DialogHeaderAction::Cancel | DialogHeaderAction::Close => Some(input(WorkspaceInput::Dismiss)),
    }
}

fn prompt_header(view: &WorkspaceView, action: DialogHeaderAction, fields: &FormHost<D>) -> Option<UiAction> {
    match action {
        DialogHeaderAction::Primary => submit(view, fields),
        _ => Some(input(WorkspaceInput::Cancel { prompt: view.prompt_id })),
    }
}

pub(super) fn footer(view: &WorkspaceView) -> bool { view.page.is_some_and(|page| !page.toolbar()) }

pub(super) fn footer_lead(view: &WorkspaceView) -> Form<'_, D> {
    let copy = &view.copy;
    let actions = vec![
        FormAction { label: &copy.new_workspace, icon: "list-add-symbolic", text: false, flat: true, enabled: true },
        FormAction { label: &copy.delete, icon: "layer-delete-symbolic", text: false, flat: true, enabled: selected_delete(view).is_some() },
    ];
    Form { blocks: (view.page == Some(ManagerPage::Workspaces)).then_some(FormBlock::Flat(FormRow { id: D::WorkspaceActions, label: "", description: "", control: FormControl::Actions(actions), enabled: true })).into_iter().collect() }
}

pub(super) fn header_label<'a>(view: &'a WorkspaceView, action: DialogHeaderAction, back: &'a str) -> (&'a str, bool, CapyButton) {
    let copy = &view.copy;
    match action {
        DialogHeaderAction::Back => (back, true, CapyButton::Standard),
        DialogHeaderAction::Primary => (&view.primary, view.enabled && !view.busy, CapyButton::Accent),
        DialogHeaderAction::Close => (&copy.close, true, CapyButton::Standard),
        DialogHeaderAction::Cancel => (&copy.cancel, true, CapyButton::Standard),
    }
}

pub(super) fn activate(view: &WorkspaceView, part: FormPart<D>, single_pane: bool, fields: &FormHost<D>) -> Option<Activation> {
    let action = |value| Some(Activation::Action(input(value)));
    match (part.item, part.target) {
        (D::PromptHeader(action), _) => prompt_header(view, action, fields).map(Activation::Action),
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
        (D::WorkspaceActions, FormTarget::Option(0)) => action(WorkspaceInput::Form { action: ManagerAction::New }),
        (D::NewToolbar, _) => action(WorkspaceInput::Form { action: ManagerAction::NewToolbar(None) }),
        (D::WorkspaceActions, FormTarget::Option(1)) => action(WorkspaceInput::Action {
            workspace: view.id.clone()?,
            action: selected_delete(view)?.clone(),
        }),
        (D::DetailAction(index), _) => {
            let button = view.details.as_ref()?.actions.get(usize::from(index)).filter(|button| button.enabled && !view.busy)?;
            action(WorkspaceInput::Action { workspace: view.id.clone()?, action: button.action.clone() })
        }
        (D::DetailMore, _) => {
            let details = view.details.as_ref()?;
            Some(actions_menu(view.id.as_deref()?, &view.copy.more, details.actions.iter().filter(|button| !button.primary)))
        }
        (D::PromptChoice, _) => {
            let prompt = view.prompt.as_ref()?;
            let items = prompt.choices.iter().map(|choice| ContextMenuItem::command(choice.label.clone(),
                input(WorkspaceInput::Choose { prompt: view.prompt_id, choice: choice.id.clone() })).radio(prompt.selected.as_ref() == Some(&choice.id))).collect();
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
        (D::PromptName | D::PromptDescription | D::RowName, TextFieldEvent::Submitted(_)) => submit(view, fields),
        (D::RowName, TextFieldEvent::Blurred(_)) if inline_rename(view) => submit(view, fields)
            .or_else(|| Some(input(WorkspaceInput::Cancel { prompt: view.prompt_id }))),
        _ => None,
    }
}

pub(super) fn page<'a>(
    view: &'a WorkspaceView, fields: &'a FormHost<D>, single_pane: bool,
) -> Option<Layer<'a>> {
    let page = view.page?;
    let intent = view.dialog.unwrap_or_else(|| page.dialog());
    if !page.toolbar() {
        return Some((intent, &view.title, layer_ui::WORKSPACE_MANAGER_DIALOG_SIZE, None, list_form(view, page, fields)));
    }
    let title = match &view.details { Some(details) if subpage(view, single_pane) => details.title.as_str(), _ => view.title.as_str() };
    let main = match (single_pane, subpage(view, single_pane)) {
        (true, true) => details_form(view),
        (true, false) => Form { blocks: toolbar_heading(view, page).chain(toolbar_list_form(view, page, fields).blocks).collect() },
        (false, _) => Form { blocks: toolbar_heading(view, page).chain([FormBlock::Panes { lead: toolbar_list_form(view, page, fields), main: details_form(view),
            minimum: layer_ui::WORKSPACE_TOOLBAR_PANES }]).collect() },
    };
    Some((intent, title, layer_ui::WORKSPACE_TOOLBARS_DIALOG_SIZE, None, main))
}

fn notes(view: &WorkspaceView) -> impl Iterator<Item = FormBlock<'_, D>> {
    Some(view.intro.as_str()).filter(|intro| !intro.is_empty()).map(FormBlock::Note).into_iter()
        .chain(view.error.as_deref().or(view.switcher_error.as_deref()).map(FormBlock::Error))
}

fn list_form<'a>(view: &'a WorkspaceView, page: ManagerPage, fields: &'a FormHost<D>) -> Form<'a, D> {
    let copy = &view.copy;
    let mut blocks: Vec<_> = notes(view).collect();
    let selected = |id: &String| view.selected.as_ref() == Some(id);
    if page == ManagerPage::Workspaces {
        blocks.push(FormBlock::Ordered { id: D::WorkspaceRows, rows: view.rows.iter().map(|item| FormOrdered {
            entry: FormEntry { detail: &item.subtitle, selected: selected(&item.id), ..entry(&item.title) },
            action: None,
            toggle: item.pin.as_ref().map(|pin| FormToggle {
                icon: if pin.selected { "layer-pin-symbolic" } else { "layer-pin-outline-symbolic" },
                label: &pin.label, on: Some(pin.selected), enabled: pin.enabled && !view.switcher_busy, ink: ToggleInk::Plain,
            }),
            grip: true,
            editor: (renamed_row(view) == Some(item.id.as_str())).then(|| FormEditor {
                id: D::RowName, field: fields.field(D::RowName),
                invalid: view.error.is_some() || fields.field(D::RowName).is_some_and(|name| !workspace_name_valid(name.value().trim())),
            }),
        }).collect(), drag: fields.ordered(D::WorkspaceRows) });
    } else if view.rows.is_empty() {
        blocks.push(FormBlock::Note(&copy.no_items));
    } else {
        blocks.push(FormBlock::List { id: D::WorkspaceRows, entries: view.rows.iter().map(|item| FormEntry {
            detail: &item.subtitle, icon: item.current.then_some("layer-check-symbolic"), selected: selected(&item.id), ..entry(&item.title)
        }).collect() });
    }
    Form { blocks }
}

fn toolbar_heading(view: &WorkspaceView, page: ManagerPage) -> impl Iterator<Item = FormBlock<'_, D>> {
    let tabs = ManagerCopy::TOOLBAR_PAGES.iter().zip(&view.copy.pages)
        .map(|(tab, label)| FormEntry { selected: *tab == page, ..entry(label) }).collect();
    std::iter::once(FormBlock::Chips { id: D::WorkspaceTabs, entries: tabs }).chain(notes(view))
}

fn toolbar_list_form<'a>(view: &'a WorkspaceView, page: ManagerPage, fields: &'a FormHost<D>) -> Form<'a, D> {
    let copy = &view.copy;
    let mut blocks = vec![super::cells(vec![super::cell(D::WorkspaceSearch, &copy.search,
        FormControl::Field { field: fields.field(D::WorkspaceSearch), placeholder: &copy.search, unit: "", steps: false }, Caption::Hidden, 1.0)])];
    if page == ManagerPage::ThisWorkspace {
        blocks.push(super::cells(vec![super::cell(D::NewToolbar, &copy.new_toolbar, FormControl::Action(&copy.new_toolbar), Caption::Hidden, 1.0)]));
    }
    blocks.push(if view.rows.is_empty() { FormBlock::Note(&copy.no_items) } else {
        FormBlock::Choices { id: D::WorkspaceRows, entries: view.rows.iter().map(|item| FormEntry {
            detail: &item.subtitle, selected: view.selected.as_ref() == Some(&item.id), ..entry(&item.title)
        }).collect() }
    });
    Form { blocks }
}

fn details_form(view: &WorkspaceView) -> Form<'_, D> {
    let Some(details) = &view.details else {
        return Form { blocks: view.rows.is_empty().then_some(FormBlock::Note(&view.copy.no_items)).into_iter().collect() };
    };
    let mut blocks = vec![FormBlock::Title(&details.title), FormBlock::Note(&details.description)];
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
    blocks.extend(view.error.as_deref().or(invalid.then_some(copy.name_invalid.as_str())).map(FormBlock::Error));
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
            ready: true, id: Some("painter".into()), page: Some(ManagerPage::Workspaces), dialog: Some(ManagerPage::Workspaces.dialog()), title: "Workspaces".into(),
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
            mounted.t += 600_000_000;
            let _ = mounted.host.build_scene(VIEWPORT, 1.0, Some(false), mounted.t);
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
    fn wm2_the_footer_actions_are_flat_buttons_not_a_card() {
        let loc = Localizer::shared(UiLanguage::English);
        let view = manager(&loc);
        let lead = footer_lead(&view);
        let [FormBlock::Flat(FormRow { control: FormControl::Actions(actions), .. })] = lead.blocks.as_slice() else { panic!("the footer lead is one flat actions row") };
        assert!(actions.iter().all(|action| action.flat && !action.text));
    }

    #[test]
    fn wm2_new_and_delete_are_icon_buttons_pinned_under_the_list() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut dialog = Mounted::new(manager(&loc));
        let (new, delete) = (dialog.rect(D::WorkspaceActions, FormTarget::Option(0)), dialog.rect(D::WorkspaceActions, FormTarget::Option(1)));
        let (rows, switch) = (dialog.rect(D::WorkspaceRows, FormTarget::Option(1)), dialog.rect(D::Header(DialogHeaderAction::Primary), FormTarget::Activate));
        assert!(new.y > rows.max_y() && (new.y + new.height * 0.5 - switch.y - switch.height * 0.5).abs() < switch.height, "the footer holds them, outside the scroller");
        assert!(new.width <= new.height * 1.5 && delete.x > new.x && delete.y == new.y, "two icon buttons side by side");
        assert_eq!(inputs(dialog.click(D::WorkspaceActions, FormTarget::Option(0))), [WorkspaceInput::Form { action: ManagerAction::New }]);
    }

    #[test]
    fn workspace_manager_selects_pins_switches_and_opens_a_row_menu() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut dialog = Mounted::new(manager(&loc));
        assert_eq!(inputs(dialog.click(D::WorkspaceRows, FormTarget::Option(0))), [WorkspaceInput::Select { id: Some("painter".into()) }]);
        assert_eq!(inputs(dialog.click(D::WorkspaceRows, FormTarget::Toggle(1))),
            [WorkspaceInput::EditSwitcher { edit: SwitcherEdit::Toggle { id: "photo".into() } }]);
        let (switch, rows, close) = (dialog.rect(D::Header(DialogHeaderAction::Primary), FormTarget::Activate),
            dialog.rect(D::WorkspaceRows, FormTarget::Option(1)), dialog.rect(D::Header(DialogHeaderAction::Close), FormTarget::Activate));
        assert!(switch.y > rows.max_y() && close.max_y() < rows.y, "like GTK, Cancel and Switch sit in a footer and the header keeps only the close button");
        assert!(dialog.hit(D::Header(DialogHeaderAction::Cancel), FormTarget::Activate).is_some_and(|cancel| cancel.x < switch.x && cancel.y == switch.y));
        assert_eq!(
            inputs(dialog.click(D::Header(DialogHeaderAction::Primary), FormTarget::Activate)),
            [WorkspaceInput::Confirm { workspace: "painter".into(), page: ManagerPage::Workspaces, id: "photo".into() }]
        );
        assert_eq!(inputs(dialog.click(D::WorkspaceActions, FormTarget::Option(1))),
            [WorkspaceInput::Action { workspace: "painter".into(), action: ManagerAction::Delete("photo".into()) }]);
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
        assert!(dialog.host.close_menu_popup().needs_rebuild);
        let escape = KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() };
        assert_eq!(inputs(dialog.host.key_event(&escape, dialog.t + 10).into_ui_actions().collect()), [WorkspaceInput::Dismiss]);
    }

    #[test]
    fn tm_1_toolbar_pages_put_tabs_above_a_plain_list_pane_beside_the_details() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut view = manager(&loc);
        view.page = Some(ManagerPage::ThisWorkspace);
        view.dialog = Some(ManagerPage::ThisWorkspace.dialog());
        let dialog = Mounted::new(view);
        let (tabs, search, new, row) = (dialog.rect(D::WorkspaceTabs, FormTarget::Option(1)), dialog.rect(D::WorkspaceSearch, FormTarget::Field),
            dialog.rect(D::NewToolbar, FormTarget::Activate), dialog.rect(D::WorkspaceRows, FormTarget::Option(0)));
        assert!(tabs.max_y() <= search.y && search.max_y() < new.y && new.max_y() <= row.y, "tabs, then search, New Toolbar and the list, GTK's 12 px apart");
        assert!((new.width - search.width).abs() < 1.0, "New Toolbar spans the list column like the search");
        assert!(search.max_x() < VIEWPORT[0] * 0.5, "the list column sits beside the details, not in a filled sidebar with its own header");
        assert!(dialog.hit(D::Header(DialogHeaderAction::Close), FormTarget::Activate).is_some());
    }

    #[test]
    fn wm_1_history_keeps_cancel_and_switch_in_the_footer_like_the_workspaces_page() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut view = manager(&loc);
        view.page = Some(ManagerPage::History);
        view.dialog = Some(ManagerPage::History.dialog());
        let dialog = Mounted::new(view);
        let (switch, row, close) = (dialog.rect(D::Header(DialogHeaderAction::Primary), FormTarget::Activate),
            dialog.rect(D::WorkspaceRows, FormTarget::Option(1)), dialog.rect(D::Header(DialogHeaderAction::Close), FormTarget::Activate));
        assert!(switch.y > row.max_y() && close.max_y() < row.y, "History, like GTK, puts its responses in the footer and keeps the close button");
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
    fn a_still_finger_or_pen_on_a_workspace_grip_opens_no_menu_and_then_reorders() {
        let loc = Localizer::shared(UiLanguage::English);
        for source in [ctk::PointerSource::Touch { id: 1 }, ctk::PointerSource::Pen { tool_id: 2 }] {
            let mut dialog = Mounted::new(manager(&loc));
            let grip = dialog.rect(D::WorkspaceRows, FormTarget::Grip(0));
            let last = dialog.rect(D::WorkspaceRows, FormTarget::Option(1));
            let start = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
            let end = [start[0], last.max_y() + 4.0];
            let send = |dialog: &mut Mounted, phase, pos, t| inputs(dialog.host.dispatch_pointer(ctk::PointerEvent::from_source(source, phase, pos, VIEWPORT, t)).into_ui_actions().collect());
            let mut t = dialog.t + 1_000_000;
            assert!(send(&mut dialog, ctk::PointerPhase::Down, start, t).is_empty());
            t += 600_000_000;
            assert!(inputs(dialog.host.tick_timers(t).into_ui_actions().collect()).is_empty() && dialog.host.active_menu_popup().is_none(),
                "{source:?}: a still grip opens no menu");
            for step in 1..=4 {
                t += 16_000_000;
                let y = start[1] + (end[1] - start[1]) * step as f32 / 4.0;
                assert!(send(&mut dialog, ctk::PointerPhase::Move, [start[0], y], t).is_empty());
                let _ = dialog.host.build_scene(VIEWPORT, 1.0, Some(false), t);
            }
            assert_eq!(send(&mut dialog, ctk::PointerPhase::Up, end, t + 16_000_000),
                [WorkspaceInput::EditSwitcher { edit: SwitcherEdit::Move { id: "painter".into(), before: None } }], "{source:?}: the held grip drags and reorders");

            let row = dialog.rect(D::WorkspaceRows, FormTarget::Option(1));
            t += 1_000_000_000;
            send(&mut dialog, ctk::PointerPhase::Down, [row.x + 8.0, row.y + row.height * 0.5], t);
            dialog.host.tick_timers(t + 600_000_000);
            assert!(dialog.host.active_menu_popup().is_some_and(|menu| matches!(&menu.kind, ctk::PopupKind::Menu {
                menu: AppPopupKey::Context { target: layer_ui::ContextTarget::WorkspaceRow { row: 1 }, .. }, .. })), "{source:?}: a held row body opens its menu");
            send(&mut dialog, ctk::PointerPhase::Up, [row.x + 8.0, row.y + row.height * 0.5], t + 700_000_000);
            assert!(dialog.host.close_menu_popup().needs_rebuild);
            assert!(dialog.host.secondary_click(start, t + 800_000_000).popup_changed && dialog.host.active_menu_popup().is_some_and(|menu| matches!(&menu.kind,
                ctk::PopupKind::Menu { menu: AppPopupKey::Context { target: layer_ui::ContextTarget::WorkspaceRow { row: 0 }, .. }, .. })), "a right-click on the grip opens the row menu");
        }
    }

    #[test]
    fn dragging_a_row_to_the_list_edge_scrolls_the_dialog_and_drops_past_the_first_screen() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut view = manager(&loc);
        view.rows = (0..40).map(|index| workspace_row(&loc, &format!("w{index}"), &format!("Workspace {index}"), false)).collect();
        view.order = view.rows.iter().map(|row| row.id.clone()).collect();
        let mut dialog = Mounted::new(view);
        let visible = (0..40).take_while(|index| dialog.hit(D::WorkspaceRows, FormTarget::Option(*index)).is_some()).count();
        assert!(visible < 40, "the list overflows the dialog");
        let grip = dialog.rect(D::WorkspaceRows, FormTarget::Grip(0));
        let layout = dialog.host.latest_layout();
        let body = layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part| matches!(part, OverlayPart::DialogBody(_)).then_some(*rect)).flatten()).unwrap();
        let x = grip.x + grip.width * 0.5;
        let mut t = dialog.t;
        let mut send = |dialog: &mut Mounted, phase, y: f32| {
            t += 50_000_000;
            let out = dialog.host.pointer_event(phase, PointerButton::Primary, [x, y], VIEWPORT, t);
            let _ = dialog.host.build_scene(VIEWPORT, 1.0, Some(false), t);
            inputs(out.into_ui_actions().collect())
        };
        send(&mut dialog, ContactPhase::Down, grip.y + grip.height * 0.5);
        send(&mut dialog, ContactPhase::Move, grip.y + grip.height * 0.5 + 12.0);
        for _ in 0..30 { send(&mut dialog, ContactPhase::Move, body.max_y() - 4.0); }
        let dropped = send(&mut dialog, ContactPhase::Up, body.max_y() - 4.0);
        let [WorkspaceInput::EditSwitcher { edit: SwitcherEdit::Move { id, before } }] = &dropped[..] else { panic!("{dropped:?}") };
        let target = before.as_ref().map_or(40, |before| before[1..].parse::<usize>().unwrap());
        assert_eq!(id, "w0");
        assert!(target > visible, "the edge scroll carried the drop to row {target}, past the {visible} rows first shown");
    }

    #[test]
    fn renaming_a_workspace_edits_its_row_in_place() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut view = manager(&loc);
        let mut prompt = ManagerPrompt::confirm("Rename", "", "Rename");
        prompt.name = Some("Photo".into());
        view.prompt = Some(prompt);
        view.prompt_action = Some(ManagerAction::Rename("photo".into()));
        view.prompt_id = 7;
        let mut dialog = Mounted::new(view);
        assert!(dialog.hit(D::PromptHeader(DialogHeaderAction::Primary), FormTarget::Activate).is_none(), "no alert covers the list");
        assert!(dialog.hit(D::RowName, FormTarget::Field).is_some(), "the renamed row hosts the name field");
        let key = |dialog: &mut Mounted, keysym: u32, text: &str| inputs(dialog.host.key_event(&KeyPress { keysym, utf8: text.into(),
            modifiers: KeyModifiers::default() }, dialog.t + 5).into_ui_actions().collect());
        for c in "Inks".chars() { assert!(key(&mut dialog, c as u32, &c.to_string()).is_empty(), "typing replaces the selected name in the row field"); }
        assert_eq!(key(&mut dialog, ctk::text_edit::KEYSYM_RETURN, ""),
            [WorkspaceInput::Submit { prompt: 7, name: "Inks".into(), description: None, choice: None }]);
        assert_eq!(key(&mut dialog, ctk::text_edit::KEYSYM_ESCAPE, ""), [WorkspaceInput::Cancel { prompt: 7 }]);
    }

    #[test]
    fn workspace_name_prompt_validates_the_draft_and_submits_it() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut view = manager(&loc);
        let mut prompt = ManagerPrompt::confirm("New Workspace", "", "Create");
        prompt.name = Some(String::new());
        view.prompt = Some(prompt);
        view.prompt_action = Some(ManagerAction::New);
        view.prompt_id = 9;
        let mut dialog = Mounted::new(view);
        assert!(dialog.hit(D::Header(DialogHeaderAction::Cancel), FormTarget::Activate).is_some(), "the manager stays painted under its prompt");
        assert!(dialog.click(D::PromptHeader(DialogHeaderAction::Primary), FormTarget::Activate).is_empty(), "an empty name cannot be saved");
        assert!(inputs(dialog.click(D::PromptName, FormTarget::Field)).is_empty());
        let typed: Vec<_> = "Inks".chars().flat_map(|c| dialog.host.key_event(&KeyPress { keysym: c as u32, utf8: c.to_string(),
            modifiers: KeyModifiers::default() }, dialog.t + 5).into_ui_actions().collect::<Vec<_>>()).collect();
        assert!(typed.is_empty(), "the draft stays in the field");
        dialog.show(|view| view.prompt.as_mut().unwrap().title = "New Workspace".into());
        assert_eq!(inputs(dialog.click(D::PromptHeader(DialogHeaderAction::Primary), FormTarget::Activate)),
            [WorkspaceInput::Submit { prompt: 9, name: "Inks".into(), description: Some(String::new()), choice: None }]);
        assert_eq!(inputs(dialog.click(D::PromptHeader(DialogHeaderAction::Cancel), FormTarget::Activate)), [WorkspaceInput::Cancel { prompt: 9 }]);
    }

    #[test]
    fn unpresented_workspace_dialog_update_cannot_retarget_presented_prompt_or_confirm_clicks() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut view = manager(&loc);
        let mut rename_prompt = ManagerPrompt::confirm("New Workspace", "", "Create");
        rename_prompt.name = Some("Inks".into());
        view.prompt = Some(rename_prompt);
        view.prompt_action = Some(ManagerAction::New);
        view.prompt_id = 11;
        let mut dialog = Mounted::new(view);
        let confirm_rect = dialog.rect(D::PromptHeader(DialogHeaderAction::Primary), FormTarget::Activate);
        let center = [confirm_rect.x + confirm_rect.width * 0.5, confirm_rect.y + confirm_rect.height * 0.5];

        let next = Arc::make_mut(dialog.snap.workspace_manager.as_mut().unwrap());
        next.prompt = Some(ManagerPrompt::confirm("Delete Keep B?", "", "Delete"));
        next.prompt_action = Some(ManagerAction::Delete("keep-b".into()));
        next.prompt_id = 12;
        dialog.t += 1_000_000;
        dialog.host.update_snapshot(Arc::new(dialog.snap.clone()), dialog.t);

        dialog.t += 1_000;
        let mut actions: Vec<_> = dialog.host.pointer_event(ContactPhase::Down, PointerButton::Primary, center, VIEWPORT, dialog.t).into_ui_actions().collect();
        actions.extend(dialog.host.pointer_event(ContactPhase::Up, PointerButton::Primary, center, VIEWPORT, dialog.t + 1).into_ui_actions());
        assert!(
            inputs(actions).is_empty(),
            "clicking Create on a presented New prompt after an unpresented Delete prompt arrives must not emit Delete's empty-name Submit"
        );

        let mut delete_a = manager(&loc);
        delete_a.prompt = Some(ManagerPrompt::confirm("Delete A?", "", "Delete"));
        delete_a.prompt_action = Some(ManagerAction::Delete("ws-a".into()));
        delete_a.prompt_id = 21;
        let mut delete_dialog = Mounted::new(delete_a);
        let delete_rect = delete_dialog.rect(D::PromptHeader(DialogHeaderAction::Primary), FormTarget::Activate);
        let delete_pt = [delete_rect.x + delete_rect.width * 0.5, delete_rect.y + delete_rect.height * 0.5];
        let next = Arc::make_mut(delete_dialog.snap.workspace_manager.as_mut().unwrap());
        next.prompt = Some(ManagerPrompt::confirm("Delete B?", "", "Delete"));
        next.prompt_action = Some(ManagerAction::Delete("ws-b".into()));
        next.prompt_id = 22;
        delete_dialog.t += 1_000_000;
        delete_dialog.host.update_snapshot(Arc::new(delete_dialog.snap.clone()), delete_dialog.t);
        delete_dialog.t += 1_000;
        let mut actions: Vec<_> = delete_dialog.host.pointer_event(ContactPhase::Down, PointerButton::Primary, delete_pt, VIEWPORT, delete_dialog.t).into_ui_actions().collect();
        actions.extend(delete_dialog.host.pointer_event(ContactPhase::Up, PointerButton::Primary, delete_pt, VIEWPORT, delete_dialog.t + 1).into_ui_actions());
        assert_eq!(
            inputs(actions),
            [WorkspaceInput::Submit { prompt: 21, name: String::new(), description: Some(String::new()), choice: None }]
        );

        let mut switch_dialog = Mounted::new(manager(&loc));
        let switch_rect = switch_dialog.rect(D::Header(DialogHeaderAction::Primary), FormTarget::Activate);
        let switch_pt = [switch_rect.x + switch_rect.width * 0.5, switch_rect.y + switch_rect.height * 0.5];
        let next = Arc::make_mut(switch_dialog.snap.workspace_manager.as_mut().unwrap());
        next.selected = Some("painter".into());
        switch_dialog.t += 1_000_000;
        switch_dialog.host.update_snapshot(Arc::new(switch_dialog.snap.clone()), switch_dialog.t);
        switch_dialog.t += 1_000;
        let mut actions: Vec<_> = switch_dialog.host.pointer_event(ContactPhase::Down, PointerButton::Primary, switch_pt, VIEWPORT, switch_dialog.t).into_ui_actions().collect();
        actions.extend(switch_dialog.host.pointer_event(ContactPhase::Up, PointerButton::Primary, switch_pt, VIEWPORT, switch_dialog.t + 1).into_ui_actions());
        assert_eq!(
            inputs(actions),
            [WorkspaceInput::Confirm { workspace: "painter".into(), page: ManagerPage::Workspaces, id: "photo".into() }]
        );
    }
}
