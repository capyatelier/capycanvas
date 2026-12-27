use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use ctk_runtime::services::{
    ClipboardSource, Completion, DataKinds, DataPayload, FileChoice, FileChooserRequest, Pending,
    FileHandle, PlatformServices, ServiceCapabilities, ServiceError, SystemSettingsSource, complete_on_worker,
};

#[derive(Default)]
struct ChooserScript {
    answers: VecDeque<Result<FileChoice, ServiceError>>,
    requests: Vec<FileChooserRequest>,
}

#[derive(Default)]
struct ServiceState {
    chooser: Mutex<ChooserScript>,
    clipboard: Mutex<Option<DataPayload>>,
    settings: SystemSettingsSource,
    capabilities: Mutex<ServiceCapabilities>,
    activation_expired: AtomicBool,
    saved_files: Mutex<Vec<FileHandle>>,
}

#[derive(Clone, Default)]
pub struct HeadlessServices(Arc<ServiceState>);

impl HeadlessServices {
    pub fn answer(&self, choice: FileChoice) { self.0.chooser.lock().unwrap().answers.push_back(Ok(choice)); }

    pub fn refuse(&self, error: ServiceError) { self.0.chooser.lock().unwrap().answers.push_back(Err(error)); }

    pub fn chooser_requests(&self) -> Vec<FileChooserRequest> { self.0.chooser.lock().unwrap().requests.clone() }

    pub fn clipboard(&self) -> Option<DataPayload> { self.0.clipboard.lock().unwrap().clone() }

    pub fn set_capabilities(&self, capabilities: ServiceCapabilities) { *self.0.capabilities.lock().unwrap() = capabilities; }

    pub fn set_user_activation(&self, active: bool) { self.0.activation_expired.store(!active, Ordering::SeqCst); }

    pub fn reaches(&self, file: FileHandle) { self.0.saved_files.lock().unwrap().push(file); }
}

impl PlatformServices for HeadlessServices {
    fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
        let mut script = self.0.chooser.lock().unwrap();
        script.requests.push(request);
        let choice = script.answers.pop_front().unwrap_or(Ok(FileChoice::Cancelled));
        complete_on_worker(done, move || choice);
        Pending::done()
    }

    fn clipboard_kinds(&self, source: ClipboardSource) -> DataKinds {
        match source {
            ClipboardSource::Clipboard => self.clipboard().map_or(DataKinds::empty(), |payload| payload.kinds()),
            ClipboardSource::Primary => DataKinds::empty(),
        }
    }

    fn read_clipboard(&self, source: ClipboardSource, accept: DataKinds, done: Completion<Option<DataPayload>>) -> Pending {
        let payload = self.clipboard().filter(|_| source == ClipboardSource::Clipboard).and_then(|payload| payload.accepted(accept));
        complete_on_worker(done, move || Ok(payload));
        Pending::done()
    }

    fn write_clipboard(&self, source: ClipboardSource, payload: DataPayload, done: Completion<()>) {
        let result = match source {
            ClipboardSource::Clipboard => {
                *self.0.clipboard.lock().unwrap() = Some(payload);
                Ok(())
            }
            ClipboardSource::Primary => Err(ServiceError::Unsupported),
        };
        complete_on_worker(done, move || result);
    }

    fn capabilities(&self) -> ServiceCapabilities { *self.0.capabilities.lock().unwrap() }

    fn has_user_activation(&self) -> bool { !self.0.activation_expired.load(Ordering::SeqCst) }

    fn saved_file(&self, uri: &str, _name: &str) -> Option<FileHandle> { self.0.saved_files.lock().unwrap().iter().find(|file| file.uri() == uri).cloned() }

    fn system_settings(&self) -> &SystemSettingsSource { &self.0.settings }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn copied_payloads_paste_back_with_only_the_accepted_kinds() {
        let services = HeadlessServices::default();
        let (sent, finished) = mpsc::channel();
        let copied = DataPayload { png: Some(Arc::from(&b"png"[..])), ..DataPayload::text("caption") };
        let written = sent.clone();
        services.write_clipboard(ClipboardSource::Clipboard, copied, Box::new(move |result| written.send(result.map(|()| None)).unwrap()));
        assert_eq!(finished.recv().unwrap(), Ok(None));
        assert_eq!(services.clipboard_kinds(ClipboardSource::Clipboard), DataKinds::TEXT | DataKinds::PNG);
        let _ = services.read_clipboard(ClipboardSource::Clipboard, DataKinds::TEXT, Box::new(move |result| sent.send(result).unwrap()));
        assert_eq!(finished.recv().unwrap(), Ok(Some(DataPayload::text("caption"))));
    }
}
