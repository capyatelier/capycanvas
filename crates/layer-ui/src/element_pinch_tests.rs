fn pinch_pair(
    s: &mut UiSession<Recorder>,
    ids: [u64; 2],
    from: [[f32; 2]; 2],
    steps: &[([[f32; 2]; 2], u64)],
    start_ms: u64,
    lift_ms: u64,
) {
    finger_sample(s, ids[0], ContactPhase::Down, from[0], start_ms);
    finger_sample(s, ids[1], ContactPhase::Down, from[1], start_ms + 20);
    let mut last = from;
    for &(next, ms) in steps {
        finger_sample(s, ids[0], ContactPhase::Move, next[0], ms);
        finger_sample(s, ids[1], ContactPhase::Move, next[1], ms + 5);
        finger_frames(s, ms + 8);
        last = next;
    }
    finger_sample(s, ids[0], ContactPhase::Up, last[0], lift_ms);
    finger_sample(s, ids[1], ContactPhase::Up, last[1], lift_ms + 10);
    finger_frames(s, lift_ms + 15);
}

fn quad_dims(quad: [Point; 4]) -> (f32, f32, [f32; 2], f32) {
    let w = (quad[1].x - quad[0].x).hypot(quad[1].y - quad[0].y);
    let h = (quad[3].x - quad[0].x).hypot(quad[3].y - quad[0].y);
    let center = [
        (quad[0].x + quad[1].x + quad[2].x + quad[3].x) * 0.25,
        (quad[0].y + quad[1].y + quad[2].y + quad[3].y) * 0.25,
    ];
    let angle = (quad[1].y - quad[0].y).atan2(quad[1].x - quad[0].x);
    (w, h, center, angle)
}

fn rotate_pair(pair: [[f32; 2]; 2], scale: f32, angle: f32, shift: [f32; 2]) -> [[f32; 2]; 2] {
    let mid = [(pair[0][0] + pair[1][0]) * 0.5, (pair[0][1] + pair[1][1]) * 0.5];
    let (sin, cos) = angle.sin_cos();
    pair.map(|p| {
        let (dx, dy) = (p[0] - mid[0], p[1] - mid[1]);
        [
            mid[0] + shift[0] + (dx * cos - dy * sin) * scale,
            mid[1] + shift[1] + (dx * sin + dy * cos) * scale,
        ]
    })
}

fn box_inside_pair(s: &UiSession<Recorder>) -> [[f32; 2]; 2] {
    let (a, b) = box_surface_pair(s, s.transform_document_bounds().unwrap(), 0);
    [a, b]
}

fn filled_rect_selection_session(rect: [f32; 4]) -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    let selection = rectangle(rect);
    s.fill_selection(selection.clone()).unwrap();
    s.layer_edit(canvas_bar_selection_edit(s.engine.document(), Some(selection))).unwrap();
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    s.frame(1, 1).unwrap();
    s
}

#[test]
fn pinch_scale_distort_and_outline_apply_even_similarity_and_one_step() {
    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    if s.command(CommandId::TransformUniform).selected {
        invoke(&mut s, CommandId::TransformUniform);
    }
    assert!(!s.command(CommandId::TransformUniform).selected);
    let quad0 = s.operation.quad();
    let (w0, h0, c0, _) = quad_dims(quad0);
    let cam0 = s.state.camera.view();
    let pair0 = box_inside_pair(&s);

    let slight = rotate_pair(pair0, 1.5, 2.5_f32.to_radians(), [0., 0.]);
    pinch_pair(&mut s, [10, 11], pair0, &[(slight, 160)], 100, 220);
    let (w1, h1, _, a1) = quad_dims(s.operation.quad());
    assert!((w1 / w0 - 1.5).abs() < 0.03 && (h1 / h0 - 1.5).abs() < 0.03, "even scale with Keep proportions off: ({w1}/{w0}, {h1}/{h0})");
    assert!(a1.abs() < 1e-4, "twist inside 3 deg catch stays 0, got {a1}");
    assert_eq!(s.state.camera.view(), cam0);
    assert!(s.command(CommandId::Undo).enabled);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), quad0);
    assert!(s.command(CommandId::Redo).enabled);

    let pair_id = box_inside_pair(&s);
    let moved_id = rotate_pair(pair_id, 1.25, 0., [30., 20.]);
    pinch_pair(&mut s, [12, 13], pair_id, &[(moved_id, 360), (pair_id, 400)], 300, 440);
    assert_eq!(s.operation.quad(), quad0);
    assert!(s.command(CommandId::Redo).enabled, "identity round trip preserves redo");

    let pair_turn = box_inside_pair(&s);
    let target = rotate_pair(pair_turn, 2.0, 25_f32.to_radians(), [40., -20.]);
    pinch_pair(&mut s, [14, 15], pair_turn, &[(target, 560)], 500, 620);
    let (w2, h2, c2, a2) = quad_dims(s.operation.quad());
    assert!((w2 / w0 - 2.0).abs() < 0.04 && (h2 / h0 - 2.0).abs() < 0.04, "2x even scale: ({w2}/{w0}, {h2}/{h0})");
    assert!((a2 - 25_f32.to_radians()).abs() < 0.03, "twist past 10 deg catches smoothly: {a2}");
    assert!((c2[0] - c0[0]).hypot(c2[1] - c0[1]) > 15., "box translated with midpoint");
    assert_eq!(s.state.camera.view(), cam0);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), quad0);
    invoke(&mut s, CommandId::Redo);
    assert!((quad_dims(s.operation.quad()).0 - w2).abs() < 0.05);

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::TransformDistort);
    let q = s.operation.quad();
    drag_to(&mut s, q[1], Point { x: q[1].x - 30., y: q[1].y + 18. });
    let trap0 = s.operation.quad();
    let top0 = (trap0[1].x - trap0[0].x).hypot(trap0[1].y - trap0[0].y);
    let bot0 = (trap0[2].x - trap0[3].x).hypot(trap0[2].y - trap0[3].y);
    let persp0 = s.command(CommandId::TransformPerspective).selected;
    let cam_d = s.state.camera.view();
    let dp0 = box_inside_pair(&s);
    pinch_pair(&mut s, [20, 21], dp0, &[(rotate_pair(dp0, 1.4, 20_f32.to_radians(), [15., 10.]), 180)], 100, 240);
    let trap1 = s.operation.quad();
    let top1 = (trap1[1].x - trap1[0].x).hypot(trap1[1].y - trap1[0].y);
    let bot1 = (trap1[2].x - trap1[3].x).hypot(trap1[2].y - trap1[3].y);
    assert!(((top1 / bot1) - (top0 / bot0)).abs() < 0.01, "distort trapezoid ratio preserved");
    assert!((top1 / top0 - 1.4).abs() < 0.03);
    assert_eq!(s.command(CommandId::TransformPerspective).selected, persp0);
    assert_eq!(s.state.camera.view(), cam_d);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), trap0);

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::TransformWarp);
    let n5 = s.operation.mesh().unwrap().node(5).unwrap();
    drag_to(&mut s, n5, Point { x: n5.x + 25., y: n5.y - 15. });
    let mesh0 = s.operation.mesh().unwrap();
    invoke(&mut s, CommandId::TransformFree);
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    let pivot_start = s.operation.pivot();
    drag_to(&mut s, pivot_start, Point { x: pivot_start.x + 30., y: pivot_start.y + 10. });
    let pivot0 = s.operation.pivot();
    let quad_f0 = s.operation.quad();
    let fp0 = box_inside_pair(&s);
    pinch_pair(&mut s, [30, 31], fp0, &[(rotate_pair(fp0, 1.5, 18_f32.to_radians(), [20., 15.]), 180)], 100, 240);
    assert_eq!(s.operation.mesh().unwrap(), mesh0, "existing warp mesh stays intact");
    assert_ne!(s.operation.quad(), quad_f0);
    assert_ne!(s.operation.pivot(), pivot0, "custom pivot rides with pinched box");
    let quad_f1 = s.operation.quad();
    let cross0 = (quad_f0[1].x - quad_f0[0].x) * (quad_f0[3].y - quad_f0[0].y) - (quad_f0[1].y - quad_f0[0].y) * (quad_f0[3].x - quad_f0[0].x);
    let cross1 = (quad_f1[1].x - quad_f1[0].x) * (quad_f1[3].y - quad_f1[0].y) - (quad_f1[1].y - quad_f1[0].y) * (quad_f1[3].x - quad_f1[0].x);
    assert!(cross0.signum() == cross1.signum(), "flipped handedness stays intact");

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::TransformSelectionOutline);
    let oq0 = s.operation.quad();
    let ocam0 = s.state.camera.view();
    let op0 = box_inside_pair(&s);
    pinch_pair(&mut s, [40, 41], op0, &[(rotate_pair(op0, 1.6, 22_f32.to_radians(), [20., -10.]), 180)], 100, 240);
    assert!((quad_dims(s.operation.quad()).0 / quad_dims(oq0).0 - 1.6).abs() < 0.04);
    assert_eq!(s.state.camera.view(), ocam0);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), oq0);

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::TransformWarp);
    let wmesh0 = s.operation.mesh().unwrap();
    let wcam0 = s.state.camera.view();
    let wp0 = box_inside_pair(&s);
    pinch_pair(&mut s, [50, 51], wp0, &[(rotate_pair(wp0, 1.5, 15_f32.to_radians(), [40., 30.]), 180)], 100, 240);
    assert_eq!(s.operation.mesh().unwrap(), wmesh0, "Warp does not element-pinch");
    assert_ne!(s.state.camera.view(), wcam0, "Warp moves canvas");
}

#[test]
fn pinch_respects_zoom_rotation_mirror_dpi_and_view_locks() {
    let mut s = filled_selection_session();
    s.set_viewport([800., 500.], [1600, 1000]).unwrap();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    s.dispatch(UiAction::SetZoom { zoom: 2.0 }).unwrap();
    s.dispatch(UiAction::SetRotation { rotation: 30_f32.to_radians() }).unwrap();
    invoke(&mut s, CommandId::FlipHorizontal);
    s.dispatch(UiAction::SetZoomLocked { locked: true }).unwrap();
    s.dispatch(UiAction::SetRotationLocked { locked: true }).unwrap();
    s.state.settings.rotate_with_two_fingers = false;

    invoke(&mut s, CommandId::ScaleRotate);
    let quad0 = s.operation.quad();
    let (w0, _, _, a0) = quad_dims(quad0);
    let cam0 = s.state.camera.view();
    let hull0 = s.transform_hull().unwrap();
    let dpi = s.surface_scale();
    let p0 = [(hull0[0][0] * 0.7 + hull0[2][0] * 0.3) * dpi, (hull0[0][1] * 0.7 + hull0[2][1] * 0.3) * dpi];
    let p1 = [(hull0[0][0] * 0.3 + hull0[2][0] * 0.7) * dpi, (hull0[0][1] * 0.3 + hull0[2][1] * 0.7) * dpi];
    let target = rotate_pair([p0, p1], 1.5, 25_f32.to_radians(), [30., -20.]);
    pinch_pair(&mut s, [10, 11], [p0, p1], &[(target, 180)], 100, 240);
    let (w1, _, _, a1) = quad_dims(s.operation.quad());
    assert!((w1 / w0 - 1.5).abs() < 0.04, "scale under zoom+rot+mirror+dpi+locks: {w1}/{w0}");
    let da = (a1 - a0 + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    assert!((da + 25_f32.to_radians()).abs() < 0.04, "mirrored view reverses document twist sign: {da}");
    assert_eq!(s.state.camera.view(), cam0);

    let mut s = filled_rect_selection_session([120., 120., 280., 260.]);
    invoke(&mut s, CommandId::ScaleRotate);
    if !s.command(CommandId::TransformSnapping).selected {
        invoke(&mut s, CommandId::TransformSnapping);
    }
    finger_frames(&mut s, 50);
    let b0 = s.transform_document_bounds().unwrap();
    let canvas_mid_x = s.engine.document().composition().size[0] as f32 * 0.5;
    let dx_doc = canvas_mid_x - (b0[0] + b0[2]) * 0.5;
    let sp_a = surface_at(&s, [f64::from(b0[0] + 40.), f64::from(b0[1] + 40.)]);
    let sp_b = surface_at(&s, [f64::from(b0[2] - 40.), f64::from(b0[3] - 40.)]);
    let sp_mid0 = surface_at(&s, [f64::from((b0[0] + b0[2]) * 0.5), f64::from((b0[1] + b0[3]) * 0.5)]);
    let sp_mid1 = surface_at(&s, [f64::from((b0[0] + b0[2]) * 0.5 + dx_doc - 2.), f64::from((b0[1] + b0[3]) * 0.5)]);
    let shift = [sp_mid1.x - sp_mid0.x, sp_mid1.y - sp_mid0.y];
    let p0 = [[sp_a.x, sp_a.y], [sp_b.x, sp_b.y]];
    let near_center = [[sp_a.x + shift[0], sp_a.y + shift[1]], [sp_b.x + shift[0], sp_b.y + shift[1]]];
    let past_center = [[near_center[0][0] + 60., near_center[0][1]], [near_center[1][0] + 60., near_center[1][1]]];
    finger_sample(&mut s, 20, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 21, ContactPhase::Down, p0[1], 120);
    finger_sample(&mut s, 20, ContactPhase::Move, near_center[0], 150);
    finger_sample(&mut s, 21, ContactPhase::Move, near_center[1], 155);
    finger_frames(&mut s, 160);
    let mut guides = Vec::new();
    s.append_transform_overlay(&mut guides);
    let b_snapped = s.transform_document_bounds().unwrap();
    let snapped_mid_x = (b_snapped[0] + b_snapped[2]) * 0.5;
    assert!((snapped_mid_x - canvas_mid_x).abs() < 0.5, "pinch snapped to canvas center: {snapped_mid_x} vs {canvas_mid_x}");
    assert!(!guides.is_empty(), "snap guide segments shown during pinch");
    finger_sample(&mut s, 20, ContactPhase::Move, past_center[0], 200);
    finger_sample(&mut s, 21, ContactPhase::Move, past_center[1], 205);
    finger_frames(&mut s, 210);
    let b_after = s.transform_document_bounds().unwrap();
    let expected_mid_x = s.state.camera.input_transform().map(Point { x: sp_mid1.x + 60., y: sp_mid1.y }).x;
    assert!(((b_after[0] + b_after[2]) * 0.5 - expected_mid_x).abs() < 1.0, "snapping does not feed back into accumulator");
    finger_sample(&mut s, 20, ContactPhase::Up, past_center[0], 240);
    finger_sample(&mut s, 21, ContactPhase::Up, past_center[1], 250);
    finger_frames(&mut s, 255);
}

#[test]
fn pinch_small_box_sweeps_short_axes_without_widening_tapered_quad() {
    let tiny = [[100., 100.], [120., 100.], [120., 120.], [100., 120.]];
    assert!(element_pinch::box_contains_logical(tiny, [55., 110.], 120.));
    assert!(element_pinch::box_contains_logical(tiny, [165., 110.], 120.));
    assert!(!element_pinch::box_contains_logical(tiny, [45., 110.], 120.));

    let strip = [[100., 100.], [300., 100.], [300., 120.], [100., 120.]];
    assert!(element_pinch::box_contains_logical(strip, [200., 55.], 120.));
    assert!(!element_pinch::box_contains_logical(strip, [95., 110.], 120.));

    let tapered = [[185., 100.], [215., 100.], [320., 120.], [80., 120.]];
    assert!(element_pinch::box_contains_logical(tapered, [200., 55.], 120.), "short vertical axis lengthened to 120");
    assert!(element_pinch::box_contains_logical(tapered, [165., 55.], 120.), "short-axis parallelogram covers 120 along narrow end");
    assert!(!element_pinch::box_contains_logical(tapered, [100., 55.], 120.), "outside parallelogram rejected");
    let tall_tapered = [[185., 100.], [215., 100.], [320., 260.], [80., 260.]];
    assert!(!element_pinch::box_contains_logical(tall_tapered, [120., 110.], 120.), "axes >= 120 use exact quad");

    let mut s = filled_rect_selection_session([200., 200., 220., 220.]);
    invoke(&mut s, CommandId::ScaleRotate);
    let quad0 = s.operation.quad();
    let cam0 = s.state.camera.view();
    let mid = surface_at(&s, [210., 210.]);
    let blank_a = [mid.x - 42., mid.y];
    let blank_b = [mid.x + 42., mid.y];
    finger_sample(&mut s, 10, ContactPhase::Down, blank_a, 100);
    finger_sample(&mut s, 10, ContactPhase::Move, [blank_a[0] - 12., blank_a[1]], 130);
    finger_sample(&mut s, 11, ContactPhase::Down, blank_b, 160);
    finger_sample(&mut s, 10, ContactPhase::Move, [blank_a[0] - 40., blank_a[1]], 200);
    finger_sample(&mut s, 11, ContactPhase::Move, [blank_b[0] + 40., blank_b[1]], 205);
    finger_frames(&mut s, 210);
    finger_sample(&mut s, 10, ContactPhase::Up, [blank_a[0] - 40., blank_a[1]], 240);
    finger_sample(&mut s, 11, ContactPhase::Up, [blank_b[0] + 40., blank_b[1]], 250);
    finger_frames(&mut s, 255);
    assert!(quad_dims(s.operation.quad()).0 > quad_dims(quad0).0 * 1.4, "tiny box pinches from blank space inside 120 pt swept zone");
    assert_eq!(s.state.camera.view(), cam0, "provisional camera motion restored");

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let p0 = box_inside_pair(&s);
    let mid = [(p0[0][0] + p0[1][0]) * 0.5, (p0[0][1] + p0[1][1]) * 0.5];
    let tiny_sep = [[mid[0] - 0.05, mid[1]], [mid[0] + 0.05, mid[1]]];
    let bounce = [[mid[0] - 0.20, mid[1]], [mid[0] + 0.20, mid[1]]];
    finger_sample(&mut s, 20, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 21, ContactPhase::Down, p0[1], 120);
    finger_sample(&mut s, 20, ContactPhase::Move, tiny_sep[0], 150);
    finger_sample(&mut s, 21, ContactPhase::Move, tiny_sep[1], 155);
    finger_frames(&mut s, 160);
    let w_min = quad_dims(s.operation.quad()).0;
    assert!(w_min.is_finite() && w_min > 0.);
    finger_sample(&mut s, 20, ContactPhase::Move, bounce[0], 190);
    finger_sample(&mut s, 21, ContactPhase::Move, bounce[1], 195);
    finger_frames(&mut s, 200);
    let w_after = quad_dims(s.operation.quad()).0;
    assert!(w_after > w_min * 2.5, "reversing after clamp responds immediately without stored overshoot: {w_after} vs {w_min}");
    finger_sample(&mut s, 20, ContactPhase::Up, bounce[0], 230);
    finger_sample(&mut s, 21, ContactPhase::Up, bounce[1], 240);
    finger_frames(&mut s, 245);

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let b = s.transform_document_bounds().unwrap();
    s.state.camera.center_on([(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5]);
    s.dispatch(UiAction::SetZoom { zoom: 12.0 }).unwrap();
    let quad0 = s.operation.quad();
    let cam0 = s.state.camera.view();
    let p_big = [[600., 500.], [1000., 500.]];
    pinch_pair(&mut s, [30, 31], p_big, &[(rotate_pair(p_big, 0.6, 0., [0., 0.]), 180)], 100, 240);
    assert!(quad_dims(s.operation.quad()).0 < quad_dims(quad0).0 * 0.7, "box larger than viewport still pinches");
    assert_eq!(s.state.camera.view(), cam0);
}

#[test]
fn pinch_offscreen_handles_and_finger_mode_permissions() {
    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let b = s.transform_document_bounds().unwrap();
    let right_margin = 90. / s.state.camera.zoom;
    s.state.camera.center_on([b[2] - right_margin + 800. / s.state.camera.zoom, (b[1] + b[3]) * 0.5]);
    let right_in = surface_at(&s, [f64::from(b[2] - 25.), f64::from((b[1] + b[3]) * 0.5)]);
    assert!(right_in.x > 60.);
    let quad0 = s.operation.quad();
    let cam0 = s.state.camera.view();
    let pair = [[right_in.x - 35., right_in.y - 10.], [right_in.x - 5., right_in.y + 10.]];
    pinch_pair(&mut s, [10, 11], pair, &[(rotate_pair(pair, 1.4, 0., [20., 0.]), 180)], 100, 240);
    assert!(quad_dims(s.operation.quad()).0 > quad_dims(quad0).0 * 1.25, "partially off-screen box still pinches");
    assert_eq!(s.state.camera.view(), cam0);

    for (device, mode, expects_pinch) in [
        (DeviceClass::Desktop, FingerDrawing::Off, false),
        (DeviceClass::Desktop, FingerDrawing::MoveCanvas, false),
        (DeviceClass::Desktop, FingerDrawing::Auto, true),
        (DeviceClass::Tablet, FingerDrawing::Auto, true),
        (DeviceClass::Desktop, FingerDrawing::On, true),
        (DeviceClass::Desktop, FingerDrawing::Object, true),
        (DeviceClass::Desktop, FingerDrawing::Eraser, true),
        (DeviceClass::Desktop, FingerDrawing::Lasso, true),
        (DeviceClass::Desktop, FingerDrawing::Blend, true),
    ] {
        let mut s = filled_selection_session();
        s.set_device_class(device);
        s.state.settings.finger_drawing = mode;
        invoke(&mut s, CommandId::ScaleRotate);
        let quad0 = s.operation.quad();
        let cam0 = s.state.camera.view();
        let pair = box_inside_pair(&s);
        pinch_pair(&mut s, [20, 21], pair, &[(rotate_pair(pair, 1.5, 15_f32.to_radians(), [25., 15.]), 180)], 100, 240);
        assert_eq!(s.operation.quad() != quad0, expects_pinch, "{device:?}/{mode:?}: box");
        assert_eq!(s.state.camera.view() != cam0, !expects_pinch, "{device:?}/{mode:?}: camera");
    }

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::Move);
    let cam0 = s.state.camera.view();
    let cp0 = s.engine.checkpoint();
    let p_a = surface_at(&s, [180., 220.]);
    let p_b = surface_at(&s, [240., 220.]);
    let pair = [[p_a.x, p_a.y], [p_b.x, p_b.y]];
    pinch_pair(&mut s, [30, 31], pair, &[(rotate_pair(pair, 1.5, 15_f32.to_radians(), [30., 20.]), 180)], 100, 240);
    assert!(!s.operation.active(), "plain Move on paint layer never promotes to Transform");
    assert_eq!(s.engine.checkpoint(), cp0);
    assert_ne!(s.state.camera.view(), cam0);
}

#[test]
fn pinch_body_drag_join_handoff_and_queued_tail() {
    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let quad0 = s.operation.quad();
    let cam0 = s.state.camera.view();
    let (grab, _) = box_surface_pair(&s, s.transform_document_bounds().unwrap(), 0);
    let dragged = [grab[0] + 120., grab[1] + 50.];
    finger_sample(&mut s, 1, ContactPhase::Down, grab, 100);
    finger_sample(&mut s, 1, ContactPhase::Move, dragged, 300);
    finger_frames(&mut s, 305);
    let quad_mid = s.operation.quad();
    assert_ne!(quad_mid, quad0);
    let (_, join_in) = box_surface_pair(&s, s.transform_document_bounds().unwrap(), 0);
    finger_sample(&mut s, 2, ContactPhase::Down, join_in, 950);
    assert_eq!(s.operation.quad(), quad_mid, "joining after 500ms does not jump");
    let target = rotate_pair([dragged, join_in], 1.5, 20_f32.to_radians(), [20., 10.]);
    finger_sample(&mut s, 1, ContactPhase::Move, target[0], 980);
    finger_sample(&mut s, 2, ContactPhase::Move, target[1], 985);
    finger_frames(&mut s, 990);
    finger_sample(&mut s, 1, ContactPhase::Up, target[0], 1020);
    finger_sample(&mut s, 2, ContactPhase::Up, target[1], 1030);
    finger_frames(&mut s, 1035);
    assert!(quad_dims(s.operation.quad()).0 > quad_dims(quad0).0 * 1.4);
    assert_eq!(s.state.camera.view(), cam0);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), quad0, "joined body drag + pinch is one local step");

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let quad0 = s.operation.quad();
    let cam0 = s.state.camera.view();
    let (grab, out) = box_surface_pair(&s, s.transform_document_bounds().unwrap(), 2);
    let dragged = [grab[0] + 50., grab[1] + 25.];
    finger_sample(&mut s, 10, ContactPhase::Down, grab, 100);
    finger_sample(&mut s, 10, ContactPhase::Move, dragged, 180);
    finger_frames(&mut s, 185);
    assert_ne!(s.operation.quad(), quad0);
    finger_sample(&mut s, 11, ContactPhase::Down, out, 280);
    finger_sample(&mut s, 10, ContactPhase::Move, [dragged[0] + 40., dragged[1]], 320);
    finger_sample(&mut s, 11, ContactPhase::Move, [out[0] + 80., out[1]], 325);
    finger_sample(&mut s, 10, ContactPhase::Up, [dragged[0] + 40., dragged[1]], 360);
    finger_sample(&mut s, 11, ContactPhase::Up, [out[0] + 80., out[1]], 370);
    finger_frames(&mut s, 375);
    assert_eq!(s.operation.quad(), quad0, "outside second finger within 500ms withdraws body drag");
    assert_ne!(s.state.camera.view(), cam0);

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let quad0 = s.operation.quad();
    let cam0 = s.state.camera.view();
    let (grab, out) = box_surface_pair(&s, s.transform_document_bounds().unwrap(), 2);
    let dragged = [grab[0] + 50., grab[1] + 25.];
    finger_sample(&mut s, 20, ContactPhase::Down, grab, 100);
    finger_sample(&mut s, 20, ContactPhase::Move, dragged, 250);
    finger_frames(&mut s, 255);
    assert!(!finger_sample(&mut s, 21, ContactPhase::Down, out, 800).paint);
    let further = [dragged[0] + 35., dragged[1] + 15.];
    finger_sample(&mut s, 20, ContactPhase::Move, further, 850);
    finger_sample(&mut s, 21, ContactPhase::Move, [out[0] + 80., out[1]], 860);
    finger_sample(&mut s, 20, ContactPhase::Up, further, 900);
    finger_sample(&mut s, 21, ContactPhase::Up, [out[0] + 80., out[1]], 910);
    finger_frames(&mut s, 915);
    assert_ne!(s.operation.quad(), quad0, "outside second finger after 500ms is ignored");
    assert_eq!(s.state.camera.view(), cam0);

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let quad0 = s.operation.quad();
    let cam0 = s.state.camera.view();
    let pair = box_inside_pair(&s);
    s.renderer_mut().settling = true;
    finger_sample(&mut s, 30, ContactPhase::Down, pair[0], 100);
    assert!(s.holding_input(), "pending backing holds finger Down");
    finger_sample(&mut s, 30, ContactPhase::Move, [pair[0][0] + 25., pair[0][1]], 130);
    finger_sample(&mut s, 31, ContactPhase::Down, pair[1], 160);
    let target = rotate_pair([[pair[0][0] + 25., pair[0][1]], pair[1]], 1.5, 0., [0., 0.]);
    finger_sample(&mut s, 30, ContactPhase::Move, target[0], 190);
    finger_sample(&mut s, 31, ContactPhase::Move, target[1], 195);
    s.renderer_mut().settling = false;
    finger_frames(&mut s, 200);
    finger_sample(&mut s, 30, ContactPhase::Up, target[0], 230);
    finger_sample(&mut s, 31, ContactPhase::Up, target[1], 240);
    finger_frames(&mut s, 245);
    assert!(quad_dims(s.operation.quad()).0 > quad_dims(quad0).0 * 1.35, "queued finger tail retired before pinch");
    assert_eq!(s.state.camera.view(), cam0);
}

#[test]
fn pinch_lifecycle_quick_pinch_crossing_survivor_third_finger_and_cancel() {
    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    s.dispatch(UiAction::SetZoom { zoom: 2.0 }).unwrap();
    let quad0 = s.operation.quad();
    let cam0 = s.state.camera.view();
    let pair = box_inside_pair(&s);
    let wide = rotate_pair(pair, 1.8, 0., [0., 0.]);
    finger_sample(&mut s, 1, ContactPhase::Down, pair[0], 100);
    finger_sample(&mut s, 2, ContactPhase::Down, pair[1], 110);
    finger_sample(&mut s, 1, ContactPhase::Move, wide[0], 135);
    finger_sample(&mut s, 2, ContactPhase::Move, wide[1], 140);
    finger_sample(&mut s, 1, ContactPhase::Up, wide[0], 145);
    finger_sample(&mut s, 2, ContactPhase::Up, wide[1], 150);
    finger_frames(&mut s, 155);
    assert!(quad_dims(s.operation.quad()).0 > quad_dims(quad0).0 * 1.6, "outward quick pinch scales box");
    assert_eq!(s.state.camera.view(), cam0, "outward quick pinch never fits view");

    let q_fast = s.operation.quad();
    let p_fast = box_inside_pair(&s);
    let tight = rotate_pair(p_fast, 0.45, 0., [0., 0.]);
    finger_sample(&mut s, 3, ContactPhase::Down, p_fast[0], 300);
    finger_sample(&mut s, 4, ContactPhase::Down, p_fast[1], 310);
    finger_sample(&mut s, 3, ContactPhase::Move, tight[0], 335);
    finger_sample(&mut s, 4, ContactPhase::Move, tight[1], 340);
    finger_sample(&mut s, 3, ContactPhase::Up, tight[0], 345);
    finger_sample(&mut s, 4, ContactPhase::Up, tight[1], 350);
    finger_frames(&mut s, 355);
    assert!(quad_dims(s.operation.quad()).0 < quad_dims(q_fast).0 * 0.6, "inward quick pinch scales box down");
    assert_eq!(s.state.camera.view(), cam0, "inward quick pinch never fits view");

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let quad0 = s.operation.quad();
    let (w0, _, c0, _) = quad_dims(quad0);
    let mid = surface_at(&s, [f64::from(c0[0]), f64::from(c0[1])]);
    let p0 = [[mid.x - 10., mid.y], [mid.x + 10., mid.y]];
    let crossed_one = [mid.x + 40., mid.y];
    finger_sample(&mut s, 10, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 11, ContactPhase::Down, p0[1], 120);
    finger_sample(&mut s, 10, ContactPhase::Move, crossed_one, 180);
    finger_frames(&mut s, 185);
    let (w1, _, c1, a1) = quad_dims(s.operation.quad());
    assert!(a1.abs() < 0.05, "crossing drops >150 deg turn: {a1}");
    assert!((w1 / w0 - 1.5).abs() < 0.06, "crossing keeps positive span ratio: {w1}/{w0}");
    assert!(c1[0] > c0[0] + 10., "crossing preserves midpoint translation");
    finger_sample(&mut s, 11, ContactPhase::Move, [mid.x - 20., mid.y], 210);
    finger_frames(&mut s, 215);
    let (w2, _, _, a2) = quad_dims(s.operation.quad());
    assert!(a2.abs() < 0.05, "post-crossing widening keeps angle without flip: {a2}");
    assert!((w2 / w0 - 3.0).abs() < 0.1, "post-crossing widening telescopes cleanly: {w2}/{w0}");
    finger_sample(&mut s, 10, ContactPhase::Up, crossed_one, 240);
    finger_sample(&mut s, 11, ContactPhase::Up, [mid.x - 20., mid.y], 250);
    finger_frames(&mut s, 255);

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let quad_s0 = s.operation.quad();
    let cam0 = s.state.camera.view();
    let p0 = box_inside_pair(&s);
    let p1 = rotate_pair(p0, 1.5, 0., [0., 0.]);
    finger_sample(&mut s, 20, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 21, ContactPhase::Down, p0[1], 120);
    finger_sample(&mut s, 20, ContactPhase::Move, p1[0], 160);
    finger_sample(&mut s, 21, ContactPhase::Move, p1[1], 165);
    finger_frames(&mut s, 170);
    let frozen = s.operation.quad();
    assert_ne!(frozen, quad_s0, "initial pinch moved box before lift");
    finger_sample(&mut s, 20, ContactPhase::Up, p1[0], 200);
    let moved_survivor = [p1[1][0] + 50., p1[1][1] + 35.];
    finger_sample(&mut s, 21, ContactPhase::Move, moved_survivor, 240);
    finger_frames(&mut s, 245);
    assert_eq!(s.operation.quad(), frozen, "moving survivor freezes box");
    assert_eq!(s.state.camera.view(), cam0, "moving survivor does not pan camera");
    let ret = [p1[0][0] + 10., p1[0][1] - 10.];
    finger_sample(&mut s, 22, ContactPhase::Down, ret, 280);
    finger_frames(&mut s, 285);
    assert_eq!(s.operation.quad(), frozen, "returning finger rebases without jump");
    let p2 = rotate_pair([moved_survivor, ret], 1.4, 0., [0., 0.]);
    finger_sample(&mut s, 21, ContactPhase::Move, p2[0], 320);
    finger_sample(&mut s, 22, ContactPhase::Move, p2[1], 325);
    finger_frames(&mut s, 330);
    assert!(quad_dims(s.operation.quad()).0 > quad_dims(frozen).0 * 1.3);
    finger_sample(&mut s, 21, ContactPhase::Up, p2[0], 360);
    finger_sample(&mut s, 22, ContactPhase::Up, p2[1], 370);
    finger_frames(&mut s, 375);
    assert!(s.command(CommandId::Undo).enabled);
    assert_eq!(s.state.camera.view(), cam0);

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let quad0 = s.operation.quad();
    let p0 = box_inside_pair(&s);
    let shifted = [[p0[0][0] + 18., p0[0][1]], [p0[1][0] + 18., p0[1][1]]];
    finger_sample(&mut s, 30, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 31, ContactPhase::Down, p0[1], 120);
    finger_sample(&mut s, 30, ContactPhase::Move, shifted[0], 150);
    finger_sample(&mut s, 31, ContactPhase::Move, shifted[1], 155);
    finger_frames(&mut s, 160);
    assert_ne!(s.operation.quad(), quad0);
    finger_sample(&mut s, 32, ContactPhase::Down, [shifted[0][0], shifted[0][1] + 25.], 200);
    finger_frames(&mut s, 205);
    assert_eq!(s.operation.quad(), quad0, "early 3rd finger motion_withdrawn rolls back pinch");
    finger_sample(&mut s, 30, ContactPhase::Up, shifted[0], 240);
    finger_sample(&mut s, 31, ContactPhase::Up, shifted[1], 245);
    finger_sample(&mut s, 32, ContactPhase::Up, [shifted[0][0], shifted[0][1] + 25.], 250);
    finger_frames(&mut s, 255);
    assert_eq!(s.operation.quad(), quad0);

    for cancel_mode in [0, 1, 2, 3, 4] {
        let mut s = filled_selection_session();
        s.state.settings.finger_drawing = FingerDrawing::Object;
        invoke(&mut s, CommandId::ScaleRotate);
        let quad0 = s.operation.quad();
        let cam0 = s.state.camera.view();
        let p0 = box_inside_pair(&s);
        let p1 = rotate_pair(p0, 1.4, 15_f32.to_radians(), [15., 10.]);
        finger_sample(&mut s, 40, ContactPhase::Down, p0[0], 100);
        finger_sample(&mut s, 41, ContactPhase::Down, p0[1], 120);
        finger_sample(&mut s, 40, ContactPhase::Move, p1[0], 160);
        finger_sample(&mut s, 41, ContactPhase::Move, p1[1], 165);
        finger_frames(&mut s, 170);
        let moved_quad = s.operation.quad();
        assert_ne!(moved_quad, quad0);
        let undo_before = s.engine.undo_len();
        match cancel_mode {
            0 => {
                finger_sample(&mut s, 41, ContactPhase::Cancel, p1[1], 200);
                finger_sample(&mut s, 40, ContactPhase::Move, [p1[0][0] + 50., p1[0][1]], 220);
                finger_sample(&mut s, 40, ContactPhase::Up, [p1[0][0] + 50., p1[0][1]], 240);
            }
            1 => {
                finger_sample(&mut s, 40, ContactPhase::Up, p1[0], 200);
                finger_sample(&mut s, 41, ContactPhase::Cancel, p1[1], 220);
            }
            2 => {
                s.input(pointer_input(99, ContactPhase::Down, PointerKind::Pen, PointerButton::Primary, [10., 10.], 1_200_000_000)).unwrap();
                s.input(pointer_input(99, ContactPhase::Up, PointerKind::Pen, PointerButton::Primary, [10., 10.], 1_220_000_000)).unwrap();
                finger_sample(&mut s, 40, ContactPhase::Up, p1[0], 240);
                finger_sample(&mut s, 41, ContactPhase::Up, p1[1], 250);
            }
            3 => {
                s.input(UiInput::Blur).unwrap();
                finger_sample(&mut s, 40, ContactPhase::Up, p1[0], 240);
                finger_sample(&mut s, 41, ContactPhase::Up, p1[1], 250);
            }
            _ => {
                s.set_viewport_rotated([1000., 1600.], [1000, 1600], 1).unwrap();
                finger_sample(&mut s, 40, ContactPhase::Up, p1[0], 240);
                finger_sample(&mut s, 41, ContactPhase::Up, p1[1], 250);
            }
        }
        finger_frames(&mut s, 260);
        if cancel_mode == 2 {
            assert_eq!(s.operation.quad(), moved_quad, "pen Down commits moved element pinch at last shown pose");
            assert_eq!(s.engine.undo_len(), undo_before, "ScaleRotate transform step stays open until applied");
            assert!(s.command(CommandId::Undo).enabled);
            invoke(&mut s, CommandId::Undo);
            assert_eq!(s.operation.quad(), quad0, "one Undo reverses the pen-committed element pinch");
        } else {
            assert_eq!(s.operation.quad(), quad0, "cancel_mode={cancel_mode}: rolls back pinch");
        }
        if cancel_mode < 4 {
            assert_eq!(s.state.camera.view(), cam0, "cancel_mode={cancel_mode}: camera stays put");
        }
        let next_p = box_inside_pair(&s);
        pinch_pair(&mut s, [60, 61], next_p, &[(rotate_pair(next_p, 1.5, 0., [0., 0.]), 520)], 460, 580);
        assert!(quad_dims(s.operation.quad()).0 > quad_dims(quad0).0 * 1.35, "cancel_mode={cancel_mode}: next press works");
    }

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let quad0 = s.operation.quad();
    let p0 = box_inside_pair(&s);
    let p1 = rotate_pair(p0, 1.4, 0., [0., 0.]);
    let p2 = rotate_pair(p0, 1.7, 0., [0., 0.]);
    finger_sample(&mut s, 70, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 71, ContactPhase::Down, p0[1], 120);
    finger_sample(&mut s, 70, ContactPhase::Move, p1[0], 160);
    finger_sample(&mut s, 71, ContactPhase::Move, p1[1], 165);
    finger_frames(&mut s, 170);
    finger_sample(&mut s, 72, ContactPhase::Down, [10., 10.], 400);
    finger_sample(&mut s, 72, ContactPhase::Cancel, [10., 10.], 430);
    finger_sample(&mut s, 70, ContactPhase::Move, p2[0], 460);
    finger_sample(&mut s, 71, ContactPhase::Move, p2[1], 465);
    finger_frames(&mut s, 470);
    finger_sample(&mut s, 70, ContactPhase::Up, p2[0], 500);
    finger_sample(&mut s, 71, ContactPhase::Up, p2[1], 510);
    finger_frames(&mut s, 515);
    assert!(quad_dims(s.operation.quad()).0 > quad_dims(quad0).0 * 1.6, "cancelled non-driving palm leaves pinch running");
}

#[test]
fn pinch_apply_tool_switch_undo_tap_hold_and_escape_order_cleanly() {
    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut s, CommandId::ScaleRotate);
    let before_art = s.engine.document().artwork.clone();
    let p0 = box_inside_pair(&s);
    let p1 = rotate_pair(p0, 1.6, 20_f32.to_radians(), [25., 15.]);
    finger_sample(&mut s, 1, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 2, ContactPhase::Down, p0[1], 120);
    finger_sample(&mut s, 1, ContactPhase::Move, p1[0], 150);
    finger_sample(&mut s, 2, ContactPhase::Move, p1[1], 155);
    invoke(&mut s, CommandId::ApplyTransform);
    finger_frames(&mut s, 165);
    assert!(!s.operation.active(), "ApplyTransform commits unframed pinch and closes mode");
    let after_apply = s.engine.document().artwork.clone();
    assert_ne!(after_apply, before_art);
    let cam_after = s.state.camera.view();
    assert!(!finger_sample(&mut s, 1, ContactPhase::Move, [p1[0][0] + 60., p1[0][1]], 180).paint);
    assert!(!finger_sample(&mut s, 2, ContactPhase::Move, [p1[1][0] + 60., p1[1][1]], 185).paint);
    finger_sample(&mut s, 1, ContactPhase::Up, [p1[0][0] + 60., p1[0][1]], 200);
    finger_sample(&mut s, 2, ContactPhase::Up, [p1[1][0] + 60., p1[1][1]], 210);
    finger_frames(&mut s, 215);
    assert_eq!(s.engine.document().artwork, after_apply, "retired touches do not paint after ApplyTransform");
    assert_eq!(s.state.camera.view(), cam_after, "retired touches do not move camera after ApplyTransform");

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let before_art = s.engine.document().artwork.clone();
    let p0 = box_inside_pair(&s);
    let p1 = rotate_pair(p0, 1.5, 0., [30., 20.]);
    finger_sample(&mut s, 10, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 11, ContactPhase::Down, p0[1], 120);
    finger_sample(&mut s, 10, ContactPhase::Move, p1[0], 150);
    finger_sample(&mut s, 11, ContactPhase::Move, p1[1], 155);
    finger_frames(&mut s, 160);
    invoke(&mut s, CommandId::Pen);
    assert!(!s.operation.active(), "tool switch commits pinch and applies transform");
    assert_ne!(s.engine.document().artwork, before_art);
    finger_sample(&mut s, 10, ContactPhase::Up, p1[0], 200);
    finger_sample(&mut s, 11, ContactPhase::Up, p1[1], 210);
    finger_frames(&mut s, 215);

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let quad0 = s.operation.quad();
    let p0 = box_inside_pair(&s);
    pinch_pair(&mut s, [20, 21], p0, &[(rotate_pair(p0, 1.4, 0., [0., 0.]), 160)], 100, 210);
    let quad1 = s.operation.quad();
    assert_ne!(quad1, quad0);
    let p1 = box_inside_pair(&s);
    let p2 = rotate_pair(p1, 1.5, 20_f32.to_radians(), [20., 10.]);
    finger_sample(&mut s, 22, ContactPhase::Down, p1[0], 300);
    finger_sample(&mut s, 23, ContactPhase::Down, p1[1], 320);
    finger_sample(&mut s, 22, ContactPhase::Move, p2[0], 360);
    finger_sample(&mut s, 23, ContactPhase::Move, p2[1], 365);
    finger_frames(&mut s, 370);
    assert_ne!(s.operation.quad(), quad1);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), quad1, "explicit Undo during live pinch cancels pinch only, keeping previous step");
    finger_sample(&mut s, 22, ContactPhase::Up, p2[0], 410);
    finger_sample(&mut s, 23, ContactPhase::Up, p2[1], 420);
    finger_frames(&mut s, 425);
    assert_eq!(s.operation.quad(), quad1);

    let p_hold = box_inside_pair(&s);
    finger_sample(&mut s, 24, ContactPhase::Down, p_hold[0], 500);
    finger_sample(&mut s, 25, ContactPhase::Down, p_hold[1], 520);
    let hold_ms = 520 + u64::from(s.touch_policy().hold_ms) + 20;
    s.frame(1_000_000_000 + hold_ms * 1_000_000, 1_000_000_000 + hold_ms * 1_000_000).unwrap();
    assert_eq!(s.operation.quad(), quad0, "two-finger Hold on box undoes previous step");
    finger_sample(&mut s, 24, ContactPhase::Up, p_hold[0], hold_ms + 30);
    finger_sample(&mut s, 25, ContactPhase::Up, p_hold[1], hold_ms + 40);
    finger_frames(&mut s, hold_ms + 45);

    for use_escape in [false, true] {
        let mut s = filled_selection_session();
        s.state.settings.finger_drawing = FingerDrawing::Object;
        invoke(&mut s, CommandId::ScaleRotate);
        let before_art = s.engine.document().artwork.clone();
        let p0 = box_inside_pair(&s);
        let p1 = rotate_pair(p0, 1.5, 15_f32.to_radians(), [20., 10.]);
        finger_sample(&mut s, 30, ContactPhase::Down, p0[0], 100);
        finger_sample(&mut s, 31, ContactPhase::Down, p0[1], 120);
        finger_sample(&mut s, 30, ContactPhase::Move, p1[0], 150);
        finger_sample(&mut s, 31, ContactPhase::Move, p1[1], 155);
        finger_frames(&mut s, 160);
        if use_escape {
            key(&mut s, "Escape", true, false, false);
        } else {
            invoke(&mut s, CommandId::CancelTransform);
        }
        assert!(!s.operation.active(), "use_escape={use_escape}: mode discarded");
        assert_eq!(s.engine.document().artwork, before_art);
        let cam_after = s.state.camera.view();
        finger_sample(&mut s, 30, ContactPhase::Move, [p1[0][0] + 50., p1[0][1]], 190);
        finger_sample(&mut s, 31, ContactPhase::Move, [p1[1][0] + 50., p1[1][1]], 195);
        finger_sample(&mut s, 30, ContactPhase::Up, [p1[0][0] + 50., p1[0][1]], 210);
        finger_sample(&mut s, 31, ContactPhase::Up, [p1[1][0] + 50., p1[1][1]], 220);
        finger_frames(&mut s, 225);
        assert_eq!(s.state.camera.view(), cam_after, "use_escape={use_escape}: touches retired");
    }
}

fn image_inside_pair(s: &UiSession<Recorder>) -> [[f32; 2]; 2] {
    let (a, b) = box_surface_pair(s, s.object_frame_bounds().unwrap(), 0);
    [a, b]
}

fn affine_scale_angle(a: layer_core::authored::Affine64) -> (f64, f64) {
    (a.0[0].hypot(a.0[1]), a.0[1].atan2(a.0[0]))
}

#[test]
fn pinch_selected_images_placements_leave_copy_locks_and_borrowed_tools() {
    let (mut s, obj) = selected_image_box_session(FingerDrawing::Object);
    let aff0 = s.engine.document().scene().object(obj).unwrap().affine;
    let cp0 = s.engine.checkpoint();
    let cam0 = s.state.camera.view();
    let p0 = image_inside_pair(&s);
    pinch_pair(&mut s, [10, 11], p0, &[(rotate_pair(p0, 1.6, 22_f32.to_radians(), [30., -15.]), 180)], 100, 240);
    let aff1 = s.engine.document().scene().object(obj).unwrap().affine;
    let (s0, a0) = affine_scale_angle(aff0);
    let (s1, a1) = affine_scale_angle(aff1);
    assert!((s1 / s0 - 1.6).abs() < 0.04, "image even scale: {s1}/{s0}");
    assert!(((a1 - a0) - 22_f64.to_radians()).abs() < 0.04, "image turn: {}", a1 - a0);
    assert_eq!(s.state.camera.view(), cam0);
    assert_ne!(s.engine.checkpoint(), cp0);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, aff0);
    assert!(s.command(CommandId::Redo).enabled);

    let p_id = image_inside_pair(&s);
    let p_out = rotate_pair(p_id, 1.5, 0., [20., 10.]);
    pinch_pair(&mut s, [12, 13], p_id, &[(p_out, 360), (p_id, 400)], 300, 440);
    assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, aff0);
    assert!(s.command(CommandId::Redo).enabled, "image identity round trip preserves redo");

    let (mut s, obj) = selected_image_box_session(FingerDrawing::Object);
    let layer = s.engine.document().scene().object_owner(obj).unwrap();
    invoke(&mut s, CommandId::MoveLeaveCopy);
    let count0 = s.engine.document().scene().order().len();
    let aff0 = s.engine.document().scene().object(obj).unwrap().affine;
    let (grab, in_b) = box_surface_pair(&s, s.object_frame_bounds().unwrap(), 0);
    let dragged = [grab[0] + 60., grab[1] + 25.];
    finger_sample(&mut s, 20, ContactPhase::Down, grab, 100);
    finger_sample(&mut s, 20, ContactPhase::Move, dragged, 200);
    finger_frames(&mut s, 205);
    assert!(s.engine.document().scene().order().len() > count0, "provisional copy created during body drag");
    finger_sample(&mut s, 21, ContactPhase::Down, in_b, 300);
    assert_eq!(s.engine.document().scene().order().len(), count0, "within chord window, pinch takes back provisional Leave Copy");
    assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, aff0, "fresh pair starts on original");
    let target = rotate_pair([dragged, in_b], 1.5, 18_f32.to_radians(), [10., 10.]);
    finger_sample(&mut s, 20, ContactPhase::Move, target[0], 340);
    finger_sample(&mut s, 21, ContactPhase::Move, target[1], 345);
    finger_frames(&mut s, 350);
    finger_sample(&mut s, 20, ContactPhase::Up, target[0], 380);
    finger_sample(&mut s, 21, ContactPhase::Up, target[1], 390);
    finger_frames(&mut s, 395);
    assert_eq!(s.engine.document().scene().order().len(), count0, "pinch never leaves copy");
    assert_eq!(s.selected_objects(), [obj].into());
    assert!(affine_scale_angle(s.engine.document().scene().object(obj).unwrap().affine).0 > affine_scale_angle(aff0).0 * 1.4);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, aff0);
    assert_eq!(s.engine.document().scene().object_owner(obj), Some(layer));

    let (grab_late, _) = box_surface_pair(&s, s.object_frame_bounds().unwrap(), 0);
    let dragged_late = [grab_late[0] + 100., grab_late[1] + 40.];
    finger_sample(&mut s, 24, ContactPhase::Down, grab_late, 500);
    finger_sample(&mut s, 24, ContactPhase::Move, dragged_late, 700);
    finger_frames(&mut s, 705);
    let (_, join_late) = box_surface_pair(&s, s.object_frame_bounds().unwrap(), 0);
    assert!(!finger_sample(&mut s, 25, ContactPhase::Down, join_late, 1200).paint, "late second finger on Leave Copy drag is ignored");
    finger_sample(&mut s, 24, ContactPhase::Up, dragged_late, 1250);
    finger_sample(&mut s, 25, ContactPhase::Up, join_late, 1260);
    finger_frames(&mut s, 1265);
    assert_eq!(s.engine.document().scene().order().len(), count0 + 1, "late Leave Copy drag completes with copy");

    let (mut s, obj) = selected_image_box_session(FingerDrawing::Object);
    let layer = s.engine.document().scene().object_owner(obj).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::PositionLock { id: occurrence_token(layer), value: true } }).unwrap();
    let aff0 = s.engine.document().scene().object(obj).unwrap().affine;
    let cam0 = s.state.camera.view();
    let p_lock = image_inside_pair(&s);
    pinch_pair(&mut s, [30, 31], p_lock, &[(rotate_pair(p_lock, 1.5, 15_f32.to_radians(), [25., 20.]), 180)], 100, 240);
    assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, aff0, "position-locked image does not pinch");
    assert_ne!(s.state.camera.view(), cam0, "position-locked image moves canvas");
    assert!(s.notice_id().is_none(), "position-locked image moves canvas without notice");

    for borrowed in [FingerDrawing::Eraser, FingerDrawing::Lasso, FingerDrawing::Blend] {
        let (mut s, obj) = selected_image_box_session(borrowed);
        let aff0 = s.engine.document().scene().object(obj).unwrap().affine;
        let cam0 = s.state.camera.view();
        let p_b = image_inside_pair(&s);
        pinch_pair(&mut s, [40, 41], p_b, &[(rotate_pair(p_b, 1.5, 15_f32.to_radians(), [20., 15.]), 180)], 100, 240);
        assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, aff0, "{borrowed:?} on selected image moves canvas");
        assert_ne!(s.state.camera.view(), cam0, "{borrowed:?} on selected image pans/zooms canvas");
    }

    let mut s = session(Platform::Gtk);
    s.renderer_mut().tiled_sources = true;
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Eraser;
    s.place_layer_source("Placed", Arc::unwrap_or_clone(rgba8_source([220, 200], |_, _| [255; 4])), Some(Point { x: 240., y: 220. })).unwrap();
    assert!(s.objects.placing());
    let obj = *s.selected_objects().iter().next().unwrap();
    let aff0 = s.engine.document().scene().object(obj).unwrap().affine;
    let cam0 = s.state.camera.view();
    let p0 = image_inside_pair(&s);
    pinch_pair(&mut s, [50, 51], p0, &[(rotate_pair(p0, 1.5, 20_f32.to_radians(), [20., 10.]), 180)], 100, 240);
    let aff1 = s.engine.document().scene().object(obj).unwrap().affine;
    assert!(affine_scale_angle(aff1).0 > affine_scale_angle(aff0).0 * 1.4, "placement pinches even in borrowed tool mode");
    assert_eq!(s.state.camera.view(), cam0);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, aff0, "placement pinch is one local step");
    invoke(&mut s, CommandId::Redo);
    assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, aff1);

    let p1 = image_inside_pair(&s);
    let p2 = rotate_pair(p1, 1.4, 0., [15., 15.]);
    finger_sample(&mut s, 52, ContactPhase::Down, p1[0], 400);
    finger_sample(&mut s, 53, ContactPhase::Down, p1[1], 420);
    finger_sample(&mut s, 52, ContactPhase::Move, p2[0], 450);
    finger_sample(&mut s, 53, ContactPhase::Move, p2[1], 455);
    invoke(&mut s, CommandId::ApplyTransform);
    finger_frames(&mut s, 465);
    assert!(!s.objects.placing(), "Apply during placement pinch commits and closes placement");
    let applied = s.engine.document().scene().object(obj).unwrap().affine;
    assert!(affine_scale_angle(applied).0 > affine_scale_angle(aff1).0 * 1.3, "unframed placement pinch applied");
    finger_sample(&mut s, 52, ContactPhase::Up, p2[0], 490);
    finger_sample(&mut s, 53, ContactPhase::Up, p2[1], 500);
    finger_frames(&mut s, 505);
    assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, applied);
    assert_eq!(s.state.camera.view(), cam0);
}

fn vector_inside_pair(s: &UiSession<Recorder>) -> [[f32; 2]; 2] {
    let (a, b) = box_surface_pair(s, s.selected_vector_bounds().unwrap(), 0);
    [a, b]
}

#[test]
fn pinch_vectors_outline_widths_leave_copy_parked_object_and_single_balloon() {
    use layer_core::authored::vector::{Anchor, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Stroke, Style, Subpath};

    for keep_widths in [false, true] {
        let mut s = session(Platform::Gtk);
        s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        invoke(&mut s, CommandId::FitCanvas);
        s.state.settings.finger_drawing = FingerDrawing::Object;
        s.state.settings.keep_outline_widths = keep_widths;
        invoke(&mut s, CommandId::NewVectorLayer);
        let layer = s.engine.document().working.occurrence.unwrap();
        let anchors = [[120., 120.], [340., 120.], [340., 320.], [120., 320.]].map(Anchor::corner);
        let stroke = Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 10.0);
        let path = PathItem::new(ItemId(7), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, true)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])));
        put_paths(&mut s, layer, vec![path]);
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(layer, [ItemId(7)].into()).unwrap();
        let b0 = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(ItemId(7)).unwrap();
        let cam0 = s.state.camera.view();
        let p0 = vector_inside_pair(&s);
        pinch_pair(&mut s, [10, 11], p0, &[(rotate_pair(p0, 1.8, 22_f32.to_radians(), [25., -15.]), 180)], 100, 240);
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        let b1 = obj.item_bounds(ItemId(7)).unwrap();
        assert!((b1[2] - b1[0]) > (b0[2] - b0[0]) * 1.5, "keep_widths={keep_widths}: vector scaled");
        let stroke_w = match obj.path_item(ItemId(7)).unwrap().style.entries[0] {
            PaintEntry::Stroke(ref st) => st.width,
            _ => 0.,
        };
        if keep_widths {
            assert!((stroke_w - 10.0).abs() < 0.05, "keep_outline_widths keeps width: {stroke_w}");
        } else {
            assert!((stroke_w - 18.0).abs() < 0.8, "scaling outline widths scales stroke: {stroke_w}");
        }
        assert_eq!(s.state.camera.view(), cam0);
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(ItemId(7)).unwrap(), b0);
        assert!(s.command(CommandId::Redo).enabled);

        if !keep_widths {
            let p_id = vector_inside_pair(&s);
            let p_out = rotate_pair(p_id, 1.5, 0., [20., 10.]);
            pinch_pair(&mut s, [12, 13], p_id, &[(p_out, 360), (p_id, 400)], 300, 440);
            assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(ItemId(7)).unwrap(), b0);
            assert!(s.command(CommandId::Redo).enabled, "vector identity round trip preserves redo");
        }
    }

    let (mut s, layer, item) = selected_vector_box_session(FingerDrawing::Object);
    invoke(&mut s, CommandId::MoveLeaveCopy);
    let count0 = s.engine.document().scene().vector_layer(layer).unwrap().paths().count();
    let b0 = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap();
    let (grab, in_b) = box_surface_pair(&s, b0.map(|v| v as f32), 0);
    let dragged = [grab[0] + 60., grab[1] + 25.];
    finger_sample(&mut s, 20, ContactPhase::Down, grab, 100);
    finger_sample(&mut s, 20, ContactPhase::Move, dragged, 200);
    finger_frames(&mut s, 205);
    assert!(s.engine.document().scene().vector_layer(layer).unwrap().paths().count() > count0, "provisional vector copy created");
    finger_sample(&mut s, 21, ContactPhase::Down, in_b, 300);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().paths().count(), count0, "within chord window, pinch takes back provisional vector copy");
    let target = rotate_pair([dragged, in_b], 1.5, 18_f32.to_radians(), [10., 10.]);
    finger_sample(&mut s, 20, ContactPhase::Move, target[0], 340);
    finger_sample(&mut s, 21, ContactPhase::Move, target[1], 345);
    finger_frames(&mut s, 350);
    finger_sample(&mut s, 20, ContactPhase::Up, target[0], 380);
    finger_sample(&mut s, 21, ContactPhase::Up, target[1], 390);
    finger_frames(&mut s, 395);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().paths().count(), count0, "vector pinch never leaves copy");
    let b1 = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap();
    assert!((b1[2] - b1[0]) > (b0[2] - b0[0]) * 1.35);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap(), b0);

    let (grab_late, _) = box_surface_pair(&s, b0.map(|v| v as f32), 0);
    let dragged_late = [grab_late[0] + 100., grab_late[1] + 45.];
    finger_sample(&mut s, 24, ContactPhase::Down, grab_late, 500);
    finger_sample(&mut s, 24, ContactPhase::Move, dragged_late, 700);
    finger_frames(&mut s, 705);
    let shifted_b = [b0[0] + 100., b0[1] + 45., b0[2] + 100., b0[3] + 45.].map(|v| v as f32);
    let (_, join_late) = box_surface_pair(&s, shifted_b, 0);
    assert!(!finger_sample(&mut s, 25, ContactPhase::Down, join_late, 1200).paint, "late second finger on vector Leave Copy drag is ignored");
    finger_sample(&mut s, 24, ContactPhase::Up, dragged_late, 1250);
    finger_sample(&mut s, 25, ContactPhase::Up, join_late, 1260);
    finger_frames(&mut s, 1265);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().paths().count(), count0 + 1, "late vector Leave Copy drag completes with copy");

    let (mut s, layer, item) = selected_vector_box_session(FingerDrawing::Object);
    s.dispatch(UiAction::Layer { action: LayerAction::PositionLock { id: occurrence_token(layer), value: true } }).unwrap();
    let b0 = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap();
    let cam0 = s.state.camera.view();
    let p_lock = vector_inside_pair(&s);
    pinch_pair(&mut s, [30, 31], p_lock, &[(rotate_pair(p_lock, 1.5, 15_f32.to_radians(), [25., 20.]), 180)], 100, 240);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap(), b0, "position-locked vector moves canvas");
    assert_ne!(s.state.camera.view(), cam0);
    assert!(s.notice_id().is_none());

    for borrowed in [FingerDrawing::Eraser, FingerDrawing::Lasso, FingerDrawing::Blend] {
        let (mut s, layer, item) = selected_vector_box_session(borrowed);
        let b0 = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap();
        let cam0 = s.state.camera.view();
        let p_b = vector_inside_pair(&s);
        pinch_pair(&mut s, [40, 41], p_b, &[(rotate_pair(p_b, 1.5, 15_f32.to_radians(), [20., 15.]), 180)], 100, 240);
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap(), b0, "{borrowed:?} on vector moves canvas");
        assert_ne!(s.state.camera.view(), cam0);
    }

    let (mut s, layer, item) = selected_vector_box_session(FingerDrawing::Object);
    s.select_vector_items(layer, std::collections::BTreeSet::new()).unwrap();
    invoke(&mut s, CommandId::Pen);
    let b0 = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap();
    let hit = surface_at(&s, [230., 220.]);
    finger_sample(&mut s, 45, ContactPhase::Down, [hit.x, hit.y], 100);
    finger_sample(&mut s, 45, ContactPhase::Up, [hit.x, hit.y], 140);
    finger_frames(&mut s, 145);
    assert!(s.finger_object_held(), "tap on vector with Pen + Object parks finger.object");
    let cam0 = s.state.camera.view();
    let p_park = vector_inside_pair(&s);
    pinch_pair(&mut s, [46, 47], p_park, &[(rotate_pair(p_park, 1.6, 20_f32.to_radians(), [20., 10.]), 380)], 300, 440);
    let b1 = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(item).unwrap();
    assert!((b1[2] - b1[0]) > (b0[2] - b0[0]) * 1.4, "parked finger.object vector pinches");
    assert_eq!(s.state.camera.view(), cam0);

    let mut s = typing_session();
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 10, [120., 120.], [340., 300.]);
    write(&mut s, "Hello");
    text(&mut s, TextAction::Done);
    let (layer, b1_id, _) = balloon_paths(&s)[0].clone();
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 30, [420., 120.], [640., 300.]);
    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::Move);
    s.select_vector_items(layer, [b1_id].into()).unwrap();
    let obj0 = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let balloons_before = obj0.paths().filter(|(_, p)| p.balloon.is_some()).count();
    assert_eq!(balloons_before, 2);
    let text_id = super::text_balloon::linked_texts_for_balloon(&obj0, b1_id)[0].0;
    let bb0 = obj0.item_bounds(b1_id).unwrap();
    let tb0 = obj0.item_bounds(text_id).unwrap();
    let (_, _, corners0) = s.balloon_active_body_corners().unwrap();
    let pt = |s: &UiSession<Recorder>, c: [f64; 2]| { let q = surface_at(s, c); [q.x, q.y] };
    let pa = pt(&s, [(corners0[0][0] * 0.7 + corners0[2][0] * 0.3), (corners0[0][1] * 0.7 + corners0[2][1] * 0.3)]);
    let pb = pt(&s, [(corners0[0][0] * 0.3 + corners0[2][0] * 0.7), (corners0[0][1] * 0.3 + corners0[2][1] * 0.7)]);
    let target_shift = [surface_at(&s, [420., 120.]).x - surface_at(&s, [120., 120.]).x, 0.];
    let cam0 = s.state.camera.view();
    pinch_pair(&mut s, [60, 61], [pa, pb], &[(rotate_pair([pa, pb], 1.4, 15_f32.to_radians(), target_shift), 180)], 100, 240);
    lay_out(&mut s);
    let obj1 = s.engine.document().scene().vector_layer(layer).unwrap();
    assert_eq!(obj1.paths().filter(|(_, p)| p.balloon.is_some()).count(), 2, "pinched balloon does not join overlapping balloon");
    let bb1 = obj1.item_bounds(b1_id).unwrap();
    let tb1 = obj1.item_bounds(text_id).unwrap();
    let bc1 = [(bb1[0] + bb1[2]) * 0.5, (bb1[1] + bb1[3]) * 0.5];
    let tc1 = [(tb1[0] + tb1[2]) * 0.5, (tb1[1] + tb1[3]) * 0.5];
    assert!((bb1[2] - bb1[0]) > (bb0[2] - bb0[0]) * 1.25, "single balloon scaled");
    assert!((bc1[0] - tc1[0]).hypot(bc1[1] - tc1[1]) < 45., "linked balloon text moved once with balloon, not double-moved: {bc1:?} vs {tc1:?}");
    assert_eq!(s.state.camera.view(), cam0);
    invoke(&mut s, CommandId::Undo);
    let obj_u = s.engine.document().scene().vector_layer(layer).unwrap();
    assert_eq!(obj_u.item_bounds(b1_id).unwrap(), bb0);
    assert_eq!(obj_u.item_bounds(text_id).unwrap(), tb0);

    let (_, _, corners_s) = s.balloon_active_body_corners().unwrap();
    let qa = pt(&s, [corners_s[0][0] * 0.8 + corners_s[2][0] * 0.2, corners_s[0][1] * 0.8 + corners_s[2][1] * 0.2]);
    let qb = pt(&s, [corners_s[0][0] * 0.2 + corners_s[2][0] * 0.8, corners_s[0][1] * 0.2 + corners_s[2][1] * 0.8]);
    let q_floor = rotate_pair([qa, qb], 0.002, 0., [0., 0.]);
    let q_beyond = rotate_pair([qa, qb], 0.0005, 0., [0., 0.]);
    let q_open = rotate_pair(q_beyond, 3.0, 0., [0., 0.]);
    finger_sample(&mut s, 70, ContactPhase::Down, qa, 400);
    finger_sample(&mut s, 71, ContactPhase::Down, qb, 420);
    finger_sample(&mut s, 70, ContactPhase::Move, q_floor[0], 450);
    finger_sample(&mut s, 71, ContactPhase::Move, q_floor[1], 455);
    finger_frames(&mut s, 460);
    let min_scale = s.vector_scale_limits().unwrap()[0];
    finger_sample(&mut s, 70, ContactPhase::Move, q_beyond[0], 490);
    finger_sample(&mut s, 71, ContactPhase::Move, q_beyond[1], 495);
    finger_frames(&mut s, 500);
    finger_sample(&mut s, 70, ContactPhase::Move, q_open[0], 530);
    finger_sample(&mut s, 71, ContactPhase::Move, q_open[1], 535);
    finger_frames(&mut s, 540);
    finger_sample(&mut s, 70, ContactPhase::Up, q_open[0], 570);
    finger_sample(&mut s, 71, ContactPhase::Up, q_open[1], 580);
    finger_frames(&mut s, 585);
    lay_out(&mut s);
    let bb_after = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(b1_id).unwrap();
    let w_after = bb_after[2] - bb_after[0];
    let w_floor = (bb0[2] - bb0[0]) * min_scale;
    assert!(w_after > w_floor * 2.2, "balloon answers immediately when opening from smallest size: {w_after} vs {w_floor}");

    let (mut s, obj) = selected_image_box_session(FingerDrawing::Object);
    let aff0 = s.engine.document().scene().object(obj).unwrap().affine;
    let p0 = image_inside_pair(&s);
    let p_ok = rotate_pair(p0, 1.5, 0., [0., 0.]);
    let p_refused = rotate_pair(p0, 0.25, 0., [0., 0.]);
    let p_open = rotate_pair(p_refused, 1.6, 0., [0., 0.]);
    finger_sample(&mut s, 80, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 81, ContactPhase::Down, p0[1], 120);
    finger_sample(&mut s, 80, ContactPhase::Move, p_ok[0], 150);
    finger_sample(&mut s, 81, ContactPhase::Move, p_ok[1], 155);
    finger_frames(&mut s, 160);
    s.renderer_mut().image_affine_error = Some(layer_render::BackendError("refused"));
    finger_sample(&mut s, 80, ContactPhase::Move, p_refused[0], 190);
    finger_sample(&mut s, 81, ContactPhase::Move, p_refused[1], 195);
    finger_frames(&mut s, 200);
    s.renderer_mut().image_affine_error = None;
    finger_sample(&mut s, 80, ContactPhase::Move, p_open[0], 230);
    finger_sample(&mut s, 81, ContactPhase::Move, p_open[1], 235);
    finger_frames(&mut s, 240);
    finger_sample(&mut s, 80, ContactPhase::Up, p_open[0], 270);
    finger_sample(&mut s, 81, ContactPhase::Up, p_open[1], 280);
    finger_frames(&mut s, 285);
    let (s0, _) = affine_scale_angle(aff0);
    let (s_after, _) = affine_scale_angle(s.engine.document().scene().object(obj).unwrap().affine);
    assert!(s_after > s0 * 2.1, "opening after refused update starts from last accepted scale without dead stretch: {s_after}/{s0}");
}

#[test]
fn pinch_small_box_in_on_mode_far_identity_view_change_and_overlay_cancel() {
    let mut s = session(Platform::Gtk);
    s.renderer_mut().tiled_sources = true;
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::On;
    s.place_layer_source("Tiny", Arc::unwrap_or_clone(rgba8_source([20, 20], |_, _| [255; 4])), Some(Point { x: 240., y: 220. })).unwrap();
    invoke(&mut s, CommandId::ApplyTransform);
    invoke(&mut s, CommandId::Move);
    let obj = *s.selected_objects().iter().next().unwrap();
    let aff0 = s.engine.document().scene().object(obj).unwrap().affine;
    let cam0 = s.state.camera.view();
    let mid = surface_at(&s, [240., 220.]);
    let blank_a = [mid.x - 42., mid.y];
    let blank_b = [mid.x + 42., mid.y];
    pinch_pair(&mut s, [10, 11], [blank_a, blank_b], &[(rotate_pair([blank_a, blank_b], 1.6, 0., [0., 0.]), 180)], 100, 240);
    assert_eq!(s.selected_objects(), [obj].into(), "small image selection restored and kept in On mode");
    assert!(affine_scale_angle(s.engine.document().scene().object(obj).unwrap().affine).0 > affine_scale_angle(aff0).0 * 1.4, "small image pinches from empty space in On mode");
    assert_eq!(s.state.camera.view(), cam0);

    let mut s = session(Platform::Gtk);
    s.renderer_mut().tiled_sources = true;
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    s.place_layer_source("Far", Arc::unwrap_or_clone(rgba8_source([220, 200], |_, _| [255; 4])), Some(Point { x: 8192., y: 220. })).unwrap();
    invoke(&mut s, CommandId::ApplyTransform);
    invoke(&mut s, CommandId::Move);
    s.state.camera.center_on([8192., 220.]);
    let obj = *s.selected_objects().iter().next().unwrap();
    let aff0 = s.engine.document().scene().object(obj).unwrap().affine;
    let p_far = image_inside_pair(&s);
    pinch_pair(&mut s, [20, 21], p_far, &[(rotate_pair(p_far, 1.5, 0., [20., 10.]), 160)], 100, 210);
    assert_ne!(s.engine.document().scene().object(obj).unwrap().affine, aff0);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, aff0);
    assert!(s.command(CommandId::Redo).enabled);
    let p_id = image_inside_pair(&s);
    let p_out = rotate_pair(p_id, 1.5, 0., [25., 15.]);
    pinch_pair(&mut s, [22, 23], p_id, &[(p_out, 360), (p_id, 400)], 300, 440);
    assert_eq!(s.engine.document().scene().object(obj).unwrap().affine, aff0, "identity pinch at x=8192 restores exact affine");
    assert!(s.command(CommandId::Redo).enabled, "identity pinch at x=8192 preserves Redo");

    for (view_cmd, frame_first) in [(CommandId::FlipHorizontal, true), (CommandId::FitCanvas, true), (CommandId::FlipHorizontal, false)] {
        let mut s = filled_selection_session();
        s.state.settings.finger_drawing = FingerDrawing::Object;
        invoke(&mut s, CommandId::ScaleRotate);
        s.dispatch(UiAction::SetZoom { zoom: 1.5 }).unwrap();
        let quad0 = s.operation.quad();
        let cam_before = s.state.camera.view();
        let p0 = box_inside_pair(&s);
        let p1 = rotate_pair(p0, 1.6, 15_f32.to_radians(), [20., 10.]);
        finger_sample(&mut s, 30, ContactPhase::Down, p0[0], 100);
        finger_sample(&mut s, 31, ContactPhase::Down, p0[1], 120);
        finger_sample(&mut s, 30, ContactPhase::Move, p1[0], 150);
        finger_sample(&mut s, 31, ContactPhase::Move, p1[1], 155);
        finger_frames(&mut s, 160);
        assert_ne!(s.operation.quad(), quad0);
        invoke(&mut s, view_cmd);
        assert_ne!(s.state.camera.view(), cam_before, "{view_cmd:?} changed view during pinch");
        if frame_first {
            finger_frames(&mut s, 175);
            assert_eq!(s.operation.quad(), quad0, "{view_cmd:?} during pinch rolls back on frame");
        }
        let cam_after = s.state.camera.view();
        finger_sample(&mut s, 30, ContactPhase::Move, [p1[0][0] + 40., p1[0][1]], 200);
        finger_sample(&mut s, 31, ContactPhase::Move, [p1[1][0] + 40., p1[1][1]], 205);
        assert_eq!(s.operation.quad(), quad0, "{view_cmd:?} (frame_first={frame_first}): rolls back on step");
        finger_sample(&mut s, 30, ContactPhase::Up, [p1[0][0] + 40., p1[0][1]], 230);
        finger_sample(&mut s, 31, ContactPhase::Up, [p1[1][0] + 40., p1[1][1]], 240);
        finger_frames(&mut s, 245);
        assert_eq!(s.operation.quad(), quad0, "{view_cmd:?}: remaining touches do not commit");
        assert_eq!(s.state.camera.view(), cam_after, "{view_cmd:?}: remaining touches do not move view");
    }

    for overlay_kind in [0, 1, 2] {
        let mut s = filled_selection_session();
        s.state.settings.finger_drawing = FingerDrawing::Object;
        invoke(&mut s, CommandId::ScaleRotate);
        let quad0 = s.operation.quad();
        let p0 = box_inside_pair(&s);
        let p1 = rotate_pair(p0, 1.5, 15_f32.to_radians(), [20., 10.]);
        finger_sample(&mut s, 40, ContactPhase::Down, p0[0], 100);
        finger_sample(&mut s, 41, ContactPhase::Down, p0[1], 120);
        finger_sample(&mut s, 40, ContactPhase::Move, p1[0], 150);
        finger_sample(&mut s, 41, ContactPhase::Move, p1[1], 155);
        s.frame(1_160_000_000, 1_176_000_000).unwrap();
        assert_ne!(s.operation.quad(), quad0);
        match overlay_kind {
            0 => {
                s.dispatch(UiAction::OpenSettings { page: SettingsPage::Touch }).unwrap();
                s.frame(1_170_000_000, 1_176_000_000).unwrap();
            }
            1 => {
                s.interaction.facts.popup_open = true;
                s.frame(1_170_000_000, 1_176_000_000).unwrap();
            }
            _ => {
                s.dispatch(UiAction::OpenSettings { page: SettingsPage::Touch }).unwrap();
            }
        }
        if overlay_kind < 2 {
            assert_eq!(s.operation.quad(), quad0, "overlay_kind={overlay_kind}: advance_touch_gestures rolls back pinch");
        }
        finger_sample(&mut s, 40, ContactPhase::Up, p1[0], 210);
        finger_sample(&mut s, 41, ContactPhase::Up, p1[1], 220);
        finger_frames(&mut s, 225);
        assert_eq!(s.operation.quad(), quad0, "overlay_kind={overlay_kind}: lifting does not commit");
    }

    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::ScaleRotate);
    let quad0 = s.operation.quad();
    let p0 = box_inside_pair(&s);
    let p1 = rotate_pair(p0, 1.5, 15_f32.to_radians(), [20., 10.]);
    finger_sample(&mut s, 50, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 51, ContactPhase::Down, p0[1], 120);
    assert!(s.pinch_owns_touch());
    invoke(&mut s, CommandId::SearchCommands);
    assert!(s.state.command_search.is_some());
    finger_frames(&mut s, 140);
    assert!(!s.pinch_owns_touch(), "command search cancels pending pinch pair");
    finger_sample(&mut s, 50, ContactPhase::Move, p1[0], 170);
    finger_sample(&mut s, 51, ContactPhase::Move, p1[1], 175);
    finger_sample(&mut s, 50, ContactPhase::Up, p1[0], 200);
    finger_sample(&mut s, 51, ContactPhase::Up, p1[1], 210);
    finger_frames(&mut s, 215);
    assert_eq!(s.operation.quad(), quad0, "search cancels pinch before move without committing");
}

fn quad_inside_pair(s: &UiSession<Recorder>, c: [[f64; 2]; 4]) -> [[f32; 2]; 2] {
    let pt = |u: f64, v: f64| {
        let p = [
            c[0][0] * (1. - u) * (1. - v) + c[1][0] * u * (1. - v) + c[2][0] * u * v + c[3][0] * (1. - u) * v,
            c[0][1] * (1. - u) * (1. - v) + c[1][1] * u * (1. - v) + c[2][1] * u * v + c[3][1] * (1. - u) * v,
        ];
        let q = surface_at(s, p);
        [q.x, q.y]
    };
    [pt(0.25, 0.5), pt(0.75, 0.5)]
}

fn text_inside_pair(s: &UiSession<Recorder>) -> [[f32; 2]; 2] {
    quad_inside_pair(s, s.active_text_box().expect("active text box").1)
}

fn open_text_placement(s: &UiSession<Recorder>) -> Affine64 {
    let (layer, item) = s.selected_text().expect("selected open text");
    s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().placement
}

#[test]
fn pinch_open_text_scales_turns_moves_keeps_font_caret_keyboard_and_one_undo() {
    for mode in [FingerDrawing::On, FingerDrawing::MoveCanvas] {
        let mut s = open_box_for_steady_test("Hello world\nsecond line", TextFlow::Horizontal, [180., 200.], [540., 340.], 36.);
        s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        invoke(&mut s, CommandId::FitCanvas);
        s.state.settings.finger_drawing = mode;
        s.set_typing_selection(layer_text::SelectionRange::caret(layer_text::CaretPos::downstream(5)));
        let view0 = s.text_typing_view().unwrap();
        let pl0 = open_text_placement(&s);
        let (layer, item) = s.selected_text().unwrap();
        let story0 = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
            layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
            _ => panic!(),
        };
        let cam0 = s.state.camera.view();
        let p0 = text_inside_pair(&s);
        let p1 = rotate_pair(p0, 1.6, 22_f32.to_radians(), [25., -15.]);
        finger_sample(&mut s, 10, ContactPhase::Down, p0[0], 100);
        finger_sample(&mut s, 11, ContactPhase::Down, p0[1], 120);
        finger_sample(&mut s, 10, ContactPhase::Move, p1[0], 160);
        finger_sample(&mut s, 11, ContactPhase::Move, p1[1], 165);
        finger_frames(&mut s, 170);
        assert!(s.take_text_layout().is_none(), "{mode:?}: live text pinch needs no relayout");
        finger_sample(&mut s, 10, ContactPhase::Up, p1[0], 210);
        finger_sample(&mut s, 11, ContactPhase::Up, p1[1], 220);
        finger_frames(&mut s, 225);
        let pl1 = open_text_placement(&s);
        let (s0, a0) = affine_scale_angle(pl0);
        let (s1, a1) = affine_scale_angle(pl1);
        assert!((s1 / s0 - 1.6).abs() < 0.05, "{mode:?}: text scaled evenly: {s1}/{s0}");
        assert!(((a1 - a0) - 22_f64.to_radians()).abs() < 0.05, "{mode:?}: text turned: {}", a1 - a0);
        assert_eq!(s.state.camera.view(), cam0, "{mode:?}: camera stayed still");
        let view1 = s.text_typing_view().unwrap();
        assert_eq!((&view1.words, view1.anchor, view1.caret, view1.keyboard), (&view0.words, view0.anchor, view0.caret, view0.keyboard));
        let story1 = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
            layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
            _ => panic!(),
        };
        assert_eq!(story1, story0, "{mode:?}: font size and words unchanged");
        invoke(&mut s, CommandId::Undo);
        assert_eq!(open_text_placement(&s), pl0, "{mode:?}: one undo restores placement");
        assert_eq!(s.text_typing_view().unwrap().words, view0.words, "{mode:?}: words stay on undo");
        assert!(s.command(CommandId::Redo).enabled);

        let p_c = text_inside_pair(&s);
        let p_m = rotate_pair(p_c, 1.5, 15_f32.to_radians(), [20., 10.]);
        finger_sample(&mut s, 12, ContactPhase::Down, p_c[0], 300);
        finger_sample(&mut s, 13, ContactPhase::Down, p_c[1], 320);
        finger_sample(&mut s, 12, ContactPhase::Move, p_m[0], 360);
        finger_sample(&mut s, 13, ContactPhase::Move, p_m[1], 365);
        finger_frames(&mut s, 370);
        assert_ne!(open_text_placement(&s), pl0);
        key(&mut s, "Escape", true, false, false);
        assert_eq!(open_text_placement(&s), pl0, "{mode:?}: cancelled pinch restores placement");
        assert!(s.command(CommandId::Redo).enabled, "{mode:?}: cancelled pinch keeps Redo enabled");
        finger_sample(&mut s, 12, ContactPhase::Up, p_m[0], 400);
        finger_sample(&mut s, 13, ContactPhase::Up, p_m[1], 410);
        finger_frames(&mut s, 415);

        let p_id = text_inside_pair(&s);
        pinch_pair(&mut s, [14, 15], p_id, &[(rotate_pair(p_id, 1.4, 0., [15., 10.]), 550), (p_id, 580)], 500, 620);
        assert_eq!(open_text_placement(&s), pl0, "{mode:?}: identity pinch keeps placement");
        assert!(s.command(CommandId::Redo).enabled, "{mode:?}: identity pinch keeps Redo");
    }

    let mut s = open_box_for_steady_test("Hello", TextFlow::Horizontal, [180., 200.], [520., 320.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let pl0 = open_text_placement(&s);
    let p0 = text_inside_pair(&s);
    let p1 = rotate_pair(p0, 1.5, 18_f32.to_radians(), [20., 10.]);
    finger_sample(&mut s, 20, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 21, ContactPhase::Down, p0[1], 120);
    finger_sample(&mut s, 20, ContactPhase::Move, p1[0], 160);
    finger_sample(&mut s, 21, ContactPhase::Move, p1[1], 165);
    finger_frames(&mut s, 170);
    write(&mut s, "!");
    let pl_mid = open_text_placement(&s);
    let p2 = rotate_pair(p0, 2.2, 0., [50., 0.]);
    finger_sample(&mut s, 20, ContactPhase::Move, p2[0], 185);
    finger_sample(&mut s, 21, ContactPhase::Move, p2[1], 190);
    finger_frames(&mut s, 195);
    finger_sample(&mut s, 20, ContactPhase::Up, p2[0], 210);
    finger_sample(&mut s, 21, ContactPhase::Up, p2[1], 220);
    finger_frames(&mut s, 225);
    assert_eq!(&*s.text_typing_view().unwrap().words, "Hello!", "words typed mid-pinch stay");
    assert_eq!(open_text_placement(&s), pl_mid, "remaining fingers are ignored after typing ends pinch");
    assert!(affine_scale_angle(pl_mid).0 > affine_scale_angle(pl0).0 * 1.4, "pinch committed before typed words");
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_eq!(&*s.text_typing_view().unwrap().words, "Hello", "first Undo takes back typed words");
    assert_eq!(open_text_placement(&s), pl_mid, "first Undo keeps committed pinch");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(open_text_placement(&s), pl0, "second Undo restores pre-pinch placement");

    let pl_done0 = open_text_placement(&s);
    let (layer, item) = s.selected_text().unwrap();
    let p_d0 = text_inside_pair(&s);
    let p_d1 = rotate_pair(p_d0, 1.5, 15_f32.to_radians(), [15., 10.]);
    finger_sample(&mut s, 30, ContactPhase::Down, p_d0[0], 400);
    finger_sample(&mut s, 31, ContactPhase::Down, p_d0[1], 420);
    finger_sample(&mut s, 30, ContactPhase::Move, p_d1[0], 460);
    finger_sample(&mut s, 31, ContactPhase::Move, p_d1[1], 465);
    finger_frames(&mut s, 470);
    text(&mut s, TextAction::Done);
    assert!(!s.typing.open(), "Done closes open text");
    let pl_done1 = s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().placement;
    assert!(affine_scale_angle(pl_done1).0 > affine_scale_angle(pl_done0).0 * 1.4, "Done during pinch keeps what is seen");
    finger_sample(&mut s, 30, ContactPhase::Up, p_d1[0], 500);
    finger_sample(&mut s, 31, ContactPhase::Up, p_d1[1], 510);
    finger_frames(&mut s, 515);
}

#[test]
fn pinch_open_text_border_join_side_withdraw_empty_box_and_draw_cancel() {
    for join_ms in [200u64, 700] {
        let mut s = open_box_for_steady_test("Border join words", TextFlow::Horizontal, [180., 200.], [520., 320.], 36.);
        s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        invoke(&mut s, CommandId::FitCanvas);
        s.state.settings.finger_drawing = FingerDrawing::Object;
        let pl0 = open_text_placement(&s);
        let (_, c0) = s.active_text_box().unwrap();
        let border = surface_at(&s, [(c0[0][0] + c0[1][0]) * 0.5, c0[0][1] - 3.]);
        let grab = [border.x, border.y];
        let dragged = [grab[0] + 60., grab[1] + 25.];
        finger_sample(&mut s, 10, ContactPhase::Down, grab, 100);
        finger_sample(&mut s, 10, ContactPhase::Move, dragged, 150);
        finger_frames(&mut s, 155);
        let pl_mid = open_text_placement(&s);
        assert_ne!(pl_mid, pl0, "join_ms={join_ms}: border drag moved text");
        let [_, in_b] = text_inside_pair(&s);
        finger_sample(&mut s, 11, ContactPhase::Down, in_b, 100 + join_ms);
        assert_eq!(open_text_placement(&s), pl_mid, "join_ms={join_ms}: joining border drag does not jump");
        let target = rotate_pair([dragged, in_b], 1.5, 18_f32.to_radians(), [15., 10.]);
        finger_sample(&mut s, 10, ContactPhase::Move, target[0], 140 + join_ms);
        finger_sample(&mut s, 11, ContactPhase::Move, target[1], 145 + join_ms);
        finger_frames(&mut s, 150 + join_ms);
        finger_sample(&mut s, 10, ContactPhase::Up, target[0], 180 + join_ms);
        finger_sample(&mut s, 11, ContactPhase::Up, target[1], 190 + join_ms);
        finger_frames(&mut s, 195 + join_ms);
        assert!(affine_scale_angle(open_text_placement(&s)).0 > affine_scale_angle(pl0).0 * 1.4, "join_ms={join_ms}: joined pinch scaled");
        invoke(&mut s, CommandId::Undo);
        assert_eq!(open_text_placement(&s), pl0, "join_ms={join_ms}: border drag + pinch is one undo step");
    }

    let mut s = open_box_for_steady_test("Side withdraw test words here", TextFlow::Horizontal, [180., 200.], [540., 340.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let (_, c0) = s.active_text_box().unwrap();
    let w0 = (c0[1][0] - c0[0][0]).hypot(c0[1][1] - c0[0][1]);
    let right_pt = surface_at(&s, [(c0[1][0] + c0[2][0]) * 0.5, (c0[1][1] + c0[2][1]) * 0.5]);
    let grab = [right_pt.x, right_pt.y];
    let pulled = [grab[0] - 80., grab[1]];
    let [in_a, _] = text_inside_pair(&s);
    finger_sample(&mut s, 20, ContactPhase::Down, grab, 100);
    finger_sample(&mut s, 20, ContactPhase::Move, pulled, 160);
    lay_out(&mut s);
    finger_sample(&mut s, 21, ContactPhase::Down, in_a, 280);
    lay_out(&mut s);
    let (_, c_restored) = s.active_text_box().unwrap();
    let w_restored = (c_restored[1][0] - c_restored[0][0]).hypot(c_restored[1][1] - c_restored[0][1]);
    assert!((w_restored - w0).abs() < 2.0, "side drag withdrawn before pinch: {w_restored} vs {w0}");
    let p_end = rotate_pair([pulled, in_a], 1.5, 0., [0., 0.]);
    finger_sample(&mut s, 20, ContactPhase::Move, p_end[0], 320);
    finger_sample(&mut s, 21, ContactPhase::Move, p_end[1], 325);
    finger_frames(&mut s, 330);
    finger_sample(&mut s, 20, ContactPhase::Up, p_end[0], 360);
    finger_sample(&mut s, 21, ContactPhase::Up, p_end[1], 370);
    finger_frames(&mut s, 375);
    let (_, c_after) = s.active_text_box().unwrap();
    let w_after = (c_after[1][0] - c_after[0][0]).hypot(c_after[1][1] - c_after[0][1]);
    assert!(w_after > w0 * 1.4, "fresh pinch scales restored box cleanly: {w_after} vs {w0}");

    let mut s = typing_session();
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::NewText);
    let (_, ec0) = s.active_text_box().expect("empty box active");
    let ew0 = (ec0[1][0] - ec0[0][0]).hypot(ec0[1][1] - ec0[0][1]);
    let cam0 = s.state.camera.view();
    let ep0 = text_inside_pair(&s);
    pinch_pair(&mut s, [30, 31], ep0, &[(rotate_pair(ep0, 1.7, 15_f32.to_radians(), [20., 10.]), 180)], 100, 240);
    let (_, ec1) = s.active_text_box().expect("empty box stays open");
    let ew1 = (ec1[1][0] - ec1[0][0]).hypot(ec1[1][1] - ec1[0][1]);
    assert!((ew1 / ew0 - 1.7).abs() < 0.08, "empty box scales evenly: {ew1}/{ew0}");
    assert_eq!(s.state.camera.view(), cam0);
    write(&mut s, "Scaled");
    let (nl, ni, ..) = saved_texts(&s)[0];
    let npl = s.engine.document().scene().vector_layer(nl).unwrap().text_item(ni).unwrap().placement;
    assert!(affine_scale_angle(npl).0 > 1.5, "typing in scaled empty box keeps pinch scale");

    let mut s = open_box_for_steady_test("Cancel joined border", TextFlow::Horizontal, [180., 200.], [520., 320.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let pl0 = open_text_placement(&s);
    let (_, c0) = s.active_text_box().unwrap();
    let border = surface_at(&s, [(c0[0][0] + c0[1][0]) * 0.5, c0[0][1] - 3.]);
    let grab = [border.x, border.y];
    let dragged = [grab[0] + 55., grab[1] + 20.];
    finger_sample(&mut s, 35, ContactPhase::Down, grab, 100);
    finger_sample(&mut s, 35, ContactPhase::Move, dragged, 150);
    finger_frames(&mut s, 155);
    assert_ne!(open_text_placement(&s), pl0);
    let [_, in_b] = text_inside_pair(&s);
    finger_sample(&mut s, 36, ContactPhase::Down, in_b, 260);
    let target = rotate_pair([dragged, in_b], 1.5, 15_f32.to_radians(), [10., 10.]);
    finger_sample(&mut s, 35, ContactPhase::Move, target[0], 300);
    finger_sample(&mut s, 36, ContactPhase::Move, target[1], 305);
    finger_frames(&mut s, 310);
    key(&mut s, "Escape", true, false, false);
    assert_eq!(open_text_placement(&s), pl0, "cancelling joined border pinch takes back border drag too");
    finger_sample(&mut s, 35, ContactPhase::Up, target[0], 350);
    finger_sample(&mut s, 36, ContactPhase::Up, target[1], 360);
    finger_frames(&mut s, 365);

    let mut s = typing_session();
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut s, CommandId::Text);
    assert!(!s.typing.open());
    let layers0 = s.engine.document().scene().order().len();
    let cam0 = s.state.camera.view();
    let d0 = [[720., 480.], [880., 480.]];
    pinch_pair(&mut s, [40, 41], d0, &[(rotate_pair(d0, 1.5, 0., [30., 20.]), 180)], 100, 240);
    assert_ne!(s.state.camera.view(), cam0, "two fingers on Text tool with no open box move canvas");
    assert!(!s.typing.open(), "drawing with two fingers leaves no open text");
    assert_eq!(s.engine.document().scene().order().len(), layers0, "drawing with two fingers leaves no box behind");
}

#[test]
fn pinch_open_text_variants_bent_path_vertical_mirrored_and_turned() {
    let mut bent = open_bent_for_steady_test();
    bent.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut bent, CommandId::FitCanvas);
    bent.state.settings.finger_drawing = FingerDrawing::Object;
    let pl0 = open_text_placement(&bent);
    let cam0 = bent.state.camera.view();
    let p0 = text_inside_pair(&bent);
    pinch_pair(&mut bent, [10, 11], p0, &[(rotate_pair(p0, 1.5, 20_f32.to_radians(), [20., 10.]), 180)], 100, 240);
    let (layer, item) = bent.selected_text().unwrap();
    assert!(bent.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().bend().is_some(), "bent text keeps bend");
    assert!(affine_scale_angle(open_text_placement(&bent)).0 > affine_scale_angle(pl0).0 * 1.4, "bent text scaled");
    assert_eq!(bent.state.camera.view(), cam0);

    let mut path = open_path_for_steady_test();
    path.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut path, CommandId::FitCanvas);
    path.state.settings.finger_drawing = FingerDrawing::Object;
    let pl0 = open_text_placement(&path);
    let cam0 = path.state.camera.view();
    let p0 = text_inside_pair(&path);
    pinch_pair(&mut path, [20, 21], p0, &[(rotate_pair(p0, 1.5, 18_f32.to_radians(), [25., -10.]), 180)], 100, 240);
    assert!(affine_scale_angle(open_text_placement(&path)).0 > affine_scale_angle(pl0).0 * 1.4, "path text scaled");
    assert_eq!(path.state.camera.view(), cam0);

    let mut vert = open_box_for_steady_test("縦書き文字", TextFlow::Vertical, [240., 180.], [380., 500.], 36.);
    vert.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut vert, CommandId::FitCanvas);
    vert.state.settings.finger_drawing = FingerDrawing::Object;
    let pl0 = open_text_placement(&vert);
    let cam0 = vert.state.camera.view();
    let p0 = text_inside_pair(&vert);
    pinch_pair(&mut vert, [30, 31], p0, &[(rotate_pair(p0, 1.5, 20_f32.to_radians(), [15., 15.]), 180)], 100, 240);
    assert!(affine_scale_angle(open_text_placement(&vert)).0 > affine_scale_angle(pl0).0 * 1.4, "vertical text scaled");
    assert_eq!(vert.state.camera.view(), cam0);

    let mut turned = open_turned_for_steady_test();
    turned.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut turned, CommandId::FitCanvas);
    invoke(&mut turned, CommandId::FlipHorizontal);
    turned.state.settings.finger_drawing = FingerDrawing::Object;
    let pl0 = open_text_placement(&turned);
    let cam0 = turned.state.camera.view();
    let p0 = text_inside_pair(&turned);
    pinch_pair(&mut turned, [40, 41], p0, &[(rotate_pair(p0, 1.5, 22_f32.to_radians(), [15., 10.]), 180)], 100, 240);
    let (s0, a0) = affine_scale_angle(pl0);
    let (s1, a1) = affine_scale_angle(open_text_placement(&turned));
    assert!((s1 / s0 - 1.5).abs() < 0.06, "turned text in mirrored view scaled: {s1}/{s0}");
    assert!(((a1 - a0) + 22_f64.to_radians()).abs() < 0.06, "mirrored view flips turn sign cleanly: {}", a1 - a0);
    assert_eq!(turned.state.camera.view(), cam0);

    let mut balloon = typing_session();
    balloon.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut balloon, CommandId::FitCanvas);
    balloon.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut balloon, CommandId::Balloon);
    drag_canvas(&mut balloon, 10, [140., 140.], [440., 360.]);
    write(&mut balloon, "Inside balloon");
    assert!(balloon.typing.open());
    assert!(balloon.active_text_box().is_none(), "area/balloon text while typing leaves outer pinch to canvas");
    let cam0 = balloon.state.camera.view();
    let mid = surface_at(&balloon, [290., 250.]);
    let bp0 = [[mid.x - 40., mid.y], [mid.x + 40., mid.y]];
    pinch_pair(&mut balloon, [50, 51], bp0, &[(rotate_pair(bp0, 1.5, 0., [20., 10.]), 180)], 100, 240);
    assert_ne!(balloon.state.camera.view(), cam0, "pinch inside open balloon text moves canvas");
}

#[test]
fn pinch_open_text_keeps_marked_word_open_while_single_tap_still_finishes() {
    let mut s = open_box_for_steady_test("前", TextFlow::Horizontal, [180., 200.], [540., 340.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::On;
    let preedit = |w: &str| TextWrite { preedit: Some(w.into()), preedit_cursor: Some([w.len() as u32; 2]), ..TextWrite::default() };
    text(&mut s, TextAction::Write { write: preedit("にほんご") });
    let view0 = s.text_typing_view().unwrap();
    assert!(view0.composing, "marked word is open");
    let pl0 = open_text_placement(&s);
    let p0 = text_inside_pair(&s);
    pinch_pair(&mut s, [10, 11], p0, &[(rotate_pair(p0, 1.5, 18_f32.to_radians(), [20., 10.]), 180)], 100, 240);
    let view1 = s.text_typing_view().unwrap();
    assert!(view1.composing, "marked word stays open through pinch");
    assert_eq!(view1.reset_seq, view0.reset_seq, "pinch does not trigger IME reset");
    assert_eq!(view1.words, view0.words, "marked text intact");
    assert!(affine_scale_angle(open_text_placement(&s)).0 > affine_scale_angle(pl0).0 * 1.4, "text scaled during composition");

    let [tap_pt, _] = text_inside_pair(&s);
    finger_sample(&mut s, 12, ContactPhase::Down, tap_pt, 400);
    assert!(s.text_typing_view().unwrap().composing, "finger down defers finish_open_word until slop or up");
    assert_eq!(s.text_typing_view().unwrap().reset_seq, view0.reset_seq, "finger down does not reset IME");
    finger_sample(&mut s, 12, ContactPhase::Up, tap_pt, 440);
    finger_frames(&mut s, 445);
    let view2 = s.text_typing_view().unwrap();
    assert!(!view2.composing, "plain one-finger tap still finishes marked word");
    assert!(view2.reset_seq > view0.reset_seq, "plain one-finger tap emits IME reset");

    text(&mut s, TextAction::Write { write: preedit("かな") });
    text(&mut s, TextAction::Write { write: TextWrite::default() });
    let pl_drop = open_text_placement(&s);
    let p_drop = text_inside_pair(&s);
    pinch_pair(&mut s, [20, 21], p_drop, &[(rotate_pair(p_drop, 1.3, 0., [10., 0.]), 680)], 600, 740);
    lay_out(&mut s);
    assert!(s.text_typing_view().unwrap().words.contains("かな"), "recent IME drop is restored at Down and kept through pinch");
    assert!(affine_scale_angle(open_text_placement(&s)).0 > affine_scale_angle(pl_drop).0 * 1.2);
}

#[test]
fn pinch_picked_letters_scales_only_letters_joins_move_and_handles_refusal() {
    use layer_core::authored::text::TextRange;
    use layer_text::{CaretPos, SelectionRange};

    for mode in [FingerDrawing::Object, FingerDrawing::MoveCanvas] {
        let mut s = open_box_for_steady_test("KRAKOOM", TextFlow::Horizontal, [180., 200.], [560., 340.], 48.);
        s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        invoke(&mut s, CommandId::FitCanvas);
        s.state.settings.finger_drawing = mode;
        s.set_typing_selection(SelectionRange { anchor: 2, ..SelectionRange::caret(CaretPos::upstream(4)) });
        let (layer, item) = s.selected_text().unwrap();
        let pl0 = open_text_placement(&s);
        let story0 = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
            layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
            _ => panic!(),
        };
        let cam0 = s.state.camera.view();
        let (_, range, lc0) = s.active_letter_box().expect("picked letters box active");
        assert_eq!(range, TextRange::new(2, 2));
        let p0 = quad_inside_pair(&s, lc0);
        pinch_pair(&mut s, [10, 11], p0, &[(rotate_pair(p0, 1.5, 18_f32.to_radians(), [15., -10.]), 180)], 100, 240);
        lay_out(&mut s);
        assert_eq!(open_text_placement(&s), pl0, "{mode:?}: outer placement stays unchanged when pinching letters");
        assert_eq!(s.state.camera.view(), cam0, "{mode:?}: camera stays still");
        let story1 = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
            layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
            _ => panic!(),
        };
        let tr = story1.treatment_at(TextRange::new(2, 2)).and_then(|t| t.transform).expect("picked letters transformed");
        assert!((tr.scale_inline - 1.5).abs() < 0.08 && (tr.scale_descent - 1.5).abs() < 0.08, "{mode:?}: even letter scale: {tr:?}");
        assert!((tr.turn - 18_f64.to_radians()).abs() < 0.08, "{mode:?}: letter turn: {tr:?}");
        assert!(story1.treatment_at(TextRange::new(0, 1)).is_none(), "{mode:?}: unpicked prefix untouched");
        assert!(story1.treatment_at(TextRange::new(5, 1)).is_none(), "{mode:?}: unpicked suffix untouched");
        invoke(&mut s, CommandId::Undo);
        lay_out(&mut s);
        let story_u = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
            layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
            _ => panic!(),
        };
        assert_eq!(story_u, story0, "{mode:?}: one undo restores story");
    }

    let mut s = open_box_for_steady_test("KRAKOOM", TextFlow::Horizontal, [180., 200.], [560., 340.], 48.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::On;
    s.set_typing_selection(SelectionRange { anchor: 2, ..SelectionRange::caret(CaretPos::upstream(4)) });
    let (layer, item) = s.selected_text().unwrap();
    let story0 = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
        layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
        _ => panic!(),
    };
    let (_, _, lc0) = s.active_letter_box().unwrap();
    let p_cancel = quad_inside_pair(&s, lc0);
    let p_move = rotate_pair(p_cancel, 1.5, 15_f32.to_radians(), [10., 10.]);
    finger_sample(&mut s, 20, ContactPhase::Down, p_cancel[0], 100);
    finger_sample(&mut s, 21, ContactPhase::Down, p_cancel[1], 120);
    finger_sample(&mut s, 20, ContactPhase::Move, p_move[0], 160);
    finger_sample(&mut s, 21, ContactPhase::Move, p_move[1], 165);
    finger_frames(&mut s, 170);
    lay_out(&mut s);
    key(&mut s, "Escape", true, false, false);
    lay_out(&mut s);
    let story_after = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
        layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
        _ => panic!(),
    };
    assert_eq!(story_after, story0, "cancelled letter pinch restores story");
    assert_eq!(s.text_typing_view().unwrap().anchor, 2, "selection kept after cancelled letter pinch");
    finger_sample(&mut s, 20, ContactPhase::Up, p_move[0], 200);
    finger_sample(&mut s, 21, ContactPhase::Up, p_move[1], 210);
    finger_frames(&mut s, 215);

    let (_, _, lc_join) = s.active_letter_box().unwrap();
    let mid = surface_at(&s, [(lc_join[0][0] + lc_join[2][0]) * 0.5, (lc_join[0][1] + lc_join[2][1]) * 0.5]);
    let grab = [mid.x, mid.y];
    let dragged = [grab[0] + 45., grab[1] - 20.];
    finger_sample(&mut s, 24, ContactPhase::Down, grab, 300);
    finger_sample(&mut s, 24, ContactPhase::Move, dragged, 360);
    lay_out(&mut s);
    let (_, _, lc_live) = s.active_letter_box().unwrap();
    let [_, in_b] = quad_inside_pair(&s, lc_live);
    finger_sample(&mut s, 25, ContactPhase::Down, in_b, 950);
    let target = rotate_pair([dragged, in_b], 1.45, 16_f32.to_radians(), [10., 0.]);
    finger_sample(&mut s, 24, ContactPhase::Move, target[0], 990);
    finger_sample(&mut s, 25, ContactPhase::Move, target[1], 995);
    finger_frames(&mut s, 1000);
    lay_out(&mut s);
    finger_sample(&mut s, 24, ContactPhase::Up, target[0], 1030);
    finger_sample(&mut s, 25, ContactPhase::Up, target[1], 1040);
    finger_frames(&mut s, 1045);
    lay_out(&mut s);
    let story_j = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
        layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
        _ => panic!(),
    };
    let tr_j = story_j.treatment_at(TextRange::new(2, 2)).and_then(|t| t.transform).expect("joined letter move scaled");
    assert!(tr_j.scale_inline > 1.35, "late letter move join scales cleanly: {tr_j:?}");
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    let story_ju = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
        layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
        _ => panic!(),
    };
    assert_eq!(story_ju, story0, "joined letter move + pinch is one undo step");

    let mut balloon = typing_session();
    balloon.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut balloon, CommandId::FitCanvas);
    balloon.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut balloon, CommandId::Balloon);
    drag_canvas(&mut balloon, 10, [140., 140.], [480., 380.]);
    write(&mut balloon, "POP");
    balloon.set_typing_selection(SelectionRange { anchor: 0, ..SelectionRange::caret(CaretPos::upstream(2)) });
    let (_, _, blc) = balloon.active_letter_box().expect("letters picked in open balloon have letter box");
    let cam0 = balloon.state.camera.view();
    let bp0 = quad_inside_pair(&balloon, blc);
    pinch_pair(&mut balloon, [30, 31], bp0, &[(rotate_pair(bp0, 1.5, 15_f32.to_radians(), [10., 0.]), 180)], 100, 240);
    lay_out(&mut balloon);
    assert_eq!(balloon.state.camera.view(), cam0, "picked letters inside open balloon pinch without moving canvas");
    let (bl, bi, ..) = saved_texts(&balloon)[0];
    let bstory = match balloon.engine.document().scene().vector_layer(bl).unwrap().text_item(bi).unwrap().state() {
        layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
        _ => panic!(),
    };
    assert!(bstory.treatment_at(TextRange::new(0, 2)).and_then(|t| t.transform).is_some_and(|t| t.scale_inline > 1.35), "picked letters in balloon scaled");

    let mut bent = open_bent_for_steady_test();
    bent.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut bent, CommandId::FitCanvas);
    bent.state.settings.finger_drawing = FingerDrawing::Object;
    bent.set_typing_selection(SelectionRange { anchor: 0, ..SelectionRange::caret(CaretPos::upstream(4)) });
    let (blayer, bitem) = bent.selected_text().unwrap();
    let (_, _, blc0) = bent.active_letter_box().unwrap();
    let q0 = quad_inside_pair(&bent, blc0);
    let q_ok = rotate_pair(q0, 1.4, 0., [0., 0.]);
    let q_fold = rotate_pair(q0, 12.0, 0., [0., 350.]);
    let q_back = rotate_pair(q_fold, 1.3, 0., [0., 0.]);
    finger_sample(&mut bent, 40, ContactPhase::Down, q0[0], 100);
    finger_sample(&mut bent, 41, ContactPhase::Down, q0[1], 120);
    finger_sample(&mut bent, 40, ContactPhase::Move, q_ok[0], 160);
    finger_sample(&mut bent, 41, ContactPhase::Move, q_ok[1], 165);
    finger_frames(&mut bent, 170);
    finger_sample(&mut bent, 40, ContactPhase::Move, q_fold[0], 200);
    finger_sample(&mut bent, 41, ContactPhase::Move, q_fold[1], 205);
    finger_frames(&mut bent, 210);
    finger_sample(&mut bent, 40, ContactPhase::Move, q_back[0], 240);
    finger_sample(&mut bent, 41, ContactPhase::Move, q_back[1], 245);
    finger_frames(&mut bent, 250);
    finger_sample(&mut bent, 40, ContactPhase::Up, q_back[0], 280);
    finger_sample(&mut bent, 41, ContactPhase::Up, q_back[1], 290);
    finger_frames(&mut bent, 295);
    lay_out(&mut bent);
    let bent_story = match bent.engine.document().scene().vector_layer(blayer).unwrap().text_item(bitem).unwrap().state() {
        layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
        _ => panic!(),
    };
    let bent_tr = bent_story.treatment_at(TextRange::new(0, 1)).and_then(|t| t.transform).expect("bent letters kept valid treatment");
    assert!(bent_tr.scale_inline > 1.3 && bent_tr.scale_inline < 10.0, "bent fold-over refusal rolled back cleanly: {bent_tr:?}");
}

#[test]
fn pinch_text_distort_trial_scales_turns_cancels_and_bend_moves_canvas() {
    let mut s = open_bent_for_steady_test();
    text(&mut s, TextAction::Done);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::DistortText);
    assert!(s.text_distort_active());
    let (_, dc0) = s.active_text_distort_box().expect("distort box active");
    let dw0 = (dc0[1][0] - dc0[0][0]).hypot(dc0[1][1] - dc0[0][1]);
    let cam0 = s.state.camera.view();
    let p0 = quad_inside_pair(&s, dc0);
    pinch_pair(&mut s, [10, 11], p0, &[(rotate_pair(p0, 1.5, 20_f32.to_radians(), [25., -15.]), 180)], 100, 240);
    assert!(s.text_distort_active(), "distort trial stays open after pinch");
    assert_eq!(s.state.camera.view(), cam0, "camera stays still");
    let (_, dc1) = s.active_text_distort_box().unwrap();
    let dw1 = (dc1[1][0] - dc1[0][0]).hypot(dc1[1][1] - dc1[0][1]);
    let a0 = (dc0[1][1] - dc0[0][1]).atan2(dc0[1][0] - dc0[0][0]);
    let a1 = (dc1[1][1] - dc1[0][1]).atan2(dc1[1][0] - dc1[0][0]);
    assert!((dw1 / dw0 - 1.5).abs() < 0.06, "distort quad scaled: {dw1}/{dw0}");
    assert!(((a1 - a0) - 20_f64.to_radians()).abs() < 0.06, "distort quad turned: {}", a1 - a0);

    let h0 = surface_at(&s, dc1[1]);
    let h_to = [h0.x + 40., h0.y - 25.];
    finger_sample(&mut s, 12, ContactPhase::Down, [h0.x, h0.y], 300);
    finger_sample(&mut s, 12, ContactPhase::Move, h_to, 340);
    finger_sample(&mut s, 12, ContactPhase::Up, h_to, 380);
    finger_frames(&mut s, 385);
    let (_, dc_drag) = s.active_text_distort_box().unwrap();
    assert!((dc_drag[1][0] - dc1[1][0]).hypot(dc_drag[1][1] - dc1[1][1]) > 15., "corner drag after pinch works with refreshed to_canvas");

    let p_u0 = quad_inside_pair(&s, dc_drag);
    let p_u1 = rotate_pair(p_u0, 1.4, 0., [20., 10.]);
    finger_sample(&mut s, 14, ContactPhase::Down, p_u0[0], 450);
    finger_sample(&mut s, 15, ContactPhase::Down, p_u0[1], 470);
    finger_sample(&mut s, 14, ContactPhase::Move, p_u1[0], 510);
    finger_sample(&mut s, 15, ContactPhase::Move, p_u1[1], 515);
    finger_frames(&mut s, 520);
    assert_ne!(s.active_text_distort_box().unwrap().1, dc_drag);
    invoke(&mut s, CommandId::Undo);
    assert!(s.text_distort_active(), "Undo during live Distort pinch cancels only pinch, keeping trial open");
    assert_eq!(s.active_text_distort_box().unwrap().1, dc_drag);
    finger_sample(&mut s, 14, ContactPhase::Up, p_u1[0], 550);
    finger_sample(&mut s, 15, ContactPhase::Up, p_u1[1], 560);
    finger_frames(&mut s, 565);

    invoke(&mut s, CommandId::Undo);
    assert!(!s.text_distort_active(), "Undo after pinch lifts discards Distort trial as today");

    invoke(&mut s, CommandId::DistortText);
    let (_, dc_c0) = s.active_text_distort_box().unwrap();
    let corner0 = surface_at(&s, dc_c0[0]);
    let pulled = [corner0.x - 40., corner0.y - 30.];
    let [_, in_q] = quad_inside_pair(&s, dc_c0);
    finger_sample(&mut s, 20, ContactPhase::Down, [corner0.x, corner0.y], 650);
    finger_sample(&mut s, 20, ContactPhase::Move, pulled, 700);
    assert_ne!(s.active_text_distort_box().unwrap().1, dc_c0, "corner drag moved corner");
    finger_sample(&mut s, 21, ContactPhase::Down, in_q, 780);
    assert_eq!(s.active_text_distort_box().unwrap().1, dc_c0, "second finger within chord withdraws corner drag before pinching");
    let q_apply = rotate_pair([pulled, in_q], 1.5, 0., [10., 10.]);
    finger_sample(&mut s, 20, ContactPhase::Move, q_apply[0], 820);
    finger_sample(&mut s, 21, ContactPhase::Move, q_apply[1], 825);
    finger_frames(&mut s, 830);
    let (layer, item) = s.selected_text().unwrap();
    let pl_before = s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().placement;
    shape(&mut s, TextShapeAction::Apply);
    assert!(!s.text_distort_active(), "Apply commits Distort pinch and closes trial");
    let pl_after = s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().placement;
    assert!(affine_scale_angle(pl_after).0 > affine_scale_angle(pl_before).0 * 1.35, "Applied Distort kept pinched scale");
    finger_sample(&mut s, 20, ContactPhase::Up, q_apply[0], 860);
    finger_sample(&mut s, 21, ContactPhase::Up, q_apply[1], 870);
    finger_frames(&mut s, 875);

    invoke(&mut s, CommandId::DistortText);
    s.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
    let (_, dc_h) = s.active_text_distort_box().unwrap();
    let cam_h0 = s.state.camera.view();
    let ph0 = quad_inside_pair(&s, dc_h);
    pinch_pair(&mut s, [30, 31], ph0, &[(rotate_pair(ph0, 1.5, 0., [20., 10.]), 1080)], 1000, 1140);
    assert_eq!(s.active_text_distort_box().unwrap().1, dc_h, "Hand mode leaves Distort to canvas");
    assert_ne!(s.state.camera.view(), cam_h0);
    shape(&mut s, TextShapeAction::Cancel);

    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::BendText);
    assert!(!s.text_distort_active(), "BendText is not a pinch target");
    let cam_b0 = s.state.camera.view();
    let pb0 = [[720., 460.], [880., 460.]];
    pinch_pair(&mut s, [40, 41], pb0, &[(rotate_pair(pb0, 1.5, 0., [20., 10.]), 1280)], 1200, 1340);
    assert_ne!(s.state.camera.view(), cam_b0, "two fingers in BendText move canvas");
}

#[test]
fn pinch_open_text_close_short_text_monotonic_shrink_and_redo_block() {
    let mut s = open_box_for_steady_test("Hello", TextFlow::Horizontal, [180., 200.], [480., 320.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let (layer, item) = s.selected_text().unwrap();
    let pl0 = open_text_placement(&s);
    let p0 = text_inside_pair(&s);
    let p1 = rotate_pair(p0, 1.5, 18_f32.to_radians(), [20., -10.]);
    finger_sample(&mut s, 10, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 11, ContactPhase::Down, p0[1], 120);
    finger_sample(&mut s, 10, ContactPhase::Move, p1[0], 160);
    finger_sample(&mut s, 11, ContactPhase::Move, p1[1], 165);
    finger_frames(&mut s, 170);
    assert_ne!(open_text_placement(&s), pl0);
    text(&mut s, TextAction::New);
    let pl1 = s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().placement;
    assert!(affine_scale_angle(pl1).0 > affine_scale_angle(pl0).0 * 1.35, "non-Done close commits live pinch");
    finger_sample(&mut s, 10, ContactPhase::Up, p1[0], 200);
    finger_sample(&mut s, 11, ContactPhase::Up, p1[1], 210);
    finger_frames(&mut s, 215);
    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::Undo);
    let pl_undo = s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().placement;
    assert_eq!(pl_undo, pl0, "Undo after non-Done close restores pre-pinch placement");

    let mut s = open_box_for_steady_test("Hello world", TextFlow::Horizontal, [180., 200.], [520., 320.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let p_short = text_inside_pair(&s);
    assert_eq!(s.text_typing_view().unwrap().caret, 11);
    finger_sample(&mut s, 20, ContactPhase::Down, p_short[0], 100);
    finger_sample(&mut s, 20, ContactPhase::Move, [p_short[0][0] + 15., p_short[0][1]], 115);
    for _ in 0..6 {
        text(&mut s, TextAction::Erase { forward: false, span: TextSpan::Letter });
    }
    lay_out(&mut s);
    let before_f2 = s.text_typing_view().unwrap();
    assert!(before_f2.words.len() < 11, "backspaces shortened text: {:?}", before_f2.words);
    finger_sample(&mut s, 21, ContactPhase::Down, p_short[1], 140);
    let view = s.text_typing_view().unwrap();
    assert_eq!((&view.words, view.anchor, view.caret), (&before_f2.words, before_f2.anchor, before_f2.caret), "shortened text keeps valid caret instead of restoring past end");
    assert!(view.caret <= view.words.len() as u32);
    finger_sample(&mut s, 20, ContactPhase::Up, p_short[0], 180);
    finger_sample(&mut s, 21, ContactPhase::Up, p_short[1], 190);
    finger_frames(&mut s, 195);

    let mut s = open_box_for_steady_test("TINY", TextFlow::Horizontal, [200., 200.], [300., 260.], 24.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let (_, c100) = s.active_text_box().unwrap();
    let mid = surface_at(&s, [(c100[0][0] + c100[2][0]) * 0.5, (c100[0][1] + c100[2][1]) * 0.5]);
    let p_start = [[mid.x - 50., mid.y], [mid.x + 50., mid.y]];
    finger_sample(&mut s, 30, ContactPhase::Down, p_start[0], 100);
    finger_sample(&mut s, 31, ContactPhase::Down, p_start[1], 120);
    let mut prev_scale = affine_scale_angle(open_text_placement(&s)).0;
    for step in 1..=10 {
        let target_scale = 0.03_f32.powf(step as f32 / 10.0);
        let q = rotate_pair(p_start, target_scale, 0., [0., 0.]);
        let t = 140 + step * 30;
        finger_sample(&mut s, 30, ContactPhase::Move, q[0], t);
        finger_sample(&mut s, 31, ContactPhase::Move, q[1], t + 5);
        finger_frames(&mut s, t + 10);
        let cur = affine_scale_angle(open_text_placement(&s)).0;
        assert!(cur <= prev_scale + 1e-6, "step {step} scale must fall monotonically: {cur} > {prev_scale}");
        prev_scale = cur;
    }
    assert!((0.01..0.05).contains(&prev_scale), "100 px text shrank cleanly to ~3%: {prev_scale}");
    let q_end = rotate_pair(p_start, 0.03, 0., [0., 0.]);
    finger_sample(&mut s, 30, ContactPhase::Up, q_end[0], 500);
    finger_sample(&mut s, 31, ContactPhase::Up, q_end[1], 510);
    finger_frames(&mut s, 515);

    let mut s = open_box_for_steady_test("ABC", TextFlow::Horizontal, [180., 200.], [480., 320.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    write(&mut s, "D");
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "ABC");
    assert!(s.command(CommandId::Redo).enabled);
    let pr0 = text_inside_pair(&s);
    let pr1 = rotate_pair(pr0, 1.5, 10_f32.to_radians(), [15., 0.]);
    finger_sample(&mut s, 40, ContactPhase::Down, pr0[0], 100);
    finger_sample(&mut s, 41, ContactPhase::Down, pr0[1], 120);
    finger_sample(&mut s, 40, ContactPhase::Move, pr1[0], 160);
    finger_sample(&mut s, 41, ContactPhase::Move, pr1[1], 165);
    finger_frames(&mut s, 170);
    assert!(!s.command(CommandId::Redo).enabled, "Redo is disabled during live open-text pinch");
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::Redo }).is_err(), "Redo is refused during live open-text pinch");
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "ABC");
    key(&mut s, "Escape", true, false, false);
    assert!(s.command(CommandId::Redo).enabled, "Redo returns after cancelling pinch");
    invoke(&mut s, CommandId::Redo);
    lay_out(&mut s);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "ABCD");
    finger_sample(&mut s, 40, ContactPhase::Up, pr1[0], 220);
    finger_sample(&mut s, 41, ContactPhase::Up, pr1[1], 230);
    finger_frames(&mut s, 235);
}

#[test]
fn pinch_rule_a_finger_waits_for_slop_and_preserves_drop_recovery() {
    let mut s = open_box_for_steady_test("前", TextFlow::Horizontal, [180., 200.], [540., 340.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let preedit = TextWrite { preedit: Some("日本語".into()), preedit_cursor: Some(["日本語".len() as u32; 2]), ..TextWrite::default() };
    text(&mut s, TextAction::Write { write: preedit.clone() });
    let view0 = s.text_typing_view().unwrap();
    let pl0 = open_text_placement(&s);
    let p0 = text_inside_pair(&s);
    let drifted = [p0[0][0] + 5., p0[0][1]];
    finger_sample(&mut s, 10, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 10, ContactPhase::Move, drifted, 130);
    assert!(s.text_typing_view().unwrap().composing, "5 pt drift stays below 8 pt contact slop and keeps composing");
    assert_eq!(s.text_typing_view().unwrap().reset_seq, view0.reset_seq);
    finger_sample(&mut s, 11, ContactPhase::Down, p0[1], 180);
    let p1 = rotate_pair([drifted, p0[1]], 1.5, 0., [0., 0.]);
    finger_sample(&mut s, 10, ContactPhase::Move, p1[0], 210);
    finger_sample(&mut s, 11, ContactPhase::Move, p1[1], 215);
    finger_frames(&mut s, 220);
    finger_sample(&mut s, 10, ContactPhase::Up, p1[0], 250);
    finger_sample(&mut s, 11, ContactPhase::Up, p1[1], 260);
    finger_frames(&mut s, 265);
    assert!(s.text_typing_view().unwrap().composing, "pinch after 5 pt drift keeps composing open");
    assert_eq!(s.text_typing_view().unwrap().reset_seq, view0.reset_seq);
    assert!(affine_scale_angle(open_text_placement(&s)).0 > affine_scale_angle(pl0).0 * 1.35);

    let mut s = typing_session();
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut s, CommandId::NewText);
    text(&mut s, TextAction::Write { write: preedit });
    text(&mut s, TextAction::Write { write: TextWrite::default() });
    std::thread::sleep(std::time::Duration::from_millis(100));
    let blank = surface_at(&s, [20., 20.]);
    finger_sample(&mut s, 20, ContactPhase::Down, [blank.x, blank.y], 100);
    std::thread::sleep(std::time::Duration::from_millis(130));
    finger_sample(&mut s, 20, ContactPhase::Up, [blank.x, blank.y], 230);
    finger_frames(&mut s, 235);
    assert!(!s.typing.open(), "outside tap closes text");
    assert_eq!(saved_texts(&s).first().map(|t| t.2.text.as_ref()), Some("日本語"), "drop recovery decided at Down survives lift past 200 ms");
}

#[test]
fn pinch_rule_b_snapshot_restores_style_queue_empty_box_and_late_layout() {
    let mut s = open_box_for_steady_test("Hello world", TextFlow::Horizontal, [180., 200.], [540., 320.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let p_q = text_inside_pair(&s);
    s.dispatch(UiAction::Text { action: TextAction::Write { write: TextWrite::text("a") } }).unwrap();
    assert!(s.take_text_layout().is_some(), "layout for 'a' is outstanding");
    finger_sample(&mut s, 10, ContactPhase::Down, p_q[0], 100);
    finger_sample(&mut s, 10, ContactPhase::Move, [p_q[0][0] + 20., p_q[0][1]], 120);
    s.dispatch(UiAction::Text { action: TextAction::Write { write: TextWrite::text("b") } }).unwrap();
    finger_sample(&mut s, 11, ContactPhase::Down, p_q[1], 150);
    finger_sample(&mut s, 10, ContactPhase::Up, [p_q[0][0] + 20., p_q[0][1]], 180);
    finger_sample(&mut s, 11, ContactPhase::Up, p_q[1], 190);
    finger_frames(&mut s, 195);
    lay_out(&mut s);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "Hello worldab", "withdrawing finger removes only its Reach and keeps queued 'b'");

    let mut s = open_box_for_steady_test("Hello", TextFlow::Horizontal, [180., 200.], [520., 320.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    text(&mut s, TextAction::Look { look: TextLook::Bold(true) });
    assert!(s.text_typing_view().unwrap().bold);
    let p_s = text_inside_pair(&s);
    finger_sample(&mut s, 12, ContactPhase::Down, p_s[0], 100);
    finger_sample(&mut s, 12, ContactPhase::Move, [p_s[0][0] + 15., p_s[0][1]], 120);
    finger_sample(&mut s, 13, ContactPhase::Down, p_s[1], 150);
    let p_s1 = rotate_pair([[p_s[0][0] + 15., p_s[0][1]], p_s[1]], 1.4, 0., [0., 0.]);
    finger_sample(&mut s, 12, ContactPhase::Move, p_s1[0], 180);
    finger_sample(&mut s, 13, ContactPhase::Move, p_s1[1], 185);
    finger_frames(&mut s, 190);
    finger_sample(&mut s, 12, ContactPhase::Up, p_s1[0], 220);
    finger_sample(&mut s, 13, ContactPhase::Up, p_s1[1], 230);
    finger_frames(&mut s, 235);
    assert!(s.text_typing_view().unwrap().bold, "next-letter style survives withdrawn finger");
    write(&mut s, "!");
    let story = &saved_texts(&s)[0].2;
    assert_ne!(letter_style(story, 5), letter_style(story, 0), "typed letter uses preserved next-letter bold style");

    let mut s = typing_session();
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::Text);
    drag_text(&mut s, 10, layer_engine::ToolKind::Mouse, &[[160., 180.], [340., 240.], [520., 300.]]);
    let (_, ec0) = s.active_text_box().unwrap();
    let w0 = (ec0[1][0] - ec0[0][0]).hypot(ec0[1][1] - ec0[0][1]);
    let right_handle = surface_at(&s, [(ec0[1][0] + ec0[2][0]) * 0.5, (ec0[1][1] + ec0[2][1]) * 0.5]);
    let pulled = [right_handle.x - 120., right_handle.y];
    let [in_e, _] = text_inside_pair(&s);
    finger_sample(&mut s, 20, ContactPhase::Down, [right_handle.x, right_handle.y], 100);
    finger_sample(&mut s, 20, ContactPhase::Move, pulled, 140);
    lay_out(&mut s);
    finger_sample(&mut s, 21, ContactPhase::Down, in_e, 200);
    let q_e = rotate_pair([pulled, in_e], 1.5, 0., [0., 0.]);
    finger_sample(&mut s, 20, ContactPhase::Move, q_e[0], 240);
    finger_sample(&mut s, 21, ContactPhase::Move, q_e[1], 245);
    finger_frames(&mut s, 250);
    finger_sample(&mut s, 20, ContactPhase::Cancel, q_e[0], 280);
    finger_sample(&mut s, 21, ContactPhase::Cancel, q_e[1], 290);
    lay_out(&mut s);
    let (_, ec_after) = s.active_text_box().unwrap();
    let w_after = (ec_after[1][0] - ec_after[0][0]).hypot(ec_after[1][1] - ec_after[0][1]);
    assert!((w_after - w0).abs() < 2., "cancelled pinch on empty box restores pre-side-drag width: {w_after} vs {w0}");

    let mut s = open_box_for_steady_test("Hello world", TextFlow::Horizontal, [180., 200.], [520., 320.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let pl0 = open_text_placement(&s);
    let (_, c0) = s.active_text_box().unwrap();
    let rh = surface_at(&s, [(c0[1][0] + c0[2][0]) * 0.5, (c0[1][1] + c0[2][1]) * 0.5]);
    let pulled = [rh.x - 90., rh.y];
    let [in_p, _] = text_inside_pair(&s);
    finger_sample(&mut s, 30, ContactPhase::Down, [rh.x, rh.y], 100);
    finger_sample(&mut s, 30, ContactPhase::Move, pulled, 140);
    let old_job = s.take_text_layout().expect("side resize layout in flight");
    finger_sample(&mut s, 31, ContactPhase::Down, in_p, 200);
    s.finish_text_layout(old_job.run()).unwrap();
    let q_p = rotate_pair([pulled, in_p], 1.5, 0., [0., 0.]);
    finger_sample(&mut s, 30, ContactPhase::Move, q_p[0], 240);
    finger_sample(&mut s, 31, ContactPhase::Move, q_p[1], 245);
    finger_frames(&mut s, 250);
    finger_sample(&mut s, 30, ContactPhase::Up, q_p[0], 280);
    finger_sample(&mut s, 31, ContactPhase::Up, q_p[1], 290);
    finger_frames(&mut s, 295);
    assert!(affine_scale_angle(open_text_placement(&s)).0 > affine_scale_angle(pl0).0 * 1.35);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(open_text_placement(&s), pl0, "first Undo restores placement");
    assert!(!s.command(CommandId::Undo).enabled, "late side layout did not insert phantom Undo step");
}

#[test]
fn pinch_rule_c_typing_commits_pinch_save_refuses_and_late_layout_dropped() {
    use layer_core::authored::text::TextRange;
    use layer_text::{CaretPos, SelectionRange};

    let mut s = open_box_for_steady_test("Hello", TextFlow::Horizontal, [180., 200.], [520., 320.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let pl0 = open_text_placement(&s);
    let p0 = text_inside_pair(&s);
    let p1 = rotate_pair(p0, 1.5, 15_f32.to_radians(), [15., 0.]);
    finger_sample(&mut s, 10, ContactPhase::Down, p0[0], 100);
    finger_sample(&mut s, 11, ContactPhase::Down, p0[1], 120);
    finger_sample(&mut s, 10, ContactPhase::Move, p1[0], 160);
    finger_sample(&mut s, 11, ContactPhase::Move, p1[1], 165);
    finger_frames(&mut s, 170);
    assert!(!s.command(CommandId::SaveDocument).enabled, "Save is disabled during live text pinch");
    assert!(s.capture_session().is_err(), "capture_session refuses live text pinch preview");
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).is_err());
    s.fonts_arrived();
    assert!(s.take_text_layout().is_none(), "no text layout asked while typing.pinch is set");
    s.input(UiInput::Pointer { id: 90, phase: ContactPhase::Down, kind: PointerKind::Pen, button: PointerButton::Primary, position: p0[0], time_ns: 200_000_000 }).unwrap();
    s.input(UiInput::Pointer { id: 90, phase: ContactPhase::Up, kind: PointerKind::Pen, button: PointerButton::Primary, position: p0[0], time_ns: 210_000_000 }).unwrap();
    assert_ne!(open_text_placement(&s), pl0);
    assert!(s.command(CommandId::SaveDocument).enabled);
    assert!(s.capture_session().is_ok());
    invoke(&mut s, CommandId::Undo);
    assert_eq!(open_text_placement(&s), pl0);

    let mut s = open_box_for_steady_test("KRAKOOM", TextFlow::Horizontal, [180., 200.], [560., 340.], 48.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    s.set_typing_selection(SelectionRange { anchor: 2, ..SelectionRange::caret(CaretPos::upstream(4)) });
    let (layer, item) = s.selected_text().unwrap();
    let (_, _, lc0) = s.active_letter_box().unwrap();
    let lp0 = quad_inside_pair(&s, lc0);
    let lp1 = rotate_pair(lp0, 1.5, 0., [0., 0.]);
    finger_sample(&mut s, 20, ContactPhase::Down, lp0[0], 100);
    finger_sample(&mut s, 21, ContactPhase::Down, lp0[1], 120);
    finger_sample(&mut s, 20, ContactPhase::Move, lp1[0], 160);
    finger_sample(&mut s, 21, ContactPhase::Move, lp1[1], 165);
    finger_frames(&mut s, 170);
    lay_out(&mut s);
    write(&mut s, "X");
    finger_sample(&mut s, 20, ContactPhase::Up, lp1[0], 210);
    finger_sample(&mut s, 21, ContactPhase::Up, lp1[1], 220);
    finger_frames(&mut s, 225);
    lay_out(&mut s);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "KRXOOM", "typing X ends letter pinch and keeps X");
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "KRAKOOM");
    let story_scaled = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
        layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
        _ => panic!(),
    };
    assert!(story_scaled.treatment_at(TextRange::new(2, 2)).and_then(|t| t.transform).is_some_and(|t| t.scale_inline > 1.35), "Undo 1 keeps scaled letters");
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    let story_plain = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
        layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
        _ => panic!(),
    };
    assert!(story_plain.treatment_at(TextRange::new(2, 2)).is_none(), "Undo 2 restores unscaled letters");

    let mut s = open_box_for_steady_test("Hello", TextFlow::Horizontal, [180., 200.], [520., 320.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let pl_b0 = open_text_placement(&s);
    let (_, bc0) = s.active_text_box().unwrap();
    let top = surface_at(&s, [(bc0[0][0] + bc0[1][0]) * 0.5, bc0[0][1] - 3.]);
    let grab = [top.x, top.y];
    let dragged = [grab[0] + 60., grab[1] - 20.];
    finger_sample(&mut s, 30, ContactPhase::Down, grab, 100);
    finger_sample(&mut s, 30, ContactPhase::Move, dragged, 150);
    let [_, in_b] = text_inside_pair(&s);
    finger_sample(&mut s, 31, ContactPhase::Down, in_b, 800);
    let qb = rotate_pair([dragged, in_b], 1.5, 0., [0., 0.]);
    finger_sample(&mut s, 30, ContactPhase::Move, qb[0], 840);
    finger_sample(&mut s, 31, ContactPhase::Move, qb[1], 845);
    finger_frames(&mut s, 850);
    s.dispatch(UiAction::Text { action: TextAction::Write { write: TextWrite::text("!") } }).unwrap();
    finger_sample(&mut s, 30, ContactPhase::Up, qb[0], 880);
    finger_sample(&mut s, 31, ContactPhase::Up, qb[1], 890);
    finger_frames(&mut s, 895);
    lay_out(&mut s);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "Hello!");
    let pl_b1 = open_text_placement(&s);
    assert!(affine_scale_angle(pl_b1).0 > affine_scale_angle(pl_b0).0 * 1.35);
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "Hello");
    assert_eq!(open_text_placement(&s), pl_b1, "Undo 1 removes only '!'");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(open_text_placement(&s), pl_b0, "Undo 2 removes joined border+pinch together");
}

#[test]
fn pinch_rule_d_distort_corner_hold_does_not_open_eyedropper() {
    let mut s = open_bent_for_steady_test();
    text(&mut s, TextAction::Done);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::DistortText);
    let (_, dc0) = s.active_text_distort_box().unwrap();
    let corner0 = surface_at(&s, dc0[0]);
    let pull1 = [corner0.x - 15., corner0.y - 10.];
    let pull2 = [corner0.x - 50., corner0.y - 35.];
    finger_sample(&mut s, 10, ContactPhase::Down, [corner0.x, corner0.y], 100);
    finger_sample(&mut s, 10, ContactPhase::Move, pull1, 130);
    let (_, dc_mid) = s.active_text_distort_box().unwrap();
    assert_ne!(dc_mid, dc0);
    finger_frames(&mut s, 400);
    finger_frames(&mut s, 750);
    assert!(s.color_picker_overlay().is_none() && s.eyedropper.picking.previous.is_none(), "holding a Distort corner never opens eyedropper");
    assert_eq!(s.active_text_distort_box().unwrap().1, dc_mid, "corner drag stays active through 600 ms pause");
    finger_sample(&mut s, 10, ContactPhase::Move, pull2, 780);
    finger_sample(&mut s, 10, ContactPhase::Up, pull2, 810);
    finger_frames(&mut s, 815);
    let (_, dc_end) = s.active_text_distort_box().unwrap();
    assert!((dc_end[0][0] - dc0[0][0]).hypot(dc_end[0][1] - dc0[0][1]) > 25., "continued drag after hold reaches final spot");
}

#[test]
fn pinch_single_fixes_finished_mark_own_step_and_letter_pinch_keeps_keyboard() {
    use layer_text::{CaretPos, SelectionRange};

    let mut s = open_box_for_steady_test("Hello", TextFlow::Horizontal, [180., 200.], [520., 320.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let preedit = TextWrite { preedit: Some("世界".into()), preedit_cursor: Some(["世界".len() as u32; 2]), ..TextWrite::default() };
    text(&mut s, TextAction::Write { write: preedit });
    let [tap_pt, _] = text_inside_pair(&s);
    finger_sample(&mut s, 10, ContactPhase::Down, tap_pt, 100);
    finger_sample(&mut s, 10, ContactPhase::Up, tap_pt, 130);
    finger_frames(&mut s, 135);
    lay_out(&mut s);
    assert!(!s.text_typing_view().unwrap().composing);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "Hello世界");
    let pl0 = open_text_placement(&s);
    let p0 = text_inside_pair(&s);
    pinch_pair(&mut s, [12, 13], p0, &[(rotate_pair(p0, 1.5, 0., [15., 0.]), 1080)], 1000, 1140);
    assert!(affine_scale_angle(open_text_placement(&s)).0 > affine_scale_angle(pl0).0 * 1.35);
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_eq!(open_text_placement(&s), pl0, "Undo removes pinch");
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "Hello世界", "finished marked word stays in its own step on Undo");

    let mut s = open_box_for_steady_test("KRAKOOM", TextFlow::Horizontal, [180., 200.], [560., 340.], 48.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.set_device_class(DeviceClass::Tablet);
    s.state.phone.keyboard = 300.;
    s.state.settings.finger_drawing = FingerDrawing::Object;
    s.set_typing_selection(SelectionRange { anchor: 2, ..SelectionRange::caret(CaretPos::upstream(4)) });
    let (_, _, lc0) = s.active_letter_box().unwrap();
    let lp0 = quad_inside_pair(&s, lc0);
    pinch_pair(&mut s, [20, 21], lp0, &[(rotate_pair(lp0, 1.5, 10_f32.to_radians(), [0., 0.]), 180)], 100, 240);
    lay_out(&mut s);
    assert!(s.text_typing_view().unwrap().keyboard, "letter pinch keeps on-screen keyboard open");
    assert!(s.letter_box().is_some(), "letter pinch keeps released letter box");
}

#[test]
fn pinch_step3c_slop_unit_last_pos_grip_hold_dropped_orders_and_letter_settle() {
    use layer_core::authored::text::TextRange;
    use layer_text::{CaretPos, SelectionRange};

    let set_scale2 = |s: &mut UiSession<Recorder>| {
        s.set_viewport([1600., 1000.], [3200, 2000]).unwrap();
        s.state.camera.zoom = 2.0;
        s.state.camera.revision += 1;
        let mut p = s.touch_policy();
        p.slop *= 2.0;
        s.set_touch_policy(p).unwrap();
    };
    let box_width = |s: &UiSession<Recorder>| {
        let (_, c) = s.active_text_box().unwrap();
        (c[1][0] - c[0][0]).hypot(c[1][1] - c[0][1])
    };

    let mut s = open_box_for_steady_test("Wide words wrap here", TextFlow::Horizontal, [180., 200.], [460., 320.], 32.);
    set_scale2(&mut s);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let w0 = box_width(&s);
    let (_, c0) = s.active_text_box().unwrap();
    let rh = surface_at(&s, [(c0[1][0] + c0[2][0]) * 0.5, (c0[1][1] + c0[2][1]) * 0.5]);
    finger_sample(&mut s, 1, ContactPhase::Down, [rh.x, rh.y], 100);
    finger_sample(&mut s, 1, ContactPhase::Move, [rh.x - 24., rh.y], 130);
    finger_sample(&mut s, 1, ContactPhase::Up, [rh.x - 24., rh.y], 160);
    finger_frames(&mut s, 165);
    lay_out(&mut s);
    assert!((w0 - box_width(&s) - 12.).abs() < 2., "scale 2: 12 pt side drag resizes box: {} -> {}", w0, box_width(&s));

    let pl0 = open_text_placement(&s);
    let (_, c1) = s.active_text_box().unwrap();
    let top = surface_at(&s, [(c1[0][0] + c1[1][0]) * 0.5, c1[0][1] - 3.]);
    finger_sample(&mut s, 2, ContactPhase::Down, [top.x, top.y], 250);
    finger_sample(&mut s, 2, ContactPhase::Move, [top.x + 24., top.y], 280);
    finger_sample(&mut s, 2, ContactPhase::Up, [top.x + 24., top.y], 310);
    finger_frames(&mut s, 315);
    assert!((open_text_placement(&s).0[4] - pl0.0[4] - 12.).abs() < 2., "scale 2: 12 pt border drag moves text");

    let mut s = open_box_for_steady_test("KRAKOOM", TextFlow::Horizontal, [180., 200.], [560., 340.], 48.);
    set_scale2(&mut s);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let [tap_l, _] = text_inside_pair(&s);
    finger_sample(&mut s, 29, ContactPhase::Down, tap_l, 50);
    finger_sample(&mut s, 29, ContactPhase::Up, tap_l, 70);
    finger_frames(&mut s, 75);
    s.set_typing_selection(SelectionRange { anchor: 2, ..SelectionRange::caret(CaretPos::upstream(4)) });
    let (layer, item) = s.selected_text().unwrap();
    let (dir, corner) = s.letter_box().unwrap().resize_handles().next().unwrap();
    let cp = surface_at(&s, corner);
    let dx = if dir[0] > 0.5 { 24. } else { -24. };
    finger_sample(&mut s, 3, ContactPhase::Down, [cp.x, cp.y], 100);
    finger_sample(&mut s, 3, ContactPhase::Move, [cp.x + dx, cp.y], 130);
    finger_sample(&mut s, 3, ContactPhase::Up, [cp.x + dx, cp.y], 160);
    finger_frames(&mut s, 165);
    lay_out(&mut s);
    let story_l = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
        layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
        _ => panic!(),
    };
    assert!(story_l.treatment_at(TextRange::new(2, 2)).and_then(|t| t.transform).is_some_and(|t| t.scale_inline > 1.05), "scale 2: 12 pt letter handle drag scales letters");

    let mut s = open_bent_for_steady_test();
    text(&mut s, TextAction::Done);
    set_scale2(&mut s);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    invoke(&mut s, CommandId::DistortText);
    let (_, dc0) = s.active_text_distort_box().unwrap();
    let dp = surface_at(&s, dc0[0]);
    finger_sample(&mut s, 4, ContactPhase::Down, [dp.x, dp.y], 100);
    finger_sample(&mut s, 4, ContactPhase::Move, [dp.x - 24., dp.y - 24.], 130);
    finger_frames(&mut s, 750);
    assert!(s.color_picker_overlay().is_none() && s.eyedropper.picking.previous.is_none(), "scale 2: Distort corner drag hold keeps picker closed");
    finger_sample(&mut s, 4, ContactPhase::Up, [dp.x - 24., dp.y - 24.], 780);
    finger_frames(&mut s, 785);
    let (_, dc1) = s.active_text_distort_box().unwrap();
    assert!((dc1[0][0] - dc0[0][0]).hypot(dc1[0][1] - dc0[0][1]) > 10., "scale 2: 12 pt Distort corner drag moves corner");

    let mut s = open_box_for_steady_test("Wide words wrap here", TextFlow::Horizontal, [180., 200.], [460., 320.], 32.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    s.state.camera.zoom = 1.0;
    s.state.camera.revision += 1;
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let w_last0 = box_width(&s);
    let (_, c_last) = s.active_text_box().unwrap();
    let rh_last = surface_at(&s, [(c_last[1][0] + c_last[2][0]) * 0.5, (c_last[1][1] + c_last[2][1]) * 0.5]);
    finger_sample(&mut s, 5, ContactPhase::Down, [rh_last.x, rh_last.y], 100);
    finger_sample(&mut s, 5, ContactPhase::Move, [rh_last.x - 4., rh_last.y], 120);
    finger_sample(&mut s, 5, ContactPhase::Up, [rh_last.x - 14., rh_last.y], 150);
    finger_frames(&mut s, 155);
    lay_out(&mut s);
    assert!((w_last0 - box_width(&s) - 14.).abs() < 2., "Up at 14 pt resolves side handle drag: {} -> {}", w_last0, box_width(&s));

    let mut s = open_box_for_steady_test("one two three", TextFlow::Horizontal, [180., 200.], [560., 320.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    s.state.camera.zoom = 1.0;
    s.state.camera.revision += 1;
    s.state.settings.finger_drawing = FingerDrawing::Object;
    let (_, cg) = s.active_text_box().unwrap();
    let mid_word = surface_at(&s, [cg[0][0] + 25., cg[0][1] + 25.]);
    finger_sample(&mut s, 6, ContactPhase::Down, [mid_word.x, mid_word.y], 100);
    finger_sample(&mut s, 6, ContactPhase::Up, [mid_word.x, mid_word.y], 120);
    finger_sample(&mut s, 7, ContactPhase::Down, [mid_word.x, mid_word.y], 160);
    finger_sample(&mut s, 7, ContactPhase::Up, [mid_word.x, mid_word.y], 180);
    finger_frames(&mut s, 185);
    lay_out(&mut s);
    let end_before = s.text_typing_view().unwrap().caret;
    assert!(end_before < 10, "selected first word before extending: {end_before}");
    let end_grip = s.letter_box().unwrap().grip(true).expect("touch selection shows end grip");
    let gp = surface_at(&s, end_grip);
    let pause = (canvas_hold_ns(&s) / 1_000_000) + 150;
    finger_sample(&mut s, 8, ContactPhase::Down, [gp.x, gp.y], 300);
    finger_frames(&mut s, 302);
    for dt in (60..=pause).step_by(60) { finger_frames(&mut s, 300 + dt); }
    assert!(s.color_picker_overlay().is_none() && s.eyedropper.picking.previous.is_none(), "holding selection grip never starts eyedropper");
    finger_sample(&mut s, 8, ContactPhase::Move, [gp.x + 120., gp.y], 300 + pause + 30);
    finger_sample(&mut s, 8, ContactPhase::Up, [gp.x + 120., gp.y], 300 + pause + 60);
    finger_frames(&mut s, 300 + pause + 65);
    lay_out(&mut s);
    assert!(s.text_typing_view().unwrap().caret > end_before, "dragging selection grip after 600 ms hold extends selection");

    let preedit = |w: &str| TextWrite { preedit: Some(w.into()), preedit_cursor: Some([w.len() as u32; 2]), ..TextWrite::default() };

    let mut s = typing_session();
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut s, CommandId::NewText);
    text(&mut s, TextAction::Write { write: preedit("日本語") });
    let blank = surface_at(&s, [20., 20.]);
    finger_sample(&mut s, 10, ContactPhase::Down, [blank.x, blank.y], 100);
    text(&mut s, TextAction::Write { write: TextWrite::default() });
    finger_sample(&mut s, 10, ContactPhase::Up, [blank.x, blank.y], 150);
    finger_frames(&mut s, 155);
    assert!(!s.typing.open(), "outside tap closes text after post-Down empty update");
    assert_eq!(saved_texts(&s).first().map(|t| t.2.text.as_ref()), Some("日本語"), "empty update after Down finishes word for outside tap");

    let mut s = open_box_for_steady_test("前", TextFlow::Horizontal, [180., 200.], [540., 340.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    text(&mut s, TextAction::Write { write: preedit("日本語") });
    let pl_p1 = open_text_placement(&s);
    let pp1 = text_inside_pair(&s);
    finger_sample(&mut s, 11, ContactPhase::Down, pp1[0], 100);
    text(&mut s, TextAction::Write { write: TextWrite::default() });
    finger_sample(&mut s, 12, ContactPhase::Down, pp1[1], 140);
    let pp1_end = rotate_pair(pp1, 1.5, 0., [0., 0.]);
    finger_sample(&mut s, 11, ContactPhase::Move, pp1_end[0], 180);
    finger_sample(&mut s, 12, ContactPhase::Move, pp1_end[1], 185);
    finger_frames(&mut s, 190);
    finger_sample(&mut s, 11, ContactPhase::Up, pp1_end[0], 220);
    finger_sample(&mut s, 12, ContactPhase::Up, pp1_end[1], 230);
    finger_frames(&mut s, 235);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "前日本語", "empty update while Pending finishes word for pinch");
    assert!(affine_scale_angle(open_text_placement(&s)).0 > affine_scale_angle(pl_p1).0 * 1.35);

    let mut s = open_box_for_steady_test("前", TextFlow::Horizontal, [180., 200.], [540., 340.], 36.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    text(&mut s, TextAction::Write { write: preedit("漢字") });
    let pl_p2 = open_text_placement(&s);
    let pp2 = text_inside_pair(&s);
    finger_sample(&mut s, 13, ContactPhase::Down, pp2[0], 100);
    finger_sample(&mut s, 14, ContactPhase::Down, pp2[1], 120);
    text(&mut s, TextAction::Write { write: TextWrite::default() });
    let pp2_end = rotate_pair(pp2, 1.5, 0., [0., 0.]);
    finger_sample(&mut s, 13, ContactPhase::Move, pp2_end[0], 160);
    finger_sample(&mut s, 14, ContactPhase::Move, pp2_end[1], 165);
    finger_frames(&mut s, 170);
    finger_sample(&mut s, 13, ContactPhase::Up, pp2_end[0], 200);
    finger_sample(&mut s, 14, ContactPhase::Up, pp2_end[1], 210);
    finger_frames(&mut s, 215);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "前漢字", "empty update during live pinch finishes word without killing pinch");
    assert!(affine_scale_angle(open_text_placement(&s)).0 > affine_scale_angle(pl_p2).0 * 1.35);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(open_text_placement(&s), pl_p2);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "前漢字");

    let mut s = open_box_for_steady_test("KRAKOOM", TextFlow::Horizontal, [180., 200.], [560., 340.], 48.);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.state.settings.finger_drawing = FingerDrawing::Object;
    s.set_typing_selection(SelectionRange { anchor: 2, ..SelectionRange::caret(CaretPos::upstream(4)) });
    let (layer, item) = s.selected_text().unwrap();
    let (_, _, lc0) = s.active_letter_box().unwrap();
    let lp0 = quad_inside_pair(&s, lc0);
    let lp1 = rotate_pair(lp0, 1.5, 0., [0., 0.]);
    finger_sample(&mut s, 20, ContactPhase::Down, lp0[0], 100);
    finger_sample(&mut s, 21, ContactPhase::Down, lp0[1], 120);
    finger_sample(&mut s, 20, ContactPhase::Move, lp1[0], 160);
    finger_sample(&mut s, 21, ContactPhase::Move, lp1[1], 165);
    write(&mut s, "X");
    finger_sample(&mut s, 20, ContactPhase::Up, lp1[0], 200);
    finger_sample(&mut s, 21, ContactPhase::Up, lp1[1], 210);
    finger_frames(&mut s, 215);
    lay_out(&mut s);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "KRXOOM");
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_eq!(s.text_typing_view().unwrap().words.as_ref(), "KRAKOOM");
    let story_scaled = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
        layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
        _ => panic!(),
    };
    assert!(story_scaled.treatment_at(TextRange::new(2, 2)).and_then(|t| t.transform).is_some_and(|t| t.scale_inline > 1.35), "typing X before first pinch frame still gives scaled letters their own Undo step");
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    let story_plain = match s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().state() {
        layer_core::authored::text::TextState::Editable { story, .. } => story.clone(),
        _ => panic!(),
    };
    assert!(story_plain.treatment_at(TextRange::new(2, 2)).is_none());
}

#[test]
fn queued_finger_paint_taken_over_by_box_pinch_drops_start_pins_and_ink() {
    let mut s = filled_selection_session();
    s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut s, CommandId::ScaleRotate);
    let quad0 = s.operation.quad();
    let dabs_before = s.renderer_mut().recorded_dabs.len();
    let pair = box_inside_pair(&s);
    s.renderer_mut().settling = true;
    finger_sample(&mut s, 60, ContactPhase::Down, pair[0], 100);
    assert!(s.holding_input(), "pending backing holds finger Down");
    finger_sample(&mut s, 60, ContactPhase::Move, [pair[0][0] + 15., pair[0][1]], 120);
    finger_sample(&mut s, 61, ContactPhase::Down, pair[1], 140);
    let target = rotate_pair([[pair[0][0] + 15., pair[0][1]], pair[1]], 1.5, 10_f32.to_radians(), [10., 5.]);
    finger_sample(&mut s, 60, ContactPhase::Move, target[0], 170);
    finger_sample(&mut s, 61, ContactPhase::Move, target[1], 175);
    s.renderer_mut().settling = false;
    finger_frames(&mut s, 180);
    finger_sample(&mut s, 60, ContactPhase::Up, target[0], 210);
    finger_sample(&mut s, 61, ContactPhase::Up, target[1], 220);
    finger_frames(&mut s, 230);
    assert_eq!(s.renderer_mut().recorded_dabs.len(), dabs_before, "taken-over finger must leave zero ink");
    assert!(quad_dims(s.operation.quad()).0 > quad_dims(quad0).0 * 1.35);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), quad0, "box pinch leaves exactly one transform Undo");

    let mut pin = session(Platform::Gtk);
    pin.frame(1, 1).unwrap();
    let pb = DefaultBrushPreset::Paintbrush as u32;
    let pencil = DefaultBrushPreset::Pencil as u32;
    let tip_px: std::sync::Arc<[u8]> = vec![180u8; 16 * 16].into();
    let tip_id = layer_core::tip_masks::tip_identity(16, 16, &tip_px);
    let tip_asset = layer_core::tip_masks::tip_asset_id(&tip_id);
    pin.try_mutate_session(|m| {
        m.tools.set_tip(pb, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTip::image(tip_asset.clone()))
    }).unwrap();
    pin.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    pin.tip_loaded(&tip_id, 16, 16, tip_px).unwrap();
    pin.state.settings.finger_drawing = FingerDrawing::On;
    pin.renderer_mut().painting_unready = true;
    finger_sample(&mut pin, 70, ContactPhase::Down, [400., 400.], 100);
    assert!(pin.papers.stroke_pinned_tips.contains(&tip_id));
    let raw = pin.finger.raw.unwrap();
    pin.select_brush(pencil).unwrap();
    assert!(pin.retire_finger_contact(raw));
    assert!(!pin.papers.stroke_pinned_tips.contains(&tip_id), "retiring finger contact must drop its pinned tip");
    for index in 0..5u8 {
        let mut filler = vec![index.wrapping_add(31); 4096 * 4096];
        filler[0] = index;
        let fid = layer_core::tip_masks::tip_identity(4096, 4096, &filler);
        pin.tip_loaded(&fid, 4096, 4096, filler.into()).unwrap();
    }
    assert!(!pin.papers.uploaded_tips.contains(&tip_id), "dropped pin must allow eviction");
}

#[test]
fn ink_vector_pinch_mirror_leave_copy_anchor_move_and_overlap_sharing() {
    use layer_core::authored::vector::{Anchor, AnchorRef, InkStop, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Stroke, Style, Subpath};
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::{Symmetry, SymmetryMode};

    let red = [1., 0., 0., 1.];
    let blue = [0., 0., 1., 1.];
    let make_ink_line = |id: u64, pts: &[[f64; 2]]| {
        let anchors: Vec<_> = pts.iter().copied().map(Anchor::corner).collect();
        let geom = Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap());
        let mut stroke = Stroke::new(Paint::color(RgbColor::new(RgbSpace::Srgb, red).unwrap()), 10.0);
        stroke.set_ink(vec![
            InkStop { segment: 0, t: 0.0, rgba: red, flow: 1.0 },
            InkStop { segment: 0, t: 1.0, rgba: blue, flow: 0.4 },
        ], 1).unwrap();
        PathItem::new(ItemId(id), geom, Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])))
    };

    let crossing = make_ink_line(1, &[[190., 200.], [230., 200.]]);
    assert!(crossing.style.translucent());
    let mirror = Symmetry { center: Point { x: 200., y: 200. }, axis: Point { x: 0., y: 1. }, mode: SymmetryMode::Mirror, sections: 2 };
    let grouped = crate::session::figures::drawn_paths(&crossing, Some(mirror)).unwrap();
    assert_eq!(grouped.len(), 1, "overlapping mirrored ink copies group into one compound path");
    let gip = grouped[0].style.strokes().next().unwrap().ink_profile.as_deref().unwrap();
    assert!((gip.at(0, 0.0).rgba[0] - 1.0).abs() < 1e-4 && (gip.at(0, 1.0).rgba[2] - 1.0).abs() < 1e-4);
    assert!((gip.at(1, 0.0).rgba[2] - 1.0).abs() < 1e-4 && (gip.at(1, 1.0).rgba[0] - 1.0).abs() < 1e-4, "mirrored member reverses ink");

    for keep_widths in [false, true] {
        let mut s = session(Platform::Gtk);
        s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        invoke(&mut s, CommandId::FitCanvas);
        s.state.settings.finger_drawing = FingerDrawing::Object;
        s.state.settings.keep_outline_widths = keep_widths;
        invoke(&mut s, CommandId::NewVectorLayer);
        let layer = s.engine.document().working.occurrence.unwrap();
        let rect_anchors = [[120., 120.], [340., 120.], [340., 320.], [120., 320.]].map(Anchor::corner);
        let mut stroke = Stroke::new(Paint::color(RgbColor::new(RgbSpace::Srgb, red).unwrap()), 10.0);
        stroke.set_ink(vec![
            InkStop { segment: 0, t: 0.0, rgba: red, flow: 1.0 },
            InkStop { segment: 1, t: 0.5, rgba: blue, flow: 0.0 },
            InkStop { segment: 3, t: 1.0, rgba: blue, flow: 0.6 },
        ], 4).unwrap();
        let line = PathItem::new(
            ItemId(7),
            Arc::new(PathGeometry::new(vec![Subpath::new(&rect_anchors, true)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])),
        );
        let orig_ink = line.style.strokes().next().unwrap().ink_profile.clone().unwrap();
        put_paths(&mut s, layer, vec![line]);
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(layer, [ItemId(7)].into()).unwrap();

        let undo0 = s.engine.undo_len();
        let b0 = s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(ItemId(7)).unwrap();
        let p0 = vector_inside_pair(&s);
        let target = rotate_pair(p0, 1.6, 15_f32.to_radians(), [20., -10.]);
        pinch_pair(&mut s, [10, 11], p0, &[(target, 180)], 100, 240);
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        let after = obj.path_item(ItemId(7)).unwrap();
        let after_stroke = after.style.strokes().next().unwrap();
        assert!(Arc::ptr_eq(after_stroke.ink_profile.as_ref().unwrap(), &orig_ink), "pinch shares InkProfile Arc");
        if keep_widths {
            assert!((after_stroke.width - 10.0).abs() < 0.05);
        } else {
            assert!((after_stroke.width - 16.0).abs() < 0.8);
        }
        assert_eq!(s.engine.undo_len(), undo0 + 1, "keep_widths={keep_widths}: one Undo on pinch finish");
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(ItemId(7)).unwrap(), b0);
        invoke(&mut s, CommandId::Redo);

        let undo1 = s.engine.undo_len();
        let p1 = vector_inside_pair(&s);
        let moved = rotate_pair(p1, 1.4, 0., [15., 10.]);
        finger_sample(&mut s, 20, ContactPhase::Down, p1[0], 300);
        finger_sample(&mut s, 21, ContactPhase::Down, p1[1], 305);
        finger_sample(&mut s, 20, ContactPhase::Move, moved[0], 340);
        finger_sample(&mut s, 21, ContactPhase::Move, moved[1], 345);
        finger_frames(&mut s, 350);
        finger_sample(&mut s, 20, ContactPhase::Cancel, moved[0], 360);
        finger_sample(&mut s, 21, ContactPhase::Cancel, moved[1], 365);
        finger_frames(&mut s, 370);
        assert_eq!(s.engine.undo_len(), undo1, "keep_widths={keep_widths}: no history on Cancel");

        invoke(&mut s, CommandId::MoveLeaveCopy);
        let edge_pt = s.engine.document().scene().vector_layer(layer).unwrap().path_item(ItemId(7)).unwrap().geometry.subpaths()[0].segment(0).point(0.5);
        let grab_p = surface_at(&s, edge_pt);
        let grab = [grab_p.x, grab_p.y];
        let dragged = [grab[0] + 100., grab[1] + 45.];
        finger_sample(&mut s, 30, ContactPhase::Down, grab, 500);
        finger_sample(&mut s, 30, ContactPhase::Move, dragged, 700);
        finger_frames(&mut s, 705);
        finger_sample(&mut s, 30, ContactPhase::Up, dragged, 800);
        finger_frames(&mut s, 810);
        let (both_ids, a_ip_ptr) = {
            let paths: Vec<_> = s.engine.document().scene().vector_layer(layer).unwrap().paths().map(|(_, p)| p).collect();
            assert_eq!(paths.len(), 2, "Leave copy created second ink path");
            let a_ip = paths[0].style.strokes().next().unwrap().ink_profile.as_ref().unwrap();
            let b_ip = paths[1].style.strokes().next().unwrap().ink_profile.as_ref().unwrap();
            assert!(Arc::ptr_eq(a_ip, b_ip), "Leave copy shares InkProfile Arc");
            let moved_anchor = paths[0].with_anchors([(AnchorRef { subpath: 0, anchor: 1 }, Anchor::corner([380., 250.]))]).unwrap();
            assert!(Arc::ptr_eq(moved_anchor.style.strokes().next().unwrap().ink_profile.as_ref().unwrap(), a_ip), "anchor move shares InkProfile Arc");
            (paths.iter().map(|p| p.id).collect::<std::collections::BTreeSet<_>>(), Arc::as_ptr(a_ip))
        };
        s.select_vector_items(layer, both_ids).unwrap();
        let undo2 = s.engine.undo_len();
        let p2 = vector_inside_pair(&s);
        let target2 = rotate_pair(p2, 1.25, 10_f32.to_radians(), [10., 10.]);
        pinch_pair(&mut s, [40, 41], p2, &[(target2, 1000)], 900, 1060);
        assert_eq!(s.engine.undo_len(), undo2 + 1, "keep_widths={keep_widths}: pinching original and copy is one Undo");
        invoke(&mut s, CommandId::TransformFlipHorizontal);
        let flipped: Vec<_> = s.engine.document().scene().vector_layer(layer).unwrap().paths().map(|(_, p)| p).collect();
        assert_eq!(flipped.len(), 2);
        for fp in &flipped {
            let fp_ip = fp.style.strokes().next().unwrap().ink_profile.as_ref().unwrap();
            assert_eq!(Arc::as_ptr(fp_ip), a_ip_ptr, "pinch and mirror of original and copy share InkProfile Arc");
        }
    }
}

#[test]
fn keep_view_cancel_and_pen_down_commit_moved_element_pinch_once_without_tap_or_undo() {
    use layer_core::authored::vector::{Anchor, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Stroke, Style, Subpath};
    use layer_core::color::{RgbColor, RgbSpace};
    let make_session = || {
        let mut s = session(Platform::Gtk);
        s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        invoke(&mut s, CommandId::FitCanvas);
        s.state.settings.finger_drawing = FingerDrawing::Object;
        invoke(&mut s, CommandId::NewVectorLayer);
        let layer = s.engine.document().working.occurrence.unwrap();
        let rect_anchors = [[120., 120.], [340., 120.], [340., 320.], [120., 320.]].map(Anchor::corner);
        let stroke = Stroke::new(Paint::color(RgbColor::new(RgbSpace::Srgb, [0., 0., 0., 1.]).unwrap()), 8.0);
        let path = PathItem::new(
            ItemId(7),
            Arc::new(PathGeometry::new(vec![Subpath::new(&rect_anchors, true)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])),
        );
        put_paths(&mut s, layer, vec![path]);
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(layer, [ItemId(7)].into()).unwrap();
        (s, layer)
    };

    let (mut ref_s, ref_layer) = make_session();
    let b0 = ref_s.engine.document().scene().vector_layer(ref_layer).unwrap().item_bounds(ItemId(7)).unwrap();
    let p0 = vector_inside_pair(&ref_s);
    let moved = rotate_pair(p0, 1.5, 12_f32.to_radians(), [25., -15.]);
    let touch = |s: &mut UiSession<Recorder>, id, phase, pos, ms: u64, reason| {
        s.input_inner(
            pointer_input(id, phase, PointerKind::Touch, PointerButton::Primary, pos, 1_000_000_000 + ms * 1_000_000),
            reason,
            &[],
        ).unwrap();
    };
    touch(&mut ref_s, 10, ContactPhase::Down, p0[0], 100, TouchCancelReason::Rollback);
    touch(&mut ref_s, 11, ContactPhase::Down, p0[1], 110, TouchCancelReason::Rollback);
    touch(&mut ref_s, 10, ContactPhase::Move, moved[0], 150, TouchCancelReason::Rollback);
    touch(&mut ref_s, 11, ContactPhase::Move, moved[1], 155, TouchCancelReason::Rollback);
    finger_frames(&mut ref_s, 160);
    touch(&mut ref_s, 10, ContactPhase::Up, moved[0], 170, TouchCancelReason::Rollback);
    touch(&mut ref_s, 11, ContactPhase::Up, moved[1], 175, TouchCancelReason::Rollback);
    finger_frames(&mut ref_s, 200);
    let expected = ref_s.engine.document().scene().vector_layer(ref_layer).unwrap().item_bounds(ItemId(7)).unwrap();
    assert_ne!(expected, b0);

    let (mut s, layer) = make_session();
    let cam0 = s.state.camera.view();
    let undo0 = s.engine.undo_len();
    touch(&mut s, 10, ContactPhase::Down, p0[0], 100, TouchCancelReason::Rollback);
    touch(&mut s, 11, ContactPhase::Down, p0[1], 110, TouchCancelReason::Rollback);
    touch(&mut s, 10, ContactPhase::Move, moved[0], 150, TouchCancelReason::Rollback);
    touch(&mut s, 11, ContactPhase::Move, moved[1], 155, TouchCancelReason::Rollback);
    finger_frames(&mut s, 160);
    assert!(s.pinch_live_edit());
    touch(&mut s, 10, ContactPhase::Cancel, moved[0], 170, TouchCancelReason::KeepView);
    touch(&mut s, 11, ContactPhase::Move, [moved[1][0] + 60., moved[1][1] + 40.], 180, TouchCancelReason::Rollback);
    touch(&mut s, 11, ContactPhase::Cancel, [moved[1][0] + 60., moved[1][1] + 40.], 190, TouchCancelReason::KeepView);
    finger_frames(&mut s, 200);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(ItemId(7)).unwrap(), expected,
        "KeepView cancel keeps element where last shown, identical to lifting");
    assert_eq!(s.engine.undo_len(), undo0 + 1, "exactly one undo step on KeepView cancel");
    assert_eq!(s.state.camera.view(), cam0, "surviving finger never pans camera");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().item_bounds(ItemId(7)).unwrap(), b0);

    let (mut sp, layer_p) = make_session();
    let undop0 = sp.engine.undo_len();
    touch(&mut sp, 20, ContactPhase::Down, p0[0], 100, TouchCancelReason::Rollback);
    touch(&mut sp, 21, ContactPhase::Down, p0[1], 110, TouchCancelReason::Rollback);
    touch(&mut sp, 20, ContactPhase::Move, moved[0], 150, TouchCancelReason::Rollback);
    touch(&mut sp, 21, ContactPhase::Move, moved[1], 155, TouchCancelReason::Rollback);
    finger_frames(&mut sp, 160);
    assert!(sp.pinch_live_edit());
    sp.input(pointer_input(99, ContactPhase::Down, PointerKind::Pen, PointerButton::Primary, [10., 10.], 1_170_000_000)).unwrap();
    sp.input(pointer_input(99, ContactPhase::Up, PointerKind::Pen, PointerButton::Primary, [10., 10.], 1_190_000_000)).unwrap();
    touch(&mut sp, 20, ContactPhase::Up, moved[0], 200, TouchCancelReason::Rollback);
    touch(&mut sp, 21, ContactPhase::Up, moved[1], 205, TouchCancelReason::Rollback);
    finger_frames(&mut sp, 210);
    assert_eq!(sp.engine.document().scene().vector_layer(layer_p).unwrap().item_bounds(ItemId(7)).unwrap(), expected,
        "pen down commits moved element pinch at last shown pose");
    assert_eq!(sp.engine.undo_len(), undop0 + 1, "exactly one undo step on pen down");
    invoke(&mut sp, CommandId::Undo);
    assert_eq!(sp.engine.document().scene().vector_layer(layer_p).unwrap().item_bounds(ItemId(7)).unwrap(), b0);
}
