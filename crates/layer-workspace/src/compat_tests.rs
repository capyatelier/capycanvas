use crate::*;
use layer_ui::{EditingState, Localizer, Platform, UiLanguage};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn fixture_root() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat") }
fn write_json(directory: &Path, name: &str, value: &impl serde::Serialize) {
    std::fs::write(directory.join(name), serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

#[test]
#[ignore]
fn write_compat_fixtures() {
    let directory = PathBuf::from(std::env::var_os("CAPY_COMPAT_OUT").expect("CAPY_COMPAT_OUT"));
    generate(&directory, std::env::var_os("CAPY_RELEASE_VERSION").is_some());
}

fn brush_ids_in(value: &Value) -> BTreeSet<u64> {
    match value {
        Value::Array(items) => items.iter().flat_map(brush_ids_in).collect(),
        Value::Object(fields) => {
            let id = if fields.get("kind").is_some_and(|kind| kind == "brush") { fields.get("id") } else { fields.get("brush") };
            fields.values().flat_map(brush_ids_in).chain(id.and_then(Value::as_u64)).collect()
        }
        _ => BTreeSet::new(),
    }
}
fn released_brush_ids() -> BTreeSet<u64> {
    brush_ids_in(&serde_json::from_slice(&std::fs::read(fixture_root().join("1.0.15/entities.json")).unwrap()).unwrap())
}

fn generate(output: &Path, release: bool) {
    let directory = crate::test_support::temp_dir("compat-generator");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::create_dir_all(output).unwrap();
    let localizer = Localizer::shared(UiLanguage::English);
    let mut editing = EditingState::default();
    for id in layer_ui::brush_ids() {
        editing.tools.remember(id);
        editing.tools.set_override(id, "size", 37., &localizer).unwrap();
    }
    for slot in layer_ui::ToolSlotId::ALL {
        editing.tool_slots.choices.insert(slot, *slot.variants().last().unwrap());
    }
    let action = editing.color_library.prepare_creation(layer_ui::ColorLibraryAction::CreatePalette { name: "Release palette".into() }, &localizer).unwrap();
    editing.color_library.apply(action).unwrap();
    let palette = editing.color_library.palettes.last().unwrap().id;
    let color = serde_json::from_value(json!({"space":"Srgb","rgba":[0.2,0.4,0.6,1.]})).unwrap();
    let action = editing.color_library.prepare_creation(layer_ui::ColorLibraryAction::Store {palette, name: "Release blue".into(), color}, &localizer).unwrap();
    editing.color_library.apply(action).unwrap();
    editing.colors.set_rgba([0.2,0.3,0.4,1.]).unwrap();
    for (index,value) in editing.region_sources.iter_mut().enumerate() { *value = [layer_ui::RegionSource::Visible,layer_ui::RegionSource::Reference,layer_ui::RegionSource::Editing][index % 3]; }
    for (id, value) in &mut editing.region_values { *value = if id == "smoothing" {0.} else if id == "tolerance" {0.4} else if id == "grain_depth" {0.5} else {2.}; }
    editing.validate().unwrap();
    write_json(&directory, "editing.json", &editing);
    let mut options = editing.clone();
    for (index,value) in options.region_sources.iter_mut().enumerate() { *value = if index == 0 {Default::default()} else {layer_ui::RegionSource::Editing}; }
    if let Some(smoothing) = options.region_values.get_mut("smoothing") { *smoothing = 1.; }
    write_json(&directory,"editing-options.json",&options);
    let mut settings = layer_ui::Settings {
        theme: Some(layer_ui::Theme::Dark), pan_speed: 1.5, zoom_speed: 0.75,
        quick_pinch_fit: false, ..Default::default()
    };
    settings.shortcuts.insert("command.Undo".into(), vec![]);
    settings.validate_localized(&localizer).unwrap();
    write_json(&directory, "settings.json", &settings);
    let mut presets = layer_ui::ExportPresets::default();
    presets.save("Release delivery", layer_ui::ExportRecipe::wide_color()).unwrap();
    presets.remember(0, layer_ui::ExportRecipe::wide_color()).unwrap();
    std::fs::write(directory.join("export-presets"), presets.encode().unwrap()).unwrap();
    let mut controls: Vec<_> = layer_ui::CommandId::ALL.into_iter().map(|command| layer_ui::ToolbarControl::Command {command}).collect();
    controls.extend(layer_ui::ToolSlotId::ALL.into_iter().map(|slot| layer_ui::ToolbarControl::ToolSlot {slot}));
    controls.extend(layer_ui::Panel::ALL.into_iter().map(|panel| layer_ui::ToolbarControl::Panel {panel}).filter(|control| control.validate_admission().is_ok()));
    let released = released_brush_ids();
    controls.extend(layer_ui::brush_ids().filter(|id| release || released.contains(&u64::from(*id))).map(|id| layer_ui::ToolbarControl::Brush {id}));
    let definition = ToolbarDefinition {name: "Release toolbar".into(), tiles: controls.into_iter().enumerate().map(|(index,control)| layer_ui::ToolbarTile::new(index as u32+1,control)).collect(), tile_style: layer_ui::TileStyle::Large, hide_tab: true};
    definition.validate().unwrap();
    let toolbar = Entity::toolbar(definition, 1000);
    let mut layout = layer_ui::WorkspacePreset::Illustrator.layout(Platform::Gtk);
    layout.canvas_bar = false;
    let working = layer_ui::WorkspaceWorkingState { zen_mode: true, ..Default::default() };
    let custom = Entity::workspace("Release workspace", layer_ui::LayoutHistory::new(&layout), working, layout, 1000);
    std::fs::write(directory.join("workspace.capyworkspace"), export_package(&custom).unwrap()).unwrap();
    std::fs::write(directory.join("toolbar.capytoolbar"), export_package(&toolbar).unwrap()).unwrap();
    let mut entities = vec![custom, toolbar];
    for (id,_) in DEFAULT_WORKSPACES {
        for platform in Platform::ALL {
            let entity = Entity::included_workspace(id,platform,1000).unwrap();
            if id == DEFAULT_WORKSPACES[1].0 {
                let tablet = matches!(platform,Platform::Android | Platform::Ios);
                write_json(&directory, &format!("{}-{platform:?}-{tablet}.json",id.rsplit(':').next().unwrap()), &entity);
            }
            if platform == Platform::Gtk { entities.push(entity); }
        }
    }
    if let ItemContent::Workspace {history,..} = &mut entities[2].content {
        history.revisions.get_mut(&history.current).unwrap().layout.canvas_bar = false;
    }
    write_json(&directory,"entities.json",&entities);
    let mut batch = CommitBatch::prepare(Owner::fresh(), entities.into_iter().map(|entity| Mutation::Create {entity,claim:false,name_policy:NamePolicy::Exact}).collect()).unwrap();
    batch.editing_json = Some(serde_json::to_string(&editing).unwrap());
    let mut native = SqliteStore::open(&directory.join("workspaces.sqlite3")).unwrap();
    native.handle(StoreRequest::Commit {batch:batch.clone()}).unwrap();
    native.handle(StoreRequest::Reopen).unwrap();
    drop(native);
    let mut browser = BrowserDatabase::default();
    browser.prepare_delivery(&batch).unwrap();
    browser.execute(StoreRequest::Commit {batch},1000).unwrap();
    std::fs::write(directory.join("browser.json"), browser.encoded().unwrap()).unwrap();
    for entry in std::fs::read_dir(&directory).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if name.ends_with(".json") || matches!(name,"export-presets" | "workspace.capyworkspace" | "toolbar.capytoolbar" | "workspaces.sqlite3") {
            std::fs::copy(&path,output.join(name)).unwrap();
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

fn expect(release: &str, name: &str, actual: Value) {
    let path = fixture_root().join("expected").join(release).join(format!("{name}.expected.json"));
    if std::env::var_os("CAPY_BLESS").as_deref() == Some(std::ffi::OsStr::new("1")) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_vec_pretty(&actual).unwrap()).unwrap();
    }
    let expected: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(actual, expected, "{}", path.display());
}
fn portable(mut entity: Entity) -> Value {
    entity.id.clear();
    entity.metadata.last_used_ms = 0;
    entity.metadata.builtin = false;
    if let ItemContent::Workspace {history,..} = &mut entity.content {
        let ids: std::collections::BTreeMap<_,_> = history.revisions.keys().enumerate().map(|(index,id)| (id.clone(),format!("r{index}"))).collect();
        history.current = ids[&history.current].clone();
        for id in history.undo.iter_mut().chain(&mut history.redo) { *id = ids[id].clone(); }
        history.revisions = std::mem::take(&mut history.revisions).into_iter().map(|(id,mut revision)| {
            revision.id = ids[&id].clone(); (revision.id.clone(),revision)
        }).collect();
        history.generation = 0;
    }
    serde_json::to_value(entity).unwrap()
}

fn with_read_defaults(mut entity: Entity) -> Entity {
    let original = entity.clone();
    entity.resolve_phone().unwrap();
    if let (ItemContent::Workspace { history: before, baseline: first }, ItemContent::Workspace { history: after, baseline: next }) = (&original.content, &entity.content) {
        let preset = DEFAULT_WORKSPACES.iter().find(|(id, _)| *id == entity.id).map_or(layer_ui::WorkspacePreset::Painter, |(_, preset)| *preset);
        let old = std::iter::once(first.as_ref()).chain(before.revisions.values().map(|revision| &revision.layout));
        let new = std::iter::once(next.as_ref()).chain(after.revisions.values().map(|revision| &revision.layout));
        for (old, new) in old.zip(new) {
            if old.phone.is_some() { assert_eq!(old, new); }
            else {
                let phone = new.phone.as_ref().unwrap();
                assert_eq!(phone.iter().map(|tile| tile.control).collect::<Vec<_>>(), preset.phone_controls());
                let old = serde_json::to_value(old).unwrap();
                let mut desktop = serde_json::to_value(new).unwrap();
                assert_eq!(desktop["next_tile_id"].as_u64().unwrap(), old["next_tile_id"].as_u64().unwrap() + phone.len() as u64);
                desktop["phone"] = Value::Null;
                desktop["next_tile_id"] = old["next_tile_id"].clone();
                assert_eq!(desktop, old);
            }
        }
    }
    let before_gallery = entity.clone();
    entity.resolve_gallery().unwrap();
    if let (ItemContent::Workspace { history: before, baseline: first }, ItemContent::Workspace { history: after, baseline: next }) = (&before_gallery.content, &entity.content) {
        let builtin = DEFAULT_WORKSPACES.iter().any(|(id, _)| *id == entity.id);
        let old = std::iter::once(first.as_ref()).chain(before.revisions.values().map(|revision| &revision.layout));
        let new = std::iter::once(next.as_ref()).chain(after.revisions.values().map(|revision| &revision.layout));
        for (old, new) in old.zip(new) {
            if !builtin || old.gallery_placed {
                assert_eq!(old, new);
            } else {
                assert!(new.gallery_placed && new.has_gallery_command());
            }
        }
    }
    let before_settings = entity.clone();
    entity.resolve_settings_presentation();
    if let (ItemContent::Workspace { history: before, baseline: first }, ItemContent::Workspace { history: after, baseline: next }) = (&before_settings.content, &entity.content) {
        let shipped = DEFAULT_WORKSPACES.iter().find(|(id, _)| *id == entity.id).map(|(_, preset)| *preset);
        let old = std::iter::once(first.as_ref()).chain(before.revisions.values().map(|revision| &revision.layout));
        let new = std::iter::once(next.as_ref()).chain(after.revisions.values().map(|revision| &revision.layout));
        for (old, new) in old.zip(new) {
            match shipped {
                Some(preset) if old.settings_presentation.is_none() => {
                    assert_eq!(new.settings_presentation, Some(preset.settings_presentation()));
                }
                _ => assert_eq!(old, new),
            }
        }
    }
    entity
}

#[test]
fn saved_documents_tolerate_missing_and_unknown_fields() {
    let entities:Vec<Entity>=serde_json::from_slice(&std::fs::read(fixture_root().join("1.0.15/entities.json")).unwrap()).unwrap();
    for entity in entities {
        let original=serde_json::to_value(&entity).unwrap();let mut unknown=original.clone();
        for pointer in ["","/metadata","/content","/working","/content/history","/content/baseline","/content/definition"] {
            if let Some(fields)=unknown.pointer_mut(pointer).and_then(Value::as_object_mut) {fields.insert("future".into(),true.into());}
        }
        if let Some(revisions)=unknown.pointer_mut("/content/history/revisions").and_then(Value::as_object_mut) {
            for revision in revisions.values_mut() {
                revision["future"]=true.into();revision["layout"]["future"]=true.into();
                revision["layout"]["header"]["future"]=true.into();
            }
        }
        if let Some(tiles)=unknown.pointer_mut("/content/definition/tiles").and_then(Value::as_array_mut) {
            for tile in tiles {tile["future"]=true.into();tile["control"]["future"]=true.into();tile["slider_style"]["future"]=true.into();}
        }
        let decoded:Entity=serde_json::from_value(unknown).unwrap();decoded.validate().unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(),original);
        for pointer in ["/id","/metadata/kind","/content/type"] {
            let mut missing=original.clone();let (parent,field)=pointer.rsplit_once('/').unwrap();
            missing.pointer_mut(parent).unwrap().as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<Entity>(missing).is_err(),"{pointer}");
        }
    }
}

#[test]
fn an_unreadable_saved_value_reads_as_if_it_were_absent() {
    fn pointers(value: &Value, path: String, out: &mut Vec<(String, bool)>) {
        match value {
            Value::Array(items) => for (index, item) in items.iter().enumerate() {
                let child = format!("{path}/{index}");
                if !path.ends_with("/zones") { out.push((child.clone(), true)); }
                pointers(item, child, out);
            },
            Value::Object(fields) => for (key, item) in fields {
                let child = format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"));
                out.push((child.clone(), false));
                pointers(item, child, out);
            },
            _ => {}
        }
    }
    let read = |value: Value| ItemContent::read(value).ok();
    let mut failures = std::collections::BTreeSet::new();
    let entities: Vec<Entity> = serde_json::from_slice(&std::fs::read(fixture_root().join("1.0.15/entities.json")).unwrap()).unwrap();
    for entity in entities.iter().filter(|entity| !entity.metadata.builtin) {
        let original = serde_json::to_value(&entity.content).unwrap();
        let mut paths = Vec::new();
        pointers(&original, String::new(), &mut paths);
        for (pointer, element) in paths {
            if pointer == "/type" { continue; }
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            let mut garbage = original.clone();
            *garbage.pointer_mut(&pointer).unwrap() = serde_json::json!({"kind":"future","value":[1]});
            let mut absent = original.clone();
            let container = absent.pointer_mut(parent).unwrap();
            if element { container.as_array_mut().unwrap().remove(key.parse().unwrap()); } else { container.as_object_mut().unwrap().remove(&key.replace("~1", "/").replace("~0", "~")); }
            if read(garbage) != read(absent) { failures.insert(pointer.split('/').map(|part| if part.parse::<u64>().is_ok() || part.starts_with('r') && part[1..].parse::<u64>().is_ok() { "*" } else { part }).collect::<Vec<_>>().join("/")); }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn release_fixtures_load_without_loss() {
    for entry in std::fs::read_dir(fixture_root()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() && path.file_name().unwrap() != "expected" {check_release(path.file_name().unwrap().to_str().unwrap());}
    }
}

fn check_release(release: &str) {
    check_inputs(&fixture_root().join(release), |name,value|expect(release,name,value));
}

#[test]
fn generated_compat_fixtures_load_without_expectations() {
    let directory = crate::test_support::temp_dir("generated-compat");
    generate(&directory, false);
    std::fs::create_dir(directory.join("newer")).unwrap();
    std::fs::write(directory.join("newer/later-kind.json"), b"{}").unwrap();
    let released = released_brush_ids();
    check_inputs(&directory, |name,value| if !name.starts_with("editing") { assert_eq!(brush_ids_in(&value).difference(&released).next(), None, "{name}"); });
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn external_compat_inputs_load() {
    let Some(directory) = std::env::var_os("CAPY_COMPAT_IN") else {return;};
    check_inputs(&PathBuf::from(directory), |_,_| {});
}

fn check_inputs(directory: &Path, check: impl Fn(&str, Value)) {
    let english = Localizer::shared(UiLanguage::English);
    let mut paths: Vec<_> = std::fs::read_dir(directory).unwrap().map(|p|p.unwrap().path()).collect();
    paths.sort();
    for path in paths {
        let name = path.file_name().unwrap().to_str().unwrap();
        if name == "newer" { continue; }
        let bytes = std::fs::read(&path).unwrap();
        let value = match name {
            name if name.starts_with("editing") => serde_json::to_value(EditingState::restore(std::str::from_utf8(&bytes).unwrap(), &english)).unwrap(),
            "settings.json" => serde_json::to_value(layer_ui::Settings::restore(std::str::from_utf8(&bytes).unwrap())).unwrap(),
            "export-presets" => serde_json::to_value(layer_ui::ExportPresets::restore(&bytes)).unwrap(),
            "entities.json" => serde_json::to_value(serde_json::from_slice::<Vec<Entity>>(&bytes).unwrap()).unwrap(),
            "browser.json" | "workspaces.sqlite3" => continue,
            name if name.ends_with(".capyworkspace") => portable(import_package(&bytes,PackageKind::WorkspaceBackup,9000).unwrap()),
            name if name.ends_with(".capytoolbar") => portable(import_package(&bytes,PackageKind::Toolbar,9000).unwrap()),
            _ => {
                let entity: Entity = serde_json::from_slice(&bytes).unwrap();
                entity.validate().unwrap(); serde_json::to_value(entity).unwrap()
            }
        };
        check(name,value);
    }
    let entities: Vec<Entity> = serde_json::from_slice(&std::fs::read(directory.join("entities.json")).unwrap()).unwrap();
    let mut browser = BrowserDatabase::decode(&std::fs::read_to_string(directory.join("browser.json")).unwrap()).unwrap();
    for entity in &entities {
        let StoreResponse::Entity(head) = browser.execute(StoreRequest::Load {id:entity.id.clone()},1000).unwrap() else {panic!()};
        assert!(!head.fallback && !head.replaced);
        let StoreResponse::Item(loaded) = browser.execute(StoreRequest::Item {id:entity.id.clone()},1000).unwrap() else {panic!()};
        assert_eq!(portable(*loaded),portable(entity.clone()));
    }
    let temp = crate::test_support::temp_dir("released-store");
    std::fs::create_dir_all(&temp).unwrap();
    std::fs::copy(directory.join("workspaces.sqlite3"), temp.join("workspaces.sqlite3")).unwrap();
    let expected = serde_json::to_value(EditingState::restore(&std::fs::read_to_string(directory.join("editing.json")).unwrap(),&english)).unwrap();
    let StoreResponse::Editing { state: editing, .. } = browser.execute(StoreRequest::Editing {language:UiLanguage::English},1000).unwrap() else {panic!()};
    assert_eq!(serde_json::to_value(editing).unwrap(),expected);
    {
        let manager = WorkspaceManager::new(StoreWorker::shared(&temp).unwrap(), Platform::Gtk);
        pollster::block_on(manager.load_editing()).unwrap();
        assert_eq!(serde_json::to_value(manager.editing()).unwrap(), expected);
    }
    for _ in 0..2 {
        let (controller,mut host) = crate::controller_tests::start_native(&temp);
        assert!(controller.view.ready, "{:?}",controller.view.error);
        assert!(!controller.manager.in_memory());
        assert!(host.session.state().notice.is_none());
        for entity in &entities {
            let head = pollster::block_on(controller.manager.load(&entity.id)).unwrap();
            assert!(!head.fallback && !head.replaced);
            let loaded = pollster::block_on(controller.manager.item(&entity.id)).unwrap();
            assert_eq!(head.entity, loaded.clone().into());
            assert_eq!(portable(loaded),portable(with_read_defaults(entity.clone())));
        }
        crate::controller_tests::close_native(controller,&mut host);
    }
    std::fs::remove_dir_all(temp).unwrap();
}
