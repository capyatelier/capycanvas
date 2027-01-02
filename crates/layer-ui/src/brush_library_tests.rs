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

fn put_set_first(s: &mut UiSession<Recorder>, set: SetKey) {
    let before = ResolvedLibrary::of(&s.tools).all_sets().first().copied();
    brush_library(s, BrushLibraryAction::MoveSets { sets: vec![set], library: crate::LibraryKey::Main, before }).unwrap();
}

#[test]
fn set_key_serde_and_resolved_library_enforces_invariants_without_mutating() {
    use crate::{ResolvedLibrary, SetKey};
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

    let set_a = mem.new_set(Tool::Brush, crate::LibraryKey::Main, &english).unwrap();
    let set_b = mem.new_set(Tool::Pen, crate::LibraryKey::Main, &english).unwrap();
    mem.members.insert(set_a, vec![gpen, eraser, 99_999_999, own]);
    mem.members.insert(set_b, vec![gpen, own]);
    mem.set_order = vec![set_a, SetKey::Builtin(ToolGroup::Eraser), SetKey::Own(999)];
    let before = mem.clone();

    let resolved = ResolvedLibrary::of(&mem);
    assert_eq!(mem, before);

    assert_eq!(resolved.set_of(gpen), Some(set_a));
    assert_eq!(resolved.set_of(own), Some(set_a));
    assert_eq!(resolved.set_of(eraser), Some(set_a));
    assert!(resolved.brushes_of(set_b).is_empty());
    assert!(resolved.sets_of(Tool::Pen).contains(&set_b));
    assert!(!resolved.brushes_of(set_a).contains(&99_999_999));
    assert!(resolved.sets_of(Tool::Eraser).contains(&set_a));
    assert!(!resolved.sets_of(Tool::Eraser).contains(&SetKey::Own(999)));
}

#[test]
fn the_side_list_keeps_recent_first_and_steps_stop_at_the_ends() {
    use crate::{BrushLibraryAction, LibrarySideRow, RowSteps};
    let ends = |lib: &crate::BrushLibraryView| lib.sets.iter().map(|set| (set.movable, set.steps)).collect::<Vec<_>>();
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let lib = library_view(&s);
    let count = lib.sets.len();
    let sets = |range: std::ops::Range<usize>| range.map(LibrarySideRow::Set);
    assert_eq!(lib.rows, [LibrarySideRow::Recent].into_iter().chain(sets(0..count)).collect::<Vec<_>>());
    assert_eq!(ends(&lib), (0..count).map(|index| (true, RowSteps { up: index > 0, down: index + 1 < count })).collect::<Vec<_>>());
    let last = lib.brushes.len() - 1;
    assert_eq!(lib.brushes.iter().map(|row| row.steps).collect::<Vec<_>>(), (0..=last).map(|index| RowSteps { up: index > 0, down: index < last }).collect::<Vec<_>>());
    brush_library(&mut s, BrushLibraryAction::SelectRecent).unwrap();
    assert!(library_view(&s).brushes.iter().all(|row| row.steps == RowSteps::default()));
}

#[test]
fn moving_brushes_across_sets_keeps_identity_tool_and_settings() {
    use crate::{BrushLibraryAction, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::Bright);
    let bright = DefaultBrushPreset::Bright as u32;
    let eraser = DefaultBrushPreset::Eraser as u32;
    let edited_spacing = spacing(&s) * 2.0;
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: edited_spacing }).unwrap();

    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [bright].into(),
        destination: SetKey::Builtin(ToolGroup::Pen),
        index: None,
    }).unwrap();
    assert_eq!(s.state.brush.preset, bright);
    assert_eq!(s.state.brush.base, bright);
    assert_eq!(s.state.brush.tool, Tool::Brush);
    assert!((spacing(&s) - edited_spacing).abs() < 1e-4);

    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [eraser].into(),
        destination: SetKey::Builtin(ToolGroup::Pen),
        index: None,
    }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: eraser }).unwrap();
    assert_eq!(s.state.brush.tool, Tool::Eraser);

    s.dispatch(UiAction::SelectBrush { id: bright }).unwrap();
    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(EditingState::restore(&saved, &Localizer::shared(UiLanguage::English))).unwrap();
    assert_eq!(restored.state.brush.preset, bright);
    assert_eq!(restored.state.brush.tool, Tool::Brush);
    assert!((spacing(&restored) - edited_spacing).abs() < 1e-4);

    let clone = DefaultBrushPreset::CloneStamp as u32;
    let heal = DefaultBrushPreset::HealingBrush as u32;
    let spot = DefaultBrushPreset::SpotHealingBrush as u32;
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Clone }).unwrap();
    let retouch_own = ResolvedLibrary::of(&s.tools).sets_of(Tool::Clone).iter().copied().find(|k| k.is_own()).unwrap();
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
fn delete_set_and_batch_ops_undo_in_exact_order() {
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary, SetKey};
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

    assert!(delete_set(&mut s, SetKey::Builtin(ToolGroup::Pen)).is_err());

    delete_set(&mut s, set_one).unwrap();
    assert!(!s.tools.brushes.contains_key(&own_a));
    assert_eq!(ResolvedLibrary::of(&s.tools).set_of(gpen), Some(SetKey::Builtin(ToolGroup::Pen)));
    assert!(!ResolvedLibrary::of(&s.tools).all_sets().contains(&set_one));

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(s.tools.next_deletion > before_delete.next_deletion);
    assert!(s.tools.deleted.is_empty());
    assert!(s.tools.deletion_epochs.is_empty());
    assert_eq!(s.tools.brushes, before_delete.brushes);
    assert_eq!(s.tools.sets, before_delete.sets);
    assert_eq!(s.tools.members, before_delete.members);
    assert_eq!(ResolvedLibrary::of(&s.tools).sets_of(Tool::Pen), ResolvedLibrary::of(&before_delete).sets_of(Tool::Pen));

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
fn a_kept_name_is_no_step_so_undo_takes_back_the_copy_or_the_new_set() {
    use crate::{BrushLibraryAction, BrushSettingsAction};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);

    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    let name = s.tools.label(copy, &s.state.localization).unwrap().to_string();
    brush_settings(&mut s, BrushSettingsAction::Rename { id: copy, name: format!(" {name} ") }).unwrap();
    assert!(!s.state.brush_settings.as_ref().unwrap().naming);
    brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(!s.tools.exists(copy));

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let row = library_view(&s).sets.iter().find(|r| r.own).unwrap().clone();
    brush_library(&mut s, BrushLibraryAction::RenameSet { set: row.key, name: row.label.to_string() }).unwrap();
    assert!(library_view(&s).renaming.is_none());
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(library_view(&s).sets.iter().all(|r| !r.own));
}

#[test]
fn recent_favorites_and_command_search_follow_library_rules() {
    use crate::{BrushLibraryAction, BrushSettingsAction, CommandSearchAction, MAX_RECENT_BRUSHES};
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
}

#[test]
fn saved_pins_keep_a_retired_brush_until_it_is_unpinned() {
    use crate::{BrushLibraryAction, BrushSetFamily, BrushSettingsAction, ResolvedLibrary};
    let english = Localizer::shared(UiLanguage::English);
    let pencil = DefaultBrushPreset::Pencil as u32;
    let retired: Vec<u32> = DefaultBrushPreset::ALL.into_iter().map(|preset| preset as u32).filter(|&id| tools::is_retired(id)).collect();
    let pins: Vec<u32> = [pencil].into_iter().chain(retired.iter().copied()).collect();
    let saved = serde_json::json!({ "version": 4, "preset": pencil, "tools": { "recent": [pencil], "pins": pins } }).to_string();
    let mut s = session(Platform::Gtk);
    s.restore_editing(EditingState::restore(&saved, &english)).unwrap();
    let erasers = ResolvedLibrary::of(&s.tools).recent_brushes_in(&s.tools, Some(BrushSetFamily::Eraser));
    assert_eq!(erasers.into_iter().filter(|&(_, pinned)| pinned).map(|(id, _)| id).collect::<Vec<_>>(),
        pins.iter().copied().filter(|&id| s.tools.can_erase(id)).collect::<Vec<_>>());

    for id in retired {
        s.dispatch(UiAction::SelectBrush { id }).unwrap();
        brush_library(&mut s, BrushLibraryAction::OpenLibrary).unwrap();
        brush_library(&mut s, BrushLibraryAction::SelectRecent).unwrap();
        let shown = |s: &UiSession<Recorder>| library_view(s).brushes.into_iter().find(|row| row.id == id);
        let row = shown(&s).unwrap_or_else(|| panic!("{id} left Pinned"));
        assert!(row.pinned && row.active, "{id}");
        assert_eq!(row.swipe_actions.iter().map(|action| action.id).collect::<Vec<_>>(), ["unpin"]);
        let menu = serde_json::to_string(&library_view(&s).brush_menu(id, &english).unwrap()).unwrap();
        assert!(menu.contains("unpin_brush") && !menu.contains("show_in_library") && !menu.contains("move_brushes"), "{menu}");

        brush_library(&mut s, BrushLibraryAction::UnpinBrush { id }).unwrap();
        assert!(shown(&s).is_none());
        brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
        assert_eq!(s.tools.pins, pins);
        assert!(shown(&s).is_some());
    }
    let reopened = EditingState::restore(&serde_json::to_string(&s.editing_state()).unwrap(), &english);
    assert_eq!(reopened.tools.pins, pins);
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
    assert!(s.state.brush_settings.as_ref().unwrap().can_undo);

    assert!(key(&mut s, "z", true, false));
    assert!(s.tools.sets.is_empty());
    assert!(s.layer_interaction.tool.selection_tool().is_some());

    assert!(key(&mut s, "z", true, true));
    assert_eq!(s.tools.sets.len(), 1);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
    paint(&mut s, &mut 0);
    assert_eq!(s.engine.undo_len(), 2);

    assert!(key(&mut s, "z", true, false));
    assert_eq!((s.tools.sets.len(), s.engine.undo_len()), (1, 1));
}

#[test]
fn own_brushes_work_in_toolbars_slots_and_bubbles() {
    use crate::{BrushLibraryAction, BrushSettingsAction, BubbleGrab, SetKey};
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
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Drag { grab, phase: ContactPhase::Down, position: [500.0, 400.0], viewport: [1200.0, 900.0], velocity: None, drop_under: crate::DropSurface::Canvas } }).unwrap();
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Drag { grab, phase: ContactPhase::Up, position: [500.0, 400.0], viewport: [1200.0, 900.0], velocity: None, drop_under: crate::DropSurface::Canvas } }).unwrap();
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

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let set_one = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    let (_, empty_tooltip) = crate::customization::tile_copy(&s.state, ToolbarControl::BrushSet { set: set_one });
    assert!(empty_tooltip.contains("opens Pen"), "{empty_tooltip}");
    s.dispatch(UiAction::SelectLibrarySet { set: set_one }).unwrap();
    assert_eq!(s.tools.set_of(s.state.brush.preset), Some(SetKey::Builtin(ToolGroup::Pen)));
    assert!(s.state.notice.as_ref().is_some_and(|n| n.text.contains("opens Pen")));
}

#[test]
fn lenient_restore_preserves_valid_library_entries_and_drops_malformed_siblings() {
    use crate::ResolvedLibrary;
    let english = Localizer::shared(UiLanguage::English);
    let mut editing = EditingState::default();
    let gpen = DefaultBrushPreset::GPen as u32;
    let own = editing.tools.duplicate(gpen, &english).unwrap();
    let own_set = editing.tools.new_set(Tool::Pen, crate::LibraryKey::Main, &english).unwrap();
    editing.tools.move_brushes(&[own], own_set, None, &english).unwrap();
    editing.tools.set_pin(own, true).unwrap();
    editing.tools.record_recent(own);

    let mut value = serde_json::to_value(&editing).unwrap();
    value["tools"]["sets"]["bad_key"] = serde_json::json!("broken");
    value["tools"]["sets"]["99"] = serde_json::json!("not_an_object");
    value["tools"]["layouts"] = serde_json::json!({"pen": ["builtin:pen", "bad:key", 42, "own:1"]});
    value["tools"]["members"]["own:1"] = serde_json::json!([own, "not_a_num"]);
    value["tools"]["hidden_sets"] = serde_json::json!(["builtin:pastel", "bad:set"]);
    value["tools"]["hidden_brushes"] = serde_json::json!([gpen, "bad_id"]);
    value["tools"]["pins"] = serde_json::json!([own, "bad_pin"]);
    value["tools"]["recent"] = serde_json::json!([own, "bad_recent"]);
    value["tools"]["preview_size"] = serde_json::json!("large");
    value["tools"]["brushes"][own.to_string()]["uid"] = serde_json::json!("not-a-uuid");
    value["tools"]["brushes"][own.to_string()]["meta"] = serde_json::json!("not-meta");

    let restored = EditingState::restore(&value.to_string(), &english);
    assert_eq!(restored.tools.brushes[&own].uid, None);
    assert!(restored.tools.brushes[&own].meta.is_none());
    assert!(restored.tools.sets.contains_key(&1));
    assert_eq!(restored.tools.sets.len(), 1);
    assert_eq!(ResolvedLibrary::of(&restored.tools).set_of(own), Some(own_set));
    assert_eq!(restored.tools.pins, vec![own]);
    assert_eq!(restored.tools.recent, vec![own]);
}

#[test]
fn resolved_library_appends_new_builtins_places_unlisted_own_and_checks_moves() {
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

    let texture = SetKey::Builtin(ToolGroup::Texture);
    mem.set_order = resolved.all_sets.iter().rev().copied().filter(|&set| set != texture).collect();
    let resolved = ResolvedLibrary::of(&mem);
    assert_eq!(resolved.all_sets, [&mem.set_order[..], &[texture]].concat());
    assert_eq!(resolved.brushes_of(SetKey::Builtin(ToolGroup::Pen)), pen_brushes);
    assert!(resolved.brushes_of(texture).iter().copied().eq(tools::group_presets(ToolGroup::Texture)));

    let own_copy = mem.duplicate(pen_defaults[1], &english).unwrap();
    mem.members.remove(&SetKey::Builtin(ToolGroup::Pen));
    let resolved = ResolvedLibrary::of(&mem);
    let pen_brushes = resolved.brushes_of(SetKey::Builtin(ToolGroup::Pen));
    let orig_pos = pen_brushes.iter().position(|&id| id == pen_defaults[1]).unwrap();
    assert_eq!(pen_brushes[orig_pos + 1], own_copy);

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let pen_own = library_view(&s).sets.iter().find(|r| r.own).unwrap().key;
    brush_library(&mut s, BrushLibraryAction::RenameSet { set: pen_own, name: "Shared Set".into() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Brush }).unwrap();
    let brush_own = library_view(&s).sets.iter().rev().find(|r| r.own).unwrap().key;
    assert!(brush_library(&mut s, BrushLibraryAction::RenameSet { set: brush_own, name: "Shared Set".into() }).is_err());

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
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [dup_a, dup_b].into(), destination: SetKey::Builtin(ToolGroup::Pen), index: None }).unwrap();
    assert_eq!([dup_a, dup_b].map(|id| s.tools.brushes[&id].name.as_str()), ["Twin", "Twin 2"]);
}

#[test]
fn entry_points_handle_deletion_fallback_and_all_search_commands() {
    use crate::{BrushLibraryAction, BrushMenuAction, BrushSettingsAction, BubbleGrab, CommandSearchAction};
    let mut s = open_brush_library(DefaultBrushPreset::SprayCan);
    s.set_viewport([1200.0, 900.0], [1200, 900]).unwrap();
    let spray = DefaultBrushPreset::SprayCan as u32;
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
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Drag { grab, phase: ContactPhase::Down, position: [500.0, 400.0], viewport: [1200.0, 900.0], velocity: None, drop_under: crate::DropSurface::Canvas } }).unwrap();
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::Drag { grab, phase: ContactPhase::Up, position: [500.0, 400.0], viewport: [1200.0, 900.0], velocity: None, drop_under: crate::DropSurface::Canvas } }).unwrap();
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

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Eraser }).unwrap();
    let eraser_own = ResolvedLibrary::of(&s.tools).sets_of(Tool::Eraser).iter().copied().find(|k| k.is_own()).unwrap();
    brush_library(&mut s, BrushLibraryAction::RenameSet { set: eraser_own, name: "Clean Rubber".into() }).unwrap();
    assert_eq!(
        BubbleGrab::for_choice(&UiAction::SelectLibrarySet { set: eraser_own }),
        Some(BubbleGrab::Variant { variant: ToolVariant::BrushSet { set: eraser_own } }),
    );
    s.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    for query in ["Clean Rubber", "Brushes", "New Brush Set", "Import Brushes", "Export Brush Set"] {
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
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Down, point: [100.0, 50.0], extent: [200.0, 200.0], pick_radius: None, contact: None },
    }).unwrap();
    let pixels = vec![180u8; 16 * 16];
    let tip_id = layer_core::tip_masks::tip_identity(16, 16, &pixels);
    let entry = crate::paper_library::PaperEntry { id: tip_id.clone(), name: "DelayedTip".into(), bytes: 256, preview: layer_core::tip_masks::tip_preview_pixels(16, 16, &pixels).into() };
    curve_s.tip_imported(Some(tip_req), vec![entry], &tip_id, (layer_core::tip_masks::PictureKind::Gray, 16, 16, pixels.into())).unwrap();
    curve_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Cancel, point: [100.0, 50.0], extent: [200.0, 200.0], pick_radius: None, contact: None },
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

    let mut jp = open_brush_library(DefaultBrushPreset::GPen);
    jp.set_localization(Localizer::shared(UiLanguage::Japanese));
    brush_library(&mut jp, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    brush_library(&mut jp, BrushLibraryAction::PinBrush { id: gpen }).unwrap();
    let jp_view = library_view(&jp);
    assert!(jp_view.sets.iter().all(|r| !r.accessible_name.contains("brush set in")));
    assert!(jp_view.brushes.iter().all(|r| !r.accessible_name.contains(" of ")));
    brush_library(&mut jp, BrushLibraryAction::OpenBrush { id: gpen }).unwrap();
    let jp_bs = jp.state.brush_settings.as_ref().unwrap();
    assert!(!jp_bs.undo_tooltip.contains("Favorite "), "{}", jp_bs.undo_tooltip);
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
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Down, point: [100.0, 40.0], extent: [200.0, 200.0], pick_radius: None, contact: None },
    }).unwrap();
    cancel_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Move, point: [110.0, 30.0], extent: [200.0, 200.0], pick_radius: None, contact: None },
    }).unwrap();
    assert_eq!(cancel_s.tools.curve_points(spray, crate::PenInput::Pressure.into()).unwrap(), before_curve);
    let (tip_id, entry, pixels) = make_tip(170);
    cancel_s.tip_imported(Some(tip_req), vec![entry], &tip_id, (layer_core::tip_masks::PictureKind::Gray, 16, 16, pixels.into())).unwrap();
    cancel_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Cancel, point: [110.0, 30.0], extent: [200.0, 200.0], pick_radius: None, contact: None },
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
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Down, point: [100.0, 40.0], extent: [200.0, 200.0], pick_radius: None, contact: None },
    }).unwrap();
    release_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Move, point: [110.0, 30.0], extent: [200.0, 200.0], pick_radius: None, contact: None },
    }).unwrap();
    let (tip_id, entry, pixels) = make_tip(190);
    release_s.tip_imported(Some(tip_req), vec![entry], &tip_id, (layer_core::tip_masks::PictureKind::Gray, 16, 16, pixels.into())).unwrap();
    release_s.dispatch(UiAction::CurveEditor {
        target: crate::CurveEditorTarget::BrushInput { key: crate::PenInput::Pressure.into() },
        action: crate::CurveEditorAction::Contact { epoch, phase: ContactPhase::Up, point: [110.0, 30.0], extent: [200.0, 200.0], pick_radius: None, contact: None },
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
    let mut s = open_brush_library(DefaultBrushPreset::Bright);
    let bright = DefaultBrushPreset::Bright as u32;
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own = s.state.brush.preset;
    brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Brush }).unwrap();
    let own_set = ResolvedLibrary::of(&s.tools).sets_of(Tool::Brush).iter().copied().find(|k| k.is_own()).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [own].into(), destination: own_set, index: None }).unwrap();
    put_set_first(&mut s, own_set);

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
    parked.dispatch(UiAction::SelectBrush { id: bright }).unwrap();
    let pull_before = parked.engine.brush().wet_mix.pull;
    s.dispatch(UiAction::SelectBrush { id: bright }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "pull".into(), value: pull_before - 0.4 }).unwrap();
    let pull_after = s.engine.brush().wet_mix.pull;
    assert!((pull_after - pull_before).abs() > 0.1);
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [bright].into(),
        destination: SetKey::Builtin(ToolGroup::Pen),
        index: None,
    }).unwrap();
    parked.inherit_window_state(&s).unwrap();
    assert!((parked.engine.brush().wet_mix.pull - pull_after).abs() < 1e-4);
    assert_eq!(parked.state.brush.tool, Tool::Brush);
}

#[test]
fn independent_field_undo_pin_neighbors_rename_uid_and_slot_create_undo_work_locally() {
    use crate::{BrushLibraryAction, BrushSettingsAction, ToolSlotId, ToolVariant};
    let gpen = DefaultBrushPreset::GPen as u32;
    let monoline = DefaultBrushPreset::Monoline as u32;
    let spray = DefaultBrushPreset::Spray as u32;
    let pencil = DefaultBrushPreset::Pencil as u32;
    let mut s = open_brush_library(DefaultBrushPreset::Spray);
    let opacity = s.engine.brush().opacity;

    s.dispatch(UiAction::SetToolSetting { id: "opacity".into(), value: 0.22 }).unwrap();
    let mut remote = s.editing_state();
    remote.tools.set_override(spray, "spacing", 0.77, &Localizer::shared(UiLanguage::English)).unwrap();
    s.apply_external_editing_state(remote).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!((s.engine.brush().opacity - opacity).abs() < 1e-3);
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
    let uid = s.tools.own_brush_uid(copy).unwrap();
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
fn delete_own_brush_undo_restores_working_values_and_survives_reload() {
    use crate::BrushSettingsAction;
    let loc = Localizer::shared(UiLanguage::English);

    let mut s = open_brush_library(DefaultBrushPreset::Charcoal);
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 72.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.42 }).unwrap();
    assert!((s.state.brush.diameter - 72.0).abs() < 1e-3);
    assert!((s.engine.configured_brush().flow - 0.42).abs() < 1e-3);

    brush_settings(&mut s, BrushSettingsAction::Delete).unwrap();
    assert!(!s.tools.exists(copy));
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.state.brush.preset, copy);
    assert!((s.state.brush.diameter - 72.0).abs() < 1e-3);
    assert!((s.engine.configured_brush().flow - 0.42).abs() < 1e-3);

    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut reloaded = session(Platform::Gtk);
    reloaded.restore_editing(EditingState::restore(&saved, &loc)).unwrap();
    assert_eq!(reloaded.state.brush.preset, copy);
    assert!((reloaded.state.brush.diameter - 72.0).abs() < 1e-3);
    assert!((reloaded.engine.configured_brush().flow - 0.42).abs() < 1e-3);

    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 80.0 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Redo).unwrap();
    assert!(!s.tools.exists(copy));
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!((s.state.brush.diameter - 72.0).abs() < 1e-3);

    let mut liq = open_brush_library(DefaultBrushPreset::LiquifyPush);
    brush_settings(&mut liq, BrushSettingsAction::Duplicate).unwrap();
    let liq_copy = liq.state.brush.preset;
    liq.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 84.0 }).unwrap();
    liq.dispatch(UiAction::SetToolSetting { id: "strength".into(), value: 0.65 }).unwrap();
    brush_settings(&mut liq, BrushSettingsAction::Delete).unwrap();
    brush_settings(&mut liq, BrushSettingsAction::Undo).unwrap();
    assert_eq!(liq.state.brush.preset, liq_copy);
    assert!((liq.state.brush.diameter - 84.0).abs() < 1e-3);
    assert!((liq.engine.configured_brush().deform.strength - 0.65).abs() < 1e-3);

    let mut wc = open_brush_library(DefaultBrushPreset::WatercolorWash);
    brush_settings(&mut wc, BrushSettingsAction::Duplicate).unwrap();
    let wc_copy = wc.state.brush.preset;
    wc.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 64.0 }).unwrap();
    wc.dispatch(UiAction::SetToolSetting { id: "watercolor_strength".into(), value: 0.55 }).unwrap();
    let expected_paint = wc.engine.configured_brush().wet_mix.amount_of_paint;
    brush_settings(&mut wc, BrushSettingsAction::Delete).unwrap();
    brush_settings(&mut wc, BrushSettingsAction::Undo).unwrap();
    assert_eq!(wc.state.brush.preset, wc_copy);
    assert!((wc.state.brush.diameter - 64.0).abs() < 1e-3);
    assert!((wc.engine.configured_brush().wet_mix.amount_of_paint - expected_paint).abs() < 1e-4);
}

#[test]
fn editing_or_updating_own_brush_then_changing_size_keeps_new_size_on_undo() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_library(DefaultBrushPreset::Charcoal);
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    let initial_grain = s.engine.configured_brush().grain.as_ref().unwrap().depth;

    s.dispatch(UiAction::SetToolSetting { id: "grain_depth".into(), value: 0.45 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 92.0 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.state.brush.preset, copy);
    assert!((s.engine.configured_brush().grain.as_ref().unwrap().depth - initial_grain).abs() < 1e-4);
    assert!((s.state.brush.diameter - 92.0).abs() < 1e-3);

    s.dispatch(UiAction::SetToolSetting { id: "grain_depth".into(), value: 0.52 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::UpdateDefault).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 108.0 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.state.brush.preset, copy);
    assert!((s.engine.configured_brush().grain.as_ref().unwrap().depth - 0.52).abs() < 1e-4);
    assert!((s.state.brush.diameter - 108.0).abs() < 1e-3);
    assert!(s.tools.has_changes(copy));

    brush_settings(&mut s, BrushSettingsAction::ResetAll).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 116.0 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.state.brush.preset, copy);
    assert!((s.engine.configured_brush().grain.as_ref().unwrap().depth - 0.52).abs() < 1e-4);
    assert!((s.state.brush.diameter - 116.0).abs() < 1e-3);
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
    assert!(ResolvedLibrary::of(&s.tools).all_sets().contains(&own_set));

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
    assert!(!ResolvedLibrary::of(&s.tools).all_sets().contains(&local_set));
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
    let big_set = big.new_set(Tool::Brush, crate::LibraryKey::Main, &loc).unwrap();
    let count = 10_000usize;
    let mut members = Vec::with_capacity(count);
    for i in 0..count {
        let id = tools::OWN_BRUSH_FIRST + i as u32;
        big.brushes.insert(id, crate::OwnBrush {
            base: DefaultBrushPreset::Paintbrush as u32,
            name: format!("B{i}"),
            ..Default::default()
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
        family: None,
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
fn delete_brush_undo_restores_custom_set_placement_and_pins() {
    use crate::{BrushLibraryAction, BrushMenuAction, BrushSettingsAction, ResolvedLibrary};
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

    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [own_a].into(), destination: own_set, index: Some(0) }).unwrap();
    brush_library(&mut s, BrushLibraryAction::PinBrush { id: own_a }).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(own_set), &[own_a, monoline]);
    assert!(s.tools.pins.contains(&own_a));

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Menu { id: own_a, action: BrushMenuAction::Delete } }).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(own_set), &[monoline]);
    assert!(!s.tools.pins.contains(&own_a));

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(own_set), &[own_a, monoline]);
    assert!(s.tools.pins.contains(&own_a));
}

#[test]
fn moving_thousands_of_brushes_shares_one_list_of_ids_between_all_sets() {
    use crate::BrushLibraryAction;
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
                ..Default::default()
            });
            ids.push(id);
        }
        m.tools.members.insert(own_set, ids.clone());
    }).unwrap();
    s.refresh_tools();
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: own_set }).unwrap();

    assert_eq!(library_view(&s).brushes.len(), count);
    let started = std::time::Instant::now();
    brush_library(&mut s, BrushLibraryAction::OpenSetList { purpose: crate::SetListPurpose::MoveBrushes { ids: ids.into() } }).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_millis(1000), "the set list took {:?}", started.elapsed());
    let list = s.state.set_list.clone().unwrap();
    let ptrs: Vec<*const u32> = list.rows.iter().filter_map(|row| match row.action.as_ref() {
        Some(UiAction::BrushLibrary { action: BrushLibraryAction::MoveBrushes { ids, .. } }) => Some(ids.as_ptr()),
        _ => None,
    }).collect();
    assert!(ptrs.len() >= 2);
    assert!(ptrs.windows(2).all(|w| w[0] == w[1]), "the rows must share one list of ids");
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
fn a_picture_loaded_for_another_brush_leaves_the_library_and_selected_brush_alone() {
    let mut s = open_brush_library(DefaultBrushPreset::Paintbrush);
    let rows = |s: &UiSession<Recorder>| std::sync::Arc::as_ptr(s.state.brush_settings.as_ref().unwrap().library.as_ref().unwrap());
    let before = rows(&s);
    let pixels: std::sync::Arc<[u8]> = vec![180; 256].into();
    let tip = layer_core::tip_masks::tip_identity(16, 16, &pixels);
    let change = s.tip_loaded(&tip, 16, 16, pixels).unwrap();
    assert_eq!(change.regions & crate::regions::SETTINGS, 0);
    let paper = gray_texture_source(77);
    let id = crate::paper_library::paper_identity(&paper).unwrap();
    let mask = crate::paper_library::texture_mask(&paper);
    let change = s.paper_loaded(&id, paper, mask).unwrap();
    assert_eq!(change.regions & (crate::regions::SETTINGS | crate::regions::DOCUMENT), 0);
    assert_eq!(rows(&s), before);
    assert!(s.papers.tip_pixels(&tip).is_some() && s.papers.texture_pixels(&id).is_some());
}

#[test]
fn pack_import_creates_independent_copy_keeps_mixed_sets_and_undoes_cleanly() {
    use crate::brush_pack::{
        BrushArchiveKind, BrushArchiveManifest, BrushExportTarget, BrushLibraryHostRequest,
        ImportPackFilePlan, PackBrush, PortableBrushRef,
    };
    use crate::{
        BrushLibraryAction, BrushMeta, BrushSettingsAction, HostRequestKind, NoticeActionId,
        ResolvedLibrary,
    };

    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let orig = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: orig, name: "Original Ink".into() }).unwrap();
    let orig_uid = s.tools.own_brush_uid(orig).unwrap();

    brush_library(&mut s, BrushLibraryAction::RequestExport {
        target: BrushExportTarget::Brush { id: orig },
    }).unwrap();
    assert_eq!(s.tools.own_brush_uid(orig), Some(orig_uid));
    assert!(s.state.requests.iter().any(|r| matches!(
        &r.kind,
        HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::Export { target: BrushExportTarget::Brush { id } } } if *id == orig
    )));

    let pack = s.tools.capture_brush_pack(&BrushExportTarget::Brush { id: orig }, &loc).unwrap();
    assert!(pack.library.is_none());
    assert_eq!(pack.brushes.len(), 1);
    assert_eq!(pack.brushes[0].recipe.id(), Some(orig_uid));

    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 42.0 }).unwrap();
    let edited_diameter = s.tools.brush(orig).unwrap().diameter;

    brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();
    brush_library(&mut s, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan {
            source_name: "inks.capybrushes".into(),
            pack: pack.clone(),
            notes: Vec::new(),
        }],
        skipped: Vec::new(),
    }).unwrap();

    let imported_set = library_view(&s).active_set().expect("import selects created set");
    assert_eq!(ResolvedLibrary::of(&s.tools).set_label(&s.tools, imported_set, &loc).as_ref(), "Original Ink");
    let imported_brushes = ResolvedLibrary::of(&s.tools).brushes_of(imported_set).to_vec();
    assert_eq!(imported_brushes.len(), 1);
    let imported_id = imported_brushes[0];
    assert_ne!(imported_id, orig, "pack import must create an independent brush");
    assert_ne!(s.tools.own_brush_uid(imported_id), Some(orig_uid), "pack import must mint a fresh UID");
    let imported_meta = s.tools.brushes.get(&imported_id).unwrap().meta.as_ref().unwrap();
    assert_eq!(imported_meta.source_uid, Some(orig_uid));
    assert_eq!(imported_meta.source_file.as_deref(), Some("inks.capybrushes"));
    assert_eq!(s.tools.brush(orig).unwrap().diameter, edited_diameter, "edited original must stay untouched");

    let notice = s.state.notice.clone().expect("import raises notice");
    assert_eq!(notice.actions.iter().map(|a| a.id).collect::<Vec<_>>(), [NoticeActionId::Undo], "the import is in view");

    brush_library(&mut s, BrushLibraryAction::OpenBrush { id: imported_id }).unwrap();
    let about = &s.state.brush_settings.as_ref().unwrap().about;
    assert!(about.iter().any(|f| f.value == "inks.capybrushes"), "metadata should show in Brush Settings");
    brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(!s.tools.exists(imported_id), "one Undo removes imported brush");
    assert!(!ResolvedLibrary::of(&s.tools).all_sets().contains(&imported_set), "one Undo removes imported set");

    let draw_uid = PortableId::random();
    let erase_uid = PortableId::random();
    let mixed_pack = BrushArchiveManifest {
        name: Some("Mixed".into()),
        brushes: vec![
            PackBrush {
                uid: draw_uid,
                base: PortableBrushRef::Builtin(DefaultBrushPreset::GPen),
                name: "Pack GPen".into(),
                set: None,
                settings: Default::default(), colors: Default::default(), curves: Default::default(),
                tip: None, second_tip: None, texture: None, brush_type: None, options: None,
                meta: Some(BrushMeta { maker: Some("Momo".into()), ..Default::default() }),
            },
            PackBrush {
                uid: erase_uid,
                base: PortableBrushRef::Builtin(tools::preset(Tool::Eraser.default_preset()).unwrap()),
                name: "Pack Eraser".into(),
                set: None,
                settings: Default::default(), colors: Default::default(), curves: Default::default(),
                tip: None, second_tip: None, texture: None, brush_type: None, options: None, meta: None,
            },
        ],
        ..BrushArchiveManifest::empty(BrushArchiveKind::Pack)
    };
    brush_library(&mut s, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan {
            source_name: "mixed.capybrushes".into(),
            pack: mixed_pack.into_pack().unwrap(),
            notes: Vec::new(),
        }],
        skipped: Vec::new(),
    }).unwrap();
    let mixed_set = library_view(&s).active_set().expect("mixed import creates one set");
    let res_after = ResolvedLibrary::of(&s.tools);
    assert_eq!(res_after.brushes_of(mixed_set).len(), 2, "both brushes stay in one set");
    assert!(res_after.sets_of(Tool::Pen).contains(&mixed_set));
    assert!(res_after.sets_of(Tool::Eraser).contains(&mixed_set));
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(!ResolvedLibrary::of(&s.tools).all_sets().contains(&mixed_set));
}

#[test]
fn backup_restore_merge_replace_and_uid_ambiguity() {
    use crate::brush_pack::{BrushExportTarget, RestoreBackupMode};
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary};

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
    let backup = s.tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
    let saved_uid = s.tools.own_brush_uid(brush_a).unwrap();

    brush_library(&mut s, BrushLibraryAction::CommitRestoreBackup {
        pack: Box::new(backup.clone()),
        mode: RestoreBackupMode::Merge,
        skipped: Vec::new(),
    }).unwrap();
    let history_before = s.brush_history.latest_step_id();
    brush_library(&mut s, BrushLibraryAction::CommitRestoreBackup {
        pack: Box::new(backup.clone()),
        mode: RestoreBackupMode::Merge,
        skipped: Vec::new(),
    }).unwrap();
    assert_eq!(s.brush_history.latest_step_id(), history_before, "repeated idempotent Merge records no extra undo step");

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let local_extra = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: local_extra, name: "Local Extra".into() }).unwrap();

    brush_library(&mut s, BrushLibraryAction::CommitRestoreBackup {
        pack: Box::new(backup.clone()),
        mode: RestoreBackupMode::Replace,
        skipped: Vec::new(),
    }).unwrap();
    assert!(s.tools.exists(local_extra), "Replace must preserve unmatched local own brushes");
    let kept_set = ResolvedLibrary::of(&s.tools).set_of(local_extra).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).set_label(&s.tools, kept_set, &loc).as_ref(), "Kept from before restore");

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(!ResolvedLibrary::of(&s.tools).all_sets().contains(&kept_set), "one Undo removes the Kept set");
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
            pack: Box::new(backup.clone()),
            mode,
            skipped: Vec::new(),
        }).unwrap_err();
        assert_eq!(err, loc.text(MessageId::BRUSH_LIBRARY_AMBIGUOUS_UID).as_ref());
        assert_eq!(*s.tools, snapshot_before_refusal);
    }
    let pack_with_dup = crate::brush_pack::BrushPack {
        brushes: vec![crate::brush_pack::PackedBrush { set: None, ..backup.brushes[0].clone() }],
        ..Default::default()
    };
    let pack_err = brush_library(&mut s, BrushLibraryAction::CommitImportPack {
        files: vec![crate::brush_pack::ImportPackFilePlan {
            source_name: "dup.capybrushes".into(),
            pack: pack_with_dup,
            notes: Vec::new(),
        }],
        skipped: Vec::new(),
    }).unwrap_err();
    assert_eq!(pack_err, loc.text(MessageId::BRUSH_LIBRARY_AMBIGUOUS_UID).as_ref());
    assert_eq!(*s.tools, snapshot_before_refusal);
}

#[test]
fn restore_sheet_confirm_matches_choice_and_capacity_check_rejects_overflow() {
    use crate::brush_pack::{RestoreBackupMode, StagedBrushBackup};
    use crate::paper_library::BrushAssetCapacity;
    use crate::{BrushLibraryAction, BrushLibrarySheetView};

    let loc = Localizer::shared(UiLanguage::English);
    let tight = BrushAssetCapacity { used_entries: 1023, max_entries: 1024, used_bytes: 0, max_bytes: 256 << 20 };
    assert!(crate::import_capacity_error(tight, 2, 2048, &loc).as_deref().is_some_and(|m| m.contains("1 more tip or texture")));
    assert!(crate::import_capacity_error(tight, 1, 1024, &loc).is_none());

    let mut s = open_brush_library(DefaultBrushPreset::Paintbrush);
    s.open_brush_restore_sheet(StagedBrushBackup {
        token: 8, source_name: "backup.capybrushes".into(), asset_count: 0, asset_bytes: 0,
        capacity: BrushAssetCapacity { used_entries: 0, max_entries: 1024, used_bytes: 0, max_bytes: 256 << 20 },
        mixed_other_files: false,
    });
    let Some(BrushLibrarySheetView::RestoreBackup { id, confirm_label, .. }) = library_view(&s).sheet else { panic!("expected RestoreBackup") };
    assert_eq!(confirm_label.as_ref(), "Merge");
    brush_library(&mut s, BrushLibraryAction::SetRestoreBackupMode { id, mode: RestoreBackupMode::Replace }).unwrap();
    let Some(BrushLibrarySheetView::RestoreBackup { confirm_label, .. }) = library_view(&s).sheet else { panic!("expected RestoreBackup") };
    assert_eq!(confirm_label.as_ref(), "Replace");
}

#[test]
fn abr_export_sheet_surfaces_loss_notes_and_emits_request() {
    use crate::brush_pack::{BrushExportTarget, BrushLibraryHostRequest};

    let mut s = session(Platform::Gtk);
    let loc = Localizer::shared(UiLanguage::English);
    brush_library(&mut s, BrushLibraryAction::OpenLibrary).unwrap();

    let view = library_view(&s);
    let pencil_id = DefaultBrushPreset::Pencil as u32;
    let brush_id = view.brushes[0].id;
    let brush_menu = view.brush_menu(brush_id, &loc).expect("brush menu");
    let set_menu = view.set_menu(SetKey::Builtin(ToolGroup::Pen), &loc).expect("set menu");
    for menu in [brush_menu, set_menu] {
        let export = menu.sections.iter().flatten().find(|item| item.label == "Export").expect("Export submenu");
        assert_eq!(export.sections.iter().flatten().map(|item| item.label.as_str()).collect::<Vec<_>>(), ["Capy Canvas…", "Photoshop (.abr)…"]);
    }

    let target = BrushExportTarget::Brush { id: pencil_id };
    brush_library(&mut s, BrushLibraryAction::PromptExportAbr { target: target.clone() }).unwrap();
    let Some(BrushLibrarySheetView::ExportAbr { id, title, body, notes, confirm_label, .. }) = library_view(&s).sheet else { panic!("expected ExportAbr") };
    assert_eq!(title.as_ref(), "Export for Photoshop");
    assert_eq!(confirm_label.as_ref(), "Export");
    assert!(body.contains("aren't supported"));
    assert!(notes.iter().any(|n| n.contains("Dry media")));

    let before_requests = s.state().requests.len();
    brush_library(&mut s, BrushLibraryAction::ConfirmExportAbr { id, target: target.clone() }).unwrap();
    assert!(library_view(&s).sheet.is_none());
    assert_eq!(s.state().requests.len(), before_requests + 1);
    assert!(matches!(
        s.state().requests.last().map(|r| &r.kind),
        Some(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::ExportAbr { target: t } }) if *t == target
    ));
}

#[test]
fn own_brush_preview_settings_survive_loading_and_set_its_preview() {
    let id = tools::OWN_BRUSH_FIRST;
    let settings = std::collections::BTreeMap::from([(crate::PREVIEW_SIZE.to_string(), 42.0), (crate::PREVIEW_PRESSURE_MIN.to_string(), 0.25), (crate::PREVIEW_TILT_ANGLE.to_string(), 0.5)]);
    let mut memory = tools::ToolMemory::default();
    memory.brushes.insert(id, crate::OwnBrush {
        base: DefaultBrushPreset::Paintbrush as u32,
        name: "Mine".into(),
        settings: settings.clone(),
        ..Default::default()
    });
    memory.drop_unreadable();
    assert_eq!(memory.brushes.get(&id).map(|own| &own.settings), Some(&settings));
    assert_eq!(memory.preview_of(id), Ok(crate::BrushPreview { size: 42.0, pressure_min: 0.25, pressure_scale: 1.0, tilt_angle: Some(0.5), wet_mix: true }));
    let built_in = memory.preview_of(DefaultBrushPreset::Paintbrush as u32).unwrap();
    assert_eq!(built_in, crate::BrushPreview::for_diameter(tools::defaults(DefaultBrushPreset::Paintbrush).diameter));
}

#[test]
fn own_brush_swatch_draws_its_saved_preview_on_the_preview_canvas() {
    let mut s = session_with(StampRecorder::default(), Platform::Gtk);
    let saved = |settings: &[(&str, f32)]| crate::OwnBrush {
        base: DefaultBrushPreset::Paintbrush as u32, name: "Saved".into(), tip: Some(crate::SavedBrushTip::Round),
        settings: settings.iter().map(|(id, value)| (id.to_string(), *value)).collect(), ..Default::default()
    };
    let [wash, dry] = [tools::OWN_BRUSH_FIRST, tools::OWN_BRUSH_FIRST + 1];
    let mut editing = s.editing_state();
    editing.tools.brushes.insert(wash, saved(&[
        ("size", 71.0), ("hardness", 1.0), ("spacing", 0.01), ("roundness", 1.0), ("flow@pressure", 1.0),
        (crate::PREVIEW_SIZE, 120.0), (crate::PREVIEW_PRESSURE_MIN, 0.5), ("overlap", layer_core::BrushAccumulation::Flow as u8 as f32),
    ]));
    editing.tools.brushes.insert(dry, saved(&[("size", 60.0), ("dilution", 0.7), ("pull", 0.5), (crate::PREVIEW_WET_MIX, 0.0)]));
    s.restore_editing(editing).unwrap();

    assert!(s.brush_swatch(wash, None).unwrap().is_none());
    let (_, req) = s.renderer_mut().requests.last().cloned().expect("swatch request");
    assert_eq!(req.size, crate::SWATCH_FRAME);
    assert_eq!(
        req.bounds,
        layer_core::Rect {
            min: layer_core::Point { x: 0.0, y: 0.0 },
            max: layer_core::Point { x: crate::PREVIEW_CANVAS[0] as f32, y: crate::PREVIEW_CANVAS[1] as f32 },
        }
    );
    assert!(!req.dabs.is_empty() && req.dabs.len() <= layer_render::MAX_BRUSH_PAD_DABS);
    let widest = req.dabs.iter().fold(0.0f32, |widest, dab| widest.max(dab.radii[0] * 2.0));
    assert!((widest - 120.0).abs() < 0.5, "the brush draws at its preview size: {widest}");
    let flows: Vec<f32> = req.dabs.iter().map(|dab| dab.flow).collect();
    let (least, most) = flows.iter().fold((f32::MAX, 0.0f32), |(least, most), &flow| (least.min(flow), most.max(flow)));
    assert!(least > 0.55 && most > 0.95, "pressure swells from the preview's least pressure: {least}..{most}");

    assert!(s.tools.brush(dry).unwrap().wet_mix.dilution > 0.5);
    assert!(s.brush_swatch(dry, None).unwrap().is_none());
    let (_, dry_req) = s.renderer_mut().requests.last().cloned().expect("dry preview swatch request");
    assert_eq!(dry_req.style.wet_mix.dilution, 0.0, "preview_wet_mix=0 suppresses wet mix in swatches only");
}

#[test]
fn sketch_brush_and_sculpt_drawers_use_full_window_height_across_sets_and_pages() {
    use crate::{BrushLibraryAction, BrushSetFamily, LibraryPage, SetKey};
    let viewport = [1280.0, 900.0];
    let mut s = session(Platform::Gtk);
    s.set_viewport(viewport, [1280, 900]).unwrap();
    s.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Painter.layout(Platform::Gtk),
            ..WorkspaceState::default()
        }),
    }).unwrap();
    let brush_id = s.state.workspace.layout.header.entries()
        .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } })
        .unwrap().id;
    let sculpt_id = s.state.workspace.layout.header.entries()
        .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Sculpt } })
        .unwrap().id;
    s.dispatch(UiAction::MeasureHeader {
        height: 48.0,
        items: vec![
            HeaderItemBounds { id: brush_id, bounds: Bounds { x: 800.0, y: 4.0, width: 40.0, height: 40.0 } },
            HeaderItemBounds { id: sculpt_id, bounds: Bounds { x: 850.0, y: 4.0, width: 40.0, height: 40.0 } },
        ], menu: None,
    }).unwrap();

    s.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();
    let drawer = s.state.customization.drawer.clone().expect("brush drawer");
    assert_eq!(drawer.brush_family(), Some(BrushSetFamily::Drawing));
    assert!(drawer.columns.is_empty());
    let bs = s.state.brush_settings.as_ref().expect("anchored brush view");
    assert!(bs.anchored);
    assert_eq!(bs.page, LibraryPage::Library);
    assert_eq!(bs.family, Some(BrushSetFamily::Drawing));
    let lib = bs.library.as_ref().expect("library page");
    assert_eq!(lib.family, Some(BrushSetFamily::Drawing));
    assert_eq!(lib.sets.len(), 11);
    let expected_width = crate::DrawerScale::from_tile_height(crate::HeaderSize::Medium.tile()).brush_drawer_width();
    let initial_bounds = drawer.placement_in(&s.layout_resolve_input(), viewport, &[], None).unwrap().bounds;
    assert_eq!(initial_bounds.width, expected_width);
    assert!(initial_bounds.height > 750.0, "expected full-window height, got {:?}", initial_bounds);

    for set in [SetKey::Builtin(ToolGroup::Oil), SetKey::Builtin(ToolGroup::Paint), SetKey::Builtin(ToolGroup::Pen)] {
        brush_library(&mut s, BrushLibraryAction::SelectSet { set }).unwrap();
        let d = s.state.customization.drawer.as_ref().unwrap();
        let placed = d.placement_in(&s.layout_resolve_input(), viewport, &[], None).unwrap().bounds;
        assert_eq!(placed, initial_bounds);
    }

    let active_id = s.state.brush.preset;
    brush_library(&mut s, BrushLibraryAction::OpenBrush { id: active_id }).unwrap();
    assert_eq!(s.state.brush_settings.as_ref().unwrap().page, LibraryPage::Brush);
    let on_settings = s.state.customization.drawer.as_ref().unwrap()
        .placement_in(&s.layout_resolve_input(), viewport, &[], None).unwrap().bounds;
    assert_eq!(on_settings, initial_bounds);

    brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();
    assert_eq!(s.state.brush_settings.as_ref().unwrap().page, LibraryPage::Library);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Smudge as u32 }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    s.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();
    if s.state.customization.drawer.is_none() {
        s.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();
    }
    brush_library(&mut s, BrushLibraryAction::SelectRecent).unwrap();
    assert!(library_view(&s).brushes.iter().all(|b| b.id != DefaultBrushPreset::Smudge as u32));
    brush_library(&mut s, BrushLibraryAction::SetSearch { query: "Liquify".into() }).unwrap();
    let elsewhere = library_view(&s).brushes.clone();
    assert!(!elsewhere.is_empty() && elsewhere.iter().all(|brush| brush.place.as_ref().is_some_and(|place| place.shown() == ["Liquify"; 2])), "search looks past the sets of its drawer");
    s.dispatch(UiAction::SelectBrush { id: elsewhere[0].id }).unwrap();
    assert_eq!((s.state.brush.tool, library_view(&s).brushes.iter().find(|brush| brush.active).map(|brush| brush.id)), (Tool::Liquify, Some(elsewhere[0].id)));
    let followed = s.state.customization.drawer.as_ref().unwrap();
    assert_eq!((followed.brush_family(), followed.anchor), (Some(BrushSetFamily::Sculpt), crate::DrawerAnchor::Header { id: sculpt_id }), "a brush of another tool takes the open search along");
    brush_library(&mut s, BrushLibraryAction::SetSearch { query: String::new() }).unwrap();
    assert_eq!(library_view(&s).active_set(), Some(SetKey::Builtin(ToolGroup::Liquify)));

    s.dispatch(UiAction::ActivateHeaderItem { id: sculpt_id }).unwrap();
    if s.state.customization.drawer.is_none() {
        s.dispatch(UiAction::ActivateHeaderItem { id: sculpt_id }).unwrap();
    }
    let sculpt_drawer = s.state.customization.drawer.clone().expect("sculpt drawer");
    assert_eq!(sculpt_drawer.brush_family(), Some(BrushSetFamily::Sculpt));
    let sculpt_lib = library_view(&s);
    assert_eq!(sculpt_lib.sets.iter().map(|r| r.label.as_ref()).collect::<Vec<_>>(), ["Blend", "Paint mixing", "Effects", "Liquify", "Retouch"]);
    brush_library(&mut s, BrushLibraryAction::SelectRecent).unwrap();
    assert!(library_view(&s).brushes.iter().all(|b| b.id != DefaultBrushPreset::Paintbrush as u32));
}

#[test]
fn set_order_is_unified_with_scoped_reorder_undo_backup_and_legacy_upgrade() {
    use crate::{BrushLibraryAction, BrushSetFamily, BrushSettingsAction, ResolvedLibrary};
    use crate::brush_pack::{BrushExportTarget, RestoreBackupMode};

    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Painter.layout(Platform::Gtk),
            ..WorkspaceState::default()
        }),
    }).unwrap();
    let brush_id = s.state.workspace.layout.header.entries()
        .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } })
        .unwrap().id;
    s.dispatch(UiAction::MeasureHeader {
        height: 48.0,
        items: vec![HeaderItemBounds { id: brush_id, bounds: Bounds { x: 800.0, y: 4.0, width: 40.0, height: 40.0 } }], menu: None,
    }).unwrap();
    s.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();

    put_set_first(&mut s, SetKey::Builtin(ToolGroup::Airbrush));
    assert_eq!(ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Drawing)[0], SetKey::Builtin(ToolGroup::Airbrush));

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Brush }).unwrap();
    let own_paint = ResolvedLibrary::of(&s.tools).sets_of(Tool::Brush).iter().copied().find(|k| k.is_own()).unwrap();
    let before_step = s.tools.set_order.clone();
    brush_library(&mut s, BrushLibraryAction::StepSet { set: SetKey::Builtin(ToolGroup::Airbrush), delta: 1 }).unwrap();
    let after_step = s.tools.set_order.clone();
    assert_ne!(before_step, after_step);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.tools.set_order, before_step);
    brush_settings(&mut s, BrushSettingsAction::Redo).unwrap();
    assert_eq!(s.tools.set_order, after_step);

    s.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
    put_set_first(&mut s, own_paint);
    let after_reorder = ResolvedLibrary::of(&s.tools);
    assert_eq!(after_reorder.sets_of_family(BrushSetFamily::Drawing)[0], own_paint);

    brush_library(&mut s, BrushLibraryAction::RequestExport { target: BrushExportTarget::LibraryBackup }).unwrap();
    let backup = s.tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &s.state.localization).unwrap();
    assert!(!backup.library.as_ref().unwrap().set_order.is_empty());
    let mut fresh = session(Platform::Gtk);
    brush_library(&mut fresh, BrushLibraryAction::OpenLibrary).unwrap();
    brush_library(&mut fresh, BrushLibraryAction::CommitRestoreBackup { pack: Box::new(backup), mode: RestoreBackupMode::Replace, skipped: Vec::new() }).unwrap();
    assert_eq!(
        ResolvedLibrary::of(&fresh.tools).sets_of_family(BrushSetFamily::Drawing),
        ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Drawing)
    );

    let legacy_json = serde_json::json!({
        "version": 1,
        "tools": {
            "layouts": {
                "pen": ["builtin:oil", "builtin:pen"],
                "brush": ["builtin:watercolor", "builtin:paint"]
            }
        }
    }).to_string();
    let restored = EditingState::restore(&legacy_json, &Localizer::shared(UiLanguage::English));
    let resolved_legacy = ResolvedLibrary::of(&restored.tools);
    let drawing = resolved_legacy.sets_of_family(BrushSetFamily::Drawing);
    assert!(drawing.iter().position(|&k| k == SetKey::Builtin(ToolGroup::Oil)) < drawing.iter().position(|&k| k == SetKey::Builtin(ToolGroup::Pen)));
    assert!(drawing.iter().position(|&k| k == SetKey::Builtin(ToolGroup::Watercolor)) < drawing.iter().position(|&k| k == SetKey::Builtin(ToolGroup::Paint)));
}

#[test]
fn anchored_brush_drawer_dismissal_changes_by_page_and_escape() {
    use crate::{BrushLibraryAction, BrushSettingsAction, DrawerDismissal, LibraryPage, UiInput};
    let viewport = [1280.0, 900.0];
    let mut s = session(Platform::Gtk);
    s.set_viewport(viewport, [1280, 900]).unwrap();
    s.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Painter.layout(Platform::Gtk),
            ..WorkspaceState::default()
        }),
    }).unwrap();
    let brush_id = s.state.workspace.layout.header.entries()
        .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } })
        .unwrap().id;
    s.dispatch(UiAction::MeasureHeader {
        height: 48.0,
        items: vec![HeaderItemBounds { id: brush_id, bounds: Bounds { x: 800.0, y: 4.0, width: 40.0, height: 40.0 } }], menu: None,
    }).unwrap();

    s.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();
    assert_eq!(s.state.customization.drawer.as_ref().unwrap().dismissal, DrawerDismissal::OutsideContact);

    let mut shielded = crate::PopupPressState::NONE;
    shielded.shielded = true;
    assert!(contact_gestures::decide_ordinary_surfaces(
        &crate::session::surfaces::entries_of(s.open_surfaces()),
        contact_gestures::SurfacePress::control(None, None, contact_gestures::TapDevice::Mouse, true),
        &shielded,
    ).surface_down.is_empty());
    assert!(s.state.customization.drawer.is_some());

    let outside = crate::session::surfaces::decide_canvas_mouse(s.open_surfaces());
    s.close_surfaces(&outside.surface_down).unwrap();
    assert!(s.state.customization.drawer.is_none());
    assert!(s.state.brush_settings.is_none());

    s.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();
    let active = s.state.brush.preset;
    brush_library(&mut s, BrushLibraryAction::OpenBrush { id: active }).unwrap();
    assert_eq!(s.state.customization.drawer.as_ref().unwrap().dismissal, DrawerDismissal::Explicit);
    let settings_menu_labels: Vec<_> = s.state.brush_settings.as_ref().unwrap().menu.sections
        .iter().flatten().map(|i| i.label.as_str()).collect();
    assert!(!settings_menu_labels.iter().any(|l| l.eq_ignore_ascii_case("keep open")));

    let outside_explicit = crate::session::surfaces::decide_canvas_mouse(s.open_surfaces());
    assert!(outside_explicit.is_empty());
    s.close_surfaces(&outside_explicit.surface_down).unwrap();
    assert!(s.state.customization.drawer.is_some(), "the brush editor stays open");

    s.input(UiInput::Pointer {
        id: 1,
        kind: PointerKind::Mouse,
        button: PointerButton::Primary,
        phase: ContactPhase::Down,
        position: [200.0, 400.0],
        time_ns: 1_000_000,
    }).unwrap();
    assert!(!s.brush_settings.as_ref().unwrap().focused);
    assert!(!s.brush_settings.as_ref().unwrap().undo_focus);
    assert!(s.state.customization.drawer.is_some());

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "size".into() } }).unwrap();
    let first_esc = key(&mut s, "Escape", true, false, false);
    assert!(first_esc.handled);
    assert!(s.state.customization.drawer.is_some());
    assert!(s.state.brush_settings.as_ref().unwrap().query.is_empty());

    let second_esc = key(&mut s, "Escape", true, false, false);
    assert!(second_esc.handled);
    assert!(s.state.customization.drawer.is_none());
    assert!(s.state.brush_settings.is_none());

    s.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
    assert!(s.state.customization.drawer.is_none());
    let floating = s.state.brush_settings.as_ref().expect("floating brushes window");
    assert!(!floating.anchored);
    assert_eq!(floating.tile_scale, Some(crate::DrawerScale::dialog().factor()));
    assert_eq!(floating.page, LibraryPage::Library);
    assert!(s.brush_settings.as_ref().unwrap().focused);
}

#[test]
fn main_section_holds_working_and_eye_marked_rows_deduplicates_changes_and_search_and_resets() {
    use crate::{BrushSettingsAction, BrushSettingsSection};
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert_eq!(view.section, BrushSettingsSection::Main);
    assert_eq!(view.sections[0].section, BrushSettingsSection::Main);
    assert!(view.more.is_empty());
    let main_ids: Vec<_> = view.group(BrushSettingsSection::Main).unwrap().rows.iter().map(|r| r.setting.id).collect();
    assert_eq!(&main_ids[..2], &["size", "flow"]);
    assert!(view.group(BrushSettingsSection::Tip).unwrap().rows.iter().any(|r| r.setting.id == "size"));
    assert_eq!(view.group(BrushSettingsSection::Stroke).unwrap().rows[0].setting.id, "flow");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() } }).unwrap();
    let spacing_default = s.state.brush_settings.as_ref().unwrap().row("spacing").unwrap().default;
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: (spacing_default * 2.0).clamp(0.01, 2.0) }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert!(view.group(BrushSettingsSection::Main).unwrap().rows.iter().any(|r| r.setting.id == "spacing"));
    assert!(view.group(BrushSettingsSection::Stroke).unwrap().rows.iter().any(|r| r.setting.id == "spacing"));
    assert_eq!(view.changes, 1);
    assert!(view.has_changes);

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Search { query: "spacing".into() } }).unwrap();
    let shown_sections: Vec<_> = s.state.brush_settings.as_ref().unwrap().shown.iter().map(|g| g.section).collect();
    assert_eq!(shown_sections, [BrushSettingsSection::Stroke, BrushSettingsSection::SecondTip], "search also finds the second tip's spacing");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ResetAll }).unwrap();
    let view = s.state.brush_settings.as_ref().unwrap();
    assert_eq!(view.changes, 0);
    assert!(!view.has_changes);
}

#[test]
fn phone_brush_drawer_uses_narrow_sheet_in_portrait_and_landscape_and_keeps_drawer_across_pages() {
    use crate::{BrushLibraryAction, BrushSetFamily, LibraryPage, PhoneAction};
    for viewport in [[412, 891], [891, 412]] {
        let mut s = session(Platform::Gtk);
        s.set_viewport([viewport[0] as f32, viewport[1] as f32], viewport).unwrap();
        s.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState {
                layout: WorkspacePreset::Illustrator.layout(Platform::Gtk),
                ..WorkspaceState::default()
            }),
        }).unwrap();
        s.state.phone.preset = WorkspacePreset::Illustrator;
        let tile = s.state.effective_phone_grid().tiles.iter()
            .find(|t| t.kind == crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush }))
            .unwrap().id;
        s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile } }).unwrap();
        if s.state.customization.drawer.is_none() {
            s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile } }).unwrap();
        }
        let drawer = s.state.customization.drawer.clone().expect("phone brush drawer");
        assert_eq!(drawer.brush_family(), Some(BrushSetFamily::Drawing));
        let bs = s.state.brush_settings.as_ref().expect("phone brush view");
        assert!(bs.anchored && !bs.narrow && bs.phone);
        let placed = drawer.placement_in(&s.layout_resolve_input(), [viewport[0] as f32, viewport[1] as f32], &[], None).unwrap().bounds;
        if viewport[0] < viewport[1] {
            assert!(placed.height < viewport[1] as f32 * 0.65);
        } else {
            assert!(placed.width < crate::BRUSH_SETTINGS_MIN_WIDTH);
            assert!(placed.width <= viewport[0] as f32 * 0.55);
        }
        let active = s.state.brush.preset;
        brush_library(&mut s, BrushLibraryAction::OpenBrush { id: active }).unwrap();
        assert!(s.state.customization.drawer.is_some());
        assert_eq!(s.state.brush_settings.as_ref().unwrap().page, LibraryPage::Brush);
        brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();
        assert!(s.state.customization.drawer.is_some());
        assert_eq!(s.state.brush_settings.as_ref().unwrap().page, LibraryPage::Library);
    }
}

#[test]
fn issue_28_brush_library_state_persists_across_quit_and_reopen() {
    use crate::{BrushLibraryAction, BrushSetFamily, BrushSettingsAction, ResolvedLibrary};
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Painter.layout(Platform::Gtk),
            ..WorkspaceState::default()
        }),
    }).unwrap();
    let brush_id = s.state.workspace.layout.header.entries()
        .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } })
        .unwrap().id;
    s.dispatch(UiAction::MeasureHeader {
        height: 48.0,
        items: vec![HeaderItemBounds { id: brush_id, bounds: Bounds { x: 800.0, y: 4.0, width: 40.0, height: 40.0 } }], menu: None,
    }).unwrap();
    s.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Brush }).unwrap();
    let empty_set = ResolvedLibrary::of(&s.tools).sets_of(Tool::Brush).iter().copied().find(|k| k.is_own()).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Brush }).unwrap();
    let target_set = ResolvedLibrary::of(&s.tools).sets_of(Tool::Brush).iter().copied().find(|k| k.is_own() && *k != empty_set).unwrap();
    assert!(ResolvedLibrary::of(&s.tools).brushes_of(empty_set).is_empty());

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewBrushFromCurrent).unwrap();
    let own_a = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: own_a, name: "Studio Ink".into() }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.25 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::UpdateDefault).unwrap();
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 0);

    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own_b = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: own_b, name: "Studio Wash".into() }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.42 }).unwrap();

    brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();
    brush_library(&mut s, BrushLibraryAction::CopyBrushes { ids: [own_a].into(), destination: target_set, index: None }).unwrap();
    let copied = ResolvedLibrary::of(&s.tools).brushes_of(target_set)[0];
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [own_b].into(), destination: target_set, index: Some(0) }).unwrap();
    brush_library(&mut s, BrushLibraryAction::PinBrush { id: own_a }).unwrap();
    put_set_first(&mut s, target_set);

    let builtin_reset = DefaultBrushPreset::Airbrush as u32;
    s.dispatch(UiAction::SelectBrush { id: builtin_reset }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.25 }).unwrap();
    assert!(s.tools.overrides.contains_key(&builtin_reset));
    brush_library(&mut s, BrushLibraryAction::OpenBrush { id: builtin_reset }).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().has_changes);
    brush_settings(&mut s, BrushSettingsAction::ResetAll).unwrap();
    assert!(!s.state.brush_settings.as_ref().unwrap().has_changes);

    brush_library(&mut s, BrushLibraryAction::BackToLibrary).unwrap();
    brush_library(&mut s, BrushLibraryAction::DuplicateSet { set: target_set }).unwrap();
    let dup_set = ResolvedLibrary::of(&s.tools)
        .sets_of(Tool::Brush)
        .iter()
        .copied()
        .find(|k| k.is_own() && *k != empty_set && *k != target_set)
        .unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(dup_set).len(), 2);
    let expected_order = ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Drawing).to_vec();

    let saved_json = serde_json::to_string(&s.editing_state()).unwrap();
    let restored_state = EditingState::restore(&saved_json, &Localizer::shared(UiLanguage::English));
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(restored_state).unwrap();

    let resolved = ResolvedLibrary::of(&reopened.tools);
    assert_eq!(resolved.sets_of_family(BrushSetFamily::Drawing), expected_order.as_slice());
    assert_eq!(resolved.sets_of_family(BrushSetFamily::Drawing)[0], target_set);
    assert!(resolved.brushes_of(empty_set).is_empty());
    assert_eq!(resolved.brushes_of(target_set), &[own_b, copied]);
    assert_eq!(resolved.brushes_of(dup_set).len(), 2);
    assert!(reopened.tools.pins.contains(&own_a));
    assert_eq!(reopened.tools.brushes.get(&own_a).unwrap().name, "Studio Ink");
    assert!((reopened.tools.defaults(own_a).unwrap().hardness - 0.25).abs() < 1e-5);
    assert!(!reopened.tools.overrides.contains_key(&own_a));
    assert!((reopened.tools.overrides.get(&own_b).unwrap().get("spacing").copied().unwrap() - 0.42).abs() < 1e-5);
    assert!(!reopened.tools.overrides.contains_key(&builtin_reset));
    assert!(!reopened.tools.set_order.is_empty());

    reopened.dispatch(UiAction::SelectBrush { id: own_a }).unwrap();
    reopened.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.8 }).unwrap();
    brush_library(&mut reopened, BrushLibraryAction::OpenLibrary).unwrap();
    brush_library(&mut reopened, BrushLibraryAction::OpenBrush { id: own_a }).unwrap();
    assert!(reopened.state.brush_settings.as_ref().unwrap().has_changes);
    brush_settings(&mut reopened, BrushSettingsAction::ResetAll).unwrap();
    assert!(!reopened.state.brush_settings.as_ref().unwrap().has_changes);
    let reset_hardness = reopened.state.brush_settings.as_ref().unwrap().row("hardness").unwrap().setting.value;
    assert!((reset_hardness - 0.25).abs() < 1e-5, "ResetAll must restore own brush's updated default 0.25, got {reset_hardness}");
}

#[test]
fn legacy_sculpt_order_survives_drawing_reorder_save_and_reload() {
    use crate::{BrushLibraryAction, BrushSetFamily, BrushSettingsAction, EditingState, UiLanguage};
    let legacy_json = serde_json::json!({
        "version": 1,
        "tools": {
            "layouts": {
                "blend": ["builtin:effects", "builtin:blend", "builtin:wet_paint"]
            }
        }
    }).to_string();
    let expected_sculpt = [
        SetKey::Builtin(ToolGroup::Effects),
        SetKey::Builtin(ToolGroup::Blend),
        SetKey::Builtin(ToolGroup::WetPaint),
    ];
    let restored = EditingState::restore(&legacy_json, &Localizer::shared(UiLanguage::English));
    let mut s = session(Platform::Gtk);
    s.restore_editing(restored).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Sculpt)[..3], expected_sculpt);

    brush_library(&mut s, BrushLibraryAction::OpenLibrary).unwrap();
    put_set_first(&mut s, SetKey::Builtin(ToolGroup::Oil));
    assert_eq!(ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Drawing)[0], SetKey::Builtin(ToolGroup::Oil));
    assert_eq!(ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Sculpt)[..3], expected_sculpt);

    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut reloaded = session(Platform::Gtk);
    reloaded.restore_editing(EditingState::restore(&saved, &Localizer::shared(UiLanguage::English))).unwrap();
    assert_eq!(ResolvedLibrary::of(&reloaded.tools).sets_of_family(BrushSetFamily::Sculpt)[..3], expected_sculpt);
    assert_eq!(ResolvedLibrary::of(&reloaded.tools).sets_of_family(BrushSetFamily::Drawing)[0], SetKey::Builtin(ToolGroup::Oil));

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Sculpt)[..3], expected_sculpt);
    assert_eq!(ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Drawing)[0], SetKey::Builtin(ToolGroup::Pencil));
}

#[test]
fn undo_set_reorder_restores_all_displaced_sets() {
    use crate::{BrushSetFamily, BrushSettingsAction};
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 900.0], [1280, 900]).unwrap();
    s.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Gtk), ..WorkspaceState::default() }),
    }).unwrap();
    let brush_id = s.state.workspace.layout.header.entries()
        .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } })
        .unwrap().id;
    s.dispatch(UiAction::MeasureHeader {
        height: 48.0,
        items: vec![HeaderItemBounds { id: brush_id, bounds: Bounds { x: 800.0, y: 4.0, width: 40.0, height: 40.0 } }], menu: None,
    }).unwrap();
    s.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();

    let initial = ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Drawing).to_vec();
    assert_eq!(
        &initial[..3],
        &[SetKey::Builtin(ToolGroup::Pencil), SetKey::Builtin(ToolGroup::Pen), SetKey::Builtin(ToolGroup::Ink)]
    );
    put_set_first(&mut s, SetKey::Builtin(ToolGroup::Paint));
    let after_first = ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Drawing).to_vec();
    assert_eq!(after_first[0], SetKey::Builtin(ToolGroup::Paint));
    assert_eq!(after_first[1], SetKey::Builtin(ToolGroup::Pencil));
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Drawing), initial.as_slice());
    brush_settings(&mut s, BrushSettingsAction::Redo).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Drawing), after_first.as_slice());

    put_set_first(&mut s, SetKey::Builtin(ToolGroup::Watercolor));
    assert_eq!(ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Drawing)[0], SetKey::Builtin(ToolGroup::Watercolor));
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Drawing), after_first.as_slice());
}

#[test]
fn shared_brush_view_exposes_drying_time_and_liquify_controls_and_search_lists_each_once() {
    use crate::{BrushSettingsAction, BrushSettingsSection, WatercolorDrying};
    use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280.0, 900.0], [1280, 900]).unwrap();

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Open).unwrap();
    let main = s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Main).unwrap();
    assert!(main.rows.iter().any(|r| r.setting.id == "drying_time"));
    assert!(main.actions.iter().all(|a| !matches!(a.command, CommandId::EditBrush | CommandId::ResetBrush)));
    assert!(s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Watercolor).unwrap().rows.iter().any(|r| r.setting.id == "drying_time"));
    brush_settings(&mut s, BrushSettingsAction::Search { query: "Drying".into() }).unwrap();
    let drying_search: Vec<_> = s.state.brush_settings.as_ref().unwrap().shown.iter()
        .flat_map(|g| g.rows.iter().map(|r| (g.section, r.setting.id))).collect();
    assert_eq!(drying_search, vec![(BrushSettingsSection::Watercolor, "drying_time")]);
    brush_settings(&mut s, BrushSettingsAction::Search { query: String::new() }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "drying_time".into(), value: 45.0 }).unwrap();
    assert_eq!(s.state.settings.watercolor_drying, WatercolorDrying::timed(45.0));
    brush_settings(&mut s, BrushSettingsAction::ResetSetting { id: "drying_time".into() }).unwrap();
    assert_eq!(s.state.settings.watercolor_drying, WatercolorDrying::default());

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Search { query: "Hardness".into() }).unwrap();
    let hardness_matches: Vec<_> = s.state.brush_settings.as_ref().unwrap().shown.iter()
        .flat_map(|g| g.rows.iter().filter(|r| r.setting.id == "hardness").map(|_| g.section)).collect();
    assert_eq!(hardness_matches, vec![BrushSettingsSection::Tip]);
    brush_settings(&mut s, BrushSettingsAction::Search { query: String::new() }).unwrap();
    if !s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Main).unwrap().rows.iter().any(|r| r.setting.id == "spacing") {
        brush_settings(&mut s, BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() }).unwrap();
    }
    brush_settings(&mut s, BrushSettingsAction::Search { query: "Spacing".into() }).unwrap();
    let spacing_search: Vec<_> = s.state.brush_settings.as_ref().unwrap().shown.iter()
        .flat_map(|g| g.rows.iter().filter(|r| r.setting.id == "spacing").map(|_| g.section)).collect();
    assert_eq!(spacing_search, vec![BrushSettingsSection::Stroke]);
    brush_settings(&mut s, BrushSettingsAction::Search { query: String::new() }).unwrap();

    s.dispatch(UiAction::Invoke { command: CommandId::Liquify }).unwrap();
    let main_before = s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Main).unwrap();
    let adjust_before = main_before.actions.iter().find(|a| a.command == CommandId::LiquifyAdjust).unwrap();
    let reset_before = main_before.actions.iter().find(|a| a.command == CommandId::LiquifyReset).unwrap();
    assert!(!adjust_before.enabled && !reset_before.enabled);

    for (i, &[x, y]) in [[500.0f32, 400.0], [560.0, 400.0], [620.0, 400.0]].iter().enumerate() {
        let t = (i as u64 + 1) * 16_000_000;
        let phase = match i { 0 => PenPhase::Down, 2 => PenPhase::Up, _ => PenPhase::Move };
        s.pen(PenEvent {
            device_id: 1,
            sequence: i as u64 + 1,
            timestamp_ns: t,
            view_revision: s.state.camera.revision,
            surface_position: layer_core::Point { x, y },
            pressure: 0.8,
            tilt_radians: [0.0, 0.0],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        });
        s.frame(t, t).unwrap();
    }
    for step in 4..50u64 {
        let t = step * 16_000_000;
        s.frame(t, t).unwrap();
    }
    let main_after = s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Main).unwrap();
    assert!(main_after.actions.iter().find(|a| a.command == CommandId::LiquifyAdjust).unwrap().enabled);
    assert!(main_after.actions.iter().find(|a| a.command == CommandId::LiquifyReset).unwrap().enabled);

    s.dispatch(UiAction::Invoke { command: CommandId::LiquifyAdjust }).unwrap();
    let main_adjust = s.state.brush_settings.as_ref().unwrap().group(BrushSettingsSection::Main).unwrap();
    assert!(main_adjust.actions.iter().find(|a| a.command == CommandId::LiquifyAdjust).unwrap().selected);
    assert!(main_adjust.rows.iter().any(|r| r.setting.id == "liquify_amount"));

    brush_settings(&mut s, BrushSettingsAction::Search { query: "Amount".into() }).unwrap();
    let amount_matches: Vec<_> = s.state.brush_settings.as_ref().unwrap().shown.iter()
        .flat_map(|g| g.rows.iter().map(|r| (g.section, r.setting.id))).collect();
    assert_eq!(amount_matches, vec![(BrushSettingsSection::Liquify, "liquify_amount")]);
}

#[test]
fn automatic_set_placement_places_mixed_set_in_both_drawers_and_paint_pack_under_dominant_tool() {
    use crate::{BrushLibraryAction, BrushSetFamily, BrushSettingsAction, ResolvedLibrary};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let mixed_set = ResolvedLibrary::of(&s.tools).sets_of(Tool::Pen).iter().copied().find(|k| k.is_own()).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own_pen = s.state.brush.preset;
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Smudge as u32 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own_smudge = s.state.brush.preset;
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [own_pen, own_smudge].into(),
        destination: mixed_set,
        index: None,
    }).unwrap();
    let resolved = ResolvedLibrary::of(&s.tools);
    assert!(resolved.sets_of_family(BrushSetFamily::Drawing).contains(&mixed_set));
    assert!(resolved.sets_of_family(BrushSetFamily::Sculpt).contains(&mixed_set));

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let paint_pack = ResolvedLibrary::of(&s.tools).sets_of(Tool::Pen).iter().copied().find(|k| k.is_own() && *k != mixed_set).unwrap();
    brush_library(&mut s, BrushLibraryAction::ShowSetUnder { set: paint_pack, tool: None }).unwrap();
    let mut pack_brushes = Vec::new();
    for preset in [DefaultBrushPreset::Paintbrush, DefaultBrushPreset::Paintbrush, DefaultBrushPreset::GPen] {
        s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
        brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
        pack_brushes.push(s.state.brush.preset);
    }
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: pack_brushes.into(),
        destination: paint_pack,
        index: None,
    }).unwrap();
    let resolved = ResolvedLibrary::of(&s.tools);
    let drawing_tools_containing: Vec<Tool> = [Tool::Pen, Tool::Pencil, Tool::Brush, Tool::Airbrush]
        .into_iter()
        .filter(|&t| resolved.sets_of(t).contains(&paint_pack))
        .collect();
    assert_eq!(drawing_tools_containing, vec![Tool::Brush]);
    assert!(resolved.sets_of_family(BrushSetFamily::Drawing).contains(&paint_pack));
}

#[test]
fn choosing_brush_from_mixed_set_activates_its_own_tool() {
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let mixed = ResolvedLibrary::of(&s.tools).sets_of(Tool::Pen).iter().copied().find(|k| k.is_own()).unwrap();

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let ink = s.state.brush.preset;
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Smudge as u32 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let smudge = s.state.brush.preset;
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Eraser as u32 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let eraser = s.state.brush.preset;

    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [ink, smudge, eraser].into(),
        destination: mixed,
        index: None,
    }).unwrap();

    s.dispatch(UiAction::SelectBrush { id: ink }).unwrap();
    assert_eq!(s.state.brush.tool, Tool::Pen);
    s.dispatch(UiAction::SelectBrush { id: smudge }).unwrap();
    assert_eq!(s.state.brush.tool, Tool::Blend);
    s.dispatch(UiAction::SelectBrush { id: eraser }).unwrap();
    assert_eq!(s.state.brush.tool, Tool::Eraser);
}

#[test]
fn copies_of_stock_brushes_keep_their_auto_taper_ends() {
    for (preset, mode) in [(DefaultBrushPreset::Sketcher, layer_core::TaperMode::Fixed), (DefaultBrushPreset::GPen, layer_core::TaperMode::Auto)] {
        let mut s = open_brush_library(preset);
        brush_settings(&mut s, crate::BrushSettingsAction::Duplicate).unwrap();
        let copy = s.state.brush.preset;
        assert_ne!(copy, preset as u32);
        let brush = s.tools.brush(copy).unwrap();
        assert_eq!(brush.taper.mode, layer_core::TaperMode::Auto, "{preset:?}");
        assert_eq!(brush.taper_for_input(false).mode, mode, "{preset:?}");
    }
}

#[test]
fn own_brush_options_keep_the_presets_auto_taper_ends() {
    let options = layer_core::BrushOptions { screen_size: true, ..Default::default() };
    for (preset, mode) in [(DefaultBrushPreset::Sketcher, layer_core::TaperMode::Fixed), (DefaultBrushPreset::GPen, layer_core::TaperMode::Auto)] {
        let brush = crate::tools::ToolMemory::configured(
            preset as u32,
            crate::tools::defaults(preset),
            &Default::default(),
            None,
            &Default::default(),
            &Default::default(),
            None,
            Default::default(),
            None,
            Some(&options),
            layer_core::color::RgbSpace::Srgb,
        )
        .unwrap();
        assert!(brush.options.as_ref().is_some_and(|own| own.screen_size), "{preset:?}");
        assert_eq!(brush.taper_for_input(false).mode, mode, "{preset:?}");
        assert_eq!(brush.taper_for_input(true).mode, layer_core::TaperMode::Off, "{preset:?}");
    }
}

#[test]
fn duplicate_brush_lands_beside_its_source() {
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary, SetKey};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let pen_set = SetKey::Builtin(ToolGroup::Pen);
    let before = ResolvedLibrary::of(&s.tools).brushes_of(pen_set).to_vec();
    let source = before[0];
    s.dispatch(UiAction::SelectBrush { id: source }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let dup = s.state.brush.preset;
    let resolved = ResolvedLibrary::of(&s.tools);
    let after = resolved.brushes_of(pen_set);
    let source_idx = after.iter().position(|&id| id == source).unwrap();
    assert_eq!(after[source_idx + 1], dup);

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let custom = ResolvedLibrary::of(&s.tools).sets_of(Tool::Pen).iter().copied().find(|k| k.is_own()).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [dup].into(),
        destination: custom,
        index: None,
    }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: dup }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let dup2 = s.state.brush.preset;
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(custom), &[dup, dup2]);
}

#[test]
fn direct_import_keeps_packs_gathers_loose_brushes_and_undoes_in_one_step() {
    use crate::brush_pack::{BrushArchiveKind, BrushArchiveManifest, ImportPackFilePlan, PackBrush, PortableBrushRef};
    use crate::{BrushLibraryAction, NoticeActionId, ResolvedLibrary};

    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let file = |source_name: &str, brushes: &[&str]| ImportPackFilePlan {
        source_name: source_name.into(),
        pack: BrushArchiveManifest {
            kind: BrushArchiveKind::Pack,
            brushes: brushes.iter().map(|&name| PackBrush {
                uid: PortableId::random(),
                base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
                name: name.into(),
                set: None,
                settings: Default::default(), colors: Default::default(), curves: Default::default(),
                tip: None, second_tip: None, texture: None, brush_type: None, options: None, meta: None,
            }).collect(),
            ..BrushArchiveManifest::empty(BrushArchiveKind::Pack)
        }.into_pack().unwrap(),
        notes: Vec::new(),
    };
    let own_sets = |tools: &ToolMemory| {
        let resolved = ResolvedLibrary::of(tools);
        resolved.all_sets().iter().filter(|set| set.is_own()).map(|&set| {
            let brushes = resolved.brushes_of(set).iter().map(|&id| tools.label(id, &loc).unwrap().to_string()).collect::<Vec<_>>();
            (resolved.set_label(tools, set, &loc).to_string(), brushes.join(", "))
        }).collect::<Vec<_>>()
    };
    let set = |name: &str, brushes: &str| (name.to_string(), brushes.to_string());

    let import = |s: &mut UiSession<Recorder>, files| brush_library(s, BrushLibraryAction::CommitImportPack { files, skipped: Vec::new() }).unwrap();
    import(&mut s, vec![
        file("c.sut", &["Reed 10"]),
        file("Washes.brushset", &["Wet Wash", "Bloom"]),
        file("a.sut", &["reed 2"]),
        file("b.brush", &["Brush Pen"]),
    ]);
    let first = [set("Washes", "Wet Wash, Bloom"), set("Imported brushes", "Brush Pen, reed 2, Reed 10")];
    assert_eq!(own_sets(&s.tools), first);
    let selected = library_view(&s).active_set().expect("first imported set selected");
    assert_eq!(ResolvedLibrary::of(&s.tools).set_label(&s.tools, selected, &loc).as_ref(), "Washes");

    import(&mut s, vec![file("Halftone.sut", &["Halftone"]), file("Inks.abr", &["Nib", "Quill"])]);
    let second = [first.as_slice(), &[set("Halftone", "Halftone"), set("Inks", "Nib, Quill")]].concat();
    assert_eq!(own_sets(&s.tools), second);

    import(&mut s, vec![file("d.sut", &["Sponge"]), file("e.sut", &["Sponge"])]);
    assert_eq!(own_sets(&s.tools), [second.as_slice(), &[set("Imported brushes 2", "Sponge, Sponge 2")]].concat());
    let notice = s.state.notice.as_ref().expect("import undo toast");
    assert!(notice.actions.iter().any(|a| a.id == NoticeActionId::Undo));
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert_eq!(own_sets(&s.tools), second);
}

#[test]
fn deleting_own_set_can_be_undone_and_builtin_sets_cannot_be_deleted() {
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary, SetKey};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    for group in ToolGroup::ALL {
        assert!(
            delete_set(&mut s, SetKey::Builtin(group)).is_err(),
            "built-in set {group:?} must refuse deletion"
        );
    }
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let own_set = ResolvedLibrary::of(&s.tools).sets_of(Tool::Pen).iter().copied().find(|k| k.is_own()).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let own_brush = s.state.brush.preset;
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [own_brush].into(),
        destination: own_set,
        index: None,
    }).unwrap();

    delete_set(&mut s, own_set).unwrap();
    assert!(!ResolvedLibrary::of(&s.tools).all_sets().contains(&own_set));
    assert!(!s.tools.exists(own_brush));

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(ResolvedLibrary::of(&s.tools).all_sets().contains(&own_set));
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(own_set), &[own_brush]);
}

#[test]
fn backup_replace_preserves_drawing_sculpt_and_eraser_order_including_mixed_sets() {
    use crate::brush_pack::{BrushExportTarget, RestoreBackupMode};
    use crate::{BrushLibraryAction, BrushSetFamily, ResolvedLibrary, SetKey};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let mixed_set = ResolvedLibrary::of(&s.tools).all_sets().iter().copied().find(|k| k.is_own()).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [DefaultBrushPreset::GPen as u32, DefaultBrushPreset::Smudge as u32].into(),
        destination: mixed_set,
        index: None,
    }).unwrap();

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Eraser }).unwrap();
    let own_eraser = ResolvedLibrary::of(&s.tools).all_sets().iter().copied().find(|&k| k.is_own() && k != mixed_set).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [DefaultBrushPreset::Eraser as u32].into(),
        destination: own_eraser,
        index: None,
    }).unwrap();

    let resolved = ResolvedLibrary::of(&s.tools);
    let after_blend = resolved.sets_of_family(BrushSetFamily::Sculpt).iter().copied().skip_while(|&k| k != SetKey::Builtin(ToolGroup::Blend)).nth(1);
    let first_eraser = resolved.sets_of(Tool::Eraser).first().copied();
    let english = &Localizer::shared(UiLanguage::English);
    s.try_mutate_session(|m| m.tools.move_sets(&[mixed_set], crate::LibraryKey::Main, after_blend, english)).unwrap();
    s.try_mutate_session(|m| m.tools.move_sets(&[SetKey::Builtin(ToolGroup::Pen)], crate::LibraryKey::Main, Some(SetKey::Builtin(ToolGroup::Pencil)), english)).unwrap();
    s.try_mutate_session(|m| m.tools.move_sets(&[own_eraser], crate::LibraryKey::Main, first_eraser, english)).unwrap();
    s.refresh_tools();

    let expected_drawing = ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Drawing).to_vec();
    let expected_sculpt = ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Sculpt).to_vec();
    let expected_eraser = ResolvedLibrary::of(&s.tools).sets_of(Tool::Eraser).to_vec();
    assert!(
        expected_sculpt.iter().position(|&k| k == SetKey::Builtin(ToolGroup::Blend))
            < expected_sculpt.iter().position(|&k| k == mixed_set)
    );
    assert_eq!(expected_eraser[0], own_eraser);

    brush_library(&mut s, BrushLibraryAction::RequestExport { target: BrushExportTarget::LibraryBackup }).unwrap();
    let backup = s.tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &s.state.localization).unwrap();
    assert!(!backup.library.as_ref().unwrap().set_order.is_empty());

    let mut fresh = session(Platform::Gtk);
    brush_library(&mut fresh, BrushLibraryAction::OpenLibrary).unwrap();
    brush_library(&mut fresh, BrushLibraryAction::CommitRestoreBackup {
        pack: Box::new(backup),
        mode: RestoreBackupMode::Replace,
        skipped: Vec::new(),
    }).unwrap();
    let after = ResolvedLibrary::of(&fresh.tools);
    assert_eq!(after.sets_of_family(BrushSetFamily::Drawing), expected_drawing.as_slice());
    assert_eq!(after.sets_of_family(BrushSetFamily::Sculpt), expected_sculpt.as_slice());
    assert_eq!(after.sets_of(Tool::Eraser), expected_eraser.as_slice());
}

#[test]
fn direct_import_reports_file_notes_and_skipped_files_with_undo() {
    use crate::brush_pack::{
        BrushArchiveKind, BrushArchiveManifest, BrushImportNote, ImportPackFilePlan,
        ImportPackSkipped, PackBrush, PortableBrushRef,
    };
    use crate::{BrushLibraryAction, NoticeActionId, ResolvedLibrary};

    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let make_pack = |name: &str| BrushArchiveManifest {
        kind: BrushArchiveKind::Pack,
        brushes: vec![PackBrush {
            uid: PortableId::random(),
            base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
            name: name.into(),
            set: None,
            settings: Default::default(), colors: Default::default(), curves: Default::default(),
            tip: None, second_tip: None, texture: None, brush_type: None, options: None, meta: None,
        }],
        ..BrushArchiveManifest::empty(BrushArchiveKind::Pack)
    }.into_pack().unwrap();

    let note = BrushImportNote::AbrMissingTips { count: 2 };
    brush_library(&mut s, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan {
            source_name: "vintage.abr".into(),
            pack: make_pack("Vintage Ink"),
            notes: vec![note.clone()],
        }],
        skipped: Vec::new(),
    }).unwrap();
    let notice = s.state.notice.clone().expect("notice for single file with notes");
    assert!(notice.text.contains("vintage.abr"), "{}", notice.text);
    assert!(notice.text.contains(&note.message(&loc)), "{}", notice.text);
    assert!(notice.actions.iter().any(|a| a.id == NoticeActionId::Undo));
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(ResolvedLibrary::of(&s.tools).all_sets().iter().all(|k| !k.is_own()));

    brush_library(&mut s, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan {
            source_name: "good.capybrushes".into(),
            pack: make_pack("Good Brush"),
            notes: Vec::new(),
        }],
        skipped: vec![ImportPackSkipped {
            source_name: "corrupt.capybrushes".into(),
            reason: "This brush file could not be read".into(),
        }],
    }).unwrap();
    let mixed_notice = s.state.notice.clone().expect("notice for mixed good and bad drop");
    let mixed_lines: Vec<&str> = mixed_notice.text.lines().collect();
    assert_eq!(mixed_lines.len(), 2, "summary and refused file must be separated by a newline: {:?}", mixed_notice.text);
    assert!(mixed_lines[0].contains("Imported"), "{mixed_lines:?}");
    assert!(mixed_lines[1].contains("corrupt.capybrushes"), "{mixed_lines:?}");
    assert!(mixed_lines[1].contains("could not be read"), "{mixed_lines:?}");
    assert!(mixed_notice.actions.iter().any(|a| a.id == NoticeActionId::Undo));
    s.dispatch(UiAction::Notice { id: mixed_notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(ResolvedLibrary::of(&s.tools).all_sets().iter().all(|k| !k.is_own()));
}

#[test]
fn a_brush_that_only_the_app_keeps_is_named_and_left_out_of_a_shared_pack() {
    use crate::brush_pack::{BrushExportTarget, BrushLibraryHostRequest};
    use crate::{BrushLibraryAction, HostRequestKind, SetKey};
    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let mut editing = s.editing_state();
    let [pen, blur] = [DefaultBrushPreset::GPen, DefaultBrushPreset::Blur].map(|preset| editing.tools.duplicate(preset as u32, &loc).unwrap());
    s.restore_editing(editing);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let set = SetKey::Own(*s.tools.sets.keys().last().unwrap());
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [pen, blur].into(), destination: set, index: None }).unwrap();
    let named = format!("Can't be shared: {}. To save a copy, use Back Up Brushes.", s.tools.label(blur, &loc).unwrap());
    let asked = |s: &UiSession<Recorder>| s.state.requests.iter().filter(|r| matches!(&r.kind, HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::Export { .. } })).count();

    assert_eq!(brush_library(&mut s, BrushLibraryAction::RequestExport { target: BrushExportTarget::Brush { id: blur } }).unwrap_err(), named);
    assert_eq!(asked(&s), 0, "no file for a brush that can't be shared");
    brush_library(&mut s, BrushLibraryAction::RequestExport { target: BrushExportTarget::Set { set } }).unwrap();
    assert_eq!((asked(&s), s.state.notice.as_ref().unwrap().text.to_string()), (1, named));
    let pack = s.tools.capture_brush_pack(&BrushExportTarget::Set { set }, &loc).unwrap();
    assert_eq!(pack.brushes.iter().map(|brush| brush.recipe.id()).collect::<Vec<_>>(), [s.tools.own_brush_uid(pen)]);
    let backup = s.tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
    assert_eq!(backup.brushes.len(), 2);
}

#[test]
fn import_and_show_reveal_set_from_anchored_closed_and_phone_entry_points() {
    use crate::brush_pack::{BrushArchiveKind, BrushArchiveManifest, ImportPackFilePlan, PackBrush, PortableBrushRef};
    use crate::{BrushLibraryAction, BrushSetFamily, NoticeActionId, ResolvedLibrary};

    let make_pack = |base: DefaultBrushPreset, name: &str| BrushArchiveManifest {
        kind: BrushArchiveKind::Pack,
        brushes: vec![PackBrush {
            uid: PortableId::random(),
            base: PortableBrushRef::Builtin(base),
            name: name.into(),
            set: None,
            settings: Default::default(), colors: Default::default(), curves: Default::default(),
            tip: None, second_tip: None, texture: None, brush_type: None, options: None, meta: None,
        }],
        ..BrushArchiveManifest::empty(BrushArchiveKind::Pack)
    }.into_pack().unwrap();

    let mut sketch = session(Platform::Gtk);
    sketch.set_viewport([1280.0, 900.0], [1280, 900]).unwrap();
    sketch.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Gtk), ..Default::default() }),
    }).unwrap();
    let brush_hdr = sketch.state.workspace.layout.header.entries()
        .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } }).unwrap().id;
    let sculpt_hdr = sketch.state.workspace.layout.header.entries()
        .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Sculpt } }).unwrap().id;
    sketch.dispatch(UiAction::MeasureHeader {
        height: 48.0,
        items: vec![
            HeaderItemBounds { id: brush_hdr, bounds: Bounds { x: 800.0, y: 4.0, width: 40.0, height: 40.0 } },
            HeaderItemBounds { id: sculpt_hdr, bounds: Bounds { x: 850.0, y: 4.0, width: 40.0, height: 40.0 } },
        ], menu: None,
    }).unwrap();
    sketch.dispatch(UiAction::ActivateHeaderItem { id: brush_hdr }).unwrap();
    assert_eq!(sketch.state.customization.drawer.as_ref().and_then(|d| d.brush_family()), Some(BrushSetFamily::Drawing));
    assert_eq!(library_view(&sketch).eyebrow.as_ref(), "Brushes");

    brush_library(&mut sketch, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan {
            source_name: "liquify-pack.capybrushes".into(),
            pack: make_pack(DefaultBrushPreset::LiquifyPush, "Soft Push"),
            notes: Vec::new(),
        }],
        skipped: Vec::new(),
    }).unwrap();
    assert_eq!(sketch.state.customization.drawer.as_ref().and_then(|d| d.brush_family()), Some(BrushSetFamily::Sculpt));
    let liquify_set = library_view(&sketch).active_set().expect("imported liquify set stays selected");
    assert_eq!(library_view(&sketch).eyebrow.as_ref(), "Blenders");
    assert_eq!(library_view(&sketch).add_menu(sketch.localization()).title, "Blenders");
    assert_eq!(CommandId::Sculpt.localized_label(sketch.localization()).as_ref(), "Sculpt");
    assert_eq!(ResolvedLibrary::of(&sketch.tools).primary_family_of_set(liquify_set), Some(BrushSetFamily::Sculpt));
    sketch.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
    assert_eq!(library_view(&sketch).eyebrow.as_ref(), "Brushes");
    assert_eq!(library_view(&sketch).add_menu(sketch.localization()).title, "Brushes");

    sketch.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    sketch.dispatch(UiAction::ActivateHeaderItem { id: brush_hdr }).unwrap();
    if sketch.state.customization.drawer.is_none() {
        sketch.dispatch(UiAction::ActivateHeaderItem { id: brush_hdr }).unwrap();
    }
    brush_library(&mut sketch, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan {
            source_name: "eraser-pack.capybrushes".into(),
            pack: make_pack(DefaultBrushPreset::Eraser, "Kneaded Eraser"),
            notes: Vec::new(),
        }],
        skipped: Vec::new(),
    }).unwrap();
    assert_eq!(sketch.state.customization.drawer.as_ref().and_then(|d| d.brush_family()), Some(crate::BrushSetFamily::Eraser));
    assert!(sketch.state.brush_settings.as_ref().unwrap().anchored);
    assert_eq!(library_view(&sketch).eyebrow.as_ref(), "Erasers");
    assert!(library_view(&sketch).active_set().is_some_and(|k| k.is_own()));
    let erasers = library_view(&sketch);
    assert_eq!(erasers.rows[..2], [crate::LibrarySideRow::Recent, crate::LibrarySideRow::Set(0)]);
    assert!(!erasers.sets[0].movable && erasers.sets[1..].iter().all(|set| set.movable) && !erasers.sets[1].steps.up);

    let show_again = |s: &mut UiSession<Recorder>| {
        assert!(s.state.notice.as_ref().unwrap().actions.iter().all(|action| action.id == NoticeActionId::Undo), "the import is in view");
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
        for command in [CommandId::Undo, CommandId::Redo] { s.dispatch(UiAction::Invoke { command }).unwrap(); }
        assert!(s.state.brush_settings.is_none());
        let id = s.state.notice.as_ref().unwrap().id;
        s.dispatch(UiAction::Notice { id, accept: true, action: Some(NoticeActionId::ShowBrushes) }).unwrap();
    };
    let mut closed = session(Platform::Gtk);
    assert!(closed.state.brush_settings.is_none());
    brush_library(&mut closed, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan {
            source_name: "ink-pack.capybrushes".into(),
            pack: make_pack(DefaultBrushPreset::GPen, "Closed Import"),
            notes: Vec::new(),
        }],
        skipped: Vec::new(),
    }).unwrap();
    let closed_set = library_view(&closed).active_set().expect("closed import opens and selects set");
    show_again(&mut closed);
    assert_eq!(library_view(&closed).active_set(), Some(closed_set));

    closed.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    for command in [CommandId::Undo, CommandId::Redo] { closed.dispatch(UiAction::Invoke { command }).unwrap(); }
    let mut next = session(Platform::Gtk);
    next.inherit_window_state(&closed).unwrap();
    let id = next.state.notice.as_ref().unwrap().id;
    next.dispatch(UiAction::Notice { id, accept: true, action: Some(NoticeActionId::ShowBrushes) }).unwrap();
    assert_eq!(library_view(&next).active_set(), Some(closed_set), "Show opens the brushes from the next drawing too");

    let mut phone = session(Platform::Android);
    phone.mutate_session(|m| m.workspace.layout = WorkspacePreset::Illustrator.layout(Platform::Android)).unwrap();
    phone.state.phone.preset = WorkspacePreset::Illustrator;
    phone.set_viewport([412.0, 915.0], [412, 915]).unwrap();
    let phone_brush_tile = phone.state.effective_phone_grid().tiles.iter()
        .find(|t| t.kind == crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush })).unwrap().id;
    phone.dispatch(UiAction::Phone { action: crate::PhoneAction::Tool { tile: phone_brush_tile } }).unwrap();
    if phone.state.customization.drawer.is_none() {
        phone.dispatch(UiAction::Phone { action: crate::PhoneAction::Tool { tile: phone_brush_tile } }).unwrap();
    }
    assert_eq!(phone.state.customization.drawer.as_ref().and_then(|d| d.brush_family()), Some(BrushSetFamily::Drawing));
    brush_library(&mut phone, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan {
            source_name: "phone-sculpt.capybrushes".into(),
            pack: make_pack(DefaultBrushPreset::Smudge, "Phone Blend"),
            notes: Vec::new(),
        }],
        skipped: Vec::new(),
    }).unwrap();
    assert_eq!(phone.state.customization.drawer.as_ref().and_then(|d| d.brush_family()), Some(BrushSetFamily::Sculpt));
    let phone_set = library_view(&phone).active_set().expect("phone imported set selected");
    assert!(phone_set.is_own());
    show_again(&mut phone);
    assert_eq!(library_view(&phone).active_set(), Some(phone_set));
}

#[test]
fn viewed_set_reconciles_after_move_type_change_undo_and_redo() {
    use crate::{BrushLibraryAction, BrushSettingsAction, BrushType, ResolvedLibrary, SetKey};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let mixed = ResolvedLibrary::of(&s.tools).all_sets().iter().copied().find(|k| k.is_own()).unwrap();
    let gpen = DefaultBrushPreset::GPen as u32;
    let smudge = DefaultBrushPreset::Smudge as u32;
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [gpen, smudge].into(),
        destination: mixed,
        index: None,
    }).unwrap();
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: mixed }).unwrap();
    assert_eq!(library_view(&s).active_set(), Some(mixed));

    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [gpen].into(),
        destination: SetKey::Builtin(ToolGroup::Pen),
        index: None,
    }).unwrap();
    let view_after_move = library_view(&s);
    assert_eq!(view_after_move.active_set(), Some(SetKey::Builtin(ToolGroup::Pen)));
    assert!(view_after_move.set_menu(SetKey::Builtin(ToolGroup::Pen), &s.state.localization).is_some());

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    let after_undo = library_view(&s);
    let undo_set = after_undo.active_set().unwrap();
    assert!(after_undo.sets.iter().any(|row| row.key == undo_set));

    brush_settings(&mut s, BrushSettingsAction::Redo).unwrap();
    let after_redo = library_view(&s);
    let redo_set = after_redo.active_set().unwrap();
    assert!(after_redo.sets.iter().any(|row| row.key == redo_set));

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Brush }).unwrap();
    let single_set = ResolvedLibrary::of(&s.tools).all_sets().iter().copied().find(|&k| k.is_own() && k != mixed).unwrap();
    let pb = DefaultBrushPreset::Bright as u32;
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [pb].into(), destination: single_set, index: None }).unwrap();
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: single_set }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::SetType { brush_type: BrushType::Blender }).unwrap();
    let after_type = library_view(&s);
    let active_after_type = after_type.active_set().unwrap();
    assert_eq!(active_after_type, single_set);
    assert!(after_type.sets.iter().any(|row| row.key == active_after_type));
}

#[test]
fn legacy_layouts_without_family_layouts_preserves_explicit_order() {
    use crate::{BrushSetFamily, ResolvedLibrary, SetKey};

    let loc = Localizer::shared(UiLanguage::English);
    let legacy_json = serde_json::json!({
        "version": 1,
        "tools": {
            "layouts": {
                "brush": ["builtin:oil", "builtin:pen"]
            }
        }
    }).to_string();
    let restored = EditingState::restore(&legacy_json, &loc);
    let drawing = ResolvedLibrary::of(&restored.tools).sets_of_family(BrushSetFamily::Drawing).to_vec();
    let oil_idx = drawing.iter().position(|&k| k == SetKey::Builtin(ToolGroup::Oil)).unwrap();
    let pen_idx = drawing.iter().position(|&k| k == SetKey::Builtin(ToolGroup::Pen)).unwrap();
    assert!(oil_idx < pen_idx, "expected Oil before Pen in {drawing:?}");

    let family_wins_json = serde_json::json!({
        "version": 1,
        "tools": {
            "layouts": {
                "brush": ["builtin:oil", "builtin:pen"]
            },
            "family_layouts": {
                "drawing": ["builtin:pen", "builtin:oil"]
            }
        }
    }).to_string();
    let family_restored = EditingState::restore(&family_wins_json, &loc);
    let family_drawing = ResolvedLibrary::of(&family_restored.tools).sets_of_family(BrushSetFamily::Drawing).to_vec();
    let f_oil = family_drawing.iter().position(|&k| k == SetKey::Builtin(ToolGroup::Oil)).unwrap();
    let f_pen = family_drawing.iter().position(|&k| k == SetKey::Builtin(ToolGroup::Pen)).unwrap();
    assert!(f_pen < f_oil, "family_layouts must take precedence over layouts: {family_drawing:?}");
}

#[test]
fn begin_rename_set_selects_unselected_set_including_from_recent() {
    use crate::{BrushLibraryAction, ResolvedLibrary};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let own_a = ResolvedLibrary::of(&s.tools).all_sets().iter().copied().find(|k| k.is_own()).unwrap();
    brush_library(&mut s, BrushLibraryAction::RenameSet { set: own_a, name: "Alpha".into() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let own_b = ResolvedLibrary::of(&s.tools).all_sets().iter().copied().find(|&k| k.is_own() && k != own_a).unwrap();
    brush_library(&mut s, BrushLibraryAction::RenameSet { set: own_b, name: "Beta".into() }).unwrap();

    brush_library(&mut s, BrushLibraryAction::SelectSet { set: own_a }).unwrap();
    brush_library(&mut s, BrushLibraryAction::BeginRenameSet { set: own_b }).unwrap();
    let view = library_view(&s);
    assert_eq!(view.active_set(), Some(own_b));
    assert_eq!(view.renaming_set(), Some(own_b));

    brush_library(&mut s, BrushLibraryAction::SelectRecent).unwrap();
    assert_eq!(library_view(&s).active_set(), None);
    brush_library(&mut s, BrushLibraryAction::BeginRenameSet { set: own_a }).unwrap();
    let from_recent = library_view(&s);
    assert_eq!(from_recent.active_set(), Some(own_a));
    assert_eq!(from_recent.renaming_set(), Some(own_a));
}

#[test]
fn populated_set_placement_uses_fixed_tie_order_not_creation_tool() {
    use crate::{BrushLibraryAction, ResolvedLibrary};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let from_pen = ResolvedLibrary::of(&s.tools).all_sets().iter().copied().find(|k| k.is_own()).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pencil }).unwrap();
    let from_pencil = ResolvedLibrary::of(&s.tools).all_sets().iter().copied().find(|&k| k.is_own() && k != from_pen).unwrap();

    assert_eq!(ResolvedLibrary::of(&s.tools).primary_tool_of_set(from_pen), Some(Tool::Pen));
    assert_eq!(ResolvedLibrary::of(&s.tools).primary_tool_of_set(from_pencil), Some(Tool::Pencil));
    for set in [from_pen, from_pencil] { brush_library(&mut s, BrushLibraryAction::ShowSetUnder { set, tool: None }).unwrap(); }

    let gpen = DefaultBrushPreset::GPen as u32;
    let pencil = DefaultBrushPreset::Pencil as u32;
    brush_library(&mut s, BrushLibraryAction::CopyBrushes { ids: [gpen, pencil].into(), destination: from_pen, index: None }).unwrap();
    brush_library(&mut s, BrushLibraryAction::CopyBrushes { ids: [gpen, pencil].into(), destination: from_pencil, index: None }).unwrap();

    let resolved = ResolvedLibrary::of(&s.tools);
    assert_eq!(resolved.tools_of_set(from_pen), resolved.tools_of_set(from_pencil));
    assert_eq!(resolved.primary_tool_of_set(from_pen), resolved.primary_tool_of_set(from_pencil));
}

#[test]
fn backup_always_carries_default_order_across_delete_and_replace() {
    use crate::brush_pack::{BrushExportTarget, RestoreBackupMode};
    use crate::{BrushLibraryAction, BrushSetFamily, ResolvedLibrary};

    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let set_a = ResolvedLibrary::of(&s.tools).all_sets().iter().copied().find(|k| k.is_own()).unwrap();
    brush_library(&mut s, BrushLibraryAction::RenameSet { set: set_a, name: "Set A".into() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let set_b = ResolvedLibrary::of(&s.tools).all_sets().iter().copied().find(|&k| k.is_own() && k != set_a).unwrap();
    brush_library(&mut s, BrushLibraryAction::RenameSet { set: set_b, name: "Set B".into() }).unwrap();

    assert!(s.tools.set_order.is_empty());
    brush_library(&mut s, BrushLibraryAction::RequestExport { target: BrushExportTarget::LibraryBackup }).unwrap();
    let backup = s.tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
    assert!(!backup.library.as_ref().unwrap().set_order.is_empty());

    delete_set(&mut s, set_a).unwrap();
    brush_library(&mut s, BrushLibraryAction::CommitRestoreBackup {
        pack: Box::new(backup),
        mode: RestoreBackupMode::Replace,
        skipped: Vec::new(),
    }).unwrap();

    let resolved = ResolvedLibrary::of(&s.tools);
    let drawing_labels: Vec<String> = resolved.sets_of_family(BrushSetFamily::Drawing)
        .iter()
        .map(|&k| resolved.set_label(&s.tools, k, &loc).to_string())
        .collect();
    let pos_a = drawing_labels.iter().position(|name| name == "Set A").expect("Set A restored");
    let pos_b = drawing_labels.iter().position(|name| name == "Set B").expect("Set B restored");
    assert!(pos_a < pos_b, "expected Set A before Set B after Replace: {drawing_labels:?}");
}

#[test]
fn direct_import_puts_refused_filenames_before_notes_in_first_lines() {
    use crate::brush_pack::{
        BrushArchiveKind, BrushArchiveManifest, BrushImportNote, ImportPackFilePlan,
        ImportPackSkipped, PackBrush, PortableBrushRef,
    };
    use crate::{BrushLibraryAction, NoticeActionId};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let pack = BrushArchiveManifest {
        kind: BrushArchiveKind::Pack,
        name: Some("Noisy Pack".into()),
        brushes: vec![PackBrush {
            uid: PortableId::random(),
            base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
            name: "Imported Brush".into(),
            set: None,
            settings: Default::default(), colors: Default::default(), curves: Default::default(),
            tip: None, second_tip: None, texture: None, brush_type: None, options: None, meta: None,
        }],
        ..BrushArchiveManifest::empty(BrushArchiveKind::Pack)
    }.into_pack().unwrap();
    let notes = vec![
        BrushImportNote::AbrMissingTips { count: 3 },
        BrushImportNote::AbrMissingTextures { count: 2 },
        BrushImportNote::AbrUnsupportedDynamics,
        BrushImportNote::AbrWetEdgesApproximate,
    ];
    brush_library(&mut s, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan {
            source_name: "noisy.abr".into(),
            pack,
            notes,
        }],
        skipped: vec![
            ImportPackSkipped { source_name: "damaged-one.capybrushes".into(), reason: "Couldn’t read this brush file.".into() },
            ImportPackSkipped { source_name: "damaged-two.capybrushes".into(), reason: "Couldn’t read this brush file.".into() },
        ],
    }).unwrap();

    let notice = s.state.notice.clone().expect("import notice");
    let lines: Vec<&str> = notice.text.lines().collect();
    assert!(lines.len() >= 4, "expected multiline notice: {:?}", notice.text);
    assert!(lines[1].contains("damaged-one.capybrushes"), "{lines:?}");
    assert!(lines[2].contains("damaged-two.capybrushes"), "{lines:?}");
    let bad2_pos = notice.text.find("damaged-two.capybrushes").unwrap();
    let note_pos = notice.text.find("noisy.abr").unwrap();
    assert!(bad2_pos < note_pos, "refused files must precede notes: {:?}", notice.text);
    assert!(notice.actions.iter().any(|a| a.id == NoticeActionId::Undo));
}

#[test]
fn undo_and_redo_follow_moved_brush_when_viewed_set_leaves_family() {
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary, SetKey};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let smudge = DefaultBrushPreset::Smudge as u32;
    let pencil = DefaultBrushPreset::Pencil as u32;

    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Blend }).unwrap();
    let smudge_set = ResolvedLibrary::of(&s.tools).all_sets().iter().copied().find(|k| k.is_own()).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [smudge].into(),
        destination: smudge_set,
        index: None,
    }).unwrap();

    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [pencil].into(),
        destination: smudge_set,
        index: None,
    }).unwrap();
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: smudge_set }).unwrap();
    assert_eq!(library_view(&s).active_set(), Some(smudge_set));

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(library_view(&s).active_set(), Some(SetKey::Builtin(ToolGroup::Pencil)));

    brush_settings(&mut s, BrushSettingsAction::Redo).unwrap();
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: smudge_set }).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes {
        ids: [pencil].into(),
        destination: SetKey::Builtin(ToolGroup::Pencil),
        index: None,
    }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: smudge_set }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Redo).unwrap();
    assert_eq!(library_view(&s).active_set(), Some(SetKey::Builtin(ToolGroup::Pencil)));
}

#[test]
fn retyping_brush_keeps_set_family_and_sculpt_always_opens() {
    use crate::{BrushSetFamily, BrushSettingsAction, BrushType, ResolvedLibrary, SetKey};

    let sketch_with_sculpt = || {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState {
                layout: WorkspacePreset::Painter.layout(Platform::Gtk),
                ..WorkspaceState::default()
            }),
        }).unwrap();
        let brush_id = s.state.workspace.layout.header.entries().find(|e| {
            e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } }
        }).unwrap().id;
        let sculpt_id = s.state.workspace.layout.header.entries().find(|e| {
            e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Sculpt } }
        }).unwrap().id;
        s.dispatch(UiAction::MeasureHeader {
            height: 60.,
            items: vec![
                HeaderItemBounds { id: brush_id, bounds: Bounds { x: 750., y: 0., width: 40., height: 60. } },
                HeaderItemBounds { id: sculpt_id, bounds: Bounds { x: 800., y: 0., width: 40., height: 60. } },
            ], menu: None,
        }).unwrap();
        (s, brush_id, sculpt_id)
    };

    let gpen = DefaultBrushPreset::GPen as u32;
    let pencil = DefaultBrushPreset::Pencil as u32;
    let blender = DefaultBrushPreset::SoftBlender as u32;
    assert_eq!(gpen, 1);

    let (mut s, brush_id, sculpt_id) = sketch_with_sculpt();
    s.dispatch(UiAction::SelectBrush { id: gpen }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Open).unwrap();
    brush_settings(&mut s, BrushSettingsAction::SetType { brush_type: BrushType::Blender }).unwrap();
    assert_eq!(BrushType::of(s.engine.configured_brush()), Some(BrushType::Blender));
    assert!(s.command(CommandId::DrawingBrush).selected);
    assert!(!s.command(CommandId::Sculpt).selected);
    assert_eq!(s.tools.drawing, Some(gpen));
    assert_ne!(s.tools.sculpt, Some(gpen));
    assert_ne!(s.tools.tools.get(&Tool::Blend), Some(&gpen));

    s.dispatch(UiAction::SelectBrush { id: pencil }).unwrap();
    s.dispatch(UiAction::ActivateHeaderItem { id: sculpt_id }).unwrap();
    let resolved = ResolvedLibrary::of(&s.tools);
    let opened_set = resolved.set_of(s.state.brush.preset).unwrap();
    assert!(resolved.set_in_family(opened_set, BrushSetFamily::Sculpt));
    assert!(s.command(CommandId::Sculpt).selected);
    s.dispatch(UiAction::ActivateHeaderItem { id: sculpt_id }).unwrap();
    assert_eq!(s.state.customization.drawer.as_ref().and_then(|d| d.brush_family()), Some(BrushSetFamily::Sculpt));

    s.dispatch(UiAction::SelectBrush { id: blender }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Open).unwrap();
    brush_settings(&mut s, BrushSettingsAction::SetType { brush_type: BrushType::Ink }).unwrap();
    assert_eq!(BrushType::of(s.engine.configured_brush()), Some(BrushType::Ink));
    assert!(s.command(CommandId::Sculpt).selected);
    assert!(!s.command(CommandId::DrawingBrush).selected);
    assert_eq!(s.tools.sculpt, Some(blender));
    assert_ne!(s.tools.drawing, Some(blender));
    s.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();
    let resolved = ResolvedLibrary::of(&s.tools);
    assert!(resolved.set_in_family(resolved.set_of(s.state.brush.preset).unwrap(), BrushSetFamily::Drawing));

    let saved = serde_json::json!({
        "version": 4,
        "preset": pencil,
        "tools": {
            "sculpt": gpen,
            "tools": { "blend": gpen },
            "brush_types": { "1": "blender" }
        }
    });
    let restored_editing = EditingState::restore(&saved.to_string(), &Localizer::shared(UiLanguage::English));

    restored_editing.validate().unwrap();
    assert_eq!(restored_editing.tools.brush_types.get(&gpen), Some(&BrushType::Blender));
    assert_ne!(restored_editing.tools.sculpt, Some(gpen));
    assert_ne!(restored_editing.tools.tools.get(&Tool::Blend), Some(&gpen));

    let (mut restored, _, sculpt_id) = sketch_with_sculpt();
    restored.restore_editing(restored_editing).unwrap();
    restored.dispatch(UiAction::ActivateHeaderItem { id: sculpt_id }).unwrap();
    let resolved = ResolvedLibrary::of(&restored.tools);
    let sculpt_set = resolved.set_of(restored.state.brush.preset).unwrap();
    assert!(resolved.set_in_family(sculpt_set, BrushSetFamily::Sculpt));
    assert_ne!(restored.state.brush.preset, gpen);
    restored.dispatch(UiAction::SelectBrush { id: gpen }).unwrap();
    assert_eq!(BrushType::of(restored.engine.configured_brush()), Some(BrushType::Blender));
    assert_eq!(resolved.set_of(gpen), Some(SetKey::Builtin(ToolGroup::Pen)));
    assert!(restored.command(CommandId::DrawingBrush).selected);

    let smudge = DefaultBrushPreset::Smudge as u32;
    brush_library(&mut restored, crate::BrushLibraryAction::MoveBrushes {
        ids: [smudge].into(),
        destination: SetKey::Builtin(ToolGroup::Pen),
        index: None,
    }).unwrap();
    restored.dispatch(UiAction::SelectBrush { id: smudge }).unwrap();
    assert!(restored.command(CommandId::DrawingBrush).selected);
    assert!(!restored.command(CommandId::Sculpt).selected);
    assert_ne!(restored.tools.sculpt, Some(smudge));
    restored.dispatch(UiAction::ActivateHeaderItem { id: sculpt_id }).unwrap();
    let resolved = ResolvedLibrary::of(&restored.tools);
    assert!(resolved.set_in_family(resolved.set_of(restored.state.brush.preset).unwrap(), BrushSetFamily::Sculpt));
    assert_ne!(restored.state.brush.preset, smudge);
}

#[test]
fn a_blotty_pen_remembered_in_the_ink_set_restores_in_the_pen_set_or_where_the_painter_put_it() {
    use crate::{ResolvedLibrary, SetKey};
    let english = Localizer::shared(UiLanguage::English);
    let blotty = DefaultBrushPreset::BlottyInk as u32;
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: blotty }).unwrap();
    let mut saved = serde_json::to_value(s.editing_state()).unwrap();
    saved["tools"]["groups"] = serde_json::to_value(std::collections::BTreeMap::from([(ToolGroup::Ink, blotty)])).unwrap();

    let restored = EditingState::restore(&saved.to_string(), &english);
    restored.tools.validate().unwrap();
    assert_eq!(restored.tools.group(ToolGroup::Ink), DefaultBrushPreset::Sumi as u32);
    assert_eq!(ResolvedLibrary::of(&restored.tools).set_of(blotty), Some(SetKey::Builtin(ToolGroup::Pen)));
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(restored).unwrap();
    assert_eq!(reopened.state.brush.preset, blotty);

    let ink = [DefaultBrushPreset::WetInk, DefaultBrushPreset::BlottyInk, DefaultBrushPreset::Fude, DefaultBrushPreset::FlyingWhite, DefaultBrushPreset::InkWash].map(|p| p as u32);
    saved["tools"]["members"] = serde_json::to_value(std::collections::BTreeMap::from([(SetKey::Builtin(ToolGroup::Ink), ink.to_vec())])).unwrap();
    let restored = EditingState::restore(&saved.to_string(), &english);
    restored.tools.validate().unwrap();
    assert_eq!(restored.tools.group(ToolGroup::Ink), blotty);
    assert_eq!(ResolvedLibrary::of(&restored.tools).brushes_of(SetKey::Builtin(ToolGroup::Ink)), ink.into_iter().chain(crate::tools::group_presets(ToolGroup::Ink).filter(|id| !ink.contains(id))).collect::<Vec<_>>());
    let mut reopened = session(Platform::Gtk);
    reopened.restore_editing(restored).unwrap();
    assert_eq!(reopened.state.brush.preset, blotty);
}

#[test]
fn fit_library_pictures_reimports_same_set_and_drops_originals_before_working_pictures() {
    use crate::brush_pack::{BrushPack, PackedBrush, fit_library_pictures};
    use crate::paper_library::{BrushAssetCapacity, sha256_hex};
    use layer_core::recipe::{Original, PictureUse, Source};
    use layer_core::tip_masks::{encode_tip_png, tip_asset_id, tip_identity};
    use std::collections::{BTreeMap, HashSet};

    let make_png = |fill: u8| {
        let png = encode_tip_png(16, 16, &[fill; 256]).unwrap();
        (sha256_hex(&png), png)
    };
    let (tip_a, tip_a_png) = make_png(10);
    let (tip_b, tip_b_png) = make_png(20);
    let (orig_a, orig_a_png) = make_png(30);
    let (orig_b, orig_b_png) = make_png(40);
    let make_brush = |name: &str, tip_fill: u8, tip_hash: &str, orig_hash: &str| {
        let mut snap = tools::defaults(DefaultBrushPreset::Paintbrush);
        let tip_id = tip_asset_id(&tip_identity(16, 16, &[tip_fill; 256]));
        snap.tip = layer_core::BrushTip::Masks {
            assets: [layer_core::AssetId::from(tip_id.as_str())].into(),
            order: layer_core::BrushTipOrder::Repeat,
        };
        let mut recipe = layer_core::recipe::from_snapshot(
            &snap,
            &PortableId::random().to_string(),
            name,
            layer_core::recipe::Tool::Brush,
            &|_| tip_hash.to_owned(),
        ).recipe;
        recipe.source = Some(Source {
            app: "procreate".into(),
            importer: "1".into(),
            original: Original {
                values: Default::default(),
                images: vec![["shape".into(), orig_hash.into()]],
                missing: Vec::new(),
            },
            second: None,
        });
        PackedBrush::try_from(&recipe).unwrap()
    };

    let base_pack = BrushPack {
        name: Some("Pair".into()),
        sets: Vec::new(),
        brushes: vec![
            make_brush("Alpha", 10, &tip_a, &orig_a),
            make_brush("Beta", 20, &tip_b, &orig_b),
        ],
        library: None,
        makes_library: false,
    };
    let base_pictures = BTreeMap::from([
        (tip_a.clone(), tip_a_png.clone()),
        (tip_b.clone(), tip_b_png.clone()),
        (orig_a.clone(), orig_a_png.clone()),
        (orig_b.clone(), orig_b_png.clone()),
    ]);

    let all_existing: HashSet<String> = base_pictures.keys().cloned().collect();
    let full_cap = BrushAssetCapacity { used_entries: 100, max_entries: 100, used_bytes: 1000, max_bytes: 1000 };
    let mut packs = vec![base_pack.clone()];
    let mut pictures = base_pictures.clone();
    assert_eq!(fit_library_pictures(&mut packs, &mut pictures, full_cap, &all_existing), Ok((0, 0)));
    assert_eq!(pictures.len(), 4);

    let working_bytes = (tip_a_png.len() + tip_b_png.len()) as u64;
    let entry_cap = BrushAssetCapacity { used_entries: 97, max_entries: 100, used_bytes: 0, max_bytes: 1 << 20 };
    let mut packs = vec![base_pack.clone()];
    let mut pictures = base_pictures.clone();
    let (entries, bytes) = fit_library_pictures(&mut packs, &mut pictures, entry_cap, &HashSet::new()).unwrap();
    assert_eq!((entries, bytes), (3, working_bytes + orig_a_png.len() as u64));
    assert!(pictures.contains_key(&tip_a) && pictures.contains_key(&tip_b) && pictures.contains_key(&orig_a));
    assert!(!pictures.contains_key(&orig_b));
    let alpha_src = packs[0].brushes[0].recipe.read("").unwrap().source.unwrap().original;
    let beta_src = packs[0].brushes[1].recipe.read("").unwrap().source.unwrap().original;
    assert_eq!(alpha_src.images, vec![["shape".to_owned(), orig_a.clone()]]);
    assert!(alpha_src.missing.is_empty());
    assert!(beta_src.images.is_empty());
    assert_eq!(beta_src.missing, vec!["shape".to_owned()]);
    assert!(!packs[0].brushes[1].recipe.pictures().iter().any(|(u, _)| *u == PictureUse::Original));

    let exact_working_cap = BrushAssetCapacity { used_entries: 0, max_entries: 100, used_bytes: 0, max_bytes: working_bytes };
    let mut packs = vec![base_pack.clone()];
    let mut pictures = base_pictures.clone();
    assert_eq!(fit_library_pictures(&mut packs, &mut pictures, exact_working_cap, &HashSet::new()), Ok((2, working_bytes)));
    assert_eq!(pictures.len(), 2);
    for brush in &packs[0].brushes {
        let src = brush.recipe.read("").unwrap().source.unwrap().original;
        assert!(src.images.is_empty());
        assert_eq!(src.missing, vec!["shape".to_owned()]);
    }

    let too_small_cap = BrushAssetCapacity { used_entries: 0, max_entries: 1, used_bytes: 0, max_bytes: 1 << 20 };
    let mut packs = vec![base_pack];
    let mut pictures = base_pictures;
    assert_eq!(fit_library_pictures(&mut packs, &mut pictures, too_small_cap, &HashSet::new()), Err((2, working_bytes)));
}

#[test]
fn importing_large_pack_preserves_order_and_deduplicates_names_once_per_set() {
    use crate::brush_pack::{BrushArchiveKind, BrushArchiveManifest, ImportPackFilePlan, PackBrush, PortableBrushRef};
    use crate::{BrushLibraryAction, ResolvedLibrary};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let loc = Localizer::shared(UiLanguage::English);
    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    manifest.name = Some("Big Import".into());
    for i in 0..1025usize {
        let name = if i < 10 { "Duplicate".to_owned() } else { format!("Brush {:04}", i - 10) };
        manifest.brushes.push(PackBrush {
            uid: PortableId::random(),
            base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
            name,
            set: None,
            settings: Default::default(), colors: Default::default(), curves: Default::default(),
            tip: None, second_tip: None, texture: None, brush_type: None, options: None, meta: None,
        });
    }
    let pack = manifest.into_pack().unwrap();
    brush_library(&mut s, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan { source_name: "big.capybrushes".into(), pack, notes: Vec::new() }],
        skipped: Vec::new(),
    }).unwrap();

    let resolved = ResolvedLibrary::of(&s.tools);
    let imported_set = resolved.all_sets().iter().copied().find(|k| k.is_own()).expect("own set");
    let names: Vec<String> = resolved.brushes_of(imported_set).iter().filter_map(|&id| s.tools.label(id, &loc).map(|n| n.to_string())).collect();
    assert_eq!(names.len(), 1025);
    let expected_dups: Vec<String> = std::iter::once("Duplicate".to_owned()).chain((2..=10).map(|n| format!("Duplicate {n}"))).collect();
    assert_eq!(&names[..10], expected_dups.as_slice());
    assert_eq!(names[10], "Brush 0000");
    assert_eq!(names[1024], "Brush 1014");
}

fn brush_set_painting_as_brush(s: &mut UiSession<Recorder>) -> (crate::SetKey, u32) {
    use crate::BrushLibraryAction;
    brush_library(s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let set = *crate::ResolvedLibrary::of(&s.tools).all_sets().iter().rfind(|set| set.is_own()).unwrap();
    brush_library(s, BrushLibraryAction::ShowSetUnder { set, tool: None }).unwrap();
    let presets = [DefaultBrushPreset::Bright, DefaultBrushPreset::Scrub, DefaultBrushPreset::GPen].map(|preset| preset as u32);
    brush_library(s, BrushLibraryAction::CopyBrushes { ids: presets.into(), destination: set, index: None }).unwrap();
    let first = crate::ResolvedLibrary::of(&s.tools).brushes_of(set)[0];
    (set, first)
}

fn lit_drawing_tools(s: &UiSession<Recorder>) -> Vec<CommandId> {
    [CommandId::Pen, CommandId::Pencil, CommandId::Brush, CommandId::Airbrush].into_iter().filter(|&id| s.command(id).selected).collect()
}

#[test]
fn a_set_shown_under_airbrush_stays_there_after_adding_brushes_saving_undo_and_a_backup() {
    use crate::brush_pack::{BrushExportTarget, RestoreBackupMode};
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary, SetKey};

    let loc = Localizer::shared(UiLanguage::English);
    let shown = |tools: &ToolMemory, set: SetKey| {
        let resolved = ResolvedLibrary::of(tools);
        crate::BrushSetFamily::Drawing.tools().iter().copied().filter(|&tool| resolved.sets_of(tool).contains(&set)).collect::<Vec<_>>()
    };
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let (set, brush) = brush_set_painting_as_brush(&mut s);
    assert_eq!(shown(&s.tools, set), [Tool::Brush]);
    brush_settings(&mut s, BrushSettingsAction::Close).unwrap();
    s.dispatch(UiAction::SelectBrush { id: brush }).unwrap();
    assert_eq!(lit_drawing_tools(&s), [CommandId::Brush]);
    assert_eq!(s.command(CommandId::Brush).icon, Some(tools::icon(DefaultBrushPreset::Bright as u32)));
    let painted = s.engine.configured_brush().clone();

    brush_library(&mut s, BrushLibraryAction::ShowSetUnder { set, tool: Some(Tool::Airbrush) }).unwrap();
    assert_eq!(shown(&s.tools, set), [Tool::Airbrush]);
    assert_eq!(lit_drawing_tools(&s), [CommandId::Airbrush]);
    let chip = s.state.tool_set.groups.iter().find(|item| item.selected).unwrap().icon;
    assert_eq!((s.command(CommandId::Airbrush).icon, chip), (Some(ToolGroup::Airbrush.icon()), ToolGroup::Airbrush.icon()));
    assert_eq!((s.state.brush.preset, s.state.brush.tool), (brush, Tool::Brush), "the brush paints as before");
    assert_eq!(*s.engine.configured_brush(), painted);
    let airbrushes = UiAction::SelectToolGroup { group: ToolGroup::Airbrush };
    let group_actions: Vec<_> = s.state.tool_set.groups.iter().map(|item| item.action.clone()).collect();
    assert!(group_actions.contains(&airbrushes) && group_actions.contains(&UiAction::SelectLibrarySet { set }));
    assert!(!group_actions.contains(&UiAction::SelectToolGroup { group: ToolGroup::Paint }));
    s.dispatch(airbrushes).unwrap();
    s.dispatch(UiAction::SelectBrush { id: brush }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Airbrush }).unwrap();
    assert_eq!(s.state.brush.preset, brush, "Airbrush returns to the brush last used under it");

    let unchanged = s.brush_history.latest_step_id();
    brush_library(&mut s, BrushLibraryAction::ShowSetUnder { set, tool: Some(Tool::Airbrush) }).unwrap();
    assert_eq!(s.brush_history.latest_step_id(), unchanged);

    brush_library(&mut s, BrushLibraryAction::OpenLibrary).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!((shown(&s.tools, set), lit_drawing_tools(&s)), (vec![Tool::Brush], vec![CommandId::Brush]));
    brush_settings(&mut s, BrushSettingsAction::Redo).unwrap();
    assert_eq!((shown(&s.tools, set), lit_drawing_tools(&s)), (vec![Tool::Airbrush], vec![CommandId::Airbrush]));

    let more = [DefaultBrushPreset::Bright, DefaultBrushPreset::Scrub, DefaultBrushPreset::Spotter].map(|preset| preset as u32);
    brush_library(&mut s, BrushLibraryAction::CopyBrushes { ids: more.into(), destination: set, index: None }).unwrap();
    assert_eq!(shown(&s.tools, set), [Tool::Airbrush]);

    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let restored = EditingState::restore(&saved, &loc);
    assert_eq!(shown(&restored.tools, set), [Tool::Airbrush]);
    let unreadable = EditingState::restore(&saved.replace(r#""show_under":"airbrush""#, r#""show_under":"palette knife""#), &loc);
    assert_eq!(shown(&unreadable.tools, set), [Tool::Brush]);
    let not_a_drawing_tool = EditingState::restore(&saved.replace(r#""show_under":"airbrush""#, r#""show_under":"blend""#), &loc);
    assert_eq!(shown(&not_a_drawing_tool.tools, set), [Tool::Brush]);

    brush_library(&mut s, BrushLibraryAction::RequestExport { target: BrushExportTarget::LibraryBackup }).unwrap();
    let backup = s.tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
    let mut fresh = session(Platform::Gtk);
    for mode in [RestoreBackupMode::Merge, RestoreBackupMode::Replace] {
        brush_library(&mut fresh, BrushLibraryAction::CommitRestoreBackup { pack: Box::new(backup.clone()), mode, skipped: Vec::new() }).unwrap();
        let restored_set = *ResolvedLibrary::of(&fresh.tools).all_sets().iter().find(|set| set.is_own()).unwrap();
        assert_eq!(shown(&fresh.tools, restored_set), [Tool::Airbrush]);
        brush_library(&mut fresh, BrushLibraryAction::ShowSetUnder { set: restored_set, tool: None }).unwrap();
        assert_eq!(shown(&fresh.tools, restored_set), [Tool::Brush]);
    }

    brush_library(&mut s, BrushLibraryAction::RequestExport { target: BrushExportTarget::Set { set } }).unwrap();
    let own_sets = |tools: &ToolMemory| tools.sets.keys().copied().collect::<Vec<_>>();
    let library = ResolvedLibrary::of(&s.tools).library_of(set);
    let SetKey::Own(own) = set else { panic!() };
    for (target, chosen) in [(BrushExportTarget::Set { set }, true), (BrushExportTarget::Library { library }, true), (BrushExportTarget::Set { set }, false)] {
        let mut shared = s.tools.capture_brush_pack(&target, &loc).unwrap();
        if !chosen { shared.sets[0].show_under = None; }
        let before = own_sets(&s.tools);
        brush_library(&mut s, BrushLibraryAction::CommitImportPack {
            files: vec![crate::brush_pack::ImportPackFilePlan { source_name: "set.capybrushes".into(), pack: shared, notes: Vec::new() }],
            skipped: Vec::new(),
        }).unwrap();
        let name = &s.tools.sets[&own].name;
        let imported = own_sets(&s.tools).into_iter().find(|id| !before.contains(id) && s.tools.sets[id].name.starts_with(name.as_str())).unwrap();
        let expected = if chosen { Tool::Airbrush } else { Tool::Brush };
        assert_eq!((s.tools.sets[&imported].show_under, shown(&s.tools, SetKey::Own(imported))), (chosen.then_some(Tool::Airbrush), vec![expected]), "{target:?}");
    }

    let before = own_sets(&s.tools);
    brush_library(&mut s, BrushLibraryAction::DuplicateSet { set }).unwrap();
    let copy = own_sets(&s.tools).into_iter().find(|id| !before.contains(id)).unwrap();
    assert_eq!(shown(&s.tools, SetKey::Own(copy)), [Tool::Airbrush]);
}

#[test]
fn a_toolbar_button_shows_the_picture_of_every_built_in_brush() {
    let tools = ToolMemory::default();
    let resolved = crate::ResolvedLibrary::of(&tools);
    for id in tools::brush_ids() { assert_eq!(resolved.button_icon(&tools, id), tools::icon(id), "{:?}", tools::preset(id)); }
}

#[test]
fn show_under_offers_the_drawing_tools_for_own_sets_and_leaves_blenders_in_place() {
    use crate::{BrushLibraryAction, BrushSetFamily, ResolvedLibrary, SetKey};

    let loc = Localizer::shared(UiLanguage::English);
    let show_under = |s: &UiSession<Recorder>, set| {
        let menu = s.brush_library_set_menu(set).unwrap();
        menu.sections.into_iter().flatten().find(|item| item.label == "Tool")
    };
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let (set, brush) = brush_set_painting_as_brush(&mut s);
    assert!(show_under(&s, SetKey::Builtin(ToolGroup::Pen)).is_none());
    for tool in [None, Some(Tool::Pencil)] {
        brush_library(&mut s, BrushLibraryAction::ShowSetUnder { set, tool }).unwrap();
        let menu = show_under(&s, set).unwrap();
        let items: Vec<_> = menu.sections.iter().flatten().map(|item| (item.label.as_str(), item.selected == Some(true))).collect();
        assert!(menu.enabled);
        assert_eq!(items, [("Automatic", tool.is_none()), ("Pen", false), ("Pencil", tool.is_some()), ("Paint Brush", false), ("Airbrush", false)]);
        assert_eq!(Some(library_view(&s).set_menu(set, &loc).unwrap()), s.brush_library_set_menu(set).ok());
    }

    let smudge = DefaultBrushPreset::Smudge as u32;
    for _ in 0..4 {
        brush_library(&mut s, BrushLibraryAction::CopyBrushes { ids: [smudge].into(), destination: set, index: None }).unwrap();
    }
    let resolved = ResolvedLibrary::of(&s.tools);
    assert_eq!(resolved.tools_of_set(set), [Tool::Pencil, Tool::Blend]);
    assert_eq!(resolved.brush_memory_tool(&s.tools, brush), Some(Tool::Pencil), "a drawing brush stays with the drawing tool of its set");
    assert_eq!(resolved.brush_memory_tool(&s.tools, *resolved.brushes_of(set).last().unwrap()), Some(Tool::Blend));

    let (blenders, empty) = (
        s.mutate_session(|m| m.tools.new_set(Tool::Blend, crate::LibraryKey::Main, &loc)).unwrap().unwrap(),
        s.mutate_session(|m| m.tools.new_set(Tool::Blend, crate::LibraryKey::Main, &loc)).unwrap().unwrap(),
    );
    brush_library(&mut s, BrushLibraryAction::CopyBrushes { ids: [smudge].into(), destination: blenders, index: None }).unwrap();
    assert!(!show_under(&s, blenders).unwrap().enabled);
    assert!(brush_library(&mut s, BrushLibraryAction::ShowSetUnder { set: blenders, tool: Some(Tool::Pen) }).is_err());
    assert!(brush_library(&mut s, BrushLibraryAction::ShowSetUnder { set, tool: Some(Tool::Blend) }).is_err());
    assert!(show_under(&s, empty).unwrap().enabled);
    brush_library(&mut s, BrushLibraryAction::ShowSetUnder { set: empty, tool: Some(Tool::Pen) }).unwrap();
    assert!(ResolvedLibrary::of(&s.tools).sets_of(Tool::Pen).contains(&empty));
    assert!(!ResolvedLibrary::of(&s.tools).sets_of_family(BrushSetFamily::Sculpt).contains(&empty));
}

fn library_backup(s: &mut UiSession<Recorder>) -> crate::brush_pack::BrushPack {
    let target = crate::brush_pack::BrushExportTarget::LibraryBackup;
    brush_library(s, crate::BrushLibraryAction::RequestExport { target: target.clone() }).unwrap();
    s.tools.capture_brush_pack(&target, &s.state.localization).unwrap()
}

fn restore_backup(s: &mut UiSession<Recorder>, backup: &crate::brush_pack::BrushPack, mode: crate::brush_pack::RestoreBackupMode) {
    brush_library(s, crate::BrushLibraryAction::CommitRestoreBackup { pack: Box::new(backup.clone()), mode, skipped: Vec::new() }).unwrap();
}

#[test]
fn a_restore_leaves_brushes_the_backup_lacks_alone_and_undo_gives_back_every_working_value() {
    use crate::brush_pack::RestoreBackupMode;
    use crate::BrushSettingsAction;

    let charcoal = DefaultBrushPreset::Charcoal as u32;
    let set = |s: &mut UiSession<Recorder>, values: &[(&str, f32)]| for &(id, value) in values {
        s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
    };
    let saved = |s: &UiSession<Recorder>, id: u32, key: &str| s.tools.overrides[&id][key];
    let mut s = open_brush_library(DefaultBrushPreset::Charcoal);
    set(&mut s, &[("size", 72.0), ("flow", 0.42)]);
    let backup = library_backup(&mut s);

    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    set(&mut s, &[("size", 84.0), ("flow", 0.55), ("grain_depth", 0.45)]);
    s.mutate_session(|m| m.tools.panel.insert(copy, vec!["size".into(), "flow".into()])).unwrap();
    s.dispatch(UiAction::SelectBrush { id: charcoal }).unwrap();
    set(&mut s, &[("size", 144.0), ("flow", 0.9)]);
    let before = s.tools.clone();

    for mode in [RestoreBackupMode::Replace, RestoreBackupMode::Merge] {
        restore_backup(&mut s, &backup, mode);
        assert_eq!((s.state.brush.diameter, saved(&s, charcoal, "size"), saved(&s, charcoal, "flow")), (72.0, 72.0, 0.42), "{mode:?}");
        assert_eq!((s.tools.values(copy), s.tools.panel.get(&copy)), (before.values(copy), before.panel.get(&copy)), "{mode:?} keeps the copy as it was");
        brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
        assert_eq!((s.state.brush.diameter, s.tools.values(charcoal)), (144.0, before.values(charcoal)), "{mode:?}");

        brush_settings(&mut s, BrushSettingsAction::Redo).unwrap();
        set(&mut s, &[("size", 90.0)]);
        brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
        assert_eq!((s.state.brush.diameter, saved(&s, charcoal, "flow")), (90.0, 0.9), "a size chosen after the restore stays");
        set(&mut s, &[("size", 144.0)]);
    }
}

#[test]
fn a_merge_puts_each_brush_where_the_backup_had_it_and_nowhere_else() {
    use crate::brush_pack::RestoreBackupMode;
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary, SetKey};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let copy = |s: &mut UiSession<Recorder>, name: &str| {
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
        brush_settings(s, BrushSettingsAction::Duplicate).unwrap();
        let id = s.state.brush.preset;
        brush_settings(s, BrushSettingsAction::Rename { id, name: name.into() }).unwrap();
        id
    };
    let new_set = |s: &mut UiSession<Recorder>| {
        brush_library(s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
        SetKey::Own(*s.tools.sets.keys().next_back().unwrap())
    };
    let move_to = |s: &mut UiSession<Recorder>, id: u32, destination: SetKey| {
        brush_library(s, BrushLibraryAction::MoveBrushes { ids: [id].into(), destination, index: None }).unwrap();
    };
    let (first, second) = (new_set(&mut s), new_set(&mut s));
    let (placed, at_home) = (copy(&mut s, "Placed"), copy(&mut s, "At home"));
    move_to(&mut s, placed, second);
    let home = ResolvedLibrary::of(&s.tools).set_of(at_home).unwrap();
    let backup = library_backup(&mut s);

    let newer = copy(&mut s, "Newer");
    for id in [placed, at_home, newer] { move_to(&mut s, id, first); }
    let before = s.tools.members.clone();
    restore_backup(&mut s, &backup, RestoreBackupMode::Merge);
    let places = |s: &UiSession<Recorder>| [placed, at_home, newer].map(|id| ResolvedLibrary::of(&s.tools).set_of(id).unwrap());
    assert_eq!(places(&s), [second, home, first]);
    let listed: Vec<u32> = s.tools.members.values().flatten().copied().collect();
    assert_eq!(listed.iter().collect::<std::collections::BTreeSet<_>>().len(), listed.len(), "no brush is listed in two sets");
    brush_library(&mut s, BrushLibraryAction::MoveSets { sets: vec![first], library: crate::LibraryKey::Main, before: None }).unwrap();
    assert_eq!(places(&s), [second, home, first], "changing the order of sets moves no brush");

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.tools.members, before);
}

#[test]
fn an_empty_set_goes_back_to_its_own_tool_after_a_restore() {
    use crate::brush_pack::RestoreBackupMode;
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary, SetKey};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let id = *s.tools.sets.keys().next().unwrap();
    let set = SetKey::Own(id);
    brush_library(&mut s, BrushLibraryAction::ShowSetUnder { set, tool: Some(Tool::Airbrush) }).unwrap();
    let backup = library_backup(&mut s);
    restore_backup(&mut s, &backup, RestoreBackupMode::Replace);
    brush_library(&mut s, BrushLibraryAction::ShowSetUnder { set, tool: None }).unwrap();
    assert!(ResolvedLibrary::of(&s.tools).sets_of(Tool::Pen).contains(&set));

    let mut older = backup;
    older.sets[0].tool = Tool::Airbrush;
    let before = s.tools.sets.clone();
    restore_backup(&mut s, &older, RestoreBackupMode::Merge);
    assert_eq!(s.tools.sets[&id].tool, Tool::Airbrush);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.tools.sets, before);
}

fn delete_set(s: &mut UiSession<Recorder>, set: crate::SetKey) -> Result<UiChange, String> {
    let brushes = crate::ResolvedLibrary::of(&s.tools).brushes_of(set).into();
    brush_library(s, crate::BrushLibraryAction::DeleteSet { set, brushes })
}

#[test]
fn delete_takes_only_the_brushes_the_menu_was_opened_on() {
    use crate::{BrushLibraryAction, BrushSettingsAction, SetKey};

    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let set = SetKey::Own(*s.tools.sets.keys().next().unwrap());
    let delete = |s: &UiSession<Recorder>| {
        let menu = s.brush_library_set_menu(set).unwrap();
        menu.sections.last().unwrap()[0].action.clone().unwrap()
    };
    let opened_empty = delete(&s);
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [copy].into(), destination: set, index: None }).unwrap();
    let filled = s.tools.clone();
    assert_eq!(s.dispatch(opened_empty).err(), Some(loc.text(MessageId::BRUSH_LIBRARY_CHANGED_IN_OTHER_WINDOW).to_string()));
    assert_eq!(*s.tools, filled);

    let opened_filled = delete(&s);
    s.dispatch(opened_filled).unwrap();
    assert!(!s.tools.exists(copy) && s.tools.sets.is_empty());
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(crate::ResolvedLibrary::of(&s.tools).brushes_of(set), [copy]);
}

#[test]
fn moving_a_brush_to_the_set_it_is_in_changes_nothing() {
    use crate::{BrushLibraryAction, SetKey};

    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let pen = SetKey::Builtin(ToolGroup::Pen);
    let brushes = crate::ResolvedLibrary::of(&s.tools).brushes_of(pen).to_vec();
    let elsewhere = DefaultBrushPreset::Pencil as u32;
    let (before, step) = (s.tools.clone(), s.brush_history.latest_step_id());
    let move_to_pen = |s: &mut UiSession<Recorder>, ids: &[u32]| {
        brush_library(s, BrushLibraryAction::MoveBrushes { ids: ids.into(), destination: pen, index: None }).unwrap();
    };
    move_to_pen(&mut s, &brushes[..1]);
    move_to_pen(&mut s, &brushes[..2]);
    assert_eq!((&*s.tools, s.brush_history.latest_step_id()), (&before, step));

    move_to_pen(&mut s, &[brushes[0], elsewhere]);
    let joined: Vec<u32> = brushes.iter().copied().chain([elsewhere]).collect();
    assert_eq!(crate::ResolvedLibrary::of(&s.tools).brushes_of(pen), joined, "only the brush from another set moves");
}
