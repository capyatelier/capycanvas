use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

pub(crate) fn restore_fields<T: DeserializeOwned + Serialize>(
    value: Value,
    defaults: impl FnOnce() -> T,
    validate: impl Fn(&T) -> bool,
) -> T {
    let valid = |value: &Value| serde_json::from_value::<T>(value.clone()).ok().filter(&validate);
    if let Some(restored) = valid(&value) { return restored; }
    let defaults = defaults();
    let mut kept = serde_json::to_value(&defaults).unwrap();
    if let Value::Object(fields) = value {
        for (key, value) in fields {
            let mut candidate = kept.clone();
            candidate[key] = value;
            if valid(&candidate).is_some() { kept = candidate; }
        }
    }
    valid(&kept).unwrap_or(defaults)
}

pub mod lenient {
    use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
    use serde_json::Value;
    use std::collections::BTreeMap;

    pub fn items<T: DeserializeOwned>(value: Value) -> Vec<T> {
        match value {
            Value::Array(items) => items.into_iter().filter_map(|item| serde_json::from_value(item).ok()).collect(),
            _ => Vec::new(),
        }
    }
    pub fn vec<'de, D: Deserializer<'de>, T: DeserializeOwned>(deserializer: D) -> Result<Vec<T>, D::Error> {
        Ok(items(Value::deserialize(deserializer)?))
    }
    pub fn set<'de, D: Deserializer<'de>, T: DeserializeOwned + Ord>(deserializer: D) -> Result<std::collections::BTreeSet<T>, D::Error> {
        Ok(items(Value::deserialize(deserializer)?).into_iter().collect())
    }
    pub fn optional_vec<'de, D: Deserializer<'de>, T: DeserializeOwned>(deserializer: D) -> Result<Option<Vec<T>>, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Ok(value.is_array().then(|| items(value)))
    }
    pub fn map_of_vecs<'de, D: Deserializer<'de>, K: DeserializeOwned + Ord, V: DeserializeOwned>(
        deserializer: D,
    ) -> Result<BTreeMap<K, Vec<V>>, D::Error> {
        Ok(match Value::deserialize(deserializer)? {
            Value::Object(entries) => entries.into_iter()
                .filter_map(|(k, v)| {
                    let key = serde_json::from_value::<BTreeMap<K, ()>>(Value::Object([(k, Value::Null)].into_iter().collect())).ok()?.into_keys().next()?;
                    let Value::Array(_) = v else { return None };
                    Some((key, items(v)))
                })
                .collect(),
            _ => BTreeMap::new(),
        })
    }
    pub fn map<'de, D: Deserializer<'de>, K: DeserializeOwned + Ord, V: DeserializeOwned>(deserializer: D) -> Result<BTreeMap<K, V>, D::Error> {
        Ok(match Value::deserialize(deserializer)? {
            Value::Object(entries) => entries.into_iter()
                .filter_map(|entry| serde_json::from_value::<BTreeMap<K, V>>(Value::Object([entry].into_iter().collect())).ok())
                .flatten()
                .collect(),
            _ => BTreeMap::new(),
        })
    }
    pub fn nested_map<'de, D: Deserializer<'de>, K1: DeserializeOwned + Ord, K2: DeserializeOwned + Ord, V: DeserializeOwned>(
        deserializer: D,
    ) -> Result<BTreeMap<K1, BTreeMap<K2, V>>, D::Error> {
        Ok(match Value::deserialize(deserializer)? {
            Value::Object(entries) => entries.into_iter()
                .filter_map(|(k, v)| {
                    let key = serde_json::from_value::<BTreeMap<K1, ()>>(Value::Object([(k, Value::Null)].into_iter().collect())).ok()?.into_keys().next()?;
                    let Value::Object(inner) = v else { return None };
                    let inner: BTreeMap<K2, V> = inner.into_iter()
                        .filter_map(|entry| serde_json::from_value::<BTreeMap<K2, V>>(Value::Object([entry].into_iter().collect())).ok())
                        .flatten()
                        .collect();
                    (!inner.is_empty()).then_some((key, inner))
                })
                .collect(),
            _ => BTreeMap::new(),
        })
    }
    pub fn or_default<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(deserializer: D) -> Result<T, D::Error> {
        Ok(serde_json::from_value(Value::deserialize(deserializer)?).unwrap_or_default())
    }
    pub const fn default_true() -> bool {
        true
    }
    pub const fn is_true(value: &bool) -> bool {
        *value
    }
    pub fn or_true<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
        Ok(serde_json::from_value(Value::deserialize(deserializer)?).unwrap_or(true))
    }
    pub fn u32_map_ser<S: serde::Serializer, V: Serialize>(
        map: &BTreeMap<u32, V>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut out = serializer.serialize_map(Some(map.len()))?;
        for (key, value) in map {
            out.serialize_entry(&key.to_string(), value)?;
        }
        out.end()
    }
    pub fn fields<'de, D: Deserializer<'de>, T: DeserializeOwned + Serialize + Default>(deserializer: D) -> Result<T, D::Error> {
        Ok(super::restore_fields(Value::deserialize(deserializer)?, T::default, |_| true))
    }
}

#[cfg(test)]
mod tests {
    use crate::{EditingState, Localizer, UiLanguage, WorkspaceWorkingState};
    #[test]
    fn editing_restore_accepts_missing_unknown_and_unreadable_options() {
        let english = Localizer::shared(UiLanguage::English);
        let original = EditingState::default();
        let mut value = serde_json::to_value(&original).unwrap();
        value["future_option"] = true.into();
        value.as_object_mut().unwrap().remove("preset");
        assert_eq!(EditingState::restore(&value.to_string(),&english),original);
        value["color_library"]["palettes"] = "unreadable".into();
        assert_eq!(EditingState::restore(&value.to_string(),&english),original);
        assert_eq!(EditingState::restore("invalid JSON",&english),original);
    }
    #[test]
    fn an_unreadable_entry_drops_only_itself() {
        use serde_json::json;
        let english = Localizer::shared(UiLanguage::English);
        let released = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15");
        let unreadable = |value: &mut serde_json::Value, arrays: &[&str], maps: &[&str], entry: serde_json::Value| {
            for pointer in arrays { value.pointer_mut(pointer).unwrap().as_array_mut().unwrap().push("future".into()); }
            for pointer in maps { value.pointer_mut(pointer).unwrap().as_object_mut().unwrap().insert("future".into(), entry.clone()); }
        };
        let editing = EditingState::restore(&std::fs::read_to_string(released.join("editing-complete.json")).unwrap(), &english);
        let mut value = serde_json::to_value(&editing).unwrap();
        unreadable(&mut value, &["/color_library/palettes", "/color_library/palettes/0/swatches", "/color_library/history"],
            &["/tools/tools", "/tools/groups", "/tools/overrides", "/tool_slots/choices", "/region_values"], json!({"future": true}));
        assert_eq!(EditingState::restore(&value.to_string(), &english), editing);
        let settings = crate::Settings::restore(&std::fs::read_to_string(released.join("settings-complete.json")).unwrap());
        let mut value = serde_json::to_value(&settings).unwrap();
        unreadable(&mut value, &["/hold_keys", "/new_document/setups", "/new_document/recent", "/new_document/paper_colors"],
            &["/tilt_calibrations", "/shortcuts", "/gestures", "/pen_buttons", "/slider_bookmarks"], json!(17));
        assert_eq!(crate::Settings::restore(&value.to_string()), settings);
        let mut state = EditingState::default();
        let palettes = state.color_library.palettes.clone();
        assert!(palettes.len() > 2 && !palettes[1].swatches.is_empty());
        state.color_library.active = palettes[1].id;
        state.color_library.selected = Some(palettes[1].swatches[0].id);
        let mut value = serde_json::to_value(&state).unwrap();
        value["color_library"]["palettes"][1]["id"] = "future".into();
        let library = EditingState::restore(&value.to_string(), &english).color_library;
        assert_eq!(library.palettes, [&palettes[..1], &palettes[2..]].concat());
        assert_eq!(library.active_palette(), &palettes[0]);
        let toolbar = |commands: &[&str]| {
            let tiles: Vec<_> = commands.iter().map(|command| json!({"id": command.len(), "control": {"kind": "command", "command": command}})).collect();
            serde_json::from_value::<crate::PanelContent>(json!({"kind": "toolbar", "tiles": tiles})).unwrap()
        };
        assert_eq!(toolbar(&["undo", "adjust_letters", "new_text"]), toolbar(&["undo", "new_text"]));
    }
    #[test]
    fn saved_documents_tolerate_missing_and_unknown_fields() {
        use serde_json::{Value,json};
        fn check(original:Value,restore:impl Fn(Value)->Value) {
            let mut unknown=original.clone();unknown["future_option"]=json!({"value":17});
            assert_eq!(restore(unknown),original);
            for removed in original.as_object().unwrap().keys() {
                let mut missing=original.clone();missing.as_object_mut().unwrap().remove(removed);
                let restored=restore(missing);
                for (field,value) in original.as_object().unwrap() {
                    if field!=removed {assert_eq!(&restored[field],value,"missing {removed}, retained {field}");}
                }
            }
        }
        let english=Localizer::shared(UiLanguage::English);
        let directory=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../layer-workspace/tests/compat/1.0.15");
        let settings=crate::Settings::restore(&std::fs::read_to_string(directory.join("settings.json")).unwrap());
        check(serde_json::to_value(settings).unwrap(),|value|serde_json::to_value(crate::Settings::restore(&value.to_string())).unwrap());
        let editing=EditingState::restore(&std::fs::read_to_string(directory.join("editing.json")).unwrap(),&english);
        let original=serde_json::to_value(editing).unwrap();let mut nested=original.clone();
        for pointer in ["/tools","/tool_slots","/colors","/mask_colors","/color_library","/selection","/gradient"] {
            nested.pointer_mut(pointer).unwrap().as_object_mut().unwrap().insert("future_option".into(),true.into());
        }
        for palette in nested["color_library"]["palettes"].as_array_mut().unwrap() {
            palette["future_option"]=true.into();
            for swatch in palette["swatches"].as_array_mut().unwrap() {swatch["future_option"]=true.into();swatch["color"]["future_option"]=true.into();}
        }
        assert_eq!(serde_json::to_value(EditingState::restore(&nested.to_string(),&english)).unwrap(),original);
        check(original,|value|serde_json::to_value(EditingState::restore(&value.to_string(),&english)).unwrap());
        check(json!({"version":1,"zen_mode":true}),|value|serde_json::to_value(WorkspaceWorkingState::restore(value)).unwrap());
    }
    #[test]
    fn editing_restore_keeps_valid_fields_and_converts_only_the_released_version() {
        let mut state = EditingState::default();
        state.colors.set_rgba([0.2,0.4,0.6,1.]).unwrap();
        let mut saved = serde_json::to_value(&state).unwrap();
        saved["preset"] = "unreadable".into();
        saved["unknown_option"] = true.into();
        let english = Localizer::shared(UiLanguage::English);
        let restored = EditingState::restore(&saved.to_string(), &english);
        assert_eq!(restored,state);
        saved.as_object_mut().unwrap().remove("region_smooth_edges");
        for version in [1,2,999] {
            saved["version"] = version.into();
            saved["region_sources"] = serde_json::json!(["reference","visible"]);
            saved["region_values"]["smoothing"] = 0.into();
            let restored = EditingState::restore(&saved.to_string(), &english);
            assert_eq!(restored.colors,state.colors);
            assert_eq!(restored.version,4);
            if version == 1 {
                assert_eq!(restored.region_sources,[crate::RegionSource::Reference,crate::RegionSource::Visible,crate::RegionSource::Auto]);
                assert!(!restored.region_smooth_edges);
            } else {
                assert_eq!(restored.region_sources,EditingState::default().region_sources);
                assert!(restored.region_smooth_edges);
            }
        }
        saved["version"] = 1.into();
        saved["region_smooth_edges"] = true.into();
        let restored = EditingState::restore(&saved.to_string(), &english);
        assert!(restored.region_smooth_edges);
        assert_eq!(restored.region_values["smoothing"],0.);
    }
    #[test]
    fn released_fill_choice_wins_over_lasso_fill_without_dropping_toolbar_tiles() {
        use crate::{CommandId, ToolSlotId, ToolVariant, ToolbarControl};
        let english = Localizer::shared(UiLanguage::English);
        let fill = ToolVariant::Command { command: CommandId::Fill };
        let lasso = ToolVariant::Command { command: CommandId::LassoFill };
        let mut saved = serde_json::to_value(EditingState::default()).unwrap();
        saved["version"] = 1.into();
        saved["tool_slots"]["choices"] = serde_json::json!({"fill":fill,"lasso_fill":lasso});
        assert_eq!(EditingState::restore(&saved.to_string(), &english).tool_slots.choices[&ToolSlotId::Fill], fill);
        saved["tool_slots"]["choices"].as_object_mut().unwrap().remove("fill");
        assert_eq!(EditingState::restore(&saved.to_string(), &english).tool_slots.choices[&ToolSlotId::Fill], lasso);
        let tiles: Vec<ToolbarControl> = serde_json::from_value(serde_json::json!([
            {"kind":"tool_slot","slot":"fill"}, {"kind":"tool_slot","slot":"lasso_fill"}
        ])).unwrap();
        assert_eq!(tiles, vec![ToolbarControl::ToolSlot { slot: ToolSlotId::Fill }; 2]);
    }
    #[test]
    fn legacy_region_values_convert_without_losing_saved_fields() {
        let english = Localizer::shared(UiLanguage::English);
        let mut state = EditingState::default();
        state.colors.set_rgba([0.2,0.4,0.6,1.]).unwrap();
        state.region_values.insert("tolerance".into(),0.37);
        state.region_values.insert("gap_closing".into(),0.);
        state.region_values.insert("expansion".into(),-2.);
        let mut saved = serde_json::to_value(&state).unwrap();
        saved["version"] = 3.into();
        saved.as_object_mut().unwrap().remove("region_close_gaps");
        saved.as_object_mut().unwrap().remove("region_edges");
        let converted = EditingState::restore(&saved.to_string(), &english);
        state.region_close_gaps = true;
        state.region_edges = layer_core::RegionEdges::GrowShrink(-2);
        assert_eq!(converted,state);
        assert_eq!(EditingState::restore(&serde_json::to_string(&converted).unwrap(),&english),converted);
        saved["region_close_gaps"] = true.into();
        saved["region_edges"] = serde_json::to_value(layer_core::RegionEdges::Exact).unwrap();
        let explicit = EditingState::restore(&saved.to_string(),&english);
        assert!(explicit.region_close_gaps);
        assert_eq!(explicit.region_edges,layer_core::RegionEdges::Exact);
        saved["region_values"].as_object_mut().unwrap().remove("gap_closing");
        saved["region_values"].as_object_mut().unwrap().remove("expansion");
        saved.as_object_mut().unwrap().remove("region_close_gaps");
        saved.as_object_mut().unwrap().remove("region_edges");
        let defaults = EditingState::restore(&saved.to_string(),&english);
        assert!(defaults.region_close_gaps);
        assert_eq!(defaults.region_edges,layer_core::RegionEdges::LineMiddle);
    }
    #[test]
    fn released_region_options_convert_without_rewriting_inputs() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../layer-workspace/tests/compat");
        let english = Localizer::shared(UiLanguage::English);
        for name in ["editing.json", "editing-options.json"] {
            let saved = std::fs::read_to_string(root.join("1.0.15").join(name)).unwrap();
            let restored = EditingState::restore(&saved,&english);
            let expected: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("expected/1.0.15").join(format!("{name}.expected.json"))).unwrap()).unwrap();
            assert_eq!(serde_json::to_value(&restored).unwrap(),expected);
            assert!(restored.region_close_gaps);
            assert_eq!(restored.region_edges,layer_core::RegionEdges::GrowShrink(2));
        }
    }
    #[test]
    fn released_default_region_values_adopt_auto_and_line_middle() {
        let english = Localizer::shared(UiLanguage::English);
        let released = include_str!("../../layer-workspace/tests/compat/1.0.15/editing.json");
        let mut saved: serde_json::Value = serde_json::from_str(released).unwrap();
        saved["region_values"]["gap_closing"] = 0.into();
        saved["region_values"]["expansion"] = 0.into();
        let mut expected = EditingState::restore(released, &english);
        expected.region_values.insert("gap_closing".into(), 0.);
        expected.region_values.insert("expansion".into(), 0.);
        expected.region_close_gaps = true;
        expected.region_edges = layer_core::RegionEdges::LineMiddle;
        let restored = EditingState::restore(&saved.to_string(), &english);
        assert_eq!(restored, expected);
        assert_eq!(EditingState::restore(&serde_json::to_string(&restored).unwrap(), &english), expected);
    }
    #[test]
    fn unreadable_palettes_use_localized_defaults_without_losing_other_fields() {
        let japanese = Localizer::shared(UiLanguage::Japanese);
        let mut state = EditingState::new_localized(&japanese);
        assert_ne!(state.color_library, EditingState::default().color_library);
        state.colors.set_rgba([0.2,0.4,0.6,1.]).unwrap();
        let mut saved = serde_json::to_value(&state).unwrap();
        saved["color_library"]["palettes"] = "unreadable".into();
        assert_eq!(EditingState::restore(&saved.to_string(), &japanese), state);
    }
    #[test]
    fn working_restore_defaults_only_invalid_fields() {
        assert_eq!(WorkspaceWorkingState::restore(serde_json::json!({"version":"future","zen_mode":true,"option":1})),WorkspaceWorkingState {version:1,zen_mode:true});
        assert_eq!(WorkspaceWorkingState::restore(serde_json::json!({"version":999,"zen_mode":{}})),WorkspaceWorkingState::default());
    }
}
