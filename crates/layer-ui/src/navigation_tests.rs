mod navigation_controls {
    use super::*;

    fn key(s: &mut UiSession<Recorder>, key: &str, pressed: bool, modifiers: Modifiers) -> InputReply {
        s.input(UiInput::Key { latin: None, key: key.into(), pressed, repeat: false, modifiers,
            editing: false, divider: None }).unwrap()
    }

    fn pointer(s: &mut UiSession<Recorder>, phase: ContactPhase, position: [f32; 2]) -> InputReply {
        let reply = s.input(test_support::pointer_input(71, phase, PointerKind::Mouse,
            PointerButton::Primary, position, 0)).unwrap();
        assert!(!reply.paint, "navigation must not route samples into painting");
        reply
    }

    fn modifier_keys(s: &mut UiSession<Recorder>, value: Modifiers, pressed: bool) {
        for (active, name) in [(value.command, if s.state.platform.apple() {"Meta_L"} else {"Control_L"}), (value.alt, "Alt_L"), (value.shift, "Shift_L")] {
            if active { key(s, name, pressed, value); }
        }
    }

    fn anchor(s: &UiSession<Recorder>, position: [f32; 2]) -> layer_core::Point {
        s.state.camera.input_transform().map(layer_core::Point { x: position[0], y: position[1] })
    }

    fn same_point(a: layer_core::Point, b: layer_core::Point) {
        assert!((a.x - b.x).abs() < 0.002 && (a.y - b.y).abs() < 0.002, "{a:?} != {b:?}");
    }

    fn same_view(a: &Camera, b: &Camera) {
        assert!((a.zoom - b.zoom).abs() < 1e-5);
        assert!((a.rotation - b.rotation).abs() < 1e-5);
        assert_eq!(a.flipped, b.flipped);
        for axis in 0..2 { assert!((a.translation[axis] - b.translation[axis]).abs() < 0.002); }
    }

    fn click_vertex(s: &mut UiSession<Recorder>, p: [f32; 2]) {
        pen_at(s, 1, PenPhase::Down, p);
        pen_at(s, 2, PenPhase::Up, p);
        s.frame(2, 2).unwrap();
    }

    fn assert_canvas_shown(s: &UiSession<Recorder>, context: &str) {
        let camera = &s.state.camera;
        let [width, height] = s.engine.document().composition().size.map(f64::from);
        let to_surface = layer_core::Affine64(camera.document_to_surface().map(f64::from));
        let canvas = [[0., 0.], [width, 0.], [width, height], [0., height]].map(|corner| to_surface.map(corner));
        let [x, y, w, h] = camera.work_area.map(f64::from);
        let [across, down] = [w, h].map(|side| 63_f64.min(side / 2. - 1.));
        let shown = [
            [1., 0., -(x + across)], [-1., 0., x + w - across],
            [0., 1., -(y + down)], [0., -1., y + h - down],
        ].into_iter().fold(canvas.to_vec(), |shown, [a, b, c]| layer_core::clip_convex(&shown, |[u, v]| a * u + b * v + c));
        assert!(!shown.is_empty(), "{context}: the canvas at {canvas:?} is not 64 px inside {:?}", camera.work_area);
    }

    fn pinch(s: &mut UiSession<Recorder>, path: &[[[f32; 2]; 2]]) {
        for (id, position) in [(1, path[0][0]), (2, path[0][1])] { s.touch(id, PenPhase::Down, position); }
        for step in &path[1..] {
            for (id, position) in [(1, step[0]), (2, step[1])] { s.touch(id, PenPhase::Move, position); }
        }
        let last = path.last().unwrap();
        for (id, position) in [(1, last[0]), (2, last[1])] { s.touch(id, PenPhase::Up, position); }
    }

    #[test]
    fn a_pinch_ends_where_the_fingers_do_whatever_limits_it_crossed() {
        for platform in Platform::ALL {
            for (zoom, detour) in [
                (0.05, [[490., 500.], [510., 500.]]),
                (8., [[-4000., 500.], [5000., 500.]]),
                (0.5, [[-9000., -9000.], [-8600., -9000.]]),
                (2., [[300., 9000.], [700., 9000.]]),
            ] {
                let start = [[300., 500.], [700., 500.]];
                let end = [[330., 460.], [690., 480.]];
                let ended = |path: &[[[f32; 2]; 2]]| {
                    let mut s = session(platform);
                    s.state.settings.rotate_with_two_fingers = false;
                    s.dispatch(UiAction::SetZoom { zoom }).unwrap();
                    pinch(&mut s, path);
                    assert_canvas_shown(&s, "after the pinch");
                    s.state.camera.clone()
                };
                let (a, b) = (ended(&[start, end]), ended(&[start, detour, end]));
                assert!((a.zoom / b.zoom - 1.).abs() < 1e-3, "{platform:?}: {} != {}", a.zoom, b.zoom);
                for axis in 0..2 { assert!((a.translation[axis] - b.translation[axis]).abs() < 0.5, "{platform:?}: {a:?} != {b:?}"); }
            }
        }
    }

    #[test]
    fn a_hand_drag_stops_at_the_canvas_edge_and_returns_with_the_pointer() {
        for platform in Platform::ALL {
            for rotation in [0., 0.6] {
                for far in [[9000., 500.], [-9000., 500.], [500., 9000.], [500., -9000.], [9000., -9000.]] {
                    let mut s = session(platform);
                    s.dispatch(UiAction::SetRotation { rotation }).unwrap();
                    invoke(&mut s, CommandId::Hand);
                    let start = s.state.camera.clone();
                    pointer(&mut s, ContactPhase::Down, [500., 500.]);
                    pointer(&mut s, ContactPhase::Move, far);
                    assert_canvas_shown(&s, "during the drag");
                    let edge = s.state.camera.clone();
                    pointer(&mut s, ContactPhase::Move, [520., 490.]);
                    for (axis, moved) in [20., -10.].into_iter().enumerate() {
                        assert!((s.state.camera.translation[axis] - start.translation[axis] - moved).abs() < 0.01, "{platform:?} {rotation} {far:?}");
                    }
                    pointer(&mut s, ContactPhase::Move, far);
                    pointer(&mut s, ContactPhase::Up, far);
                    same_view(&s.state.camera, &edge);
                    pointer(&mut s, ContactPhase::Down, [500., 500.]);
                    let inward = [0, 1].map(|axis| 500. - (far[axis] - 500.).signum() * if far[axis] == 500. { 0. } else { 40. });
                    pointer(&mut s, ContactPhase::Move, inward);
                    assert!((0..2).all(|axis| (s.state.camera.translation[axis] - edge.translation[axis] - (inward[axis] - 500.)).abs() < 0.01),
                        "{platform:?} {rotation} {far:?}: the next drag starts from the view on screen");
                    pointer(&mut s, ContactPhase::Up, inward);
                }
            }
        }
    }

    #[test]
    fn wheel_keys_and_axes_never_send_the_canvas_out_of_the_window() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            invoke(&mut s, CommandId::ZoomOut);
            invoke(&mut s, CommandId::ZoomOut);
            invoke(&mut s, CommandId::ZoomOut);
            let start = s.state.camera.clone();
            for at in [[2., 2.], [998., 2.], [998., 998.], [2., 998.]] {
                let before = s.state.camera.clone();
                for _ in 0..12 {
                    s.scroll(at, [0., -120.], 1., true, false).unwrap();
                    assert_canvas_shown(&s, "zooming in beside the canvas");
                }
                assert!(s.state.camera.zoom > before.zoom * 4.);
                for _ in 0..12 { s.scroll(at, [0., 120.], 1., true, false).unwrap(); }
                assert!((s.state.camera.zoom / start.zoom - 1.).abs() < 1e-3);
                assert_canvas_shown(&s, "zooming back out");
            }
            for delta in [[400., 0.], [-400., 0.], [0., 400.], [0., -400.]] {
                for _ in 0..40 { s.scroll([500., 500.], delta, 1., false, false).unwrap(); }
                assert_canvas_shown(&s, "wheel pan");
                let edge = s.state.camera.clone();
                s.scroll([500., 500.], delta.map(|v| -v / 10.), 1., false, false).unwrap();
                assert_ne!(s.state.camera.translation, edge.translation, "{platform:?}: the first notch back moves the canvas");
            }
            for pan in [[1., 0.], [-1., 0.], [0., 1.], [0., -1.]] {
                for step in 0..600 {
                    s.input(UiInput::Axes { pan, zoom: 0. }).unwrap();
                    s.frame(step * 16_000_000, step * 16_000_000).unwrap();
                }
                s.input(UiInput::Axes { pan: [0.; 2], zoom: 0. }).unwrap();
                assert_canvas_shown(&s, "gamepad pan");
            }
        }
    }

    #[test]
    fn ctrl_alt_drag_resizes_the_brush_from_its_size_and_keeps_the_view_and_drawing() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            let held = Modifiers { command: true, alt: true, shift: false };
            let (camera, colors, tool) = (s.state.camera.clone(), s.state.colors.clone(), s.state.brush.preset);
            let checkpoint = s.engine.checkpoint();
            let start = brush_size(&s, "size");
            modifier_keys(&mut s, held, true);
            assert!(s.eyedropper.picking.previous.is_none());
            let at = [400., 500.];
            pointer(&mut s, ContactPhase::Down, at);
            assert_eq!(brush_size(&s, "size"), start, "a press alone keeps the size");
            pointer(&mut s, ContactPhase::Move, [480., 500.]);
            let larger = brush_size(&s, "size");
            assert!(larger > start);
            let mut cursor = CanvasCursor::default();
            s.cursor_input(Some(PenEvent { surface_position: layer_core::Point { x: 480., y: 500. }, ..event(&s, 1, PenPhase::Move, 1.) }));
            s.update_canvas_cursor(&mut cursor);
            assert!(!cursor.segments.is_empty(), "the brush outline shows the new size");
            assert_eq!(cursor.center, at.map(|v| v / s.surface_scale()), "the outline stays where the drag began");
            pointer(&mut s, ContactPhase::Move, [9000., 500.]);
            pointer(&mut s, ContactPhase::Move, [340., 700.]);
            let smaller = brush_size(&s, "size");
            assert!(smaller < start);
            pointer(&mut s, ContactPhase::Move, [480., 300.]);
            assert_eq!(brush_size(&s, "size"), larger, "size follows the distance from the press, not the path");
            pointer(&mut s, ContactPhase::Up, [480., 300.]);
            modifier_keys(&mut s, held, false);
            assert_eq!(brush_size(&s, "size"), larger);
            modifier_keys(&mut s, held, true);
            pointer(&mut s, ContactPhase::Down, at);
            pointer(&mut s, ContactPhase::Move, [600., 500.]);
            pointer(&mut s, ContactPhase::Cancel, [600., 500.]);
            modifier_keys(&mut s, held, false);
            assert_eq!(brush_size(&s, "size"), larger, "a cancelled drag restores the size");
            same_view(&s.state.camera, &camera);
            assert_eq!((s.state.colors.clone(), s.state.brush.preset), (colors, tool));
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert_eq!(s.renderer_mut().dabs, 0);
            assert!(s.interaction.navigation.is_none() && s.interaction.restores.is_empty());

            for (before, zoom, dx, expected) in [
                (10., 1., 200., 410.),
                (50., 1., 100., 250.),
                (50., 1., 400., 850.),
                (50., 0.5, 200., 850.),
                (50., 2., 200., 250.),
                (200., 1., -50., 100.),
                (50., 1., -500., 0.5),
                (5000., 1., 5000., 10_000.),
            ] {
                s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: before }).unwrap();
                s.state.camera.zoom = zoom;
                modifier_keys(&mut s, held, true);
                pointer(&mut s, ContactPhase::Down, at);
                pointer(&mut s, ContactPhase::Up, [at[0] + dx, at[1]]);
                modifier_keys(&mut s, held, false);
                assert_eq!(brush_size(&s, "size"), expected, "{platform:?} before={before} zoom={zoom} dx={dx}");
            }

            let mut settings = s.state.settings.clone();
            crate::keymaps::select(&mut settings, "krita").unwrap();
            s.apply_settings(settings).unwrap();
            for (zoom, expected) in [(0.25, 150.), (0.5, 150.), (1., 150.), (2., 100.)] {
                s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 50. }).unwrap();
                s.state.camera.zoom = zoom;
                modifier_keys(&mut s, held, true);
                pointer(&mut s, ContactPhase::Down, at);
                pointer(&mut s, ContactPhase::Up, [at[0] + 100., at[1]]);
                modifier_keys(&mut s, held, false);
                assert_eq!(brush_size(&s, "size"), expected, "{platform:?} krita zoom={zoom}");
            }
        }
    }

    fn brush_size(s: &UiSession<Recorder>, id: &str) -> f32 { crate::tool_settings::shown(&s.state.tool_settings, id).unwrap().value }

    fn choose_ctrl_alt(s: &mut UiSession<Recorder>, id: &str) -> String {
        let key = crate::KeyChord { key: "alt".into(), command: true, shift: false, alt: false };
        invoke(s, CommandId::KeyboardShortcuts);
        preference(s, crate::PreferenceAction::OpenModifierPicker { key: key.clone(), category: None });
        preference(s, crate::PreferenceAction::ChooseAction { id: id.into() });
        let row = s.preferences().unwrap().shortcut_page.modifiers.into_iter().find(|row| row.key == key).unwrap();
        s.dispatch(UiAction::CloseSettings).unwrap();
        row.action
    }

    #[test]
    fn each_brush_size_drag_sets_the_radius_or_diameter_and_places_its_circle() {
        let to = [[500., 500.], [300., 500.], [400., 600.], [460., 420.]];
        for platform in Platform::ALL {
            for (id, label, from_smallest, stretches, sizes) in [
                ("canvas.brush_size", "Brush size by radius", false, false, [[250., 0.5, 50., 170.], [1300., 500., 900., 1140.]]),
                ("canvas.brush_diameter", "Brush size by diameter", false, false, [[150., 0.5, 50., 110.], [1000., 800., 900., 960.]]),
                ("canvas.brush_size_from_smallest", "Brush size by radius (start from smallest)", true, false, [[200.; 4], [400.; 4]]),
                ("canvas.brush_diameter_from_smallest", "Brush size by diameter (start from smallest)", true, true, [[100.; 4], [200.; 4]]),
            ] {
                let mut s = session(platform);
                let held = Modifiers { command: true, alt: true, shift: false };
                assert_eq!(choose_ctrl_alt(&mut s, id), label);
                let at = [400., 500.];
                for ((before, zoom), expected) in [(50., 1.), (900., 0.5)].into_iter().zip(sizes) {
                    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: before }).unwrap();
                    s.state.camera.zoom = zoom;
                    modifier_keys(&mut s, held, true);
                    pointer(&mut s, ContactPhase::Down, at);
                    assert_eq!(brush_size(&s, "size"), if from_smallest { 0.5 } else { before }, "{platform:?} {id}: press");
                    for (to, expected) in to.into_iter().zip(expected) {
                        pointer(&mut s, ContactPhase::Move, to);
                        assert_eq!(brush_size(&s, "size"), expected, "{platform:?} {id} {before} {zoom} {to:?}");
                        let mut cursor = CanvasCursor::default();
                        s.cursor_input(Some(PenEvent { surface_position: layer_core::Point { x: to[0], y: to[1] }, ..event(&s, 1, PenPhase::Move, 1.) }));
                        s.update_canvas_cursor(&mut cursor);
                        assert!(!cursor.segments.is_empty());
                        let center = if stretches { [0, 1].map(|axis| (at[axis] + to[axis]) * 0.5) } else { at };
                        assert_eq!(cursor.center, center.map(|v| v / s.surface_scale()), "{platform:?} {id} {to:?}: circle");
                    }
                    pointer(&mut s, ContactPhase::Cancel, at);
                    assert_eq!(brush_size(&s, "size"), before, "{platform:?} {id}: a cancelled drag restores the size");
                    modifier_keys(&mut s, held, false);
                }
            }
        }
    }

    #[test]
    fn a_size_drag_follows_the_hand_at_every_zoom_when_the_brush_is_sized_on_screen() {
        let held = Modifiers { command: true, alt: true, shift: false };
        for style in ["capy", "krita"] {
            let mut s = session(Platform::Gtk);
            let mut settings = s.state.settings.clone();
            crate::keymaps::select(&mut settings, style).unwrap();
            s.apply_settings(settings).unwrap();
            for (on, zoom) in [(false, 1.), (true, 0.25), (true, 1.), (true, 4.)] {
                s.dispatch(UiAction::SetToolSetting { id: "screen_size".into(), value: f32::from(u8::from(on)) }).unwrap();
                s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 50. }).unwrap();
                s.dispatch(UiAction::SetZoom { zoom }).unwrap();
                modifier_keys(&mut s, held, true);
                pointer(&mut s, ContactPhase::Down, [400., 500.]);
                pointer(&mut s, ContactPhase::Up, [450., 500.]);
                modifier_keys(&mut s, held, false);
                assert_eq!(brush_size(&s, "size"), if style == "krita" { 100. } else { 150. }, "{style}, on {on}, zoom {zoom}");
            }
        }
    }

    #[test]
    fn each_shortcut_style_resizes_the_brush_like_its_app() {
        use NavigationMode::{BrushDiameter, BrushDiameterFromSmallest, BrushSize};
        for platform in Platform::ALL {
            for (style, mode) in [
                ("capy", BrushSize),
                ("photoshop", BrushSize),
                ("clip-studio", BrushSize),
                ("krita", BrushDiameter),
                ("gimp", BrushDiameterFromSmallest),
            ] {
                let mut s = session(platform);
                let mut settings = s.state.settings.clone();
                crate::keymaps::select(&mut settings, style).unwrap();
                s.apply_settings(settings).unwrap();
                modifier_keys(&mut s, Modifiers { command: true, alt: true, shift: false }, true);
                assert_eq!(s.navigation_mode(), Some(mode), "{platform:?} {style}");
            }
        }
    }

    #[test]
    fn brush_size_actions_are_found_by_the_apps_they_match() {
        let mut s = session(Platform::Gtk);
        let key = crate::KeyChord { key: "alt".into(), command: true, shift: false, alt: false };
        invoke(&mut s, CommandId::KeyboardShortcuts);
        let trigger = "pen.button.primary".to_string();
        for opening in [
            vec![crate::PreferenceAction::OpenModifierPicker { key, category: None }],
            vec![crate::PreferenceAction::EditPenButton { trigger: trigger.clone() }, crate::PreferenceAction::OpenPenButtonPicker { trigger, category: None }],
        ] {
            for action in opening { preference(&mut s, action); }
            for (query, expected) in [
                ("krita", vec!["canvas.brush_diameter"]),
                ("sai", vec!["canvas.brush_diameter_from_smallest"]),
                ("clip studio", vec!["canvas.brush_size", "canvas.brush_size_from_smallest"]),
                ("gimp", vec!["canvas.brush_size_from_smallest", "canvas.brush_diameter_from_smallest"]),
            ] {
                preference(&mut s, crate::PreferenceAction::SearchActionPicker { query: query.into() });
                let picker = s.preferences().unwrap().shortcut_page.picker.unwrap();
                let found: Vec<_> = picker.sections.iter().flat_map(|section| &section.actions).map(|action| action.id.as_str()).collect();
                assert_eq!(found, expected, "{} {query}", picker.title);
            }
            preference(&mut s, crate::PreferenceAction::CloseActionPicker);
        }
    }

    #[test]
    fn a_size_drag_ends_cleanly_when_its_keys_go_up_first_or_it_is_cancelled() {
        for platform in Platform::ALL {
            let held = Modifiers { command: true, alt: true, shift: false };
            let primary = if platform.apple() { "Meta_L" } else { "Control_L" };
            for keys in [[primary, "Alt_L"], ["Alt_L", primary]] {
                let mut s = session(platform);
                let start = brush_size(&s, "size");
                for name in keys { key(&mut s, name, true, held); }
                pointer(&mut s, ContactPhase::Down, [400., 500.]);
                pointer(&mut s, ContactPhase::Move, [460., 500.]);
                key(&mut s, keys[0], false, held);
                pointer(&mut s, ContactPhase::Move, [480., 500.]);
                let sized = brush_size(&s, "size");
                assert!(sized > start, "{platform:?} {keys:?}");
                pointer(&mut s, ContactPhase::Up, [480., 500.]);
                key(&mut s, keys[1], false, Modifiers::default());
                s.frame(1, 1).unwrap();
                assert!(s.interaction.pointer.is_none() && s.interaction.navigation.is_none() && s.interaction.restores.is_empty());
                assert!(s.eyedropper.picking.previous.is_none());
                assert_eq!((s.layer_interaction.tool, brush_size(&s, "size")), (LayerCanvasTool::Paint, sized));
            }
            for blur in [false, true] {
                let mut s = session(platform);
                let start = brush_size(&s, "size");
                modifier_keys(&mut s, held, true);
                pointer(&mut s, ContactPhase::Down, [400., 500.]);
                pointer(&mut s, ContactPhase::Move, [480., 500.]);
                if blur { s.input(UiInput::Blur).unwrap(); } else {
                    let reply = key(&mut s, "Escape", true, held);
                    assert_eq!((reply.handled, reply.navigation_cursor), (true, Some(NavigationMode::BrushSize)));
                }
                assert_eq!(brush_size(&s, "size"), start, "{platform:?} blur {blur}");
                assert!(s.interaction.pointer.is_none());
            }
        }
    }

    #[test]
    fn size_drags_and_keys_reach_every_brush_tool_and_the_largest_sizes_and_leave_other_tools_alone() {
        for platform in Platform::ALL {
            let held = Modifiers { command: true, alt: true, shift: false };
            for (command, id) in [(CommandId::Eraser, "size"), (CommandId::SelectionBrush, "selection_brush_size"), (CommandId::PaintUnfilled, "unfilled_size")] {
                let mut s = session(platform);
                invoke(&mut s, command);
                let start = brush_size(&s, id);
                modifier_keys(&mut s, held, true);
                pointer(&mut s, ContactPhase::Down, [400., 500.]);
                pointer(&mut s, ContactPhase::Up, [480., 500.]);
                modifier_keys(&mut s, held, false);
                let dragged = brush_size(&s, id);
                assert!(dragged > start, "{platform:?} {command:?}");
                s.dispatch(UiAction::StepToolSetting { id: "size".into(), steps: 1. }).unwrap();
                assert!(brush_size(&s, id) > dragged, "{platform:?} {command:?}");
            }
            for command in [CommandId::Lasso, CommandId::Fill, CommandId::Figure, CommandId::Move] {
                let mut s = session(platform);
                invoke(&mut s, command);
                modifier_keys(&mut s, held, true);
                assert_ne!(s.navigation_mode(), Some(NavigationMode::BrushSize), "{platform:?} {command:?}");
                modifier_keys(&mut s, held, false);
                s.state.settings.gestures = [("pen.button.primary".to_string(), "canvas.brush_size".to_string())].into();
                s.input(UiInput::PenButton { button: PenButton::Primary, pressed: true , position: None }).unwrap();
                assert_ne!(s.navigation_mode(), Some(NavigationMode::BrushSize), "{platform:?} {command:?} pen button");
            }
            let mut s = session(platform);
            s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 5000. }).unwrap();
            modifier_keys(&mut s, held, true);
            pointer(&mut s, ContactPhase::Down, [400., 500.]);
            pointer(&mut s, ContactPhase::Move, [399., 500.]);
            assert!((4900.0..5000.).contains(&brush_size(&s, "size")), "{platform:?}: a small drag is a small change");
            pointer(&mut s, ContactPhase::Move, [410., 500.]);
            assert!(brush_size(&s, "size") > 5000.);
            pointer(&mut s, ContactPhase::Up, [9000., 500.]);
            assert_eq!(brush_size(&s, "size"), 10_000.);
        }
    }

    #[test]
    fn zoom_commands_that_reach_the_limit_keep_the_nearest_canvas_point_still() {
        for platform in Platform::ALL {
            let max = session(platform).view_bounds().max_zoom;
            for (zoom, command, limit) in [(max * 0.875, CommandId::ZoomIn, max), (0.012, CommandId::ZoomOut, crate::camera::MIN_ZOOM)] {
                let mut s = session(platform);
                s.dispatch(UiAction::SetZoom { zoom }).unwrap();
                for _ in 0..200 { s.scroll([500., 500.], [900., 0.], 1., false, false).unwrap(); }
                let nearest = |s: &UiSession<Recorder>| s.state.camera.canvas_anchor(s.engine.document().composition().size, s.state.camera.view_center());
                let before = nearest(&s);
                invoke(&mut s, command);
                assert_eq!(s.state.camera.zoom, limit);
                let after = nearest(&s);
                assert!((0..2).all(|axis| (after[axis] - before[axis]).abs() < 1.), "{platform:?} {command:?}: {before:?} became {after:?}");
            }
        }
    }

    #[test]
    fn a_smaller_window_keeps_the_canvas_reachable_and_leaves_a_visible_one_still() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            s.set_viewport([1000., 1000.], [1000, 1000]).unwrap();
            invoke(&mut s, CommandId::Hand);
            pointer(&mut s, ContactPhase::Down, [500., 500.]);
            pointer(&mut s, ContactPhase::Up, [9000., 500.]);
            let navigation = s.camera_navigation_revision();
            s.set_viewport([600., 1000.], [600, 1000]).unwrap();
            assert_canvas_shown(&s, "after the window shrinks");
            assert_eq!(s.camera_navigation_revision(), navigation, "an automatic move is not the artist's");
            invoke(&mut s, CommandId::FitCanvas);
            let mut resized = s.state.camera.clone();
            resized.resize_rotated([560, 1000], 0);
            s.set_viewport([560., 1000.], [560, 1000]).unwrap();
            assert_eq!(s.state.camera.translation, resized.translation, "{platform:?}");
        }
    }

    #[test]
    fn a_rotated_window_or_a_hidden_phone_workspace_keeps_the_canvas_reachable() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            s.set_viewport([1000., 1000.], [1000, 1000]).unwrap();
            for far in [-9000., 9000.] {
                s.gesture([500., 500.], [500. + far, 500.], 1., 0.).unwrap();
                s.set_viewport_rotated([1000., 1000.], [1000, 1000], 2).unwrap();
                assert_canvas_shown(&s, "after half a turn");
            }
        }
        let mut s = session(Platform::Android);
        s.set_viewport([390., 844.], [390, 844]).unwrap();
        s.dispatch(UiAction::Phone { action: crate::PhoneAction::Capy }).unwrap();
        s.gesture([200., 400.], [9000., 400.], 1., 0.).unwrap();
        s.set_viewport([200., 844.], [200, 844]).unwrap();
        assert_canvas_shown(&s, "a narrower phone window");
    }

    #[test]
    fn a_turn_that_shrinks_or_rescales_the_window_keeps_the_canvas_in_view() {
        let setup = || {
            let mut s = UiSession::new(
                Recorder::default(),
                Document::new(
                    layer_core::PortableId::random(),
                    100,
                    100,
                    layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
                ),
                [400, 800],
                Platform::Android,
            )
            .unwrap();
            s = launched(s);
            let _ = s.set_device_class(crate::DeviceClass::Phone);
            s.set_viewport([400., 800.], [400, 800]).unwrap();
            s.dispatch(UiAction::Phone { action: crate::PhoneAction::Capy }).unwrap();
            assert_eq!(s.state.camera.work_area, [0., 0., 400., 800.]);
            s.dispatch(UiAction::SetZoom { zoom: 1.0 }).unwrap();
            let before = layer_core::Affine64(s.state.camera.document_to_surface().map(f64::from)).map([50., 50.]);
            s.gesture([before[0] as f32, before[1] as f32], [200., 700.], 1., 0.).unwrap();
            let centre = layer_core::Affine64(s.state.camera.document_to_surface().map(f64::from)).map([50., 50.]);
            assert!((centre[0] - 200.).abs() < 0.1 && (centre[1] - 700.).abs() < 0.1, "setup centre {centre:?}");
            s
        };

        let mut direct = setup();
        let angle_before = direct.state.camera.rotation;
        direct.set_viewport_rotated([300., 400.], [300, 400], 1).unwrap();
        let expected_angle = angle_before - std::f32::consts::FRAC_PI_2;
        assert!((direct.state.camera.rotation - expected_angle).abs() < 1e-4, "direct turn angle");
        assert_canvas_shown(&direct, "direct q0->1 shrink into 300x400");

        let mut two_step = setup();
        two_step.set_viewport_rotated([800., 400.], [800, 400], 1).unwrap();
        let exact_centre = layer_core::Affine64(two_step.state.camera.document_to_surface().map(f64::from)).map([50., 50.]);
        assert!((exact_centre[0] - 700.).abs() < 0.1 && (exact_centre[1] - 200.).abs() < 0.1, "exact turn skips clamp {exact_centre:?}");
        two_step.set_viewport([300., 400.], [300, 400]).unwrap();
        assert!((two_step.state.camera.rotation - expected_angle).abs() < 1e-4, "two-step turn angle");
        assert_canvas_shown(&two_step, "two-step q0->1 800x400 then 300x400");
        same_view(&direct.state.camera, &two_step.state.camera);

        let mut rescaled = setup();
        rescaled.set_viewport_rotated([200., 100.], [800, 400], 1).unwrap();
        assert!((rescaled.state.camera.rotation - expected_angle).abs() < 1e-4, "rescaled turn angle");
        assert_eq!(
            rescaled.state.camera,
            rescaled.state.camera.bounded(rescaled.view_bounds(), [400., 200.]),
            "turn with scale change must enforce view bounds",
        );

        let mut after_err = setup();
        let before_err = after_err.state.camera.clone();
        assert!(after_err.set_viewport_rotated([300., 400.], [0, 0], 1).is_err());
        assert_eq!(after_err.state.camera, before_err);
        after_err.set_viewport_rotated([300., 400.], [300, 400], 1).unwrap();
        assert!((after_err.state.camera.rotation - expected_angle).abs() < 1e-4);
        assert_canvas_shown(&after_err, "success after failed rotated resize");
    }

    #[test]
    fn a_turned_screen_keeps_the_cursor_over_the_same_artwork_and_ends_a_trackpad_pinch() {
        for platform in Platform::ALL {
            for (turns, size) in [(1, [600, 1000]), (2, [1000, 600]), (3, [600, 1000])] {
                let mut s = session(platform);
                s.set_viewport([1000., 600.], [1000, 600]).unwrap();
                let mut hover = event(&s, 5, PenPhase::Hover, 0.);
                hover.surface_position = Point { x: 620., y: 260. };
                s.cursor_input(Some(hover));
                s.begin_indirect_pinch(5, true);
                s.update_indirect_pinch([500., 300.], [500., 300.], 0.9, 0.9, 0., 6).unwrap();
                let under = |s: &UiSession<Recorder>| s.state.camera.input_transform().map(s.cursor.event.unwrap().surface_position);
                let before = under(&s);
                s.set_viewport_rotated(size.map(|v| v as f32), size, turns).unwrap();
                let after = under(&s);
                assert!((before.x - after.x).hypot(before.y - after.y) < 0.1, "{platform:?} {turns}: {before:?} became {after:?}");
                assert!(s.finish_indirect_pinch(7, 7, false).is_none(), "{platform:?} {turns}");
                assert!(!s.animating_view(), "{platform:?} {turns}");
            }
        }
    }

    #[test]
    fn a_pinch_far_past_the_smallest_zoom_leaves_a_usable_view() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            s.begin_view_gesture();
            s.gesture([500., 500.], [500., 500.], 1.4e-38, 0.).unwrap();
            s.gesture([0., 0.], [0., 0.], 1., 0.).unwrap();
            assert_canvas_shown(&s, "after an extreme pinch");
            s.begin_view_gesture();
            s.gesture([500., 500.], [500., 500.], 2., 0.).unwrap();
            assert_eq!(s.state.camera.zoom, crate::camera::MIN_ZOOM * 2.);
        }
    }

    #[test]
    fn chrome_motion_follows_navigation_contacts_and_axes_not_view_commands() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            for command in [CommandId::FitCanvas, CommandId::ActualPixels, CommandId::ResetView] {
                s.dispatch(UiAction::Invoke { command }).unwrap();
                assert!(!s.chrome_in_motion(false), "{platform:?}/{command:?}: an isolated view command is discrete");
            }
            s.dispatch(UiAction::SetZoom { zoom: 0.7 }).unwrap();
            assert!(!s.chrome_in_motion(false));
            s.input(UiInput::Axes { pan: [0.5, 0.], zoom: 0. }).unwrap();
            assert!(s.chrome_in_motion(false));
            s.input(UiInput::Axes { pan: [0.; 2], zoom: 0. }).unwrap();
            assert!(!s.chrome_in_motion(false));
            s.dispatch(UiAction::Invoke { command: CommandId::Hand }).unwrap();
            pointer(&mut s, ContactPhase::Down, [300., 300.]);
            assert!(!s.chrome_in_motion(false));
            pointer(&mut s, ContactPhase::Move, [340., 320.]);
            assert!(s.chrome_in_motion(false));
            pointer(&mut s, ContactPhase::Up, [340., 320.]);
            assert!(!s.chrome_in_motion(false));
        }
    }

    #[test]
    fn rotation_snapping_menu_saves_the_preference_without_moving_the_view() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            let checkpoint = s.engine.checkpoint();
            let before = s.state.camera.clone();
            for enabled in [false, true] {
                let menu = s.zoom_menu();
                let item = &menu.menu.sections[menu.rotation_section][1];
                assert_eq!(item.selected, Some(!enabled));
                assert_eq!(item.action, Some(UiAction::SetRotationSnapping { enabled }));
                let change = s.dispatch(item.action.clone().unwrap()).unwrap();
                assert_ne!(change.regions & regions::SETTINGS, 0);
                assert_ne!(change.regions & regions::HOST, 0);
                assert!(!change.canvas_wake);
                assert_eq!(s.state.camera, before);
                assert_eq!(s.engine.checkpoint(), checkpoint);
                let saved = s.state.requests.iter().rev().find_map(|request| match &request.kind {
                    HostRequestKind::SaveSettings { settings } => Some(settings.as_ref()), _ => None,
                }).unwrap();
                assert_eq!(saved.snap_rotation, enabled);
                let restored = Settings::restore(&serde_json::to_string(saved).unwrap());
                assert_eq!(restored.snap_rotation, enabled);
            }
        }
    }

    #[test]
    fn native_rotation_snapping_preserves_pan_zoom_and_respects_preferences() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            let checkpoint = s.engine.checkpoint();
            let from = [350., 400.];
            let to = [380., 420.];
            let point = anchor(&s, from);
            let zoom = s.state.camera.zoom;
            s.begin_view_gesture();
            s.multi_touch_gesture(from, to, 1.1, 2_f32.to_radians()).unwrap();
            assert_eq!(s.state.camera.rotation, 0.);
            assert!((s.state.camera.zoom - zoom * 1.1).abs() < 1e-5);
            same_point(anchor(&s, to), point);
            s.multi_touch_gesture(to, to, 1., 2_f32.to_radians()).unwrap();
            assert!(s.state.camera.rotation > 0. && s.state.camera.rotation < 4_f32.to_radians());
            s.dispatch(UiAction::SetRotation { rotation: 0. }).unwrap();
            for _ in 0..2 {
                s.begin_view_gesture();
                s.multi_touch_gesture(to, to, 1., 2_f32.to_radians()).unwrap();
                assert_eq!(s.state.camera.rotation, 0.);
            }
            s.dispatch(UiAction::SetRotationSnapping { enabled: false }).unwrap();
            s.multi_touch_gesture(to, to, 1., 1_f32.to_radians()).unwrap();
            assert!((s.state.camera.rotation.to_degrees() - 1.).abs() < 0.001);
            s.dispatch(UiAction::SetRotationSnapping { enabled: true }).unwrap();
            s.dispatch(UiAction::SetRotationLocked { locked: true }).unwrap();
            let before = s.state.camera.rotation;
            s.multi_touch_gesture(to, to, 1., 10_f32.to_radians()).unwrap();
            assert_eq!(s.state.camera.rotation, before);
            s.dispatch(UiAction::SetRotation { rotation: 89_f32.to_radians() }).unwrap();
            let before = s.state.camera.rotation;
            s.dispatch(UiAction::SetRotationLocked { locked: false }).unwrap();
            s.begin_view_gesture();
            s.multi_touch_gesture(to, to, 1.1, 0.).unwrap();
            assert_eq!(s.state.camera.rotation, before);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert_eq!(s.engine.view().document_to_surface, s.state.camera.document_to_surface());
        }
    }

    #[test]
    fn rotation_slider_snaps_only_dragged_angles_and_uses_the_current_preference() {
        let difference = |a: f32, b: f32| (a - b + std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        for platform in Platform::ALL {
            let mut s = session(platform);
            let checkpoint = s.engine.checkpoint();
            let center = s.state.camera.view_center();
            let point = anchor(&s, center);
            s.dispatch(UiAction::SetRotationLocked { locked: true }).unwrap();
            for enabled in [true, false, true] {
                let before = s.state.camera.clone();
                s.dispatch(UiAction::SetRotationSnapping { enabled }).unwrap();
                assert_eq!(s.state.camera, before);
                for quarter in -2..=2 {
                    let cardinal = quarter as f32 * std::f32::consts::FRAC_PI_2;
                    for degrees in [-12_f32, -2., 2., 12.] {
                        let rotation = cardinal + degrees.to_radians();
                        let action: UiAction = serde_json::from_value(serde_json::json!({
                            "type": "set_rotation_from_slider", "rotation": rotation,
                        })).unwrap();
                        s.dispatch(action).unwrap();
                        let expected = if enabled && degrees.abs() == 2. { cardinal } else { rotation };
                        assert!(difference(s.state.camera.rotation, expected).abs() < 1e-6,
                            "{platform:?} snapping={enabled} quarter={quarter} degrees={degrees}");
                        same_point(anchor(&s, center), point);
                    }
                }
                if enabled {
                    for direction in [-1_f32, 1.] {
                        s.dispatch(UiAction::SetRotationFromSlider { rotation: direction * 178_f32.to_radians() }).unwrap();
                        assert_eq!(s.state.camera.rotation, direction * std::f32::consts::PI,
                            "the slider must keep its requested endpoint");
                        same_point(anchor(&s, center), point);
                    }
                }
                s.dispatch(UiAction::SetRotation { rotation: 89_f32.to_radians() }).unwrap();
                assert!((s.state.camera.rotation.to_degrees() - 89.).abs() < 0.001);
                invoke(&mut s, CommandId::RotateRight);
                assert!((s.state.camera.rotation.to_degrees() - 94.).abs() < 0.001);
                invoke(&mut s, CommandId::RotateLeft);
                assert!((s.state.camera.rotation.to_degrees() - 89.).abs() < 0.001);
            }
            let before = s.state.camera.clone();
            for rotation in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                assert!(s.dispatch(UiAction::SetRotationFromSlider { rotation }).is_err());
                assert_eq!(s.state.camera, before);
            }
            assert_eq!(s.engine.checkpoint(), checkpoint);
        }
    }

    #[test]
    fn rotate_tool_uses_snapping_and_rebases_between_contacts() {
        for platform in Platform::ALL {
            for kind in [PointerKind::Mouse, PointerKind::Pen, PointerKind::Touch] {
                for held in [None, Some("r"), Some(" ")] {
                    let mut s = session(platform);
                    let tool = s.layer_interaction.tool;
                    let checkpoint = s.engine.checkpoint();
                    if held.is_none() { invoke(&mut s, CommandId::RotateView); }
                    let center = s.state.camera.view_center();
                    let at = |degrees: f32| {
                        let (sin, cos) = degrees.to_radians().sin_cos();
                        [center[0] + 300. * cos, center[1] + 300. * sin]
                    };
                    let point = anchor(&s, center);
                    let pointer = |s: &mut UiSession<Recorder>, phase, degrees| {
                        let reply = s.input(test_support::pointer_input(71, phase, kind,
                            PointerButton::Primary, at(degrees), 0)).unwrap();
                        assert!(reply.handled && !reply.paint, "{platform:?} {kind:?} {held:?}");
                    };
                    for enabled in [true, true, false] {
                        if s.state.settings.snap_rotation != enabled {
                            s.dispatch(UiAction::SetRotationSnapping { enabled }).unwrap();
                        }
                        let modifiers = Modifiers { shift: held == Some(" "), ..Modifiers::default() };
                        if let Some(name) = held {
                            modifier_keys(&mut s, modifiers, true);
                            key(&mut s, name, true, modifiers);
                        }
                        pointer(&mut s, ContactPhase::Down, 0.);
                        if let Some(name) = held {
                            key(&mut s, name, false, Modifiers::default());
                            modifier_keys(&mut s, modifiers, false);
                        }
                        pointer(&mut s, ContactPhase::Move, 2.);
                        if enabled {
                            assert_eq!(s.state.camera.rotation, 0., "{platform:?} {kind:?} {held:?}");
                        } else {
                            assert!((s.state.camera.rotation.to_degrees() - 2.).abs() < 0.001,
                                "{platform:?} {kind:?} {held:?}");
                        }
                        let moved = s.state.camera.clone();
                        pointer(&mut s, ContactPhase::Up, 2.);
                        same_view(&s.state.camera, &moved);
                        same_point(anchor(&s, center), point);
                        if held.is_some() { assert_eq!(s.layer_interaction.tool, tool); }
                    }
                    assert_eq!(s.engine.checkpoint(), checkpoint);
                    assert_eq!(s.engine.backend().dabs, 0);
                }
            }
        }
    }

    #[test]
    fn zoom_tool_click_steps_on_release_and_alt_reverses_it() {
        for platform in [Platform::Gtk, Platform::Android, Platform::Web] {
            let mut s = session(platform);
            invoke(&mut s, CommandId::Zoom);
            let checkpoint = s.engine.checkpoint();
            let before = s.state.camera.clone();
            let at = [330., 410.];
            let point = anchor(&s, at);
            assert!(pointer(&mut s, ContactPhase::Down, at).handled);
            same_view(&s.state.camera, &before);
            pointer(&mut s, ContactPhase::Up, at);
            assert!(s.state.camera.zoom > before.zoom);
            same_point(anchor(&s, at), point);
            let zoom = s.state.camera.zoom;
            key(&mut s, "Alt_L", true, Modifiers::default());
            pointer(&mut s, ContactPhase::Down, at);
            pointer(&mut s, ContactPhase::Up, at);
            assert!(s.state.camera.zoom < zoom);
            same_point(anchor(&s, at), point);
            key(&mut s, "Alt_L", false, Modifiers { alt: true, ..Modifiers::default() });
            s.frame(3, 3).unwrap();
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert_eq!(s.engine.backend().dabs, 0);
        }
    }

    #[test]
    fn zoom_drag_uses_horizontal_distance_and_retains_the_press_anchor() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::Zoom);
        let at = [340., 420.];
        let point = anchor(&s, at);
        let initial = s.state.camera.clone();
        pointer(&mut s, ContactPhase::Down, at);
        pointer(&mut s, ContactPhase::Move, [at[0] + 90., at[1] + 30.]);
        assert!(s.state.camera.zoom > initial.zoom);
        same_point(anchor(&s, at), point);
        let moved = s.state.camera.clone();
        pointer(&mut s, ContactPhase::Move, [at[0] + 90., at[1] + 120.]);
        same_view(&s.state.camera, &moved);
        pointer(&mut s, ContactPhase::Up, [at[0] + 90., at[1] + 120.]);
        same_view(&s.state.camera, &moved);
        pointer(&mut s, ContactPhase::Down, at);
        pointer(&mut s, ContactPhase::Move, [at[0] - 90., at[1]]);
        assert!(s.state.camera.zoom < moved.zoom);
        pointer(&mut s, ContactPhase::Up, [at[0] - 90., at[1]]);
    }

    #[test]
    fn zoom_settings_capture_direction_and_click_mode_without_painting() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            invoke(&mut s, CommandId::Zoom);
            s.dispatch(UiAction::SetZoom {zoom:1.}).unwrap();
            let checkpoint = s.engine.checkpoint();
            let at = [340., 420.];
            let point = anchor(&s, at);
            s.dispatch(UiAction::ZoomTool {action:ZoomToolAction::Smooth {direction:ZoomDirection::Vertical}}).unwrap();
            pointer(&mut s, ContactPhase::Down, at);
            s.dispatch(UiAction::ZoomTool {action:ZoomToolAction::Smooth {direction:ZoomDirection::Horizontal}}).unwrap();
            pointer(&mut s, ContactPhase::Move, [at[0]+90., at[1]]);
            assert_eq!(s.state.camera.zoom, 1.);
            pointer(&mut s, ContactPhase::Move, [at[0]+90., at[1]-60.]);
            assert!(s.state.camera.zoom > 1.);
            same_point(anchor(&s, at), point);
            pointer(&mut s, ContactPhase::Up, [at[0]+90., at[1]-60.]);
            s.dispatch(UiAction::ZoomTool {action:ZoomToolAction::Click {out:true}}).unwrap();
            let before = s.state.camera.zoom;
            pointer(&mut s, ContactPhase::Down, at);
            pointer(&mut s, ContactPhase::Up, at);
            assert!(s.state.camera.zoom < before);
            modifier_keys(&mut s, Modifiers {alt:true,..Default::default()}, true);
            pointer(&mut s, ContactPhase::Down, at);
            pointer(&mut s, ContactPhase::Up, at);
            assert!((s.state.camera.zoom-before).abs()<1e-5);
            modifier_keys(&mut s, Modifiers {alt:true,..Default::default()}, false);
            s.dispatch(UiAction::ZoomTool {action:ZoomToolAction::Drag {value:ZoomDrag::ClickOnly}}).unwrap();
            let before = s.state.camera.clone();
            pointer(&mut s, ContactPhase::Down, at);
            pointer(&mut s, ContactPhase::Move, [at[0]+80., at[1]+30.]);
            pointer(&mut s, ContactPhase::Up, [at[0]+80., at[1]+30.]);
            same_view(&s.state.camera, &before);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert_eq!(s.engine.backend().dabs, 0);
        }
    }

    #[test]
    fn zoom_out_after_releasing_a_captured_zoom_in_contact_keeps_its_own_modifiers() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            invoke(&mut s, CommandId::Pen);
            let at = [350.,420.];
            let command = Modifiers {command:true,..Default::default()};
            key(&mut s, "Control_L", true, Modifiers::default());
            key(&mut s, " ", true, command);
            pointer(&mut s, ContactPhase::Down, at);
            pointer(&mut s, ContactPhase::Move, [at[0]+48.,at[1]]);
            key(&mut s, " ", false, command);
            key(&mut s, "Control_L", false, command);
            pointer(&mut s, ContactPhase::Move, [at[0]+80.,at[1]]);
            pointer(&mut s, ContactPhase::Up, [at[0]+80.,at[1]]);
            let before = s.state.camera.zoom;
            key(&mut s, "Alt_L", true, Modifiers::default());
            key(&mut s, " ", true, Modifiers {alt:true,..Default::default()});
            let reply = pointer(&mut s, ContactPhase::Down, at);
            assert_eq!(reply.navigation_cursor, Some(NavigationMode::ZoomOut));
            pointer(&mut s, ContactPhase::Up, at);
            assert!(s.state.camera.zoom < before);
            key(&mut s, " ", false, Modifiers {alt:true,..Default::default()});
            key(&mut s, "Alt_L", false, Modifiers {alt:true,..Default::default()});
            assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
        }
    }

    #[test]
    fn area_zoom_repositions_cancels_and_ignores_degenerate_rectangles() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::Zoom);
        s.dispatch(UiAction::ZoomTool {action:ZoomToolAction::Drag {value:ZoomDrag::Area}}).unwrap();
        let at = [300., 350.];
        let before = s.state.camera.clone();
        for end in [[500.,350.],[300.,550.]] {
            pointer(&mut s, ContactPhase::Down, at);
            pointer(&mut s, ContactPhase::Move, end);
            pointer(&mut s, ContactPhase::Up, end);
            same_view(&s.state.camera, &before);
        }
        pointer(&mut s, ContactPhase::Down, at);
        pointer(&mut s, ContactPhase::Move, [500.,550.]);
        assert!(key(&mut s, " ", true, Modifiers::default()).handled);
        pointer(&mut s, ContactPhase::Move, [550.,580.]);
        let contact = s.interaction.pointer.unwrap().navigation.unwrap();
        assert_eq!(contact.origin, [350.,380.]);
        assert_eq!(s.state.camera, before);
        assert!(key(&mut s, " ", false, Modifiers::default()).handled);
        assert!(key(&mut s, "escape", true, Modifiers::default()).handled);
        pointer(&mut s, ContactPhase::Up, [550.,580.]);
        same_view(&s.state.camera, &before);
        pointer(&mut s, ContactPhase::Down, [350.,380.]);
        pointer(&mut s, ContactPhase::Move, [550.,580.]);
        let center = anchor(&s, [450.,480.]);
        pointer(&mut s, ContactPhase::Up, [550.,580.]);
        assert!(s.state.camera.zoom > before.zoom);
        same_point(anchor(&s, s.state.camera.view_center()), center);
    }

    #[test]
    fn temporary_area_zoom_does_not_treat_its_shortcut_as_repositioning() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            s.dispatch(UiAction::ZoomTool {action:ZoomToolAction::Drag {value:ZoomDrag::Area}}).unwrap();
            let modifiers = Modifiers {command:true,..Default::default()};
            modifier_keys(&mut s, modifiers, true);
            key(&mut s, " ", true, modifiers);
            let at = [300.,350.];
            let end = [500.,550.];
            let before = s.state.camera.clone();
            pointer(&mut s, ContactPhase::Down, at);
            pointer(&mut s, ContactPhase::Move, end);
            assert_eq!(s.interaction.pointer.unwrap().navigation.unwrap().origin, at);
            same_view(&s.state.camera, &before);
            pointer(&mut s, ContactPhase::Up, end);
            assert!(s.state.camera.zoom > before.zoom);
            key(&mut s, " ", false, modifiers);
            modifier_keys(&mut s, modifiers, false);
            assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
        }
    }

    #[test]
    fn zoom_click_centering_does_not_change_smooth_wheel_or_pinch_anchors() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            invoke(&mut s, CommandId::Zoom);
            invoke(&mut s, CommandId::CenterZoomClicks);
            let at = [300.,400.];
            let point = anchor(&s, at);
            pointer(&mut s, ContactPhase::Down, at);
            pointer(&mut s, ContactPhase::Up, at);
            same_point(anchor(&s, s.state.camera.view_center()), point);
            let point = anchor(&s, at);
            pointer(&mut s, ContactPhase::Down, at);
            pointer(&mut s, ContactPhase::Move, [at[0]+50., at[1]]);
            pointer(&mut s, ContactPhase::Up, [at[0]+50., at[1]]);
            same_point(anchor(&s, at), point);
            s.state.settings.wheel_zoom = true;
            s.scroll(at, [0.,-40.], 1., false, false).unwrap();
            same_point(anchor(&s, at), point);
            let zoom = s.state.camera.zoom;
            s.scroll(at, [0.,-40.], 1., true, false).unwrap();
            assert!(s.state.camera.zoom > zoom);
            same_point(anchor(&s, at), point);
            let zoom = s.state.camera.zoom;
            s.scroll(at, [0.,-40.], 1., false, true).unwrap();
            assert_eq!(s.state.camera.zoom, zoom);
            s.state.settings.rotate_with_two_fingers = false;
            let before = s.state.camera.clone();
            let point = anchor(&s, [400.,400.]);
            s.touch(1, PenPhase::Down, [300.,400.]);
            s.touch(2, PenPhase::Down, [500.,400.]);
            s.touch(2, PenPhase::Move, [500.,500.]);
            assert_eq!(s.state.camera.rotation, before.rotation);
            assert!(s.state.camera.zoom > before.zoom);
            same_point(anchor(&s, [400.,450.]), point);
            s.touch(1, PenPhase::Cancel, [300.,400.]);
            s.touch(2, PenPhase::Cancel, [500.,500.]);
            let before = s.state.camera.clone();
            let point = anchor(&s, at);
            let to = [at[0]+30., at[1]-20.];
            s.multi_touch_gesture(at, to, 1.1, 0.2).unwrap();
            assert_eq!(s.state.camera.rotation, before.rotation);
            assert!(s.state.camera.zoom > before.zoom);
            same_point(anchor(&s, to), point);
            let before = s.state.camera.clone();
            assert!(s.multi_touch_gesture(at, at, 1., f32::NAN).is_err());
            same_view(&s.state.camera, &before);
            invoke(&mut s, CommandId::RotateRight);
            assert_ne!(s.state.camera.rotation, before.rotation);
            s.dispatch(UiAction::SetZoomLocked {locked:true}).unwrap();
            let before = s.state.camera.clone();
            pointer(&mut s, ContactPhase::Down, at);
            pointer(&mut s, ContactPhase::Up, at);
            same_view(&s.state.camera, &before);
        }
    }

    #[test]
    fn zoom_controls_retain_localized_action_identity_and_saved_preferences() {
        let settings = Settings {zoom_tool:ZoomToolSettings {zoom_out:true, drag:ZoomDrag::Area,
            direction:ZoomDirection::Vertical, center_clicked_point:true},wheel_zoom:true,
            rotate_with_two_fingers:false,..Default::default()};
        assert_eq!(Settings::restore(&serde_json::to_string(&settings).unwrap()), settings);
        let defaults = Settings::restore(r#"{"zoom_tool":{"drag":"invalid"},"wheel_zoom":true}"#);
        assert_eq!(defaults.zoom_tool, ZoomToolSettings::default());
        assert!(defaults.wheel_zoom);
        for drag in [ZoomDrag::Smooth, ZoomDrag::Area, ZoomDrag::ClickOnly] {
            for direction in [ZoomDirection::Horizontal, ZoomDirection::Vertical] {
                for zoom_out in [false, true] {
                    let zoom = ZoomToolSettings {drag,direction,zoom_out,..settings.zoom_tool};
                    let canonical = zoom.controls(&Localizer::shared(UiLanguage::English));
                    for language in UiLanguage::ALL {
                        let controls = zoom.controls(&Localizer::shared(language));
                        assert_eq!(controls.len(), 2);
                        for (index, (actual, expected)) in controls.iter().zip(&canonical).enumerate() {
                            assert!(actual.same_schema(expected));
                            let ToolOption::Choice {id,labeled,segmented,items,label,..} = actual else {panic!("zoom choice")};
                            assert!(*labeled && *segmented && !label.is_empty());
                            let (expected_id, icons, actions, selected): (_, &[&str], Vec<_>, _) = if index == 0 {
                                ("zoom-click", &["zoom-in","zoom-out"], vec![
                                    ZoomToolAction::Click {out:false}, ZoomToolAction::Click {out:true}], usize::from(zoom_out))
                            } else {
                                ("zoom-drag", &["zoom-scrub-horizontal","zoom-scrub-vertical","zoom-area","zoom-no-drag"], vec![
                                    ZoomToolAction::Smooth {direction:ZoomDirection::Horizontal},
                                    ZoomToolAction::Smooth {direction:ZoomDirection::Vertical},
                                    ZoomToolAction::Drag {value:ZoomDrag::Area},
                                    ZoomToolAction::Drag {value:ZoomDrag::ClickOnly}], match drag {
                                        ZoomDrag::Smooth => usize::from(direction == ZoomDirection::Vertical),
                                        ZoomDrag::Area => 2, ZoomDrag::ClickOnly => 3,
                                    })
                            };
                            assert_eq!(*id, expected_id);
                            assert_eq!(items.len(), icons.len());
                            assert_eq!(items.iter().filter(|item|item.selected).count(), 1);
                            assert_eq!(items.iter().map(|item|item.icon).collect::<std::collections::HashSet<_>>().len(), items.len());
                            for (item_index, ((item, icon), action)) in items.iter().zip(icons).zip(actions).enumerate() {
                                assert!(item.enabled && !item.label.is_empty());
                                assert_eq!(item.icon, *icon);
                                assert!(crate::icon_ships(item.icon));
                                assert_eq!(item.action, UiAction::ZoomTool {action});
                                assert_eq!(item.selected, item_index == selected);
                            }
                        }
                    }
                }
            }
        }
        for platform in Platform::ALL {
            let mut s = session(platform);
            invoke(&mut s, CommandId::Zoom);
            for drag in [ZoomDrag::Smooth, ZoomDrag::Area, ZoomDrag::ClickOnly] {
                for direction in [ZoomDirection::Horizontal, ZoomDirection::Vertical] {
                    s.dispatch(UiAction::ZoomTool {action:ZoomToolAction::Smooth {direction}}).unwrap();
                    s.dispatch(UiAction::ZoomTool {action:ZoomToolAction::Drag {value:drag}}).unwrap();
                    let options = s.state.tool_options();
                    assert_eq!(s.state.tool_extra.len(), 2);
                    assert!(options.iter().any(|option| matches!(option,
                        ToolOption::Action {state,checkable:true,..} if state.id == CommandId::CenterZoomClicks && state.icon.is_none())));
                    for extra in &s.state.tool_extra {
                        assert!(options.iter().any(|option|option == extra), "Zoom settings belong in Tool Options on {platform:?}");
                    }
                }
            }
            let action = UiAction::ZoomTool {action:ZoomToolAction::Drag {value:ZoomDrag::Area}};
            let wrapped = s.test_wrap_control(ControlSurface::ToolPanel, action).unwrap();
            s.dispatch(wrapped.clone()).unwrap();
            assert_eq!(s.state.settings.zoom_tool.drag, ZoomDrag::Area);
            let scrub = s.test_wrap_control(ControlSurface::ToolPanel, UiAction::ZoomTool { action: ZoomToolAction::Smooth { direction: ZoomDirection::Horizontal } }).unwrap();
            invoke(&mut s, CommandId::Hand);
            s.dispatch(scrub).unwrap();
            assert_eq!(s.state.settings.zoom_tool.drag, ZoomDrag::Area);
            let layout = WorkspacePreset::Illustrator.layout(platform);
            let controls = layout.panel(Panel::Toolbar).unwrap().tiles();
            assert!(controls.iter().any(|tile|tile.control==ToolbarControl::Command {command:CommandId::Zoom}));
            assert!(!ToolbarControl::Command {command:CommandId::Zoom}.has_variants());
        }
    }

    #[test]
    fn zoom_tool_edits_request_the_latest_settings_without_artwork_history() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            let checkpoint = s.engine.checkpoint();
            let actions = [
                UiAction::ZoomTool {action:ZoomToolAction::Click {out:true}},
                UiAction::ZoomTool {action:ZoomToolAction::Drag {value:ZoomDrag::Area}},
                UiAction::ZoomTool {action:ZoomToolAction::Smooth {direction:ZoomDirection::Vertical}},
                UiAction::Invoke {command:CommandId::CenterZoomClicks},
            ];
            for action in actions {
                let change = s.dispatch(action).unwrap();
                assert_ne!(change.regions & regions::HOST, 0);
                let saved = s.state.requests.iter().rev().find_map(|request| match &request.kind {
                    HostRequestKind::SaveSettings {settings} => Some(settings.as_ref()),
                    _ => None,
                }).unwrap();
                assert_eq!(saved, &s.state.settings);
                assert_eq!(s.engine.checkpoint(), checkpoint);
            }
            assert_eq!(s.state.settings.zoom_tool, ZoomToolSettings {zoom_out:true,drag:ZoomDrag::Smooth,
                direction:ZoomDirection::Vertical,center_clicked_point:true});
            for drag in [ZoomDrag::Area, ZoomDrag::ClickOnly] {
                for direction in [ZoomDirection::Horizontal, ZoomDirection::Vertical] {
                    s.dispatch(UiAction::ZoomTool {action:ZoomToolAction::Drag {value:drag}}).unwrap();
                    let before = s.state.settings.zoom_tool;
                    let change = s.dispatch(UiAction::ZoomTool {action:ZoomToolAction::Smooth {direction}}).unwrap();
                    assert_ne!(change.regions & regions::HOST, 0);
                    assert_eq!(s.state.settings.zoom_tool, ZoomToolSettings {drag:ZoomDrag::Smooth,direction,..before});
                    assert_eq!(Settings::restore(&serde_json::to_string(&s.state.settings).unwrap()), s.state.settings);
                    let saved = s.state.requests.iter().rev().find_map(|request| match &request.kind {
                        HostRequestKind::SaveSettings {settings} => Some(settings.as_ref()), _ => None,
                    }).unwrap();
                    assert_eq!(saved, &s.state.settings);
                    assert_eq!(s.engine.checkpoint(), checkpoint);
                }
            }
        }
    }

    #[test]
    fn zoom_and_rotation_locks_stop_pointer_tools_without_painting() {
        for (tool, lock) in [
            (CommandId::Zoom, UiAction::SetZoomLocked { locked: true }),
            (CommandId::RotateView, UiAction::SetRotationLocked { locked: true }),
        ] {
            let mut s = session(Platform::Gtk);
            invoke(&mut s, tool);
            s.dispatch(lock).unwrap();
            let before = s.state.camera.clone();
            let checkpoint = s.engine.checkpoint();
            pointer(&mut s, ContactPhase::Down, [350., 350.]);
            pointer(&mut s, ContactPhase::Move, [460., 420.]);
            pointer(&mut s, ContactPhase::Up, [460., 420.]);
            same_view(&s.state.camera, &before);
            assert_eq!(s.engine.checkpoint(), checkpoint);
        }
    }

    #[test]
    fn temporary_navigation_chords_capture_their_mode_until_pointer_release() {
        for modifiers in [
            Modifiers::default(),
            Modifiers { command: true, ..Modifiers::default() },
            Modifiers { alt: true, ..Modifiers::default() },
            Modifiers { command: true, alt: true, ..Modifiers::default() },
            Modifiers { shift: true, ..Modifiers::default() },
        ] {
            let mut s = session(Platform::Gtk);
            let tool = s.layer_interaction.tool;
            let checkpoint = s.engine.checkpoint();
            modifier_keys(&mut s, modifiers, true);
            key(&mut s, " ", true, modifiers);
            let before = s.state.camera.clone();
            let at = [370., 420.];
            let point = anchor(&s, at);
            assert!(pointer(&mut s, ContactPhase::Down, at).handled);
            key(&mut s, " ", false, Modifiers::default());
            modifier_keys(&mut s, modifiers, false);
            pointer(&mut s, ContactPhase::Move, [at[0] + 90., at[1] + 40.]);
            if modifiers.shift {
                assert!((s.state.camera.rotation - before.rotation).abs() > 0.01);
            } else if modifiers.command || modifiers.alt {
                assert!(s.state.camera.zoom > before.zoom);
                same_point(anchor(&s, at), point);
            } else {
                assert_eq!(s.state.camera.zoom, before.zoom);
                assert_ne!(s.state.camera.translation, before.translation);
            }
            pointer(&mut s, ContactPhase::Up, [at[0] + 90., at[1] + 40.]);
            assert_eq!(s.layer_interaction.tool, tool);
            s.frame(3, 3).unwrap();
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert_eq!(s.engine.backend().dabs, 0);
        }
    }

    #[test]
    fn temporary_zoom_out_click_waits_until_up() {
        let mut s = session(Platform::Gtk);
        let alt = Modifiers { alt: true, ..Modifiers::default() };
        modifier_keys(&mut s, alt, true);
        key(&mut s, " ", true, alt);
        let before = s.state.camera.clone();
        pointer(&mut s, ContactPhase::Down, [370., 420.]);
        same_view(&s.state.camera, &before);
        pointer(&mut s, ContactPhase::Up, [370., 420.]);
        assert!(s.state.camera.zoom < before.zoom);
        key(&mut s, " ", false, Modifiers::default());
        modifier_keys(&mut s, alt, false);
    }

    #[test]
    fn navigation_tool_keys_switch_on_tap_and_spring_back_after_use() {
        for (name, command, tool) in [("z", CommandId::Zoom, LayerCanvasTool::Zoom),
            ("r", CommandId::RotateView, LayerCanvasTool::RotateView)] {
            let mut s = session(Platform::Gtk);
            let original = s.layer_interaction.tool;
            key(&mut s, name, true, Modifiers::default());
            key(&mut s, name, false, Modifiers::default());
            assert_eq!(s.layer_interaction.tool, tool);
            assert!(s.command(command).selected);
            invoke(&mut s, CommandId::Brush);
            key(&mut s, name, true, Modifiers::default());
            pointer(&mut s, ContactPhase::Down, [350., 420.]);
            pointer(&mut s, ContactPhase::Move, [450., 460.]);
            pointer(&mut s, ContactPhase::Up, [450., 460.]);
            key(&mut s, name, false, Modifiers::default());
            assert_eq!(s.layer_interaction.tool, original);
        }
    }

    #[test]
    fn cancel_and_blur_do_not_turn_a_zoom_contact_into_a_click() {
        for blur in [false, true] {
            let mut s = session(Platform::Gtk);
            invoke(&mut s, CommandId::Zoom);
            let before = s.state.camera.clone();
            pointer(&mut s, ContactPhase::Down, [350., 420.]);
            if blur { s.input(UiInput::Blur).unwrap(); }
            else { pointer(&mut s, ContactPhase::Cancel, [350., 420.]); }
            pointer(&mut s, ContactPhase::Up, [350., 420.]);
            same_view(&s.state.camera, &before);
            pointer(&mut s, ContactPhase::Down, [350., 420.]);
            pointer(&mut s, ContactPhase::Up, [350., 420.]);
            assert!(s.state.camera.zoom > before.zoom);
            assert_eq!(s.engine.backend().dabs, 0);
        }
    }

    #[test]
    fn polygon_vertices_survive_navigation_and_finish_as_one_undoable_selection() {
        for name in [" ", "z", "r"] {
            let mut s = session(Platform::Gtk);
            invoke(&mut s, CommandId::PolygonSelect);
            click_vertex(&mut s, [100., 100.]);
            click_vertex(&mut s, [400., 100.]);
            let vertices = s.layer_interaction.path.clone();
            let checkpoint = s.engine.checkpoint();
            let before = s.state.camera.clone();
            key(&mut s, name, true, Modifiers::default());
            pointer(&mut s, ContactPhase::Down, [350., 420.]);
            pointer(&mut s, ContactPhase::Move, [450., 460.]);
            pointer(&mut s, ContactPhase::Up, [450., 460.]);
            key(&mut s, name, false, Modifiers::default());
            assert_ne!(s.state.camera.document_to_surface(), before.document_to_surface());
            assert_eq!(s.layer_interaction.path, vertices);
            assert_eq!(s.layer_interaction.tool.selection_tool(), Some(SelectionTool::Polygon));
            assert_eq!(s.engine.checkpoint(), checkpoint);
            s.scroll([400., 350.], [0., -40.], 1., true, false).unwrap();
            invoke(&mut s, CommandId::FitCanvas);
            assert_eq!(s.layer_interaction.path, vertices);
            click_vertex(&mut s, [400., 400.]);
            key(&mut s, "enter", true, Modifiers::default());
            key(&mut s, "enter", false, Modifiers::default());
            s.frame(4, 4).unwrap();
            let selection = s.engine.document().working.selection.clone();
            assert_eq!(selection.as_ref().unwrap().contours()[0].len(), 3);
            invoke(&mut s, CommandId::Undo);
            assert!(s.engine.document().working.selection.is_none());
            invoke(&mut s, CommandId::Redo);
            assert_eq!(s.engine.document().working.selection, selection);
            assert_eq!(s.engine.backend().dabs, 0);
        }
    }

    #[test]
    fn polygon_lasso_allows_touch_pinch_and_move_canvas_between_vertices() {
        let touch_ev = |s: &mut UiSession<Recorder>, id: u64, phase: ContactPhase, pos: [f32; 2], ms: u64| {
            s.input(test_support::pointer_input(
                id,
                phase,
                PointerKind::Touch,
                PointerButton::Primary,
                pos,
                ms * 1_000_000,
            ))
            .unwrap()
        };
        for mode in [FingerDrawing::Off, FingerDrawing::MoveCanvas] {
            let mut s = session(Platform::Ios);
            s.state.settings.finger_drawing = mode;
            invoke(&mut s, CommandId::PolygonSelect);
            click_vertex(&mut s, [100., 100.]);
            click_vertex(&mut s, [400., 100.]);
            assert_eq!(s.layer_interaction.path.len(), 2);
            assert!(!s.selection_tools.contact);
            let vertices = s.layer_interaction.path.clone();
            let before = s.state.camera.clone();
            touch_ev(&mut s, 1, ContactPhase::Down, [250., 300.], 10);
            touch_ev(&mut s, 2, ContactPhase::Down, [450., 300.], 15);
            touch_ev(&mut s, 1, ContactPhase::Move, [150., 300.], 30);
            touch_ev(&mut s, 2, ContactPhase::Move, [550., 300.], 35);
            touch_ev(&mut s, 1, ContactPhase::Up, [150., 300.], 50);
            touch_ev(&mut s, 2, ContactPhase::Up, [550., 300.], 55);
            assert!(
                s.state.camera.zoom > before.zoom,
                "{mode:?}: expected pinch-out to zoom ({} <= {})",
                s.state.camera.zoom,
                before.zoom
            );
            assert_eq!(s.layer_interaction.path, vertices, "{mode:?}: vertices must survive pinch");
            assert!(s.engine.document().working.selection.is_none());

            if mode == FingerDrawing::MoveCanvas {
                let zoomed = s.state.camera.clone();
                touch_ev(&mut s, 3, ContactPhase::Down, [300., 300.], 100);
                touch_ev(&mut s, 3, ContactPhase::Move, [380., 340.], 120);
                touch_ev(&mut s, 3, ContactPhase::Up, [380., 340.], 140);
                assert_ne!(
                    s.state.camera.translation, zoomed.translation,
                    "MoveCanvas single-finger drag should pan between polygon vertices"
                );
                assert_eq!(s.layer_interaction.path, vertices);
            }

            click_vertex(&mut s, [400., 400.]);
            key(&mut s, "enter", true, Modifiers::default());
            key(&mut s, "enter", false, Modifiers::default());
            s.frame(4, 4).unwrap();
            let selection = s.engine.document().working.selection.clone();
            assert_eq!(selection.as_ref().unwrap().contours()[0].len(), 3);
            assert_eq!(s.engine.backend().dabs, 0);
        }
    }

    #[test]
    fn space_arrow_keys_pan_without_switching_tools_or_making_art_history() {
        let mut s = session(Platform::Gtk);
        let tool = s.layer_interaction.tool;
        let checkpoint = s.engine.checkpoint();
        key(&mut s, " ", true, Modifiers::default());
        for (index, arrow) in ["arrowleft", "arrowright", "arrowup", "arrowdown"].into_iter().enumerate() {
            let before = s.state.camera.clone();
            assert!(key(&mut s, arrow, true, Modifiers::default()).handled);
            let now = index as u64 * 200_000_000 + 10;
            s.frame(now, now).unwrap();
            s.frame(now + 100_000_000, now + 100_000_000).unwrap();
            assert_ne!(s.state.camera.translation, before.translation, "{arrow}");
            assert_eq!(s.state.camera.zoom, before.zoom);
            assert_eq!(s.state.camera.rotation, before.rotation);
            key(&mut s, arrow, false, Modifiers::default());
        }
        key(&mut s, " ", false, Modifiers::default());
        assert_eq!(s.layer_interaction.tool, tool);
        assert_eq!(s.engine.checkpoint(), checkpoint);
    }

    #[test]
    fn fit_preserves_orientation_and_reset_view_clears_it() {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SetRotation { rotation: 0.47 }).unwrap();
        invoke(&mut s, CommandId::FlipHorizontal);
        let checkpoint = s.engine.checkpoint();
        for command in [CommandId::FitCanvas, CommandId::FitWidth, CommandId::FillView] {
            s.dispatch(UiAction::SetZoom { zoom: 2.3 }).unwrap();
            invoke(&mut s, command);
            assert!((s.state.camera.rotation - 0.47).abs() < 1e-5);
            assert_eq!(s.state.camera.flipped, [true, false]);
            same_point(anchor(&s, s.state.camera.view_center()), layer_core::Point { x: 500., y: 500. });
        }
        invoke(&mut s, CommandId::ResetView);
        assert_eq!(s.state.camera.rotation, 0.);
        assert_eq!(s.state.camera.flipped, [false, false]);
        assert!(s.state.camera.zoom < 1.);
        same_point(anchor(&s, s.state.camera.view_center()), layer_core::Point { x: 500., y: 500. });
        assert_eq!(s.engine.checkpoint(), checkpoint);
    }

    #[test]
    fn fit_width_and_fill_enlarge_a_portrait_canvas_beyond_fit_canvas() {
        let mut s = UiSession::new(Recorder::default(), layer_core::Document::new(
            layer_core::PortableId::random(), 400, 1600,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() }),
            [1000, 1000], Platform::Gtk).unwrap();
        invoke(&mut s, CommandId::FitCanvas);
        let fit = s.state.camera.zoom;
        invoke(&mut s, CommandId::FitWidth);
        let width = s.state.camera.zoom;
        assert!((width - s.state.camera.work_area[2] / 400. * crate::WORK_AREA_FIT_FRACTION).abs() < 1e-5);
        assert!(width > fit * 2.);
        invoke(&mut s, CommandId::FillView);
        assert!(s.state.camera.zoom >= width);
        same_point(anchor(&s, s.state.camera.view_center()), layer_core::Point { x: 200., y: 800. });
    }

    #[test]
    fn zoom_selection_centers_its_bounds_and_preserves_the_selection() {
        let mut s = session(Platform::Gtk);
        assert!(!s.command(CommandId::ZoomSelection).enabled);
        select(&mut s, rectangle([100., 200., 300., 400.]));
        let selection = s.engine.document().working.selection.clone();
        let checkpoint = s.engine.checkpoint();
        s.dispatch(UiAction::SetRotation { rotation: 0.31 }).unwrap();
        invoke(&mut s, CommandId::FlipVertical);
        let before = s.state.camera.zoom;
        invoke(&mut s, CommandId::ZoomSelection);
        assert!(s.state.camera.zoom > before);
        same_point(anchor(&s, s.state.camera.view_center()), layer_core::Point { x: 200., y: 300. });
        assert!((s.state.camera.rotation - 0.31).abs() < 1e-5);
        assert_eq!(s.state.camera.flipped, [false, true]);
        assert_eq!(s.engine.document().working.selection, selection);
        assert_eq!(s.engine.checkpoint(), checkpoint);
    }

    #[test]
    fn reset_rotation_keeps_the_center_and_mirror_and_previous_view_restores_orientation() {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SetRotation { rotation: 0.47 }).unwrap();
        invoke(&mut s, CommandId::FlipHorizontal);
        let before = s.state.camera.clone();
        let center = anchor(&s, s.state.camera.view_center());
        invoke(&mut s, CommandId::ResetRotation);
        assert_eq!(s.state.camera.rotation, 0.);
        assert_eq!(s.state.camera.flipped, before.flipped);
        assert_eq!(s.state.camera.zoom, before.zoom);
        same_point(anchor(&s, s.state.camera.view_center()), center);
        invoke(&mut s, CommandId::PreviousView);
        same_view(&s.state.camera, &before);
    }

    #[test]
    fn rotation_commands_follow_the_selected_keymap() {
        for (preset, degrees) in [("capy", 5_f32), ("krita", 15_f32)] {
            let mut s = session(Platform::Gtk);
            let mut settings = s.state.settings.clone();
            crate::keymaps::select(&mut settings, preset).unwrap();
            s.apply_settings(settings).unwrap();
            let checkpoint = s.engine.checkpoint();
            let center = anchor(&s, s.state.camera.view_center());
            invoke(&mut s, CommandId::RotateRight);
            assert!((s.state.camera.rotation.to_degrees() - degrees).abs() < 0.001);
            same_point(anchor(&s, s.state.camera.view_center()), center);
            invoke(&mut s, CommandId::RotateLeft);
            assert!(s.state.camera.rotation.abs() < 1e-5);
            assert_eq!(s.engine.checkpoint(), checkpoint);
        }
    }

    #[test]
    fn zoom_in_aliases_zoom_without_starting_the_zoom_tool() {
        for preset in ["capy", "clip-studio"] {
            for (name, shift) in [(";", false), ("+", true), ("keypadadd", false)] {
                let mut s = session(Platform::Gtk);
                let mut settings = s.state.settings.clone();
                crate::keymaps::select(&mut settings, preset).unwrap();
                s.apply_settings(settings).unwrap();
                let before = s.state.camera.zoom;
                let tool = s.layer_interaction.tool;
                let modifiers = Modifiers { command: true, shift, alt: false };
                assert!(key(&mut s, name, true, modifiers).handled);
                assert!(s.state.camera.zoom > before, "{preset}: {name}");
                key(&mut s, name, false, modifiers);
                assert_eq!(s.layer_interaction.tool, tool);
            }
        }
    }

    #[test]
    fn zoom_and_rotation_finger_contacts_convert_to_two_finger_navigation_without_painting() {
        for command in [CommandId::Zoom, CommandId::RotateView] {
            let mut s = session(Platform::Android);
            invoke(&mut s, command);
            let checkpoint = s.engine.checkpoint();
            let touch = |s: &mut UiSession<Recorder>, id, phase, position| {
                let reply = s.input(test_support::pointer_input(id, phase, PointerKind::Touch,
                    PointerButton::Primary, position, 100_000_000)).unwrap();
                assert!(!reply.paint);
            };
            let before = s.state.camera.clone();
            touch(&mut s, 71, ContactPhase::Down, [300., 350.]);
            touch(&mut s, 71, ContactPhase::Move, [400., 390.]);
            assert_ne!(s.state.camera.document_to_surface(), before.document_to_surface());
            let before = s.state.camera.clone();
            touch(&mut s, 72, ContactPhase::Down, [650., 450.]);
            same_view(&s.state.camera, &before);
            touch(&mut s, 72, ContactPhase::Move, [750., 510.]);
            assert_ne!(s.state.camera.document_to_surface(), before.document_to_surface());
            touch(&mut s, 72, ContactPhase::Up, [750., 510.]);
            touch(&mut s, 71, ContactPhase::Up, [400., 390.]);
            s.frame(200_000_000, 200_000_000).unwrap();
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert_eq!(s.engine.backend().dabs, 0);
            pointer(&mut s, ContactPhase::Down, [350., 420.]);
            pointer(&mut s, ContactPhase::Up, [350., 420.]);
        }
    }

    #[test]
    fn shift_zoom_rectangle_defers_zoom_until_release_and_centers_its_bounds() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::Zoom);
        let shift = Modifiers { shift: true, ..Modifiers::default() };
        modifier_keys(&mut s, shift, true);
        let before = s.state.camera.clone();
        let center = anchor(&s, [400., 400.]);
        pointer(&mut s, ContactPhase::Down, [300., 300.]);
        pointer(&mut s, ContactPhase::Move, [500., 500.]);
        same_view(&s.state.camera, &before);
        let mut overlay = Vec::new();
        s.append_layer_overlay(&mut overlay);
        assert_eq!(overlay.len(), 4);
        assert_eq!(overlay[0].from, [300., 300.]);
        assert_eq!(overlay[0].to, [500., 300.]);
        pointer(&mut s, ContactPhase::Up, [500., 500.]);
        assert!(s.state.camera.zoom > before.zoom);
        same_point(anchor(&s, s.state.camera.view_center()), center);
        overlay.clear();
        s.append_layer_overlay(&mut overlay);
        assert!(overlay.is_empty());
        modifier_keys(&mut s, shift, false);
    }

    #[test]
    fn rapid_canvas_zoom_clicks_each_apply_the_same_step() {
        for alt in [false, true] {
            let mut s = session(Platform::Gtk);
            s.dispatch(UiAction::SetZoom { zoom: if alt { 3.2 } else { 0.7 } }).unwrap();
            invoke(&mut s, CommandId::Zoom);
            if alt { key(&mut s, "Alt_L", true, Modifiers::default()); }
            let checkpoint = s.engine.checkpoint();
            let point = anchor(&s, [350., 420.]);
            let mut previous = s.state.camera.zoom;
            let mut step: Option<f32> = None;
            for time in [100_000_000, 200_000_000, 300_000_000] {
                for (phase, time) in [(ContactPhase::Down, time), (ContactPhase::Up, time + 10_000_000)] {
                    let reply = s.input(test_support::pointer_input(71, phase, PointerKind::Mouse,
                        PointerButton::Primary, [350., 420.], time)).unwrap();
                    assert!(!reply.paint);
                }
                let zoom = s.state.camera.zoom;
                assert!(if alt { zoom < previous } else { zoom > previous });
                if let Some(step) = step { assert!((zoom / previous - step).abs() < 1e-5); }
                else { step = Some(zoom / previous); }
                previous = zoom;
                same_point(anchor(&s, [350., 420.]), point);
            }
            assert_eq!(s.engine.checkpoint(), checkpoint);
        }
    }

    #[test]
    fn tool_button_double_click_uses_the_displayed_navigation_variant() {
        for platform in [Platform::Gtk, Platform::Android, Platform::Web, Platform::Mac, Platform::Ios] {
            for command in [CommandId::Hand, CommandId::Zoom, CommandId::RotateView] {
                let control = ToolbarControl::Command { command: if command == CommandId::Zoom { command } else { CommandId::Hand } };
                let (mut s, panel, ids) = group_fixture(platform, &[control]);
                let tile = ids[0];
                let anchor = DrawerAnchor::Tile { panel, tile };
                if command == CommandId::Zoom { invoke(&mut s, command); }
                else { let choice = slot_choice(&s, anchor, ToolVariant::Command { command }); s.dispatch(choice).unwrap(); }
                let view = s.panel_view(panel).unwrap();
                let button = view.tiles.iter().find(|item| item.id == Some(tile)).unwrap();
                assert_eq!(Some(button.choice.icon), command.icon());
                assert_eq!(button.double_click, Some(UiAction::DoubleClickTool { control: button.resolved_control }));
                s.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
                s.dispatch(UiAction::SetRotation { rotation: 0.37 }).unwrap();
                invoke(&mut s, CommandId::FlipHorizontal);
                s.scroll([450., 400.], [30., 40.], 1., false, false).unwrap();
                let center = self::anchor(&s, s.state.camera.view_center());
                let checkpoint = s.engine.checkpoint();
                activate_slot(&mut s, anchor);
                assert_eq!(s.state.customization.drawer.is_some(), command != CommandId::Zoom);
                s.dispatch(UiAction::DoubleClickTool { control }).unwrap();
                assert!(s.state.customization.drawer.is_none());
                assert!(s.command(command).selected);
                assert_eq!(s.state.camera.flipped, [true, false]);
                match command {
                    CommandId::Hand => {
                        assert!(s.state.camera.zoom < 1.);
                        assert!((s.state.camera.rotation - 0.37).abs() < 1e-5);
                        same_point(self::anchor(&s, s.state.camera.view_center()), layer_core::Point { x: 500., y: 500. });
                    }
                    CommandId::Zoom => {
                        assert_eq!(s.state.camera.zoom, 1.);
                        assert!((s.state.camera.rotation - 0.37).abs() < 1e-5);
                        same_point(self::anchor(&s, s.state.camera.view_center()), center);
                    }
                    CommandId::RotateView => {
                        assert_eq!(s.state.camera.rotation, 0.);
                        assert!((s.state.camera.zoom - 3.1).abs() < 1e-5);
                        same_point(self::anchor(&s, s.state.camera.view_center()), center);
                    }
                    _ => unreachable!(),
                }
                assert_eq!(s.engine.checkpoint(), checkpoint);
                assert_eq!(s.engine.backend().dabs, 0);
            }
        }
    }

    #[test]
    fn saved_view_retains_its_position_through_other_navigation_and_artwork_history() {
        let mut s = session(Platform::Gtk);
        assert!(!s.command(CommandId::RestoreView).enabled);
        s.dispatch(UiAction::SetZoom { zoom: 1.7 }).unwrap();
        s.dispatch(UiAction::SetRotation { rotation: 0.37 }).unwrap();
        invoke(&mut s, CommandId::FlipVertical);
        s.scroll([450., 400.], [30., 40.], 1., false, false).unwrap();
        let saved = s.state.camera.clone();
        let checkpoint = s.engine.checkpoint();
        invoke(&mut s, CommandId::SaveView);
        assert!(s.command(CommandId::RestoreView).enabled);
        invoke(&mut s, CommandId::ResetView);
        invoke(&mut s, CommandId::RestoreView);
        same_view(&s.state.camera, &saved);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        pen_at(&mut s, 1, PenPhase::Down, [100., 100.]);
        pen_at(&mut s, 2, PenPhase::Up, [130., 120.]);
        s.frame(2, 2).unwrap();
        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::ResetView);
        invoke(&mut s, CommandId::RestoreView);
        same_view(&s.state.camera, &saved);
    }

    #[test]
    fn drawing_cycle_commands_issue_host_requests_and_obey_custom_shortcuts() {
        for (command, forward) in [(CommandId::NextDrawing, true), (CommandId::PreviousDrawing, false)] {
            let mut s = session(Platform::Gtk);
            assert!(s.command_catalog().iter().any(|entry| entry.id == format!("command.{}",
                if forward { "next_drawing" } else { "previous_drawing" })));
            invoke(&mut s, command);
            let request = s.state.requests.iter().find(|r| matches!(r.kind,
                HostRequestKind::AdjacentDrawing { forward: direction } if direction == forward)).unwrap().id;
            s.dispatch(UiAction::CompleteRequest { id: request, error: None }).unwrap();
            let mut settings = s.state.settings.clone();
            settings.shortcuts.insert(command.shortcut_id(), vec![KeyChord::new("f6", Modifiers::default())]);
            s.apply_settings(settings).unwrap();
            assert!(key(&mut s, "f6", true, Modifiers::default()).handled);
            assert!(s.state.requests.iter().any(|r| matches!(r.kind,
                HostRequestKind::AdjacentDrawing { forward: direction } if direction == forward)));
            key(&mut s, "f6", false, Modifiers::default());
            let request = s.state.requests.iter().find(|r| matches!(r.kind,
                HostRequestKind::AdjacentDrawing { .. })).unwrap().id;
            s.dispatch(UiAction::CompleteRequest { id: request, error: None }).unwrap();
            let mut settings = s.state.settings.clone();
            settings.shortcuts.remove(&command.shortcut_id());
            s.apply_settings(settings).unwrap();
            invoke(&mut s, CommandId::Hand);
            for modifiers in [Modifiers { command: true, ..Modifiers::default() },
                Modifiers { alt: true, ..Modifiers::default() }] {
                modifier_keys(&mut s, modifiers, true);
                let before = s.state.camera.clone();
                let page = if forward { "pagedown" } else { "pageup" };
                assert!(key(&mut s, page, true, modifiers).handled);
                same_view(&s.state.camera, &before);
                let request = s.state.requests.iter().find(|r| matches!(r.kind,
                    HostRequestKind::AdjacentDrawing { forward: direction } if direction == forward))
                    .unwrap_or_else(|| panic!("{modifiers:?}+{page} must cycle drawings with Hand selected")).id;
                key(&mut s, page, false, modifiers);
                modifier_keys(&mut s, modifiers, false);
                s.dispatch(UiAction::CompleteRequest { id: request, error: None }).unwrap();
            }
            let before = s.state.camera.clone();
            let page = if forward { "pagedown" } else { "pageup" };
            assert!(key(&mut s, page, true, Modifiers::default()).handled);
            assert_ne!(s.state.camera.translation, before.translation);
            assert_eq!(s.state.camera.zoom, before.zoom);
            assert!(!s.state.requests.iter().any(|r| matches!(r.kind, HostRequestKind::AdjacentDrawing { .. })));
            key(&mut s, page, false, Modifiers::default());
        }
    }

    #[test]
    fn zoom_selection_refuses_empty_coverage_and_fits_the_canvas_for_inverted_coverage() {
        let mut s = session(Platform::Gtk);
        select(&mut s, layer_core::Selection::empty());
        assert!(!s.command(CommandId::ZoomSelection).enabled);
        let before = s.state.camera.clone();
        assert!(s.dispatch(UiAction::Invoke { command: CommandId::ZoomSelection }).is_err());
        same_view(&s.state.camera, &before);
        let mut inverted = rectangle([100., 200., 300., 400.]);
        inverted.inverted = true;
        select(&mut s, inverted);
        assert!(s.command(CommandId::ZoomSelection).enabled);
        let selection = s.engine.document().working.selection.clone();
        let checkpoint = s.engine.checkpoint();
        invoke(&mut s, CommandId::FitCanvas);
        let fit = s.state.camera.clone();
        s.dispatch(UiAction::SetZoom { zoom: 3. }).unwrap();
        invoke(&mut s, CommandId::ZoomSelection);
        same_view(&s.state.camera, &fit);
        assert_eq!(s.engine.document().working.selection, selection);
        assert_eq!(s.engine.checkpoint(), checkpoint);
    }

    #[test]
    fn alt_hover_shows_zoom_out_and_pointer_capture_retains_its_original_mode() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::Zoom);
        let alt = Modifiers { alt: true, ..Modifiers::default() };
        assert_eq!(key(&mut s, "Alt_L", true, Modifiers::default()).navigation_cursor, Some(NavigationMode::ZoomOut));
        let before = s.state.camera.zoom;
        pointer(&mut s, ContactPhase::Down, [350., 420.]);
        assert_eq!(key(&mut s, "Alt_L", false, alt).navigation_cursor, Some(NavigationMode::ZoomOut));
        let reply = pointer(&mut s, ContactPhase::Up, [350., 420.]);
        assert!(s.state.camera.zoom < before);
        assert_eq!(reply.navigation_cursor, Some(NavigationMode::Zoom));
        let before = s.state.camera.zoom;
        pointer(&mut s, ContactPhase::Down, [350., 420.]);
        assert_eq!(key(&mut s, "Alt_L", true, Modifiers::default()).navigation_cursor, Some(NavigationMode::Zoom));
        pointer(&mut s, ContactPhase::Up, [350., 420.]);
        assert!(s.state.camera.zoom > before);
        key(&mut s, "Alt_L", false, alt);
    }

    #[test]
    fn parked_drawing_accepts_a_fresh_cycle_key_without_the_old_keyup() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::Hand);
        s.frame(0, 0).unwrap();
        let document = s.engine.document().clone();
        let checkpoint = s.engine.checkpoint();
        let camera = s.state.camera.clone();
        let alt = Modifiers { alt: true, ..Modifiers::default() };
        modifier_keys(&mut s, alt, true);
        assert!(key(&mut s, "pageup", true, alt).handled);
        let request = s.state.requests.iter().find(|r| matches!(r.kind,
            HostRequestKind::AdjacentDrawing { forward: false })).unwrap().id;
        s.dispatch(UiAction::CompleteRequest { id: request, error: None }).unwrap();
        assert!(s.can_park_document());
        s.park_document().unwrap();
        s.replace_renderer(Recorder::default()).unwrap();
        assert!(key(&mut s, "pageup", true, alt).handled);
        assert!(s.state.requests.iter().any(|r| matches!(r.kind,
            HostRequestKind::AdjacentDrawing { forward: false })), "a fresh PageUp must not inherit the old drawing's repeat state");
        assert_eq!(s.engine.document(), &document);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        same_view(&s.state.camera, &camera);
        assert_eq!(s.engine.backend().dabs, 0);
    }

    #[test]
    fn parked_drawing_releases_idle_temporary_navigation_without_switching_tools() {
        for (name, modifiers, mode) in [(" ", Modifiers::default(), NavigationMode::Pan),
            (" ", Modifiers { command: true, ..Modifiers::default() }, NavigationMode::Zoom),
            ("z", Modifiers::default(), NavigationMode::Zoom)] {
            let mut s = session(Platform::Gtk);
            s.frame(0, 0).unwrap();
            let tool = s.layer_interaction.tool;
            let document = s.engine.document().clone();
            let checkpoint = s.engine.checkpoint();
            let camera = s.state.camera.clone();
            modifier_keys(&mut s, modifiers, true);
            assert_eq!(key(&mut s, name, true, modifiers).navigation_cursor, Some(mode));
            assert!(s.can_park_document());
            s.park_document().unwrap();
            s.replace_renderer(Recorder::default()).unwrap();
            assert_eq!(s.input(UiInput::CursorLeave).unwrap().navigation_cursor, None);
            assert_eq!(s.layer_interaction.tool, tool);
            assert_eq!(s.engine.document(), &document);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            same_view(&s.state.camera, &camera);
        }
    }

    #[test]
    fn failed_renderer_keeps_drawing_cycle_commands_available() {
        for (command, forward) in [(CommandId::NextDrawing, true), (CommandId::PreviousDrawing, false)] {
            let mut s = session(Platform::Gtk);
            s.suspend_renderer().unwrap();
            let document = s.engine.document().clone();
            let checkpoint = s.engine.checkpoint();
            let camera = s.state.camera.clone();
            assert!(s.command(CommandId::Drawings).enabled);
            assert!(s.command(command).enabled, "{command:?} must remain available with the drawing selector");
            invoke(&mut s, command);
            assert!(s.state.requests.iter().any(|r| matches!(r.kind,
                HostRequestKind::AdjacentDrawing { forward: direction } if direction == forward)));
            assert_eq!(s.engine.document(), &document);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            same_view(&s.state.camera, &camera);
        }
    }

    #[test]
    fn drawing_cycle_native_bindings_publish_apple_control_tab_and_keep_custom_keys() {
        fn published(s: &UiSession<Recorder>, command: CommandId, menu: ApplicationMenu,
            bindings: serde_json::Value, shortcut: &str) {
            let state = s.command(command);
            let json = serde_json::to_value(&state).unwrap();
            assert_eq!(json["bindings"], bindings, "{:?} {command:?}", s.state().platform);
            assert_eq!(json["shortcut"], shortcut);
            let menu = s.application_menu(menu);
            let item = find_item(&menu.sections, state.label.as_ref()).expect("the application menu contains the command");
            let json = serde_json::to_value(item).unwrap();
            assert_eq!(json["bindings"], bindings);
            assert_eq!(json["hint"], shortcut);
        }
        for platform in [Platform::Mac, Platform::Ios] {
            let mut s = session(platform);
            for (command, shift, page, shortcut) in [
                (CommandId::NextDrawing, false, "pagedown", "⌃+Tab / ⌘+Page Down / Alt+Page Down"),
                (CommandId::PreviousDrawing, true, "pageup", "⌃+Shift+Tab / ⌘+Page Up / Alt+Page Up"),
            ] {
                published(&s, command, ApplicationMenu::Window, serde_json::json!([
                    {"key":"tab","command":false,"shift":shift,"alt":false,"control":true},
                    {"key":page,"command":true,"shift":false,"alt":false},
                    {"key":page,"command":false,"shift":false,"alt":true}
                ]), shortcut);
                assert_eq!(serde_json::to_value(s.state().settings.action_keys(&UiAction::Invoke { command }, platform)).unwrap(), serde_json::json!([
                    {"key":"tab","command":true,"shift":shift,"alt":false},
                    {"key":page,"command":true,"shift":false,"alt":false},
                    {"key":page,"command":false,"shift":false,"alt":true}
                ]));
            }
            let mut settings = s.state().settings.clone();
            for (command, key) in [(CommandId::NextDrawing, "f6"), (CommandId::PreviousDrawing, "f7")] {
                settings.shortcuts.insert(command.shortcut_id(), vec![KeyChord::new(key, Modifiers::default())]);
            }
            s.apply_settings(settings).unwrap();
            for (command, key, label) in [(CommandId::NextDrawing, "f6", "F6"), (CommandId::PreviousDrawing, "f7", "F7")] {
                let keys = serde_json::json!([{"key":key,"command":false,"shift":false,"alt":false}]);
                published(&s, command, ApplicationMenu::Window, keys.clone(), label);
                assert_eq!(serde_json::to_value(&s.state().settings.shortcuts[&command.shortcut_id()]).unwrap(), keys);
            }
            let mut settings = s.state().settings.clone();
            for command in [CommandId::NextDrawing, CommandId::PreviousDrawing] {
                settings.shortcuts.insert(command.shortcut_id(), Vec::new());
            }
            s.apply_settings(settings).unwrap();
            for command in [CommandId::NextDrawing, CommandId::PreviousDrawing] {
                published(&s, command, ApplicationMenu::Window, serde_json::json!([]), "");
            }
            published(&s, CommandId::Undo, ApplicationMenu::Edit,
                serde_json::json!([{"key":"z","command":true,"shift":false,"alt":false}]), "⌘+Z");
        }
    }

    #[test]
    fn drawing_cycle_native_bindings_keep_non_apple_json_and_browser_filtering() {
        for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Windows] {
            let s = session(platform);
            let menu = s.application_menu(ApplicationMenu::Window);
            let previous = if platform == Platform::Gtk { "Shift+Ctrl+Tab / Ctrl+Page Up / Alt+Page Up" } else { "Ctrl+Shift+Tab / Ctrl+Page Up / Alt+Page Up" };
            for (command, shift, page, shortcut) in [
                (CommandId::NextDrawing, false, "pagedown", "Ctrl+Tab / Ctrl+Page Down / Alt+Page Down"),
                (CommandId::PreviousDrawing, true, "pageup", previous),
            ] {
                let bindings = serde_json::json!([
                    {"key":"tab","command":true,"shift":shift,"alt":false},
                    {"key":page,"command":true,"shift":false,"alt":false},
                    {"key":page,"command":false,"shift":false,"alt":true}
                ]);
                let state = s.command(command);
                assert_eq!(serde_json::to_value(&state).unwrap()["bindings"], bindings, "{platform:?} {command:?}");
                let item = find_item(&menu.sections, state.label.as_ref()).expect("the Window menu contains drawing cycle commands");
                let menu_json = serde_json::to_value(item).unwrap();
                if platform == Platform::Web {
                    assert_eq!(menu_json["bindings"], serde_json::json!([{"key":page,"command":false,"shift":false,"alt":true}]));
                    let label = if shift { "Alt+Page Up" } else { "Alt+Page Down" };
                    assert_eq!(state.shortcut, label);
                    assert_eq!(menu_json["hint"], label);
                } else {
                    assert_eq!(menu_json["bindings"], bindings);
                    assert_eq!(state.shortcut, shortcut);
                    assert_eq!(menu_json["hint"], shortcut);
                }
            }
            assert_eq!(serde_json::to_value(s.command(CommandId::Undo)).unwrap()["bindings"],
                serde_json::json!([{"key":"z","command":true,"shift":false,"alt":false}]));
        }
    }

    #[test]
    fn keep_canvas_upright_turn_table_and_far_off_centre_clamping() {
        let angle_close = |a: f32, b: f32| {
            let d = a - b;
            (d.cos() - 1.0).abs() < 1e-4 && d.sin().abs() < 1e-4
        };
        let doc_size = [1200u32, 800];
        let make = |portrait: [u32; 2], keep_upright: bool| {
            let mut s = UiSession::new(
                Recorder::default(),
                Document::new(
                    layer_core::PortableId::random(),
                    doc_size[0],
                    doc_size[1],
                    layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
                ),
                portrait,
                Platform::Android,
            )
            .unwrap();
            s = launched(s);
            let logical = portrait.map(|side| side as f32);
            let phone = crate::phone_window(logical);
            let _ = s.set_device_class(if phone { crate::DeviceClass::Phone } else { crate::DeviceClass::Tablet });
            s.set_viewport(logical, portrait).unwrap();
            assert_eq!(s.phone_layout().is_some(), phone);
            s.mutate_session(|m| m.workspace.layout.keep_canvas_upright = Some(keep_upright)).unwrap();
            s
        };

        let (phone, tablet) = ([400u32, 800], [800u32, 1600]);
        for (portrait, switched_on) in [(phone, false), (phone, true), (tablet, false), (tablet, true)] {
            let landscape = [portrait[1], portrait[0]];
            let keep_upright = switched_on && portrait == tablet;
            for turns in [1u32, 2, 3] {
                let back = (4 - turns) % 4;
                let turned_vp = if turns % 2 == 1 { landscape } else { portrait };
                for case in ["fitted", "zoomed_moved", "turned_30", "flipped_fitted", "flipped_moved", "both_locks_fitted", "both_locks_moved"] {
                    let mut s = make(portrait, switched_on);
                    let expect_refit = matches!(case, "fitted" | "flipped_fitted" | "both_locks_fitted");
                    match case {
                        "fitted" => {}
                        "zoomed_moved" => {
                            s.dispatch(UiAction::SetZoom { zoom: 1.8 }).unwrap();
                            s.gesture([200., 400.], [245., 370.], 1., 0.).unwrap();
                        }
                        "turned_30" => {
                            s.dispatch(UiAction::SetRotation { rotation: 30_f32.to_radians() }).unwrap();
                        }
                        "flipped_fitted" => {
                            invoke(&mut s, CommandId::FlipHorizontal);
                        }
                        "flipped_moved" => {
                            s.dispatch(UiAction::SetZoom { zoom: 1.5 }).unwrap();
                            s.gesture([200., 400.], [230., 360.], 1., 0.).unwrap();
                            invoke(&mut s, CommandId::FlipHorizontal);
                            invoke(&mut s, CommandId::FlipVertical);
                        }
                        "both_locks_fitted" => {
                            s.dispatch(UiAction::SetZoomLocked { locked: true }).unwrap();
                            s.dispatch(UiAction::SetRotationLocked { locked: true }).unwrap();
                        }
                        "both_locks_moved" => {
                            s.dispatch(UiAction::SetZoom { zoom: 1.6 }).unwrap();
                            s.dispatch(UiAction::SetRotation { rotation: 20_f32.to_radians() }).unwrap();
                            s.gesture([200., 400.], [235., 380.], 1., 0.).unwrap();
                            s.dispatch(UiAction::SetZoomLocked { locked: true }).unwrap();
                            s.dispatch(UiAction::SetRotationLocked { locked: true }).unwrap();
                        }
                        _ => unreachable!(),
                    }
                    let cam0 = s.state.camera.clone();
                    let c0 = cam0.surface_to_document64([portrait[0] as f64 * 0.5, portrait[1] as f64 * 0.5]);

                    s.set_viewport_rotated([turned_vp[0] as f32, turned_vp[1] as f32], turned_vp, turns).unwrap();
                    let cam1 = s.state.camera.clone();
                    let c1 = cam1.surface_to_document64([turned_vp[0] as f64 * 0.5, turned_vp[1] as f64 * 0.5]);
                    assert!(!s.animating_view(), "keep={keep_upright} turns={turns} {case}: instant");
                    assert_eq!(cam1.flipped, cam0.flipped, "keep={keep_upright} turns={turns} {case}: flips");
                    assert_eq!((cam1.zoom_locked, cam1.rotation_locked), (cam0.zoom_locked, cam0.rotation_locked));
                    if keep_upright {
                        assert!(angle_close(cam1.rotation, cam0.rotation), "keep=true turns={turns} {case}: rotation {} vs {}", cam1.rotation, cam0.rotation);
                        if expect_refit && turns % 2 == 1 {
                            let mut want = cam1.clone();
                            want.fit_document(doc_size, want.fit);
                            assert!((cam1.zoom - want.zoom).abs() < 1e-4, "keep=true turns={turns} {case}: fitted zoom {} vs {}", cam1.zoom, want.zoom);
                            assert!((cam1.translation[0] - want.translation[0]).abs() < 0.05 && (cam1.translation[1] - want.translation[1]).abs() < 0.05);
                        } else {
                            assert!((cam1.zoom - cam0.zoom).abs() < 1e-5, "keep=true turns={turns} {case}: zoom {} vs {}", cam1.zoom, cam0.zoom);
                            assert!((c1[0] - c0[0]).abs() < 0.1 && (c1[1] - c0[1]).abs() < 0.1, "keep=true turns={turns} {case}: centre {c0:?} -> {c1:?}");
                        }
                    } else {
                        let want_rot = cam0.rotation - (turns as f32) * std::f32::consts::FRAC_PI_2;
                        assert!(angle_close(cam1.rotation, want_rot), "keep=false turns={turns} {case}: rotation {} vs {want_rot}", cam1.rotation);
                        assert!((cam1.zoom - cam0.zoom).abs() < 1e-5, "keep=false turns={turns} {case}: zoom");
                        assert!((c1[0] - c0[0]).abs() < 0.1 && (c1[1] - c0[1]).abs() < 0.1, "keep=false turns={turns} {case}: centre {c0:?} -> {c1:?}");
                    }

                    s.set_viewport_rotated([portrait[0] as f32, portrait[1] as f32], portrait, back).unwrap();
                    let cam2 = s.state.camera.clone();
                    let c2 = cam2.surface_to_document64([portrait[0] as f64 * 0.5, portrait[1] as f64 * 0.5]);
                    assert!(angle_close(cam2.rotation, cam0.rotation), "return keep={keep_upright} turns={turns} {case}");
                    assert_eq!(cam2.flipped, cam0.flipped);
                    assert!((cam2.zoom - cam0.zoom).abs() < 1e-5, "return zoom keep={keep_upright} turns={turns} {case}");
                    if expect_refit {
                        assert!((cam2.translation[0] - cam0.translation[0]).abs() < 0.05 && (cam2.translation[1] - cam0.translation[1]).abs() < 0.05,
                            "exact return keep={keep_upright} turns={turns} {case}: {:?} vs {:?}", cam2.translation, cam0.translation);
                    } else {
                        assert!((c2[0] - c0[0]).abs() < 0.1 && (c2[1] - c0[1]).abs() < 0.1, "return centre keep={keep_upright} turns={turns} {case}");
                    }
                }
            }
        }

        let mut far = UiSession::new(
            Recorder::default(),
            Document::new(
                layer_core::PortableId::random(),
                100,
                100,
                layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
            ),
            tablet,
            Platform::Android,
        )
        .unwrap();
        far = launched(far);
        let _ = far.set_device_class(crate::DeviceClass::Tablet);
        far.set_viewport([800., 1600.], tablet).unwrap();
        invoke(&mut far, CommandId::ZenMode);
        far.mutate_session(|m| m.workspace.layout.keep_canvas_upright = Some(true)).unwrap();
        far.dispatch(UiAction::SetZoom { zoom: 1.0 }).unwrap();
        let before = layer_core::Affine64(far.state.camera.document_to_surface().map(f64::from)).map([50., 50.]);
        far.gesture([before[0] as f32, before[1] as f32], [400., 1400.], 1., 0.).unwrap();
        far.set_viewport_rotated([1600., 800.], [1600, 800], 1).unwrap();
        assert!(angle_close(far.state.camera.rotation, 0.0), "keep_canvas_upright keeps angle on far off-centre turn");
        assert!((far.state.camera.zoom - 1.0).abs() < 1e-5);
        assert_canvas_shown(&far, "far off-centre canvas stays in view with keep_canvas_upright");

        let mut asym = UiSession::new(
            Recorder::default(),
            Document::new(
                layer_core::PortableId::random(),
                doc_size[0],
                doc_size[1],
                layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
            ),
            [1000, 600],
            Platform::Android,
        )
        .unwrap();
        asym = launched(asym);
        let _ = asym.set_device_class(crate::DeviceClass::Tablet);
        let paint = WorkspacePreset::Illustrator.layout(Platform::Android);
        asym.restore_workspace_layout(&paint, crate::LayoutChange::Starting).unwrap();
        asym.set_viewport([1000., 600.], [1000, 600]).unwrap();
        assert!(asym.state.workspace.layout.keep_canvas_upright());
        let wa0 = asym.state.camera.work_area;
        assert!(
            (wa0[0] - (1000.0 - wa0[0] - wa0[2])).abs() > 20.0
                && (wa0[1] - (600.0 - wa0[1] - wa0[3])).abs() > 50.0,
            "Paint work_area is asymmetric: {wa0:?}",
        );
        assert!(asym.state.camera.fits(doc_size));
        let cam_asym0 = asym.state.camera.clone();
        asym.mutate_session(|m| m.workspace.layout.bottom_inset = 80.0).unwrap();
        asym.set_viewport_rotated([1000., 600.], [1000, 600], 2).unwrap();
        assert_ne!(asym.state.camera.work_area, wa0);
        assert!(angle_close(asym.state.camera.rotation, cam_asym0.rotation));
        assert!(asym.state.camera.fits(doc_size), "same-size 180 turn with shifted asymmetric work_area refits a fitted drawing");
        assert!((asym.state.camera.translation[1] - cam_asym0.translation[1]).abs() > 1.0);
        asym.mutate_session(|m| m.workspace.layout.bottom_inset = 0.0).unwrap();
        asym.set_viewport_rotated([1000., 600.], [1000, 600], 2).unwrap();
        assert!((asym.state.camera.zoom - cam_asym0.zoom).abs() < 1e-5);
        assert!(
            (asym.state.camera.translation[0] - cam_asym0.translation[0]).abs() < 0.05
                && (asym.state.camera.translation[1] - cam_asym0.translation[1]).abs() < 0.05,
        );

        let mut toggle = make(tablet, false);
        toggle.set_viewport_rotated([1600., 800.], [1600, 800], 1).unwrap();
        let sideways = toggle.state.camera.clone();
        invoke(&mut toggle, CommandId::KeepCanvasUpright);
        assert_eq!(toggle.state.camera, sideways, "toggling KeepCanvasUpright changes nothing on screen");
        toggle.set_viewport_rotated([800., 1600.], tablet, 3).unwrap();
        assert!(angle_close(toggle.state.camera.rotation, sideways.rotation), "next turn follows new KeepCanvasUpright value");
    }

    #[test]
    fn half_turn_with_keep_canvas_upright_cancels_sheet_and_late_trackpad_pinch() {
        for (size, device, view_turn) in [
            ([390u32, 844], crate::DeviceClass::Phone, std::f32::consts::PI),
            ([800, 1200], crate::DeviceClass::Tablet, 0.),
        ] {
            let logical = size.map(|side| side as f32);
            let mut s = session(Platform::Android);
            let _ = s.set_device_class(device);
            s.set_viewport(logical, size).unwrap();
            s.mutate_session(|m| m.workspace.layout.keep_canvas_upright = Some(true)).unwrap();
            s.dispatch(UiAction::SetZoom { zoom: 1.5 }).unwrap();
            let turned = |after: f32, before: f32| ((after - before + view_turn).cos() - 1.0).abs() < 1e-4;

            if device == crate::DeviceClass::Phone {
                s.dispatch(UiAction::Phone { action: crate::PhoneAction::Panel { panel: Panel::Layers } }).unwrap();
                assert!(s.state.customization.drawer.is_some());
            }
            let turn_gen = s.state.phone.turn_generation;
            let upright = s.state.camera.rotation;
            s.set_viewport_rotated(logical, size, 2).unwrap();
            assert!(s.state.customization.drawer.is_none(), "{device:?}: 180 turn closes the phone sheet");
            assert_eq!(s.state.phone.turn_generation, turn_gen + u64::from(device == crate::DeviceClass::Phone));
            assert!(turned(s.state.camera.rotation, upright), "{device:?}: 180 turn");

            let mut hover = event(&s, 5, PenPhase::Hover, 0.);
            hover.surface_position = Point { x: 240., y: 310. };
            s.cursor_input(Some(hover));
            s.begin_indirect_pinch(5, true);
            let center = logical.map(|side| side * 0.5);
            s.update_indirect_pinch(center, center, 0.7, 0.7, 0., 6).unwrap();
            assert!(s.navigation.indirect_pinch.is_some());
            let before = s.state.camera.rotation;
            let doc_under = s.state.camera.input_transform().map(s.cursor.event.unwrap().surface_position);
            s.set_viewport_rotated(logical, size, 2).unwrap();
            assert!(turned(s.state.camera.rotation, before), "{device:?}: 180 turn during a pinch");
            let after_under = s.state.camera.input_transform().map(s.cursor.event.unwrap().surface_position);
            assert!((doc_under.x - after_under.x).hypot(doc_under.y - after_under.y) < 0.1);
            assert!(s.navigation.indirect_pinch.is_none(), "{device:?}: 180 turn clears the indirect pinch");
            assert!(s.finish_indirect_pinch(7, 7, false).is_none(), "{device:?}: late pinch end after the turn must be ignored");
            assert!(!s.animating_view());
        }
    }
}
