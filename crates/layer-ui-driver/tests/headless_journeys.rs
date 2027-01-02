use accesskit::{Action, ActionRequest, Role, Toggled, TreeId};
use layer_ui::{
    CloseDecision, CommandId, ContactPhase, LayerAction, Panel, Theme, UiAction,
    pending_close_confirm,
};
use layer_ui_kit::components::header::ids::{
    CLOSE_CONFIRM_CANCEL_NODE_ID, CLOSE_CONFIRM_DISCARD_NODE_ID, CLOSE_CONFIRM_SAVE_NODE_ID,
    ROOT_NODE_ID, WINDOW_CLOSE_NODE_ID, ZEN_NODE_ID,
};
use layer_ui_app::{LAYERS_LIST_NODE_ID, TargetQuery};
use layer_ui_driver::headless::{HeadlessApp, HeadlessAppConfig, HeadlessInputDriver};
use layer_ui_driver::protocol::{DriverInput, JourneySession};
use ctk_headless::{
    HeadlessEvent, ImeEvent, KEYSYM_ESCAPE, KeyEvent, KeyModifiers, PresentationMode,
};
use std::time::Duration;

fn rect_center(rect: [f32; 4]) -> [f32; 2] {
    [rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5]
}

fn dispatch_offered(app: &layer_ui_owner::GpuApp, action: UiAction) {
    let snapshot = app.shared.model.snapshot.load_full();
    let controls = &snapshot.as_ref().as_ref().expect("a presented snapshot").controls;
    let offered = layer_ui::ControlSurface::ALL.into_iter().find_map(|surface| controls.wrap_action(surface, action.clone()))
        .unwrap_or_else(|| panic!("no presented control offers {action:?}"));
    app.dispatch(offered).unwrap();
}

fn write_window_png(headless: &HeadlessApp, path: &std::path::Path) {
    let (ext, bgra) = headless.readback_composed_bgra8().unwrap();
    let rgba: Vec<u8> = bgra.as_chunks::<4>().0.iter().flat_map(|px| [px[2], px[1], px[0], px[3]]).collect();
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(file, ext[0], ext[1]);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&rgba).unwrap();
}

#[test]
fn canvas_system_cursor_follows_tools_and_every_input_source() {
    use ctk_headless::{InputPhase, PenPhase, PenTool};
    use ctk_scene::CursorIcon;
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900])).unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let area = headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical;
    let canvas = rect_center(area.map(|v| v as f32));
    let chrome = rect_center(app.target_rect(TargetQuery::Zen).unwrap());
    headless.pointer_move(canvas);
    headless.sync_shell();
    for (command, expected) in [(CommandId::Hand, CursorIcon::Grab), (CommandId::Zoom, CursorIcon::ZoomIn),
        (CommandId::RotateView, CursorIcon::Crosshair), (CommandId::Pen, CursorIcon::Hidden)] {
        app.dispatch(UiAction::Invoke { command }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(3), || app.applied_cursor() == expected),
            "{command:?}: expected {expected:?}, got {:?}", app.applied_cursor());
    }
    let pen = |phase, position_logical| headless.inject(HeadlessEvent::Pen { phase, position_logical,
        pressure: 0.5, tilt_radians: [0.; 2], twist_radians: 0., distance: 0., tool: PenTool::Pen });
    let expect = |case: &str, expected: CursorIcon| {
        for _ in 0..4 {
            headless.advance_ms(16);
            app.query_owner().unwrap();
            app.sync_ui();
            headless.sync_shell();
        }
        assert_eq!(app.applied_cursor(), expected, "{case}");
    };
    headless.pointer_move(chrome);
    expect("mouse over chrome", CursorIcon::Default);
    pen(PenPhase::Hover, canvas);
    expect("screen pen hover after the mouse rests on chrome", CursorIcon::Hidden);
    pen(PenPhase::Down, canvas);
    for step in 1..6 { headless.advance_ms(16); pen(PenPhase::Move, [canvas[0] + step as f32 * 6., canvas[1]]); headless.sync_shell(); }
    expect("screen pen drawing with Automatic shape and outline hidden while painting", CursorIcon::Hidden);
    pen(PenPhase::Up, [canvas[0] + 30., canvas[1]]);
    expect("screen pen lift", CursorIcon::Hidden);
    headless.inject(HeadlessEvent::PenLeave);
    expect("screen pen proximity out over the canvas", CursorIcon::Hidden);
    headless.inject(HeadlessEvent::Touch { slot: 2, phase: InputPhase::Down, position_logical: canvas });
    expect("nonpainting touch on the canvas", CursorIcon::Hidden);
    headless.inject(HeadlessEvent::Touch { slot: 2, phase: InputPhase::Up, position_logical: canvas });
    headless.pointer_press(ctk_headless::MouseButton::Primary, canvas);
    headless.pointer_move(chrome);
    expect("mouse stroke dragged over chrome", CursorIcon::Hidden);
    headless.inject(HeadlessEvent::PointerButton { button: ctk_headless::MouseButton::Primary, pressed: false });
    expect("mouse stroke released over chrome, before any further motion", CursorIcon::Default);
    headless.close();
}

#[test]
fn canvas_hover_outline_yields_to_chrome_and_touch_then_returns() {
    use ctk_headless::{InputPhase, PenPhase, PenTool};

    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900])).unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let settings = layer_ui::Settings {
        finger_drawing: layer_ui::FingerDrawing::Off,
        brush_outline: layer_ui::BrushOutline::Always,
        ..Default::default()
    };
    app.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
    app.dispatch(UiAction::SetBrushSize { value: 48. }).unwrap();
    let area = headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical;
    let a = [(area[0] + area[2] * 0.45).round() as f32, (area[1] + area[3] * 0.5).round() as f32];
    let b = [a[0]+80., a[1]];
    let chrome = rect_center(app.target_rect(TargetQuery::Zen).unwrap());
    assert!(app.blocks_canvas(chrome) && !app.blocks_canvas(a) && !app.blocks_canvas(b));
    let before = app.readback_canvas().unwrap();
    let shows = |point: [f32; 2], visible: bool| {
        let (x, y) = (point[0] as u32, point[1] as u32);
        headless.sync_shell();
        headless.wait_until(Duration::from_secs(2), || {
            headless.advance_ms(16);
            let image = app.readback_canvas().unwrap();
            let changed = (y-32..=y+32).flat_map(|py| (x-32..=x+32).map(move |px| (px,py)))
                .filter(|&(px,py)| {
                    let i = (py * image.stride + px * 4) as usize;
                    image.bytes[i..i+3].iter().zip(&before.bytes[i..i+3]).any(|(a,b)| a.abs_diff(*b)>40)
                }).count();
            if visible { changed >= 14 } else { changed == 0 }
        })
    };
    let mut failures = Vec::new();
    for pen in [false,true] {
        let hover = |point| if pen {
            headless.inject(HeadlessEvent::Pen { phase: PenPhase::Hover, position_logical: point,
                pressure: 0., tilt_radians: [0.;2], twist_radians: 0., distance: 0., tool: PenTool::Pen });
        } else { headless.pointer_move(point); };
        hover(a);
        assert!(shows(a,true), "initial canvas hover, pen={pen}");
        hover(chrome);
        if !shows(a,false) { failures.push((pen,"chrome")); }
        hover(b);
        assert!(shows(b,true) && shows(a,false), "canvas reentry, pen={pen}");
        headless.inject(HeadlessEvent::Touch { slot: 2, phase: InputPhase::Down, position_logical: a });
        if !shows(b,false) { failures.push((pen,"touch")); }
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        app.owner.send(layer_ui_owner::OwnerMsg::LocalWork(Box::new(move || {
            entered_tx.send(()).unwrap();
            resume_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        })));
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        headless.inject(HeadlessEvent::Touch { slot: 2, phase: InputPhase::Up, position_logical: a });
        hover(a);
        headless.sync_shell();
        resume_tx.send(()).unwrap();
        assert!(shows(a,true), "missing reentered outline after touch, pen={pen}");
        assert!(headless.wait_until(Duration::from_secs(3), || app.applied_cursor() == ctk_scene::CursorIcon::Hidden));
        assert!(shows(b,false), "prior outline survives reentry after touch, pen={pen}");
    }
    headless.pointer_move(b);
    assert!(shows(b, true));
    headless.inject(HeadlessEvent::PenLeave);
    assert!(shows(b, true), "late pen proximity loss erased the mouse outline");
    headless.inject(HeadlessEvent::PointerLeave);
    assert!(shows(b, false), "mouse departure retained its outline");
    assert!(failures.is_empty(), "stale composed brush outline after {failures:?} (pen, destination)");
    headless.close();
}

#[test]
fn launch_initial_scene_and_offscreen_pixel_readback() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900]).with_stepped_loops())
        .expect("launch headless app");
    let query = headless
        .wait_ready(Duration::from_secs(30))
        .expect("initial headless readiness");

    assert!(query.startup_complete);
    assert!(query.paint_ready);
    assert!(query.frames_rendered > 0);
    assert!(headless.app().layout().configured);
    assert_eq!(headless.app().layout().logical_size(), [1200, 900]);
    assert!(headless.app().ui_presents() > 0);
    assert!(headless.presentation().main_presents() > 0);
    assert!(headless.canvas().presents() > 0);

    for target in [TargetQuery::MainMenu, TargetQuery::Zen, TargetQuery::SizeSlider] {
        let rect = headless
            .app()
            .target_rect(target)
            .unwrap_or_else(|| panic!("missing target {target:?}"));
        assert!(rect[2] > 0.0 && rect[3] > 0.0, "empty rect for {target:?}: {rect:?}");
        assert!(
            rect[0] >= 0.0
                && rect[1] >= 0.0
                && rect[0] + rect[2] <= 1200.5
                && rect[1] + rect[3] <= 900.5,
            "target {target:?} outside viewport: {rect:?}"
        );
    }

    let (extent, bgra) = headless
        .readback_main_bgra8()
        .expect("main offscreen texture snapshot");
    assert_eq!(extent, [1200, 900]);
    assert_eq!(bgra.len(), (1200 * 900 * 4) as usize);
    let opaque_pixels = bgra.as_chunks::<4>().0.iter().filter(|px| px[3] > 0).count();
    assert!(
        opaque_pixels > 1000,
        "expected rendered offscreen chrome pixels, got {opaque_pixels}"
    );

    headless.close();
}

#[test]
fn dispatch_action_snapshot_and_presented_frame() {
    let headless = HeadlessApp::launch_default().expect("launch headless app");
    let initial = headless
        .wait_ready(Duration::from_secs(30))
        .expect("ready");
    let initial_layers = initial.layer_labels.len();
    assert!(!initial.zen_mode);

    let presents_before = headless.app().ui_presents();
    headless.app().clear_window_frames();
    headless
        .app()
        .dispatch(UiAction::Invoke {
            command: CommandId::AddLayer,
        })
        .expect("dispatch AddLayer");
    headless
        .app()
        .dispatch(UiAction::Invoke {
            command: CommandId::ZenMode,
        })
        .expect("dispatch ZenMode");

    headless
        .wait_ui_present(presents_before, Duration::from_secs(10))
        .expect("UI frame after dispatch");
    let after = headless.wait_idle(Duration::from_secs(10)).expect("idle");
    assert_eq!(after.layer_labels.len(), initial_layers + 1);
    assert!(after.zen_mode);

    let frames = headless.app().window_frames();
    assert!(!frames.is_empty());
    assert!(
        frames.iter().any(|f| f.ui_build_ns > 0),
        "expected recorded ui_build_ns in window frames"
    );

    headless
        .app()
        .dispatch(UiAction::Invoke {
            command: CommandId::ZenMode,
        })
        .expect("restore ZenMode");
    let restored = headless.wait_idle(Duration::from_secs(10)).expect("idle");
    assert!(!restored.zen_mode);

    headless.close();
}

#[test]
fn scripted_slider_drag_updates_brush_and_records_tagged_frames() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1600, 1000]))
        .expect("launch headless app");
    let initial = headless
        .wait_ready(Duration::from_secs(30))
        .expect("ready");
    let size_before = initial.active_brush_diameter;
    let slider = headless
        .app()
        .target_rect(TargetQuery::SizeSlider)
        .expect("slider:size target");
    let vertical = slider[3] > slider[2];
    let center = rect_center(slider);
    let end = if vertical {
        [center[0], (slider[1] + slider[3] * 0.15).max(slider[1] + 2.0)]
    } else {
        [
            (slider[0] + slider[2] * 0.85).min(slider[0] + slider[2] - 2.0),
            center[1],
        ]
    };

    headless.app().clear_window_frames();
    headless.app().clear_action_to_snapshot_ns();
    let down_ns = headless.clock().now_ns();
    headless.touch_drag(0, center, end, 24, 4);
    let drag_ns = down_ns..=headless.clock().now_ns();
    headless.sync_shell();

    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless
                .app()
                .query_owner()
                .is_ok_and(|q| (q.active_brush_diameter - size_before).abs() > 0.5)
        }),
        "slider drag did not change brush diameter from {size_before}"
    );

    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.app().window_frames().iter().any(|f| drag_ns.contains(&f.newest_input_ns))
        }),
        "no presentation reported input from the slider drag at {drag_ns:?}"
    );
    assert!(
        headless.app().window_frames().iter().all(|f| f.presented_ns >= f.newest_input_ns),
        "presented_ns must not precede newest_input_ns"
    );
    assert!(
        !headless.app().action_to_snapshot_ns().is_empty(),
        "expected action_to_snapshot_ns samples from slider drag"
    );

    headless.close();
}

#[test]
fn scripted_scroll_and_fling_journey() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1280, 720]))
        .expect("launch headless app");
    headless
        .wait_ready(Duration::from_secs(30))
        .expect("ready");

    let list = show_brushes_list(&headless);
    let center = rect_center(list);

    headless.app().clear_window_frames();
    for _ in 0..4 {
        let before = headless.app().ui_presents();
        headless.scroll(center, [0.0, 48.0]);
        headless.sync_shell();
        headless
            .wait_ui_present(before, Duration::from_secs(10))
            .expect("scroll step present");
        headless.advance_ms(8);
    }

    let frames_after_scroll = headless.app().window_frames().len();
    let from = [center[0], list[1] + list[3] * 0.75];
    let to = [center[0], list[1] + list[3] * 0.25];
    headless.touch_drag(1, from, to, 12, 4);
    headless.sync_shell();

    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            let frames = headless.app().window_frames();
            frames.len() > frames_after_scroll + 1
                && frames.iter().filter(|f| f.newest_input_ns > 0).count() >= 4
        }),
        "scroll and fling produced insufficient frames"
    );

    headless.close();
}

#[test]
fn scripted_popup_open_present_and_dismiss_journey() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1600, 1000]))
        .expect("launch headless app");
    headless
        .wait_ready(Duration::from_secs(30))
        .expect("ready");

    let menu_rect = headless
        .app()
        .target_rect(TargetQuery::MainMenu)
        .expect("menu:main target");
    let menu_center = rect_center(menu_rect);

    headless.pointer_click(menu_center);
    headless.sync_shell();

    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.app().menu_popup_mapped()
        }),
        "in-window menu did not open and present"
    );

    headless.press_escape();
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || !headless.app().menu_popup_mapped()),
        "menu popup did not dismiss on Escape"
    );

    let zen_rect = headless.app().target_rect(TargetQuery::Zen).expect("zen target");
    headless.pointer_move(rect_center(zen_rect));
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.app().tooltip_popup_mapped()
        }),
        "tooltip popup did not map on hover"
    );

    let area = headless
        .app()
        .query_owner()
        .expect("query owner")
        .work_area_logical;
    headless.pointer_move([
        (area[0] + area[2] * 0.5) as f32,
        (area[1] + area[3] * 0.5) as f32,
    ]);
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            !headless.app().tooltip_popup_mapped()
        }),
        "tooltip popup did not dismiss when moving onto canvas"
    );

    headless.advance_ms(400);
    headless.pointer_click(menu_center);
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || headless.app().menu_popup_mapped()),
        "menu popup did not reopen"
    );
    headless.pointer_click([
        (area[0] + area[2] * 0.5) as f32,
        (area[1] + area[3] * 0.5) as f32,
    ]);
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || !headless.app().menu_popup_mapped()),
        "in-window menu did not dismiss on outside click"
    );

    headless.close();
}

#[test]
fn pen_hover_shows_a_slider_tooltip_and_retires_it_off_the_control() {
    use ctk_headless::{PenPhase, PenTool};
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1600, 1000])).unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let area = headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical;
    let canvas = [(area[0] + area[2] * 0.5) as f32, (area[1] + area[3] * 0.5) as f32];
    let slider = rect_center(app.target_rect(TargetQuery::LayerOpacitySlider).expect("layer opacity slider"));
    let hover = |point| {
        headless.inject(HeadlessEvent::Pen { phase: PenPhase::Hover, position_logical: point,
            pressure: 0., tilt_radians: [0.; 2], twist_radians: 0., distance: 0., tool: PenTool::Pen });
        headless.sync_shell();
    };
    let caption = layer_ui::Localizer::shared(layer_ui::UiLanguage::English).text(layer_ui::MessageId::RESOURCES_OPACITY);
    let tooltip = || headless.accessibility().latest_tree()
        .and_then(|tree| tree.nodes.into_iter().find(|(_, node)| node.role() == Role::Tooltip))
        .and_then(|(_, node)| node.label().map(str::to_owned));
    hover(slider);
    assert!(headless.wait_until(Duration::from_secs(10), || app.tooltip_popup_mapped() && tooltip().as_deref() == Some(&*caption)),
        "pen hover did not show the slider tooltip: {:?}", tooltip());
    hover(canvas);
    assert!(headless.wait_until(Duration::from_secs(10), || !app.tooltip_popup_mapped()), "pen hover onto the canvas kept the tooltip");
    hover(slider);
    assert!(headless.wait_until(Duration::from_secs(10), || app.tooltip_popup_mapped()), "pen hover did not show the tooltip again");
    headless.inject(HeadlessEvent::PenLeave);
    headless.sync_shell();
    assert!(headless.wait_until(Duration::from_secs(10), || !app.tooltip_popup_mapped()), "pen proximity loss kept the tooltip");
    headless.close();
}

#[test]
fn scripted_inline_rename_ime_and_key_journey() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1600, 1000]))
        .expect("launch headless app");
    let query = headless
        .wait_ready(Duration::from_secs(30))
        .expect("ready");
    let layer_id = query.layer_labels[0].0;

    headless
        .app()
        .dispatch(UiAction::Layer {
            action: LayerAction::BeginRename { id: layer_id },
        })
        .expect("begin rename");
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.app().query_rename_text().is_some() && headless.ime_state().enabled
        }),
        "inline rename did not enable IME state"
    );

    headless.ime_event(ImeEvent {
        preedit: Some("にほん".into()),
        preedit_cursor: Some((0, "にほん".len() as i32)),
        ..Default::default()
    });
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.app().query_rename_text().as_deref() == Some("にほん")
        }),
        "IME preedit was not reflected in rename editor"
    );

    headless.ime_event(ImeEvent {
        commit: Some("日本".into()),
        ..Default::default()
    });
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.app().query_rename_text().as_deref() == Some("日本")
        }),
        "IME commit was not reflected in rename editor"
    );

    headless.press_enter();
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless
                .app()
                .query_owner()
                .is_ok_and(|q| q.layer_labels[0].1 == "日本")
                && !headless.ime_state().enabled
        }),
        "Enter did not commit IME rename and disable IME"
    );

    headless
        .app()
        .dispatch(UiAction::Layer {
            action: LayerAction::BeginRename { id: layer_id },
        })
        .expect("reopen rename");
    assert!(headless.wait_until(Duration::from_secs(10), || {
        headless.app().query_rename_text().is_some()
    }));
    headless.key_press(KeyEvent {
        keysym: 0x0078,
        utf8: "x".into(),
        modifiers: KeyModifiers::default(),
    });
    headless.key_press(KeyEvent {
        keysym: KEYSYM_ESCAPE,
        utf8: String::new(),
        modifiers: KeyModifiers::default(),
    });
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.app().query_rename_text().is_none()
        }),
        "Escape did not close rename editor"
    );
    assert_eq!(
        headless.app().query_owner().unwrap().layer_labels[0].1,
        "日本"
    );

    headless.close();
}

fn show_brushes_list(headless: &HeadlessApp) -> [f32; 4] {
    headless
        .app()
        .dispatch(UiAction::SelectBrush { id: 1 })
        .expect("select scrollable brush group");
    headless
        .app()
        .dispatch(UiAction::Customize {
            action: layer_ui::CustomizationAction::SetPanelVisible {
                panel: Panel::Brushes,
                visible: true,
            },
        })
        .expect("show Brushes panel");
    if let Some(snap) = headless.app().shared.model.snapshot.load_full().as_ref()
        && let Some(group) = snap.layout.workspace.layout.panel_group(Panel::Brushes)
    {
        let _ = headless.app().dispatch(UiAction::SelectPanelTab {
            group,
            panel: Panel::Brushes,
        });
    }
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.app().target_rect(TargetQuery::BrushesList).is_some()
        }),
        "list:brushes never appeared"
    );
    headless
        .app()
        .target_rect(TargetQuery::BrushesList)
        .expect("list:brushes target")
}

#[test]
fn hidden_window_presents_no_chrome_frames_until_it_returns() {
    use ctk_runtime::lifecycle::{Lifecycle, PlatformEvent};

    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1100, 760])).unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let list = rect_center(show_brushes_list(&headless));
    headless.wait_idle(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let lifecycle = |state| {
        headless.inject(HeadlessEvent::Platform(PlatformEvent::Lifecycle(state)));
        headless.sync_shell();
        app.sync_ui();
    };
    let parked = || app.shared.telemetry.ui_parked.load(std::sync::atomic::Ordering::Acquire);
    lifecycle(Lifecycle::Hidden);
    assert!(headless.wait_until(Duration::from_secs(10), parked), "the compositor never applied Hidden");
    let hidden = app.ui_presents();
    headless.advance_ms(1);
    let scroll_ns = headless.inject(HeadlessEvent::Scroll { position_logical: list, delta_logical: [0.0, 48.0] });
    headless.sync_shell();
    app.sync_ui();
    for _ in 0..8 {
        headless.advance_frame();
    }
    assert!(!headless.wait_until(Duration::from_millis(300), || app.ui_presents() > hidden), "a hidden window presented chrome");

    lifecycle(Lifecycle::Active);
    assert!(headless.wait_until(Duration::from_secs(10), || app.window_frames().iter().any(|frame| frame.newest_input_ns >= scroll_ns)),
        "returning presents the scroll made while hidden");
    headless.close();
}

#[test]
fn a_window_whose_surface_goes_away_before_the_first_picture_draws_once_it_returns() {
    use ctk_runtime::lifecycle::{Lifecycle, PlatformEvent};
    use ctk_runtime::state::DisplayRotation;
    use layer_canvas_host::surface::DrawableTarget;

    let mut blank = Vec::new();
    for (gallery, rotation) in [(false, DisplayRotation::R0), (false, DisplayRotation::R90), (true, DisplayRotation::R0), (true, DisplayRotation::R90)] {
        let mut config = HeadlessAppConfig::default().with_initial_size([1100, 760]);
        if gallery {
            config = config.with_storage_roots(layer_ui_owner::StorageRoots::within(&unique_workspaces_dir("surface-away").join("storage")));
        }
        let headless = HeadlessApp::launch(config).unwrap();
        let app = headless.app();
        let lifecycle = |state| {
            headless.inject(HeadlessEvent::Platform(PlatformEvent::Lifecycle(state)));
            headless.sync_shell();
        };
        headless.canvas().set_drawable(None);
        lifecycle(Lifecycle::Hidden);
        assert!(headless.wait_until(Duration::from_secs(30), || app.shared.telemetry.ui_parked.load(std::sync::atomic::Ordering::Acquire)
            && app.query_owner().is_ok_and(|query| query.startup_complete && (gallery || query.frames_rendered > 0 && query.frames_idle))),
            "the canvas never came to rest without a surface");
        assert_eq!(headless.canvas().presents(), 0);

        lifecycle(Lifecycle::Inactive);
        headless.inject(HeadlessEvent::Insets { insets: Default::default(), rotation });
        lifecycle(Lifecycle::Active);
        let returned = app.layout().geometry_epoch;
        assert!(headless.wait_until(Duration::from_secs(20), || app.shared.composed_chrome.latest().is_some_and(|frame| frame.geometry == returned)),
            "the interface never drew for the returned window");
        headless.canvas().set_drawable(Some(DrawableTarget { generation: returned, quarter_turns: rotation.quarter_turns() }));
        if !headless.wait_until(Duration::from_secs(10), || headless.canvas().presents() > 0
            && app.target_rect(TargetQuery::LaunchCover).is_none()
            && app.target_rect(if gallery { TargetQuery::GalleryNew } else { TargetQuery::MainMenu }).is_some()) {
            blank.push((gallery, rotation));
        }
        headless.close();
    }
    assert!(blank.is_empty(), "nothing was drawn after the window returned (gallery, rotation): {blank:?}");
}

#[test]
fn maximize_without_input_reaches_quiet() {
    let app = HeadlessApp::launch(HeadlessAppConfig::default()
        .with_initial_size([1100, 760])
        .with_maximized_size([1440, 900])
        .with_stepped_loops()).unwrap();
    layer_ui_driver::resize::assert_maximize_reaches_quiet(app.app(), &|| { app.controller().step_idle(); }, &|elapsed| { app.advance_ms(elapsed.as_millis() as u64); });
    app.close();
}

#[test]
fn a_dragged_navigator_carries_its_overview_without_canvas_frames() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1400, 900])).unwrap();
    headless.wait_ready(Duration::from_secs(30)).expect("ready");
    let app = headless.app();
    let overview_alpha = || {
        headless.sync_shell();
        app.sync_ui();
        let rect = app.target_rect(TargetQuery::NavigatorOverview).expect("Navigator overview");
        let (extent, bgra) = headless.readback_main_bgra8().unwrap();
        let [x, y] = rect_center(rect).map(|v| v as usize);
        bgra[(y * extent[0] as usize + x) * 4 + 3]
    };
    headless.wait_compiled(Duration::from_secs(120)).expect("compiled and idle");
    assert!(headless.wait_until(Duration::from_secs(10), || overview_alpha() == 255), "the Navigator composites its overview texture");
    let grip = rect_center(app.target_rect(TargetQuery::GroupGrip(Panel::Navigator)).expect("Navigator grip"));
    let at = |step: f32| [grip[0] + 20.0 * step, grip[1] + 6.0 * step];
    headless.pointer_press(ctk_headless::MouseButton::Primary, grip);
    for step in [1.0, 2.0] { headless.pointer_move(at(step)); headless.sync_shell(); app.sync_ui(); }
    let ui = headless.presentation().main_presents();
    for step in [3.0, 4.0, 5.0, 6.0] { headless.pointer_move(at(step)); headless.sync_shell(); app.sync_ui(); }
    assert!(headless.wait_until(Duration::from_secs(5), || headless.presentation().main_presents() > ui && overview_alpha() == 255),
        "the moved Navigator presents its overview at the new position");
    headless.pointer_release(ctk_headless::MouseButton::Primary, at(6.0));
    headless.close();
}

#[test]
fn released_column_edge_reaches_quiet() {
    use ctk_headless::InputPhase;

    let headless = HeadlessApp::launch(HeadlessAppConfig::default()
        .with_initial_size([1600, 1000])
        .with_refresh_hz(120.0)
        .with_presentation_mode(PresentationMode::Manual)).unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let edge = || rect_center(app.target_rect(TargetQuery::RightColumnEdge).unwrap());
    let present = || (headless.presentation().main_presents(), headless.canvas().presents());
    let touch = |phase, position_logical| headless.inject(HeadlessEvent::Touch {
        slot: 0, phase, position_logical,
    });
    let settled = || {
        let q = app.query_owner().unwrap();
        let committed = app.shared.composed_chrome.latest().is_some_and(|frame| {
            frame.feedback != 0 && headless.presentation().committed_main_feedback() >= frame.feedback
        });
        q.frames_idle && !q.pending_document_edits && !q.workspace_images_pending && !q.workspace_busy
            && !q.workspace_save_pending && !q.ui_snapshot_deferred && !q.thumbnails_pending && !q.navigator_resize_pending
            && committed && app.ui_settled()
    };
    let timeout = Duration::from_secs(15);
    assert!(headless.wait_until(timeout, || { headless.tick_vblank(); settled() }));
    let start = edge();
    touch(InputPhase::Down, start);
    touch(InputPhase::Move, [start[0] - 120.0, start[1]]);
    assert!(headless.wait_until(timeout, || {
        headless.tick_vblank();
        edge()[0] < start[0] - 100.0
    }), "column edge never moved");

    for x in [90.0, 60.0, 30.0, 0.0] {
        touch(InputPhase::Move, [start[0] - x, start[1]]);
        headless.sync_shell();
        app.sync_ui();
    }
    touch(InputPhase::Up, start);
    headless.sync_shell();
    app.sync_ui();
    let after_up = present();
    assert!(headless.wait_until(timeout, || {
        headless.tick_vblank();
        (edge()[0] - start[0]).abs() < 1.0 && settled()
    }), "released column edge did not return to a quiet canvas");
    let at_rest = present();
    assert!(at_rest.0 - after_up.0 <= 16 && at_rest.1 - after_up.1 <= 16,
        "release exceeded 16 workspace or canvas presentations: {after_up:?} -> {at_rest:?}");
    for _ in 0..16 {
        headless.tick_vblank();
        headless.sync_shell();
        app.sync_ui();
        assert_eq!(present(), at_rest, "workspace or canvas presented again without input");
    }
    headless.close();
}

#[test]
fn scripted_window_resize_and_maximize_journey() {
    let headless = HeadlessApp::launch(
        HeadlessAppConfig::default()
            .with_initial_size([1100, 760])
            .with_maximized_size([1600, 1000])
            .with_stepped_loops(),
    )
    .expect("launch headless app");
    headless
        .wait_ready(Duration::from_secs(30))
        .expect("ready");

    let reconfig_initial = headless.app().swapchain_reconfigures();
    let presents_before_in_bucket = headless.presentation().main_presents();
    headless.resize([1140, 768], 1.0, true);
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.presentation().main_presents() > presents_before_in_bucket
                && headless
                    .app()
                    .shared
                    .composed_chrome
                    .latest()
                    .is_some_and(|f| {
                        f.physical == [1140, 768]
                            && f.feedback != 0
                            && headless.presentation().committed_main_feedback() >= f.feedback
                    })
                && headless.canvas().last_extent() == [1140, 768]
        }),
        "in-bucket resize did not present [1140, 768]"
    );
    assert_eq!(headless.app().layout().logical_size(), [1140, 768]);
    assert_eq!(
        headless.app().swapchain_reconfigures(),
        reconfig_initial,
        "resize inside 128px bucket must not reconfigure swapchain"
    );

    let presents_before_cross_bucket = headless.presentation().main_presents();
    headless.resize([1320, 920], 1.0, true);
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.presentation().main_presents() > presents_before_cross_bucket
                && headless
                    .app()
                    .shared
                    .composed_chrome
                    .latest()
                    .is_some_and(|f| {
                        f.physical == [1320, 920]
                            && f.feedback != 0
                            && headless.presentation().committed_main_feedback() >= f.feedback
                    })
                && headless.canvas().last_extent() == [1320, 920]
        }),
        "cross-bucket resize did not present [1320, 920]"
    );
    assert_eq!(headless.app().layout().logical_size(), [1320, 920]);
    assert!(headless.app().swapchain_reconfigures() > reconfig_initial);

    headless.app().maximize();
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            let layout = headless.app().layout();
            layout.maximized && layout.logical_size() == [1600, 1000]
        }),
        "maximize did not apply configured maximized_size"
    );

    headless.app().unmaximize();
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            let layout = headless.app().layout();
            !layout.maximized && layout.logical_size() == [1320, 920]
        }),
        "unmaximize did not restore pre-maximize size"
    );

    headless.close();
}

#[test]
fn manual_synthetic_clock_and_driver_stage_timing_journey() {
    let config = HeadlessAppConfig::default()
        .with_initial_size([1600, 1000])
        .with_refresh_hz(120.0)
        .with_presentation_mode(PresentationMode::Manual);
    let period_ns = (1_000_000_000.0_f64 / 120.0).round() as u64;
    let headless = HeadlessApp::launch(config).expect("launch headless app in manual mode");
    headless
        .wait_ready(Duration::from_secs(30))
        .expect("ready in manual mode");

    let (app, controller) = headless.into_parts();
    let mut session = JourneySession::from_parts(app, HeadlessInputDriver::new(controller));
    session.clear_frames().expect("clear frames");

    let slider = session
        .target_rect(TargetQuery::SizeSlider)
        .expect("size slider target")
        .expect("slider:size");
    let center = rect_center(slider);
    let vertical = slider[3] > slider[2];

    let mut presented_stamps = Vec::new();
    for step in 0..3 {
        let offset = (step as f64 + 1.0) * 14.0;
        let pt = if vertical {
            [center[0] as f64, center[1] as f64 - offset]
        } else {
            [center[0] as f64 + offset, center[1] as f64]
        };
        let phase = if step == 0 {
            ContactPhase::Down
        } else {
            ContactPhase::Move
        };
        let inject_ns = session.inject(&[DriverInput::Touch {
            phase,
            slot: Some(0),
            point: Some(pt),
        }])[0];
        assert!(
            layer_ui_driver::wait::wait_until(Duration::from_secs(10), &|| { session.input().controller().step_idle(); }, || {
                let presented = session.input().controller().presentation().pending_main_feedback();
                let carries_input = session.app().unwrap().shared.telemetry.pending_feedback.lock().unwrap()
                    .iter().any(|(seq, meta)| meta.newest_input_ns >= inject_ns && presented.contains(seq));
                if carries_input {
                    return true;
                }
                if !presented.is_empty() {
                    let t = session.input().controller().tick_vblank();
                    presented_stamps.push(t);
                }
                false
            }),
            "compositor did not present a frame carrying step {step}"
        );
        let t = session.input().controller().tick_vblank();
        presented_stamps.push(t);
    }
    session.inject(&[DriverInput::Touch {
        phase: ContactPhase::Up,
        slot: Some(0),
        point: Some([center[0] as f64, center[1] as f64]),
    }]);
    if layer_ui_driver::wait::wait_until(Duration::from_millis(500), &|| { session.input().controller().step_idle(); }, || {
        !session
            .input()
            .controller()
            .presentation()
            .pending_main_feedback()
            .is_empty()
    }) {
        let t = session.input().controller().tick_vblank();
        presented_stamps.push(t);
    }

    let inspection = session.close();
    assert!(
        inspection.summary.frame_count >= 3,
        "expected >= 3 presented frames, got {}",
        inspection.summary.frame_count
    );
    assert!(inspection.summary.tagged_input_frames >= 3);
    assert!(inspection.summary.ui_build_frames >= 1);
    assert!(
        (inspection.summary.moving_hz - 120.0).abs() < 1.0,
        "manual 120Hz vblank clock should yield ~120 Hz, got {:.2}",
        inspection.summary.moving_hz
    );
    for pair in presented_stamps.windows(2) {
        assert_eq!(pair[1] - pair[0], period_ns);
    }
    for frame in &inspection.window_frames {
        assert!(frame.cpu_prepare_ns > 0 || frame.cpu_encode_ns > 0 || frame.cpu_submit_ns > 0);
        if let Some(lat) = frame.input_to_present_ns {
            assert!(
                lat > 0 && lat % period_ns == 0,
                "expected positive integer multiple of vblank period ({period_ns} ns), got {lat} ns"
            );
        }
    }
}

#[test]
fn accesskit_updates_and_action_roundtrip_journey() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1280, 820]))
        .expect("launch headless app");
    headless
        .wait_ready(Duration::from_secs(30))
        .expect("ready");

    assert!(headless.accessibility().update_count() > 0);
    assert_eq!(headless.accessibility().root_bounds(), Some([1280.0, 820.0]));
    assert!(headless.accessibility().focused());

    let tree = headless
        .accessibility()
        .latest_tree()
        .expect("initial AccessKit tree");
    let nodes: std::collections::HashMap<_, _> = tree.nodes.into_iter().collect();
    assert_eq!(nodes[&ROOT_NODE_ID].role(), Role::Window);
    assert_eq!(nodes[&ZEN_NODE_ID].toggled(), Some(Toggled::False));

    assert!(headless.accessibility().send_action(ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: ZEN_NODE_ID,
        data: None,
    }));

    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            let tree = headless.accessibility().latest_tree().expect("an AccessKit tree");
            headless.app().query_owner().is_ok_and(|q| q.zen_mode)
                && tree.nodes.iter().any(|(id, node)| *id == ZEN_NODE_ID && node.toggled() == Some(Toggled::True))
        }),
        "AccessKit Click on ZEN_NODE_ID did not toggle Zen mode and publish updated tree"
    );

    headless.inject(HeadlessEvent::WindowFocus(false));
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            !headless.accessibility().focused()
        }),
        "WindowFocus(false) did not propagate to AccessibilityPlatform"
    );

    headless.close();
}

#[test]
fn brush_outline_centers_on_the_physical_pointer_at_fractional_and_integer_scales() {
    let mut measurements = Vec::new();
    for scale in [1.25, 1.5, 1.75, 2.0] {
        let headless = HeadlessApp::launch(HeadlessAppConfig::default()
            .with_initial_size([1100, 800]).with_scale(scale)).unwrap();
        headless.wait_ready(Duration::from_secs(30)).unwrap();
        let app = headless.app();
        let settings = layer_ui::Settings {
            cursor_shape: layer_ui::CursorShape::None,
            brush_outline: layer_ui::BrushOutline::Always,
            ..Default::default()
        };
        app.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
        app.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
        app.dispatch(UiAction::SetBrushSize { value: 48.0 }).unwrap();
        let area = headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical.map(|v| v as f32);
        let logical = rect_center(area).map(f32::round);
        assert!(!app.blocks_canvas(logical));
        let scale = scale as f32;
        let expected = logical.map(|v| v * scale);
        let before = app.readback_canvas().unwrap();
        assert_eq!([before.width, before.height], [(1100. * scale) as u32, (800. * scale) as u32]);
        headless.pointer_move(logical);
        headless.sync_shell();
        let mut center = None;
        headless.wait_until(Duration::from_secs(3), || {
            let image = app.readback_canvas().unwrap();
            let mut bounds = [u32::MAX, u32::MAX, 0, 0];
            for y in (area[1] * scale) as u32..((area[1] + area[3]) * scale) as u32 {
                for x in (area[0] * scale) as u32..((area[0] + area[2]) * scale) as u32 {
                    let i = (y * image.stride + 4 * x) as usize;
                    if image.bytes[i..i+3].iter().zip(&before.bytes[i..i+3]).any(|(a,b)| a.abs_diff(*b) > 40) {
                        bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
                    }
                }
            }
            if bounds[2] > bounds[0] && bounds[3] > bounds[1] {
                center = Some([(bounds[0]+bounds[2]+1) as f32 * 0.5, (bounds[1]+bounds[3]+1) as f32 * 0.5]);
            }
            center.is_some()
        });
        measurements.push((scale, expected, center));
        headless.close();
    }
    assert!(measurements.iter().all(|(_, expected, actual)| {
        actual.is_some_and(|p| (p[0]-expected[0]).abs() <= 1. && (p[1]-expected[1]).abs() <= 1.)
    }), "scale, expected physical pointer, painted outline center: {measurements:?}");
}

#[test]
fn captured_mouse_and_pen_move_the_painted_cursor_before_release() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900])).unwrap();
    let app = headless.app();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let settings = layer_ui::Settings {
        cursor_shape: layer_ui::CursorShape::Triangle,
        brush_outline: layer_ui::BrushOutline::Always,
        ..Default::default()
    };
    app.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
    app.dispatch(UiAction::SetBrushSize { value: 1.0 }).unwrap();
    let area = headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical;
    let x = (area[0] + area[2] * 0.4).round() as u32;
    let y = (area[1] + area[3] * 0.5).round() as u32;
    let before = app.readback_canvas().unwrap();
    let marker_visible = |image: &layer_render::ReadbackImage, x, y| {
        (y + 4..y + 13).flat_map(|py| (x..x + 10).map(move |px| (px, py)))
            .filter(|&(px, py)| {
                let i = (py * image.stride + px * 4) as usize;
                image.bytes[i..i + 3].iter().zip(&before.bytes[i..i + 3])
                    .any(|(a, b)| a.abs_diff(*b) > 40)
            }).count() >= 14
    };
    for pen in [true, false] {
        let revision = app.query_owner().unwrap().document_revision;
        let y = if pen { y } else { y + 40 };
        for (index, x) in [x, x + 54, x + 108].into_iter().enumerate() {
            let point = [x as f32, y as f32];
            assert!(!app.blocks_canvas(point));
            if pen {
                headless.inject(HeadlessEvent::Pen {
                    phase: if index == 0 { ctk_headless::PenPhase::Down } else { ctk_headless::PenPhase::Move },
                    position_logical: point, pressure: 0.8, tilt_radians: [0.; 2], twist_radians: 0., distance: 0.,
                    tool: ctk_headless::PenTool::Pen,
                });
            } else if index == 0 {
                headless.pointer_press(ctk_headless::MouseButton::Primary, point);
            } else {
                headless.pointer_move(point);
            }
            headless.sync_shell();
            assert!(headless.wait_until(Duration::from_secs(3), || {
                headless.advance_ms(16);
                let image = app.readback_canvas().unwrap();
                marker_visible(&image, x, y) && (index == 0 || !marker_visible(&image, x - 54, y))
            }), "missing painted cursor at {point:?} during {} contact", if pen { "pen" } else { "mouse" });
        }
        let last_x = x + 108;
        let point = [last_x as f32, y as f32];
        if pen {
            headless.inject(HeadlessEvent::Pen { phase: ctk_headless::PenPhase::Cancel, position_logical: point,
                pressure: 0., tilt_radians: [0.; 2], twist_radians: 0., distance: 0., tool: ctk_headless::PenTool::Pen });
        } else {
            headless.pointer_release(ctk_headless::MouseButton::Primary, point);
            headless.sync_shell();
            headless.wait_idle(Duration::from_secs(10)).unwrap();
            assert!(marker_visible(&app.readback_canvas().unwrap(), last_x, y), "mouse up retains hover");
            headless.inject(HeadlessEvent::PointerLeave);
        }
        headless.sync_shell();
        assert!(headless.wait_until(Duration::from_secs(3), || {
            headless.advance_ms(16);
            !marker_visible(&app.readback_canvas().unwrap(), last_x, y)
        }), "stale cursor after {}", if pen { "pen cancellation" } else { "mouse leave" });
        assert!(headless.wait_idle(Duration::from_secs(10)).unwrap().document_revision > revision);
    }
    headless.close();
}

#[test]
fn scripted_pen_stroke_commits_on_canvas_across_panel_without_ui_presents() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1600, 1000]))
        .expect("launch headless app");
    headless
        .wait_ready(Duration::from_secs(30))
        .expect("ready");

    headless
        .app()
        .dispatch(UiAction::SelectBrush { id: 1 })
        .expect("select brush");
    headless
        .app()
        .dispatch(UiAction::SetBrushSize { value: 64.0 })
        .expect("set brush size");
    let before = headless.wait_idle(Duration::from_secs(10)).expect("idle");
    let area = before.work_area_logical;
    let start = [
        (area[0] + area[2] * 0.5) as f32,
        (area[1] + area[3] * 0.5) as f32,
    ];
    let over_panel = [1520.0_f32, start[1]];
    assert!(!headless.app().blocks_canvas(start));
    assert!(headless.app().blocks_canvas(over_panel));

    headless.advance_ms(16);
    headless.app().clear_window_frames();
    let stroke_start_ns = headless.clock().now_ns();
    let canvas_before = headless.canvas().presents();
    let mut last_pos = start;
    for i in 0..=20 {
        let t = i as f32 / 20.0;
        let x = start[0] + (over_panel[0] - start[0]) * t;
        let y = start[1] + 20.0 * (t * std::f32::consts::TAU).sin();
        last_pos = [x, y];
        if i > 0 {
            headless.advance_ms(4);
        }
        headless.inject(HeadlessEvent::Pen {
            phase: if i == 0 {
                ctk_headless::PenPhase::Down
            } else {
                ctk_headless::PenPhase::Move
            },
            position_logical: last_pos,
            pressure: 0.75,
            tilt_radians: [0.0, 0.0],
            twist_radians: 0.0,
            distance: 0.0,
            tool: ctk_headless::PenTool::Pen,
        });
    }
    headless.sync_shell();
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.canvas().presents() > canvas_before
        }),
        "canvas did not present active pen stroke"
    );
    assert!(
        headless
            .app()
            .shared
            .telemetry
            .newest_ui_input_ns
            .load(std::sync::atomic::Ordering::Acquire)
            < stroke_start_ns,
        "pen stroke crossing panel leaked input to UI thread"
    );
    assert!(
        headless
            .app()
            .window_frames()
            .iter()
            .all(|f| f.newest_input_ns < stroke_start_ns),
        "active pen stroke crossing panel triggered input-tagged UI presents"
    );

    headless.advance_ms(4);
    headless.inject(HeadlessEvent::Pen {
        phase: ctk_headless::PenPhase::Up,
        position_logical: last_pos,
        pressure: 0.0,
        tilt_radians: [0.0, 0.0],
        twist_radians: 0.0,
        distance: 0.0,
        tool: ctk_headless::PenTool::Pen,
    });
    headless.inject(HeadlessEvent::PenLeave);
    headless.sync_shell();

    assert!(
        headless.wait_until(Duration::from_secs(15), || {
            headless
                .app()
                .query_owner()
                .is_ok_and(|q| q.document_revision > before.document_revision && q.frames_idle)
        }),
        "scripted pen stroke did not commit on canvas"
    );

    headless.close();
}

#[test]
fn closing_right_after_opening_the_gallery_asks_about_the_painted_drawing_and_save_writes_its_stroke() {
    use ctk_headless::{PenPhase, PenTool};
    let timeout = Duration::from_secs(10);
    let directory = unique_workspaces_dir("gallery-close");
    let roots = layer_ui_owner::StorageRoots::within(&directory.join("storage"));
    let gallery_dir = roots.test_gallery_override().unwrap_or_else(|| roots.fallback_gallery());
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_storage_roots(roots)).unwrap();
    headless.open_new_drawing_from_gallery(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let ready = headless.wait_settled(timeout).unwrap();
    let (area, revision) = (ready.work_area_logical, ready.document_revision);
    let at = |t: f64| [(area[0] + area[2] * (0.3 + 0.4 * t)) as f32, (area[1] + area[3] * (0.3 + 0.4 * t)) as f32];
    let pen = |phase, position_logical| headless.inject(HeadlessEvent::Pen { phase, position_logical,
        pressure: 0.7, tilt_radians: [0.; 2], twist_radians: 0., distance: 0., tool: PenTool::Pen });
    pen(PenPhase::Down, at(0.));
    for step in 1..=10 { headless.advance_ms(8); pen(PenPhase::Move, at(f64::from(step) / 10.)); }
    pen(PenPhase::Up, at(1.));
    assert!(headless.wait_until(timeout, || app.query_owner().is_ok_and(|q| q.document_revision != revision && !q.pending_document_edits)));
    app.dispatch(UiAction::Invoke { command: CommandId::Gallery }).unwrap();
    headless.wait_gallery_ready(timeout).unwrap();
    let saved = || -> Vec<_> {
        std::fs::read_dir(&gallery_dir).into_iter().flatten().map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "capy")).collect()
    };
    let close_and_answer = |proceed| {
        headless.inject(HeadlessEvent::CloseWindow);
        headless.sync_shell();
        press_shown(&headless, TargetQuery::WindowQuestion { proceed });
    };
    close_and_answer(false);
    assert!(headless.wait_until(timeout, || { headless.advance_frame(); app.target_rect(TargetQuery::WindowQuestion { proceed: false }).is_none() }));
    assert!(app.is_open(), "Cancel keeps the window open");
    assert_eq!((snapshot(&headless).gallery.unsaved_tabs.len(), saved().len()), (1, 0), "the drawing is still there, unsaved");
    close_and_answer(true);
    assert!(headless.wait_until(timeout, || !app.is_open()), "the window closes once the drawing is saved");
    headless.close();
    let [file] = &saved()[..] else { panic!("one file: {:?}", saved()) };
    let backing = layer_core::package::ImmutableBacking::new(std::sync::Arc::new(std::sync::Arc::from(std::fs::read(file).unwrap()))).unwrap();
    let opened = layer_core::package::codec::open(backing, Default::default(), &std::sync::atomic::AtomicBool::new(false)).unwrap();
    let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } = opened else { panic!("the saved drawing opens") };
    assert!(artwork.paint.iter().any(|(_, _, paint)| !paint.raster.is_empty()), "the file holds the stroke");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_stroke_shows_on_its_unsaved_card_after_a_tab_switch_and_after_a_restart() {
    use layer_ui::gallery::{GalleryAction, ScreenMode};
    let timeout = Duration::from_secs(30);
    let directory = unique_workspaces_dir("unsaved-pictures");
    let roots = layer_ui_owner::StorageRoots::within(&directory.join("storage"));
    let config = || HeadlessAppConfig::default()
        .with_workspaces_dir(roots.workspaces()).with_settings_path(roots.settings()).with_storage_roots(roots.clone());
    let red_on_first_card_then_close = |headless: HeadlessApp, when: &str| {
        for action in [GalleryAction::OpenScreen, GalleryAction::EnterUnsaved] { headless.app().dispatch(UiAction::Gallery { action }).unwrap(); }
        let red = headless.wait_until(timeout, || {
            headless.advance_frame();
            headless.app().sync_ui();
            if !snapshot(&headless).gallery.route.is_unsaved() { return false; }
            let (Some(card), Some(([width, _], bgra))) = (headless.app().target_rect(TargetQuery::GalleryItem(0)), headless.readback_main_bgra8()) else { return false };
            let [x, y, w, h] = card.map(|v| v as usize);
            (y..y + h).flat_map(|row| (x..x + w).map(move |column| (row * width as usize + column) * 4))
                .filter(|&at| matches!(bgra[at..at + 3], [b, g, r] if r > 180 && g < 80 && b < 80)).count() > 400
        });
        let gallery = &snapshot(&headless).gallery;
        assert!(red, "{when}: {:?} {:?} {:?}", gallery.route, gallery.unsaved_tabs, gallery.items);
        headless.inject(HeadlessEvent::EndSession);
        headless.sync_shell();
        assert!(headless.wait_until(timeout, || !headless.app().is_open()), "{when}: the window closes");
        headless.close();
    };

    let headless = HeadlessApp::launch(config()).unwrap();
    headless.open_new_drawing_from_gallery(timeout).unwrap();
    let app = headless.app();
    let ready = headless.wait_settled(timeout).unwrap();
    app.dispatch(UiAction::SetColor { rgba: [1., 0., 0., 1.] }).unwrap();
    app.dispatch(UiAction::SetBrushSize { value: 160. }).unwrap();
    let [x, y, width, height] = ready.work_area_logical.map(|v| v as f32);
    headless.pen_stroke(&std::array::from_fn::<_, 24, _>(|step| ([x + width * (0.3 + 0.4 * step as f32 / 23.), y + height * 0.5], 0.9)), 8);
    assert!(headless.wait_until(timeout, || app.query_owner().is_ok_and(|q| q.document_revision != ready.document_revision && !q.pending_document_edits)));
    app.dispatch(UiAction::Gallery { action: GalleryAction::CreateQuick { preset: None } }).unwrap();
    assert!(headless.wait_until(timeout, || {
        headless.advance_frame();
        snapshot(&headless).gallery.screen == ScreenMode::Canvas && snapshot(&headless).document.tabs.iter().position(|tab| tab.active) == Some(1)
    }));
    red_on_first_card_then_close(headless, "in a parked tab");

    let reopened = HeadlessApp::launch(config()).unwrap();
    reopened.wait_gallery_ready(timeout).unwrap();
    red_on_first_card_then_close(reopened, "after a restart");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn gallery_new_opens_the_new_drawing_dialog_where_cancel_stays_and_create_paints_and_folders_reopen_three_deep() {
    use layer_ui::{NewDrawingAction, gallery::{GalleryItem, GalleryRoute, ScreenMode}};
    let timeout = Duration::from_secs(10);
    let directory = unique_workspaces_dir("gallery-new-dialog");
    let roots = layer_ui_owner::StorageRoots::within(&directory.join("storage"));
    let gallery_dir = roots.test_gallery_override().unwrap_or_else(|| roots.fallback_gallery());
    let config = || HeadlessAppConfig::default()
        .with_workspaces_dir(roots.workspaces())
        .with_settings_path(roots.settings())
        .with_storage_roots(roots.clone());
    let headless = HeadlessApp::launch(config()).unwrap();
    headless.wait_gallery_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let settled = |done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| headless.wait_until(timeout, || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| done(s))
    });
    headless.pointer_click(rect_center(app.target_rect(TargetQuery::GalleryNew).unwrap()));
    assert!(settled(&|s| s.document.new_drawing.is_some() && s.gallery.screen == ScreenMode::Gallery),
        "+ New opens the New drawing dialog over the gallery");
    let nd_id = snapshot(&headless).document.new_drawing.as_ref().unwrap().id;
    app.dispatch(UiAction::NewDrawing { id: nd_id, action: NewDrawingAction::Cancel }).unwrap();
    assert!(settled(&|s| s.document.new_drawing.is_none()));
    headless.wait_gallery_ready(timeout).unwrap();
    assert!(settled(&|s| s.gallery.screen == ScreenMode::Gallery && s.gallery.items.is_empty()), "Cancel stays in the empty gallery");
    headless.open_new_drawing_from_gallery(timeout).unwrap();
    assert!(settled(&|s| s.gallery.screen == ScreenMode::Canvas), "Create opens the canvas");

    std::fs::create_dir_all(gallery_dir.join("Studies/Faces/Eyes")).unwrap();
    app.dispatch(UiAction::Invoke { command: CommandId::Gallery }).unwrap();
    headless.wait_gallery_ready(timeout).unwrap();
    let shows = |path: &str| GalleryRoute::Stack { name: path.into() };
    for (folder, path) in [("Studies", "Studies"), ("Faces", "Studies/Faces"), ("Eyes", "Studies/Faces/Eyes")] {
        let tile = |s: &layer_ui::UiSnapshot| {
            s.gallery.items.iter().position(|item| matches!(item, GalleryItem::Stack(stack) if stack.name == folder))
        };
        let target = || tile(&snapshot(&headless)).and_then(|index| app.target_rect(TargetQuery::GalleryItem(index)));
        assert!(headless.wait_until(timeout, || { headless.advance_frame(); app.sync_ui(); app.ui_settled() && target().is_some() }), "{folder} shows as a folder tile");
        headless.pointer_click(rect_center(target().unwrap()));
        assert!(settled(&|s| s.gallery.route == shows(path)), "clicking {folder} opens {path}");
    }
    headless.key_press(KeyEvent { keysym: KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() });
    assert!(settled(&|s| s.gallery.route == shows("Studies/Faces")), "Escape goes up one level");
    headless.close();

    let reopened = HeadlessApp::launch(config()).unwrap();
    reopened.wait_gallery_ready(Duration::from_secs(30)).unwrap();
    assert!(
        reopened.wait_until(timeout, || {
            reopened.advance_frame();
            let s = snapshot(&reopened);
            s.gallery.screen == ScreenMode::Gallery && s.gallery.route == shows("Studies/Faces")
        }),
        "relaunch opens the folder the painter left, two deep"
    );
    reopened.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn opening_a_drawing_from_the_gallery_keeps_the_arrow_until_the_canvas_is_live() {
    use ctk_scene::CursorIcon;
    let timeout = Duration::from_secs(10);
    let directory = unique_workspaces_dir("gallery-open-cursor");
    let roots = layer_ui_owner::StorageRoots::within(&directory.join("storage"));
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900]).with_storage_roots(roots)).unwrap();
    headless.open_new_drawing_from_gallery(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    headless.wait_settled(timeout).unwrap();
    app.dispatch(UiAction::Invoke { command: CommandId::Gallery }).unwrap();
    headless.wait_gallery_ready(timeout).unwrap();
    let tile = rect_center(app.target_rect(TargetQuery::GalleryItem(0)).unwrap());
    headless.pointer_move(tile);
    assert!(headless.wait_until(timeout, || { headless.advance_ms(16); app.sync_ui(); headless.sync_shell(); app.applied_cursor() == CursorIcon::Pointer }),
        "gallery hover shows {:?}", app.applied_cursor());
    headless.pointer_click(tile);
    let mut cursors = vec![app.applied_cursor()];
    assert!(headless.wait_until(timeout, || {
        headless.advance_ms(16);
        app.sync_ui();
        headless.sync_shell();
        cursors.push(app.applied_cursor());
        app.ui_settled() && app.applied_cursor() == CursorIcon::Hidden
    }), "the brush cursor returns once the canvas is live: {cursors:?}");
    cursors.dedup();
    assert_eq!(cursors, [CursorIcon::Pointer, CursorIcon::Default, CursorIcon::Hidden],
        "the arrow shows from the click until the canvas is live under it");
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn double_clicking_a_drawing_in_the_gallery_opens_it_without_painting_on_it() {
    let timeout = Duration::from_secs(10);
    let directory = unique_workspaces_dir("gallery-double-click");
    let roots = layer_ui_owner::StorageRoots::within(&directory.join("storage"));
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900]).with_storage_roots(roots)).unwrap();
    headless.open_new_drawing_from_gallery(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    headless.wait_settled(timeout).unwrap();
    app.dispatch(UiAction::Invoke { command: CommandId::Gallery }).unwrap();
    headless.wait_gallery_ready(timeout).unwrap();
    let tile = rect_center(app.target_rect(TargetQuery::GalleryItem(0)).unwrap());
    headless.pointer_click(tile);
    assert!(headless.wait_until(timeout, || {
        headless.advance_ms(8);
        app.sync_ui();
        headless.sync_shell();
        app.shared.ui.presented_hits().opaque_hit_at(tile, false).is_none()
    }));
    headless.pointer_click(tile);
    headless.wait_settled(timeout).unwrap();
    assert!(!snapshot(&headless).commands.iter().any(|command| command.id == CommandId::Undo && command.enabled), "the second click painted on the drawing");
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

fn unique_workspaces_dir(tag: &str) -> std::path::PathBuf {
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "capy-headless-{tag}-{}-{seq}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp workspaces dir");
    dir
}

#[test]
fn the_end_of_the_session_keeps_drawings_without_prompt_and_persists_workspace() {
    let directory = unique_workspaces_dir("close-keep-drawings");
    let roots = layer_ui_owner::StorageRoots::within(&directory);
    let config = || HeadlessAppConfig::default()
        .with_initial_size([1280, 820])
        .with_workspaces_dir(roots.workspaces())
        .with_storage_roots(roots.clone());
    let headless = HeadlessApp::launch(config()).expect("launch headless app");
    let layers = headless.open_new_drawing_from_gallery(Duration::from_secs(30)).expect("ready").layer_labels.len();

    let before_visible = headless
        .app()
        .shared
        .model
        .snapshot
        .load()
        .as_ref()
        .as_ref()
        .expect("initial snapshot")
        .layout
        .workspace
        .layout
        .panel_group(Panel::Histogram)
        .is_some();
    let desired_visible = !before_visible;

    headless
        .app()
        .dispatch(UiAction::Customize {
            action: layer_ui::CustomizationAction::SetPanelVisible {
                panel: Panel::Histogram,
                visible: desired_visible,
            },
        })
        .expect("toggle Histogram panel visibility");
    headless
        .app()
        .dispatch(UiAction::Invoke {
            command: CommandId::AddLayer,
        })
        .expect("modify drawing before window close");
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless
                .app()
                .shared
                .model
                .snapshot
                .load()
                .as_ref()
                .as_ref()
                .is_some_and(|s| {
                    s.document.document_file.modified
                        && s.layout.workspace.layout.panel_group(Panel::Histogram).is_some()
                            == desired_visible
                })
        }),
        "edits did not reach snapshot"
    );

    headless.inject(HeadlessEvent::EndSession);
    headless.sync_shell();

    assert!(
        headless.wait_until(Duration::from_secs(15), || !headless.app().is_open()),
        "end of session must keep drawings without prompt and close after workspace write"
    );
    let closed_snap = headless
        .app()
        .shared
        .model
        .snapshot
        .load()
        .as_ref()
        .as_ref()
        .expect("snapshot after close")
        .clone();
    assert!(pending_close_confirm(&closed_snap.host.requests).is_none());
    headless.close();

    let reopened = HeadlessApp::launch(config()).expect("relaunch headless app");
    assert!(
        reopened.wait_until(Duration::from_secs(30), || {
            reopened.advance_frame();
            reopened.app().query_owner().is_ok_and(|q| q.layer_labels.len() == layers + 1)
        }),
        "the added layer is there after a relaunch"
    );
    reopened.wait_gallery_ready(Duration::from_secs(30)).expect("relaunch ready");
    let reloaded_visible = reopened
        .app()
        .shared
        .model
        .snapshot
        .load()
        .as_ref()
        .as_ref()
        .expect("reloaded snapshot")
        .layout
        .workspace
        .layout
        .panel_group(Panel::Histogram)
        .is_some();
    assert!(reopened.accessibility().send_action(ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: WINDOW_CLOSE_NODE_ID,
        data: None,
    }));
    press_shown(&reopened, TargetQuery::WindowQuestion { proceed: true });
    assert!(
        reopened.wait_until(Duration::from_secs(15), || !reopened.app().is_open()),
        "AccessKit window close did not finish after Save"
    );
    reopened.close();
    let _ = std::fs::remove_dir_all(&directory);

    assert_eq!(
        reloaded_visible, desired_visible,
        "workspace edit made before closing was not persisted"
    );
}

#[test]
fn save_command_publishes_the_edit_before_clearing_modified() {
    let directory = unique_workspaces_dir("save-command");
    let path = directory.join("drawing.capy");
    let fixture = include_bytes!("../../layer-core/tests/compat/1.0.15/app-preview.capy");
    std::fs::write(&path, fixture).unwrap();
    let headless = HeadlessApp::launch_default().unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    app.open_photo(path.clone()).unwrap();
    let original_layers = headless.wait_idle(Duration::from_secs(10)).unwrap().layer_labels.len();
    app.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let changed = headless.wait_idle(Duration::from_secs(10)).unwrap();
    assert_eq!(changed.layer_labels.len(), original_layers + 1);
    app.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
    assert!(headless.wait_until(Duration::from_secs(10), || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|snapshot| {
            !snapshot.document.document_file.modified && !snapshot.document.document_file.busy
        })
    }));
    app.open_photo(path).unwrap();
    assert_eq!(headless.wait_idle(Duration::from_secs(10)).unwrap().layer_labels.len(), original_layers + 1);
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn file_chooser_cancels_cleanly_saves_an_untitled_drawing_and_opens_each_chosen_drawing() {
    use ctk_runtime::services::{FileChoice, FileChooserMode};
    use layer_ui_owner::FileHandle;
    let directory = unique_workspaces_dir("file-chooser");
    let fixture = directory.join("app-preview.capy");
    std::fs::write(&fixture, include_bytes!("../../layer-core/tests/compat/1.0.15/app-preview.capy")).unwrap();
    let saved = directory.join("Saved drawing.capy");
    let roots = layer_ui_owner::StorageRoots::within(&directory.join("storage"));
    let pictures = directory.join("Pictures");
    std::fs::create_dir(&pictures).unwrap();
    roots.remember_folder(layer_ui::ChooserFolder::Artwork, &pictures.join("earlier.png")).unwrap();
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_storage_roots(roots.clone())).unwrap();
    let chooser = headless.services();
    let initial_layers = headless.open_new_drawing_from_gallery(Duration::from_secs(30)).unwrap().layer_labels.len();
    let app = headless.app();
    let settled = |asked: usize, location: Option<&str>| headless.wait_until(Duration::from_secs(10), || {
        headless.advance_frame();
        chooser.chooser_requests().len() == asked && app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| {
            !s.document.document_file.busy && s.host.requests.is_empty() && s.host.host_error.is_none()
                && s.document.document_file.location.as_ref().map(|l| l.name.as_str()) == location
        })
    });

    app.dispatch(UiAction::Invoke { command: CommandId::OpenDocument }).unwrap();
    assert!(settled(1, None), "a cancelled Open completes without an error");
    let open = &chooser.chooser_requests()[0];
    assert_eq!((&open.mode, &open.folder), (&FileChooserMode::Open { multiple: true }, &Some(FileHandle::local(&pictures))));
    assert!(["capy", "png", "jpg"].iter().all(|extension| open.filters[0].extensions.contains(extension)));

    app.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    headless.wait_idle(Duration::from_secs(10)).unwrap();
    app.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
    assert!(settled(1, Some("Untitled 1.capy")), "an untitled Save completes without a chooser");
    let gallery_dir = roots.test_gallery_override().unwrap_or_else(|| roots.fallback_gallery());
    let gallery_files = std::fs::read_dir(&gallery_dir).unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|extension| extension == "capy"))
        .collect::<Vec<_>>();
    assert_eq!(gallery_files, [gallery_dir.join("Untitled 1.capy")]);
    assert!(!app.shared.model.snapshot.load().as_ref().as_ref().unwrap().document.document_file.modified);

    chooser.answer(FileChoice::Selected(vec![FileHandle::local(&saved)]));
    app.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs }).unwrap();
    assert!(settled(2, Some("Untitled 1.capy")), "Save As completes without replacing the gallery drawing");
    assert!(saved.is_file(), "Save As writes the chosen external copy");
    assert_eq!(chooser.chooser_requests()[1].mode, FileChooserMode::Save { name: "Untitled 1.capy".into() });
    assert_eq!(roots.remembered_folder(layer_ui::ChooserFolder::Save), Some(directory.clone()), "Save As remembers its folder");
    assert!(!app.shared.model.snapshot.load().as_ref().as_ref().unwrap().document.document_file.modified);

    app.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    headless.wait_idle(Duration::from_secs(10)).unwrap();
    let copy = directory.join("Saved copy.capy");
    std::fs::copy(&saved, &copy).unwrap();
    chooser.answer(FileChoice::Selected(vec![FileHandle::local(fixture), FileHandle::local(copy)]));
    app.dispatch(UiAction::Invoke { command: CommandId::OpenDocument }).unwrap();
    assert!(settled(3, Some("Saved copy.capy")), "Open adopts every chosen drawing");
    assert_eq!(chooser.chooser_requests()[2].folder, Some(FileHandle::local(&pictures)), "Open starts in the folder remembered for artwork");
    assert_eq!(roots.remembered_folder(layer_ui::ChooserFolder::Artwork), Some(directory.clone()));
    assert_eq!(headless.wait_idle(Duration::from_secs(10)).unwrap().layer_labels.len(), initial_layers + 1);
    let tabs = app.shared.model.snapshot.load().as_ref().as_ref().unwrap().document.tabs.clone();
    assert_eq!(tabs.iter().map(|tab| tab.title.as_str()).collect::<Vec<_>>(), ["Untitled 1", "app-preview.capy", "Saved copy.capy"]);
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn lookup_import_starts_in_downloads_and_applies_the_chosen_cube() {
    use ctk_runtime::services::{FileChoice, FileChooserMode};
    use layer_ui::EffectAction;
    use layer_ui_owner::FileHandle;
    let directory = unique_workspaces_dir("lookup-import");
    let downloads = directory.join("Downloads");
    std::fs::create_dir(&downloads).unwrap();
    let cube = downloads.join("harbor.cube");
    std::fs::write(&cube, "TITLE \"Harbor\"\nLUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n").unwrap();
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_downloads_dir(downloads.clone())).unwrap();
    let chooser = headless.services();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let snapshot = || app.shared.model.snapshot.load_full().as_ref().as_ref().unwrap().clone();
    app.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "color_lookup".into() } }).unwrap();
    headless.wait_idle(Duration::from_secs(10)).unwrap();
    let properties = snapshot().document.layer_properties.clone();
    chooser.answer(FileChoice::Selected(vec![FileHandle::local(&cube)]));
    dispatch_offered(app, UiAction::Effect { action: EffectAction::ImportLookup { layer: properties.layer.unwrap(), epoch: properties.epoch } });
    assert!(headless.wait_until(Duration::from_secs(20), || {
        headless.advance_frame();
        let s = snapshot();
        s.host.requests.is_empty() && s.host.host_error.is_none() && s.document.layer_properties.resource_name.as_deref() == Some("Harbor")
    }), "the chosen cube becomes the layer's lookup: {:?}", snapshot().document.layer_properties.resource_name);
    let request = &chooser.chooser_requests()[0];
    assert_eq!((&request.mode, &request.folder), (&FileChooserMode::Open { multiple: false }, &Some(FileHandle::local(&downloads))),
        "Lookup files start in Downloads");
    assert_eq!(request.filters[0].extensions, ["cube"]);
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn export_request_previews_in_the_shared_dialog_then_writes_the_chosen_file() {
    use ctk_runtime::services::{FileChoice, FileChooserMode};
    use layer_ui_owner::FileHandle;
    let directory = unique_workspaces_dir("export");
    let target = directory.join("Delivery.png");
    let headless = HeadlessApp::launch(HeadlessAppConfig::default()).unwrap();
    let chooser = headless.services();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let settled = |done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| headless.wait_until(Duration::from_secs(20), || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| done(s))
    });
    app.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
    assert!(settled(&|s| s.export_dialog.as_ref().is_some_and(|dialog| dialog.view.preview_ready)), "Export opens the dialog and renders its comparison");
    let id = app.shared.model.snapshot.load().as_ref().as_ref().unwrap().export_dialog.as_ref().unwrap().id;
    chooser.answer(FileChoice::Selected(vec![FileHandle::local(&target)]));
    app.dispatch(UiAction::RespondExportDialog { id, export: true }).unwrap();
    assert!(settled(&|s| s.export_dialog.is_none() && s.host.requests.is_empty() && s.progress.is_none()), "the export completes");
    let snapshot = app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
    assert_eq!(snapshot.host.host_error, None);
    assert_eq!(chooser.chooser_requests()[0].mode, FileChooserMode::Save { name: "Untitled.png".into() });
    assert_eq!(chooser.chooser_requests()[0].filters[0].extensions, ["png"]);
    assert!(std::fs::read(&target).unwrap().starts_with(b"\x89PNG"), "the chosen file holds the PNG delivery");
    assert!(snapshot.document.document_file.export_uri.as_deref().is_some_and(|uri| uri.ends_with("Delivery.png")));
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn document_properties_request_inspects_off_the_owner_thread_and_done_completes_it() {
    let headless = HeadlessApp::launch_default().unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let settled = |done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| headless.wait_until(Duration::from_secs(10), || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| done(s))
    });
    app.dispatch(UiAction::Invoke { command: CommandId::DocumentProperties }).unwrap();
    assert!(settled(&|s| s.document_properties.as_ref().is_some_and(|dialog| !dialog.view.rows.is_empty())), "Properties opens with the inspected rows");
    let id = app.shared.model.snapshot.load().as_ref().as_ref().unwrap().document_properties.as_ref().unwrap().id;
    app.dispatch(UiAction::RespondDocumentProperties { id, appearance: false }).unwrap();
    assert!(settled(&|s| s.document_properties.is_none() && s.host.requests.is_empty() && s.host.host_error.is_none()), "Done completes the request");
    headless.close();
}

#[test]
fn soft_proof_setup_reveals_the_proof_panel_and_completes_its_request() {
    let headless = HeadlessApp::launch_default().unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    app.dispatch(UiAction::Invoke { command: CommandId::SoftProofSetup }).unwrap();
    assert!(headless.wait_until(Duration::from_secs(10), || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| s.host.requests.is_empty()
            && s.layout.workspace.layout.panel_group(layer_ui::Panel::Proof).is_some())
    }), "Soft-proof setup shows the proof panel");
    headless.close();
}

#[test]
fn new_drawing_request_opens_the_shared_dialog_and_adopts_the_created_drawing() {
    use layer_ui::{LengthUnit, NewDrawingAction};
    let headless = HeadlessApp::launch_default().unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let settled = |done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| headless.wait_until(Duration::from_secs(10), || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| done(s))
    });
    app.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    app.dispatch(UiAction::Invoke { command: CommandId::NewDocument }).unwrap();
    assert!(settled(&|s| s.document.new_drawing.is_some()), "a New request opens the shared dialog");
    let nd_id = app.shared.model.snapshot.load().as_ref().as_ref().unwrap().document.new_drawing.as_ref().unwrap().id;
    for action in [NewDrawingAction::Linked { linked: false }, NewDrawingAction::Unit { unit: LengthUnit::Px }, NewDrawingAction::Width { value: 640. },
        NewDrawingAction::Height { value: 480. }, NewDrawingAction::Name { text: "Harbor".into() }, NewDrawingAction::Create] {
        app.dispatch(UiAction::NewDrawing { id: nd_id, action }).unwrap();
    }
    assert!(settled(&|s| s.host.requests.is_empty() && s.document.new_drawing.is_none() && s.document.tabs.len() == 2
        && s.document.tabs.iter().any(|tab| tab.active && (tab.width, tab.height) == (640, 480))
        && s.document.document_file.unsaved_name.as_deref() == Some("Harbor")), "Create adopts a new named drawing and completes the request");
    let first = app.shared.model.snapshot.load().as_ref().as_ref().unwrap().document.tabs.iter().find(|tab| !tab.active).unwrap().id.clone();
    let presents = headless.canvas().presents();
    app.owner.send(layer_ui_owner::OwnerMsg::SelectDrawingTab(first.clone()));
    assert!(settled(&|s| s.document.tabs.iter().any(|tab| tab.active && tab.id == first) && s.document.document_file.unsaved_name.is_none()
        && headless.canvas().presents() > presents), "switching back starts the first drawing's canvas once the Harbor canvas retires");
    headless.close();
}

#[test]
fn copy_publishes_to_the_platform_clipboard_and_paste_reads_own_and_external_images() {
    use ctk_runtime::services::{ClipboardSource, DataPayload, PlatformServices};
    let headless = HeadlessApp::launch(HeadlessAppConfig::default()).unwrap();
    let layers = headless.wait_ready(Duration::from_secs(30)).unwrap().layer_labels.len();
    let (app, clipboard) = (headless.app(), headless.services());
    let run = |command| {
        app.dispatch(UiAction::Invoke { command }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(20), || {
            headless.advance_frame();
            app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| {
                s.host.requests.is_empty() && !s.document.document_file.busy && s.host.host_error.is_none()
            })
        }), "{command:?} settles without an error");
        headless.wait_idle(Duration::from_secs(10)).unwrap().layer_labels.len()
    };

    assert_eq!(run(CommandId::Copy), layers);
    let copied = clipboard.clipboard().expect("Copy publishes to the platform clipboard");
    let png = copied.png.clone().expect("Copy offers other applications a PNG");
    assert_eq!(copied.app.as_ref().map(|app| app.media_type), Some("application/x-capycanvas-clip"));
    assert_eq!(run(CommandId::PasteInPlace), layers + 1, "Paste reads this app's own copy");

    clipboard.write_clipboard(ClipboardSource::Clipboard, DataPayload { png: Some(png), ..DataPayload::default() }, Box::new(|_| {}));
    assert!(headless.wait_until(Duration::from_secs(5), || clipboard.clipboard().is_some_and(|payload| payload.app.is_none())));
    assert_eq!(run(CommandId::PasteInPlace), layers + 2, "Paste imports another application's PNG");
    headless.close();
}

#[test]
fn both_lassos_with_snap_select_a_painted_disc_by_its_edge() {
    use ctk_headless::MouseButton;
    const LONG: Duration = Duration::from_secs(30);
    const RADIUS: f32 = 160.;
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1600, 1000])).unwrap();
    headless.wait_ready(LONG).unwrap();
    let [x, y] = rect_center(headless.wait_idle(LONG).unwrap().work_area_logical.map(|v| v as f32));
    let on_disc = |degrees: f32, away: f32| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        [x + (RADIUS + away) * cos, y + (RADIUS + away) * sin]
    };
    let enabled = |command: CommandId| snapshot(&headless).commands.iter().any(|state| state.id == command && state.enabled);
    let selected = |expected: bool| {
        assert!(headless.wait_until(LONG, || { headless.advance_frame(); enabled(CommandId::Deselect) == expected }), "selected: {expected}");
        headless.wait_idle(LONG).unwrap();
    };
    let invoke = |command: CommandId| {
        assert!(enabled(command), "{command:?}");
        headless.app().dispatch(UiAction::Invoke { command }).unwrap();
        headless.wait_idle(LONG).unwrap();
    };
    let ring = |away: f32| -> Vec<u8> {
        headless.inject(HeadlessEvent::PointerLeave);
        headless.wait_idle(LONG).unwrap();
        let ([width, _], pixels) = headless.readback_canvas_bgra8().unwrap();
        (0..72).map(|step| {
            let [x, y] = on_disc(step as f32 * 5., away).map(|v| v.round() as usize);
            pixels[(y * width as usize + x) * 4 + 1]
        }).collect()
    };

    invoke(CommandId::EllipseSelect);
    headless.pointer_press(MouseButton::Primary, [x - RADIUS, y - RADIUS]);
    headless.advance_ms(16);
    headless.pointer_move([x + RADIUS, y + RADIUS]);
    headless.advance_ms(16);
    headless.pointer_release(MouseButton::Primary, [x + RADIUS, y + RADIUS]);
    selected(true);
    invoke(CommandId::FillSelection);
    invoke(CommandId::Deselect);
    let (dark, light) = (ring(-5.), ring(5.));
    let paper = *light.iter().min().unwrap() / 2;
    let is_paper = |ring: Vec<u8>| ring.iter().all(|&level| level > paper);
    assert!(paper > *dark.iter().max().unwrap(), "{dark:?} {light:?}");

    for tool in [CommandId::PolygonSelect, CommandId::Lasso] {
        invoke(tool);
        invoke(CommandId::SelectionSnap);
        if tool == CommandId::PolygonSelect {
            for step in 0..10 {
                headless.pointer_move(on_disc(step as f32 * 36. - 18., 30.));
                headless.advance_ms(16);
                headless.pointer_click(on_disc(step as f32 * 36., 7.));
                headless.advance_ms(16);
                if step == 4 {
                    headless.wait_idle(LONG).unwrap();
                    let (_, before) = headless.readback_canvas_bgra8().unwrap();
                    headless.pointer_move(on_disc(189., 7.));
                    headless.wait_idle(LONG).unwrap();
                    let ([width, _], after) = headless.readback_canvas_bgra8().unwrap();
                    let drawn = |away: std::ops::Range<i32>| (150..180).flat_map(|degrees| away.clone().map(move |away| (degrees, away))).filter(|&(degrees, away)| {
                        let [x, y] = on_disc(degrees as f32, away as f32).map(|v| v.round() as usize);
                        let at = (y * width as usize + x) * 4 + 1;
                        before[at].abs_diff(after[at]) > 60
                    }).count();
                    assert!(drawn(-2..3) > 15, "the line to the pointer follows the edge");
                    assert_eq!(drawn(-14..-4), 0, "it does not cut across the disc");
                }
            }
            headless.press_enter();
        } else {
            let hand: Vec<_> = (0..=175).map(|step| (on_disc(step as f32 * 2., 7. * (step as f32 / 8.).sin()), 0.6)).collect();
            headless.pen_stroke(&hand, 8);
        }
        selected(true);
        invoke(CommandId::ClearSelected);
        invoke(CommandId::Deselect);
        assert!(is_paper(ring(-5.)), "{tool:?} takes in the whole disc");
        invoke(CommandId::Undo);
        invoke(CommandId::Undo);
        invoke(CommandId::FillSelection);
        invoke(CommandId::Deselect);
        assert!(is_paper(ring(5.)), "{tool:?} takes in nothing beside the disc");
        invoke(CommandId::Undo);
        invoke(CommandId::Undo);
        invoke(CommandId::Deselect);
    }
    assert_eq!(headless.wait_idle(LONG).unwrap().host_error, None);
    headless.close();
}

#[test]
fn dropped_photos_become_layers_and_dropped_drawings_open_in_a_new_tab() {
    use ctk_runtime::services::{DataKinds, DataPayload, DropInput, DropPhase};
    use layer_ui_owner::FileHandle;
    let directory = unique_workspaces_dir("file-drop");
    let photo = directory.join("Dropped photo.png");
    std::fs::write(&photo, include_bytes!("../../layer-render-wgpu/src/fixtures/fill-pencil-references.png")).unwrap();
    let drawing = directory.join("Dropped drawing.capy");
    std::fs::write(&drawing, include_bytes!("../../layer-core/tests/compat/1.0.15/app-preview.capy")).unwrap();
    let headless = HeadlessApp::launch(HeadlessAppConfig::default()).unwrap();
    let layers = headless.wait_ready(Duration::from_secs(30)).unwrap().layer_labels.len();
    let app = headless.app();
    let canvas = rect_center(headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical.map(|v| v as f32));
    let drop = |file: &std::path::Path, landed: &dyn Fn(&layer_ui::UiSnapshot) -> bool| {
        headless.inject(HeadlessEvent::Drop(DropInput {
            phase: DropPhase::Drop, position_logical: canvas, kinds: DataKinds::FILES,
            payload: Some(DataPayload { files: vec![FileHandle::local(file)], ..DataPayload::default() }),
            feedback: Default::default(), time_ns: headless.clock().now_ns(),
        }));
        assert!(headless.wait_until(Duration::from_secs(20), || {
            headless.advance_frame();
            app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| {
                landed(s) && s.host.requests.is_empty() && !s.document.document_file.busy && s.host.host_error.is_none()
            })
        }), "the drop of {} lands without an error", file.display());
    };

    drop(&photo, &|s| s.document.layers.len() == layers + 1);
    assert_eq!(headless.wait_idle(Duration::from_secs(10)).unwrap().layer_labels.len(), layers + 1, "a dropped photo is placed as a layer");
    drop(&drawing, &|s| s.document.tabs.len() == 2);
    let snapshot = app.shared.model.snapshot.load_full();
    let location = snapshot.as_ref().as_ref().unwrap().document.document_file.location.clone();
    assert_eq!(location.map(|location| location.name), Some("Dropped drawing.capy".to_owned()), "a dropped drawing opens beside the current one");
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn input_injected_before_an_idle_wait_has_reached_the_app_when_the_wait_returns() {
    use ctk_runtime::services::{DataKinds, DataPayload, DropFeedback, DropInput, DropPhase};
    let headless = HeadlessApp::launch(HeadlessAppConfig::default()).unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let canvas = rect_center(headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical.map(|v| v as f32));
    for _ in 0..20 {
        let feedback = DropFeedback::default();
        headless.inject(HeadlessEvent::Drop(DropInput {
            phase: DropPhase::Enter, position_logical: canvas, kinds: DataKinds::FILES,
            payload: Some(DataPayload { files: vec![layer_ui_owner::FileHandle::local("Photo.png")], ..DataPayload::default() }),
            feedback: feedback.clone(), time_ns: headless.clock().now_ns(),
        }));
        headless.wait_idle(Duration::from_secs(10)).unwrap();
        assert_eq!(feedback.accepts(), Some(true), "the app has answered the drag by the time it reports idle");
        headless.inject(HeadlessEvent::Drop(DropInput {
            phase: DropPhase::Leave, position_logical: canvas, kinds: DataKinds::FILES, payload: None,
            feedback: DropFeedback::default(), time_ns: headless.clock().now_ns(),
        }));
    }
    headless.close();
}

#[test]
fn file_drags_explain_refusals_on_the_canvas_and_drop_onto_layer_rows_and_tabs() {
    use ctk_runtime::services::{DataKinds, DataPayload, DropFeedback, DropInput, DropPhase};
    use layer_ui_owner::FileHandle;
    let directory = unique_workspaces_dir("file-drag");
    let photo = directory.join("Dragged photo.png");
    std::fs::write(&photo, include_bytes!("../../layer-render-wgpu/src/fixtures/fill-pencil-references.png")).unwrap();
    let drawing = directory.join("Dragged drawing.capy");
    std::fs::write(&drawing, include_bytes!("../../layer-core/tests/compat/1.0.15/app-preview.capy")).unwrap();
    let headless = HeadlessApp::launch(HeadlessAppConfig::default()).unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let snapshot = || app.shared.model.snapshot.load_full().as_ref().as_ref().unwrap().clone();
    let canvas = rect_center(headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical.map(|v| v as f32));
    let drag = |phase, at: [f32; 2], files: &[&std::path::Path]| {
        let feedback = DropFeedback::default();
        headless.inject(HeadlessEvent::Drop(DropInput {
            phase, position_logical: at, kinds: DataKinds::FILES,
            payload: Some(DataPayload { files: files.iter().map(FileHandle::local).collect(), ..DataPayload::default() }),
            feedback: feedback.clone(), time_ns: headless.clock().now_ns(),
        }));
        headless.sync_shell();
        headless.advance_frame();
        if matches!(phase, DropPhase::Enter | DropPhase::Move) {
            assert!(headless.wait_until(Duration::from_secs(10), || feedback.accepts().is_some()), "the app answers the drag over {at:?}");
        }
        headless.wait_idle(Duration::from_secs(10)).unwrap();
        feedback.accepts()
    };
    let painted = |text: &str| app.query_inventory().unwrap().text_runs.iter().any(|run| run.text == text);
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let refusal = layer_ui::FileDropRefusal::DrawingBatch.message(&localization);
    let place = layer_ui::ImportIntent::Place.drop_label(&localization);

    assert_eq!(drag(DropPhase::Enter, canvas, &[&drawing, &photo]), Some(false), "the platform shows the drop as refused");
    assert!(painted(&refusal), "the canvas explains why a drawing and a photo cannot drop together");
    assert_eq!(drag(DropPhase::Move, canvas, &[&photo]), Some(true));
    assert!(painted(&place) && !painted(&refusal));
    drag(DropPhase::Leave, canvas, &[]);
    assert!(!painted(&place), "leaving the window clears the hint");

    let before = snapshot().document.layers.clone();
    let row = before.iter().position(|layer| layer.paper.is_none()).expect("an art layer");
    let [x, y, _, h] = app.target_rect(TargetQuery::LayerRow(before[row].id)).expect("the layer row is visible");
    let upper = [x + 40., y + h * 0.2];
    assert_eq!(drag(DropPhase::Enter, upper, &[&photo]), Some(true));
    assert!(!painted(&place), "a layer row shows its own position hint, not the canvas label");
    assert_eq!(drag(DropPhase::Move, upper, &[&drawing]), Some(false), "a drawing cannot drop onto a layer row");
    drag(DropPhase::Drop, upper, &[&photo]);
    assert!(headless.wait_until(Duration::from_secs(20), || {
        headless.advance_frame();
        let s = snapshot();
        s.document.layers.len() == before.len() + 1 && s.host.requests.is_empty() && !s.document.document_file.busy && s.host.host_error.is_none()
    }), "the photo dropped on a row lands as a layer");
    let after = snapshot().document.layers.clone();
    assert_eq!(after[row + 1].id, before[row].id, "the upper part of a row places the photo directly above it");

    let settled = |tabs: usize| headless.wait_until(Duration::from_secs(20), || {
        headless.advance_frame();
        let s = snapshot();
        s.document.tabs.len() == tabs && s.host.requests.is_empty() && !s.document.document_file.busy && s.host.host_error.is_none()
    });
    let header_text = |starts: &str| {
        headless.wait_settled(Duration::from_secs(10)).unwrap();
        let header = app.query_inventory().unwrap().header.rect;
        let run = app.query_inventory().unwrap().text_runs.into_iter().find(|run| run.text.starts_with(starts) && run.rect[1] < header[1] + header[3])
            .unwrap_or_else(|| panic!("{starts} is painted in the header"));
        [run.rect[0] + run.rect[2] * 0.5, run.rect[1] + run.rect[3] * 0.5]
    };
    let title = snapshot().document.tabs[0].title.clone();
    drag(DropPhase::Drop, header_text(&title), &[&drawing]);
    assert!(settled(2), "a drawing dropped on the single drawing's title opens beside it");
    drag(DropPhase::Drop, header_text("Dragged drawing.capy"), &[&drawing, &photo]);
    assert!(settled(4), "files dropped on the tabs open as drawings, even a drawing with a photo");
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn launched_files_open_as_tabs_in_order_after_the_current_request() {
    let directory = unique_workspaces_dir("launched-files");
    let drawing = include_bytes!("../../layer-core/tests/compat/1.0.15/app-preview.capy");
    let [first, photo, second] = ["Launched drawing.capy", "Launched photo.png", "Second drawing.capy"].map(|name| directory.join(name));
    std::fs::write(&first, drawing).unwrap();
    std::fs::write(&photo, include_bytes!("../../layer-render-wgpu/src/fixtures/fill-pencil-references.png")).unwrap();
    std::fs::write(&second, drawing).unwrap();
    let headless = HeadlessApp::launch(HeadlessAppConfig::default()).unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    app.open_files(vec![first, photo]);
    app.open_files(vec![second]);
    assert!(headless.wait_until(Duration::from_secs(30), || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| {
            s.document.tabs.len() == 3 && s.host.requests.is_empty() && !s.document.document_file.busy && s.host.host_error.is_none()
        })
    }), "both launches open every file without an error");
    let tabs = app.shared.model.snapshot.load().as_ref().as_ref().unwrap().document.tabs.clone();
    assert_eq!(tabs.iter().map(|tab| tab.title.as_str()).collect::<Vec<_>>(), ["Launched drawing.capy", "Launched photo", "Second drawing.capy"],
        "the first file replaces the untouched startup drawing and the second launch waits for the first");
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn workspace_manager_opens_creates_a_named_workspace_and_closes() {
    use layer_ui::{ManagerAction, ManagerPage, WorkspaceCommand, WorkspaceInput, workspace_input_action};
    let workspaces_dir = unique_workspaces_dir("workspace-manager");
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1280, 820]).with_workspaces_dir(workspaces_dir.clone()))
        .expect("launch headless app");
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    assert!(headless.wait_until(Duration::from_secs(15), || app.query_owner().is_ok_and(|q| q.workspace_ready && !q.workspace_busy)));
    let settled = |done: &dyn Fn(Option<&layer_ui::WorkspaceView>) -> bool| headless.wait_until(Duration::from_secs(10), || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| done(s.workspace_manager.as_deref()))
    });
    app.dispatch(UiAction::WorkspaceManager { command: WorkspaceCommand::Manage }).unwrap();
    assert!(settled(&|view| view.is_some_and(|v| v.page == Some(ManagerPage::Workspaces) && !v.rows.is_empty() && !v.busy)),
        "Manage publishes the manager with its rows");
    let rows = app.shared.model.snapshot.load().as_ref().as_ref().unwrap().workspace_manager.as_ref().unwrap().rows.len();
    app.dispatch(workspace_input_action(WorkspaceInput::Form { action: ManagerAction::New })).unwrap();
    assert!(settled(&|view| view.is_some_and(|v| v.prompt.as_ref().is_some_and(|p| p.name.is_some()))), "New opens the name prompt");
    let prompt = app.shared.model.snapshot.load().as_ref().as_ref().unwrap().workspace_manager.as_ref().unwrap().prompt_id;
    app.dispatch(workspace_input_action(WorkspaceInput::Submit { prompt, name: "Harbor Inks".into(), description: Some(String::new()), choice: None })).unwrap();
    assert!(settled(&|view| view.is_some_and(|v| v.prompt.is_none() && !v.busy && v.rows.len() == rows + 1 && v.name == "Harbor Inks")),
        "the named workspace is created, switched to and listed");
    app.dispatch(workspace_input_action(WorkspaceInput::Dismiss)).unwrap();
    assert!(settled(&|view| view.is_none()), "Dismiss closes the manager");
    headless.close();
    let _ = std::fs::remove_dir_all(&workspaces_dir);
}

#[test]
fn an_action_refused_during_a_workspace_change_is_a_passing_notice_not_a_canvas_failure() {
    use layer_ui::{ManagerPage, WorkspaceCommand, WorkspaceInput, workspace_input_action};
    use layer_ui_owner::OwnerMsg;
    let workspaces_dir = unique_workspaces_dir("refused-during-change");
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1280, 820]).with_workspaces_dir(workspaces_dir.clone()))
        .expect("launch headless app");
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    assert!(headless.wait_until(Duration::from_secs(15), || app.query_owner().is_ok_and(|q| q.workspace_ready && !q.workspace_busy)));
    let snapshot = || app.shared.model.snapshot.load_full().as_ref().clone().unwrap();
    app.dispatch(UiAction::WorkspaceManager { command: WorkspaceCommand::Manage }).unwrap();
    assert!(headless.wait_until(Duration::from_secs(10), || {
        headless.advance_frame();
        snapshot().workspace_manager.as_deref().is_some_and(|v| v.page == Some(ManagerPage::Workspaces) && !v.busy)
    }));
    let layers = snapshot().document.layers.len();
    app.owner.send(OwnerMsg::DispatchAsync { action: UiAction::Invoke { command: CommandId::AddLayer }, seq: 0, accepted_ns: 0, surface: None });
    assert!(headless.wait_until(Duration::from_secs(10), || {
        headless.advance_frame();
        snapshot().host.notice.is_some()
    }), "the refusal is shown as a notice");
    let refused = snapshot();
    assert_eq!(refused.host.notice.as_ref().unwrap().text, "A workspace change is in progress");
    assert_eq!(refused.host.host_error, None, "a refusal never asks to restart the canvas");
    assert_eq!(refused.document.layers.len(), layers);
    app.dispatch(workspace_input_action(WorkspaceInput::Dismiss)).unwrap();
    app.owner.send(OwnerMsg::DispatchAsync { action: UiAction::Invoke { command: CommandId::AddLayer }, seq: 0, accepted_ns: 0, surface: None });
    assert!(headless.wait_until(Duration::from_secs(10), || {
        headless.advance_frame();
        snapshot().document.layers.len() == layers + 1
    }), "editing continues once the manager closes");
    assert_eq!(headless.wait_idle(Duration::from_secs(10)).unwrap().host_error, None);
    headless.close();
    let _ = std::fs::remove_dir_all(&workspaces_dir);
}

#[test]
fn restart_canvas_clears_a_host_failure_and_painting_continues() {
    use layer_ui_owner::OwnerMsg;
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1504, 1003])).expect("launch headless app");
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    app.owner.send(OwnerMsg::DispatchAsync { action: UiAction::CompleteRequest { id: u32::MAX, error: None }, seq: 0, accepted_ns: 0, surface: None });
    assert!(headless.wait_until(Duration::from_secs(10), || app.query_owner().is_ok_and(|q| q.host_error.is_some())), "a failed host report is a host failure");
    app.owner.send(OwnerMsg::RestartCanvas);
    let before = headless.wait_idle(Duration::from_secs(10)).expect("Restart canvas clears the failure");
    let area = before.work_area_logical;
    let center = [(area[0] + area[2] * 0.5) as f32, (area[1] + area[3] * 0.5) as f32];
    headless.pen_stroke(&(0..=12).map(|i| ([center[0] + i as f32 * 10.0, center[1]], 0.7)).collect::<Vec<_>>(), 8);
    headless.sync_shell();
    assert!(headless.wait_until(Duration::from_secs(10), || app.query_owner()
        .is_ok_and(|q| q.document_revision > before.document_revision && q.frames_idle && q.host_error.is_none())),
        "a stroke after Restart canvas commits");
    headless.close();
}

#[test]
fn keymap_exports_to_the_chosen_file_and_imports_it_into_the_shared_preview() {
    use ctk_runtime::services::{FileChoice, FileChooserMode};
    use layer_ui::{PreferenceAction, SettingsPage};
    use layer_ui_owner::FileHandle;
    let directory = unique_workspaces_dir("keymap-files");
    let file = directory.join("Keys.capykeys");
    let headless = HeadlessApp::launch(HeadlessAppConfig::default()).unwrap();
    let chooser = headless.services();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let settled = |asked: usize, done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| headless.wait_until(Duration::from_secs(10), || {
        headless.advance_frame();
        chooser.chooser_requests().len() == asked && app.shared.model.snapshot.load().as_ref().as_ref()
            .is_some_and(|s| s.host.requests.is_empty() && s.host.host_error.is_none() && done(s))
    });
    app.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts }).unwrap();
    chooser.answer(FileChoice::Selected(vec![FileHandle::local(&file)]));
    app.dispatch(UiAction::Preferences { action: PreferenceAction::ExportKeymap }).unwrap();
    assert!(settled(1, &|_| file.exists()), "Export writes the keymap to the chosen file");
    assert!(matches!(chooser.chooser_requests()[0].mode, FileChooserMode::Save { .. }));
    chooser.answer(FileChoice::Selected(vec![FileHandle::local(&file)]));
    app.dispatch(UiAction::Preferences { action: PreferenceAction::ChooseKeymapFile }).unwrap();
    assert!(settled(2, &|s| s.preferences.as_ref().as_ref().is_some_and(|p| p.keymap.import.is_some())),
        "Import reads the chosen file into the shared preview");
    assert_eq!(chooser.chooser_requests()[1].filters[0].extensions, ["capykeys"]);
    headless.close();
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn place_image_asks_for_several_images_and_places_each_chosen_one() {
    use ctk_runtime::services::{FileChoice, FileChooserMode};
    use layer_ui_owner::FileHandle;
    let directory = unique_workspaces_dir("place-image");
    let photos = ["First photo.png", "Second photo.png"].map(|name| directory.join(name));
    for photo in &photos { std::fs::write(photo, include_bytes!("../../layer-render-wgpu/src/fixtures/fill-pencil-references.png")).unwrap(); }
    let headless = HeadlessApp::launch(HeadlessAppConfig::default()).unwrap();
    let chooser = headless.services();
    let layers = headless.wait_ready(Duration::from_secs(30)).unwrap().layer_labels.len();
    let app = headless.app();
    chooser.answer(FileChoice::Selected(photos.iter().map(FileHandle::local).collect()));
    app.dispatch(UiAction::Invoke { command: CommandId::ImportImage }).unwrap();
    assert!(headless.wait_until(Duration::from_secs(20), || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| s.document.layers.len() == layers + 2
            && s.host.requests.is_empty() && s.progress.is_none() && s.host.host_error.is_none())
    }), "both chosen images are placed as layers");
    let request = &chooser.chooser_requests()[0];
    assert_eq!(request.mode, FileChooserMode::Open { multiple: true });
    assert!(request.filters[0].extensions.contains(&"png") && !request.filters[0].extensions.contains(&"capy"));
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

fn untagged_jpeg(path: &std::path::Path) {
    use layer_core::color::{ColorProfile, SampleDepth, source::{SourceBuilder, SourceChannels, SourceInterpretation}};
    let interpretation = SourceInterpretation { channels: SourceChannels::Rgb, depth: SampleDepth::U8, profile: ColorProfile::default(), profile_assumed: true };
    let mut builder = SourceBuilder::new([3, 1], interpretation, 1024).unwrap();
    builder.push_row(&[230, 75, 100, 245, 180, 100, 25, 190, 110]).unwrap();
    let mut jpeg = Vec::new();
    layer_color::photo::write_jpeg(&mut jpeg, &builder.finish().unwrap(),
        layer_color::photo::JpegEncodeOptions::from_memory_budget(95, layer_color::photo::PhotoMemoryBudget::from_limit(1 << 30))).unwrap();
    let mut untagged = jpeg[..2].to_vec();
    let mut at = 2;
    while jpeg[at + 1] != 0xda {
        let len = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]])) + 2;
        if jpeg[at + 1] != 0xe2 { untagged.extend_from_slice(&jpeg[at..at + len]); }
        at += len;
    }
    untagged.extend_from_slice(&jpeg[at..]);
    std::fs::write(path, untagged).unwrap();
}

#[test]
fn converting_the_drawing_compares_applies_undoes_and_opens_a_flattened_copy() {
    use layer_core::color::RgbSpace;
    use layer_ui::{ColorChangeDialogAction as A, ColorChangeDialogView};
    let headless = HeadlessApp::launch(HeadlessAppConfig::default()).unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let snapshot = || app.shared.model.snapshot.load_full().as_ref().clone().unwrap();
    let settled = |done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| headless.wait_until(Duration::from_secs(30), || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| done(s))
    });
    let idle = |s: &layer_ui::UiSnapshot| s.color_change_dialog.is_none() && s.host.requests.is_empty() && s.host.host_error.is_none() && s.progress.is_none();
    let space = |space: RgbSpace| RgbSpace::ALL.iter().position(|value| *value == space).unwrap();
    let open = || {
        app.dispatch(UiAction::Invoke { command: CommandId::ConvertColorSpace }).unwrap();
        assert!(settled(&|s| s.color_change_dialog.is_some()), "Convert opens its dialog");
        snapshot().color_change_dialog.clone().unwrap()
    };
    let act = |view: &ColorChangeDialogView, action| app.dispatch(UiAction::ColorChangeDialog { id: view.id, action }).unwrap();
    let current = |view: &ColorChangeDialogView| view.space.as_ref().unwrap().selected;
    let ready = |s: &layer_ui::UiSnapshot| s.color_change_dialog.as_ref().is_some_and(|view| view.ready);

    let view = open();
    assert_eq!(current(&view), space(RgbSpace::Srgb));
    act(&view, A::Space { index: space(RgbSpace::DisplayP3) });
    assert!(settled(&ready), "a new space compares before it applies");
    act(&view, A::Apply);
    assert!(settled(&idle), "the converted drawing is adopted");
    let view = open();
    assert_eq!(current(&view), space(RgbSpace::DisplayP3));
    act(&view, A::Cancel);
    assert!(settled(&idle));

    app.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    assert!(settled(&idle), "undo restores the earlier colour space");
    let view = open();
    assert_eq!(current(&view), space(RgbSpace::Srgb));
    act(&view, A::Space { index: space(RgbSpace::DisplayP3) });
    act(&view, A::Result { index: 1 });
    assert!(settled(&|s| ready(s) && s.color_change_dialog.as_ref().is_some_and(|view| view.result.as_ref().is_some_and(|result| result.selected == 1))));
    act(&view, A::Apply);
    assert!(settled(&idle), "the flattened copy opens as a drawing");
    let view = open();
    assert_eq!(current(&view), space(RgbSpace::DisplayP3), "the copy is in the converted space");
    act(&view, A::Cancel);
    assert!(settled(&idle));
    headless.close();
}

#[test]
fn repairing_and_rasterizing_a_photo_source_compare_before_they_apply() {
    use ctk_runtime::services::FileChoice;
    use layer_ui::{SourceDialogAction, SourceDialogView};
    use layer_ui_owner::FileHandle;
    let directory = unique_workspaces_dir("source-edit");
    let photo = directory.join("Source photo.jpg");
    untagged_jpeg(&photo);
    let headless = HeadlessApp::launch(HeadlessAppConfig::default()).unwrap();
    let chooser = headless.services();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let snapshot = || app.shared.model.snapshot.load_full().as_ref().clone().unwrap();
    let settled = |done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| headless.wait_until(Duration::from_secs(20), || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| done(s))
    });
    chooser.answer(FileChoice::Selected(vec![FileHandle::local(&photo)]));
    app.dispatch(UiAction::Invoke { command: CommandId::OpenDocument }).unwrap();
    assert!(settled(&|s| s.document.tabs.iter().any(|tab| tab.title.starts_with("Source photo")) && s.host.requests.is_empty()), "the photo opens");
    let ready = |s: &layer_ui::UiSnapshot| s.source_dialog.as_deref().is_some_and(|view: &SourceDialogView| view.ready);
    for command in [CommandId::RepairSourceProfile, CommandId::RasterizeSource] {
        app.dispatch(UiAction::Invoke { command }).unwrap();
        assert!(settled(&ready), "{command:?} compares before it applies");
        let view = snapshot().source_dialog.clone().unwrap();
        if let Some((_, choices, _)) = &view.profile {
            let index = choices.iter().position(|name| name.contains("Display P3")).unwrap();
            app.dispatch(UiAction::SourceDialog { id: view.id, action: SourceDialogAction::Pick { index } }).unwrap();
            assert!(settled(&|s| ready(s) && s.source_dialog.as_ref().and_then(|v| v.profile.as_ref()).is_some_and(|(_, _, selected)| *selected == index)),
                "a new profile compares again");
        }
        app.dispatch(UiAction::SourceDialog { id: view.id, action: SourceDialogAction::Apply }).unwrap();
        assert!(settled(&|s| s.source_dialog.is_none() && s.host.requests.is_empty() && s.host.host_error.is_none()), "{command:?} applies");
    }
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_profile_added_from_the_photo_prompt_is_saved_for_export_and_managed() {
    use ctk_runtime::services::FileChoice;
    use layer_core::color::{ColorProfile, RgbSpace};
    use layer_ui::{ImportPromptAction, ImportPromptView, saved_profiles::{ProfileTarget, SavedProfileAction as P}};
    use layer_ui_owner::FileHandle;
    let directory = unique_workspaces_dir("saved-profiles");
    let photo = directory.join("Untagged.jpg");
    untagged_jpeg(&photo);
    let icc = directory.join("Printer.icc");
    std::fs::write(&icc, layer_color::profile_bytes(&ColorProfile::Builtin(RgbSpace::AdobeRgb)).unwrap()).unwrap();
    let storage = directory.join("storage");
    let headless = HeadlessApp::launch(HeadlessAppConfig { storage_roots: Some(layer_ui_owner::StorageRoots::within(&storage)), ..Default::default() }).unwrap();
    let chooser = headless.services();
    headless.open_new_drawing_from_gallery(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let snapshot = || app.shared.model.snapshot.load_full().as_ref().clone().unwrap();
    let settled = |done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| headless.wait_until(Duration::from_secs(20), || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| done(s))
    });
    let saved = |action| app.dispatch(UiAction::SavedProfile { action }).unwrap();
    let mut settings = snapshot().settings.settings.clone();
    settings.photo_open.missing_profile = layer_ui::MissingProfilePolicy::Ask;
    app.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
    chooser.answer(FileChoice::Selected(vec![FileHandle::local(&photo)]));
    app.dispatch(UiAction::Invoke { command: CommandId::OpenDocument }).unwrap();
    assert!(settled(&|s| matches!(s.import_prompt.as_deref(), Some(ImportPromptView::Interpret { .. }))), "the untagged photo asks for its profile");
    let id = snapshot().import_prompt.as_ref().unwrap().id();

    chooser.answer(FileChoice::Selected(vec![FileHandle::local(&icc)]));
    saved(P::Add { target: Some(ProfileTarget::Interpret { id }) });
    let chosen = |s: &layer_ui::UiSnapshot| matches!(s.import_prompt.as_deref(),
        Some(ImportPromptView::Interpret { choices, selected, .. }) if *selected + 1 == choices.len() && choices.len() > RgbSpace::ALL.len());
    assert!(settled(&|s| s.saved_profiles.len() == 1 && chosen(s)), "the added profile is saved and chosen for the photo");
    app.dispatch(UiAction::ImportPrompt { id, action: ImportPromptAction::Use }).unwrap();
    assert!(settled(&|s| s.import_prompt.is_none() && s.host.requests.is_empty() && s.host.host_error.is_none()), "the photo opens");

    app.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
    assert!(settled(&|s| s.export_dialog.is_some()), "Export opens");
    let export = snapshot().export_dialog.as_ref().unwrap().id;
    let profile = snapshot().saved_profiles[0].clone();
    let name = profile.display_name(&snapshot().settings.localization);
    saved(P::Use { target: ProfileTarget::Export { id: export }, id: profile.id.clone() });
    assert!(settled(&|s| s.export_dialog.as_ref().is_some_and(|published| {
        let view = &published.view;
        view.profiles.iter().find(|choice| choice.value == view.fields.profile).is_some_and(|choice| &*choice.label == name.as_str())
    })), "Export uses the saved profile");
    app.dispatch(UiAction::RespondExportDialog { id: export, export: false }).unwrap();
    assert!(settled(&|s| s.export_dialog.is_none() && s.host.requests.is_empty()));

    saved(P::Manage);
    assert!(settled(&|s| s.profile_manager.as_ref().is_some_and(|view| !view.busy && view.rows.len() == 1 && view.rows[0].visible)), "the manager lists it");
    saved(P::Show { id: profile.id.clone(), visible: false });
    assert!(settled(&|s| s.profile_manager.as_ref().is_some_and(|view| !view.busy && !view.rows[0].visible)), "it can be hidden from menus");
    saved(P::Remove { id: profile.id.clone() });
    assert!(settled(&|s| s.profile_manager.as_ref().is_some_and(|view| !view.busy && view.rows.is_empty()) && s.saved_profiles.is_empty()), "and removed");
    saved(P::Close);
    assert!(settled(&|s| s.profile_manager.is_none()));
    assert!(icc.exists(), "removing a saved profile keeps the original file");
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn opening_an_untagged_photo_asks_for_its_profile_when_settings_ask() {
    use ctk_runtime::services::FileChoice;
    use layer_ui::{ImportPromptAction, ImportPromptView};
    use layer_ui_owner::FileHandle;
    let directory = unique_workspaces_dir("interpret");
    let photo = directory.join("Untagged.jpg");
    untagged_jpeg(&photo);
    let headless = HeadlessApp::launch(HeadlessAppConfig::default()).unwrap();
    let chooser = headless.services();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let snapshot = || app.shared.model.snapshot.load_full().as_ref().clone().unwrap();
    let mut settings = snapshot().settings.settings.clone();
    settings.photo_open.missing_profile = layer_ui::MissingProfilePolicy::Ask;
    app.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
    let settled = |done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| headless.wait_until(Duration::from_secs(20), || {
        headless.advance_frame();
        app.shared.model.snapshot.load().as_ref().as_ref().is_some_and(|s| done(s))
    });
    chooser.answer(FileChoice::Selected(vec![FileHandle::local(&photo)]));
    app.dispatch(UiAction::Invoke { command: CommandId::OpenDocument }).unwrap();
    assert!(settled(&|s| matches!(s.import_prompt.as_deref(), Some(ImportPromptView::Interpret { .. })) && s.progress.is_none()),
        "an untagged photo asks for its profile before it opens");
    let id = snapshot().import_prompt.as_ref().unwrap().id();
    app.dispatch(UiAction::ImportPrompt { id, action: ImportPromptAction::Use }).unwrap();
    assert!(settled(&|s| s.import_prompt.is_none() && s.document.tabs.iter().any(|tab| tab.title.starts_with("Untagged"))
        && s.host.requests.is_empty() && s.host.host_error.is_none()), "Use opens the photo with the chosen profile");

    let layers = snapshot().document.layers.len();
    chooser.answer(FileChoice::Selected(vec![FileHandle::local(&photo)]));
    app.dispatch(UiAction::Invoke { command: CommandId::ImportImage }).unwrap();
    assert!(settled(&|s| s.import_prompt.is_some() && s.progress.is_none()), "placing an untagged photo asks too");
    let id = snapshot().import_prompt.as_ref().unwrap().id();
    app.dispatch(UiAction::ImportPrompt { id, action: ImportPromptAction::Use }).unwrap();
    assert!(settled(&|s| s.import_prompt.is_none() && s.document.layers.len() == layers + 1 && s.host.requests.is_empty() && s.host.host_error.is_none()),
        "Use places the photo with the chosen profile");
    headless.close();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn per_drawing_close_keeps_window_open_and_a_window_close_asks_in_place_of_its_prompt() {
    let workspaces_dir = unique_workspaces_dir("close-drawing");
    let headless = HeadlessApp::launch(
        HeadlessAppConfig::default()
            .with_initial_size([1280, 820])
            .with_workspaces_dir(workspaces_dir.clone()),
    )
    .expect("launch headless app");
    let initial = headless
        .wait_ready(Duration::from_secs(30))
        .expect("ready");
    let initial_layers = initial.layer_labels.len();
    let published = |node| headless.accessibility().latest_tree().is_some_and(|tree| tree.nodes.iter().any(|(id, _)| *id == node));

    headless
        .app()
        .dispatch(UiAction::Invoke {
            command: CommandId::AddLayer,
        })
        .expect("modify drawing");
    let modified = headless.wait_idle(Duration::from_secs(10)).expect("idle");
    assert_eq!(modified.layer_labels.len(), initial_layers + 1);

    headless
        .app()
        .dispatch(UiAction::Invoke {
            command: CommandId::CloseDocument,
        })
        .expect("request per-drawing close");
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless
                .app()
                .shared
                .model
                .snapshot
                .load()
                .as_ref()
                .as_ref()
                .is_some_and(|s| pending_close_confirm(&s.host.requests).is_some())
                && [CLOSE_CONFIRM_CANCEL_NODE_ID, CLOSE_CONFIRM_DISCARD_NODE_ID, CLOSE_CONFIRM_SAVE_NODE_ID].into_iter().all(published)
        }),
        "CommandId::CloseDocument on modified drawing did not open Save/Discard/Cancel prompt"
    );
    assert!(headless.app().is_open());

    assert!(headless.accessibility().send_action(ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: CLOSE_CONFIRM_SAVE_NODE_ID,
        data: None,
    }));
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless
                .app()
                .shared
                .model
                .snapshot
                .load()
                .as_ref()
                .as_ref()
                .is_some_and(|s| {
                    pending_close_confirm(&s.host.requests).is_none()
                        && s.document.document_file.modified
                })
        }),
        "Save on untitled drawing must keep modified drawing safely open"
    );
    assert!(headless.wait_until(Duration::from_secs(10), || !published(CLOSE_CONFIRM_SAVE_NODE_ID)), "the closed prompt leaves the accessibility tree");
    assert_eq!(
        headless.app().query_owner().unwrap().layer_labels.len(),
        initial_layers + 1
    );
    assert!(headless.app().is_open());

    headless
        .app()
        .dispatch(UiAction::Invoke {
            command: CommandId::CloseDocument,
        })
        .expect("reopen close confirm");
    assert!(headless.wait_until(Duration::from_secs(10), || published(CLOSE_CONFIRM_CANCEL_NODE_ID)));
    assert!(headless.accessibility().send_action(ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: CLOSE_CONFIRM_CANCEL_NODE_ID,
        data: None,
    }));
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.app().target_rect(TargetQuery::CloseConfirm(CloseDecision::Cancel)).is_none()
        }),
        "Cancel did not dismiss close confirmation"
    );
    assert!(headless.wait_until(Duration::from_secs(10), || !published(CLOSE_CONFIRM_CANCEL_NODE_ID)), "the cancelled prompt leaves the accessibility tree");
    assert_eq!(
        headless.app().query_owner().unwrap().layer_labels.len(),
        initial_layers + 1
    );
    assert!(headless.app().is_open());

    headless
        .app()
        .dispatch(UiAction::Invoke {
            command: CommandId::CloseDocument,
        })
        .expect("reopen close confirm for discard");
    assert!(headless.wait_until(Duration::from_secs(10), || published(CLOSE_CONFIRM_DISCARD_NODE_ID)));
    assert!(headless.accessibility().send_action(ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: CLOSE_CONFIRM_DISCARD_NODE_ID,
        data: None,
    }));
    assert!(
        headless.wait_until(Duration::from_secs(15), || {
            headless
                .app()
                .query_owner()
                .is_ok_and(|q| q.layer_labels.len() == initial_layers && q.frames_idle)
                && headless
                    .app()
                    .shared
                    .model
                    .snapshot
                    .load()
                    .as_ref()
                    .as_ref()
                    .is_some_and(|s| !s.document.document_file.modified)
        }),
        "Discard did not close the modified drawing cleanly"
    );
    assert!(
        headless.app().is_open(),
        "per-drawing close must not close the window"
    );

    headless
        .app()
        .dispatch(UiAction::Invoke {
            command: CommandId::AddLayer,
        })
        .expect("modify fresh drawing");
    let _ = headless.wait_idle(Duration::from_secs(10)).expect("idle");
    headless
        .app()
        .dispatch(UiAction::Invoke {
            command: CommandId::CloseDocument,
        })
        .expect("open prompt before window close");
    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless
                .app()
                .target_rect(TargetQuery::CloseConfirm(CloseDecision::Cancel))
                .is_some_and(|r| {
                    headless
                        .app()
                        .shared
                        .ui
                        .presented_hits()
                        .regions
                        .opaque_at(rect_center(r))
                })
        })
    );

    headless.inject(HeadlessEvent::CloseWindow);
    headless.sync_shell();
    press_shown(&headless, TargetQuery::WindowQuestion { proceed: false });
    assert!(headless.wait_until(Duration::from_secs(10), || {
        [TargetQuery::WindowQuestion { proceed: false }, TargetQuery::CloseConfirm(CloseDecision::Cancel)].iter().all(|&button| headless.app().target_rect(button).is_none())
    }), "the window asks in place of the drawing, and Cancel ends both questions");
    assert!(headless.app().is_open() && snapshot(&headless).document.document_file.modified);

    headless.app().dispatch(UiAction::Invoke { command: CommandId::CloseDocument }).unwrap();
    press_shown(&headless, TargetQuery::CloseConfirm(CloseDecision::Discard));
    assert!(headless.wait_until(Duration::from_secs(15), || !snapshot(&headless).document.document_file.modified));
    headless.inject(HeadlessEvent::CloseWindow);
    headless.sync_shell();
    assert!(headless.wait_until(Duration::from_secs(15), || !headless.app().is_open()), "without unsaved work the window closes at once");

    headless.close();
    let _ = std::fs::remove_dir_all(&workspaces_dir);
}

#[test]
fn column_drawer_pull_and_workspace_switch_journey() {
    let workspaces_dir = unique_workspaces_dir("drawer-pull-switch");
    let headless = HeadlessApp::launch(
        HeadlessAppConfig::default()
            .with_initial_size([1600, 1000])
            .with_workspaces_dir(workspaces_dir.clone()),
    )
    .expect("launch headless app");
    headless
        .wait_ready(Duration::from_secs(30))
        .expect("ready");

    assert!(
        headless.wait_until(Duration::from_secs(15), || {
            headless
                .app()
                .query_owner()
                .is_ok_and(|q| q.workspace_ready && !q.workspace_busy)
        }),
        "workspaces never became ready"
    );

    let (column, group, was_drawers, other_workspace) = {
        let snap = headless
            .app()
            .shared
            .model
            .snapshot
            .load_full()
            .as_ref()
            .clone()
            .expect("workspace snapshot");
        let group = snap
            .layout
            .workspace
            .layout
            .panel_group(Panel::Layers)
            .expect("Layers panel group");
        let column = snap
            .layout
            .workspace
            .layout
            .column_for_group(group)
            .or_else(|| snap.layout.workspace.layout.collapsed_column_for_group(group))
            .expect("Layers column");
        let was_drawers = snap.layout.workspace.layout.column_stack(column).drawers;
        let current_ws = headless
            .app()
            .query_owner()
            .ok()
            .and_then(|q| q.workspace_id);
        let other_ws = if current_ws.as_deref() == Some("builtin:workspace:photographer") {
            "builtin:workspace:illustrator".to_owned()
        } else {
            "builtin:workspace:photographer".to_owned()
        };
        (column, group, was_drawers, other_ws)
    };

    if !was_drawers {
        headless
            .app()
            .dispatch(UiAction::Customize {
                action: layer_ui::CustomizationAction::SetColumnDrawers {
                    column,
                    drawers: true,
                },
            })
            .expect("enable column drawers");
        let _ = headless.wait_idle(Duration::from_secs(10)).expect("idle after drawers mode");
    }

    headless
        .app()
        .dispatch(UiAction::Customize {
            action: layer_ui::CustomizationAction::ToggleColumnDrawer {
                group,
                panel: Panel::Layers,
            },
        })
        .expect("open Layers column drawer");
    let settled = headless
        .wait_idle(Duration::from_secs(10))
        .expect("idle after opening Layers drawer");
    let snap_before_drag = headless
        .app()
        .shared
        .model
        .snapshot
        .load_full()
        .as_ref()
        .clone()
        .expect("snapshot before drawer pull");
    assert!(
        !snap_before_drag.customization.column_drawers.is_empty(),
        "Layers column drawer should be open before pull"
    );

    assert!(
        headless.wait_until(Duration::from_secs(10), || {
            headless.app().target_rect(TargetQuery::DrawerGrip(Panel::Layers)).is_some()
        }),
        "drawer:layers grip did not appear"
    );
    let drawer_a11y = || {
        headless.accessibility().latest_tree().is_some_and(|tree| {
            let nodes: std::collections::HashMap<_, _> = tree.nodes.into_iter().collect();
            nodes.values().any(|n| {
                n.author_id().is_some_and(|a| a.starts_with("column-drawer-")) && n.children().contains(&LAYERS_LIST_NODE_ID)
            })
        })
    };
    assert!(
        headless.wait_until(Duration::from_secs(10), drawer_a11y),
        "the opened Layers drawer and its layer list must reach the accessibility tree"
    );
    let grip = headless
        .app()
        .target_rect(TargetQuery::DrawerGrip(Panel::Layers))
        .expect("drawer:layers grip");
    let start = rect_center(grip);
    let area = settled.work_area_logical;
    let center = [
        (area[0] + area[2] * 0.5) as f32,
        (area[1] + area[3] * 0.5) as f32,
    ];

    headless.touch_drag(1, start, center, 10, 8);
    headless.sync_shell();
    let after_drag = headless
        .wait_idle(Duration::from_secs(10))
        .expect("idle after drawer pull");
    assert_eq!(
        after_drag.host_error, None,
        "drawer pull must not surface a host error"
    );
    let snap_after_drag = headless
        .app()
        .shared
        .model
        .snapshot
        .load_full()
        .as_ref()
        .clone()
        .expect("snapshot after drawer pull");
    assert!(
        snap_after_drag
            .layout
            .workspace
            .layout
            .floating
            .iter()
            .any(|g| g.root.id() == group),
        "dragging Layers drawer to canvas center should float its group"
    );

    headless
        .app()
        .switch_workspace(other_workspace.clone())
        .expect("switch workspace after drawer pull");
    assert!(
        headless.wait_until(Duration::from_secs(15), || {
            headless.app().query_owner().is_ok_and(|q| {
                q.workspace_id.as_deref() == Some(other_workspace.as_str())
                    && q.workspace_ready
                    && !q.workspace_busy
                    && q.host_error.is_none()
            })
        }),
        "workspace switch after drawer pull did not complete cleanly"
    );

    headless.close();
    let _ = std::fs::remove_dir_all(&workspaces_dir);
}

#[test]
fn auto_select_drives_background_region_cache_frames_while_idle() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900]))
        .expect("launch headless app");
    headless
        .wait_ready(Duration::from_secs(30))
        .expect("initial headless readiness");

    let doc = layer_ui::new_drawing(
        2048,
        1024,
        &layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
    )
    .expect("new 2048x1024 drawing");
    headless.app().open_project(doc).expect("open 2048x1024 project");
    let before = headless.wait_idle(Duration::from_secs(15)).expect("idle after open");
    assert!(!before.region_cache_prepared, "no region cache is prepared before AutoSelect");

    headless
        .app()
        .dispatch(UiAction::Invoke {
            command: CommandId::AutoSelect,
        })
        .expect("dispatch AutoSelect");

    let mut after = None;
    let mut sample = |done: fn(&layer_ui_owner::owner_state::OwnerQuery) -> bool| {
        let query = headless.app().query_owner().unwrap();
        let finished = done(&query);
        after = Some(query);
        finished
    };
    headless.wait_until(Duration::from_secs(10), || sample(|query| query.region_cache_prepared));
    headless.wait_until(Duration::from_secs(60), || sample(|query| query.region_cache_prepared
        || query.frames_idle && !query.compiling_shaders && !query.pending_document_edits));
    let after = after.unwrap();
    headless.close();
    assert!(
        after.region_cache_prepared,
        "owner did not drive the idle background region-cache prewarm to completion: frames {} -> {}",
        before.frames_rendered, after.frames_rendered
    );
}

#[test]
fn theme_switch_coalesced_before_present_repaints_header_and_panels() {
    let luma_stats = |extent: [u32; 2], bgra: &[u8], rect: [f32; 4]| -> (f32, f32, f32) {
        let x0 = (rect[0].floor().max(0.0) as u32).min(extent[0]);
        let y0 = (rect[1].floor().max(0.0) as u32).min(extent[1]);
        let x1 = ((rect[0] + rect[2]).ceil().max(0.0) as u32).min(extent[0]);
        let y1 = ((rect[1] + rect[3]).ceil().max(0.0) as u32).min(extent[1]);
        let (mut sum, mut count, mut min_l, mut max_l) = (0.0f64, 0u64, f32::INFINITY, f32::NEG_INFINITY);
        for y in y0..y1 {
            for x in x0..x1 {
                let idx = ((y * extent[0] + x) * 4) as usize;
                if bgra[idx + 3] > 20 {
                    let scale = 255.0 / f64::from(bgra[idx + 3]);
                    let l = ((0.114 * f64::from(bgra[idx])
                        + 0.587 * f64::from(bgra[idx + 1])
                        + 0.299 * f64::from(bgra[idx + 2])) * scale).min(255.0) as f32;
                    sum += f64::from(l);
                    min_l = min_l.min(l);
                    max_l = max_l.max(l);
                    count += 1;
                }
            }
        }
        assert!(count > 0, "empty opaque region for {rect:?}");
        ((sum / count as f64) as f32, min_l, max_l)
    };

    let headless = HeadlessApp::launch(
        HeadlessAppConfig::default()
            .with_initial_size([1600, 1000])
            .with_presentation_mode(PresentationMode::Manual),
    )
    .expect("launch headless app");
    headless.wait_ready(Duration::from_secs(30)).expect("headless manual app ready");
    let app = headless.app();
    let present = || {
        let vblanks = headless.presentation().vblank_epoch();
        headless.present_latest_frame(Duration::from_secs(5)).unwrap();
        assert_eq!(headless.presentation().vblank_epoch(), vblanks + 1, "one vblank must present everything the switch changes");
    };
    let header_rect = app.target_rect(TargetQuery::MainMenu).expect("MainMenu rect");
    let left_panel_rect = app.target_rect(TargetQuery::SizeSlider).expect("SizeSlider rect");
    let panel_rect = app.target_rect(TargetQuery::LayersList).expect("LayersList rect");
    let expect_theme = |theme: Theme, when: &str| {
        let (ext, bgra) = headless.readback_composed_bgra8().expect("composed readback");
        let (header, header_min, header_max) = luma_stats(ext, &bgra, header_rect);
        let left = luma_stats(ext, &bgra, left_panel_rect).0;
        let panel = luma_stats(ext, &bgra, panel_rect).0;
        if theme == Theme::Dark {
            assert!(header < 75.0 && header_max > 170.0, "expected dark header chip with light ink {when}, got mean={header} max={header_max} (panel={panel})");
            assert!(left < 95.0, "expected dark left panel {when}, got luma {left}");
            assert!(panel < 90.0, "expected dark panel {when}, got luma {panel} (header={header})");
        } else {
            assert!(header > 105.0 && header_min < 85.0, "expected light header chip with dark ink {when}, got mean={header} min={header_min} (panel={panel})");
            assert!(left > 140.0, "expected light left panel {when}, got luma {left}");
            assert!(panel > 160.0, "expected light panel {when}, got luma {panel} (header={header})");
        }
    };

    let main_before_dark = headless.presentation().main_presents();
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    app.sync_ui();
    present();
    assert!(headless.presentation().main_presents() > main_before_dark);
    expect_theme(Theme::Dark, "in dark theme");

    let first_layer_id = app
        .shared
        .model
        .snapshot
        .load_full()
        .as_ref()
        .as_ref()
        .and_then(|s| s.document.layers.first().map(|l| l.id))
        .expect("initial layer id");

    let presents_before_light = app.ui_presents();
    let main_before_light = headless.presentation().main_presents();
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    app.sync_ui();
    dispatch_offered(app, UiAction::Effect { action: layer_ui::EffectAction::LayerOpacity { layer: first_layer_id, opacity: 0.5 } });
    app.sync_ui();
    assert_eq!(app.ui_presents(), presents_before_light, "manual mode must coalesce both scenes before tick_vblank");
    present();
    assert!(headless.presentation().main_presents() > main_before_light);
    expect_theme(Theme::Light, "after coalesced switch");

    let presents_before_dark = app.ui_presents();
    let main_before_return = headless.presentation().main_presents();
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    app.sync_ui();
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    app.sync_ui();
    assert_eq!(app.ui_presents(), presents_before_dark, "manual mode must coalesce theme switch and follow-up rebuild before tick_vblank");
    present();
    assert!(headless.presentation().main_presents() > main_before_return);
    expect_theme(Theme::Dark, "after coalesced return to dark");

    headless.close();
}

#[test]
fn reversing_a_touch_resize_restores_the_visible_dock_from_either_side() {
    use ctk_headless::InputPhase;

    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1920, 1080]).with_scale(2.)).unwrap();
    let timeout = Duration::from_secs(10);
    headless.wait_ready(timeout).unwrap();
    let app = headless.app();
    let geometry = || (app.query_owner().unwrap().work_area_logical[2], app.target_rect(TargetQuery::RightColumnEdge).unwrap()[0]);
    let settled_geometry = |reached: &dyn Fn((f64, f32)) -> bool| {
        let mut last = geometry();
        let found = (0..120).any(|_| {
            headless.advance_frame();
            headless.wait_settled(timeout).unwrap();
            last = geometry();
            reached(last)
        });
        (found, last)
    };
    for (inset, y) in [(-8., 118.), (14., 238.)] {
        headless.wait_idle(timeout).unwrap();
        let (width, edge) = geometry();
        let x = edge + inset;
        let send = |phase, x| touch(&headless, 0, phase, [x, y]);
        send(InputPhase::Down, x);
        for dx in [-18., -40., -72., -110.] { send(InputPhase::Move, x + dx); }
        headless.advance_ms(300);
        let (moved, held) = settled_geometry(&|(w, e)| w < width - 60. && e < edge - 60.);
        for position in [x - 55., x - 25., edge + 3.] { send(InputPhase::Move, position); }
        headless.advance_ms(250);
        send(InputPhase::Up, edge + 3.);
        let (restored, released) = settled_geometry(&|(w, e)| (w - width).abs() <= 2. && (e - edge).abs() <= 2.);
        assert!(restored, "released at inset {inset}: original {:?}, held {held:?}, released {released:?}", (width, edge));
        assert!(moved, "held at inset {inset}: original {:?}, held {held:?}", (width, edge));
    }
}

fn touch(headless: &HeadlessApp, slot: i32, phase: ctk_headless::InputPhase, position_logical: [f32; 2]) {
    headless.inject(HeadlessEvent::Touch { slot, phase, position_logical });
    headless.sync_shell();
    headless.app().query_owner().expect("owner query");
    headless.advance_frame();
}

#[test]
fn a_single_finger_on_the_canvas_draws_moves_or_rests_as_the_finger_setting_says() {
    use ctk_headless::InputPhase;
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900])).unwrap();
    let timeout = Duration::from_secs(10);
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let area = headless.wait_idle(timeout).unwrap().work_area_logical;
    let from = [(area[0] + area[2] * 0.35) as f32, (area[1] + area[3] * 0.5) as f32];
    for (mode, draws, moves) in [(layer_ui::FingerDrawing::Off, false, false), (layer_ui::FingerDrawing::On, true, false),
        (layer_ui::FingerDrawing::MoveCanvas, false, true)] {
        let settings = layer_ui::Settings { finger_drawing: mode, ..Default::default() };
        app.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
        let before = headless.wait_idle(timeout).unwrap();
        touch(&headless, 0, InputPhase::Down, from);
        for step in 1..=8 { touch(&headless, 0, InputPhase::Move, [from[0] + step as f32 * 20., from[1] + step as f32 * 6.]); }
        touch(&headless, 0, InputPhase::Up, [from[0] + 160., from[1] + 48.]);
        let after = headless.wait_idle(timeout).unwrap();
        assert_eq!(after.document_revision != before.document_revision, draws, "{mode:?} draws");
        assert_eq!(after.camera_revision != before.camera_revision, moves, "{mode:?} moves the canvas");
    }
    headless.close();
}

#[test]
fn a_finger_stroke_waiting_for_its_frame_is_a_pending_edit() {
    use ctk_headless::InputPhase;
    let headless = HeadlessApp::launch(HeadlessAppConfig::default()
        .with_initial_size([1200, 900])
        .with_presentation_mode(PresentationMode::Manual)).unwrap();
    let timeout = Duration::from_secs(10);
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let settings = layer_ui::Settings { finger_drawing: layer_ui::FingerDrawing::On, ..Default::default() };
    app.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
    let before = headless.wait_ready(timeout).unwrap();
    let area = before.work_area_logical;
    let at = |step: f32| [(area[0] + area[2] * 0.35) as f32 + step * 20., (area[1] + area[3] * 0.5) as f32];
    let touch = |phase, step| headless.inject(HeadlessEvent::Touch { slot: 0, phase, position_logical: at(step) });
    touch(InputPhase::Down, 0.);
    for step in 1..=8 { touch(InputPhase::Move, step as f32); }
    touch(InputPhase::Up, 8.);
    headless.sync_shell();
    let queued = app.query_owner().unwrap();
    assert!(!queued.frames_idle || queued.pending_document_edits || queued.document_revision != before.document_revision,
        "the owner reads idle while the stroke waits for its frame");
    assert!(headless.wait_until(timeout, || {
        headless.tick_vblank();
        app.query_owner().is_ok_and(|q| q.frames_idle && !q.pending_document_edits && q.document_revision != before.document_revision)
    }), "the stroke paints");
    headless.close();
}

#[test]
fn holding_a_finger_on_the_canvas_picks_its_color_and_a_moving_finger_does_not() {
    use ctk_headless::InputPhase;
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900])).unwrap();
    let timeout = Duration::from_secs(10);
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    app.dispatch(UiAction::SetColor { rgba: [0.1, 0.2, 0.7, 1.] }).unwrap();
    let area = headless.wait_idle(timeout).unwrap().work_area_logical;
    let spot = [(area[0] + area[2] * 0.5) as f32, (area[1] + area[3] * 0.5) as f32];
    let color = || app.query_owner().unwrap().color_linear_srgb;
    let start = color();
    let hold = || headless.advance_ms(1000);
    touch(&headless, 0, InputPhase::Down, spot);
    touch(&headless, 0, InputPhase::Move, [spot[0] + 60., spot[1]]);
    hold();
    touch(&headless, 0, InputPhase::Up, [spot[0] + 60., spot[1]]);
    headless.wait_idle(timeout).unwrap();
    assert_eq!(color(), start, "a finger that moves before the hold picks nothing");
    touch(&headless, 0, InputPhase::Down, spot);
    hold();
    touch(&headless, 0, InputPhase::Up, spot);
    assert!(headless.wait_until(timeout, || { headless.advance_frame(); color()[..3].iter().all(|c| *c > 0.7) }),
        "holding a finger on the paper picks it: {:?} -> {:?}", start, color());
    headless.close();
}

#[test]
fn bubbles_answer_a_held_finger_with_their_menu_and_follow_two_fingers() {
    use ctk_headless::InputPhase;
    use layer_ui::{BubbleAction, BubbleGrab, ToolVariant};
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900])).unwrap();
    let timeout = Duration::from_secs(10);
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let area = headless.wait_idle(timeout).unwrap().work_area_logical;
    let spot = [(area[0] + area[2] * 0.5) as f32, (area[1] + area[3] * 0.5) as f32];
    let grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 } };
    for phase in [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up] {
        app.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab, phase, position: spot, viewport: [1200., 900.], velocity: None, drop_under: layer_ui::DropSurface::Canvas } }).unwrap();
    }
    let id = {
        let mut found = None;
        assert!(headless.wait_until(timeout, || {
            headless.advance_frame();
            found = headless.accessibility().latest_tree().and_then(|tree| tree.nodes.iter()
                .find_map(|(_, node)| node.author_id()?.strip_prefix("bubble-")?.parse::<u32>().ok()));
            found.is_some()
        }), "the bubble reaches the canvas");
        found.unwrap()
    };
    let center = |app: &layer_ui_owner::GpuApp| rect_center(app.target_rect(TargetQuery::Bubble(id)).unwrap());
    let c = center(app);
    touch(&headless, 0, InputPhase::Down, c);
    assert!(headless.wait_until(timeout, || { headless.advance_ms(16); app.menu_popup_mapped() }), "holding a bubble opens its menu");
    let to = [c[0] + 80., c[1] + 50.];
    touch(&headless, 0, InputPhase::Move, [c[0] + 30., c[1] + 20.]);
    touch(&headless, 0, InputPhase::Move, to);
    assert!(headless.wait_until(timeout, || { headless.advance_frame(); !app.menu_popup_mapped() }), "dragging after the hold closes the menu");
    touch(&headless, 0, InputPhase::Up, to);
    let mut landed = c;
    assert!(headless.wait_until(timeout, || { headless.advance_frame(); landed = center(app); (landed[0] - c[0]).hypot(landed[1] - c[1]) > 40. }),
        "and moves the bubble: {c:?} -> {landed:?}");
    headless.wait_idle(timeout).unwrap();
    let c = center(app);
    let fingers = [[-14., 0.], [14., 0.]];
    for (slot, offset) in fingers.iter().enumerate() { touch(&headless, slot as i32, InputPhase::Down, [c[0] + offset[0], c[1] + offset[1]]); }
    for step in 1..=8 {
        for (slot, offset) in fingers.iter().enumerate() {
            touch(&headless, slot as i32, InputPhase::Move, [c[0] + offset[0] - step as f32 * 8., c[1] + offset[1] + step as f32 * 5.]);
        }
    }
    for (slot, offset) in fingers.iter().enumerate() { touch(&headless, slot as i32, InputPhase::Up, [c[0] + offset[0] - 64., c[1] + offset[1] + 40.]); }
    let mut moved = c;
    assert!(headless.wait_until(timeout, || { headless.advance_frame(); moved = center(app); c[0] - moved[0] > 40. }),
        "two fingers on a face move the bubble: {c:?} -> {moved:?}");
    assert!(!app.menu_popup_mapped());
    headless.close();
}

fn recorded_strokes(tag: &str, draw: impl FnOnce(&HeadlessApp, &dyn Fn(f64, f64) -> [f32; 2])) -> Vec<layer_engine::recording::Record> {
    let file = unique_workspaces_dir(tag).join("strokes.capystrokes");
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900])).unwrap();
    headless.services().answer(ctk_runtime::services::FileChoice::Selected(vec![layer_ui_owner::FileHandle::local(file.clone())]));
    let timeout = Duration::from_secs(10);
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let settings = layer_ui::Settings { finger_drawing: layer_ui::FingerDrawing::On, ..Default::default() };
    headless.app().dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
    let area = headless.wait_idle(timeout).unwrap().work_area_logical;
    headless.app().owner.send(layer_ui_owner::OwnerMsg::StrokeRecording);
    headless.wait_idle(timeout).unwrap();
    draw(&headless, &|fx, fy| [(area[0] + area[2] * fx) as f32, (area[1] + area[3] * fy) as f32]);
    headless.wait_idle(timeout).unwrap();
    headless.app().owner.send(layer_ui_owner::OwnerMsg::StrokeRecording);
    assert!(headless.wait_until(timeout, || file.exists()), "the stroke recording is saved");
    let records = layer_engine::recording::read(std::fs::File::open(&file).unwrap()).unwrap();
    headless.close();
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
    assert!(matches!(records[1], layer_engine::recording::Record::Picture(_)), "the starting picture follows the metadata");
    let picture: Vec<u8> = records.iter().filter_map(|record| match record {
        layer_engine::recording::Record::Picture(chunk) => Some(chunk.as_slice()),
        _ => None,
    }).flatten().copied().collect();
    let backing = layer_core::package::ImmutableBacking::new(std::sync::Arc::new(std::sync::Arc::from(picture))).unwrap();
    let opened = layer_core::package::codec::open(backing, Default::default(), &std::sync::atomic::AtomicBool::new(false)).unwrap();
    let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } = opened else { panic!("the starting picture opens as a drawing") };
    assert!(artwork.paint.iter().all(|(_, _, paint)| paint.raster.is_empty()), "the picture is the drawing at the click, before its strokes");
    records
}

#[test]
fn coalesced_finger_samples_paint_with_their_device_times() {
    use ctk_headless::InputPhase;
    use layer_engine::recording::Record;
    let mut coalesced = [0; 3];
    let records = recorded_strokes("finger-times", |headless, at| {
        touch(headless, 0, InputPhase::Down, at(0.3, 0.5));
        for step in 1..=3 {
            touch(headless, 0, InputPhase::Move, at(0.3 + 0.03 * step as f64, 0.5));
        }
        let received = headless.clock().now_ns();
        for (index, time_ns) in coalesced.iter_mut().enumerate() {
            let by_ns = (2 - index as u64) * 4_000_000;
            *time_ns = received - by_ns;
            let position_logical = at(0.42 + 0.03 * index as f64, 0.5);
            headless.inject(HeadlessEvent::Delayed { by_ns, event: Box::new(HeadlessEvent::Touch { slot: 0, phase: InputPhase::Move, position_logical }) });
        }
        headless.sync_shell();
        touch(headless, 0, InputPhase::Up, at(0.5, 0.5));
    });
    let finger: Vec<_> = records.iter().filter_map(|record| match record {
        Record::Raw { event, .. } if event.tool == layer_engine::ToolKind::Finger && event.phase == layer_engine::PenPhase::Move => Some(event.timestamp_ns),
        _ => None,
    }).collect();
    assert!(finger.windows(3).any(|window| window == coalesced), "touches delivered together keep their device times: {finger:?}");
}

#[test]
fn pencil_estimate_updates_reach_only_the_stroke_still_being_drawn() {
    use content_input::{Axes, BatchKind, BatchMeta, ContactNormalizer, DeviceClass, DeviceFeatures, Estimate, InputDevice, PenPhase, Sample, SampleFlags, ToolKind};
    use layer_engine::recording::{Event, Record};
    use std::sync::Arc;
    let device = Arc::new(InputDevice { id: 9, class: DeviceClass::Pen, identity: Default::default(), axes: Axes::PRESSURE,
        features: DeviceFeatures::ESTIMATES, buttons: 0, tilt_frame: InputDevice::UPRIGHT_TILT });
    let estimate = |more_expected| Some(Estimate { token: std::num::NonZeroU64::MIN, more_expected });
    let mut normalizer = ContactNormalizer::new();
    let mut pencil = |kind, phase, position, pressure, time_ns, estimate| {
        let sample = Sample { position, pressure, tilt: [0.; 2], twist: 0., distance: 0., time_ns, phase, estimate };
        let meta = BatchMeta::new(Arc::clone(&device), 9, ToolKind::Pen, SampleFlags::NONE, time_ns);
        let batch = match kind {
            BatchKind::Real => normalizer.normalize_real_one(meta, sample),
            BatchKind::Predicted => normalizer.normalize_predicted(meta, &[sample]).pop(),
            BatchKind::Correction => normalizer.normalize_correction_one(meta, sample),
        }
        .expect("normalized pencil batch");
        HeadlessEvent::Contact(Box::new(batch))
    };
    let records = recorded_strokes("pencil-estimates", |headless, at| {
        let timeout = Duration::from_secs(10);
        let start = headless.clock().now_ns();
        let before = headless.app().query_owner().unwrap().document_revision;
        headless.inject(pencil(BatchKind::Real, PenPhase::Down, at(0.3, 0.4), 0.15, start, estimate(true)));
        headless.inject(pencil(BatchKind::Correction, PenPhase::Down, at(0.3, 0.4), 0.85, start, estimate(false)));
        for step in 1..=4u64 {
            let time_ns = headless.advance_ms(4);
            let phase = if step == 4 { PenPhase::Up } else { PenPhase::Move };
            headless.inject(pencil(BatchKind::Real, phase, at(0.3 + 0.05 * step as f64, 0.4), 0.85, time_ns, None));
        }
        headless.sync_shell();
        assert!(headless.wait_until(timeout, || headless.app().query_owner().is_ok_and(|q| q.document_revision > before && q.frames_idle)));
        let painted = headless.wait_idle(timeout).unwrap().document_revision;
        headless.inject(pencil(BatchKind::Correction, PenPhase::Down, at(0.3, 0.4), 0.05, start, estimate(false)));
        headless.sync_shell();
        assert_eq!(headless.wait_idle(timeout).unwrap().document_revision, painted, "an update after the stroke commits changes nothing");
    });
    let corrections = records.iter().filter(|record| matches!(record, Record::Raw { event, .. } if event.flags.contains(SampleFlags::CORRECTION))).count();
    assert_eq!(corrections, 2, "both updates reach the engine");
    let samples: Vec<_> = records.iter().filter_map(|record| match record { Record::Predictor(Event::Sample(point)) => Some(point.3), _ => None }).collect();
    let replaced: Vec<_> = records.iter().filter_map(|record| match record { Record::Predictor(Event::Replace(index, point)) => Some((*index, point.3)), _ => None }).collect();
    assert_eq!(replaced.iter().map(|(index, _)| *index).collect::<Vec<_>>(), [0], "only the timely update replaces the estimated sample");
    assert!(replaced[0].1 > samples[0] && (replaced[0].1 - samples[1]).abs() < 1e-6,
        "the update gives the first sample the pressure direct input would: {replaced:?} {samples:?}");
}

fn quiesce(headless: &HeadlessApp) -> layer_ui_owner::owner_state::OwnerQuery {
    let app = headless.app();
    let mut previous = None;
    loop {
        headless.sync_shell();
        app.query_owner().expect("owner query");
        app.sync_ui();
        let mut drawn = None;
        assert!(headless.wait_until(Duration::from_secs(30), || {
            let query = app.query_owner().expect("owner query");
            let finished = query.frames_drawn;
            drawn = Some(query);
            finished
        }), "the canvas or the window never finished its frame");
        let query = drawn.unwrap();
        let chrome_rev = app.shared.composed_chrome.latest().map_or(0, |f| f.revision);
        let state = (query.frames_rendered, query.camera_revision, chrome_rev,
            headless.canvas().presents(), headless.presentation().main_presents(), app.ui_presents());
        if previous == Some(state) {
            return query;
        }
        previous = Some(state);
    }
}

fn refresh(headless: &HeadlessApp, vblank: u64) -> (u64, layer_ui_owner::owner_state::OwnerQuery) {
    let period = headless.clock().period_ns();
    quiesce(headless);
    while headless.clock().now_ns() + 550_000 < vblank + period {
        headless.advance_ns(500_000);
        quiesce(headless);
    }
    headless.advance_ns(vblank + period - 50_000 - headless.clock().now_ns());
    quiesce(headless);
    let next = headless.tick_vblank_at(vblank + period);
    (next, quiesce(headless))
}

#[test]
fn quick_pinch_presents_the_turn_to_fit_and_back_after_both_fingers_lift() {
    use ctk_headless::InputPhase;
    let config = HeadlessAppConfig::default().with_initial_size([1600, 1000]).with_refresh_hz(60.)
        .with_presentation_mode(PresentationMode::Manual).with_stepped_loops();
    let headless = HeadlessApp::launch(config).unwrap();
    let ready = headless.wait_ready(Duration::from_secs(30)).unwrap();
    let [x, y] = rect_center(ready.work_area_logical.map(|v| v as f32));
    let app = headless.app();
    let mut vblank = headless.tick_vblank();
    for theme in [Theme::Light, Theme::Dark] {
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        app.dispatch(UiAction::SetRotation { rotation: std::f32::consts::FRAC_PI_2 }).unwrap();
        app.dispatch(UiAction::Invoke { command: CommandId::FitCanvas }).unwrap();
        let fit = quiesce(&headless);
        app.dispatch(UiAction::SetRotation { rotation: 1.1 }).unwrap();
        app.dispatch(UiAction::SetZoom { zoom: fit.camera_zoom * 6. }).unwrap();
        let prior = quiesce(&headless);
        for (from, to, target) in [(100., 50., &fit), (50., 100., &prior)] {
            for (phase, spread) in [(InputPhase::Down, from), (InputPhase::Move, to), (InputPhase::Up, to)] {
                for (slot, side) in [(0, -1.), (1, 1.)] {
                    headless.inject(HeadlessEvent::Touch { slot, phase, position_logical: [x + side * spread, y] });
                }
                vblank = refresh(&headless, vblank).0;
            }
            let first = ready.stats.lock().unwrap().camera_views.len();
            let mut readouts = Vec::new();
            for _ in 0..28 {
                vblank = refresh(&headless, vblank).0;
                let tree = headless.accessibility().latest_tree().unwrap();
                let (_, camera) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("canvas-camera")).unwrap();
                readouts.push(camera.label().unwrap().to_owned());
            }
            readouts.dedup();
            let settled = quiesce(&headless);
            assert!(!settled.ui_snapshot_deferred);
            let mut angles: Vec<_> = ready.stats.lock().unwrap().camera_views[first..].iter()
                .map(|(_, [a, b, ..], _)| b.atan2(*a)).collect();
            angles.dedup();
            assert!(angles.len() >= 20, "{theme:?} presented turns: {angles:?}");
            assert!(angles.windows(2).all(|pair| (pair[1] - pair[0]) * (from - to) > 0.), "{angles:?}");
            let readout_changes = readouts.len() - 1;
            assert!((2..=angles.len() / 2).contains(&readout_changes),
                "{theme:?} camera readouts for {} presented turns: {readouts:?}", angles.len());
            assert_eq!(settled.camera_zoom, target.camera_zoom);
            assert_eq!(settled.camera_translation, target.camera_translation);
            assert_eq!(settled.camera_json["rotation"], target.camera_json["rotation"]);
            assert_eq!(settled.document_revision, prior.document_revision);
        }
    }
    headless.close();
}

#[test]
fn pinch_at_240_hz_with_a_changing_view_readout_draws_one_paired_canvas_frame_per_refresh() {
    use ctk_headless::InputPhase;
    let config = HeadlessAppConfig::default().with_initial_size([1600, 1000]).with_refresh_hz(120.0)
        .with_presentation_mode(PresentationMode::Manual).with_stepped_loops();
    let headless = HeadlessApp::launch(config).expect("launch");
    let ready = headless.wait_ready(Duration::from_secs(30)).expect("ready");
    let area = ready.work_area_logical;
    let center = [(area[0] + area[2] * 0.5) as f32, (area[1] + area[3] * 0.5) as f32];
    let fingers = |phase, spread: f32| {
        for (slot, side) in [(0, -1.0), (1, 1.0)] {
            headless.inject(HeadlessEvent::Touch { slot, phase, position_logical: [center[0] + side * spread, center[1]] });
        }
    };
    let mut spread = 60.0_f32;
    let mut vblank = headless.tick_vblank();
    let stats = quiesce(&headless).stats;
    fingers(InputPhase::Down, spread);
    quiesce(&headless);
    let mut rendered = Vec::new();
    let mut poses = Vec::new();
    for _ in 0..40 {
        for _ in 0..2 {
            spread *= 1.03;
            fingers(InputPhase::Move, spread);
        }
        let posed = quiesce(&headless);
        poses.push(posed.camera_zoom);
        let (next, after) = refresh(&headless, vblank);
        vblank = next;
        rendered.push(after.frames_rendered - posed.frames_rendered);
    }
    fingers(InputPhase::Up, spread);
    for _ in 0..3 {
        vblank = refresh(&headless, vblank).0;
    }
    assert!(headless.wait_until(Duration::from_secs(30), || {
        headless.controller().advance_to_next_deadline();
        if headless.presentation().main_frame_callback_pending() {
            vblank = headless.tick_vblank_at(vblank + headless.clock().period_ns());
        }
        headless.app().ui_settled() && headless.app().shared.composed_chrome.latest().is_some_and(|frame| {
            frame.feedback != 0 && headless.presentation().committed_main_feedback() >= frame.feedback
                && stats.lock().unwrap().camera_publications.last().is_some_and(|publication| publication.1 == frame.revision)
        })
    }), "the canvas rests unpaired with the window chrome");
    let (views, chromes): (Vec<[f32; 6]>, Vec<u64>) = {
        let stats = stats.lock().unwrap();
        (stats.camera_views.iter().map(|view| view.1).collect(), stats.camera_publications.iter().map(|publication| publication.1).collect())
    };
    headless.close();
    assert!(rendered[2..].iter().all(|&frames| frames == 1), "owner frames per refresh: {rendered:?}");
    assert!(chromes.windows(2).all(|pair| pair[0] <= pair[1]), "canvas chrome went back: {chromes:?}");
    assert!(chromes.iter().copied().collect::<std::collections::BTreeSet<_>>().len() >= 2, "the readout's new digit count did not change the chrome: {chromes:?}");
    let mut shown: Vec<f32> = views.iter().map(|[a, b, ..]| a.hypot(*b)).collect();
    shown.dedup();
    let gesture = &poses[2..];
    let first = shown.iter().position(|zoom| (zoom / gesture[0] - 1.).abs() < 1e-4).expect("the gesture pose was shown");
    let shown = &shown[first..first + gesture.len()];
    assert!(shown.iter().zip(gesture).all(|(shown, posed)| (shown / posed - 1.).abs() < 1e-4), "shown poses {shown:?} skipped or reordered {gesture:?}");
    let steps: Vec<f32> = shown.windows(2).map(|pair| pair[1] / pair[0]).collect();
    assert!(steps.iter().all(|step| (step - 1.03_f32.powi(2)).abs() < 1e-3), "zoom steps per refresh: {steps:?}");
}

fn two_finger_ui_presents(spread_step: f32, shift: f32, refreshes: usize, navigator: bool) -> u64 {
    use ctk_headless::InputPhase;
    let config = HeadlessAppConfig::default().with_initial_size([1600, 1000]).with_refresh_hz(120.0)
        .with_presentation_mode(PresentationMode::Manual).with_stepped_loops();
    let headless = HeadlessApp::launch(config).expect("launch");
    let ready = headless.wait_ready(Duration::from_secs(30)).expect("ready");
    headless.app().dispatch(UiAction::Customize {
        action: layer_ui::CustomizationAction::SetPanelVisible { panel: Panel::Navigator, visible: navigator },
    }).expect("Navigator visibility");
    let area = ready.work_area_logical;
    let mut center = [(area[0] + area[2] * 0.5) as f32, (area[1] + area[3] * 0.5) as f32];
    let fingers = |phase, center: [f32; 2], spread: f32| {
        for (slot, side) in [(0, -1.0), (1, 1.0)] {
            headless.inject(HeadlessEvent::Touch { slot, phase, position_logical: [center[0] + side * spread, center[1]] });
        }
    };
    let mut spread = 60.0_f32;
    let mut vblank = headless.tick_vblank();
    fingers(InputPhase::Down, center, spread);
    let mut presents = 0;
    let mut camera = 0;
    let mut process_fonts = [0; 2];
    for refresh_index in 0..refreshes + 12 {
        if refresh_index == 12 {
            camera = quiesce(&headless).camera_revision;
        }
        let shown = headless.app().ui_presents();
        for _ in 0..2 {
            spread *= spread_step;
            center[0] += shift;
            fingers(InputPhase::Move, center, spread);
        }
        vblank = refresh(&headless, vblank).0;
        let loaded = ctk::style::text_measure::shared_resident_fonts().epoch();
        if refresh_index >= 12 && process_fonts == [loaded; 2] { presents += headless.app().ui_presents() - shown; }
        process_fonts = [process_fonts[1], loaded];
    }
    assert!(quiesce(&headless).camera_revision > camera, "the gesture did not move the view");
    fingers(InputPhase::Up, center, spread);
    headless.close();
    presents
}

#[test]
fn two_finger_navigation_presents_the_window_only_for_view_changes_at_most_every_50_ms() {
    let refreshes = 60;
    let cadence = (refreshes as u64 * 1000).div_ceil(120 * 50) + 1;
    let still = two_finger_ui_presents(1.0, 3.0, refreshes, false);
    let boxed = two_finger_ui_presents(1.0, 3.0, refreshes, true);
    let pinch = two_finger_ui_presents(1.02, 0.0, refreshes, false);
    assert_eq!(still, 0, "a pan with an unchanged window presented the window");
    assert!((1..=cadence).contains(&boxed), "a pan presented the Navigator box {boxed} times in {refreshes} refreshes");
    assert!((1..=cadence).contains(&pinch), "a pinch presented the view readout {pinch} times in {refreshes} refreshes");
}

#[test]
fn a_dragged_panel_shows_the_panel_beneath_it_as_it_does_at_rest() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1400, 900])).unwrap();
    headless.wait_ready(Duration::from_secs(30)).expect("ready");
    let app = headless.app();
    let mut fixture = layer_ui::WorkspaceState::default();
    for (panel, x) in [(Panel::Color, 200.0), (Panel::Sizes, 760.0)] {
        fixture.layout.set_panel_visible(panel, true).unwrap();
        fixture.layout.move_panel([1400.0, 900.0], panel, layer_ui::DockTarget::Float { position: [x, 220.0] }).unwrap();
    }
    for floating in &mut fixture.layout.floating { (floating.width, floating.height) = (300.0, Some(360.0)); }
    app.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(fixture) }).unwrap();
    assert!(headless.wait_until(Duration::from_secs(10), || app.target_rect(TargetQuery::GroupGrip(Panel::Sizes)).is_some()));
    let settle = || { headless.sync_shell(); headless.wait_settled(Duration::from_secs(10)).unwrap(); };
    settle();
    let wheel = app.target_rect(TargetQuery::ColorWheel).expect("color wheel");
    let start = rect_center(app.target_rect(TargetQuery::GroupGrip(Panel::Sizes)).unwrap());
    let end = [wheel[0] + wheel[2] * 0.55 + 252.0, wheel[1] - 60.0];
    let wheel_colors = || {
        let (extent, bgra) = headless.readback_composed_bgra8().unwrap();
        let [x0, y0] = [wheel[0] + wheel[2] * 0.55, wheel[1] + wheel[3] * 0.3].map(|v| v as usize);
        (y0..y0 + (wheel[3] * 0.4) as usize).step_by(3).flat_map(|y| (x0..x0 + (wheel[2] * 0.4) as usize).step_by(3).map(move |x| (x, y)))
            .map(|(x, y)| { let px = &bgra[(y * extent[0] as usize + x) * 4..][..3]; px.iter().max().unwrap() - px.iter().min().unwrap() })
            .max().unwrap_or(0)
    };
    headless.pointer_press(ctk_headless::MouseButton::Primary, start);
    for step in 1..=24 {
        let t = step as f32 / 24.0;
        headless.advance_ms(8);
        headless.pointer_move([start[0] + (end[0] - start[0]) * t, start[1] + (end[1] - start[1]) * t]);
        settle();
    }
    let moving = wheel_colors();
    headless.pointer_release(ctk_headless::MouseButton::Primary, end);
    settle();
    let resting = wheel_colors();
    assert!(resting > 8 && moving + 3 >= resting, "the wheel beneath a dragged panel must show through its glass as at rest: moving {moving}, resting {resting}");
    headless.close();
}

#[test]
fn a_column_dragged_open_blurs_the_canvas_beneath_its_glass_while_held() {
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1400, 900])).unwrap();
    headless.wait_ready(Duration::from_secs(30)).expect("ready");
    let app = headless.app();
    let layout = app.shared.model.snapshot.load_full().as_ref().clone().unwrap().layout.workspace.layout.clone();
    let column = layout.column_for_group(layout.panel_group(Panel::Layers).unwrap()).unwrap();
    for action in [layer_ui::CustomizationAction::SetColumnDrawers { column, drawers: false },
        layer_ui::CustomizationAction::SetColumnCollapsed { group: column, collapsed: true }] {
        app.dispatch(UiAction::Customize { action }).unwrap();
    }
    let area = headless.wait_settled(Duration::from_secs(10)).expect("the Layers column settles into its rail").work_area_logical;
    let icon = app.target_rect(TargetQuery::Collapsed(Panel::Layers)).expect("Layers rail");
    let x = icon[0] + icon[2] * 0.5;
    let toward = ((area[0] + area[2] * 0.5) as f32 - x).signum();
    let from = [x, icon[1] + 300.0];
    let (base_ext, base_bgra) = headless.readback_composed_bgra8().unwrap();
    let min_glass_diff = || {
        let (extent, bgra) = headless.readback_composed_bgra8().unwrap();
        if extent != base_ext { return 0; }
        (4..18).map(|k| {
            let i = ((from[1] as usize) * extent[0] as usize + (from[0] + toward * 12.0 * k as f32) as usize) * 4;
            (0..3).map(|c| bgra[i + c].abs_diff(base_bgra[i + c])).max().unwrap()
        }).min().unwrap()
    };
    touch(&headless, 0, ctk_headless::InputPhase::Down, from);
    for step in 1..=12 {
        headless.advance_ms(16);
        touch(&headless, 0, ctk_headless::InputPhase::Move, [from[0] + toward * 12.0 * step as f32, from[1]]);
        app.sync_ui();
    }
    assert!(headless.wait_until(Duration::from_secs(5), || { headless.sync_shell(); app.sync_ui(); min_glass_diff() >= 10 }),
        "the opening column's glass must cover the canvas with its blurred backdrop while the contact is held: min_diff {}", min_glass_diff());
    touch(&headless, 0, ctk_headless::InputPhase::Up, [from[0] + toward * 144.0, from[1]]);
    headless.close();
}

fn press_shown(headless: &HeadlessApp, button: TargetQuery) {
    let app = headless.app();
    assert!(headless.wait_until(Duration::from_secs(10), || {
        headless.advance_frame();
        app.target_rect(button).is_some_and(|rect| app.shared.ui.presented_hits().regions.opaque_at(rect_center(rect)))
    }), "{button:?} is shown");
    headless.pointer_click(rect_center(app.target_rect(button).unwrap()));
    headless.sync_shell();
}

fn snapshot(headless: &HeadlessApp) -> std::sync::Arc<layer_ui::UiSnapshot> {
    headless.app().shared.model.snapshot.load_full().as_ref().clone().expect("workspace snapshot")
}

fn scroll_until_shown(headless: &HeadlessApp, step_vblank: impl Fn(), position: [f32; 2], delta: [f32; 2]) {
    let before = snapshot(headless).camera.revision;
    headless.scroll(position, delta);
    let shown = headless.wait_until(Duration::from_secs(30), || {
        step_vblank();
        let camera = &snapshot(headless).camera;
        camera.revision > before && headless.canvas().last_camera() == Some(camera.document_to_surface())
    });
    assert!(shown, "the canvas never showed the view scrolled by {delta:?}");
}

fn contact(headless: &HeadlessApp, mouse: bool, phase: ctk_headless::InputPhase, at: [f32; 2]) {
    use ctk_headless::InputPhase;
    if !mouse { return touch(headless, 0, phase, at); }
    match phase {
        InputPhase::Down => headless.pointer_press(ctk_headless::MouseButton::Primary, at),
        InputPhase::Move => headless.pointer_move(at),
        _ => {
            headless.pointer_move(at);
            headless.inject(HeadlessEvent::PointerButton { button: ctk_headless::MouseButton::Primary, pressed: false });
        }
    }
    headless.sync_shell();
    headless.advance_frame();
}

#[test]
fn a_bubble_pulled_out_past_a_window_edge_leaves_before_release_and_workspace_undo_returns_it() {
    use ctk_headless::InputPhase;
    use layer_ui::{BubbleAction, BubbleGrab, ToolVariant};
    let size = [1200., 900.];
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900])).unwrap();
    let timeout = Duration::from_secs(10);
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let area = headless.wait_idle(timeout).unwrap().work_area_logical;
    let spot = [(area[0] + area[2] * 0.5) as f32, (area[1] + area[3] * 0.5) as f32];
    let grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: layer_core::DefaultBrushPreset::Charcoal as u32 } };
    for phase in [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up] {
        app.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab, phase, position: spot, viewport: size, velocity: None, drop_under: layer_ui::DropSurface::Canvas } }).unwrap();
    }
    let bubble = |headless: &HeadlessApp| snapshot(headless).layout.workspace.layout.bubbles.bubbles.first().map(|b| b.id);
    assert!(headless.wait_until(timeout, || { headless.advance_frame(); bubble(&headless).is_some() }), "the bubble reaches the canvas");
    let id = bubble(&headless).unwrap();
    let presented = |headless: &HeadlessApp| { headless.advance_frame(); app.target_rect(TargetQuery::Bubble(id)) };
    for mouse in [false, true] {
        for edge in 0..4 {
            let case = format!("{} toward edge {edge}", if mouse { "mouse" } else { "finger" });
            let mut face = None;
            assert!(headless.wait_until(timeout, || { face = presented(&headless); face.is_some() }), "{case}: the bubble is presented");
            let from = rect_center(face.unwrap());
            let at = |distance: f32| match edge {
                0 => [distance, from[1]], 1 => [size[0] - distance, from[1]],
                2 => [from[0], distance], _ => [from[0], size[1] - distance],
            };
            contact(&headless, mouse, InputPhase::Down, from);
            contact(&headless, mouse, InputPhase::Move, [(from[0] + at(30.)[0]) * 0.5, (from[1] + at(30.)[1]) * 0.5]);
            contact(&headless, mouse, InputPhase::Move, at(30.));
            contact(&headless, mouse, InputPhase::Move, at(12.));
            headless.wait_idle(timeout).unwrap();
            assert_eq!(bubble(&headless), Some(id), "{case}: outside the edge tolerance keeps the bubble");
            contact(&headless, mouse, InputPhase::Move, at(4.));
            assert!(headless.wait_until(timeout, || { headless.advance_frame(); bubble(&headless).is_none() && presented(&headless).is_none() }),
                "{case}: the outward move puts the bubble back before release");
            contact(&headless, mouse, InputPhase::Move, spot);
            contact(&headless, mouse, InputPhase::Up, spot);
            headless.wait_idle(timeout).unwrap();
            assert!(bubble(&headless).is_none() && presented(&headless).is_none(), "{case}: a late release cannot bring it back");
            app.dispatch(UiAction::Invoke { command: CommandId::UndoWorkspace }).unwrap();
            assert!(headless.wait_until(timeout, || { headless.advance_frame(); bubble(&headless) == Some(id) }), "{case}: one workspace undo returns it");
        }
    }
    headless.close();
}

#[test]
fn phone_shell_presents_the_phone_bars_and_a_finger_paints_the_canvas() {
    use ctk_headless::InputPhase;
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([390, 844]).with_scale(2.0)
        .with_form_factor(ctk_runtime::platform::FormFactor::Phone)).expect("launch headless phone");
    headless.wait_ready(Duration::from_secs(30)).expect("ready");
    let before = headless.wait_idle(Duration::from_secs(10)).expect("idle");
    let points: Vec<[f32; 2]> = (0..844 / 8).flat_map(|row| (0..390 / 8).map(move |col| [col as f32 * 8. + 4., row as f32 * 8. + 4.])).collect();
    let hits = headless.app().query_hits(points.clone());
    let part = |hit: &str| hit.split(' ').nth(1).map(str::to_owned);
    let find = |name: &str| points.iter().zip(&hits).find_map(|(point, hit)| (hit.as_deref().and_then(part).as_deref() == Some(name)).then_some(*point));
    let tile = points.iter().zip(&hits).find_map(|(point, hit)| hit.as_deref().and_then(part).is_some_and(|p| p.starts_with("PhoneTile(")).then_some(*point))
        .expect("the phone grid shows tiles");
    assert!(find("PhoneSlider(0)").is_some() || find("PhoneSliderTrack(0)").is_some(), "the phone edge holds the brush sliders");
    assert!(hits.iter().flatten().all(|hit| !hit.starts_with("Header ")), "no title bar on a phone");
    assert!(hits.iter().flatten().filter_map(|hit| part(hit)).filter(|part| part.starts_with("PhoneTile(")).count() >= 6, "the phone grid shows its tiles");
    assert!(headless.app().blocks_canvas(tile));

    let area = before.work_area_logical;
    let start = [(area[0] + area[2] * 0.5) as f32, (area[1] + area[3] * 0.5) as f32];
    headless.advance_ms(16);
    headless.inject(HeadlessEvent::Touch { slot: 1, phase: InputPhase::Down, position_logical: start });
    for step in 1..=12 {
        headless.advance_ms(8);
        headless.inject(HeadlessEvent::Touch { slot: 1, phase: InputPhase::Move, position_logical: [start[0] + step as f32 * 6., start[1] + step as f32 * 4.] });
    }
    headless.advance_ms(400);
    headless.inject(HeadlessEvent::Touch { slot: 1, phase: InputPhase::Up, position_logical: [start[0] + 72., start[1] + 48.] });
    headless.sync_shell();
    assert!(headless.wait_until(Duration::from_secs(15), || headless.app().query_owner()
        .is_ok_and(|q| q.document_revision > before.document_revision && q.frames_idle)),
        "a finger paints on a phone, whose shell declares the phone form factor");
    headless.close();
}

#[test]
fn header_drawers_follow_the_shared_outside_contact_rule_and_a_pulled_bubble_closes_its_drawer() {
    use ctk_headless::InputPhase;
    use layer_ui::{CommandId as C, ToolbarControl as T};
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900])).unwrap();
    let timeout = Duration::from_secs(10);
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let area = headless.wait_settled(timeout).unwrap().work_area_logical;
    let spot = [(area[0] + area[2] * 0.25) as f32, (area[1] + area[3] * 0.85) as f32];
    let layout = layer_ui::WorkspacePreset::Painter.layout(snapshot(&headless).settings.platform);
    app.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(layer_ui::WorkspaceState { layout, ..Default::default() }) }).unwrap();
    headless.wait_settled(timeout).unwrap();
    let tool = |control| rect_center(app.target_rect(TargetQuery::HeaderTool(control)).unwrap_or_else(|| panic!("{control:?} in the Painter header")));
    let (brush, sculpt) = (tool(T::Command { command: C::DrawingBrush }), tool(T::Command { command: C::Sculpt }));
    let drawer = |headless: &HeadlessApp| snapshot(headless).customization.drawer.as_ref().map(|drawer| drawer.anchor);
    let tap = |mouse, at| {
        contact(&headless, mouse, InputPhase::Down, at);
        contact(&headless, mouse, InputPhase::Up, at);
        headless.wait_settled(timeout).unwrap()
    };
    for mouse in [false, true] {
        let case = if mouse { "mouse" } else { "finger" };
        for open in [true, false, true] {
            tap(mouse, brush);
            assert_eq!(drawer(&headless).is_some(), open, "{case}: a tap on the brush tool toggles its drawer");
        }
        let opened = drawer(&headless);
        let before = tap(mouse, sculpt).document_revision;
        assert!(drawer(&headless).is_some_and(|anchor| Some(anchor) != opened), "{case}: another drawer tool switches the drawer instead of closing it");
        let covered = app.target_rect(TargetQuery::Drawer).is_some_and(|r| (r[0]..r[0] + r[2]).contains(&spot[0]) && (r[1]..r[1] + r[3]).contains(&spot[1]));
        assert!(!covered, "{case}: the canvas spot lies outside the switched drawer");
        let after = tap(mouse, spot).document_revision;
        assert!(drawer(&headless).is_none(), "{case}: a canvas contact closes the drawer");
        assert_eq!(after, before, "{case}: the closing contact does not paint");
        tap(mouse, brush);
        if drawer(&headless).is_none() { tap(mouse, brush); }
        assert!(drawer(&headless).is_some(), "{case}: the brush tool, selected again, opens its drawer");
        assert!(headless.wait_until(timeout, || { headless.advance_frame(); app.target_rect(TargetQuery::Drawer).is_some() }), "{case}: the drawer is presented");
        let bubbles = snapshot(&headless).layout.workspace.layout.bubbles.bubbles.len();
        contact(&headless, mouse, InputPhase::Down, brush);
        for point in [[brush[0], brush[1] + 8.], [brush[0], brush[1] + 80.], spot] { contact(&headless, mouse, InputPhase::Move, point); }
        headless.wait_settled(timeout).unwrap();
        assert!(drawer(&headless).is_none() && snapshot(&headless).bubble_placements.iter().any(|p| p.lifted),
            "{case}: pickup closes the drawer and lifts the bubble before release");
        let end = [spot[0] + 60., spot[1] + 40.];
        contact(&headless, mouse, InputPhase::Move, end);
        contact(&headless, mouse, InputPhase::Up, end);
        headless.wait_settled(timeout).unwrap();
        assert_eq!(snapshot(&headless).layout.workspace.layout.bubbles.bubbles.len(), bubbles + 1, "{case}: the drag survives its drawer closing");
        app.dispatch(UiAction::Invoke { command: C::UndoWorkspace }).unwrap();
        headless.wait_settled(timeout).unwrap();
    }
    headless.close();
}

#[test]
fn a_pen_stroke_on_the_canvas_closes_the_open_drawer_and_paints_while_a_finger_only_closes() {
    use layer_engine::{PenPhase, ToolKind, recording::Record};
    let records = recorded_strokes("drawer-strokes", |headless, _| {
        let timeout = Duration::from_secs(10);
        let app = headless.app();
        let layout = layer_ui::WorkspacePreset::Painter.layout(snapshot(headless).settings.platform);
        app.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(layer_ui::WorkspaceState { layout, ..Default::default() }) }).unwrap();
        let area = headless.wait_settled(timeout).unwrap().work_area_logical;
        let color = rect_center(app.target_rect(TargetQuery::HeaderTool(layer_ui::ToolbarControl::Color)).expect("Color in the Painter header"));
        let at = |t: f64| [(area[0] + area[2] * (0.3 + 0.4 * t)) as f32, (area[1] + area[3] * 0.8) as f32];
        for theme in [Theme::Light, Theme::Dark] {
            app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
            for pen in [true, false] {
                let case = format!("{theme:?} {}", if pen { "pen" } else { "finger" });
                headless.pointer_click(color);
                let before = headless.wait_settled(timeout).unwrap().document_revision;
                assert!(snapshot(headless).customization.drawer.is_some(), "{case}: Color opens its drawer");
                let start = at(0.);
                assert!(app.target_rect(TargetQuery::Drawer).is_some_and(|r| !((r[0]..r[0] + r[2]).contains(&start[0]) && (r[1]..r[1] + r[3]).contains(&start[1]))),
                    "{case}: the stroke starts outside the presented drawer");
                if pen {
                    headless.pen_stroke(&(0..=10).map(|step| (at(f64::from(step) / 10.), 0.7)).collect::<Vec<_>>(), 8);
                } else {
                    headless.touch_drag(0, start, at(1.), 10, 8);
                }
                let settled = headless.wait_settled(timeout).unwrap();
                assert!(snapshot(headless).customization.drawer.is_none(), "{case}: the contact closes the drawer");
                if pen {
                    assert!(settled.document_revision > before, "{case}: the pen stroke paints");
                } else {
                    assert_eq!(settled.document_revision, before, "{case}: outside finger closes without painting (D1)");
                }
            }
        }
    });
    let downs = |tool| records.iter().filter(|record| matches!(record, Record::Raw { event, .. } if event.tool == tool && event.phase == PenPhase::Down)).count();
    assert_eq!((downs(ToolKind::Pen), downs(ToolKind::Finger)), (2, 0), "only pen strokes paint from the contact that closed the drawer (D1)");
}

#[test]
fn a_finger_tap_on_header_chrome_works_after_a_pen_stroke_with_or_without_the_pen_leaving_range() {
    use ctk_headless::{InputPhase, PenPhase, PenTool};
    let timeout = Duration::from_secs(10);
    for leaves_range in [false, true] {
        let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1200, 900])).unwrap();
        headless.wait_ready(Duration::from_secs(30)).unwrap();
        let app = headless.app();
        let layout = layer_ui::WorkspacePreset::Painter.layout(snapshot(&headless).settings.platform);
        app.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(layer_ui::WorkspaceState { layout, ..Default::default() }) }).unwrap();
        let ready = headless.wait_settled(timeout).unwrap();
        let (area, revision) = (ready.work_area_logical, ready.document_revision);
        let brush = rect_center(app.target_rect(TargetQuery::HeaderTool(layer_ui::ToolbarControl::Command { command: CommandId::DrawingBrush }))
            .expect("the brush tool in the Painter header"));
        let pen = |phase, position_logical| headless.inject(HeadlessEvent::Pen { phase, position_logical,
            pressure: if phase == PenPhase::Hover { 0. } else { 0.7 }, tilt_radians: [0.; 2], twist_radians: 0., distance: 0., tool: PenTool::Pen });
        let at = |t: f64| [(area[0] + area[2] * (0.3 + 0.4 * t)) as f32, (area[1] + area[3] * (0.3 + 0.4 * t)) as f32];
        pen(PenPhase::Down, at(0.));
        for step in 1..=10 { headless.advance_ms(8); pen(PenPhase::Move, at(f64::from(step) / 10.)); }
        pen(PenPhase::Up, at(1.));
        assert!(headless.wait_until(timeout, || app.query_owner().is_ok_and(|q| q.document_revision != revision && !q.pending_document_edits)),
            "leaves_range={leaves_range}: the pen stroke paints");
        headless.wait_settled(timeout).unwrap();
        if leaves_range {
            pen(PenPhase::Hover, at(1.));
            headless.inject(HeadlessEvent::PenLeave);
            headless.wait_settled(timeout).unwrap();
        }
        assert!(snapshot(&headless).customization.drawer.is_none());
        touch(&headless, 0, InputPhase::Down, brush);
        touch(&headless, 0, InputPhase::Up, brush);
        headless.wait_settled(timeout).unwrap();
        assert!(snapshot(&headless).customization.drawer.is_some(),
            "leaves_range={leaves_range}: a finger tap on the brush tool after a pen stroke opens its drawer");
        headless.close();
    }
}

#[test]
fn crashed_drawings_are_offered_after_relaunch_and_discard_or_later_them() {
    use layer_ui::{SessionDrawing, SessionManifest};
    use layer_ui_kit::components::header::ids::{SESSION_RECOVERY_DIALOG_NODE_ID, session_recovery_node};
    let directory = unique_workspaces_dir("session-recovery");
    let storage = directory.join("storage");
    let packed = layer_ui_owner::StorageRoots::within(&storage).sessions().join("packed");
    let crashed = SessionManifest::default()
        .reconcile(vec![SessionDrawing { id: 1, key: "first".into() }, SessionDrawing { id: 2, key: "second".into() }], 1, false)
        .unwrap();
    std::fs::create_dir_all(&packed).unwrap();
    std::fs::write(packed.join("crashed.json"), serde_json::to_vec(&crashed).unwrap()).unwrap();
    for key in ["first", "second"] {
        std::fs::create_dir_all(packed.join(key).join("generations")).unwrap();
        std::fs::write(packed.join(key).join("head.1"), b"not a head").unwrap();
    }
    let listed = || SessionManifest::read(&packed.join("crashed.json")).unwrap()
        .map(|manifest| manifest.drawings.into_iter().map(|drawing| drawing.key).collect::<Vec<_>>());
    let launch = || {
        let headless = HeadlessApp::launch(HeadlessAppConfig {
            storage_roots: Some(layer_ui_owner::StorageRoots::within(&storage)),
            ..Default::default()
        }).expect("launch");
        headless.wait_gallery_ready(Duration::from_secs(30)).expect("ready");
        headless
    };
    let published = |headless: &HeadlessApp, node| {
        headless.advance_frame();
        headless.accessibility().latest_tree().is_some_and(|tree| tree.nodes.iter().any(|(id, _)| *id == node))
    };
    let click = |headless: &HeadlessApp, node| headless.accessibility().send_action(ActionRequest {
        action: Action::Click, target_tree: TreeId::ROOT, target_node: node, data: None,
    });

    let headless = launch();
    assert!(headless.wait_until(Duration::from_secs(30), || published(&headless, session_recovery_node(layer_ui::RestoreChoice::Discard))), "the first crashed drawing is offered");
    assert!(click(&headless, session_recovery_node(layer_ui::RestoreChoice::Discard)));
    assert!(headless.wait_until(Duration::from_secs(30), || listed().as_deref() == Some(&["second".to_owned()][..])), "Discard drops the drawing from the saved list");
    assert!(headless.wait_until(Duration::from_secs(30), || published(&headless, session_recovery_node(layer_ui::RestoreChoice::Later))), "the second crashed drawing is offered next");
    assert!(headless.wait_until(Duration::from_secs(30), || {
        if published(&headless, session_recovery_node(layer_ui::RestoreChoice::Later)) { click(&headless, session_recovery_node(layer_ui::RestoreChoice::Later)); }
        !published(&headless, SESSION_RECOVERY_DIALOG_NODE_ID)
    }), "Later closes the prompt it was shown on");
    assert_eq!(listed().as_deref(), Some(&["second".to_owned()][..]), "Later keeps the drawing for the next start");
    headless.close();

    let headless = launch();
    assert!(headless.wait_until(Duration::from_secs(30), || published(&headless, session_recovery_node(layer_ui::RestoreChoice::Later))), "a drawing left for later is offered again");
    assert!(click(&headless, session_recovery_node(layer_ui::RestoreChoice::Later)));
    assert!(headless.wait_until(Duration::from_secs(30), || !published(&headless, SESSION_RECOVERY_DIALOG_NODE_ID)));
    headless.close();
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn watercolor_drying_time_panel_slider_scales_drying_and_persists_across_relaunch() {
    use ctk_headless::MouseButton;
    use layer_core::{DefaultBrushPreset, WatercolorDrying};

    for theme in [Theme::Dark, Theme::Light] {
        let directory = unique_workspaces_dir(&format!("watercolor-drying-{theme:?}"));
        let settings_path = directory.join("settings.json");
        let launch = || {
            let headless = HeadlessApp::launch(
                HeadlessAppConfig::default()
                    .with_initial_size([1400, 900])
                    .with_settings_path(settings_path.clone()),
            )
            .expect("launch");
            headless.wait_ready(Duration::from_secs(30)).expect("ready");
            headless
        };
        let slider_rect = |headless: &HeadlessApp| -> Option<[f32; 4]> {
            headless.advance_frame();
            let tree = headless.accessibility().latest_tree()?;
            let (_, node) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("tool-setting-drying_time-slider"))?;
            let bounds = node.bounds()?;
            Some([
                bounds.x0 as f32,
                bounds.y0 as f32,
                (bounds.x1 - bounds.x0) as f32,
                (bounds.y1 - bounds.y0) as f32,
            ])
        };
        let current_drying = |headless: &HeadlessApp| -> Option<WatercolorDrying> {
            headless
                .app()
                .shared
                .model
                .snapshot
                .load()
                .as_ref()
                .as_ref()
                .map(|snap| snap.settings.settings.watercolor_drying)
        };
        let drying_label = |headless: &HeadlessApp| -> Option<String> {
            let tree = headless.accessibility().latest_tree()?;
            let (_, node) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("tool-setting-drying_time-slider"))?;
            node.label().map(str::to_owned)
        };
        let drag_slider_to = |headless: &HeadlessApp, rect: [f32; 4], fraction: f32| {
            let mid_y = rect[1] + rect[3] * 0.5;
            let start = [rect[0] + rect[2] * 0.5, mid_y];
            let end = [rect[0] + rect[2] * fraction, mid_y];
            headless.pointer_move(start);
            headless.sync_shell();
            headless.pointer_press(MouseButton::Primary, start);
            headless.sync_shell();
            for step in 1..=6 {
                let t = step as f32 / 6.0;
                headless.pointer_move([start[0] + (end[0] - start[0]) * t, mid_y]);
                headless.advance_ms(16);
                headless.sync_shell();
            }
            headless.pointer_release(MouseButton::Primary, end);
            headless.advance_frame();
            headless.sync_shell();
        };

        let headless = launch();
        let app = headless.app();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        app.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
        assert!(
            headless.wait_until(Duration::from_secs(30), || {
                headless.advance_frame();
                app.query_owner().is_ok_and(|q| q.paint_ready) && slider_rect(&headless).is_some()
            }),
            "{theme:?}: WatercolorWash paint_ready and Drying time slider visible"
        );
        let rect = slider_rect(&headless).unwrap();
        assert_eq!(drying_label(&headless).as_deref(), Some("Drying time"));
        assert_eq!(current_drying(&headless), Some(WatercolorDrying::default()));

        let hover_point = [rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5];
        headless.pointer_move(hover_point);
        headless.advance_ms(600);
        headless.sync_shell();
        assert!(
            headless.wait_until(Duration::from_secs(5), || {
                headless.advance_ms(50);
                headless.sync_shell();
                headless.accessibility().latest_tree().is_some_and(|tree| {
                    tree.nodes.iter().any(|(_, n)| {
                        n.role() == Role::Tooltip
                            && n.label() == Some("How long a fully loaded stroke stays wet.")
                    })
                })
            }),
            "{theme:?}: Drying time slider shows tooltip on hover"
        );

        dispatch_offered(app, UiAction::SetToolSetting { id: "water_load".into(), value: 1.0 });
        headless.wait_settled(Duration::from_secs(10)).unwrap();
        drag_slider_to(&headless, rect, 0.02);
        assert!(
            headless.wait_until(Duration::from_secs(5), || {
                headless.advance_frame();
                current_drying(&headless).is_some_and(|d| d.seconds() <= 4.0)
            }),
            "{theme:?}: dragging left sets fast drying time, got {:?}",
            current_drying(&headless)
        );
        let fast_seconds = current_drying(&headless).unwrap().seconds();

        let area = headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical;
        let stroke_y_fast = (area[1] + area[3] * 0.42) as f32;
        let stroke_x0 = (area[0] + area[2] * 0.40) as f32;
        let fast_points: Vec<([f32; 2], f32)> = (0..12)
            .map(|i| ([stroke_x0 + i as f32 * 10.0, stroke_y_fast], 1.0))
            .collect();
        headless.pen_stroke(&fast_points, 12);
        let mut saw_fast_wet = false;
        assert!(
            headless.wait_until(Duration::from_secs(10), || {
                headless.advance_frame();
                let idle = app.query_owner().unwrap().frames_idle;
                saw_fast_wet |= !idle;
                saw_fast_wet && idle
            }),
            "{theme:?}: fast stroke ({fast_seconds}s) did not dry within 10 s"
        );

        let rect = slider_rect(&headless).unwrap();
        drag_slider_to(&headless, rect, 0.98);
        assert!(
            headless.wait_until(Duration::from_secs(5), || {
                headless.advance_frame();
                current_drying(&headless).is_some_and(|d| d.seconds() >= 250.0)
            }),
            "{theme:?}: dragging right sets slow drying time, got {:?}",
            current_drying(&headless)
        );
        let slow_saved = current_drying(&headless).unwrap();
        assert!(
            headless.wait_until(Duration::from_secs(5), || {
                headless.advance_frame();
                std::fs::read_to_string(&settings_path)
                    .ok()
                    .map(|text| layer_ui::Settings::restore(&text).watercolor_drying)
                    == Some(slow_saved)
            }),
            "{theme:?}: slow drying time persisted to settings.json"
        );

        let stroke_y_slow = (area[1] + area[3] * 0.62) as f32;
        let slow_points: Vec<([f32; 2], f32)> = (0..12)
            .map(|i| ([stroke_x0 + i as f32 * 10.0, stroke_y_slow], 1.0))
            .collect();
        headless.pen_stroke(&slow_points, 12);
        let mut saw_slow_wet = false;
        let slow_dried = headless.wait_until(Duration::from_secs(12), || {
            headless.advance_frame();
            let idle = app.query_owner().unwrap().frames_idle;
            saw_slow_wet |= !idle;
            saw_slow_wet && idle
        });
        assert!(
            saw_slow_wet && !slow_dried,
            "{theme:?}: slow stroke ({}s) must still be wet 12 s after it was drawn (the fast stroke dried within 10 s)",
            slow_saved.seconds()
        );
        headless.close();

        let relaunched = launch();
        relaunched
            .app()
            .dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 })
            .unwrap();
        assert!(
            relaunched.wait_until(Duration::from_secs(30), || {
                relaunched.advance_frame();
                slider_rect(&relaunched).is_some() && current_drying(&relaunched) == Some(slow_saved)
            }),
            "{theme:?}: relaunch kept saved Drying time {slow_saved:?}, got {:?}",
            current_drying(&relaunched)
        );
        let restored_value = relaunched
            .app()
            .shared
            .model
            .snapshot
            .load()
            .as_ref()
            .as_ref()
            .and_then(|snap| snap.brush.setting("drying_time"))
            .map(|s| s.value);
        assert_eq!(restored_value, Some(slow_saved.seconds()));
        relaunched.close();
        let _ = std::fs::remove_dir_all(directory);
    }
}

#[test]
fn multi_layer_liquify_push_export_matches_individual_layers() {
    use ctk_headless::{HeadlessEvent, PenPhase, PenTool, PresentationMode};
    use ctk_runtime::services::FileChoice;
    use layer_core::authored::{Artwork, Occurrence, OccurrenceContent, PaintSource, PortableId};
    use layer_core::color::DocumentColor;
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TILE_SIZE, TileBlob, TileKey};
    use layer_core::{DefaultBrushPreset, Document, LayerBlend};
    use layer_ui::LayerAction;
    use layer_ui_owner::FileHandle;
    use std::path::Path;
    use std::sync::Arc;

    const EXTENT: [u32; 2] = [640, 480];
    const LONG: Duration = Duration::from_secs(90);

    let make_raster = |n: usize| -> RasterRevision {
        let mut data = RasterData::default();
        let desc = DocumentColor::default().paint_descriptor();
        for ty in 0..EXTENT[1].div_ceil(TILE_SIZE) {
            for tx in 0..EXTENT[0].div_ceil(TILE_SIZE) {
                let mut pixels = vec![0u8; (TILE_SIZE * TILE_SIZE * 4) as usize];
                for y in 0..TILE_SIZE {
                    for x in 0..TILE_SIZE {
                        let px = tx * TILE_SIZE + x;
                        let py = ty * TILE_SIZE + y;
                        let inside = px < EXTENT[0] && py < EXTENT[1];
                        let bounds = (96..544).contains(&px) && (96..384).contains(&py);
                        let boundary = px == 96 || px == 543 || py == 96 || py == 383;
                        let pattern = (px / (25 + 5 * n as u32) + py / (33 + 7 * n as u32)).is_multiple_of(3);
                        let mut color: [u8; 4] = match n {
                            0 => [198, 64, 77, 255],
                            1 => [42, 173, 106, 255],
                            2 => [32, 117, 231, 255],
                            _ => [245, 241, 235, 255],
                        };
                        if n < 3 {
                            color[0] = color[0].saturating_sub((px % 70) as u8);
                            color[1] = color[1].saturating_sub((py % 40) as u8);
                        }
                        if inside && (n == 3 || bounds && (boundary || pattern)) {
                            let i = ((y * TILE_SIZE + x) * 4) as usize;
                            pixels[i..i + 4].copy_from_slice(&color);
                        }
                    }
                }
                if pixels.iter().any(|&v| v != 0) {
                    data.tiles.insert(
                        TileKey { plane: RasterPlane::Color, coordinate: [tx, ty] },
                        RasterTile::backed(TileBlob::encode(desc, &pixels).unwrap()),
                    );
                }
            }
        }
        RasterRevision::backed(data)
    };

    let make_project = |alpha_lock: bool| -> Document {
        let mut art = Artwork::new(EXTENT).unwrap();
        let mut rows = Vec::new();
        for n in 0..4 {
            let paint = art.paint.insert(
                PortableId::random(),
                PaintSource {
                    domain: EXTENT,
                    raster: make_raster(n),
                    base: None,
                    operations: Arc::default(),
                },
            ).unwrap();
            let mut occurrence = Occurrence::new(
                OccurrenceContent::Paint(paint),
                if n == 3 { "Background".into() } else { format!("Paint {n}") },
            );
            occurrence.offset = if n < 3 { [[-24, 5], [15, 16], [6, -22]][n] } else { [0, 0] };
            occurrence.opacity = [0.65, 0.8, 1., 1.][n];
            if n == 1 { occurrence.blend = LayerBlend::Multiply; }
            occurrence.alpha_locked = alpha_lock && n == 2;
            rows.push(art.occurrences.insert(PortableId::random(), occurrence).unwrap());
        }
        let root = art.compositions.get(art.root).unwrap().result;
        art.stacks.get_mut(root).unwrap().entries = rows;
        Document::from_artwork(art).unwrap()
    };

    let snap = |app: &HeadlessApp| -> Arc<layer_ui::UiSnapshot> {
        app.app().shared.model.snapshot.load().as_ref().as_ref().unwrap().clone()
    };
    let wait_for = |app: &HeadlessApp, done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| {
        assert!(
            app.wait_until(LONG, || {
                app.advance_frame();
                done(&snap(app))
            }),
            "wait failed; host={:?}",
            snap(app).host
        );
    };
    let invoke_cmd = |app: &HeadlessApp, command: CommandId| {
        let s = snap(app);
        let state = s.commands.iter().find(|c| c.id == command).unwrap();
        assert!(state.enabled, "{command:?}: {:?}", state.disabled_reason);
        app.app().dispatch(UiAction::Invoke { command }).unwrap();
    };
    let select = |app: &HeadlessApp, ids: &[u64]| {
        app.app().dispatch(UiAction::Layer { action: LayerAction::Select { id: ids[0], mask: false } }).unwrap();
        for &id in &ids[1..] {
            app.app().dispatch(UiAction::Layer { action: LayerAction::ToggleSelection { id } }).unwrap();
        }
        wait_for(app, &|s| ids.iter().all(|id| s.document.layers.iter().any(|r| r.id == *id && r.selected)));
        app.wait_idle(LONG).unwrap();
    };
    let push_stroke = |app: &HeadlessApp, ids: &[u64]| {
        select(app, ids);
        invoke_cmd(app, CommandId::Liquify);
        app.app().dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::LiquifyPush as u32 }).unwrap();
        app.app().dispatch(UiAction::SetBrushSize { value: 180. }).unwrap();
        app.wait_compiled(LONG).unwrap();
        let before = snap(app);
        let revisions = |s: &layer_ui::UiSnapshot| -> Vec<u64> {
            ids.iter().map(|id| s.document.layers.iter().find(|r| r.id == *id).unwrap().paint_revision).collect()
        };
        let old = revisions(&before);
        let [a, b, c, d, x, y] = before.camera.document_to_surface();
        let points: Vec<_> = (0..21).map(|i| {
            let u = 195. + i as f32 * 7.;
            let v = 185. + i as f32 * 3.;
            ([a * u + c * v + x, b * u + d * v + y], 1.)
        }).collect();
        app.presentation().set_mode(PresentationMode::Manual);
        for (index, &(position_logical, pressure)) in points.iter().enumerate() {
            if index > 0 { app.advance_ms(16); }
            let phase = if index == 0 { PenPhase::Down } else { PenPhase::Move };
            let stamp = app.inject(HeadlessEvent::Pen {
                phase, position_logical, pressure, tilt_radians: [0.; 2], twist_radians: 0., distance: 0., tool: PenTool::Pen,
            });
            app.sync_shell();
            app.app().query_owner().unwrap();
            app.tick_vblank_at(stamp);
        }
        app.advance_ms(16);
        app.inject(HeadlessEvent::Pen {
            phase: PenPhase::Up, position_logical: points.last().unwrap().0, pressure: 0.,
            tilt_radians: [0.; 2], twist_radians: 0., distance: 0., tool: PenTool::Pen,
        });
        app.inject(HeadlessEvent::PenLeave);
        app.sync_shell();
        app.presentation().set_mode(PresentationMode::Auto);
        wait_for(app, &|s| revisions(s).iter().zip(&old).all(|(l, r)| l != r));
        let after = app.wait_compiled(LONG).unwrap();
        assert_eq!(after.host_error, None);
    };
    let export_rgba = |app: &HeadlessApp, target: &Path| -> Vec<u8> {
        invoke_cmd(app, CommandId::ExportDocument);
        wait_for(app, &|s| s.export_dialog.as_ref().is_some_and(|d| d.view.preview_ready));
        let id = snap(app).export_dialog.as_ref().unwrap().id;
        app.services().answer(FileChoice::Selected(vec![FileHandle::local(target)]));
        app.app().dispatch(UiAction::RespondExportDialog { id, export: true }).unwrap();
        wait_for(app, &|s| s.export_dialog.is_none() && s.host.requests.is_empty() && s.progress.is_none() && target.exists());
        assert_eq!(snap(app).host.host_error, None);
        let file = std::fs::File::open(target).unwrap();
        let decoder = png::Decoder::new(file);
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        buf.truncate(info.buffer_size());
        buf
    };
    let opened = |app: &HeadlessApp, doc: Document| -> Vec<u64> {
        app.app().open_project(doc).unwrap();
        app.wait_compiled(LONG).unwrap();
        wait_for(app, &|s| s.document.layers.iter().filter(|r| r.label.starts_with("Paint ")).count() == 3);
        snap(app).document.layers.iter().filter(|r| r.label.starts_with("Paint ")).map(|r| r.id).collect()
    };

    let out = unique_workspaces_dir("multilayer-liquify-parity");
    let app = HeadlessApp::launch(
        HeadlessAppConfig::default().with_initial_size([1280, 900]).with_scale(1.).with_stepped_loops(),
    ).unwrap();
    app.wait_ready(LONG).unwrap();
    for alpha_lock in [false, true] {
        let tag = if alpha_lock { "locked" } else { "push" };
        let doc = make_project(alpha_lock);
        let ids = opened(&app, doc.clone());
        push_stroke(&app, &ids);
        let multi = export_rgba(&app, &out.join(format!("{tag}-multi.png")));

        let ids = opened(&app, doc);
        for id in ids {
            push_stroke(&app, &[id]);
        }
        let single = export_rgba(&app, &out.join(format!("{tag}-single.png")));

        assert_eq!(multi.len(), single.len());
        let mut diff_pixels = 0usize;
        let mut max_err = 0u8;
        for (a, b) in multi.as_chunks::<4>().0.iter().zip(single.as_chunks::<4>().0.iter()) {
            let err = (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap();
            if err > 0 {
                diff_pixels += 1;
                max_err = max_err.max(err);
            }
        }
        assert_eq!(
            (diff_pixels, max_err),
            (0, 0),
            "{tag}: multi-layer Liquify export diverged from individual strokes ({diff_pixels} pixels, max {max_err}/255)"
        );
    }
    app.close();
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn brush_library_journey_light_and_dark() {
    use ctk_headless::MouseButton;
    use layer_ui::{
        ApplicationMenu, LibraryPage, MessageId,
    };

    for theme in [Theme::Light, Theme::Dark] {
        let dir = unique_workspaces_dir(&format!("brush-library-{theme:?}"));
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_workspaces_dir(dir.clone()),
        )
        .expect("launch headless app");
        headless.wait_ready(Duration::from_secs(30)).expect("ready");
        let app = headless.app();
        assert!(headless.wait_until(Duration::from_secs(15), || {
            headless.advance_frame();
            app.query_owner().is_ok_and(|q| q.workspace_ready && !q.workspace_busy)
        }));
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();

        let snap = || app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            snap().settings.theme == theme
        }));

        let wait_rect = |tag: &str, pred: &dyn Fn(&accesskit::Node) -> bool| -> [f32; 4] {
            let mut found = None;
            assert!(
                headless.wait_until(Duration::from_secs(10), || {
                    headless.advance_frame();
                    headless.sync_shell();
                    found = headless.accessibility().latest_tree().and_then(|tree| {
                        tree.nodes.iter().find_map(|(_, n)| {
                            pred(n)
                                .then(|| n.bounds())
                                .flatten()
                                .map(|b| [b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32])
                        })
                    });
                    found.is_some()
                }),
                "{theme:?}: missing node for {tag}"
            );
            found.unwrap()
        };
        let in_panel = |n: &accesskit::Node, panel: layer_ui::Bounds| -> bool {
            n.bounds().is_some_and(|b| {
                let cx = ((b.x0 + b.x1) * 0.5) as f32;
                let cy = ((b.y0 + b.y1) * 0.5) as f32;
                cx >= panel.x && cx <= panel.x + panel.width && cy >= panel.y && cy <= panel.y + panel.height
            })
        };
        let click_point = |pt: [f32; 2]| {
            headless.pointer_click(pt);
            headless.advance_frame();
            headless.sync_shell();
        };
        let click_popup_row = |label: &'static str| {
            let mut node = None;
            assert!(
                headless.wait_until(Duration::from_secs(10), || {
                    headless.advance_frame();
                    headless.sync_shell();
                    if !app.menu_popup_mapped() || app.target_rect(TargetQuery::PopupRow(label)).is_none() {
                        return false;
                    }
                    node = headless.accessibility().latest_tree().and_then(|tree| {
                        tree.nodes.iter().find_map(|(id, n)| {
                            (n.role() == Role::MenuItem && n.label() == Some(label)).then_some(*id)
                        })
                    });
                    node.is_some()
                }),
                "{theme:?}: popup menu did not map and expose {label:?}"
            );
            assert!(headless.accessibility().send_action(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: node.unwrap(),
                data: None,
            }));
            headless.advance_frame();
            headless.sync_shell();
        };
        let wait_panel = |tag: &str, pred: &dyn Fn(Option<&layer_ui::BrushSettingsView>) -> bool| {
            assert!(
                headless.wait_until(Duration::from_secs(10), || {
                    headless.advance_frame();
                    headless.sync_shell();
                    pred(snap().brush_settings.as_deref())
                }),
                "{theme:?}: {tag}"
            );
        };

        let press_undo = || {
            headless.key_press(KeyEvent {
                keysym: 0x007a,
                utf8: String::new(),
                modifiers: KeyModifiers { ctrl: true, ..Default::default() },
            });
            headless.advance_frame();
            headless.sync_shell();
        };

        let edit_brush_label = CommandId::EditBrush.localized_label(&snap().settings.localization).to_string();
        let edit_btn = wait_rect("Edit Brush button", &|n| {
            n.role() == Role::Button && n.label() == Some(edit_brush_label.as_str())
        });
        click_point(rect_center(edit_btn));
        wait_panel("Edit Brush opens brush page", &|v| {
            v.is_some_and(|v| v.page == LibraryPage::Brush && v.can_back)
        });

        let (panel_bounds, back_tip, close_tip) = {
            let s = snap();
            let v = s.brush_settings.as_deref().unwrap();
            (v.bounds, v.back_tooltip.to_string(), v.close_tooltip.to_string())
        };
        let back_rect = wait_rect("Back to Library from Edit Brush", &|n| {
            n.role() == Role::Button && n.label() == Some(back_tip.as_str()) && in_panel(n, panel_bounds)
        });
        click_point(rect_center(back_rect));
        wait_panel("Back reaches Library page", &|v| {
            v.is_some_and(|v| v.page == LibraryPage::Library && v.library.is_some())
        });

        let panel_bounds = snap().brush_settings.as_deref().unwrap().bounds;
        let close_rect = wait_rect("Close Library after Edit Brush path", &|n| {
            n.role() == Role::Button && n.label() == Some(close_tip.as_str()) && in_panel(n, panel_bounds)
        });
        click_point(rect_center(close_rect));
        wait_panel("Library closes before Window menu reopen", &|v| v.is_none());

        let window_menu = app.target_rect(TargetQuery::Menu(ApplicationMenu::Window)).expect("Window menu");
        click_point(rect_center(window_menu));
        click_popup_row("Brushes…");
        wait_panel("Window menu opens Library page", &|v| {
            v.is_some_and(|v| v.page == LibraryPage::Library && v.library.as_ref().is_some_and(|l| !l.brushes.is_empty()))
        });

        let (panel_bounds, first_brush) = {
            let s = snap();
            let v = s.brush_settings.as_deref().unwrap();
            (v.bounds, v.library.as_ref().unwrap().brushes[0].id)
        };
        let chev_rect = {
            let mut found = None;
            assert!(
                headless.wait_until(Duration::from_secs(10), || {
                    headless.advance_frame();
                    headless.sync_shell();
                    found = headless.accessibility().latest_tree().and_then(|tree| {
                        tree.nodes.iter()
                            .filter(|(_, n)| n.role() == Role::Button && n.label() == Some(edit_brush_label.as_str()) && in_panel(n, panel_bounds))
                            .filter_map(|(_, n)| n.bounds())
                            .min_by(|a, b| a.y0.total_cmp(&b.y0))
                            .map(|b| [b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32])
                    });
                    found.is_some()
                }),
                "{theme:?}: missing node for first brush chevron"
            );
            found.unwrap()
        };
        click_point(rect_center(chev_rect));
        wait_panel("chevron drills into brush page", &|v| {
            v.is_some_and(|v| v.page == LibraryPage::Brush && v.can_back && v.preset == first_brush)
        });

        let (panel_bounds, back_tip) = {
            let s = snap();
            let v = s.brush_settings.as_deref().unwrap();
            (v.bounds, v.back_tooltip.to_string())
        };
        let more_label = snap().settings.localization.text(MessageId::COMMON_MORE).to_string();
        let more_rect = wait_rect("brush menu", &|n| n.role() == Role::Button && n.label() == Some(more_label.as_str()) && in_panel(n, panel_bounds));
        click_point(rect_center(more_rect));
        click_popup_row("Duplicate");
        wait_panel("Duplicate opens the copy with its name field", &|v| v.is_some_and(|v| v.preset != first_brush) && headless.ime_state().enabled);
        let copy = snap().brush_settings.as_deref().unwrap().preset;
        let back_rect = wait_rect("Back from drilled-in brush", &|n| {
            n.role() == Role::Button && n.label() == Some(back_tip.as_str()) && in_panel(n, panel_bounds)
        });
        click_point(rect_center(back_rect));
        wait_panel("Back returns to Library page", &|v| {
            v.is_some_and(|v| v.page == LibraryPage::Library && v.library.as_ref().is_some_and(|l| l.brushes.iter().any(|row| row.id == copy)))
        });
        press_undo();
        wait_panel("Ctrl+Z after Back takes the copy back", &|v| {
            v.is_some_and(|v| v.library.as_ref().is_some_and(|l| l.brushes.iter().all(|row| row.id != copy)))
        });

        let add_label = snap().settings.localization.text(MessageId::BRUSH_LIBRARY_ADD_MENU).to_string();
        let panel_bounds = snap().brush_settings.as_deref().unwrap().bounds;
        let add_rect = wait_rect("add button", &|n| {
            n.role() == Role::Button && n.label() == Some(add_label.as_str()) && in_panel(n, panel_bounds)
        });
        click_point(rect_center(add_rect));
        click_popup_row("New Set");
        wait_panel("New Set starts inline rename", &|v| {
            v.is_some_and(|v| v.library.as_ref().is_some_and(|l| l.renaming.is_some()))
                && headless.ime_state().enabled
        });
        let new_set = snap().brush_settings.as_deref().unwrap().library.as_ref().unwrap().renaming_set().unwrap();

        headless.ime_event(ImeEvent { commit: Some("Studio Inks".into()), ..Default::default() });
        headless.press_enter();
        headless.sync_shell();
        wait_panel("in-place set rename commits", &|v| {
            v.is_some_and(|v| {
                v.library.as_ref().is_some_and(|l| {
                    l.renaming.is_none()
                        && l.active_set() == Some(new_set)
                        && l.set_title.as_ref() == "Studio Inks"
                        && l.brushes.is_empty()
                })
            })
        });

        let source_set = {
            let s = snap();
            let l = s.brush_settings.as_deref().unwrap().library.as_ref().unwrap();
            l.sets.iter().rfind(|set| !set.key.is_own() && set.count >= 2).expect("built-in set with 2 brushes").key
        };
        let source_set_author = format!("brush-library-set-{source_set}");
        let new_set_author = format!("brush-library-set-{new_set}");
        let source_set_rect = wait_rect("source set row", &|n| n.author_id() == Some(source_set_author.as_str()));
        click_point(rect_center(source_set_rect));
        wait_panel("source set becomes active", &|v| {
            v.is_some_and(|v| v.library.as_ref().is_some_and(|l| l.active_set() == Some(source_set) && l.brushes.len() >= 2))
        });

        for expected in 1..=2 {
            let brush_id = snap().brush_settings.as_deref().unwrap().library.as_ref().unwrap().brushes[0].id;
            let row_author = format!("brush-library-row-{brush_id}");
            let row_rect = wait_rect("source brush row for drag into new set", &|n| n.author_id() == Some(row_author.as_str()));
            let target_rect = wait_rect("new set row drop target", &|n| n.author_id() == Some(new_set_author.as_str()));
            let start = rect_center(row_rect);
            let end = rect_center(target_rect);
            headless.pointer_press(MouseButton::Primary, start);
            headless.sync_shell();
            for step in 1..=6 {
                let t = step as f32 / 6.0;
                headless.advance_ms(16);
                headless.pointer_move([
                    start[0] + (end[0] - start[0]) * t,
                    start[1] + (end[1] - start[1]) * t,
                ]);
                headless.sync_shell();
            }
            headless.pointer_release(MouseButton::Primary, end);
            headless.advance_frame();
            headless.sync_shell();
            wait_panel("drag moves brush into new set", &|v| {
                v.is_some_and(|v| {
                    v.library.as_ref().is_some_and(|l| {
                        l.sets.iter().any(|s| s.key == new_set && s.count == expected)
                    })
                })
            });
        }

        let new_set_rect = wait_rect("new set row after moving 2 brushes", &|n| n.author_id() == Some(new_set_author.as_str()));
        click_point(rect_center(new_set_rect));
        wait_panel("new set shows both moved brushes", &|v| {
            v.is_some_and(|v| {
                v.library.as_ref().is_some_and(|l| {
                    l.sheet.is_none() && l.active_set() == Some(new_set) && l.brushes.len() == 2 && l.set_count == 2
                })
            })
        });

        let [b0, b1] = {
            let s = snap();
            let l = s.brush_settings.as_deref().unwrap().library.as_ref().unwrap();
            [l.brushes[0].id, l.brushes[1].id]
        };
        let r0_author = format!("brush-library-row-{b0}");
        let r1_author = format!("brush-library-row-{b1}");
        let r0 = wait_rect("row 0 for drag reorder", &|n| n.author_id() == Some(r0_author.as_str()));
        let r1 = wait_rect("row 1 for drag reorder", &|n| n.author_id() == Some(r1_author.as_str()));
        let drag_start = rect_center(r0);
        let drag_end = [r1[0] + r1[2] * 0.5, r1[1] + r1[3] - 4.0];
        headless.pointer_press(MouseButton::Primary, drag_start);
        headless.sync_shell();
        for step in 1..=8 {
            let t = step as f32 / 8.0;
            headless.advance_ms(16);
            headless.pointer_move([
                drag_start[0] + (drag_end[0] - drag_start[0]) * t,
                drag_start[1] + (drag_end[1] - drag_start[1]) * t,
            ]);
            headless.sync_shell();
        }
        headless.pointer_release(MouseButton::Primary, drag_end);
        headless.advance_frame();
        headless.sync_shell();
        wait_panel("drag reorder swaps rows to [b1, b0]", &|v| {
            v.is_some_and(|v| {
                v.library.as_ref().is_some_and(|l| {
                    l.brushes.iter().map(|r| r.id).collect::<Vec<_>>() == vec![b1, b0]
                })
            })
        });

        let top_swipe_label = {
            let s = snap();
            s.brush_settings.as_deref().unwrap().library.as_ref().unwrap().brushes[0].swipe_actions[0].label.to_string()
        };
        let top_row = wait_rect("top row at row 0 after reorder", &|n| {
            n.author_id() == Some(r1_author.as_str())
                && n.bounds().is_some_and(|b| (b.y0 as f32 - r0[1]).abs() < 4.0)
        });
        let swipe_y = top_row[1] + top_row[3] * 0.5;
        let swipe_x0 = top_row[0] + top_row[2] - 24.0;
        touch(&headless, 1, ctk_headless::InputPhase::Down, [swipe_x0, swipe_y]);
        for dx in [24.0, 56.0, 96.0, 140.0] {
            touch(&headless, 1, ctk_headless::InputPhase::Move, [swipe_x0 - dx, swipe_y]);
        }
        touch(&headless, 1, ctk_headless::InputPhase::Up, [swipe_x0 - 140.0, swipe_y]);
        let _swipe_btn = wait_rect("swipe tray action button", &|n| {
            n.role() == Role::Button
                && n.label() == Some(top_swipe_label.as_str())
                && n.bounds().is_some_and(|b| {
                    let cy = ((b.y0 + b.y1) * 0.5) as f32;
                    cy >= top_row[1] && cy <= top_row[1] + top_row[3]
                })
        });

        let new_set_menu_rect = wait_rect("selected set row for menu", &|n| n.author_id() == Some(new_set_author.as_str()));
        click_point(rect_center(new_set_menu_rect));
        click_popup_row("Delete Set");
        wait_panel("Delete Set removes set immediately with Undo", &|v| {
            v.is_some_and(|v| {
                v.can_undo
                    && v.library.as_ref().is_some_and(|l| l.sheet.is_none() && !l.sets.iter().any(|s| s.key == new_set))
            })
        });

        let (panel_bounds, close_tip) = {
            let s = snap();
            let v = s.brush_settings.as_deref().unwrap();
            (v.bounds, v.close_tooltip.to_string())
        };
        press_undo();
        wait_panel("Ctrl+Z restores deleted set and both brushes", &|v| {
            v.is_some_and(|v| {
                v.library.as_ref().is_some_and(|l| {
                    l.sets.iter().any(|s| s.key == new_set && s.label.as_ref() == "Studio Inks" && s.count == 2)
                })
            })
        });

        let close_rect = wait_rect("Close Library at end", &|n| {
            n.role() == Role::Button && n.label() == Some(close_tip.as_str()) && in_panel(n, panel_bounds)
        });
        click_point(rect_center(close_rect));
        wait_panel("Library closes cleanly", &|v| v.is_none());

        headless.close();
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn write_test_capybrushes(
    path: &std::path::Path,
    manifest: &layer_ui::brush_pack::BrushArchiveManifest,
    assets: &[(&str, &[u8])],
) {
    use layer_core::package::archive::{crc32, write_archive, InputMember, BRUSHES_MIMETYPE};
    let manifest_bytes = serde_json::to_vec(manifest).unwrap();
    let mut mime = std::io::Cursor::new(BRUSHES_MIMETYPE);
    let mut mjson = std::io::Cursor::new(manifest_bytes.as_slice());
    let mut asset_cursors: Vec<(&str, std::io::Cursor<&[u8]>, u64, u32)> = assets
        .iter()
        .map(|&(p, b)| (p, std::io::Cursor::new(b), b.len() as u64, crc32(b)))
        .collect();
    let mut members: Vec<InputMember<'_>> = vec![
        InputMember { name: "mimetype", length: BRUSHES_MIMETYPE.len() as u64, crc32: crc32(BRUSHES_MIMETYPE), input: &mut mime },
        InputMember { name: "manifest.json", length: manifest_bytes.len() as u64, crc32: crc32(&manifest_bytes), input: &mut mjson },
    ];
    for (p, c, len, crc) in &mut asset_cursors {
        members.push(InputMember { name: p, length: *len, crc32: *crc, input: c });
    }
    let mut bytes = Vec::new();
    write_archive(&mut bytes, &mut members, 1 << 20).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn drop_files_on_canvas(headless: &HeadlessApp, files: Vec<std::path::PathBuf>) {
    use ctk_runtime::services::{DataKinds, DataPayload, DropFeedback, DropInput, DropPhase, FileHandle};
    let area = headless.app().query_owner().unwrap().work_area_logical;
    let pos = [(area[0] + area[2] * 0.5) as f32, (area[1] + area[3] * 0.5) as f32];
    let handles: Vec<FileHandle> = files.into_iter().map(FileHandle::local).collect();
    let t = headless.clock().now_ns();
    for (phase, payload) in [
        (DropPhase::Enter, None),
        (DropPhase::Drop, Some(DataPayload { files: handles, ..Default::default() })),
    ] {
        headless.inject(HeadlessEvent::Drop(DropInput {
            phase,
            position_logical: pos,
            kinds: DataKinds::FILES,
            payload,
            feedback: DropFeedback::default(),
            time_ns: t,
        }));
        headless.advance_frame();
        headless.sync_shell();
    }
}

fn wait_for_dropped_brush_import(
    headless: &HeadlessApp,
    timeout: Duration,
    label: &str,
    expected_sets: &[&str],
    expected_brushes: &[&str],
) -> Vec<u32> {
    let app = headless.app();
    let mut brush_ids = Vec::new();
    let mut saw_show = false;
    assert!(headless.wait_until(timeout, || {
        headless.advance_frame();
        headless.sync_shell();
        let snap = app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        if app.query_owner().is_ok_and(|q| q.workspace_busy) { return false; }
        let Some(lib) = snap.brush_settings.as_deref().and_then(|v| v.library.as_ref()) else { return false; };
        if lib.sheet.is_some() { return false; }
        let Some(notice) = snap.host.notice.as_ref() else { return false; };
        if !notice.actions.iter().any(|a| a.id == layer_ui::NoticeActionId::Undo) { return false; }
        saw_show = notice.actions.iter().any(|a| a.id == layer_ui::NoticeActionId::ShowBrushes);
        if !expected_sets.iter().all(|name| lib.sets.iter().any(|set| set.label.as_ref() == *name)) {
            return false;
        }
        let ids: Vec<u32> = expected_brushes.iter()
            .filter_map(|name| lib.brushes.iter().find(|b| b.label.as_ref() == *name).map(|b| b.id))
            .collect();
        if ids.len() != expected_brushes.len() { return false; }
        brush_ids = ids;
        true
    }), "{label}: dropped brush import did not open in Brushes with Undo notice");
    assert!(!saw_show, "{label}: import notice should not offer Show when the drawer already shows it");
    brush_ids
}

#[test]
fn brush_library_pack_backup_and_sheets_journey() {
    use layer_core::{DefaultBrushPreset, PortableId};
    use layer_ui::brush_library::{BrushLibraryAction, BrushLibrarySheetView, BrushMeta};
    use layer_ui::brush_pack::{
        BrushArchiveKind, BrushArchiveManifest, PackAsset, PackBrush, PackSet,
        PortableBrushRef, PortableSetRef, RestoreBackupMode, canonical_asset_path,
    };
    use layer_ui::paper_library::{BrushAssetKind, sha256_hex};
    use layer_ui::Tool;

    let tip_pixels = vec![180u8; 64];
    let tip_id = layer_core::tip_masks::tip_identity(8, 8, &tip_pixels);
    let tip_png = layer_core::tip_masks::encode_tip_png(8, 8, &tip_pixels).unwrap();
    let tip_path = canonical_asset_path(BrushAssetKind::Tip, &tip_id);

    for theme in [Theme::Light, Theme::Dark] {
        let dir = unique_workspaces_dir(&format!("p7c-journey-{theme:?}"));
        let roots = layer_ui_owner::StorageRoots::within(&dir);
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_workspaces_dir(roots.workspaces())
                .with_storage_roots(roots.clone()),
        )
        .expect("launch headless app");
        headless.open_new_drawing_from_gallery(Duration::from_secs(30)).expect("ready");
        let app = headless.app();
        assert!(headless.wait_until(Duration::from_secs(15), || {
            headless.advance_frame();
            app.query_owner().is_ok_and(|q| q.workspace_ready && !q.workspace_busy)
        }));
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        let snap = || app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        let sheet_of = |s: &layer_ui::UiSnapshot| s.brush_settings.as_deref().and_then(|v| v.library.as_ref()?.sheet.clone());
        assert!(headless.wait_until(Duration::from_secs(10), || { headless.advance_frame(); snap().settings.theme == theme }));

        let pack_brush_uid = PortableId::random();
        let mut pack = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
        pack.name = Some("Ink Studio".into());
        pack.brushes.push(PackBrush {
            uid: pack_brush_uid,
            base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
            name: "Sumi Wash".into(),
            set: None,
            settings: Default::default(),
            colors: Default::default(),
            curves: Default::default(),
            tip: Some(layer_ui::SavedBrushTip::image(layer_core::tip_masks::tip_asset_id(&tip_id))),
            second_tip: None,
            texture: None,
            brush_type: None,
            options: None,
            meta: Some(BrushMeta { maker: Some("Atelier Capy".into()), pack: Some("Ink Studio".into()), original_name: Some("Sumi Wash".into()), source_file: None, source_uid: None }),
        });
        pack.assets.push(PackAsset {
            kind: BrushAssetKind::Tip, id: tip_id.clone(), path: tip_path.clone(),
            sha256: sha256_hex(&tip_png), bytes: tip_png.len() as u64,
        });
        let pack_file = dir.join("ink-studio.capybrushes");
        write_test_capybrushes(&pack_file, &pack, &[(&tip_path, &tip_png)]);

        drop_files_on_canvas(&headless, vec![pack_file]);
        let imported_id = wait_for_dropped_brush_import(
            &headless,
            Duration::from_secs(10),
            &format!("{theme:?}: direct pack drop"),
            &[],
            &["Sumi Wash"],
        )[0];
        assert!(roots.papers().join("brush-assets").join(format!("src-{}.png", sha256_hex(&tip_png))).is_file());

        app.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenBrush { id: imported_id } }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            snap().brush_settings.as_deref()
                .is_some_and(|v| v.page == layer_ui::LibraryPage::Brush && v.about.iter().any(|f| f.value == "Atelier Capy"))
        }), "{theme:?}: Brush page did not show maker metadata");
        app.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::BackToLibrary }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            headless.sync_shell();
            snap().brush_settings.as_deref().is_some_and(|v| v.page == layer_ui::LibraryPage::Library)
        }), "{theme:?}: Back to Brushes did not return to Library page");

        let abr_bytes = layer_host::brush_files::export_abr(&pack.clone().into_pack().unwrap(), |kind, id| match (kind, id) {
            (BrushAssetKind::Tip, i) if i == tip_id => Ok(tip_png.clone()),
            _ => Err(layer_ui::BrushImportRefusal::MissingAsset),
        }).expect("export abr");
        let abr_file = dir.join("imported-ink.abr");
        std::fs::write(&abr_file, abr_bytes).unwrap();
        drop_files_on_canvas(&headless, vec![abr_file]);
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            headless.sync_shell();
            let s = snap();
            sheet_of(&s).is_none()
                && app.query_owner().is_ok_and(|q| !q.workspace_busy)
                && s.brush_settings.as_deref()
                    .and_then(|v| v.library.as_ref())
                    .is_some_and(|l| l.sets.iter().any(|set| set.label.as_ref() == "imported-ink"))
        }), "{theme:?}: ABR drop did not directly import into Brushes");

        app.dispatch(UiAction::BrushLibrary {
            action: BrushLibraryAction::PromptExportAbr {
                target: layer_ui::brush_pack::BrushExportTarget::Brush { id: DefaultBrushPreset::Pencil as u32 },
            },
        }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            matches!(sheet_of(&snap()), Some(BrushLibrarySheetView::ExportAbr { notes, .. }) if !notes.is_empty())
        }), "{theme:?}: ExportAbr sheet did not open with loss notes");
        let sheet_id = sheet_of(&snap()).unwrap().id();
        app.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::CloseSheet { id: sheet_id } }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            headless.sync_shell();
            sheet_of(&snap()).is_none()
        }), "{theme:?}: ExportAbr sheet did not close");

        let backup_set_uid = PortableId::random();
        let backup_brush_uid = PortableId::random();
        let mut backup = BrushArchiveManifest::empty(BrushArchiveKind::Backup);
        backup.sets.push(PackSet { uid: backup_set_uid, tool: Tool::Brush, name: "Restored Inks".into(), origin: None });
        backup.brushes.push(PackBrush {
            uid: backup_brush_uid,
            base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
            name: "Dry Reed".into(),
            set: Some(PortableSetRef::Own(backup_set_uid)),
            settings: Default::default(), colors: Default::default(), curves: Default::default(),
            tip: None, second_tip: None, texture: None, brush_type: None, options: None, meta: None,
        });
        backup.members.insert(PortableSetRef::Own(backup_set_uid), vec![PortableBrushRef::Own(backup_brush_uid)]);
        let backup_file = dir.join("studio-backup.capybrushes");
        write_test_capybrushes(&backup_file, &backup, &[]);

        drop_files_on_canvas(&headless, vec![backup_file]);
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            headless.sync_shell();
            matches!(sheet_of(&snap()), Some(BrushLibrarySheetView::RestoreBackup { can_confirm: true, .. }))
        }), "{theme:?}: RestoreBackup sheet did not open");

        let sheet_id = sheet_of(&snap()).unwrap().id();
        app.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SetRestoreBackupMode { id: sheet_id, mode: RestoreBackupMode::Merge } }).unwrap();
        app.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::ConfirmRestoreBackupSheet { id: sheet_id } }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            headless.sync_shell();
            let s = snap();
            sheet_of(&s).is_none()
                && s.brush_settings.as_deref()
                    .and_then(|v| v.library.as_ref())
                    .is_some_and(|l| l.sets.iter().any(|set| set.label.as_ref() == "Restored Inks"))
        }), "{theme:?}: backup restore did not commit Restored Inks");

        dispatch_offered(app, UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Undo });
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            headless.sync_shell();
            snap().brush_settings.as_deref()
                .is_some_and(|v| v.library.as_ref().is_some_and(|l| !l.sets.iter().any(|s| s.label.as_ref() == "Restored Inks")))
        }), "{theme:?}: Undo did not revert backup restore");

        headless.close();
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn brush_settings_curve_menu_gives_flow_its_own_pressure_curve_journey() {
    use layer_core::DefaultBrushPreset;
    use layer_ui::{BrushCurveKey, BrushSettingsAction, BrushSettingsSection, CurveEditorTarget, PenInput};

    let flow = BrushCurveKey::parse("flow@pressure").unwrap();
    for theme in [Theme::Light, Theme::Dark] {
        let dir = unique_workspaces_dir(&format!("setting-curves-{theme:?}"));
        let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1400, 900]).with_workspaces_dir(dir.clone()))
            .expect("launch headless app");
        headless.wait_ready(Duration::from_secs(30)).expect("ready");
        let app = headless.app();
        let snap = || app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        let pressure = || snap().brush_settings.as_deref().and_then(|v| v.pen.active.iter().find(|i| i.input == PenInput::Pressure).cloned());
        let wait = |what: &str, done: &dyn Fn() -> bool| assert!(headless.wait_until(Duration::from_secs(10), || { headless.advance_frame(); done() }), "{theme:?}: {what}");
        let target = |name: &str, part: &str| {
            let size = [1400u32, 900u32];
            let points: Vec<[f32; 2]> = (0..size[1] / 4).flat_map(|row| (0..size[0] / 4).map(move |col| [col as f32 * 4. + 2., row as f32 * 4. + 2.])).collect();
            let hits = app.query_hits(points.clone());
            let found: Vec<[f32; 2]> = points.iter().zip(&hits)
                .filter(|(_, hit)| hit.as_deref().is_some_and(|hit| hit.contains(&format!("({name})")) && hit.contains(part)))
                .map(|(point, _)| *point).collect();
            assert!(!found.is_empty(), "{theme:?}: no {name} {part} on screen");
            let (min, max) = found.iter().fold(([f32::MAX; 2], [f32::MIN; 2]), |(min, max), p| ([min[0].min(p[0]), min[1].min(p[1])], [max[0].max(p[0]), max[1].max(p[1])]));
            [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5]
        };
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        wait("theme", &|| snap().settings.theme == theme);

        app.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        for setting in ["size@pressure", "flow@pressure"] {
            dispatch_offered(app, UiAction::SetToolSetting { id: setting.into(), value: 0.7 });
        }
        app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Pen } }).unwrap();
        wait("the Pen page shows a Curve menu", &|| pressure().is_some_and(|p| p.curve_menu.as_ref().is_some_and(|m| m.choices.len() == 3)));
        headless.wait_settled(Duration::from_secs(10)).unwrap();

        headless.pointer_click(target("PenHeading(Pressure)", "Activate"));
        headless.sync_shell();
        wait("Pressure unfolds", &|| pressure().is_some_and(|p| p.expanded));
        headless.wait_settled(Duration::from_secs(10)).unwrap();

        headless.pointer_click(target("PenCurve(Pressure)", "Activate"));
        headless.sync_shell();
        wait("the Curve menu opens", &|| app.menu_popup_mapped());
        headless.press_escape();
        headless.sync_shell();
        wait("the Curve menu closes", &|| !app.menu_popup_mapped());

        dispatch_offered(app, UiAction::BrushSettings { action: BrushSettingsAction::ChooseCurve { input: PenInput::Pressure, key: flow } });
        wait("the graph shows Flow's curve", &|| pressure().is_some_and(|p| p.curve_target == CurveEditorTarget::BrushInput { key: flow }));
        headless.wait_settled(Duration::from_secs(10)).unwrap();

        let at = target("Curve(Pressure)", "Surface");
        headless.pointer_press(ctk_headless::MouseButton::Primary, at);
        for step in 1..=8 {
            headless.advance_ms(16);
            headless.pointer_move([at[0] + step as f32 * 2.0, at[1] + step as f32 * 5.0]);
        }
        headless.advance_ms(16);
        headless.inject(HeadlessEvent::PointerButton { button: ctk_headless::MouseButton::Primary, pressed: false });
        headless.wait_settled(Duration::from_secs(10)).unwrap();
        assert!(pressure().is_some_and(|p| p.curve_changed && p.curve_menu.as_ref().is_some_and(|m| m.use_shared.is_some())), "{theme:?}: Flow has its own curve");

        headless.pointer_click(target("PenSharedCurve(Pressure)", "Activate"));
        headless.sync_shell();
        wait("Flow follows the shared curve again", &|| pressure().is_some_and(|p| {
            p.curve_target == CurveEditorTarget::BrushInput { key: PenInput::Pressure.into() } && p.curve_menu.as_ref().is_some_and(|m| m.use_shared.is_none())
        }));

        headless.close();
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn brush_settings_stamp_mixing_section_journey() {
    use layer_core::DefaultBrushPreset;
    use layer_ui::{BrushSettingsAction, BrushSettingsSection, ToolOption};

    for theme in [Theme::Light, Theme::Dark] {
        let dir = unique_workspaces_dir(&format!("p7e-mixing-{theme:?}"));
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_workspaces_dir(dir.clone()),
        )
        .expect("launch headless app");
        headless.wait_ready(Duration::from_secs(30)).expect("ready");
        let app = headless.app();
        let snap = || app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            snap().settings.theme == theme
        }));

        app.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        app.dispatch(UiAction::SetBrushSize { value: 64.0 }).unwrap();
        for (id, value) in [("opacity", 1.0), ("hardness", 1.0), ("grain_depth", 0.0)] {
            dispatch_offered(app, UiAction::SetToolSetting { id: id.into(), value });
        }
        app.dispatch(UiAction::SetColor { rgba: [0.0, 0.0, 1.0, 1.0] }).unwrap();

        let area = headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical;
        let center = rect_center(area.map(|v| v as f32));
        let drag = |from: [f32; 2], to: [f32; 2]| {
            headless.pointer_press(ctk_headless::MouseButton::Primary, from);
            for i in 1..=12 {
                let t = i as f32 / 12.0;
                headless.advance_ms(16);
                headless.pointer_move([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t]);
            }
            headless.advance_ms(16);
            headless.inject(HeadlessEvent::PointerButton {
                button: ctk_headless::MouseButton::Primary,
                pressed: false,
            });
            headless.wait_idle(Duration::from_secs(10)).unwrap();
        };
        drag([center[0], center[1] - 60.0], [center[0], center[1] + 60.0]);

        app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        app.dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::Section { section: BrushSettingsSection::Mixing },
        })
        .unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            snap().brush_settings.as_deref().is_some_and(|v| {
                v.section == BrushSettingsSection::Mixing
                    && v.shown.iter().any(|g| {
                        g.section == BrushSettingsSection::Mixing
                            && g.rows.iter().map(|row| row.setting.id).eq(["dilution", "charge", "pull"])
                            && g.choices.is_empty()
                    })
                    && v.choice("color_mixing").is_some_and(|c| !c.enabled && matches!(&c.option, ToolOption::Choice { items, .. } if items.len() == 4))
            })
        }), "{theme:?}: Mixing section did not show its 3 basic sliders with color mixing waiting in the fold");

        dispatch_offered(app, UiAction::SetToolSetting { id: "dilution".into(), value: 0.5 });
        dispatch_offered(app, UiAction::SetToolSetting { id: "pull".into(), value: 0.7 });
        app.dispatch(UiAction::Invoke { command: CommandId::ColorMixPaint }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            snap().brush_settings.as_deref().is_some_and(|v| {
                v.shown.iter().any(|g| {
                    g.choices.iter().any(|c| {
                        matches!(&c.option, ToolOption::Choice { id: "color_mixing", items, .. }
                            if items.iter().any(|it| it.action == UiAction::Invoke { command: CommandId::ColorMixPaint } && it.selected))
                    })
                })
            })
        }), "{theme:?}: Paint color mixing did not become active in Mixing section");

        app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            snap().brush_settings.is_none()
        }));

        app.dispatch(UiAction::SetColor { rgba: [1.0, 1.0, 0.0, 1.0] }).unwrap();
        headless.wait_idle(Duration::from_secs(10)).unwrap();
        drag([center[0] - 80.0, center[1]], [center[0] + 80.0, center[1]]);

        let img = app.readback_canvas().unwrap();
        let (x, y) = (center[0] as u32, center[1] as u32);
        let i = (y * img.stride + x * 4) as usize;
        let [r, g, b, _] = [img.bytes[i], img.bytes[i + 1], img.bytes[i + 2], img.bytes[i + 3]];
        assert!(
            g > r.saturating_add(15) && g > b.saturating_add(5),
            "{theme:?}: wet Paint yellow over blue should mix green at center, got rgb=({r},{g},{b})"
        );

        headless.close();
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[derive(Debug)]
struct SecondTipBlock {
    rows: Vec<(&'static str, bool)>,
    choices: Vec<&'static str>,
    modes: Vec<(String, bool)>,
    offered: Vec<String>,
    well: Option<(bool, usize, Vec<String>)>,
}

fn second_tip_block(view: &layer_ui::BrushSettingsView) -> Option<SecondTipBlock> {
    let page = view.shown.iter().find(|group| group.section == layer_ui::BrushSettingsSection::SecondTip)?;
    let modes = page.choices.iter().find_map(|choice| match &choice.option {
        layer_ui::ToolOption::Choice { id: "second_mode", items, .. } => Some(items),
        _ => None,
    })?;
    Some(SecondTipBlock {
        rows: page.items().into_iter().filter_map(|item| match item {
            layer_ui::BrushSettingsItem::Row(row) => Some((row.setting.id, row.enabled)),
            _ => None,
        }).collect(),
        choices: page.choices.iter().filter_map(|choice| choice.id()).collect(),
        modes: modes.iter().map(|item| (item.label.to_string(), item.selected)).collect(),
        offered: modes.iter().filter(|item| item.disabled_reason.is_none()).map(|item| item.label.to_string()).collect(),
        well: view.second_tip_well.as_ref().filter(|_| page.show_well).map(|well| {
            let tiles = well.pictures.as_ref().map_or(&[][..], |pictures| &pictures.tiles);
            (well.on, tiles.len(), tiles.iter().filter(|tile| tile.selected).map(|tile| tile.label.to_string()).collect())
        }),
    })
}

#[test]
fn second_tip_block_offers_its_modes_and_paints_in_light_and_dark() {
    use layer_core::DefaultBrushPreset;
    use layer_ui::{BrushSettingsAction, BrushSettingsSection, TipTarget, ToolOption};

    const JOINS: [&str; 15] = [
        "Off", "Mask", "Wash", "Normal", "Darken", "Lighten", "Linear Burn", "Color Burn", "Color Dodge", "Overlay", "Hard Mix", "Difference", "Divide",
        "Linear Height", "Linear Light",
    ];
    let shots = std::env::var_os("LAYER_TEST_ARTIFACTS").map(|dir| std::path::PathBuf::from(dir).join("second-tip"));
    if let Some(dir) = &shots {
        std::fs::create_dir_all(dir).unwrap();
    }
    for theme in [Theme::Light, Theme::Dark] {
        let dir = unique_workspaces_dir(&format!("second-tip-{theme:?}"));
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_workspaces_dir(dir.clone()),
        )
        .expect("launch headless app");
        headless.wait_ready(Duration::from_secs(30)).expect("ready");
        let app = headless.app();
        let snap = || app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            snap().settings.theme == theme
        }));
        let block = || snap().brush_settings.as_deref().and_then(second_tip_block);
        let wait_for = |what: &str, done: &dyn Fn(&SecondTipBlock) -> bool| {
            let settled = headless.wait_until(Duration::from_secs(10), || {
                headless.advance_frame();
                headless.sync_shell();
                block().is_some_and(|block| done(&block))
            });
            assert!(settled, "{theme:?}: {what}; the Second tip block shows {:?}", block());
        };
        let capture = |state: &str| {
            headless.wait_settled(Duration::from_secs(10)).unwrap();
            if let Some(body) = snap().brush_settings.as_ref().map(|view| [view.bounds.x + view.bounds.width * 0.75, view.bounds.y + view.bounds.height * 0.75]) {
                for _ in 0..12 {
                    headless.scroll(body, [0.0, 240.0]);
                    headless.advance_ms(16);
                }
            }
            headless.wait_settled(Duration::from_secs(10)).unwrap();
            if let Some(shots) = &shots {
                write_window_png(&headless, &shots.join(format!("{}-{state}.png", format!("{theme:?}").to_lowercase())));
            }
        };
        let open_tip = || {
            app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
            app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::SecondTip } }).unwrap();
        };
        let pick_mode = |label: &str| {
            let view = snap().brush_settings.clone().unwrap();
            let action = view.shown.iter().flat_map(|group| &group.choices).find_map(|choice| match &choice.option {
                ToolOption::Choice { id: "second_mode", items, .. } => items.iter().find(|item| &*item.label == label).map(|item| item.action.clone()),
                _ => None,
            });
            dispatch_offered(app, action.unwrap_or_else(|| panic!("{theme:?}: the Second tip menu offers {label}")));
        };
        let dimmed = |block: &SecondTipBlock| block.rows.iter().all(|(_, enabled)| !enabled) && block.well.as_ref().is_some_and(|(enabled, ..)| !enabled);
        let selected = |block: &SecondTipBlock| block.modes.iter().find(|(_, selected)| *selected).map(|(label, _)| label.clone());

        app.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        app.dispatch(UiAction::SetBrushSize { value: 64.0 }).unwrap();
        for (id, value) in [("opacity", 1.0), ("hardness", 1.0), ("grain_depth", 0.0)] {
            dispatch_offered(app, UiAction::SetToolSetting { id: id.into(), value });
        }
        app.dispatch(UiAction::SetColor { rgba: [0.05, 0.1, 0.6, 1.0] }).unwrap();
        let area = headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical;
        let center = rect_center(area.map(|v| v as f32));
        let stroke = |y: f32| {
            let (from, to) = ([center[0] - 160.0, y], [center[0] + 160.0, y]);
            headless.pointer_press(ctk_headless::MouseButton::Primary, from);
            for i in 1..=16 {
                let t = i as f32 / 16.0;
                headless.advance_ms(16);
                headless.pointer_move([from[0] + (to[0] - from[0]) * t, y]);
            }
            headless.advance_ms(16);
            headless.inject(HeadlessEvent::PointerButton { button: ctk_headless::MouseButton::Primary, pressed: false });
            headless.wait_idle(Duration::from_secs(10)).unwrap();
        };
        let (off_y, mask_y) = (center[1] - 70.0, center[1] + 70.0);
        stroke(off_y);

        open_tip();
        wait_for("Paintbrush offers every join but Two colors", &|block| {
            block.offered == JOINS && selected(block).as_deref() == Some("Off")
        });
        let off = block().unwrap();
        assert!(off.choices == ["second_mode"] && dimmed(&off), "{theme:?}: only the menu can be used while Off: {off:?}");
        capture("off");

        pick_mode("Mask");
        wait_for("Mask shows the image picker and the basic second tip rows", &|block| selected(block).as_deref() == Some("Mask") && block.well.as_ref().is_some_and(|(enabled, ..)| *enabled));
        let mask = block().unwrap();
        assert_eq!(
            mask.rows,
            ["second_strength", "second_flow", "second_size", "second_spacing", "second_scatter_across", "second_rotation_jitter", "second_hardness"].map(|id| (id, true)),
            "{theme:?}: Mask rows after the image picker"
        );
        assert_eq!(mask.choices, ["second_mode"], "{theme:?}: Mask choices");
        let view = snap().brush_settings.clone().unwrap();
        let folds = view.more.iter().map(|more| (&*more.label, &*more.tooltip)).collect::<Vec<_>>();
        assert_eq!(folds, [
            ("Texture", "Apply texture to, Texture mode, Texture strength, Fill gaps, Interior streaks, Edge softness, Drier edges, Paper tooth, Texture width, Texture length, Texture scale, Contrast"),
            ("More on Blending (5)", "Overlap, Opacity, Dab opacity, Opacity variation, Threshold"),
            ("More on Taper (2)", "Taper type, Even ends"),
            ("More on the round tip (25)", "Angle follows, Stroke direction, Pen tilt, Pen twist, Extra size, Scatter along, Size variation, Spacing variation, Tip angle, Roundness, Density, Tilt gradation, Extra spacing, Shift across, Shift along, Spray while still, Fall off, Anti-aliasing, Stroke start, Squash direction, Density variation, Scatter bias, Radial spray, Flip horizontal, Flip vertical"),
        ]);
        assert!(view.well(TipTarget::Second).is_some_and(|well| well.shape == layer_ui::BrushTipShape::Round), "{theme:?}: Mask starts with a round second tip");
        let body = [view.bounds.x + view.bounds.width * 0.75, view.bounds.y + view.bounds.height * 0.75];
        let second_image = || headless.accessibility().latest_tree().and_then(|tree| tree.nodes.into_iter()
            .filter(|(_, node)| node.role() == Role::RadioButton && node.label() == Some("Image"))
            .filter_map(|(id, node)| node.bounds().map(|bounds| (id, bounds)))
            .filter(|(_, bounds)| bounds.y0 >= f64::from(view.bounds.y) && bounds.y1 <= f64::from(view.bounds.y + view.bounds.height))
            .max_by(|a, b| a.1.y0.total_cmp(&b.1.y0)));
        let shown = headless.wait_until(Duration::from_secs(10), || {
            headless.scroll(body, [0.0, 120.0]);
            headless.advance_ms(16);
            headless.wait_settled(Duration::from_secs(10)).unwrap();
            second_image().is_some_and(|(_, bounds)| bounds.y0 > f64::from(view.bounds.y + view.bounds.height * 0.25))
        });
        let (_, image) = second_image().filter(|_| shown).unwrap_or_else(|| panic!("{theme:?}: the Second tip shape row shows Image"));
        headless.pointer_click([((image.x0 + image.x1) * 0.5) as f32, ((image.y0 + image.y1) * 0.5) as f32]);
        wait_for("choosing the Image shape picks a second tip image", &|block| block.well.as_ref().is_some_and(|(_, _, picked)| !picked.is_empty()));

        app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            snap().brush_settings.is_none()
        }));
        headless.wait_settled(Duration::from_secs(10)).unwrap();
        stroke(mask_y);
        let bands = || app.readback_canvas().ok().map(|img| {
            let pixel = |x: u32, y: u32| {
                let i = (y * img.stride + x * 4) as usize;
                [img.bytes[i], img.bytes[i + 1], img.bytes[i + 2]]
            };
            let paper = pixel(center[0] as u32, center[1] as u32);
            let ink = |y: f32| -> u64 {
                let (x0, y0) = (center[0] as u32 - 100, y as u32 - 28);
                (y0..y0 + 56).flat_map(|y| (x0..x0 + 200).map(move |x| (x, y)))
                    .map(|(x, y)| pixel(x, y).iter().zip(paper).map(|(a, b)| u64::from(a.abs_diff(b))).sum::<u64>())
                    .sum()
            };
            (ink(off_y), ink(mask_y))
        });
        let mask_band_inked = headless.wait_until(Duration::from_secs(10), || {
            headless.advance_ms(16);
            bands().is_some_and(|(plain, masked)| masked > plain / 20)
        });
        capture("mask-stroke");
        assert!(mask_band_inked, "{theme:?}: the Mask band shows no paint: {:?}", bands());
        let (plain, masked) = bands().unwrap();
        assert!(masked > plain / 20 && masked * 10 < plain * 9, "{theme:?}: the Mask stroke should carry the second tip's holes, ink {masked} vs {plain} without it");

        open_tip();
        wait_for("Mask shows again after reopening", &|block| selected(block).as_deref() == Some("Mask") && block.well.is_some());
        let block_of_mask = block().unwrap();
        capture("mask");

        dispatch_offered(app, UiAction::SetToolSetting { id: "dilution".into(), value: 0.5 });
        wait_for("a wet brush offers Two colors too", &|block| block.offered == [&JOINS[..], &["Two colors"]].concat());
        let wet = block().unwrap();
        assert_eq!(selected(&wet).as_deref(), Some("Mask"), "{theme:?}: Mask stays on a brush that becomes wet");
        assert_eq!((&wet.rows, &wet.well), (&block_of_mask.rows, &block_of_mask.well), "{theme:?}: the Mask settings stay in use on a wet brush");
        capture("wet");

        pick_mode("Two colors");
        wait_for("Two colors shows its strength and image picker", &|block| selected(block).as_deref() == Some("Two colors"));
        let two = block().unwrap();
        assert_eq!((two.rows.as_slice(), two.choices.as_slice()), ([("second_strength", true)].as_slice(), ["second_mode"].as_slice()), "{theme:?}: Two colors rows");
        assert!(two.well.as_ref().is_some_and(|(enabled, tiles, picked)| *enabled && *tiles > 0 && !picked.is_empty()), "{theme:?}: Two colors image picker has an image: {:?}", two.well);
        capture("two-colors");

        headless.close();
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn psd_import_report_compare_flattened_and_layer_notes_in_light_and_dark() {
    use psd_format::{BlendMode, LayerSpec, PixelData, PsdBuilder, TaggedBlock};

    let dir = unique_workspaces_dir("psd-import-report-journey");
    let psd_path = dir.join("HeroPoster.psd");
    let mut builder = PsdBuilder::new(128, 128);
    builder.push_layer(LayerSpec::new(
        "Base Red",
        0,
        0,
        128,
        128,
        PixelData::Rgba8([220, 30, 30, 255].repeat(128 * 128)),
    ));
    let mut styled = LayerSpec::new(
        "Knockout Layer",
        0,
        0,
        128,
        128,
        PixelData::Rgba8([220, 30, 30, 255].repeat(128 * 128)),
    );
    styled.extra_blocks.push(TaggedBlock::knockout(1));
    styled.fill_opacity = Some(128);
    builder.push_layer(styled);
    let mut hidden = LayerSpec::new(
        "Hidden Dissolve",
        0,
        0,
        128,
        128,
        PixelData::Rgba8([20, 200, 40, 255].repeat(128 * 128)),
    );
    hidden.blend_mode = BlendMode::Dissolve;
    hidden.visible = false;
    builder.push_layer(hidden);
    let mut composite_rgba = Vec::with_capacity(128 * 128 * 4);
    for y in 0..128 {
        for x in 0..128 {
            if x < 64 {
                composite_rgba.extend_from_slice(&[0, 220, 235, 255]);
            } else if y < 64 {
                composite_rgba.extend_from_slice(&[245, 220, 20, 255]);
            } else {
                composite_rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    builder.composite(PixelData::Rgba8(composite_rgba));
    std::fs::write(&psd_path, builder.to_bytes().unwrap()).unwrap();

    let clean_psd_path = dir.join("Clean.psd");
    let mut clean_builder = PsdBuilder::new(64, 64);
    clean_builder.push_layer(LayerSpec::new(
        "Layer 1",
        0,
        0,
        64,
        64,
        PixelData::Rgba8([180, 60, 120, 255].repeat(64 * 64)),
    ));
    clean_builder.composite(PixelData::Rgba8([0, 210, 225, 255].repeat(64 * 64)));
    std::fs::write(&clean_psd_path, clean_builder.to_bytes().unwrap()).unwrap();

    let shots_dir = std::env::var_os("CAPY_M3_SHOTS_DIR").map(std::path::PathBuf::from);
    if let Some(dir) = shots_dir.as_ref() {
        let _ = std::fs::create_dir_all(dir);
    }
    let save_shot = |headless: &HeadlessApp, name: &str| {
        if let Some(dir) = shots_dir.as_ref() {
            write_window_png(headless, &dir.join(format!("{name}.png")));
        }
    };
    let sample_doc_rgb = |headless: &HeadlessApp, doc_x: f32, doc_y: f32| -> (u8, u8, u8) {
        let (ext, bgra) = headless.readback_canvas_bgra8().expect("canvas readback");
        let cam = &snapshot(headless).camera;
        let [a, b_m, c_m, d, tx, ty] = cam.document_to_surface();
        let px = ((a * doc_x + c_m * doc_y + tx).round().clamp(0.0, (ext[0] - 1) as f32)) as u32;
        let py = ((b_m * doc_x + d * doc_y + ty).round().clamp(0.0, (ext[1] - 1) as f32)) as u32;
        let idx = ((py * ext[0] + px) * 4) as usize;
        (bgra[idx + 2], bgra[idx + 1], bgra[idx])
    };

    for theme in [Theme::Dark, Theme::Light] {
        let tag = match theme { Theme::Dark => "dark", Theme::Light => "light" };
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default().with_initial_size([1440, 900]),
        )
        .expect("launch headless app");
        headless.wait_ready(Duration::from_secs(30)).unwrap();
        let app = headless.app();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        app.switch_workspace("illustrator").unwrap();
        app.sync_ui();
        headless.wait_settled(Duration::from_secs(10)).unwrap();

        let settled = |done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| {
            headless.wait_until(Duration::from_secs(30), || {
                headless.advance_frame();
                app.shared
                    .model
                    .snapshot
                    .load()
                    .as_ref()
                    .as_ref()
                    .is_some_and(|s| done(s))
            })
        };
        let sync_present = || {
            assert!(
                headless.wait_until(Duration::from_secs(10), || {
                    headless.advance_frame();
                    app.sync_ui();
                    app.ui_settled()
                }),
                "{theme:?}: UI transitions settled"
            );
            if snapshot(&headless).gallery.screen == layer_ui::gallery::ScreenMode::Canvas {
                headless.wait_idle(Duration::from_secs(10)).unwrap();
            }
            app.sync_ui();
        };
        let wait_label = |label: &str| {
            let mut found = None;
            assert!(
                headless.wait_until(Duration::from_secs(10), || {
                    app.sync_ui();
                    headless.advance_frame();
                    found = headless.accessibility().latest_tree().and_then(|tree| {
                        tree.nodes
                            .iter()
                            .find(|(_, n)| {
                                n.role() == accesskit::Role::Button && n.label() == Some(label)
                            })
                            .map(|(id, _)| *id)
                    });
                    found.is_some()
                }),
                "{theme:?}: missing accessibility node '{label}'"
            );
            found.unwrap()
        };
        let click_label = |label: &str| {
            let id = wait_label(label);
            assert!(headless.accessibility().send_action(ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: id,
                data: None,
            }));
        };
        let wait_author = |author: &str| {
            let mut found = None;
            assert!(
                headless.wait_until(Duration::from_secs(10), || {
                    app.sync_ui();
                    headless.advance_frame();
                    found = headless.accessibility().latest_tree().and_then(|tree| {
                        tree.nodes
                            .iter()
                            .find(|(_, n)| n.author_id() == Some(author))
                            .map(|(id, _)| *id)
                    });
                    found.is_some()
                }),
                "{theme:?}: missing author node '{author}'"
            );
            found.unwrap()
        };
        let click_author = |author: &str| {
            let id = wait_author(author);
            assert!(headless.accessibility().send_action(ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: id,
                data: None,
            }));
        };

        app.open_photo(psd_path.clone()).unwrap();
        assert!(settled(&|s| s.import_report.is_some()), "{theme:?}: report opens after PSD open");
        sync_present();
        save_shot(&headless, &format!("desktop-{tag}-1-report"));

        let snap = snapshot(&headless);
        let report = snap.import_report.as_ref().unwrap();
        assert!(report.has_saved_image_actions);
        assert!(report.can_clear_notes);
        let knockout_id = snap
            .document
            .layers
            .iter()
            .find(|l| l.label == "Knockout Layer")
            .expect("Knockout Layer")
            .id;
        let hidden_id = snap
            .document
            .layers
            .iter()
            .find(|l| l.label == "Hidden Dissolve")
            .expect("Hidden Dissolve")
            .id;

        click_label("Compare");
        assert!(
            settled(&|s| s.import_compare.is_some()),
            "{theme:?}: Compare activates saved PSD preview"
        );
        wait_author("import-compare-back");
        sync_present();
        save_shot(&headless, &format!("desktop-{tag}-2-compare"));

        let (r, g, b) = sample_doc_rgb(&headless, 32.0, 64.0);
        assert!(b > 170 && g > 170 && r < 90, "{theme:?}: Compare left must be cyan, got rgb=({r},{g},{b})");
        let (r, g, b) = sample_doc_rgb(&headless, 96.0, 32.0);
        assert!(r > 180 && g > 160 && b < 90, "{theme:?}: Compare top-right must be yellow, got rgb=({r},{g},{b})");
        let (r, g, b) = sample_doc_rgb(&headless, 96.0, 96.0);
        assert!(
            (i32::from(r) - i32::from(g)).abs() < 25 && (i32::from(g) - i32::from(b)).abs() < 25,
            "{theme:?}: transparent saved composite pixel must show neutral checkerboard instead of red artwork, got rgb=({r},{g},{b})"
        );

        app.dispatch(UiAction::Invoke { command: CommandId::FlipHorizontal }).unwrap();
        assert!(settled(&|s| s.camera.flipped[0]), "{theme:?}: canvas flips horizontally during Compare");
        sync_present();
        let (r, g, b) = sample_doc_rgb(&headless, 32.0, 64.0);
        assert!(b > 170 && g > 170 && r < 90, "{theme:?}: flipped Compare doc(32,64) must stay cyan, got rgb=({r},{g},{b})");
        let (r, g, b) = sample_doc_rgb(&headless, 96.0, 32.0);
        assert!(r > 180 && g > 160 && b < 90, "{theme:?}: flipped Compare doc(96,32) must stay yellow, got rgb=({r},{g},{b})");
        app.dispatch(UiAction::Invoke { command: CommandId::FlipHorizontal }).unwrap();
        assert!(settled(&|s| !s.camera.flipped[0]));

        app.dispatch(UiAction::Invoke { command: CommandId::RotateRight }).unwrap();
        assert!(settled(&|s| s.camera.rotation.abs() > 0.01), "{theme:?}: canvas rotates during Compare");
        sync_present();
        let (r, g, b) = sample_doc_rgb(&headless, 32.0, 64.0);
        assert!(b > 170 && g > 170 && r < 90, "{theme:?}: rotated Compare doc(32,64) must stay cyan, got rgb=({r},{g},{b})");
        let (r, g, b) = sample_doc_rgb(&headless, 96.0, 32.0);
        assert!(r > 180 && g > 160 && b < 90, "{theme:?}: rotated Compare doc(96,32) must stay yellow, got rgb=({r},{g},{b})");
        app.dispatch(UiAction::Invoke { command: CommandId::ResetView }).unwrap();
        assert!(settled(&|s| s.camera.rotation.abs() < 0.01));
        sync_present();

        click_author("import-compare-back");
        assert!(
            settled(&|s| s.import_compare.is_none() && s.import_report.is_some()),
            "{theme:?}: Back to Report returns to Import Report"
        );
        sync_present();

        click_label("Compare");
        assert!(settled(&|s| s.import_compare.is_some()));
        sync_present();
        headless.press_escape();
        assert!(
            settled(&|s| s.import_compare.is_none() && s.import_report.is_some()),
            "{theme:?}: Escape exits Compare back to Import Report"
        );
        sync_present();

        click_label("Knockout Layer");
        assert!(
            settled(&|s| s.import_report.is_none()
                && s.document.layer_properties.import_note.as_ref().is_some_and(|n| n.layer == knockout_id)),
            "{theme:?}: tapping layer name in report selects it and shows Properties note"
        );
        sync_present();
        assert_eq!(
            snapshot(&headless).document.layer_properties.import_note.as_ref().unwrap().summary,
            "Knockout wasn’t converted."
        );
        save_shot(&headless, &format!("desktop-{tag}-3-props-knockout"));

        app.dispatch(UiAction::Layer {
            action: layer_ui::LayerAction::Select { id: hidden_id, mask: false },
        })
        .unwrap();
        assert!(settled(&|s| s.document.layer_properties.import_note.as_ref().is_some_and(|n| n.layer == hidden_id)));
        sync_present();
        assert_eq!(
            snapshot(&headless).document.layer_properties.import_note.as_ref().unwrap().summary,
            "Dissolve was imported as Normal."
        );
        save_shot(&headless, &format!("desktop-{tag}-4-props-dissolve"));

        app.dispatch(UiAction::Layer {
            action: layer_ui::LayerAction::Select { id: knockout_id, mask: false },
        })
        .unwrap();
        assert!(settled(&|s| s.document.layer_properties.import_note.as_ref().is_some_and(|n| n.layer == knockout_id)));
        sync_present();

        let knockout_badge = format!("layer-{knockout_id}-import-note");
        let hidden_badge = format!("layer-{hidden_id}-import-note");
        wait_author(knockout_badge.as_str());
        let tree = headless.accessibility().latest_tree().unwrap();
        assert!(
            tree.nodes.iter().any(|(_, n)| {
                n.author_id() == Some(knockout_badge.as_str()) && n.label() == Some("Import notes")
            }),
            "{theme:?}: layer thumbnail import mark must expose 'Import notes'"
        );
        wait_author("property-import-report");

        click_author("property-import-note-dismiss");
        assert!(
            settled(&|s| s.document.layer_properties.import_note.is_none()),
            "{theme:?}: Dismiss removes only that layer's note"
        );
        sync_present();
        let after_dismiss = headless.accessibility().latest_tree().unwrap();
        assert!(
            !after_dismiss.nodes.iter().any(|(_, n)| n.author_id() == Some(knockout_badge.as_str())),
            "{theme:?}: dismissed layer mark must disappear"
        );
        assert!(
            after_dismiss.nodes.iter().any(|(_, n)| {
                n.author_id() == Some(hidden_badge.as_str()) && n.label() == Some("Import notes")
            }),
            "{theme:?}: other affected layer keeps its 'Import notes' mark"
        );

        app.dispatch(UiAction::Invoke { command: CommandId::ImportReport }).unwrap();
        assert!(settled(&|s| s.import_report.is_some()));
        sync_present();

        click_label("Clear Notes");
        assert!(
            settled(&|s| s.import_report.as_ref().is_some_and(|r| !r.can_clear_notes)
                && s.document.layers.iter().all(|l| l.import_note_label.is_none())),
            "{theme:?}: Clear Notes removes all layer marks while keeping report open"
        );
        sync_present();

        let before_layers = snapshot(&headless).document.layers.len();
        assert!(before_layers >= 3);
        click_label("Use Flattened Image");
        assert!(
            settled(&|s| s.import_report.is_none() && s.document.layers.len() == 1),
            "{theme:?}: Use Flattened Image replaces layers with 1 flattened layer"
        );
        app.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        assert!(
            settled(&|s| s.document.layers.len() == before_layers),
            "{theme:?}: Undo restores all original layers"
        );

        app.dispatch(UiAction::Effect { action: layer_ui::EffectAction::Insert { effect: "gaussian_blur".into() } }).unwrap();
        assert!(settled(&|s| s.document.layers.len() == before_layers + 1));
        app.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
        assert!(settled(&|s| s.export_dialog.is_some()));
        let export_id = snapshot(&headless).export_dialog.as_ref().unwrap().id;
        app.dispatch(UiAction::ExportDialog {
            id: export_id,
            action: layer_ui::ExportDialogAction::Edit {
                action: layer_ui::ExportDraftAction::Format(layer_ui::ExportFormat::Psd),
            },
        })
        .unwrap();
        assert!(settled(&|s| s.export_dialog.as_ref().is_some_and(|e| e.view.show_psd_changes)));
        sync_present();
        let export_changes = snapshot(&headless).export_dialog.as_ref().unwrap().view.psd_changes.clone();
        assert!(
            export_changes.iter().any(|c| c == "Gaussian Blur is merged with the layers below. The originals are kept, hidden."),
            "{theme:?}: expected de-duplicated Gaussian Blur export change, got {export_changes:?}"
        );
        save_shot(&headless, &format!("desktop-{tag}-5-export-psd"));
        headless.press_escape();
        assert!(settled(&|s| s.export_dialog.is_none()));

        app.open_photo(clean_psd_path.clone()).unwrap();
        assert!(settled(&|s| s.import_report.is_none() && s.host.notice.is_some()));
        app.dispatch(UiAction::Invoke { command: CommandId::ImportReport }).unwrap();
        assert!(settled(&|s| s.import_report.as_ref().is_some_and(|r| r.sections.is_empty() && r.has_saved_image_actions)));
        sync_present();
        save_shot(&headless, &format!("desktop-{tag}-6-clean-report"));

        headless.close();

        let phone = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([390, 844])
                .with_scale(2.0)
                .with_form_factor(ctk_runtime::platform::FormFactor::Phone),
        )
        .expect("launch headless phone");
        phone.wait_ready(Duration::from_secs(30)).unwrap();
        let papp = phone.app();
        papp.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        papp.sync_ui();
        phone.wait_settled(Duration::from_secs(10)).unwrap();
        let p_settled = |done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| {
            phone.wait_until(Duration::from_secs(30), || {
                phone.advance_frame();
                papp.shared
                    .model
                    .snapshot
                    .load()
                    .as_ref()
                    .as_ref()
                    .is_some_and(|s| done(s))
            })
        };
        let p_click_label = |label: &str| {
            let mut found = None;
            assert!(
                phone.wait_until(Duration::from_secs(10), || {
                    papp.sync_ui();
                    phone.advance_frame();
                    found = phone.accessibility().latest_tree().and_then(|tree| {
                        tree.nodes
                            .iter()
                            .find(|(_, n)| n.role() == accesskit::Role::Button && n.label() == Some(label))
                            .map(|(id, _)| *id)
                    });
                    found.is_some()
                }),
                "phone {theme:?}: missing button '{label}'"
            );
            assert!(phone.accessibility().send_action(ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: found.unwrap(),
                data: None,
            }));
        };
        papp.open_photo(psd_path.clone()).unwrap();
        assert!(p_settled(&|s| s.import_report.is_some()), "phone {theme:?}: report opens");
        papp.sync_ui();
        phone.wait_settled(Duration::from_secs(10)).unwrap();
        save_shot(&phone, &format!("phone-{tag}-1-report"));

        p_click_label("Compare");
        assert!(p_settled(&|s| s.import_compare.is_some()), "phone {theme:?}: Compare opens");
        papp.sync_ui();
        phone.wait_settled(Duration::from_secs(10)).unwrap();
        let (r, g, b) = sample_doc_rgb(&phone, 32.0, 64.0);
        assert!(b > 170 && g > 170 && r < 90, "phone {theme:?}: Compare left must be cyan, got rgb=({r},{g},{b})");
        let (r, g, b) = sample_doc_rgb(&phone, 96.0, 96.0);
        assert!(
            (i32::from(r) - i32::from(g)).abs() < 25 && (i32::from(g) - i32::from(b)).abs() < 25,
            "phone {theme:?}: transparent saved composite pixel must show checkerboard, got rgb=({r},{g},{b})"
        );
        save_shot(&phone, &format!("phone-{tag}-2-compare"));

        phone.press_escape();
        assert!(p_settled(&|s| s.import_compare.is_none() && s.import_report.is_some()));
        p_click_label("Done");
        assert!(p_settled(&|s| s.import_report.is_none()));
        let phone_hidden_id = snapshot(&phone)
            .document
            .layers
            .iter()
            .find(|l| l.label == "Hidden Dissolve")
            .unwrap()
            .id;
        papp.dispatch(UiAction::Layer {
            action: layer_ui::LayerAction::Select { id: phone_hidden_id, mask: false },
        })
        .unwrap();
        assert!(p_settled(&|s| s.document.layer_properties.disclosure.summary == "Dissolve was imported as Normal."));
        papp.dispatch(UiAction::Phone {
            action: layer_ui::PhoneAction::Panel { panel: Panel::Layers },
        })
        .unwrap();
        papp.sync_ui();
        phone.wait_settled(Duration::from_secs(10)).unwrap();
        save_shot(&phone, &format!("phone-{tag}-3-drawer-footer"));
        phone.close();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn psd_gallery_import_summary_tile_marks_first_open_and_first_save_in_light_and_dark() {
    use accesskit::ActionRequest;
    use ctk_runtime::services::FileChoice;
    use layer_ui::gallery::{GalleryAction, GalleryImportGroupKind, ScreenMode};
    use layer_ui::{CommandId, ExportFormat, NoticeActionId, Theme, UiAction};
    use layer_ui_owner::FileHandle;
    use psd_format::{LayerSpec, PixelData, PsdBuilder, TaggedBlock, Version};

    let dir = std::env::temp_dir().join(format!("capy-m4-journey-{}", layer_core::PortableId::random()));
    std::fs::create_dir_all(&dir).unwrap();

    let src = dir.join("source");
    std::fs::create_dir_all(&src).unwrap();

    let hero_psd = src.join("HeroPoster.psd");
    let mut hero_builder = PsdBuilder::new(96, 96);
    hero_builder.push_layer(LayerSpec::new(
        "Red Base",
        0,
        0,
        96,
        96,
        PixelData::Rgba8([210, 30, 30, 255].repeat(96 * 96)),
    ));
    let mut knockout = LayerSpec::new(
        "Knockout Layer",
        0,
        0,
        96,
        96,
        PixelData::Rgba8([210, 30, 30, 255].repeat(96 * 96)),
    );
    knockout.extra_blocks.push(TaggedBlock::knockout(1));
    hero_builder.push_layer(knockout);
    hero_builder.composite(PixelData::Rgba8([0, 225, 235, 255].repeat(96 * 96)));
    std::fs::write(&hero_psd, hero_builder.to_bytes().unwrap()).unwrap();

    let clean_psb = src.join("CleanStudy.psb");
    let mut clean_builder = PsdBuilder::new(96, 96).version(Version::Psb);
    clean_builder.push_layer(LayerSpec::new(
        "Blue Layer",
        0,
        0,
        96,
        96,
        PixelData::Rgba8([35, 95, 220, 255].repeat(96 * 96)),
    ));
    clean_builder.composite(PixelData::Rgba8([35, 95, 220, 255].repeat(96 * 96)));
    std::fs::write(&clean_psb, clean_builder.to_bytes().unwrap()).unwrap();

    let broken_psd = src.join("Broken.psd");
    std::fs::write(&broken_psd, b"8BPS\x00\x01corrupted-psd-file").unwrap();

    let notes_txt = src.join("notes.txt");
    std::fs::write(&notes_txt, b"reference notes").unwrap();

    let ds_store = src.join(".DS_Store");
    std::fs::write(&ds_store, b"finder").unwrap();

    let hero_bytes = std::fs::read(&hero_psd).unwrap();
    let opened_psd = src.join("OpenedSketch.psd");
    std::fs::copy(&hero_psd, &opened_psd).unwrap();
    let opened_original_bytes = std::fs::read(&opened_psd).unwrap();

    struct GatedPlatformFile {
        name: String,
        bytes: Vec<u8>,
        gate: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    }
    impl ctk_runtime::services::PlatformFile for GatedPlatformFile {
        fn name(&self) -> &str { &self.name }
        fn uri(&self) -> &str { &self.name }
        fn local_path(&self) -> Option<&std::path::Path> { None }
        fn read(&self) -> std::io::Result<Box<dyn ctk_runtime::services::ReadSeek>> {
            let (lock, cvar) = &*self.gate;
            let mut released = lock.lock().unwrap();
            while !*released {
                let (guard, timeout) = cvar.wait_timeout(released, Duration::from_secs(15)).unwrap();
                released = guard;
                if timeout.timed_out() {
                    break;
                }
            }
            Ok(Box::new(std::io::Cursor::new(self.bytes.clone())))
        }
        fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "read-only"))
        }
    }
    struct ReleaseOnDrop(std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>);
    impl ReleaseOnDrop {
        fn release(&self) {
            let (lock, cvar) = &*self.0;
            let mut released = lock.lock().unwrap();
            *released = true;
            cvar.notify_all();
        }
    }
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) { self.release(); }
    }

    let shots_dir = std::env::var_os("CAPY_SIDEBAR_SHOTS_DIR")
        .or_else(|| std::env::var_os("CAPY_M4_SHOTS_DIR"))
        .map(std::path::PathBuf::from);
    if let Some(shots) = shots_dir.as_ref() {
        let _ = std::fs::create_dir_all(shots);
    }
    let save_shot = |headless: &HeadlessApp, name: &str| {
        if let Some(shots) = shots_dir.as_ref() {
            write_window_png(headless, &shots.join(format!("{name}.png")));
        }
    };

    for (phone, form, size, scale) in [
        (false, "desktop", [1440, 900], 1.0f64),
        (true, "phone", [390, 844], 2.0f64),
    ] {
      for theme in [Theme::Dark, Theme::Light] {
        let tag = match theme { Theme::Dark => "dark", Theme::Light => "light" };
        let roots = layer_ui_owner::StorageRoots::within(&dir.join(format!("storage-{form}-{tag}")));
        let gallery_dir = roots.fallback_gallery();

        let mut config = HeadlessAppConfig::default()
            .with_initial_size(size)
            .with_scale(scale)
            .with_storage_roots(roots.clone());
        if phone {
            config = config.with_form_factor(ctk_runtime::platform::FormFactor::Phone);
        }
        let headless = HeadlessApp::launch(config)
            .expect("launch headless app with gallery");
        let app = headless.app();
        let chooser = headless.services();

        let settled = |done: &dyn Fn(&layer_ui::UiSnapshot) -> bool| {
            headless.wait_until(Duration::from_secs(30), || {
                headless.advance_frame();
                app.shared
                    .model
                    .snapshot
                    .load()
                    .as_ref()
                    .as_ref()
                    .is_some_and(|s| done(s))
            })
        };
        let sync_present = || {
            assert!(
                headless.wait_until(Duration::from_secs(10), || {
                    headless.advance_frame();
                    app.sync_ui();
                    app.ui_settled()
                }),
                "{form} {theme:?}: UI transitions settled"
            );
            if snapshot(&headless).gallery.screen == layer_ui::gallery::ScreenMode::Canvas {
                headless.wait_idle(Duration::from_secs(10)).unwrap();
            }
            app.sync_ui();
        };
        let click_label = |label: &str| {
            let mut found = None;
            assert!(
                headless.wait_until(Duration::from_secs(10), || {
                    app.sync_ui();
                    headless.advance_frame();
                    found = headless.accessibility().latest_tree().and_then(|tree| {
                        tree.nodes
                            .iter()
                            .find(|(_, n)| n.role() == accesskit::Role::Button && n.label() == Some(label))
                            .map(|(id, _)| *id)
                    });
                    found.is_some()
                }),
                "{form} {theme:?}: missing button '{label}'"
            );
            assert!(headless.accessibility().send_action(ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: found.unwrap(),
                data: None,
            }));
        };

        headless.wait_gallery_ready(Duration::from_secs(30)).unwrap();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        assert!(settled(&|s| s.settings.theme == theme), "{form} {theme:?}: applies theme");
        sync_present();

        let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let release_guard = ReleaseOnDrop(std::sync::Arc::clone(&gate));
        chooser.answer(FileChoice::Selected(vec![
            FileHandle::local(&ds_store),
            FileHandle::local(&clean_psb),
            FileHandle::new(GatedPlatformFile {
                name: "HeroPoster.psd".into(),
                bytes: hero_bytes.clone(),
                gate: std::sync::Arc::clone(&gate),
            }),
            FileHandle::local(&broken_psd),
            FileHandle::local(&notes_txt),
        ]));
        app.dispatch(UiAction::Gallery { action: GalleryAction::Import }).unwrap();
        assert!(
            settled(&|s| s.gallery.import_progress.as_ref().is_some_and(|p| p.current == 2 && p.total == 4)),
            "{form} {theme:?}: Import progress row shows Converting 2 of 4"
        );
        sync_present();
        let progress_tree = headless.accessibility().latest_tree().unwrap();
        assert!(
            progress_tree.nodes.iter().any(|(_, n)| n.author_id() == Some("gallery-import-cancel")),
            "{form} {theme:?}: Import progress row exposes Cancel button"
        );
        save_shot(&headless, &format!("{form}-{tag}-1-import-progress"));
        release_guard.release();

        assert!(
            settled(&|s| s.gallery.import_summary.is_some() && s.gallery.import_progress.is_none()),
            "{form} {theme:?}: Import Summary opens after batch import"
        );
        sync_present();

        let requests = chooser.chooser_requests();
        assert!(requests[0].filters[0].extensions.contains(&"psd"));
        assert!(requests[0].filters[0].extensions.contains(&"psb"));

        let summary = snapshot(&headless).gallery.import_summary.clone().unwrap();
        assert_eq!(summary.title, "Imported 2 drawings");
        assert_eq!(summary.subtitle, "From 4 files");
        assert_eq!(summary.groups.iter().map(|g| g.count).sum::<usize>(), 4);
        assert!(summary.groups.iter().any(|g| g.kind == GalleryImportGroupKind::WithChanges && g.count == 1));
        assert!(summary.groups.iter().any(|g| g.kind == GalleryImportGroupKind::WithAllLayers && g.count == 1));
        assert!(summary.groups.iter().any(|g| {
            g.kind == GalleryImportGroupKind::CouldNotImport
                && g.count == 1
                && g.items[0].label == "Broken.psd"
                && g.items[0].detail == "The file is damaged"
        }));
        assert!(summary.groups.iter().any(|g| {
            g.kind == GalleryImportGroupKind::NotDrawingsOrImages
                && g.count == 1
                && g.items[0].label == "notes.txt"
        }));
        save_shot(&headless, &format!("{form}-{tag}-2-summary"));

        click_label("Done");
        assert!(settled(&|s| s.gallery.import_summary.is_none()));
        sync_present();

        let snap = snapshot(&headless);
        let hero_item = snap
            .gallery
            .items
            .iter()
            .enumerate()
            .find_map(|(idx, item)| match item {
                layer_ui::gallery::GalleryItem::Drawing(d) if d.name == "HeroPoster" => Some((idx, d.clone())),
                _ => None,
            })
            .expect("HeroPoster tile in Drawings");
        let clean_item = snap
            .gallery
            .items
            .iter()
            .enumerate()
            .find_map(|(idx, item)| match item {
                layer_ui::gallery::GalleryItem::Drawing(d) if d.name == "CleanStudy" => Some((idx, d.clone())),
                _ => None,
            })
            .expect("CleanStudy tile in Drawings");
        assert!(hero_item.1.has_import_notes);
        assert!(!clean_item.1.has_import_notes);

        let hero_mark_author = format!("gallery-item-{}-import-note", hero_item.0);
        let clean_mark_author = format!("gallery-item-{}-import-note", clean_item.0);
        let tree = headless.accessibility().latest_tree().unwrap();
        assert!(
            tree.nodes.iter().any(|(_, n)| {
                n.author_id() == Some(hero_mark_author.as_str()) && n.label() == Some("Import notes")
            }),
            "{theme:?}: HeroPoster tile must expose 'Import notes' mark"
        );
        assert!(
            !tree.nodes.iter().any(|(_, n)| n.author_id() == Some(clean_mark_author.as_str())),
            "{theme:?}: CleanStudy tile must not show an import mark"
        );
        save_shot(&headless, &format!("{form}-{tag}-3-tiles-with-marks"));

        let hero_capy = gallery_dir.join(&hero_item.1.id.entry.0);
        let capy_bytes_before = std::fs::read(&hero_capy).unwrap();
        let capy_mtime_before = std::fs::metadata(&hero_capy).unwrap().modified().unwrap();
        let backing = layer_core::package::ImmutableBacking::new(std::sync::Arc::new(std::sync::Arc::from(
            capy_bytes_before.clone(),
        )))
        .unwrap();
        let pkg_summary = layer_core::package::codec::read_summary(
            &backing,
            Default::default(),
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
        let preview = pkg_summary.preview.expect("GPU preview PNG embedded in imported .capy");
        let decoder = png::Decoder::new(std::io::Cursor::new(preview.encoded()));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        let stride = info.color_type.samples();
        let cx = (info.width / 2) as usize;
        let cy = (info.height / 2) as usize;
        let off = (cy * info.width as usize + cx) * stride;
        let (pr, pg, pb) = (buf[off], buf[off + 1], buf[off + 2]);
        assert!(
            pr > 150 && pg < 80 && pb < 80,
            "{theme:?}: imported tile preview must come from Capy GPU render (red), not PSD saved image (cyan), got rgb=({pr},{pg},{pb})"
        );

        app.dispatch(UiAction::Gallery {
            action: GalleryAction::OpenDrawing { target: hero_item.1.id.clone() },
        })
        .unwrap();
        assert!(
            settled(&|s| s.gallery.screen == ScreenMode::Canvas && s.import_report.is_some()),
            "{theme:?}: first open shows import report once"
        );
        sync_present();
        assert!(
            !snapshot(&headless).import_report.as_ref().unwrap().has_saved_image_actions,
            "{theme:?}: gallery drawing first open omits Compare and Use Flattened Image"
        );
        assert_eq!(std::fs::read(&hero_capy).unwrap(), capy_bytes_before, "{theme:?}: first open must not write .capy");
        assert_eq!(std::fs::metadata(&hero_capy).unwrap().modified().unwrap(), capy_mtime_before);
        save_shot(&headless, &format!("{form}-{tag}-first-open-report"));

        click_label("Done");
        assert!(settled(&|s| s.import_report.is_none()));
        app.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen }).unwrap();
        assert!(settled(&|s| s.gallery.screen == ScreenMode::Gallery));
        app.dispatch(UiAction::Gallery {
            action: GalleryAction::OpenDrawing { target: hero_item.1.id.clone() },
        })
        .unwrap();
        assert!(settled(&|s| s.gallery.screen == ScreenMode::Canvas));
        sync_present();
        assert!(
            snapshot(&headless).import_report.is_none(),
            "{theme:?}: second open must not auto-show the import report again"
        );

        app.open_photo(opened_psd.clone()).unwrap();
        assert!(settled(&|s| s.import_report.is_some()));
        sync_present();
        click_label("Done");
        assert!(settled(&|s| s.import_report.is_none()));

        app.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
        assert!(
            settled(&|s| {
                s.host.notice.as_ref().is_some_and(|n| {
                    n.actions.iter().any(|a| a.id == NoticeActionId::ExportPsd)
                })
            }),
            "{theme:?}: First Save of opened PSD raises notice with Export PSD…"
        );
        sync_present();
        let notice = snapshot(&headless).host.notice.clone().unwrap();
        assert!(notice.text.contains("The PSD file is unchanged."));
        assert_eq!(std::fs::read(&opened_psd).unwrap(), opened_original_bytes);
        save_shot(&headless, &format!("{form}-{tag}-4-first-save-notice"));

        click_label("Export PSD…");
        assert!(
            settled(&|s| {
                s.export_dialog
                    .as_ref()
                    .is_some_and(|e| e.view.fields.format == ExportFormat::Psd && e.view.show_psd_changes)
            }),
            "{theme:?}: Export PSD… opens Export dialog in PSD format"
        );
        sync_present();
        save_shot(&headless, &format!("{form}-{tag}-export-psd"));
        headless.press_escape();
        assert!(settled(&|s| s.export_dialog.is_none()));

        if let Some(active_notice) = snapshot(&headless).host.notice.clone() {
            app.dispatch(UiAction::Notice { id: active_notice.id, accept: false, action: None }).unwrap();
        }
        app.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        assert!(settled(&|s| s.document.layers.len() >= 3));
        app.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
        headless.wait_settled(Duration::from_secs(10)).unwrap();
        assert!(
            snapshot(&headless)
                .host
                .notice
                .as_ref()
                .is_none_or(|n| !n.actions.iter().any(|a| a.id == NoticeActionId::ExportPsd)),
            "{form} {theme:?}: second Save must not repeat First Save notice"
        );

        headless.close();
      }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn synthetic_procreate_archive(
    name: &str,
    author: &str,
    stock_shape: Option<&str>,
    stock_grain: Option<&str>,
    wet_mix: bool,
) -> Vec<u8> {
    let mut objs: Vec<Vec<u8>> = Vec::new();
    let add_str = |objs: &mut Vec<Vec<u8>>, s: &str| -> u8 {
        let idx = objs.len() as u8;
        let b = s.as_bytes();
        let mut o = if b.len() < 15 {
            vec![0x50 | (b.len() as u8)]
        } else {
            vec![0x5F, 0x10, b.len() as u8]
        };
        o.extend_from_slice(b);
        objs.push(o);
        idx
    };
    let add_f64 = |objs: &mut Vec<Vec<u8>>, v: f64| -> u8 {
        let idx = objs.len() as u8;
        let mut o = vec![0x23];
        o.extend_from_slice(&v.to_be_bytes());
        objs.push(o);
        idx
    };
    let add_uid = |objs: &mut Vec<Vec<u8>>, u: u8| -> u8 {
        let idx = objs.len() as u8;
        objs.push(vec![0x80, u]);
        idx
    };
    let add_dict = |objs: &mut Vec<Vec<u8>>, pairs: &[(u8, u8)]| -> u8 {
        let idx = objs.len() as u8;
        let mut o = if pairs.len() < 15 {
            vec![0xD0 | (pairs.len() as u8)]
        } else {
            vec![0xDF, 0x10, pairs.len() as u8]
        };
        for &(k, _) in pairs { o.push(k); }
        for &(_, v) in pairs { o.push(v); }
        objs.push(o);
        idx
    };
    let add_arr = |objs: &mut Vec<Vec<u8>>, items: &[u8]| -> u8 {
        let idx = objs.len() as u8;
        let mut o = if items.len() < 15 {
            vec![0xA0 | (items.len() as u8)]
        } else {
            vec![0xAF, 0x10, items.len() as u8]
        };
        o.extend_from_slice(items);
        objs.push(o);
        idx
    };

    let k_ver = add_str(&mut objs, "$version");
    let v_ver = { let i = objs.len() as u8; let mut o = vec![0x12]; o.extend_from_slice(&100_000u32.to_be_bytes()); objs.push(o); i };
    let k_arch = add_str(&mut objs, "$archiver");
    let v_arch = add_str(&mut objs, "NSKeyedArchiver");
    let k_top = add_str(&mut objs, "$top");
    let k_root = add_str(&mut objs, "root");
    let v_root_uid = add_uid(&mut objs, 1);
    let v_top = add_dict(&mut objs, &[(k_root, v_root_uid)]);
    let k_objs = add_str(&mut objs, "$objects");

    let o_null = add_str(&mut objs, "$null");
    let o_name = add_str(&mut objs, name);
    let o_author = add_str(&mut objs, author);
    let mut k_items: Vec<u8> = vec![o_null, 0, o_name, o_author];
    let mut fields: Vec<(u8, u8)> = vec![
        (add_str(&mut objs, "name"), add_uid(&mut objs, 2)),
        (add_str(&mut objs, "authorName"), add_uid(&mut objs, 3)),
        (add_str(&mut objs, "maxSize"), add_f64(&mut objs, 0.5)),
        (add_str(&mut objs, "paintSize"), add_f64(&mut objs, 0.4)),
        (add_str(&mut objs, "plotSpacing"), add_f64(&mut objs, 0.14)),
        (add_str(&mut objs, "dynamicsPressureSize"), add_f64(&mut objs, 0.7)),
    ];
    if let Some(s) = stock_shape {
        let uid = k_items.len() as u8;
        k_items.push(add_str(&mut objs, s));
        fields.push((add_str(&mut objs, "bundledShapePath"), add_uid(&mut objs, uid)));
    }
    if let Some(g) = stock_grain {
        let uid = k_items.len() as u8;
        k_items.push(add_str(&mut objs, g));
        fields.push((add_str(&mut objs, "bundledGrainPath"), add_uid(&mut objs, uid)));
        fields.push((add_str(&mut objs, "grainDepth"), add_f64(&mut objs, 0.65)));
    }
    if wet_mix {
        fields.push((add_str(&mut objs, "dynamicsMix"), add_f64(&mut objs, 0.55)));
        fields.push((add_str(&mut objs, "dynamicsLoad"), add_f64(&mut objs, 0.75)));
        fields.push((add_str(&mut objs, "dynamicsWetAccumulation"), add_f64(&mut objs, 0.65)));
        fields.push((add_str(&mut objs, "dynamicsMixSoftening"), add_f64(&mut objs, 0.2)));
    }
    let root_obj = add_dict(&mut objs, &fields);
    k_items[1] = root_obj;
    let v_objs = add_arr(&mut objs, &k_items);
    let top_idx = add_dict(&mut objs, &[(k_ver, v_ver), (k_arch, v_arch), (k_top, v_top), (k_objs, v_objs)]);

    let mut out = b"bplist00".to_vec();
    let mut offsets = Vec::with_capacity(objs.len());
    for o in &objs {
        offsets.push(out.len() as u16);
        out.extend_from_slice(o);
    }
    let table = out.len() as u64;
    for off in &offsets {
        out.extend_from_slice(&off.to_be_bytes());
    }
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&[2, 1]);
    out.extend_from_slice(&(objs.len() as u64).to_be_bytes());
    out.extend_from_slice(&(top_idx as u64).to_be_bytes());
    out.extend_from_slice(&table.to_be_bytes());
    out
}

fn write_test_procreate_brushset(path: &std::path::Path) -> String {
    use layer_core::package::archive::{InputMember, crc32, write_archive};
    let mut tip_pixels = vec![0u8; 32 * 32];
    for y in 0..32usize {
        for x in 0..32usize {
            let dx = x as f32 - 15.5;
            let dy = y as f32 - 15.5;
            let d = (dx * dx + dy * dy).sqrt();
            tip_pixels[y * 32 + x] = ((1.0 - (d / 14.0)).clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    let mut resampled = Vec::with_capacity(256 * 256);
    for y in 0..256usize {
        let sy = ((y as f32 + 0.5) * 32.0 / 256.0 - 0.5).clamp(0.0, 31.0);
        let (y0, ty) = (sy.floor() as usize, sy - sy.floor());
        let y1 = (y0 + 1).min(31);
        for x in 0..256usize {
            let sx = ((x as f32 + 0.5) * 32.0 / 256.0 - 0.5).clamp(0.0, 31.0);
            let (x0, tx) = (sx.floor() as usize, sx - sx.floor());
            let x1 = (x0 + 1).min(31);
            let a = f32::from(tip_pixels[y0 * 32 + x0]) + (f32::from(tip_pixels[y0 * 32 + x1]) - f32::from(tip_pixels[y0 * 32 + x0])) * tx;
            let b = f32::from(tip_pixels[y1 * 32 + x0]) + (f32::from(tip_pixels[y1 * 32 + x1]) - f32::from(tip_pixels[y1 * 32 + x0])) * tx;
            resampled.push((a + (b - a) * ty).clamp(0.0, 255.0).round() as u8);
        }
    }
    let stored_tip = layer_core::tip_masks::encode_tip_png(256, 256, &resampled).unwrap();
    let tip_png = layer_core::tip_masks::encode_tip_png(32, 32, &tip_pixels).unwrap();
    let oil_archive = synthetic_procreate_archive("Oil Wash", "Studio Capy", None, Some("Stock/Canvas-Weave.png"), true);
    let bristle_archive = synthetic_procreate_archive("Bristle Dry", "Studio Capy", Some("Stock/Bristle-Fan.png"), None, false);
    let plist = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<plist version=\"1.0\"><dict>\
<key>name</key><string>Studio Procreate</string>\
<key>brushes</key><array><string>oil</string><string>broken</string><string>bristle</string></array>\
</dict></plist>";
    let entries: Vec<(&str, &[u8])> = vec![
        ("brushset.plist", plist),
        ("oil/Brush.archive", &oil_archive),
        ("oil/Shape.png", &tip_png),
        ("oil/Sub01/Brush.archive", &bristle_archive),
        ("broken/Brush.archive", b"bplist00corrupt"),
        ("bristle/Brush.archive", &bristle_archive),
    ];
    let mut cursors: Vec<(&str, std::io::Cursor<&[u8]>, u64, u32)> = entries
        .into_iter()
        .map(|(n, b)| (n, std::io::Cursor::new(b), b.len() as u64, crc32(b)))
        .collect();
    let mut members: Vec<InputMember<'_>> = cursors
        .iter_mut()
        .map(|(n, c, l, crc)| InputMember { name: n, length: *l, crc32: *crc, input: c })
        .collect();
    let mut bytes = Vec::new();
    write_archive(&mut bytes, &mut members, 1 << 20).unwrap();
    std::fs::write(path, bytes).unwrap();
    layer_ui::paper_library::sha256_hex(&stored_tip)
}

#[test]
fn procreate_brushset_drop_import_sheet_and_library_journey() {
    for theme in [Theme::Light, Theme::Dark] {
        let dir = unique_workspaces_dir(&format!("p7f-procreate-{theme:?}"));
        let roots = layer_ui_owner::StorageRoots::within(&dir);
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_workspaces_dir(roots.workspaces())
                .with_storage_roots(roots.clone()),
        )
        .expect("launch headless app");
        headless.open_new_drawing_from_gallery(Duration::from_secs(30)).expect("ready");
        let app = headless.app();
        assert!(headless.wait_until(Duration::from_secs(15), || {
            headless.advance_frame();
            app.query_owner().is_ok_and(|q| q.workspace_ready && !q.workspace_busy)
        }));
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        let snap = || app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            snap().settings.theme == theme
        }));

        let brushset_path = dir.join("studio-procreate.brushset");
        let stored_tip = write_test_procreate_brushset(&brushset_path);

        drop_files_on_canvas(&headless, vec![brushset_path]);
        wait_for_dropped_brush_import(
            &headless,
            Duration::from_secs(10),
            &format!("{theme:?}: Procreate .brushset drop"),
            &["Studio Procreate"],
            &["Oil Wash", "Bristle Dry"],
        );
        let tip_path = roots.papers().join("brush-assets").join(format!("src-{stored_tip}.png"));
        assert!(tip_path.is_file());
        let tip_bytes = std::fs::read(&tip_path).unwrap();
        let (tw, th, _) = layer_core::tip_masks::decode_tip_png(&tip_bytes).unwrap();
        assert_eq!((tw, th), (256, 256));

        headless.close();
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn brush_preview_layout_across_drawer_widths_and_bubble_chooser_light_and_dark() {
    use layer_ui::{
        BrushLibraryAction, BrushSettingsAction, BubbleAction, BubbleGrab, DockNode, DrawerScale,
        HeaderSize, LibraryPage, PreferenceAction, PreferenceId, PreferenceValue, TileStyle, ToolGroup,
        ToolVariant, ToolbarControl, UiLanguage, WorkspacePreset, WorkspaceState,
    };
    use layer_core::DefaultBrushPreset;

    let shots = std::env::var_os("LAYER_TEST_ARTIFACTS")
        .map(|dir| std::path::PathBuf::from(dir).join("brush-rows"));
    if let Some(dir) = &shots {
        std::fs::create_dir_all(dir).unwrap();
    }
    let timeout = Duration::from_secs(15);

    let luma_grid = |h: &HeadlessApp, area: [f32; 4]| -> Option<([u32; 2], Vec<Vec<f32>>)> {
        let ([w, h_px], bgra) = h.readback_composed_bgra8()?;
        let luma = |x: u32, y: u32| {
            let i = ((y.min(h_px - 1) * w + x.min(w - 1)) * 4) as usize;
            f32::from((u16::from(bgra[i]) + u16::from(bgra[i + 1]) + u16::from(bgra[i + 2])) / 3)
        };
        let (x0, x1) = (area[0].max(0.0) as u32, (area[0] + area[2]).max(0.0) as u32);
        let (y0, y1) = (area[1].max(0.0) as u32, (area[1] + area[3]).max(0.0) as u32);
        Some(([x0, y0], (x0..x1).map(|x| (y0..y1).map(|y| luma(x, y)).collect()).collect()))
    };
    let ink_grid = |h: &HeadlessApp, area: [f32; 4]| -> Option<([u32; 2], Vec<Vec<f32>>)> {
        let (origin, grid) = luma_grid(h, area)?;
        let mut ground = grid.first()?.clone();
        ground.sort_by(f32::total_cmp);
        let ground = *ground.get(ground.len() / 2)?;
        Some((origin, grid.into_iter().map(|column| column.into_iter().map(|luma| (luma - ground).abs()).collect()).collect()))
    };
    let ink_columns = |h: &HeadlessApp, area: [f32; 4], skip: [f32; 2]| -> Vec<u32> {
        let Some(([x0, y0], grid)) = ink_grid(h, area) else { return Vec::new() };
        (x0..).zip(grid)
            .filter(|(x, column)| (y0..).zip(column).any(|(y, ink)| !(*x as f32 >= skip[0] && y as f32 >= skip[1]) && *ink >= 40.0))
            .map(|(x, _)| x)
            .collect()
    };
    let names_on_strokes = |h: &HeadlessApp, rows: &[(&str, [f32; 4])]| -> Result<(), String> {
        let runs = h.app().query_inventory().ok_or("no inventory")?.text_runs;
        for &(label, row @ [x, y, w, height]) in rows {
            let inside = |r: [f32; 4]| r[0] >= x - 0.5 && r[1] >= y - 0.5 && r[0] + r[2] <= x + w + 0.5 && r[1] + r[3] <= y + height + 0.5;
            let name = runs.iter().find(|run| run.text == label && inside(run.rect)).map(|run| run.rect)
                .ok_or(format!("{label}: no name inside its row {row:?}"))?;
            let pad = x + w - (name[0] + name[2]);
            if !(0.0..=w * 0.1).contains(&pad) || name[1] < y + height * 0.4 {
                return Err(format!("{label}: name {name:?} is not over the bottom-right corner of the stroke in {row:?}"));
            }
            let (left, span) = (x + pad, w - 2.0 * pad);
            let ink = ink_columns(h, [x + 1.0, y + 2.0, w - 2.0, height - 4.0], [name[0] - 2.0, name[1] - 2.0]);
            let (Some(&first), Some(&last)) = (ink.first(), ink.last()) else { return Err(format!("{label}: no stroke in {row:?}")) };
            if first as f32 > left + span * 0.5 || (last as f32) < left + span * 0.65 {
                return Err(format!("{label}: stroke covers x {first}..{last}, not the width of the row {row:?}"));
            }
        }
        Ok(())
    };
    type Rows = Vec<(&'static str, [f32; 4])>;
    let library_rows = |h: &HeadlessApp, labels: &[&'static str]| -> Rows {
        let runs = h.app().query_inventory().map(|inv| inv.text_runs).unwrap_or_default();
        let items: Vec<[f32; 4]> = h.accessibility().latest_tree().map(|tree| tree.nodes.iter()
            .filter(|(_, n)| n.role() == Role::ListItem)
            .filter_map(|(_, n)| n.bounds().map(|b| [b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32]))
            .collect()).unwrap_or_default();
        labels.iter().filter_map(|&label| runs.iter().filter(|run| run.text == label).find_map(|run| {
            let [cx, cy] = rect_center(run.rect);
            items.iter().find(|r| cx >= r[0] && cx <= r[0] + r[2] && cy >= r[1] && cy <= r[1] + r[3]).map(|row| (label, *row))
        })).collect()
    };
    let docked_rows = |h: &HeadlessApp, labels: &[&'static str]| -> Rows {
        let Some(inv) = h.app().query_inventory() else { return Vec::new() };
        let Some(panel) = inv.panels.get("Brushes") else { return Vec::new() };
        labels.iter().filter_map(|&label| panel.elements.iter()
            .find(|e| e.kind == layer_ui_app::ElementKind::ListRow && e.text.as_deref() == Some(label))
            .map(|e| (label, e.rect))).collect()
    };
    let check_rows = |h: &HeadlessApp, what: &str, rows: &dyn Fn(&HeadlessApp) -> Rows, count: usize| {
        let mut outcome = Err(String::from("not checked"));
        let passed = h.wait_until(timeout, || {
            h.advance_ms(20);
            h.sync_shell();
            let found = rows(h);
            outcome = if found.len() < count { Err(format!("found rows {found:?}")) } else { names_on_strokes(h, &found) };
            outcome.is_ok()
        });
        assert!(passed, "{what}: {outcome:?}");
    };
    fn docked_panels(node: &DockNode) -> Vec<Panel> {
        match node {
            DockNode::Tabs { panels, .. } => panels.clone(),
            DockNode::Split { first, second, .. } => [docked_panels(first), docked_panels(second)].concat(),
        }
    }
    const INKING: [&str; 3] = ["Mapping Pen", "Turnip Pen", "Rough G-Pen"];
    let settings_view = |h: &HeadlessApp| h.app().shared.model.snapshot.load().as_ref().as_ref().and_then(|s| s.brush_settings.clone());
    let drawer_theme = |view: &layer_ui::BrushSettingsView| {
        layer_ui_kit::CapyTheme::light_default().for_drawer(view.tile_scale.map(DrawerScale::from_factor))
    };
    let name_and_chevron = |h: &HeadlessApp, label: &str, row: [f32; 4]| -> Option<([f32; 4], Option<[f32; 4]>)> {
        let inside = |r: [f32; 4]| r[0] >= row[0] - 0.5 && r[1] >= row[1] - 0.5 && r[0] + r[2] <= row[0] + row[2] + 0.5 && r[1] + r[3] <= row[1] + row[3] + 0.5;
        let name = h.app().query_inventory()?.text_runs.into_iter().find(|run| run.text == label && inside(run.rect))?.rect;
        let chevron = h.accessibility().latest_tree().and_then(|tree| tree.nodes.iter()
            .filter(|(_, n)| n.role() == Role::Button)
            .filter_map(|(_, n)| n.bounds().map(|b| [b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32]))
            .find(|b| inside(*b)));
        Some((name, chevron))
    };
    let chevron_centred = |h: &HeadlessApp, label: &'static str| -> Result<(), String> {
        let (_, row) = library_rows(h, &[label]).pop().ok_or(format!("{label}: no row"))?;
        let (name, chevron) = name_and_chevron(h, label, row).ok_or(format!("{label}: no name in {row:?}"))?;
        let chevron = chevron.ok_or(format!("{label}: no chevron in {row:?}"))?;
        let off_centre = chevron[1] + chevron[3] * 0.5 - (row[1] + row[3] * 0.5);
        if off_centre.abs() > 1.0 || chevron[0] + chevron[2] < row[0] + row[2] * 0.9 || name[0] + name[2] > chevron[0] + 0.5 {
            return Err(format!("{label}: chevron {chevron:?} is not centred at the right edge of {row:?} clear of the name {name:?}"));
        }
        Ok(())
    };
    let near_text = |text: &[[f32; 4]], x: u32, y: u32, grow: f32| {
        let [px, py] = [x as f32 + 0.5, y as f32 + 0.5];
        text.iter().any(|r| px > r[0] - grow && px < r[0] + r[2] + grow && py > r[1] - grow && py < r[1] + r[3] + grow)
    };
    let alpha_profile = |h: &HeadlessApp, area: [f32; 4], cut: f32, text: &[[f32; 4]]| -> Option<(f32, Vec<f32>)> {
        const BINS: usize = 16;
        let ([x0, y0], grid) = luma_grid(h, [area[0], area[1], area[2] * cut, area[3]])?;
        let grid: Vec<Vec<f32>> = (x0..).zip(grid)
            .map(|(x, column)| {
                let (top, bottom, last) = (column.first().copied().unwrap_or_default(), column.last().copied().unwrap_or_default(), column.len().saturating_sub(1).max(1) as f32);
                (y0..).zip(column).enumerate().map(|(i, (y, luma))| {
                    let ground = top + (bottom - top) * (i as f32 / last);
                    if near_text(text, x, y, 1.0) { 0.0 } else { (luma - ground).abs() }
                }).collect()
            })
            .collect();
        let contrast = grid.iter().flatten().copied().fold(0.0, f32::max);
        let inked: Vec<usize> = (0..grid.first()?.len()).filter(|&y| grid.iter().any(|column| column[y] >= 40.0)).collect();
        if contrast < 40.0 || grid.len() < BINS {
            return None;
        }
        let tall = (inked.last()? - inked.first()? + 1) as f32;
        let columns: Vec<f32> = grid.iter().map(|column| column.iter().map(|ink| (ink - 6.0).max(0.0)).sum::<f32>() / contrast / tall).collect();
        let bins: Vec<f32> = (0..BINS).map(|bin| {
            let span = &columns[bin * columns.len() / BINS..(bin + 1) * columns.len() / BINS];
            span.iter().sum::<f32>() / span.len() as f32
        }).collect();
        let peak = bins.iter().copied().fold(0.0, f32::max);
        Some((peak, bins.into_iter().map(|bin| bin / peak).collect()))
    };
    let row_profile = |h: &HeadlessApp, label: &'static str| -> Result<(f32, f32, Vec<f32>), String> {
        let (_, row) = library_rows(h, &[label]).pop().ok_or(format!("{label}: no row"))?;
        let view = settings_view(h).ok_or("Brushes closed")?;
        let pad_x = drawer_theme(&view).metrics.drawer.padding;
        let pad_y = (pad_x * 0.5).round().clamp(4.0, 8.0);
        let preview = [row[0] + pad_x, row[1] + pad_y, row[2] - 2.0 * pad_x, row[3] - 2.0 * pad_y];
        let (name, chevron) = name_and_chevron(h, label, row).ok_or(format!("{label}: no name in {row:?}"))?;
        let cut = (chevron.map_or(name[0], |c| c[0]).min(name[0]) - 48.0 - preview[0]) / preview[2];
        let (peak, bins) = alpha_profile(h, preview, cut, &[]).ok_or(format!("{label}: no stroke in {preview:?}"))?;
        Ok((cut, peak, bins))
    };
    let strip_text = |h: &HeadlessApp, view: &layer_ui::BrushSettingsView, theme: &layer_ui_kit::CapyTheme, pad: [f32; 4]| -> Result<Vec<[f32; 4]>, String> {
        let caption = theme.metrics.typography.caption;
        let width = |text: &str| ctk::with_shared_measurer(|m| m.measure(ctk_scene::TextMeasureRequest::new(text, caption.into())).width.ceil());
        let runs = h.app().query_inventory().ok_or("no inventory")?.text_runs;
        let inside = |r: [f32; 4]| r[0] >= pad[0] - 0.5 && r[1] >= pad[1] - 0.5 && r[0] + r[2] <= pad[0] + pad[2] + 0.5 && r[1] + r[3] <= pad[1] + pad[3] + 0.5;
        let ink = |text: &str| runs.iter().find(|run| run.text == text && inside(run.rect))
            .map(|run| [run.rect[0], run.rect[1], width(text).min(run.rect[2]), run.rect[3]])
            .ok_or(format!("no {text:?} in the strip {pad:?}"));
        let bar = view.edit_last_stroke.as_ref().ok_or("no Update last stroke checkbox")?;
        let [x, y, w, height] = ink(bar.status.as_deref().unwrap_or(&bar.label))?;
        let check = theme.metrics.histogram_checkbox_size + 6.0;
        Ok(vec![ink(&view.pad_hint)?, [x - check, y, w + check, height]])
    };
    let strip_matches_row = |h: &HeadlessApp, label: &str, row: Option<&(f32, f32, Vec<f32>)>| -> Result<(), String> {
        use layer_ui_kit::components::header::overlays::FloatingPanel;
        let view = settings_view(h).filter(|v| v.page == LibraryPage::Brush).ok_or("Brush Settings is not open")?;
        let theme = drawer_theme(&view);
        let pad = FloatingPanel::<(), ()>::pad_rect(&theme, layer_ui_kit::bounds_to_rect(view.bounds));
        let text = strip_text(h, &view, &theme, [pad.x, pad.y, pad.width, pad.height])?;
        let corner = theme.metrics.form.pad_radius.max(3.0);
        let area = [pad.x + corner, pad.y + 3.0, pad.width - 2.0 * corner, pad.height - 6.0];
        let ([x0, y0], grid) = ink_grid(h, area).ok_or("no readback")?;
        let touching: Vec<[u32; 2]> = (x0..).zip(&grid)
            .flat_map(|(x, column)| (y0..).zip(column).filter(|&(y, ink)| *ink >= 40.0 && near_text(&text, x, y, 1.0) && !near_text(&text, x, y, 0.0)).map(move |(y, _)| [x, y]).collect::<Vec<_>>())
            .collect();
        if !touching.is_empty() {
            return Err(format!("{label}: the stroke touches the strip text {text:?} at {:?}", &touching[..touching.len().min(6)]));
        }
        let spread: Vec<f32> = (x0..).zip(&grid)
            .map(|(x, column)| (y0..).zip(column).filter(|&(y, _)| !near_text(&text, x, y, 1.0)).map(|(_, ink)| *ink).fold(0.0, f32::max))
            .collect();
        let inked: Vec<usize> = (0..spread.len()).filter(|&x| spread[x] >= 40.0).collect();
        let (Some(&first), Some(&last)) = (inked.first(), inked.last()) else { return Err(format!("{label}: no stroke in the strip {area:?}")) };
        if first as f32 > area[2] * 0.2 || (last as f32) < area[2] * 0.8 {
            return Err(format!("{label}: the stroke covers x {}..{}, not the strip {area:?}", x0 + first as u32, x0 + last as u32));
        }
        let breaks: Vec<u32> = (first..=last).filter(|&x| spread[x] < 12.0).map(|x| x0 + x as u32).collect();
        if !breaks.is_empty() {
            return Err(format!("{label}: the stroke breaks at x {breaks:?}"));
        }
        let Some((cut, row_peak, row_bins)) = row else { return Ok(()) };
        let (peak, bins) = alpha_profile(h, area, *cut, &text).ok_or(format!("{label}: no stroke in the strip {area:?}"))?;
        let apart = bins.iter().zip(row_bins).map(|(a, b)| (a - b).abs()).sum::<f32>() / bins.len() as f32;
        if apart > 0.12 || !(0.67..1.5).contains(&(peak / row_peak)) {
            return Err(format!("{label}: strip profile {bins:.2?} (peak {peak:.3}) differs from the row's {row_bins:.2?} (peak {row_peak:.3}) by {apart:.3}"));
        }
        Ok(())
    };
    let check_strip = |h: &HeadlessApp, what: &str, label: &str, row: Option<&(f32, f32, Vec<f32>)>| {
        let mut outcome = Err(String::from("not checked"));
        let passed = h.wait_until(timeout, || {
            h.advance_ms(20);
            h.sync_shell();
            outcome = strip_matches_row(h, label, row);
            outcome.is_ok()
        });
        assert!(passed, "{what}: {outcome:?}");
    };
    let check_chevron = |h: &HeadlessApp, what: &str| {
        let mut outcome = Err(String::from("not checked"));
        let passed = h.wait_until(timeout, || {
            h.advance_ms(20);
            h.sync_shell();
            outcome = chevron_centred(h, "G-Pen");
            outcome.is_ok()
        });
        assert!(passed, "{what}: {outcome:?}");
    };

    let settle_swatches = |h: &HeadlessApp, app_ms: u64| {
        for _ in 0..app_ms / 20 {
            h.advance_ms(20);
            h.sync_shell();
        }
        h.wait_settled(timeout).unwrap();
    };

    for theme in [Theme::Light, Theme::Dark] {
        let tag = match theme { Theme::Light => "light", Theme::Dark => "dark" };
        let dir = unique_workspaces_dir(&format!("m1-drawer-layout-{tag}"));
        let roots = layer_ui_owner::StorageRoots::within(&dir);
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_workspaces_dir(roots.workspaces())
                .with_storage_roots(roots.clone()),
        )
        .expect("launch headless app");
        headless.open_new_drawing_from_gallery(Duration::from_secs(30)).expect("ready");
        let app = headless.app();
        assert!(headless.wait_until(timeout, || {
            headless.advance_frame();
            app.query_owner().is_ok_and(|q| q.workspace_ready && !q.workspace_busy)
        }));
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        let snap = || app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        assert!(headless.wait_until(timeout, || {
            headless.advance_frame();
            snap().settings.theme == theme
        }));
        let strip_case = |preset: DefaultBrushPreset, label: &'static str, place: &str, matches_row: bool| {
            let id = preset as u32;
            app.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::ShowInLibrary { id } }).unwrap();
            headless.wait_settled(timeout).unwrap();
            let mut row = Err(String::from("not checked"));
            assert!(headless.wait_until(timeout, || {
                headless.advance_ms(20);
                headless.sync_shell();
                row = row_profile(&headless, label);
                row.is_ok()
            }), "{tag}: {label} row in the {place}: {row:?}");
            let row = row.unwrap();
            app.dispatch(UiAction::SelectBrush { id }).unwrap();
            settle_swatches(&headless, 250);
            for visit in ["opened", "reopened"] {
                app.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenBrush { id } }).unwrap();
                check_strip(&headless, &format!("{tag}: Brush Settings strip for {label} {visit} in the {place}"), label, matches_row.then_some(&row));
                settle_swatches(&headless, 250);
                if let Some(dir) = &shots {
                    write_window_png(&headless, &dir.join(format!("settings-{place}-{}-{visit}-{tag}.png", label.to_lowercase().replace(' ', "-"))));
                }
                app.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::BackToLibrary }).unwrap();
                headless.wait_settled(timeout).unwrap();
            }
            row
        };

        let brushset_path = dir.join("studio-procreate.brushset");
        write_test_procreate_brushset(&brushset_path);
        drop_files_on_canvas(&headless, vec![brushset_path]);
        let imported_ids = wait_for_dropped_brush_import(
            &headless,
            timeout,
            &format!("{tag}: Procreate brushset import"),
            &[],
            &["Oil Wash", "Bristle Dry"],
        );
        check_rows(&headless, &format!("{tag}: imported Procreate set"), &|h| library_rows(h, &["Oil Wash", "Bristle Dry"]), 2);
        settle_swatches(&headless, 150);
        if let Some(dir) = &shots {
            write_window_png(&headless, &dir.join(format!("procreate-set-{tag}.png")));
        }
        let bristle = row_profile(&headless, "Bristle Dry").unwrap_or_else(|error| panic!("{tag}: {error}"));
        let bristle_id = imported_ids[1];
        app.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenBrush { id: bristle_id } }).unwrap();
        check_strip(&headless, &format!("{tag}: Brush Settings strip for an imported Procreate brush"), "Bristle Dry", Some(&bristle));
        settle_swatches(&headless, 150);
        if let Some(dir) = &shots {
            write_window_png(&headless, &dir.join(format!("settings-procreate-{tag}.png")));
        }
        app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
        app.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 }).unwrap();
        headless.wait_settled(timeout).unwrap();

        {
            let mut layout = WorkspacePreset::Painter.layout(snap().settings.platform);
            layout.header.size = HeaderSize::Small;
            app.dispatch(UiAction::RestoreWorkspace {
                workspace: Box::new(WorkspaceState { layout, ..Default::default() }),
            })
            .unwrap();
            headless.wait_settled(timeout).unwrap();
            let brush_pt = rect_center(
                app.target_rect(TargetQuery::HeaderTool(ToolbarControl::Command { command: CommandId::DrawingBrush }))
                    .expect("Painter header DrawingBrush button"),
            );
            headless.pointer_click(brush_pt);
            headless.wait_settled(timeout).unwrap();
            if app.target_rect(TargetQuery::Drawer).is_none() {
                headless.pointer_click(brush_pt);
            }
            let expected_width = DrawerScale::from_tile_height(36.0).brush_drawer_width();
            assert!(headless.wait_until(timeout, || {
                headless.advance_frame();
                headless.sync_shell();
                app.target_rect(TargetQuery::Drawer).is_some_and(|r| (r[2] - expected_width).abs() < 2.0)
                    && snap().brush_settings.as_deref().is_some_and(|v| v.page == LibraryPage::Library && v.library.is_some())
            }), "{tag}/Small: anchored brush drawer width did not reach {expected_width}");
            check_rows(&headless, &format!("{tag}: library in the small drawer"), &|h| library_rows(h, &INKING), 3);
            check_chevron(&headless, &format!("{tag}: G-Pen row in the small drawer"));
            settle_swatches(&headless, 250);
            if let Some(dir) = &shots {
                write_window_png(&headless, &dir.join(format!("library-small-{tag}.png")));
            }
            strip_case(DefaultBrushPreset::WatercolorWash, "Round Watercolor", "small-drawer", false);
            strip_case(DefaultBrushPreset::GPen, "G-Pen", "small-drawer", true);
            headless.pointer_click(brush_pt);
            headless.wait_settled(timeout).unwrap();
        }

        {
            let mut layout = WorkspacePreset::Painter.layout(snap().settings.platform);
            let panel_id = layout
                .add_toolbar(None, "Brush", &[ToolbarControl::Command { command: CommandId::DrawingBrush }])
                .unwrap();
            layout.set_tile_style(panel_id, TileStyle::Large, [1400., 900.]).unwrap();
            app.dispatch(UiAction::RestoreWorkspace {
                workspace: Box::new(WorkspaceState { layout, ..Default::default() }),
            })
            .unwrap();
            headless.wait_settled(timeout).unwrap();
            let mut tile_rect = None;
            assert!(headless.wait_until(timeout, || {
                headless.advance_frame();
                headless.sync_shell();
                tile_rect = headless.accessibility().latest_tree().and_then(|tree| {
                    tree.nodes.iter().find_map(|(_, n)| {
                        let b = n.bounds()?;
                        let (w, h) = ((b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32);
                        (n.role() == Role::Button && (w - 72.0).abs() < 4.0 && (h - 72.0).abs() < 4.0)
                            .then_some([b.x0 as f32, b.y0 as f32, w, h])
                    })
                });
                tile_rect.is_some()
            }), "{tag}/Large: 72 px toolbar brush button not found");
            let click_pt = rect_center(tile_rect.unwrap());
            headless.pointer_click(click_pt);
            headless.wait_settled(timeout).unwrap();
            if app.target_rect(TargetQuery::Drawer).is_none() {
                headless.pointer_click(click_pt);
            }
            let expected_width = DrawerScale::from_tile_height(72.0).brush_drawer_width();
            assert!(headless.wait_until(timeout, || {
                headless.advance_frame();
                headless.sync_shell();
                app.target_rect(TargetQuery::Drawer).is_some_and(|r| (r[2] - expected_width).abs() < 2.0)
                    && snap().brush_settings.as_deref().is_some_and(|v| v.page == LibraryPage::Library && v.library.is_some())
            }), "{tag}/Large: anchored brush drawer width did not reach {expected_width}");
            check_rows(&headless, &format!("{tag}: library in the large drawer"), &|h| library_rows(h, &INKING), 3);
            check_chevron(&headless, &format!("{tag}: G-Pen row in the large drawer"));
            settle_swatches(&headless, 250);
            if let Some(dir) = &shots {
                write_window_png(&headless, &dir.join(format!("library-large-{tag}.png")));
            }
            strip_case(DefaultBrushPreset::WatercolorWash, "Round Watercolor", "large-drawer", false);
            strip_case(DefaultBrushPreset::GPen, "G-Pen", "large-drawer", true);
            headless.pointer_click(click_pt);
            headless.wait_settled(timeout).unwrap();
        }

        let layout = WorkspacePreset::Painter.layout(snap().settings.platform);
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState { layout, ..Default::default() }),
        })
        .unwrap();
        headless.wait_settled(timeout).unwrap();
        let spot = [700.0f32, 450.0f32];
        let grab = BubbleGrab::Variant { variant: ToolVariant::BrushGroup { group: ToolGroup::Pastel } };
        for phase in [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up] {
            app.dispatch(UiAction::Bubble {
                action: BubbleAction::Drag { grab, phase, position: spot, viewport: [1400., 900.], velocity: None, drop_under: layer_ui::DropSurface::Canvas },
            })
            .unwrap();
        }
        assert!(headless.wait_until(timeout, || {
            headless.advance_frame();
            headless.sync_shell();
            !snap().bubbles.is_empty()
        }), "{tag}: medium brush bubble did not appear");
        let bubble_id = snap().bubbles[0].view.id;
        app.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: bubble_id, position: [0.; 2] } }).unwrap();
        assert!(headless.wait_until(timeout, || {
            headless.advance_frame();
            headless.sync_shell();
            snap().bubbles.iter().any(|b| b.view.id == bubble_id && !b.view.chooser.is_empty())
        }), "{tag}: brush chooser bubble did not open");
        let mut chooser = Vec::new();
        assert!(headless.wait_until(timeout, || {
            headless.advance_ms(20);
            headless.sync_shell();
            let s = snap();
            let (Some(bubble), Some(place)) = (s.bubbles.iter().find(|b| b.view.id == bubble_id), s.bubble_placements.iter().find(|p| p.id == bubble_id)) else { return false };
            chooser = bubble.view.chooser.iter().filter(|item| item.preview.is_some()).map(|item| {
                let ([cx, cy], [w, h]) = ([place.center[0] + item.center[0], place.center[1] + item.center[1]], item.size());
                let ink = ink_columns(&headless, [cx - w * 0.38, cy - h * 0.5 + 3.0, w * 0.76, 18.0], [f32::MAX; 2]);
                (ink.last().zip(ink.first()).map_or(0.0, |(last, first)| (last - first) as f32), w * 0.76)
            }).collect();
            chooser.iter().all(|&(span, _)| span > 0.0) && chooser.iter().any(|&(span, width)| span >= width * 0.6)
        }), "{tag}: chooser swatches do not span their pills: {chooser:?}");
        settle_swatches(&headless, 350);
        if let Some(dir) = &shots {
            write_window_png(&headless, &dir.join(format!("chooser-{tag}.png")));
        }

        app.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 }).unwrap();
        let mut widths = Vec::new();
        for (extent, name) in [(1.0, "narrowest"), (layer_ui::COLUMN_MAX_WIDTH, "widest")] {
            let mut layout = WorkspacePreset::Illustrator.layout(snap().settings.platform);
            let band = layout.bands.iter_mut().find(|band| docked_panels(&band.root).contains(&Panel::Brushes)).expect("Illustrator docks the Tool Set");
            band.extent = extent;
            for panel in docked_panels(&band.root.clone()).into_iter().filter(|panel| *panel != Panel::Brushes) {
                layout.set_panel_visible(panel, false).unwrap();
            }
            app.dispatch(UiAction::RestoreWorkspace {
                workspace: Box::new(WorkspaceState { layout, ..Default::default() }),
            })
            .unwrap();
            headless.wait_settled(timeout).unwrap();
            check_rows(&headless, &format!("{tag}: docked Tool Set at its {name} width"), &|h| docked_rows(h, &INKING), 3);
            widths.push(docked_rows(&headless, &INKING)[0].1[2]);
            settle_swatches(&headless, 250);
            if let Some(dir) = &shots {
                write_window_png(&headless, &dir.join(format!("toolset-{name}-{tag}.png")));
            }
        }
        assert!(widths[0] < 200.0 && widths[1] > 500.0, "{tag}: docked Tool Set rows were {widths:?} wide");

        let layout = WorkspacePreset::Painter.layout(snap().settings.platform);
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState { layout, ..Default::default() }),
        })
        .unwrap();
        headless.resize([320, 760], 1.0, true);
        headless.wait_settled(timeout).unwrap();
        app.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 }).unwrap();
        app.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenLibrary }).unwrap();
        assert!(headless.wait_until(timeout, || {
            headless.advance_frame();
            headless.sync_shell();
            snap().brush_settings.as_deref().is_some_and(|v| {
                v.page == LibraryPage::Library && v.phone && v.bounds.width <= 324.0 && v.library.is_some()
            })
        }), "{tag}: the 320 px brush library did not open as a phone sheet: {:?}", snap().brush_settings.as_deref().map(|v| (v.page, v.phone, v.bounds)));
        check_rows(&headless, &format!("{tag}: library in a 320 px window"), &|h| library_rows(h, &INKING[..2]), 2);
        check_chevron(&headless, &format!("{tag}: G-Pen row in a 320 px window"));
        settle_swatches(&headless, 200);
        if let Some(dir) = &shots {
            write_window_png(&headless, &dir.join(format!("library-narrow-{tag}.png")));
        }
        headless.resize([400, 760], 1.0, true);
        headless.wait_settled(timeout).unwrap();
        strip_case(DefaultBrushPreset::GPen, "G-Pen", "400px-english", false);
        for language in [UiLanguage::German, UiLanguage::French, UiLanguage::Russian] {
            let choice = UiLanguage::ALL.iter().position(|shipped| *shipped == language).unwrap() as u32 + 1;
            app.dispatch(UiAction::Preferences { action: PreferenceAction::Edit { id: PreferenceId::Language, value: PreferenceValue::Choice(choice) } }).unwrap();
            assert!(headless.wait_until(timeout, || {
                headless.advance_frame();
                headless.sync_shell();
                snap().settings.localization.language() == language
            }), "{tag}: the UI did not switch to {language:?}");
            app.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenBrush { id: DefaultBrushPreset::GPen as u32 } }).unwrap();
            check_strip(&headless, &format!("{tag}: Brush Settings strip for G-Pen in {language:?} in a 400 px window"), "G-Pen", None);
            settle_swatches(&headless, 250);
            if let Some(dir) = &shots {
                write_window_png(&headless, &dir.join(format!("settings-400px-{language:?}-g-pen-{tag}.png").to_lowercase()));
            }
            app.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::BackToLibrary }).unwrap();
            headless.wait_settled(timeout).unwrap();
        }
        headless.close();
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn sketch_mouse_pullout_bubble_follows_every_frame_and_glides_on_release() {
    use ctk_headless::InputPhase;
    use layer_ui::{CommandId as C, ToolbarControl as T};
    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1600, 1000])).unwrap();
    let timeout = Duration::from_secs(10);
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let layout = layer_ui::WorkspacePreset::Painter.layout(snapshot(&headless).settings.platform);
    app.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(layer_ui::WorkspaceState { layout, ..Default::default() }) }).unwrap();
    headless.wait_settled(timeout).unwrap();
    let brush = rect_center(app.target_rect(TargetQuery::HeaderTool(T::Command { command: C::DrawingBrush })).unwrap());
    let area = headless.wait_settled(timeout).unwrap().work_area_logical;
    let spawn = [(area[0] + area[2] * 0.35) as f32, (area[1] + area[3] * 0.35) as f32];

    contact(&headless, true, InputPhase::Down, brush);
    contact(&headless, true, InputPhase::Move, [brush[0], brush[1] + 20.]);
    contact(&headless, true, InputPhase::Move, spawn);
    assert!(headless.wait_until(timeout, || {
        headless.advance_frame();
        headless.sync_shell();
        !snapshot(&headless).bubbles.is_empty()
    }), "bubble should appear");
    let id = snapshot(&headless).bubbles[0].view.id;
    assert!(headless.wait_until(timeout, || {
        headless.advance_frame();
        headless.sync_shell();
        app.target_rect(TargetQuery::Bubble(id)).is_some()
    }), "bubble should be presented");

    headless.presentation().set_mode(PresentationMode::Manual);
    headless.sync_shell();
    app.sync_ui();
    let presentation = headless.presentation();
    let awaiting_vblank = || {
        presentation.main_frame_callback_pending()
            && app.shared.composed_chrome.latest().is_some_and(|frame| {
                frame.revision == app.ui_presents()
                    && frame.feedback != 0
                    && presentation.committed_main_feedback() >= frame.feedback
            })
    };
    assert!(headless.wait_until(timeout, || awaiting_vblank() || app.ui_settled()), "the frame in flight when presentation turned manual never finished");
    let wait_step = |before: u64, main_before: u64| {
        let tick = || {
            if awaiting_vblank() {
                headless.tick_vblank_at(headless.controller().clock().now_ns());
            }
        };
        assert!(
            layer_ui_driver::wait::wait_until(timeout, &tick, || app.ui_presents() > before && presentation.main_presents() > main_before),
            "Timed out waiting for distinct UI & composed present > ({before}, {main_before})"
        );
        app.sync_ui();
    };
    let mut centers = Vec::new();
    for step in 1..=8 {
        let p = [spawn[0] + step as f32 * 25., spawn[1] + step as f32 * 12.];
        let before = app.ui_presents();
        let main_before = presentation.main_presents();
        headless.advance_frame();
        headless.pointer_move(p);
        headless.sync_shell();
        app.sync_ui();
        wait_step(before, main_before);
        let c = rect_center(app.target_rect(TargetQuery::Bubble(id)).unwrap());
        assert!((c[0] - p[0]).hypot(c[1] - p[1]) < 1.0, "step {step} bubble={c:?} must follow ptr={p:?}");
        centers.push((p, c));
    }
    let last_ptr = centers.last().unwrap().0;
    let before = app.ui_presents();
    let main_before = presentation.main_presents();
    headless.advance_frame();
    headless.inject(HeadlessEvent::PointerButton { button: ctk_headless::MouseButton::Primary, pressed: false });
    headless.sync_shell();
    app.sync_ui();
    wait_step(before, main_before);
    let mut glide_pos = rect_center(app.target_rect(TargetQuery::Bubble(id)).unwrap());
    let mut glide_frames = 0usize;
    for _ in 0..8 {
        let before = app.ui_presents();
        let main_before = presentation.main_presents();
        headless.advance_frame();
        wait_step(before, main_before);
        let next = rect_center(app.target_rect(TargetQuery::Bubble(id)).unwrap());
        if (next[0] - glide_pos[0]).hypot(next[1] - glide_pos[1]) > 0.5 {
            glide_frames += 1;
        }
        glide_pos = next;
    }
    headless.close();
    assert!(
        centers.windows(2).all(|w| (w[1].1[0] - w[0].1[0]).hypot(w[1].1[1] - w[0].1[1]) > 1.0),
        "bubble froze after appearing: {centers:?}"
    );
    assert!(glide_frames >= 2 && glide_pos[0] > last_ptr[0] + 5.0, "bubble must glide past release: last_ptr={last_ptr:?} glide_pos={glide_pos:?} frames={glide_frames}");
}

#[test]
fn paint_left_column_widen_is_monotonic_without_oscillation() {
    use ctk_headless::InputPhase;
    for scale in [1.0, 1.25] {
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default().with_initial_size([1280, 800]).with_scale(scale),
        ).unwrap();
        let timeout = Duration::from_secs(10);
        headless.wait_ready(Duration::from_secs(30)).unwrap();
        let app = headless.app();
        headless.wait_settled(timeout).unwrap();
        let snap = snapshot(&headless);
        let resolved = snap.layout_input.resolve([1280., 800.]);
        let color_group = resolved.groups.iter().find(|g| g.panels.contains(&Panel::Color)).unwrap();
        let divider = resolved.dividers.iter().find(|d| d.band && (d.bounds.x - (color_group.bounds.x + color_group.bounds.width)).abs() <= 2.0).unwrap();
        let start = [divider.bounds.x + divider.bounds.width * 0.5, color_group.bounds.y + color_group.bounds.height * 0.5];
        contact(&headless, true, InputPhase::Down, start);
        let mut prev_brushes = app.target_rect(TargetQuery::BrushesList).unwrap()[2];
        let mut prev_wheel = app.target_rect(TargetQuery::ColorWheel).unwrap()[2];
        let initial_brushes = prev_brushes;
        for step in 1..=45 {
            let x = start[0] + step as f32 * 1.37;
            let before = app.ui_presents();
            headless.advance_frame();
            headless.pointer_move([x, start[1]]);
            headless.sync_shell();
            headless.wait_ui_present(before, timeout).unwrap();
            app.sync_ui();
            let brushes = app.target_rect(TargetQuery::BrushesList).unwrap()[2];
            let wheel = app.target_rect(TargetQuery::ColorWheel).unwrap()[2];
            assert!(brushes + 0.001 >= prev_brushes, "scale={scale} step={step}: brushes width oscillated {prev_brushes} -> {brushes}");
            assert!(wheel + 0.001 >= prev_wheel, "scale={scale} step={step}: wheel width oscillated {prev_wheel} -> {wheel}");
            prev_brushes = brushes;
            prev_wheel = wheel;
        }
        contact(&headless, true, InputPhase::Up, [start[0] + 45.0 * 1.37, start[1]]);
        headless.close();
        assert!(prev_brushes > initial_brushes + 50.0, "scale={scale}: column must actually widen ({initial_brushes} -> {prev_brushes})");
    }
}

#[test]
fn color_mixing_bar_side_panel_and_editor_journey() {
    use accesskit::Toggled;
    use layer_core::DefaultBrushPreset;
    use layer_ui::{BrushSettingsAction, BrushSettingsSection, ToolOption, ToolPanelRow};

    let shots = std::env::var_os("CAPY_MIXING_BAR_SHOTS").map(std::path::PathBuf::from);
    if let Some(dir) = &shots {
        std::fs::create_dir_all(dir).unwrap();
    }
    let labels = ["Pigment (Kubelka–Munk)", "Oklab", "Linear light", "Gamma-encoded RGB"];
    let reset_tip = "Default: Pigment (Kubelka–Munk). Click to reset.";

    for theme in [Theme::Light, Theme::Dark] {
        let dir = unique_workspaces_dir(&format!("pigment-bar-{theme:?}"));
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1440, 960])
                .with_workspaces_dir(dir.clone()),
        )
        .expect("launch headless app");
        headless.wait_ready(Duration::from_secs(30)).expect("ready");
        let app = headless.app();
        let snap = || app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            snap().settings.theme == theme
        }));

        app.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WetRound as u32 }).unwrap();
        let find_node = |role: Role, label: &str, inside: Option<layer_ui::Bounds>| -> Option<([f32; 4], Option<Toggled>)> {
            let tree = headless.accessibility().latest_tree()?;
            tree.nodes.into_iter().find_map(|(_, node)| {
                if node.role() != role || node.label() != Some(label) {
                    return None;
                }
                let b = node.bounds()?;
                let rect = [b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32];
                if let Some(bounds) = inside {
                    let cx = rect[0] + rect[2] * 0.5;
                    let cy = rect[1] + rect[3] * 0.5;
                    if cx < bounds.x || cx > bounds.x + bounds.width || cy < bounds.y || cy > bounds.y + bounds.height {
                        return None;
                    }
                }
                Some((rect, node.toggled()))
            })
        };
        let tooltip = || {
            headless.accessibility().latest_tree()
                .and_then(|tree| tree.nodes.into_iter().find(|(_, node)| node.role() == Role::Tooltip))
                .and_then(|(_, node)| node.label().map(str::to_owned))
        };
        let click_rect = |rect: [f32; 4]| {
            let center = rect_center(rect);
            headless.pointer_move(center);
            headless.advance_ms(16);
            headless.pointer_press(ctk_headless::MouseButton::Primary, center);
            headless.advance_ms(16);
            headless.inject(HeadlessEvent::PointerButton {
                button: ctk_headless::MouseButton::Primary,
                pressed: false,
            });
            headless.sync_shell();
        };
        let hover_for_tooltip = |rect: [f32; 4], want: &str| {
            let center = rect_center(rect);
            headless.pointer_move([center[0] - 1.0, center[1]]);
            headless.advance_ms(16);
            headless.pointer_move(center);
            headless.sync_shell();
            assert!(
                headless.wait_until(Duration::from_secs(10), || {
                    headless.advance_ms(60);
                    headless.sync_shell();
                    app.tooltip_popup_mapped() && tooltip().as_deref() == Some(want)
                }),
                "{theme:?}: expected tooltip {want:?}, got {:?}",
                tooltip()
            );
        };

        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            headless.sync_shell();
            labels.iter().all(|label| find_node(Role::RadioButton, label, None).is_some())
        }), "{theme:?}: side panel mixing bar did not appear");
        let tool_panel = snap().layout_input.resolve([1440.0, 960.0]).groups.into_iter()
            .find(|g| g.panels.contains(&Panel::ToolSettings)).expect("ToolSettings panel").bounds;
        let tool_center = [tool_panel.x + tool_panel.width * 0.5, tool_panel.y + tool_panel.height * 0.5];
        for _ in 0..8 {
            headless.scroll(tool_center, [0.0, 80.0]);
            headless.advance_ms(16);
        }
        headless.wait_settled(Duration::from_secs(10)).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            headless.sync_shell();
            find_node(Role::RadioButton, labels[0], None).is_some_and(|(r, _)| r[3] >= 24.0)
        }), "{theme:?}: scrolled mixing bar buttons did not reach full height");
        assert_eq!(find_node(Role::RadioButton, labels[0], None).unwrap().1, Some(Toggled::True));
        for &other in &labels[1..] {
            assert_eq!(find_node(Role::RadioButton, other, None).unwrap().1, Some(Toggled::False));
        }

        let classic_rect = find_node(Role::RadioButton, labels[3], None).unwrap().0;
        hover_for_tooltip(classic_rect, labels[3]);
        click_rect(classic_rect);
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            headless.sync_shell();
            find_node(Role::RadioButton, labels[3], None).is_some_and(|(_, t)| t == Some(Toggled::True))
                && find_node(Role::Button, reset_tip, None).is_some()
        }), "{theme:?}: clicking Gamma-encoded RGB did not select it and show reset dot");

        let pigment_rect = find_node(Role::RadioButton, labels[0], None).unwrap().0;
        hover_for_tooltip(pigment_rect, labels[0]);
        if let Some(dir) = &shots {
            headless.wait_settled(Duration::from_secs(10)).unwrap();
            write_window_png(&headless, &dir.join(format!("{}-side-panel.png", format!("{theme:?}").to_lowercase())));
        }

        app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        app.dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::Section { section: BrushSettingsSection::Mixing },
        }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            headless.sync_shell();
            snap().brush_settings.as_deref().is_some_and(|v| {
                v.section == BrushSettingsSection::Mixing
                    && v.choice_or_order("color_mixing").is_some_and(|c| {
                        matches!(&c.option, ToolOption::Choice { segmented: true, items, .. } if items.len() == 4 && items[3].selected)
                            && c.changed
                            && c.note.contains("transfer curve")
                    })
            })
        }), "{theme:?}: brush editor Mixing section did not show segmented Gamma-encoded RGB");
        let editor_bounds = snap().brush_settings.as_deref().unwrap().bounds;

        let mut editor_pigment = None;
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            headless.sync_shell();
            editor_pigment = find_node(Role::RadioButton, labels[0], Some(editor_bounds)).map(|(rect, _)| rect);
            editor_pigment.is_some()
        }), "{theme:?}: editor Pigment radio button did not appear in accessibility tree");
        let editor_pigment = editor_pigment.unwrap();
        hover_for_tooltip(editor_pigment, labels[0]);
        if let Some(dir) = &shots {
            headless.wait_settled(Duration::from_secs(10)).unwrap();
            write_window_png(&headless, &dir.join(format!("{}-brush-editor.png", format!("{theme:?}").to_lowercase())));
        }

        let editor_reset = find_node(Role::Button, reset_tip, Some(editor_bounds))
            .expect("editor reset dot").0;
        click_rect(editor_reset);
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            headless.sync_shell();
            let s = snap();
            let editor_ok = s.brush_settings.as_deref().is_some_and(|v| {
                v.choice_or_order("color_mixing").is_some_and(|c| {
                    !c.changed && c.note.contains("real pigment")
                        && matches!(&c.option, ToolOption::Choice { items, .. } if items[0].selected)
                })
            });
            let panel_ok = s.tool_panel.rows.iter().any(|row| matches!(row,
                ToolPanelRow::Segmented { id: "color-mixing", reset: None, items, .. } if items[0].selected));
            editor_ok && panel_ok
        }), "{theme:?}: resetting in brush editor did not restore Pigment");

        headless.close();
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn solid_composed_doc(rgba: [u8; 4]) -> layer_core::Document {
    use layer_core::authored::{Artwork, Occurrence, OccurrenceContent, PaintBase, PaintSource, PortableId};
    use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
    use layer_core::color::SampleDepth;
    let extent = [512, 512];
    let mut builder = SourceBuilder::new(
        extent,
        SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U8,
            profile: Default::default(),
            profile_assumed: false,
        },
        layer_core::ProjectLimits::default().asset_bytes as usize,
    )
    .unwrap();
    let row: Vec<u8> = std::iter::repeat_n(rgba, extent[0] as usize).flatten().collect();
    for _ in 0..extent[1] {
        builder.push_row(&row).unwrap();
    }
    let src = std::sync::Arc::new(builder.finish().unwrap());
    let mut art = Artwork::new(extent).unwrap();
    let paint = art.paint.insert(
        PortableId::random(),
        PaintSource {
            domain: extent,
            raster: Default::default(),
            base: Some(PaintBase::new(src.into())),
            operations: std::sync::Arc::default(),
        },
    ).unwrap();
    let occ = art.occurrences.insert(
        PortableId::random(),
        Occurrence::new(OccurrenceContent::Paint(paint), "Solid"),
    ).unwrap();
    let root = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(root).unwrap().entries = vec![occ];
    layer_core::Document::from_artwork(art).unwrap()
}

fn orange_composed_doc() -> layer_core::Document {
    solid_composed_doc([235, 140, 26, 255])
}

#[test]
fn collapsed_column_open_and_close_composed_glass_stays_continuous_in_light_and_dark() {

    let sample_px = |bgra: &[u8], extent: [u32; 2], x: u32, y: u32| -> [f32; 3] {
        let i = ((y.min(extent[1] - 1) * extent[0] + x.min(extent[0] - 1)) * 4) as usize;
        [bgra[i + 2] as f32, bgra[i + 1] as f32, bgra[i] as f32]
    };
    let sample_rgb = |bgra: &[u8], extent: [u32; 2], cx: u32, cy: u32| -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut count = 0.0f32;
        for y in cy.saturating_sub(2)..=(cy + 2).min(extent[1] - 1) {
            for x in cx.saturating_sub(2)..=(cx + 2).min(extent[0] - 1) {
                let p = sample_px(bgra, extent, x, y);
                for c in 0..3 { sum[c] += p[c]; }
                count += 1.0;
            }
        }
        [sum[0] / count, sum[1] / count, sum[2] / count]
    };
    const INTERIOR_TOL: f32 = 4.0;
    const SEAM_TOL: f32 = 8.0;
    const ROUTE_EDGE_TOL: f32 = 10.0;
    let max_delta = |a: [f32; 3], b: [f32; 3]| -> f32 {
        (a[0] - b[0]).abs().max((a[1] - b[1]).abs()).max((a[2] - b[2]).abs())
    };
    let collect_aa_edges = |bgra: &[u8], extent: [u32; 2], xs: std::ops::RangeInclusive<u32>, ys: std::ops::RangeInclusive<u32>, bg: [f32; 3], fg: [f32; 3]| -> Vec<(u32, u32, [f32; 3])> {
        let mut out = Vec::new();
        for y in ys {
            if y >= extent[1] { continue; }
            for x in xs.clone() {
                if x >= extent[0] { continue; }
                let p = sample_px(bgra, extent, x, y);
                if max_delta(p, bg) <= 15.0 || max_delta(p, fg) <= 15.0 { continue; }
                let near_bg = [(x.saturating_sub(1), y), (x + 1, y), (x, y.saturating_sub(1)), (x, y + 1)]
                    .into_iter()
                    .any(|(nx, ny)| nx < extent[0] && ny < extent[1] && max_delta(sample_px(bgra, extent, nx, ny), bg) <= 60.0);
                if near_bg { out.push((x, y, p)); }
            }
        }
        out
    };
    let find_bottom_mask_edge = |bgra: &[u8], extent: [u32; 2], x: u32, y_min: u32, y_max: u32, bg: [f32; 3], fg: [f32; 3]| -> Option<(u32, [f32; 3])> {
        let hi = y_max.min(extent[1].saturating_sub(2));
        for y in y_min.max(4)..=hi {
            let inside = sample_px(bgra, extent, x, y - 4);
            if max_delta(inside, fg) > SEAM_TOL { continue; }
            let outside = sample_px(bgra, extent, x, y + 1);
            if max_delta(outside, bg) > 60.0 { continue; }
            let p = sample_px(bgra, extent, x, y);
            if max_delta(p, bg) > 15.0 && max_delta(p, fg) > 15.0 {
                return Some((y, p));
            }
        }
        None
    };

    for theme in [Theme::Light, Theme::Dark] {
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_refresh_hz(60.)
                .with_presentation_mode(PresentationMode::Manual),
        )
        .unwrap();
        let timeout = Duration::from_secs(30);
        headless.wait_ready(timeout).unwrap();
        let app = headless.app();
        let step_vblank = |wait_present: bool| {
            let prev = headless.canvas().presents();
            headless.advance_ms(17);
            headless.tick_vblank_at(headless.controller().clock().now_ns());
            headless.sync_shell();
            app.sync_ui();
            let cap = if wait_present { 40 } else { 15 };
            let _ = layer_ui_driver::wait::wait_until(
                Duration::from_millis(cap),
                &|| {},
                || headless.canvas().presents() != prev,
            );
            app.sync_ui();
        };

        app.open_project(orange_composed_doc()).unwrap();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        for _ in 0..5 {
            app.dispatch(UiAction::Invoke { command: CommandId::ZoomIn }).unwrap();
        }
        let layout = snapshot(&headless).layout.workspace.layout.clone();
        let column = layout.column_for_group(layout.panel_group(Panel::Layers).unwrap()).unwrap();
        for action in [
            layer_ui::CustomizationAction::SetColumnDrawers { column, drawers: false },
            layer_ui::CustomizationAction::SetColumnCollapsed { group: column, collapsed: true },
        ] {
            app.dispatch(UiAction::Customize { action }).unwrap();
        }
        for _ in 0..45 {
            step_vblank(false);
        }
        assert_eq!(snapshot(&headless).settings.settings.transparency, layer_ui::Transparency::Medium);
        let resolved_closed = snapshot(&headless).layout_input.resolve([1400., 900.]);
        let collapsed = resolved_closed.collapsed.iter().find(|c| c.id == column).expect("collapsed column");
        let tiles: Vec<Panel> = collapsed.groups.iter().flat_map(|g| g.icons.iter().map(|i| i.panel)).collect();
        assert!(!tiles.is_empty(), "{theme:?}: collapsed column must expose tiles");
        let toolbar = resolved_closed
            .groups
            .iter()
            .find(|g| g.bounds.y < 100. && g.bounds.height < 60. && g.bounds.width > 200.)
            .expect("top toolbar");
        let tb_pt = [(toolbar.bounds.x + 24.0).round() as u32, (toolbar.bounds.y + 3.0).round() as u32];
        let rail_x = (collapsed.bounds.x + collapsed.bounds.width * 0.5).round() as u32;
        let rail_pt = [rail_x, (collapsed.bounds.y + collapsed.bounds.height - 6.0).round() as u32];
        let (base_ext, base_bgra) = headless.readback_composed_bgra8().unwrap();
        let base_tb = sample_rgb(&base_bgra, base_ext, tb_pt[0], tb_pt[1]);
        let base_rail = sample_rgb(&base_bgra, base_ext, rail_pt[0], rail_pt[1]);
        let raw_orange = [235.0, 140.0, 26.0];
        assert!(
            max_delta(base_tb, raw_orange) > 40.0 && max_delta(base_rail, raw_orange) > 40.0,
            "{theme:?}: resting glass must cover orange canvas: tb={base_tb:?} rail={base_rail:?}"
        );
        assert!(
            max_delta(base_tb, base_rail) <= SEAM_TOL,
            "{theme:?}: toolbar glass {base_tb:?} and rail glass {base_rail:?} must match over uniform orange"
        );

        let tb_edges = collect_aa_edges(
            &base_bgra, base_ext,
            (toolbar.bounds.x.round() as u32).saturating_sub(2)..=(toolbar.bounds.x + 12.0).round() as u32,
            (toolbar.bounds.y.round() as u32).saturating_sub(2)..=(toolbar.bounds.y + 12.0).round() as u32,
            raw_orange, base_tb,
        );
        assert!(!tb_edges.is_empty(), "{theme:?}: expected half-covered AA corner pixels on resting toolbar");
        let rail_edges = collect_aa_edges(
            &base_bgra, base_ext,
            (collapsed.bounds.x + collapsed.bounds.width - 12.0).round() as u32..=(collapsed.bounds.x + collapsed.bounds.width + 2.0).round() as u32,
            (collapsed.bounds.y + collapsed.bounds.height - 12.0).round() as u32..=(collapsed.bounds.y + collapsed.bounds.height + 2.0).round() as u32,
            raw_orange, base_rail,
        );
        assert!(!rail_edges.is_empty(), "{theme:?}: expected half-covered AA corner pixels on resting rail");

        let check_interiors_and_edges = |phase: &str, tile: Panel, frames: &[(u64, [u32; 2], Vec<u8>)],
            tb_right_clear_pt: [u32; 2], outside_panel_pt: [u32; 2],
            bridge_pt: [u32; 2], seam_panel_x: u32, seam_rail_x: u32,
            panel_edge_xs: &[u32], panel_edge_y_ref: u32, bridge_edges: &[(u32, u32, [f32; 3])]| {
            let mut prev_tb = base_tb;
            let mut prev_rail = base_rail;
            let mut prev_bridge: Option<[f32; 3]> = None;
            let (mut max_tb, mut max_rail, mut max_bridge, mut max_outside, mut max_edge) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
            let mut tb_cleared = false;
            let mut bridge_cleared = false;
            for (idx, (seq, ext, bgra)) in frames.iter().enumerate() {
                let tb = sample_rgb(bgra, *ext, tb_pt[0], tb_pt[1]);
                let rail = sample_rgb(bgra, *ext, rail_pt[0], rail_pt[1]);
                let outside = sample_rgb(bgra, *ext, outside_panel_pt[0], outside_panel_pt[1]);
                let d_tb = max_delta(tb, base_tb).max(max_delta(tb, prev_tb));
                let d_rail = max_delta(rail, base_rail).max(max_delta(rail, prev_rail));
                let d_out = max_delta(outside, raw_orange);
                max_tb = max_tb.max(d_tb);
                max_rail = max_rail.max(d_rail);
                max_outside = max_outside.max(d_out);
                assert!(d_tb <= INTERIOR_TOL, "{theme:?} {tile:?} {phase} frame#{idx} (p={seq}): toolbar glass jumped tb={tb:?} base={base_tb:?} prev={prev_tb:?} max_tb={max_tb:.2}");
                assert!(d_rail <= INTERIOR_TOL, "{theme:?} {tile:?} {phase} frame#{idx} (p={seq}): rail glass jumped rail={rail:?} base={base_rail:?} prev={prev_rail:?} max_rail={max_rail:.2}");
                assert!(d_out <= INTERIOR_TOL, "{theme:?} {tile:?} {phase} frame#{idx} (p={seq}): outside ghost left over canvas outside={outside:?} max_outside={max_outside:.2}");
                for &(x, y, ref_px) in tb_edges.iter().chain(&rail_edges) {
                    let cur = sample_px(bgra, *ext, x, y);
                    let err = max_delta(cur, ref_px);
                    max_edge = max_edge.max(err);
                    assert!(err <= ROUTE_EDGE_TOL, "{theme:?} {tile:?} {phase} frame#{idx} (p={seq}): moving AA edge ({x},{y}) cur={cur:?} != single-draw ref={ref_px:?} err={err:.1} max_edge={max_edge:.2}");
                }
                let tb_tip = sample_rgb(bgra, *ext, tb_right_clear_pt[0], tb_right_clear_pt[1]);
                if phase == "open" {
                    if max_delta(tb_tip, raw_orange) <= INTERIOR_TOL {
                        tb_cleared = true;
                    } else if tb_cleared {
                        panic!("{theme:?} {tile:?} {phase} frame#{idx} (p={seq}): toolbar right ghost returned after clearing: {tb_tip:?}");
                    }
                }
                let is_pure_shadow = |px: [f32; 3]| px[0] <= raw_orange[0] + 2.0 && px[1] <= raw_orange[1] + 2.0 && px[2] <= raw_orange[2] + 4.0 && px[0] > px[2] + 140.0;
                let bridge = sample_rgb(bgra, *ext, bridge_pt[0], bridge_pt[1]);
                if !is_pure_shadow(bridge) {
                    if phase == "close" && bridge_cleared {
                        panic!("{theme:?} {tile:?} {phase} frame#{idx} (p={seq}): closed bridge flickered back: {bridge:?}");
                    }
                    let d_br = max_delta(bridge, base_rail).max(prev_bridge.map_or(0.0, |p| max_delta(bridge, p)));
                    max_bridge = max_bridge.max(d_br);
                    assert!(
                        d_br <= INTERIOR_TOL,
                        "{theme:?} {tile:?} {phase} frame#{idx} (p={seq}): bridge mismatched/jumped bridge={bridge:?} expected={base_rail:?} prev={prev_bridge:?} max_bridge={max_bridge:.2}"
                    );
                    prev_bridge = Some(bridge);
                    for seam_x in [seam_panel_x, seam_rail_x] {
                        let seam = sample_px(bgra, *ext, seam_x, bridge_pt[1]);
                        assert!(
                            max_delta(seam, base_rail) <= SEAM_TOL,
                            "{theme:?} {tile:?} {phase} frame#{idx} (p={seq}): bridge seam at x={seam_x} leaked or double-drew: {seam:?} vs {base_rail:?}"
                        );
                    }
                    for &(x, y, ref_px) in bridge_edges {
                        let cur = sample_px(bgra, *ext, x, y);
                        if is_pure_shadow(cur) { continue; }
                        let err = max_delta(cur, ref_px);
                        max_edge = max_edge.max(err);
                        assert!(
                            err <= ROUTE_EDGE_TOL,
                            "{theme:?} {tile:?} {phase} frame#{idx} (p={seq}): bridge AA edge ({x},{y}) cur={cur:?} != single-draw ref={ref_px:?} err={err:.1} max_edge={max_edge:.2}"
                        );
                    }
                } else if phase == "open" && prev_bridge.is_some() {
                    panic!("{theme:?} {tile:?} {phase} frame#{idx} (p={seq}): opening bridge vanished/flickered: {bridge:?}");
                } else if phase == "close" && prev_bridge.is_some() {
                    bridge_cleared = true;
                }
                for &x in panel_edge_xs {
                    if let Some((y_cur, _)) = find_bottom_mask_edge(bgra, *ext, x, panel_edge_y_ref.saturating_sub(4), panel_edge_y_ref + 4, raw_orange, base_rail) {
                        let inside = sample_px(bgra, *ext, x, y_cur.saturating_sub(4));
                        let outside = sample_px(bgra, *ext, x, (y_cur + 2).min(ext[1] - 1));
                        assert!(
                            max_delta(inside, base_rail) <= SEAM_TOL,
                            "{theme:?} {tile:?} {phase} frame#{idx} (p={seq}): moving panel interior above mask edge ({x},{y_cur}) jumped: {inside:?} vs {base_rail:?}"
                        );
                        assert!(
                            is_pure_shadow(outside),
                            "{theme:?} {tile:?} {phase} frame#{idx} (p={seq}): moving panel ghost below mask edge ({x},{y_cur}): {outside:?}"
                        );
                    }
                }
                prev_tb = tb;
                prev_rail = rail;
            }
        };

        for tile in tiles {
            let icon = app.target_rect(TargetQuery::Collapsed(tile)).unwrap_or_else(|| panic!("{theme:?}: missing collapsed tile {tile:?}"));

            headless.canvas().set_record_frames(true);
            headless.pointer_click(rect_center(icon));
            headless.sync_shell();
            for _ in 0..40 { step_vblank(true); }
            let open_frames = headless.canvas().take_recorded_frames();
            let resolved_open = snapshot(&headless).layout_input.resolve([1400., 900.]);
            let group = resolved_open.groups.iter().find(|g| g.panels.contains(&tile))
                .unwrap_or_else(|| panic!("{theme:?}: expanded panel {tile:?} missing"));
            let open_tb = resolved_open.groups.iter()
                .find(|g| g.bounds.y < 100. && g.bounds.height < 60. && g.bounds.width > 120.)
                .expect("open top toolbar");
            let tb_right_clear_pt = [
                (open_tb.bounds.x + open_tb.bounds.width + 18.0).min(group.bounds.x - 16.0).round() as u32,
                tb_pt[1],
            ];
            let outside_panel_pt = [(group.bounds.x - 20.0).max(20.0).round() as u32, (group.bounds.y + group.bounds.height * 0.5).round() as u32];
            let bridge_x = ((group.bounds.x + group.bounds.width + icon[0]) * 0.5).round() as u32;
            let bridge_pt = [bridge_x, (icon[1] + icon[3] * 0.5).round() as u32];
            let bridge_top_y = icon[1].round() as u32;
            let bridge_bot_y = (icon[1] + icon[3]).round() as u32;
            let seam_panel_x = (group.bounds.x + group.bounds.width).round() as u32;
            let seam_rail_x = (collapsed.bounds.x - 1.0).round() as u32;
            let panel_candidates = [
                [(group.bounds.x + group.bounds.width * 0.5).round() as u32, (group.bounds.y + group.bounds.height - 5.0).round() as u32],
                [(group.bounds.x + group.bounds.width - 5.0).round() as u32, (group.bounds.y + group.bounds.height * 0.5).round() as u32],
                [(group.bounds.x + group.bounds.width - 5.0).round() as u32, bridge_pt[1]],
            ];

            headless.pointer_click(rect_center(icon));
            headless.sync_shell();
            for _ in 0..40 { step_vblank(true); }
            let close_frames = headless.canvas().take_recorded_frames();

            headless.pointer_click(rect_center(icon));
            headless.sync_shell();
            for _ in 0..5 { step_vblank(true); }
            headless.pointer_click(rect_center(icon));
            headless.sync_shell();
            for _ in 0..40 { step_vblank(true); }
            let rev_open_to_close = headless.canvas().take_recorded_frames();

            headless.pointer_click(rect_center(icon));
            headless.sync_shell();
            for _ in 0..40 { step_vblank(true); }
            let _ = headless.canvas().take_recorded_frames();
            headless.pointer_click(rect_center(icon));
            headless.sync_shell();
            for _ in 0..5 { step_vblank(true); }
            headless.pointer_click(rect_center(icon));
            headless.sync_shell();
            for _ in 0..40 { step_vblank(true); }
            let rev_close_to_open = headless.canvas().take_recorded_frames();
            headless.canvas().set_record_frames(false);

            headless.pointer_click(rect_center(icon));
            headless.sync_shell();
            for _ in 0..40 { step_vblank(false); }

            assert!(open_frames.len() >= 6, "{theme:?} {tile:?}: expected animated open frames, got {}", open_frames.len());
            assert!(close_frames.len() >= 6, "{theme:?} {tile:?}: expected animated close frames, got {}", close_frames.len());
            assert!(rev_open_to_close.len() >= 6, "{theme:?} {tile:?}: expected reversal open->close frames");
            assert!(rev_close_to_open.len() >= 6, "{theme:?} {tile:?}: expected reversal close->open frames");

            let (_, open_ext, open_last) = open_frames.last().unwrap();
            let panel_pt = panel_candidates
                .into_iter()
                .min_by(|a, b| max_delta(sample_rgb(open_last, *open_ext, a[0], a[1]), base_rail)
                    .total_cmp(&max_delta(sample_rgb(open_last, *open_ext, b[0], b[1]), base_rail)))
                .unwrap();
            let open_panel = sample_rgb(open_last, *open_ext, panel_pt[0], panel_pt[1]);
            let open_bridge = sample_rgb(open_last, *open_ext, bridge_pt[0], bridge_pt[1]);
            assert!(max_delta(open_panel, base_rail) <= INTERIOR_TOL, "{theme:?} {tile:?}: open panel {open_panel:?} != rail {base_rail:?}");
            assert!(max_delta(open_bridge, open_panel) <= INTERIOR_TOL, "{theme:?} {tile:?}: open bridge {open_bridge:?} != panel {open_panel:?}");
            let panel_x0 = (group.bounds.x + group.bounds.width - 28.0).max(group.bounds.x + 16.0).round() as u32;
            let panel_x1 = (group.bounds.x + group.bounds.width - 14.0).round() as u32;
            let panel_y0 = (group.bounds.y + group.bounds.height - 4.0).round() as u32;
            let panel_y1 = (group.bounds.y + group.bounds.height + 4.0).round() as u32;
            let panel_edges: Vec<(u32, u32)> = (panel_x0..=panel_x1)
                .filter_map(|x| find_bottom_mask_edge(open_last, *open_ext, x, panel_y0, panel_y1, raw_orange, open_panel).map(|(y, _)| (x, y)))
                .collect();
            assert!(!panel_edges.is_empty(), "{theme:?} {tile:?}: expected mask edge pixels on settled open panel");
            let panel_edge_xs: Vec<u32> = panel_edges.iter().map(|&(x, _)| x).collect();
            let panel_edge_y_ref = panel_edges[0].1;
            let bridge_edges = [bridge_top_y, bridge_bot_y].into_iter().flat_map(|ey| {
                collect_aa_edges(open_last, *open_ext, seam_rail_x..=seam_rail_x, ey.saturating_sub(2)..=(ey + 2), raw_orange, open_panel)
            }).collect::<Vec<_>>();

            for (phase, frames) in [
                ("open", &open_frames),
                ("close", &close_frames),
                ("rev_open_close", &rev_open_to_close),
                ("rev_close_open", &rev_close_to_open),
            ] {
                check_interiors_and_edges(
                    phase, tile, frames, tb_right_clear_pt, outside_panel_pt, bridge_pt, seam_panel_x, seam_rail_x, &panel_edge_xs, panel_edge_y_ref, &bridge_edges,
                );
            }

            let mut panel_appeared = false;
            let mut prev_panel = None;
            for (idx, (seq, ext, bgra)) in open_frames.iter().enumerate() {
                let panel = sample_rgb(bgra, *ext, panel_pt[0], panel_pt[1]);
                if max_delta(panel, open_panel) <= INTERIOR_TOL {
                    if let Some(prev) = prev_panel {
                        assert!(max_delta(panel, prev) <= INTERIOR_TOL, "{theme:?} {tile:?} open frame#{idx} (p={seq}): panel interior jumped {prev:?} -> {panel:?}");
                    }
                    prev_panel = Some(panel);
                    panel_appeared = true;
                } else if panel_appeared {
                    panic!("{theme:?} {tile:?} open frame#{idx} (p={seq}): opening panel vanished/flickered panel={panel:?} expected={open_panel:?}");
                }
            }
            assert!(panel_appeared, "{theme:?} {tile:?}: opening panel never reached settled glass");

            let (_, close_ext, close_last) = close_frames.last().unwrap();
            let closed_panel = sample_rgb(close_last, *close_ext, panel_pt[0], panel_pt[1]);
            assert!(max_delta(closed_panel, raw_orange) <= INTERIOR_TOL, "{theme:?} {tile:?}: close left panel ghost {closed_panel:?}");

            let (_, rev_oc_ext, rev_oc_last) = rev_open_to_close.last().unwrap();
            assert!(max_delta(sample_rgb(rev_oc_last, *rev_oc_ext, panel_pt[0], panel_pt[1]), raw_orange) <= INTERIOR_TOL, "{theme:?} {tile:?}: open->close reversal did not clear cleanly");

            let (_, rev_co_ext, rev_co_last) = rev_close_to_open.last().unwrap();
            assert!(max_delta(sample_rgb(rev_co_last, *rev_co_ext, panel_pt[0], panel_pt[1]), open_panel) <= INTERIOR_TOL, "{theme:?} {tile:?}: close->open reversal did not settle to open panel glass");
        }

        app.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetColumnDrawers { column, drawers: true } }).unwrap();
        for _ in 0..20 { step_vblank(false); }
        let drawer_icon = app.target_rect(TargetQuery::Collapsed(Panel::Layers)).expect("Layers collapsed icon for drawer mode");
        headless.canvas().set_record_frames(true);
        headless.pointer_click(rect_center(drawer_icon));
        headless.sync_shell();
        for _ in 0..35 { step_vblank(true); }
        let drawer_open = headless.canvas().take_recorded_frames();
        assert!(drawer_open.len() >= 6, "{theme:?}: column drawer open must produce animated frames, got {}", drawer_open.len());

        let drawer_tab = app.target_rect(TargetQuery::Tab(Panel::Layers)).expect("settled column drawer Layers tab");
        let drag_start = rect_center(drawer_tab);
        headless.pointer_press(ctk_headless::MouseButton::Primary, drag_start);
        headless.sync_shell();
        step_vblank(true);
        for step in 1..=6 {
            headless.pointer_move([drag_start[0] - step as f32 * 8.0, drag_start[1]]);
            headless.sync_shell();
            step_vblank(true);
        }
        headless.pointer_release(ctk_headless::MouseButton::Primary, [drag_start[0] - 48.0, drag_start[1]]);
        headless.sync_shell();
        for _ in 0..20 { step_vblank(true); }
        let drawer_drag = headless.canvas().take_recorded_frames();
        headless.canvas().set_record_frames(false);
        assert!(drawer_drag.len() >= 4, "{theme:?}: column drawer tab drag must present frames, got {}", drawer_drag.len());

        for (phase, frames) in [("drawer_open", &drawer_open), ("drawer_tab_drag", &drawer_drag)] {
            let mut prev_tb = base_tb;
            let mut prev_rail = base_rail;
            for (idx, (seq, ext, bgra)) in frames.iter().enumerate() {
                let tb = sample_rgb(bgra, *ext, tb_pt[0], tb_pt[1]);
                let rail = sample_rgb(bgra, *ext, rail_pt[0], rail_pt[1]);
                assert!(max_delta(tb, base_tb) <= INTERIOR_TOL && max_delta(tb, prev_tb) <= INTERIOR_TOL, "{theme:?} {phase} frame#{idx} (p={seq}): toolbar jumped {tb:?}");
                assert!(max_delta(rail, base_rail) <= INTERIOR_TOL && max_delta(rail, prev_rail) <= INTERIOR_TOL, "{theme:?} {phase} frame#{idx} (p={seq}): rail jumped {rail:?}");
                for &(x, y, ref_px) in &rail_edges {
                    let cur = sample_px(bgra, *ext, x, y);
                    assert!(max_delta(cur, ref_px) <= ROUTE_EDGE_TOL, "{theme:?} {phase} frame#{idx} (p={seq}): rail AA edge ({x},{y}) cur={cur:?} != single-draw ref={ref_px:?}");
                }
                prev_tb = tb;
                prev_rail = rail;
            }
        }

        headless.close();
    }
}

#[test]
fn collapsed_column_delayed_composed_delivery_stays_continuous_without_sync_recording() {
    let sample_rgb = |bgra: &[u8], extent: [u32; 2], cx: u32, cy: u32| -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut count = 0.0f32;
        for y in cy.saturating_sub(2)..=(cy + 2).min(extent[1] - 1) {
            for x in cx.saturating_sub(2)..=(cx + 2).min(extent[0] - 1) {
                let i = ((y * extent[0] + x) * 4) as usize;
                sum[0] += bgra[i + 2] as f32;
                sum[1] += bgra[i + 1] as f32;
                sum[2] += bgra[i] as f32;
                count += 1.0;
            }
        }
        [sum[0] / count, sum[1] / count, sum[2] / count]
    };
    let max_delta = |a: [f32; 3], b: [f32; 3]| -> f32 {
        (a[0] - b[0]).abs().max((a[1] - b[1]).abs()).max((a[2] - b[2]).abs())
    };

    for theme in [Theme::Light, Theme::Dark] {
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_refresh_hz(60.)
                .with_presentation_mode(PresentationMode::Auto),
        )
        .unwrap();
        headless.wait_ready(Duration::from_secs(30)).unwrap();
        let app = headless.app();
        app.open_project(orange_composed_doc()).unwrap();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        for _ in 0..5 { app.dispatch(UiAction::Invoke { command: CommandId::ZoomIn }).unwrap(); }
        let layout = snapshot(&headless).layout.workspace.layout.clone();
        let column = layout.column_for_group(layout.panel_group(Panel::Layers).unwrap()).unwrap();
        for action in [
            layer_ui::CustomizationAction::SetColumnDrawers { column, drawers: false },
            layer_ui::CustomizationAction::SetColumnCollapsed { group: column, collapsed: true },
        ] {
            app.dispatch(UiAction::Customize { action }).unwrap();
        }
        for _ in 0..30 {
            headless.advance_ms(17);
            headless.sync_shell();
            app.sync_ui();
        }
        headless.wait_idle(Duration::from_secs(10)).unwrap();
        let icon = app.target_rect(TargetQuery::Collapsed(Panel::Layers)).expect("Layers tile");
        let resolved_closed = snapshot(&headless).layout_input.resolve([1400., 900.]);
        let collapsed = resolved_closed.collapsed.iter().find(|c| c.id == column).expect("collapsed column");
        let toolbar = resolved_closed.groups.iter()
            .find(|g| g.bounds.y < 100. && g.bounds.height < 60. && g.bounds.width > 200.)
            .expect("top toolbar");
        let tb_pt = [(toolbar.bounds.x + 24.0).round() as u32, (toolbar.bounds.y + 3.0).round() as u32];
        let rail_pt = [(collapsed.bounds.x + collapsed.bounds.width * 0.5).round() as u32, (collapsed.bounds.y + collapsed.bounds.height - 6.0).round() as u32];
        let (base_ext, base_bgra) = headless.readback_composed_bgra8().unwrap();
        let base_tb = sample_rgb(&base_bgra, base_ext, tb_pt[0], tb_pt[1]);
        let base_rail = sample_rgb(&base_bgra, base_ext, rail_pt[0], rail_pt[1]);
        assert!(max_delta(base_tb, base_rail) <= 6.0, "{theme:?}: delayed base toolbar {base_tb:?} != rail {base_rail:?}");

        let click_and_sample_async = |clicks: &[(usize, bool)]| {
            let mut samples = Vec::new();
            let mut last_present = headless.canvas().presents();
            for &(steps, click) in clicks {
                if click {
                    headless.pointer_click(rect_center(icon));
                    headless.sync_shell();
                }
                for step in 0..steps {
                    headless.advance_ms(17);
                    headless.sync_shell();
                    if step % 3 == 0 {
                        let _ = layer_ui_driver::wait::wait_until(
                            Duration::from_millis(80),
                            &|| {},
                            || headless.canvas().presents() > last_present,
                        );
                        let cur = headless.canvas().presents();
                        if cur > last_present && let Some(frame) = headless.readback_composed_bgra8() {
                            last_present = cur;
                            samples.push((cur, frame));
                        }
                    }
                }
            }
            samples
        };

        let samples = click_and_sample_async(&[(24, true), (6, true), (24, true), (30, true)]);
        assert!(samples.len() >= 12, "{theme:?}: delayed async delivery yielded too few distinct presents: {}", samples.len());
        let mut prev_tb = base_tb;
        let mut prev_rail = base_rail;
        let cur_snap = snapshot(&headless);
        let cur_res = cur_snap.layout_input.resolve([1400., 900.]);
        let cur_tb = cur_res.groups.iter().find(|g| g.bounds.y < 100. && g.bounds.height < 60. && g.bounds.width > 120.).map(|g| g.bounds);
        for (idx, (seq, (ext, bgra))) in samples.iter().enumerate() {
            let tb = sample_rgb(bgra, *ext, tb_pt[0], tb_pt[1]);
            let rail = sample_rgb(bgra, *ext, rail_pt[0], rail_pt[1]);
            assert!(
                max_delta(tb, base_tb) <= 4.0 && max_delta(tb, prev_tb) <= 4.0,
                "{theme:?} delayed sample#{idx} (p={seq}): toolbar glass jumped tb={tb:?} base={base_tb:?} prev={prev_tb:?} tb_pt={tb_pt:?} start_tb={:?} cur_tb={cur_tb:?} rail={rail:?}",
                toolbar.bounds
            );
            assert!(
                max_delta(rail, base_rail) <= 4.0 && max_delta(rail, prev_rail) <= 4.0,
                "{theme:?} delayed sample#{idx} (p={seq}): rail glass jumped rail={rail:?} base={base_rail:?} prev={prev_rail:?}"
            );
            prev_tb = tb;
            prev_rail = rail;
        }
        headless.close();
    }
}

#[test]
fn sketch_grow_and_close_preserve_picture_outside_work_area_and_ease_glass_in_light_and_dark() {
    use layer_ui::gallery::ScreenMode;

    let sample_rect = |bgra: &[u8], extent: [u32; 2], r: [u32; 4]| -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut count = 0.0f32;
        let x1 = (r[0] + r[2]).min(extent[0]);
        let y1 = (r[1] + r[3]).min(extent[1]);
        for y in r[1].min(y1)..y1 {
            for x in r[0].min(x1)..x1 {
                let i = ((y * extent[0] + x) * 4) as usize;
                sum[0] += bgra[i + 2] as f32;
                sum[1] += bgra[i + 1] as f32;
                sum[2] += bgra[i] as f32;
                count += 1.0;
            }
        }
        assert!(count > 0.0, "empty sample rect {r:?} in {extent:?}");
        [sum[0] / count, sum[1] / count, sum[2] / count]
    };
    let max_delta = |a: [f32; 3], b: [f32; 3]| -> f32 {
        (a[0] - b[0]).abs().max((a[1] - b[1]).abs()).max((a[2] - b[2]).abs())
    };

    let mut failures = Vec::new();
    for theme in [Theme::Light, Theme::Dark] {
        let directory = unique_workspaces_dir(&format!("sketch-grow-{theme:?}"));
        let roots = layer_ui_owner::StorageRoots::within(&directory.join("storage"));
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_refresh_hz(60.)
                .with_workspaces_dir(roots.workspaces())
                .with_settings_path(roots.settings())
                .with_storage_roots(roots.clone()),
        )
        .unwrap();
        let timeout = Duration::from_secs(30);
        headless.wait_gallery_ready(timeout).unwrap();
        let app = headless.app();
        let new_btn = app.target_rect(TargetQuery::GalleryNew).expect("+ New button");
        headless.pointer_click(rect_center(new_btn));
        assert!(headless.wait_until(timeout, || {
            headless.advance_frame();
            snapshot(&headless).document.new_drawing.is_some()
        }));
        let nd_id = snapshot(&headless).document.new_drawing.as_ref().unwrap().id;
        app.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::PaperColor }).unwrap();
        app.dispatch(UiAction::NewDrawing {
            id: nd_id,
            action: layer_ui::NewDrawingAction::PaperColorValue {
                color: layer_core::color::RgbColor::new(
                    layer_core::color::RgbSpace::Srgb,
                    [35.0 / 255.0, 95.0 / 255.0, 195.0 / 255.0, 1.0],
                )
                .unwrap(),
            },
        })
        .unwrap();
        for action in [
            layer_ui::NewDrawingAction::UsePaperColor,
            layer_ui::NewDrawingAction::Paper,
            layer_ui::NewDrawingAction::PickPaper { id: Some(layer_core::paper::NO_TEXTURE.into()) },
            layer_ui::NewDrawingAction::UsePaper,
            layer_ui::NewDrawingAction::Create,
        ] {
            app.dispatch(UiAction::NewDrawing { id: nd_id, action }).unwrap();
        }
        headless.wait_ready(timeout).unwrap();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        let layout = layer_ui::WorkspacePreset::Painter.layout(snapshot(&headless).settings.platform);
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState { layout, ..Default::default() }),
        })
        .unwrap();
        for _ in 0..7 {
            app.dispatch(UiAction::Invoke { command: CommandId::ZoomIn }).unwrap();
        }
        headless.wait_idle(timeout).unwrap();
        app.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
        assert!(headless.wait_until(timeout, || {
            headless.advance_ms(17);
            headless.sync_shell();
            app.sync_ui();
            let s = snapshot(&headless);
            !s.document.document_file.busy && s.document.document_file.location.is_some()
        }));
        headless.wait_settled(timeout).unwrap();
        for _ in 0..10 {
            headless.advance_ms(17);
            headless.sync_shell();
            app.sync_ui();
        }
        headless.wait_idle(timeout).unwrap();

        let inv = app.query_inventory().unwrap();
        let resolved = snapshot(&headless).layout_input.resolve([1400., 900.]);
        let work = resolved.work_area;
        let slider = resolved.groups.iter()
            .find(|g| g.bounds.x < work.x && g.bounds.height > 100.0)
            .expect("Sketch left slider dock");
        let switcher = inv.header.workspace_switcher.expect("header workspace switcher");

        let header_gap = [
            (switcher[0] - 40.0).max(work.x + 20.0).round() as u32,
            (work.y * 0.4).round() as u32,
            20,
            10,
        ];
        let slider_above = [
            (slider.bounds.x + slider.bounds.width * 0.5 - 6.0).max(2.0).round() as u32,
            (work.y + 8.0).min((slider.bounds.y - 16.0).max(work.y + 2.0)).round() as u32,
            12,
            12,
        ];
        let slider_below = [
            (slider.bounds.x + slider.bounds.width * 0.5 - 6.0).max(2.0).round() as u32,
            (slider.bounds.y + slider.bounds.height + 16.0).min(880.0).round() as u32,
            12,
            12,
        ];
        let slider_side = [
            (slider.bounds.x + slider.bounds.width + 2.0).min(work.x - 4.0).round() as u32,
            (slider.bounds.y + slider.bounds.height * 0.5 - 6.0).round() as u32,
            ((work.x - (slider.bounds.x + slider.bounds.width) - 3.0).clamp(2.0, 8.0)).round() as u32,
            12,
        ];
        let switcher_strip = [
            (switcher[0] + 10.0).round() as u32,
            (switcher[1] + 2.0).round() as u32,
            (switcher[2] - 20.0).max(16.0).round() as u32,
            4,
        ];
        let beside_switcher = [header_gap[0], switcher_strip[1], header_gap[2], switcher_strip[3]];

        let (settled_ext, settled_bgra) = headless.readback_composed_bgra8().unwrap();
        let settled_art = sample_rect(&settled_bgra, settled_ext, [
            (work.x + work.width * 0.5 - 10.0).round() as u32,
            (work.y + work.height * 0.5 - 10.0).round() as u32,
            20,
            20,
        ]);
        let settled_hdr = sample_rect(&settled_bgra, settled_ext, header_gap);
        let settled_above = sample_rect(&settled_bgra, settled_ext, slider_above);
        let settled_below = sample_rect(&settled_bgra, settled_ext, slider_below);
        let settled_side = sample_rect(&settled_bgra, settled_ext, slider_side);
        let settled_sw = sample_rect(&settled_bgra, settled_ext, switcher_strip);
        assert!(max_delta(settled_hdr, settled_art) <= 4.0, "{theme:?}: header gap {settled_hdr:?} != art {settled_art:?} (rect={header_gap:?})");
        assert!(max_delta(settled_above, settled_art) <= 4.0, "{theme:?}: slider_above {settled_above:?} != art {settled_art:?}");
        assert!(max_delta(settled_below, settled_art) <= 4.0, "{theme:?}: slider_below {settled_below:?} != art {settled_art:?}");
        assert!(max_delta(settled_side, settled_art) <= 20.0, "{theme:?}: slider_side {settled_side:?} far from art {settled_art:?} (rect={slider_side:?})");

        app.dispatch(UiAction::Invoke { command: CommandId::Gallery }).unwrap();
        headless.wait_gallery_ready(timeout).unwrap();
        assert!(headless.wait_until(timeout, || {
            headless.advance_ms(17);
            headless.sync_shell();
            app.sync_ui();
            snapshot(&headless).gallery.screen == ScreenMode::Gallery
                && app.target_rect(TargetQuery::GalleryItem(0)).is_some()
        }));

        headless.presentation().set_mode(PresentationMode::Manual);
        headless.sync_shell();
        app.sync_ui();
        let step_vblank = || {
            let _ = layer_ui_driver::wait::wait_until(
                Duration::from_secs(2),
                &|| {
                    headless.sync_shell();
                    app.sync_ui();
                },
                || headless.presentation().main_frame_callback_pending() || app.ui_settled(),
            );
            let prev_canvas = headless.canvas().presents();
            let prev_ui = app.ui_presents();
            let ui_wanted = headless.presentation().main_frame_callback_pending();
            headless.advance_ms(17);
            headless.tick_vblank_at(headless.controller().clock().now_ns());
            headless.sync_shell();
            app.sync_ui();
            if ui_wanted {
                let _ = layer_ui_driver::wait::wait_until(
                    Duration::from_secs(2),
                    &|| {
                        headless.sync_shell();
                        app.sync_ui();
                    },
                    || app.ui_presents() != prev_ui,
                );
                let target_ui = app.ui_presents();
                let _ = layer_ui_driver::wait::wait_until(
                    Duration::from_secs(2),
                    &|| {
                        headless.sync_shell();
                        app.sync_ui();
                    },
                    || {
                        app.shared.composed_chrome.latest().is_some_and(|frame| {
                            frame.revision >= target_ui
                                && frame.feedback != 0
                                && headless.presentation().committed_main_feedback() >= frame.feedback
                        })
                    },
                );
            } else {
                let _ = layer_ui_driver::wait::wait_until(
                    Duration::from_millis(40),
                    &|| {},
                    || headless.canvas().presents() != prev_canvas,
                );
            }
            app.sync_ui();
        };

        let tile = rect_center(app.target_rect(TargetQuery::GalleryItem(0)).unwrap());
        let t_start = headless.controller().clock().now_ns();
        headless.pointer_click(tile);
        headless.sync_shell();
        app.sync_ui();

        let mut grow_frames = Vec::new();
        let mut last_seq = headless.canvas().presents();
        for _ in 0..80 {
            step_vblank();
            let seq = headless.canvas().presents();
            let ms = (headless.controller().clock().now_ns() - t_start) / 1_000_000;
            if seq != last_seq && let Some((ext, bgra)) = headless.readback_composed_bgra8() {
                last_seq = seq;
                grow_frames.push((
                    ms,
                    sample_rect(&bgra, ext, header_gap),
                    sample_rect(&bgra, ext, slider_above),
                    sample_rect(&bgra, ext, slider_below),
                    sample_rect(&bgra, ext, slider_side),
                    sample_rect(&bgra, ext, switcher_strip),
                ));
            }
        }
        assert!(grow_frames.len() >= 25, "{theme:?}: too few grow frames: {}", grow_frames.len());

        let mut max_late_hdr_step = 0.0f32;
        let mut max_late_above_step = 0.0f32;
        let mut max_late_below_step = 0.0f32;
        let mut max_late_side_step = 0.0f32;
        let mut max_sw_reveal_step = 0.0f32;
        let mut late_hdr_err = 0.0f32;
        let mut late_above_err = 0.0f32;
        let mut late_below_err = 0.0f32;
        let mut late_side_err = 0.0f32;
        for w in grow_frames.windows(2) {
            let (ms1, h1, a1, b1, s1, sw1) = w[1];
            let (ms0, h0, a0, b0, s0, sw0) = w[0];
            if ms0 >= 300 {
                max_late_hdr_step = max_late_hdr_step.max(max_delta(h1, h0));
                max_late_above_step = max_late_above_step.max(max_delta(a1, a0));
                max_late_below_step = max_late_below_step.max(max_delta(b1, b0));
                max_late_side_step = max_late_side_step.max(max_delta(s1, s0));
            }
            if ms1 >= 420 {
                max_sw_reveal_step = max_sw_reveal_step.max(max_delta(sw1, sw0));
            }
            if ms1 >= 300 {
                late_hdr_err = late_hdr_err.max(max_delta(h1, settled_art));
                late_above_err = late_above_err.max(max_delta(a1, settled_art));
                late_below_err = late_below_err.max(max_delta(b1, settled_art));
                late_side_err = late_side_err.max(max_delta(s1, settled_art));
            }
        }
        if late_hdr_err > 12.0 || late_above_err > 12.0 || late_below_err > 12.0 || late_side_err > 20.0 {
            failures.push(format!("{theme:?}: exterior picture missing from 300ms through handoff: hdr_err={late_hdr_err:.1} above_err={late_above_err:.1} below_err={late_below_err:.1} side_err={late_side_err:.1}"));
        }
        if max_late_hdr_step > 12.0 || max_late_above_step > 12.0 || max_late_below_step > 12.0 || max_late_side_step > 12.0 {
            failures.push(format!("{theme:?}: exterior gap popped after card arrival: hdr={max_late_hdr_step:.1} above={max_late_above_step:.1} below={max_late_below_step:.1} side={max_late_side_step:.1}"));
        }
        if max_sw_reveal_step > 14.0 || !max_sw_reveal_step.is_finite() {
            failures.push(format!("{theme:?}: workspace switcher jumped during reveal: max_sw_reveal_step={max_sw_reveal_step:.1}"));
        }
        let end_sw_err = max_delta(grow_frames.last().unwrap().5, settled_sw);
        if end_sw_err > 4.0 || !end_sw_err.is_finite() {
            failures.push(format!("{theme:?}: workspace switcher did not settle to live glass: err={end_sw_err:.1}"));
        }

        let close_start_ns = headless.controller().clock().now_ns();
        let mut close_frames = Vec::new();
        if let Some((ext, bgra)) = headless.readback_composed_bgra8() {
            close_frames.push((
                0u64,
                sample_rect(&bgra, ext, header_gap),
                sample_rect(&bgra, ext, slider_above),
                sample_rect(&bgra, ext, slider_below),
                sample_rect(&bgra, ext, switcher_strip),
                sample_rect(&bgra, ext, beside_switcher),
            ));
        }
        app.dispatch(UiAction::Invoke { command: CommandId::Gallery }).unwrap();
        headless.sync_shell();
        app.sync_ui();
        let mut last_close_seq = headless.canvas().presents();
        for _ in 0..45 {
            step_vblank();
            let seq = headless.canvas().presents();
            let ms = (headless.controller().clock().now_ns() - close_start_ns) / 1_000_000;
            if seq != last_close_seq && let Some((ext, bgra)) = headless.readback_composed_bgra8() {
                last_close_seq = seq;
                close_frames.push((
                    ms,
                    sample_rect(&bgra, ext, header_gap),
                    sample_rect(&bgra, ext, slider_above),
                    sample_rect(&bgra, ext, slider_below),
                    sample_rect(&bgra, ext, switcher_strip),
                    sample_rect(&bgra, ext, beside_switcher),
                ));
            }
        }
        let mut close_handoff_err = 0.0f32;
        let mut max_close_tail_hdr = 0.0f32;
        let mut max_close_tail_above = 0.0f32;
        let mut max_close_tail_below = 0.0f32;
        if let Some(&(_, h1, a1, b1, ..)) = close_frames.get(1) {
            close_handoff_err = max_delta(h1, settled_art)
                .max(max_delta(a1, settled_art))
                .max(max_delta(b1, settled_art));
        }
        for w in close_frames.windows(2) {
            if w[0].0 >= 120 {
                max_close_tail_hdr = max_close_tail_hdr.max(max_delta(w[1].1, w[0].1));
                max_close_tail_above = max_close_tail_above.max(max_delta(w[1].2, w[0].2));
                max_close_tail_below = max_close_tail_below.max(max_delta(w[1].3, w[0].3));
            }
        }
        if close_handoff_err > 12.0 {
            failures.push(format!("{theme:?}: exterior picture dropped at close handoff: err={close_handoff_err:.1}"));
        }
        if max_close_tail_hdr > 25.0 || max_close_tail_above > 25.0 || max_close_tail_below > 25.0 {
            failures.push(format!("{theme:?}: exterior gap flickered after card retreat on close: hdr={max_close_tail_hdr:.1} above={max_close_tail_above:.1} below={max_close_tail_below:.1}"));
        }
        let panel = close_frames[0].4;
        let shown: Vec<f32> = close_frames.iter().filter_map(|&(.., strip, beside)| {
            let c = (0..3).max_by(|&a, &b| (panel[a] - beside[a]).abs().total_cmp(&(panel[b] - beside[b]).abs())).unwrap();
            ((panel[c] - beside[c]).abs() >= 30.0).then(|| (strip[c] - beside[c]) / (panel[c] - beside[c]))
        }).collect();
        if shown.windows(2).any(|w| w[1] > w[0] + 0.05 || w[0] - w[1] > 0.4) || shown.last().is_none_or(|last| last.abs() > 0.05) {
            failures.push(format!("{theme:?}: the workspace switcher does not fade out steadily on close: {shown:.2?}"));
        }

        assert!(headless.wait_until(timeout, || {
            step_vblank();
            snapshot(&headless).gallery.screen == ScreenMode::Gallery
                && !snapshot(&headless).gallery.items.is_empty()
        }));
        app.dispatch(UiAction::Gallery {
            action: layer_ui::GalleryAction::OpenDrawing {
                target: snapshot(&headless).gallery.items[0].picture().unwrap().0.clone(),
            },
        })
        .unwrap();
        assert!(headless.wait_until(timeout, || {
            step_vblank();
            snapshot(&headless).gallery.screen == ScreenMode::Canvas
        }));
        for _ in 0..75 {
            step_vblank();
        }
        let zoom_before_reset = snapshot(&headless).camera.zoom;
        app.dispatch(UiAction::Invoke { command: CommandId::ResetView }).unwrap();
        assert!(headless.wait_until(timeout, || {
            step_vblank();
            snapshot(&headless).camera.zoom < zoom_before_reset * 0.6
        }));
        let zoom_at_reset = snapshot(&headless).camera.zoom;
        app.dispatch(UiAction::Invoke { command: CommandId::ZoomOut }).unwrap();
        assert!(headless.wait_until(timeout, || {
            step_vblank();
            snapshot(&headless).camera.zoom < zoom_at_reset * 0.9
        }));
        for _ in 0..8 {
            step_vblank();
        }
        let drag_x = work.x + work.width * 0.5;
        let drag_y0 = work.y + work.height * 0.5;
        let mut pan_sw = Vec::new();
        if let Some((ext, bgra)) = headless.readback_composed_bgra8() {
            pan_sw.push(sample_rect(&bgra, ext, switcher_strip));
        }
        for _ in 1..=35 {
            scroll_until_shown(&headless, step_vblank, [drag_x, drag_y0], [0.0, 4.0]);
            if let Some((ext, bgra)) = headless.readback_composed_bgra8() {
                pan_sw.push(sample_rect(&bgra, ext, switcher_strip));
            }
        }
        let max_pan_step = pan_sw.windows(2).map(|w| max_delta(w[1], w[0])).fold(0.0f32, f32::max);
        let pan_span = max_delta(*pan_sw.first().unwrap(), *pan_sw.last().unwrap());
        if pan_span < 80.0 || max_pan_step > 18.0 || !pan_span.is_finite() || !max_pan_step.is_finite() {
            failures.push(format!("{theme:?}: switcher pan across paper edge was not continuous: span={pan_span:.1} max_4px_step={max_pan_step:.1}"));
        }

        headless.close();
        std::fs::remove_dir_all(directory).unwrap();
    }
    assert!(failures.is_empty(), "Sketch grow regressions:\n{}", failures.join("\n"));
}

#[test]
fn pen_press_while_a_drawing_opens_lands_the_stroke_and_leaves_its_glass_alone() {
    use ctk_headless::{PenPhase, PenTool};
    use layer_ui::gallery::ScreenMode;
    let sample_rect = |bgra: &[u8], extent: [u32; 2], r: [u32; 4]| -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut count = 0.0f32;
        for y in r[1]..(r[1] + r[3]).min(extent[1]) {
            for x in r[0]..(r[0] + r[2]).min(extent[0]) {
                let i = ((y * extent[0] + x) * 4) as usize;
                sum[0] += bgra[i + 2] as f32;
                sum[1] += bgra[i + 1] as f32;
                sum[2] += bgra[i] as f32;
                count += 1.0;
            }
        }
        assert!(count > 0.0, "empty sample rect {r:?} in {extent:?}");
        [sum[0] / count, sum[1] / count, sum[2] / count]
    };
    let max_delta = |a: [f32; 3], b: [f32; 3]| -> f32 {
        (a[0] - b[0]).abs().max((a[1] - b[1]).abs()).max((a[2] - b[2]).abs())
    };

    let mut failures = Vec::new();
    for theme in [Theme::Light, Theme::Dark] {
        let directory = unique_workspaces_dir(&format!("open-pen-{theme:?}"));
        let roots = layer_ui_owner::StorageRoots::within(&directory.join("storage"));
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_refresh_hz(60.)
                .with_workspaces_dir(roots.workspaces())
                .with_settings_path(roots.settings())
                .with_storage_roots(roots.clone()),
        )
        .unwrap();
        let timeout = Duration::from_secs(30);
        headless.wait_gallery_ready(timeout).unwrap();
        let app = headless.app();
        let new_btn = app.target_rect(TargetQuery::GalleryNew).expect("+ New button");
        headless.pointer_click(rect_center(new_btn));
        assert!(headless.wait_until(timeout, || {
            headless.advance_frame();
            snapshot(&headless).document.new_drawing.is_some()
        }));
        let nd_id = snapshot(&headless).document.new_drawing.as_ref().unwrap().id;
        app.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::PaperColor }).unwrap();
        app.dispatch(UiAction::NewDrawing {
            id: nd_id,
            action: layer_ui::NewDrawingAction::PaperColorValue {
                color: layer_core::color::RgbColor::new(
                    layer_core::color::RgbSpace::Srgb,
                    [35.0 / 255.0, 95.0 / 255.0, 195.0 / 255.0, 1.0],
                )
                .unwrap(),
            },
        })
        .unwrap();
        for action in [
            layer_ui::NewDrawingAction::UsePaperColor,
            layer_ui::NewDrawingAction::Paper,
            layer_ui::NewDrawingAction::PickPaper { id: Some(layer_core::paper::NO_TEXTURE.into()) },
            layer_ui::NewDrawingAction::UsePaper,
            layer_ui::NewDrawingAction::Create,
        ] {
            app.dispatch(UiAction::NewDrawing { id: nd_id, action }).unwrap();
        }
        headless.wait_ready(timeout).unwrap();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        let layout = layer_ui::WorkspacePreset::Painter.layout(snapshot(&headless).settings.platform);
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState { layout, ..Default::default() }),
        })
        .unwrap();
        for _ in 0..7 {
            app.dispatch(UiAction::Invoke { command: CommandId::ZoomIn }).unwrap();
        }
        app.dispatch(UiAction::SetBrushSize { value: 48.0 }).unwrap();
        app.dispatch(UiAction::SetColor { rgba: [1.0, 0.9, 0.1, 1.0] }).unwrap();
        headless.wait_idle(timeout).unwrap();
        app.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
        assert!(headless.wait_until(timeout, || {
            headless.advance_ms(17);
            headless.sync_shell();
            app.sync_ui();
            let s = snapshot(&headless);
            !s.document.document_file.busy && s.document.document_file.location.is_some()
        }));
        headless.wait_settled(timeout).unwrap();
        for _ in 0..8 {
            headless.advance_ms(17);
            headless.sync_shell();
            app.sync_ui();
        }
        headless.wait_idle(timeout).unwrap();

        let inv = app.query_inventory().unwrap();
        let resolved = snapshot(&headless).layout_input.resolve([1400., 900.]);
        let work = resolved.work_area;
        let switcher = inv.header.workspace_switcher.expect("header workspace switcher");
        let switcher_strip = [
            (switcher[0] + 10.0).round() as u32,
            (switcher[1] + 2.0).round() as u32,
            (switcher[2] - 20.0).max(16.0).round() as u32,
            4,
        ];
        let (settled_ext, settled_bgra) = headless.readback_composed_bgra8().unwrap();
        let settled_sw = sample_rect(&settled_bgra, settled_ext, switcher_strip);
        let stroke_box = [
            (work.x + work.width * 0.5 - 12.0).round() as u32,
            (work.y + work.height * 0.5 - 12.0).round() as u32,
            24,
            24,
        ];
        let before_stroke_px = sample_rect(&settled_bgra, settled_ext, stroke_box);

        app.dispatch(UiAction::Invoke { command: CommandId::Gallery }).unwrap();
        headless.wait_gallery_ready(timeout).unwrap();
        assert!(headless.wait_until(timeout, || {
            headless.advance_ms(17);
            headless.sync_shell();
            app.sync_ui();
            snapshot(&headless).gallery.screen == ScreenMode::Gallery
                && app.target_rect(TargetQuery::GalleryItem(0)).is_some()
        }));

        headless.presentation().set_mode(PresentationMode::Manual);
        headless.sync_shell();
        app.sync_ui();
        let step_vblank = || {
            let _ = layer_ui_driver::wait::wait_until(
                Duration::from_secs(2),
                &|| {
                    headless.sync_shell();
                    app.sync_ui();
                },
                || headless.presentation().main_frame_callback_pending() || app.ui_settled(),
            );
            let prev_canvas = headless.canvas().presents();
            let prev_ui = app.ui_presents();
            let ui_wanted = headless.presentation().main_frame_callback_pending();
            headless.advance_ms(17);
            headless.tick_vblank_at(headless.controller().clock().now_ns());
            headless.sync_shell();
            app.sync_ui();
            if ui_wanted {
                let _ = layer_ui_driver::wait::wait_until(
                    Duration::from_secs(2),
                    &|| {
                        headless.sync_shell();
                        app.sync_ui();
                    },
                    || app.ui_presents() != prev_ui,
                );
                let target_ui = app.ui_presents();
                let _ = layer_ui_driver::wait::wait_until(
                    Duration::from_secs(2),
                    &|| {
                        headless.sync_shell();
                        app.sync_ui();
                    },
                    || {
                        app.shared.composed_chrome.latest().is_some_and(|frame| {
                            frame.revision >= target_ui
                                && frame.feedback != 0
                                && headless.presentation().committed_main_feedback() >= frame.feedback
                        })
                    },
                );
            } else {
                let _ = layer_ui_driver::wait::wait_until(
                    Duration::from_millis(40),
                    &|| {},
                    || headless.canvas().presents() != prev_canvas,
                );
            }
            app.sync_ui();
        };

        let tile = rect_center(app.target_rect(TargetQuery::GalleryItem(0)).unwrap());
        headless.pointer_click(tile);
        headless.sync_shell();
        app.sync_ui();

        let mut arrived = false;
        let mut sw_samples: Vec<[f32; 3]> = Vec::new();
        let mut record_sw = |samples: &mut Vec<[f32; 3]>| {
            let (ext, bgra) = headless.readback_composed_bgra8().unwrap();
            let sw = sample_rect(&bgra, ext, switcher_strip);
            arrived |= max_delta(sw, settled_sw) <= 4.0;
            if arrived { samples.push(sw); }
            arrived
        };
        assert!((0..400).any(|_| {
            step_vblank();
            record_sw(&mut sw_samples) && !app.shared.composed_chrome.canvas_idle()
        }), "{theme:?}: the panels arrive and the canvas takes the place of its preview");

        let center = [work.x + work.width * 0.5, work.y + work.height * 0.5];
        let pen = |phase, position_logical, pressure| {
            headless.inject(HeadlessEvent::Pen {
                phase,
                position_logical,
                pressure,
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                tool: PenTool::Pen,
            });
        };
        pen(PenPhase::Down, [center[0] - 10.0, center[1]], 0.8);
        headless.sync_shell();
        app.sync_ui();
        step_vblank();
        record_sw(&mut sw_samples);
        for i in 1..=5 {
            pen(PenPhase::Move, [center[0] - 10.0 + i as f32 * 4.0, center[1]], 0.8);
            headless.sync_shell();
            app.sync_ui();
            step_vblank();
            record_sw(&mut sw_samples);
        }
        pen(PenPhase::Up, [center[0] + 10.0, center[1]], 0.0);
        headless.inject(HeadlessEvent::PenLeave);
        headless.sync_shell();
        app.sync_ui();
        for _ in 0..30 {
            step_vblank();
            record_sw(&mut sw_samples);
        }

        let (after_ext, after_bgra) = headless.readback_composed_bgra8().unwrap();
        let after_stroke_px = sample_rect(&after_bgra, after_ext, stroke_box);
        let stroke_delta = max_delta(after_stroke_px, before_stroke_px);
        let drift = sw_samples.iter().map(|sw| max_delta(*sw, settled_sw)).fold(0.0f32, f32::max);
        if stroke_delta < 40.0 {
            failures.push(format!("{theme:?}: the stroke did not land (delta={stroke_delta:.1}, before={before_stroke_px:?}, after={after_stroke_px:?})"));
        }
        if drift > 4.0 {
            failures.push(format!("{theme:?}: the switcher's glass moved by {drift:.1} after it arrived"));
        }

        headless.close();
        std::fs::remove_dir_all(directory).unwrap();
    }
    assert!(failures.is_empty(), "Drawing while a drawing opens:\n{}", failures.join("\n"));
}

#[test]
fn glass_stays_continuous_when_panning_paper_across_window_edges_1px() {
    let sample_rect = |bgra: &[u8], extent: [u32; 2], r: [u32; 4]| -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut count = 0.0f32;
        for y in r[1]..(r[1] + r[3]).min(extent[1]) {
            for x in r[0]..(r[0] + r[2]).min(extent[0]) {
                let i = ((y * extent[0] + x) * 4) as usize;
                sum[0] += bgra[i + 2] as f32;
                sum[1] += bgra[i + 1] as f32;
                sum[2] += bgra[i] as f32;
                count += 1.0;
            }
        }
        assert!(count > 0.0, "empty sample rect {r:?} in {extent:?}");
        [sum[0] / count, sum[1] / count, sum[2] / count]
    };
    let max_delta = |a: [f32; 3], b: [f32; 3]| -> f32 {
        (a[0] - b[0]).abs().max((a[1] - b[1]).abs()).max((a[2] - b[2]).abs())
    };

    let mut failures = Vec::new();
    for theme in [Theme::Light, Theme::Dark] {
        let directory = unique_workspaces_dir(&format!("window-edge-1px-{theme:?}"));
        let roots = layer_ui_owner::StorageRoots::within(&directory.join("storage"));
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_refresh_hz(60.)
                .with_workspaces_dir(roots.workspaces())
                .with_settings_path(roots.settings())
                .with_storage_roots(roots.clone()),
        )
        .unwrap();
        let timeout = Duration::from_secs(30);
        headless.wait_gallery_ready(timeout).unwrap();
        let app = headless.app();
        let new_btn = app.target_rect(TargetQuery::GalleryNew).expect("+ New button");
        headless.pointer_click(rect_center(new_btn));
        assert!(headless.wait_until(timeout, || {
            headless.advance_frame();
            snapshot(&headless).document.new_drawing.is_some()
        }));
        let nd_id = snapshot(&headless).document.new_drawing.as_ref().unwrap().id;
        app.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::PaperColor }).unwrap();
        app.dispatch(UiAction::NewDrawing {
            id: nd_id,
            action: layer_ui::NewDrawingAction::PaperColorValue {
                color: layer_core::color::RgbColor::new(
                    layer_core::color::RgbSpace::Srgb,
                    [35.0 / 255.0, 95.0 / 255.0, 195.0 / 255.0, 1.0],
                )
                .unwrap(),
            },
        })
        .unwrap();
        app.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::UsePaperColor }).unwrap();
        app.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::Create }).unwrap();
        headless.wait_ready(timeout).unwrap();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        let layout = layer_ui::WorkspacePreset::Painter.layout(snapshot(&headless).settings.platform);
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState { layout, ..Default::default() }),
        })
        .unwrap();
        for _ in 0..3 {
            app.dispatch(UiAction::Invoke { command: CommandId::ZoomIn }).unwrap();
        }
        headless.wait_settled(timeout).unwrap();
        headless.wait_idle(timeout).unwrap();

        let inv = app.query_inventory().unwrap();
        let resolved = snapshot(&headless).layout_input.resolve([1400., 900.]);
        let work = resolved.work_area;
        let switcher = inv.header.workspace_switcher.expect("header workspace switcher");
        let slider = resolved.groups.iter()
            .find(|g| g.bounds.x < work.x && g.bounds.height > 100.0)
            .expect("Sketch left slider dock");
        let switcher_strip = [
            (switcher[0] + 10.0).round() as u32,
            (switcher[1] + 2.0).round() as u32,
            (switcher[2] - 20.0).max(16.0).round() as u32,
            4,
        ];
        let slider_strip = [
            (slider.bounds.x + 2.0).round() as u32,
            (slider.bounds.y + 40.0).round() as u32,
            4,
            (slider.bounds.height - 80.0).max(24.0).round() as u32,
        ];

        headless.presentation().set_mode(PresentationMode::Manual);
        headless.sync_shell();
        app.sync_ui();
        let step_vblank = || {
            let prev_canvas = headless.canvas().presents();
            headless.advance_ms(17);
            headless.tick_vblank_at(headless.controller().clock().now_ns());
            headless.sync_shell();
            app.sync_ui();
            let _ = layer_ui_driver::wait::wait_until(
                Duration::from_millis(120),
                &|| {
                    headless.sync_shell();
                    app.sync_ui();
                },
                || headless.canvas().presents() != prev_canvas,
            );
            app.sync_ui();
        };
        let drag_pos = [work.x + work.width * 0.5, work.y + work.height * 0.5];
        let scroll_and_present = |delta: [f32; 2]| scroll_until_shown(&headless, step_vblank, drag_pos, delta);

        let before = snapshot(&headless).camera.document_to_surface();
        scroll_and_present([1.0, 1.0]);
        let after = snapshot(&headless).camera.document_to_surface();
        let scale_x = after[4] - before[4];
        let scale_y = after[5] - before[5];
        assert!(scale_x.abs() > 0.1 && scale_y.abs() > 0.1, "{theme:?}: scroll did not move camera: ({scale_x}, {scale_y})");

        let pan_to = |target_tx: f32, target_ty: f32| {
            let cur = snapshot(&headless).camera.document_to_surface();
            let dx = (target_tx - cur[4]) / scale_x;
            let dy = (target_ty - cur[5]) / scale_y;
            if dx.abs() > 0.01 || dy.abs() > 0.01 {
                scroll_and_present([dx, dy]);
            }
            for _ in 0..4 {
                step_vblank();
            }
        };

        pan_to(-100.0, -10.0);
        let mut top_samples = Vec::new();
        if let Some((ext, bgra)) = headless.readback_composed_bgra8() {
            top_samples.push(sample_rect(&bgra, ext, switcher_strip));
        }
        for _ in 0..56 {
            scroll_and_present([0.0, 1.0 / scale_y]);
            if let Some((ext, bgra)) = headless.readback_composed_bgra8() {
                top_samples.push(sample_rect(&bgra, ext, switcher_strip));
            }
        }
        let top_span = max_delta(*top_samples.first().unwrap(), *top_samples.last().unwrap());
        let (top_max, top_idx) = top_samples.windows(2).enumerate()
            .map(|(i, w)| (max_delta(w[1], w[0]), i))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        if top_span < 40.0 || top_max > 13.0 || !top_span.is_finite() || !top_max.is_finite() {
            failures.push(format!("{theme:?} top y=0: span={top_span:.1} max_1px={top_max:.1} at step {top_idx}"));
        }

        pan_to(-10.0, -100.0);
        let mut left_samples = Vec::new();
        if let Some((ext, bgra)) = headless.readback_composed_bgra8() {
            left_samples.push(sample_rect(&bgra, ext, slider_strip));
        }
        for _ in 0..56 {
            scroll_and_present([1.0 / scale_x, 0.0]);
            if let Some((ext, bgra)) = headless.readback_composed_bgra8() {
                left_samples.push(sample_rect(&bgra, ext, slider_strip));
            }
        }
        let left_span = max_delta(*left_samples.first().unwrap(), *left_samples.last().unwrap());
        let (left_max, left_idx) = left_samples.windows(2).enumerate()
            .map(|(i, w)| (max_delta(w[1], w[0]), i))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        if left_span < 25.0 || left_max > 13.0 || !left_span.is_finite() || !left_max.is_finite() {
            failures.push(format!("{theme:?} left x=0: span={left_span:.1} max_1px={left_max:.1} at step {left_idx}"));
        }

        headless.close();
        std::fs::remove_dir_all(directory).unwrap();
    }
    assert!(failures.is_empty(), "Window-edge 1px pan regressions:\n{}", failures.join("\n"));
}

#[test]
fn paintbrush_ctrl_z_at_pen_lift_undoes_stroke() {
    use ctk_headless::{PenPhase, PenTool};
    use layer_core::DefaultBrushPreset;
    use layer_ui::BrushSettingsAction;
    let idle = Duration::from_secs(30);
    let viewport = [1280u32, 800];
    let refresh_hz = 120u32;
    let samples = 240u32;
    let dir = unique_workspaces_dir("paintbrush-ctrl-z-at-pen-lift");
    let roots = layer_ui_owner::StorageRoots::within(&dir);
    let headless = HeadlessApp::launch(
        HeadlessAppConfig::default()
            .with_initial_size(viewport)
            .with_form_factor(ctk_runtime::platform::FormFactor::Tablet)
            .with_refresh_hz(f64::from(refresh_hz))
            .with_workspaces_dir(roots.workspaces())
            .with_storage_roots(roots),
    )
    .unwrap();
    headless.open_new_drawing_from_gallery(idle).unwrap();
    let app = headless.app();
    let photo = dir.join("photo.png");
    let row: Vec<u8> = (0..1200u32).flat_map(|x| [(x * 255 / 1200) as u8, 120, 255 - (x * 255 / 1200) as u8]).collect();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&photo).unwrap()), 1200, 800);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap().into_stream_writer().unwrap();
    for _ in 0..800 {
        std::io::Write::write_all(&mut writer, &row).unwrap();
    }
    writer.finish().unwrap();
    assert_eq!(app.open_photo(photo).unwrap(), [1200, 800]);
    headless.wait_idle(idle).unwrap();
    app.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    app.dispatch(UiAction::Invoke { command: CommandId::FitCanvas }).unwrap();
    app.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    app.dispatch(UiAction::SetBrushSize { value: 256.0 }).unwrap();
    app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    let before = headless.wait_compiled(idle).unwrap();
    headless.wait_settled(idle).unwrap();
    let center = [viewport[0] as f32 * 0.5, viewport[1] as f32 * 0.49];
    assert!(!app.blocks_canvas([center[0] + 155.0, center[1]]));
    let crop = |headless: &HeadlessApp| {
        let ([width, height], image) = headless.readback_canvas_bgra8().expect("presented viewport");
        let x = center[0].round() as usize - 171;
        let y = center[1].round() as usize - 91;
        assert!(x + 210 <= width as usize && y + 182 <= height as usize);
        (y..y + 182)
            .flat_map(|row| {
                let start = (row * width as usize + x) * 4;
                image[start..start + 210 * 4].iter().copied()
            })
            .collect::<Vec<u8>>()
    };
    let original = crop(&headless);
    let base_revision = before.document_revision;
    let mut frame = 0u64;
    for i in 0..=samples {
        let current_ns = u64::from(i) * 1_000_000_000 / u64::from(samples);
        if i != 0 {
            let prev_ns = u64::from(i - 1) * 1_000_000_000 / u64::from(samples);
            headless.advance_ns(current_ns - prev_ns);
        }
        let angle = i as f32 * std::f32::consts::TAU / samples as f32;
        headless.inject(HeadlessEvent::Pen {
            phase: if i == 0 { PenPhase::Down } else if i == samples { PenPhase::Up } else { PenPhase::Move },
            position_logical: [center[0] + 155.0 * angle.cos(), center[1] + 75.0 * angle.sin()],
            pressure: if i == samples { 0.0 } else { 1.0 },
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            tool: PenTool::Pen,
        });
        let next_frame = u64::from(refresh_hz) * current_ns / 1_000_000_000;
        if next_frame != frame {
            headless.sync_shell();
            frame = next_frame;
        }
    }
    headless.inject(HeadlessEvent::PenLeave);
    headless.sync_shell();
    headless.key_press(KeyEvent {
        keysym: 0x007a,
        utf8: String::new(),
        modifiers: KeyModifiers { ctrl: true, ..Default::default() },
    });
    headless.sync_shell();
    let undone = headless.wait_idle(idle).unwrap();
    let after = crop(&headless);
    let remaining = original
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.as_chunks::<4>().0.iter())
        .filter(|(a, b)| a != b)
        .count();
    let snapshot = app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
    let redo_enabled = snapshot.commands.iter().find(|c| c.id == CommandId::Redo).map(|c| c.enabled);
    headless.close();
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(undone.document_revision, base_revision + 2);
    assert_eq!(remaining, 0);
    assert_eq!(undone.layer_labels, before.layer_labels);
    assert_eq!(redo_enabled, Some(true));
}

#[test]
fn zoomed_paint_open_has_no_surround_grey_seam_at_panel_borders() {
    use layer_ui::gallery::ScreenMode;

    let mut seam_frames = Vec::new();
    for theme in [Theme::Light, Theme::Dark] {
        let directory = unique_workspaces_dir(&format!("paint-zoom-seam-{theme:?}"));
        let roots = layer_ui_owner::StorageRoots::within(&directory.join("storage"));
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_refresh_hz(60.)
                .with_workspaces_dir(roots.workspaces())
                .with_settings_path(roots.settings())
                .with_storage_roots(roots.clone()),
        )
        .unwrap();
        let timeout = Duration::from_secs(30);
        headless.wait_gallery_ready(timeout).unwrap();
        let app = headless.app();
        let new_btn = app.target_rect(TargetQuery::GalleryNew).expect("+ New button");
        headless.pointer_click(rect_center(new_btn));
        assert!(headless.wait_until(timeout, || {
            headless.advance_frame();
            snapshot(&headless).document.new_drawing.is_some()
        }));
        let nd_id = snapshot(&headless).document.new_drawing.as_ref().unwrap().id;
        app.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::PaperColor }).unwrap();
        app.dispatch(UiAction::NewDrawing {
            id: nd_id,
            action: layer_ui::NewDrawingAction::PaperColorValue {
                color: layer_core::color::RgbColor::new(
                    layer_core::color::RgbSpace::Srgb,
                    [35.0 / 255.0, 95.0 / 255.0, 195.0 / 255.0, 1.0],
                )
                .unwrap(),
            },
        })
        .unwrap();
        app.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::UsePaperColor }).unwrap();
        app.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::Create }).unwrap();
        headless.wait_ready(timeout).unwrap();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        let layout = layer_ui::WorkspacePreset::Illustrator.layout(snapshot(&headless).settings.platform);
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState { layout, ..Default::default() }),
        })
        .unwrap();
        for _ in 0..7 {
            app.dispatch(UiAction::Invoke { command: CommandId::ZoomIn }).unwrap();
        }
        headless.wait_idle(timeout).unwrap();
        app.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
        assert!(headless.wait_until(timeout, || {
            headless.advance_ms(17);
            headless.sync_shell();
            app.sync_ui();
            let s = snapshot(&headless);
            !s.document.document_file.busy && s.document.document_file.location.is_some()
        }));
        headless.wait_settled(timeout).unwrap();
        for _ in 0..10 {
            headless.advance_ms(17);
            headless.sync_shell();
            app.sync_ui();
        }
        headless.wait_idle(timeout).unwrap();

        let resolved = snapshot(&headless).layout_input.resolve([1400., 900.]);
        let work = resolved.work_area;
        let status = resolved.status;
        let opening_x0 = work.x.round() as u32;
        let opening_y0 = work.y.round() as u32;
        let opening_x1 = (work.x + work.width).round() as u32;
        let opening_y1 = (work.y + work.height).max(status.y + status.height).round() as u32;
        let surround = snapshot(&headless).settings.palette_for(theme).bg.0;

        app.dispatch(UiAction::Invoke { command: CommandId::Gallery }).unwrap();
        headless.wait_gallery_ready(timeout).unwrap();
        assert!(headless.wait_until(timeout, || {
            headless.advance_ms(17);
            headless.sync_shell();
            app.sync_ui();
            snapshot(&headless).gallery.screen == ScreenMode::Gallery
                && app.target_rect(TargetQuery::GalleryItem(0)).is_some()
        }));

        headless.presentation().set_mode(PresentationMode::Manual);
        headless.sync_shell();
        app.sync_ui();
        let step_vblank = || {
            let _ = layer_ui_driver::wait::wait_until(
                Duration::from_secs(2),
                &|| { headless.sync_shell(); app.sync_ui(); },
                || headless.presentation().main_frame_callback_pending() || app.ui_settled(),
            );
            let prev_canvas = headless.canvas().presents();
            let prev_ui = app.ui_presents();
            let ui_wanted = headless.presentation().main_frame_callback_pending();
            headless.advance_ms(17);
            headless.tick_vblank_at(headless.controller().clock().now_ns());
            headless.sync_shell();
            app.sync_ui();
            if ui_wanted {
                let _ = layer_ui_driver::wait::wait_until(
                    Duration::from_secs(2),
                    &|| { headless.sync_shell(); app.sync_ui(); },
                    || app.ui_presents() != prev_ui,
                );
                let target_ui = app.ui_presents();
                let _ = layer_ui_driver::wait::wait_until(
                    Duration::from_secs(2),
                    &|| { headless.sync_shell(); app.sync_ui(); },
                    || {
                        app.shared.composed_chrome.latest().is_some_and(|frame| {
                            frame.revision >= target_ui
                                && frame.feedback != 0
                                && headless.presentation().committed_main_feedback() >= frame.feedback
                        })
                    },
                );
            } else {
                let _ = layer_ui_driver::wait::wait_until(
                    Duration::from_millis(40),
                    &|| {},
                    || headless.canvas().presents() != prev_canvas,
                );
            }
            app.sync_ui();
        };

        let tile = rect_center(app.target_rect(TargetQuery::GalleryItem(0)).unwrap());
        let t_start = headless.controller().clock().now_ns();
        headless.pointer_click(tile);
        headless.sync_shell();
        app.sync_ui();

        let is_surround = |r: u8, g: u8, b: u8| {
            [r, g, b].iter().zip(surround).all(|(shown, expected)| shown.abs_diff(expected) <= 6)
        };
        let is_blue_paper = |r: u8, g: u8, b: u8| {
            r.abs_diff(35) <= 25 && g.abs_diff(95) <= 25 && b.abs_diff(195) <= 25
        };
        let mut last_seq = headless.canvas().presents();
        let mid_y = (work.y + work.height * 0.5).round() as u32;
        let mid_x = (work.x + work.width * 0.5).round() as u32;
        for _ in 0..50 {
            step_vblank();
            let seq = headless.canvas().presents();
            let ms = (headless.controller().clock().now_ns() - t_start) / 1_000_000;
            if seq != last_seq && let Some((ext, bgra)) = headless.readback_composed_bgra8() {
                last_seq = seq;
                if !(300..=700).contains(&ms) {
                    continue;
                }
                let px = |x: u32, y: u32| -> (u8, u8, u8) {
                    let i = ((y * ext[0] + x) * 4) as usize;
                    (bgra[i + 2], bgra[i + 1], bgra[i])
                };
                let right_grey: Vec<u32> = ((opening_x1.saturating_sub(32))..(opening_x1 + 4).min(ext[0]))
                    .filter(|&x| {
                        let (r, g, b) = px(x, mid_y);
                        is_surround(r, g, b)
                    })
                    .collect();
                let left_grey: Vec<u32> = (opening_x0..(opening_x0 + 32).min(ext[0]))
                    .filter(|&x| {
                        let (r, g, b) = px(x, mid_y);
                        is_surround(r, g, b)
                    })
                    .collect();
                let top_grey: Vec<u32> = (opening_y0..(opening_y0 + 32).min(ext[1]))
                    .filter(|&y| {
                        let (r, g, b) = px(mid_x, y);
                        is_surround(r, g, b)
                    })
                    .collect();
                let mut seen_blue_then_grey = false;
                let mut split_picture_bottom = false;
                for y in opening_y0..(ext[1] - 2) {
                    let (r, g, b) = px(mid_x, y);
                    if is_surround(r, g, b) {
                        seen_blue_then_grey = true;
                    } else if seen_blue_then_grey && is_blue_paper(r, g, b) {
                        split_picture_bottom = true;
                        break;
                    }
                }
                let late_bottom_grey: Vec<u32> = if ms >= 460 {
                    (opening_y1.saturating_sub(32)..opening_y1)
                        .filter(|&y| {
                            let (r, g, b) = px(mid_x, y);
                            is_surround(r, g, b)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                if !right_grey.is_empty()
                    || !left_grey.is_empty()
                    || !top_grey.is_empty()
                    || split_picture_bottom
                    || !late_bottom_grey.is_empty()
                {
                    seam_frames.push(format!(
                        "{theme:?} {ms}ms: right_grey={right_grey:?} left_grey={left_grey:?} top_grey={top_grey:?} split_bottom={split_picture_bottom} late_bottom_grey={late_bottom_grey:?}"
                    ));
                }
            }
        }
        headless.close();
        std::fs::remove_dir_all(directory).unwrap();
    }
    assert!(seam_frames.is_empty(), "Surround grey seams along panel borders during zoomed Paint open:\n{}", seam_frames.join("\n"));
}

#[test]
fn switcher_keeps_surround_step_and_drops_step_over_paper_in_1px_steps() {
    let sample_rect = |bgra: &[u8], extent: [u32; 2], r: [u32; 4]| -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut count = 0.0f32;
        for y in r[1]..(r[1] + r[3]).min(extent[1]) {
            for x in r[0]..(r[0] + r[2]).min(extent[0]) {
                let i = ((y * extent[0] + x) * 4) as usize;
                sum[0] += bgra[i + 2] as f32;
                sum[1] += bgra[i + 1] as f32;
                sum[2] += bgra[i] as f32;
                count += 1.0;
            }
        }
        [sum[0] / count, sum[1] / count, sum[2] / count]
    };
    let max_delta = |a: [f32; 3], b: [f32; 3]| -> f32 {
        (a[0] - b[0]).abs().max((a[1] - b[1]).abs()).max((a[2] - b[2]).abs())
    };
    let mut failures = Vec::new();
    for theme in [Theme::Light, Theme::Dark] {
        let directory = unique_workspaces_dir(&format!("switcher-surround-step-{theme:?}"));
        let roots = layer_ui_owner::StorageRoots::within(&directory.join("storage"));
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_refresh_hz(60.)
                .with_workspaces_dir(roots.workspaces())
                .with_settings_path(roots.settings())
                .with_storage_roots(roots.clone()),
        )
        .unwrap();
        let timeout = Duration::from_secs(30);
        headless.wait_gallery_ready(timeout).unwrap();
        let app = headless.app();
        let new_btn = app.target_rect(TargetQuery::GalleryNew).expect("+ New button");
        headless.pointer_click(rect_center(new_btn));
        assert!(headless.wait_until(timeout, || {
            headless.advance_frame();
            snapshot(&headless).document.new_drawing.is_some()
        }));
        let nd_id = snapshot(&headless).document.new_drawing.as_ref().unwrap().id;
        app.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::PaperColor }).unwrap();
        app.dispatch(UiAction::NewDrawing {
            id: nd_id,
            action: layer_ui::NewDrawingAction::PaperColorValue {
                color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [1.0, 1.0, 1.0, 1.0]).unwrap(),
            },
        })
        .unwrap();
        app.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::UsePaperColor }).unwrap();
        app.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::Create }).unwrap();
        headless.wait_ready(timeout).unwrap();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        let layout = layer_ui::WorkspacePreset::Painter.layout(snapshot(&headless).settings.platform);
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState { layout, ..Default::default() }),
        })
        .unwrap();
        for _ in 0..3 {
            app.dispatch(UiAction::Invoke { command: CommandId::ZoomIn }).unwrap();
        }
        headless.wait_settled(timeout).unwrap();
        headless.wait_idle(timeout).unwrap();

        let inv = app.query_inventory().unwrap();
        let resolved = snapshot(&headless).layout_input.resolve([1400., 900.]);
        let work = resolved.work_area;
        let sw = inv.header.workspace_switcher.expect("header workspace switcher");
        let sw_left = [(sw[0] + 10.0).round() as u32, (sw[1] + 2.0).round() as u32, 16, 4];
        let sw_right = [(sw[0] + sw[2] - 28.0).round() as u32, (sw[1] + 2.0).round() as u32, 16, 4];

        headless.presentation().set_mode(PresentationMode::Manual);
        headless.sync_shell();
        app.sync_ui();
        let step_vblank = || {
            let prev = headless.canvas().presents();
            headless.advance_ms(17);
            headless.tick_vblank_at(headless.controller().clock().now_ns());
            headless.sync_shell();
            app.sync_ui();
            let _ = layer_ui_driver::wait::wait_until(
                Duration::from_millis(120),
                &|| { headless.sync_shell(); app.sync_ui(); },
                || headless.canvas().presents() != prev,
            );
            app.sync_ui();
        };
        let drag_pos = [work.x + work.width * 0.5, work.y + work.height * 0.5];
        let scroll_and_present = |delta: [f32; 2]| scroll_until_shown(&headless, step_vblank, drag_pos, delta);

        let before = snapshot(&headless).camera.document_to_surface();
        scroll_and_present([1.0, 1.0]);
        let after = snapshot(&headless).camera.document_to_surface();
        let (sx, sy) = (after[4] - before[4], after[5] - before[5]);
        let pan_to = |tx: f32, ty: f32| {
            let cur = snapshot(&headless).camera.document_to_surface();
            scroll_and_present([(tx - cur[4]) / sx, (ty - cur[5]) / sy]);
            for _ in 0..4 { step_vblank(); }
        };

        pan_to(-100.0, 100.0);
        let (ext, bgra) = headless.readback_composed_bgra8().unwrap();
        let over_surround = sample_rect(&bgra, ext, sw_right);
        let mut samples = vec![over_surround];
        for step in 0..140 {
            let ty = 100.0 - (step + 1) as f32;
            let cur = snapshot(&headless).camera.document_to_surface();
            scroll_and_present([0.0, (ty - cur[5]) / sy]);
            let (ext, bgra) = headless.readback_composed_bgra8().unwrap();
            samples.push(sample_rect(&bgra, ext, sw_right));
        }
        let over_paper = *samples.last().unwrap();
        let (max_1px, max_idx) = samples.windows(2).enumerate()
            .map(|(i, w)| (max_delta(w[1], w[0]), i))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        if max_1px > 13.0 {
            failures.push(format!("{theme:?}: discontinuous white-paper pan max_1px={max_1px:.1} at step {max_idx}"));
        }

        pan_to(sw[0] + sw[2] * 0.5, -100.0);
        let (ext, bgra) = headless.readback_composed_bgra8().unwrap();
        let half_left = sample_rect(&bgra, ext, sw_left);
        let half_right = sample_rect(&bgra, ext, sw_right);

        let palette = snapshot(&headless).settings.palette_for(theme);
        let bg = palette.bg.0.map(|v| f32::from(v) / 255.0);
        let panel_rest = palette.glass.panel.composite(bg)[0] * 255.0;
        let (want_surround, want_paper) = match theme {
            Theme::Light => (210.0f32, 255.0f32),
            Theme::Dark => (panel_rest, 148.0f32),
        };
        if (over_surround[0] - want_surround).abs() > 3.0 {
            failures.push(format!("{theme:?} surround shifted: {over_surround:.1?} (want {want_surround:.0})"));
        }
        if (over_paper[0] - want_paper).abs() > 3.0 {
            failures.push(format!("{theme:?} over white paper shifted: {over_paper:.1?} (want {want_paper:.0})"));
        }
        if (half_left[0] - want_surround).abs() > 3.5 {
            failures.push(format!("{theme:?} half-covered surround side shifted: {half_left:.1?} (want {want_surround:.0})"));
        }
        if (half_right[0] - want_paper).abs() > 3.5 {
            failures.push(format!("{theme:?} half-covered paper side shifted: {half_right:.1?} (want {want_paper:.0})"));
        }
        headless.close();
        std::fs::remove_dir_all(directory).unwrap();
    }
    assert!(failures.is_empty(), "Switcher surround-step regressions:\n{}", failures.join("\n"));
}

#[test]
fn edit_last_stroke_oil_paint_size_and_strength_in_both_themes() {
    use ctk_headless::{MouseButton, PenPhase, PenTool};
    use layer_core::DefaultBrushPreset;
    let timeout = Duration::from_secs(30);

    for theme in [Theme::Light, Theme::Dark] {
        let tag = match theme { Theme::Light => "light", Theme::Dark => "dark" };
        let dir = unique_workspaces_dir(&format!("edit-last-oil-{tag}"));
        let roots = layer_ui_owner::StorageRoots::within(&dir);
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_workspaces_dir(roots.workspaces())
                .with_storage_roots(roots),
        )
        .expect("launch headless app");
        headless.open_new_drawing_from_gallery(timeout).expect("new drawing ready");
        let app = headless.app();
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        app.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::HogFlat as u32 }).unwrap();
        app.dispatch(UiAction::SetColor { rgba: [0.82, 0.14, 0.08, 1.0] }).unwrap();

        let snap = || app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        assert!(
            headless.wait_until(timeout, || {
                headless.advance_frame();
                headless.sync_shell();
                app.query_owner().is_ok_and(|q| q.paint_ready)
                    && snap().settings.theme == theme
                    && snap().brush.brush.preset == DefaultBrushPreset::HogFlat as u32
            }),
            "{tag}: Oil Paint ready"
        );

        let blank_canvas = app.readback_canvas().unwrap().bytes;
        let area = headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical;
        let x0 = (area[0] + area[2] * 0.4).round() as f32;
        let y0 = (area[1] + area[3] * 0.5).round() as f32;
        let pen = |phase, pos| {
            headless.inject(HeadlessEvent::Pen {
                phase,
                position_logical: pos,
                pressure: 0.85,
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                tool: PenTool::Pen,
            });
        };
        pen(PenPhase::Down, [x0, y0]);
        headless.advance_ms(16);
        headless.sync_shell();
        for step in 1..=8 {
            let t = step as f32 / 8.0;
            pen(PenPhase::Move, [x0 + 220.0 * t, y0 + 24.0 * (t * std::f32::consts::PI).sin()]);
            headless.advance_ms(16);
            headless.sync_shell();
        }
        pen(PenPhase::Up, [x0 + 220.0, y0]);
        headless.wait_settled(timeout).unwrap();
        let orig_canvas = app.readback_canvas().unwrap().bytes;
        assert_ne!(orig_canvas, blank_canvas, "{tag}: Oil Paint stroke must draw onto canvas");

        app.dispatch(UiAction::Invoke { command: CommandId::EditLastStroke }).unwrap();
        let slider_rect = |author_id: &str| -> Option<([f32; 4], Option<String>)> {
            let tree = headless.accessibility().latest_tree()?;
            let (_, node) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author_id))?;
            let bounds = node.bounds()?;
            Some((
                [
                    bounds.x0 as f32,
                    bounds.y0 as f32,
                    (bounds.x1 - bounds.x0) as f32,
                    (bounds.y1 - bounds.y0) as f32,
                ],
                node.label().map(str::to_owned),
            ))
        };
        assert!(
            headless.wait_until(Duration::from_secs(10), || {
                headless.advance_frame();
                headless.sync_shell();
                snap()
                    .commands
                    .iter()
                    .any(|c| c.id == CommandId::EditLastStroke && c.selected)
                    && slider_rect("tool-setting-size-slider").is_some()
                    && slider_rect("tool-setting-flow-slider").is_some()
            }),
            "{tag}: Edit last stroke command selected with Brush size and Strength sliders"
        );

        let (size_rect, size_label) = slider_rect("tool-setting-size-slider").unwrap();
        let (flow_rect, flow_label) = slider_rect("tool-setting-flow-slider").unwrap();
        assert_eq!(size_label.as_deref(), Some("Brush size"), "{tag}: size slider label");
        assert_eq!(flow_label.as_deref(), Some("Strength"), "{tag}: strength slider label");

        let drag_slider_to = |rect: [f32; 4], fraction: f32| {
            let mid_y = rect[1] + rect[3] * 0.5;
            let start = [rect[0] + rect[2] * 0.5, mid_y];
            let end = [rect[0] + rect[2] * fraction, mid_y];
            headless.pointer_move(start);
            headless.sync_shell();
            headless.pointer_press(MouseButton::Primary, start);
            headless.sync_shell();
            for step in 1..=6 {
                let t = step as f32 / 6.0;
                headless.pointer_move([start[0] + (end[0] - start[0]) * t, mid_y]);
                headless.advance_ms(16);
                headless.sync_shell();
            }
            headless.pointer_release(MouseButton::Primary, end);
            headless.advance_frame();
            headless.sync_shell();
        };

        drag_slider_to(size_rect, 0.85);
        headless.wait_settled(timeout).unwrap();
        let mut after_size = Vec::new();
        assert!(
            headless.wait_until(timeout, || {
                headless.advance_ms(16);
                headless.sync_shell();
                after_size = app.readback_canvas().unwrap().bytes;
                after_size != orig_canvas
            }),
            "{tag}: canvas must follow Oil Paint Brush size edit"
        );

        drag_slider_to(flow_rect, 0.15);
        headless.wait_settled(timeout).unwrap();
        assert!(
            headless.wait_until(timeout, || {
                headless.advance_ms(16);
                headless.sync_shell();
                let after_strength = app.readback_canvas().unwrap().bytes;
                after_strength != after_size && after_strength != orig_canvas
            }),
            "{tag}: canvas must follow Oil Paint Strength edit"
        );

        headless.close();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn edit_last_stroke_600_move_slider_drag_publication_parity() {
    use ctk_headless::{MouseButton, PenPhase, PenTool};
    use layer_core::DefaultBrushPreset;
    let timeout = Duration::from_secs(30);

    const REFRESHES: u64 = 300;
    let run_drag = |preset: DefaultBrushPreset, start_size: f32, tag: &str| -> (u64, u64, u64, u64) {
        let dir = unique_workspaces_dir(&format!("edit-last-600-{tag}"));
        let config = HeadlessAppConfig::default()
            .with_initial_size([1400, 900])
            .with_refresh_hz(60.0)
            .with_presentation_mode(PresentationMode::Manual)
            .with_stepped_loops()
            .with_workspaces_dir(dir.clone());
        let headless = HeadlessApp::launch(config).expect("launch headless app");
        let ready = headless.wait_ready(timeout).expect("ready");
        let mut vblank = headless.tick_vblank();
        let app = headless.app();
        app.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
        app.dispatch(UiAction::SetBrushSize { value: start_size }).unwrap();
        app.dispatch(UiAction::SetColor { rgba: [0.82, 0.14, 0.08, 1.0] }).unwrap();

        let snap = || app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        let period = headless.clock().period_ns();
        let step_vblank = |vblank: &mut u64| {
            let target_ns = *vblank + period;
            let now = headless.clock().now_ns();
            if target_ns > now {
                headless.advance_ns(target_ns - now);
            }
            headless.controller().advance_to_next_deadline();
            *vblank = headless.tick_vblank_at(target_ns);
            let _ = quiesce(&headless);
        };
        assert!(headless.wait_until(timeout, || {
            step_vblank(&mut vblank);
            app.query_owner().is_ok_and(|q| q.paint_ready) && snap().brush.brush.preset == preset as u32
        }));

        let area = ready.work_area_logical;
        let x0 = (area[0] + area[2] * 0.4).round() as f32;
        let y0 = (area[1] + area[3] * 0.5).round() as f32;
        let pen = |phase, pos| {
            headless.inject(HeadlessEvent::Pen {
                phase,
                position_logical: pos,
                pressure: 0.85,
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                tool: PenTool::Pen,
            });
        };
        pen(PenPhase::Down, [x0, y0]);
        step_vblank(&mut vblank);
        for step in 1..=10 {
            let t = step as f32 / 10.0;
            pen(PenPhase::Move, [x0 + 240.0 * t, y0 + 20.0 * (t * std::f32::consts::PI).sin()]);
            step_vblank(&mut vblank);
        }
        pen(PenPhase::Up, [x0 + 240.0, y0]);
        for _ in 0..4 { step_vblank(&mut vblank); }

        app.dispatch(UiAction::Invoke { command: CommandId::EditLastStroke }).unwrap();
        let slider_rect = || -> Option<[f32; 4]> {
            let tree = headless.accessibility().latest_tree()?;
            let (_, node) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("tool-setting-size-slider"))?;
            let b = node.bounds()?;
            Some([b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32])
        };
        assert!(headless.wait_until(Duration::from_secs(10), || {
            step_vblank(&mut vblank);
            snap().commands.iter().any(|c| c.id == CommandId::EditLastStroke && c.selected)
                && slider_rect().is_some()
        }));
        let rect = slider_rect().unwrap();
        let mid_y = rect[1] + rect[3] * 0.5;
        let start = [rect[0] + rect[2] * 0.5, mid_y];
        headless.pointer_move(start);
        headless.pointer_press(MouseButton::Primary, start);
        step_vblank(&mut vblank);
        let before_q = quiesce(&headless);
        let start_frames = before_q.frames_rendered;
        let stats = before_q.stats;
        let start_candidates = stats.lock().unwrap().presented_live_candidates;
        let start_presents = headless.canvas().presents();
        let start_ui = app.ui_presents();

        for r in 0..REFRESHES {
            for sub in 0..2 {
                let i = r * 2 + sub + 1;
                let phase = (i as f32 / 50.0) * std::f32::consts::PI;
                let frac = 0.5 + 0.3 * phase.sin();
                headless.pointer_move([rect[0] + rect[2] * frac, mid_y]);
                if sub == 0 {
                    headless.advance_ns(period / 2);
                    headless.controller().advance_to_next_deadline();
                    headless.sync_shell();
                }
            }
            step_vblank(&mut vblank);
        }
        let drag_frames = app.query_owner().unwrap().frames_rendered.saturating_sub(start_frames);
        let candidates = stats.lock().unwrap().presented_live_candidates.saturating_sub(start_candidates);
        let ui_presents = app.ui_presents() - start_ui;
        headless.pointer_release(MouseButton::Primary, start);
        for _ in 0..8 { step_vblank(&mut vblank); }

        let presents = headless.canvas().presents().saturating_sub(start_presents);
        headless.close();
        let _ = std::fs::remove_dir_all(dir);
        (presents, drag_frames, candidates, ui_presents)
    };

    let gpen @ (_, gpen_frames, ..) = run_drag(DefaultBrushPreset::GPen, 32.0, "gpen");
    let (oil_presents, oil_frames, oil_candidates, _) = run_drag(DefaultBrushPreset::HogFlat, 110.0, "oil");
    eprintln!(
        "600-move size drag: G-Pen (presents, canvas submissions, presented candidates, UI presents) {gpen:?}; Oil Paint presents={oil_presents} canvas submissions={oil_frames} presented candidates={oil_candidates}",
    );
    let allowed = REFRESHES * 98 / 100..=REFRESHES * 110 / 100;
    assert!(allowed.contains(&gpen_frames), "G-Pen submitted {gpen_frames} canvas frames over {REFRESHES} refreshes, outside {allowed:?}");
    assert!(oil_candidates > 1, "Oil Paint previews must be presented during the drag, before release: {oil_candidates}");
    assert!(oil_frames <= 600 && oil_presents <= 600, "Oil Paint published more frames than moves: frames={oil_frames} presents={oil_presents}");
}

#[test]
fn fast_pinch_with_staggered_lifts_quick_pinches_to_fit() {
    use ctk_headless::InputPhase;
    let config = HeadlessAppConfig::default().with_initial_size([1600, 1000]).with_refresh_hz(120.)
        .with_presentation_mode(PresentationMode::Manual).with_stepped_loops();
    let headless = HeadlessApp::launch(config).unwrap();
    let ready = headless.wait_ready(Duration::from_secs(240)).unwrap();
    let [x, y] = rect_center(ready.work_area_logical.map(|v| v as f32));
    let app = headless.app();
    let mut vblank = headless.tick_vblank();
    let mut failures = Vec::new();
    for stagger_frames in [0usize, 1, 2, 3, 5, 7, 9, 11] {
        app.dispatch(UiAction::SetRotation { rotation: std::f32::consts::FRAC_PI_2 }).unwrap();
        app.dispatch(UiAction::Invoke { command: CommandId::FitCanvas }).unwrap();
        let fit = quiesce(&headless);
        app.dispatch(UiAction::SetRotation { rotation: 1.1 }).unwrap();
        app.dispatch(UiAction::SetZoom { zoom: fit.camera_zoom * 6. }).unwrap();
        let prior = quiesce(&headless);
        let mut spread = [200f32, 200f32];
        let touch = |slot: i32, phase, spread: f32| {
            headless.inject(HeadlessEvent::Touch { slot, phase, position_logical: [x + if slot == 0 { -spread } else { spread }, y] });
        };
        touch(0, InputPhase::Down, spread[0]);
        touch(1, InputPhase::Down, spread[1]);
        vblank = refresh(&headless, vblank).0;
        for _ in 0..12 {
            spread = spread.map(|s| s - 10.);
            touch(0, InputPhase::Move, spread[0]);
            touch(1, InputPhase::Move, spread[1]);
            vblank = refresh(&headless, vblank).0;
        }
        touch(0, InputPhase::Up, spread[0]);
        for _ in 0..stagger_frames {
            vblank = refresh(&headless, vblank).0;
            spread[1] -= 10.;
            touch(1, InputPhase::Move, spread[1]);
        }
        touch(1, InputPhase::Up, spread[1]);
        for _ in 0..80 { vblank = refresh(&headless, vblank).0; }
        let settled = quiesce(&headless);
        if (settled.camera_zoom / fit.camera_zoom - 1.).abs() >= 1e-3 {
            failures.push((stagger_frames, prior.camera_zoom, settled.camera_zoom));
        }
    }
    headless.close();
    assert!(failures.is_empty(), "fast pinch did not quick-pinch to fit, as (stagger frames, zoom before, settled zoom): {failures:?}");
}

#[test]
fn outside_file_leave_fades_gallery_over_live_canvas_through_mid_fade_resize_without_hiding_cards() {
    use ctk_runtime::services::FileChoice;
    use layer_ui::gallery::ScreenMode;
    use layer_ui_owner::FileHandle;

    let sample_rect = |bgra: &[u8], extent: [u32; 2], r: [u32; 4]| -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut count = 0.0f32;
        let x1 = (r[0] + r[2]).min(extent[0]);
        let y1 = (r[1] + r[3]).min(extent[1]);
        for y in r[1].min(y1)..y1 {
            for x in r[0].min(x1)..x1 {
                let i = ((y * extent[0] + x) * 4) as usize;
                sum[0] += bgra[i + 2] as f32;
                sum[1] += bgra[i + 1] as f32;
                sum[2] += bgra[i] as f32;
                count += 1.0;
            }
        }
        assert!(count > 0.0, "empty sample rect {r:?} in {extent:?}");
        [sum[0] / count, sum[1] / count, sum[2] / count]
    };

    let directory = unique_workspaces_dir("outside-canvas-fade");
    let roots = layer_ui_owner::StorageRoots::within(&directory.join("storage"));
    let outside_path = directory.join("OutsidePattern.png");
    let (pw, ph) = (512u32, 384u32);
    let mut pixels = Vec::with_capacity((pw * ph * 4) as usize);
    for _y in 0..ph {
        for x in 0..pw {
            let rgba = if x < pw / 2 { [225u8, 30, 50, 255] } else { [30u8, 215, 60, 255] };
            pixels.extend_from_slice(&rgba);
        }
    }
    let preview = layer_core::package::preview::Preview::from_rgba([pw, ph], pixels.into()).unwrap();
    std::fs::write(&outside_path, preview.encoded().as_ref()).unwrap();

    let headless = HeadlessApp::launch(
        HeadlessAppConfig::default()
            .with_initial_size([1280, 800])
            .with_refresh_hz(60.)
            .with_workspaces_dir(roots.workspaces())
            .with_settings_path(roots.settings())
            .with_storage_roots(roots.clone()),
    )
    .unwrap();
    let timeout = Duration::from_secs(30);
    headless.wait_gallery_ready(timeout).unwrap();
    let app = headless.app();
    let new_btn = app.target_rect(TargetQuery::GalleryNew).expect("+ New button");
    headless.pointer_click(rect_center(new_btn));
    assert!(headless.wait_until(timeout, || {
        headless.advance_frame();
        snapshot(&headless).document.new_drawing.is_some()
    }));
    let nd_id = snapshot(&headless).document.new_drawing.as_ref().unwrap().id;
    app.dispatch(UiAction::NewDrawing { id: nd_id, action: layer_ui::NewDrawingAction::PaperColor }).unwrap();
    app.dispatch(UiAction::NewDrawing {
        id: nd_id,
        action: layer_ui::NewDrawingAction::PaperColorValue {
            color: layer_core::color::RgbColor::new(
                layer_core::color::RgbSpace::Srgb,
                [30.0 / 255.0, 95.0 / 255.0, 235.0 / 255.0, 1.0],
            )
            .unwrap(),
        },
    })
    .unwrap();
    for action in [
        layer_ui::NewDrawingAction::UsePaperColor,
        layer_ui::NewDrawingAction::Paper,
        layer_ui::NewDrawingAction::PickPaper { id: Some(layer_core::paper::NO_TEXTURE.into()) },
        layer_ui::NewDrawingAction::UsePaper,
        layer_ui::NewDrawingAction::Create,
    ] {
        app.dispatch(UiAction::NewDrawing { id: nd_id, action }).unwrap();
    }
    headless.wait_ready(timeout).unwrap();
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    app.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
    assert!(headless.wait_until(timeout, || {
        headless.advance_ms(17);
        headless.sync_shell();
        app.sync_ui();
        let s = snapshot(&headless);
        !s.document.document_file.busy && s.document.document_file.location.is_some()
    }));
    app.dispatch(UiAction::Invoke { command: CommandId::CloseDocument }).unwrap();
    headless.wait_gallery_ready(timeout).unwrap();
    assert!(headless.wait_until(timeout, || {
        headless.advance_ms(17);
        headless.sync_shell();
        app.sync_ui();
        snapshot(&headless).gallery.screen == ScreenMode::Gallery
            && app.target_rect(TargetQuery::GalleryItem(0)).is_some()
    }));

    let gallery_count_before_png = snapshot(&headless).gallery.items.len();
    headless.services().answer(FileChoice::Selected(vec![FileHandle::local(&outside_path)]));
    app.dispatch(UiAction::Invoke { command: CommandId::OpenDocument }).unwrap();
    assert!(headless.wait_until(timeout, || {
        headless.advance_ms(17);
        headless.sync_shell();
        app.sync_ui();
        let s = snapshot(&headless);
        s.gallery.screen == ScreenMode::Canvas && !s.document.document_file.busy
    }));
    let after_png = snapshot(&headless);
    assert_eq!(after_png.document.document_file.origin, layer_ui::DocumentOrigin::GalleryPending);
    assert_eq!(after_png.gallery.items.len(), gallery_count_before_png);
    let outside_capy = directory.join("OutsidePattern.capy");
    headless.services().answer(FileChoice::Selected(vec![FileHandle::local(&outside_capy)]));
    app.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs }).unwrap();
    assert!(headless.wait_until(timeout, || {
        headless.advance_ms(17);
        headless.sync_shell();
        app.sync_ui();
        let s = snapshot(&headless);
        outside_capy.is_file()
            && !s.document.document_file.busy
            && s.document.document_file.status != layer_ui::SaveStatus::Saving
    }));
    headless.services().answer(FileChoice::Selected(vec![FileHandle::local(&outside_capy)]));
    app.dispatch(UiAction::Invoke { command: CommandId::OpenDocument }).unwrap();
    assert!(headless.wait_until(timeout, || {
        headless.advance_ms(17);
        headless.sync_shell();
        app.sync_ui();
        let s = snapshot(&headless);
        s.gallery.screen == ScreenMode::Canvas
            && s.document.document_file.origin == layer_ui::DocumentOrigin::External
            && s.document.document_file.location.is_some()
            && !s.document.document_file.busy
    }));
    headless.wait_ready(timeout).unwrap();
    headless.wait_settled(timeout).unwrap();
    headless.wait_idle(timeout).unwrap();

    let pattern_contrast = |bgra: &[u8], ext: [u32; 2]| -> (f32, [f32; 3], [f32; 3]) {
        let cx = ext[0] / 2;
        let cy = ext[1] / 2;
        let left = sample_rect(bgra, ext, [cx.saturating_sub(110), cy.saturating_sub(20), 60, 40]);
        let right = sample_rect(bgra, ext, [cx + 50, cy.saturating_sub(20), 60, 40]);
        let contrast = (left[0] - left[1]) + (right[1] - right[0]);
        (contrast, left, right)
    };
    let (ext0, bgra0) = headless.readback_composed_bgra8().unwrap();
    let (settled_contrast, left0, right0) = pattern_contrast(&bgra0, ext0);
    assert!(
        settled_contrast > 220.0,
        "external patterned artwork must render vividly before leaving: contrast={settled_contrast:.1} left={left0:?} right={right0:?}"
    );

    headless.presentation().set_mode(PresentationMode::Manual);
    headless.sync_shell();
    app.sync_ui();
    let step_vblank = || {
        let _ = layer_ui_driver::wait::wait_until(
            Duration::from_secs(2),
            &|| {
                headless.sync_shell();
                app.sync_ui();
            },
            || headless.presentation().main_frame_callback_pending() || app.ui_settled(),
        );
        let prev_canvas = headless.canvas().presents();
        let prev_ui = app.ui_presents();
        let ui_wanted = headless.presentation().main_frame_callback_pending();
        headless.advance_ms(17);
        headless.tick_vblank_at(headless.controller().clock().now_ns());
        headless.sync_shell();
        app.sync_ui();
        if ui_wanted {
            let _ = layer_ui_driver::wait::wait_until(
                Duration::from_secs(2),
                &|| {
                    headless.sync_shell();
                    app.sync_ui();
                },
                || app.ui_presents() != prev_ui,
            );
            let target_ui = app.ui_presents();
            let _ = layer_ui_driver::wait::wait_until(
                Duration::from_secs(2),
                &|| {
                    headless.sync_shell();
                    app.sync_ui();
                },
                || {
                    app.shared.composed_chrome.latest().is_some_and(|frame| {
                        frame.revision >= target_ui
                            && frame.feedback != 0
                            && headless.presentation().committed_main_feedback() >= frame.feedback
                    })
                },
            );
        } else {
            let _ = layer_ui_driver::wait::wait_until(
                Duration::from_millis(40),
                &|| {},
                || headless.canvas().presents() != prev_canvas,
            );
        }
        app.sync_ui();
    };

    app.dispatch(UiAction::Invoke { command: CommandId::Gallery }).unwrap();
    headless.sync_shell();
    app.sync_ui();

    let mut last_seq = headless.canvas().presents();
    let mut frames = Vec::new();
    let mut resized_at = None;
    let mut settled_frame = None;
    for step in 0..80 {
        if step == 5 {
            headless.resize([1040, 680], 1.0, false);
            headless.sync_shell();
            app.sync_ui();
            resized_at = Some(step);
        }
        step_vblank();
        let seq = headless.canvas().presents();
        let chrome = app.shared.composed_chrome.latest();
        let covered = chrome.as_ref().is_some_and(|f| f.covers_canvas);
        let hides = chrome.as_ref().is_some_and(|f| f.hides_content);
        if seq != last_seq && let Some((ext, bgra)) = headless.readback_composed_bgra8() {
            last_seq = seq;
            frames.push((step, ext, covered, hides, bgra));
            if covered && ext == [1040, 680] && settled_frame.is_none() {
                settled_frame = Some(frames.len() - 1);
                break;
            }
        }
    }
    let settled_idx = settled_frame.expect("outside-file leave must settle on resized gallery");
    assert!(resized_at.is_some());
    assert!(settled_idx >= 5, "expected multi-frame fade before settle, got {settled_idx} frames");

    let card0_rect = app.target_rect(TargetQuery::GalleryItem(0)).expect("unrelated first card rect after settle");
    let card0_sample = [
        (card0_rect[0] + card0_rect[2] * 0.25).round() as u32,
        (card0_rect[1] + card0_rect[3] * 0.2).round() as u32,
        (card0_rect[2] * 0.5).max(8.0).round() as u32,
        (card0_rect[3] * 0.35).max(8.0).round() as u32,
    ];
    let (_, settled_ext, _, _, ref settled_bgra) = frames[settled_idx];
    let settled_card0 = sample_rect(settled_bgra, settled_ext, card0_sample);
    assert!(
        settled_card0[2] - settled_card0[0] > 80.0,
        "unrelated first Gallery card must be vivid blue when settled: {settled_card0:?}"
    );

    let mut saw_pre_resize_artwork = false;
    let mut saw_post_resize_artwork = false;
    let mut saw_post_resize_blue_card = false;
    let mut dropped_below_artwork = false;
    for (idx, (step, ext, covered, hides, bgra)) in frames.iter().enumerate() {
        let (contrast, left, right) = pattern_contrast(bgra, *ext);
        if !*covered {
            assert!(
                !*hides,
                "frame {idx} (step {step}, ext {ext:?}) hid live canvas before Gallery covered it"
            );
            if contrast < 8.0 {
                dropped_below_artwork = true;
            } else {
                assert!(
                    !dropped_below_artwork,
                    "frame {idx} (step {step}) flashed grey and then restored artwork: contrast={contrast:.1} left={left:?} right={right:?}"
                );
            }
            if idx < 4 {
                assert!(
                    contrast > 60.0,
                    "early outside-file fade frame {idx} (step {step}) lost patterned artwork (grey canvas flash): contrast={contrast:.1} left={left:?} right={right:?}"
                );
                saw_pre_resize_artwork = true;
            } else if *ext == [1040, 680] && idx + 3 < settled_idx && contrast > 8.0 {
                saw_post_resize_artwork = true;
            }
        }
        if *ext == [1040, 680] && idx >= settled_idx.saturating_sub(6) {
            let card = sample_rect(bgra, *ext, card0_sample);
            assert!(
                card[2] - card[0] > 15.0,
                "post-resize frame {idx} (step {step}) hid unrelated first card: card={card:?}"
            );
            saw_post_resize_blue_card = true;
        }
    }
    assert!(saw_pre_resize_artwork, "must observe patterned artwork on pre-resize fade frames");
    assert!(saw_post_resize_artwork, "must observe patterned artwork after mid-fade resize until Gallery covers it");
    assert!(saw_post_resize_blue_card, "must observe unrelated first card visible during post-resize fade");

    headless.close();
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn the_font_drawer_changes_the_words_with_one_tap_and_shows_fonts_in_their_own_letters() {
    use layer_ui::{PreferenceAction, PreferenceId, PreferenceValue, TextAction, UiLanguage};
    let shots = std::env::var_os("LAYER_TEST_ARTIFACTS").map(|dir| std::path::PathBuf::from(dir).join("font-drawer"));
    if let Some(shots) = &shots { std::fs::create_dir_all(shots).unwrap(); }
    for phone in [false, true] {
        let mut config = HeadlessAppConfig::default().with_initial_size(if phone { [360, 740] } else { [1600, 1000] }).with_scale(if phone { 2.0 } else { 1.0 });
        if phone { config = config.with_form_factor(ctk_runtime::platform::FormFactor::Phone); }
        let headless = HeadlessApp::launch(config).unwrap();
        headless.wait_ready(Duration::from_secs(30)).unwrap();
        let app = headless.app();
        let view = || {
            let snapshot = app.shared.model.snapshot.load_full();
            let picker = snapshot.as_ref().as_ref()?.brush_settings.as_ref()?.drawer_picker.clone();
            picker.filter(|picker| picker.picker == layer_ui::DrawerPicker::Fonts)
        };
        let worn = || view().and_then(|view| view.rows.iter().find(|row| row.item.selected).map(|row| row.item.label.to_string()));
        let until = |what: &str, done: &dyn Fn() -> bool| assert!(headless.wait_until(Duration::from_secs(30), || {
            headless.advance_frame();
            app.sync_ui();
            done()
        }), "phone {phone}: {what}");
        let named = |label: &str, role: Role| headless.accessibility().latest_tree().and_then(|tree| tree.nodes.into_iter()
            .filter(|(_, node)| node.label() == Some(label) && node.role() == role)
            .filter_map(|(_, node)| node.bounds()).max_by(|one, other| one.y0.total_cmp(&other.y0)));
        let tap = |label: &str, role: Role| {
            until(label, &|| named(label, role).is_some());
            let place = named(label, role).unwrap();
            headless.pointer_click([((place.x0 + place.x1) * 0.5) as f32, ((place.y0 + place.y1) * 0.5) as f32]);
        };
        let shows_letters = |label: &str| named(label, Role::ListItem).is_some_and(|row| {
            let ([width, _], pixels) = headless.readback_composed_bgra8().unwrap();
            let scale = if phone { 2. } else { 1. };
            let at = |x: f64, y: f64| pixels.get(((y * scale) as usize * width as usize + (x * scale) as usize) * 4 + 1).copied().unwrap_or_default();
            let ground = at(row.x0 + 12., row.y0 + 3.);
            (8..36).flat_map(|y| (12..90).map(move |x| (x, y))).filter(|&(x, y)| at(row.x0 + f64::from(x), row.y0 + f64::from(y)).abs_diff(ground) > 90).count() > 40
        });
        let shot = |name: &str| {
            for _ in 0..40 { headless.advance_ms(16); app.query_owner().unwrap(); app.sync_ui(); }
            headless.wait_settled(Duration::from_secs(20)).unwrap();
            if let Some(shots) = &shots { write_window_png(&headless, &shots.join(format!("{}-{name}.png", if phone { "phone" } else { "desktop" }))); }
        };
        app.dispatch(UiAction::Text { action: TextAction::New }).unwrap();
        app.dispatch(UiAction::Text { action: TextAction::Paste { text: "Boom!".into() } }).unwrap();
        shot("words");
        tap("Comic Neue", Role::Button);
        until("the drawer opens", &|| view().is_some_and(|view| !view.rows.is_empty()));
        for theme in [Theme::Light, Theme::Dark] {
            app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
            for font in ["Comic Neue", "Capy TroubleSide", "Bangers"] { until(font, &|| shows_letters(font)); }
            shot(&format!("{theme:?}"));
        }
        tap("Bangers", Role::ListItem);
        until("the tapped font is worn", &|| worn().as_deref() == Some("Bangers"));
        shot("tapped");
        for language in [UiLanguage::German, UiLanguage::Japanese, UiLanguage::English] {
            let at = UiLanguage::ALL.iter().position(|known| *known == language).unwrap() as u32 + 1;
            app.dispatch(UiAction::Preferences { action: PreferenceAction::Edit { id: PreferenceId::Language, value: PreferenceValue::Choice(at) } }).unwrap();
            until("the letters stay", &|| shows_letters("Bangers"));
            shot(&format!("{language:?}"));
        }
        let caret = || snapshot(&headless).text_typing.as_ref().as_ref().map(|typing| typing.caret_rect);
        for action in [TextAction::Fonts { beside: None, layer: None }, TextAction::SelectAll] { app.dispatch(UiAction::Text { action }).unwrap(); }
        until("the drawer closes", &|| view().is_none());
        let before = caret();
        app.dispatch(UiAction::Text { action: TextAction::Paste { text: "도망쳐!".into() } }).unwrap();
        until("the Korean words are drawn", &|| caret() != before);
        app.dispatch(UiAction::Text { action: TextAction::Fonts { beside: None, layer: None } }).unwrap();
        until("Korean words open the Korean fonts", &|| view().is_some_and(|view| view.sets.iter().any(|set| set.selected && &*set.label == "Korean")));
        shot("korean");
    }
}

#[test]
fn speech_balloon_journey_renders_cleanly_in_light_and_dark_themes() {
    use ctk_headless::MouseButton;
    use layer_ui::{BalloonAction, BalloonShape, CustomizationAction, TextAction};
    let shots = std::env::var_os("LAYER_TEST_ARTIFACTS").map(|dir| std::path::PathBuf::from(dir).join("balloon-journey"));
    if let Some(shots) = &shots { std::fs::create_dir_all(shots).unwrap(); }
    let headless = HeadlessApp::launch(
        HeadlessAppConfig::default().with_initial_size([1600, 1000]).with_scale(1.0),
    ).unwrap();
    headless.wait_ready(Duration::from_secs(30)).unwrap();
    let app = headless.app();
    let area = headless.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical;
    let until = |what: &str, done: &dyn Fn() -> bool| assert!(headless.wait_until(Duration::from_secs(30), || {
        headless.advance_frame();
        app.sync_ui();
        done()
    }), "{what}");
    let drag = |from: [f32; 2], to: [f32; 2]| {
        headless.pointer_press(MouseButton::Primary, from);
        for step in 1..=6 {
            headless.advance_ms(16);
            let t = step as f32 / 6.0;
            headless.pointer_move([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t]);
            app.sync_ui();
        }
        headless.pointer_release(MouseButton::Primary, to);
        for _ in 0..10 {
            headless.advance_ms(16);
            app.query_owner().unwrap();
            app.sync_ui();
        }
    };
    let shot = |name: &str| {
        for _ in 0..30 { headless.advance_ms(16); app.query_owner().unwrap(); app.sync_ui(); }
        headless.wait_settled(Duration::from_secs(20)).unwrap();
        if let Some(shots) = &shots { write_window_png(&headless, &shots.join(format!("{name}.png"))); }
    };

    app.dispatch(UiAction::Invoke { command: CommandId::Balloon }).unwrap();
    until("balloon tool settings offer margin and size", &|| {
        let snap = snapshot(&headless);
        snap.brush.tool_settings.iter().any(|s| s.id == "balloon_margin")
            && snap.brush.tool_settings.iter().any(|s| s.id == "size")
    });
    dispatch_offered(app, UiAction::SetToolSetting { id: "size".into(), value: 26.0 });

    let ax = area[0] as f32;
    let ay = area[1] as f32;
    let aw = area[2] as f32;
    let ah = area[3] as f32;
    drag([ax + aw * 0.14, ay + ah * 0.22], [ax + aw * 0.44, ay + ah * 0.48]);
    until("typing opens inside new balloon", &|| snapshot(&headless).text_typing.is_some());
    app.dispatch(UiAction::Text { action: TextAction::Paste { text: "We have been over this ridge twice already!".into() } }).unwrap();
    until("balloon words lay out", &|| {
        snapshot(&headless).text_typing.as_ref().as_ref().is_some_and(|t| t.words.contains("ridge"))
    });
    app.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
    until("Balloon selected bar shows approved controls", &|| {
        let snap = snapshot(&headless);
        snap.canvas_bar.as_ref().as_ref().is_some_and(|bar| {
            let labels: Vec<&str> = bar.items.iter().map(|i| i.label.as_ref()).collect();
            labels == ["Edit Text", "Add Tail", "Fit to words", "Margin 13 px", "Edit points"]
        })
    });

    app.dispatch(UiAction::Customize {
        action: CustomizationAction::SetPanelVisible { panel: Panel::Properties, visible: true },
    }).unwrap();
    until("Properties panel shows Balloon section", &|| {
        let snap = snapshot(&headless);
        ["balloon_margin_mode", "balloon_size", "balloon_lines", "balloon_words", "balloon_body_shape", "balloon_tail_kind"]
            .iter()
            .all(|k| snap.document.layer_properties.controls.iter().any(|c| c.key == *k))
    });

    app.dispatch(UiAction::Invoke { command: CommandId::Balloon }).unwrap();
    until("balloon tool ready for second balloon", &|| {
        snapshot(&headless).brush.tool_settings.iter().any(|s| s.id == "balloon_margin")
    });
    dispatch_offered(app, UiAction::Balloon { action: BalloonAction::SetShape { shape: BalloonShape::Cloud } });
    drag([ax + aw * 0.54, ay + ah * 0.24], [ax + aw * 0.84, ay + ah * 0.50]);
    until("typing opens inside cloud balloon", &|| snapshot(&headless).text_typing.is_some());
    app.dispatch(UiAction::Text { action: TextAction::Paste { text: "Wait for me at the pond!".into() } }).unwrap();
    until("cloud balloon words lay out", &|| {
        snapshot(&headless).text_typing.as_ref().as_ref().is_some_and(|t| t.words.contains("pond"))
    });
    app.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
    until("cloud balloon selected with Balloon bar", &|| {
        snapshot(&headless).canvas_bar.as_ref().as_ref().is_some_and(|bar| bar.items.len() == 5)
    });

    for (theme, name) in [(Theme::Light, "balloon-app-light"), (Theme::Dark, "balloon-app-dark")] {
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        shot(name);
    }
}

#[test]
fn speech_balloon_scales_at_800x600_and_4960x7016_in_light_theme() {
    use ctk_headless::MouseButton;
    use layer_ui::{BalloonAction, BalloonShape, TextAction};
    let shots = std::env::var_os("LAYER_TEST_ARTIFACTS").map(|dir| std::path::PathBuf::from(dir).join("balloon-journey"));
    if let Some(shots) = &shots { std::fs::create_dir_all(shots).unwrap(); }
    let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);

    for ([doc_w, doc_h], name) in [([800u32, 600u32], "balloon-light-800x600"), ([4960, 7016], "balloon-light-4960x7016")] {
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default().with_initial_size([1440, 960]).with_scale(1.0),
        ).unwrap();
        headless.wait_ready(Duration::from_secs(30)).unwrap();
        let app = headless.app();
        let project = layer_ui::NewDocumentOptions { extent: [doc_w, doc_h], ..Default::default() }.project(&loc).unwrap();
        app.open_project(project).unwrap();
        app.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
        app.dispatch(UiAction::Invoke { command: CommandId::FitCanvas }).unwrap();
        for _ in 0..15 { headless.advance_ms(16); app.query_owner().unwrap(); app.sync_ui(); }
        headless.wait_settled(Duration::from_secs(20)).unwrap();

        let until = |what: &str, done: &dyn Fn() -> bool| assert!(headless.wait_until(Duration::from_secs(30), || {
            headless.advance_frame();
            app.sync_ui();
            done()
        }), "{name}: {what}");
        let doc_pt = |u: f64, v: f64| -> [f32; 2] {
            let [a, b, c, d, x, y] = snapshot(&headless).camera.document_to_surface();
            let (u, v) = (u as f32, v as f32);
            [a * u + c * v + x, b * u + d * v + y]
        };
        let click = |u: f64, v: f64| {
            let pt = doc_pt(u, v);
            headless.pointer_press(MouseButton::Primary, pt);
            headless.advance_ms(16);
            headless.pointer_release(MouseButton::Primary, pt);
            for _ in 0..12 { headless.advance_ms(16); app.query_owner().unwrap(); app.sync_ui(); }
        };
        let drag = |from: [f64; 2], to: [f64; 2]| {
            let p0 = doc_pt(from[0], from[1]);
            let p1 = doc_pt(to[0], to[1]);
            headless.pointer_press(MouseButton::Primary, p0);
            for step in 1..=8 {
                headless.advance_ms(16);
                let t = step as f32 / 8.0;
                headless.pointer_move([p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t]);
                app.sync_ui();
            }
            headless.pointer_release(MouseButton::Primary, p1);
            for _ in 0..12 { headless.advance_ms(16); app.query_owner().unwrap(); app.sync_ui(); }
        };

        let (dw, dh) = (f64::from(doc_w), f64::from(doc_h));
        let em = (dw.min(dh) / 16.0).round().max(8.0);

        app.dispatch(UiAction::Invoke { command: CommandId::Balloon }).unwrap();
        until("balloon tool active", &|| snapshot(&headless).brush.tool_settings.iter().any(|s| s.id == "balloon_margin"));
        let (cx, cy) = (dw * 0.27, dh * 0.22);
        click(cx, cy);
        until("typing in clicked oval", &|| snapshot(&headless).text_typing.is_some());
        app.dispatch(UiAction::Text { action: TextAction::Paste { text: "Look!".into() } }).unwrap();
        until("clicked oval words lay out", &|| snapshot(&headless).text_typing.as_ref().as_ref().is_some_and(|t| t.words.contains("Look")));
        app.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
        until("clicked oval selected", &|| snapshot(&headless).canvas_bar.as_ref().as_ref().is_some_and(|b| b.items.len() == 5));

        let mid = [cx + 0.279 * em, cy + 2.264 * em];
        drag(mid, [mid[0] + 1.1 * em, mid[1] + 0.1 * em]);
        app.dispatch(UiAction::Invoke { command: CommandId::EditPoints }).unwrap();
        for _ in 0..8 { headless.advance_ms(16); app.query_owner().unwrap(); app.sync_ui(); }
        drag([cx, cy - 1.6 * em], [cx, cy - 2.15 * em]);

        app.dispatch(UiAction::Invoke { command: CommandId::Balloon }).unwrap();
        until("balloon tool for cloud", &|| snapshot(&headless).brush.tool_settings.iter().any(|s| s.id == "balloon_margin"));
        dispatch_offered(app, UiAction::Balloon { action: BalloonAction::SetShape { shape: BalloonShape::Cloud } });
        drag([dw * 0.54, dh * 0.10], [dw * 0.90, dh * 0.34]);
        until("typing in cloud", &|| snapshot(&headless).text_typing.is_some());
        app.dispatch(UiAction::Text { action: TextAction::Paste { text: "Maybe the bridge is out...".into() } }).unwrap();
        until("cloud words lay out", &|| snapshot(&headless).text_typing.as_ref().as_ref().is_some_and(|t| t.words.contains("bridge")));
        app.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
        until("cloud selected", &|| snapshot(&headless).text_typing.is_none());

        app.dispatch(UiAction::Invoke { command: CommandId::Balloon }).unwrap();
        until("balloon tool for link A", &|| snapshot(&headless).brush.tool_settings.iter().any(|s| s.id == "balloon_margin"));
        dispatch_offered(app, UiAction::Balloon { action: BalloonAction::SetShape { shape: BalloonShape::Oval } });
        drag([dw * 0.08, dh * 0.62], [dw * 0.42, dh * 0.80]);
        until("typing in link A", &|| snapshot(&headless).text_typing.is_some());
        app.dispatch(UiAction::Text { action: TextAction::Paste { text: "Come on!".into() } }).unwrap();
        until("link A words lay out", &|| snapshot(&headless).text_typing.as_ref().as_ref().is_some_and(|t| t.words.contains("Come")));
        app.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
        until("link A done", &|| snapshot(&headless).text_typing.is_none());

        app.dispatch(UiAction::Invoke { command: CommandId::Balloon }).unwrap();
        until("balloon tool for link B", &|| snapshot(&headless).brush.tool_settings.iter().any(|s| s.id == "balloon_margin"));
        dispatch_offered(app, UiAction::Balloon { action: BalloonAction::SetShape { shape: BalloonShape::Rounded } });
        drag([dw * 0.56, dh * 0.65], [dw * 0.90, dh * 0.83]);
        until("typing in link B", &|| snapshot(&headless).text_typing.is_some());
        app.dispatch(UiAction::Text { action: TextAction::Paste { text: "Right behind you!".into() } }).unwrap();
        until("link B words lay out", &|| snapshot(&headless).text_typing.as_ref().as_ref().is_some_and(|t| t.words.contains("behind")));
        app.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
        until("link B selected", &|| snapshot(&headless).canvas_bar.as_ref().as_ref().is_some_and(|b| b.items.len() == 5));

        app.dispatch(UiAction::Balloon { action: BalloonAction::LinkBalloons }).unwrap();
        for _ in 0..6 { headless.advance_ms(16); app.query_owner().unwrap(); app.sync_ui(); }
        click(dw * 0.25, dh * 0.71);
        for _ in 0..12 { headless.advance_ms(16); app.query_owner().unwrap(); app.sync_ui(); }

        click(dw * 0.03, dh * 0.95);
        for _ in 0..30 { headless.advance_ms(16); app.query_owner().unwrap(); app.sync_ui(); }
        headless.wait_settled(Duration::from_secs(20)).unwrap();
        if let Some(shots) = &shots { write_window_png(&headless, &shots.join(format!("{name}.png"))); }
    }
}

#[test]
fn brush_settings_use_picture_colors_toggles_preview_strip_in_light_and_dark() {
    use layer_core::package::archive::{BRUSHES_MIMETYPE, InputMember, crc32, write_archive};
    use layer_core::recipe::{Engine, Part, PictureColor, Recipe, SavedRecipe, Shape, Tip, TipImage, Tool as RecipeTool, When};
    use layer_core::tip_masks::{PictureKind, TipPicture};
    use layer_core::{DefaultBrushPreset, PortableId};
    use layer_ui::brush_pack::{BrushPack, PackedBrush};
    use layer_ui::{BrushSettingsAction, BrushSettingsSection, PictureColorTarget};

    let side = 32u32;
    let mut tip_pixels = vec![0u8; (side * side * 4) as usize];
    for y in 4..28 {
        for x in 4..28 {
            let i = ((y * side + x) * 4) as usize;
            tip_pixels[i..i + 4].copy_from_slice(&[235, 30, 30, 255]);
        }
    }
    let tip_pic = TipPicture { kind: PictureKind::Rgba, width: side, height: side, pixels: tip_pixels };
    let tip_png = layer_core::tip_masks::encode_tip_picture_png(PictureKind::Rgba, side, side, &tip_pic.pixels).unwrap();
    let tip_id = layer_ui::paper_library::sha256_hex(&tip_png);
    let brush_uid = PortableId::from_bytes([0xab; 16]);
    let recipe = Recipe {
        id: brush_uid.to_string(),
        name: "Red Stamp".into(),
        tool: RecipeTool::Brush,
        main: Part {
            id: "main".into(),
            engine: Engine::Stamp,
            settings: Default::default(),
            procreate: Default::default(),
            curves: Default::default(),
            tip: Tip {
                shape: Shape::Images,
                order: None,
                images: vec![TipImage {
                    id: "red".into(),
                    image: tip_id.clone(),
                    color: Some(PictureColor::Picture),
                    when: When::new(),
                    weight: None,
                    rules: Vec::new(),
                }],
                second_color: None,
            },
            texture: None,
            rules: Vec::new(),
        },
        second: None,
        second_color: None,
        controls: Vec::new(),
        info: Default::default(),
        extra: Default::default(),
        source: None,
    };
    let saved_recipe = SavedRecipe::try_from(&recipe).unwrap();
    let pack = BrushPack {
        name: Some("Color Tip Pack".into()),
        sets: Vec::new(),
        brushes: vec![PackedBrush {
            recipe: saved_recipe.clone(),
            name: "Red Stamp".into(),
            base: DefaultBrushPreset::Paintbrush as u32,
            set: None,
            meta: Default::default(),
        }],
        library: None, makes_library: false,
    };
    let manifest_bytes = pack.manifest().unwrap();
    let brush_member = format!("brushes/{}.json", saved_recipe.id().unwrap());
    let image_member = format!("images/{tip_id}.png");
    let pack_entries = [
        ("mimetype", BRUSHES_MIMETYPE.to_vec()),
        ("manifest.json", manifest_bytes),
        (brush_member.as_str(), saved_recipe.text().as_bytes().to_vec()),
        (image_member.as_str(), tip_png),
    ];
    let mut pack_bytes = Vec::new();
    {
        let mut readers: Vec<_> = pack_entries.iter().map(|(_, data)| std::io::Cursor::new(data.as_slice())).collect();
        let mut members: Vec<_> = pack_entries.iter().zip(&mut readers).map(|((name, data), input)| InputMember {
            name,
            length: data.len() as u64,
            crc32: crc32(data),
            input,
        }).collect();
        write_archive(&mut pack_bytes, &mut members, 1 << 20).unwrap();
    }

    for theme in [Theme::Light, Theme::Dark] {
        let dir = unique_workspaces_dir(&format!("picture-colors-{theme:?}"));
        let roots = layer_ui_owner::StorageRoots::within(&dir);
        let headless = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1400, 900])
                .with_workspaces_dir(roots.workspaces())
                .with_storage_roots(roots.clone()),
        )
        .expect("launch headless app");
        headless.open_new_drawing_from_gallery(Duration::from_secs(30)).expect("ready");
        let app = headless.app();
        let snap = || app.shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        assert!(headless.wait_until(Duration::from_secs(15), || {
            headless.advance_frame();
            app.query_owner().is_ok_and(|q| q.workspace_ready && !q.workspace_busy)
        }));
        app.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        assert!(headless.wait_until(Duration::from_secs(10), || {
            headless.advance_frame();
            snap().settings.theme == theme
        }));

        let pack_file = dir.join("color-tip.capybrushes");
        std::fs::write(&pack_file, &pack_bytes).unwrap();
        drop_files_on_canvas(&headless, vec![pack_file]);
        let brush_id = wait_for_dropped_brush_import(
            &headless,
            Duration::from_secs(15),
            &format!("{theme:?}: pack drop"),
            &[],
            &["Red Stamp"],
        )[0];

        app.dispatch(UiAction::SelectBrush { id: brush_id }).unwrap();
        app.dispatch(UiAction::SetColor { rgba: [0.05, 0.15, 0.95, 1.0] }).unwrap();
        app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        app.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Tip } }).unwrap();

        let switch_node = || headless.accessibility().latest_tree().and_then(|tree| {
            tree.nodes.into_iter()
                .find(|(_, node)| node.label() == Some("Use picture colors"))
                .and_then(|(_, node)| node.bounds())
        });
        let strip_red_pixels = || -> Option<usize> {
            let bounds = snap().brush_settings.as_deref()?.bounds;
            let ([width, height], bgra) = headless.readback_composed_bgra8()?;
            let x0 = (bounds.x + 8.0).max(0.0) as u32;
            let x1 = (bounds.x + bounds.width - 8.0).min(width as f32) as u32;
            let y0 = (bounds.y + 36.0).max(0.0) as u32;
            let y1 = (bounds.y + 180.0).min(height as f32) as u32;
            let mut red = 0usize;
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = ((y * width + x) * 4) as usize;
                    let (b, g, r) = (bgra[i], bgra[i + 1], bgra[i + 2]);
                    if r > g.saturating_add(40) && r > b.saturating_add(40) {
                        red += 1;
                    }
                }
            }
            Some(red)
        };

        assert!(headless.wait_until(Duration::from_secs(15), || {
            headless.advance_ms(16);
            headless.sync_shell();
            snap().brush_settings.as_deref().is_some_and(|v| v.pad_in_color)
                && switch_node().is_some()
                && strip_red_pixels().is_some_and(|red| red > 50)
        }), "{theme:?}: preview strip did not show colored red tip; red={:?}", strip_red_pixels());

        let bounds = switch_node().unwrap();
        headless.pointer_click([((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32]);
        assert!(headless.wait_until(Duration::from_secs(15), || {
            headless.advance_ms(16);
            headless.sync_shell();
            snap().brush_settings.as_deref().is_some_and(|v| {
                !v.pad_in_color
                    && v.changes == 1
                    && v.choice(PictureColorTarget::Tip.setting_id()).is_some_and(|c| c.changed)
            }) && strip_red_pixels() == Some(0)
        }), "{theme:?}: turning Use picture colors off did not clear red from preview strip; red={:?}", strip_red_pixels());

        let bounds = switch_node().unwrap();
        headless.pointer_click([((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32]);
        assert!(headless.wait_until(Duration::from_secs(15), || {
            headless.advance_ms(16);
            headless.sync_shell();
            snap().brush_settings.as_deref().is_some_and(|v| v.pad_in_color && v.changes == 0)
                && strip_red_pixels().is_some_and(|red| red > 50)
        }), "{theme:?}: turning Use picture colors back on did not restore red preview strip; red={:?}", strip_red_pixels());

        headless.close();
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn readings_walk_all_seven_jobs_in_light_dark_vertical_and_phones() {
    use ctk::{EdgeInsets, WindowInsets};
    use ctk_runtime::platform::FormFactor;
    use ctk_runtime::state::DisplayRotation;
    use layer_ui::{
        EffectAction, PreferenceAction, PreferenceId, PreferenceValue, TextAction,
        TextFlow, TextLook, TextMove, TextSpan, UiLanguage,
    };

    let shots = std::env::var_os("LAYER_TEST_ARTIFACTS").map(|dir| std::path::PathBuf::from(dir).join("readings"));
    if let Some(shots) = &shots { std::fs::create_dir_all(shots).unwrap(); }

    let pump = |headless: &HeadlessApp, frames: usize| {
        let app = headless.app();
        for _ in 0..frames {
            headless.advance_ms(16);
            app.query_owner().unwrap();
            app.sync_ui();
        }
        headless.wait_settled(Duration::from_secs(20)).unwrap();
    };
    let wait_ink = |headless: &HeadlessApp, work: [f32; 4]| {
        let app = headless.app();
        assert!(headless.wait_until(Duration::from_secs(30), || {
            headless.advance_ms(16);
            let _ = app.query_owner();
            app.sync_ui();
            let ([w, h], px) = headless.readback_composed_bgra8().unwrap();
            let scale = (w as f32 / (work[0] + work[2]).max(1.0)).max(1.0).round() as usize;
            let x0 = ((work[0] + 40.0) as usize * scale).min(w as usize);
            let x1 = ((work[0] + work[2] - 40.0) as usize * scale).min(w as usize);
            let y0 = ((work[1] + 40.0) as usize * scale).min(h as usize);
            let y1 = ((work[1] + work[3] - 40.0) as usize * scale).min(h as usize);
            let mut dark = 0usize;
            for y in (y0..y1).step_by(4) {
                for x in (x0..x1).step_by(4) {
                    let i = (y * w as usize + x) * 4;
                    if px[i] < 120 && px[i + 1] < 120 && px[i + 2] < 120 {
                        dark += 1;
                    }
                }
            }
            dark > 20
        }), "expected text ink drawn on canvas");
    };
    let save_shot = |headless: &HeadlessApp, name: &str| {
        pump(headless, 24);
        if let Some(shots) = &shots { write_window_png(headless, &shots.join(format!("{name}.png"))); }
    };
    let reading_view = |headless: &HeadlessApp| {
        snapshot(headless).text_typing.as_ref().as_ref().and_then(|t| t.reading.clone())
    };
    let type_reading = |headless: &HeadlessApp, text: &str| {
        headless.inject(HeadlessEvent::Ime { ime: ImeEvent { commit: Some(text.into()), ..Default::default() } });
        pump(headless, 16);
    };
    let set_lang = |headless: &HeadlessApp, lang: UiLanguage| {
        let at = UiLanguage::ALL.iter().position(|known| *known == lang).unwrap() as u32 + 1;
        headless.app().dispatch(UiAction::Preferences {
            action: PreferenceAction::Edit { id: PreferenceId::Language, value: PreferenceValue::Choice(at) },
        }).unwrap();
    };
    let clear_doc = |headless: &HeadlessApp| {
        let app = headless.app();
        let _ = app.dispatch(UiAction::Text { action: TextAction::Done });
        let _ = app.dispatch(UiAction::Invoke { command: CommandId::DeleteLayer });
        pump(headless, 8);
    };
    let start_point_text = |headless: &HeadlessApp, at: [f32; 2], flow: TextFlow, size: f32| {
        let app = headless.app();
        app.dispatch(UiAction::Invoke { command: CommandId::Text }).unwrap();
        pump(headless, 4);
        headless.pointer_click(at);
        pump(headless, 10);
        app.dispatch(UiAction::Text { action: TextAction::Look { look: TextLook::Flow(flow) } }).unwrap();
        app.dispatch(UiAction::Text { action: TextAction::Look { look: TextLook::Size(size) } }).unwrap();
        pump(headless, 6);
    };

    let desktop = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1280, 860])).unwrap();
    desktop.wait_ready(Duration::from_secs(30)).unwrap();
    let work = desktop.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical.map(|v| v as f32);
    let app = desktop.app();
    app.dispatch(UiAction::Invoke { command: CommandId::ActualPixels }).unwrap();
    pump(&desktop, 8);
    let center = rect_center(work);

    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    start_point_text(&desktop, [center[0] + 80.0, work[1] + 90.0], TextFlow::Vertical, 96.0);
    app.dispatch(UiAction::Text { action: TextAction::Paste { text: "東京".into() } }).unwrap();
    wait_ink(&desktop, work);
    app.dispatch(UiAction::Text { action: TextAction::SelectAll }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::OpenReading }).unwrap();
    pump(&desktop, 12);
    assert_eq!(reading_view(&desktop).unwrap().base.as_ref(), "東京");
    assert!(reading_view(&desktop).unwrap().vertical);
    type_reading(&desktop, "とう きょう");
    save_shot(&desktop, "01-vertical-tokyo-light");
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    save_shot(&desktop, "02-vertical-tokyo-dark");
    app.dispatch(UiAction::Text { action: TextAction::AcceptReading }).unwrap();
    assert!(reading_view(&desktop).is_none());

    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    clear_doc(&desktop);
    start_point_text(&desktop, [center[0] + 100.0, work[1] + 70.0], TextFlow::Vertical, 88.0);
    app.dispatch(UiAction::Text { action: TextAction::Paste { text: "台灣\n一台轉的".into() } }).unwrap();
    wait_ink(&desktop, work);
    app.dispatch(UiAction::Text { action: TextAction::SelectAll }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::OpenReading }).unwrap();
    pump(&desktop, 10);
    assert_eq!(reading_view(&desktop).unwrap().base.as_ref(), "台灣");
    type_reading(&desktop, "ㄊㄞˊ ㄨㄢ");
    assert_eq!(reading_view(&desktop).unwrap().value.as_ref(), "ㄊㄞˊ ㄨㄢ", "first target must receive typed Zhuyin");
    app.dispatch(UiAction::Text { action: TextAction::ReadingNext }).unwrap();
    pump(&desktop, 10);
    assert_eq!(reading_view(&desktop).unwrap().base.as_ref(), "一台轉的");
    type_reading(&desktop, "ㄧ ㄊㄞˊ ㄓㄨㄢˇ ˙ㄉㄜ");
    assert_eq!(reading_view(&desktop).unwrap().value.as_ref(), "ㄧ ㄊㄞˊ ㄓㄨㄢˇ ˙ㄉㄜ", "second target must receive typed Zhuyin");
    app.dispatch(UiAction::Text { action: TextAction::AcceptReading }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
    save_shot(&desktop, "03-vertical-zhuyin-light");
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    save_shot(&desktop, "04-vertical-zhuyin-dark");

    {
        use layer_core::authored::text::{
            BalloonBody, BalloonBodyKind, BlockAlign, CharStyle, FontDescriptor, Frame, Operand,
            Padding, ParagraphStyle, ReadingLayout, ReadingPair, ReadingSpan, Region, Span,
            SpanBody, Story, TextRange, TextResult, WritingMode,
        };
        use layer_core::authored::vector::{
            Cap, Fill, FillRule, Join, Paint, PaintEntry, PathItem, Record, Stroke, Style,
            VectorObject,
        };
        use layer_core::authored::Affine64;
        use layer_core::color::{RgbColor, RgbSpace};
        use layer_core::{Artwork, Occurrence, OccurrenceContent, PortableId};
        use std::sync::Arc;

        let bubble_geom = Arc::new(
            BalloonBody {
                key: 1,
                frame: [0.0, 0.0, 340.0, 440.0],
                rotation: 0.0,
                pin: [170.0, 220.0],
                scale: 1.0,
                kind: BalloonBodyKind::RoundedRect([100.0; 4]),
            }
            .outline()
            .unwrap()
            .0,
        );
        let white = RgbColor::new(RgbSpace::Srgb, [1.0, 1.0, 1.0, 1.0]).unwrap();
        let black = RgbColor::new(RgbSpace::Srgb, [0.08, 0.08, 0.1, 1.0]).unwrap();
        let bubble_style = Arc::new(Style::new(vec![
            PaintEntry::Fill(Fill { paint: Paint::color(white), unknown: None }),
            PaintEntry::Stroke(Stroke {
                paint: Paint::color(black),
                width: 4.0,
                cap: Cap::Round,
                join: Join::Round,
                miter_limit: Stroke::DEFAULT_MITER_LIMIT,
                profile: None,
                ink_profile: None,
                unknown: None,
            }),
        ]));
        let place = Affine64([1.0, 0.0, 0.0, 1.0, 630.0, 280.0]);
        let obj = VectorObject::default();
        let path_id = obj.allocate_id();
        let placed_geom = Arc::new(bubble_geom.transformed(|[x, y]| [x + 630.0, y + 280.0]).unwrap());
        let obj = obj.insert_front(vec![Record::Path(PathItem::new(path_id, placed_geom, bubble_style))]);
        let text_str = "台灣\n一台轉的";
        let story = Story {
            text: Arc::from(text_str),
            fonts: vec![FontDescriptor::new(vec![Arc::from("Capy Sans CJK")])].into(),
            chars: vec![CharStyle {
                face: 0,
                size: Some(64.0),
                language: Some(Arc::from("zh-Hant-TW")),
                ..CharStyle::default()
            }]
            .into(),
            paragraphs: vec![ParagraphStyle::default()].into(),
            runs: vec![(text_str.len() as u64, 0)].into(),
            para_rows: vec![(0, 0), (0, 0)].into(),
            spans: vec![
                Span {
                    mark: 1,
                    range: TextRange::new(0, 6),
                    body: SpanBody::Reading(ReadingSpan {
                        pairs: vec![
                            ReadingPair { base_len: 3, text: Arc::from("ㄊㄞˊ") },
                            ReadingPair { base_len: 3, text: Arc::from("ㄨㄢ") },
                        ]
                        .into(),
                        layout: Some(ReadingLayout::Zhuyin),
                        style: None,
                        side: None,
                        overhang: None,
                    }),
                },
                Span {
                    mark: 2,
                    range: TextRange::new(7, 12),
                    body: SpanBody::Reading(ReadingSpan {
                        pairs: vec![
                            ReadingPair { base_len: 3, text: Arc::from("ㄧ") },
                            ReadingPair { base_len: 3, text: Arc::from("ㄊㄞˊ") },
                            ReadingPair { base_len: 3, text: Arc::from("ㄓㄨㄢˇ") },
                            ReadingPair { base_len: 3, text: Arc::from("˙ㄉㄜ") },
                        ]
                        .into(),
                        layout: Some(ReadingLayout::Zhuyin),
                        style: None,
                        side: None,
                        overhang: None,
                    }),
                },
            ]
            .into(),
            writing: Some(WritingMode::VerticalRl),
            next_mark: Some(3),
        };
        let mut frame = Frame::area(vec![Region {
            operands: vec![Operand::Owned {
                geometry: bubble_geom,
                rule: FillRule::NonZero,
                transform: Affine64::default(),
            }]
            .into(),
            padding: Padding::Disk(34.0),
        }]);
        frame.block_align = Some(BlockAlign::Center);
        let (obj, _) = obj.with_text(&story, &frame, &TextResult::waiting(TextRange::new(0, text_str.len() as u64)), &[], place).unwrap();

        let mut art = Artwork::new([1600, 1000]).unwrap();
        let vh = art.vectors.insert(PortableId::random(), obj).unwrap();
        let occ = art.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Vector(vh), "Balloon")).unwrap();
        let root = art.compositions.get(art.root).unwrap().result;
        art.stacks.get_mut(root).unwrap().entries = vec![occ];
        let balloon_doc = layer_core::Document::from_artwork(art).unwrap();

        let balloon_app = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1280, 860])).unwrap();
        balloon_app.wait_ready(Duration::from_secs(30)).unwrap();
        let bwork = balloon_app.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical.map(|v| v as f32);
        let bapp = balloon_app.app();
        bapp.open_project(balloon_doc).unwrap();
        bapp.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
        bapp.dispatch(UiAction::Invoke { command: CommandId::ActualPixels }).unwrap();
        wait_ink(&balloon_app, bwork);
        save_shot(&balloon_app, "04b-vertical-zhuyin-balloon-light");
        bapp.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
        save_shot(&balloon_app, "04c-vertical-zhuyin-balloon-dark");
        balloon_app.close();
    }

    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    clear_doc(&desktop);
    start_point_text(&desktop, [work[0] + 110.0, center[1] - 20.0], TextFlow::Horizontal, 96.0);
    app.dispatch(UiAction::Text { action: TextAction::Paste { text: "台灣的".into() } }).unwrap();
    wait_ink(&desktop, work);
    app.dispatch(UiAction::Text { action: TextAction::SelectAll }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::OpenReading }).unwrap();
    pump(&desktop, 10);
    type_reading(&desktop, "ㄊㄞˊ ㄨㄢ ˙ㄉㄜ");
    app.dispatch(UiAction::Text { action: TextAction::AcceptReading }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
    save_shot(&desktop, "05-horizontal-zhuyin-light");

    clear_doc(&desktop);
    start_point_text(&desktop, [work[0] + 50.0, center[1] - 40.0], TextFlow::Horizontal, 56.0);
    app.dispatch(UiAction::Text { action: TextAction::Paste { text: "今日 宇宙 New York".into() } }).unwrap();
    wait_ink(&desktop, work);
    app.dispatch(UiAction::Text { action: TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false } }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::OpenReading }).unwrap();
    pump(&desktop, 10);
    assert_eq!(reading_view(&desktop).unwrap().base.as_ref(), "今日");
    type_reading(&desktop, "きょう");
    app.dispatch(UiAction::Text { action: TextAction::ReadingNext }).unwrap();
    pump(&desktop, 10);
    assert_eq!(reading_view(&desktop).unwrap().base.as_ref(), "宇宙");
    type_reading(&desktop, "そら");
    app.dispatch(UiAction::Text { action: TextAction::AcceptReading }).unwrap();
    app.dispatch(UiAction::Customize {
        action: layer_ui::CustomizationAction::SetPanelVisible { panel: Panel::Properties, visible: true },
    }).unwrap();
    pump(&desktop, 16);
    if let Some(layer) = snapshot(&desktop).document.layer_properties.layer {
        dispatch_offered(app, UiAction::Effect {
            action: EffectAction::Set { layer, key: "text_reading_size".into(), value: layer_core::EffectValue::Number(32.0) },
        });
    }
    pump(&desktop, 12);
    let prop_spot = [1100.0, 420.0];
    for _ in 0..8 {
        desktop.inject(HeadlessEvent::Scroll { position_logical: prop_spot, delta_logical: [0.0, 80.0] });
        pump(&desktop, 4);
    }
    save_shot(&desktop, "06-jobs-2-3-5-properties-light");
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    save_shot(&desktop, "07-jobs-2-3-5-properties-dark");

    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    clear_doc(&desktop);
    start_point_text(&desktop, [work[0] + 120.0, center[1] - 40.0], TextFlow::Horizontal, 76.0);
    app.dispatch(UiAction::Text { action: TextAction::Paste { text: "東京都".into() } }).unwrap();
    wait_ink(&desktop, work);
    app.dispatch(UiAction::Text { action: TextAction::SelectAll }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::OpenReading }).unwrap();
    pump(&desktop, 10);
    type_reading(&desktop, "とう きょう");
    app.dispatch(UiAction::Text { action: TextAction::AcceptReading }).unwrap();
    pump(&desktop, 10);
    assert!(reading_view(&desktop).unwrap().invalid);
    save_shot(&desktop, "08-error-light");
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    save_shot(&desktop, "09-error-dark");
    app.dispatch(UiAction::Text { action: TextAction::CancelReading }).unwrap();
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    set_lang(&desktop, UiLanguage::German);
    app.dispatch(UiAction::Text { action: TextAction::SelectAll }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::Paste { text: "台灣".into() } }).unwrap();
    pump(&desktop, 20);
    app.dispatch(UiAction::Text { action: TextAction::SelectAll }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::OpenReading }).unwrap();
    pump(&desktop, 10);
    type_reading(&desktop, "ㄊㄞˊㄨㄢ");
    app.dispatch(UiAction::Text { action: TextAction::AcceptReading }).unwrap();
    pump(&desktop, 10);
    assert!(reading_view(&desktop).unwrap().invalid);
    save_shot(&desktop, "08b-error-2line-de-light");
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    save_shot(&desktop, "09b-error-2line-de-dark");
    app.dispatch(UiAction::Text { action: TextAction::CancelReading }).unwrap();
    set_lang(&desktop, UiLanguage::English);

    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    clear_doc(&desktop);
    start_point_text(&desktop, [work[0] + 40.0, work[1] + 150.0], TextFlow::Horizontal, 42.0);
    app.dispatch(UiAction::Text { action: TextAction::Paste { text: "東京、大阪、京都、宇宙、強敵\n今日、大人、時間、世界、未来".into() } }).unwrap();
    wait_ink(&desktop, work);
    app.dispatch(UiAction::Text { action: TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false } }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::OpenReading }).unwrap();
    pump(&desktop, 8);
    let ten = [
        ("東京", "とう きょう"), ("大阪", "おお さか"), ("京都", "きょう と"), ("宇宙", "そら"), ("強敵", "とも"),
        ("今日", "きょう"), ("大人", "おとな"), ("時間", "じ かん"), ("世界", "せ かい"), ("未来", "み らい"),
    ];
    for (idx, (base, read)) in ten.iter().enumerate() {
        assert_eq!(reading_view(&desktop).unwrap().base.as_ref(), *base);
        type_reading(&desktop, read);
        if idx + 1 < ten.len() {
            app.dispatch(UiAction::Text { action: TextAction::ReadingNext }).unwrap();
            pump(&desktop, 8);
        } else {
            app.dispatch(UiAction::Text { action: TextAction::AcceptReading }).unwrap();
            pump(&desktop, 8);
        }
    }
    assert!(reading_view(&desktop).is_none());
    app.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
    save_shot(&desktop, "10-job-6-ten-words-light");
    desktop.close();

    let phone390 = HeadlessApp::launch(
        HeadlessAppConfig::default()
            .with_initial_size([390, 844])
            .with_scale(2.0)
            .with_form_factor(FormFactor::Phone),
    ).unwrap();
    phone390.wait_ready(Duration::from_secs(30)).unwrap();
    let p390_work = phone390.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical.map(|v| v as f32);
    phone390.inject(HeadlessEvent::Insets {
        insets: WindowInsets { keyboard: EdgeInsets { bottom: 260.0, ..Default::default() }, ..Default::default() },
        rotation: DisplayRotation::R0,
    });
    let papp = phone390.app();
    papp.dispatch(UiAction::Invoke { command: CommandId::ActualPixels }).unwrap();
    papp.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    start_point_text(&phone390, [p390_work[0] + 80.0, p390_work[1] + 150.0], TextFlow::Horizontal, 84.0);
    papp.dispatch(UiAction::Text { action: TextAction::Paste { text: "今日".into() } }).unwrap();
    wait_ink(&phone390, p390_work);
    papp.dispatch(UiAction::Text { action: TextAction::SelectAll }).unwrap();
    papp.dispatch(UiAction::Text { action: TextAction::OpenReading }).unwrap();
    pump(&phone390, 10);
    type_reading(&phone390, "きょう");
    save_shot(&phone390, "11-phone-390-light");
    papp.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    save_shot(&phone390, "12-phone-390-dark");
    phone390.close();

    let phone360 = HeadlessApp::launch(
        HeadlessAppConfig::default()
            .with_initial_size([360, 800])
            .with_scale(2.0)
            .with_form_factor(FormFactor::Phone),
    ).unwrap();
    phone360.wait_ready(Duration::from_secs(30)).unwrap();
    let p360_work = phone360.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical.map(|v| v as f32);
    phone360.inject(HeadlessEvent::Insets {
        insets: WindowInsets { keyboard: EdgeInsets { bottom: 240.0, ..Default::default() }, ..Default::default() },
        rotation: DisplayRotation::R0,
    });
    let p360 = phone360.app();
    p360.dispatch(UiAction::Invoke { command: CommandId::ActualPixels }).unwrap();
    p360.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    start_point_text(&phone360, [p360_work[0] + 40.0, p360_work[1] + 130.0], TextFlow::Horizontal, 64.0);
    p360.dispatch(UiAction::Text { action: TextAction::Paste { text: "東京 今日".into() } }).unwrap();
    wait_ink(&phone360, p360_work);
    p360.dispatch(UiAction::Text { action: TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false } }).unwrap();
    p360.dispatch(UiAction::Text { action: TextAction::OpenReading }).unwrap();
    pump(&phone360, 10);
    type_reading(&phone360, "とう きょう");
    p360.dispatch(UiAction::Text { action: TextAction::ReadingNext }).unwrap();
    pump(&phone360, 10);
    type_reading(&phone360, "きょう");
    p360.dispatch(UiAction::Text { action: TextAction::AcceptReading }).unwrap();
    pump(&phone360, 10);
    p360.dispatch(UiAction::Text { action: TextAction::SelectAll }).unwrap();
    p360.dispatch(UiAction::Text { action: TextAction::OpenReading }).unwrap();
    pump(&phone360, 10);
    assert!(reading_view(&phone360).unwrap().remove_count >= 2);
    set_lang(&phone360, UiLanguage::German);
    save_shot(&phone360, "13-phone-360-de-light");
    p360.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    save_shot(&phone360, "14-phone-360-de-dark");
    p360.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    set_lang(&phone360, UiLanguage::Russian);
    save_shot(&phone360, "15-phone-360-ru-light");
    p360.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    save_shot(&phone360, "16-phone-360-ru-dark");
    phone360.close();
}

#[test]
fn correct_line_part_a_light_dark_and_phone() {
    use ctk_headless::{MouseButton, PenPhase, PenTool};
    use ctk_runtime::platform::FormFactor;
    use layer_ui::{CorrectLineAction, CorrectLineMode, FingerDrawing};

    let shots = std::env::var_os("LAYER_TEST_ARTIFACTS").map(|dir| std::path::PathBuf::from(dir).join("part-a"));
    if let Some(dir) = &shots {
        std::fs::create_dir_all(dir).unwrap();
    }
    let pump = |h: &HeadlessApp, n: usize| {
        for _ in 0..n {
            h.advance_ms(16);
            h.sync_shell();
        }
        h.wait_settled(Duration::from_secs(10)).unwrap();
    };
    let save_shot = |h: &HeadlessApp, name: &str| {
        pump(h, 6);
        if let Some(dir) = &shots {
            write_window_png(h, &dir.join(format!("{name}.png")));
        }
    };
    let draw_s_curve = |h: &HeadlessApp, work: [f32; 4]| {
        let cx = work[0] + work[2] * 0.5;
        let cy = work[1] + work[3] * 0.5;
        let span = (work[2] * 0.34).min(240.0);
        let amp = (work[3] * 0.08).min(45.0);
        let steps = 28usize;
        let pt = |i: usize| {
            let u = i as f32 / steps as f32;
            let x = cx - span + u * span * 2.0;
            let y = cy + (u * std::f32::consts::TAU).sin() * amp;
            [x, y]
        };
        h.pointer_press(MouseButton::Primary, pt(0));
        for i in 1..=steps {
            h.advance_ms(16);
            h.pointer_move(pt(i));
            h.sync_shell();
        }
        h.inject(HeadlessEvent::PointerButton { button: MouseButton::Primary, pressed: false });
        pump(h, 6);
        (cx, cy, span, amp)
    };
    let pen_hover = |h: &HeadlessApp, pos: [f32; 2]| {
        h.inject(HeadlessEvent::Pen {
            phase: PenPhase::Hover,
            tool: PenTool::Pen,
            position_logical: pos,
            pressure: 0.0,
            tilt_radians: [0.0, 0.0],
            twist_radians: 0.0,
            distance: 0.0,
        });
        pump(h, 4);
    };

    let desktop = HeadlessApp::launch(
        HeadlessAppConfig::default()
            .with_initial_size([1400, 900])
            .with_workspaces_dir(unique_workspaces_dir("correct-line-desktop")),
    )
    .expect("launch desktop");
    desktop.wait_ready(Duration::from_secs(30)).unwrap();
    let dwork = desktop.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical.map(|v| v as f32);
    let dapp = desktop.app();
    dapp.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    dapp.dispatch(UiAction::Invoke { command: CommandId::NewVectorLayer }).unwrap();
    dapp.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
    dapp.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
    pump(&desktop, 4);
    let (cx, cy, span, amp) = draw_s_curve(&desktop, dwork);

    dapp.dispatch(UiAction::Invoke { command: CommandId::CorrectLine }).unwrap();
    dapp.dispatch(UiAction::SetBrushSize { value: 64.0 }).unwrap();
    pump(&desktop, 4);
    for pass in 0..3 {
        let start = [cx - span * 0.25, cy + (0.375 * std::f32::consts::TAU).sin() * amp];
        let mid = [cx, cy];
        let end = [cx + span * 0.25, cy + (0.625 * std::f32::consts::TAU).sin() * amp];
        desktop.pointer_press(MouseButton::Primary, start);
        for step in 1..=12 {
            let u = step as f32 / 12.0;
            let p = if u < 0.5 {
                let k = u * 2.0;
                [start[0] + (mid[0] - start[0]) * k, start[1] + (mid[1] - start[1]) * k]
            } else {
                let k = (u - 0.5) * 2.0;
                [mid[0] + (end[0] - mid[0]) * k, mid[1] + (end[1] - mid[1]) * k]
            };
            desktop.advance_ms(16);
            desktop.pointer_move(p);
            desktop.sync_shell();
        }
        desktop.inject(HeadlessEvent::PointerButton { button: MouseButton::Primary, pressed: false });
        pump(&desktop, if pass == 2 { 6 } else { 3 });
    }
    pen_hover(&desktop, [cx, cy]);
    save_shot(&desktop, "desktop-light");

    dapp.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    pen_hover(&desktop, [cx, cy]);
    save_shot(&desktop, "desktop-dark");

    dapp.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    dapp.dispatch(UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode: CorrectLineMode::Redraw } }).unwrap();
    pen_hover(&desktop, [cx, cy]);
    save_shot(&desktop, "desktop-redraw-light");

    dapp.dispatch(UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode: CorrectLineMode::Thicken } }).unwrap();
    dapp.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(layer_ui::WorkspaceState {
            layout: layer_ui::WorkspacePreset::Painter.layout(layer_ui::Platform::Gtk),
            ..Default::default()
        }),
    })
    .unwrap();
    pen_hover(&desktop, [cx, cy]);
    save_shot(&desktop, "desktop-sketch-light");
    desktop.close();

    let phone = HeadlessApp::launch(
        HeadlessAppConfig::default()
            .with_initial_size([390, 844])
            .with_scale(2.0)
            .with_form_factor(FormFactor::Phone)
            .with_workspaces_dir(unique_workspaces_dir("correct-line-phone")),
    )
    .expect("launch phone");
    phone.wait_ready(Duration::from_secs(30)).unwrap();
    let pwork = phone.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical.map(|v| v as f32);
    let papp = phone.app();
    papp.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    papp.dispatch(UiAction::RestoreSettings {
        settings: Box::new(layer_ui::Settings { finger_drawing: FingerDrawing::On, ..Default::default() }),
    })
    .unwrap();
    papp.dispatch(UiAction::Invoke { command: CommandId::NewVectorLayer }).unwrap();
    papp.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
    papp.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
    pump(&phone, 4);
    let (pcx, pcy, pspan, pamp) = draw_s_curve(&phone, pwork);

    papp.dispatch(UiAction::Invoke { command: CommandId::CorrectLine }).unwrap();
    papp.dispatch(UiAction::SetBrushSize { value: 56.0 }).unwrap();
    pump(&phone, 4);
    for _ in 0..3 {
        let start = [pcx - pspan * 0.25, pcy + (0.375 * std::f32::consts::TAU).sin() * pamp];
        let end = [pcx + pspan * 0.25, pcy + (0.625 * std::f32::consts::TAU).sin() * pamp];
        phone.pointer_press(MouseButton::Primary, start);
        for step in 1..=10 {
            let u = step as f32 / 10.0;
            phone.advance_ms(16);
            phone.pointer_move([start[0] + (end[0] - start[0]) * u, start[1] + (end[1] - start[1]) * u]);
            phone.sync_shell();
        }
        phone.inject(HeadlessEvent::PointerButton { button: MouseButton::Primary, pressed: false });
        pump(&phone, 4);
    }
    pen_hover(&phone, [pcx, pcy]);
    save_shot(&phone, "phone-light");

    papp.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    pen_hover(&phone, [pcx, pcy]);
    save_shot(&phone, "phone-dark");
    phone.close();
}

#[test]
fn correct_line_before_after_shaky_line() {
    use ctk_headless::{MouseButton, PenPhase, PenTool};
    use layer_ui::{CorrectLineAction, CorrectLineMode};

    let shots = std::env::var_os("LAYER_TEST_ARTIFACTS").map(|dir| std::path::PathBuf::from(dir).join("modes"));
    if let Some(dir) = &shots {
        std::fs::create_dir_all(dir).unwrap();
    }
    let pump = |h: &HeadlessApp, n: usize| {
        for _ in 0..n {
            h.advance_ms(16);
            h.sync_shell();
        }
        h.wait_settled(Duration::from_secs(10)).unwrap();
    };
    let save_shot = |h: &HeadlessApp, name: &str| {
        pump(h, 6);
        if let Some(dir) = &shots {
            write_window_png(h, &dir.join(format!("{name}.png")));
        }
    };
    let drag = |h: &HeadlessApp, pts: &[[f32; 2]]| {
        h.pointer_press(MouseButton::Primary, pts[0]);
        for &p in &pts[1..] {
            h.advance_ms(16);
            h.pointer_move(p);
            h.sync_shell();
        }
        h.inject(HeadlessEvent::PointerButton { button: MouseButton::Primary, pressed: false });
        pump(h, 6);
    };
    let pen_hover = |h: &HeadlessApp, pos: [f32; 2]| {
        h.inject(HeadlessEvent::Pen {
            phase: PenPhase::Hover,
            tool: PenTool::Pen,
            position_logical: pos,
            pressure: 0.0,
            tilt_radians: [0.0, 0.0],
            twist_radians: 0.0,
            distance: 0.0,
        });
        pump(h, 4);
    };

    let launch = |tag: &str| {
        let h = HeadlessApp::launch(
            HeadlessAppConfig::default()
                .with_initial_size([1280, 800])
                .with_workspaces_dir(unique_workspaces_dir(tag)),
        )
        .expect("launch");
        h.wait_ready(Duration::from_secs(30)).unwrap();
        let app = h.app();
        app.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState {
                layout: layer_ui::WorkspacePreset::Painter.layout(layer_ui::Platform::Gtk),
                ..Default::default()
            }),
        })
        .unwrap();
        app.dispatch(UiAction::Invoke { command: CommandId::NewVectorLayer }).unwrap();
        app.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
        app.dispatch(UiAction::SetBrushSize { value: 10.0 }).unwrap();
        pump(&h, 4);
        let work = h.wait_idle(Duration::from_secs(10)).unwrap().work_area_logical.map(|v| v as f32);
        let cx = work[0] + work[2] * 0.46;
        let cy = work[1] + work[3] * 0.52;
        let span = (work[2] * 0.24).min(210.0);
        let shaky: Vec<[f32; 2]> = (0..=48)
            .map(|i| {
                let u = i as f32 / 48.0;
                let x = cx - span + u * span * 2.0;
                let arch = (u * std::f32::consts::PI).sin() * -42.0;
                let jitter = if i == 0 || i == 48 { 0.0 } else { (u * 18.0 * std::f32::consts::PI).sin() * 8.0 };
                [x, cy + arch + jitter]
            })
            .collect();
        drag(&h, &shaky);
        (h, cx, cy, span, shaky)
    };

    {
        let (h, cx, cy, span, shaky) = launch("correct-smooth");
        let app = h.app();
        app.dispatch(UiAction::Invoke { command: CommandId::CorrectLine }).unwrap();
        app.dispatch(UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode: CorrectLineMode::Smooth } }).unwrap();
        app.dispatch(UiAction::SetBrushSize { value: 180.0 }).unwrap();
        let start_pt = shaky[4];
        pen_hover(&h, [cx, cy - 42.0]);
        save_shot(&h, "smooth-before");
        let before = app.readback_canvas().unwrap();

        let mut pass: Vec<[f32; 2]> = vec![start_pt];
        for i in 1..=24 {
            let u = 0.08 + 0.84 * (i as f32 / 24.0);
            pass.push([cx - span + u * span * 2.0, cy - (u * std::f32::consts::PI).sin() * 42.0]);
        }
        for _ in 0..3 {
            drag(&h, &pass);
        }
        let after = app.readback_canvas().unwrap();
        assert_ne!(before, after, "Smooth must visibly smooth the shaky line");
        pen_hover(&h, [cx, cy - 42.0]);
        save_shot(&h, "smooth-after");
        h.close();
    }

    {
        let (h, cx, cy, span, shaky) = launch("correct-pinch");
        let app = h.app();
        let target_tip = [cx + span + 28.0, cy - 46.0];
        drag(&h, &[target_tip, [target_tip[0] + 68.0, target_tip[1] + 54.0]]);
        app.dispatch(UiAction::Invoke { command: CommandId::CorrectLine }).unwrap();
        app.dispatch(UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode: CorrectLineMode::Pinch } }).unwrap();
        app.dispatch(UiAction::SetBrushSize { value: 140.0 }).unwrap();
        let start_tip = *shaky.last().unwrap();
        pen_hover(&h, start_tip);
        save_shot(&h, "pinch-before");
        let before = app.readback_canvas().unwrap();

        let pull: Vec<[f32; 2]> = (0..=14)
            .map(|i| {
                let u = i as f32 / 14.0;
                [start_tip[0] + (target_tip[0] - start_tip[0]) * u, start_tip[1] + (target_tip[1] - start_tip[1]) * u]
            })
            .collect();
        drag(&h, &pull);
        let after = app.readback_canvas().unwrap();
        assert_ne!(before, after, "Pinch must snap the tip onto the neighbor stroke");
        pen_hover(&h, target_tip);
        save_shot(&h, "pinch-after");
        h.close();
    }

    {
        let (h, cx, cy, _, shaky) = launch("correct-redraw");
        let app = h.app();
        app.dispatch(UiAction::Invoke { command: CommandId::CorrectLine }).unwrap();
        app.dispatch(UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode: CorrectLineMode::Redraw } }).unwrap();
        pen_hover(&h, [cx, cy - 42.0]);
        save_shot(&h, "redraw-before");
        let before = app.readback_canvas().unwrap();

        let join_a = shaky[10];
        let join_b = shaky[38];
        let mut trace: Vec<[f32; 2]> = Vec::with_capacity(21);
        for i in 0..=20 {
            let u = i as f32 / 20.0;
            let x = join_a[0] + (join_b[0] - join_a[0]) * u;
            let y = join_a[1] + (join_b[1] - join_a[1]) * u + (u * std::f32::consts::PI).sin() * 72.0;
            trace.push([x, y]);
        }
        drag(&h, &trace);
        let after = app.readback_canvas().unwrap();
        assert_ne!(before, after, "Redraw must replace the shaky middle span");
        pen_hover(&h, [cx, cy + 44.0]);
        save_shot(&h, "redraw-after");
        h.close();
    }
}

#[test]
fn text_settings_drawer_in_sketch_stays_open_follows_selection_and_pins_to_bar() {
    use ctk::{EdgeInsets, WindowInsets};
    use ctk_runtime::platform::FormFactor;
    use ctk_runtime::state::DisplayRotation;
    use layer_core::EffectValue;
    use layer_ui::{CanvasBarSlot, EffectAction, TextAction, TextLook, TextMove, TextSpan, ToolOption};

    let shots = std::env::var_os("LAYER_TEST_ARTIFACTS").map(std::path::PathBuf::from);
    if let Some(dir) = &shots {
        std::fs::create_dir_all(dir).unwrap();
    }

    let headless = HeadlessApp::launch(
        HeadlessAppConfig::default()
            .with_initial_size([1280, 820])
            .with_refresh_hz(60.0),
    )
    .unwrap();
    let timeout = Duration::from_secs(30);
    headless.wait_ready(timeout).unwrap();
    let app = headless.app();
    let pump = |frames: usize| {
        for _ in 0..frames {
            headless.advance_ms(16);
            let _ = app.query_owner();
            app.sync_ui();
        }
        headless.wait_settled(timeout).unwrap();
    };
    let find_author = |author: &str| -> Option<[f32; 4]> {
        headless.accessibility().latest_tree().and_then(|tree| {
            tree.nodes.iter().find_map(|(_, n)| {
                (n.author_id() == Some(author))
                    .then(|| n.bounds())
                    .flatten()
                    .map(|b| [b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32])
            })
        })
    };
    let wait_author = |author: &str| -> [f32; 4] {
        let mut rect = None;
        assert!(
            headless.wait_until(timeout, || {
                headless.advance_ms(16);
                let _ = app.query_owner();
                app.sync_ui();
                rect = find_author(author);
                rect.is_some()
            }),
            "expected a11y node {author}"
        );
        rect.unwrap()
    };

    let sketch = layer_ui::WorkspacePreset::Painter.layout(snapshot(&headless).settings.platform);
    app.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(layer_ui::WorkspaceState { layout: sketch, ..Default::default() }),
    })
    .unwrap();
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    pump(12);
    let sketch_before = snapshot(&headless).layout.workspace.layout.clone();

    let work = headless.wait_idle(timeout).unwrap().work_area_logical.map(|v| v as f32);
    let start = [work[0] + work[2] * 0.28, work[1] + work[3] * 0.45];
    app.dispatch(UiAction::Invoke { command: CommandId::Text }).unwrap();
    pump(6);
    headless.pointer_click(start);
    pump(12);
    app.dispatch(UiAction::Text { action: TextAction::Look { look: TextLook::Size(72.0) } }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::Paste { text: "Hello world".into() } }).unwrap();
    pump(20);

    app.dispatch(UiAction::Text { action: TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false } }).unwrap();
    for _ in 0..5 {
        app.dispatch(UiAction::Text { action: TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: true } }).unwrap();
    }
    pump(8);
    let layer = snapshot(&headless).document.layer_properties.layer.expect("text layer");
    dispatch_offered(app, UiAction::Effect {
        action: EffectAction::Set { layer, key: "text_tracking".into(), value: EffectValue::Number(0.25) },
    });
    dispatch_offered(app, UiAction::Effect {
        action: EffectAction::Set { layer, key: "text_underline".into(), value: EffectValue::Toggle(true) },
    });
    pump(16);

    let bar = snapshot(&headless).bar_view(CanvasBarSlot::Settings).cloned().expect("typing bar");
    assert!(!bar.completion.iter().any(|i| i.setting_id() == Some("text-properties")), "Aa must be gone");
    assert!(!bar.completion.iter().any(|i| i.setting_id() == Some("text-letters")), "Letters button must be gone");
    assert!(bar.completion.iter().any(|i| i.setting_id() == Some("text-done")));

    let more_rect = wait_author("settings-bar-more");
    headless.pointer_click(rect_center(more_rect));
    pump(20);
    let _ = wait_author("settings-bar-reset");
    let _ = wait_author("settings-bar-eye-text_color");
    let _ = wait_author("settings-bar-eye-text_tracking");
    assert!(snapshot(&headless).layout.workspace.layout.panel_group(Panel::Properties).is_none());

    if let Some(dir) = &shots {
        write_window_png(&headless, &dir.join("71-drawer-sketch-v2-light.png"));
    }
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    pump(20);
    if let Some(dir) = &shots {
        write_window_png(&headless, &dir.join("71-drawer-sketch-v2-dark.png"));
    }

    let prop_value = |key: &str| -> Option<EffectValue> {
        let s = snapshot(&headless);
        let bar = s.bar_view(CanvasBarSlot::Settings)?;
        bar.entries.iter().find(|e| e.id == key).and_then(|e| e.item.as_ref()).and_then(|i| match &i.option {
            ToolOption::Property { control, .. } => Some(control.value.clone()),
            _ => None,
        })
    };
    assert_eq!(prop_value("text_underline"), Some(EffectValue::Toggle(true)));
    assert_eq!(prop_value("text_tracking"), Some(EffectValue::Number(0.25)));

    let world_spot = [start[0] + 200.0, start[1] + 24.0];
    headless.pointer_click(world_spot);
    pump(16);
    assert!(find_author("settings-bar-reset").is_some(), "canvas press while typing must keep drawer open");
    assert!(snapshot(&headless).text_typing.is_some(), "typing stays open after clicking inside text");

    app.dispatch(UiAction::Text { action: TextAction::Step { to: TextMove::End, span: TextSpan::All, extend: false } }).unwrap();
    for _ in 0..5 {
        app.dispatch(UiAction::Text { action: TextAction::Step { to: TextMove::Left, span: TextSpan::Letter, extend: true } }).unwrap();
    }
    pump(12);
    assert!(find_author("settings-bar-reset").is_some(), "drawer stays open while selecting");
    assert_eq!(prop_value("text_underline"), Some(EffectValue::Toggle(false)));
    assert_eq!(prop_value("text_tracking"), Some(EffectValue::Number(0.0)));

    let color_eye = wait_author("settings-bar-eye-text_color");
    headless.pointer_click(rect_center(color_eye));
    pump(10);
    let track_eye = wait_author("settings-bar-eye-text_tracking");
    headless.pointer_click(rect_center(track_eye));
    pump(10);
    let scroll_spot = [color_eye[0] + 120.0, color_eye[1]];
    for _ in 0..8 {
        if find_author("settings-bar-eye-text_strike").is_some() {
            break;
        }
        headless.inject(HeadlessEvent::Scroll { position_logical: scroll_spot, delta_logical: [0.0, 96.0] });
        pump(6);
    }
    let outline_eye = wait_author("settings-bar-eye-text_outline");
    if let Some(dir) = &shots {
        write_window_png(&headless, &dir.join("71-drawer-sketch-v2-scrolled-dark.png"));
    }
    headless.pointer_click(rect_center(outline_eye));
    pump(12);
    let underline_eye = wait_author("settings-bar-eye-text_underline");
    headless.pointer_click(rect_center(underline_eye));
    pump(16);
    assert!(find_author("settings-bar-text_color").is_some(), "eye on pins text_color onto bar");
    assert!(find_author("settings-bar-text_underline").is_some(), "eye on pins text_underline onto bar");
    if let Some(dir) = &shots {
        write_window_png(&headless, &dir.join("71-drawer-sketch-v2-pinned-dark.png"));
    }

    let reset_btn = wait_author("settings-bar-reset");
    headless.pointer_click(rect_center(reset_btn));
    pump(12);
    assert!(find_author("settings-bar-text_color").is_none(), "Reset removes pinned items from bar");

    headless.key_press(KeyEvent { keysym: KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() });
    pump(16);
    assert!(find_author("settings-bar-reset").is_none(), "Escape closes the drawer first");
    assert!(snapshot(&headless).text_typing.is_some(), "Escape closing the drawer leaves typing open");

    let more_rect = wait_author("settings-bar-more");
    headless.pointer_click(rect_center(more_rect));
    pump(16);
    let _ = wait_author("settings-bar-reset");
    let done_rect = wait_author("settings-bar-text-done");
    headless.pointer_click(rect_center(done_rect));
    pump(16);
    assert!(snapshot(&headless).text_typing.is_none(), "Done ends typing");
    assert!(find_author("settings-bar-reset").is_none(), "Done closes the drawer");

    app.dispatch(UiAction::Invoke { command: CommandId::ActualPixels }).unwrap();
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    pump(10);
    let middle = [work[0] + work[2] * 0.50, work[1] + work[3] * 0.58];
    app.dispatch(UiAction::Invoke { command: CommandId::Text }).unwrap();
    pump(6);
    headless.pointer_click(middle);
    pump(12);
    app.dispatch(UiAction::Text { action: TextAction::Look { look: TextLook::Size(64.0) } }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::Paste { text: "Middle words".into() } }).unwrap();
    pump(20);
    app.dispatch(UiAction::Text { action: TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false } }).unwrap();
    for _ in 0..2 {
        app.dispatch(UiAction::Text { action: TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: true } }).unwrap();
    }
    pump(10);
    let cam_before_middle = snapshot(&headless).camera.translation;
    let more_rect = wait_author("settings-bar-more");
    headless.pointer_click(rect_center(more_rect));
    pump(20);
    let _ = wait_author("settings-bar-reset");
    let cam_after_middle = snapshot(&headless).camera.translation;
    assert_ne!(cam_after_middle, cam_before_middle, "opening drawer over middle words uncovers them");
    if let Some(dir) = &shots {
        write_window_png(&headless, &dir.join("71-drawer-sketch-letters-light.png"));
    }
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    pump(20);
    if let Some(dir) = &shots {
        write_window_png(&headless, &dir.join("71-drawer-sketch-letters-dark.png"));
    }
    let mid_color = wait_author("settings-bar-eye-text_color");
    let mid_scroll = [mid_color[0] + 120.0, mid_color[1]];
    for _ in 0..16 {
        if find_author("settings-bar-eye-text_letter_reset").is_some() {
            break;
        }
        headless.inject(HeadlessEvent::Scroll { position_logical: mid_scroll, delta_logical: [0.0, 96.0] });
        pump(6);
    }
    let _ = wait_author("settings-bar-eye-text_letter_offset_x");
    let _ = wait_author("settings-bar-eye-text_letter_rotation");
    let _ = wait_author("settings-bar-eye-text_letter_reset");
    if let Some(dir) = &shots {
        write_window_png(&headless, &dir.join("71-drawer-sketch-letters-rows-dark.png"));
    }
    app.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    pump(20);
    if let Some(dir) = &shots {
        write_window_png(&headless, &dir.join("71-drawer-sketch-letters-rows-light.png"));
    }
    let mid_layer = snapshot(&headless).document.layer_properties.layer.expect("middle text layer");
    dispatch_offered(app, UiAction::Effect {
        action: EffectAction::Set { layer: mid_layer, key: "text_tracking".into(), value: EffectValue::Number(0.2) },
    });
    pump(16);
    assert_eq!(snapshot(&headless).camera.translation, cam_after_middle, "restyling uncovered middle words does not pan again");
    let done_rect = wait_author("settings-bar-text-done");
    headless.pointer_click(rect_center(done_rect));
    pump(16);
    assert!(snapshot(&headless).text_typing.is_none());

    app.dispatch(UiAction::Invoke { command: CommandId::ActualPixels }).unwrap();
    pump(10);
    let bottom = [work[0] + work[2] * 0.50, work[1] + work[3] * 0.80];
    app.dispatch(UiAction::Invoke { command: CommandId::Text }).unwrap();
    pump(6);
    headless.pointer_click(bottom);
    pump(12);
    app.dispatch(UiAction::Text { action: TextAction::Look { look: TextLook::Size(64.0) } }).unwrap();
    app.dispatch(UiAction::Text { action: TextAction::Paste { text: "Bottom words".into() } }).unwrap();
    pump(20);
    app.dispatch(UiAction::Text { action: TextAction::SelectAll }).unwrap();
    pump(10);
    let cam_before_bottom = snapshot(&headless).camera.translation;
    let more_rect = wait_author("settings-bar-more");
    headless.pointer_click(rect_center(more_rect));
    pump(20);
    let _ = wait_author("settings-bar-reset");
    assert_ne!(snapshot(&headless).camera.translation, cam_before_bottom, "opening drawer over bottom words uncovers them");
    let done_rect = wait_author("settings-bar-text-done");
    headless.pointer_click(rect_center(done_rect));
    pump(16);
    assert!(snapshot(&headless).text_typing.is_none());

    let after = &snapshot(&headless).layout.workspace.layout;
    assert_eq!(after.bands, sketch_before.bands, "Sketch dock bands unchanged after typing");
    assert_eq!(after.panels, sketch_before.panels, "Sketch panels unchanged after typing");
    assert_eq!(after.floating, sketch_before.floating, "Sketch floating panels unchanged after typing");
    assert_eq!(after.collapsed, sketch_before.collapsed, "Sketch collapsed columns unchanged after typing");
    assert_eq!(after.bar_settings, sketch_before.bar_settings, "Sketch bar settings unchanged after reset");

    headless.close();

    let phone = HeadlessApp::launch(
        HeadlessAppConfig::default()
            .with_initial_size([360, 740])
            .with_scale(2.0)
            .with_form_factor(FormFactor::Phone),
    )
    .unwrap();
    phone.wait_ready(timeout).unwrap();
    let pwork = phone.wait_idle(timeout).unwrap().work_area_logical.map(|v| v as f32);
    phone.inject(HeadlessEvent::Insets {
        insets: WindowInsets { keyboard: EdgeInsets { bottom: 240.0, ..Default::default() }, ..Default::default() },
        rotation: DisplayRotation::R0,
    });
    let papp = phone.app();
    let ppump = |frames: usize| {
        for _ in 0..frames {
            phone.advance_ms(16);
            let _ = papp.query_owner();
            papp.sync_ui();
        }
        phone.wait_settled(timeout).unwrap();
    };
    let pwait = |author: &str| -> [f32; 4] {
        let mut rect = None;
        assert!(
            phone.wait_until(timeout, || {
                phone.advance_ms(16);
                let _ = papp.query_owner();
                papp.sync_ui();
                rect = phone.accessibility().latest_tree().and_then(|tree| {
                    tree.nodes.iter().find_map(|(_, n)| {
                        (n.author_id() == Some(author))
                            .then(|| n.bounds())
                            .flatten()
                            .map(|b| [b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32])
                    })
                });
                rect.is_some()
            }),
            "phone expected a11y node {author}"
        );
        rect.unwrap()
    };
    papp.dispatch(UiAction::Invoke { command: CommandId::ActualPixels }).unwrap();
    papp.dispatch(UiAction::SetTheme { theme: Some(Theme::Light) }).unwrap();
    papp.dispatch(UiAction::Invoke { command: CommandId::Text }).unwrap();
    ppump(8);
    phone.pointer_click([pwork[0] + pwork[2] * 0.15, pwork[1] + pwork[3] * 0.45]);
    ppump(12);
    papp.dispatch(UiAction::Text { action: TextAction::Look { look: TextLook::Size(40.0) } }).unwrap();
    papp.dispatch(UiAction::Text { action: TextAction::Paste { text: "Phone text".into() } }).unwrap();
    ppump(20);
    papp.dispatch(UiAction::Text { action: TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false } }).unwrap();
    for _ in 0..2 {
        papp.dispatch(UiAction::Text { action: TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: true } }).unwrap();
    }
    ppump(8);
    let pmore = pwait("settings-bar-more");
    phone.pointer_click(rect_center(pmore));
    phone.inject(HeadlessEvent::Insets {
        insets: WindowInsets::default(),
        rotation: DisplayRotation::R0,
    });
    ppump(20);
    let _ = pwait("settings-bar-reset");
    if let Some(dir) = &shots {
        write_window_png(&phone, &dir.join("71-drawer-phone-letters-light.png"));
    }
    papp.dispatch(UiAction::SetTheme { theme: Some(Theme::Dark) }).unwrap();
    ppump(20);
    if let Some(dir) = &shots {
        write_window_png(&phone, &dir.join("71-drawer-phone-letters-dark.png"));
    }
    phone.close();
}
