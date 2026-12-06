use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};

use ctk_runtime::services::{
    ClipboardSource, Completion, DataKinds, DataPayload, FileChoice, FileChooserRequest, Pending,
    PlatformServices, ServiceError, SystemSettingsSource, complete_on_worker,
};

fn preferred_ui_languages() -> Vec<String> {
    const MUI_LANGUAGE_NAME: u32 = 8;
    #[link(name = "kernel32")]
    unsafe extern "system" { fn GetUserPreferredUILanguages(flags: u32, count: *mut u32, buffer: *mut u16, length: *mut u32) -> i32; }
    let (mut count, mut length) = (0, 0);
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, std::ptr::null_mut(), &mut length) } == 0 || length == 0 { return Vec::new(); }
    let mut buffer = vec![0; length as usize];
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buffer.as_mut_ptr(), &mut length) } == 0 { return Vec::new(); }
    crate::transfer::language_list(&buffer)
}

pub(crate) struct Win32Services {
    hwnd: Arc<AtomicUsize>,
    app: Mutex<Option<&'static str>>,
    settings: SystemSettingsSource,
}

impl Win32Services {
    pub(crate) fn new(hwnd: Arc<AtomicUsize>) -> Self {
        let languages = preferred_ui_languages();
        let settings = SystemSettingsSource::new(ctk_runtime::services::SystemSettings { languages, ..Default::default() });
        Self { hwnd, app: Mutex::default(), settings }
    }

    pub(crate) fn app_type(&self) -> Option<&'static str> { *self.app.lock().unwrap() }
}

impl PlatformServices for Win32Services {
    fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
        let owner = self.hwnd.load(Ordering::Acquire);
        complete_on_worker(done, move || {
            crate::file_chooser::choose(owner, &request).map_err(|error| ServiceError::Failed(error.to_string()))
        });
        Pending::done()
    }

    fn clipboard_kinds(&self, source: ClipboardSource) -> DataKinds {
        match source {
            ClipboardSource::Clipboard => crate::clipboard::available(self.app_type()),
            ClipboardSource::Primary => DataKinds::empty(),
        }
    }

    fn read_clipboard(&self, source: ClipboardSource, accept: DataKinds, done: Completion<Option<DataPayload>>) -> Pending {
        let app = self.app_type();
        match source {
            ClipboardSource::Clipboard => complete_on_worker(done, move || crate::clipboard::read(accept, app)),
            ClipboardSource::Primary => complete_on_worker(done, || Err(ServiceError::Unsupported)),
        }
        Pending::done()
    }

    fn write_clipboard(&self, source: ClipboardSource, payload: DataPayload, done: Completion<()>) {
        if let Some(app) = &payload.app { *self.app.lock().unwrap() = Some(app.media_type); }
        let owner = self.hwnd.load(Ordering::Acquire);
        match source {
            ClipboardSource::Clipboard => complete_on_worker(done, move || crate::clipboard::write(owner, &payload)),
            ClipboardSource::Primary => complete_on_worker(done, || Err(ServiceError::Unsupported)),
        }
    }

    fn system_settings(&self) -> &SystemSettingsSource { &self.settings }
}
