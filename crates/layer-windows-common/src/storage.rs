//! This installation's folders. A packaged app keeps its files in its package's
//! app data; other builds use per-user folders named for their identity, so a
//! development build never opens a release's files or windows.
use layer_host::gallery::{GalleryBackendError, GalleryFolderRoot};
use layer_host::{StorageRoots, storage::STORAGE_OVERRIDE};
use layer_ui::gallery::{CloudState, FolderId, FolderRole, GalleryFolderKind};
use std::path::{Path, PathBuf};

const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
const EXTENDED_PATH_THRESHOLD: usize = 240;

pub struct Storage {
    roots: StorageRoots,
    isolated: bool,
    instance: Vec<u16>,
    documents: Option<PathBuf>,
}

impl Storage {
    pub fn resolve(folder: &str) -> Result<Self, String> {
        let isolated = std::env::var_os(STORAGE_OVERRIDE).is_some();
        if cfg!(test) && !isolated {
            return Err(format!("Tests store files only in {STORAGE_OVERRIDE}"));
        }
        let roots = StorageRoots::resolve(|| platform(folder))?;
        let documents = roots.test_gallery_override().is_none().then(documents).flatten();
        Ok(Self { instance: instance(&roots.config), roots, isolated, documents })
    }

    pub fn roots(&self) -> &StorageRoots {
        &self.roots
    }

    pub fn gallery_roots(&self) -> Vec<GalleryFolderRoot> {
        resolve_gallery_roots(&self.roots, || self.documents.clone())
    }

    pub fn isolated(&self) -> bool {
        self.isolated
    }

    /// NUL-terminated name shared by every launch that uses these folders.
    pub fn instance_name(&self) -> &[u16] {
        self.instance.as_slice()
    }
}

fn instance(config: &Path) -> Vec<u16> {
    let hash = config.to_string_lossy().to_lowercase().encode_utf16().fold(0xcbf2_9ce4_8422_2325_u64, |hash, unit| {
        (hash ^ u64::from(unit)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("CapyCanvas-{hash:016x}").encode_utf16().chain([0]).collect()
}

#[cfg(target_os = "windows")]
fn platform(folder: &str) -> Result<StorageRoots, String> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
    use windows::{
        Storage::{ApplicationData, StorageFolder, UserDataPaths},
        Win32::{Foundation::APPMODEL_ERROR_NO_PACKAGE, Storage::FileSystem::GetTempPath2W},
        core::HSTRING,
    };
    let unavailable = |error: windows::core::Error| format!("App storage is unavailable ({error})");
    let path = |path: HSTRING| PathBuf::from(path.to_os_string());
    match ApplicationData::Current() {
        Ok(package) => {
            let folder = |folder: windows::core::Result<StorageFolder>| folder.and_then(|f| f.Path()).map(path).map_err(unavailable);
            let local = folder(package.LocalFolder())?;
            Ok(StorageRoots::new(
                local.clone(),
                local.clone(),
                local,
                folder(package.LocalCacheFolder())?,
                folder(package.TemporaryFolder())?,
            ))
        }
        Err(error) if error.code() == APPMODEL_ERROR_NO_PACKAGE.to_hresult() => {
            let user = UserDataPaths::GetDefault().map_err(unavailable)?;
            let named = |path: PathBuf| path.join("CapyAtelier").join(folder);
            let local = named(path(user.LocalAppData().map_err(unavailable)?));
            let mut temp = [0; 261];
            let length = unsafe { GetTempPath2W(Some(&mut temp)) } as usize;
            if length == 0 || length >= temp.len() {
                return Err("App storage is unavailable (no temporary folder)".into());
            }
            Ok(StorageRoots::new(
                named(path(user.RoamingAppData().map_err(unavailable)?)),
                local.clone(),
                local.clone(),
                local.join("Cache"),
                PathBuf::from(OsString::from_wide(&temp[..length])).join(folder),
            ))
        }
        Err(error) => Err(unavailable(error)),
    }
}

#[cfg(not(target_os = "windows"))]
fn platform(_folder: &str) -> Result<StorageRoots, String> {
    Err("App storage is only available on Windows".into())
}

#[cfg(target_os = "windows")]
fn known_folder_path(folder: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let path = unsafe { SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None) }.ok();
    let text = path.and_then(|path| {
        let text = unsafe { path.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(path.0 as _)) };
        text
    });
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    text.map(PathBuf::from)
}

#[cfg(target_os = "windows")]
pub fn documents() -> Option<PathBuf> {
    known_folder_path(&windows::Win32::UI::Shell::FOLDERID_Documents)
}

#[cfg(not(target_os = "windows"))]
pub fn documents() -> Option<PathBuf> {
    None
}

#[cfg(target_os = "windows")]
pub fn downloads() -> Option<PathBuf> {
    known_folder_path(&windows::Win32::UI::Shell::FOLDERID_Downloads)
}

#[cfg(not(target_os = "windows"))]
pub fn downloads() -> Option<PathBuf> {
    None
}

pub fn gallery_roots_with(roots: &StorageRoots, documents_dir: Option<PathBuf>) -> Vec<GalleryFolderRoot> {
    resolve_gallery_roots(roots, || documents_dir)
}

fn resolve_gallery_roots(roots: &StorageRoots, documents_dir: impl FnOnce() -> Option<PathBuf>) -> Vec<GalleryFolderRoot> {
    if let Some(override_dir) = roots.test_gallery_override() {
        let mut out = vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::Documents { folder_name: None },
            path: override_dir.clone(),
            access_override: None,
        }];
        let fallback = roots.fallback_gallery();
        if fallback != override_dir {
            out.push(GalleryFolderRoot {
                id: FolderId::fallback(),
                role: FolderRole::Fallback,
                kind: GalleryFolderKind::OnDevice,
                path: fallback,
                access_override: None,
            });
        }
        return out;
    }
    let fallback = roots.fallback_gallery();
    let Some(docs) = documents_dir() else {
        return vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::OnDevice,
            path: fallback,
            access_override: None,
        }];
    };
    let primary = docs.join("Capy Canvas");
    let mut out = vec![GalleryFolderRoot {
        id: FolderId::primary(),
        role: FolderRole::Primary,
        kind: GalleryFolderKind::Documents { folder_name: None },
        path: primary.clone(),
        access_override: None,
    }];
    if fallback != primary {
        out.push(GalleryFolderRoot {
            id: FolderId::fallback(),
            role: FolderRole::Fallback,
            kind: GalleryFolderKind::OnDevice,
            path: fallback,
            access_override: None,
        });
    }
    out
}

pub fn gallery_roots(roots: &StorageRoots) -> Vec<GalleryFolderRoot> {
    resolve_gallery_roots(roots, documents)
}

pub fn cloud_state_from_win32_attrs(attrs: u32) -> CloudState {
    if attrs == u32::MAX {
        return CloudState::Local;
    }
    if attrs & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_OFFLINE) != 0 {
        CloudState::Evicted
    } else {
        CloudState::Local
    }
}

pub fn extended_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw.len() <= EXTENDED_PATH_THRESHOLD || raw.starts_with(r"\\?\") || raw.starts_with(r"\\.\") {
        return path.to_path_buf();
    }
    if let Some(unc) = raw.strip_prefix(r"\\") {
        PathBuf::from(format!(r"\\?\UNC\{unc}"))
    } else {
        PathBuf::from(format!(r"\\?\{raw}"))
    }
}

#[cfg(target_os = "windows")]
pub fn probe_cloud_state(path: &Path, listed: Option<&std::fs::Metadata>) -> CloudState {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::{
        FIND_FIRST_EX_FLAGS, FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, WIN32_FIND_DATAW,
    };
    use windows::core::HSTRING;
    if let Some(listed) = listed {
        return cloud_state_from_win32_attrs(listed.file_attributes());
    }
    let wide = HSTRING::from(extended_path(path).as_path());
    let mut found = WIN32_FIND_DATAW::default();
    let search = unsafe {
        FindFirstFileExW(&wide, FindExInfoBasic, (&raw mut found).cast(), FindExSearchNameMatch, None, FIND_FIRST_EX_FLAGS(0))
    };
    match search {
        Ok(handle) => {
            let _ = unsafe { FindClose(handle) };
            cloud_state_from_win32_attrs(found.dwFileAttributes)
        }
        Err(_) => CloudState::Local,
    }
}

#[cfg(not(target_os = "windows"))]
pub fn probe_cloud_state(_path: &Path, _listed: Option<&std::fs::Metadata>) -> CloudState {
    CloudState::Local
}

pub fn start_cloud_download(path: &Path) -> Result<(), GalleryBackendError> {
    use std::io::Read;
    let target = extended_path(path);
    let mut file = std::fs::File::open(&target)
        .map_err(|err| GalleryBackendError::Unreachable(err.to_string()))?;
    let mut byte = [0u8; 1];
    let _ = file.read(&mut byte);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_installation_has_its_own_instance_name() {
        let release = instance(Path::new(r"C:\Users\Painter\AppData\Roaming\CapyAtelier\CapyCanvas"));
        let development = instance(Path::new(r"C:\Users\Painter\AppData\Roaming\CapyAtelier\CapyCanvas-Dev"));
        let isolated = instance(&StorageRoots::within(Path::new(r"C:\fixtures\run\profile")).config);
        let gpu = instance(Path::new(r"C:\Users\Painter\AppData\Roaming\CapyAtelier\CapyCanvas-Gpu-Dev"));
        assert_ne!(gpu, release);
        assert_ne!(gpu, development);
        assert_ne!(gpu, isolated);
        assert_ne!(release, development);
        assert_ne!(release, isolated);
        assert_eq!(release, instance(Path::new(r"c:\users\painter\appdata\roaming\capyatelier\capycanvas")));
        assert_eq!(release.last(), Some(&0));
        assert_eq!(release.iter().filter(|unit| **unit == 0).count(), 1);
        assert_eq!(String::from_utf16(&release[..release.len() - 1]).unwrap().len(), "CapyCanvas-".len() + 16);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn an_unpackaged_build_uses_known_folders_named_for_its_identity() {
        let folder = "CapyCanvas-Dev";
        let roots = platform(folder).unwrap();
        let named = Path::new("CapyAtelier").join(folder);
        assert!(roots.config.ends_with(&named) && roots.data.ends_with(&named));
        assert_ne!(roots.config, roots.data);
        assert_eq!(roots.state, roots.data);
        assert_eq!(roots.cache, roots.data.join("Cache"));
        assert!(roots.temp.ends_with(folder) && !roots.temp.starts_with(&roots.data));
        assert!([&roots.config, &roots.data, &roots.temp].iter().all(|path| path.is_absolute()));
    }

    #[test]
    fn cloud_attrs_detect_onedrive_placeholders_without_opening_files() {
        assert_eq!(cloud_state_from_win32_attrs(0), CloudState::Local);
        assert_eq!(cloud_state_from_win32_attrs(0x20), CloudState::Local);
        assert_eq!(cloud_state_from_win32_attrs(u32::MAX), CloudState::Local);
        assert_eq!(
            cloud_state_from_win32_attrs(FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS),
            CloudState::Evicted
        );
        assert_eq!(
            cloud_state_from_win32_attrs(FILE_ATTRIBUTE_RECALL_ON_OPEN),
            CloudState::Evicted
        );
        assert_eq!(
            cloud_state_from_win32_attrs(FILE_ATTRIBUTE_OFFLINE),
            CloudState::Evicted
        );
    }

    #[test]
    fn extended_path_adds_long_path_and_unc_prefixes_above_threshold() {
        let short = Path::new(r"C:\Users\Painter\Documents\Capy Canvas\Sketch.capy");
        assert_eq!(extended_path(short), short);
        let long_local = format!(r"C:\Users\Painter\Documents\{}\Sketch.capy", "a".repeat(240));
        assert!(extended_path(Path::new(&long_local)).to_string_lossy().starts_with(r"\\?\C:\"));
        let long_unc = format!(r"\\server\share\{}\Sketch.capy", "b".repeat(240));
        assert!(extended_path(Path::new(&long_unc)).to_string_lossy().starts_with(r"\\?\UNC\server\share\"));
        let already = format!(r"\\?\C:\{}\Sketch.capy", "c".repeat(240));
        assert_eq!(extended_path(Path::new(&already)), Path::new(&already));
    }

    #[test]
    fn gallery_roots_prefer_override_then_documents_with_fallback() {
        let roots = StorageRoots::within(Path::new("/tmp/capy-win-roots"));
        let folders = gallery_roots_with(&roots, Some(PathBuf::from("/docs")));
        assert_eq!(folders.len(), 2);
        assert_eq!(folders[0].id, FolderId::primary());
        assert_eq!(folders[0].path, PathBuf::from("/docs/Capy Canvas"));
        assert_eq!(folders[1].id, FolderId::fallback());
        assert_eq!(folders[1].path, roots.fallback_gallery());

        let fallback_only = gallery_roots_with(&roots, None);
        assert_eq!(fallback_only.len(), 1);
        assert_eq!(fallback_only[0].kind, GalleryFolderKind::OnDevice);

        let overridden = StorageRoots::within(Path::new("/tmp/capy-win-roots"))
            .with_gallery_override(PathBuf::from("/tmp/capy-win-roots/gallery"));
        let isolated = resolve_gallery_roots(&overridden, || {
            panic!("isolated gallery override must not query shell known folders")
        });
        assert_eq!(isolated.len(), 2);
        assert_eq!(isolated[0].path, PathBuf::from("/tmp/capy-win-roots/gallery"));
        assert_eq!(isolated[1].path, overridden.fallback_gallery());
    }
}
