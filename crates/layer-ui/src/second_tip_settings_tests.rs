fn second_tip_preset(test: impl Fn(u32, &layer_core::BrushSnapshot) -> bool) -> u32 {
    layer_core::DefaultBrushPreset::ALL.into_iter().map(|preset| preset as u32)
        .find(|&id| test(id, &crate::tools::defaults(crate::tools::preset(id).unwrap())))
        .expect("a built-in brush of this kind")
}

fn dry_stamp() -> u32 {
    second_tip_preset(|id, brush| brush.is_stamp() && !brush.wet_mix.is_active() && crate::tool_settings::paints_color_for(id, brush))
}

fn leaf_tip() -> crate::SavedBrushTip {
    crate::SavedBrushTip::Image { asset: layer_core::LEAF_TIP_ASSET.into() }
}

fn english() -> std::sync::Arc<crate::localization::Localizer> {
    crate::localization::Localizer::shared(crate::localization::UiLanguage::English)
}

#[test]
fn second_tip_settings_survive_a_saved_round_trip() {
    let (l, id) = (english(), dry_stamp());
    let mut tools = crate::tools::ToolMemory::default();
    tools.second_tips.insert(id, leaf_tip());
    let values = [
        ("second_mode", f32::from(layer_core::SecondTipMode::LinearHeight as u8)), ("second_follow", 1.), ("second_size", 0.5),
        ("second_spacing", 0.4), ("second_count", 3.), ("second_scatter_across", 2.), ("second_scatter_along", 1.),
        ("second_angle", 0.5), ("second_roundness", 0.5), ("second_rotation_jitter", 0.25), ("second_strength", 0.75),
    ];
    for (setting, value) in values { tools.set_override(id, setting, value, &l).unwrap(); }
    let editing = crate::EditingState { tools, ..Default::default() };
    let restored = crate::EditingState::restore(&serde_json::to_string(&editing).unwrap(), &l);
    assert_eq!(restored.tools.overrides, editing.tools.overrides);
    assert_eq!(restored.tools.second_tips, editing.tools.second_tips);
    let second = restored.tools.brush(id).unwrap().second_tip.unwrap();
    assert_eq!(second.tip, leaf_tip().to_brush_tip());
    assert_eq!(second.mode, layer_core::SecondTipMode::LinearHeight);
    assert_eq!(
        (second.follow, second.size, second.spacing, second.count, second.scatter_across, second.scatter_along, second.angle, second.roundness, second.rotation_jitter, second.strength),
        (1., 0.5, 0.4, 3, 2., 1., 0.5, 0.5, 0.25, 0.75),
    );
    for (setting, value) in values {
        assert_eq!(crate::tool_settings::value(&restored.tools.brush(id).unwrap(), setting), Some(value), "{setting}");
    }
}

#[test]
fn unreadable_second_tip_values_fall_back_one_field_at_a_time() {
    let (l, id) = (english(), dry_stamp());
    let other = second_tip_preset(|other, brush| other != id && brush.is_stamp());
    let own = crate::tools::OWN_BRUSH_FIRST;
    let saved = serde_json::json!({"tools": {
        "overrides": {id.to_string(): {"second_mode": 9, "second_size": 99, "second_count": 2.5, "second_spacing": 0.5}},
        "second_tips": {id.to_string(): {"kind": "image", "asset": 5}, other.to_string(): {"kind": "image", "asset": layer_core::LEAF_TIP_ASSET}},
        "brushes": {own.to_string(): {"base": id, "name": "Mine", "second_tip": {"kind": "images", "assets": []}, "settings": {"second_strength": 0.5, "second_angle": 7}}},
    }});
    let restored = crate::EditingState::restore(&saved.to_string(), &l);
    assert_eq!(restored.tools.overrides[&id], std::collections::BTreeMap::from([("second_spacing".to_string(), 0.5)]));
    assert_eq!(restored.tools.second_tips, std::collections::BTreeMap::from([(other, leaf_tip())]));
    let mine = &restored.tools.brushes[&own];
    assert_eq!((mine.second_tip.as_ref(), &mine.settings), (None, &std::collections::BTreeMap::from([("second_strength".to_string(), 0.5)])));
    assert_eq!(restored.tools.brush(own).unwrap().second_tip.unwrap().strength, 0.5);
}

#[test]
fn a_brush_saved_with_a_retired_second_tip_mode_opens_with_its_second_tip_off() {
    let (l, id) = (english(), dry_stamp());
    let own = crate::tools::OWN_BRUSH_FIRST;
    for mode in [3., 4., 6.] {
        let settings = serde_json::json!({"second_mode": mode, "second_size": 0.5});
        let saved = serde_json::json!({"tools": {
            "overrides": {id.to_string(): settings},
            "second_tips": {id.to_string(): leaf_tip()},
            "brushes": {own.to_string(): {"base": id, "name": "Mine", "second_tip": leaf_tip(), "settings": settings}},
        }});
        let restored = crate::EditingState::restore(&saved.to_string(), &l);
        for brush in [id, own] {
            let brush = restored.tools.brush(brush).unwrap();
            assert!(brush.active_second_tip().is_none(), "{mode}");
            assert_eq!(brush.second_tip.map(|second| (second.mode, second.size, second.tip)), Some((layer_core::SecondTipMode::Off, 0.5, leaf_tip().to_brush_tip())), "{mode}");
        }
        let file = serde_json::json!({"format": "capy.brushes", "version": 2, "kind": "pack", "brushes": [{
            "uid": layer_core::authored::PortableId::random(), "base": format!("builtin:{:?}", crate::tools::preset(id).unwrap()), "name": "Mine", "settings": settings}]});
        crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&file).unwrap()).unwrap();
    }
}

#[test]
fn a_second_tip_mode_that_needs_an_image_borrows_the_tip_image() {
    let (l, id) = (english(), dry_stamp());
    let mut tools = crate::tools::ToolMemory::default();
    wet(id, &mut tools);
    let second = |tools: &crate::tools::ToolMemory| tools.brush(id).unwrap().second_tip.map(|second| (second.mode, second.tip));
    let color = layer_core::SecondTipMode::Color;
    let borrowed = tools.brush(id).unwrap().tip.assets().first().cloned().unwrap_or_else(|| layer_core::ROUGH_BLOB_TIP_ASSET.into());
    tools.set_override(id, "second_mode", f32::from(color as u8), &l).unwrap();
    assert_eq!(tools.overrides[&id]["second_mode"], 5.);
    assert_eq!(second(&tools), Some((color, layer_core::BrushTip::Mask(borrowed.clone()))));
    tools.second_tips.insert(id, leaf_tip());
    assert_eq!(second(&tools), Some((color, leaf_tip().to_brush_tip())));
    tools.second_tips.insert(id, crate::SavedBrushTip::Round);
    assert_eq!(second(&tools), Some((color, layer_core::BrushTip::Mask(borrowed))));
    assert!(tools.second_tips.get(&id) == Some(&crate::SavedBrushTip::Round) && tools.validate().is_ok());
}

#[test]
fn turning_the_second_tip_off_keeps_its_image_and_values() {
    let (l, id) = (english(), dry_stamp());
    let mut tools = crate::tools::ToolMemory::default();
    tools.second_tips.insert(id, leaf_tip());
    tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8), &l).unwrap();
    tools.set_override(id, "second_size", 0.5, &l).unwrap();
    assert!(tools.brush(id).unwrap().active_second_tip().is_some());
    tools.set_override(id, "second_mode", 0., &l).unwrap();
    let brush = tools.brush(id).unwrap();
    assert!(brush.active_second_tip().is_none());
    let second = brush.second_tip.unwrap();
    assert_eq!((second.tip, second.size), (leaf_tip().to_brush_tip(), 0.5));
    assert_eq!(tools.second_tips[&id], leaf_tip());
}

#[test]
fn only_stamps_read_second_tip_settings() {
    let (l, stamp) = (english(), dry_stamp());
    let other = second_tip_preset(|_, brush| !brush.is_stamp());
    let ids = ["second_mode", "second_follow", "second_strength", "second_size", "second_spacing", "second_scatter_across",
        "second_scatter_along", "second_angle", "second_count", "second_roundness", "second_rotation_jitter"];
    let mut tools = crate::tools::ToolMemory::default();
    for setting in ids {
        assert!(crate::tool_settings::is_second_tip_setting(setting));
        assert!(crate::tool_settings::supports(&tools.brush(stamp).unwrap(), setting), "{setting}");
        assert!(!crate::tool_settings::supports(&tools.brush(other).unwrap(), setting), "{setting}");
        assert!(tools.set_override(other, setting, 1., &l).is_err(), "{setting}");
    }
    assert!(!crate::tool_settings::is_second_tip_setting("secondary_color"));
}

#[test]
fn second_tip_changes_follow_reset_defaults_copies_type_changes_and_undo() {
    let (l, id) = (english(), dry_stamp());
    let mut tools = crate::tools::ToolMemory::default();
    let own = tools.duplicate(id, &l).unwrap();
    let before = tools.values(own);
    tools.second_tips.insert(own, leaf_tip());
    tools.set_override(own, "second_mode", 1., &l).unwrap();
    assert!(tools.has_changes(own));
    let after = tools.values(own);
    assert_eq!(after.overrides.second_tip, Some(leaf_tip()));
    let delta = crate::brush_library::BrushValuesDelta::diff(&before, &after);
    assert!(delta.can_apply(&tools, own, false));
    delta.apply(&mut tools, own, false);
    assert_eq!(tools.values(own), before);
    delta.apply(&mut tools, own, true);
    assert_eq!(tools.values(own).overrides, after.overrides);
    tools.update_default(own).unwrap();
    assert!(tools.second_tips.is_empty());
    assert_eq!(tools.brushes[&own].second_tip, Some(leaf_tip()));
    let copy = tools.duplicate(own, &l).unwrap();
    assert_eq!(tools.brushes[&copy].second_tip, Some(leaf_tip()));
    assert_eq!(tools.brush(copy).unwrap().second_tip, tools.brush(own).unwrap().second_tip);
    tools.second_tips.insert(own, crate::SavedBrushTip::Round);
    assert!(tools.clear_changes(own));
    assert!(tools.second_tips.is_empty());
    tools.second_tips.insert(id, leaf_tip());
    tools.set_brush_type(id, crate::BrushType::DryMedia).unwrap();
    assert!(!tools.second_tips.contains_key(&id), "a brush that no longer stamps drops its second tip image");
    assert!(tools.delete(own).is_some());
    tools.second_tips.insert(copy, leaf_tip());
    tools.delete(copy).unwrap();
    assert!(tools.second_tips.is_empty());
}

#[test]
fn brush_files_hold_a_second_tip_only_in_version_two() {
    let (l, id) = (english(), dry_stamp());
    let mut tools = crate::tools::ToolMemory::default();
    tools.set_override(id, "spacing", 0.3, &l).unwrap();
    let plain = tools.capture_brush_pack(&crate::brush_pack::BrushExportTarget::Brush { id }, &l).unwrap();
    assert_eq!(plain.version, crate::brush_pack::BRUSH_ARCHIVE_VERSION);
    tools.second_tips.insert(id, crate::SavedBrushTip::Round);
    let image_only = tools.capture_brush_pack(&crate::brush_pack::BrushExportTarget::Brush { id }, &l).unwrap();
    assert_eq!(image_only.version, crate::brush_pack::BRUSH_ARCHIVE_SECOND_TIP_VERSION, "a second image needs version 2 even when off");
    let custom = layer_core::tip_masks::tip_asset_id(&"ab".repeat(32));
    tools.second_tips.insert(id, crate::SavedBrushTip::Image { asset: custom.clone() });
    tools.set_override(id, "second_mode", 1., &l).unwrap();
    let pack = tools.capture_brush_pack(&crate::brush_pack::BrushExportTarget::Brush { id }, &l).unwrap();
    assert_eq!(pack.version, crate::brush_pack::BRUSH_ARCHIVE_SECOND_TIP_VERSION);
    assert_eq!(pack.brushes[0].second_tip, Some(crate::SavedBrushTip::Image { asset: custom }));
    assert!(pack.required_assets().contains(&(crate::paper_library::BrushAssetKind::Tip, "ab".repeat(32))));
    assert!(tools.collect_referenced_brush_assets().contains(&(crate::paper_library::BrushAssetKind::Tip, "ab".repeat(32))));

    let brush = |extra: serde_json::Value| {
        let mut brush = serde_json::json!({"uid": layer_core::authored::PortableId::random(), "base": format!("builtin:{:?}", crate::tools::preset(id).unwrap()), "name": "Two tips"});
        for (key, value) in extra.as_object().unwrap() { brush[key] = value.clone(); }
        brush
    };
    let file = |version: u32, extra: serde_json::Value| serde_json::to_vec(&serde_json::json!({"format": "capy.brushes", "version": version, "kind": "pack", "brushes": [brush(extra)]})).unwrap();
    let second = serde_json::json!({"second_tip": {"kind": "image", "asset": layer_core::LEAF_TIP_ASSET}, "settings": {"second_mode": 1}});
    for extra in [serde_json::json!({"second_tip": null}), serde_json::json!({"second_tip": {"kind": "round"}}), serde_json::json!({"settings": {"second_mode": 0}}), second.clone()] {
        assert!(crate::brush_pack::parse_manifest_strict(&file(1, extra.clone())).is_err(), "version 1 rejects {extra}");
        assert!(crate::brush_pack::parse_manifest_strict(&file(2, extra.clone())).is_ok(), "version 2 reads {extra}");
    }
    assert!(crate::brush_pack::parse_manifest_strict(&file(1, serde_json::json!({}))).is_ok());
    assert!(matches!(crate::brush_pack::parse_manifest_strict(&file(crate::brush_pack::BRUSH_ARCHIVE_EXTENDED_VERSION + 1, serde_json::json!({}))), Err(crate::brush_pack::ManifestError::UnsupportedVersion)));
    let read = crate::brush_pack::parse_manifest_strict(&file(2, second)).unwrap();
    assert_eq!(read.brushes[0].second_tip, Some(leaf_tip()));
}

#[test]
fn a_library_backup_restores_second_tips_and_their_overrides() {
    let (l, id) = (english(), dry_stamp());
    let mut tools = crate::tools::ToolMemory::default();
    let own = tools.duplicate(id, &l).unwrap();
    tools.ensure_brush_uid(own);
    tools.brushes.get_mut(&own).unwrap().second_tip = Some(leaf_tip());
    tools.second_tips.insert(id, crate::SavedBrushTip::Round);
    tools.second_tips.insert(own, crate::SavedBrushTip::Image { asset: layer_core::SPLATTER_TIP_ASSET.into() });
    let backup = tools.capture_brush_pack(&crate::brush_pack::BrushExportTarget::LibraryBackup, &l).unwrap();
    assert_eq!(backup.version, crate::brush_pack::BRUSH_ARCHIVE_SECOND_TIP_VERSION);
    let read = crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&backup).unwrap()).unwrap();
    let mut restored = crate::tools::ToolMemory::default();
    crate::brush_pack::apply_restore_backup(&mut restored, &read, crate::brush_pack::RestoreBackupMode::Replace, &l).unwrap();
    let own_restored = restored.brushes.iter().find(|(_, brush)| brush.uid == tools.brushes[&own].uid).map(|(&id, _)| id).unwrap();
    assert_eq!(restored.brushes[&own_restored].second_tip, Some(leaf_tip()));
    assert_eq!(restored.second_tips.get(&id), Some(&crate::SavedBrushTip::Round));
    assert_eq!(restored.second_tips.get(&own_restored), tools.second_tips.get(&own));
}

fn open_second_tip_editor(test: impl Fn(u32, &layer_core::BrushSnapshot) -> bool, saved: impl FnOnce(u32, &mut crate::tools::ToolMemory)) -> UiSession<Recorder> {
    let id = second_tip_preset(test);
    let mut s = session(Platform::Gtk);
    s.try_mutate_session(|m| { saved(id, m.tools); Ok(()) }).unwrap();
    s.dispatch(UiAction::SelectBrush { id }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
    s
}

fn second_mode_entries(s: &UiSession<Recorder>) -> Option<Vec<(String, bool, bool, bool)>> {
    let ToolOption::Choice { items, .. } = &s.state.brush_settings.as_ref()?.choice("second_mode")?.option else { return None };
    Some(items.iter().map(|item| (item.label.to_string(), item.selected, item.enabled, item.disabled_reason.is_none())).collect())
}

fn second_mode_items(s: &UiSession<Recorder>) -> Option<Vec<(String, bool)>> {
    let entries = second_mode_entries(s)?;
    assert_eq!(entries.len(), 4, "every mode stays listed");
    Some(entries.into_iter().filter(|(_, _, _, usable)| *usable).map(|(label, selected, _, _)| (label, selected)).collect())
}

fn offered_second_modes(test: impl Fn(u32, &layer_core::BrushSnapshot) -> bool, saved: impl FnOnce(u32, &mut crate::tools::ToolMemory)) -> Option<Vec<String>> {
    second_mode_items(&open_second_tip_editor(test, saved)).map(|items| items.into_iter().map(|(label, _)| label).collect())
}

fn dry_paint(id: u32, brush: &layer_core::BrushSnapshot) -> bool {
    brush.is_stamp() && !brush.wet_mix.is_active() && crate::tool_settings::paints_color_for(id, brush)
}

fn wet(id: u32, tools: &mut crate::tools::ToolMemory) {
    tools.set_override(id, "dilution", 0.5, &english()).unwrap();
}

fn set_second(s: &mut UiSession<Recorder>, id: &str, value: f32) {
    s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
}

#[test]
fn the_second_tip_lists_every_mode_and_offers_only_those_a_brush_can_use() {
    assert_eq!(offered_second_modes(dry_paint, |_, _| {}).unwrap(), ["Off", "Mask", "Wash"]);
    assert_eq!(offered_second_modes(dry_paint, wet).unwrap(), ["Off", "Two colors"]);
    assert_eq!(offered_second_modes(|id, brush| brush.is_stamp() && !crate::tool_settings::paints_color_for(id, brush), |_, _| {}).unwrap(), ["Off", "Mask", "Wash"]);
    assert_eq!(offered_second_modes(|_, brush| !brush.is_stamp(), |_, _| {}), None);
}

#[test]
fn turning_the_second_tip_off_keeps_its_changes_counted_and_their_commands() {
    let mut s = open_second_tip_editor(dry_paint, |_, _| {});
    set_second(&mut s, "second_mode", f32::from(layer_core::SecondTipMode::LinearHeight as u8));
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::SelectTipImage { target: crate::TipTarget::Second, asset: layer_core::LEAF_TIP_ASSET.into() } }).unwrap();
    set_second(&mut s, "second_size", 0.5);
    set_second(&mut s, "second_count", 3.);
    set_second(&mut s, "second_mode", 0.);
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!(view.changes, 3, "the image, size and count stay changed while Off dims them");
    assert!(view.sections.iter().any(|group| group.section == crate::BrushSettingsSection::SecondTip && group.changed));
    let enabled = |label: &str| view.menu.sections.iter().flatten().any(|item| item.label == label && item.enabled);
    assert!(enabled("Save Changes as New Brush") && enabled("Reset All Changes"));
}

#[test]
fn turning_the_second_tip_off_in_the_editor_dims_its_controls_and_keeps_them() {
    let mut s = open_second_tip_editor(dry_paint, |_, _| {});
    let id = s.state.brush.preset;
    let view = |s: &UiSession<Recorder>| s.state.brush_settings.clone().unwrap();
    let row = |view: &crate::BrushSettingsView, id: &str| view.row(id).map(|row| (row.enabled, row.setting.value));
    let start = view(&s);
    assert!(start.choice("second_mode").is_some_and(|choice| choice.enabled), "the mode stays usable while Off");
    assert_eq!(row(&start, "second_size").map(|(enabled, _)| enabled), Some(false), "Off dims the second tip rows");
    assert!(start.second_tip_well.as_ref().is_some_and(|well| !well.enabled), "Off dims the second tip image");
    set_second(&mut s, "second_mode", f32::from(layer_core::SecondTipMode::LinearHeight as u8));
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::SelectTipImage { target: crate::TipTarget::Second, asset: layer_core::LEAF_TIP_ASSET.into() } }).unwrap();
    set_second(&mut s, "second_size", 0.5);
    set_second(&mut s, "second_count", 3.);
    let shown = view(&s);
    assert!(shown.choice("second_follow").is_some_and(|choice| choice.enabled) && row(&shown, "second_strength").is_some_and(|(enabled, _)| enabled));
    assert!(shown.second_tip_well.as_ref().is_some_and(|well| well.enabled));
    assert_eq!(s.engine.configured_brush().second_tip.as_ref().map(|second| (second.mode, second.size, second.count, second.tip.clone())),
        Some((layer_core::SecondTipMode::LinearHeight, 0.5, 3, leaf_tip().to_brush_tip())));
    set_second(&mut s, "second_mode", 0.);
    let off = view(&s);
    assert_eq!((row(&off, "second_size"), row(&off, "second_count")), (Some((false, 0.5)), Some((false, 3.))), "Off dims the rows and shows their values");
    assert!(row(&off, "second_strength").is_some_and(|(enabled, _)| !enabled) && off.choice("second_follow").is_some_and(|choice| !choice.enabled));
    let well = off.second_tip_well.unwrap();
    assert!(!well.enabled && well.tiles.iter().any(|tile| tile.selected && &*tile.id == layer_core::LEAF_TIP_ASSET));
    assert_eq!(s.tools.second_tips.get(&id), Some(&leaf_tip()), "Off keeps the image");
    assert_eq!((s.tools.overrides[&id].get("second_size"), s.tools.overrides[&id].get("second_count")), (Some(&0.5), Some(&3.)), "Off keeps the values");
    set_second(&mut s, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8));
    let back = view(&s);
    assert_eq!(row(&back, "second_size"), Some((true, 0.5)));
    assert!(back.second_tip_well.unwrap().tiles.iter().any(|tile| tile.selected && &*tile.id == layer_core::LEAF_TIP_ASSET));
}

#[test]
fn two_colors_on_a_wet_brush_borrow_the_tip_image_and_hide_placement() {
    let mut s = open_second_tip_editor(dry_paint, wet);
    let id = s.state.brush.preset;
    let primary = s.tools.tip_of(id, crate::TipTarget::Primary).unwrap().assets().first().cloned().unwrap_or_else(|| layer_core::ROUGH_BLOB_TIP_ASSET.into());
    set_second(&mut s, "second_mode", f32::from(layer_core::SecondTipMode::Color as u8));
    assert_eq!(s.tools.second_tips.get(&id), None, "the mode borrows the tip image without storing it");
    assert_eq!(s.engine.configured_brush().active_second_tip().map(|second| (second.mode, second.tip.clone())),
        Some((layer_core::SecondTipMode::Color, layer_core::BrushTip::Mask(primary.as_str().into()))));
    let view = s.state.brush_settings.clone().unwrap();
    assert!(view.row("second_strength").is_some());
    assert!(["second_size", "second_spacing", "second_scatter_across", "second_scatter_along", "second_angle", "second_count", "second_roundness", "second_rotation_jitter"]
        .iter().all(|id| view.row(id).is_none()) && view.choice("second_follow").is_none());
    let well = view.second_tip_well.expect("Two colors shows the second tip image");
    assert!(well.shape_options.iter().all(|option| option.shape != crate::BrushTipShape::Round), "a mode that needs an image offers no round tip");
}

#[test]
fn a_dry_brush_saved_with_two_colors_shows_off_and_keeps_the_saved_mode() {
    let color = f32::from(layer_core::SecondTipMode::Color as u8);
    let s = open_second_tip_editor(dry_paint, |id, tools| {
        tools.second_tips.insert(id, leaf_tip());
        tools.set_override(id, "second_mode", color, &english()).unwrap();
    });
    let id = s.state.brush.preset;
    assert_eq!(second_mode_items(&s).unwrap().into_iter().find(|(_, selected)| *selected).map(|(label, _)| label).as_deref(), Some("Off"));
    assert!(s.state.brush_settings.as_ref().unwrap().second_tip_well.as_ref().is_some_and(|well| !well.enabled));
    assert_eq!(s.tools.overrides[&id]["second_mode"], color);
}

#[test]
fn the_second_tip_image_well_edits_and_resets_only_the_second_tip() {
    let mut s = open_second_tip_editor(dry_paint, |_, _| {});
    let id = s.state.brush.preset;
    let primary = s.tools.tip_of(id, crate::TipTarget::Primary).unwrap();
    set_second(&mut s, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8));
    let act = |s: &mut UiSession<Recorder>, action| { s.dispatch(UiAction::BrushSettings { action }).unwrap(); };
    act(&mut s, crate::BrushSettingsAction::SetTipShape { target: crate::TipTarget::Second, shape: crate::BrushTipShape::Images });
    act(&mut s, crate::BrushSettingsAction::ToggleTipImage { target: crate::TipTarget::Second, asset: layer_core::LEAF_TIP_ASSET.into() });
    act(&mut s, crate::BrushSettingsAction::SetTipOrder { target: crate::TipTarget::Second, order: layer_core::BrushTipOrder::Random });
    assert_eq!(s.tools.second_tips.get(&id), Some(&crate::SavedBrushTip::Images {
        assets: vec![layer_core::ROUGH_BLOB_TIP_ASSET.into(), layer_core::LEAF_TIP_ASSET.into()], order: layer_core::BrushTipOrder::Random }));
    assert_eq!(s.tools.tip_of(id, crate::TipTarget::Primary).unwrap(), primary);
    let well = s.state.brush_settings.clone().unwrap().second_tip_well.unwrap();
    assert!(well.changed && well.order.as_ref().and_then(|order| order.id()) == Some("second_tip_order"));
    s.dispatch(UiAction::ResetToolSetting { id: "second_tip_order".into() }).unwrap();
    assert_eq!(s.tools.second_tips.get(&id).and_then(crate::SavedBrushTip::order), Some(layer_core::BrushTipOrder::Repeat));
    act(&mut s, crate::BrushSettingsAction::ResetSetting { id: "second_tip".into() });
    assert_eq!(s.tools.second_tips.get(&id), None);
    assert_eq!(s.tools.tip_of(id, crate::TipTarget::Primary).unwrap(), primary);
    assert_eq!(s.tools.overrides[&id]["second_mode"], f32::from(layer_core::SecondTipMode::Multiply as u8));
}

#[test]
fn a_mode_its_baseline_saved_without_an_image_borrows_the_tip_image_until_an_override_gives_one() {
    let (l, id) = (english(), dry_stamp());
    let own = crate::tools::OWN_BRUSH_FIRST;
    let color = f32::from(layer_core::SecondTipMode::Color as u8);
    let restore = |brush: serde_json::Value| crate::EditingState::restore(&serde_json::json!({"tools": {"brushes": {own.to_string(): brush}}}).to_string(), &l).tools;
    let mode = |tools: &crate::tools::ToolMemory| tools.brush(own).unwrap().second_tip.map(|second| second.mode);
    let mut tools = restore(serde_json::json!({"base": id, "name": "Mine", "settings": {"second_mode": color, "dilution": 0.5}}));
    let brush = tools.brush(own).unwrap();
    assert_eq!(brush.second_tip.map(|second| (second.mode, second.tip)), Some((layer_core::SecondTipMode::Color, crate::tool_settings::borrowed_second_tip(layer_core::SecondTipMode::Color, &layer_core::BrushTip::AnalyticEllipse, &brush.tip).unwrap())));
    tools.second_tips.insert(own, leaf_tip());
    assert_eq!(tools.brush(own).unwrap().second_tip.map(|second| (second.mode, second.tip)), Some((layer_core::SecondTipMode::Color, leaf_tip().to_brush_tip())));
    let mut tools = restore(serde_json::json!({"base": id, "name": "Mine", "settings": {"dilution": 0.5}, "second_tip": {"kind": "round"}}));
    tools.second_tips.insert(own, leaf_tip());
    tools.set_override(own, "second_mode", color, &l).unwrap();
    assert_eq!(tools.overrides.get(&own).and_then(|values| values.get("second_mode")), Some(&color), "the edit compares against the authored default");
    assert_eq!(mode(&tools), Some(layer_core::SecondTipMode::Color));
}

#[test]
fn a_backup_checks_an_override_against_its_brushs_own_type() {
    let l = english();
    let pencil = second_tip_preset(|_, brush| !brush.is_stamp() && crate::BrushType::of(brush).is_some());
    let mut tools = crate::tools::ToolMemory::default();
    let own = tools.duplicate(pencil, &l).unwrap();
    tools.ensure_brush_uid(own);
    tools.brushes.get_mut(&own).unwrap().brush_type = Some(crate::BrushType::Stamp);
    tools.set_override(own, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8), &l).unwrap();
    let backup = tools.capture_brush_pack(&crate::brush_pack::BrushExportTarget::LibraryBackup, &l).unwrap();
    assert!(backup.overrides.iter().any(|ov| ov.settings.contains_key("second_mode") && ov.brush_type.is_none()));
    crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&backup).unwrap()).expect("the override is valid on the brush it belongs to");
}

#[test]
fn a_saved_image_list_keeps_its_readable_members_in_order() {
    let (l, id) = (english(), dry_stamp());
    let custom = layer_core::tip_masks::tip_asset_id(&"ab".repeat(32));
    let saved = serde_json::json!({"tools": {
        "second_tips": {id.to_string(): {"kind": "images", "assets": [layer_core::LEAF_TIP_ASSET, 42, "unknown", custom], "order": "sideways"}},
        "tips": {id.to_string(): {"kind": "images", "assets": [7], "order": "random"}},
    }});
    let tools = crate::EditingState::restore(&saved.to_string(), &l).tools;
    assert_eq!(tools.second_tips.get(&id), Some(&crate::SavedBrushTip::Images {
        assets: vec![layer_core::LEAF_TIP_ASSET.into(), custom.clone()], order: layer_core::BrushTipOrder::Repeat }));
    assert_eq!(tools.tips.get(&id), None, "a list with no readable image is dropped");
    let file = serde_json::json!({"format": "capy.brushes", "version": 2, "kind": "pack", "brushes": [{
        "uid": layer_core::authored::PortableId::random(), "base": format!("builtin:{:?}", crate::tools::preset(id).unwrap()), "name": "Two tips",
        "second_tip": {"kind": "images", "assets": [layer_core::LEAF_TIP_ASSET, 42]}}]});
    assert!(crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&file).unwrap()).is_err(), "brush files stay strict");
}

#[test]
fn brush_files_check_every_second_tip_key_whatever_the_brush_type() {
    let id = dry_stamp();
    let file = |version: u32, extra: serde_json::Value| {
        let mut brush = serde_json::json!({"uid": layer_core::authored::PortableId::random(), "base": format!("builtin:{:?}", crate::tools::preset(id).unwrap()), "name": "Two tips"});
        for (key, value) in extra.as_object().unwrap() { brush[key] = value.clone(); }
        crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&serde_json::json!({"format": "capy.brushes", "version": version, "kind": "pack", "brushes": [brush]})).unwrap())
    };
    assert!(file(1, serde_json::json!({"brush_type": "stamp", "settings": {"second_future": 1}})).is_err(), "version 1 rejects the whole second_ namespace");
    assert!(file(2, serde_json::json!({"brush_type": "dry_media", "settings": {"second_count": 2.5}})).is_err());
    assert!(file(2, serde_json::json!({"settings": {"second_future": 1}})).is_err());
    assert!(file(2, serde_json::json!({"settings": {"second_count": 1.00000001}})).is_err(), "counts are checked before narrowing");
    assert!(file(2, serde_json::json!({"settings": {"second_mode": 1.0000001}})).is_err(), "choices are checked before narrowing");
    assert!(file(2, serde_json::json!({"second_tip": {"kind": "image", "asset": layer_core::LEAF_TIP_ASSET, "invert": true}})).is_err());
    assert!(file(2, serde_json::json!({"brush_type": "dry_media", "settings": {"second_count": 3}, "second_tip": {"kind": "image", "asset": layer_core::LEAF_TIP_ASSET}})).is_ok());
}

#[test]
fn workspace_repair_drops_unreadable_second_tip_values_and_keeps_dormant_ones() {
    let (l, id) = (english(), dry_stamp());
    let own = crate::tools::OWN_BRUSH_FIRST;
    let saved = serde_json::json!({"tools": {
        "overrides": {id.to_string(): {"second_count": 2.5, "second_size": 0.5}},
        "brush_types": {id.to_string(): "dry_media"},
        "brushes": {own.to_string(): {"base": id, "name": "Mine", "brush_type": "dry_media",
            "settings": {"second_count": 2.5, "second_future": 1, "second_size": 0.5, "second_mode": 1}}},
    }});
    let restored = crate::EditingState::restore(&saved.to_string(), &l);
    assert_eq!(restored.tools.brushes[&own].settings, std::collections::BTreeMap::from([("second_mode".to_string(), 1.), ("second_size".to_string(), 0.5)]));
    assert_eq!(restored.tools.overrides[&id], std::collections::BTreeMap::from([("second_size".to_string(), 0.5)]));
    for (setting, value) in [("second_count", 2.5), ("second_future", 1.)] {
        let mut tools = restored.tools.clone();
        tools.brushes.get_mut(&own).unwrap().settings.insert(setting.into(), value);
        assert!(tools.validate().is_err(), "{setting}");
        let mut tools = restored.tools.clone();
        tools.overrides.get_mut(&id).unwrap().insert(setting.into(), value);
        assert!(tools.validate().is_err(), "{setting} override");
    }
}

fn stamp_eraser(id: u32, brush: &layer_core::BrushSnapshot) -> bool {
    brush.is_stamp() && crate::tools::tool(id) == crate::Tool::Eraser
}

#[test]
fn a_mode_the_tool_cannot_paint_loads_nothing_and_keeps_its_saved_value() {
    let (l, id) = (english(), second_tip_preset(stamp_eraser));
    let mut tools = crate::tools::ToolMemory::default();
    tools.second_tips.insert(id, leaf_tip());
    tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Color as u8), &l).unwrap();
    tools.set_override(id, "second_strength", 1., &l).unwrap();
    let brush = tools.brush(id).unwrap();
    assert_eq!(brush.second_tip.as_ref().map(|second| second.mode), Some(layer_core::SecondTipMode::Off));
    assert!(crate::tool_settings::painted_second_tip_assets(&brush).is_empty(), "nothing to load, pin or wait for");
    assert_eq!(tools.overrides[&id]["second_mode"], f32::from(layer_core::SecondTipMode::Color as u8));
    assert_eq!(offered_second_modes(stamp_eraser, wet).unwrap(), ["Off"], "Two colors needs a painting tool");
    assert_eq!(offered_second_modes(stamp_eraser, |_, _| {}).unwrap(), ["Off", "Mask", "Wash"]);
}

#[test]
fn a_layer_mask_offers_only_off_and_shows_the_saved_mode_as_off() {
    let mut s = open_second_tip_editor(dry_paint, |id, tools| {
        tools.second_tips.insert(id, leaf_tip());
        tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8), &english()).unwrap();
    });
    assert_eq!(second_mode_items(&s).unwrap(), [("Off".into(), false), ("Mask".into(), true), ("Wash".into(), false)]);
    layer(&mut s, crate::LayerAction::AddMask { id: 1, replace: false });
    layer(&mut s, crate::LayerAction::Select { id: 1, mask: true });
    assert_eq!(second_mode_items(&s).unwrap(), [("Off".to_string(), true)]);
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.second_tip_well.is_none());
    assert!(!view.shown.iter().flat_map(|group| &group.rows).any(|row| crate::tool_settings::is_second_tip_setting(row.setting.id)));
    assert!(!view.shown.iter().flat_map(|group| &group.choices).any(|choice| choice.id() == Some("second_follow")));
    layer(&mut s, crate::LayerAction::Select { id: 1, mask: false });
    assert_eq!(second_mode_items(&s).unwrap()[1], ("Mask".to_string(), true), "the saved mode returns on the layer");
}

fn missing_second_image(s: &mut UiSession<Recorder>) -> (u32, String) {
    let id = second_tip_preset(dry_paint);
    let custom = "cd".repeat(32);
    s.try_mutate_session(|m| {
        m.tools.second_tips.insert(id, crate::SavedBrushTip::Image { asset: layer_core::tip_masks::tip_asset_id(&custom) });
        m.tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8), m.localization)
    }).unwrap();
    (id, custom)
}

fn tip_request(s: &UiSession<Recorder>, tip: &str) -> Option<u32> {
    s.state.requests.iter().find_map(|request| matches!(
        &request.kind,
        HostRequestKind::Paper { request: crate::paper_library::PaperRequest::LoadTip { id } } if id == tip
    ).then_some(request.id))
}

#[test]
fn a_mask_stroke_paints_while_an_unused_second_image_loads_or_fails() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let (id, custom) = missing_second_image(&mut s);
    s.dispatch(UiAction::SelectBrush { id }).unwrap();
    assert!(!s.paint_ready(), "the paint layer needs the second image");
    let request = tip_request(&s, &custom).unwrap();
    layer(&mut s, crate::LayerAction::AddMask { id: 1, replace: false });
    layer(&mut s, crate::LayerAction::Select { id: 1, mask: true });
    assert!(s.paint_ready(), "a layer mask paints without the second tip");
    for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] {
        s.pen(event(&s, sequence, phase, 0.5));
    }
    s.dispatch(UiAction::CompleteRequest { id: request, error: Some("missing".into()) }).unwrap();
    for frame in 2..40 {
        s.frame(frame * 10_000_000, frame * 10_000_000).unwrap();
    }
    assert!(!s.holding_input() && s.discarded_contacts.is_empty());
    assert_eq!(s.engine.metrics().committed_strokes, 1);
    assert!(s.paint_ready() && s.state.notice.is_none(), "a late failure for an unused image changes nothing");
    layer(&mut s, crate::LayerAction::Select { id: 1, mask: false });
    s.pen(event(&s, 10, PenPhase::Down, 0.5));
    assert!(!s.holding_input() && s.discarded_contacts.contains(&1), "the paint layer needs the image that failed");
}

#[test]
fn a_masked_effect_paints_its_mask_without_waiting_for_a_second_image() {
    for mask in [false, true] {
        let mut s = session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        insert_effect(&mut s, "curves");
        let effect = s.engine.document().working.occurrence.unwrap();
        layer(&mut s, crate::LayerAction::AddMask { id: occurrence_token(effect), replace: false });
        layer(&mut s, crate::LayerAction::Select { id: occurrence_token(effect), mask });
        let (id, custom) = missing_second_image(&mut s);
        s.dispatch(UiAction::SelectBrush { id }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
        assert!(s.paint_ready(), "mask={mask}");
        assert_eq!(second_mode_items(&s).unwrap(), [("Off".to_string(), true)], "mask={mask}");
        let request = tip_request(&s, &custom).unwrap();
        s.dispatch(UiAction::CompleteRequest { id: request, error: Some("missing".into()) }).unwrap();
        second_tip_stroke(&mut s, 1, layer_engine::ToolKind::Pen);
        frames(&mut s, 2);
        assert_eq!(s.engine.metrics().committed_strokes, 1, "mask={mask}");
        assert!(!s.engine.document().scene().mask(effect).unwrap().1.raster.is_empty(), "mask={mask}");
    }
}

fn second_tip_stroke(s: &mut UiSession<Recorder>, first: u64, tool: layer_engine::ToolKind) {
    for (sequence, phase) in [(first, PenPhase::Down), (first + 1, PenPhase::Move), (first + 2, PenPhase::Up)] {
        s.pen(layer_engine::PenEvent { tool, ..event(s, sequence, phase, 0.5) });
    }
}

fn frames(s: &mut UiSession<Recorder>, from: u64) {
    for frame in from..from + 20 {
        s.frame(frame * 10_000_000, frame * 10_000_000).unwrap();
    }
}

fn painted_second_tip(s: &UiSession<Recorder>) -> Option<layer_core::SecondTipMode> {
    s.engine.backend().last_style.as_ref().unwrap().second_tip.as_ref().map(|second| second.mode)
}

#[test]
fn the_eraser_end_paints_while_an_image_only_the_pen_tip_uses_loads_or_fails() {
    use layer_engine::ToolKind::{Eraser, Pen};
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let id = second_tip_preset(dry_paint);
    let color = "ab".repeat(32);
    s.try_mutate_session(|m| {
        m.tools.second_tips.insert(id, crate::SavedBrushTip::Image { asset: layer_core::tip_masks::tip_asset_id(&color) });
        wet(id, m.tools);
        m.tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Color as u8), m.localization)
    }).unwrap();
    s.dispatch(UiAction::SelectBrush { id }).unwrap();
    let request = tip_request(&s, &color).unwrap();
    second_tip_stroke(&mut s, 1, Eraser);
    frames(&mut s, 2);
    assert_eq!(s.engine.metrics().committed_strokes, 1, "the eraser end paints while the color image loads");
    s.pen(event(&s, 10, PenPhase::Down, 0.5));
    assert!(s.holding_input(), "the pen tip waits for the color image");
    s.pen(event(&s, 11, PenPhase::Up, 0.5));
    s.dispatch(UiAction::CompleteRequest { id: request, error: Some("missing".into()) }).unwrap();
    frames(&mut s, 30);
    assert!(!s.holding_input() && s.engine.metrics().committed_strokes == 1, "the waiting pen tip is let go");
    second_tip_stroke(&mut s, 20, Eraser);
    frames(&mut s, 60);
    assert_eq!(s.engine.metrics().committed_strokes, 2, "the eraser end paints after the color image fails");
    s.discarded_contacts.clear();
    second_tip_stroke(&mut s, 30, Pen);
    frames(&mut s, 90);
    assert_eq!(s.engine.metrics().committed_strokes, 2, "the pen tip still needs the color image");
    let (_, custom) = missing_second_image(&mut s);
    s.try_mutate_session(|m| m.tools.set_override(id, "dilution", 0., m.localization)).unwrap();
    s.dispatch(UiAction::SelectBrush { id }).unwrap();
    assert!(tip_request(&s, &custom).is_some());
    s.pen(layer_engine::PenEvent { tool: Eraser, ..event(&s, 40, PenPhase::Down, 0.5) });
    assert!(s.holding_input(), "an eraser with Mask waits for its image");
}

fn color_pixels() -> (String, std::sync::Arc<[u8]>) {
    let pixels: std::sync::Arc<[u8]> = vec![190u8; 16 * 16].into();
    (layer_core::tip_masks::tip_identity(16, 16, &pixels), pixels)
}

fn missing_color() -> (UiSession<Recorder>, u32) {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let id = second_tip_preset(dry_paint);
    let (color, _) = color_pixels();
    s.try_mutate_session(|m| {
        m.tools.second_tips.insert(id, crate::SavedBrushTip::Image { asset: layer_core::tip_masks::tip_asset_id(&color) });
        wet(id, m.tools);
        m.tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Color as u8), m.localization)
    }).unwrap();
    s.dispatch(UiAction::SelectBrush { id }).unwrap();
    let request = tip_request(&s, &color).unwrap();
    (s, request)
}

fn last_stroke_erased(s: &UiSession<Recorder>) -> bool {
    s.engine.backend().last_style.as_ref().unwrap().mode == layer_render::DabMode::Erase
}

#[test]
fn a_press_cancelled_while_its_brush_images_load_stays_cancelled_behind_a_held_eraser() {
    let transparent = UiAction::Color { action: crate::ColorAction::ToggleTransparent };
    for (start_transparent, queued_toggle) in [(false, false), (false, true), (true, true)] {
        let (mut s, _) = missing_color();
        if start_transparent { s.dispatch(transparent.clone()).unwrap(); }
        s.engine.backend_mut().painting_unready = true;
        second_tip_stroke(&mut s, 1, layer_engine::ToolKind::Eraser);
        if queued_toggle { s.dispatch(transparent.clone()).unwrap(); }
        for (sequence, phase, x) in [(10, PenPhase::Down, 0.5), (11, PenPhase::Move, 0.6), (12, PenPhase::Cancel, 0.6)] {
            s.pen(event(&s, sequence, phase, x));
        }
        let (color, pixels) = color_pixels();
        s.tip_loaded(&color, 16, 16, pixels).unwrap();
        s.engine.backend_mut().painting_unready = false;
        frames(&mut s, 2);
        assert!(!s.holding_input());
        assert!(s.engine.metrics().committed_strokes == 1 && last_stroke_erased(&s),
            "only the eraser commits (transparent at start {start_transparent}, toggle queued {queued_toggle})");
    }

    let (mut s, _) = missing_color();
    let eraser = |s: &UiSession<Recorder>, sequence, phase| layer_engine::PenEvent { tool: layer_engine::ToolKind::Eraser, ..event(s, sequence, phase, 0.5) };
    s.pen(eraser(&s, 1, PenPhase::Down));
    s.pen(eraser(&s, 2, PenPhase::Move));
    s.frame(20_000_000, 20_000_000).unwrap();
    assert!(s.engine.has_active_stroke());
    s.pen(eraser(&s, 3, PenPhase::Up));
    for (sequence, phase, x) in [(4, PenPhase::Down, 0.5), (5, PenPhase::Move, 0.6), (6, PenPhase::Cancel, 0.6)] {
        s.pen(event(&s, sequence, phase, x));
    }
    frames(&mut s, 7);
    let (color, pixels) = color_pixels();
    s.tip_loaded(&color, 16, 16, pixels).unwrap();
    frames(&mut s, 27);
    assert!(s.engine.metrics().committed_strokes == 1 && last_stroke_erased(&s), "a pen cancelled while the eraser before it finishes stays cancelled");
}

#[test]
fn a_failed_or_late_image_lets_go_of_the_waiting_pen_and_keeps_the_eraser_behind_it() {
    let transparent = UiAction::Color { action: crate::ColorAction::ToggleTransparent };
    let (mut s, request) = missing_color();
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.pen(event(&s, 2, PenPhase::Up, 0.5));
    s.dispatch(transparent.clone()).unwrap();
    second_tip_stroke(&mut s, 3, layer_engine::ToolKind::Pen);
    s.dispatch(UiAction::CompleteRequest { id: request, error: Some("missing".into()) }).unwrap();
    frames(&mut s, 2);
    assert!(!s.holding_input() && s.state.colors.transparent());
    assert!(s.engine.metrics().committed_strokes == 1 && last_stroke_erased(&s), "the transparent stroke behind the failed pen erases");

    let (mut s, _) = missing_color();
    s.engine.backend_mut().painting_unready = true;
    second_tip_stroke(&mut s, 1, layer_engine::ToolKind::Eraser);
    s.dispatch(transparent).unwrap();
    second_tip_stroke(&mut s, 10, layer_engine::ToolKind::Pen);
    for frame in 2..99 {
        s.frame(frame * 10_000_000, frame * 10_000_000).unwrap();
    }
    s.engine.backend_mut().painting_unready = false;
    frames(&mut s, 101);
    assert!(!s.holding_input());
    assert!(s.engine.metrics().committed_strokes == 2 && last_stroke_erased(&s), "neither stroke needs the color image");

    for timeout in [false, true] {
        let (mut s, request) = missing_color();
        s.pen(event(&s, 1, PenPhase::Down, 0.5));
        s.pen(event(&s, 2, PenPhase::Up, 0.5));
        second_tip_stroke(&mut s, 3, layer_engine::ToolKind::Eraser);
        assert!(s.holding_input() && s.engine.metrics().committed_strokes == 0, "timeout={timeout}");
        if timeout {
            frames(&mut s, 101);
        } else {
            s.dispatch(UiAction::CompleteRequest { id: request, error: Some("missing".into()) }).unwrap();
            frames(&mut s, 2);
        }
        assert!(!s.holding_input(), "timeout={timeout}");
        assert_eq!(s.engine.metrics().committed_strokes, 1, "timeout={timeout}: only the eraser paints");
    }
}

#[test]
fn a_drawing_tab_round_trip_keeps_the_second_tip_for_the_layer_it_returns_to() {
    use layer_core::SecondTipMode::Multiply;
    for start_on_mask in [true, false] {
        let mut a = open_second_tip_editor(dry_paint, |id, tools| {
            tools.second_tips.insert(id, leaf_tip());
            tools.set_override(id, "second_mode", f32::from(Multiply as u8), &english()).unwrap();
        });
        a.frame(1, 1).unwrap();
        layer(&mut a, crate::LayerAction::AddMask { id: 1, replace: false });
        layer(&mut a, crate::LayerAction::Select { id: 1, mask: start_on_mask });
        let mut b = session(Platform::Gtk);
        b.inherit_window_state(&a).unwrap();
        a.inherit_window_state(&b).unwrap();
        layer(&mut a, crate::LayerAction::Select { id: 1, mask: !start_on_mask });
        let expected = start_on_mask.then_some(Multiply);
        assert_eq!(a.engine.configured_brush().active_second_tip().map(|second| second.mode), Some(Multiply), "{start_on_mask}");
        assert_eq!(a.stamp_request().unwrap().0.style.second_tip.map(|second| second.mode), expected, "{start_on_mask}");
        second_tip_stroke(&mut a, 1, layer_engine::ToolKind::Pen);
        frames(&mut a, 2);
        assert_eq!(a.engine.metrics().committed_strokes, 1, "{start_on_mask}");
        assert_eq!(painted_second_tip(&a), expected, "{start_on_mask}");
    }
    let mut a = session(Platform::Gtk);
    let (id, custom) = missing_second_image(&mut a);
    a.dispatch(UiAction::SelectBrush { id }).unwrap();
    let mut b = session(Platform::Gtk);
    b.inherit_window_state(&a).unwrap();
    a.inherit_window_state(&b).unwrap();
    assert!(!a.paint_ready() && tip_request(&a, &custom).is_some(), "the returning drawing still waits for the image");
}

#[test]
fn a_quick_return_from_transparent_paint_paints_the_next_stroke_with_its_second_color() {
    let mut s = open_second_tip_editor(dry_paint, |id, tools| {
        tools.second_tips.insert(id, leaf_tip());
        wet(id, tools);
        tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Color as u8), &english()).unwrap();
    });
    frames(&mut s, 1);
    let transparent = UiAction::Color { action: crate::ColorAction::ToggleTransparent };
    s.dispatch(transparent.clone()).unwrap();
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.frame(300_000_000, 300_000_000).unwrap();
    assert!(s.engine.has_active_stroke());
    s.pen(event(&s, 2, PenPhase::Up, 0.5));
    s.dispatch(transparent).unwrap();
    assert!(!s.state.colors.transparent());
    for (sequence, phase) in [(3, PenPhase::Down), (4, PenPhase::Move), (5, PenPhase::Up)] {
        s.pen(event(&s, sequence, phase, 0.5));
    }
    frames(&mut s, 40);
    assert_eq!(s.engine.metrics().committed_strokes, 2);
    assert_eq!(painted_second_tip(&s), Some(layer_core::SecondTipMode::Color));
}

#[test]
fn a_saved_mask_mode_survives_a_trip_through_a_layer_mask() {
    let mut s = open_second_tip_editor(dry_paint, |id, tools| {
        tools.second_tips.insert(id, leaf_tip());
        tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8), &english()).unwrap();
    });
    let id = s.state.brush.preset;
    layer(&mut s, crate::LayerAction::AddMask { id: 1, replace: false });
    layer(&mut s, crate::LayerAction::Select { id: 1, mask: true });
    let ToolOption::Choice { items, .. } = &s.state.brush_settings.as_ref().unwrap().choice("second_mode").unwrap().option else { panic!() };
    assert_eq!(items.iter().filter(|item| item.disabled_reason.is_none()).map(|item| (item.label.as_ref(), item.selected, item.enabled)).collect::<Vec<_>>(), [("Off", true, false)], "the forced Off is read-only");
    assert!(items.iter().all(|item| !item.enabled), "a layer mask leaves every other mode listed and off");
    layer(&mut s, crate::LayerAction::Select { id: 1, mask: false });
    assert_eq!(s.tools.overrides[&id]["second_mode"], f32::from(layer_core::SecondTipMode::Multiply as u8));
    assert_eq!(s.engine.configured_brush().active_second_tip().map(|second| second.mode), Some(layer_core::SecondTipMode::Multiply));
}

#[test]
fn the_brush_preview_on_a_layer_mask_leaves_out_the_second_tip() {
    let mut s = open_second_tip_editor(dry_paint, |id, tools| {
        tools.second_tips.insert(id, leaf_tip());
        tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8), &english()).unwrap();
    });
    let second = |s: &UiSession<Recorder>| s.stamp_request().unwrap().0.style.second_tip.map(|second| second.mode);
    assert_eq!(second(&s), Some(layer_core::SecondTipMode::Multiply));
    let paint_key = s.preview_key();
    layer(&mut s, crate::LayerAction::AddMask { id: 1, replace: false });
    layer(&mut s, crate::LayerAction::Select { id: 1, mask: true });
    assert_eq!(second(&s), None);
    assert!(s.preview_key() != paint_key, "the preview is drawn again for the mask");
}

fn second_choice_changed(s: &UiSession<Recorder>, id: &str) -> bool {
    s.state.brush_settings.as_ref().unwrap().choice(id).unwrap().changed
}

#[test]
fn resetting_a_second_tip_choice_after_a_type_change_returns_to_the_type_default() {
    let mut s = open_second_tip_editor(|_, brush| !brush.is_stamp() && crate::BrushType::of(brush).is_some(), |id, tools| {
        tools.brush_types.insert(id, crate::BrushType::Stamp);
    });
    let id = s.state.brush.preset;
    set_second(&mut s, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8));
    set_second(&mut s, "second_follow", 1.);
    for setting in ["second_follow", "second_mode"] {
        assert!(second_choice_changed(&s, setting), "{setting}");
        s.dispatch(UiAction::ResetToolSetting { id: setting.into() }).unwrap();
        assert!(s.tools.overrides.get(&id).is_none_or(|values| !values.contains_key(setting)), "{setting}");
        assert!(!second_choice_changed(&s, setting), "{setting}");
    }
}

#[test]
fn an_untouched_brush_with_a_saved_mode_and_no_image_shows_no_change_and_stores_no_image() {
    let (l, id) = (english(), dry_stamp());
    let own = crate::tools::OWN_BRUSH_FIRST;
    let color = f32::from(layer_core::SecondTipMode::Color as u8);
    let restored = crate::EditingState::restore(&serde_json::json!({"tools": {"brushes": {own.to_string(): {"base": id, "name": "Mine", "settings": {"second_mode": color, "dilution": 0.5}}}}}).to_string(), &l).tools;
    let mut s = session(Platform::Gtk);
    s.try_mutate_session(|m| { *m.tools = restored; Ok(()) }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: own }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
    assert!(!second_choice_changed(&s, "second_mode"));
    s.dispatch(UiAction::ResetToolSetting { id: "second_mode".into() }).unwrap();
    assert_eq!(s.tools.second_tips.get(&own), None);
    assert_eq!(s.tools.brush(own).unwrap().second_tip.map(|second| second.mode), Some(layer_core::SecondTipMode::Color));
    assert!(!s.tools.has_changes(own));
    set_second(&mut s, "second_mode", color);
    assert!(!s.tools.second_tips.contains_key(&own) && !s.tools.has_changes(own), "choosing the mode stores no image");
}

#[test]
fn two_colors_shows_one_image_and_replaces_only_the_first_slice() {
    let (leaf, splatter) = (layer_core::LEAF_TIP_ASSET.to_string(), layer_core::SPLATTER_TIP_ASSET.to_string());
    let dry = crate::SavedBrushTip::Images { assets: vec![leaf.clone(), splatter.clone()], order: layer_core::BrushTipOrder::Random };
    let mut s = open_second_tip_editor(dry_paint, |id, tools| {
        tools.second_tips.insert(id, dry.clone());
        wet(id, tools);
        tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Color as u8), &english()).unwrap();
    });
    let id = s.state.brush.preset;
    let well = s.state.brush_settings.as_ref().unwrap().well(crate::TipTarget::Second).unwrap().clone();
    assert_eq!(well.shape_options.iter().map(|option| option.shape).collect::<Vec<_>>(), [crate::BrushTipShape::Image]);
    assert!(well.order.is_none());
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.choice("second_mode").unwrap().description.contains("second color in Color") && view.choice("secondary_color_source").is_some(), "Two colors points to the second color it paints");
    assert!(view.color("secondary_color").is_none());
    assert_eq!(well.tiles.iter().filter(|tile| tile.selected).map(|tile| tile.id.to_string()).collect::<Vec<_>>(), [leaf.as_str()]);
    let other = well.tiles.iter().find(|tile| *tile.id != *leaf && *tile.id != *splatter).unwrap();
    s.dispatch(other.action.clone()).unwrap();
    let images = |first: &str| crate::SavedBrushTip::Images { assets: vec![first.to_string(), splatter.clone()], order: layer_core::BrushTipOrder::Random };
    assert_eq!(s.tools.second_tips[&id], images(&other.id), "the dry slices and order stay for later");
    s.apply_imported_tip_to_brush(id, crate::TipTarget::Second, layer_core::SCATTERED_DOTS_TIP_ASSET.into(), true).unwrap();
    assert_eq!(s.tools.second_tips[&id], images(layer_core::SCATTERED_DOTS_TIP_ASSET), "an import replaces the first image");
}

#[test]
fn two_colors_keeps_an_untouched_image_set_when_its_fixed_image_shape_is_tapped() {
    let (l, id) = (english(), second_tip_preset(dry_paint));
    let own = crate::tools::OWN_BRUSH_FIRST;
    let images = serde_json::json!({"kind": "images", "assets": [layer_core::LEAF_TIP_ASSET, layer_core::SPLATTER_TIP_ASSET], "order": layer_core::BrushTipOrder::Random});
    let color = f32::from(layer_core::SecondTipMode::Color as u8);
    let restored = crate::EditingState::restore(&serde_json::json!({"tools": {"brushes": {own.to_string(): {
        "base": id, "name": "Mine", "settings": {"second_mode": color, "dilution": 0.5}, "second_tip": images}}}}).to_string(), &l).tools;
    let mut s = session(Platform::Gtk);
    s.try_mutate_session(|m| { *m.tools = restored; Ok(()) }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: own }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
    let well = s.state.brush_settings.as_ref().unwrap().well(crate::TipTarget::Second).unwrap().clone();
    assert!(!well.shape_changed, "the saved image set is the default");
    let [image] = well.shape_options.as_slice() else { panic!("{:?}", well.shape_options) };
    assert!(image.selected && !image.enabled, "the fixed Image shape is inert");
    s.dispatch(image.action.clone()).unwrap();
    assert!(!s.tools.has_changes(own), "tapping the fixed shape keeps both images and their order");
}

#[test]
fn an_image_import_started_for_several_images_still_adds_after_switching_to_two_colors() {
    let leaf = layer_core::LEAF_TIP_ASSET.to_string();
    let mut s = open_second_tip_editor(dry_paint, |id, tools| {
        tools.second_tips.insert(id, crate::SavedBrushTip::Images { assets: vec![leaf.clone()], order: layer_core::BrushTipOrder::Random });
        tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8), &english()).unwrap();
    });
    let id = s.state.brush.preset;
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::ImportTip { target: crate::TipTarget::Second } }).unwrap();
    let request = s.state.requests.iter().find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: crate::paper_library::PaperRequest::ImportTip }).then_some(r.id)).unwrap();
    set_second(&mut s, "dilution", 0.5);
    set_second(&mut s, "second_mode", f32::from(layer_core::SecondTipMode::Color as u8));
    let pixels = vec![200u8; 32 * 32];
    let custom = layer_core::tip_masks::tip_identity(32, 32, &pixels);
    let entry = crate::paper_library::PaperEntry { id: custom.clone(), name: "Mine".into(), bytes: 512, preview: layer_core::tip_masks::tip_preview_pixels(32, 32, &pixels).into() };
    s.tip_imported(Some(request), vec![entry], &custom, 32, 32, pixels.into()).unwrap();
    assert_eq!(s.tools.second_tips[&id], crate::SavedBrushTip::Images {
        assets: vec![leaf, layer_core::tip_masks::tip_asset_id(&custom)], order: layer_core::BrushTipOrder::Random,
    }, "the import adds the image it was started for");
}

#[test]
fn abr_export_names_a_second_tip_that_is_turned_off() {
    let (l, id) = (english(), dry_stamp());
    for strength in [None, Some(0.)] {
        let mut tools = crate::tools::ToolMemory::default();
        tools.second_tips.insert(id, leaf_tip());
        if let Some(strength) = strength {
            tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8), &l).unwrap();
            tools.set_override(id, "second_strength", strength, &l).unwrap();
        }
        let manifest = tools.capture_abr_pack(&crate::brush_pack::BrushExportTarget::Brush { id }, &l).unwrap();
        assert!(crate::brush_pack::abr_export_loss_notes(&manifest, &l).contains(&"Second tips aren't stored in .abr files.".to_string()), "{strength:?}");
    }
}

#[test]
fn a_second_tip_that_paints_nothing_loads_no_images() {
    let ids = ["ab".repeat(32), "cd".repeat(32)];
    let assets = ids.clone().map(|id| layer_core::tip_masks::tip_asset_id(&id));
    let saved = crate::SavedBrushTip::Images { assets: assets.to_vec(), order: layer_core::BrushTipOrder::Repeat };
    let requested = |s: &UiSession<Recorder>, id: &str| s.state.requests.iter().any(|r| matches!(&r.kind,
        HostRequestKind::Paper { request: crate::paper_library::PaperRequest::LoadTip { id: wanted } } if wanted == id));
    let mut s = open_second_tip_editor(dry_paint, |id, tools| {
        tools.second_tips.insert(id, saved.clone());
        tools.set_override(id, "second_strength", 0., &english()).unwrap();
    });
    assert!(!requested(&s, &ids[0]), "Off loads nothing");
    set_second(&mut s, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8));
    assert!(!requested(&s, &ids[0]), "zero strength loads nothing");
    set_second(&mut s, "second_strength", 1.);
    assert!(requested(&s, &ids[0]) && requested(&s, &ids[1]), "a painting second tip loads its images");
    let mut wet_s = open_second_tip_editor(dry_paint, |id, tools| { wet(id, tools); tools.second_tips.insert(id, saved.clone()); });
    set_second(&mut wet_s, "second_mode", f32::from(layer_core::SecondTipMode::Color as u8));
    assert!(requested(&wet_s, &ids[0]) && !requested(&wet_s, &ids[1]), "Two colors loads only the first image");
}

#[test]
fn a_wet_brush_shows_a_dry_second_tip_choice_as_off_and_keeps_it() {
    let multiply = f32::from(layer_core::SecondTipMode::Multiply as u8);
    let s = open_second_tip_editor(dry_paint, |id, tools| {
        tools.set_override(id, "second_mode", multiply, &english()).unwrap();
        wet(id, tools);
    });
    let selected = second_mode_items(&s).unwrap().into_iter().filter(|(_, selected)| *selected).map(|(label, _)| label).collect::<Vec<_>>();
    assert_eq!(selected, ["Off"]);
    assert_eq!(s.tools.overrides[&s.state.brush.preset]["second_mode"], multiply);
    assert!(s.state.brush_settings.as_ref().unwrap().row("second_size").is_none());
}

#[test]
fn abr_export_names_the_lost_second_tip_and_leaves_its_images_out() {
    let (l, id) = (english(), dry_stamp());
    let mut tools = crate::tools::ToolMemory::default();
    let custom = "ab".repeat(32);
    tools.second_tips.insert(id, crate::SavedBrushTip::Image { asset: layer_core::tip_masks::tip_asset_id(&custom) });
    tools.set_override(id, "second_mode", f32::from(layer_core::SecondTipMode::Multiply as u8), &l).unwrap();
    let manifest = tools.capture_abr_pack(&crate::brush_pack::BrushExportTarget::Brush { id }, &l).unwrap();
    assert!(crate::brush_pack::abr_export_loss_notes(&manifest, &l).contains(&"Second tips aren't stored in .abr files.".to_string()));
    let tip = (crate::paper_library::BrushAssetKind::Tip, custom);
    assert!(manifest.required_assets().contains(&tip) && !manifest.abr_assets().contains(&tip));
}

#[test]
fn picking_a_mode_that_needs_an_image_borrows_it_without_changing_the_second_tip() {
    let mut s = open_brush_settings(DefaultBrushPreset::Spotter);
    let id = DefaultBrushPreset::Spotter as u32;
    let primary = s.tools.tip_of(id, crate::TipTarget::Primary).unwrap().assets().first().cloned().unwrap();
    let changes = |s: &UiSession<Recorder>| {
        let view = s.state.brush_settings.as_ref().unwrap();
        (view.changes, view.second_tip_well.as_ref().map(|well| well.changed))
    };
    assert_eq!(changes(&s), (0, Some(false)));
    s.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(layer_core::SecondTipMode::Color as u8) }).unwrap();
    assert_eq!(s.engine.configured_brush().active_second_tip().map(|second| (second.mode, second.tip.clone())),
        Some((layer_core::SecondTipMode::Color, layer_core::BrushTip::Mask(primary.as_str().into()))));
    assert_eq!((changes(&s), s.tools.second_tips.get(&id)), ((1, Some(false)), None), "only the mode changed");
    s.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(layer_core::SecondTipMode::Off as u8) }).unwrap();
    assert_eq!((changes(&s), s.tools.second_tips.get(&id)), ((0, Some(false)), None), "Off is back to the brush as it was");
}
