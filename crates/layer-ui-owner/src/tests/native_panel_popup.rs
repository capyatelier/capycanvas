use super::*;
use ctk_runtime::compositor::{PendingPopupConfigure, PopupSlotTracker};

struct Ack;
impl ctk_runtime::platform::PopupAck for Ack {
    fn ack(&self, _: u32, _: [u32; 2]) {}
}

#[test]
fn pen_file_and_reopened_pen_ignore_retired_native_scenes_configures_and_dismissals() {
    let (_session, snap) = make_test_session_and_snap();
    let (owner, _rx) = crate::owner::owner_channel(Arc::new(TestNoopWaker));
    let mut app = CapyCtkApp::new(Arc::new(AtomicBool::new(false)), owner, Arc::new(CapyChrome::default()));
    let vp = [1440., 900.];
    let slot = PopupSlot::Menu;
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
                pos, viewport: vp, modifiers: Default::default(), press_grant: None, presentation: None, input_ns: now_ns, now_ns, window_leave: false });
        }
    };
    let surface = |app: &mut CapyCtkApp| {
        (app.active_popup(slot, 1.).expect("native popup spec"), Arc::new(app.build_popup_scene(slot, 1.).expect("native popup scene")))
    };
    let configure = |spec: &ctk::PopupSurfaceSpec, serial| PendingPopupConfigure {
        serial, ack: Box::new(Ack), logical_size: spec.logical_size, scale: 1., opened_input_ns: spec.opened_input_ns,
    };
    let present = |tracker: &mut PopupSlotTracker, spec: &ctk::PopupSurfaceSpec, scene: &Arc<SceneTransaction>| {
        let rendered = tracker.prepare_render(true).unwrap_or_else(|| panic!(
            "active {} could not render: configured {}, scene {}, closed {}",
            spec.id, tracker.configured_gen(), tracker.scene_gen(), tracker.closed_gen()
        ));
        assert_eq!((rendered.generation, rendered.logical_size()), (spec.id, spec.logical_size));
        assert!(Arc::ptr_eq(&rendered.scene, scene));
        tracker.finish_render(&rendered);
    };

    click(&mut app, pen, 10);
    let parent = app.build_scene(vp, 1., 12);
    let panel = parent.scene.hit_regions.1.expect("parent owns the panel input");
    let (first, first_scene) = surface(&mut app);
    assert!(!first.grab && first_scene.hit_regions.0.is_empty());
    let mut tracker = PopupSlotTracker::new();
    tracker.on_configure(first.id, configure(&first, 1));
    tracker.on_scene(first.id, first_scene.clone(), first.opened_input_ns);
    present(&mut tracker, &first, &first_scene);

    app.handle_input(AppInput::TransientDismissed { generation: panel.generation, now_ns: 20 });
    click(&mut app, file, 20);
    app.build_scene(vp, 1., 22);
    let (menu, menu_scene) = surface(&mut app);
    assert!(menu.grab && !menu_scene.hit_regions.0.is_empty());
    tracker.on_close(first.id);
    tracker.on_scene(menu.id, menu_scene.clone(), menu.opened_input_ns);
    tracker.on_configure(first.id, configure(&first, 2));
    assert!(tracker.prepare_render(true).is_none());
    tracker.on_configure(menu.id, configure(&menu, 3));
    tracker.on_scene(first.id, first_scene.clone(), first.opened_input_ns);
    present(&mut tracker, &menu, &menu_scene);
    app.handle_input(AppInput::PopupDismissed { slot, generation: first.id });
    assert_eq!(app.active_popup(slot, 1.).unwrap().id, menu.id);
    app.handle_input(AppInput::PopupDismissed { slot, generation: menu.id });
    app.build_scene(vp, 1., 30);
    assert!(app.active_popup(slot, 1.).is_none());

    click(&mut app, pen, 40);
    app.build_scene(vp, 1., 42);
    let (last, last_scene) = surface(&mut app);
    assert!(!last.grab && last_scene.hit_regions.0.is_empty());
    tracker.on_configure(last.id, configure(&last, 4));
    tracker.on_close(menu.id);
    tracker.on_scene(menu.id, menu_scene, menu.opened_input_ns);
    assert!(tracker.prepare_render(true).is_none());
    tracker.on_scene(last.id, last_scene.clone(), last.opened_input_ns);
    tracker.on_configure(first.id, configure(&first, 5));
    present(&mut tracker, &last, &last_scene);
    app.handle_input(AppInput::PopupDismissed { slot, generation: menu.id });
    assert_eq!(app.active_popup(slot, 1.).unwrap().id, last.id);
}
