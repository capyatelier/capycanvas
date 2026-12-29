//! Where an installation keeps its files. Each host supplies its platform's
//! folder for every kind of file; the place of each store within them is named here.
use std::path::{Path, PathBuf};

pub const STORAGE_OVERRIDE: &str = "CAPY_STORAGE_DIR";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageRoots {
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub cache: PathBuf,
    pub temp: PathBuf,
    gallery_override: Option<PathBuf>,
}

impl StorageRoots {
    pub fn new(config: PathBuf, data: PathBuf, state: PathBuf, cache: PathBuf, temp: PathBuf) -> Self {
        Self { config, data, state, cache, temp, gallery_override: None }
    }

    pub fn within(directory: &Path) -> Self {
        Self::new(
            directory.join("config"),
            directory.join("data"),
            directory.join("state"),
            directory.join("cache"),
            directory.join("temp"),
        )
    }

    pub fn with_gallery_override(mut self, directory: PathBuf) -> Self {
        self.gallery_override = Some(directory);
        self
    }

    /// `CAPY_STORAGE_DIR` replaces the platform folders with one private folder;
    /// a relative name is a folder inside the platform's temporary folder, which
    /// tests of sandboxed apps can name without knowing the app's container.
    /// The installation's temporary folder is set from the result.
    pub fn resolve(platform: impl FnOnce() -> Result<Self, String>) -> Result<Self, String> {
        let roots = Self::chosen(std::env::var_os(STORAGE_OVERRIDE).map(PathBuf::from), platform)?;
        layer_core::temp_files::set_directory(roots.temp.clone())?;
        #[cfg(not(target_arch = "wasm32"))]
        layer_render_wgpu::SavedPipelines::register(roots.shaders());
        Ok(roots)
    }

    fn chosen(directory: Option<PathBuf>, platform: impl FnOnce() -> Result<Self, String>) -> Result<Self, String> {
        let roots = match directory {
            Some(directory) if directory.is_absolute() => {
                Self::within(&directory).with_gallery_override(directory.join("gallery"))
            }
            Some(name) => {
                let target = platform()?.temp.join(name);
                Self::within(&target).with_gallery_override(target.join("gallery"))
            }
            None => platform()?,
        };
        if [&roots.config, &roots.data, &roots.state, &roots.cache, &roots.temp]
            .iter()
            .any(|path| !path.is_absolute())
        {
            return Err("App storage folders must be absolute paths".into());
        }
        Ok(roots)
    }

    /// Removes what earlier processes left in the temporary folder. Only the
    /// process that owns the installation calls this, before it creates any.
    pub fn clear_temp(&self) -> Result<(), String> {
        match std::fs::remove_dir_all(&self.temp) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!("Cannot clear temporary files: {error}")),
            _ => Ok(()),
        }
    }

    pub fn settings(&self) -> PathBuf {
        self.config.join("settings.json")
    }
    pub fn export_presets(&self) -> PathBuf {
        self.config.join("export-presets")
    }
    pub fn color_profiles(&self) -> PathBuf {
        self.data.join("color-profiles")
    }
    pub fn workspaces(&self) -> PathBuf {
        self.data.join("workspaces")
    }
    pub fn fonts(&self) -> PathBuf {
        self.data.join("fonts")
    }
    pub fn papers(&self) -> PathBuf {
        self.data.join("papers")
    }
    pub fn sessions(&self) -> PathBuf {
        self.state.join("sessions")
    }
    pub fn run_log(&self) -> PathBuf {
        self.state.join("run-log")
    }
    pub fn file_dialogs(&self) -> PathBuf {
        self.state.join("file-dialogs")
    }
    pub fn import_reports_seen(&self) -> PathBuf {
        self.state.join("import-reports-seen.json")
    }
    /// The latest copied image other apps read; it outlives the process that copied it.
    pub fn clipboard(&self) -> PathBuf {
        self.cache.join("clipboard")
    }
    pub fn shaders(&self) -> PathBuf {
        self.cache.join("shaders")
    }
    pub fn thumbnails(&self) -> PathBuf {
        self.cache.join("thumbnails")
    }
    pub fn fallback_gallery(&self) -> PathBuf {
        self.data.join("gallery")
    }
    pub fn gallery_trash(&self) -> PathBuf {
        self.data.join("recently-deleted")
    }
    pub fn test_gallery_override(&self) -> Option<PathBuf> {
        self.gallery_override.clone()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl StorageRoots {
    pub fn remembered_folder(&self, folder: layer_ui::ChooserFolder) -> Option<PathBuf> {
        let bytes = layer_core::package::session_store::read_bounded(&self.file_dialogs().join(folder.key()), REMEMBERED_FOLDER_BYTES).ok()?;
        folder_from_uri(std::str::from_utf8(&bytes).ok()?).filter(|path| path.is_dir())
    }
    pub fn remember_folder(&self, folder: layer_ui::ChooserFolder, chosen: &Path) -> Result<(), String> {
        let Some(parent) = chosen.parent().filter(|parent| parent.is_absolute()) else { return Ok(()) };
        layer_core::package::session_store::atomic_replace(&self.file_dialogs().join(folder.key()), folder_uri(parent).as_bytes())
    }
}

#[cfg(target_arch = "wasm32")]
impl StorageRoots {
    pub fn remembered_folder(&self, _folder: layer_ui::ChooserFolder) -> Option<PathBuf> {
        None
    }
    pub fn remember_folder(&self, _folder: layer_ui::ChooserFolder, _chosen: &Path) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
const REMEMBERED_FOLDER_BYTES: u64 = 16384;
#[cfg(not(target_arch = "wasm32"))]
const URI_PATH: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS
    .add(b' ').add(b'"').add(b'#').add(b'%').add(b'<').add(b'>').add(b'?').add(b'`').add(b'{').add(b'}');

#[cfg(not(target_arch = "wasm32"))]
fn folder_uri(folder: &Path) -> String {
    let text = folder.to_string_lossy().replace('\\', "/");
    let root = if text.starts_with('/') { "file://" } else { "file:///" };
    format!("{root}{}", percent_encoding::utf8_percent_encode(&text, URI_PATH))
}

#[cfg(not(target_arch = "wasm32"))]
fn folder_from_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.trim().strip_prefix("file://")?;
    let path = percent_encoding::percent_decode_str(rest.strip_prefix("localhost").unwrap_or(rest)).decode_utf8().ok()?;
    let path = if cfg!(windows) { path.trim_start_matches('/') } else { &path };
    Some(PathBuf::from(path)).filter(|path| path.is_absolute())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn read_saved_settings(path: &Path) -> Option<String> {
    let bytes = layer_core::package::session_store::read_bounded(path, layer_ui::Settings::MAX_FILE_BYTES as u64).ok()?;
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_ui::{LanguagePreference, Settings, Theme, UiLanguage};
    use std::fs;

    #[test]
    fn load_saved_settings_reads_theme_and_language_without_modifying_file() {
        let base = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("capy-settings-read-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let settings_path = dir.join("settings.json");
        let raw = r#"{"language":{"Explicit":"en"},"theme":"dark"}"#;
        fs::write(&settings_path, raw).unwrap();

        let loaded = read_saved_settings(&settings_path).unwrap();
        let restored = Settings::restore(&loaded);
        assert_eq!(restored.theme, Some(Theme::Dark));
        assert_eq!(
            restored.language,
            LanguagePreference::Explicit(UiLanguage::English)
        );
        assert_eq!(fs::read_to_string(&settings_path).unwrap(), raw);
        assert!(read_saved_settings(&dir.join("missing.json")).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn chooser_folders_are_remembered_per_kind_in_the_gtk_format() {
        use layer_ui::ChooserFolder;
        let base = std::env::var_os("TMPDIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("capy-file-dialogs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let roots = StorageRoots::within(&dir);
        let pictures = dir.join("My Pictures #1");
        fs::create_dir_all(&pictures).unwrap();
        assert_eq!(roots.remembered_folder(ChooserFolder::Artwork), None);
        roots.remember_folder(ChooserFolder::Artwork, &pictures.join("photo.png")).unwrap();
        assert_eq!(roots.remembered_folder(ChooserFolder::Artwork), Some(pictures.clone()));
        assert_eq!(roots.remembered_folder(ChooserFolder::Export), None);
        let saved = fs::read_to_string(roots.file_dialogs().join("artwork")).unwrap();
        assert!(saved.starts_with("file:///") && saved.ends_with("My%20Pictures%20%231"), "{saved}");
        fs::write(roots.file_dialogs().join("save"), format!("file://{}", dir.display())).unwrap();
        assert_eq!(roots.remembered_folder(ChooserFolder::Save), Some(dir.clone()));
        fs::write(roots.file_dialogs().join("export"), "file:///missing/folder").unwrap();
        assert_eq!(roots.remembered_folder(ChooserFolder::Export), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_private_folder_separates_every_kind_of_file() {
        let root = Path::new("/private/capy");
        let roots = StorageRoots::within(root);
        let stores = [
            roots.settings(),
            roots.export_presets(),
            roots.color_profiles(),
            roots.workspaces(),
            roots.papers(),
            roots.sessions(),
            roots.file_dialogs(),
            roots.import_reports_seen(),
            roots.clipboard(),
            roots.shaders(),
            roots.thumbnails(),
            roots.fallback_gallery(),
            roots.temp.clone(),
        ];
        assert!(stores.iter().all(|path| path.starts_with(root)));
        assert_eq!(stores.iter().collect::<std::collections::BTreeSet<_>>().len(), stores.len());
        assert!(roots.sessions().starts_with(&roots.state));
        assert!(roots.workspaces().starts_with(&roots.data));
        assert!(roots.thumbnails().starts_with(&roots.cache));
        assert!(roots.fallback_gallery().starts_with(&roots.data));
    }

    #[test]
    fn a_relative_override_is_a_folder_in_the_platform_temporary_folder() {
        let app = std::env::temp_dir().join("app"); let private = std::env::temp_dir().join("private");
        let platform = || Ok(StorageRoots::within(&app));
        let relative = StorageRoots::chosen(Some("capy-test".into()), platform).unwrap();
        let relative_target = app.join("temp/capy-test");
        assert_eq!(relative, StorageRoots::within(&relative_target).with_gallery_override(relative_target.join("gallery")));
        assert_eq!(relative.test_gallery_override(), Some(relative_target.join("gallery")));
        let absolute = StorageRoots::chosen(Some(private.clone()), || Err("unused".into())).unwrap();
        assert_eq!(absolute, StorageRoots::within(&private).with_gallery_override(private.join("gallery")));
        assert_eq!(absolute.test_gallery_override(), Some(private.join("gallery")));
        assert_eq!(StorageRoots::within(&private).test_gallery_override(), None);
        assert_eq!(StorageRoots::chosen(None, platform).unwrap().test_gallery_override(), None);
    }

    #[test]
    fn relative_platform_folders_are_refused() {
        let relative = StorageRoots { state: PathBuf::from("state"), ..StorageRoots::within(&std::env::temp_dir().join("capy")) };
        assert!(StorageRoots::chosen(None, || Ok(relative)).is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn within_ignores_ambient_storage_override_env() {
        let sentinel = "CAPY_STORAGE_OVERRIDE_SUBPROCESS_TEST";
        if std::env::var_os(sentinel).is_none() {
            let env_dir = std::env::temp_dir().join(format!("capy-ambient-env-{}", std::process::id()));
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "storage::tests::within_ignores_ambient_storage_override_env"])
                .env(sentinel, "1")
                .env(STORAGE_OVERRIDE, &env_dir)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let env_dir = PathBuf::from(std::env::var_os(STORAGE_OVERRIDE).unwrap());
        let other = std::env::temp_dir().join(format!("capy-explicit-within-{}", std::process::id()));
        assert_eq!(StorageRoots::within(&other).test_gallery_override(), None);
        let resolved = StorageRoots::chosen(std::env::var_os(STORAGE_OVERRIDE).map(PathBuf::from), || {
            Err("unused".into())
        })
        .unwrap();
        assert_eq!(resolved.test_gallery_override(), Some(env_dir.join("gallery")));
    }
}
