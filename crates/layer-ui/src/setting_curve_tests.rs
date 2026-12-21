fn curve_key(id: &str) -> crate::BrushCurveKey {
    crate::BrushCurveKey::parse(id).unwrap()
}

fn curve_points(points: &[[f32; 2]]) -> crate::CurveChoice {
    crate::CurveChoice::Points(points.to_vec())
}

fn pressure_curve_at(brush: &layer_core::BrushSnapshot, target: layer_core::BrushTarget, pressure: f32) -> f32 {
    brush.mappings.iter()
        .find(|m| m.target == target && m.sensor == layer_core::BrushSensor::Pressure)
        .map(|m| m.curve.sample(pressure))
        .unwrap()
}

#[test]
fn each_setting_follows_its_own_pressure_curve_or_the_shared_one() {
    use layer_core::BrushTarget::{Diameter, Flow, Opacity};
    let settings = std::collections::BTreeMap::from([
        ("size".to_string(), 100.0), ("size@pressure".to_string(), 0.8), ("flow@pressure".to_string(), 1.0), ("opacity@pressure".to_string(), 0.5),
    ]);
    let curves = crate::CurveOverrides::from([
        (crate::PenInput::Pressure.into(), curve_points(&[[0., 0.], [0.4, 0.75], [1., 1.]])),
        (curve_key("flow@pressure"), curve_points(&[[0., 0.], [1., 1.]])),
        (curve_key("opacity@pressure"), curve_points(&[[0., 0.], [0.4, 0.2], [1., 1.]])),
    ]);
    let brush = crate::tools::ToolMemory::configured_for_export(
        layer_core::DefaultBrushPreset::Paintbrush as u32, &settings, &Default::default(), &curves, Default::default(), None,
    ).unwrap();
    assert!((pressure_curve_at(&brush, Diameter, 0.4) - 0.75).abs() < 1e-4);
    assert!((pressure_curve_at(&brush, Flow, 0.4) - 0.4).abs() < 1e-4);
    assert!((pressure_curve_at(&brush, Opacity, 0.4) - 0.2).abs() < 1e-4);
}

#[test]
fn a_shared_curve_edit_moves_only_settings_that_follow_it_until_one_rejoins() {
    use layer_core::BrushTarget::{Diameter, Flow};
    let l = english();
    let flow = curve_key("flow@pressure");
    let mut tools = crate::tools::ToolMemory::default();
    let id = tools.duplicate(layer_core::DefaultBrushPreset::Paintbrush as u32, &l).unwrap();
    let own = tools.brushes.get_mut(&id).unwrap();
    own.settings.extend([("size@pressure".to_string(), 0.8), ("flow@pressure".to_string(), 1.0)]);
    own.curves.insert(flow, curve_points(&[[0., 0.], [0.5, 0.1], [1., 1.]]));
    let at_half = |tools: &crate::tools::ToolMemory, target| pressure_curve_at(&tools.brush(id).unwrap(), target, 0.5);
    assert!((at_half(&tools, Flow) - 0.1).abs() < 0.02);

    tools.set_curve(id, crate::PenInput::Pressure.into(), vec![[0., 0.], [0.5, 0.9], [1., 1.]]).unwrap();
    assert!((at_half(&tools, Diameter) - 0.9).abs() < 0.02);
    assert!((at_half(&tools, Flow) - 0.1).abs() < 0.02, "a setting with its own curve ignores a shared edit");
    assert!(!tools.follows_shared_curve(id, flow));

    assert!(tools.use_shared_curve(id, flow).unwrap());
    assert_eq!(tools.curves[&id].get(&flow), Some(&crate::CurveChoice::Shared));
    assert!((at_half(&tools, Flow) - 0.9).abs() < 0.02);
    let saved = serde_json::to_value(&tools).unwrap();
    assert_eq!(saved["curves"][id.to_string()]["flow@pressure"], "shared");
    let read: crate::tools::ToolMemory = serde_json::from_value(saved).unwrap();
    assert_eq!(read.curves, tools.curves);

    assert!(tools.reset_curve(id, flow));
    assert!((at_half(&tools, Flow) - 0.1).abs() < 0.02, "reset restores the saved own curve");
    tools.set_curve(id, flow, vec![[0., 0.], [0.5, 0.9], [1., 1.]]).unwrap();
    assert!(!tools.follows_shared_curve(id, flow), "drawing the shared shape keeps an own curve");
    tools.use_shared_curve(id, flow).unwrap();
    tools.update_default(id).unwrap();
    assert!(!tools.brushes[&id].curves.contains_key(&flow));
    assert!((at_half(&tools, Flow) - 0.9).abs() < 0.02);
}

#[test]
fn saved_curves_drop_unknown_settings_and_misplaced_shared_marks_alone() {
    let raw = serde_json::json!({
        "curves": {"7": {"pressure": [[0, 0], [0.5, 0.7], [1, 1]], "flow@pressure": "shared", "wobble@pressure": [[0, 0], [1, 1]], "size@pressure": "follow"}},
    });
    let mut read: crate::tools::ToolMemory = serde_json::from_value(raw).unwrap();
    assert_eq!(read.curves[&7].keys().map(|key| key.as_str()).collect::<Vec<_>>(), ["pressure", "flow@pressure"]);
    read.curves.get_mut(&7).unwrap().insert(crate::PenInput::Tilt.into(), crate::CurveChoice::Shared);
    read.drop_unreadable();
    assert_eq!(read.curves[&7].keys().map(|key| key.as_str()).collect::<Vec<_>>(), ["pressure", "flow@pressure"]);
}

#[test]
fn brush_files_with_a_curve_for_one_setting_need_version_three() {
    let base = format!("builtin:{:?}", layer_core::DefaultBrushPreset::Paintbrush);
    let file = |version: u32, curves: serde_json::Value| serde_json::to_vec(&serde_json::json!({
        "format": "capy.brushes", "version": version, "kind": "pack",
        "brushes": [{"uid": layer_core::authored::PortableId::random(), "base": base, "name": "Own flow", "settings": {"flow@pressure": 1}, "curves": curves}],
    })).unwrap();
    let own = serde_json::json!({"pressure": [[0, 0], [0.5, 0.8], [1, 1]], "flow@pressure": [[0, 0], [1, 1]]});
    let read = crate::brush_pack::parse_manifest_strict(&file(3, own.clone())).unwrap();
    assert_eq!(read.required_version(), crate::brush_pack::BRUSH_ARCHIVE_SETTING_CURVE_VERSION);
    assert_eq!(read.brushes[0].curves.get(&curve_key("flow@pressure")), Some(&curve_points(&[[0., 0.], [1., 1.]])));
    assert!(crate::brush_pack::parse_manifest_strict(&file(2, own)).is_err());
    assert!(crate::brush_pack::parse_manifest_strict(&file(3, serde_json::json!({"flow@pressure": "shared"}))).is_err());
    assert!(crate::brush_pack::parse_manifest_strict(&file(2, serde_json::json!({"pressure": [[0, 0], [0.5, 0.8], [1, 1]]}))).is_ok());
}

#[test]
fn a_library_backup_keeps_own_curves_and_rejoined_settings() {
    let l = english();
    let flow = curve_key("flow@pressure");
    let mut tools = crate::tools::ToolMemory::default();
    let id = tools.duplicate(layer_core::DefaultBrushPreset::Paintbrush as u32, &l).unwrap();
    tools.ensure_brush_uid(id);
    let own = tools.brushes.get_mut(&id).unwrap();
    own.settings.insert("flow@pressure".into(), 1.0);
    own.curves.insert(flow, curve_points(&[[0., 0.], [0.5, 0.1], [1., 1.]]));
    tools.use_shared_curve(id, flow).unwrap();
    let backup = tools.capture_brush_pack(&crate::brush_pack::BrushExportTarget::LibraryBackup, &l).unwrap();
    assert_eq!(backup.version, crate::brush_pack::BRUSH_ARCHIVE_SETTING_CURVE_VERSION);
    let read = crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&backup).unwrap()).unwrap();
    let mut restored = crate::tools::ToolMemory::default();
    crate::brush_pack::apply_restore_backup(&mut restored, &read, crate::brush_pack::RestoreBackupMode::Replace, &l).unwrap();
    let restored_id = restored.brushes.iter().find(|(_, brush)| brush.uid == tools.brushes[&id].uid).map(|(&id, _)| id).unwrap();
    assert_eq!(restored.brushes[&restored_id].curves.get(&flow), Some(&curve_points(&[[0., 0.], [0.5, 0.1], [1., 1.]])));
    assert_eq!(restored.curves[&restored_id].get(&flow), Some(&crate::CurveChoice::Shared));
}

#[test]
fn brush_settings_switches_the_graph_between_the_shared_curve_and_a_setting_curve() {
    use crate::{BrushSettingsAction, PenInput};
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let paintbrush = DefaultBrushPreset::Paintbrush as u32;
    for setting in ["size", "flow"] {
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetPenAmount { setting: setting.into(), input: PenInput::Pressure, amount: 0.7 } }).unwrap();
    }
    let pressure = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).cloned().unwrap();
    let flow = curve_key("flow@pressure");
    let menu = pressure(&s).curve_menu.expect("a curve menu once a setting follows pressure");
    assert!(menu.choices[0].selected && menu.use_shared.is_none());
    let flow_choice = menu.choices.iter().find(|choice| choice.action == UiAction::BrushSettings { action: BrushSettingsAction::ChooseCurve { input: PenInput::Pressure, key: flow } }).unwrap();
    s.dispatch(flow_choice.action.clone()).unwrap();
    assert_eq!(pressure(&s).curve_target, CurveEditorTarget::BrushInput { key: flow });

    let own = vec![[0.0, 0.0], [0.5, 0.1], [1.0, 1.0]];
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetPenCurve { key: flow, points: own.clone() } }).unwrap();
    assert!((pressure_curve_at(s.engine.configured_brush(), layer_core::BrushTarget::Flow, 0.5) - 0.1).abs() < 0.02);
    assert!((pressure_curve_at(s.engine.configured_brush(), layer_core::BrushTarget::Diameter, 0.5) - 0.5).abs() < 0.02);
    let view = pressure(&s);
    assert!(view.curve.points == own && view.curve_changed && view.changed);
    let changes = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().changes_text.clone();
    let with_own_curve = changes(&s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ChooseCurve { input: PenInput::Pressure, key: PenInput::Pressure.into() } }).unwrap();
    assert_eq!(changes(&s), with_own_curve, "an own curve counts while the graph shows the shared one");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ChooseCurve { input: PenInput::Pressure, key: flow } }).unwrap();
    let flow_row = view.bindings.iter().find(|binding| binding.dynamic_id == "flow@pressure").unwrap();
    assert_ne!(&*flow_row.label, &*flow_row.amount.label, "a setting with its own curve says so");
    let rejoin = view.curve_menu.unwrap().use_shared.expect("rejoin offered for an own curve");

    s.dispatch(rejoin.action).unwrap();
    assert!((pressure_curve_at(s.engine.configured_brush(), layer_core::BrushTarget::Flow, 0.5) - 0.5).abs() < 0.02);
    assert_eq!(pressure(&s).curve_target, CurveEditorTarget::BrushInput { key: PenInput::Pressure.into() });
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert!((pressure_curve_at(s.engine.configured_brush(), layer_core::BrushTarget::Flow, 0.5) - 0.1).abs() < 0.02, "undo brings the own curve back");

    let size = curve_key("size@pressure");
    let size_curve = vec![[0.0, 0.0], [0.5, 0.3], [1.0, 1.0]];
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "size@pressure".into() } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetPenCurve { key: size, points: size_curve.clone() } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "size@pressure".into() } }).unwrap();
    assert!(!s.tools.curves.get(&paintbrush).is_some_and(|curves| curves.contains_key(&size)), "resetting the pen amount resets its curve");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert_eq!(s.tools.curves[&paintbrush].get(&size), Some(&crate::CurveChoice::Points(size_curve)), "undo brings back the curve the reset removed");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ChooseCurve { input: PenInput::Pressure, key: flow } }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Spray as u32 }).unwrap();
    assert!(s.brush_settings.as_ref().unwrap().curve_choice.is_empty(), "another brush starts on the shared curve");
}

#[test]
fn a_shared_mark_follows_the_brush_curve_when_the_brush_has_no_curve_of_its_own_for_that_setting() {
    let l = english();
    let mut tools = crate::tools::ToolMemory::default();
    let id = tools.duplicate(layer_core::DefaultBrushPreset::Paintbrush as u32, &l).unwrap();
    let own = tools.brushes.get_mut(&id).unwrap();
    own.settings.insert("flow@pressure".into(), 1.0);
    own.curves.insert(crate::PenInput::Pressure.into(), curve_points(&[[0., 0.], [0.5, 0.9], [1., 1.]]));
    tools.curves.entry(id).or_default().insert(curve_key("flow@pressure"), crate::CurveChoice::Shared);
    assert!((pressure_curve_at(&tools.brush(id).unwrap(), layer_core::BrushTarget::Flow, 0.5) - 0.9).abs() < 0.02);
}

#[test]
fn a_setting_that_rejoins_the_shared_curve_paints_with_the_curve_the_editor_shows() {
    let l = english();
    let size = curve_key("size@pressure");
    let mut tools = crate::tools::ToolMemory::default();
    let id = tools.duplicate(layer_core::DefaultBrushPreset::Monoline as u32, &l).unwrap();
    tools.brushes.get_mut(&id).unwrap().curves.insert(size, curve_points(&[[0., 0.], [0.5, 0.2], [1., 1.]]));
    assert!(tools.use_shared_curve(id, size).unwrap());
    let shown = crate::brush_settings::compile_brush_curve(&tools.curve_points(id, crate::PenInput::Pressure.into()).unwrap());
    let painted = pressure_curve_at(&tools.brush(id).unwrap(), layer_core::BrushTarget::Diameter, 0.25);
    assert!((painted - shown.sample(0.25)).abs() < 0.02, "painted {painted} shown {}", shown.sample(0.25));
}

#[test]
fn resetting_a_pen_amount_mid_drag_drops_the_drag_on_its_curve() {
    use crate::{BrushSettingsAction, CurveEditorAction, PenInput};
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let paintbrush = DefaultBrushPreset::Paintbrush as u32;
    let flow = curve_key("flow@pressure");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetPenAmount { setting: "flow".into(), input: PenInput::Pressure, amount: 0.7 } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ChooseCurve { input: PenInput::Pressure, key: flow } }).unwrap();
    let epoch = s.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap().curve.controls.epoch;
    let contact = |phase, point| UiAction::CurveEditor {
        target: CurveEditorTarget::BrushInput { key: flow },
        action: CurveEditorAction::Contact { epoch, phase, point, extent: [100.0, 100.0], pick_radius: None },
    };
    s.dispatch(contact(ContactPhase::Down, [50.0, 50.0])).unwrap();
    s.dispatch(contact(ContactPhase::Move, [55.0, 80.0])).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "flow@pressure".into() } }).unwrap();
    let _ = s.dispatch(contact(ContactPhase::Up, [55.0, 80.0]));
    assert!(!s.tools.curves.get(&paintbrush).is_some_and(|curves| curves.contains_key(&flow)), "a reset ends the drag on that curve");
}

#[test]
fn natural_evaluator_reuses_unchanged_tables_and_tracks_three_point_edit_and_shared_revert() {
    use layer_core::ResponseChannel::{PressureOverall, PressureSize};
    let l = english();
    let mut tools = crate::tools::ToolMemory::default();
    let id = tools.duplicate(DefaultBrushPreset::Paintbrush as u32, &l).unwrap();
    let own = tools.brushes.get_mut(&id).unwrap();
    own.settings.insert("curve_evaluator".into(), 1.0);
    own.settings.insert("size@pressure".into(), 1.0);
    own.curves.insert(crate::PenInput::Pressure.into(), curve_points(&[[0.0, 0.0], [0.5, 0.2], [1.0, 1.0]]));
    own.curves.insert(curve_key("size@pressure"), curve_points(&[[0.0, 0.0], [0.25, 0.9], [1.0, 1.0]]));
    tools.refresh_all_compiled_curves();

    let before = tools.brush(id).unwrap();
    let again = tools.brush(id).unwrap();
    assert!(std::sync::Arc::ptr_eq(before.natural_curves.as_ref().unwrap(), again.natural_curves.as_ref().unwrap()));

    let natural_half = layer_core::NaturalCurveTable::from_knots(&[[0.0, 0.0], [0.25, 0.9], [1.0, 1.0]]).sample(0.5);
    let hermite_half = layer_core::curve_value(&[[0.0, 0.0], [0.25, 0.9], [1.0, 1.0]], 0.5);
    assert!((natural_half - hermite_half).abs() > 0.04);
    assert!((pressure_curve_at(&before, layer_core::BrushTarget::Diameter, 0.5) - natural_half).abs() < 1e-2);

    let edited = vec![[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]];
    tools.set_curve(id, curve_key("size@pressure"), edited.clone()).unwrap();
    let after_edit = tools.brush(id).unwrap();
    let after_edit_again = tools.brush(id).unwrap();
    assert!(std::sync::Arc::ptr_eq(after_edit.natural_curves.as_ref().unwrap(), after_edit_again.natural_curves.as_ref().unwrap()));
    assert!(after_edit.natural_curves.as_ref().unwrap().table(PressureOverall).unwrap()
        .shares_storage_with(before.natural_curves.as_ref().unwrap().table(PressureOverall).unwrap()));
    let expected_edit = layer_core::NaturalCurveTable::from_knots(&edited).sample(0.25);
    assert!((pressure_curve_at(&after_edit, layer_core::BrushTarget::Diameter, 0.25) - expected_edit).abs() < 1e-2);

    assert!(tools.use_shared_curve(id, curve_key("size@pressure")).unwrap());
    let after_shared = tools.brush(id).unwrap();
    assert!(after_shared.natural_curves.as_ref().unwrap().table(PressureSize).is_none());
    assert!(after_shared.natural_curves.as_ref().unwrap().table(PressureOverall).unwrap()
        .shares_storage_with(before.natural_curves.as_ref().unwrap().table(PressureOverall).unwrap()));
    let expected_shared = layer_core::NaturalCurveTable::from_knots(&[[0.0, 0.0], [0.5, 0.2], [1.0, 1.0]]).sample(0.5);
    assert!((pressure_curve_at(&after_shared, layer_core::BrushTarget::Diameter, 0.5) - expected_shared).abs() < 0.02);
}
