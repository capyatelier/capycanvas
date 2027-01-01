use crate::session::filter_handles::{
    EffectSpatialFrame, FilterHandleKind, gradient_axis, gradient_base_length, gradient_endpoints_ref,
};
use layer_core::authored::{Affine64, EffectSpatialReference, OccurrenceContent};
use layer_core::{Affine, EffectValue, Point};

fn sketch_handle_session() -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1280., 800.], [1280, 800]).unwrap();
    s.dispatch(UiAction::RestoreWorkspace {
        workspace: Box::new(WorkspaceState {
            layout: WorkspacePreset::Painter.layout(Platform::Gtk),
            ..Default::default()
        }),
    })
    .unwrap();
    s
}

fn try_filter_in(s: &mut UiSession<Recorder>, id: &str) {
    s.dispatch(UiAction::Effect {
        action: EffectAction::TryFilter { effect: id.into() },
    })
    .unwrap();
}

fn trial_number(s: &UiSession<Recorder>, key: &str) -> f32 {
    let trial = s.filter_trial.as_ref().expect("active filter trial");
    let app = trial.draft();
    let idx = app.program.parameters.iter().position(|p| p.key.as_ref() == key).expect("param");
    match app.values[idx] {
        EffectValue::Number(v) => v,
        ref other => panic!("expected numeric {key}, got {other:?}"),
    }
}

fn set_trial_param(s: &mut UiSession<Recorder>, key: &str, value: EffectValue) {
    let layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
    s.dispatch(UiAction::Effect {
        action: EffectAction::Set { layer, key: key.into(), value },
    })
    .unwrap();
}

fn doc_to_surface(s: &UiSession<Recorder>, doc: [f64; 2]) -> [f32; 2] {
    let view = Affine(s.state.camera.view().document_to_surface);
    let p = view.map(Point { x: doc[0] as f32, y: doc[1] as f32 });
    [p.x, p.y]
}

fn handle_surface(s: &UiSession<Recorder>, kind: FilterHandleKind) -> [f32; 2] {
    let overlay = s.filter_handle_overlay().expect("handle overlay");
    let h = overlay.handles.iter().find(|h| h.kind == kind).expect("handle kind");
    doc_to_surface(s, h.document)
}

pub(super) fn drag_pointer(
    s: &mut UiSession<Recorder>,
    id: u64,
    kind: PointerKind,
    from: [f32; 2],
    to: [f32; 2],
    end: ContactPhase,
) -> (InputReply, InputReply, InputReply) {
    let down = s.input(UiInput::Pointer {
        id, kind, phase: ContactPhase::Down, position: from, button: PointerButton::Primary, time_ns: 10,
    }).unwrap();
    let mv = s.input(UiInput::Pointer {
        id, kind, phase: ContactPhase::Move, position: to, button: PointerButton::Primary, time_ns: 20,
    }).unwrap();
    let finish = s.input(UiInput::Pointer {
        id, kind, phase: end, position: to, button: PointerButton::Primary, time_ns: 30,
    }).unwrap();
    (down, mv, finish)
}

fn wgsl_gradient_t(extent: [f64; 2], p: [f64; 2], style: u32, cx: f64, cy: f64, angle: f64, scale: f64) -> f64 {
    let delta = [p[0] - extent[0] * cx / 100., p[1] - extent[1] * cy / 100.];
    let axis = gradient_axis(angle);
    let len = gradient_base_length(extent, axis, style) * (scale / 100.);
    let relative = if style == 0 {
        [delta[0] + axis[0] * len * 0.5, delta[1] + axis[1] * len * 0.5]
    } else {
        delta
    };
    let span = [axis[0] * len, axis[1] * len];
    let len_sq = span[0] * span[0] + span[1] * span[1];
    if style == 1 {
        if len_sq <= 0. { 0. } else { (relative[0].hypot(relative[1]) / len).clamp(0., 1.) }
    } else {
        let proj = if len_sq <= 0. { 0. } else { (relative[0] * span[0] + relative[1] * span[1]) / len_sq };
        if style == 2 { proj.abs().clamp(0., 1.) } else { proj.clamp(0., 1.) }
    }
}

#[test]
fn m51_spatial_frame_round_trips_camera_transforms_group_offsets_and_cropped_frames() {
    let mut s = sketch_handle_session();
    s.set_viewport([1280., 800.], [2560, 1600]).unwrap();
    s.state.camera.zoom = 1.75;
    s.state.camera.translation = [140., -65.];
    s.state.camera.rotation = 0.4;
    s.sync_camera();

    let group_doc = s.engine.document().clone();
    let paint = group_doc.working.occurrence.unwrap();
    let group_stack = layer_core::authored::RecordChange::insert(
        &group_doc.artwork.stacks,
        layer_core::authored::Stack { entries: vec![paint] },
    );
    let mut group_occ = layer_core::Occurrence::new(OccurrenceContent::Stack(group_stack.handle), "Offset group");
    group_occ.offset = [120, -80];
    let group_rec = layer_core::authored::RecordChange::insert(&group_doc.artwork.occurrences, group_occ);
    let root_stack_h = group_doc.composition().result;
    let mut root_stack = group_doc.artwork.stacks.get(root_stack_h).unwrap().clone();
    let pos = root_stack.entries.iter().position(|&h| h == paint).unwrap();
    root_stack.entries[pos] = group_rec.handle;
    let stack_edit = layer_core::authored::RecordChange::replace(&group_doc.artwork.stacks, root_stack_h, Some(root_stack)).unwrap();
    s.layer_edit(layer_core::Edit::Batch(vec![
        layer_core::Edit::Stack(group_stack),
        layer_core::Edit::Occurrence(group_rec),
        layer_core::Edit::Stack(stack_edit),
    ]))
    .unwrap();
    assert_eq!(s.engine.document().scene().layer_origin(Some(paint)), [120, -80]);

    try_filter_in(&mut s, "vignette");
    let extent = s.engine.document().composition().size.map(f64::from);
    let overlay = s.filter_handle_overlay().expect("vignette handle");
    assert_eq!(overlay.handles.len(), 1);
    assert!(
        (overlay.handles[0].document[0] - extent[0] * 0.5).abs() < 1e-3
            && (overlay.handles[0].document[1] - extent[1] * 0.5).abs() < 1e-3,
        "group offset must not shift composition-space effect handle: {:?}",
        overlay.handles[0].document
    );

    let rebased_scene = s.filter_trial.as_ref().unwrap().candidate.scene().with_offset64([35., -20.]);
    let rebased = EffectSpatialFrame::from_scene(rebased_scene, s.filter_trial.as_ref().unwrap().draft()).unwrap();
    let doc_pt = rebased.ref_to_document([100., 200.]);
    assert!((doc_pt[0] - 135.).abs() < 1e-9 && (doc_pt[1] - 180.).abs() < 1e-9);
    let back = rebased.document_to_ref(doc_pt);
    assert!((back[0] - 100.).abs() < 1e-9 && (back[1] - 200.).abs() < 1e-9);

    let transforms = [
        ("rotated_90", Affine64([0., 1., -1., 0., extent[1], 0.]), extent),
        ("flipped_x", Affine64([-1., 0., 0., 1., extent[0], 0.]), extent),
        ("flipped_y", Affine64([1., 0., 0., -1., 0., extent[1]]), extent),
        ("resized_2x", Affine64([2., 0., 0., 2., 0., 0.]), [extent[0] * 0.5, extent[1] * 0.5]),
        ("cropped_frame", Affine64([1., 0., 0., 1., -64., -48.]), [extent[0] + 128., extent[1] + 96.]),
    ];
    for (name, mapping, ref_extent) in transforms {
        let mut app = s.filter_trial.as_ref().unwrap().draft().clone();
        app.spatial = Some(EffectSpatialReference { mapping, extent: ref_extent });
        s.patch_filter_trial_candidate(app, &[]).unwrap();
        let before = handle_surface(&s, FilterHandleKind::Center);
        let target_ref = [ref_extent[0] * 0.25, ref_extent[1] * 0.75];
        let target_doc = mapping.map(target_ref);
        let target_surf = doc_to_surface(&s, target_doc);
        let _ = drag_pointer(&mut s, 1, PointerKind::Mouse, before, target_surf, ContactPhase::Up);
        assert!(
            (trial_number(&s, "center_x") - 25.).abs() < 0.2
                && (trial_number(&s, "center_y") - 75.).abs() < 0.2,
            "{name}: dragged handle landed at ({}, {})",
            trial_number(&s, "center_x"),
            trial_number(&s, "center_y")
        );
    }
}

#[test]
fn m51_mouse_pen_and_touch_capture_cancel_blur_withdraw_and_miss_behavior() {
    let mut s = sketch_handle_session();
    try_filter_in(&mut s, "swirl");
    let initial_cx = trial_number(&s, "center_x");
    let initial_cy = trial_number(&s, "center_y");

    for (idx, kind) in [PointerKind::Mouse, PointerKind::Pen, PointerKind::Touch].into_iter().enumerate() {
        let start = handle_surface(&s, FilterHandleKind::Center);
        let grabbed = [start[0] + 4., start[1] - 3.];
        assert!(s.filter_handle_hit(kind, grabbed).is_some(), "{kind:?}: inside hit radius");
        if kind == PointerKind::Touch {
            assert!(s.object_touch_hit(grabbed), "touch on handle reports object_touch_hit");
        }
        let target = [grabbed[0] + 50., grabbed[1] + 30.];
        let (down, mv, up) = drag_pointer(&mut s, 10 + idx as u64, kind, grabbed, target, ContactPhase::Up);
        assert!(down.handled && !down.paint && mv.handled && up.handled, "{kind:?}: captured without painting");
        assert!((trial_number(&s, "center_x") - initial_cx).abs() > 1., "{kind:?}: moved center_x");
        set_trial_param(&mut s, "center_x", EffectValue::Number(initial_cx));
        set_trial_param(&mut s, "center_y", EffectValue::Number(initial_cy));
    }

    let start = handle_surface(&s, FilterHandleKind::Center);
    let moved = [start[0] + 60., start[1] + 40.];
    let _ = drag_pointer(&mut s, 21, PointerKind::Mouse, start, moved, ContactPhase::Cancel);
    assert_eq!(trial_number(&s, "center_x"), initial_cx, "Cancel restores center_x");
    assert_eq!(trial_number(&s, "center_y"), initial_cy, "Cancel restores center_y");
    assert!(s.has_filter_trial() && !s.filter_handle_dragging());

    let _ = s.input(UiInput::Pointer {
        id: 22, kind: PointerKind::Pen, phase: ContactPhase::Down, position: start, button: PointerButton::Primary, time_ns: 1,
    }).unwrap();
    let _ = s.input(UiInput::Pointer {
        id: 22, kind: PointerKind::Pen, phase: ContactPhase::Move, position: moved, button: PointerButton::Primary, time_ns: 2,
    }).unwrap();
    assert!((trial_number(&s, "center_x") - initial_cx).abs() > 1.);
    let _ = s.input(UiInput::Pointer {
        id: 99, kind: PointerKind::Mouse, phase: ContactPhase::Down, position: [start[0] - 80., start[1]], button: PointerButton::Primary, time_ns: 3,
    }).unwrap();
    assert!(s.filter_handle_dragging(), "second pointer does not steal capture");
    let _ = s.input(UiInput::Blur).unwrap();
    assert_eq!(trial_number(&s, "center_x"), initial_cx, "Blur restores center_x");
    assert_eq!(trial_number(&s, "center_y"), initial_cy, "Blur restores center_y");
    assert!(s.has_filter_trial() && !s.filter_handle_dragging());

    let _ = s.input(UiInput::Pointer {
        id: 23, kind: PointerKind::Touch, phase: ContactPhase::Down, position: start, button: PointerButton::Primary, time_ns: 10,
    }).unwrap();
    let _ = s.input(UiInput::Pointer {
        id: 23, kind: PointerKind::Touch, phase: ContactPhase::Move, position: moved, button: PointerButton::Primary, time_ns: 20,
    }).unwrap();
    assert!((trial_number(&s, "center_x") - initial_cx).abs() > 1.);
    let _ = s.input(UiInput::Pointer {
        id: 24, kind: PointerKind::Pen, phase: ContactPhase::Down, position: [10., 10.], button: PointerButton::Primary, time_ns: 25,
    }).unwrap();
    let _ = s.input(UiInput::Pointer {
        id: 24, kind: PointerKind::Pen, phase: ContactPhase::Up, position: [10., 10.], button: PointerButton::Primary, time_ns: 30,
    }).unwrap();
    assert_eq!(trial_number(&s, "center_x"), initial_cx, "withdraw_finger restores center_x");
    assert_eq!(trial_number(&s, "center_y"), initial_cy, "withdraw_finger restores center_y");
    assert!(s.has_filter_trial() && !s.filter_handle_dragging());

    let miss = [10., 10.];
    assert!(s.filter_handle_hit(PointerKind::Mouse, miss).is_none());
    assert!(!s.object_touch_hit(miss), "missed touch falls through to camera navigation");
    let rev_before = s.engine.document().revision;
    let pan_before = s.state.camera.translation;
    let _ = s.input(UiInput::Pointer {
        id: 30, kind: PointerKind::Mouse, phase: ContactPhase::Down, position: miss, button: PointerButton::Pan, time_ns: 40,
    }).unwrap();
    let _ = s.input(UiInput::Pointer {
        id: 30, kind: PointerKind::Mouse, phase: ContactPhase::Move, position: [miss[0] + 40., miss[1] + 20.], button: PointerButton::Pan, time_ns: 50,
    }).unwrap();
    let _ = s.input(UiInput::Pointer {
        id: 30, kind: PointerKind::Mouse, phase: ContactPhase::Up, position: [miss[0] + 40., miss[1] + 20.], button: PointerButton::Pan, time_ns: 60,
    }).unwrap();
    assert_ne!(s.state.camera.translation, pan_before, "middle-button camera pan stays active during trial");
    assert_eq!(s.engine.document().revision, rev_before);
    assert!(s.has_filter_trial());
}

#[test]
fn m52_center_filters_gradient_shapes_coincident_ends_pinned_bar_and_lifecycle() {
    let mut s = sketch_handle_session();
    let extent = s.engine.document().composition().size.map(f64::from);

    for pid in ["vignette", "kaleidoscope", "swirl", "ripple"] {
        try_filter_in(&mut s, pid);
        let mut segments = Vec::new();
        s.append_layer_overlay(&mut segments);
        assert_eq!(segments.iter().filter(|seg| seg.marker == 5.).count(), 1, "{pid}: one center sight");
        let start = handle_surface(&s, FilterHandleKind::Center);
        let far = doc_to_surface(&s, [extent[0] * 2.5, -extent[1]]);
        let _ = drag_pointer(&mut s, 1, PointerKind::Mouse, start, far, ContactPhase::Up);
        assert_eq!(trial_number(&s, "center_x"), 100., "{pid}: clamps center_x to 100");
        assert_eq!(trial_number(&s, "center_y"), 0., "{pid}: clamps center_y to 0");
    }

    try_filter_in(&mut s, "gradient_fill");
    let mut bar_entries: Vec<_> = s.state.settings_bar.as_ref().unwrap().entries.iter()
        .map(|e| (e.id.clone(), e.visible || matches!(e.id.as_str(), "angle" | "scale" | "center_x")))
        .collect();
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings {
            key: s.state.settings_bar.as_ref().unwrap().key.as_ref().unwrap().to_string(),
            entries: bar_entries.drain(..).map(|(id, visible)| BarEntry { id, visible }).collect(),
        },
    })
    .unwrap();

    let bar_num = |s: &UiSession<Recorder>, key: &str| -> f32 {
        s.state.settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
            ToolOption::Property { control, .. } if control.key == key => match control.value {
                EffectValue::Number(v) => Some(v),
                _ => None,
            },
            _ => None,
        }).expect("pinned bar readout")
    };

    for (style_idx, style_name, expected_handles) in [(0u32, "linear", 3usize), (1, "radial", 2), (2, "reflected", 2)] {
        set_trial_param(&mut s, "style", EffectValue::Choice(style_idx));
        set_trial_param(&mut s, "center_x", EffectValue::Number(50.));
        set_trial_param(&mut s, "center_y", EffectValue::Number(50.));
        set_trial_param(&mut s, "angle", EffectValue::Number(30.));
        set_trial_param(&mut s, "scale", EffectValue::Number(60.));
        let overlay = s.filter_handle_overlay().expect("gradient overlay");
        assert_eq!(overlay.handles.len(), expected_handles, "{style_name}: handle count");
        let mut segments = Vec::new();
        s.append_layer_overlay(&mut segments);
        assert_eq!(segments.iter().filter(|seg| seg.marker == 1.).count(), 1, "{style_name}: axis line");
        assert_eq!(segments.iter().filter(|seg| seg.marker == 5.).count(), 1, "{style_name}: center sight");

        let end_before = handle_surface(&s, FilterHandleKind::GradientEnd);
        let new_end_ref = [extent[0] * 0.8, extent[1] * 0.25];
        let new_end_surf = doc_to_surface(&s, new_end_ref);
        let _ = s.input(UiInput::Pointer {
            id: 40 + u64::from(style_idx), kind: PointerKind::Mouse, phase: ContactPhase::Down,
            position: end_before, button: PointerButton::Primary, time_ns: 10,
        }).unwrap();
        let _ = s.input(UiInput::Pointer {
            id: 40 + u64::from(style_idx), kind: PointerKind::Mouse, phase: ContactPhase::Move,
            position: new_end_surf, button: PointerButton::Primary, time_ns: 20,
        }).unwrap();
        assert!(
            (bar_num(&s, "angle") - trial_number(&s, "angle")).abs() < 1e-3
                && (bar_num(&s, "scale") - trial_number(&s, "scale")).abs() < 1e-3,
            "{style_name}: pinned bar readouts update live mid-drag"
        );
        let _ = s.input(UiInput::Pointer {
            id: 40 + u64::from(style_idx), kind: PointerKind::Mouse, phase: ContactPhase::Up,
            position: new_end_surf, button: PointerButton::Primary, time_ns: 30,
        }).unwrap();

        if style_idx == 0 {
            let start_surf = handle_surface(&s, FilterHandleKind::GradientStart);
            let moved_start = doc_to_surface(&s, [extent[0] * 0.2, extent[1] * 0.75]);
            let end_ref_before = s.filter_handle_overlay().unwrap().handles.iter()
                .find(|h| h.kind == FilterHandleKind::GradientEnd).unwrap().reference;
            let _ = drag_pointer(&mut s, 45, PointerKind::Mouse, start_surf, moved_start, ContactPhase::Up);
            let end_ref_after = s.filter_handle_overlay().unwrap().handles.iter()
                .find(|h| h.kind == FilterHandleKind::GradientEnd).unwrap().reference;
            assert!(
                (end_ref_after[0] - end_ref_before[0]).abs() < 1. && (end_ref_after[1] - end_ref_before[1]).abs() < 1.,
                "linear Start drag fixes End: {end_ref_before:?} -> {end_ref_after:?}"
            );
        }

        let (cx, cy, ang, sc) = (
            f64::from(trial_number(&s, "center_x")),
            f64::from(trial_number(&s, "center_y")),
            f64::from(trial_number(&s, "angle")),
            f64::from(trial_number(&s, "scale")),
        );
        let (start_ref, end_ref, _) = gradient_endpoints_ref(extent, style_idx, [cx, cy], ang, sc);
        let t0 = wgsl_gradient_t(extent, start_ref, style_idx, cx, cy, ang, sc);
        let t1 = wgsl_gradient_t(extent, end_ref, style_idx, cx, cy, ang, sc);
        assert!(t0.abs() < 1e-4 && (t1 - 1.).abs() < 1e-4, "{style_name}: shader t parity t0={t0} t1={t1}");
        if style_idx != 0 {
            assert!((cx - 50.).abs() < 1e-3 && (cy - 50.).abs() < 1e-3, "{style_name}: End drag keeps center fixed");
        }

        let center_before = handle_surface(&s, FilterHandleKind::Center);
        let shifted_center = doc_to_surface(&s, [extent[0] * 0.4, extent[1] * 0.6]);
        let _ = drag_pointer(&mut s, 50 + u64::from(style_idx), PointerKind::Mouse, center_before, shifted_center, ContactPhase::Up);
        assert!((f64::from(trial_number(&s, "angle")) - ang).abs() < 1e-3, "{style_name}: Center drag keeps angle");
        assert!((f64::from(trial_number(&s, "scale")) - sc).abs() < 1e-3, "{style_name}: Center drag keeps scale");
        assert!((trial_number(&s, "center_x") - 40.).abs() < 0.2 && (trial_number(&s, "center_y") - 60.).abs() < 0.2);

        let anchor_kind = if style_idx == 0 { FilterHandleKind::GradientStart } else { FilterHandleKind::Center };
        let anchor_surf = handle_surface(&s, anchor_kind);
        let end_surf = handle_surface(&s, FilterHandleKind::GradientEnd);
        let prev_angle = trial_number(&s, "angle");
        let _ = drag_pointer(&mut s, 60 + u64::from(style_idx), PointerKind::Mouse, end_surf, anchor_surf, ContactPhase::Up);
        assert!(
            (trial_number(&s, "angle") - prev_angle).abs() < 1e-3,
            "{style_name}: coincident ends preserve prior angle {prev_angle}, got {}",
            trial_number(&s, "angle")
        );
        assert_eq!(trial_number(&s, "scale"), 10., "{style_name}: coincident ends clamp scale to min");
    }

    let doc_before = s.engine.document().clone();
    let _ = s.discard_trial();
    assert_eq!(s.engine.document().revision, doc_before.revision, "discard leaves document untouched");
    assert_eq!(s.engine.document().artwork, doc_before.artwork);

    try_filter_in(&mut s, "gradient_fill");
    let start = handle_surface(&s, FilterHandleKind::Center);
    let moved = doc_to_surface(&s, [extent[0] * 0.3, extent[1] * 0.7]);
    let _ = drag_pointer(&mut s, 70, PointerKind::Mouse, start, moved, ContactPhase::Up);
    let handle_after_drag = handle_surface(&s, FilterHandleKind::Center);
    set_trial_param(&mut s, "center_x", EffectValue::Number(70.));
    let handle_after_exact = handle_surface(&s, FilterHandleKind::Center);
    assert!(
        (handle_after_exact[0] - handle_after_drag[0]).abs() > 10.,
        "exact center_x field moves canvas handle"
    );
    let serial = s.filter_trial.as_ref().unwrap().serial;
    s.dispatch(UiAction::Effect { action: EffectAction::ApplyTrial { serial } }).unwrap();
    assert!(!s.has_filter_trial());
    assert_eq!(s.engine.document().revision, doc_before.revision + 1, "apply commits in one undo step");
    assert!(s.engine.document().scene().order().iter().any(|&h| {
        s.engine.document().scene().effect(h).is_some_and(|e| {
            e.program.id.as_ref() == "gradient_fill" && e.value("center_x") == Some(&EffectValue::Number(70.))
        })
    }));
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    assert_eq!(s.engine.document().scene().order(), doc_before.scene().order(), "one undo restores pre-trial scene");
    assert!(!s.engine.document().scene().order().iter().any(|&h| {
        s.engine.document().scene().effect(h).is_some_and(|e| e.program.id.as_ref() == "gradient_fill")
    }));

    let mut paint_ws = session(Platform::Gtk);
    paint_ws.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "vignette".into() } }).unwrap();
    assert!(paint_ws.filter_handle_overlay().is_none(), "Paint workspace stays unchanged with no trial handles");
}

#[test]
fn m52_gradient_tool_uses_shared_overlay_keeps_raster_undo_masks_and_independent_stops() {
    let mut s = sketch_handle_session();
    s.dispatch(UiAction::Layer {
        action: LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } },
    }).unwrap();
    let stops_before = s.layer_interaction.gradient.definition.clone();
    let doc_before = s.engine.document().revision;
    let effects_before = s.engine.document().scene().order().iter()
        .filter(|&&h| s.engine.document().scene().effect(h).is_some()).count();

    let p0 = doc_to_surface(&s, [120., 140.]);
    let p1 = doc_to_surface(&s, [420., 280.]);
    let pen = |s: &UiSession<Recorder>, phase, pos: [f32; 2], seq| layer_engine::PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: seq * 10_000_000,
        view_revision: s.state.camera.revision,
        surface_position: Point { x: pos[0], y: pos[1] },
        pressure: 1.,
        tilt_radians: [0.; 2],
        twist_radians: 0.,
        distance: 0.,
        phase,
        tool: layer_engine::ToolKind::Pen,
        flags: layer_engine::SampleFlags::PRIMARY,
    };
    let e = pen(&s, layer_engine::PenPhase::Down, p0, 1);
    s.pen(e);
    let e = pen(&s, layer_engine::PenPhase::Move, p1, 2);
    s.pen(e);
    let mut segments = Vec::new();
    s.append_layer_overlay(&mut segments);
    assert_eq!(segments.iter().filter(|seg| seg.marker == 1.).count(), 1, "gradient tool draws solid axis");
    assert_eq!(segments.iter().filter(|seg| seg.marker == 2.).count(), 2, "linear gradient tool draws 2 square ends");
    assert_eq!(segments.iter().filter(|seg| seg.marker == 0.).count(), 0, "gradient tool no longer draws dashed line");

    let e = pen(&s, layer_engine::PenPhase::Up, p1, 3);
    s.pen(e);
    s.frame(50_000_000, 50_000_000).unwrap();
    assert!(!s.engine.raster_backing_pending());
    assert_eq!(s.engine.document().revision, doc_before + 1, "raster gradient commits one undo step");
    let effects_after = s.engine.document().scene().order().iter()
        .filter(|&&h| s.engine.document().scene().effect(h).is_some()).count();
    assert_eq!(effects_after, effects_before, "raster gradient never creates an effect row");
    assert_eq!(s.layer_interaction.gradient.definition, stops_before, "strip stops remain independent of drag");

    s.dispatch(UiAction::Layer {
        action: LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Radial } },
    }).unwrap();
    let e = pen(&s, layer_engine::PenPhase::Down, p0, 4);
    s.pen(e);
    let e = pen(&s, layer_engine::PenPhase::Move, p1, 5);
    s.pen(e);
    segments.clear();
    s.append_layer_overlay(&mut segments);
    assert_eq!(segments.iter().filter(|seg| seg.marker == 5.).count(), 1, "radial gradient tool shows center sight");
    assert_eq!(segments.iter().filter(|seg| seg.marker == 2.).count(), 1, "radial gradient tool shows end square");
    let e = pen(&s, layer_engine::PenPhase::Cancel, p1, 6);
    s.pen(e);

    s.dispatch(UiAction::Invoke { command: CommandId::QuickMask }).unwrap();
    assert!(s.selection_masks.target().is_some());
    assert!(!s.painted_selections.busy());
    let e = pen(&s, layer_engine::PenPhase::Down, p0, 7);
    s.pen(e);
    let e = pen(&s, layer_engine::PenPhase::Move, p1, 8);
    s.pen(e);
    let e = pen(&s, layer_engine::PenPhase::Up, p1, 9);
    s.pen(e);
    assert!(s.painted_selections.busy(), "gradient tool queues mask gradient on Quick Mask");
}

#[test]
fn escape_during_handle_drag_cancels_only_the_drag_while_filters_list_stays_open() {
    let mut s = sketch_handle_session();
    let adj_id = s.state.workspace.layout.header.entries().find(|entry| {
        entry.item == HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Adjustments } }
    }).unwrap().id;
    s.dispatch(UiAction::MeasureHeader {
        height: 60.,
        items: vec![HeaderItemBounds { id: adj_id, bounds: Bounds { x: 80., y: 0., width: 40., height: 60. } }], menu: None,
    }).unwrap();
    s.dispatch(UiAction::ActivateHeaderItem { id: adj_id }).unwrap();
    assert_eq!(s.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));

    try_filter_in(&mut s, "vignette");
    assert_eq!(s.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));
    let extent = s.engine.document().composition().size.map(f64::from);
    let before_cx = trial_number(&s, "center_x");
    let before_cy = trial_number(&s, "center_y");
    let before_values = s.filter_trial.as_ref().unwrap().draft().values.clone();

    for (index, kind) in [PointerKind::Mouse, PointerKind::Pen, PointerKind::Touch].into_iter().enumerate() {
        let id = 80 + index as u64;
        let start = handle_surface(&s, FilterHandleKind::Center);
        let moved = doc_to_surface(&s, [extent[0] * 0.25, extent[1] * 0.75]);
        let after_esc = doc_to_surface(&s, [extent[0] * 0.8, extent[1] * 0.2]);
        let down = s.input(UiInput::Pointer {
            id, kind, phase: ContactPhase::Down, position: start, button: PointerButton::Primary, time_ns: 10,
        }).unwrap();
        let mv = s.input(UiInput::Pointer {
            id, kind, phase: ContactPhase::Move, position: moved, button: PointerButton::Primary, time_ns: 20,
        }).unwrap();
        assert!(down.handled && mv.handled && s.filter_handle_dragging(), "{kind:?}: drag active");
        assert_ne!(trial_number(&s, "center_x"), before_cx, "{kind:?}: drag moved center_x");

        let esc = key(&mut s, "Escape", true, false, false);
        assert!(esc.handled, "{kind:?}: Escape handled");
        assert!(!s.filter_handle_dragging(), "{kind:?}: Escape ends handle drag");
        assert_eq!(
            s.state.customization.drawer.as_ref().and_then(|d| d.picker),
            Some(DrawerPicker::Filters),
            "{kind:?}: Escape during handle drag keeps Filters list open"
        );
        assert!(s.has_filter_trial(), "{kind:?}: Escape during handle drag keeps filter trial");
        assert_eq!(trial_number(&s, "center_x"), before_cx, "{kind:?}: center_x restored");
        assert_eq!(trial_number(&s, "center_y"), before_cy, "{kind:?}: center_y restored");
        let trial = s.filter_trial.as_ref().unwrap();
        assert_eq!(trial.draft().values, before_values, "{kind:?}: candidate draft restored");
        assert_eq!(
            trial.candidate.scene().effect(trial.plan.occurrence).unwrap().values,
            before_values.as_slice(),
            "{kind:?}: candidate scene restored"
        );

        let pan_before = s.state.camera.translation;
        let _ = s.input(UiInput::Pointer {
            id, kind, phase: ContactPhase::Move, position: after_esc, button: PointerButton::Primary, time_ns: 30,
        }).unwrap();
        let _ = s.input(UiInput::Pointer {
            id, kind, phase: ContactPhase::Up, position: after_esc, button: PointerButton::Primary, time_ns: 40,
        }).unwrap();
        assert_eq!(trial_number(&s, "center_x"), before_cx, "{kind:?}: post-Escape Move/Up keep center_x");
        assert_eq!(trial_number(&s, "center_y"), before_cy, "{kind:?}: post-Escape Move/Up keep center_y");
        assert_eq!(s.state.camera.translation, pan_before, "{kind:?}: post-Escape Move/Up do not move camera");
        assert_eq!(s.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));
        assert!(s.has_filter_trial());
    }
}
