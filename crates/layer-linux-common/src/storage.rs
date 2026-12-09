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

fn xdg_dir(env: impl Fn(&str) -> Option<OsString>, key: &str, fallback: &str) -> Result<PathBuf, String> {
    if let Some(value) = env(key).map(PathBuf::from).filter(|p| p.is_absolute()) { return Ok(value); }
    let home = env("HOME").map(PathBuf::from).filter(|p| p.is_absolute())
        .ok_or_else(|| format!("Cannot resolve {key}: HOME is unset or relative"))?;
    Ok(home.join(fallback))
}
fn xdg_roots(env: impl Fn(&str) -> Option<OsString>) -> Result<StorageRoots, String> {
    let cache = xdg_dir(&env, "XDG_CACHE_HOME", ".cache")?.join(FOLDER);
    Ok(StorageRoots::new(
        xdg_dir(&env, "XDG_CONFIG_HOME", ".config")?.join(FOLDER),
        xdg_dir(&env, "XDG_DATA_HOME", ".local/share")?.join(FOLDER),
        xdg_dir(&env, "XDG_STATE_HOME", ".local/state")?.join(FOLDER),
        cache.clone(),
        cache.join("temp"),
    ))
}

pub fn roots() -> Option<&'static StorageRoots> { installation_roots().ok().flatten() }

pub fn downloads() -> Option<PathBuf> {
    user_dir_in(
        |key| std::env::var_os(key),
        |path| std::fs::read_to_string(path).ok(),
        "XDG_DOWNLOAD_DIR",
        "Downloads",
        false,
    )
}

pub fn documents() -> Option<PathBuf> {
    user_dir_in(
        |key| std::env::var_os(key),
        |path| std::fs::read_to_string(path).ok(),
        "XDG_DOCUMENTS_DIR",
        "Documents",
        true,
    )
}

pub fn gallery_documents() -> Option<PathBuf> {
    documents().map(|dir| dir.join("Capy Canvas"))
}

pub fn gallery_roots(roots: &StorageRoots) -> Vec<layer_host::gallery::GalleryFolderRoot> {
    let flatpak_info = std::fs::read_to_string("/.flatpak-info").ok();
    gallery_roots_with(roots, gallery_documents(), flatpak_info.as_deref())
}

fn flatpak_documents_access(
    info: &str,
    documents_gallery: &std::path::Path,
) -> Option<layer_ui::gallery::GalleryAccessState> {
    use layer_ui::gallery::GalleryAccessState;
    let mut in_context = false;
    let mut filesystems = None;
    for line in info.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_context = trimmed == "[Context]";
            continue;
        }
        if in_context && let Some(rest) = trimmed.strip_prefix("filesystems=") {
            filesystems = Some(rest);
            break;
        }
    }
    let Some(list) = filesystems else {
        return Some(GalleryAccessState::Unreachable);
    };
    let mut granted: Option<bool> = None;
    for raw in list.split(';').map(str::trim).filter(|entry| !entry.is_empty()) {
        let (negated, entry) = match raw.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, raw),
        };
        let (path_spec, readonly) = match entry.rsplit_once(':') {
            Some((head, "ro")) => (head, true),
            Some((head, "rw" | "create")) => (head, false),
            _ => (entry, false),
        };
        let spec = path_spec.trim_end_matches('/');
        let covers = matches!(
            spec,
            "host" | "home" | "xdg-documents" | "xdg-documents/Capy Canvas"
        ) || (spec.starts_with('/') && documents_gallery.starts_with(std::path::Path::new(spec)));
        if covers {
            granted = if negated { None } else { Some(!readonly) };
        }
    }
    match granted {
        Some(true) => None,
        Some(false) => Some(GalleryAccessState::ReadOnly),
        None => Some(GalleryAccessState::Unreachable),
    }
}

fn gallery_roots_with(
    roots: &StorageRoots,
    documents_gallery: Option<PathBuf>,
    flatpak_info: Option<&str>,
) -> Vec<layer_host::gallery::GalleryFolderRoot> {
    use layer_host::gallery::GalleryFolderRoot;
    use layer_ui::gallery::{FolderId, FolderRole, GalleryFolderKind};

    if let Some(override_dir) = roots.test_gallery_override() {
        return vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::OnDevice,
            path: override_dir,
            access_override: None,
        }];
    }
    let fallback_path = roots.fallback_gallery();
    let Some(primary_path) = documents_gallery else {
        return vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: GalleryFolderKind::OnDevice,
            path: fallback_path,
            access_override: None,
        }];
    };
    let folder_name = primary_path
        .parent()
        .and_then(|parent| parent.file_name())
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && *name != "Documents")
        .map(str::to_owned);
    let access_override = flatpak_info.and_then(|info| flatpak_documents_access(info, &primary_path));
    let mut out = vec![GalleryFolderRoot {
        id: FolderId::primary(),
        role: FolderRole::Primary,
        kind: GalleryFolderKind::Documents { folder_name },
        path: primary_path.clone(),
        access_override,
    }];
    if fallback_path != primary_path {
        out.push(GalleryFolderRoot {
            id: FolderId::fallback(),
            role: FolderRole::Fallback,
            kind: GalleryFolderKind::OnDevice,
            path: fallback_path,
            access_override: None,
        });
    }
    out
}

fn user_dir_in(
    env: impl Fn(&str) -> Option<OsString>,
    read: impl Fn(&std::path::Path) -> Option<String>,
    key: &str,
    fallback: &str,
    reject_home: bool,
) -> Option<PathBuf> {
    let home = env("HOME").map(PathBuf::from).filter(|p| p.is_absolute())?;
    let config = xdg_dir(&env, "XDG_CONFIG_HOME", ".config").ok()?;
    let configured = read(&config.join("user-dirs.dirs")).and_then(|dirs| {
        dirs.lines().find_map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with('#') {
                return None;
            }
            let value = trimmed
                .strip_prefix(key)?
                .trim_start()
                .strip_prefix('=')?
                .trim()
                .trim_matches('"');
            let path = value.strip_prefix("$HOME").map_or_else(
                || PathBuf::from(value),
                |rest| {
                    let rest = rest.trim_start_matches('/');
                    if rest.is_empty() {
                        home.clone()
                    } else {
                        home.join(rest)
                    }
                },
            );
            if !path.is_absolute() || (reject_home && path == home) {
                return None;
            }
            Some(path)
        })
    });
    Some(configured.unwrap_or_else(|| home.join(fallback)))
}

static INSTALLED_APP: std::sync::OnceLock<()> = std::sync::OnceLock::new();

pub fn open_installed_app_folders() {
    let _ = INSTALLED_APP.set(());
}

pub fn installation_roots() -> Result<Option<&'static StorageRoots>, String> {
    static ROOTS: std::sync::OnceLock<Result<Option<StorageRoots>, String>> = std::sync::OnceLock::new();
    ROOTS.get_or_init(|| {
        if INSTALLED_APP.get().is_none() && std::env::var_os(layer_host::storage::STORAGE_OVERRIDE).is_none() {
            layer_core::temp_files::set_directory(std::env::temp_dir())?;
            return Ok(None);
        }
        StorageRoots::resolve(|| xdg_roots(|key| std::env::var_os(key))).map(Some)
            .inspect_err(|error| eprintln!("{error}; nothing will be saved"))
    }).as_ref().map(Option::as_ref).map_err(Clone::clone)
}

fn active(path: std::path::PathBuf) -> Option<std::path::PathBuf> {
    (INSTALLED_APP.get().is_some() || path.exists()).then_some(path)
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
        assert_eq!(
            user_dir_in(env, dirs("XDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\n"), "XDG_DOWNLOAD_DIR", "Downloads", false),
            Some(PathBuf::from("/home/painter/Téléchargements"))
        );
        assert_eq!(
            user_dir_in(env, dirs("XDG_DOWNLOAD_DIR=\"/data/incoming\""), "XDG_DOWNLOAD_DIR", "Downloads", false),
            Some(PathBuf::from("/data/incoming"))
        );
        assert_eq!(
            user_dir_in(env, |_| None, "XDG_DOWNLOAD_DIR", "Downloads", false),
            Some(PathBuf::from("/home/painter/Downloads"))
        );
        assert_eq!(user_dir_in(|_| None, |_| None, "XDG_DOWNLOAD_DIR", "Downloads", false), None);
    }

    #[test]
    fn documents_follow_xdg_and_reject_bare_home_and_gallery_roots_include_fallback() {
        let env = |key: &str| (key == "HOME").then(|| OsString::from("/home/painter"));
        assert_eq!(
            user_dir_in(env, |_| Some("XDG_DOCUMENTS_DIR=\"$HOME/Dokumente\"\n".into()), "XDG_DOCUMENTS_DIR", "Documents", true),
            Some(PathBuf::from("/home/painter/Dokumente"))
        );
        assert_eq!(
            user_dir_in(env, |_| Some("XDG_DOCUMENTS_DIR=\"$HOME/\"\n".into()), "XDG_DOCUMENTS_DIR", "Documents", true),
            Some(PathBuf::from("/home/painter/Documents"))
        );
        assert_eq!(
            user_dir_in(env, |_| Some("XDG_DOCUMENTS_DIR=\"$HOME\"\n".into()), "XDG_DOCUMENTS_DIR", "Documents", true),
            Some(PathBuf::from("/home/painter/Documents"))
        );
        assert_eq!(
            user_dir_in(env, |_| None, "XDG_DOCUMENTS_DIR", "Documents", true),
            Some(PathBuf::from("/home/painter/Documents"))
        );

        let roots = StorageRoots::within(std::path::Path::new("/home/painter/.local/share/capycanvas-test"));
        let resolved = gallery_roots_with(
            &roots,
            Some(PathBuf::from("/home/painter/Documents/Capy Canvas")),
            None,
        );
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].path, PathBuf::from("/home/painter/Documents/Capy Canvas"));
        assert_eq!(
            resolved[0].kind,
            layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None }
        );
        assert_eq!(resolved[0].access_override, None);
        assert_eq!(resolved[1].path, roots.fallback_gallery());
        assert_eq!(resolved[1].kind, layer_ui::gallery::GalleryFolderKind::OnDevice);

        let localized = gallery_roots_with(
            &roots,
            Some(PathBuf::from("/home/painter/Dokumente/Capy Canvas")),
            None,
        );
        assert_eq!(
            localized[0].kind,
            layer_ui::gallery::GalleryFolderKind::Documents {
                folder_name: Some("Dokumente".into()),
            }
        );

        let flatpak_granted = "[Context]\nfilesystems=xdg-documents/Capy Canvas:create;\n";
        let fp_ok = gallery_roots_with(
            &roots,
            Some(PathBuf::from("/home/painter/Documents/Capy Canvas")),
            Some(flatpak_granted),
        );
        assert_eq!(fp_ok[0].access_override, None);

        let flatpak_ro = "[Context]\nfilesystems=xdg-documents/Capy Canvas:ro;\n";
        let fp_ro = gallery_roots_with(
            &roots,
            Some(PathBuf::from("/home/painter/Documents/Capy Canvas")),
            Some(flatpak_ro),
        );
        assert_eq!(
            fp_ro[0].access_override,
            Some(layer_ui::gallery::GalleryAccessState::ReadOnly)
        );

        let flatpak_revoked = "[Context]\nsockets=wayland;\n";
        let fp_none = gallery_roots_with(
            &roots,
            Some(PathBuf::from("/home/painter/Documents/Capy Canvas")),
            Some(flatpak_revoked),
        );
        assert_eq!(
            fp_none[0].access_override,
            Some(layer_ui::gallery::GalleryAccessState::Unreachable)
        );
        assert_eq!(fp_none[1].access_override, None);

        let override_dir = PathBuf::from("/home/painter/.local/share/capycanvas-test/gallery");
        let overridden = gallery_roots_with(
            &roots.clone().with_gallery_override(override_dir.clone()),
            Some(PathBuf::from("/home/painter/Documents/Capy Canvas")),
            None,
        );
        assert_eq!(overridden.len(), 1);
        assert_eq!(overridden[0].path, override_dir);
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
