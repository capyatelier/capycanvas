use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ctk_runtime::services::{
    ClipboardSource, Completion, DataKinds, DataPayload, FileChoice, FileChooserRequest, Pending,
    PlatformServices, ServiceError, SystemSettingsSource, complete_on_worker,
};

pub(crate) struct Win32Services {
    hwnd: Arc<AtomicUsize>,
    settings: SystemSettingsSource,
}

impl Win32Services {
    pub(crate) fn new(hwnd: Arc<AtomicUsize>) -> Self { Self { hwnd, settings: SystemSettingsSource::default() } }
}

impl PlatformServices for Win32Services {
    fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
        let owner = self.hwnd.load(Ordering::Acquire);
        complete_on_worker(done, move || {
            crate::file_chooser::choose(owner, &request).map_err(|error| ServiceError::Failed(error.to_string()))
        });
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

    fn system_settings(&self) -> &SystemSettingsSource { &self.settings }
}
