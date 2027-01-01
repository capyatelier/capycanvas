type LibraryStep = Box<dyn Fn(&mut UiSession<Recorder>)>;

fn without_counters_and_view(tools: &ToolMemory) -> serde_json::Value {
    let mut saved = serde_json::to_value(tools).unwrap();
    let apart = ["next_brush", "next_set", "next_deletion", "deleted", "deletion_epochs", "deleted_brush_uids", "deleted_set_uids", "folded_libraries", "shown_library"];
    saved.as_object_mut().unwrap().retain(|key, _| !apart.contains(&key.as_str()));
    saved
}

fn assert_same_saved(left: &serde_json::Value, right: &serde_json::Value, what: &str) {
    let (left, right) = (left.as_object().unwrap(), right.as_object().unwrap());
    let differs: Vec<_> = left.keys().chain(right.keys()).filter(|key| left.get(*key) != right.get(*key))
        .map(|key| format!("{key}: {:?} / {:?}", left.get(key), right.get(key))).collect();
    assert!(differs.is_empty(), "{what}: {}", differs.join("\n"));
}

fn assert_libraries_hold(tools: &ToolMemory) {
    use crate::{LibraryKey, ResolvedLibrary};
    let loc = Localizer::shared(UiLanguage::English);
    tools.validate().unwrap();
    let resolved = ResolvedLibrary::of(tools);
    assert_eq!(tools.library_order.is_empty(), tools.libraries.is_empty());
    let own: Vec<_> = tools.libraries.keys().map(|&id| LibraryKey::Own(id)).collect();
    let mut listed = resolved.libraries.clone();
    listed.sort();
    assert_eq!(listed, std::iter::once(LibraryKey::Main).chain(own).collect::<Vec<_>>());
    for (set, library) in &tools.set_libraries {
        assert!(resolved.has_set(*set) && tools.libraries.contains_key(library), "{set} in {library}");
    }
    let mut placed: Vec<_> = resolved.library_sets.values().flatten().copied().collect();
    placed.sort();
    let mut sets = resolved.all_sets().to_vec();
    sets.sort();
    assert_eq!(placed, sets);
    for (library, sets) in &resolved.library_sets {
        let mut names: Vec<_> = sets.iter().map(|&set| resolved.set_label(tools, set, &loc).to_lowercase()).collect();
        names.sort();
        assert!(names.windows(2).all(|pair| pair[0] != pair[1]), "{library}: {names:?}");
    }
    let mut reopened: ToolMemory = serde_json::from_value(serde_json::to_value(tools).unwrap()).unwrap();
    reopened.drop_unreadable();
    assert_eq!((&reopened.folded_libraries, reopened.shown_library), (&resolved.folded_libraries, resolved.shown_library));
    (reopened.folded_libraries, reopened.shown_library) = (tools.folded_libraries.clone(), tools.shown_library);
    assert_same_saved(&serde_json::to_value(&reopened).unwrap(), &serde_json::to_value(tools).unwrap(), "reopened");
}

fn library_step(s: &mut UiSession<Recorder>, action: crate::BrushLibraryAction) {
    use crate::BrushSettingsAction;
    let before = without_counters_and_view(&s.tools);
    let step = s.brush_history.latest_step_id();
    brush_library(s, action.clone()).unwrap();
    let (after, told) = (without_counters_and_view(&s.tools), s.state.notice.clone());
    assert!(before != after, "{action:?} changed nothing");
    assert_ne!(s.brush_history.latest_step_id(), step, "{action:?}");
    assert_libraries_hold(&s.tools);
    for _ in 0..2 {
        brush_settings(s, BrushSettingsAction::Undo).unwrap();
        assert_same_saved(&without_counters_and_view(&s.tools), &before, "undo");
        brush_settings(s, BrushSettingsAction::Redo).unwrap();
        assert_same_saved(&without_counters_and_view(&s.tools), &after, "redo");
    }
    assert_libraries_hold(&s.tools);
    s.state.notice = told;
}

fn own_sets(s: &mut UiSession<Recorder>, sets: &[(&str, DefaultBrushPreset)]) -> Vec<crate::SetKey> {
    use crate::{BrushLibraryAction, LibraryKey};
    sets.iter().map(|&(name, preset)| {
        let set = s.mutate_session(|m| m.tools.new_set(Tool::Brush, LibraryKey::Main, m.localization)).unwrap().unwrap();
        s.refresh_tools();
        brush_library(s, BrushLibraryAction::RenameSet { set, name: name.into() }).unwrap();
        brush_library(s, BrushLibraryAction::CopyBrushes { ids: [preset as u32].into(), destination: set, index: None }).unwrap();
        set
    }).collect()
}

fn new_library(s: &mut UiSession<Recorder>, name: &str, sets: &[crate::SetKey]) -> crate::LibraryKey {
    use crate::{BrushLibraryAction, LibraryKey};
    let before: Vec<_> = s.tools.libraries.keys().copied().collect();
    brush_library(s, BrushLibraryAction::NewLibrary { sets: sets.to_vec() }).unwrap();
    let library = LibraryKey::Own(*s.tools.libraries.keys().find(|id| !before.contains(id)).unwrap());
    brush_library(s, BrushLibraryAction::RenameLibrary { library, name: name.into() }).unwrap();
    library
}

fn library_names(tools: &ToolMemory) -> Vec<String> {
    let resolved = crate::ResolvedLibrary::of(tools);
    resolved.libraries.iter().map(|&library| resolved.library_label(tools, library, &Localizer::shared(UiLanguage::English)).to_string()).collect()
}

fn set_names(tools: &ToolMemory, library: crate::LibraryKey) -> Vec<String> {
    let resolved = crate::ResolvedLibrary::of(tools);
    resolved.sets_of_library(library).iter().filter(|set| set.is_own() || !library.is_main())
        .map(|&set| resolved.set_label(tools, set, &Localizer::shared(UiLanguage::English)).to_string()).collect()
}

const LIBRARY_KEYS: [&str; 6] = ["libraries", "library_order", "set_libraries", "main_library_name", "folded_libraries", "shown_library"];

#[test]
fn a_new_library_is_created_filled_and_named_in_one_undo_step() {
    use crate::{BrushLibraryAction, BrushSettingsAction, LibraryKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let sets = own_sets(&mut s, &[("Lines", DefaultBrushPreset::GPen), ("Wash", DefaultBrushPreset::Bright)]);
    let before = without_counters_and_view(&s.tools);
    assert!(LIBRARY_KEYS.iter().all(|key| serde_json::to_value(&*s.tools).unwrap().get(key).is_none()));

    let library = new_library(&mut s, "Coast", &[sets[1], sets[0], sets[1]]);
    assert_eq!((library_names(&s.tools), set_names(&s.tools, library)), (vec!["Coast".into(), "Capy Library".into()], vec!["Lines".into(), "Wash".into()]));
    let after = without_counters_and_view(&s.tools);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_same_saved(&without_counters_and_view(&s.tools), &before, "undo");
    brush_settings(&mut s, BrushSettingsAction::Redo).unwrap();
    assert_same_saved(&without_counters_and_view(&s.tools), &after, "redo");

    let renamed = |s: &mut UiSession<Recorder>, library, name: &str| brush_library(s, BrushLibraryAction::RenameLibrary { library, name: name.into() }).unwrap();
    renamed(&mut s, library, "Shore");
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(library_names(&s.tools), ["Coast", "Capy Library"], "a later rename is its own step");

    brush_library(&mut s, BrushLibraryAction::NewLibrary { sets: Vec::new() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewLibrary { sets: Vec::new() }).unwrap();
    assert_eq!(library_names(&s.tools), ["Coast", "New Library", "New Library 2", "Capy Library"]);
    renamed(&mut s, library, "Shore");
    renamed(&mut s, library, "Harbor");
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(library_names(&s.tools), ["Shore", "New Library", "New Library 2", "Capy Library"], "naming another library doesn't join the creation");
    library_step(&mut s, BrushLibraryAction::NewLibrary { sets: vec![crate::SetKey::Builtin(ToolGroup::Pen)] });
    assert_eq!(crate::ResolvedLibrary::of(&s.tools).library_of(sets[0]), library);
    assert_eq!(LibraryKey::default(), LibraryKey::Main);
}

#[test]
fn a_kept_library_name_closes_its_field_and_is_no_step() {
    use crate::{BrushLibraryAction, LibraryKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut s, BrushLibraryAction::NewLibrary { sets: Vec::new() }).unwrap();
    let steps = s.brush_history.latest_step_id();
    let own = *ResolvedLibrary::of(&s.tools).libraries.iter().find(|&&library| library != LibraryKey::Main).unwrap();
    for (library, name) in [(own, " New Library "), (LibraryKey::Main, "Capy Library")] {
        brush_library(&mut s, BrushLibraryAction::BeginRenameLibrary { library }).unwrap();
        brush_library(&mut s, BrushLibraryAction::RenameLibrary { library, name: name.into() }).unwrap();
        assert!(library_view(&s).renaming.is_none());
        assert_eq!(s.brush_history.latest_step_id(), steps);
    }
    brush_settings(&mut s, crate::BrushSettingsAction::Undo).unwrap();
    assert_eq!(library_names(&s.tools), ["Capy Library"]);
}

#[test]
fn sets_move_between_libraries_in_shown_order_and_take_the_next_free_name() {
    use crate::{BrushLibraryAction, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let sets = own_sets(&mut s, &[("Lines", DefaultBrushPreset::GPen), ("Wash", DefaultBrushPreset::Bright), ("Dots", DefaultBrushPreset::Spotter), ("Fog", DefaultBrushPreset::SprayCan)]);
    let [lines, wash, dots, fog] = sets[..] else { unreachable!() };
    let coast = new_library(&mut s, "Coast", &[lines, wash]);
    let moved = |sets: &[SetKey], library, before| BrushLibraryAction::MoveSets { sets: sets.to_vec(), library, before };

    library_step(&mut s, moved(&[fog, dots, fog], coast, Some(wash)));
    assert_eq!(set_names(&s.tools, coast), ["Lines", "Dots", "Fog", "Wash"]);
    let step = s.brush_history.latest_step_id();
    brush_library(&mut s, moved(&[lines, dots], coast, Some(dots))).unwrap();
    assert_eq!((s.brush_history.latest_step_id(), set_names(&s.tools, coast)), (step, ["Lines", "Dots", "Fog", "Wash"].map(String::from).to_vec()));
    library_step(&mut s, moved(&[dots, wash], coast, Some(dots)));
    assert_eq!(set_names(&s.tools, coast), ["Lines", "Dots", "Wash", "Fog"], "a place that moves along is the next set that stays");
    library_step(&mut s, moved(&[lines], coast, Some(SetKey::Builtin(ToolGroup::Pen))));
    assert_eq!(set_names(&s.tools, coast), ["Dots", "Wash", "Fog", "Lines"], "a place in another library is the end");
}

#[test]
fn a_set_that_arrives_under_a_taken_name_gets_the_next_number_until_undo() {
    use crate::{BrushLibraryAction, LibraryKey, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let first = own_sets(&mut s, &[("Lines", DefaultBrushPreset::GPen)])[0];
    let coast = new_library(&mut s, "Coast", &[first]);
    let second = own_sets(&mut s, &[("Lines", DefaultBrushPreset::Bright)])[0];
    let rename = |set, name: &str| BrushLibraryAction::RenameSet { set, name: name.into() };
    let moved = |sets: &[SetKey], library| BrushLibraryAction::MoveSets { sets: sets.to_vec(), library, before: None };

    library_step(&mut s, moved(&[second], coast));
    assert_eq!(set_names(&s.tools, coast), ["Lines", "Lines 2"]);
    assert_eq!(brush_library(&mut s, rename(second, "lines")).unwrap_err(), "Another set has this name");
    library_step(&mut s, moved(&[second], LibraryKey::Main));
    library_step(&mut s, rename(second, "Lines"));

    let pencil = SetKey::Builtin(ToolGroup::Pencil);
    let app_name = crate::ResolvedLibrary::of(&s.tools).set_label(&s.tools, pencil, &Localizer::shared(UiLanguage::English)).to_string();
    library_step(&mut s, rename(first, &app_name));
    library_step(&mut s, moved(&[pencil], coast));
    assert_eq!(set_names(&s.tools, coast), [format!("{app_name} 2"), app_name]);
}

#[test]
fn merging_or_deleting_a_library_comes_back_whole_with_undo() {
    use crate::{BrushLibraryAction, BrushSettingsAction, LibraryKey, ResolvedLibrary, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let sets = own_sets(&mut s, &[("Lines", DefaultBrushPreset::GPen), ("Wash", DefaultBrushPreset::Bright)]);
    let pencil = SetKey::Builtin(ToolGroup::Pencil);
    let coast = new_library(&mut s, "Coast", &[pencil, sets[0], sets[1]]);
    let forest = new_library(&mut s, "Forest", &[]);
    let [line, wash] = [sets[0], sets[1]].map(|set| ResolvedLibrary::of(&s.tools).brushes_of(set)[0]);
    let spray = DefaultBrushPreset::SprayCan as u32;
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [spray].into(), destination: sets[1], index: Some(0) }).unwrap();
    brush_library(&mut s, BrushLibraryAction::PinBrush { id: line }).unwrap();
    brush_library(&mut s, BrushLibraryAction::PinBrush { id: wash }).unwrap();
    library_step(&mut s, BrushLibraryAction::SetSetIcon { set: sets[0], icon: Some(ToolGroup::Airbrush) });
    library_step(&mut s, BrushLibraryAction::ShowSetUnder { set: sets[1], tool: Some(Tool::Airbrush) });
    brush_library(&mut s, BrushLibraryAction::FoldLibrary { library: coast, folded: true }).unwrap();
    for id in [DefaultBrushPreset::Bright as u32, line, wash] { s.dispatch(UiAction::SelectBrush { id }).unwrap(); }

    library_step(&mut s, BrushLibraryAction::MergeLibrary { library: coast });
    assert_eq!(library_names(&s.tools), ["Forest", "Capy Library"]);
    let main = ResolvedLibrary::of(&s.tools).sets_of_library(LibraryKey::Main).to_vec();
    assert_eq!(main[main.len() - 3..], [pencil, sets[0], sets[1]]);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();

    let before = without_counters_and_view(&s.tools);
    let delete = delete_library(&s, coast);
    brush_library(&mut s, delete).unwrap();
    assert_eq!(s.state.notice.as_ref().unwrap().text.as_str(), "Deleted Coast and its 2 sets");
    let resolved = ResolvedLibrary::of(&s.tools);
    assert_eq!((resolved.library_of(pencil), resolved.has_set(sets[0]), s.tools.exists(line), s.tools.exists(wash)), (LibraryKey::Main, false, false, false));
    assert!(s.tools.exists(s.state.brush.preset) && resolved.set_of(spray) == Some(SetKey::Builtin(tools::group(spray))));
    assert_libraries_hold(&s.tools);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_same_saved(&without_counters_and_view(&s.tools), &before, "undo");
    assert!(!ResolvedLibrary::of(&s.tools).folded_libraries.contains(&coast), "what came back is in view");
    let delete = delete_library(&s, coast);
    library_step(&mut s, delete);

    let delete = delete_library(&s, forest);
    brush_library(&mut s, delete).unwrap();
    assert_eq!(s.state.notice.as_ref().unwrap().text.as_str(), "Deleted Forest");
    let saved = serde_json::to_value(&EditingState::restore(&serde_json::to_string(&s.editing_state()).unwrap(), &Localizer::shared(UiLanguage::English)).tools).unwrap();
    assert!(LIBRARY_KEYS.iter().all(|key| saved.get(key).is_none()), "nothing of the libraries stays: {saved}");
    for action in [delete_library(&s, LibraryKey::Main), BrushLibraryAction::MergeLibrary { library: LibraryKey::Main }, delete_library(&s, coast)] {
        assert!(brush_library(&mut s, action).is_err());
    }
}

#[test]
fn libraries_are_renamed_and_reordered_and_names_stay_apart() {
    use crate::{BrushLibraryAction, LibraryKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let coast = new_library(&mut s, "Coast", &[]);
    let forest = new_library(&mut s, "Forest", &[]);
    let rename = |library, name: &str| BrushLibraryAction::RenameLibrary { library, name: name.into() };
    for (library, name) in [(forest, "coast"), (forest, "capy library"), (LibraryKey::Main, "Forest")] {
        assert_eq!(brush_library(&mut s, rename(library, name)).unwrap_err(), "Another library has this name");
    }
    assert!(brush_library(&mut s, rename(forest, "  ")).is_err());
    library_step(&mut s, rename(LibraryKey::Main, "Desk"));
    library_step(&mut s, BrushLibraryAction::ReorderLibrary { library: coast, to_index: 9 });
    assert_eq!(library_names(&s.tools), ["Forest", "Desk", "Coast"]);
    library_step(&mut s, BrushLibraryAction::ReorderLibrary { library: LibraryKey::Main, to_index: 0 });
    assert_eq!(library_names(&s.tools), ["Desk", "Forest", "Coast"]);
    library_step(&mut s, BrushLibraryAction::ReorderLibrary { library: forest, to_index: 0 });
    let step = s.brush_history.latest_step_id();
    brush_library(&mut s, BrushLibraryAction::ReorderLibrary { library: forest, to_index: 0 }).unwrap();
    brush_library(&mut s, rename(coast, " Coast ")).unwrap();
    assert_eq!(s.brush_history.latest_step_id(), step);
    for library in [coast, forest] {
        let delete = delete_library(&s, library);
        brush_library(&mut s, delete).unwrap();
    }
    assert_eq!(library_names(&s.tools), ["Desk"], "the first library keeps the name it was given");
    library_step(&mut s, rename(LibraryKey::Main, "Capy Library"));
    assert_eq!(s.tools.main_library_name, None);
}

#[test]
fn tools_and_drawers_list_sets_library_by_library() {
    use crate::{BrushLibraryAction, BrushSetFamily, LibraryKey, ResolvedLibrary, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::Bright);
    let sets = own_sets(&mut s, &[("One", DefaultBrushPreset::Bright), ("Two", DefaultBrushPreset::Bright), ("Three", DefaultBrushPreset::Bright)]);
    let coast = new_library(&mut s, "Coast", &[sets[0], sets[2]]);
    let own = |tools: &ToolMemory, list: &[SetKey]| list.iter().copied().filter(|set| set.is_own() && tools.sets.len() == 3).collect::<Vec<_>>();
    let shown = |s: &UiSession<Recorder>| {
        let resolved = ResolvedLibrary::of(&s.tools);
        assert_eq!(own(&s.tools, resolved.sets_of(Tool::Brush)), own(&s.tools, resolved.sets_of_family(BrushSetFamily::Drawing)));
        own(&s.tools, resolved.sets_of(Tool::Brush))
    };
    assert_eq!(shown(&s), [sets[0], sets[2], sets[1]]);
    library_step(&mut s, BrushLibraryAction::StepSet { set: sets[2], delta: -1 });
    assert_eq!(shown(&s), [sets[2], sets[0], sets[1]]);
    let step = s.brush_history.latest_step_id();
    brush_library(&mut s, BrushLibraryAction::StepSet { set: sets[2], delta: -1 }).unwrap();
    assert_eq!((s.brush_history.latest_step_id(), ResolvedLibrary::of(&s.tools).library_of(sets[2])), (step, coast), "a step stays inside the library");
    library_step(&mut s, BrushLibraryAction::ReorderLibrary { library: LibraryKey::Main, to_index: 0 });
    assert_eq!(shown(&s), [sets[1], sets[2], sets[0]]);
    library_step(&mut s, BrushLibraryAction::DuplicateSet { set: sets[2] });
    assert_eq!(set_names(&s.tools, coast), ["Three", "Three Copy", "One"]);

    let eraser = SetKey::Builtin(ToolGroup::Eraser);
    library_step(&mut s, BrushLibraryAction::MoveSets { sets: vec![eraser], library: coast, before: None });
    let resolved = ResolvedLibrary::of(&s.tools);
    let erasers = resolved.sets_of_family(BrushSetFamily::Eraser);
    assert_eq!((resolved.in_library(erasers, coast)[0], erasers.iter().filter(|&&set| set == eraser).count()), (eraser, 1), "erasers lead their library");
}

#[test]
fn undo_leaves_what_another_window_did_to_a_library() {
    use crate::{BrushLibraryAction, BrushSettingsAction, LibraryKey};
    let mut start = open_brush_library(DefaultBrushPreset::GPen);
    let sets = own_sets(&mut start, &[("Lines", DefaultBrushPreset::GPen), ("Wash", DefaultBrushPreset::Bright)]);
    let coast = new_library(&mut start, "Coast", &[sets[0]]);
    let start = start.tools.clone();
    let ready = || {
        let mut s = open_brush_library(DefaultBrushPreset::GPen);
        s.apply_tools_reload(start.clone(), s.state.tool_slots.clone()).unwrap();
        s
    };
    use crate::BrushLibraryOp::{DeleteLibrary, MergeLibrary, MoveSets, RenameLibrary};
    let move_wash = |library| BrushLibraryAction::MoveSets { sets: vec![sets[1]], library, before: None };

    let mut s = ready();
    brush_library(&mut s, BrushLibraryAction::NewLibrary { sets: Vec::new() }).unwrap();
    let created = crate::ResolvedLibrary::of(&s.tools).libraries[1];
    elsewhere(&mut s, MoveSets { sets: vec![sets[1]], library: created, before: None });
    assert!(brush_settings(&mut s, BrushSettingsAction::Undo).is_err(), "a set another window put there would go");
    assert_eq!(crate::ResolvedLibrary::of(&s.tools).library_of(sets[1]), created);

    let mut s = ready();
    brush_library(&mut s, move_wash(coast)).unwrap();
    elsewhere(&mut s, MoveSets { sets: vec![sets[1]], library: LibraryKey::Main, before: None });
    assert!(brush_settings(&mut s, BrushSettingsAction::Undo).is_err());

    let mut s = ready();
    brush_library(&mut s, BrushLibraryAction::MoveSets { sets: vec![sets[0]], library: LibraryKey::Main, before: None }).unwrap();
    elsewhere(&mut s, DeleteLibrary { library: coast, sets: Vec::new(), brushes: Vec::new() });
    assert!(brush_settings(&mut s, BrushSettingsAction::Undo).is_err(), "there is no library to go back to");
    assert_libraries_hold(&s.tools);

    let mut s = ready();
    brush_library(&mut s, BrushLibraryAction::RenameLibrary { library: coast, name: "Shore".into() }).unwrap();
    elsewhere(&mut s, crate::BrushLibraryOp::NewLibrary { sets: Vec::new() });
    let other = crate::ResolvedLibrary::of(&s.tools).libraries[1];
    elsewhere(&mut s, RenameLibrary { library: other, name: "Coast".into() });
    assert!(brush_settings(&mut s, BrushSettingsAction::Undo).is_err(), "the old name is taken now");

    let mut s = ready();
    brush_library(&mut s, move_wash(coast)).unwrap();
    elsewhere(&mut s, crate::BrushLibraryOp::NewLibrary { sets: Vec::new() });
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(crate::ResolvedLibrary::of(&s.tools).library_of(sets[1]), LibraryKey::Main, "unrelated changes leave the step alone");

    let mut s = ready();
    elsewhere(&mut s, MergeLibrary { library: coast });
    for action in [move_wash(coast), BrushLibraryAction::FoldLibrary { library: coast, folded: true }, BrushLibraryAction::ShowLibrary { library: Some(coast) }] {
        assert!(brush_library(&mut s, action).is_err());
    }
}

#[test]
fn a_backup_brings_libraries_back_by_merge_and_by_replace() {
    use crate::brush_pack::RestoreBackupMode;
    use crate::{BrushLibraryAction, LibraryKey, ResolvedLibrary, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let sets = own_sets(&mut s, &[("Lines", DefaultBrushPreset::GPen), ("Wash", DefaultBrushPreset::Bright)]);
    let old = library_backup(&mut s);
    let coast = new_library(&mut s, "Coast", &[sets[0], SetKey::Builtin(ToolGroup::Pencil)]);
    brush_library(&mut s, BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::ReorderLibrary { library: coast, to_index: 0 }).unwrap();
    brush_library(&mut s, BrushLibraryAction::FoldLibrary { library: coast, folded: true }).unwrap();
    let pack = read_again(&library_backup(&mut s));
    let restore = |pack: &crate::brush_pack::BrushPack, mode| BrushLibraryAction::CommitRestoreBackup { pack: Box::new(pack.clone()), mode, skipped: Vec::new() };

    let manifest = String::from_utf8(pack.manifest().unwrap()).unwrap();
    let mut later: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    later["library"]["shelves"] = serde_json::json!({ "later": true });
    later["library"]["library_order"].as_array_mut().unwrap().push("shelf:9".into());
    let recipes = pack.brushes.iter().map(|brush| (brush.recipe.id().unwrap(), (brush.recipe.read("").unwrap().name, brush.recipe.clone()))).collect();
    let later = crate::brush_pack::PackManifest::read(&serde_json::to_vec(&later).unwrap()).unwrap().pack(recipes);
    assert_eq!(later.library.as_ref().unwrap().set_libraries, pack.library.as_ref().unwrap().set_libraries);

    for mode in [RestoreBackupMode::Merge, RestoreBackupMode::Replace] {
        let mut fresh = open_brush_library(DefaultBrushPreset::GPen);
        library_step(&mut fresh, restore(&later, mode));
        assert_eq!(library_names(&fresh.tools), ["Coast", "Desk"], "{mode:?}");
        assert_eq!(set_names(&fresh.tools, coast), set_names(&s.tools, coast), "{mode:?}");
        assert!(ResolvedLibrary::of(&fresh.tools).folded_libraries.is_empty());
    }

    let mut other = open_brush_library(DefaultBrushPreset::GPen);
    let mine = own_sets(&mut other, &[("Wash", DefaultBrushPreset::Bright), ("Sky", DefaultBrushPreset::SprayCan)]);
    let mine_too = new_library(&mut other, "Coast", &[mine[1]]);
    let before = without_counters_and_view(&other.tools);
    library_step(&mut other, restore(&pack, RestoreBackupMode::Merge));
    assert_eq!(library_names(&other.tools), ["Coast 2", "Desk", "Coast"]);
    assert_eq!((set_names(&other.tools, mine_too), set_names(&other.tools, LibraryKey::Main)), (vec!["Sky".into()], vec!["Wash 2".into(), "Wash".into()]));
    brush_settings(&mut other, crate::BrushSettingsAction::Undo).unwrap();
    assert_same_saved(&without_counters_and_view(&other.tools), &before, "undo");
    library_step(&mut other, restore(&pack, RestoreBackupMode::Replace));
    assert_eq!(library_names(&other.tools), ["Coast", "Desk"]);
    assert_eq!(set_names(&other.tools, LibraryKey::Main), ["Wash", "Kept from before restore"]);

    library_step(&mut s, restore(&old, RestoreBackupMode::Replace));
    assert_eq!(library_names(&s.tools), ["Capy Library"]);
    brush_settings(&mut s, crate::BrushSettingsAction::Undo).unwrap();
    brush_library(&mut s, restore(&old, RestoreBackupMode::Merge)).unwrap();
    assert_eq!((library_names(&s.tools), ResolvedLibrary::of(&s.tools).library_of(sets[0])), (vec!["Coast".into(), "Desk".into()], coast), "an old backup says nothing about libraries");
    brush_library(&mut s, BrushLibraryAction::MoveSets { sets: vec![sets[1], SetKey::Builtin(ToolGroup::Pen)], library: coast, before: None }).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveSets { sets: vec![sets[0]], library: LibraryKey::Main, before: None }).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let newer = *ResolvedLibrary::of(&s.tools).all_sets().iter().find(|set| set.is_own() && !sets.contains(set)).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveSets { sets: vec![newer], library: coast, before: None }).unwrap();
    library_step(&mut s, restore(&pack, RestoreBackupMode::Merge));
    let libraries = [sets[0], sets[1], SetKey::Builtin(ToolGroup::Pen), newer].map(|set| ResolvedLibrary::of(&s.tools).library_of(set));
    assert_eq!(libraries, [coast, LibraryKey::Main, LibraryKey::Main, coast], "every set of the backup goes back to its library, a newer one stays");
}

#[test]
fn an_exported_library_arrives_as_a_library_and_other_files_in_the_chosen_one() {
    use crate::brush_pack::{BrushExportTarget, ImportPackFilePlan};
    use crate::{BrushLibraryAction, LibraryKey, ResolvedLibrary, SetKey};
    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let sets = own_sets(&mut s, &[("Lines", DefaultBrushPreset::GPen), ("Wash", DefaultBrushPreset::Bright)]);
    let empty = s.mutate_session(|m| m.tools.new_set(Tool::Pencil, LibraryKey::Main, m.localization)).unwrap().unwrap();
    s.refresh_tools();
    let coast = new_library(&mut s, "Coast", &[sets[0], sets[1], empty]);
    brush_library(&mut s, BrushLibraryAction::SetSetIcon { set: sets[1], icon: Some(ToolGroup::Airbrush) }).unwrap();
    let exported = |s: &mut UiSession<Recorder>, target: BrushExportTarget| {
        brush_library(s, BrushLibraryAction::RequestExport { target: target.clone() }).unwrap();
        read_again(&s.tools.capture_brush_pack(&target, &loc).unwrap())
    };
    let (library_file, set_file) = (exported(&mut s, BrushExportTarget::Library { library: coast }), exported(&mut s, BrushExportTarget::Set { set: sets[0] }));
    assert!(library_file.makes_library && !set_file.makes_library);
    let import = |packs: &[&crate::brush_pack::BrushPack]| BrushLibraryAction::CommitImportPack {
        files: packs.iter().map(|&pack| ImportPackFilePlan { source_name: "file.capybrushes".into(), pack: pack.clone(), notes: Vec::new() }).collect(),
        skipped: Vec::new(),
    };

    let forest = new_library(&mut s, "Forest", &[]);
    brush_library(&mut s, BrushLibraryAction::ShowLibrary { library: Some(forest) }).unwrap();
    brush_library(&mut s, import(&[&library_file, &set_file])).unwrap();
    assert_eq!(s.state.notice.as_ref().unwrap().text.as_str(), "Imported 3 brushes into 3 sets");
    assert_eq!(library_names(&s.tools), ["Coast", "Forest", "Coast 2", "Capy Library"]);
    let arrived = ResolvedLibrary::of(&s.tools).libraries[2];
    assert_eq!((set_names(&s.tools, arrived), set_names(&s.tools, forest)), (set_names(&s.tools, coast), vec!["Lines".into()]));
    let resolved = ResolvedLibrary::of(&s.tools);
    let SetKey::Own(wash) = resolved.sets_of_library(arrived)[1] else { unreachable!() };
    assert_eq!(s.tools.sets[&wash].origin, Some(ToolGroup::Airbrush));
    brush_library(&mut s, BrushLibraryAction::ShowLibrary { library: Some(forest) }).unwrap();
    library_step(&mut s, import(&[&library_file, &set_file]));
    assert_eq!(set_names(&s.tools, forest), ["Lines", "Lines 2"]);
    brush_library(&mut s, BrushLibraryAction::ShowLibrary { library: Some(forest) }).unwrap();

    let new_set = |s: &mut UiSession<Recorder>| {
        brush_library(s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
        let resolved = ResolvedLibrary::of(&s.tools);
        resolved.library_of(*s.tools.sets.keys().last().map(|&id| SetKey::Own(id)).as_ref().unwrap())
    };
    assert_eq!(new_set(&mut s), forest);
    brush_library(&mut s, BrushLibraryAction::ShowLibrary { library: None }).unwrap();
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: sets[0] }).unwrap();
    assert_eq!(new_set(&mut s), coast);
    brush_library(&mut s, BrushLibraryAction::SelectRecent).unwrap();
    assert_eq!(new_set(&mut s), LibraryKey::Main);
    brush_settings(&mut s, crate::BrushSettingsAction::Close).unwrap();
    let line = ResolvedLibrary::of(&s.tools).brushes_of(sets[0])[0];
    s.dispatch(UiAction::SelectBrush { id: line }).unwrap();
    assert_eq!(new_set(&mut s), coast);
    let coast_sets = set_names(&s.tools, coast);
    brush_library(&mut s, import(&[&set_file])).unwrap();
    assert_eq!(set_names(&s.tools, coast), coast_sets, "a file doesn't go where the painter only looks");

    let mut tools = s.tools.clone();
    delete_library(&s, forest).into_op(LibraryKey::Main).unwrap().apply(&mut tools, &mut Default::default(), &loc).unwrap();
    let before = tools.sets.len();
    crate::BrushLibraryOp::ImportPack { files: vec![ImportPackFilePlan { source_name: "file.capybrushes".into(), pack: set_file, notes: Vec::new() }], skipped: Vec::new(), library: forest }
        .apply(&mut tools, &mut Default::default(), &loc).unwrap();
    assert_eq!(tools.sets.len(), before + 1);
    assert_eq!(ResolvedLibrary::of(&tools).library_of(SetKey::Own(*tools.sets.keys().last().unwrap())), LibraryKey::Main, "the library went while the file was read");
}

#[test]
fn unreadable_library_data_leaves_the_sets_and_the_readable_libraries() {
    use crate::{BrushLibraryAction, LibraryKey, ResolvedLibrary};
    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let sets = own_sets(&mut s, &[("Lines", DefaultBrushPreset::GPen), ("Wash", DefaultBrushPreset::Bright)]);
    let plain = serde_json::to_string(&s.editing_state()).unwrap();
    assert_eq!(serde_json::to_string(&EditingState::restore(&plain, &loc)).unwrap(), plain);
    let coast = new_library(&mut s, "Coast", &[sets[0]]);
    let forest = new_library(&mut s, "Forest", &[sets[1]]);
    brush_library(&mut s, BrushLibraryAction::ShowLibrary { library: Some(forest) }).unwrap();
    let saved = serde_json::to_value(s.editing_state()).unwrap();
    let gone = "0".repeat(31) + "7";
    let opened = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut saved = saved.clone();
        change(&mut saved["tools"]);
        let tools = EditingState::restore(&saved.to_string(), &loc).tools;
        assert_libraries_hold(&tools);
        assert!(sets.iter().all(|&set| ResolvedLibrary::of(&tools).has_set(set)));
        tools
    };
    let id = |library: LibraryKey| library.own().unwrap().to_string();
    let tools = opened(&|tools| {
        tools["libraries"][id(forest)] = serde_json::json!({ "name": 7 });
        tools["libraries"]["shelf"] = serde_json::json!({ "name": "Shelf" });
        tools["library_order"] = serde_json::json!([id(coast), "nonsense", 4, coast, coast, format!("uid:{gone}")]);
        tools["set_libraries"]["own:900"] = id(coast).into();
        tools["set_libraries"]["builtin:pencil"] = gone.clone().into();
        tools["main_library_name"] = "x".repeat(61).into();
        tools["folded_libraries"] = serde_json::json!([coast, 3, format!("uid:{gone}")]);
    });
    assert_eq!(library_names(&tools), ["Capy Library", "Coast"]);
    let resolved = ResolvedLibrary::of(&tools);
    assert_eq!((resolved.library_of(sets[0]), resolved.library_of(sets[1]), resolved.shown_library), (coast, LibraryKey::Main, None));
    assert_eq!(resolved.folded_libraries, [coast].into());
    for broken in [serde_json::json!(3), serde_json::json!("x"), serde_json::Value::Null] {
        let tools = opened(&|tools| tools["libraries"] = broken.clone());
        assert_eq!((library_names(&tools), tools.set_libraries.len()), (vec!["Capy Library".to_string()], 0));
        let tools = opened(&|tools| for key in ["library_order", "set_libraries", "main_library_name", "folded_libraries", "shown_library"] { tools[key] = broken.clone(); });
        assert_eq!(tools.libraries.len(), 2);
    }
}

#[test]
fn a_hundred_libraries_change_undo_and_restore_without_slowing_down() {
    use crate::brush_pack::{BrushExportTarget, ImportPackFilePlan, RestoreBackupMode};
    use crate::{BrushLibraryOp, LibraryKey, ResolvedLibrary, SetKey};
    let loc = Localizer::shared(UiLanguage::English);
    let mut slots = crate::ToolSlotMemory::default();
    let organized = |large: usize, small: usize| {
        let mut tools = ToolMemory::default();
        let libraries: Vec<_> = (0..100).map(|n| tools.add_library(format!("Library {n}"))).collect();
        let sets: Vec<_> = (0..300).map(|n| {
            let set = tools.new_set(Tool::Brush, libraries[if n < 100 { 0 } else { n % 100 }], &loc).unwrap();
            let ids: Vec<u32> = (0..if n == 0 { large } else { small }).map(|_| tools.alloc_brush_id().unwrap()).collect();
            for &id in &ids {
                tools.brushes.insert(id, crate::OwnBrush { base: DefaultBrushPreset::Bright as u32, name: format!("Brush {id}"), uid: Some(layer_core::authored::PortableId::random()), ..Default::default() });
            }
            tools.members.insert(set, ids);
            if let SetKey::Own(id) = set { tools.ensure_set_uid(id).unwrap(); }
            set
        }).collect();
        tools.pins = tools.brushes.keys().copied().collect();
        (tools, libraries, sets)
    };
    let (mut few, few_libraries, _) = organized(30, 0);
    few.refresh_all_compiled_curves();
    let backup = few.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
    let shared = few.capture_brush_pack(&BrushExportTarget::Library { library: few_libraries[0] }, &loc).unwrap();
    let (tools, libraries, sets) = organized(1_500, 10);
    let (same_names, ..) = organized(0, 0);
    let import = |library| BrushLibraryOp::ImportPack { files: vec![ImportPackFilePlan { source_name: "file.capybrushes".into(), pack: shared.clone(), notes: Vec::new() }], skipped: Vec::new(), library };
    let many = [
        ("new", BrushLibraryOp::NewLibrary { sets: sets.clone() }),
        ("move", BrushLibraryOp::MoveSets { sets: sets.iter().rev().copied().collect(), library: LibraryKey::Main, before: Some(SetKey::Builtin(ToolGroup::Pen)) }),
        ("rename", BrushLibraryOp::RenameLibrary { library: libraries[9], name: "Coast".into() }),
        ("reorder", BrushLibraryOp::ReorderLibrary { library: libraries[9], to_index: 0 }),
        ("merge", BrushLibraryOp::MergeLibrary { library: libraries[0] }),
        ("delete", BrushLibraryOp::DeleteLibrary { library: libraries[0], sets: sets.clone(), brushes: tools.members.values().flatten().copied().collect() }),
        ("delete set", BrushLibraryOp::DeleteSet { set: sets[0], brushes: tools.members[&sets[0]].clone() }),
        ("duplicate set", BrushLibraryOp::DuplicateSet { set: sets[1] }),
        ("import", import(LibraryKey::Main)),
    ];
    let restores = [
        ("merge backup", BrushLibraryOp::RestoreBackup { pack: Box::new(backup.clone()), mode: RestoreBackupMode::Merge, skipped: Vec::new() }),
        ("replace backup", BrushLibraryOp::RestoreBackup { pack: Box::new(backup.clone()), mode: RestoreBackupMode::Replace, skipped: Vec::new() }),
    ];
    for (start, name, op) in many.into_iter().map(|(name, op)| (&tools, name, op)).chain(restores.into_iter().map(|(name, op)| (&same_names, name, op))) {
        let mut changed = start.clone();
        let mut timed = |changed: &mut ToolMemory, op: &BrushLibraryOp| {
            let started = std::time::Instant::now();
            for _ in 0..3 { std::hint::black_box(ResolvedLibrary::of(changed)); }
            let resolved = started.elapsed();
            let receipt = op.apply(changed, &mut slots, &loc).unwrap();
            let steps = (started.elapsed() - resolved).as_secs_f64() * 3.0 / resolved.as_secs_f64();
            assert!(steps < 500.0, "{name}: as long as resolving the library {steps} times");
            receipt
        };
        let receipt = timed(&mut changed, &op);
        let after = without_counters_and_view(&changed);
        for (redo, expected) in [(false, &without_counters_and_view(start)), (true, &after)] {
            timed(&mut changed, &BrushLibraryOp::ApplyHistory { redo, step_id: 1, label: String::new(), target_brush: None, target_set: None, patch: Box::new(receipt.patch.clone()), slot_changes: Vec::new() });
            assert_same_saved(&without_counters_and_view(&changed), expected, name);
        }
    }
    assert_eq!(ResolvedLibrary::of(&tools).libraries.len(), 101);
}

fn side(s: &UiSession<Recorder>) -> Vec<String> {
    use crate::{LibrarySideRow, RowMark};
    let view = library_view(s);
    let marked = |mark, label: &str| match mark {
        RowMark::Plain => label.to_owned(),
        RowMark::Open => format!("({label})"),
        RowMark::Accent => format!("[{label}]"),
    };
    view.rows.iter().map(|row| match *row {
        LibrarySideRow::Recent => marked(view.recent_mark, "Recent"),
        LibrarySideRow::Heading(index) => {
            let heading = &view.headings[index];
            format!("{} {}", if heading.folded { "▸" } else { "▾" }, marked(heading.mark, &heading.label))
        }
        LibrarySideRow::Set(index) => marked(view.sets[index].mark, &view.sets[index].label),
    }).collect()
}

fn menu_text(sections: &[Vec<crate::ContextMenuItem>]) -> String {
    let item_text = |item: &crate::ContextMenuItem| {
        let sign = match (item.enabled, item.selected) { (false, _) => "-", (_, Some(true)) => "•", _ => "" };
        let below = if item.sections.is_empty() { String::new() } else { format!(" ›({})", menu_text(&item.sections)) };
        format!("{sign}{}{below}", item.label)
    };
    sections.iter().map(|section| section.iter().map(item_text).collect::<Vec<_>>().join(", ")).collect::<Vec<_>>().join(" / ")
}

fn notice(s: &UiSession<Recorder>) -> Option<(String, bool)> {
    s.state.notice.as_ref().map(|notice| (notice.text.to_string(), !notice.actions.is_empty()))
}

#[test]
fn one_library_shows_todays_list_and_two_show_headings_with_the_set_in_use_in_blue() {
    use crate::{BrushLibraryAction, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let pencil = SetKey::Builtin(ToolGroup::Pencil);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen)]);
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: pencil }).unwrap();
    let before = side(&s);
    assert_eq!((before[0].as_str(), before.len()), ("Recent", library_view(&s).sets.len() + 1));
    assert!(before.contains(&"(Pencil)".to_owned()) && before.contains(&"[Pen]".to_owned()));
    assert!(before.iter().all(|row| !row.starts_with('▾')));
    assert!(library_view(&s).destinations.title_menu(&Localizer::shared(UiLanguage::English)).is_none());

    let coast = new_library(&mut s, "Coast", &own);
    let rows = side(&s);
    assert_eq!(rows[..4], ["Recent", "▾ Coast", "Rocks", "▾ Capy Library"]);
    assert!(rows.contains(&"(Pencil)".to_owned()) && rows.contains(&"[Pen]".to_owned()));

    brush_library(&mut s, BrushLibraryAction::FoldLibrary { library: crate::LibraryKey::Main, folded: true }).unwrap();
    assert_eq!(side(&s), ["Recent", "▾ Coast", "Rocks", "▸ [Capy Library]"]);
    assert_eq!(library_view(&s).active_set(), Some(pencil));
    brush_library(&mut s, BrushLibraryAction::SelectRecent).unwrap();
    assert_eq!(side(&s)[0], "(Recent)");

    brush_library(&mut s, BrushLibraryAction::MergeLibrary { library: coast }).unwrap();
    assert_eq!(side(&s).last().unwrap(), "Rocks");
    assert_eq!(notice(&s), Some(("Merged Coast into Capy Library".into(), true)));
}

#[test]
fn a_library_shown_alone_names_the_drawer_and_changes_only_with_the_brush_in_use() {
    use crate::{BrushLibraryAction, LibraryKey, LibrarySource, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright)]);
    let coast = new_library(&mut s, "Coast", &own);
    let rock = s.tools.members[&own[0]][0];
    let empty = new_library(&mut s, "Empty", &[]);
    let show = |s: &mut UiSession<Recorder>, library| brush_library(s, BrushLibraryAction::ShowLibrary { library }).unwrap();

    show(&mut s, Some(coast));
    let view = library_view(&s);
    assert_eq!((view.eyebrow.as_ref(), view.active_set()), ("Coast", Some(own[0])));
    assert_eq!(side(&s), ["Recent", "(Rocks)", "Waves"]);
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: own[1] }).unwrap();
    assert_eq!(side(&s), ["Recent", "Rocks", "(Waves)"]);

    s.dispatch(UiAction::SelectBrush { id: rock }).unwrap();
    assert_eq!((side(&s), library_view(&s).active_set()), (vec!["Recent".to_owned(), "[Rocks]".into(), "(Waves)".into()], Some(own[1])));
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::RoughGPen as u32 }).unwrap();
    assert_eq!((library_view(&s).eyebrow.as_ref(), library_view(&s).active_set()), ("Capy Library", Some(SetKey::Builtin(ToolGroup::Pen))));

    show(&mut s, Some(empty));
    assert_eq!((library_view(&s).source.clone(), side(&s)), (LibrarySource::Recent, vec!["(Recent)".to_owned()]));
    show(&mut s, None);
    assert_eq!(library_view(&s).eyebrow.as_ref(), "Brushes");
    assert!(side(&s).contains(&"▾ Empty".to_owned()));
    let menu = library_view(&s).destinations.title_menu(&Localizer::shared(UiLanguage::English)).unwrap();
    assert_eq!(menu_text(&menu.sections), "•All Libraries / Coast, Empty, Capy Library");
    assert!(s.tools.has_library(LibraryKey::Main));
}

#[test]
fn a_fold_opens_only_for_something_made_renamed_brought_back_or_asked_for() {
    use crate::{BrushLibraryAction, BrushSettingsAction, LibraryKey, LibraryRename};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen)]);
    let coast = new_library(&mut s, "Coast", &own);
    let rock = s.tools.members[&own[0]][0];
    let folded = |s: &UiSession<Recorder>| s.tools.folded_libraries.contains(&coast);
    let fold = |s: &mut UiSession<Recorder>| {
        brush_library(s, BrushLibraryAction::FoldLibrary { library: coast, folded: true }).unwrap();
        assert!(folded(s));
    };
    fold(&mut s);
    s.dispatch(UiAction::SelectBrush { id: rock }).unwrap();
    brush_library(&mut s, BrushLibraryAction::SelectRecent).unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveSets { sets: vec![crate::SetKey::Builtin(ToolGroup::Pencil)], library: coast, before: None }).unwrap();
    assert!(folded(&s), "neither the brush in use nor a move opens a fold");
    assert_eq!(notice(&s), Some(("Moved Pencil to Coast".into(), true)));

    for action in [
        BrushLibraryAction::ShowInLibrary { id: rock },
        BrushLibraryAction::BeginRenameSet { set: own[0] },
        BrushLibraryAction::BeginRenameLibrary { library: coast },
        BrushLibraryAction::DuplicateSet { set: own[0] },
    ] {
        fold(&mut s);
        brush_library(&mut s, action.clone()).unwrap();
        assert_eq!(folded(&s), matches!(action, BrushLibraryAction::BeginRenameLibrary { .. }), "{action:?}");
    }
    let copy = library_view(&s).renaming;
    assert!(matches!(copy, Some(LibraryRename::Set(set)) if set != own[0]));
    brush_library(&mut s, BrushLibraryAction::CancelRename).unwrap();
    assert_eq!(library_view(&s).renaming, None);

    delete_set(&mut s, own[0]).unwrap();
    fold(&mut s);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert!(!folded(&s));
    brush_library(&mut s, BrushLibraryAction::ShowLibrary { library: Some(LibraryKey::Main) }).unwrap();
    brush_library(&mut s, BrushLibraryAction::ShowInLibrary { id: rock }).unwrap();
    assert_eq!((library_view(&s).eyebrow.as_ref(), library_view(&s).active_set()), ("Coast", Some(own[0])));
}

#[test]
fn a_set_moves_to_a_new_library_from_a_closed_drawer_and_the_name_field_is_open() {
    use crate::{BrushLibraryAction, BrushSettingsAction, LibraryRename};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen)]);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    assert!(s.state.brush_settings.is_none());
    let before = without_counters_and_view(&s.tools);
    let menu = s.brush_library_set_menu(own[0]).unwrap();
    assert_eq!(menu_text(&menu.sections).replace(", Pen, Ink, Marker, Charcoal, Pastel, Watercolor, Paint, Oil paint, Eraser, Airbrush, Texture, Blend, Paint mixing, Effects, Liquify, Retouch", ", …"),
        "Rename…, Icon ›(•Automatic / Pencil, …), Duplicate Set, Move to New Library, Tool ›(•Automatic / Pen, Pencil, Paint Brush, Airbrush) / Export ›(Capy Canvas…, Photoshop (.abr)…) / Delete Set");
    let row = menu.sections.iter().flatten().find(|item| item.label == "Move to New Library").unwrap();
    s.dispatch(row.action.clone().unwrap()).unwrap();
    let Some(LibraryRename::Library(_)) = library_view(&s).renaming else { panic!("no name field") };
    assert_eq!(library_view(&s).active_set(), Some(own[0]));
    assert!(["", " capy library "].iter().all(|taken| library_view(&s).rename_action(taken).is_none()));
    s.dispatch(library_view(&s).rename_action(" Coast ").unwrap()).unwrap();
    assert_eq!((library_names(&s.tools), library_view(&s).renaming), (vec!["Coast".to_owned(), "Capy Library".into()], None));
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_same_saved(&without_counters_and_view(&s.tools), &before, "one step");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    brush_library(&mut s, BrushLibraryAction::BeginRenameSet { set: own[0] }).unwrap();
    assert_eq!((library_view(&s).renaming_set(), library_view(&s).renaming_name()), (Some(own[0]), "Rocks"));
    let step = s.brush_history.latest_step_id();
    s.dispatch(library_view(&s).rename_action("Rocks").unwrap()).unwrap();
    assert_eq!((library_view(&s).renaming, s.brush_history.latest_step_id()), (None, step));
}

#[test]
fn menus_offer_what_fits_the_library_the_set_and_the_brush() {
    use crate::{BrushLibraryAction, LibraryKey, SetKey};
    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen)]);
    let add = |s: &UiSession<Recorder>| menu_text(&library_view(s).add_menu(&loc).sections);
    let menu = |s: &UiSession<Recorder>, library| menu_text(&library_view(s).library_menu(library, &loc).unwrap().sections);
    assert_eq!(add(&s), "New Brush, New Set, New Library / Import Brushes…, Back Up Brushes…");
    assert!(library_view(&s).library_menu(LibraryKey::Main, &loc).is_none());
    let coast = new_library(&mut s, "Coast", &own);
    let app = new_library(&mut s, "App sets", &[SetKey::Builtin(ToolGroup::Pencil)]);
    let empty = new_library(&mut s, "Empty", &[]);
    assert_eq!(menu(&s, LibraryKey::Main), "Rename… / Export…");
    assert_eq!(menu(&s, coast), "Rename… / Export… / Merge into Capy Library / Delete Library");
    assert_eq!(menu(&s, app), "Rename… / Export… / -Merge into Capy Library / Delete Library");
    assert_eq!(menu(&s, empty), "Rename… / -Export… / -Merge into Capy Library / Delete Library");
    brush_library(&mut s, BrushLibraryAction::BeginRenameLibrary { library: empty }).unwrap();
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Brush }).unwrap();
    let bare = library_view(&s).renaming_set().unwrap();
    brush_library(&mut s, BrushLibraryAction::MoveSets { sets: vec![bare], library: empty, before: None }).unwrap();
    assert_eq!(menu(&s, empty), "Rename… / -Export… / Merge into Capy Library / Delete Library", "sets without brushes");
    assert!(menu_text(&library_view(&s).set_menu(bare, &loc).unwrap().sections).contains(" / -Export ›("));
    brush_library(&mut s, BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Mine".into() }).unwrap();
    assert!(menu(&s, coast).contains("Merge into Mine"));

    let set = |s: &UiSession<Recorder>, set| menu_text(&library_view(s).set_menu(set, &loc).unwrap().sections);
    assert_eq!(set(&s, SetKey::Builtin(ToolGroup::Pencil)), "Duplicate Set, Move to Library ›(Coast, -App sets, Empty, Mine / New Library) / Export ›(Capy Canvas…, Photoshop (.abr)…)");
    assert!(set(&s, own[0]).contains("), Duplicate Set, Move to Library ›(-Coast, App sets, Empty, Mine / New Library), Tool"));

    brush_library(&mut s, BrushLibraryAction::SelectSet { set: own[0] }).unwrap();
    let rock = s.tools.members[&own[0]][0];
    let brush = menu_text(&library_view(&s).brush_menu(rock, &loc).unwrap().sections);
    assert_eq!(brush, "Edit Brush… / Pin to Recent, Duplicate, Rename…, Move to Set… / Export ›(Capy Canvas…, Photoshop (.abr)…) / Delete");
}

#[test]
fn move_to_set_lists_every_set_by_library_and_never_switches_the_brush() {
    use crate::{BrushLibraryAction, BrushSettingsAction, SetListPurpose};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright)]);
    let rock = s.tools.members[&own[0]][0];
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: own[0] }).unwrap();
    let open = |s: &mut UiSession<Recorder>| {
        let loc = Localizer::shared(UiLanguage::English);
        let menu = library_view(s).brush_menu(rock, &loc).unwrap();
        let action = menu.sections.into_iter().flatten().find(|item| item.label == "Move to Set…").unwrap().action.unwrap();
        s.dispatch(action).unwrap();
    };
    let list = |s: &UiSession<Recorder>| s.state.set_list.as_ref().map(|list| list.rows.iter()
        .map(|row| format!("{}{}", match (row.icon, row.enabled) { (None, _) => "# ", (_, false) => "-", _ => "" }, row.label)).collect::<Vec<_>>());
    open(&mut s);
    let rows = list(&s).unwrap();
    assert!(rows.iter().all(|row| !row.starts_with('#')), "{rows:?}");
    assert!(rows.contains(&"-Rocks".to_owned()) && rows.contains(&"Blend".to_owned()) && rows.contains(&"Eraser".to_owned()), "{rows:?}");
    new_library(&mut s, "Coast", &own);
    assert!(list(&s).is_none(), "any other action closes the list");
    open(&mut s);
    assert_eq!(list(&s).unwrap()[..5], ["New Set", "# Coast", "-Rocks", "Waves", "# Capy Library"]);
    for (query, rows) in [
        ("wav", vec!["New Set", "# Coast", "Waves"]),
        ("COAST", vec!["New Set", "# Coast", "-Rocks", "Waves"]),
        ("nothing", vec!["New Set"]),
    ] {
        brush_library(&mut s, BrushLibraryAction::SearchSetList { query: query.into() }).unwrap();
        assert_eq!(list(&s).unwrap(), rows, "{query}");
        assert!(s.state.set_list.as_ref().unwrap().empty.is_none());
    }
    brush_library(&mut s, BrushLibraryAction::SearchSetList { query: "blend".into() }).unwrap();
    let (active, looked_at) = (s.state.brush.preset, library_view(&s).active_set());
    let action = s.state.set_list.as_ref().unwrap().rows.iter().find(|row| &*row.label == "Blend").unwrap().action.clone().unwrap();
    s.dispatch(action).unwrap();
    assert!(list(&s).is_none());
    assert_eq!((s.state.brush.preset, library_view(&s).active_set()), (active, looked_at));
    assert_eq!(crate::ResolvedLibrary::of(&s.tools).set_of(rock), Some(crate::SetKey::Builtin(ToolGroup::Blend)));
    assert_eq!(notice(&s).map(|(text, undo)| (text.ends_with("to Blend"), undo)), Some((true, true)));
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();

    open(&mut s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    assert!(list(&s).is_none());
    assert!(brush_library(&mut s, BrushLibraryAction::OpenSetList { purpose: SetListPurpose::MoveBrushes { ids: [rock].into() } }).is_ok());
    assert!(list(&s).is_some_and(|rows| rows.contains(&"Waves".to_owned())), "the Tool Set opens it without the drawer");
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Menu { id: rock, action: crate::BrushMenuAction::Delete } }).unwrap();
    assert!(list(&s).is_none(), "nothing is left to move");
}

#[test]
fn move_to_set_starts_with_new_set_for_one_or_several_brushes_in_one_step() {
    use crate::{BrushLibraryAction, BrushSettingsAction, LibraryRename, RowMark, SetKey, SetListKey, SetListPurpose};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright)]);
    let coast = new_library(&mut s, "Coast", &own);
    let rock = s.tools.members[&own[0]][0];
    brush_library(&mut s, BrushLibraryAction::CopyBrushes { ids: [DefaultBrushPreset::Monoline as u32].into(), destination: own[0], index: None }).unwrap();
    let second = *s.tools.members[&own[0]].last().unwrap();

    brush_library(&mut s, BrushLibraryAction::OpenSetList { purpose: SetListPurpose::MoveBrushes { ids: [rock, second].into() } }).unwrap();
    let view = s.state.set_list.as_ref().unwrap();
    assert_eq!(view.rows.first().map(|r| (r.key, &*r.label)), Some((SetListKey::NewSet, "New Set")));
    assert_eq!(view.start(), None);
    let mut with_active = (**view).clone();
    with_active.rows.iter_mut().find(|r| r.key == SetListKey::Set(own[1])).unwrap().mark = RowMark::Accent;
    assert_eq!(with_active.start(), Some(SetListKey::Set(own[1])));

    brush_library(&mut s, BrushLibraryAction::SearchSetList { query: "wav".into() }).unwrap();
    let wav = s.state.set_list.as_ref().unwrap();
    assert_eq!((wav.rows[0].key, wav.start()), (SetListKey::NewSet, Some(SetListKey::Set(own[1]))));
    brush_library(&mut s, BrushLibraryAction::SearchSetList { query: "coast".into() }).unwrap();
    let by_lib = s.state.set_list.as_ref().unwrap();
    assert_eq!((by_lib.rows[0].key, by_lib.start()), (SetListKey::NewSet, Some(SetListKey::Set(own[1]))));
    brush_library(&mut s, BrushLibraryAction::SearchSetList { query: "rock".into() }).unwrap();
    let disabled_only = s.state.set_list.as_ref().unwrap();
    assert_eq!((disabled_only.rows[0].key, disabled_only.start()), (SetListKey::NewSet, None));
    brush_library(&mut s, BrushLibraryAction::SearchSetList { query: "nothing".into() }).unwrap();
    let only = s.state.set_list.as_ref().unwrap();
    assert_eq!((only.rows.len(), only.start()), (1, Some(SetListKey::NewSet)));

    let before = without_counters_and_view(&s.tools);
    let action = only.rows[0].action.clone().unwrap();
    s.dispatch(action).unwrap();
    let Some(LibraryRename::Set(created)) = library_view(&s).renaming else { panic!("name field not open") };
    assert_eq!(ResolvedLibrary::of(&s.tools).library_of(created), coast);
    assert_eq!(s.tools.members[&created], [rock, second]);
    let SetKey::Own(own_id) = created else { panic!("expected own set") };
    assert_eq!(s.tools.sets[&own_id].tool, Tool::Pen);
    s.dispatch(library_view(&s).rename_action("Shore Inks").unwrap()).unwrap();
    assert_eq!(library_view(&s).renaming, None);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_same_saved(&without_counters_and_view(&s.tools), &before, "one undo step removes new set and puts brushes back");
    brush_settings(&mut s, BrushSettingsAction::Redo).unwrap();
    assert_eq!(s.tools.members[&created], [rock, second]);
    assert_eq!(s.tools.sets[&own_id].name, "Shore Inks");
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_same_saved(&without_counters_and_view(&s.tools), &before, "second undo matches before");

    let forest = new_library(&mut s, "Forest", &[]);
    brush_library(&mut s, BrushLibraryAction::ShowLibrary { library: Some(forest) }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    brush_library(&mut s, BrushLibraryAction::OpenSetList { purpose: SetListPurpose::MoveBrushes { ids: [rock].into() } }).unwrap();
    let action = s.state.set_list.as_ref().unwrap().rows.first().unwrap().action.clone().unwrap();
    s.dispatch(action).unwrap();
    let Some(LibraryRename::Set(in_shown)) = library_view(&s).renaming else { panic!("drawer should open with rename field") };
    assert_eq!(ResolvedLibrary::of(&s.tools).library_of(in_shown), forest);
    assert_eq!(s.tools.members[&in_shown], [rock]);
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_eq!(ResolvedLibrary::of(&s.tools).set_of(rock), Some(own[0]));
}

#[test]
fn the_erasers_drawer_keeps_its_first_set_and_follows_libraries() {
    use crate::{BrushLibraryAction, LibraryKey, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen)]);
    let family = Some(crate::BrushSetFamily::Eraser);
    let s_mut = s.brush_settings.as_mut().unwrap();
    (s_mut.family, s_mut.browsing_tool) = (family, Tool::Eraser);
    let eraser = SetKey::Builtin(ToolGroup::Eraser);
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: eraser }).unwrap();
    assert_eq!(side(&s)[..2], ["Recent", "(Eraser)"]);
    let steps = |s: &UiSession<Recorder>| library_view(s).sets.iter().take(3).map(|row| (row.movable, row.steps.up, row.steps.down)).collect::<Vec<_>>();
    assert_eq!(steps(&s), [(false, false, false), (true, false, true), (true, true, true)]);
    let coast = new_library(&mut s, "Coast", &own);
    let session = s.brush_settings.as_mut().unwrap();
    (session.family, session.browsing_tool) = (family, Tool::Eraser);
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: eraser }).unwrap();
    assert_eq!(side(&s)[..5], ["Recent", "▾ Coast", "Rocks", "▾ Capy Library", "(Eraser)"]);
    brush_library(&mut s, BrushLibraryAction::MoveSets { sets: vec![eraser], library: coast, before: None }).unwrap();
    assert_eq!(side(&s)[..4], ["Recent", "▾ Coast", "(Eraser)", "Rocks"]);
    assert_eq!(library_view(&s).headings.iter().map(|heading| (heading.key == LibraryKey::Main, heading.steps.up, heading.steps.down)).collect::<Vec<_>>(), [(false, false, true), (true, true, false)]);
}

#[test]
fn an_empty_set_made_under_airbrush_in_paint_keeps_its_place_when_paint_brushes_move_in() {
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::Paintbrush);
    let imported = own_sets(&mut s, &[("Pack", DefaultBrushPreset::Bright)])[0];
    for preset in [DefaultBrushPreset::Scrub, DefaultBrushPreset::Bright] {
        brush_library(&mut s, BrushLibraryAction::CopyBrushes { ids: [preset as u32].into(), destination: imported, index: None }).unwrap();
    }
    let brushes = s.tools.members[&imported].clone();
    s.dispatch(UiAction::Invoke { command: CommandId::Airbrush }).unwrap();
    brush_library(&mut s, BrushLibraryAction::OpenLibrary).unwrap();
    let under = |tools: &ToolMemory, set| ResolvedLibrary::of(tools).tools_of_set(set).to_vec();
    let new_set = |s: &mut UiSession<Recorder>| {
        let known: Vec<_> = s.tools.sets.keys().copied().collect();
        let action = library_view(s).add_menu(&Localizer::shared(UiLanguage::English)).sections[0][1].action.clone().unwrap();
        s.dispatch(action).unwrap();
        SetKey::Own(*s.tools.sets.keys().find(|id| !known.contains(id)).unwrap())
    };
    let before = without_counters_and_view(&s.tools);
    let set = new_set(&mut s);
    let empty = without_counters_and_view(&s.tools);
    for &brush in &brushes {
        brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [brush].into(), destination: set, index: None }).unwrap();
        assert_eq!(under(&s.tools, set), [Tool::Airbrush]);
    }
    let restarted = EditingState::restore(&serde_json::to_string(&s.editing_state()).unwrap(), &Localizer::shared(UiLanguage::English));
    assert_eq!((under(&restarted.tools, set), restarted.tools.members[&set].clone()), (vec![Tool::Airbrush], brushes.clone()));
    let menu = s.brush_library_set_menu(set).unwrap();
    assert!(menu_text(&menu.sections).contains("Tool ›(Automatic / Pen, Pencil, Paint Brush, •Airbrush)"));
    for left in (0..brushes.len()).rev() {
        brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
        assert_eq!((under(&s.tools, set), ResolvedLibrary::of(&s.tools).brushes_of(set).len()), (vec![Tool::Airbrush], left), "one step for each brush");
    }
    assert_same_saved(&without_counters_and_view(&s.tools), &empty, "the empty set");
    for _ in &brushes { brush_settings(&mut s, BrushSettingsAction::Redo).unwrap(); }
    brush_library(&mut s, BrushLibraryAction::ShowSetUnder { set, tool: None }).unwrap();
    assert_eq!(under(&s.tools, set), [Tool::Brush]);
    for _ in 0..brushes.len() + 2 { brush_settings(&mut s, BrushSettingsAction::Undo).unwrap(); }
    assert_same_saved(&without_counters_and_view(&s.tools), &before, "no set");

    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    let set = new_set(&mut s);
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: brushes.into(), destination: set, index: None }).unwrap();
    assert_eq!(under(&s.tools, set), [Tool::Brush]);
}

fn row_of(s: &UiSession<Recorder>, label: &str) -> usize {
    side(s).iter().position(|row| row.trim_matches(['▾', '▸', ' ', '[', ']', '(', ')']) == label).unwrap_or_else(|| panic!("{label}: {:?}", side(s)))
}

#[test]
fn a_set_drops_onto_headings_and_between_the_rows_of_any_library() {
    use crate::{BrushLibraryAction, LayerDropPosition, LibraryKey, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright), ("Sand", DefaultBrushPreset::Bright)]);
    let coast = new_library(&mut s, "Coast", &own);
    let (pencil, pen) = (SetKey::Builtin(ToolGroup::Pencil), SetKey::Builtin(ToolGroup::Pen));
    let drop = |s: &UiSession<Recorder>, set, over: &str, after| library_view(s).drop_sets(vec![set], row_of(s, over), after);
    let place = |sets: &[SetKey], library, before| Some(BrushLibraryAction::MoveSets { sets: sets.to_vec(), library, before });

    assert_eq!(drop(&s, own[2], "Rocks", true).unwrap().action, place(&[own[2]], coast, Some(own[1])));
    assert_eq!(drop(&s, own[0], "Sand", true).unwrap().action, place(&[own[0]], coast, None));
    for (over, after) in [("Rocks", true), ("Waves", false), ("Waves", true), ("Sand", false)] {
        assert_eq!(drop(&s, own[1], over, after).unwrap().action, None, "{over} {after}");
    }
    let into = drop(&s, pencil, "Coast", false).unwrap();
    assert_eq!((into.row, into.position, into.action), (row_of(&s, "Coast"), LayerDropPosition::Into, place(&[pencil], coast, None)));
    assert!(drop(&s, own[0], "Coast", true).is_none() && drop(&s, own[0], "Recent", true).is_none());
    assert_eq!(drop(&s, own[0], "Pencil", false).unwrap().action, place(&[own[0]], LibraryKey::Main, Some(pencil)));

    let order: Vec<SetKey> = ResolvedLibrary::of(&s.tools).sets_of_library(LibraryKey::Main).to_vec();
    let last = library_view(&s).sets.iter().rfind(|row| row.library == LibraryKey::Main).unwrap().clone();
    let below = drop(&s, own[0], &last.label, true).unwrap().action.unwrap();
    library_step(&mut s, below);
    let sets = ResolvedLibrary::of(&s.tools).sets_of_library(LibraryKey::Main).to_vec();
    let at = sets.iter().position(|&set| set == last.key).unwrap();
    assert_eq!((sets[at + 1], sets.len()), (own[0], order.len() + 1));
    assert_eq!(notice(&s).unwrap().0, "Moved Rocks to Capy Library");

    let swap = drop(&s, pen, "Pencil", false).unwrap().action.unwrap();
    s.state.notice = None;
    library_step(&mut s, swap);
    assert_eq!((ResolvedLibrary::of(&s.tools).sets_of_library(LibraryKey::Main)[..2].to_vec(), notice(&s)), (vec![pen, pencil], None));
}

#[test]
fn a_library_drops_above_or_below_a_whole_other_library() {
    use crate::{BrushLibraryAction, LayerDropPosition, LibraryKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright), ("Sand", DefaultBrushPreset::Bright)]);
    let coast = new_library(&mut s, "Coast", &own);
    let empty = new_library(&mut s, "Empty", &[]);
    let drop = |s: &UiSession<Recorder>, library, over: &str, after| {
        let drop = library_view(s).drop_library(library, row_of(s, over), after).unwrap();
        (side(s)[drop.row].clone(), drop.position, drop.action)
    };
    let to = |library, to_index| Some(BrushLibraryAction::ReorderLibrary { library, to_index });
    let last_main = side(&s).last().unwrap().clone();
    assert_eq!(drop(&s, empty, "Rocks", false), ("▾ Coast".into(), LayerDropPosition::Above, to(empty, 0)));
    assert_eq!(drop(&s, LibraryKey::Main, "Waves", true), ("Sand".into(), LayerDropPosition::Below, to(LibraryKey::Main, 1)));
    assert_eq!(drop(&s, empty, "Waves", true), ("Sand".into(), LayerDropPosition::Below, None));
    assert_eq!(drop(&s, coast, "Empty", true), ("▾ Empty".into(), LayerDropPosition::Below, to(coast, 1)));
    assert_eq!(drop(&s, coast, last_main.trim_matches(['[', ']', '(', ')']), true), (last_main, LayerDropPosition::Below, to(coast, 2)));
    assert!(library_view(&s).drop_library(coast, row_of(&s, "Recent"), true).is_none());

    let first = drop(&s, empty, "Coast", false).2.unwrap();
    library_step(&mut s, first);
    assert_eq!(library_names(&s.tools), ["Empty", "Coast", "Capy Library"]);
    assert_eq!(library_view(&s).step_library(empty, -1), None);
    s.dispatch(library_view(&s).step_library(coast, 1).unwrap()).unwrap();
    assert_eq!(library_names(&s.tools), ["Empty", "Capy Library", "Coast"]);
    s.dispatch(library_view(&s).step_library(LibraryKey::Main, -1).unwrap()).unwrap();
    assert_eq!(library_names(&s.tools), ["Capy Library", "Empty", "Coast"]);
}

#[test]
fn a_library_opened_under_a_drag_closes_again_unless_something_lands_in_it() {
    use crate::{BrushLibraryAction, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright)]);
    let coast = new_library(&mut s, "Coast", &own[..1]);
    let hills = new_library(&mut s, "Hills", &own[1..]);
    for library in [coast, hills] { brush_library(&mut s, BrushLibraryAction::FoldLibrary { library, folded: true }).unwrap(); }
    let pen = SetKey::Builtin(ToolGroup::Pen);
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: pen }).unwrap();
    let drawn = library_view(&s).brushes[1].id;
    let heads = |s: &UiSession<Recorder>| side(s)[row_of(s, "Coast")..row_of(s, "Capy Library")].to_vec();
    let spring = |s: &mut UiSession<Recorder>| {
        for library in [coast, hills] { brush_library(s, BrushLibraryAction::OpenForDrop { library }).unwrap(); }
        assert_eq!(heads(s), ["▾ Coast", "Rocks", "▾ Hills", "Waves"]);
        assert!(s.tools.folded_libraries.contains(&coast), "a spring opening is not saved");
    };
    assert_eq!((heads(&s), library_view(&s).end_drop()), (vec!["▸ Coast".to_owned(), "▸ Hills".into()], None));

    spring(&mut s);
    let end = library_view(&s).end_drop().unwrap();
    s.dispatch(end).unwrap();
    assert_eq!(heads(&s), ["▸ Coast", "▸ Hills"]);

    spring(&mut s);
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: own[0] }).unwrap();
    assert_eq!(heads(&s), ["▾ Coast", "(Rocks)", "▾ Hills", "Waves"], "the set opened under the drag keeps its library open");
    let landed = library_view(&s).drop_brushes([drawn].into(), Some(pen), Some((0, true)), false).unwrap().unwrap();
    assert_eq!(landed, BrushLibraryAction::MoveBrushes { ids: [drawn].into(), destination: own[0], index: Some(1) });
    brush_library(&mut s, landed).unwrap();
    assert_eq!(heads(&s), ["▾ Coast", "(Rocks)", "▸ Hills"]);
    let name = s.tools.label(drawn, &s.state.localization).unwrap();
    assert_eq!(notice(&s), Some((format!("Moved {name} to Rocks"), true)));
    assert!(!s.tools.folded_libraries.contains(&coast) && s.tools.folded_libraries.contains(&hills));
}

fn manage_workspace(s: &mut UiSession<Recorder>) {
    s.configure_workspace_manager(ManagedWorkspace {
        id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
        switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
    }).unwrap();
}

fn answer_library_step(s: &mut UiSession<Recorder>, kept: bool) {
    let op = s.state.requests.iter().rev().find_map(|request| match &request.kind {
        HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
        _ => None,
    }).unwrap();
    if kept {
        let loc = s.localization().clone();
        let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
        s.apply_accepted_brush_op(None, None, receipt).unwrap();
    } else {
        s.finish_rejected_brush_op(op.history_step_id());
    }
}

#[test]
fn a_library_opened_under_a_drag_waits_for_the_step_to_be_kept_or_refused() {
    use crate::BrushLibraryAction;
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen)]);
    let coast = new_library(&mut s, "Coast", &own);
    brush_library(&mut s, BrushLibraryAction::FoldLibrary { library: coast, folded: true }).unwrap();
    manage_workspace(&mut s);
    let open = |s: &UiSession<Recorder>| !library_view(s).headings[0].folded;
    for kept in [false, true] {
        brush_library(&mut s, BrushLibraryAction::OpenForDrop { library: coast }).unwrap();
        brush_library(&mut s, BrushLibraryAction::CopyBrushes { ids: [DefaultBrushPreset::Pencil as u32].into(), destination: own[0], index: None }).unwrap();
        assert!(open(&s) && s.tools.folded_libraries.contains(&coast), "open until the step has an answer");
        answer_library_step(&mut s, kept);
        assert_eq!((open(&s), s.tools.folded_libraries.contains(&coast)), (kept, !kept));
    }
}

#[test]
fn held_brush_size_survives_managed_rename_replies_and_tools_reload() {
    use crate::{BrushLibraryAction, LibraryKey};
    let cid = |serial| ContactId::new(1, std::num::NonZeroU64::new(serial).unwrap());
    let size = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let gpen = DefaultBrushPreset::GPen as u32;

    for kept in [false, true] {
        let mut s = open_brush_library(DefaultBrushPreset::GPen);
        s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
        manage_workspace(&mut s);
        let controls = s.test_controls();
        let size_ref = controls.find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None))
            .or_else(|| controls.find_action(ControlSurface::ToolPanel, &size(ContactPhase::Down, None)))
            .expect("size offer");

        brush_library(&mut s, BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() }).unwrap();
        let id = cid(1);
        assert!(s.dispatch(ControlInput::down(size_ref, id, 0, size(ContactPhase::Down, Some(18.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(id, size(ContactPhase::Move, Some(42.0)))).unwrap().control_admitted);
        assert!((s.state.brush.diameter - 42.0).abs() < 1e-3);
        assert!((s.tools.brush(gpen).unwrap().diameter - 18.0).abs() < 1e-3);

        let _ = s.dispatch(ControlInput::up(id, size(ContactPhase::Up, Some(64.0)))).unwrap();
        answer_library_step(&mut s, kept);
        assert!((s.state.brush.diameter - 64.0).abs() < 1e-3, "kept={kept}: visible size");
        assert!((s.tools.brush(gpen).unwrap().diameter - 64.0).abs() < 1e-3, "kept={kept}: stored size");
    }

    for cancel in [false, true] {
        let mut s = open_brush_library(DefaultBrushPreset::GPen);
        s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
        let controls = s.test_controls();
        let size_ref = controls.find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None))
            .or_else(|| controls.find_action(ControlSurface::ToolPanel, &size(ContactPhase::Down, None)))
            .expect("size offer");

        let id = cid(2);
        assert!(s.dispatch(ControlInput::down(size_ref, id, 0, size(ContactPhase::Down, Some(18.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(id, size(ContactPhase::Move, Some(42.0)))).unwrap().control_admitted);
        let mut reloaded = s.tools.snapshot();
        reloaded.set_override(gpen, "size", 32.0, s.localization()).unwrap();
        s.apply_tools_reload(reloaded, s.state.tool_slots.clone()).unwrap();
        assert!((s.state.brush.diameter - 42.0).abs() < 1e-3, "cancel={cancel}: visible stays 42 after reload");
        assert!((s.tools.brush(gpen).unwrap().diameter - 32.0).abs() < 1e-3);

        if cancel {
            assert!(s.dispatch(ControlInput::cancel(id)).unwrap().control_admitted);
            assert!((s.state.brush.diameter - 32.0).abs() < 1e-3);
            assert!((s.tools.brush(gpen).unwrap().diameter - 32.0).abs() < 1e-3);
        } else {
            assert!(s.dispatch(ControlInput::lost(id)).unwrap().control_admitted);
            assert!((s.state.brush.diameter - 42.0).abs() < 1e-3);
            assert!((s.tools.brush(gpen).unwrap().diameter - 42.0).abs() < 1e-3);
        }
    }
}

#[test]
fn duplicating_a_set_while_holding_spacing_finishes_source_and_copies_held_value() {
    use crate::{BrushLibraryAction, BrushSettingsAction, SetKey};
    let mut s = session(Platform::Gtk);
    let pb = DefaultBrushPreset::Airbrush as u32;
    s.select_brush(pb).unwrap();
    let paint_set = ResolvedLibrary::of(&s.tools).set_of(pb).expect("airbrush set");
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let before = s.tools.brush(pb).unwrap().spacing;
    let moved = (before + 0.25).min(0.9);
    let contact = |phase, value| UiAction::ToolSettingContact { id: "spacing".into(), phase, value, gesture_id: 0 };
    let controls = s.test_controls();
    let spacing_ref = controls.find_action(ControlSurface::BrushSettings, &contact(ContactPhase::Down, None))
        .or_else(|| controls.find_action(ControlSurface::ToolPanel, &contact(ContactPhase::Down, None)))
        .expect("spacing offer");
    let cid = ContactId::new(1, std::num::NonZeroU64::new(1).unwrap());

    assert!(s.dispatch(ControlInput::down(spacing_ref, cid, 0, contact(ContactPhase::Down, Some(before)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(cid, contact(ContactPhase::Move, Some(moved)))).unwrap().control_admitted);
    assert!((s.engine.configured_brush().spacing - moved).abs() < 1e-4);
    assert!((s.tools.brush(pb).unwrap().spacing - before).abs() < 1e-4, "storage stays unchanged while holding spacing");

    let sets_before: Vec<SetKey> = ResolvedLibrary::of(&s.tools).all_sets().to_vec();
    brush_library(&mut s, BrushLibraryAction::DuplicateSet { set: paint_set }).unwrap();
    let resolved = ResolvedLibrary::of(&s.tools);
    let copied_set = resolved.all_sets().iter().copied().find(|set| !sets_before.contains(set)).expect("duplicated set");
    let pb_index = resolved.brushes_of(paint_set).iter().position(|&id| id == pb).expect("paintbrush in paint set");
    let copied_pb = resolved.brushes_of(copied_set)[pb_index];
    assert!((s.tools.brush(pb).unwrap().spacing - moved).abs() < 1e-4, "source brush finished at held spacing");
    assert!((s.tools.brush(copied_pb).unwrap().spacing - moved).abs() < 1e-4, "copied brush received held spacing");
}

#[test]
fn brush_slider_waits_once_projects_up_seals_tails_and_orders_choice_across_rename_replies() {
    use crate::{BrushLibraryAction, BrushSettingsAction, SetKey};
    let cid = |serial| ContactId::new(1, std::num::NonZeroU64::new(serial).unwrap());
    let size = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let gpen = DefaultBrushPreset::GPen as u32;

    for kept in [false, true] {
        for before_down in [false, true] {
            for end in ["up", "lost", "cancel"] {
                let mut s = open_brush_library(DefaultBrushPreset::GPen);
                s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
                manage_workspace(&mut s);
                let controls = s.test_controls();
                let size_ref = controls.find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None))
                    .or_else(|| controls.find_action(ControlSurface::ToolPanel, &size(ContactPhase::Down, None))).unwrap();

                if before_down { rename_main(&mut s, "Desk"); }
                let id = cid(1);
                assert!(s.dispatch(ControlInput::down(size_ref, id, 0, size(ContactPhase::Down, Some(18.0)))).unwrap().control_admitted);
                assert!(s.dispatch(ControlInput::moved(id, size(ContactPhase::Move, Some(42.0)))).unwrap().control_admitted);
                if !before_down { rename_main(&mut s, "Desk"); }

                match end {
                    "up" => {
                        let up = s.dispatch(ControlInput::up(id, size(ContactPhase::Up, Some(64.0)))).unwrap();
                        assert!(up.control_admitted, "kept={kept} before_down={before_down}: Up admitted");
                        assert!((s.state.brush.diameter - 64.0).abs() < 1e-3, "kept={kept} before_down={before_down}: 64 visible before reply");
                        assert!((s.tools.brush(gpen).unwrap().diameter - 18.0).abs() < 1e-3);
                        assert_eq!(s.queued_brush_actions().count(), 1);
                        assert!(!s.dispatch(ControlInput::moved(id, size(ContactPhase::Move, Some(90.0)))).unwrap().control_admitted);
                        assert!(!s.dispatch(ControlInput::cancel(id)).unwrap().control_admitted);
                        assert!(!s.dispatch(ControlInput::lost(id)).unwrap().control_admitted);
                        s.input(UiInput::Blur).unwrap();
                        assert!((s.state.brush.diameter - 64.0).abs() < 1e-3);
                        assert_eq!(s.queued_brush_actions().count(), 1);

                        answer_library_step(&mut s, kept);
                        assert!((s.tools.brush(gpen).unwrap().diameter - 64.0).abs() < 1e-3);
                        assert!((s.state.brush.diameter - 64.0).abs() < 1e-3);
                    }
                    "lost" => {
                        assert!(s.dispatch(ControlInput::lost(id)).unwrap().control_admitted);
                        assert!((s.state.brush.diameter - 42.0).abs() < 1e-3);
                        assert_eq!(s.queued_brush_actions().count(), 1);
                        assert!(!s.dispatch(ControlInput::cancel(id)).unwrap().control_admitted);
                        assert!(!s.dispatch(ControlInput::moved(id, size(ContactPhase::Move, Some(90.0)))).unwrap().control_admitted);

                        answer_library_step(&mut s, kept);
                        assert!((s.tools.brush(gpen).unwrap().diameter - 42.0).abs() < 1e-3);
                        assert!((s.state.brush.diameter - 42.0).abs() < 1e-3);
                    }
                    "cancel" => {
                        assert!(s.dispatch(ControlInput::cancel(id)).unwrap().control_admitted);
                        assert!((s.state.brush.diameter - 18.0).abs() < 1e-3);
                        assert_eq!(s.queued_brush_actions().count(), 0);
                        answer_library_step(&mut s, kept);
                        assert!((s.tools.brush(gpen).unwrap().diameter - 18.0).abs() < 1e-3);
                        assert!((s.state.brush.diameter - 18.0).abs() < 1e-3);
                    }
                    _ => unreachable!(),
                }
                assert!(!s.has_queued_brush_input());
                assert!(s.controls.active_settings.is_empty());
                let size_ref2 = s.test_controls().find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None))
                    .or_else(|| s.test_controls().find_action(ControlSurface::ToolPanel, &size(ContactPhase::Down, None))).unwrap();
                let id2 = cid(2);
                assert!(s.dispatch(ControlInput::down(size_ref2, id2, 0, size(ContactPhase::Down, Some(30.0)))).unwrap().control_admitted);
                assert!(s.dispatch(ControlInput::up(id2, size(ContactPhase::Up, Some(72.0)))).unwrap().control_admitted);
                assert!((s.tools.brush(gpen).unwrap().diameter - 72.0).abs() < 1e-3);
            }
        }

        for choice in [CommandId::Pencil, CommandId::Crop] {
            let mut s = open_brush_library(DefaultBrushPreset::GPen);
            s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
            manage_workspace(&mut s);
            let size_ref = s.test_controls().find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None))
                .or_else(|| s.test_controls().find_action(ControlSurface::ToolPanel, &size(ContactPhase::Down, None))).unwrap();
            rename_main(&mut s, "Desk");
            let id = cid(3);
            assert!(s.dispatch(ControlInput::down(size_ref, id, 0, size(ContactPhase::Down, Some(18.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(id, size(ContactPhase::Move, Some(42.0)))).unwrap().control_admitted);

            invoke(&mut s, choice);
            assert_eq!(s.state.brush.preset, gpen, "kept={kept} {choice:?}: stays on old brush while waiting");
            assert!(!s.cropping(), "kept={kept} {choice:?}: Crop waits behind sealed Size");
            assert_eq!(s.queued_brush_actions().count(), 2);

            answer_library_step(&mut s, kept);
            assert!((s.tools.brush(gpen).unwrap().diameter - 42.0).abs() < 1e-3, "kept={kept} {choice:?}: GPen finished at 42");
            if choice == CommandId::Pencil {
                assert_eq!(s.state.brush.preset, DefaultBrushPreset::Pencil as u32);
            } else {
                assert!(s.cropping());
            }
            assert!(!s.has_queued_brush_input());
        }

        let mut s = session(Platform::Gtk);
        let ab = DefaultBrushPreset::Airbrush as u32;
        s.select_brush(ab).unwrap();
        let ab_set = ResolvedLibrary::of(&s.tools).set_of(ab).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        manage_workspace(&mut s);
        let before = s.tools.brush(ab).unwrap().spacing;
        let moved = (before + 0.25).min(0.9);
        let sp = |phase, value| UiAction::ToolSettingContact { id: "spacing".into(), phase, value, gesture_id: 0 };
        let sp_ref = s.test_controls().find_action(ControlSurface::BrushSettings, &sp(ContactPhase::Down, None)).unwrap();
        rename_main(&mut s, "Desk");
        let id = cid(4);
        assert!(s.dispatch(ControlInput::down(sp_ref, id, 0, sp(ContactPhase::Down, Some(before)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(id, sp(ContactPhase::Move, Some(moved)))).unwrap().control_admitted);
        let sets_before: Vec<SetKey> = ResolvedLibrary::of(&s.tools).all_sets().to_vec();
        brush_library(&mut s, BrushLibraryAction::DuplicateSet { set: ab_set }).unwrap();
        assert_eq!(s.queued_brush_actions().count(), 2, "kept={kept}: Lost then DuplicateSet queued");
        answer_library_step(&mut s, kept);
        assert!((s.tools.brush(ab).unwrap().spacing - moved).abs() < 1e-4, "kept={kept}: spacing saved before DuplicateSet");
        assert!(s.has_pending_brush_op(), "kept={kept}: DuplicateSet submitted after Lost drained");
        answer_library_step(&mut s, true);
        let resolved = ResolvedLibrary::of(&s.tools);
        let copied_set = resolved.all_sets().iter().copied().find(|set| !sets_before.contains(set)).unwrap();
        let idx = resolved.brushes_of(ab_set).iter().position(|&b| b == ab).unwrap();
        assert!((s.tools.brush(resolved.brushes_of(copied_set)[idx]).unwrap().spacing - moved).abs() < 1e-4);
        assert!(!s.has_queued_brush_input());

        {
            let mut s = open_brush_library(DefaultBrushPreset::GPen);
            s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
            manage_workspace(&mut s);
            let size_ref = s.test_controls().find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None))
                .or_else(|| s.test_controls().find_action(ControlSurface::ToolPanel, &size(ContactPhase::Down, None))).unwrap();
            rename_main(&mut s, "Desk");
            let id = cid(5);
            let snap0 = crate::UiSnapshot::from_state(s.state(), UiChange::default(), 0);
            let ch_down = s.dispatch(ControlInput::down(size_ref, id, 0, size(ContactPhase::Down, Some(18.0)))).unwrap();
            assert!(ch_down.control_admitted);
            let ch_move = s.dispatch(ControlInput::moved(id, size(ContactPhase::Move, Some(42.0)))).unwrap();
            let snap_moved = snap0.publish_session(&mut s, ch_down.merged(ch_move), 1);
            assert_eq!(snap_moved.controls.active_contacts.as_ref(), &[id]);
            assert!((snap_moved.brush.brush.diameter - 42.0).abs() < 1e-3);

            let ch_up = s.dispatch(ControlInput::up(id, size(ContactPhase::Up, Some(42.0)))).unwrap();
            assert!(ch_up.control_admitted && ch_up.regions == 0, "kept={kept}: unchanged Up sets no regions");
            let snap_up = snap_moved.publish_session(&mut s, ch_up, 2);
            assert!(snap_up.controls.active_contacts.is_empty(), "kept={kept}: ID disappears on unchanged Up");
            assert!(Arc::ptr_eq(&snap_up.brush, &snap_moved.brush), "kept={kept}: unchanged Up reuses brush Arc");

            let ch_crop = s.dispatch(UiAction::Invoke { command: CommandId::Crop }).unwrap();
            assert_eq!(ch_crop.regions, 0, "kept={kept}: Crop after sealed Up sets no regions");
            let snap_crop = snap_up.publish_session(&mut s, ch_crop, 3);
            assert!(snap_crop.controls.active_contacts.is_empty());
            assert!(Arc::ptr_eq(&snap_crop.brush, &snap_moved.brush), "kept={kept}: Crop reuses brush Arc");

            let ch_pencil = s.dispatch(UiAction::Invoke { command: CommandId::Pencil }).unwrap();
            assert_eq!(ch_pencil.regions, 0, "kept={kept}: Pencil after sealed Up sets no regions");
            let snap_pencil = snap_crop.publish_session(&mut s, ch_pencil, 4);
            assert!(snap_pencil.controls.active_contacts.is_empty());
            assert!(Arc::ptr_eq(&snap_pencil.brush, &snap_moved.brush), "kept={kept}: Pencil reuses brush Arc");

            answer_library_step(&mut s, kept);
            assert!((s.tools.brush(gpen).unwrap().diameter - 42.0).abs() < 1e-3);
            assert_eq!(s.state.brush.preset, DefaultBrushPreset::Pencil as u32);
        }

        {
            let mut s = open_brush_library(DefaultBrushPreset::GPen);
            s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
            manage_workspace(&mut s);
            let size_ref = s.test_controls().find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None))
                .or_else(|| s.test_controls().find_action(ControlSurface::ToolPanel, &size(ContactPhase::Down, None))).unwrap();
            rename_main(&mut s, "Desk");
            let id = cid(6);
            let snap0 = crate::UiSnapshot::from_state(s.state(), UiChange::default(), 0);
            let ch_down = s.dispatch(ControlInput::down(size_ref, id, 0, size(ContactPhase::Down, Some(18.0)))).unwrap();
            let ch_move = s.dispatch(ControlInput::moved(id, size(ContactPhase::Move, Some(42.0)))).unwrap();
            let snap_moved = snap0.publish_session(&mut s, ch_down.merged(ch_move), 1);
            assert_eq!(snap_moved.controls.active_contacts.as_ref(), &[id]);

            let ch_crop = s.dispatch(UiAction::Invoke { command: CommandId::Crop }).unwrap();
            assert_ne!(ch_crop.regions, 0, "kept={kept}: first choice sealing drag publishes removal");
            let snap_crop = snap_moved.publish_session(&mut s, ch_crop, 2);
            assert!(snap_crop.controls.active_contacts.is_empty());
            let lost_count = s.queued_brush_actions().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Lost { id: lost } } if *lost == id)).count();
            assert_eq!(lost_count, 1, "kept={kept}: choice seals drag with one Lost");

            let ch_pencil = s.dispatch(UiAction::Invoke { command: CommandId::Pencil }).unwrap();
            assert_eq!(ch_pencil.regions, 0, "kept={kept}: later waiting choice skips duplicate brush region");
            let snap_pencil = snap_crop.publish_session(&mut s, ch_pencil, 3);
            assert!(snap_pencil.controls.active_contacts.is_empty());
            assert!(Arc::ptr_eq(&snap_pencil.brush, &snap_crop.brush), "kept={kept}: later choice reuses brush Arc");
            let lost_count2 = s.queued_brush_actions().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Lost { id: lost } } if *lost == id)).count();
            assert_eq!(lost_count2, 1, "kept={kept}: still exactly one Lost");

            answer_library_step(&mut s, kept);
            assert!((s.tools.brush(gpen).unwrap().diameter - 42.0).abs() < 1e-3);
            assert_eq!(s.state.brush.preset, DefaultBrushPreset::Pencil as u32);
        }

        {
            let mut s = open_brush_library(DefaultBrushPreset::GPen);
            s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
            manage_workspace(&mut s);
            let size_ref = s.test_controls().find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None))
                .or_else(|| s.test_controls().find_action(ControlSurface::ToolPanel, &size(ContactPhase::Down, None))).unwrap();
            rename_main(&mut s, "Desk");
            let id = cid(7);
            let snap0 = crate::UiSnapshot::from_state(s.state(), UiChange::default(), 0);
            let ch_down = s.dispatch(ControlInput::down(size_ref, id, 0, size(ContactPhase::Down, Some(18.0)))).unwrap();
            let ch_move = s.dispatch(ControlInput::moved(id, size(ContactPhase::Move, Some(42.0)))).unwrap();
            let snap_moved = snap0.publish_session(&mut s, ch_down.merged(ch_move), 1);

            let ch_up = s.dispatch(ControlInput::up(id, size(ContactPhase::Up, Some(64.0)))).unwrap();
            assert!(ch_up.control_admitted && ch_up.regions & crate::regions::BRUSH != 0, "kept={kept}: changed Up refreshes BRUSH");
            let snap_up = snap_moved.publish_session(&mut s, ch_up, 2);
            assert!(snap_up.controls.active_contacts.is_empty());
            assert!(!Arc::ptr_eq(&snap_up.brush, &snap_moved.brush));
            assert!((snap_up.brush.brush.diameter - 64.0).abs() < 1e-3);

            answer_library_step(&mut s, kept);
            assert!((s.tools.brush(gpen).unwrap().diameter - 64.0).abs() < 1e-3);
        }

        for size_first in [true, false] {
            let mut s = open_brush_library(DefaultBrushPreset::Paintbrush);
            let pb = DefaultBrushPreset::Paintbrush as u32;
            s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
            s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
            manage_workspace(&mut s);
            let controls = s.test_controls();
            let size_ref = controls.find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None))
                .or_else(|| controls.find_action(ControlSurface::ToolPanel, &size(ContactPhase::Down, None))).unwrap();
            let st_binding = controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).unwrap().clone();
            let st_id = st_binding.field.id;
            let st_ref = st_binding.edit;
            let st = |phase, value| UiAction::ToolSettingContact { id: st_id.into(), phase, value, gesture_id: 0 };
            rename_main(&mut s, "Desk");
            let (id_sz, id_st, id_dup) = (cid(20), cid(21), cid(22));
            let snap0 = crate::UiSnapshot::from_state(s.state(), UiChange::default(), 0);
            let c1 = s.dispatch(ControlInput::down(size_ref, id_sz, 0, size(ContactPhase::Down, Some(42.0)))).unwrap();
            let c2 = s.dispatch(ControlInput::down(st_ref, id_st, 0, st(ContactPhase::Down, Some(0.45)))).unwrap();
            assert!(c1.control_admitted && c2.control_admitted, "kept={kept} size_first={size_first}: Size and Strength run together during rename");
            let snap_both = snap0.publish_session(&mut s, c1.merged(c2), 1);
            assert!(snap_both.controls.active_contacts.contains(&id_sz) && snap_both.controls.active_contacts.contains(&id_st));
            if size_first {
                let cu = s.dispatch(ControlInput::up(id_sz, size(ContactPhase::Up, Some(64.0)))).unwrap();
                let snap_mid = snap_both.publish_session(&mut s, cu, 2);
                assert_eq!(snap_mid.controls.active_contacts.as_ref(), &[id_st], "sealed Size disappears while Strength stays live");
                assert!(!s.dispatch(ControlInput::down(size_ref, id_dup, 0, size(ContactPhase::Down, Some(30.0)))).unwrap().control_admitted, "sealed Size still occupies SIZE");
                assert!(s.dispatch(ControlInput::up(id_st, st(ContactPhase::Up, Some(0.35)))).unwrap().control_admitted);
            } else {
                let cu = s.dispatch(ControlInput::up(id_st, st(ContactPhase::Up, Some(0.35)))).unwrap();
                let snap_mid = snap_both.publish_session(&mut s, cu, 2);
                assert_eq!(snap_mid.controls.active_contacts.as_ref(), &[id_sz], "sealed Strength disappears while Size stays live");
                assert!(!s.dispatch(ControlInput::down(st_ref, id_dup, 0, st(ContactPhase::Down, Some(0.8)))).unwrap().control_admitted, "sealed Strength still occupies STRENGTH");
                assert!(s.dispatch(ControlInput::up(id_sz, size(ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
            }
            answer_library_step(&mut s, kept);
            let stored = s.tools.brush(pb).unwrap();
            assert!((stored.diameter - 64.0).abs() < 1e-3, "kept={kept} size_first={size_first}: Size saved 64");
            assert!((tool_settings::value(&stored, st_id).unwrap() - 0.35).abs() < 1e-3, "kept={kept} size_first={size_first}: Strength saved 0.35");
        }

        {
            let mut s = open_brush_library(DefaultBrushPreset::Paintbrush);
            let pb = DefaultBrushPreset::Paintbrush as u32;
            s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
            s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
            manage_workspace(&mut s);
            let controls = s.test_controls();
            let size_ref = controls.find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None))
                .or_else(|| controls.find_action(ControlSurface::ToolPanel, &size(ContactPhase::Down, None))).unwrap();
            let st_binding = controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).unwrap().clone();
            let st_id = st_binding.field.id;
            let st = |phase, value| UiAction::ToolSettingContact { id: st_id.into(), phase, value, gesture_id: 0 };
            rename_main(&mut s, "Desk");
            let (id_sz, id_st) = (cid(30), cid(31));
            assert!(s.dispatch(ControlInput::down(size_ref, id_sz, 0, size(ContactPhase::Down, Some(58.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::down(st_binding.edit, id_st, 0, st(ContactPhase::Down, Some(0.35)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::cancel(id_st)).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::up(id_sz, size(ContactPhase::Up, Some(58.0)))).unwrap().control_admitted);
            answer_library_step(&mut s, kept);
            let stored = s.tools.brush(pb).unwrap();
            assert!((stored.diameter - 58.0).abs() < 1e-3, "kept={kept}: sealed Size kept 58 after sibling Cancel");
            assert!((tool_settings::value(&stored, st_id).unwrap() - 1.0).abs() < 1e-3, "kept={kept}: cancelled Strength stayed 1.0");
        }
    }
}

#[test]
fn duplicate_set_before_drag_copies_before_value_and_reverse_order_copies_dragged_value() {
    use crate::{BrushLibraryAction, BrushMenuAction, BrushSettingsAction};
    let cid = |serial| ContactId::new(91, std::num::NonZeroU64::new(serial).unwrap());
    let size = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let gpen = DefaultBrushPreset::GPen as u32;
    let pen_set = SetKey::Builtin(ToolGroup::Pen);

    for (drag_first, kept) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut s = session(Platform::Gtk);
        s.select_brush(gpen).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
        manage_workspace(&mut s);
        let sets_before: Vec<SetKey> = ResolvedLibrary::of(&s.tools).all_sets().to_vec();
        let size_ref = s.test_controls().find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None)).unwrap();

        rename_main(&mut s, "Desk");
        let id = cid(1);
        if drag_first {
            assert!(s.dispatch(ControlInput::down(size_ref, id, 0, size(ContactPhase::Down, Some(18.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(id, size(ContactPhase::Move, Some(42.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::up(id, size(ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
            brush_library(&mut s, BrushLibraryAction::DuplicateSet { set: pen_set }).unwrap();
        } else {
            brush_library(&mut s, BrushLibraryAction::DuplicateSet { set: pen_set }).unwrap();
            assert!(s.dispatch(ControlInput::down(size_ref, id, 0, size(ContactPhase::Down, Some(18.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(id, size(ContactPhase::Move, Some(42.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::up(id, size(ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
        }
        s.dispatch(UiAction::Invoke { command: CommandId::Pencil }).unwrap();

        answer_library_step(&mut s, kept);
        assert!(s.has_pending_brush_op(), "drag_first={drag_first} kept={kept}: DuplicateSet submitted");
        assert_eq!(s.state.brush.preset, gpen, "drag_first={drag_first} kept={kept}: Pencil waits behind copy");

        answer_library_step(&mut s, true);
        let resolved = ResolvedLibrary::of(&s.tools);
        let copied_set = resolved.all_sets().iter().copied().find(|set| !sets_before.contains(set)).unwrap();
        let idx = resolved.brushes_of(pen_set).iter().position(|&b| b == gpen).unwrap();
        let copy_id = resolved.brushes_of(copied_set)[idx];
        let expected_copy = if drag_first { 64.0 } else { 18.0 };
        assert!((s.tools.brush(copy_id).unwrap().diameter - expected_copy).abs() < 1e-3, "drag_first={drag_first} kept={kept}: copy gets {expected_copy}");
        assert!((s.tools.brush(gpen).unwrap().diameter - 64.0).abs() < 1e-3, "drag_first={drag_first} kept={kept}: source gets 64");
        assert_eq!(s.state.brush.preset, DefaultBrushPreset::Pencil as u32, "drag_first={drag_first} kept={kept}: Pencil runs after copy reply");
        assert!(!s.has_queued_brush_input());
    }

    let mut ms = session(Platform::Gtk);
    ms.select_brush(gpen).unwrap();
    ms.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
    manage_workspace(&mut ms);
    let before_brushes: Vec<u32> = ms.tools.brushes.keys().copied().collect();
    let size_ref = ms.test_controls().find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None)).unwrap();
    rename_main(&mut ms, "Desk");
    ms.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Menu { id: gpen, action: BrushMenuAction::Duplicate } }).unwrap();
    let id = cid(2);
    assert!(ms.dispatch(ControlInput::down(size_ref, id, 0, size(ContactPhase::Down, Some(18.0)))).unwrap().control_admitted);
    assert!(ms.dispatch(ControlInput::moved(id, size(ContactPhase::Move, Some(42.0)))).unwrap().control_admitted);
    assert!(ms.dispatch(ControlInput::up(id, size(ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
    answer_library_step(&mut ms, true);
    answer_library_step(&mut ms, true);
    let copy_id = ms.tools.brushes.keys().copied().find(|id| !before_brushes.contains(id)).unwrap();
    assert!((ms.tools.brush(copy_id).unwrap().diameter - 18.0).abs() < 1e-3, "queued menu Duplicate keeps original 18");
    assert!((ms.tools.brush(gpen).unwrap().diameter - 64.0).abs() < 1e-3, "source still receives later 64");
}

#[test]
fn brush_curve_and_double_tap_wait_once_during_pending_rename() {
    use crate::{BrushCurveKey, BrushSettingsAction, CurveEditorAction, CurveEditorTarget};
    let cid = |stream, serial| ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());
    let gpen = DefaultBrushPreset::GPen as u32;

    for kept in [false, true] {
        let mut s = session(Platform::Gtk);
        s.select_brush(gpen).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        let key = BrushCurveKey::parse("size@pressure").unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::EditPenCurve { setting: "size@pressure".into() } }).unwrap();
        manage_workspace(&mut s);

        let before_pts = s.tools.curve_points(gpen, key).unwrap();
        let epoch = s.brush_settings.as_ref().unwrap().curve_epoch;
        let target = CurveEditorTarget::BrushInput { key };
        let curve_act = |phase, point| UiAction::CurveEditor {
            target: target.clone(),
            action: CurveEditorAction::Contact { epoch, phase, point, extent: [100.0, 100.0], pick_radius: None, contact: None },
        };
        let curve_ref = s.test_controls().find_action(ControlSurface::BrushSettings, &curve_act(ContactPhase::Down, [0.0, 100.0])).unwrap();

        rename_main(&mut s, "Desk");
        let id = cid(1, 1);
        assert!(s.dispatch(ControlInput::down(curve_ref, id, 0, curve_act(ContactPhase::Down, [50.0, 50.0]))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(id, curve_act(ContactPhase::Move, [50.0, 35.0]))).unwrap().control_admitted);
        let up = s.dispatch(ControlInput::up(id, curve_act(ContactPhase::Up, [50.0, 20.0]))).unwrap();
        assert!(up.control_admitted, "kept={kept}: curve Up admitted");
        assert_eq!(s.queued_brush_actions().count(), 1);
        assert_eq!(s.tools.curve_points(gpen, key).unwrap(), before_pts, "kept={kept}: storage unchanged while waiting");
        assert!(!s.dispatch(ControlInput::cancel(id)).unwrap().control_admitted, "kept={kept}: late Cancel ignored");

        answer_library_step(&mut s, kept);
        let after_pts = s.tools.curve_points(gpen, key).unwrap();
        assert_ne!(after_pts, before_pts, "kept={kept}: curve committed once");
        assert!(!s.has_queued_brush_input());
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
        if s.has_pending_brush_op() { answer_library_step(&mut s, true); }
        assert_eq!(s.tools.curve_points(gpen, key).unwrap(), before_pts, "kept={kept}: one Undo restores curve");

        let size = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
        let default_size = s.tools.brush(gpen).unwrap().diameter;
        s.dispatch(UiAction::SetBrushSize { value: 60.0 }).unwrap();
        let controls = s.test_controls();
        let size_ref = controls.find_action(ControlSurface::Toolbar, &size(ContactPhase::Down, None)).unwrap();
        let reset_ref = controls.find_action(ControlSurface::Toolbar, &UiAction::ResetToolSetting { id: "size".into() }).unwrap();
        let (tap1, tap2) = (cid(2, 1), cid(2, 2));
        assert!(s.dispatch(ControlInput::down(size_ref, tap1, 0, size(ContactPhase::Down, Some(60.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(tap1, size(ContactPhase::Up, Some(60.0)))).unwrap().control_admitted);
        rename_main(&mut s, "Bench");
        assert!(s.dispatch(ControlInput::down(size_ref, tap2, 0, size(ContactPhase::Down, Some(60.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(tap2, size(ContactPhase::Move, Some(80.0)))).unwrap().control_admitted);
        let fb = ControlInput::Up { id: tap2, action: Box::new(size(ContactPhase::Up, Some(80.0))) };
        assert!(s.dispatch(ControlInput::double_tap(reset_ref, UiAction::ResetToolSetting { id: "size".into() }, Some(fb))).unwrap().control_admitted);
        assert_eq!(s.queued_brush_actions().count(), 1);
        assert!((s.tools.brush(gpen).unwrap().diameter - 60.0).abs() < 1e-3, "kept={kept}: double-tap reset waits");
        assert!(!s.dispatch(ControlInput::cancel(tap2)).unwrap().control_admitted);
        answer_library_step(&mut s, kept);
        assert!((s.tools.brush(gpen).unwrap().diameter - default_size).abs() < 1e-3, "kept={kept}: double-tap reset completes whole on reply");
        assert!(!s.has_queued_brush_input());
    }
}

#[test]
fn held_brush_edits_refuse_colliding_history_resets_and_library_ops_while_sparing_unrelated() {
    use crate::{BrushCurveKey, BrushLibraryAction, BrushMenuAction, BrushSettingsAction, ColorAction, CurveEditorAction, CurveEditorTarget, LibraryKey};
    let cid = |stream, serial| ContactId::new(stream, std::num::NonZeroU64::new(serial).unwrap());
    let sp = |phase, value| UiAction::ToolSettingContact { id: "spacing".into(), phase, value, gesture_id: 0 };
    let ab = DefaultBrushPreset::Airbrush as u32;

    let mut s = session(Platform::Gtk);
    s.select_brush(ab).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    manage_workspace(&mut s);
    rename_main(&mut s, "Desk");
    answer_library_step(&mut s, true);
    let before_sp = s.tools.brush(ab).unwrap().spacing;
    let moved_sp = (before_sp + 0.2).min(0.9);
    let sp_ref = s.test_controls().find_action(ControlSurface::BrushSettings, &sp(ContactPhase::Down, None)).unwrap();

    let id1 = cid(1, 1);
    assert!(s.dispatch(ControlInput::down(sp_ref, id1, 0, sp(ContactPhase::Down, Some(before_sp)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(id1, sp(ContactPhase::Move, Some(moved_sp)))).unwrap().control_admitted);
    assert!(!s.command_flags(CommandId::Undo).0);
    assert!(!s.state.brush_settings.as_ref().unwrap().can_undo);
    let reqs_before = s.state.requests.len();
    invoke(&mut s, CommandId::Undo);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    let cmd_z = UiInput::Key { key: "z".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers { command: true, ..Default::default() }, editing: false, divider: None };
    s.input(cmd_z.clone()).unwrap();
    s.brush_settings.as_mut().unwrap().undo_focus = false;
    s.input(cmd_z).unwrap();
    assert_eq!(library_names(&s.tools)[0], "Desk");
    assert_eq!(s.state.requests.len(), reqs_before);

    assert!(s.dispatch(ControlInput::cancel(id1)).unwrap().control_admitted);
    assert!(s.command_flags(CommandId::Undo).0);
    assert!(s.state.brush_settings.as_ref().unwrap().can_undo);
    invoke(&mut s, CommandId::Undo);
    answer_library_step(&mut s, true);
    assert_eq!(library_names(&s.tools)[0], "Capy Library");

    let id2 = cid(1, 2);
    assert!(s.dispatch(ControlInput::down(sp_ref, id2, 0, sp(ContactPhase::Down, Some(before_sp)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(id2, sp(ContactPhase::Move, Some(moved_sp)))).unwrap().control_admitted);
    assert!(!s.command_flags(CommandId::Redo).0);
    assert!(!s.state.brush_settings.as_ref().unwrap().can_redo);
    invoke(&mut s, CommandId::Redo);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Redo }).unwrap();
    assert_eq!(library_names(&s.tools)[0], "Capy Library");
    assert!(s.dispatch(ControlInput::cancel(id2)).unwrap().control_admitted);
    invoke(&mut s, CommandId::Redo);
    answer_library_step(&mut s, true);
    assert_eq!(library_names(&s.tools)[0], "Desk");

    let mut notice_s = open_brush_library(DefaultBrushPreset::Airbrush);
    let set = own_sets(&mut notice_s, &[("Rocks", DefaultBrushPreset::Airbrush)])[0];
    let del = delete_set_action(&notice_s, set);
    brush_library(&mut notice_s, del).unwrap();
    let notice_id = notice_s.state.notice.as_ref().expect("delete notice").id;
    notice_s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let n_ref = notice_s.test_controls().find_action(ControlSurface::BrushSettings, &sp(ContactPhase::Down, None)).unwrap();
    let nid = cid(2, 1);
    assert!(notice_s.dispatch(ControlInput::down(n_ref, nid, 0, sp(ContactPhase::Down, Some(before_sp)))).unwrap().control_admitted);
    assert!(notice_s.dispatch(ControlInput::moved(nid, sp(ContactPhase::Move, Some(moved_sp)))).unwrap().control_admitted);
    notice_s.dispatch(UiAction::Notice { id: notice_id, accept: true, action: None }).unwrap();
    assert!(notice_s.state.notice.is_some(), "refused notice undo keeps notice alive");
    assert!(!notice_s.tools.sets.contains_key(&1));
    assert!(notice_s.dispatch(ControlInput::cancel(nid)).unwrap().control_admitted);
    notice_s.dispatch(UiAction::Notice { id: notice_id, accept: true, action: None }).unwrap();
    assert!(notice_s.tools.sets.contains_key(&1), "notice undo works once drag ends");

    let gpen = DefaultBrushPreset::GPen as u32;
    let mut curve_s = session(Platform::Gtk);
    curve_s.select_brush(gpen).unwrap();
    curve_s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let key = BrushCurveKey::parse("size@pressure").unwrap();
    curve_s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::EditPenCurve { setting: "size@pressure".into() } }).unwrap();
    rename_main(&mut curve_s, "Desk");
    let epoch = curve_s.brush_settings.as_ref().unwrap().curve_epoch;
    let c_act = |phase, point| UiAction::CurveEditor {
        target: CurveEditorTarget::BrushInput { key },
        action: CurveEditorAction::Contact { epoch, phase, point, extent: [100.0, 100.0], pick_radius: None, contact: None },
    };
    let c_ref = curve_s.test_controls().find_action(ControlSurface::BrushSettings, &c_act(ContactPhase::Down, [0.0, 100.0])).unwrap();
    let c_id = cid(3, 1);
    assert!(curve_s.dispatch(ControlInput::down(c_ref, c_id, 0, c_act(ContactPhase::Down, [50.0, 50.0]))).unwrap().control_admitted);
    assert!(curve_s.dispatch(ControlInput::moved(c_id, c_act(ContactPhase::Move, [50.0, 30.0]))).unwrap().control_admitted);
    assert!(!curve_s.command_flags(CommandId::Undo).0);
    invoke(&mut curve_s, CommandId::Undo);
    assert_eq!(library_names(&curve_s.tools)[0], "Desk");
    assert!(curve_s.dispatch(ControlInput::cancel(c_id)).unwrap().control_admitted);
    invoke(&mut curve_s, CommandId::Undo);
    assert_eq!(library_names(&curve_s.tools)[0], "Capy Library");

    let mut lib_s = open_brush_library(DefaultBrushPreset::Airbrush);
    brush_settings(&mut lib_s, BrushSettingsAction::Duplicate).unwrap();
    let b1 = lib_s.state.brush.preset;
    brush_settings(&mut lib_s, BrushSettingsAction::Duplicate).unwrap();
    let b2 = lib_s.state.brush.preset;
    lib_s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.77 }).unwrap();
    lib_s.select_brush(b1).unwrap();
    lib_s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    manage_workspace(&mut lib_s);
    let b1_sp = lib_s.tools.brush(b1).unwrap().spacing;
    let b1_ref = lib_s.test_controls().find_action(ControlSurface::BrushSettings, &sp(ContactPhase::Down, None)).unwrap();
    rename_main(&mut lib_s, "Desk");
    let qid = cid(4, 1);
    assert!(lib_s.dispatch(ControlInput::down(b1_ref, qid, 0, sp(ContactPhase::Down, Some(b1_sp)))).unwrap().control_admitted);
    assert!(lib_s.dispatch(ControlInput::moved(qid, sp(ContactPhase::Move, Some((b1_sp + 0.2).min(0.9))))).unwrap().control_admitted);
    assert!(lib_s.dispatch(ControlInput::up(qid, sp(ContactPhase::Up, Some((b1_sp + 0.25).min(0.9))))).unwrap().control_admitted);
    assert_eq!(lib_s.queued_brush_actions().count(), 1);
    brush_library(&mut lib_s, BrushLibraryAction::Each {
        ops: vec![BrushLibraryOp::DeleteBrush { id: b2 }, BrushLibraryOp::DeleteBrush { id: b1 }],
    }).unwrap();
    assert_eq!(lib_s.queued_brush_actions().count(), 1, "grouped delete with held member last is refused");
    brush_settings(&mut lib_s, BrushSettingsAction::Menu { id: b1, action: BrushMenuAction::Reset }).unwrap();
    assert_eq!(lib_s.queued_brush_actions().count(), 1, "reset on held preset refused");
    lib_s.reset_brushes().unwrap();
    assert_eq!(lib_s.queued_brush_actions().count(), 1, "reset_brushes refused while preset held");
    answer_library_step(&mut lib_s, true);
    assert!(lib_s.tools.exists(b1) && lib_s.tools.exists(b2));
    assert!((lib_s.tools.brush(b1).unwrap().spacing - (b1_sp + 0.25).min(0.9)).abs() < 1e-4);

    let hold2 = cid(4, 2);
    let b1_ref2 = lib_s.test_controls().find_action(ControlSurface::BrushSettings, &sp(ContactPhase::Down, None)).unwrap();
    assert!(lib_s.dispatch(ControlInput::down(b1_ref2, hold2, 0, sp(ContactPhase::Down, Some(b1_sp)))).unwrap().control_admitted);
    assert!(lib_s.dispatch(ControlInput::moved(hold2, sp(ContactPhase::Move, Some((b1_sp + 0.1).min(0.9))))).unwrap().control_admitted);
    let b2_before = lib_s.tools.brush(b2).unwrap().spacing;
    assert!((b2_before - 0.77).abs() < 1e-3);
    brush_settings(&mut lib_s, BrushSettingsAction::Menu { id: b2, action: BrushMenuAction::Reset }).unwrap();
    assert!((lib_s.tools.brush(b2).unwrap().spacing - b2_before).abs() > 0.1, "unrelated neighbor preset still resets");
    brush_library(&mut lib_s, BrushLibraryAction::Each {
        ops: vec![BrushLibraryOp::DeleteBrush { id: b2 }, BrushLibraryOp::DeleteBrush { id: b1 }],
    }).unwrap();
    assert!(lib_s.tools.exists(b2) && lib_s.tools.exists(b1), "grouped delete with held member last keeps both");
    assert!(lib_s.dispatch(ControlInput::cancel(hold2)).unwrap().control_admitted);
    brush_library(&mut lib_s, BrushLibraryAction::Each {
        ops: vec![BrushLibraryOp::DeleteBrush { id: b2 }, BrushLibraryOp::DeleteBrush { id: b1 }],
    }).unwrap();
    answer_library_step(&mut lib_s, true);
    assert!(!lib_s.tools.exists(b1) && !lib_s.tools.exists(b2), "grouped delete succeeds once drag ends");

    let mut col_s = session(Platform::Gtk);
    col_s.dispatch(UiAction::Color { action: ColorAction::Definition { color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.8, 0.2, 0.1, 1.0]).unwrap() } }).unwrap();
    col_s.dispatch(UiAction::Color { action: ColorAction::Definition { color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.7, 0.3, 1.0]).unwrap() } }).unwrap();
    let green = col_s.state.colors.definition();
    assert!(col_s.color_menu_context().history[0]);
    col_s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
    assert_eq!(col_s.color_menu_context().history, [false, false]);
    col_s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap();
    assert_eq!(col_s.state.colors.definition(), green, "color Undo refused while color contact held");
    col_s.dispatch(UiAction::ColorContact { phase: ContactPhase::Up }).unwrap();
    assert!(col_s.color_menu_context().history[0]);
    col_s.dispatch(UiAction::Color { action: ColorAction::Undo }).unwrap();
    assert_ne!(col_s.state.colors.definition(), green, "color Undo works after release");
    let _ = LibraryKey::Main;
}

#[test]
fn a_brush_drops_beside_brushes_and_onto_the_set_looked_at() {
    use crate::{BrushLibraryAction, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let pen = SetKey::Builtin(ToolGroup::Pen);
    let view = library_view(&s);
    let ids: Vec<u32> = view.brushes.iter().map(|row| row.id).collect();
    let reorder = |to_index| Some(Some(BrushLibraryAction::ReorderBrush { id: ids[0], set: pen, to_index }));
    assert_eq!(view.drop_brushes([ids[0]].into(), Some(pen), Some((2, true)), false), reorder(2));
    assert_eq!(view.drop_brushes([ids[0]].into(), Some(pen), Some((1, false)), false), Some(None));
    assert_eq!(view.drop_brushes([ids[0]].into(), Some(pen), None, false), None);
    assert_eq!(view.drop_brushes([ids[0]].into(), Some(pen), Some((1, true)), true), None);
    let copied = view.drop_brushes([ids[0]].into(), Some(SetKey::Builtin(ToolGroup::Ink)), Some((1, false)), true);
    assert_eq!(copied, Some(Some(BrushLibraryAction::CopyBrushes { ids: [ids[0]].into(), destination: pen, index: Some(1) })));
    s.state.notice = None;
    brush_library(&mut s, BrushLibraryAction::ReorderBrush { id: ids[0], set: pen, to_index: 2 }).unwrap();
    assert_eq!(notice(&s), None);
}

fn chips(s: &UiSession<Recorder>) -> (Option<String>, Vec<String>) {
    let view = &s.state.tool_set;
    (view.library().map(str::to_owned), view.groups.iter().map(|group| format!("{}{}", if group.selected { "•" } else { "" }, group.label)).collect())
}

fn set_list(s: &UiSession<Recorder>) -> Option<Vec<String>> {
    s.state.set_list.as_ref().map(|list| list.rows.iter()
        .map(|row| format!("{}{}", match (row.icon, row.mark) { (None, _) => "# ", (_, crate::RowMark::Accent) => "•", _ => "" }, row.label)).collect())
}

fn open_tool_set_list(s: &mut UiSession<Recorder>) {
    brush_library(s, crate::BrushLibraryAction::OpenSetList { purpose: crate::SetListPurpose::ToolSet }).unwrap();
}

fn choose_listed(s: &mut UiSession<Recorder>, label: &str) {
    let action = s.state.set_list.as_ref().unwrap().rows.iter().find(|row| &*row.label == label).unwrap().action.clone().unwrap();
    s.dispatch(action).unwrap();
}

#[test]
fn the_tool_set_shows_the_library_of_the_set_in_use_and_its_list_switches_to_another() {
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary};
    let mut s = open_brush_library(DefaultBrushPreset::Scrub);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::Bright), ("Waves", DefaultBrushPreset::Scrub), ("Empty", DefaultBrushPreset::Scrub)]);
    let emptied = s.tools.members[&own[2]][0];
    brush_settings(&mut s, BrushSettingsAction::Menu { id: emptied, action: crate::BrushMenuAction::Delete }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Scrub as u32 }).unwrap();
    let (library, sets) = chips(&s);
    assert_eq!(library, None);
    assert!(sets.contains(&"Rocks".to_owned()) && sets.iter().filter(|set| set.starts_with('•')).count() == 1, "{sets:?}");
    open_tool_set_list(&mut s);
    assert_eq!(set_list(&s).unwrap(), sets, "with one library the list has no headings");

    new_library(&mut s, "Coast", &own);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    let own_library = |s: &UiSession<Recorder>| ResolvedLibrary::of(&s.tools).library_of(ResolvedLibrary::of(&s.tools).set_of(s.state.brush.preset).unwrap());
    let (library, main) = chips(&s);
    assert_eq!(library.as_deref(), Some("Capy Library"));
    assert!(!main.contains(&"Rocks".to_owned()), "{main:?}");
    open_tool_set_list(&mut s);
    let coast = ["# Coast", "Rocks", "Waves", "Empty", "# Capy Library"].map(str::to_owned);
    assert_eq!(set_list(&s).unwrap(), [&coast[..], &main[..]].concat());

    choose_listed(&mut s, "Coast");
    assert!(s.state.set_list.is_none() && s.brush_settings.is_none(), "a heading never opens the drawer");
    assert_eq!(chips(&s), (Some("Coast".into()), vec!["•Rocks".into(), "Waves".into(), "Empty".into()]), "nothing of it was used yet, so its first set");
    s.dispatch(UiAction::SelectLibrarySet { set: own[1] }).unwrap();
    open_tool_set_list(&mut s);
    choose_listed(&mut s, "Capy Library");
    assert_eq!(chips(&s), (Some("Capy Library".into()), main));
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Scrub as u32);
    open_tool_set_list(&mut s);
    for (query, listed, start) in [("wav", vec!["# Coast", "Waves"], "Waves"), ("coas", vec!["# Coast", "Rocks", "Waves", "Empty"], "Coast")] {
        brush_library(&mut s, BrushLibraryAction::SearchSetList { query: query.into() }).unwrap();
        assert_eq!(set_list(&s).unwrap(), listed);
        let list = s.state.set_list.as_ref().unwrap();
        assert_eq!(list.rows.iter().find(|row| Some(row.key) == list.start()).map(|row| &*row.label), Some(start), "Enter takes what was typed");
    }
    choose_listed(&mut s, "Coast");
    assert_eq!(chips(&s).1, ["Rocks", "•Waves", "Empty"], "the set of its most recent brush");

    open_tool_set_list(&mut s);
    choose_listed(&mut s, "Waves");
    assert!(s.state.set_list.is_none(), "the set in use closes the list as well");
    assert!(!own_library(&s).is_main());
    s.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
    open_tool_set_list(&mut s);
    assert!(set_list(&s).unwrap().iter().all(|row| row != "# Coast" && row != "Rocks"), "only sets with something for the tool");
    let eraser = ResolvedLibrary::of(&s.tools).brushes_of(crate::SetKey::Builtin(ToolGroup::Eraser))[0];
    brush_library(&mut s, BrushLibraryAction::CopyBrushes { ids: [eraser].into(), destination: own[2], index: None }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Eraser }).unwrap();
    assert_eq!(chips(&s).0.as_deref(), Some("Capy Library"));
    open_tool_set_list(&mut s);
    assert_eq!(set_list(&s).unwrap()[..2], ["# Coast", "Empty"]);
    choose_listed(&mut s, "Coast");
    assert_eq!((s.state.brush.tool, chips(&s)), (Tool::Eraser, (Some("Coast".into()), vec!["•Empty".into()])));
}

#[test]
fn the_rows_of_the_tool_set_are_kept_with_their_panel() {
    use crate::{CustomizationAction, SetRows, TOOL_SET_ROWS};
    let mut s = open_brush_library(DefaultBrushPreset::Scrub);
    let rows = |s: &UiSession<Recorder>, panel| s.state.tool_panel_presentation(panel, None).rows;
    let set = |s: &mut UiSession<Recorder>, rows| s.dispatch(UiAction::Customize { action: CustomizationAction::SetToolSetRows { panel: Panel::Brushes, rows } }).unwrap();
    let moved = |count| Some(SetRows { count, whole_brushes: 1 });
    assert_eq!(rows(&s, Panel::Brushes), Some(SetRows { count: TOOL_SET_ROWS, whole_brushes: 2 }));
    assert!(!serde_json::to_string(&s.state.workspace.layout).unwrap().contains("tool_set_rows"), "the default is not saved");
    set(&mut s, 3);
    assert_eq!((rows(&s, Panel::Brushes), rows(&s, Panel::Tools)), (moved(3), None), "Tools lists tools, not sets");
    let saved = serde_json::to_value(&s.state.workspace.layout).unwrap();
    let reopened: crate::DockLayout = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(reopened.tool_set_rows(Panel::Brushes), Some(3));
    let panel = |saved: &serde_json::Value| saved["panels"].as_array().unwrap().iter().position(|panel| panel["tool_set_rows"] == 3).unwrap();
    let mut broken = saved.clone();
    let index = panel(&saved);
    broken["panels"][index]["tool_set_rows"] = "many".into();
    let read: crate::DockLayout = serde_json::from_value(broken).unwrap();
    assert_eq!((read.panels.len(), read.tool_set_rows(Panel::Brushes)), (reopened.panels.len(), None));
    set(&mut s, 0);
    assert_eq!(rows(&s, Panel::Brushes), moved(1));
    set(&mut s, 2);
    assert_eq!(rows(&s, Panel::Brushes), moved(2), "rows the painter chose stay");
    assert_eq!(s.state.workspace.layout.tool_set_rows(Panel::Brushes), Some(2));
}

#[test]
fn figure_has_no_set_strip_and_does_not_save_tool_set_rows() {
    use crate::CustomizationAction;
    let mut s = open_brush_library(DefaultBrushPreset::Scrub);
    s.dispatch(UiAction::Invoke { command: CommandId::Figure }).unwrap();
    assert!(s.state.tool_set.strip.is_none());
    assert!(s.state.tool_panel_presentation(Panel::Brushes, None).rows.is_none());
    s.dispatch(UiAction::Customize { action: CustomizationAction::SetToolSetRows { panel: Panel::Brushes, rows: 3 } }).unwrap();
    assert_eq!(s.state.workspace.layout.tool_set_rows(Panel::Brushes), None);
}

#[test]
fn move_to_new_library_with_gone_sets_creates_nothing_and_adds_no_history_step() {
    use crate::{BrushLibraryAction, BrushLibraryOp};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen)]);
    let brushes = s.tools.members[&own[0]].clone();
    elsewhere(&mut s, BrushLibraryOp::DeleteSet { set: own[0], brushes });
    let before = without_counters_and_view(&s.tools);
    let step_before = s.brush_history.latest_step_id();

    brush_library(&mut s, BrushLibraryAction::NewLibrary { sets: vec![own[0]] }).unwrap();
    assert_eq!(library_names(&s.tools), ["Capy Library"]);
    assert_eq!(s.brush_history.latest_step_id(), step_before);
    assert_eq!(library_view(&s).renaming, None);
    assert_same_saved(&without_counters_and_view(&s.tools), &before, "no empty library created");

    brush_library(&mut s, BrushLibraryAction::NewLibrary { sets: Vec::new() }).unwrap();
    assert_eq!(library_names(&s.tools), ["New Library", "Capy Library"]);
}

#[test]
fn exporting_a_library_keeps_an_empty_sets_own_tool_separate_from_show_under() {
    use crate::brush_pack::{BrushExportTarget, ImportPackFilePlan};
    use crate::{BrushLibraryAction, SetKey};
    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let filled = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen)])[0];
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let empty_pen = library_view(&s).renaming_set().unwrap();
    brush_library(&mut s, BrushLibraryAction::RenameSet { set: empty_pen, name: "Empty Ink".into() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::ShowSetUnder { set: empty_pen, tool: Some(Tool::Airbrush) }).unwrap();
    let coast = new_library(&mut s, "Coast", &[filled, empty_pen]);
    let target = BrushExportTarget::Library { library: coast };
    brush_library(&mut s, BrushLibraryAction::RequestExport { target: target.clone() }).unwrap();
    let pack = read_again(&s.tools.capture_brush_pack(&target, &loc).unwrap());
    let exported = pack.sets.iter().find(|set| set.name == "Empty Ink").expect("empty set in exported library");
    assert_eq!((exported.tool, exported.show_under), (Tool::Pen, Some(Tool::Airbrush)));

    let mut fresh = open_brush_library(DefaultBrushPreset::GPen);
    brush_library(&mut fresh, BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan { source_name: "coast.capybrushes".into(), pack, notes: Vec::new() }],
        skipped: Vec::new(),
    }).unwrap();
    let imported = fresh.tools.sets.values().find(|set| set.name == "Empty Ink").expect("imported empty set");
    let key = SetKey::Own(imported.id);
    assert_eq!(ResolvedLibrary::of(&fresh.tools).primary_tool_of_set(key), Some(Tool::Airbrush));
    brush_library(&mut fresh, BrushLibraryAction::ShowSetUnder { set: key, tool: None }).unwrap();
    assert_eq!(ResolvedLibrary::of(&fresh.tools).primary_tool_of_set(key), Some(Tool::Pen));
}

#[test]
fn search_finds_brushes_of_every_library_by_brush_set_and_library_name() {
    use crate::{BrushLibraryAction, BrushSettingsAction, LibraryKey};
    let mut s = open_brush_library(DefaultBrushPreset::Scrub);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::Bright), ("Waves", DefaultBrushPreset::GPen)]);
    let [rock, wave] = [own[0], own[1]].map(|set| s.tools.members[&set][0]);
    for (id, name) in [(rock, "Basalt"), (wave, "Breaker")] {
        brush_settings(&mut s, BrushSettingsAction::Rename { id, name: name.into() }).unwrap();
    }
    let find = |s: &mut UiSession<Recorder>, query: &str| {
        brush_library(s, BrushLibraryAction::SetSearch { query: query.into() }).unwrap();
        library_view(s).brushes.iter().map(|brush| (brush.id, brush.place.clone().unwrap().full.to_string())).collect::<Vec<_>>()
    };
    assert_eq!(find(&mut s, "basalt"), [(rock, "Rocks".into())]);
    assert!(find(&mut s, "capy").is_empty(), "with one library nobody sees its name");

    let coast = new_library(&mut s, "Coast", &own);
    assert_eq!(find(&mut s, "coast"), [(rock, "Rocks · Coast".into()), (wave, "Waves · Coast".into())]);
    assert_eq!(find(&mut s, "break coast"), [(wave, "Waves · Coast".into())], "every word counts, in any order");
    assert_eq!(find(&mut s, "ＷＡＶＥＳ"), [(wave, "Waves · Coast".into())]);
    assert!(find(&mut s, "coast basalt waves").is_empty());

    brush_settings(&mut s, BrushSettingsAction::Rename { id: rock, name: "Round Basalt".into() }).unwrap();
    let order = |s: &mut UiSession<Recorder>, shown| {
        brush_library(s, BrushLibraryAction::ShowLibrary { library: shown }).unwrap();
        find(s, "round").iter().map(|(id, _)| *id == rock).collect::<Vec<_>>()
    };
    let [all, main, own] = [None, Some(LibraryKey::Main), Some(coast)].map(|shown| order(&mut s, shown));
    assert_eq!((all.last(), main.last(), own.first()), (Some(&true), Some(&true), Some(&true)), "what the drawer shows comes first");
    assert!(own.len() > 1 && own.len() == all.len() && own.len() == main.len());

    let found = library_view(&s).brushes.iter().map(|brush| brush.id).collect::<Vec<_>>();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
    brush_library(&mut s, BrushLibraryAction::ShowLibrary { library: Some(LibraryKey::Main) }).unwrap();
    brush_library(&mut s, BrushLibraryAction::SetSearch { query: "round".into() }).unwrap();
    let first = library_view(&s).brushes.iter().map(|brush| brush.id).collect::<Vec<_>>();
    s.dispatch(UiAction::SelectBrush { id: rock }).unwrap();
    assert_eq!(s.tools.shown_library, Some(coast));
    assert_eq!(library_view(&s).brushes.iter().map(|brush| brush.id).collect::<Vec<_>>(), first, "a pick leaves the results where they are");
    assert_ne!(first, found);
}

#[test]
fn the_list_of_the_tool_set_finds_sets_and_brushes_of_every_tool() {
    use crate::{BrushLibraryAction, BrushSettingsAction, ResolvedLibrary, SetListKey};
    let mut s = open_brush_library(DefaultBrushPreset::Scrub);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::Bright), ("Nibs", DefaultBrushPreset::GPen), ("Rock Pens", DefaultBrushPreset::GPen)]);
    let ids: Vec<_> = own.iter().map(|set| s.tools.members[set][0]).collect();
    for (&id, name) in ids.iter().zip(["Rocky Basalt", "Rocky Nib", "Thin"]) {
        brush_settings(&mut s, BrushSettingsAction::Rename { id, name: name.into() }).unwrap();
    }
    let find = |s: &mut UiSession<Recorder>, query: &str| {
        open_tool_set_list(s);
        brush_library(s, BrushLibraryAction::SearchSetList { query: query.into() }).unwrap();
        s.state.set_list.as_ref().unwrap().rows.iter()
            .map(|row| row.place.as_ref().map_or_else(|| row.label.to_string(), |place| format!("{} ({})", row.label, place.full))).collect::<Vec<_>>()
    };
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Scrub as u32 }).unwrap();
    assert_eq!(find(&mut s, "rock"), ["Rocks", "Rocky Basalt (Rocks)", "Rock Pens", "Rocky Nib (Nibs)"], "this tool's first");
    new_library(&mut s, "Coast", &own);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Scrub as u32 }).unwrap();
    assert_eq!(find(&mut s, "rock"), ["Coast", "Rocks", "Rocky Basalt (Rocks · Coast)", "Rock Pens (Coast)", "Rocky Nib (Nibs · Coast)"]);
    assert_eq!(s.state.set_list.as_ref().unwrap().start(), Some(SetListKey::Set(own[0])));
    assert_eq!(find(&mut s, "coast nib"), ["Nibs (Coast)"]);
    assert_eq!(s.state.set_list.as_ref().unwrap().start(), Some(SetListKey::Set(own[1])), "never the heading of another match");
    assert_eq!(find(&mut s, "coast rocky"), ["Rocky Basalt (Rocks · Coast)", "Rocky Nib (Nibs · Coast)"]);
    assert!(find(&mut s, "no such brush").is_empty());
    assert_eq!(s.state.set_list.as_ref().unwrap().empty.as_deref(), Some("No brushes match"));

    find(&mut s, "rock");
    choose_listed(&mut s, "Rocky Nib");
    assert_eq!((s.state.brush.preset, s.state.brush.tool, s.state.set_list.is_none()), (ids[1], Tool::Pen, true), "a brush of another tool switches the tool");
    find(&mut s, "rock");
    choose_listed(&mut s, "Rocks");
    assert_eq!((s.state.brush.preset, s.state.brush.tool), (ids[0], Tool::Brush), "so does a set");

    s.dispatch(UiAction::Invoke { command: CommandId::Eraser }).unwrap();
    let eraser = ResolvedLibrary::of(&s.tools).brushes_of(crate::SetKey::Builtin(ToolGroup::Eraser))[0];
    let name = s.tools.label(eraser, &Localizer::shared(UiLanguage::English)).unwrap();
    find(&mut s, &name);
    let row = s.state.set_list.as_ref().unwrap().rows.iter().find(|row| row.key == SetListKey::Brush(eraser)).unwrap().clone();
    s.dispatch(row.action.unwrap()).unwrap();
    assert_eq!((s.state.brush.preset, s.state.brush.tool), (eraser, Tool::Eraser), "this tool's own stay with it");
    find(&mut s, "rocky");
    choose_listed(&mut s, "Rocky Basalt");
    assert_eq!((s.state.brush.preset, s.is_erasing()), (ids[0], false), "the others paint");
}

fn click_set(s: &mut UiSession<Recorder>, set: crate::SetKey) {
    brush_library(s, crate::BrushLibraryAction::SelectSet { set }).unwrap();
    brush_library(s, crate::BrushLibraryAction::RowClicked { row: crate::GroupRow::Set(set) }).unwrap();
}

fn choose(s: &mut UiSession<Recorder>, row: crate::GroupRow, extend: bool) {
    brush_library(s, crate::BrushLibraryAction::Choose { row, extend }).unwrap();
}

fn chosen(s: &UiSession<Recorder>) -> Vec<String> {
    let view = library_view(s);
    if !view.choosing { return Vec::new(); }
    let brushes = view.brushes.iter().filter(|row| row.chosen).map(|row| s.tools.label(row.id, &s.state.localization).unwrap().to_string()).collect::<Vec<_>>();
    let sets = view.sets.iter().filter(|row| row.chosen).map(|row| row.label.to_string()).collect::<Vec<_>>();
    if s.brush_settings.as_ref().is_some_and(|session| matches!(session.group, Some((crate::row_group::LibraryGroup::Sets(_), _)))) { sets } else { brushes }
}

fn menu_step(menu: &crate::ContextMenu, path: &[&str]) -> UiAction {
    let mut sections = &menu.sections;
    for (depth, label) in path.iter().enumerate() {
        let item = sections.iter().flatten().find(|item| item.label == *label && item.enabled).unwrap_or_else(|| panic!("{label}: {}", menu_text(sections)));
        if depth + 1 == path.len() { return item.action.clone().unwrap(); }
        sections = &item.sections;
    }
    unreachable!()
}

#[test]
fn several_sets_go_to_a_new_library_with_one_menu() {
    use crate::{BrushLibraryAction, GroupRow, LibraryKey, SetKey};
    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright), ("Sand", DefaultBrushPreset::Bright), ("Fog", DefaultBrushPreset::Bright)]);
    let before = without_counters_and_view(&s.tools);
    click_set(&mut s, own[0]);
    choose(&mut s, GroupRow::Set(own[2]), true);
    assert_eq!(chosen(&s), ["Rocks", "Waves", "Sand"]);
    let view = library_view(&s);
    let menu = view.set_menu(own[1], &loc).unwrap();
    assert_eq!(menu.title, "3 sets");
    assert_eq!(menu_text(&menu.sections).split(", Tool").next().unwrap(), "Duplicate 3 Sets, Move 3 Sets to New Library");
    assert_eq!((view.together(GroupRow::Set(own[1]), &loc).as_deref(), view.together(GroupRow::Set(own[3]), &loc)), (Some("3 sets"), None));
    assert!(menu_text(&view.set_menu(own[3], &loc).unwrap().sections).starts_with("Rename…"), "a set outside the group has its own menu");
    s.dispatch(menu_step(&menu, &["Move 3 Sets to New Library"])).unwrap();
    let library = LibraryKey::Own(*s.tools.libraries.keys().next().unwrap());
    brush_library(&mut s, BrushLibraryAction::RenameLibrary { library, name: "Coast".into() }).unwrap();
    assert_eq!(set_names(&s.tools, library), ["Rocks", "Waves", "Sand"]);
    brush_settings(&mut s, crate::BrushSettingsAction::Undo).unwrap();
    assert_same_saved(&without_counters_and_view(&s.tools), &before, "one undo");
    brush_settings(&mut s, crate::BrushSettingsAction::Redo).unwrap();

    click_set(&mut s, own[0]);
    choose(&mut s, GroupRow::Set(own[2]), false);
    assert_eq!(chosen(&s), ["Rocks", "Sand"]);
    s.state.notice = None;
    let menu = library_view(&s).set_menu(own[0], &loc).unwrap();
    let UiAction::BrushLibrary { action } = menu_step(&menu, &["Move 2 Sets to Library", "Capy Library"]) else { panic!() };
    library_step(&mut s, action);
    assert_eq!((set_names(&s.tools, library), notice(&s)), (vec!["Waves".into()], Some(("Moved 2 sets to Capy Library".into(), true))));

    click_set(&mut s, own[0]);
    choose(&mut s, GroupRow::Set(SetKey::Builtin(ToolGroup::Pencil)), false);
    let mixed = library_view(&s).set_menu(own[0], &loc).unwrap();
    assert!(menu_text(&mixed.sections).ends_with("-Tool ›(•Automatic / Pen, Pencil, Paint Brush, Airbrush) / -Delete 2 Sets"), "the app's sets can't be deleted");
}

#[test]
fn several_sets_are_duplicated_shown_under_a_tool_and_deleted_in_one_step_each() {
    use crate::GroupRow;
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright), ("Sand", DefaultBrushPreset::GPen)]);
    new_library(&mut s, "Coast", &own);
    let group = |s: &mut UiSession<Recorder>| {
        click_set(s, own[0]);
        choose(s, GroupRow::Set(own[2]), false);
        library_view(s).set_menu(own[0], &Localizer::shared(UiLanguage::English)).unwrap()
    };
    let run = |s: &mut UiSession<Recorder>, menu: &crate::ContextMenu, path: &[&str]| {
        let UiAction::BrushLibrary { action } = menu_step(menu, path) else { panic!() };
        library_step(s, action);
        s.brush_history.next_label(false).unwrap().to_string()
    };
    let names = |s: &UiSession<Recorder>| set_names(&s.tools, crate::ResolvedLibrary::of(&s.tools).library_of(own[1]));
    let menu = group(&mut s);
    assert_eq!(run(&mut s, &menu, &["Duplicate 2 Sets"]), "Duplicate 2 sets");
    assert_eq!(names(&s), ["Rocks", "Rocks Copy", "Waves", "Sand", "Sand Copy"]);
    let menu = group(&mut s);
    let _ = run(&mut s, &menu, &["Tool", "Pencil"]);
    let under = [own[0], own[1], own[2]].map(|set| library_view(&s).destinations.set(set).unwrap().show_under);
    assert_eq!(under, [Some(Tool::Pencil), None, Some(Tool::Pencil)]);
    let menu = group(&mut s);
    assert_eq!(run(&mut s, &menu, &["Delete 2 Sets"]), "Delete 2 sets");
    assert_eq!(names(&s), ["Rocks Copy", "Waves", "Sand Copy"]);
    assert_eq!((notice(&s), chosen(&s)), (Some(("Deleted 2 sets".into(), true)), vec![]));
}

#[test]
fn several_brushes_are_favorites_copied_moved_and_deleted_in_one_step_each() {
    use crate::{BrushLibraryAction, GroupRow, SetKey};
    let loc = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Airbrush)]);
    brush_library(&mut s, BrushLibraryAction::CopyBrushes { ids: [DefaultBrushPreset::Bright as u32, DefaultBrushPreset::Pencil as u32].into(), destination: own[0], index: None }).unwrap();
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: own[0] }).unwrap();
    let rows: Vec<u32> = library_view(&s).brushes.iter().map(|row| row.id).collect();
    assert_eq!(rows.len(), 3);
    let group = |s: &mut UiSession<Recorder>| for &id in &rows { choose(s, GroupRow::Brush(id), false); };
    group(&mut s);
    let menu = |s: &UiSession<Recorder>| library_view(s).brush_menu(rows[1], &Localizer::shared(UiLanguage::English)).unwrap();
    assert_eq!((menu(&s).title.as_str(), menu_text(&menu(&s).sections)), ("3 brushes", "Pin 3 Brushes to Recent, Duplicate 3 Brushes, Move 3 Brushes to Set… / Delete 3 Brushes".to_owned()));
    let run = |s: &mut UiSession<Recorder>, path: &[&str]| {
        let UiAction::BrushLibrary { action } = menu_step(&menu(s), path) else { panic!() };
        library_step(s, action);
        s.brush_history.next_label(false).unwrap().to_string()
    };
    assert_eq!(run(&mut s, &["Pin 3 Brushes to Recent"]), "Pin 3 brushes");
    assert!(rows.iter().all(|id| s.tools.pins.contains(id)));
    group(&mut s);
    assert!(menu_text(&menu(&s).sections).starts_with("Unpin 3 Brushes from Recent, "));
    assert_eq!(run(&mut s, &["Duplicate 3 Brushes"]), "Duplicate 3 brushes");
    assert_eq!(s.tools.members[&own[0]].len(), 6);
    group(&mut s);
    s.dispatch(menu_step(&menu(&s), &["Move 3 Brushes to Set…"])).unwrap();
    assert_eq!(chosen(&s).len(), 3, "the list of sets keeps the group");
    let waves = s.state.set_list.as_ref().unwrap().rows.iter().find(|row| &*row.label == "Waves").unwrap().action.clone().unwrap();
    let UiAction::BrushLibrary { action } = waves else { panic!() };
    library_step(&mut s, action);
    assert_eq!((s.tools.members[&own[1]][1..].to_vec(), notice(&s)), (rows.clone(), Some(("Moved 3 brushes to Waves".into(), true))));
    assert!(!library_view(&s).choosing);
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: own[1] }).unwrap();
    group(&mut s);
    assert_eq!(run(&mut s, &["Delete 3 Brushes"]), "Delete 3 brushes");
    assert_eq!((s.tools.members[&own[1]].len(), notice(&s)), (1, Some(("Deleted 3 brushes".into(), true))));
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: SetKey::Builtin(ToolGroup::Pen) }).unwrap();
    let app: Vec<u32> = library_view(&s).brushes.iter().map(|row| row.id).collect();
    choose(&mut s, GroupRow::Brush(app[0]), false);
    choose(&mut s, GroupRow::Brush(app[1]), true);
    assert!(menu_text(&library_view(&s).brush_menu(app[0], &loc).unwrap().sections).ends_with(" / -Delete 2 Brushes"));
}

#[test]
fn a_step_names_only_what_moves_and_never_a_brush_for_a_set() {
    use crate::BrushLibraryAction;
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright)]);
    let coast = new_library(&mut s, "Coast", &own[..1]);
    let [rock, wave] = [0, 1].map(|set| s.tools.members[&own[set]][0]);
    let name = s.tools.label(rock, &s.state.localization).unwrap();
    let told = |s: &UiSession<Recorder>| (s.brush_history.next_label(false).unwrap().to_owned(), notice(s).map(|(text, _)| text));
    library_step(&mut s, BrushLibraryAction::MoveBrushes { ids: [wave, rock].into(), destination: own[1], index: None });
    assert_eq!(told(&s), (format!("Move {name}"), Some(format!("Moved {name} to Waves"))));
    s.state.notice = None;
    library_step(&mut s, BrushLibraryAction::MoveBrushes { ids: [rock, wave].into(), destination: own[1], index: Some(0) });
    assert_eq!(told(&s), ("Move 2 brushes".into(), None));
    library_step(&mut s, BrushLibraryAction::MoveSets { sets: own.clone(), library: coast, before: None });
    assert_eq!(told(&s), ("Move Waves".into(), Some("Moved Waves to Coast".into())));
    let russian = Localizer::shared(UiLanguage::Russian);
    let deleted = |name: &str, count: i32| {
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("name", name);
        args.set("count", count);
        russian.format(crate::localization::MessageId::BRUSH_SETTINGS_DELETED, &args)
    };
    assert_eq!([deleted("Rocks", 1), deleted("2 набора", 2)], ["Удалено: «Rocks»", "Удалено: 2 набора"]);
}

#[test]
fn a_group_is_sets_or_brushes_and_a_click_escape_or_another_list_lets_go() {
    use crate::{BrushLibraryAction, GroupRow, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright)]);
    let pen = SetKey::Builtin(ToolGroup::Pen);
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: pen }).unwrap();
    let ids: Vec<u32> = library_view(&s).brushes.iter().map(|row| row.id).collect();
    let other = ids[1];
    assert_ne!(other, s.state.brush.preset);
    let group = |s: &mut UiSession<Recorder>| {
        choose(s, GroupRow::Set(own[0]), false);
        choose(s, GroupRow::Brush(other), false);
        choose(s, GroupRow::Brush(ids[ids.len() - 1]), false);
        assert_eq!(chosen(s).len(), 2, "two brushes and no set");
        assert!(library_view(s).sets.iter().all(|row| row.chosen == row.selected));
    };
    group(&mut s);
    choose(&mut s, GroupRow::Set(pen), false);
    choose(&mut s, GroupRow::Set(own[1]), false);
    assert_eq!((chosen(&s), side(&s).iter().filter(|row| row.starts_with('[')).count()), (vec!["Pen".to_owned(), "Waves".into()], 2));
    choose(&mut s, GroupRow::Set(crate::brush_library::ERASER_HOME), true);
    assert_eq!(chosen(&s), ["Pen", "Waves"], "a row that can't move isn't chosen");

    group(&mut s);
    key(&mut s, "Escape", true, false, false);
    assert!(s.state.brush_settings.is_some() && !library_view(&s).choosing);
    group(&mut s);
    brush_library(&mut s, BrushLibraryAction::SetSearch { query: "Pen".into() }).unwrap();
    let found = library_view(&s);
    assert_eq!((found.brushes.iter().any(|row| row.id == other), found.choosing), (true, false));
    assert_eq!(*found.brushes_with(other), [other], "a new search ends the group in the list it shows");
    let lets_go = [
        BrushLibraryAction::LetGo, BrushLibraryAction::SelectSet { set: pen }, BrushLibraryAction::SelectSet { set: own[0] },
        BrushLibraryAction::SelectRecent, BrushLibraryAction::SetSearch { query: "nothing at all".into() }, BrushLibraryAction::OpenLibrary,
    ];
    for action in lets_go {
        brush_library(&mut s, BrushLibraryAction::SelectSet { set: pen }).unwrap();
        group(&mut s);
        brush_library(&mut s, action.clone()).unwrap();
        assert!(s.brush_settings.as_ref().is_none_or(|session| session.group.is_none()), "{action:?}");
    }
    brush_library(&mut s, BrushLibraryAction::OpenLibrary).unwrap();
    assert!(!library_view(&s).choosing);
    group(&mut s);
    s.dispatch(UiAction::SelectBrush { id: other }).unwrap();
    assert!(!library_view(&s).choosing);
}

#[test]
fn several_rows_drop_together() {
    use crate::{BrushLibraryAction, LibraryKey, SetKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright), ("Sand", DefaultBrushPreset::GPen)]);
    let coast = new_library(&mut s, "Coast", &own);
    let place = |sets: &[SetKey], library, before| Some(BrushLibraryAction::MoveSets { sets: sets.to_vec(), library, before });
    let drop = |s: &UiSession<Recorder>, sets: &[SetKey], over: &str, after| library_view(s).drop_sets(sets.to_vec(), row_of(s, over), after).and_then(|drop| drop.action);
    let two = [own[0], own[2]];
    assert_eq!(drop(&s, &two, "Waves", false), place(&two, coast, Some(own[1])));
    assert_eq!(drop(&s, &two, "Rocks", false), place(&two, coast, Some(own[1])), "before the next one that stays");
    assert_eq!(drop(&s, &two, "Waves", true), place(&two, coast, None));
    assert_eq!(drop(&s, &two, "Capy Library", false), place(&two, LibraryKey::Main, None));
    assert_eq!(drop(&s, &two, "Coast", false), None);
    let landed = drop(&s, &two, "Waves", true).unwrap();
    library_step(&mut s, landed);
    assert_eq!(set_names(&s.tools, coast), ["Waves", "Rocks", "Sand"]);

    let pen = SetKey::Builtin(ToolGroup::Pen);
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: pen }).unwrap();
    let ids: Vec<u32> = library_view(&s).brushes.iter().map(|row| row.id).collect();
    let group: std::sync::Arc<[u32]> = [ids[0], ids[2]].into();
    let landed = library_view(&s).drop_brushes(group.clone(), Some(pen), Some((3, true)), false).unwrap().unwrap();
    library_step(&mut s, landed);
    let shown: Vec<u32> = library_view(&s).brushes.iter().map(|row| row.id).collect();
    assert_eq!(shown[..4], [ids[1], ids[3], ids[0], ids[2]]);
    assert_eq!(library_view(&s).drop_brushes(group.clone(), Some(pen), Some((1, true)), true), None);
    assert_eq!(library_view(&s).drop_brushes(group, Some(pen), None, false), None);
}

#[test]
fn a_brush_that_arrives_under_a_taken_name_gets_the_next_number_until_undo() {
    use crate::{BrushLibraryAction, SetKey};
    let l = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::GPen), ("Sand", DefaultBrushPreset::GPen)]);
    let ids: Vec<u32> = own.iter().map(|set| s.tools.members[set][0]).collect();
    let named = |s: &UiSession<Recorder>, set: SetKey| s.tools.members[&set].iter().map(|&id| s.tools.label(id, &l).unwrap().to_string()).collect::<Vec<_>>();
    let name = named(&s, own[0])[0].clone();
    library_step(&mut s, BrushLibraryAction::MoveBrushes { ids: [ids[0]].into(), destination: own[1], index: Some(0) });
    assert_eq!(named(&s, own[1]), [format!("{name} 2"), name.clone()]);
    library_step(&mut s, BrushLibraryAction::MoveBrushes { ids: [ids[0], ids[1]].into(), destination: own[2], index: None });
    assert_eq!(named(&s, own[2]), [name.clone(), format!("{name} 2"), format!("{name} 3")]);
    library_step(&mut s, BrushLibraryAction::MoveBrushes { ids: [ids[1], ids[0]].into(), destination: own[2], index: Some(0) });
    assert_eq!(named(&s, own[2]), [format!("{name} 3"), format!("{name} 2"), name.clone()], "a new place in the same set changes no name");

    let app = DefaultBrushPreset::GPen as u32;
    let label = s.tools.label(app, &l).unwrap().to_string();
    brush_settings(&mut s, crate::BrushSettingsAction::Rename { id: ids[2], name: label.clone() }).unwrap();
    library_step(&mut s, BrushLibraryAction::MoveBrushes { ids: [app].into(), destination: own[2], index: None });
    assert_eq!(named(&s, own[2])[2..], [format!("{label} 2"), label], "the app's brush keeps its name");
}

#[test]
fn a_place_says_the_library_only_when_it_is_not_the_first() {
    use crate::SetKey;
    let l = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Waves", DefaultBrushPreset::GPen)]);
    let place = |s: &UiSession<Recorder>, set| { let place = crate::ResolvedLibrary::of(&s.tools).place(&s.tools, set, &l); (place.full.to_string(), place.shown().map(str::to_owned)) };
    let pen = SetKey::Builtin(ToolGroup::Pen);
    assert_eq!(place(&s, pen), ("Pen".into(), ["Pen", "Pen"].map(str::to_owned)));
    new_library(&mut s, "Coast", &own);
    assert_eq!(place(&s, pen), ("Pen · Capy Library".into(), ["Pen", "Pen"].map(str::to_owned)));
    assert_eq!(place(&s, own[0]), ("Waves · Coast".into(), ["Waves · Coast", "Waves"].map(str::to_owned)));
}

#[test]
fn an_own_set_takes_any_of_the_apps_icons_or_goes_back_to_automatic() {
    use crate::SetKey;
    let l = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen)])[0];
    let icon = |s: &UiSession<Recorder>| library_view(s).sets.iter().find(|row| row.key == own).unwrap().icon;
    let step = |s: &mut UiSession<Recorder>, name: &str| {
        let UiAction::BrushLibrary { action } = menu_step(&library_view(s).set_menu(own, &l).unwrap(), &["Icon", name]) else { panic!() };
        library_step(s, action);
    };
    let choices = |s: &UiSession<Recorder>| {
        let menu = library_view(s).set_menu(own, &l).unwrap();
        let icons = menu.sections[0].iter().find(|item| item.label == "Icon").unwrap().sections.clone();
        icons.into_iter().flatten().map(|item| (item.label, item.icon.unwrap().to_string(), item.selected == Some(true))).collect::<Vec<_>>()
    };
    let automatic = icon(&s);
    assert_eq!(automatic, ToolGroup::Pen.icon());
    let marked = |s: &UiSession<Recorder>| choices(s).into_iter().filter(|choice| choice.2).map(|choice| choice.0).collect::<Vec<_>>();
    assert_eq!((choices(&s).len(), marked(&s)), (ToolGroup::ALL.len() + 1, vec!["Automatic".to_owned()]));
    step(&mut s, "Oil paint");
    assert_eq!((icon(&s), marked(&s)), (ToolGroup::Oil.icon(), vec!["Oil paint".to_owned()]));
    assert_eq!(choices(&s)[0].1, format!("layer-{automatic}-symbolic"), "Automatic shows the picture it goes back to");
    step(&mut s, "Automatic");
    assert_eq!(icon(&s), automatic);
    let app = menu_text(&library_view(&s).set_menu(SetKey::Builtin(ToolGroup::Pen), &l).unwrap().sections);
    assert!(!app.contains("Icon"), "the app's sets keep theirs");
}

fn elsewhere(s: &mut UiSession<Recorder>, op: crate::BrushLibraryOp) {
    let mut tools = s.tools.clone();
    op.apply(&mut tools, &mut crate::ToolSlotMemory::default(), &Localizer::shared(UiLanguage::English)).unwrap();
    s.apply_tools_reload(tools, s.state.tool_slots.clone()).unwrap();
}

#[test]
fn a_name_field_nobody_typed_in_keeps_the_name_another_window_gave() {
    use crate::{BrushLibraryAction, BrushLibraryOp, BrushSettingsAction, LibraryRename, ResolvedLibrary};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let set = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen)])[0];
    let (library, brush) = (new_library(&mut s, "Coast", &[set]), s.tools.members[&set][0]);
    s.dispatch(UiAction::SelectBrush { id: brush }).unwrap();
    let before = s.tools.label(brush, &s.state.localization).unwrap().to_string();
    let shore = || "Shore".to_string();
    let open = |s: &UiSession<Recorder>| { let session = s.brush_settings.as_ref().unwrap(); (session.renaming, session.naming) };

    brush_library(&mut s, BrushLibraryAction::BeginRenameSet { set }).unwrap();
    elsewhere(&mut s, BrushLibraryOp::RenameSet { set, name: shore() });
    assert_eq!(open(&s), (Some(LibraryRename::Set(set)), false));
    brush_library(&mut s, BrushLibraryAction::RenameSet { set, name: "Rocks".into() }).unwrap();
    assert_eq!((open(&s), &*ResolvedLibrary::of(&s.tools).set_label(&s.tools, set, &s.state.localization)), ((None, false), "Shore"));

    brush_library(&mut s, BrushLibraryAction::BeginRenameLibrary { library }).unwrap();
    elsewhere(&mut s, BrushLibraryOp::RenameLibrary { library, name: shore() });
    assert_eq!(open(&s), (Some(LibraryRename::Library(library)), false));
    brush_library(&mut s, BrushLibraryAction::RenameLibrary { library, name: "Coast".into() }).unwrap();
    assert_eq!((open(&s), &*ResolvedLibrary::of(&s.tools).library_label(&s.tools, library, &s.state.localization)), ((None, false), "Shore"));

    brush_library(&mut s, BrushLibraryAction::OpenBrush { id: brush }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::BeginRename).unwrap();
    elsewhere(&mut s, BrushLibraryOp::RenameBrush { id: brush, name: shore() });
    let last = s.brush_history.latest_step_id();
    assert_eq!(open(&s), (None, true));
    brush_settings(&mut s, BrushSettingsAction::Rename { id: brush, name: before.clone() }).unwrap();
    assert_eq!((open(&s), &*s.tools.label(brush, &s.state.localization).unwrap()), ((None, false), "Shore"));
    assert_eq!(s.brush_history.latest_step_id(), last, "no step to undo");

    brush_settings(&mut s, BrushSettingsAction::Rename { id: brush, name: before.clone() }).unwrap();
    assert_eq!(&*s.tools.label(brush, &s.state.localization).unwrap(), before, "a name given on purpose");
}

#[test]
fn undo_keeps_a_new_set_that_another_window_put_in_a_library() {
    use crate::{BrushLibraryAction, BrushLibraryOp, BrushSettingsAction, ResolvedLibrary};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let coast = new_library(&mut s, "Coast", &[]);
    brush_library(&mut s, BrushLibraryAction::NewSet { tool: Tool::Pen }).unwrap();
    let set = *ResolvedLibrary::of(&s.tools).all_sets().iter().find(|set| set.is_own()).unwrap();
    elsewhere(&mut s, BrushLibraryOp::MoveSets { sets: vec![set], library: coast, before: None });
    assert!(brush_settings(&mut s, BrushSettingsAction::Undo).is_err());
    assert_eq!(ResolvedLibrary::of(&s.tools).library_of(set), coast);
}

#[test]
fn an_app_brush_that_comes_back_from_a_deleted_set_numbers_the_brush_that_took_its_name() {
    use crate::{BrushLibraryAction, BrushSettingsAction};
    let l = Localizer::shared(UiLanguage::English);
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let set = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::Bright)])[0];
    let app = DefaultBrushPreset::GPen as u32;
    let name = s.tools.label(app, &l).unwrap().to_string();
    brush_library(&mut s, BrushLibraryAction::MoveBrushes { ids: [app].into(), destination: set, index: None }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: tools::group_presets(ToolGroup::Pen).find(|&id| id != app).unwrap() }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let id = s.state.brush.preset;
    brush_settings(&mut s, BrushSettingsAction::Rename { id, name: name.clone() }).unwrap();
    let delete = delete_set_action(&s, set);
    library_step(&mut s, delete);
    assert_eq!((&*s.tools.label(app, &l).unwrap(), &*s.tools.label(id, &l).unwrap()), (&*name, &*format!("{name} 2")));
}

#[test]
fn undo_brings_back_two_equal_names_that_were_there_before() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Lines", DefaultBrushPreset::GPen), ("Wash", DefaultBrushPreset::Bright)]);
    let coast = new_library(&mut s, "Coast", &[]);
    s.mutate_session(|m| {
        let crate::SetKey::Own(wash) = own[1] else { panic!() };
        m.tools.sets.get_mut(&wash).unwrap().name = "Lines".into();
        m.tools.libraries.get_mut(&coast.own().unwrap()).unwrap().name = "Capy Library".into();
    }).unwrap();
    s.refresh_tools();
    let before = without_counters_and_view(&s.tools);
    let delete = delete_set_action(&s, own[1]);
    brush_library(&mut s, delete).unwrap();
    let delete = library_menu_action(&s, coast, "Delete Library");
    s.dispatch(delete).unwrap();
    s.apply_tools_reload(s.tools.clone(), s.state.tool_slots.clone()).unwrap();
    for _ in 0..2 { brush_settings(&mut s, BrushSettingsAction::Undo).unwrap(); }
    assert_same_saved(&without_counters_and_view(&s.tools), &before, "undo");
    for _ in 0..2 { brush_settings(&mut s, BrushSettingsAction::Redo).unwrap(); }
    assert_eq!(library_names(&s.tools), ["Capy Library"]);
}

#[test]
fn a_new_name_joins_the_step_before_only_from_the_field_that_new_library_opened() {
    use crate::{BrushLibraryAction, BrushSettingsAction, LibraryKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let coast = new_library(&mut s, "Coast", &[]);
    let backup = library_backup(&mut s);
    let delete = library_menu_action(&s, coast, "Delete Library");
    s.dispatch(delete).unwrap();
    restore_backup(&mut s, &backup, crate::brush_pack::RestoreBackupMode::Merge);
    let rename = |s: &mut UiSession<Recorder>, library, name: &str| {
        brush_library(s, BrushLibraryAction::BeginRenameLibrary { library }).unwrap();
        brush_library(s, BrushLibraryAction::RenameLibrary { library, name: name.into() }).unwrap();
        brush_settings(s, BrushSettingsAction::Undo).unwrap();
    };
    rename(&mut s, coast, "Shore");
    assert_eq!(library_names(&s.tools), ["Coast", "Capy Library"], "the restore stays");

    brush_library(&mut s, BrushLibraryAction::NewLibrary { sets: Vec::new() }).unwrap();
    brush_library(&mut s, BrushLibraryAction::CancelRename).unwrap();
    let library = LibraryKey::Own(*s.tools.libraries.keys().find(|&&id| Some(id) != coast.own()).unwrap());
    rename(&mut s, library, "Forest");
    assert_eq!(library_names(&s.tools), ["Coast", "New Library", "Capy Library"], "the new library stays");
}

fn delete_set_action(s: &UiSession<Recorder>, set: crate::SetKey) -> crate::BrushLibraryAction {
    let menu = s.brush_library_set_menu(set).unwrap();
    let UiAction::BrushLibrary { action } = menu_step(&menu, &["Delete Set"]) else { panic!() };
    action
}

fn delete_library(s: &UiSession<Recorder>, library: crate::LibraryKey) -> crate::BrushLibraryAction { s.state.library_faces.destinations.delete_library(library) }

fn library_menu_action(s: &UiSession<Recorder>, library: crate::LibraryKey, label: &str) -> UiAction {
    menu_step(&s.state.library_faces.destinations.library_menu(library, false, &s.state.localization).unwrap(), &[label])
}

#[test]
fn a_library_is_deleted_only_with_the_sets_and_brushes_its_menu_was_opened_on() {
    use crate::{BrushLibraryOp, BrushSettingsAction, LibraryKey};
    let changed = Some(Localizer::shared(UiLanguage::English).text(MessageId::BRUSH_LIBRARY_CHANGED_IN_OTHER_WINDOW).to_string());
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Lines", DefaultBrushPreset::GPen), ("Wash", DefaultBrushPreset::Bright)]);
    let coast = new_library(&mut s, "Coast", &[]);
    let loose = s.tools.members[&own[1]][0];

    let delete = library_menu_action(&s, coast, "Delete Library");
    elsewhere(&mut s, BrushLibraryOp::MoveSets { sets: vec![own[0]], library: coast, before: None });
    assert_eq!(s.dispatch(delete).err(), changed, "a set came");
    let delete = library_menu_action(&s, coast, "Delete Library");
    elsewhere(&mut s, BrushLibraryOp::MoveBrushes { ids: vec![loose], destination: own[0], index: None, family: None });
    assert_eq!(s.dispatch(delete).err(), changed, "a brush came");

    choose(&mut s, crate::GroupRow::Set(own[0]), false);
    choose(&mut s, crate::GroupRow::Set(own[1]), false);
    let delete = menu_step(&library_view(&s).set_menu(own[0], &s.state.localization).unwrap(), &["Delete 2 Sets"]);
    elsewhere(&mut s, BrushLibraryOp::MoveBrushes { ids: vec![loose], destination: own[1], index: None, family: None });
    assert_eq!(s.dispatch(delete).err(), changed, "a brush came to one of several sets");
    assert_eq!((set_names(&s.tools, coast), set_names(&s.tools, LibraryKey::Main)), (vec!["Lines".into()], vec!["Wash".into()]));

    let before = without_counters_and_view(&s.tools);
    let delete = library_menu_action(&s, coast, "Delete Library");
    elsewhere(&mut s, BrushLibraryOp::MoveSets { sets: vec![own[0]], library: LibraryKey::Main, before: None });
    s.dispatch(delete).unwrap();
    assert_eq!((library_names(&s.tools).len(), set_names(&s.tools, LibraryKey::Main).len()), (1, 2), "what left the library stays");
    brush_settings(&mut s, BrushSettingsAction::Undo).unwrap();
    assert_ne!(before, without_counters_and_view(&s.tools));
    assert_libraries_hold(&s.tools);
}

fn paint(s: &mut UiSession<Recorder>, sequence: &mut u64) {
    lift_pen(s, sequence);
    s.frame(*sequence * 10_000_000, *sequence * 10_000_000).unwrap();
}

fn lift_pen(s: &mut UiSession<Recorder>, sequence: &mut u64) {
    let from = s.engine.checkpoint();
    for (x, phase) in [(200., PenPhase::Down), (240., PenPhase::Move), (280., PenPhase::Up)] {
        *sequence += 1;
        let mut contact = event(s, *sequence, phase, 1.);
        contact.surface_position.x = x;
        s.pen(contact);
    }
    assert_eq!(s.engine.checkpoint(), from);
}

fn rename_main(s: &mut UiSession<Recorder>, name: &str) {
    brush_library(s, crate::BrushLibraryAction::RenameLibrary { library: crate::LibraryKey::Main, name: name.into() }).unwrap();
}

fn space_out(s: &mut UiSession<Recorder>) {
    let spacing = spacing(s);
    s.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: if spacing > 0.5 { 0.05 } else { spacing + 0.01 } }).unwrap();
}

#[test]
fn undo_and_redo_take_back_what_was_done_last_in_every_order() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Did { Paint, Library, Settings, Switch }
    use Did::{Library, Paint, Settings, Switch};
    let mut windows = [open_brush_library(DefaultBrushPreset::Spray), session(Platform::Gtk)];
    windows[1].dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Spray as u32 }).unwrap();
    let (mut here, mut sequence, mut named) = (0, 0, 0);
    let switch = |windows: &mut [UiSession<Recorder>; 2], here: &mut usize| {
        let [first, second] = windows;
        let (next, previous) = if *here == 0 { (second, first) } else { (first, second) };
        next.inherit_window_state(previous).unwrap();
        *here = 1 - *here;
    };
    let state = |windows: &[UiSession<Recorder>; 2], here: usize| (windows.each_ref().map(|s| s.engine.checkpoint()), library_names(&windows[here].tools)[0].clone());
    switch(&mut windows, &mut here);
    let words = (0..256).map(|word| [64, 16, 4, 1].map(|place| [Paint, Library, Settings, Switch][word / place % 4]));
    for word in words {
        let mut done = Vec::new();
        for &step in &word {
            done.push((step, here, state(&windows, here)));
            match step {
                Paint => paint(&mut windows[here], &mut sequence),
                Library => { named += 1; rename_main(&mut windows[here], &format!("Desk {named}")); }
                Settings => space_out(&mut windows[here]),
                Switch => switch(&mut windows, &mut here),
            }
        }
        let end = state(&windows, here);
        let mut states = vec![end.clone()];
        let mut elsewhere = false;
        for (step, drawing, before) in done.iter().rev() {
            let (mut paint, library) = states.last().unwrap().clone();
            match step {
                Paint if *drawing == here => {
                    paint[here] = before.0[here];
                    states.push((paint, library));
                }
                Library if *drawing == here && !elsewhere => states.push((paint, before.1.clone())),
                Library => elsewhere = true,
                _ => {}
            }
        }
        for (steps, expected) in states.iter().enumerate().skip(1) {
            let from = states[steps - 1].clone();
            assert!(windows[here].command(CommandId::Undo).enabled);
            assert_eq!(windows[here].command(CommandId::Undo).label.contains("Rename"), from.1 != expected.1, "{word:?}: the menu names the step");
            invoke(&mut windows[here], CommandId::Undo);
            assert_eq!(&state(&windows, here), expected, "{word:?}: {steps} × Undo");
        }
        for (steps, expected) in states.iter().rev().enumerate().skip(1) {
            invoke(&mut windows[here], CommandId::Redo);
            assert_eq!(&state(&windows, here), expected, "{word:?}: {steps} × Redo");
        }
        assert_eq!(state(&windows, here), end);
    }
}

#[test]
fn a_library_step_kept_late_stands_where_it_was_asked_for() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Did { Paint, Library, Undo, Redo, Kept }
    use Did::{Kept, Library, Paint, Redo, Undo};
    let mut windows = [session(Platform::Gtk), session(Platform::Gtk)];
    for s in &mut windows { s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Spray as u32 }).unwrap(); }
    manage_workspace(&mut windows[1]);
    let mut counters = [(0, 0); 2];
    let mut act = |windows: &mut [UiSession<Recorder>; 2], step: Did| for (s, (sequence, named)) in windows.iter_mut().zip(&mut counters) {
        match step {
            Paint => paint(s, sequence),
            Library => { *named += 1; rename_main(s, &format!("Desk {named}")); }
            Undo | Redo => { let _ = s.dispatch(UiAction::Invoke { command: if step == Undo { CommandId::Undo } else { CommandId::Redo } }); }
            Kept => while s.has_pending_brush_op() { answer_library_step(s, true); },
        }
    };
    let state = |s: &UiSession<Recorder>| (library_names(&s.tools)[0].clone(), s.engine.checkpoint(), [CommandId::Undo, CommandId::Redo].map(|id| s.command(id).enabled));
    for step in [Paint, Library, Kept] { act(&mut windows, step); }
    for word in (0..27).map(|word| [27, 9, 3, 1].map(|place| [Library, Paint, Undo][word / place % 3])) {
        if word.iter().rposition(|&step| step == Paint).is_some_and(|last| word[..last].iter().filter(|&&step| step == Undo).count() > 1) { continue; }
        for step in word.into_iter().chain([Kept]) { act(&mut windows, step); }
        assert_eq!(state(&windows[1]), state(&windows[0]), "{word:?}");
        for step in [Undo, Undo, Undo, Redo, Redo] {
            for step in [step, Kept] { act(&mut windows, step); }
            assert_eq!(state(&windows[1]), state(&windows[0]), "{word:?}, then {step:?}");
        }
    }
}

#[test]
fn an_undo_that_waits_for_the_library_never_takes_a_later_stroke() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Spray as u32 }).unwrap();
    manage_workspace(&mut s);
    let mut sequence = 0;
    let state = |s: &UiSession<Recorder>| (library_names(&s.tools)[0].clone(), s.engine.undo_len(), s.has_pending_brush_op());
    paint(&mut s, &mut sequence);
    rename_main(&mut s, "Desk");
    invoke(&mut s, CommandId::Undo);
    paint(&mut s, &mut sequence);
    answer_library_step(&mut s, true);
    answer_library_step(&mut s, true);
    assert_eq!(state(&s), ("Capy Library".into(), 2, false), "asked for the name");
    rename_main(&mut s, "Desk");
    answer_library_step(&mut s, true);
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Undo);
    paint(&mut s, &mut sequence);
    answer_library_step(&mut s, true);
    assert_eq!(state(&s), ("Capy Library".into(), 3, false), "asked for the stroke before");
}

#[test]
fn a_redo_of_the_library_ends_with_new_paint_and_an_undo_says_what_it_took_back() {
    use crate::{BrushSettingsAction, NoticeActionId};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let set = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen)])[0];
    brush_settings(&mut s, BrushSettingsAction::Close).unwrap();
    let (mut sequence, notice) = (0, |s: &UiSession<Recorder>| s.state.notice.as_ref().map(|notice| (notice.text.clone(), notice.actions.len())));
    paint(&mut s, &mut sequence);
    let first = s.engine.checkpoint();
    let delete = |s: &mut UiSession<Recorder>| {
        let delete = delete_set_action(s, set);
        s.dispatch(UiAction::BrushLibrary { action: delete }).unwrap();
        assert!(!s.tools.sets.contains_key(&1));
    };
    delete(&mut s);
    invoke(&mut s, CommandId::Undo);
    assert_eq!((s.tools.sets.len(), s.engine.checkpoint(), notice(&s)), (1, first, Some(("Undone: Delete Rocks".into(), 1))));
    paint(&mut s, &mut sequence);
    let second = s.engine.checkpoint();
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Redo);
    assert_eq!((s.tools.sets.len(), s.engine.checkpoint(), s.command(CommandId::Redo).enabled), (1, second, false), "the stroke comes back, the deletion never");

    delete(&mut s);
    let id = s.state.notice.as_ref().unwrap().id;
    s.dispatch(UiAction::Notice { id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert_eq!((s.tools.sets.len(), s.engine.checkpoint()), (1, second));
    invoke(&mut s, CommandId::Undo);
    assert_eq!((s.tools.sets.len(), s.engine.checkpoint()), (1, first), "the step before, not the same one again");
    invoke(&mut s, CommandId::Redo);
    assert_eq!((s.tools.sets.len(), s.engine.checkpoint()), (1, second));
    invoke(&mut s, CommandId::Redo);
    assert_eq!((s.tools.sets.len(), notice(&s)), (0, Some(("Redone: Delete Rocks".into(), 0))));
}

const SHOWN_AFTER_STEPS: &str = "\
New Set:
    open: New Set… ▾ → New Set | New Set… → New Set | New Set… → New Set
    closed: New Set… ▾ → New Set | New Set… → New Set | New Set… → New Set
  Undo: Undone: New Set
    open: Foam ▾ | Foam | Moss
    closed: Foam ▾ | Foam | Moss
Duplicate Foam:
    open: Foam Copy… ▾ → Foam Copy, ·Pencil Copy Copy | Foam Copy… → Foam Copy, ·Pencil Copy Copy | Foam Copy… in Coast → Foam Copy, ·Pencil Copy Copy
    closed: Foam Copy… ▾ → Foam Copy, ·Pencil Copy Copy | Foam Copy… → Foam Copy, ·Pencil Copy Copy | Foam Copy… in Coast → Foam Copy, ·Pencil Copy Copy
  Undo: Undone: Duplicate Foam
    open: Foam ▾ | Foam | Foam in Coast
    closed: Foam ▾ | Foam | Foam in Coast
Duplicate a brush in Rocks:
    open: Rocks ▾ → ·G-Pen Copy Copy | Rocks → ·G-Pen Copy Copy | Rocks in Coast → ·G-Pen Copy Copy
    closed: Rocks ▾ → ·G-Pen Copy Copy | Rocks → ·G-Pen Copy Copy | Rocks in Coast → ·G-Pen Copy Copy
  Undo: Undone: Duplicate G-Pen Copy
    open: Rocks ▾ | Rocks | Rocks in Coast
    closed: Rocks ▾ | Rocks | Rocks in Coast
Duplicate a brush in Foam and one in Rocks: Duplicate 2 brushes
    open: Rocks ▾ → ·Pencil Copy Copy, ·G-Pen Copy Copy | Rocks → ·Pencil Copy Copy, ·G-Pen Copy Copy | Moss [Show] [Undo]
    closed: - [Show] [Undo] | - [Show] [Undo] | - [Show] [Undo]
  Undo: Undone: Duplicate 2 brushes
    open: Rocks ▾ | Rocks | Moss
    closed: - | - | -
Copy a brush to Foam: Copied G-Pen Copy to Foam
    open: Waves [Show] [Undo] | Waves [Show] [Undo] | Moss [Show] [Undo]
    closed: - [Show] [Undo] | - [Show] [Undo] | - [Show] [Undo]
  Undo: Undone: Copy G-Pen Copy
    open: Waves | Waves | Moss
    closed: - | - | -
Copy a brush to Waves: Copied G-Pen Copy to Waves
    open: Waves | Waves | Moss [Show] [Undo]
    closed: - [Show] [Undo] | - [Show] [Undo] | - [Show] [Undo]
  Undo: Undone: Copy G-Pen Copy
    open: Waves | Waves | Moss
    closed: - | - | -
Import a set: Imported 1 brush into Waves / Imported 1 brush into Waves 2
    open: Waves → Waves, ·Brightling Copy [Undo] | Waves 2 → Waves 2, ·Brightling Copy [Undo] | Waves → Waves, ·Brightling Copy [Undo]
    closed: Waves → Waves, ·Brightling Copy [Undo] | Waves 2 → Waves 2, ·Brightling Copy [Undo] | Waves → Waves, ·Brightling Copy [Undo]
  Undo: Undone: Import 1 brush
    open: Texture | Foam | Moss
    closed: Texture | Foam | Moss
Import a library: Imported 3 brushes into Coast 2
    open: Rocks → Coast 2, Rocks, Waves, Foam, ·G-Pen Copy, ·Brightling Copy, ·Pencil Copy [Undo] | Waves [Show] [Undo] | Moss [Show] [Undo]
    closed: Rocks → Coast 2, Rocks, Waves, Foam, ·G-Pen Copy, ·Brightling Copy, ·Pencil Copy [Undo] | - [Show] [Undo] | - [Show] [Undo]
  Undo: Undone: Import 3 brushes
    open: Pencil | Waves | Moss
    closed: Pencil | - | -
Move a brush to Foam: Moved G-Pen Copy to Foam
    open: Waves [Undo] | Waves [Undo] | Moss [Undo]
    closed: - [Undo] | - [Undo] | - [Undo]
  Undo: Undone: Move G-Pen Copy
    open: Waves | Waves | Moss
    closed: - | - | -
Move Waves to Forest: Moved Waves to Forest
    open: Waves [Undo] | Foam [Undo] | Moss [Undo]
    closed: - [Undo] | - [Undo] | - [Undo]
  Undo: Undone: Move Waves
    open: Waves | Foam | Moss
    closed: - | - | -
Show Foam with Airbrush: Moved Foam to Airbrush
    open: Waves [Undo] | Waves [Undo] | Moss [Undo]
    closed: - [Undo] | - [Undo] | - [Undo]
  Undo: Undone: Move Foam
    open: Waves | Waves | Moss
    closed: - | - | -
Delete Waves: Deleted Waves
    open: Foam [Undo] | Foam [Undo] | Moss [Undo]
    closed: - [Undo] | - [Undo] | - [Undo]
  Undo: Undone: Delete Waves
    open: Waves ▾ → Waves, ·Brightling Copy | Waves → Waves, ·Brightling Copy | Moss [Show]
    closed: - [Show] | - [Show] | - [Show]
Delete Foam: Deleted Foam
    open: Waves [Undo] | Waves [Undo] | Moss [Undo]
    closed: - [Undo] | - [Undo] | - [Undo]
  Undo: Undone: Delete Foam
    open: Foam ▾ → Foam, ·Pencil Copy | Foam → Foam, ·Pencil Copy | Moss [Show]
    closed: - [Show] | - [Show] | - [Show]
Delete a brush in Foam: Deleted Pencil Copy
    open: Waves [Undo] | Waves [Undo] | Moss [Undo]
    closed: - [Undo] | - [Undo] | - [Undo]
  Undo: Undone: Delete Pencil Copy
    open: Foam ▾ → ·Pencil Copy | Foam → ·Pencil Copy | Moss [Show]
    closed: - [Show] | - [Show] | - [Show]
Delete Coast: Deleted Coast and its 3 sets
    open: Moss [Undo] | Moss in All [Undo] | Moss [Undo]
    closed: - [Undo] | - in All [Undo] | - [Undo]
  Undo: Undone: Delete Coast
    open: Rocks ▾ → Coast, Rocks, Waves, Foam, ·G-Pen Copy, ·Brightling Copy, ·Pencil Copy | Rocks → Coast, Rocks, Waves, Foam, ·G-Pen Copy, ·Brightling Copy, ·Pencil Copy | Moss [Show]
    closed: - [Show] | - [Show] | - [Show]
Restore Rocks and Foam: Restored Brushes
    open: Rocks ▾ → Rocks, Foam, ·G-Pen Copy, ·Pencil Copy [Undo] | Rocks → Rocks, Foam, ·G-Pen Copy, ·Pencil Copy [Undo] | Moss [Show] [Undo]
    closed: - [Show] [Undo] | - [Show] [Undo] | - [Show] [Undo]
  Undo: Undone: Restore Brushes
    open: Waves ▾ | Waves | Moss
    closed: - | - | -
";

#[test]
fn both_lists_show_what_a_step_made_or_brought_back_and_else_the_notice_does() {
    use crate::brush_pack::{BrushExportTarget, BrushPack, ImportPackFilePlan, RestoreBackupMode};
    use crate::{BrushLibraryAction, BrushLibraryOp, BrushMenuAction, BrushSettingsAction, LibraryRename, SetListKey};
    use std::collections::BTreeSet;
    let loc = Localizer::shared(UiLanguage::English);
    let mut start = open_brush_library(DefaultBrushPreset::GPen);
    let sets = own_sets(&mut start, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright), ("Foam", DefaultBrushPreset::Pencil), ("Moss", DefaultBrushPreset::Bright)]);
    let (coast, forest) = (new_library(&mut start, "Coast", &sets[..3]), new_library(&mut start, "Forest", &sets[3..]));
    let (rock, foams) = (start.tools.members[&sets[0]][0], start.tools.members[&sets[2]].clone());
    let export = |s: &mut UiSession<Recorder>, target: BrushExportTarget| {
        brush_library(s, BrushLibraryAction::RequestExport { target: target.clone() }).unwrap();
        read_again(&s.tools.capture_brush_pack(&target, &loc).unwrap())
    };
    let file = |pack: &BrushPack| BrushLibraryAction::CommitImportPack {
        files: vec![ImportPackFilePlan { source_name: "file.capybrushes".into(), pack: pack.clone(), notes: Vec::new() }], skipped: Vec::new(),
    };
    let (sets_file, library_file) = (export(&mut start, BrushExportTarget::Set { set: sets[1] }), export(&mut start, BrushExportTarget::Library { library: coast }));
    let backup = library_backup(&mut start);
    let (tools, slots) = (start.tools.clone(), start.state.tool_slots.clone());

    let act = |action| -> LibraryStep { Box::new(move |s| { brush_library(s, BrushLibraryAction::clone(&action)).unwrap(); }) };
    let steps: Vec<(&str, LibraryStep)> = vec![
        ("New Set", act(BrushLibraryAction::NewSet { tool: Tool::Pen })),
        ("Duplicate Foam", act(BrushLibraryAction::DuplicateSet { set: sets[2] })),
        ("Duplicate a brush in Rocks", Box::new(move |s| { brush_settings(s, BrushSettingsAction::Menu { id: rock, action: BrushMenuAction::Duplicate }).unwrap(); })),
        ("Duplicate a brush in Foam and one in Rocks", act(BrushLibraryAction::Each { ops: [foams[0], rock].map(|id| BrushLibraryOp::DuplicateBrush { id, save_as_new: false }).into() })),
        ("Copy a brush to Foam", act(BrushLibraryAction::CopyBrushes { ids: [rock].into(), destination: sets[2], index: None })),
        ("Copy a brush to Waves", act(BrushLibraryAction::CopyBrushes { ids: [rock].into(), destination: sets[1], index: None })),
        ("Import a set", act(file(&sets_file))),
        ("Import a library", act(file(&library_file))),
        ("Move a brush to Foam", act(BrushLibraryAction::MoveBrushes { ids: [rock].into(), destination: sets[2], index: None })),
        ("Move Waves to Forest", act(BrushLibraryAction::MoveSets { sets: vec![sets[1]], library: forest, before: None })),
        ("Show Foam with Airbrush", act(BrushLibraryAction::ShowSetUnder { set: sets[2], tool: Some(Tool::Airbrush) })),
        ("Delete Waves", act(delete_set_action(&start, sets[1]))),
        ("Delete Foam", act(delete_set_action(&start, sets[2]))),
        ("Delete a brush in Foam", Box::new(move |s| { brush_settings(s, BrushSettingsAction::Menu { id: foams[0], action: BrushMenuAction::Delete }).unwrap(); })),
        ("Delete Coast", act(delete_library(&start, coast))),
        ("Restore Rocks and Foam", act(BrushLibraryAction::CommitRestoreBackup { pack: Box::new(backup), mode: RestoreBackupMode::Merge, skipped: Vec::new() })),
    ];
    let mut shown = String::new();
    for (name, step) in &steps {
        let (mut texts, mut cells) = ([const { BTreeSet::new() }; 2], [const { [const { Vec::new() }; 2] }; 2]);
        for (drawer, title) in [true, false].into_iter().flat_map(|drawer| [None, Some(coast), Some(forest)].map(|title| (drawer, title))) {
            let mut s = open_brush_library(DefaultBrushPreset::GPen);
            s.apply_tools_reload(tools.clone(), slots.clone()).unwrap();
            s.dispatch(UiAction::SelectBrush { id: rock }).unwrap();
            if name.starts_with("Restore") {
                for set in [sets[0], sets[2]] { brush_library(&mut s, delete_set_action(&start, set)).unwrap(); }
            }
            brush_library(&mut s, BrushLibraryAction::FoldLibrary { library: coast, folded: true }).unwrap();
            brush_library(&mut s, BrushLibraryAction::ShowLibrary { library: title }).unwrap();
            brush_library(&mut s, BrushLibraryAction::SelectSet { set: if title == Some(forest) { sets[3] } else { sets[1] } }).unwrap();
            if !drawer { brush_settings(&mut s, BrushSettingsAction::Close).unwrap(); }
            s.state.notice = None;
            let (hand, view, tool_set) = (s.state.brush.preset, (s.tools.shown_library, s.tools.folded_libraries.clone()), chips(&s));
            for undo in [false, true] {
                let asked = s.library_reveal.epoch;
                if undo { invoke(&mut s, CommandId::Undo); } else { step(&mut s); }
                let resolved = ResolvedLibrary::of(&s.tools);
                let label = |key| match key {
                    SetListKey::Library(library) => resolved.library_label(&s.tools, library, &loc).to_string(),
                    SetListKey::Set(set) => resolved.set_label(&s.tools, set, &loc).to_string(),
                    SetListKey::Brush(id) => format!("·{}", s.tools.label(id, &loc).unwrap()),
                    SetListKey::NewSet => loc.text(MessageId::BRUSH_LIBRARY_NEW_SET).to_string(),
                };
                let mut cell = s.brush_settings.as_ref().map_or("-".into(), |session| match (&session.source, session.renaming) {
                    (_, Some(LibraryRename::Library(library))) => label(SetListKey::Library(library)) + "…",
                    (LibrarySource::Set { set }, renaming) => label(SetListKey::Set(*set)) + if renaming.is_some() { "…" } else { "" },
                    _ => "Recent".into(),
                });
                if resolved.shown_library != title { cell += &resolved.shown_library.map_or(" in All".into(), |library| format!(" in {}", label(SetListKey::Library(library)))); }
                if resolved.shown_library.is_none() && resolved.has_library(coast) && !resolved.folded_libraries.contains(&coast) { cell += " ▾"; }
                let rows = s.library_reveal.rows.iter().filter(|_| s.library_reveal.epoch != asked).map(|&key| label(key)).collect::<Vec<_>>();
                if !rows.is_empty() { cell += &format!(" → {}", rows.join(", ")); }
                if let Some(notice) = &s.state.notice {
                    texts[usize::from(undo)].insert(notice.text.clone());
                    for action in &notice.actions { cell += &format!(" [{}]", action.label); }
                }
                if undo {
                    assert_eq!(s.state.brush.preset, hand, "{name}");
                    if s.brush_settings.is_none() { assert_eq!(((s.tools.shown_library, s.tools.folded_libraries.clone()), chips(&s)), (view.clone(), tool_set.clone()), "{name}"); }
                }
                cells[usize::from(undo)][usize::from(!drawer)].push(cell);
            }
        }
        for (phase, (texts, cells)) in [name, "  Undo"].into_iter().zip(texts.into_iter().zip(cells)) {
            shown += format!("{phase}: {}", texts.into_iter().collect::<Vec<_>>().join(" / ")).trim_end();
            shown.push('\n');
            for (drawer, cells) in ["open", "closed"].into_iter().zip(cells) { shown += &format!("    {drawer}: {}\n", cells.join(" | ")); }
        }
    }
    assert_eq!(shown, SHOWN_AFTER_STEPS, "\n{shown}");
}

#[test]
fn undo_with_the_drawer_closed_brings_back_a_library_with_its_sets_and_the_brush_in_the_hand() {
    use crate::{BrushLibraryAction, BrushSettingsAction};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let sets = own_sets(&mut s, &[("Lines", DefaultBrushPreset::GPen), ("Wash", DefaultBrushPreset::Bright)]);
    new_library(&mut s, "Forest", &[]);
    let coast = new_library(&mut s, "Coast", &sets);
    brush_library(&mut s, BrushLibraryAction::ReorderLibrary { library: coast, to_index: 0 }).unwrap();
    let line = s.tools.members[&sets[0]][0];
    s.dispatch(UiAction::SelectBrush { id: line }).unwrap();
    brush_settings(&mut s, BrushSettingsAction::Close).unwrap();
    let before = without_counters_and_view(&s.tools);
    for picked in [None, Some(DefaultBrushPreset::Pencil as u32)] {
        let delete = library_menu_action(&s, coast, "Delete Library");
        s.dispatch(delete).unwrap();
        assert!(s.brush_settings.is_none() && !s.tools.exists(line));
        if let Some(id) = picked { s.dispatch(UiAction::SelectBrush { id }).unwrap(); }
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.state.brush.preset, picked.unwrap_or(line));
        if picked.is_none() { assert_same_saved(&without_counters_and_view(&s.tools), &before, "undo"); }
        assert_eq!((library_names(&s.tools), &s.tools.members[&sets[0]][..]), (vec!["Coast".to_owned(), "Forest".into(), "Capy Library".into()], &[line][..]));
    }
}

#[test]
fn undo_takes_a_library_step_from_under_settings_and_a_new_brush_after_its_settings() {
    use crate::BrushSettingsAction;
    let mut s = open_brush_library(DefaultBrushPreset::Spray);
    rename_main(&mut s, "Desk");
    space_out(&mut s);
    let chosen = spacing(&s);
    invoke(&mut s, CommandId::Undo);
    assert_eq!((library_names(&s.tools), spacing(&s)), (vec!["Capy Library".to_owned()], chosen));

    brush_settings(&mut s, BrushSettingsAction::Duplicate).unwrap();
    let copy = s.state.brush.preset;
    space_out(&mut s);
    for (step, expected) in [(CommandId::Undo, (true, false)), (CommandId::Undo, (false, false)), (CommandId::Redo, (true, false)), (CommandId::Redo, (true, true))] {
        invoke(&mut s, step);
        assert_eq!((s.tools.exists(copy), s.tools.has_changes(copy)), expected, "{step:?}");
    }
}

#[test]
fn undo_right_after_the_pen_lifts_and_a_held_key_keep_paint_and_library_apart() {
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let mut sequence = 0;
    paint(&mut s, &mut sequence);
    lift_pen(&mut s, &mut sequence);
    rename_main(&mut s, "Desk");
    invoke(&mut s, CommandId::Undo);
    s.frame(sequence * 10_000_000, sequence * 10_000_000).unwrap();
    assert_eq!((library_names(&s.tools), s.engine.undo_len()), (vec!["Capy Library".to_owned()], 2));

    rename_main(&mut s, "Desk");
    rename_main(&mut s, "Bench");
    let mut frame = sequence;
    let mut press = |s: &mut UiSession<Recorder>, repeat| {
        let modifiers = Modifiers { command: true, ..Default::default() };
        for pressed in [false, true] {
            if pressed || !repeat { s.input(UiInput::Key { key: "z".into(), latin: None, pressed, repeat, modifiers, editing: false, divider: None }).unwrap(); }
        }
        for _ in 0..3 {
            frame += 1;
            s.frame(frame * 10_000_000, frame * 10_000_000).unwrap();
        }
        (library_names(&s.tools)[0].clone(), s.engine.undo_len())
    };
    assert_eq!(press(&mut s, false), ("Desk".into(), 2));
    for _ in 0..3 { assert_eq!(press(&mut s, true), ("Capy Library".into(), 2), "a held key stops at the paint"); }
    assert_eq!(press(&mut s, false), ("Capy Library".into(), 1));
    assert_eq!(press(&mut s, true), ("Capy Library".into(), 0));

    paint(&mut s, &mut sequence);
    let mut elsewhere = s.tools.clone();
    rename_main(&mut s, "Desk");
    crate::BrushLibraryOp::RenameLibrary { library: crate::LibraryKey::Main, name: "Attic".into() }.apply(&mut elsewhere, &mut Default::default(), &Localizer::shared(UiLanguage::English)).unwrap();
    s.apply_tools_reload(elsewhere, s.state.tool_slots.clone()).unwrap();
    invoke(&mut s, CommandId::Undo);
    assert_eq!((library_names(&s.tools)[0].as_str(), s.engine.undo_len()), ("Attic", 0), "what another window changed since stays");
}

#[test]
fn a_group_starts_with_the_row_picked_and_ends_with_the_action_done_or_another_list() {
    use crate::{BrushLibraryAction, GroupRow, LibraryKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen), ("Waves", DefaultBrushPreset::Bright), ("Sand", DefaultBrushPreset::GPen)]);
    let coast = new_library(&mut s, "Coast", &own[..2]);
    let open = |s: &mut UiSession<Recorder>, set| {
        brush_library(s, BrushLibraryAction::SelectSet { set }).unwrap();
        brush_library(s, BrushLibraryAction::OpenForDrop { library: coast }).unwrap();
    };
    open(&mut s, own[0]);
    choose(&mut s, GroupRow::Set(own[1]), false);
    assert_eq!(chosen(&s), ["Waves"], "the open set wasn't clicked just before");
    click_set(&mut s, own[0]);
    choose(&mut s, GroupRow::Set(own[1]), false);
    assert_eq!(chosen(&s), ["Rocks", "Waves"]);
    brush_library(&mut s, BrushLibraryAction::FoldLibrary { library: LibraryKey::Main, folded: true }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
    let heading = |s: &UiSession<Recorder>| library_view(s).headings.iter().find(|row| row.key == LibraryKey::Main).unwrap().mark;
    choose(&mut s, GroupRow::Set(own[1]), false);
    assert_eq!((chosen(&s), heading(&s)), (vec!["Waves".to_owned()], crate::RowMark::Plain), "blue is the group only");
    brush_library(&mut s, BrushLibraryAction::LetGo).unwrap();
    assert_eq!(heading(&s), crate::RowMark::Accent);

    let group = |s: &mut UiSession<Recorder>| {
        click_set(s, own[0]);
        choose(s, GroupRow::Set(own[1]), false);
    };
    group(&mut s);
    assert!(brush_library(&mut s, BrushLibraryAction::RenameSet { set: own[0], name: "Waves".into() }).is_err());
    assert_eq!(chosen(&s).len(), 2, "a refused action keeps it");
    brush_library(&mut s, BrushLibraryAction::MoveSets { sets: own[..2].to_vec(), library: LibraryKey::Main, before: None }).unwrap();
    assert_eq!(chosen(&s), [""; 0], "the move is done");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(chosen(&s), [""; 0], "Undo doesn't bring it back");
    group(&mut s);
    brush_library(&mut s, BrushLibraryAction::ShowLibrary { library: Some(coast) }).unwrap();
    assert_eq!(chosen(&s), [""; 0], "the list shows something else");

    brush_library(&mut s, BrushLibraryAction::ShowLibrary { library: None }).unwrap();
    brush_library(&mut s, BrushLibraryAction::SelectSet { set: SetKey::Builtin(ToolGroup::Pen) }).unwrap();
    let ids: Vec<u32> = library_view(&s).brushes.iter().map(|row| row.id).filter(|&id| id != s.state.brush.preset).collect();
    choose(&mut s, GroupRow::Brush(ids[0]), false);
    assert_eq!(chosen(&s).len(), 1, "the brush in use wasn't clicked just before");
    s.dispatch(UiAction::SelectBrush { id: ids[1] }).unwrap();
    brush_library(&mut s, BrushLibraryAction::RowClicked { row: crate::GroupRow::Brush(ids[1]) }).unwrap();
    choose(&mut s, GroupRow::Brush(ids[0]), false);
    assert_eq!(chosen(&s).len(), 2);
}

#[test]
fn a_library_chosen_in_the_title_stays_until_something_outside_is_asked_for() {
    use crate::{BrushLibraryAction, LibraryKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Lines", DefaultBrushPreset::Pencil), ("Shades", DefaultBrushPreset::Pencil), ("Washes", DefaultBrushPreset::Bright)]);
    let [line, shade, wash] = [0, 1, 2].map(|set| s.tools.members[&own[set]][0]);
    let (gpen, coast) = (DefaultBrushPreset::GPen as u32, new_library(&mut s, "Coast", &own));
    s.dispatch(UiAction::SelectBrush { id: gpen }).unwrap();
    let title = |s: &UiSession<Recorder>| library_view(s).eyebrow.to_string();
    let show = |s: &mut UiSession<Recorder>| {
        brush_library(s, BrushLibraryAction::ShowLibrary { library: Some(coast) }).unwrap();
        assert_eq!(title(s), "Coast");
    };
    show(&mut s);
    assert_eq!(s.state.brush.preset, gpen, "a library changes no brush");
    let mut pick = |command, expected: u32, why: &str| {
        let face = s.tools.command_preset(&s.state.library_faces.resolved, command);
        s.dispatch(UiAction::Invoke { command }).unwrap();
        assert_eq!((s.state.brush.preset, title(&s)), (expected, "Coast".to_owned()), "{why}");
        assert!(command == CommandId::Eraser || face == Some(expected), "the button names it: {why}");
        assert_eq!(side(&s).iter().any(|row| row.starts_with('[')), [line, shade, wash].contains(&expected), "{why}: {:?}", side(&s));
    };
    pick(CommandId::Pencil, line, "its first");
    pick(CommandId::Brush, wash, "its first");
    pick(CommandId::DrawingBrush, wash, "its last");
    pick(CommandId::Pen, gpen, "the last pen, as it has none");
    pick(CommandId::Eraser, DefaultBrushPreset::Eraser as u32, "the last eraser, as it has none");
    s.dispatch(UiAction::SelectBrush { id: shade }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Brush }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Pencil }).unwrap();
    assert_eq!((s.state.brush.preset, title(&s)), (shade, "Coast".into()), "its last");

    let listed = |label: &'static str| move |s: &mut UiSession<Recorder>| { open_tool_set_list(s); choose_listed(s, label); };
    let outside: [(&str, LibraryStep); 5] = [
        ("a hit", Box::new(move |s| { s.dispatch(UiAction::SelectBrush { id: gpen }).unwrap(); })),
        ("Show in Set", Box::new(move |s| { brush_library(s, BrushLibraryAction::ShowInLibrary { id: gpen }).unwrap(); })),
        ("a set in the Tool Set", Box::new(listed("Pencil"))),
        ("a heading in the Tool Set", Box::new(listed("Capy Library"))),
        ("its settings", Box::new(move |s| { for action in [BrushLibraryAction::OpenBrush { id: gpen }, BrushLibraryAction::BackToLibrary] { brush_library(s, action).unwrap(); } })),
    ];
    for (what, ask) in outside {
        s.dispatch(UiAction::SelectBrush { id: shade }).unwrap();
        show(&mut s);
        ask(&mut s);
        assert_eq!(title(&s), "Capy Library", "{what}");
    }
    show(&mut s);
    let gone = delete_library(&s, coast);
    brush_library(&mut s, gone).unwrap();
    assert_eq!((title(&s), library_view(&s).destinations.shown), ("Brushes".into(), None));
    assert!(s.tools.has_library(LibraryKey::Main));
}

#[test]
fn a_set_or_library_picked_for_a_tool_gives_a_brush_of_that_tool() {
    use crate::{BrushLibraryAction, BrushSettingsAction, SetKey, SetListKey};
    let mut s = open_brush_library(DefaultBrushPreset::Bright);
    let own = own_sets(&mut s, &[("Empty", DefaultBrushPreset::Bright), ("Mixed", DefaultBrushPreset::Bright), ("Bare", DefaultBrushPreset::Bright)]);
    for set in [own[0], own[2]] {
        let id = s.tools.members[&set][0];
        brush_settings(&mut s, BrushSettingsAction::Menu { id, action: crate::BrushMenuAction::Delete }).unwrap();
    }
    let blend = s.tools.tool(Tool::Blend);
    brush_library(&mut s, BrushLibraryAction::CopyBrushes { ids: [blend].into(), destination: own[1], index: None }).unwrap();
    let [paint, smudge] = s.tools.members[&own[1]][..] else { panic!("two brushes") };
    let (coast, hills) = (new_library(&mut s, "Coast", &own[..2]), new_library(&mut s, "Hills", &own[2..]));
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    let last_smudged = |s: &mut UiSession<Recorder>| for id in [smudge, DefaultBrushPreset::Bright as u32] { s.dispatch(UiAction::SelectBrush { id }).unwrap(); };

    last_smudged(&mut s);
    open_tool_set_list(&mut s);
    let row = |s: &UiSession<Recorder>, key| s.state.set_list.as_ref().unwrap().rows.iter().find(|row| row.key == key).cloned().unwrap();
    assert!(!row(&s, SetListKey::Set(own[0])).enabled && !row(&s, SetListKey::Set(own[2])).enabled, "nothing to paint with");
    assert!(row(&s, SetListKey::Library(hills)).action.is_none());
    for key in [SetListKey::Library(coast), SetListKey::Set(own[1])] {
        last_smudged(&mut s);
        open_tool_set_list(&mut s);
        let action = row(&s, key).action.unwrap();
        s.dispatch(action).unwrap();
        assert_eq!((s.state.brush.preset, s.state.brush.tool), (paint, Tool::Brush), "{key:?}");
    }
    s.dispatch(UiAction::SelectBrush { id: smudge }).unwrap();
    let chip = |s: &UiSession<Recorder>, set| s.state.tool_set.groups.iter().find(|item| item.set_key() == Some(set)).unwrap().tap_action().clone();
    let action = chip(&s, own[1]);
    s.dispatch(action).unwrap();
    assert_eq!(s.state.brush.preset, smudge, "the set in use keeps the brush");
    s.dispatch(UiAction::SelectLibrarySet { set: own[1] }).unwrap();
    assert_eq!(s.state.brush.preset, smudge, "a button of the set takes its last brush");

    s.dispatch(UiAction::Invoke { command: CommandId::Airbrush }).unwrap();
    assert_eq!(chips(&s), (Some("Capy Library".into()), vec!["•Airbrush".into()]), "one set keeps the way to the other libraries");
    assert!(matches!(chip(&s, SetKey::Builtin(ToolGroup::Airbrush)), UiAction::SelectBrush { .. }));
}

#[test]
fn a_new_library_goes_just_before_the_apps_own() {
    use crate::{BrushLibraryAction, LibraryKey};
    let mut s = open_brush_library(DefaultBrushPreset::GPen);
    let own = own_sets(&mut s, &[("Rocks", DefaultBrushPreset::GPen)]);
    new_library(&mut s, "Coast", &[]);
    new_library(&mut s, "Hills", &own);
    assert_eq!(library_names(&s.tools), ["Coast", "Hills", "Capy Library"]);
    brush_library(&mut s, BrushLibraryAction::ReorderLibrary { library: LibraryKey::Main, to_index: 0 }).unwrap();
    library_step(&mut s, BrushLibraryAction::NewLibrary { sets: Vec::new() });
    assert_eq!(library_names(&s.tools), ["New Library", "Capy Library", "Coast", "Hills"]);
}
