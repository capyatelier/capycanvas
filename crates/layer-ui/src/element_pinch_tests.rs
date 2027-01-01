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
    s.renderer_mut().painting_unready = true;
    finger_sample(&mut s, 30, ContactPhase::Down, pair[0], 100);
    finger_sample(&mut s, 30, ContactPhase::Move, [pair[0][0] + 25., pair[0][1]], 130);
    finger_sample(&mut s, 31, ContactPhase::Down, pair[1], 160);
    let target = rotate_pair([[pair[0][0] + 25., pair[0][1]], pair[1]], 1.5, 0., [0., 0.]);
    finger_sample(&mut s, 30, ContactPhase::Move, target[0], 190);
    finger_sample(&mut s, 31, ContactPhase::Move, target[1], 195);
    s.renderer_mut().painting_unready = false;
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
        assert_ne!(s.operation.quad(), quad0);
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
        assert_eq!(s.operation.quad(), quad0, "cancel_mode={cancel_mode}: rolls back pinch");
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
    let min_scale = s.vector_scale_limits(layer).unwrap()[0];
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
