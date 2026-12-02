//! Side-button transitions through Wayland, GDK and the real canvas gestures.
use super::*;
use layer_render::CanvasRenderer;

#[test]
#[ignore = "isolated native-input.js --native-test=native_canvas_pen_buttons --tablet"]
fn native_canvas_pen_buttons() {
    let mut d = Driver::new("art.capycanvas.CanvasPenButtons");
    until(
        || {
            d.w.gpu.borrow().as_ref().is_some_and(|g| {
                let engine = g.session.engine();
                engine
                    .backend()
                    .paint_ready(engine.document(), engine.brush(), false)
            })
        },
        "active brush startup",
    );
    let area = d.w.resolved().work_area;
    let p = [area.x + area.width * 0.4, area.y + area.height * 0.5];
    let q = [p[0] + 50., p[1] + 20.];
    let r = [p[0] + 100., p[1]];
    let camera = state(&d.w).camera;
    let stats =
        ui_session(&d.w)
            .engine()
            .backend()
            .stats
            .clone();
    let initial =
        ui_session(&d.w)
            .engine()
            .metrics()
            .committed_strokes;
    let raster = |w: &Workspace| {
        let gpu = w.gpu.borrow();
        let document = gpu.as_ref().unwrap().session.engine().document();
        active_raster(document).clone()
    };
    let paper = raster(&d.w);
    let mut expected = initial;
    // BTN_STYLUS, BTN_STYLUS2 and BTN_STYLUS3 map to middle, right and back.
    for button in [331, 332, 329] {
        for held_before in [false, true] {
            stats.lock().unwrap().pen_routes.clear();
            if held_before {
                d.input.perform(serde_json::json!([
                    {"pen":"move","point":p},
                    {"pen":"button","button":button,"down":true}
                ]));
            }
            d.input.perform(serde_json::json!([
                {"pen":"down","point":p}, {"pen":"move","point":q}
            ]));
            if !held_before {
                d.input.perform(serde_json::json!([
                    {"pen":"button","button":button,"down":true},
                    {"pen":"move","point":r},
                    {"pen":"button","button":button,"down":false}
                ]));
            }
            assert_eq!(
                ui_session(&d.w)
                    .engine()
                    .metrics()
                    .committed_strokes,
                expected,
                "side buttons cannot finish the stroke"
            );
            d.input
                .perform(serde_json::json!([{"pen":"move","point":r}, {"pen":"up"}]));
            if held_before {
                d.input.perform(serde_json::json!([
                    {"pen":"move","point":p},
                    {"pen":"button","button":button,"down":false}
                ]));
            }
            expected += 1;
            assert_eq!(
                ui_session(&d.w)
                    .engine()
                    .metrics()
                    .committed_strokes,
                expected
            );
            assert_eq!(state(&d.w).camera, camera, "pen buttons must not pan");
            let routes = stats.lock().unwrap().pen_routes.clone();
            let phases: Vec<_> = routes
                .iter()
                .filter(|r| r.2 == "send")
                .map(|r| r.1.as_str())
                .collect();
            assert_eq!(phases.first(), Some(&"Down"));
            assert_eq!(phases.last(), Some(&"Up"));
            assert!(
                phases[1..phases.len() - 1].iter().all(|p| *p == "Move"),
                "{phases:?}"
            );
            let painted = raster(&d.w);
            assert_ne!(painted, paper);
            d.w.dispatch(UiAction::Invoke {
                command: CommandId::Undo,
            });
            pump(180);
            assert_eq!(raster(&d.w), paper, "one Undo removes the whole stroke");
            d.w.dispatch(UiAction::Invoke {
                command: CommandId::Redo,
            });
            pump(180);
            assert_eq!(raster(&d.w), painted);
            d.w.dispatch(UiAction::Invoke {
                command: CommandId::Undo,
            });
            pump(180);
        }
    }
    d.w.dispatch(UiAction::Invoke { command: CommandId::KeyboardShortcuts });
    for action in [
        PreferenceAction::OpenActionPicker { trigger: "pen.button.primary".into() },
        PreferenceAction::ChooseAction { id: "hold.eyedropper".into() },
    ] {
        d.w.dispatch(UiAction::Preferences { action });
    }
    d.w.dispatch(UiAction::CloseSettings);
    pump(300);
    assert_eq!(
        state(&d.w).settings.gestures.get("pen.button.primary").map(String::as_str),
        Some("hold.eyedropper")
    );
    let tool = |w: &Workspace| state(w).layer_tools.tool;
    d.input.perform(serde_json::json!([
        {"pen":"move","point":p},
        {"pen":"button","button":331,"down":true}
    ]));
    pump(120);
    assert!(tool(&d.w).picks_color(), "a bound side button samples while held");
    d.input.perform(serde_json::json!([{"pen":"button","button":331,"down":false}]));
    pump(120);
    assert_eq!(tool(&d.w), LayerCanvasTool::Paint);
    d.input.perform(serde_json::json!([
        {"pen":"down","point":p}, {"pen":"move","point":q},
        {"pen":"button","button":331,"down":true},
        {"pen":"move","point":r}
    ]));
    assert_eq!(tool(&d.w), LayerCanvasTool::Paint, "the stroke keeps its tool");
    d.input.perform(serde_json::json!([{"pen":"up"}]));
    pump(250);
    assert_eq!(
        ui_session(&d.w).engine().metrics().committed_strokes,
        expected + 1,
        "a bound side button cannot split the stroke"
    );
    assert!(tool(&d.w).picks_color(), "the hold applies after the stroke");
    d.input.perform(serde_json::json!([{"pen":"move","point":p}, {"pen":"button","button":331,"down":false}]));
    pump(120);
    assert_eq!(tool(&d.w), LayerCanvasTool::Paint);
    d.input.perform(serde_json::json!([{"pen":"leave"}]));
    // The actual mouse still owns middle/right navigation.
    for button in [274, 273] {
        let before = state(&d.w).camera;
        d.input.perform(serde_json::json!([
            {"point":p}, {"down":true,"button":button},
            {"point":q}, {"down":false,"button":button}
        ]));
        assert_ne!(state(&d.w).camera.translation, before.translation);
    }
    d.finish();
}

#[test]
#[ignore = "isolated native-input.js --native-test=native_canvas_touch_taps --tablet"]
fn native_canvas_touch_taps() {
    let mut d = Driver::new("art.capycanvas.CanvasTouchTaps");
    let area = d.w.resolved().work_area;
    let p = [area.x + area.width * 0.4, area.y + area.height * 0.5];
    let q = [p[0] + 60., p[1] + 10.];
    let history = |w: &Workspace| {
        let gpu = w.gpu.borrow();
        gpu.as_ref().unwrap().session.engine().document().revision
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while !d.w.gpu.borrow().as_ref().is_some_and(|g| {
        let engine = g.session.engine();
        engine.backend().paint_ready(engine.document(), engine.brush(), false)
    }) {
        assert!(Instant::now() < deadline, "active brush startup");
        pump(20);
    }
    d.input.perform(serde_json::json!([{"pen":"down","point":p}, {"pen":"move","point":q}, {"pen":"up"}, {"pen":"leave"}]));
    pump(300);
    assert!(ui_session(&d.w).command(CommandId::Undo).enabled);
    let painted = history(&d.w);
    let camera = state(&d.w).camera;
    let tap = |d: &mut Driver, fingers: usize| {
        let points: Vec<_> = (0..fingers).map(|i| [p[0] + 90. * i as f32, p[1] + 40.]).collect();
        let mut events: Vec<_> = points
            .iter()
            .enumerate()
            .map(|(slot, point)| serde_json::json!({"touch":"down","slot":slot,"point":point}))
            .collect();
        events.extend((0..fingers).map(|slot| serde_json::json!({"touch":"up","slot":slot})));
        d.input.perform(serde_json::Value::Array(events));
        pump(250);
    };
    tap(&mut d, 2);
    assert!(!ui_session(&d.w).command(CommandId::Undo).enabled, "two-finger tap undoes");
    assert_ne!(history(&d.w), painted);
    tap(&mut d, 3);
    assert!(ui_session(&d.w).command(CommandId::Undo).enabled, "three-finger tap redoes");
    assert_eq!(state(&d.w).camera.translation, camera.translation);
    assert_eq!(state(&d.w).camera.zoom, camera.zoom);
    d.input.perform(serde_json::json!([
        {"touch":"down","slot":0,"point":p},
        {"touch":"down","slot":1,"point":[p[0] + 120., p[1]]},
        {"touch":"move","slot":1,"point":[p[0] + 220., p[1] + 40.]},
        {"touch":"up","slot":1},
        {"touch":"up","slot":0}
    ]));
    pump(250);
    assert!(ui_session(&d.w).command(CommandId::Undo).enabled, "a pinch is not a tap");
    assert_ne!(state(&d.w).camera.zoom, camera.zoom);
    d.finish();
}

#[test]
#[ignore = "isolated native-input.js --native-test=native_canvas_quick_pinch_and_held_history --tablet"]
fn native_canvas_quick_pinch_and_held_history() {
    let mut d = Driver::new("art.capycanvas.CanvasQuickPinchHeldHistory");
    let area = d.w.resolved().work_area;
    let center = [area.x + area.width * 0.5, area.y + area.height * 0.5];
    let pinch = |d: &mut Driver, outward: bool| {
        let (from, to) = if outward { (50., 100.) } else { (100., 50.) };
        d.input.perform(serde_json::json!([
            {"touch":"down","slot":0,"point":[center[0] - from, center[1]]},
            {"touch":"down","slot":1,"point":[center[0] + from, center[1]]},
            {"touch":"move","slot":0,"point":[center[0] - to, center[1]]},
            {"touch":"move","slot":1,"point":[center[0] + to, center[1]]},
            {"touch":"up","slot":0}, {"touch":"up","slot":1}
        ]));
    };
    let preferences = |d: &mut Driver, fit: bool, restore: bool| {
        d.w.dispatch(UiAction::OpenSettings { page: SettingsPage::Touch });
        until(|| d.w.preferences.dialog.is_mapped(), "Touch preferences open");
        pump(200);
        for (name, expected) in [("setting-quick-pinch-fit", fit), ("setting-quick-pinch-restore", restore)] {
            let row = named::<adw::SwitchRow>(d.w.preferences.dialog.upcast_ref(), name);
            if row.is_active() != expected {
                assert!(row.grab_focus());
                d.input.key(0x20);
                assert_eq!(row.is_active(), expected, "native switch {name}");
            }
        }
        until(|| crate::preferences::load().unwrap().is_some_and(|saved| saved.quick_pinch_fit == fit && saved.quick_pinch_restore == restore), "quick pinch preferences persist");
        assert_eq!(state(&d.w).settings.quick_pinch_fit, fit);
        assert_eq!(state(&d.w).settings.quick_pinch_restore, restore);
        d.w.preferences.dialog.close();
        until(|| !d.w.preferences.dialog.is_mapped() && !state(&d.w).settings_open && d.w.window.is_active()
            && d.w.window.pick(center[0] as f64, center[1] as f64, gtk::PickFlags::DEFAULT).is_some_and(|hit| hit == d.w.area || hit.is_ancestor(&d.w.area)),
            "Canvas preferences close and return the native canvas hit target before touch navigation");
    };
    let count = |d: &Driver| state(&d.w).layers.len();
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        preferences(&mut d, false, true);
        d.w.dispatch(UiAction::SetZoom { zoom: 2. });
        d.w.dispatch(UiAction::SetRotation { rotation: 0.7 });
        pump(150);
        pinch(&mut d, false);
        assert!((state(&d.w).camera.zoom - 1.).abs() < 0.001, "{theme:?}: disabled quick fit preserves pinch zoom");
        assert!((state(&d.w).camera.rotation - 0.7).abs() < 0.001);
        preferences(&mut d, true, false);
        d.w.dispatch(UiAction::SetZoom { zoom: 2. });
        d.w.dispatch(UiAction::SetRotation { rotation: 0.7 });
        pump(150);
        pinch(&mut d, false);
        assert_eq!(state(&d.w).camera.rotation, 0., "{theme:?}: reenabling quick fit straightens; camera={:?}, settings=({}, {})", state(&d.w).camera, state(&d.w).settings.quick_pinch_fit, state(&d.w).settings.quick_pinch_restore);
        let fitted_zoom = state(&d.w).camera.zoom;
        pinch(&mut d, true);
        assert!((state(&d.w).camera.zoom / fitted_zoom - 2.).abs() < 0.001, "{theme:?}: disabled restore preserves pinch zoom");
        assert_eq!(state(&d.w).camera.rotation, 0.);
        preferences(&mut d, true, true);
        d.w.dispatch(UiAction::SetZoom { zoom: 2. });
        d.w.dispatch(UiAction::SetRotation { rotation: 0.7 });
        if !state(&d.w).camera.flipped[0] { d.w.dispatch(UiAction::Invoke { command: CommandId::FlipHorizontal }); }
        pump(150);
        let before = state(&d.w).camera.view();
        let revision = ui_session(&d.w).engine().document().revision;
        pinch(&mut d, false);
        let mut fitted = state(&d.w).camera;
        assert_eq!(fitted.flipped, [true, false], "{theme:?}: quick pinch keeps reflection");
        assert_eq!(fitted.rotation, 0., "{theme:?}: quick pinch straightens; camera={fitted:?}, settings=({}, {})", state(&d.w).settings.quick_pinch_fit, state(&d.w).settings.quick_pinch_restore);
        fitted.fit(ui_session(&d.w).engine().document().composition().size);
        assert_eq!(state(&d.w).camera.view(), fitted.view(), "{theme:?}: quick pinch fits");
        pinch(&mut d, true);
        for (actual, expected) in state(&d.w).camera.view().document_to_surface.into_iter().zip(before.document_to_surface) {
            assert!((actual - expected).abs() < 0.001, "{theme:?}: reverse pinch restores {actual} != {expected}");
        }
        assert_eq!(ui_session(&d.w).engine().document().revision, revision);
        let base = count(&d);
        for _ in 0..3 { d.w.dispatch(UiAction::Invoke { command: CommandId::AddLayer }); }
        pump(150);
        assert_eq!(count(&d), base + 3);
        for (fingers, expected) in [(2, base), (3, base + 3)] {
            let down: Vec<_> = (0..fingers).map(|slot| serde_json::json!({
                "touch":"down", "slot":slot, "point":[center[0] + (slot as f32 - 1.) * 70., center[1]]
            })).collect();
            d.input.perform(serde_json::Value::Array(down));
            pump(1000);
            assert_eq!(count(&d), expected, "{theme:?}: {fingers} held fingers repeat history before release");
            let revision = ui_session(&d.w).engine().document().revision;
            let up: Vec<_> = (0..fingers).map(|slot| serde_json::json!({"touch":"up","slot":slot})).collect();
            d.input.perform(serde_json::Value::Array(up));
            pump(200);
            assert_eq!(ui_session(&d.w).engine().document().revision, revision, "{theme:?}: release adds no tap");
        }
        for _ in 0..3 { d.w.dispatch(UiAction::Invoke { command: CommandId::Undo }); }
        pump(100);
    }
    d.finish();
}

#[test]
#[ignore = "isolated native-input.js --native-test=native_three_finger_scrub --tablet"]
fn native_three_finger_scrub() {
    let mut d = Driver::new("art.capycanvas.ThreeFingerScrub");
    let history = |w: &Workspace| ui_session(w).engine().document().revision;
    until(|| d.w.gpu.borrow().as_ref().is_some_and(|g| {
        let engine = g.session.engine();
        engine.backend().paint_ready(engine.document(), engine.brush(), false)
    }), "active brush startup");
    let pixels = |w: &Workspace| w.document_pixels(9100).unwrap().bytes;
    let area = d.w.resolved().work_area;
    let p = [area.x + area.width * 0.45, area.y + area.height * 0.5];
    let blank = pixels(&d.w);
    d.input.perform(serde_json::json!([
        {"pen":"down","point":p}, {"pen":"move","point":[p[0] + 80., p[1] + 30.]},
        {"pen":"up"}, {"pen":"leave"}
    ]));
    pump(300);
    let painted = pixels(&d.w);
    assert!(painted != blank, "native pen paints the active layer");
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        for axis in [[1., 0.], [0., 1.], [0.6, 0.8]] {
            let camera = state(&d.w).camera;
            let points = [[p[0] - 35., p[1] - 35.], p, [p[0] + 35., p[1] + 35.]];
            let mut events: Vec<_> = points.iter().enumerate().map(|(slot, point)|
                serde_json::json!({"touch":"down","slot":slot,"point":point})).collect();
            for distance in [90., -90., 90.] {
                events.extend(points.iter().enumerate().map(|(slot, point)|
                    serde_json::json!({"touch":"move","slot":slot,"point":[point[0] + axis[0] * distance, point[1] + axis[1] * distance]})));
            }
            d.input.perform(serde_json::Value::Array(events));
            pump(200);
            assert!(pixels(&d.w) == blank, "{theme:?}/{axis:?}: scrub clears before lift");
            let after_clear = history(&d.w);
            let mut ending = Vec::new();
            for distance in [-90., 90.] {
                ending.extend(points.iter().enumerate().map(|(slot, point)|
                    serde_json::json!({"touch":"move","slot":slot,"point":[point[0] + axis[0] * distance, point[1] + axis[1] * distance]})));
            }
            ending.extend((0..3).map(|slot| serde_json::json!({"touch":"up","slot":slot})));
            d.input.perform(serde_json::Value::Array(ending));
            assert_eq!(history(&d.w), after_clear, "held scrub clears once");
            assert_eq!(state(&d.w).camera.translation, camera.translation, "scrub preserves pan");
            assert_eq!(state(&d.w).camera.zoom, camera.zoom, "scrub preserves zoom");
            assert_eq!(state(&d.w).camera.rotation, camera.rotation, "scrub preserves rotation");
            d.w.dispatch(UiAction::Invoke { command: CommandId::Undo });
            pump(200);
            assert!(pixels(&d.w) == painted, "one Undo restores all cleared pixels");
            d.w.dispatch(UiAction::Invoke { command: CommandId::Redo });
            pump(200);
            assert!(pixels(&d.w) == blank, "Redo clears again");
            d.w.dispatch(UiAction::Invoke { command: CommandId::Undo });
            pump(200);
        }
    }
    d.finish();
}

#[test]
#[ignore = "isolated native-input.js --native-test=native_remote_keys"]
fn native_remote_keys() {
    let mut d = Driver::new("art.capycanvas.RemoteKeys");
    let enabled = |w: &Workspace, command| ui_session(w).command(command).enabled;
    d.w.dispatch(UiAction::Invoke { command: CommandId::KeyboardShortcuts });
    d.w.dispatch(UiAction::Preferences {
        action: PreferenceAction::BeginShortcut { id: CommandId::Undo.shortcut_id() },
    });
    for pressed in [true, false] {
        d.w.interact(crate::input::key_input(gdk::Key::AudioPlay, 0, pressed, gdk::ModifierType::empty(), false, None));
    }
    d.w.dispatch(UiAction::Preferences { action: PreferenceAction::ConfirmShortcut { replace: true } });
    d.w.dispatch(UiAction::CloseSettings);
    pump(120);
    assert!(state(&d.w).settings.shortcuts[&CommandId::Undo.shortcut_id()].iter().any(|c| c.key == "mediaplaypause"));
    d.w.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
    pump(120);
    assert!(enabled(&d.w, CommandId::Undo) && !enabled(&d.w, CommandId::Redo));
    d.input.perform(serde_json::json!([{"key":0x1008ff14,"down":true},{"key":0x1008ff14,"down":false}]));
    pump(250);
    assert!(enabled(&d.w, CommandId::Redo), "a remote's media key undoes");
    d.finish();
}

#[test]
#[ignore = "isolated native-input.js --native-test=native_canvas_cursor_on_pointer_enter"]
fn native_canvas_cursor_on_pointer_enter() {
    let mut d = Driver::new("art.capycanvas.CanvasCursorEnter");
    let area = d.w.resolved().work_area;
    assert!(ui_session_mut(&d.w).canvas_cursor().is_none());
    d.input.perform(serde_json::json!([{"point": [area.x + area.width * 0.4, area.y + area.height * 0.5]}]));
    assert!(
        ui_session_mut(&d.w).canvas_cursor().is_some_and(|cursor| !cursor.segments.is_empty()),
        "the pointer entering the canvas shows the canvas cursor"
    );
    d.finish();
}

#[test]
#[ignore = "isolated native-input.js --native-test=native_canvas_pen_enter_keeps_pen_hover --tablet"]
fn native_canvas_pen_enter_keeps_pen_hover() {
    use layer_engine::{ToolKind, recording::{self, Record, StopReason}};
    let mut d = Driver::new("art.capycanvas.CanvasPenEnter");
    until(|| d.w.window.is_active(), "the tablet proxy targets the activated window");
    d.w.dispatch(UiAction::Invoke { command: CommandId::Pen });
    until(|| d.w.gpu.borrow().as_ref().is_some_and(|g| {
        let engine = g.session.engine();
        engine.backend().paint_ready(engine.document(), engine.brush(), false)
    }), "Pen brush ready");
    let area = d.w.resolved().work_area;
    let canvas = [area.x + area.width * 0.4, area.y + area.height * 0.5];
    let chrome = d.point(d.w.header.root.upcast_ref());
    d.w.gpu.borrow_mut().as_mut().unwrap().session.stroke_recording().start("gtk").unwrap();
    d.input.perform(serde_json::json!([{"pen":"move","point":canvas}, {"wait_ms":120}]));
    let cursor = ui_session_mut(&d.w).canvas_cursor();
    assert!(
        cursor.as_ref().is_some_and(|cursor| cursor.segments.iter().any(|s| s.marker <= 1.)),
        "the pen hover shows the brush outline: {:?}",
        cursor.map(|cursor| (cursor.mode, cursor.segments.len()))
    );
    d.input.perform(serde_json::json!([
        {"pen":"move","point":chrome}, {"wait_ms":120},
        {"pen":"move","point":[canvas[0] + 40., canvas[1]]}, {"wait_ms":120},
        {"pen":"leave"}
    ]));
    let bytes = {
        let mut gpu = d.w.gpu.borrow_mut();
        let mut recorder = gpu.as_mut().unwrap().session.stroke_recording();
        recorder.stop(StopReason::Manual);
        recorder.bytes().unwrap()
    };
    let hovers: Vec<_> = recording::read(&bytes[..]).unwrap().into_iter().filter_map(|record| match record {
        Record::Raw { event, .. } if event.phase == PenPhase::Hover => Some(event.tool),
        _ => None,
    }).collect();
    assert!(hovers.contains(&ToolKind::Pen), "{hovers:?}");
    assert!(!hovers.contains(&ToolKind::Mouse), "a pen entering the canvas is not a mouse hover: {hovers:?}");
    d.finish();
}

fn descendants<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> Vec<T> {
    let mut found = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(widget) = stack.pop() {
        if let Ok(typed) = widget.clone().downcast::<T>() {
            found.push(typed);
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            child = current.next_sibling();
            stack.push(current);
        }
    }
    found
}

#[test]
#[ignore = "isolated native-input.js --native-test=native_shortcut_page"]
fn native_shortcut_page() {
    let mut d = Driver::new("art.capycanvas.ShortcutPage");
    let output = std::path::PathBuf::from(std::env::var("LAYER_TEST_ARTIFACTS").unwrap_or_else(|_| "artifacts/ui/shortcut-page".into()));
    std::fs::create_dir_all(&output).unwrap();
    let shot = |d: &Driver, name: &str| {
        pump(400);
        crate::capture(&d.w, output.join(format!("{name}.png")).to_str().unwrap());
    };
    let root = |d: &Driver| d.w.window.clone().upcast::<gtk::Widget>();
    let named = |d: &Driver, name: &str| find_named(&root(d), name).unwrap_or_else(|| panic!("{name}"));
    let page = |d: &Driver| ui_session(&d.w).preferences().unwrap().shortcut_page;
    for _ in 0..4 {
        d.w.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts });
        pump(100);
        d.w.dispatch(UiAction::CloseSettings);
        pump(100);
    }
    d.w.dispatch(UiAction::OpenSettings { page: SettingsPage::Appearance });
    assert_eq!(ui_session(&d.w).preferences().unwrap().pages.iter().map(|page| page.title.as_str()).collect::<Vec<_>>(),
        ["Appearance", "Color", "Touch", "Pen & Mouse", "Keyboard Shortcuts", "About"]);
    for (query, title, expected) in [("pinch", "Quick pinch to fit", SettingsPage::Touch),
        ("two-finger tap", "Two-finger tap", SettingsPage::Touch), ("pan speed", "Scroll pan speed", SettingsPage::Input),
        ("pass through", "Use Pass Through for new groups", SettingsPage::Color)] {
        d.w.dispatch(UiAction::Preferences { action: PreferenceAction::ToggleSearch { open: true } });
        named(&d, "settings-search").downcast::<gtk::SearchEntry>().unwrap().set_text(query);
        until(|| ui_session(&d.w).preferences().is_some_and(|view| view.search_results.iter().any(|result| result.title == title)), "the native settings search publishes its result");
        let sidebar = named(&d, "preferences-sidebar");
        idle_paint(&sidebar);
        let result = mapped_label(&sidebar, title).unwrap();
        assert!(result.width() > 0 && result.height() > 0, "the painted search result has an allocation");
        d.click(&result);
        until(|| ui_session(&d.w).preferences().is_some_and(|view| view.page == expected && view.page_requested && view.query.is_empty()), "the native settings result opens its owning page");
    }
    d.w.dispatch(UiAction::Preferences { action: PreferenceAction::ToggleSearch { open: false } });
    let pass = named(&d, "setting-pass-through-groups");
    pass.grab_focus();
    shot(&d, "color-layers");
    let layers = pass.ancestor(adw::PreferencesGroup::static_type()).unwrap().compute_bounds(&root(&d)).unwrap();
    let profiles = named(&d, "color-profile-library").ancestor(adw::PreferencesGroup::static_type()).unwrap().compute_bounds(&root(&d)).unwrap();
    assert!(profiles.y() + profiles.height() <= layers.y(), "Color ends with Layers: profiles={profiles:?}, layers={layers:?}");
    d.w.dispatch(UiAction::Preferences { action: PreferenceAction::Page { page: SettingsPage::Touch } });
    until(|| named(&d, "setting-finger-drawing").is_mapped(), "Touch settings is mapped");
    idle_paint(&d.w.window);
    assert!(!named(&d, "trigger-pen.button.primary").is_mapped());
    let touch_group = named(&d, "triggers-touch-gestures").downcast::<adw::PreferencesGroup>().unwrap();
    let navigation = named(&d, "setting-rotate-with-two-fingers").ancestor(adw::PreferencesGroup::static_type()).and_downcast::<adw::PreferencesGroup>().unwrap();
    assert_eq!((touch_group.title().as_str(), navigation.title().as_str()), ("Touch gestures", "Navigation"));
    let touch_page = touch_group.ancestor(adw::PreferencesPage::static_type()).unwrap();
    assert_eq!(descendants::<adw::PreferencesGroup>(&touch_page).len(), 2, "Touch has exactly the two shared sections");
    let mut previous = f32::NEG_INFINITY;
    for (index, name) in ["setting-finger-drawing", "trigger-touch.tap.2", "trigger-touch.tap.3", "trigger-touch.tap.4",
        "setting-rotate-with-two-fingers", "setting-quick-pinch-fit", "setting-quick-pinch-restore"].into_iter().enumerate() {
        let row = named(&d, name);
        assert_eq!(row.ancestor(adw::PreferencesGroup::static_type()).unwrap(), if index < 4 { touch_group.clone().upcast::<gtk::Widget>() } else { navigation.clone().upcast::<gtk::Widget>() }, "{name} belongs to its shared section");
        let bounds = row.compute_bounds(&root(&d)).unwrap();
        assert!(bounds.y() > previous, "Touch gestures precede Navigation in native row order");
        previous = bounds.y();
    }
    shot(&d, "touch-settings");
    named(&d, "trigger-touch.tap.4").grab_focus();
    shot(&d, "touch-gestures");
    d.w.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts });
    pump(500);
    let requested_theme = state(&d.w).settings.theme;
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        shot(&d, &format!("categories-{theme:?}").to_lowercase());
    }
    d.w.dispatch(UiAction::SetTheme { theme: requested_theme });
    let filters = named(&d, "shortcut-filters");
    let search = named(&d, "shortcuts-search").downcast::<gtk::SearchEntry>().unwrap();
    let line = filters.compute_bounds(&root(&d)).unwrap();
    let mut left = f32::MIN;
    for name in ["shortcuts-search", "shortcut-context", "shortcut-show"] {
        let b = named(&d, name).compute_bounds(&root(&d)).unwrap();
        assert!((b.y() + b.height() / 2. - (line.y() + line.height() / 2.)).abs() < 2., "{name} is on the filter line");
        assert!(b.x() > left, "{name} follows the previous control");
        left = b.x();
    }
    let keymap = named(&d, "keymap-preset").compute_bounds(&root(&d)).unwrap();
    assert!(keymap.y() < line.y(), "the keymap preset sits above the shortcut search");
    assert!(find_named(&root(&d), "shortcut-command.Undo").is_none_or(|w| !w.is_mapped()), "rows are built on demand");
    named(&d, "shortcut-category-Edit").emit_by_name::<()>("activated", &[]);
    pump(60);
    let navigation = named(&d, "shortcut-navigation").downcast::<adw::NavigationView>().unwrap();
    assert!(named(&d, "shortcut-categories").is_mapped(), "the category list slides away instead of vanishing");
    crate::capture(&d.w, output.join("category-transition.png").to_str().unwrap());
    pump(500);
    assert_eq!(navigation.visible_page_tag().as_deref(), Some("category"));
    assert!(named(&d, "dialog-start").is_visible());
    assert!(named(&d, "shortcut-command.Undo").is_mapped() && !named(&d, "shortcut-categories").is_mapped());
    shot(&d, "category-edit");
    named(&d, "dialog-start").emit_by_name::<()>("clicked", &[]);
    pump(500);
    assert!(named(&d, "shortcut-categories").is_mapped());
    assert_eq!(navigation.visible_page_tag().as_deref(), Some("shortcuts"));
    named(&d, "shortcut-category-Edit").emit_by_name::<()>("activated", &[]);
    pump(500);
    navigation.pop();
    pump(500);
    assert!(page(&d).category.is_none(), "native back navigation returns to the categories");
    named(&d, "shortcut-category-View").grab_focus();
    d.input.perform(serde_json::json!([{"key":0xff0d,"down":true},{"key":0xff0d,"down":false}]));
    pump(500);
    assert_eq!(page(&d).category.as_deref(), Some("View"));
    d.input.perform(serde_json::json!([{"key":0xff1b,"down":true},{"key":0xff1b,"down":false}]));
    pump(500);
    assert!(page(&d).category.is_none() && state(&d.w).settings_open, "Escape leaves the category, not Preferences");
    named(&d, "shortcut-category-Brush presets").emit_by_name::<()>("activated", &[]);
    shot(&d, "category-brush-presets");
    named(&d, "dialog-start").emit_by_name::<()>("clicked", &[]);
    search.set_text("pencil");
    pump(400);
    assert!(named(&d, "shortcut-brush.2").is_mapped() && named(&d, "shortcut-command.Pencil").is_mapped());
    shot(&d, "search-pencil");
    search.set_text("z");
    pump(400);
    assert!(named(&d, "shortcut-command.Undo").is_mapped());
    assert!(find_named(&root(&d), "shortcut-command.ZoomIn").is_none_or(|w| !w.is_mapped()), "one letter finds keys, not names");
    shot(&d, "search-letter");
    search.set_text("");
    pump(300);
    search.grab_focus();
    pump(100);
    d.input.perform(serde_json::json!([{"key":0xffe3,"down":true},{"key":0x7a,"down":true},{"key":0x7a,"down":false},{"key":0xffe3,"down":false}]));
    pump(400);
    assert_eq!(page(&d).key.as_deref(), Some("Ctrl+Z"), "pressing a shortcut in search looks it up");
    assert!(named(&d, "shortcut-command.Undo").is_mapped());
    assert!(find_named(&root(&d), "shortcut-command.Redo").is_none_or(|w| !w.is_mapped()));
    shot(&d, "key-search");
    let editor = |d: &Driver| ui_session(&d.w).preferences().unwrap().shortcut_editor;
    let recording = |d: &Driver| find_named(&root(d), "shortcut-recording").is_some_and(|w| w.is_mapped());
    let key = |d: &mut Driver, code: u32| {
        d.input.perform(serde_json::json!([{"key":code,"down":true},{"key":code,"down":false}]));
        pump(300);
    };
    named(&d, "shortcut-command.Undo").emit_by_name::<()>("activated", &[]);
    pump(400);
    assert!(named(&d, "shortcut-editor").is_mapped());
    assert!(find_named(&root(&d), "shortcut-capture").is_none(), "recording happens inside the editor");
    let before = editor(&d).unwrap().bindings;
    shot(&d, "editor");
    named(&d, "add-shortcut").emit_by_name::<()>("activated", &[]);
    pump(300);
    assert!(recording(&d));
    shot(&d, "editor-recording");
    named(&d, "cancel-shortcut").downcast::<gtk::Button>().unwrap().emit_clicked();
    pump(300);
    assert!(!recording(&d) && named(&d, "add-shortcut").is_mapped());
    named(&d, "add-shortcut").emit_by_name::<()>("activated", &[]);
    pump(300);
    named(&d, "remove-shortcut-0").grab_focus();
    key(&mut d, 0xffc2);
    assert_eq!(state(&d.w).preferences.capture.as_ref().map(|c| c.shortcut.as_str()), Some("F5"), "recording after a cancel still hears keys, whatever has focus");
    shot(&d, "editor-captured");
    named(&d, "confirm-shortcut").downcast::<gtk::Button>().unwrap().emit_clicked();
    pump(300);
    let mut expected = before.clone();
    expected.push("F5".into());
    assert_eq!(editor(&d).unwrap().bindings, expected, "adding keeps the existing shortcuts");
    named(&d, "add-shortcut").emit_by_name::<()>("activated", &[]);
    pump(300);
    key(&mut d, 0x65);
    let conflict = state(&d.w).preferences.capture.as_ref().and_then(|c| c.conflict.clone());
    assert_eq!(conflict.as_deref(), Some("Eraser"), "keys reach the sheet after it rebuilds");
    let confirm = named(&d, "confirm-shortcut").downcast::<gtk::Button>().unwrap();
    assert_eq!(confirm.label().as_deref(), Some(if conflict.is_some() { "Reassign" } else { "Add" }));
    shot(&d, "editor-conflict");
    key(&mut d, 0xff1b);
    assert!(!recording(&d) && named(&d, "shortcut-editor").is_mapped(), "Escape cancels recording, not the editor: capture={:?} editor={:?} error={:?}", state(&d.w).preferences.capture, editor(&d).map(|e| e.id), state(&d.w).preferences.error);
    named(&d, "remove-shortcut-1").downcast::<gtk::Button>().unwrap().emit_clicked();
    pump(300);
    assert_eq!(editor(&d).unwrap().bindings, before);
    key(&mut d, 0xff1b);
    pump(300);
    assert!(editor(&d).is_none() && find_named(&root(&d), "shortcut-editor").is_none_or(|w| !w.is_mapped()));
    let modifier = |d: &Driver| ui_session(&d.w).preferences().unwrap().modifier_editor;
    search.set_text("");
    pump(300);
    named(&d, "shortcut-category-Modifier keys").emit_by_name::<()>("activated", &[]);
    pump(500);
    assert!(named(&d, "modifier-Space").is_mapped() && named(&d, "modifier-Alt").is_mapped());
    shot(&d, "modifier-keys");
    named(&d, "modifier-Alt").emit_by_name::<()>("activated", &[]);
    pump(60);
    crate::capture(&d.w, output.join("modifier-transition.png").to_str().unwrap());
    pump(500);
    let navigation = named(&d, "shortcut-navigation").downcast::<adw::NavigationView>().unwrap();
    assert_eq!(navigation.visible_page_tag().as_deref(), Some("modifier"), "a modifier key slides in instead of a popup");
    assert!(find_named(&root(&d), "modifier-key").is_none_or(|w| !w.is_mapped()));
    assert_eq!(modifier(&d).unwrap().label, "Alt");
    shot(&d, "modifier-alt");
    named(&d, "modifier-same").downcast::<adw::SwitchRow>().unwrap().set_active(false);
    pump(400);
    assert_eq!(
        modifier(&d).unwrap().actions.len(),
        page(&d).contexts.iter().filter(|c| c.category.is_some()).count(),
        "one row per kind of tool"
    );
    shot(&d, "modifier-alt-per-tool");
    named(&d, "modifier-action-selection").emit_by_name::<()>("activated", &[]);
    pump(400);
    assert!(named(&d, "action-picker").is_mapped());
    let description = named(&d, "action-picker-description").downcast::<gtk::Label>().unwrap();
    assert!(description.is_mapped() && description.text().starts_with("Holding Alt"), "the description sits below the title bar");
    shot(&d, "modifier-picker");
    key(&mut d, 0xff1b);
    pump(300);
    assert!(ui_session(&d.w).preferences().unwrap().shortcut_page.picker.is_none(), "Escape closes the picker");
    assert!(named(&d, "modifier-page").is_mapped(), "and stays on the key's page");
    named(&d, "modifier-action-selection").emit_by_name::<()>("activated", &[]);
    pump(400);
    named(&d, "action-command.Move").emit_by_name::<()>("activated", &[]);
    pump(400);
    let alt = state(&d.w).settings.hold_keys.clone().unwrap().into_iter().find(|h| h.key.key == "alt").unwrap();
    assert_eq!(alt.actions.get(&ToolCategory::Selection).map(String::as_str), Some("command.Move"));
    shot(&d, "modifier-alt-selection");
    named(&d, "dialog-start").emit_by_name::<()>("clicked", &[]);
    pump(500);
    assert!(modifier(&d).is_none() && navigation.visible_page_tag().as_deref() == Some("category"));
    named(&d, "add-modifier-key").emit_by_name::<()>("activated", &[]);
    pump(400);
    key(&mut d, 0xffe9);
    assert!(state(&d.w).preferences.capture.as_ref().is_some_and(|c| c.existing));
    assert_eq!(named(&d, "confirm-shortcut").downcast::<gtk::Button>().unwrap().label().as_deref(), Some("Open"));
    shot(&d, "modifier-existing");
    named(&d, "confirm-shortcut").downcast::<gtk::Button>().unwrap().emit_clicked();
    pump(500);
    assert_eq!(modifier(&d).unwrap().label, "Alt", "an existing key opens instead");
    navigation.pop();
    pump(500);
    assert!(modifier(&d).is_none(), "native back navigation closes the key");
    named(&d, "add-modifier-key").emit_by_name::<()>("activated", &[]);
    pump(400);
    assert!(recording(&d));
    d.input.perform(serde_json::json!([{"key":0xffe3,"down":true},{"key":0x20,"down":true}]));
    pump(300);
    assert_eq!(state(&d.w).preferences.capture.as_ref().map(|c| c.shortcut.as_str()), Some("Ctrl+Space"), "combinations record while held");
    shot(&d, "modifier-new");
    d.input.perform(serde_json::json!([{"key":0x20,"down":false},{"key":0xffe3,"down":false}]));
    pump(300);
    named(&d, "confirm-shortcut").downcast::<gtk::Button>().unwrap().emit_clicked();
    pump(500);
    assert_eq!(modifier(&d).unwrap().label, "Ctrl+Space");
    assert_eq!(navigation.visible_page_tag().as_deref(), Some("modifier"));
    named(&d, "modifier-action-all").emit_by_name::<()>("activated", &[]);
    pump(400);
    named(&d, "action-command.Pencil").emit_by_name::<()>("activated", &[]);
    pump(400);
    shot(&d, "modifier-ctrl-space");
    named(&d, "dialog-start").emit_by_name::<()>("clicked", &[]);
    pump(500);
    shot(&d, "modifier-keys-added");
    named(&d, "dialog-start").emit_by_name::<()>("clicked", &[]);
    pump(500);
    search.set_text("space");
    pump(400);
    assert!(named(&d, "modifier-results").is_mapped(), "search finds modifier keys");
    shot(&d, "search-modifier");
    search.set_text("");
    pump(300);
    let show = named(&d, "shortcut-show").downcast::<gtk::DropDown>().unwrap();
    let shows: Vec<_> = (0..show.model().unwrap().n_items())
        .map(|i| show.model().unwrap().item(i).and_downcast::<gtk::StringObject>().unwrap().string().to_string())
        .collect();
    assert_eq!(shows, ["All actions", "With shortcuts", "Customized"]);
    show.set_selected(2);
    pump(300);
    assert!(named(&d, "modifier-results").is_mapped(), "customized modifier keys are listed");
    shot(&d, "customized-modifiers");
    d.w.dispatch(UiAction::Preferences { action: PreferenceAction::ResetAllShortcuts });
    pump(300);
    assert!(named(&d, "shortcut-empty").is_mapped());
    shot(&d, "empty-customized");
    show.set_selected(1);
    pump(300);
    assert!(named(&d, "shortcut-command.Undo").is_mapped());
    show.set_selected(0);
    let context = named(&d, "shortcut-context").downcast::<gtk::DropDown>().unwrap();
    let selection = (0..context.model().unwrap().n_items())
        .position(|i| context.model().unwrap().item(i).and_downcast::<gtk::StringObject>().unwrap().string() == "Selection tools")
        .unwrap();
    context.set_selected(selection as u32);
    pump(400);
    assert!(page(&d).context.is_some());
    shot(&d, "context-selection");
    context.set_selected(0);
    pump(200);
    d.w.dispatch(UiAction::Preferences { action: PreferenceAction::Page { page: SettingsPage::Input } });
    until(|| named(&d, "trigger-pen.button.primary").is_mapped(), "Pen & Mouse settings is mapped");
    let pen = named(&d, "trigger-pen.button.primary");
    assert!(!named(&d, "trigger-touch.tap.2").is_mapped());
    assert!(named(&d, "trigger-pen.button.tertiary").is_mapped() && named(&d, "setting-eraser-tool").is_mapped());
    assert!(named(&d, "setting-wheel-behavior").is_mapped() && named(&d, "setting-pan-speed").is_mapped() && named(&d, "setting-zoom-speed").is_mapped());
    shot(&d, "pen-and-mouse");
    pen.grab_focus();
    shot(&d, "pen-and-mouse-buttons");
    let eraser = named(&d, "setting-eraser-tool").downcast::<adw::ComboRow>().unwrap();
    eraser.set_selected(1);
    pump(300);
    assert_eq!(state(&d.w).settings.eraser_end.tool, Some(CommandId::Eraser));
    assert!(!named(&d, "setting-eraser-erase").is_visible(), "the Eraser always erases");
    eraser.set_selected(0);
    pump(300);
    named(&d, "setting-eraser-tool").grab_focus();
    shot(&d, "pen-and-mouse-eraser");
    pen.emit_by_name::<()>("activated", &[]);
    pump(500);
    let input = named(&d, "input-navigation").downcast::<adw::NavigationView>().unwrap();
    assert_eq!(input.visible_page_tag().as_deref(), Some("pen-button"), "a pen button slides in");
    shot(&d, "pen-button");
    named(&d, "pen-button-same").downcast::<adw::SwitchRow>().unwrap().set_active(false);
    pump(400);
    named(&d, "pen-button-action-drawing").emit_by_name::<()>("activated", &[]);
    pump(400);
    assert!(named(&d, "action-picker").is_mapped());
    shot(&d, "action-picker");
    named(&d, "action-picker-search").downcast::<gtk::SearchEntry>().unwrap().set_text("pencil");
    pump(400);
    shot(&d, "action-picker-search");
    named(&d, "action-command.Pencil").emit_by_name::<()>("activated", &[]);
    pump(300);
    named(&d, "pen-button-action-selection").emit_by_name::<()>("activated", &[]);
    pump(400);
    named(&d, "action-picker-search").downcast::<gtk::SearchEntry>().unwrap().set_text("undo");
    pump(300);
    named(&d, "action-command.Undo").emit_by_name::<()>("activated", &[]);
    pump(300);
    let actions = state(&d.w).settings.pen_buttons.get("pen.button.primary").cloned().unwrap();
    assert_eq!(actions.get(&ToolCategory::Drawing).map(String::as_str), Some("command.Pencil"));
    assert_eq!(actions.get(&ToolCategory::Selection).map(String::as_str), Some("command.Undo"));
    shot(&d, "pen-button-per-tool");
    named(&d, "dialog-start").emit_by_name::<()>("clicked", &[]);
    pump(500);
    assert_eq!(input.visible_page_tag().as_deref(), Some("input"));
    let action = named(&d, "trigger-pen.button.primary").downcast::<adw::ActionRow>().unwrap();
    assert!(descendants::<gtk::Label>(action.upcast_ref()).iter().any(|l| l.text() == "Depends on the tool"));
    named(&d, "trigger-pen.button.primary").grab_focus();
    shot(&d, "pen-and-mouse-pencil");
    assert!(find_named(&root(&d), "action-picker").is_none_or(|w| !w.is_mapped()));
    d.w.dispatch(UiAction::Preferences { action: PreferenceAction::Page { page: SettingsPage::Shortcuts } });
    let combo = named(&d, "keymap-preset").downcast::<adw::ComboRow>().unwrap();
    let titles: Vec<_> = (0..combo.model().unwrap().n_items())
        .map(|i| combo.model().unwrap().item(i).and_downcast::<gtk::StringObject>().unwrap().string().to_string())
        .collect();
    combo.set_selected(titles.iter().position(|t| t == "Krita Style").unwrap() as u32);
    pump(200);
    assert_eq!(state(&d.w).settings.keymap.as_ref().map(|k| k.id.as_str()), Some("krita"));
    d.w.dispatch(UiAction::Preferences { action: PreferenceAction::KeymapDetails { open: true } });
    pump(400);
    assert!(named(&d, "keymap-details").is_mapped());
    shot(&d, "keymap-differences");
    d.w.dispatch(UiAction::Preferences { action: PreferenceAction::KeymapDetails { open: false } });
    pump(300);
    let text = serde_json::json!({"format": "capycanvas-keymap", "version": 1, "keymap": {"id": "photoshop", "revision": 1}}).to_string();
    let settings = gtk::Settings::default().unwrap();
    let animations = settings.is_gtk_enable_animations();
    settings.set_gtk_enable_animations(false);
    for theme in [Theme::Light, Theme::Dark] {
        d.w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        combo.set_selected(titles.iter().position(|title| title == "Krita Style").unwrap() as u32);
        let original_keymap = state(&d.w).settings.keymap;
        for response in ["cancel", "import"] {
            d.w.dispatch(UiAction::Preferences { action: PreferenceAction::ImportKeymap { text: text.clone() } });
            until(|| d.w.window.visible_dialog().is_some_and(|alert| alert.is::<adw::AlertDialog>()
                && alert.is_mapped() && alert.width() > 0 && alert.height() > 0), "the keymap confirmation is allocated");
            let alert = d.w.window.visible_dialog().unwrap().downcast::<adw::AlertDialog>().unwrap();
            shot(&d, &format!("keymap-import-{theme:?}-{response}").to_lowercase());
            let button = find_button(alert.upcast_ref(), &alert.response_label(response)).unwrap();
            d.click(button.upcast_ref());
            until(|| !alert.is_mapped() && alert.parent().is_none()
                && ui_session(&d.w).preferences().unwrap().keymap.import.is_none(), "the native response detaches its confirmation");
            assert_eq!(d.w.window.visible_dialog().as_ref(), Some(&d.w.preferences.dialog));
            if response == "cancel" { assert_eq!(state(&d.w).settings.keymap, original_keymap, "Cancel preserves the current keymap"); }
        }
        assert_eq!(state(&d.w).settings.keymap.as_ref().map(|keymap| keymap.id.as_str()), Some("photoshop"));
    }
    settings.set_gtk_enable_animations(animations);
    combo.set_selected(0);
    pump(200);
    d.finish();
}
