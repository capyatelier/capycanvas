#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub struct SettingsStore {
    path: std::path::PathBuf,
    earlier: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SettingsStore {
    pub fn file(path: std::path::PathBuf) -> Self {
        Self { path, earlier: None }
    }

    pub fn file_or_earlier(path: std::path::PathBuf, earlier: Option<String>) -> Self {
        Self { path, earlier }
    }

    pub fn read(&self) -> Option<String> {
        crate::storage::read_saved_settings(&self.path).or_else(|| self.earlier.clone())
    }

    pub fn write(&self, settings: &layer_ui::Settings) -> Result<(), String> {
        serde_json::to_vec_pretty(settings).map_err(|error| error.to_string())
            .and_then(|bytes| layer_core::package::session_store::atomic_replace(&self.path, &bytes))
    }
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Debug)]
pub struct SettingsStore;

#[cfg(target_arch = "wasm32")]
impl SettingsStore {
    const KEY: &str = "layer.preferences.v1";

    pub fn browser() -> Self {
        Self
    }

    pub fn read(&self) -> Option<String> {
        local_storage().ok()?.get_item(Self::KEY).ok()?
    }

    pub fn write(&self, settings: &layer_ui::Settings) -> Result<(), String> {
        let text = serde_json::to_string(settings).map_err(|error| error.to_string())?;
        local_storage()?.set_item(Self::KEY, &text).map_err(|error| format!("{error:?}"))
    }
}

#[cfg(target_arch = "wasm32")]
fn local_storage() -> Result<web_sys::Storage, String> {
    web_sys::window().ok_or("No browser window")?.local_storage().ok().flatten().ok_or_else(|| "Browser storage is unavailable".into())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::SettingsStore;

    #[test]
    fn earlier_settings_are_read_until_the_file_exists_and_never_written() {
        let directory = std::env::temp_dir().join(format!("capy-earlier-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.json");
        let earlier = r#"{"version":1,"pan_speed":1.5}"#.to_string();
        let store = SettingsStore::file_or_earlier(path.clone(), Some(earlier.clone()));
        assert_eq!(store.read(), Some(earlier));
        assert!(!path.exists());
        store.write(&layer_ui::Settings::default()).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(store.read(), Some(written));
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
