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
    let every = view.sections.iter().map(|group| group.section).collect::<Vec<_>>();
    assert!(every.len() > 1);
    assert_eq!(shown(&s), [BrushSettingsSection::Tip], "without a query the page shows the chosen section");
    let order = view.sections.iter().map(|group| BrushSettingsSection::ALL.iter().position(|s| *s == group.section)).collect::<Vec<_>>();
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    let listed = view.pinned.iter().chain(view.sections.iter().flat_map(|group| &group.rows)).map(|row| row.setting.id).collect::<Vec<_>>();
    assert_eq!(listed.len(), s.state.tool_settings.len());
    assert!(s.state.tool_settings.iter().all(|setting| listed.contains(&setting.id)));
    let size = view.row("size").unwrap();
    assert_eq!((size.inputs.as_slice(), size.pen_tooltip.as_ref(), size.default_tooltip.as_ref()), ([crate::PenInput::Pressure].as_slice(), "Pressure", "Default: 34 px. Click to reset."));
    let [low, high] = size.pen_range.expect("pressure sweeps size");
    assert!(low < size.setting.value && (high - size.setting.value).abs() < 1e-3, "{low} {high}");
    assert!(view.row("hardness").unwrap().pen_range.is_none());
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
    assert_eq!(in_panel(&s), Some(false));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() } }).unwrap();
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
    assert_eq!(shown(&s), [BrushSettingsSection::Stroke]);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "jitter".into() } }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!(shown(&s), [BrushSettingsSection::Tip, BrushSettingsSection::Stroke, BrushSettingsSection::Color]);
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
fn tapping_the_selected_brush_opens_brush_settings_where_the_editor_exists() {
    for platform in [Platform::Gtk, Platform::Web] {
        let mut s = session(platform);
        let (spray, eraser) = (UiAction::SelectBrush { id: DefaultBrushPreset::Spray as u32 }, UiAction::SelectBrush { id: DefaultBrushPreset::Eraser as u32 });
        s.dispatch(spray.clone()).unwrap();
        assert!(s.state.tool_set.subtools.iter().all(|item| matches!(item.action, UiAction::SelectBrush { .. })));
        assert_eq!(s.state.tool_set.tap(&eraser), eraser, "tapping another brush chooses it");
        let edit = s.state.tool_set.edit.clone();
        if platform == Platform::Gtk {
            assert_eq!(edit, Some(UiAction::Invoke { command: CommandId::EditBrush }));
            assert_eq!(s.state.tool_set.tap(&spray), edit.clone().unwrap(), "tapping the selected brush edits it");
            assert_eq!(s.state.tool_panel(Panel::Tools).tap(&spray), spray, "lists without Edit Brush only choose");
            s.dispatch(edit.unwrap()).unwrap();
            assert!(s.state.brush_settings.is_some());
            s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Eraser as u32 }).unwrap();
            assert_eq!(s.state.brush_settings.as_ref().unwrap().preset, DefaultBrushPreset::Eraser as u32);
            s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Hand } }).unwrap();
            assert!(s.state.brush_settings.is_none());
        } else {
            assert_eq!((edit, s.state.tool_set.tap(&spray)), (None, spray));
            assert!(s.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).is_err() || s.state.brush_settings.is_none());
        }
    }
}

#[test]
fn pen_dynamics_amounts_edit_the_brush_mappings_and_reset_with_their_setting() {
    use crate::{BrushSettingsAction, BrushSettingsSection, PenInput};
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let spray = DefaultBrushPreset::Spray as u32;
    let row = |s: &UiSession<Recorder>, id: &str| s.state.brush_settings.as_ref().unwrap().row(id).unwrap().clone();
    let size = row(&s, "size");
    let pressure = size.dynamics.iter().find(|d| d.input == PenInput::Pressure).unwrap();
    assert!((pressure.setting.value - 0.85).abs() < 1e-6 && !pressure.changed);
    assert_eq!(size.dynamics.iter().map(|d| d.input).collect::<Vec<_>>(), PenInput::ALL);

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
        .filter(|id| ["size", "flow", "strength", "smoothing_strength"].contains(id) || ring.contains(id)).collect::<Vec<_>>();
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

#[test]
fn reset_brush_ends_the_tool_panel_and_resets_with_brush_settings_closed() {
    let mut s = session(Platform::Gtk);
    let spray = DefaultBrushPreset::Spray as u32;
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    let reset = |s: &UiSession<Recorder>| {
        let commands = s.state.tool_actions.iter().map(|action| action.command).collect::<Vec<_>>();
        (commands.ends_with(&[CommandId::EditBrush, CommandId::ResetBrush]), s.state.commands.iter().find(|command| command.id == CommandId::ResetBrush).unwrap().enabled)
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
fn a_brush_settings_page_shows_size_and_strength_above_one_section_in_the_designed_order() {
    use crate::BrushSettingsSection as S;
    assert_eq!(S::ALL, [S::Tip, S::Stroke, S::Texture, S::Material, S::Bristles, S::Watercolor, S::Liquify, S::Color, S::Blending, S::Blender, S::Mixing, S::Smoothing, S::Pen]);
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let view = s.state.brush_settings.clone().unwrap();
    let pinned = |view: &crate::BrushSettingsView| view.pinned.iter().map(|row| row.setting.id).collect::<Vec<_>>();
    assert_eq!(pinned(&view), ["size", "flow"]);
    assert!(view.sections.iter().flat_map(|group| &group.rows).all(|row| !["size", "flow"].contains(&row.setting.id)), "pinned rows leave Tip and Stroke");
    assert_eq!((view.section, view.shown.len()), (S::Tip, 1));
    assert!(view.more.is_some(), "Tip hides unused advanced settings behind More");
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::More { section: S::Tip } }).unwrap();
    let expanded = s.state.brush_settings.clone().unwrap();
    assert_eq!(expanded.more.as_deref(), None);
    assert_eq!(expanded.shown[0], *expanded.group(S::Tip).unwrap(), "an opened page holds every row of its section");
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 80. }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert!(view.pinned[0].changed && view.changes == 1 && view.sections.iter().all(|group| !group.changed));
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Search { query: "size".into() } }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!(view.pinned.len(), 2, "search keeps the pinned rows");
    assert!(view.shown.iter().flat_map(|group| &group.rows).all(|row| row.setting.id != "size"));
    let order = |preset| {
        let s = open_brush_settings(preset);
        s.state.brush_settings.unwrap().sections.iter().map(|group| group.section).collect::<Vec<_>>()
    };
    let wash = order(DefaultBrushPreset::WatercolorWash);
    assert!(wash.contains(&S::Watercolor) && wash.iter().position(|section| *section == S::Watercolor) < wash.iter().position(|section| *section == S::Smoothing));
    assert_eq!(pinned(&open_brush_settings(DefaultBrushPreset::LiquifyPush).state.brush_settings.unwrap()), ["size", "strength"]);
    for preset in [DefaultBrushPreset::Spray, DefaultBrushPreset::LoadedOil, DefaultBrushPreset::LiquifyPush, DefaultBrushPreset::Pencil] {
        let sections = order(preset);
        let ranks = sections.iter().map(|section| S::ALL.iter().position(|all| all == section)).collect::<Vec<_>>();
        assert!(ranks.windows(2).all(|pair| pair[0] < pair[1]), "{preset:?}: {sections:?}");
    }
}

#[test]
fn brush_settings_header_and_menu_offer_what_built_in_and_own_brushes_allow() {
    use crate::BrushSettingsAction as A;
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let header = |s: &UiSession<Recorder>| {
        let view = s.state.brush_settings.as_ref().unwrap();
        (view.actions.iter().map(|button| (button.icon, button.label.to_string(), button.action.clone())).collect::<Vec<_>>(),
            view.menu.sections.iter().map(|items| items.iter().map(|item| (item.label.clone(), item.enabled)).collect::<Vec<_>>()).collect::<Vec<_>>())
    };
    let (actions, menu) = header(&s);
    assert_eq!(actions, [("copy", "Duplicate Brush".into(), A::Duplicate)]);
    assert_eq!(menu, [vec![("Save Changes as New Brush".into(), false)], vec![("Reset All Changes".into(), false)]]);
    s.dispatch(UiAction::BrushSettings { action: A::Duplicate }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.5 }).unwrap();
    let (actions, menu) = header(&s);
    assert_eq!(actions, [("copy", "Duplicate Brush".into(), A::Duplicate), ("delete", "Delete Brush".into(), A::Delete)]);
    assert_eq!(menu, [vec![("Save Changes as New Brush".into(), true), ("Update Default".into(), true)], vec![("Rename Brush…".into(), true)], vec![("Reset All Changes".into(), true)]]);
}

#[test]
fn a_page_lists_basic_and_used_rows_and_names_the_rest_on_its_more_line() {
    let s = open_brush_settings(DefaultBrushPreset::Spray);
    let localization = s.state.localization.clone();
    assert_eq!(s.state.brush_settings.as_ref().unwrap().more.as_deref(), Some("More: Size variation, Flip horizontal, Flip vertical, Tilt gradation, Angle from first direction"),
        "the line names hidden rows in page order, switches last");
    let mut tip = s.state.brush_settings.as_ref().unwrap().group(crate::BrushSettingsSection::Tip).unwrap().clone();
    assert!(tip.rows.len() >= 3);
    for choice in &mut tip.choices { choice.basic = true; }
    for row in &mut tip.rows[1..] { row.basic = false; row.in_use = false; }
    tip.rows[2].in_use = true;
    let hidden = tip.rows.iter().enumerate().filter(|(index, _)| *index != 0 && *index != 2).map(|(_, row)| row.setting.label.to_string()).collect::<Vec<_>>();
    let (page, more) = tip.page(false, &localization);
    assert_eq!(page.rows.iter().map(|row| row.setting.id).collect::<Vec<_>>(), [tip.rows[0].setting.id, tip.rows[2].setting.id], "basic and used rows stay");
    assert_eq!(more.as_deref(), Some(format!("More: {}", hidden.join(", ")).as_str()));
    let (open, more) = tip.page(true, &localization);
    assert_eq!((open.rows.len(), more), (tip.rows.len(), None), "an opened page lists every row");
}

#[test]
fn the_tip_order_choice_edits_through_the_hosts_toolbar_path() {
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::SetTipShape { shape: crate::BrushTipShape::Images } }).unwrap();
    let order = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap().order.clone().expect("several images offer an order");
    let ToolOption::Choice { items, .. } = &order.option else { panic!("the order is a choice") };
    s.dispatch(UiAction::ToolbarEdit { context: s.state.toolbar_context(), action: Box::new(items[2].action.clone()) }).unwrap();
    let order = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap().order.clone().unwrap();
    assert!(order.changed, "a dropdown choice reaches the brush");
}

#[test]
fn opening_more_keeps_a_section_open_for_the_session() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S};
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::BrushSettings { action: A::More { section: S::Tip } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: A::More { section: S::Tip } }).unwrap();
    assert_eq!(s.brush_settings.as_ref().unwrap().more, [S::Tip]);
    s.dispatch(UiAction::BrushSettings { action: A::Close }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: A::Open }).unwrap();
    assert!(s.brush_settings.as_ref().unwrap().more.is_empty(), "opened lines are not saved");
}

#[test]
fn opening_more_closes_when_the_selected_brush_changes() {
    use crate::{BrushSettingsAction as A, BrushSettingsSection as S};
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    assert!(s.state.brush_settings.as_ref().unwrap().more.is_some());
    s.dispatch(UiAction::BrushSettings { action: A::More { section: S::Tip } }).unwrap();
    assert_eq!(s.brush_settings.as_ref().unwrap().more, [S::Tip]);
    assert!(s.state.brush_settings.as_ref().unwrap().more.is_none());

    s.dispatch(UiAction::BrushSettings { action: A::Section { section: S::Stroke } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: A::Section { section: S::Tip } }).unwrap();
    assert_eq!(s.brush_settings.as_ref().unwrap().more, [S::Tip]);
    assert!(s.state.brush_settings.as_ref().unwrap().more.is_none());

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    assert!(s.brush_settings.as_ref().unwrap().more.is_empty());
    assert!(s.state.brush_settings.as_ref().unwrap().more.is_some());

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Spray as u32 }).unwrap();
    assert!(s.brush_settings.as_ref().unwrap().more.is_empty());
    assert!(s.state.brush_settings.as_ref().unwrap().more.is_some());

    s.dispatch(UiAction::BrushSettings { action: A::More { section: S::Tip } }).unwrap();
    assert_eq!(s.brush_settings.as_ref().unwrap().more, [S::Tip]);
    s.dispatch(UiAction::BrushSettings { action: A::Duplicate }).unwrap();
    assert!(s.brush_settings.as_ref().unwrap().more.is_empty());
    assert!(s.state.brush_settings.as_ref().unwrap().more.is_some());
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

fn pad_tip_pixels(request: &layer_render::BrushStampRequest) -> f32 {
    let widest = request.dabs.iter().map(|dab| dab.radii[0].max(dab.radii[1])).fold(0., f32::max);
    2. * widest * request.size[0] as f32 / (request.bounds.max.x - request.bounds.min.x)
}

#[test]
fn the_brush_pad_shows_canvas_pixels_at_true_size_up_to_its_cap() {
    use crate::BrushSettingsAction;
    let mut s = pad_session(DefaultBrushPreset::GPen);
    assert!(s.brush_pad_stamp(None).unwrap().is_none() && s.renderer_mut().requests.is_empty(), "the pad waits for its size");
    assert!(s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [0., 146.], scale: 1. } }).is_err());
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [645., 146.], scale: 1. } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadStroke { points: vec![[20., 30., 1.], [300., 90., 1.]] } }).unwrap();
    let view = s.state().brush_settings.as_ref().unwrap();
    assert!(view.pad_drawn && !view.can_undo, "a pad stroke never enters the brush's history");
    let tip = |s: &mut UiSession<StampRecorder>, size: f32| {
        s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: size }).unwrap();
        let request = pad_request(s);
        (pad_tip_pixels(&request), request)
    };
    let (small, request) = tip(&mut s, 20.);
    assert_eq!(request.bounds, layer_core::Rect { min: Point { x: 0., y: 0. }, max: Point { x: 645., y: 146. } }, "the pad shows its own rectangle");
    assert_eq!(request.size, [644, 146]);
    let (double, _) = tip(&mut s, 40.);
    assert!((double / small - 2.).abs() < 0.02, "a bigger brush draws bigger: {small} -> {double}");
    let cap = 0.45 * 146.;
    let (capped, request) = tip(&mut s, 200.);
    assert!(capped <= cap * 1.01 && capped > cap * 0.9, "a brush taller than the cap draws at the cap: {capped}");
    assert!((request.bounds.max.y - 146. * 200. / cap).abs() < 1e-3, "{:?}", request.bounds);
    let (larger, _) = tip(&mut s, 400.);
    assert!((larger - capped).abs() < 0.01 * cap, "{capped} -> {larger}");
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Marker as u32 }).unwrap();
    let chisel = pad_tip_pixels(&pad_request(&mut s));
    assert!(chisel <= cap * 1.01 && chisel > cap * 0.9, "a long tip fits the cap by its longest side: {chisel}");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [700., 146.], scale: 2. } }).unwrap();
    assert_eq!(pad_request(&mut s).size, [layer_render::MAX_BRUSH_STAMP_SIDE, 214], "a sharp pad stops at the renderer's largest image");
}

#[test]
fn a_long_pad_stroke_magnifies_the_pad_instead_of_losing_its_end() {
    use crate::BrushSettingsAction;
    let mut s = pad_session(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: [645., 146.], scale: 1. } }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 12. }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.01 }).unwrap();
    let points: Vec<[f32; 3]> = (0..crate::MAX_PAD_POINTS).map(|i| {
        let t = i as f32 / (crate::MAX_PAD_POINTS - 1) as f32;
        let sweep = (t * 8.).fract();
        [10. + 625. * if ((t * 8.) as u32).is_multiple_of(2) { sweep } else { 1. - sweep }, 10. + 126. * t, 1.]
    }).collect();
    let last = *points.last().unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::PadStroke { points } }).unwrap();
    let request = pad_request(&mut s);
    let scale = 645. / request.bounds.max.x;
    assert!(scale > 1. && request.dabs.len() <= layer_render::MAX_BRUSH_PAD_DABS, "{} dabs at {scale}x", request.dabs.len());
    let end = request.dabs.last().unwrap().center;
    assert!((end.x * scale - last[0]).hypot(end.y * scale - last[1]) < 4., "the stroke keeps its end: {end:?} at {scale}x, drawn {last:?}");
}

#[test]
fn the_liquify_pad_follows_the_stroke() {
    let mut s = pad_session(DefaultBrushPreset::LiquifyPush);
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::PadSize { size: [645., 146.], scale: 1. } }).unwrap();
    let request = pad_request(&mut s);
    let scale = 645. / request.bounds.max.x;
    let xs = request.dabs.iter().map(|dab| dab.center.x * scale).collect::<Vec<_>>();
    let span = xs.iter().copied().fold(f32::MIN, f32::max) - xs.iter().copied().fold(f32::MAX, f32::min);
    assert!(span > 0.8 * 645., "the liquify pad sweeps the sample stroke, not one footprint: {span}");
}

#[test]
fn the_sample_pad_stroke_is_one_s_without_a_loop() {
    let stroke = crate::toolbar_preview::sample_pad_stroke([645., 146.]);
    assert!(stroke.windows(2).all(|pair| pair[1][0] > pair[0][0]), "the sample never turns back");
    assert!(stroke.iter().all(|&[x, y, pressure]| (0.08 * 645. - 0.01..=0.92 * 645. + 0.01).contains(&x)
        && (0.34 * 146. - 0.01..=0.66 * 146. + 0.01).contains(&y) && (0.2 - 1e-6..=1.).contains(&pressure)));
}

#[test]
fn editor_controls_color_section_more_flags_and_tool_panel_items_work_end_to_end() {
    use crate::{BrushSettingsAction, BrushSettingsSection, PenInput};
    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let pb = DefaultBrushPreset::Paintbrush as u32;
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
    assert!(view.group(BrushSettingsSection::Smoothing).unwrap().rows.iter().any(|r| r.setting.id == "fade_steps" && !r.basic && !r.in_use));

    let color_group = view.group(BrushSettingsSection::Color).unwrap();
    assert_eq!(color_group.colors.len(), 1);
    assert_eq!(color_group.colors[0].id, "secondary_color");
    assert!(!color_group.colors[0].changed);
    assert_eq!(color_group.rows.len(), 8);

    assert!(s.state.tool_panel_settings().any(|t| t.id == "smoothing_strength"));
    let size_panel = s.state.tool_panel_settings().find(|t| t.id == "size").unwrap();
    assert_eq!(size_panel.inputs, [PenInput::Pressure]);
    assert_eq!(size_panel.pen_tooltip.as_ref(), "Pressure");
    assert!(size_panel.pen_range.is_some());

    let subtool_changed = |s: &UiSession<Recorder>| s.state.tool_set.subtools.iter().find(|i| i.selected).unwrap().changed;
    assert!(!subtool_changed(&s));

    let teal = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.7, 0.65, 1.0]).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetColor { id: "secondary_color".into(), color: teal } }).unwrap();
    assert!(subtool_changed(&s));
    let cg = s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Color).unwrap();
    assert!(cg.changed && cg.colors[0].changed && cg.colors[0].in_use);
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 1);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetColor { id: "secondary_color".into(), color: teal } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert!(!subtool_changed(&s));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
    assert!(subtool_changed(&s));

    let saved = s.editing_state();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(saved).unwrap();
    restored.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    assert_eq!(
        restored.engine.configured_brush().color_dynamics.secondary_color_rgba_linear,
        s.engine.configured_brush().color_dynamics.secondary_color_rgba_linear
    );

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "secondary_color".into() } }).unwrap();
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

    for platform in [Platform::Web, Platform::Android] {
        let mut host = session(platform);
        host.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
        assert!(host.state.tool_settings.iter().all(|t| !tool_settings::editor_only(t.id)), "{platform:?} must hide editor-only controls");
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
        [PenInput::Tilt, PenInput::Twist, PenInput::Speed, PenInput::Direction, PenInput::Random, PenInput::Fade, PenInput::StrokeRandom]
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
        .copied().expect("additive hue mapping");
    assert_eq!(hue_mapping.combine, layer_core::BrushCombine::Add);
    assert!((hue_mapping.output_scale - 0.5).abs() < 1e-5);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetPenAmount { setting: "stamp_hue_jitter".into(), input: PenInput::Fade, amount: 0.8 } }).unwrap();
    let hue_mapping = s.engine.configured_brush().mappings.iter()
        .find(|m| m.target == layer_core::BrushTarget::Hue && m.sensor == layer_core::BrushSensor::FadeSteps)
        .copied().unwrap();
    assert!((hue_mapping.output_scale - 0.8).abs() < 1e-5);

    let custom_curve = vec![[0.0, 0.0], [0.5, 0.9], [1.0, 1.0]];
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetPenCurve { input: PenInput::Pressure, points: custom_curve.clone() } }).unwrap();
    let pressure_mapping = s.engine.configured_brush().mappings.iter()
        .find(|m| m.sensor == layer_core::BrushSensor::Pressure)
        .copied().unwrap();
    assert!(pressure_mapping.curve.sample(0.5) > 0.8, "compiled curve shapes BrushMapping: {}", pressure_mapping.curve.sample(0.5));
    let pen_pressure = s.state.brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap();
    assert!(pen_pressure.curve_changed && pen_pressure.curve.modified && pen_pressure.curve.points == custom_curve);

    let epoch = pen_pressure.curve.controls.epoch;
    s.dispatch(UiAction::CurveEditor {
        target: CurveEditorTarget::BrushInput { input: PenInput::Pressure },
        action: CurveEditorAction::Contact { epoch, phase: ContactPhase::Down, point: [50.0, 20.0], extent: [100.0, 100.0] },
    }).unwrap();
    s.dispatch(UiAction::CurveEditor {
        target: CurveEditorTarget::BrushInput { input: PenInput::Pressure },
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
        .find(|m| m.sensor == layer_core::BrushSensor::Pressure).copied().unwrap();
    assert!(restored_mapping.curve.sample(0.5) > 0.7);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::RemovePenBinding { setting: "stamp_hue_jitter".into(), input: PenInput::Fade } }).unwrap();
    assert!(s.engine.configured_brush().mappings.iter().all(|m| !(m.target == layer_core::BrushTarget::Hue && m.sensor == layer_core::BrushSensor::FadeSteps)));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "tilt".into() } }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().shown.iter().any(|g| g.section == BrushSettingsSection::Pen));
}

#[test]
fn tip_well_round_image_images_import_undo_reset_and_save_work_end_to_end() {
    use crate::{BrushSettingsAction, BrushSettingsSection, BrushTipOrder, BrushTipShape, HostRequestKind};
    use crate::paper_library::{PaperEntry, PaperRequest};

    let mut s = open_brush_settings(DefaultBrushPreset::Paintbrush);
    let pb = DefaultBrushPreset::Paintbrush as u32;
    let tip = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().expect("stamp brush has tip well");
    assert_eq!(tip.shape, BrushTipShape::Round);
    assert_eq!(tip.tiles.len(), 7);
    assert!(tip.order.is_none());
    assert!(tip.import.is_some());
    assert!(!tip.changed);
    for tile in &tip.tiles {
        let preview = s.tip_preview(&tile.id).expect("built-in preview");
        assert_eq!(preview.len(), (tip.preview_size * tip.preview_size) as usize);
    }

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetTipShape { shape: BrushTipShape::Image } }).unwrap();
    let tip = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap();
    assert_eq!(tip.shape, BrushTipShape::Image);
    assert!(tip.changed);
    assert!(s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Tip).unwrap().changed);
    assert_eq!(s.engine.configured_brush().tip, layer_core::BrushTip::Mask(layer_core::AssetId::from(layer_core::ROUGH_BLOB_TIP_ASSET)));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SelectTipImage { asset: layer_core::SPLATTER_TIP_ASSET.into() } }).unwrap();
    assert_eq!(s.engine.configured_brush().tip, layer_core::BrushTip::Mask(layer_core::AssetId::from(layer_core::SPLATTER_TIP_ASSET)));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetTipShape { shape: BrushTipShape::Images } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ToggleTipImage { asset: layer_core::LEAF_TIP_ASSET.into() } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetTipOrder { order: BrushTipOrder::Reverse } }).unwrap();
    let tip = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap();
    assert_eq!(tip.shape, BrushTipShape::Images);
    assert!(tip.order.as_ref().is_some_and(|o| o.changed));
    let splatter = tip.tiles.iter().find(|t| t.id.as_ref() == layer_core::SPLATTER_TIP_ASSET).unwrap();
    let leaf = tip.tiles.iter().find(|t| t.id.as_ref() == layer_core::LEAF_TIP_ASSET).unwrap();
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

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTip }).unwrap();
    assert!(s.state.requests.iter().any(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::ImportTip })));

    let custom_pixels = vec![200u8; 32 * 32];
    let custom_id = layer_core::tip_masks::tip_identity(32, 32, &custom_pixels);
    let custom_preview = layer_core::tip_masks::tip_preview_pixels(32, 32, &custom_pixels);
    let entry = PaperEntry { id: custom_id.clone(), name: "Stamp Leaf".into(), bytes: 512, preview: custom_preview.into() };
    s.tip_imported(vec![entry.clone()], &custom_id, 32, 32, custom_pixels.clone()).unwrap();
    let custom_asset = layer_core::tip_masks::tip_asset_id(&custom_id);
    let tip = s.state.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap();
    let imported_tile = tip.tiles.iter().find(|t| t.id.as_ref() == custom_asset).expect("imported tile in well");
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
    restored.tip_loaded(&custom_id, 32, 32, custom_pixels).unwrap();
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
    assert_eq!(kind.options.len(), BrushType::ALL.len());

    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 84.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "scatter_along".into(), value: 2.0 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetTipShape { shape: BrushTipShape::Image } }).unwrap();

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

fn style_only_setting(id: &str) -> bool {
    matches!(
        id,
        "opacity"
            | "blend_mode"
            | "overlap"
            | "anti_aliasing"
            | "alpha_threshold"
            | "grain_scale"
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
            | "material_hardness"
            | "bristle_scale"
            | "bristle_load"
            | "paint"
            | "dilution"
            | "average_pickup"
            | "persistence"
            | "pressure_refill"
            | "color_mixing"
            | "spread"
            | "streaks"
            | "sharpness"
            | "texture_kept"
            | "blend_lightness"
            | "grit"
            | "stretch"
            | "swirl"
            | "edge_keeping"
            | "detail_size"
            | "cell_size"
            | "dither_cell_size"
            | "scatter_cell_size"
            | "swirl_size"
            | "wet_edge"
            | "wet_flow"
            | "distance"
            | "water_load"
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
fn every_shown_brush_settings_row_changes_engine_output_across_all_presets() {
    use layer_core::DefaultBrushPreset;
    let english = Localizer::shared(UiLanguage::English);

    let mut failures = Vec::new();
    for preset in DefaultBrushPreset::ALL {
        let s = open_brush_settings(preset);
        let view = s.state.brush_settings.as_ref().unwrap();
        let base_brush = s.engine.configured_brush().clone();
        let stroke_tool = if s.state.brush.tool == Tool::Eraser {
            layer_core::StrokeTool::Eraser
        } else {
            layer_core::StrokeTool::Brush
        };

        let rows: Vec<_> = view
            .pinned
            .iter()
            .chain(view.sections.iter().flat_map(|g| &g.rows))
            .collect();
        for row in rows {
            let id = row.setting.id;
            let mut setup = base_brush.clone();
            setup.color_rgba_linear = [0.75, 0.25, 0.15, 1.0];
            setup.color_dynamics.secondary_color_rgba_linear = [0.1, 0.4, 0.85, 1.0];
            let mut with_rest = false;
            match id {
                "count_jitter" => setup.shape.count = 8,
                "scatter_bias" => {
                    setup.path.jitter_along = 2.0;
                    setup.path.jitter_across = 2.0;
                }
                "timed_emission" => {
                    setup.taper.mode = layer_core::TaperMode::Off;
                    with_rest = true;
                }
                "fade_steps" => {
                    setup = tool_settings::edit(&setup, "size@fade", 0.8, &english).unwrap();
                    setup.path.fade_steps = 10;
                }
                "taper_start" | "taper_end" => {
                    setup.taper.mode = layer_core::TaperMode::Fixed;
                }
                "taper_pointiness" => {
                    setup.taper.mode = layer_core::TaperMode::Fixed;
                    setup.taper.fixed_widths = [8.0, 8.0];
                }
                _ => {}
            }
            let current = tool_settings::value(&setup, id).unwrap_or(row.setting.value);
            let target = match id {
                "fade_steps" => 80.0,
                "timed_emission" => if current > 0.0 { 0.0 } else { 60.0 },
                "distortion" if preset == DefaultBrushPreset::LiquifyCrystals => 0.95,
                "count" => if current <= 1.0 { 4.0 } else { 1.0 },
                _ => pick_distinct_numeric(current, &row.setting.numeric),
            };
            let edited = tool_settings::edit(&setup, id, target, &english)
                .unwrap_or_else(|e| panic!("{preset:?} {id} edit to {target} failed: {e}"));

            let style_row = style_only_setting(id)
                || (id == "grain_depth" && setup.contact.is_some())
                || (id == "distortion" && setup.deform.mode == layer_core::LiquifyMode::Crystals);
            if style_row {
                let style_before = layer_render::DabStyle::for_brush(&setup, stroke_tool);
                let style_after = layer_render::DabStyle::for_brush(&edited, stroke_tool);
                if style_before == style_after {
                    failures.push(format!("{preset:?} row {id} ({current} -> {target}) did not change DabStyle"));
                }
            } else {
                let dabs_before = generate_dabs_for_brush(&setup, with_rest);
                let dabs_after = generate_dabs_for_brush(&edited, with_rest);
                if dabs_before == dabs_after {
                    failures.push(format!("{preset:?} row {id} ({current} -> {target}) did not change generated dabs"));
                }
            }
        }

        let choices: Vec<_> = view.sections.iter().flat_map(|g| &g.choices).collect();
        for choice in choices {
            let id = choice.id().unwrap();
            let mut setup = base_brush.clone();
            match id {
                "scatter_radial" => {
                    setup.path.jitter_along = 2.0;
                    setup.path.jitter_across = 2.0;
                }
                "initial_direction" => {
                    setup.shape.follow_direction = 1.0;
                }
                tool_settings::TAPER => {
                    setup.taper.fixed_widths = [8.0, 8.0];
                    setup.taper.proportional_shares = [0.25, 0.25];
                }
                _ => {}
            }
            let current = tool_settings::value(&setup, id).unwrap();
            let target = match &choice.option {
                ToolOption::Checklist { .. } => if current == 0.0 { 1.0 } else { 0.0 },
                ToolOption::Choice { items, .. } => {
                    items
                        .iter()
                        .find_map(|item| match &item.action {
                            UiAction::SetToolSetting { value, .. } if (*value - current).abs() > 0.5 => Some(*value),
                            UiAction::Invoke { command } => tool_settings::taper(*command)
                                .map(|m| f32::from(m as u8))
                                .or_else(|| tool_settings::color_mixing(*command).map(|m| f32::from(m as u8)))
                                .filter(|v| (*v - current).abs() > 0.5),
                            _ => None,
                        })
                        .expect("choice has alternative option")
                }
                _ => unreachable!(),
            };
            let mut edited = tool_settings::edit(&setup, id, target, &english)
                .unwrap_or_else(|e| panic!("{preset:?} choice {id} edit to {target} failed: {e}"));
            if id == tool_settings::TAPER {
                setup.taper = setup.taper.for_input(false);
                edited.taper = edited.taper.for_input(false);
            }

            if style_only_setting(id) {
                let style_before = layer_render::DabStyle::for_brush(&setup, stroke_tool);
                let style_after = layer_render::DabStyle::for_brush(&edited, stroke_tool);
                if style_before == style_after {
                    failures.push(format!("{preset:?} choice {id} ({current} -> {target}) did not change DabStyle"));
                }
            } else {
                let dabs_before = generate_dabs_for_brush(&setup, false);
                let dabs_after = generate_dabs_for_brush(&edited, false);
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
            multi.tip = layer_core::BrushTip::Masks {
                assets: std::sync::Arc::from([
                    layer_core::AssetId::from(layer_core::ROUGH_BLOB_TIP_ASSET),
                    layer_core::AssetId::from(layer_core::LEAF_TIP_ASSET),
                ]),
                order: layer_core::BrushTipOrder::Repeat,
            };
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
fn liquify_and_wet_paint_hide_stamp_controls_and_type_switch_drops_them() {
    use crate::{BrushSettingsAction, BrushSettingsSection, BrushType};

    let liquify = open_brush_settings(DefaultBrushPreset::LiquifyPush);
    let view = liquify.state.brush_settings.as_ref().unwrap();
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
        assert!(!view.shows(hidden), "Liquify Push must hide {hidden}");
    }
    assert!(view.tip_well.is_none());
    assert!(view.group(BrushSettingsSection::Color).is_none());

    let wet = open_brush_settings(DefaultBrushPreset::WetRound);
    let wet_view = wet.state.brush_settings.as_ref().unwrap();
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
        assert!(!wet_view.shows(hidden), "Wet paint must hide {hidden}");
    }
    assert!(wet_view.tip_well.is_none());

    let eraser = open_brush_settings(DefaultBrushPreset::Eraser);
    assert!(eraser.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Color).is_none());

    let bristle = open_brush_settings(DefaultBrushPreset::BristlePaintbrush);
    let bristle_view = bristle.state.brush_settings.as_ref().unwrap();
    for hidden in ["hardness", "spacing", "roundness", "angle_follow", "size_jitter", "rotation_jitter", "count"] {
        assert!(!bristle_view.shows(hidden), "Bristle must hide {hidden}");
    }

    let mut spray = open_brush_settings(DefaultBrushPreset::Spray);
    spray.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetType { brush_type: BrushType::WetPaint } }).unwrap();
    let rebased = spray.engine.configured_brush();
    assert_eq!(rebased.shape.count, 1);
    assert_eq!(rebased.path.jitter_along, 0.0);
    assert_eq!(rebased.path.jitter_across, 0.0);
    assert_eq!(rebased.path.spacing_jitter, 0.0);
    assert_eq!(rebased.shape.count_jitter, 0.0);
    assert_eq!(rebased.shape.rotation_jitter, 0.0);
    let spray_view = spray.state.brush_settings.as_ref().unwrap();
    assert!(!spray_view.shows("count") && !spray_view.shows("scatter_along") && !spray_view.shows("scatter_across"));
    let notice = spray.state.notice.as_ref().expect("Spray to Wet paint raises dropped-settings notice");
    for label in ["Count", "Scatter along", "Scatter across", "Spacing variation", "Count variation", "Rotation variation"] {
        assert!(notice.text.contains(label), "notice should name {label}: {}", notice.text);
    }

    for preset in [DefaultBrushPreset::LiquifyPush, DefaultBrushPreset::WetRound] {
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
