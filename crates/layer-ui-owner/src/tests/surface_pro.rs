use super::*;
use ctk_runtime::router::{InputRouter, InputTimestamp, RouterAction, RouterInput, TouchInput};
use ctk_runtime::state::{CompMsg, CompSender, Delivery, ShellLayout, ShellUiSender};
use ctk_runtime::ui::start_ui_loop;
use layer_ui::{CustomizationAction, Panel, WorkspacePreset};
use std::time::Duration;

mod receipt { include!("../../../ctk-win32/tests/fixtures/surface_pro_taps.rs"); }

#[test]
fn recorded_surface_pro_contacts_activate_select_and_reveal_the_stored_rail_mode() {
    let viewport = [1440., 912.];
    let scale = 2.;
    for (index, contact) in receipt::CONTACTS.iter().enumerate() {
        let rail = index >= 2;
        let individual = index == 3;
        let preset = if rail { WorkspacePreset::Photographer } else { WorkspacePreset::initial(Platform::Windows, false) };
        let (mut session, mut snap, mut seq) = measured_preset(viewport, Platform::Windows, preset, scale);
        let panel = Panel::Stats;
        let mut dispatch = |session: &mut layer_ui::UiSession<TestDummyRenderer>, a: UiAction| {
            let change = session.dispatch(a).unwrap();
            seq += 1;
            snap = snap.publish_session(session, change, seq);
        };
        dispatch(&mut session, UiAction::SystemMotionChanged { reduced: true });
        if rail {
            let layout = &session.state().workspace.layout;
            let group = layout.panel_group(panel).unwrap();
            let column = layout.collapsed_column_for_group(group).or_else(|| layout.column_for_group(group)).unwrap();
            for action in [CustomizationAction::SetColumnDrawers { column, drawers: individual },
                CustomizationAction::SetColumnCollapsed { group: column, collapsed: true }] {
                dispatch(&mut session, UiAction::Customize { action });
            }
            assert_eq!(session.state().workspace.layout.column_stack(column).drawers, individual);
        }

        let shared = Arc::new(SharedState::<UiSnapshot>::default());
        shared.shell.layout.store(Arc::new(ShellLayout { geometry_epoch: 1, size: SurfaceSize::Logical([1440, 912]),
            scale: f64::from(scale), configured: true, maximized: true, ..Default::default() }));
        let (ui_slot, ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
        let (comp_tx, comp_rx) = mpsc::channel();
        let (action_tx, action_rx) = mpsc::channel();
        let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.host = WorkspaceHost::with_platform(Platform::Windows);
        let handle = start_ui_loop(ui_slot, app, shared.clone(), ui_tx.clone(), ui_rx,
            CompSender::new(comp_tx, Arc::new(TestNoopWaker)), Box::new(|_, _, _| Box::new(TestNoopA11y)),
            Arc::new(TestActionSink(action_tx)), Arc::new(TestNoopShell),
            Arc::new(ctk_runtime::services::UnsupportedServices::default()),
        ).unwrap();
        let mut router = InputRouter::new(shared.runtime_core(), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
            ShellUiSender::from_ui_tx(ui_tx.clone()));
        let present = || loop {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            let latest = comp_rx.try_iter().filter_map(|m| match m { CompMsg::Scene { frame, .. } => Some(frame), _ => None }).last();
            let Some(frame) = latest else { break };
            shared.ui.present_frame(&frame);
            ui_tx.send(UiMsg::ScenePresented { scene_seq: frame.scene_seq }).unwrap();
        };
        let target = |q| {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::QueryTarget(q, tx), Delivery::Inline)).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap()
        };
        ui_tx.send(UiMsg::Viewport(ctk_runtime::state::SurfaceConfigure::from_layout(&shared.shell.layout.load(), 1, false, 0))).unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        present();
        let canvas_width = || {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::QueryInventory(tx), Delivery::Inline)).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap().work_area[2]
        };
        let width_before = canvas_width();
        let mounted = match index {
            1 => target(TargetQuery::Tab(Panel::Proof)).unwrap(),
            2 | 3 => target(TargetQuery::Collapsed(panel)).unwrap(),
            _ => { let [x,y,w,h] = contact.bounds_px.map(|p| p as f32 / scale); Rect::new(x,y,w,h) }
        };
        let [sx,sy,w,h] = contact.bounds_px.map(|v| v as f32 / scale);
        let origin = [mounted.x + mounted.width * 0.5 - (sx + w * 0.5), mounted.y + mounted.height * 0.5 - (sy + h * 0.5)];
        let mut activations = Vec::new();
        let mut checked_held = false;
        let mut checked_release = false;
        for &(_, wparam, _, pixel, ticks, received_ns, decoded) in contact.messages {
            let Some(phase) = decoded else { continue };
            let point = [pixel[0] as f32 / scale + origin[0], pixel[1] as f32 / scale + origin[1]];
            router.handle(RouterInput::Touch { scale, contacts: vec![TouchInput { slot: (wparam & 0xffff) as i32, phase, position_logical: Some(point), press_grant: None, time: InputTimestamp::new(ticks * 100, received_ns) }] },
                |a| assert!(!matches!(a, RouterAction::ContentTouch(_)), "mounted contact escaped to canvas: {a:?}"));
            present();
            let actions: Vec<_> = action_rx.try_iter().filter_map(|a| match a {
                CapyAction(OwnerMsg::DispatchAsync { action, .. }) => Some(action),
                _ => None,
            }).collect();
            for action in actions {
                let effective = match &action {
                    UiAction::Control { input } => input.inner_action().unwrap_or(&action),
                    other => other,
                };
                if matches!(effective, UiAction::ActivateTile { .. } | UiAction::SelectPanelTab { .. }) { activations.push(effective.clone()); }
                let change = session.dispatch(action).unwrap();
                seq += 1;
                snap = snap.publish_session(&mut session, change, seq);
                ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
            }
            present();
            if rail && pixel[0] == contact.messages.last().unwrap().3[0] &&
                (phase == PointerPhase::Up || (phase == PointerPhase::Move && !checked_held)) {
                checked_held |= phase == PointerPhase::Move;
                checked_release |= phase == PointerPhase::Up;
                assert_eq!(target(TargetQuery::DrawerGrip(panel)).is_some(), individual, "case {index}, {phase:?}, drawer");
                assert_eq!(target(TargetQuery::Collapsed(panel)).is_some(), individual, "case {index}, {phase:?}, rail");
                assert!(target(TargetQuery::Tab(panel)).is_some(), "case {index}, {phase:?}, Stats tab");
                let narrower = canvas_width() < width_before;
                assert_eq!(narrower, !individual, "case {index}, {phase:?}, canvas");
            }
        }
        if rail { assert!(checked_held && checked_release); } else {
            let expected = if index == 0 { UiAction::ActivateTile { panel: Panel::Toolbar, tile: 34 } } else {
                UiAction::SelectPanelTab { group: session.state().workspace.layout.panel_group(Panel::Proof).unwrap(), panel: Panel::Proof }
            };
            assert_eq!(activations, [expected]);
        }
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }
}

#[test]
fn sketch_brush_slider_preview_bookmark_end_to_end_through_input_router() {
    let viewport = [1440., 912.];
    let scale = 1.0f32;
    for (platform, is_touch) in [(Platform::Gtk, false), (Platform::Ios, true)] {
        let (mut session, mut snap, mut seq) = measured_preset(viewport, platform, WorkspacePreset::Painter, scale);
        let change = session.dispatch(UiAction::SystemMotionChanged { reduced: true }).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, change, seq);

        let shared = Arc::new(SharedState::<UiSnapshot>::default());
        shared.shell.layout.store(Arc::new(ShellLayout {
            geometry_epoch: 1, size: SurfaceSize::Logical([1440, 912]),
            scale: f64::from(scale), configured: true, maximized: true, ..Default::default()
        }));
        let (ui_slot, ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
        let (comp_tx, comp_rx) = mpsc::channel();
        let (action_tx, action_rx) = mpsc::channel();
        let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
        let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
        app.host = WorkspaceHost::with_platform(platform);
        let handle = start_ui_loop(ui_slot, app, shared.clone(), ui_tx.clone(), ui_rx,
            CompSender::new(comp_tx, Arc::new(TestNoopWaker)), Box::new(|_, _, _| Box::new(TestNoopA11y)),
            Arc::new(TestActionSink(action_tx)), Arc::new(TestNoopShell),
            Arc::new(ctk_runtime::services::UnsupportedServices::default()),
        ).unwrap();
        let mut router = InputRouter::new(shared.runtime_core(), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
            ShellUiSender::from_ui_tx(ui_tx.clone()));
        let mut last_scene = None;
        let present = |last_scene: &mut Option<ctk_scene::SceneTransaction>| loop {
            let (tx, rx) = mpsc::channel();
            ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            let latest = comp_rx.try_iter().filter_map(|m| match m { CompMsg::Scene { frame, .. } => Some(frame), _ => None }).last();
            let Some(frame) = latest else { break };
            shared.ui.present_frame(&frame);
            ui_tx.send(UiMsg::ScenePresented { scene_seq: frame.scene_seq }).unwrap();
            *last_scene = Some(frame.scene.clone());
        };
        let pump_actions = |session: &mut layer_ui::UiSession<TestDummyRenderer>, snap: &mut UiSnapshot, seq: &mut u64| {
            let mut dispatched = Vec::new();
            for msg in action_rx.try_iter() {
                if let CapyAction(OwnerMsg::DispatchAsync { action, .. }) = msg {
                    dispatched.push(action.clone());
                    let change = session.dispatch(action).unwrap();
                    *seq += 1;
                    *snap = snap.publish_session(session, change, *seq);
                    ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
                }
            }
            dispatched
        };

        ui_tx.send(UiMsg::Viewport(ctk_runtime::state::SurfaceConfigure::from_layout(&shared.shell.layout.load(), 1, false, 0))).unwrap();
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
        present(&mut last_scene);

        let (inv_tx, inv_rx) = mpsc::channel();
        ui_tx.send(UiMsg::App(CapyUiEvent::QueryInventory(inv_tx), Delivery::Inline)).unwrap();
        let inv = inv_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let slider = inv.panels.values()
            .flat_map(|p| p.elements.iter())
            .find(|e| e.kind == layer_ui_app::ElementKind::Slider)
            .expect("sketch toolbar brush size slider");
        let slider_pos = [slider.rect[0] + slider.rect[2] * 0.5, slider.rect[1] + slider.rect[3] * 0.5];

        let later = std::cell::Cell::new(0);
        let tap = |router: &mut InputRouter, pos: [f32; 2], slot: i32| {
            let stamp = || {
                let ns = shared.now_ns() + later.get();
                InputTimestamp::new(ns, ns)
            };
            if is_touch {
                for phase in [PointerPhase::Down, PointerPhase::Up] {
                    router.handle(RouterInput::Touch {
                        scale,
                        contacts: vec![TouchInput {
                            slot, phase, position_logical: Some(pos),
                            press_grant: None, time: stamp(),
                        }],
                    }, |a| assert!(!matches!(a, RouterAction::ContentTouch(_)), "UI touch leaked to canvas: {a:?}"));
                }
            } else {
                router.handle(RouterInput::PointerMove {
                    buttons: None, position_logical: pos, scale,
                    modifiers: Default::default(), time: stamp(),
                }, |_| {});
                for pressed in [true, false] {
                    router.handle(RouterInput::PointerButton {
                        button: ctk::MouseButton::Primary, pressed, scale,
                        modifiers: Default::default(), press_grant: None,
                        time: stamp(),
                    }, |a| assert!(!matches!(a, RouterAction::ContentPointer { .. }), "UI mouse leaked to canvas: {a:?}"));
                }
            }
        };

        for gap in [0, ctk::GesturePolicy::logical(1.0).double_tap_ns().max(ctk::DEFAULT_DOUBLE_CLICK_NS)] {
            later.set(gap);
            tap(&mut router, slider_pos, 1);
            present(&mut last_scene);
            pump_actions(&mut session, &mut snap, &mut seq);
            present(&mut last_scene);
        }

        let scene = last_scene.as_ref().expect("preview scene");
        let transient = scene.hit_regions.popover().expect("brush slider preview popover");
        let card_hit = scene.hit_regions.0.iter().find(|r| r.surface == Some(transient.id)).expect("brush slider preview hit").clone();
        assert_eq!(card_hit.shape, ctk_scene::ShapeKind::Superellipse);
        let expected_radius = layer_ui::TileStyle::Medium.corner_radius();
        assert_eq!(card_hit.radii, ctk_scene::Radii::uniform(expected_radius));
        let card = card_hit.rect;
        let plus_icon = scene.display_list.commands.iter().find_map(|c| match c {
            ctk_scene::DrawCmd::Icon { icon, rect, transform, .. } if icon.as_str() == "layer-plus-symbolic" => {
                let r = scene.transforms.transform_rect(*transform, *rect);
                card.contains([r.x + r.width * 0.5, r.y + r.height * 0.5]).then_some(r)
            }
            _ => None,
        }).expect("preview bookmark plus icon");
        let bm_center = [plus_icon.x + plus_icon.width * 0.5, plus_icon.y + plus_icon.height * 0.5];
        let bm_hit = scene.hit_regions.hit_test(bm_center).expect("bookmark hit region").clone();
        assert_eq!(bm_hit.shape, ctk_scene::ShapeKind::Squircle);
        assert_eq!(bm_hit.radii, ctk_scene::Radii::uniform(expected_radius));

        let is_bm = |a: &UiAction| matches!(
            match a { UiAction::Control { input } => input.inner_action().unwrap_or(a), other => other },
            UiAction::ToggleSliderBookmark { control: layer_ui::ToolbarControl::BrushSizeSlider }
        );
        tap(&mut router, bm_center, 2);
        present(&mut last_scene);
        let fired = pump_actions(&mut session, &mut snap, &mut seq);
        present(&mut last_scene);
        assert!(fired.iter().any(is_bm), "{platform:?} bookmark action");
        let preset_key = snap.brush.brush.preset.to_string();
        assert_eq!(snap.settings.settings.slider_bookmarks.get(&preset_key).map_or(0, |b| b.values(&layer_ui::ToolbarNumericBinding::BrushSize).len()), 1, "{platform:?} published bookmark");
        assert!(last_scene.as_ref().unwrap().display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-minus-symbolic")), "{platform:?} repainted minus icon");

        tap(&mut router, bm_center, 3);
        present(&mut last_scene);
        let fired = pump_actions(&mut session, &mut snap, &mut seq);
        present(&mut last_scene);
        assert!(fired.iter().any(is_bm), "{platform:?} unbookmark action");
        assert_eq!(snap.settings.settings.slider_bookmarks.get(&preset_key).map_or(0, |b| b.values(&layer_ui::ToolbarNumericBinding::BrushSize).len()), 0, "{platform:?} unbookmarked");
        assert!(last_scene.as_ref().unwrap().display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-plus-symbolic")), "{platform:?} repainted plus icon");

        let outer_corner = [card.max_x() - 1.0, card.y + 1.0];
        assert!(!card_hit.contains(outer_corner, last_scene.as_ref().unwrap().hit_regions.corner_curve()), "squircle transient outline excludes outer corner");
        assert!(last_scene.as_ref().unwrap().hit_regions.hit_test(outer_corner).is_none_or(|r| r.id != bm_hit.id), "squircle outer corner does not hit bookmark button");

        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
    }
}

#[test]
fn settings_bar_router_leave_springs_to_nearest_slot_while_true_cancels_revert() {
    use layer_ui::{CommandId, CustomizationAction, SettingsBarPosition as P};
    let viewport = [1440., 912.];
    let scale = 1.0f32;
    let (mut session, mut snap, mut seq) = measured_preset(viewport, Platform::Gtk, WorkspacePreset::Painter, scale);
    session.set_viewport(viewport, [1440, 912]).unwrap();
    for action in [
        UiAction::SystemMotionChanged { reduced: true },
        UiAction::Invoke { command: CommandId::Fill },
    ] {
        let change = session.dispatch(action).unwrap();
        seq += 1;
        snap = snap.publish_session(&mut session, change, seq);
    }

    let shared = Arc::new(SharedState::<UiSnapshot>::default());
    shared.shell.layout.store(Arc::new(ShellLayout {
        geometry_epoch: 1, size: SurfaceSize::Logical([1440, 912]),
        scale: f64::from(scale), configured: true, maximized: true, ..Default::default()
    }));
    let (ui_slot, ui_tx, ui_rx) = crate::capy_app::test_ui_channel();
    let (comp_tx, comp_rx) = mpsc::channel();
    let (action_tx, action_rx) = mpsc::channel();
    let (owner, _owner_rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
    let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
    app.host = WorkspaceHost::with_platform(Platform::Gtk);
    let handle = start_ui_loop(ui_slot, app, shared.clone(), ui_tx.clone(), ui_rx,
        CompSender::new(comp_tx, Arc::new(TestNoopWaker)), Box::new(|_, _, _| Box::new(TestNoopA11y)),
        Arc::new(TestActionSink(action_tx)), Arc::new(TestNoopShell),
        Arc::new(ctk_runtime::services::UnsupportedServices::default()),
    ).unwrap();
    let mut router = InputRouter::new(shared.runtime_core(), CompSender::new(mpsc::channel().0, Arc::new(TestNoopWaker)),
        ShellUiSender::from_ui_tx(ui_tx.clone()));
    let present = || loop {
        let (tx, rx) = mpsc::channel();
        ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender)).unwrap();
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let latest = comp_rx.try_iter().filter_map(|m| match m { CompMsg::Scene { frame, .. } => Some(frame), _ => None }).last();
        let Some(frame) = latest else { break };
        shared.ui.present_frame(&frame);
        ui_tx.send(UiMsg::ScenePresented { scene_seq: frame.scene_seq }).unwrap();
    };
    let pump_actions = |session: &mut layer_ui::UiSession<TestDummyRenderer>, snap: &mut UiSnapshot, seq: &mut u64| {
        let mut dispatched = Vec::new();
        for msg in action_rx.try_iter() {
            if let CapyAction(OwnerMsg::DispatchAsync { action, .. }) = msg {
                dispatched.push(action.clone());
                let change = session.dispatch(action).unwrap();
                *seq += 1;
                *snap = snap.publish_session(session, change, *seq);
                ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
            }
        }
        dispatched
    };
    let set_bar_slot = |session: &mut layer_ui::UiSession<TestDummyRenderer>, snap: &mut UiSnapshot, seq: &mut u64, position: P| {
        let change = session.dispatch(UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position } }).unwrap();
        *seq += 1;
        *snap = snap.publish_session(session, change, *seq);
        ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
    };
    let bar_grab = |snap: &UiSnapshot| {
        let bar_layout = snap.bar_presentation(layer_ui::CanvasBarSlot::Settings).and_then(|p| p.layout).expect("bar layout");
        let fit = snap.settings_bar_fit.as_ref().as_ref().expect("bar fit");
        let b = bar_layout.bounds;
        let x = fit.items.last().map_or(b.x + 2.0, |i| b.x + (i.bounds.x + i.bounds.width + fit.more.x) * 0.5);
        [x, b.y + b.height * 0.5]
    };

    ui_tx.send(UiMsg::Viewport(ctk_runtime::state::SurfaceConfigure::from_layout(&shared.shell.layout.load(), 1, false, 0))).unwrap();
    ui_tx.send(UiMsg::Snapshot(Arc::new(snap.clone()))).unwrap();
    present();
    pump_actions(&mut session, &mut snap, &mut seq);
    present();

    let mut ts = 10_000_000u64;
    let start_drag = |router: &mut InputRouter, ts: &mut u64, grab: [f32; 2], dest: [f32; 2]| {
        *ts += 10_000_000;
        router.handle(RouterInput::PointerMove { buttons: None, position_logical: grab, scale, modifiers: Default::default(), time: InputTimestamp::same(*ts) }, |_| {});
        router.handle(RouterInput::PointerButton { button: ctk::MouseButton::Primary, pressed: true, scale, modifiers: Default::default(), press_grant: None, time: InputTimestamp::same(*ts) }, |_| {});
        for i in 1..=4 {
            *ts += 8_000_000;
            let f = i as f32 / 4.0;
            let pos = [grab[0] + (dest[0] - grab[0]) * f, grab[1] + (dest[1] - grab[1]) * f];
            router.handle(RouterInput::PointerMove { buttons: None, position_logical: pos, scale, modifiers: Default::default(), time: InputTimestamp::same(*ts) }, |_| {});
        }
        present();
    };

    let grab = bar_grab(&snap);
    start_drag(&mut router, &mut ts, grab, [grab[0] - 400.0, grab[1] - 500.0]);
    ts += 8_000_000;
    router.handle(RouterInput::PointerLeave { scale, time_ns: ts }, |_| {});
    present();
    let fired = pump_actions(&mut session, &mut snap, &mut seq);
    present();
    assert_eq!(fired, [UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position: P::TopLeft } }],
        "PointerLeave mid-drag springs to and saves nearest slot");
    assert_eq!(session.state().workspace.layout.settings_bar_position, P::TopLeft);

    ts += 8_000_000;
    router.handle(RouterInput::PointerEnter { position_logical: [1200.0, 800.0], scale, modifiers: Default::default(), time: InputTimestamp::same(ts) }, |_| {});
    router.handle(RouterInput::PointerButton { button: ctk::MouseButton::Primary, pressed: false, scale, modifiers: Default::default(), press_grant: None, time: InputTimestamp::same(ts) }, |_| {});
    present();
    assert!(pump_actions(&mut session, &mut snap, &mut seq).is_empty(), "later release after leave does nothing");

    for case in ["pointer_cancel", "lifecycle_inactive", "second_mouse_press"] {
        set_bar_slot(&mut session, &mut snap, &mut seq, P::BottomCenter);
        present();
        let grab = bar_grab(&snap);
        start_drag(&mut router, &mut ts, grab, [grab[0] - 400.0, grab[1] - 500.0]);
        ts += 8_000_000;
        match case {
            "pointer_cancel" => router.handle(RouterInput::PointerCancel { scale, time: InputTimestamp::same(ts) }, |_| {}),
            "second_mouse_press" => {
                router.handle(RouterInput::PointerMove { buttons: None, position_logical: [500.0, 500.0], scale, modifiers: Default::default(), time: InputTimestamp::same(ts) }, |_| {});
                router.handle(RouterInput::PointerButton { button: ctk::MouseButton::Primary, pressed: true, scale, modifiers: Default::default(), press_grant: None, time: InputTimestamp::same(ts) }, |_| {});
                router.handle(RouterInput::PointerButton { button: ctk::MouseButton::Primary, pressed: false, scale, modifiers: Default::default(), press_grant: None, time: InputTimestamp::same(ts + 1_000_000) }, |_| {});
            }
            _ => {
                router.handle(RouterInput::Lifecycle { state: ctk_runtime::lifecycle::Lifecycle::Inactive, scale, time: InputTimestamp::same(ts) }, |_| {});
                router.handle(RouterInput::Lifecycle { state: ctk_runtime::lifecycle::Lifecycle::Active, scale, time: InputTimestamp::same(ts + 1_000_000) }, |_| {});
            }
        }
        present();
        let fired = pump_actions(&mut session, &mut snap, &mut seq);
        present();
        assert!(fired.is_empty(), "{case}: true cancel must not change bar slot, got {fired:?}");
        assert_eq!(session.state().workspace.layout.settings_bar_position, P::BottomCenter, "{case}: stays at BottomCenter");
    }

    ui_tx.send(UiMsg::Shutdown).unwrap();
    handle.join();
}
