use super::*;

#[test]
fn in_window_menus_and_nonmodal_popovers_reject_stale_actions_and_dismissals() {
    let (_session, snap) = make_test_session_and_snap();
    let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
    let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
    let vp = [1440., 900.];
    app.set_accessibility_active(true);
    app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
    app.build_scene(vp, 1., 1);
    let tree = app.host.build_accessibility_tree();
    let b = tree.nodes.iter().find(|(_, node)| node.label() == Some("Pen dynamics") && node.bounds().is_some())
        .expect("mounted Pen dynamics opener").1.bounds().unwrap();
    let pen = [((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32];
    let r = app.host.target_rect(TargetQuery::Menu(layer_ui::ApplicationMenu::File)).expect("mounted File header");
    let file = [r.x + r.width * 0.5, r.y + r.height * 0.5];
    let click = |app: &mut CapyCtkApp, pos, time| {
        for (phase, now_ns) in [(ctk::PointerPhase::Down, time), (ctk::PointerPhase::Up, time + 1)] {
            app.handle_input(AppInput::Pointer { phase, source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
                pos, viewport: vp, modifiers: Default::default(), press_grant: None, presentation: None, input_ns: now_ns, now_ns, window_leave: false, palm: ctk::PalmTouch::NONE, popup_state: ctk_scene::PopupPressState::NONE });
        }
    };

    click(&mut app, pen, 10);
    let parent = app.build_scene(vp, 1., 12);
    let panel = parent.scene.hit_regions.popover().expect("parent owns the panel input");
    assert!(!panel.preset.blocks_canvas(ctk_scene::HitPointerKind::Mouse));
    assert!(parent.scene.hit_regions.menu().is_none());

    app.handle_input(AppInput::SurfacesDismissed { ids: Arc::from([panel.id]), now_ns: 20 });
    click(&mut app, file, 20);
    let open = app.build_scene(vp, 1., 22);
    let menu = open.scene.hit_regions.menu().expect("in-window File menu").clone();
    let pane = &menu.panes[0];
    let (saved_row_idx, saved_row_rect) = pane.rows.first().copied().expect("presented File menu row");
    let inside = [saved_row_rect.x + saved_row_rect.width * 0.5, saved_row_rect.y + saved_row_rect.height * 0.5];
    assert!(open.scene.display_list.layers.iter().any(|layer| layer.reserved_elevated));
    let first_tree = app.build_frame_a11y(app.native_popup_a11y().as_ref());
    let saved_a11y_item = first_tree.nodes.iter()
        .find(|(_, node)| node.role() == accesskit::Role::MenuItem && node.label().is_some())
        .expect("presented File menu item node").0;

    let stale_click = app.handle_input(AppInput::MenuClick {
        generation: menu.generation + 1,
        rows_id: pane.rows_id,
        row: Some(saved_row_idx),
        source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
        pos: inside,
        now_ns: 23,
    });
    assert!(!stale_click.consumed && stale_click.ops.is_empty());

    let stale_rows = app.handle_input(AppInput::MenuClick {
        generation: menu.generation,
        rows_id: pane.rows_id + 1,
        row: Some(saved_row_idx),
        source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
        pos: inside,
        now_ns: 24,
    });
    assert!(!stale_rows.consumed && stale_rows.ops.is_empty());

    app.handle_input(AppInput::SurfacesDismissed { ids: Arc::from([ctk_scene::SurfaceId::menu(panel.id.value)]), now_ns: 25 });
    assert!(app.menu_live());

    app.handle_input(AppInput::SurfacesDismissed { ids: Arc::from([ctk_scene::SurfaceId::menu(menu.generation)]), now_ns: 26 });
    let closed = app.build_scene(vp, 1., 30);
    assert!(closed.scene.hit_regions.menu().is_none());
    assert!(!app.menu_live());

    click(&mut app, file, 32);
    let reopened_menu = app.build_scene(vp, 1., 34);
    let second_menu = reopened_menu.scene.hit_regions.menu().expect("reopened File menu").clone();
    assert_ne!(second_menu.generation, menu.generation);

    let replayed_click = app.handle_input(AppInput::MenuClick {
        generation: menu.generation,
        rows_id: pane.rows_id,
        row: Some(saved_row_idx),
        source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
        pos: inside,
        now_ns: 35,
    });
    assert!(!replayed_click.consumed && replayed_click.ops.is_empty() && app.menu_live(),
        "a saved click from the previous menu opening must not activate or close the reopened menu");

    let replayed_a11y = app.handle_input(AppInput::AccessibilityAction {
        request: accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: saved_a11y_item,
            data: None,
        },
        now_ns: 36,
    });
    assert!(!replayed_a11y.consumed && replayed_a11y.ops.is_empty() && app.menu_live(),
        "a saved AccessKit action from the previous menu opening must not activate or close the reopened menu");

    app.handle_input(AppInput::SurfacesDismissed { ids: Arc::from([ctk_scene::SurfaceId::menu(second_menu.generation)]), now_ns: 37 });
    let _ = app.build_scene(vp, 1., 38);
    assert!(!app.menu_live());

    click(&mut app, pen, 40);
    let reopened = app.build_scene(vp, 1., 42);
    let second_panel = reopened.scene.hit_regions.popover().expect("reopened pen dynamics popover");
    assert_ne!(second_panel.id, panel.id);
    app.handle_input(AppInput::SurfacesDismissed { ids: Arc::from([ctk_scene::SurfaceId::menu(second_menu.generation)]), now_ns: 44 });
    app.handle_input(AppInput::SurfacesDismissed { ids: Arc::from([panel.id]), now_ns: 45 });
    assert!(app.build_scene(vp, 1., 46).scene.hit_regions.popover().is_some());
}

#[test]
fn in_window_menu_attaches_a11y_once_restores_opener_focus_and_preserves_pen_hover_palm_rejection() {
    use ctk_runtime::router::{ContactInput, InputRouter, InputTimestamp, PenPhase, RouterAction, RouterInput, TouchInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};

    let (_session, snap) = make_test_session_and_snap();
    let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
    let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
    let vp = [1440., 900.];
    app.set_accessibility_active(true);
    app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
    let _ = app.build_scene(vp, 1., 1);
    app.on_scene_submitted(1);
    app.notify(AppEvent::ScenePresented { scene_seq: 1, retain_from: 1, scroll_offsets: Arc::from([]), transform_offsets: Arc::from([]), pointer: None, now_ns: 2 });

    let tree0 = app.build_frame_a11y(app.native_popup_a11y().as_ref());
    let file_opener = tree0.nodes.iter()
        .find(|(_, node)| node.author_id() == Some("application-menu-file"))
        .expect("File menu opener").0;
    let open = app.handle_input(AppInput::AccessibilityAction {
        request: accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: file_opener,
            data: None,
        },
        now_ns: 10,
    });
    assert!(open.dirty.rebuild);
    let built = app.build_scene(vp, 1., 11);
    app.on_scene_submitted(2);
    app.notify(AppEvent::ScenePresented { scene_seq: 2, retain_from: 2, scroll_offsets: Arc::from([]), transform_offsets: Arc::from([]), pointer: None, now_ns: 12 });

    let open_tree = app.build_frame_a11y(app.native_popup_a11y().as_ref());
    let mut seen = std::collections::HashSet::new();
    for (id, _) in &open_tree.nodes {
        assert!(seen.insert(*id), "duplicate a11y node id {id:?} when menu is open");
    }
    assert!(open_tree.nodes.iter().any(|(_, n)| n.role() == accesskit::Role::Menu));
    assert_ne!(open_tree.focus, file_opener, "opening menu moves focus into menu cascade");

    let shared = Arc::new(RuntimeCore::default());
    shared.ui.publish_presented_hits(2, built.scene.hit_regions.clone());
    let (ui_tx, ui_rx) = mpsc::channel();
    let mut router = InputRouter::new(
        Arc::clone(&shared),
        CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
        ShellUiSender::from_channel(ui_tx),
    );
    let pen_device = Arc::new(test_pen_device(7, 0, 0, "Pen", 0, 0));
    let mut normalizer = content_input::ContactNormalizer::new();
    let sample = content_input::Sample {
        position: [700.0, 500.0], pressure: 0.0, tilt: [0.0; 2], twist: 0.0, distance: 0.2,
        time_ns: 100, phase: PenPhase::Hover, estimate: None,
    };
    let meta = content_input::BatchMeta::new(Arc::clone(&pen_device), 7, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, 100);
    let batch = normalizer.normalize_real(meta, &[sample]).pop().unwrap();
    router.handle(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: Default::default(), press_grant: None }), |_| {});

    let mut actions = Vec::new();
    router.handle(RouterInput::Touch {
        scale: 1.0,
        contacts: vec![TouchInput {
            slot: 1, phase: ctk::PointerPhase::Down, position_logical: Some([700.0, 500.0]),
            press_grant: None, time: InputTimestamp::same(110),
        }],
    }, |a| actions.push(a));
    assert!(actions.is_empty() && !ui_rx.try_iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { .. })),
        "palm landing during pen hover must be rejected and keep the menu open");

    router.handle(RouterInput::Touch {
        scale: 1.0,
        contacts: vec![TouchInput {
            slot: 1, phase: ctk::PointerPhase::Up, position_logical: Some([700.0, 500.0]),
            press_grant: None, time: InputTimestamp::same(115),
        }],
    }, |a| actions.push(a));

    router.handle(RouterInput::ContactLeave { contact: 7, time_ns: 120 }, |_| {});
    let after_pen = 130;
    router.handle(RouterInput::Touch {
        scale: 1.0,
        contacts: vec![TouchInput {
            slot: 2, phase: ctk::PointerPhase::Down, position_logical: Some([700.0, 500.0]),
            press_grant: None, time: InputTimestamp::same(after_pen),
        }],
    }, |a| actions.push(a));
    router.handle(RouterInput::Touch {
        scale: 1.0,
        contacts: vec![TouchInput {
            slot: 2, phase: ctk::PointerPhase::Up, position_logical: Some([700.0, 500.0]),
            press_grant: None, time: InputTimestamp::same(after_pen + 10),
        }],
    }, |a| actions.push(a));
    assert!(!actions.iter().any(|a| matches!(a, RouterAction::ContentTouch(_))),
        "dismissal tap must not start a canvas touch");
    let dismissed: Vec<ctk_scene::SurfaceId> = ui_rx.try_iter().flat_map(|m| match m {
        ShellUiMsg::SurfacesDismissed { ids, .. } => ids.iter().copied().collect::<Vec<_>>(),
        _ => Vec::new(),
    }).collect();
    assert_eq!(dismissed, [ctk_scene::SurfaceId::menu(built.scene.hit_regions.menu().unwrap().generation)]);

    app.handle_input(AppInput::SurfacesDismissed { ids: Arc::from(dismissed), now_ns: after_pen + 15 });
    let closed = app.build_scene(vp, 1., after_pen + 20);
    app.on_scene_submitted(3);
    app.notify(AppEvent::ScenePresented { scene_seq: 3, retain_from: 3, scroll_offsets: Arc::from([]), transform_offsets: Arc::from([]), pointer: None, now_ns: after_pen + 21 });
    let closed_tree = app.build_frame_a11y(app.native_popup_a11y().as_ref());
    assert!(!closed_tree.nodes.iter().any(|(_, n)| n.role() == accesskit::Role::Menu));
    assert_eq!(closed_tree.focus, file_opener, "closing the menu restores opener focus");

    shared.ui.publish_presented_hits(3, closed.scene.hit_regions);
    let mut next_actions = Vec::new();
    router.handle(RouterInput::Touch {
        scale: 1.0,
        contacts: vec![TouchInput {
            slot: 3, phase: ctk::PointerPhase::Down, position_logical: Some([700.0, 500.0]),
            press_grant: None, time: InputTimestamp::same(after_pen + 30),
        }],
    }, |a| next_actions.push(a));
    assert!(next_actions.iter().any(|a| matches!(a, RouterAction::ContentTouch(_))),
        "the next touch after dismissal reaches the canvas");
}

#[test]
fn router_is_sole_palm_authority_for_live_canvas_hover_and_pen_pose() {
    use ctk_runtime::router::{ContactInput, InputRouter, InputTimestamp, PenPhase, RouterInput, TouchInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};

    let ms = 1_000_000u64;
    let vp = [1440., 900.];
    let pen_device = Arc::new(test_pen_device(7, 0, 0, "Pen", 0, 0));
    let drive = |app: &mut CapyCtkApp, ui_rx: &mpsc::Receiver<ShellUiMsg>| -> Vec<layer_ui::UiAction> {
        let mut out = Vec::new();
        for msg in ui_rx.try_iter() {
            if let ShellUiMsg::Pointer { phase, source, position_logical, modifiers, press_grant, presentation, input_ns, window_leave, palm, popup_state, .. } = msg {
                let outcome = app.handle_input(AppInput::Pointer {
                    phase, source, pos: position_logical, viewport: vp, modifiers, press_grant, presentation,
                    input_ns, now_ns: input_ns, window_leave, palm, popup_state,
                });
                for op in outcome.ops {
                    if let ctk::OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync { action, .. })) = op {
                        out.push(action);
                    }
                }
            }
        }
        out
    };
    let send_pen = |router: &mut InputRouter, norm: &mut content_input::ContactNormalizer, phase: PenPhase, pos: [f32; 2], tilt: [f32; 2], t: u64| {
        let s = content_input::Sample { position: pos, pressure: if matches!(phase, PenPhase::Down | PenPhase::Move) { 0.5 } else { 0.0 }, tilt, twist: 0.0, distance: if phase == PenPhase::Hover { 0.2 } else { 0.0 }, time_ns: t, phase, estimate: None };
        let meta = content_input::BatchMeta::new(Arc::clone(&pen_device), 7, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, t);
        for batch in norm.normalize_real(meta, &[s]) {
            router.handle(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: Default::default(), press_grant: None }), |_| {});
        }
    };

    let (mut session, mut snap) = make_test_session_and_snap();
    session.dispatch(layer_ui::UiAction::Preferences {
        action: layer_ui::PreferenceAction::Edit {
            id: layer_ui::PreferenceId::IgnoreFingersOnControls,
            value: layer_ui::PreferenceValue::Bool(true),
        },
    }).unwrap();
    snap = snap.publish_session(&mut session, layer_ui::UiChange { regions: layer_ui::regions::SETTINGS, ..Default::default() }, 2);
    let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
    let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
    app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
    let built = app.build_scene(vp, 1., 1);
    app.on_scene_submitted(1);
    app.notify(AppEvent::ScenePresented { scene_seq: 1, retain_from: 1, scroll_offsets: Arc::from([]), transform_offsets: Arc::from([]), pointer: None, now_ns: 2 });
    let shared = Arc::new(RuntimeCore::default());
    shared.shell.layout.store(Arc::new(ctk_runtime::state::ShellLayout {
        size: ctk_runtime::state::SurfaceSize::Logical([1440, 900]),
        scale: 1.0,
        ..Default::default()
    }));
    shared.ui.publish_presented_hits(1, built.scene.hit_regions);
    shared.ui.set_palm(app.palm_config());
    let (ui_tx, ui_rx) = mpsc::channel();
    let mut router = InputRouter::new(Arc::clone(&shared), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)), ShellUiSender::from_channel(ui_tx));
    let mut norm = content_input::ContactNormalizer::new();

    let size_r = app.host.target_rect(TargetQuery::SizeSlider).expect("size slider");
    let size_pt = [size_r.x + size_r.width * 0.5, size_r.y + size_r.height * 0.5];
    let drag_end = if size_r.height >= size_r.width { [size_pt[0], size_pt[1] - 40.0] } else { [size_pt[0] + 40.0, size_pt[1]] };
    for (phase, pos, t) in [
        (ctk::PointerPhase::Down, size_pt, 20 * ms),
        (ctk::PointerPhase::Move, drag_end, 40 * ms),
        (ctk::PointerPhase::Up, drag_end, 60 * ms),
    ] {
        router.handle(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 9, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t) }] }, |_| {});
    }
    let before_hover = drive(&mut app, &ui_rx);
    assert!(!before_hover.is_empty(), "baseline finger drag on left Size slider must work before pen_seen");

    send_pen(&mut router, &mut norm, PenPhase::Hover, [950.0, 450.0], [0.35, 0.0], 100 * ms);
    let _ = drive(&mut app, &ui_rx);
    for (phase, pos, t) in [
        (ctk::PointerPhase::Down, size_pt, 120 * ms),
        (ctk::PointerPhase::Move, drag_end, 140 * ms),
        (ctk::PointerPhase::Up, drag_end, 160 * ms),
    ] {
        router.handle(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 1, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t) }] }, |_| {});
    }
    let blocked = drive(&mut app, &ui_rx);
    assert!(blocked.is_empty(), "first live pen hover on bare canvas must set pen_seen so switch blocks left Size drag: {blocked:?}");

    let (_s2, snap2) = make_test_session_and_snap();
    let (owner2, _rx2) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
    let mut app2 = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner2, Arc::new(CapyChrome::default()));
    app2.notify(AppEvent::Snapshot { snapshot: Arc::new(snap2), now_ns: 0 });
    let built2 = app2.build_scene(vp, 1., 1);
    app2.on_scene_submitted(1);
    app2.notify(AppEvent::ScenePresented { scene_seq: 1, retain_from: 1, scroll_offsets: Arc::from([]), transform_offsets: Arc::from([]), pointer: None, now_ns: 2 });
    let shared2 = Arc::new(RuntimeCore::default());
    shared2.shell.layout.store(Arc::new(ctk_runtime::state::ShellLayout {
        size: ctk_runtime::state::SurfaceSize::Logical([1440, 900]),
        scale: 1.0,
        ..Default::default()
    }));
    shared2.ui.publish_presented_hits(1, built2.scene.hit_regions);
    shared2.ui.set_palm(app2.palm_config());
    let (ui_tx2, ui_rx2) = mpsc::channel();
    let mut router2 = InputRouter::new(Arc::clone(&shared2), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)), ShellUiSender::from_channel(ui_tx2));
    let mut norm2 = content_input::ContactNormalizer::new();

    let slider2 = app2.host.target_rect(TargetQuery::SizeSlider).expect("size slider");
    let upper = [slider2.x + slider2.width * 0.5, slider2.y + 4.0];
    let lower = [slider2.x + slider2.width * 0.5, (slider2.y + slider2.height - 4.0).min(upper[1] + 30.0)];
    let lower_end = if slider2.height >= slider2.width { [lower[0], lower[1] + 30.0] } else { [lower[0] + 40.0, lower[1]] };
    send_pen(&mut router2, &mut norm2, PenPhase::Down, upper, [0.35, 0.0], 100 * ms);
    send_pen(&mut router2, &mut norm2, PenPhase::Up, upper, [0.35, 0.0], 120 * ms);
    let _ = drive(&mut app2, &ui_rx2);
    send_pen(&mut router2, &mut norm2, PenPhase::Hover, [1100.0, 450.0], [0.35, 0.0], 150 * ms);
    let _ = drive(&mut app2, &ui_rx2);
    for (phase, pos, t) in [
        (ctk::PointerPhase::Down, lower, 170 * ms),
        (ctk::PointerPhase::Move, lower_end, 190 * ms),
        (ctk::PointerPhase::Up, lower_end, 210 * ms),
    ] {
        router2.handle(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 2, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t) }] }, |_| {});
    }
    let slider_actions = drive(&mut app2, &ui_rx2);
    assert!(!slider_actions.is_empty(), "after pen moves far right, finger below old pen hit on Size slider must not be blocked by stale UI pose");

    let blend_r = app2.host.target_rect(TargetQuery::LayerBlend).expect("blend button");
    let blend_pt = [blend_r.x + blend_r.width * 0.5, blend_r.y + blend_r.height * 0.5];
    let diag_up_right = [blend_pt[0] + 40.0, blend_pt[1] - 40.0];
    let geom2 = shared2.shell.layout.load().palm_geometry();
    let mut unknown_probe = ctk::ContactArbiter::default();
    unknown_probe.observe_pen_hover(None, diag_up_right, Some([0.0, 0.0]), geom2, &[]);
    assert!(unknown_probe.in_palm_zone(blend_pt, geom2), "precondition: 225 deg down-left must lie inside Unknown-hand zone");
    send_pen(&mut router2, &mut norm2, PenPhase::Down, diag_up_right, [0.35, 0.0], 400 * ms);
    send_pen(&mut router2, &mut norm2, PenPhase::Up, diag_up_right, [0.35, 0.0], 420 * ms);
    let _ = drive(&mut app2, &ui_rx2);
    for (phase, t) in [(ctk::PointerPhase::Down, 600 * ms), (ctk::PointerPhase::Up, 620 * ms)] {
        router2.handle(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot: 3, phase, position_logical: Some(blend_pt), press_grant: None, time: InputTimestamp::same(t) }] }, |_| {});
    }
    let _ = drive(&mut app2, &ui_rx2);
    assert!(app2.menu_live(), "225 deg down-left from right-tilted pen lift must not be swallowed by UI as Unknown hand");
}

fn route_two_tap(router: &mut ctk_runtime::router::InputRouter, session: &mut layer_ui::UiSession<TestDummyRenderer>, vp: [f32; 2], first: [f32; 2], base_t: u64) {
    let ms = 1_000_000;
    let second = [first[0] + 100.0, first[1]];
    route_touches(router, session, vp, &[
        (20, ctk::PointerPhase::Down, first, base_t),
        (21, ctk::PointerPhase::Down, second, base_t + 5 * ms),
        (20, ctk::PointerPhase::Up, first, base_t + 40 * ms),
        (21, ctk::PointerPhase::Up, second, base_t + 45 * ms),
    ]);
}

fn route_touches(router: &mut ctk_runtime::router::InputRouter, session: &mut layer_ui::UiSession<TestDummyRenderer>, vp: [f32; 2], touches: &[(i32, ctk::PointerPhase, [f32; 2], u64)]) {
    use ctk_runtime::router::{InputTimestamp, RouterInput, TouchInput};

    for &(slot, phase, pos, t) in touches {
        let mut actions = Vec::new();
        router.handle(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t) }],
        }, |a| actions.push(a));
        for a in actions {
            if let ctk_runtime::router::RouterAction::ContentTouch(touches) = a {
                for tc in touches {
                    let _ = session.canvas_touch(tc.id, crate::capy_app::to_contact_phase(tc.phase), tc.position_physical, vp, false,
                        tc.time.event_ns, crate::capy_app::to_touch_cancel_reason(tc.cancel_reason));
                }
            }
        }
    }
}

#[test]
fn fingers_in_the_palm_zone_undo_and_move_the_canvas_as_soon_as_the_pen_is_away() {
    use ctk_runtime::router::{ContactInput, InputRouter, PenPhase, RouterInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiSender};

    let ms = 1_000_000u64;
    let vp = [1440.0, 900.0];
    let tip = [700.0, 400.0];
    let palm = [740.0, 460.0];
    for hovers in [false, true] {
        let shared = Arc::new(RuntimeCore::default());
        shared.shell.layout.store(Arc::new(ctk_runtime::state::ShellLayout { size: ctk_runtime::state::SurfaceSize::Logical([1440, 900]), scale: 1.0, ..Default::default() }));
        let (ui_tx, _ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(shared, CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)), ShellUiSender::from_channel(ui_tx));
        let mut norm = content_input::ContactNormalizer::new();
        let (mut session, _) = make_test_session_and_snap();
        session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
        let layers = session.state().layers.len();
        for (phase, t) in [(PenPhase::Down, 100), (PenPhase::Up, 200)].into_iter().chain(hovers.then_some((PenPhase::Hover, 205))) {
            let sample = content_input::Sample { position: tip, pressure: 0.5, tilt: [0.35, 0.0], twist: 0.0, distance: 0.0, time_ns: t * ms, phase, estimate: None };
            let meta = content_input::BatchMeta::new(Arc::new(test_pen_device(7, 0, 0, "Pen", 0, 0)), 7, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, t * ms);
            for batch in norm.normalize_real(meta, &[sample]) {
                router.handle(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: Default::default(), press_grant: None }), |_| {});
            }
        }
        if hovers {
            route_two_tap(&mut router, &mut session, vp, palm, 210 * ms);
            assert_eq!(session.state().layers.len(), layers, "a hand under a hovering pen is a palm");
            router.handle(RouterInput::ContactLeave { contact: 7, time_ns: 300 * ms }, |_| {});
        }
        route_two_tap(&mut router, &mut session, vp, palm, 310 * ms);
        assert_eq!(session.state().layers.len(), layers - 1, "hovers {hovers}: the tap undoes the new layer");
        session.dispatch(layer_ui::UiAction::Preferences {
            action: layer_ui::PreferenceAction::Edit {
                id: layer_ui::PreferenceId::FingerDrawing,
                value: layer_ui::PreferenceValue::Choice(layer_ui::FingerDrawing::ALL.iter().position(|m| *m == layer_ui::FingerDrawing::MoveCanvas).unwrap() as u32),
            },
        }).unwrap();
        let view = session.state().camera.view();
        route_touches(&mut router, &mut session, vp, &[
            (22, ctk::PointerPhase::Down, palm, 400 * ms), (22, ctk::PointerPhase::Move, [palm[0] + 80.0, palm[1]], 420 * ms), (22, ctk::PointerPhase::Up, [palm[0] + 80.0, palm[1]], 440 * ms),
        ]);
        assert_ne!(session.state().camera.view(), view, "hovers {hovers}: one finger moves the canvas");
    }
}

#[test]
fn fingers_reach_every_action_as_soon_as_the_pen_is_away_and_the_finger_switch_still_blocks() {
    use ctk_runtime::router::{ContactInput, InputRouter, InputTimestamp, PenPhase, RouterInput, TouchInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};

    let ms = 1_000_000u64;
    let vp = [1440., 900.];
    let pen_device = Arc::new(test_pen_device(7, 0, 0, "Pen", 0, 0));
    let (mut session, mut snap) = make_test_session_and_snap();
    session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
    let added_id = session.state().layers.iter().find(|l| l.editing).unwrap().id;
    let inactive_id = session.state().layers.iter().find(|l| !l.editing).unwrap().id;
    let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
    let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
    app.set_accessibility_active(true);
    let shared = Arc::new(RuntimeCore::default());
    shared.shell.layout.store(Arc::new(ctk_runtime::state::ShellLayout {
        size: ctk_runtime::state::SurfaceSize::Logical([1440, 900]),
        scale: 1.0,
        ..Default::default()
    }));
    let (ui_tx, ui_rx) = mpsc::channel();
    let mut router = InputRouter::new(Arc::clone(&shared), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)), ShellUiSender::from_channel(ui_tx));
    let mut norm = content_input::ContactNormalizer::new();
    let mut seq = 1u64;
    let publish = |session: &mut _, snap: &mut UiSnapshot, app: &mut CapyCtkApp, shared: &Arc<RuntimeCore>, seq: &mut u64, t: u64| {
        *seq += 1;
        *snap = snap.publish_session(session, layer_ui::UiChange { regions: layer_ui::regions::ALL, ..Default::default() }, *seq);
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: t });
        let built = app.build_scene(vp, 1., t);
        app.on_scene_submitted(*seq);
        app.notify(AppEvent::ScenePresented { scene_seq: *seq, retain_from: *seq, scroll_offsets: Arc::from([]), transform_offsets: Arc::from([]), pointer: None, now_ns: t + 1 });
        shared.ui.publish_presented_hits(*seq, built.scene.hit_regions);
        shared.ui.set_palm(app.palm_config());
    };
    let republish_scene = |app: &mut CapyCtkApp, shared: &Arc<RuntimeCore>, seq: &mut u64, t: u64| {
        *seq += 1;
        let built = app.build_scene(vp, 1., t);
        app.on_scene_submitted(*seq);
        app.notify(AppEvent::ScenePresented { scene_seq: *seq, retain_from: *seq, scroll_offsets: Arc::from([]), transform_offsets: Arc::from([]), pointer: None, now_ns: t + 1 });
        shared.ui.publish_presented_hits(*seq, built.scene.hit_regions);
        shared.ui.set_palm(app.palm_config());
    };
    let drive = |app: &mut CapyCtkApp, ui_rx: &mpsc::Receiver<ShellUiMsg>| -> Vec<layer_ui::UiAction> {
        let mut out = Vec::new();
        for msg in ui_rx.try_iter() {
            let outcome = match msg {
                ShellUiMsg::Pointer { phase, source, position_logical, modifiers, press_grant, presentation, input_ns, window_leave, palm, popup_state, .. } => {
                    app.handle_input(AppInput::Pointer {
                        phase, source, pos: position_logical, viewport: vp, modifiers, press_grant, presentation,
                        input_ns, now_ns: input_ns, window_leave, palm, popup_state,
                    })
                }
                ShellUiMsg::MenuGesture { generation, rows_id, gesture, input_ns, .. } => {
                    app.handle_input(AppInput::MenuGesture { generation, rows_id, gesture, input_ns, now_ns: input_ns })
                }
                _ => continue,
            };
            for op in outcome.ops {
                if let ctk::OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync { action, .. })) = op {
                    out.push(action);
                }
            }
        }
        out
    };
    let hover_leave = |router: &mut InputRouter, norm: &mut content_input::ContactNormalizer, pos: [f32; 2], t: u64| {
        let s = content_input::Sample { position: pos, pressure: 0.0, tilt: [0.35, 0.0], twist: 0.0, distance: 0.2, time_ns: t, phase: PenPhase::Hover, estimate: None };
        let meta = content_input::BatchMeta::new(Arc::clone(&pen_device), 7, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, t);
        for batch in norm.normalize_real(meta, &[s]) {
            router.handle(RouterInput::Contact(ContactInput { batch, scale: 1.0, modifiers: Default::default(), press_grant: None }), |_| {});
        }
        router.handle(RouterInput::ContactLeave { contact: 7, time_ns: t }, |_| {});
    };
    let touch = |router: &mut InputRouter, slot: i32, phase: ctk::PointerPhase, pos: [f32; 2], t: u64| {
        router.handle(RouterInput::Touch { scale: 1.0, contacts: vec![TouchInput { slot, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(t) }] }, |_| {});
    };

    publish(&mut session, &mut snap, &mut app, &shared, &mut seq, 10);

    let row_r = app.host.target_rect(TargetQuery::LayerRow(inactive_id)).expect("inactive layer row");
    let row_a = [row_r.x + row_r.width * 0.5 - 12.0, row_r.y + row_r.height * 0.5];
    let row_b = [row_r.x + row_r.width * 0.5 + 12.0, row_r.y + row_r.height * 0.5];
    hover_leave(&mut router, &mut norm, [950.0, 450.0], 100 * ms);
    touch(&mut router, 1, ctk::PointerPhase::Down, row_a, 110 * ms);
    touch(&mut router, 2, ctk::PointerPhase::Down, row_b, 115 * ms);
    touch(&mut router, 1, ctk::PointerPhase::Up, row_a, 150 * ms);
    touch(&mut router, 2, ctk::PointerPhase::Up, row_b, 160 * ms);
    let row_acts = drive(&mut app, &ui_rx);
    assert_ne!(session.state().layers.iter().find(|l| l.editing).unwrap().id, inactive_id);
    for act in row_acts { session.dispatch_user_action_with_seq(act, 0).unwrap(); }
    assert_eq!(session.state().layers.iter().find(|l| l.editing).unwrap().id, inactive_id, "a two-finger tap picks the layer it lands on");
    assert!(session.state().layer_tools.opacity_popup.is_some(), "and opens its opacity");
    session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::Select { id: added_id, mask: false } }).unwrap();
    publish(&mut session, &mut snap, &mut app, &shared, &mut seq, 1_000 * ms);

    assert!(app.host.open_menu_popup(layer_ui::ApplicationMenu::Layer, ctk_scene::Rect::new(row_a[0], row_a[1], 1.0, 1.0), 2_000 * ms).needs_rebuild);
    republish_scene(&mut app, &shared, &mut seq, 2_010 * ms);
    let menu_tree = app.build_frame_a11y(None);
    let menu_center = |pred: &dyn Fn(&accesskit::Node) -> bool, msg: &str| {
        let b = menu_tree.nodes.iter().find_map(|(_, n)| (n.role() == accesskit::Role::MenuItem && pred(n)).then(|| n.bounds()).flatten()).expect(msg);
        [((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32]
    };
    let del_pt = menu_center(&|n| n.label().is_some_and(|l| l.contains("Delete")), "Delete Layer menu item");
    assert!(session.command(layer_ui::CommandId::DeleteLayer).enabled, "precondition: Delete Layer must be enabled");
    hover_leave(&mut router, &mut norm, [100.0, 450.0], 2_100 * ms);
    let layers_before_del = session.state().layers.len();
    touch(&mut router, 3, ctk::PointerPhase::Down, del_pt, 2_110 * ms);
    touch(&mut router, 3, ctk::PointerPhase::Up, del_pt, 2_130 * ms);
    for act in drive(&mut app, &ui_rx) { session.dispatch_user_action_with_seq(act, 0).unwrap(); }
    assert_eq!(session.state().layers.len(), layers_before_del - 1, "a finger deletes a layer from the menu");
    session.dispatch(layer_ui::UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
    let _ = app.host.close_menu_popup();

    session.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::BlendPerceptual }).unwrap();
    session.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::FrequencySeparation }).unwrap();
    publish(&mut session, &mut snap, &mut app, &shared, &mut seq, 5_000 * ms);
    let fs_tree = app.host.build_accessibility_tree();
    let btn_pt = |label: &str| {
        let b = fs_tree.nodes.iter().find_map(|(_, n)| (n.role() == accesskit::Role::Button && n.label() == Some(label)).then(|| n.bounds()).flatten()).expect(label);
        [((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32]
    };
    let apply_pt = btn_pt("Apply");
    let count_before = session.state().layers.len();
    hover_leave(&mut router, &mut norm, [1_300.0, 800.0], 5_100 * ms);
    touch(&mut router, 5, ctk::PointerPhase::Down, apply_pt, 5_110 * ms);
    touch(&mut router, 5, ctk::PointerPhase::Up, apply_pt, 5_130 * ms);
    for act in drive(&mut app, &ui_rx) { session.dispatch_user_action_with_seq(act, 0).unwrap(); }
    assert!(session.state().layer_tools.frequency_separation.is_none() && session.state().layers.len() > count_before, "a finger applies Frequency Separation");
    for tick in 1..4 { session.frame(tick, tick).unwrap(); }

    session.dispatch(layer_ui::UiAction::Preferences {
        action: layer_ui::PreferenceAction::Edit { id: layer_ui::PreferenceId::IgnoreFingersOnControls, value: layer_ui::PreferenceValue::Bool(true) },
    }).unwrap();
    publish(&mut session, &mut snap, &mut app, &shared, &mut seq, 6_000 * ms);
    let blend_r = app.host.target_rect(TargetQuery::LayerBlend).expect("blend button");
    let blend_pt = [blend_r.x + blend_r.width * 0.5, blend_r.y + blend_r.height * 0.5];
    touch(&mut router, 7, ctk::PointerPhase::Down, blend_pt, 6_100 * ms);
    touch(&mut router, 7, ctk::PointerPhase::Up, blend_pt, 6_120 * ms);
    assert!(ui_rx.try_iter().next().is_none(), "router must suppress ignored chrome touch before reaching UI");

    session.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::ZenMode }).unwrap();
    publish(&mut session, &mut snap, &mut app, &shared, &mut seq, 6_200 * ms);
    let zen_tree = app.build_frame_a11y(None);
    let zen_b = zen_tree.nodes.iter().find_map(|(_, n)| (n.role() == accesskit::Role::Button && n.label().is_some_and(|l| l.contains("Zen"))).then(|| n.bounds()).flatten()).expect("ZenButton");
    let zen_pt = [((zen_b.x0 + zen_b.x1) * 0.5) as f32, ((zen_b.y0 + zen_b.y1) * 0.5) as f32];
    assert!(shared.ui.presented_hits().opaque_hit_at(zen_pt, true).is_some_and(|r| r.allow_finger), "ZenButton must be stamped allow_finger in presented hit regions");
    touch(&mut router, 8, ctk::PointerPhase::Down, zen_pt, 6_250 * ms);
    touch(&mut router, 8, ctk::PointerPhase::Up, zen_pt, 6_270 * ms);
    let zen_acts = drive(&mut app, &ui_rx);
    assert!(zen_acts.iter().any(|a| matches!(a, layer_ui::UiAction::Invoke { command: layer_ui::CommandId::ZenMode })),
        "real router must admit ZenButton via finger_allowed_rects: {zen_acts:?}");
    session.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::ZenMode }).unwrap();

    session.dispatch(layer_ui::UiAction::OpenSettings { page: layer_ui::SettingsPage::Color }).unwrap();
    session.dispatch(layer_ui::UiAction::SavedProfile { action: layer_ui::saved_profiles::SavedProfileAction::Manage }).unwrap();
    publish(&mut session, &mut snap, &mut app, &shared, &mut seq, 6_400 * ms);
    let pm_tree = app.host.build_accessibility_tree();
    let close_b = pm_tree.nodes.iter().find_map(|(_, n)| (n.role() == accesskit::Role::Button && n.label() == Some("Close")).then(|| n.bounds()).flatten()).expect("ProfileManager Close");
    let close_pt = [((close_b.x0 + close_b.x1) * 0.5) as f32, ((close_b.y0 + close_b.y1) * 0.5) as f32];
    touch(&mut router, 9, ctk::PointerPhase::Down, close_pt, 6_450 * ms);
    touch(&mut router, 9, ctk::PointerPhase::Up, close_pt, 6_470 * ms);
    let pm_acts = drive(&mut app, &ui_rx);
    assert!(pm_acts.iter().any(|a| matches!(a, layer_ui::UiAction::SavedProfile { action: layer_ui::saved_profiles::SavedProfileAction::Close })),
        "real router must admit ProfileManager over Preferences: {pm_acts:?}");
    session.dispatch(layer_ui::UiAction::SavedProfile { action: layer_ui::saved_profiles::SavedProfileAction::Close }).unwrap();
    session.dispatch(layer_ui::UiAction::CloseSettings).unwrap();
    session.dispatch(layer_ui::UiAction::Preferences {
        action: layer_ui::PreferenceAction::Edit { id: layer_ui::PreferenceId::IgnoreFingersOnControls, value: layer_ui::PreferenceValue::Bool(false) },
    }).unwrap();
    publish(&mut session, &mut snap, &mut app, &shared, &mut seq, 6_600 * ms);
    touch(&mut router, 10, ctk::PointerPhase::Down, blend_pt, 6_650 * ms);
    touch(&mut router, 10, ctk::PointerPhase::Up, blend_pt, 6_670 * ms);
    let _ = drive(&mut app, &ui_rx);
    assert!(app.menu_live(), "turning ignore_fingers_on_controls off must restore LayerBlend through real router");
    let _ = app.host.close_menu_popup();
    republish_scene(&mut app, &shared, &mut seq, 6_700 * ms);

    let clip_base = 8_000 * ms;
    session.dispatch(layer_ui::UiAction::Effect { action: layer_ui::EffectAction::Insert { effect: "curves".into() } }).unwrap();
    let adj_id = session.state().layers.iter().find(|l| l.editing).unwrap().id;
    session.dispatch(layer_ui::UiAction::OpenSettings { page: layer_ui::SettingsPage::Touch }).unwrap();
    session.dispatch(layer_ui::UiAction::Preferences {
        action: layer_ui::PreferenceAction::OpenActionPicker { trigger: "touch.tap.2".into() },
    }).unwrap();
    session.dispatch(layer_ui::UiAction::Preferences {
        action: layer_ui::PreferenceAction::ChooseAction { id: "layer.clip".into() },
    }).unwrap();
    session.dispatch(layer_ui::UiAction::CloseSettings).unwrap();
    publish(&mut session, &mut snap, &mut app, &shared, &mut seq, clip_base);
    let was_clipped = session.state().layers.iter().find(|l| l.id == adj_id).unwrap().relationship.is_some();
    hover_leave(&mut router, &mut norm, [1_200.0, 400.0], clip_base + 50 * ms);
    route_two_tap(&mut router, &mut session, vp, [520.0, 400.0], clip_base + 60 * ms);
    assert_ne!(session.state().layers.iter().find(|l| l.id == adj_id).unwrap().relationship.is_some(), was_clipped,
        "a two-finger tap runs the action chosen for it");
}

#[test]
fn presented_scene_controls_preferences_access_immediately_after_present_scroll_and_overlap() {
    use ctk_runtime::router::{InputRouter, InputTimestamp, RouterInput, TouchInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};

    let ms = 1_000_000u64;
    let vp = [390.0f32, 844.0];
    let mut session = crate::blank_test_session(
        TestDummyRenderer,
        [390, 844],
        layer_ui::Platform::Ios,
        layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
    ).unwrap();
    session.set_host_attention(true);
    let _ = session.set_viewport(vp, [780, 1688]).unwrap();
    let mut ws = session.state().workspace.clone();
    ws.layout.phone_grid = Some(layer_ui::WorkspacePreset::Illustrator.phone_grid_from(1));
    let _ = session.dispatch(layer_ui::UiAction::RestoreWorkspace { workspace: Box::new(ws) });
    session.dispatch(layer_ui::UiAction::Preferences {
        action: layer_ui::PreferenceAction::Edit {
            id: layer_ui::PreferenceId::IgnoreFingersOnControls,
            value: layer_ui::PreferenceValue::Bool(true),
        },
    }).unwrap();
    let all = layer_ui::UiChange { revision: session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
    let mut snap = UiSnapshot::from_state(session.state(), all, 1);
    snap = snap.publish_session(&mut session, all, 2);
    Arc::make_mut(&mut snap.settings).settings.pen_seen = true;
    let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
    let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
    app.set_accessibility_active(true);
    app.host.set_reduced_motion(true);
    let shared = Arc::new(RuntimeCore::default());
    shared.shell.layout.store(Arc::new(ctk_runtime::state::ShellLayout {
        size: ctk_runtime::state::SurfaceSize::Logical([390, 844]),
        scale: 2.0,
        ..Default::default()
    }));
    let (ui_tx, ui_rx) = mpsc::channel();
    let mut router = InputRouter::new(Arc::clone(&shared), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)), ShellUiSender::from_channel(ui_tx));
    let mut seq = 0u64;

    let mut submit_and_present = |app: &mut CapyCtkApp, snap: &UiSnapshot, t: u64| {
        seq += 1;
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: t });
        let built = app.build_scene(vp, 2.0, t);
        shared.ui.set_palm(app.palm_config());
        app.on_scene_submitted(seq);
        shared.ui.publish_presented_hits(seq, built.scene.hit_regions);
    };
    let drive = |app: &mut CapyCtkApp, session: &mut layer_ui::UiSession<TestDummyRenderer>, snap: &mut UiSnapshot, rev: u64| -> Vec<layer_ui::UiAction> {
        let mut acts = Vec::new();
        for msg in ui_rx.try_iter() {
            if let ShellUiMsg::Pointer { phase, source, position_logical, modifiers, press_grant, presentation, input_ns, window_leave, palm, popup_state, .. } = msg {
                let out = app.handle_input(AppInput::Pointer {
                    phase, source, pos: position_logical, viewport: vp, modifiers, press_grant, presentation,
                    input_ns, now_ns: input_ns, window_leave, palm, popup_state,
                });
                for op in out.ops {
                    if let ctk::OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync { action, .. })) = op {
                        let mut ch = session.dispatch(action.clone()).unwrap();
                        ch.regions |= layer_ui::regions::SETTINGS;
                        *snap = snap.publish_session(session, ch, rev);
                        let loc = session.localization().clone();
                        let label = layer_ui::DocumentTabLabel::new(1, &session.state().document_file, &loc);
                        let selector = layer_ui::DrawingSelector::new(&[label], 1, &session.command(layer_ui::CommandId::NewDocument), &loc);
                        snap.phone_menu = session.phone_menu()
                            .filter(|_| session.state().phone.menu)
                            .map(|menu| Arc::new(menu.view(&selector, layer_ui::Platform::Ios, &loc)));
                        Arc::make_mut(&mut snap.settings).settings.pen_seen = true;
                        acts.push(action);
                    }
                }
            }
        }
        acts
    };

    submit_and_present(&mut app, &snap, 10 * ms);
    app.notify(AppEvent::ScenePresented { scene_seq: 1, retain_from: 1, scroll_offsets: Arc::from([]), transform_offsets: Arc::from([]), pointer: None, now_ns: 12 * ms });

    let tree1 = app.build_frame_a11y(None);
    let menu_b = tree1.nodes.iter().find_map(|(_, n)| (n.role() == accesskit::Role::Button && n.label().is_some_and(|l| l.eq_ignore_ascii_case("Main menu") || l == "Menu")).then(|| n.bounds()).flatten()).expect("phone Menu tile");
    let menu_pt = [((menu_b.x0 + menu_b.x1) * 0.5) as f32, ((menu_b.y0 + menu_b.y1) * 0.5) as f32];
    for (phase, t) in [(ctk::PointerPhase::Down, 20 * ms), (ctk::PointerPhase::Up, 40 * ms)] {
        router.handle(RouterInput::Touch { scale: 2.0, contacts: vec![TouchInput { slot: 1, phase, position_logical: Some(menu_pt), press_grant: None, time: InputTimestamp::same(t) }] }, |_| {});
    }
    let open_acts = drive(&mut app, &mut session, &mut snap, 2);
    assert!(!open_acts.is_empty() && snap.layout.phone.menu, "phone Menu tile must open phone menu: {open_acts:?}");

    submit_and_present(&mut app, &snap, 60 * ms);
    app.notify(AppEvent::ScenePresented { scene_seq: 2, retain_from: 2, scroll_offsets: Arc::from([]), transform_offsets: Arc::from([]), pointer: None, now_ns: 61 * ms });
    let strip_idx = snap.phone_menu.as_deref().expect("open phone menu").strip.iter()
        .position(|item| item.action.as_ref().is_some_and(layer_ui::UiAction::opens_preferences))
        .expect("Settings strip entry");
    let strip_id = format!("phone-menu-strip-{strip_idx}");
    let tree2 = app.build_frame_a11y(None);
    let settings_b = tree2.nodes.iter().find_map(|(_, n)| {
        (n.author_id() == Some(strip_id.as_str())).then(|| n.bounds()).flatten()
    }).expect("visible phone menu Settings strip button");
    let settings_pt = [((settings_b.x0 + settings_b.x1) * 0.5) as f32, ((settings_b.y0 + settings_b.y1) * 0.5) as f32];
    for (phase, t) in [(ctk::PointerPhase::Down, 80 * ms), (ctk::PointerPhase::Up, 100 * ms)] {
        router.handle(RouterInput::Touch { scale: 2.0, contacts: vec![TouchInput { slot: 2, phase, position_logical: Some(settings_pt), press_grant: None, time: InputTimestamp::same(t) }] }, |_| {});
    }
    let pref_acts = drive(&mut app, &mut session, &mut snap, 3);
    assert!(pref_acts.iter().any(|a| a.opens_preferences()),
        "first finger tap on newly presented phone menu Settings strip must open Preferences without waiting for another rebuild: {pref_acts:?}");
}

#[test]
fn in_window_menu_hover_and_scroll_reuse_lower_layer_commands_and_elevated_blur_masks() {
    let (_session, snap) = make_test_session_and_snap();
    let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
    let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
    let vp = [1440., 900.];
    let extent = [1440, 900];
    app.set_accessibility_active(true);
    app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
    app.build_scene(vp, 1., 1);
    let r = app.host.target_rect(TargetQuery::LayerBlend).expect("mounted LayerBlend button");
    let trigger = [r.x + r.width * 0.5, r.y + r.height * 0.5];
    for (phase, now_ns) in [(ctk::PointerPhase::Down, 10), (ctk::PointerPhase::Up, 11)] {
        app.handle_input(AppInput::Pointer {
            phase, source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
            pos: trigger, viewport: vp, modifiers: Default::default(), press_grant: None,
            presentation: None, input_ns: now_ns, now_ns, window_leave: false, palm: ctk::PalmTouch::NONE, popup_state: ctk_scene::PopupPressState::NONE,
        });
    }
    let _ = app.build_scene(vp, 1., 12);
    let settled = app.build_scene(vp, 1., 500_000_000);
    let menu = settled.scene.hit_regions.menu().expect("open File menu").clone();
    let pane = &menu.panes[0];
    let base_cls = ctk_render::classify_glass(&settled.scene, extent);
    let menu_layer = base_cls.elevated.last().expect("reserved elevated menu layer");
    let split = menu_layer.split_idx;
    assert!(split > 0 && !menu_layer.masks.is_empty());
    let lower_punches = |cls: &ctk_render::GlassClassification| -> Vec<_> {
        cls.punches.iter().filter(|p| p.cmd_idx < split).map(|p| (p.cmd_idx, p.overlap, p.strength)).collect()
    };
    let base_lower_cmds = &settled.scene.display_list.commands[..split];
    let base_menu_cmds = &settled.scene.display_list.commands[split..];
    let base_lower_punches = lower_punches(&base_cls);
    let base_menu_masks = menu_layer.masks.clone();

    let hover_pos = [pane.outline.rect.x + 24.0, pane.outline.rect.y + 72.0];
    let hovered = app.handle_input(AppInput::MenuMotion {
        generation: menu.generation, pos: hover_pos, now_ns: 600_000_000,
    });
    assert!(hovered.dirty.rebuild);
    let hover_scene = app.build_scene(vp, 1., 600_000_001);
    let hover_cls = ctk_render::classify_glass(&hover_scene.scene, extent);
    let hover_layer = hover_cls.elevated.last().expect("menu layer after hover");
    assert_eq!(hover_cls.elevated.len(), base_cls.elevated.len());
    assert_eq!(hover_layer.split_idx, split);
    assert_eq!(&hover_scene.scene.display_list.commands[..split], base_lower_cmds,
        "hovering a menu row must keep lower chrome commands identical for snapshot reuse");
    assert_eq!(lower_punches(&hover_cls), base_lower_punches);
    assert_eq!(hover_layer.masks, base_menu_masks,
        "hovering a menu row must keep the menu backdrop masks identical for blur reuse");
    assert_ne!(&hover_scene.scene.display_list.commands[split..], base_menu_cmds);

    let scrolled = app.handle_input(AppInput::MenuGesture {
        generation: menu.generation,
        rows_id: pane.rows_id,
        gesture: ctk_runtime::state::PopupGesture::Scroll { pos: hover_pos, delta_y: 48.0 },
        input_ns: 700_000_000,
        now_ns: 700_000_000,
    });
    assert!(scrolled.dirty.rebuild);
    let scroll_scene = app.build_scene(vp, 1., 700_000_001);
    let scroll_cls = ctk_render::classify_glass(&scroll_scene.scene, extent);
    let scroll_layer = scroll_cls.elevated.last().expect("menu layer after scroll");
    assert_eq!(scroll_cls.elevated.len(), base_cls.elevated.len());
    assert_eq!(scroll_layer.split_idx, split);
    assert_eq!(&scroll_scene.scene.display_list.commands[..split], base_lower_cmds,
        "scrolling a tall menu must keep lower chrome commands identical for snapshot reuse");
    assert_eq!(lower_punches(&scroll_cls), base_lower_punches);
    assert_eq!(scroll_layer.masks, base_menu_masks,
        "scrolling a tall menu must keep the menu backdrop masks identical for blur reuse");
    assert_ne!(&scroll_scene.scene.display_list.commands[split..], &hover_scene.scene.display_list.commands[split..]);
}

#[test]
fn wheeled_menu_rejects_stale_router_click_before_present_and_runs_new_row_after_present() {
    use ctk_runtime::router::{InputRouter, InputTimestamp, RouterInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};

    let (_session, snap) = make_test_session_and_snap();
    let flat_actions: Vec<Option<layer_ui::UiAction>> = snap.document.layer_tools.blend_menu
        .as_ref().expect("blend menu").sections.iter().flatten()
        .map(|item| item.action.clone()).collect();
    let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
    let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
    let vp = [1440., 900.];
    app.set_accessibility_active(true);
    app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: 0 });
    let _ = app.build_scene(vp, 1., 1);
    let r = app.host.target_rect(TargetQuery::LayerBlend).expect("mounted LayerBlend button");
    let trigger = [r.x + r.width * 0.5, r.y + r.height * 0.5];
    for (phase, now_ns) in [(ctk::PointerPhase::Down, 10), (ctk::PointerPhase::Up, 11)] {
        app.handle_input(AppInput::Pointer {
            phase, source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
            pos: trigger, viewport: vp, modifiers: Default::default(), press_grant: None,
            presentation: None, input_ns: now_ns, now_ns, window_leave: false, palm: ctk::PalmTouch::NONE, popup_state: ctk_scene::PopupPressState::NONE,
        });
    }
    let _ = app.build_scene(vp, 1., 12);
    let settled = app.build_scene(vp, 1., 500_000_000);
    let menu = settled.scene.hit_regions.menu().expect("open blend menu").clone();
    let pane = &menu.panes[0];
    let (row_idx_before, row_rect) = pane.rows[1];
    let pos = [row_rect.x + row_rect.width * 0.5, row_rect.y + row_rect.height * 0.5];

    let shared = Arc::new(RuntimeCore::default());
    shared.ui.set_hit_regions(settled.scene.hit_regions.clone());
    let (ui_tx, ui_rx) = mpsc::channel();
    let mut router = InputRouter::new(
        Arc::clone(&shared),
        CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
        ShellUiSender::from_channel(ui_tx),
    );
    let mods = ctk::KeyModifiers::default();
    let route_click = |router: &mut InputRouter, ui_rx: &mpsc::Receiver<ShellUiMsg>, app: &mut CapyCtkApp, now_ns: u64| {
        router.handle(RouterInput::PointerEnter { position_logical: pos, scale: 1., modifiers: mods, time: InputTimestamp::same(now_ns) }, |_| {});
        router.handle(RouterInput::PointerButton {
            button: ctk::MouseButton::Primary, pressed: true, scale: 1., modifiers: mods,
            press_grant: None, time: InputTimestamp::same(now_ns),
        }, |_| {});
        router.handle(RouterInput::PointerButton {
            button: ctk::MouseButton::Primary, pressed: false, scale: 1., modifiers: mods,
            press_grant: None, time: InputTimestamp::same(now_ns + 1),
        }, |_| {});
        let mut actions = Vec::new();
        for msg in ui_rx.try_iter() {
            if let ShellUiMsg::MenuPointerClick { generation, rows_id, row, source, position_logical, input_ns } = msg {
                let out = app.handle_input(AppInput::MenuClick {
                    generation, rows_id, row, source, pos: position_logical, now_ns: input_ns,
                });
                for op in out.ops {
                    if let ctk_runtime::ui::OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync { action, .. })) = op {
                        actions.push(action);
                    }
                }
            }
        }
        actions
    };

    let scrolled = app.handle_input(AppInput::MenuGesture {
        generation: menu.generation,
        rows_id: pane.rows_id,
        gesture: ctk_runtime::state::PopupGesture::Scroll { pos, delta_y: 96.0 },
        input_ns: 600_000_000,
        now_ns: 600_000_000,
    });
    assert!(scrolled.dirty.rebuild);

    let stale_actions = route_click(&mut router, &ui_rx, &mut app, 600_000_010);
    assert!(stale_actions.is_empty() && app.menu_live(),
        "stale press routed against pre-scroll hits must not activate a shifted row: {stale_actions:?}");

    let after_scroll = app.build_scene(vp, 1., 600_000_020);
    let scrolled_menu = after_scroll.scene.hit_regions.menu().expect("scrolled blend menu");
    let row_idx_after = scrolled_menu.panes[0].hit_row(pos).expect("new visible row under cursor");
    assert_ne!(row_idx_after, row_idx_before, "scroll must bring a different row under the cursor");
    shared.ui.set_hit_regions(after_scroll.scene.hit_regions);

    let expected_before = flat_actions.get(row_idx_before).cloned().flatten().expect("pre-scroll row action");
    let expected_after = flat_actions.get(row_idx_after).cloned().flatten().expect("post-scroll row action");
    assert_ne!(expected_after, expected_before, "scroll must bring a distinct blend value under the cursor");
    let fresh_actions = route_click(&mut router, &ui_rx, &mut app, 600_000_030);
    assert_eq!(fresh_actions, vec![expected_after],
        "fresh press after presentation must execute the exact newly visible blend value");
    assert!(!app.menu_live());
}

#[test]
fn both_bar_more_editors_with_nested_dropdown_dismiss_and_consume_through_release_and_cancel() {
    use ctk_runtime::router::{ContactInput, InputRouter, InputTimestamp, PenPhase, RouterAction, RouterInput, TouchInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};

    let vp = [1440., 900.];
    let extent = [1440, 900];
    let make_app = |preset: layer_ui::WorkspacePreset, command: layer_ui::CommandId| {
        let mut session = crate::blank_test_session(
            TestDummyRenderer,
            [1440, 900],
            layer_ui::Platform::Gtk,
            layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
        ).unwrap();
        session.set_host_attention(true);
        let layout = preset.layout(layer_ui::Platform::Gtk);
        let prepared = layer_ui::PreparedWorkspace::new(
            layer_ui::WorkspaceCapture::from_template(&layout).unwrap(),
        ).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        let _ = session.set_viewport(vp, extent);
        let mut change = session.dispatch(layer_ui::UiAction::Invoke { command }).unwrap();
        for tick in 1..=3 {
            change.regions |= session.frame(tick, tick).unwrap().regions;
        }
        change.regions |= layer_ui::regions::ALL;
        let mut snap = UiSnapshot::from_state(session.state(), change, 0).publish_session(&mut session, change, 1);
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.set_accessibility_active(true);
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1 });
        for step in 1..=3u64 {
            let built = app.build_scene(vp, 1., step * 10_000_000);
            let mut follow: Vec<layer_ui::UiAction> = built.actions.into_iter().filter_map(|CapyAction(msg)| match msg {
                OwnerMsg::DispatchAsync { action, .. } => Some(action),
                _ => None,
            }).collect();
            if let Some(p) = session.canvas_bar_presentation().copied().filter(|p| p.layout.is_none() && p.suppressed) {
                follow.push(layer_ui::UiAction::RevealCanvasBar { context: p.context, hold: p.hold });
            }
            if follow.is_empty() {
                break;
            }
            for action in follow {
                let c = session.dispatch(action).unwrap();
                snap = snap.publish_session(&mut session, c, step + 1);
            }
            app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: step * 10_000_000 + 1 });
        }
        let _ = app.build_scene(vp, 1., 40_000_000);
        (session, app)
    };
    let click_a11y = |app: &mut CapyCtkApp, target_node: accesskit::NodeId, now_ns: u64| {
        app.handle_input(AppInput::AccessibilityAction {
            request: accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node,
                data: None,
            },
            now_ns,
        })
    };
    let find_node = |app: &mut CapyCtkApp, what: &str, pred: &dyn Fn(&accesskit::Node) -> bool| -> accesskit::NodeId {
        let tree = app.build_frame_a11y(app.native_popup_a11y().as_ref());
        tree.nodes.iter().find(|(_, node)| pred(node)).unwrap_or_else(|| panic!("expected a11y node: {what}")).0
    };
    let pen_batch = |device: &Arc<content_input::InputDevice>, normalizer: &mut content_input::ContactNormalizer, phase: PenPhase, pos: [f32; 2], time_ns: u64| {
        let pressure = if matches!(phase, PenPhase::Down | PenPhase::Move) { 0.5 } else { 0.0 };
        let sample = content_input::Sample { position: pos, pressure, tilt: [0.0; 2], twist: 0.0, distance: 0.0, time_ns, phase, estimate: None };
        let meta = content_input::BatchMeta::new(Arc::clone(device), 9, content_input::ToolKind::Pen, content_input::SampleFlags::NONE, time_ns);
        normalizer.normalize_real(meta, &[sample]).pop().unwrap()
    };

    let (_session_fill, mut fill_app) = make_app(layer_ui::WorkspacePreset::Painter, layer_ui::CommandId::Fill);
    let settings_more = find_node(&mut fill_app, "settings-bar-more", &|n| n.author_id() == Some("settings-bar-more"));
    let _ = click_a11y(&mut fill_app, settings_more, 100_000_000);
    let _ = fill_app.build_scene(vp, 1., 100_000_001);
    let mid_enter = fill_app.build_scene(vp, 1., 175_000_000);
    let enter_cls = ctk_render::classify_glass(&mid_enter.scene, extent);
    let enter_strengths: Vec<f32> = enter_cls.elevated.iter().flat_map(|l| l.masks.iter().map(|m| m.strength)).collect();
    assert!(enter_strengths.iter().any(|&s| s > 0.05 && s < 0.95),
        "mounted Settings More editor must emit fractional elevated blur strength mid-entrance: {enter_strengths:?}");

    let settled_editor = fill_app.build_scene(vp, 1., 400_000_000);
    assert!(settled_editor.scene.hit_regions.popover().is_some_and(|r| r.preset.blocks_canvas(ctk_scene::HitPointerKind::Mouse)));
    let close_gaps = find_node(&mut fill_app, "settings-bar-popover dropdown", &|n| {
        n.author_id().is_some_and(|id| id.starts_with("settings-bar-popover-")) && n.has_popup().is_some()
    });
    let _ = click_a11y(&mut fill_app, close_gaps, 450_000_000);
    let nested_open = fill_app.build_scene(vp, 1., 500_000_000);
    let editor_receipt = nested_open.scene.hit_regions.popover().expect("Settings More consuming editor");
    let editor_rect = nested_open.scene.hit_regions.surface_bounds(editor_receipt.id).expect("Settings More bounds");
    assert!(editor_receipt.preset.blocks_canvas(ctk_scene::HitPointerKind::Mouse));
    assert!(nested_open.scene.hit_regions.menu().is_some(), "nested Close gaps menu");

    fill_app.handle_input(AppInput::WindowFocus { focused: false, now_ns: 520_000_000 });
    let after_blur = fill_app.build_scene(vp, 1., 520_000_001);
    assert!(after_blur.scene.hit_regions.menu().is_none() && after_blur.scene.hit_regions.popover().is_none() && !fill_app.menu_live(),
        "window focus loss must close both the nested dropdown and consuming editor immediately");
    let mid_exit = fill_app.build_scene(vp, 1., 570_000_000);
    let exit_cls = ctk_render::classify_glass(&mid_exit.scene, extent);
    let editor_exit_strengths: Vec<f32> = exit_cls.elevated.iter().flat_map(|l| l.masks.iter())
        .filter(|m| matches!(m.shape, ctk_render::BackdropMaskShape::Rounded { bounds, .. }
            if (bounds[0] - editor_rect.x).abs() < 24.0
                && (bounds[2] - editor_rect.width).abs() < 32.0
                && (bounds[3] - editor_rect.height).abs() < 32.0))
        .map(|m| m.strength)
        .collect();
    assert!(editor_exit_strengths.iter().any(|&s| s > 0.05 && s < 0.95),
        "closing the mounted editor must keep fractional elevated blur strength on the editor mask itself: {editor_exit_strengths:?}");
    assert!(mid_exit.scene.hit_regions.popover().is_none(), "hits stay dropped during exit fade");

    let open_case = |nested_settings: bool| {
        if nested_settings {
            let (_s, mut owner_app) = make_app(layer_ui::WorkspacePreset::Painter, layer_ui::CommandId::Fill);
            let more = find_node(&mut owner_app, "settings-bar-more", &|n| n.author_id() == Some("settings-bar-more"));
            let _ = click_a11y(&mut owner_app, more, 100_000_000);
            let _ = owner_app.build_scene(vp, 1., 400_000_000);
            let dd = find_node(&mut owner_app, "settings-bar-popover dropdown", &|n| {
                n.author_id().is_some_and(|id| id.starts_with("settings-bar-popover-")) && n.has_popup().is_some()
            });
            let _ = click_a11y(&mut owner_app, dd, 450_000_000);
            let open_scene = owner_app.build_scene(vp, 1., 500_000_000);
            let ed_id = open_scene.scene.hit_regions.popover().expect("Settings editor").id;
            let menu_id = ctk_scene::SurfaceId::menu(open_scene.scene.hit_regions.menu().expect("nested dropdown").generation);
            (owner_app, open_scene.scene.hit_regions, ed_id, Some(menu_id))
        } else {
            let (s_crop, mut owner_app) = make_app(layer_ui::WorkspacePreset::Painter, layer_ui::CommandId::Crop);
            let bar_more = find_node(&mut owner_app, "canvas-bar-more", &|n| n.author_id() == Some("canvas-bar-more"));
            let _ = click_a11y(&mut owner_app, bar_more, 100_000_000);
            let _ = owner_app.build_scene(vp, 1., 110_000_000);
            let size_label = layer_ui::CanvasBarEditorGroup::CropSize.label(s_crop.localization());
            let size_item = find_node(&mut owner_app, "CropSize menu item", &|n| {
                n.role() == accesskit::Role::MenuItem && n.label() == Some(size_label.as_ref())
            });
            let _ = click_a11y(&mut owner_app, size_item, 120_000_000);
            let open_scene = owner_app.build_scene(vp, 1., 300_000_000);
            let ed = open_scene.scene.hit_regions.popover().expect("Command bar Size editor");
            assert!(ed.preset.blocks_canvas(ctk_scene::HitPointerKind::Mouse));
            (owner_app, open_scene.scene.hit_regions, ed.id, None)
        }
    };
    let outside = [200.0, 200.0];
    let mods = ctk::KeyModifiers::default();
    let pen_device = Arc::new(test_pen_device(9, 0, 0, "Pen", 0, 0));

    for (label, nested_settings) in [("settings-more + close-gaps", true), ("command-bar-more size", false)] {
        for end_with_cancel in [false, true] {
            let (mut owner_app, regions, editor_id, menu_id) = open_case(nested_settings);
            let curve = regions.corner_curve();
            assert!(regions.hit_test(outside).is_none_or(|r| r.surface != Some(editor_id)), "{label}: test point must be outside the editor");
            assert!(regions.menu().is_none_or(|m| !m.contains(outside, curve)), "{label}: test point must be outside the menu");
            assert!(!regions.opaque_at(outside), "{label}: test point must be over the canvas");
            let shared = Arc::new(RuntimeCore::default());
            let (ui_tx, ui_rx) = mpsc::channel();
            let mut router = InputRouter::new(
                Arc::clone(&shared),
                CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
                ShellUiSender::from_channel(ui_tx),
            );
            let publish = |shared: &Arc<RuntimeCore>| {
                shared.ui.set_hit_regions(regions.clone());
            };
            let check_dismissals = |ui_rx: &mpsc::Receiver<ShellUiMsg>, kind: &str, expect_dismissal: bool| {
                let msgs: Vec<_> = ui_rx.try_iter().collect();
                let dismissed: Vec<ctk_scene::SurfaceId> = msgs.iter().flat_map(|m| match m {
                    ShellUiMsg::SurfacesDismissed { ids, .. } => ids.iter().copied().collect::<Vec<_>>(),
                    _ => Vec::new(),
                }).collect();
                let transient_count = dismissed.iter().filter(|&&id| id == editor_id).count();
                let menu_count = dismissed.iter().filter(|&&id| Some(id) == menu_id).count();
                let pointer_count = msgs.iter().filter(|m| matches!(m, ShellUiMsg::Pointer { .. } | ShellUiMsg::PointerSecondary { .. })).count();
                let expected = usize::from(expect_dismissal);
                assert_eq!(transient_count, expected, "{label} {kind}: expected {expected} transient dismissal");
                assert_eq!(menu_count, usize::from(expect_dismissal && menu_id.is_some()), "{label} {kind}: expected menu dismissal count");
                assert_eq!(pointer_count, 0, "{label} {kind}: dismissal must not reach underlying UI");
                msgs
            };

            publish(&shared);
            let mut actions = Vec::new();
            router.handle(RouterInput::PointerEnter { position_logical: outside, scale: 1., modifiers: mods, time: InputTimestamp::same(10) }, |a| actions.push(a));
            router.handle(RouterInput::PointerButton { button: ctk::MouseButton::Primary, pressed: true, scale: 1., modifiers: mods, press_grant: None, time: InputTimestamp::same(10) }, |a| actions.push(a));
            router.handle(RouterInput::PointerMove { buttons: None, position_logical: [outside[0] + 12., outside[1]], scale: 1., modifiers: mods, time: InputTimestamp::same(11) }, |a| actions.push(a));
            if end_with_cancel {
                router.handle(RouterInput::PointerCancel { scale: 1., time: InputTimestamp::same(12) }, |a| actions.push(a));
            } else {
                router.handle(RouterInput::PointerButton { button: ctk::MouseButton::Primary, pressed: false, scale: 1., modifiers: mods, press_grant: None, time: InputTimestamp::same(12) }, |a| actions.push(a));
            }
            assert!(!actions.iter().any(|a| matches!(a, RouterAction::ContentPointer { .. })), "{label} mouse dismissal leaked to canvas");
            let mouse_msgs = check_dismissals(&ui_rx, if end_with_cancel { "mouse cancel" } else { "mouse up" }, true);
            let mut next = Vec::new();
            router.handle(RouterInput::PointerButton { button: ctk::MouseButton::Primary, pressed: true, scale: 1., modifiers: mods, press_grant: None, time: InputTimestamp::same(13) }, |a| next.push(a));
            router.handle(RouterInput::PointerButton { button: ctk::MouseButton::Primary, pressed: false, scale: 1., modifiers: mods, press_grant: None, time: InputTimestamp::same(14) }, |a| next.push(a));
            assert!(next.iter().any(|a| matches!(a, RouterAction::ContentPointer { phase: ctk::PointerPhase::Down, .. })),
                "{label} next mouse stroke must reach canvas");

            for msg in mouse_msgs {
                if let ShellUiMsg::SurfacesDismissed { ids, input_ns, .. } = msg {
                    owner_app.handle_input(AppInput::SurfacesDismissed { ids, now_ns: input_ns });
                }
            }
            let closed = owner_app.build_scene(vp, 1., 510_000_000);
            assert!(closed.scene.hit_regions.menu().is_none() && closed.scene.hit_regions.popover().is_none() && !owner_app.menu_live(),
                "{label} cancel={end_with_cancel}: feeding unchanged router dismissals back to the originating owner must close all levels");

            let shared_t = Arc::new(RuntimeCore::default());
            let (ui_tx_t, ui_rx_t) = mpsc::channel();
            let mut router_t = InputRouter::new(
                Arc::clone(&shared_t),
                CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
                ShellUiSender::from_channel(ui_tx_t),
            );
            publish(&shared_t);
            let end_phase = if end_with_cancel { ctk::PointerPhase::Cancel } else { ctk::PointerPhase::Up };
            let mut actions = Vec::new();
            for (phase, pos, ns) in [
                (ctk::PointerPhase::Down, outside, 20),
                (ctk::PointerPhase::Move, [outside[0] + 15., outside[1]], 21),
                (end_phase, [outside[0] + 15., outside[1]], 22),
            ] {
                router_t.handle(RouterInput::Touch { scale: 1., contacts: vec![TouchInput {
                    slot: 1, phase, position_logical: Some(pos), press_grant: None, time: InputTimestamp::same(ns),
                }] }, |a| actions.push(a));
            }
            assert!(!actions.iter().any(|a| matches!(a, RouterAction::ContentTouch(_))), "{label} touch dismissal leaked to canvas");
            check_dismissals(&ui_rx_t, if end_with_cancel { "touch cancel" } else { "touch up" }, !end_with_cancel);
            let mut next = Vec::new();
            router_t.handle(RouterInput::Touch { scale: 1., contacts: vec![TouchInput {
                slot: 2, phase: ctk::PointerPhase::Down, position_logical: Some(outside), press_grant: None, time: InputTimestamp::same(23),
            }] }, |a| next.push(a));
            assert_eq!(next.iter().any(|a| matches!(a, RouterAction::ContentTouch(_))), !end_with_cancel,
                "{label} cancel={end_with_cancel}: next touch reaches canvas iff prior press dismissed");

            let shared_p = Arc::new(RuntimeCore::default());
            let (ui_tx_p, ui_rx_p) = mpsc::channel();
            let mut router_p = InputRouter::new(
                Arc::clone(&shared_p),
                CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
                ShellUiSender::from_channel(ui_tx_p),
            );
            publish(&shared_p);
            let mut normalizer = content_input::ContactNormalizer::new();
            let pen_end = if end_with_cancel { PenPhase::Cancel } else { PenPhase::Up };
            let mut actions = Vec::new();
            for (phase, pos, ns) in [
                (PenPhase::Down, outside, 30),
                (PenPhase::Move, [outside[0] + 15., outside[1]], 31),
                (pen_end, [outside[0] + 15., outside[1]], 32),
            ] {
                let batch = pen_batch(&pen_device, &mut normalizer, phase, pos, ns);
                router_p.handle(RouterInput::Contact(ContactInput { batch, scale: 1., modifiers: mods, press_grant: None }), |a| actions.push(a));
            }
            assert!(!actions.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })), "{label} pen dismissal leaked to canvas");
            check_dismissals(&ui_rx_p, if end_with_cancel { "pen cancel" } else { "pen up" }, !end_with_cancel);
            let mut next = Vec::new();
            let batch = pen_batch(&pen_device, &mut normalizer, PenPhase::Down, outside, 33);
            router_p.handle(RouterInput::Contact(ContactInput { batch, scale: 1., modifiers: mods, press_grant: None }), |a| next.push(a));
            assert_eq!(next.iter().any(|a| matches!(a, RouterAction::ContentContact { .. })), !end_with_cancel,
                "{label} cancel={end_with_cancel}: next pen stroke reaches canvas iff prior press dismissed");

            if !end_with_cancel {
                let shared_s = Arc::new(RuntimeCore::default());
                let (ui_tx_s, ui_rx_s) = mpsc::channel();
                let mut router_s = InputRouter::new(
                    Arc::clone(&shared_s),
                    CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
                    ShellUiSender::from_channel(ui_tx_s),
                );
                publish(&shared_s);
                assert!(router_s.try_secondary_click(ctk::PointerSource::Pen { tool_id: 9 }, Some(outside), mods, 40, |_| {}));
                check_dismissals(&ui_rx_s, "pen side-button", true);
            }
        }
    }
}

#[test]
fn menu_open_and_close_damage_stays_within_menu_bounds_without_full_redraw() {
    use ctk::{PointerPhase, PointerSource};
    use ctk_render::GlassClassification;
    use ctk_runtime::ui::{AppInput, CtkApp};
    use ctk_scene::{PixelRect, Rect};

    let frame_ns = 11_111_111u64;
    let cases = [
        ("movinkpad11", layer_ui::Platform::Android, [2000. / 1.5, 1200. / 1.5], 1.5f32, [2000u32, 1200], false),
        ("desktop", layer_ui::Platform::Gtk, [1440., 900.], 1.0, [1440, 900], true),
    ];

    for (host_label, platform, vp, scale, extent, outline) in cases {
        let (mut session, mut snap, mut snap_seq) = measured_preset(vp, platform, layer_ui::WorkspacePreset::Painter, scale);
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.host = layer_ui_app::WorkspaceHost::with_platform(platform);
        app.host.set_window_chrome(ctk::WindowChromeState { outline, ..Default::default() });
        app.set_accessibility_active(true);
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 0 });

        let mut glass = GlassClassification::default();
        let mut scene_seq = 0u64;
        let mut now_ns = frame_ns;

        let step = |app: &mut CapyCtkApp, glass: &mut GlassClassification, scene_seq: &mut u64, now_ns: u64| {
            let built = app.build_scene(vp, scale, now_ns);
            *scene_seq += 1;
            app.on_scene_submitted(*scene_seq);
            app.notify(AppEvent::ScenePresented {
                scene_seq: *scene_seq,
                retain_from: *scene_seq,
                scroll_offsets: Arc::from([]),
                transform_offsets: Arc::from([]),
                pointer: None,
                now_ns,
            });
            ctk_render::classify_glass_into(&built.scene, extent, glass);
            (built.scene, built.actions, built.animating)
        };

        for _ in 0..4 {
            let (_, actions, _) = step(&mut app, &mut glass, &mut scene_seq, now_ns);
            let mut changed = false;
            for CapyAction(msg) in actions {
                if let OwnerMsg::DispatchAsync { action, .. } = msg
                    && matches!(action, layer_ui::UiAction::MeasureCanvasBar { .. } | layer_ui::UiAction::MeasureHeader { .. })
                    && let Ok(c) = session.dispatch(action)
                {
                    snap_seq += 1;
                    snap = snap.clone().publish_session(&mut session, c, snap_seq);
                    changed = true;
                }
            }
            if changed {
                app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns });
            }
            now_ns += frame_ns;
        }
        now_ns += 500_000_000;
        for _ in 0..3 {
            let _ = step(&mut app, &mut glass, &mut scene_seq, now_ns);
            now_ns += frame_ns;
        }

        let tap = |app: &mut CapyCtkApp, pos: [f32; 2], t: u64| {
            let source = if platform == layer_ui::Platform::Android {
                PointerSource::Touch { id: 1 }
            } else {
                PointerSource::Mouse { button: ctk::MouseButton::Primary }
            };
            for (phase, at) in [(PointerPhase::Down, t), (PointerPhase::Up, t + 1_000_000)] {
                app.handle_input(AppInput::Pointer {
                    phase, source, pos, viewport: vp, modifiers: Default::default(),
                    press_grant: None, presentation: None, input_ns: at, now_ns: at, window_leave: false, palm: ctk::PalmTouch::NONE, popup_state: ctk_scene::PopupPressState::NONE,
                });
            }
        };

        let full_area = PixelRect::full(extent).area();
        let check_motion = |motion_name: &str,
                            expect_open: bool,
                            app: &mut CapyCtkApp,
                            glass: &mut GlassClassification,
                            scene_seq: &mut u64,
                            now_ns: &mut u64| {
            let mut saw_elevated = false;
            let mut saw_disappear = false;
            for f in 0..30 {
                let (scene, _, animating) = step(app, glass, scene_seq, *now_ns);
                *now_ns += frame_ns;
                assert!(!scene.full_redraw, "{host_label}:{motion_name} f={f} set scene.full_redraw");
                let dirty_union = scene.dirty_rects.iter().fold(PixelRect::EMPTY, |acc, r| {
                    acc.union(r.to_pixel_rect(scale, extent).align_16(extent))
                });
                assert!(dirty_union.area() < full_area, "{host_label}:{motion_name} f={f} dirty_rects covered full viewport: {dirty_union:?}");
                if let Some(elev) = glass.elevated.first() {
                    saw_elevated = true;
                    let total = scene.display_list.commands.len();
                    let cov = ctk_render::chrome_coverage_range(&scene, elev.split_idx..total, extent);
                    let cov_area: u64 = cov.iter().map(|r| r.area()).sum();
                    assert!(cov_area > 0 && cov_area * 2 < full_area, "{host_label}:{motion_name} f={f} elevated coverage too large: {cov_area}/{full_area}");
                } else if !expect_open {
                    saw_disappear = true;
                }
                if !animating && f >= 2 {
                    break;
                }
            }
            if expect_open {
                assert!(saw_elevated, "{host_label}:{motion_name} must classify menu into an elevated layer");
            } else {
                assert!(saw_disappear, "{host_label}:{motion_name} must release elevated layer on close");
            }
        };

        let main_btn = app.host.target_rect(TargetQuery::MainMenu).expect("Main Menu button");
        let main_pos = [main_btn.x + main_btn.width * 0.5, main_btn.y + main_btn.height * 0.5];
        tap(&mut app, main_pos, now_ns);
        now_ns += 2_000_000;
        check_motion("main.open", true, &mut app, &mut glass, &mut scene_seq, &mut now_ns);

        let open_menu = app.build_scene(vp, scale, now_ns).scene.hit_regions.menu().expect("open Main Menu").clone();
        app.handle_input(AppInput::SurfacesDismissed { ids: Arc::from([ctk_scene::SurfaceId::menu(open_menu.generation)]), now_ns });
        now_ns += frame_ns;
        check_motion("main.close", false, &mut app, &mut glass, &mut scene_seq, &mut now_ns);

        let tree = app.host.build_accessibility_tree();
        let more_bounds = tree.nodes.iter()
            .find(|(_, n)| n.author_id() == Some("settings-bar-more"))
            .and_then(|(_, n)| n.bounds())
            .expect("settings-bar-more button");
        let more_rect = Rect::from_min_max(more_bounds.x0 as f32, more_bounds.y0 as f32, more_bounds.x1 as f32, more_bounds.y1 as f32);
        let more_pos = [more_rect.x + more_rect.width * 0.5, more_rect.y + more_rect.height * 0.5];
        tap(&mut app, more_pos, now_ns);
        now_ns += 2_000_000;
        check_motion("more.open", true, &mut app, &mut glass, &mut scene_seq, &mut now_ns);

        let more_id = app.build_scene(vp, scale, now_ns).scene.hit_regions.popover().expect("open more popover").id;
        app.handle_input(AppInput::SurfacesDismissed { ids: Arc::from([more_id]), now_ns });
        now_ns += frame_ns;
        check_motion("more.close", false, &mut app, &mut glass, &mut scene_seq, &mut now_ns);
    }
}

#[test]
fn pen_stream_through_router_and_owner_scrolls_taps_holds_and_recovers_in_menus() {
    use content_input::{Axes, BatchMeta, ContactNormalizer, DeviceClass, DeviceFeatures, InputDevice, PenPhase, PressButton, Sample, SampleFlags, ToolKind};
    use ctk_runtime::lifecycle::Lifecycle;
    use ctk_runtime::router::{ContactInput, InputRouter, InputTimestamp, RouterInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};

    let vp = [1440., 900.];
    let (_session, snap) = make_test_session_and_snap();

    let open_blend = |now_ns: u64| {
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.set_accessibility_active(true);
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 0 });
        let _ = app.build_scene(vp, 1., 1);
        let r = app.host.target_rect(TargetQuery::LayerBlend).expect("LayerBlend");
        let trigger = [r.x + r.width * 0.5, r.y + r.height * 0.5];
        for (phase, at) in [(ctk::PointerPhase::Down, 10), (ctk::PointerPhase::Up, 11)] {
            app.handle_input(AppInput::Pointer {
                phase,
                source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
                pos: trigger, viewport: vp, modifiers: Default::default(), press_grant: None,
                presentation: None, input_ns: at, now_ns: at, window_leave: false, palm: ctk::PalmTouch::NONE, popup_state: ctk_scene::PopupPressState::NONE,
            });
        }
        let settled = app.build_scene(vp, 1., now_ns);
        let shared = Arc::new(RuntimeCore::default());
        shared.ui.set_hit_regions(settled.scene.hit_regions.clone());
        let (ui_tx, ui_rx) = mpsc::channel();
        let router = InputRouter::new(
            Arc::clone(&shared),
            CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
            ShellUiSender::from_channel(ui_tx),
        );
        (app, shared, router, ui_rx, settled.scene.hit_regions.menu().expect("open blend menu").clone())
    };

    let pump = |ui_rx: &mpsc::Receiver<ShellUiMsg>, app: &mut CapyCtkApp, ui_now: u64| -> Vec<layer_ui::UiAction> {
        let mut actions = Vec::new();
        for msg in ui_rx.try_iter() {
            let out = match msg {
                ShellUiMsg::MenuGesture { generation, rows_id, gesture, input_ns } => {
                    app.handle_input(AppInput::MenuGesture { generation, rows_id, gesture, input_ns, now_ns: ui_now })
                }
                ShellUiMsg::MenuPointerClick { generation, rows_id, row, source, position_logical, input_ns } => {
                    app.handle_input(AppInput::MenuClick { generation, rows_id, row, source, pos: position_logical, now_ns: input_ns })
                }
                ShellUiMsg::MenuPointerMotion { generation, position_logical } => {
                    app.handle_input(AppInput::MenuMotion { generation, pos: position_logical, now_ns: ui_now })
                }
                _ => continue,
            };
            for op in out.ops {
                if let ctk_runtime::ui::OutcomeOp::Action(CapyAction(OwnerMsg::DispatchAsync { action, .. })) = op {
                    actions.push(action);
                }
            }
        }
        actions
    };

    let send_pen = |router: &mut InputRouter, norm: &mut ContactNormalizer, samples: &[(PenPhase, [f32; 2], u64)]| {
        let device = Arc::new(InputDevice {
            id: 7,
            class: DeviceClass::Pen,
            identity: Default::default(),
            axes: Axes::PRESSURE,
            features: DeviceFeatures::default(),
            buttons: 1,
            tilt_frame: InputDevice::UPRIGHT_TILT,
        });
        let raw: Vec<Sample> = samples.iter().map(|&(phase, position, time_ns)| Sample {
            position,
            pressure: if matches!(phase, PenPhase::Down | PenPhase::Move) { 0.5 } else { 0.0 },
            tilt: [0.; 2],
            twist: 0.,
            distance: 0.,
            time_ns,
            phase,
            estimate: None,
        }).collect();
        let meta = BatchMeta::new(device, 7, ToolKind::Pen, SampleFlags::NONE, raw[0].time_ns)
            .with_button(PressButton::Primary);
        for batch in norm.normalize_real(meta, &raw) {
            router.handle(RouterInput::Contact(ContactInput {
                batch,
                scale: 1.0,
                modifiers: Default::default(),
                press_grant: None,
            }), |_| {});
        }
    };

    let row_center = |menu: &ctk_scene::PresentedMenu, idx: usize| -> [f32; 2] {
        let (_, r) = menu.panes[0].rows[idx];
        [r.x + r.width * 0.5, r.y + r.height * 0.5]
    };

    let assert_next_tap_works = |label: &str, app: &mut CapyCtkApp, shared: &Arc<RuntimeCore>, router: &mut InputRouter, ui_rx: &mpsc::Receiver<ShellUiMsg>, t: u64| {
        let built = app.build_scene(vp, 1., t);
        let menu = built.scene.hit_regions.menu().expect("open menu for next tap").clone();
        shared.ui.set_hit_regions(built.scene.hit_regions);
        let pt = row_center(&menu, 2.min(menu.panes[0].rows.len() - 1));
        let mut norm = ContactNormalizer::new();
        send_pen(router, &mut norm, &[(PenPhase::Down, pt, t + 1_000_000)]);
        assert!(pump(ui_rx, app, t + 1_000_000).is_empty(), "{label}: next pen Down must not click");
        assert!(app.menu_live(), "{label}: menu must stay open on next pen Down");
        send_pen(router, &mut norm, &[(PenPhase::Up, pt, t + 20_000_000)]);
        let actions = pump(ui_rx, app, t + 20_000_000);
        assert_eq!(actions.len(), 1, "{label}: next stationary pen tap must activate once: {actions:?}");
        assert!(!app.menu_live(), "{label}: next tap closes menu");
    };

    {
        let (mut app, _shared, mut router, ui_rx, menu) = open_blend(500_000_000);
        let pt = row_center(&menu, 1);
        let mut norm = ContactNormalizer::new();
        send_pen(&mut router, &mut norm, &[(PenPhase::Down, pt, 600_000_000)]);
        assert!(pump(&ui_rx, &mut app, 600_000_000).is_empty(), "pen Down on menu must not activate");
        assert!(app.menu_live());
        send_pen(&mut router, &mut norm, &[(PenPhase::Up, pt, 620_000_000)]);
        assert_eq!(pump(&ui_rx, &mut app, 620_000_000).len(), 1, "stationary pen Up activates once");
        assert!(!app.menu_live());
    }

    {
        let (mut app, shared, mut router, ui_rx, menu) = open_blend(500_000_000);
        let first_before = menu.panes[0].rows[0];
        let pt = row_center(&menu, 1);
        let mut norm = ContactNormalizer::new();
        send_pen(&mut router, &mut norm, &[(PenPhase::Down, pt, 600_000_000)]);
        assert!(pump(&ui_rx, &mut app, 600_000_000).is_empty());
        send_pen(&mut router, &mut norm, &[(PenPhase::Move, [pt[0], pt[1] - 48.0], 620_000_000)]);
        assert!(pump(&ui_rx, &mut app, 620_000_000).is_empty());
        send_pen(&mut router, &mut norm, &[(PenPhase::Up, [pt[0], pt[1] - 48.0], 640_000_000)]);
        assert!(pump(&ui_rx, &mut app, 640_000_000).is_empty());
        assert!(app.menu_live(), "vertical pen scroll must keep menu open");
        let after = app.build_scene(vp, 1., 650_000_000).scene.hit_regions.menu().expect("scrolled menu").clone();
        assert_ne!(after.panes[0].rows[0], first_before, "tall menu must scroll under pen drag");
        assert_next_tap_works("vertical scroll", &mut app, &shared, &mut router, &ui_rx, 700_000_000);
    }

    {
        let (mut app, shared, mut router, ui_rx, menu) = open_blend(500_000_000);
        let first_before = menu.panes[0].rows[0];
        let pt = row_center(&menu, 1);
        let mut norm = ContactNormalizer::new();
        send_pen(&mut router, &mut norm, &[(PenPhase::Down, pt, 600_000_000)]);
        let _ = pump(&ui_rx, &mut app, 600_000_000);
        send_pen(&mut router, &mut norm, &[(PenPhase::Move, [pt[0] + 32.0, pt[1] - 4.0], 615_000_000)]);
        let _ = pump(&ui_rx, &mut app, 615_000_000);
        send_pen(&mut router, &mut norm, &[(PenPhase::Move, [pt[0], pt[1] - 48.0], 630_000_000)]);
        let _ = pump(&ui_rx, &mut app, 630_000_000);
        send_pen(&mut router, &mut norm, &[(PenPhase::Up, pt, 645_000_000)]);
        assert!(pump(&ui_rx, &mut app, 645_000_000).is_empty());
        let after = app.build_scene(vp, 1., 650_000_000).scene.hit_regions.menu().expect("unscrolled menu").clone();
        assert_eq!(after.panes[0].rows[0], first_before, "horizontal lock must block vertical scroll");
        assert_next_tap_works("horizontal turn", &mut app, &shared, &mut router, &ui_rx, 700_000_000);
    }

    for mode in ["cancel", "lost-focus"] {
        let (mut app, shared, mut router, ui_rx, menu) = open_blend(500_000_000);
        let pt = row_center(&menu, 1);
        let mut norm = ContactNormalizer::new();
        send_pen(&mut router, &mut norm, &[(PenPhase::Down, pt, 600_000_000)]);
        let _ = pump(&ui_rx, &mut app, 600_000_000);
        if mode == "cancel" {
            send_pen(&mut router, &mut norm, &[(PenPhase::Cancel, pt, 620_000_000)]);
        } else {
            router.handle(RouterInput::Lifecycle {
                state: Lifecycle::Inactive,
                scale: 1.0,
                time: InputTimestamp::same(620_000_000),
            }, |_| {});
            router.handle(RouterInput::Lifecycle {
                state: Lifecycle::Active,
                scale: 1.0,
                time: InputTimestamp::same(625_000_000),
            }, |_| {});
        }
        assert!(pump(&ui_rx, &mut app, 630_000_000).is_empty(), "{mode}: must emit no click");
        assert!(app.menu_live(), "{mode}: menu stays open");
        assert_next_tap_works(mode, &mut app, &shared, &mut router, &ui_rx, 700_000_000);
    }

    {
        let (mut app, shared, mut router, ui_rx, menu) = open_blend(500_000_000);
        let first_before = menu.panes[0].rows[0];
        let pt = row_center(&menu, 1);
        let mut norm = ContactNormalizer::new();
        send_pen(&mut router, &mut norm, &[
            (PenPhase::Down, pt, 600_000_000),
            (PenPhase::Move, [pt[0], pt[1] - 40.0], 610_000_000),
        ]);
        assert!(pump(&ui_rx, &mut app, 610_000_000).is_empty());
        send_pen(&mut router, &mut norm, &[(PenPhase::Up, [pt[0], pt[1] - 40.0], 620_000_000)]);
        assert!(pump(&ui_rx, &mut app, 620_000_000).is_empty());
        let after = app.build_scene(vp, 1., 650_000_000).scene.hit_regions.menu().expect("batched scrolled menu").clone();
        assert_ne!(after.panes[0].rows[0], first_before, "batched Down+Move scrolls menu");
        assert_next_tap_works("batched down+move", &mut app, &shared, &mut router, &ui_rx, 700_000_000);

        let (mut app, shared, mut router, ui_rx, menu) = open_blend(500_000_000);
        let first_before = menu.panes[0].rows[0];
        let pt = row_center(&menu, 1);
        let mut norm = ContactNormalizer::new();
        send_pen(&mut router, &mut norm, &[(PenPhase::Down, pt, 600_000_000)]);
        let _ = pump(&ui_rx, &mut app, 600_000_000);
        send_pen(&mut router, &mut norm, &[(PenPhase::Up, [pt[0], pt[1] - 40.0], 620_000_000)]);
        assert!(pump(&ui_rx, &mut app, 620_000_000).is_empty(), "travel past slop on Up suppresses tap");
        let after = app.build_scene(vp, 1., 650_000_000).scene.hit_regions.menu().expect("unscrolled after travel-on-up").clone();
        assert_eq!(after.panes[0].rows[0], first_before, "travel past slop on Up must not fabricate drag scroll");
        assert_next_tap_works("travel-on-up", &mut app, &shared, &mut router, &ui_rx, 700_000_000);
    }

    {
        let (mut app, shared, mut router, ui_rx, menu) = open_blend(500_000_000);
        let pt = row_center(&menu, 1);
        let mut norm = ContactNormalizer::new();
        send_pen(&mut router, &mut norm, &[(PenPhase::Down, pt, 600_000_000)]);
        assert!(pump(&ui_rx, &mut app, 600_000_000).is_empty());
        let file_r = app.host.target_rect(TargetQuery::Menu(layer_ui::ApplicationMenu::File)).expect("File menu");
        let file_pt = [file_r.x + file_r.width * 0.5, file_r.y + file_r.height * 0.5];
        app.handle_input(AppInput::SurfacesDismissed { ids: Arc::from([ctk_scene::SurfaceId::menu(menu.generation)]), now_ns: 609_000_000 });
        for (phase, at) in [(ctk::PointerPhase::Down, 610_000_000), (ctk::PointerPhase::Up, 611_000_000)] {
            app.handle_input(AppInput::Pointer {
                phase, source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
                pos: file_pt, viewport: vp, modifiers: Default::default(), press_grant: None,
                presentation: None, input_ns: at, now_ns: at, window_leave: false, palm: ctk::PalmTouch::NONE, popup_state: ctk_scene::PopupPressState::NONE,
            });
        }
        send_pen(&mut router, &mut norm, &[(PenPhase::Up, pt, 620_000_000)]);
        assert!(pump(&ui_rx, &mut app, 620_000_000).is_empty(), "stale pen Up after menu switch must not click");
        assert_next_tap_works("replaced menu", &mut app, &shared, &mut router, &ui_rx, 700_000_000);
    }

    {
        let (mut session, base_snap) = make_test_session_and_snap();
        let c1 = session.dispatch(layer_ui::UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        let snap1 = base_snap.publish_session(&mut session, c1, 2);
        let c2 = session.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::EditBrush }).unwrap();
        let snap2 = snap1.publish_session(&mut session, c2, 3);
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.set_accessibility_active(true);
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap2), now_ns: 0 });
        let _ = app.build_scene(vp, 1., 1);
        let tree = app.host.build_accessibility_tree();
        let bounds = tree.nodes.iter()
            .find(|(_, n)| n.has_popup() == Some(accesskit::HasPopup::Menu) && n.bounds().is_some()
                && n.value().is_some_and(|v| v.contains("Stamp") || v.contains("Dry") || v.contains("Paint")))
            .and_then(|(_, n)| n.bounds())
            .expect("brush type menu button");
        let trigger = [((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32];
        for (phase, at) in [(ctk::PointerPhase::Down, 10), (ctk::PointerPhase::Up, 11)] {
            app.handle_input(AppInput::Pointer {
                phase, source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
                pos: trigger, viewport: vp, modifiers: Default::default(), press_grant: None,
                presentation: None, input_ns: at, now_ns: at, window_leave: false, palm: ctk::PalmTouch::NONE, popup_state: ctk_scene::PopupPressState::NONE,
            });
        }
        let settled = app.build_scene(vp, 1., 50_000_000_000);
        let menu = settled.scene.hit_regions.menu().expect("brush type menu").clone();
        let shared = Arc::new(RuntimeCore::default());
        shared.ui.set_hit_regions(settled.scene.hit_regions);
        let (ui_tx, ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(
            Arc::clone(&shared),
            CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
            ShellUiSender::from_channel(ui_tx),
        );
        let pt = row_center(&menu, 0);
        let mut norm = ContactNormalizer::new();
        let ui_t = 50_000_000_000u64;
        send_pen(&mut router, &mut norm, &[(PenPhase::Down, pt, 1_000_000)]);
        assert!(pump(&ui_rx, &mut app, ui_t).is_empty());
        let due = app.host.next_timer_ns().expect("hold timer scheduled in UI clock domain");
        assert!(due >= ui_t && due <= ui_t + 2 * ctk::LONG_PRESS_NS, "deadline {due} must be in UI clock near {ui_t}");
        let _ = app.host.tick_timers(due);
        assert!(app.host.close_tooltip_popup(), "pen hold must open menu item tooltip");
        send_pen(&mut router, &mut norm, &[(PenPhase::Up, pt, 1_000_000 + ctk::LONG_PRESS_NS + 20_000_000)]);
        assert!(pump(&ui_rx, &mut app, due + 20_000_000).is_empty(), "releasing pen hold must not click");
        assert!(app.menu_live(), "menu stays open after pen hold tooltip");
    }
}

#[test]
fn menu_inside_editor_pen_side_click_outside_and_inside() {
    use ctk_runtime::router::InputRouter;
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};

    let vp = [1440., 900.];
    let extent = [1440, 900];
    let open_nested = || {
        let mut session = crate::blank_test_session(
            TestDummyRenderer, extent, layer_ui::Platform::Gtk, layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
        ).unwrap();
        session.set_host_attention(true);
        let layout = layer_ui::WorkspacePreset::Painter.layout(layer_ui::Platform::Gtk);
        let prepared = layer_ui::PreparedWorkspace::new(layer_ui::WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        let _ = session.set_viewport(vp, extent);
        let mut change = session.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::Fill }).unwrap();
        for tick in 1..=3 { change.regions |= session.frame(tick, tick).unwrap().regions; }
        change.regions |= layer_ui::regions::ALL;
        let mut snap = UiSnapshot::from_state(session.state(), change, 0).publish_session(&mut session, change, 1);
        let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.set_accessibility_active(true);
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1 });
        for step in 1..=3u64 {
            let built = app.build_scene(vp, 1., step * 10_000_000);
            let mut follow: Vec<layer_ui::UiAction> = built.actions.into_iter().filter_map(|CapyAction(msg)| match msg {
                OwnerMsg::DispatchAsync { action, .. } => Some(action),
                _ => None,
            }).collect();
            if let Some(p) = session.canvas_bar_presentation().copied().filter(|p| p.layout.is_none() && p.suppressed) {
                follow.push(layer_ui::UiAction::RevealCanvasBar { context: p.context, hold: p.hold });
            }
            if follow.is_empty() { break; }
            for action in follow {
                let c = session.dispatch(action).unwrap();
                snap = snap.publish_session(&mut session, c, step + 1);
            }
            app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: step * 10_000_000 + 1 });
        }
        let _ = app.build_scene(vp, 1., 40_000_000);
        let click_node = |app: &mut CapyCtkApp, pred: &dyn Fn(&accesskit::Node) -> bool, at: u64| {
            let tree = app.build_frame_a11y(app.native_popup_a11y().as_ref());
            let node = tree.nodes.iter().find(|(_, n)| pred(n)).expect("expected node").0;
            app.handle_input(AppInput::AccessibilityAction {
                request: accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None },
                now_ns: at,
            });
        };
        click_node(&mut app, &|n| n.author_id() == Some("settings-bar-more"), 100_000_000);
        let _ = app.build_scene(vp, 1., 400_000_000);
        click_node(&mut app, &|n| n.author_id().is_some_and(|id| id.starts_with("settings-bar-popover-")) && n.has_popup().is_some(), 450_000_000);
        let built = app.build_scene(vp, 1., 500_000_000);
        let editor_id = built.scene.hit_regions.popover().expect("editor popover").id;
        let menu_id = ctk_scene::SurfaceId::menu(built.scene.hit_regions.menu().expect("nested menu").generation);
        (app, built.scene.hit_regions, editor_id, menu_id)
    };

    let mods = ctk::KeyModifiers::default();
    let (mut app_out, regions_out, editor_id, menu_id) = open_nested();
    let shared_out = Arc::new(RuntimeCore::default());
    shared_out.ui.set_hit_regions(regions_out);
    let (ui_tx, ui_rx) = mpsc::channel();
    let mut router_out = InputRouter::new(Arc::clone(&shared_out), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)), ShellUiSender::from_channel(ui_tx));
    assert!(router_out.try_secondary_click(ctk::PointerSource::Pen { tool_id: 9 }, Some([200.0, 200.0]), mods, 510_000_000, |_| {}));
    let mut dismissed_out = Vec::new();
    for msg in ui_rx.try_iter() {
        if let ShellUiMsg::SurfacesDismissed { ids, input_ns, .. } = msg {
            dismissed_out.extend_from_slice(&ids);
            app_out.handle_input(AppInput::SurfacesDismissed { ids, now_ns: input_ns });
        }
    }
    assert_eq!(dismissed_out, vec![menu_id, editor_id], "pen side click outside both closes menu then editor at once");
    let after_out = app_out.build_scene(vp, 1., 520_000_000);
    assert!(after_out.scene.hit_regions.menu().is_none() && after_out.scene.hit_regions.popover().is_none() && !app_out.menu_live());

    let (mut app_in, regions_in, editor_id, menu_id) = open_nested();
    let editor_rect = regions_in.surface_bounds(editor_id).expect("editor bounds");
    let menu = regions_in.menu().expect("nested menu").clone();
    let curve = regions_in.corner_curve();
    let mut inside_editor = None;
    let mut y = editor_rect.y + 8.0;
    while y < editor_rect.max_y() - 8.0 && inside_editor.is_none() {
        let mut x = editor_rect.x + 8.0;
        while x < editor_rect.max_x() - 8.0 {
            let p = [x, y];
            if !menu.contains(p, curve) && regions_in.opaque_hit_for(p, ctk_scene::HitPointerKind::Pen).is_some_and(|r| r.surface == Some(editor_id)) {
                inside_editor = Some(p);
                break;
            }
            x += 8.0;
        }
        y += 8.0;
    }
    let inside_pt = inside_editor.expect("point inside editor outside nested menu");
    let shared_in = Arc::new(RuntimeCore::default());
    shared_in.ui.set_hit_regions(regions_in);
    let (ui_tx_in, ui_rx_in) = mpsc::channel();
    let mut router_in = InputRouter::new(Arc::clone(&shared_in), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)), ShellUiSender::from_channel(ui_tx_in));
    assert!(router_in.try_secondary_click(ctk::PointerSource::Pen { tool_id: 9 }, Some(inside_pt), mods, 510_000_000, |_| {}));
    let mut dismissed_in = Vec::new();
    for msg in ui_rx_in.try_iter() {
        if let ShellUiMsg::SurfacesDismissed { ids, input_ns, .. } = msg {
            dismissed_in.extend_from_slice(&ids);
            app_in.handle_input(AppInput::SurfacesDismissed { ids, now_ns: input_ns });
        }
    }
    assert_eq!(dismissed_in, vec![menu_id], "pen side click inside editor closes only nested menu");
    let after_in = app_in.build_scene(vp, 1., 520_000_000);
    assert!(after_in.scene.hit_regions.menu().is_none() && !app_in.menu_live(), "nested menu closed");
    assert_eq!(after_in.scene.hit_regions.popover().map(|p| p.id), Some(editor_id), "editor stays open");
}

fn make_fill_more_app(vp: [f32; 2], extent: [u32; 2]) -> CapyCtkApp {
    let mut session = crate::blank_test_session(
        TestDummyRenderer, extent, layer_ui::Platform::Gtk, layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
    ).unwrap();
    session.set_host_attention(true);
    let layout = layer_ui::WorkspacePreset::Painter.layout(layer_ui::Platform::Gtk);
    let prepared = layer_ui::PreparedWorkspace::new(layer_ui::WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
    let _ = session.adopt_workspace(prepared).unwrap();
    let _ = session.finish_workspace_startup();
    let _ = session.set_viewport(vp, extent);
    let mut change = session.dispatch(layer_ui::UiAction::Invoke { command: layer_ui::CommandId::Fill }).unwrap();
    for tick in 1..=3 { change.regions |= session.frame(tick, tick).unwrap().regions; }
    change.regions |= layer_ui::regions::ALL;
    let mut snap = UiSnapshot::from_state(session.state(), change, 0).publish_session(&mut session, change, 1);
    let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
    let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
    app.set_accessibility_active(true);
    app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: 1 });
    for step in 1..=3u64 {
        let built = app.build_scene(vp, 1., step * 10_000_000);
        let mut follow: Vec<layer_ui::UiAction> = built.actions.into_iter().filter_map(|CapyAction(msg)| match msg {
            OwnerMsg::DispatchAsync { action, .. } => Some(action),
            _ => None,
        }).collect();
        if let Some(p) = session.canvas_bar_presentation().copied().filter(|p| p.layout.is_none() && p.suppressed) {
            follow.push(layer_ui::UiAction::RevealCanvasBar { context: p.context, hold: p.hold });
        }
        if follow.is_empty() { break; }
        for action in follow {
            let c = session.dispatch(action).unwrap();
            snap = snap.publish_session(&mut session, c, step + 1);
        }
        app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap.clone()), now_ns: step * 10_000_000 + 1 });
    }
    let _ = app.build_scene(vp, 1., 40_000_000);
    app
}

#[test]
fn fill_more_with_visible_close_gaps_keeps_more_and_blocks_canvas_on_double_click() {
    use ctk_runtime::router::{InputRouter, InputTimestamp, RouterAction, RouterInput, TouchInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};

    let vp = [1440., 900.];
    let mut app = make_fill_more_app(vp, [1440, 900]);
    let click_node = |app: &mut CapyCtkApp, pred: &dyn Fn(&accesskit::Node) -> bool, at: u64| {
        let tree = app.build_frame_a11y(app.native_popup_a11y().as_ref());
        let node = tree.nodes.iter().find(|(_, n)| pred(n)).expect("expected node").0;
        app.handle_input(AppInput::AccessibilityAction {
            request: accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None },
            now_ns: at,
        });
    };
    click_node(&mut app, &|n| n.author_id() == Some("settings-bar-more"), 100_000_000);
    let built_more = app.build_scene(vp, 1., 400_000_000);
    let editor_id = built_more.scene.hit_regions.popover().expect("Fill More popover").id;

    let shared = Arc::new(RuntimeCore::default());
    shared.ui.publish_presented_hits(1, built_more.scene.hit_regions);
    let (ui_tx, ui_rx) = mpsc::channel();
    let mut router = InputRouter::new(Arc::clone(&shared), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)), ShellUiSender::from_channel(ui_tx));
    let mods = ctk::KeyModifiers::default();

    router.handle(RouterInput::Touch {
        scale: 1.0,
        contacts: vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Down, position_logical: Some([200.0, 200.0]), press_grant: None, time: InputTimestamp::same(420_000_000) }],
    }, |_| {});
    let _ = ui_rx.try_iter().count();

    click_node(&mut app, &|n| n.author_id().is_some_and(|id| id.starts_with("settings-bar-popover-")) && n.has_popup().is_some(), 450_000_000);
    let built_nested = app.build_scene(vp, 1., 500_000_000);
    let editor_rect = built_nested.scene.hit_regions.surface_bounds(editor_id).expect("Fill More bounds");
    let menu = built_nested.scene.hit_regions.menu().expect("Close Gaps menu").clone();
    let menu_id = ctk_scene::SurfaceId::menu(menu.generation);
    let curve = built_nested.scene.hit_regions.corner_curve();
    let mut inside_more = None;
    let mut y = editor_rect.y + 8.0;
    while y < editor_rect.max_y() - 8.0 && inside_more.is_none() {
        let mut x = editor_rect.x + 8.0;
        while x < editor_rect.max_x() - 8.0 {
            let p = [x, y];
            if !menu.contains(p, curve) && built_nested.scene.hit_regions.opaque_hit_for(p, ctk_scene::HitPointerKind::Mouse).is_some_and(|r| r.surface == Some(editor_id)) {
                inside_more = Some(p);
                break;
            }
            x += 8.0;
        }
        y += 8.0;
    }
    let inside_pt = inside_more.expect("blank space inside More outside Close Gaps");
    shared.ui.publish_presented_hits(2, built_nested.scene.hit_regions);

    router.handle(RouterInput::Touch {
        scale: 1.0,
        contacts: vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Up, position_logical: Some([200.0, 200.0]), press_grant: None, time: InputTimestamp::same(520_000_000) }],
    }, |_| {});
    let lift_msgs: Vec<_> = ui_rx.try_iter().collect();
    assert!(
        !lift_msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.contains(&editor_id))),
        "older finger lift must not retire Fill More while visible Close Gaps child is open",
    );

    let mut content_clicks = 0usize;
    let mut click_at = |t: u64| {
        router.handle(RouterInput::PointerMove { buttons: None, position_logical: inside_pt, scale: 1.0, modifiers: mods, time: InputTimestamp::same(t) }, |_| {});
        router.handle(RouterInput::PointerButton { button: ctk::MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(t + 1) }, |a| {
            if matches!(a, RouterAction::ContentPointer { phase: ctk::PointerPhase::Down, .. }) { content_clicks += 1; }
        });
        router.handle(RouterInput::PointerButton { button: ctk::MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(t + 2) }, |_| {});
    };
    click_at(530_000_000);
    click_at(540_000_000);
    assert_eq!(content_clicks, 0, "double-clicking inside More must never reach the document");
    let click_msgs: Vec<_> = ui_rx.try_iter().collect();
    assert!(click_msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.as_ref() == [menu_id])), "first click closes Close Gaps");
    assert!(!click_msgs.iter().any(|m| matches!(m, ShellUiMsg::SurfacesDismissed { ids, .. } if ids.contains(&editor_id))), "More stays open");
}

#[test]
fn fill_more_close_gaps_opened_before_and_after_first_picture_keeps_both() {
    use ctk_runtime::router::{InputRouter, InputTimestamp, RouterInput, TouchInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};

    let vp = [1440., 900.];
    let click_node = |app: &mut CapyCtkApp, pred: &dyn Fn(&accesskit::Node) -> bool, at: u64| {
        let tree = app.build_frame_a11y(app.native_popup_a11y().as_ref());
        let node = tree.nodes.iter().find(|(_, n)| pred(n)).expect("expected node").0;
        app.handle_input(AppInput::AccessibilityAction {
            request: accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None },
            now_ns: at,
        });
    };

    for present_before_lift in [false, true] {
        let mut app = make_fill_more_app(vp, [1440, 900]);
        click_node(&mut app, &|n| n.author_id() == Some("settings-bar-more"), 100_000_000);
        let built_more = app.build_scene(vp, 1., 400_000_000);
        let editor_id = built_more.scene.hit_regions.popover().expect("Fill More popover").id;
        let shared = Arc::new(RuntimeCore::default());
        shared.ui.publish_presented_hits(1, built_more.scene.hit_regions);
        let (ui_tx, ui_rx) = mpsc::channel();
        let mut router = InputRouter::new(Arc::clone(&shared), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)), ShellUiSender::from_channel(ui_tx));

        router.handle(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Down, position_logical: Some([200.0, 200.0]), press_grant: None, time: InputTimestamp::same(420_000_000) }],
        }, |_| {});
        let _ = ui_rx.try_iter().count();

        click_node(&mut app, &|n| n.author_id().is_some_and(|id| id.starts_with("settings-bar-popover-")) && n.has_popup().is_some(), 450_000_000);
        let built_nested = app.build_scene(vp, 1., 500_000_000);
        assert!(built_nested.scene.hit_regions.menu().is_some());
        if present_before_lift {
            shared.ui.publish_presented_hits(2, built_nested.scene.hit_regions);
        }

        router.handle(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput { slot: 1, phase: ctk::PointerPhase::Up, position_logical: Some([200.0, 200.0]), press_grant: None, time: InputTimestamp::same(520_000_000) }],
        }, |_| {});
        for msg in ui_rx.try_iter() {
            if let ShellUiMsg::SurfacesDismissed { ids, input_ns, .. } = msg {
                let _ = app.handle_input(AppInput::SurfacesDismissed { ids: Arc::clone(&ids), now_ns: input_ns });
                shared.ui.set_live_surfaces(app.live_surface_ids().unwrap_or_default());
            }
        }
        let after = app.build_scene(vp, 1., 540_000_000);
        assert_eq!(after.scene.hit_regions.popover().map(|p| p.id), Some(editor_id), "present_before_lift={present_before_lift}: More stays open");
        assert!(after.scene.hit_regions.menu().is_some() && app.menu_live(), "present_before_lift={present_before_lift}: Close Gaps stays open");
    }
}
