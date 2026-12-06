#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub struct SettingsStore(std::path::PathBuf);

#[cfg(not(target_arch = "wasm32"))]
impl SettingsStore {
    pub fn file(path: std::path::PathBuf) -> Self {
        Self(path)
    }

    pub fn read(&self) -> Option<String> {
        crate::storage::read_saved_settings(&self.0)
    }

    pub fn write(&self, settings: &layer_ui::Settings) -> Result<(), String> {
        serde_json::to_vec_pretty(settings).map_err(|error| error.to_string())
            .and_then(|bytes| layer_core::package::session_store::atomic_replace(&self.0, &bytes))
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
