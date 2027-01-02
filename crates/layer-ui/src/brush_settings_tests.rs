fn open_brush_settings(preset: DefaultBrushPreset) -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
    s
}

#[test]
fn brush_settings_mark_changes_follow_the_tool_panel_ring_and_reset_to_the_brush_default() {
    use crate::{BrushSettingsAction, BrushSettingsSection};
    let mut s = session(Platform::Gtk);
    let spray = DefaultBrushPreset::Spray as u32;
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    assert!(s.state.brush_settings.is_none());
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let view = s.state.brush_settings.clone().expect("open");
    let shown = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().shown.iter().map(|group| group.section).collect::<Vec<_>>();
    assert_eq!((view.preset, view.changes, view.section), (spray, 0, BrushSettingsSection::Main));
    let every = view.sections.iter().map(|group| group.section).collect::<Vec<_>>();
    assert!(every.len() > 1);
    assert_eq!(shown(&s), [BrushSettingsSection::Main], "without a query the page shows the chosen section");
    let order = view.sections.iter().map(|group| BrushSettingsSection::ALL.iter().position(|s| *s == group.section)).collect::<Vec<_>>();
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    let offered: std::collections::BTreeSet<_> = s.state.tool_settings.iter().map(|setting| setting.id).collect();
    let rows = || view.sections.iter().flat_map(|group| &group.rows);
    assert!(rows().filter(|row| row.enabled).all(|row| offered.contains(row.setting.id)));
    assert!(offered.iter().all(|id| rows().any(|row| row.setting.id == *id)));
    let size = view.row("size").unwrap();
    assert_eq!((size.setting.details.inputs.as_slice(), size.setting.details.pen_tooltip.as_ref(), size.default_tooltip.as_ref()), ([crate::PenInput::Pressure].as_slice(), "Pressure", "Default: 50 px. Click to reset."));
    assert!(view.row("opacity").unwrap().setting.details.inputs.is_empty());
    let stroke = view.group(BrushSettingsSection::Stroke).expect("stroke");
    let spacing = stroke.rows.iter().find(|row| row.setting.id == "spacing").expect("spacing");
    assert!(!spacing.changed);

    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: spacing.default * 2. }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    let stroke = view.group(BrushSettingsSection::Stroke).unwrap();
    assert!(stroke.changed && stroke.rows.iter().any(|row| row.setting.id == "spacing" && row.changed));
    assert_eq!((view.changes, view.changes_text.as_ref()), (1, "1 change"));
    assert!(!view.group(BrushSettingsSection::Tip).unwrap().changed);

    let in_panel = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().row("spacing").unwrap().in_tool_panel;
    for shown in [true, false] {
        assert_eq!(in_panel(&s), Some(shown));
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() } }).unwrap();
    }
    assert_eq!(in_panel(&s), Some(true));
    assert!(s.state.tool_panel_settings().any(|setting| setting.id == "spacing"));
    let row = |s: &UiSession<Recorder>, id: &str| s.state.brush_settings.as_ref().unwrap().row(id).unwrap().clone();
    let menu = |row: &crate::BrushSettingRow| row.menu.iter().map(|item| match item {
        crate::BrushRowMenuItem::Action { label, .. } | crate::BrushRowMenuItem::PenDynamics { label } => label.to_string(),
    }).collect::<Vec<_>>();
    let (spacing, size) = (row(&s, "spacing"), row(&s, "size"));
    assert_eq!((menu(&spacing), spacing.panel_tooltip.as_ref()), (vec!["Reset to Default".into(), "Hide from Tool Panel".into(), "Pen Dynamics…".into()], "Hide from Tool Panel"));
    assert_eq!((menu(&size), size.panel_tooltip.as_ref()), (vec!["Pen Dynamics…".to_string()], "Always in the Tool panel"), "a row always in the Tool panel has no eye in its menu");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "SPAC".into() } }).unwrap();
    assert_eq!(shown(&s), [BrushSettingsSection::Stroke, BrushSettingsSection::SecondTip]);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "jitter".into() } }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!(shown(&s), [BrushSettingsSection::Stroke, BrushSettingsSection::Tip, BrushSettingsSection::Texture, BrushSettingsSection::SecondTip, BrushSettingsSection::Color, BrushSettingsSection::Blending, BrushSettingsSection::Mixing]);
    assert_eq!(view.shown[1].rows.iter().map(|row| row.setting.id).collect::<Vec<_>>(), ["size_jitter", "rotation_jitter"]);
    assert!(view.shown[1].choices.is_empty(), "a search lists only the settings it matches");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "overlap".into() } }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!(shown(&s), [BrushSettingsSection::SecondTip, BrushSettingsSection::Blending]);
    assert!(view.shown[1].choices.iter().any(|choice| matches!(choice.option, ToolOption::Choice { id: "overlap", .. })));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "zzz".into() } }).unwrap();
    assert!(shown(&s).is_empty());
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Stroke } }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!((view.query.as_str(), view.section, shown(&s)), ("", BrushSettingsSection::Stroke, vec![BrushSettingsSection::Stroke]));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetAll }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!(view.changes, 0);
    assert!(view.sections.iter().all(|group| !group.changed));
    assert!(!s.tools.overrides.contains_key(&spray));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    assert!(s.state.brush_settings.is_none());
}

#[test]
fn tapping_the_selected_brush_opens_brush_settings_on_every_platform() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        let (spray, eraser) = (UiAction::SelectBrush { id: DefaultBrushPreset::SprayCan as u32 }, UiAction::SelectBrush { id: DefaultBrushPreset::Eraser as u32 });
        s.dispatch(spray.clone()).unwrap();
        assert!(s.state.tool_set.subtools.iter().all(|item| matches!(item.action, UiAction::SelectBrush { .. })));
        assert_eq!(s.state.tool_set.tap(&eraser), eraser, "tapping another brush chooses it");
        let edit = s.state.tool_set.edit.clone();
        assert_eq!(s.state.tool_panel_presentation(Panel::Brushes, None).edit, edit.as_ref());
        assert_eq!(edit, Some(UiAction::Invoke { command: CommandId::EditBrush }), "{platform:?}");
        assert_eq!(s.state.tool_set.tap(&spray), edit.clone().unwrap(), "tapping the selected brush edits it");
        assert_eq!(s.state.tool_panel(Panel::Tools).tap(&spray), spray, "lists without Edit Brush only choose");
        s.dispatch(edit.unwrap()).unwrap();
        assert!(s.state.brush_settings.is_some());
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Eraser as u32 }).unwrap();
        assert_eq!(s.state.brush_settings.as_ref().unwrap().preset, DefaultBrushPreset::Eraser as u32);
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Hand } }).unwrap();
        let shrunk = s.state.brush_settings.as_ref().expect("panel stays open in its shrunk state");
        assert!(!shrunk.available);
        assert_eq!(shrunk.empty_message.as_ref(), "Choose a brush to edit");
        assert!(shrunk.sections.is_empty());
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::SprayCan as u32 }).unwrap();
        assert!(s.state.brush_settings.as_ref().unwrap().available);
    }
}

#[test]
fn pen_dynamics_amounts_edit_the_brush_mappings_and_reset_with_their_setting() {
    use crate::{BrushSettingsAction, BrushSettingsSection, PenInput};
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let spray = DefaultBrushPreset::Spray as u32;
    let row = |s: &UiSession<Recorder>, id: &str| s.state.brush_settings.as_ref().unwrap().row(id).unwrap().clone();
    let size = row(&s, "size");
    let pressure = size.setting.details.dynamics.iter().find(|d| d.input == PenInput::Pressure).unwrap();
    assert!((pressure.setting.value - 0.85).abs() < 1e-6 && !pressure.changed);
    assert_eq!(size.setting.details.dynamics.iter().map(|d| d.input).collect::<Vec<_>>(), PenInput::ALL.into_iter().filter(|input| *input != PenInput::Random).collect::<Vec<_>>(),
        "Size variation is the home of per-dab random size");

    s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.5 }).unwrap();
    let size = row(&s, "size");
    assert!(size.changed && size.setting.details.dynamics[0].changed && (size.setting.details.dynamics[0].setting.value - 0.5).abs() < 1e-6);
    let mapping = s.engine.configured_brush().mappings.iter().find(|m| m.target == layer_core::BrushTarget::Diameter).cloned().unwrap();
    assert!((mapping.output_bias - 0.5).abs() < 1e-6 && (mapping.output_scale - 0.5).abs() < 1e-6);

    s.dispatch(UiAction::SetToolSetting { id: "spacing@tilt".into(), value: 0.4 }).unwrap();
    let spacing = row(&s, "spacing");
    assert_eq!(spacing.setting.details.inputs, [PenInput::Tilt]);
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 2);
    s.dispatch(UiAction::SetToolSetting { id: "spacing@tilt".into(), value: 0. }).unwrap();
    assert!(row(&s, "spacing").setting.details.inputs.is_empty() && !row(&s, "spacing").changed);

    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 60. }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "size".into() } }).unwrap();
    let size = row(&s, "size");
    assert!(!size.changed && size.setting.details.dynamics.iter().all(|d| !d.changed));
    assert!(!s.tools.overrides.contains_key(&spray));
    assert!(s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 1.5 }).is_err());
    assert_eq!(s.state.brush_settings.as_ref().unwrap().section, BrushSettingsSection::Main);
}

#[test]
fn working_size_flow_and_strength_edits_do_not_count_as_brush_changes() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_settings(DefaultBrushPreset::Bright);
    let pb = DefaultBrushPreset::Bright as u32;
    let reset_enabled = |s: &UiSession<Recorder>| {
        s.state.commands.iter().find(|c| c.id == CommandId::ResetBrush).unwrap().enabled
    };
    let menu_enabled = |s: &UiSession<Recorder>, target: BrushSettingsAction| {
        let action = UiAction::BrushSettings { action: target };
        s.state.brush_settings.as_ref().unwrap().menu.sections.iter().flatten()
            .find(|item| item.action.as_ref() == Some(&action))
            .map(|item| item.enabled)
    };
    let tool_set_changed = |s: &UiSession<Recorder>, id: u32| {
        s.state.tool_set.subtools.iter()
            .find(|item| item.action == UiAction::SelectBrush { id })
            .is_some_and(|item| item.changed)
    };

    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 48.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.45 }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert_eq!(view.changes, 0);
    assert!(view.changes_text.is_empty());
    assert!(!view.row("size").unwrap().changed && !view.row("flow").unwrap().changed);
    assert!(view.sections.iter().all(|group| !group.changed));
    assert!(!tool_set_changed(&s, pb));
    assert!(!reset_enabled(&s));
    assert_eq!(menu_enabled(&s, BrushSettingsAction::ResetAll), Some(false));
    assert_eq!(menu_enabled(&s, BrushSettingsAction::SaveAsNew), Some(false));
    assert!(s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SaveAsNew }).is_err());

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    assert!((s.engine.configured_brush().diameter - 48.0).abs() < 1e-4);
    assert!((s.engine.configured_brush().flow - 0.45).abs() < 1e-4);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let dup = s.state.brush.preset;
    assert_ne!(dup, pb);
    assert!((s.engine.configured_brush().diameter - 48.0).abs() < 1e-4);
    assert!((s.engine.configured_brush().flow - 0.45).abs() < 1e-4);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 72.0 }).unwrap();
    assert_eq!(menu_enabled(&s, BrushSettingsAction::UpdateDefault), Some(false));
    assert!(s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::UpdateDefault }).is_err());

    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.55 }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert_eq!(view.changes, 1);
    assert!(view.row("spacing").unwrap().changed);
    assert!(tool_set_changed(&s, pb));
    assert!(reset_enabled(&s));
    assert_eq!(menu_enabled(&s, BrushSettingsAction::ResetAll), Some(true));
    assert_eq!(menu_enabled(&s, BrushSettingsAction::SaveAsNew), Some(true));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SaveAsNew }).unwrap();
    assert_ne!(s.state.brush.preset, pb);
    assert!((s.engine.configured_brush().diameter - 48.0).abs() < 1e-4);
    assert!((s.engine.configured_brush().flow - 0.45).abs() < 1e-4);
    assert!((s.engine.configured_brush().spacing - 0.55).abs() < 1e-4);

    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    assert!((s.engine.configured_brush().diameter - 48.0).abs() < 1e-4);
    assert!((s.engine.configured_brush().flow - 0.45).abs() < 1e-4);
    assert!((s.engine.configured_brush().spacing - layer_core::default_brush(DefaultBrushPreset::Bright).spacing).abs() < 1e-4);
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 0);

    s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.4 }).unwrap();
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 1);
    s.dispatch(UiAction::Invoke { command: CommandId::ResetBrush }).unwrap();
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 0);
    assert!((s.engine.configured_brush().diameter - 48.0).abs() < 1e-4);
    assert!((s.engine.configured_brush().flow - 0.45).abs() < 1e-4);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::LiquifyPush as u32 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 220.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "strength".into(), value: 0.35 }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert_eq!(view.changes, 0);
    assert!(!view.row("size").unwrap().changed && !view.row("strength").unwrap().changed);
    assert!(!reset_enabled(&s));
}

#[test]
fn override_names_a_build_does_not_know_drop_alone_when_editing_state_loads() {
    let english = Localizer::shared(UiLanguage::English);
    let mut state = EditingState::default();
    let spray = DefaultBrushPreset::Spray as u32;
    state.tools.set_override(spray, "spacing", 0.5, &english).unwrap();
    state.tools.set_override(spray, "size@pressure", 0.3, &english).unwrap();
    let mut value = serde_json::to_value(&state).unwrap();
    value["tools"]["overrides"][spray.to_string()]["future_setting"] = 0.25.into();
    let restored = EditingState::restore(&value.to_string(), &english);
    assert_eq!(restored.tools.overrides, state.tools.overrides);
}

#[test]
fn overrides_saved_from_the_earlier_stock_paint_bars_load_onto_the_recipes() {
    use DefaultBrushPreset::*;
    let english = Localizer::shared(UiLanguage::English);
    let saved_bars: [(DefaultBrushPreset, &[&str]); 11] = [
        (Scumble, &["grain_depth", "angle", "opacity", "spacing"]),
        (Bright, &["pull", "angle", "charge", "roundness"]),
        (GouacheFlat, &["grain_depth", "angle", "charge", "dilution", "pull"]),
        (AcrylicRound, &["pull", "charge", "charge_depletion"]),
        (Spotter, &["pull", "charge"]),
        (AllaPrima, &["charge", "pull", "angle", "charge_depletion"]),
        (HogFlat, &["pull", "charge", "angle", "charge_depletion"]),
        (Mongoose, &["pull", "angle", "charge", "charge_depletion"]),
        (PaintingKnife, &["angle", "pull", "charge", "grain_depth", "roundness"]),
        (SoftLayeredGouache, &["charge", "pull", "angle", "dilution", "grain_depth"]),
        (DoubleLoadedAcrylicFlat, &["second_strength", "pull", "angle", "charge", "grain_depth"]),
    ];
    let mut value = serde_json::to_value(EditingState::default()).unwrap();
    let mut expected = std::collections::BTreeMap::new();
    for (preset, bar) in saved_bars {
        let id = preset as u32;
        let defaults = layer_core::default_brush(preset);
        let controls = tool_settings::controls(id, &defaults, &english);
        let saved: std::collections::BTreeMap<String, f32> = ["size", "opacity"].iter().chain(bar).map(|&setting| {
            let control = controls.iter().find(|control| control.id == setting).unwrap_or_else(|| panic!("{preset:?} {setting}"));
            let value = if control.numeric.min as f32 == control.value { control.numeric.max } else { control.numeric.min };
            (setting.to_string(), value as f32)
        }).collect();
        value["tools"]["overrides"][id.to_string()] = serde_json::to_value(&saved).unwrap();
        expected.insert(id, saved);
    }
    let restored = EditingState::restore(&value.to_string(), &english);
    assert_eq!(restored.tools.overrides, expected);
    for (id, saved) in &expected {
        let brush = restored.tools.brush(*id).unwrap();
        for (setting, &value) in saved {
            assert_eq!(tool_settings::value(&brush, setting), Some(value), "{id} {setting}");
        }
    }
}

#[test]
fn blend_mode_and_overlap_choices_edit_the_brush_from_blending() {
    use crate::{BrushSettingsAction, BrushSettingsSection};
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let choice = |s: &UiSession<Recorder>, id: &str| s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Blending).unwrap()
        .choices.iter().find(|choice| matches!(&choice.option, ToolOption::Choice { id: found, .. } if *found == id)).cloned().unwrap();
    let overlap = choice(&s, "overlap");
    let ToolOption::Choice { items, .. } = &overlap.option else { unreachable!() };
    assert_eq!(items.iter().map(|item| (item.label.as_ref(), item.selected)).collect::<Vec<_>>(), [("Build up", true), ("Glaze", false), ("Maximum", false), ("Gradual", false)]);
    let pick = s.test_wrap_control(ControlSurface::BrushSettings, items[1].action.clone()).unwrap();
    s.dispatch(pick).unwrap();
    assert_eq!(s.engine.configured_brush().rendering.accumulation, layer_core::BrushAccumulation::Uniform);
    assert!(choice(&s, "overlap").changed);
    s.dispatch(UiAction::SetToolSetting { id: "blend_mode".into(), value: 1. }).unwrap();
    assert_eq!(s.engine.configured_brush().rendering.blend_mode, layer_core::BrushBlendMode::Multiply);
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 2);
    assert!(s.dispatch(UiAction::SetToolSetting { id: "blend_mode".into(), value: 40. }).is_err());
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetAll }).unwrap();
    assert_eq!(s.engine.configured_brush().rendering.blend_mode, layer_core::BrushBlendMode::Normal);
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Smudge as u32 }).unwrap();
    assert!(s.dispatch(UiAction::SetToolSetting { id: "overlap".into(), value: 1. }).is_err());
}

#[test]
fn brush_settings_undo_steps_back_through_edits_and_a_slider_drag_is_one_step() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let spray = DefaultBrushPreset::Spray as u32;
    let view = |s: &UiSession<Recorder>| s.state.brush_settings.clone().unwrap();
    assert!(!view(&s).can_undo && !view(&s).can_redo);
    for value in [0.4, 0.45, 0.5] {
        s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value }).unwrap();
    }
    s.dispatch(UiAction::SetToolSetting { id: "opacity".into(), value: 0.5 }).unwrap();
    let step = |s: &mut UiSession<Recorder>, action| s.dispatch(UiAction::BrushSettings { action }).unwrap();
    step(&mut s, BrushSettingsAction::Undo);
    assert_eq!((s.engine.configured_brush().spacing, s.engine.configured_brush().opacity), (0.5, layer_core::default_brush(DefaultBrushPreset::Spray).opacity));
    step(&mut s, BrushSettingsAction::Undo);
    assert!(!s.tools.overrides.contains_key(&spray), "{:?}", s.tools.overrides);
    assert!(!view(&s).can_undo && view(&s).can_redo);
    step(&mut s, BrushSettingsAction::Redo);
    assert_eq!(s.engine.configured_brush().spacing, 0.5);
    s.dispatch(UiAction::SetToolSetting { id: "size_jitter".into(), value: 0.2 }).unwrap();
    assert!(!view(&s).can_redo, "a new edit clears redo");
    let eraser = DefaultBrushPreset::Eraser as u32;
    s.dispatch(UiAction::SelectBrush { id: eraser }).unwrap();
    assert!(view(&s).can_undo, "window history stays available after selecting another brush");
    step(&mut s, BrushSettingsAction::Undo);
    assert_eq!(s.state.brush.preset, eraser, "undoing another brush leaves the active brush active");
    assert!(!s.tools.overrides.get(&spray).is_some_and(|m| m.contains_key("size_jitter")));
    assert_eq!(s.tools.overrides.get(&spray).and_then(|m| m.get("spacing")).copied(), Some(0.5));
}

#[test]
fn undo_escape_f5_and_canvas_shortcuts_follow_focus_with_floating_brush_settings() {
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    let spray = DefaultBrushPreset::Spray as u32;
    s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    let key = |s: &mut UiSession<Recorder>, key: &str, command: bool, shift: bool, editing: bool| {
        let modifiers = Modifiers { command, shift, ..Default::default() };
        let reply = s.input(UiInput::Key { latin: None, key: key.into(), pressed: true, repeat: false, modifiers, editing, divider: None }).unwrap();
        s.input(UiInput::Key { latin: None, key: key.into(), pressed: false, repeat: false, modifiers, editing, divider: None }).unwrap();
        reply.handled
    };
    assert!(key(&mut s, "f5", false, false, false), "F5 opens Brush Settings");
    assert!(s.state.brush_settings.is_some());
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.5 }).unwrap();
    let revision = s.engine.document().revision;
    assert!(key(&mut s, "z", true, false, true), "a focused slider still lets Undo reach Brush Settings");
    assert!(!s.tools.overrides.contains_key(&spray));
    assert!(key(&mut s, "z", true, true, true));
    assert_eq!(s.engine.configured_brush().spacing, 0.5);
    assert_eq!(s.engine.document().revision, revision, "the drawing's history is untouched while panel has undo focus");

    assert!(key(&mut s, "b", false, false, false), "canvas shortcuts keep working while Brush Settings is open");
    assert_eq!(s.state.brush.tool, Tool::Brush);

    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.6 }).unwrap();
    s.input(UiInput::Pointer {
        id: 1,
        kind: PointerKind::Mouse,
        phase: ContactPhase::Down,
        button: PointerButton::Primary,
        position: [200., 200.],
        time_ns: 1,
    }).unwrap();
    s.input(UiInput::Pointer {
        id: 1,
        kind: PointerKind::Mouse,
        phase: ContactPhase::Up,
        button: PointerButton::Primary,
        position: [200., 200.],
        time_ns: 2,
    }).unwrap();
    assert!(key(&mut s, "z", true, false, false), "Ctrl+Z undoes the drawing after touching the canvas");
    assert_ne!(s.engine.document().revision, revision, "document undo ran");
    assert_eq!(s.engine.configured_brush().spacing, 0.6, "brush edit stayed intact");

    key(&mut s, "escape", false, false, false);
    assert!(s.state.brush_settings.is_some(), "Esc does not close Brush Settings without panel focus");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Focus { focused: true } }).unwrap();
    assert!(key(&mut s, "escape", false, false, false), "Esc closes Brush Settings when focused");
    assert!(s.state.brush_settings.is_none());

    assert!(key(&mut s, "f5", false, false, false));
    assert!(s.state.brush_settings.is_some());
    assert!(key(&mut s, "f5", false, false, false), "F5 closes Brush Settings");
    assert!(s.state.brush_settings.is_none());
}

#[test]
fn stamp_texture_tip_and_blending_settings_edit_the_brush_only_where_they_apply() {
    use crate::tool_settings::{edit_value, value};
    let mut stamp = layer_core::default_brush(DefaultBrushPreset::Spray);
    assert!(value(&stamp, "grain_scale").is_none() && value(&stamp, "grain_mode").is_none(), "no texture rows without a texture");
    stamp.grain = Some(layer_core::BrushGrain::paper(0.6));
    assert_eq!((value(&stamp, "grain_scale"), value(&stamp, "grain_mode"), value(&stamp, "grain_invert")), (Some(1.), Some(0.), Some(0.)));
    let edited = edit_value(&stamp, "grain_mode", 2.).unwrap();
    assert_eq!(edited.grain.as_ref().unwrap().mode, layer_core::GrainBlendMode::Height);
    let edited = edit_value(&edited, "grain_placement", 2.).unwrap();
    assert_eq!(edited.grain.as_ref().unwrap().placement, layer_core::GrainPlacement::Moving);
    let edited = edit_value(&edited, "grain_invert", 1.).unwrap();
    assert!(edited.grain.as_ref().unwrap().invert);
    let edited = edit_value(&edited, "grain_scale", 2.5).unwrap();
    assert_eq!(edited.grain.as_ref().unwrap().scale, 2.5);
    assert!(edit_value(&edited, "grain_invert", 2.).is_err());
    assert!(edit_value(&edited, "grain_mode", 11.).is_err());
    let edited = edit_value(&edited, "overlap", 2.).unwrap();
    assert_eq!(edited.rendering.accumulation, layer_core::BrushAccumulation::Max);
    let edited = edit_value(&edited, "blend_mode", 8.).unwrap();
    assert_eq!(edited.rendering.blend_mode, layer_core::BrushBlendMode::Behind);
    let edited = edit_value(&edited, "angle_follow", 4.).unwrap();
    assert!(edited.shape.initial_direction);
    let edited = edit_value(&edited, "anti_aliasing", 0.).unwrap();
    assert!(!edited.rendering.anti_aliasing);
    let contact = layer_core::default_brush(DefaultBrushPreset::Pencil);
    for id in ["blend_mode", "overlap", "tilt_gradation", "grain_scale", "anti_aliasing"] {
        assert!(value(&contact, id).is_none() && edit_value(&contact, id, 1.).is_err(), "{id} stays off contact brushes");
    }
}

#[test]
fn blotty_pen_blots_and_blot_size_edit_save_and_travel_in_brush_files() {
    let blotty = DefaultBrushPreset::BlottyInk as u32;
    let mut s = open_brush_settings(DefaultBrushPreset::BlottyInk);
    let row = |s: &UiSession<Recorder>, id: &str| s.state.brush_settings.as_ref().unwrap().row(id).cloned();
    let (blots, size) = (row(&s, "edge_roughness").unwrap(), row(&s, "edge_size").unwrap());
    assert_eq!((blots.setting.label.as_ref(), blots.default, blots.basic), ("Blots", 0.8, true));
    assert_eq!((size.setting.label.as_ref(), size.default, size.basic), ("Blot size", 8. / 46., true));
    for preset in [DefaultBrushPreset::GPen, DefaultBrushPreset::FountainPen, DefaultBrushPreset::CalligraphyPen] {
        let other = open_brush_settings(preset);
        assert!(!row(&other, "edge_roughness").unwrap().basic && row(&other, "edge_size").is_none(), "{preset:?} keeps its blots under More");
    }

    s.dispatch(UiAction::SetToolSetting { id: "edge_roughness".into(), value: 0. }).unwrap();
    assert!(row(&s, "edge_size").is_some(), "Blot size stays while there are no blots");
    s.dispatch(UiAction::SetToolSetting { id: "edge_roughness".into(), value: 0.35 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "edge_size".into(), value: 0.4 }).unwrap();
    let contact = s.tools.brush(blotty).unwrap().contact.unwrap();
    assert_eq!((contact.edge_roughness, contact.edge_relative), (0.35, 0.4));

    let mut restored = session(Platform::Gtk);
    restored.restore_editing(s.editing_state()).unwrap();
    assert_eq!(restored.tools.brush(blotty).unwrap().contact, Some(contact));

    let pack = s.tools.capture_brush_pack(&crate::brush_pack::BrushExportTarget::Brush { id: blotty }, &Localizer::shared(UiLanguage::English)).unwrap();
    assert_eq!(read_again(&pack).brushes[0].painted().unwrap().contact, Some(contact));
}

#[test]
fn the_tool_panel_shows_key_settings_and_brush_settings_turns_others_on_for_that_brush() {
    use crate::BrushSettingsAction;
    let panel = |s: &UiSession<Recorder>| s.state.tool_panel_settings().map(|setting| setting.id).collect::<Vec<_>>();
    let mut s = session(Platform::Gtk);
    let spray = DefaultBrushPreset::Spray as u32;
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    let defaults = tool_settings::panel_defaults(spray, s.engine.configured_brush(), &s.state.tool_settings);
    let ring = tool_settings::ring_defaults(spray, s.engine.configured_brush(), &s.state.tool_settings);
    let key = s.state.tool_settings.iter().map(|setting| setting.id)
        .filter(|id| ["size", "flow", "strength", "watercolor_strength", "smoothing_strength"].contains(id) || defaults.contains(id)).collect::<Vec<_>>();
    assert!(key.contains(&"size") && key.len() < s.state.tool_settings.len());
    assert_eq!(panel(&s), key);
    assert!(!ring.contains(&"count") && !ring.contains(&"scatter_across"), "ring_defaults must stay unchanged for the bubble ring");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    assert!(s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "size".into() } }).is_err(), "size always shows");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "size_jitter".into() } }).unwrap();
    let mut with_jitter = key.clone();
    with_jitter.push("size_jitter");
    let order = |ids: &[&str]| s.state.tool_settings.iter().map(|setting| setting.id).filter(|id| ids.contains(id)).collect::<Vec<_>>();
    assert_eq!(panel(&s), order(&with_jitter));
    let hidden = ring[0];
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: hidden.into() } }).unwrap();
    assert!(!panel(&s).contains(&hidden));
    let chosen = panel(&s);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Eraser as u32 }).unwrap();
    assert!(!panel(&s).contains(&"size_jitter"), "each brush keeps its own panel");
    let saved = s.editing_state();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(saved).unwrap();
    restored.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    assert_eq!(panel(&restored), chosen);

    let mut other = session(Platform::Windows);
    other.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    assert!(other.state.key_settings.is_some(), "every host edits brushes in Brush Settings and keeps the Tool panel to key settings");
}

#[test]
fn reset_brush_ends_the_tool_panel_and_resets_with_brush_settings_closed() {
    let mut s = session(Platform::Gtk);
    let spray = DefaultBrushPreset::SprayCan as u32;
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    let reset = |s: &UiSession<Recorder>| {
        let commands = s.state.tool_actions.iter().map(|action| action.command).collect::<Vec<_>>();
        (commands.ends_with(&[CommandId::ResetBrush, CommandId::EditBrush]), s.state.commands.iter().find(|command| command.id == CommandId::ResetBrush).unwrap().enabled)
    };
    assert_eq!(reset(&s), (true, false));
    let spacing = |s: &UiSession<Recorder>| tool_settings::value(s.engine.configured_brush(), "spacing").unwrap();
    let original = spacing(&s);
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: original * 2. }).unwrap();
    assert_eq!(reset(&s), (true, true));
    let marked = |s: &UiSession<Recorder>| s.state.tool_set.subtools.iter().filter(|item| item.changed).map(|item| item.action.clone()).collect::<Vec<_>>();
    assert_eq!(marked(&s), [UiAction::SelectBrush { id: spray }], "Tool Set marks the changed brush");
    let command = s.state.commands.iter().find(|command| command.id == CommandId::ResetBrush).unwrap();
    assert_eq!((crate::tool_action_label(command, &s.state.localization).as_ref(), command.label.as_ref()), ("Reset", "Reset Brush"), "the footer says Reset and command search keeps Reset Brush");
    assert!(s.state.brush_settings.is_none());
    s.dispatch(UiAction::Invoke { command: CommandId::ResetBrush }).unwrap();
    assert_eq!((spacing(&s), reset(&s), marked(&s)), (original, (true, false), vec![]));
    assert!(!s.tools.overrides.contains_key(&spray));
}

#[test]
fn a_brush_settings_page_leads_main_with_size_and_strength_in_the_designed_order() {
    use crate::BrushSettingsSection as S;
    assert_eq!(S::ALL, [S::Main, S::Stroke, S::Tip, S::Texture, S::SecondTip, S::Material, S::Watercolor, S::Liquify, S::Blender, S::Color, S::Blending, S::Mixing, S::Smoothing, S::Pen]);
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let view = s.state.brush_settings.clone().unwrap();
    let main_head = |view: &crate::BrushSettingsView| view.group(S::Main).unwrap().rows.iter().take(2).map(|row| row.setting.id).collect::<Vec<_>>();
    assert_eq!(main_head(&view), ["size", "flow"]);
    for (id, home) in [("size", S::Tip), ("flow", S::Stroke)] {
        assert_eq!(view.group(home).unwrap().rows.iter().find(|row| row.setting.id == id), view.row(id), "{id} is the same row on its own page");
    }
    assert_eq!((view.section, view.shown.len()), (S::Main, 1));
    assert!(view.more.is_empty(), "Main never hides settings behind More");
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Section { section: S::Tip } }).unwrap();
    let tip_view = s.state.brush_settings.clone().unwrap();
    let [folded] = &tip_view.more[..] else { panic!("Tip hides unused advanced settings behind More") };
    s.dispatch(UiAction::BrushSettings { action: folded.action.clone() }).unwrap();
    let expanded = s.state.brush_settings.clone().unwrap();
    let [fewer] = &expanded.more[..] else { panic!("an opened page offers Fewer settings") };
    assert_eq!((fewer.label.as_ref(), fewer.open, fewer.tooltip.as_ref()), ("Fewer settings", true, folded.tooltip.as_ref()));
    assert_eq!((&expanded.shown, &fewer.page), (&tip_view.shown, &folded.page), "opening the fold moves nothing");
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 80. }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert!(!view.row("size").unwrap().changed && view.changes == 0 && view.sections.iter().all(|group| !group.changed));
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Search { query: "size".into() } }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert!(view.shown.iter().flat_map(|group| &group.rows).any(|row| row.setting.id == "size"));
    let order = |preset| {
        let s = open_brush_settings(preset);
        s.state.brush_settings.unwrap().sections.iter().map(|group| group.section).collect::<Vec<_>>()
    };
    let wash = order(DefaultBrushPreset::WatercolorWash);
    assert!(wash.contains(&S::Watercolor) && wash.iter().position(|section| *section == S::Watercolor) < wash.iter().position(|section| *section == S::Smoothing));
    assert_eq!(main_head(&open_brush_settings(DefaultBrushPreset::LiquifyPush).state.brush_settings.unwrap()), ["size", "strength"]);
    for preset in [DefaultBrushPreset::Spray, DefaultBrushPreset::LoadedOil, DefaultBrushPreset::LiquifyPush, DefaultBrushPreset::Pencil] {
        let sections = order(preset);
        let ranks = sections.iter().map(|section| S::ALL.iter().position(|all| all == section)).collect::<Vec<_>>();
        assert!(ranks.windows(2).all(|pair| pair[0] < pair[1]), "{preset:?}: {sections:?}");
    }
}

#[test]
fn brush_settings_menu_offers_what_built_in_and_own_brushes_allow() {
    use crate::BrushSettingsAction as A;
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let menu = |s: &UiSession<Recorder>| {
        let view = s.state.brush_settings.as_ref().unwrap();
        view.menu.sections.iter().map(|items| items.iter().map(|item| (item.label.clone(), item.enabled)).collect::<Vec<_>>()).collect::<Vec<_>>()
    };
    assert_eq!(menu(&s), [
        vec![("Duplicate".into(), true), ("Save Changes as New Brush".into(), false)],
        vec![("Export".into(), true)],
        vec![("Reset All Changes".into(), false)],
    ]);
    s.dispatch(UiAction::BrushSettings { action: A::Duplicate }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.5 }).unwrap();
    assert_eq!(menu(&s), [
        vec![("Duplicate".into(), true), ("Save Changes as New Brush".into(), true)],
        vec![("Rename…".into(), true), ("Update Default".into(), true), ("Delete".into(), true)],
        vec![("Export".into(), true)],
        vec![("Reset All Changes".into(), true)],
    ]);
}

#[test]
fn a_page_lists_basic_and_used_rows_and_names_the_rest_on_its_more_line() {
    use crate::{BrushSettingsAction as A, BrushSettingsFold as F, BrushSettingsSection as S};
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    assert!(s.state.brush_settings.as_ref().unwrap().more.is_empty());
    s.dispatch(UiAction::BrushSettings { action: A::Section { section: S::Tip } }).unwrap();
    let localization = s.state.localization.clone();
    let more = s.state.brush_settings.as_ref().unwrap().more.clone();
    assert_eq!((more[0].label.as_ref(), more[0].tooltip.as_ref(), more[0].open, &more[0].action),
        ("More settings (11)", "Stroke direction, Pen tilt, Pen twist, Stroke start, Tilt gradation, Image 1 frequency, Image 2 frequency, Image 3 frequency, Image 4 frequency, Hardness, Squash direction", false, &A::More { section: S::Tip, fold: F::More }),
        "the row counts the hidden rows and names them, the ones that work first");
    s.dispatch(UiAction::BrushSettings { action: more[0].action.clone() }).unwrap();
    let fewer = s.state.brush_settings.as_ref().unwrap().more.clone();
    assert_eq!((fewer[0].label.as_ref(), fewer[0].open), ("Fewer settings", true));
    s.dispatch(UiAction::BrushSettings { action: fewer[0].action.clone() }).unwrap();
    assert_eq!(s.state.brush_settings.as_ref().unwrap().more, more, "Fewer settings folds the page again");
    let mut tip = s.state.brush_settings.as_ref().unwrap().group(S::Tip).unwrap().clone();
    assert!(tip.rows.len() >= 3);
    for choice in &mut tip.choices { choice.basic = true; }
    for row in &mut tip.rows { (row.basic, row.in_use, row.enabled) = (false, false, true); }
    tip.rows[0].basic = true;
    tip.rows[2].in_use = true;
    let (page, more) = tip.page(&[], (None, None), &localization);
    assert_eq!(page.rows, tip.rows[..1]);
    assert_eq!((more[0].label.to_string(), more[0].set.as_ref()), (format!("More settings ({})", tip.rows.len() - 1), "1 set"), "a closed fold says how many of its settings are in use");
    let (same, open) = tip.page(&[(S::Tip, F::More)], (None, None), &localization);
    assert_eq!((same, open[0].open, open[0].set.as_ref(), &open[0].page), (page, true, "", &more[0].page));
}

#[test]
fn the_tip_order_choice_edits_through_the_hosts_toolbar_path() {
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let order = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap().order.clone().expect("several images offer an order");
    let ToolOption::Choice { items, .. } = &order.option else { panic!("the order is a choice") };
    let pick = s.test_wrap_control(ControlSurface::BrushSettings, items[0].action.clone()).unwrap();
    s.dispatch(pick).unwrap();
    let order = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap().order.clone().unwrap();
    assert!(order.changed, "a dropdown choice reaches the brush");
}

#[test]
fn opening_more_keeps_a_section_open_for_the_session() {
    use crate::{BrushSettingsAction as A, BrushSettingsFold as F, BrushSettingsSection as S};
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::BrushSettings { action: A::More { section: S::Tip, fold: F::More } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: A::Section { section: S::Stroke } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: A::Section { section: S::Tip } }).unwrap();
    assert_eq!(s.brush_settings.as_ref().unwrap().more, [(S::Tip, F::More)]);
    s.dispatch(UiAction::BrushSettings { action: A::Close }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: A::Open }).unwrap();
    assert!(s.brush_settings.as_ref().unwrap().more.is_empty(), "opened lines are not saved");
}

#[test]
fn opening_more_closes_when_the_selected_brush_changes() {
    use crate::{BrushSettingsAction as A, BrushSettingsFold as F, BrushSettingsSection as S};
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    s.dispatch(UiAction::BrushSettings { action: A::Section { section: S::Tip } }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().more.iter().all(|more| !more.open));
    s.dispatch(UiAction::BrushSettings { action: A::More { section: S::Tip, fold: F::More } }).unwrap();
    assert_eq!(s.brush_settings.as_ref().unwrap().more, [(S::Tip, F::More)]);
    assert!(s.state.brush_settings.as_ref().unwrap().more.iter().any(|more| more.open));

    s.dispatch(UiAction::BrushSettings { action: A::Section { section: S::Stroke } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: A::Section { section: S::Tip } }).unwrap();
    assert_eq!(s.brush_settings.as_ref().unwrap().more, [(S::Tip, F::More)]);
    assert!(s.state.brush_settings.as_ref().unwrap().more.iter().any(|more| more.open));

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    assert!(s.brush_settings.as_ref().unwrap().more.is_empty());
    assert!(s.state.brush_settings.as_ref().unwrap().more.iter().all(|more| !more.open));

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Spray as u32 }).unwrap();
    assert!(s.brush_settings.as_ref().unwrap().more.is_empty());
    assert!(s.state.brush_settings.as_ref().unwrap().more.iter().all(|more| !more.open));

    s.dispatch(UiAction::BrushSettings { action: A::More { section: S::Tip, fold: F::More } }).unwrap();
    assert_eq!(s.brush_settings.as_ref().unwrap().more, [(S::Tip, F::More)]);
    s.dispatch(UiAction::BrushSettings { action: A::Duplicate }).unwrap();
    assert!(s.brush_settings.as_ref().unwrap().more.is_empty());
    assert!(s.state.brush_settings.as_ref().unwrap().more.iter().all(|more| !more.open));
}

fn pad_session(preset: DefaultBrushPreset) -> UiSession<StampRecorder> {
    let mut s = UiSession::blank(StampRecorder::default(), [1000, 1000], Platform::Gtk).unwrap();
    s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
    s
}

fn pad_request(s: &mut UiSession<StampRecorder>) -> layer_render::BrushStampRequest {
    if let Some(&(id, _)) = s.renderer_mut().requests.last() { s.renderer_mut().complete(id, 0); }
    s.brush_pad_stamp(None).unwrap();
    s.renderer_mut().requests.last().unwrap().1.clone()
}

fn swatch_request(s: &mut UiSession<StampRecorder>, id: u32) -> layer_render::BrushStampRequest {
    if let Some(&(last, _)) = s.renderer_mut().requests.last() { s.renderer_mut().complete(last, 0); }
    s.brush_swatch(id, None).unwrap();
    s.renderer_mut().requests.last().unwrap().1.clone()
}

#[test]
fn the_preview_strip_draws_the_library_rows_sample_stroke_across_the_strip() {
    use crate::BrushSettingsAction;
    let mut s = pad_session(DefaultBrushPreset::GPen);
    assert!(s.brush_pad_stamp(None).unwrap().is_none() && s.renderer_mut().requests.is_empty(), "the strip waits for its size");
    assert!(s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [0., 64.], scale: 1., text: Default::default() } }).is_err());
    let shape = |request: &layer_render::BrushStampRequest| {
        let [width, height] = [request.bounds.max.x - request.bounds.min.x, request.bounds.max.y - request.bounds.min.y];
        let widest = request.dabs.iter().map(|dab| dab.radii[0].max(dab.radii[1])).fold(0., f32::max);
        let (first, last) = (request.dabs[0].center, request.dabs[request.dabs.len() - 1].center);
        [widest / height, first.x / width, first.y / height, last.x / width, last.y / height]
    };
    let close = |a: [f32; 5], b: [f32; 5]| (a[0] - b[0]).abs() <= 0.01 * b[0] && a[1..].iter().zip(&b[1..]).all(|(a, b)| (a - b).abs() <= 0.005);
    for preset in [DefaultBrushPreset::GPen, DefaultBrushPreset::Marker] {
        s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [400., 80.], scale: 1., text: Default::default() } }).unwrap();
        let row = swatch_request(&mut s, preset as u32);
        let pad = pad_request(&mut s);
        assert_eq!((pad.bounds, pad.size, pad.dabs.len()), (row.bounds, row.size, row.dabs.len()), "{preset:?}: a 5:1 strip draws on the row's canvas");
        assert!(pad.dabs.iter().zip(&row.dabs).all(|(a, b)| a.center == b.center && a.radii == b.radii), "{preset:?}: the strip draws the row's stroke");

        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() } }).unwrap();
        let strip = pad_request(&mut s);
        assert_eq!((strip.size, strip.bounds.max), ([672, 80], layer_core::Point { x: 2680., y: 320. }), "{preset:?}: the canvas takes the strip's shape at least as finely as a row");
        assert!(close(shape(&strip), shape(&row)), "{preset:?}: the strip stretches the row's stroke: {:?} vs {:?}", shape(&strip), shape(&row));
        for size in [2., 2000.] {
            s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: size }).unwrap();
            assert!(close(shape(&pad_request(&mut s)), shape(&row)), "{preset:?}: size {size} keeps the preview size");
        }
    }

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [700., 64.], scale: 2., text: Default::default() } }).unwrap();
    assert_eq!(pad_request(&mut s).size, [layer_render::MAX_BRUSH_STAMP_SIDE, 94], "a sharp strip stops at the renderer's largest image");

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Hand } }).unwrap();
    assert!(s.brush_pad_stamp(None).unwrap().is_none(), "non-brush tools emit no preview strip");
}

#[test]
fn the_preview_strip_moves_or_flattens_its_full_width_stroke_clear_of_the_strip_text() {
    use crate::BrushSettingsAction;
    let pad_size = |size: [f32; 2], text: [[f32; 4]; 2]| UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size, scale: 1., text } };
    let hits = |request: &layer_render::BrushStampRequest, size: [f32; 2], text: [[f32; 4]; 2]| {
        let unit = size[1] / request.bounds.max.y;
        request.dabs.iter().filter(|dab| {
            let b = dab.bounds();
            text.iter().any(|[x, y, w, h]| b.min.x * unit < x + w + 1.9 && b.max.x * unit > x - 1.9 && b.min.y * unit < y + h + 1.9 && b.max.y * unit > y - 1.9)
        }).count()
    };
    let widest = |request: &layer_render::BrushStampRequest| request.dabs.iter().map(|dab| dab.radii[0].max(dab.radii[1])).fold(0., f32::max);
    let ends = |request: &layer_render::BrushStampRequest| [request.dabs[0].center.x, request.dabs[request.dabs.len() - 1].center.x].map(|x| x / request.bounds.max.x);
    for (preset, size, toggle, flattened) in [
        (DefaultBrushPreset::GPen, [400., 64.], 250., false),
        (DefaultBrushPreset::WatercolorWash, [300., 54.], 190., true),
    ] {
        let text = [[11., 6., 150., 16.], [size[0] - 11. - toggle, size[1] - 22., toggle, 16.]];
        let mut s = pad_session(preset);
        s.dispatch(pad_size(size, Default::default())).unwrap();
        let open = pad_request(&mut s);
        s.dispatch(pad_size(size, text)).unwrap();
        let clear = pad_request(&mut s);
        assert!(hits(&open, size, text) > 0, "{preset:?}: the row's stroke runs into the text in a {size:?} strip");
        assert_eq!(hits(&clear, size, text), 0, "{preset:?}: the strip's stroke stays clear of the text in a {size:?} strip");
        assert!(ends(&clear).iter().zip(ends(&open)).all(|(a, b)| (a - b).abs() < 0.01), "{preset:?}: the stroke keeps its width: {:?} vs {:?}", ends(&clear), ends(&open));
        assert_eq!(widest(&clear) < 0.9 * widest(&open), flattened, "{preset:?}: tip {} vs {}", widest(&clear), widest(&open));
    }
}

#[test]
fn a_second_tip_on_dry_paint_keeps_the_coverage_strip() {
    use crate::BrushSettingsAction;
    use crate::tool_settings::{SECOND_MODE_MASK, SECOND_MODE_OFF, SECOND_MODE_WASH};
    let preset = DefaultBrushPreset::ALL.into_iter()
        .find(|&preset| {
            let brush = crate::tools::defaults(crate::tools::preset(preset as u32).unwrap());
            brush.is_stamp() && !brush.wet_mix.is_active() && crate::tool_settings::paints_color_for(preset as u32, &brush)
        })
        .expect("a dry stamp that paints colour");
    let mut s = pad_session(preset);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() } }).unwrap();
    assert!(pad_request(&mut s).colored_ground.is_none(), "a dry stamp keeps its coverage strip");
    s.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(SECOND_MODE_MASK) }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SelectTipImage { target: crate::TipTarget::Second, asset: layer_core::LEAF_TIP_ASSET.into() } }).unwrap();
    for mode in [SECOND_MODE_MASK, SECOND_MODE_WASH, SECOND_MODE_OFF] {
        s.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(mode) }).unwrap();
        assert!(pad_request(&mut s).colored_ground.is_none(), "{mode:?}");
        assert!(!s.state.brush_settings.as_ref().unwrap().pad_ground, "{mode:?}: dry paint lays no ground");
        assert!(!s.state.brush_settings.as_ref().unwrap().pad_in_color, "{mode:?}: only a colour pad shows its own colours");
    }
}

#[test]
fn a_wet_preview_strip_lays_the_switch_track_shade_and_follows_theme_switches() {
    use crate::BrushSettingsAction;
    let preset = DefaultBrushPreset::ALL.into_iter()
        .find(|&preset| {
            let brush = crate::tools::defaults(crate::tools::preset(preset as u32).unwrap());
            brush.mixes_stamp_paint() && crate::tool_settings::paints_color_for(preset as u32, &brush)
        })
        .expect("a stamp that mixes wet paint");
    let mut s = pad_session(preset);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() } }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().pad_ground, "the strip shows its ground under wet paint");
    for (theme, ground) in [(crate::Theme::Light, [0., 0., 0., 0.12]), (crate::Theme::Dark, [0.15; 4]), (crate::Theme::Light, [0., 0., 0., 0.12])] {
        s.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        let laid = pad_request(&mut s).colored_ground.expect("a ground under wet paint");
        assert!(laid.iter().zip(ground).all(|(a, b)| (a - b).abs() < 1e-6), "{theme:?}: {laid:?}");
    }
    for (blend, transparency, wants_ground) in [
        (layer_core::BrushBlendMode::Multiply, layer_core::WetTransparency::Fill, false),
        (layer_core::BrushBlendMode::Behind, layer_core::WetTransparency::Fill, true),
        (layer_core::BrushBlendMode::Multiply, layer_core::WetTransparency::Smear, true),
    ] {
        s.dispatch(UiAction::SetToolSetting { id: "blend_mode".into(), value: f32::from(blend as u8) }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "wet_transparency".into(), value: f32::from(transparency as u8) }).unwrap();
        assert_eq!(pad_request(&mut s).colored_ground.is_some(), wants_ground, "{blend:?} {transparency:?}");
        let view = s.state.brush_settings.as_ref().unwrap();
        assert_eq!((view.pad_ground, view.pad_in_color), (wants_ground, wants_ground), "{blend:?} {transparency:?}");
    }
}

#[test]
fn colored_tip_previews_use_color_pad_load_both_inks_and_key_on_blend_space() {
    use layer_core::tip_masks::{PictureKind, TipPicture};
    use layer_core::PictureColor;

    let mut s = pad_session(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() } }).unwrap();
    let pic = TipPicture {
        kind: PictureKind::GrayAlpha,
        width: 8,
        height: 8,
        pixels: [128u8, 255].repeat(64),
    };
    let id = pic.identity();
    let asset = layer_core::tip_masks::tip_asset_id(&id);
    s.tip_picture_loaded(&id, pic.kind, pic.width, pic.height, pic.pixels.clone().into()).unwrap();
    assert_eq!(s.papers.tip_pixels(&id).map(|(k, w, h, _)| (k, w, h)), Some((PictureKind::GrayAlpha, 8, 8)));

    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Duplicate }).unwrap();
    let own = s.state.brush.preset;
    let saved = crate::brush_settings::SavedBrushTip::Images {
        weights: Vec::new(),
        assets: vec![asset],
        order: layer_core::BrushTipOrder::Repeat,
        colors: vec![Some(PictureColor::SecondColor)],
        slot_ids: vec![Some("s0".into())],
    };
    s.try_mutate_session(|m| m.tools.set_tip(own, crate::TipTarget::Primary, saved)).unwrap();
    s.dispatch(UiAction::SelectBrush { id: own }).unwrap();

    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.pad_in_color && !view.pad_ground);
    let pad = pad_request(&mut s);
    assert!(pad.colored_ground.is_none() && pad.style.has_active_tip_colors());
    let swatch = swatch_request(&mut s, own);
    assert!(swatch.style.has_active_two_ink_tip());
    assert_eq!(swatch.style.blend_space, s.engine.document().composition().blend);
    let key_before = s.preview_key();
    let next_blend = if s.engine.document().composition().blend == layer_core::BlendSpace::Linear {
        layer_core::BlendSpace::Perceptual
    } else {
        layer_core::BlendSpace::Linear
    };
    s.set_blend_space(next_blend).unwrap();
    assert_ne!(s.preview_key(), key_before);
}

#[test]
fn preview_without_wet_mix_keeps_dormant_colors_off_and_swatch_generation_tracks_inks_and_spaces() {
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::tip_masks::{PictureKind, TipPicture};
    use layer_core::{BlendSpace, PictureColor, StrokePreviewParams};

    let mut s = pad_session(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::BrushSettings {
        action: crate::BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() },
    }).unwrap();
    let tip_a = TipPicture { kind: PictureKind::Rgba, width: 8, height: 8, pixels: [220u8, 20, 20, 255].repeat(64) };
    let tip_b = TipPicture { kind: PictureKind::GrayAlpha, width: 8, height: 8, pixels: [128u8, 255].repeat(64) };
    let (id_a, id_b) = (tip_a.identity(), tip_b.identity());
    let (asset_a, asset_b) = (layer_core::tip_masks::tip_asset_id(&id_a), layer_core::tip_masks::tip_asset_id(&id_b));
    s.tip_picture_loaded(&id_a, tip_a.kind, tip_a.width, tip_a.height, tip_a.pixels.clone().into()).unwrap();
    s.tip_picture_loaded(&id_b, tip_b.kind, tip_b.width, tip_b.height, tip_b.pixels.clone().into()).unwrap();
    let strip = TipPicture { kind: PictureKind::GrayAlpha, width: 8, height: 8, pixels: [96u8, 255].repeat(64) };
    let strip_id = strip.identity();
    let strip_asset = layer_core::paper::paper_asset_id(&strip_id);
    s.texture_picture_loaded(&strip_id, strip.kind, strip.width, strip.height, strip.pixels.clone().into()).unwrap();

    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Duplicate }).unwrap();
    let own = s.state.brush.preset;
    let saved_tip = |asset: &str, color: PictureColor| crate::brush_settings::SavedBrushTip::Images {
        assets: vec![asset.into()],
        order: layer_core::BrushTipOrder::Repeat,
        weights: Vec::new(),
        colors: vec![Some(color)],
        slot_ids: vec![Some("s0".into())],
    };

    s.try_mutate_session(|m| {
        m.tools.set_tip(own, crate::TipTarget::Primary, saved_tip(&asset_a, PictureColor::Picture))?;
        if let Some(b) = m.tools.brushes.get_mut(&own) {
            b.settings.insert(crate::brush_previews::PREVIEW_WET_MIX.into(), 0.0);
        }
        Ok(())
    }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: own }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "pull".into(), value: 0.6 }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(!view.pad_ground && !view.pad_in_color, "wet_mix off keeps mixing brush single-ink in pad");
    let pad = pad_request(&mut s);
    assert!(pad.colored_ground.is_none() && !pad.style.stamp_wet_mix() && !pad.style.has_active_picture_colors());
    let swatch = swatch_request(&mut s, own);
    assert!(swatch.colored_ground.is_none() && !swatch.style.stamp_wet_mix() && !swatch.style.has_active_picture_colors());

    s.try_mutate_session(|m| {
        m.tools.set_tip(own, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTip::Round)?;
        m.tools.set_texture(own, crate::TipTarget::Primary, crate::SavedBrushTexture::Image { asset: strip_asset.clone(), color: Some(PictureColor::SecondColor) })?;
        if let Some(b) = m.tools.brushes.get_mut(&own) {
            b.options = Some(layer_core::BrushOptions {
                preview: Some(StrokePreviewParams { wet_mix: false, ..Default::default() }),
                ..Default::default()
            });
        }
        Ok(())
    }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: own }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "grain_placement".into(), value: f32::from(layer_core::GrainPlacement::FollowsStroke as u8) }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "grain_depth".into(), value: 1.0 }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(!view.pad_ground && !view.pad_in_color);
    let pad = pad_request(&mut s);
    assert!(!pad.style.stamp_wet_mix() && !pad.style.has_active_picture_colors());
    let swatch = swatch_request(&mut s, own);
    assert!(!swatch.style.stamp_wet_mix() && !swatch.style.has_active_picture_colors());

    s.try_mutate_session(|m| {
        if let Some(b) = m.tools.brushes.get_mut(&own) {
            b.options = None;
            b.settings.insert(crate::brush_previews::PREVIEW_WET_MIX.into(), 1.0);
        }
        Ok(())
    }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: own }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.pad_ground && view.pad_in_color);
    assert!(!pad_request(&mut s).style.has_active_picture_colors());

    let red = RgbColor::new(RgbSpace::Srgb, [0.9, 0.1, 0.1, 1.0]).unwrap();
    let blue = RgbColor::new(RgbSpace::Srgb, [0.1, 0.2, 0.9, 1.0]).unwrap();
    let green = RgbColor::new(RgbSpace::Srgb, [0.1, 0.85, 0.2, 1.0]).unwrap();
    s.dispatch(UiAction::Color { action: crate::ColorAction::SetSlot { slot: crate::ColorSlot::Foreground, color: red } }).unwrap();
    s.dispatch(UiAction::Color { action: crate::ColorAction::SetSlot { slot: crate::ColorSlot::Background, color: blue } }).unwrap();

    s.dispatch(UiAction::SetToolSetting { id: "pull".into(), value: 0.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "dilution".into(), value: 0.0 }).unwrap();
    s.try_mutate_session(|m| {
        m.tools.set_texture(own, crate::TipTarget::Primary, crate::SavedBrushTexture::Off)?;
        m.tools.set_tip(own, crate::TipTarget::Primary, saved_tip(&asset_b, PictureColor::SecondColor))?;
        Ok(())
    }).unwrap();
    for stamp_mode in [false, true] {
        s.try_mutate_session(|m| {
            if let Some(b) = m.tools.brushes.get_mut(&own) {
                b.options = Some(layer_core::BrushOptions {
                    preview: Some(StrokePreviewParams { stamp: stamp_mode, wet_mix: false, ..Default::default() }),
                    ..Default::default()
                });
            }
            Ok(())
        }).unwrap();
        let req = swatch_request(&mut s, own);
        let expected_fg = red.linear_in(RgbSpace::Srgb).unwrap();
        let expected_bg = blue.linear_in(RgbSpace::Srgb).unwrap();
        assert!(req.dabs.iter().all(|d| (d.color_rgba_linear[0] - expected_fg[0]).abs() < 1e-4 && d.color_rgba_linear[1] < 0.05),
            "stamp={stamp_mode}: authored colored preview must keep real primary ink");
        assert!((req.style.second_color[2] - expected_bg[2]).abs() < 1e-4 && req.style.second_color[0] < 0.05,
            "stamp={stamp_mode}: authored colored preview must keep real secondary ink");
    }

    let publish_snap = |s: &mut UiSession<StampRecorder>| {
        let change = crate::UiChange { revision: s.state.revision, regions: crate::regions::ALL, ..Default::default() };
        crate::UiSnapshot::from_state(&s.state, change, 0).publish_session(s, change, 0)
    };
    let snap0 = publish_snap(&mut s);
    let (plain0, color0) = (snap0.brush_swatch_generation(false), snap0.brush_swatch_generation(true));
    assert_ne!(color0, plain0);

    s.dispatch(UiAction::Color { action: crate::ColorAction::SetSlot { slot: crate::ColorSlot::Background, color: green } }).unwrap();
    let snap_bg = publish_snap(&mut s);
    assert_eq!(snap_bg.brush_swatch_generation(false), plain0, "plain swatch ignores second ink");
    let color_bg = snap_bg.brush_swatch_generation(true);
    assert_ne!(color_bg, color0, "colored swatch generation tracks second ink");

    s.dispatch(UiAction::Color { action: crate::ColorAction::SetSlot { slot: crate::ColorSlot::Foreground, color: blue } }).unwrap();
    let snap_fg = publish_snap(&mut s);
    let color_fg = snap_fg.brush_swatch_generation(true);
    assert_ne!(color_fg, color_bg, "colored swatch generation tracks primary ink");

    let next_blend = if s.engine.document().composition().blend == BlendSpace::Linear { BlendSpace::Perceptual } else { BlendSpace::Linear };
    s.set_blend_space(next_blend).unwrap();
    let snap_blend = publish_snap(&mut s);
    let color_blend = snap_blend.brush_swatch_generation(true);
    assert_ne!(color_blend, color_fg, "colored swatch generation tracks blend space");

    let mut p3_doc = s.engine.document().clone();
    p3_doc.artwork.compositions.get_mut(p3_doc.artwork.root).unwrap().color.space = RgbSpace::DisplayP3;
    let p3_color = p3_doc.composition().color;
    let mut p3 = UiSession::new(Recorder { color: p3_color, ..Default::default() }, p3_doc, [1200, 900], Platform::Gtk).unwrap();
    p3.state.colors = s.state.colors.clone();
    p3.set_blend_space(next_blend).unwrap();
    let p3_change = crate::UiChange { revision: p3.state.revision, regions: crate::regions::ALL, ..Default::default() };
    let snap_space = crate::UiSnapshot::from_state(&p3.state, p3_change, 0).publish_session(&mut p3, p3_change, 0);
    assert_ne!(snap_space.brush_swatch_generation(true), color_blend, "colored swatch generation tracks working space");
}

#[test]
fn a_dense_preview_strip_stays_within_the_dab_budget() {
    use crate::BrushSettingsAction;
    let mut s = pad_session(DefaultBrushPreset::WatercolorWash);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() } }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.01 }).unwrap();
    let request = pad_request(&mut s);
    assert!(!request.dabs.is_empty() && request.dabs.len() <= layer_render::MAX_BRUSH_PAD_DABS);
}

#[test]
fn the_liquify_pad_follows_the_stroke() {
    let mut s = pad_session(DefaultBrushPreset::LiquifyPush);
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() } }).unwrap();
    let request = pad_request(&mut s);
    let scale = 536. / request.bounds.max.x;
    let xs = request.dabs.iter().map(|dab| dab.center.x * scale).collect::<Vec<_>>();
    let span = xs.iter().copied().fold(f32::MIN, f32::max) - xs.iter().copied().fold(f32::MAX, f32::min);
    assert!(span > 0.7 * 536., "the liquify strip sweeps the sample stroke, not one footprint: {span}");
}

#[test]
fn editor_controls_color_section_more_flags_and_tool_panel_items_work_end_to_end() {
    use crate::{BrushSettingsAction, BrushSettingsSection, PenInput};
    let mut s = open_brush_settings(DefaultBrushPreset::Bright);
    let pb = DefaultBrushPreset::Bright as u32;
    let view = s.state.brush_settings.clone().unwrap();

    assert!(view.group(BrushSettingsSection::Tip).unwrap().rows.iter().any(|r| r.setting.id == "roundness" && r.basic && r.in_use));
    assert!(view.group(BrushSettingsSection::Tip).unwrap().rows.iter().any(|r| r.setting.id == "flip_x" && !r.basic && !r.in_use));
    assert!(view.group(BrushSettingsSection::Tip).unwrap().choices.iter().any(|c| matches!(c.option, ToolOption::Choice { id: "angle_follow", .. }) && c.basic && c.in_use));
    assert!(view.group(BrushSettingsSection::Tip).unwrap().choices.iter().any(|c| matches!(c.option, ToolOption::Choice { id: "squash_direction", .. })));

    let stroke = view.group(BrushSettingsSection::Stroke).unwrap();
    for id in ["count", "count_jitter", "scatter_along", "scatter_across", "scatter_bias", "spacing_jitter", "timed_emission"] {
        assert!(stroke.rows.iter().any(|r| r.setting.id == id), "Stroke missing {id}");
    }
    assert!(stroke.choices.iter().any(|c| matches!(c.option, ToolOption::Checklist { id: "scatter_radial", .. }) && !c.basic && !c.in_use));

    let color_group = view.group(BrushSettingsSection::Color).unwrap();
    assert!(color_group.choices.iter().any(|c| c.id() == Some("secondary_color_source") && c.basic));
    assert!(color_group.colors.is_empty());
    assert_eq!(color_group.rows.len(), 12);

    assert!(s.state.tool_panel_settings().any(|t| t.id == "smoothing_strength"));
    let size_panel = s.state.tool_panel_settings().find(|t| t.id == "size").unwrap();
    assert_eq!(size_panel.details.inputs, [PenInput::Pressure, PenInput::Tilt, PenInput::StrokeRandom]);
    assert_eq!(size_panel.details.pen_tooltip.as_ref(), "Pressure, Tilt, Stroke random");

    let subtool_changed = |s: &UiSession<Recorder>| s.state.tool_set.subtools.iter().find(|i| i.selected).unwrap().changed;
    assert!(!subtool_changed(&s));

    s.dispatch(UiAction::SetToolSetting { id: "secondary_color_source".into(), value: 1.0 }).unwrap();
    let color_group = s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Color).unwrap();
    assert_eq!(color_group.colors.len(), 1);
    assert_eq!(color_group.colors[0].id, "secondary_color");
    assert!(!color_group.colors[0].changed);

    let teal = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.7, 0.65, 1.0]).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetColor { id: "secondary_color".into(), color: teal } }).unwrap();
    assert!(subtool_changed(&s));
    let cg = s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Color).unwrap();
    assert!(cg.changed && cg.colors[0].changed && cg.colors[0].in_use);
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 2);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetColor { id: "secondary_color".into(), color: teal } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert!(!s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Color).unwrap().colors[0].changed);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Color).unwrap().colors[0].changed);

    let saved = s.editing_state();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(saved).unwrap();
    restored.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    assert_eq!(
        restored.engine.configured_brush().color_dynamics.secondary_color_rgba_linear,
        s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear
    );

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "secondary_color".into() } }).unwrap();
    s.dispatch(UiAction::ResetToolSetting { id: "secondary_color_source".into() }).unwrap();
    assert!(!subtool_changed(&s));

    s.dispatch(UiAction::SetToolSetting { id: "angle_follow".into(), value: 0.0 }).unwrap();
    assert_eq!(s.engine.configured_brush().shape.follow_direction, 0.0);
    assert!(!s.engine.configured_brush().mappings.iter().any(|m| m.sensor == layer_core::BrushSensor::Direction && m.target == layer_core::BrushTarget::Rotation));
    s.dispatch(UiAction::SetToolSetting { id: "angle_follow".into(), value: 2.0 }).unwrap();
    assert_eq!(s.engine.configured_brush().shape.follow_tilt, 1.0);
    s.dispatch(UiAction::SetToolSetting { id: "flip_x".into(), value: 0.5 }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Tip).unwrap().rows.iter().find(|r| r.setting.id == "flip_x").unwrap().in_use);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "density".into() } }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().shown.iter().flat_map(|g| &g.rows).any(|r| r.setting.id == "count"));

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Eraser as u32 }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Color).is_none());

    for platform in [Platform::Windows, Platform::Mac, Platform::Ios] {
        let mut host = session(platform);
        host.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
        assert!(host.state.tool_settings.iter().any(|t| tool_settings::editor_only(t.id)), "{platform:?} offers editor-only controls in Brush Settings");
    }
}

#[test]
fn pen_section_curves_bindings_and_additive_dynamics_work_and_persist() {
    use crate::{BrushSettingsAction, BrushSettingsSection, ContactPhase, CurveEditorAction, CurveEditorTarget, PenInput};
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let spray = DefaultBrushPreset::Spray as u32;
    let view = s.state.brush_settings.clone().unwrap();

    assert!(view.group(BrushSettingsSection::Pen).is_some());
    assert!(!view.pen.note.is_empty());
    assert!(!view.pen.add_setting_label.is_empty());
    assert!(!view.pen.more_inputs_label.is_empty());
    assert_eq!(view.pen.active.iter().map(|i| i.input).collect::<Vec<_>>(), [PenInput::Pressure]);
    assert_eq!(
        view.pen.unused.iter().map(|i| i.input).collect::<Vec<_>>(),
        [PenInput::Tilt, PenInput::Twist, PenInput::Speed, PenInput::Direction, PenInput::Random, PenInput::Fade, PenInput::StrokeRandom, PenInput::Distance]
    );

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::OpenPenInput { input: PenInput::Fade } }).unwrap();
    assert_eq!(
        s.state.brush_settings.as_ref().unwrap().pen.active.iter().map(|i| i.input).collect::<Vec<_>>(),
        [PenInput::Pressure, PenInput::Fade]
    );

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::AddPenBinding { setting: "stamp_hue_jitter".into(), input: PenInput::Fade } }).unwrap();
    assert!(s.engine.configured_brush().path.fade_steps > 0, "adding Fade initializes fade_steps");
    let hue_mapping = s.engine.configured_brush().mappings.iter()
        .find(|m| m.target == layer_core::BrushTarget::Hue && m.sensor == layer_core::BrushSensor::FadeSteps)
        .cloned().expect("additive hue mapping");
    assert_eq!(hue_mapping.combine, layer_core::BrushCombine::Add);
    assert!((hue_mapping.output_scale - 0.5).abs() < 1e-5);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetPenAmount { setting: "stamp_hue_jitter".into(), input: PenInput::Fade, amount: 0.8 } }).unwrap();
    let hue_mapping = s.engine.configured_brush().mappings.iter()
        .find(|m| m.target == layer_core::BrushTarget::Hue && m.sensor == layer_core::BrushSensor::FadeSteps)
        .cloned().unwrap();
    assert!((hue_mapping.output_scale - 0.8).abs() < 1e-5);

    let custom_curve = vec![[0.0, 0.0], [0.5, 0.9], [1.0, 1.0]];
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetPenCurve { key: PenInput::Pressure.into(), points: custom_curve.clone() } }).unwrap();
    let pressure_mapping = s.engine.configured_brush().mappings.iter()
        .find(|m| m.sensor == layer_core::BrushSensor::Pressure)
        .cloned().unwrap();
    assert!(pressure_mapping.curve.sample(0.5) > 0.8, "compiled curve shapes BrushMapping: {}", pressure_mapping.curve.sample(0.5));
    let pen_pressure = s.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap();
    assert!(pen_pressure.curve_changed && pen_pressure.curve.modified && pen_pressure.curve.points == custom_curve);

    let epoch = pen_pressure.curve.controls.epoch;
    s.dispatch(UiAction::CurveEditor {
        target: CurveEditorTarget::BrushInput { key: PenInput::Pressure.into() },
        action: CurveEditorAction::Contact { epoch, phase: ContactPhase::Down, point: [50.0, 20.0], extent: [100.0, 100.0], pick_radius: None, contact: None },
    }).unwrap();
    s.dispatch(UiAction::CurveEditor {
        target: CurveEditorTarget::BrushInput { key: PenInput::Pressure.into() },
        action: CurveEditorAction::Contact { epoch, phase: ContactPhase::Cancel, point: [50.0, 20.0], extent: [100.0, 100.0], pick_radius: None, contact: None },
    }).unwrap();
    s.dispatch(UiAction::CurveEditor {
        target: CurveEditorTarget::BrushInput { key: PenInput::Pressure.into() },
        action: CurveEditorAction::Reset,
    }).unwrap();
    assert!(!s.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap().curve_changed);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap().curve_changed);

    let saved = s.editing_state();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(saved).unwrap();
    restored.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    let restored_mapping = restored.engine.configured_brush().mappings.iter()
        .find(|m| m.sensor == layer_core::BrushSensor::Pressure).cloned().unwrap();
    assert!(restored_mapping.curve.sample(0.5) > 0.7);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::RemovePenBinding { setting: "stamp_hue_jitter".into(), input: PenInput::Fade } }).unwrap();
    assert!(s.engine.configured_brush().mappings.iter().all(|m| !(m.target == layer_core::BrushTarget::Hue && m.sensor == layer_core::BrushSensor::FadeSteps)));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "tilt".into() } }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().shown.iter().any(|g| g.section == BrushSettingsSection::Pen));
}

#[test]
fn a_brush_that_draws_a_line_offers_distance_and_saves_an_old_fade_as_one() {
    use crate::{BrushSettingsAction, PenInput};
    let offers = |s: &UiSession<Recorder>, input: PenInput| {
        let view = s.state.brush_settings.as_ref().unwrap();
        let listed = view.pen.active.iter().map(|pen| pen.input).chain(view.pen.unused.iter().map(|pen| pen.input)).any(|listed| listed == input);
        let size = view.row("size").unwrap().setting.details.dynamics.iter().find(|dynamic| dynamic.input == input).map(|dynamic| dynamic.setting.value);
        assert_eq!(listed, size.is_some());
        size
    };
    let has_steps = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().row("fade_steps").is_some();
    let mut s = open_brush_settings(DefaultBrushPreset::GPen);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let own = s.state.brush.preset;
    assert_eq!((offers(&s, PenInput::Fade), offers(&s, PenInput::Distance), has_steps(&s)), (None, Some(0.0), false));
    s.dispatch(UiAction::SetToolSetting { id: "size@fade".into(), value: 0.5 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "fade_steps".into(), value: 40.0 }).unwrap();
    assert_eq!((offers(&s, PenInput::Fade), offers(&s, PenInput::Distance), has_steps(&s)), (Some(0.5), Some(0.0), true));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::UpdateDefault }).unwrap();
    assert_eq!((offers(&s, PenInput::Fade), offers(&s, PenInput::Distance), has_steps(&s)), (None, Some(0.5), false));
    let mut opened = open_brush_settings(DefaultBrushPreset::Spray);
    opened.restore_editing(s.editing_state()).unwrap();
    opened.dispatch(UiAction::SelectBrush { id: own }).unwrap();
    assert_eq!((offers(&opened, PenInput::Fade), offers(&opened, PenInput::Distance), has_steps(&opened)), (None, Some(0.5), false));
}

#[test]
fn tip_well_round_image_images_import_undo_reset_and_save_work_end_to_end() {
    use crate::{BrushSettingsAction, BrushSettingsSection, BrushTipOrder, BrushTipShape, HostRequestKind};
    use crate::paper_library::{PaperEntry, PaperRequest};

    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let pb = DefaultBrushPreset::Paintbrush as u32;
    let tip = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().expect("stamp brush has tip well");
    assert_eq!(tip.shape, BrushTipShape::Round);
    assert!(tip.pictures.is_none() && tip.order.is_none() && !tip.changed);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetTipShape { target: crate::TipTarget::Primary, shape: BrushTipShape::Image } }).unwrap();
    let tip = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap();
    assert_eq!(tip.shape, BrushTipShape::Image);
    assert!(tip.changed);
    assert!(s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Tip).unwrap().changed);
    assert_eq!(tip.pictures.as_ref().unwrap().tiles.len(), crate::BrushPicturesView::CLOSED_PICTURES);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Pictures { library: crate::BrushPictureLibrary::Tip } }).unwrap();
    let tip = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap();
    let tiles = &tip.pictures.as_ref().unwrap().tiles;
    assert_eq!(tiles.len(), layer_core::tip_masks::BUILTIN_TIPS.len());
    for tile in tiles {
        let preview = s.tip_preview(&tile.id).expect("built-in preview");
        assert_eq!(preview.len(), (tile.preview_side * tile.preview_side) as usize);
        assert!(std::ptr::eq(&*preview, layer_core::tip_masks::builtin_tip_preview(&tile.id).unwrap()), "{} is lent, not copied", tile.id);
    }
    assert_eq!(s.engine.configured_brush().tip, layer_core::BrushTip::Mask(layer_core::AssetId::from(layer_core::ROUGH_BLOB_TIP_ASSET)));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SelectTipImage { target: crate::TipTarget::Primary, asset: layer_core::SPLATTER_TIP_ASSET.into() } }).unwrap();
    assert_eq!(s.engine.configured_brush().tip, layer_core::BrushTip::Mask(layer_core::AssetId::from(layer_core::SPLATTER_TIP_ASSET)));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetTipShape { target: crate::TipTarget::Primary, shape: BrushTipShape::Images } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ToggleTipImage { target: crate::TipTarget::Primary, asset: layer_core::LEAF_TIP_ASSET.into() } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetTipOrder { target: crate::TipTarget::Primary, order: BrushTipOrder::Reverse } }).unwrap();
    let tip = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap();
    assert_eq!(tip.shape, BrushTipShape::Images);
    assert!(tip.order.as_ref().is_some_and(|o| o.changed));
    let tiles = &tip.pictures.as_ref().unwrap().tiles;
    let splatter = tiles.iter().find(|t| t.id.as_ref() == layer_core::SPLATTER_TIP_ASSET).unwrap();
    let leaf = tiles.iter().find(|t| t.id.as_ref() == layer_core::LEAF_TIP_ASSET).unwrap();
    assert_eq!(splatter.order_index, Some(0));
    assert_eq!(leaf.order_index, Some(1));
    assert_eq!(
        s.engine.configured_brush().tip,
        layer_core::BrushTip::Masks {
            assets: std::sync::Arc::from([
                layer_core::AssetId::from(layer_core::SPLATTER_TIP_ASSET),
                layer_core::AssetId::from(layer_core::LEAF_TIP_ASSET),
            ]),
            order: BrushTipOrder::Reverse,
        }
    );

    s.dispatch(UiAction::ResetToolSetting { id: "tip_order".into() }).unwrap();
    assert_eq!(s.engine.configured_brush().tip.order(), BrushTipOrder::Repeat);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert_eq!(s.engine.configured_brush().tip.order(), BrushTipOrder::Reverse);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
    assert_eq!(s.engine.configured_brush().tip.order(), BrushTipOrder::Repeat);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTip { target: crate::TipTarget::Primary } }).unwrap();
    let tip_req = s.state.requests.iter().find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::ImportTip }).then_some(r.id)).expect("ImportTip request");

    let custom_pixels = vec![200u8; 32 * 32];
    let custom_id = layer_core::tip_masks::tip_identity(32, 32, &custom_pixels);
    let custom_preview = layer_core::tip_masks::tip_preview_pixels(32, 32, &custom_pixels);
    let entry = PaperEntry { id: custom_id.clone(), name: "Stamp Leaf".into(), bytes: 512, preview: custom_preview.into() };
    s.tip_imported(Some(tip_req), vec![entry.clone()], &custom_id, (layer_core::tip_masks::PictureKind::Gray, 32, 32, custom_pixels.clone().into())).unwrap();
    s.dispatch(UiAction::CompleteRequest { id: tip_req, error: None }).unwrap();
    let custom_asset = layer_core::tip_masks::tip_asset_id(&custom_id);
    let tip = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap();
    let imported_tile = tip.pictures.as_ref().unwrap().tiles.iter().find(|t| t.id.as_ref() == custom_asset).expect("imported tile in well");
    assert!(imported_tile.imported && imported_tile.selected);
    assert_eq!(imported_tile.order_index, Some(2));
    assert_eq!(s.tip_preview(&imported_tile.id).unwrap().len(), 64 * 64);
    assert!(s.engine.configured_brush().tip.assets().iter().any(|a| a.0.as_ref() == custom_asset));

    let saved = s.editing_state();
    let mut restored = session(Platform::Gtk);
    restored.set_tip_library(vec![entry]).unwrap();
    restored.restore_editing(saved).unwrap();
    restored.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    assert!(restored.state.requests.iter().any(|r| matches!(&r.kind, HostRequestKind::Paper { request: PaperRequest::LoadTip { id } } if id == &custom_id)));
    restored.tip_loaded(&custom_id, 32, 32, custom_pixels.into()).unwrap();
    assert!(restored.engine.configured_brush().tip.assets().iter().any(|a| a.0.as_ref() == custom_asset));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "tip".into() } }).unwrap();
    assert_eq!(s.engine.configured_brush().tip, layer_core::BrushTip::AnalyticEllipse);
    assert!(!s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap().changed);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().tip_well.is_none());
}

#[test]
fn brush_type_switches_families_keeps_shared_notifies_dropped_and_persists() {
    use crate::{BrushSettingsAction, BrushTipShape, BrushType};

    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let pb = DefaultBrushPreset::Paintbrush as u32;
    let kind = s.state.brush_settings.as_ref().unwrap().brush_type.as_ref().expect("stamp has brush_type");
    assert_eq!(kind.current, BrushType::Stamp);
    assert_eq!(kind.default, BrushType::Stamp);
    assert!(!kind.changed);
    assert_eq!(kind.options.len(), BrushType::ALL.len() + 1);

    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 84.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "scatter_along".into(), value: 2.0 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetTipShape { target: crate::TipTarget::Primary, shape: BrushTipShape::Image } }).unwrap();

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetType { brush_type: BrushType::DryMedia } }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    let kind = view.brush_type.as_ref().unwrap();
    assert_eq!(kind.current, BrushType::DryMedia);
    assert_eq!(kind.default, BrushType::Stamp);
    assert!(kind.changed);
    assert_eq!(s.engine.configured_brush().diameter, 84.0, "shared size kept across type switch");
    assert!(s.engine.configured_brush().contact.and_then(|c| c.dry).is_some());
    assert!(view.tip_well.is_none());
    let notice = s.state.notice.as_ref().expect("dropped settings notice raised");
    assert!(notice.text.contains("Dry media"), "notice names target type: {}", notice.text);
    assert!(notice.text.contains("Scatter along") || notice.text.contains("Shape"), "notice names dropped settings: {}", notice.text);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert_eq!(s.state.brush_settings.as_ref().unwrap().brush_type.as_ref().unwrap().current, BrushType::Stamp);
    assert!(s.engine.configured_brush().tip.is_mask(), "undo restores prior stamp tip");
    assert!((s.engine.configured_brush().path.jitter_along - 2.0).abs() < 1e-4, "undo restores scatter");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
    assert_eq!(s.state.brush_settings.as_ref().unwrap().brush_type.as_ref().unwrap().current, BrushType::DryMedia);

    let saved = s.editing_state();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(saved).unwrap();
    restored.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    assert_eq!(BrushType::of(restored.engine.configured_brush()), Some(BrushType::DryMedia));
    assert_eq!(restored.engine.configured_brush().diameter, 84.0);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SaveAsNew }).unwrap();
    let own_id = s.state.brush.preset;
    assert_ne!(own_id, pb);
    let own_kind = s.state.brush_settings.as_ref().unwrap().brush_type.as_ref().unwrap();
    assert_eq!(own_kind.current, BrushType::DryMedia);
    assert_eq!(own_kind.default, BrushType::DryMedia);
    assert!(!own_kind.changed);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetType { brush_type: BrushType::Watercolor } }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().brush_type.as_ref().unwrap().changed);
    s.dispatch(UiAction::SetToolSetting { id: "water_load".into(), value: 0.75 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "brush_type".into() } }).unwrap();
    assert_eq!(s.state.brush_settings.as_ref().unwrap().brush_type.as_ref().unwrap().current, BrushType::DryMedia);
    assert!(!s.state.brush_settings.as_ref().unwrap().brush_type.as_ref().unwrap().changed);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::CloneStamp as u32 }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().brush_type.is_none());
}

fn test_stroke_for_brush(brush: &layer_core::BrushSnapshot, with_rest: bool) -> layer_core::Stroke {
    let points = vec![
        layer_core::StrokePoint {
            position: Point { x: 40.0, y: 40.0 },
            pressure: 0.35,
            tilt: [0.55, 0.25],
            twist: 0.2,
            elapsed_micros: 0,
        },
        layer_core::StrokePoint {
            position: Point { x: 140.0, y: 75.0 },
            pressure: 0.85,
            tilt: [0.55, 0.25],
            twist: 1.1,
            elapsed_micros: 20_000,
        },
        layer_core::StrokePoint {
            position: Point { x: 240.0, y: 165.0 },
            pressure: 0.95,
            tilt: [0.55, 0.25],
            twist: 2.0,
            elapsed_micros: 40_000,
        },
        layer_core::StrokePoint {
            position: Point { x: 310.0, y: 260.0 },
            pressure: 0.45,
            tilt: [0.55, 0.25],
            twist: 2.8,
            elapsed_micros: 60_000,
        },
    ];
    let mut stroke = layer_core::Stroke::new(
        layer_core::StrokeId(7),
        layer_core::SourceTarget::Paint(layer_core::PaintHandle::from_index(1)),
        layer_core::StrokeTool::Brush,
        brush.clone(),
        points,
    )
    .expect("valid test stroke");
    stroke.rests = if with_rest { std::sync::Arc::from([(3, 300_000)]) } else { std::sync::Arc::default() };
    stroke.barrel_twist = true;
    stroke
}

fn generate_dabs_for_brush(brush: &layer_core::BrushSnapshot, with_rest: bool) -> Vec<layer_render::Dab> {
    let stroke = test_stroke_for_brush(brush, with_rest);
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, layer_core::color::RgbSpace::Srgb, &mut dabs);
    dabs
}

fn generate_slow_dabs(brush: &layer_core::BrushSnapshot) -> Vec<layer_render::Dab> {
    let mut stroke = test_stroke_for_brush(brush, false);
    stroke.points = stroke.points.iter().map(|point| layer_core::StrokePoint { elapsed_micros: point.elapsed_micros * 100, ..*point }).collect();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, layer_core::color::RgbSpace::Srgb, &mut dabs);
    dabs
}

fn generate_corner_dabs(brush: &layer_core::BrushSnapshot) -> Vec<layer_render::Dab> {
    let mut pts = Vec::new();
    for i in 0..=40 {
        pts.push(layer_core::StrokePoint {
            position: Point { x: 40.0 + i as f32 * 4.0, y: 260.0 - i as f32 * 2.0 },
            pressure: 0.9, tilt: [0.0; 2], twist: 0.0, elapsed_micros: i * 4_000,
        });
    }
    for i in 1..=40 {
        pts.push(layer_core::StrokePoint {
            position: Point { x: 200.0 - i as f32 * 4.0, y: 180.0 - i as f32 * 2.0 },
            pressure: 0.9, tilt: [0.0; 2], twist: 0.0, elapsed_micros: (40 + i) * 4_000,
        });
    }
    let stroke = layer_core::Stroke::new(
        layer_core::StrokeId(7), layer_core::SourceTarget::Paint(layer_core::PaintHandle::from_index(1)),
        layer_core::StrokeTool::Brush, brush.clone(), pts,
    ).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, layer_core::color::RgbSpace::Srgb, &mut dabs);
    dabs
}

fn style_only_setting(id: &str) -> bool {
    matches!(
        id,
        "opacity"
            | "wet_edge"
            | "burnt_edge"
            | "blend_mode"
            | "overlap"
            | "anti_aliasing"
            | "alpha_threshold"
            | "grain_scale"
            | "edge_roughness"
            | "edge_size"
            | "streak_count"
            | "watercolor_ridge"
            | "point_softness"
            | "grain_rotation"
            | "grain_brightness"
            | "grain_contrast"
            | "grain_grows"
            | "grain_turns"
            | "grain_placement"
            | "grain_mode"
            | "grain_invert"
            | "grain_new_position"
            | "grain_keep_size"
            | "grain_repeat_length"
            | "grain_paper_tooth"
            | "grain_start_at_stroke_start"
            | "grain_repeat_across"
            | "material_hardness"
            | "paint"
            | "dilution"
            | "over_paint"
            | "charge"
            | "attack"
            | "charge_depletion"
            | "blur"
            | "wetness_jitter"
            | "average_pickup"
            | "persistence"
            | "pressure_refill"
            | "color_mixing"
            | "wet_transparency"
            | "mix_as_one"
            | "second_strength"
            | "spread"
            | "streaks"
            | "sharpness"
            | "texture_kept"
            | "blend_lightness"
            | "grit"
            | "stretch"
            | "blend_rate"
            | "grain_contact_gain"
            | "grain_contact_contrast"
            | "grain_contact_rim_relief"
            | "grain_contact_rim_fade"
            | "swirl"
            | "edge_keeping"
            | "detail"
            | "detail_size"
            | "cell_size"
            | "dither_cell_size"
            | "scatter_cell_size"
            | "swirl_size"
            | "watercolor_tip"
            | "watercolor_character_scale"
            | "watercolor_capacity"
            | "watercolor_pull_scale"
            | "water_load"
            | "straight_edge"
            | "point_corner"
            | "point_shift"
            | "blend_kind"
            | "liquify_mode"
            | "streak_fineness"
            | "blend_lift"
            | "blend_pressure"
            | "blend_contact_softness"
            | "blend_rim"
            | "edge_scale_px"
            | "streak_strength"
            | "paper_pressure"
            | "ink_depletion"
    )
}

fn pick_distinct_numeric(current: f32, numeric: &crate::NumericControl) -> f32 {
    let min = numeric.min as f32;
    let max = numeric.max as f32;
    let soft_max = numeric.soft_max as f32;
    let candidates = [
        (min + (soft_max - min) * 0.7).clamp(min, max),
        (min + (soft_max - min) * 0.25).clamp(min, max),
        soft_max.clamp(min, max),
        max,
        min,
    ];
    for raw in candidates {
        let value = if numeric.resolution >= 1.0 {
            raw.round().clamp(min, max)
        } else {
            raw
        };
        if (value - current).abs() > 1e-3 {
            return value;
        }
    }
    panic!("no distinct numeric candidate for current={current} range=[{min}, {max}]");
}

#[test]
fn a_brush_changed_to_another_type_takes_that_types_blending() {
    for preset in DefaultBrushPreset::ALL {
        let brush = crate::tools::defaults(preset);
        for to in crate::BrushType::ALL.into_iter().filter(|to| crate::BrushType::of(&brush).is_some_and(|from| from != *to)) {
            let (own, changed) = (crate::tools::defaults(to.template_preset()).rendering, crate::brush_settings::rebase_brush_for_type(&brush, to).rendering);
            assert_eq!((changed.blend_mode, changed.accumulation), (own.blend_mode, own.accumulation), "{preset:?} to {to:?}");
        }
    }
    for (id, value, kept) in [("blend_mode", layer_core::BrushBlendMode::Behind as u8, true),
        ("overlap", layer_core::BrushAccumulation::Gradual as u8, false), ("overlap", layer_core::BrushAccumulation::Flow as u8, true)] {
        let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
        s.dispatch(UiAction::SetToolSetting { id: id.into(), value: f32::from(value) }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetType { brush_type: BrushType::Ink } }).unwrap();
        assert_eq!(tool_settings::choice(id).unwrap().value(s.engine.configured_brush()) == value, kept, "{id} {value}");
    }
}

#[test]
fn every_shown_brush_settings_row_changes_engine_output_across_all_presets() {
    use layer_core::DefaultBrushPreset;
    let english = Localizer::shared(UiLanguage::English);

    let mut failures = Vec::new();
    let split = |id| tool_settings::own_setting(id).map_or((crate::TipTarget::Primary, id), |own| (crate::TipTarget::Second, own));
    for preset in DefaultBrushPreset::ALL {
        let s = open_brush_settings(preset);
        let view = s.state.brush_settings.as_ref().unwrap();
        let base_brush = s.engine.configured_brush().clone();
        let stroke_tool = if s.state.brush.tool == Tool::Eraser {
            layer_core::StrokeTool::Eraser
        } else {
            layer_core::StrokeTool::Brush
        };

        let rows: Vec<_> = view.sections.iter().flat_map(|g| &g.rows).filter(|row| row.enabled && !row.only_opens).collect();
        for row in rows {
            let id = row.setting.id;
            if id == "drying_time" {
                let mut drying_session = open_brush_settings(preset);
                let target = pick_distinct_numeric(row.setting.value, &row.setting.numeric);
                drying_session.dispatch(UiAction::SetToolSetting { id: id.into(), value: target }).unwrap();
                let got = drying_session.engine.backend().watercolor_evaporations.last().copied().map(f32::to_bits);
                let want = Some(crate::WatercolorDrying::timed(target).evaporation().to_bits());
                if got != want {
                    failures.push(format!("{preset:?} row {id} ({} -> {target}) did not update watercolor evaporation", row.setting.value));
                }
                continue;
            }
            let mut setup = base_brush.clone();
            setup.color_rgba_linear = [0.75, 0.25, 0.15, 1.0];
            setup.color_dynamics.secondary_color_rgba_linear = [0.1, 0.4, 0.85, 1.0];
            let mut with_rest = false;
            let mut with_corner = false;
            let (tip, own) = split(id);
            let part = |setup| tool_settings::part_mut(setup, tip).unwrap();
            match own {
                "corner_sharpness" => {
                    setup.stabilization.strength = 0.0;
                    with_corner = true;
                }
                "count_jitter" => part(&mut setup).shape.count = 8,
                "scatter_bias" => {
                    let path = &mut part(&mut setup).path;
                    (path.jitter_along, path.jitter_across) = (2.0, 2.0);
                }
                "timed_emission" => {
                    part(&mut setup).taper.mode = layer_core::TaperMode::Off;
                    with_rest = true;
                }
                "fade_steps" => {
                    setup = tool_settings::edit(&setup, "size@fade", 0.8, &english).unwrap();
                    setup.path.fade_steps = 10;
                }
                "grain_depth@random" => {
                    if let Some(grain) = &mut part(&mut setup).grain { grain.depth = grain.depth.max(0.5); }
                }
                "pressure_smoothing" => {
                    setup.diameter = setup.diameter.min(8.0);
                    with_rest = true;
                }
                "taper_start" | "taper_end" => {
                    setup.taper.mode = layer_core::TaperMode::Fixed;
                }
                "taper_pointiness" => {
                    setup.taper.mode = layer_core::TaperMode::Fixed;
                    setup.taper.fixed_widths = [8.0, 8.0];
                }
                "grain_fill_gaps" | "grain_interior_streaks" | "grain_edge_softness" | "grain_paper_tooth" => {
                    if let Some(grain) = &mut part(&mut setup).grain {
                        grain.mode = layer_core::GrainBlendMode::Contact;
                        if grain.placement == layer_core::GrainPlacement::PerStroke {
                            grain.placement = layer_core::GrainPlacement::CanvasFixed;
                        }
                    }
                }
                "grain_texture_width" | "grain_spread_with_pressure" => {
                    if let Some(grain) = &mut part(&mut setup).grain {
                        grain.placement = layer_core::GrainPlacement::FollowsStroke;
                    }
                }
                _ => {}
            }
            let current = tool_settings::value(&setup, id).unwrap_or(row.setting.value);
            let target = match own {
                "fade_steps" => 80.0,
                "timed_emission" => if current > 0.0 { 0.0 } else { 60.0 },
                "distortion" if preset == DefaultBrushPreset::LiquifyCrystals => 0.95,
                "count" => if current <= 1.0 { 4.0 } else { 1.0 },
                _ => pick_distinct_numeric(current, &row.setting.numeric),
            };
            let edited = tool_settings::edit(&setup, id, target, &english)
                .unwrap_or_else(|e| panic!("{preset:?} {id} edit to {target} failed: {e}"));

            let style_row = style_only_setting(own)
                || (id == "watercolor_strength" && setup.execution == layer_core::BrushExecution::Watercolor)
                || (own == "grain_depth" && tool_settings::part(&setup, tip).is_some_and(|part| part.maximum_grain_depth() > 1.))
                || (id == "distortion" && setup.deform.mode == layer_core::LiquifyMode::Crystals)
                || (id == "second_strength" && setup.second_color.is_some());
            if style_row {
                let style_before = layer_render::DabStyle::for_brush(&setup, stroke_tool);
                let style_after = layer_render::DabStyle::for_brush(&edited, stroke_tool);
                if style_before == style_after {
                    failures.push(format!("{preset:?} row {id} ({current} -> {target}) did not change DabStyle"));
                }
            } else {
                let dabs_before = if with_corner { generate_corner_dabs(&setup) } else { generate_dabs_for_brush(&setup, with_rest) };
                let dabs_after = if with_corner { generate_corner_dabs(&edited) } else { generate_dabs_for_brush(&edited, with_rest) };
                if dabs_before == dabs_after {
                    failures.push(format!("{preset:?} row {id} ({current} -> {target}) did not change generated dabs"));
                }
            }
        }

        let choices: Vec<_> = view.sections.iter().flat_map(|g| &g.choices).filter(|choice| choice.enabled).collect();
        for choice in choices {
            let id = choice.id().unwrap();
            let mut setup = base_brush.clone();
            let (tip, own) = split(id);
            let part = |setup| tool_settings::part_mut(setup, tip).unwrap();
            match own {
                "scatter_radial" => {
                    let path = &mut part(&mut setup).path;
                    (path.jitter_along, path.jitter_across) = (2.0, 2.0);
                }
                tool_settings::TAPER => {
                    let taper = &mut part(&mut setup).taper;
                    (taper.fixed_widths, taper.proportional_shares) = ([8.0, 8.0], [0.25, 0.25]);
                }
                tool_settings::SECOND_COLOR_SOURCE => {
                    setup.color_rgba_linear = [0.8, 0.1, 0.1, 1.0];
                    setup.color_dynamics.stamp_secondary_jitter = 1.0;
                    setup.color_dynamics.secondary_color_rgba_linear = [0.1, 0.9, 0.2, 1.0];
                }
                "angle_follow" if setup.contact.is_some_and(|contact| contact.dry.is_some()) => setup.shape.follow_tilt = 0.0,
                "grain_gaps_stay_empty" => {
                    if let Some(grain) = &mut part(&mut setup).grain {
                        grain.mode = layer_core::GrainBlendMode::Contact;
                        if grain.placement == layer_core::GrainPlacement::PerStroke {
                            grain.placement = layer_core::GrainPlacement::CanvasFixed;
                        }
                        grain.contact_fill = 4.0;
                    }
                }
                _ => {}
            }
            let current = tool_settings::value(&setup, id).unwrap();
            let target = match &choice.option {
                ToolOption::Checklist { .. } => if current == 0.0 { 1.0 } else { 0.0 },
                ToolOption::Choice { items, .. } => {
                    items
                        .iter()
                        .filter(|item| item.disabled_reason.is_none())
                        .find_map(|item| match &item.action {
                            UiAction::SetToolSetting { value, .. } if (*value - current).abs() > 0.5 => Some(*value),
                            UiAction::Invoke { command } => tool_settings::taper(*command)
                                .map(|m| f32::from(m as u8))
                                .or_else(|| tool_settings::color_mixing(*command).map(|m| f32::from(m as u8)))
                                .filter(|v| (*v - current).abs() > 0.5),
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("{preset:?} choice {id} has no alternative option"))
                }
                _ => unreachable!(),
            };
            let mut edited = tool_settings::edit(&setup, id, target, &english)
                .unwrap_or_else(|e| panic!("{preset:?} choice {id} edit to {target} failed: {e}"));
            tool_settings::borrow_second_tip_image(&mut edited);
            if matches!(own, tool_settings::TAPER | tool_settings::EVEN_ENDS) {
                for brush in [&mut setup, &mut edited] {
                    let part = tool_settings::part_mut(brush, tip).unwrap();
                    part.taper = part.taper_for_input(false);
                }
            }
            if id == tool_settings::SECOND_COLOR_SOURCE {
                let mut panel = crate::ColorState::default();
                panel.apply(crate::ColorAction::SetSlot {
                    slot: crate::ColorSlot::Foreground,
                    color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.8, 0.1, 0.1, 1.0]).unwrap(),
                }).unwrap();
                panel.apply(crate::ColorAction::SetSlot {
                    slot: crate::ColorSlot::Background,
                    color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.2, 0.9, 1.0]).unwrap(),
                }).unwrap();
                panel.load_paint(&mut setup, layer_core::color::RgbSpace::Srgb).unwrap();
                panel.load_paint(&mut edited, layer_core::color::RgbSpace::Srgb).unwrap();
            }

            let paints_without_path = id == "second_mode" && !tool_settings::is_second_brush_mode(tool_settings::second_mode_code(&edited));
            if style_only_setting(own) || paints_without_path {
                let style_before = layer_render::DabStyle::for_brush(&setup, stroke_tool);
                let style_after = layer_render::DabStyle::for_brush(&edited, stroke_tool);
                if style_before == style_after {
                    failures.push(format!("{preset:?} choice {id} ({current} -> {target}) did not change DabStyle"));
                }
            } else {
                let zoomed_in = layer_core::OrderedStrokeContext::for_view(true, 2., 1.);
                let [dabs_before, dabs_after] = [setup, edited].map(|brush| zoomed_in.sized(&brush).unwrap_or(brush)).map(|brush| if own == tool_settings::EVEN_ENDS { generate_slow_dabs(&brush) } else { generate_dabs_for_brush(&brush, false) });
                if dabs_before == dabs_after {
                    failures.push(format!("{preset:?} choice {id} ({current} -> {target}) did not change generated dabs"));
                }
            }
        }

        for color in view.sections.iter().flat_map(|g| &g.colors) {
            assert_eq!(color.id, "secondary_color");
            let mut setup = base_brush.clone();
            setup.color_rgba_linear = [0.8, 0.1, 0.1, 1.0];
            setup.color_dynamics.stamp_secondary_jitter = 1.0;
            let mut edited = setup.clone();
            edited.color_dynamics.secondary_color_rgba_linear = [0.1, 0.9, 0.2, 1.0];
            let dabs_before = generate_dabs_for_brush(&setup, false);
            let dabs_after = generate_dabs_for_brush(&edited, false);
            if dabs_before == dabs_after {
                failures.push(format!("{preset:?} secondary_color did not change generated dabs"));
            }
        }

        if view.tip_well.is_some() {
            assert!(base_brush.is_stamp(), "{preset:?} shows tip_well without stamp execution");
            let mut multi = base_brush.clone();
            tool_settings::set_tip_image(&mut multi, layer_core::BrushTip::Masks {
                assets: std::sync::Arc::from([
                    layer_core::AssetId::from(layer_core::ROUGH_BLOB_TIP_ASSET),
                    layer_core::AssetId::from(layer_core::LEAF_TIP_ASSET),
                ]),
                order: layer_core::BrushTipOrder::Repeat,
            });
            let style_before = layer_render::DabStyle::for_brush(&base_brush, stroke_tool);
            let style_after = layer_render::DabStyle::for_brush(&multi, stroke_tool);
            assert_ne!(style_before.tip, style_after.tip);
            let dabs_multi = generate_dabs_for_brush(&multi, false);
            if !dabs_multi.iter().any(|d| d.previous[3] == 1.0) {
                failures.push(format!("{preset:?} multi-tip did not emit non-zero tip index"));
            }
        }
    }
    assert!(failures.is_empty(), "unsupported rows shown:\n{}", failures.join("\n"));
}

#[test]
fn liquify_hides_stamp_controls_and_type_switch_drops_them() {
    use crate::{BrushSettingsAction, BrushSettingsSection, BrushType};

    let liquify = open_brush_settings(DefaultBrushPreset::LiquifyPush);
    let view = liquify.state.brush_settings.as_ref().unwrap();
    let shows = |view: &BrushSettingsView, id: &str| {
        view.sections.iter().flat_map(|group| &group.rows)
            .any(|row| row.setting.id == id || row.setting.details.dynamics.iter().any(|dynamic| dynamic.setting.id == id))
            || view.choice_or_order(id).is_some()
    };
    for hidden in [
        "spacing_jitter",
        "count",
        "count_jitter",
        "scatter_along",
        "scatter_across",
        "scatter_bias",
        "scatter_radial",
        "timed_emission",
        "flip_x",
        "flip_y",
        "size_jitter",
        "rotation_jitter",
    ] {
        assert!(!shows(view, hidden), "Liquify Push must hide {hidden}");
    }
    assert!(view.tip_well.is_none());
    assert!(view.group(BrushSettingsSection::Color).is_none());

    let eraser = open_brush_settings(DefaultBrushPreset::Eraser);
    assert!(eraser.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Color).is_none());

    let mut spray = open_brush_settings(DefaultBrushPreset::Spray);
    spray.dispatch(UiAction::SetToolSetting { id: "rotation_jitter".into(), value: 0.5 }).unwrap();
    spray.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetType { brush_type: BrushType::DryMedia } }).unwrap();
    let rebased = spray.engine.configured_brush();
    assert_eq!(rebased.shape.count, 1);
    assert_eq!(rebased.path.jitter_along, 0.0);
    assert_eq!(rebased.path.jitter_across, 0.0);
    assert_eq!(rebased.path.spacing_jitter, 0.0);
    assert_eq!(rebased.shape.count_jitter, 0.0);
    assert_eq!(rebased.shape.rotation_jitter, 0.0);
    let spray_view = spray.state.brush_settings.as_ref().unwrap();
    assert!(!shows(spray_view, "count") && !shows(spray_view, "scatter_along") && !shows(spray_view, "scatter_across"));
    let notice = spray.state.notice.as_ref().expect("Spray to Dry media raises dropped-settings notice");
    for label in ["Density", "Scatter along", "Scatter across", "Spacing variation", "Density variation", "Rotation variation"] {
        assert!(notice.text.contains(label), "notice should name {label}: {}", notice.text);
    }

    for preset in [DefaultBrushPreset::LiquifyPush, DefaultBrushPreset::Pencil] {
        let base = layer_core::default_brush(preset);
        let mut polluted = base.clone();
        polluted.shape.count = 7;
        polluted.shape.count_jitter = 0.5;
        polluted.path.jitter_along = 4.5;
        polluted.path.jitter_across = 4.5;
        polluted.path.spacing_jitter = 0.5;
        polluted.path.scatter_radial = true;
        polluted.path.particle_bias = 0.5;
        polluted.path.continuous_rate_hz = 60.0;
        polluted.shape.size_jitter = 0.5;
        polluted.shape.rotation_jitter = 1.0;
        polluted.shape.flip_x_probability = 1.0;
        polluted.shape.flip_y_probability = 1.0;
    assert_eq!(
        generate_dabs_for_brush(&base, true),
        generate_dabs_for_brush(&polluted, true),
        "{preset:?} engine ignores stamp-only fields"
    );
    }
}

#[test]
fn taper_visibly_narrows_pad_stroke_ends_for_pencil_gpen_and_paintbrush() {
    use crate::BrushSettingsAction;
    for preset in [
        DefaultBrushPreset::Pencil,
        DefaultBrushPreset::GPen,
        DefaultBrushPreset::Paintbrush,
    ] {
        let mut s = pad_session(preset);
        s.dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::PadSize { size: [645., 146.], scale: 1., text: Default::default() },
        })
        .unwrap();
        let measure = |s: &mut UiSession<StampRecorder>, command: CommandId| -> (f32, f32, f32) {
            s.dispatch(UiAction::Invoke { command }).unwrap();
            let req = pad_request(s);
            assert!(req.dabs.len() >= 10, "{preset:?} {command:?} produced too few dabs: {}", req.dabs.len());
            let radius = |dab: &layer_render::Dab| dab.radii[0].max(dab.radii[1]);
            let start = radius(&req.dabs[0]);
            let mid = radius(&req.dabs[req.dabs.len() / 2]);
            let end = radius(req.dabs.last().unwrap());
            (start, mid, end)
        };
        let (off_start, off_mid, off_end) = measure(&mut s, CommandId::TaperOff);
        for mode in [CommandId::TaperAuto, CommandId::TaperFixed, CommandId::TaperProportional] {
            let (start, mid, end) = measure(&mut s, mode);
            assert!(
                start < off_start * 0.8 && end < off_end * 0.8,
                "{preset:?} {mode:?} must visibly narrow ends vs Off: off=({off_start:.2},{off_mid:.2},{off_end:.2}) tapered=({start:.2},{mid:.2},{end:.2})"
            );
            assert!(
                start < mid * 0.5 && end < mid * 0.5,
                "{preset:?} {mode:?} ends must be much narrower than body: ({start:.2},{mid:.2},{end:.2})"
            );
        }
    }
}

#[test]
fn pad_matches_canvas_stroke_dabs_for_every_shown_row_across_all_presets() {
    use crate::BrushSettingsAction;
    use layer_core::DefaultBrushPreset;

    let mut canvas = pad_session(DefaultBrushPreset::Paintbrush);
    let mut canvas_dabs_for = |brush: &layer_core::BrushSnapshot,
                               preview: crate::BrushPreview|
     -> Vec<layer_render::Dab> {
        canvas.engine.set_brush(brush.clone()).unwrap();
        let mut brush = brush.clone();
        let sample = crate::swatch_stroke(&preview, &mut brush, crate::PREVIEW_CANVAS.map(|side| side as f32));
        let (_, _, dabs, _) = canvas
            .engine
            .resolve_preview_stroke(&brush, &sample, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 1.0, false, None)
            .unwrap();
        dabs
    };
    let dabs_close = |req: &layer_render::BrushStampRequest, b: &[layer_render::Dab]| -> bool {
        let a = &req.dabs;
        if let Some(cap) = req.max_dabs() && b.len() > cap {
            return !a.is_empty() && a.len() <= cap;
        }
        a.len() == b.len()
            && a.iter().zip(b).all(|(x, y)| {
                (x.center.x - y.center.x).abs() <= 1e-2
                    && (x.center.y - y.center.y).abs() <= 1e-2
                    && (x.radii[0] - y.radii[0]).abs() <= 1e-2
                    && (x.radii[1] - y.radii[1]).abs() <= 1e-2
                    && (x.rotation[0] - y.rotation[0]).abs() <= 1e-3
                    && (x.rotation[1] - y.rotation[1]).abs() <= 1e-3
                    && (x.flow - y.flow).abs() <= 1e-3
                    && (x.hardness - y.hardness).abs() <= 1e-3
                    && x.color_rgba_linear
                        .iter()
                        .zip(y.color_rgba_linear)
                        .all(|(c, d)| (c - d).abs() <= 1e-3)
            })
    };

    let mut s = pad_session(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::PadSize { size: [400., 80.], scale: 1., text: Default::default() },
    })
    .unwrap();
    let mut failures = Vec::new();
    for preset in DefaultBrushPreset::ALL {
        s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
        let preview = s.tools.preview_of(preset as u32).unwrap();
        let view = s.state.brush_settings.clone().unwrap();
        let rows: Vec<_> = view.sections.iter().flat_map(|g| &g.rows).filter(|row| row.enabled && !row.only_opens).cloned().collect();
        let choices: Vec<_> = view.sections.iter().flat_map(|g| &g.choices).filter(|choice| choice.enabled).cloned().collect();
        let colors: Vec<_> = view.sections.iter().flat_map(|g| &g.colors).cloned().collect();

        let reset_preset = |s: &mut UiSession<StampRecorder>| {
            s.mutate_session(|m| m.tools.clear_all_changes()).unwrap();
            s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
            s.dispatch(UiAction::SetColor { rgba: [0.75, 0.25, 0.15, 1.0] }).unwrap();
            if !colors.is_empty() {
                s.dispatch(UiAction::BrushSettings {
                    action: BrushSettingsAction::SetColor {
                        id: "secondary_color".into(),
                        color: layer_core::color::RgbColor::new(
                            layer_core::color::RgbSpace::Srgb,
                            [0.1, 0.4, 0.85, 1.0],
                        )
                        .unwrap(),
                    },
                })
                .unwrap();
            }
        };

        for row in rows {
            let id = row.setting.id;
            reset_preset(&mut s);
            match id {
                "count_jitter" => {
                    s.dispatch(UiAction::SetToolSetting { id: "count".into(), value: 8.0 }).unwrap();
                }
                "scatter_bias" => {
                    s.dispatch(UiAction::SetToolSetting { id: "scatter_along".into(), value: 2.0 }).unwrap();
                    s.dispatch(UiAction::SetToolSetting { id: "scatter_across".into(), value: 2.0 }).unwrap();
                }
                "timed_emission" => {
                    if layer_engine::can_taper(s.engine.configured_brush()) {
                        s.dispatch(UiAction::Invoke { command: CommandId::TaperOff }).unwrap();
                    }
                }
                "fade_steps" => {
                    s.dispatch(UiAction::SetToolSetting { id: "size@fade".into(), value: 0.8 }).unwrap();
                    s.dispatch(UiAction::SetToolSetting { id: "fade_steps".into(), value: 10.0 }).unwrap();
                }
                "taper_start" | "taper_end" => {
                    s.dispatch(UiAction::Invoke { command: CommandId::TaperFixed }).unwrap();
                }
                "taper_pointiness" => {
                    s.dispatch(UiAction::Invoke { command: CommandId::TaperFixed }).unwrap();
                    s.dispatch(UiAction::SetToolSetting { id: "taper_start".into(), value: 8.0 }).unwrap();
                    s.dispatch(UiAction::SetToolSetting { id: "taper_end".into(), value: 8.0 }).unwrap();
                }
                _ => {}
            }
            let before_brush = s.engine.configured_brush().clone();
            let before_pad = pad_request(&mut s);
            let before_canvas = canvas_dabs_for(&before_brush, preview);
            assert!(
                dabs_close(&before_pad, &before_canvas),
                "{preset:?} row {id}: strip dabs diverged from canvas dabs before edit (len {} vs {})",
                before_pad.dabs.len(),
                before_canvas.len()
            );

            let current = tool_settings::value(&before_brush, id).unwrap_or(row.setting.value);
            let target = match id {
                "fade_steps" => 80.0,
                "timed_emission" => if current > 0.0 { 0.0 } else { 60.0 },
                "distortion" if preset == DefaultBrushPreset::LiquifyCrystals => 0.95,
                "count" => if current <= 1.0 { 4.0 } else { 1.0 },
                _ => pick_distinct_numeric(current, &row.setting.numeric),
            };
            s.dispatch(UiAction::SetToolSetting { id: id.into(), value: target }).unwrap();
            let after_brush = s.engine.configured_brush().clone();
            let after_pad = pad_request(&mut s);
            let after_canvas = canvas_dabs_for(&after_brush, preview);
            if !dabs_close(&after_pad, &after_canvas) {
                failures.push(format!("{preset:?} row {id}: strip dabs diverged from canvas dabs after edit"));
            }
            let pad_changed = before_pad.dabs != after_pad.dabs;
            let canvas_changed = canvas_dabs_for(&before_brush, preview)
                != canvas_dabs_for(&after_brush, preview);
            if pad_changed != canvas_changed && id != "size" {
                failures.push(format!(
                    "{preset:?} row {id} ({current} -> {target}): strip_changed={pad_changed} != canvas_changed={canvas_changed}"
                ));
            }
        }

        for choice in choices {
            let id = choice.id().unwrap();
            reset_preset(&mut s);
            if id == "scatter_radial" {
                s.dispatch(UiAction::SetToolSetting { id: "scatter_along".into(), value: 2.0 }).unwrap();
                s.dispatch(UiAction::SetToolSetting { id: "scatter_across".into(), value: 2.0 }).unwrap();
            }
            if id == tool_settings::SECOND_COLOR_SOURCE {
                s.dispatch(UiAction::SetToolSetting { id: "stamp_secondary_jitter".into(), value: 1.0 }).unwrap();
                s.dispatch(UiAction::BrushSettings {
                    action: BrushSettingsAction::SetColor {
                        id: "secondary_color".into(),
                        color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.9, 0.2, 1.0]).unwrap(),
                    },
                }).unwrap();
            }
            let before_brush = s.engine.configured_brush().clone();
            let before_pad = pad_request(&mut s);
            let current = tool_settings::value(&before_brush, id).unwrap();
            let action = match &choice.option {
                ToolOption::Checklist { items, .. } => items[0].action.clone(),
                ToolOption::Choice { items, .. } => items
                    .iter()
                    .find(|item| !item.selected)
                    .unwrap_or_else(|| panic!("{preset:?} choice {id} has no unselected option"))
                    .action
                    .clone(),
                _ => unreachable!(),
            };
            s.dispatch(action).unwrap();
            let after_brush = s.engine.configured_brush().clone();
            let after_pad = pad_request(&mut s);
            let after_canvas = canvas_dabs_for(&after_brush, preview);
            if !dabs_close(&after_pad, &after_canvas) {
                failures.push(format!("{preset:?} choice {id}: strip dabs diverged from canvas dabs"));
            }
            let pad_changed = before_pad.dabs != after_pad.dabs;
            let canvas_changed = canvas_dabs_for(&before_brush, preview)
                != canvas_dabs_for(&after_brush, preview);
            if pad_changed != canvas_changed {
                failures.push(format!(
                    "{preset:?} choice {id} (from {current}): strip_changed={pad_changed} != canvas_changed={canvas_changed}"
                ));
            }
        }

        for color in &colors {
            assert_eq!(color.id, "secondary_color");
            reset_preset(&mut s);
            s.dispatch(UiAction::SetToolSetting { id: "stamp_secondary_jitter".into(), value: 1.0 }).unwrap();
            let before_brush = s.engine.configured_brush().clone();
            let before_pad = pad_request(&mut s);
            s.dispatch(UiAction::BrushSettings {
                action: BrushSettingsAction::SetColor {
                    id: "secondary_color".into(),
                    color: layer_core::color::RgbColor::new(
                        layer_core::color::RgbSpace::Srgb,
                        [0.1, 0.9, 0.2, 1.0],
                    )
                    .unwrap(),
                },
            })
            .unwrap();
            let after_brush = s.engine.configured_brush().clone();
            let after_pad = pad_request(&mut s);
            let pad_changed = before_pad.dabs != after_pad.dabs;
            let canvas_changed = canvas_dabs_for(&before_brush, preview)
                != canvas_dabs_for(&after_brush, preview);
            if pad_changed != canvas_changed {
                failures.push(format!(
                    "{preset:?} secondary_color: strip_changed={pad_changed} != canvas_changed={canvas_changed}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "strip vs canvas parity failures:\n{}", failures.join("\n"));
}

#[test]
fn texture_well_selects_imports_persists_and_gates_by_brush_support() {
    use crate::paper_library::PaperRequest;
    use crate::{BrushSettingsAction, BrushSettingsSection, SavedBrushTexture, DOCUMENT_PAPER_TEXTURE};

    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    for preset in DefaultBrushPreset::ALL {
        s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
        let brush = s.engine.configured_brush();
        let expected = tool_settings::takes_texture(brush);
        let view = s.state.brush_settings.as_ref().unwrap();
        assert_eq!(
            view.texture_well.is_some(),
            expected,
            "{preset:?} texture_well visibility mismatch"
        );
    }

    let pb = DefaultBrushPreset::Paintbrush as u32;
    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    let well = s.state.brush_settings.as_ref().unwrap().texture_well.clone().unwrap();
    let built_in_count = layer_core::paper::built_in_papers()
        .iter()
        .filter(|paper| paper.texture.is_some())
        .count();
    assert_eq!(well.pictures.tiles.len(), crate::BrushPicturesView::CLOSED_PICTURES);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Pictures { library: crate::BrushPictureLibrary::Texture } }).unwrap();
    let well = s.state.brush_settings.as_ref().unwrap().texture_well.clone().unwrap();
    let tiles = &well.pictures.tiles;
    assert_eq!(tiles.len(), 2 + built_in_count + crate::brush_pictures::own_textures().len());
    assert_eq!((tiles[0].id.as_ref(), tiles[1].id.as_ref()), (crate::brush_settings::NO_TEXTURE, DOCUMENT_PAPER_TEXTURE));
    assert!(tiles[1].selected);
    assert!(!well.changed);
    for tile in tiles.iter().filter(|tile| tile.icon.is_none()) {
        let preview = s.texture_preview(&tile.id).expect("texture tile preview");
        assert_eq!(preview.len(), (tile.preview_side * tile.preview_side) as usize, "{}", tile.id);
    }

    let canvas_asset = layer_core::paper::paper_asset_id("canvas");
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::SelectTextureImage { target: crate::TipTarget::Primary, asset: Some(canvas_asset.clone()) },
    })
    .unwrap();
    assert_eq!(
        s.engine.configured_brush().grain.as_ref().and_then(|g| g.texture.as_ref()).map(|a| a.0.as_ref()),
        Some(canvas_asset.as_str())
    );
    let view = s.state.brush_settings.as_ref().unwrap();
    let well = view.texture_well.as_ref().unwrap();
    assert!(well.changed && view.changes == 1);
    assert!(view.group(BrushSettingsSection::Texture).unwrap().changed);
    assert!(well.pictures.tiles.iter().any(|t| t.id.as_ref() == canvas_asset && t.selected));
    assert!(!well.pictures.tiles[1].selected);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert!(s.engine.configured_brush().grain.as_ref().unwrap().texture.is_none());
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 0);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
    assert_eq!(
        s.engine.configured_brush().grain.as_ref().and_then(|g| g.texture.as_ref()).map(|a| a.0.as_ref()),
        Some(canvas_asset.as_str())
    );

    let saved_json = serde_json::to_string(&s.editing_state()).unwrap();
    let restored = EditingState::restore(&saved_json, &Localizer::shared(UiLanguage::English));
    assert_eq!(
        restored.tools.textures.get(&pb),
        Some(&SavedBrushTexture::image(canvas_asset.clone()))
    );
    let mut bad_json: serde_json::Value = serde_json::from_str(&saved_json).unwrap();
    bad_json["tools"]["textures"][pb.to_string()] = serde_json::json!({ "kind": "image", "asset": "paper://nonexistent" });
    let lenient = EditingState::restore(&bad_json.to_string(), &Localizer::shared(UiLanguage::English));
    assert!(!lenient.tools.textures.contains_key(&pb));

    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::ResetSetting { id: "texture".into() },
    })
    .unwrap();
    assert!(s.engine.configured_brush().grain.as_ref().unwrap().texture.is_none());
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 0);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTexture { target: crate::TipTarget::Primary } }).unwrap();
    let req_id = s
        .state
        .requests
        .iter()
        .find_map(|r| {
            matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::Import { layer: None } })
                .then_some(r.id)
        })
        .expect("ImportTexture queues PaperRequest::Import");
    let mut builder = layer_core::color::source::SourceBuilder::new(
        [16, 16],
        layer_core::color::source::SourceInterpretation {
            channels: layer_core::color::source::SourceChannels::Gray,
            depth: layer_core::color::SampleDepth::U8,
            profile: Default::default(),
            profile_assumed: false,
        },
        1 << 16,
    )
    .unwrap();
    for y in 0..16u32 {
        let row: Vec<u8> = (0..16u32).map(|x| (((x + y) % 16) * 16) as u8).collect();
        builder.push_row(&row).unwrap();
    }
    let custom_source = builder.finish().unwrap();
    let custom_id = crate::paper_library::paper_identity(&custom_source).unwrap();
    let custom_asset = layer_core::paper::paper_asset_id(&custom_id);
    let entry = crate::paper_library::PaperEntry {
        id: custom_id.clone(),
        name: "My Grain".into(),
        bytes: 256,
        preview: vec![128; layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE].into(),
    };
    let custom_mask = crate::paper_library::texture_mask(&custom_source);
    s.paper_imported(Some(req_id), None, vec![entry.clone()], &custom_id, custom_source.clone(), custom_mask.clone()).unwrap();
    s.dispatch(UiAction::CompleteRequest { id: req_id, error: None }).unwrap();
    assert_eq!(
        s.engine.configured_brush().grain.as_ref().and_then(|g| g.texture.as_ref()).map(|a| a.0.as_ref()),
        Some(custom_asset.as_str())
    );
    let well = s.state.brush_settings.as_ref().unwrap().texture_well.as_ref().unwrap();
    assert!(well.pictures.tiles.iter().any(|t| t.id.as_ref() == custom_asset && t.imported && t.selected));
    assert!(s.texture_preview(&custom_asset).is_some());

    let mut cold = session(Platform::Gtk);
    cold.restore_editing(s.editing_state()).unwrap();
    assert!(
        cold.state.requests.iter().any(|r| matches!(
            &r.kind,
            HostRequestKind::Paper { request: PaperRequest::Load { id } } if id == &custom_id
        )),
        "cold restore requests PaperRequest::Load for imported brush texture"
    );
    cold.set_paper_library(vec![entry]).unwrap();
    cold.paper_loaded(&custom_id, custom_source, custom_mask).unwrap();
    assert_eq!(
        cold.engine.configured_brush().grain.as_ref().and_then(|g| g.texture.as_ref()).map(|a| a.0.as_ref()),
        Some(custom_asset.as_str())
    );

    let untextured = DefaultBrushPreset::ALL.into_iter()
        .find(|preset| !tool_settings::takes_texture(&crate::tools::defaults(*preset)))
        .expect("a brush that can't take a texture");
    s.dispatch(UiAction::SelectBrush { id: untextured as u32 }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().texture_well.is_none());
    assert!(s
        .dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::SelectTextureImage { target: crate::TipTarget::Primary, asset: Some(canvas_asset) },
        })
        .is_err());
}

#[test]
fn a_brush_without_a_texture_dims_its_texture_rows_and_keeps_their_values_through_none() {
    let plain = DefaultBrushPreset::ALL.into_iter()
        .find(|preset| {
            let brush = crate::tools::defaults(*preset);
            brush.is_stamp() && brush.grain.is_none() && tool_settings::takes_texture(&brush) && tool_settings::paints_color_for(*preset as u32, &brush)
        })
        .expect("a stamp brush without a texture");
    for preset in [plain, DefaultBrushPreset::GPen, DefaultBrushPreset::TransparentGlaze] { texture_rows_wake_with_a_texture(preset); }
}

fn texture_rows_wake_with_a_texture(plain: DefaultBrushPreset) {
    use crate::{BrushSettingsAction, BrushSettingsSection};
    let mut s = open_brush_settings(plain);
    let own = s.engine.configured_brush().clone();
    let grip = |s: &UiSession<Recorder>| s.engine.configured_brush().contact.map(|contact| contact.paper);
    let id = plain as u32;
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Texture } }).unwrap();
    let view = |s: &UiSession<Recorder>| s.state.brush_settings.clone().unwrap();
    let depth = |view: &crate::BrushSettingsView| view.row("grain_depth").map(|row| (row.enabled, row.setting.value));
    let selected = |view: &crate::BrushSettingsView| view.texture_well.as_ref().and_then(|well| well.pictures.tiles.iter().find(|tile| tile.selected)).map(|tile| tile.id.to_string());
    let start = view(&s);
    assert_eq!(selected(&start).as_deref(), Some(crate::brush_settings::NO_TEXTURE), "a brush without a texture opens at None");
    assert_eq!(depth(&start).map(|(enabled, _)| enabled), Some(false), "None dims the texture rows");
    assert!(!start.texture_well.as_ref().unwrap().changed && !tool_settings::reads_texture(s.engine.configured_brush()));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SelectTextureImage { target: crate::TipTarget::Primary, asset: None } }).unwrap();
    assert_eq!(depth(&view(&s)).map(|(enabled, _)| enabled), Some(true), "choosing a texture turns the rows on");
    assert_eq!(grip(&s), own.contact.map(|_| 1.0), "{plain:?}: the texture shows at once");
    s.dispatch(UiAction::SetToolSetting { id: "grain_depth".into(), value: 0.4 }).unwrap();
    assert_eq!(s.engine.configured_brush().grain.as_ref().map(|grain| grain.depth), Some(0.4));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ClearTexture { target: crate::TipTarget::Primary } }).unwrap();
    let off = view(&s);
    assert_eq!((selected(&off).as_deref(), depth(&off)), (Some(crate::brush_settings::NO_TEXTURE), Some((false, 0.4))), "None dims the rows and keeps their values");
    let cleared = s.engine.configured_brush();
    assert!(!tool_settings::reads_texture(cleared) && !s.tools.textures.contains_key(&id));
    assert_eq!(layer_core::BrushSnapshot { grain: own.grain.clone(), ..cleared.clone() }, own);
    assert_eq!(s.tools.overrides[&id].get("grain_depth"), Some(&0.4));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SelectTextureImage { target: crate::TipTarget::Primary, asset: None } }).unwrap();
    assert_eq!(depth(&view(&s)), Some((true, 0.4)));
    assert_eq!(s.engine.configured_brush().grain.as_ref().map(|grain| grain.depth), Some(0.4));
    let mut cold = session(Platform::Gtk);
    cold.restore_editing(s.editing_state()).unwrap();
    cold.dispatch(UiAction::SelectBrush { id }).unwrap();
    assert_eq!(cold.engine.configured_brush().grain.as_ref().map(|grain| grain.depth), Some(0.4), "the chosen texture and its values reload");
}

#[test]
fn a_chosen_filter_or_liquify_mode_is_what_its_settings_go_back_to() {
    use layer_core::{BlenderKind, LiquifyMode};
    let cases = [
        (DefaultBrushPreset::Blur, "blend_kind", BlenderKind::Sharpen as u8, "sharpness", DefaultBrushPreset::Sharpen),
        (DefaultBrushPreset::LiquifyPush, "liquify_mode", LiquifyMode::Crystals as u8, "distortion", DefaultBrushPreset::LiquifyCrystals),
    ];
    for (preset, menu, choice, setting, chosen) in cases {
        let mut s = open_brush_settings(preset);
        let plain = s.engine.configured_brush().clone();
        let own = tool_settings::value(&crate::tools::defaults(chosen), setting).unwrap();
        let set = |s: &mut UiSession<Recorder>, id: &str, value: f32| s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
        let now = |s: &UiSession<Recorder>| tool_settings::value(s.engine.configured_brush(), setting);
        let changed = |s: &UiSession<Recorder>| {
            let view = s.state.brush_settings.as_ref().unwrap();
            (view.choice(menu).unwrap().changed, view.row(setting).unwrap().changed, view.changes)
        };
        set(&mut s, menu, f32::from(choice));
        assert_eq!((now(&s), changed(&s)), (Some(own), (true, false, 1)), "{menu}");
        for value in [own * 0.5, 0.0] {
            set(&mut s, setting, value);
            assert_eq!((now(&s), changed(&s)), (Some(value), (true, true, 2)), "{menu}");
        }
        s.dispatch(UiAction::ResetToolSetting { id: setting.into() }).unwrap();
        assert_eq!((now(&s), changed(&s)), (Some(own), (true, false, 1)), "{menu}");
        s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::ResetSetting { id: menu.into() } }).unwrap();
        assert_eq!(*s.engine.configured_brush(), plain, "{menu}");
    }
}

#[test]
fn every_row_choice_and_colour_in_brush_settings_carries_its_description() {
    for preset in DefaultBrushPreset::ALL {
        let s = open_brush_settings(preset);
        let view = s.state.brush_settings.as_ref().unwrap();
        let mut missing = view.sections.iter().flat_map(|group| &group.rows)
            .filter(|row| row.setting.details.description.is_empty()).map(|row| row.setting.id).collect::<Vec<_>>();
        missing.extend(view.sections.iter().flat_map(|group| &group.choices).filter(|choice| choice.description.is_empty()).filter_map(crate::BrushSettingsChoice::id));
        missing.extend(view.sections.iter().flat_map(|group| &group.colors).filter(|color| color.description.is_empty()).map(|color| color.id));
        missing.extend(view.sections.iter().filter(|group| group.description.is_empty()).map(|_| "section"));
        missing.extend(view.brush_type.iter().filter(|kind| kind.description.is_empty()).map(|_| "brush_type"));
        missing.extend(view.tip_well.iter().filter(|tip| tip.shape_description.is_empty() || tip.images_description.is_empty()
            || tip.shape_options.iter().any(|option| option.tooltip.is_empty())).map(|_| "tip"));
        assert!(missing.is_empty(), "{preset:?}: {missing:?}");
        assert!(view.pen.active.iter().all(|input| !input.description.is_empty() && !input.add_tooltip.is_empty()
            && input.bindings.iter().all(|binding| !binding.remove_tooltip.is_empty())) && view.pen.unused.iter().all(|input| !input.description.is_empty()));
    }
    let s = open_brush_settings(DefaultBrushPreset::Spray);
    let view = s.state.brush_settings.as_ref().unwrap();
    let pressure = view.pen.active.iter().find(|input| input.input == crate::PenInput::Pressure).unwrap();
    assert_eq!((pressure.add_tooltip.as_ref(), pressure.bindings[0].remove_tooltip.as_ref()),
        ("Choose a setting for Pressure to change", "Stop Pressure from changing Brush size"));
    assert_eq!(view.row("scatter_across").unwrap().setting.details.description.as_ref(), "Spreads dabs to the sides of the stroke.");
}

#[test]
fn floating_brush_editor_and_pen_pressure_take_small_tiles_when_the_window_is_short_on_either_side() {
    use crate::{BrushSettingsAction, PressureCalibrationAction};
    let small = crate::DrawerScale::from_tile_height(crate::TileStyle::Small.size()[1]);
    let medium = crate::DrawerScale::dialog();
    for (viewport, scale) in [([1440., 900.], medium), ([1200., 800.], medium), ([1129., 706.], small), ([706., 1129.], small)] {
        assert_eq!(crate::DrawerScale::floating_panel(viewport), scale, "{viewport:?}");
    }
    let mut s = session(Platform::Gtk);
    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    for (viewport, scale) in [([1280., 700.], small), ([1440., 900.], medium)] {
        s.set_viewport(viewport, [viewport[0] as u32, viewport[1] as u32]).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        let editor = s.state.brush_settings.clone().unwrap();
        assert!(!editor.narrow, "{viewport:?} leaves room for the drawer layout");
        assert_eq!((editor.tile_scale, editor.bounds.width), (Some(scale.factor()), scale.brush_drawer_width()), "{viewport:?}");
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::PenPressure }).unwrap();
        assert_eq!(s.state.pressure_calibration.as_ref().unwrap().drawer_scale(), scale, "{viewport:?}");
        let resized = if scale == medium { [1129., 706.] } else { [1440., 900.] };
        s.set_viewport(resized, [resized[0] as u32, resized[1] as u32]).unwrap();
        let id = s.state.pressure_calibration.as_ref().unwrap().id;
        s.dispatch(UiAction::PressureCalibration { id, action: PressureCalibrationAction::Measure { extent: [384., 360.], viewport: resized } }).unwrap();
        assert_eq!(s.state.pressure_calibration.as_ref().unwrap().drawer_scale(), crate::DrawerScale::floating_panel(resized), "{viewport:?} resized to {resized:?}");
        s.dispatch(UiAction::PressureCalibration { id, action: PressureCalibrationAction::Cancel }).unwrap();
    }
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    for (from, to) in [([1280., 700.], [1440., 900.]), ([1440., 900.], [1280., 700.])] {
        for release in [ContactPhase::Up, ContactPhase::Cancel] {
            let at = |s: &mut UiSession<Recorder>, viewport: [f32; 2]| {
                s.set_viewport(viewport, [viewport[0] as u32, viewport[1] as u32]).unwrap();
                s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Measure { extent: [crate::BRUSH_SETTINGS_WIDTH, crate::BRUSH_SETTINGS_HEIGHT], viewport } }).unwrap();
                s.state.brush_settings.as_ref().unwrap().bounds
            };
            let start = at(&mut s, from);
            let press = [start.x + 80., start.y + 18.];
            s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Down, position: press, viewport: from } }).unwrap();
            at(&mut s, to);
            for phase in [ContactPhase::Move, release] {
                s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase, position: [press[0] - 40., press[1] + 30.], viewport: to } }).unwrap();
            }
            let editor = s.state.brush_settings.as_ref().unwrap();
            let scale = crate::DrawerScale::floating_panel(to);
            assert_eq!((editor.tile_scale, editor.bounds.width), (Some(scale.factor()), scale.brush_drawer_width()), "{from:?} to {to:?} then {release:?}");
            assert!(editor.bounds.x + editor.bounds.width <= to[0] && editor.bounds.y + editor.bounds.height <= to[1], "{from:?} to {to:?} then {release:?}: {:?}", editor.bounds);
        }
    }
}

#[test]
fn floating_brush_settings_places_drags_persists_per_workspace_and_adapts_to_narrow_phone_and_non_brush_tools() {
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    s.set_viewport([1440., 900.], [1440, 900]).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let initial = s.state.brush_settings.clone().unwrap();
    assert_eq!(initial.dialog, crate::DialogIntent::canvas_panel(false));
    assert!(initial.available && !initial.narrow && !initial.phone);
    let dialog = crate::DrawerScale::dialog();
    assert_eq!((initial.tile_scale, initial.bounds.width), (Some(dialog.factor()), dialog.brush_drawer_width()));
    assert!(initial.bounds.height > crate::BRUSH_SETTINGS_HEIGHT && initial.bounds.height <= dialog.brush_dialog_height(), "{:?}", initial.bounds);
    let work_area = s.layout([1440., 900.]).work_area;
    assert!(initial.bounds.y >= work_area.y, "opens below header bar: {:?} vs {:?}", initial.bounds, work_area);

    let start = [initial.bounds.x + 80., initial.bounds.y + 18.];
    let target = [start[0] + 120., start[1] + 90.];
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Down, position: start, viewport: [1440., 900.] } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Move, position: [target[0] + 2000., target[1] + 2000.], viewport: [1440., 900.] } }).unwrap();
    let clamped = s.state.brush_settings.as_ref().unwrap().bounds;
    assert!(clamped.x + clamped.width <= 1440. + 0.5 && clamped.y + clamped.height <= 900. + 0.5, "stays inside window: {clamped:?}");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Up, position: target, viewport: [1440., 900.] } }).unwrap();
    let moved = s.state.brush_settings.as_ref().unwrap().bounds;
    assert_eq!(s.state.workspace.layout.brush_settings_position, Some([moved.x.round(), moved.y.round()]));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let reopened = s.state.brush_settings.as_ref().unwrap().bounds;
    assert!((reopened.x - moved.x).abs() <= 1. && (reopened.y - moved.y).abs() <= 1., "reopen keeps position: {reopened:?} vs {moved:?}");

    let saved = serde_json::to_string(&s.state.workspace).unwrap();
    let restored_ws: WorkspaceState = serde_json::from_str(&saved).unwrap();
    assert_eq!(restored_ws.layout.brush_settings_position, s.state.workspace.layout.brush_settings_position);

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Hand } }).unwrap();
    let shrunk = s.state.brush_settings.as_ref().unwrap();
    assert!(!shrunk.available && shrunk.bounds.height <= 96. && shrunk.empty_message.as_ref() == "Choose a brush to edit");
    assert!(s.command(CommandId::EditBrush).enabled, "F5 can still close the shrunk panel");
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    let expanded = s.state.brush_settings.as_ref().unwrap();
    assert!(expanded.available && (expanded.bounds.height - initial.bounds.height).abs() <= 1.);

    s.set_viewport([580., 800.], [580, 800]).unwrap();
    let narrow = s.state.brush_settings.as_ref().unwrap();
    assert!(narrow.narrow && !narrow.phone && narrow.tile_scale.is_none(), "narrow free width switches sidebar to chip row: {narrow:?}");

    s.set_viewport([412., 880.], [412, 880]).unwrap();
    assert!(s.state.brush_settings.is_none(), "crossing desktop-to-phone breakpoint cancels floating Brush Settings");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let phone = s.state.brush_settings.as_ref().unwrap();
    assert!(phone.phone && !phone.narrow, "phone viewport uses two-column bottom sheet: {phone:?}");
    let phone_layout = s.phone_layout().unwrap();
    let sheet = phone_layout.sheet_layout(true);
    assert!((phone.bounds.height - sheet.open.height).abs() < 1.0);
    assert!(phone.bounds.y > phone_layout.grid.y + phone_layout.grid.height, "canvas remains drawable above the phone sheet");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    s.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }).unwrap();
    assert!(s.state.customization.drawer.is_some(), "phone Layers panel opens its drawer");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    assert!(s.state.customization.drawer.is_none(), "opening Brush Settings on a phone dismisses an open drawer");
}

fn gray_texture_source(seed: u8) -> layer_core::color::source::SourceImage {
    let mut builder = layer_core::color::source::SourceBuilder::new(
        [16, 16],
        layer_core::color::source::SourceInterpretation {
            channels: layer_core::color::source::SourceChannels::Gray,
            depth: layer_core::color::SampleDepth::U8,
            profile: Default::default(),
            profile_assumed: false,
        },
        1 << 16,
    )
    .unwrap();
    for y in 0..16u32 {
        let row: Vec<u8> = (0..16u32).map(|x| seed.wrapping_add(((x + y) * 11) as u8)).collect();
        builder.push_row(&row).unwrap();
    }
    builder.finish().unwrap()
}

#[test]
fn async_tip_and_texture_imports_apply_to_captured_brush_after_brush_switch() {
    use crate::paper_library::{PaperEntry, PaperRequest, PaperResult};
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    let pb = DefaultBrushPreset::Paintbrush as u32;
    let spray = DefaultBrushPreset::Spray as u32;
    let pencil = DefaultBrushPreset::Pencil as u32;
    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTip { target: crate::TipTarget::Primary } }).unwrap();
    let tip_req = s.state.requests.iter().rev()
        .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::ImportTip }).then_some(r.id))
        .unwrap();
    let tip_capture = s.capture_paper(Some(tip_req)).unwrap();
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    let pixels = vec![190u8; 32 * 32];
    let tip_id = layer_core::tip_masks::tip_identity(32, 32, &pixels);
    let tip_asset = layer_core::tip_masks::tip_asset_id(&tip_id);
    let tip_entry = PaperEntry {
        id: tip_id.clone(),
        name: "Leaf".into(),
        bytes: 512,
        preview: layer_core::tip_masks::tip_preview_pixels(32, 32, &pixels).into(),
    };
    s.adopt_paper(
        &tip_capture,
        Ok(PaperResult::TipImported(tip_id, layer_core::tip_masks::PictureKind::Gray, 32, 32, pixels.into(), vec![tip_entry])),
        false,
    )
    .unwrap();
    assert_eq!(s.state.brush.preset, spray);
    assert!(!s.engine.configured_brush().tip.assets().iter().any(|a| a.0.as_ref() == tip_asset));
    assert!(s.tools.brush(pb).unwrap().tip.assets().iter().any(|a| a.0.as_ref() == tip_asset));

    s.dispatch(UiAction::SelectBrush { id: pencil }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTexture { target: crate::TipTarget::Primary } }).unwrap();
    let tex_req = s.state.requests.iter().rev()
        .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::Import { layer: None } }).then_some(r.id))
        .unwrap();
    let tex_capture = s.capture_paper(Some(tex_req)).unwrap();
    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    let source = gray_texture_source(21);
    let tex_id = crate::paper_library::paper_identity(&source).unwrap();
    let tex_asset = layer_core::paper::paper_asset_id(&tex_id);
    let mask = crate::paper_library::texture_mask(&source);
    let tex_entry = PaperEntry {
        id: tex_id.clone(),
        name: "Canvas".into(),
        bytes: 256,
        preview: vec![128; layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE].into(),
    };
    s.adopt_paper(
        &tex_capture,
        Ok(PaperResult::Imported(None, tex_id, source, mask, vec![tex_entry])),
        false,
    )
    .unwrap();
    assert_eq!(s.state.brush.preset, pb);
    assert_ne!(
        s.engine.configured_brush().grain.as_ref().and_then(|g| g.texture.as_ref()).map(|a| a.0.as_ref()),
        Some(tex_asset.as_str())
    );
    assert_eq!(
        s.tools.brush(pencil).unwrap().grain.as_ref().and_then(|g| g.texture.as_ref()).map(|a| a.0.as_ref()),
        Some(tex_asset.as_str())
    );
}

#[test]
fn overlapping_texture_imports_keep_stale_in_library_only() {
    use crate::paper_library::{PaperEntry, PaperRequest, PaperResult};
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    let pencil = DefaultBrushPreset::Pencil as u32;
    s.dispatch(UiAction::SelectBrush { id: pencil }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::NewDocument);
    s.dispatch(UiAction::OpenNewDrawing { screen: None, untitled: 2 }).unwrap();
    let nd_id = s.new_drawing_view().unwrap().id;
    s.dispatch(UiAction::NewDrawing { id: nd_id, action: NewDrawingAction::Paper }).unwrap();
    let new_drawing_paper_before = s.state.settings.new_document.paper.clone();

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTexture { target: crate::TipTarget::Primary } }).unwrap();
    let req1 = s.state.requests.iter().rev()
        .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::Import { layer: None } }).then_some(r.id))
        .unwrap();
    let cap1 = s.capture_paper(Some(req1)).unwrap();

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTexture { target: crate::TipTarget::Primary } }).unwrap();
    let req2 = s.state.requests.iter().rev()
        .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::Import { layer: None } }).then_some(r.id))
        .unwrap();
    assert_ne!(req1, req2);
    let cap2 = s.capture_paper(Some(req2)).unwrap();

    let src1 = gray_texture_source(10);
    let id1 = crate::paper_library::paper_identity(&src1).unwrap();
    let entry1 = PaperEntry {
        id: id1.clone(),
        name: "First".into(),
        bytes: 256,
        preview: vec![10; layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE].into(),
    };
    let mask1 = crate::paper_library::texture_mask(&src1);
    s.adopt_paper(&cap1, Ok(PaperResult::Imported(None, id1.clone(), src1, mask1, vec![entry1.clone()])), false).unwrap();
    assert_eq!(s.state.settings.new_document.paper, new_drawing_paper_before);
    assert_eq!(s.engine.configured_brush().grain.as_ref().and_then(|g| g.texture.as_ref()), None);
    assert!(s.papers.entries.as_ref().unwrap().iter().any(|e| e.id == id1));

    let src2 = gray_texture_source(80);
    let id2 = crate::paper_library::paper_identity(&src2).unwrap();
    let asset2 = layer_core::paper::paper_asset_id(&id2);
    let entry2 = PaperEntry {
        id: id2.clone(),
        name: "Second".into(),
        bytes: 256,
        preview: vec![80; layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE].into(),
    };
    let mask2 = crate::paper_library::texture_mask(&src2);
    s.adopt_paper(&cap2, Ok(PaperResult::Imported(None, id2, src2, mask2, vec![entry1, entry2])), false).unwrap();
    assert_eq!(
        s.engine.configured_brush().grain.as_ref().and_then(|g| g.texture.as_ref()).map(|a| a.0.as_ref()),
        Some(asset2.as_str())
    );
    assert_eq!(s.state.settings.new_document.paper, new_drawing_paper_before);
}

#[test]
fn tip_import_succeeds_after_brush_type_changes_to_stamp() {
    use crate::paper_library::{PaperEntry, PaperRequest, PaperResult};
    use crate::{BrushSettingsAction, BrushType};
    let mut s = session(Platform::Gtk);
    let pencil = DefaultBrushPreset::Pencil as u32;
    s.dispatch(UiAction::SelectBrush { id: pencil }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetType { brush_type: BrushType::Stamp } }).unwrap();

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTip { target: crate::TipTarget::Primary } }).unwrap();
    let req = s.state.requests.iter().rev()
        .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::ImportTip }).then_some(r.id))
        .unwrap();
    let capture = s.capture_paper(Some(req)).unwrap();
    let pixels = vec![160u8; 32 * 32];
    let id = layer_core::tip_masks::tip_identity(32, 32, &pixels);
    let asset = layer_core::tip_masks::tip_asset_id(&id);
    let entry = PaperEntry {
        id: id.clone(),
        name: "Switched Stamp".into(),
        bytes: 512,
        preview: layer_core::tip_masks::tip_preview_pixels(32, 32, &pixels).into(),
    };
    s.adopt_paper(&capture, Ok(PaperResult::TipImported(id, layer_core::tip_masks::PictureKind::Gray, 32, 32, pixels.into(), vec![entry])), false).unwrap();
    assert!(s.engine.configured_brush().tip.assets().iter().any(|a| a.0.as_ref() == asset));
}

struct OwnPictures { tip: String, tip_pixels: std::sync::Arc<[u8]>, texture: String, source: layer_core::color::source::SourceImage, mask: Option<crate::paper_library::TextureMask> }

fn restored_brush_with_own_pictures<R: CanvasRenderer>(renderer: R) -> (UiSession<R>, OwnPictures) {
    use crate::paper_library::{PaperEntry, PaperRequest};
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    let pb = DefaultBrushPreset::Paintbrush as u32;
    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTip { target: crate::TipTarget::Primary } }).unwrap();
    let tip_req = s.state.requests.iter().rev()
        .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::ImportTip }).then_some(r.id))
        .unwrap();
    let tip_pixels: std::sync::Arc<[u8]> = vec![210u8; 32 * 32].into();
    let tip_id = layer_core::tip_masks::tip_identity(32, 32, &tip_pixels);
    let tip_entry = PaperEntry {
        id: tip_id.clone(),
        name: "Tip".into(),
        bytes: 512,
        preview: layer_core::tip_masks::tip_preview_pixels(32, 32, &tip_pixels).into(),
    };
    s.tip_imported(Some(tip_req), vec![tip_entry.clone()], &tip_id, (layer_core::tip_masks::PictureKind::Gray, 32, 32, tip_pixels.clone())).unwrap();
    s.dispatch(UiAction::CompleteRequest { id: tip_req, error: None }).unwrap();

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTexture { target: crate::TipTarget::Primary } }).unwrap();
    let tex_req = s.state.requests.iter().rev()
        .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::Import { layer: None } }).then_some(r.id))
        .unwrap();
    let tex_source = gray_texture_source(55);
    let tex_id = crate::paper_library::paper_identity(&tex_source).unwrap();
    let tex_mask = crate::paper_library::texture_mask(&tex_source);
    let tex_entry = PaperEntry {
        id: tex_id.clone(),
        name: "Grain".into(),
        bytes: 256,
        preview: vec![55; layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE].into(),
    };
    s.paper_imported(Some(tex_req), None, vec![tex_entry.clone()], &tex_id, tex_source.clone(), tex_mask.clone()).unwrap();
    s.dispatch(UiAction::CompleteRequest { id: tex_req, error: None }).unwrap();

    let mut cold = session_with(renderer, Platform::Gtk);
    cold.set_tip_library(vec![tip_entry]).unwrap();
    cold.set_paper_library(vec![tex_entry]).unwrap();
    cold.restore_editing(s.editing_state()).unwrap();
    (cold, OwnPictures { tip: tip_id, tip_pixels, texture: tex_id, source: tex_source, mask: tex_mask })
}

#[test]
fn a_library_picture_is_drawn_once_the_brushs_own_tip_and_texture_are_read() {
    use crate::paper_library::PaperRequest;
    let brush = DefaultBrushPreset::Paintbrush as u32;
    let loads = |s: &UiSession<StampRecorder>| s.state.requests.iter().filter_map(|request| match &request.kind {
        HostRequestKind::Paper { request: PaperRequest::LoadTip { id } | PaperRequest::Load { id } } => Some((request.id, id.clone())),
        _ => None,
    }).collect::<Vec<_>>();
    for readable in [true, false] {
        let (mut s, own) = restored_brush_with_own_pictures(StampRecorder::default());
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
        let error = || (!readable).then(|| "unreadable".to_string());
        assert!(s.brush_swatch(brush, None).unwrap().is_none() && s.brush_swatch(brush, None).unwrap().is_none());
        let [(tip_load, tip), (texture_load, texture)] = <[_; 2]>::try_from(loads(&s)).expect("each picture is read once");
        assert_eq!((tip, texture), (own.tip.clone(), own.texture.clone()));

        if readable { s.tip_loaded(&own.tip, 32, 32, own.tip_pixels).unwrap(); }
        s.dispatch(UiAction::CompleteRequest { id: tip_load, error: error() }).unwrap();
        assert!(s.brush_swatch(brush, None).unwrap().is_none());
        assert!(s.renderer_mut().requests.is_empty(), "the texture is still being read");
        let side = 4096;
        for other in 0..=(crate::paper_library::RESIDENT_MASK_BYTES / (side * side)) as u8 {
            let pixels = vec![other + 1; side * side];
            let id = layer_core::tip_masks::tip_identity(side as u32, side as u32, &pixels);
            s.tip_loaded(&id, side as u32, side as u32, pixels.into()).unwrap();
        }

        if readable { s.paper_loaded(&own.texture, own.source, own.mask).unwrap(); }
        s.dispatch(UiAction::CompleteRequest { id: texture_load, error: error() }).unwrap();
        s.brush_swatch(brush, None).unwrap();
        let [(_, drawn)] = &s.renderer_mut().requests[..] else { panic!("the picture is drawn once") };
        let assets = format!("{:?}", drawn.style);
        assert_eq!([&own.tip, &own.texture].map(|id| assets.contains(id.as_str())), [readable; 2]);
        assert!(loads(&s).is_empty(), "a picture that can't be read is not asked for again");
    }
}

#[test]
fn tip_and_texture_load_completion_preserves_active_lasso_gesture() {
    let (mut cold, own) = restored_brush_with_own_pictures(Recorder::default());
    cold.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    cold.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Select } }).unwrap();
    assert_eq!(cold.layer_interaction.tool, LayerCanvasTool::Select);

    let view_revision = cold.state.camera.revision;
    let pen = |seq, phase, x, y| PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: seq * 10_000_000,
        view_revision,
        surface_position: Point { x, y },
        pressure: if phase == PenPhase::Up { 0. } else { 1. },
        tilt_radians: [0.; 2],
        twist_radians: 0.,
        distance: 0.,
        phase,
        tool: ToolKind::Pen,
        flags: SampleFlags::PRIMARY,
    };
    cold.pen(pen(1, PenPhase::Down, 300., 300.));
    cold.pen(pen(2, PenPhase::Move, 460., 300.));
    cold.pen(pen(3, PenPhase::Move, 460., 460.));

    cold.tip_loaded(&own.tip, 32, 32, own.tip_pixels).unwrap();
    cold.paper_loaded(&own.texture, own.source, own.mask).unwrap();
    assert_eq!(cold.layer_interaction.tool, LayerCanvasTool::Select);
    assert_eq!(cold.state.layer_tools.tool, LayerCanvasTool::Select);

    cold.pen(pen(4, PenPhase::Move, 300., 460.));
    cold.pen(pen(5, PenPhase::Up, 300., 460.));
    assert!(cold.engine.document().working.selection.is_some(), "Lasso gesture survives asset load completion");
}

#[test]
fn imported_texture_reuploads_from_shared_mask_on_renderer_reattach() {
    use crate::paper_library::{PaperEntry, PaperRequest};
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    let pencil = DefaultBrushPreset::Pencil as u32;
    s.dispatch(UiAction::SelectBrush { id: pencil }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTexture { target: crate::TipTarget::Primary } }).unwrap();
    let req = s.state.requests.iter().rev()
        .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::Import { layer: None } }).then_some(r.id))
        .unwrap();
    let source = gray_texture_source(99);
    let id = crate::paper_library::paper_identity(&source).unwrap();
    let mask = crate::paper_library::texture_mask(&source);
    let entry = PaperEntry {
        id: id.clone(),
        name: "Reattach Grain".into(),
        bytes: 256,
        preview: vec![99; layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE].into(),
    };
    s.paper_imported(Some(req), None, vec![entry], &id, source, mask).unwrap();
    s.dispatch(UiAction::CompleteRequest { id: req, error: None }).unwrap();
    assert!(s.papers.uploaded_textures.contains(&id));
    assert!(s.papers.texture_pixels(&id).is_some());

    s.papers.uploaded_textures.clear();
    s.reupload_cached_tips();
    assert!(s.papers.uploaded_textures.contains(&id));
}

#[test]
fn undoing_watercolor_strength_restores_the_released_paint_override_in_one_step() {
    use crate::BrushSettingsAction::{Open, Undo, Redo};
    let mut s = session(Platform::Gtk);
    let wash = DefaultBrushPreset::WatercolorWash as u32;
    s.try_mutate_session(|m| m.tools.set_override(wash, "paint", 0.2, m.localization)).unwrap();
    s.select_brush(wash).unwrap();
    s.dispatch(UiAction::BrushSettings { action: Open }).unwrap();
    for value in [0.6, 0.75] {
        s.dispatch(UiAction::SetBrushStrength { value }).unwrap();
    }
    let edited = s.engine.configured_brush().wet_mix.amount_of_paint;
    assert_ne!(edited, 0.2);
    s.dispatch(UiAction::BrushSettings { action: Undo }).unwrap();
    assert_eq!(s.engine.configured_brush().wet_mix.amount_of_paint, 0.2);
    assert_eq!(s.tools.overrides[&wash].get("paint"), Some(&0.2));
    assert!(!s.tools.overrides[&wash].contains_key("watercolor_strength"));
    assert!(!s.state.brush_settings.as_ref().unwrap().can_undo);
    s.dispatch(UiAction::BrushSettings { action: Redo }).unwrap();
    assert_eq!(s.engine.configured_brush().wet_mix.amount_of_paint, edited);
    assert_eq!(s.tools.overrides[&wash].get("watercolor_strength"), Some(&0.75));
    assert!(!s.tools.overrides[&wash].contains_key("paint"));
}

#[test]
fn watercolor_strength_drag_keeps_paint_override_on_cancel_and_commits_on_lost() {
    use crate::BrushSettingsAction::{Open, Undo};
    let cid = |serial| ContactId::new(1, std::num::NonZeroU64::new(serial).unwrap());
    let contact = |phase, value| UiAction::ToolSettingContact { id: "watercolor_strength".into(), phase, value, gesture_id: 0 };
    let mut s = session(Platform::Gtk);
    let wash = DefaultBrushPreset::WatercolorWash as u32;
    s.try_mutate_session(|m| m.tools.set_override(wash, "paint", 0.2, m.localization)).unwrap();
    s.select_brush(wash).unwrap();
    s.dispatch(UiAction::BrushSettings { action: Open }).unwrap();
    let controls = s.test_controls();
    let strength_ref = controls.find_action(ControlSurface::Toolbar, &contact(ContactPhase::Down, None))
        .or_else(|| controls.find_action(ControlSurface::BrushSettings, &contact(ContactPhase::Down, None)))
        .or_else(|| controls.find_action(ControlSurface::ToolPanel, &contact(ContactPhase::Down, None)))
        .expect("watercolor_strength offer");

    let c1 = cid(1);
    assert!(s.dispatch(ControlInput::down(strength_ref, c1, 0, contact(ContactPhase::Down, Some(0.6)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(c1, contact(ContactPhase::Move, Some(0.75)))).unwrap().control_admitted);
    assert!((s.engine.configured_brush().wet_mix.amount_of_paint - 0.649519).abs() < 1e-6);
    assert_eq!(s.tools.overrides[&wash].get("paint"), Some(&0.2));
    assert!(!s.tools.overrides[&wash].contains_key("watercolor_strength"));

    assert!(s.dispatch(ControlInput::cancel(c1)).unwrap().control_admitted);
    assert_eq!(s.engine.configured_brush().wet_mix.amount_of_paint, 0.2);
    assert_eq!(s.tools.overrides[&wash].get("paint"), Some(&0.2));
    assert!(!s.tools.overrides[&wash].contains_key("watercolor_strength"));
    assert!(!s.state.brush_settings.as_ref().unwrap().can_undo);

    let c2 = cid(2);
    assert!(s.dispatch(ControlInput::down(strength_ref, c2, 0, contact(ContactPhase::Down, Some(0.6)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(c2, contact(ContactPhase::Move, Some(0.75)))).unwrap().control_admitted);
    assert!((s.engine.configured_brush().wet_mix.amount_of_paint - 0.649519).abs() < 1e-6);
    assert!(s.dispatch(ControlInput::lost(c2)).unwrap().control_admitted);
    assert!((s.engine.configured_brush().wet_mix.amount_of_paint - 0.649519).abs() < 1e-6);
    assert_eq!(s.tools.overrides[&wash].get("watercolor_strength"), Some(&0.75));
    assert!(!s.tools.overrides[&wash].contains_key("paint"));
    assert!(s.state.brush_settings.as_ref().unwrap().can_undo);

    s.dispatch(UiAction::BrushSettings { action: Undo }).unwrap();
    assert_eq!(s.engine.configured_brush().wet_mix.amount_of_paint, 0.2);
    assert_eq!(s.tools.overrides[&wash].get("paint"), Some(&0.2));
    assert!(!s.tools.overrides[&wash].contains_key("watercolor_strength"));
    assert!(!s.state.brush_settings.as_ref().unwrap().can_undo);
}

#[test]
fn taper_start_drag_after_switching_to_proportional_saves_under_share_key() {
    use crate::BrushSettingsAction::Open;
    let mut s = session(Platform::Gtk);
    let gpen = DefaultBrushPreset::GPen as u32;
    s.select_brush(gpen).unwrap();
    assert_ne!(s.engine.configured_brush().taper.mode, layer_core::TaperMode::Proportional);
    s.dispatch(UiAction::Invoke { command: CommandId::TaperProportional }).unwrap();
    assert_eq!(s.engine.configured_brush().taper.mode, layer_core::TaperMode::Proportional);
    s.dispatch(UiAction::BrushSettings { action: Open }).unwrap();

    let contact = |phase, value| UiAction::ToolSettingContact { id: "taper_start".into(), phase, value, gesture_id: 0 };
    let controls = s.test_controls();
    let taper_ref = controls.find_action(ControlSurface::BrushSettings, &contact(ContactPhase::Down, None))
        .or_else(|| controls.find_action(ControlSurface::ToolPanel, &contact(ContactPhase::Down, None)))
        .or_else(|| controls.find_action(ControlSurface::Toolbar, &contact(ContactPhase::Down, None)))
        .expect("taper_start offer");
    let cid = ContactId::new(1, std::num::NonZeroU64::new(1).unwrap());

    assert!(s.dispatch(ControlInput::down(taper_ref, cid, 0, contact(ContactPhase::Down, Some(0.15)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(cid, contact(ContactPhase::Move, Some(0.25)))).unwrap().control_admitted);
    assert!((s.engine.configured_brush().taper.proportional_shares[0] - 0.25).abs() < 1e-4);
    assert!(!s.tools.overrides.get(&gpen).is_some_and(|m| m.contains_key("taper_start_share") || m.contains_key("taper_start_widths")));

    assert!(s.dispatch(ControlInput::up(cid, contact(ContactPhase::Up, Some(0.35)))).unwrap().control_admitted);
    assert!((s.engine.configured_brush().taper.proportional_shares[0] - 0.35).abs() < 1e-4);
    assert_eq!(s.tools.overrides[&gpen].get("taper_start_share"), Some(&0.35));
    assert_eq!(s.tools.overrides[&gpen].get("taper_start_widths"), None);
}

#[test]
fn working_settings_stay_out_of_brush_history_and_update_default() {
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    let pb = DefaultBrushPreset::Paintbrush as u32;
    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let default_spacing = s.engine.configured_brush().spacing;
    let edited_spacing = (default_spacing + 0.25).min(0.9);
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: edited_spacing }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 144. }).unwrap();
    assert!((s.state.brush.diameter - 144.).abs() < 0.01);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert!((s.engine.configured_brush().spacing - default_spacing).abs() < 1e-4, "Undo reverts spacing");
    assert!((s.state.brush.diameter - 144.).abs() < 0.01, "Undo keeps working Size");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
    assert!((s.engine.configured_brush().spacing - edited_spacing).abs() < 1e-4, "Redo restores spacing");
    assert!((s.state.brush.diameter - 144.).abs() < 0.01, "Redo keeps working Size");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let own = s.state.brush.preset;
    let own_baseline_size = s.tools.defaults(own).unwrap().diameter;
    let new_spacing = (edited_spacing + 0.15).min(0.95);
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: new_spacing }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 210. }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::UpdateDefault }).unwrap();
    assert_eq!(s.tools.defaults(own).unwrap().diameter, own_baseline_size, "Update Default keeps working Size out of baseline");
    assert_eq!(s.tools.defaults(own).unwrap().spacing, new_spacing);
    assert!((s.state.brush.diameter - 210.).abs() < 0.01, "working Size remains active after Update Default");
    assert!(!s.tools.has_changes(own));
}

#[test]
fn pad_stamp_checks_full_key_and_canvas_paper_tile_tracks_drawing_paper() {
    use crate::BrushSettingsAction;
    let mut s = UiSession::blank(StampRecorder::default(), [1000, 1000], Platform::Gtk).unwrap();
    let pb = DefaultBrushPreset::Paintbrush as u32;
    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() } }).unwrap();

    assert!(s.brush_pad_stamp(None).unwrap().is_none());
    let first = s.renderer_mut().requests.last().unwrap().0;
    s.renderer_mut().complete(first, 77);
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.7 }).unwrap();
    let stale_check = s.brush_pad_stamp(None).unwrap();
    assert!(stale_check.is_none(), "mismatched brush key never delivers stale pad pixels");
    let second = s.renderer_mut().requests.last().unwrap().0;
    assert_ne!(first, second);
    s.renderer_mut().complete(second, 144);
    let fresh = s.brush_pad_stamp(None).unwrap().unwrap();
    assert_eq!(fresh.request_id, second);
    assert_eq!(fresh.alpha, vec![144; 4]);

    let tile_key = |s: &UiSession<StampRecorder>| {
        s.state.brush_settings.as_ref().unwrap().texture_well.as_ref().unwrap().pictures.tiles.iter().find(|tile| tile.id.as_ref() == crate::DOCUMENT_PAPER_TEXTURE).unwrap().preview_key.clone()
    };
    let key_before = tile_key(&s);
    let preview_before = s.texture_preview(&key_before).unwrap();
    let paper = crate::occurrence_token(s.engine.document().bottom_paper().unwrap());
    s.dispatch(UiAction::Effect {
        action: EffectAction::Set {
            layer: paper,
            key: "texture".into(),
            value: layer_core::EffectValue::Choice(3),
        },
    })
    .unwrap();
    let key_after = tile_key(&s);
    let preview_after = s.texture_preview(&key_after).unwrap();
    assert_ne!(key_before, key_after, "Canvas paper tile preview_key changes with drawing paper");
    assert_ne!(preview_before, preview_after, "Canvas paper thumbnail pixels change with drawing paper");
}

#[test]
fn a_canvas_paper_tile_key_shows_the_paper_it_names_after_the_drawing_paper_changes() {
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let tile_key = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().texture_well.as_ref().unwrap().pictures.tiles.iter().find(|tile| tile.id.as_ref() == crate::DOCUMENT_PAPER_TEXTURE).unwrap().preview_key.clone();
    let earlier = tile_key(&s);
    let earlier_pixels = s.texture_preview(&earlier).unwrap();
    let paper = crate::occurrence_token(s.engine.document().bottom_paper().unwrap());
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: paper, key: "texture".into(), value: layer_core::EffectValue::Choice(3) } }).unwrap();
    let current = tile_key(&s);
    assert_ne!(earlier, current);
    assert_eq!(s.texture_preview(&earlier).unwrap(), earlier_pixels, "a tile key asked for before the paper changed still gets the paper it names");
    assert_ne!(s.texture_preview(&current).unwrap(), earlier_pixels);
}

#[test]
fn escape_closes_focused_panel_between_pen_pressure_and_brush_settings() {
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::PenPressure);
    assert!(s.state.brush_settings.is_some() && s.state.pressure_calibration.is_some());

    key(&mut s, "Escape", true, false, false);
    assert!(s.state.pressure_calibration.is_none(), "Esc closes Pen Pressure when it was opened last");
    assert!(s.state.brush_settings.is_some(), "Brush Settings stays open");

    invoke(&mut s, CommandId::PenPressure);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Focus { focused: true } }).unwrap();
    key(&mut s, "Escape", true, false, false);
    assert!(s.state.brush_settings.is_none(), "Esc closes Brush Settings when focused over Pen Pressure");
    assert!(s.state.pressure_calibration.is_some(), "Pen Pressure stays open");

    key(&mut s, "Escape", true, false, false);
    assert!(s.state.pressure_calibration.is_none(), "second Esc closes remaining Pen Pressure");
}

#[test]
fn short_multiwindow_viewport_fits_brush_settings_inside_work_area() {
    use crate::BrushSettingsAction;
    let mut desktop = session(Platform::Windows);
    desktop.set_viewport([800., 140.], [800, 140]).unwrap();
    desktop.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    desktop.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::Measure { extent: [560., 620.], viewport: [800., 140.] },
    })
    .unwrap();
    let bounds = desktop.state.brush_settings.as_ref().unwrap().bounds;
    assert!(bounds.height < 120., "short multiwindow fits below 120 dp: {bounds:?}");
    assert!(bounds.y >= 0. && bounds.y + bounds.height <= 140. + 0.5, "stays inside viewport: {bounds:?}");

    let mut phone = session(Platform::Android);
    phone.set_viewport([800., 140.], [800, 140]).unwrap();
    phone.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let pview = phone.state.brush_settings.as_ref().unwrap();
    assert!(pview.phone && !pview.narrow);
    assert!(pview.bounds.y >= 0. && pview.bounds.y + pview.bounds.height <= 140. + 0.5, "phone full-page fits viewport: {:?}", pview.bounds);
}

#[test]
fn tool_set_exposes_shared_tap_action() {
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    let pb = DefaultBrushPreset::Bright as u32;
    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    let selected = s.state.tool_set.subtools.iter().find(|item| item.selected).unwrap();
    assert_eq!(selected.tap_action, Some(UiAction::Invoke { command: CommandId::EditBrush }));
    assert!(s.state.tool_set.subtools.iter().filter(|item| !item.selected).all(|item| item.tap_action.is_none()));
    assert_eq!(
        s.state.tool_panels.tools.subtools.iter().find(|item| item.selected).unwrap().tap_action,
        Some(UiAction::Invoke { command: CommandId::EditBrush })
    );

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let main = s.state.brush_settings.as_ref().unwrap().shown.iter().find(|g| g.section == crate::BrushSettingsSection::Main).unwrap();
    assert_eq!(
        main.rows[..2].iter().map(|r| r.setting.id).collect::<Vec<_>>(),
        vec!["size", "flow"]
    );
}

#[test]
fn floating_brush_settings_drag_avoids_caption_buttons_via_shared_frame() {
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    s.set_viewport([1440., 900.], [1440, 900]).unwrap();
    s.mutate_runtime_layout(|rt| *rt.titlebar_insets = [0., 120., 48.]);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let start = s.state.brush_settings.as_ref().unwrap().bounds;
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::Drag { phase: ContactPhase::Down, position: [start.x + 20., start.y + 20.], viewport: [1440., 900.] },
    })
    .unwrap();
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::Drag { phase: ContactPhase::Move, position: [1400., 10.], viewport: [1440., 900.] },
    })
    .unwrap();
    let placed = s.state.brush_settings.as_ref().unwrap().bounds;
    let caption = Bounds { x: 1440. - 120., y: 0., width: 120., height: 48. };
    assert!(placed.intersection(caption).is_none(), "shared FloatingFrame keeps panel clear of caption buttons: {placed:?}");
}

#[test]
fn watercolor_selection_memory_brush_shape_choice_copy_reset_and_persist() {
    use crate::{BrushSettingsAction, BrushSettingsSection, ToolGroup};
    use layer_core::WatercolorTip;

    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::Invoke { command: CommandId::Brush }).unwrap();
    s.dispatch(UiAction::SelectToolGroup { group: ToolGroup::Watercolor }).unwrap();
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::WatercolorWash as u32);
    assert_eq!(s.state.brush.diameter, 64.0);
    assert_eq!(s.engine.configured_brush().diameter, 64.0);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Filbert as u32 }).unwrap();
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Filbert as u32);
    s.dispatch(UiAction::SelectToolGroup { group: ToolGroup::Paint }).unwrap();
    assert_ne!(s.state.brush.preset, DefaultBrushPreset::Filbert as u32);
    s.dispatch(UiAction::SelectToolGroup { group: ToolGroup::Watercolor }).unwrap();
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Filbert as u32);
    s.dispatch(UiAction::Invoke { command: CommandId::Pencil }).unwrap();
    assert_ne!(s.state.brush.preset, DefaultBrushPreset::Filbert as u32);
    s.dispatch(UiAction::Invoke { command: CommandId::Brush }).unwrap();
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Filbert as u32);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.tip_well.is_none());
    let tip_group = view.group(BrushSettingsSection::Tip).unwrap();
    let tip_choice = tip_group
        .choices
        .iter()
        .find(|c| c.id() == Some("watercolor_tip"))
        .unwrap();
    let ToolOption::Choice { label, items, .. } = &tip_choice.option else { unreachable!() };
    assert_eq!(label.as_ref(), "Brush shape");
    assert_eq!(
        items.iter().map(|i| (i.label.as_ref(), i.selected)).collect::<Vec<_>>(),
        [
            ("Pointed round", false),
            ("Flat", false),
            ("Mop", false),
            ("Rigger", false),
            ("Filbert", true),
        ]
    );

    s.dispatch(UiAction::SetToolSetting { id: "watercolor_tip".into(), value: f32::from(WatercolorTip::Rigger as u8) }).unwrap();
    assert_eq!(s.engine.configured_brush().shape.watercolor_tip, WatercolorTip::Rigger);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let copy_id = s.state.brush.preset;
    assert_eq!(s.engine.configured_brush().shape.watercolor_tip, WatercolorTip::Rigger);
    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(EditingState::restore(&saved, &Localizer::shared(UiLanguage::English))).unwrap();
    restored.dispatch(UiAction::SelectBrush { id: copy_id }).unwrap();
    assert_eq!(restored.engine.configured_brush().shape.watercolor_tip, WatercolorTip::Rigger);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Filbert as u32 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "watercolor_tip".into() } }).unwrap();
    assert_eq!(s.engine.configured_brush().shape.watercolor_tip, WatercolorTip::Filbert);

    for (preset, expected_pull_scale) in [
        (DefaultBrushPreset::WatercolorGlaze, 0.5),
        (DefaultBrushPreset::Charger, 0.68),
    ] {
        s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
        let duplicated_id = s.state.brush.preset;
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Rename { id: duplicated_id, name: format!("Custom {preset:?}") } }).unwrap();
        assert_eq!(s.engine.configured_brush().transport.as_ref().unwrap().pull_scale, expected_pull_scale);
        let persisted = serde_json::to_string(&s.editing_state()).unwrap();
        let mut reopened = session(Platform::Gtk);
        reopened.restore_editing(EditingState::restore(&persisted, &Localizer::shared(UiLanguage::English))).unwrap();
        reopened.dispatch(UiAction::SelectBrush { id: duplicated_id }).unwrap();
        assert_eq!(reopened.engine.configured_brush().transport.as_ref().unwrap().pull_scale, expected_pull_scale);
    }
}

#[test]
fn unreadable_watercolor_shape_recovers_per_setting_on_copy_and_builtin() {
    use crate::BrushSettingsAction;
    use layer_core::WatercolorTip;
    use serde_json::json;

    let english = Localizer::shared(UiLanguage::English);
    let filbert = DefaultBrushPreset::Filbert as u32;

    for bad_tip in [json!(9), json!("future")] {
        let mut s = open_brush_settings(DefaultBrushPreset::Filbert);
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
        let copy_id = s.state.brush.preset;
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Rename { id: copy_id, name: "Studio Filbert".into() } }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 91.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "watercolor_tip".into(), value: f32::from(WatercolorTip::Flat as u8) }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::UpdateDefault }).unwrap();
        assert_eq!(s.engine.configured_brush().shape.watercolor_tip, WatercolorTip::Flat);

        let mut saved = serde_json::to_value(s.editing_state()).unwrap();
        saved["tools"]["brushes"][copy_id.to_string()] = json!({"base": filbert, "name": "Studio Filbert", "settings": {"size": 91.0, "watercolor_tip": bad_tip}});
        let restored_state = EditingState::restore(&saved.to_string(), &english);
        let mut reopened = session(Platform::Gtk);
        reopened.restore_editing(restored_state).unwrap();
        reopened.dispatch(UiAction::SelectBrush { id: copy_id }).unwrap();
        assert_eq!(reopened.state.brush.preset, copy_id);
        assert_eq!(reopened.tools.label(copy_id, &english).as_deref(), Some("Studio Filbert"));
        assert_eq!(reopened.engine.configured_brush().diameter, 91.0);
        assert_eq!(reopened.engine.configured_brush().shape.watercolor_tip, WatercolorTip::Filbert);

        let mut built_in = session(Platform::Gtk);
        built_in.dispatch(UiAction::SelectBrush { id: filbert }).unwrap();
        for (id, value) in [("size", 91.0), ("water_load", 0.5), ("watercolor_strength", 0.6), ("pull", 0.4)] {
            built_in.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
        }
        let mut saved = serde_json::to_value(built_in.editing_state()).unwrap();
        saved["tools"]["overrides"][filbert.to_string()]["watercolor_tip"] = bad_tip;
        let restored_state = EditingState::restore(&saved.to_string(), &english);
        let mut reopened = session(Platform::Gtk);
        reopened.restore_editing(restored_state).unwrap();
        reopened.dispatch(UiAction::SelectBrush { id: filbert }).unwrap();
        let brush = reopened.engine.configured_brush();
        assert_eq!(brush.diameter, 91.0);
        assert_eq!(brush.transport.as_ref().unwrap().water_load, 0.5);
        assert_eq!(brush.wet_mix.amount_of_paint, layer_core::watercolor_paint_amount(0.6));
        assert_eq!(brush.wet_mix.pull, 0.4);
        assert_eq!(brush.shape.watercolor_tip, WatercolorTip::Filbert);
    }
}

#[test]
fn watercolor_brush_shape_is_reachable_through_toolbar_options_on_every_platform() {
    use crate::ToolGroup;
    use layer_core::WatercolorTip;

    let english = Localizer::shared(UiLanguage::English);
    let filbert = DefaultBrushPreset::Filbert as u32;
    for platform in Platform::ALL {
        let mut s = session(platform);
        s.dispatch(UiAction::Invoke { command: CommandId::Brush }).unwrap();
        s.dispatch(UiAction::SelectToolGroup { group: ToolGroup::Watercolor }).unwrap();
        s.dispatch(UiAction::SelectBrush { id: filbert }).unwrap();

        let options = s.state.tool_options();
        let find_shape = |list: &[ToolOption]| {
            list.iter().find_map(|option| match option {
                ToolOption::Choice { id: "watercolor_tip", label, segmented, items, .. } => {
                    Some((label.clone(), *segmented, items.clone()))
                }
                _ => None,
            })
        };
        let (extra_label, extra_segmented, extra_items) = find_shape(&s.state.tool_extra)
            .unwrap_or_else(|| panic!("{platform:?}: watercolor_tip missing from tool_extra"));
        let (opt_label, opt_segmented, opt_items) = find_shape(&options)
            .unwrap_or_else(|| panic!("{platform:?}: watercolor_tip missing from tool_options"));
        assert_eq!(extra_label.as_ref(), "Brush shape", "{platform:?}");
        assert_eq!(opt_label.as_ref(), "Brush shape", "{platform:?}");
        assert!(!extra_segmented && !opt_segmented, "{platform:?}");
        let expected = [
            ("Pointed round", false),
            ("Flat", false),
            ("Mop", false),
            ("Rigger", false),
            ("Filbert", true),
        ];
        assert_eq!(extra_items.iter().map(|i| (i.label.as_ref(), i.selected)).collect::<Vec<_>>(), expected, "{platform:?}");
        assert_eq!(opt_items.iter().map(|i| (i.label.as_ref(), i.selected)).collect::<Vec<_>>(), expected, "{platform:?}");

        let rigger_action = opt_items.iter().find(|i| i.label.as_ref() == "Rigger").unwrap().action.clone();
        let wrapped = s.test_wrap_control(ControlSurface::ToolPanel, rigger_action)
            .unwrap_or_else(|| panic!("{platform:?}: watercolor_tip not offered"));
        s.dispatch(wrapped)
            .unwrap_or_else(|err| panic!("{platform:?}: control rejected watercolor_tip: {err}"));
        assert_eq!(s.engine.configured_brush().shape.watercolor_tip, WatercolorTip::Rigger, "{platform:?}");
        let (_, _, updated_items) = find_shape(&s.state.tool_options()).unwrap();
        assert!(updated_items.iter().any(|i| i.label.as_ref() == "Rigger" && i.selected), "{platform:?}");

        let saved = serde_json::to_string(&s.editing_state()).unwrap();
        let mut reopened = session(platform);
        reopened.restore_editing(EditingState::restore(&saved, &english)).unwrap();
        reopened.dispatch(UiAction::SelectToolGroup { group: ToolGroup::Paint }).unwrap();
        reopened.dispatch(UiAction::SelectBrush { id: filbert }).unwrap();
        assert_eq!(reopened.engine.configured_brush().shape.watercolor_tip, WatercolorTip::Rigger, "{platform:?}");
    }
}

#[test]
fn custom_watercolor_brushes_round_trip_every_focused_control() {
    use crate::BrushSettingsAction;
    let english = Localizer::shared(UiLanguage::English);
    for (preset, edits) in [
        (DefaultBrushPreset::FlatWash, &[("size", 120.0), ("watercolor_strength", 0.7), ("water_load", 0.6), ("angle", 0.5), ("pull", 0.4),
            ("watercolor_character_scale", 1.1), ("watercolor_edge_softness", 0.35), ("watercolor_capacity", 2.0)][..]),
        (DefaultBrushPreset::LiftingBrush, &[("size", 40.0), ("water_load", 0.3), ("pull", 0.8), ("watercolor_character_scale", 0.5),
            ("watercolor_edge_softness", 0.6), ("watercolor_capacity", 1.5)][..]),
    ] {
        let mut s = open_brush_settings(preset);
        for &(id, value) in edits {
            s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap_or_else(|e| panic!("{preset:?} {id}: {e}"));
        }
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
        let copy = s.state.brush.preset;
        let edited = s.engine.configured_brush().clone();
        let saved = serde_json::to_string(&s.editing_state()).unwrap();
        let mut reopened = session(Platform::Gtk);
        reopened.restore_editing(EditingState::restore(&saved, &english)).unwrap();
        for id in [copy, preset as u32] {
            reopened.dispatch(UiAction::SelectBrush { id }).unwrap();
            assert_eq!(as_recipe(reopened.engine.configured_brush()), as_recipe(&edited), "{preset:?} {id}");
            for &(setting, value) in edits {
                let shown = reopened.state.tool_settings.iter().find(|f| f.id == setting).unwrap_or_else(|| panic!("{preset:?} shows {setting}"));
                assert!((shown.value - value).abs() < 1e-5, "{preset:?} {setting}: {} vs {value}", shown.value);
            }
        }
        let colourless = preset == DefaultBrushPreset::LiftingBrush;
        assert_eq!(reopened.state.tool_settings.iter().any(|f| f.id == "watercolor_strength"), !colourless, "{preset:?}");
        assert_eq!(reopened.engine.configured_brush().wet_mix.dilution, if colourless { 1.0 } else { 0.0 }, "{preset:?}");
    }
}

#[test]
fn fall_off_comes_back_after_zero_and_follows_a_fade_added_by_distance() {
    let mut s = session(Platform::Gtk);
    let set = |s: &mut UiSession<Recorder>, id: &str, value: f32| s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
    let ink = |s: &UiSession<Recorder>, target| s.engine.configured_brush().mappings.iter()
        .filter(|rule| rule.sensor == layer_core::BrushSensor::StrokeDiameters && rule.target == target).cloned().collect::<Vec<_>>();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Sumi as u32 }).unwrap();
    let stock = ink(&s, layer_core::BrushTarget::GrainFillGaps);
    set(&mut s, "falloff_distance", 0.0);
    assert_ne!(ink(&s, layer_core::BrushTarget::GrainFillGaps), stock);
    set(&mut s, "falloff_distance", 42.0);
    assert_eq!(ink(&s, layer_core::BrushTarget::GrainFillGaps), stock);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::DryFlat as u32 }).unwrap();
    let both = |s: &UiSession<Recorder>| ["falloff_distance", "second_falloff_distance"].map(|id| crate::tool_settings::value(s.engine.configured_brush(), id).unwrap());
    let stock = both(&s);
    for (value, share) in [(stock[0] * 0.5, 0.5), (0.0, 0.0), (stock[0], 1.0)] {
        set(&mut s, "falloff_distance", value);
        assert!(both(&s).iter().zip(stock).all(|(now, stock)| (now - stock * share).abs() < 1e-3), "both tips dry together: {:?}", both(&s));
    }

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    set(&mut s, "falloff_distance", 6.0);
    set(&mut s, "opacity@distance", -0.6);
    let faded = ink(&s, layer_core::BrushTarget::Opacity);
    assert_eq!((faded.len(), faded[0].input_max, s.engine.configured_brush().path.falloff_distance), (1, 6.0, 0.0));
}

#[test]
fn watercolor_character_scales_texture_by_preset_ratios_and_survives_duplication_and_reopen() {
    use crate::{BrushSettingsAction, BrushSettingsSection};

    let english = Localizer::shared(UiLanguage::English);
    let russian = Localizer::shared(UiLanguage::Russian);
    assert_eq!(
        crate::tools::brush_label_localized(DefaultBrushPreset::Mop as u32, &russian).as_deref(),
        Some("Широкая заливка")
    );

    let mut s = open_brush_settings(DefaultBrushPreset::WetWatercolor);
    let setting = s.state.tool_settings.iter().find(|f| f.id == "watercolor_character_scale").unwrap();
    assert_eq!(setting.label.as_ref(), "Character");
    assert_eq!(setting.group_id, "tool-setting-group-watercolor");
    assert!((setting.value - 0.6).abs() < 1e-6);
    let view = s.state.brush_settings.as_ref().unwrap();
    let watercolor = view.group(BrushSettingsSection::Watercolor).unwrap();
    for id in ["watercolor_character_scale", "watercolor_edge_softness", "watercolor_capacity"] {
        assert!(watercolor.rows.iter().any(|r| r.setting.id == id && r.basic), "{id}");
    }
    assert!(view.sections.iter().flat_map(|g| &g.rows).any(|r| r.setting.id == "pull" && r.basic));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "character".into() } }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().shown.iter().flat_map(|g| &g.rows).any(|r| r.setting.id == "watercolor_character_scale"));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: String::new() } }).unwrap();

    let texture = |s: &UiSession<Recorder>| {
        let contact = s.engine.configured_brush().contact.unwrap();
        [contact.fiber_strength, contact.ridge, contact.hair_drag]
    };
    let expected = [0.25 * 1.2, 0.6 * 2.0, 1.0 * 2.0];
    let near = |actual: [f32; 3]| actual.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-5);
    s.dispatch(UiAction::SetToolSetting { id: "watercolor_character_scale".into(), value: 1.2 }).unwrap();
    assert!(near(texture(&s)), "{:?}", texture(&s));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let copy_id = s.state.brush.preset;
    assert!(near(texture(&s)), "{:?}", texture(&s));

    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(EditingState::restore(&saved, &english)).unwrap();
    reopened.dispatch(UiAction::SelectBrush { id: copy_id }).unwrap();
    assert!(near(texture(&reopened)), "{:?}", texture(&reopened));
}

#[test]
fn brush_settings_opens_below_the_header_in_small_desktop_and_phone_windows() {
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    s.set_viewport([480., 800.], [480, 800]).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let layout = s.layout([480., 800.]);
    let top = layout.groups.iter().map(|group| group.bounds.y).fold(layout.work_area.y, f32::min);
    let view = s.state.brush_settings.clone().unwrap();
    assert!(!view.phone && layout.work_area.y > top + crate::BRUSH_SETTINGS_HEIGHT * 0.25, "the docked panels push the canvas down in a 480x800 window: {layout:?}");
    assert!((view.bounds.y - top - 12.).abs() < 0.5 && (view.bounds.height - crate::BRUSH_SETTINGS_HEIGHT).abs() < 0.5,
        "Brush Settings floats over the docked panels from below the header at full height, not below the canvas top: {:?}", view.bounds);
    assert!(view.bounds.y + view.bounds.height <= layout.status.y, "it stays above the status line: {:?}", view.bounds);

    let mut s = session(Platform::Gtk);
    s.set_viewport([360., 640.], [360, 640]).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    let layout = s.layout([360., 640.]);
    let top = layout.groups.iter().map(|group| group.bounds.y).fold(layout.work_area.y, f32::min);
    match s.phone_layout() {
        Some(phone) => {
            let sheet = phone.sheet_layout(true);
            assert!(view.phone && !view.narrow && (view.bounds.height - sheet.open.height).abs() < 1.0, "phone windows keep the bottom sheet: {view:?}");
        }
        None => assert!((view.bounds.y - top - 12.).abs() < 0.5 && view.bounds.height >= (layout.status.y - top - 24.).min(crate::BRUSH_SETTINGS_HEIGHT) - 0.5,
            "a 360x640 desktop window gives Brush Settings the height below the header: {:?}", view.bounds),
    }
}

#[test]
fn stale_header_and_row_menu_actions_cannot_mutate_the_next_brush() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let brush_a = s.state.brush.preset;
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::CancelRename }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.45 }).unwrap();
    let view_a = s.state.brush_settings.clone().unwrap();
    let controls_a = s.test_controls();
    let stale_header_actions: Vec<_> = view_a.menu.sections.iter().flatten()
        .filter(|item| item.enabled)
        .filter_map(|item| item.action.as_ref().and_then(|a| controls_a.wrap_action(ControlSurface::BrushSettings, a.clone())))
        .collect();
    let stale_row_actions: Vec<_> = view_a.row("spacing").unwrap().menu.iter()
        .filter_map(|item| match item { crate::BrushRowMenuItem::Action { action, .. } => controls_a.wrap_action(ControlSurface::BrushSettings, action.clone()), _ => None })
        .collect();
    let stale_slider = controls_a.wrap_action(
        ControlSurface::BrushSettings,
        UiAction::SetToolSetting { id: "spacing".into(), value: 0.9 },
    ).unwrap();

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let brush_b = s.state.brush.preset;
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::CancelRename }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.30 }).unwrap();
    assert_ne!(brush_a, brush_b);

    for stale in stale_header_actions.into_iter().chain(stale_row_actions).chain([stale_slider]) {
        s.dispatch(stale).unwrap();
    }
    assert_eq!(s.state.brush.preset, brush_b);
    assert!(s.tools.brushes.contains_key(&brush_b));
    assert!((s.state.brush_settings.as_ref().unwrap().row("spacing").unwrap().setting.value - 0.30).abs() < 1e-4);
}

#[test]
fn brush_settings_search_finds_rows_by_the_words_other_apps_use() {
    use crate::BrushSettingsAction;
    let mut sessions: Vec<_> = [DefaultBrushPreset::Paintbrush, DefaultBrushPreset::TeaGouacheWash, DefaultBrushPreset::BrushedInk]
        .into_iter().map(open_brush_settings).collect();
    let mut found = |query: &str| sessions.iter_mut().flat_map(|s| {
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: query.into() } }).unwrap();
        let view = s.state.brush_settings.clone().unwrap();
        view.shown.iter().flat_map(|group| group.rows.iter().map(|row| row.setting.id.to_string())
            .chain(group.choices.iter().filter_map(|choice| match &choice.option {
                ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } => Some(id.to_string()),
                _ => None,
            }))
            .chain(group.show_well.then(|| format!("{:?}", group.section)))).collect::<Vec<_>>()
    }).collect::<Vec<_>>();
    for (query, expected) in [
        ("jitter", "size_jitter"), ("scatter", "scatter_across"), ("grain", "grain_depth"), ("dual brush", "second_mode"),
        ("wet edges", "wet_edge"), ("build-up", "timed_emission"), ("airbrush", "timed_emission"), ("fall off", "falloff_distance"),
        ("streamline", "smoothing_strength"), ("minimum diameter", "size"), ("dry brush", "Texture"),
        ("spatter", "second_mode"), ("movement", "grain_placement"), ("depth", "grain_depth"), ("timed emission", "timed_emission"),
    ] {
        let ids = found(query);
        assert!(ids.iter().any(|id| id == expected), "searching {query:?} finds {expected}: {ids:?}");
    }
}

#[test]
fn brush_settings_search_empty_state_reports_no_match_and_covers_wells_and_pen() {
    use crate::{BrushSettingsAction, BrushSettingsSection, BrushTipShape};
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "zzzz_no_such_setting".into() } }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.shown.is_empty());
    assert_eq!(view.empty_message, s.localization().text(MessageId::BRUSH_SETTINGS_NO_MATCH));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "shape".into() } }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.shown.iter().any(|g| g.section == BrushSettingsSection::Tip && g.show_well));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "texture".into() } }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.shown.iter().any(|g| g.section == BrushSettingsSection::Texture && g.show_well));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "pressure".into() } }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.shown.iter().any(|g| g.section == BrushSettingsSection::Pen && g.show_well));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: String::new() } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetTipShape { target: crate::TipTarget::Primary, shape: BrushTipShape::Images } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "repeat".into() } }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.shown.iter().any(|g| g.section == BrushSettingsSection::Tip && g.show_well));
}

#[test]
fn brush_name_check_validates_blank_long_and_taken_names() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_settings(DefaultBrushPreset::Bright);
    assert!(s.state.brush_settings.as_ref().unwrap().name_check.is_none());
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    let check = view.name_check.as_ref().unwrap();
    assert!(check.error("").is_some());
    assert!(check.error("   ").is_some());
    assert!(check.error(&"a".repeat(61)).is_some());
    assert!(check.error("Brightling").is_some());
    assert!(check.error("brightling").is_some());
    assert!(check.error(&view.title).is_none());
    assert!(check.error("Fresh Custom Brush").is_none());
}

#[test]
fn plain_title_click_without_dragging_does_not_save_workspace_position() {
    use crate::{BrushSettingsAction, ContactPhase};
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let viewport = [1600.0, 1000.0];
    s.set_viewport(viewport, [1600, 1000]).unwrap();
    assert!(s.state.workspace.layout.brush_settings_position.is_none());
    let before = s.state.brush_settings.as_ref().unwrap().bounds;
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Down, position: [420.0, 112.0], viewport } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Move, position: [422.0, 113.0], viewport } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Up, position: [422.0, 113.0], viewport } }).unwrap();
    assert!(s.state.workspace.layout.brush_settings_position.is_none());
    assert_eq!(s.state.brush_settings.as_ref().unwrap().bounds, before);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Down, position: [420.0, 112.0], viewport } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Move, position: [460.0, 140.0], viewport } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Up, position: [460.0, 140.0], viewport } }).unwrap();
    assert!(s.state.workspace.layout.brush_settings_position.is_some());
}

#[test]
fn parked_paper_sync_merges_only_completed_entry_respects_eviction_and_does_zero_reuploads() {
    use crate::paper_library::{PaperEntry, PaperRequest, PaperResult};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

    #[derive(Clone, Default)]
    struct CountingRenderer(Arc<AtomicUsize>);
    impl CanvasRenderer for CountingRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { layer_render::WetStatus::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), std::io::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), std::io::Error> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), std::io::Error> { Ok(()) }
    }

    let uploads = Arc::new(AtomicUsize::new(0));
    let mut tab_b = UiSession::blank_localized(CountingRenderer(uploads.clone()), [1400, 900], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
    tab_b.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    tab_b.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();

    let warm_pixels: Arc<[u8]> = vec![200u8; 256].into();
    let warm_id = layer_core::tip_masks::tip_identity(16, 16, &warm_pixels);
    let warm_entry = PaperEntry {
        id: warm_id.clone(),
        name: "WarmTip".into(),
        bytes: 256,
        preview: vec![128; (layer_core::tip_masks::TIP_PREVIEW_SIZE * layer_core::tip_masks::TIP_PREVIEW_SIZE) as usize].into(),
    };
    tab_b.tip_imported(None, vec![warm_entry.clone()], &warm_id, (layer_core::tip_masks::PictureKind::Gray, 16, 16, warm_pixels)).unwrap();
    let newer_id = "fedcba9876543210".repeat(4);
    let newer_entry = PaperEntry { id: newer_id.clone(), name: "NewerActiveTip".into(), ..warm_entry.clone() };
    tab_b.set_tip_library(vec![warm_entry.clone(), newer_entry]).unwrap();

    let warm_tex = gray_texture_source(90);
    let warm_tex_id = crate::paper_library::paper_identity(&warm_tex).unwrap();
    let warm_tex_mask = crate::paper_library::texture_mask(&warm_tex);
    let warm_tex_entry = PaperEntry {
        id: warm_tex_id.clone(),
        name: "WarmTex".into(),
        bytes: 256,
        preview: vec![90; layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE].into(),
    };
    tab_b.paper_imported(None, None, vec![warm_tex_entry], &warm_tex_id, warm_tex, warm_tex_mask).unwrap();

    uploads.store(0, Ordering::Relaxed);
    let parked_pixels: Arc<[u8]> = vec![150u8; 256].into();
    let parked_id = layer_core::tip_masks::tip_identity(16, 16, &parked_pixels);
    let parked_entry = PaperEntry { id: parked_id.clone(), name: "Sparkle".into(), ..warm_entry.clone() };
    let result = PaperResult::TipImported(parked_id.clone(), layer_core::tip_masks::PictureKind::Gray, 16, 16, parked_pixels, vec![warm_entry, parked_entry]);
    let sync = result.sync_payload(Some(&PaperRequest::ImportTip));
    let _ = tab_b.apply_parked_paper_sync(sync);
    assert_eq!(uploads.load(Ordering::Relaxed), 0, "parked sync with warm caches must do zero GPU re-uploads");
    tab_b.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Pictures { library: crate::BrushPictureLibrary::SecondTip } }).unwrap();
    let tiles = &tab_b.state.brush_settings.as_ref().unwrap().pictures(crate::BrushPictureLibrary::SecondTip).unwrap().tiles;
    assert!(tiles.iter().any(|t| t.label.as_ref() == "Sparkle"));
    assert!(tiles.iter().any(|t| t.label.as_ref() == "NewerActiveTip"), "parked sync must not clobber newer active entries");

    for shade in [10u8, 20, 30, 40] {
        let src = gray_texture_source(shade);
        let pid = crate::paper_library::paper_identity(&src).unwrap();
        let mask = crate::paper_library::texture_mask(&src);
        let entry = PaperEntry {
            id: pid.clone(),
            name: format!("Paper{shade}"),
            bytes: 256,
            preview: vec![shade; layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE].into(),
        };
        let sync = PaperResult::Imported(None, pid, src, mask, vec![entry]).sync_payload(Some(&PaperRequest::Import { layer: None }));
        let _ = tab_b.apply_parked_paper_sync(sync);
    }
    assert_eq!(uploads.load(Ordering::Relaxed), 0, "parked paper syncs must do zero GPU re-uploads");
    assert!(tab_b.papers.image(&warm_tex_id).is_none(), "image cache eviction limit must still apply");
}

#[test]
fn pen_amount_reset_resets_only_that_dynamic_leaving_base_and_siblings_intact() {
    use crate::{BrushSettingsAction, PenInput};
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 88.0 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetPenAmount { setting: "size".into(), input: PenInput::Pressure, amount: 0.75 } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetPenAmount { setting: "size".into(), input: PenInput::Tilt, amount: 0.55 } }).unwrap();

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "size@pressure".into() } }).unwrap();
    let brush = s.engine.configured_brush();
    assert!((brush.diameter - 88.0).abs() < 0.01, "base size must not reset when resetting size@pressure");
    assert!((crate::tool_settings::value(brush, "size@tilt").unwrap() - 0.55).abs() < 0.01, "sibling dynamic must stay intact");
    let default_pressure = crate::tool_settings::value(&s.tools.type_defaults(s.state.brush.preset).unwrap(), "size@pressure").unwrap();
    assert!((crate::tool_settings::value(brush, "size@pressure").unwrap() - default_pressure).abs() < 0.01);
}

#[test]
fn cancelling_curve_drag_with_escape_restores_brush_history_and_redo() {
    use crate::{BrushSettingsAction, ContactPhase, CurveEditorAction, CurveEditorTarget, PenInput};
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.25 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().can_redo);

    let epoch = s.state.brush_settings.as_ref().unwrap().pen.active.iter()
        .find(|i| i.input == PenInput::Pressure).unwrap().curve.controls.epoch;
    let target = CurveEditorTarget::BrushInput { key: PenInput::Pressure.into() };
    s.dispatch(UiAction::CurveEditor {
        target: target.clone(),
        action: CurveEditorAction::Contact { epoch, phase: ContactPhase::Down, point: [100.0, 100.0], extent: [200.0, 200.0], pick_radius: None, contact: None },
    }).unwrap();
    s.dispatch(UiAction::CurveEditor {
        target: target.clone(),
        action: CurveEditorAction::Contact { epoch, phase: ContactPhase::Move, point: [100.0, 40.0], extent: [200.0, 200.0], pick_radius: None, contact: None },
    }).unwrap();
    s.dispatch(UiAction::CurveEditor {
        target,
        action: CurveEditorAction::Key { epoch, key_event: "Escape".into(), pressed: true, repeat: false, modifiers: Default::default() },
    }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().can_redo, "cancelling curve drag must preserve Redo");
}

#[test]
fn brush_settings_search_hides_invisible_tip_tiles_and_still_finds_taper_under_smoothing() {
    use crate::{BrushSettingsAction, BrushSettingsSection};
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    assert_eq!(s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Smoothing).unwrap().label.as_ref(), "Smoothing and taper");
    for section in BrushSettingsSection::ALL {
        assert!(section.icon().starts_with("layer-") && section.icon().ends_with("-symbolic"), "{section:?}");
    }
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "Splatter".into() } }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().shown.is_empty(), "hidden tip tiles must not match on Round brush");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "taper".into() } }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().shown.iter().any(|g| g.section == BrushSettingsSection::Smoothing),
        "searching for taper must still find taper controls on Smoothing");
}

#[test]
fn brush_settings_opens_centered_on_canvas_first_time_and_honors_saved_position() {
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    s.set_viewport([1440., 1200.], [1440, 1200]).unwrap();
    assert!(s.state.workspace.layout.brush_settings_position.is_none());
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let canvas = s.layout([1440., 1200.]).work_area;
    let bounds = s.state.brush_settings.as_ref().unwrap().bounds;
    let expected_x = (canvas.x + (canvas.width - bounds.width) * 0.5).round();
    let expected_y = (canvas.y + (canvas.height - bounds.height) * 0.5).round();
    assert!((bounds.x - expected_x).abs() <= 1.0 && (bounds.y - expected_y).abs() <= 1.0,
        "first open must center on canvas {canvas:?}, got {bounds:?}");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    s.mutate_session(|m| m.workspace.layout.brush_settings_position = Some([220.0, 120.0])).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let saved = s.state.brush_settings.as_ref().unwrap().bounds;
    assert!((saved.x - 220.0).abs() <= 1.0 && (saved.y - 120.0).abs() <= 1.0,
        "remembered position must win when present, got {saved:?}");
}

#[test]
fn saved_brush_size_above_slider_max_round_trips_through_workspace_and_pack() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SetBrushSize { value: 6400.0 }).unwrap();
    assert_eq!(s.state().brush.diameter, 6400.0);
    assert!(s.dispatch(UiAction::SetBrushSize { value: 10_001.0 }).is_err());
    assert!(s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 10_001.0 }).is_err());
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 10_000.0 }).unwrap();
    assert_eq!(s.state().brush.diameter, 10_000.0);

    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut restored: crate::EditingState = serde_json::from_str(&saved).unwrap();
    restored.tools.drop_unreadable();
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(restored).unwrap();
    assert_eq!(reopened.state().brush.diameter, 10_000.0);

    let pack = reopened.tools.capture_brush_pack(
        &crate::BrushExportTarget::Brush { id: reopened.state().brush.preset },
        &Localizer::shared(UiLanguage::English),
    ).unwrap();
    assert_eq!(read_again(&pack).brushes[0].painted().unwrap().diameter, 10_000.0);
}

#[test]
fn resetting_taper_from_brush_settings_restores_the_brush_default() {
    use crate::{BrushSettingsAction, BrushSettingsSection};
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    assert_eq!(s.engine.configured_brush().taper.mode, layer_core::TaperMode::Auto);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Smoothing } }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::TaperFixed }).unwrap();
    assert_eq!(s.engine.configured_brush().taper.mode, layer_core::TaperMode::Fixed);

    let reset = {
        let view = s.state.brush_settings.as_ref().unwrap();
        let choice = view.choice_or_order("taper").expect("taper choice in Smoothing");
        assert!(choice.changed);
        match &choice.menu[0] {
            crate::BrushRowMenuItem::Action { action, .. } => action.clone(),
            other => panic!("expected reset action, got {other:?}"),
        }
    };
    assert!(matches!(&reset, UiAction::ResetToolSetting { id } if id == "taper"), "{reset:?}");
    let reset = s.test_wrap_control(ControlSurface::BrushSettings, reset).unwrap();
    s.dispatch(reset).unwrap();
    assert_eq!(s.engine.configured_brush().taper.mode, layer_core::TaperMode::Auto);
    assert!(!s.state.brush_settings.as_ref().unwrap().choice_or_order("taper").unwrap().changed);
    assert!(s.tools.overrides.get(&(DefaultBrushPreset::GPen as u32)).is_none_or(|o| !o.contains_key("taper")));

    s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
    assert!(s.dispatch(UiAction::ResetToolSetting { id: "taper".into() }).is_err());
}

#[test]
fn saved_values_for_settings_a_preset_no_longer_has_are_kept_and_skipped() {
    let id = DefaultBrushPreset::OpaqueGouache as u32;
    let settings = std::collections::BTreeMap::from([("paint".to_string(), 0.0), ("pressure_refill".to_string(), 1.0), ("flow".to_string(), 0.5)]);
    let mut tools = crate::tools::ToolMemory::default();
    tools.overrides.insert(id, settings.clone());
    assert_eq!(tools.brush(id).unwrap().flow, 0.5);
    tools.drop_unreadable();
    assert_eq!(tools.overrides.get(&id), Some(&settings));

    let dry_ink = DefaultBrushPreset::FlyingWhite as u32;
    let ink = layer_core::default_brush(DefaultBrushPreset::BrushedInk);
    let mut settings: std::collections::BTreeMap<String, f32> = tool_settings::controls(DefaultBrushPreset::BrushedInk as u32, &ink, &Localizer::shared(UiLanguage::English))
        .into_iter().filter_map(|control| Some((control.id.to_string(), tool_settings::value(&ink, control.id)?))).collect();
    settings.extend([("breakup".to_string(), 0.6), ("breakup_speed".to_string(), 12.0), ("opacity".to_string(), 0.5)]);
    tools.overrides.insert(dry_ink, settings.clone());
    let brush = tools.brush(dry_ink).unwrap();
    assert_eq!((brush.opacity, brush.contact), (0.5, None));
    assert_eq!(brush.tip, layer_core::default_brush(DefaultBrushPreset::FlyingWhite).tip);
    tools.drop_unreadable();
    assert_eq!(tools.overrides.get(&dry_ink), Some(&settings));
}

#[test]
fn brush_type_tooltips_match_approved_english_and_exist_in_every_language() {
    use crate::{BrushSettingsAction, BrushType, UiLanguage};
    let expected = [
        (BrushType::Stamp, "A stamp image is placed over and over along the stroke, at a set distance apart. Close together, the stamps overlap into a solid line. Pen pressure, tilt and speed can change the size, rotation and opacity of each stamp, and jitter adds random variation."),
        (BrushType::DryMedia, "Graphite simulation, also used for charcoal, chalk and crayon. A pressure map is calculated from a 3D pen tip and a height map of the paper, so light strokes only color the raised grain. A non-linear contact equation simulates the hardness of the material: hard pencils need more pressure to make a dark mark."),
        (BrushType::Ink, "A nib shape is swept along the stroke to draw one continuous line, instead of a row of stamps. Pressure changes the size of the nib, which sets the width of the line. A flat, angled nib draws thick lines in one direction and thin lines in the other, like a calligraphy pen."),
        (BrushType::Watercolor, "Live fluid simulation, 60 steps a second. A lattice Boltzmann solver moves water through the paper in cells 4-8 pixels wide. A second, coarser solver in the Stable Fluids family pushes open puddles around."),
        (BrushType::Blender, "Smears the color already on the layer, without adding any of its own. Each point under the brush takes color from where the brush just came from, so colors stretch along the stroke and mix with what is there."),
        (BrushType::Liquify, "Warps the image instead of painting on it. Each stroke changes a displacement map, which stores how far every point has moved. The image is always redrawn from the original using that map, so going over the same area many times doesn't blur it."),
    ];
    let english = Localizer::shared(UiLanguage::English);
    for (kind, text) in expected {
        assert_eq!(english.text(kind.about()).as_ref(), text, "{kind:?}");
    }
    for lang in UiLanguage::ALL {
        let loc = Localizer::shared(lang);
        for kind in BrushType::ALL {
            let text = loc.text(kind.about());
            assert!(!text.is_empty(), "{lang:?} {kind:?}");
            if lang != UiLanguage::English {
                assert_ne!(text.as_ref(), english.text(kind.about()).as_ref(), "untranslated {lang:?} {kind:?}");
            }
        }
    }
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let kind = s.state.brush_settings.as_ref().unwrap().brush_type.as_ref().unwrap();
    assert_eq!(kind.description.as_ref(), english.text(kind.current.about()).as_ref());
    assert_eq!(kind.options.len(), BrushType::ALL.len() + 1);
    for option in &kind.options {
        let procreate = matches!(option.action, UiAction::BrushSettings { action: BrushSettingsAction::SetStampStyle { procreate: true } });
        let about = if procreate { MessageId::BRUSH_SETTINGS_TYPE_ABOUT_STAMP_PROCREATE } else { option.kind.about() };
        assert_eq!(option.description.as_ref(), english.text(about).as_ref());
    }
}

#[test]
fn dynamics_section_uses_pressure_icon_dynamics_label_and_folds_inputs_with_search_override() {
    use crate::{BrushCurveKey, BrushSettingsAction, BrushSettingsSection, PenInput, UiLanguage};

    assert_eq!(BrushSettingsSection::Pen.icon(), "layer-pen-pressure-symbolic");
    assert_eq!(serde_json::to_string(&BrushSettingsSection::Pen).unwrap(), "\"pen\"");
    assert_eq!(serde_json::from_str::<BrushSettingsSection>("\"pen\"").unwrap(), BrushSettingsSection::Pen);
    let english = Localizer::shared(UiLanguage::English);
    assert_eq!(english.text(MessageId::BRUSH_SETTINGS_SECTION_PEN).as_ref(), "Dynamics");
    assert_eq!(english.text(MessageId::BRUSH_SETTINGS_PEN_NOT_USED).as_ref(), "Not used");
    for lang in UiLanguage::ALL {
        let loc = Localizer::shared(lang);
        assert!(!loc.text(MessageId::BRUSH_SETTINGS_SECTION_PEN).is_empty(), "{lang:?}");
        assert!(!loc.text(MessageId::BRUSH_SETTINGS_PEN_NOT_USED).is_empty(), "{lang:?}");
    }

    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Pen } }).unwrap();

    let view = s.state.brush_settings.as_ref().unwrap();
    let group = view.sections.iter().find(|g| g.section == BrushSettingsSection::Pen).unwrap();
    assert_eq!(group.label.as_ref(), "Dynamics");
    assert_eq!(group.icon, "layer-pen-pressure-symbolic");
    let pressure = view.pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap();
    assert!(!pressure.expanded, "inputs in use start folded");
    assert!(pressure.summary.iter().any(|value| value.starts_with("Brush size") && value.ends_with('%')), "folded summary: {:?}", pressure.summary);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::TogglePenInput { input: PenInput::Pressure } }).unwrap();
    let pressure = s.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap();
    assert!(pressure.expanded);
    assert!(pressure.summary.is_empty(), "open input with bindings clears summary");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::TogglePenInput { input: PenInput::Pressure } }).unwrap();
    let pressure = s.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap();
    assert!(!pressure.expanded);
    assert!(pressure.summary.iter().any(|value| value.starts_with("Brush size")));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::OpenPenInput { input: PenInput::Tilt } }).unwrap();
    let tilt = s.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Tilt).unwrap();
    assert!(tilt.expanded);
    assert_eq!(tilt.summary, [Arc::from("Not used")]);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::TogglePenInput { input: PenInput::Tilt } }).unwrap();
    let pen = &s.state.brush_settings.as_ref().unwrap().pen;
    assert!(!pen.active.iter().any(|i| i.input == PenInput::Tilt), "folding empty unchanged input returns it to More inputs");
    assert!(pen.unused.iter().any(|i| i.input == PenInput::Tilt));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::OpenPenInput { input: PenInput::Tilt } }).unwrap();
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::SetPenCurve {
            key: BrushCurveKey::Input(PenInput::Tilt),
            points: vec![[0.0, 0.0], [0.5, 0.75], [1.0, 1.0]],
        },
    }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::TogglePenInput { input: PenInput::Tilt } }).unwrap();
    let tilt = s.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Tilt).unwrap();
    assert!(!tilt.expanded);
    assert_eq!(tilt.summary, [Arc::from("Curve")]);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "Brush size".into() } }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.shown.iter().any(|g| g.section == BrushSettingsSection::Pen));
    let pressure = view.pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap();
    assert!(pressure.expanded, "active search unfolds matching folded inputs");
    assert!(pressure.summary.is_empty());

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: String::new() } }).unwrap();
    let pressure = s.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap();
    assert!(!pressure.expanded, "clearing search restores prior fold state");
    assert!(pressure.summary.iter().any(|value| value.starts_with("Brush size")));

    for query in ["dynamics", "pen"] {
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: query.into() } }).unwrap();
        assert!(s.state.brush_settings.as_ref().unwrap().shown.iter().any(|g| g.section == BrushSettingsSection::Pen), "{query}");
    }
}

#[test]
fn the_taper_eye_shows_and_hides_the_menu_and_saved_panel_lists_stay_as_they_are() {
    use crate::{BrushSettingsAction, BrushSettingsSection, ToolPanelRow};

    let mut s = session(Platform::Gtk);
    let gpen = DefaultBrushPreset::GPen as u32;
    s.select_brush(gpen).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    let main = view.group(BrushSettingsSection::Main).unwrap();
    let main_taper = main.choices.iter().find(|c| c.id() == Some(tool_settings::TAPER)).expect("Taper mirrored on Main");
    assert_eq!(main_taper.in_tool_panel, Some(true));
    assert!(!main_taper.panel_tooltip.is_empty());
    let has_panel_taper = |s: &UiSession<Recorder>| {
        s.state.tool_settings_panel().rows.iter().any(|row| {
            matches!(row, ToolPanelRow::Option(crate::ToolOption::Choice { id: "taper", .. }, _))
        })
    };
    assert!(has_panel_taper(&s));

    s.dispatch(UiAction::Invoke { command: CommandId::TaperOff }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert_eq!(view.changes, 1, "mirrored Taper on Main must not double-count changes");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "taper".into() } }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    let taper_matches: usize = view.shown.iter().map(|g| g.choices.iter().filter(|c| c.id() == Some(tool_settings::TAPER)).count()).sum();
    assert_eq!(taper_matches, 1, "search deduplicates mirrored Taper between Main and Smoothing");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: String::new() } }).unwrap();

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: tool_settings::TAPER.into() } }).unwrap();
    assert!(!has_panel_taper(&s), "turning off Taper eye hides it from Tool panel");
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(!view.group(BrushSettingsSection::Main).unwrap().choices.iter().any(|c| c.id() == Some(tool_settings::TAPER)));
    let smoothing_taper = view.group(BrushSettingsSection::Smoothing).unwrap().choices.iter().find(|c| c.id() == Some(tool_settings::TAPER)).unwrap();
    assert_eq!(smoothing_taper.in_tool_panel, Some(false));

    let mut saved = s.editing_state();
    saved.tools.panel.insert(gpen, vec!["hardness".into(), "unknown_future_id".into()]);
    let before_panel = saved.tools.panel.clone();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(saved).unwrap();
    restored.select_brush(gpen).unwrap();
    let keys = restored.state.key_settings.as_ref().unwrap();
    assert!(keys.contains(&"hardness"));
    assert!(!keys.contains(&tool_settings::TAPER), "explicit saved panel list is preserved without re-injecting defaults");
    assert_eq!(restored.tools.panel, before_panel, "reading saved panel list never rewrites it");
}

#[test]
fn angle_follows_alone_decides_what_turns_the_tip() {
    use crate::BrushSettingsSection;
    let mut s = open_brush_settings(DefaultBrushPreset::HogFlat);
    s.dispatch(UiAction::SetToolSetting { id: "angle_follow".into(), value: 1.0 }).unwrap();
    assert!(!s.engine.configured_brush().shape.initial_direction, "Stroke direction turns Oil Paint with the stroke");
    let items = |s: &UiSession<Recorder>| {
        s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Tip).unwrap().choices.iter().find_map(|choice| match &choice.option {
            ToolOption::Choice { id: "angle_follow", items, .. } => Some(items.iter().map(|item| (item.label.to_string(), item.selected)).collect::<Vec<_>>()),
            _ => None,
        }).unwrap()
    };
    let labels = |items: Vec<(String, bool)>| items.into_iter().map(|(label, _)| label).collect::<Vec<_>>();
    assert_eq!(labels(items(&s)), ["Fixed", "Stroke direction", "Stroke start", "Pen tilt", "Pen twist"]);
    for (value, label) in [(4u8, "Stroke start"), (0, "Fixed"), (2, "Pen tilt"), (3, "Pen twist"), (1, "Stroke direction")] {
        s.dispatch(UiAction::SetToolSetting { id: "angle_follow".into(), value: f32::from(value) }).unwrap();
        let brush = s.engine.configured_brush();
        assert_eq!(tool_settings::value(brush, "angle_follow"), Some(f32::from(value)), "{label}");
        assert_eq!(brush.shape.initial_direction, value == 4, "{label}");
        assert_eq!(items(&s).into_iter().filter(|(_, selected)| *selected).map(|(shown, _)| shown).collect::<Vec<_>>(), [label]);
    }
    let follows = tool_settings::choice("angle_follow").unwrap();
    for preset in DefaultBrushPreset::ALL {
        let brush = layer_core::default_brush(preset);
        if !follows.applies(&brush) { continue; }
        let offered = follows.options_for(&brush).iter().any(|(value, _)| *value == 4);
        assert_eq!(offered, brush.is_stamp(), "{preset:?}");
        let turns_with_stroke = brush.shape.follow_direction > 0.5 && brush.shape.follow_tilt.max(brush.shape.follow_twist) <= 0.5;
        let direction = if turns_with_stroke { brush.shape.follow_direction } else { 1. };
        let edited = tool_settings::edit_value(&brush, "angle_follow", 4.).unwrap();
        assert_eq!((edited.shape.follow_direction, edited.shape.initial_direction), (direction, offered), "{preset:?}");
    }
    let mut ordered = layer_core::default_brush(DefaultBrushPreset::HogFlat);
    ordered.stabilization.filter = layer_core::InputFilter::Ordered;
    assert!(!follows.options_for(&ordered).iter().any(|(value, _)| *value == 4), "the ordered stamp engine keeps turning the tip");
}

#[test]
fn closes_from_header_is_false_on_phone_and_true_for_floating_windows() {
    let english = Localizer::shared(UiLanguage::English);
    let bounds = Bounds { x: 0.0, y: 0.0, width: 400.0, height: 600.0 };
    for (anchored, tile_scale) in [
        (false, None),
        (false, Some(crate::PhoneLayout::drawer_scale().factor())),
        (true, None),
        (true, Some(crate::PhoneLayout::drawer_scale().factor())),
    ] {
        let mut phone_view = crate::brush_settings::unavailable_view(bounds, false, true, &english);
        phone_view.anchored = anchored;
        phone_view.tile_scale = tile_scale;
        assert!(!phone_view.closes_from_header(), "phone view (anchored={anchored}, scale={tile_scale:?}) must not close from header");
    }
    let mut floating_desktop = crate::brush_settings::unavailable_view(bounds, false, false, &english);
    floating_desktop.anchored = false;
    floating_desktop.tile_scale = Some(crate::DrawerScale::dialog().factor());
    assert!(floating_desktop.closes_from_header());

    let mut anchored_tile_drawer = crate::brush_settings::unavailable_view(bounds, false, false, &english);
    anchored_tile_drawer.anchored = true;
    anchored_tile_drawer.tile_scale = Some(crate::DrawerScale::dialog().factor());
    assert!(!anchored_tile_drawer.closes_from_header());

    let mut unscaled_anchored = crate::brush_settings::unavailable_view(bounds, false, false, &english);
    unscaled_anchored.anchored = true;
    unscaled_anchored.tile_scale = None;
    assert!(unscaled_anchored.closes_from_header());
}

#[test]
fn phone_brush_editor_keeps_medium_drawer_scale_without_changing_desktop_or_tablet() {
    let phone_factor = crate::PhoneLayout::drawer_scale().factor();
    for viewport in [[411.0_f32, 891.0], [891.0, 411.0]] {
        let mut s = session(Platform::Android);
        s.set_viewport(viewport, [viewport[0] as u32, viewport[1] as u32]).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
        let standalone = s.state.brush_settings.as_ref().expect("standalone edit brush");
        assert!(standalone.phone && !standalone.anchored && standalone.page == crate::LibraryPage::Brush);
        assert_eq!(standalone.tile_scale, Some(phone_factor), "standalone {viewport:?}");

        s.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }).unwrap();
        s.dispatch(UiAction::Phone {
            action: PhoneAction::Picker { picker: crate::DrawerPicker::Brush { family: crate::BrushSetFamily::Drawing } },
        }).unwrap();
        let preset = s.state.brush_settings.as_ref().expect("anchored brushes").preset;
        s.dispatch(UiAction::BrushLibrary { action: crate::BrushLibraryAction::OpenBrush { id: preset } }).unwrap();
        let anchored = s.state.brush_settings.as_ref().expect("anchored edit brush");
        assert!(anchored.phone && anchored.anchored && anchored.page == crate::LibraryPage::Brush);
        assert_eq!(anchored.tile_scale, Some(phone_factor), "anchored {viewport:?}");
    }

    for (platform, viewport, expected_scale) in [
        (Platform::Gtk, [1440.0_f32, 900.0], Some(crate::DrawerScale::floating_panel([1440.0, 900.0]).factor())),
        (Platform::Ios, [1180.0, 820.0], Some(crate::DrawerScale::floating_panel([1180.0, 820.0]).factor())),
        (Platform::Gtk, [580.0, 800.0], None),
    ] {
        let mut s = session(platform);
        s.set_viewport(viewport, [viewport[0] as u32, viewport[1] as u32]).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
        let view = s.state.brush_settings.as_ref().expect("floating edit brush");
        assert!(!view.phone && view.page == crate::LibraryPage::Brush);
        assert_eq!(view.tile_scale, expected_scale, "{platform:?} {viewport:?}");
    }
}

#[test]
fn texture_page_follows_stroke_contact_dimming_distance_pack_and_recovery() {
    let english = Localizer::shared(UiLanguage::English);
    let preset = DefaultBrushPreset::Paintbrush as u32;
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let row_enabled = |s: &UiSession<Recorder>, id: &str| s.state.brush_settings.as_ref().unwrap().row(id).unwrap().enabled;
    let choice_enabled = |s: &UiSession<Recorder>, id: &str| {
        s.state.brush_settings.as_ref().unwrap().sections.iter()
            .flat_map(|g| &g.choices)
            .find(|c| c.id() == Some(id))
            .unwrap()
            .enabled
    };

    for id in [
        "grain_fill_gaps",
        "grain_interior_streaks",
        "grain_edge_softness",
        "grain_texture_width",
        "grain_spread_with_pressure",
        "grain_repeat_length",
    ] {
        assert!(!row_enabled(&s, id), "{id} starts dimmed on stock Paintbrush");
    }
    for id in ["grain_start_at_stroke_start", "grain_repeat_across", "grain_gaps_stay_empty"] {
        assert!(!choice_enabled(&s, id), "{id} starts dimmed on stock Paintbrush");
    }
    assert!(row_enabled(&s, "grain_depth") && row_enabled(&s, "grain_scale"));

    s.dispatch(UiAction::SetToolSetting { id: "grain_placement".into(), value: 3. }).unwrap();
    for id in ["grain_texture_width", "grain_spread_with_pressure", "grain_repeat_length"] {
        assert!(row_enabled(&s, id), "{id} enabled in FollowsStroke");
    }
    for id in ["grain_start_at_stroke_start", "grain_repeat_across"] {
        assert!(choice_enabled(&s, id), "{id} enabled in FollowsStroke");
    }
    assert!(!row_enabled(&s, "grain_scale") && !row_enabled(&s, "grain_rotation"));
    assert!(!row_enabled(&s, "grain_fill_gaps") && !choice_enabled(&s, "grain_gaps_stay_empty"));

    s.dispatch(UiAction::SetToolSetting { id: "overlap".into(), value: f32::from(layer_core::BrushAccumulation::Flow as u8) }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "grain_mode".into(), value: 25. }).unwrap();
    for id in ["grain_fill_gaps", "grain_interior_streaks", "grain_edge_softness"] {
        assert!(row_enabled(&s, id), "{id} enabled in Contact+Flow");
    }
    assert!(choice_enabled(&s, "grain_gaps_stay_empty"));
    assert!(!row_enabled(&s, "grain_depth"));

    s.dispatch(UiAction::SetToolSetting { id: "overlap".into(), value: f32::from(layer_core::BrushAccumulation::Max as u8) }).unwrap();
    assert!(!row_enabled(&s, "grain_interior_streaks") && row_enabled(&s, "grain_fill_gaps"));
    s.dispatch(UiAction::SetToolSetting { id: "overlap".into(), value: f32::from(layer_core::BrushAccumulation::Flow as u8) }).unwrap();
    assert!(row_enabled(&s, "grain_interior_streaks"));

    for (id, value) in [
        ("grain_fill_gaps", 1.35),
        ("grain_interior_streaks", 0.14),
        ("grain_edge_softness", 0.12),
        ("grain_texture_width", 1.6),
        ("grain_spread_with_pressure", 0.8),
        ("grain_repeat_length", 14.0),
        ("grain_start_at_stroke_start", 1.0),
        ("grain_repeat_across", 1.0),
        ("grain_gaps_stay_empty", 1.0),
        ("grain_fill_gaps@distance", -0.5),
    ] {
        s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
    }
    let edited = s.engine.configured_brush().clone();
    let grain = edited.grain.as_ref().unwrap();
    assert_eq!(grain.placement, layer_core::GrainPlacement::FollowsStroke);
    assert_eq!(grain.mode, layer_core::GrainBlendMode::Contact);
    assert!((grain.contact_fill - 1.35).abs() < 1e-5);
    assert!((grain.interior_streaks - 0.14).abs() < 1e-5);
    assert!((grain.edge_softness - 0.12).abs() < 1e-5);
    assert!((grain.texture_width - 1.6).abs() < 1e-5);
    assert!((grain.spread_with_pressure - 0.8).abs() < 1e-5);
    assert!((grain.repeat_length - 14.0).abs() < 1e-5);
    assert!(grain.start_at_stroke_start && grain.repeat_across && grain.gaps_stay_empty);
    assert!(edited.mappings.iter().any(|m| {
        m.sensor == layer_core::BrushSensor::StrokeDiameters && m.target == layer_core::BrushTarget::GrainFillGaps
    }));

    let pack = s.tools.capture_brush_pack(&crate::BrushExportTarget::Brush { id: preset }, &english).unwrap();
    assert_eq!(as_recipe(&read_again(&pack).brushes[0].painted().unwrap()), as_recipe(&edited));

    let mut malformed = serde_json::to_value(s.editing_state()).unwrap();
    malformed["tools"]["overrides"][preset.to_string()]["grain_fill_gaps"] = serde_json::json!("bad");
    malformed["tools"]["overrides"][preset.to_string()]["grain_placement"] = serde_json::json!(99.0);
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(EditingState::restore(&malformed.to_string(), &english)).unwrap();
    reopened.select_brush(preset).unwrap();
    let recovered = reopened.engine.configured_brush().grain.as_ref().unwrap();
    assert_eq!(recovered.mode, layer_core::GrainBlendMode::Contact);
    assert!((recovered.repeat_length - 14.0).abs() < 1e-5);
    assert_eq!(recovered.contact_fill, 1.0);
    assert_eq!(recovered.placement, layer_core::GrainPlacement::CanvasFixed);

    s.dispatch(UiAction::SetToolSetting { id: "grain_placement".into(), value: f32::from(layer_core::GrainPlacement::PerStroke as u8) }).unwrap();
    for id in ["grain_depth", "grain_fill_gaps", "grain_interior_streaks", "grain_edge_softness"] {
        assert!(!row_enabled(&s, id), "{id} must be dimmed on PerStroke+Contact");
    }
    assert!(!choice_enabled(&s, "grain_gaps_stay_empty"));
    let mode_choice = s.state.brush_settings.as_ref().unwrap().sections.iter()
        .flat_map(|g| &g.choices)
        .find(|c| c.id() == Some("grain_mode"))
        .unwrap();
    assert_eq!(
        mode_choice.note.as_ref(),
        english.text(crate::MessageId::TOOL_SETTING_ABOUT_GRAIN_CONTACT_NEEDS_DAB).as_ref(),
    );

    let canvas_asset = layer_core::paper::paper_asset_id("canvas");
    s.dispatch(UiAction::BrushSettings {
        action: crate::BrushSettingsAction::SelectTextureImage { target: crate::TipTarget::Primary, asset: Some(canvas_asset) },
    }).unwrap();
    s.dispatch(UiAction::BrushSettings {
        action: crate::BrushSettingsAction::SelectTextureImage { target: crate::TipTarget::Primary, asset: None },
    }).unwrap();
    let after_switch = s.engine.configured_brush().grain.as_ref().unwrap();
    assert!((after_switch.contact_fill - 1.35).abs() < 1e-5);
    assert!((after_switch.interior_streaks - 0.14).abs() < 1e-5);
    assert!((after_switch.edge_softness - 0.12).abs() < 1e-5);
    assert!((after_switch.repeat_length - 14.0).abs() < 1e-5);
    assert!(after_switch.start_at_stroke_start && after_switch.repeat_across && after_switch.gaps_stay_empty);

    let mut ordered_brush = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    ordered_brush.stabilization.filter = layer_core::InputFilter::Ordered;
    let placement_opts = crate::tool_settings::choice("grain_placement").unwrap().options_for(&ordered_brush);
    let mode_opts = crate::tool_settings::choice("grain_mode").unwrap().options_for(&ordered_brush);
    assert!(!placement_opts.iter().any(|(v, _)| *v == 3), "ordered brush must hide FollowsStroke");
    assert!(!mode_opts.iter().any(|(v, _)| *v == 25), "ordered brush must hide Contact");
    assert!(crate::tool_settings::edit_value(&ordered_brush, "grain_placement", 3.0).is_err());
    assert!(crate::tool_settings::edit_value(&ordered_brush, "grain_mode", 25.0).is_err());
    assert_eq!(
        crate::tool_settings::grain_choice_note("grain_placement", &ordered_brush),
        Some(crate::MessageId::TOOL_SETTING_ABOUT_GRAIN_FOLLOWS_STROKE_UNAVAILABLE),
    );
    assert_eq!(crate::tool_settings::grain_choice_note("grain_mode", &ordered_brush), None);

    let mut non_native_contact = ordered_brush.clone();
    non_native_contact.grain.as_mut().unwrap().placement = layer_core::GrainPlacement::CanvasFixed;
    non_native_contact.grain.as_mut().unwrap().mode = layer_core::GrainBlendMode::Contact;
    non_native_contact.grain.as_mut().unwrap().contact_fill = 1.45;
    assert_eq!(
        crate::tool_settings::grain_choice_note("grain_mode", &non_native_contact),
        Some(crate::MessageId::TOOL_SETTING_ABOUT_GRAIN_CONTACT_UNAVAILABLE),
    );
    assert!(crate::tool_settings::blocked("grain_fill_gaps", &non_native_contact).is_some());
    assert!(crate::tool_settings::blocked("grain_depth", &non_native_contact).is_some());
    let mut restored_native = non_native_contact.clone();
    restored_native.stabilization.filter = layer_core::InputFilter::Causal;
    assert!(crate::tool_settings::blocked("grain_fill_gaps", &restored_native).is_none());
    assert!((restored_native.grain.as_ref().unwrap().contact_fill - 1.45).abs() < 1e-5);

    let mut follows_ordered_mode = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    follows_ordered_mode.grain.as_mut().unwrap().placement = layer_core::GrainPlacement::FollowsStroke;
    follows_ordered_mode.grain.as_mut().unwrap().mode = layer_core::GrainBlendMode::Normal;
    follows_ordered_mode.grain.as_mut().unwrap().repeat_length = 11.0;
    assert_eq!(
        follows_ordered_mode.stamp_grain_eligibility().restriction,
        Some(layer_core::StampGrainRestriction::OrderedModeNeedsNonFollows),
    );
    assert!(!follows_ordered_mode.stamp_grain_eligibility().is_active());
    assert_eq!(
        crate::tool_settings::grain_choice_note("grain_mode", &follows_ordered_mode),
        Some(crate::MessageId::TOOL_SETTING_ABOUT_GRAIN_MODE_NEEDS_NON_FOLLOWS),
    );
    assert!(crate::tool_settings::blocked("grain_depth", &follows_ordered_mode).is_some());
    assert!(crate::tool_settings::blocked("grain_repeat_length", &follows_ordered_mode).is_some());
    let switched_back = crate::tool_settings::edit_value(&follows_ordered_mode, "grain_placement", 0.0).unwrap();
    assert_eq!(switched_back.grain.as_ref().unwrap().mode, layer_core::GrainBlendMode::Normal);
    assert!((switched_back.grain.as_ref().unwrap().repeat_length - 11.0).abs() < 1e-5);
}

#[test]
fn contact_restore_on_grainless_preset_preserves_values_and_defaults_corrupt_fields() {
    use crate::brush_pack::{BrushArchiveKind, BrushArchiveManifest, ImportPackFilePlan, PackBrush, PortableBrushRef, parse_manifest_strict};
    let english = Localizer::shared(UiLanguage::English);
    let grainless = DefaultBrushPreset::PaintMarkerChisel;
    assert!(layer_core::default_brush(grainless).grain.is_none());
    let live = grainless as u32;
    let defaults = layer_core::BrushGrain::default();
    let mut settings = std::collections::BTreeMap::new();
    settings.insert("grain_mode".into(), 25.0_f32);
    settings.insert("grain_placement".into(), 3.0);
    settings.insert("grain_contact_gain".into(), 1.4);
    settings.insert("grain_contact_contrast".into(), 0.65);
    settings.insert("grain_contact_rim_relief".into(), 0.35);
    settings.insert("grain_contact_rim_fade".into(), 0.12);
    settings.insert("grain_fill_gaps".into(), 0.75);
    settings.insert("grain_interior_streaks".into(), 0.06);
    settings.insert("grain_edge_softness".into(), 0.12);
    settings.insert("grain_texture_width".into(), 1.5);
    settings.insert("grain_spread_with_pressure".into(), 0.5);
    settings.insert("grain_repeat_length".into(), 14.0);
    settings.insert("grain_paper_tooth".into(), 0.65);

    let assert_all = |g: &layer_core::BrushGrain, skip: Option<&str>, ctx: &str| {
        let eq = |k: &str, got: f32, want: f32, def: f32| {
            let expected = if skip == Some(k) { def } else { want };
            assert!((got - expected).abs() < 1e-5, "{ctx} {k}: got {got}, expected {expected}");
        };
        assert_eq!(g.mode, if skip == Some("grain_mode") { defaults.mode } else { layer_core::GrainBlendMode::Contact }, "{ctx} grain_mode");
        assert_eq!(g.placement, if skip == Some("grain_placement") { defaults.placement } else { layer_core::GrainPlacement::FollowsStroke }, "{ctx} grain_placement");
        eq("grain_contact_gain", g.contact_gain, 1.4, defaults.contact_gain);
        eq("grain_contact_contrast", g.contact_contrast, 0.65, defaults.contact_contrast);
        eq("grain_contact_rim_relief", g.contact_rim_relief, 0.35, defaults.contact_rim_relief);
        eq("grain_contact_rim_fade", g.contact_rim_fade, 0.12, defaults.contact_rim_fade);
        eq("grain_fill_gaps", g.contact_fill, 0.75, defaults.contact_fill);
        eq("grain_interior_streaks", g.interior_streaks, 0.06, defaults.interior_streaks);
        eq("grain_edge_softness", g.edge_softness, 0.12, defaults.edge_softness);
        eq("grain_texture_width", g.texture_width, 1.5, defaults.texture_width);
        eq("grain_spread_with_pressure", g.spread_with_pressure, 0.5, defaults.spread_with_pressure);
        eq("grain_repeat_length", g.repeat_length, 14.0, defaults.repeat_length);
        eq("grain_paper_tooth", g.paper_tooth, 0.65, defaults.paper_tooth);
    };

    for (idx, (tex_on, texture)) in [
        (true, Some(crate::SavedBrushTexture::DocumentPaper)),
        (false, Some(crate::SavedBrushTexture::Off)),
        (false, None),
    ].into_iter().enumerate() {
        let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
        manifest.brushes.push(PackBrush {
            uid: crate::PortableId::from_bytes([7 + idx as u8; 16]),
            base: PortableBrushRef::Builtin(grainless),
            name: "Custom marker".into(),
            set: None,
            settings: settings.clone(),
            colors: Default::default(),
            curves: Default::default(),
            tip: None,
            second_tip: None,
            texture: texture.clone(),
            brush_type: None,
            options: None,
            meta: None,
        });
        manifest.version = 4;
        let parsed = parse_manifest_strict(&serde_json::to_vec(&manifest).unwrap()).unwrap();

        let mut state = session(Platform::Gtk).editing_state();
        let imported = crate::brush_pack::apply_import_pack(
            &mut state.tools,
            &[ImportPackFilePlan { source_name: "marker.capybrushes".into(), pack: parsed.into_pack().unwrap(), notes: vec![] }],
            crate::LibraryKey::Main,
            &english,
        ).unwrap();
        let own_id = imported.created_brushes[0];
        if let Some(tex) = texture.clone() {
            state.tools.textures.insert(live, tex);
        }
        state.tools.overrides.insert(live, settings.clone());

        let inspect = |restored: &EditingState, skip: Option<&str>, tag: &str| {
            assert!(restored.tools.brushes.contains_key(&own_id), "{tag} own brush dropped");
            for (kind, id) in [("own", own_id), ("live", live)] {
                let ctx = format!("{tag}/{kind}/tex_on={tex_on}");
                let snap = restored.tools.brush(id).unwrap();
                if tex_on {
                    assert_all(snap.grain.as_ref().unwrap(), skip, &ctx);
                } else {
                    assert!(snap.grain.is_none(), "{ctx} must keep texture off");
                    if kind == "own" { continue; }
                    let mut woken = restored.tools.clone();
                    woken.textures.insert(id, crate::SavedBrushTexture::DocumentPaper);
                    assert_all(woken.brush(id).unwrap().grain.as_ref().unwrap(), skip, &format!("{ctx}/woken"));
                }
            }
        };

        let restored = EditingState::restore(&serde_json::to_string(&state).unwrap(), &english);
        inspect(&restored, None, "valid");

        for (bad_key, bad_val) in [
            ("grain_mode", 99.0_f64),
            ("grain_placement", 99.0),
            ("grain_contact_gain", 9.0),
            ("grain_contact_contrast", -0.5),
            ("grain_contact_rim_relief", 5.0),
            ("grain_contact_rim_fade", 0.0),
            ("grain_fill_gaps", 99.0),
            ("grain_interior_streaks", 2.0),
            ("grain_edge_softness", 0.0),
            ("grain_texture_width", 99.0),
            ("grain_spread_with_pressure", 99.0),
            ("grain_repeat_length", 999.0),
            ("grain_paper_tooth", 1.5),
            ("grain_paper_tooth", -0.1),
        ] {
            let mut bad_own = serde_json::to_value(&state).unwrap();
            bad_own["tools"]["brushes"][own_id.to_string()] = serde_json::json!({"base": grainless as u32, "name": "Custom marker", "settings": settings, "texture": texture});
            bad_own["tools"]["brushes"][own_id.to_string()]["settings"][bad_key] = serde_json::json!(bad_val);
            let r_own = EditingState::restore(&bad_own.to_string(), &english);
            assert!(r_own.tools.brushes.contains_key(&own_id), "corrupt own {bad_key}={bad_val} (tex_on={tex_on}) dropped brush");
            let own_snap = r_own.tools.brush(own_id).unwrap();
            if ["grain_mode", "grain_placement"].contains(&bad_key) {
                assert_eq!(own_snap.grain.is_some(), tex_on);
            } else if tex_on {
                assert_all(own_snap.grain.as_ref().unwrap(), Some(bad_key), &format!("corrupt-own/{bad_key}={bad_val}"));
            } else {
                assert!(own_snap.grain.is_none());
            }

            let mut bad_live = serde_json::to_value(&state).unwrap();
            bad_live["tools"]["overrides"][live.to_string()][bad_key] = serde_json::json!(bad_val);
            let r_live = EditingState::restore(&bad_live.to_string(), &english);
            let live_snap = r_live.tools.brush(live).unwrap();
            if tex_on {
                assert_all(live_snap.grain.as_ref().unwrap(), Some(bad_key), &format!("corrupt-live/{bad_key}={bad_val}"));
            } else {
                assert!(live_snap.grain.is_none());
                let mut woken = r_live.tools.clone();
                woken.textures.insert(live, crate::SavedBrushTexture::DocumentPaper);
                assert_all(woken.brush(live).unwrap().grain.as_ref().unwrap(), Some(bad_key), &format!("corrupt-live-off/{bad_key}={bad_val}"));
            }
        }
    }
}

#[test]
fn wet_edge_dims_while_a_brush_lays_no_paint_and_keeps_its_value() {
    let edge = |s: &UiSession<Recorder>| {
        let row = s.state.brush_settings.as_ref().unwrap().row("wet_edge").unwrap();
        let in_panel = s.state.tool_panel_settings().find(|setting| setting.id == "wet_edge").unwrap();
        assert_eq!(row.enabled, !in_panel.details.disabled);
        (row.enabled, row.setting.value)
    };
    let shown_in_panel = |preset| {
        let mut s = open_brush_settings(preset);
        if !s.state.tool_panel_settings().any(|setting| setting.id == "wet_edge") {
            s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::ShowInToolPanel { setting: "wet_edge".into() } }).unwrap();
        }
        s
    };
    let mut tea = shown_in_panel(DefaultBrushPreset::TeaGouacheWash);
    assert_eq!(edge(&tea), (true, 0.4));
    for (transparency, enabled) in [(layer_core::WetTransparency::Smear, false), (layer_core::WetTransparency::Fill, true)] {
        tea.dispatch(UiAction::SetToolSetting { id: "wet_transparency".into(), value: f32::from(transparency as u8) }).unwrap();
        assert_eq!(edge(&tea), (enabled, 0.4), "{transparency:?}");
    }
    for (dilution, enabled) in [(1.0, false), (0.99, true)] {
        tea.dispatch(UiAction::SetToolSetting { id: "dilution".into(), value: dilution }).unwrap();
        assert_eq!(edge(&tea), (enabled, 0.4), "Dilution {dilution}");
    }
    assert_eq!(edge(&shown_in_panel(DefaultBrushPreset::Paintbrush)), (true, 0.0));
    assert!(!edge(&shown_in_panel(DefaultBrushPreset::TexturedSmear)).0);
}

#[test]
fn paper_tooth_says_why_it_sleeps_and_which_paper_it_uses() {
    use crate::{BrushSettingsAction, BrushSettingsSection};
    let english = Localizer::shared(UiLanguage::English);
    let preset = DefaultBrushPreset::Paintbrush as u32;
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Texture } }).unwrap();

    let paper_row = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().row("grain_paper_tooth").unwrap().clone();
    let reason = |s: &UiSession<Recorder>| paper_row(s).setting.details.description;

    assert!(!paper_row(&s).enabled, "Paper tooth starts dimmed outside Contact mode");
    assert_eq!(&*reason(&s), "Works when Texture mode is Contact");

    s.dispatch(UiAction::SetToolSetting { id: "grain_placement".into(), value: 0.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "grain_mode".into(), value: 25.0 }).unwrap();
    assert!(paper_row(&s).enabled, "Paper tooth enables on Contact + CanvasFixed");
    assert_eq!(reason(&s), english.text(crate::MessageId::TOOL_SETTING_ABOUT_GRAIN_PAPER_TOOTH), "no word of another paper while the drawing has one");

    s.dispatch(UiAction::SetToolSetting { id: "grain_paper_tooth".into(), value: 0.65 }).unwrap();
    assert!((s.engine.configured_brush().grain.as_ref().unwrap().paper_tooth - 0.65).abs() < 1e-5);
    assert!(paper_row(&s).changed);

    s.dispatch(UiAction::SetToolSetting { id: "grain_placement".into(), value: 1.0 }).unwrap();
    assert!(!paper_row(&s).enabled, "PerStroke+Contact dims Paper tooth");
    assert_eq!(&*reason(&s), "Works when Apply texture to isn't Whole stroke");
    assert!((s.engine.configured_brush().grain.as_ref().unwrap().paper_tooth - 0.65).abs() < 1e-5, "stored value survives dimming");

    s.dispatch(UiAction::SetToolSetting { id: "grain_placement".into(), value: 3.0 }).unwrap();
    assert!(paper_row(&s).enabled, "FollowsStroke+Contact re-enables Paper tooth");
    assert!((paper_row(&s).setting.value - 0.65).abs() < 1e-5);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ClearTexture { target: crate::TipTarget::Primary } }).unwrap();
    assert!(!paper_row(&s).enabled, "Texture None dims Paper tooth");
    assert!((paper_row(&s).setting.value - 0.65).abs() < 1e-5, "dormant Paper tooth keeps stored value");
    assert_eq!(&*reason(&s), "Works when the brush has a texture");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SelectTextureImage { target: crate::TipTarget::Primary, asset: None } }).unwrap();
    assert!(paper_row(&s).enabled && (paper_row(&s).setting.value - 0.65).abs() < 1e-5);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "paper tooth".into() } }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().shown.iter().any(|g| g.rows.iter().any(|r| r.setting.id == "grain_paper_tooth")));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: String::new() } }).unwrap();

    let mut no_texture_doc = s.engine.document().clone();
    no_texture_doc.set_paper_texture(None);
    let mut s_none = crate::UiSession::from_project(Recorder::default(), no_texture_doc, crate::BeginSource::Clean, [256, 256], Platform::Gtk).unwrap();
    s_none.select_brush(preset).unwrap();
    s_none.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s_none.dispatch(UiAction::SetToolSetting { id: "grain_placement".into(), value: 0.0 }).unwrap();
    s_none.dispatch(UiAction::SetToolSetting { id: "grain_mode".into(), value: 25.0 }).unwrap();
    assert_eq!(&*reason(&s_none), "Uses Fine tooth when the drawing has no paper texture.");

    let no_paper_doc = s.engine.document().clone().without_paper().unwrap();
    let mut s_no_paper = crate::UiSession::from_project(Recorder::default(), no_paper_doc, crate::BeginSource::Clean, [256, 256], Platform::Gtk).unwrap();
    s_no_paper.select_brush(preset).unwrap();
    s_no_paper.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s_no_paper.dispatch(UiAction::SetToolSetting { id: "grain_placement".into(), value: 0.0 }).unwrap();
    s_no_paper.dispatch(UiAction::SetToolSetting { id: "grain_mode".into(), value: 25.0 }).unwrap();
    assert_eq!(reason(&s_no_paper), reason(&s_none));

    let mut malformed = serde_json::to_value(s.editing_state()).unwrap();
    malformed["tools"]["overrides"][preset.to_string()]["grain_paper_tooth"] = serde_json::json!("rough");
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(EditingState::restore(&malformed.to_string(), &english)).unwrap();
    reopened.select_brush(preset).unwrap();
    let recovered = reopened.engine.configured_brush().grain.as_ref().unwrap();
    assert_eq!(recovered.paper_tooth, 0.0, "unreadable grain_paper_tooth falls back to 0");
    assert_eq!(recovered.mode, layer_core::GrainBlendMode::Contact, "sibling Contact mode survives");

    let mut ordered = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    ordered.stabilization.filter = layer_core::InputFilter::Ordered;
    ordered.grain.as_mut().unwrap().mode = layer_core::GrainBlendMode::Contact;
    assert_eq!(
        crate::tool_settings::blocked("grain_paper_tooth", &ordered).unwrap().text(&english),
        english.text(crate::MessageId::TOOL_SETTING_ABOUT_GRAIN_CONTACT_UNAVAILABLE),
    );
}

fn open_page(s: &mut UiSession<Recorder>, section: crate::BrushSettingsSection) -> crate::BrushSettingsView {
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Section { section } }).unwrap();
    s.state.brush_settings.clone().unwrap()
}

fn shown_ids(group: &crate::BrushSettingsGroup) -> Vec<&'static str> {
    group.items().into_iter().map(|item| match item {
        crate::BrushSettingsItem::Row(row) => row.setting.id,
        crate::BrushSettingsItem::Choice(choice) => choice.id().unwrap(),
        crate::BrushSettingsItem::Color(color) => color.id,
    }).collect()
}

#[test]
fn settings_that_cannot_work_wait_under_a_fold_with_their_reason() {
    use crate::{BrushSettingsAction as A, BrushSettingsItem as Item};
    let explained = |view: &crate::BrushSettingsView, preset: DefaultBrushPreset| {
        let menu = |item: &Item| matches!(item, Item::Choice(choice) if matches!(choice.option, ToolOption::Choice { .. }));
        for item in view.shown.iter().flat_map(|page| page.items()) {
            let set_by_pen = matches!(item, Item::Row(row) if row.setting.details.description.contains("sets this"));
            assert!(item.enabled() || menu(&item) || set_by_pen, "{preset:?}: {item:?}");
        }
        for fold in &view.more {
            let items = fold.page.items();
            assert!(!items.is_empty() && (fold.fold == crate::BrushSettingsFold::Texture || fold.label.contains(&format!("({})", items.len()))), "{preset:?}: {}", fold.label);
            for item in items.iter().filter(|item| !item.enabled()) {
                let reason = match item {
                    Item::Row(row) => &row.setting.details.description,
                    Item::Choice(choice) => &choice.description,
                    Item::Color(_) => continue,
                };
                assert!(reason.starts_with("Works when ") || reason.contains("unavailable") || reason.contains("sets this"), "{preset:?}: {reason}");
            }
        }
    };
    for preset in DefaultBrushPreset::ALL {
        let mut s = open_brush_settings(preset);
        for texture in [true, false] {
            if !texture && s.dispatch(UiAction::BrushSettings { action: A::ClearTexture { target: crate::TipTarget::Primary } }).is_err() { continue; }
            for section in s.state.brush_settings.as_ref().unwrap().sections.iter().map(|group| group.section).collect::<Vec<_>>() {
                explained(&open_page(&mut s, section), preset);
            }
        }
    }
}

#[test]
fn a_dimmed_setting_names_its_cause_and_the_way_out() {
    use layer_core::{BrushCombine, BrushMapping, BrushSensor, BrushTarget, GrainBlendMode, GrainPlacement};
    let english = Localizer::shared(UiLanguage::English);
    let paint = |edit: &dyn Fn(&mut layer_core::BrushSnapshot)| {
        let mut brush = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
        brush.tip = layer_core::BrushTip::AnalyticEllipse;
        edit(&mut brush);
        brush
    };
    let grain = |placement, mode| paint(&move |brush| {
        let grain = brush.grain.as_mut().unwrap();
        (grain.placement, grain.mode) = (placement, mode);
    });
    let reason = |id: &str, brush: &layer_core::BrushSnapshot| crate::tool_settings::blocked(id, brush).map(|blocked| blocked.text(&english).to_string());
    let plain = paint(&|_| ());
    let mixing = crate::tool_settings::edit_value(&plain, "pull", 0.5).unwrap();
    let one_color = ["wet_transparency", "mix_as_one"].iter().fold(mixing.clone(), |brush, id| crate::tool_settings::edit_value(&brush, id, 1.0).unwrap());
    let scattered = crate::tool_settings::edit_value(&plain, "scatter_along", 0.5).unwrap();
    let pictured = layer_core::default_brush(DefaultBrushPreset::HogFlat);
    let contact = grain(GrainPlacement::CanvasFixed, GrainBlendMode::Contact);
    let follows = grain(GrainPlacement::FollowsStroke, GrainBlendMode::Multiply);
    let flat = grain(GrainPlacement::CanvasFixed, GrainBlendMode::Multiply);
    for (id, brush, says) in [
        ("hardness", &plain, None),
        ("hardness", &pictured, Some("Works when Shape is Round")),
        ("flip_x", &plain, Some("Works when Shape isn't Round")),
        ("flip_x", &pictured, None),
        ("count_jitter", &plain, Some("Works when Density is above 1")),
        ("scatter_bias", &plain, Some("Works when Scatter across or Scatter along is above 0 %")),
        ("scatter_bias", &scattered, None),
        ("charge_depletion", &plain, Some("Works when Color pickup or Dilution is above 0 %")),
        ("charge_depletion", &mixing, None),
        ("wet_transparency", &plain, Some("Works when Color pickup or Dilution is above 0 %")),
        ("wet_transparency", &mixing, None),
        ("mix_as_one", &plain, Some("Works when Color pickup or Dilution is above 0 %")),
        ("mix_as_one", &mixing, None),
        ("blur", &one_color, Some("Works when Pickup is Across the tip")),
        ("wet_edge", &one_color, None),
        ("squash_direction", &paint(&|brush| brush.aspect = 1.0), Some("Works when Roundness is below 100 %")),
        ("squash_direction", &paint(&|brush| brush.aspect = 0.5), None),
        ("taper", &plain, None),
        ("taper", &mixing, Some("Works when the brush doesn't mix colors")),
        ("taper", &paint(&|brush| brush.rendering.blend_mode = layer_core::BrushBlendMode::Multiply), Some("Works when Blend mode is Normal")),
        ("taper", &paint(&|brush| brush.mappings = Default::default()), Some("Works when pressing harder makes the brush larger")),
        ("grain_depth", &contact, Some("Works when Texture mode isn't Contact")),
        ("grain_contact_gain", &flat, Some("Works when Texture mode is Contact")),
        ("grain_contact_gain", &contact, None),
        ("grain_texture_width", &flat, Some("Works when Apply texture to is Follows stroke")),
        ("grain_texture_width", &follows, None),
        ("grain_scale", &follows, Some("Works when Apply texture to isn't Follows stroke")),
        ("grain_turns", &flat, Some("Works when Apply texture to is Moves with brush")),
    ] {
        assert_eq!(reason(id, brush).as_deref(), says, "{id}");
    }
    let tilted = paint(&|brush| brush.mappings = [BrushMapping {
        sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Aspect, combine: BrushCombine::Replace, ..BrushMapping::pressure_size()
    }].into());
    assert_eq!(reason("roundness", &tilted).as_deref(), Some("Tilt sets this. Remove it in Pen dynamics to set it by hand."));
}

#[test]
fn every_setting_of_a_kind_of_brush_shows_on_all_of_them_or_has_a_reason_to_be_missing() {
    use std::collections::{BTreeMap, BTreeSet};
    type Page = (DefaultBrushPreset, layer_core::BrushSnapshot, BTreeSet<&'static str>, [bool; 2]);
    let mut kinds: BTreeMap<String, Vec<Page>> = BTreeMap::new();
    for preset in DefaultBrushPreset::ALL {
        let s = open_brush_settings(preset);
        let brush = s.engine.configured_brush().clone();
        let view = s.state.brush_settings.as_ref().unwrap();
        let ids = view.sections.iter().flat_map(shown_ids).collect();
        let round = [brush.tip == layer_core::BrushTip::AnalyticEllipse, view.second_tip_well.as_ref().is_some_and(|well| well.shape == crate::BrushTipShape::Round)];
        let work = match brush.execution {
            layer_core::BrushExecution::Smudge => format!("{:?}", brush.blender.kind),
            layer_core::BrushExecution::Liquify => format!("{:?}", brush.deform.mode),
            other => format!("{other:?} {:?}", s.state.brush.tool),
        };
        let kind = format!("{:?} {work}", crate::BrushType::of(&brush));
        kinds.entry(kind).or_default().push((preset, brush, ids, round));
    }
    let mut lost = BTreeMap::<String, Vec<DefaultBrushPreset>>::new();
    for (kind, brushes) in &kinds {
        let every: BTreeSet<_> = brushes.iter().flat_map(|(_, _, ids, _)| ids.iter().copied()).collect();
        for (preset, brush, ids, round) in brushes {
            for id in every.difference(ids) {
                let (tip, own) = tool_settings::own_setting(id).map_or((crate::TipTarget::Primary, *id), |own| (crate::TipTarget::Second, own));
                let Some(part) = tool_settings::part(brush, tip) else { continue };
                let missing_for_good = match own {
                    tool_settings::TAPER | tool_settings::EVEN_ENDS => *preset == DefaultBrushPreset::LeanOilWash,
                    "fade_steps" => !brush.senses(layer_core::BrushSensor::FadeSteps),
                    "pull" => ids.contains("persistence"),
                    "persistence" => ids.contains("pull"),
                    "roundness" => ids.contains("thickness"),
                    "thickness" => ids.contains("roundness"),
                    "hardness" => !round[tip as usize],
                    "anti_aliasing" => !tool_settings::Offers::of(*preset as u32, brush).has(own),
                    "corner_sharpness" => !layer_engine::can_sharpen(brush),
                    "edge_size" => brush.contact.is_none_or(|contact| contact.edge_relative <= 0.0),
                    "edge_scale_px" => brush.contact.is_some_and(|contact| contact.edge_relative > 0.0),
                    "grain_depth" | "grain_depth@random" => !tool_settings::reads_texture(brush),
                    "blend_pressure" | "blend_contact_softness" | "blend_rim" => brush.grain.is_none(),
                    tool_settings::THINNEST_LINE => tool_settings::rule_of(brush, &tool_settings::dynamic(tool_settings::SIZE_BY_PRESSURE).unwrap())
                        .is_some_and(|rule| rule.curve.sample(0.0) >= rule.curve.sample(1.0)),
                    own if let Some((_, index)) = tool_settings::tip_image_of(own) => match &part.tip {
                        layer_core::BrushTip::Masks { assets, order } => *order != layer_core::BrushTipOrder::Random || index >= assets.len(),
                        _ => true,
                    },
                    id => !tool_settings::paints_color(brush) && (tool_settings::is_color_setting(id) || id == "watercolor_strength"),
                };
                if !missing_for_good { lost.entry(format!("{kind}: {id}")).or_default().push(*preset); }
            }
        }
    }
    assert!(lost.is_empty(), "{lost:#?}");
}

#[test]
fn contact_brushes_show_how_dry_their_edges_are_and_how_the_gaps_fill() {
    use crate::{BrushSettingsFold as F, BrushSettingsSection as S};
    let mut s = open_brush_settings(DefaultBrushPreset::Sumi);
    let view = open_page(&mut s, S::Texture);
    assert_eq!(shown_ids(&view.shown[0])[..6], ["grain_placement", "grain_mode", "grain_fill_gaps", "grain_interior_streaks", "grain_edge_softness", "grain_contact_rim_relief"]);
    let paint = view.more.iter().find(|more| more.fold == F::Paint).unwrap();
    let working: Vec<_> = shown_ids(&paint.page).into_iter().zip(paint.page.items()).filter(|(_, item)| item.enabled()).map(|(id, _)| id).collect();
    assert_eq!(working, ["grain_contact_gain", "grain_contact_contrast", "grain_contact_rim_fade", "grain_gaps_stay_empty"]);
    assert_eq!((paint.label.as_ref(), paint.set.as_ref()), ("More on paint and edges (6)", "2 set"));
    assert_eq!(view.more.iter().map(|more| more.fold).collect::<Vec<_>>(), [F::Paint, F::Picture]);
    for (id, value) in [("grain_contact_rim_relief", 1.1), ("grain_contact_gain", 2.5), ("grain_contact_contrast", 0.4), ("grain_contact_rim_fade", 0.3)] {
        s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
        assert!(s.state.brush_settings.as_ref().unwrap().row(id).unwrap().changed, "{id}");
    }
    let read = |s: &UiSession<Recorder>| {
        let grain = s.engine.configured_brush().grain.clone().unwrap();
        [grain.contact_rim_relief, grain.contact_gain, grain.contact_contrast, grain.contact_rim_fade]
    };
    assert_eq!(read(&s), [1.1, 2.5, 0.4, 0.3]);
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(EditingState::restore(&serde_json::to_string(&s.editing_state()).unwrap(), &s.state.localization)).unwrap();
    reopened.select_brush(DefaultBrushPreset::Sumi as u32).unwrap();
    assert_eq!(read(&reopened), [1.1, 2.5, 0.4, 0.3]);
    let numeric = |id: &str| s.state.brush_settings.as_ref().unwrap().row(id).unwrap().setting.numeric.clone();
    assert_eq!((numeric("grain_repeat_length").soft_max, numeric("grain_edge_softness").soft_max), (64.0, 1.0));
}

#[test]
fn rows_stay_where_they_are_until_the_page_opens_again() {
    use crate::BrushSettingsSection as S;
    let mut s = open_brush_settings(DefaultBrushPreset::Bright);
    let above = |view: &crate::BrushSettingsView, id: &str| shown_ids(&view.shown[0]).contains(&id);
    assert!(!above(&open_page(&mut s, S::Tip), "flip_x"));
    s.dispatch(UiAction::SetToolSetting { id: "flip_x".into(), value: 0.5 }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert!(!above(&view, "flip_x") && view.more[0].set.as_ref() == "1 set");
    assert!(above(&open_page(&mut s, S::Tip), "flip_x"));
    s.dispatch(UiAction::SetToolSetting { id: "flip_x".into(), value: 0.0 }).unwrap();
    assert!(above(s.state.brush_settings.as_ref().unwrap(), "flip_x"));
    assert!(!above(&open_page(&mut s, S::Tip), "flip_x"));
}

#[test]
fn a_setting_nobody_needs_shows_only_on_a_brush_that_sets_it() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S};
    let shows = |s: &UiSession<Recorder>, id: &str| {
        let view = s.state.brush_settings.as_ref().unwrap();
        view.row(id).is_some() || view.sections.iter().flat_map(|group| &group.choices).any(|choice| choice.id() == Some(id))
    };
    let released = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../layer-host/tests/compat/1.2.0-beta/library.json")).unwrap();
    let mut moving: serde_json::Value = serde_json::from_str(&released).unwrap();
    for id in ["16777244", "16777245"] {
        moving["tools"]["brushes"][id]["settings"]["grain_placement"] = f32::from(layer_core::GrainPlacement::Moving as u8).into();
    }
    let english = Localizer::shared(UiLanguage::English);
    for (file, works) in [(released, false), (moving.to_string(), true)] {
        let library = EditingState::restore(&file, &english);
        for id in [16_777_244, 16_777_245] {
            let grain = library.tools.brush(id).unwrap().grain;
            let mut s = session(Platform::Gtk);
            s.restore_editing(EditingState::restore(&file, &english)).unwrap();
            let saved = |s: &UiSession<Recorder>| serde_json::to_value(s.editing_state()).unwrap()["tools"].clone();
            s.select_brush(id).unwrap();
            let (painted, before) = (s.engine.configured_brush().clone(), saved(&s));
            s.dispatch(UiAction::BrushSettings { action: A::Open }).unwrap();
            let view = open_page(&mut s, S::Texture);
            assert_eq!((s.engine.configured_brush(), saved(&s)), (&painted, before), "opening the editor changes nothing");
            assert_eq!((&painted.grain, grain.as_ref().unwrap().scale_with_size), (&grain, f32::from(u8::from(works))));
            assert_eq!(view.row("grain_grows").map(|row| (row.setting.value, row.enabled)), works.then_some((1.0, true)));
            assert_eq!(s.paint_setting_applies("grain_grows", &s.offers()), works);
            if !works { continue; }
            s.dispatch(UiAction::SetToolSetting { id: "grain_grows".into(), value: 0.0 }).unwrap();
            assert!(shows(&s, "grain_grows"), "the row stays while the page is open");
            let view = open_page(&mut s, S::Texture);
            assert!(!shows(&s, "grain_grows") && !s.paint_setting_applies("grain_grows", &s.offers()));
            assert_eq!((view.changes, view.group(S::Texture).unwrap().changed), (1, true), "the change still counts");
            assert_eq!(s.engine.configured_brush().grain.as_ref().unwrap().scale_with_size, 0.0);
            assert_eq!(saved(&s)["overrides"][id.to_string()]["grain_grows"], 0.0);
            s.dispatch(UiAction::BrushSettings { action: A::ResetAll }).unwrap();
            assert!(shows(&s, "grain_grows"));
            assert_eq!(s.engine.configured_brush(), &painted);
        }
    }

    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::SetToolSetting { id: "grain_placement".into(), value: f32::from(layer_core::GrainPlacement::Moving as u8) }).unwrap();
    open_page(&mut s, S::Texture);
    for id in ["grain_grows", "grain_keep_size"] {
        assert!(!shows(&s, id) && !s.paint_setting_applies(id, &s.offers()), "{id}");
    }
    for query in ["Grows with brush size", "Keep texture size"] {
        s.dispatch(UiAction::BrushSettings { action: A::Search { query: query.into() } }).unwrap();
        assert!(s.state.brush_settings.as_ref().unwrap().shown.is_empty(), "{query}");
    }
    s.dispatch(UiAction::SetToolSetting { id: "grain_keep_size".into(), value: 1.0 }).unwrap();
    assert!(s.engine.configured_brush().grain.as_ref().unwrap().tilt_size_compression);
    let view = open_page(&mut s, S::Texture);
    let keep = view.sections.iter().flat_map(|group| &group.choices).find(|choice| choice.id() == Some("grain_keep_size")).unwrap();
    let ToolOption::Checklist { items, .. } = &keep.option else { panic!("Keep texture size is a switch") };
    assert!(!items[0].selected && keep.changed && keep.default_tooltip.contains("On"), "a texture squeezed by tilt reads as off: {}", keep.default_tooltip);
    s.dispatch(items[0].action.clone()).unwrap();
    assert!(!s.engine.configured_brush().grain.as_ref().unwrap().tilt_size_compression);
}

#[test]
fn strength_variation_and_fade_steps_stand_where_they_act() {
    use crate::BrushSettingsSection as S;
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let view = s.state.brush_settings.clone().unwrap();
    let blending = shown_ids(view.group(S::Blending).unwrap());
    assert_eq!(blending.iter().position(|id| *id == "flow@random"), blending.iter().position(|id| *id == "opacity@random").map(|index| index + 1));
    assert_eq!(shown_ids(view.group(S::Stroke).unwrap())[..5], ["flow", "spacing", "spacing_jitter", "scatter_across", "scatter_along"]);
    assert!(view.row("fade_steps").is_none());
    s.dispatch(UiAction::SetToolSetting { id: "size@fade".into(), value: 0.5 }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!(shown_ids(view.group(S::Pen).unwrap()), ["fade_steps"]);
    let wash = open_brush_settings(DefaultBrushPreset::WatercolorWash).state.brush_settings.unwrap();
    assert_eq!(shown_ids(wash.group(S::Stroke).unwrap()), ["watercolor_strength", "spacing", "watercolor_flow"]);
    assert!(wash.group(S::Material).is_none(), "a page with nothing on it goes away");
}

#[test]
fn a_blender_leads_with_its_blending_speed() {
    use crate::BrushSettingsSection as S;
    let mut s = open_brush_settings(DefaultBrushPreset::ALL.into_iter().find(|preset| {
        crate::tool_settings::value(&layer_core::default_brush(*preset), "blend_rate").is_some()
    }).unwrap());
    let view = open_page(&mut s, S::Blender);
    let row = view.shown[0].rows.iter().find(|row| row.setting.id == "blend_rate").unwrap();
    assert_eq!((row.setting.label.as_ref(), row.setting.value, row.enabled), ("Blending speed", s.engine.configured_brush().blender.rate, true));
    s.dispatch(UiAction::SetToolSetting { id: "blend_rate".into(), value: 12.0 }).unwrap();
    assert_eq!(s.engine.configured_brush().blender.rate, 12.0);
}

#[test]
fn second_tip_labels_drop_the_name_of_their_own_page() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S};
    let label = |item: &crate::BrushSettingsItem| match item {
        crate::BrushSettingsItem::Row(row) => row.setting.label.to_string(),
        crate::BrushSettingsItem::Choice(choice) => choice.name().unwrap().to_owned(),
        crate::BrushSettingsItem::Color(color) => color.label.to_string(),
    };
    let mut s = open_brush_settings(DefaultBrushPreset::BulletTip);
    s.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: 1.0 }).unwrap();
    let view = open_page(&mut s, S::SecondTip);
    let page = view.shown.iter().chain(view.more.iter().map(|more| &more.page));
    let labels: Vec<_> = page.flat_map(|page| page.items()).map(|item| label(&item)).collect();
    let first = ["Mode", "Mode strength", "Strength", "Size", "Spacing", "Scatter across", "Rotation variation", "Hardness"];
    let texture = ["Apply texture to", "Texture mode", "Texture strength", "Fill gaps", "Interior streaks", "Edge softness", "Drier edges", "Paper tooth", "Texture width", "Texture length", "Texture scale", "Contrast"];
    let blending = ["Overlap", "Opacity", "Dab opacity", "Opacity variation", "Threshold"];
    let more = ["Even ends", "Angle follows", "Stroke direction", "Pen tilt", "Pen twist", "Stroke start", "Extra size", "Scatter along", "Size variation", "Spacing variation", "Tip angle", "Roundness", "Squash direction", "Density",
        "Density variation", "Scatter bias", "Radial spray", "Flip horizontal", "Flip vertical", "Tilt gradation", "Extra spacing", "Shift across", "Shift along", "Spray while still", "Fall off", "Anti-aliasing"];
    assert_eq!(labels, [&first[..], &texture, &blending, &["Taper type"], &more].concat());
    assert_eq!(view.more.iter().map(|more| (&*more.label, &*more.set)).collect::<Vec<_>>(), [("Texture", "None"), ("More on Blending (5)", ""), ("More on Taper (2)", ""), ("More on the round tip (25)", "")]);
    assert_eq!(view.second_tip_well.as_ref().unwrap().shape_label.as_ref(), "Shape");
    s.dispatch(UiAction::BrushSettings { action: A::Search { query: "second tip".into() } }).unwrap();
    let found = s.state.brush_settings.clone().unwrap();
    assert!(found.shown.iter().flat_map(|page| page.items()).any(|item| label(&item) == "② Size"));
    assert_eq!(found.second_tip_well.unwrap().shape_label.as_ref(), "Second tip shape");
    assert_eq!(view.row("second_size").unwrap().setting.numeric.soft_max, 7.0);
}

#[test]
fn a_pen_curve_names_the_range_it_covers() {
    use crate::PenInput as P;
    let ends = |preset: DefaultBrushPreset, input: P| {
        let mut s = open_brush_settings(preset);
        let view = open_page(&mut s, crate::BrushSettingsSection::Pen);
        let axis = view.pen.active.iter().find(|active| active.input == input).unwrap().curve.controls.axes[0].clone();
        (axis.minimum, axis.maximum)
    };
    let range = |from: &str, to: &str| (from.to_owned(), to.to_owned());
    assert_eq!(ends(DefaultBrushPreset::Sumi, P::Speed), range("0 px/s", "16000 px/s"));
    assert_eq!(ends(DefaultBrushPreset::Sumi, P::Pressure), range("0%", "100%"));
    assert_eq!(ends(DefaultBrushPreset::Scumble, P::Tilt), range("0°", "57°"));
    let icons: std::collections::BTreeSet<_> = P::ALL.iter().map(|input| input.icon()).collect();
    assert_eq!(icons.len(), P::ALL.len(), "every input has its own icon");
}

fn pictures(s: &UiSession<Recorder>, library: crate::BrushPictureLibrary) -> crate::BrushPicturesView {
    s.state.brush_settings.as_ref().unwrap().pictures(library).unwrap().clone()
}

fn first_pictures(view: &crate::BrushPicturesView, count: usize) -> Vec<String> {
    (0..count).filter_map(|position| view.shown_tile(position)).map(|tile| tile.id.to_string()).collect()
}

fn edit_brush(s: &mut UiSession<Recorder>, action: crate::BrushSettingsAction) {
    s.dispatch(UiAction::BrushSettings { action }).unwrap();
}

#[test]
fn a_closed_library_starts_with_the_chosen_the_own_and_the_recent_pictures() {
    use crate::{BrushPictureLibrary::Texture, BrushSettingsAction as A};
    let mut s = open_brush_settings(DefaultBrushPreset::Sumi);
    let own = s.engine.configured_brush().grain.as_ref().unwrap().texture.as_ref().unwrap().0.to_string();
    let view = pictures(&s, Texture);
    assert_eq!(first_pictures(&view, 3), [crate::brush_settings::NO_TEXTURE, own.as_str(), crate::DOCUMENT_PAPER_TEXTURE]);
    assert!(view.shown_tile(1).unwrap().selected && view.groups.is_empty() && !view.open);
    assert_eq!((&*view.note, view.shown.len()), ("This brush's own", view.tiles.len()));

    let shown_choice = view.shown_tile(4).unwrap().id.to_string();
    let order = first_pictures(&view, view.shown.len());
    edit_brush(&mut s, A::SelectTextureImage { target: crate::TipTarget::Primary, asset: Some(shown_choice.clone()) });
    let view = pictures(&s, Texture);
    assert_eq!((first_pictures(&view, view.shown.len()), view.name.is_empty()), (order.clone(), false), "tiles stay where they are while one is chosen");
    assert!(view.tiles.iter().any(|tile| *tile.id == *shown_choice && tile.selected));

    let linen = layer_core::paper::paper_asset_id("linen");
    edit_brush(&mut s, A::SelectTextureImage { target: crate::TipTarget::Primary, asset: Some(linen.clone()) });
    let view = pictures(&s, Texture);
    assert_eq!((first_pictures(&view, order.len()), view.name.is_empty()), (order, false), "tiles stay where they are while one is chosen");
    assert!(view.tiles.iter().any(|tile| *tile.id == *linen && tile.selected));

    edit_brush(&mut s, A::Pictures { library: Texture });
    assert_eq!(first_pictures(&pictures(&s, Texture), 4), [crate::brush_settings::NO_TEXTURE, linen.as_str(), own.as_str(), crate::DOCUMENT_PAPER_TEXTURE]);
    let burlap = layer_core::paper::paper_asset_id("burlap");
    edit_brush(&mut s, A::SelectTextureImage { target: crate::TipTarget::Primary, asset: Some(burlap.clone()) });
    edit_brush(&mut s, A::Pictures { library: Texture });
    assert_eq!(first_pictures(&pictures(&s, Texture), 3), [crate::brush_settings::NO_TEXTURE, burlap.as_str(), own.as_str()], "closing the library puts the chosen picture first");

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Sketcher as u32 }).unwrap();
    let grain = s.engine.configured_brush().grain.as_ref().unwrap().texture.as_ref().map_or(crate::DOCUMENT_PAPER_TEXTURE.to_owned(), |asset| asset.0.to_string());
    let mut first = vec![crate::brush_settings::NO_TEXTURE.to_owned(), grain, crate::DOCUMENT_PAPER_TEXTURE.to_owned(), burlap];
    first.dedup();
    assert_eq!(first_pictures(&pictures(&s, Texture), first.len()), first, "a picture chosen in the library is at hand on the next brush");
}

#[test]
fn the_first_picture_is_the_chosen_one_as_soon_as_the_shape_changes() {
    use crate::{BrushPictureLibrary::Tip, BrushSettingsAction as A, BrushTipShape, TipTarget::Primary};
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let leads = |s: &UiSession<Recorder>| pictures(s, Tip).shown_tile(0).unwrap().selected;
    edit_brush(&mut s, A::SetTipShape { target: Primary, shape: BrushTipShape::Images });
    assert!(leads(&s));
    edit_brush(&mut s, A::SetTipShape { target: Primary, shape: BrushTipShape::Image });
    let other = pictures(&s, Tip).shown_tile(5).unwrap().action.clone();
    s.dispatch(other).unwrap();
    assert!(!leads(&s));
    edit_brush(&mut s, A::Undo);
    assert!(leads(&s));
}

#[test]
fn a_round_tip_has_no_pictures_and_closes_its_library() {
    use crate::{BrushPictureLibrary::{SecondTip, Tip}, BrushSettingsAction as A, BrushTipShape, TipTarget::Primary};
    let mut s = open_brush_settings(DefaultBrushPreset::Halftone);
    let has = |s: &UiSession<Recorder>, library| s.state.brush_settings.as_ref().unwrap().pictures(library).is_some();
    let second = s.state.brush_settings.as_ref().unwrap().second_tip_well.clone().unwrap();
    assert!(!has(&s, Tip) && !second.on && second.pictures.unwrap().tiles[0].selected && has(&s, SecondTip));
    for shape in [BrushTipShape::Image, BrushTipShape::Images] {
        edit_brush(&mut s, A::SetTipShape { target: Primary, shape });
        assert!(has(&s, Tip));
        edit_brush(&mut s, A::Pictures { library: Tip });
        assert!(pictures(&s, Tip).open);
        edit_brush(&mut s, A::SetTipShape { target: Primary, shape: BrushTipShape::Round });
        assert!(!has(&s, Tip));
    }
    edit_brush(&mut s, A::SetTipShape { target: Primary, shape: BrushTipShape::Image });
    assert!(!pictures(&s, Tip).open);
}

#[test]
fn an_open_library_lists_every_picture_by_group_and_search_leaves_it() {
    use crate::{BrushPictureGroup, BrushPictureLibrary::{Texture, Tip}, BrushSettingsAction as A};
    let mut s = open_brush_settings(DefaultBrushPreset::Sumi);
    for library in [Tip, Texture] {
        edit_brush(&mut s, A::Pictures { library });
        let view = pictures(&s, library);
        assert!(view.open && view.groups[0].selected && view.shown.len() == view.tiles.len());
        let front = view.tiles.iter().filter(|tile| tile.group.is_none() || tile.selected || *tile.id == *crate::DOCUMENT_PAPER_TEXTURE).count();
        let rest: Vec<_> = view.shown[front..].iter().map(|&index| (view.tiles[index].group, index)).collect();
        assert!(rest.is_sorted() && view.shown[..front].iter().all(|&index| view.tiles[index].group.is_none() || view.tiles[index].selected || *view.tiles[index].id == *crate::DOCUMENT_PAPER_TEXTURE),
            "the chosen pictures and the drawing's paper come first, the others by group");
        let mut counted = 0;
        for group in &view.groups[1..] {
            s.dispatch(group.action.clone()).unwrap();
            let shown = pictures(&s, library);
            assert!(shown.groups.iter().filter(|g| g.selected).map(|g| &g.label).eq([&group.label]));
            let tiles: Vec<_> = shown.shown.iter().map(|&index| &shown.tiles[index]).filter(|tile| tile.group.is_some()).collect();
            assert!(!tiles.is_empty() && tiles.iter().all(|tile| tile.group == tiles[0].group), "{}", group.label);
            counted += tiles.len();
        }
        assert_eq!(counted, view.tiles.iter().filter(|tile| tile.group.is_some()).count(), "every picture has one group");
    }
    assert!(!pictures(&s, Tip).open, "one library is open at a time");
    edit_brush(&mut s, A::PictureGroup { group: Some(BrushPictureGroup::Cloth) });
    edit_brush(&mut s, A::Search { query: "linen".into() });
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.shown.is_empty(), "the names of pictures are no settings");
    assert!(!view.pictures(Texture).unwrap().open);
    edit_brush(&mut s, A::Search { query: "grain".into() });
    let found = s.state.brush_settings.as_ref().unwrap().shown.iter().find(|group| group.section == crate::BrushSettingsSection::Texture).unwrap();
    assert!(found.show_well && found.rows.iter().any(|row| row.setting.id == "grain_depth"));
    edit_brush(&mut s, A::Pictures { library: Texture });
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.query.is_empty() && view.section == crate::BrushSettingsSection::Texture && view.pictures(Texture).unwrap().open);
}

#[test]
fn a_texture_from_another_brush_brings_its_two_menus_and_undoes_in_one_step() {
    use crate::{BrushPictureGroup, BrushPictureLibrary::Texture, BrushSettingsAction as A};
    let mut s = open_brush_settings(DefaultBrushPreset::Sketcher);
    let preset = s.state.brush.preset;
    let menus = |s: &UiSession<Recorder>| crate::brush_pictures::OwnTexture::menus(crate::TipTarget::Primary).map(|menu| menu.value(s.engine.configured_brush()));
    let before = (s.engine.configured_brush().clone(), menus(&s));
    let texture = crate::brush_pictures::own_textures().iter().find(|texture| texture.menu_values.iter().zip(before.1).all(|(new, old)| *new != old)).unwrap();
    edit_brush(&mut s, A::Pictures { library: Texture });
    let tile = pictures(&s, Texture).tiles.into_iter().find(|tile| *tile.id == *texture.asset).unwrap();
    assert_eq!(tile.group, Some(BrushPictureGroup::Brushes));
    assert!(tile.tooltip.starts_with(&*tile.label) && tile.tooltip.len() > tile.label.len(), "the tooltip names the menus it sets");
    s.dispatch(tile.action.clone()).unwrap();
    assert_eq!(menus(&s), texture.menu_values);
    assert!(!pictures(&s, Texture).note.is_empty());
    edit_brush(&mut s, A::Undo);
    assert_eq!(*s.engine.configured_brush(), before.0);
    assert!(s.tools.overrides.get(&preset).is_none_or(|values| values.is_empty()));

    let paper = layer_core::paper::paper_asset_id("linen");
    edit_brush(&mut s, A::SelectTextureImage { target: crate::TipTarget::Primary, asset: Some(paper) });
    assert_eq!(menus(&s), before.1, "a paper leaves the menus alone");

    let chosen_by_hand = f32::from(texture.menu_values[1]);
    s.dispatch(UiAction::SetToolSetting { id: "grain_mode".into(), value: chosen_by_hand }).unwrap();
    for asset in [None, Some(layer_core::paper::paper_asset_id("canvas")), None] {
        edit_brush(&mut s, A::SelectTextureImage { target: crate::TipTarget::Primary, asset });
        assert_eq!(menus(&s)[1], texture.menu_values[1], "another paper keeps the mode that was chosen by hand");
        edit_brush(&mut s, A::ClearTexture { target: crate::TipTarget::Primary });
    }
}

#[test]
fn a_full_list_of_tip_images_takes_no_more_and_says_why() {
    use crate::{BrushPictureLibrary::Tip, BrushSettingsAction as A, BrushTipShape, TipTarget::Primary};
    let mut s = open_brush_settings(DefaultBrushPreset::Sumi);
    edit_brush(&mut s, A::SetTipShape { target: Primary, shape: BrushTipShape::Images });
    while let Some(tile) = pictures(&s, Tip).tiles.iter().find(|tile| !tile.selected && tile.enabled) {
        s.dispatch(tile.action.clone()).unwrap();
    }
    let view = pictures(&s, Tip);
    let chosen: Vec<_> = view.tiles.iter().filter(|tile| tile.selected).collect();
    assert_eq!(chosen.len(), layer_core::MAX_BRUSH_TIP_IMAGES);
    assert!(chosen.iter().all(|tile| tile.enabled));
    let left = view.tiles.iter().find(|tile| !tile.selected).unwrap();
    assert!(!left.enabled && left.tooltip.contains(&layer_core::MAX_BRUSH_TIP_IMAGES.to_string()));
    let remove = chosen[0].action.clone();
    s.dispatch(remove).unwrap();
    assert!(pictures(&s, Tip).tiles.iter().all(|tile| tile.enabled));
}

fn old_brush_file(base: DefaultBrushPreset, version: u32, brush: serde_json::Value) -> Result<crate::brush_pack::BrushArchiveManifest, crate::brush_pack::ManifestError> {
    let mut file = serde_json::json!({"format": "capy.brushes", "version": version, "kind": "pack", "brushes": [{
        "uid": layer_core::authored::PortableId::random(), "base": format!("builtin:{base:?}"), "name": "Old"}]});
    file["brushes"][0].as_object_mut().unwrap().extend(brush.as_object().unwrap().clone());
    crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&file).unwrap())
}

#[test]
fn saved_bristle_settings_and_brush_type_open_as_a_stamp_brush() {
    let english = Localizer::shared(UiLanguage::English);
    let preset = DefaultBrushPreset::BristlePaintbrush as u32;
    let mut s = session(Platform::Gtk);
    s.select_brush(preset).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.5 }).unwrap();
    let expected = s.engine.configured_brush().clone();
    let settings = std::collections::BTreeMap::from([("flow", 0.5), ("bristle_load", 0.4), ("bristle_scale", 1.5)].map(|(id, value)| (id.to_string(), value)));
    let bristles = serde_json::to_value(&settings).unwrap();

    let mut saved = serde_json::to_value(s.editing_state()).unwrap();
    saved["tools"]["overrides"][preset.to_string()] = bristles.clone();
    let restored = EditingState::restore(&saved.to_string(), &english);
    assert_eq!(restored.tools.overrides[&preset], settings);
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(restored).unwrap();
    assert_eq!(*reopened.engine.configured_brush(), expected);

    let read = |brush: serde_json::Value| old_brush_file(DefaultBrushPreset::BristlePaintbrush, 4, brush).unwrap().brushes.remove(0);
    assert_eq!(read(serde_json::json!({"settings": bristles})).to_snapshot().unwrap().flow, expected.flow);
    let typed = read(serde_json::json!({"settings": bristles, "brush_type": "bristle"}));
    assert_eq!(typed.brush_type, Some(BrushType::Stamp));
    assert!(typed.to_snapshot().unwrap().is_stamp());
}

#[test]
fn unchanged_tip_without_slot_ids_regains_default_slots_and_clears_change_mark() {
    use crate::{BrushSettingsAction, SavedBrushTip, TipTarget};
    use layer_core::recipe::{
        self, Effect, Engine, How, Input, Part, PictureColor, Recipe, Response, Rule, Shape, Tip, TipImage, TipOrder, Tool as RecipeTool, When,
    };
    use layer_core::{PaintHandle, Point, SourceTarget, Stroke, StrokeId, StrokePoint, StrokeTool};

    let english = Localizer::shared(UiLanguage::English);
    let pic1 = layer_core::ROUGH_BLOB_TIP_ASSET;
    let pic2 = layer_core::LEAF_TIP_ASSET;
    let pic3 = layer_core::SPLATTER_TIP_ASSET;
    let pic1_name = recipe::built_in_picture_name(pic1).unwrap().to_owned();
    let pic2_name = recipe::built_in_picture_name(pic2).unwrap().to_owned();

    let rule1 = Rule {
        id: "r1".into(),
        target: "size",
        how: How::Multiply,
        effect: Effect::Driven(Response { by: Input::Pressure, range: [0.0, 1.0], curve: None }, [0.4, 1.0]),
        when: When::new(),
        scale: None,
    };
    let rule2 = Rule {
        id: "r2".into(),
        target: "flow",
        how: How::Multiply,
        effect: Effect::Driven(Response { by: Input::Pressure, range: [0.0, 1.0], curve: None }, [0.2, 0.7]),
        when: When::new(),
        scale: None,
    };
    let make_recipe = |images: Vec<TipImage>| Recipe {
        id: "0123456789abcdef0123456789abcdef".into(),
        name: "Two Picture Brush".into(),
        tool: RecipeTool::Brush,
        main: Part {
            id: "main".into(),
            engine: Engine::Stamp,
            settings: Default::default(),
            procreate: Default::default(),
            curves: Default::default(),
            tip: Tip { shape: Shape::Images, order: Some(TipOrder::Random), images, second_color: None },
            texture: None,
            rules: Vec::new(),
        },
        second: None,
        second_color: None,
        controls: Vec::new(),
        info: Default::default(),
        extra: Default::default(),
        source: None,
    };
    let own_id = crate::tools::OWN_BRUSH_FIRST;
    let install = |recipe: &Recipe| {
        let mut s = session(Platform::Gtk);
        let saved = layer_core::recipe::SavedRecipe::try_from(recipe).unwrap();
        let own = crate::tools::OwnBrush::from_recipe(DefaultBrushPreset::Paintbrush as u32, recipe.name.clone(), saved);
        s.mutate_session(|m| { m.tools.brushes.insert(own_id, own); }).unwrap();
        s.dispatch(UiAction::SelectBrush { id: own_id }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        s
    };
    let paint_dabs = |brush: &layer_core::BrushSnapshot| {
        let point = |x: f32, pressure| StrokePoint {
            position: Point { x, y: 40.0 },
            pressure,
            tilt: [0.2, 0.1],
            twist: 0.0,
            elapsed_micros: x as u32 * 200,
        };
        let stroke = Stroke::new(
            StrokeId(1),
            SourceTarget::Paint(PaintHandle::from_index(1)),
            StrokeTool::Brush,
            brush.clone(),
            vec![point(40.0, 0.25), point(360.0, 0.6), point(700.0, 0.95)],
        )
        .unwrap();
        let mut dabs = Vec::new();
        layer_engine::DabGenerator::generate(&stroke, layer_core::color::RgbSpace::Srgb, &mut dabs);
        dabs
    };
    let mut failures = Vec::new();
    let check_matches_default = |failures: &mut Vec<String>, s: &UiSession<Recorder>, default_dabs: &[layer_render::Dab], configured_dabs: &[layer_render::Dab], case: &str| {
        if let Some(tip) = s.tools.tips.get(&own_id) {
            failures.push(format!("{case}: saved tip entry still present: {tip:?}"));
        }
        let view = s.state.brush_settings.as_ref().unwrap();
        if view.tip_well.as_ref().unwrap().changed {
            failures.push(format!("{case}: tip row marked changed"));
        }
        if view.has_changes || view.changes != 0 {
            failures.push(format!("{case}: brush marked changed (changes={})", view.changes));
        }
        if paint_dabs(&s.tools.brush(own_id).unwrap()) != default_dabs {
            failures.push(format!("{case}: tools.brush painted dabs differ from default"));
        }
        if paint_dabs(s.engine.configured_brush()) != configured_dabs {
            failures.push(format!("{case}: configured brush painted dabs differ from default"));
        }
    };

    let two_pic_recipe = make_recipe(vec![
        TipImage { id: "slot-1".into(), image: pic1_name.clone(), color: None, when: When::new(), weight: Some(2.0), rules: vec![rule1.clone()] },
        TipImage { id: "slot-2".into(), image: pic2_name.clone(), color: None, when: When::new(), weight: Some(5.0), rules: vec![rule2.clone()] },
    ]);
    let s_default = install(&two_pic_recipe);
    let default_brush = s_default.tools.brush(own_id).unwrap();
    let default_dabs = paint_dabs(&default_brush);
    let configured_default_dabs = paint_dabs(s_default.engine.configured_brush());

    let mut plain_second = default_brush.clone();
    let mut imgs = plain_second.tip_images.to_vec();
    imgs[1] = layer_core::BrushTipImage { when: Vec::new(), weight: 1.0, rules: std::sync::Arc::from([]) };
    plain_second.tip_images = imgs.into();
    assert_ne!(paint_dabs(&plain_second), default_dabs, "losing slot-2 rules and weight must change painted dabs");

    let mut s_a = install(&two_pic_recipe);
    s_a.try_mutate_session(|m| {
        m.tools.set_tip(
            own_id,
            TipTarget::Primary,
            SavedBrushTip::Images {
                weights: Vec::new(),
                assets: vec![pic1.into(), pic3.into()],
                order: layer_core::BrushTipOrder::Random,
                colors: Vec::new(),
                slot_ids: vec![Some("slot-1".into()), None],
            },
        )
    })
    .unwrap();
    assert!(s_a.tools.tips.contains_key(&own_id));
    s_a.try_mutate_session(|m| {
        m.tools.set_tip(
            own_id,
            TipTarget::Primary,
            SavedBrushTip::Images {
                weights: Vec::new(),
                assets: vec![pic1.into(), pic2.into()],
                order: layer_core::BrushTipOrder::Random,
                colors: Vec::new(),
                slot_ids: vec![Some("slot-1".into()), None],
            },
        )
    })
    .unwrap();
    s_a.select_brush(own_id).unwrap();
    check_matches_default(&mut failures, &s_a, &default_dabs, &configured_default_dabs, "(a) replace picture 2 and pick the old one again");

    let mut s_b = install(&two_pic_recipe);
    s_b.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::ToggleTipImage { target: TipTarget::Primary, asset: pic2.into() },
    })
    .unwrap();
    assert!(s_b.tools.tips.contains_key(&own_id));
    assert!(s_b.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap().changed);
    s_b.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::ToggleTipImage { target: TipTarget::Primary, asset: pic2.into() },
    })
    .unwrap();
    check_matches_default(&mut failures, &s_b, &default_dabs, &configured_default_dabs, "(b) remove picture 2 and add it again");

    let mut beta_json = serde_json::to_value(s_default.editing_state()).unwrap();
    beta_json["tools"]["tips"][own_id.to_string()] = serde_json::json!({
        "kind": "images",
        "assets": [pic1, pic2],
        "order": "random",
    });
    let restored = EditingState::restore(&beta_json.to_string(), &english);
    let mut s_c = session(Platform::Gtk);
    s_c.restore_editing(restored).unwrap();
    s_c.dispatch(UiAction::SelectBrush { id: own_id }).unwrap();
    s_c.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    check_matches_default(&mut failures, &s_c, &default_dabs, &configured_default_dabs, "(c) 1.2 beta saved tip without slot_ids");
    assert!(failures.is_empty(), "{failures:#?}");

    let custom_pixels: std::sync::Arc<[u8]> = vec![200u8; 16 * 16].into();
    let custom_hash = layer_core::tip_masks::tip_identity(16, 16, &custom_pixels);
    let custom_asset = layer_core::tip_masks::tip_asset_id(&custom_hash);
    let repeated_colored = make_recipe(vec![
        TipImage {
            id: "slot-a".into(),
            image: custom_hash.clone(),
            color: Some(PictureColor::Picture),
            when: When::new(),
            weight: Some(2.0),
            rules: vec![rule1.clone()],
        },
        TipImage {
            id: "slot-b".into(),
            image: custom_hash.clone(),
            color: Some(PictureColor::SecondColor),
            when: When::new(),
            weight: Some(5.0),
            rules: vec![rule2.clone()],
        },
    ]);
    let mut s_rep = install(&repeated_colored);
    s_rep.tip_loaded(&custom_hash, 16, 16, custom_pixels).unwrap();
    let rep_default = s_rep.tools.brush(own_id).unwrap();
    let rep_dabs = paint_dabs(&rep_default);
    let rep_configured_dabs = paint_dabs(s_rep.engine.configured_brush());

    s_rep.try_mutate_session(|m| {
        m.tools.set_tip(
            own_id,
            TipTarget::Primary,
            SavedBrushTip::Images {
                weights: Vec::new(),
                assets: vec![custom_asset.clone(), custom_asset.clone()],
                order: layer_core::BrushTipOrder::Random,
                colors: vec![Some(PictureColor::SecondColor), Some(PictureColor::Picture)],
                slot_ids: vec![Some("slot-b".into()), Some("slot-a".into())],
            },
        )
    })
    .unwrap();
    let reordered = s_rep.tools.brush(own_id).unwrap();
    assert_eq!(reordered.tip_ids.iter().map(AsRef::as_ref).collect::<Vec<_>>(), ["slot-b", "slot-a"]);
    assert_eq!(reordered.tip_images[0], rep_default.tip_images[1]);
    assert_eq!(reordered.tip_images[1], rep_default.tip_images[0]);
    assert_eq!((reordered.tip_color(0), reordered.tip_color(1)), (Some(PictureColor::SecondColor), Some(PictureColor::Picture)));

    s_rep.try_mutate_session(|m| {
        m.tools.set_tip(
            own_id,
            TipTarget::Primary,
            SavedBrushTip::Images {
                weights: Vec::new(),
                assets: vec![custom_asset.clone(), custom_asset.clone()],
                order: layer_core::BrushTipOrder::Random,
                colors: vec![Some(PictureColor::Picture), Some(PictureColor::Main)],
                slot_ids: vec![Some("slot-a".into()), None],
            },
        )
    })
    .unwrap();
    let color_override = s_rep.tools.brush(own_id).unwrap();
    assert!(s_rep.tools.tips.contains_key(&own_id), "explicit color choice stays changed");
    assert_eq!(color_override.tip_ids.iter().map(AsRef::as_ref).collect::<Vec<_>>(), ["slot-a", "slot-b"]);
    assert_eq!(color_override.tip_images[1], rep_default.tip_images[1]);
    assert_eq!(color_override.tip_color(1), Some(PictureColor::Main));

    s_rep.try_mutate_session(|m| {
        m.tools.set_tip(
            own_id,
            TipTarget::Primary,
            SavedBrushTip::Images {
                weights: Vec::new(),
                assets: vec![custom_asset.clone(), custom_asset.clone()],
                order: layer_core::BrushTipOrder::Random,
                colors: vec![Some(PictureColor::Picture), None],
                slot_ids: vec![Some("slot-a".into()), None],
            },
        )
    })
    .unwrap();
    s_rep.select_brush(own_id).unwrap();
    check_matches_default(&mut failures, &s_rep, &rep_dabs, &rep_configured_dabs, "repeated picture re-added without slot_id or color");
    assert!(failures.is_empty(), "{failures:#?}");

    s_rep.try_mutate_session(|m| {
        m.tools.set_tip(
            own_id,
            TipTarget::Primary,
            SavedBrushTip::Images {
                weights: Vec::new(),
                assets: vec![custom_asset.clone(), custom_asset.clone(), custom_asset.clone()],
                order: layer_core::BrushTipOrder::Random,
                colors: vec![Some(PictureColor::Picture), Some(PictureColor::SecondColor), None],
                slot_ids: vec![Some("slot-a".into()), Some("slot-b".into()), None],
            },
        )
    })
    .unwrap();
    let third = s_rep.tools.brush(own_id).unwrap();
    assert_eq!(third.tip_images.len(), 3);
    assert_eq!(third.tip_images[0], rep_default.tip_images[0]);
    assert_eq!(third.tip_images[1], rep_default.tip_images[1]);
    assert_eq!(third.tip_images[2], layer_core::BrushTipImage { when: Vec::new(), weight: 1.0, rules: std::sync::Arc::from([]) });
    assert_eq!(third.tip_color(2), None);
}

#[test]
fn use_picture_colors_switch_shows_toggles_folds_resets_and_undoes() {
    use crate::{
        BrushSettingsAction as A, BrushSettingsFold, BrushSettingsSection, PictureColorTarget,
        SavedBrushTexture, SavedBrushTip, TipTarget, ToolOption,
    };
    use layer_core::recipe::table::Value;
    use layer_core::recipe::{
        Effect, Engine, How, Input, Part, Picture, PictureColor, Recipe, Response, Rule, Shape,
        Texture, Tip, TipImage, TipOrder, Tool as RecipeTool, When,
    };
    use layer_core::tip_masks::{PictureKind, TipPicture};

    let loc = Localizer::shared(UiLanguage::English);
    let rgba_pic = TipPicture { kind: PictureKind::Rgba, width: 4, height: 4, pixels: [230, 30, 30, 255].repeat(16) };
    let two_ink_pic = TipPicture { kind: PictureKind::GrayAlpha, width: 4, height: 4, pixels: [210, 255].repeat(16) };
    let gray_pic = TipPicture { kind: PictureKind::Gray, width: 4, height: 4, pixels: vec![200; 16] };
    let (rgba_id, two_ink_id, gray_id) = (rgba_pic.identity(), two_ink_pic.identity(), gray_pic.identity());
    let (rgba_tip_asset, two_ink_tip_asset, gray_tip_asset) = (
        layer_core::tip_masks::tip_asset_id(&rgba_id),
        layer_core::tip_masks::tip_asset_id(&two_ink_id),
        layer_core::tip_masks::tip_asset_id(&gray_id),
    );
    let rgba_tex_asset = layer_core::paper::paper_asset_id(&rgba_id);
    let load_assets = |s: &mut UiSession<Recorder>| {
        s.tip_picture_loaded(&rgba_id, PictureKind::Rgba, 4, 4, rgba_pic.pixels.clone().into()).unwrap();
        s.tip_picture_loaded(&two_ink_id, PictureKind::GrayAlpha, 4, 4, two_ink_pic.pixels.clone().into()).unwrap();
        s.tip_picture_loaded(&gray_id, PictureKind::Gray, 4, 4, gray_pic.pixels.clone().into()).unwrap();
        s.texture_picture_loaded(&rgba_id, PictureKind::Rgba, 4, 4, rgba_pic.pixels.clone().into()).unwrap();
        s.texture_picture_loaded(&two_ink_id, PictureKind::GrayAlpha, 4, 4, two_ink_pic.pixels.clone().into()).unwrap();
        s.texture_picture_loaded(&gray_id, PictureKind::Gray, 4, 4, gray_pic.pixels.clone().into()).unwrap();
    };
    let rule = |id: &str, target: &'static str, range: [f64; 2]| Rule {
        id: id.into(),
        target,
        how: How::Multiply,
        effect: Effect::Driven(Response { by: Input::Pressure, range: [0.0, 1.0], curve: None }, range),
        when: When::new(),
        scale: None,
    };
    let install_recipe = |name: &str, tip: Tip, texture: Option<Texture>, ribbon: bool| -> (UiSession<Recorder>, u32) {
        let mut settings = std::collections::BTreeMap::new();
        if ribbon {
            settings.insert("grain_placement", Value::Word("follows_stroke"));
        }
        let recipe = Recipe {
            id: "11223344556677889900aabbccddeeff".into(),
            name: name.into(),
            tool: RecipeTool::Brush,
            main: Part {
                id: "main".into(),
                engine: Engine::Stamp,
                settings,
                procreate: Default::default(),
                curves: Default::default(),
                tip,
                texture,
                rules: Vec::new(),
            },
            second: None,
            second_color: None,
            controls: Vec::new(),
            info: Default::default(),
            extra: Default::default(),
            source: None,
        };
        let own_id = crate::tools::OWN_BRUSH_FIRST;
        let mut s = session(Platform::Gtk);
        load_assets(&mut s);
        let saved = layer_core::recipe::SavedRecipe::try_from(&recipe).unwrap();
        let own = crate::tools::OwnBrush::from_recipe(DefaultBrushPreset::Paintbrush as u32, name.into(), saved);
        s.mutate_session(|m| { m.tools.brushes.insert(own_id, own); }).unwrap();
        s.dispatch(UiAction::SelectBrush { id: own_id }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: A::Open }).unwrap();
        (s, own_id)
    };
    let switch_of = |s: &UiSession<Recorder>, target: PictureColorTarget| {
        s.state.brush_settings.as_ref().unwrap().choice(target.setting_id()).cloned()
    };
    let is_on = |choice: &crate::BrushSettingsChoice| match &choice.option {
        ToolOption::Checklist { items, .. } => items[0].selected,
        other => panic!("expected checklist, got {other:?}"),
    };

    let gray_session = open_brush_settings(DefaultBrushPreset::Paintbrush);
    assert!(switch_of(&gray_session, PictureColorTarget::Tip).is_none());
    assert!(switch_of(&gray_session, PictureColorTarget::Texture).is_none());

    let (s_gray, _) = install_recipe(
        "Gray Custom",
        Tip {
            shape: Shape::Images,
            order: None,
            images: vec![TipImage { id: "g".into(), image: gray_id.clone(), color: None, when: When::new(), weight: None, rules: Vec::new() }],
            second_color: None,
        },
        None,
        false,
    );
    assert!(switch_of(&s_gray, PictureColorTarget::Tip).is_none());
    assert_eq!(s_gray.engine.configured_brush().tip.assets()[0].0.as_ref(), gray_tip_asset);

    let (s_two, _) = install_recipe(
        "Two Ink Tip",
        Tip {
            shape: Shape::Images,
            order: None,
            images: vec![TipImage { id: "t".into(), image: two_ink_id.clone(), color: Some(PictureColor::SecondColor), when: When::new(), weight: None, rules: Vec::new() }],
            second_color: None,
        },
        None,
        false,
    );
    let two_choice = switch_of(&s_two, PictureColorTarget::Tip).expect("two-ink switch");
    assert_eq!(two_choice.name(), Some("Use picture colors"));
    assert_eq!(two_choice.description.as_ref(), loc.text(MessageId::BRUSH_SETTINGS_ABOUT_PICTURE_COLORS_TWO_INK).as_ref());
    assert!(two_choice.description.contains("background color"));
    assert!(two_choice.basic && two_choice.enabled && is_on(&two_choice) && !two_choice.changed);

    let (mut s, own_id) = install_recipe(
        "Mixed Multi Tip",
        Tip {
            shape: Shape::Images,
            order: Some(TipOrder::Random),
            images: vec![
                TipImage { id: "slot-rgba".into(), image: rgba_id.clone(), color: Some(PictureColor::Picture), when: When::new(), weight: Some(2.0), rules: vec![rule("r1", "size", [0.4, 1.0])] },
                TipImage { id: "slot-mask".into(), image: gray_id.clone(), color: None, when: When::new(), weight: Some(0.5), rules: vec![rule("r2", "flow", [0.3, 0.9])] },
                TipImage { id: "slot-ink".into(), image: two_ink_id.clone(), color: Some(PictureColor::SecondColor), when: When::new(), weight: Some(3.0), rules: vec![rule("r3", "opacity", [0.5, 1.0])] },
            ],
            second_color: None,
        },
        None,
        false,
    );
    let orig_brush = s.engine.configured_brush().clone();
    edit_brush(&mut s, A::Section { section: BrushSettingsSection::Tip });
    let on_choice = switch_of(&s, PictureColorTarget::Tip).expect("mixed tip switch");
    assert_eq!(on_choice.name(), Some("Use picture colors"));
    assert_eq!(on_choice.description.as_ref(), loc.text(MessageId::BRUSH_SETTINGS_ABOUT_PICTURE_COLORS).as_ref());
    assert!(on_choice.basic && on_choice.enabled && is_on(&on_choice) && !on_choice.changed);
    assert!(s.state.brush_settings.as_ref().unwrap().pad_in_color);

    edit_brush(&mut s, A::SetPictureColors { target: PictureColorTarget::Tip, enabled: false });
    let off_brush = s.engine.configured_brush().clone();
    assert_eq!(off_brush.tip, orig_brush.tip);
    assert_eq!(off_brush.tip_images, orig_brush.tip_images);
    assert_eq!(off_brush.tip_ids, orig_brush.tip_ids);
    assert_eq!(off_brush.tip_colors.as_ref(), &[Some(PictureColor::Main), None, Some(PictureColor::Main)]);
    let view = s.state.brush_settings.as_ref().unwrap();
    let off_choice = view.choice(PictureColorTarget::Tip.setting_id()).unwrap();
    assert!(!is_on(off_choice) && off_choice.changed && off_choice.default_tooltip.contains("On"));
    assert!(!view.tip_well.as_ref().unwrap().changed);
    assert!(view.group(BrushSettingsSection::Tip).unwrap().changed);
    assert_eq!((view.changes, view.changes_text.as_ref(), view.has_changes, view.pad_in_color), (1, "1 change", true, false));

    edit_brush(&mut s, A::Undo);
    assert_eq!(s.engine.configured_brush().tip_colors.as_ref(), &[Some(PictureColor::Picture), None, Some(PictureColor::SecondColor)]);
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 0);
    assert!(!s.state.brush_settings.as_ref().unwrap().has_changes);
    assert!(s.state.brush_settings.as_ref().unwrap().pad_in_color);

    edit_brush(&mut s, A::Redo);
    assert_eq!(s.engine.configured_brush().tip_colors.as_ref(), &[Some(PictureColor::Main), None, Some(PictureColor::Main)]);
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 1);

    s.dispatch(UiAction::ResetToolSetting { id: PictureColorTarget::Tip.setting_id().into() }).unwrap();
    assert_eq!(s.engine.configured_brush().tip_colors.as_ref(), &[Some(PictureColor::Picture), None, Some(PictureColor::SecondColor)]);
    assert_eq!(s.engine.configured_brush().tip_images, orig_brush.tip_images);
    assert_eq!(s.engine.configured_brush().tip_ids, orig_brush.tip_ids);
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 0);
    assert!(!s.state.brush_settings.as_ref().unwrap().has_changes);

    s.dispatch(UiAction::SetToolSetting { id: "pull".into(), value: 0.5 }).unwrap();
    let wet_view = s.state.brush_settings.as_ref().unwrap();
    let wet_choice = wet_view.choice(PictureColorTarget::Tip.setting_id()).unwrap();
    assert!(!wet_choice.enabled && !wet_choice.basic && !wet_choice.in_use);
    assert_eq!(wet_choice.description.as_ref(), loc.text(MessageId::BRUSH_SETTINGS_WORKS_WITHOUT_MIXING).as_ref());
    assert!(wet_view.shown.iter().all(|g| g.choices.iter().all(|c| c.id() != Some(PictureColorTarget::Tip.setting_id()))));
    assert!(wet_view.more.iter().any(|m| m.fold == BrushSettingsFold::More && m.page.choices.iter().any(|c| c.id() == Some(PictureColorTarget::Tip.setting_id()) && !c.enabled)));
    assert!(s.dispatch(UiAction::BrushSettings { action: A::SetPictureColors { target: PictureColorTarget::Tip, enabled: false } }).is_err());

    s.dispatch(UiAction::SetToolSetting { id: "pull".into(), value: 0.0 }).unwrap();
    let dry_again = s.state.brush_settings.as_ref().unwrap().choice(PictureColorTarget::Tip.setting_id()).unwrap();
    assert!(dry_again.enabled && dry_again.basic);

    s.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: 1.0 }).unwrap();
    edit_brush(&mut s, A::SelectTipImage { target: TipTarget::Second, asset: rgba_tip_asset.clone() });
    edit_brush(&mut s, A::Section { section: BrushSettingsSection::SecondTip });
    let sec_view = s.state.brush_settings.as_ref().unwrap();
    assert!(sec_view.group(BrushSettingsSection::SecondTip).unwrap().choices.iter().all(|c| c.id().is_none_or(|id| PictureColorTarget::for_setting(id).is_none())));
    let _ = own_id;

    let (mut s_tex, tex_id) = install_recipe(
        "Colored Ribbon",
        Tip { shape: Shape::Round, order: None, images: Vec::new(), second_color: None },
        Some(Texture {
            id: "strip".into(),
            picture: Picture::Image(rgba_id.clone()),
            color: Some(PictureColor::Picture),
        }),
        true,
    );
    edit_brush(&mut s_tex, A::Section { section: BrushSettingsSection::Texture });
    let ribbon_on = switch_of(&s_tex, PictureColorTarget::Texture).expect("ribbon switch");
    assert!(ribbon_on.basic && ribbon_on.enabled && is_on(&ribbon_on) && !ribbon_on.changed);
    assert_eq!(ribbon_on.name(), Some("Use picture colors"));
    assert_eq!(ribbon_on.description.as_ref(), loc.text(MessageId::BRUSH_SETTINGS_ABOUT_PICTURE_COLORS).as_ref());

    edit_brush(&mut s_tex, A::SetPictureColors { target: PictureColorTarget::Texture, enabled: false });
    assert_eq!(s_tex.engine.configured_brush().grain.as_ref().unwrap().color, Some(PictureColor::Main));
    let tex_view = s_tex.state.brush_settings.as_ref().unwrap();
    assert!(!tex_view.texture_well.as_ref().unwrap().changed);
    assert_eq!((tex_view.changes, tex_view.has_changes, tex_view.pad_in_color), (1, true, false));
    edit_brush(&mut s_tex, A::Undo);
    assert_eq!(s_tex.engine.configured_brush().grain.as_ref().unwrap().color, Some(PictureColor::Picture));
    assert_eq!(s_tex.state.brush_settings.as_ref().unwrap().changes, 0);
    edit_brush(&mut s_tex, A::Redo);
    assert_eq!(s_tex.engine.configured_brush().grain.as_ref().unwrap().color, Some(PictureColor::Main));
    s_tex.dispatch(UiAction::ResetToolSetting { id: PictureColorTarget::Texture.setting_id().into() }).unwrap();
    assert_eq!(s_tex.engine.configured_brush().grain.as_ref().unwrap().color, Some(PictureColor::Picture));
    assert_eq!(s_tex.state.brush_settings.as_ref().unwrap().changes, 0);

    edit_brush(&mut s_tex, A::Search { query: "picture colors".into() });
    assert!(s_tex.state.brush_settings.as_ref().unwrap().shown.iter().any(|g| g.choices.iter().any(|c| c.id() == Some(PictureColorTarget::Texture.setting_id()))));
    edit_brush(&mut s_tex, A::Search { query: String::new() });

    s_tex.dispatch(UiAction::SetToolSetting { id: "grain_placement".into(), value: f32::from(layer_core::GrainPlacement::Moving as u8) }).unwrap();
    assert!(switch_of(&s_tex, PictureColorTarget::Texture).is_none(), "ordinary non-ribbon texture must not show the switch");
    assert!(s_tex.dispatch(UiAction::BrushSettings { action: A::SetPictureColors { target: PictureColorTarget::Texture, enabled: false } }).is_err());

    s_tex.dispatch(UiAction::SetToolSetting { id: "grain_placement".into(), value: f32::from(layer_core::GrainPlacement::FollowsStroke as u8) }).unwrap();
    assert!(switch_of(&s_tex, PictureColorTarget::Texture).is_some());

    s_tex.dispatch(UiAction::SetToolSetting { id: "dilution".into(), value: 0.4 }).unwrap();
    let wet_tex = s_tex.state.brush_settings.as_ref().unwrap();
    let wet_tex_choice = wet_tex.choice(PictureColorTarget::Texture.setting_id()).unwrap();
    assert!(!wet_tex_choice.enabled && !wet_tex_choice.basic);
    assert_eq!(wet_tex_choice.description.as_ref(), loc.text(MessageId::BRUSH_SETTINGS_WORKS_WITHOUT_MIXING).as_ref());
    assert!(wet_tex.more.iter().any(|m| m.fold == BrushSettingsFold::Picture && m.page.choices.iter().any(|c| c.id() == Some(PictureColorTarget::Texture.setting_id()) && !c.enabled)));
    s_tex.dispatch(UiAction::SetToolSetting { id: "dilution".into(), value: 0.0 }).unwrap();

    edit_brush(&mut s_tex, A::SelectTipImage { target: TipTarget::Primary, asset: rgba_tip_asset });
    let blocked_by_tip = switch_of(&s_tex, PictureColorTarget::Texture).unwrap();
    assert!(!blocked_by_tip.enabled && !blocked_by_tip.basic);
    assert_eq!(blocked_by_tip.description.as_ref(), loc.text(MessageId::BRUSH_SETTINGS_WORKS_WITHOUT_COLORED_TIP).as_ref());
    edit_brush(&mut s_tex, A::SetTipShape { target: TipTarget::Primary, shape: crate::BrushTipShape::Round });

    edit_brush(&mut s_tex, A::SetType { brush_type: BrushType::DryMedia });
    edit_brush(&mut s_tex, A::Section { section: BrushSettingsSection::Texture });
    let dry_media_blocked = switch_of(&s_tex, PictureColorTarget::Texture).expect("dry media ribbon switch");
    assert!(!dry_media_blocked.enabled && !dry_media_blocked.basic);
    assert!(dry_media_blocked.description.contains("Stamp"), "{}", dry_media_blocked.description);
    assert!(s_tex.state.brush_settings.as_ref().unwrap().more.iter().any(|m| {
        m.fold == BrushSettingsFold::Picture
            && m.page.choices.iter().any(|c| c.id() == Some(PictureColorTarget::Texture.setting_id()) && !c.enabled)
    }));

    for preset in [DefaultBrushPreset::WatercolorWash, DefaultBrushPreset::GPen, DefaultBrushPreset::Smudge] {
        let b = layer_core::default_brush(preset);
        for target in [PictureColorTarget::Tip, PictureColorTarget::Texture] {
            let reason = crate::tool_settings::picture_colors_blocked(target, &b).expect("non-stamp blocked");
            assert!(reason.text(&loc).contains("Stamp"), "{preset:?} {target:?}: {}", reason.text(&loc));
        }
    }
    let mut ordered_stamp = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    ordered_stamp.stabilization.filter = layer_core::InputFilter::Ordered;
    assert_eq!(
        crate::tool_settings::picture_colors_blocked(PictureColorTarget::Tip, &ordered_stamp).unwrap().text(&loc).as_ref(),
        loc.text(MessageId::BRUSH_SETTINGS_PICTURE_COLORS_UNUSABLE).as_ref(),
    );
    let _ = tex_id;

    let (s_two_strip, _) = install_recipe(
        "Two Ink Ribbon",
        Tip { shape: Shape::Round, order: None, images: Vec::new(), second_color: None },
        Some(Texture {
            id: "strip".into(),
            picture: Picture::Image(two_ink_id.clone()),
            color: Some(PictureColor::SecondColor),
        }),
        true,
    );
    let two_strip = switch_of(&s_two_strip, PictureColorTarget::Texture).expect("two-ink ribbon switch");
    assert_eq!(two_strip.description.as_ref(), loc.text(MessageId::BRUSH_SETTINGS_ABOUT_PICTURE_COLORS_TWO_INK).as_ref());

    let unloaded_tip_recipe = Recipe {
        id: "6677889900aabbccddeeff1122334455".into(),
        name: "Unloaded Two Ink Tip".into(),
        tool: RecipeTool::Brush,
        main: Part {
            id: "main".into(),
            engine: Engine::Stamp,
            settings: Default::default(),
            procreate: Default::default(),
            curves: Default::default(),
            tip: Tip {
                shape: Shape::Images,
                order: None,
                images: vec![TipImage {
                    id: "u-tip".into(),
                    image: two_ink_id.clone(),
                    color: Some(PictureColor::Main),
                    when: When::new(),
                    weight: None,
                    rules: Vec::new(),
                }],
                second_color: None,
            },
            texture: None,
            rules: Vec::new(),
        },
        second: None,
        second_color: None,
        controls: Vec::new(),
        info: Default::default(),
        extra: Default::default(),
        source: None,
    };
    let mut s_unloaded_tip = session(Platform::Gtk);
    let u_tip_id = crate::tools::OWN_BRUSH_FIRST;
    let u_tip_own = crate::tools::OwnBrush::from_recipe(
        DefaultBrushPreset::Paintbrush as u32,
        unloaded_tip_recipe.name.clone(),
        layer_core::recipe::SavedRecipe::try_from(&unloaded_tip_recipe).unwrap(),
    );
    s_unloaded_tip.mutate_session(|m| { m.tools.brushes.insert(u_tip_id, u_tip_own); }).unwrap();
    s_unloaded_tip.dispatch(UiAction::SelectBrush { id: u_tip_id }).unwrap();
    s_unloaded_tip.dispatch(UiAction::BrushSettings { action: A::Open }).unwrap();
    assert!(switch_of(&s_unloaded_tip, PictureColorTarget::Tip).is_none());
    assert!(s_unloaded_tip.dispatch(UiAction::BrushSettings { action: A::SetPictureColors { target: PictureColorTarget::Tip, enabled: true } }).is_err());
    assert!(!s_unloaded_tip.tools.tips.contains_key(&u_tip_id));
    s_unloaded_tip.tip_picture_loaded(&two_ink_id, PictureKind::GrayAlpha, 4, 4, two_ink_pic.pixels.clone().into()).unwrap();
    let loaded_tip_switch = switch_of(&s_unloaded_tip, PictureColorTarget::Tip).expect("switch appears once tip loads");
    assert!(!is_on(&loaded_tip_switch));
    assert_eq!(loaded_tip_switch.description.as_ref(), loc.text(MessageId::BRUSH_SETTINGS_ABOUT_PICTURE_COLORS_TWO_INK).as_ref());
    edit_brush(&mut s_unloaded_tip, A::SetPictureColors { target: PictureColorTarget::Tip, enabled: true });
    assert_eq!(s_unloaded_tip.engine.configured_brush().tip_colors.as_ref(), &[Some(PictureColor::SecondColor)]);

    let unloaded_strip_recipe = Recipe {
        id: "77889900aabbccddeeff112233445566".into(),
        name: "Unloaded Two Ink Strip".into(),
        tool: RecipeTool::Brush,
        main: Part {
            id: "main".into(),
            engine: Engine::Stamp,
            settings: [("grain_placement", Value::Word("follows_stroke"))].into_iter().collect(),
            procreate: Default::default(),
            curves: Default::default(),
            tip: Tip { shape: Shape::Round, order: None, images: Vec::new(), second_color: None },
            texture: Some(Texture {
                id: "u-strip".into(),
                picture: Picture::Image(two_ink_id.clone()),
                color: Some(PictureColor::Main),
            }),
            rules: Vec::new(),
        },
        second: None,
        second_color: None,
        controls: Vec::new(),
        info: Default::default(),
        extra: Default::default(),
        source: None,
    };
    let mut s_unloaded_strip = session(Platform::Gtk);
    let u_strip_own = crate::tools::OwnBrush::from_recipe(
        DefaultBrushPreset::Paintbrush as u32,
        unloaded_strip_recipe.name.clone(),
        layer_core::recipe::SavedRecipe::try_from(&unloaded_strip_recipe).unwrap(),
    );
    s_unloaded_strip.mutate_session(|m| { m.tools.brushes.insert(u_tip_id, u_strip_own); }).unwrap();
    s_unloaded_strip.dispatch(UiAction::SelectBrush { id: u_tip_id }).unwrap();
    s_unloaded_strip.dispatch(UiAction::BrushSettings { action: A::Open }).unwrap();
    assert!(switch_of(&s_unloaded_strip, PictureColorTarget::Texture).is_none());
    assert!(s_unloaded_strip.dispatch(UiAction::BrushSettings { action: A::SetPictureColors { target: PictureColorTarget::Texture, enabled: true } }).is_err());
    assert!(!s_unloaded_strip.tools.textures.contains_key(&u_tip_id));
    s_unloaded_strip.texture_picture_loaded(&two_ink_id, PictureKind::GrayAlpha, 4, 4, two_ink_pic.pixels.into()).unwrap();
    let loaded_strip_switch = switch_of(&s_unloaded_strip, PictureColorTarget::Texture).expect("switch appears once strip loads");
    assert!(!is_on(&loaded_strip_switch));
    assert_eq!(loaded_strip_switch.description.as_ref(), loc.text(MessageId::BRUSH_SETTINGS_ABOUT_PICTURE_COLORS_TWO_INK).as_ref());
    edit_brush(&mut s_unloaded_strip, A::SetPictureColors { target: PictureColorTarget::Texture, enabled: true });
    assert_eq!(s_unloaded_strip.engine.configured_brush().grain.as_ref().unwrap().color, Some(PictureColor::SecondColor));

    let _ = (SavedBrushTexture::Image { asset: rgba_tex_asset, color: None }, SavedBrushTip::image(two_ink_tip_asset));
}

#[test]
fn imported_and_recipe_colored_tips_and_strips_keep_colors_reselect_and_show_tiles() {
    use crate::brush_pictures::{BrushPictureGroup, BrushPictureLibrary};
    use crate::paper_library::{PaperEntry, PaperRequest, PaperResult, tile_preview_base};
    use crate::{BrushSettingsAction as A, BrushTipShape, PictureColorTarget, SavedBrushTip, TipTarget};
    use layer_core::recipe::{table::Value, Engine, Part, Picture, PictureColor, Recipe, Shape, Texture, Tip, TipImage, TipOrder, Tool as RecipeTool, When};
    use layer_core::tip_masks::{PictureKind, TipPicture, tip_asset_id};

    let rgba_pic = TipPicture { kind: PictureKind::Rgba, width: 8, height: 8, pixels: [240, 40, 20, 220].repeat(64) };
    let ga_pic = TipPicture { kind: PictureKind::GrayAlpha, width: 8, height: 8, pixels: [180, 220].repeat(64) };
    let (rgba_id, ga_id) = (rgba_pic.identity(), ga_pic.identity());
    let (rgba_asset, ga_asset) = (tip_asset_id(&rgba_id), tip_asset_id(&ga_id));
    let rgba_tex_asset = layer_core::paper::paper_asset_id(&rgba_id);
    let ga_tex_asset = layer_core::paper::paper_asset_id(&ga_id);
    let rgba_entry = PaperEntry { id: rgba_id.clone(), name: "Red Stamp".into(), bytes: 512, preview: rgba_pic.preview_pixels().into() };

    let pb = DefaultBrushPreset::Paintbrush as u32;
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::BrushSettings { action: A::ImportTip { target: TipTarget::Primary } }).unwrap();
    let req = s.state.requests.iter().rev().find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::ImportTip }).then_some(r.id)).unwrap();
    let capture = s.capture_paper(Some(req)).unwrap();
    s.adopt_paper(
        &capture,
        Ok(PaperResult::TipImported(rgba_id.clone(), PictureKind::Rgba, 8, 8, rgba_pic.pixels.clone().into(), vec![rgba_entry.clone()])),
        false,
    ).unwrap();
    assert_eq!(s.engine.configured_brush().tip_color(0), Some(PictureColor::Picture));
    assert!(s.engine.configured_brush().active_picture_colors());

    let tip_tile = |s: &UiSession<Recorder>, lib: BrushPictureLibrary, asset: &str| {
        s.state.brush_settings.as_ref().unwrap().pictures(lib).unwrap().tiles.iter().find(|t| t.id.as_ref() == asset).cloned().unwrap()
    };
    let imported_tile = tip_tile(&s, BrushPictureLibrary::Tip, &rgba_asset);
    assert!(imported_tile.selected && imported_tile.colored);
    assert_eq!(tile_preview_base(&imported_tile.preview_key), (rgba_asset.as_str(), true));
    s.dispatch(UiAction::BrushSettings { action: A::Pictures { library: BrushPictureLibrary::Tip } }).unwrap();
    let mask_tile = tip_tile(&s, BrushPictureLibrary::Tip, layer_core::ROUGH_BLOB_TIP_ASSET);
    assert!(!mask_tile.colored && mask_tile.preview_key.as_ref() == layer_core::ROUGH_BLOB_TIP_ASSET);
    s.dispatch(UiAction::BrushSettings { action: A::Pictures { library: BrushPictureLibrary::Tip } }).unwrap();

    s.dispatch(UiAction::BrushSettings { action: A::SetPictureColors { target: PictureColorTarget::Tip, enabled: false } }).unwrap();
    let off_tile = tip_tile(&s, BrushPictureLibrary::Tip, &rgba_asset);
    assert!(!off_tile.colored && off_tile.preview_key.as_ref() == rgba_asset);
    s.dispatch(UiAction::BrushSettings { action: A::SetPictureColors { target: PictureColorTarget::Tip, enabled: true } }).unwrap();

    s.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(crate::tool_settings::SECOND_MODE_MASK) }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: A::ImportTip { target: TipTarget::Second } }).unwrap();
    let req2 = s.state.requests.iter().rev().find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::ImportTip }).then_some(r.id)).unwrap();
    let cap2 = s.capture_paper(Some(req2)).unwrap();
    s.adopt_paper(
        &cap2,
        Ok(PaperResult::TipImported(rgba_id.clone(), PictureKind::Rgba, 8, 8, rgba_pic.pixels.clone().into(), vec![rgba_entry.clone()])),
        false,
    ).unwrap();
    assert_eq!(s.tools.second_tips.get(&pb), Some(&SavedBrushTip::image(rgba_asset.clone())));
    let second_tile = tip_tile(&s, BrushPictureLibrary::SecondTip, &rgba_asset);
    assert!(!second_tile.colored && second_tile.preview_key.as_ref() == rgba_asset);

    s.dispatch(UiAction::BrushSettings { action: A::SetTipShape { target: TipTarget::Primary, shape: BrushTipShape::Images } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: A::ToggleTipImage { target: TipTarget::Primary, asset: layer_core::LEAF_TIP_ASSET.into() } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: A::ToggleTipImage { target: TipTarget::Primary, asset: rgba_asset.clone() } }).unwrap();
    assert_eq!(s.engine.configured_brush().tip_color(0), None);
    s.dispatch(UiAction::BrushSettings { action: A::ToggleTipImage { target: TipTarget::Primary, asset: rgba_asset.clone() } }).unwrap();
    assert_eq!(s.engine.configured_brush().tip_color(1), Some(PictureColor::Picture));

    let mut cold = open_brush_settings(DefaultBrushPreset::Paintbrush);
    cold.set_tip_library(vec![rgba_entry]).unwrap();
    cold.dispatch(UiAction::BrushSettings { action: A::SetTipShape { target: TipTarget::Primary, shape: BrushTipShape::Image } }).unwrap();
    cold.dispatch(UiAction::BrushSettings { action: A::Pictures { library: BrushPictureLibrary::Tip } }).unwrap();
    assert!(tip_tile(&cold, BrushPictureLibrary::Tip, &rgba_asset).colored);
    cold.dispatch(UiAction::BrushSettings { action: A::SelectTipImage { target: TipTarget::Primary, asset: rgba_asset.clone() } }).unwrap();
    assert_eq!(cold.tools.tips.get(&pb).and_then(|t| t.color_at(0)), Some(PictureColor::Picture));
    cold.tip_picture_loaded(&rgba_id, PictureKind::Rgba, 8, 8, rgba_pic.pixels.clone().into()).unwrap();
    assert_eq!(cold.engine.configured_brush().tip_color(0), Some(PictureColor::Picture));
    cold.dispatch(UiAction::SetToolSetting { id: "dilution".into(), value: 0.4 }).unwrap();
    let mix_tile = tip_tile(&cold, BrushPictureLibrary::Tip, &rgba_asset);
    assert!(!mix_tile.colored && mix_tile.preview_key.as_ref() == rgba_asset);

    let install = |name: &str, tip: Tip, texture: Option<Texture>, ribbon: bool| {
        let mut settings = std::collections::BTreeMap::new();
        if ribbon { settings.insert("grain_placement", Value::Word("follows_stroke")); }
        let recipe = Recipe {
            id: "2233445566778899aabbccddeeff0011".into(),
            name: name.into(),
            tool: RecipeTool::Brush,
            main: Part { id: "main".into(), engine: Engine::Stamp, settings, procreate: Default::default(), curves: Default::default(), tip, texture, rules: Vec::new() },
            second: None, second_color: None, controls: Vec::new(), info: Default::default(), extra: Default::default(), source: None,
        };
        let mut rec = session(Platform::Gtk);
        let own_id = crate::tools::OWN_BRUSH_FIRST;
        let own = crate::tools::OwnBrush::from_recipe(pb, recipe.name.clone(), layer_core::recipe::SavedRecipe::try_from(&recipe).unwrap());
        rec.mutate_session(|m| { m.tools.brushes.insert(own_id, own); }).unwrap();
        rec.dispatch(UiAction::SelectBrush { id: own_id }).unwrap();
        rec.dispatch(UiAction::BrushSettings { action: A::Open }).unwrap();
        rec
    };

    let mut rec_color_tip = install(
        "Color Tip",
        Tip {
            shape: Shape::Images,
            order: Some(TipOrder::Repeat),
            images: vec![TipImage { id: "a".into(), image: rgba_id.clone(), color: Some(PictureColor::Picture), when: When::new(), weight: None, rules: Vec::new() }],
            second_color: None,
        },
        None,
        false,
    );
    assert!(rec_color_tip.tip_preview(&rgba_asset).is_none());
    rec_color_tip.tip_picture_loaded(&rgba_id, PictureKind::Rgba, 8, 8, rgba_pic.pixels.clone().into()).unwrap();
    let own_color_tile = tip_tile(&rec_color_tip, BrushPictureLibrary::Tip, &rgba_asset);
    assert_eq!((own_color_tile.group, own_color_tile.colored, own_color_tile.preview_side), (Some(BrushPictureGroup::Brushes), true, 64));
    assert_eq!(tile_preview_base(&own_color_tile.preview_key), (rgba_asset.as_str(), true));
    assert_eq!(rec_color_tip.tip_preview(&own_color_tile.preview_key).unwrap().len(), 64 * 64 * 4);

    let mut rec_color_ribbon = install(
        "Color Ribbon",
        Tip { shape: Shape::Round, order: None, images: Vec::new(), second_color: None },
        Some(Texture { id: "t".into(), picture: Picture::Image(rgba_id.clone()), color: Some(PictureColor::Picture) }),
        true,
    );
    assert!(rec_color_ribbon.texture_preview(&rgba_tex_asset).is_none());
    rec_color_ribbon.texture_picture_loaded(&rgba_id, PictureKind::Rgba, 8, 8, rgba_pic.pixels.into()).unwrap();
    let own_color_tex = tip_tile(&rec_color_ribbon, BrushPictureLibrary::Texture, &rgba_tex_asset);
    assert_eq!((own_color_tex.group, own_color_tex.colored, own_color_tex.preview_side), (Some(BrushPictureGroup::Brushes), true, 64));
    assert_eq!(tile_preview_base(&own_color_tex.preview_key), (rgba_tex_asset.as_str(), true));
    assert_eq!(rec_color_ribbon.texture_preview(&own_color_tex.preview_key).unwrap().len(), 64 * 64 * 4);

    let mut rec_two_ink = install(
        "Two Ink",
        Tip {
            shape: Shape::Images,
            order: Some(TipOrder::Repeat),
            images: vec![TipImage { id: "a".into(), image: ga_id.clone(), color: Some(PictureColor::SecondColor), when: When::new(), weight: None, rules: Vec::new() }],
            second_color: None,
        },
        None,
        false,
    );
    rec_two_ink.tip_picture_loaded(&ga_id, PictureKind::GrayAlpha, 8, 8, ga_pic.pixels.clone().into()).unwrap();
    let own_ga_tip = tip_tile(&rec_two_ink, BrushPictureLibrary::Tip, &ga_asset);
    assert_eq!((own_ga_tip.group, own_ga_tip.colored, own_ga_tip.preview_side), (Some(BrushPictureGroup::Brushes), false, 64));
    assert_eq!(own_ga_tip.preview_key.as_ref(), ga_asset);

    let mut rec_ga_ribbon = install(
        "Two Ink Ribbon",
        Tip { shape: Shape::Round, order: None, images: Vec::new(), second_color: None },
        Some(Texture { id: "t".into(), picture: Picture::Image(ga_id.clone()), color: Some(PictureColor::SecondColor) }),
        true,
    );
    rec_ga_ribbon.texture_picture_loaded(&ga_id, PictureKind::GrayAlpha, 8, 8, ga_pic.pixels.into()).unwrap();
    let own_ga_tex = tip_tile(&rec_ga_ribbon, BrushPictureLibrary::Texture, &ga_tex_asset);
    assert_eq!((own_ga_tex.group, own_ga_tex.colored, own_ga_tex.preview_side), (Some(BrushPictureGroup::Brushes), false, 64));
    assert_eq!(own_ga_tex.preview_key.as_ref(), ga_tex_asset);
}

#[test]
fn classic_second_color_mix_can_be_switched_and_survives_edits_resets_and_copies() {
    use crate::BrushSettingsAction as A;
    let mut brush = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    brush.color_dynamics.stamp_secondary_jitter = 0.15;
    brush.color_dynamics.classic_second_color_mix = true;
    let recipe = layer_core::recipe::from_snapshot(&brush, &"a".repeat(32), "Grass", layer_core::recipe::Tool::Brush, &|a| a.0.to_string()).recipe;
    let mut s = session(Platform::Gtk);
    let own_id = crate::tools::OWN_BRUSH_FIRST;
    let own = crate::tools::OwnBrush::from_recipe(DefaultBrushPreset::Paintbrush as u32, recipe.name.clone(), layer_core::recipe::SavedRecipe::try_from(&recipe).unwrap());
    s.mutate_session(|m| { m.tools.brushes.insert(own_id, own); }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: own_id }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: A::Open }).unwrap();
    let colors = |s: &UiSession<Recorder>| s.engine.configured_brush().color_dynamics;
    for on in [false, true] {
        s.dispatch(UiAction::SetToolSetting { id: "classic_second_color_mix".into(), value: f32::from(u8::from(on)) }).unwrap();
        assert_eq!(colors(&s).classic_second_color_mix, on);
    }

    s.dispatch(UiAction::SetToolSetting { id: "stamp_secondary_jitter".into(), value: 0.0 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: A::UpdateDefault }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "stamp_secondary_jitter".into(), value: 0.4 }).unwrap();
    assert_eq!((colors(&s).stamp_secondary_jitter, colors(&s).classic_second_color_mix), (0.4, true));
    s.dispatch(UiAction::BrushSettings { action: A::ResetAll }).unwrap();
    assert_eq!((colors(&s).stamp_secondary_jitter, colors(&s).classic_second_color_mix), (0.0, true));
    s.dispatch(UiAction::BrushSettings { action: A::Duplicate }).unwrap();
    assert!(s.state.brush.preset != own_id && colors(&s).classic_second_color_mix);
    s.dispatch(UiAction::BrushSettings { action: A::SetType { brush_type: BrushType::Ink } }).unwrap();
    assert!(!colors(&s).classic_second_color_mix);
}

#[test]
fn an_eraser_goes_back_to_ink_after_a_stamp_setting_changed() {
    use crate::{BrushSettingsAction as A, BrushType};
    for back in [A::SetType { brush_type: BrushType::Ink }, A::ResetSetting { id: "brush_type".into() }] {
        let mut s = open_brush_settings(DefaultBrushPreset::Eraser);
        let ink = s.engine.configured_brush().clone();
        edit_brush(&mut s, A::SetType { brush_type: BrushType::Stamp });
        s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.7 }).unwrap();
        assert_eq!(BrushType::of(s.engine.configured_brush()), Some(BrushType::Stamp));
        edit_brush(&mut s, back.clone());
        assert_eq!(s.engine.configured_brush(), &ink, "{back:?}");
        assert!(!s.state.brush_settings.as_ref().unwrap().has_changes, "{back:?}");
    }
}

#[test]
fn dry_script_strip_keeps_every_dab_without_inflating_spacing() {
    use crate::BrushSettingsAction;
    for preset in [DefaultBrushPreset::DryScript, DefaultBrushPreset::SplitLiner] {
        let mut s = pad_session(preset);
        s.dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() },
        }).unwrap();
        let req = pad_request(&mut s);
        let mut brush = s.shown_brush();
        let preview = s.tools.preview_of(preset as u32).unwrap();
        let events = crate::swatch_stroke(&preview, &mut brush, [2680., 320.]);
        let (_, _, expected, _) = s.engine
            .resolve_preview_stroke(&brush, &events, [1., 0., 0., 1., 0., 0.], 1., false, None).unwrap();
        assert!(expected.len() > layer_render::MAX_BRUSH_PAD_DABS && expected.len() <= layer_render::MAX_PAD_STAMP_DABS);
        assert_eq!(req.dabs.len(), expected.len(), "{preset:?}");
        assert!(req.dabs.iter().zip(&expected).all(|(a, b)| {
            (a.center.x - b.center.x).abs() <= 1e-3 && (a.center.y - b.center.y).abs() <= 1e-3
                && (a.radii[0] - b.radii[0]).abs() <= 1e-3 && (a.radii[1] - b.radii[1]).abs() <= 1e-3
                && a.is_second_tip() == b.is_second_tip()
        }));
        if preset == DefaultBrushPreset::DryScript {
            s.dispatch(UiAction::SetToolSetting { id: "screen_size".into(), value: 1. }).unwrap();
            let at_100 = pad_request(&mut s);
            s.dispatch(UiAction::SetZoom { zoom: 4. }).unwrap();
            assert_eq!(pad_request(&mut s).dabs, at_100.dabs);
            s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.005 }).unwrap();
            s.dispatch(UiAction::SetToolSetting { id: "count".into(), value: 100. }).unwrap();
            let bounded = pad_request(&mut s);
            assert!(!bounded.dabs.is_empty() && bounded.dabs.len() <= layer_render::MAX_PAD_STAMP_DABS);
        } else {
            let orig_spacing = req.style.spacing;
            s.dispatch(UiAction::SetToolSetting { id: "count".into(), value: 100. }).unwrap();
            let bounded = pad_request(&mut s);
            assert!(!bounded.dabs.is_empty() && bounded.dabs.len() <= layer_render::MAX_PAD_STAMP_DABS);
            assert!(bounded.style.spacing <= orig_spacing * 3.0, "SplitLiner trims count before spacing: {} vs {orig_spacing}", bounded.style.spacing);
        }
    }
}

#[test]
fn pad_delivers_strip_after_brush_texture_load_fails() {
    use crate::{BrushSettingsAction, BrushSettingsSection, paper_library::{PaperEntry, PaperRequest}};
    let mut donor = open_brush_settings(DefaultBrushPreset::Paintbrush);
    donor.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Texture } }).unwrap();
    donor.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTexture { target: crate::TipTarget::Primary } }).unwrap();
    let import_id = donor.state.requests.iter()
        .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::Import { layer: None } }).then_some(r.id)).unwrap();
    let src = gray_texture_source(99);
    let custom_id = crate::paper_library::paper_identity(&src).unwrap();
    let mask = crate::paper_library::texture_mask(&src);
    let entry = PaperEntry { id: custom_id.clone(), name: "Missing".into(), bytes: 256, preview: vec![99; layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE].into() };
    donor.paper_imported(Some(import_id), None, vec![entry], &custom_id, src, mask).unwrap();
    donor.dispatch(UiAction::CompleteRequest { id: import_id, error: None }).unwrap();

    let mut cold = UiSession::blank(StampRecorder::default(), [1200, 900], Platform::Gtk).unwrap();
    cold.restore_editing(donor.editing_state()).unwrap();
    cold.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    cold.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() } }).unwrap();
    let load_id = cold.state.requests.iter()
        .find_map(|r| matches!(&r.kind, HostRequestKind::Paper { request: PaperRequest::Load { id } } if id == &custom_id).then_some(r.id)).unwrap();
    assert!(cold.brush_pad_stamp(None).unwrap().is_none() && cold.renderer_mut().requests.is_empty());

    cold.dispatch(UiAction::CompleteRequest { id: load_id, error: Some("missing texture".into()) }).unwrap();
    assert!(cold.brush_pad_stamp(None).unwrap().is_none());
    let req_id = cold.renderer_mut().requests.last().unwrap().0;
    cold.renderer_mut().complete(req_id, 91);
    let delivered = cold.brush_pad_stamp(None).unwrap().unwrap();
    assert_eq!((delivered.request_id, delivered.pending, delivered.alpha[0]), (req_id, false, 91));
}

#[test]
fn pad_delivers_advancing_pictures_during_slider_drag_and_exact_on_release() {
    use crate::BrushSettingsAction;
    let mut s = pad_session(DefaultBrushPreset::DryFlat);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() } }).unwrap();
    let drag = |s: &mut UiSession<StampRecorder>, phase, value, gesture_id| {
        s.dispatch(UiAction::ToolSettingContact { id: "spacing".into(), phase, value: Some(value), gesture_id }).unwrap();
    };
    assert!(s.brush_pad_stamp(None).unwrap().is_none());
    let first_id = s.renderer_mut().requests.last().unwrap().0;
    s.renderer_mut().complete(first_id, 20);
    let base = s.brush_pad_stamp(None).unwrap().unwrap();
    assert_eq!((base.request_id, base.pending, base.alpha[0]), (first_id, false, 20));

    drag(&mut s, ContactPhase::Down, 0.15, 42);
    let _ = s.brush_pad_stamp(Some(base.request_id)).unwrap();
    let id_a = s.renderer_mut().requests.last().unwrap().0;
    drag(&mut s, ContactPhase::Move, 0.30, 42);
    s.renderer_mut().complete(id_a, 88);
    let mid = s.brush_pad_stamp(Some(base.request_id)).unwrap().unwrap();
    assert_eq!((mid.request_id, mid.pending, mid.alpha[0]), (id_a, true, 88));
    let id_b = s.renderer_mut().requests.last().unwrap().0;

    drag(&mut s, ContactPhase::Up, 0.45, 42);
    s.renderer_mut().complete(id_b, 140);
    let after_up = s.brush_pad_stamp(Some(mid.request_id)).unwrap();
    assert!(after_up.as_ref().is_none_or(|st| st.request_id != id_b || st.alpha.is_empty()));
    let id_final = s.renderer_mut().requests.last().unwrap().0;
    s.renderer_mut().complete(id_final, 210);
    let exact = s.brush_pad_stamp(Some(mid.request_id)).unwrap().unwrap();
    assert_eq!((exact.request_id, exact.pending, exact.alpha[0]), (id_final, false, 210));

    drag(&mut s, ContactPhase::Down, 0.20, 99);
    let _ = s.brush_pad_stamp(Some(exact.request_id)).unwrap();
    let pre_switch = s.renderer_mut().requests.last().unwrap().0;
    s.renderer_mut().complete(pre_switch, 177);
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Crosshatch as u32 }).unwrap();
    assert!(s.brush_pad_stamp(None).unwrap().is_none());
}

#[test]
fn color_mixing_and_taper_in_brush_settings_can_be_used_right_after_a_brush_switch() {
    let mut s = open_brush_settings(DefaultBrushPreset::GPen);
    for (preset, id) in [(DefaultBrushPreset::Paintbrush, tool_settings::COLOR_MIXING), (DefaultBrushPreset::GPen, tool_settings::TAPER)] {
        s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
        let crate::ToolOption::Choice { items, .. } = &s.state.brush_settings.as_ref().unwrap().choice(id).unwrap().option else { panic!("{id}") };
        assert!(items.iter().all(|item| item.enabled), "{id}");
    }
}

const FOR_SEPARATE_COLORS: [(&str, f32); 4] = [("wet_transparency", 1.0), ("blur", 0.25), ("over_paint", 0.3), ("average_pickup", 0.8)];

fn open_mixing_page(s: &mut UiSession<Recorder>) {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S};
    edit_brush(s, A::Section { section: S::Mixing });
    edit_brush(s, A::More { section: S::Mixing, fold: crate::BrushSettingsFold::More });
}

fn mixing_rows(s: &UiSession<Recorder>) -> std::collections::BTreeMap<&'static str, Option<String>> {
    use crate::BrushSettingsItem as Item;
    let group = s.state.brush_settings.as_ref().unwrap().group(crate::BrushSettingsSection::Mixing).unwrap();
    group.items().into_iter().map(|item| match item {
        Item::Row(row) => (row.setting.id, (!row.enabled).then(|| row.setting.details.description.to_string())),
        Item::Choice(choice) => (choice.id().unwrap(), (!choice.enabled).then(|| choice.description.to_string())),
        Item::Color(color) => (color.id, None),
    }).collect()
}

fn pickup_row(s: &UiSession<Recorder>) -> crate::BrushSettingsChoice {
    s.state.brush_settings.as_ref().unwrap().choice_or_order(tool_settings::PICKUP).unwrap().clone()
}

#[test]
fn one_color_dims_the_settings_for_separate_colors_and_keeps_their_values() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S};
    let set = |id: &str, value| UiAction::SetToolSetting { id: id.into(), value };
    let mix = |s: &UiSession<Recorder>| s.engine.configured_brush().wet_mix;
    let changes = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().changes;
    let mut s = open_brush_settings(DefaultBrushPreset::WetRound);
    open_mixing_page(&mut s);
    assert_eq!(shown_ids(&s.state.brush_settings.as_ref().unwrap().shown[0])[..2], ["mix_as_one", "color_mixing"]);
    let row = pickup_row(&s);
    let ToolOption::Choice { label, segmented: true, items, .. } = &row.option else { panic!("{:?}", row.option) };
    assert_eq!((&**label, items.iter().map(|item| (&*item.label, item.selected)).collect::<Vec<_>>()), ("Pickup", vec![("Across the tip", true), ("One color", false)]));
    assert_eq!((&*row.note, row.in_tool_panel, row.changed), ("Each part of the tip picks up its own color, so strokes get streaks.", Some(false), false));

    for (id, value) in FOR_SEPARATE_COLORS { s.dispatch(set(id, value)).unwrap(); }
    let (across, counted) = (mix(&s), changes(&s));
    let whole = layer_core::BrushWetMix { mix_as_one: true, ..across };
    s.dispatch(set("mix_as_one", 1.0)).unwrap();
    assert_eq!((mix(&s), changes(&s)), (whole, counted + 1));
    let row = pickup_row(&s);
    assert_eq!((&*row.note, row.changed, &*row.default_tooltip), ("The whole tip picks up one mixed color, so strokes stay even.", true, "Default: Across the tip. Click to reset."));
    for (id, reason) in mixing_rows(&s) {
        let rests = FOR_SEPARATE_COLORS.iter().any(|(other, _)| *other == id);
        assert_eq!(reason.as_deref(), rests.then_some("Works when Pickup is Across the tip"), "{id}");
    }

    edit_brush(&mut s, A::Undo);
    assert_eq!(mix(&s), across);
    edit_brush(&mut s, A::Redo);
    assert_eq!(mix(&s), whole);
    s.dispatch(set("mix_as_one", 0.0)).unwrap();
    assert_eq!((mix(&s), changes(&s)), (across, counted));
    assert!(mixing_rows(&s).values().all(Option::is_none));
    s.dispatch(set("mix_as_one", 1.0)).unwrap();
    s.dispatch(UiAction::ResetToolSetting { id: "mix_as_one".into() }).unwrap();
    assert_eq!((mix(&s), changes(&s)), (across, counted));

    edit_brush(&mut s, A::ShowInToolPanel { setting: "mix_as_one".into() });
    assert!(s.state.tool_settings_panel().rows.iter().any(|row| matches!(row, ToolPanelRow::Option(ToolOption::Choice { id: "mix_as_one", segmented: false, items, .. }, _) if items.len() == 2)));
    for query in ["clip studio", "average", "one color", "smear"] {
        edit_brush(&mut s, A::Search { query: query.into() });
        assert!(s.state.brush_settings.as_ref().unwrap().shown.iter().any(|group| group.section == S::Mixing && shown_ids(group).contains(&"mix_as_one")), "{query}");
    }
}

#[test]
fn a_saved_one_color_brush_keeps_its_resting_values() {
    use crate::BrushSettingsAction as A;
    let mut brush = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    brush.wet_mix = layer_core::BrushWetMix {
        charge: 0.25, dilution: 0.5, pull: 0.6, blur: 0.25, over_paint: 0.3, average: 0.8,
        transparency: layer_core::WetTransparency::Keep, mix_space: layer_core::ColorMixSpace::Classic, mix_as_one: true, ..Default::default()
    };
    let recipe = layer_core::recipe::from_snapshot(&brush, &"a".repeat(32), "Clip Blend", layer_core::recipe::Tool::Brush, &|a| a.0.to_string()).recipe;
    let saved = layer_core::recipe::SavedRecipe::try_from(&recipe).unwrap();
    let mut s = session(Platform::Gtk);
    let own_id = crate::tools::OWN_BRUSH_FIRST;
    let own = crate::tools::OwnBrush::from_recipe(DefaultBrushPreset::Paintbrush as u32, recipe.name.clone(), saved);
    s.mutate_session(|m| { m.tools.brushes.insert(own_id, own); }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: own_id }).unwrap();
    let stored = |s: &UiSession<Recorder>| s.editing_state().tools.brushes[&own_id].recipe.as_ref().unwrap().text().to_owned();
    let before = (stored(&s), s.engine.configured_brush().clone());

    s.dispatch(UiAction::BrushSettings { action: A::Open }).unwrap();
    open_mixing_page(&mut s);
    assert_eq!((stored(&s), s.engine.configured_brush().clone()), before);
    assert!(!s.state.brush_settings.as_ref().unwrap().has_changes && !s.editing_state().tools.overrides.contains_key(&own_id));

    for (id, value) in [("size", 42.0), ("charge", 0.0), ("dilution", 0.4)] { s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap(); }
    edit_brush(&mut s, A::UpdateDefault);
    let settings = serde_json::from_str::<serde_json::Value>(&stored(&s)).unwrap()["parts"][0]["settings"].clone();
    for (id, value) in [("mix_as_one", serde_json::json!(true)), ("dilution", 0.4.into()), ("blur", 0.25.into()), ("over_paint", 0.3.into()), ("average_pickup", 0.8.into()), ("wet_transparency", "keep".into())] {
        assert_eq!(settings[id], value, "{id}");
    }
    s.dispatch(UiAction::SetToolSetting { id: "mix_as_one".into(), value: 0.0 }).unwrap();
    assert_eq!(s.engine.configured_brush().wet_mix, layer_core::BrushWetMix { charge: 0.0, dilution: 0.4, mix_as_one: false, ..brush.wet_mix });
}

#[test]
fn pickup_is_on_the_mixing_page_of_every_mixing_stamp_and_changes_no_built_in_brush() {
    use crate::BrushSettingsSection as S;
    for preset in DefaultBrushPreset::ALL {
        let s = open_brush_settings(preset);
        let brush = s.engine.configured_brush();
        assert_eq!((brush.wet_mix.mix_as_one, brush.wet_mix.in_effect()), (false, brush.wet_mix), "{preset:?}");
        let view = s.state.brush_settings.as_ref().unwrap();
        let on = |section, id| view.group(section).is_some_and(|group| shown_ids(group).contains(&id));
        assert_eq!(on(S::Mixing, "mix_as_one"), brush.is_stamp() && on(S::Mixing, "color_mixing"), "{preset:?}");
        assert!(!on(S::Main, "mix_as_one"), "{preset:?}");
        assert!(!s.state.tool_settings_panel().rows.iter().any(|row| matches!(row, ToolPanelRow::Option(ToolOption::Choice { id: "mix_as_one", .. }, _))), "{preset:?}");
        if on(S::Mixing, "mix_as_one") {
            let row = pickup_row(&s);
            assert_eq!((row.enabled, row.in_tool_panel), (brush.mixes_stamp_paint(), Some(false)), "{preset:?}");
        }
    }
}

#[test]
fn the_engine_list_turns_the_procreate_style_on_and_off_and_a_mix_stays_a_stamp() {
    use crate::BrushSettingsAction as A;
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let engine = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().brush_type.clone().unwrap();
    let selected = |s: &UiSession<Recorder>| engine(s).options.iter().filter(|option| option.selected).map(|option| option.label.to_string()).collect::<Vec<_>>();
    let pick = |s: &mut UiSession<Recorder>, label: &str| {
        let action = engine(s).options.iter().find(|option| &*option.label == label).unwrap().action.clone();
        s.dispatch(action).unwrap();
    };
    let plain = s.engine.configured_brush().clone();
    assert_eq!(selected(&s), ["Stamp"]);

    pick(&mut s, "Stamp, Procreate style");
    assert_eq!((selected(&s), engine(&s).changed), (vec!["Stamp, Procreate style".into()], true));
    assert!(layer_core::recipe::is_procreate(s.engine.configured_brush()));
    let offers = |s: &UiSession<Recorder>, id: &str| s.state.brush_settings.as_ref().unwrap().row(id).is_some();
    assert!(offers(&s, "pen_taper_start") && offers(&s, "bleed_by_pressure"));

    let styled = s.engine.configured_brush().clone();
    let rows: Vec<_> = s.state.brush_settings.as_ref().unwrap().sections.iter().filter(|group| group.section != crate::BrushSettingsSection::SecondTip)
        .flat_map(|group| &group.rows).flat_map(|row| std::iter::once(row).chain(row.pen_rows())).map(|row| (row.setting.id, row.setting.value, row.setting.numeric.clone())).collect();
    for (id, start, numeric) in rows {
        let value = if start == numeric.max as f32 { numeric.min } else { numeric.max } as f32;
        s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
        assert_eq!(s.state.brush_settings.as_ref().unwrap().row(id).unwrap().setting.value, value, "{id}");
        s.dispatch(UiAction::BrushSettings { action: A::ResetSetting { id: id.into() } }).unwrap();
        assert_eq!(*s.engine.configured_brush(), styled, "{id}");
    }

    s.dispatch(UiAction::SetToolSetting { id: "wet_edge".into(), value: 0.2 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "curve_evaluator".into(), value: 0.0 }).unwrap();
    assert_eq!(selected(&s), ["Stamp"]);
    assert_eq!(tool_settings::value(s.engine.configured_brush(), "input_filter"), Some(1.0));

    pick(&mut s, "Stamp, Procreate style");
    s.dispatch(UiAction::BrushSettings { action: A::ResetSetting { id: "brush_type".into() } }).unwrap();
    assert_eq!((selected(&s), engine(&s).changed), (vec!["Stamp".into()], false));
    assert_eq!(tool_settings::value(s.engine.configured_brush(), "wet_edge_strength"), Some(0.2));
    s.dispatch(UiAction::BrushSettings { action: A::ResetSetting { id: "wet_edge".into() } }).unwrap();
    assert_eq!(*s.engine.configured_brush(), plain);

    for label in ["Stamp, Procreate style", "Ink", "Stamp"] { pick(&mut s, label); }
    assert_eq!((selected(&s), engine(&s).changed), (vec!["Stamp".into()], false));
    assert_eq!(*s.engine.configured_brush(), plain);
}

#[test]
fn undo_and_the_reset_arrow_bring_a_brush_back_from_the_procreate_style() {
    use crate::BrushSettingsAction as A;
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    for preset in DefaultBrushPreset::ALL {
        s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
        let own = s.engine.configured_brush().clone();
        if BrushType::of(&own).is_none() || layer_core::recipe::is_procreate(&own) { continue; }
        for back in [A::Undo, A::ResetSetting { id: "brush_type".into() }] {
            s.dispatch(UiAction::BrushSettings { action: A::SetStampStyle { procreate: true } }).unwrap();
            assert!(layer_core::recipe::is_procreate(s.engine.configured_brush()), "{preset:?}");
            s.dispatch(UiAction::BrushSettings { action: back.clone() }).unwrap();
            assert_eq!(*s.engine.configured_brush(), own, "{preset:?} {back:?}");
        }
    }
}

#[test]
fn a_choice_only_the_procreate_style_has_goes_with_it() {
    use crate::BrushSettingsAction as A;
    use layer_core::{BrushAccumulation::Capped, GrainBlendMode::{Divide, LinearBurn}};
    let leave = [A::SetStampStyle { procreate: false }].into_iter().chain(BrushType::ALL.into_iter().filter(|to| *to != BrushType::Stamp).map(|brush_type| A::SetType { brush_type }));
    for back in leave {
        for (id, value) in [("grain_mode", LinearBurn as u8), ("grain_mode", Divide as u8), ("overlap", Capped as u8)] {
            let mut s = open_brush_settings(DefaultBrushPreset::Charcoal);
            s.dispatch(UiAction::BrushSettings { action: A::SetStampStyle { procreate: true } }).unwrap();
            s.dispatch(UiAction::SetToolSetting { id: id.into(), value: f32::from(value) }).unwrap();
            s.dispatch(UiAction::BrushSettings { action: back.clone() }).unwrap_or_else(|error| panic!("{back:?} {id} {value}: {error}"));
            assert!(!s.tools.overrides.get(&s.state.brush.preset).is_some_and(|values| values.contains_key(id)), "{back:?} {id} {value}");
        }
    }
}

#[test]
fn the_notice_of_a_new_style_names_the_pen_responses_that_go() {
    let mut s = open_brush_settings(DefaultBrushPreset::Sketcher);
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::SetStampStyle { procreate: true } }).unwrap();
    assert_eq!(s.state.notice.as_ref().unwrap().text, "Switched to Stamp, Procreate style. Dropped: Tip angle: Fixed change, Taper, Brush size: Tilt.");
}

#[test]
fn a_setting_resets_with_everything_its_pen_pop_up_holds() {
    use crate::{BrushCurveKey, BrushPenPart, BrushSettingsAction as A, CurveEditorAction, CurveEditorTarget};
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::BrushSettings { action: A::SetStampStyle { procreate: true } }).unwrap();
    let set = |s: &mut UiSession<Recorder>, id: &str, value: f32| s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).map(|_| ()).unwrap();
    let start = s.engine.configured_brush().clone();
    for (id, value) in [("size_by_tilt", 0.5), ("size_pressure_lag", 0.3), ("tilt_start", 0.4)] { set(&mut s, id, value); }
    let tilt_start = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().row("size").unwrap().pen.iter().find_map(|part| match part {
        BrushPenPart::Number { row, use_shared } if row.setting.id == "size_tilt_start" => Some((row.setting.value, use_shared.is_some())),
        _ => None,
    });
    assert_eq!(tilt_start(&s), Some((0.4, false)));
    set(&mut s, "size_tilt_start", 0.25);
    assert_eq!(tilt_start(&s), Some((0.25, true)));
    let action = s.state.brush_settings.as_ref().unwrap().use_shared("size_tilt_start").unwrap().1;
    s.dispatch(action).unwrap();
    assert_eq!(tilt_start(&s), Some((0.4, false)));

    let key = BrushCurveKey::from_response_channel(layer_core::ResponseChannel::PressureSize);
    let epoch = s.state.brush_settings.as_ref().unwrap().curve(key).unwrap().1.controls.epoch;
    for phase in [ContactPhase::Down, ContactPhase::Up] {
        let action = CurveEditorAction::Contact { epoch, phase, point: [50.0, 10.0], extent: [100.0, 100.0], pick_radius: None, contact: None };
        s.dispatch(UiAction::CurveEditor { target: CurveEditorTarget::BrushInput { key }, action }).unwrap();
    }
    let row = s.state.brush_settings.as_ref().unwrap().row("size").unwrap().clone();
    assert!(row.changed && row.pen.iter().any(|part| matches!(part, BrushPenPart::Curve { curve, .. } if curve.modified)));
    set(&mut s, "tilt_start", tool_settings::value(&start, "tilt_start").unwrap());
    s.dispatch(UiAction::BrushSettings { action: A::ResetSetting { id: "size".into() } }).unwrap();
    assert!(!s.state.brush_settings.as_ref().unwrap().row("size").unwrap().changed);
    assert_eq!(*s.engine.configured_brush(), start);
}

#[test]
fn a_fixed_change_is_kept_in_any_order_and_resets_with_its_setting() {
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let start = s.engine.configured_brush().clone();
    let steps = [("angle@leaning", 1.0), ("angle@fixed", -std::f32::consts::FRAC_PI_2)];
    let leaning = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().row("angle").unwrap().pen.iter().find_map(|part| match part {
        crate::BrushPenPart::Choice { choice } if choice.id() == Some("angle@leaning") => Some((matches!(&choice.option, ToolOption::Checklist { items, .. } if items[0].selected), choice.enabled)),
        _ => None,
    });
    assert_eq!(leaning(&s), Some((false, false)));
    for order in [steps, [steps[1], steps[0]]] {
        for (id, value) in order { s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap(); }
        let rule = s.engine.configured_brush().mappings.last().unwrap().clone();
        assert_eq!((rule.target, rule.output_bias, rule.when().len()), (layer_core::BrushTarget::Rotation, steps[1].1, 1));
        let view = s.state.brush_settings.as_ref().unwrap();
        assert!(view.row("angle").unwrap().changed);
        assert_eq!((view.changes, leaning(&s)), (1, Some((true, true))));
        s.dispatch(UiAction::SetToolSetting { id: "angle@fixed".into(), value: 0.0 }).unwrap();
        assert_eq!(leaning(&s), Some((true, false)));
        s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::ResetSetting { id: "angle".into() } }).unwrap();
        assert_eq!(*s.engine.configured_brush(), start);
    }
}

#[test]
fn what_the_tip_angle_follows_counts_as_many_changes_as_it_saves() {
    for preset in [DefaultBrushPreset::Paintbrush, DefaultBrushPreset::Leafield, DefaultBrushPreset::Sketcher] {
        for value in 0..=4u8 {
            let mut s = open_brush_settings(preset);
            s.dispatch(UiAction::SetToolSetting { id: tool_settings::ANGLE_FOLLOW.into(), value: f32::from(value) }).unwrap();
            let saved = s.tools.overrides.get(&(preset as u32)).map_or(0, |values| values.len());
            assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, saved, "{preset:?}: {value}");
        }
    }
}

#[test]
fn a_type_change_keeps_unsaved_values_within_the_range_of_the_new_type() {
    let l = Localizer::shared(UiLanguage::English);
    let mut limited = std::collections::BTreeSet::new();
    for preset in DefaultBrushPreset::ALL {
        let id = preset as u32;
        let own = crate::tools::ToolMemory::default().brush(id).unwrap();
        let Some(from) = BrushType::of(&own) else { continue };
        for to in BrushType::ALL.into_iter().filter(|to| *to != from) {
            let mut tools = crate::tools::ToolMemory::default();
            tools.set_brush_type(id, to).unwrap();
            let target = tools.type_defaults(id).unwrap();
            for (setting, end) in tool_settings::every_id().flat_map(|setting| [(setting, -1e6), (setting, 1e6)]) {
                let value = tool_settings::within(&own, setting, end);
                if value == end || !tool_settings::supports(&target, setting) || tool_settings::within(&target, setting, value) == value { continue; }
                let mut tools = crate::tools::ToolMemory::default();
                if tools.set_override(id, setting, value, &l).is_err() { continue; }
                tools.set_brush_type(id, to).unwrap();
                let brush = tools.brush(id).unwrap_or_else(|why| panic!("{preset:?} {setting} {value} as {to:?}: {why}"));
                assert_eq!(tool_settings::value(&brush, setting), Some(tool_settings::within(&target, setting, value)), "{preset:?} {setting} as {to:?}");
                limited.insert(setting);
            }
        }
    }
    assert!(limited.contains("grain_depth"), "{limited:?}");
}

#[test]
fn a_pen_slider_only_the_editor_shows_keeps_its_name_and_value() {
    let mut s = open_brush_settings(DefaultBrushPreset::GPen);
    let all = UiChange { regions: crate::regions::ALL, ..Default::default() };
    let shown = UiSnapshot::from_state(&s.state, all, 0).publish_session(&mut s, all, 0);
    let view = shown.brush_settings.as_ref().unwrap();
    let hidden = view.sections.iter().flat_map(|group| &group.rows).filter(|row| row.in_tool_panel == Some(false))
        .flat_map(|row| &row.setting.details.dynamics).map(|dynamic| &dynamic.setting).collect::<Vec<_>>();
    assert!(hidden.len() > 10);
    for slider in hidden {
        let found = shown.tool_setting(slider.id).unwrap_or_else(|| panic!("{}", slider.id));
        assert_eq!((&found.label, found.value), (&slider.label, slider.value), "{}", slider.id);
    }
}

#[test]
fn pad_cancels_doomed_in_flight_strip_on_release_and_brush_switch() {
    use crate::BrushSettingsAction;
    let mut s = pad_session(DefaultBrushPreset::DryFlat);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() } }).unwrap();
    let drag = |s: &mut UiSession<StampRecorder>, phase, value, gesture_id| {
        s.dispatch(UiAction::ToolSettingContact { id: "spacing".into(), phase, value: Some(value), gesture_id }).unwrap();
    };
    let _ = s.brush_pad_stamp(None).unwrap();
    let base_id = s.renderer_mut().requests.last().unwrap().0;
    s.renderer_mut().complete(base_id, 20);
    let base = s.brush_pad_stamp(None).unwrap().unwrap();

    drag(&mut s, ContactPhase::Down, 0.15, 42);
    let _ = s.brush_pad_stamp(Some(base.request_id)).unwrap();
    let stale_id = s.renderer_mut().requests.last().unwrap().0;
    drag(&mut s, ContactPhase::Move, 0.30, 42);
    let _ = s.brush_pad_stamp(Some(base.request_id)).unwrap();
    assert_eq!(s.renderer_mut().cancels, 0);

    drag(&mut s, ContactPhase::Up, 0.45, 42);
    let _ = s.brush_pad_stamp(Some(base.request_id)).unwrap();
    assert_eq!(s.renderer_mut().cancels, 1);
    let final_id = s.renderer_mut().requests.last().unwrap().0;
    assert_ne!(final_id, stale_id);
    s.renderer_mut().complete(stale_id, 99);
    let after_stale = s.brush_pad_stamp(Some(base.request_id)).unwrap().unwrap();
    assert_eq!((after_stale.request_id, after_stale.pending), (base.request_id, true));
    s.renderer_mut().complete(final_id, 210);
    let exact = s.brush_pad_stamp(Some(base.request_id)).unwrap().unwrap();
    assert_eq!((exact.request_id, exact.pending, exact.alpha[0]), (final_id, false, 210));

    drag(&mut s, ContactPhase::Down, 0.20, 77);
    let _ = s.brush_pad_stamp(Some(exact.request_id)).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Crosshatch as u32 }).unwrap();
    let _ = s.brush_pad_stamp(None).unwrap();
    assert_eq!(s.renderer_mut().cancels, 2);
}

#[test]
fn pad_drops_stale_strip_after_two_unchanged_frames_with_finger_down_and_keeps_moving_strip() {
    use crate::BrushSettingsAction;
    const PERIOD: u64 = 11_111_111;
    let mut s = pad_session(DefaultBrushPreset::DryFlat);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() } }).unwrap();
    let drag = |s: &mut UiSession<StampRecorder>, phase, value, gesture_id| {
        s.dispatch(UiAction::ToolSettingContact { id: "spacing".into(), phase, value: Some(value), gesture_id }).unwrap();
    };
    let _ = s.brush_pad_stamp_at(None, 0, PERIOD).unwrap();
    let base_id = s.renderer_mut().requests.last().unwrap().0;
    s.renderer_mut().complete(base_id, 20);
    let base = s.brush_pad_stamp_at(None, PERIOD, PERIOD).unwrap().unwrap();
    assert!(!s.renderer_mut().moving);

    let mut now = 10 * PERIOD;
    drag(&mut s, ContactPhase::Down, 0.15, 42);
    let _ = s.brush_pad_stamp_at(Some(base.request_id), now, PERIOD).unwrap();
    let moving_id = s.renderer_mut().requests.last().unwrap().0;
    assert!(s.renderer_mut().moving);
    assert_eq!(s.brush_pad_rest_deadline(PERIOD), Some(now + PERIOD));

    now += PERIOD;
    drag(&mut s, ContactPhase::Move, 0.25, 42);
    let _ = s.brush_pad_stamp_at(Some(base.request_id), now, PERIOD).unwrap();
    now += PERIOD;
    drag(&mut s, ContactPhase::Move, 0.35, 42);
    let _ = s.brush_pad_stamp_at(Some(base.request_id), now, PERIOD).unwrap();
    assert_eq!((s.renderer_mut().cancels, s.renderer_mut().moving), (0, true));
    s.renderer_mut().complete(moving_id, 77);
    let mid = s.brush_pad_stamp_at(Some(base.request_id), now + PERIOD / 4, PERIOD).unwrap().unwrap();
    assert_eq!((mid.request_id, mid.pending, mid.alpha[0]), (moving_id, true, 77));
    let held_id = s.renderer_mut().requests.last().unwrap().0;
    assert_ne!(held_id, moving_id);

    now += PERIOD;
    drag(&mut s, ContactPhase::Move, 0.50, 42);
    let _ = s.brush_pad_stamp_at(Some(mid.request_id), now, PERIOD).unwrap();
    let _ = s.brush_pad_stamp_at(Some(mid.request_id), now + PERIOD / 3, PERIOD).unwrap();
    assert_eq!((s.renderer_mut().cancels, s.renderer_mut().moving), (0, true));

    now += PERIOD;
    let _ = s.brush_pad_stamp_at(Some(mid.request_id), now, PERIOD).unwrap();
    assert_eq!((s.renderer_mut().cancels, s.renderer_mut().moving), (0, true));
    assert_eq!(s.brush_pad_rest_deadline(PERIOD), Some(now + PERIOD));

    now += PERIOD;
    let _ = s.brush_pad_stamp_at(Some(mid.request_id), now, PERIOD).unwrap();
    assert_eq!((s.renderer_mut().cancels, s.renderer_mut().moving), (1, false));
    assert_eq!(s.brush_pad_rest_deadline(PERIOD), None);
    let rested_id = s.renderer_mut().requests.last().unwrap().0;
    assert_ne!(rested_id, held_id);

    s.renderer_mut().complete(held_id, 99);
    let ignored = s.brush_pad_stamp_at(Some(mid.request_id), now + PERIOD, PERIOD).unwrap().unwrap();
    assert_eq!((ignored.request_id, ignored.pending), (mid.request_id, true));

    now += 2 * PERIOD;
    drag(&mut s, ContactPhase::Move, 0.65, 42);
    let _ = s.brush_pad_stamp_at(Some(mid.request_id), now, PERIOD).unwrap();
    assert_eq!((s.renderer_mut().cancels, s.renderer_mut().moving), (1, true));

    s.renderer_mut().complete(rested_id, 180);
    let resumed = s.brush_pad_stamp_at(Some(mid.request_id), now + PERIOD / 4, PERIOD).unwrap().unwrap();
    assert_eq!((resumed.request_id, resumed.pending, resumed.alpha[0]), (rested_id, true, 180));
}

#[test]
fn pad_never_drops_twice_in_a_row_during_pausing_drag_and_still_drops_on_release() {
    use crate::BrushSettingsAction;
    const PERIOD: u64 = 11_111_111;
    let mut s = pad_session(DefaultBrushPreset::DryFlat);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [536., 64.], scale: 1., text: Default::default() } }).unwrap();
    let drag = |s: &mut UiSession<StampRecorder>, phase, value, gesture_id| {
        s.dispatch(UiAction::ToolSettingContact { id: "spacing".into(), phase, value: Some(value), gesture_id }).unwrap();
    };
    let _ = s.brush_pad_stamp_at(None, 0, PERIOD).unwrap();
    let base_id = s.renderer_mut().requests.last().unwrap().0;
    s.renderer_mut().complete(base_id, 20);
    let mut known = s.brush_pad_stamp_at(None, PERIOD, PERIOD).unwrap().unwrap().request_id;

    let mut now = 10 * PERIOD;
    let mut val = 0.15_f32;
    drag(&mut s, ContactPhase::Down, val, 42);
    let _ = s.brush_pad_stamp_at(Some(known), now, PERIOD).unwrap();
    let mut flight = Some((s.renderer_mut().requests.last().unwrap().0, now));
    let mut prev_cancels = s.renderer_mut().cancels;
    let mut shown = 0usize;

    for cycle in 0..4 {
        val += 0.08;
        now += PERIOD;
        drag(&mut s, ContactPhase::Move, val, 42);
        for hold_step in 0..3 {
            if hold_step > 0 { now += PERIOD; }
            if let Some((id, started)) = flight && now.saturating_sub(started) >= 4 * PERIOD {
                s.renderer_mut().complete(id, 40 + (cycle as u8) * 10);
                flight = None;
            }
            if let Some(stamp) = s.brush_pad_stamp_at(Some(known), now, PERIOD).unwrap()
                && !stamp.alpha.is_empty() && stamp.request_id != known
            {
                known = stamp.request_id;
                shown += 1;
            }
            if s.renderer_mut().cancels != prev_cancels {
                prev_cancels = s.renderer_mut().cancels;
                flight = None;
            }
            let latest = s.renderer_mut().requests.last().unwrap().0;
            if flight.is_none() && latest != known {
                flight = Some((latest, now));
            }
        }
    }
    assert!(shown >= 2, "pausing drag must still show strips instead of dropping forever (shown={shown}, cancels={})", s.renderer_mut().cancels);
    assert!(s.renderer_mut().cancels >= 1 && s.renderer_mut().cancels <= 2);

    let cancels_before = s.renderer_mut().cancels;
    val += 0.08;
    now += PERIOD;
    drag(&mut s, ContactPhase::Move, val, 42);
    let _ = s.brush_pad_stamp_at(Some(known), now, PERIOD).unwrap();
    now += PERIOD;
    let _ = s.brush_pad_stamp_at(Some(known), now, PERIOD).unwrap();
    now += PERIOD;
    let _ = s.brush_pad_stamp_at(Some(known), now, PERIOD).unwrap();
    drag(&mut s, ContactPhase::Up, val + 0.05, 42);
    let _ = s.brush_pad_stamp_at(Some(known), now + PERIOD, PERIOD).unwrap();
    assert!(s.renderer_mut().cancels > cancels_before, "pointer up must always drop an outdated strip");
}

#[test]
fn offer_buckets_stay_small_for_every_builtin_brush_and_page() {
    const MAX_BUCKET: usize = 32;
    let largest_bucket = |offers: &crate::control_offers::Offers| -> usize {
        let mut counts = std::collections::HashMap::<u64, usize>::new();
        for entry in &offers.entries {
            *counts.entry(entry.lookup_key()).or_default() += 1;
        }
        counts.into_values().max().unwrap_or(0)
    };
    let surfaces = [
        ControlSurface::BrushSettings,
        ControlSurface::ToolPanel,
        ControlSurface::SettingsBar,
        ControlSurface::Toolbar,
        ControlSurface::WorkspaceTiles,
    ];
    let mut s = session(Platform::Gtk);
    for &preset in DefaultBrushPreset::ALL.iter() {
        if s.dispatch(UiAction::SelectBrush { id: preset as u32 }).is_err() {
            continue;
        }
        if s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).is_err() {
            continue;
        }
        let sections: Vec<_> = s.state.brush_settings.as_ref().unwrap().sections.iter().map(|g| g.section).collect();
        for section in sections {
            s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Section { section } }).unwrap();
            let controls = s.test_controls();
            for surface in surfaces {
                let largest = controls.surface(surface).map_or(0, largest_bucket);
                assert!(largest <= MAX_BUCKET, "{preset:?}/{section:?}/{surface:?}: bucket {largest} > {MAX_BUCKET}");
            }
        }
    }
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::HogFlat as u32 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
    for library in crate::BrushPictureLibrary::ALL {
        s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Pictures { library } }).unwrap();
        let largest = largest_bucket(s.test_controls().surface(ControlSurface::BrushSettings).unwrap());
        assert!(largest <= MAX_BUCKET, "HogFlat/open-{library:?}: bucket {largest} > {MAX_BUCKET}");
    }
}

#[test]
fn kept_library_faces_equal_fresh_build_after_every_setting_and_choice_edit_undo_and_reset() {
    use crate::brush_library::LibraryFaces;
    use crate::BrushSettingsAction as A;

    let assert_fresh = |s: &UiSession<Recorder>, label: &str| {
        let fresh = LibraryFaces::build(&s.tools, s.state.brush.preset, &s.state.localization, &s.state.library_faces);
        assert_eq!(s.state.library_faces, fresh, "{label}");
        assert_eq!(
            s.state.brush_changed,
            s.state.key_settings.is_some() && s.tools.has_changes(s.state.brush.preset),
            "{label}: brush_changed"
        );
    };

    let mut s = session(Platform::Gtk);
    let (mut settings_checked, mut choices_checked) = (0usize, 0usize);
    let mut undo_settings = std::collections::BTreeSet::new();
    let mut undo_choices = std::collections::BTreeSet::new();
    for &preset in DefaultBrushPreset::ALL.iter() {
        if s.dispatch(UiAction::SelectBrush { id: preset as u32 }).is_err() {
            continue;
        }
        if s.dispatch(UiAction::BrushSettings { action: A::Open }).is_err() {
            continue;
        }
        assert_fresh(&s, &format!("{preset:?}/open"));
        let brush_type = crate::BrushType::of(s.engine.configured_brush());
        let view = s.state.brush_settings.as_ref().unwrap();
        let mut seen_settings = std::collections::BTreeSet::new();
        let mut settings = Vec::new();
        let mut seen_choices = std::collections::BTreeSet::new();
        let mut choices = Vec::new();
        for group in &view.sections {
            for row in &group.rows {
                if row.enabled && !row.only_opens && seen_settings.insert(row.setting.id) {
                    settings.push((row.setting.id, pick_distinct_numeric(row.setting.value, &row.setting.numeric)));
                }
            }
            for choice in &group.choices {
                if !choice.enabled {
                    continue;
                }
                let Some(id) = choice.id() else { continue };
                if !seen_choices.insert(id) {
                    continue;
                }
                let (ToolOption::Choice { items, .. } | ToolOption::Checklist { items, .. }) = &choice.option else {
                    continue;
                };
                if let Some(item) = items.iter().find(|item| item.enabled && !item.selected) {
                    choices.push((id, item.action.clone()));
                }
            }
        }

        let mut reset_sample = None;
        for &(id, value) in &settings {
            let need_sample = reset_sample.is_none() && !crate::tool_settings::is_working_setting(id) && id != "drying_time" && id != "liquify_amount";
            let need_undo = undo_settings.insert(id) || need_sample || id == "anti_aliasing";
            if !need_undo {
                continue;
            }
            let before_step = s.brush_history.latest_step_id();
            if s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).is_err() {
                continue;
            }
            if reset_sample.is_none() && s.tools.has_changes(preset as u32) {
                reset_sample = Some((id, value));
            }
            assert_fresh(&s, &format!("{preset:?}/open_set/{id}"));
            if s.brush_history.latest_step_id() != before_step {
                s.dispatch(UiAction::BrushSettings { action: A::Undo }).unwrap();
                assert_fresh(&s, &format!("{preset:?}/undo/{id}"));
                s.dispatch(UiAction::BrushSettings { action: A::Redo }).unwrap();
                assert_fresh(&s, &format!("{preset:?}/redo/{id}"));
            }
            if s.dispatch(UiAction::BrushSettings { action: A::ResetSetting { id: id.into() } }).is_ok() {
                assert_fresh(&s, &format!("{preset:?}/reset/{id}"));
            }
        }

        let mut closed_choices = Vec::new();
        for (id, action) in choices {
            let open_only = matches!(action, UiAction::BrushSettings { .. });
            if !open_only && !undo_choices.insert((brush_type, id)) {
                closed_choices.push((id, action));
                continue;
            }
            let before_step = s.brush_history.latest_step_id();
            if s.dispatch(action).is_err() {
                continue;
            }
            choices_checked += 1;
            assert_fresh(&s, &format!("{preset:?}/choice/{id}"));
            if s.brush_history.latest_step_id() != before_step {
                s.dispatch(UiAction::BrushSettings { action: A::Undo }).unwrap();
                assert_fresh(&s, &format!("{preset:?}/choice_undo/{id}"));
                s.dispatch(UiAction::BrushSettings { action: A::Redo }).unwrap();
            }
            if s.dispatch(UiAction::BrushSettings { action: A::ResetSetting { id: id.into() } }).is_ok() {
                assert_fresh(&s, &format!("{preset:?}/choice_reset/{id}"));
            }
        }

        if let Some((id, value)) = reset_sample {
            s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
            assert!(s.tools.has_changes(preset as u32) && s.state.brush_changed);
            s.dispatch(UiAction::BrushSettings { action: A::ResetAll }).unwrap();
            assert_fresh(&s, &format!("{preset:?}/reset_all"));
            assert!(!s.state.brush_changed);
        }

        s.dispatch(UiAction::BrushSettings { action: A::Close }).unwrap();
        let mut applied_settings = Vec::new();
        for &(id, value) in &settings {
            let before_resolved = std::sync::Arc::clone(&s.state.library_faces.resolved);
            let before_types = s.tools.brush_types.clone();
            if s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).is_err() {
                continue;
            }
            settings_checked += 1;
            applied_settings.push(id);
            assert_eq!(
                s.state.brush_changed,
                s.state.key_settings.is_some() && s.tools.has_changes(preset as u32),
                "{preset:?}/set/{id}: brush_changed"
            );
            if id != "drying_time" && id != "liquify_amount" {
                assert!(
                    std::sync::Arc::ptr_eq(&before_resolved, &s.state.library_faces.resolved),
                    "{preset:?}/set/{id}: faces rebuilt on setting edit"
                );
            }
            if s.tools.brush_types != before_types {
                assert_fresh(&s, &format!("{preset:?}/set/{id}/types"));
            }
        }
        assert_fresh(&s, &format!("{preset:?}/all_settings"));
        for id in applied_settings {
            let _ = s.dispatch(UiAction::ResetToolSetting { id: id.into() });
        }
        assert_fresh(&s, &format!("{preset:?}/reset_tool_all"));

        for (id, action) in closed_choices {
            let before_resolved = std::sync::Arc::clone(&s.state.library_faces.resolved);
            if s.dispatch(action).is_err() {
                continue;
            }
            choices_checked += 1;
            assert_eq!(
                s.state.brush_changed,
                s.state.key_settings.is_some() && s.tools.has_changes(preset as u32),
                "{preset:?}/closed_choice/{id}: brush_changed"
            );
            assert!(
                std::sync::Arc::ptr_eq(&before_resolved, &s.state.library_faces.resolved),
                "{preset:?}/closed_choice/{id}: faces rebuilt on choice edit"
            );
            let _ = s.dispatch(UiAction::ResetToolSetting { id: id.into() });
        }
        assert_fresh(&s, &format!("{preset:?}/closed_choices"));

        if s.dispatch(UiAction::SetBrushSize { value: 64.0 }).is_ok() {
            assert_fresh(&s, &format!("{preset:?}/set_brush_size"));
        }
        if s.dispatch(UiAction::SetBrushOpacity { value: 0.5 }).is_ok() {
            assert_fresh(&s, &format!("{preset:?}/set_brush_opacity"));
        }
        if let Some((id, value)) = reset_sample {
            s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
            assert!(s.tools.has_changes(preset as u32) && s.state.brush_changed);
            s.dispatch(UiAction::Invoke { command: CommandId::ResetBrush }).unwrap();
            assert_fresh(&s, &format!("{preset:?}/reset_brush"));
            assert!(!s.state.brush_changed);
        }
    }
    assert!(settings_checked > 500 && choices_checked > 100, "settings={settings_checked} choices={choices_checked}");
}

#[test]
fn number_edit_keeps_library_faces_while_type_name_set_and_language_refresh_them() {
    use crate::{BrushLibraryAction, BrushSettingsAction as A, BrushType, SetKey, ToolGroup};
    let mut s = open_brush_settings(DefaultBrushPreset::HogFlat);
    let all = UiChange { regions: crate::regions::ALL, ..Default::default() };
    let mut snap = UiSnapshot::from_state(&s.state, all, 0).publish_session(&mut s, all, 0);

    let dest0 = std::sync::Arc::clone(&snap.brush.library_destinations);
    let resolved0 = std::sync::Arc::clone(&s.state.library_faces.resolved);
    for action in [
        UiAction::SetToolSetting { id: "size".into(), value: 42.0 },
        UiAction::SetBrushSize { value: 64.0 },
        UiAction::SetBrushOpacity { value: 0.5 },
    ] {
        let change = s.dispatch(action).unwrap();
        snap = snap.publish_session(&mut s, change, 0);
        assert!(std::sync::Arc::ptr_eq(&dest0, &snap.brush.library_destinations));
        assert!(std::sync::Arc::ptr_eq(&resolved0, &s.state.library_faces.resolved));
    }

    assert!(s.state.library_faces.resolved.can_erase(DefaultBrushPreset::HogFlat as u32));
    let change = s.dispatch(UiAction::BrushSettings { action: A::SetType { brush_type: BrushType::Watercolor } }).unwrap();
    snap = snap.publish_session(&mut s, change, 0);
    assert!(!std::sync::Arc::ptr_eq(&dest0, &snap.brush.library_destinations));
    assert!(!std::sync::Arc::ptr_eq(&resolved0, &s.state.library_faces.resolved));
    assert!(!s.state.library_faces.resolved.can_erase(DefaultBrushPreset::HogFlat as u32));

    let change = s.dispatch(UiAction::BrushSettings { action: A::Duplicate }).unwrap();
    snap = snap.publish_session(&mut s, change, 0);
    let own = s.state.brush.preset;
    let dest1 = std::sync::Arc::clone(&snap.brush.library_destinations);
    let change = s.dispatch(UiAction::BrushSettings { action: A::Rename { id: own, name: "Renamed Brush".into() } }).unwrap();
    snap = snap.publish_session(&mut s, change, 0);
    assert!(!std::sync::Arc::ptr_eq(&dest1, &snap.brush.library_destinations));
    assert_eq!(s.state.library_faces.brush_face(own).unwrap().label, "Renamed Brush");

    let dest2 = std::sync::Arc::clone(&snap.brush.library_destinations);
    let target_set = SetKey::Builtin(ToolGroup::Ink);
    let change = s.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::MoveBrushes { ids: [own].into(), destination: target_set, index: None },
    }).unwrap();
    snap = snap.publish_session(&mut s, change, 0);
    assert!(!std::sync::Arc::ptr_eq(&dest2, &snap.brush.library_destinations));
    assert_eq!(s.state.library_faces.brush_face(own).unwrap().set, target_set);

    let dest3 = std::sync::Arc::clone(&snap.brush.library_destinations);
    let en_label = s.state.library_faces.brush_face(DefaultBrushPreset::GPen as u32).unwrap().label.clone();
    assert!(s.set_localization(Localizer::shared(UiLanguage::Japanese)));
    snap = snap.publish_session(&mut s, all, 0);
    assert!(!std::sync::Arc::ptr_eq(&dest3, &snap.brush.library_destinations));
    assert_ne!(s.state.library_faces.brush_face(DefaultBrushPreset::GPen as u32).unwrap().label, en_label);
}

#[test]
fn closed_picture_library_builds_only_shown_rows_and_opening_shows_all_with_chosen_in_view() {
    use crate::{BrushPictureLibrary::{self, SecondTexture, SecondTip, Texture, Tip}, BrushSettingsAction as A, TipTarget};
    let expected_full = |lib: BrushPictureLibrary| match lib {
        Tip => layer_core::tip_masks::BUILTIN_TIPS.len(),
        SecondTip => 1 + layer_core::tip_masks::BUILTIN_TIPS.len(),
        Texture | SecondTexture => {
            2 + layer_core::paper::built_in_papers().iter().filter(|p| p.texture.is_some()).count()
                + crate::brush_pictures::own_textures().len()
        }
    };
    let mut s = open_brush_settings(DefaultBrushPreset::HogFlat);
    for library in BrushPictureLibrary::ALL {
        let closed = pictures(&s, library);
        assert!(!closed.open);
        assert_eq!(closed.tiles.len(), crate::BrushPicturesView::CLOSED_PICTURES);
        assert_eq!(closed.shown.len(), closed.tiles.len());
        assert!((0..2).any(|pos| closed.shown_tile(pos).is_some_and(|t| t.selected)));

        edit_brush(&mut s, A::Pictures { library });
        let opened = pictures(&s, library);
        assert!(opened.open);
        assert_eq!(opened.tiles.len(), expected_full(library));
        assert_eq!(opened.shown.len(), opened.tiles.len());
        assert!((0..2).any(|pos| opened.shown_tile(pos).is_some_and(|t| t.selected)));

        edit_brush(&mut s, A::Pictures { library });
        assert_eq!(pictures(&s, library).tiles.len(), crate::BrushPicturesView::CLOSED_PICTURES);
    }

    edit_brush(&mut s, A::Pictures { library: Tip });
    edit_brush(&mut s, A::SelectTipImage { target: TipTarget::Primary, asset: layer_core::LEAF_TIP_ASSET.into() });
    edit_brush(&mut s, A::Pictures { library: Tip });
    let closed_tip = pictures(&s, Tip);
    assert_eq!(closed_tip.tiles.len(), crate::BrushPicturesView::CLOSED_PICTURES);
    assert_eq!(closed_tip.shown_tile(0).map(|t| (t.id.as_ref(), t.selected)), Some((layer_core::LEAF_TIP_ASSET, true)));

    let linen = layer_core::paper::paper_asset_id("linen");
    edit_brush(&mut s, A::Pictures { library: Texture });
    edit_brush(&mut s, A::SelectTextureImage { target: TipTarget::Primary, asset: Some(linen.clone()) });
    edit_brush(&mut s, A::Search { query: "grain".into() });
    let after_search = pictures(&s, Texture);
    assert!(!after_search.open && after_search.tiles.len() == crate::BrushPicturesView::CLOSED_PICTURES);
    assert_eq!(after_search.shown_tile(1).map(|t| (t.id.as_ref(), t.selected)), Some((linen.as_str(), true)));

    edit_brush(&mut s, A::Pictures { library: Texture });
    let reopened = pictures(&s, Texture);
    assert!(reopened.open && reopened.tiles.len() == expected_full(Texture));
    assert_eq!(reopened.shown_tile(1).map(|t| (t.id.as_ref(), t.selected)), Some((linen.as_str(), true)));
}
