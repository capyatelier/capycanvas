#[test]
fn finger_loupe_offset_uses_monitor_height_then_surface_scale() {
    for scale in [0.5, 1., 2., 3.] {
        for (height, expected) in [(None, 67.), (Some([1000., 250.]), 63.),
            (Some([1000., 1000.]), 59.), (Some([2000., 100.]), 87.),
            (Some([1000., 0.]), 67.), (Some([1000., -1.]), 67.)] {
            assert_eq!(finger_loupe_offset(height, scale), expected * scale);
        }
    }
}

#[test]
fn malformed_chrome_contact_is_dropped_without_side_effects() {
    for platform in Platform::ALL {
        let mut s=session(platform);
        let before=serde_json::to_value(&s.state).unwrap();let checkpoint=s.engine.checkpoint();
        for viewport in [[f32::NAN,900.],[1200.,f32::INFINITY]] {
            assert!(s.input(UiInput::Chrome {event:ChromeEvent::Contact,
                facts:ChromeFacts{popup_open:true,..Default::default()},viewport}).is_err());
            assert_eq!(serde_json::to_value(&s.state).unwrap(),before);assert_eq!(s.engine.checkpoint(),checkpoint);
        }
    }
}
fn picker_pointer(
    s: &mut UiSession<Recorder>,
    id: u64,
    phase: ContactPhase,
    kind: PointerKind,
    p: [f32; 2],
) -> InputReply {
    s.input(pointer_input(id, phase, kind, PointerButton::Primary, p, 1))
    .unwrap()
}
fn picker_hold_frame(s: &mut UiSession<Recorder>) -> UiChange {
    let due = 1 + s.touch_policy().hold_ns();
    s.frame(due, due).unwrap()
}
fn picker_reply(s: &mut UiSession<Recorder>, rgba: [f32; 4]) {
    let request = *s.renderer_mut().sample_requests.last().unwrap();
    s.renderer_mut().sample_reply = Some(layer_render::ColorSample {
        request_id: request.request_id,
        rgba,
        layer: None,
    });
    s.frame(10, 10).unwrap();
}

#[test]
fn invalid_pen_release_cancels_the_consumed_picker_contact() {
    let mut s=session(Platform::Gtk);
    let colors=s.state.colors.clone();
    invoke(&mut s,CommandId::Eyedropper);
    assert!(!picker_pointer(&mut s,7,ContactPhase::Down,PointerKind::Pen,[300.,300.]).paint);
    assert!(s.interaction.pointer.is_none());
    assert!(s.eyedropper.picking.consumed.contains(&(PointerKind::Pen,7)));
    picker_pointer(&mut s,7,ContactPhase::Up,PointerKind::Pen,[f32::NAN;2]);
    assert!(s.eyedropper.picking.previous.is_none() && s.eyedropper.picking.consumed.is_empty());
    assert_eq!(s.state.colors,colors);
    assert!(picker_pointer(&mut s,8,ContactPhase::Down,PointerKind::Pen,[300.,300.]).paint);
    picker_pointer(&mut s,8,ContactPhase::Cancel,PointerKind::Pen,[300.,300.]);
}

#[test]
fn malformed_hover_has_no_cursor_or_eraser_side_effects() {
    let mut s=session(Platform::Gtk);
    let valid=event(&s,1,PenPhase::Hover,0.5);
    s.cursor_input(Some(valid));
    for corrupt in 0..7 {
        let mut bad=PenEvent {tool:layer_engine::ToolKind::Eraser,..valid};
        match corrupt {
            0=>bad.surface_position.x=f32::NAN,1=>bad.surface_position.y=f32::INFINITY,
            2=>bad.pressure=f32::NAN,3=>bad.tilt_radians[0]=f32::NAN,
            4=>bad.tilt_radians[1]=f32::NAN,5=>bad.twist_radians=f32::NAN,
            _=>bad.distance=f32::NAN,
        }
        s.cursor_input(Some(bad));
        assert!(!s.interaction.eraser_end);
        assert_eq!(s.cursor.event,Some(valid));
    }
}

#[test]
fn picker_cancellation_replies_release_zen_chrome_and_keep_capy() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        invoke(&mut s, CommandId::ZenMode);
        s.try_mutate_session(|m| {
            m.workspace.layout.header.add(HeaderZone::Left, None, &[HeaderItem::Tool { control: ToolbarControl::ColorPicker }])
        }).unwrap();
        let id = s.state.workspace.layout.header.entries().map(|entry| entry.id).max().unwrap();
        s.dispatch(UiAction::MeasureHeader { height: 48., items: vec![HeaderItemBounds {
            id, bounds: Bounds { x: 6., y: 6., width: 36., height: 36. } }], menu: None }).unwrap();
        invoke(&mut s, CommandId::Eyedropper);
        s.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Settings { anchor: DrawerAnchor::Header { id } } }).unwrap();
        assert!(s.state.customization.drawer.as_ref().unwrap().compact);
        assert!(!chrome(&mut s, ChromeEvent::Refresh, ChromeFacts::default()).chrome_hidden);
        let reply = key(&mut s, "Escape", true, false, false);
        assert!(s.state.customization.drawer.is_none());
        assert!(reply.chrome_hidden && reply.keep_zen_button, "{platform:?}: picker cancellation must publish current Zen visibility");
    }
}

#[test]
fn color_picker_drag_follows_the_pointer_and_commits_on_release_without_a_stroke() {
    for kind in [PointerKind::Mouse, PointerKind::Pen] {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::Eraser);
        let previous = s.state.layer_tools.tool;
        let original = s.state.colors.clone();
        let brush = s.engine.brush().clone();
        let revision = s.engine.document().revision;
        invoke(&mut s, CommandId::Eyedropper);
        assert_eq!(
            s.editing_state().canvas_tool,
            LayerCanvasTool::Paint
        );
        let hover = event(&s, 1, PenPhase::Hover, 0.);
        s.cursor_input(Some(hover));
        s.frame(1, 1).unwrap();
        picker_reply(&mut s, [0.2, 0.4, 0.8, 1.]);
        assert_eq!(s.state.colors, original);
        assert_eq!(s.engine.brush(), &brush);
        assert_ne!(*s.state.preview_colors(), original);
        let ring = s.color_picker_overlay().unwrap();
        assert_eq!(
            ring.original,
            original
                .definition()
                .linear_in(s.engine.document().composition().color.space)
                .unwrap()
        );
        assert!(!ring.classic);
        assert!(
            !picker_pointer(
                &mut s,
                1,
                ContactPhase::Down,
                kind,
                [hover.surface_position.x, hover.surface_position.y]
            )
            .paint
        );
        s.frame(11, 11).unwrap();
        assert_eq!(s.state.colors, original);
        assert!(s.color_picker_overlay().is_some());
        picker_pointer(&mut s, 1, ContactPhase::Move, kind, [400., 400.]);
        s.frame(12, 12).unwrap();
        picker_reply(&mut s, [0.8, 0.2, 0.1, 1.]);
        assert_eq!(s.state.colors, original);
        picker_pointer(&mut s, 1, ContactPhase::Up, kind, [400., 400.]);
        assert!(s.color_picker_overlay().is_none());
        s.frame(13, 13).unwrap();
        assert_eq!(s.state.layer_tools.tool, previous);
        assert_eq!(s.state.brush.tool, Tool::Eraser);
        assert_ne!(s.state.colors, original);
        assert!(!picker_pointer(&mut s, 1, ContactPhase::Move, kind, [400., 400.]).paint);
        assert!(!picker_pointer(&mut s, 1, ContactPhase::Up, kind, [400., 400.]).paint);
        assert_eq!(s.renderer_mut().dabs, 0);
        assert_eq!(s.engine.document().revision, revision);
        assert!(s.state.color_picker.preview.is_none());
    }
}

#[test]
fn a_held_picker_takes_the_released_color_even_when_its_key_goes_up_first() {
    for platform in Platform::ALL {
        for kind in [PointerKind::Mouse, PointerKind::Pen] {
            for key_first in [false, true] {
                let mut s = session(platform);
                let original = s.state.colors.clone();
                let brush = s.engine.brush().clone();
                key(&mut s, "Alt_L", true, false, false);
                assert!(s.eyedropper.picking.previous.is_some());
                picker_pointer(&mut s, 1, ContactPhase::Down, kind, [300., 300.]);
                s.frame(1, 1).unwrap();
                picker_reply(&mut s, [0.2, 0.4, 0.8, 1.]);
                picker_pointer(&mut s, 1, ContactPhase::Move, kind, [420., 360.]);
                if key_first { key(&mut s, "Alt_L", false, false, false); }
                picker_pointer(&mut s, 1, ContactPhase::Up, kind, [420., 360.]);
                if !key_first { key(&mut s, "Alt_L", false, false, false); }
                s.frame(12, 12).unwrap();
                let aim = s.state.camera.input_transform().map(layer_core::Point { x: 420., y: 360. });
                assert_eq!(s.renderer_mut().sample_requests.last().unwrap().position, [aim.x.floor() as u32, aim.y.floor() as u32]);
                picker_reply(&mut s, [0.8, 0.2, 0.1, 1.]);
                s.frame(13, 13).unwrap();
                let picked = s.state.colors.definition().linear_in(s.engine.document().composition().color.space).unwrap();
                assert!(picked.iter().zip([0.8, 0.2, 0.1, 1.]).all(|(a, b)| (a - b).abs() < 1e-3), "{platform:?} {kind:?} key first {key_first}: {picked:?}");
                assert_ne!(s.state.colors, original);
                assert!(s.eyedropper.picking.previous.is_none() && s.interaction.restores.is_empty());
                assert_eq!(s.engine.brush().diameter, brush.diameter);
                assert_eq!(s.renderer_mut().dabs, 0);
            }
        }
    }
}

#[test]
fn color_picker_editor_picks_publish_the_sample_without_changing_paint_or_history() {
    for kind in [PointerKind::Mouse, PointerKind::Touch] {
        let mut s = session(Platform::Gtk);
        let original = s.state.colors.clone();
        let history = s.state.color_library.history.clone();
        let space = s.engine.document().composition().color.space;
        let draft = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.9, 0.3, 1.]).unwrap();
        s.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Editor { original: draft } }).unwrap();
        assert!(s.state.color_picker.editor);
        let hover = event(&s, 1, PenPhase::Hover, 0.);
        let point = [hover.surface_position.x, hover.surface_position.y];
        if kind == PointerKind::Mouse {
            s.cursor_input(Some(hover));
        } else {
            picker_pointer(&mut s, 7, ContactPhase::Down, kind, point);
        }
        s.frame(1, 1).unwrap();
        picker_reply(&mut s, [0.2, 0.4, 0.8, 1.]);
        assert!(s.state.color_picker.preview.is_some());
        let glass = s.color_picker_overlay().unwrap();
        assert_eq!(s.state.color_picker.sample_point, Some(glass.sample));
        let lift = if kind == PointerKind::Touch { finger_loupe_offset(None, 1.) } else { 0. };
        assert_eq!(glass.center, [point[0], point[1] - lift], "a finger never covers the glass");
        assert_eq!(*s.state.preview_colors(), original);
        assert_eq!(s.color_picker_overlay().unwrap().original, draft.linear_in(space).unwrap());
        if kind == PointerKind::Mouse {
            picker_pointer(&mut s, 7, ContactPhase::Down, kind, point);
        }
        picker_pointer(&mut s, 7, ContactPhase::Up, kind, point);
        s.frame(2, 2).unwrap();
        assert!(!s.state.color_picker.editor);
        assert_eq!(s.state.color_picker.sample_point, None);
        let picked = s.state.color_picker.picked.unwrap().linear_in(space).unwrap();
        assert!(picked.iter().zip([0.2, 0.4, 0.8, 1.]).all(|(a, b)| (a - b).abs() < 1e-6));
        assert_eq!(s.state.colors, original);
        assert_eq!(s.state.color_library.history, history);
        assert_eq!(s.renderer_mut().dabs, 0);
    }
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Editor { original: layer_core::color::RgbColor::WHITE } }).unwrap();
    s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.)));
    assert_ne!(s.frame(1, 1).unwrap().regions & crate::regions::COLOR_PREVIEW, 0, "a moved sample republishes the picker");
    assert_eq!(s.frame(2, 2).unwrap().regions & crate::regions::COLOR_PREVIEW, 0);
    key(&mut s, "Escape", true, false, false);
    assert!(!s.state.color_picker.editor);
    assert!(s.state.color_picker.picked.is_none());
}

#[test]
fn color_editor_memory_reaches_paint_and_mask_colors_without_editing_the_drawing() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::QuickMask);
    let revision = s.engine.document().revision;
    let memory = crate::ColorEditorMemory { forms: [crate::ColorForm::LinearRgb, crate::ColorForm::Hsl, crate::ColorForm::Oklab], search: "sand".into() };
    s.dispatch(UiAction::Color { action: ColorAction::EditorMemory { memory: memory.clone(), shape: Some(ColorShape::Triangle) } }).unwrap();
    for colors in [s.state.display_colors(), &s.state.colors] {
        assert_eq!(crate::ColorEditor::for_slot(colors, crate::ColorSlot::Foreground).unwrap().memory(), &memory);
        assert_eq!(colors.shape, ColorShape::Triangle);
    }
    s.dispatch(UiAction::Color { action: ColorAction::EditorMemory { memory: memory.clone(), shape: None } }).unwrap();
    assert_eq!(s.state.colors.shape, ColorShape::Triangle);
    assert_eq!(s.engine.document().revision, revision);
    let mixed = crate::ColorEditorMemory { forms: [crate::ColorForm::Hsb; 3], search: String::new() };
    assert!(s.dispatch(UiAction::Color { action: ColorAction::EditorMemory { memory: mixed, shape: None } }).is_err());
    assert_eq!(crate::ColorEditor::for_slot(&s.state.colors, crate::ColorSlot::Foreground).unwrap().memory(), &memory);
}

#[test]
fn color_picker_keeps_selection_mask_colors_separate_from_artwork() {
    for saved in [false, true] {
        let mut s = session(Platform::Gtk);
        let artwork = s.state.colors.clone();
        invoke(&mut s, CommandId::SelectAll);
        invoke(&mut s, CommandId::QuickMask);
        if saved {
            invoke(&mut s, CommandId::SaveSelectionLayer);
        }
        s.dispatch(UiAction::SetColor {
            rgba: [0., 1., 0., 1.],
        })
        .unwrap();
        let original = s.state.display_colors().clone();
        assert_ne!(original, artwork);
        invoke(&mut s, CommandId::Eyedropper);
        let hover = event(&s, 1, PenPhase::Hover, 0.);
        s.cursor_input(Some(hover));
        s.frame(1, 1).unwrap();
        picker_reply(&mut s, [0.2, 0.4, 0.8, 1.]);
        assert_eq!(s.state.display_colors(), &original);
        assert_eq!(s.state.colors, artwork);
        assert_eq!(
            s.color_picker_overlay().unwrap().original,
            original
                .definition()
                .linear_in(s.engine.document().composition().color.space)
                .unwrap()
        );
        let preview = s.state.preview_colors().into_owned();
        assert_ne!(preview, original);
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            picker_pointer(&mut s, 1, phase, PointerKind::Mouse, [hover.surface_position.x, hover.surface_position.y]);
        }
        s.frame(13, 13).unwrap();
        assert_eq!(s.state.display_colors(), &preview);
        assert_eq!(s.state.colors, artwork);
        assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Paint);

        // Leaving a mask while a sample is in flight must not recolor artwork.
        invoke(&mut s, CommandId::Eyedropper);
        s.cursor_input(Some(hover));
        s.frame(14, 14).unwrap();
        invoke(&mut s, CommandId::ReturnToArtwork);
        picker_reply(&mut s, [1., 0., 0., 1.]);
        assert_eq!(s.state.colors, artwork);
        assert_eq!(s.selection_masks.colors, preview);
        assert!(s.state.color_picker.preview.is_none());
        assert!(s.color_picker_overlay().is_none());
        assert_eq!(s.renderer_mut().dabs, 0);
    }
}

#[test]
fn color_picker_cancellation_rejects_inflight_results_and_restores_wheel() {
    for cancel in 0..5 {
        let mut s = session(Platform::Gtk);
        let original = s.state.colors.clone();
        invoke(&mut s, CommandId::Eyedropper);
        let hover = event(&s, 1, PenPhase::Hover, 0.);
        s.cursor_input(Some(hover));
        s.frame(1, 1).unwrap();
        match cancel {
            0 => {
                invoke(&mut s, CommandId::Eyedropper);
            }
            1 => {
                key(&mut s, "Escape", true, false, false);
            }
            2 => {
                s.input(UiInput::Blur).unwrap();
            }
            3 => {
                invoke(&mut s, CommandId::Move);
            }
            _ => {
                picker_pointer(
                    &mut s,
                    2,
                    ContactPhase::Down,
                    PointerKind::Touch,
                    [200., 200.],
                );
            }
        }
        picker_reply(&mut s, [1., 0., 0., 1.]);
        assert_eq!(s.state.colors, original);
        assert_eq!(s.state.layer_tools.tool, if cancel == 3 { LayerCanvasTool::Move } else { LayerCanvasTool::Paint });
        assert!(s.state.color_picker.preview.is_none());
        assert!(s.color_picker_overlay().is_none());
    }
}

#[test]
fn color_picker_touch_tracks_one_contact_toggles_source_and_commits_on_lift() {
    let mut s = session(Platform::Gtk);
    let original = s.state.colors.clone();
    let camera = s.state.camera.clone();
    picker_pointer(&mut s, 8, ContactPhase::Down, PointerKind::Touch, [250., 300.]);
    picker_hold_frame(&mut s);
    let ring = s.color_picker_overlay().unwrap();
    assert_eq!(ring.center, [250., 233.]);
    assert_eq!(ring.sample, [250., 300.]);
    assert_eq!(s.state.color_picker.sample_point, Some(ring.sample));
    assert_eq!(s.state.color_picker.loupe_point, Some(ring.center));
    assert!(!ring.layer);
    picker_pointer(
        &mut s,
        8,
        ContactPhase::Move,
        PointerKind::Touch,
        [300., 350.],
    );
    picker_pointer(
        &mut s,
        9,
        ContactPhase::Down,
        PointerKind::Touch,
        [800., 600.],
    );
    assert!(s.state.color_picker.layer);
    assert_eq!(s.color_picker_overlay().unwrap().sample, [300., 350.]);
    assert_eq!(s.color_picker_overlay().unwrap().center, [300., 283.]);
    assert!(s.color_picker_overlay().unwrap().layer);
    picker_pointer(
        &mut s,
        9,
        ContactPhase::Move,
        PointerKind::Touch,
        [700., 500.],
    );
    picker_pointer(
        &mut s,
        9,
        ContactPhase::Up,
        PointerKind::Touch,
        [700., 500.],
    );
    assert_eq!(s.state.camera, camera);
    s.frame(1, 1).unwrap();
    assert!(matches!(
        s.renderer_mut().sample_requests.last().unwrap().source,
        layer_render::ColorSampleSource::Source(_)
    ));
    let aim = s
        .state
        .camera
        .input_transform()
        .map(layer_core::Point { x: 300., y: 350. });
    assert_eq!(
        s.renderer_mut().sample_requests.last().unwrap().position,
        [aim.x.floor() as u32, aim.y.floor() as u32]
    );
    picker_reply(&mut s, [0.2, 0.5, 0.1, 1.]);
    assert_eq!(s.state.colors, original);
    picker_pointer(
        &mut s,
        8,
        ContactPhase::Up,
        PointerKind::Touch,
        [300., 350.],
    );
    s.frame(12, 12).unwrap();
    assert_ne!(s.state.colors, original);
    assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Paint);
    assert!(s.eyedropper.picking.consumed.is_empty());
    assert_eq!(s.renderer_mut().dabs, 0);
}

#[test]
fn color_picker_retires_touches_that_predate_toolbar_entry() {
    for platform in Platform::ALL {
        for terminal in [ContactPhase::Up, ContactPhase::Cancel] {
            for finger_cancels in [false, true] {
                let mut s = session(platform);
                s.state.settings.finger_drawing = FingerDrawing::Off;
                let camera = s.state.camera.clone();
                picker_pointer(&mut s, 10, ContactPhase::Down, PointerKind::Touch, [200., 200.]);
                s.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Toggle }).unwrap();
                picker_pointer(&mut s, 10, terminal, PointerKind::Touch, [200., 200.]);
                if finger_cancels {
                    picker_pointer(&mut s, 11, ContactPhase::Down, PointerKind::Touch, [400., 200.]);
                    picker_pointer(&mut s, 11, ContactPhase::Up, PointerKind::Touch, [400., 200.]);
                } else {
                    s.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Toggle }).unwrap();
                }
                // Each isolated finger must remain inert; no pen press or blur
                // between them is allowed to conceal a stranded contact.
                for id in 12..15 {
                    picker_pointer(&mut s, id, ContactPhase::Down, PointerKind::Touch, [400., 200.]);
                    picker_pointer(&mut s, id, ContactPhase::Move, PointerKind::Touch, [500., 300.]);
                    picker_pointer(&mut s, id, terminal, PointerKind::Touch, [500., 300.]);
                    assert_eq!(s.state.camera, camera, "{platform:?}/{terminal:?}");
                }
                // New, genuinely simultaneous contacts still navigate.
                picker_pointer(&mut s, 20, ContactPhase::Down, PointerKind::Touch, [200., 200.]);
                picker_pointer(&mut s, 21, ContactPhase::Down, PointerKind::Touch, [400., 200.]);
                picker_pointer(&mut s, 21, ContactPhase::Move, PointerKind::Touch, [500., 300.]);
                assert_ne!(s.state.camera.zoom, camera.zoom);
                assert_ne!(s.state.camera.rotation, camera.rotation);
            }
        }
    }
}

#[test]
fn color_picker_touch_samples_the_contact_under_an_edge_clamped_loupe() {
    for (contact, center) in [([990., 500.], [929., 433.]), ([30., 400.], [71., 333.]), ([500., 60.], [500., 71.])] {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SetZoom { zoom: 4. }).unwrap();
        picker_pointer(&mut s, 8, ContactPhase::Down, PointerKind::Touch, contact);
        picker_hold_frame(&mut s);
        let ring = s.color_picker_overlay().unwrap();
        assert_eq!((ring.center, ring.sample), (center, contact));
        assert_eq!((s.state.color_picker.sample_point, s.state.color_picker.loupe_point), (Some(contact), Some(center)));
        for share in [0., 0.4, 1., 1.25] {
            let glass = s.color_loupe().unwrap().at(share);
            assert_eq!(([glass.center[0], glass.center[1] + glass.radius], glass.radius), ([center[0], center[1] + crate::LOUPE_RADIUS], crate::LOUPE_RADIUS * share),
                "{contact:?} {share}: the glass grows up from its lower edge, in the place its full size takes");
        }
        s.frame(1, 1).unwrap();
        let aim = s.state.camera.input_transform().map(layer_core::Point { x: contact[0], y: contact[1] });
        assert_eq!(s.renderer_mut().sample_requests.last().unwrap().position, [aim.x.floor() as u32, aim.y.floor() as u32]);
    }
}

#[test]
fn a_missing_input_clock_does_not_open_a_loupe_on_the_next_frame() {
    let mut s = session(Platform::Gtk);
    s.input(pointer_input(8, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [250., 300.], 0)).unwrap();
    assert_eq!(s.frame(10_000_000_000, 10_000_000_000).unwrap().cancel_finger, None);
    assert!(s.color_picker_overlay().is_none());
}

#[test]
fn color_picker_hold_requires_a_live_unclaimed_single_touch() {
    for interruption in ["up", "cancel", "blur", "pen", "second finger", "picker", "picker cancelled"] {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::Move);
        let previous = s.state.layer_tools.tool;
        picker_pointer(&mut s, 8, ContactPhase::Down, PointerKind::Touch, [250., 300.]);
        match interruption {
            "up" => { picker_pointer(&mut s, 8, ContactPhase::Up, PointerKind::Touch, [250., 300.]); }
            "cancel" => { picker_pointer(&mut s, 8, ContactPhase::Cancel, PointerKind::Touch, [250., 300.]); }
            "blur" => {
                picker_pointer(&mut s, 8, ContactPhase::Cancel, PointerKind::Touch, [250., 300.]);
                s.input(UiInput::Blur).unwrap();
            }
            "pen" => {
                picker_pointer(&mut s, 50, ContactPhase::Down, PointerKind::Pen, [400., 400.]);
                picker_pointer(&mut s, 50, ContactPhase::Up, PointerKind::Pen, [400., 400.]);
            }
            "second finger" => { picker_pointer(&mut s, 9, ContactPhase::Down, PointerKind::Touch, [400., 300.]); }
            _ => {
                s.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Toggle }).unwrap();
                if interruption == "picker cancelled" {
                    s.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Toggle }).unwrap();
                }
            }
        }
        let tool = s.state.layer_tools.tool;
        picker_hold_frame(&mut s);
        assert_eq!(s.state.layer_tools.tool, tool, "{interruption}");
        if interruption == "picker" {
            s.picker_position([250., 300.]);
            assert_eq!(s.color_picker_overlay().unwrap().sample, [250., 300.]);
            s.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Toggle }).unwrap();
        }
        assert_eq!(s.state.layer_tools.tool, previous, "{interruption}");
    }
}

#[test]
fn color_picker_consumed_touch_does_not_capture_another_pointer_kind() {
    for kind in [PointerKind::Mouse, PointerKind::Pen] {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::Eyedropper);
        picker_pointer(&mut s, 1, ContactPhase::Down, PointerKind::Touch, [200., 200.]);
        assert!(picker_pointer(&mut s, 1, ContactPhase::Down, kind, [400., 400.]).paint);
        assert!(!picker_pointer(&mut s, 1, ContactPhase::Up, PointerKind::Touch, [200., 200.]).paint);
        // The picker no longer owns this touch; it still cannot release the
        // pen/mouse contact with the same numeric ID in ordinary routing.
        assert!(!picker_pointer(&mut s, 1, ContactPhase::Down, PointerKind::Touch, [200., 200.]).paint);
        assert!(!picker_pointer(&mut s, 1, ContactPhase::Cancel, PointerKind::Touch, [200., 200.]).paint);
        assert!(picker_pointer(&mut s, 1, ContactPhase::Move, kind, [450., 450.]).paint);
        assert!(picker_pointer(&mut s, 1, ContactPhase::Up, kind, [450., 450.]).paint);
        assert!(s.interaction.pointer.is_none());
    }
}

#[test]
fn touch_release_cleans_up_even_when_normal_routing_is_blocked() {
    for terminal in [ContactPhase::Up, ContactPhase::Cancel] {
        for blocked in ["settings", "workspace transition", "invalid position"] {
            let mut s = session(Platform::Gtk);
            picker_pointer(&mut s, 1, ContactPhase::Down, PointerKind::Touch, [200., 200.]);
            s.state.settings_open = blocked == "settings";
            s.workspace_transition = blocked == "workspace transition";
            let reply = s.input(pointer_input(1, terminal, PointerKind::Touch, PointerButton::Primary, if blocked == "invalid position" { [f32::NAN; 2] } else { [200., 200.] }, 0));
            reply.unwrap();
            assert!(!s.touch.is_active(), "{blocked}/{terminal:?}");
            assert!(!s.touch.contacts.active(), "{blocked}/{terminal:?}");
        }
    }
}

#[test]
fn color_picker_motion_previews_without_starvation_and_press_rejects_old_readback() {
    let mut s = session(Platform::Gtk);
    let original = s.state.colors.clone();
    invoke(&mut s, CommandId::Eyedropper);
    s.picker_position([200., 200.]);
    s.frame(1, 1).unwrap();
    let first = s.renderer_mut().sample_requests[0];
    s.picker_position([300., 300.]);
    s.renderer_mut().sample_reply = Some(layer_render::ColorSample {
        request_id: first.request_id,
        rgba: [1., 0., 0., 1.],
        layer: None,
    });
    s.frame(2, 2).unwrap();
    assert!(s.state.color_picker.preview.is_some());
    assert_eq!(s.renderer_mut().sample_requests.len(), 2);
    picker_pointer(
        &mut s,
        1,
        ContactPhase::Down,
        PointerKind::Pen,
        [300., 300.],
    );
    picker_pointer(&mut s, 1, ContactPhase::Up, PointerKind::Pen, [300., 300.]);
    picker_reply(&mut s, [0., 1., 0., 1.]); // Old hover is drained, never committed.
    assert_eq!(s.state.colors, original);
    assert!(s.state.layer_tools.tool.picks_color());
    picker_reply(&mut s, [0.; 4]); // Exact acceptance point is transparent.
    assert_eq!(s.state.colors, original);
    assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Paint);
}

#[test]
fn color_picker_size_and_style_are_settings_and_navigator_stays_navigation() {
    let mut s = session(Platform::Gtk);
    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    invoke(&mut s, CommandId::Eyedropper);
    let anchor = tile_anchor(&s.state.workspace.layout, ToolbarControl::ColorPicker);
    let mut drawer = ContentDrawer::for_tile(&s.state.workspace.layout, anchor).unwrap();
    drawer.configure_picker(&s.state.workspace.layout);
    assert_eq!(drawer.columns, [vec![Panel::ToolSettings]]);
    assert_eq!(drawer.placed_column_widths(&s.layout_resolve_input(), [1200., 800.]).unwrap(), [360.]);
    assert_eq!(drawer.dismissal, DrawerDismissal::Explicit);
    s.state.customization.drawer = Some(drawer.clone());
    s.sync_surfaces();
    let closing = crate::session::surfaces::decide_canvas_mouse(s.open_surfaces());
    assert!(closing.is_empty());
    s.close_surfaces(&closing.surface_down).unwrap();
    assert_eq!(s.state.customization.drawer, Some(drawer.clone()));
    assert_eq!(
        s.state
            .tool_set
            .subtools
            .iter()
            .map(|i| i.label.as_ref())
            .collect::<Vec<_>>(),
        ["Color Picker", "Eyedropper"]
    );
    for width in crate::COLOR_SAMPLE_WIDTHS {
        s.dispatch(UiAction::SetColorSampleSize { width }).unwrap();
        assert_eq!(s.state.color_picker.sample_width, width);
    }
    s.dispatch(UiAction::ColorPicker {
        action: ColorPickerAction::Style {
            style: ColorPickerStyle::Eyedropper,
        },
    })
    .unwrap();
    s.picker_position([300., 300.]);
    assert!(s.color_picker_overlay().unwrap().classic);
    for layer in [true, false] {
        s.dispatch(UiAction::ColorPicker {
            action: ColorPickerAction::Source { layer },
        })
        .unwrap();
        assert_eq!(s.color_picker_overlay().unwrap().layer, layer);
        assert_eq!(s.state.customization.drawer, Some(drawer.clone()));
    }
    let color = s.state.colors.clone();
    s.dispatch(UiAction::Navigator {
        phase: ContactPhase::Down,
        position: [40., 40.],
        viewport: [220., 164.],
    })
    .unwrap();
    s.dispatch(UiAction::Navigator {
        phase: ContactPhase::Up,
        position: [80., 80.],
        viewport: [220., 164.],
    })
    .unwrap();
    assert_eq!(s.state.colors, color);
}

#[test]
fn standalone_picker_restores_glass_and_categories_retain_both_tools() {
    let mut s = session(Platform::Gtk);
    s.state.color_picker.style = ColorPickerStyle::Eyedropper;
    s.dispatch(ToolbarControl::ColorPicker.action().unwrap())
        .unwrap();
    assert_eq!(s.state.color_picker.style, ColorPickerStyle::Glass);
    assert!(tool_state(s.state(), ToolbarControl::ColorPicker).1);
    s.dispatch(ToolbarControl::ColorPicker.action().unwrap())
        .unwrap();
    assert!(!s.state.layer_tools.tool.picks_color());
    assert!(!tool_state(s.state(), ToolbarControl::ColorPicker).1);
    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        s.mutate_session(|m| m.workspace.layout = preset.layout(Platform::Gtk)).unwrap();
        let anchor = tile_anchor(&s.state.workspace.layout, ToolbarControl::Command { command: CommandId::Eyedropper });
        let mut drawer = ContentDrawer::for_tile(&s.state.workspace.layout, anchor).unwrap();
        drawer.configure_picker(&s.state.workspace.layout);
        assert_eq!(
            drawer.columns,
            [vec![Panel::Brushes], vec![Panel::ToolSettings]]
        );
        assert_eq!(drawer.placed_column_widths(&s.layout_resolve_input(), [1200., 800.]).unwrap(), [184., 240.]);
        assert_eq!(drawer.dismissal, DrawerDismissal::Explicit);
        assert_eq!(s.command(CommandId::Eyedropper).icon, Some("eyedropper"));
        assert_eq!(s.command(CommandId::Eyedropper).label.as_ref(), "Eyedropper");
        invoke(&mut s, CommandId::Eyedropper);
        assert_eq!(
            s.state
                .tool_set
                .subtools
                .iter()
                .map(|item| item.label.as_ref())
                .collect::<Vec<_>>(),
            ["Color Picker", "Eyedropper"]
        );
        invoke(&mut s, CommandId::Eyedropper);
    }
}

#[test]
fn picker_preview_keeps_workspace_models_retained_on_supported_hosts() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        invoke(&mut s, CommandId::Eyedropper);
        let model = s.workspace_model_revision();
        let content = s.workspace_content_revision();
        let colors = s.state.colors.clone();
        let hover = event(&s, 1, PenPhase::Hover, 0.);
        s.cursor_input(Some(hover));
        s.frame(1, 1).unwrap();
        picker_reply(&mut s, [0.2, 0.4, 0.8, 1.]);
        assert!(s.state.color_picker.preview.is_some());
        assert_eq!(s.workspace_model_revision(), model);
        assert_eq!(s.workspace_content_revision(), content);
        let reply = s.input(UiInput::CursorLeave).unwrap();
        assert_eq!(reply.change.regions, regions::COLOR_PREVIEW);
        assert!(s.state.color_picker.preview.is_none());
        assert_eq!(s.state.colors, colors);
        assert_eq!(s.workspace_model_revision(), model);
        assert!(s.state.layer_tools.tool.picks_color());
    }
}

#[test]
fn pen_button_sample_color_picks_on_canvas_release_at_release_position_and_at_most_once() {
    let pen_btn = |s: &mut UiSession<Recorder>, button, pressed, position| {
        s.input(UiInput::PenButton { button, pressed, position }).unwrap()
    };
    let linear_of = |s: &UiSession<Recorder>| {
        s.state.colors.definition().linear_in(s.engine.document().composition().color.space).unwrap()
    };
    let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3);

    let mut s = session(Platform::Gtk);
    let original = s.state.colors.clone();
    assert!(pen_btn(&mut s, PenButton::Primary, true, None).handled);
    assert!(s.state.layer_tools.tool.picks_color());
    let mut hover = event(&s, 1, PenPhase::Hover, 0.);
    hover.surface_position = layer_core::Point { x: 240., y: 260. };
    s.cursor_input(Some(hover));
    s.frame(1, 1).unwrap();
    picker_reply(&mut s, [0.1, 0.2, 0.9, 1.]);
    assert_eq!(s.state.colors, original);
    assert!(pen_btn(&mut s, PenButton::Primary, false, Some([420., 360.])).handled);
    s.frame(12, 12).unwrap();
    let aim = s.state.camera.input_transform().map(layer_core::Point { x: 420., y: 360. });
    assert_eq!(s.renderer_mut().sample_requests.last().unwrap().position, [aim.x.floor() as u32, aim.y.floor() as u32]);
    picker_reply(&mut s, [0.85, 0.2, 0.15, 1.]);
    s.frame(13, 13).unwrap();
    assert!(near(linear_of(&s), [0.85, 0.2, 0.15, 1.]));
    assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Paint);

    for tap_case in ["opaque", "transparent", "cancel", "button_lifts_first"] {
        let mut s = session(Platform::Gtk);
        let start = s.state.colors.clone();
        pen_btn(&mut s, PenButton::Primary, true, None);
        assert!(!picker_pointer(&mut s, 7, ContactPhase::Down, PointerKind::Pen, [300., 300.]).paint);
        if tap_case == "button_lifts_first" {
            pen_btn(&mut s, PenButton::Primary, false, Some([450., 350.]));
            assert!(s.state.layer_tools.tool.picks_color());
            picker_pointer(&mut s, 7, ContactPhase::Up, PointerKind::Pen, [320., 320.]);
            s.frame(12, 12).unwrap();
            let aim = s.state.camera.input_transform().map(layer_core::Point { x: 320., y: 320. });
            assert_eq!(s.renderer_mut().sample_requests.last().unwrap().position, [aim.x.floor() as u32, aim.y.floor() as u32]);
            picker_reply(&mut s, [0.2, 0.8, 0.3, 1.]);
            s.frame(13, 13).unwrap();
            assert!(near(linear_of(&s), [0.2, 0.8, 0.3, 1.]));
            assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Paint);
            continue;
        }
        let end_phase = if tap_case == "cancel" { ContactPhase::Cancel } else { ContactPhase::Up };
        picker_pointer(&mut s, 7, end_phase, PointerKind::Pen, [300., 300.]);
        s.frame(12, 12).unwrap();
        if tap_case != "cancel" {
            picker_reply(&mut s, if tap_case == "opaque" { [0.2, 0.7, 0.4, 1.] } else { [0.; 4] });
            s.frame(13, 13).unwrap();
        }
        let after_tap = s.state.colors.clone();
        if tap_case == "opaque" { assert_ne!(after_tap, start); } else { assert_eq!(after_tap, start); }
        let reqs_before = s.renderer_mut().sample_requests.len();
        pen_btn(&mut s, PenButton::Primary, false, Some([440., 360.]));
        s.frame(20, 20).unwrap();
        assert_eq!(s.renderer_mut().sample_requests.len(), reqs_before, "{tap_case}: release must not sample again");
        assert_eq!(s.state.colors, after_tap, "{tap_case}: release must not pick again");
        assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Paint);
    }

    for disqualify in ["during_stroke", "leave", "blur", "escape", "replaced", "panel", "quick_menu"] {
        let mut s = session(Platform::Gtk);
        let start = s.state.colors.clone();
        if disqualify == "during_stroke" {
            s.pen(event(&s, 1, PenPhase::Down, 1.));
            pen_btn(&mut s, PenButton::Primary, true, None);
            s.pen(event(&s, 2, PenPhase::Up, 1.));
            s.frame(4, 4).unwrap();
            assert!(s.state.layer_tools.tool.picks_color());
        } else {
            pen_btn(&mut s, PenButton::Primary, true, None);
            assert!(s.state.layer_tools.tool.picks_color());
        }
        match disqualify {
            "during_stroke" => {}
            "leave" => { s.input(UiInput::CursorLeave).unwrap(); }
            "blur" => { s.input(UiInput::Blur).unwrap(); }
            "escape" => {
                key(&mut s, "Escape", true, false, false);
                s.frame(5, 5).unwrap();
            }
            "replaced" => {
                pen_btn(&mut s, PenButton::Primary, false, None);
                pen_btn(&mut s, PenButton::Secondary, true, None);
                pen_btn(&mut s, PenButton::Secondary, false, Some([420., 360.]));
                s.frame(10, 10).unwrap();
                assert_eq!(s.state.colors, start);
                continue;
            }
            "panel" => {}
            "quick_menu" => {
                s.dispatch(UiAction::QuickMenu { action: crate::QuickMenuAction::Toggle { menu: crate::STARTER_QUICK_MENU_ID, origin: None } }).unwrap();
            }
            _ => unreachable!(),
        }
        let release_pos = if disqualify == "panel" { None } else { Some([420., 360.]) };
        pen_btn(&mut s, PenButton::Primary, false, release_pos);
        s.frame(12, 12).unwrap();
        if !s.renderer_mut().sample_requests.is_empty() && s.eyedropper.busy() {
            picker_reply(&mut s, [0.9, 0.1, 0.2, 1.]);
            s.frame(13, 13).unwrap();
        }
        assert_eq!(s.state.colors, start, "{disqualify}: disqualified press must not pick on release");
    }

    let mut kb = session(Platform::Gtk);
    let kb_start = kb.state.colors.clone();
    key(&mut kb, "Alt_L", true, false, false);
    kb.cursor_input(Some(event(&kb, 1, PenPhase::Hover, 0.)));
    kb.frame(1, 1).unwrap();
    picker_reply(&mut kb, [0.1, 0.8, 0.2, 1.]);
    key(&mut kb, "Alt_L", false, false, false);
    kb.frame(2, 2).unwrap();
    assert_eq!(kb.state.colors, kb_start, "Alt release never picks");

    let mut rmb = session(Platform::Gtk);
    let rmb_start = rmb.state.colors.clone();
    let rmb_cam = rmb.state.camera.translation;
    rmb.input(pointer_input(1, ContactPhase::Down, PointerKind::Mouse, PointerButton::Secondary, [300., 300.], 1)).unwrap();
    rmb.input(pointer_input(1, ContactPhase::Move, PointerKind::Mouse, PointerButton::Secondary, [360., 320.], 2)).unwrap();
    rmb.input(pointer_input(1, ContactPhase::Up, PointerKind::Mouse, PointerButton::Secondary, [360., 320.], 3)).unwrap();
    rmb.frame(4, 4).unwrap();
    assert_eq!(rmb.state.colors, rmb_start, "default right mouse stays pan and never picks");
    assert_ne!(rmb.state.camera.translation, rmb_cam);

    let mut rmb_csp = session(Platform::Gtk);
    let mut settings = rmb_csp.state.settings.clone();
    crate::keymaps::select(&mut settings, "clip-studio").unwrap();
    rmb_csp.apply_settings(settings).unwrap();
    let csp_start = rmb_csp.state.colors.clone();
    rmb_csp.input(pointer_input(1, ContactPhase::Down, PointerKind::Mouse, PointerButton::Secondary, [300., 300.], 1)).unwrap();
    rmb_csp.frame(1, 1).unwrap();
    picker_reply(&mut rmb_csp, [0.9, 0.5, 0.1, 1.]);
    rmb_csp.input(pointer_input(1, ContactPhase::Cancel, PointerKind::Mouse, PointerButton::Secondary, [300., 300.], 2)).unwrap();
    rmb_csp.frame(2, 2).unwrap();
    assert_eq!(rmb_csp.state.colors, csp_start, "right mouse cancel stays unchanged and picks nothing");

    let mut clone = session(Platform::Gtk);
    invoke(&mut clone, CommandId::Clone);
    crate::shortcut_page::set_pen_button(&mut clone.state.settings, Platform::Gtk, "pen.button.primary", Some(ToolCategory::Retouching), "command.CloneSourceArm").unwrap();
    let src_before = clone.engine.clone_source();
    pen_btn(&mut clone, PenButton::Primary, true, None);
    pen_btn(&mut clone, PenButton::Primary, false, Some([350., 350.]));
    clone.frame(2, 2).unwrap();
    assert_eq!(clone.engine.clone_source(), src_before, "Clone Stamp source on pen button never sets on release");

    let mut ed = session(Platform::Gtk);
    let ed_paint = ed.state.colors.clone();
    let ed_hist = ed.state.color_library.history.clone();
    let draft = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.9, 0.3, 1.]).unwrap();
    ed.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Editor { original: draft } }).unwrap();
    pen_btn(&mut ed, PenButton::Primary, true, None);
    assert!(ed.state.color_picker.editor);
    pen_btn(&mut ed, PenButton::Primary, false, Some([410., 330.]));
    ed.frame(12, 12).unwrap();
    picker_reply(&mut ed, [0.7, 0.3, 0.6, 1.]);
    ed.frame(13, 13).unwrap();
    let picked = ed.state.color_picker.picked.unwrap().linear_in(ed.engine.document().composition().color.space).unwrap();
    assert!(near(picked, [0.7, 0.3, 0.6, 1.]), "Edit Color picker receives pen-button release pick");
    assert_eq!(ed.state.colors, ed_paint);
    assert_eq!(ed.state.color_library.history, ed_hist);

    let mut qm = session(Platform::Gtk);
    let artwork = qm.state.colors.clone();
    invoke(&mut qm, CommandId::SelectAll);
    invoke(&mut qm, CommandId::QuickMask);
    qm.dispatch(UiAction::SetColor { rgba: [0., 1., 0., 1.] }).unwrap();
    let mask_before = qm.state.display_colors().clone();
    pen_btn(&mut qm, PenButton::Primary, true, None);
    pen_btn(&mut qm, PenButton::Primary, false, Some([410., 330.]));
    qm.frame(12, 12).unwrap();
    picker_reply(&mut qm, [0.25, 0.45, 0.85, 1.]);
    qm.frame(13, 13).unwrap();
    assert_ne!(qm.state.display_colors(), &mask_before);
    assert_eq!(qm.state.colors, artwork);
}

#[test]
fn stroke_started_during_delayed_picker_readback_paints_in_order_with_picked_or_fallback_color() {
    let pen_stroke_step = |s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, pos: [f32; 2], time_ns: u64| {
        let cp = match phase {
            PenPhase::Down => ContactPhase::Down,
            PenPhase::Move => ContactPhase::Move,
            PenPhase::Up => ContactPhase::Up,
            PenPhase::Cancel => ContactPhase::Cancel,
            PenPhase::Hover => unreachable!(),
        };
        let reply = s.input(pointer_input(7, cp, PointerKind::Pen, PointerButton::Primary, pos, time_ns)).unwrap();
        assert!(reply.paint, "stroke during finishing readback must not be swallowed ({phase:?})");
        let mut ev = event(s, seq, phase, 0.8);
        ev.device_id = 7;
        ev.surface_position = layer_core::Point { x: pos[0], y: pos[1] };
        ev.timestamp_ns = time_ns;
        s.pen(ev);
    };

    for via_pen_button in [true, false] {
        for lifted_before_reply in [true, false] {
            let mut s = session(Platform::Gtk);
            s.frame(1, 1).unwrap();
            let picked_linear = [0.85_f32, 0.15, 0.25, 1.];
            if via_pen_button {
                s.input(UiInput::PenButton { button: PenButton::Primary, pressed: true, position: None }).unwrap();
                s.input(UiInput::PenButton { button: PenButton::Primary, pressed: false, position: Some([300., 300.]) }).unwrap();
            } else {
                invoke(&mut s, CommandId::Eyedropper);
                assert!(!picker_pointer(&mut s, 7, ContactPhase::Down, PointerKind::Pen, [300., 300.]).paint);
                picker_pointer(&mut s, 7, ContactPhase::Up, PointerKind::Pen, [300., 300.]);
            }
            s.frame(10_000_000, 10_000_000).unwrap();
            assert!(s.eyedropper.picking.finishing && s.eyedropper.busy());

            pen_stroke_step(&mut s, 1, PenPhase::Down, [200., 220.], 15_000_000);
            pen_stroke_step(&mut s, 2, PenPhase::Move, [320., 220.], 20_000_000);
            if lifted_before_reply {
                pen_stroke_step(&mut s, 3, PenPhase::Move, [440., 220.], 25_000_000);
                pen_stroke_step(&mut s, 4, PenPhase::Up, [560., 220.], 30_000_000);
            }
            s.frame(35_000_000, 35_000_000).unwrap();
            assert_eq!(s.renderer_mut().dabs, 0, "stroke waits until sample returns");

            picker_reply(&mut s, picked_linear);
            if !lifted_before_reply {
                pen_stroke_step(&mut s, 3, PenPhase::Move, [440., 220.], 45_000_000);
                pen_stroke_step(&mut s, 4, PenPhase::Up, [560., 220.], 50_000_000);
            }
            s.frame(60_000_000, 60_000_000).unwrap();
            s.frame(70_000_000, 70_000_000).unwrap();

            assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Paint);
            assert!(s.renderer_mut().dabs > 0, "via_pen_button={via_pen_button} lifted={lifted_before_reply}: held stroke must paint");
            let painted_rgb = s.renderer_mut().recorded_dabs[0].color_rgba_linear;
            assert!(painted_rgb[..3].iter().zip(&picked_linear[..3]).all(|(a, b)| (a - b).abs() < 1e-3),
                "via_pen_button={via_pen_button} lifted={lifted_before_reply}: painted with picked color {painted_rgb:?}");
            let xs: Vec<f32> = s.renderer_mut().recorded_dabs.iter().map(|d| d.center.x).collect();
            assert!(xs.windows(2).all(|w| w[0] <= w[1] + 1e-3), "dabs advance in order from Down to Up");
            assert!(xs.last().unwrap() - xs.first().unwrap() > 100., "full stroke from Down through Up painted");
        }
    }

    for outcome in ["transparent", "outside", "failed", "canceled"] {
        let mut s = session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        let old_linear = s.state.colors.definition().linear_in(s.engine.document().composition().color.space).unwrap();
        let release_pos = if outcome == "outside" { [-50., -50.] } else { [300., 300.] };
        s.input(UiInput::PenButton { button: PenButton::Primary, pressed: true, position: None }).unwrap();
        s.input(UiInput::PenButton { button: PenButton::Primary, pressed: false, position: Some(release_pos) }).unwrap();
        if outcome != "outside" {
            s.frame(10_000_000, 10_000_000).unwrap();
            assert!(s.eyedropper.picking.finishing && s.eyedropper.busy());
        }
        pen_stroke_step(&mut s, 1, PenPhase::Down, [200., 260.], 15_000_000);
        pen_stroke_step(&mut s, 2, PenPhase::Move, [360., 260.], 20_000_000);
        pen_stroke_step(&mut s, 3, PenPhase::Up, [520., 260.], 25_000_000);
        match outcome {
            "transparent" => picker_reply(&mut s, [0.; 4]),
            "outside" => { s.frame(30_000_000, 30_000_000).unwrap(); }
            "failed" => {
                s.renderer_mut().sample_error = Some("sample failed");
                s.frame(30_000_000, 30_000_000).unwrap();
            }
            "canceled" => {
                key(&mut s, "Escape", true, false, false);
            }
            _ => unreachable!(),
        }
        s.frame(40_000_000, 40_000_000).unwrap();
        s.frame(50_000_000, 50_000_000).unwrap();
        assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Paint, "{outcome}: tool restored");
        assert!(s.renderer_mut().dabs > 0, "{outcome}: held stroke still paints");
        let painted = s.renderer_mut().recorded_dabs[0].color_rgba_linear;
        assert!(painted[..3].iter().zip(&old_linear[..3]).all(|(a, b)| (a - b).abs() < 1e-3),
            "{outcome}: paints with old color ({painted:?} vs {old_linear:?})");
        let xs: Vec<f32> = s.renderer_mut().recorded_dabs.iter().map(|d| d.center.x).collect();
        assert!(xs.windows(2).all(|w| w[0] <= w[1] + 1e-3) && xs.last().unwrap() - xs.first().unwrap() > 100.,
            "{outcome}: full stroke kept in order");
    }

    let mut held = session(Platform::Gtk);
    held.frame(1, 1).unwrap();
    held.input(UiInput::PenButton { button: PenButton::Primary, pressed: true, position: None }).unwrap();
    assert!(!picker_pointer(&mut held, 7, ContactPhase::Down, PointerKind::Pen, [300., 300.]).paint,
        "stroke started while button is still held stays a picking tap");
    picker_pointer(&mut held, 7, ContactPhase::Up, PointerKind::Pen, [300., 300.]);
    held.frame(10_000_000, 10_000_000).unwrap();
    assert!(held.eyedropper.picking.finishing);
    assert!(!picker_pointer(&mut held, 7, ContactPhase::Down, PointerKind::Pen, [340., 300.]).paint,
        "another tip down while button is still held during readback stays consumed, not a paint stroke");
    assert_eq!(held.renderer_mut().dabs, 0);
}
