use super::{Chooser, HostRequests, RequestId, ResultKind, Session};
use crate::OwnerMsg;
use ctk_runtime::services::{FileChoice, FileChooserMode, FileChooserRequest, FileFilter, FileHandle, ServiceError};
use layer_core::color::{ColorProfile, RgbSpace};
use layer_host::profiles::{self, library};
use layer_ui::{ColorFeatureError, ExportProfile, UiAction, UiChange, profile_library::ProfilePurpose, proof_panel::PrintProofEdit,
    saved_profiles::{ProfileTarget, SavedProfile, SavedProfileRequest}};
use std::{path::{Path, PathBuf}, sync::Arc};

type Listing = Result<Arc<[SavedProfile]>, ColorFeatureError>;
type Purpose = Result<(ProfilePurpose, RgbSpace), ColorFeatureError>;

pub(super) enum ProfileResult {
    Listed(Listing),
    Picked(Option<(ProfileTarget, Purpose)>, Result<FileChoice, ServiceError>),
    Read(ProfileTarget, Result<ExportProfile, ColorFeatureError>, Option<Listing>),
}

fn listing(directory: &Path) -> Listing {
    library::list(directory).map(|entries| entries.into_iter().map(|entry| entry.saved).collect())
}

fn import(directory: &Path, file: &FileHandle, purpose: Option<Purpose>) -> Result<ExportProfile, ColorFeatureError> {
    let profile = profiles::read_from(file.read().map_err(|error| error.to_string())?, file.name())?;
    if let Some(purpose) = purpose {
        let (purpose, working) = purpose?;
        purpose.validate(&profile, working)?;
    }
    let ColorProfile::Icc(bytes) = &profile.profile else { return Err(ColorFeatureError::ProfileChooseFile) };
    library::store(directory, bytes, &profile.name)?;
    Ok(profile)
}

impl HostRequests {
    fn profile_directory(&self) -> Result<PathBuf, ColorFeatureError> {
        self.services.storage_roots().map_err(ColorFeatureError::Diagnostic)?.map(|roots| roots.color_profiles())
            .ok_or_else(|| ColorFeatureError::Diagnostic("Saved profiles are unavailable".into()))
    }

    fn profile_job(&self, id: RequestId, job: impl FnOnce(Result<PathBuf, ColorFeatureError>) -> ProfileResult + Send + 'static) {
        let directory = self.profile_directory();
        self.submit(id, move || ResultKind::Profiles(job(directory)));
    }

    pub(super) fn service_profiles(&mut self, tab: u64, drawing: u64, session: &mut Session) -> u32 {
        let id = RequestId { tab, drawing, request: 0 };
        let mut requests = session.take_saved_profile_requests();
        if !std::mem::replace(&mut self.profiles_listed, true) { requests.insert(0, SavedProfileRequest::List); }
        for request in requests {
            match request {
                SavedProfileRequest::List => self.profile_job(id, |directory| ProfileResult::Listed(directory.and_then(|directory| listing(&directory)))),
                SavedProfileRequest::Use { target, id: key } => {
                    let purpose = session.profile_purpose(target);
                    self.profile_job(id, move |directory| ProfileResult::Read(target, directory.and_then(|directory| {
                        let (purpose, working) = purpose?;
                        library::read_entry(&library::path(&directory, &key)?, working, &purpose)
                    }), None));
                }
                SavedProfileRequest::Add { target } => {
                    let copy = layer_ui::color_feature_copy::ProfileCopy::new(session.localization());
                    let request = FileChooserRequest { mode: FileChooserMode::Open { multiple: false }, title: copy.add_profile.clone(), accept_label: copy.add.clone(),
                        filters: vec![FileFilter { name: copy.filter.clone(), extensions: vec!["icc", "icm"] }], folder: None, staged: None };
                    let target = target.map(|target| (target, session.profile_purpose(target)));
                    self.choose_into(id, Chooser { request, folder: Some(layer_ui::ChooserFolder::Profiles) },
                        move |result| ResultKind::Profiles(ProfileResult::Picked(target, result)));
                }
                SavedProfileRequest::Show { id: key, visible } => self.profile_job(id, move |directory| ProfileResult::Listed(directory.and_then(|directory| {
                    library::set_visible(&directory, &library::path(&directory, &key)?, visible)?;
                    listing(&directory)
                }))),
                SavedProfileRequest::Remove { id: key } => self.profile_job(id, move |directory| ProfileResult::Listed(directory.and_then(|directory| {
                    library::remove(&directory, &library::path(&directory, &key)?)?;
                    listing(&directory)
                }))),
            }
        }
        if Arc::ptr_eq(session.saved_profiles(), &self.library) { 0 } else { session.set_saved_profiles(self.library.clone(), None).regions }
    }

    fn listed(&mut self, session: &mut Session, listed: Listing) -> UiChange {
        match listed {
            Ok(entries) => {
                self.library = entries;
                session.set_saved_profiles(self.library.clone(), None)
            }
            Err(error) => session.set_saved_profiles(self.library.clone(), Some(error)),
        }
    }

    pub(super) fn profile_result(&mut self, session: &mut Session, id: RequestId, result: ProfileResult) -> Result<Option<UiChange>, String> {
        let (target, result, listed) = match result {
            ProfileResult::Listed(listed) => return Ok(Some(self.listed(session, listed))),
            ProfileResult::Picked(target, Ok(choice)) => {
                let Some(file) = choice.first() else { return Ok(Some(self.listed(session, Ok(self.library.clone())))) };
                let directory = self.profile_directory();
                self.submit_async(id, move || async move {
                    let _ = file.ensure_readable().await;
                    let directory = match directory { Ok(directory) => directory, Err(error) => return ResultKind::Profiles(ProfileResult::Listed(Err(error))) };
                    let imported = import(&directory, &file, target.as_ref().map(|(_, purpose)| purpose.clone()));
                    ResultKind::Profiles(match target {
                        Some((target, _)) => ProfileResult::Read(target, imported, Some(listing(&directory))),
                        None => ProfileResult::Listed(imported.and_then(|_| listing(&directory))),
                    })
                });
                return Ok(None);
            }
            ProfileResult::Picked(_, Err(error)) => return Ok(Some(self.listed(session, Err(ColorFeatureError::Diagnostic(String::from(error)))))),
            ProfileResult::Read(target, result, listed) => (target, result, listed),
        };
        let listed = listed.map(|listed| self.listed(session, listed));
        let delivered = match (target, result) {
            (ProfileTarget::Proof, Ok(profile)) => {
                let action = UiAction::PrintProof { document_epoch: session.state().document_file.epoch, drawing: Some(id.tab.to_string()),
                    edit: PrintProofEdit::Saved { profile } };
                self.owner.send(OwnerMsg::DispatchAsync { action, seq: 0, accepted_ns: 0, surface: None });
                None
            }
            (ProfileTarget::Proof, Err(error)) => {
                session.set_host_error(Some(error.profile_message(session.localization())));
                Some(UiChange { revision: session.state().revision, regions: layer_ui::regions::HOST, ..Default::default() })
            }
            (target, result) => Some(session.adopt_saved_profile(target, result)?),
        };
        Ok(match (listed, delivered) {
            (Some(listed), Some(delivered)) => Some(UiChange { regions: listed.regions | delivered.regions, ..delivered }),
            (listed, delivered) => listed.or(delivered),
        })
    }
}
