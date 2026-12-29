fn search_action(s: &mut UiSession<Recorder>, action: CommandSearchAction) {
    s.dispatch(UiAction::CommandSearch { action }).unwrap();
}

#[test]
fn search_finds_the_move_tool_by_both_names_its_group_and_its_former_name() {
    let mut s = session(Platform::Gtk);
    for on_vector_layer in [false, true] {
        if on_vector_layer { layer(&mut s, LayerAction::NewVector); }
        for query in ["move", "object", "operation", "select paths"] {
            invoke(&mut s, CommandId::SearchCommands);
            search_action(&mut s, CommandSearchAction::Query { text: query.into() });
            assert!(s.state.command_search.as_ref().unwrap().results.iter().any(|found| found.id == "command.move"), "{query}, vector layer: {on_vector_layer}");
            search_action(&mut s, CommandSearchAction::Close);
        }
    }
    for language in UiLanguage::ALL {
        let words = |id| crate::search::normalize(&Localizer::shared(language).text(id));
        for name in [MessageId::TOOL_OPERATION_MOVE, MessageId::TOOL_OPERATION_OBJECT, MessageId::COMMAND_MOVE] {
            assert!(words(MessageId::COMMANDS_ALIAS_MOVE).contains(&words(name)), "{language:?}: {}", words(name));
        }
    }
}

#[test]
fn save_as_reads_save_a_copy_in_the_file_menu_and_search_while_the_drawing_is_in_the_gallery() {
    let labels = |s: &mut UiSession<Recorder>| {
        let menu = s.application_menu(ApplicationMenu::File).sections.into_iter().flatten()
            .find(|item| item.action == Some(UiAction::Invoke { command: CommandId::SaveDocumentAs })).unwrap().label;
        invoke(s, CommandId::SearchCommands);
        search_action(s, CommandSearchAction::Query { text: menu.clone() });
        let search = s.state.command_search.as_ref().unwrap().results.iter()
            .find(|d| d.id == "command.save_document_as").unwrap().label.clone();
        search_action(s, CommandSearchAction::Close);
        [menu, search]
    };
    let mut s = session(Platform::Gtk);
    s.set_document_origin(DocumentOrigin::External).unwrap();
    assert_eq!(labels(&mut s), ["Save As…"; 2]);
    for origin in [DocumentOrigin::GalleryPending, DocumentOrigin::Gallery {
        folder: crate::gallery::FolderId::primary(),
        entry: crate::gallery::GalleryEntryId::new("Study.capy").unwrap(),
    }] {
        s.set_document_origin(origin).unwrap();
        assert_eq!(labels(&mut s), ["Save a Copy…"; 2]);
    }
    s.set_document_origin(DocumentOrigin::External).unwrap();
    assert_eq!(labels(&mut s), ["Save As…"; 2]);
}

#[test]
fn command_search_keyboard_search_preserves_results_and_enter_executes() {
    let mut s = session(Platform::Gtk);
    let layers = s.engine.document().scene().order().len();
    invoke(&mut s, CommandId::SearchCommands);
    search_action(&mut s, serde_json::from_value(serde_json::json!({"type":"search", "text":"new layer"})).unwrap());
    let view = s.state.command_search.as_ref().unwrap();
    assert_eq!(view.query, "new layer");
    assert_eq!(view.target().unwrap().id, "command.add_layer");
    assert_eq!(s.engine.document().scene().order().len(), layers);
    search_action(&mut s, CommandSearchAction::Commit { text: "new layer".into() });
    assert!(s.state.command_search.is_none());
    assert_eq!(s.engine.document().scene().order().len(), layers + 1);
}

#[test]
fn command_search_keyboard_search_commits_parameter_text() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::SearchCommands);
    search_action(&mut s, CommandSearchAction::Commit { text: "brush size".into() });
    assert!(s.state.command_search.as_ref().unwrap().parameter.is_some());
    search_action(&mut s, serde_json::from_value(serde_json::json!({"type":"search", "text":"24"})).unwrap());
    assert!(s.state.command_search.is_none());
    assert_eq!(s.state.brush.diameter, 24.);
}

#[test]
fn command_catalog_covers_live_commands_and_keeps_legacy_bindings() {
    let mut s = session(Platform::Gtk);
    let catalog = s.command_catalog();
    let ids: std::collections::BTreeSet<_> = catalog.iter().map(|d| &d.id).collect();
    assert_eq!(ids.len(), catalog.len());
    for command in CommandId::ALL {
        let wire = serde_json::to_value(command).unwrap();
        let id = format!("command.{}", wire.as_str().unwrap());
        if s.proof_panel_command(command) {
            assert!(!ids.iter().any(|v| **v == id), "the Proof panel owns {command:?}");
        } else if command.available_on(Platform::Gtk) {
            let d = catalog.iter().find(|d| d.id == id).unwrap();
            assert_eq!(d.enabled, s.command(command).enabled, "{command:?}");
            assert_eq!(d.disabled_reason.is_some(), !d.enabled);
        } else {
            assert!(!ids.iter().any(|v| **v == id), "retired {command:?}");
        }
    }
    assert!(s.execute_catalog_command("canvas.pan", None).is_err());
    assert!(s.execute_catalog_command("complete_request", None).is_err());
}

#[test]
fn command_search_ranking_disabled_reasons_parameters_and_recents() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::SearchCommands);
    search_action(
        &mut s,
        CommandSearchAction::Query {
            text: "undo".into(),
        },
    );
    let undo = &s.state.command_search.as_ref().unwrap().results[0];
    assert_eq!(undo.id, "command.undo");
    assert_eq!(undo.disabled_reason.as_deref(), Some("Nothing to undo"));
    assert_eq!(s.state.command_search.as_ref().unwrap().detail, "Nothing to undo");
    search_action(
        &mut s,
        CommandSearchAction::Execute {
            id: "command.undo".into(),
            value: None,
        },
    );
    let view = s.state.command_search.as_ref().unwrap();
    assert_eq!(Some(&view.detail), view.error.as_ref());
    search_action(
        &mut s,
        CommandSearchAction::Query {
            text: "fit cnvs".into(),
        },
    );
    assert_eq!(
        s.state.command_search.as_ref().unwrap().results[0].id,
        "command.fit_canvas"
    );
    search_action(
        &mut s,
        CommandSearchAction::Query {
            text: "brush size".into(),
        },
    );
    assert_eq!(
        s.state.command_search.as_ref().unwrap().results[0].id,
        "tool_setting.size"
    );
    let view = s.state.command_search.as_ref().unwrap();
    assert!(view.results[0].description.ends_with("Range 0.5–10000 px"));
    assert!(view.detail.is_empty());
    search_action(
        &mut s,
        CommandSearchAction::Execute {
            id: "tool_setting.size".into(),
            value: None,
        },
    );
    let view = s.state.command_search.as_ref().unwrap();
    assert_eq!(view.detail, view.parameter.as_ref().unwrap().description);
    search_action(
        &mut s,
        CommandSearchAction::Query {
            text: "late native text".into(),
        },
    );
    assert!(s.state.command_search.as_ref().unwrap().parameter.is_some());
    let before = s.state.brush.diameter;
    search_action(
        &mut s,
        CommandSearchAction::Execute {
            id: "tool_setting.size".into(),
            value: Some("oops".into()),
        },
    );
    assert_eq!(s.state.brush.diameter, before);
    let view = s.state.command_search.as_ref().unwrap();
    assert!(view.error.is_some());
    assert_eq!(Some(&view.detail), view.error.as_ref());
    search_action(&mut s, CommandSearchAction::Back);
    assert_eq!(s.state.command_search.as_ref().unwrap().query, "brush size");
    search_action(
        &mut s,
        CommandSearchAction::Execute {
            id: "tool_setting.size".into(),
            value: Some("12 * 2".into()),
        },
    );
    assert_eq!(s.state.brush.diameter, 24.);
    assert!(s.state.command_search.is_none());
    invoke(&mut s, CommandId::SearchCommands);
    assert!(s.state.command_search.as_ref().unwrap().query.is_empty());
    assert_eq!(
        s.state.command_search.as_ref().unwrap().results[0].id,
        "tool_setting.size"
    );
    assert!(
        s.state.command_search.as_ref().unwrap().results[0]
            .description
            .contains("Current 24 px")
    );
    search_action(&mut s, CommandSearchAction::Back);
    assert!(s.state.command_search.is_none());
}

#[test]
fn catalog_invocation_rechecks_current_layer_and_preserves_history() {
    let mut s = session(Platform::Gtk);
    let clear = s
        .command_catalog()
        .into_iter()
        .find(|d| d.id == "command.clear_layer")
        .unwrap();
    invoke(&mut s, CommandId::SearchCommands);
    search_action(
        &mut s,
        CommandSearchAction::Query {
            text: "clear layer".into(),
        },
    );
    let active = s.engine.document().working.occurrence.unwrap();
    layer(&mut s, LayerAction::Lock { id: occurrence_token(active), value: true, });
    assert!(s.execute_catalog_command(&clear.id, None).is_err());
    search_action(&mut s, CommandSearchAction::Close);
    layer(&mut s, LayerAction::Lock { id: occurrence_token(active), value: false, });
    let before = s.engine.document().scene().order().len();
    s.execute_catalog_command("command.add_layer", None)
        .unwrap();
    assert_eq!(s.engine.document().scene().order().len(), before + 1);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().order().len(), before);
    invoke(&mut s, CommandId::SearchCommands);
    s.state.document_file.epoch += 1;
    assert!(
        s.dispatch(UiAction::CommandSearch {
            action: CommandSearchAction::Execute {
                id: "command.fit_canvas".into(),
                value: None
            }
        })
        .is_err()
    );
    search_action(&mut s, CommandSearchAction::Close);
    let revision = s.state.revision;
    for action in [
        CommandSearchAction::Query { text: "late".into() },
        CommandSearchAction::Execute { id: "command.fit_canvas".into(), value: None },
    ] {
        assert_eq!(s.dispatch(UiAction::CommandSearch { action }).unwrap().regions, 0, "late actions after closing are ignored");
    }
    assert!(s.state.command_search.is_none());
    assert_eq!(s.state.revision, revision);
}

#[test]
fn command_search_does_not_rebuild_workspace_models() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::SearchCommands);
    let revision = s.workspace_model_revision();
    for text in ["brush", "undo", "fit cnvs", "select color", "zzzzzz"] {
        search_action(&mut s, CommandSearchAction::Query { text: text.into() });
        assert_eq!(s.workspace_model_revision(), revision);
    }
}

#[test]
fn command_submit_uses_latest_text_and_freezes_palette_history_focus() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::SearchCommands);
    search_action(
        &mut s,
        CommandSearchAction::Query {
            text: "eraser".into(),
        },
    );
    search_action(
        &mut s,
        CommandSearchAction::Commit {
            text: "pencil".into(),
        },
    );
    assert_eq!(s.state.brush.tool, Tool::Pencil);
    assert!(s.state.command_search.is_none());
    let palette = s.state.color_library.active_palette().id;
    for (name, color) in [
        ("Catalog One", layer_core::color::RgbColor::BLACK),
        ("Catalog Two", layer_core::color::RgbColor::WHITE),
    ] {
        s.dispatch(UiAction::Color {
            action: ColorAction::Library {
                action: ColorLibraryAction::Store {
                    palette,
                    name: name.into(),
                    color,
                },
            },
        })
        .unwrap();
    }
    let before: Vec<_> = s
        .state
        .color_library
        .active_palette()
        .swatches
        .iter()
        .map(|s| s.id)
        .collect();
    s.dispatch(UiAction::Color {
        action: ColorAction::Library {
            action: ColorLibraryAction::Reorder {
                palette,
                id: *before.last().unwrap(),
                before: Some(before[0]),
            },
        },
    })
    .unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let layers = s.engine.document().scene().order().len();
    s.set_command_focus(CommandFocus::Palette);
    invoke(&mut s, CommandId::SearchCommands);
    s.set_command_focus(CommandFocus::Canvas); // The search entry taking focus cannot retarget history.
    search_action(
        &mut s,
        CommandSearchAction::Commit {
            text: "undo".into(),
        },
    );
    assert_eq!(s.engine.document().scene().order().len(), layers);
    assert_eq!(
        s.state
            .color_library
            .active_palette()
            .swatches
            .iter()
            .map(|s| s.id)
            .collect::<Vec<_>>(),
        before
    );
}

#[test]
fn command_opener_works_from_text_focus_without_stealing_plain_typing() {
    let mut s = session(Platform::Gtk);
    assert!(!key(&mut s, "p", true, false, true).handled);
    key(&mut s, "p", false, false, true);
    assert!(key(&mut s, "k", true, true, true).handled);
    assert!(s.state.command_search.is_some());
    let undo = s
        .command_catalog()
        .into_iter()
        .find(|d| d.id == "command.undo")
        .unwrap();
    assert!(!undo.enabled, "text focus must not silently undo artwork");
    // A popup may own the opener's release; closing cannot leave repeat stuck.
    search_action(&mut s, CommandSearchAction::Close);
    assert!(key(&mut s, "k", true, true, true).handled);
    assert!(s.state.command_search.is_some());
}

#[test]
fn active_layer_command_ids_resolve_new_targets_and_toggle_values() {
    let mut s = session(Platform::Gtk);
    let first = s.engine.document().working.occurrence.unwrap();
    let lock = s
        .command_catalog()
        .into_iter()
        .find(|d| d.id.contains("\"op\":\"lock\""))
        .unwrap()
        .id;
    invoke(&mut s, CommandId::AddLayer);
    let second = s.engine.document().working.occurrence.unwrap();
    s.execute_catalog_command(&lock, None).unwrap();
    assert!(!s.engine.document().is_locked(first));
    assert!(s.engine.document().is_locked(second));
    s.execute_catalog_command(&lock, None).unwrap();
    assert!(!s.engine.document().is_locked(second));
}

#[test]
fn command_search_top_is_a_fifth_of_the_workspace_within_bounds() {
    let style = COMMAND_SEARCH_STYLE;
    assert_eq!(style.top(100.), 48.);
    assert_eq!(style.top(600.), 120.);
    assert_eq!(style.top(2160.), 192.);
}

#[test]
fn catalog_reaches_tool_variants_layer_properties_workspaces_and_paint_slots() {
    let mut s = session(Platform::Gtk);
    let find = |s: &UiSession<Recorder>, label: &str| {
        s.command_catalog()
            .into_iter()
            .find(|d| d.label == label)
            .unwrap_or_else(|| panic!("{label} is cataloged"))
    };
    let execute = |s: &mut UiSession<Recorder>, id: &str, value: Option<&str>| {
        s.execute_catalog_command(id, value.map(Into::into)).unwrap();
    };
    let radial = find(&s, "Ruler › Radial");
    assert!(!radial.selected);
    execute(&mut s, &radial.id, None);
    assert_eq!(
        s.layer_interaction.tool,
        LayerCanvasTool::Ruler { kind: RulerKind::Radial }
    );
    assert!(find(&s, "Ruler › Radial").selected);
    assert!(!find(&s, "Ruler › Straight").selected);

    let id = find(&s, "Watercolor brushes").id;
    execute(&mut s, &id, None);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
    assert_eq!(crate::tools::group(s.state.brush.preset), ToolGroup::Watercolor);

    assert!(s.command_catalog().iter().all(|d| !d.label.starts_with("Sample size ›")));
    invoke(&mut s, CommandId::Eyedropper);
    let id = find(&s, "Sample size › 5 px circle").id;
    execute(&mut s, &id, None);
    assert_eq!(s.state.color_picker.sample_width, 5);

    invoke(&mut s, CommandId::AddLayer);
    let layer = s.engine.document().working.occurrence.unwrap();
    let opacity = find(&s, "Layer opacity…");
    assert_eq!(opacity.id, "layer_property.opacity");
    assert!(opacity.description.ends_with("Current 100 % · Range 0–100 %"), "{}", opacity.description);
    execute(&mut s, &opacity.id, Some("40"));
    let properties = |s: &UiSession<Recorder>| s.engine.document().scene().occurrence(layer).unwrap().clone();
    assert!((s.engine.document().scene().occurrence(layer).unwrap().opacity - 0.4).abs() < 1e-4);
    let blend = |s: &UiSession<Recorder>, label: &str| {
        s.command_catalog()
            .into_iter()
            .find(|d| d.label == label && d.location == "Layer › Blend Mode")
            .unwrap_or_else(|| panic!("{label} is cataloged"))
    };
    assert!(s.command_catalog().iter().all(|d| !d.label.starts_with("Layer blend mode")));
    let id = blend(&s, "Multiply").id;
    assert!(id.contains(r#""op":"blend""#) && !id.contains(r#""id""#), "{id}");
    execute(&mut s, &id, None);
    assert_eq!(properties(&s).blend, layer_core::LayerBlend::Multiply);
    assert!(blend(&s, "Multiply").selected);
    assert!(!blend(&s, "Normal").selected);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(properties(&s).blend, layer_core::LayerBlend::Normal);
    assert!((s.engine.document().scene().occurrence(layer).unwrap().opacity - 0.4).abs() < 1e-4);

    let id = find(&s, "Background color").id;
    execute(&mut s, &id, None);
    assert_eq!(s.state.colors.slot, ColorSlot::Background);

    s.configure_workspace_manager(ManagedWorkspace {
        id: "w0".into(),
        name: "Workspace 0".into(),
        baseline: durable_layout(&s.state.workspace.layout),
        switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: (0..8)
            .map(|i| WorkspaceChoice { id: format!("w{i}"), name: format!("Workspace {i}") })
            .collect(),
    })
    .unwrap();
    let catalog = s.command_catalog();
    for i in 0..8 {
        let choice = catalog.iter().find(|d| d.label == format!("Workspace {i}")).unwrap();
        assert_eq!(choice.selected, i == 0);
    }
    assert_eq!(catalog.iter().filter(|d| d.label == "Restore Starting Layout…").count(), 1);
}

#[test]
fn equivalent_menu_actions_share_command_identities_and_explain_unavailability() {
    let mut s = session(Platform::Gtk);
    let catalog = s.command_catalog();
    let active = occurrence_token(s.engine.document().working.occurrence.unwrap());
    for action in [
        LayerAction::Clear { id: active },
        LayerAction::Delete { id: active },
    ] {
        let id = command_catalog::identity(&UiAction::Layer { action });
        assert!(!catalog.iter().any(|d| d.id == id), "{id} is the command entry");
    }
    let labels: Vec<_> = catalog.iter().map(|d| d.label.to_lowercase()).collect();
    assert!(!labels.iter().any(|l| l.ends_with("panel panel") || l.ends_with("toolbar panel")));
    let unique: std::collections::BTreeSet<_> = labels.iter().collect();
    let repeated: Vec<_> = labels.iter().filter(|l| labels.iter().filter(|m| m == l).count() > 1).collect();
    assert_eq!(unique.len(), labels.len(), "every search result name is distinct: {repeated:?}");
    for label in ["Pencil", "Pencil brush", "Pencil filter", "Eraser", "Eraser brush"] {
        assert!(catalog.iter().any(|d| d.label == label), "{label}");
    }
    let reason = |s: &UiSession<Recorder>, id: &str| {
        s.command_catalog()
            .into_iter()
            .find(|d| d.id == id)
            .and_then(|d| d.disabled_reason)
            .unwrap_or_default()
    };
    assert_eq!(reason(&s, "command.undo_workspace"), "No workspace change to undo");
    assert_eq!(reason(&s, "command.return_to_artwork"), "Edit a selection mask first");
    assert_eq!(
        reason(&s, &command_catalog::identity(&UiAction::Layer { action: LayerAction::PasteMask { id: active } })),
        "Copy a layer mask first"
    );
    while s.command(CommandId::ZoomIn).enabled {
        invoke(&mut s, CommandId::ZoomIn);
    }
    assert_eq!(reason(&s, "command.zoom_in"), "Already at the maximum zoom");
    layer(&mut s, LayerAction::Lock { id: active, value: true });
    assert_eq!(reason(&s, "command.clear_layer"), "The active layer is locked");
    let generic = "Unavailable in the current tool or edit target";
    let unexplained: Vec<_> = s
        .command_catalog()
        .into_iter()
        .filter(|d| !d.enabled && d.disabled_reason.as_deref().is_none_or(str::is_empty))
        .map(|d| d.id)
        .collect();
    assert!(unexplained.is_empty(), "{unexplained:?}");
    assert!(s.command_catalog().iter().filter(|d| d.disabled_reason.as_deref() == Some(generic)).count() < 3);
}

#[test]
fn refresh_commands_preserves_unchanged_availability_in_each_edit_state() {
    let mut s = filled_selection_session();
    let unchanged = |s: &mut UiSession<Recorder>| {
        s.refresh_commands();
        assert!(!s.refresh_commands());
    };
    unchanged(&mut s);
    invoke(&mut s, CommandId::ScaleRotate);
    unchanged(&mut s);
    invoke(&mut s, CommandId::CancelTransform);
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.frame(2, 2).unwrap();
    assert!(s.require_idle().is_err());
    unchanged(&mut s);
}

fn assert_published_reasons(s: &mut UiSession<Recorder>, state: &str) {
    s.refresh_commands();
    for (published, id) in s.state.commands.iter().zip(CommandId::ALL) {
        let live = s.command_disabled_reason(id);
        assert_eq!(published.disabled_reason.as_deref(), live.as_deref(), "{state}: {id:?}");
        assert_eq!(published.enabled, live.is_none(), "{state}: {id:?}");
        assert_eq!(s.command(id).disabled_reason, published.disabled_reason, "{state}: {id:?}");
    }
}

#[test]
fn published_disabled_reasons_match_command_disabled_reason() {
    let mut s = session(Platform::Android);
    assert_published_reasons(&mut s, "android");
    let mut s = filled_selection_session();
    assert_published_reasons(&mut s, "selection");
    invoke(&mut s, CommandId::ScaleRotate);
    assert_published_reasons(&mut s, "transform");
    invoke(&mut s, CommandId::CancelTransform);
    invoke(&mut s, CommandId::QuickMask);
    assert_published_reasons(&mut s, "quick mask");
    let mut s = distorted_pixel_selection();
    invoke(&mut s, CommandId::ApplyTransform);
    assert!(s.region_tools.applying_transform());
    assert_published_reasons(&mut s, "applying a distortion");
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectLayer { id: 2 }).unwrap();
    assert_published_reasons(&mut s, "paper");
    let reasons: Vec<_> = s.state.commands.iter().filter_map(|c| c.disabled_reason.as_deref()).collect();
    assert!(reasons.contains(&"Nothing to undo"));
    assert!(reasons.contains(&s.localization().text(super::notices::NO_REFERENCE_BELOW).as_ref()));
    s.dispatch(UiAction::SelectLayer { id: 1 }).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: 1, value: true } }).unwrap();
    assert_published_reasons(&mut s, "locked");
}

#[test]
fn disabled_reasons_stay_steady_during_a_canvas_contact() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let before = s.state.commands.clone();
    let undo = CommandId::ALL.iter().position(|c| *c == CommandId::Undo).unwrap();
    assert_eq!(before[undo].disabled_reason.as_deref(), Some("Nothing to undo"));
    s.pen(event(&s, 1, PenPhase::Down, 1.));
    s.pen(event(&s, 2, PenPhase::Move, 1.));
    s.frame(2, 2).unwrap();
    assert!(s.require_idle().is_err());
    assert_eq!(
        s.command_disabled_reason(CommandId::AddLayer).as_deref(),
        Some("Finish the canvas interaction first")
    );
    assert!(!s.refresh_commands(), "the contact publishes no availability change");
    for ((published, previous), id) in s.state.commands.iter().zip(&before).zip(CommandId::ALL) {
        assert_eq!(published.enabled, previous.enabled, "{id:?}");
        assert_eq!(published.disabled_reason, previous.disabled_reason, "{id:?}");
    }
    s.pen(event(&s, 3, PenPhase::Up, 1.));
    s.frame(3, 3).unwrap();
    assert!(!s.state.commands[undo].enabled);
    s.frame(62_000_000, 62_000_000).unwrap();
    assert!(s.state.commands[undo].enabled);
    assert_eq!(s.state.commands[undo].disabled_reason, None);
}

fn published_menus(s: &UiSession<Recorder>) -> serde_json::Value {
    serde_json::json!({
        "application_menus": ApplicationMenu::ALL.map(|menu| s.application_menu(menu)),
        "header": s.header_view(),
        "workspace_menu": s.workspace_menu(),
        "zoom_menu": s.zoom_menu(),
        "commands": s.state.commands,
        "layer_tools": {"add_filter": s.state.layer_tools.add_filter, "footer": s.state.layer_tools.footer},
        "layer_properties": {"add_filter": s.state.layer_properties.add_filter},
    })
}

fn changed_paths(before: &serde_json::Value, after: &serde_json::Value, path: String, changed: &mut Vec<String>) {
    use serde_json::Value;
    match (before, after) {
        (Value::Object(a), Value::Object(b)) if a.keys().eq(b.keys()) => {
            for (key, value) in a { changed_paths(value, &b[key], format!("{path}/{key}"), changed); }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (index, (old, new)) in a.iter().zip(b).enumerate() { changed_paths(old, new, format!("{path}/{index}"), changed); }
        }
        _ if before != after => changed.push(path),
        _ => {}
    }
}

fn menu_action<'a>(sections: &'a [Vec<ContextMenuItem>], action: &UiAction) -> Option<&'a ContextMenuItem> {
    sections.iter().flatten().find_map(|item| if item.action.as_ref().map(UiAction::unscoped) == Some(action.unscoped()) { Some(item) } else { menu_action(&item.sections, action) })
}

fn begin_stroke(s: &mut UiSession<Recorder>) {
    s.pen(event(s, 1, PenPhase::Down, 1.));
    s.pen(event(s, 2, PenPhase::Move, 1.));
    s.frame(2, 2).unwrap();
    assert!(s.require_idle().is_err() && s.require_workspace_idle().is_err());
}

fn managed_session(platform: Platform) -> UiSession<Recorder> {
    let mut s = session(platform);
    s.configure_workspace_manager(ManagedWorkspace {
        id: "w0".into(),
        name: "Workspace 0".into(),
        baseline: durable_layout(&s.state.workspace.layout),
        switcher: Vec::new(),
        switcher_phone_grids: Default::default(),
        choices: (0..3).map(|i| WorkspaceChoice { id: format!("w{i}"), name: format!("Workspace {i}") }).collect(),
    }).unwrap();
    s.frame(1, 1).unwrap();
    s
}

#[test]
fn a_pencil_stroke_with_late_corrections_republishes_only_the_first_undo() {
    let mut s = managed_session(Platform::Ios);
    let estimated = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
    let samples: Vec<_> = (1..=6).map(|sequence| PenEvent {
        flags: estimated,
        ..event(&s, sequence, if sequence == 1 { PenPhase::Down } else if sequence == 6 { PenPhase::Up } else { PenPhase::Move }, 0.3)
    }).collect();
    let correction = |sample: &PenEvent| PenEvent { pressure: 0.8, flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0), ..*sample };
    let lift = samples[5].timestamp_ns;
    let mut previous = published_menus(&s);
    assert!(s.state.layer_tools.add_filter.is_some() && s.state.layer_properties.add_filter.is_some());
    let mut changed = Vec::new();
    let mut busy = 0;
    let mut publish = |s: &mut UiSession<Recorder>, now: u64| {
        s.frame(now, now).unwrap();
        busy += usize::from(s.require_idle().is_err());
        let next = published_menus(s);
        changed_paths(&previous, &next, String::new(), &mut changed);
        previous = next;
    };
    for sample in &samples {
        s.pen(*sample);
        publish(&mut s, sample.timestamp_ns);
    }
    assert!(s.engine.has_active_stroke(), "the lift settles");
    for ms in [5, 15] { publish(&mut s, lift + ms * 1_000_000); }
    for sample in &samples { s.pen(correction(sample)); }
    for ms in [25, 30, 40, 60, 80, 100] { publish(&mut s, lift + ms * 1_000_000); }
    assert_eq!(s.engine.metrics().committed_strokes, 1);
    s.pen(correction(&samples[5]));
    assert!(s.require_idle().is_err(), "a correction after the commit makes the canvas busy again");
    for ms in [110, 120, 200] { publish(&mut s, lift + ms * 1_000_000); }
    assert!(s.require_idle().is_ok());
    assert!(busy >= 8, "{busy}");
    let undo = serde_json::to_value(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    for path in &changed {
        let owner = previous.pointer(&path[..path.rfind('/').unwrap()]).unwrap();
        assert!(owner["action"] == undo || owner["id"] == "undo", "only Undo changes: {path} in {changed:?}");
    }
    let mut unique = changed.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), changed.len(), "each Undo path changes once: {changed:?}");
    for path in changed.iter().filter(|path| path.ends_with("/enabled")) {
        assert_eq!(previous.pointer(path), Some(&serde_json::Value::Bool(true)), "{path}");
    }
    assert!(changed.iter().any(|path| path.starts_with("/application_menus/")), "{changed:?}");
    assert!(changed.iter().any(|path| path.starts_with("/header/primary_menu/")), "{changed:?}");
    assert!(changed.iter().any(|path| path.starts_with("/commands/")), "{changed:?}");
}

#[test]
fn menus_keep_their_availability_during_a_stroke_and_dispatch_refuses_it() {
    let mut s = managed_session(Platform::Gtk);
    let filter = UiAction::Effect { action: EffectAction::Insert { effect: s.effect_catalog.filters()[0].program.id.clone() } };
    let item = |s: &UiSession<Recorder>, menu: ApplicationMenu, action: &UiAction| menu_action(&s.application_menu(menu).sections, action).unwrap().enabled;
    let image_size = UiAction::Invoke { command: CommandId::ImageSize };
    let switch = UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { id: "w1".into() } };
    assert!(item(&s, ApplicationMenu::Image, &image_size) && item(&s, ApplicationMenu::Filter, &filter) && item(&s, ApplicationMenu::Window, &switch));
    let layers = s.engine.document().scene().order().len();
    begin_stroke(&mut s);
    assert!(item(&s, ApplicationMenu::Image, &image_size) && item(&s, ApplicationMenu::Filter, &filter) && item(&s, ApplicationMenu::Window, &switch),
        "menus keep the availability published before the stroke");
    s.refresh_document();
    assert!(s.state.layer_tools.add_filter.is_some() && s.state.layer_properties.add_filter.is_some(), "a busy canvas keeps Add Filter");
    let refused = "Finish the canvas interaction first";
    assert_eq!(s.dispatch(image_size).unwrap_err(), refused);
    assert_eq!(s.dispatch(filter).unwrap_err(), refused);
    assert_eq!(s.dispatch(switch).unwrap_err(), s.require_workspace_idle().unwrap_err());
    assert!(!s.state.requests.iter().any(|request| matches!(request.kind, HostRequestKind::Workspace { .. })), "a refused switch asks the host for nothing");
    key(&mut s, "a", true, true, false);
    key(&mut s, "a", false, true, false);
    s.pen(event(&s, 3, PenPhase::Up, 1.));
    for ms in [3, 62, 100, 200] { s.frame(ms * 1_000_000, ms * 1_000_000).unwrap(); }
    assert!(s.require_idle().is_ok());
    assert_eq!(s.engine.document().scene().order().len(), layers, "refused filters add no layer");
    assert!(s.engine.document().working.selection.is_none(), "Select All's shortcut is refused during the stroke");
    key(&mut s, "a", true, true, false);
    assert!(s.engine.document().working.selection.is_some(), "the same shortcut selects all once the canvas is idle");
}

#[test]
fn workspace_menu_actions_are_refused_during_a_stroke_without_a_host_request() {
    let mut s = managed_session(Platform::Gtk);
    customize(&mut s, CustomizationAction::SetPanelVisible { panel: Panel::Brushes, visible: false });
    let workspace = |command| UiAction::WorkspaceManager { command };
    let waiting = [WorkspaceCommand::Switch { id: "w1".into() }, WorkspaceCommand::New,
        WorkspaceCommand::LayoutHistory { workspace: "w0".into() },
        WorkspaceCommand::ResetLayout { workspace: "w0".into() }, WorkspaceCommand::ResetBrushes].map(workspace);
    let enabled = |s: &UiSession<Recorder>, action: &UiAction| menu_action(&s.workspace_menu().sections, action).unwrap().enabled;
    assert!(waiting.iter().all(|action| enabled(&s, action)));
    begin_stroke(&mut s);
    s.state.phone.menu = true;
    let refusal = s.require_workspace_idle().unwrap_err();
    for action in waiting {
        assert!(enabled(&s, &action), "{action:?} keeps its published availability");
        assert_eq!(s.dispatch(action.clone()).unwrap_err(), refusal, "{action:?}");
    }
    assert_eq!(s.dispatch(UiAction::Invoke { command: CommandId::ResetLayout }).unwrap_err(), refusal);
    assert!(s.state.phone.menu, "a refused action keeps the phone menu open");
    let host_requests = |s: &UiSession<Recorder>| s.state.requests.iter().filter(|request| matches!(request.kind, HostRequestKind::Workspace { .. })).count();
    assert_eq!(host_requests(&s), 0, "refused actions ask the host for nothing");
    s.dispatch(workspace(WorkspaceCommand::Switch { id: "w0".into() })).unwrap();
    s.dispatch(workspace(WorkspaceCommand::Manage)).unwrap();
    assert_eq!(host_requests(&s), 1, "the current workspace stays a no-op and Manage stays available");
}

#[test]
fn tool_variant_menus_keep_their_availability_during_a_stroke() {
    let (mut s, panel, ids) = group_fixture(Platform::Gtk, &[ToolbarControl::Command { command: CommandId::Hand }]);
    s.frame(1, 1).unwrap();
    let variants = ContextTarget::ToolVariants { anchor: DrawerAnchor::Tile { panel, tile: ids[0] } };
    let tile = ContextTarget::Tile { panel, tile: ids[0] };
    let idle = [s.context_menu(variants).unwrap(), s.context_menu(tile).unwrap()];
    let choices: Vec<_> = idle[0].sections.iter().flatten().filter_map(|item| item.enabled.then(|| item.action.clone()).flatten()).collect();
    assert_eq!(choices.len(), 2, "Hand and Rotate View: {:?}", idle[0]);
    begin_stroke(&mut s);
    assert_eq!([s.context_menu(variants).unwrap(), s.context_menu(tile).unwrap()], idle, "a contact keeps the published tool variants");
    for choice in choices {
        assert_eq!(s.dispatch(choice).unwrap_err(), "Finish the canvas interaction first");
    }
}

#[test]
fn canvas_bar_items_carry_the_reason_they_are_disabled() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::Lasso);
    s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: 1, value: true } }).unwrap();
    let bar = s.state.canvas_bar.clone().expect("selection bar");
    let fill = bar
        .items
        .iter()
        .find_map(|i| match &i.option {
            ToolOption::Action { state, .. } if state.id == CommandId::FillSelection => Some(state),
            _ => None,
        })
        .unwrap();
    assert!(!fill.enabled);
    assert_eq!(fill.disabled_reason.as_deref(), Some("The active layer is locked"));
    let deselect = bar.items.iter().chain(&bar.completion).find_map(|i| match &i.option {
        ToolOption::Action { state, .. } if state.id == CommandId::Deselect => Some(state),
        _ => None,
    });
    assert_eq!(deselect.unwrap().disabled_reason, None);
}

#[test]
fn apply_mask_explains_group_and_effect_masks() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::Layer { action: LayerAction::New { group: true, clipped: false } }).unwrap();
    let group = occurrence_token(s.engine.document().working.occurrence.unwrap());
    s.dispatch(UiAction::Layer { action: LayerAction::AddMask { id: group, replace: false } }).unwrap();
    let apply = UiAction::Layer { action: LayerAction::ApplyMask { id: group } };
    let error = s.dispatch(apply.clone()).unwrap_err();
    assert_eq!(error, "A group's mask can't be applied on its own; Merge Group applies it");
    let command = UiAction::Invoke { command: CommandId::ApplyLayerMask };
    let entry = s
        .command_catalog()
        .into_iter()
        .find(|d| d.id == command_catalog::identity(&command))
        .unwrap();
    assert_eq!(entry.disabled_reason.as_deref(), Some(error.as_str()));
    assert_eq!(entry.label, "Apply mask to layer", "the Layer menu routes the active layer's Apply to the command");
    assert_eq!(s.dispatch(command).unwrap_err(), error);
    assert_eq!(
        art_layers::apply_mask_refusal(LayerKind::Effect, s.localization()).as_deref(),
        Some("An effect layer's mask sets where the effect shows; it can't be applied")
    );
}

#[test]
fn command_search_matches_active_and_canonical_labels_with_stable_ids() {
    let mut s = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk,
        Localizer::shared(UiLanguage::Japanese)).unwrap();
    invoke(&mut s, CommandId::SearchCommands);
    for query in ["元に戻す", "undo", "ＵＮＤＯ"] {
        search_action(&mut s, CommandSearchAction::Query { text: query.into() });
        let results = &s.state.command_search.as_ref().unwrap().results;
        let undo = results.iter().find(|row| row.id == "command.undo").unwrap();
        assert_eq!(undo.label, "元に戻す");
    }
    let catalog = s.command_catalog();
    let is_brush = |row: &CommandDescriptor| row.id.contains("\"select_brush\"");
    assert!(catalog.iter().any(is_brush));
    for query in ["brush", "ブラシ"] {
        search_action(&mut s, CommandSearchAction::Query { text: query.into() });
        assert!(s.state.command_search.as_ref().unwrap().results.iter().all(|row| !is_brush(row)));
    }
}

#[test]
fn command_search_normalizes_german_turkish_and_vietnamese_queries() {
    use unicode_normalization::UnicodeNormalization;
    for language in [UiLanguage::German, UiLanguage::Turkish, UiLanguage::Vietnamese] {
        let localizer = Localizer::shared(language);
        let mut s = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk, localizer.clone()).unwrap();
        invoke(&mut s, CommandId::SearchCommands);
        for command in [CommandId::ImageSize, CommandId::ImportImage, CommandId::InvertSelection, CommandId::WarpResetGrid] {
            let label = command.localized_label(&localizer).to_string();
            let upper: String = label.chars().map(|character| if language == UiLanguage::Turkish {
                match character { 'i' => 'İ', 'ı' => 'I', other => other }
            } else { character }).flat_map(char::to_uppercase).collect();
            let english = command.localized_label(&Localizer::shared(UiLanguage::English)).to_uppercase();
            let mut queries = vec![label.clone(), upper, label.nfd().collect(), english];
            if language == UiLanguage::German && command == CommandId::ImageSize {
                queries.extend(["Bildgröße", "BILDGRÖSSE", "BILDGRÖẞE", "IMAGE SIZE"].map(str::to_owned));
            }
            for query in queries {
                search_action(&mut s, CommandSearchAction::Query { text: query.clone() });
                let view = s.state.command_search.as_ref().unwrap();
                assert_eq!(view.query, query);
                let row = view.results.iter().find(|row| row.id == command_catalog::identity(&UiAction::Invoke { command }))
                    .unwrap_or_else(|| panic!("{} {command:?} {query:?}", language.tag()));
                assert_eq!(row.label, label);
            }
        }
    }
}

#[test]
fn disabled_command_reasons_retain_cached_labels_across_refreshes() {
    let mut s = session(Platform::Gtk);
    let cached = s.localization().text(MessageId::COMMANDS_NOTHING_TO_UNDO);
    assert!(std::sync::Arc::ptr_eq(&cached, &s.disabled_reason_unchecked(CommandId::Undo)));
    for _ in 0..2 {
        s.refresh_commands();
        let undo = s.state.commands.iter().find(|command| command.id == CommandId::Undo).unwrap();
        assert!(std::sync::Arc::ptr_eq(&cached, undo.disabled_reason.as_ref().unwrap()));
        assert_eq!(serde_json::to_value(undo).unwrap()["disabled_reason"], "Nothing to undo");
    }
}

#[test]
fn static_refusal_providers_retain_cached_reasons_before_published_comparison() {
    fn shared(left: Option<std::sync::Arc<str>>, right: Option<std::sync::Arc<str>>) {
        assert!(std::sync::Arc::ptr_eq(&left.unwrap(), &right.unwrap()));
    }
    let mut s = session(Platform::Gtk);
    for command in [CommandId::GrowSelection, CommandId::ShrinkSelection, CommandId::FeatherSelection,
        CommandId::BorderSelection, CommandId::SmoothSelection, CommandId::CropCanvasToSelection,
        CommandId::PasteInto, CommandId::TransformSelectionOutline, CommandId::UseReferenceBelow,
        CommandId::ClearSelected, CommandId::ClearOutside, CommandId::CutSelectionToLayer,
        CommandId::DiscardPaintEdits, CommandId::MergeGroup, CommandId::StraightenToGuide] {
        assert!(!s.command(command).enabled, "{command:?}");
        let direct = s.disabled_reason_unchecked(command);
        assert!(std::sync::Arc::ptr_eq(&direct, &s.disabled_reason_unchecked(command)), "{command:?}");
        s.refresh_commands();
        let published = s.state.commands.iter().find(|state| state.id == command).unwrap();
        assert!(std::sync::Arc::ptr_eq(&direct, published.disabled_reason.as_ref().unwrap()), "{command:?}");
    }
    s.dispatch(UiAction::Layer { action: LayerAction::New { group: true, clipped: false } }).unwrap();
    shared(s.copy_refusal(CommandId::CopyPixels), s.copy_refusal(CommandId::CopyPixels));
    shared(s.separation_refusal(), s.separation_refusal());
    shared(art_layers::apply_mask_refusal(LayerKind::Group, s.localization()),
        art_layers::apply_mask_refusal(LayerKind::Group, s.localization()));
    invoke(&mut s, CommandId::QuickMask);
    shared(s.canvas_geometry_refusal(), s.canvas_geometry_refusal());
    shared(s.dodge_burn_refusal(), s.dodge_burn_refusal());
    shared(s.copy_refusal(CommandId::CopyPixels), s.copy_refusal(CommandId::CopyPixels));
    shared(s.clear_refusal(), s.clear_refusal());
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    assert!(std::sync::Arc::ptr_eq(&s.operation_refusal(), &s.operation_refusal()));
    let mut document = Document::new(layer_core::PortableId::random(), 32, 32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F32;
    let renderer = Recorder { color: document.composition().color, ..Default::default() };
    let s = UiSession::new(renderer, document, [256, 256], Platform::Gtk).unwrap();
    shared(s.blending_refusal(), s.blending_refusal());
}

#[test]
fn toolbar_visibility_search_projects_default_and_literal_custom_titles() {
    let localization = Localizer::shared(UiLanguage::Japanese);
    let mut session = UiSession::blank_localized(Recorder::default(), [1280, 800], Platform::Gtk, localization.clone()).unwrap();
    let descriptor = |session: &UiSession<Recorder>| {
        let identity = command_catalog::identity(&UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Toolbar, visible: true } });
        session.command_catalog().into_iter().find(|entry| entry.id == identity).unwrap().label
    };
    assert!(descriptor(&session).contains("ツール"));
    session.dispatch(UiAction::Customize { action: CustomizationAction::RenameToolbar { panel: Panel::Toolbar } }).unwrap();
    let prompt_id = session.toolbar_prompt().unwrap().id;
    session.dispatch(UiAction::Customize { action: CustomizationAction::ToolbarName { id: prompt_id, name: "Tools 日本語 {literal}".into() } }).unwrap();
    session.dispatch(UiAction::Customize { action: CustomizationAction::ConfirmToolbar { id: prompt_id } }).unwrap();
    assert!(descriptor(&session).contains("Tools 日本語 {literal}"));
    invoke(&mut session, CommandId::UndoWorkspace);
    assert!(descriptor(&session).contains("ツール"));
}

#[test]
fn command_numbers_accept_compatibility_input_and_leave_rejected_edits_unchanged() {
    let mut s = session(Platform::Gtk);
    for (text, value) in [("１２＋３ ｐｘ", 15.), ("２＋３", 5.), ("２３", 23.), ("１２３", 123.), ("１２。５", 12.5)] {
        s.execute_catalog_command("tool_setting.size", Some(text.into())).unwrap();
        assert_eq!(s.state.brush.diameter, value);
        assert_eq!(s.engine.configured_brush().diameter, value);
    }
    let before = s.state.brush.diameter;
    for text in ["ｓｑｒｔ（－１）", "１２＋", "ｐｒｉｎｔ（１）", "sqrt(-1)"] {
        assert!(s.execute_catalog_command("tool_setting.size", Some(text.into())).is_err());
        assert_eq!(s.state.brush.diameter, before);
        assert_eq!(s.engine.configured_brush().diameter, before);
    }
    s.execute_catalog_command("tool_setting.size", Some("12+3 px".into())).unwrap();
    assert_eq!(s.state.brush.diameter, 15.);
    assert_eq!(s.engine.configured_brush().diameter, 15.);
}

#[test]
fn numeric_parameters_match_active_and_canonical_labels_with_stable_targets() {
    let mut canonical = session(Platform::Gtk);
    invoke(&mut canonical, CommandId::AddLayer);
    canonical.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "exposure".into() } }).unwrap();
    canonical.dispatch(UiAction::Layer { action: LayerAction::Rename { id: occurrence_token(canonical.engine.document().working.occurrence.unwrap()), name: "Literal { $name }".into() } }).unwrap();
    let english = canonical.command_catalog();
    for language in UiLanguage::ALL {
        let mut s = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk,
            Localizer::shared(language)).unwrap();
        invoke(&mut s, CommandId::Pen);
        invoke(&mut s, CommandId::AddLayer);
        s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "exposure".into() } }).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Rename { id: occurrence_token(s.engine.document().working.occurrence.unwrap()), name: "Literal { $name }".into() } }).unwrap();
        let active = s.command_catalog();
        assert!(active.iter().any(|row| row.parameter.is_some() && row.id.starts_with("layer_property.") && row.id != "layer_property.opacity"));
        invoke(&mut s, CommandId::SearchCommands);
        for row in active.iter().filter(|row| row.parameter.is_some()) {
            let canonical = english.iter().find(|item| item.id == row.id).unwrap();
            for label in [&row.label, &canonical.label] {
                search_action(&mut s, CommandSearchAction::Query { text: label.trim_end_matches('…').into() });
                let result = s.state.command_search.as_ref().unwrap().results.iter()
                    .find(|result| result.id == row.id).unwrap_or_else(|| panic!("{language:?}: {} -> {}", label, row.id));
                assert_eq!(result.label, row.label);
                assert_eq!(serde_json::to_value(&result.parameter).unwrap(), serde_json::to_value(&row.parameter).unwrap());
            }
        }
        let size = active.iter().find(|row| row.id == "tool_setting.size").unwrap();
        search_action(&mut s, CommandSearchAction::Query { text: "brush size".into() });
        assert_eq!(s.state.command_search.as_ref().unwrap().results[0].id, size.id);
    }
}


#[test]
fn filter_insertions_match_active_and_canonical_labels_with_stable_targets() {
    let english = Localizer::shared(UiLanguage::English);
    for language in UiLanguage::ALL
    {
        let localization = Localizer::shared(language);
        let mut s = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Windows,
            localization.clone()).unwrap();
        for (effect, label, display) in [("exposure", MessageId::RESOURCES_FILTER_EXPOSURE, MessageId::RESOURCES_FILTER_EXPOSURE),
            ("gaussian_blur", MessageId::RESOURCES_FILTER_GAUSSIAN_BLUR, MessageId::RESOURCES_FILTER_GAUSSIAN_BLUR),
            ("solid_color", MessageId::RESOURCES_FILTER_SOLID_COLOR, MessageId::MENU_SOLID_COLOR_FILL)]
        {
            let action = UiAction::Effect { action: EffectAction::Insert { effect: effect.into() } };
            let id = command_catalog::identity(&action);
            let row = s.command_catalog().into_iter().find(|row| row.id == id).unwrap();
            assert_eq!(row.label, localization.text(display).to_string());
            assert!(row.enabled);
            invoke(&mut s, CommandId::SearchCommands);
            for query in [english.text(label), localization.text(display)] {
                search_action(&mut s, CommandSearchAction::Query { text: query.to_string() });
                let result = s.state.command_search.as_ref().unwrap().results.iter()
                    .find(|result| result.id == id).unwrap_or_else(|| panic!("{language:?}: {query} -> {id}"));
                assert_eq!(result.label, row.label);
                assert_eq!(result.enabled, row.enabled);
                assert!(result.parameter.is_none());
            }
            search_action(&mut s, CommandSearchAction::Execute { id, value: None });
            assert!(s.state.command_search.is_none());
            let document = s.engine.document();
            let inserted = document.scene().effect(document.working.occurrence.unwrap()).unwrap();
            assert_eq!(&*inserted.program.id, effect);
            assert_eq!(inserted.program.label, s.effect_catalog.get(effect).unwrap().program.label);
        }
    }
}

#[test]
fn workspace_switch_defers_while_completed_stroke_commits_and_early_pen_up_retires_contact() {
    use layer_engine::SampleFlags;
    let mut s = managed_session(Platform::Ios);
    s.frame(1, 1).unwrap();
    let estimated = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
    let samples: Vec<_> = (1..=4).map(|sequence| PenEvent {
        flags: estimated,
        ..event(
            &s,
            sequence,
            if sequence == 1 { PenPhase::Down } else if sequence == 4 { PenPhase::Up } else { PenPhase::Move },
            0.35,
        )
    }).collect();
    let lift = samples[3].timestamp_ns;
    for sample in &samples[..3] {
        s.pen(*sample);
        s.frame(sample.timestamp_ns, sample.timestamp_ns).unwrap();
    }
    assert_eq!(s.stroke_lifecycle(), StrokeLifecycle::ContactHeld);
    let switch = UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { id: "w1".into() } };
    assert!(s.dispatch(switch.clone()).is_err());

    s.pen(samples[3]);
    s.frame(lift, lift).unwrap();
    assert_eq!(s.stroke_lifecycle(), StrokeLifecycle::Committing);
    assert!(s.engine.has_active_stroke());

    let deferred = s.dispatch(switch.clone()).unwrap();
    assert!(deferred.canvas_wake);
    assert!(!s.state.requests.iter().any(|r| matches!(r.kind, HostRequestKind::Workspace { .. })));

    for ms in [10, 25, 45, 70, 100] {
        s.frame(lift + ms * 1_000_000, lift + ms * 1_000_000).unwrap();
    }
    assert_eq!(s.stroke_lifecycle(), StrokeLifecycle::Idle);
    assert_eq!(s.engine.metrics().committed_strokes, 1);
    assert!(s.state.requests.iter().any(|r| matches!(
        &r.kind,
        HostRequestKind::Workspace { command: WorkspaceCommand::Switch { id } } if id == "w1"
    )));

    s.state.requests.clear();
    let late_correction = PenEvent {
        pressure: 0.7,
        flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0),
        ..samples[3]
    };
    s.pen(late_correction);
    assert_eq!(s.stroke_lifecycle(), StrokeLifecycle::Committing);
    assert!(s.dispatch(switch.clone()).is_ok());
    s.frame(lift + 120 * 1_000_000, lift + 120 * 1_000_000).unwrap();
    assert_eq!(s.stroke_lifecycle(), StrokeLifecycle::Idle);
    assert!(s.state.requests.iter().any(|r| matches!(
        &r.kind,
        HostRequestKind::Workspace { command: WorkspaceCommand::Switch { id } } if id == "w1"
    )));

    s.state.requests.clear();
    s.pen(event(&s, 20, PenPhase::Down, 0.5));
    assert_eq!(s.stroke_lifecycle(), StrokeLifecycle::ContactHeld);
    s.rendering_suspended = true;
    s.pen(event(&s, 21, PenPhase::Up, 0.0));
    s.rendering_suspended = false;
    s.frame(lift + 200 * 1_000_000, lift + 200 * 1_000_000).unwrap();
    assert_eq!(s.stroke_lifecycle(), StrokeLifecycle::Idle);
    assert!(s.dispatch(switch).is_ok());
}

fn search_view(s: &UiSession<Recorder>) -> &CommandSearchView {
    s.state.command_search.as_ref().unwrap()
}

fn search_for(s: &mut UiSession<Recorder>, text: &str) {
    search_action(s, CommandSearchAction::Query { text: text.into() });
}

#[test]
fn an_empty_search_highlights_and_runs_nothing_until_an_arrow_picks_a_row() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::SearchCommands);
    let ids = |s: &UiSession<Recorder>| search_view(s).results.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&s), ["command.fit_canvas", "command.save_document", "command.settings", "command.keyboard_shortcuts"]);
    assert!(search_view(&s).target().is_none() && search_view(&s).detail.is_empty());
    search_action(&mut s, CommandSearchAction::Commit { text: String::new() });
    assert!(search_view(&s).target().is_none(), "Enter on an untouched list keeps the bar open");
    search_action(&mut s, CommandSearchAction::Move { delta: -1 });
    assert_eq!(search_view(&s).target().unwrap().id, "command.keyboard_shortcuts");
    search_for(&mut s, "fit");
    search_for(&mut s, "");
    assert!(search_view(&s).target().is_none() && search_view(&s).detail.is_empty(), "clearing returns to the opening list");
    search_action(&mut s, CommandSearchAction::Move { delta: 1 });
    search_action(&mut s, CommandSearchAction::Commit { text: String::new() });
    assert!(s.state.command_search.is_none(), "Down then Enter runs the first row");
    invoke(&mut s, CommandId::SearchCommands);
    assert_eq!(ids(&s), ["command.fit_canvas"], "starters give way to what was used");
}

#[test]
fn an_unavailable_result_explains_itself_until_the_highlight_moves() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::SearchCommands);
    search_for(&mut s, "fit canvas");
    assert_eq!((search_view(&s).target().unwrap().id.as_str(), search_view(&s).detail.as_str()), ("command.fit_canvas", ""), "a usable command needs no explanation");
    search_for(&mut s, "undo");
    assert_eq!((search_view(&s).target().unwrap().id.as_str(), search_view(&s).detail.as_str()), ("command.undo", "Nothing to undo"));
    search_action(&mut s, CommandSearchAction::Commit { text: "undo".into() });
    assert!(search_view(&s).error.is_some());
    search_action(&mut s, CommandSearchAction::Move { delta: 1 });
    assert!(search_view(&s).error.is_none());
    assert_eq!(search_view(&s).detail, search_view(&s).target().unwrap().disabled_reason.clone().unwrap_or_default());
    search_action(&mut s, CommandSearchAction::Select { id: "command.undo".into() });
    assert_eq!(search_view(&s).detail, "Nothing to undo");
}

#[test]
fn usable_matches_come_before_unavailable_ones_and_loose_letters_only_fill_in_for_typos() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::SearchCommands);
    for query in ["mask", "flip", "layer"] {
        search_for(&mut s, query);
        let names: Vec<_> = search_view(&s).results.iter().filter(|row| row.label.to_lowercase().split(' ').any(|word| word.starts_with(query))).collect();
        assert!(names[0].enabled && names.windows(2).all(|pair| pair[0].enabled || !pair[1].enabled), "{query}: {:?}", names.iter().map(|row| (&row.label, row.enabled)).collect::<Vec<_>>());
    }
    for query in ["eraser", "undo"] {
        search_for(&mut s, query);
        assert!(search_view(&s).results.iter().all(|row| row.label.to_lowercase().contains(query)), "{query}: {:?}", search_view(&s).results.iter().map(|row| &row.label).collect::<Vec<_>>());
    }
    search_for(&mut s, "color picker");
    assert_eq!(search_view(&s).target().unwrap().id, "command.eyedropper", "names from other apps find the tool");
    search_for(&mut s, "eraser trim");
    assert_eq!(search_view(&s).target().unwrap().id, "command.eraser", "a label word and another name combine");
    search_for(&mut s, "erasr");
    assert_eq!(search_view(&s).target().unwrap().label, "Eraser");
    assert!(search_view(&s).results.iter().all(|row| row.label.contains("Eraser")));
}

#[test]
fn a_result_names_its_menu_or_brush_set_only_when_its_label_does_not() {
    let s = session(Platform::Gtk);
    let catalog = s.command_catalog();
    let location = |label: &str| catalog.iter().find(|row| row.label == label).unwrap_or_else(|| panic!("{label}")).location.as_str();
    assert_eq!([location("Motion Blur"), location("Undo"), location("Monoline")], ["Filter › Blur", "Edit", "Pen"]);
    assert_eq!([location("Rough Pencil"), location("Eraser brush"), location("Eraser"), location("Brush size…")], [""; 4]);
}

#[test]
fn the_search_command_toggles_the_bar_and_holding_its_shortcut_acts_once() {
    let mut s = session(Platform::Gtk);
    for _ in 0..3 { key(&mut s, "k", true, true, false); }
    assert!(s.state.command_search.is_some());
    key(&mut s, "k", false, true, false);
    search_for(&mut s, "zoom");
    invoke(&mut s, CommandId::SearchCommands);
    assert!(s.state.command_search.is_none());
    invoke(&mut s, CommandId::SearchCommands);
    assert_eq!(search_view(&s).query, "");
}

#[test]
fn a_value_step_recovers_from_a_bad_number_and_returns_to_the_row_it_came_from() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::SearchCommands);
    search_for(&mut s, "size");
    let index = search_view(&s).results.iter().position(|row| row.id == "tool_setting.size").unwrap();
    assert_ne!(search_view(&s).selected, Some(index));
    search_action(&mut s, CommandSearchAction::Execute { id: "tool_setting.size".into(), value: None });
    let range = search_view(&s).detail.clone();
    assert!(range.contains("Range"), "{range}");
    let diameter = s.state.brush.diameter;
    search_action(&mut s, CommandSearchAction::Commit { text: "12+".into() });
    assert_eq!(Some(&search_view(&s).detail), search_view(&s).error.as_ref());
    search_for(&mut s, "12");
    assert!(search_view(&s).error.is_none() && search_view(&s).parameter.is_some());
    assert_eq!(search_view(&s).detail, range);
    search_action(&mut s, CommandSearchAction::Back);
    assert_eq!((search_view(&s).query.as_str(), search_view(&s).selected), ("size", Some(index)));
    assert_eq!(s.state.brush.diameter, diameter);
}
