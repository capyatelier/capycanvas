use std::sync::{Mutex, OnceLock};

use ctk_runtime::services::{
    ClipboardSource, Completion, DataKinds, DataPayload, DropInput, FileChoice, FileChooserRequest, Pending,
    PlatformServices, ServiceError, SystemSettingsSource, complete_on_worker,
};
use wayland_client::protocol::wl_data_offer::WlDataOffer;

pub(crate) enum DataRequest {
    Read { accept: DataKinds, done: Completion<Option<DataPayload>> },
    Write { payload: DataPayload, done: Completion<()> },
    Dropped { offer: WlDataOffer, input: DropInput },
    Hovered { offer: WlDataOffer, payload: DataPayload },
}

pub(crate) struct WaylandServices {
    portal_parent: OnceLock<String>,
    data: calloop::channel::Sender<DataRequest>,
    selection: Mutex<DataKinds>,
    settings: SystemSettingsSource,
}

impl WaylandServices {
    pub(crate) fn new(data: calloop::channel::Sender<DataRequest>) -> Self {
        Self { portal_parent: OnceLock::new(), data, selection: Mutex::default(), settings: SystemSettingsSource::default() }
    }

    pub(crate) fn exported(&self, handle: String) {
        let _ = self.portal_parent.set(format!("wayland:{handle}"));
    }

    pub(crate) fn selection_changed(&self, kinds: DataKinds) { *self.selection.lock().unwrap() = kinds; }

    pub(crate) fn dropped(&self, offer: WlDataOffer, input: DropInput) { self.request(DataRequest::Dropped { offer, input }); }
    pub(crate) fn hovered(&self, offer: WlDataOffer, payload: DataPayload) { self.request(DataRequest::Hovered { offer, payload }); }

    fn request(&self, request: DataRequest) {
        if let Err(std::sync::mpsc::SendError(request)) = self.data.send(request) {
            let closed = ServiceError::Failed("The window closed".into());
            match request {
                DataRequest::Read { done, .. } => complete_on_worker(done, move || Err(closed)),
                DataRequest::Write { done, .. } => complete_on_worker(done, move || Err(closed)),
                DataRequest::Dropped { .. } | DataRequest::Hovered { .. } => {}
            }
        }
    }
}

impl PlatformServices for WaylandServices {
    fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
        let parent = self.portal_parent.get().cloned().unwrap_or_default();
        complete_on_worker(done, move || crate::file_chooser::choose(&parent, &request).map_err(ServiceError::Failed));
        Pending::done()
    }

    fn clipboard_kinds(&self, source: ClipboardSource) -> DataKinds {
        match source {
            ClipboardSource::Clipboard => *self.selection.lock().unwrap(),
            ClipboardSource::Primary => DataKinds::empty(),
        }
    }

    fn read_clipboard(&self, source: ClipboardSource, accept: DataKinds, done: Completion<Option<DataPayload>>) -> Pending {
        match source {
            ClipboardSource::Clipboard => self.request(DataRequest::Read { accept, done }),
            ClipboardSource::Primary => complete_on_worker(done, || Err(ServiceError::Unsupported)),
        }
        Pending::done()
    }

    fn write_clipboard(&self, source: ClipboardSource, payload: DataPayload, done: Completion<()>) {
        match source {
            ClipboardSource::Clipboard => self.request(DataRequest::Write { payload, done }),
            ClipboardSource::Primary => complete_on_worker(done, || Err(ServiceError::Unsupported)),
        }
    }

    fn system_settings(&self) -> &SystemSettingsSource { &self.settings }
}
