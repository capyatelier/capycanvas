use crate::*;
use layer_ui::Panel;

impl<S: WorkspaceStore> WorkspaceManager<S> {
    pub fn toolbar_details(&self, panel: Panel, idle: bool) -> Result<ManagerDetails, StoreError> {
        if panel.kind() != layer_ui::PanelKind::Tiles {
            return Err(StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::ChooseAToolbar));
        }
        let current = self
            .current()
            .ok_or_else(|| StoreError::known(ErrorKind::InvalidData, WorkspaceRefusal::NoWorkspaceIsActive))?;
        let layout = current.layout()?;
        let config = layout.panel(panel).map_err(StoreError::invalid)?;
        let visible = layout.panel_group(panel).is_some();
        Ok(ManagerDetails {
            title: config.title_localized(&self.localization()),
            description: message(&self.localization(), layer_ui::MessageId::WORKSPACE_TOOLBAR_IN, &[("name", self.display_name(&current.id, &current.metadata))]),
            preview: None,
            actions: toolbar_actions(&self.localization(), panel, visible, idle),
        })
    }
    pub fn rows(&self, page: ManagerPage, query: &str, now: u64) -> Vec<WorkspaceRow> {
        if page == ManagerPage::History {
            return Vec::new();
        }
        if page == ManagerPage::ThisWorkspace {
            let Some(entity) = self.current() else {
                return Vec::new();
            };
            let Ok(layout) = entity.layout() else {
                return Vec::new();
            };
            return layout
                .panels
                .iter()
                .filter(|p| p.id.kind() == layer_ui::PanelKind::Tiles)
                .filter(|p| layer_ui::normalize_search(&p.title_localized(&self.localization())).contains(&layer_ui::normalize_search(query)))
                .map(|p| WorkspaceRow {
                    id: serde_json::to_string(&p.id).unwrap(),
                    title: p.title_localized(&self.localization()),
                    subtitle: if layout.panel_group(p.id).is_some() {
                        self.localization().text(layer_ui::MessageId::WORKSPACE_VISIBLE).to_string()
                    } else {
                        self.localization().text(layer_ui::MessageId::WORKSPACE_HIDDEN).to_string()
                    },
                    current: false,
                    actions: Vec::new(),
                    options: Vec::new(),
                    pin: None,
                })
                .collect();
        }
        let active = self.active_id();
        let mut items = self.items();
        let order = self.workspace_ids();
        items.sort_by_key(|i| {
            let rank = if page == ManagerPage::Workspaces {
                order
                    .iter()
                    .position(|id| id == &i.id)
                    .unwrap_or(usize::MAX)
            } else if i.metadata.builtin {
                0
            } else {
                1
            };
            (rank, name_key(&i.metadata.name))
        });
        items
            .into_iter()
            .filter(|i| {
                i.metadata.kind
                    == match page {
                        ManagerPage::Workspaces => ItemKind::Workspace,
                        _ => ItemKind::Toolbar,
                    }
            })
            .filter(|i| {
                layer_ui::normalize_search(&format!("{} {} {}", self.summary_display_name(i), i.metadata.name, i.metadata.description))
                    .contains(&layer_ui::normalize_search(query))
            })
            .map(|i| {
                let subtitle = if active.as_ref() == Some(&i.id) {
                    self.localization().text(layer_ui::MessageId::WORKSPACE_CURRENT_WORKSPACE).to_string()
                } else if i
                    .claim
                    .as_ref().is_some_and(|c| c.owner != self.owner && c.expires_at_ms > now)
                {
                    self.localization().text(layer_ui::MessageId::WORKSPACE_OPEN_IN_ANOTHER_WINDOW).to_string()
                } else if i.metadata.builtin {
                    self.localization().text(layer_ui::MessageId::WORKSPACE_INCLUDED_WITH_CAPYCANVAS).to_string()
                } else if i.metadata.kind == ItemKind::Workspace {
                    String::new()
                } else {
                    i.metadata.description.clone()
                };
                WorkspaceRow {
                    id: i.id.clone(),
                    title: self.summary_display_name(&i),
                    subtitle,
                    current: false,
                    actions: Vec::new(),
                    options: Vec::new(),
                    pin: None,
                }
            })
            .collect()
    }
    /// Compact managers can show every row's actions without loading retained
    /// history or toolbar contents. Details use the same availability policy.
    pub fn summary_actions(&self, item: &ItemSummary, idle: bool, now: u64) -> Vec<ManagerButton> {
        self.metadata_actions(&item.id, &item.metadata, item.claim.as_ref(), idle, now)
    }
    fn metadata_actions(
        &self,
        id: &String,
        metadata: &Metadata,
        claim: Option<&Claim>,
        idle: bool,
        now: u64,
    ) -> Vec<ManagerButton> {
        let current = self.active_id().as_ref() == Some(id);
        let elsewhere = claim.is_some_and(|c| c.owner != self.owner && c.expires_at_ms > now);
        let available = !elsewhere;
        let mut actions = Vec::new();
        let mut add =
            |action, enabled, primary| actions.push(ManagerButton::new(&self.localization(), action, enabled, primary));
        match metadata.kind {
            ItemKind::Workspace => {
                add(
                    if elsewhere {
                        ManagerAction::SwitchToWindow(id.clone())
                    } else {
                        ManagerAction::Switch(id.clone())
                    },
                    idle && !current,
                    true,
                );
                if !metadata.builtin {
                    add(ManagerAction::Rename(id.clone()), available, false);
                }
                add(ManagerAction::Export(id.clone()), available && idle, false);
                add(
                    ManagerAction::Delete(id.clone()),
                    available && idle && !metadata.builtin,
                    false,
                );
            }
            ItemKind::Toolbar => {
                add(ManagerAction::AddToolbar(id.clone()), idle, true);
                add(
                    ManagerAction::UpdateToolbar(id.clone()),
                    available && idle,
                    false,
                );
                if available {
                    add(ManagerAction::Rename(id.clone()), true, false);
                    add(ManagerAction::Export(id.clone()), idle, false);
                    add(ManagerAction::Delete(id.clone()), true, false);
                }
            }
        }
        if current && let Some(primary) = actions.first_mut() {
            primary.label = self.localization().text(layer_ui::MessageId::WORKSPACE_CURRENT_WORKSPACE).to_string();
        }
        actions
    }
    pub fn details(&self, stored: &StoredEntity, idle: bool, now: u64) -> ManagerDetails {
        let entity = &stored.entity;
        let preview = match &entity.content {
            HeadContent::Workspace { head, .. } => Some(head.layout().clone()),
            HeadContent::Toolbar { .. } => None,
        };
        let mut description = entity.metadata.description.clone();
        if entity.metadata.builtin {
            description = message(&self.localization(), layer_ui::MessageId::WORKSPACE_INCLUDED_DESCRIPTION, &[("description", description)]);
        }
        ManagerDetails {
            title: self.display_name(&entity.id, &entity.metadata),
            description: description.trim().into(),
            preview,
            actions: self.metadata_actions(
                &entity.id,
                &entity.metadata,
                stored.claim.as_ref(),
                idle,
                now,
            ),
        }
    }
}
pub fn toolbar_actions(localization: &layer_ui::Localizer, panel: Panel, visible: bool, idle: bool) -> Vec<ManagerButton> {
    [
        ManagerAction::ShowToolbar(panel, !visible),
        ManagerAction::RenameToolbar(panel),
        ManagerAction::DuplicateToolbar(panel),
        ManagerAction::SaveToolbar(panel),
        ManagerAction::ReplaceToolbar(panel),
        ManagerAction::DeleteToolbar(panel),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, action)| ManagerButton::new(localization, action, idle, index == 0))
    .collect()
}
/// Calendar dates are presentation only, never conflict/ownership ordering.
pub fn date(timestamp_ms: u64) -> String {
    // Civil date from days since Unix epoch; supports native and Wasm without a
    // timezone library or host-dependent date arithmetic in manager policy.
    let z = (timestamp_ms / 86_400_000) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    format!("{:04}-{:02}-{:02}", y + i64::from(m <= 2), m, d)
}

pub(crate) fn message(localization: &layer_ui::Localizer, id: layer_ui::MessageId, values: &[(&str, String)]) -> String {
    let mut args = layer_ui::FluentArgs::new();
    for (name, value) in values { args.set(*name, value.as_str()); }
    localization.format(id, &args)
}

pub(crate) fn name_list(localization: &layer_ui::Localizer, names: &[String]) -> String {
    let mut args = layer_ui::FluentArgs::new();
    for (key, name) in ["first", "second", "third"].into_iter().zip(names) { args.set(key, name.as_str()); }
    args.set("others", names.len().saturating_sub(3));
    localization.format(match names.len() {
        1 => layer_ui::MessageId::WORKSPACE_HISTORY_LIST_ONE,
        2 => layer_ui::MessageId::WORKSPACE_HISTORY_LIST_TWO,
        3 => layer_ui::MessageId::WORKSPACE_HISTORY_LIST_THREE,
        _ => layer_ui::MessageId::WORKSPACE_HISTORY_LIST_MORE,
    }, &args)
}
