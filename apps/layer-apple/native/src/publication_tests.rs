use super::*;

fn publish(app: &App) -> Vec<Value> {
    let mut packets = Vec::new();
    while let Some(packet) = app.request(7, Value::Null) {
        packets.push(packet);
        assert!(packets.len() < 8, "publication settles: {packets:?}");
    }
    packets
}

fn retained(app: &App) -> Value { app.3.borrow().effective.clone().unwrap() }

fn changed_paths(packets: &[Value]) -> Vec<String> {
    packets.iter().flat_map(|packet| packet["model_update"].as_array().cloned().unwrap_or_default())
        .map(|change| change[0].as_array().unwrap().iter().map(|key| key.as_str().unwrap()).collect::<Vec<_>>().join("."))
        .collect()
}

fn assert_updates(app: &App, packets: &[Value], context: &str) {
    for packet in packets {
        assert!(packet.get("state").is_none(), "{context}: {packet}");
    }
    assert_eq!(retained(app), app.model(), "{context}: the retained model must equal an independent full model");
}

fn command_enabled(model: &Value, id: &str) -> bool {
    model["state"]["commands"].as_array().unwrap().iter().find(|command| command["id"] == id).unwrap()["enabled"].as_bool().unwrap()
}

#[test]
fn pencil_lifts_publish_small_updates_that_replay_the_complete_apple_model() {
    for platform in [0, 1] {
        let app = fixtures::drawing_app(platform, [1366, 1024]);
        assert_eq!(unsafe { capy_apple_resize(app.0, 2732, 2048, 2.) }, 0);
        app.launched();
        app.draw_until_idle();
        let initial = publish(&app);
        assert!(initial[0].get("state").is_some(), "{platform}: a subscriber's first packet is a complete model");
        assert_eq!(retained(&app), app.model());
        let model = retained(&app);
        assert!(!model["header"]["primary_menu"].is_null(), "the Apple header keeps its primary menu");
        assert!(model["layout"]["vector_surfaces"].as_array().is_none_or(|surfaces| surfaces.iter().all(|surface| surface.get("commands").is_none())));
        for field in publication::STABLE_FIELDS { assert!(model[field].is_object(), "{field}"); }
        assert!(model["display_status"].get("backdrop_frames").is_none(), "renderer counters stay out of the UI model");
        assert!(!command_enabled(&model, "undo"));
        let mut lifts = Vec::new();
        for stroke in 0..3 {
            app.stroke();
            app.draw_until_idle();
            let packets = publish(&app);
            assert!(!packets.is_empty(), "{platform}: stroke {stroke} publishes");
            assert_updates(&app, &packets, &format!("{platform}: stroke {stroke}"));
            lifts.push(packets);
        }
        let model = retained(&app);
        assert!(command_enabled(&model, "undo") && model["state"]["document_file"]["modified"] == true);
        let steady = &lifts[2];
        let bytes: usize = steady.iter().map(|packet| serde_json::to_vec(packet).unwrap().len()).sum();
        let paths = changed_paths(steady);
        eprintln!("platform {platform}: steady lift {bytes} bytes in {} packets: {paths:?}", steady.len());
        assert!(bytes < 8 * 1024, "{platform}: a steady lift is a small update: {bytes} bytes {paths:?}");
        assert!(paths.iter().any(|path| path.starts_with("state.layers.0.paint_revision")), "{paths:?}");
        assert!(paths.iter().any(|path| path.starts_with("document_tabs.session_stamps")), "{paths:?}");
        assert!(!paths.iter().any(|path| path == "state.layer_properties.epoch"), "{platform}: paint keeps the property editor: {paths:?}");
        assert!(!paths.iter().any(|path| ["state.commands", "application_menus", "panels", "header", "main_menu"]
            .iter().any(|prefix| path.starts_with(prefix))), "{platform}: a steady lift leaves menus and commands alone: {paths:?}");

        for command in ["undo", "redo"] {
            app.invoke(command);
            app.draw_until_idle();
            let packets = publish(&app);
            assert_updates(&app, &packets, &format!("{platform}: {command}"));
        }
        assert!(command_enabled(&retained(&app), "undo"));

        let mut file = fixtures::tempfile();
        let save = ProjectJob::new(&app, false);
        let (pointer, fd) = (save.0, std::os::fd::AsRawFd::as_raw_fd(&file));
        assert_eq!(std::thread::spawn(move || unsafe { capy_project_write(pointer, fd) }).join().unwrap(), 0);
        assert_eq!(unsafe { capy_project_begin_commit(save.0) }, 0);
        assert_eq!(unsafe { capy_apple_project_saved(app.0, save.0, c"Saved.capy".as_ptr(), c"file:///saved.capy".as_ptr()) }, 0);
        let packets = publish(&app);
        assert_updates(&app, &packets, &format!("{platform}: save"));
        assert_eq!(retained(&app)["state"]["document_file"]["modified"], false);
        std::io::Seek::rewind(&mut file).unwrap();

        let id = app.state()["layer_tools"]["editing_layer"]["id"].as_u64().unwrap();
        for (context, action) in [
            ("duplicate", json!({"op":"duplicate","id":id})),
            ("mask", json!({"op":"add_mask","id":id,"replace":false})),
            ("mask target", json!({"op":"select","id":id,"mask":true})),
        ] {
            app.layer_action(action);
            app.draw_until_idle();
            let packets = publish(&app);
            assert_updates(&app, &packets, &format!("{platform}: {context}"));
        }
        app.stroke();
        app.draw_until_idle();
        let packets = publish(&app);
        assert_updates(&app, &packets, &format!("{platform}: mask stroke"));
        assert!(changed_paths(&packets).iter().any(|path| path.ends_with("mask_revision")), "{:?}", changed_paths(&packets));
        app.layer_action(json!({"op":"select","id":id,"mask":false}));
        app.layer_action(json!({"op":"visibility","id":id,"value":false}));
        app.draw_until_idle();
        assert_updates(&app, &publish(&app), &format!("{platform}: hidden"));
        app.stroke();
        app.draw_until_idle();
        assert_updates(&app, &publish(&app), &format!("{platform}: hidden stroke"));
        app.layer_action(json!({"op":"visibility","id":id,"value":true}));
        app.draw_until_idle();
        assert_updates(&app, &publish(&app), &format!("{platform}: shown"));

        assert!(publish(&app).is_empty(), "{platform}: an unchanged poll publishes nothing");
        let revision = app.borrow().host.session.state().revision;
        let regions = CString::new(json!({"regions": [[40., 60., 200., 300., 16., 16., 16., 16., 1., 1.]], "connections": [], "panel_revision": 1}).to_string()).unwrap();
        assert_eq!(unsafe { capy_apple_glass_regions(app.0, regions.as_ptr()) }, 0);
        assert!(app.request(2, json!({"type": "catalog"})).is_some());
        assert!(publish(&app).is_empty(), "{platform}: unpresented glass geometry must not publish display_status");
        app.with(|a| a.metal.presented_panel_revision = Some(1));
        let packets = publish(&app);
        assert_eq!(packets.len(), 1, "{platform}: {packets:?}");
        assert_eq!(packets[0]["display_status"]["panel_revision"], 1, "{platform}: presented panel revision reaches the subscriber without a model revision");
        assert_eq!(packets[0]["display_status"]["glass_regions"], 1);
        assert!(packets[0].get("model_update").is_none() && packets[0].get("document_tabs").is_none());
        assert_updates(&app, &packets, &format!("{platform}: presented glass"));
        for error in [json!("Disk full"), Value::Null] {
            assert!(app.request(2, json!({"type":"document_tabs","op":"storage","error":error})).is_some());
            let packets = publish(&app);
            assert_eq!(packets.len(), 1, "{platform}: {packets:?}");
            assert_eq!(packets[0]["document_tabs"]["storage_error"], error);
            assert!(packets[0].get("display_status").is_none());
            assert_updates(&app, &packets, &format!("{platform}: storage {error}"));
        }
        assert_eq!(app.borrow().host.session.state().revision, revision);
        assert!(publish(&app).is_empty(), "{platform}: an unchanged poll publishes nothing");
        app.stroke();
        app.draw_until_idle();
        let packets = publish(&app);
        assert!(packets.iter().all(|packet| packet.get("model_update").is_some()));
        assert_updates(&app, &packets, &format!("{platform}: stroke after Apple fields"));
    }
}

#[test]
fn a_new_drawing_or_restarted_stream_publishes_a_complete_model() {
    for platform in [0, 1] {
        let app = fixtures::drawing_app(platform, [64, 48]);
        publish(&app);
        app.stroke();
        app.draw_until_idle();
        assert!(publish(&app).iter().all(|packet| packet.get("state").is_none()));
        let namespace = |packet: &Value| packet["namespace"].as_u64().unwrap();
        let first = app.3.borrow().namespace.unwrap();
        let project = ProjectJob::create(&app, [32, 24]);
        assert_eq!(unsafe { capy_apple_project_adopt(app.0, project.0, c"Other".as_ptr(), c"".as_ptr()) }, 0);
        app.draw_until_idle();
        let adopted = publish(&app);
        assert!(adopted[0].get("state").is_some(), "{platform}: a new document epoch starts a new baseline");
        assert!(namespace(&adopted[0]) > first, "{platform}: a new document advances the namespace");
        assert_eq!(retained(&app), app.model());
        assert!(app.request(2, json!({"type":"restart_publication"})).is_some());
        let restarted = publish(&app);
        assert!(restarted[0].get("state").is_some() && restarted[0].get("bootstrap").is_some()
            && restarted[0].get("catalog").is_some(), "{platform}: a lost stream restarts with its language");
        assert!(namespace(&restarted[0]) > namespace(&adopted[0]));
        assert_eq!(retained(&app), app.model());
        assert!(publish(&app).is_empty());
        let previous = retained(&app)["document_tabs"].clone();
        assert_eq!(unsafe { capy_apple_scroll(app.0, 300., 200., 0., 40., 1., 0, 0) }, 0);
        let panned = publish(&app);
        let tabs = panned.iter().rev().find_map(|packet| packet.get("document_tabs")).expect("a pan changes the recovery stamp");
        assert!(panned.iter().all(|packet| packet.get("state").is_none() && packet.get("model_update").is_none()), "{panned:?}");
        assert_ne!(tabs["session_stamps"], previous["session_stamps"]);
        let mut visible = tabs.clone();
        visible["session_stamps"] = previous["session_stamps"].clone();
        assert_eq!(visible, previous, "{platform}: a pan changes only the stamps among the drawing tabs");
        app.borrow().host.invalidate_snapshot();
        assert_updates(&app, &publish(&app), &format!("{platform}: model after a pan"));
    }
}
