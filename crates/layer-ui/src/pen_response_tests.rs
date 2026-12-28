fn flow_by_pressure(amounts: &[f32]) -> layer_core::BrushSnapshot {
    let rule = |amount: f32, from: f32| layer_core::BrushMapping {
        sensor: layer_core::BrushSensor::Pressure, target: layer_core::BrushTarget::Flow, input_min: from, input_max: 1.0, curve: layer_core::BrushCurve::LINEAR, rule: None,
        combine: layer_core::BrushCombine::Multiply, output_scale: amount, output_bias: 1.0 - amount,
    };
    let mut brush = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    brush.mappings = amounts.iter().enumerate().map(|(place, &amount)| rule(amount, 0.1 * place as f32)).collect();
    brush
}

#[test]
fn an_edit_of_a_later_response_reaches_that_place_only_and_none_when_the_place_is_gone() {
    use tool_settings::{edit_value, value};
    let amounts = |brush: &layer_core::BrushSnapshot| ["flow@pressure", "flow@pressure#2", "flow@pressure#3"].map(|id| value(brush, id).map(|amount| (amount * 100.0).round()));
    let three = flow_by_pressure(&[0.2, 0.4, 0.6]);
    assert_eq!(amounts(&three), [Some(20.0), Some(40.0), Some(60.0)]);
    assert_eq!(amounts(&edit_value(&three, "flow@pressure#2", 0.9).unwrap()), [Some(20.0), Some(90.0), Some(60.0)]);

    let front_gone = flow_by_pressure(&[0.4]);
    assert_eq!(edit_value(&front_gone, "flow@pressure#2", 0.9).map(|brush| amounts(&brush)).unwrap_or(amounts(&front_gone)), [Some(40.0), None, None], "a place the brush lost takes no edit");
    let one_of_three_gone = flow_by_pressure(&[0.4, 0.6]);
    assert_eq!(amounts(&edit_value(&one_of_three_gone, "flow@pressure#2", 0.9).unwrap()), [Some(40.0), Some(90.0), None], "an edit belongs to a place, so the response that moved up takes it");
}

#[test]
fn saved_edits_of_a_response_the_brush_lost_stay_without_effect() {
    let preset = DefaultBrushPreset::Paintbrush as u32;
    let read = |settings: serde_json::Value, curves: serde_json::Value| {
        let saved = serde_json::json!({"tools": {"overrides": {preset.to_string(): settings}, "curves": {preset.to_string(): curves}}});
        crate::EditingState::restore(&saved.to_string(), &english()).tools
    };
    let plain = read(serde_json::json!({"flow": 0.4}), serde_json::json!({})).brush(preset).unwrap();
    let mut tools = read(serde_json::json!({"flow": 0.4, "flow@pressure#4": 0.9, "size@speed#3": -0.5}), serde_json::json!({"flow@pressure#4": [[0, 1], [1, 0]]}));
    assert_eq!(tools.brush(preset).unwrap(), plain);
    tools.set_override(preset, "opacity", 0.7, &english()).unwrap();
    assert_eq!(tools.brush(preset).unwrap(), tool_settings::edit_value(&plain, "opacity", 0.7).unwrap());
}

#[test]
fn a_saved_choice_of_angle_follows_paints_the_same_before_and_after_the_first_new_amount() {
    use tool_settings::{ANGLE_FOLLOW, edit_value, value};
    let follows = tool_settings::angle_follow(ANGLE_FOLLOW).unwrap().amounts;
    for preset in DefaultBrushPreset::ALL {
        let id = preset as u32;
        let default = crate::ToolMemory::default().brush(id).unwrap();
        if !tool_settings::choice(ANGLE_FOLLOW).unwrap().applies(&default) { continue; }
        for chosen in 0..=4u8 {
            let saved = serde_json::json!({"tools": {"overrides": {id.to_string(): {ANGLE_FOLLOW: chosen}}}});
            let mut tools = crate::EditingState::restore(&saved.to_string(), &english()).tools;
            assert_eq!(tools.overrides[&id].get(ANGLE_FOLLOW), Some(&f32::from(chosen)), "reading keeps the saved choice");
            let before = tools.brush(id).unwrap();
            assert_eq!(before, edit_value(&default, ANGLE_FOLLOW, f32::from(chosen)).unwrap(), "{preset:?} {chosen}");
            tools.set_override(id, "follow_twist", 0.35, &english()).unwrap();
            let after = tools.brush(id).unwrap();
            assert_eq!(after, edit_value(&before, "follow_twist", 0.35).unwrap(), "{preset:?} {chosen}");
            assert!(!tools.overrides[&id].contains_key(ANGLE_FOLLOW), "the four amounts replace the choice");
            tools.set_override(id, "follow_twist", value(&before, "follow_twist").unwrap(), &english()).unwrap();
            let back = tools.brush(id).unwrap();
            assert_eq!(follows.map(|id| value(&back, id)), follows.map(|id| value(&before, id)));
        }
    }
}

#[test]
fn angle_follows_names_every_turner_and_a_choice_leaves_one() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S};
    let mut s = open_brush_settings(DefaultBrushPreset::HogFlat);
    edit_brush(&mut s, A::Section { section: S::Tip });
    let menu = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().choice("angle_follow").unwrap().clone();
    let chosen = |s: &UiSession<Recorder>| match menu(s).option {
        ToolOption::Choice { items, .. } => items.iter().filter(|item| item.selected).map(|item| item.label.to_string()).collect::<Vec<_>>(),
        _ => panic!("Angle follows is a menu"),
    };
    let amounts = |s: &UiSession<Recorder>| ["follow_direction", "follow_tilt", "follow_twist"].map(|id| s.state.brush_settings.as_ref().unwrap().row(id).map(|row| (row.setting.value * 100.0).round()));
    let leads = |s: &UiSession<Recorder>| tool_settings::angle_follow("angle_follow").unwrap().amounts.map(|id| tool_settings::is_in_use(id, s.engine.configured_brush()));
    assert_eq!((chosen(&s), leads(&s)), (vec!["Direction, Twist".to_string()], [true, false, true, false]));
    let before = amounts(&s);
    assert_eq!((before, menu(&s).changed), ([Some(100.0), Some(0.0), Some(100.0)], false), "a brush shows the amounts it uses");
    s.dispatch(UiAction::SetToolSetting { id: "angle_follow".into(), value: 2.0 }).unwrap();
    assert_eq!((chosen(&s), amounts(&s)), (vec!["Pen tilt".to_string()], [Some(0.0), Some(100.0), Some(0.0)]));
    assert!(menu(&s).changed && leads(&s) == [false; 4], "the menu says all of a single full amount");
    s.dispatch(UiAction::SetToolSetting { id: "follow_direction".into(), value: -0.4 }).unwrap();
    assert_eq!((chosen(&s), amounts(&s)), (vec!["Direction, Tilt".to_string()], [Some(-40.0), Some(100.0), Some(0.0)]));
    edit_brush(&mut s, A::ResetSetting { id: "angle_follow".into() });
    assert_eq!((amounts(&s), menu(&s).changed), (before, false));
    edit_brush(&mut s, A::Undo);
    assert_eq!(amounts(&s), [Some(-40.0), Some(100.0), Some(0.0)]);

    let mut pencil = open_brush_settings(DefaultBrushPreset::Pencil);
    edit_brush(&mut pencil, A::Section { section: S::Tip });
    pencil.dispatch(UiAction::SetToolSetting { id: "angle_follow".into(), value: 2.0 }).unwrap();
    assert_eq!((chosen(&pencil), amounts(&pencil)), (vec!["Pen tilt".to_string()], [Some(0.0), None, Some(0.0)]), "dry media lean with the pen at any amount");

    let mut charcoal = open_brush_settings(DefaultBrushPreset::BroadCharcoal);
    edit_brush(&mut charcoal, A::Section { section: S::Tip });
    let follows_when_upright = |s: &UiSession<Recorder>| s.engine.configured_brush().mappings.iter()
        .any(|rule| (rule.target, rule.sensor) == (layer_core::BrushTarget::Rotation, layer_core::BrushSensor::Direction));
    assert!(follows_when_upright(&charcoal) && chosen(&charcoal) == ["Pen tilt"], "without a tilt its tip follows the stroke");
    for value in [0.0, 1.0, 3.0] {
        charcoal.dispatch(UiAction::SetToolSetting { id: "angle_follow".into(), value }).unwrap();
        assert!(!follows_when_upright(&charcoal), "only the chosen input turns the tip: {value}");
    }
    edit_brush(&mut charcoal, A::ResetSetting { id: "angle_follow".into() });
    assert!(follows_when_upright(&charcoal));
}

#[test]
fn a_value_that_the_pen_sets_only_while_it_stands_upright_can_be_set_by_hand() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S};
    for preset in [DefaultBrushPreset::Sketcher, DefaultBrushPreset::Chisel, DefaultBrushPreset::BroadCharcoal, DefaultBrushPreset::WetSumi, DefaultBrushPreset::DryChiselMarker] {
        let mut s = open_brush_settings(preset);
        edit_brush(&mut s, A::Section { section: S::Tip });
        let angle = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().row("angle").cloned().unwrap();
        assert_eq!((angle(&s).enabled, angle(&s).pen_sets, angle(&s).basic), (true, false, true), "{preset:?}: a leaning pen turns the tip by its angle");
        let before = s.engine.configured_brush().angle_radians;
        s.dispatch(UiAction::SetToolSetting { id: "angle".into(), value: 33.0 }).unwrap();
        assert!(s.engine.configured_brush().angle_radians != before && angle(&s).enabled, "{preset:?}");
    }
}

#[test]
fn a_setting_that_answers_an_input_twice_lists_both_with_the_range_of_each() {
    use crate::{BrushCurveKey, BrushSettingsAction as A, BrushSettingsSection as S};
    let mut s = open_brush_settings(DefaultBrushPreset::HogFlat);
    edit_brush(&mut s, A::Section { section: S::Texture });
    let parts = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().row("grain_fill_gaps").unwrap().setting.details.dynamics.iter()
        .filter(|dynamic| dynamic.input == crate::PenInput::Distance).map(|dynamic| (dynamic.setting.id, dynamic.range.to_string(), dynamic.setting.value)).collect::<Vec<_>>();
    let sumi = open_brush_settings(DefaultBrushPreset::Sumi);
    let pressure = sumi.state.brush_settings.as_ref().unwrap().row("grain_fill_gaps").unwrap().setting.details.dynamics.iter()
        .filter(|dynamic| dynamic.input == crate::PenInput::Pressure).map(|dynamic| dynamic.range.to_string()).collect::<Vec<_>>();
    assert_eq!(pressure, ["0–100%", "Dab 1", "Dab 4", "Dab 5"], "a response on some dabs only names them");
    let before = parts(&s);
    assert_eq!(before.iter().map(|(id, ..)| *id).collect::<Vec<_>>(), ["grain_fill_gaps@distance", "grain_fill_gaps@distance#2"]);
    assert!(before[0].1 != before[1].1 && before.iter().all(|(_, range, amount)| !range.is_empty() && *amount != 0.0), "{before:?}");
    s.dispatch(UiAction::SetToolSetting { id: "grain_fill_gaps@distance#2".into(), value: 0.25 }).unwrap();
    assert_eq!(parts(&s), [before[0].clone(), (before[1].0, before[1].1.clone(), 0.25)]);

    edit_brush(&mut s, A::EditPenCurve { setting: "grain_fill_gaps@distance#2".into() });
    let view = s.state.brush_settings.as_ref().unwrap();
    assert_eq!(view.section, S::Pen);
    let open: Vec<_> = view.pen.active.iter().filter(|input| input.expanded).collect();
    assert_eq!(open.iter().map(|input| input.input).collect::<Vec<_>>(), [crate::PenInput::Distance]);
    assert_eq!(open[0].curve_target, crate::CurveEditorTarget::BrushInput { key: BrushCurveKey::Setting("grain_fill_gaps@distance#2") });
    let curves_offered = &open[0].curve_menu.as_ref().unwrap().choices;
    assert!(before.iter().all(|(_, range, _)| curves_offered.iter().any(|choice| choice.label.contains(range.as_str()))), "the Curve menu names both ranges");

    let points = vec![[0.0, 0.3], [0.5, 0.9], [1.0, 1.0]];
    let curves = |s: &UiSession<Recorder>| s.engine.configured_brush().mappings.iter()
        .filter(|rule| (rule.target, rule.sensor) == (layer_core::BrushTarget::GrainFillGaps, layer_core::BrushSensor::StrokeDiameters)).map(|rule| rule.curve).collect::<Vec<_>>();
    let old = curves(&s);
    edit_brush(&mut s, A::SetPenCurve { key: BrushCurveKey::Setting("grain_fill_gaps@distance"), points });
    let new = curves(&s);
    assert!(new[0] != old[0] && new[1..] == old[1..], "a curve belongs to one response");
}

#[test]
fn an_amount_passes_zero_without_losing_its_row_until_the_brush_changes() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S, PenInput::Speed};
    let mut s = open_brush_settings(DefaultBrushPreset::GPen);
    edit_brush(&mut s, A::Section { section: S::Pen });
    edit_brush(&mut s, A::OpenPenInput { input: Speed });
    edit_brush(&mut s, A::AddPenBinding { setting: "size".into(), input: Speed });
    let amount = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|input| input.input == Speed)
        .and_then(|input| input.bindings.iter().find(|binding| binding.setting_id == "size").map(|binding| (binding.amount.value, binding.amount.numeric.min)));
    assert_eq!(amount(&s), Some((0.5, -1.0)));
    for value in [0.2, 0.0, -0.6] {
        s.dispatch(UiAction::SetToolSetting { id: "size@speed".into(), value }).unwrap();
        assert_eq!(amount(&s), Some((value, -1.0)), "the row stays under the finger");
    }
    let slower = s.engine.configured_brush().mappings.iter().find(|rule| rule.sensor == layer_core::BrushSensor::Speed).cloned().unwrap();
    assert!((slower.output_bias - 1.0).abs() < 1e-6 && (slower.output_scale + 0.6).abs() < 1e-6, "an amount below zero goes down from the full size: {slower:?}");
    s.dispatch(UiAction::SetToolSetting { id: "size@speed".into(), value: 0.0 }).unwrap();
    assert!(amount(&s).is_some());
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::FountainPen as u32 }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
    assert!(amount(&s).is_none());
}

#[test]
fn a_folded_input_sums_up_in_whole_values() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S};
    let mut s = open_brush_settings(DefaultBrushPreset::HogFlat);
    edit_brush(&mut s, A::Section { section: S::Pen });
    let view = s.state.brush_settings.as_ref().unwrap();
    let distance = view.pen.active.iter().find(|input| input.input == crate::PenInput::Distance).unwrap();
    assert!(!distance.expanded);
    assert_eq!(distance.summary.len(), distance.bindings.chunk_by(|a, b| a.setting_id == b.setting_id).count());
    assert!(distance.summary.iter().any(|value| value.contains(" / ")), "two responses of one setting share a value: {:?}", distance.summary);
    assert!(view.pen.active.iter().any(|input| input.input == crate::PenInput::Speed), "a response that goes down counts as used");
}
