mod phone_restore_tests {
    use super::*;

    fn allocator(layout: &DockLayout) -> u32 {
        serde_json::to_value(layout).unwrap()["next_tile_id"].as_u64().unwrap() as u32
    }

    fn with_allocator(layout: &DockLayout, next: u32) -> DockLayout {
        let mut saved = serde_json::to_value(layout).unwrap();
        saved["next_tile_id"] = next.into();
        serde_json::from_value(saved).unwrap()
    }

    fn desktop(layout: &DockLayout) -> serde_json::Value {
        let mut saved = serde_json::to_value(layout).unwrap();
        saved.as_object_mut().unwrap().remove("phone");
        saved.as_object_mut().unwrap().remove("phone_grid");
        saved.as_object_mut().unwrap().remove("next_tile_id");
        saved
    }

    fn colliding_phone_grid_pair() -> (DockLayout, DockLayout, u32) {
        let mut starting = WorkspacePreset::Painter.layout(Platform::Gtk);
        starting.set_phone_tool_settings_bar(WorkspacePreset::Painter, true).unwrap();
        let colliding_id = starting.phone_grid.as_ref().unwrap().tiles[0].id;
        let mut current = WorkspacePreset::Painter.layout(Platform::Gtk);
        current = with_allocator(&current, colliding_id);
        current.validate().unwrap();
        current.insert_tools(Panel::Toolbar, None, &[ToolbarControl::Color]).unwrap();
        assert_eq!(current.panel(Panel::Toolbar).unwrap().tiles().last().unwrap().id, colliding_id);
        current.insert_phone_tools(
            WorkspacePreset::Painter,
            None,
            &[ToolbarControl::Command { command: CommandId::Select }],
        ).unwrap();
        current.validate().unwrap();
        (current, starting, colliding_id)
    }

    #[test]
    fn phone_restore_remaps_colliding_phone_grid_ids_and_preserves_desktop() {
        let (mut current, starting, colliding_id) = colliding_phone_grid_pair();
        current.header.size = HeaderSize::Large;
        current.bands[0].extent += 19.;
        let before = current.clone();
        assert!(current.starting_layout_available(&starting, true));
        let restored = current.starting_layout_candidate(&starting, true).unwrap();
        restored.validate().unwrap();
        assert_eq!(desktop(&restored), desktop(&current));
        assert_eq!(restored.panels, current.panels);
        let restored_grid = restored.phone_grid.as_ref().unwrap();
        let starting_grid = starting.phone_grid.as_ref().unwrap();
        assert_eq!(restored_grid.tool_settings_bar, starting_grid.tool_settings_bar);
        assert_eq!(restored_grid.tiles.len(), starting_grid.tiles.len());
        for (actual, original) in restored_grid.tiles.iter().zip(&starting_grid.tiles) {
            assert_eq!(actual.kind, original.kind);
            if original.id == colliding_id {
                assert!(actual.id >= allocator(&current));
            } else {
                assert_eq!(actual.id, original.id);
            }
        }
        assert!(!restored.starting_layout_available(&starting, true));
        assert_eq!(current, before);
    }

    #[test]
    fn phone_restore_desktop_keeps_starting_ids_and_remaps_only_retained_phone_collisions() {
        let (mut current, mut starting, _) = colliding_phone_grid_pair();
        current.header.size = HeaderSize::Large;
        current.bands[0].extent += 19.;
        let current_last_id = current.phone_grid.as_ref().unwrap().tiles.last().unwrap().id;
        starting = with_allocator(&starting, current_last_id);
        starting.insert_tools(Panel::Toolbar, None, &[ToolbarControl::Command { command: CommandId::Undo }]).unwrap();
        let collision = starting.panel(Panel::Toolbar).unwrap().tiles().last().unwrap().id;
        assert_eq!(collision, current_last_id);
        current = with_allocator(&current, 701);
        let released = |first: u32| serde_json::json!([{"id": first, "control": {"kind": "color"}}, {"id": 700, "control": {"kind": "command", "command": "undo"}}]);
        current.phone = Some(released(collision));
        assert!(current.starting_layout_available(&starting, false));
        let restored = current.starting_layout_candidate(&starting, false).unwrap();
        restored.validate().unwrap();
        assert_eq!(desktop(&restored), desktop(&starting));
        assert_eq!(restored.panels, starting.panels);
        let moved = restored.phone.as_ref().unwrap()[0]["id"].as_u64().unwrap() as u32;
        assert!(moved >= allocator(&current) && moved < allocator(&restored), "1.1.3 rejects a layout whose phone and desktop tools share an ID");
        assert_eq!(restored.phone, Some(released(moved)));
        let restored_grid = restored.phone_grid.as_ref().unwrap();
        let current_grid = current.phone_grid.as_ref().unwrap();
        assert_eq!(restored_grid.tool_settings_bar, current_grid.tool_settings_bar);
        for (actual, original) in restored_grid.tiles.iter().zip(&current_grid.tiles) {
            assert_eq!(actual.kind, original.kind);
            if original.id == collision {
                assert!(actual.id >= allocator(&current));
            } else {
                assert_eq!(actual.id, original.id);
            }
        }
        assert!(!restored.starting_layout_available(&starting, false));
        assert_eq!(restored.starting_layout_candidate(&starting, false).unwrap(), restored);
    }

    #[test]
    fn phone_restore_allocator_preserves_both_high_water_marks() {
        for phone in [false, true] {
            let (current, starting, _) = colliding_phone_grid_pair();
            let current = with_allocator(&current, 500);
            let starting = with_allocator(&starting, 900);
            let mut restored = current.starting_layout_candidate(&starting, phone).unwrap();
            assert!(allocator(&restored) >= 900);
            restored.insert_tools(Panel::Toolbar, None, &[ToolbarControl::Color]).unwrap();
            let desktop_id = restored.panel(Panel::Toolbar).unwrap().tiles().last().unwrap().id;
            restored.insert_phone_tools(
                WorkspacePreset::Painter,
                None,
                &[ToolbarControl::Command { command: CommandId::Select }],
            ).unwrap();
            let phone_id = restored.phone_grid.as_ref().unwrap().tiles.last().unwrap().id;
            assert!(desktop_id >= 900 && phone_id > desktop_id);
            assert!(allocator(&restored) > phone_id);
            restored.validate().unwrap();
            assert_eq!(allocator(&current), 500);
            assert_eq!(allocator(&starting), 900);
        }
    }

    #[test]
    fn phone_restore_unmaterialized_phone_grid_restores_to_none_and_preserves_legacy_phone() {
        let starting = WorkspacePreset::Painter.layout(Platform::Gtk);
        assert!(starting.phone_grid.is_none());
        let mut current = starting.clone();
        let raw_legacy = serde_json::json!([{"id": 99, "control": {"kind": "color"}}]);
        current.phone = Some(raw_legacy.clone());
        current.header.size = HeaderSize::Large;
        current.set_phone_tool_settings_bar(WorkspacePreset::Painter, true).unwrap();
        assert!(current.starting_layout_available(&starting, true));
        let restored = current.starting_layout_candidate(&starting, true).unwrap();
        assert_eq!(restored.phone_grid, None);
        assert_eq!(restored.phone, Some(raw_legacy.clone()));
        assert_eq!(desktop(&restored), desktop(&current));
        restored.validate().unwrap();
        let reloaded: DockLayout = serde_json::from_str(&serde_json::to_string(&restored).unwrap()).unwrap();
        assert_eq!(reloaded.phone_grid, None);
        assert_eq!(reloaded.phone, Some(raw_legacy));
        assert!(!reloaded.starting_layout_available(&starting, true));
    }

    #[test]
    fn phone_restore_availability_ignores_phone_ids_and_allocator_only_changes() {
        let mut starting = WorkspacePreset::Painter.layout(Platform::Gtk);
        starting.set_phone_tool_settings_bar(WorkspacePreset::Painter, true).unwrap();
        let mut current = WorkspacePreset::Painter.layout(Platform::Gtk);
        current = with_allocator(&current, 400);
        current.set_phone_tool_settings_bar(WorkspacePreset::Painter, true).unwrap();
        assert!(!current.starting_layout_available(&starting, true));
        let mut s = phone_session([412, 891]);
        s.mutate_session(|m| m.workspace.layout = current).unwrap();
        s.configure_workspace_manager(ManagedWorkspace {
            id: "legacy-sketch".into(),
            name: "Legacy Sketch".into(),
            baseline: starting.clone(),
            switcher: Vec::new(),
            switcher_phone_grids: Default::default(),
            choices: Vec::new(),
        }).unwrap();
        assert!(!s.command(CommandId::ResetLayout).enabled);
        let first = s.state.effective_phone_grid().tiles[0].id;
        s.try_mutate_session(|m| m.workspace.layout.remove_phone_tool(WorkspacePreset::Painter, first)).unwrap();
        assert!(s.command(CommandId::ResetLayout).enabled);
        let candidate = s.state.workspace.layout.starting_layout_candidate(&starting, true).unwrap();
        s.mutate_session(|m| m.workspace.layout = candidate).unwrap();
        assert!(!s.command(CommandId::ResetLayout).enabled);
    }

    #[test]
    fn phone_remove_and_move_each_record_one_exact_layout_history_step() {
        for moving in [false, true] {
            let mut s = phone_session([412, 891]);
            let original = s.state.workspace.layout.clone();
            assert!(original.phone_grid.is_none());
            let tile = s.state.effective_phone_grid().tiles[0].id;
            let action = if moving {
                PhoneAction::MoveTool { tile, before: None, adoption_serial: None }
            } else {
                PhoneAction::RemoveTool { tile, adoption_serial: None }
            };
            s.dispatch(UiAction::Phone { action }).unwrap();
            let edited = s.state.workspace.layout.clone();
            assert_ne!(edited, original);
            assert!(edited.phone_grid.is_some());
            s.dispatch(UiAction::Invoke { command: CommandId::UndoWorkspace }).unwrap();
            assert_eq!(s.state.workspace.layout, original);
            assert!(!s.workspace_history.can_undo());
            s.dispatch(UiAction::Invoke { command: CommandId::RedoWorkspace }).unwrap();
            assert_eq!(s.state.workspace.layout, edited);
            assert!(!s.workspace_history.can_redo());
        }
    }

    #[test]
    fn keep_canvas_upright_defaults_lenient_decode_restore_undo_redo_and_paint_columns() {
        for platform in Platform::ALL {
            assert!(!WorkspacePreset::Painter.layout(platform).keep_canvas_upright(), "{platform:?} Painter");
            assert!(WorkspacePreset::Illustrator.layout(platform).keep_canvas_upright(), "{platform:?} Illustrator");
            assert!(WorkspacePreset::Photographer.layout(platform).keep_canvas_upright(), "{platform:?} Photographer");
        }

        let mut none_layout = WorkspacePreset::Illustrator.layout(Platform::Android);
        none_layout.keep_canvas_upright = None;
        assert!(!none_layout.keep_canvas_upright(), "unresolved None means false");
        let serialized = serde_json::to_value(&none_layout).unwrap();
        assert!(serialized.get("keep_canvas_upright").is_none(), "None is omitted when serializing");

        let mut explicit_false = WorkspacePreset::Illustrator.layout(Platform::Android);
        explicit_false.keep_canvas_upright = Some(false);
        explicit_false.resolve_settings_defaults(WorkspacePreset::Illustrator);
        assert_eq!(explicit_false.keep_canvas_upright, Some(false), "explicit false on Paint wins");
        let round_trip: DockLayout = serde_json::from_str(&serde_json::to_string(&explicit_false).unwrap()).unwrap();
        assert_eq!(round_trip.keep_canvas_upright, Some(false));

        let mut bad = serde_json::to_value(WorkspacePreset::Illustrator.layout(Platform::Android)).unwrap();
        bad["keep_canvas_upright"] = serde_json::json!("sideways");
        let mut decoded: DockLayout = serde_json::from_value(bad).expect("unreadable keep_canvas_upright decodes leniently");
        assert_eq!(decoded.keep_canvas_upright, None);
        decoded.resolve_settings_defaults(WorkspacePreset::Illustrator);
        assert_eq!(decoded.keep_canvas_upright, Some(true));

        let mut paint_false = WorkspacePreset::Illustrator.layout(Platform::Android);
        paint_false.keep_canvas_upright = Some(false);
        paint_false.open_default_columns(Platform::Android);
        assert!(
            paint_false.column_stacks.iter().any(|stack| stack.open_column.is_some()),
            "keep_canvas_upright must not affect Paint's open_default_columns",
        );

        let starting = WorkspacePreset::Illustrator.layout(Platform::Android);
        for phone in [false, true] {
            let mut current = starting.clone();
            current.keep_canvas_upright = Some(false);
            assert!(current.starting_layout_available(&starting, phone), "phone={phone}: offered when only keep_canvas_upright differs");
            let restored = current.starting_layout_candidate(&starting, phone).unwrap();
            assert_eq!(restored.keep_canvas_upright, Some(true), "phone={phone}: restores keep_canvas_upright");
            assert!(!restored.starting_layout_available(&starting, phone), "phone={phone}: nothing left to restore");
        }

        let mut s = phone_session_for(Platform::Android, WorkspacePreset::Illustrator, [1000, 1400]);
        assert!(s.command(CommandId::KeepCanvasUpright).selected);
        let cam_before = s.state.camera.clone();
        invoke(&mut s, CommandId::KeepCanvasUpright);
        assert!(!s.command(CommandId::KeepCanvasUpright).selected);
        assert_eq!(s.state.workspace.layout.keep_canvas_upright, Some(false));
        assert_eq!(s.state.camera, cam_before);
        let latest = s.workspace_history.snapshot().capture(&s.state.workspace).head.current.description;
        assert_eq!(latest, crate::LayoutChange::KeepCanvasUpright);
        assert_eq!(latest.display(s.localization()), "Changed how the canvas turns");

        invoke(&mut s, CommandId::UndoWorkspace);
        assert!(s.command(CommandId::KeepCanvasUpright).selected);
        assert_eq!(s.state.workspace.layout.keep_canvas_upright, Some(true));
        assert_eq!(s.state.camera, cam_before);

        invoke(&mut s, CommandId::RedoWorkspace);
        assert!(!s.command(CommandId::KeepCanvasUpright).selected);
        assert_eq!(s.state.workspace.layout.keep_canvas_upright, Some(false));
        assert_eq!(s.state.camera, cam_before);
    }
}
