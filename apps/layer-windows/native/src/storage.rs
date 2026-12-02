use layer_host::StorageRoots;
use layer_windows_common::storage::Storage;
use std::sync::OnceLock;

const FOLDER: &str = if cfg!(feature = "release-identity") { "CapyCanvas" } else { "CapyCanvas-Dev" };

fn storage() -> Result<&'static Storage, String> {
    static STORAGE: OnceLock<Result<Storage, String>> = OnceLock::new();
    STORAGE.get_or_init(|| {
        if cfg!(test) && std::env::var_os(layer_host::storage::STORAGE_OVERRIDE).is_none() {
            return Err(format!("Tests store files only in {}", layer_host::storage::STORAGE_OVERRIDE));
        }
        Storage::resolve(FOLDER)
    }).as_ref().map_err(Clone::clone)
}

pub(crate) fn roots() -> Result<&'static StorageRoots, String> {
    storage().map(Storage::roots)
}

#[cfg_attr(not(target_os = "windows"), expect(dead_code, reason = "Used by the Windows host"))]
pub(crate) fn isolated() -> bool {
    storage().is_ok_and(Storage::isolated)
}

#[cfg_attr(not(target_os = "windows"), expect(dead_code, reason = "Used by the Windows entry point"))]
pub(crate) fn instance_name() -> Result<&'static [u16], String> {
    storage().map(Storage::instance_name)
}
