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
    assert_eq!((view.preset, view.changes, view.section), (spray, 0, BrushSettingsSection::Tip));
    assert_eq!(shown(&s), [BrushSettingsSection::Tip]);
    let order = view.sections.iter().map(|group| BrushSettingsSection::ALL.iter().position(|s| *s == group.section)).collect::<Vec<_>>();
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    let listed = view.sections.iter().flat_map(|group| group.rows.iter().map(|row| row.setting.id)).collect::<Vec<_>>();
    assert_eq!(listed.len(), s.state.tool_settings.len());
    assert!(s.state.tool_settings.iter().all(|setting| listed.contains(&setting.id)));
    let size = view.group(BrushSettingsSection::Tip).unwrap().rows.iter().find(|row| row.setting.id == "size").unwrap();
    assert_eq!((size.inputs.as_slice(), size.pen_tooltip.as_ref(), size.default_tooltip.as_ref()), ([crate::PenInput::Pressure].as_slice(), "Pressure", "Default: 34 px"));
    let [low, high] = size.pen_range.expect("pressure sweeps size");
    assert!(low < size.setting.value && (high - size.setting.value).abs() < 1e-3, "{low} {high}");
    assert!(view.group(BrushSettingsSection::Tip).unwrap().rows.iter().find(|row| row.setting.id == "hardness").unwrap().pen_range.is_none());
    let stroke = view.group(BrushSettingsSection::Stroke).expect("stroke");
    let spacing = stroke.rows.iter().find(|row| row.setting.id == "spacing").expect("spacing");
    assert!(!spacing.changed);

    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: spacing.default * 2. }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    let stroke = view.group(BrushSettingsSection::Stroke).unwrap();
    assert!(stroke.changed && stroke.rows.iter().any(|row| row.setting.id == "spacing" && row.changed));
    assert_eq!((view.changes, view.changes_text.as_ref()), (1, "1 change"));
    assert!(!view.group(BrushSettingsSection::Tip).unwrap().changed);

    let in_panel = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().sections.iter()
        .flat_map(|group| &group.rows).find(|row| row.setting.id == "spacing").unwrap().in_tool_panel;
    assert_eq!(in_panel(&s), Some(false));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() } }).unwrap();
    assert_eq!(in_panel(&s), Some(true));
    assert!(s.state.tool_panel_settings().any(|setting| setting.id == "spacing"));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "SPAC".into() } }).unwrap();
    assert_eq!(shown(&s), [BrushSettingsSection::Stroke]);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "jitter".into() } }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!(shown(&s), [BrushSettingsSection::Tip]);
    assert_eq!(view.shown[0].rows.iter().map(|row| row.setting.id).collect::<Vec<_>>(), ["size_jitter", "rotation_jitter"]);
    assert!(view.group(BrushSettingsSection::Tip).unwrap().choices.iter().any(|choice| matches!(choice.option, ToolOption::Checklist { id: "initial_direction", .. })));
    assert!(view.shown[0].choices.is_empty(), "a search lists only the settings it matches");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "glaze".into() } }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!(shown(&s), [BrushSettingsSection::Blending]);
    assert!(view.shown[0].choices.iter().any(|choice| matches!(choice.option, ToolOption::Choice { id: "overlap", .. })));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "zzz".into() } }).unwrap();
    assert!(shown(&s).is_empty());
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Stroke } }).unwrap();
    assert_eq!((s.state.brush_settings.as_ref().unwrap().query.as_str(), shown(&s).as_slice()), ("", [BrushSettingsSection::Stroke].as_slice()));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetAll }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!(view.changes, 0);
    assert!(view.sections.iter().all(|group| !group.changed));
    assert!(!s.tools.overrides.contains_key(&spray));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    assert!(s.state.brush_settings.is_none());
}

#[test]
fn double_tapping_a_brush_opens_brush_settings_where_the_editor_exists() {
    for platform in [Platform::Gtk, Platform::Web] {
        let mut s = session(platform);
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Spray as u32 }).unwrap();
        assert!(s.state.tool_set.subtools.iter().all(|item| matches!(item.action, UiAction::SelectBrush { .. })));
        let edit = s.state.tool_set.edit.clone();
        if platform == Platform::Gtk {
            assert_eq!(edit, Some(UiAction::Invoke { command: CommandId::EditBrush }));
            s.dispatch(edit.unwrap()).unwrap();
            assert!(s.state.brush_settings.is_some());
            s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Eraser as u32 }).unwrap();
            assert_eq!(s.state.brush_settings.as_ref().unwrap().preset, DefaultBrushPreset::Eraser as u32);
            s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Hand } }).unwrap();
            assert!(s.state.brush_settings.is_none());
        } else {
            assert_eq!(edit, None);
            assert!(s.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).is_err() || s.state.brush_settings.is_none());
        }
    }
}

#[test]
fn pen_dynamics_amounts_edit_the_brush_mappings_and_reset_with_their_setting() {
    use crate::{BrushSettingsAction, BrushSettingsSection, PenInput};
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let spray = DefaultBrushPreset::Spray as u32;
    let row = |s: &UiSession<Recorder>, id: &str| s.state.brush_settings.as_ref().unwrap().sections.iter()
        .flat_map(|group| &group.rows).find(|row| row.setting.id == id).unwrap().clone();
    let size = row(&s, "size");
    let pressure = size.dynamics.iter().find(|d| d.input == PenInput::Pressure).unwrap();
    assert!((pressure.setting.value - 0.85).abs() < 1e-6 && !pressure.changed);
    assert_eq!(size.dynamics.iter().map(|d| d.input).collect::<Vec<_>>(), [PenInput::Pressure, PenInput::Tilt, PenInput::Speed, PenInput::Random]);

    s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.5 }).unwrap();
    let size = row(&s, "size");
    assert!(size.changed && size.dynamics[0].changed && (size.dynamics[0].setting.value - 0.5).abs() < 1e-6);
    let mapping = s.engine.configured_brush().mappings.iter().find(|m| m.target == layer_core::BrushTarget::Diameter).copied().unwrap();
    assert!((mapping.output_bias - 0.5).abs() < 1e-6 && (mapping.output_scale - 0.5).abs() < 1e-6);

    s.dispatch(UiAction::SetToolSetting { id: "spacing@tilt".into(), value: 0.4 }).unwrap();
    let spacing = row(&s, "spacing");
    assert_eq!(spacing.inputs, [PenInput::Tilt]);
    assert!(spacing.pen_range.is_some());
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 2);
    s.dispatch(UiAction::SetToolSetting { id: "spacing@tilt".into(), value: 0. }).unwrap();
    assert!(row(&s, "spacing").inputs.is_empty() && !row(&s, "spacing").changed);

    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 60. }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "size".into() } }).unwrap();
    let size = row(&s, "size");
    assert!(!size.changed && size.dynamics.iter().all(|d| !d.changed));
    assert!(!s.tools.overrides.contains_key(&spray));
    assert!(s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 1.5 }).is_err());
    assert_eq!(s.state.brush_settings.as_ref().unwrap().section, BrushSettingsSection::Tip);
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
fn blend_mode_and_overlap_choices_edit_the_brush_from_blending() {
    use crate::{BrushSettingsAction, BrushSettingsSection};
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let choice = |s: &UiSession<Recorder>, id: &str| s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Blending).unwrap()
        .choices.iter().find(|choice| matches!(&choice.option, ToolOption::Choice { id: found, .. } if *found == id)).cloned().unwrap();
    let overlap = choice(&s, "overlap");
    let ToolOption::Choice { items, .. } = &overlap.option else { unreachable!() };
    assert_eq!(items.iter().map(|item| (item.label.as_ref(), item.selected)).collect::<Vec<_>>(), [("Build up", true), ("Glaze", false), ("Maximum", false), ("Gradual", false)]);
    let context = s.state.toolbar_context();
    s.dispatch(UiAction::ToolbarEdit { context, action: Box::new(items[1].action.clone()) }).unwrap();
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
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.5 }).unwrap();
    let step = |s: &mut UiSession<Recorder>, action| s.dispatch(UiAction::BrushSettings { action }).unwrap();
    step(&mut s, BrushSettingsAction::Undo);
    assert_eq!((s.engine.configured_brush().spacing, s.engine.configured_brush().flow), (0.5, layer_core::default_brush(DefaultBrushPreset::Spray).flow));
    step(&mut s, BrushSettingsAction::Undo);
    assert!(!s.tools.overrides.contains_key(&spray), "{:?}", s.tools.overrides);
    assert!(!view(&s).can_undo && view(&s).can_redo);
    step(&mut s, BrushSettingsAction::Redo);
    assert_eq!(s.engine.configured_brush().spacing, 0.5);
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.2 }).unwrap();
    assert!(!view(&s).can_redo, "a new edit clears redo");
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Eraser as u32 }).unwrap();
    assert!(!view(&s).can_undo, "each brush starts its own history");
}

#[test]
fn undo_keys_step_brush_settings_while_it_is_open_and_other_shortcuts_wait() {
    use crate::BrushSettingsAction;
    let mut s = session(Platform::Gtk);
    let spray = DefaultBrushPreset::Spray as u32;
    s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.5 }).unwrap();
    let key = |s: &mut UiSession<Recorder>, key: &str, shift: bool| {
        let modifiers = Modifiers { command: key != "b", shift, ..Default::default() };
        let reply = s.input(UiInput::Key { latin: None, key: key.into(), pressed: true, repeat: false, modifiers, editing: true, divider: None }).unwrap();
        s.input(UiInput::Key { latin: None, key: key.into(), pressed: false, repeat: false, modifiers, editing: true, divider: None }).unwrap();
        reply.handled
    };
    let revision = s.engine.document().revision;
    assert!(key(&mut s, "z", false), "a focused slider still lets Undo reach Brush Settings");
    assert!(!s.tools.overrides.contains_key(&spray));
    assert!(key(&mut s, "z", true));
    assert_eq!(s.engine.configured_brush().spacing, 0.5);
    assert_eq!(s.engine.document().revision, revision, "the drawing's history is untouched");
    let tool = s.state.brush.tool;
    assert!(!key(&mut s, "b", false));
    assert_eq!(s.state.brush.tool, tool, "canvas shortcuts wait while Brush Settings is open");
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
    let edited = edit_value(&edited, "initial_direction", 1.).unwrap();
    assert!(edited.shape.initial_direction);
    let edited = edit_value(&edited, "anti_aliasing", 0.).unwrap();
    assert!(!edited.rendering.anti_aliasing);
    let contact = layer_core::default_brush(DefaultBrushPreset::Pencil);
    for id in ["blend_mode", "overlap", "tilt_gradation", "grain_scale", "anti_aliasing"] {
        assert!(value(&contact, id).is_none() && edit_value(&contact, id, 1.).is_err(), "{id} stays off contact brushes");
    }
}

#[test]
fn the_tool_panel_shows_key_settings_and_brush_settings_turns_others_on_for_that_brush() {
    use crate::BrushSettingsAction;
    let panel = |s: &UiSession<Recorder>| s.state.tool_panel_settings().map(|setting| setting.id).collect::<Vec<_>>();
    let mut s = session(Platform::Gtk);
    let spray = DefaultBrushPreset::Spray as u32;
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    let ring = tool_settings::ring_defaults(spray, s.engine.configured_brush(), &s.state.tool_settings);
    let key = s.state.tool_settings.iter().map(|setting| setting.id)
        .filter(|id| ["size", "flow", "strength"].contains(id) || ring.contains(id)).collect::<Vec<_>>();
    assert!(key.contains(&"size") && key.len() < s.state.tool_settings.len());
    assert_eq!(panel(&s), key);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    assert!(s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "size".into() } }).is_err(), "size always shows");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() } }).unwrap();
    let mut with_spacing = key.clone();
    with_spacing.push("spacing");
    let order = |ids: &[&str]| s.state.tool_settings.iter().map(|setting| setting.id).filter(|id| ids.contains(id)).collect::<Vec<_>>();
    assert_eq!(panel(&s), order(&with_spacing));
    let hidden = ring[0];
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: hidden.into() } }).unwrap();
    assert!(!panel(&s).contains(&hidden));
    let chosen = panel(&s);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Eraser as u32 }).unwrap();
    assert!(!panel(&s).contains(&"spacing"), "each brush keeps its own panel");
    let saved = s.editing_state();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(saved).unwrap();
    restored.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    assert_eq!(panel(&restored), chosen);

    let mut other = session(Platform::Android);
    other.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    assert!(other.state.key_settings.is_none());
    assert_eq!(panel(&other).len(), other.state.tool_settings.len(), "without Brush Settings the panel keeps every setting");
}
