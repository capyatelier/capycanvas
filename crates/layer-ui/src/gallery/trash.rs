use super::naming::unique_name;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const GALLERY_TRASH_DIR: &str = ".recently-deleted";
pub const GALLERY_TRASH_META_FILE: &str = ".meta.json";
pub const GALLERY_TRASH_RETENTION_DAYS: u64 = 30;
pub const GALLERY_TRASH_RETENTION_MS: u64 = GALLERY_TRASH_RETENTION_DAYS * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashRecord {
    pub deleted_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_stack: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashIndex {
    #[serde(default)]
    pub entries: BTreeMap<String, TrashRecord>,
}

impl TrashIndex {
    pub fn parse_lenient(bytes: &[u8]) -> Self {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
            return Self::default();
        };
        let Some(entries_obj) = value.get("entries").and_then(|v| v.as_object()) else {
            return Self::default();
        };
        let mut entries = BTreeMap::new();
        for (file, record) in entries_obj {
            if let Ok(parsed) = serde_json::from_value::<TrashRecord>(record.clone()) {
                entries.insert(file.clone(), parsed);
            }
        }
        Self { entries }
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec(self).map_err(|error| error.to_string())
    }

    pub fn deleted_ms(&self, file_name: &str, fallback_mtime_ms: u64) -> u64 {
        self.entries.get(file_name).map_or(fallback_mtime_ms, |record| record.deleted_ms)
    }

    pub fn original_stack(&self, file_name: &str) -> Option<&str> {
        self.entries.get(file_name).and_then(|record| record.original_stack.as_deref())
    }
}

pub fn expired_trash_files<'a>(items: impl IntoIterator<Item = (&'a str, u64)>, now_ms: u64) -> Vec<&'a str> {
    items
        .into_iter()
        .filter(|&(_, deleted_ms)| now_ms >= deleted_ms && now_ms - deleted_ms >= GALLERY_TRASH_RETENTION_MS)
        .map(|(file, _)| file)
        .collect()
}

pub fn restore_target(name: &str, original_stack: Option<&str>, existing_in_target: &[&str]) -> (Option<String>, String) {
    (original_stack.map(str::to_owned), unique_name(name, existing_in_target))
}
