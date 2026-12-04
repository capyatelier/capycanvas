fn brush_settings(s: &mut UiSession<Recorder>, action: crate::BrushSettingsAction) -> Result<UiChange, String> {
    s.dispatch(UiAction::BrushSettings { action })
}

fn spacing<R: CanvasRenderer>(s: &UiSession<R>) -> f32 {
    tool_settings::value(s.engine.configured_brush(), "spacing").unwrap()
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
    assert_eq!(s.engine.configured_brush(), &edited);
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
    let rename = |s: &mut UiSession<Recorder>, name: &str| brush_settings(s, BrushSettingsAction::Rename { name: name.into() });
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
fn delete_returns_references_to_the_base_brush_and_undo_restores_them() {
    use crate::{BrushSettingsAction, NoticeActionId};
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    let spray = DefaultBrushPreset::Spray as u32;
    assert!(brush_settings(&mut s, BrushSettingsAction::Delete).is_err(), "built-in brushes stay");
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: spacing(&s) * 3. }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() }).unwrap();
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
    assert_eq!(s.tools, before);
    assert_eq!((s.state.brush.preset, s.state.brush_settings.as_ref().unwrap().changes), (copy, 1));
    assert!(s.state.tool_panel_settings().any(|setting| setting.id == "spacing"));
    assert_eq!(s.state.settings.slider_bookmarks.get(&copy.to_string()), Some(&bookmarks));

    brush_settings(&mut s, BrushSettingsAction::Delete).unwrap();
    let notice = s.state.notice.clone().expect("the second deletion explains itself");
    s.dispatch(UiAction::SelectBrush { id: spray }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let next = s.state.brush.preset;
    assert_ne!(next, copy, "a deleted brush's id is not reused");
    assert!(!s.state.settings.slider_bookmarks.contains_key(&next.to_string()), "and none of the deleted brush's bookmarks");
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(s.tools.brushes.contains_key(&copy) && s.tools.brushes.contains_key(&next), "undoing the deletion restores it beside the newer brush");
}

#[test]
fn own_brushes_survive_saving_and_restoring_the_editing_state() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_settings(DefaultBrushPreset::Spray);
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: spacing(&s) * 2. }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::SaveAsNew).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Rename { name: "Mist".into() }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.3 }).unwrap();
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
    let own = |s: &UiSession<Recorder>| s.state.brush_settings.as_ref().unwrap().menu.sections[0].iter()
        .map(|item| (item.label.clone(), item.enabled)).collect::<Vec<_>>();
    assert_eq!(own(&s), [("Save Changes as New Brush".into(), false), ("Update Default".into(), false)]);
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
