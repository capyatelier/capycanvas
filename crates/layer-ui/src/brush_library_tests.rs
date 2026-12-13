fn brush_library(s: &mut UiSession<Recorder>, action: crate::BrushLibraryAction) -> Result<UiChange, String> {
    s.dispatch(UiAction::BrushLibrary { action })
}

fn open_brush_library(preset: DefaultBrushPreset) -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
    brush_library(&mut s, crate::BrushLibraryAction::OpenLibrary).unwrap();
    s
}

fn library_view(s: &UiSession<Recorder>) -> crate::BrushLibraryView {
    s.state
        .brush_settings
        .as_ref()
        .and_then(|v| v.library.as_deref().cloned())
        .expect("Brush Library view should be open")
}

#[test]
fn set_key_serde_and_resolved_library_enforces_invariants_without_mutating() {
    use crate::{BrushKind, ResolvedLibrary, SetKey};
    for key in [
        SetKey::Builtin(ToolGroup::Pen),
        SetKey::Builtin(ToolGroup::WetPaint),
        SetKey::Builtin(ToolGroup::Effects),
        SetKey::Own(1),
        SetKey::Own(42),
    ] {
        let json = serde_json::to_string(&key).unwrap();
        let parsed: SetKey = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, key);
    }
    for bad in [r#""builtin:missing""#, r#""own:0""#, r#""own:abc""#, r#""other:1""#] {
        assert!(serde_json::from_str::<SetKey>(bad).is_err(), "{bad}");
    }

    let english = Localizer::shared(UiLanguage::English);
    let mut mem = ToolMemory::default();
    let gpen = DefaultBrushPreset::GPen as u32;
    let eraser = DefaultBrushPreset::Eraser as u32;
    let own = mem.duplicate(gpen, &english).unwrap();
    mem.brushes.get_mut(&own).unwrap().uid = None;

    let set_a = mem.new_set(Tool::Brush, &english).unwrap();
    let set_b = mem.new_set(Tool::Pen, &english).unwrap();
    mem.members.insert(set_a, vec![gpen, eraser, 99_999_999, own]);
    mem.members.insert(set_b, vec![gpen, own]);
    mem.layouts.insert(Tool::Eraser, vec![set_a, SetKey::Builtin(ToolGroup::Eraser), SetKey::Own(999)]);
    let before = mem.clone();

    let resolved = ResolvedLibrary::of(&mem);
    assert_eq!(mem, before);
    assert_eq!(mem.own_brush_uid(own), None);

    assert_eq!(resolved.set_of(gpen), Some(set_b));
    assert_eq!(resolved.set_of(own), Some(set_b));
    assert_eq!(resolved.set_of(eraser), Some(SetKey::Builtin(ToolGroup::Eraser)));
    assert!(!resolved.brushes_of(set_a).contains(&eraser));
    assert!(!resolved.brushes_of(set_a).contains(&99_999_999));
    assert!(!resolved.sets_of(Tool::Eraser).contains(&set_a));
    assert!(!resolved.sets_of(Tool::Eraser).contains(&SetKey::Own(999)));

    for tool in Tool::ALL {
        let kind = BrushKind::of_tool(tool);
        match tool {
            Tool::Pen | Tool::Pencil | Tool::Brush | Tool::Airbrush => assert_eq!(kind, BrushKind::Draw),
            Tool::Eraser => assert_eq!(kind, BrushKind::Erase),
            Tool::Blend => assert_eq!(kind, BrushKind::Blend),
            Tool::Liquify => assert_eq!(kind, BrushKind::Liquify),
            Tool::Clone | Tool::Heal | Tool::SpotHeal => assert_eq!(kind, BrushKind::Retouch),
        }
    }
    for id in tools::group_presets(ToolGroup::Effects) {
        assert_eq!(BrushKind::of_preset(id), Some(BrushKind::Blend));
    }
}

#[test]
fn moving_brushes_across_tools_keeps_identity_settings_and_updates_entry_points() {
    use crate::{BrushLibraryAction, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::Paintbrush);
    let paintbrush = DefaultBrushPreset::Paintbrush as u32;
    let eraser = DefaultBrushPreset::Eraser as u32;
    let edited_spacing = spacing(&s) * 2.0;
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: edited_spacing }).unwrap();

    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [paintbrush].into(),
        destination: SetKey::Builtin(ToolGroup::Pen),
        index: None,
    }).unwrap();
    assert_eq!(s.state.brush.preset, paintbrush);
    assert_eq!(s.state.brush.base, paintbrush);
    assert_eq!(s.state.brush.tool, Tool::Pen);
    assert!((spacing(&s) - edited_spacing).abs() < 1e-4);
    assert!(s.state.tool_set.subtools.iter().any(|item| item.action == UiAction::SelectBrush { id: paintbrush } && item.selected));

    assert!(brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [paintbrush].into(),
        destination: SetKey::Builtin(ToolGroup::Eraser),
        index: None,
    }).is_err());
    assert!(brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [eraser].into(),
        destination: SetKey::Builtin(ToolGroup::Pen),
        index: None,
    }).is_err());

    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(EditingState::restore(&saved, &Localizer::shared(UiLanguage::English))).unwrap();
    assert_eq!(restored.state.brush.preset, paintbrush);
    assert_eq!(restored.state.brush.tool, Tool::Pen);
    assert!((spacing(&restored) - edited_spacing).abs() < 1e-4);

    let clone = DefaultBrushPreset::CloneStamp as u32;
    let heal = DefaultBrushPreset::HealingBrush as u32;
    let spot = DefaultBrushPreset::SpotHealingBrush as u32;
    brush_library(&mut s, BrushLibraryAction::BrowseTool { tool: Tool::Clone }).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Clone }).unwrap();
    let retouch_own = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [clone, heal, spot].into(),
        destination: retouch_own,
        index: None,
    }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: heal }).unwrap();
    assert_eq!(s.state.brush.tool, Tool::Heal);
    assert_eq!(s.engine.configured_brush().execution, layer_core::BrushExecution::Heal);
    s.dispatch(UiAction::SelectBrush { id: spot }).unwrap();
    assert_eq!(s.state.brush.tool, Tool::SpotHeal);
    assert_eq!(s.engine.configured_brush().execution, layer_core::BrushExecution::SpotHeal);
}

#[test]
fn restore_builtin_layout_keeps_own_items_and_settings_with_one_undo() {
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::Paintbrush);
    let paintbrush = DefaultBrushPreset::Paintbrush as u32;
    let custom_spacing = spacing(&s) * 2.5;
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: custom_spacing }).unwrap();

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Brush }).unwrap();
    let own_set = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own_brush = s.state.brush.preset;
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [paintbrush, own_brush].into(),
        destination: own_set,
        index: None,
    }).unwrap();
    brush_library(&mut s, BrushLibraryAction::HideSet {
        set: SetKey::Builtin(ToolGroup::Paint),
    }).unwrap();
    let custom_snapshot = s.tools.clone();

    brush_library(&mut s, BrushLibraryAction::RestoreBuiltinLayout).unwrap();
    let resolved = ResolvedLibrary::of(&s.tools);
    assert!(!resolved.is_set_hidden(SetKey::Builtin(ToolGroup::Paint)));
    assert_eq!(resolved.set_of(paintbrush), Some(SetKey::Builtin(ToolGroup::Paint)));
    assert_eq!(resolved.set_of(own_brush), Some(own_set));
    assert!(resolved.tool_of_set(own_set).is_some());
    assert!((s.tools.overrides[&paintbrush]["spacing"] - custom_spacing).abs() < 1e-4);

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.tools, custom_snapshot);
}

#[test]
fn delete_set_both_modes_and_batch_ops_undo_in_exact_order() {
    use crate::{BrushLibraryAction, BrushSettingsAction, DeleteSetMode, ResolvedLibrary, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let gpen = DefaultBrushPreset::GPen as u32;
    let monoline = DefaultBrushPreset::Monoline as u32;

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let set_one = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own_a = s.state.brush.preset;
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [gpen, own_a].into(),
        destination: set_one,
        index: None,
    }).unwrap();
    let before_delete = s.tools.clone();

    brush_library(&mut s, BrushLibraryAction::DeleteSet {
        set: set_one,
        mode: DeleteSetMode::DeleteOwnReturnBuiltins,
        expected_generation: None,
    }).unwrap();
    assert!(!s.tools.brushes.contains_key(&own_a));
    assert_eq!(ResolvedLibrary::of(&s.tools).set_of(gpen), Some(SetKey::Builtin(ToolGroup::Pen)));
    assert!(ResolvedLibrary::of(&s.tools).tool_of_set(set_one).is_none());

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(s.tools.next_deletion > before_delete.next_deletion);
    assert!(s.tools.deleted.is_empty());
    assert!(s.tools.deletion_epochs.is_empty());
    assert_eq!(s.tools.brushes, before_delete.brushes);
    assert_eq!(s.tools.sets, before_delete.sets);
    assert_eq!(s.tools.members, before_delete.members);
    assert_eq!(ResolvedLibrary::of(&s.tools).sets_of(Tool::Pen), ResolvedLibrary::of(&before_delete).sets_of(Tool::Pen));
    let after_first_undo = s.tools.clone();

    brush_library(&mut s, BrushLibraryAction::DeleteSet {
        set: set_one,
        mode: DeleteSetMode::MoveTo { destination: SetKey::Builtin(ToolGroup::Paint) },
        expected_generation: None,
    }).unwrap();
    assert!(s.tools.brushes.contains_key(&own_a));
    assert_eq!(ResolvedLibrary::of(&s.tools).set_of(gpen), Some(SetKey::Builtin(ToolGroup::Paint)));
    assert_eq!(ResolvedLibrary::of(&s.tools).set_of(own_a), Some(SetKey::Builtin(ToolGroup::Paint)));

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.tools, after_first_undo);

    let before_copy = s.tools.clone();
    brush_library(&mut s, BrushLibraryAction::CopyBrushes {
        ids: [gpen, monoline].into(),
        destination: set_one,
        index: None,
    }).unwrap();
    assert_eq!(s.tools.brushes.len(), before_copy.brushes.len() + 2);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.tools.brushes, before_copy.brushes);
    assert_eq!(ResolvedLibrary::of(&s.tools), ResolvedLibrary::of(&before_copy));

    let before_step = ResolvedLibrary::of(&s.tools).brushes_of(set_one).to_vec();
    brush_library(&mut s, BrushLibraryAction::StepBrushes { ids: vec![own_a], set: set_one, delta: -1 }).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(set_one), &[own_a, gpen]);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(set_one), before_step.as_slice());
}

#[test]
fn recent_pins_hidden_and_command_search_follow_library_rules() {
    use crate::{BrushLibraryAction, BrushSettingsAction, BrushSwipePolicy, CommandSearchAction, MAX_RECENT_BRUSHES};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let gpen = DefaultBrushPreset::GPen as u32;
    let monoline = DefaultBrushPreset::Monoline as u32;

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let own_set = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    brush_library(&mut s, BrushLibraryAction::RenameSet { set: own_set, name: "Studio Inks".into() }).unwrap();
    let recent_before_org = s.tools.recent.clone();
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: own_set }).unwrap();
    assert_eq!(s.tools.recent, recent_before_org);

    for id in tools::brush_ids().take(MAX_RECENT_BRUSHES + 3) {
        s.dispatch(UiAction::SelectBrush { id }).unwrap();
    }
    assert_eq!(s.tools.recent.len(), MAX_RECENT_BRUSHES);

    s.dispatch(UiAction::SelectBrush { id: monoline }).unwrap();
    brush_library(&mut s, BrushLibraryAction::PinBrush { id: monoline }).unwrap();
    assert!(s.tools.pins.contains(&monoline));

    s.dispatch(UiAction::SelectBrush { id: gpen }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: own, name: "Secret Nib".into() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();

    s.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "Secret Nib".into() } }).unwrap();
    assert!(s.state.command_search.as_ref().unwrap().results.iter().any(|r| r.label == "Secret Nib"));
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "Studio Inks".into() } }).unwrap();
    assert!(s.state.command_search.as_ref().unwrap().results.iter().any(|r| r.label.contains("Studio Inks")));
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Close }).unwrap();

    brush_library(&mut s, BrushLibraryAction::HideBrushes { ids: vec![own, monoline] }).unwrap();
    assert_eq!(s.state.brush.preset, own);
    assert!(library_view(&s).active_brush_hidden);
    brush_library(&mut s, BrushLibraryAction::SelectRecent).unwrap();
    let recent_view = library_view(&s);
    assert!(recent_view.brushes.iter().all(|row| row.id != own && row.id != monoline));

    s.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "Secret Nib".into() } }).unwrap();
    assert!(s.state.command_search.as_ref().unwrap().results.iter().all(|r| r.label != "Secret Nib"));
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Close }).unwrap();

    brush_library(&mut s, BrushLibraryAction::HideSet { set: own_set }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "Studio Inks".into() } }).unwrap();
    assert!(s.state.command_search.as_ref().unwrap().results.iter().all(|r| !r.label.contains("Studio Inks")));
    assert!(s.state.tool_panels.brush_sets.groups.iter().all(|g| g.action != UiAction::SelectLibrarySet { set: own_set }));

    let policy = BrushSwipePolicy::new(3, true, 300.0);
    assert!(policy.can_reveal());
    assert_eq!(policy.release(0.0, policy.reveal_width(), true), policy.reveal_width());
    assert_eq!(policy.release(0.0, 4.0, true), 0.0);
    assert_eq!(BrushSwipePolicy::new(0, false, 300.0).reveal_width(), 0.0);
}

#[test]
fn ctrl_z_under_selection_tool_undoes_brush_library_and_painting_returns_focus_to_document() {
    use crate::BrushLibraryAction;
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
    let key = |s: &mut UiSession<Recorder>, k: &str, cmd: bool, shift: bool| {
        let modifiers = Modifiers { command: cmd, shift, ..Default::default() };
        let reply = s.input(UiInput::Key { latin: None, key: k.into(), pressed: true, repeat: false, modifiers, editing: false, divider: None }).unwrap();
        s.input(UiInput::Key { latin: None, key: k.into(), pressed: false, repeat: false, modifiers, editing: false, divider: None }).unwrap();
        reply.handled
    };

    s.dispatch(UiAction::Invoke { command: CommandId::RectangleSelect }).unwrap();
    assert!(s.layer_interaction.tool.selection_tool().is_some());
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    assert_eq!(s.tools.sets.len(), 1);
    assert!(library_view(&s).undo_tooltip.contains("Undo"));

    assert!(key(&mut s, "z", true, false));
    assert!(s.tools.sets.is_empty());
    assert!(s.layer_interaction.tool.selection_tool().is_some());

    assert!(key(&mut s, "z", true, true));
    assert_eq!(s.tools.sets.len(), 1);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
    let rev_before_stroke = s.engine.document().revision;
    s.input(UiInput::Pointer { id: 1, kind: PointerKind::Mouse, phase: ContactPhase::Down, button: PointerButton::Primary, position: [200.0, 200.0], time_ns: 1 }).unwrap();
    s.input(UiInput::Pointer { id: 1, kind: PointerKind::Mouse, phase: ContactPhase::Up, button: PointerButton::Primary, position: [200.0, 200.0], time_ns: 2 }).unwrap();
    let rev_after_stroke = s.engine.document().revision;
    assert!(rev_after_stroke >= rev_before_stroke);

    assert!(key(&mut s, "z", true, false));
    assert_eq!(s.tools.sets.len(), 1);
    assert_ne!(s.engine.document().revision, rev_after_stroke);
}

#[test]
fn own_brushes_and_set_tiles_work_in_toolbars_slots_and_bubbles_with_workspace_only_history() {
    use crate::{BrushLibraryAction, BrushSettingsAction, BubbleGrab, NoticeActionId, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::Spray);
    let spray = DefaultBrushPreset::Spray as u32;
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: own, name: "Mist Pro".into() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();

    s.dispatch(UiAction::SelectBrush { id: own }).unwrap();
    s.remember_tool_slots();
    assert_eq!(s.state.tool_slots.choices.get(&ToolSlotId::Paint), Some(&ToolVariant::BrushPreset { id: own }));
    s.dispatch(UiAction::Invoke { command: CommandId::Lasso }).unwrap();
    let (choice, _, tooltip, resolved) = s.state.resolve_slot(ToolSlotId::Paint);
    assert_eq!(resolved, ToolbarControl::Brush { id: own });
    assert!(tooltip.contains("Mist Pro"), "{tooltip}");
    assert!(!choice.label.is_empty());

    let grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: own } };
    assert!(s.bubble_grab(grab, true).is_some());
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Drag { grab, phase: ContactPhase::Down, position: [500.0, 400.0], viewport: [1200.0, 900.0], velocity: None } }).unwrap();
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Drag { grab, phase: ContactPhase::Up, position: [500.0, 400.0], viewport: [1200.0, 900.0], velocity: None } }).unwrap();
    let bubble = s.bubbles().into_iter().find(|b| b.source == BubbleSource::Control { control: ToolbarControl::Brush { id: own } }).expect("own brush bubble");
    assert_eq!(bubble.label, "Mist Pro");
    assert_eq!(bubble.preview, Some(own));

    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Tap { id: bubble.id, position: [0.0, 0.0] } }).unwrap();
    assert_eq!(s.state.brush.preset, own);

    brush_settings(&mut s, BrushSettingsAction::Delete).unwrap();
    assert_eq!(s.state.brush.preset, spray);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(s.tools.exists(own));
    s.dispatch(UiAction::Invoke { command: CommandId::Lasso }).unwrap();
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Tap { id: bubble.id, position: [0.0, 0.0] } }).unwrap();
    assert_eq!(s.state.brush.preset, own);

    brush_library(&mut s, BrushLibraryAction::BrowseTool { tool: Tool::Pen }).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let set_one = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let set_two = library_view(&s).sets.iter().rev().find(|r| r.own).unwrap().key;
    assert_ne!(set_one, set_two);
    let brush_step_before_tile = s.brush_history.latest_step_id();

    brush_library(&mut s, BrushLibraryAction::AddSetTile { set: set_one }).unwrap();
    assert_eq!(s.brush_history.latest_step_id(), brush_step_before_tile);
    assert!(s.state.workspace.layout.panels.iter().flat_map(|p| p.tiles()).any(|t| t.control == ToolbarControl::BrushSet { set: set_one }));
    let tile_notice = s.state.notice.clone().expect("workspace tile notice");

    let (_, empty_tooltip) = crate::customization::tile_copy(&s.state, ToolbarControl::BrushSet { set: set_one });
    assert!(empty_tooltip.contains("opens Pen"), "{empty_tooltip}");

    s.dispatch(UiAction::Notice { id: tile_notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(s.state.workspace.layout.panels.iter().flat_map(|p| p.tiles()).all(|t| t.control != ToolbarControl::BrushSet { set: set_one }));

    s.dispatch(UiAction::SelectLibrarySet { set: set_one }).unwrap();
    assert_eq!(s.tools.set_of(s.state.brush.preset), Some(SetKey::Builtin(ToolGroup::Pen)));
    assert!(s.state.notice.as_ref().is_some_and(|n| n.text.contains("opens Pen")));

    brush_library(&mut s, BrushLibraryAction::AddSetTile { set: set_one }).unwrap();
    brush_library(&mut s, BrushLibraryAction::AddSetTile { set: set_two }).unwrap();
    let other_layout = crate::WorkspacePreset::Illustrator.layout(Platform::Gtk);
    let workspaces = vec![
        ("ws-current".to_string(), "Sketch".to_string(), true, &s.state.workspace.layout),
        ("ws-other".to_string(), "Paint".to_string(), false, &other_layout),
    ];
    let options = s.workspace_tile_options(set_one, &workspaces);
    assert_eq!(options.len(), 2);
    assert!(options[0].current && options[0].added && options[0].enabled);
    assert!(!options[1].current && !options[1].added);
}

#[test]
fn lenient_restore_preserves_valid_library_entries_and_drops_malformed_siblings() {
    use crate::{BrushPreviewSize, ResolvedLibrary, SetKey};
    let english = Localizer::shared(UiLanguage::English);
    let mut editing = EditingState::default();
    let gpen = DefaultBrushPreset::GPen as u32;
    let own = editing.tools.duplicate(gpen, &english).unwrap();
    let own_set = editing.tools.new_set(Tool::Pen, &english).unwrap();
    editing.tools.move_brushes(&[own], own_set, None, &english).unwrap();
    editing.tools.set_pin(own, true).unwrap();
    editing.tools.record_recent(own);
    editing.tools.preview_size = BrushPreviewSize::Large;

    let mut value = serde_json::to_value(&editing).unwrap();
    value["tools"]["sets"]["bad_key"] = serde_json::json!("broken");
    value["tools"]["sets"]["99"] = serde_json::json!("not_an_object");
    value["tools"]["layouts"]["pen"] = serde_json::json!(["builtin:pen", "bad:key", 42, "own:1"]);
    value["tools"]["members"]["own:1"] = serde_json::json!([own, "not_a_num"]);
    value["tools"]["hidden_sets"] = serde_json::json!(["builtin:pastel", "bad:set"]);
    value["tools"]["hidden_brushes"] = serde_json::json!([gpen, "bad_id"]);
    value["tools"]["pins"] = serde_json::json!([own, "bad_pin"]);
    value["tools"]["recent"] = serde_json::json!([own, "bad_recent"]);
    value["tools"]["brushes"][own.to_string()]["uid"] = serde_json::json!("not-a-uuid");
    value["tools"]["brushes"][own.to_string()]["meta"] = serde_json::json!("not-meta");

    let restored = EditingState::restore(&value.to_string(), &english);
    assert_eq!(restored.tools.own_brush_uid(own), None);
    assert!(restored.tools.brushes[&own].meta.is_none());
    assert!(restored.tools.sets.contains_key(&1));
    assert_eq!(restored.tools.sets.len(), 1);
    assert_eq!(ResolvedLibrary::of(&restored.tools).set_of(own), Some(own_set));
    assert!(restored.tools.hidden_sets.contains(&SetKey::Builtin(ToolGroup::Pastel)));
    assert!(restored.tools.hidden_brushes.contains(&gpen));
    assert_eq!(restored.tools.pins, vec![own]);
    assert_eq!(restored.tools.recent, vec![own]);
    assert_eq!(restored.tools.preview_size, BrushPreviewSize::Large);
}

#[test]
fn resolved_library_appends_new_builtins_places_unlisted_own_checks_moves_and_anchors_restore() {
    use crate::{BrushLibraryAction, ResolvedLibrary, SetKey};
    let english = Localizer::shared(UiLanguage::English);
    let mut mem = ToolMemory::default();
    let pen_defaults: Vec<u32> = tools::group_presets(ToolGroup::Pen).collect();
    assert!(pen_defaults.len() >= 3);
    mem.members.insert(SetKey::Builtin(ToolGroup::Pen), vec![pen_defaults[1], pen_defaults[0]]);
    let resolved = ResolvedLibrary::of(&mem);
    let pen_brushes = resolved.brushes_of(SetKey::Builtin(ToolGroup::Pen));
    assert_eq!(&pen_brushes[..2], &[pen_defaults[1], pen_defaults[0]]);
    assert_eq!(&pen_brushes[2..], &pen_defaults[2..]);

    let own_copy = mem.duplicate(pen_defaults[1], &english).unwrap();
    mem.members.remove(&SetKey::Builtin(ToolGroup::Pen));
    let resolved = ResolvedLibrary::of(&mem);
    let pen_brushes = resolved.brushes_of(SetKey::Builtin(ToolGroup::Pen));
    let orig_pos = pen_brushes.iter().position(|&id| id == pen_defaults[1]).unwrap();
    assert_eq!(pen_brushes[orig_pos + 1], own_copy);

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::MoveSet {
        set: SetKey::Builtin(ToolGroup::Pastel),
        tool: Tool::Pen,
    }).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).tool_of_set(SetKey::Builtin(ToolGroup::Pastel)), Some(Tool::Pen));
    let pen_own = {
        brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
        library_view(&s).sets.iter().find(|r| r.own).unwrap().key
    };
    brush_library(&mut s, BrushLibraryAction::RenameSet { set: pen_own, name: "Shared Set".into() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::BrowseTool { tool: Tool::Brush }).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Brush }).unwrap();
    let brush_own = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    brush_library(&mut s, BrushLibraryAction::RenameSet { set: brush_own, name: "Shared Set".into() }).unwrap();
    assert!(brush_library(&mut s, BrushLibraryAction::MoveSet { set: brush_own, tool: Tool::Pen }).is_err());

    let gpen = DefaultBrushPreset::GPen as u32;
    s.dispatch(UiAction::SelectBrush { id: gpen }).unwrap();
    brush_settings(&mut s, crate::BrushSettingsAction::Duplicate).unwrap();
    let dup_a = s.state.brush.preset;
    brush_settings(&mut s, crate::BrushSettingsAction::Rename { id: dup_a, name: "Twin".into() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [dup_a].into(), destination: pen_own, index: None }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: gpen }).unwrap();
    brush_settings(&mut s, crate::BrushSettingsAction::Duplicate).unwrap();
    let dup_b = s.state.brush.preset;
    brush_settings(&mut s, crate::BrushSettingsAction::Rename { id: dup_b, name: "Twin".into() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [dup_b].into(), destination: brush_own, index: None }).unwrap();
    let before_conflict = s.tools.clone();
    assert!(brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [dup_a, dup_b].into(),
        destination: SetKey::Builtin(ToolGroup::Pen),
        index: None,
    }).is_err());
    assert_eq!(s.tools, before_conflict);

    let mut r = open_brush_library(DefaultBrushPreset::Paintbrush);
    let paint_defaults: Vec<u32> = tools::group_presets(ToolGroup::Paint).collect();
    assert!(paint_defaults.len() >= 4);
    let make_copy = |s: &mut UiSession<Recorder>, base: u32, name: &str| {
        s.dispatch(UiAction::SelectBrush { id: base }).unwrap();
        brush_settings(s, crate::BrushSettingsAction::Duplicate).unwrap();
        let id = s.state.brush.preset;
        brush_settings(s, crate::BrushSettingsAction::Rename { id, name: name.into() }).unwrap();
        id
    };
    let own_lead = make_copy(&mut r, paint_defaults[0], "Lead Own");
    let own_mid = make_copy(&mut r, paint_defaults[0], "Mid Own");
    let own_tail = make_copy(&mut r, paint_defaults[2], "Tail Own");
    let mut custom_order = vec![own_lead, paint_defaults[3], paint_defaults[0], own_mid, paint_defaults[2], own_tail, paint_defaults[1]];
    custom_order.extend(paint_defaults.iter().copied().skip(4));
    let (set_after_paint, set_after_oil) = r.try_mutate_session(|m| {
        m.tools.members.insert(SetKey::Builtin(ToolGroup::Paint), custom_order);
        let set_after_paint = m.tools.new_set(Tool::Brush, &english)?;
        let set_after_oil = m.tools.new_set(Tool::Brush, &english)?;
        m.tools.layouts.insert(Tool::Brush, vec![
            SetKey::Builtin(ToolGroup::Oil),
            set_after_oil,
            SetKey::Builtin(ToolGroup::Paint),
            set_after_paint,
        ]);
        Ok((set_after_paint, set_after_oil))
    }).unwrap();
    brush_library(&mut r, BrushLibraryAction::RestoreBuiltinLayout).unwrap();
    let res = ResolvedLibrary::of(&r.tools);
    let restored_sets = res.sets_of(Tool::Brush);
    let paint_i = restored_sets.iter().position(|&k| k == SetKey::Builtin(ToolGroup::Paint)).unwrap();
    let oil_i = restored_sets.iter().position(|&k| k == SetKey::Builtin(ToolGroup::Oil)).unwrap();
    assert_eq!(restored_sets[paint_i + 1], set_after_paint);
    assert_eq!(restored_sets[oil_i + 1], set_after_oil);
    assert!(paint_i < oil_i);
    let restored_brushes = res.brushes_of(SetKey::Builtin(ToolGroup::Paint));
    assert_eq!(restored_brushes[0], own_lead);
    let b0 = restored_brushes.iter().position(|&id| id == paint_defaults[0]).unwrap();
    let b1 = restored_brushes.iter().position(|&id| id == paint_defaults[1]).unwrap();
    let b2 = restored_brushes.iter().position(|&id| id == paint_defaults[2]).unwrap();
    assert!(b0 < b1 && b1 < b2);
    assert_eq!(restored_brushes[b0 + 1], own_mid);
    assert_eq!(restored_brushes[b2 + 1], own_tail);
}

#[test]
fn entry_points_handle_deletion_fallback_hidden_sets_empty_tools_and_all_search_commands() {
    use crate::{BrushLibraryAction, BrushMenuAction, BrushSettingsAction, BubbleGrab, CommandSearchAction, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::Spray);
    s.set_viewport([1200.0, 900.0], [1200, 900]).unwrap();
    let spray = DefaultBrushPreset::Spray as u32;
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: own, name: "Mist Pro".into() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();

    s.try_mutate_session(|m| m.workspace.layout.insert_tools(Panel::Toolbar, None, &[ToolbarControl::Brush { id: own }])).unwrap();
    let tile_id = s.state.workspace.layout.panels.iter().find(|p| p.id == Panel::Toolbar).unwrap()
        .tiles().iter().find(|t| t.control == ToolbarControl::Brush { id: own }).unwrap().id;
    s.dispatch(UiAction::SelectBrush { id: own }).unwrap();
    s.remember_tool_slots();
    assert_eq!(s.state.tool_slots.choices.get(&ToolSlotId::Paint), Some(&ToolVariant::BrushPreset { id: own }));

    let grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: own } };
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Drag { grab, phase: ContactPhase::Down, position: [500.0, 400.0], viewport: [1200.0, 900.0], velocity: None } }).unwrap();
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Drag { grab, phase: ContactPhase::Up, position: [500.0, 400.0], viewport: [1200.0, 900.0], velocity: None } }).unwrap();
    let bubble_id = s.bubbles().into_iter().find(|b| b.source == BubbleSource::Control { control: ToolbarControl::Brush { id: own } }).unwrap().id;
    assert!(s.state.tool_set.subtools.iter().any(|i| i.action == UiAction::SelectBrush { id: own }));

    s.dispatch(UiAction::Invoke { command: CommandId::Lasso }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Menu { id: own, action: BrushMenuAction::Delete } }).unwrap();
    assert!(!s.tools.exists(own));

    let (_, tile_tip) = crate::customization::tile_copy(&s.state, ToolbarControl::Brush { id: own });
    assert!(tile_tip.contains("Spray"), "{tile_tip}");
    let (_, _, slot_tip, slot_ctrl) = s.state.resolve_slot(ToolSlotId::Paint);
    assert_eq!(slot_ctrl, ToolbarControl::Brush { id: spray });
    assert!(slot_tip.contains("Spray"), "{slot_tip}");

    s.dispatch(UiAction::ActivateTile { panel: Panel::Toolbar, tile: tile_id }).unwrap();
    assert_eq!(s.state.brush.preset, spray);
    s.dispatch(UiAction::Invoke { command: CommandId::Lasso }).unwrap();
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Tap { id: bubble_id, position: [0.0, 0.0] } }).unwrap();
    assert_eq!(s.state.brush.preset, spray);
    assert!(s.state.tool_set.subtools.iter().all(|i| i.action != UiAction::SelectBrush { id: own }));

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(s.tools.exists(own));
    assert_eq!(s.state.tool_slots.choices.get(&ToolSlotId::Paint), Some(&ToolVariant::BrushPreset { id: own }));
    s.dispatch(UiAction::Invoke { command: CommandId::Lasso }).unwrap();
    s.dispatch(UiAction::ActivateTile { panel: Panel::Toolbar, tile: tile_id }).unwrap();
    assert_eq!(s.state.brush.preset, own);
    s.dispatch(UiAction::Invoke { command: CommandId::Lasso }).unwrap();
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Tap { id: bubble_id, position: [0.0, 0.0] } }).unwrap();
    assert_eq!(s.state.brush.preset, own);
    assert!(s.state.tool_set.subtools.iter().any(|i| i.action == UiAction::SelectBrush { id: own }));

    brush_library(&mut s, BrushLibraryAction::HideSet { set: SetKey::Builtin(ToolGroup::Pastel) }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    for action in [
        UiAction::SelectToolGroup { group: ToolGroup::Pastel },
        UiAction::SelectBrushSet { group: ToolGroup::Pastel },
        UiAction::SelectLibrarySet { set: SetKey::Builtin(ToolGroup::Pastel) },
    ] {
        s.dispatch(action).unwrap();
        assert_ne!(s.tools.set_of(s.state.brush.preset), Some(SetKey::Builtin(ToolGroup::Pastel)));
        assert!(s.state.notice.as_ref().is_some_and(|n| n.text.contains("Pastel")));
    }

    let pastel_grab = BubbleGrab::Variant { variant: ToolVariant::BrushGroup { group: ToolGroup::Pastel } };
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Drag { grab: pastel_grab, phase: ContactPhase::Down, position: [300.0, 400.0], viewport: [1200.0, 900.0], velocity: None } }).unwrap();
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Drag { grab: pastel_grab, phase: ContactPhase::Up, position: [300.0, 400.0], viewport: [1200.0, 900.0], velocity: None } }).unwrap();
    let pastel_bubble = s.bubbles().into_iter().find(|b| b.source == BubbleSource::Medium { group: ToolGroup::Pastel }).unwrap().id;
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Tap { id: pastel_bubble, position: [300.0, 400.0] } }).unwrap();
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Tap { id: pastel_bubble, position: [300.0, 400.0] } }).unwrap();
    assert!(s.bubbles().into_iter().find(|b| b.id == pastel_bubble).unwrap().chooser.is_empty());

    let airbrush_ids: Vec<u32> = tools::group_presets(ToolGroup::Airbrush).chain([own]).collect();
    brush_library(&mut s, BrushLibraryAction::HideBrushes { ids: airbrush_ids }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
    assert!(s.dispatch(UiAction::SelectLibrarySet { set: SetKey::Builtin(ToolGroup::Airbrush) }).is_err());
    assert!(s.dispatch(UiAction::SelectToolGroup { group: ToolGroup::Airbrush }).is_err());
    assert!(s.dispatch(UiAction::SelectBrushSet { group: ToolGroup::Airbrush }).is_err());
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::GPen as u32);

    brush_library(&mut s, BrushLibraryAction::BrowseTool { tool: Tool::Eraser }).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Eraser }).unwrap();
    let eraser_own = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    brush_library(&mut s, BrushLibraryAction::RenameSet { set: eraser_own, name: "Clean Rubber".into() }).unwrap();
    assert_eq!(
        BubbleGrab::for_choice(&UiAction::SelectLibrarySet { set: eraser_own }),
        Some(BubbleGrab::Variant { variant: ToolVariant::BrushSet { set: eraser_own } }),
    );
    s.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    for query in ["Clean Rubber", "Brush Library", "New Brush Set", "Import Brushes", "Export Brush Set"] {
        s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: query.into() } }).unwrap();
        assert!(
            s.state.command_search.as_ref().unwrap().results.iter().any(|r| r.label.contains(query)),
            "expected {query} in command search",
        );
    }
}

#[test]
fn history_notices_drawing_switch_curve_cancel_id_monotonicity_and_localization() {
    use crate::{BrushLibraryAction, BrushMenuAction, BrushSettingsAction, NoticeActionId, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::Paintbrush);
    let gpen = DefaultBrushPreset::GPen as u32;
    let brush_b = DefaultBrushPreset::Spray as u32;

    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own_a = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: own_a, name: "Ink A".into() }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: brush_b }).unwrap();
    let b_spacing = spacing(&s);
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: b_spacing * 2.0 }).unwrap();

    let mut remote_pin = s.editing_state();
    remote_pin.tools.set_pin(gpen, true).unwrap();
    s.apply_external_editing_state(remote_pin).unwrap();
    assert!(s.brush_history.can(false));
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!((spacing(&s) - b_spacing).abs() < 1e-4);

    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: (b_spacing + 0.15).min(0.9) }).unwrap();
    assert_eq!(s.brush_history.next_label(false).map(str::to_owned), Some("Spacing on Spray".into()));
    let mut remote_same = s.editing_state();
    remote_same.tools.set_override(brush_b, "spacing", 0.99, &Localizer::shared(UiLanguage::English)).unwrap();
    s.apply_external_editing_state(remote_same).unwrap();
    assert!(
        s.state.notice.as_ref().is_some_and(|n| n.text.contains("another window")),
        "notice was {:?}, overrides={:?}, next={:?}",
        s.state.notice,
        s.tools.overrides.get(&brush_b),
        s.brush_history.next_label(false),
    );

    brush_library(&mut s, BrushLibraryAction::PinBrush { id: own_a }).unwrap();
    let size_before = s.state.tool_settings.iter().find(|t| t.id == "size").unwrap().value;
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: size_before + 10.0 }).unwrap();
    let recent_before_undo = s.tools.recent.clone();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(!s.tools.pins.contains(&own_a));
    assert_eq!(s.tools.recent, recent_before_undo);
    assert!((s.state.tool_settings.iter().find(|t| t.id == "size").unwrap().value - (size_before + 10.0)).abs() < 1e-4);

    s.dispatch(UiAction::SelectBrush { id: brush_b }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Menu { id: own_a, action: BrushMenuAction::Delete } }).unwrap();
    assert!(!s.tools.exists(own_a));
    assert_eq!(s.state.brush.preset, brush_b);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(s.tools.exists(own_a));
    assert_eq!(s.state.brush.preset, brush_b);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Menu { id: own_a, action: BrushMenuAction::Delete } }).unwrap();
    let delete_notice_id = s.state.notice.as_ref().expect("delete notice").id;
    let mut drawing_b = session(Platform::Gtk);
    drawing_b.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    drawing_b.inherit_window_state(&s).unwrap();
    assert!(!drawing_b.tools.exists(own_a));
    assert_eq!(drawing_b.state.brush.preset, DefaultBrushPreset::Pencil as u32);
    drawing_b.dispatch(UiAction::Notice { id: delete_notice_id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(drawing_b.tools.exists(own_a));
    assert_eq!(drawing_b.state.brush.preset, DefaultBrushPreset::Pencil as u32);

    s = open_brush_library(DefaultBrushPreset::Paintbrush);
    let paint_id = DefaultBrushPreset::Paintbrush as u32;
    let paint_spacing = spacing(&s);
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: paint_spacing * 2.0 }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: brush_b }).unwrap();
    brush_library(&mut s, BrushLibraryAction::OpenLibrary).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Menu { id: paint_id, action: BrushMenuAction::Reset } }).unwrap();
    assert!(!s.tools.has_changes(paint_id));
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(s.tools.has_changes(paint_id));

    let mut curve_s = open_brush_settings(DefaultBrushPreset::Spray);
    let spray = DefaultBrushPreset::Spray as u32;
    let brush_b = DefaultBrushPreset::Paintbrush as u32;
    curve_s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTip { target: crate::TipTarget::Primary } }).unwrap();
    let tip_req = curve_s.state.requests.iter().rev()
        .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: crate::paper_library::PaperRequest::ImportTip }).then_some(r.id)).unwrap();
    curve_s.dispatch(UiAction::SelectBrush { id: brush_b }).unwrap();
    let before_curve = curve_s.tools.curve_points(brush_b, crate::PenInput::Pressure.into()).unwrap();
    let epoch = curve_s.brush_settings.as_ref().unwrap().curve_epoch;
    curve_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Down, point: [100.0, 50.0], extent: [200.0, 200.0] },
    }).unwrap();
    let pixels = vec![180u8; 16 * 16];
    let tip_id = layer_core::tip_masks::tip_identity(16, 16, &pixels);
    let entry = crate::paper_library::PaperEntry { id: tip_id.clone(), name: "DelayedTip".into(), bytes: 256, preview: layer_core::tip_masks::tip_preview_pixels(16, 16, &pixels).into() };
    curve_s.tip_imported(Some(tip_req), vec![entry], &tip_id, 16, 16, pixels.into()).unwrap();
    curve_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Cancel, point: [100.0, 50.0], extent: [200.0, 200.0] },
    }).unwrap();
    assert_eq!(curve_s.tools.curve_points(brush_b, crate::PenInput::Pressure.into()).unwrap(), before_curve);
    assert!(curve_s.tools.tips.contains_key(&spray));
    brush_settings(&mut curve_s, BrushSettingsAction::Undo).unwrap();
    assert!(!curve_s.tools.tips.contains_key(&spray));
    brush_settings(&mut curve_s, BrushSettingsAction::Redo).unwrap();
    assert!(curve_s.tools.tips.contains_key(&spray));

    let mut mono = open_brush_library(DefaultBrushPreset::GPen);
    brush_settings(&mut mono, BrushSettingsAction::Duplicate).unwrap();
    let first_brush = mono.state.brush.preset;
    brush_settings(&mut mono, BrushSettingsAction::Undo).unwrap();
    brush_settings(&mut mono, BrushSettingsAction::Duplicate).unwrap();
    let second_brush = mono.state.brush.preset;
    assert!(second_brush > first_brush);
    brush_library(&mut mono, BrushLibraryAction::BackToLibrary).unwrap();
    brush_library(&mut mono, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let SetKey::Own(first_set) = library_view(&mono).sets.iter().find(|r| r.own).unwrap().key else { panic!() };
    brush_settings(&mut mono, BrushSettingsAction::Undo).unwrap();
    brush_library(&mut mono, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let SetKey::Own(second_set) = library_view(&mono).sets.iter().find(|r| r.own).unwrap().key else { panic!() };
    assert!(second_set > first_set);

    let set_key = SetKey::Own(second_set);
    mono.try_mutate_session(|m| m.workspace.layout.insert_tools(Panel::Toolbar, None, &[ToolbarControl::BrushSet { set: set_key }])).unwrap();
    let tiles_count = |s: &UiSession<Recorder>| s.state.workspace.layout.panels.iter().flat_map(|p| p.tiles())
        .filter(|t| t.control == ToolbarControl::BrushSet { set: set_key }).count();
    brush_library(&mut mono, BrushLibraryAction::AddSetTile { set: set_key }).unwrap();
    assert_eq!(tiles_count(&mono), 2);
    let notice_id = mono.state.notice.as_ref().unwrap().id;
    let before_ws = mono.state.workspace.clone();
    mono.try_mutate_session(|m| {
        m.workspace.layout.insert_tools(Panel::Toolbar, None, &[ToolbarControl::Command { command: CommandId::Zoom }])?;
        m.workspace_history.record(before_ws, m.workspace);
        Ok(())
    }).unwrap();
    assert_ne!(mono.notice_regions(), 0);
    assert!(mono.state.notice.as_ref().is_none_or(|n| n.actions.is_empty()));
    assert!(mono.dispatch(UiAction::Notice { id: notice_id, accept: true, action: Some(NoticeActionId::Undo) }).is_err());

    let managed = |id: &str, layout: &DockLayout| crate::ManagedWorkspace {
        id: id.into(), name: id.into(), baseline: layout.clone(), choices: Vec::new(), switcher: Vec::new(),
    };
    brush_library(&mut mono, BrushLibraryAction::RemoveSetTile { set: set_key }).unwrap();
    assert_eq!(tiles_count(&mono), 1);
    let remove_notice = mono.state.notice.as_ref().unwrap().id;
    mono.configure_workspace_manager(managed("ws-b", &mono.state.workspace.layout)).unwrap();
    assert!(mono.state.notice.as_ref().is_none_or(|n| n.actions.is_empty()));
    assert!(mono.dispatch(UiAction::Notice { id: remove_notice, accept: true, action: Some(NoticeActionId::Undo) }).is_err());
    brush_library(&mut mono, BrushLibraryAction::AddSetTile { set: set_key }).unwrap();
    assert!(mono.has_queued_brush_input());
    assert!(mono.state.requests.iter().any(|r| matches!(
        r.kind,
        HostRequestKind::Workspace { command: crate::WorkspaceCommand::SetLibraryTile { set, add: true } } if set == set_key
    )));

    let mut jp = open_brush_library(DefaultBrushPreset::GPen);
    jp.set_localization(Localizer::shared(UiLanguage::Japanese));
    brush_library(&mut jp, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let jp_set = library_view(&jp).sets.iter().find(|r| r.own).unwrap().key;
    brush_library(&mut jp, BrushLibraryAction::PinBrush { id: gpen }).unwrap();
    let jp_view = library_view(&jp);
    assert!(!jp_view.undo_tooltip.contains("Pin "), "{}", jp_view.undo_tooltip);
    assert!(jp_view.sets.iter().all(|r| !r.accessible_name.contains("brush set in")));
    assert!(jp_view.brushes.iter().all(|r| !r.accessible_name.contains(" of ")));
    brush_library(&mut jp, BrushLibraryAction::AddSetTile { set: jp_set }).unwrap();
    let jp_notice = jp.state.notice.as_ref().unwrap().text.clone();
    assert!(!jp_notice.starts_with("Added "), "{jp_notice}");
}

#[test]
fn same_brush_curve_drag_with_delayed_tip_import_preserves_independent_undo_on_cancel_and_release() {
    use crate::BrushSettingsAction;
    let spray = DefaultBrushPreset::Spray as u32;
    let make_tip = |seed: u8| {
        let pixels = vec![seed; 16 * 16];
        let id = layer_core::tip_masks::tip_identity(16, 16, &pixels);
        let entry = crate::paper_library::PaperEntry {
            id: id.clone(),
            name: format!("Tip{seed}"),
            bytes: 256,
            preview: layer_core::tip_masks::tip_preview_pixels(16, 16, &pixels).into(),
        };
        (id, entry, pixels)
    };

    let mut cancel_s = open_brush_settings(DefaultBrushPreset::Spray);
    cancel_s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTip { target: crate::TipTarget::Primary } }).unwrap();
    let tip_req = cancel_s.state.requests.iter().rev()
        .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: crate::paper_library::PaperRequest::ImportTip }).then_some(r.id)).unwrap();
    let before_curve = cancel_s.tools.curve_points(spray, crate::PenInput::Pressure.into()).unwrap();
    let epoch = cancel_s.brush_settings.as_ref().unwrap().curve_epoch;
    cancel_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Down, point: [100.0, 40.0], extent: [200.0, 200.0] },
    }).unwrap();
    cancel_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Move, point: [110.0, 30.0], extent: [200.0, 200.0] },
    }).unwrap();
    assert_eq!(cancel_s.tools.curve_points(spray, crate::PenInput::Pressure.into()).unwrap(), before_curve);
    let (tip_id, entry, pixels) = make_tip(170);
    cancel_s.tip_imported(Some(tip_req), vec![entry], &tip_id, 16, 16, pixels.into()).unwrap();
    cancel_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Cancel, point: [110.0, 30.0], extent: [200.0, 200.0] },
    }).unwrap();
    assert_eq!(cancel_s.tools.curve_points(spray, crate::PenInput::Pressure.into()).unwrap(), before_curve);
    assert!(cancel_s.tools.tips.contains_key(&spray));
    brush_settings(&mut cancel_s, BrushSettingsAction::Undo).unwrap();
    assert!(!cancel_s.tools.tips.contains_key(&spray));
    brush_settings(&mut cancel_s, BrushSettingsAction::Redo).unwrap();
    assert!(cancel_s.tools.tips.contains_key(&spray));

    let mut release_s = open_brush_settings(DefaultBrushPreset::Spray);
    release_s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ImportTip { target: crate::TipTarget::Primary } }).unwrap();
    let tip_req = release_s.state.requests.iter().rev()
        .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: crate::paper_library::PaperRequest::ImportTip }).then_some(r.id)).unwrap();
    let before_curve = release_s.tools.curve_points(spray, crate::PenInput::Pressure.into()).unwrap();
    let epoch = release_s.brush_settings.as_ref().unwrap().curve_epoch;
    release_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Down, point: [100.0, 40.0], extent: [200.0, 200.0] },
    }).unwrap();
    release_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Move, point: [110.0, 30.0], extent: [200.0, 200.0] },
    }).unwrap();
    let (tip_id, entry, pixels) = make_tip(190);
    release_s.tip_imported(Some(tip_req), vec![entry], &tip_id, 16, 16, pixels.into()).unwrap();
    release_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Up, point: [110.0, 30.0], extent: [200.0, 200.0] },
    }).unwrap();
    assert_ne!(release_s.tools.curve_points(spray, crate::PenInput::Pressure.into()).unwrap(), before_curve);
    assert!(release_s.tools.tips.contains_key(&spray));
    brush_settings(&mut release_s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(release_s.tools.curve_points(spray, crate::PenInput::Pressure.into()).unwrap(), before_curve);
    assert!(release_s.tools.tips.contains_key(&spray));
    brush_settings(&mut release_s, BrushSettingsAction::Undo).unwrap();
    assert!(!release_s.tools.tips.contains_key(&spray));
}

#[test]
fn own_paint_set_first_orders_slot_drawer_slot_bubble_recalls_exact_brush_and_parked_drawing_rebuilds() {
    use crate::{BrushLibraryAction, BrushSettingsAction, BubbleSource, SetKey, ToolSlotId, ToolVariant};
    let mut s = open_brush_library(DefaultBrushPreset::Paintbrush);
    let paintbrush = DefaultBrushPreset::Paintbrush as u32;
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own = s.state.brush.preset;
    brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Brush }).unwrap();
    let own_set = ResolvedLibrary::of(&s.tools).sets_of(Tool::Brush).iter().copied().find(|k| k.is_own()).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [own].into(), destination: own_set, index: None }).unwrap();
    brush_library(&mut s, BrushLibraryAction::ReorderSet { set: own_set, to_index: 0 }).unwrap();

    s.try_mutate_session(|m| m.workspace.layout.insert_tools(
        Panel::Toolbar,
        None,
        &[ToolbarControl::ToolSlot { slot: ToolSlotId::Paint }],
    )).unwrap();
    let tile_id = s.state.workspace.layout.panel(Panel::Toolbar).unwrap().tiles().last().unwrap().id;
    s.refresh_tools();
    let anchor = DrawerAnchor::Tile { panel: Panel::Toolbar, tile: tile_id };
    let menu = s.context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
    let first_action = menu.sections[0][0].action.clone();
    assert_eq!(first_action, Some(UiAction::ChooseToolVariant { anchor, variant: ToolVariant::BrushSet { set: own_set } }));

    s.dispatch(UiAction::SelectBrush { id: own }).unwrap();
    assert_eq!(s.state.tool_slots.choices.get(&ToolSlotId::Paint), Some(&ToolVariant::BrushPreset { id: own }));
    let mut layout_val = serde_json::to_value(&s.state.workspace.layout).unwrap();
    layout_val["bubbles"]["bubbles"] = serde_json::json!([{
        "id": 77,
        "source": BubbleSource::Control { control: ToolbarControl::ToolSlot { slot: ToolSlotId::Paint } },
        "corner": "top_left",
        "offset": [200.0, 200.0],
    }]);
    let next_layout: DockLayout = serde_json::from_value(layout_val).unwrap();
    s.mutate_session(|m| m.workspace.layout = next_layout).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Pencil as u32);
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Tap { id: 77, position: [200.0, 200.0] } }).unwrap();
    assert_eq!(s.state.brush.preset, own);

    let mut parked = session(Platform::Gtk);
    parked.inherit_window_state(&s).unwrap();
    parked.dispatch(UiAction::SelectBrush { id: paintbrush }).unwrap();
    let hardness_before = parked.engine.brush().hardness;
    s.dispatch(UiAction::SelectBrush { id: paintbrush }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: (hardness_before - 0.4).clamp(0.05, 0.95) }).unwrap();
    let hardness_after = s.engine.brush().hardness;
    assert!((hardness_after - hardness_before).abs() > 0.1);
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [paintbrush].into(),
        destination: SetKey::Builtin(ToolGroup::Pen),
        index: None,
    }).unwrap();
    parked.inherit_window_state(&s).unwrap();
    assert!((parked.engine.brush().hardness - hardness_after).abs() < 1e-4);
    assert_eq!(parked.state.brush.tool, Tool::Pen);
}

#[test]
fn independent_field_undo_pin_neighbors_rename_uid_and_slot_create_undo_work_locally() {
    use crate::{BrushLibraryAction, BrushSettingsAction, ToolSlotId, ToolVariant};
    let gpen = DefaultBrushPreset::GPen as u32;
    let monoline = DefaultBrushPreset::Monoline as u32;
    let spray = DefaultBrushPreset::Spray as u32;
    let pencil = DefaultBrushPreset::Pencil as u32;
    let mut s = open_brush_library(DefaultBrushPreset::Spray);
    let hardness_orig = s.state.tool_settings.iter().find(|t| t.id == "hardness").map(|t| t.value)
        .unwrap_or_else(|| s.engine.brush().hardness);

    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.22 }).unwrap();
    let mut remote = s.editing_state();
    remote.tools.set_override(spray, "spacing", 0.77, &Localizer::shared(UiLanguage::English)).unwrap();
    s.apply_external_editing_state(remote).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!((s.engine.brush().hardness - hardness_orig).abs() < 1e-3);
    assert!((spacing(&s) - 0.77).abs() < 1e-3);

    brush_library(&mut s, BrushLibraryAction::PinBrush { id: gpen }).unwrap();
    brush_library(&mut s, BrushLibraryAction::PinBrush { id: monoline }).unwrap();
    brush_library(&mut s, BrushLibraryAction::PinBrush { id: spray }).unwrap();
    brush_library(&mut s, BrushLibraryAction::UnpinBrush { id: monoline }).unwrap();
    assert_eq!(s.tools.pins, vec![gpen, spray]);
    let mut remote_pin = s.editing_state();
    remote_pin.tools.set_pin(pencil, true).unwrap();
    s.apply_external_editing_state(remote_pin).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.tools.pins, vec![gpen, monoline, spray, pencil]);

    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    assert_eq!(s.tools.own_brush_uid(copy), None);
    let uid = s.mutate_session(|m| m.tools.ensure_brush_uid(copy)).unwrap().expect("export assigns uid");
    brush_settings(&mut s, BrushSettingsAction::Rename { id: copy, name: "Renamed Copy".into() }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.tools.own_brush_uid(copy), Some(uid));

    s.mutate_session(|m| m.tool_slots.choices.insert(ToolSlotId::Paint, ToolVariant::BrushPreset { id: copy })).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(!s.tools.exists(copy));
    assert_eq!(s.tools.deleted.get(&copy), Some(&spray));
    assert_ne!(s.state.tool_slots.choices.get(&ToolSlotId::Paint), Some(&ToolVariant::BrushPreset { id: copy }));
    s.tools.validate().unwrap();
}

#[test]
fn delete_undo_redo_undo_keeps_brush() {
    use crate::{BrushMenuAction, BrushSettingsAction};
    let mut s = open_brush_library(DefaultBrushPreset::Spray);
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    assert!(s.tools.exists(copy));

    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::Menu { id: copy, action: BrushMenuAction::Delete },
    }).unwrap();
    assert!(!s.tools.exists(copy));

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(s.tools.exists(copy));

    brush_settings(&mut s, BrushSettingsAction::Redo).unwrap();
    assert!(!s.tools.exists(copy));

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(s.tools.exists(copy));
    s.tools.validate().unwrap();
}

#[test]
fn inverse_validation_refuses_taken_rename_and_changed_set_membership() {
    use crate::{BrushLibraryAction, BrushSettingsAction, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::Spray);
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let a = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: a, name: "Mist".into() }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Spray as u32 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let b = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: b, name: "Storm".into() }).unwrap();

    brush_settings(&mut s, BrushSettingsAction::Rename { id: a, name: "Fog".into() }).unwrap();
    let mut remote = s.editing_state();
    let loc = Localizer::shared(UiLanguage::English);
    remote.tools.rename(b, "Mist", &loc).unwrap();
    s.apply_external_editing_state(remote).unwrap();

    assert!(brush_settings(&mut s, BrushSettingsAction::Undo).is_err());
    assert_eq!(s.tools.brushes.get(&a).map(|b| b.name.as_str()), Some("Fog"));
    assert_eq!(s.tools.brushes.get(&b).map(|b| b.name.as_str()), Some("Mist"));
    s.tools.validate().unwrap();

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let own_set = ResolvedLibrary::of(&s.tools)
        .sets_of(Tool::Pen)
        .iter()
        .copied()
        .find(|k| k.is_own())
        .unwrap();
    let mut remote_move = s.editing_state();
    remote_move.tools.move_brushes(&[a], own_set, None, &loc).unwrap();
    s.apply_external_editing_state(remote_move).unwrap();

    assert!(brush_settings(&mut s, BrushSettingsAction::Undo).is_err());
    assert_eq!(ResolvedLibrary::of(&s.tools).set_of(a), Some(own_set));
    assert!(ResolvedLibrary::of(&s.tools).tool_of_set(own_set).is_some());

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let local_set = ResolvedLibrary::of(&s.tools)
        .sets_of(Tool::Pen)
        .iter()
        .copied()
        .find(|k| k.is_own() && *k != own_set)
        .unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [b].into(),
        destination: local_set,
        index: None,
    }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).tool_of_set(local_set), None);
    let SetKey::Own(local_id) = local_set else { panic!() };
    assert!(!s.tools.sets.contains_key(&local_id));
}

#[test]
fn group_move_undo_restores_adjacent_order_and_ten_thousand_brush_move_uses_linear_memory() {
    use crate::{BrushLibraryAction, BrushLibraryOp, BrushSettingsAction};
    let mut s = open_brush_library(DefaultBrushPreset::Spray);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let set = ResolvedLibrary::of(&s.tools)
        .sets_of(Tool::Pen)
        .iter()
        .copied()
        .find(|k| k.is_own())
        .unwrap();
    let mut ids = Vec::new();
    for i in 0..4 {
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
        brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
        let id = s.state.brush.preset;
        brush_settings(&mut s, BrushSettingsAction::Rename { id, name: format!("Item {i}") }).unwrap();
        ids.push(id);
    }
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: ids.as_slice().into(),
        destination: set,
        index: None,
    }).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(set), ids.as_slice());

    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [ids[0], ids[1]].into(),
        destination: set,
        index: Some(4),
    }).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(set), &[ids[2], ids[3], ids[0], ids[1]]);

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(set), ids.as_slice());

    let loc = Localizer::shared(UiLanguage::English);
    let mut big = crate::ToolMemory::default();
    let big_set = big.new_set(Tool::Brush, &loc).unwrap();
    let count = 10_000usize;
    let mut members = Vec::with_capacity(count);
    for i in 0..count {
        let id = tools::OWN_BRUSH_FIRST + i as u32;
        big.brushes.insert(id, crate::OwnBrush {
            base: DefaultBrushPreset::Paintbrush as u32,
            name: format!("B{i}"),
            settings: std::collections::BTreeMap::new(),
            colors: std::collections::BTreeMap::new(),
            curves: std::collections::BTreeMap::new(),
            tip: None,
            second_tip: None,
            texture: None,
            brush_type: None,
            original: None,
            uid: None,
            meta: None,
            generation: 0,
        });
        members.push(id);
    }
    big.members.insert(big_set, members.clone());
    let mut slots = crate::ToolSlotMemory::default();
    let moved = members[0];
    let started = std::time::Instant::now();
    let receipt = BrushLibraryOp::MoveBrushes {
        ids: vec![moved],
        destination: big_set,
        index: Some(count),
    }
    .apply(&mut big, &mut slots, &loc)
    .unwrap();
    assert!(receipt.changed);
    assert_eq!(receipt.patch.brush_positions.len(), 1);
    assert_eq!(ResolvedLibrary::of(&big).brushes_of(big_set).last(), Some(&moved));

    BrushLibraryOp::ApplyHistory {
        redo: false,
        step_id: 1,
        label: receipt.label,
        target_brush: receipt.target_brush,
        target_set: receipt.target_set,
        patch: Box::new(receipt.patch),
        slot_changes: receipt.slot_changes,
    }
    .apply(&mut big, &mut slots, &loc)
    .unwrap();
    assert_eq!(ResolvedLibrary::of(&big).brushes_of(big_set).first(), Some(&moved));
    assert_eq!(ResolvedLibrary::of(&big).brushes_of(big_set).len(), count);
    assert!(started.elapsed() < std::time::Duration::from_secs(5), "elapsed {:?}", started.elapsed());
}

#[test]
fn batch_delete_undo_restores_custom_set_placement_and_pins() {
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let own_set = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    let gpen = DefaultBrushPreset::GPen as u32;
    let monoline = DefaultBrushPreset::Monoline as u32;
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [monoline].into(), destination: own_set, index: None }).unwrap();

    s.dispatch(UiAction::SelectBrush { id: gpen }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own_a = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: own_a, name: "Alpha".into() }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: gpen }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own_b = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: own_b, name: "Beta".into() }).unwrap();

    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [own_a].into(), destination: own_set, index: Some(0) }).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [own_b].into(), destination: own_set, index: Some(2) }).unwrap();
    brush_library(&mut s, BrushLibraryAction::PinBrush { id: own_a }).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(own_set), &[own_a, monoline, own_b]);
    assert!(s.tools.pins.contains(&own_a));

    brush_library(&mut s, BrushLibraryAction::DeleteBrushes { ids: vec![own_a, own_b] }).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(own_set), &[monoline]);
    assert!(!s.tools.pins.contains(&own_a));

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(own_set), &[own_a, monoline, own_b]);
    assert!(s.tools.pins.contains(&own_a));
}

#[test]
fn large_selection_drop_refusal_and_destination_submenu_stay_linear() {
    use crate::{BrushLibraryAction, SetKey};
    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::Paintbrush);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Brush }).unwrap();
    let own_set = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    let count = 6_000usize;
    let mut ids = Vec::with_capacity(count);
    s.mutate_session(|m| {
        for i in 0..count {
            let id = tools::OWN_BRUSH_FIRST + i as u32;
            m.tools.brushes.insert(id, crate::OwnBrush {
                base: DefaultBrushPreset::Paintbrush as u32,
                name: format!("Brush {i}"),
                settings: std::collections::BTreeMap::new(),
                colors: std::collections::BTreeMap::new(),
                curves: std::collections::BTreeMap::new(),
                tip: None,
                second_tip: None,
                texture: None,
                brush_type: None,
                original: None,
                uid: None,
                meta: None,
                generation: 0,
            });
            ids.push(id);
        }
        m.tools.members.insert(own_set, ids.clone());
    }).unwrap();
    s.refresh_tools();
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: own_set }).unwrap();
    brush_library(&mut s, BrushLibraryAction::SelectRows { ids: ids.clone() }).unwrap();

    let view = library_view(&s).clone();
    assert_eq!(view.brushes.len(), count);
    let started = std::time::Instant::now();
    for _ in 0..5 {
        assert!(view.drop_refusal_reason(&ids, SetKey::Builtin(ToolGroup::Paint), &loc).is_none());
        assert!(view.drop_refusal_reason(&ids, SetKey::Builtin(ToolGroup::Blend), &loc).is_some());
    }
    let menu = view.destination_submenu(&ids, false, &loc);
    assert!(
        started.elapsed() < std::time::Duration::from_millis(250),
        "drop_refusal_reason + destination_submenu took {:?}",
        started.elapsed()
    );
    let ptrs: Vec<*const u32> = menu
        .sections
        .iter()
        .flatten()
        .flat_map(|tool_sub| tool_sub.sections.iter().flatten())
        .filter_map(|item| match item.action.as_ref() {
            Some(UiAction::BrushLibrary { action: BrushLibraryAction::MoveBrushes { ids, .. } }) => Some(ids.as_ptr()),
            _ => None,
        })
        .collect();
    assert!(ptrs.len() >= 2);
    assert!(ptrs.windows(2).all(|w| w[0] == w[1]), "destination menu items must share one id allocation");
}

#[test]
fn moving_library_window_reuses_shared_view_without_deep_cloning() {
    use crate::{BrushSettingsAction, UiSnapshot};
    let mut s = open_brush_library(DefaultBrushPreset::Paintbrush);
    s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::Measure { extent: [560.0, 620.0], viewport: [1400.0, 900.0] },
    }).unwrap();
    let initial_change = UiChange { revision: s.state().revision, regions: crate::regions::ALL, ..Default::default() };
    let snap_before = UiSnapshot::from_state(s.state(), initial_change, 0).publish_session(&mut s, initial_change, 0);
    let bounds_before = snap_before.brush_settings.as_ref().unwrap().bounds;
    let ptr_before = snap_before.brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes.as_ptr();
    let start = [bounds_before.x + 24.0, bounds_before.y + 24.0];
    let target = [start[0] + 120.0, start[1] + 60.0];
    let down = s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::Drag {
            phase: ContactPhase::Down,
            position: start,
            viewport: [1400.0, 900.0],
        },
    }).unwrap();
    let snap_down = snap_before.publish_session(&mut s, down, 1);
    let moved = s.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::Drag {
            phase: ContactPhase::Move,
            position: target,
            viewport: [1400.0, 900.0],
        },
    }).unwrap();
    let snap_after = snap_down.publish_session(&mut s, moved, 2);
    assert_ne!(snap_after.brush_settings.as_ref().unwrap().bounds, bounds_before);
    let ptr_after = snap_after.brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes.as_ptr();
    assert_eq!(ptr_before, ptr_after, "dragging the library window must reuse shared library view without deep-cloning brushes");
}

#[test]
fn pack_import_creates_independent_copy_routes_mixed_sets_and_undoes_cleanly() {
    use crate::brush_pack::{
        build_import_file_summary, BrushArchiveKind, BrushArchiveManifest, BrushExportTarget,
        BrushLibraryHostRequest, ImportFileDestination, ImportPackFilePlan, PackBrush, PackSet,
        PortableBrushRef, PortableSetRef, StagedBrushImport,
    };
    use crate::{
        BrushLibraryAction, BrushLibrarySheetView, BrushMeta, BrushSettingsAction,
        HostRequestKind, NoticeActionId, ResolvedLibrary,
    };

    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let orig = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: orig, name: "Original Ink".into() }).unwrap();
    assert!(s.tools.own_brush_uid(orig).is_none());

    brush_library(&mut s, BrushLibraryAction::RequestExport {
        target: BrushExportTarget::Brush { id: orig },
    }).unwrap();
    let orig_uid = s.tools.own_brush_uid(orig).expect("export allocates portable UID");
    assert!(s.state.requests.iter().any(|r| matches!(
        &r.kind,
        HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::Export { target: BrushExportTarget::Brush { id } } } if *id == orig
    )));

    let pack = s.tools.capture_brush_pack(&BrushExportTarget::Brush { id: orig }, &[], &loc).unwrap();
    assert_eq!(pack.kind, BrushArchiveKind::Pack);
    assert_eq!(pack.brushes.len(), 1);
    assert_eq!(pack.brushes[0].uid, orig_uid);

    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 42.0 }).unwrap();
    let edited_diameter = s.tools.brush(orig).unwrap().diameter;

    brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Brush }).unwrap();
    let dest_set = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    let before_dest_len = ResolvedLibrary::of(&s.tools).brushes_of(dest_set).len();

    brush_library(&mut s, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan {
            source_name: "inks.capybrushes".into(),
            manifest: pack.clone(),
            selected_brushes: vec![orig_uid],
            destination: ImportFileDestination::ExistingSet { set: dest_set },
        }],
    }).unwrap();

    let after_dest = ResolvedLibrary::of(&s.tools).brushes_of(dest_set).to_vec();
    assert_eq!(after_dest.len(), before_dest_len + 1);
    let imported_id = *after_dest.last().unwrap();
    assert_ne!(imported_id, orig, "pack import must create an independent brush");
    assert_ne!(s.tools.own_brush_uid(imported_id), Some(orig_uid), "pack import must mint a fresh UID");
    let imported_meta = s.tools.brushes.get(&imported_id).unwrap().meta.as_ref().unwrap();
    assert_eq!(imported_meta.source_uid, Some(orig_uid));
    assert_eq!(imported_meta.source_file.as_deref(), Some("inks.capybrushes"));
    assert_eq!(s.tools.brush(orig).unwrap().diameter, edited_diameter, "edited original must stay untouched");

    let notice = s.state.notice.clone().expect("import raises notice");
    assert!(notice.actions.iter().any(|a| a.id == NoticeActionId::ShowBrushes));
    assert!(notice.actions.iter().any(|a| a.id == NoticeActionId::Undo));

    brush_library(&mut s, BrushLibraryAction::OpenAboutBrush { id: imported_id }).unwrap();
    let view = library_view(&s);
    let Some(BrushLibrarySheetView::AboutBrush { fields, empty_note, .. }) = view.sheet.as_ref() else {
        panic!("expected AboutBrush sheet");
    };
    assert!(empty_note.is_none());
    assert!(fields.iter().any(|f| f.value == "inks.capybrushes"));
    brush_library(&mut s, BrushLibraryAction::CloseSheet).unwrap();

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(!s.tools.exists(imported_id), "one Undo removes imported brush");
    assert_eq!(ResolvedLibrary::of(&s.tools).tool_of_set(dest_set), Some(Tool::Brush), "pre-existing set stays intact");

    let draw_set_uid = PortableId::random();
    let erase_set_uid = PortableId::random();
    let draw_uid = PortableId::random();
    let erase_uid = PortableId::random();
    let mixed_pack = BrushArchiveManifest {
        format: crate::brush_pack::BRUSH_ARCHIVE_FORMAT.into(),
        version: crate::brush_pack::BRUSH_ARCHIVE_VERSION,
        kind: BrushArchiveKind::Pack,
        name: Some("Mixed".into()),
        sets: vec![
            PackSet { uid: draw_set_uid, tool: Tool::Pen, name: "Pack Draw".into(), origin: None },
            PackSet { uid: erase_set_uid, tool: Tool::Eraser, name: "Pack Erase".into(), origin: None },
        ],
        brushes: vec![
            PackBrush {
                uid: draw_uid,
                base: PortableBrushRef::Builtin(DefaultBrushPreset::GPen),
                name: "Pack GPen".into(),
                set: Some(PortableSetRef::Own(draw_set_uid)),
                settings: Default::default(), colors: Default::default(), curves: Default::default(),
                tip: None, second_tip: None, texture: None, brush_type: None,
                meta: Some(BrushMeta { maker: Some("Momo".into()), ..Default::default() }),
            },
            PackBrush {
                uid: erase_uid,
                base: PortableBrushRef::Builtin(tools::preset(Tool::Eraser.default_preset()).unwrap()),
                name: "Pack Eraser".into(),
                set: Some(PortableSetRef::Own(erase_set_uid)),
                settings: Default::default(), colors: Default::default(), curves: Default::default(),
                tip: None, second_tip: None, texture: None, brush_type: None, meta: None,
            },
        ],
        assets: Vec::new(), layouts: Default::default(), members: Default::default(),
        overrides: Vec::new(), pins: Vec::new(), hidden_sets: Vec::new(), hidden_brushes: Vec::new(), tiles: Vec::new(),
    };
    let resolved = ResolvedLibrary::of(&s.tools);
    let mut next_swatch = 0usize;
    let (summary_default, previews) = build_import_file_summary((42, &mut next_swatch), 0, "mixed.capybrushes".into(), &mixed_pack, None, (&s.tools, &resolved, &loc));
    assert_eq!(summary_default.destination, ImportFileDestination::KeepPackSets);

    let (summary_on_draw, _) = build_import_file_summary((43, &mut next_swatch), 0, "mixed.capybrushes".into(), &mixed_pack, Some(dest_set), (&s.tools, &resolved, &loc));
    assert_eq!(summary_on_draw.destination, ImportFileDestination::ExistingSet { set: dest_set });
    assert!(summary_on_draw.dropped_refusal.is_none());

    let erase_only = BrushArchiveManifest {
        sets: vec![mixed_pack.sets[1].clone()],
        brushes: vec![mixed_pack.brushes[1].clone()],
        ..mixed_pack.clone()
    };
    let (summary_refused, _) = build_import_file_summary((44, &mut next_swatch), 0, "erasers.capybrushes".into(), &erase_only, Some(dest_set), (&s.tools, &resolved, &loc));
    assert!(matches!(summary_refused.destination, ImportFileDestination::NewSet { tool: Tool::Eraser, .. }));
    assert!(summary_refused.dropped_refusal.is_some());

    s.open_brush_import_sheet(StagedBrushImport {
        token: 42,
        files: vec![summary_default],
        capacity: crate::paper_library::BrushAssetCapacity { used_entries: 0, max_entries: 1024, used_bytes: 0, max_bytes: 256 << 20 },
        mixed_other_files: true,
        preview_brushes: previews,
        preview_assets: Vec::new(),
    });
    let view = library_view(&s);
    let Some(BrushLibrarySheetView::Import { mixed_note, capacity_error, files, selected_count, can_confirm, .. }) = view.sheet.as_ref() else {
        panic!("expected Import sheet");
    };
    assert!(mixed_note.is_some());
    assert!(capacity_error.is_none());
    assert_eq!(*selected_count, 2);
    assert!(*can_confirm);
    let staged_swatch_id = files[0].brushes[0].swatch_id;
    assert!(staged_swatch_id >= crate::IMPORT_SWATCH_FIRST);
    assert!(s.brush_swatch(staged_swatch_id, None).is_ok());
    brush_library(&mut s, BrushLibraryAction::ConfirmImportSheet).unwrap();
    assert!(s.state.requests.iter().any(|r| matches!(
        &r.kind,
        HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::CommitImport { token: 42, files } } if files.len() == 1 && files[0].selected_brushes.len() == 2
    )));

    brush_library(&mut s, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan {
            source_name: "mixed.capybrushes".into(),
            manifest: mixed_pack,
            selected_brushes: vec![draw_uid, erase_uid],
            destination: ImportFileDestination::ExistingSet { set: dest_set },
        }],
    }).unwrap();
    let res_after = ResolvedLibrary::of(&s.tools);
    assert_eq!(res_after.brushes_of(dest_set).len(), before_dest_len + 1, "fitting draw brush lands in dropped set");
    let created_erase_set = res_after.sets_of(Tool::Eraser).iter().copied().find(|k| k.is_own()).expect("incompatible eraser routed to compatible set");
    assert_eq!(res_after.brushes_of(created_erase_set).len(), 1);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    let res_undone = ResolvedLibrary::of(&s.tools);
    assert_eq!(res_undone.brushes_of(dest_set).len(), before_dest_len);
    assert!(res_undone.tool_of_set(created_erase_set).is_none());
}

#[test]
fn backup_restore_merge_replace_uid_ambiguity_and_restore_tiles_sheet() {
    use crate::brush_pack::{BrushExportTarget, RestoreBackupMode};
    use crate::{BrushLibraryAction, BrushLibrarySheetView, BrushSettingsAction, ResolvedLibrary, SetKey};

    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let set_a = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let brush_a = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: brush_a, name: "Saved Pen".into() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [brush_a].into(), destination: set_a, index: None }).unwrap();
    brush_library(&mut s, BrushLibraryAction::PinBrush { id: brush_a }).unwrap();

    brush_library(&mut s, BrushLibraryAction::RequestExport { target: BrushExportTarget::LibraryBackup }).unwrap();
    let backup = s.tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &[], &loc).unwrap();
    let saved_uid = s.tools.own_brush_uid(brush_a).unwrap();

    brush_library(&mut s, BrushLibraryAction::CommitRestoreBackup {
        manifest: Box::new(backup.clone()),
        mode: RestoreBackupMode::Merge,
    }).unwrap();
    let history_before = s.brush_history.latest_step_id();
    brush_library(&mut s, BrushLibraryAction::CommitRestoreBackup {
        manifest: Box::new(backup.clone()),
        mode: RestoreBackupMode::Merge,
    }).unwrap();
    assert_eq!(s.brush_history.latest_step_id(), history_before, "repeated idempotent Merge records no extra undo step");

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let local_extra = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: local_extra, name: "Local Extra".into() }).unwrap();

    brush_library(&mut s, BrushLibraryAction::AddSetTile { set: set_a }).unwrap();
    assert!(s.state.workspace.layout.panels.iter().flat_map(|p| p.tiles()).any(|t| t.control == crate::ToolbarControl::BrushSet { set: set_a } && t.library_added));

    brush_library(&mut s, BrushLibraryAction::CommitRestoreBackup {
        manifest: Box::new(backup.clone()),
        mode: RestoreBackupMode::Replace,
    }).unwrap();
    assert!(s.tools.exists(local_extra), "Replace must preserve unmatched local own brushes");
    let kept_set = ResolvedLibrary::of(&s.tools).set_of(local_extra).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).set_label(&s.tools, kept_set, &loc).as_ref(), "Kept from before restore");

    let view = library_view(&s);
    let Some(BrushLibrarySheetView::RestoreTiles { rows, can_confirm, .. }) = view.sheet.as_ref() else {
        panic!("expected RestoreTiles sheet for removal-only diff");
    };
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].add && rows[0].checked && rows[0].set == set_a);
    assert!(*can_confirm);

    brush_library(&mut s, BrushLibraryAction::ToggleRestoreTile { set: set_a }).unwrap();
    let view = library_view(&s);
    let Some(BrushLibrarySheetView::RestoreTiles { rows, can_confirm, .. }) = view.sheet.as_ref() else { panic!() };
    assert!(!rows[0].checked && !*can_confirm);
    brush_library(&mut s, BrushLibraryAction::ToggleRestoreTile { set: set_a }).unwrap();
    let ws_before_tiles = s.workspace_history.current_revision_id().map(str::to_owned);
    let brush_step_before_tiles = s.brush_history.latest_step_id();
    brush_library(&mut s, BrushLibraryAction::ConfirmRestoreTiles { changes: vec![(set_a, false)] }).unwrap();
    assert!(!s.state.workspace.layout.panels.iter().flat_map(|p| p.tiles()).any(|t| t.control == crate::ToolbarControl::BrushSet { set: set_a } && t.library_added));
    assert_ne!(s.workspace_history.current_revision_id(), ws_before_tiles.as_deref(), "tile apply records one WorkspaceHistory step");
    assert_eq!(s.brush_history.latest_step_id(), brush_step_before_tiles, "tile apply stays separate from BrushWindowHistory");

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(ResolvedLibrary::of(&s.tools).tool_of_set(kept_set).is_none(), "one Undo removes the Kept set");
    assert!(s.tools.exists(local_extra), "one Undo restores local brush to its original set");

    let mut dup_brush = s.tools.brushes.get(&brush_a).unwrap().clone();
    dup_brush.name = "Dup UID".into();
    dup_brush.uid = Some(saved_uid);
    s.mutate_session(|m| {
        let id = m.tools.alloc_brush_id().unwrap();
        m.tools.brushes.insert(id, dup_brush);
    }).unwrap();
    let snapshot_before_refusal = s.tools.snapshot();
    for mode in [RestoreBackupMode::Merge, RestoreBackupMode::Replace] {
        let err = brush_library(&mut s, BrushLibraryAction::CommitRestoreBackup {
            manifest: Box::new(backup.clone()),
            mode,
        }).unwrap_err();
        assert_eq!(err, loc.text(MessageId::BRUSH_LIBRARY_AMBIGUOUS_UID).as_ref());
        assert_eq!(*s.tools, snapshot_before_refusal);
    }
    let mut dup_pack_brush = backup.brushes[0].clone();
    dup_pack_brush.set = None;
    let pack_with_dup = crate::brush_pack::BrushArchiveManifest {
        kind: crate::brush_pack::BrushArchiveKind::Pack,
        sets: Vec::new(),
        brushes: vec![dup_pack_brush],
        layouts: Default::default(), members: Default::default(), overrides: Vec::new(),
        pins: Vec::new(), hidden_sets: Vec::new(), hidden_brushes: Vec::new(), tiles: Vec::new(),
        ..backup
    };
    let pack_err = brush_library(&mut s, BrushLibraryAction::CommitImportPack {
        files: vec![crate::brush_pack::ImportPackFilePlan {
            source_name: "dup.capybrushes".into(),
            manifest: pack_with_dup,
            selected_brushes: vec![saved_uid],
            destination: crate::brush_pack::ImportFileDestination::ExistingSet { set: SetKey::Builtin(ToolGroup::Pen) },
        }],
    }).unwrap_err();
    assert_eq!(pack_err, loc.text(MessageId::BRUSH_LIBRARY_AMBIGUOUS_UID).as_ref());
    assert_eq!(*s.tools, snapshot_before_refusal);
}

#[test]
fn import_sheet_not_fitting_disables_import_until_unchecked_and_restore_button_matches_choice() {
    use crate::brush_pack::{
        BrushArchiveKind, BrushArchiveManifest, PackAsset, PackBrush, PortableBrushRef,
        RestoreBackupMode, StagedBrushBackup, StagedBrushImport, build_import_file_summary,
        canonical_asset_path,
    };
    use crate::paper_library::{BrushAssetCapacity, BrushAssetKind};
    use crate::{BrushLibraryAction, BrushLibrarySheetView, ResolvedLibrary};

    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::Paintbrush);
    let (tip_a, tip_b) = ("a".repeat(64), "b".repeat(64));
    let (uid_a, uid_b) = (PortableId::random(), PortableId::random());
    let pack = BrushArchiveManifest {
        kind: BrushArchiveKind::Pack,
        brushes: vec![
            PackBrush {
                uid: uid_a, base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush), name: "Brush A".into(),
                set: None, settings: Default::default(), colors: Default::default(), curves: Default::default(),
                tip: Some(crate::SavedBrushTip::Image { asset: layer_core::tip_masks::tip_asset_id(&tip_a) }),
                second_tip: None,
                texture: None, brush_type: None, meta: None,
            },
            PackBrush {
                uid: uid_b, base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush), name: "Brush B".into(),
                set: None, settings: Default::default(), colors: Default::default(), curves: Default::default(),
                tip: Some(crate::SavedBrushTip::Image { asset: layer_core::tip_masks::tip_asset_id(&tip_b) }),
                second_tip: None,
                texture: None, brush_type: None, meta: None,
            },
        ],
        assets: vec![
            PackAsset { kind: BrushAssetKind::Tip, id: tip_a.clone(), path: canonical_asset_path(BrushAssetKind::Tip, &tip_a), sha256: tip_a, bytes: 1024 },
            PackAsset { kind: BrushAssetKind::Tip, id: tip_b.clone(), path: canonical_asset_path(BrushAssetKind::Tip, &tip_b), sha256: tip_b, bytes: 1024 },
        ],
        ..BrushArchiveManifest::empty(BrushArchiveKind::Pack)
    };
    let resolved = ResolvedLibrary::of(&s.tools);
    let mut next_swatch = 0;
    let (summary, previews) = build_import_file_summary((7, &mut next_swatch), 0, "tight.capybrushes".into(), &pack, None, (&s.tools, &resolved, &loc));
    s.open_brush_import_sheet(StagedBrushImport {
        token: 7,
        files: vec![summary],
        capacity: BrushAssetCapacity { used_entries: 1023, max_entries: 1024, used_bytes: 0, max_bytes: 256 << 20 },
        mixed_other_files: false,
        preview_brushes: previews,
        preview_assets: Vec::new(),
    });
    let Some(BrushLibrarySheetView::Import { capacity_error, can_confirm, .. }) = library_view(&s).sheet else { panic!("expected Import") };
    assert!(!can_confirm);
    assert!(capacity_error.as_deref().is_some_and(|m| m.contains("1 more tip or texture")));
    assert!(brush_library(&mut s, BrushLibraryAction::ConfirmImportSheet).is_err());

    brush_library(&mut s, BrushLibraryAction::ToggleImportBrush { file_index: 0, uid: uid_b }).unwrap();
    let Some(BrushLibrarySheetView::Import { capacity_error, can_confirm, selected_count, .. }) = library_view(&s).sheet else { panic!("expected Import") };
    assert!(capacity_error.is_none());
    assert!(can_confirm);
    assert_eq!(selected_count, 1);

    s.open_brush_restore_sheet(StagedBrushBackup {
        token: 8, source_name: "backup.capybrushes".into(), asset_count: 0, asset_bytes: 0,
        capacity: BrushAssetCapacity { used_entries: 0, max_entries: 1024, used_bytes: 0, max_bytes: 256 << 20 },
        mixed_other_files: false,
    });
    let Some(BrushLibrarySheetView::RestoreBackup { confirm_label, .. }) = library_view(&s).sheet else { panic!("expected RestoreBackup") };
    assert_eq!(confirm_label.as_ref(), "Merge");
    brush_library(&mut s, BrushLibraryAction::SetRestoreBackupMode { mode: RestoreBackupMode::Replace }).unwrap();
    let Some(BrushLibrarySheetView::RestoreBackup { confirm_label, .. }) = library_view(&s).sheet else { panic!("expected RestoreBackup") };
    assert_eq!(confirm_label.as_ref(), "Replace");
}

#[test]
fn import_notes_and_abr_export_sheet_surface_loss_notes_and_emit_request() {
    use crate::brush_pack::{
        BrushArchiveKind, BrushArchiveManifest, BrushExportTarget, BrushLibraryHostRequest,
        PackBrush, PortableBrushRef, StagedBrushImport, build_import_file_summary,
    };
    use crate::paper_library::BrushAssetCapacity;
    use layer_core::authored::PortableId;

    let mut s = session(Platform::Gtk);
    let loc = Localizer::shared(UiLanguage::English);
    brush_library(&mut s, BrushLibraryAction::OpenLibrary).unwrap();

    let view = library_view(&s);
    let pencil_id = DefaultBrushPreset::Pencil as u32;
    let brush_id = view.brushes[0].id;
    let brush_menu = view.brush_menu(brush_id, &loc).expect("brush menu");
    let other_apps = brush_menu.sections.iter().flatten().find(|i| i.label == "Export for Other Apps").expect("Export for Other Apps submenu");
    let submenu_items: Vec<&str> = other_apps.sections.iter().flatten().map(|i| i.label.as_str()).collect();
    assert_eq!(submenu_items, vec!["Photoshop (.abr)…"]);

    let set_menu = view.set_menu(SetKey::Builtin(ToolGroup::Pen), &loc).expect("set menu");
    assert!(set_menu.sections.iter().flatten().any(|i| i.label == "Export for Other Apps"));

    let pack = BrushArchiveManifest {
        kind: BrushArchiveKind::Pack,
        brushes: vec![PackBrush {
            uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush), name: "Imported Ink".into(),
            set: None, settings: Default::default(), colors: Default::default(), curves: Default::default(),
            tip: None, second_tip: None, texture: None, brush_type: None, meta: None,
        }],
        ..BrushArchiveManifest::empty(BrushArchiveKind::Pack)
    };
    let resolved = ResolvedLibrary::of(&s.tools);
    let mut next_swatch = 0;
    let (summary, previews) = build_import_file_summary((11, &mut next_swatch), 0, "ink.abr".into(), &pack, None, (&s.tools, &resolved, &loc));
    let note = crate::brush_pack::BrushImportNote::AbrDualBrushFirstTipOnly;
    s.open_brush_import_sheet(StagedBrushImport {
        token: 11, files: vec![summary.with_notes(vec![note.clone()])],
        capacity: BrushAssetCapacity { used_entries: 0, max_entries: 1024, used_bytes: 0, max_bytes: 256 << 20 },
        mixed_other_files: false, preview_brushes: previews, preview_assets: Vec::new(),
    });
    let Some(BrushLibrarySheetView::Import { files, .. }) = library_view(&s).sheet else { panic!("expected Import") };
    assert_eq!(files[0].notes, vec![note.message(&loc)]);

    let target = BrushExportTarget::Brush { id: pencil_id };
    brush_library(&mut s, BrushLibraryAction::PromptExportAbr { target: target.clone() }).unwrap();
    let Some(BrushLibrarySheetView::ExportAbr { title, body, notes, confirm_label, .. }) = library_view(&s).sheet else { panic!("expected ExportAbr") };
    assert_eq!(title.as_ref(), "Export for Photoshop");
    assert_eq!(confirm_label.as_ref(), "Export");
    assert!(body.contains("aren't supported"));
    assert!(notes.iter().any(|n| n.contains("Dry media")));

    let before_requests = s.state().requests.len();
    brush_library(&mut s, BrushLibraryAction::ConfirmExportAbr { target: target.clone() }).unwrap();
    assert!(library_view(&s).sheet.is_none());
    assert_eq!(s.state().requests.len(), before_requests + 1);
    assert!(matches!(
        s.state().requests.last().map(|r| &r.kind),
        Some(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::ExportAbr { target: t } }) if *t == target
    ));
}

#[test]
fn swatch_preview_fits_scattered_imported_brush_inside_preview_lane() {
    use crate::brush_pack::{BrushArchiveKind, BrushArchiveManifest, PackBrush, PortableBrushRef, StagedBrushImport, build_import_file_summary};
    use crate::paper_library::BrushAssetCapacity;
    use layer_core::authored::PortableId;

    let mut s = session_with(StampRecorder::default(), Platform::Gtk);
    let loc = Localizer::shared(UiLanguage::English);
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenLibrary }).unwrap();

    let wash_settings = std::collections::BTreeMap::from([
        ("size".into(), 71.0),
        ("hardness".into(), 1.0),
        ("spacing".into(), 0.01),
        ("roundness".into(), 1.0),
        ("scatter_across".into(), 5.0),
        ("scatter_along".into(), 5.0),
        ("count".into(), 1.0),
        ("flow@pressure".into(), 1.0),
        ("overlap".into(), layer_core::BrushAccumulation::Flow as u8 as f32),
    ]);
    let pack = BrushArchiveManifest {
        kind: BrushArchiveKind::Pack,
        brushes: vec![PackBrush {
            uid: PortableId::random(),
            base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
            name: "Watercolor Wash".into(),
            set: None,
            settings: wash_settings,
            colors: Default::default(),
            curves: Default::default(),
            tip: Some(crate::SavedBrushTip::Round),
            second_tip: None,
            texture: None,
            brush_type: None,
            meta: None,
        }],
        ..BrushArchiveManifest::empty(BrushArchiveKind::Pack)
    };
    let resolved = ResolvedLibrary::of(&s.tools);
    let mut next_swatch = 0;
    let (summary, previews) = build_import_file_summary((21, &mut next_swatch), 0, "photoshop-brushes.abr".into(), &pack, None, (&s.tools, &resolved, &loc));
    let swatch_id = summary.brushes[0].swatch_id;
    s.open_brush_import_sheet(StagedBrushImport {
        token: 21,
        files: vec![summary],
        capacity: BrushAssetCapacity { used_entries: 0, max_entries: 1024, used_bytes: 0, max_bytes: 256 << 20 },
        mixed_other_files: false,
        preview_brushes: previews,
        preview_assets: Vec::new(),
    });
    assert!(s.brush_swatch(swatch_id, None).unwrap().is_none());
    let (_, req) = s.renderer_mut().requests.last().cloned().expect("swatch request");
    assert_eq!(req.size, crate::SWATCH_FRAME);
    assert!(!req.dabs.is_empty() && req.dabs.len() <= layer_render::MAX_BRUSH_PAD_DABS);
    let swept = req.dabs.iter().fold(layer_core::Rect::EMPTY, |r, d| r.union(d.bounds()));
    assert!(swept.min.x >= 0.0 && swept.max.x <= crate::SWATCH_FRAME[0] as f32, "horizontal overflow: {swept:?}");
    assert!(swept.min.y >= 0.0 && swept.max.y <= 76.0, "vertical overflow: {swept:?}");
    assert!(swept.max.x >= 340.0, "stroke truncated early: {swept:?}");
    let caption_zone_max_y = req.dabs.iter()
        .filter(|d| (240.0..=340.0).contains(&d.center.x))
        .fold(0.0_f32, |m, d| m.max(d.bounds().max.y));
    assert!(caption_zone_max_y <= 56.0, "caption zone obscured: max_y={caption_zone_max_y}");
}
