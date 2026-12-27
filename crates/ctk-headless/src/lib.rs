pub mod a11y;
pub mod clock;
pub mod input;
pub mod platform;
pub mod services;
pub mod surface;
pub mod window;

pub use a11y::HeadlessAccessibilityHandle;
pub(crate) use a11y::HeadlessAccessibility;
pub use clock::SyntheticClock;
pub use ctk_scene::CursorIcon;
pub use input::{
    HeadlessEvent, ImeEvent, ImeState, InputPhase, KEYSYM_ESCAPE, KEYSYM_RETURN, KeyEvent,
    KeyModifiers, MouseButton, PenPhase, PenTool, PinchPhase,
};
pub use platform::{HeadlessEmbeddedHost, HeadlessRuntimePlatform, HeadlessShellController};
pub use services::HeadlessServices;
pub use surface::{
    HeadlessPresentationDriver, OffscreenFrameSnapshot, OffscreenSurface, PopupSlot,
    PresentationMode,
};
pub(crate) use surface::PresentationCompletion;
pub use window::HeadlessWindowConfig;
pub(crate) use window::HeadlessWindowState;

#[cfg(test)]
mod tests {
    use super::*;
    use accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
    use std::sync::{Arc, mpsc};

    #[test]
    fn synthetic_clock_steps_deterministically() {
        let clock = SyntheticClock::new(1_000_000_000, 120.0);
        assert_eq!(clock.now_ns(), 1_000_000_000);
        assert_eq!(clock.period_ns(), 8_333_333);
        assert_eq!(clock.advance_frame(), 1_008_333_333);
        assert_eq!(clock.advance_ms(4), 1_012_333_333);
        assert_eq!(clock.advance_to(1_010_000_000), 1_012_333_333);
        assert_eq!(clock.advance_to(1_015_000_000), 1_015_000_000);
        clock.set_refresh_hz(60.0);
        assert_eq!(clock.period_ns(), 16_666_667);
        assert_eq!(clock.advance_frame(), 1_031_666_667);
    }

    #[test]
    fn a_live_clock_runs_with_the_wall_clock_from_its_initial_time() {
        let clock = SyntheticClock::new(1_000_000_000, 60.0).live();
        let started = std::time::Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let now = clock.now_ns();
        assert!((1_020_000_000..=1_000_000_000 + started.elapsed().as_nanos() as u64 + 1_000_000).contains(&now), "{now}");
    }

    #[test]
    fn shown_frames_never_push_a_live_clock_ahead_of_the_wall_clock() {
        let clock = SyntheticClock::new(1_000_000_000, 60.0).live();
        let started = std::time::Instant::now();
        for _ in 0..600 {
            clock.advance_frame();
        }
        clock.advance_to(9_000_000_000);
        let now = clock.now_ns();
        assert!(now <= 1_000_000_000 + started.elapsed().as_nanos() as u64 + 1_000_000, "{now}");
    }

    #[test]
    fn presentation_driver_handles_auto_and_manual_modes() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .expect("hardware GPU adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("headless surface test device"),
            ..Default::default()
        }))
        .expect("device creation");

        for format in [wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm] {
            let mut surface = OffscreenSurface::new(format, wgpu::TextureUsages::empty());
            let tex = surface.configure(&device, [64, 48]);
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            {
                let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("clear offscreen"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.25,
                                g: 0.5,
                                b: 0.75,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
            }
            queue.submit(Some(encoder.finish()));

            let snapshot = surface
                .snapshot(&device, &queue, Vec::new())
                .expect("offscreen snapshot");
            let pixels = snapshot.readback_bgra8();
            assert_eq!(pixels.len(), 64 * 48 * 4);
            assert!((pixels[0] as i32 - 191).abs() <= 2);
            assert!((pixels[1] as i32 - 128).abs() <= 2);
            assert!((pixels[2] as i32 - 64).abs() <= 2);
            assert_eq!(pixels[3], 255);
        }

        let clock = Arc::new(SyntheticClock::new(2_000_000_000, 120.0));
        let driver = HeadlessPresentationDriver::new(
            clock.clone(),
            PresentationMode::Manual,
            wgpu::TextureFormat::Bgra8Unorm,
        );
        driver.request_main_frame_callback();
        driver.request_main_feedback(7);
        let before_present = driver.tick_vblank();
        assert!(!before_present.fire_frame_callback && before_present.main_feedback_seqs.is_empty(),
            "a vblank before the present completes nothing it requested");
        assert!(driver.record_composed_commit(7).is_none());
        assert_eq!(driver.main_presents(), 1);
        assert_eq!(driver.committed_main_feedback(), 7);
        assert!(driver.record_composed_commit(7).is_none());
        assert_eq!(driver.main_presents(), 1, "re-committing the same UI feedback before vblank does not double count");
        assert_eq!(driver.pending_main_feedback().len(), 1);
        assert!(driver.main_frame_callback_pending());

        let completion = driver.tick_vblank();
        assert_eq!(completion.presented_ns, 2_016_666_666);
        assert_eq!(completion.main_feedback_seqs, vec![7]);
        assert!(completion.fire_frame_callback);
        assert_eq!(driver.pending_main_feedback().len(), 0);
        assert!(!driver.main_frame_callback_pending());

        driver.set_mode(PresentationMode::Auto);
        driver.request_main_frame_callback();
        driver.request_main_feedback(8);
        let auto = driver
            .record_composed_commit(8)
            .expect("auto mode completes immediately");
        assert_eq!(driver.main_presents(), 2);
        assert_eq!(driver.committed_main_feedback(), 8);
        assert_eq!(auto.presented_ns, 2_024_999_999);
        assert_eq!(auto.main_feedback_seqs, vec![8]);
        assert!(auto.fire_frame_callback);
    }

    #[test]
    fn window_state_tracks_maximize_and_popups() {
        let config = HeadlessWindowConfig::default()
            .with_initial_size([1100, 760])
            .with_maximized_size([1600, 1000]);
        let mut state = HeadlessWindowState::new(&config);
        let focus_changed = state.apply_configure([1100, 760], 1.0, false, true);
        assert!(focus_changed);
        assert!(state.configured && state.activated);

        state.maximize();
        assert!(state.maximized);
        assert_eq!(state.logical_size, [1600, 1000]);
        state.unmaximize();
        assert!(!state.maximized);
        assert_eq!(state.logical_size, [1100, 760]);

        let (closed, serial, size) = state.open_popup(PopupSlot::Tooltip, 1, [0.0, 0.0], [120, 32], 100);
        assert!(closed.is_empty());
        assert!(serial > 0);
        assert_eq!(size, [120, 32]);
        let (closed, _, _) = state.open_popup(PopupSlot::Tooltip, 2, [0.0, 0.0], [140, 32], 200);
        assert_eq!(closed, vec![(PopupSlot::Tooltip, 1)]);
        assert_eq!(state.popup(PopupSlot::Tooltip).unwrap().generation, 2);
    }

    #[test]
    fn accessibility_handle_records_updates_and_dispatches_actions() {
        let handle = HeadlessAccessibilityHandle::default();
        let (tx, rx) = mpsc::channel();
        let root = NodeId(1);
        let initial = TreeUpdate {
            nodes: vec![(root, Node::new(Role::Window))],
            tree: Some(TreeInfo::new(root)),
            tree_id: TreeId::ROOT,
            focus: root,
        };
        let mut a11y = handle.bind(
            initial,
            Box::new(move |req| {
                let _ = tx.send(req);
            }),
        );
        a11y.set_root_bounds(1200.0, 900.0);
        a11y.set_focused(true);
        assert_eq!(handle.update_count(), 1);
        assert_eq!(handle.root_bounds(), Some([1200.0, 900.0]));
        assert!(handle.focused());

        assert!(handle.send_action(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: root,
            data: None,
        }));
        assert_eq!(rx.try_recv().unwrap().target_node, root);
    }

    #[test]
    fn accessibility_handle_materializes_delta_updates_and_prunes_removed_nodes() {
        let handle = HeadlessAccessibilityHandle::default();
        let root = NodeId(1);
        let child_a = NodeId(2);
        let child_b = NodeId(3);
        let mut root_node = Node::new(Role::Window);
        root_node.set_children(vec![child_a, child_b]);
        let mut a11y = handle.bind(
            TreeUpdate {
                nodes: vec![
                    (root, root_node),
                    (child_a, Node::new(Role::Button)),
                    (child_b, Node::new(Role::Button)),
                ],
                tree: Some(TreeInfo::new(root)),
                tree_id: TreeId::ROOT,
                focus: root,
            },
            Box::new(|_| {}),
        );

        let mut updated_root = Node::new(Role::Window);
        updated_root.set_children(vec![child_a]);
        a11y.update_tree(TreeUpdate {
            nodes: vec![(root, updated_root)],
            tree: None,
            tree_id: TreeId::ROOT,
            focus: child_a,
        });

        assert_eq!(handle.update_count(), 2);
        let tree = handle.latest_tree().expect("materialized tree");
        let ids: Vec<NodeId> = tree.nodes.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, vec![root, child_a]);
        assert_eq!(tree.focus, child_a);
        assert_eq!(tree.tree.unwrap().root, root);
    }

    struct NoopContentSink;
    impl ctk_runtime::router::ContentEventSink for NoopContentSink {
        fn on_content_event(&self, _event: ctk_runtime::router::RoutedContentEvent) {}
    }

    fn spawn_test_shell(
        shared: Arc<ctk_runtime::state::RuntimeCore>,
    ) -> (
        ctk_runtime::platform::ShellReady<HeadlessEmbeddedHost>,
        HeadlessShellController,
        mpsc::Receiver<ctk_runtime::state::ShellUiMsg>,
        Box<dyn ctk_runtime::platform::ShellJoin>,
    ) {
        use ctk_runtime::platform::{RuntimePlatform, ShellLaunchConfig};
        use ctk_runtime::state::{CompSender, ShellUiSender};

        let (platform, controller_rx) =
            HeadlessRuntimePlatform::new(HeadlessWindowConfig::default());
        let waker = platform.loop_host().register(ctk_runtime::platform::COMPOSITOR_STAGE, "ctk-comp").unwrap().waker;
        let (comp_tx_raw, _comp_rx) = mpsc::channel();
        let comp_tx = CompSender::new(comp_tx_raw, waker);
        let (ui_tx_raw, ui_rx) = mpsc::channel();
        let ui_tx = ShellUiSender::from_channel(ui_tx_raw);

        let (ready, content_bind_tx, thread) = platform
            .spawn_shell(
                ShellLaunchConfig {
                    app_id: "test.headless".into(),
                    title: "Test".into(),
                    initial_size: [800, 600],
                    min_size: [280, 280],
                },
                shared,
                comp_tx,
                ui_tx,
            )
            .unwrap();
        content_bind_tx.send(Arc::new(NoopContentSink)).unwrap();
        let controller = controller_rx.recv().unwrap();
        controller.sync_shell();
        (ready, controller, ui_rx, thread)
    }

    #[test]
    fn headless_shell_tracks_cursor_and_preserves_pen_identity_and_modifiers() {
        use ctk::{PointerPhase, PointerSource};
        use ctk_runtime::state::{RuntimeCore, ShellCmd, ShellUiMsg};
        use ctk_scene::{HitRegionBuilder, Rect};

        let shared = Arc::new(RuntimeCore::default());
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(0.0, 0.0, 300.0, 300.0), true, None);
        shared.ui.set_hit_regions(hits.build());
        let (ready, controller, ui_rx, thread) = spawn_test_shell(shared);

        assert_eq!(controller.cursor(), CursorIcon::Default);
        ready.shell.send(ShellCmd::SetCursor(ctk::CursorDecision::uniform(CursorIcon::ZoomIn)));
        controller.sync_shell();
        assert_eq!(controller.cursor(), CursorIcon::ZoomIn);
        ready.shell.send(ShellCmd::SetCursor(ctk::CursorDecision::uniform(CursorIcon::Hidden)));
        controller.sync_shell();
        assert_eq!(controller.cursor(), CursorIcon::Hidden);

        while ui_rx.try_recv().is_ok() {}
        controller.set_modifiers(KeyModifiers {
            ctrl: true,
            shift: true,
            alt: false,
            logo: false,
        });
        controller.inject(HeadlessEvent::Pen {
            phase: PenPhase::Down,
            position_logical: [50.0, 50.0],
            pressure: 0.75,
            tilt_radians: [0.0, 0.0],
            twist_radians: 0.0,
            distance: 0.0,
            tool: PenTool::Pen,
        });
        controller.sync_shell();

        let msg = ui_rx.try_recv().expect("pen down on chrome");
        assert!(matches!(
            msg,
            ShellUiMsg::Pointer {
                phase: PointerPhase::Down,
                source: PointerSource::Pen { tool_id: 2 },
                position_logical: [50.0, 50.0],
                modifiers,
                press_grant: Some(_),
                ..
            } if modifiers.ctrl && modifiers.shift && !modifiers.alt && !modifiers.logo
        ));

        ready.shell.stop();
        thread.join();
    }

    #[test]
    fn a_composed_commit_shows_the_canvas_frame_waiting_for_it_at_the_next_vblank() {
        let (ready, controller, _ui_rx, thread) = spawn_test_shell(Arc::new(ctk_runtime::state::RuntimeCore::default()));
        let driver = controller.presentation();
        let commit = ready.compositor.composed_presentation_feedback().expect("headless composed presentation feedback");
        driver.set_mode(PresentationMode::Auto);
        let shown = driver.request_canvas_feedback();
        commit(1);
        assert_eq!(driver.take_canvas_presented(|token| token == shown).len(), 1, "an automatic display shows the commit at once");

        driver.set_mode(PresentationMode::Manual);
        let waiting = driver.request_canvas_feedback();
        commit(2);
        assert!(driver.take_canvas_presented(|token| token == waiting).is_empty(), "a manual display waits for its vblank");
        controller.tick_vblank();
        assert_eq!(driver.take_canvas_presented(|token| token == waiting).len(), 1);

        ready.shell.stop();
        thread.join();
    }

    #[test]
    fn headless_shell_publishes_insets_and_rotation_with_a_new_configure() {
        use ctk::{EdgeInsets, WindowInsets};
        use ctk_runtime::state::{DisplayRotation, RuntimeCore, ShellUiMsg};

        let shared = Arc::new(RuntimeCore::default());
        let (ready, controller, ui_rx, thread) = spawn_test_shell(Arc::clone(&shared));
        while ui_rx.try_recv().is_ok() {}
        let epoch = shared.shell.layout.load().geometry_epoch;
        let insets = WindowInsets {
            safe_area: EdgeInsets { top: 24.0, bottom: 16.0, ..Default::default() },
            keyboard: EdgeInsets { bottom: 300.0, ..Default::default() },
            ..Default::default()
        };
        controller.inject(HeadlessEvent::Insets { insets, rotation: DisplayRotation::R90 });
        controller.sync_shell();

        let layout = shared.shell.layout.load();
        assert_eq!((layout.insets, layout.rotation), (insets, Some(DisplayRotation::R90)));
        assert!(layout.geometry_epoch > epoch, "insets change the layout geometry");
        let chrome = ui_rx.try_iter().find_map(|msg| match msg {
            ShellUiMsg::Viewport(configure) => Some(configure.chrome),
            _ => None,
        });
        assert_eq!(chrome.map(|chrome| chrome.insets), Some(insets), "the app sees insets with the configure");

        ready.shell.stop();
        thread.join();
    }

    #[test]
    fn headless_shell_turn_cancels_active_hold_and_swallows_stale_presses() {
        use ctk::{PointerPhase, WindowInsets};
        use ctk_runtime::state::{DisplayRotation, RuntimeCore, ShellUiMsg};
        use ctk_scene::{HitRegionBuilder, Rect};

        let shared = Arc::new(RuntimeCore::default());
        let mut hits = HitRegionBuilder::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(0.0, 0.0, 200.0, 200.0), true, None);
        shared.ui.set_hit_regions(hits.build());
        let (ready, controller, ui_rx, thread) = spawn_test_shell(Arc::clone(&shared));
        while ui_rx.try_recv().is_ok() {}
        let pointer_phases = || -> Vec<PointerPhase> {
            ui_rx.try_iter().filter_map(|m| match m { ShellUiMsg::Pointer { phase, .. } => Some(phase), _ => None }).collect()
        };

        controller.inject(HeadlessEvent::Touch { slot: 1, phase: InputPhase::Down, position_logical: [60.0, 60.0] });
        controller.sync_shell();
        assert_eq!(pointer_phases(), [PointerPhase::Down]);

        controller.inject(HeadlessEvent::Insets { insets: WindowInsets::default(), rotation: DisplayRotation::R90 });
        controller.sync_shell();
        assert_eq!(pointer_phases(), [PointerPhase::Cancel], "headless turn must cancel active UI hold");

        controller.inject(HeadlessEvent::Touch { slot: 1, phase: InputPhase::Up, position_logical: [60.0, 60.0] });
        controller.inject(HeadlessEvent::Touch { slot: 2, phase: InputPhase::Down, position_logical: [60.0, 60.0] });
        controller.inject(HeadlessEvent::Touch { slot: 2, phase: InputPhase::Up, position_logical: [60.0, 60.0] });
        controller.sync_shell();
        assert!(pointer_phases().is_empty(), "held Up and stale press before accepted turn frame must not fire");

        ready.shell.stop();
        thread.join();
    }
}
