use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

const SETTINGS_TOO_LARGE: &str = "Preferences exceed the maximum file size";

#[cfg(not(target_arch = "wasm32"))]
fn lock_settings_file(path: &std::path::Path) -> Result<layer_core::package::session_store::OwnerLock, String> {
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    layer_core::package::session_store::OwnerLock::wait(&path.with_file_name(name))
}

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

    pub fn write_changes(&self, base: &layer_ui::Settings, settings: &layer_ui::Settings) -> Result<String, String> {
        let _lock = lock_settings_file(&self.path)?;
        let merged = merge_settings_value(self.read().as_deref(), base, settings)?;
        let text = serde_json::to_string_pretty(&merged).map_err(|e| e.to_string())?;
        if text.len() > layer_ui::Settings::MAX_FILE_BYTES { return Err(SETTINGS_TOO_LARGE.into()); }
        layer_core::package::session_store::atomic_replace(&self.path, text.as_bytes())?;
        Ok(text)
    }
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Debug)]
pub struct SettingsStore;

#[cfg(target_arch = "wasm32")]
impl SettingsStore {
    pub fn browser() -> Self {
        Self
    }

    pub fn read(&self) -> Option<String> {
        local_storage().ok()?.get_item(layer_ui::BROWSER_SETTINGS_KEY).ok()?
    }

    pub fn write_changes(&self, base: &layer_ui::Settings, settings: &layer_ui::Settings) -> Result<String, String> {
        let storage = local_storage()?;
        let current = storage.get_item(layer_ui::BROWSER_SETTINGS_KEY).ok().flatten();
        let merged = merge_settings_value(current.as_deref(), base, settings)?;
        let text = serde_json::to_string(&merged).map_err(|e| e.to_string())?;
        if text.len() > layer_ui::Settings::MAX_FILE_BYTES { return Err(SETTINGS_TOO_LARGE.into()); }
        storage.set_item(layer_ui::BROWSER_SETTINGS_KEY, &text).map_err(|e| format!("{e:?}"))?;
        Ok(text)
    }
}

#[cfg(target_arch = "wasm32")]
fn local_storage() -> Result<web_sys::Storage, String> {
    web_sys::window().ok_or("No browser window")?.local_storage().ok().flatten().ok_or_else(|| "Browser storage is unavailable".into())
}

fn merge_settings_value(disk: Option<&str>, base: &layer_ui::Settings, next: &layer_ui::Settings) -> Result<Value, String> {
    let mut base_val = serde_json::to_value(base).map_err(|e| e.to_string())?;
    let next_val = serde_json::to_value(next).map_err(|e| e.to_string())?;
    let (Some(base_obj), Some(next_obj)) = (base_val.as_object_mut(), next_val.as_object()) else { return Ok(next_val); };
    let Some(Value::Object(disk_obj)) = disk.and_then(|s| serde_json::from_str::<Value>(s).ok()) else { return Ok(next_val); };
    if base.quick_menus.is_none()
        && let Some(next_menus) = &next.quick_menus
        && disk_obj.contains_key("quick_menus")
    {
        let starter = next_menus
            .iter()
            .find(|menu| menu.is_unmodified_starter())
            .cloned()
            .unwrap_or_else(|| {
                layer_ui::starter_quick_menu(&layer_ui::Localizer::shared(layer_ui::UiLanguage::English))
            });
        let starter = serde_json::to_value(vec![starter]).map_err(|e| e.to_string())?;
        base_obj.insert("quick_menus".into(), starter);
    }
    Ok(Value::Object(merge_root(disk_obj, base_obj, next_obj)))
}

fn merge_root(disk: Map<String, Value>, base: &Map<String, Value>, next: &Map<String, Value>) -> Map<String, Value> {
    let shortcuts_were_valid = shortcuts_valid(&disk);
    let mut merged = merge_objects(disk, base, next, true);
    if shortcuts_were_valid && (base.get("shortcuts") != next.get("shortcuts") || base.get("keymap") != next.get("keymap")) && !shortcuts_valid(&merged) {
        resolve_shortcut_conflict(&mut merged, base, next);
    }
    merged
}

fn merge_objects(mut disk: Map<String, Value>, base: &Map<String, Value>, next: &Map<String, Value>, root: bool) -> Map<String, Value> {
    let empty = Map::new();
    let keys: BTreeSet<&str> = base.keys().chain(next.keys()).map(String::as_str).collect();
    for key in keys {
        let (b, n) = (base.get(key), next.get(key));
        if b == n { continue; }
        if root && key == "quick_menus" {
            merge_quick_menus(&mut disk, b, n);
            continue;
        }
        let objects_only = matches!(b, None | Some(Value::Object(_))) && matches!(n, None | Some(Value::Object(_)));
        if objects_only && let Some(Value::Object(d_obj)) = disk.get(key) {
            let b_obj = b.and_then(Value::as_object).unwrap_or(&empty);
            let n_obj = n.and_then(Value::as_object).unwrap_or(&empty);
            let sub = merge_objects(d_obj.clone(), b_obj, n_obj, false);
            if sub.is_empty() && n.is_none() { disk.remove(key); } else { disk.insert(key.to_owned(), Value::Object(sub)); }
        } else {
            match n {
                Some(value) => { disk.insert(key.to_owned(), value.clone()); }
                None => { disk.remove(key); }
            }
        }
    }
    disk
}

fn menu_id(value: &Value) -> Option<u64> { value.as_object()?.get("id")?.as_u64() }

fn merge_quick_menus(disk: &mut Map<String, Value>, base: Option<&Value>, next: Option<&Value>) {
    let Some(next_arr) = next.and_then(Value::as_array) else {
        match next {
            Some(value) => { disk.insert("quick_menus".into(), value.clone()); }
            None => { disk.remove("quick_menus"); }
        }
        return;
    };
    let Some(disk_arr) = disk.get("quick_menus").and_then(Value::as_array) else {
        disk.insert("quick_menus".into(), Value::Array(next_arr.clone()));
        return;
    };
    let empty = Vec::new();
    let base_arr = base.and_then(Value::as_array).unwrap_or(&empty);
    let base_by_id: HashMap<u64, &Value> = base_arr.iter().filter_map(|v| Some((menu_id(v)?, v))).collect();
    let disk_by_id: HashMap<u64, &Value> = disk_arr.iter().filter_map(|v| Some((menu_id(v)?, v))).collect();
    let mut merged = Vec::with_capacity(disk_arr.len().max(next_arr.len()));
    let mut seen_ids = HashSet::new();
    for item in next_arr {
        if let Some(id) = menu_id(item) {
            seen_ids.insert(id);
            if base_by_id.get(&id) == Some(&item) {
                if let Some(on_disk) = disk_by_id.get(&id) { merged.push((*on_disk).clone()); }
            } else {
                merged.push(item.clone());
            }
        } else {
            merged.push(item.clone());
        }
    }
    for item in disk_arr {
        match menu_id(item) {
            Some(id) if !base_by_id.contains_key(&id) && !seen_ids.contains(&id) => merged.push(item.clone()),
            None if !base_arr.contains(item) && !next_arr.contains(item) => merged.push(item.clone()),
            _ => {}
        }
    }
    disk.insert("quick_menus".into(), Value::Array(merged));
}

fn shortcuts_valid(disk: &Map<String, Value>) -> bool {
    let mut check = Map::new();
    for key in ["shortcuts", "gestures", "pen_buttons", "hold_keys", "keymap"] {
        if let Some(value) = disk.get(key) { check.insert(key.to_owned(), value.clone()); }
    }
    let english = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    serde_json::from_value::<layer_ui::Settings>(Value::Object(check))
        .is_ok_and(|settings| settings.validate_localized(&english).is_ok())
}

fn resolve_shortcut_conflict(disk: &mut Map<String, Value>, base: &Map<String, Value>, next: &Map<String, Value>) {
    let empty = Map::new();
    let b_map = base.get("shortcuts").and_then(Value::as_object).unwrap_or(&empty);
    let n_map = next.get("shortcuts").and_then(Value::as_object).unwrap_or(&empty);
    let changed: HashSet<&str> = b_map.keys().chain(n_map.keys()).map(String::as_str)
        .filter(|k| b_map.get(*k) != n_map.get(*k)).collect();
    let added_chords: Vec<&Value> = changed.iter().filter_map(|id| n_map.get(*id).and_then(Value::as_array)).flatten().collect();
    if let Some(Value::Object(shortcuts)) = disk.get("shortcuts") {
        let mut stripped = shortcuts.clone();
        for (id, value) in &mut stripped {
            if changed.contains(id.as_str()) { continue; }
            if let Value::Array(chords) = value { chords.retain(|chord| !added_chords.contains(&chord)); }
        }
        let mut candidate = disk.clone();
        candidate.insert("shortcuts".into(), Value::Object(stripped.clone()));
        if shortcuts_valid(&candidate) {
            disk.insert("shortcuts".into(), Value::Object(stripped));
            return;
        }
    }
    match next.get("shortcuts") {
        Some(value) => { disk.insert("shortcuts".into(), value.clone()); }
        None => { disk.remove("shortcuts"); }
    }
    if !shortcuts_valid(disk) {
        match next.get("keymap") {
            Some(value) => { disk.insert("keymap".into(), value.clone()); }
            None => { disk.remove("keymap"); }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{SettingsStore, merge_root};
    use layer_ui::{KeyChord, Modifiers, Settings, Theme};
    use serde_json::{Value, json};

    fn temp_store(label: &str) -> (std::path::PathBuf, SettingsStore) {
        let directory = std::env::temp_dir().join(format!(
            "capy-saved-settings-{label}-{}",
            layer_core::PortableId::random()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let store = SettingsStore::file(directory.join("settings.json"));
        (directory, store)
    }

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
        let base = Settings::restore(&store.read().unwrap());
        let mut next = base.clone();
        next.theme = Some(Theme::Dark);
        store.write_changes(&base, &next).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(store.read(), Some(written));
        let restored = Settings::restore(&store.read().unwrap());
        assert_eq!((restored.pan_speed, restored.theme), (1.5, Some(Theme::Dark)));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn write_changes_merges_only_changed_fields_and_preserves_unknown_fields() {
        let (dir, store) = temp_store("merge-fields");
        let base = Settings::default();
        let mut initial = serde_json::to_value(&base).unwrap();
        initial["future_setting"] = json!({"kept": true});
        std::fs::write(&store.path, serde_json::to_string_pretty(&initial).unwrap()).unwrap();

        let chord = KeyChord::new("k", Modifiers { command: false, shift: true, alt: true });
        let mut a = base.clone();
        a.shortcuts.insert("command.Brush".into(), vec![chord.clone()]);
        a.gestures.insert("touch.tap.2".into(), "command.Undo".into());
        store.write_changes(&base, &a).unwrap();

        let mut b = base.clone();
        b.theme = Some(Theme::Dark);
        b.gestures.insert("touch.tap.3".into(), "command.Redo".into());
        store.write_changes(&base, &b).unwrap();

        let raw: Value = serde_json::from_str(&store.read().unwrap()).unwrap();
        assert_eq!(raw["future_setting"], json!({"kept": true}));
        let restored = Settings::restore(&raw.to_string());
        assert_eq!(restored.theme, Some(Theme::Dark));
        assert_eq!(restored.shortcuts.get("command.Brush"), Some(&vec![chord]));
        assert_eq!(restored.gestures.get("touch.tap.2").map(String::as_str), Some("command.Undo"));
        assert_eq!(restored.gestures.get("touch.tap.3").map(String::as_str), Some("command.Redo"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_changes_merges_map_entries_and_resolves_shortcut_conflicts() {
        let (dir, store) = temp_store("merge-maps");
        let base = Settings::default();
        let k = KeyChord::new("k", Modifiers { command: false, shift: true, alt: true });
        let l = KeyChord::new("l", Modifiers { command: false, shift: true, alt: true });

        let mut a = base.clone();
        a.shortcuts.insert("command.Brush".into(), vec![k.clone()]);
        store.write_changes(&base, &a).unwrap();

        let mut b = base.clone();
        b.shortcuts.insert("command.Eraser".into(), vec![l.clone()]);
        store.write_changes(&base, &b).unwrap();

        let restored = Settings::restore(&store.read().unwrap());
        assert_eq!(restored.shortcuts.get("command.Brush"), Some(&vec![k.clone()]));
        assert_eq!(restored.shortcuts.get("command.Eraser"), Some(&vec![l]));

        let mut c = base.clone();
        c.shortcuts.insert("command.Eraser".into(), vec![k.clone()]);
        store.write_changes(&base, &c).unwrap();

        let resolved = Settings::restore(&store.read().unwrap());
        assert_eq!(resolved.shortcuts.get("command.Eraser"), Some(&vec![k]));
        assert_eq!(resolved.shortcuts.get("command.Brush"), Some(&vec![]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_changes_merges_quick_menus_by_id() {
        let m1 = json!({"id": 1, "tabs": ["a"]});
        let m1_edited = json!({"id": 1, "tabs": ["a", "z"]});
        let m2 = json!({"id": 2, "tabs": ["b"]});
        let m2_edited = json!({"id": 2, "tabs": ["b", "c"]});
        let m2_later = json!({"id": 2, "tabs": ["b", "d"]});
        let m3 = json!({"id": 3, "tabs": ["e"]});

        let base = json!({"quick_menus": [m1, m2]}).as_object().unwrap().clone();
        let disk_after_a_deletes_1 = json!({"quick_menus": [m2]}).as_object().unwrap().clone();
        let next_b_edits_2 = json!({"quick_menus": [m1, m2_edited]}).as_object().unwrap().clone();
        assert_eq!(merge_root(disk_after_a_deletes_1.clone(), &base, &next_b_edits_2)["quick_menus"], json!([m2_edited]));

        let next_b_edits_deleted_1 = json!({"quick_menus": [m1_edited, m2]}).as_object().unwrap().clone();
        assert_eq!(merge_root(disk_after_a_deletes_1, &base, &next_b_edits_deleted_1)["quick_menus"], json!([m1_edited, m2]));

        let disk_after_a_edits_2 = json!({"quick_menus": [m1, m2_edited]}).as_object().unwrap().clone();
        let next_b_edits_2_later = json!({"quick_menus": [m1, m2_later]}).as_object().unwrap().clone();
        assert_eq!(merge_root(disk_after_a_edits_2, &base, &next_b_edits_2_later)["quick_menus"], json!([m1, m2_later]));

        let disk_after_a_adds_3 = json!({"quick_menus": [m1, m2, m3]}).as_object().unwrap().clone();
        let next_b_reorders = json!({"quick_menus": [m2, m1]}).as_object().unwrap().clone();
        assert_eq!(merge_root(disk_after_a_adds_3, &base, &next_b_reorders)["quick_menus"], json!([m2, m1, m3]));
    }

    #[test]
    fn write_changes_refuses_files_over_max_bytes_and_keeps_the_existing_file() {
        let (dir, store) = temp_store("max-bytes");
        let base = Settings::default();
        let mut near_limit = serde_json::to_value(&base).unwrap();
        let padding = "x".repeat(Settings::MAX_FILE_BYTES - 4_096);
        near_limit["pad"] = json!(padding);
        let original = serde_json::to_string_pretty(&near_limit).unwrap();
        assert!(original.len() <= Settings::MAX_FILE_BYTES);
        std::fs::write(&store.path, &original).unwrap();

        let mut next = base.clone();
        next.gallery_added_folders.push(
            layer_ui::SavedAddedFolder::new(
                layer_ui::gallery::FolderId("big-folder".into()),
                "Big".into(),
                None,
                "t".repeat(16_384),
            )
            .unwrap(),
        );
        let err = store.write_changes(&base, &next).unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(std::fs::read_to_string(&store.path).unwrap(), original);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_changes_serializes_concurrent_writers() {
        let (dir, store) = temp_store("concurrent");
        let base = Settings::default();
        store.write_changes(&base, &base).unwrap();

        let store_a = store.clone();
        let base_a = base.clone();
        let thread_a = std::thread::spawn(move || {
            let mut next = base_a.clone();
            next.pan_speed = 2.0;
            for _ in 0..16 {
                store_a.write_changes(&base_a, &next).unwrap();
            }
        });
        let store_b = store.clone();
        let base_b = base.clone();
        let thread_b = std::thread::spawn(move || {
            let mut next = base_b.clone();
            next.theme = Some(Theme::Dark);
            for _ in 0..16 {
                store_b.write_changes(&base_b, &next).unwrap();
            }
        });
        thread_a.join().unwrap();
        thread_b.join().unwrap();

        let restored = Settings::restore(&store.read().unwrap());
        assert_eq!(restored.pan_speed, 2.0);
        assert_eq!(restored.theme, Some(Theme::Dark));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn starter_quick_menu_deleted_in_window_a_stays_deleted_when_window_b_adds_another() {
        let (dir, store) = temp_store("starter-delete-add");
        let base = Settings::default();
        assert!(base.quick_menus.is_none());

        let mut window_a = base.clone();
        window_a.quick_menus = Some(Vec::new());
        store.write_changes(&base, &window_a).unwrap();

        let japanese = layer_ui::Localizer::shared(layer_ui::UiLanguage::Japanese);
        let mut window_b = base.clone();
        window_b.quick_menus = Some(vec![
            layer_ui::starter_quick_menu(&japanese),
            layer_ui::QuickMenu {
                id: 2,
                tabs: vec![layer_ui::QuickMenuTab {
                    content: layer_ui::QuickMenuTabContent::Panel { panel: layer_ui::Panel::Color },
                    size: None,
                }],
                openers: Some(Vec::new()),
            },
        ]);
        store.write_changes(&base, &window_b).unwrap();

        let restored = Settings::restore(&store.read().unwrap());
        let menus = restored.quick_menus.expect("explicit menu list");
        assert_eq!(menus.len(), 1);
        assert_eq!(menus[0].id, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_window_key_clash_between_quick_menu_and_shortcut_resolves_deterministically() {
        let english = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let chord = KeyChord::new("k", Modifiers { command: false, shift: true, alt: true });

        let run_order = |quick_menu_first: bool| -> (Settings, Option<String>) {
            let (dir, store) = temp_store(if quick_menu_first { "key-clash-qm-first" } else { "key-clash-sc-first" });
            let base = Settings::default();
            store.write_changes(&base, &base).unwrap();

            let mut win_qm = base.clone();
            let mut starter = layer_ui::starter_quick_menu(&english);
            starter.openers = Some(vec![layer_ui::QuickMenuOpener::Key { chord: chord.clone() }]);
            win_qm.quick_menus = Some(vec![starter]);

            let mut win_sc = base.clone();
            win_sc.shortcuts.insert("command.Brush".into(), vec![chord.clone()]);

            if quick_menu_first {
                store.write_changes(&base, &win_qm).unwrap();
                store.write_changes(&base, &win_sc).unwrap();
            } else {
                store.write_changes(&base, &win_sc).unwrap();
                store.write_changes(&base, &win_qm).unwrap();
            }
            let saved = store.read().unwrap();
            let restored = Settings::restore(&saved);
            assert!(restored.validate_localized(&english).is_ok());
            assert!(restored.shortcuts.get("command.Brush").is_some_and(|keys| keys.contains(&chord)));
            assert_eq!(restored.quick_menu_for_key(&chord, layer_ui::Platform::Gtk, &english), Some(layer_ui::STARTER_QUICK_MENU_ID));
            let winner = restored
                .shortcut_definitions(layer_ui::Platform::Gtk, &english)
                .into_iter()
                .find(|(d, _)| d.id == layer_ui::quick_menu_action_id(layer_ui::STARTER_QUICK_MENU_ID))
                .map(|(d, _)| d.id);
            let _ = std::fs::remove_dir_all(&dir);
            (restored, winner)
        };

        let (a_first, w_a) = run_order(true);
        let (b_first, w_b) = run_order(false);
        assert_eq!(w_a, w_b);
        assert_eq!(a_first.shortcuts, b_first.shortcuts);
        assert_eq!(a_first.quick_menus, b_first.quick_menus);
        let match_a = a_first.shortcut_match(&chord, layer_ui::Platform::Gtk, Some(layer_ui::ToolCategory::Drawing)).unwrap();
        let match_b = b_first.shortcut_match(&chord, layer_ui::Platform::Gtk, Some(layer_ui::ToolCategory::Drawing)).unwrap();
        assert_eq!(match_a.id, match_b.id);
        assert_eq!(match_a.id, layer_ui::quick_menu_action_id(layer_ui::STARTER_QUICK_MENU_ID));
    }

    #[test]
    fn two_window_gesture_and_pen_button_clash_with_quick_menu_keeps_whole_maps() {
        let english = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let (dir, store) = temp_store("gesture-pen-clash");
        let base = Settings::default();
        store.write_changes(&base, &base).unwrap();

        let mut win_qm = base.clone();
        let mut starter = layer_ui::starter_quick_menu(&english);
        starter.openers = Some(vec![
            layer_ui::QuickMenuOpener::Gesture { trigger: "touch.tap.2".into() },
            layer_ui::QuickMenuOpener::Gesture { trigger: "pen.button.primary".into() },
        ]);
        win_qm.quick_menus = Some(vec![starter]);

        let mut win_other = base.clone();
        win_other.gestures.insert("touch.tap.2".into(), "command.Redo".into());
        win_other.gestures.insert("touch.tap.3".into(), "command.Undo".into());
        let mut pen_primary = std::collections::BTreeMap::new();
        pen_primary.insert(layer_ui::ToolCategory::Drawing, "command.Eyedropper".into());
        let mut pen_secondary = std::collections::BTreeMap::new();
        pen_secondary.insert(layer_ui::ToolCategory::Drawing, "command.Eraser".into());
        win_other.pen_buttons.insert("pen.button.primary".into(), pen_primary.clone());
        win_other.pen_buttons.insert("pen.button.secondary".into(), pen_secondary.clone());

        store.write_changes(&base, &win_qm).unwrap();
        store.write_changes(&base, &win_other).unwrap();

        let restored = Settings::restore(&store.read().unwrap());
        assert!(restored.validate_localized(&english).is_ok());
        assert_eq!(restored.gestures.get("touch.tap.2").map(String::as_str), Some("command.Redo"));
        assert_eq!(restored.gestures.get("touch.tap.3").map(String::as_str), Some("command.Undo"));
        assert_eq!(restored.pen_buttons.get("pen.button.primary"), Some(&pen_primary));
        assert_eq!(restored.pen_buttons.get("pen.button.secondary"), Some(&pen_secondary));
        assert_eq!(
            restored.quick_menu_for_gesture("touch.tap.2", layer_ui::Platform::Gtk, &english),
            Some(layer_ui::STARTER_QUICK_MENU_ID),
            "quick menu wins on tap clash while keeping gestures map"
        );
        assert_eq!(
            restored.quick_menu_for_gesture("pen.button.primary", layer_ui::Platform::Gtk, &english),
            Some(layer_ui::STARTER_QUICK_MENU_ID),
            "quick menu wins on pen button clash while keeping pen_buttons map"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
