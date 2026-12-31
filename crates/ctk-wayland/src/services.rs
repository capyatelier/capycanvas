use std::sync::{Arc, Mutex, OnceLock};

use ctk_runtime::services::{
    ClipboardSource, Completion, DataKinds, DataPayload, DropInput, FileChoice, FileChooserRequest, FileHandle, Pending,
    PersistedFolder, PlatformServices, ServiceCapabilities, ServiceError, SystemSettingsSource, complete_on_worker,
};
use wayland_client::protocol::wl_data_offer::WlDataOffer;

pub(crate) enum DataRequest {
    Read { source: ClipboardSource, accept: DataKinds, done: Completion<Option<DataPayload>> },
    Write { source: ClipboardSource, payload: DataPayload, done: Completion<()> },
    Dropped { offer: WlDataOffer, input: DropInput },
    Hovered { offer: WlDataOffer, payload: DataPayload },
}

pub fn preferred_languages() -> Vec<String> { posix_languages(|name| std::env::var(name).ok()) }

fn posix_languages(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(|name| var(name).filter(|value| !value.is_empty()));
    let posix = locale.as_deref().is_none_or(|locale| matches!(locale.split('.').next(), Some("C" | "POSIX")));
    let mut languages = if posix { Vec::new() } else {
        var("LANGUAGE").map(|list| list.split(':').filter(|tag| !tag.is_empty()).map(str::to_owned).collect()).unwrap_or_default()
    };
    languages.extend(locale);
    languages
}

pub(crate) struct WaylandServices {
    portal_parent: OnceLock<String>,
    data: calloop::channel::Sender<DataRequest>,
    selection: Mutex<DataKinds>,
    primary: Mutex<DataKinds>,
    settings: Arc<SystemSettingsSource>,
}

impl WaylandServices {
    pub(crate) fn new(data: calloop::channel::Sender<DataRequest>) -> Self {
        let languages = preferred_languages();
        let settings = Arc::new(SystemSettingsSource::new(ctk_runtime::services::SystemSettings { languages, ..Default::default() }));
        crate::portal_settings::follow(Arc::downgrade(&settings));
        Self { portal_parent: OnceLock::new(), data, selection: Mutex::default(), primary: Mutex::default(), settings }
    }

    pub(crate) fn exported(&self, handle: String) {
        let _ = self.portal_parent.set(format!("wayland:{handle}"));
    }

    pub(crate) fn selection_changed(&self, kinds: DataKinds) { *self.selection.lock().unwrap() = kinds; }
    pub(crate) fn primary_changed(&self, kinds: DataKinds) { *self.primary.lock().unwrap() = kinds; }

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
            ClipboardSource::Primary => *self.primary.lock().unwrap(),
        }
    }

    fn read_clipboard(&self, source: ClipboardSource, accept: DataKinds, done: Completion<Option<DataPayload>>) -> Pending {
        self.request(DataRequest::Read { source, accept, done });
        Pending::done()
    }

    fn write_clipboard(&self, source: ClipboardSource, payload: DataPayload, done: Completion<()>) {
        self.request(DataRequest::Write { source, payload, done });
    }

    fn open_uri(&self, uri: &str, done: Completion<()>) {
        let (parent, uri) = (self.portal_parent.get().cloned().unwrap_or_default(), uri.to_owned());
        complete_on_worker(done, move || crate::open_uri::open(&parent, &uri).map_err(ServiceError::Failed));
    }

    fn capabilities(&self) -> ServiceCapabilities {
        ServiceCapabilities {
            show_in_files: true,
            share_files: false,
            folder_picker: true,
            photo_picker: false,
            save_picker_empties_file: false,
            saves_download: false,
        }
    }

    fn reveal_file(&self, file: &FileHandle, done: Completion<()>) {
        let parent = self.portal_parent.get().cloned().unwrap_or_default();
        let Some(path) = file.local_path().map(std::path::Path::to_path_buf) else {
            complete_on_worker(done, || Err(ServiceError::Unsupported));
            return;
        };
        complete_on_worker(done, move || crate::open_uri::reveal(&parent, &path).map_err(ServiceError::Failed));
    }

    fn persist_folder_access(&self, file: &FileHandle, done: Completion<PersistedFolder>) {
        let file = file.clone();
        complete_on_worker(done, move || Ok(crate::file_chooser::persist_folder(&file)));
    }

    fn system_settings(&self) -> &SystemSettingsSource { &self.settings }
}

#[cfg(test)]
mod tests {
    #[test]
    fn posix_locale_variables_give_the_preferred_languages_in_gettext_order() {
        let languages = |vars: &[(&str, &str)]| super::posix_languages(|name| vars.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned()));
        assert_eq!(languages(&[("LANGUAGE", "ja:fr"), ("LANG", "de_DE.UTF-8")]), ["ja", "fr", "de_DE.UTF-8"]);
        assert_eq!(languages(&[("LC_ALL", "zh_TW.UTF-8"), ("LC_MESSAGES", "fr_FR"), ("LANG", "de_DE")]), ["zh_TW.UTF-8"]);
        assert_eq!(languages(&[("LC_MESSAGES", ""), ("LANG", "es_ES.UTF-8")]), ["es_ES.UTF-8"]);
        assert_eq!(languages(&[("LANGUAGE", "ja"), ("LANG", "C.UTF-8")]), ["C.UTF-8"], "gettext ignores LANGUAGE in the C locale");
        assert!(languages(&[("LANGUAGE", "ja")]).is_empty());
    }
}
