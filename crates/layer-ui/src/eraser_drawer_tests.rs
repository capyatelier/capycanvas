fn first_ineligible_brush(s: &UiSession<Recorder>, group: ToolGroup) -> u32 {
    tools::brush_ids()
        .find(|&id| tools::group(id) == group && !s.tools.can_erase(id))
        .expect("group has an ineligible brush")
}

fn first_other_drawing_brush(s: &UiSession<Recorder>, exclude: u32) -> u32 {
    tools::brush_ids()
        .find(|&id| {
            id != exclude
                && s.tools.can_erase(id)
                && !s.tools.is_native_eraser(id)
                && crate::BrushSetFamily::of_tool(tools::tool(id)) == Some(crate::BrushSetFamily::Drawing)
        })
        .expect("another drawing brush exists")
}

fn open_anchored_erasers_drawer(s: &mut UiSession<Recorder>) {
    s.state.customization.drawer = Some(ContentDrawer {
        picker: Some(crate::DrawerPicker::Brush { family: crate::BrushSetFamily::Eraser }),
        layer_properties: None,
        tool_set: None,
        sets_column: false,
        anchor: DrawerAnchor::Header { id: 1 },
        columns: vec![vec![Panel::Tools]],
        dismissal: DrawerDismissal::OutsideContact,
        tabs: None,
        compact: false,
        quick_menu: None,
        opener: None,
    });
    s.sync_brush_drawer();
}

fn adopt_preset(s: &mut UiSession<Recorder>, preset: WorkspacePreset) {
    s.adopt_workspace(
        PreparedWorkspace::new(
            WorkspaceCapture::from_template(&preset.layout(Platform::Gtk)).unwrap(),
        ).unwrap(),
    ).unwrap();
}

#[test]
fn eraser_drawer_charcoal_draws_erases_with_its_own_size_and_flow_and_draws_again_unchanged() {
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let mut s = session(Platform::Gtk);
    adopt_preset(&mut s, WorkspacePreset::Painter);
    s.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 48.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.85 }).unwrap();
    assert_eq!(s.state().brush.preset, charcoal);
    assert_eq!(s.state().brush.tool, Tool::Pencil);
    assert!((s.state().brush.diameter - 48.0).abs() < 1e-3);
    assert!((s.engine.configured_brush().flow - 0.85).abs() < 1e-3);

    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    assert_eq!(s.state().brush.preset, charcoal);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    let default_charcoal = layer_core::default_brush(DefaultBrushPreset::Charcoal);
    assert!((s.state().brush.diameter - default_charcoal.diameter).abs() < 1e-3);
    assert!((s.engine.configured_brush().flow - default_charcoal.flow).abs() < 1e-3);

    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 120.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.4 }).unwrap();
    assert!((s.state().brush.diameter - 120.0).abs() < 1e-3);
    assert!((s.engine.configured_brush().flow - 0.4).abs() < 1e-3);
    assert!(!s.tools.has_changes(charcoal));

    s.dispatch(UiAction::SetToolSetting { id: "grain_depth".into(), value: 0.42 }).unwrap();
    assert!(s.tools.has_changes(charcoal));

    s.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
    assert_eq!(s.state().brush.preset, charcoal);
    assert_eq!(s.state().brush.tool, Tool::Pencil);
    assert!((s.state().brush.diameter - 48.0).abs() < 1e-3);
    assert!((s.engine.configured_brush().flow - 0.85).abs() < 1e-3);
    assert!((s.engine.configured_brush().grain.as_ref().unwrap().depth - 0.42).abs() < 1e-3);

    invoke(&mut s, CommandId::Eraser);
    assert_eq!(s.state().brush.preset, charcoal);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert!((s.state().brush.diameter - 120.0).abs() < 1e-3);
    assert!((s.engine.configured_brush().flow - 0.4).abs() < 1e-3);
    assert!((s.engine.configured_brush().grain.as_ref().unwrap().depth - 0.42).abs() < 1e-3);
}

#[test]
fn eraser_drawer_save_and_restore_preserves_same_brush_draw_and_erase_and_legacy_fallback() {
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let eraser = DefaultBrushPreset::Eraser as u32;
    let loc = Localizer::shared(UiLanguage::English);
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 44.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.72 }).unwrap();

    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 132.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.35 }).unwrap();

    let saved_erasing = s.editing_state();
    assert_eq!(saved_erasing.preset, eraser);
    assert_eq!(saved_erasing.eraser_active, Some(charcoal));
    assert_eq!(saved_erasing.tools.eraser, Some(charcoal));
    assert!(!saved_erasing.tools.tools.get(&Tool::Eraser).is_some_and(|&id| id == charcoal));

    let json = serde_json::to_string(&saved_erasing).unwrap();
    let parsed = EditingState::restore(&json, &loc);
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(parsed).unwrap();
    assert_eq!(restored.state().brush.preset, charcoal);
    assert_eq!(restored.state().brush.tool, Tool::Eraser);
    assert!((restored.state().brush.diameter - 132.0).abs() < 1e-3);
    assert!((restored.engine.configured_brush().flow - 0.35).abs() < 1e-3);

    restored.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
    assert_eq!(restored.state().brush.tool, Tool::Pencil);
    assert!((restored.state().brush.diameter - 44.0).abs() < 1e-3);
    assert!((restored.engine.configured_brush().flow - 0.72).abs() < 1e-3);

    let saved_drawing = restored.editing_state();
    assert_eq!(saved_drawing.preset, charcoal);
    assert_eq!(saved_drawing.eraser_active, None);
    let json_draw = serde_json::to_string(&saved_drawing).unwrap();
    assert!(!json_draw.contains("eraser_active"));
    let mut restored_draw = session(Platform::Gtk);
    adopt_preset(&mut restored_draw, WorkspacePreset::Painter);
    restored_draw.restore_editing(EditingState::restore(&json_draw, &loc)).unwrap();
    assert_eq!(restored_draw.state().brush.preset, charcoal);
    assert_eq!(restored_draw.state().brush.tool, Tool::Pencil);
    assert!((restored_draw.state().brush.diameter - 44.0).abs() < 1e-3);
    invoke(&mut restored_draw, CommandId::Eraser);
    assert_eq!(restored_draw.state().brush.preset, charcoal);
    assert_eq!(restored_draw.state().brush.tool, Tool::Eraser);
    assert!((restored_draw.state().brush.diameter - 132.0).abs() < 1e-3);

    restored_draw.press_hold("hold.hand".into(), UiAction::Invoke { command: CommandId::Hand });
    restored_draw.settle_holds().unwrap();
    let while_held = restored_draw.editing_state();
    assert_eq!(while_held.canvas_tool, LayerCanvasTool::Paint);
    assert_eq!(while_held.preset, eraser);
    assert_eq!(while_held.eraser_active, Some(charcoal));
    assert_eq!(while_held.tools.eraser, Some(charcoal));
}

#[test]
fn eraser_drawer_restore_keeps_exact_active_eraser_separate_from_remembered_and_handles_wrong_type() {
    let eraser = DefaultBrushPreset::Eraser as u32;
    let block = DefaultBrushPreset::BlockEraser as u32;
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let loc = Localizer::shared(UiLanguage::English);

    let mut s = session(Platform::Gtk);
    adopt_preset(&mut s, WorkspacePreset::Illustrator);
    s.dispatch(UiAction::SelectBrush { id: block }).unwrap();
    adopt_preset(&mut s, WorkspacePreset::Painter);
    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    assert_eq!(s.tools.eraser, Some(charcoal));

    adopt_preset(&mut s, WorkspacePreset::Illustrator);
    assert_eq!(s.state().brush.preset, block);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert_eq!(s.tools.eraser, Some(charcoal));

    let saved = s.editing_state();
    assert_eq!(saved.preset, eraser);
    assert_eq!(saved.eraser_active, Some(block));
    assert_eq!(saved.tools.eraser, Some(charcoal));

    let mut restored = session(Platform::Gtk);
    restored.restore_editing(EditingState::restore(&serde_json::to_string(&saved).unwrap(), &loc)).unwrap();
    assert_eq!(restored.state().brush.preset, block);
    assert_eq!(restored.state().brush.tool, Tool::Eraser);
    assert_eq!(restored.tools.eraser, Some(charcoal));

    let mut bad_type = serde_json::to_value(&saved).unwrap();
    bad_type["preset"] = serde_json::json!(eraser);
    bad_type["eraser_active"] = serde_json::json!("not-a-number");
    let parsed_bad = EditingState::restore(&bad_type.to_string(), &loc);
    assert_eq!(parsed_bad.eraser_active, None);
    let mut restored_bad = session(Platform::Gtk);
    restored_bad.restore_editing(parsed_bad).unwrap();
    assert_eq!(restored_bad.state().brush.preset, eraser);
    assert_eq!(restored_bad.state().brush.tool, Tool::Eraser);
    assert_eq!(restored_bad.tools.eraser, Some(charcoal));
}

#[test]
fn eraser_drawer_stale_or_ineligible_saved_eraser_falls_back_to_native_eraser() {
    let eraser = DefaultBrushPreset::Eraser as u32;
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let loc = Localizer::shared(UiLanguage::English);
    let mut s = session(Platform::Gtk);
    let watercolor = first_ineligible_brush(&s, ToolGroup::Watercolor);

    let mut base = EditingState::new_localized(&loc);
    base.preset = eraser;
    base.eraser_active = Some(watercolor);
    base.tools.eraser = Some(charcoal);
    let mut value = serde_json::to_value(&base).unwrap();
    value["tools"]["eraser"] = serde_json::json!(watercolor);
    value["tools"]["eraser_recent"] = serde_json::json!([watercolor, 999_999, charcoal, charcoal]);
    value["tools"]["eraser_values"] = serde_json::json!({
        charcoal.to_string(): { "size": 90.0, "spacing": 0.5, "flow": -4.0 },
        eraser.to_string(): { "size": 50.0 },
        watercolor.to_string(): { "size": 60.0 },
        "999999": { "size": 60.0 }
    });
    let restored_state = EditingState::restore(&value.to_string(), &loc);
    assert_eq!(restored_state.tools.eraser, None);
    assert_eq!(restored_state.tools.eraser_recent, vec![charcoal]);
    assert_eq!(restored_state.tools.eraser_values.keys().copied().collect::<Vec<_>>(), vec![charcoal]);
    assert_eq!(restored_state.tools.eraser_values[&charcoal].keys().cloned().collect::<Vec<_>>(), vec!["size"]);

    s.restore_editing(restored_state).unwrap();
    assert_eq!(s.state().brush.preset, eraser);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
}

#[test]
fn eraser_drawer_delete_and_undo_restores_remembered_eraser() {
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let mut s = session(Platform::Gtk);
    let copy = s.try_mutate_session(|m| m.tools.duplicate(charcoal, m.localization)).unwrap();
    s.dispatch(UiAction::SelectEraserBrush { id: copy }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 110.0 }).unwrap();
    assert_eq!(s.tools.eraser, Some(copy));
    assert!(s.tools.eraser_values.contains_key(&copy));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Delete }).unwrap();
    assert!(!s.tools.exists(copy));
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert!(!s.tools.eraser_values.contains_key(&copy));
    assert_ne!(s.tools.eraser, Some(copy));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert!(s.tools.exists(copy));
    assert_eq!(s.tools.eraser, Some(copy));
    assert_eq!(s.state().brush.preset, copy);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert!((s.state().brush.diameter - 110.0).abs() < 1e-3);
}

#[test]
fn eraser_drawer_delete_and_undo_restores_erasing_size_and_flow_and_survives_reload() {
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let loc = Localizer::shared(UiLanguage::English);
    let mut s = session(Platform::Gtk);
    adopt_preset(&mut s, WorkspacePreset::Painter);
    s.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let copy = s.state().brush.preset;
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 52.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.85 }).unwrap();

    s.dispatch(UiAction::SelectEraserBrush { id: copy }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 72.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.35 }).unwrap();

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Delete }).unwrap();
    assert!(!s.tools.exists(copy));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    assert_eq!(s.state().brush.preset, copy);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert!((s.state().brush.diameter - 72.0).abs() < 1e-3);
    assert!((s.engine.configured_brush().flow - 0.35).abs() < 1e-3);

    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut reloaded = session(Platform::Gtk);
    reloaded.restore_editing(EditingState::restore(&saved, &loc)).unwrap();
    adopt_preset(&mut reloaded, WorkspacePreset::Painter);
    assert_eq!(reloaded.state().brush.preset, copy);
    assert_eq!(reloaded.state().brush.tool, Tool::Eraser);
    assert!((reloaded.state().brush.diameter - 72.0).abs() < 1e-3);
    assert!((reloaded.engine.configured_brush().flow - 0.35).abs() < 1e-3);

    reloaded.dispatch(UiAction::SelectBrush { id: copy }).unwrap();
    assert_eq!(reloaded.state().brush.tool, Tool::Pencil);
    assert!((reloaded.state().brush.diameter - 52.0).abs() < 1e-3);
    assert!((reloaded.engine.configured_brush().flow - 0.85).abs() < 1e-3);
}

#[test]
fn eraser_drawer_ineligible_brush_cannot_become_active_eraser_from_menu_or_engine_change() {
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let mut s = session(Platform::Gtk);
    let watercolor = first_ineligible_brush(&s, ToolGroup::Watercolor);
    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    assert!(s.select_brush_preserving_recent(watercolor, true).is_err());

    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenLibrary }).unwrap();
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::Menu { id: watercolor, action: crate::brush_settings::BrushMenuAction::Edit },
    }).unwrap();
    assert_eq!(s.state().brush.preset, watercolor);
    assert_ne!(s.state().brush.tool, Tool::Eraser);

    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenEraserBrush { id: charcoal } }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetType { brush_type: crate::BrushType::Watercolor } }).unwrap();
    assert_eq!(s.tools.brush_types.get(&charcoal), Some(&crate::BrushType::Watercolor));
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert!(s.tools.can_erase(s.state().brush.preset));
    assert_ne!(s.state().brush.preset, charcoal);
    assert_eq!(s.brush_settings.as_ref().unwrap().page, crate::brush_library::LibraryPage::Library);
}

#[test]
fn eraser_drawer_borrowed_eraser_keeps_eraser_icon_and_leaves_drawing_button_and_memory_untouched() {
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let mut s = session(Platform::Gtk);
    let other_drawing = first_other_drawing_brush(&s, charcoal);
    let other_tool = tools::tool(other_drawing);
    s.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap()).unwrap()).unwrap();
    s.dispatch(UiAction::SelectBrush { id: other_drawing }).unwrap();
    let header_before = s.header_view();
    let brush_before = header_before.items.iter().find(|i| i.resolved_control == Some(ToolbarControl::Command { command: CommandId::DrawingBrush })).unwrap().clone();
    let eraser_before = header_before.items.iter().find(|i| i.resolved_control == Some(ToolbarControl::Command { command: CommandId::Eraser })).unwrap().clone();
    assert!(brush_before.selected && !eraser_before.selected);
    assert_eq!(eraser_before.icon, "eraser");

    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    let header_after = s.header_view();
    let brush_after = header_after.items.iter().find(|i| i.resolved_control == Some(ToolbarControl::Command { command: CommandId::DrawingBrush })).unwrap();
    let eraser_after = header_after.items.iter().find(|i| i.resolved_control == Some(ToolbarControl::Command { command: CommandId::Eraser })).unwrap();
    assert!(!brush_after.selected && eraser_after.selected);
    assert_eq!(brush_after.icon, brush_before.icon);
    assert_eq!(brush_after.label, brush_before.label);
    assert_eq!(eraser_after.icon, "eraser");
    assert_eq!(eraser_after.label, eraser_before.label);
    assert_eq!(s.tools.drawing(), other_drawing);
    assert!(!s.command(CommandId::DrawingBrush).selected);
    assert!(!s.command(CommandId::Pencil).selected);
    assert!(s.command(CommandId::Eraser).selected);
    assert_eq!(s.selected_stroke_tool(), layer_core::StrokeTool::Eraser);

    invoke(&mut s, CommandId::DrawingBrush);
    assert_eq!(s.state().brush.preset, other_drawing);
    assert_eq!(s.state().brush.tool, other_tool);
}

#[test]
fn eraser_drawer_rejects_wet_and_watercolor_brushes_and_preserves_holds_and_transparency() {
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let mut s = session(Platform::Gtk);
    for group in [ToolGroup::Watercolor, ToolGroup::Blend, ToolGroup::Liquify, ToolGroup::Retouch] {
        let ineligible = first_ineligible_brush(&s, group);
        assert!(s.dispatch(UiAction::SelectEraserBrush { id: ineligible }).is_err());
    }
    for id in tools::brush_ids().filter(|&id| tools::group(id) == ToolGroup::Blend) {
        assert!(!s.tools.can_erase(id), "{id}");
    }

    s.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 40.0 }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::ToggleTransparent }).unwrap();
    assert_eq!(s.state().brush.tool, Tool::Pencil);
    assert_eq!(s.selected_stroke_tool(), layer_core::StrokeTool::Eraser);
    s.dispatch(UiAction::SetBrushSize { value: 52.0 }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::ToggleTransparent }).unwrap();
    assert_eq!(s.tools.eraser, None);
    assert!((s.state().brush.diameter - 52.0).abs() < 1e-3);

    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 96.0 }).unwrap();
    assert_eq!(s.state().colors.slot, ColorSlot::Foreground);

    s.press_hold("hold.hand".into(), UiAction::Invoke { command: CommandId::Hand });
    s.settle_holds().unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Hand);
    s.release_hold("hold.hand");
    s.settle_holds().unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
    assert_eq!(s.state().brush.preset, charcoal);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert!((s.state().brush.diameter - 96.0).abs() < 1e-3);

    s.engine.backend_mut().dabs = 0;
    s.engine.backend_mut().last_style = None;
    let down = PenEvent {
        device_id: 1, sequence: 1, timestamp_ns: 1_000_000, view_revision: 0,
        surface_position: layer_core::Point { x: 200.0, y: 200.0 },
        pressure: 0.7, tilt_radians: [0.0, 0.0], twist_radians: 0.0, distance: 0.0,
        phase: layer_engine::PenPhase::Down, tool: layer_engine::ToolKind::Pen,
        flags: layer_engine::SampleFlags::PRIMARY,
    };
    let up = PenEvent { sequence: 2, timestamp_ns: 2_000_000, phase: layer_engine::PenPhase::Up, ..down };
    s.pen(down);
    s.pen(up);
    s.frame(3_000_000, 3_000_000).unwrap();
    assert!(s.engine.backend().dabs > 0);
    assert_eq!(s.engine.backend().last_style.as_ref().unwrap().mode, layer_render::DabMode::Erase);
}

#[test]
fn eraser_drawer_library_projection_and_mixed_set_reordering_preserve_hidden_members() {
    use crate::brush_library::{BrushLibraryAction, ResolvedLibrary, SetKey};

    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let eraser = DefaultBrushPreset::Eraser as u32;
    let mut s = session(Platform::Gtk);
    let watercolor = first_ineligible_brush(&s, ToolGroup::Watercolor);

    s.dispatch(UiAction::SelectEraserBrush { id: eraser }).unwrap();
    open_anchored_erasers_drawer(&mut s);

    let lib = s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap();
    assert_eq!(lib.family, Some(crate::BrushSetFamily::Eraser));
    assert_eq!(lib.eyebrow.as_ref(), "Erasers");
    assert_eq!(lib.sets[0].key, SetKey::Builtin(ToolGroup::Eraser));
    assert_eq!(lib.sets.iter().find(|r| r.key == SetKey::Builtin(ToolGroup::Watercolor)).unwrap().count, 1);
    assert!(!lib.sets.iter().any(|r| r.key == SetKey::Builtin(ToolGroup::Blend)));
    assert!(!lib.sets.iter().any(|r| r.key == SetKey::Builtin(ToolGroup::Liquify)));
    assert!(lib.sets.len() >= 3);
    let second_set = lib.sets[1].key;
    let third_set = lib.sets[2].key;

    s.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::StepSet { set: SetKey::Builtin(ToolGroup::Eraser), delta: 2 },
    }).unwrap();
    assert_eq!(
        s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().sets[0].key,
        SetKey::Builtin(ToolGroup::Eraser),
    );

    s.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::MoveSets { sets: vec![third_set], library: crate::LibraryKey::Main, before: Some(second_set) },
    }).unwrap();
    let sets_after = &s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().sets;
    assert_eq!(sets_after[0].key, SetKey::Builtin(ToolGroup::Eraser));
    assert_eq!(sets_after[1].key, third_set);
    assert_eq!(sets_after[2].key, second_set);
    let resolved_all = ResolvedLibrary::of(&s.tools);
    let pos_third = resolved_all.all_sets().iter().position(|&k| k == third_set).unwrap();
    let pos_second = resolved_all.all_sets().iter().position(|&k| k == second_set).unwrap();
    assert!(pos_third < pos_second);

    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Eraser } }).unwrap();
    let empty_eraser_set = s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_set().unwrap();
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::CancelRename }).unwrap();
    let lib_with_empty = s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap();
    assert!(lib_with_empty.sets.iter().any(|r| r.key == empty_eraser_set && r.count == 0));

    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectSet { set: SetKey::Builtin(ToolGroup::Eraser) } }).unwrap();
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewBrushFromCurrent }).unwrap();
    let created_id = s.state().brush.preset;
    assert_eq!(ResolvedLibrary::of(&s.tools).set_of(created_id), ResolvedLibrary::of(&s.tools).set_of(charcoal));
    assert_ne!(ResolvedLibrary::of(&s.tools).set_of(created_id), Some(SetKey::Builtin(ToolGroup::Eraser)));
    assert_eq!(s.state().brush.tool, Tool::Eraser);

    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::BackToLibrary }).unwrap();
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Brush } }).unwrap();
    let mixed_set = s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().renaming_set().unwrap();
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::CancelRename }).unwrap();
    let dry_a = s.try_mutate_session(|m| m.tools.copy_brushes(&[charcoal], mixed_set, None, m.localization)).unwrap()[0];
    let wet_1 = s.try_mutate_session(|m| m.tools.copy_brushes(&[watercolor], mixed_set, None, m.localization)).unwrap()[0];
    let dry_b = s.try_mutate_session(|m| m.tools.copy_brushes(&[charcoal], mixed_set, None, m.localization)).unwrap()[0];
    let wet_2 = s.try_mutate_session(|m| m.tools.copy_brushes(&[watercolor], mixed_set, None, m.localization)).unwrap()[0];
    let dry_c = s.try_mutate_session(|m| m.tools.copy_brushes(&[charcoal], mixed_set, None, m.localization)).unwrap()[0];
    s.refresh_tools();

    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectSet { set: mixed_set } }).unwrap();
    let visible_ids = |s: &UiSession<Recorder>| -> Vec<u32> {
        s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes.iter().map(|r| r.id).collect()
    };
    assert_eq!(visible_ids(&s), vec![dry_a, dry_b, dry_c]);
    assert_eq!(
        s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().sets.iter().find(|r| r.key == mixed_set).unwrap().count,
        3,
    );

    let mut orders = vec![[dry_a, wet_1, dry_b, wet_2, dry_c]];
    s.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::ReorderBrush { id: dry_c, set: mixed_set, to_index: 0 },
    }).unwrap();
    assert_eq!(visible_ids(&s), vec![dry_c, dry_a, dry_b]);
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(mixed_set), &[dry_c, wet_1, dry_a, wet_2, dry_b]);

    s.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::StepBrushes { ids: vec![dry_c], set: mixed_set, delta: 1 },
    }).unwrap();
    assert_eq!(visible_ids(&s), vec![dry_a, dry_c, dry_b]);
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(mixed_set), &[dry_a, wet_1, dry_c, wet_2, dry_b]);

    for (ids, over, order) in [([dry_c, dry_b], 0, [dry_c, wet_1, dry_b, wet_2, dry_a]), ([dry_c, dry_b], 2, [dry_a, wet_1, dry_c, wet_2, dry_b])] {
        let library = s.state().brush_settings.as_ref().unwrap().library.clone().unwrap();
        let action = library.drop_brushes(ids.into(), Some(mixed_set), Some((over, over > 0)), false).flatten().unwrap();
        s.dispatch(UiAction::BrushLibrary { action }).unwrap();
        assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(mixed_set), &order, "several brushes leave the hidden ones in place too");
        orders.push(order);
    }
    orders.splice(1..1, [[dry_c, wet_1, dry_a, wet_2, dry_b], [dry_a, wet_1, dry_c, wet_2, dry_b]]);
    let mut step = |redo: bool, order: &[u32]| {
        s.dispatch(UiAction::BrushSettings { action: if redo { crate::BrushSettingsAction::Redo } else { crate::BrushSettingsAction::Undo } }).unwrap();
        assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(mixed_set), order, "redo: {redo}");
    };
    for order in orders.iter().rev().skip(1) { step(false, order); }
    for order in &orders[1..] { step(true, order); }

    let moved_dry = s.try_mutate_session(|m| m.tools.duplicate(charcoal, m.localization)).unwrap();
    s.try_mutate_session(|m| m.tools.rename(moved_dry, "Charcoal Moved", m.localization)).unwrap();
    s.refresh_tools();
    s.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::MoveBrushes { ids: Arc::from([moved_dry]), destination: mixed_set, index: Some(1) },
    }).unwrap();
    assert_eq!(visible_ids(&s), vec![dry_a, moved_dry, dry_c, dry_b]);
    let full_after_move = ResolvedLibrary::of(&s.tools).brushes_of(mixed_set).to_vec();
    let pos_w1 = full_after_move.iter().position(|&id| id == wet_1).unwrap();
    let pos_w2 = full_after_move.iter().position(|&id| id == wet_2).unwrap();
    assert!(pos_w1 < pos_w2);
}

#[test]
fn eraser_drawer_search_recents_pins_and_upgrade_fallback() {
    use crate::brush_library::BrushLibraryAction;

    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let eraser = DefaultBrushPreset::Eraser as u32;
    let mut s = session(Platform::Gtk);
    let watercolor = first_ineligible_brush(&s, ToolGroup::Watercolor);

    let named_wet = s.try_mutate_session(|m| m.tools.duplicate(watercolor, m.localization)).unwrap();
    s.try_mutate_session(|m| m.tools.rename(named_wet, "UniqueWetSentinel", m.localization)).unwrap();
    s.mutate_session(|m| {
        m.tools.recent = vec![named_wet, charcoal, eraser];
        m.tools.eraser_recent.clear();
        m.tools.pins = vec![named_wet, charcoal];
    }).unwrap();
    s.refresh_tools();

    open_anchored_erasers_drawer(&mut s);
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectRecent }).unwrap();
    let recent_rows: Vec<u32> = s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes.iter().map(|r| r.id).collect();
    assert_eq!(recent_rows, vec![charcoal, eraser]);
    assert!(s.tools.eraser_recent.is_empty());

    s.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::SetSearch { query: "UniqueWetSentinel".into() },
    }).unwrap();
    assert!(s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes.is_empty());

    s.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::SetSearch { query: "Charcoal".into() },
    }).unwrap();
    let search_ids: Vec<u32> = s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes.iter().map(|r| r.id).collect();
    assert!(search_ids.contains(&charcoal));
    assert!(search_ids.iter().all(|&id| s.tools.can_erase(id)));

    let paint_recent_before = s.tools.recent.clone();
    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    assert_eq!(s.tools.eraser_recent, vec![charcoal]);
    assert_eq!(s.tools.recent, paint_recent_before);
}

#[test]
fn eraser_drawer_vector_layer_exposes_and_switches_all_three_vector_eraser_modes() {
    let mut s = session(Platform::Gtk);
    adopt_preset(&mut s, WorkspacePreset::Painter);
    invoke(&mut s, CommandId::NewVectorLayer);
    invoke(&mut s, CommandId::Eraser);
    open_anchored_erasers_drawer(&mut s);

    let expected = [
        (CommandId::EraseTouchedPart, VectorEraser::TouchedPart),
        (CommandId::EraseWholePaths, VectorEraser::WholePaths),
        (CommandId::EraseToIntersection, VectorEraser::ToIntersection),
    ];
    for (cmd, mode) in expected {
        let bar = s.state().settings_bar.as_ref().expect("vector eraser settings bar");
        assert_eq!(bar.key.as_deref(), Some("vector_eraser"));
        let ToolOption::Choice { items, .. } = &bar.items[0].option else { panic!("expected vector-eraser-mode choice") };
        assert_eq!(items.len(), 3);
        let action = items.iter().find(|m| m.action == UiAction::Invoke { command: cmd }).unwrap().action.clone();
        let wrapped = s.test_wrap_control(ControlSurface::SettingsBar, action).unwrap();
        s.dispatch(wrapped).unwrap();
        assert_eq!(s.state().settings.vector_eraser, mode);
        let bar_after = s.state().settings_bar.as_ref().unwrap();
        let ToolOption::Choice { items: after, .. } = &bar_after.items[0].option else { panic!() };
        assert!(after.iter().find(|m| m.action == UiAction::Invoke { command: cmd }).unwrap().selected);
    }
}

#[test]
fn eraser_drawer_block_and_soft_presets_and_native_pick_update_remembered_eraser() {
    use crate::brush_library::{ResolvedLibrary, SetKey};

    let eraser = DefaultBrushPreset::Eraser as u32;
    let block = DefaultBrushPreset::BlockEraser as u32;
    let soft = DefaultBrushPreset::SoftEraser as u32;
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let textured = [DefaultBrushPreset::KneadedEraser, DefaultBrushPreset::Chamois, DefaultBrushPreset::Scrape,
        DefaultBrushPreset::TornPaper, DefaultBrushPreset::PaperTowel].map(|preset| preset as u32);
    assert_eq!((block, soft, textured), (141, 202, [142, 143, 144, 145, 146]));

    let mut s = session(Platform::Gtk);
    adopt_preset(&mut s, WorkspacePreset::Painter);
    let resolved = ResolvedLibrary::of(&s.tools);
    assert_eq!(resolved.brushes_of(SetKey::Builtin(ToolGroup::Eraser)), [&[eraser, block, soft][..], &textured].concat());
    for id in [eraser, block, soft].into_iter().chain(textured) {
        layer_core::default_brush(tools::preset(id).unwrap()).validate().unwrap();
        s.dispatch(UiAction::SelectEraserBrush { id }).unwrap();
        assert_eq!((s.state().brush.preset, s.state().brush.tool, s.tools.eraser), (id, Tool::Eraser, Some(id)));
    }

    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    assert_eq!(s.tools.eraser, Some(charcoal));

    s.dispatch(UiAction::SelectBrush { id: block }).unwrap();
    assert_eq!(s.state().brush.preset, block);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert_eq!(s.tools.eraser, Some(block));

    s.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
    assert_eq!(s.state().brush.tool, Tool::Pencil);
    invoke(&mut s, CommandId::Eraser);
    assert_eq!(s.state().brush.preset, block);
    assert_eq!(s.state().brush.tool, Tool::Eraser);

    s.dispatch(UiAction::SelectBrush { id: soft }).unwrap();
    assert_eq!(s.tools.eraser, Some(soft));
    s.dispatch(UiAction::SelectBrush { id: eraser }).unwrap();
    assert_eq!(s.tools.eraser, Some(eraser));
}

#[test]
fn eraser_button_erases_when_an_own_set_also_holds_an_eraser() {
    let (eraser, charcoal) = (DefaultBrushPreset::Eraser as u32, DefaultBrushPreset::Charcoal as u32);
    let mut s = session(Platform::Gtk);
    adopt_preset(&mut s, WorkspacePreset::Painter);
    let copy = s.try_mutate_session(|m| m.tools.duplicate(eraser, m.localization)).unwrap();
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Eraser } }).unwrap();
    let own = ResolvedLibrary::of(&s.tools).sets_of(Tool::Eraser).iter().copied().find(|set| set.is_own()).unwrap();
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::MoveBrushes { ids: [copy].into(), destination: own, index: None } }).unwrap();

    let id = s.header_view().items.iter().find(|item| item.resolved_control == Some(ToolbarControl::Command { command: CommandId::Eraser })).unwrap().id;
    for last in [eraser, copy] {
        s.dispatch(UiAction::SelectBrush { id: last }).unwrap();
        s.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
        s.dispatch(UiAction::ActivateHeaderItem { id }).unwrap();
        assert_eq!((s.state().brush.tool, s.state().brush.preset), (Tool::Eraser, last));
    }
}

#[test]
fn eraser_drawer_chamois_blends_while_erasing_and_its_copies_erase_until_their_type_changes() {
    let chamois = DefaultBrushPreset::Chamois as u32;
    let loc = Localizer::shared(UiLanguage::English);
    let mut s = session(Platform::Gtk);
    let copy = s.try_mutate_session(|m| m.tools.duplicate(chamois, m.localization)).unwrap();
    for id in [copy, chamois] {
        s.dispatch(UiAction::SelectEraserBrush { id }).unwrap();
        assert_eq!((s.state().brush.preset, s.state().brush.tool), (id, Tool::Eraser));
        assert!(!s.state().is_borrowed_eraser());
    }

    let at = |sequence, phase| PenEvent {
        device_id: 1, sequence, timestamp_ns: sequence * 1_000_000, view_revision: 0,
        surface_position: layer_core::Point { x: 200.0 + 30.0 * sequence as f32, y: 200.0 },
        pressure: 0.7, tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0,
        phase, tool: layer_engine::ToolKind::Pen, flags: layer_engine::SampleFlags::PRIMARY,
    };
    for event in [at(1, PenPhase::Down), at(2, PenPhase::Move), at(3, PenPhase::Up)] { s.pen(event); }
    s.frame(4_000_000, 4_000_000).unwrap();
    let style = s.engine.backend().last_style.clone().unwrap();
    assert_eq!((style.execution, style.mode), (layer_core::BrushExecution::Smudge, layer_render::DabMode::Erase));
    assert!(style.blender.lift > 0.0);

    let mut restarted = session(Platform::Gtk);
    restarted.restore_editing(EditingState::restore(&serde_json::to_string(&s.editing_state()).unwrap(), &loc)).unwrap();
    assert_eq!((restarted.state().brush.preset, restarted.state().brush.tool), (chamois, Tool::Eraser));
    assert!(restarted.tools.can_erase(copy));

    let hover = at(5, PenPhase::Hover);
    layer(&mut s, LayerAction::AlphaLock { id: 1, value: true });
    assert_eq!(s.engine.stroke_refusal(&hover), Some(layer_engine::StrokeRefusal::AlphaLocked));
    layer(&mut s, LayerAction::AlphaLock { id: 1, value: false });
    layer(&mut s, LayerAction::AddMask { id: 1, replace: false });
    assert_eq!(s.engine.stroke_refusal(&hover), Some(layer_engine::StrokeRefusal::DryMask));

    s.try_mutate_session(|m| m.tools.set_brush_type(copy, crate::BrushType::WetPaint)).unwrap();
    assert!(!s.tools.can_erase(copy));
    s.try_mutate_session(|m| m.tools.set_brush_type(copy, crate::BrushType::Blender)).unwrap();
    assert!(s.tools.can_erase(copy));
}

#[test]
fn eraser_drawer_layout_choice_separates_sketch_from_paint_and_photo_and_resolves_on_switch() {
    let eraser = DefaultBrushPreset::Eraser as u32;
    let block = DefaultBrushPreset::BlockEraser as u32;
    let charcoal = DefaultBrushPreset::Charcoal as u32;

    let mut s = session(Platform::Gtk);
    adopt_preset(&mut s, WorkspacePreset::Painter);
    assert!(s.state().workspace.layout.fixed_settings());

    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    let eraser_header_id = s.state().workspace.layout.header.entries().find_map(|entry| {
        matches!(entry.item, HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Eraser } }).then_some(entry.id)
    }).expect("Sketch header has Eraser");
    s.dispatch(UiAction::MeasureHeader {
        height: 60.,
        items: vec![HeaderItemBounds {
            id: eraser_header_id,
            bounds: Bounds { x: 850., y: 6., width: 48., height: 48. },
        }], menu: None,
    }).unwrap();

    s.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
    assert_eq!(s.state().brush.tool, Tool::Pencil);
    s.dispatch(UiAction::ActivateHeaderItem { id: eraser_header_id }).unwrap();
    assert_eq!(s.state().brush.preset, charcoal);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert!(s.state().customization.drawer.is_none());

    s.dispatch(UiAction::ActivateHeaderItem { id: eraser_header_id }).unwrap();
    let drawer = s.state().customization.drawer.as_ref().expect("second tap opens Erasers drawer");
    assert_eq!(drawer.brush_family(), Some(crate::BrushSetFamily::Eraser));
    let lib = s.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap();
    assert_eq!(lib.eyebrow.as_ref(), "Erasers");

    adopt_preset(&mut s, WorkspacePreset::Illustrator);
    assert!(!s.state().workspace.layout.fixed_settings());
    assert_eq!(s.state().brush.preset, eraser);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert_eq!(s.tools.eraser, Some(charcoal));

    s.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
    assert_eq!(s.state().brush.tool, Tool::Pencil);
    invoke(&mut s, CommandId::Eraser);
    assert_eq!(s.state().brush.preset, eraser);
    assert_eq!(s.state().brush.tool, Tool::Eraser);

    s.dispatch(UiAction::SelectBrush { id: block }).unwrap();
    adopt_preset(&mut s, WorkspacePreset::Painter);
    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();

    adopt_preset(&mut s, WorkspacePreset::Photographer);
    assert!(!s.state().workspace.layout.fixed_settings());
    assert_eq!(s.state().brush.preset, block);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert_eq!(s.tools.eraser, Some(charcoal));

    let photo_eraser_tile = s.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles().iter().find(|t| {
        t.control == ToolbarControl::Command { command: CommandId::Eraser }
    }).unwrap().id;
    s.dispatch(UiAction::ActivateTile { panel: Panel::Toolbar, tile: photo_eraser_tile }).unwrap();
    let photo_drawer = s.state().customization.drawer.as_ref().expect("Photo Eraser opens panel drawer");
    assert_eq!(photo_drawer.brush_family(), None);
    assert_eq!(photo_drawer.columns, vec![vec![Panel::Tools], vec![Panel::ToolSettings]]);
}

#[test]
fn eraser_drawer_sketch_paint_photo_sketch_restores_remembered_eraser_keeps_paint_pick_and_restart_exact() {
    let eraser = DefaultBrushPreset::Eraser as u32;
    let block = DefaultBrushPreset::BlockEraser as u32;
    let soft = DefaultBrushPreset::SoftEraser as u32;
    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let loc = Localizer::shared(UiLanguage::English);

    let mut s = session(Platform::Gtk);
    adopt_preset(&mut s, WorkspacePreset::Painter);
    s.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 42.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.85 }).unwrap();

    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 96.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.42 }).unwrap();

    adopt_preset(&mut s, WorkspacePreset::Illustrator);
    assert_eq!(s.state().brush.preset, eraser);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 180.0 }).unwrap();
    assert!((s.state().brush.diameter - 180.0).abs() < 1e-3);
    assert_eq!(s.tools.eraser, Some(charcoal));

    adopt_preset(&mut s, WorkspacePreset::Photographer);
    assert_eq!(s.state().brush.preset, eraser);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert!((s.state().brush.diameter - 180.0).abs() < 1e-3);
    assert_eq!(s.tools.eraser, Some(charcoal));

    adopt_preset(&mut s, WorkspacePreset::Painter);
    assert_eq!(s.state().brush.preset, charcoal);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert!((s.state().brush.diameter - 96.0).abs() < 1e-3);
    assert!((s.engine.configured_brush().flow - 0.42).abs() < 1e-3);

    s.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
    assert_eq!(s.state().brush.tool, Tool::Pencil);
    assert!((s.state().brush.diameter - 42.0).abs() < 1e-3);
    assert!((s.engine.configured_brush().flow - 0.85).abs() < 1e-3);

    invoke(&mut s, CommandId::Eraser);
    assert_eq!(s.state().brush.preset, charcoal);
    adopt_preset(&mut s, WorkspacePreset::Illustrator);
    assert_eq!(s.state().brush.preset, eraser);
    s.dispatch(UiAction::SelectBrush { id: soft }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 75.0 }).unwrap();
    assert_eq!(s.tools.eraser, Some(soft));

    adopt_preset(&mut s, WorkspacePreset::Photographer);
    assert_eq!(s.state().brush.preset, soft);
    adopt_preset(&mut s, WorkspacePreset::Painter);
    assert_eq!(s.state().brush.preset, soft);
    assert_eq!(s.state().brush.tool, Tool::Eraser);
    assert!((s.state().brush.diameter - 75.0).abs() < 1e-3);

    s.dispatch(UiAction::SelectBrush { id: block }).unwrap();
    adopt_preset(&mut s, WorkspacePreset::Painter);
    s.dispatch(UiAction::SelectEraserBrush { id: charcoal }).unwrap();
    adopt_preset(&mut s, WorkspacePreset::Illustrator);
    assert_eq!(s.state().brush.preset, block);
    assert_eq!(s.tools.eraser, Some(charcoal));
    let saved = s.editing_state();

    let mut restarted = session(Platform::Gtk);
    restarted.restore_editing(EditingState::restore(&serde_json::to_string(&saved).unwrap(), &loc)).unwrap();
    adopt_preset(&mut restarted, WorkspacePreset::Painter);
    assert_eq!(restarted.state().brush.preset, block);
    assert_eq!(restarted.state().brush.tool, Tool::Eraser);
    assert_eq!(restarted.tools.eraser, Some(charcoal));
}

#[test]
fn eraser_edits_saved_for_the_stamp_engine_still_load() {
    for preset in [DefaultBrushPreset::Eraser, DefaultBrushPreset::HardEraser] {
        eraser_edits_saved_on_stamps_still_load(preset as u32);
    }
}

fn eraser_edits_saved_on_stamps_still_load(eraser: u32) {
    use crate::brush_pack::{BrushExportTarget, ImportPackFilePlan};
    let own = tools::OWN_BRUSH_FIRST;
    let loc = Localizer::shared(UiLanguage::English);
    let tip = crate::SavedBrushTip::image(layer_core::SPLATTER_TIP_ASSET.into());
    let second = crate::SavedBrushTip::image(layer_core::LEAF_TIP_ASSET.into());
    let settings = serde_json::json!({"size": 40.0, "spacing": 0.2, "rotation_jitter": 0.5, "size_jitter": 0.3, "scatter_across": 0.4});
    let mut saved = serde_json::to_value(session(Platform::Gtk).editing_state()).unwrap();
    saved["tools"]["overrides"] = serde_json::json!({eraser.to_string(): settings});
    saved["tools"]["tips"] = serde_json::json!({eraser.to_string(): tip});
    saved["tools"]["brushes"] = serde_json::json!({own.to_string(): {"base": eraser, "name": "Big eraser", "settings": settings, "tip": tip, "second_tip": second}});
    let restore = |json: &str| {
        let mut s = session(Platform::Gtk);
        s.restore_editing(EditingState::restore(json, &loc)).unwrap();
        s
    };
    let stamped = |s: &mut UiSession<Recorder>, id: u32| {
        s.dispatch(UiAction::SelectBrush { id }).unwrap();
        assert_eq!(s.selected_stroke_tool(), layer_core::StrokeTool::Eraser, "{id}");
        let brush = s.engine.configured_brush().clone();
        assert!(brush.is_stamp() && brush.contact.is_none(), "{id}");
        assert_eq!(brush.tip, tip.to_brush_tip(), "{id}");
        assert!(brush.second_brush.is_none() && brush.second_color.is_none(), "{id}");
        assert_eq!(crate::tool_settings::value(&brush, "scatter_across"), Some(0.4), "{id}");
        assert_eq!(brush.diameter, 40.0, "{id}");
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        assert!(s.state.brush_settings.as_ref().unwrap().row("scatter_across").is_some(), "{id}");
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    };
    let mut s = restore(&saved.to_string());
    stamped(&mut s, eraser);
    stamped(&mut s, own);
    let written = serde_json::to_value(s.editing_state()).unwrap();
    for key in ["overrides", "tips", "brushes"] {
        let keys = |v: &serde_json::Value| v[key].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(keys(&written["tools"]), keys(&saved["tools"]), "{key}");
    }
    assert_eq!(written["tools"]["tips"], saved["tools"]["tips"]);
    assert_eq!(written["tools"]["brushes"][own.to_string()]["tip"], saved["tools"]["brushes"][own.to_string()]["tip"]);
    assert_eq!(written["tools"]["brushes"][own.to_string()]["second_tip"], saved["tools"]["brushes"][own.to_string()]["second_tip"]);

    let mut reopened = restore(&written.to_string());
    stamped(&mut reopened, eraser);
    stamped(&mut reopened, own);

    let packed = |s: &UiSession<Recorder>| {
        let pack = read_again(&s.tools.capture_brush_pack(&BrushExportTarget::Brush { id: own }, &loc).unwrap());
        let brush = pack.brushes[0].painted().unwrap();
        assert!(brush.is_stamp() && brush.tip == tip.to_brush_tip() && brush.second_brush.is_none() && brush.second_color.is_none());
        pack
    };
    let ink_over_stamp = |s: &UiSession<Recorder>| {
        let view = s.state.brush_settings.as_ref().unwrap();
        let kind = view.brush_type.as_ref().unwrap();
        assert_eq!((kind.current, kind.default), (crate::BrushType::Ink, crate::BrushType::Stamp));
        assert!(kind.changed && !kind.menu.is_empty() && view.has_changes);
    };
    for back in [BrushSettingsAction::ResetSetting { id: "brush_type".into() }, BrushSettingsAction::SetType { brush_type: crate::BrushType::Stamp }] {
        let mut typed = restore(&written.to_string());
        typed.dispatch(UiAction::SelectBrush { id: own }).unwrap();
        typed.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        typed.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetType { brush_type: crate::BrushType::Ink } }).unwrap();
        ink_over_stamp(&typed);
        let typed_json = serde_json::to_value(typed.editing_state()).unwrap().to_string();
        let mut typed = restore(&typed_json);
        typed.dispatch(UiAction::SelectBrush { id: own }).unwrap();
        typed.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        ink_over_stamp(&typed);
        typed.dispatch(UiAction::BrushSettings { action: back.clone() }).unwrap();
        assert!(!typed.tools.brush_types.contains_key(&own), "{back:?}");
        typed.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
        stamped(&mut typed, own);
        packed(&typed);
    }

    let pack = packed(&reopened);
    let before: std::collections::BTreeSet<u32> = reopened.tools.brushes.keys().copied().collect();
    reopened.dispatch(UiAction::BrushLibrary { action: crate::BrushLibraryAction::OpenLibrary }).unwrap();
    reopened.dispatch(UiAction::BrushLibrary { action: crate::BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan { source_name: "erasers.capybrushes".into(), pack, notes: Vec::new() }],
        skipped: Vec::new(),
    } }).unwrap();
    let imported = *reopened.tools.brushes.keys().find(|id| !before.contains(id)).expect("imported copy");
    reopened.dispatch(UiAction::BrushLibrary { action: crate::BrushLibraryAction::BackToLibrary }).unwrap();
    stamped(&mut reopened, imported);

    reopened.dispatch(UiAction::SelectBrush { id: eraser }).unwrap();
    reopened.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    reopened.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetAll }).unwrap();
    assert!(!reopened.tools.tips.contains_key(&eraser));
    reopened.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 60.0 }).unwrap();
    reopened.dispatch(UiAction::SetToolSetting { id: "opacity".into(), value: 0.5 }).unwrap();
    let untouched = session(Platform::Gtk).tools.brush(eraser).unwrap();
    for brush in [untouched, reopened.engine.configured_brush().clone()] {
        assert!(!brush.is_stamp(), "untouched or size and strength edits keep the swept eraser");
        assert_eq!(brush.rendering.accumulation, layer_core::BrushAccumulation::Uniform);
    }
    assert_eq!(reopened.selected_stroke_tool(), layer_core::StrokeTool::Eraser);
}
