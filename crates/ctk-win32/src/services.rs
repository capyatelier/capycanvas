use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};

use ctk_runtime::services::{
    ClipboardSource, Completion, DataKinds, DataPayload, FileChoice, FileChooserRequest,
    FileHandle, Pending, PlatformServices, ServiceCapabilities, ServiceError, SystemSettings,
    SystemSettingsSource, complete_on_worker,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{BOOL, PCWSTR, w};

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

fn user_dword(key: PCWSTR, value: PCWSTR) -> Option<u32> {
    let (mut data, mut size) = (0u32, size_of::<u32>() as u32);
    unsafe { RegGetValueW(HKEY_CURRENT_USER, key, value, RRF_RT_REG_DWORD, None, Some((&raw mut data).cast()), Some(&mut size)) }
        .is_ok().then_some(data)
}

fn read_system_appearance(settings: &mut SystemSettings) {
    let unchanged = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    let mut contrast = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    let mut animations = BOOL(1);
    settings.high_contrast = unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, contrast.cbSize, Some((&raw mut contrast).cast()), unchanged) }
        .is_ok_and(|()| contrast.dwFlags.contains(HCF_HIGHCONTRASTON));
    settings.reduced_motion = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut animations).cast()), unchanged) }
        .is_ok_and(|()| !animations.as_bool());
    let personalize = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    settings.dark = user_dword(personalize, w!("AppsUseLightTheme")).map(|light| light == 0);
    settings.reduced_transparency = user_dword(personalize, w!("EnableTransparency")) == Some(0);
    settings.accent = user_dword(w!("Software\\Microsoft\\Windows\\DWM"), w!("AccentColor")).map(|abgr| [abgr as u8, (abgr >> 8) as u8, (abgr >> 16) as u8]);
}

pub(crate) struct Win32Services {
    hwnd: Arc<AtomicUsize>,
    app: Mutex<Option<&'static str>>,
    settings: Arc<SystemSettingsSource>,
}

impl Win32Services {
    pub(crate) fn new(hwnd: Arc<AtomicUsize>) -> Self {
        let languages = preferred_ui_languages();
        let settings = Arc::new(SystemSettingsSource::new(SystemSettings { languages, ..Default::default() }));
        let services = Self { hwnd, app: Mutex::default(), settings };
        services.system_settings_changed();
        services
    }

    pub(crate) fn system_settings_changed(&self) {
        let source = Arc::downgrade(&self.settings);
        let _ = std::thread::Builder::new().name("ctk-system-settings".into()).spawn(move || {
            let Some(source) = source.upgrade() else { return };
            let mut next = SystemSettings::clone(&source.current());
            read_system_appearance(&mut next);
            source.publish(next);
        });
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

    fn open_uri(&self, uri: &str, done: Completion<()>) {
        let (owner, uri) = (self.hwnd.load(Ordering::Acquire), uri.to_owned());
        complete_on_worker(done, move || open_uri(owner, &uri).map_err(|error| ServiceError::Failed(error.to_string())));
    }

    fn capabilities(&self) -> ServiceCapabilities {
        ServiceCapabilities {
            show_in_files: true,
            share_files: false,
            folder_picker: true,
            photo_picker: false,
        }
    }

    fn reveal_file(&self, file: &FileHandle, done: Completion<()>) {
        let Some(path) = file.local_path().map(std::path::Path::to_path_buf) else {
            done(Err(ServiceError::Unsupported));
            return;
        };
        complete_on_worker(done, move || {
            reveal_path(&path).map_err(|error| ServiceError::Failed(error.to_string()))
        });
    }

    fn system_settings(&self) -> &SystemSettingsSource { &self.settings }
}

fn reveal_path(path: &std::path::Path) -> windows::core::Result<()> {
    use windows::Win32::Foundation::E_FAIL;
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
    use windows::core::HSTRING;
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()? };
    let target = if path.exists() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    let wide = HSTRING::from(target);
    let pidl = unsafe { ILCreateFromPathW(&wide) };
    let result = if pidl.is_null() {
        Err(E_FAIL.into())
    } else {
        let res = unsafe { SHOpenFolderAndSelectItems(pidl, None, 0) };
        unsafe { ILFree(Some(pidl as *const _)) };
        res
    };
    unsafe { CoUninitialize() };
    result
}

fn open_uri(window: usize, uri: &str) -> windows::core::Result<()> {
    use windows::Win32::Foundation::{E_FAIL, HWND};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, w};
    const SHELL_EXECUTE_SUCCESS_ABOVE: isize = 32;
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()? };
    let launched = unsafe { ShellExecuteW(Some(HWND(window as _)), w!("open"), &HSTRING::from(uri), None, None, SW_SHOWNORMAL) };
    unsafe { CoUninitialize() };
    if launched.0 as isize > SHELL_EXECUTE_SUCCESS_ABOVE { Ok(()) } else { Err(E_FAIL.into()) }
}
