use ctk_runtime::services::{FileChoice, FileChooserMode, FileChooserRequest, FileHandle};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use windows::Win32::Foundation::{E_HANDLE, ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FILEOPENDIALOGOPTIONS, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
    FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog,
    IFileDialog, IFileOpenDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::core::{HSTRING, PCWSTR, Result};

pub(crate) fn choose(window: usize, request: &FileChooserRequest) -> Result<FileChoice> {
    let owner = HWND(window as _);
    if !unsafe { IsWindow(Some(owner)) }.as_bool() {
        return Err(E_HANDLE.into());
    }
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let result = choose_paths(owner, request);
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

fn choose_paths(owner: HWND, request: &FileChooserRequest) -> Result<FileChoice> {
    unsafe {
        match &request.mode {
            FileChooserMode::Open { multiple } => {
                let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                let multiple = if *multiple { FOS_ALLOWMULTISELECT } else { FILEOPENDIALOGOPTIONS::default() };
                if !show(&dialog, owner, request, FOS_FILEMUSTEXIST | multiple)? {
                    return Ok(FileChoice::Cancelled);
                }
                let items = dialog.GetResults()?;
                (0..items.GetCount()?).map(|index| path(&items.GetItemAt(index)?)).collect::<Result<_>>().map(FileChoice::Selected)
            }
            FileChooserMode::OpenFolder => {
                let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                if !show(&dialog, owner, request, FOS_PICKFOLDERS | FOS_PATHMUSTEXIST)? {
                    return Ok(FileChoice::Cancelled);
                }
                Ok(FileChoice::Selected(vec![path(&dialog.GetResult()?)?]))
            }
            FileChooserMode::Save { name } => {
                let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
                dialog.SetFileName(&HSTRING::from(name.as_str()))?;
                if !show(&dialog, owner, request, FOS_OVERWRITEPROMPT)? {
                    return Ok(FileChoice::Cancelled);
                }
                Ok(FileChoice::Selected(vec![path(&dialog.GetResult()?)?]))
            }
        }
    }
}

fn show(dialog: &IFileDialog, owner: HWND, request: &FileChooserRequest, options: FILEOPENDIALOGOPTIONS) -> Result<bool> {
    let names: Vec<HSTRING> = request.filters.iter().map(|filter| HSTRING::from(&*filter.name)).collect();
    let patterns: Vec<HSTRING> = request.filters.iter()
        .map(|filter| HSTRING::from(filter.extensions.iter().map(|extension| format!("*.{extension}")).collect::<Vec<_>>().join(";")))
        .collect();
    let filters: Vec<COMDLG_FILTERSPEC> = names.iter().zip(&patterns)
        .map(|(name, pattern)| COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(pattern.as_ptr()) })
        .collect();
    unsafe {
        dialog.SetOptions(dialog.GetOptions()? | options | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR)?;
        dialog.SetTitle(&HSTRING::from(&*request.title))?;
        dialog.SetOkButtonLabel(&HSTRING::from(&*request.accept_label))?;
        if !filters.is_empty() {
            dialog.SetFileTypes(&filters)?;
        }
        if let Some(extension) = request.filters.first().and_then(|filter| filter.extensions.first()) {
            dialog.SetDefaultExtension(&HSTRING::from(*extension))?;
        }
        if let Some(folder) = request.folder.as_ref().and_then(|folder| folder.local_path())
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(folder), None)
        {
            dialog.SetFolder(&item)?;
        }
        accepted(dialog.Show(Some(owner)))
    }
}

fn path(item: &IShellItem) -> Result<FileHandle> {
    unsafe {
        let path = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let selected = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(FileHandle::local(selected))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_dialog_distinguishes_accept_cancel_and_failure() {
        assert!(accepted(Ok(())).unwrap());
        assert!(!accepted(Err(ERROR_CANCELLED.into())).unwrap());
        assert_eq!(accepted(Err(E_HANDLE.into())).unwrap_err().code(), E_HANDLE);
    }

    #[test]
    fn unavailable_owner_cannot_open_an_unparented_dialog() {
        let request = FileChooserRequest {
            mode: FileChooserMode::Open { multiple: true },
            title: "Open".into(),
            accept_label: "Open".into(),
            filters: Vec::new(),
            folder: None,
            staged: None,
        };
        assert_eq!(choose(0, &request).unwrap_err().code(), E_HANDLE);
    }
}
