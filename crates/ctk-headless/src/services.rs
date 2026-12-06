use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use ctk_runtime::services::{
    ClipboardSource, Completion, DataKinds, DataPayload, FileChoice, FileChooserRequest, Pending,
    PlatformServices, ServiceError, SystemSettingsSource, complete_on_worker,
};

#[derive(Default)]
struct ChooserScript {
    answers: VecDeque<FileChoice>,
    requests: Vec<FileChooserRequest>,
}

#[derive(Default)]
struct ServiceState {
    chooser: Mutex<ChooserScript>,
    settings: SystemSettingsSource,
}

#[derive(Clone, Default)]
pub struct HeadlessServices(Arc<ServiceState>);

impl HeadlessServices {
    pub fn answer(&self, choice: FileChoice) { self.0.chooser.lock().unwrap().answers.push_back(choice); }

    pub fn chooser_requests(&self) -> Vec<FileChooserRequest> { self.0.chooser.lock().unwrap().requests.clone() }
}

impl PlatformServices for HeadlessServices {
    fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
        let mut script = self.0.chooser.lock().unwrap();
        script.requests.push(request);
        let choice = script.answers.pop_front().unwrap_or(FileChoice::Cancelled);
        complete_on_worker(done, move || Ok(choice));
        Pending::done()
    }

    fn clipboard_kinds(&self, _source: ClipboardSource) -> DataKinds { DataKinds::empty() }

    fn read_clipboard(&self, _source: ClipboardSource, _accept: DataKinds, done: Completion<Option<DataPayload>>) -> Pending {
        complete_on_worker(done, || Err(ServiceError::Unsupported));
        Pending::done()
    }

    fn write_clipboard(&self, _source: ClipboardSource, _payload: DataPayload, done: Completion<()>) {
        complete_on_worker(done, || Err(ServiceError::Unsupported));
    }

    fn system_settings(&self) -> &SystemSettingsSource { &self.0.settings }
}
