use crate::{ColorFeatureError, ContextMenuItem, DialogIntent, ExportProfile, Localizer, UiAction, UiChange, UiSession, color_feature_copy::ProfileCopy, regions,
    profile_library::{ProfileEntry, ProfilePickerPurpose, ProfilePickerSaved, ProfilePurpose, picker_inventory}};
use layer_core::color::{ColorProfile, ProfileChannels, RgbSpace};
use layer_render::CanvasRenderer;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedProfile {
    pub id: String,
    pub name: String,
    pub channels: Option<ProfileChannels>,
    pub visible: bool,
    pub issue: Option<ColorFeatureError>,
}

impl SavedProfile {
    fn metadata(&self) -> ProfileEntry {
        ProfileEntry { id: self.id.clone(), bytes: 0, name: self.name.clone(), channels: self.channels, profile: None, issue: self.issue.clone() }
    }
    pub fn display_name(&self, localizer: &Localizer) -> String { self.metadata().display_name(localizer) }
    pub fn matches(&self, query: &str, localizer: &Localizer) -> bool { self.metadata().matches(query, localizer) }
    pub fn description(&self, localizer: &Localizer) -> String {
        self.issue.as_ref().map(|reason| reason.profile_message(localizer))
            .unwrap_or_else(|| crate::color_feature_copy::profile_visibility(localizer, self.channels, self.visible))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProfileTarget { Export { id: u32 }, Interpret { id: u32 }, Proof }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SavedProfileAction {
    Use { target: ProfileTarget, id: String },
    Add { target: Option<ProfileTarget> },
    Manage,
    Show { id: String, visible: bool },
    Remove { id: String },
    Search { query: String },
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavedProfileRequest {
    List,
    Use { target: ProfileTarget, id: String },
    Add { target: Option<ProfileTarget> },
    Show { id: String, visible: bool },
    Remove { id: String },
}

#[derive(Default)]
pub(crate) struct SavedProfiles {
    entries: Arc<[SavedProfile]>,
    requests: Vec<SavedProfileRequest>,
    manager: Option<Manager>,
}

#[derive(Default)]
struct Manager {
    query: String,
    busy: bool,
    error: Option<ColorFeatureError>,
}

#[derive(Debug, PartialEq)]
pub struct ProfileManagerRow {
    pub id: String,
    pub name: String,
    pub description: String,
    pub visible: bool,
}

#[derive(Debug, PartialEq)]
pub struct ProfileManagerView {
    pub dialog: DialogIntent,
    pub size: [f32; 2],
    pub title: Arc<str>,
    pub help: Arc<str>,
    pub add: Arc<str>,
    pub search: Option<(String, Arc<str>)>,
    pub rows: Vec<ProfileManagerRow>,
    pub empty: Option<Arc<str>>,
    pub error: Option<String>,
    pub busy: bool,
    pub shown: Arc<str>,
    pub show: Arc<str>,
    pub remove: Arc<str>,
    pub close: Arc<str>,
}

fn item(label: String, action: UiAction) -> ContextMenuItem {
    ContextMenuItem { page: None, icon: None, label, selected: None, exclusive: false, action: Some(action), enabled: true, hint: String::new(),
        tooltip: None, bindings: Vec::new(), sections: Vec::new() }
}

pub fn library_sections(purpose: &ProfilePickerPurpose, document: Option<&ColorProfile>, saved: &[SavedProfile], target: ProfileTarget, localizer: &Localizer,
) -> Vec<Vec<ContextMenuItem>> {
    let copy = ProfileCopy::new(localizer);
    let listed: Vec<_> = saved.iter().map(|entry| ProfilePickerSaved { id: entry.id.clone(), visible: entry.visible, channels: entry.channels, valid: entry.issue.is_none() }).collect();
    let inventory = picker_inventory(purpose, document, None, &listed);
    let saved: Vec<_> = inventory.saved.iter().map(|&index| &saved[index])
        .map(|entry| item(entry.display_name(localizer), UiAction::SavedProfile { action: SavedProfileAction::Use { target, id: entry.id.clone() } })).collect();
    let footer = vec![
        item(copy.add_profile_dialog.to_string(), UiAction::SavedProfile { action: SavedProfileAction::Add { target: Some(target) } }),
        item(copy.manage.to_string(), UiAction::SavedProfile { action: SavedProfileAction::Manage }),
    ];
    [saved, footer].into_iter().filter(|section| !section.is_empty()).collect()
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn saved_profiles(&self) -> &Arc<[SavedProfile]> { &self.profiles.entries }

    pub fn set_saved_profiles(&mut self, entries: Arc<[SavedProfile]>, error: Option<ColorFeatureError>) -> UiChange {
        self.profiles.entries = entries;
        if let Some(manager) = &mut self.profiles.manager {
            manager.busy = false;
            manager.error = error;
        }
        UiChange { revision: self.state().revision, regions: regions::HOST, ..Default::default() }
    }

    pub fn take_saved_profile_requests(&mut self) -> Vec<SavedProfileRequest> { std::mem::take(&mut self.profiles.requests) }

    pub fn profile_purpose(&self, target: ProfileTarget) -> Result<(ProfilePurpose, RgbSpace), ColorFeatureError> {
        let space = self.engine().document().composition().color.space;
        let purpose = match target {
            ProfileTarget::Export { .. } => ProfilePurpose::Output,
            ProfileTarget::Proof => ProfilePurpose::Proof,
            ProfileTarget::Interpret { id } => ProfilePurpose::Source(self.interpreted_source(id).ok_or(ColorFeatureError::ProfileMissing)?),
        };
        Ok((purpose, space))
    }

    pub(crate) fn saved_profile_action(&mut self, action: SavedProfileAction) -> Result<u32, String> {
        let request = match action {
            SavedProfileAction::Use { target, id } => SavedProfileRequest::Use { target, id },
            SavedProfileAction::Add { target } => SavedProfileRequest::Add { target },
            SavedProfileAction::Show { id, visible } => SavedProfileRequest::Show { id, visible },
            SavedProfileAction::Remove { id } => SavedProfileRequest::Remove { id },
            SavedProfileAction::Manage => {
                self.profiles.manager = Some(Manager { busy: true, ..Default::default() });
                SavedProfileRequest::List
            }
            SavedProfileAction::Search { query } => {
                if let Some(manager) = &mut self.profiles.manager { manager.query = query; }
                return Ok(regions::HOST);
            }
            SavedProfileAction::Close => {
                self.profiles.manager = None;
                return Ok(regions::HOST);
            }
        };
        if let Some(manager) = self.profiles.manager.as_mut().filter(|_| !matches!(request, SavedProfileRequest::Use { .. })) {
            manager.busy = true;
            manager.error = None;
        }
        self.profiles.requests.push(request);
        Ok(regions::HOST)
    }

    pub fn profile_manager(&self) -> Option<ProfileManagerView> {
        let manager = self.profiles.manager.as_ref()?;
        let localizer = self.localization();
        let copy = ProfileCopy::new(localizer);
        let entries = &self.profiles.entries;
        let rows: Vec<_> = entries.iter().filter(|entry| entry.matches(&manager.query, localizer)).map(|entry| ProfileManagerRow {
            id: entry.id.clone(), name: entry.display_name(localizer), description: entry.description(localizer), visible: entry.visible,
        }).collect();
        Some(ProfileManagerView {
            dialog: copy.library_dialog, size: copy.library_size.map(|value| value as f32), title: copy.manage_title, help: copy.menu_help,
            add: copy.add_profile, search: (entries.len() > 7 || !manager.query.is_empty()).then(|| (manager.query.clone(), copy.search.clone())),
            empty: (rows.is_empty() && !manager.busy).then(|| copy.empty.clone()), rows,
            error: manager.error.as_ref().map(|error| error.profile_message(localizer)), busy: manager.busy,
            shown: copy.shown, show: copy.show, remove: copy.remove, close: copy.common.close,
        })
    }

    pub fn adopt_saved_profile(&mut self, target: ProfileTarget, result: Result<ExportProfile, ColorFeatureError>) -> Result<UiChange, String> {
        match target {
            ProfileTarget::Export { id } => self.dispatch_workspace_completion(UiAction::ExportDialog { id, action: crate::ExportDialogAction::Profile { result } }),
            ProfileTarget::Interpret { id } => {
                let regions = match result {
                    Ok(profile) => self.interpret_with(id, profile)?,
                    Err(error) => {
                        self.set_host_error(Some(error.profile_message(self.localization())));
                        regions::HOST
                    }
                };
                Ok(UiChange { revision: self.state().revision, regions, ..Default::default() })
            }
            ProfileTarget::Proof => Err("The proof profile is set through the proof panel".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(id: char, channels: ProfileChannels, visible: bool) -> SavedProfile {
        SavedProfile { id: id.to_string().repeat(64), name: format!("Saved {id}"), channels: Some(channels), visible, issue: None }
    }

    #[test]
    fn library_sections_list_visible_profiles_for_the_purpose_then_add_and_manage() {
        let localizer = Localizer::shared(crate::UiLanguage::English);
        let entries = [saved('a', ProfileChannels::Rgb, true), saved('b', ProfileChannels::Gray, true), saved('c', ProfileChannels::Cmyk, false)];
        let target = ProfileTarget::Proof;
        let sections = library_sections(&ProfilePickerPurpose::Proof, None, &entries, target, &localizer);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].iter().map(|item| item.label.as_str()).collect::<Vec<_>>(), ["Saved a"], "proofs take visible colour profiles only");
        assert_eq!(sections[0][0].action, Some(UiAction::SavedProfile { action: SavedProfileAction::Use { target, id: entries[0].id.clone() } }));
        assert_eq!(sections[1][0].action, Some(UiAction::SavedProfile { action: SavedProfileAction::Add { target: Some(target) } }));
        let output = library_sections(&ProfilePickerPurpose::Output, None, &entries, ProfileTarget::Export { id: 3 }, &localizer);
        assert_eq!(output[0].len(), 2);
    }

    #[test]
    fn the_manager_lists_and_searches_saved_profiles_and_queues_library_requests() {
        let mut session = UiSession::blank(crate::session::test_support::Recorder::default(), [64, 64], crate::Platform::Gtk).unwrap();
        session.dispatch(UiAction::SavedProfile { action: SavedProfileAction::Manage }).unwrap();
        assert_eq!(session.take_saved_profile_requests(), [SavedProfileRequest::List]);
        assert!(session.profile_manager().unwrap().busy);
        session.set_saved_profiles(Arc::from([saved('a', ProfileChannels::Rgb, true), saved('b', ProfileChannels::Gray, false)]), None);
        let view = session.profile_manager().unwrap();
        assert!(!view.busy && view.rows.len() == 2 && view.empty.is_none());
        session.dispatch(UiAction::SavedProfile { action: SavedProfileAction::Search { query: "saved b".into() } }).unwrap();
        assert_eq!(session.profile_manager().unwrap().rows.iter().map(|row| row.visible).collect::<Vec<_>>(), [false]);
        session.dispatch(UiAction::SavedProfile { action: SavedProfileAction::Show { id: "b".repeat(64), visible: true } }).unwrap();
        assert_eq!(session.take_saved_profile_requests(), [SavedProfileRequest::Show { id: "b".repeat(64), visible: true }]);
        session.dispatch(UiAction::SavedProfile { action: SavedProfileAction::Close }).unwrap();
        assert!(session.profile_manager().is_none());
    }
}
