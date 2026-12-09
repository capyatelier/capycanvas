use super::*;

fn request(app: &App, mut value: Value) -> Value {
    if matches!(value["op"].as_str(), Some("geometry" | "begin")) {
        let snapshot = app.full_snapshot();
        value["model"] = snapshot["header"]["model"].clone();
        value["editing"] = snapshot["header"]["editing"].clone();
        value["documents"] = json!(snapshot["document_tabs"]["tabs"].as_array().map_or(1, Vec::len));
    }
    let action = matches!(value["op"].as_str(), Some("finish" | "step"));
    let reply = app
        .request(2, json!({"type":"header","request":value}))
        .unwrap();
    if action && !reply.is_null() {
        app.action(reply.clone());
    }
    reply
}
fn geometry(app: &App, platform: u32) -> Value {
    request(
        app,
        json!({"op":"geometry","width":1200,"insets":[if platform == 1 {90} else {0},0],"metrics":[]}),
    )
}
fn begin(app: &App, platform: u32, source: Value, press: Value, grab: Value) {
    assert_eq!(
        request(
            app,
            json!({"op":"begin","source":source,"width":1200,
        "insets":[if platform == 1 {90} else {0},0],"metrics":[],"press":press,"grab":grab})
        ),
        true
    );
}

#[test]
fn apple_tab_drags_move_the_window_from_a_vertical_start() {
    for (delta, moves) in [([12., 2.], false), ([2., 12.], true), ([9., 9.], false)] {
        assert_eq!(stateless(capy_apple_header_frame, json!({"op":"tab_drag","delta":delta}).to_string()), json!(moves));
    }
}
#[test]
fn apple_header_components_omit_fullscreen_and_ipad_menus() {
    for platform in [0, 1] {
        let app = App::new(platform);
        app.invoke("customize_workspace_ui");
        let view = app.full_snapshot()["header"].clone();
        assert_eq!(view["editing"], true);
        assert!(view["components"].as_array().unwrap().iter().all(|item| {
            let kind = item["item"]["kind"].as_str().unwrap();
            kind != "fullscreen" && (platform == 0 || !["menu", "menu_labels"].contains(&kind))
        }));
    }
}

#[test]
fn apple_header_capture_cancels_on_resize_blur_and_source_replacement() {
    for platform in [0, 1] {
        for interruption in ["cancel", "resize", "blur", "replace"] {
            let app = App::new(platform);
            app.invoke("customize_workspace_ui");
            let saved = app.state()["workspace"]["layout"].clone();
            let bounds = geometry(&app, platform);
            let held = &bounds["items"][0];
            begin(
                &app,
                platform,
                json!({"kind":"item","value":held["id"]}),
                json!([held["bounds"]["x"].as_f64().unwrap() + 8., 20.]),
                held["bounds"].clone(),
            );
            let outside = json!([700., 200.]);
            assert_eq!(
                request(&app, json!({"op":"preview","position":outside}))["detached"],
                true
            );
            match interruption {
                "resize" => {
                    assert_eq!(unsafe { capy_apple_resize(app.0, 900, 900, 1.) }, 0);
                }
                "blur" => {
                    app.request(1, json!({"type":"blur"}));
                }
                "replace" => {
                    app.action(
                        json!({"type":"restore_workspace","workspace":app.state()["workspace"]}),
                    );
                }
                _ => {}
            }
            request(
                &app,
                json!({"op":"finish","position":outside,"cancel":interruption=="cancel"}),
            );
            assert_eq!(
                app.state()["workspace"]["layout"],
                saved,
                "{platform}/{interruption}"
            );
        }
    }
}

#[test]
fn apple_header_keeps_capy_separate_from_adjacent_icon_bars() {
    for platform in [0, 1] {
        let app = App::new(platform);
        let policy = app.borrow().host.session.state().platform;
        app.action(json!({"type":"restore_workspace","workspace":layer_ui::WorkspaceState {
            layout: layer_ui::WorkspacePreset::Painter.layout(policy), ..Default::default()
        }}));
        let view = geometry(&app, platform);
        let kinds = |bar: &Value| -> Vec<String> {
            let header = app.with(|native|native.host.session.state().workspace.layout.header.clone());
            bar["items"].as_array().unwrap().iter().map(|id| {
                let entry = header.entry(id.as_u64().unwrap() as u32).unwrap();
                if entry.item == (layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::Command {
                    command: layer_ui::CommandId::Gallery } }) {
                    "gallery".to_owned()
                } else {
                    serde_json::to_value(entry.item).unwrap()["kind"].as_str().unwrap().to_owned()
                }
            }).collect()
        };
        let bars = view["bars"].as_array().unwrap();
        let groups: Vec<_> = bars.iter().map(kinds).collect();
        let capy = view["capy_item"].as_u64().unwrap();
        assert!(bars.iter().all(|bar| !bar["items"].as_array().unwrap().contains(&json!(capy))));
        let item = view["items"].as_array().unwrap().iter().find(|item| item["id"] == capy).unwrap();
        assert_eq!(view["zen_button"], item["bounds"]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups.last().unwrap(), &["tool"; 6]);
        let lead = if platform == 0 { vec!["gallery", "menu"] } else { vec!["gallery"] };
        assert_eq!(groups[0], [lead, vec!["tool"; 3]].concat());
        assert!(app.with(|native| native.host.session.state().workspace.layout.header.entries().all(|entry|
            entry.item != (layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::Command {
                command: layer_ui::CommandId::OneFingerDrag } }))));
    }
}

#[test]
fn apple_one_finger_drag_keeps_primary_choices_separate_from_customization_and_overflow() {
    for theme in ["light", "dark"] {
        let app = App::new(0);
        app.action(json!({"type":"set_theme","theme":theme}));
        app.action(json!({"type":"customize","action":{"type":"header","action":{"type":"add","zone":"left",
            "item":{"kind":"tool","control":{"kind":"command","command":"one_finger_drag"}}}}}));
        let header = app.full_snapshot()["header"].clone();
        let tile = header["items"].as_array().unwrap().iter().find(|item| item["menu"] == true).unwrap();
        assert_eq!(tile["has_variants"], false);
        let id = tile["id"].clone();
        let choices = app.request(2, json!({"type":"context","target":{"kind":"tool_variants",
            "anchor":{"kind":"header","id":id}}})).unwrap();
        assert_eq!(choices["sections"].as_array().unwrap().len(), 2);
        let touch = choices["sections"][1][0]["action"].clone();
        assert_eq!(touch, json!({"type":"open_settings","page":"touch"}));
        let choices = choices["sections"][0].as_array().unwrap();
        assert_eq!(choices.iter().map(|item| item["label"].as_str().unwrap()).collect::<Vec<_>>(),
            ["Auto", "Draw", "Move canvas", "Off"]);
        assert_eq!(choices.iter().filter(|item| item["selected"] == true).count(), 1);
        assert!(app.full_snapshot()["preferences"].is_null());
        for editing in [false, true] {
            app.action(json!({"type":"customize","action":{"type":"header","action":{"type":"edit","editing":editing}}}));
            let menu = app.request(2, json!({"type":"context","target":{"kind":"header","id":id}})).unwrap();
            let items = menu["sections"].as_array().unwrap().iter().flat_map(|section| section.as_array().unwrap()).collect::<Vec<_>>();
            assert!(!items.is_empty());
            assert!(items.iter().all(|item| !["Auto", "Draw", "Move canvas", "Off"].contains(&item["label"].as_str().unwrap())));
            if editing {
                assert!(items.iter().all(|item| item["action"]["type"] == "customize"));
            } else {
                assert_eq!(items.len(), 1);
                assert_eq!(items[0]["action"], json!({"type":"invoke","command":"customize_workspace_ui"}));
            }
        }
        app.action(json!({"type":"customize","action":{"type":"header","action":{"type":"edit","editing":false}}}));
        assert!(app.full_snapshot()["preferences"].is_null());
        app.action(json!({"type":"activate_header_item","id":id}));
        assert!(!app.full_snapshot()["preferences"].is_null());
        assert_eq!(app.borrow().host.session.state().preferences.page, layer_ui::SettingsPage::Touch);
        app.action(json!({"type":"close_settings"}));
        app.action(touch);
        assert_eq!(app.borrow().host.session.state().preferences.page, layer_ui::SettingsPage::Touch);
    }
}
