use crate::*;
use layer_ui::{LayoutHistory, Platform, WorkspacePreset, WorkspaceWorkingState};

#[test]
fn phone_defaults_stay_unmaterialized_on_read_and_preserve_raw_legacy_phone() {
    for (id, preset) in DEFAULT_WORKSPACES
        .into_iter()
        .chain([("custom:Photo", WorkspacePreset::Painter)])
    {
        let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        let mut entity = Entity::workspace(
            "Photo",
            LayoutHistory::new(&layout),
            WorkspaceWorkingState::default(),
            layout,
            10,
        );
        entity.id = id.into();
        let legacy_raw = serde_json::json!([
            {"id": 999, "control": {"kind": "unknown_future_tool"}},
            {"legacy": true}
        ]);
        let ItemContent::Workspace { history, baseline } = &mut entity.content else {
            unreachable!()
        };
        baseline.phone = Some(legacy_raw.clone());
        baseline.phone_grid = None;
        let mut older = history.revisions[&history.current].clone();
        older.id = "older".into();
        older.layout.phone = Some(serde_json::json!([]));
        older.layout.phone_grid = None;
        history.revisions.insert(older.id.clone(), older);
        let current_layout = &mut history.revisions.get_mut(&history.current).unwrap().layout;
        current_layout.phone = Some(legacy_raw.clone());
        current_layout.phone_grid = None;
        let before = history.clone();

        let saved = serde_json::to_string(&entity).unwrap();
        let mut restored: Entity = serde_json::from_str(&saved).unwrap();
        restored.resolve_phone().unwrap();
        restored.validate().unwrap();
        assert_eq!(restored, entity);

        let ItemContent::Workspace { history, baseline } = &restored.content else {
            unreachable!()
        };
        assert_eq!(baseline.phone, Some(legacy_raw.clone()));
        assert!(baseline.phone_grid.is_none());
        assert_eq!(history.layout().phone, Some(legacy_raw));
        assert!(history.layout().phone_grid.is_none());
        assert_eq!(history.revisions["older"].layout.phone, Some(serde_json::json!([])));
        assert!(history.revisions["older"].layout.phone_grid.is_none());
        assert_eq!(
            history
                .layout()
                .effective_phone_grid(preset)
                .tiles
                .iter()
                .map(|t| t.kind)
                .collect::<Vec<_>>(),
            preset.phone_grid_tiles()
        );
        assert_eq!(
            (
                history.current.clone(),
                history.generation,
                history.undo.clone(),
                history.redo.clone()
            ),
            (before.current, before.generation, before.undo, before.redo)
        );
    }
}

#[cfg(feature = "native")]
fn phone_manager() -> (std::path::PathBuf, WorkspaceManager<StoreWorker>) {
    let directory = crate::test_support::temp_dir("phone-history");
    let manager = WorkspaceManager::new(StoreWorker::shared(&directory).unwrap(), Platform::Gtk);
    let incoming = pollster::block_on(manager.initialize(1_000)).unwrap();
    manager.activate(incoming);
    (directory, manager)
}

#[test]
#[cfg(feature = "native")]
fn new_workspace_copies_the_authored_phone_grid() {
    for edited in [false, true] {
        let (directory, manager) = phone_manager();
        pollster::block_on(async {
            let mut capture = manager.current().unwrap().capture().unwrap();
            let mut layout = capture.history.layout().clone();
            let preset = WorkspacePreset::for_workspace_id(&manager.current().unwrap().id);
            if edited {
                let first = layout.effective_phone_grid(preset).tiles[0].id;
                layout.remove_phone_tool(preset, first).unwrap();
                layout.insert_phone_tools(preset, None, &[layer_ui::ToolbarControl::ColorPicker]).unwrap();
                layout.toggle_phone_tool_settings_bar(preset).unwrap();
            }
            capture.history.append(&layout, layer_ui::LayoutChange::Automatic);
            manager.observe(capture, 2_000);
            let created = manager.create_workspace("Copied phone grid", 3_000).await.unwrap();
            let saved = manager.load(&created.entity.id).await.unwrap();
            let HeadContent::Workspace { baseline, head } = &saved.entity.content else { unreachable!() };
            assert_eq!(baseline.phone_grid, layout.phone_grid);
            assert_eq!(head.layout().phone_grid, layout.phone_grid);
            assert_eq!(baseline.phone_grid.is_some(), edited);
            assert!(head.undo.is_empty() && head.redo.is_empty());
            if edited {
                let first_id = manager.current().unwrap().id.clone();
                manager.flush().await.unwrap();
                let paint = manager.claim("builtin:workspace:illustrator").await.unwrap();
                manager.activate(paint);
                manager.refresh().await.unwrap();
                let binding = manager.binding().unwrap();
                assert_eq!(binding.switcher_phone_grids.get(&first_id), layout.phone_grid.as_ref());
            }
            manager.close().await.unwrap();
        });
        drop(manager);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
#[cfg(feature = "native")]
fn phone_and_desktop_restore_each_record_one_exact_undo_redo_step() {
    for phone in [false, true] {
        let (directory, manager) = phone_manager();
        pollster::block_on(async {
            let current = manager.current().unwrap();
            let id = current.id.clone();
            let preset = WorkspacePreset::for_workspace_id(&id);
            let starting = current.starting_layout(Platform::Gtk).unwrap();
            let mut capture = current.capture().unwrap();
            let mut layout = capture.history.layout().clone();
            layout.header.size = layer_ui::HeaderSize::Large;
            layout.bands[0].extent += 19.;
            let removable = layout
                .effective_phone_grid(preset)
                .tiles
                .iter()
                .find(|t| t.kind != layer_ui::PhoneTileKind::Menu)
                .unwrap()
                .id;
            layout.remove_phone_tool(preset, removable).unwrap();
            capture.history.append(&layout, layer_ui::LayoutChange::Automatic);
            let undo_count = capture.history.head.undo.len();
            let expected = layout.starting_layout_candidate(&starting, phone).unwrap();
            capture.history.append(&expected, layer_ui::LayoutChange::Restored);
            manager.observe(capture, 2_000);
            manager.flush().await.unwrap();
            let restored = manager.load(&id).await.unwrap();
            let mut history = restored.entity.capture().unwrap().history;
            assert_eq!(history.layout(), &layer_ui::durable_layout(&expected));
            assert_eq!(history.head.current.description, layer_ui::LayoutChange::Restored);
            assert_eq!(history.head.undo.len(), undo_count + 1);
            assert!(history.head.redo.is_empty());
            let previous = manager.layout_revision(&id, history.target(false).unwrap()).await.unwrap();
            assert!(history.navigate(false, previous));
            assert_eq!(history.layout(), &layer_ui::durable_layout(&layout));
            assert_eq!(history.head.undo.len(), undo_count);
            assert_eq!(history.head.redo.len(), 1);
            let next = manager.layout_revision(&id, history.target(true).unwrap()).await.unwrap();
            assert!(history.navigate(true, next));
            assert_eq!(history.layout(), &layer_ui::durable_layout(&expected));
            assert!(history.head.redo.is_empty());
            manager.close().await.unwrap();
        });
        drop(manager);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn conflicting_saved_phone_grid_is_discarded_across_current_baseline_and_undo_reads() {
    let base = WorkspacePreset::Illustrator.layout(Platform::Gtk);
    let desktop_id = base.panels.iter().flat_map(|p| p.tiles()).next().unwrap().id;
    let base_json = serde_json::to_value(&base).unwrap();
    let next_id = base_json["next_tile_id"].as_u64().unwrap();

    let mut second = base.clone();
    second.header.size = layer_ui::HeaderSize::Large;
    let mut history = LayoutHistory::new(&base);
    let undo_id = history.current.clone();
    let current_id = "r1".to_string();
    history.revisions.insert(
        current_id.clone(),
        layer_ui::LayoutRevision {
            id: current_id.clone(),
            layout: second,
            description: layer_ui::LayoutChange::Automatic,
            timestamp_ms: 200,
        },
    );
    history.undo.push(undo_id.clone());
    history.current = current_id.clone();
    history.generation += 1;

    let entity = Entity::workspace(
        "Paint",
        history,
        WorkspaceWorkingState::default(),
        base.clone(),
        100,
    );
    let mut raw = serde_json::to_value(&entity.content).unwrap();
    raw["baseline"]["phone_grid"] = serde_json::json!({
        "tiles": [{ "id": desktop_id, "kind": "menu" }],
        "tool_settings_bar": true
    });
    raw["history"]["revisions"][&current_id]["layout"]["phone_grid"] = serde_json::json!({
        "tiles": [{ "id": next_id, "kind": "menu" }],
        "tool_settings_bar": true
    });
    raw["history"]["revisions"][&undo_id]["layout"]["phone_grid"] = serde_json::json!({
        "tiles": [{ "id": desktop_id, "kind": "menu" }],
        "tool_settings_bar": false
    });
    let encoded = serde_json::to_string(&raw).unwrap();
    let ws = stored_workspace::StoredWorkspace::parse(&encoded).unwrap();
    let (head, baseline) = ws.head(&mut |_| Err(StoreError::invalid("no component"))).unwrap();
    assert!(baseline.phone_grid.is_none());
    assert!(head.layout().phone_grid.is_none());
    assert!(ws.phone_grid(&mut |_| Err(StoreError::invalid("no component"))).is_none());
    assert_eq!(serde_json::to_value(&baseline).unwrap()["next_tile_id"].as_u64(), Some(next_id));
    assert_eq!(serde_json::to_value(head.layout()).unwrap()["next_tile_id"].as_u64(), Some(next_id));
    baseline.validate().unwrap();
    head.layout().validate().unwrap();

    let mut undo_rev = ws.revision(&undo_id, &mut |_| Err(StoreError::invalid("no component"))).unwrap();
    model::admit_revision(&mut undo_rev).unwrap();
    assert!(undo_rev.layout.phone_grid.is_none());
    assert_eq!(serde_json::to_value(&undo_rev.layout).unwrap()["next_tile_id"].as_u64(), Some(next_id));
    undo_rev.layout.validate().unwrap();
    let (complete_history, complete_baseline) = ws.complete(|_| Err(StoreError::invalid("no component"))).unwrap();
    assert!(complete_baseline.phone_grid.is_none());
    assert!(complete_history.layout().phone_grid.is_none());
    assert!(complete_history.revisions[&undo_id].layout.phone_grid.is_none());
    base.validate().unwrap();
}
