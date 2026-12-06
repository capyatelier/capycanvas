use crate::{FileChooserMode, FileChooserRequest, FileFilter, HostServices, OwnerMsg, OwnerSender, owner_state::RecordingDelivery};
use layer_engine::recording::{MAX_DURATION_SECS, Recording, RecordingPhase, StopReason, compress};
use layer_ui::{Localizer, MessageId, snapshot::RecordingButton};
use std::{io::Write, path::PathBuf, sync::Arc};

pub(crate) struct RecordingWork {
    owner: OwnerSender,
    origin: Option<Recording>,
    deadline: Option<u64>,
    saving: bool,
}

impl RecordingWork {
    pub fn new(owner: OwnerSender) -> Self {
        Self { owner, origin: None, deadline: None, saving: false }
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

    pub fn click(&mut self, current: Recording, now: u64, services: Arc<dyn HostServices>, loc: &Localizer) -> Result<(), String> {
        if self.saving { return Ok(()); }
        let origin = self.origin.get_or_insert(current);
        let mut recorder = origin.lock().unwrap();
        match recorder.phase() {
            RecordingPhase::Idle => {
                recorder.start(std::env::consts::OS)?;
                self.deadline = Some(now.saturating_add(MAX_DURATION_SECS * 1_000_000_000));
                return Ok(());
            }
            RecordingPhase::Recording => recorder.stop(StopReason::Manual),
            RecordingPhase::Ready => {}
        }
        drop(recorder);
        self.save(services, loc)
    }

    pub fn check_limit(&mut self, now: u64, services: Arc<dyn HostServices>, loc: &Localizer) -> Result<(), String> {
        if let Some(remaining) = self.origin.as_ref().and_then(|r| r.lock().unwrap().time_remaining()) {
            self.deadline = Some(now.saturating_add(remaining.as_nanos() as u64));
            return Ok(());
        }
        self.save(services, loc)
    }

    fn save(&mut self, services: Arc<dyn HostServices>, loc: &Localizer) -> Result<(), String> {
        self.deadline = None;
        let origin = self.origin.as_ref().unwrap().clone();
        let owner = self.owner.clone();
        let chooser = FileChooserRequest {
            mode: FileChooserMode::Save { name: "stroke-recording.capystrokes".into() },
            title: loc.text(MessageId::NATIVE_COLOR_SAVE_STROKE_RECORDING),
            accept_label: loc.text(MessageId::COMMON_SAVE),
            filters: vec![FileFilter { name: loc.text(MessageId::NATIVE_COLOR_STROKE_RECORDING_FILE_TYPE), extensions: vec!["capystrokes"] }],
            folder: None,
        };
        std::thread::Builder::new().name("stroke-recording-save".into()).spawn(move || {
            let result = deliver(&origin, services.choose_files(&chooser).map(crate::FileChoice::first));
            owner.send(OwnerMsg::StrokeRecordingDelivered(result));
        }).map_err(|error| error.to_string())?;
        self.saving = true;
        Ok(())
    }

    pub fn delivered(&mut self, result: Result<RecordingDelivery, String>) -> Result<(), String> {
        self.saving = false;
        if let RecordingDelivery::Saved = result? {
            self.origin.take().unwrap().lock().unwrap().saved();
        }
        Ok(())
    }
}

fn deliver(origin: &Recording, destination: Result<Option<PathBuf>, String>) -> Result<RecordingDelivery, String> {
    let Some(path) = destination? else { return Ok(RecordingDelivery::Cancelled); };
    let data = origin.lock().unwrap().snapshot().map_err(|error| error.to_string())?;
    let bytes = compress(&data).map_err(|error| error.to_string())?;
    layer_core::package::session_store::atomic_publish(&path,
        |file| file.write_all(&bytes).map_err(|error| error.to_string()), || Ok(()))?;
    Ok(RecordingDelivery::Saved)
}
