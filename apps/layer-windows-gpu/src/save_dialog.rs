use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{E_HANDLE, ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FileSaveDialog,
    IFileSaveDialog, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::core::{HSTRING, PCWSTR, Result};

pub(super) fn choose(window_id: u64, title: &str, suggested_name: &str) -> Result<Option<PathBuf>> {
    let owner = HWND(window_id as usize as _);
    if !unsafe { IsWindow(Some(owner)) }.as_bool() {
        return Err(E_HANDLE.into());
    }
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let result = save_path(owner, title, suggested_name);
    unsafe { CoUninitialize() };
    result
}

fn accepted(response: Result<()>) -> Result<bool> {
    match response {
        Ok(()) => Ok(true),
        Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => Ok(false),
        Err(error) => Err(error),
    }
}

fn save_path(owner: HWND, title: &str, suggested_name: &str) -> Result<Option<PathBuf>> {
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | FOS_OVERWRITEPROMPT
                | FOS_NOCHANGEDIR,
        )?;
        dialog.SetTitle(&HSTRING::from(title))?;
        dialog.SetFileName(&HSTRING::from(suggested_name))?;
        if let Some(extension) = Path::new(suggested_name)
            .extension()
            .and_then(|ext| ext.to_str())
            && !extension.is_empty()
        {
            let pattern = HSTRING::from(format!("*.{extension}"));
            let pattern_ptr = PCWSTR(pattern.as_ptr());
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: pattern_ptr,
                pszSpec: pattern_ptr,
            }])?;
            dialog.SetDefaultExtension(&HSTRING::from(extension))?;
        }
        if !accepted(dialog.Show(Some(owner)))? {
            return Ok(None);
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let selected = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(PathBuf::from(selected)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn save_dialog_distinguishes_accept_cancel_and_failure() {
        assert!(accepted(Ok(())).unwrap());
        assert!(!accepted(Err(ERROR_CANCELLED.into())).unwrap());
        assert_eq!(accepted(Err(E_HANDLE.into())).unwrap_err().code(), E_HANDLE);
    }

    #[test]
    fn unavailable_owner_cannot_open_an_unparented_dialog() {
        let error = choose(0, "Save", "recording.capystrokes").unwrap_err();
        assert_eq!(error.code(), E_HANDLE);
    }
}
