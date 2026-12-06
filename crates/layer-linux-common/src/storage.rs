//! XDG folders for this installation. Development builds use their own app ID
//! and folders, so they never open an installed release's files.
use layer_host::StorageRoots;
use std::{ffi::OsString, path::PathBuf};

pub const APP_ID: &str = if cfg!(feature = "release-identity") {
    "art.capycanvas.CapyCanvas"
} else {
    "art.capycanvas.CapyCanvas.Devel"
};
const FOLDER: &str = if cfg!(feature = "release-identity") { "capycanvas" } else { "capycanvas-devel" };

/// Test builds store nothing unless `CAPY_STORAGE_DIR` names a private folder;
/// without one they keep only anonymous temporary files in the system folder.
fn xdg_dir(env: impl Fn(&str) -> Option<OsString>, key: &str, fallback: &str) -> Result<PathBuf, String> {
    if let Some(value) = env(key).map(PathBuf::from).filter(|p| p.is_absolute()) { return Ok(value); }
    let home = env("HOME").map(PathBuf::from).filter(|p| p.is_absolute())
        .ok_or_else(|| format!("Cannot resolve {key}: HOME is unset or relative"))?;
    Ok(home.join(fallback))
}
fn xdg_roots(env: impl Fn(&str) -> Option<OsString>) -> Result<StorageRoots, String> {
    let cache = xdg_dir(&env, "XDG_CACHE_HOME", ".cache")?.join(FOLDER);
    Ok(StorageRoots {
        config: xdg_dir(&env, "XDG_CONFIG_HOME", ".config")?.join(FOLDER),
        data: xdg_dir(&env, "XDG_DATA_HOME", ".local/share")?.join(FOLDER),
        state: xdg_dir(&env, "XDG_STATE_HOME", ".local/state")?.join(FOLDER),
        temp: cache.join("temp"),
        cache,
    })
}

pub fn roots() -> Option<&'static StorageRoots> { installation_roots().ok().flatten() }

pub fn downloads() -> Option<PathBuf> { downloads_in(|key| std::env::var_os(key), |path| std::fs::read_to_string(path).ok()) }

fn downloads_in(env: impl Fn(&str) -> Option<OsString>, read: impl Fn(&std::path::Path) -> Option<String>) -> Option<PathBuf> {
    let home = env("HOME").map(PathBuf::from).filter(|p| p.is_absolute())?;
    let config = xdg_dir(&env, "XDG_CONFIG_HOME", ".config").ok()?;
    let configured = read(&config.join("user-dirs.dirs")).and_then(|dirs| dirs.lines().find_map(|line| {
        let value = line.trim().strip_prefix("XDG_DOWNLOAD_DIR")?.trim_start().strip_prefix('=')?.trim().trim_matches('"');
        let path = value.strip_prefix("$HOME").map_or_else(|| PathBuf::from(value), |rest| home.join(rest.trim_start_matches('/')));
        path.is_absolute().then_some(path)
    }));
    Some(configured.unwrap_or_else(|| home.join("Downloads")))
}

pub fn installation_roots() -> Result<Option<&'static StorageRoots>, String> {
    static ROOTS: std::sync::OnceLock<Result<Option<StorageRoots>, String>> = std::sync::OnceLock::new();
    ROOTS.get_or_init(|| {
        if cfg!(any(test, feature = "test-support")) && std::env::var_os(layer_host::storage::STORAGE_OVERRIDE).is_none() {
            layer_core::temp_files::set_directory(std::env::temp_dir())?;
            return Ok(None);
        }
        StorageRoots::resolve(|| xdg_roots(|key| std::env::var_os(key))).map(Some)
            .inspect_err(|error| eprintln!("{error}; nothing will be saved"))
    }).as_ref().map(Option::as_ref).map_err(Clone::clone)
}

/// Test builds use workspaces and sessions only when the test created their folders.
fn active(path: std::path::PathBuf) -> Option<std::path::PathBuf> {
    (!cfg!(any(test, feature = "test-support")) || path.exists()).then_some(path)
}
pub fn workspaces() -> Option<&'static std::path::Path> {
    static PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| roots().map(StorageRoots::workspaces).and_then(active)).as_deref()
}
pub fn papers() -> Option<&'static std::path::Path> {
    static PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| roots().map(StorageRoots::papers)).as_deref()
}
pub fn sessions() -> Option<&'static std::path::Path> {
    static PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| roots().map(StorageRoots::sessions).and_then(active)).as_deref()
}

/// The primary instance owns the temporary folder, so files a stopped process
/// left there are removed when the next one starts.
pub fn clear_temporary_files() {
    if let Err(error) = roots().map_or(Ok(()), StorageRoots::clear_temp) {
        eprintln!("{error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_follow_the_user_dirs_file_and_default_to_home_downloads() {
        let env = |key: &str| (key == "HOME").then(|| OsString::from("/home/painter"));
        let dirs = |text: &'static str| move |path: &std::path::Path| {
            assert_eq!(path, std::path::Path::new("/home/painter/.config/user-dirs.dirs"));
            Some(text.to_owned())
        };
        assert_eq!(downloads_in(env, dirs("XDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\n")),
            Some(PathBuf::from("/home/painter/Téléchargements")));
        assert_eq!(downloads_in(env, dirs("XDG_DOWNLOAD_DIR=\"/data/incoming\"")), Some(PathBuf::from("/data/incoming")));
        assert_eq!(downloads_in(env, |_| None), Some(PathBuf::from("/home/painter/Downloads")));
        assert_eq!(downloads_in(|_| None, |_| None), None);
    }

    #[test]
    fn xdg_roots_prefer_absolute_env_and_fallback_to_home() {
        let roots = xdg_roots(|key| match key {
            "HOME" => Some(OsString::from("/home/painter")),
            "XDG_CONFIG_HOME" => Some(OsString::from("/etc/custom-config")),
            "XDG_CACHE_HOME" => Some(OsString::from("relative/cache")),
            _ => None,
        })
        .unwrap();
        assert_eq!(roots.config, PathBuf::from("/etc/custom-config").join(FOLDER));
        assert_eq!(roots.cache, PathBuf::from("/home/painter/.cache").join(FOLDER));
        assert_eq!(roots.data, PathBuf::from("/home/painter/.local/share").join(FOLDER));
        assert_eq!(roots.state, PathBuf::from("/home/painter/.local/state").join(FOLDER));
        assert_eq!(roots.temp, PathBuf::from("/home/painter/.cache").join(FOLDER).join("temp"));
    }
}
