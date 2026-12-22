//! Shared workspace command/menu vocabulary. The store coordinator owns records;
//! UiSession owns availability and routes commands to the connected host service.
use crate::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkspaceCommand {
    Manage,
    New,
    ResetBrushes,
    ResetLayout { workspace: String },
    LayoutHistory { workspace: String },
    Switch { id: String },
    ShowInSwitcher { id: String, visible: bool },
    ManageToolbars,
    SaveToolbar { workspace: String, panel: Panel },
    NewToolbar { workspace: String, group: Option<u32> },
    ReadLayout,
    BrushLibraryOp { op: Box<crate::BrushLibraryOp> },
    Input { input: crate::WorkspaceInput },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceChoice {
    pub id: String,
    pub name: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ManagedWorkspace {
    pub id: String,
    pub name: String,
    /// Restore target for this host: latest built-in default or saved custom baseline.
    pub baseline: DockLayout,
    pub choices: Vec<WorkspaceChoice>,
    #[serde(default)]
    pub switcher: Vec<WorkspaceChoice>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub switcher_phone_grids: std::collections::BTreeMap<String, crate::PhoneGridLayout>,
}
impl WorkspaceCommand {
    pub fn target_workspace(&self) -> Option<&str> {
        match self {
            Self::ResetLayout { workspace }
            | Self::LayoutHistory { workspace }
            | Self::SaveToolbar { workspace, .. }
            | Self::NewToolbar { workspace, .. } => Some(workspace.as_str()),
            Self::Manage
            | Self::New
            | Self::ResetBrushes
            | Self::Switch { .. }
            | Self::ShowInSwitcher { .. }
            | Self::ManageToolbars
            | Self::ReadLayout
            | Self::BrushLibraryOp { .. }
            | Self::Input { .. } => None,
        }
    }
}
impl ManagedWorkspace {
    pub(crate) fn waits_for_idle(&self, command: &WorkspaceCommand) -> bool {
        match command {
            WorkspaceCommand::Switch { id } => *id != self.id,
            WorkspaceCommand::New
            | WorkspaceCommand::ResetBrushes
            | WorkspaceCommand::ResetLayout { .. }
            | WorkspaceCommand::LayoutHistory { .. } => true,
            _ => false,
        }
    }
    pub(crate) fn menu(&self, idle: bool, can_reset: bool, localizer: &Localizer) -> ContextMenuItem {
        let command = |label: &str, command: WorkspaceCommand, available: bool| {
            let enabled = available && (idle || !self.waits_for_idle(&command));
            let mut item = ContextMenuItem::command(label, UiAction::WorkspaceManager { command });
            item.enabled = enabled;
            item
        };
        let mut choices = vec![WorkspaceChoice {
            id: self.id.clone(),
            name: self.name.clone(),
        }];
        choices.extend(
            self.choices
                .iter()
                .filter(|w| w.id != self.id)
                .take(5)
                .cloned(),
        );
        let choices = choices
            .into_iter()
            .map(|choice| {
                let selected = choice.id == self.id;
                command(
                    &choice.name,
                    WorkspaceCommand::Switch { id: choice.id },
                    true,
                ).radio(selected)
            })
            .collect();
        let mut menu = ContextMenuItem::submenu(
            &localizer.text(MessageId::WORKSPACE_WORKSPACES),
            vec![
                choices,
                vec![
                    command(&localizer.text(MessageId::WORKSPACE_ACTION_NEW_WORKSPACE), WorkspaceCommand::New, true),
                    command(&localizer.text(MessageId::WORKSPACE_ACTION_MANAGE_WORKSPACES), WorkspaceCommand::Manage, true),
                ],
                vec![
                    command(
                        &localizer.text(MessageId::WORKSPACE_ACTION_LAYOUT_HISTORY),
                        WorkspaceCommand::LayoutHistory { workspace: self.id.clone() },
                        true,
                    ),
                    command(
                        &localizer.text(MessageId::WORKSPACE_ACTION_RESTORE_STARTING_LAYOUT),
                        WorkspaceCommand::ResetLayout { workspace: self.id.clone() },
                        can_reset,
                    ),
                ],
                vec![command(
                    &localizer.text(MessageId::WORKSPACE_ACTION_RESET_ALL_BRUSHES),
                    WorkspaceCommand::ResetBrushes,
                    true,
                )],
            ],
        );
        menu.page = Some(crate::MenuPageId::Workspaces);
        menu
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_visibility_menu_items_stay_open_while_navigation_closes() {
        let localization = Localizer::shared(UiLanguage::English);
        let workspace = ManagedWorkspace {
            id: "current".into(), name: "Current".into(), baseline: DockLayout::default(),
            switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: vec![WorkspaceChoice { id: "other".into(), name: "Other".into() }],
        };
        let menu = workspace.menu(true, true, &localization);
        for item in menu.sections.iter().flatten() {
            assert_eq!(serde_json::to_value(item).unwrap()["keep_open"], false, "{:?}", item.action);
        }
        for visible in [false, true] {
            let command = WorkspaceCommand::ShowInSwitcher { id: "other".into(), visible };
            let mut item = ContextMenuItem::command("Other", UiAction::WorkspaceManager { command: command.clone() });
            item.selected = Some(!visible);
            let serialized = serde_json::to_value(&item).unwrap();
            assert_eq!(serialized["keep_open"], true);
            assert_eq!(serialized["selected"], !visible);
            assert_eq!(serialized["action"], serde_json::to_value(UiAction::WorkspaceManager { command }).unwrap());
        }
    }

    #[test]
    fn workspace_menu_localizes_actions_and_preserves_literal_choice_names() {
        let en = Localizer::shared(UiLanguage::English);
        let ja = Localizer::shared(UiLanguage::Japanese);
        let workspace = ManagedWorkspace {
            id: "current".into(), name: "Workspaces {$name}".into(), baseline: DockLayout::default(),
            switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: vec![WorkspaceChoice { id: "other".into(), name: "New Workspace… 日本語".into() }],
        };
        let english = workspace.menu(false, true, &en);
        let japanese = workspace.menu(false, true, &ja);
        assert_eq!(japanese.label, ja.text(MessageId::WORKSPACE_WORKSPACES).as_ref());
        assert_ne!(english.label, japanese.label);
        assert_eq!(japanese.sections[0][0].label, workspace.name);
        assert_eq!(japanese.sections[0][1].label, workspace.choices[0].name);
        for (english, japanese) in english.sections.iter().flatten().zip(japanese.sections.iter().flatten()) {
            assert_eq!(english.action, japanese.action);
            assert_eq!(english.selected, japanese.selected);
            assert_eq!(english.enabled, japanese.enabled);
        }
        let actions = [
            (1, 0, MessageId::WORKSPACE_ACTION_NEW_WORKSPACE, WorkspaceCommand::New),
            (1, 1, MessageId::WORKSPACE_ACTION_MANAGE_WORKSPACES, WorkspaceCommand::Manage),
            (2, 0, MessageId::WORKSPACE_ACTION_LAYOUT_HISTORY, WorkspaceCommand::LayoutHistory { workspace: "current".into() }),
            (2, 1, MessageId::WORKSPACE_ACTION_RESTORE_STARTING_LAYOUT, WorkspaceCommand::ResetLayout { workspace: "current".into() }),
            (3, 0, MessageId::WORKSPACE_ACTION_RESET_ALL_BRUSHES, WorkspaceCommand::ResetBrushes),
        ];
        for (section, row, label, command) in actions {
            let item = &japanese.sections[section][row];
            assert_eq!(item.label, ja.text(label).as_ref());
            assert_eq!(item.action, Some(UiAction::WorkspaceManager { command }));
        }
    }
}
