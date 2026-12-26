use crate::{ContextMenu, ContextMenuItem, DockLayout, Localizer, MessageId, Panel, UiAction, WorkspaceCommand};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagerPage {
    Workspaces,
    History,
    ThisWorkspace,
    ToolbarLibrary,
}
impl ManagerPage {
    pub fn toolbar(self) -> bool { matches!(self,Self::ThisWorkspace | Self::ToolbarLibrary) }
    pub fn dialog(self) -> crate::DialogIntent {
        crate::DialogIntent::editor(Some(if self.toolbar() { crate::DialogPrimary::Close } else { crate::DialogPrimary::Action }))
    }
    pub fn label(self, localization: &crate::Localizer) -> String {
        match self {
            Self::Workspaces => localization.text(crate::MessageId::WORKSPACE_WORKSPACES).to_string(),
            Self::History => localization.text(crate::MessageId::WORKSPACE_LAYOUT_HISTORY).to_string(),
            Self::ThisWorkspace => localization.text(crate::MessageId::WORKSPACE_THIS_WORKSPACE).to_string(),
            Self::ToolbarLibrary => localization.text(crate::MessageId::WORKSPACE_SAVED_TOOLBARS).to_string(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ManagerAction {
    New,
    SaveAsNew,
    RetryStorage,
    IgnoreConflict,
    RecoverInterrupted,
    Switch(String),
    SwitchToWindow(String),
    Rename(String),
    Reset(String),
    ResetBrushes,
    History(String),
    Export(String),
    Delete(String),
    AddToolbar(String),
    UpdateToolbar(String),
    NewToolbar(Option<u32>),
    ShowToolbar(Panel, bool),
    RenameToolbar(Panel),
    DuplicateToolbar(Panel),
    SaveToolbar(Panel),
    ReplaceToolbar(Panel),
    DeleteToolbar(Panel),
}
impl ManagerAction {
    pub fn label(&self, localization: &crate::Localizer) -> String {
        match self {
            Self::New => localization.text(crate::MessageId::WORKSPACE_ACTION_NEW_WORKSPACE).to_string(),
            Self::SaveAsNew => localization.text(crate::MessageId::WORKSPACE_ACTION_SAVE_AS_NEW_WORKSPACE).to_string(),
            Self::RetryStorage => localization.text(crate::MessageId::WORKSPACE_ACTION_RETRY_STORAGE).to_string(),
            Self::IgnoreConflict => localization.text(crate::MessageId::WORKSPACE_ACTION_IGNORE).to_string(),
            Self::RecoverInterrupted => localization.text(crate::MessageId::WORKSPACE_ACTION_RECOVER_INTERRUPTED_CHANGES).to_string(),
            Self::Switch(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_SWITCH).to_string(),
            Self::SwitchToWindow(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_SWITCH_TO_WINDOW).to_string(),
            Self::Rename(_) | Self::RenameToolbar(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_RENAME).to_string(),
            Self::DuplicateToolbar(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_DUPLICATE).to_string(),
            Self::ResetBrushes => localization.text(crate::MessageId::WORKSPACE_ACTION_RESET_ALL_BRUSHES).to_string(),
            Self::Reset(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_RESTORE_STARTING_LAYOUT).to_string(),
            Self::History(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_LAYOUT_HISTORY).to_string(),
            Self::Export(_) => localization.text(crate::MessageId::COMMAND_EXPORT_DOCUMENT).to_string(),
            Self::Delete(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_DELETE).to_string(),
            Self::AddToolbar(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_ADD_TO_WORKSPACE).to_string(),
            Self::UpdateToolbar(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_UPDATE_FROM_WORKSPACE).to_string(),
            Self::NewToolbar(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_NEW_TOOLBAR).to_string(),
            Self::ShowToolbar(_, true) => localization.text(crate::MessageId::WORKSPACE_ACTION_SHOW).to_string(),
            Self::ShowToolbar(_, false) => localization.text(crate::MessageId::WORKSPACE_ACTION_HIDE).to_string(),
            Self::SaveToolbar(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_SAVE_TO_TOOLBAR_LIBRARY).to_string(),
            Self::ReplaceToolbar(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_REPLACE_FROM_LIBRARY).to_string(),
            Self::DeleteToolbar(_) => localization.text(crate::MessageId::WORKSPACE_ACTION_DELETE_TOOLBAR).to_string(),
        }
    }
    pub fn destructive(&self) -> bool {
        matches!(self, Self::Delete(_) | Self::DeleteToolbar(_))
    }
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ManagerButton {
    pub action: ManagerAction,
    pub label: String,
    pub enabled: bool,
    pub primary: bool,
}
impl ManagerButton {
    pub fn new(localization: &crate::Localizer, action: ManagerAction, enabled: bool, primary: bool) -> Self {
        Self {
            label: action.label(localization),
            action,
            enabled,
            primary,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WorkspacePin {
    pub label: String,
    pub icon: String,
    pub selected: bool,
    pub enabled: bool,
    pub edit: SwitcherEdit,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WorkspaceRow {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub current: bool,
    pub actions: Vec<ManagerButton>,
    pub options: Vec<ManagerButton>,
    pub pin: Option<WorkspacePin>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ManagerDetails {
    pub title: String,
    pub description: String,
    pub preview: Option<DockLayout>,
    pub actions: Vec<ManagerButton>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ManagerChoice {
    pub id: String,
    pub label: String,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ManagerPrompt {
    pub title: String,
    pub message: String,
    pub confirm: String,
    pub cancel: Option<String>,
    pub destructive: bool,
    pub name: Option<String>,
    pub description: Option<String>,
    pub choice_label: Option<String>,
    pub choices: Vec<ManagerChoice>,
    pub selected: Option<String>,
}
impl ManagerPrompt {
    pub fn dialog_intent(&self) -> crate::DialogIntent {
        if self.name.is_some() || self.description.is_some() || !self.choices.is_empty() {
            crate::DialogIntent::alert_editor(Some(crate::DialogPrimary::Action), false)
        } else { crate::DialogIntent::alert() }
    }
    pub fn confirm(
        title: impl Into<String>,
        message: impl Into<String>,
        confirm: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            confirm: confirm.into(),
            cancel: None,
            destructive: false,
            name: None,
            description: None,
            choice_label: None,
            choices: Vec::new(),
            selected: None,
        }
    }
    pub fn choices(
        mut self,
        label: impl Into<String>,
        choices: Vec<ManagerChoice>,
        selected: Option<String>,
    ) -> Self {
        self.selected = selected.or_else(|| choices.first().map(|c| c.id.clone()));
        self.choice_label = Some(label.into());
        self.choices = choices;
        self
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SwitcherEdit {
    Show { id: String, visible: bool },
    Toggle { id: String },
    Move { id: String, before: Option<String> },
}
/// Another window owns this workspace; the host brings that window forward.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FocusTarget {
    pub id: String,
    pub owner: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Default)]
pub struct WorkspaceView {
    pub dialog: Option<crate::DialogIntent>,
    pub details_requested: bool,
    pub status: Option<ManagerStatus>,
    pub ready: bool,
    pub busy: bool,
    pub loading: bool,
    pub dirty: bool,
    pub saving: bool,
    pub owner_lost: bool,
    pub conflict_id: u64,
    pub closing: bool,
    pub closed: bool,
    pub id: Option<String>,
    pub name: String,
    pub owner: String,
    pub page: Option<ManagerPage>,
    pub title: String,
    pub intro: String,
    pub query: String,
    pub rows: Vec<WorkspaceRow>,
    pub selected: Option<String>,
    pub details: Option<ManagerDetails>,
    pub primary: String,
    pub enabled: bool,
    #[serde(serialize_with = "serialize_prompt")]
    pub prompt: Option<ManagerPrompt>,
    pub prompt_action: Option<ManagerAction>,
    pub prompt_id: u64,
    pub error: Option<String>,
    pub interrupted: usize,
    pub focus_window: Option<FocusTarget>,
    /// Persistently pinned choices, used by the manager's visibility controls.
    pub switcher: Vec<WorkspaceRow>,
    /// Header choices, including the current workspace when it is unpinned.
    pub switcher_display: Vec<WorkspaceRow>,
    pub switcher_options_label: String,
    pub switcher_options: crate::ContextMenu,
    pub switcher_menu: crate::ContextMenu,
    pub order: Vec<String>,
    pub switcher_busy: bool,
    pub switcher_error: Option<String>,
    pub switcher_revision: u64,
    pub copy: ManagerCopy,
}
pub const WORKSPACE_TOOLBAR_PANES: [f32; 2] = [280., crate::PANEL_MIN_WIDTH];

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ManagerCopy {
    pub new_workspace: String,
    pub new_toolbar: String,
    pub delete: String,
    pub more: String,
    pub name: String,
    pub description: String,
    pub cancel: String,
    pub close: String,
    pub no_items: String,
    pub search: String,
    pub name_invalid: String,
    pub pages: [String; 2],
}
impl ManagerCopy {
    pub const TOOLBAR_PAGES: [ManagerPage; 2] = [ManagerPage::ThisWorkspace, ManagerPage::ToolbarLibrary];
    pub fn new(localization: &Localizer) -> Self {
        let text = |id| localization.text(id).to_string();
        Self {
            new_workspace: ManagerAction::New.label(localization),
            new_toolbar: ManagerAction::NewToolbar(None).label(localization),
            delete: text(MessageId::COMMON_DELETE),
            more: text(MessageId::COMMON_MORE),
            name: text(MessageId::COMMON_NAME),
            description: text(MessageId::COMMON_DESCRIPTION),
            cancel: text(MessageId::COMMON_CANCEL),
            close: text(MessageId::COMMON_CLOSE),
            no_items: text(MessageId::NATIVE_HEADER_NO_ITEMS),
            search: text(MessageId::COLOR_FEATURES_PROFILE_SEARCH),
            name_invalid: text(MessageId::WORKSPACE_REFUSAL_ENTER_A_NAME_OF_1_100_CHARACTERS_WITHOUT_LEADING_OR_TRAILING_SPACES),
            pages: Self::TOOLBAR_PAGES.map(|page| page.label(localization)),
        }
    }
}
fn serialize_prompt<S: serde::Serializer>(prompt: &Option<ManagerPrompt>, serializer: S) -> std::result::Result<S::Ok,S::Error> {
    #[derive(Serialize)]
    struct View<'a> { dialog: crate::DialogIntent, #[serde(flatten)] prompt: &'a ManagerPrompt }
    prompt.as_ref().map(|prompt| View { dialog:prompt.dialog_intent(),prompt }).serialize(serializer)
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ManagerStatus {
    pub text: String,
    pub error: bool,
    pub actions: Vec<ManagerButton>,
}
impl WorkspaceView {
    pub fn present_status(&mut self, localization: &crate::Localizer, error_actions: Vec<ManagerButton>) {
        if let Some(text) = self.error.clone() {
            self.status = Some(ManagerStatus { text, error: true, actions: error_actions });
        } else if self.interrupted > 0 && !self.busy {
            let button = ManagerButton::new(localization, ManagerAction::RecoverInterrupted, true, true);
            let text = format!("{} · {}", self.interrupted, button.label);
            self.status = Some(ManagerStatus { text, error: false, actions: vec![button] });
        } else {
            self.status = None;
        }
    }
    pub fn dialog_open(&self) -> bool { self.page.is_some() || self.prompt.is_some() }
    pub fn presented(&self) -> bool { self.dialog_open() || self.status.is_some() }
    pub fn row_menu(&self, index: usize, localization: &Localizer) -> Option<ContextMenu> {
        let row = self.rows.get(index)?;
        let workspace = self.id.as_ref()?;
        let options = row.options.iter().map(|button| {
            let mut item = ContextMenuItem::command(
                button.label.clone(),
                input_action(WorkspaceInput::Action {
                    workspace: workspace.clone(),
                    action: button.action.clone(),
                }),
            );
            item.enabled = button.enabled;
            item
        }).collect();
        let moves = self.order.iter().position(|id| id == &row.id).map_or_else(Vec::new, |at| {
            let up = at.checked_sub(1).map(|before| self.order.get(before).cloned());
            let down = (at + 1 < self.order.len()).then(|| self.order.get(at + 2).cloned());
            [(MessageId::NATIVE_HEADER_MOVE_UP, up), (MessageId::NATIVE_HEADER_MOVE_DOWN, down)].into_iter().map(|(label, before)| {
                let edit = SwitcherEdit::Move { id: row.id.clone(), before: before.clone().flatten() };
                let mut item = ContextMenuItem::command(localization.text(label).to_string(), input_action(WorkspaceInput::EditSwitcher { edit }));
                item.enabled = before.is_some() && !self.switcher_busy;
                item
            }).collect()
        });
        let sections: Vec<Vec<ContextMenuItem>> = [options, moves].into_iter().filter(|items: &Vec<_>| !items.is_empty()).collect();
        (!sections.is_empty()).then(|| ContextMenu { title: row.title.clone(), sections })
    }
    pub fn needs_attention(&self) -> bool {
        self.dialog_open()
            || self.error.is_some()
            || self.owner_lost
            || self.status.as_ref().is_some_and(|status| status.error)
    }
}
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ManagerLayout { pub toolbar: bool, pub single_pane: bool, pub subpage: bool }
impl WorkspaceView {
    pub fn dialog_layout(&self, page: bool) -> ManagerLayout {
        let toolbar=self.page.is_some_and(ManagerPage::toolbar);
        let single_pane=toolbar && page;
        ManagerLayout { toolbar,single_pane,subpage:single_pane && self.details_requested }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkspaceInput {
    OpenDetails,
    PageList,
    Open {
        page: ManagerPage,
    },
    Select {
        id: Option<String>,
    },
    Search {
        query: String,
    },
    Cancel {
        prompt: u64,
    },
    Dismiss,
    Confirm {
        workspace: String,
        page: ManagerPage,
        id: String,
    },
    Form {
        action: ManagerAction,
    },
    Action {
        workspace: String,
        action: ManagerAction,
    },
    Choose {
        prompt: u64,
        choice: String,
    },
    Submit {
        prompt: u64,
        #[serde(default)]
        name: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        choice: Option<String>,
    },
    Switch {
        id: String,
    },
    EditSwitcher {
        edit: SwitcherEdit,
    },
    RefreshSwitcher,
    Focus,
    Retry,
    IgnoreConflict {
        workspace: String,
        conflict: u64,
    },
    Suspend,
    Close,
    Resume,
    DiscardClose,
    Detach,
    FocusFailed {
        error: String,
    },
    Import {
        path: String,
        kind: PackageKind,
    },
    Export {
        id: String,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageKind {
    WorkspaceBackup,
    Toolbar,
}
impl PackageKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::WorkspaceBackup => "Workspace Backup",
            Self::Toolbar => "Saved Toolbar",
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            Self::WorkspaceBackup => "capyworkspace",
            Self::Toolbar => "capytoolbar",
        }
    }
}

pub fn input_action(input: WorkspaceInput) -> UiAction {
    UiAction::WorkspaceManager { command: WorkspaceCommand::Input { input } }
}

fn command(label: String, command: WorkspaceCommand, selected: Option<bool>) -> ContextMenuItem {
    let mut item = ContextMenuItem::command(label, UiAction::WorkspaceManager { command });
    item.selected = selected;
    item
}

impl WorkspaceView {
    pub fn present_manager_rows(&mut self, localization: &Localizer, pins: &[String]) {
        if self.page != Some(ManagerPage::Workspaces) { return; }
        self.rows.sort_by_key(|row| self.order.iter().position(|id| id == &row.id).unwrap_or(usize::MAX));
        for row in &mut self.rows {
            row.options = row.actions.iter().filter(|button| button.enabled && matches!(button.action, ManagerAction::Rename(_) | ManagerAction::Export(_) | ManagerAction::Delete(_))).cloned().collect();
            let selected = pins.contains(&row.id);
            row.pin = Some(WorkspacePin {
                label: localization.text(if selected { MessageId::WORKSPACE_HIDE_FROM_TOP_BAR } else { MessageId::WORKSPACE_SHOW_IN_TOP_BAR }).to_string(),
                icon: if selected { "pin" } else { "pin-outline" }.into(),
                selected,
                enabled: false,
                edit: SwitcherEdit::Toggle { id: row.id.clone() },
            });
        }
        self.update_switcher_menu_availability();
    }

    pub fn present_switcher_menus(&mut self, localization: &Localizer, rows: Vec<WorkspaceRow>) {
        self.switcher_options_label = localization.text(MessageId::WORKSPACE_SWITCHER_OPTIONS).to_string();
        let visibility_label = localization.text(MessageId::WORKSPACE_SHOW_IN_TOP_BAR).to_string();
        let choices: Vec<_> = rows.into_iter().map(|row| {
            let visible = self.switcher.iter().any(|pinned| pinned.id == row.id);
            command(row.title, WorkspaceCommand::ShowInSwitcher { id: row.id, visible: !visible }, Some(visible))
        }).collect();
        let manage = command(localization.text(MessageId::WORKSPACE_ACTION_MANAGE_WORKSPACES).to_string(),
            WorkspaceCommand::Manage, None);
        self.switcher_options = ContextMenu {
            title: visibility_label.clone(),
            sections: vec![choices.clone(), vec![manage.clone()]],
        };
        let submenu = ContextMenuItem {
            page: None,
            label: visibility_label, icon: None, selected: None, exclusive: false, action: None, enabled: true,
            hint: String::new(), tooltip: None, bindings: Vec::new(), sections: vec![choices],
        };
        self.switcher_menu = ContextMenu {
            title: localization.text(MessageId::WORKSPACE_WORKSPACES).to_string(),
            sections: vec![self.switcher_display.iter().map(|row| {
                ContextMenuItem::command(row.title.clone(), UiAction::WorkspaceManager {
                    command: WorkspaceCommand::Switch { id: row.id.clone() },
                }).radio(row.current)
            }).collect(), vec![submenu], vec![manage]],
        };
        self.update_switcher_menu_availability();
    }

    pub fn update_switcher_menu_availability(&mut self) {
        fn update(menu: &mut [Vec<ContextMenuItem>], available: bool, editing: bool) {
            for item in menu.iter_mut().flatten() {
                item.enabled = match &item.action {
                    Some(UiAction::WorkspaceManager { command: WorkspaceCommand::ShowInSwitcher { .. } })
                    | None => editing,
                    _ => available,
                };
                update(&mut item.sections, available, editing);
            }
        }
        let available = self.ready && !self.busy && !self.closing && self.page.is_none() && self.prompt.is_none();
        let editing = available && !self.switcher_busy;
        update(&mut self.switcher_options.sections, available, editing);
        update(&mut self.switcher_menu.sections, available, editing);
        let renaming = self.page == Some(ManagerPage::Workspaces)
            && matches!(self.prompt_action, Some(ManagerAction::Rename(_)));
        let manager_editing = self.ready && !self.closing && (renaming || (!self.busy && self.prompt.is_none()));
        for pin in self.rows.iter_mut().filter_map(|row| row.pin.as_mut()) {
            pin.enabled = manager_editing;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_recovery_offer_does_not_need_attention_while_modal_and_errors_do() {
        let loc = Localizer::shared(crate::UiLanguage::English);
        let mut view = WorkspaceView { interrupted: 2, ..Default::default() };
        view.present_status(&loc, Vec::new());
        assert!(view.status.as_ref().is_some_and(|s| !s.error && !s.actions.is_empty()));
        assert!(!view.needs_attention(), "passive recovery offer must not interrupt launch");

        view.error = Some("storage failed".into());
        view.present_status(&loc, vec![ManagerButton::new(&loc, ManagerAction::RetryStorage, true, true)]);
        assert!(view.needs_attention());
        view.error = None;
        view.present_status(&loc, Vec::new());
        assert!(!view.needs_attention());

        view.prompt = Some(ManagerPrompt::confirm("Recover", "Choose", "OK"));
        assert!(view.needs_attention());
        view.prompt = None;

        view.page = Some(ManagerPage::Workspaces);
        assert!(view.needs_attention());
        view.page = None;

        view.owner_lost = true;
        assert!(view.needs_attention());
    }
}
