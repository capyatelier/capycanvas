fn brush_settings(s: &mut UiSession<Recorder>, action: crate::BrushSettingsAction) -> Result<UiChange, String> {
    s.dispatch(UiAction::BrushSettings { action })
}

fn spacing<R: CanvasRenderer>(s: &UiSession<R>) -> f32 {
    tool_settings::value(s.engine.configured_brush(), "spacing").unwrap()
}

fn as_recipe(brush: &layer_core::BrushSnapshot) -> layer_core::recipe::Recipe {
    layer_core::recipe::from_snapshot(brush, &"0".repeat(32), "", layer_core::recipe::Tool::Brush, &crate::brush_recipes::picture_name).recipe
}

fn old_own_brush(base: u32, saved: serde_json::Value) -> (crate::tools::ToolMemory, u32) {
    let id = tools::OWN_BRUSH_FIRST;
    let mut own = serde_json::json!({"base": base, "name": "Mine"});
    own.as_object_mut().unwrap().extend(saved.as_object().unwrap().clone());
    let mut tools: crate::tools::ToolMemory = serde_json::from_value(serde_json::json!({"brushes": {id.to_string(): own}})).unwrap();
    tools.drop_unreadable();
    (tools, id)
}

fn read_again(pack: &crate::brush_pack::BrushPack) -> crate::brush_pack::BrushPack {
    let recipes = pack.brushes.iter().map(|brush| (brush.recipe.id().unwrap(), (brush.recipe.read("").unwrap().name, brush.recipe.clone())));
    crate::brush_pack::PackManifest::read(&pack.manifest().unwrap()).unwrap().pack(recipes.collect())
}

#[test]
fn duplicate_makes_an_own_brush_from_the_current_values_and_keeps_the_original() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let spray = DefaultBrushPreset::Spray as u32;
    let doubled = spacing(&s) * 2.;
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: doubled }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() }).unwrap();
    let edited = s.engine.configured_brush().clone();

    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = tools::OWN_BRUSH_FIRST;
    assert_eq!((s.state.brush.preset, s.state.brush.base, s.state.brush.tool), (copy, spray, Tool::Airbrush));
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!((view.preset, view.title.as_ref(), view.changes, view.own), (copy, "Spray Copy", 0, true));
    assert_eq!(as_recipe(s.engine.configured_brush()), as_recipe(&edited));
    assert_eq!(s.tools.panel.get(&copy), s.tools.panel.get(&spray));
    assert!(s.tools.overrides.contains_key(&spray), "the original keeps its edits");
    let listed = s.state.tool_set.subtools.last().unwrap();
    assert_eq!((listed.label.as_ref(), &listed.action, listed.selected, listed.preview), ("Spray Copy", &UiAction::SelectBrush { id: copy }, true, Some(copy)));
    assert_eq!(listed.icon, tools::icon(spray));
    assert!(s.state.tool_set.subtools.iter().take_while(|item| item.action != listed.action)
        .all(|item| matches!(item.action, UiAction::SelectBrush { id } if id < tools::OWN_BRUSH_FIRST)));

    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: doubled * 1.5 }).unwrap();
    assert_eq!(s.state.brush_settings.as_ref().unwrap().changes, 1);
    brush_settings(&mut s, BrushSettingsAction::ResetAll).unwrap();
    assert_eq!((s.state.brush_settings.as_ref().unwrap().changes, spacing(&s)), (0, doubled), "the copy resets to its own defaults");

    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    assert_eq!((s.state.brush.preset, s.state.brush_settings.as_ref().unwrap().title.as_ref()), (copy + 1, "Spray Copy 2"));
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    assert_eq!((s.state.brush.preset, s.state.brush_settings.as_ref().unwrap().title.as_ref()), (copy + 2, "Spray Copy 2 Copy"));
    assert_eq!(spacing(&s), doubled);
}

#[test]
fn save_as_new_moves_the_changes_into_a_new_brush() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let spray = DefaultBrushPreset::Spray as u32;
    let original = spacing(&s);
    assert!(brush_settings(&mut s, BrushSettingsAction::SaveAsNew).is_err(), "a brush without changes has nothing to save");
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: original * 2. }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::SaveAsNew).unwrap();
    let copy = tools::OWN_BRUSH_FIRST;
    assert_eq!((s.state.brush.preset, s.state.brush_settings.as_ref().unwrap().changes, spacing(&s)), (copy, 0, original * 2.));
    assert!(!s.tools.overrides.contains_key(&spray));
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    assert_eq!((s.state.brush_settings.as_ref().unwrap().changes, spacing(&s)), (0, original), "the original returns to its defaults");
}

#[test]
fn rename_keeps_names_short_and_distinct_within_the_brush_set() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let rename = |s: &mut UiSession<Recorder>, name: &str| {
        let id = s.state.brush.preset;
        brush_settings(s, BrushSettingsAction::Rename { id, name: name.into() })
    };
    assert!(rename(&mut s, "Mist").is_err(), "built-in brushes keep their names");
    assert!(!s.state.brush_settings.as_ref().unwrap().own);
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    rename(&mut s, "  Mist  ").unwrap();
    assert_eq!(s.state.brush_settings.as_ref().unwrap().title.as_ref(), "Mist");
    assert_eq!(s.state.tool_set.subtools.last().unwrap().label.as_ref(), "Mist");
    assert_eq!(rename(&mut s, "   ").unwrap_err(), "Enter a brush name");
    assert_eq!(rename(&mut s, &"a".repeat(61)).unwrap_err(), "Use a name of 60 characters or fewer");
    rename(&mut s, &"a".repeat(60)).unwrap();
    assert_eq!(rename(&mut s, "airbrush").unwrap_err(), "Another Airbrush brush has this name");
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    assert_eq!(rename(&mut s, &"A".repeat(60)).unwrap_err(), "Another Airbrush brush has this name");
    rename(&mut s, "Mist").unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    rename(&mut s, "Mist").unwrap();
}

#[test]
fn rename_targets_bound_brush_id_even_after_selecting_another_brush() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let brush_a = s.state.brush.preset;
    let name_a_before = s.tools.label(brush_a, &s.state.localization).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let brush_b = s.state.brush.preset;
    let name_b_before = s.tools.label(brush_b, &s.state.localization).unwrap();
    assert_ne!(brush_a, brush_b);
    assert_eq!(s.state.brush.preset, brush_b);

    assert!(s.check_brush_name(brush_a, "Bound Mist").is_ok());
    brush_settings(&mut s, BrushSettingsAction::Rename { id: brush_a, name: "Bound Mist".into() }).unwrap();
    assert_eq!(s.tools.label(brush_a, &s.state.localization).unwrap().as_ref(), "Bound Mist");
    assert_eq!(s.tools.label(brush_b, &s.state.localization).unwrap(), name_b_before);
    assert_ne!(name_a_before.as_ref(), "Bound Mist");
    assert!(brush_settings(&mut s, BrushSettingsAction::Rename { id: DefaultBrushPreset::Spray as u32, name: "Nope".into() }).is_err());
}

#[test]
fn delete_returns_references_to_the_base_brush_and_undo_restores_them() {
    use crate::{BrushSettingsAction, NoticeActionId};
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let spray = DefaultBrushPreset::Spray as u32;
    assert!(brush_settings(&mut s, BrushSettingsAction::Delete).is_err(), "built-in brushes stay");
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: spacing(&s) * 3. }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::ShowInToolPanel { setting: "size_jitter".into() }).unwrap();
    let mut bookmarks = crate::toolbar_preview::SliderBookmarks::default();
    bookmarks.toggle(&crate::ToolbarNumericBinding::BrushSize, 40., &s.state.localization).unwrap();
    s.state.settings.slider_bookmarks.insert(copy.to_string(), bookmarks.clone());
    let before = s.tools.clone();
    assert_eq!((before.tool(Tool::Airbrush), before.group(ToolGroup::Airbrush), before.drawing()), (copy, copy, copy));

    brush_settings(&mut s, BrushSettingsAction::Delete).unwrap();
    assert_eq!(s.state.brush.preset, spray);
    assert!(!s.tools.brushes.contains_key(&copy) && !s.tools.overrides.contains_key(&copy) && !s.tools.panel.contains_key(&copy));
    assert_eq!((s.tools.tool(Tool::Airbrush), s.tools.group(ToolGroup::Airbrush), s.tools.drawing()), (spray, spray, spray));
    assert!(s.state.tool_set.subtools.iter().all(|item| item.action != UiAction::SelectBrush { id: copy }));
    s.tools.validate().unwrap();
    assert!(!s.state.settings.slider_bookmarks.contains_key(&copy.to_string()), "a deleted brush takes its slider bookmarks with it");
    assert!(s.state.requests.iter().any(|request| matches!(&request.kind, HostRequestKind::SaveSettings { settings } if !settings.slider_bookmarks.contains_key(&copy.to_string()))));
    let notice = s.state.notice.clone().expect("the deletion explains itself");
    assert_eq!((notice.text.as_str(), notice.actions.len(), notice.actions[0].id, notice.actions[0].label.as_str()),
        ("Deleted Spray Copy", 1, NoticeActionId::Undo, "Undo"));

    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(s.tools.next_deletion > before.next_deletion);
    assert!(s.tools.deleted.is_empty() && s.tools.deletion_epochs.is_empty());
    assert_eq!(ResolvedLibrary::of(&s.tools).brushes_of(SetKey::Builtin(ToolGroup::Airbrush)), ResolvedLibrary::of(&before).brushes_of(SetKey::Builtin(ToolGroup::Airbrush)));
    let mut restored = s.tools.clone();
    restored.next_deletion = before.next_deletion;
    restored.members = before.members.clone();
    assert_eq!(restored, before);
    assert_eq!((s.state.brush.preset, s.state.brush_settings.as_ref().unwrap().changes), (copy, 1));
    assert!(s.state.tool_panel_settings().any(|setting| setting.id == "size_jitter"));
    assert_eq!(s.state.settings.slider_bookmarks.get(&copy.to_string()), Some(&bookmarks));

    brush_settings(&mut s, BrushSettingsAction::Delete).unwrap();
    let notice = s.state.notice.clone().expect("the second deletion explains itself");
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let next = s.state.brush.preset;
    assert_ne!(next, copy, "a deleted brush's id is not reused");
    assert!(!s.state.settings.slider_bookmarks.contains_key(&next.to_string()), "and none of the deleted brush's bookmarks");
    assert!(s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::Undo) }).is_err(), "a later step retires the earlier notice Undo");
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(!s.tools.brushes.contains_key(&next));
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(s.tools.brushes.contains_key(&copy));
}

#[test]
fn undoing_a_delete_after_its_name_was_reused_retires_the_old_notice_and_unwinds_in_order() {
    use crate::{BrushSettingsAction, NoticeActionId};
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let spray = DefaultBrushPreset::Spray as u32;
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let deleted = s.state.brush.preset;
    let label = |s: &UiSession<Recorder>, id| s.tools.label(id, &s.state.localization).unwrap().to_string();
    let name = label(&s, deleted);
    brush_settings(&mut s, BrushSettingsAction::Delete).unwrap();
    let notice = s.state.notice.clone().expect("the deletion offers Undo");
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let newer = s.state.brush.preset;
    assert_eq!(label(&s, newer), name, "the new copy takes the freed name");

    assert!(s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::Undo) }).is_err());
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(!s.tools.brushes.contains_key(&newer));
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(s.state.brush.preset, deleted);
    assert_eq!(label(&s, deleted), name);
    s.tools.validate().unwrap();
}

#[test]
fn own_brushes_survive_saving_and_restoring_the_editing_state() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: spacing(&s) * 2. }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::SaveAsNew).unwrap();
    let saved_id = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id: saved_id, name: "Mist".into() }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size_jitter".into(), value: 0.3 }).unwrap();
    let configured = s.engine.configured_brush().clone();
    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let restored_state = EditingState::restore(&saved, &Localizer::shared(UiLanguage::English));
    assert_eq!(restored_state.tools, s.tools);
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(restored_state).unwrap();
    assert_eq!((restored.state.brush.preset, restored.engine.configured_brush()), (s.state.brush.preset, &configured));
    assert_eq!(restored.state.tool_set.subtools.last().unwrap().label.as_ref(), "Mist");
}

#[test]
fn a_saved_own_brush_that_cannot_be_read_is_dropped_with_what_refers_to_it() {
    let first = tools::OWN_BRUSH_FIRST;
    let spray = DefaultBrushPreset::Spray as u32;
    let (unknown, unreadable) = (first + 1, first + 2);
    let mut saved = serde_json::to_value(EditingState::default()).unwrap();
    saved["preset"] = first.into();
    saved["tools"] = serde_json::json!({
        "tools": {"airbrush": first, "pen": unknown},
        "groups": {"airbrush": first, "pen": unreadable},
        "drawing": unknown,
        "overrides": {
            spray.to_string(): {"spacing": 0.5},
            first.to_string(): {"hardness": 0.3, "retired_setting": 1.0},
            unknown.to_string(): {"hardness": 0.3},
            unreadable.to_string(): {"hardness": 0.3},
        },
        "panel": {first.to_string(): ["spacing"], unknown.to_string(): ["spacing"]},
        "brushes": {
            first.to_string(): {"base": spray, "name": "Mist", "settings": {"spacing": 0.4, "retired_setting": 2.0}},
            unknown.to_string(): {"base": 9999, "name": "Lost", "settings": {}},
            unreadable.to_string(): "Smudge",
        "12": {"base": spray, "name": "Shadow", "settings": {}},
    },
    });
    let restored = EditingState::restore(&saved.to_string(), &Localizer::shared(UiLanguage::English));
    let tools = &restored.tools;
    assert_eq!(tools.brushes.keys().copied().collect::<Vec<_>>(), [first]);
    assert_eq!(tools.brushes[&first].settings, [("spacing".to_owned(), 0.4)].into());
    assert_eq!(tools.overrides.keys().copied().collect::<Vec<_>>(), [spray, first]);
    assert_eq!(tools.overrides[&first], [("hardness".to_owned(), 0.3)].into());
    assert_eq!(tools.panel.keys().copied().collect::<Vec<_>>(), [first]);
    assert_eq!((tools.tool(Tool::Airbrush), tools.group(ToolGroup::Airbrush), restored.preset), (first, first, first));
    assert_eq!((tools.tool(Tool::Pen), tools.group(ToolGroup::Pen), tools.drawing()), (Tool::Pen.default_preset(), ToolMemory::default().group(ToolGroup::Pen), tools.tool(Tool::Pencil)));
}

#[test]
fn own_brushes_take_their_tool_set_controls_and_ring_from_their_base() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_settings(DefaultBrushPreset::SoftBlender);
    let blender = DefaultBrushPreset::SoftBlender as u32;
    let (controls, panel) = (s.state.tool_settings.clone(), s.state.key_settings.clone());
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    assert_eq!((&s.state.tool_settings, &s.state.key_settings, s.tools.base_id(copy)), (&controls, &panel, blender));
    assert_eq!(s.state.brush.tool, Tool::Blend);

    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Blur as u32 }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
    s.dispatch(UiAction::SelectBrushSet { group: ToolGroup::Blend }).unwrap();
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Blur as u32);
    s.dispatch(UiAction::SelectBrush { id: copy }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Sculpt }).unwrap();
    assert_eq!(s.state.brush.preset, copy, "the sculpt tool remembers the own brush");
    s.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
    s.dispatch(UiAction::SelectBrushSet { group: ToolGroup::Blend }).unwrap();
    assert_eq!(s.state.brush.preset, copy, "the brush set remembers the own brush");
    assert!(s.state.tool_set.subtools.iter().any(|item| item.selected && item.action == UiAction::SelectBrush { id: copy }));
    assert!(s.state.tool_panels.sculpt_sets.groups.iter().any(|item| item.selected));
    s.dispatch(UiAction::Bubble { action: crate::BubbleAction::ToggleRingSetting { brush: copy, setting: "size".into() } }).unwrap();
    assert!(s.state.workspace.layout.bubbles.ring(blender).is_some_and(|ring| ring.iter().any(|id| id == "size")), "an own brush's ring edits its base brush's ring");

    s.dispatch(UiAction::SelectBrush { id: copy }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Open).unwrap();
    brush_settings(&mut s, BrushSettingsAction::SetType { brush_type: crate::BrushType::DryMedia }).unwrap();
    assert_eq!(
        tool_settings::ring_defaults(s.tools.base_id(copy), s.engine.configured_brush(), &s.state.tool_settings),
        ["grain_depth", "material_hardness"],
    );
    assert!(s.state.key_settings.as_ref().unwrap().contains(&"material_hardness"));
}

#[test]
fn own_brush_swatches_render_each_configured_brush_once_until_it_changes() {
    use crate::BrushSettingsAction;
    let mut s = session_with(StampRecorder::default(), Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Spray as u32 }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let first = s.state.brush.preset;
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let second = s.state.brush.preset;
    let mut known = std::collections::BTreeMap::new();
    for id in [first, second] {
        assert!(s.brush_swatch(id, None).unwrap().is_none());
        let (request, stamp) = s.renderer_mut().requests.last().cloned().unwrap();
        assert_eq!(stamp.size, crate::SWATCH_FRAME, "own brushes draw in the frame of the bundled previews");
        s.renderer_mut().complete(request, 200);
        let delivered = s.brush_swatch(id, None).unwrap().unwrap();
        assert!(!delivered.pending && !delivered.alpha.is_empty());
        known.insert(id, delivered.request_id);
    }
    let requests = s.renderer_mut().requests.len();
    for id in [first, second] {
        assert!(s.brush_swatch(id, known.get(&id).copied()).unwrap().is_some_and(|stamp| !stamp.pending && stamp.alpha.is_empty()));
    }
    assert_eq!(s.renderer_mut().requests.len(), requests, "unchanged swatches stay");
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: spacing(&s) * 2. }).unwrap();
    assert!(s.brush_swatch(first, known.get(&first).copied()).unwrap().is_some());
    assert!(s.brush_swatch(second, known.get(&second).copied()).unwrap().is_some_and(|stamp| stamp.pending));
    assert_eq!(s.renderer_mut().requests.len(), requests + 1, "only the edited brush renders again");
    assert!(s.brush_swatch(DefaultBrushPreset::Spray as u32 + tools::OWN_BRUSH_FIRST, None).is_err());
}

#[test]
fn update_default_makes_an_own_brush_keep_its_changes_and_undo_returns_them() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let original = spacing(&s);
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: original * 2. }).unwrap();
    assert!(brush_settings(&mut s, BrushSettingsAction::UpdateDefault).is_err(), "built-in brushes keep their default");
    brush_settings(&mut s, BrushSettingsAction::ResetAll).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    let own = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().menu.sections[1].iter()
        .map(|item| (item.label.clone(), item.enabled)).collect::<Vec<_>>();
    assert_eq!(own(&s), [("Rename…".into(), true), ("Update Default".into(), false), ("Delete".into(), true)]);
    assert!(brush_settings(&mut s, BrushSettingsAction::UpdateDefault).is_err(), "a brush without changes has nothing to keep");
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: original * 3. }).unwrap();
    assert!(own(&s)[1].1);
    brush_settings(&mut s, BrushSettingsAction::UpdateDefault).unwrap();
    assert_eq!((s.state.brush_settings.as_ref().unwrap().changes, spacing(&s)), (0, original * 3.));
    assert!(!s.tools.overrides.contains_key(&copy));
    brush_settings(&mut s, BrushSettingsAction::ResetAll).unwrap();
    assert_eq!(spacing(&s), original * 3., "Reset returns to the updated default");

    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(EditingState::restore(&saved, &Localizer::shared(UiLanguage::English))).unwrap();
    brush_settings(&mut restored, BrushSettingsAction::Open).unwrap();
    assert_eq!((restored.state.brush.preset, restored.state.brush_settings.as_ref().unwrap().changes, spacing(&restored)), (copy, 0, original * 3.));

    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!((s.state.brush_settings.as_ref().unwrap().changes, spacing(&s)), (1, original * 3.), "Undo returns the change and the earlier default");
    brush_settings(&mut s, BrushSettingsAction::ResetAll).unwrap();
    assert_eq!(spacing(&s), original);
}

fn listed(s: &UiSession<Recorder>) -> Vec<u32> {
    s.state.tool_set.subtools.iter().filter_map(|item| match item.action { UiAction::SelectBrush { id } => Some(id), _ => None }).collect()
}

#[test]
fn duplicating_names_the_copy_in_place_beside_its_original_and_undo_removes_it() {
    use crate::BrushSettingsAction as A;
    let mut s = open_brush_settings(DefaultBrushPreset::Bright);
    let bright = DefaultBrushPreset::Bright as u32;
    let original = spacing(&s);
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: original * 2. }).unwrap();
    brush_settings(&mut s, A::Duplicate).unwrap();
    let first = s.state.brush.preset;
    let view = s.state.brush_settings.clone().unwrap();
    assert!(view.naming && view.can_undo && !view.can_redo, "the copy's name opens in place and Undo can take the copy back");
    let after = |s: &UiSession<Recorder>, id: u32| listed(s).iter().position(|listed| *listed == id).map(|index| listed(s)[index + 1]);
    assert_eq!(after(&s, bright), Some(first), "the copy follows its original in the Tool Set");
    assert!(s.state.tool_set.subtools.iter().any(|item| item.selected && item.action == UiAction::SelectBrush { id: first }));

    brush_settings(&mut s, A::Rename { id: first, name: "Wide".into() }).unwrap();
    assert!(!s.state.brush_settings.as_ref().unwrap().naming);
    brush_settings(&mut s, A::Duplicate).unwrap();
    let copy_of_copy = s.state.brush.preset;
    assert_eq!(after(&s, first), Some(copy_of_copy), "a copy of a copy follows that copy");
    s.dispatch(UiAction::SelectBrush { id: bright }).unwrap();
    brush_settings(&mut s, A::Duplicate).unwrap();
    let newest = s.state.brush.preset;
    assert_eq!(listed(&s).iter().skip_while(|id| **id != bright).take(4).copied().collect::<Vec<_>>(), [bright, newest, first, copy_of_copy]);

    brush_settings(&mut s, A::Undo).unwrap();
    assert_eq!(s.state.brush.preset, bright, "Undo removes the copy and returns to its original");
    assert!(!s.tools.brushes.contains_key(&newest) && !listed(&s).contains(&newest));
    assert_eq!(spacing(&s), original * 2., "the original keeps its changes");
    assert!(s.state.brush_settings.as_ref().unwrap().can_redo);

    brush_settings(&mut s, A::SaveAsNew).unwrap();
    let saved = s.state.brush.preset;
    assert_eq!((s.state.brush_settings.as_ref().unwrap().naming, after(&s, bright)), (true, Some(saved)));
    s.dispatch(UiAction::SetToolSetting { id: "pull".into(), value: 0.8 }).unwrap();
    brush_settings(&mut s, A::Undo).unwrap();
    assert_eq!(s.state.brush.preset, saved, "Undo first steps back through the copy's own edits");
    brush_settings(&mut s, A::Undo).unwrap();
    assert_eq!((s.state.brush.preset, spacing(&s)), (bright, original * 2.), "undoing Save Changes as New Brush gives the original its changes back");
    assert!(!s.tools.brushes.contains_key(&saved));
    assert_eq!(s.tools.tool(Tool::Brush), bright, "the tool remembers the original again");

    let saved = serde_json::to_string(&s.editing_state()).unwrap();
    let mut restored = session(Platform::Gtk);
    restored.restore_editing(EditingState::restore(&saved, &Localizer::shared(UiLanguage::English))).unwrap();
    restored.dispatch(UiAction::SelectBrush { id: bright }).unwrap();
    assert_eq!(listed(&restored), listed(&s), "copies keep their place after a restart");
}

#[test]
fn renaming_in_place_belongs_to_own_brushes_and_ends_with_the_brush() {
    use crate::BrushSettingsAction as A;
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!(view.name_tooltip.as_ref(), "Built-in brushes keep their name. Duplicate this one to make your own.");
    assert!(brush_settings(&mut s, A::BeginRename).is_err() && !s.state.brush_settings.as_ref().unwrap().naming);
    brush_settings(&mut s, A::Duplicate).unwrap();
    brush_settings(&mut s, A::CancelRename).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!((view.naming, view.name_tooltip.as_ref(), view.title.as_ref()), (false, "Click to rename", "Spray Copy"), "Esc keeps the copy's name");
    brush_settings(&mut s, A::BeginRename).unwrap();
    assert!(s.state.brush_settings.as_ref().unwrap().naming);
    let own_id = s.state.brush.preset;
    assert_eq!(s.check_brush_name(own_id, "Airbrush").unwrap_err(), "Another Airbrush brush has this name", "the field shows the name rules as you type");
    assert!(s.check_brush_name(own_id, "Mist").is_ok());
    brush_settings(&mut s, A::Rename { id: own_id, name: "Mist".into() }).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert_eq!((view.naming, view.title.as_ref()), (false, "Mist"));
    brush_settings(&mut s, A::BeginRename).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Spray as u32 }).unwrap();
    assert!(!s.state.brush_settings.as_ref().unwrap().naming, "choosing another brush ends the name field");
}

#[test]
fn the_tool_set_brush_menu_offers_what_each_brush_allows_and_acts_on_that_brush() {
    use crate::BrushMenuAction as M;
    let mut s = session(Platform::Gtk);
    let (spray, pencil) = (DefaultBrushPreset::SprayCan as u32, DefaultBrushPreset::Pencil as u32);
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    let brush_menu = |s: &UiSession<Recorder>, id: u32| {
        let item = s.state.tool_set.subtools.iter().find(|item| item.brush_preset_id() == Some(id)).unwrap();
        s.state.library_faces.destinations.tool_set_brush_menu(item, false, &s.state.localization).unwrap()
    };
    let menu = |s: &UiSession<Recorder>, id: u32| brush_menu(s, id).sections.iter()
        .map(|items| items.iter().map(|item| item.label.clone()).collect::<Vec<_>>()).collect::<Vec<_>>();
    let open = |s: &mut UiSession<Recorder>, id: u32, action: M| s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Menu { id, action } });
    assert_eq!(menu(&s, spray), [vec!["Edit Brush…"], vec!["Pin to Recent", "Duplicate", "Move to Set…"], vec!["Export"]]);
    assert_eq!(brush_menu(&s, spray).title, "Spray Can");
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: spacing(&s) * 2. }).unwrap();
    assert_eq!(menu(&s, spray), [vec!["Edit Brush…"], vec!["Pin to Recent", "Duplicate", "Save Changes as New Brush", "Move to Set…"], vec!["Export"], vec!["Reset"]]);

    open(&mut s, spray, M::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    let view = s.state.brush_settings.clone().expect("Duplicate opens the editor on the copy");
    assert!(view.preset == copy && view.naming);
    assert_eq!(menu(&s, copy), [vec!["Edit Brush…"], vec!["Pin to Recent", "Duplicate", "Rename…", "Move to Set…"], vec!["Export"], vec!["Delete"]]);
    brush_settings(&mut s, crate::BrushSettingsAction::Close).unwrap();

    s.dispatch(UiAction::SelectBrush { id: pencil }).unwrap();
    open(&mut s, spray, M::Reset).unwrap();
    assert_eq!(s.state.brush.preset, pencil, "Reset leaves the chosen brush alone");
    assert!(!s.tools.has_changes(spray) && s.state.brush_settings.is_none());
    open(&mut s, copy, M::Delete).unwrap();
    assert_eq!(s.state.brush.preset, pencil, "Delete leaves the chosen brush alone");
    assert!(!s.tools.brushes.contains_key(&copy));
    let notice = s.state.notice.clone().expect("the deletion explains itself");
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(crate::NoticeActionId::Undo) }).unwrap();
    assert!(s.tools.brushes.contains_key(&copy));

    open(&mut s, copy, M::Rename).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert!(view.preset == copy && view.naming, "Rename… opens the editor with the name in place");
    open(&mut s, spray, M::Edit).unwrap();
    let view = s.state.brush_settings.clone().unwrap();
    assert!(view.preset == spray && !view.naming && s.state.brush.preset == spray, "Edit Brush… chooses the brush and opens its editor");
    assert!(open(&mut s, u32::MAX, M::Edit).is_err());
}
