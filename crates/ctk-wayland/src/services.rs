use std::sync::OnceLock;

use ctk_runtime::services::{
    ClipboardSource, Completion, DataKinds, DataPayload, FileChoice, FileChooserRequest, Pending,
    PlatformServices, ServiceError, SystemSettingsSource, complete_on_worker,
};

#[derive(Default)]
pub(crate) struct WaylandServices {
    portal_parent: OnceLock<String>,
    settings: SystemSettingsSource,
}

impl WaylandServices {
    pub(crate) fn exported(&self, handle: String) {
        let _ = self.portal_parent.set(format!("wayland:{handle}"));
    }
}

impl PlatformServices for WaylandServices {
    fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
        let parent = self.portal_parent.get().cloned().unwrap_or_default();
        complete_on_worker(done, move || crate::file_chooser::choose(&parent, &request).map_err(ServiceError::Failed));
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
