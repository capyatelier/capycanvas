use crate::{OwnerMsg, OwnerSender, owner_state::RecordingDelivery};
use ctk_runtime::platform::{JobLane, MaybeSend, Outcome};
use ctk_runtime::services::{FileChoice, FileChooserMode, FileChooserRequest, FileFilter, FileHandle, PlatformServices};
use layer_engine::recording::{MAX_DURATION_SECS, Recording, RecordingPhase, StopReason, compress};
use layer_ui::{Localizer, MessageId, snapshot::RecordingButton};
use std::{io::Write, sync::Arc};

pub(crate) struct RecordingWork {
    owner: OwnerSender,
    platform: Arc<dyn PlatformServices>,
    files: JobLane,
    origin: Option<Recording>,
    deadline: Option<u64>,
    saving: bool,
}

impl RecordingWork {
    pub fn new(owner: OwnerSender, platform: Arc<dyn PlatformServices>, files: JobLane) -> Self {
        Self { owner, platform, files, origin: None, deadline: None, saving: false }
    }

    pub fn view(&self) -> RecordingButton {
        let phase = if self.saving { RecordingPhase::Ready }
            else { self.origin.as_ref().map_or(RecordingPhase::Idle, |r| r.lock().unwrap().phase()) };
        RecordingButton { phase, saving: self.saving }
    }

    pub fn deadline(&self) -> Option<u64> { self.deadline }

    pub fn stopped(&self) -> bool {
        self.origin.as_ref().is_some_and(|recording| !recording.is_active())
    }

    pub fn click<F: Future<Output = Result<Vec<u8>, String>> + 'static, P: FnOnce() -> F + MaybeSend + 'static>(
        &mut self, current: Recording, picture: impl FnOnce() -> Result<P, String>, now: u64, loc: &Localizer,
    ) -> Result<(), String> {
        if self.saving { return Ok(()); }
        let origin = self.origin.get_or_insert(current);
        let mut recorder = origin.lock().unwrap();
        match recorder.phase() {
            RecordingPhase::Idle => {
                let package = picture()?;
                recorder.start(std::env::consts::OS)?;
                drop(recorder);
                self.deadline = Some(now.saturating_add(MAX_DURATION_SECS * 1_000_000_000));
                let origin = origin.clone();
                self.files.request_async(|| false, package, move |outcome| {
                    if let Outcome::Done(Ok(package)) = outcome { origin.lock().unwrap().picture(package); }
                });
                return Ok(());
            }
            RecordingPhase::Recording => recorder.stop(StopReason::Manual),
            RecordingPhase::Ready => {}
        }
        drop(recorder);
        self.save(loc);
        Ok(())
    }

    pub fn check_limit(&mut self, now: u64, loc: &Localizer) -> Result<(), String> {
        if let Some(remaining) = self.origin.as_ref().and_then(|r| r.lock().unwrap().time_remaining()) {
            self.deadline = Some(now.saturating_add(remaining.as_nanos() as u64));
            return Ok(());
        }
        self.save(loc);
        Ok(())
    }

    fn save(&mut self, loc: &Localizer) {
        self.deadline = None;
        self.saving = true;
        if !self.platform.capabilities().save_picker_empties_file {
            return self.choose(loc, None);
        }
        let origin = self.origin.as_ref().unwrap().clone();
        let owner = self.owner.clone();
        self.files.request(|| false, move || encode(&origin), move |outcome| {
            owner.send(OwnerMsg::StrokeRecordingStaged(match outcome {
                Outcome::Done(staged) => staged.map(Some),
                Outcome::Cancelled => Ok(None),
                Outcome::Failed(error) => Err(error),
            }));
        });
    }

    pub fn staged(&mut self, staged: Result<Option<Vec<u8>>, String>, loc: &Localizer) -> Result<(), String> {
        match staged {
            Ok(Some(bytes)) if self.platform.has_user_activation() => self.choose(loc, Some(bytes)),
            staged => {
                self.saving = false;
                staged?;
            }
        }
        Ok(())
    }

    fn choose(&self, loc: &Localizer, staged: Option<Vec<u8>>) {
        let origin = self.origin.as_ref().unwrap().clone();
        let owner = self.owner.clone();
        let chooser = FileChooserRequest {
            mode: FileChooserMode::Save { name: "stroke-recording.capystrokes".into() },
            title: loc.text(MessageId::NATIVE_COLOR_SAVE_STROKE_RECORDING),
            accept_label: loc.text(MessageId::COMMON_SAVE),
            filters: vec![FileFilter { name: loc.text(MessageId::NATIVE_COLOR_STROKE_RECORDING_FILE_TYPE), extensions: vec!["capystrokes"] }],
            folder: None,
        };
        let files = self.files.clone();
        let _ = self.platform.choose_files(chooser, Box::new(move |result| {
            let destination = result.map(FileChoice::first).map_err(String::from);
            files.request_async(|| false, move || deliver(origin, destination, staged), move |outcome| {
                owner.send(OwnerMsg::StrokeRecordingDelivered(match outcome {
                    Outcome::Done(delivered) => delivered,
                    Outcome::Cancelled => Ok(RecordingDelivery::Cancelled),
                    Outcome::Failed(error) => Err(error),
                }));
            });
        }));
    }

    pub fn delivered(&mut self, result: Result<RecordingDelivery, String>) -> Result<(), String> {
        self.saving = false;
        if let RecordingDelivery::Saved = result? {
            self.origin.take().unwrap().lock().unwrap().saved();
        }
        Ok(())
    }
}

fn encode(origin: &Recording) -> Result<Vec<u8>, String> {
    let data = origin.lock().unwrap().snapshot().map_err(|error| error.to_string())?;
    compress(&data).map_err(|error| error.to_string())
}

async fn deliver(origin: Recording, destination: Result<Option<FileHandle>, String>, staged: Option<Vec<u8>>) -> Result<RecordingDelivery, String> {
    let Some(file) = destination? else { return Ok(RecordingDelivery::Cancelled); };
    let bytes = match staged { Some(bytes) => bytes, None => encode(&origin)? };
    match file.local_path() {
        Some(path) => layer_core::package::session_store::atomic_publish(path,
            |file| file.write_all(&bytes).map_err(|error| error.to_string()), || Ok(()))?,
        None => file.commit_bytes(bytes).await.map_err(String::from)?,
    }
    Ok(RecordingDelivery::Saved)
}
