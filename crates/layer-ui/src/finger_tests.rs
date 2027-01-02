fn finger_session() -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    edit_preference(&mut s, PreferenceId::FingerDrawing, PreferenceValue::Choice(1));
    s
}
fn finger_sample(s: &mut UiSession<Recorder>, id: u64, phase: ContactPhase, position: [f32; 2], ms: u64) -> InputReply {
    let time_ns = 1_000_000_000 + ms * 1_000_000;
    let reply = s.input(pointer_input(id, phase, PointerKind::Touch, PointerButton::Primary, position, time_ns)).unwrap();
    if reply.paint {
        let event = PenEvent { device_id: 1000 + id, sequence: 0, timestamp_ns: time_ns,
            surface_position: Point { x: position[0], y: position[1] }, tool: ToolKind::Finger,
            phase: pen_phase(phase), ..event(s, 0, pen_phase(phase), 1.) };
        s.pen(event);
    }
    reply
}
fn canvas_hold_ns(s: &UiSession<Recorder>) -> u64 {
    contact_gestures::SingleHold::Settling.duration_ns(s.touch_policy().into())
}
fn finger_frames(s: &mut UiSession<Recorder>, ms: u64) {
    for tick in 0..4 {
        let time = 1_000_000_000 + (ms + tick) * 1_000_000;
        s.frame(time, time).unwrap();
    }
}

#[test]
fn finger_policy_uses_device_class_independently_of_window_and_persists_modes() {
    for device in [DeviceClass::Desktop, DeviceClass::Phone, DeviceClass::Tablet] {
        for mode in FingerDrawing::ALL {
            for seen in [false, true] {
                let mut s = session(Platform::Gtk);
                s.set_device_class(device);
                s.state.settings.finger_drawing = mode;
                s.state.settings.pen_seen = seen;
                for viewport in [[320, 568], [891, 412], [1000, 1000]] {
                    s.set_viewport(viewport.map(|v| v as f32), viewport).unwrap();
                    assert_eq!(s.finger_drawing(), matches!(mode, FingerDrawing::On | FingerDrawing::Eraser | FingerDrawing::Lasso | FingerDrawing::Blend)
                        || (mode == FingerDrawing::Auto && device != DeviceClass::Desktop && !seen));
                }
                let restored = Settings::restore(&serde_json::to_string(&s.state.settings).unwrap());
                assert_eq!((restored.finger_drawing, restored.pen_seen), (mode, seen));
            }
        }
    }
    let mut gtk = session(Platform::Gtk);
    gtk.set_viewport([320., 568.], [320, 568]).unwrap();
    assert_eq!(gtk.state.settings.finger_drawing, FingerDrawing::Auto);
    assert!(!gtk.finger_drawing());
}

#[test]
fn drawing_activation_keeps_the_windows_device_class_without_contacts() {
    for platform in Platform::ALL {
        for device in [DeviceClass::Desktop, DeviceClass::Phone, DeviceClass::Tablet] {
            let mut previous = session(platform);
            previous.set_device_class(device);
            finger_sample(&mut previous, 1, ContactPhase::Down, [250., 300.], 10);
            for initial in [DeviceClass::Desktop, DeviceClass::Phone, DeviceClass::Tablet] {
                let mut next = session(platform);
                next.set_device_class(initial);
                next.inherit_window_state(&previous).unwrap();
                assert_eq!(next.finger.device, device, "{platform:?}/{device:?}/{initial:?}");
                assert_eq!(next.finger_drawing(), previous.finger_drawing());
                assert!(!next.finger.recognizing());
                assert!(next.finger.raw.is_none());
            }
        }
    }
}

#[test]
fn finger_on_starts_immediately_and_finishes_once_while_off_keeps_gestures() {
    for mode in [FingerDrawing::On, FingerDrawing::Off, FingerDrawing::MoveCanvas] {
        let mut s = finger_session();
        s.state.settings.finger_drawing = mode;
        let before = s.engine.checkpoint();
        let camera = s.state.camera.clone();
        let down = finger_sample(&mut s, 1, ContactPhase::Down, [250., 300.], 10);
        finger_frames(&mut s, 12);
        assert_eq!(down.paint, mode == FingerDrawing::On);
        assert_eq!(s.engine.has_active_stroke(), mode == FingerDrawing::On);
        finger_sample(&mut s, 1, ContactPhase::Move, [450., 300.], 30);
        assert_eq!(s.state.camera != camera, mode == FingerDrawing::MoveCanvas, "{mode:?}");
        finger_sample(&mut s, 1, ContactPhase::Up, [450., 300.], 40);
        finger_frames(&mut s, 42);
        assert_eq!(s.engine.metrics().committed_strokes, u64::from(mode == FingerDrawing::On));
        assert_eq!(s.engine.checkpoint() != before, mode == FingerDrawing::On);
        assert!(!s.state.settings.pen_seen);
        if mode == FingerDrawing::On {
            invoke(&mut s, CommandId::Undo);
            assert_eq!(s.engine.checkpoint(), before);
        }
    }
}

#[test]
fn finger_second_contact_withdraws_before_navigation_without_touching_history() {
    let mut s = finger_session();
    let before = s.engine.document().artwork.clone();
    let checkpoint = s.engine.checkpoint();
    let camera = s.state.camera.view();
    finger_sample(&mut s, 1, ContactPhase::Down, [250., 300.], 10);
    finger_sample(&mut s, 1, ContactPhase::Move, [350., 300.], 30);
    finger_frames(&mut s, 32);
    assert!(s.engine.has_active_stroke());
    assert_eq!(s.canvas_cursor().map(|cursor| cursor.center), Some([350., 300.]));
    let second = finger_sample(&mut s, 2, ContactPhase::Down, [500., 400.], 60);
    assert!(second.cancel_paint && !second.paint);
    assert!(s.canvas_cursor().is_none());
    finger_sample(&mut s, 1, ContactPhase::Move, [400., 350.], 80);
    finger_sample(&mut s, 2, ContactPhase::Move, [550., 450.], 90);
    finger_sample(&mut s, 1, ContactPhase::Up, [400., 350.], 110);
    finger_sample(&mut s, 2, ContactPhase::Up, [550., 450.], 120);
    finger_frames(&mut s, 122);
    assert!(s.canvas_cursor().is_none());
    assert_eq!(s.engine.document().artwork, before);
    assert_eq!(s.engine.checkpoint(), checkpoint);
    assert_eq!(s.engine.metrics().committed_strokes, 0);
    assert_ne!(s.state.camera.view(), camera);
}

#[test]
fn finger_paint_contacts_place_the_cursor_and_follow_the_brush_outline() {
    let tools = [
        ("Pen", CommandId::Pen, ColorSlot::Foreground, false),
        ("Eraser", CommandId::Eraser, ColorSlot::Foreground, true),
        ("transparent color", CommandId::Pen, ColorSlot::Transparent, true),
        ("Blend", CommandId::Blend, ColorSlot::Foreground, true),
        ("Liquify", CommandId::Liquify, ColorSlot::Foreground, true),
        ("Clone", CommandId::Clone, ColorSlot::Foreground, true),
        ("Heal", CommandId::Heal, ColorSlot::Foreground, true),
        ("Spot Heal", CommandId::SpotHeal, ColorSlot::Foreground, true),
    ];
    for (tool, command, slot, keeps_outline) in tools {
        for end in [ContactPhase::Up, ContactPhase::Cancel] {
            let mut s = finger_session();
            invoke(&mut s, command);
            s.dispatch(UiAction::Color { action: ColorAction::Select { slot } }).unwrap();
            finger_sample(&mut s, 1, ContactPhase::Down, [250., 300.], 10);
            finger_sample(&mut s, 1, ContactPhase::Move, [350., 300.], 30);
            for outline in BrushOutline::CHOICES {
                s.state.settings.brush_outline = outline;
                let context = format!("{tool} {outline:?}");
                let cursor = s.canvas_cursor().expect(&context);
                assert_eq!((cursor.center, cursor.mode), ([350., 300.], CursorShape::None), "{context}");
                let drawn = match outline {
                    BrushOutline::Always => true,
                    BrushOutline::HideWhilePainting => keeps_outline,
                    BrushOutline::Never => false,
                };
                assert_eq!(cursor.segments.iter().any(|segment| segment.marker == 0.), drawn, "{context}");
            }
            finger_sample(&mut s, 1, end, [350., 300.], 40);
            assert!(s.canvas_cursor().is_none(), "{tool} {end:?}");
        }
    }
}

#[test]
fn a_finger_that_does_not_paint_leaves_the_canvas_cursor_to_the_pen() {
    for mode in [FingerDrawing::Off, FingerDrawing::MoveCanvas] {
        for hovering in [false, true] {
            let mut s = finger_session();
            s.state.settings.finger_drawing = mode;
            if hovering { s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.))); }
            let hover = s.canvas_cursor().map(|cursor| cursor.center);
            assert_eq!(hover.is_some(), hovering);
            assert!(!finger_sample(&mut s, 1, ContactPhase::Down, [250., 300.], 10).paint);
            finger_sample(&mut s, 1, ContactPhase::Move, [260., 300.], 20);
            assert_ne!(s.canvas_cursor().map(|cursor| cursor.center), Some([260., 300.]), "{mode:?}");
            finger_sample(&mut s, 1, ContactPhase::Up, [260., 300.], 30);
            assert_eq!(s.canvas_cursor().map(|cursor| cursor.center), hover, "{mode:?}");
        }
    }
}

#[test]
fn finger_hold_withdraws_the_stroke_before_starting_the_picker() {
    for ready in [false, true] {
        for rendered in [false, true] {
            for mode in [FingerDrawing::On, FingerDrawing::Off, FingerDrawing::MoveCanvas] {
                let mut s = finger_session();
                s.state.settings.finger_drawing = mode;
                s.renderer_mut().painting_unready = !ready;
                let checkpoint = s.engine.checkpoint();
                finger_sample(&mut s, 1, ContactPhase::Down, [250., 300.], 10);
                if rendered { finger_frames(&mut s, 12); }
                let due = 1_010_000_000 + canvas_hold_ns(&s);
                s.frame(due - 1, due - 1).unwrap();
                assert!(s.color_picker_overlay().is_none());
                let change = s.frame(due, due).unwrap();
                assert_eq!(change.cancel_finger, (mode == FingerDrawing::On).then_some(1), "{mode:?}, ready={ready}, rendered={rendered}");
                assert_eq!(s.frame(due + 1, due + 1).unwrap().cancel_finger, None);
                assert!(s.color_picker_overlay().is_some(), "{mode:?}, ready={ready}, rendered={rendered}");
                finger_sample(&mut s, 1, ContactPhase::Up, [250., 300.], 600);
                s.renderer_mut().painting_unready = false;
                finger_frames(&mut s, 602);
                assert_eq!(s.engine.checkpoint(), checkpoint);
                assert_eq!(s.engine.metrics().committed_strokes, 0);
            }
        }
    }
}

#[test]
fn withdrawn_finger_raw_samples_cannot_operate_the_held_picker() {
    for delivered in [false, true] {
        let mut s = finger_session();
        let checkpoint = s.engine.checkpoint();
        let position = [250., 300.];
        let raw = PenEvent { tool: ToolKind::Finger, timestamp_ns: 1_010_000_000,
            surface_position: Point { x: position[0], y: position[1] }, ..event(&s, 1, PenPhase::Down, 1.) };
        assert!(s.input(pointer_input(1, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, position, raw.timestamp_ns)).unwrap().paint);
        if delivered { s.pen(raw); finger_frames(&mut s, 12); }
        let due = raw.timestamp_ns + canvas_hold_ns(&s);
        assert_eq!(s.frame(due, due).unwrap().cancel_finger, Some(1));
        assert!(s.color_picker_overlay().is_some());
        for phase in [PenPhase::Move, PenPhase::Up, PenPhase::Cancel] {
            assert!(s.filter_pen(PenEvent { phase, ..raw }).is_some());
        }
        if !delivered { s.pen(raw); }
        for phase in [PenPhase::Move, PenPhase::Cancel] { s.pen(PenEvent { phase, ..raw }); }
        finger_frames(&mut s, 550);
        assert!(s.color_picker_overlay().is_some(), "delivered={delivered}");
        picker_reply(&mut s, [1.; 4]);
        finger_sample(&mut s, 1, ContactPhase::Up, position, 600);
        finger_frames(&mut s, 602);
        assert!(s.eyedropper.picking.previous.is_none());
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(s.engine.metrics().committed_strokes, 0);
        assert!(finger_sample(&mut s, 2, ContactPhase::Down, position, 650).paint);
        finger_sample(&mut s, 2, ContactPhase::Cancel, position, 660);
    }
}

#[test]
fn finger_pen_wins_and_rejected_fingers_wait_for_lift() {
    let mut s = finger_session();
    finger_sample(&mut s, 1, ContactPhase::Down, [250., 300.], 10);
    finger_frames(&mut s, 12);
    let reply = s.input(pointer_input(7, ContactPhase::Down, PointerKind::Pen, PointerButton::Primary, [400., 400.], 1_100_000_000)).unwrap();
    assert!(reply.paint && reply.cancel_paint);
    s.pen(PenEvent { device_id: 7, sequence: 0, timestamp_ns: 1_100_000_000, ..event(&s, 0, PenPhase::Down, 1.) });
    let palm = finger_sample(&mut s, 2, ContactPhase::Down, [550., 400.], 120);
    assert!(palm.handled && !palm.paint);
    finger_frames(&mut s, 122);
    assert!(s.state.settings.pen_seen);
    s.input(pointer_input(7, ContactPhase::Up, PointerKind::Pen, PointerButton::Primary, [450., 400.], 1_200_000_000)).unwrap();
    s.pen(PenEvent { device_id: 7, sequence: 0, timestamp_ns: 1_200_000_000, ..event(&s, 0, PenPhase::Up, 1.) });
    finger_frames(&mut s, 202);
    assert_eq!(s.engine.metrics().committed_strokes, 1);
    for id in [1, 2] {
        assert!(!finger_sample(&mut s, id, ContactPhase::Move, [650., 400.], 220).paint);
    }
    assert!(finger_sample(&mut s, 3, ContactPhase::Down, [300., 500.], 230).paint);
    finger_sample(&mut s, 3, ContactPhase::Up, [300., 500.], 240);
    for id in [1, 2] { finger_sample(&mut s, id, ContactPhase::Up, [650., 400.], 250); }
    finger_frames(&mut s, 252);
    assert_eq!(s.engine.metrics().committed_strokes, 2);
    assert!(finger_sample(&mut s, 1, ContactPhase::Down, [250., 300.], 260).paint);
    finger_sample(&mut s, 1, ContactPhase::Cancel, [250., 300.], 270);
}

#[test]
fn finger_strokes_use_full_pressure_at_shared_admission() {
    let contacts = |tool, pressure| {
        let mut s = finger_session();
        for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] {
            s.pen(PenEvent { tool, ..event(&s, sequence, phase, pressure) });
        }
        finger_frames(&mut s, 40);
        assert!(s.renderer_mut().dabs > 0);
        s.renderer_mut().recorded_dabs.iter().map(|dab| dab.contact[0]).collect::<Vec<_>>()
    };
    assert_eq!(contacts(ToolKind::Finger, 0.3), contacts(ToolKind::Finger, 1.));
    assert_ne!(contacts(ToolKind::Pen, 0.3), contacts(ToolKind::Pen, 1.));
    let mut s = finger_session();
    assert!(s.filter_pen(PenEvent { tool: ToolKind::Finger, ..event(&s, 1, PenPhase::Down, f32::NAN) }).is_none());
    let down = PenEvent { tool: ToolKind::Finger, ..event(&s, 2, PenPhase::Down, 0.3) };
    assert_eq!(s.filter_pen(down).unwrap().pressure, 1.);
    assert_eq!(s.take_pen_cancel(down.device_id, down.tool).unwrap().pressure, 1.);
}

#[test]
fn unclassified_pen_paints_without_disabling_finger_auto() {
    for command in [None, Some(CommandId::RectangleSelect)] {
        for unclassified in [false, true] {
            let mut s = session(Platform::Android);
            s.set_device_class(DeviceClass::Tablet);
            if let Some(command) = command { invoke(&mut s, command); }
            let flags = if unclassified { SampleFlags::UNCLASSIFIED } else { SampleFlags::PRIMARY };
            s.pen(PenEvent { flags, ..event(&s, 1, PenPhase::Hover, 0.) });
            finger_frames(&mut s, 10);
            assert!(!s.state.settings.pen_seen);
            for (sequence, phase) in [(2, PenPhase::Down), (3, PenPhase::Move), (4, PenPhase::Up)] {
                let mut sample = event(&s, sequence, phase, 0.7);
                sample.surface_position.y += sequence as f32 * 20.;
                s.pen(PenEvent { flags, ..sample });
            }
            finger_frames(&mut s, 40);
            assert_eq!(s.state.settings.pen_seen, !unclassified, "{command:?}/{unclassified}");
            assert_eq!(s.finger_drawing(), unclassified);
            if command.is_none() { assert!(s.renderer_mut().dabs > 0); }
            else { assert!(s.has_selection()); }
        }
    }
}

#[test]
fn finger_pen_seen_requires_authentic_admission_and_survives_broadcast_and_restart() {
    for tool in [ToolKind::Pen, ToolKind::Eraser, ToolKind::Brush, ToolKind::Pencil, ToolKind::Airbrush, ToolKind::Unknown, ToolKind::Finger, ToolKind::Mouse] {
        for (phase, through_filter) in [(PenPhase::Up, true), (PenPhase::Cancel, true), (PenPhase::Cancel, false)] {
            let mut s = session(Platform::Gtk);
            s.set_device_class(DeviceClass::Tablet);
            s.renderer_mut().painting_unready = phase == PenPhase::Cancel;
            s.pen(PenEvent { tool, ..event(&s, 1, PenPhase::Hover, 0.) });
            finger_frames(&mut s, 10);
            assert!(!s.state.settings.pen_seen);
            s.pen(PenEvent { tool, ..event(&s, 2, PenPhase::Down, 1.) });
            let terminal = PenEvent { tool, ..event(&s, 3, phase, 1.) };
            if through_filter { s.pen(terminal); } else { s.admit_pen(terminal); }
            assert!(!s.state.settings.pen_seen);
            s.renderer_mut().painting_unready = false;
            finger_frames(&mut s, 40);
            let expected = tool.is_pen() && through_filter;
            assert_eq!(s.state.settings.pen_seen, expected, "{tool:?}/{phase:?}/{through_filter}");
            if expected {
                let saved = s.state.requests.iter().rev().find_map(|request| match &request.kind {
                    HostRequestKind::SaveSettings { settings } => Some(settings.clone()), _ => None,
                }).unwrap();
                for restarted in [false, true] {
                    let mut other = session(Platform::Gtk);
                    other.set_device_class(DeviceClass::Tablet);
                    let saved = if restarted { Box::new(Settings::restore(&serde_json::to_string(&saved).unwrap())) } else { saved.clone() };
                    other.dispatch(UiAction::RestoreSettings { settings: saved }).unwrap();
                    assert!(other.state.settings.pen_seen);
                    assert!(!other.finger_drawing());
                }
            }
        }
    }
    let mut locked = session(Platform::Gtk);
    layer(&mut locked, LayerAction::Lock { id: 1, value: true });
    locked.pen(event(&locked, 1, PenPhase::Down, 1.));
    locked.pen(event(&locked, 2, PenPhase::Up, 1.));
    finger_frames(&mut locked, 30);
    assert!(!locked.state.settings.pen_seen);
}

#[test]
fn finger_cancellation_preserves_artwork_for_drawing_discrete_and_navigation_tools() {
    for tool in [LayerCanvasTool::Paint, LayerCanvasTool::Region { fill: true, source: RegionSource::Visible },
        LayerCanvasTool::Gradient { shape: layer_core::GradientShape::default() }, LayerCanvasTool::LassoFill,
        LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline },
        LayerCanvasTool::Selection { kind: SelectionTool::Rectangle }, LayerCanvasTool::Selection { kind: SelectionTool::Ellipse },
        LayerCanvasTool::Selection { kind: SelectionTool::Polygon }] {
        let mut s = finger_session();
        s.object_tool(tool).unwrap();
        let before = s.engine.document().artwork.clone();
        let checkpoint = s.engine.checkpoint();
        finger_sample(&mut s, 1, ContactPhase::Down, [250., 300.], 10);
        finger_sample(&mut s, 1, ContactPhase::Move, [350., 350.], 30);
        finger_frames(&mut s, 32);
        assert!(!finger_sample(&mut s, 2, ContactPhase::Down, [500., 400.], 60).paint, "{tool:?}");
        finger_sample(&mut s, 1, ContactPhase::Up, [350., 350.], 90);
        finger_sample(&mut s, 2, ContactPhase::Up, [500., 400.], 110);
        finger_frames(&mut s, 112);
        assert_eq!(s.engine.document().artwork, before, "{tool:?}");
        assert_eq!(s.engine.checkpoint(), checkpoint, "{tool:?}");
    }
}

#[test]
fn finger_withdrawal_preserves_a_preexisting_polygon_or_vector_path_draft() {
    for vector in [false, true] {
        let mut s = if vector { vector_session().0 } else { finger_session() };
        s.state.settings.finger_drawing = FingerDrawing::On;
        s.object_tool(if vector { LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } }
            else { LayerCanvasTool::Selection { kind: SelectionTool::Polygon } }).unwrap();
        let first = s.state.camera.input_transform().map(Point { x: 200., y: 300. });
        for (i, at) in [[200., 300.], [400., 300.], [400., 500.]].into_iter().enumerate() {
            finger_sample(&mut s, 1, ContactPhase::Down, at, 10 + i as u64 * 100);
            finger_sample(&mut s, 1, ContactPhase::Up, at, 20 + i as u64 * 100);
        }
        let before = s.engine.document().artwork.clone();
        let checkpoint = s.engine.checkpoint();
        let old_path = s.layer_interaction.path.clone();
        let preview = s.engine.backend().vector_preview.clone();
        finger_sample(&mut s, 1, ContactPhase::Down, [200., 300.], 400);
        let closing_revision = s.engine.backend().vector_preview.as_ref().map(|preview| preview.revision);
        assert!(finger_sample(&mut s, 2, ContactPhase::Down, [600., 600.], 410).cancel_paint);
        if vector {
            let restored = s.engine.backend().vector_preview.as_ref().unwrap();
            assert_eq!(restored.paths, preview.unwrap().paths);
            assert!(restored.revision > closing_revision.unwrap());
        }
        finger_sample(&mut s, 1, ContactPhase::Up, [200., 300.], 430);
        finger_sample(&mut s, 2, ContactPhase::Up, [600., 600.], 450);
        finger_frames(&mut s, 452);
        assert_eq!(s.engine.document().artwork, before);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(s.layer_interaction.path, old_path);
        if vector { assert!(s.vector_paths.drafting()); }
        let close = surface_at(&s, [f64::from(first.x), f64::from(first.y)]);
        finger_sample(&mut s, 1, ContactPhase::Down, [close.x, close.y], 600);
        finger_sample(&mut s, 1, ContactPhase::Up, [close.x, close.y], 610);
        finger_frames(&mut s, 612);
        assert!(s.layer_interaction.path.is_empty());
        if vector { assert_ne!(s.engine.checkpoint(), checkpoint); }
        else { assert!(s.engine.document().working.selection.is_some()); }
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().artwork, before);
        assert!(s.engine.document().working.selection.is_none());
    }
}

#[test]
fn a_finger_resting_on_an_unfinished_edit_leaves_it_open() {
    let photo = || {
        let mut s = UiSession::new(Recorder { tiled_sources: true, ..Default::default() },
            Document::new(layer_core::authored::PortableId::random(), 200, 150, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() }), [800, 600], Platform::Web).unwrap();
        s.place_layer_source("Photo", Arc::unwrap_or_clone(rgba8_source([20, 10], |_, _| [255; 4])), None).unwrap();
        s
    };
    let selected = |command| {
        let mut s = filled_selection_session();
        invoke(&mut s, command);
        s
    };
    for (name, mut s, inside) in [("a placed photo", photo(), [95., 72.]), ("a transform", selected(CommandId::ScaleRotate), [150., 250.]), ("a crop", selected(CommandId::Crop), [150., 250.])] {
        assert!(s.mode_open(), "{name} is unfinished");
        let (at, before) = (surface_at(&s, inside), s.transform_document_bounds());
        finger_sample(&mut s, 5, ContactPhase::Down, [at.x, at.y], 1_000);
        for ms in (1_016..2_000).step_by(16) { finger_frames(&mut s, ms); }
        assert!(s.mode_open(), "{name} stays open under a resting finger");
        assert!(s.eyedropper.picking.previous.is_none(), "{name}: a resting finger picks no color");
        for i in 1..=8 { finger_sample(&mut s, 5, ContactPhase::Move, [at.x + i as f32 * 10., at.y], 2_000 + i * 8); }
        finger_sample(&mut s, 5, ContactPhase::Up, [at.x + 80., at.y], 2_080);
        finger_frames(&mut s, 2_096);
        assert!(s.mode_open(), "{name} stays open after the drag");
        assert!(before.is_none() || s.transform_document_bounds() != before, "{name} follows the finger after resting");
    }
}

#[test]
fn finger_anchor_switch_is_a_reversible_contact_and_one_history_step_on_release() {
    let (mut s, layer) = point_edit_session(Platform::Gtk);
    s.state.settings.finger_drawing = FingerDrawing::On;
    s.state.settings.gestures.insert("touch.tap.2".into(), String::new());
    invoke(&mut s, CommandId::EditPoints);
    let at = surface_at(&s, [100., 300.]);
    let at = [at.x, at.y];
    finger_sample(&mut s, 1, ContactPhase::Down, at, 10);
    finger_sample(&mut s, 1, ContactPhase::Up, at, 20);
    let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let checkpoint = s.engine.checkpoint();
    finger_sample(&mut s, 1, ContactPhase::Down, at, 80);
    assert_ne!(s.engine.document().scene().vector_layer(layer).unwrap(), &before);
    assert_eq!(s.engine.checkpoint(), checkpoint);
    assert!(finger_sample(&mut s, 2, ContactPhase::Down, [600., 600.], 90).cancel_paint);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before);
    for id in [1, 2] { finger_sample(&mut s, id, ContactPhase::Up, at, 110); }
    let at = surface_at(&s, [100., 300.]);
    let at = [at.x, at.y];
    finger_sample(&mut s, 1, ContactPhase::Down, at, 200);
    finger_sample(&mut s, 1, ContactPhase::Up, at, 210);
    assert_eq!(s.engine.checkpoint(), checkpoint);
    finger_sample(&mut s, 1, ContactPhase::Down, at, 270);
    assert_ne!(s.engine.document().scene().vector_layer(layer).unwrap(), &before);
    assert_eq!(s.engine.checkpoint(), checkpoint);
    finger_sample(&mut s, 1, ContactPhase::Up, at, 280);
    assert_ne!(s.engine.checkpoint(), checkpoint);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before);
}

#[test]
fn provisional_finger_anchor_blocks_reverse_path_and_undo_until_release() {
    let (mut s, layer) = point_edit_session(Platform::Gtk);
    s.state.settings.finger_drawing = FingerDrawing::On;
    s.state.settings.gestures.insert("touch.tap.2".into(), String::new());
    invoke(&mut s, CommandId::EditPoints);
    let at = surface_at(&s, [100., 300.]);
    let at = [at.x, at.y];
    finger_sample(&mut s, 1, ContactPhase::Down, at, 10);
    finger_sample(&mut s, 1, ContactPhase::Up, at, 20);
    let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let checkpoint = s.engine.checkpoint();
    finger_sample(&mut s, 1, ContactPhase::Down, at, 80);
    assert_ne!(s.engine.document().scene().vector_layer(layer).unwrap(), &before);
    assert!(!s.command(CommandId::ReversePath).enabled, "provisional anchor preview must block Reverse Path");
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::ReversePath }).is_err());
    assert!(!s.command(CommandId::Undo).enabled, "provisional anchor preview must block Undo");
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::Undo }).is_err());
    finger_sample(&mut s, 1, ContactPhase::Up, at, 90);
    assert_ne!(s.engine.checkpoint(), checkpoint);
    assert!(s.command(CommandId::ReversePath).enabled);
    assert!(s.command(CommandId::Undo).enabled);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before);
}

#[test]
fn finger_clone_source_and_picker_taps_follow_the_mode_without_losing_source_on_cancel() {
    let mut s = clone_session();
    s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut s, CommandId::CloneSourceArm);
    let before = s.engine.clone_source();
    let checkpoint = s.engine.checkpoint();
    assert!(!finger_sample(&mut s, 1, ContactPhase::Down, [300., 300.], 10).paint);
    finger_sample(&mut s, 1, ContactPhase::Move, [350., 350.], 30);
    assert_ne!(s.engine.clone_source(), before);
    assert!(finger_sample(&mut s, 2, ContactPhase::Down, [600., 600.], 50).cancel_paint);
    assert_eq!(s.engine.clone_source(), before);
    assert!(s.retouch.armed);
    assert_eq!(s.engine.checkpoint(), checkpoint);
    for mode in [FingerDrawing::On, FingerDrawing::Off] {
        let mut s = finger_session();
        s.state.settings.finger_drawing = mode;
        invoke(&mut s, CommandId::Eyedropper);
        assert!(!finger_sample(&mut s, 1, ContactPhase::Down, [300., 300.], 10).paint);
        assert_eq!(s.eyedropper.picking.touch, (mode == FingerDrawing::On).then_some(1));
        assert_eq!(s.eyedropper.picking.previous.is_some(), mode == FingerDrawing::On);
    }
}

#[test]
fn finger_held_contacts_keep_original_time_and_can_be_withdrawn_before_admission() {
    for cancel in [false, true] {
        let mut s = finger_session();
        s.renderer_mut().painting_unready = true;
        finger_sample(&mut s, 1, ContactPhase::Down, [300., 300.], 10);
        finger_sample(&mut s, 1, ContactPhase::Move, [400., 300.], 30);
        assert!(s.holding_input());
        if cancel { assert!(finger_sample(&mut s, 2, ContactPhase::Down, [600., 600.], 40).cancel_paint); }
        finger_sample(&mut s, 1, ContactPhase::Up, [400., 300.], 50);
        if cancel { finger_sample(&mut s, 2, ContactPhase::Up, [600., 600.], 60); }
        s.renderer_mut().painting_unready = false;
        finger_frames(&mut s, 70);
        assert!(!s.holding_input());
        assert_eq!(s.engine.metrics().committed_strokes, u64::from(!cancel));
        assert_eq!(s.engine.metrics().last_consumed_paint_ns, if cancel { 0 } else { 1_030_000_000 });
    }
}

#[test]
fn finger_withdrawal_keeps_original_tap_and_scrub_recognition() {
    for scrub in [false, true] {
        let mut s = painted_session();
        s.state.settings.finger_drawing = FingerDrawing::On;
        let before = s.engine.document().clone();
        let checkpoint = s.engine.checkpoint();
        for id in 0..if scrub { 3 } else { 2 } {
            finger_sample(&mut s, id, ContactPhase::Down, [300. + id as f32 * 80., 400.], id * 10);
        }
        if scrub {
            for (step, offset) in [60., 0., 60.].into_iter().enumerate() {
                for id in 0..3 {
                    finger_sample(&mut s, id, ContactPhase::Move, [300. + id as f32 * 80. + offset, 400.], 100 + step as u64 * 100);
                }
            }
        }
        for id in 0..if scrub { 3 } else { 2 } {
            finger_sample(&mut s, id, ContactPhase::Up, [300. + id as f32 * 80. + if scrub { 60. } else { 0. }, 400.], 350 + id * 10);
        }
        finger_frames(&mut s, 400);
        assert_ne!(s.engine.checkpoint(), checkpoint);
        assert_eq!(s.engine.metrics().committed_strokes, 1);
        if scrub {
            assert!(s.engine.document().target_operations(s.engine.document().working.target.unwrap()).unwrap().is_empty());
            invoke(&mut s, CommandId::Undo);
        } else { invoke(&mut s, CommandId::Redo); }
        assert_live_artwork_eq(s.engine.document(), &before);
    }
}

#[test]
fn finger_withdrawal_rolls_back_the_crop_contact_and_keeps_the_open_crop() {
    let mut s = crop_session();
    s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut s, CommandId::Crop);
    let before = crop_frame(&s);
    let corner = on_surface(&s, before.corners()[2]);
    let checkpoint = s.engine.checkpoint();
    finger_sample(&mut s, 1, ContactPhase::Down, [corner.x, corner.y], 10);
    finger_sample(&mut s, 1, ContactPhase::Move, [corner.x - 40., corner.y - 30.], 30);
    assert!(s.operation.dragging());
    assert!(finger_sample(&mut s, 2, ContactPhase::Down, [600., 500.], 50).cancel_paint);
    assert_eq!(crop_frame(&s), before);
    assert!(!s.operation.dragging());
    assert_eq!(s.engine.checkpoint(), checkpoint);
}

#[test]
fn pen_detection_excludes_locked_vector_drawing_contacts() {
    for tool in [LayerCanvasTool::Paint, LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline },
        LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline }, LayerCanvasTool::Region { fill: true, source: RegionSource::Visible }] {
        let (mut s, id) = vector_session();
        s.object_tool(tool).unwrap();
        let doc = s.engine.document();
        let mut occurrence = doc.scene().occurrence(id).unwrap().clone();
        occurrence.locked = true;
        let edit = layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&doc.artwork.occurrences, id, Some(occurrence)).unwrap());
        s.engine.apply_edit(edit).unwrap();
        let checkpoint = s.engine.checkpoint();
        for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] {
            s.pen(event(&s, sequence, phase, 1.));
        }
        finger_frames(&mut s, 40);
        assert!(!s.state.settings.pen_seen, "{tool:?}");
        assert_eq!(s.engine.checkpoint(), checkpoint);
    }
}

#[test]
fn one_finger_drag_resolves_auto_and_reads_saved_modes() {
    for (device, seen, effective) in [(DeviceClass::Tablet, false, FingerDrawing::On), (DeviceClass::Tablet, true, FingerDrawing::Object),
        (DeviceClass::Phone, false, FingerDrawing::On), (DeviceClass::Desktop, false, FingerDrawing::Object)] {
        assert_eq!(FingerDrawing::Auto.effective(device, seen), effective);
        for mode in [FingerDrawing::On, FingerDrawing::Object, FingerDrawing::MoveCanvas, FingerDrawing::Eraser, FingerDrawing::Lasso, FingerDrawing::Blend, FingerDrawing::Off] {
            assert_eq!(mode.effective(device, seen), mode);
        }
    }
    for (saved, mode) in [("auto", FingerDrawing::Auto), ("on", FingerDrawing::On), ("object", FingerDrawing::Object),
        ("move_canvas", FingerDrawing::MoveCanvas), ("eraser", FingerDrawing::Eraser), ("lasso", FingerDrawing::Lasso),
        ("blend", FingerDrawing::Blend), ("off", FingerDrawing::Off)] {
        let restored = Settings::restore(&format!(r#"{{"finger_drawing":"{saved}","pan_speed":1.5}}"#));
        assert_eq!(restored.finger_drawing, mode);
        assert_eq!(Settings::restore(&serde_json::to_string(&restored).unwrap()).finger_drawing, mode);
    }
    let unknown = Settings::restore(r#"{"finger_drawing":"sideways","pan_speed":1.5}"#);
    assert_eq!((unknown.finger_drawing, unknown.pan_speed), (FingerDrawing::Auto, 1.5));
}

#[test]
fn move_canvas_keeps_finger_drags_out_of_the_selected_tool() {
    for command in [CommandId::Pencil, CommandId::Fill, CommandId::Zoom, CommandId::RotateView, CommandId::Crop] {
        let mut s = crop_session();
        s.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
        invoke(&mut s, command);
        let start = if command == CommandId::Crop {
            let corner = on_surface(&s, crop_frame(&s).corners()[2]);
            [corner.x, corner.y]
        } else { [350., 300.] };
        let camera = s.state.camera.clone();
        let checkpoint = s.engine.checkpoint();
        let artwork = s.engine.document().artwork.clone();
        for (phase, position, ms) in [(ContactPhase::Down, start, 10),
            (ContactPhase::Move, [start[0] + 80., start[1] + 40.], 30),
            (ContactPhase::Up, [start[0] + 80., start[1] + 40.], 50)] {
            assert!(!finger_sample(&mut s, 1, phase, position, ms).paint, "{command:?}/{phase:?}");
        }
        finger_frames(&mut s, 52);
        for (axis, delta) in [80., 40.].into_iter().enumerate() {
            assert!((s.state.camera.translation[axis] - camera.translation[axis] - delta).abs() < 0.001, "{command:?}/{axis}");
        }
        assert_eq!((s.state.camera.zoom, s.state.camera.rotation), (camera.zoom, camera.rotation), "{command:?}");
        assert_eq!(s.engine.checkpoint(), checkpoint, "{command:?}");
        assert_eq!(s.engine.document().artwork, artwork, "{command:?}");
        assert!(!s.operation.dragging(), "{command:?}");
    }
}

#[test]
fn one_finger_drag_tile_opens_its_choices_and_the_command_reveals_the_preference() {
    let mut s = session(Platform::Gtk);
    let control = ToolbarControl::Command { command: CommandId::OneFingerDrag };
    s.try_mutate_session(|m| m.workspace.layout.header.add(HeaderZone::Left, None, &[HeaderItem::Tool { control }])).unwrap();
    s.refresh_chrome();
    let header = s.header_view();
    let entry = header.items.iter().find(|item| item.resolved_control == Some(control)).unwrap();
    assert!(entry.menu && !entry.has_variants);
    assert_eq!(entry.icon, "finger-draw");
    assert!(header.items.iter().filter(|item| item.resolved_control != Some(control)).all(|item| !item.menu));
    let anchor = DrawerAnchor::Header { id: entry.id };
    for (index, mode) in FingerDrawing::ALL.into_iter().enumerate() {
        let menu = s.context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
        assert_eq!(menu.title, "Finger tool");
        assert_eq!(menu.sections.iter().map(|section| section.iter().map(|item| item.label.as_str()).collect::<Vec<_>>()).collect::<Vec<_>>(),
            [vec!["Auto", "Draw", "Object", "Hand", "Eraser", "Lasso", "Blend", "Off"], vec!["More Touch Settings…"]]);
        assert!(menu.sections[0].iter().zip(FingerDrawing::ALL).all(|(item, m)| item.icon.as_deref() == Some(&format!("layer-{}-symbolic", m.icon()))));
        s.dispatch(menu.sections[0][index].action.clone().unwrap()).unwrap();
        assert_eq!(s.state.settings.finger_drawing, mode);
        let items = s.context_menu(ContextTarget::ToolVariants { anchor }).unwrap().sections.concat();
        assert_eq!(items[..8].iter().map(|item| item.selected).collect::<Vec<_>>(), (0..8).map(|i| Some(i == index)).collect::<Vec<_>>());
        assert!(items.iter().all(|item| !item.keep_open()));
        assert_eq!(s.header_view().items.into_iter().find(|item| item.id == entry.id).unwrap().icon, "finger-draw");
    }
    let more = s.context_menu(ContextTarget::ToolVariants { anchor }).unwrap().sections[1][0].action.clone().unwrap();
    s.dispatch(more).unwrap();
    assert!(s.state.settings_open);
    assert_eq!(s.state.preferences.page, SettingsPage::Touch);
    s.dispatch(UiAction::CloseSettings).unwrap();
    let context = s.context_menu(ContextTarget::Header { id: Some(entry.id) }).unwrap();
    assert!(context.sections.iter().flatten().all(|item| !matches!(item.action,
        Some(UiAction::Preferences { action: PreferenceAction::Edit { id: PreferenceId::FingerDrawing, .. } }))));
    assert!(crate::shortcuts::definitions(Platform::Gtk).iter().any(|(definition, _)| definition.id == CommandId::OneFingerDrag.shortcut_id()));
    s.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "Finger tool".into() } }).unwrap();
    assert!(s.state.command_search.as_ref().unwrap().results.iter().any(|entry| entry.label == "Finger tool"));
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Close }).unwrap();
    assert!(!s.state.settings_open);
    s.dispatch(UiAction::ActivateHeaderItem { id: entry.id }).unwrap();
    assert!(s.state.settings_open);
    assert_eq!(s.state.preferences.page, SettingsPage::Touch);
}

#[test]
fn paint_commands_start_with_one_finger_drag_on_touch_platforms() {
    for platform in Platform::ALL {
        let layout = WorkspacePreset::Illustrator.layout(platform);
        let controls = layout.panel(Panel::Commands).unwrap().tiles().iter().map(|tile| tile.control).collect::<Vec<_>>();
        let gallery = ToolbarControl::Command { command: CommandId::Gallery };
        let tile = ToolbarControl::Command { command: CommandId::OneFingerDrag };
        let touch = platform != Platform::Mac;
        assert_eq!(controls.starts_with(&[gallery, tile, ToolbarControl::Divider]), touch, "{platform:?}");
        if !touch {
            assert!(controls.starts_with(&[gallery, ToolbarControl::Divider]), "{platform:?}");
        }
        assert_eq!(controls.iter().filter(|control| **control == tile).count(), usize::from(touch), "{platform:?}");
        for preset in [WorkspacePreset::Painter, WorkspacePreset::Photographer] {
            let layout = preset.layout(platform);
            assert!(layout.header.entries().all(|entry| entry.item != HeaderItem::Tool { control: tile }), "{preset:?}/{platform:?}");
            assert!(layout.panels.iter().all(|panel| panel.tiles().iter().all(|t| t.control != tile)), "{preset:?}/{platform:?}");
        }
    }
}

fn held_finger_sample(s: &mut UiSession<Recorder>, offset: u64, id: u64, phase: ContactPhase, position: [f32; 2], ms: u64) {
    let time_ns = 1_000_000_000 + ms * 1_000_000;
    let reply = s.input(pointer_input(id, phase, PointerKind::Touch, PointerButton::Primary, position, time_ns)).unwrap();
    if reply.paint {
        let event = PenEvent { device_id: offset + id, sequence: 0, timestamp_ns: time_ns,
            surface_position: Point { x: position[0], y: position[1] }, tool: ToolKind::Finger,
            phase: pen_phase(phase), ..event(s, 0, pen_phase(phase), 1.) };
        s.pen(event);
    }
}

fn held_finger_run(script: &[(u64, ContactPhase, [f32; 2], u64)], offset: u64, switching: bool) -> (u64, String, String) {
    let mut s = finger_session();
    s.frame(1, 1).unwrap();
    for id in s.state.requests.iter().map(|request| request.id).collect::<Vec<_>>() {
        s.dispatch(UiAction::CompleteRequest { id, error: None }).unwrap();
    }
    let switch = switching.then(|| s.prepare_document_switch().unwrap());
    for (id, phase, position, ms) in script { held_finger_sample(&mut s, offset, *id, *phase, *position, *ms); }
    drop(switch);
    finger_frames(&mut s, 2000);
    finger_frames(&mut s, 2010);
    (s.engine.metrics().committed_strokes, format!("{:?}", s.renderer_mut().recorded_dabs), format!("{:?}", s.state.camera.view()))
}

#[test]
fn finger_contacts_held_for_a_switch_replay_as_they_route_live() {
    use ContactPhase::{Down, Move, Up};
    let pinch = [(1, Down, [250., 300.], 10), (1, Move, [350., 300.], 30), (2, Down, [500., 400.], 60), (1, Move, [300., 350.], 80),
        (2, Move, [600., 450.], 90), (1, Up, [300., 350.], 110), (2, Up, [600., 450.], 120)];
    let late_second = [(1, Down, [250., 300.], 10), (1, Move, [350., 300.], 30), (1, Move, [400., 300.], 700), (2, Down, [600., 500.], 800),
        (2, Move, [650., 550.], 820), (1, Move, [450., 300.], 840), (2, Up, [650., 550.], 860), (1, Up, [450., 300.], 880)];
    let mut failures = Vec::new();
    for (name, script) in [("pinch", &pinch[..]), ("late second finger", &late_second[..])] {
        for (host, offset) in [("same pointer and pen ids (NativeHost, Web)", 0), ("touch pen ids offset (GTK TOUCH_DEVICES)", 1 << 40)] {
            let live = held_finger_run(script, offset, false);
            let held = held_finger_run(script, offset, true);
            if live != held { failures.push(format!("{name} / {host}: live strokes {} vs held {}", live.0, held.0)); }
        }
    }
    assert!(failures.is_empty(), "held finger input replays differently from live routing: {failures:?}");
}

#[test]
fn a_held_finger_wakes_at_its_clock_deadline_however_far_the_clock_ran_without_frames() {
    let mut s = finger_session();
    s.state.settings.finger_drawing = FingerDrawing::Off;
    finger_sample(&mut s, 1, ContactPhase::Down, [250., 300.], 10);
    finger_frames(&mut s, 12);
    let due = 1_010_000_000 + canvas_hold_ns(&s);
    let layer_render::FrameDemand::WaitUntil(deadline) = s.ui_demand() else { panic!("a held finger waits for its hold deadline") };
    for now_ns in [1_015_000_000, due, due + 1_000_000_000] {
        assert_eq!(s.clock_deadline_ns(deadline, now_ns), due);
    }
}

#[test]
fn a_finger_sample_past_its_hold_deadline_holds_before_the_timer_frame_runs() {
    let mut s = finger_session();
    s.state.settings.finger_drawing = FingerDrawing::Off;
    finger_sample(&mut s, 1, ContactPhase::Down, [250., 300.], 10);
    finger_frames(&mut s, 12);
    let due_ms = 10 + canvas_hold_ns(&s) / 1_000_000;
    finger_sample(&mut s, 1, ContactPhase::Move, [251., 300.], due_ms - 1);
    assert!(s.color_picker_overlay().is_none());
    finger_sample(&mut s, 1, ContactPhase::Move, [251., 301.], due_ms + 50);
    assert!(s.color_picker_overlay().is_some(), "the hold happened before this sample");
}

#[test]
fn continuous_navigation_preserves_off_draw_and_move_canvas_through_lift_and_new_stroke() {
    for mode in [FingerDrawing::Off, FingerDrawing::On, FingerDrawing::MoveCanvas] {
        let mut s = finger_session();
        s.state.settings.finger_drawing = mode;
        let checkpoint = s.engine.checkpoint();
        finger_sample(&mut s, 1, ContactPhase::Down, [300., 400.], 10);
        finger_sample(&mut s, 2, ContactPhase::Down, [500., 400.], 20);
        finger_sample(&mut s, 1, ContactPhase::Move, [330., 400.], 30);
        finger_sample(&mut s, 2, ContactPhase::Move, [530., 400.], 40);
        finger_sample(&mut s, 3, ContactPhase::Down, [430., 500.], 250);
        finger_sample(&mut s, 3, ContactPhase::Move, [460., 500.], 260);
        finger_sample(&mut s, 3, ContactPhase::Up, [460., 500.], 270);
        finger_sample(&mut s, 2, ContactPhase::Up, [530., 400.], 280);
        let before_one = s.state.camera.clone();
        finger_sample(&mut s, 1, ContactPhase::Move, [331., 400.], 290);
        assert!((s.state.camera.translation[0] - before_one.translation[0] - 1.0).abs() < 0.01, "{mode:?}");
        let readd = finger_sample(&mut s, 4, ContactPhase::Down, [531., 400.], 300);
        assert!(!readd.paint, "{mode:?}: re-adding a finger during transform must not paint");
        finger_sample(&mut s, 4, ContactPhase::Move, [561., 400.], 310);
        finger_sample(&mut s, 4, ContactPhase::Up, [561., 400.], 320);
        finger_sample(&mut s, 1, ContactPhase::Up, [331., 400.], 330);
        finger_frames(&mut s, 332);
        assert_eq!(s.engine.checkpoint(), checkpoint, "{mode:?}: navigation leaves artwork unchanged");
        assert_eq!(s.engine.metrics().committed_strokes, 0, "{mode:?}");

        let cam_before = s.state.camera.clone();
        let fresh = finger_sample(&mut s, 5, ContactPhase::Down, [250., 300.], 500);
        assert_eq!(fresh.paint, mode == FingerDrawing::On, "{mode:?}: fresh finger restores mode");
        finger_sample(&mut s, 5, ContactPhase::Move, [350., 300.], 520);
        finger_sample(&mut s, 5, ContactPhase::Up, [350., 300.], 540);
        finger_frames(&mut s, 542);
        assert_eq!(s.engine.metrics().committed_strokes, u64::from(mode == FingerDrawing::On), "{mode:?}");
        assert_eq!(s.state.camera != cam_before, mode == FingerDrawing::MoveCanvas, "{mode:?}");
    }
}

#[test]
fn painting_finger_across_queued_up_stays_in_three_finger_tap_pinch_and_hold() {
    let start_a_then_b = |drain_first: bool| -> UiSession<Recorder> {
        let mut s = finger_session();
        assert!(finger_sample(&mut s, 1, ContactPhase::Down, [300., 300.], 0).paint);
        finger_sample(&mut s, 1, ContactPhase::Move, [340., 300.], 10);
        s.frame(1_020_000_000, 1_020_000_000).unwrap();
        assert!(s.engine.has_active_stroke(), "precondition: A stroke active");
        finger_sample(&mut s, 1, ContactPhase::Up, [340., 300.], 40);
        if drain_first {
            for step in 1..=8 {
                let t = 1_000_000_000 + (40 + step * 10) * 1_000_000;
                s.frame(t, t).unwrap();
            }
            assert!(!s.engine.has_active_stroke() && !s.engine.has_pending_input());
        }
        let b_ms = if drain_first { 130 } else { 42 };
        assert!(finger_sample(&mut s, 2, ContactPhase::Down, [400., 400.], b_ms).paint, "B gets provisional paint");
        s
    };

    for drain_first in [false, true] {
        let mut s = start_a_then_b(drain_first);
        let shift = if drain_first { 90 } else { 0 };
        finger_sample(&mut s, 3, ContactPhase::Down, [520., 400.], 60 + shift);
        finger_sample(&mut s, 4, ContactPhase::Down, [640., 400.], 70 + shift);
        finger_frames(&mut s, 80 + shift);
        assert!(s.engine.can_undo() && !s.engine.can_redo(), "drain={drain_first}: A committed and B withdrawn");
        finger_sample(&mut s, 2, ContactPhase::Up, [400., 400.], 140 + shift);
        finger_sample(&mut s, 3, ContactPhase::Up, [520., 400.], 150 + shift);
        finger_sample(&mut s, 4, ContactPhase::Up, [640., 400.], 160 + shift);
        assert!(s.engine.can_undo() && !s.engine.can_redo(),
            "drain={drain_first}: B, C, D must be recognized as three fingers (Redo disabled), not two-finger Undo of A");
    }

    let mut pinch = start_a_then_b(false);
    let cam0 = pinch.state.camera.clone();
    finger_sample(&mut pinch, 3, ContactPhase::Down, [520., 400.], 60);
    finger_sample(&mut pinch, 2, ContactPhase::Move, [340., 360.], 80);
    finger_sample(&mut pinch, 3, ContactPhase::Move, [580., 450.], 85);
    assert_ne!(pinch.state.camera.view(), cam0.view(), "B and C across queued A Up must still pinch");
    finger_sample(&mut pinch, 2, ContactPhase::Up, [340., 360.], 110);
    finger_sample(&mut pinch, 3, ContactPhase::Up, [580., 450.], 115);

    let mut hold = start_a_then_b(false);
    let due_ns = 1_042_000_000 + canvas_hold_ns(&hold);
    finger_frames(&mut hold, 45);
    let layer_render::FrameDemand::WaitUntil(deadline) = hold.ui_demand() else {
        panic!("holding B alone across queued A Up must wait for its eyedropper hold deadline");
    };
    assert_eq!(hold.clock_deadline_ns(deadline, 1_050_000_000), due_ns);
    hold.frame(due_ns, due_ns).unwrap();
    assert!(hold.state.layer_tools.tool.picks_color(), "holding B alone across queued A Up must open eyedropper");
    finger_sample(&mut hold, 2, ContactPhase::Up, [400., 400.], 520);
    finger_frames(&mut hold, 525);
    assert_eq!(hold.engine.metrics().committed_strokes, 1, "B hold must not commit a second stroke");
}

#[test]
fn a_pinch_keeps_the_stroke_that_is_still_being_stored() {
    let mut s = finger_session();
    s.engine.set_brush(layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush)).unwrap();
    s.renderer_mut().hold_captures = true;
    finger_sample(&mut s, 1, ContactPhase::Down, [260., 300.], 0);
    finger_sample(&mut s, 1, ContactPhase::Move, [340., 300.], 15);
    finger_sample(&mut s, 1, ContactPhase::Up, [340., 300.], 30);
    finger_frames(&mut s, 100);
    assert!(s.engine.raster_backing_pending() && !s.engine.can_undo());

    let camera = s.state.camera.view();
    assert!(finger_sample(&mut s, 1, ContactPhase::Down, [300., 400.], 200).paint);
    assert!(finger_sample(&mut s, 2, ContactPhase::Down, [380., 400.], 205).cancel_paint);
    finger_frames(&mut s, 210);
    finger_sample(&mut s, 2, ContactPhase::Move, [480., 400.], 240);
    s.renderer_mut().hold_captures = false;
    finger_frames(&mut s, 250);
    finger_sample(&mut s, 1, ContactPhase::Up, [300., 400.], 270);
    finger_sample(&mut s, 2, ContactPhase::Up, [480., 400.], 275);
    finger_frames(&mut s, 280);

    assert_ne!(s.state.camera.view(), camera);
    assert!(s.engine.can_undo() && s.state.notice.is_none());
    let target = s.engine.document().working.target.unwrap();
    assert!(!s.engine.document().target_raster(target).unwrap().try_data().unwrap().unwrap().tiles.is_empty());
}

fn pen_stroke_then_fingers(fingers: &[(u64, ContactPhase, [f32; 2], u64)]) -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    let move_canvas = FingerDrawing::ALL.iter().position(|m| *m == FingerDrawing::MoveCanvas).unwrap() as u32;
    edit_preference(&mut s, PreferenceId::FingerDrawing, PreferenceValue::Choice(move_canvas));
    let (mut next, mut sequence) = (0, 0);
    for start in [0, 1000] {
        for (phase, x, ms) in [(ContactPhase::Down, 260., 0), (ContactPhase::Move, 340., 15), (ContactPhase::Up, 380., 30)] {
            let time_ns = 1_000_000_000 + (start + ms) * 1_000_000;
            assert!(s.input(pointer_input(1, phase, PointerKind::Pen, PointerButton::Primary, [x, 300.], time_ns)).unwrap().paint);
            sequence += 1;
            s.pen(PenEvent { surface_position: Point { x, y: 300. }, timestamp_ns: time_ns, ..event(&s, sequence, pen_phase(phase), 1.) });
            s.frame(time_ns, time_ns).unwrap();
        }
        if start == 0 { for ms in (40..400).step_by(40) { finger_frames(&mut s, ms); } }
    }
    for ms in (1032..1400).step_by(8) {
        s.renderer_mut().settling = ms < 1200;
        while let Some(&(id, phase, position, at)) = fingers.get(next).filter(|finger| finger.3 <= ms) {
            assert!(phase != ContactPhase::Down || s.engine.has_active_stroke());
            finger_sample(&mut s, id, phase, position, at);
            next += 1;
        }
        finger_frames(&mut s, ms);
    }
    s
}

#[test]
fn fingers_work_as_soon_as_the_pen_lifts_from_a_stroke_that_is_still_being_finished() {
    use ContactPhase::{Down, Move, Up};
    let mut alone = pen_stroke_then_fingers(&[]);
    assert_eq!(alone.engine.undo_len(), 2);

    let mut pinch = pen_stroke_then_fingers(&[(11, Down, [300., 400.], 1040), (12, Down, [380., 400.], 1041), (12, Move, [430., 400.], 1060),
        (12, Move, [480., 400.], 1080), (11, Up, [300., 400.], 1120), (12, Up, [480., 400.], 1121)]);
    assert_ne!(pinch.state.camera.view(), alone.state.camera.view());
    assert_eq!(pinch.engine.undo_len(), 2);
    assert_eq!(pinch.renderer_mut().recorded_dabs, alone.renderer_mut().recorded_dabs);

    let tap = pen_stroke_then_fingers(&[(11, Down, [300., 400.], 1040), (12, Down, [380., 400.], 1041), (11, Up, [300., 400.], 1080), (12, Up, [380., 400.], 1081)]);
    assert_eq!((tap.engine.undo_len(), tap.engine.can_redo()), (1, true));
}

#[test]
fn painting_finger_withdrawn_by_pair_then_third_finger_restores_view_and_scrubs() {
    let mut s = finger_session();
    assert!(finger_sample(&mut s, 1, ContactPhase::Down, [260., 300.], 0).paint);
    finger_sample(&mut s, 1, ContactPhase::Move, [340., 300.], 15);
    finger_sample(&mut s, 1, ContactPhase::Up, [340., 300.], 30);
    finger_frames(&mut s, 100);
    assert_eq!(s.engine.metrics().committed_strokes, 1);

    let cam0 = s.state.camera.view();
    let cp = s.engine.checkpoint();
    assert!(finger_sample(&mut s, 2, ContactPhase::Down, [300., 400.], 200).paint);
    finger_sample(&mut s, 2, ContactPhase::Move, [325., 400.], 215);
    let r2 = finger_sample(&mut s, 3, ContactPhase::Down, [380., 400.], 225);
    assert!(r2.cancel_paint, "second finger withdraws provisional paint");
    finger_sample(&mut s, 2, ContactPhase::Move, [380., 400.], 290);
    finger_sample(&mut s, 3, ContactPhase::Move, [460., 400.], 295);
    assert_ne!(s.state.camera.view(), cam0, "pair moves before third finger lands");
    finger_sample(&mut s, 4, ContactPhase::Down, [540., 400.], 315);
    assert_eq!(s.state.camera.view(), cam0, "third finger withdraws transform and restores view");
    for (step, dx) in [-40., 0., -40.].into_iter().enumerate() {
        let t = 400 + step as u64 * 80;
        finger_sample(&mut s, 2, ContactPhase::Move, [380. + dx, 400.], t);
        finger_sample(&mut s, 3, ContactPhase::Move, [460. + dx, 400.], t + 5);
        finger_sample(&mut s, 4, ContactPhase::Move, [540. + dx, 400.], t + 10);
    }
    finger_sample(&mut s, 2, ContactPhase::Up, [340., 400.], 640);
    finger_sample(&mut s, 3, ContactPhase::Up, [420., 400.], 645);
    finger_sample(&mut s, 4, ContactPhase::Up, [500., 400.], 650);
    finger_frames(&mut s, 660);
    assert_eq!(s.state.camera.view(), cam0);
    assert_ne!(s.engine.checkpoint(), cp, "scrub after painting withdrawal clears the layer");
    assert!(s.engine.document().target_operations(s.engine.document().working.target.unwrap()).unwrap().is_empty());
}

#[test]
fn canvas_finger_hold_settles_up_to_two_slops_opens_at_three_quarters_and_ignores_steady_drags() {
    let ns = |ms: u64| 1_000_000_000 + ms * 1_000_000;

    for mode in [FingerDrawing::Off, FingerDrawing::On, FingerDrawing::MoveCanvas] {
        let mut still = finger_session();
        still.state.settings.finger_drawing = mode;
        finger_sample(&mut still, 1, ContactPhase::Down, [300., 400.], 10);
        finger_frames(&mut still, 12);
        still.frame(ns(300), ns(300)).unwrap();
        assert!(still.color_picker_overlay().is_none(), "{mode:?}: still finger must not open at 290 ms");
        still.frame(ns(310), ns(310)).unwrap();
        assert!(still.color_picker_overlay().is_some(), "{mode:?}: still finger must open at 300 ms");
        finger_sample(&mut still, 1, ContactPhase::Up, [300., 400.], 350);

        let mut a11y = finger_session();
        a11y.state.settings.finger_drawing = mode;
        a11y.set_touch_policy(TouchPolicy { hold_ms: 1000, ..Default::default() }).unwrap();
        finger_sample(&mut a11y, 1, ContactPhase::Down, [300., 400.], 10);
        finger_frames(&mut a11y, 12);
        a11y.frame(ns(759), ns(759)).unwrap();
        assert!(a11y.color_picker_overlay().is_none(), "{mode:?}: 1000 ms a11y must not open at 749 ms");
        a11y.frame(ns(760), ns(760)).unwrap();
        assert!(a11y.color_picker_overlay().is_some(), "{mode:?}: 1000 ms a11y must open at 750 ms");
        finger_sample(&mut a11y, 1, ContactPhase::Up, [300., 400.], 800);

        let mut drift = finger_session();
        drift.state.settings.finger_drawing = mode;
        let cam0 = drift.state.camera.view();
        let cp0 = drift.engine.checkpoint();
        finger_sample(&mut drift, 1, ContactPhase::Down, [300., 400.], 10);
        for step in 1..=12u64 {
            finger_sample(&mut drift, 1, ContactPhase::Move, [300. + step as f32, 400.], 10 + step * 10);
            if step == 4 || step == 12 {
                finger_frames(&mut drift, 10 + step * 10 + 1);
            }
        }
        if mode == FingerDrawing::MoveCanvas {
            assert_ne!(drift.state.camera.view(), cam0, "MoveCanvas pans during the 12 pt drift");
        }
        let layer_render::FrameDemand::WaitUntil(deadline) = drift.ui_demand() else {
            panic!("{mode:?}: settling finger must schedule a wake at the restarted hold deadline");
        };
        let due_ns = drift.clock_deadline_ns(deadline, ns(132));
        assert_eq!(due_ns, ns(90 + 300), "{mode:?}: wake deadline must follow restarted clock (8 pt crossed at 90 ms)");
        drift.frame(ns(310), ns(310)).unwrap();
        assert!(drift.color_picker_overlay().is_none(), "{mode:?}: restarted hold must not open at original 300 ms");
        drift.frame(due_ns - 1, due_ns - 1).unwrap();
        assert!(drift.color_picker_overlay().is_none(), "{mode:?}: must not open 1 ns before restarted deadline");
        let change = drift.frame(due_ns, due_ns).unwrap();
        assert!(drift.color_picker_overlay().is_some(), "{mode:?}: 12 pt drift then rest opens eyedropper");
        assert_eq!(change.cancel_finger, (mode == FingerDrawing::On).then_some(1), "{mode:?}: Draw withdraws provisional stroke");
        assert_eq!(drift.state.camera.view(), cam0, "{mode:?}: MoveCanvas undoes <= 16 pt pan when eyedropper opens");
        finger_sample(&mut drift, 1, ContactPhase::Up, [312., 400.], 450);
        finger_frames(&mut drift, 460);
        assert_eq!(drift.engine.checkpoint(), cp0, "{mode:?}: no stroke commits after hold");
        assert_eq!(drift.engine.metrics().committed_strokes, 0, "{mode:?}");

        for speed in [40.0_f32, 60.0_f32] {
            let mut steady = finger_session();
            steady.state.settings.finger_drawing = mode;
            let cam0 = steady.state.camera.view();
            finger_sample(&mut steady, 1, ContactPhase::Down, [300., 400.], 10);
            for step in 1..=80u64 {
                let dt_ms = step * 10;
                let x = 300. + speed * (dt_ms as f32 / 1000.0);
                finger_sample(&mut steady, 1, ContactPhase::Move, [x, 400.], 10 + dt_ms);
                steady.frame(ns(10 + dt_ms), ns(10 + dt_ms)).unwrap();
                assert!(steady.color_picker_overlay().is_none(), "{mode:?} {speed} pt/s at {dt_ms} ms must never open eyedropper");
            }
            let end_x = 300. + speed * 0.8;
            finger_sample(&mut steady, 1, ContactPhase::Up, [end_x, 400.], 820);
            for dt in [20, 60, 120, 200] {
                steady.frame(ns(820 + dt), ns(820 + dt)).unwrap();
            }
            assert_eq!(steady.engine.metrics().committed_strokes, u64::from(mode == FingerDrawing::On), "{mode:?} {speed} pt/s");
            assert_eq!(steady.state.camera.view() != cam0, mode == FingerDrawing::MoveCanvas, "{mode:?} {speed} pt/s");
        }

        let mut past = finger_session();
        past.state.settings.finger_drawing = mode;
        let cam0 = past.state.camera.view();
        finger_sample(&mut past, 1, ContactPhase::Down, [300., 400.], 10);
        finger_sample(&mut past, 1, ContactPhase::Move, [320., 400.], 80);
        finger_frames(&mut past, 82);
        past.frame(ns(600), ns(600)).unwrap();
        assert!(past.color_picker_overlay().is_none(), "{mode:?}: 20 pt then rest must not open eyedropper");
        finger_sample(&mut past, 1, ContactPhase::Up, [320., 400.], 620);
        for dt in [20, 60, 120, 200] {
            past.frame(ns(620 + dt), ns(620 + dt)).unwrap();
        }
        assert_eq!(past.engine.metrics().committed_strokes, u64::from(mode == FingerDrawing::On), "{mode:?}: 20 pt drag draws in Draw");
        assert_eq!(past.state.camera.view() != cam0, mode == FingerDrawing::MoveCanvas, "{mode:?}: 20 pt drag pans in MoveCanvas");
    }
}

#[derive(Clone, Copy, Debug)]
enum TapTiming {
    NoFrame,
    FrameAfterFirst,
    FrameAfterAll,
}

fn tap_fingers(s: &mut UiSession<Recorder>, base_id: u64, count: u64, start_ms: u64, timing: TapTiming) {
    for i in 0..count {
        finger_sample(s, base_id + i, ContactPhase::Down, [300. + i as f32 * 80., 400.], start_ms + i * 10);
        if i == 0 && matches!(timing, TapTiming::FrameAfterFirst) {
            let t = 1_000_000_000 + (start_ms + 5) * 1_000_000;
            s.frame(t, t).unwrap();
            assert!(s.engine.has_active_stroke(), "count={count} timing={timing:?}");
        }
    }
    assert!(s.finger.withdrawn, "count={count} timing={timing:?}");
    if matches!(timing, TapTiming::FrameAfterAll) {
        finger_frames(s, start_ms + count * 10 + 10);
    }
    for i in 0..count {
        finger_sample(s, base_id + i, ContactPhase::Up, [300. + i as f32 * 80., 400.], start_ms + 60 + i * 10);
    }
    finger_frames(s, start_ms + 110);
}

fn queue_finished_stroke(s: &mut UiSession<Recorder>, use_pen: bool, start_ms: u64) {
    let samples = [(ContactPhase::Down, 500., 0), (ContactPhase::Move, 560., 10), (ContactPhase::Up, 620., 20)];
    for (seq, (phase, x, dt)) in samples.into_iter().enumerate() {
        if use_pen {
            let time_ns = 1_000_000_000 + (start_ms + dt) * 1_000_000;
            assert!(s.input(pointer_input(99, phase, PointerKind::Pen, PointerButton::Primary, [x, 260.], time_ns)).unwrap().paint);
            s.pen(PenEvent {
                device_id: 99,
                sequence: seq as u64 + 1,
                timestamp_ns: time_ns,
                surface_position: Point { x, y: 260. },
                tool: ToolKind::Pen,
                phase: pen_phase(phase),
                ..event(s, seq as u64 + 1, pen_phase(phase), 1.)
            });
        } else {
            assert!(finger_sample(s, 99, phase, [x, 260.], start_ms + dt).paint || phase != ContactPhase::Down);
        }
    }
}

#[test]
fn quick_multi_finger_taps_undo_redo_and_ignore_empty_history_with_or_without_a_frame() {
    for timing in [TapTiming::FrameAfterAll, TapTiming::NoFrame, TapTiming::FrameAfterFirst] {
        let mut empty = finger_session();
        let blank = empty.engine.document().clone();
        tap_fingers(&mut empty, 1, 2, 10, timing);
        assert_eq!((empty.engine.undo_len(), empty.engine.redo_len()), (0, 0), "empty 2-tap timing={timing:?}");
        tap_fingers(&mut empty, 10, 3, 200, timing);
        assert_eq!((empty.engine.undo_len(), empty.engine.redo_len()), (0, 0), "empty 3-tap timing={timing:?}");
        assert_live_artwork_eq(empty.engine.document(), &blank);

        for preset in [DefaultBrushPreset::Pencil, DefaultBrushPreset::Paintbrush, DefaultBrushPreset::WetWatercolor] {
            let mut s = painted_session();
            s.state.settings.finger_drawing = FingerDrawing::On;
            s.select_brush(preset as u32).unwrap();
            let before = s.engine.document().clone();
            let target = before.working.target.unwrap();
            let before_raster = before.target_raster(target).unwrap().identity();
            tap_fingers(&mut s, 1, 2, 10, timing);
            assert_eq!((s.engine.undo_len(), s.engine.redo_len()), (0, 1), "undo preset={preset:?} timing={timing:?}");
            assert!(!s.engine.has_active_stroke() && !s.engine.has_pending_input(), "undo settled preset={preset:?} timing={timing:?}");
            let undone = s.engine.document().clone();
            let undone_raster = undone.target_raster(target).unwrap().identity();
            assert!(undone.target_raster(target).unwrap().is_empty(), "undo clears stroke preset={preset:?} timing={timing:?}");
            assert_eq!(
                s.renderer_mut().restored_rasters.last().copied(),
                Some((target, undone_raster)),
                "undo renderer picture must match undone document preset={preset:?} timing={timing:?}"
            );
            tap_fingers(&mut s, 10, 3, 200, timing);
            assert_eq!((s.engine.undo_len(), s.engine.redo_len()), (1, 0), "redo preset={preset:?} timing={timing:?}");
            assert!(!s.engine.has_active_stroke() && !s.engine.has_pending_input(), "redo settled preset={preset:?} timing={timing:?}");
            assert_eq!(s.engine.document().target_raster(target).unwrap().identity(), before_raster,
                "redo raster preset={preset:?} timing={timing:?}");
            assert_live_artwork_eq(s.engine.document(), &before);
            assert_eq!(
                s.renderer_mut().restored_rasters.last().copied(),
                Some((target, before_raster)),
                "redo renderer picture must match redone document preset={preset:?} timing={timing:?}"
            );
        }
    }
}

#[test]
fn finished_queued_stroke_before_multi_finger_tap_blocks_redo_and_is_undone_first() {
    for use_pen in [false, true] {
        let mut undo_s = painted_session();
        undo_s.state.settings.finger_drawing = FingerDrawing::On;
        let after_first = undo_s.engine.document().clone();
        queue_finished_stroke(&mut undo_s, use_pen, 10);
        tap_fingers(&mut undo_s, 10, 2, 40, TapTiming::NoFrame);
        assert_eq!((undo_s.engine.undo_len(), undo_s.engine.redo_len()), (1, 1), "use_pen={use_pen}: Undo must take back the queued new stroke");
        assert_live_artwork_eq(undo_s.engine.document(), &after_first);

        let mut redo_s = painted_session();
        redo_s.state.settings.finger_drawing = FingerDrawing::On;
        let first_doc = redo_s.engine.document().clone();
        invoke(&mut redo_s, CommandId::Undo);
        assert_eq!((redo_s.engine.undo_len(), redo_s.engine.redo_len()), (0, 1));
        queue_finished_stroke(&mut redo_s, use_pen, 10);
        tap_fingers(&mut redo_s, 10, 3, 40, TapTiming::NoFrame);
        assert_eq!((redo_s.engine.undo_len(), redo_s.engine.redo_len()), (1, 0), "use_pen={use_pen}: Redo must stay off while new stroke is queued");
        assert_eq!(redo_s.engine.metrics().committed_strokes, 2, "use_pen={use_pen}");
        let target = redo_s.engine.document().working.target.unwrap();
        assert_ne!(
            redo_s.engine.document().target_raster(target).unwrap().identity(),
            first_doc.target_raster(target).unwrap().identity(),
            "use_pen={use_pen}: canvas must hold the new stroke, not the redone first stroke"
        );
    }
}

#[test]
fn finger_mode_table_separates_draw_auto_and_off() {
    use layer_core::authored::vector::ItemId;

    let modes = [
        ("Draw", FingerDrawing::On, false, FingerDrawing::On),
        ("Auto", FingerDrawing::Auto, true, FingerDrawing::Object),
        ("Off", FingerDrawing::Off, false, FingerDrawing::Off),
    ];
    let configure = |s: &mut UiSession<Recorder>, mode: FingerDrawing, seen: bool, eff: FingerDrawing| {
        s.set_device_class(DeviceClass::Tablet);
        s.state.settings.finger_drawing = mode;
        s.state.settings.pen_seen = seen;
        assert_eq!(s.finger_mode(), eff);
    };
    let tap = |s: &mut UiSession<Recorder>, id: u64, at: [f32; 2], ms: u64| {
        finger_sample(s, id, ContactPhase::Down, at, ms);
        finger_sample(s, id, ContactPhase::Up, at, ms + 40);
    };
    let drag = |s: &mut UiSession<Recorder>, id: u64, from: [f32; 2], to: [f32; 2], ms: u64| {
        finger_sample(s, id, ContactPhase::Down, from, ms);
        finger_sample(s, id, ContactPhase::Move, [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5], ms + 20);
        finger_sample(s, id, ContactPhase::Move, to, ms + 40);
        finger_sample(s, id, ContactPhase::Up, to, ms + 60);
        finger_frames(s, ms + 62);
    };

    for (label, mode, seen, eff) in modes {
        let draws = eff == FingerDrawing::On;
        let touches_objects = eff != FingerDrawing::Off;

        for command in [CommandId::Brush, CommandId::Eraser, CommandId::RectangleSelect] {
            let mut s = painted_session();
            configure(&mut s, mode, seen, eff);
            invoke(&mut s, command);
            let (cp, cam, art) = (s.engine.checkpoint(), s.state.camera.view(), s.engine.document().artwork.clone());
            drag(&mut s, 1, [260., 300.], [380., 360.], 10);
            if command == CommandId::RectangleSelect {
                assert_eq!(s.has_selection(), draws, "{label} {command:?}");
            } else {
                assert_eq!((s.engine.checkpoint() != cp, s.engine.document().artwork != art), (draws, draws), "{label} {command:?}");
            }
            assert_eq!(s.state.camera.view(), cam, "{label} {command:?}");
        }

        let mut s = painted_session();
        configure(&mut s, mode, seen, eff);
        invoke(&mut s, CommandId::Fill);
        let (cp, cam) = (s.engine.checkpoint(), s.state.camera.view());
        tap(&mut s, 2, [260., 300.], 10);
        finger_frames(&mut s, 60);
        assert_eq!(!s.renderer_mut().region_requests.is_empty(), draws, "{label} Fill tap");
        if !draws { assert_eq!((s.engine.checkpoint(), s.state.camera.view()), (cp, cam), "{label} Fill tap"); }

        let mut s = typing_session();
        configure(&mut s, mode, seen, eff);
        invoke(&mut s, CommandId::Text);
        let at = surface_at(&s, TEXT_AT);
        let outside = surface_at(&s, [TEXT_AT[0], TEXT_AT[1] + 180.]);
        let (cp0, cam0) = (s.engine.checkpoint(), s.state.camera.view());
        tap(&mut s, 3, [at.x, at.y], 10);
        if eff == FingerDrawing::Object { assert!(s.state.text_typing.is_some(), "{label}: Text tap opens synchronously"); }
        finger_frames(&mut s, 60);
        lay_out(&mut s);
        assert_eq!(s.state.text_typing.is_some(), touches_objects, "{label}: Text tap empty");
        if !touches_objects { assert_eq!((s.engine.checkpoint(), s.state.camera.view()), (cp0, cam0), "{label}: Off empty tap"); }

        let mut s = typing_session();
        configure(&mut s, mode, seen, eff);
        invoke(&mut s, CommandId::Text);
        let (a, b) = (surface_at(&s, TEXT_AT), surface_at(&s, [TEXT_AT[0] + 180., TEXT_AT[1] + 90.]));
        drag(&mut s, 4, [a.x, a.y], [b.x, b.y], 10);
        lay_out(&mut s);
        assert_eq!(s.state.text_typing.is_some(), draws, "{label}: Text drag empty makes box only in Draw");
        if draws {
            write(&mut s, "a");
            assert!(saved_place(&s).1.is_some(), "{label}: Draw drag creates box");
        } else {
            assert!(saved_texts(&s).is_empty(), "{label}: no box or text created");
        }

        let mut s = typing_session();
        start_text(&mut s);
        write(&mut s, "hello world");
        let words_before = typed(&s);
        configure(&mut s, mode, seen, eff);
        let (out_a, out_b) = (surface_at(&s, [TEXT_AT[0], TEXT_AT[1] + 180.]), surface_at(&s, [TEXT_AT[0] + 140., TEXT_AT[1] + 180.]));
        drag(&mut s, 5, [out_a.x, out_a.y], [out_b.x, out_b.y], 10);
        lay_out(&mut s);
        assert_eq!(s.state.text_typing.is_some(), !draws, "{label}: drag outside open text keeps open in Auto/Off");
        if !draws { assert_eq!(typed(&s), words_before, "{label}: drag outside leaves open text intact"); }

        let mut s = typing_session();
        start_text(&mut s);
        write(&mut s, "hello world");
        let (bounds, _) = saved_place(&s);
        let mid_y = (bounds[1] + bounds[3]) * 0.5;
        let span = bounds[2] - bounds[0];
        configure(&mut s, mode, seen, eff);
        let (left, right) = (surface_at(&s, [bounds[0] + span * 0.25, mid_y]), surface_at(&s, [bounds[0] + span * 0.75, mid_y]));
        drag(&mut s, 6, [left.x, left.y], [right.x, right.y], 200);
        lay_out(&mut s);
        let sel = typed(&s).1;
        assert_eq!(sel[0] != sel[1], touches_objects, "{label}: drag inside open text selects words");
        if touches_objects { s.set_typing_selection(layer_text::SelectionRange::caret(layer_text::CaretPos::downstream(0))); }
        let (edge, pulled) = (surface_at(&s, [bounds[2] + 6., mid_y]), surface_at(&s, [bounds[2] + 90., mid_y]));
        drag(&mut s, 7, [edge.x, edge.y], [pulled.x, pulled.y], 400);
        lay_out(&mut s);
        assert_eq!(saved_place(&s).1.is_some(), touches_objects, "{label}: drag side resizes");
        let (cp_open, cam_open) = (s.engine.checkpoint(), s.state.camera.view());
        tap(&mut s, 8, [outside.x, outside.y], 700);
        finger_frames(&mut s, 760);
        lay_out(&mut s);
        assert_eq!(s.state.text_typing.is_none(), touches_objects, "{label}: tap outside ends open text");
        if !touches_objects { assert_eq!((s.engine.checkpoint(), s.state.camera.view()), (cp_open, cam_open), "{label}: Off tap outside"); }

        let mut s = typing_session();
        start_text(&mut s);
        write(&mut s, "alpha");
        let (b, _) = saved_place(&s);
        let text_mid = [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5];
        text(&mut s, TextAction::Done);
        configure(&mut s, mode, seen, eff);
        invoke(&mut s, CommandId::Text);
        let sp = surface_at(&s, text_mid);
        tap(&mut s, 9, [sp.x, sp.y], 10);
        if eff == FingerDrawing::Object { assert!(s.state.text_typing.is_some(), "{label}: Text tap on closed text opens synchronously"); }
        finger_frames(&mut s, 60);
        lay_out(&mut s);
        assert_eq!(s.state.text_typing.is_some(), touches_objects, "{label}: Text tap on closed text");

        let (mut s, vlayer) = vector_session();
        put_paths(&mut s, vlayer, vec![straight(1, &[[100., 300.], [300., 300.]], false)]);
        configure(&mut s, mode, seen, eff);
        invoke(&mut s, CommandId::Move);
        assert_eq!(s.canvas_object_hits().is_some(), touches_objects, "{label}: canvas_object_hits");
        let (p0, p1) = (surface_at(&s, [200., 300.]), surface_at(&s, [200., 380.]));
        let before = s.engine.document().scene().vector_layer(vlayer).unwrap().clone();
        drag(&mut s, 10, [p0.x, p0.y], [p1.x, p1.y], 10);
        assert_eq!(s.engine.document().scene().vector_layer(vlayer).unwrap() != &before, touches_objects, "{label}: Move drag path");
        invoke(&mut s, CommandId::EditPoints);
        s.select_vector_items(vlayer, [ItemId(1)].into()).unwrap();
        let a0 = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().next().unwrap().1.geometry.subpaths()[0].anchor(0).point();
        let (sp0, sp1) = (surface_at(&s, a0), surface_at(&s, [a0[0], a0[1] + 60.]));
        let before_pts = s.engine.document().scene().vector_layer(vlayer).unwrap().clone();
        drag(&mut s, 11, [sp0.x, sp0.y], [sp1.x, sp1.y], 200);
        assert_eq!(s.engine.document().scene().vector_layer(vlayer).unwrap() != &before_pts, touches_objects, "{label}: EditPoints drag anchor");

        for balloon in [false, true] {
            for tool in [CommandId::Move, CommandId::EditPoints] {
                let mut s = typing_session();
                let (other_layer, target_at) = if balloon {
                    invoke(&mut s, CommandId::Balloon);
                    drag_canvas(&mut s, 10, [200., 200.], [440., 360.]);
                    text(&mut s, TextAction::Done);
                    (balloon_paths(&s)[0].0, [320., 280.])
                } else {
                    start_text(&mut s);
                    write(&mut s, "other");
                    let (b, _) = saved_place(&s);
                    text(&mut s, TextAction::Done);
                    (saved_texts(&s)[0].0, [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5])
                };
                invoke(&mut s, CommandId::NewVectorLayer);
                let top_layer = s.engine.document().working.occurrence.unwrap();
                configure(&mut s, mode, seen, eff);
                invoke(&mut s, tool);
                let sp = surface_at(&s, target_at);
                if tool == CommandId::Move && !balloon {
                    let (cam_before, steps, (place, _)) = (s.state.camera.view(), s.engine.undo_len(), saved_place(&s));
                    let to = [sp.x + 80., sp.y];
                    drag(&mut s, 12, [sp.x, sp.y], to, 10);
                    lay_out(&mut s);
                    let picked = if touches_objects { (Some(other_layer), true, steps + 1) } else { (Some(top_layer), false, steps) };
                    assert_eq!((s.engine.document().working.occurrence, s.selected_vector_items().is_some(), s.engine.undo_len()), picked, "{label}: Move drag other text");
                    assert_eq!(s.state.camera.view(), cam_before, "{label}: Move drag other text keeps the view");
                    let moved = if touches_objects { s.pointer64(to)[0] - s.pointer64([sp.x, sp.y])[0] } else { 0. };
                    assert!((saved_place(&s).0[0] - place[0] - moved).abs() < 0.01 && (saved_place(&s).0[1] - place[1]).abs() < 0.01, "{label}: Move drag other text moves it by {moved}");
                    s.layer_action(LayerAction::Select { id: occurrence_token(top_layer), mask: false }).unwrap();
                    let sp = if touches_objects { surface_at(&s, [target_at[0] + moved, target_at[1]]) } else { sp };
                    tap(&mut s, 13, [sp.x, sp.y], 500);
                    finger_frames(&mut s, 550);
                    assert_eq!((s.engine.document().working.occurrence == Some(other_layer), s.selected_vector_items().is_some()), (touches_objects, touches_objects), "{label}: Move tap other text");
                    tap(&mut s, 14, [sp.x, sp.y], 620);
                    if eff == FingerDrawing::Object {
                        s.sync_text_typing_view();
                        assert!(s.state.text_typing.is_some(), "{label}: Move second tap opens synchronously");
                    }
                    finger_frames(&mut s, 680);
                    lay_out(&mut s);
                    assert_eq!(s.state.text_typing.is_some(), touches_objects, "{label}: Move double tap other text");
                } else {
                    tap(&mut s, 15, [sp.x, sp.y], 100);
                    tap(&mut s, 16, [sp.x, sp.y], 220);
                    finger_frames(&mut s, 280);
                    lay_out(&mut s);
                    assert_eq!(s.state.text_typing.is_some(), touches_objects, "{label} {tool:?} balloon={balloon}: double tap opens");
                }
                if !touches_objects { assert_eq!(s.engine.document().working.occurrence, Some(top_layer), "{label}: Off keeps layer"); }
            }
        }

        let mut s = filled_selection_session();
        configure(&mut s, mode, seen, eff);
        invoke(&mut s, CommandId::ScaleRotate);
        let (tb, tp) = (s.transform_document_bounds(), surface_at(&s, [150., 250.]));
        drag(&mut s, 20, [tp.x, tp.y], [tp.x + 60., tp.y + 30.], 10);
        assert_eq!(s.transform_document_bounds() != tb, touches_objects, "{label}: Transform handle");

        let mut s = crop_session();
        configure(&mut s, mode, seen, eff);
        invoke(&mut s, CommandId::Crop);
        let cf = crop_frame(&s);
        let cc = on_surface(&s, cf.corners()[2]);
        drag(&mut s, 21, [cc.x, cc.y], [cc.x - 40., cc.y - 30.], 10);
        assert_eq!(crop_frame(&s) != cf, touches_objects, "{label}: Crop handle");

        let mut s = painted_session();
        configure(&mut s, mode, seen, eff);
        s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "vignette".into() } }).unwrap();
        let h0 = s.filter_handle_overlay().unwrap().handles[0].logical;
        drag(&mut s, 22, h0, [h0[0] + 60., h0[1] + 20.], 10);
        assert_eq!(s.filter_handle_overlay().unwrap().handles[0].logical != h0, touches_objects, "{label}: Filter handle");

        let mut s = page_session();
        configure(&mut s, mode, seen, eff);
        pick_ruler(&mut s, RulerKind::Symmetry);
        let mid = page_middle(&s);
        let rm = on_surface(&s, mid);
        drag(&mut s, 23, [rm.x, rm.y], [rm.x + 50., rm.y], 10);
        assert_eq!(s.selected_ruler().unwrap().geometry.handles().0 != mid, touches_objects, "{label}: Guide handle");

        let mut s = UiSession::new(Recorder { tiled_sources: true, ..Default::default() },
            Document::new(layer_core::authored::PortableId::random(), 200, 150, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() }),
            [800, 600], Platform::Web).unwrap();
        s.place_layer_source("Photo", Arc::unwrap_or_clone(rgba8_source([20, 10], |_, _| [255; 4])), None).unwrap();
        configure(&mut s, mode, seen, eff);
        let obj_affine = |s: &UiSession<Recorder>| s.engine.document().scene().object_handle(s.engine.document().working.occurrence.unwrap())
            .and_then(|h| s.engine.document().object_document_affine(h));
        let (before_obj, op) = (obj_affine(&s), surface_at(&s, [95., 72.]));
        drag(&mut s, 24, [op.x, op.y], [op.x + 60., op.y + 30.], 10);
        assert_eq!(obj_affine(&s) != before_obj, touches_objects, "{label}: Placed image");

        let mut s = clone_session();
        configure(&mut s, mode, seen, eff);
        let disc = s.clone_disc().unwrap();
        let dp = on_surface(&s, disc);
        drag(&mut s, 25, [dp.x, dp.y], [dp.x + 50., dp.y + 30.], 10);
        assert_eq!(s.clone_disc().unwrap() != disc, touches_objects, "{label}: Clone source disc");

        if !touches_objects {
            let cam_before = s.state.camera.view();
            finger_sample(&mut s, 26, ContactPhase::Down, [dp.x, dp.y], 200);
            finger_sample(&mut s, 27, ContactPhase::Down, [dp.x + 120., dp.y], 210);
            finger_sample(&mut s, 26, ContactPhase::Move, [dp.x - 40., dp.y], 240);
            finger_sample(&mut s, 27, ContactPhase::Move, [dp.x + 160., dp.y], 250);
            finger_sample(&mut s, 26, ContactPhase::Up, [dp.x - 40., dp.y], 270);
            finger_sample(&mut s, 27, ContactPhase::Up, [dp.x + 160., dp.y], 280);
            assert_ne!(s.state.camera.view(), cam_before, "Off: two-finger pinch on an object still navigates");
            assert_eq!(s.clone_disc().unwrap(), disc, "Off: two-finger pinch on disc does not move disc");
        }
    }
}

fn finger_tap(s: &mut UiSession<Recorder>, id: u64, at: [f32; 2], ms: u64) {
    finger_sample(s, id, ContactPhase::Down, at, ms);
    finger_sample(s, id, ContactPhase::Up, at, ms + 40);
}

fn finger_drag(s: &mut UiSession<Recorder>, id: u64, from: [f32; 2], to: [f32; 2], ms: u64) {
    finger_sample(s, id, ContactPhase::Down, from, ms);
    finger_sample(s, id, ContactPhase::Move, [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5], ms + 20);
    finger_sample(s, id, ContactPhase::Move, to, ms + 40);
    finger_sample(s, id, ContactPhase::Up, to, ms + 60);
    finger_frames(s, ms + 62);
}

fn pointer_stroke(s: &mut UiSession<Recorder>, kind: PointerKind, id: u64, from: [f32; 2], to: [f32; 2], ms: u64) -> Vec<PenPhase> {
    let tool = if kind == PointerKind::Pen { ToolKind::Pen } else { ToolKind::Mouse };
    let mut painted = Vec::new();
    for (seq, (phase, pos, dt)) in [(ContactPhase::Down, from, 0), (ContactPhase::Move, [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5], 16), (ContactPhase::Up, to, 32)].into_iter().enumerate() {
        let t = 1_000_000_000 + (ms + dt) * 1_000_000;
        let reply = s.input(pointer_input(id, phase, kind, PointerButton::Primary, pos, t)).unwrap();
        if reply.paint {
            painted.push(pen_phase(phase));
            let seq = (seq + 1) as u64;
            s.pen(PenEvent { device_id: id, sequence: seq, timestamp_ns: t,
                surface_position: Point { x: pos[0], y: pos[1] }, tool, phase: pen_phase(phase), ..event(s, seq, pen_phase(phase), 1.) });
        }
        s.frame(t, t).unwrap();
    }
    for dt in (40..=300).step_by(20) {
        let t = 1_000_000_000 + (ms + dt) * 1_000_000;
        s.frame(t, t).unwrap();
        if !s.engine.has_active_stroke() && !s.engine.has_pending_input() { break; }
    }
    painted
}

struct ObjectScene {
    s: UiSession<Recorder>,
    paint_layer: OccurrenceHandle,
    vector_layer: OccurrenceHandle,
    text_at: [f64; 2],
    balloon_at: [f64; 2],
    path_at: [f64; 2],
    image_at: [f64; 2],
    ruler_line: [f64; 2],
    ruler_hidden_handle: [f64; 2],
    paint_at: [f64; 2],
    empty_at: [f64; 2],
}

fn object_scene() -> ObjectScene {
    let mut s = session_with(Recorder { tiled_sources: true, ..Default::default() }, Platform::Gtk);
    s.install_text_layout(&(Arc::new(Typesetter::new(FONTS.clone())) as Arc<dyn TextLayout>));
    let paint_layer = s.engine.document().working.occurrence.unwrap();
    let paint_target = s.engine.document().working.target.unwrap();
    let paint_stroke = surface_at(&s, [80., 760.]);
    let paint_end = surface_at(&s, [180., 760.]);
    let init_phases = pointer_stroke(&mut s, PointerKind::Pen, 50, [paint_stroke.x, paint_stroke.y], [paint_end.x, paint_end.y], 10);
    assert_eq!(init_phases, [PenPhase::Down, PenPhase::Move, PenPhase::Up]);
    assert_eq!(s.engine.metrics().committed_strokes, 1, "initial paint stroke commits on paint layer (dabs={})", s.renderer_mut().recorded_dabs.len());
    assert!(!s.engine.document().target_raster(paint_target).unwrap().try_data().unwrap().unwrap().tiles.is_empty());

    invoke(&mut s, CommandId::NewVectorLayer);
    let vector_layer = s.engine.document().working.occurrence.unwrap();
    put_paths(&mut s, vector_layer, vec![straight(90, &[[80., 120.], [240., 120.]], false)]);
    start_text(&mut s);
    write(&mut s, "hello");
    let (tb, _) = saved_place(&s);
    let text_at = [(tb[0] + tb[2]) * 0.5, (tb[1] + tb[3]) * 0.5];
    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 20, [680., 100.], [860., 220.]);
    text(&mut s, TextAction::Done);
    let balloon_at = [770., 160.];

    let mut image = layer_core::ImageObject::new(layer_core::authored::Image::new(
        rgba8_source([100, 100], |_, _| [200, 60, 40, 255]),
    ));
    image.affine = layer_core::authored::Affine64([1., 0., 0., 1., 700., 400.]);
    let (_, edit) = s.engine.document().create_object_layer_edit("Sticker", image, None, 0).unwrap();
    s.engine.apply_edit(edit).unwrap();
    let image_at = [725., 425.];

    pick_ruler(&mut s, RulerKind::Ellipse);
    guide_drag(&mut s, &[[420., 540.], [600., 700.]]);
    let r = s.selected_ruler().unwrap();
    let (center, axis_a, axis_b) = match r.geometry {
        layer_core::RulerGeometry::Ellipse { center, axis_a, axis_b, .. } => (center, axis_a, axis_b),
        _ => unreachable!(),
    };
    let on_curve = layer_core::GuideCurve::Ellipse { center, axis_a, axis_b }.at(0.);
    let ruler_line = [f64::from(on_curve.x), f64::from(on_curve.y)];
    let ruler_hidden_handle = [f64::from(center.x), f64::from(center.y)];
    s.rulers.selected = None;

    s.dispatch(UiAction::SelectLayer { id: occurrence_token(paint_layer) }).unwrap();
    s.set_device_class(DeviceClass::Tablet);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    ObjectScene {
        s, paint_layer, vector_layer, text_at, balloon_at, path_at: [160., 120.], image_at,
        ruler_line, ruler_hidden_handle, paint_at: [130., 760.], empty_at: [880., 880.],
    }
}

#[test]
fn finger_object_table_handles_targets_and_tools() {
    for tool in [CommandId::Brush, CommandId::Eraser, CommandId::Fill, CommandId::RectangleSelect] {
        let mut sc = object_scene();
        invoke(&mut sc.s, tool);
        let base_tool = sc.s.layer_interaction.tool;
        let targets = [
            ("text", sc.text_at, true, true),
            ("balloon", sc.balloon_at, true, true),
            ("path", sc.path_at, true, false),
            ("image", sc.image_at, true, false),
            ("ruler", sc.ruler_line, true, false),
            ("paint", sc.paint_at, false, false),
            ("empty", sc.empty_at, false, false),
        ];
        for (idx, (name, pt, selectable, is_text)) in targets.into_iter().enumerate() {
            let base_ms = 2000 + idx as u64 * 3000;
            let sp = surface_at(&sc.s, pt);
            let p = [sp.x, sp.y];
            let (cp0, cam0, art0) = (sc.s.engine.checkpoint(), sc.s.state.camera.view(), sc.s.engine.document().artwork.clone());
            finger_drag(&mut sc.s, 1, p, [p[0] + 60., p[1] + 20.], base_ms);
            assert_eq!((sc.s.engine.checkpoint(), sc.s.state.camera.view(), &sc.s.engine.document().artwork), (cp0, cam0, &art0),
                "{tool:?}/{name}: unselected drag does nothing");
            assert!(!sc.s.finger_object_held() && !sc.s.has_selection() && sc.s.renderer_mut().region_requests.is_empty(),
                "{tool:?}/{name}: unselected drag leaves no selection or fill");

            if name == "ruler" {
                let hp = surface_at(&sc.s, sc.ruler_hidden_handle);
                finger_tap(&mut sc.s, 2, [hp.x, hp.y], base_ms + 200);
                assert!(!sc.s.finger_object_held() && sc.s.selected_ruler().is_none(), "{tool:?}: hidden ruler handle does not catch finger");
            }

            finger_tap(&mut sc.s, 3, p, base_ms + 350);
            finger_frames(&mut sc.s, base_ms + 400);
            assert_eq!(sc.s.finger_object_held(), selectable, "{tool:?}/{name}: tap hold");
            if selectable {
                assert!(sc.s.state.canvas_bar.is_some(), "{tool:?}/{name}: canvas bar shown");
                let before_move = sc.s.engine.document().artwork.clone();
                let drag_from = if name == "ruler" {
                    let h = sc.s.selected_ruler().unwrap().geometry.handles().0;
                    let hp = on_surface(&sc.s, h);
                    [hp.x, hp.y]
                } else { p };
                finger_drag(&mut sc.s, 4, drag_from, [drag_from[0] + 35., drag_from[1] + 15.], base_ms + 1000);
                assert_ne!(sc.s.engine.document().artwork, before_move, "{tool:?}/{name}: tap then drag moves selected");
                assert_eq!(sc.s.engine.document().working.occurrence != Some(sc.paint_layer), name != "ruler");

                let emp = surface_at(&sc.s, sc.empty_at);
                finger_tap(&mut sc.s, 5, [emp.x, emp.y], base_ms + 1300);
                finger_frames(&mut sc.s, base_ms + 1350);
                assert!(!sc.s.finger_object_held(), "{tool:?}/{name}: tap empty releases");
                assert_eq!((sc.s.layer_interaction.tool, sc.s.engine.document().working.occurrence), (base_tool, Some(sc.paint_layer)));

                if is_text {
                    let sp2 = surface_at(&sc.s, [pt[0] + 35., pt[1] + 15.]);
                    finger_tap(&mut sc.s, 6, [sp2.x, sp2.y], base_ms + 1800);
                    finger_tap(&mut sc.s, 7, [sp2.x, sp2.y], base_ms + 1910);
                    finger_frames(&mut sc.s, base_ms + 1960);
                    lay_out(&mut sc.s);
                    assert!(sc.s.state.text_typing.is_some(), "{tool:?}/{name}: double tap opens words");
                    text(&mut sc.s, TextAction::Done);
                    assert!(!sc.s.finger_object_held() && sc.s.layer_interaction.tool == base_tool && sc.s.engine.document().working.occurrence == Some(sc.paint_layer));
                } else if name == "path" {
                    let sp2 = surface_at(&sc.s, [pt[0] + 35., pt[1] + 15.]);
                    finger_tap(&mut sc.s, 8, [sp2.x, sp2.y], base_ms + 2200);
                    finger_tap(&mut sc.s, 9, [sp2.x, sp2.y], base_ms + 2310);
                    assert_eq!(sc.s.layer_interaction.tool, base_tool, "{tool:?}: double tap on path does not enter EditPoints");
                    finger_tap(&mut sc.s, 10, [emp.x, emp.y], base_ms + 2500);
                }
            } else {
                assert_eq!((sc.s.engine.checkpoint(), sc.s.state.camera.view(), sc.s.layer_interaction.tool), (cp0, cam0, base_tool),
                    "{tool:?}/{name}: tap paint/empty does nothing");
                assert!(!sc.s.has_selection() && sc.s.renderer_mut().region_requests.is_empty(), "{tool:?}/{name}: no selection or fill");
            }
        }
    }
}

#[test]
fn finger_object_rules_three_through_six() {
    let mut sc = object_scene();
    invoke(&mut sc.s, CommandId::Brush);
    let paint_target = sc.s.engine.document().working.target.unwrap();
    let brush_preset = sc.s.state.brush.preset;
    let path_sp = surface_at(&sc.s, sc.path_at);
    let emp_sp = surface_at(&sc.s, sc.empty_at);
    let draw_from = surface_at(&sc.s, [300., 760.]);
    let draw_to = surface_at(&sc.s, [380., 760.]);

    for (idx, kind) in [PointerKind::Pen, PointerKind::Mouse].into_iter().enumerate() {
        finger_tap(&mut sc.s, 1 + idx as u64, [path_sp.x, path_sp.y], 2100 + idx as u64 * 400);
        assert!(sc.s.finger_object_held() && sc.s.engine.document().working.occurrence == Some(sc.vector_layer));
        let vec_before = sc.s.engine.document().scene().vector_layer(sc.vector_layer).unwrap().clone();
        let undo_before = sc.s.engine.undo_len();
        let dabs_before = sc.s.renderer_mut().recorded_dabs.len();
        let strokes_before = sc.s.engine.metrics().committed_strokes;
        let y = draw_from.y + idx as f32 * 80.;
        let phases = pointer_stroke(&mut sc.s, kind, 60 + idx as u64, [draw_from.x, y], [draw_to.x, y], 2200 + idx as u64 * 400);
        assert_eq!(phases, [PenPhase::Down, PenPhase::Move, PenPhase::Up], "{kind:?}: draws from first sample");
        assert!(!sc.s.finger_object_held());
        assert_eq!((sc.s.layer_interaction.tool, sc.s.state.brush.preset, sc.s.engine.document().working.occurrence, sc.s.engine.document().working.target),
            (LayerCanvasTool::Paint, brush_preset, Some(sc.paint_layer), Some(paint_target)));
        assert_eq!(sc.s.engine.document().scene().vector_layer(sc.vector_layer).unwrap(), &vec_before, "{kind:?}: no stroke on vector layer");
        assert_eq!(sc.s.engine.metrics().committed_strokes, strokes_before + 1, "{kind:?}: stroke committed on paint layer");
        let first_dab = sc.s.renderer_mut().recorded_dabs[dabs_before];
        let expected_doc = sc.s.state.camera.input_transform().map(Point { x: draw_from.x, y });
        assert!(first_dab.center.distance(expected_doc) < 1.0, "{kind:?}: first dab lands at first sample {:?} vs {:?}", first_dab.center, expected_doc);
        assert_eq!(sc.s.engine.undo_len(), undo_before + 1, "{kind:?}: no extra undo step");
    }

    let txt_sp = surface_at(&sc.s, sc.text_at);
    finger_tap(&mut sc.s, 10, [txt_sp.x, txt_sp.y], 3000);
    finger_tap(&mut sc.s, 11, [txt_sp.x, txt_sp.y], 3100);
    lay_out(&mut sc.s);
    assert!(sc.s.state.text_typing.is_some() && sc.s.finger_object_held());
    pointer_stroke(&mut sc.s, PointerKind::Pen, 70, [txt_sp.x, txt_sp.y], [txt_sp.x, txt_sp.y], 3250);
    assert!(sc.s.state.text_typing.is_some(), "pen press inside keeps open text");
    let cp_text = sc.s.engine.checkpoint();
    pointer_stroke(&mut sc.s, PointerKind::Pen, 71, [emp_sp.x, emp_sp.y], [emp_sp.x, emp_sp.y], 3400);
    assert!(sc.s.state.text_typing.is_none() && !sc.s.finger_object_held());
    assert_eq!((sc.s.engine.checkpoint(), sc.s.layer_interaction.tool, sc.s.engine.document().working.occurrence), (cp_text, LayerCanvasTool::Paint, Some(sc.paint_layer)));

    finger_tap(&mut sc.s, 12, [path_sp.x, path_sp.y], 3600);
    assert!(sc.s.finger_object_held());
    invoke(&mut sc.s, CommandId::Eraser);
    assert!(!sc.s.finger_object_held() && sc.s.is_erasing() && sc.s.engine.document().working.occurrence == Some(sc.paint_layer));
    pointer_stroke(&mut sc.s, PointerKind::Pen, 72, [emp_sp.x, emp_sp.y], [emp_sp.x + 20., emp_sp.y], 3700);
    assert!(sc.s.is_erasing(), "chosen tool stays after pen press");

    invoke(&mut sc.s, CommandId::Brush);
    invoke(&mut sc.s, CommandId::AddLayer);
    let paint_layer_2 = sc.s.engine.document().working.occurrence.unwrap();
    sc.s.dispatch(UiAction::SelectLayer { id: occurrence_token(sc.paint_layer) }).unwrap();
    finger_tap(&mut sc.s, 13, [path_sp.x, path_sp.y], 3900);
    assert!(sc.s.finger_object_held());
    sc.s.dispatch(UiAction::SelectLayer { id: occurrence_token(paint_layer_2) }).unwrap();
    assert!(!sc.s.finger_object_held() && sc.s.engine.document().working.occurrence == Some(paint_layer_2) && sc.s.layer_interaction.tool == LayerCanvasTool::Paint);
    pointer_stroke(&mut sc.s, PointerKind::Pen, 73, [draw_from.x, draw_from.y], [draw_to.x, draw_to.y], 4000);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(paint_layer_2), "chosen layer stays after pen press");

    sc.s.dispatch(UiAction::SelectLayer { id: occurrence_token(sc.paint_layer) }).unwrap();
    finger_tap(&mut sc.s, 14, [path_sp.x, path_sp.y], 4200);
    assert!(sc.s.finger_object_held());
    assert!(sc.s.input(UiInput::Key { key: "escape".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap().handled);
    assert!(!sc.s.finger_object_held() && sc.s.layer_interaction.tool == LayerCanvasTool::Paint && sc.s.engine.document().working.occurrence == Some(sc.paint_layer));

    finger_tap(&mut sc.s, 15, [path_sp.x, path_sp.y], 4400);
    assert!(sc.s.finger_object_held());
    sc.s.dispatch(UiAction::ReleaseFingerObject).unwrap();
    assert!(!sc.s.finger_object_held() && sc.s.layer_interaction.tool == LayerCanvasTool::Paint && sc.s.engine.document().working.occurrence == Some(sc.paint_layer));

    finger_tap(&mut sc.s, 16, [path_sp.x, path_sp.y], 4600);
    let vec_before_drag = sc.s.engine.document().scene().vector_layer(sc.vector_layer).unwrap().clone();
    finger_drag(&mut sc.s, 17, [path_sp.x, path_sp.y], [path_sp.x + 50., path_sp.y], 4700);
    let vec_after_drag = sc.s.engine.document().scene().vector_layer(sc.vector_layer).unwrap().clone();
    assert_ne!(vec_after_drag, vec_before_drag);
    sc.s.dispatch(UiAction::ReleaseFingerObject).unwrap();
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.paint_layer));
    invoke(&mut sc.s, CommandId::Undo);
    assert_eq!((sc.s.engine.document().scene().vector_layer(sc.vector_layer).unwrap(), sc.s.engine.document().working.occurrence), (&vec_before_drag, Some(sc.paint_layer)));
    invoke(&mut sc.s, CommandId::Redo);
    assert_eq!((sc.s.engine.document().scene().vector_layer(sc.vector_layer).unwrap(), sc.s.engine.document().working.occurrence), (&vec_after_drag, Some(sc.paint_layer)));

    let moved_path_sp = surface_at(&sc.s, [sc.path_at[0] + 50., sc.path_at[1]]);
    sc.s.dispatch(UiAction::SelectLayer { id: occurrence_token(paint_layer_2) }).unwrap();
    finger_tap(&mut sc.s, 18, [moved_path_sp.x, moved_path_sp.y], 4900);
    assert!(sc.s.finger_object_held());
    sc.s.dispatch(UiAction::Layer { action: LayerAction::Delete { id: occurrence_token(paint_layer_2) } }).unwrap();
    sc.s.dispatch(UiAction::ReleaseFingerObject).unwrap();
    assert!(!sc.s.finger_object_held() && sc.s.layer_interaction.tool == LayerCanvasTool::Paint);

    finger_tap(&mut sc.s, 19, [moved_path_sp.x, moved_path_sp.y], 5100);
    assert!(sc.s.finger_object_held());
    let _switched = sc.s.hold_document_switch().unwrap();
    assert!(!sc.s.finger_object_held() && sc.s.layer_interaction.tool == LayerCanvasTool::Paint);
    let mut close_sc = object_scene();
    invoke(&mut close_sc.s, CommandId::Brush);
    let close_path = surface_at(&close_sc.s, close_sc.path_at);
    finger_tap(&mut close_sc.s, 20, [close_path.x, close_path.y], 5300);
    assert!(close_sc.s.finger_object_held());
    let _ = close_sc.s.discard_closed_document(Document::new(layer_core::authored::PortableId::random(), 200, 150, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() }), crate::BeginSource::Clean, false);
    assert!(!close_sc.s.finger_object_held() && close_sc.s.layer_interaction.tool == LayerCanvasTool::Paint);

    let mut top_sc = object_scene();
    top_sc.s.dispatch(UiAction::SelectLayer { id: occurrence_token(top_sc.vector_layer) }).unwrap();
    invoke(&mut top_sc.s, CommandId::NewVectorLayer);
    let top_vec = top_sc.s.engine.document().working.occurrence.unwrap();
    put_paths(&mut top_sc.s, top_vec, vec![straight(91, &[[80., 120.], [240., 120.]], false)]);
    top_sc.s.dispatch(UiAction::SelectLayer { id: occurrence_token(top_sc.paint_layer) }).unwrap();
    invoke(&mut top_sc.s, CommandId::Brush);
    let overlap = surface_at(&top_sc.s, top_sc.path_at);
    finger_tap(&mut top_sc.s, 30, [overlap.x, overlap.y], 5500);
    assert_eq!(top_sc.s.engine.document().working.occurrence, Some(top_vec), "topmost layer wins");
    top_sc.s.dispatch(UiAction::ReleaseFingerObject).unwrap();
    top_sc.s.dispatch(UiAction::Layer { action: LayerAction::Visibility { id: occurrence_token(top_vec), value: false } }).unwrap();
    finger_tap(&mut top_sc.s, 31, [overlap.x, overlap.y], 5700);
    assert_eq!(top_sc.s.engine.document().working.occurrence, Some(top_sc.vector_layer), "hidden layer skipped");
    top_sc.s.dispatch(UiAction::ReleaseFingerObject).unwrap();
    top_sc.s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: occurrence_token(top_sc.vector_layer), value: true } }).unwrap();
    finger_tap(&mut top_sc.s, 32, [overlap.x, overlap.y], 5900);
    assert!(!top_sc.s.finger_object_held(), "locked layer skipped");
}

#[test]
fn finger_object_keeps_published_tool_sliders_and_hover_cursor_across_devices() {
    let slider_size = |s: &UiSession<Recorder>| {
        s.state.tool_settings.iter().find(|c| c.id == "size").map(|c| (c.value, c.numeric.on_screen))
    };
    let hover_at = |s: &mut UiSession<Recorder>, kind: PointerKind, pt: [f64; 2], ms: u64| {
        let sp = surface_at(s, pt);
        s.cursor_input(Some(PenEvent {
            device_id: 90, sequence: ms, timestamp_ns: ms * 1_000_000, view_revision: s.state.camera.revision,
            surface_position: sp, pressure: 0., tilt_radians: [0.; 2], twist_radians: 0., distance: 1.,
            phase: PenPhase::Hover, tool: match kind { PointerKind::Pen => layer_engine::ToolKind::Pen, _ => layer_engine::ToolKind::Mouse },
            flags: layer_engine::SampleFlags::NONE,
        }));
        s.canvas_cursor().expect("hover cursor")
    };
    let tool_title = |s: &UiSession<Recorder>| ToolVariant::active(&s.state).map(|v| v.label_in(&s.state));
    for device in [DeviceClass::Desktop, DeviceClass::Tablet, DeviceClass::Phone] {
        for tool_cmd in [CommandId::Brush, CommandId::Eraser] {
            let mut sc = object_scene();
            sc.s.set_device_class(device);
            if device == DeviceClass::Phone {
                let _ = sc.s.set_viewport([430., 932.], [430, 932]);
                let _ = sc.s.layout([430., 932.]);
            }
            invoke(&mut sc.s, tool_cmd);
            let before_tool = sc.s.state.layer_tools.tool;
            let before_brush = sc.s.state.brush.clone();
            let before_set = sc.s.state.tool_set.clone();
            let before_title = tool_title(&sc.s);
            let before_size = slider_size(&sc.s).expect("size slider before tap");
            let before_phone_sliders = sc.s.bound_phone_sliders();
            let before_pen = hover_at(&mut sc.s, PointerKind::Pen, sc.path_at, 100);
            let before_mouse = hover_at(&mut sc.s, PointerKind::Mouse, sc.path_at, 120);
            assert!(sc.s.command(tool_cmd).selected && !sc.s.command(CommandId::Move).selected);
            assert!(!before_pen.segments.is_empty() && !before_mouse.segments.is_empty());

            for (idx, (name, target)) in [("vector", sc.path_at), ("image", sc.image_at), ("ruler", sc.ruler_line)].into_iter().enumerate() {
                let sp = surface_at(&sc.s, target);
                finger_tap(&mut sc.s, 10 + idx as u64, [sp.x, sp.y], 1000 + idx as u64 * 800);
                assert!(sc.s.finger_object_held(), "{device:?}/{tool_cmd:?}/{name}: hold active");
                assert!(sc.s.state.canvas_bar.is_some(), "{device:?}/{tool_cmd:?}/{name}: object canvas bar shown");
                assert_eq!(sc.s.state.layer_tools.tool, before_tool, "{device:?}/{tool_cmd:?}/{name}: published tool");
                assert_eq!(sc.s.state.brush, before_brush, "{device:?}/{tool_cmd:?}/{name}: brush unchanged");
                assert_eq!(sc.s.state.tool_set, before_set, "{device:?}/{tool_cmd:?}/{name}: tool set unchanged");
                assert_eq!(tool_title(&sc.s), before_title, "{device:?}/{tool_cmd:?}/{name}: tool title unchanged");
                assert_eq!(slider_size(&sc.s), Some(before_size), "{device:?}/{tool_cmd:?}/{name}: size slider unchanged");
                assert_eq!(sc.s.bound_phone_sliders(), before_phone_sliders, "{device:?}/{tool_cmd:?}/{name}: phone sliders unchanged");
                assert!(sc.s.command(tool_cmd).selected && !sc.s.command(CommandId::Move).selected, "{device:?}/{tool_cmd:?}/{name}: toolbar tile");

                let held_pen = hover_at(&mut sc.s, PointerKind::Pen, sc.path_at, 1100 + idx as u64 * 800);
                let held_mouse = hover_at(&mut sc.s, PointerKind::Mouse, sc.path_at, 1120 + idx as u64 * 800);
                assert_eq!((held_pen.mode, &held_pen.segments), (before_pen.mode, &before_pen.segments),
                    "{device:?}/{tool_cmd:?}/{name}: hovering pen cursor");
                assert_eq!((held_mouse.mode, &held_mouse.segments), (before_mouse.mode, &before_mouse.segments),
                    "{device:?}/{tool_cmd:?}/{name}: hovering mouse cursor");

                if name == "vector" {
                    let mut segs_hover = Vec::new();
                    sc.s.append_layer_overlay(&mut segs_hover);
                    sc.s.cursor_input(None);
                    let mut segs_none = Vec::new();
                    sc.s.append_layer_overlay(&mut segs_none);
                    assert_eq!(segs_hover, segs_none, "{device:?}/{tool_cmd:?}: hovering pen highlights no vector path");
                }

                let next_size = before_size.0 + 4.0;
                sc.s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: next_size }).unwrap();
                assert!(sc.s.finger_object_held(), "{device:?}/{tool_cmd:?}/{name}: slider change keeps hold");
                assert!((sc.s.state.brush.diameter - next_size).abs() < 0.01);
                sc.s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: before_size.0 }).unwrap();
                assert!(sc.s.finger_object_held());

                let draw_a = surface_at(&sc.s, [300., 760.]);
                let draw_b = surface_at(&sc.s, [360., 760.]);
                pointer_stroke(&mut sc.s, PointerKind::Pen, 50 + idx as u64, [draw_a.x, draw_a.y], [draw_b.x, draw_b.y], 1300 + idx as u64 * 800);
                assert!(!sc.s.finger_object_held());
                assert_eq!((sc.s.state.layer_tools.tool, &sc.s.state.brush, slider_size(&sc.s), tool_title(&sc.s)),
                    (before_tool, &before_brush, Some(before_size), before_title.clone()),
                    "{device:?}/{tool_cmd:?}/{name}: after pen stroke");
                let after_pen = hover_at(&mut sc.s, PointerKind::Pen, sc.path_at, 1500 + idx as u64 * 800);
                assert_eq!((after_pen.mode, &after_pen.segments), (before_pen.mode, &before_pen.segments));
            }
        }
    }
}

#[test]
fn finger_object_preserves_pixel_selection_across_text_move_image_and_pen_stroke() {
    let mut sc = object_scene();
    invoke(&mut sc.s, CommandId::Brush);
    let paint_target = sc.s.engine.document().working.target.unwrap();
    let sel = rectangle([260., 700., 360., 800.]);
    select(&mut sc.s, sel.clone());
    assert_eq!(sc.s.engine.document().working.selection.as_ref(), Some(&sel));

    let txt = surface_at(&sc.s, sc.text_at);
    finger_tap(&mut sc.s, 1, [txt.x, txt.y], 1000);
    assert!(sc.s.finger_object_held() && sc.s.engine.document().working.selection.as_ref() == Some(&sel));
    finger_drag(&mut sc.s, 2, [txt.x, txt.y], [txt.x + 30., txt.y + 10.], 1600);
    assert_eq!(sc.s.engine.document().working.selection.as_ref(), Some(&sel), "moving text keeps selection");

    let img = surface_at(&sc.s, sc.image_at);
    finger_tap(&mut sc.s, 3, [img.x, img.y], 2200);
    assert!(sc.s.finger_object_held() && sc.s.engine.document().working.selection.as_ref() == Some(&sel), "tapping image keeps selection");

    let from = surface_at(&sc.s, [300., 750.]);
    let to = surface_at(&sc.s, [440., 750.]);
    sc.s.renderer_mut().canvas_batches.clear();
    pointer_stroke(&mut sc.s, PointerKind::Pen, 40, [from.x, from.y], [to.x, to.y], 2600);
    assert!(!sc.s.finger_object_held());
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.paint_layer));
    assert_eq!(sc.s.engine.document().working.selection.as_ref(), Some(&sel), "selection survives pen release");
    let stroke_sel = sc.s.renderer_mut().canvas_batches.last().and_then(|(_, style, _)| style.selection.as_deref());
    assert_eq!(stroke_sel, Some(&sel), "pen stroke is clipped by surviving selection");
    assert_eq!(sc.s.engine.document().working.target, Some(paint_target));
}

#[test]
fn finger_object_ends_without_reverting_on_paste_and_place_image() {
    let mut sc = object_scene();
    invoke(&mut sc.s, CommandId::Brush);
    let path_sp = surface_at(&sc.s, sc.path_at);
    finger_tap(&mut sc.s, 1, [path_sp.x, path_sp.y], 1000);
    assert!(sc.s.finger_object_held() && sc.s.engine.document().working.occurrence == Some(sc.vector_layer));

    let color = sc.s.engine.document().composition().color;
    let source = Arc::unwrap_or_clone(rgba8_source([64, 64], |_, _| [40, 180, 90, 255]));
    let clip = PixelClip {
        nonce: "clip".into(), name: "Pasted".into(), source: Arc::new(source),
        policy: layer_core::PaintBasePolicy::WorkingPixels, origin: [120, 120], color,
        blend: layer_core::BlendSpace::Linear.for_depth(color.depth), png: Arc::from(&b"png"[..]), layers: None,
    };
    sc.s.paste_clip(&clip, PasteMode::InPlace).unwrap();
    let pasted = sc.s.engine.document().working.occurrence.unwrap();
    assert!(!sc.s.finger_object_held(), "paste ends hold");
    assert!(pasted != sc.paint_layer && pasted != sc.vector_layer, "pasted layer stays selected");
    let a = surface_at(&sc.s, [140., 140.]);
    let b = surface_at(&sc.s, [170., 140.]);
    pointer_stroke(&mut sc.s, PointerKind::Pen, 50, [a.x, a.y], [b.x, b.y], 1400);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(pasted), "pen stroke stays on pasted layer");

    let mut sc2 = object_scene();
    invoke(&mut sc2.s, CommandId::Brush);
    let path_sp2 = surface_at(&sc2.s, sc2.path_at);
    finger_tap(&mut sc2.s, 2, [path_sp2.x, path_sp2.y], 1000);
    assert!(sc2.s.finger_object_held());
    let placed_src = Arc::unwrap_or_clone(rgba8_source([80, 80], |_, _| [80, 90, 220, 255]));
    sc2.s.place_layer_source("Dropped", placed_src, Some(Point { x: 300., y: 300. })).unwrap();
    let placed_layer = sc2.s.engine.document().working.occurrence.unwrap();
    assert!(!sc2.s.finger_object_held() && sc2.s.objects.placing(), "place image ends hold and selects new image");
    assert!(placed_layer != sc2.paint_layer && placed_layer != sc2.vector_layer);
    invoke(&mut sc2.s, CommandId::ApplyTransform);
    assert_eq!(sc2.s.engine.document().working.occurrence, Some(placed_layer), "finishing placement stays on placed image");
}

#[test]
fn finger_object_tool_choice_restores_layer_unless_tool_edits_object() {
    let tools = [
        ("Brush", CommandId::Brush, false, LayerCanvasTool::Paint),
        ("Eraser", CommandId::Eraser, false, LayerCanvasTool::Paint),
        ("Fill", CommandId::Fill, false, LayerCanvasTool::Region { fill: true, source: RegionSource::Auto }),
        ("Lasso", CommandId::Lasso, false, LayerCanvasTool::Select),
        ("Ruler", CommandId::Ruler, false, LayerCanvasTool::Ruler { kind: RulerKind::Ellipse }),
        ("Object", CommandId::Move, true, LayerCanvasTool::Move),
        ("Transform", CommandId::ScaleRotate, true, LayerCanvasTool::Transform),
        ("EditPoints", CommandId::EditPoints, true, LayerCanvasTool::EditPoints),
        ("Text", CommandId::Text, true, LayerCanvasTool::Text),
    ];
    for target in ["vector", "image", "ruler", "open_text"] {
        for (name, cmd, keeps, expected_canvas) in tools {
            let mut sc = object_scene();
            invoke(&mut sc.s, CommandId::Lasso);
            invoke(&mut sc.s, CommandId::Brush);
            let mut baseline = object_scene();
            invoke(&mut baseline.s, CommandId::Lasso);
            invoke(&mut baseline.s, CommandId::Brush);
            if !keeps { invoke(&mut baseline.s, cmd); }

            let hold_pt = match target {
                "vector" => sc.balloon_at,
                "image" => sc.image_at,
                "ruler" => sc.ruler_line,
                _ => sc.text_at,
            };
            let sp = surface_at(&sc.s, hold_pt);
            finger_tap(&mut sc.s, 1, [sp.x, sp.y], 1000);
            if target == "open_text" {
                finger_tap(&mut sc.s, 2, [sp.x, sp.y], 1100);
                lay_out(&mut sc.s);
                assert!(sc.s.state.text_typing.is_some());
                text(&mut sc.s, TextAction::Write { write: TextWrite::text("!") });
                lay_out(&mut sc.s);
            }
            assert!(sc.s.finger_object_held(), "{target}/{name}: hold active");
            let held_layer = sc.s.engine.document().working.occurrence;
            let held_vector_items = sc.s.engine.document().working.vector_items.clone();
            let held_objects = sc.s.engine.document().selected_objects();
            let held_ruler = sc.s.selected_ruler().map(|r| r.id);

            let prev_before = sc.s.previous_tool_restore();
            assert!(prev_before.is_some(), "{target}/{name}: previous tool stays available while holding");
            let _ = sc.s.dispatch(UiAction::Invoke { command: cmd });
            assert!(!sc.s.finger_object_held(), "{target}/{name}: hold ended");

            if keeps {
                assert_eq!(sc.s.engine.document().working.occurrence, held_layer, "{target}/{name}: keeps object layer");
                match target {
                    "vector" => assert_eq!(sc.s.engine.document().working.vector_items, held_vector_items, "{target}/{name}: keeps vector selection"),
                    "image" => assert_eq!(sc.s.engine.document().selected_objects(), held_objects, "{target}/{name}: keeps image selection"),
                    "ruler" => assert_eq!(sc.s.selected_ruler().map(|r| r.id), held_ruler, "{target}/{name}: keeps ruler selection"),
                    _ => assert_eq!(sc.s.engine.document().working.occurrence, held_layer, "{target}/{name}: keeps text layer"),
                }
                if cmd == CommandId::ScaleRotate {
                    match target {
                        "vector" | "open_text" => assert!(sc.s.layer_interaction.tool == LayerCanvasTool::Move || sc.s.operation.transforming(), "{target}/{name}: enters transform"),
                        "image" => assert_eq!(sc.s.layer_interaction.tool, LayerCanvasTool::Transform, "{target}/{name}: enters image transform"),
                        _ => {}
                    }
                } else {
                    assert_eq!(sc.s.layer_interaction.tool, expected_canvas, "{target}/{name}: tool matches");
                }
            } else {
                assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.paint_layer), "{target}/{name}: restores painter layer");
                assert_eq!(sc.s.selected_ruler().is_some(), baseline.s.selected_ruler().is_some(), "{target}/{name}: ruler matches non-hold session");
                assert!(sc.s.state.text_typing.is_none(), "{target}/{name}: closes open text");
                assert_eq!(sc.s.layer_interaction.tool, expected_canvas, "{target}/{name}: activates chosen tool");
                assert_eq!(sc.s.is_erasing(), cmd == CommandId::Eraser, "{target}/{name}: erasing matches");
                assert_eq!(sc.s.interaction.tools, baseline.s.interaction.tools, "{target}/{name}: previous tool matches non-hold session");
                if target == "open_text" {
                    let vec_obj = sc.s.engine.document().scene().vector_layer(held_layer.unwrap()).unwrap();
                    let has_bang = vec_obj.records().filter_map(|(_, r)| r.text()).any(|t| {
                        matches!(t.state(), layer_core::authored::text::TextState::Editable { story, .. } if story.text.contains('!'))
                    });
                    assert!(has_bang, "{target}/{name}: edited words kept when closed");
                }
            }
        }
    }

    let mut sc = object_scene();
    invoke(&mut sc.s, CommandId::Lasso);
    invoke(&mut sc.s, CommandId::Brush);
    let bsp = surface_at(&sc.s, sc.balloon_at);
    finger_tap(&mut sc.s, 1, [bsp.x, bsp.y], 1000);
    let balloon_layer = sc.s.engine.document().working.occurrence.unwrap();
    assert!(sc.s.finger_object_held() && balloon_layer != sc.paint_layer && sc.s.engine.document().scene().vector_layer(balloon_layer).is_some());
    invoke(&mut sc.s, CommandId::Eraser);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.paint_layer));
    let vec_before = sc.s.engine.document().scene().vector_layer(balloon_layer).unwrap().clone();
    let strokes_before = sc.s.engine.metrics().committed_strokes;
    let p1 = surface_at(&sc.s, sc.balloon_at);
    let p2 = surface_at(&sc.s, [sc.balloon_at[0] + 60., sc.balloon_at[1]]);
    pointer_stroke(&mut sc.s, PointerKind::Pen, 80, [p1.x, p1.y], [p2.x, p2.y], 1300);
    assert_eq!(sc.s.engine.document().scene().vector_layer(balloon_layer).unwrap(), &vec_before, "eraser pen stroke leaves balloon alone");
    assert_eq!(sc.s.engine.metrics().committed_strokes, strokes_before + 1, "eraser pen stroke commits on paint layer");

    let mut qm = object_scene();
    invoke(&mut qm.s, CommandId::QuickMask);
    assert!(qm.s.selection_masks.quick());
    let sp = surface_at(&qm.s, qm.path_at);
    finger_tap(&mut qm.s, 1, [sp.x, sp.y], 1000);
    assert!(qm.s.finger_object_held() && !qm.s.selection_masks.quick());
    invoke(&mut qm.s, CommandId::Eraser);
    assert!(!qm.s.finger_object_held() && qm.s.selection_masks.quick() && qm.s.is_erasing(), "choosing eraser restores selection mask");
    invoke(&mut qm.s, CommandId::ReturnToArtwork);
    assert_eq!(qm.s.engine.document().working.occurrence, Some(qm.paint_layer), "leaving selection mask returns to painter layer");

    let mut mask_sc = object_scene();
    mask_sc.s.dispatch(UiAction::Layer { action: LayerAction::AddMask { id: occurrence_token(mask_sc.paint_layer), replace: false } }).unwrap();
    let mask_target = mask_sc.s.engine.document().working.target;
    assert!(matches!(mask_target, Some(layer_core::authored::SourceTarget::Coverage(_))));
    let sp = surface_at(&mask_sc.s, mask_sc.path_at);
    finger_tap(&mut mask_sc.s, 1, [sp.x, sp.y], 1000);
    assert!(mask_sc.s.finger_object_held());
    mask_sc.s.dispatch(UiAction::SelectBrushSet { group: ToolGroup::Eraser }).unwrap();
    assert!(!mask_sc.s.finger_object_held() && mask_sc.s.engine.document().working.occurrence == Some(mask_sc.paint_layer)
        && mask_sc.s.engine.document().working.target == mask_target && mask_sc.s.is_erasing(), "tool set restores layer mask");

    let mut prev_sc = object_scene();
    invoke(&mut prev_sc.s, CommandId::Lasso);
    invoke(&mut prev_sc.s, CommandId::Brush);
    let sp = surface_at(&prev_sc.s, prev_sc.path_at);
    finger_tap(&mut prev_sc.s, 1, [sp.x, sp.y], 1000);
    prev_sc.s.dispatch(UiAction::PreviousTool).unwrap();
    assert!(!prev_sc.s.finger_object_held() && prev_sc.s.layer_interaction.tool == LayerCanvasTool::Select
        && prev_sc.s.engine.document().working.occurrence == Some(prev_sc.paint_layer), "PreviousTool restores layer and activates previous tool");
}

#[test]
fn finger_tool_table_borrows_eraser_lasso_and_blend_without_flashing() {
    const FLASH: u32 = regions::BRUSH | regions::SETTINGS_BAR | regions::CUSTOMIZATION | regions::SETTINGS;
    let tick = |s: &mut UiSession<Recorder>, ms: u64| -> u32 {
        let mut r = 0;
        for step in 0..8 {
            let t = 1_000_000_000 + (ms + step * 20) * 1_000_000;
            r |= s.frame(t, t).unwrap().regions;
            if !s.engine.has_active_stroke() && !s.engine.has_pending_input() && s.interaction.held_tool.is_none() { break; }
        }
        r
    };
    let modes = [FingerDrawing::Eraser, FingerDrawing::Lasso, FingerDrawing::Blend];
    let actives = [CommandId::Brush, CommandId::Eraser, CommandId::Text, CommandId::Move, CommandId::Hand];
    for mode in modes {
        for active in actives {
            let mut s = session(Platform::Android);
            s.set_device_class(DeviceClass::Tablet);
            s.state.settings.finger_drawing = mode;
            invoke(&mut s, active);
            let base_choice = s.current_tool_choice();
            let base_snap = UiSnapshot::from_state(s.state(), UiChange::default(), 0);
            let p0 = [300., 300.];
            let p1 = [380., 310.];
            let p2 = [340., 370.];

            let (cp0, undo0, strokes0, cam0) = (s.engine.checkpoint(), s.engine.undo_len(), s.engine.metrics().committed_strokes, s.state.camera.view());
            assert_eq!((undo0, s.command(CommandId::Undo).enabled, s.command(CommandId::Deselect).enabled), (0, false, false));
            s.renderer_mut().recorded_dabs.clear();
            let mut snap = base_snap.clone();
            let r_down = finger_sample(&mut s, 1, ContactPhase::Down, p0, 10);
            snap = snap.publish_session(&mut s, r_down.change, 0);
            assert_eq!((snap.brush.brush.preset, snap.document.layer_tools.tool), (base_snap.brush.brush.preset, base_snap.document.layer_tools.tool),
                "{mode:?}/{active:?}: mid-drag snapshot keeps current tool");
            finger_sample(&mut s, 1, ContactPhase::Move, p1, 30);
            finger_sample(&mut s, 1, ContactPhase::Move, p2, 50);
            finger_sample(&mut s, 1, ContactPhase::Up, p2, 70);
            let drag_reg = tick(&mut s, 90);
            let allowed = if mode == FingerDrawing::Lasso && active == CommandId::Move { regions::BRUSH } else { 0 };
            assert_eq!(drag_reg & (FLASH & !allowed), 0, "{mode:?}/{active:?}: drag end reports no toolbar/settings flash ({drag_reg:#x})");
            assert_eq!(s.state.brush, base_snap.brush.brush, "{mode:?}/{active:?}: brush unchanged");
            if allowed != 0 {
                assert!(s.state.tool_set.subtools.iter().any(|i| matches!(
                    i.action.unscoped(),
                    UiAction::Invoke { command: CommandId::ScaleRotate }
                        | UiAction::ChooseToolVariant { variant: ToolVariant::Command { command: CommandId::ScaleRotate }, .. }
                ) && !i.enabled), "Lasso/Move updates Transform availability in tool_set for empty selection");
            }
            assert_eq!(s.current_tool_choice(), base_choice, "{mode:?}/{active:?}: tool restored after drag");
            if active == CommandId::Hand {
                assert_ne!(s.state.camera.view(), cam0, "{mode:?}/Hand: finger pans like Object");
                assert_eq!((s.engine.checkpoint(), s.engine.metrics().committed_strokes, s.has_selection()), (cp0, strokes0, false));
            } else if mode == FingerDrawing::Lasso {
                assert!(s.has_selection(), "{mode:?}/{active:?}: lasso creates selection");
                assert!(s.command(CommandId::Deselect).enabled && s.command(CommandId::Undo).enabled,
                    "{mode:?}/{active:?}: Deselect and Undo enabled right after finger Up");
                assert_ne!(drag_reg & regions::COMMANDS, 0, "{mode:?}/{active:?}: Up publishes COMMANDS for Deselect/Undo");
                assert_eq!(s.engine.undo_len(), undo0 + 1, "{mode:?}/{active:?}: one undo step");
                invoke(&mut s, CommandId::Undo);
                assert!(!s.has_selection(), "{mode:?}/{active:?}: undo clears selection");
            } else {
                assert_eq!(s.engine.metrics().committed_strokes, strokes0 + 1, "{mode:?}/{active:?}: stroke committed");
                assert_eq!(s.engine.undo_len(), undo0 + 1, "{mode:?}/{active:?}: one undo step");
                assert!(s.command(CommandId::Undo).enabled, "{mode:?}/{active:?}: Undo enabled right after finger Up");
                assert_ne!(drag_reg & regions::COMMANDS, 0, "{mode:?}/{active:?}: Up publishes COMMANDS for Undo");
                let first = s.renderer_mut().recorded_dabs.first().expect("first dab").center;
                let expected = s.state.camera.input_transform().map(Point { x: p0[0], y: p0[1] });
                assert!(first.distance(expected) < 1.5, "{mode:?}/{active:?}: first sample in stroke");
                invoke(&mut s, CommandId::Undo);
                assert_eq!(s.engine.checkpoint(), cp0, "{mode:?}/{active:?}: undo restores artwork");
            }

            if active != CommandId::Hand {
                let mut reg = 0;
                reg |= finger_sample(&mut s, 2, ContactPhase::Down, p0, 400).change.regions;
                reg |= finger_sample(&mut s, 2, ContactPhase::Up, p0, 430).change.regions;
                reg |= tick(&mut s, 450);
                assert_eq!(reg & FLASH, 0, "{mode:?}/{active:?}: tap reports no toolbar/settings flash ({reg:#x})");
                assert_eq!(s.current_tool_choice(), base_choice, "{mode:?}/{active:?}: tool after tap");
                if mode != FingerDrawing::Lasso { invoke(&mut s, CommandId::Undo); }
            }

            let (cp_p, undo_p, cam_p) = (s.engine.checkpoint(), s.engine.undo_len(), s.state.camera.view());
            let mut reg_p = 0;
            reg_p |= finger_sample(&mut s, 10, ContactPhase::Down, [300., 300.], 1000).change.regions;
            reg_p |= finger_sample(&mut s, 11, ContactPhase::Down, [420., 300.], 1020).change.regions;
            assert_eq!(reg_p & (FLASH | regions::COMMANDS), 0, "{mode:?}/{active:?}: pinch withdrawal reports no flash ({reg_p:#x})");
            reg_p |= finger_sample(&mut s, 10, ContactPhase::Move, [250., 300.], 1050).change.regions;
            reg_p |= finger_sample(&mut s, 11, ContactPhase::Move, [470., 300.], 1050).change.regions;
            reg_p |= finger_sample(&mut s, 10, ContactPhase::Up, [250., 300.], 1080).change.regions;
            reg_p |= finger_sample(&mut s, 11, ContactPhase::Up, [470., 300.], 1080).change.regions;
            reg_p |= tick(&mut s, 1100);
            assert_eq!(reg_p & FLASH, 0, "{mode:?}/{active:?}: pinch reports no toolbar/settings flash ({reg_p:#x})");
            assert_eq!((s.current_tool_choice(), s.engine.checkpoint(), s.engine.undo_len()), (base_choice, cp_p, undo_p), "{mode:?}/{active:?}: pinch leaves nothing");
            assert_ne!(s.state.camera.view(), cam_p, "{mode:?}/{active:?}: pinch zooms");

            let (cp_2, undo_2) = (s.engine.checkpoint(), s.engine.undo_len());
            let mut reg_2 = 0;
            reg_2 |= finger_sample(&mut s, 20, ContactPhase::Down, [300., 300.], 2000).change.regions;
            reg_2 |= finger_sample(&mut s, 21, ContactPhase::Down, [360., 300.], 2020).change.regions;
            reg_2 |= finger_sample(&mut s, 20, ContactPhase::Up, [300., 300.], 2060).change.regions;
            reg_2 |= finger_sample(&mut s, 21, ContactPhase::Up, [360., 300.], 2070).change.regions;
            reg_2 |= tick(&mut s, 2100);
            assert_eq!(reg_2 & FLASH, 0, "{mode:?}/{active:?}: two-finger tap reports no flash ({reg_2:#x})");
            assert_eq!((s.current_tool_choice(), s.engine.checkpoint(), s.engine.undo_len()), (base_choice, cp_2, undo_2), "{mode:?}/{active:?}: two-finger tap leaves nothing");

            let (cp_h, undo_h) = (s.engine.checkpoint(), s.engine.undo_len());
            let mut reg_h = 0;
            reg_h |= finger_sample(&mut s, 30, ContactPhase::Down, [320., 320.], 3000).change.regions;
            let mid = 1_000_000_000 + 3050 * 1_000_000;
            reg_h |= s.frame(mid, mid).unwrap().regions;
            assert_eq!(reg_h & (FLASH | regions::COMMANDS), 0, "{mode:?}/{active:?}: pre-hold frame reports no flash ({reg_h:#x})");
            let hold_t = 1_000_000_000 + 3000 * 1_000_000 + canvas_hold_ns(&s) + 10_000_000;
            let _ = s.frame(hold_t, hold_t).unwrap();
            assert!(s.eyedropper.picking.previous.is_some(), "{mode:?}/{active:?}: hold opens picker");
            let _ = finger_sample(&mut s, 30, ContactPhase::Up, [320., 320.], 4200);
            let _ = tick(&mut s, 4210);
            if let Some(req) = s.renderer_mut().sample_requests.last().cloned() {
                s.renderer_mut().sample_reply = Some(layer_render::ColorSample { request_id: req.request_id, rgba: [0.2, 0.4, 0.8, 1.0], layer: None });
            }
            let _ = tick(&mut s, 4350);
            assert_eq!((s.current_tool_choice(), s.engine.checkpoint(), s.engine.undo_len()), (base_choice, cp_h, undo_h), "{mode:?}/{active:?}: hold restores tool and leaves nothing");

            if active != CommandId::Hand {
                let (cp_pen, strokes_pen) = (s.engine.checkpoint(), s.engine.metrics().committed_strokes);
                let _ = finger_sample(&mut s, 40, ContactPhase::Down, [300., 300.], 5000);
                let _ = pointer_stroke(&mut s, PointerKind::Pen, 80, [420., 420.], [480., 420.], 5030);
                let _ = finger_sample(&mut s, 40, ContactPhase::Up, [320., 300.], 5150);
                let _ = tick(&mut s, 5200);
                assert_eq!(s.current_tool_choice(), base_choice, "{mode:?}/{active:?}: pen wins and keeps base tool");
                if matches!(active, CommandId::Brush | CommandId::Eraser) {
                    assert_eq!(s.engine.metrics().committed_strokes, strokes_pen + 1, "{mode:?}/{active:?}: only pen stroke committed");
                    assert_ne!(s.engine.checkpoint(), cp_pen);
                }
            }
        }
    }

    let mut sized = session(Platform::Android);
    sized.set_device_class(DeviceClass::Tablet);
    sized.state.settings.finger_drawing = FingerDrawing::Eraser;
    invoke(&mut sized, CommandId::Eraser);
    sized.dispatch(UiAction::SetBrushSize { value: 48. }).unwrap();
    sized.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
    sized.dispatch(UiAction::SetBrushSize { value: 12. }).unwrap();
    finger_sample(&mut sized, 1, ContactPhase::Down, [300., 300.], 10);
    finger_sample(&mut sized, 1, ContactPhase::Move, [380., 310.], 30);
    sized.frame(1_050_000_000, 1_050_000_000).unwrap();
    assert!(sized.finger_tool_held() && (sized.engine.configured_brush().diameter - 48.).abs() < 1e-3, "the finger erases at 48");
    let quiet = sized.frame(1_066_000_000, 1_066_000_000).unwrap().regions;
    assert_eq!(quiet & regions::BRUSH, 0, "a held finger that does not move redraws no brush controls ({quiet:#x})");
    finger_sample(&mut sized, 1, ContactPhase::Up, [380., 310.], 80);
    tick(&mut sized, 100);
    assert!((sized.state.tool_settings.iter().find(|field| field.id == "size").unwrap().value - 12.).abs() < 1e-3, "Size shows the pen again");

    let mut sc = object_scene();
    sc.s.state.settings.finger_drawing = FingerDrawing::Blend;
    invoke(&mut sc.s, CommandId::Brush);
    sc.s.dispatch(UiAction::SelectLayer { id: occurrence_token(sc.vector_layer) }).unwrap();
    sc.s.dismiss_notice();
    finger_drag(&mut sc.s, 1, [300., 300.], [360., 300.], 1000);
    assert!(sc.s.state.notice.is_some(), "Blend on vector layer shows existing refusal notice");

    let mut sc_open = object_scene();
    sc_open.s.state.settings.finger_drawing = FingerDrawing::Eraser;
    invoke(&mut sc_open.s, CommandId::Text);
    let txt = surface_at(&sc_open.s, sc_open.text_at);
    let emp = surface_at(&sc_open.s, sc_open.empty_at);
    pointer_stroke(&mut sc_open.s, PointerKind::Pen, 90, [txt.x, txt.y], [txt.x, txt.y], 100);
    lay_out(&mut sc_open.s);
    assert!(sc_open.s.state.text_typing.is_some());
    finger_tap(&mut sc_open.s, 2, [emp.x, emp.y], 500);
    assert!(sc_open.s.state.text_typing.is_none(), "with open text, Eraser mode acts as Object and closes text on outside tap");

    let mut crop = crop_session();
    invoke(&mut crop, CommandId::Crop);
    crop.state.settings.finger_drawing = FingerDrawing::Lasso;
    let before_crop = crop_frame(&crop);
    let corner = on_surface(&crop, before_crop.corners()[2]);
    finger_drag(&mut crop, 3, [corner.x, corner.y], [corner.x - 40., corner.y - 30.], 1000);
    assert_ne!(crop_frame(&crop), before_crop, "during Crop, Lasso mode acts as Object on handles");
    assert!(!crop.has_selection(), "during Crop, Lasso mode does not create a lasso selection");
}

#[test]
fn finger_tool_hold_keeps_concurrent_updates_in_sync() {
    let assert_matches_full = |s: &mut UiSession<Recorder>, snap: &UiSnapshot, label: &str| {
        s.swap_held_finger_brush();
        let full = UiSnapshot::from_state(s.state(), UiChange::default(), 0);
        s.swap_held_finger_brush();
        assert_eq!(snap.brush.brush, full.brush.brush, "{label}: brush");
        assert_eq!(snap.brush.colors, full.brush.colors, "{label}: colors");
        assert_eq!(snap.brush.tool_settings, full.brush.tool_settings, "{label}: tool_settings");
        assert_eq!(snap.brush_settings.as_deref(), s.state.brush_settings.as_ref(), "{label}: brush_settings");
        assert_eq!(snap.document.layer_tools.tool, full.document.layer_tools.tool, "{label}: tool");
        assert_eq!(snap.commands, full.commands, "{label}: commands");
        assert_eq!(snap.settings.settings, full.settings.settings, "{label}: settings");
        assert_eq!(format!("{:?}", snap.customization), format!("{:?}", full.customization), "{label}: customization");
        assert_eq!(snap.layout.workspace, full.layout.workspace, "{label}: layout");
    };
    let step_frames = |s: &mut UiSession<Recorder>, snap: &mut UiSnapshot, ms: u64| {
        for step in 0..8 {
            let t = 1_000_000_000 + (ms + step * 20) * 1_000_000;
            let ch = s.frame(t, t).unwrap();
            *snap = snap.publish_session(s, ch, 0);
            if !s.engine.has_active_stroke() && !s.engine.has_pending_input() && s.interaction.held_tool.is_none() { break; }
        }
    };
    let (other_brush_id, eraser_preset) = {
        let mut s = session(Platform::Android);
        invoke(&mut s, CommandId::Brush);
        let brush = s.state.brush.preset;
        invoke(&mut s, CommandId::Eraser);
        (brush, s.state.brush.preset)
    };
    let baseline_dabs = {
        let mut s = session(Platform::Android);
        s.set_device_class(DeviceClass::Tablet);
        s.state.settings.finger_drawing = FingerDrawing::Eraser;
        invoke(&mut s, CommandId::Airbrush);
        let mut snap = UiSnapshot::from_state(s.state(), UiChange::default(), 0);
        s.renderer_mut().recorded_dabs.clear();
        let _ = finger_sample(&mut s, 1, ContactPhase::Down, [300., 300.], 10);
        let _ = finger_sample(&mut s, 1, ContactPhase::Move, [340., 300.], 30);
        let mid = 1_000_000_000 + 40 * 1_000_000;
        let _ = s.frame(mid, mid).unwrap();
        let _ = finger_sample(&mut s, 1, ContactPhase::Move, [380., 300.], 60);
        let _ = finger_sample(&mut s, 1, ContactPhase::Up, [380., 300.], 80);
        step_frames(&mut s, &mut snap, 100);
        s.renderer_mut().recorded_dabs.clone()
    };
    assert!(!baseline_dabs.is_empty());

    let cases: [(&str, UiAction); 10] = [
        ("color", UiAction::SetColor { rgba: [0.1, 0.8, 0.2, 1.0] }),
        ("size", UiAction::SetBrushSize { value: 42.0 }),
        ("strength", UiAction::SetBrushStrength { value: 0.45 }),
        ("hardness", UiAction::SetToolSetting { id: "hardness".into(), value: 0.25 }),
        ("reset_setting", UiAction::ResetToolSetting { id: "hardness".into() }),
        ("brush_editor", UiAction::BrushSettings { action: BrushSettingsAction::SetType { brush_type: crate::BrushType::Ink } }),
        ("tool", UiAction::Invoke { command: CommandId::Pencil }),
        ("brush", UiAction::SelectBrush { id: other_brush_id }),
        ("setting", UiAction::Preferences { action: PreferenceAction::Edit { id: PreferenceId::PanSpeed, value: PreferenceValue::Number(1.75) } }),
        ("layout", UiAction::Customize { action: CustomizationAction::SetTileStyle { panel: Panel::Toolbar, style: TileStyle::Labeled } }),
    ];
    for (name, action) in cases {
        let mut s = session(Platform::Android);
        s.set_device_class(DeviceClass::Tablet);
        s.state.settings.finger_drawing = FingerDrawing::Eraser;
        invoke(&mut s, CommandId::Airbrush);
        let default_hardness = s.state.tool_settings.iter().find(|t| t.id == "hardness").unwrap().value;
        if name == "reset_setting" {
            s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.25 }).unwrap();
        } else if name == "brush_editor" {
            s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        }
        let initial_preset = s.state.brush.preset;
        let eraser_values_before = s.tools.values(eraser_preset);
        let mut snap = UiSnapshot::from_state(s.state(), UiChange::default(), 0);
        s.renderer_mut().recorded_dabs.clear();

        let r_down = finger_sample(&mut s, 1, ContactPhase::Down, [300., 300.], 10);
        snap = snap.publish_session(&mut s, r_down.change, 0);
        let r_m1 = finger_sample(&mut s, 1, ContactPhase::Move, [340., 300.], 30);
        snap = snap.publish_session(&mut s, r_m1.change, 0);
        let mid = 1_000_000_000 + 40 * 1_000_000;
        let ch_mid = s.frame(mid, mid).unwrap();
        snap = snap.publish_session(&mut s, ch_mid, 0);
        assert!(s.finger_tool_held(), "{name}: hold active mid-stroke");

        let ch_act = s.dispatch(action).unwrap();
        snap = snap.publish_session(&mut s, ch_act, 0);
        assert_matches_full(&mut s, &snap, &format!("{name}/during"));

        let r_m2 = finger_sample(&mut s, 1, ContactPhase::Move, [380., 300.], 60);
        snap = snap.publish_session(&mut s, r_m2.change, 0);
        let r_up = finger_sample(&mut s, 1, ContactPhase::Up, [380., 300.], 80);
        snap = snap.publish_session(&mut s, r_up.change, 0);
        step_frames(&mut s, &mut snap, 100);
        assert!(!s.finger_tool_held(), "{name}: hold ended after Up");
        assert_matches_full(&mut s, &snap, &format!("{name}/after"));
        assert_eq!(s.tools.values(eraser_preset), eraser_values_before, "{name}: eraser saved settings unchanged");
        if !matches!(name, "tool" | "brush") {
            assert_eq!(s.renderer_mut().recorded_dabs, baseline_dabs, "{name}: finger stroke unchanged");
        }

        match name {
            "color" => {
                assert!((s.state.brush.color[1] - 0.8).abs() < 0.02, "color kept");
                assert_eq!(s.state.brush.preset, initial_preset, "color keeps pen brush");
            }
            "size" => {
                assert!((s.state.brush.diameter - 42.0).abs() < 0.01, "size kept on pen brush");
                assert_eq!(s.state.brush.preset, initial_preset, "size keeps pen brush");
            }
            "strength" => {
                let field = crate::ToolbarNumericBinding::BrushStrength.field(&s.state).unwrap();
                assert!((field.value - 0.45).abs() < 0.01, "strength kept on pen brush");
                assert_eq!(s.state.brush.preset, initial_preset, "strength keeps pen brush");
            }
            "hardness" => {
                let h = s.state.tool_settings.iter().find(|t| t.id == "hardness").unwrap().value;
                assert!((h - 0.25).abs() < 0.01, "hardness kept on pen brush");
                assert_eq!(s.state.brush.preset, initial_preset);
            }
            "reset_setting" => {
                let h = s.state.tool_settings.iter().find(|t| t.id == "hardness").unwrap().value;
                assert!((h - default_hardness).abs() < 0.01, "hardness reset on pen brush");
                assert_eq!(s.state.brush.preset, initial_preset);
            }
            "brush_editor" => {
                assert_eq!(crate::BrushType::of(s.engine.configured_brush()), Some(crate::BrushType::Ink), "brush editor change kept on pen brush");
                assert_eq!(s.state.brush.preset, initial_preset);
            }
            "tool" => assert_eq!(s.state.brush.tool, Tool::Pencil, "chosen tool kept"),
            "brush" => assert_eq!(s.state.brush.preset, other_brush_id, "chosen brush kept"),
            "setting" => assert!((s.state.settings.pan_speed - 1.75).abs() < 0.01, "setting kept"),
            "layout" => assert_eq!(s.state.workspace.layout.panel(Panel::Toolbar).unwrap().tile_style, TileStyle::Labeled, "layout kept"),
            _ => unreachable!(),
        }
    }
}

#[test]
fn small_frame_moves_from_inside_and_scales_from_handles_across_finger_pen_and_mouse() {
    let filled_rect = |id: u64, x0: f64, y0: f64, w: f64, h: f64| {
        use layer_core::authored::vector::*;
        let anchors = [[x0, y0], [x0 + w, y0], [x0 + w, y0 + h], [x0, y0 + h]].map(Anchor::corner);
        let fill = Fill { paint: Paint::color(layer_core::color::RgbColor::BLACK), unknown: None };
        PathItem::new(ItemId(id), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, true)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Fill(fill)])))
    };
    let make_scene = |zoom: f32, screen_w: f64, screen_h: f64| -> (UiSession<Recorder>, OccurrenceHandle, ItemId, [f64; 4]) {
        let mut s = session(Platform::Gtk);
        s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        s.install_text_layout(&(Arc::new(Typesetter::new(FONTS.clone())) as Arc<dyn TextLayout>));
        s.state.settings.finger_drawing = FingerDrawing::Object;
        invoke(&mut s, CommandId::NewVectorLayer);
        let layer = s.engine.document().working.occurrence.unwrap();
        let rect_w = screen_w / f64::from(zoom);
        let rect_h = screen_h / f64::from(zoom);
        let x0 = 400.;
        let y0 = 300.;
        put_paths(&mut s, layer, vec![filled_rect(90, x0, y0, rect_w, rect_h)]);
        let mut cam = s.state.camera.clone();
        cam.zoom = zoom;
        s.state.camera = cam;
        s.dispatch(UiAction::SelectLayer { id: occurrence_token(layer) }).unwrap();
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(layer, [ItemId(90)].into()).unwrap();
        let bounds = [x0, y0, x0 + rect_w, y0 + rect_h];
        (s, layer, ItemId(90), bounds)
    };

    for screen_h in [25.0_f64, 48.0, 200.0] {
        let screen_w = 100.0_f64.max(screen_h);
        let half_w = screen_w * 0.5;
        let half_h = screen_h * 0.5;
        let clamped_inside = screen_h < 48.0;
        let cases = [
            ("centre", [0.0_f64, 0.0_f64], true, true),
            ("bottom_right10_in5", [10.0, half_h - 5.0], clamped_inside, true),
            ("bottom_in7", [0.0, half_h - 7.0], clamped_inside, true),
            ("top_in7", [0.0, -half_h + 7.0], clamped_inside, true),
            ("bottom_in5", [0.0, half_h - 5.0], false, true),
            ("top_in5", [0.0, -half_h + 5.0], false, true),
            ("corner", [-half_w, -half_h], false, true),
            ("outside8", [0.0, -half_h - 8.0], false, false),
        ];
        for kind in [PointerKind::Touch, PointerKind::Pen, PointerKind::Mouse] {
            for (label, screen_from_centre, expect_move, inside) in cases {
                let (mut s, layer, item, bounds) = make_scene(0.34, screen_w, screen_h);
                let cx = (bounds[0] + bounds[2]) * 0.5;
                let cy = (bounds[1] + bounds[3]) * 0.5;
                let c_sp = surface_at(&s, [cx, cy]);
                if kind == PointerKind::Touch {
                    invoke(&mut s, CommandId::Brush);
                    finger_tap(&mut s, 1, [c_sp.x, c_sp.y], 100);
                    assert!(s.finger_object_held(), "{screen_h}/{kind:?}/{label}: finger hold active");
                }
                let start = [c_sp.x + screen_from_centre[0] as f32, c_sp.y + screen_from_centre[1] as f32];
                let delta_y = if screen_from_centre[1] < 0. { -25. } else { 25. };
                let end = [start[0] + 40., start[1] + delta_y];

                if kind != PointerKind::Touch {
                    let hover = PenEvent {
                        device_id: 1, sequence: 1, timestamp_ns: 1_000_000_050, view_revision: s.state.camera.revision,
                        surface_position: Point { x: start[0], y: start[1] }, pressure: 0., tilt_radians: [0.; 2],
                        twist_radians: 0., distance: 0., phase: PenPhase::Hover,
                        tool: if kind == PointerKind::Pen { ToolKind::Pen } else { ToolKind::Mouse }, flags: layer_engine::SampleFlags::PRIMARY,
                    };
                    s.cursor_input(Some(hover));
                    let mut segs = Vec::new();
                    s.append_layer_overlay(&mut segs);
                    let hovered_path = segs.iter().filter(|seg| seg.marker == 1.).count() > 1;
                    assert_eq!(hovered_path, expect_move && inside, "{screen_h}/{kind:?}/{label}: hover agrees with drag");
                }

                let before = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap();
                let bw = before[2] - before[0];
                let bh = before[3] - before[1];
                if kind == PointerKind::Touch {
                    finger_drag(&mut s, 2, start, end, 400);
                } else {
                    pointer_stroke(&mut s, kind, 20, start, end, 400);
                }
                let after = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap();
                let aw = after[2] - after[0];
                let ah = after[3] - after[1];
                if expect_move {
                    assert!((aw - bw).abs() < 1.0 && (ah - bh).abs() < 1.0, "{screen_h}/{kind:?}/{label}: expected move, got size ({bw:.1},{bh:.1}) -> ({aw:.1},{ah:.1})");
                    assert!((after[0] - before[0]).abs() > 20., "{screen_h}/{kind:?}/{label}: moved position");
                } else {
                    assert!((aw - bw).abs() > 5. || (ah - bh).abs() > 5., "{screen_h}/{kind:?}/{label}: expected scale, got size ({bw:.1},{bh:.1}) -> ({aw:.1},{ah:.1})");
                }
            }
        }
    }

    let mut t_sc = session(Platform::Gtk);
    t_sc.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    t_sc.install_text_layout(&(Arc::new(Typesetter::new(FONTS.clone())) as Arc<dyn TextLayout>));
    t_sc.state.settings.finger_drawing = FingerDrawing::Object;
    start_text(&mut t_sc);
    write(&mut t_sc, "Hello there");
    text(&mut t_sc, TextAction::Done);
    let t_layer = t_sc.engine.document().working.occurrence.unwrap();
    let t_id = t_sc.engine.document().scene().vector_layer(t_layer).unwrap().texts().next().unwrap().id;
    let tb = t_sc.engine.document().scene().vector_layer(t_layer).unwrap().item_bounds(t_id).unwrap();
    let mut cam = t_sc.state.camera.clone();
    cam.zoom = (25.0 / (tb[3] - tb[1])) as f32;
    t_sc.state.camera = cam;
    invoke(&mut t_sc, CommandId::Brush);
    let t_mid = surface_at(&t_sc, [(tb[0] + tb[2]) * 0.5, (tb[1] + tb[3]) * 0.5]);
    finger_tap(&mut t_sc, 1, [t_mid.x, t_mid.y], 100);
    assert!(t_sc.finger_object_held(), "small text selected by finger");
    let t_bot = surface_at(&t_sc, [(tb[0] + tb[2]) * 0.5, tb[3]]);
    let t_start = [t_bot.x + 10., t_bot.y - 5.];
    finger_drag(&mut t_sc, 2, t_start, [t_start[0] + 40., t_start[1] + 25.], 300);
    let tb_after = t_sc.engine.document().scene().vector_layer(t_layer).unwrap().item_bounds(t_id).unwrap();
    assert!(((tb_after[2] - tb_after[0]) - (tb[2] - tb[0])).abs() < 1.0 && ((tb_after[3] - tb_after[1]) - (tb[3] - tb[1])).abs() < 1.0, "small Hello there text moves instead of scaling");
    assert!((tb_after[0] - tb[0]).abs() > 20., "small Hello there text shifted");

    for (label, angle, mirror) in [("rotated", std::f64::consts::FRAC_PI_6, false), ("mirrored", 0.0_f64, true)] {
        for kind in [PointerKind::Touch, PointerKind::Pen, PointerKind::Mouse] {
            let mut o_sc = session(Platform::Gtk);
            o_sc.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
            o_sc.state.settings.finger_drawing = FingerDrawing::Object;
            let (s, c) = angle.sin_cos();
            let sx = if mirror { -1. } else { 1. };
            let mut image = layer_core::ImageObject::new(layer_core::authored::Image::new(
                rgba8_source([200, 25], |_, _| [200, 60, 40, 255]),
            ));
            image.affine = layer_core::authored::Affine64([sx * c, sx * s, -s, c, 500., 400.]);
            let (o_layer, edit) = o_sc.engine.document().create_object_layer_edit("Sticker", image, None, 0).unwrap();
            o_sc.engine.apply_edit(edit).unwrap();
            let handle = o_sc.engine.document().scene().object_handle(o_layer).unwrap();
            let mut cam = o_sc.state.camera.clone();
            cam.zoom = 1.0;
            o_sc.state.camera = cam;
            let a0 = o_sc.engine.document().scene().object(handle).unwrap().affine;
            let mid = a0.map([100., 12.5]);
            if kind == PointerKind::Touch {
                invoke(&mut o_sc, CommandId::Brush);
                let sp = surface_at(&o_sc, mid);
                finger_tap(&mut o_sc, 1, [sp.x, sp.y], 100);
                assert!(o_sc.finger_object_held(), "{label}/{kind:?}: finger holds small object");
            } else {
                o_sc.dispatch(UiAction::SelectLayer { id: occurrence_token(o_layer) }).unwrap();
                invoke(&mut o_sc, CommandId::Move);
            }
            let bot_mid = a0.map([100., 25.]);
            let right_dir = [a0.0[0] * sx, a0.0[1] * sx];
            let inward_dir = [-a0.0[2], -a0.0[3]];
            let probe = [bot_mid[0] + right_dir[0] * 10. + inward_dir[0] * 5., bot_mid[1] + right_dir[1] * 10. + inward_dir[1] * 5.];
            let p_sp = surface_at(&o_sc, probe);
            let start = [p_sp.x, p_sp.y];
            let end = [start[0] + 40., start[1] + 25.];
            if kind == PointerKind::Touch {
                finger_drag(&mut o_sc, 2, start, end, 400);
            } else {
                pointer_stroke(&mut o_sc, kind, 20, start, end, 400);
            }
            let a1 = o_sc.engine.document().scene().object(handle).unwrap().affine;
            assert!((a1.0[0].hypot(a1.0[1]) - a0.0[0].hypot(a0.0[1])).abs() < 1e-2 && (a1.0[2].hypot(a1.0[3]) - a0.0[2].hypot(a0.0[3])).abs() < 1e-2,
                "{label}/{kind:?}: small image object moved without scaling");
            assert!((a1.0[4] - a0.0[4]).hypot(a1.0[5] - a0.0[5]) > 20., "{label}/{kind:?}: small image object shifted");
        }
    }

    let mut b_sc = session(Platform::Gtk);
    b_sc.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    b_sc.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut b_sc, CommandId::Balloon);
    drag_canvas(&mut b_sc, 10, [400., 300.], [700., 380.]);
    text(&mut b_sc, TextAction::Done);
    let b_layer = b_sc.engine.document().working.occurrence.unwrap();
    invoke(&mut b_sc, CommandId::Move);
    let b_id = b_sc.engine.document().scene().vector_layer(b_layer).unwrap().records().find_map(|(_, r)| r.path().filter(|p| p.balloon.is_some()).map(|p| p.id)).unwrap();
    b_sc.select_vector_items(b_layer, [b_id].into()).unwrap();
    let (_, _, b_path, to_canvas) = b_sc.selected_single_balloon().unwrap();
    let body_frame = b_path.balloon.as_deref().unwrap().bodies[0].frame;
    let mut cam = b_sc.state.camera.clone();
    cam.zoom = (25.0 / (body_frame[3] * to_canvas.0[3].abs())) as f32;
    b_sc.state.camera = cam;
    let top_mid = to_canvas.map([body_frame[0] + body_frame[2] * 0.5, body_frame[1]]);
    let b_top_sp = surface_at(&b_sc, top_mid);
    let b_start = [b_top_sp.x + 10., b_top_sp.y + 5.];
    let bb = b_sc.engine.document().scene().vector_layer(b_layer).unwrap().item_bounds(b_id).unwrap();
    pointer_stroke(&mut b_sc, PointerKind::Mouse, 30, b_start, [b_start[0] + 40., b_start[1] + 25.], 600);
    let bb_after = b_sc.engine.document().scene().vector_layer(b_layer).unwrap().item_bounds(b_id).unwrap();
    assert!(((bb_after[2] - bb_after[0]) - (bb[2] - bb[0])).abs() < 1.0 && ((bb_after[3] - bb_after[1]) - (bb[3] - bb[1])).abs() < 1.0, "small balloon moves instead of scaling");
    assert!((bb_after[0] - bb[0]).abs() > 20., "small balloon shifted");
    let (_, _, b_path2, to_canvas2) = b_sc.selected_single_balloon().unwrap();
    let body_frame2 = b_path2.balloon.as_deref().unwrap().bodies[0].frame;
    let out_sp = surface_at(&b_sc, to_canvas2.map([body_frame2[0] + body_frame2[2] * 0.5, body_frame2[1]]));
    let b_out = [out_sp.x, out_sp.y - 8.];
    pointer_stroke(&mut b_sc, PointerKind::Mouse, 35, b_out, [b_out[0], b_out[1] - 30.], 800);
    let bb_scaled = b_sc.engine.document().scene().vector_layer(b_layer).unwrap().item_bounds(b_id).unwrap();
    assert!(((bb_scaled[3] - bb_scaled[1]) - (bb_after[3] - bb_after[1])).abs() > 10., "small balloon scales from 8 px outside handle");

    let mut crop = crop_session();
    invoke(&mut crop, CommandId::Crop);
    let mut cam = crop.state.camera.clone();
    cam.zoom = 0.25;
    crop.state.camera = cam;
    let small_frame = crop::CropFrame { center: Point { x: 500., y: 400. }, size: [400., 100.], angle: 0. };
    crop.operation.crop.as_mut().unwrap().set_frame(small_frame);
    let c_mid = surface_at(&crop, [500., 400.]);
    let c_start = [c_mid.x + 10., c_mid.y + 7.5];
    pointer_stroke(&mut crop, PointerKind::Mouse, 40, c_start, [c_start[0] + 30., c_start[1] + 20.], 700);
    let cf = crop_frame(&crop);
    assert!((cf.size[0] - 400.).abs() < 1.0 && (cf.size[1] - 100.).abs() < 1.0, "small crop moves instead of scaling: {:?}", cf.size);
    assert!((cf.center.x - 500.).abs() > 20., "small crop shifted");
}

fn finger_eraser_with_an_unloaded_image() -> (UiSession<Recorder>, String, std::sync::Arc<[u8]>) {
    let mut s = session(Platform::Android);
    s.set_device_class(DeviceClass::Tablet);
    s.state.settings.finger_drawing = FingerDrawing::Eraser;
    let borrowed = layer_core::DefaultBrushPreset::TornPaper as u32;
    s.dispatch(UiAction::SelectBrush { id: borrowed }).unwrap();
    invoke(&mut s, CommandId::Brush);
    let pixels: std::sync::Arc<[u8]> = vec![220u8; 16 * 16].into();
    let tip = layer_core::tip_masks::tip_identity(16, 16, &pixels);
    s.try_mutate_session(|m| m.tools.set_tip(borrowed, crate::TipTarget::Primary,
        crate::brush_settings::SavedBrushTip::image(layer_core::tip_masks::tip_asset_id(&tip)))).unwrap();
    finger_frames(&mut s, 1);
    assert_eq!(tip_request(&s, &tip), None, "the image is not wanted before the finger draws");
    (s, tip, pixels)
}

#[test]
fn a_finger_eraser_asks_the_host_for_its_brush_image_and_draws_once_it_arrives() {
    let (mut s, tip, pixels) = finger_eraser_with_an_unloaded_image();
    let base = s.current_tool_choice();
    let mut regions = finger_sample(&mut s, 1, ContactPhase::Down, [300., 300.], 10).change.regions;
    for ms in [12, 14] { regions |= s.frame(1_000_000_000 + ms * 1_000_000, 1_000_000_000 + ms * 1_000_000).unwrap().regions; }
    assert!(tip_request(&s, &tip).is_some() && regions & regions::HOST != 0, "the host hears about the image at the touch");
    assert_eq!(regions & regions::SETTINGS_BAR, 0, "the pen's tool settings stay as they are");
    finger_sample(&mut s, 1, ContactPhase::Move, [380., 310.], 30);
    s.dispatch(UiAction::SetBrushSize { value: 77. }).unwrap();
    finger_sample(&mut s, 1, ContactPhase::Up, [380., 310.], 50);
    finger_frames(&mut s, 60);
    assert!(s.holding_input() && s.engine.metrics().committed_strokes == 0);
    s.tip_loaded(&tip, 16, 16, pixels).unwrap();
    assert_eq!(s.engine.configured_brush().tip.assets(), [layer_core::AssetId::from(layer_core::tip_masks::tip_asset_id(&tip).as_str())]);
    for step in 0..12 { finger_frames(&mut s, 80 + step * 20); }
    assert_eq!(s.engine.metrics().committed_strokes, 1, "the waiting stroke is drawn");
    assert_eq!((s.current_tool_choice(), s.state.brush.diameter), (base, 77.), "the pen keeps its tool and gets the new size");
}

#[test]
fn a_waiting_finger_stroke_that_is_dropped_gives_the_tool_back() {
    for ending in ["cancel", "failed"] {
        let (mut s, tip, _) = finger_eraser_with_an_unloaded_image();
        let (base, brush) = (s.current_tool_choice(), s.engine.configured_brush().clone());
        finger_sample(&mut s, 1, ContactPhase::Down, [300., 300.], 10);
        finger_sample(&mut s, 1, ContactPhase::Move, [380., 310.], 30);
        assert!(s.holding_input(), "{ending}");
        if ending == "cancel" { finger_sample(&mut s, 1, ContactPhase::Cancel, [380., 310.], 50); } else {
            let request = tip_request(&s, &tip).unwrap();
            s.dispatch(UiAction::CompleteRequest { id: request, error: Some("missing".into()) }).unwrap();
            finger_sample(&mut s, 1, ContactPhase::Up, [380., 310.], 50);
        }
        for step in 0..12 { finger_frames(&mut s, 80 + step * 20); }
        assert!(!s.holding_input() && s.finger.tool_hold.is_none(), "{ending}");
        assert_eq!(s.engine.metrics().committed_strokes, 0, "{ending}");
        assert_eq!((s.current_tool_choice(), s.engine.configured_brush().clone()), (base, brush), "{ending}: the pen keeps its tool");
    }
}

#[test]
fn a_finger_stroke_right_after_a_pen_stroke_waits_for_its_own_tool() {
    for (mode, preset) in [(FingerDrawing::Eraser, layer_core::DefaultBrushPreset::HardEraser), (FingerDrawing::Blend, layer_core::DefaultBrushPreset::Smudge)] {
        let mut s = session(Platform::Android);
        s.set_device_class(DeviceClass::Tablet);
        s.state.settings.finger_drawing = mode;
        s.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
        invoke(&mut s, CommandId::Brush);
        let base = s.current_tool_choice();
        finger_frames(&mut s, 1);
        for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] { s.pen(event(&s, sequence, phase, 0.5)); }
        finger_sample(&mut s, 7, ContactPhase::Down, [300., 300.], 20);
        for step in 0..3 { finger_frames(&mut s, 24 + step * 6); }
        assert_eq!(s.current_tool_choice().preset, preset as u32, "{mode:?}: the finger draws with its own tool");
        finger_sample(&mut s, 7, ContactPhase::Move, [380., 310.], 50);
        finger_sample(&mut s, 7, ContactPhase::Up, [380., 310.], 60);
        for step in 0..12 { finger_frames(&mut s, 80 + step * 20); }
        assert_eq!(s.engine.metrics().committed_strokes, 2, "{mode:?}");
        assert_eq!(s.current_tool_choice(), base, "{mode:?}: the pen keeps its tool");
    }
}

#[test]
fn finger_object_handle_and_started_body_drag_do_not_open_color_picker() {
    use layer_core::authored::{
        Affine64,
        text::{TextRange, TextState},
        vector::{Anchor, Fill, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Style, Subpath},
    };
    use crate::session::transform_frame::FrameHandle;

    let make_s = |mode: FingerDrawing| {
        let mut s = session(Platform::Gtk);
        s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        s.install_text_layout(&(Arc::new(Typesetter::new(FONTS.clone())) as Arc<dyn TextLayout>));
        s.state.camera.zoom = 1.0;
        s.state.camera.revision += 1;
        s.state.settings.finger_drawing = mode;
        s
    };
    let mid_of = |b: [f64; 4]| [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5];
    let hold_ms = |s: &UiSession<Recorder>| (canvas_hold_ns(s) / 1_000_000) + 150;
    let drag_with_pause = |s: &mut UiSession<Recorder>, id: u64, from: [f64; 2], small: [f64; 2], end: [f64; 2], t0: u64, tag: &str| {
        let (p0, p1, p2, pause, fg) = (surface_at(s, from), surface_at(s, small), surface_at(s, end), hold_ms(s), s.state.colors.foreground);
        finger_sample(s, id, ContactPhase::Down, [p0.x, p0.y], t0);
        finger_frames(s, t0 + 2);
        finger_sample(s, id, ContactPhase::Move, [p1.x, p1.y], t0 + 30);
        finger_frames(s, t0 + 32);
        for dt in (60..=pause).step_by(60) { finger_frames(s, t0 + 30 + dt); }
        assert!(s.touch.contacts.single_hold_contact().is_some()
            && s.touch.contacts.repeat_deadline().is_some_and(|d| d <= 1_000_000_000 + (t0 + 30 + pause) * 1_000_000),
            "{tag}: hold deadline elapsed while armed");
        assert!(s.eyedropper.picking.previous.is_none() && s.color_picker_overlay().is_none(), "{tag}: pause opened picker");
        finger_sample(s, id, ContactPhase::Move, [p2.x, p2.y], t0 + 30 + pause + 30);
        finger_frames(s, t0 + 30 + pause + 32);
        finger_sample(s, id, ContactPhase::Up, [p2.x, p2.y], t0 + 30 + pause + 60);
        finger_frames(s, t0 + 30 + pause + 62);
        assert!(s.eyedropper.picking.previous.is_none() && s.color_picker_overlay().is_none(), "{tag}: picker stayed closed");
        assert_eq!(s.state.colors.foreground, fg, "{tag}: color unchanged");
    };
    let still_hold_picks = |s: &mut UiSession<Recorder>, id: u64, at: [f64; 2], t0: u64, tag: &str| {
        let (p, pause) = (surface_at(s, at), hold_ms(s));
        finger_sample(s, id, ContactPhase::Down, [p.x, p.y], t0);
        finger_frames(s, t0 + 2);
        for dt in (60..=pause).step_by(60) { finger_frames(s, t0 + dt); }
        assert!(s.eyedropper.picking.previous.is_some() && s.color_picker_overlay().is_some(), "{tag}: holding still opens picker");
        picker_reply(s, [0.2, 0.4, 0.8, 1.]);
        finger_sample(s, id, ContactPhase::Up, [p.x, p.y], t0 + pause + 30);
        finger_frames(s, t0 + pause + 32);
        assert!(s.eyedropper.picking.previous.is_none(), "{tag}: picker closes on lift");
    };
    let tap_doc = |s: &mut UiSession<Recorder>, id: u64, at: [f64; 2], t: u64| {
        let sp = surface_at(s, at);
        finger_tap(s, id, [sp.x, sp.y], t);
    };
    let vec_handle = |s: &UiSession<Recorder>, want: FrameHandle| {
        s.vector_frame().unwrap().handles(f64::from(s.ruler_unit())).into_iter().find(|(h, _)| *h == want).unwrap().1
    };

    for (tag, mode, held) in [("text_object", FingerDrawing::Object, true), ("text_draw_move", FingerDrawing::On, false)] {
        let mut s = make_s(mode);
        start_text(&mut s);
        text(&mut s, TextAction::Look { look: TextLook::Size(48.) });
        write(&mut s, "Hello");
        text(&mut s, TextAction::Done);
        let layer = s.engine.document().working.occurrence.unwrap();
        let tid = s.engine.document().scene().vector_layer(layer).unwrap().texts().next().unwrap().id;
        let bounds = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(tid).unwrap();
        if held {
            invoke(&mut s, CommandId::Brush);
            let at = mid_of(bounds(&s));
            tap_doc(&mut s, 1, at, 50);
            assert!(s.finger_object_held());
        } else {
            invoke(&mut s, CommandId::Move);
            s.select_vector_items(layer, [tid].into()).unwrap();
        }
        let rot = vec_handle(&s, FrameHandle::Rotate);
        let (u0, p0) = (s.engine.undo_len(), s.engine.document().scene().vector_layer(layer).unwrap().text_item(tid).unwrap().placement);
        drag_with_pause(&mut s, 10, rot, [rot[0] + 4., rot[1]], [rot[0] + 40., rot[1] + 20.], 200, &format!("{tag}_handle"));
        assert_eq!(s.engine.undo_len(), u0 + 1, "{tag}_handle: one undo step");
        assert_ne!(s.engine.document().scene().vector_layer(layer).unwrap().text_item(tid).unwrap().placement, p0, "{tag}_handle: turn kept");

        let (b2, u1) = (bounds(&s), s.engine.undo_len());
        let mid2 = mid_of(b2);
        drag_with_pause(&mut s, 11, mid2, [mid2[0] + 5., mid2[1]], [mid2[0] + 45., mid2[1] + 20.], 2_000, &format!("{tag}_body"));
        assert_eq!(s.engine.undo_len(), u1 + 1, "{tag}_body: one undo step");
        let b3 = bounds(&s);
        assert!((b3[0] - b2[0]).abs() > 20., "{tag}_body: move kept");
        still_hold_picks(&mut s, 12, mid_of(b3), 4_000, &format!("{tag}_body_still"));
    }

    {
        let mut s = make_s(FingerDrawing::Object);
        invoke(&mut s, CommandId::NewVectorLayer);
        let layer = s.engine.document().working.occurrence.unwrap();
        let anchors = [[300., 300.], [440., 300.], [440., 380.], [300., 380.]].map(Anchor::corner);
        put_paths(&mut s, layer, vec![PathItem::new(ItemId(40), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, true)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(layer_core::color::RgbColor::BLACK), unknown: None })])))]);
        let bounds = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(ItemId(40)).unwrap();
        invoke(&mut s, CommandId::Brush);
        tap_doc(&mut s, 20, [370., 340.], 50);
        assert!(s.finger_object_held());
        let (corner, u0, b0) = (vec_handle(&s, FrameHandle::Scale([1., 1.])), s.engine.undo_len(), bounds(&s));
        drag_with_pause(&mut s, 21, corner, [corner[0] + 4., corner[1] + 2.], [corner[0] + 40., corner[1] + 25.], 200, "shape_handle");
        assert_eq!(s.engine.undo_len(), u0 + 1, "shape_handle: one undo step");
        let b1 = bounds(&s);
        assert!((b1[2] - b0[2]).abs() > 20., "shape_handle: scale kept");

        let (mid, u1) = (mid_of(b1), s.engine.undo_len());
        drag_with_pause(&mut s, 22, mid, [mid[0] + 5., mid[1]], [mid[0] + 45., mid[1] + 20.], 2_000, "shape_body");
        assert_eq!(s.engine.undo_len(), u1 + 1, "shape_body: one undo step");
        let b2 = bounds(&s);
        assert!((b2[0] - b1[0]).abs() > 20., "shape_body: move kept");
        still_hold_picks(&mut s, 23, mid_of(b2), 4_000, "shape_body_still");
    }

    {
        let mut s = make_s(FingerDrawing::Object);
        let mut img = layer_core::ImageObject::new(layer_core::authored::Image::new(rgba8_source([140, 80], |_, _| [40, 120, 200, 255])));
        img.affine = Affine64([1., 0., 0., 1., 300., 300.]);
        let (layer, edit) = s.engine.document().create_object_layer_edit("Pic", img, None, 0).unwrap();
        s.engine.apply_edit(edit).unwrap();
        let handle = s.engine.document().scene().object_handle(layer).unwrap();
        invoke(&mut s, CommandId::Brush);
        tap_doc(&mut s, 30, [370., 340.], 50);
        assert!(s.finger_object_held());
        let handle_doc = |s: &UiSession<Recorder>, idx: usize| s.pointer64(s.object_handle_points()[idx].map(|v| v * s.surface_scale()));
        let (rot, u0) = (handle_doc(&s, 8), s.engine.undo_len());
        drag_with_pause(&mut s, 31, rot, [rot[0] + 4., rot[1]], [rot[0] + 40., rot[1] + 20.], 200, "image_rotate");
        assert_eq!(s.engine.undo_len(), u0 + 1, "image_rotate: one undo step");
        let a1 = s.engine.document().scene().object(handle).unwrap().affine;
        assert!(a1.0[1].abs() > 0.1, "image_rotate: turn kept");

        let piv = handle_doc(&s, 9);
        drag_with_pause(&mut s, 32, piv, [piv[0] + 3., piv[1]], [piv[0] + 25., piv[1] + 10.], 2_000, "image_pivot");
        let piv_after = handle_doc(&s, 9);
        assert!((piv_after[0] - piv[0]).hypot(piv_after[1] - piv[1]) > 15., "image_pivot: pivot moved");

        let (body, u1) = (a1.map([20., 20.]), s.engine.undo_len());
        drag_with_pause(&mut s, 33, body, [body[0] + 5., body[1]], [body[0] + 45., body[1] + 20.], 4_000, "image_body");
        assert_eq!(s.engine.undo_len(), u1 + 1, "image_body: one undo step");
        let a2 = s.engine.document().scene().object(handle).unwrap().affine;
        assert!((a2.0[4] - a1.0[4]).hypot(a2.0[5] - a1.0[5]) > 20., "image_body: move kept");
        still_hold_picks(&mut s, 34, a2.map([20., 20.]), 6_000, "image_body_still");
    }

    {
        let mut s = make_s(FingerDrawing::Object);
        pick_ruler(&mut s, RulerKind::Straight);
        guide_drag(&mut s, &[[250., 350.], [550., 350.]]);
        let rid = s.selected_ruler().unwrap().id;
        let geom = |s: &UiSession<Recorder>| s.engine.document().rulers().find(|r| r.id == rid).unwrap().geometry;
        invoke(&mut s, CommandId::Brush);
        tap_doc(&mut s, 40, [400., 350.], 50);
        assert!(s.finger_object_held());
        let (end, u0, g0) = (s.selected_ruler().unwrap().geometry.handles().1.unwrap(), s.engine.undo_len(), geom(&s));
        let ep = [f64::from(end.x), f64::from(end.y)];
        drag_with_pause(&mut s, 41, ep, [ep[0], ep[1] + 4.], [ep[0], ep[1] + 60.], 200, "ruler_handle");
        assert_eq!(s.engine.undo_len(), u0 + 1, "ruler_handle: one undo step");
        let g1 = geom(&s);
        assert_ne!(g1, g0, "ruler_handle: change kept");

        pick_ruler(&mut s, RulerKind::Straight);
        let mid_of_ruler = |g: layer_core::RulerGeometry| {
            let (a, b) = g.handles();
            let b = b.unwrap();
            [f64::from(a.x + b.x) * 0.5, f64::from(a.y + b.y) * 0.5]
        };
        let (mid, step, u1) = (mid_of_ruler(g1), f64::from(s.touch_policy().slop) * 1.3, s.engine.undo_len());
        drag_with_pause(&mut s, 42, mid, [mid[0], mid[1] + step], [mid[0], mid[1] + 60.], 2_000, "ruler_body");
        assert_eq!(s.engine.undo_len(), u1 + 1, "ruler_body: one undo step");
        let g2 = geom(&s);
        assert_ne!(g2, g1, "ruler_body: move kept");
        still_hold_picks(&mut s, 43, mid_of_ruler(g2), 4_000, "ruler_body_still");
    }

    {
        let mut s = make_s(FingerDrawing::Object);
        start_text(&mut s);
        text(&mut s, TextAction::Look { look: TextLook::Size(56.) });
        write(&mut s, "A B");
        text(&mut s, TextAction::Done);
        let layer = s.engine.document().working.occurrence.unwrap();
        let tid = s.engine.document().scene().vector_layer(layer).unwrap().texts().next().unwrap().id;
        text(&mut s, TextAction::Edit);
        text(&mut s, TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false });
        text(&mut s, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: true });
        let letter_center = |s: &UiSession<Recorder>| {
            let ed = s.editable_text_with_transforms(layer, tid).unwrap();
            let q = super::text_letters::LetterGeometry::new(&ed.story, &ed.result).units[0].treated_quads[0];
            ed.plane.map([(q[0][0] + q[2][0]) * 0.5, (q[0][1] + q[2][1]) * 0.5]).unwrap()
        };
        assert_eq!(s.highlighted_letters().unwrap().1, TextRange::new(0, 1));
        let rot = s.letter_box().unwrap().turn_stem()[1];
        let u0 = s.engine.undo_len();
        drag_with_pause(&mut s, 51, rot, [rot[0] + 4., rot[1]], [rot[0] + 40., rot[1] + 20.], 200, "letter_handle");
        lay_out(&mut s);
        assert_eq!(s.engine.undo_len(), u0 + 1, "letter_handle: one undo step");
        let treatment = |s: &UiSession<Recorder>| match s.engine.document().scene().vector_layer(layer).unwrap().text_item(tid).unwrap().state() {
            TextState::Editable { story, .. } => story.treatment_at(TextRange::new(0, 1)).cloned().unwrap(),
            _ => unreachable!(),
        };
        assert!(treatment(&s).transform.unwrap().turn.abs() > 0.1, "letter_handle: turn kept");

        let (c2, step, u1) = (letter_center(&s), f64::from(s.touch_policy().slop) * 1.3, s.engine.undo_len());
        drag_with_pause(&mut s, 52, c2, [c2[0] + step, c2[1]], [c2[0] + 45., c2[1] + 20.], 2_000, "letter_body");
        lay_out(&mut s);
        assert_eq!(s.engine.undo_len(), u1 + 1, "letter_body: one undo step");
        assert!(treatment(&s).offset.unwrap()[0].value.abs() > 0.2, "letter_body: move kept");
        let c3 = letter_center(&s);
        still_hold_picks(&mut s, 53, c3, 4_000, "letter_body_still");
    }

    for mode in FingerDrawing::ALL {
        let mut s = make_s(mode);
        invoke(&mut s, CommandId::NewVectorLayer);
        let layer = s.engine.document().working.occurrence.unwrap();
        let anchors = [[300., 300.], [440., 300.], [440., 380.], [300., 380.]].map(Anchor::corner);
        put_paths(&mut s, layer, vec![PathItem::new(ItemId(41), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, true)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(layer_core::color::RgbColor::BLACK), unknown: None })])))]);
        invoke(&mut s, CommandId::Brush);
        still_hold_picks(&mut s, 60, [370., 340.], 100, &format!("unselected_{mode:?}"));
        still_hold_picks(&mut s, 61, [800., 500.], 2_000, &format!("canvas_{mode:?}"));
    }
}

#[test]
fn finger_in_object_mode_matches_pen_for_crop_at_panel_and_text_on_path() {
    use layer_core::authored::{
        Affine64,
        text::TextState,
        vector::{Anchor, Fill, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject},
    };
    let make_s = |mode: FingerDrawing| {
        let mut s = session(Platform::Gtk);
        s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        s.install_text_layout(&(Arc::new(Typesetter::new(FONTS.clone())) as Arc<dyn TextLayout>));
        s.state.camera.zoom = 1.0;
        s.state.camera.revision += 1;
        s.state.settings.finger_drawing = mode;
        s
    };
    let add_rect = |s: &mut UiSession<Recorder>, layer: OccurrenceHandle, r: [f64; 4], filled: bool| -> ItemId {
        let anchors = [[r[0], r[1]], [r[0] + r[2], r[1]], [r[0] + r[2], r[1] + r[3]], [r[0], r[1] + r[3]]].map(Anchor::corner);
        let entry = if filled {
            PaintEntry::Fill(Fill { paint: Paint::color(layer_core::color::RgbColor::BLACK), unknown: None })
        } else {
            PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 2.0))
        };
        let path = PathItem::new(ItemId(1), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, true)]).unwrap()), Arc::new(Style::new(vec![entry])));
        let doc = s.engine.document();
        let obj = doc.scene().vector_layer(layer).unwrap().clone();
        let (added, updated) = VectorObject::from_records(vec![Record::Path(path)]).copy_items_into(&[ItemId(1)].into(), &obj, None).unwrap();
        let id = *added.iter().next().unwrap();
        let edit = doc.vector_object_edit(layer, updated).unwrap();
        s.layer_edit(edit).unwrap();
        id
    };
    let tap_doc = |s: &mut UiSession<Recorder>, by_finger: bool, id: u64, at: [f64; 2], ms: u64| {
        let sp = surface_at(s, at);
        if by_finger {
            finger_tap(s, id, [sp.x, sp.y], ms);
            finger_frames(s, ms + 200);
        } else {
            let t0 = 1_000_000_000 + ms * 1_000_000;
            let r0 = s.input(pointer_input(id, ContactPhase::Down, PointerKind::Pen, PointerButton::Primary, [sp.x, sp.y], t0)).unwrap();
            if r0.paint { s.pen(PenEvent { device_id: id, sequence: 0, timestamp_ns: t0, surface_position: sp, tool: ToolKind::Pen, phase: PenPhase::Down, ..event(s, 0, PenPhase::Down, 1.) }); }
            let r1 = s.input(pointer_input(id, ContactPhase::Up, PointerKind::Pen, PointerButton::Primary, [sp.x, sp.y], t0 + 50_000_000)).unwrap();
            if r1.paint { s.pen(PenEvent { device_id: id, sequence: 1, timestamp_ns: t0 + 50_000_000, surface_position: sp, tool: ToolKind::Pen, phase: PenPhase::Up, ..event(s, 0, PenPhase::Up, 0.) }); }
        }
        lay_out(s);
    };
    let make_balloon = |s: &mut UiSession<Recorder>| {
        invoke(s, CommandId::Balloon);
        let (p0, p1) = (surface_at(s, [200., 200.]), surface_at(s, [380., 300.]));
        press(s, 10, &[p0, p1]);
        write(s, "Hi");
        text(s, TextAction::Done);
        let layer = s.engine.document().working.occurrence.unwrap();
        let bid = s.engine.document().scene().vector_layer(layer).unwrap().paths().find(|(_, p)| p.balloon.is_some()).unwrap().1.id;
        (layer, bid)
    };
    let hit_doc = |s: &UiSession<Recorder>, at: [f64; 2]| {
        let sp = surface_at(s, at);
        s.object_touch_hit([sp.x, sp.y])
    };

    for (tag, by_finger, held) in [("pen", false, false), ("finger_move", true, false), ("finger_held", true, true)] {
        let mut s = make_s(FingerDrawing::Object);
        let (layer, bid) = make_balloon(&mut s);
        let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
        add_rect(&mut s, layer, [100. - ox, 100. - oy, 260., 260.], false);
        if held {
            invoke(&mut s, CommandId::Brush);
            let b = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(bid).unwrap();
            tap_doc(&mut s, true, 1, [(b[0] + b[2]) * 0.5 + ox, (b[1] + b[3]) * 0.5 + oy], 100);
            assert!(s.finger_object_held(), "{tag}: balloon held");
        } else {
            invoke(&mut s, CommandId::Move);
            s.select_vector_items(layer, [bid].into()).unwrap();
        }
        s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap();
        assert!(s.choosing_balloon_target(), "{tag}: crop prompt open");
        let empty = [950., 800.];
        tap_doc(&mut s, by_finger, 2, empty, 500);
        assert!(s.choosing_balloon_target(), "{tag}: empty canvas tap keeps prompt open");
        assert_eq!(s.finger_object_held(), held, "{tag}: empty tap keeps held state");
        assert!(s.engine.document().scene().vector_layer(layer).unwrap().path_item(bid).unwrap().clip.is_none(), "{tag}: empty tap leaves uncropped");

        let interior = [150., 150.];
        let body = [290., 230.];
        tap_doc(&mut s, by_finger, 3, interior, 1_000);
        assert!(!s.choosing_balloon_target(), "{tag}: unfilled panel closes prompt");
        assert!(s.engine.document().scene().vector_layer(layer).unwrap().path_item(bid).unwrap().clip.is_some(), "{tag}: unfilled panel cropped");
        assert!(!hit_doc(&s, empty) && !hit_doc(&s, interior) && hit_doc(&s, body), "{tag}: after answer finger hits only objects");
    }

    for (xform_name, m, local_pt) in [
        ("moved", Affine64([1., 0., 0., 1., 300., 200.]), [150., 150.]),
        ("scaled", Affine64([2., 0., 0., 2., 0., 0.]), [250., 250.]),
        ("rotated", Affine64([0., 1., -1., 0., 800., 100.]), [150., 150.]),
    ] {
        for (who, by_finger) in [("pen", false), ("finger", true)] {
            let mut s = make_s(FingerDrawing::Object);
            let (layer, bid) = make_balloon(&mut s);
            let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
            let pid = add_rect(&mut s, layer, [100. - ox, 100. - oy, 260., 260.], true);
            invoke(&mut s, CommandId::Move);
            s.select_vector_items(layer, [bid, pid].into()).unwrap();
            invoke(&mut s, CommandId::GroupObjects);
            let gid = *s.selected_vector_items().unwrap().items.iter().next().unwrap();
            let obj = s.engine.document().scene().vector_layer(layer).unwrap().clone();
            let moved_obj = obj.transform_items(&[gid].into(), m, true).unwrap();
            s.show_moved_object(layer, obj, moved_obj, super::text_layout_queue::TextEditMode::Commit).unwrap();
            lay_out(&mut s);
            s.select_vector_items(layer, [bid].into()).unwrap();
            s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap();
            let outer = s.engine.document().scene().vector_layer(layer).unwrap().outer_placement(pid).unwrap();
            let q = outer.map([local_pt[0] - ox, local_pt[1] - oy]);
            let tap_pt = [q[0] + ox, q[1] + oy];
            tap_doc(&mut s, by_finger, 10, tap_pt, 500);
            assert!(!s.choosing_balloon_target(), "group_{xform_name}/{who}: prompt closed");
            assert!(s.engine.document().scene().vector_layer(layer).unwrap().path_item(bid).unwrap().clip.is_some(), "group_{xform_name}/{who}: cropped");
        }
    }

    {
        let mut s = make_s(FingerDrawing::Object);
        let (layer, bid) = make_balloon(&mut s);
        let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
        add_rect(&mut s, layer, [100. - ox, 100. - oy, 260., 260.], false);
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(layer, [bid].into()).unwrap();
        s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap();
        assert!(hit_doc(&s, [950., 800.]) && hit_doc(&s, [150., 150.]));
        invoke(&mut s, CommandId::CancelTransform);
        assert!(!s.choosing_balloon_target());
        assert!(!hit_doc(&s, [950., 800.]) && !hit_doc(&s, [150., 150.]), "cancel restores object-only hits");
    }

    for (tag, by_finger, held) in [("pen", false, false), ("finger_move", true, false), ("finger_held", true, true)] {
        let mut s = make_s(FingerDrawing::Object);
        start_text(&mut s);
        text(&mut s, TextAction::Look { look: TextLook::Size(40.) });
        write(&mut s, "Hello");
        text(&mut s, TextAction::Done);
        let text_layer = s.engine.document().working.occurrence.unwrap();
        let [tox, toy] = s.engine.document().scene().occurrence_offset64(text_layer);
        let tid = s.engine.document().scene().vector_layer(text_layer).unwrap().texts().next().unwrap().id;
        invoke(&mut s, CommandId::NewVectorLayer);
        let path_layer = s.engine.document().working.occurrence.unwrap();
        let [pox, poy] = s.engine.document().scene().occurrence_offset64(path_layer);
        let line = PathItem::new(
            ItemId(1),
            Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([200. - pox, 500. - poy]), Anchor::corner([600. - pox, 500. - poy])], false)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 3.0))])),
        );
        let second_line = PathItem::new(
            ItemId(2),
            Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([200. - pox, 650. - poy]), Anchor::corner([600. - pox, 650. - poy])], false)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 3.0))])),
        );
        put_paths(&mut s, path_layer, vec![line, second_line]);
        if held {
            invoke(&mut s, CommandId::Brush);
            let b = s.engine.document().scene().vector_layer(text_layer).unwrap().item_bounds(tid).unwrap();
            tap_doc(&mut s, true, 20, [(b[0] + b[2]) * 0.5 + tox, (b[1] + b[3]) * 0.5 + toy], 100);
            assert!(s.finger_object_held(), "{tag}: text held");
        } else {
            s.layer_action(LayerAction::SelectContent { id: occurrence_token(text_layer) }).unwrap();
            invoke(&mut s, CommandId::Move);
            s.select_vector_items(text_layer, [tid].into()).unwrap();
        }
        invoke(&mut s, CommandId::TextOnPath);
        assert!(s.choosing_text_path(), "{tag}: text-path prompt open");
        let empty = [950., 800.];
        tap_doc(&mut s, by_finger, 21, empty, 500);
        assert!(s.choosing_text_path(), "{tag}: empty tap keeps text-path prompt open");
        assert_eq!(s.finger_object_held(), held, "{tag}: empty tap keeps text held");

        let on_line = [400., 500.];
        tap_doc(&mut s, by_finger, 22, on_line, 1_000);
        assert!(!s.choosing_text_path(), "{tag}: other-layer path closes prompt");
        let on_path = match s.engine.document().scene().vector_layer(text_layer).unwrap().text_item(tid).unwrap().state() {
            TextState::Editable { frame, .. } => frame.curve.is_some(),
            _ => false,
        };
        assert!(on_path, "{tag}: text placed on other layer's path");
        assert_eq!((hit_doc(&s, empty), hit_doc(&s, [400., 650.])), (false, !held), "{tag}: after text-on-path finger hits objects on all layers, or only the held one");
        invoke(&mut s, CommandId::ObjectAllLayers);
        assert!(!hit_doc(&s, [400., 650.]), "{tag}: Select on all layers off leaves the other layer alone");
    }

    {
        let mut s = make_s(FingerDrawing::Object);
        start_text(&mut s);
        write(&mut s, "Hi");
        text(&mut s, TextAction::Done);
        let text_layer = s.engine.document().working.occurrence.unwrap();
        let tid = s.engine.document().scene().vector_layer(text_layer).unwrap().texts().next().unwrap().id;
        invoke(&mut s, CommandId::NewVectorLayer);
        let path_layer = s.engine.document().working.occurrence.unwrap();
        let [pox, poy] = s.engine.document().scene().occurrence_offset64(path_layer);
        let line = PathItem::new(
            ItemId(1),
            Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([200. - pox, 500. - poy]), Anchor::corner([600. - pox, 500. - poy])], false)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 3.0))])),
        );
        put_paths(&mut s, path_layer, vec![line]);
        s.layer_action(LayerAction::SelectContent { id: occurrence_token(text_layer) }).unwrap();
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(text_layer, [tid].into()).unwrap();
        invoke(&mut s, CommandId::TextOnPath);
        assert!(hit_doc(&s, [950., 800.]) && hit_doc(&s, [400., 500.]));
        invoke(&mut s, CommandId::CancelTransform);
        assert!(!s.choosing_text_path());
        assert!(!hit_doc(&s, [950., 800.]) && hit_doc(&s, [400., 500.]), "cancel text-on-path restores object-only hits");
        invoke(&mut s, CommandId::ObjectAllLayers);
        assert!(!hit_doc(&s, [400., 500.]), "Select on all layers off leaves the other layer alone");
    }

    {
        let mut s = make_s(FingerDrawing::Off);
        let (layer, bid) = make_balloon(&mut s);
        let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
        add_rect(&mut s, layer, [100. - ox, 100. - oy, 260., 260.], false);
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(layer, [bid].into()).unwrap();
        s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap();
        assert!(!hit_doc(&s, [150., 150.]), "Off ignores canvas during CropAtPanel");
        tap_doc(&mut s, true, 30, [150., 150.], 500);
        assert!(s.choosing_balloon_target(), "Off finger tap does not answer CropAtPanel");
        assert!(s.engine.document().scene().vector_layer(layer).unwrap().path_item(bid).unwrap().clip.is_none());
        invoke(&mut s, CommandId::CancelTransform);

        let mut s2 = make_s(FingerDrawing::Off);
        start_text(&mut s2);
        write(&mut s2, "Hi");
        text(&mut s2, TextAction::Done);
        let text_layer = s2.engine.document().working.occurrence.unwrap();
        let tid = s2.engine.document().scene().vector_layer(text_layer).unwrap().texts().next().unwrap().id;
        invoke(&mut s2, CommandId::NewVectorLayer);
        let path_layer = s2.engine.document().working.occurrence.unwrap();
        let [pox, poy] = s2.engine.document().scene().occurrence_offset64(path_layer);
        let line = PathItem::new(
            ItemId(1),
            Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([200. - pox, 500. - poy]), Anchor::corner([600. - pox, 500. - poy])], false)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 3.0))])),
        );
        put_paths(&mut s2, path_layer, vec![line]);
        s2.layer_action(LayerAction::SelectContent { id: occurrence_token(text_layer) }).unwrap();
        invoke(&mut s2, CommandId::Move);
        s2.select_vector_items(text_layer, [tid].into()).unwrap();
        invoke(&mut s2, CommandId::TextOnPath);
        assert!(!hit_doc(&s2, [400., 500.]), "Off ignores canvas during TextOnPath");
        tap_doc(&mut s2, true, 31, [400., 500.], 500);
        assert!(s2.choosing_text_path(), "Off finger tap does not answer TextOnPath");
        invoke(&mut s2, CommandId::CancelTransform);
        assert!(!s2.choosing_text_path());
    }
}

fn tap_doc_as(s: &mut UiSession<Recorder>, by_finger: bool, id: u64, at: [f64; 2], ms: u64) {
    let sp = surface_at(s, at);
    if by_finger {
        finger_tap(s, id, [sp.x, sp.y], ms);
        finger_frames(s, ms + 120);
    } else {
        let t0 = 1_000_000_000 + ms * 1_000_000;
        for (seq, phase, pr, dt) in [(0, ContactPhase::Down, 1., 0), (1, ContactPhase::Up, 0., 40_000_000)] {
            let r = s.input(pointer_input(id, phase, PointerKind::Pen, PointerButton::Primary, [sp.x, sp.y], t0 + dt)).unwrap();
            if r.paint { s.pen(PenEvent { device_id: id, sequence: seq, timestamp_ns: t0 + dt, surface_position: sp, tool: ToolKind::Pen, phase: pen_phase(phase), ..event(s, 0, pen_phase(phase), pr) }); }
        }
    }
    lay_out(s);
}

#[derive(Debug, PartialEq)]
struct TapSnap {
    art_same: bool, rulers: usize, vec_sel: Option<VectorItemSelection>, layers: std::collections::BTreeSet<OccurrenceHandle>,
    pts: std::collections::BTreeMap<layer_core::authored::vector::ItemId, std::collections::BTreeSet<layer_core::authored::vector::AnchorRef>>,
    ruler_sel: bool, typing: bool, undo: usize,
}
fn tap_snap(s: &UiSession<Recorder>, art0: &layer_core::authored::Artwork) -> TapSnap {
    TapSnap {
        art_same: &s.engine.document().artwork == art0, rulers: s.engine.document().rulers().count(),
        vec_sel: s.engine.document().working.vector_items.clone(), layers: s.engine.document().working.layer_selection.clone(),
        pts: s.selected_points(), ruler_sel: s.selected_ruler().is_some(), typing: s.state.text_typing.is_some(), undo: s.engine.undo_len(),
    }
}
fn ios_finger_session(mode: FingerDrawing, seen: bool) -> UiSession<Recorder> {
    let mut s = session(Platform::Ios);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    s.install_text_layout(&(Arc::new(Typesetter::new(FONTS.clone())) as Arc<dyn TextLayout>));
    (s.state.camera.zoom, s.state.camera.revision) = (1.0, s.state.camera.revision + 1);
    (s.state.settings.finger_drawing, s.state.settings.pen_seen) = (mode, seen);
    s
}
fn add_filled_box(s: &mut UiSession<Recorder>) -> OccurrenceHandle {
    use layer_core::authored::vector::{Anchor, Fill, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Style, Subpath};
    invoke(s, CommandId::NewVectorLayer);
    let l = s.engine.document().working.occurrence.unwrap();
    let a = [[200., 200.], [340., 200.], [340., 280.], [200., 280.]].map(Anchor::corner);
    put_paths(s, l, vec![PathItem::new(ItemId(40), Arc::new(PathGeometry::new(vec![Subpath::new(&a, true)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(layer_core::color::RgbColor::BLACK), unknown: None })])))]);
    l
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EmptyTapObj { Text, Path, Balloon, Points, Image, ImageTransform, RulerMove, RulerLockedPaint, RulerTool, RulerPerspective, Correct }

fn setup_empty_tap_obj(obj: EmptyTapObj, mode: FingerDrawing, seen: bool) -> (UiSession<Recorder>, [f64; 2]) {
    use layer_core::authored::{Affine64, vector::ItemId};
    let (mut s, empty) = (ios_finger_session(mode, seen), [1100., 800.]);
    match obj {
        EmptyTapObj::Text => {
            start_text(&mut s); text(&mut s, TextAction::Look { look: TextLook::Size(48.) }); write(&mut s, "A B"); text(&mut s, TextAction::Done);
            let l = s.engine.document().working.occurrence.unwrap();
            let tid = s.engine.document().scene().vector_layer(l).unwrap().texts().next().unwrap().id;
            invoke(&mut s, CommandId::Move); s.select_vector_items(l, [tid].into()).unwrap();
        }
        EmptyTapObj::Path | EmptyTapObj::Points | EmptyTapObj::Correct => {
            let l = add_filled_box(&mut s);
            invoke(&mut s, match obj { EmptyTapObj::Points => CommandId::EditPoints, EmptyTapObj::Correct => CommandId::CorrectLine, _ => CommandId::Move });
            s.select_vector_items(l, [ItemId(40)].into()).unwrap();
            if obj == EmptyTapObj::Points { tap_doc_as(&mut s, false, 1, [200., 200.], 20); }
        }
        EmptyTapObj::Balloon => {
            invoke(&mut s, CommandId::Balloon);
            let (p0, p1) = (surface_at(&s, [200., 200.]), surface_at(&s, [380., 300.]));
            press(&mut s, 10, &[p0, p1]); write(&mut s, "Hi"); text(&mut s, TextAction::Done); invoke(&mut s, CommandId::Move);
        }
        EmptyTapObj::Image | EmptyTapObj::ImageTransform => {
            let mut img = layer_core::ImageObject::new(layer_core::authored::Image::new(rgba8_source([120, 80], |_, _| [40, 120, 200, 255])));
            img.affine = Affine64([1., 0., 0., 1., 200., 200.]);
            let (layer, edit) = s.engine.document().create_object_layer_edit("Pic", img, None, 0).unwrap();
            s.engine.apply_edit(edit).unwrap();
            s.layer_action(LayerAction::SelectContent { id: occurrence_token(layer) }).unwrap();
            invoke(&mut s, if obj == EmptyTapObj::ImageTransform { CommandId::ScaleRotate } else { CommandId::Move });
        }
        EmptyTapObj::RulerMove | EmptyTapObj::RulerLockedPaint | EmptyTapObj::RulerTool | EmptyTapObj::RulerPerspective => {
            pick_ruler(&mut s, RulerKind::Straight); guide_drag(&mut s, &[[200., 300.], [500., 300.]]);
            if obj == EmptyTapObj::RulerLockedPaint {
                let paint = s.engine.document().working.occurrence.unwrap();
                s.layer_action(LayerAction::Lock { id: occurrence_token(paint), value: true }).unwrap();
                invoke(&mut s, CommandId::Move);
            } else if obj == EmptyTapObj::RulerMove { invoke(&mut s, CommandId::Move); }
            else if obj == EmptyTapObj::RulerPerspective { s.rulers.kind = RulerKind::Perspective; s.layer_interaction.tool = LayerCanvasTool::Ruler { kind: RulerKind::Perspective }; }
        }
    }
    (s.state.settings.finger_drawing, s.state.settings.pen_seen) = (mode, seen);
    (s, empty)
}

#[inline(never)]
fn check_empty_tap_objects() {
    use EmptyTapObj::*;
    for obj in [Text, Path, Balloon, Points, Image, ImageTransform, RulerMove, RulerLockedPaint, RulerTool, RulerPerspective, Correct] {
        let (mut spen, empty) = setup_empty_tap_obj(obj, FingerDrawing::Object, false);
        let art_p = spen.engine.document().artwork.clone();
        let before_pen = tap_snap(&spen, &art_p);
        tap_doc_as(&mut spen, false, 10, empty, 300);
        let pen_after = tap_snap(&spen, &art_p);
        for (mode, seen, acts) in [(FingerDrawing::Object, false, true), (FingerDrawing::Auto, true, true), (FingerDrawing::MoveCanvas, false, false), (FingerDrawing::Off, false, false)] {
            let (mut sf, empty) = setup_empty_tap_obj(obj, mode, seen);
            let art_f = sf.engine.document().artwork.clone();
            let before = tap_snap(&sf, &art_f);
            tap_doc_as(&mut sf, true, 20, empty, 300);
            assert_eq!(sf.engine.undo_len(), before.undo, "{obj:?}/{mode:?}: no undo step");
            if !acts { assert_eq!(tap_snap(&sf, &art_f), before, "{obj:?}/{mode:?}"); }
            else if obj == RulerPerspective { assert!(sf.selected_ruler().is_none() && sf.engine.document().rulers().count() == 1, "{obj:?}/{mode:?}"); }
            else if obj == RulerLockedPaint { assert!(sf.selected_ruler().is_none() && sf.state.notice.is_none() && !sf.operation.active(), "{obj:?}/{mode:?}"); }
            else {
                assert_eq!(tap_snap(&sf, &art_f), pen_after, "{obj:?}/{mode:?}: finger matches pen");
                if obj != Correct { assert_ne!(tap_snap(&sf, &art_f), before_pen, "{obj:?}/{mode:?}: changed state"); }
            }
        }
    }
}

#[inline(never)]
fn check_empty_tap_all_tools() {
    use layer_core::authored::vector::ItemId;
    for tool in [
        LayerCanvasTool::Paint, LayerCanvasTool::Move, LayerCanvasTool::EditPoints, LayerCanvasTool::CorrectLine,
        LayerCanvasTool::Text, LayerCanvasTool::Balloon, LayerCanvasTool::Transform, LayerCanvasTool::Crop,
        LayerCanvasTool::Select, LayerCanvasTool::Selection { kind: SelectionTool::Rectangle },
        LayerCanvasTool::SelectColor { source: RegionSource::Auto }, LayerCanvasTool::LassoFill,
        LayerCanvasTool::EncloseFill { source: RegionSource::Auto }, LayerCanvasTool::PaintUnfilled { source: RegionSource::Auto },
        LayerCanvasTool::Hand, LayerCanvasTool::Zoom, LayerCanvasTool::RotateView, LayerCanvasTool::PickVisible, LayerCanvasTool::PickLayer,
        LayerCanvasTool::Region { fill: true, source: RegionSource::Auto }, LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear },
        LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Fill },
        LayerCanvasTool::Ruler { kind: RulerKind::Straight }, LayerCanvasTool::Ruler { kind: RulerKind::Perspective }, LayerCanvasTool::RefineEdge,
    ] {
        let mk = || {
            if tool == LayerCanvasTool::RefineEdge {
                let mut s = filled_selection_session(); s.state.settings.finger_drawing = FingerDrawing::Object; invoke(&mut s, CommandId::RefineEdge); return s;
            }
            let mut s = ios_finger_session(FingerDrawing::Object, false);
            let l = add_filled_box(&mut s); s.select_vector_items(l, [ItemId(40)].into()).unwrap();
            pick_ruler(&mut s, RulerKind::Straight); guide_drag(&mut s, &[[200., 300.], [500., 300.]]);
            match tool {
                LayerCanvasTool::PickVisible | LayerCanvasTool::PickLayer => { s.eyedropper.layer = tool == LayerCanvasTool::PickLayer; invoke(&mut s, CommandId::Eyedropper); }
                LayerCanvasTool::Crop => { invoke(&mut s, CommandId::Crop); }
                LayerCanvasTool::Ruler { kind } => { s.rulers.kind = kind; s.layer_interaction.tool = tool; s.state.layer_tools.tool = tool; }
                _ => { s.layer_interaction.tool = tool; s.state.layer_tools.tool = tool; }
            }
            s
        };
        let (mut sp, mut sf) = (mk(), mk());
        let (ap, af) = (sp.engine.document().artwork.clone(), sf.engine.document().artwork.clone());
        let before = tap_snap(&sf, &af);
        tap_doc_as(&mut sp, false, 30, [1100., 800.], 400);
        tap_doc_as(&mut sf, true, 31, [1100., 800.], 400);
        match tool {
            LayerCanvasTool::Move | LayerCanvasTool::EditPoints | LayerCanvasTool::CorrectLine | LayerCanvasTool::Text
            | LayerCanvasTool::Transform | LayerCanvasTool::Crop | LayerCanvasTool::Hand
            | LayerCanvasTool::Zoom | LayerCanvasTool::RotateView | LayerCanvasTool::PickLayer
            | LayerCanvasTool::Ruler { kind: RulerKind::Straight | RulerKind::Radial | RulerKind::Ellipse } => assert_eq!(tap_snap(&sf, &af), tap_snap(&sp, &ap), "{tool:?}"),
            LayerCanvasTool::Ruler { kind: RulerKind::Perspective | RulerKind::Symmetry } => {
                assert!(sf.selected_ruler().is_none() && sf.engine.undo_len() == before.undo && sf.engine.document().rulers().count() == 1, "{tool:?}");
            }
            LayerCanvasTool::Paint | LayerCanvasTool::Balloon | LayerCanvasTool::Select | LayerCanvasTool::Selection { .. }
            | LayerCanvasTool::SelectColor { .. } | LayerCanvasTool::LassoFill | LayerCanvasTool::EncloseFill { .. }
            | LayerCanvasTool::PaintUnfilled { .. } | LayerCanvasTool::PickVisible | LayerCanvasTool::Region { .. }
            | LayerCanvasTool::Gradient { .. } | LayerCanvasTool::Figure { .. } | LayerCanvasTool::RefineEdge => assert_eq!(tap_snap(&sf, &af), before, "{tool:?}"),
        }
    }
}

#[inline(never)]
fn check_empty_tap_modes_and_invariants() {
    #[derive(Clone, Copy, Debug)]
    enum Mode { Transform, Crop, Bend, Distort, PlaceImage, PerspPrompt, PerspMatch, ChoosePath, ChooseBalloon, FilterHandles }
    for m in [Mode::Transform, Mode::Crop, Mode::Bend, Mode::Distort, Mode::PlaceImage, Mode::PerspPrompt, Mode::PerspMatch, Mode::ChoosePath, Mode::ChooseBalloon, Mode::FilterHandles] {
        let mk = || match m {
            Mode::Transform => { let mut s = filled_selection_session(); s.state.settings.finger_drawing = FingerDrawing::Object; invoke(&mut s, CommandId::ScaleRotate); s }
            Mode::FilterHandles => { let mut s = painted_session(); s.state.settings.finger_drawing = FingerDrawing::Object; s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "vignette".into() } }).unwrap(); s }
            Mode::PlaceImage => {
                let mut s = UiSession::new(Recorder { tiled_sources: true, ..Default::default() },
                    Document::new(layer_core::authored::PortableId::random(), 1000, 1000, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() }),
                    [1600, 1000], Platform::Ios).unwrap();
                s.state.settings.finger_drawing = FingerDrawing::Object;
                s.place_layer_source("P", Arc::unwrap_or_clone(rgba8_source([80, 60], |_, _| [255; 4])), None).unwrap();
                s
            }
            _ => {
                let mut s = ios_finger_session(FingerDrawing::Object, false);
                match m {
                    Mode::Crop => { invoke(&mut s, CommandId::Crop); }
                    Mode::Bend | Mode::Distort => { start_text(&mut s); write(&mut s, "Hi"); text(&mut s, TextAction::Done); invoke(&mut s, if matches!(m, Mode::Bend) { CommandId::BendText } else { CommandId::DistortText }); }
                    Mode::PerspPrompt | Mode::PerspMatch => { pick_ruler(&mut s, RulerKind::Perspective); s.dispatch(UiAction::Ruler { action: if matches!(m, Mode::PerspPrompt) { RulerAction::StartAddPoint } else { RulerAction::StartMatchPicture } }).unwrap(); }
                    Mode::ChoosePath => { start_text(&mut s); write(&mut s, "Hi"); text(&mut s, TextAction::Done); invoke(&mut s, CommandId::Move); invoke(&mut s, CommandId::TextOnPath); }
                    Mode::ChooseBalloon => { invoke(&mut s, CommandId::Balloon); let (p0, p1) = (surface_at(&s, [200., 200.]), surface_at(&s, [380., 300.])); press(&mut s, 10, &[p0, p1]); write(&mut s, "Hi"); text(&mut s, TextAction::Done); s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap(); }
                    Mode::Transform | Mode::FilterHandles | Mode::PlaceImage => unreachable!(),
                }
                s
            }
        };
        let (mut sp, mut sf) = (mk(), mk());
        let (ap, af) = (sp.engine.document().artwork.clone(), sf.engine.document().artwork.clone());
        tap_doc_as(&mut sp, false, 40, [1100., 800.], 500);
        tap_doc_as(&mut sf, true, 41, [1100., 800.], 500);
        assert_eq!(tap_snap(&sf, &af), tap_snap(&sp, &ap), "mode {m:?}");
        assert_eq!((sf.operation.active(), sf.cropping(), sf.trying(), sf.objects.placing(), sf.rulers.prompt.is_some(), sf.rulers.matching.is_some(), sf.choosing_text_path(), sf.choosing_balloon_target()),
            (sp.operation.active(), sp.cropping(), sp.trying(), sp.objects.placing(), sp.rulers.prompt.is_some(), sp.rulers.matching.is_some(), sp.choosing_text_path(), sp.choosing_balloon_target()), "mode {m:?}");
    }
    for (mode, pans) in [(FingerDrawing::MoveCanvas, true), (FingerDrawing::Object, false)] {
        let (mut s, empty) = setup_empty_tap_obj(EmptyTapObj::Text, mode, false);
        let (cam0, p) = (s.state.camera.view(), surface_at(&s, empty));
        finger_drag(&mut s, 50, [p.x, p.y], [p.x + 80., p.y + 30.], 400);
        assert_eq!(s.state.camera.view() != cam0, pans, "{mode:?}: drag pan");
        assert!(s.selected_vector_items().is_some(), "{mode:?}: drag keeps selection");
    }
    let (mut s, empty) = setup_empty_tap_obj(EmptyTapObj::Text, FingerDrawing::Object, false);
    let p = surface_at(&s, empty);
    for (id, x) in [(60, p.x), (61, p.x + 120.)] { finger_sample(&mut s, id, ContactPhase::Down, [x, p.y], 400); }
    for (id, x) in [(60, p.x - 40.), (61, p.x + 160.)] { finger_sample(&mut s, id, ContactPhase::Move, [x, p.y], 450); }
    for (id, x) in [(60, p.x - 40.), (61, p.x + 160.)] { finger_sample(&mut s, id, ContactPhase::Up, [x, p.y], 480); }
    for fingers in [2u64, 3] {
        for i in 0..fingers { finger_sample(&mut s, 70 + fingers * 10 + i, ContactPhase::Down, [p.x + i as f32 * 50., p.y], 600 + fingers * 200); }
        for i in 0..fingers { finger_sample(&mut s, 70 + fingers * 10 + i, ContactPhase::Up, [p.x + i as f32 * 50., p.y], 640 + fingers * 200); }
    }
    finger_sample(&mut s, 110, ContactPhase::Down, [p.x, p.y], 1_400);
    finger_sample(&mut s, 110, ContactPhase::Cancel, [p.x, p.y], 1_420);
    assert!(s.selected_vector_items().is_some(), "pinch, multi-finger taps and cancel keep selection");

    let (mut s, empty) = setup_empty_tap_obj(EmptyTapObj::Text, FingerDrawing::Object, false);
    let l = s.engine.document().working.occurrence.unwrap();
    let tid = s.engine.document().scene().vector_layer(l).unwrap().texts().next().unwrap().id;
    let b = s.engine.document().scene().vector_layer(l).unwrap().item_bounds(tid).unwrap();
    let mid = [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5];
    invoke(&mut s, CommandId::Brush); tap_doc_as(&mut s, true, 120, mid, 100); assert!(s.finger_object_held());
    tap_doc_as(&mut s, true, 121, empty, 500);
    assert!(!s.finger_object_held() && s.layer_interaction.tool == LayerCanvasTool::Paint, "borrowed object returns to brush");
    invoke(&mut s, CommandId::Move); tap_doc_as(&mut s, true, 122, mid, 900); tap_doc_as(&mut s, true, 123, mid, 1_020);
    assert!(s.state.text_typing.is_some(), "double tap opens text");
    tap_doc_as(&mut s, true, 124, empty, 1_400);
    assert!(s.state.text_typing.is_none(), "tap outside finishes typing");

    let mut sb = session(Platform::Android);
    sb.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Android), ..WorkspaceState::default() }) }).unwrap();
    (sb.state.settings.finger_drawing, sb.state.settings.pen_seen) = (FingerDrawing::Object, true);
    invoke(&mut sb, CommandId::NewVectorLayer);
    let id = sb.state.workspace.layout.header.entries().find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } }).unwrap().id;
    sb.dispatch(UiAction::MeasureHeader { height: 48.0, items: vec![HeaderItemBounds { id, bounds: Bounds { x: 800.0, y: 4.0, width: 40.0, height: 40.0 } }], menu: None }).unwrap();
    sb.dispatch(UiAction::ActivateHeaderItem { id }).unwrap();
    sb.dispatch(UiAction::BrushLibrary { action: crate::BrushLibraryAction::OpenBrush { id: sb.state.brush.preset } }).unwrap();
    sb.layer_interaction.tool = LayerCanvasTool::Move;
    assert!(sb.state.customization.drawer.is_some());
    tap_doc_as(&mut sb, true, 130, [600., 500.], 1_600);
    assert!(sb.state.customization.drawer.is_none(), "empty tap with nothing selected still closes anchored brush page");
}

#[test]
fn finger_tap_on_empty_canvas_matches_pen_across_all_tools_modes_and_objects() {
    check_empty_tap_objects();
    check_empty_tap_all_tools();
    check_empty_tap_modes_and_invariants();
}

struct OtherLayersScene {
    s: UiSession<Recorder>,
    paint: OccurrenceHandle,
    v_cur: OccurrenceHandle,
    i_cur: OccurrenceHandle,
    v_other: OccurrenceHandle,
    i_other: OccurrenceHandle,
    v_under: OccurrenceHandle,
    cur_layers: [OccurrenceHandle; 4],
    other_layers: [OccurrenceHandle; 4],
    cur_pts: [[f64; 2]; 4],
    other_pts: [[f64; 2]; 4],
    blocked_pt: [f64; 2],
    overlap_pt: [f64; 2],
    empty_pt: [f64; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickKind { Shape, Text, Balloon, Image }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickDev { Pen, Mouse, FingerObject, FingerBrush }

fn add_image_layer(s: &mut UiSession<Recorder>, name: &str, at: [f64; 2]) -> OccurrenceHandle {
    let mut img = layer_core::ImageObject::new(layer_core::authored::Image::new(
        rgba8_source([80, 80], |_, _| [180, 80, 40, 255]),
    ));
    img.affine = layer_core::authored::Affine64([1., 0., 0., 1., at[0], at[1]]);
    let (h, edit) = s.engine.document().create_object_layer_edit(name, img, None, 0).unwrap();
    s.engine.apply_edit(edit).unwrap();
    h
}

fn add_vector_trio(s: &mut UiSession<Recorder>, shape_y: f64, text_x: f64, balloon_box: [f64; 4], extra_overlap: Option<[f64; 2]>) -> ([OccurrenceHandle; 3], [[f64; 2]; 3]) {
    invoke(s, CommandId::NewVectorLayer);
    let shape_layer = s.engine.document().working.occurrence.unwrap();
    let mut paths = vec![straight(1, &[[80., shape_y], [200., shape_y]], false)];
    if let Some([ox, oy]) = extra_overlap {
        paths.push(straight(2, &[[ox - 40., oy], [ox + 40., oy]], false));
    }
    put_paths(s, shape_layer, paths);
    invoke(s, CommandId::Text);
    let tp = surface_at(s, [text_x, shape_y]);
    pen_click(s, 1, [tp.x, tp.y]);
    s.frame(1, 1).unwrap();
    write(s, "hi");
    let text_layer = s.engine.document().working.occurrence.unwrap();
    let (tb, _) = saved_place(s);
    let text_pt = [(tb[0] + tb[2]) * 0.5, (tb[1] + tb[3]) * 0.5];
    text(s, TextAction::Done);
    invoke(s, CommandId::Balloon);
    drag_canvas(s, 2, [balloon_box[0], balloon_box[1]], [balloon_box[2], balloon_box[3]]);
    let bal_layer = s.engine.document().working.occurrence.unwrap();
    text(s, TextAction::Done);
    let bal_pt = [(balloon_box[0] + balloon_box[2]) * 0.5, (balloon_box[1] + balloon_box[3]) * 0.5];
    ([shape_layer, text_layer, bal_layer], [[140., shape_y], text_pt, bal_pt])
}

fn pen_click(s: &mut UiSession<Recorder>, id: u64, at: [f32; 2]) {
    for (seq, phase) in [(1, PenPhase::Down), (2, PenPhase::Up)] {
        s.pen(PenEvent { device_id: id, sequence: seq, timestamp_ns: seq * 20_000_000, surface_position: Point { x: at[0], y: at[1] }, tool: ToolKind::Pen, phase, ..event(s, seq, phase, if phase == PenPhase::Down { 1. } else { 0. }) });
    }
}

#[inline(never)]
fn other_layers_scene() -> OtherLayersScene {
    let mut s = session_with(Recorder { tiled_sources: true, ..Default::default() }, Platform::Gtk);
    s.install_text_layout(&(Arc::new(Typesetter::new(FONTS.clone())) as Arc<dyn TextLayout>));
    let paint = s.engine.document().working.occurrence.unwrap();
    let p0 = surface_at(&s, [60., 760.]);
    let p1 = surface_at(&s, [160., 760.]);
    pointer_stroke(&mut s, PointerKind::Pen, 1, [p0.x, p0.y], [p1.x, p1.y], 10);

    invoke(&mut s, CommandId::NewVectorLayer);
    let v_under = s.engine.document().working.occurrence.unwrap();
    put_paths(&mut s, v_under, vec![straight(1, &[[80., 640.], [200., 640.]], false)]);
    for (name, lock, hide, grouped) in [("Lck", true, false, false), ("Hid", false, true, false), ("GrpLck", true, false, true), ("GrpHid", false, true, true)] {
        s.layer_action(LayerAction::Select { id: occurrence_token(v_under), mask: false }).unwrap();
        invoke(&mut s, CommandId::NewVectorLayer);
        let l = s.engine.document().working.occurrence.unwrap();
        put_paths(&mut s, l, vec![straight(1, &[[80., 640.], [200., 640.]], false)]);
        let target = if grouped {
            let e = s.engine.document().group_layers_edit(&[l], layer_core::LayerBlend::Normal, name).unwrap();
            s.layer_edit(e).unwrap();
            s.engine.document().scene().parent(l).unwrap()
        } else { l };
        if lock { s.layer_action(LayerAction::Lock { id: occurrence_token(target), value: true }).unwrap(); }
        if hide { s.layer_action(LayerAction::Visibility { id: occurrence_token(target), value: false }).unwrap(); }
    }
    s.layer_action(LayerAction::Select { id: occurrence_token(v_under), mask: false }).unwrap();

    let ([v_cur, t_cur, b_cur], [sc, tc, bc]) = add_vector_trio(&mut s, 120., 300., [460., 70., 600., 170.], Some([140., 460.]));
    let i_cur = add_image_layer(&mut s, "ImgCur", [660., 80.]);
    let ([v_other, t_other, b_other], [so, to, bo]) = add_vector_trio(&mut s, 280., 300., [460., 230., 600., 330.], Some([140., 460.]));
    let i_other = add_image_layer(&mut s, "ImgOther", [660., 240.]);

    s.set_device_class(DeviceClass::Tablet);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    OtherLayersScene {
        s, paint, v_cur, i_cur, v_other, i_other, v_under,
        cur_layers: [v_cur, t_cur, b_cur, i_cur],
        other_layers: [v_other, t_other, b_other, i_other],
        cur_pts: [sc, tc, bc, [680., 100.]],
        other_pts: [so, to, bo, [680., 260.]],
        blocked_pt: [140., 640.],
        overlap_pt: [140., 460.],
        empty_pt: [900., 880.],
    }
}

fn send_pick(s: &mut UiSession<Recorder>, dev: PickDev, doc_pt: [f64; 2], drag_by: Option<[f32; 2]>, ms: u64) {
    let sp = surface_at(s, doc_pt);
    let from = [sp.x, sp.y];
    match (dev, drag_by) {
        (PickDev::Pen, None) => { pointer_stroke(s, PointerKind::Pen, 20, from, from, ms); }
        (PickDev::Pen, Some(d)) => { pointer_stroke(s, PointerKind::Pen, 20, from, [from[0] + d[0], from[1] + d[1]], ms); }
        (PickDev::Mouse, None) => { pointer_stroke(s, PointerKind::Mouse, 21, from, from, ms); }
        (PickDev::Mouse, Some(d)) => { pointer_stroke(s, PointerKind::Mouse, 21, from, [from[0] + d[0], from[1] + d[1]], ms); }
        (PickDev::FingerObject | PickDev::FingerBrush, None) => { finger_tap(s, 22, from, ms); finger_frames(s, ms + 60); }
        (PickDev::FingerObject, Some(d)) => { finger_drag(s, 22, from, [from[0] + d[0], from[1] + d[1]], ms); }
        (PickDev::FingerBrush, Some(d)) => {
            finger_tap(s, 22, from, ms);
            finger_frames(s, ms + 60);
            if s.finger_object_held() { finger_drag(s, 23, from, [from[0] + d[0], from[1] + d[1]], ms + 400); }
        }
    }
}

#[inline(never)]
fn check_object_pick_matrix() {
    let kinds = [PickKind::Shape, PickKind::Text, PickKind::Balloon, PickKind::Image];
    let devs = [PickDev::Pen, PickDev::Mouse, PickDev::FingerObject, PickDev::FingerBrush];
    let mut sc = other_layers_scene();
    let mut clock = 500u64;
    for (k_idx, kind) in kinds.into_iter().enumerate() {
        for dev in devs {
            for all_layers in [true, false] {
                for same_layer in [true, false] {
                    sc.s.end_finger_object_hold();
                    if sc.s.command(CommandId::ObjectAllLayers).selected != all_layers {
                        invoke(&mut sc.s, CommandId::ObjectAllLayers);
                    }
                    let target_layer = if same_layer { sc.cur_layers[k_idx] } else { sc.other_layers[k_idx] };
                    let start_layer = if same_layer { target_layer } else if kind == PickKind::Image { sc.v_cur } else { sc.i_cur };
                    sc.s.layer_action(LayerAction::Select { id: occurrence_token(start_layer), mask: false }).unwrap();
                    let _ = sc.s.select_vector_items(start_layer, std::collections::BTreeSet::new());
                    invoke(&mut sc.s, if dev == PickDev::FingerBrush { CommandId::Brush } else { CommandId::Move });
                    let pt = if same_layer { sc.cur_pts[k_idx] } else { sc.other_pts[k_idx] };
                    let before = sc.s.engine.document().artwork.clone();
                    let expect_pick = same_layer || all_layers;
                    clock += 1000;
                    send_pick(&mut sc.s, dev, pt, Some([30., 12.]), clock);
                    if expect_pick {
                        assert_eq!(sc.s.engine.document().working.occurrence, Some(target_layer), "{kind:?}/{dev:?}/all={all_layers}/same={same_layer}: layer");
                        assert_ne!(sc.s.engine.document().artwork, before, "{kind:?}/{dev:?}/all={all_layers}/same={same_layer}: drag moves");
                        invoke(&mut sc.s, CommandId::Undo);
                        assert_eq!(sc.s.engine.document().artwork, before);
                    } else {
                        assert_ne!(sc.s.engine.document().working.occurrence, Some(target_layer), "{kind:?}/{dev:?}/all={all_layers}/same={same_layer}: stays off other layer");
                        assert_eq!(sc.s.engine.document().artwork, before, "{kind:?}/{dev:?}/all={all_layers}/same={same_layer}: no move");
                    }
                }
            }
        }
    }
    if !sc.s.command(CommandId::ObjectAllLayers).selected { invoke(&mut sc.s, CommandId::ObjectAllLayers); }
    for dev in devs {
        sc.s.end_finger_object_hold();
        sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.v_cur), mask: false }).unwrap();
        invoke(&mut sc.s, if dev == PickDev::FingerBrush { CommandId::Brush } else { CommandId::Move });
        clock += 1000;
        send_pick(&mut sc.s, dev, sc.blocked_pt, None, clock);
        assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.v_under), "{dev:?}: locked/hidden layers and groups pass through");
    }
}

#[inline(never)]
fn check_priority_paint_rules_six_and_settings() {
    let mut sc = other_layers_scene();
    for dev in [PickDev::Pen, PickDev::Mouse, PickDev::FingerObject, PickDev::FingerBrush] {
        sc.s.end_finger_object_hold();
        sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.v_cur), mask: false }).unwrap();
        invoke(&mut sc.s, if dev == PickDev::FingerBrush { CommandId::Brush } else { CommandId::Move });
        send_pick(&mut sc.s, dev, sc.overlap_pt, None, 1000 + dev as u64 * 1000);
        assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.v_cur), "{dev:?}: current layer beats higher overlapping layer");
    }

    let mut sc = other_layers_scene();
    let img_over_handle = add_image_layer(&mut sc.s, "BehindHandle", [185., 105.]);
    sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.v_cur), mask: false }).unwrap();
    invoke(&mut sc.s, CommandId::Move);
    send_pick(&mut sc.s, PickDev::Pen, sc.cur_pts[0], None, 1000);
    let corner = sc.s.vector_frame().unwrap().handles(f64::from(sc.s.ruler_unit()))
        .into_iter().find(|(h, _)| matches!(h, super::transform_frame::FrameHandle::Scale(_))).unwrap().1;
    send_pick(&mut sc.s, PickDev::Pen, corner, Some([20., 10.]), 2000);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.v_cur), "selected frame handle wins over other layer");
    assert_ne!(sc.s.engine.document().working.occurrence, Some(img_over_handle));

    for all_layers in [true, false] {
        for (k_idx, kind) in [PickKind::Shape, PickKind::Text, PickKind::Balloon, PickKind::Image].into_iter().enumerate() {
            let mut sc = other_layers_scene();
            if sc.s.command(CommandId::ObjectAllLayers).selected != all_layers { invoke(&mut sc.s, CommandId::ObjectAllLayers); }
            sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.paint), mask: false }).unwrap();
            invoke(&mut sc.s, CommandId::Move);
            let pt = sc.other_pts[k_idx];
            let target = sc.other_layers[k_idx];
            let off0 = sc.s.engine.document().layer_offset(sc.paint);
            send_pick(&mut sc.s, PickDev::Pen, pt, Some([24., 10.]), 1000);
            assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.paint), "paint drag keeps paint active ({kind:?}, all={all_layers})");
            assert_ne!(sc.s.engine.document().layer_offset(sc.paint), off0, "paint drag moves paint ({kind:?})");
            invoke(&mut sc.s, CommandId::Undo);
            send_pick(&mut sc.s, PickDev::Pen, pt, None, 2000);
            assert_eq!(sc.s.engine.document().working.occurrence == Some(target), all_layers, "paint tap picks ({kind:?}, all={all_layers})");
        }
        for mode in [FingerDrawing::Object, FingerDrawing::On] {
            let mut sc = other_layers_scene();
            sc.s.state.settings.finger_drawing = mode;
            if sc.s.command(CommandId::ObjectAllLayers).selected != all_layers { invoke(&mut sc.s, CommandId::ObjectAllLayers); }
            sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.paint), mask: false }).unwrap();
            invoke(&mut sc.s, CommandId::Move);
            let (draws, picks) = (mode == FingerDrawing::On, all_layers && mode == FingerDrawing::Object);
            let places = |s: &UiSession<Recorder>| (s.engine.document().layer_offset(sc.paint), s.engine.document().scene().vector_layer(sc.v_other).unwrap().clone());
            let before = places(&sc.s);
            send_pick(&mut sc.s, PickDev::FingerObject, sc.other_pts[0], Some([24., 10.]), 3000);
            let after = places(&sc.s);
            assert_eq!((after.0 != before.0, after.1 != before.1), (draws, picks), "finger drag on paint moves paint only in Draw ({mode:?}, all={all_layers})");
            assert_eq!(sc.s.engine.document().working.occurrence, Some(if picks { sc.v_other } else { sc.paint }), "{mode:?}, all={all_layers}");
            if draws {
                invoke(&mut sc.s, CommandId::Undo);
                send_pick(&mut sc.s, PickDev::FingerObject, sc.other_pts[0], None, 4000);
                assert_eq!(sc.s.engine.document().working.occurrence == Some(sc.v_other), all_layers, "finger tap on paint picks in Draw (all={all_layers})");
            }
        }
    }

    let mut sc = other_layers_scene();
    let hover_segments = |s: &mut UiSession<Recorder>, doc_pt: [f64; 2]| {
        let sp = surface_at(s, doc_pt);
        s.cursor_input(Some(PenEvent { surface_position: sp, phase: PenPhase::Hover, tool: ToolKind::Mouse, ..event(s, 1, PenPhase::Hover, 0.) }));
        let mut segs = Vec::new();
        s.append_layer_overlay(&mut segs);
        segs.len()
    };
    invoke(&mut sc.s, CommandId::Move);
    sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.v_cur), mask: false }).unwrap();
    assert!(hover_segments(&mut sc.s, sc.other_pts[0]) > 0, "vector layer active lights other layer path");
    sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.i_cur), mask: false }).unwrap();
    let img_only = hover_segments(&mut sc.s, sc.empty_pt);
    assert!(hover_segments(&mut sc.s, sc.other_pts[0]) > img_only, "image layer active lights other layer path");
    sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.paint), mask: false }).unwrap();
    assert_eq!(hover_segments(&mut sc.s, sc.other_pts[0]), 0, "paint layer active does not light other layer path");
    let ge = sc.s.engine.document().group_layers_edit(&[sc.paint], layer_core::LayerBlend::Normal, "PaintGrp").unwrap();
    sc.s.layer_edit(ge).unwrap();
    let grp = sc.s.engine.document().scene().parent(sc.paint).unwrap();
    sc.s.layer_action(LayerAction::Select { id: occurrence_token(grp), mask: false }).unwrap();
    invoke(&mut sc.s, CommandId::Move);
    assert_eq!(hover_segments(&mut sc.s, sc.other_pts[0]), 0, "group active does not light other layer path");
    send_pick(&mut sc.s, PickDev::Pen, sc.other_pts[0], Some([20., 0.]), 1000);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(grp), "group drag stays on group");
    invoke(&mut sc.s, CommandId::Undo);
    send_pick(&mut sc.s, PickDev::Pen, sc.other_pts[0], None, 2000);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.v_other), "group tap picks object");

    let mut sc = other_layers_scene();
    sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.paint), mask: false }).unwrap();
    invoke(&mut sc.s, CommandId::Move);
    let sel = rectangle([40., 40., 220., 340.]);
    select(&mut sc.s, sel);
    assert_eq!(hover_segments(&mut sc.s, sc.other_pts[0]), hover_segments(&mut sc.s, sc.empty_pt), "pixel selection does not light other layer path");
    send_pick(&mut sc.s, PickDev::Pen, sc.other_pts[0], Some([20., 0.]), 1000);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.paint), "pixel selection drag stays on paint");
    invoke(&mut sc.s, CommandId::Undo);
    send_pick(&mut sc.s, PickDev::Pen, sc.other_pts[0], None, 2000);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.v_other), "pixel selection tap picks object");

    let mut sc = other_layers_scene();
    let pid = occurrence_token(sc.paint);
    sc.s.layer_action(LayerAction::AddMask { id: pid, replace: false }).unwrap();
    sc.s.layer_action(LayerAction::Select { id: pid, mask: true }).unwrap();
    invoke(&mut sc.s, CommandId::Move);
    assert_eq!(hover_segments(&mut sc.s, sc.other_pts[0]), 0, "mask target does not light other layer path");
    send_pick(&mut sc.s, PickDev::Pen, sc.other_pts[0], Some([20., 0.]), 1000);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.paint), "mask drag stays on mask");
    invoke(&mut sc.s, CommandId::Undo);
    send_pick(&mut sc.s, PickDev::Pen, sc.other_pts[0], None, 2000);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.v_other), "mask tap picks object");

    let mut sc = other_layers_scene();
    sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.v_cur), mask: false }).unwrap();
    invoke(&mut sc.s, CommandId::Move);
    let from = surface_at(&sc.s, [40., 240.]);
    let to = surface_at(&sc.s, [240., 320.]);
    pointer_stroke(&mut sc.s, PointerKind::Pen, 30, [from.x, from.y], [to.x, to.y], 1000);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.v_cur), "marquee stays on current layer");
    invoke(&mut sc.s, CommandId::SelectAll);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.v_cur));
    assert_eq!(sc.s.selected_vector_items().map(|v| v.layer), Some(sc.v_cur), "Select All stays on current layer");
    send_pick(&mut sc.s, PickDev::Pen, sc.empty_pt, None, 2000);
    assert!(sc.s.selected_vector_items().is_none(), "empty tap clears selection");
    invoke(&mut sc.s, CommandId::EditPoints);
    send_pick(&mut sc.s, PickDev::Pen, sc.other_pts[0], None, 3000);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.v_cur), "Edit Points stays on current layer");
    invoke(&mut sc.s, CommandId::CorrectLine);
    send_pick(&mut sc.s, PickDev::Pen, sc.other_pts[0], Some([10., 10.]), 4000);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.v_cur), "Correct Line stays on current layer");

    let mut sc = other_layers_scene();
    invoke(&mut sc.s, CommandId::Move);
    sc.s.frame(1, 1).unwrap();
    let cmd = sc.s.command(CommandId::ObjectAllLayers);
    assert!(cmd.checkable && cmd.enabled && cmd.selected);
    assert_eq!(cmd.label.as_ref(), "Select on all layers");
    assert_eq!(CommandId::ObjectAllLayers.icon(), Some("layers"));
    assert!(sc.s.state.tool_settings_panel().rows.iter().any(|r| matches!(r, ToolPanelRow::Check(item) if item.command == CommandId::ObjectAllLayers)));
    sc.s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.paint), mask: false }).unwrap();
    invoke(&mut sc.s, CommandId::Move);
    sc.s.frame(2, 2).unwrap();
    let bar = sc.s.state.settings_bar.as_ref().expect("Sketch settings bar");
    assert!(bar.entries.iter().any(|e| e.id == "object_all_layers" && e.visible));
    assert!(bar.items.iter().any(|i| matches!(&i.option, ToolOption::Action { state, .. } if state.id == CommandId::ObjectAllLayers)));
    let mut ph = session(Platform::Android);
    ph.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Android), ..WorkspaceState::default() }) }).unwrap();
    ph.state.phone.preset = WorkspacePreset::Painter;
    ph.mutate_session(|m| m.workspace.layout.set_phone_tool_settings_bar(WorkspacePreset::Painter, true)).unwrap();
    ph.set_viewport([412., 891.], [412, 891]).unwrap();
    invoke(&mut ph, CommandId::Move);
    ph.frame(1, 1).unwrap();
    assert!(ph.state.settings_bar.as_ref().is_some_and(|b| b.entries.iter().any(|e| e.id == "object_all_layers")));

    let default_json = serde_json::to_value(&sc.s.state.settings).unwrap();
    assert!(default_json.get("object_current_layer_only").is_none(), "default is omitted in JSON");
    invoke(&mut sc.s, CommandId::ObjectAllLayers);
    assert!(!sc.s.command(CommandId::ObjectAllLayers).selected);
    let saved = sc.s.state.requests.iter().rev().find_map(|r| match &r.kind { HostRequestKind::SaveSettings { settings } => Some((**settings).clone()), _ => None }).expect("saved");
    assert!(saved.object_current_layer_only);
    let mut restored = session(Platform::Gtk);
    restored.dispatch(UiAction::RestoreSettings { settings: Box::new(saved) }).unwrap();
    assert!(!restored.command(CommandId::ObjectAllLayers).selected);
    let old: Settings = serde_json::from_str("{}").unwrap();
    assert!(!old.object_current_layer_only, "missing key defaults to on");

    sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.i_cur), mask: false }).unwrap();
    invoke(&mut sc.s, CommandId::ScaleRotate);
    assert!(!sc.s.state.tool_actions.iter().any(|a| a.command == CommandId::ObjectAllLayers), "Transform has no checkbox");
    send_pick(&mut sc.s, PickDev::Pen, sc.other_pts[3], None, 5000);
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.i_other), "Transform stays unchanged");
}

#[test]
fn object_pick_across_layers_table_priority_rules_and_persistence() {
    check_object_pick_matrix();
    check_priority_paint_rules_six_and_settings();
}

#[test]
fn double_tap_on_text_of_another_layer_opens_typing() {
    let mut sc = other_layers_scene();
    let text_layer = sc.other_layers[1];
    let text_pt = sc.other_pts[1];
    let mut clock = 1000u64;
    for (start_name, start_layer) in [("vector", sc.v_cur), ("paint", sc.paint)] {
        for dev in [PickDev::Pen, PickDev::Mouse, PickDev::FingerObject, PickDev::FingerBrush] {
            if start_layer == sc.v_cur && dev == PickDev::FingerBrush { continue; }
            sc.s.end_finger_object_hold();
            if sc.s.typing.open() { text(&mut sc.s, TextAction::Done); }
            if !sc.s.command(CommandId::ObjectAllLayers).selected { invoke(&mut sc.s, CommandId::ObjectAllLayers); }
            sc.s.layer_action(LayerAction::Select { id: occurrence_token(start_layer), mask: false }).unwrap();
            invoke(&mut sc.s, if dev == PickDev::FingerBrush { CommandId::Brush } else { CommandId::Move });
            let sp = surface_at(&sc.s, text_pt);
            let pos = [sp.x, sp.y];
            clock += 1000;
            match dev {
                PickDev::Pen | PickDev::Mouse => {
                    let kind = if dev == PickDev::Pen { PointerKind::Pen } else { PointerKind::Mouse };
                    let id = if dev == PickDev::Pen { 40 } else { 41 };
                    pointer_stroke(&mut sc.s, kind, id, pos, pos, clock);
                    pointer_stroke(&mut sc.s, kind, id, pos, pos, clock + 120);
                }
                PickDev::FingerObject | PickDev::FingerBrush => {
                    finger_tap(&mut sc.s, 42, pos, clock);
                    finger_tap(&mut sc.s, 43, pos, clock + 120);
                    finger_frames(&mut sc.s, clock + 200);
                }
            }
            assert!(sc.s.typing.open(), "{start_name}/{dev:?}: double tap opens typing");
            assert_eq!(sc.s.engine.document().working.occurrence, Some(text_layer), "{start_name}/{dev:?}: switches to text layer");
            text(&mut sc.s, TextAction::Done);
        }
    }
    sc.s.end_finger_object_hold();
    invoke(&mut sc.s, CommandId::ObjectAllLayers);
    sc.s.layer_action(LayerAction::Select { id: occurrence_token(sc.v_cur), mask: false }).unwrap();
    invoke(&mut sc.s, CommandId::Move);
    let sp = surface_at(&sc.s, text_pt);
    let pos = [sp.x, sp.y];
    pointer_stroke(&mut sc.s, PointerKind::Pen, 40, pos, pos, clock + 2000);
    pointer_stroke(&mut sc.s, PointerKind::Pen, 40, pos, pos, clock + 2120);
    assert!(!sc.s.typing.open(), "checkbox off keeps other-layer text closed");
    assert_eq!(sc.s.engine.document().working.occurrence, Some(sc.v_cur));
}

#[test]
fn cancelling_other_layer_drag_restores_layer_selection_and_masks() {
    let mut sc = other_layers_scene();
    for layer in [sc.v_cur, sc.i_cur, sc.paint] {
        sc.s.layer_action(LayerAction::AddMask { id: occurrence_token(layer), replace: false }).unwrap();
    }
    let grp_items = sc.s.engine.document().scene().vector_layer(sc.v_cur).unwrap().pickable_children_in_scope(&[]);
    let obj_cur = sc.s.engine.document().scene().vector_layer(sc.v_cur).unwrap().clone();
    let (grouped, group_id) = obj_cur.group_items(&grp_items).unwrap();
    let g_edit = sc.s.engine.document().vector_object_edit(sc.v_cur, grouped).unwrap();
    sc.s.layer_edit(g_edit).unwrap();
    let inner_item = *sc.s.engine.document().scene().vector_layer(sc.v_cur).unwrap()
        .pickable_children_in_scope(&[group_id]).iter().next().unwrap();

    let prepare = |s: &mut UiSession<Recorder>, start: OccurrenceHandle, group: Option<(OccurrenceHandle, ItemId, ItemId)>| {
        s.end_finger_object_hold();
        s.layer_action(LayerAction::Select { id: occurrence_token(start), mask: false }).unwrap();
        invoke(s, CommandId::Move);
        if let Some((vl, gid, item)) = group {
            s.select_vector_items(vl, [gid].into()).unwrap();
            invoke(s, CommandId::EditPoints);
            s.select_vector_items(vl, [item].into()).unwrap();
            invoke(s, CommandId::Move);
            assert_eq!(s.vector_group_scope(vl), vec![gid]);
        }
        assert!(s.engine.document().scene().mask(start).is_some());
    };

    let targets = [("vector", sc.v_other, sc.other_pts[0]), ("image", sc.i_other, sc.other_pts[3])];
    let mut clock = 1000u64;

    for (start_name, start_layer, group) in [
        ("vector_with_mask_and_group", sc.v_cur, Some((sc.v_cur, group_id, inner_item))),
        ("image_with_mask", sc.i_cur, None),
    ] {
        for (target_name, target_layer, target_pt) in targets {
            for kind in [PointerKind::Pen, PointerKind::Mouse] {
                prepare(&mut sc.s, start_layer, group);
                let before_working = sc.s.engine.document().working.clone();
                let before_art = sc.s.engine.document().artwork.clone();
                let before_scope = sc.s.vector_group_scope(start_layer);
                let checkpoint = sc.s.engine.checkpoint();
                let sp = surface_at(&sc.s, target_pt);
                let from = [sp.x, sp.y];
                let to = [from[0] + 30., from[1] + 15.];
                let tool = if kind == PointerKind::Pen { ToolKind::Pen } else { ToolKind::Mouse };
                let id = if kind == PointerKind::Pen { 50 } else { 51 };
                clock += 1000;
                for (seq, (phase, pos, dt)) in [(ContactPhase::Down, from, 0u64), (ContactPhase::Move, to, 20)].into_iter().enumerate() {
                    let t = 1_000_000_000 + (clock + dt) * 1_000_000;
                    let r = sc.s.input(pointer_input(id, phase, kind, PointerButton::Primary, pos, t)).unwrap();
                    assert!(r.paint, "{start_name}/{target_name}/{kind:?}: press starts drag");
                    sc.s.pen(PenEvent { device_id: id, sequence: (seq + 1) as u64, timestamp_ns: t,
                        surface_position: Point { x: pos[0], y: pos[1] }, tool, phase: pen_phase(phase), ..event(&sc.s, (seq + 1) as u64, pen_phase(phase), 1.) });
                }
                assert_eq!(sc.s.engine.document().working.occurrence, Some(target_layer), "{start_name}/{target_name}/{kind:?}: switched during drag");
                let esc = sc.s.input(UiInput::Key { key: "Escape".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), divider: None, editing: false }).unwrap();
                assert!(esc.handled && esc.cancel_paint);
                let t_up = 1_000_000_000 + (clock + 40) * 1_000_000;
                let _ = sc.s.input(pointer_input(id, ContactPhase::Up, kind, PointerButton::Primary, to, t_up)).unwrap();
                sc.s.frame(t_up, t_up).unwrap();
                let after = &sc.s.engine.document().working;
                assert_eq!(after.occurrence, before_working.occurrence, "Escape/{start_name}/{target_name}/{kind:?}: layer");
                assert_eq!(after.layer_selection, before_working.layer_selection, "Escape/{start_name}/{target_name}/{kind:?}: layer selection");
                assert_eq!(after.vector_items, before_working.vector_items, "Escape/{start_name}/{target_name}/{kind:?}: vector selection");
                assert_eq!(after.target, before_working.target, "Escape/{start_name}/{target_name}/{kind:?}: target");
                assert_eq!(after.inspect_mask, before_working.inspect_mask, "Escape/{start_name}/{target_name}/{kind:?}: inspect_mask");
                assert_eq!(sc.s.vector_group_scope(start_layer), before_scope, "Escape/{start_name}/{target_name}/{kind:?}: group_scope");
                assert_eq!(sc.s.engine.document().artwork, before_art, "Escape/{start_name}/{target_name}/{kind:?}: artwork");
                assert_eq!(sc.s.engine.checkpoint(), checkpoint, "Escape/{start_name}/{target_name}/{kind:?}: checkpoint");
            }
        }
    }

    for (start_name, start_layer, group) in [
        ("vector_with_mask_and_group", sc.v_cur, Some((sc.v_cur, group_id, inner_item))),
        ("image_with_mask", sc.i_cur, None),
        ("paint_with_mask", sc.paint, None),
    ] {
        for (target_name, target_layer, target_pt) in targets {
            prepare(&mut sc.s, start_layer, group);
            let before_working = sc.s.engine.document().working.clone();
            let before_art = sc.s.engine.document().artwork.clone();
            let before_scope = sc.s.vector_group_scope(start_layer);
            let checkpoint = sc.s.engine.checkpoint();
            let sp = surface_at(&sc.s, target_pt);
            let from = [sp.x, sp.y];
            let to = [from[0] + 30., from[1] + 15.];
            clock += 1000;
            finger_sample(&mut sc.s, 60, ContactPhase::Down, from, clock);
            assert_eq!(sc.s.engine.document().working.occurrence, Some(target_layer), "2nd_finger/{start_name}/{target_name}: switched during drag");
            finger_sample(&mut sc.s, 60, ContactPhase::Move, to, clock + 30);
            finger_sample(&mut sc.s, 61, ContactPhase::Down, [from[0] + 120., from[1] + 80.], clock + 60);
            finger_sample(&mut sc.s, 60, ContactPhase::Up, to, clock + 90);
            finger_sample(&mut sc.s, 61, ContactPhase::Up, [from[0] + 120., from[1] + 80.], clock + 100);
            finger_frames(&mut sc.s, clock + 120);
            let after = &sc.s.engine.document().working;
            assert_eq!(after.occurrence, before_working.occurrence, "2nd_finger/{start_name}/{target_name}: layer");
            assert_eq!(after.layer_selection, before_working.layer_selection, "2nd_finger/{start_name}/{target_name}: layer selection");
            assert_eq!(after.vector_items, before_working.vector_items, "2nd_finger/{start_name}/{target_name}: vector selection");
            assert_eq!(after.target, before_working.target, "2nd_finger/{start_name}/{target_name}: target");
            assert_eq!(after.inspect_mask, before_working.inspect_mask, "2nd_finger/{start_name}/{target_name}: inspect_mask");
            assert_eq!(sc.s.vector_group_scope(start_layer), before_scope, "2nd_finger/{start_name}/{target_name}: group_scope");
            assert_eq!(sc.s.engine.document().artwork, before_art, "2nd_finger/{start_name}/{target_name}: artwork");
            assert_eq!(sc.s.engine.checkpoint(), checkpoint, "2nd_finger/{start_name}/{target_name}: checkpoint");
        }
    }

    sc.s.layer_action(LayerAction::ShowMask { id: occurrence_token(sc.paint), value: true }).unwrap();
    invoke(&mut sc.s, CommandId::Move);
    let mask_before = sc.s.engine.document().working.clone();
    let art_before = sc.s.engine.document().artwork.clone();
    let cp_before = sc.s.engine.checkpoint();
    assert_eq!(mask_before.inspect_mask, Some(sc.paint));
    assert!(matches!(mask_before.target, Some(layer_core::authored::SourceTarget::Coverage(_))));
    let sp = surface_at(&sc.s, sc.other_pts[0]);
    let from = [sp.x, sp.y];
    let to = [from[0] + 30., from[1] + 15.];
    clock += 1000;
    for (seq, (phase, pos, dt)) in [(ContactPhase::Down, from, 0u64), (ContactPhase::Move, to, 20)].into_iter().enumerate() {
        let t = 1_000_000_000 + (clock + dt) * 1_000_000;
        let r = sc.s.input(pointer_input(70, phase, PointerKind::Pen, PointerButton::Primary, pos, t)).unwrap();
        assert!(r.paint);
        sc.s.pen(PenEvent { device_id: 70, sequence: (seq + 1) as u64, timestamp_ns: t,
            surface_position: Point { x: pos[0], y: pos[1] }, tool: ToolKind::Pen, phase: pen_phase(phase), ..event(&sc.s, (seq + 1) as u64, pen_phase(phase), 1.) });
    }
    let esc = sc.s.input(UiInput::Key { key: "Escape".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), divider: None, editing: false }).unwrap();
    assert!(esc.handled && esc.cancel_paint);
    let t_up = 1_000_000_000 + (clock + 40) * 1_000_000;
    let _ = sc.s.input(pointer_input(70, ContactPhase::Up, PointerKind::Pen, PointerButton::Primary, to, t_up)).unwrap();
    sc.s.frame(t_up, t_up).unwrap();
    assert_eq!(sc.s.engine.document().working.occurrence, mask_before.occurrence, "Escape mask drag restores layer");
    assert_eq!(sc.s.engine.document().working.target, mask_before.target, "Escape mask drag restores mask target");
    assert_eq!(sc.s.engine.document().working.inspect_mask, mask_before.inspect_mask, "Escape mask drag restores inspect_mask");
    assert_eq!(sc.s.engine.document().artwork, art_before, "Escape mask drag restores mask position");
    assert_eq!(sc.s.engine.checkpoint(), cp_before, "Escape mask drag keeps checkpoint");
}

#[test]
fn object_pick_and_hover_with_100k_paths_on_other_layer_reuses_spatial_index() {
    use layer_core::authored::vector::{Anchor, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject};
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::NewVectorLayer);
    let huge = s.engine.document().working.occurrence.unwrap();
    let stroke = Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 2.))]));
    let records: Vec<Record> = (1..=100_000u64).map(|i| {
        let (x, y) = (250. + (i % 500) as f64 * 1.4, 100. + (i / 500) as f64 * 3.5);
        let geom = Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([x, y]), Anchor::corner([x + 1.0, y])], false)]).unwrap());
        Record::Path(PathItem::new(ItemId(i), geom, Arc::clone(&stroke)))
    }).collect();
    let edit = s.engine.document().vector_object_edit(huge, VectorObject::from_records(records)).unwrap();
    s.layer_edit(edit).unwrap();

    invoke(&mut s, CommandId::NewVectorLayer);
    let cur = s.engine.document().working.occurrence.unwrap();
    put_paths(&mut s, cur, vec![straight(1, &[[40., 40.], [180., 40.]], false)]);
    invoke(&mut s, CommandId::Move);

    let hover_at = |s: &mut UiSession<Recorder>, doc_pt: [f64; 2]| {
        let sp = surface_at(s, doc_pt);
        s.cursor_input(Some(PenEvent { surface_position: sp, phase: PenPhase::Hover, tool: ToolKind::Mouse, ..event(s, 1, PenPhase::Hover, 0.) }));
        let mut segs = Vec::new();
        s.append_layer_overlay(&mut segs);
        segs.len()
    };
    assert!(hover_at(&mut s, [110., 40.]) > 0, "current layer highlights");
    assert!(!s.vector_moves.index.borrow().by_layer.contains_key(&huge), "hover answering on current layer never indexes other layer");

    assert!(hover_at(&mut s, [250. + 50. * 1.4 + 0.5, 100. + 50. * 3.5]) > 0, "hover highlights path on 100k other layer");
    assert!(s.vector_moves.index.borrow().by_layer.contains_key(&huge));
    for step in 0..20 {
        let x = 250. + (60 + step) as f64 * 1.4 + 0.5;
        let y = 100. + (60 + step) as f64 * 3.5;
        assert!(hover_at(&mut s, [110., 40.]) > 0);
        assert!(hover_at(&mut s, [x, y]) > 0);
    }
    assert_eq!(s.vector_moves.index.borrow().by_layer.len(), 2, "both layer indices stay cached");
    send_pick(&mut s, PickDev::Mouse, [250. + 50. * 1.4 + 0.5, 100. + 50. * 3.5], None, 5000);
    assert_eq!(s.engine.document().working.occurrence, Some(huge), "clicking 100k layer picks it");
}

fn two_finger_canvas_drag(s: &mut UiSession<Recorder>, base_id: u64, first: [f32; 2], second: [f32; 2], delay_ms: u64, nudge_first: bool, start_ms: u64) -> InputReply {
    let mut a = first;
    finger_sample(s, base_id, ContactPhase::Down, a, start_ms);
    if nudge_first {
        a = [first[0] + 18., first[1] + 12.];
        finger_sample(s, base_id, ContactPhase::Move, a, start_ms + delay_ms / 2);
    }
    let join_ms = start_ms + delay_ms;
    let join = finger_sample(s, base_id + 1, ContactPhase::Down, second, join_ms);
    let (ma, mb) = ([a[0] + 70., a[1] + 45.], [second[0] + 110., second[1] + 45.]);
    finger_sample(s, base_id, ContactPhase::Move, ma, join_ms + 25);
    finger_sample(s, base_id + 1, ContactPhase::Move, mb, join_ms + 40);
    finger_sample(s, base_id, ContactPhase::Up, ma, join_ms + 65);
    finger_sample(s, base_id + 1, ContactPhase::Up, mb, join_ms + 80);
    finger_frames(s, join_ms + 85);
    join
}

fn two_finger_tap_at(s: &mut UiSession<Recorder>, base_id: u64, first: [f32; 2], second: [f32; 2], delay_ms: u64, start_ms: u64) -> InputReply {
    finger_sample(s, base_id, ContactPhase::Down, first, start_ms);
    let join_ms = start_ms + delay_ms;
    let join = finger_sample(s, base_id + 1, ContactPhase::Down, second, join_ms);
    finger_sample(s, base_id, ContactPhase::Up, first, join_ms + 25);
    finger_sample(s, base_id + 1, ContactPhase::Up, second, join_ms + 40);
    finger_frames(s, join_ms + 45);
    join
}

fn box_surface_pair(s: &UiSession<Recorder>, b: [f32; 4], order: usize) -> ([f32; 2], [f32; 2]) {
    let pt = |x: f32, y: f32| { let p = surface_at(s, [f64::from(x), f64::from(y)]); [p.x, p.y] };
    let (in_a, in_b, out) = (pt(b[0] + (b[2] - b[0]) * 0.3, (b[1] + b[3]) * 0.5), pt(b[0] + (b[2] - b[0]) * 0.7, (b[1] + b[3]) * 0.5), pt(b[2] + 220., b[3] + 180.));
    match order { 0 => (in_a, in_b), 1 => (in_b, in_a), 2 => (in_a, out), _ => (out, in_a) }
}

fn selected_vector_box_session(mode: FingerDrawing) -> (UiSession<Recorder>, OccurrenceHandle, layer_core::authored::vector::ItemId) {
    use layer_core::authored::vector::{Anchor, Fill, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Style, Subpath};
    let mut s = session(Platform::Gtk);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = mode;
    invoke(&mut s, CommandId::NewVectorLayer);
    let layer = s.engine.document().working.occurrence.unwrap();
    let anchors = [[120., 120.], [340., 120.], [340., 320.], [120., 320.]].map(Anchor::corner);
    let fill = Fill { paint: Paint::color(layer_core::color::RgbColor::BLACK), unknown: None };
    let path = PathItem::new(ItemId(7), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, true)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Fill(fill)])));
    put_paths(&mut s, layer, vec![path]);
    invoke(&mut s, CommandId::Move);
    s.select_vector_items(layer, [ItemId(7)].into()).unwrap();
    (s, layer, ItemId(7))
}

fn selected_image_box_session(mode: FingerDrawing) -> (UiSession<Recorder>, layer_core::authored::ImageObjectHandle) {
    let mut s = session(Platform::Gtk);
    s.renderer_mut().tiled_sources = true;
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = mode;
    s.place_layer_source("Photo", Arc::unwrap_or_clone(rgba8_source([220, 200], |_, _| [255; 4])), Some(Point { x: 240., y: 220. })).unwrap();
    invoke(&mut s, CommandId::ApplyTransform);
    invoke(&mut s, CommandId::Move);
    let obj = *s.selected_objects().iter().next().unwrap();
    (s, obj)
}

#[test]
fn second_finger_on_transform_scale_moves_canvas_without_grabbing_box() {
    for (mode, delay_ms, nudge_first, order) in [
        (FingerDrawing::Object, 20, false, 2), (FingerDrawing::Object, 200, true, 3), (FingerDrawing::Object, 499, false, 2),
        (FingerDrawing::On, 20, true, 3), (FingerDrawing::On, 200, false, 2), (FingerDrawing::On, 499, true, 3),
    ] {
        let mut s = filled_selection_session();
        s.state.settings.finger_drawing = mode;
        invoke(&mut s, CommandId::ScaleRotate);
        let (first, second) = box_surface_pair(&s, s.transform_document_bounds().unwrap(), order);
        let (quad_before, pivot_before, cam_before) = (s.operation.quad(), s.operation.pivot(), s.state.camera.view());
        let label = format!("{mode:?}/delay={delay_ms}/nudge={nudge_first}/order={order}");
        assert!(!two_finger_canvas_drag(&mut s, 10, first, second, delay_ms, nudge_first, 100).paint, "{label}");
        assert_eq!((s.operation.quad(), s.operation.pivot()), (quad_before, pivot_before), "{label}: box unchanged");
        assert_ne!(s.state.camera.view(), cam_before, "{label}: canvas moves");
        assert!(!s.command(CommandId::Undo).enabled, "{label}: no local transform step");
    }

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let (in_a, out) = box_surface_pair(&s, s.transform_document_bounds().unwrap(), 2);
    let quad_before = s.operation.quad();
    finger_sample(&mut s, 1, ContactPhase::Down, in_a, 100);
    assert!(!finger_sample(&mut s, 2, ContactPhase::Down, out, 140).paint);
    finger_sample(&mut s, 1, ContactPhase::Up, in_a, 180);
    assert!(!finger_sample(&mut s, 3, ContactPhase::Down, in_a, 200).paint, "returning finger while survivor stays down must not grab box");
    finger_sample(&mut s, 3, ContactPhase::Move, [in_a[0] + 60., in_a[1] + 40.], 230);
    finger_sample(&mut s, 2, ContactPhase::Up, out, 260);
    finger_sample(&mut s, 3, ContactPhase::Up, [in_a[0] + 60., in_a[1] + 40.], 270);
    finger_frames(&mut s, 275);
    assert_eq!(s.operation.quad(), quad_before);
    let (after_a, _) = box_surface_pair(&s, s.transform_document_bounds().unwrap(), 0);
    finger_drag(&mut s, 4, after_a, [after_a[0] + 40., after_a[1] + 20.], 1200);
    assert_ne!(s.operation.quad(), quad_before, "one-finger drag works again after all fingers lift");
}

#[test]
fn second_finger_on_warp_moves_canvas_leaving_nodes_tangents_and_split_unchanged() {
    let sp = |s: &UiSession<Recorder>, p: Point| { let q = surface_at(s, [f64::from(p.x), f64::from(p.y)]); [q.x, q.y] };
    let shows_tangents = |s: &UiSession<Recorder>, node: u32| {
        let p = sp(s, s.operation.mesh().unwrap().tangent(node, 0).unwrap());
        s.transform_handle_points().into_iter().any(|h| (h[0] - p[0]).hypot(h[1] - p[1]) < 1.)
    };
    let warp_session = |mode: FingerDrawing| {
        let mut s = filled_selection_session();
        s.state.settings.finger_drawing = mode;
        invoke(&mut s, CommandId::ScaleRotate);
        invoke(&mut s, CommandId::TransformWarp);
        let n5 = s.operation.mesh().unwrap().node(5).unwrap();
        pen_at(&mut s, 1, PenPhase::Down, [n5.x, n5.y]);
        pen_at(&mut s, 2, PenPhase::Up, [n5.x, n5.y]);
        assert!(shows_tangents(&s, 5) && !shows_tangents(&s, 6));
        s
    };

    for (mode, delay_ms, reverse) in [(FingerDrawing::Object, 20, false), (FingerDrawing::Object, 200, true), (FingerDrawing::On, 499, false), (FingerDrawing::On, 20, true)] {
        let mut s = warp_session(mode);
        let (mesh_before, quad_before, cam_before) = (s.operation.mesh().unwrap(), s.operation.quad(), s.state.camera.view());
        let (n6, n9) = (sp(&s, mesh_before.node(6).unwrap()), sp(&s, mesh_before.node(9).unwrap()));
        let (first, second) = if reverse { (n9, n6) } else { (n6, n9) };
        let label = format!("{mode:?}/delay={delay_ms}/reverse={reverse}");
        assert!(!two_finger_canvas_drag(&mut s, 20, first, second, delay_ms, true, 100).paint, "{label}");
        assert_eq!((s.operation.mesh().unwrap(), s.operation.quad()), (mesh_before, quad_before), "{label}: warp unchanged");
        assert_eq!(s.operation.selected_nodes(), &std::collections::BTreeSet::from([5]), "{label}: node selection unchanged");
        assert!(shows_tangents(&s, 5) && !shows_tangents(&s, 6), "{label}: active node tangents unchanged");
        assert_ne!(s.state.camera.view(), cam_before, "{label}: canvas moves");
    }

    let mut s = warp_session(FingerDrawing::Object);
    invoke(&mut s, CommandId::WarpSelectPoints);
    let (mesh_before, cam_before) = (s.operation.mesh().unwrap(), s.state.camera.view());
    let (n5, n6) = (sp(&s, mesh_before.node(5).unwrap()), sp(&s, mesh_before.node(6).unwrap()));
    assert!(!two_finger_canvas_drag(&mut s, 30, n5, n6, 20, false, 100).paint);
    assert_eq!(s.operation.selected_nodes(), &std::collections::BTreeSet::from([5]), "select-points toggle rolled back");
    assert!(shows_tangents(&s, 5));
    assert_ne!(s.state.camera.view(), cam_before);

    let mut s = warp_session(FingerDrawing::Object);
    let (mesh_before, cam_before) = (s.operation.mesh().unwrap(), s.state.camera.view());
    let (tang, n9) = (sp(&s, mesh_before.tangent(5, 0).unwrap()), sp(&s, mesh_before.node(9).unwrap()));
    assert!(!two_finger_canvas_drag(&mut s, 40, tang, n9, 200, true, 100).paint);
    assert_eq!(s.operation.mesh().unwrap(), mesh_before, "warp tangent unchanged");
    assert_ne!(s.state.camera.view(), cam_before);

    let mut s = warp_session(FingerDrawing::Object);
    invoke(&mut s, CommandId::WarpSplitVertical);
    let (mesh_before, cam_before) = (s.operation.mesh().unwrap(), s.state.camera.view());
    let (a, b) = (sp(&s, Point { x: 170., y: 180. }), sp(&s, Point { x: 230., y: 220. }));
    assert!(!two_finger_canvas_drag(&mut s, 50, a, b, 200, false, 100).paint);
    assert!(s.command(CommandId::WarpSplitVertical).selected, "armed warp split stays armed");
    assert_eq!(s.operation.mesh().unwrap(), mesh_before);
    assert_ne!(s.state.camera.view(), cam_before);
    key(&mut s, "Escape", true, false, false);
    assert!(!s.command(CommandId::WarpSplitVertical).selected, "escape still disarms split");
    invoke(&mut s, CommandId::WarpSplitVertical);
    invoke(&mut s, CommandId::TransformFree);
    assert!(!s.command(CommandId::WarpSplitVertical).selected, "mode switch still disarms split");
}

#[test]
fn second_finger_on_selected_vector_or_image_moves_canvas_without_grabbing() {
    for (mode, delay_ms, nudge_first, order) in [
        (FingerDrawing::Object, 20, false, 2), (FingerDrawing::Object, 200, true, 3), (FingerDrawing::Object, 499, false, 2),
        (FingerDrawing::On, 20, true, 3), (FingerDrawing::On, 200, false, 2), (FingerDrawing::On, 499, true, 3),
    ] {
        let (mut s, layer, item) = selected_vector_box_session(mode);
        let bounds_before = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap();
        let (first, second) = box_surface_pair(&s, bounds_before.map(|v| v as f32), order);
        let (cp_before, cam_before) = (s.engine.checkpoint(), s.state.camera.view());
        let label = format!("vector/{mode:?}/delay={delay_ms}/nudge={nudge_first}/order={order}");
        assert!(!two_finger_canvas_drag(&mut s, 10, first, second, delay_ms, nudge_first, 100).paint, "{label}");
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap(), bounds_before, "{label}: vector unchanged");
        assert_eq!(s.selected_vector_items().map(|sel| (*sel.items).clone()), Some([item].into()), "{label}: vector selection unchanged");
        assert_eq!(s.engine.checkpoint(), cp_before, "{label}: checkpoint unchanged");
        assert_ne!(s.state.camera.view(), cam_before, "{label}: canvas moves");

        let (mut s, obj) = selected_image_box_session(mode);
        let (first, second) = box_surface_pair(&s, s.object_frame_bounds().unwrap(), order);
        let (affine_before, cp_before, cam_before) = (s.engine.document().scene().object(obj).unwrap().affine, s.engine.checkpoint(), s.state.camera.view());
        let label = format!("image/{mode:?}/delay={delay_ms}/nudge={nudge_first}/order={order}");
        assert!(!two_finger_canvas_drag(&mut s, 20, first, second, delay_ms, nudge_first, 100).paint, "{label}");
        assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, affine_before, "{label}: image unchanged");
        assert_eq!(s.selected_objects(), [obj].into(), "{label}: image selection unchanged");
        assert_eq!(s.engine.checkpoint(), cp_before, "{label}: checkpoint unchanged");
        assert_ne!(s.state.camera.view(), cam_before, "{label}: canvas moves");
    }
}

#[test]
fn two_finger_tap_on_active_box_undoes_previous_move() {
    for (mode, delay_ms) in [(FingerDrawing::Object, 20), (FingerDrawing::On, 200)] {
        let mut s = filled_selection_session();
        s.state.settings.finger_drawing = mode;
        invoke(&mut s, CommandId::ScaleRotate);
        let start_quad = s.operation.quad();
        let (grab, _) = box_surface_pair(&s, s.transform_document_bounds().unwrap(), 0);
        finger_drag(&mut s, 1, grab, [grab[0] + 60., grab[1] + 35.], 100);
        assert_ne!(s.operation.quad(), start_quad);
        let (in_a, in_b) = box_surface_pair(&s, s.transform_document_bounds().unwrap(), 0);
        let cam_before = s.state.camera.view();
        assert!(!two_finger_tap_at(&mut s, 10, in_a, in_b, delay_ms, 1200).paint, "scale/{mode:?}/delay={delay_ms}");
        assert_eq!((s.operation.quad(), s.state.camera.view()), (start_quad, cam_before), "scale/{mode:?}/delay={delay_ms}: undoes move");
    }

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::TransformWarp);
    let start_mesh = s.operation.mesh().unwrap();
    let sp = |s: &UiSession<Recorder>, p: Point| { let q = surface_at(s, [f64::from(p.x), f64::from(p.y)]); [q.x, q.y] };
    let n5 = sp(&s, start_mesh.node(5).unwrap());
    finger_drag(&mut s, 1, n5, [n5[0] + 40., n5[1] + 25.], 100);
    assert_ne!(s.operation.mesh().unwrap(), start_mesh);
    let moved_mesh = s.operation.mesh().unwrap();
    let (n6, n9) = (sp(&s, moved_mesh.node(6).unwrap()), sp(&s, moved_mesh.node(9).unwrap()));
    assert!(!two_finger_tap_at(&mut s, 20, n6, n9, 20, 1200).paint);
    assert_eq!(s.operation.mesh().unwrap(), start_mesh, "warp: two-finger tap undoes node drag");

    let (mut s, layer, item) = selected_vector_box_session(FingerDrawing::Object);
    let start_bounds = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap();
    let (grab, _) = box_surface_pair(&s, start_bounds.map(|v| v as f32), 0);
    finger_drag(&mut s, 1, grab, [grab[0] + 60., grab[1] + 35.], 100);
    let moved = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap();
    assert_ne!(moved, start_bounds);
    let (a, b) = box_surface_pair(&s, moved.map(|v| v as f32), 0);
    assert!(!two_finger_tap_at(&mut s, 30, a, b, 20, 1200).paint);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap(), start_bounds, "vector: two-finger tap undoes move");

    let (mut s, obj) = selected_image_box_session(FingerDrawing::Object);
    let start_affine = s.engine.document().scene().object(obj).unwrap().affine;
    let (grab, _) = box_surface_pair(&s, s.object_frame_bounds().unwrap(), 0);
    finger_drag(&mut s, 1, grab, [grab[0] + 60., grab[1] + 35.], 100);
    assert_ne!(s.engine.document().scene().object(obj).unwrap().affine, start_affine);
    let (a, b) = box_surface_pair(&s, s.object_frame_bounds().unwrap(), 0);
    assert!(!two_finger_tap_at(&mut s, 40, a, b, 20, 1200).paint);
    assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, start_affine, "image: two-finger tap undoes move");
}

#[test]
fn warp_node_drag_after_refused_sample_keeps_pressed_node() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::Deselect);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::TransformDistort);
    let quad = s.operation.quad();
    let (w, h) = (quad[1].x - quad[0].x, quad[3].y - quad[0].y);
    drag_to(&mut s, quad[1], Point { x: quad[1].x - w * 0.4, y: quad[1].y + h * 0.2 });
    invoke(&mut s, CommandId::TransformWarp);
    let outer = s.engine.transform_preview().unwrap().targets[0].transform.placement.outer;
    let sp = |s: &UiSession<Recorder>, p: Point| { let p = outer.map(p).unwrap(); let q = surface_at(s, [f64::from(p.x), f64::from(p.y)]); [q.x, q.y] };
    let mesh0 = s.operation.mesh().unwrap();
    let n5 = mesh0.node(5).unwrap();
    let n5_doc = outer.map(n5).unwrap();
    pen_at(&mut s, 1, PenPhase::Down, [n5_doc.x, n5_doc.y]);
    pen_at(&mut s, 2, PenPhase::Up, [n5_doc.x, n5_doc.y]);
    let (n0, n3) = (mesh0.node(0).unwrap(), mesh0.node(3).unwrap());
    let start = sp(&s, n0);
    let refused = sp(&s, Point { x: n0.x - 3. * (n3.x - n0.x), y: n0.y });
    finger_sample(&mut s, 1, ContactPhase::Down, start, 100);
    finger_sample(&mut s, 1, ContactPhase::Move, refused, 120);
    assert!(s.notice_id().is_some(), "first sample must be refused");
    let end = [start[0] - 25., start[1] - 15.];
    finger_sample(&mut s, 1, ContactPhase::Move, end, 140);
    finger_sample(&mut s, 1, ContactPhase::Up, end, 160);
    finger_frames(&mut s, 165);
    let mesh1 = s.operation.mesh().unwrap();
    assert_eq!(mesh1.node(5).unwrap(), n5, "previously selected node stays put");
    assert_ne!(mesh1.node(0).unwrap(), n0, "pressed node moves after refused sample");
}

#[test]
fn withdraw_finger_preserves_earlier_reused_id_stroke_and_delivers_queued_cancel_when_fifo_full() {
    let mut s = finger_session();
    s.renderer_mut().painting_unready = true;
    finger_sample(&mut s, 60, ContactPhase::Down, [240., 300.], 0);
    finger_sample(&mut s, 60, ContactPhase::Move, [320., 300.], 15);
    finger_sample(&mut s, 60, ContactPhase::Up, [320., 300.], 30);
    finger_sample(&mut s, 60, ContactPhase::Down, [280., 360.], 100);
    finger_sample(&mut s, 62, ContactPhase::Down, [360., 360.], 125);
    finger_sample(&mut s, 60, ContactPhase::Move, [220., 360.], 150);
    finger_sample(&mut s, 62, ContactPhase::Move, [420., 360.], 155);
    finger_sample(&mut s, 60, ContactPhase::Up, [220., 360.], 180);
    finger_sample(&mut s, 62, ContactPhase::Up, [420., 360.], 185);
    s.renderer_mut().painting_unready = false;
    finger_frames(&mut s, 250);
    assert_eq!(s.engine.metrics().committed_strokes, 1, "earlier stroke with reused finger id must survive withdrawal of later pinch");
    assert_eq!(s.engine.undo_len(), 1);

    let mut full = finger_session();
    finger_sample(&mut full, 1, ContactPhase::Down, [300., 360.], 0);
    finger_frames(&mut full, 20);
    assert!(full.pen_contact && full.engine.has_active_stroke());
    let filler = PenEvent {
        phase: PenPhase::Hover,
        tool: layer_engine::ToolKind::Pen,
        pressure: 0.,
        ..event(&full, 900, PenPhase::Hover, 0.)
    };
    while full.pen.free_slots() > 0 { full.pen.push(filler).unwrap(); }
    finger_sample(&mut full, 2, ContactPhase::Down, [380., 360.], 40);
    finger_sample(&mut full, 1, ContactPhase::Up, [300., 360.], 70);
    finger_sample(&mut full, 2, ContactPhase::Up, [380., 360.], 75);
    finger_frames(&mut full, 200);
    assert!(!full.pen_contact && !full.engine.has_active_stroke(), "queued Cancel from withdraw_finger must end delivered stroke once FIFO drains");
}
