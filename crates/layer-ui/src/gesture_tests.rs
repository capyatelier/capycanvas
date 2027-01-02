fn finger(s: &mut UiSession<Recorder>, id: u64, phase: ContactPhase, position: [f32; 2], ms: u64) -> InputReply {
    s.input(pointer_input(id, phase, PointerKind::Touch, PointerButton::Primary, position, 1_000_000_000 + ms * 1_000_000))
    .unwrap()
}

fn tap(s: &mut UiSession<Recorder>, fingers: u64, start: u64, hold: u64) -> InputReply {
    for id in 0..fingers {
        finger(s, 10 + id, ContactPhase::Down, [300. + 80. * id as f32, 400.], start + id * 20);
    }
    for id in 0..fingers {
        finger(s, 10 + id, ContactPhase::Move, [302. + 80. * id as f32, 401.], start + 60);
    }
    let mut reply = InputReply::default();
    for id in 0..fingers {
        reply = finger(s, 10 + id, ContactPhase::Up, [302. + 80. * id as f32, 401.], start + hold + id * 10);
    }
    reply
}

fn painted_session() -> UiSession<Recorder> {
    let mut s = session(Platform::Android);
    s.pen(event(&s, 1, PenPhase::Down, 1.));
    s.pen(event(&s, 2, PenPhase::Move, 1.));
    s.pen(event(&s, 3, PenPhase::Up, 1.));
    s.frame(4, 4).unwrap();
    assert!(s.command(CommandId::Undo).enabled);
    s
}

fn quick_pinch(s: &mut UiSession<Recorder>, outward: bool, start: u64, duration: u64) {
    let (from, to) = if outward { ([350., 450.], [300., 500.]) } else { ([300., 500.], [350., 450.]) };
    for id in 0..2 { finger(s, 10 + id, ContactPhase::Down, [from[id as usize], 400.], start + id * 10); }
    for id in 0..2 { finger(s, 10 + id, ContactPhase::Move, [to[id as usize], 400.], start + duration + id * 10); }
    for id in 0..2 { finger(s, 10 + id, ContactPhase::Up, [to[id as usize], 400.], start + duration + 30 + id * 10); }
}

fn pinch_frame(s: &mut UiSession<Recorder>, ms: u64) {
    let now = 1_000_000_000 + ms * 1_000_000;
    s.frame(now, now).unwrap();
    assert_eq!(s.engine.view(), s.state.camera.view());
}

#[test]
fn sketch_fits_to_the_first_screen_edge_in_either_orientation() {
    let document = Document::new(layer_core::PortableId::random(), 2000, 1000,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let mut s = UiSession::new(Recorder::default(), document, [2400, 1600], Platform::Android).unwrap();
    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Android)).unwrap();
    s.set_viewport([1200., 800.], [2400, 1600]).unwrap();
    assert_eq!(s.state.camera.zoom, 1.2);
    assert_eq!(s.state.camera.translation, [0., 200.]);
    let work_area = s.state.camera.work_area;
    s.gesture([400.; 2], [500.; 2], 3., 1.35).unwrap();
    quick_pinch(&mut s, false, 0, 80);
    pinch_frame(&mut s, 620);
    let fitted = s.state.camera.clone();
    assert_eq!(fitted.rotation, std::f32::consts::FRAC_PI_2);
    assert!((fitted.zoom - 0.8).abs() < 1e-6);
    assert!((fitted.translation[0] - 1600.).abs() < 0.001 && fitted.translation[1].abs() < 0.001);
    assert_eq!(fitted.work_area, work_area);
    invoke(&mut s, CommandId::ZoomOut);
    invoke(&mut s, CommandId::FitCanvas);
    assert_eq!(s.state.camera.view(), fitted.view());
    invoke(&mut s, CommandId::ResetView);
    assert_eq!(s.state.camera.zoom, 1.2);
    assert_eq!(s.state.camera.translation, [0., 200.]);

    let logical = [1400., 900.];
    let physical = [2800, 1800];
    let margin = (1. - crate::WORK_AREA_FIT_FRACTION) * 0.5;
    assert!((margin - 0.025).abs() < 1e-6);
    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer, WorkspacePreset::Painter] {
        for platform in Platform::ALL {
            for size in [[2000, 800], [800, 2000]] {
                let doc = Document::new(layer_core::PortableId::random(), size[0], size[1],
                    layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
                let mut s = UiSession::new(Recorder::default(), doc, physical, platform).unwrap();
                s.mutate_session(|m| m.workspace.layout = preset.layout(platform)).unwrap();
                s.set_viewport(logical, physical).unwrap();
                s.dispatch(UiAction::SetZoom { zoom: 2.5 }).unwrap();
                invoke(&mut s, CommandId::FitCanvas);
                let [a, b, c, d, tx, ty] = s.state.camera.document_to_surface();
                assert_eq!((b, c), (0., 0.));
                let [x0, y0, x1, y1] = [tx, ty, tx + a * size[0] as f32, ty + d * size[1] as f32];
                if preset == WorkspacePreset::Painter {
                    let [vw, vh] = physical.map(|v| v as f32);
                    if vw / size[0] as f32 <= vh / size[1] as f32 {
                        assert!(x0.abs() < 1e-3 && (x1 - vw).abs() < 1e-3, "{platform:?} {size:?}: {x0}..{x1}");
                    } else {
                        assert!(y0.abs() < 1e-3 && (y1 - vh).abs() < 1e-3, "{platform:?} {size:?}: {y0}..{y1}");
                    }
                    continue;
                }
                let [wx, wy, ww, wh] = s.state.camera.work_area;
                if ww / size[0] as f32 <= wh / size[1] as f32 {
                    assert!(((x0 - wx) / ww - margin).abs() < 1e-5, "{preset:?} {platform:?} {size:?}: left {}", (x0 - wx) / ww);
                    assert!((((wx + ww) - x1) / ww - margin).abs() < 1e-5, "{preset:?} {platform:?} {size:?}: right {}", ((wx + ww) - x1) / ww);
                    assert!(y0 >= wy + wh * margin - 1e-3 && y1 <= wy + wh * (1. - margin) + 1e-3);
                } else {
                    assert!(((y0 - wy) / wh - margin).abs() < 1e-5, "{preset:?} {platform:?} {size:?}: top {}", (y0 - wy) / wh);
                    assert!((((wy + wh) - y1) / wh - margin).abs() < 1e-5, "{preset:?} {platform:?} {size:?}: bottom {}", ((wy + wh) - y1) / wh);
                    assert!(x0 >= wx + ww * margin - 1e-3 && x1 <= wx + ww * (1. - margin) + 1e-3);
                }
                let layout = s.layout(logical);
                assert!(!layout.groups.is_empty());
                let scale = s.surface_scale();
                let canvas = [x0 / scale, y0 / scale, x1 / scale, y1 / scale];
                for panel in layout.groups.iter().map(|g| g.bounds).chain(layout.collapsed.iter().map(|c| c.bounds)) {
                    assert!(
                        canvas[2] <= panel.x + 1e-3 || canvas[0] >= panel.x + panel.width - 1e-3
                            || canvas[3] <= panel.y + 1e-3 || canvas[1] >= panel.y + panel.height - 1e-3,
                        "{preset:?} {platform:?} {size:?}: canvas {canvas:?} overlaps panel {panel:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn phone_fit_ignores_docks_from_the_tablet_layout() {
    let mut s = session(Platform::Android);
    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Illustrator.layout(Platform::Android)).unwrap();
    s.set_viewport([400., 800.], [800, 1600]).unwrap();
    assert!(s.phone_layout().is_some());
    invoke(&mut s, CommandId::FitCanvas);
    assert_eq!(s.state.camera.zoom, 0.8);
    assert_eq!(s.state.camera.translation, [0., 400.]);
}

fn docked_session(platform: Platform, [width, height]: [u32; 2]) -> UiSession<Recorder> {
    let document = Document::new(layer_core::PortableId::random(), width, height,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let mut s = UiSession::new(Recorder::default(), document, [2800, 1800], platform).unwrap();
    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Illustrator.layout(platform)).unwrap();
    s.set_viewport([1400., 900.], [2800, 1800]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s
}

fn assert_fills_screen(s: &UiSession<Recorder>, label: &str) {
    let [width, height] = s.engine.document().composition().size.map(|v| v as f32);
    let [screen_width, screen_height] = s.state.camera.viewport.map(|v| v as f32);
    let view = layer_core::Affine(s.state.camera.document_to_surface());
    let [a, b] = [Point { x: 0., y: 0. }, Point { x: width, y: height }].map(|point| view.map(point));
    assert!((a.x + b.x - screen_width).abs() < 0.01 && (a.y + b.y - screen_height).abs() < 0.01, "{label}: {a:?}..{b:?} is off center");
    let [across, down] = [(b.x - a.x).abs() / screen_width, (b.y - a.y).abs() / screen_height];
    assert!((across.max(down) - 1.).abs() < 1e-4, "{label}: {a:?}..{b:?} leaves room at every edge");
}

#[test]
fn zen_mode_fits_to_the_whole_screen_and_leaving_it_fits_beside_the_panels() {
    for platform in Platform::ALL {
        for size in [[2000, 800], [800, 2000]] {
            let label = format!("{platform:?} {size:?}");
            let mut s = docked_session(platform, size);
            let beside_panels = s.state.camera.view();
            invoke(&mut s, CommandId::ZenMode);
            assert_eq!(s.state.camera.view(), beside_panels, "{label}: entering Zen mode moves the drawing");
            assert_eq!(s.layout_resolve_input().into_owned().canvas_fit([1400., 900.]), crate::Fit::Screen);
            quick_pinch(&mut s, false, 0, 80);
            pinch_frame(&mut s, 620);
            assert_fills_screen(&s, &label);
            let filled = s.state.camera.view();
            invoke(&mut s, CommandId::ZoomOut);
            invoke(&mut s, CommandId::FitCanvas);
            assert_eq!(s.state.camera.view(), filled, "{label}");
            invoke(&mut s, CommandId::ZenMode);
            assert_eq!(s.state.camera.view(), filled, "{label}: leaving Zen mode moves the drawing");
            quick_pinch(&mut s, false, 1000, 80);
            pinch_frame(&mut s, 1620);
            let fitted = s.state.camera.clone();
            invoke(&mut s, CommandId::FitCanvas);
            assert_eq!(s.state.camera.view(), fitted.view(), "{label}");
            assert_eq!(fitted.view(), beside_panels, "{label}");
        }
    }
}

#[test]
fn a_drawing_fitted_before_zen_mode_fills_the_screen_when_the_device_turns() {
    let mut s = docked_session(Platform::Android, [2000, 800]);
    s.mutate_session(|m| m.workspace.layout.keep_canvas_upright = Some(true)).unwrap();
    invoke(&mut s, CommandId::ZenMode);
    s.set_viewport_rotated([900., 1400.], [1800, 2800], 1).unwrap();
    assert_fills_screen(&s, "turned in Zen mode");
}

#[test]
fn quick_pinch_rounds_the_lift_angle_and_returns_across_the_rotation_seam() {
    for (degrees, sign, quarter) in [(39_f32, 1., 1.), (-39., -1., -1.), (170., 1., -2.)] {
        let mut s = painted_session();
        s.dispatch(UiAction::SetRotation { rotation: degrees.to_radians() }).unwrap();
        let before = s.state.camera.view();
        let tips = [[352., 400. - sign * 15.], [448., 400. + sign * 15.]];
        for (phase, points, ms) in [(ContactPhase::Down, [[300., 400.], [500., 400.]], 0), (ContactPhase::Move, tips, 80)] {
            for (id, point) in points.into_iter().enumerate() { finger(&mut s, id as u64, phase, point, ms); }
        }
        let lift = s.state.camera.clone();
        finger(&mut s, 0, ContactPhase::Up, tips[0], 110);
        assert!(finger(&mut s, 1, ContactPhase::Up, tips[1], 120).change.canvas_wake);
        assert_eq!(s.state.camera.view(), lift.view());
        let target = quarter * std::f32::consts::FRAC_PI_2;
        assert!((target - lift.rotation).abs() < std::f32::consts::FRAC_PI_4);
        pinch_frame(&mut s, 201);
        let turn = Camera::wrapped_angle(s.state.camera.rotation - lift.rotation)
            / Camera::wrapped_angle(target - lift.rotation);
        assert!((0.07..0.13).contains(&turn), "{turn}");
        pinch_frame(&mut s, 520);
        assert_eq!(s.state.camera.rotation, target);
        quick_pinch(&mut s, true, 700, 80);
        pinch_frame(&mut s, 1020);
        let remaining = Camera::wrapped_angle(s.state.camera.rotation - degrees.to_radians())
            / Camera::wrapped_angle(target - degrees.to_radians());
        assert!(remaining > 0. && remaining < 0.5, "{remaining}");
        pinch_frame(&mut s, 1220);
        assert_eq!(s.state.camera.view(), before);
    }
}

#[test]
fn quick_pinch_keeps_the_camera_focus_on_a_straight_path_through_zoom_and_rotation() {
    let mut s = painted_session();
    let fit = s.state.camera.clone();
    let focus = [650., 230.];
    s.gesture(focus, fit.view_center(), 8., 0.6).unwrap();
    let before = s.state.camera.clone();
    for (outward, lift, target, duration) in [(false, 120, &fit, 327), (true, 820, &before, 400)] {
        quick_pinch(&mut s, outward, lift - 120, 80);
        let start = s.state.camera.clone();
        let center = start.view_center().map(f64::from);
        let from = start.surface_to_document64(center);
        let to = target.surface_to_document64(center);
        assert_eq!(start.zoom < target.zoom, outward);
        let mut last_zoom = 0.;
        for percent in [5, 10, 25, 50, 75, 80, 90, 95, 100] {
            assert_eq!(s.frame_demand(), FrameDemand::Animate);
            pinch_frame(&mut s, lift + (duration * percent + 50) / 100);
            let camera = &s.state.camera;
            let zoom = (camera.zoom - start.zoom) / (target.zoom - start.zoom);
            assert!(zoom > last_zoom && zoom <= 1.);
            last_zoom = zoom;
            let turn = (camera.rotation - start.rotation) / (target.rotation - start.rotation);
            let progress = (camera.zoom / start.zoom).ln() / (target.zoom / start.zoom).ln();
            if percent == 50 {
                let expected = if outward { 0.88..0.91 } else { 0.26..0.29 };
                assert!(expected.contains(&turn), "{turn}");
            }
            let current = camera.surface_to_document64(center);
            let travel = f64::from(zoom * target.zoom / camera.zoom);
            for axis in 0..2 {
                assert!((current[axis] - from[axis] - travel * (to[axis] - from[axis])).abs() < 0.002);
            }
            let expected = match (outward, percent) {
                (false, 25) => 0.63..0.65,
                (false, 50) => 0.86..0.88,
                (false, 75) => 0.95..0.97,
                (true, 25) => 0.56..0.60,
                (true, 50) => 0.86..0.89,
                (true, 75) => 0.98..0.99,
                (_, 80) => 0.95..0.995,
                (_, 90) => 0.98..1.,
                _ => continue,
            };
            assert!(expected.contains(&progress), "{progress}");
        }
        assert_ne!(s.frame_demand(), FrameDemand::Animate);
        assert_eq!(s.state.camera.view(), target.view());
    }
}

#[test]
fn quick_pinch_turns_early_even_when_restoring_a_smaller_view() {
    let mut s = painted_session();
    let fit = s.state.camera.zoom;
    s.gesture([400.; 2], [400.; 2], 1.5, 0.6).unwrap();
    let before = s.state.camera.clone();
    for (outward, start, target) in [(false, 0, fit), (true, 700, before.zoom)] {
        quick_pinch(&mut s, outward, start, 80);
        let from = s.state.camera.zoom;
        assert_eq!(from > target, outward);
        if outward {
            pinch_frame(&mut s, start + 220);
            assert!((0.62..0.65).contains(&(s.state.camera.rotation / before.rotation)));
        }
        pinch_frame(&mut s, start + 120 + if outward { 200 } else { 162 });
        let progress = (s.state.camera.zoom / from).ln() / (target / from).ln();
        assert!((0.86..0.89).contains(&progress), "{progress}");
        pinch_frame(&mut s, start + 520);
    }
    assert_eq!(s.state.camera.view(), before.view());
}

#[test]
fn quick_pinch_yields_to_drawing_navigation_and_reduced_motion() {
    for case in 0..4 {
        let mut s = painted_session();
        s.gesture([400.; 2], [350.; 2], 4., 0.3).unwrap();
        let before = s.state.camera.view();
        quick_pinch(&mut s, false, 0, 80);
        pinch_frame(&mut s, 270);
        match case {
            0 => s.pen(PenEvent { timestamp_ns: 1_300_000_000, ..event(&s, 4, PenPhase::Down, 1.) }),
            1 => { s.gesture([200.; 2], [250.; 2], 1., 0.).unwrap(); }
            2 => {
                quick_pinch(&mut s, true, 300, 80);
                pinch_frame(&mut s, 920);
                assert_eq!(s.state.camera.view(), before);
            }
            _ => {
                s.dispatch(UiAction::SystemMotionChanged { reduced: true }).unwrap();
                pinch_frame(&mut s, 280);
                assert_eq!(s.state.camera.rotation, 0.);
                quick_pinch(&mut s, true, 300, 80);
                assert_eq!(s.state.camera.view(), before);
            }
        }
        let stopped = s.state.camera.view();
        pinch_frame(&mut s, 1000);
        assert_eq!(s.state.camera.view(), stopped);
    }
}

#[test]
fn quick_pinch_keeps_reflection_and_reverse_restores_the_view_on_every_host() {
    for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Mac, Platform::Ios, Platform::Windows] {
        for flipped in [[true, false], [false, true], [true, true]] {
            let mut s = painted_session();
            s.state.platform = platform;
            s.gesture([400., 300.], [350., 280.], 2., 0.7).unwrap();
            s.state.camera.flipped = flipped;
            let before = s.state.camera.view();
            let checkpoint = s.engine.checkpoint();
            quick_pinch(&mut s, false, 0, 80);
            pinch_frame(&mut s, 620);
            assert_eq!(s.state.camera.rotation, 0., "{platform:?}");
            assert_eq!(s.state.camera.flipped, flipped, "{platform:?}: {flipped:?}");
            let mut fitted = s.state.camera.clone();
            fitted.fit(s.engine.document().composition().size);
            assert_eq!(s.state.camera.view(), fitted.view());
            quick_pinch(&mut s, true, 700, 80);
            pinch_frame(&mut s, 1320);
            assert_eq!(s.state.camera.view(), before, "{platform:?}");
            assert_eq!(s.engine.checkpoint(), checkpoint);
        }
    }
}

#[test]
fn quick_pinch_preferences_leave_disabled_directions_as_navigation_on_every_host() {
    for platform in Platform::ALL {
        for fit in [false, true] {
            for restore in [false, true] {
                let mut s = painted_session();
                s.state.platform = platform;
                for (id, enabled) in [(PreferenceId::QuickPinchFit, fit), (PreferenceId::QuickPinchRestore, restore)] {
                    preference(&mut s, PreferenceAction::Edit { id, value: PreferenceValue::Bool(enabled) });
                }
                s.gesture([400., 300.], [350., 280.], 2., 0.7).unwrap();
                let previous = s.state.camera.view();
                let zoom = s.state.camera.zoom;
                let checkpoint = s.engine.checkpoint();
                quick_pinch(&mut s, false, 0, 80);
                pinch_frame(&mut s, 620);
                if fit {
                    assert_eq!(s.state.camera.rotation, 0.);
                    assert!(s.navigation.quick_fit.is_some());
                    preference(&mut s, PreferenceAction::Edit { id: PreferenceId::QuickPinchFit, value: PreferenceValue::Bool(false) });
                } else {
                    assert!((s.state.camera.rotation - 0.7).abs() < 0.001);
                    assert!((s.state.camera.zoom / zoom - 0.5).abs() < 0.001);
                    assert!(s.navigation.quick_fit.is_none());
                }
                let outward_zoom = s.state.camera.zoom;
                let outward_rotation = s.state.camera.rotation;
                quick_pinch(&mut s, true, 700, 80);
                pinch_frame(&mut s, 1320);
                if fit && restore {
                    assert_eq!(s.state.camera.view(), previous, "{platform:?}: restore works independently of fit");
                } else {
                    assert!((s.state.camera.zoom / outward_zoom - 2.).abs() < 0.001, "{platform:?}: disabled direction keeps zoom");
                    assert!((s.state.camera.rotation - outward_rotation).abs() < 0.001);
                }
                assert_eq!(s.engine.checkpoint(), checkpoint);
            }
        }
    }
}

#[test]
fn slow_pinches_and_outward_pinches_without_a_fitted_view_keep_navigation() {
    for (outward, duration) in [(false, 350), (true, 80)] {
        let mut s = painted_session();
        s.state.camera.rotate_to(0.7).unwrap();
        let zoom = s.state.camera.zoom;
        quick_pinch(&mut s, outward, 0, duration);
        assert!((s.state.camera.rotation - 0.7).abs() < 0.001);
        assert!((s.state.camera.zoom / zoom - if outward { 2. } else { 0.5 }).abs() < 0.001);
    }
    let mut s = painted_session();
    quick_pinch(&mut s, false, 0, 80);
    pinch_frame(&mut s, 620);
    s.gesture([400., 300.], [450., 300.], 1., 0.).unwrap();
    let zoom = s.state.camera.zoom;
    quick_pinch(&mut s, true, 700, 80);
    pinch_frame(&mut s, 1320);
    assert!((s.state.camera.zoom / zoom - 2.).abs() < 0.001, "navigation invalidates quick-fit restoration");
}

#[test]
fn quick_pinch_rejects_cancellation_extra_contacts_pan_and_staggered_release() {
    for case in 0..4 {
        let mut s = painted_session();
        s.state.camera.rotate_to(0.7).unwrap();
        finger(&mut s, 10, ContactPhase::Down, [300., 400.], 0);
        finger(&mut s, 11, ContactPhase::Down, [500., 400.], 10);
        if case == 1 { finger(&mut s, 12, ContactPhase::Down, [600., 400.], 20); }
        let delta = if case == 2 { 200. } else { 0. };
        finger(&mut s, 10, ContactPhase::Move, [350. + delta, 400.], 80);
        finger(&mut s, 11, ContactPhase::Move, [450. + delta, 400.], 90);
        finger(&mut s, 10, if case == 0 { ContactPhase::Cancel } else { ContactPhase::Up }, [350. + delta, 400.], 110);
        finger(&mut s, 11, ContactPhase::Up, [450. + delta, 400.], if case == 3 { 250 } else { 120 });
        assert_ne!(s.frame_demand(), FrameDemand::Animate);
        assert!((s.state.camera.rotation - 0.7).abs() < 0.001, "case {case}");
    }
}

fn fast_pinch(s: &mut UiSession<Recorder>, outward: bool, start: u64, lifter: u64, stagger: u64, spacing: u64) {
    let (near, far) = ([400f32, 600.], [200f32, 800.]);
    let (from, to) = if outward { (near, far) } else { (far, near) };
    let at = |id: u64, t: u64| [from[id as usize] + (to[id as usize] - from[id as usize]) * (t - start) as f32 / 152., 400.];
    let lift = start + 152 + lifter * spacing;
    let mut events = Vec::new();
    for id in 0..2 {
        let up = if id == lifter { lift } else { lift + stagger };
        let mut t = start + id * spacing;
        events.push((t, id, ContactPhase::Down));
        while t + 8 < up { t += 8; events.push((t, id, ContactPhase::Move)); }
        events.push((up, id, ContactPhase::Up));
    }
    events.sort_by_key(|&(t, id, _)| (t, id != lifter));
    for (t, id, phase) in events { finger(s, 10 + id, phase, at(id, t), t); }
}

#[test]
fn fast_pinches_fit_and_restore_while_the_last_finger_follows_through() {
    let mut missed = Vec::new();
    for spacing in [0, 4] {
        for lifter in 0..2 {
            for stagger in [0, 8, 16, 33, 50, 90, 120] {
                let mut s = painted_session();
                s.state.camera.rotate_to(0.7).unwrap();
                let before = s.state.camera.view();
                fast_pinch(&mut s, false, 0, lifter, stagger, spacing);
                let fitted = s.animating_view();
                pinch_frame(&mut s, 900);
                fast_pinch(&mut s, true, 1000, lifter, stagger, spacing);
                let restored = s.animating_view();
                pinch_frame(&mut s, 1900);
                let quick = stagger <= 100;
                if fitted != quick || restored != quick || quick && s.state.camera.view() != before {
                    missed.push(format!("spacing {spacing} lifter {lifter} stagger {stagger}: fit {fitted} restore {restored}"));
                }
            }
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

#[test]
fn held_fingers_repeat_history_and_release_never_adds_a_tap() {
    for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Mac, Platform::Ios, Platform::Windows] {
        let mut s = session(platform);
        invoke(&mut s, CommandId::AddLayer);
        invoke(&mut s, CommandId::AddLayer);
        let painted = s.engine.document().clone();
        let count = s.state.layers.len();
        finger(&mut s, 10, ContactPhase::Down, [300., 400.], 0);
        let down = finger(&mut s, 11, ContactPhase::Down, [400., 400.], 10);
        assert!(down.change.canvas_wake && s.frame_demand() != layer_render::FrameDemand::Wait);
        for time in [1_020_000_000, 1_409_999_999] { s.frame(time, time).unwrap(); }
        assert_eq!(s.state.layers.len(), count);
        assert!(s.color_picker_overlay().is_none());
        s.frame(1_410_000_000, 1_410_000_000).unwrap();
        assert_eq!(s.state.layers.len(), count - 1, "{platform:?}");
        assert!(s.color_picker_overlay().is_none());
        s.frame(1_490_000_000, 1_490_000_000).unwrap();
        assert_eq!(s.state.layers.len(), count - 2);
        finger(&mut s, 10, ContactPhase::Up, [300., 400.], 700);
        finger(&mut s, 11, ContactPhase::Up, [400., 400.], 710);
        let checkpoint = s.engine.checkpoint();
        s.frame(1_900_000_000, 1_900_000_000).unwrap();
        assert_eq!(s.engine.checkpoint(), checkpoint);
        for id in 0..3 { finger(&mut s, 10 + id, ContactPhase::Down, [300. + id as f32 * 80., 400.], 1000 + id * 10); }
        s.frame(2_030_000_000, 2_030_000_000).unwrap();
        assert!(s.color_picker_overlay().is_none());
        for time in [2_430_000_000, 2_510_000_000] { s.frame(time, time).unwrap(); }
        for id in 0..3 { finger(&mut s, 10 + id, ContactPhase::Up, [300. + id as f32 * 80., 400.], 1700 + id * 10); }
        assert_live_artwork_eq(s.engine.document(), &painted);
    }
}

#[test]
fn held_history_stops_for_motion_blur_and_custom_tap_actions() {
    for case in 0..5 {
        let mut s = painted_session();
        if case == 3 { bind(&mut s, "touch.tap.2", "command.AddLayer"); }
        let painted = s.engine.document().clone();
        finger(&mut s, 10, ContactPhase::Down, [300., 400.], 0);
        finger(&mut s, 11, ContactPhase::Down, [400., 400.], 10);
        s.frame(1_020_000_000, 1_020_000_000).unwrap();
        match case {
            0 => { finger(&mut s, 11, ContactPhase::Move, [450., 400.], 100); }
            1 => {
                finger(&mut s, 10, ContactPhase::Cancel, [300., 400.], 100);
                finger(&mut s, 11, ContactPhase::Cancel, [400., 400.], 100);
                s.input(UiInput::Blur).unwrap();
            }
            2 => { finger(&mut s, 11, ContactPhase::Cancel, [400., 400.], 100); }
            4 => { invoke(&mut s, CommandId::Eyedropper); }
            _ => (),
        }
        s.frame(1_800_000_000, 1_800_000_000).unwrap();
        assert_live_artwork_eq(s.engine.document(), &painted);
    }
}

#[test]
fn trackpad_quick_pinches_and_history_holds_keep_taps_native() {
    let mut s = session(Platform::Mac);
    invoke(&mut s, CommandId::AddLayer);
    invoke(&mut s, CommandId::AddLayer);
    let count = s.state.layers.len();
    let raw = |s: &mut UiSession<Recorder>, id, phase, position, ms| {
        s.input(UiInput::TrackpadTouch { id, phase, position, time_ns: 1_000_000_000 + ms * 1_000_000 }).unwrap()
    };
    for (id, x) in [(1, 300.), (2, 500.)] { raw(&mut s, id, ContactPhase::Down, [x, 400.], id * 10); }
    for time in [1_030_000_000, 1_530_000_000, 1_610_000_000] { s.frame(time, time).unwrap(); }
    for (id, x) in [(1, 300.), (2, 500.)] { raw(&mut s, id, ContactPhase::Up, [x, 400.], 700 + id * 10); }
    assert_eq!(s.state.layers.len(), count - 2);
    invoke(&mut s, CommandId::Redo);
    let checkpoint = s.engine.checkpoint();
    for (id, x) in [(1, 300.), (2, 500.)] { raw(&mut s, id, ContactPhase::Down, [x, 400.], 1000 + id * 10); }
    for (id, x) in [(1, 300.), (2, 500.)] { raw(&mut s, id, ContactPhase::Up, [x, 400.], 1100 + id * 10); }
    assert_eq!(s.engine.checkpoint(), checkpoint, "trackpad taps remain native");
    s.gesture([400., 300.], [350., 280.], 2., 0.7).unwrap();
    let previous = s.state.camera.view();
    let document = s.engine.document().composition().size;
    let fit = s.canvas_fit();
    let focus = |camera: &Camera| {
        let [x, y] = camera.visible_document_center(document, fit);
        let point = layer_core::Affine(camera.document_to_surface()).map(Point { x, y });
        ([x, y], [point.x, point.y])
    };
    for (outward, start) in [(false, 2000), (true, 2700)] {
        let (from, to) = if outward { ([350., 450.], [300., 500.]) } else { ([300., 500.], [350., 450.]) };
        for i in 0..2 { raw(&mut s, 10 + i, ContactPhase::Down, [from[i as usize], 400.], start + i * 10); }
        for i in 0..2 { raw(&mut s, 10 + i, ContactPhase::Move, [to[i as usize], 400.], start + 80 + i * 10); }
        for i in 0..2 { raw(&mut s, 10 + i, ContactPhase::Up, [to[i as usize], 400.], start + 110 + i * 10); }
        let from = s.state.camera.clone();
        let samples = [100, 200, 300].map(|elapsed| {
            pinch_frame(&mut s, start + 120 + elapsed);
            s.state.camera.clone()
        });
        pinch_frame(&mut s, start + 520);
        let to = &s.state.camera;
        let (a, p) = focus(&from);
        let (b, q) = focus(to);
        if outward { assert!(samples[0].rotation > 0.5 * to.rotation); }
        for sample in samples {
            let pan = (sample.zoom - from.zoom) / (to.zoom - from.zoom);
            let travel = pan * to.zoom / sample.zoom;
            let screen = std::array::from_fn(|i| f64::from(p[i] + pan * (q[i] - p[i])));
            let current = sample.surface_to_document64(screen);
            for axis in 0..2 {
                assert!((current[axis] - f64::from(a[axis] + travel * (b[axis] - a[axis]))).abs() < 0.001);
            }
        }
        if !outward { assert_eq!(s.state.camera.rotation, 0.); }
    }
    assert_eq!(s.state.camera.view(), previous);
}

#[test]
fn coalesced_finger_histories_keep_taps_and_history_holds_eligible() {
    for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Mac, Platform::Ios, Platform::Windows] {
        for held in [false, true] {
            let mut s = painted_session();
            s.state.platform = platform;
            let painted = s.engine.document().clone();
            finger(&mut s, 10, ContactPhase::Down, [300., 400.], 0);
            finger(&mut s, 11, ContactPhase::Down, [500., 400.], 10);
            for (id, x, ms) in [(10, 300., 80), (10, 300., 120), (11, 500., 60), (11, 500., 100)] {
                finger(&mut s, id, ContactPhase::Move, [x, 400.], ms);
            }
            if held {
                s.frame(1_130_000_000, 1_130_000_000).unwrap();
                s.frame(1_700_000_000, 1_700_000_000).unwrap();
                assert_ne!(s.engine.document().artwork.paint, painted.artwork.paint, "{platform:?}: hold runs before release");
            }
            let end = if held { 800 } else { 150 };
            finger(&mut s, 10, ContactPhase::Up, [300., 400.], end);
            finger(&mut s, 11, ContactPhase::Up, [500., 400.], end + 10);
            assert_ne!(s.engine.document().artwork.paint, painted.artwork.paint, "{platform:?} held={held}");
        }
    }
}

#[test]
fn coalesced_finger_histories_keep_quick_fit_and_reverse_eligible() {
    let mut s = session(Platform::Windows);
    s.gesture([400., 300.], [350., 280.], 2., 0.7).unwrap();
    let previous = s.state.camera.view();
    finger(&mut s, 10, ContactPhase::Down, [300., 400.], 0);
    finger(&mut s, 11, ContactPhase::Down, [500., 400.], 10);
    for (id, x, ms) in [(10, 330., 60), (10, 350., 100), (11, 470., 50), (11, 450., 90)] {
        finger(&mut s, id, ContactPhase::Move, [x, 400.], ms);
    }
    finger(&mut s, 10, ContactPhase::Up, [350., 400.], 110);
    finger(&mut s, 11, ContactPhase::Up, [450., 400.], 120);
    pinch_frame(&mut s, 620);
    assert_eq!(s.state.camera.rotation, 0.);
    quick_pinch(&mut s, true, 700, 80);
    pinch_frame(&mut s, 1320);
    assert_eq!(s.state.camera.view(), previous);
}

#[test]
fn coalesced_finger_history_reversal_within_one_contact_still_cancels() {
    let mut s = painted_session();
    let painted = s.engine.document().clone();
    finger(&mut s, 10, ContactPhase::Down, [300., 400.], 0);
    finger(&mut s, 11, ContactPhase::Down, [500., 400.], 10);
    finger(&mut s, 10, ContactPhase::Move, [300., 400.], 100);
    finger(&mut s, 10, ContactPhase::Move, [300., 400.], 90);
    finger(&mut s, 10, ContactPhase::Up, [300., 400.], 150);
    finger(&mut s, 11, ContactPhase::Up, [500., 400.], 160);
    assert_live_artwork_eq(s.engine.document(), &painted);
}

fn scrub_contacts(s: &mut UiSession<Recorder>, phase: ContactPhase, offset: [f32; 2], ms: u64, count: u64) {
    for id in 0..count {
        finger(s, 10 + id, phase, [300. + 80. * id as f32 + offset[0], 400. + offset[1]], ms);
    }
}

#[test]
fn three_finger_scrub_clears_once_at_every_angle_and_undo_restores_the_layer() {
    for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Mac, Platform::Ios, Platform::Windows] {
        for degrees in (0..360).step_by(15) {
            let mut s = painted_session();
            s.state.platform = platform;
            let painted = s.engine.document().clone();
            let camera = s.state.camera.clone();
            let angle = (degrees as f32).to_radians();
            let offset = |length: f32| [angle.cos() * length, angle.sin() * length];
            scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], 0, 3);
            assert!(s.color_picker_overlay().is_none());
            for (step, length) in [60., 0., 60.].into_iter().enumerate() {
                scrub_contacts(&mut s, ContactPhase::Move, offset(length), 100 + step as u64 * 100, 3);
                if step < 2 { assert_live_artwork_eq(s.engine.document(), &painted); }
            }
            let cleared = s.engine.document().clone();
            assert!(cleared.target_operations(cleared.working.target.unwrap()).unwrap().is_empty(), "{platform:?} {degrees}°");
            assert_eq!(s.state.camera.view(), camera.view());
            let checkpoint = s.engine.checkpoint();
            for (step, length) in [0., 60., 0., 60.].into_iter().enumerate() {
                scrub_contacts(&mut s, ContactPhase::Move, offset(length), 400 + step as u64 * 100, 3);
            }
            finger(&mut s, 10, ContactPhase::Up, offset(60.), 800);
            finger(&mut s, 11, ContactPhase::Move, [600., 600.], 810);
            finger(&mut s, 11, ContactPhase::Up, [600., 600.], 820);
            finger(&mut s, 12, ContactPhase::Up, offset(60.), 830);
            assert_eq!(s.engine.checkpoint(), checkpoint, "only one clear per contact group");
            assert_eq!(s.state.camera.view(), camera.view(), "lifting cannot pan the view");
            invoke(&mut s, CommandId::Undo);
            assert_live_artwork_eq(s.engine.document(), &painted);
            invoke(&mut s, CommandId::Redo);
            assert_live_artwork_eq(s.engine.document(), &cleared);
        }
    }
}

#[test]
fn scrub_requires_three_or_four_fingers_coherent_travel_and_two_full_reversals() {
    for (count, path) in [
        (2, vec![[60., 0.], [0., 0.], [60., 0.]]),
        (5, vec![[60., 0.], [0., 0.], [60., 0.]]),
        (3, vec![[60., 0.], [120., 0.], [180., 0.]]),
        (3, vec![[60., 0.], [0., 0.]]),
        (3, vec![[10., 0.], [-10., 0.], [10., 0.]]),
        (3, vec![[15., 0.], [0., 0.], [15., 0.]]),
        (3, vec![[60., 0.], [57., 0.], [63., 0.], [60., 0.]]),
        (3, vec![[60., 0.], [30., 31.], [0., 0.], [60., 0.]]),
        (3, vec![[60., 0.], [60., 60.], [0., 60.], [0., 0.], [60., 0.]]),
    ] {
        let mut s = painted_session();
        let painted = s.engine.document().clone();
        scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], 0, count);
        for (step, offset) in path.into_iter().enumerate() {
            scrub_contacts(&mut s, ContactPhase::Move, offset, 100 + step as u64 * 100, count);
        }
        scrub_contacts(&mut s, ContactPhase::Up, [0.; 2], 900, count);
        assert_live_artwork_eq(s.engine.document(), &painted);
    }
    for moving in [1, 2] {
        let mut s = painted_session();
        let painted = s.engine.document().clone();
        scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], 0, 3);
        for (step, x) in [180., -180., 180.].into_iter().enumerate() {
            scrub_contacts(&mut s, ContactPhase::Move, [x, 0.], 100 + step as u64 * 100, moving);
        }
        scrub_contacts(&mut s, ContactPhase::Up, [0.; 2], 400, 3);
        assert_live_artwork_eq(s.engine.document(), &painted);
    }
}

#[test]
fn scrub_cancellation_and_ineligible_contacts_never_clear() {
    for case in 0..10 {
        let mut s = painted_session();
        let painted = s.engine.document().clone();
        scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], 0, 3);
        scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], 100, 3);
        match case {
            0 => { finger(&mut s, 10, ContactPhase::Cancel, [360., 400.], 110); }
            1 => { finger(&mut s, 10, ContactPhase::Up, [360., 400.], 110); }
            2 => {
                scrub_contacts(&mut s, ContactPhase::Cancel, [60., 0.], 110, 3);
                s.input(UiInput::Blur).unwrap();
            }
            3 => {
                finger(&mut s, 10, ContactPhase::Up, [360., 400.], 110);
                finger(&mut s, 10, ContactPhase::Down, [360., 400.], 120);
            }
            4 => {
                finger(&mut s, 13, ContactPhase::Down, [540., 400.], 110);
                finger(&mut s, 13, ContactPhase::Up, [540., 400.], 120);
            }
            5 => { s.interaction.facts.popup_open = true; }
            6 => { invoke(&mut s, CommandId::KeyboardShortcuts); }
            7 => { invoke(&mut s, CommandId::Eyedropper); assert!(s.eyedropper.picking.previous.is_some()); }
            8 => { scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], 90, 3); }
            _ => { scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], 2100, 3); }
        }
        let start = if case == 9 { 2100 } else { 200 };
        scrub_contacts(&mut s, ContactPhase::Move, [0., 0.], start + 100, 3);
        scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], start + 200, 3);
        scrub_contacts(&mut s, ContactPhase::Up, [60., 0.], start + 300, 3);
        assert_live_artwork_eq(s.engine.document(), &painted);
    }
}

#[test]
fn scrub_respects_layer_locks_and_native_touch_slop() {
    let mut s = painted_session();
    layer(&mut s, LayerAction::Lock { id: 1, value: true });
    let painted = s.engine.document().clone();
    scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], 0, 3);
    for (step, x) in [60., 0., 60.].into_iter().enumerate() {
        scrub_contacts(&mut s, ContactPhase::Move, [x, 0.], 100 + step as u64 * 100, 3);
    }
    scrub_contacts(&mut s, ContactPhase::Up, [60., 0.], 400, 3);
    assert_eq!(s.engine.document(), &painted);
    layer(&mut s, LayerAction::Lock { id: 1, value: false });
    s.set_touch_policy(TouchPolicy { hold_ms: 400, slop: 40., ..Default::default() }).unwrap();
    let painted = s.engine.document().clone();
    for (start, span) in [(1000, 60.), (2000, 100.)] {
        scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], start, 3);
        for (step, x) in [span, 0., span].into_iter().enumerate() {
            scrub_contacts(&mut s, ContactPhase::Move, [x, 0.], start + 100 + step as u64 * 100, 3);
        }
        scrub_contacts(&mut s, ContactPhase::Up, [span, 0.], start + 400, 3);
        if start == 1000 { assert_live_artwork_eq(s.engine.document(), &painted); }
    }
    let doc = s.engine.document();
    assert!(doc.target_operations(doc.working.target.unwrap()).unwrap().is_empty());

    for (dy, expect_clear) in [(120., true), (121., false)] {
        let mut s = painted_session();
        s.set_touch_policy(TouchPolicy { hold_ms: 400, slop: 40., ..Default::default() }).unwrap();
        let painted = s.engine.document().clone();
        let painted_cp = s.engine.checkpoint();
        let camera = s.state.camera.view();
        scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], 0, 3);
        scrub_contacts(&mut s, ContactPhase::Move, [100., 0.], 100, 3);
        finger(&mut s, 10, ContactPhase::Move, [350., 400. + dy], 150);
        scrub_contacts(&mut s, ContactPhase::Move, [0., 0.], 200, 3);
        scrub_contacts(&mut s, ContactPhase::Move, [100., 0.], 300, 3);
        scrub_contacts(&mut s, ContactPhase::Up, [100., 0.], 400, 3);
        let cleared = s.engine.checkpoint() != painted_cp
            && s.engine.document().target_operations(s.engine.document().working.target.unwrap()).unwrap().is_empty();
        assert_eq!(cleared, expect_clear, "scaled slop=40 dy={dy}");
        if expect_clear {
            assert_eq!(s.state.camera.view(), camera);
            invoke(&mut s, CommandId::Undo);
            assert_live_artwork_eq(s.engine.document(), &painted);
        } else {
            assert_live_artwork_eq(s.engine.document(), &painted);
        }
    }
}

#[test]
fn scrub_transverse_allowance_sticky_rejection_and_guard_cases() {
    let is_cleared = |s: &UiSession<Recorder>, painted_cp: u64| {
        s.engine.checkpoint() != painted_cp
            && s.engine.document().target_operations(s.engine.document().working.target.unwrap()).unwrap().is_empty()
    };

    for (dy, expect_clear) in [(20., true), (30., true), (30.05, false)] {
        let mut s = painted_session();
        let painted = s.engine.document().clone();
        let painted_cp = s.engine.checkpoint();
        let camera = s.state.camera.view();
        scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], 0, 3);
        scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], 100, 3);
        assert_eq!(s.state.camera.view(), camera, "view stays still while scrubbing");
        finger(&mut s, 10, ContactPhase::Move, [330., 400. + dy], 150);
        scrub_contacts(&mut s, ContactPhase::Move, [0., 0.], 200, 3);
        scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], 300, 3);
        assert_eq!(is_cleared(&s, painted_cp), expect_clear, "horizontal dy={dy}");
        if expect_clear {
            assert_eq!(s.state.camera.view(), camera, "completed scrub leaves starting camera intact");
            let cp = s.engine.checkpoint();
            scrub_contacts(&mut s, ContactPhase::Move, [0., 0.], 350, 3);
            scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], 400, 3);
            scrub_contacts(&mut s, ContactPhase::Up, [60., 0.], 450, 3);
            assert_eq!(s.engine.checkpoint(), cp, "single clear per contact group");
            assert_eq!(s.state.camera.view(), camera, "survivors cannot pan after clear");
            invoke(&mut s, CommandId::Undo);
            assert_live_artwork_eq(s.engine.document(), &painted);
        } else {
            scrub_contacts(&mut s, ContactPhase::Up, [60., 0.], 450, 3);
            assert_live_artwork_eq(s.engine.document(), &painted);
            assert_eq!(s.state.camera.view(), camera, "rejected scrub leaves view unchanged");
        }
    }

    for degrees in [30.0_f32, 135.0_f32] {
        let angle = degrees.to_radians();
        let axis = [angle.cos(), angle.sin()];
        let perp = [-axis[1], axis[0]];
        let along = |d: f32, p: f32| [axis[0] * d + perp[0] * p, axis[1] * d + perp[1] * p];
        for (perp_d, expect_clear) in [(20., true), (29.9, true), (30.5, false)] {
            let mut s = painted_session();
            let painted = s.engine.document().clone();
            let painted_cp = s.engine.checkpoint();
            let camera = s.state.camera.view();
            scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], 0, 3);
            scrub_contacts(&mut s, ContactPhase::Move, along(60., 0.), 100, 3);
            let drift = along(30., perp_d);
            finger(&mut s, 10, ContactPhase::Move, [300. + drift[0], 400. + drift[1]], 150);
            scrub_contacts(&mut s, ContactPhase::Move, [0.; 2], 200, 3);
            scrub_contacts(&mut s, ContactPhase::Move, along(60., 0.), 300, 3);
            scrub_contacts(&mut s, ContactPhase::Up, along(60., 0.), 400, 3);
            assert_eq!(is_cleared(&s, painted_cp), expect_clear, "rotated {degrees}deg perp={perp_d}");
            if expect_clear {
                assert_eq!(s.state.camera.view(), camera);
                invoke(&mut s, CommandId::Undo);
                assert_live_artwork_eq(s.engine.document(), &painted);
            } else {
                assert_live_artwork_eq(s.engine.document(), &painted);
            }
        }
    }

    for (dy, expect_clear) in [(36., true), (36.1, false)] {
        let mut s = painted_session();
        s.set_touch_policy(TouchPolicy { hold_ms: 400, slop: 12., ..Default::default() }).unwrap();
        let painted = s.engine.document().clone();
        let painted_cp = s.engine.checkpoint();
        let camera = s.state.camera.view();
        scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], 0, 3);
        scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], 100, 3);
        finger(&mut s, 10, ContactPhase::Move, [330., 400. + dy], 150);
        scrub_contacts(&mut s, ContactPhase::Move, [0., 0.], 200, 3);
        scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], 300, 3);
        scrub_contacts(&mut s, ContactPhase::Up, [60., 0.], 400, 3);
        assert_eq!(is_cleared(&s, painted_cp), expect_clear, "scaled slop=12 dy={dy}");
        if expect_clear {
            assert_eq!(s.state.camera.view(), camera);
            invoke(&mut s, CommandId::Undo);
            assert_live_artwork_eq(s.engine.document(), &painted);
        } else {
            assert_live_artwork_eq(s.engine.document(), &painted);
        }
    }

    for (leg, expect_clear) in [(15., false), (16., true)] {
        let mut s = painted_session();
        let painted = s.engine.document().clone();
        let painted_cp = s.engine.checkpoint();
        scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], 0, 3);
        scrub_contacts(&mut s, ContactPhase::Move, [leg, 0.], 100, 3);
        scrub_contacts(&mut s, ContactPhase::Move, [0., 0.], 200, 3);
        scrub_contacts(&mut s, ContactPhase::Move, [leg, 0.], 300, 3);
        scrub_contacts(&mut s, ContactPhase::Up, [leg, 0.], 400, 3);
        assert_eq!(is_cleared(&s, painted_cp), expect_clear, "leg={leg}");
        if !expect_clear { assert_live_artwork_eq(s.engine.document(), &painted); }
    }

    let mut late = painted_session();
    let painted = late.engine.document().clone();
    scrub_contacts(&mut late, ContactPhase::Down, [0.; 2], 0, 3);
    scrub_contacts(&mut late, ContactPhase::Move, [60., 0.], 100, 3);
    finger(&mut late, 10, ContactPhase::Move, [330., 420.], 150);
    scrub_contacts(&mut late, ContactPhase::Move, [0., 0.], 250, 3);
    scrub_contacts(&mut late, ContactPhase::Move, [60., 0.], 2001, 3);
    scrub_contacts(&mut late, ContactPhase::Up, [60., 0.], 2050, 3);
    assert_live_artwork_eq(late.engine.document(), &painted);

    let mut locked = painted_session();
    layer(&mut locked, LayerAction::Lock { id: 1, value: true });
    let painted = locked.engine.document().clone();
    let camera = locked.state.camera.view();
    scrub_contacts(&mut locked, ContactPhase::Down, [0.; 2], 0, 3);
    scrub_contacts(&mut locked, ContactPhase::Move, [60., 0.], 100, 3);
    finger(&mut locked, 10, ContactPhase::Move, [330., 420.], 150);
    scrub_contacts(&mut locked, ContactPhase::Move, [0., 0.], 200, 3);
    scrub_contacts(&mut locked, ContactPhase::Move, [60., 0.], 300, 3);
    scrub_contacts(&mut locked, ContactPhase::Up, [60., 0.], 400, 3);
    assert_eq!(locked.engine.document(), &painted);
    assert_eq!(locked.state.camera.view(), camera);

    for extra_kind in [0u8, 1] {
        let mut s = painted_session();
        let painted = s.engine.document().clone();
        scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], 0, 3);
        scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], 100, 3);
        if extra_kind == 0 {
            finger(&mut s, 13, ContactPhase::Down, [540., 400.], 120);
            finger(&mut s, 13, ContactPhase::Up, [540., 400.], 130);
            finger(&mut s, 10, ContactPhase::Move, [330., 420.], 150);
            scrub_contacts(&mut s, ContactPhase::Move, [0., 0.], 200, 3);
            scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], 300, 3);
            scrub_contacts(&mut s, ContactPhase::Up, [60., 0.], 400, 3);
        } else {
            finger(&mut s, 10, ContactPhase::Up, [360., 400.], 120);
            finger(&mut s, 13, ContactPhase::Down, [360., 400.], 130);
            for (t, dx) in [(200, 0.), (300, 60.)] {
                finger(&mut s, 13, ContactPhase::Move, [300. + dx, 400.], t);
                finger(&mut s, 11, ContactPhase::Move, [380. + dx, 400.], t);
                finger(&mut s, 12, ContactPhase::Move, [460. + dx, 400.], t);
            }
            finger(&mut s, 13, ContactPhase::Up, [360., 400.], 400);
            finger(&mut s, 11, ContactPhase::Up, [440., 400.], 400);
            finger(&mut s, 12, ContactPhase::Up, [520., 400.], 400);
        }
        assert_live_artwork_eq(s.engine.document(), &painted);
    }

    let mut active_pair = painted_session();
    let painted = active_pair.engine.document().clone();
    finger(&mut active_pair, 10, ContactPhase::Down, [300., 400.], 0);
    finger(&mut active_pair, 11, ContactPhase::Down, [380., 400.], 10);
    finger(&mut active_pair, 10, ContactPhase::Move, [330., 400.], 50);
    finger(&mut active_pair, 11, ContactPhase::Move, [410., 400.], 50);
    finger(&mut active_pair, 12, ContactPhase::Down, [460., 400.], 250);
    for (step, dx) in [60., 0., 60.].into_iter().enumerate() {
        let t = 300 + step as u64 * 100;
        finger(&mut active_pair, 10, ContactPhase::Move, [330. + dx, 400.], t);
        finger(&mut active_pair, 11, ContactPhase::Move, [410. + dx, 400.], t);
        finger(&mut active_pair, 12, ContactPhase::Move, [460. + dx, 400.], t);
    }
    finger(&mut active_pair, 10, ContactPhase::Up, [390., 400.], 600);
    finger(&mut active_pair, 11, ContactPhase::Up, [470., 400.], 600);
    finger(&mut active_pair, 12, ContactPhase::Up, [520., 400.], 600);
    assert_live_artwork_eq(active_pair.engine.document(), &painted);
}

#[test]
fn trackpad_scrub_preserves_native_navigation_and_does_not_dispatch_taps() {
    let mut s = painted_session();
    s.state.platform = Platform::Mac;
    let contacts = |s: &mut UiSession<Recorder>, phase, offset: f32, ms: u64, count| {
        for id in 0..count {
            let input = serde_json::json!({"type": "trackpad_touch", "id": id, "phase": phase,
                "position": [100. + 30. * id as f32 + offset, 100. + offset], "time_ns": 1_000_000_000 + ms * 1_000_000});
            s.input(serde_json::from_value(input).unwrap()).unwrap();
        }
    };
    let painted = s.engine.document().clone();
    contacts(&mut s, "down", 0., 0, 2);
    let camera = s.state.camera.view();
    s.scroll([400., 400.], [20., 30.], 2., false, true).unwrap();
    assert_ne!(s.state.camera.view(), camera, "two-finger trackpad scrolling stays native");
    contacts(&mut s, "up", 0., 100, 2);
    assert_live_artwork_eq(s.engine.document(), &painted,);
    let camera = s.state.camera.view();
    contacts(&mut s, "down", 0., 1000, 3);
    for (step, offset) in [60., 0., 60.].into_iter().enumerate() {
        contacts(&mut s, "move", offset, 1100 + step as u64 * 100, 3);
        s.scroll([400., 400.], [20., 30.], 2., false, true).unwrap();
        s.multi_touch_gesture([400., 400.], [400., 400.], 1.2, 0.1).unwrap();
        assert_eq!(s.state.camera.view(), camera, "native navigation yields to three-finger contacts");
    }
    contacts(&mut s, "up", 60., 1400, 3);
    let cleared = s.engine.document();
    assert!(cleared.target_operations(cleared.working.target.unwrap()).unwrap().is_empty());
    invoke(&mut s, CommandId::Undo);
    assert_live_artwork_eq(s.engine.document(), &painted);
    contacts(&mut s, "down", 0., 2000, 3);
    contacts(&mut s, "up", 0., 2100, 3);
    assert_live_artwork_eq(s.engine.document(), &painted,);
    s.multi_touch_gesture([400., 400.], [400., 400.], 1.2, 0.1).unwrap();
    assert_ne!(s.state.camera.view(), camera, "native gestures resume after release");
}

#[test]
fn two_and_three_finger_taps_undo_and_redo() {
    let mut s = painted_session();
    let painted = s.engine.document().clone();
    let camera = s.state.camera.clone();
    tap(&mut s, 2, 0, 150);
    assert_ne!(s.engine.document().artwork.paint, painted.artwork.paint);
    let undone = s.engine.document().clone();
    assert_eq!(s.state.camera.view(), camera.view(), "tap jitter never moves the view");
    assert_eq!(s.state.camera.revision, camera.revision);
    tap(&mut s, 3, 1000, 150);
    assert_live_artwork_eq(s.engine.document(), &painted);
    tap(&mut s, 2, 2000, 150);
    tap(&mut s, 4, 3000, 150);
    assert_live_artwork_eq(s.engine.document(), &undone);
}

#[test]
fn taps_fail_when_held_moved_staggered_or_untimed() {
    let mut s = painted_session();
    bind(&mut s, "touch.tap.2", "command.AddLayer");
    let painted = s.engine.document().clone();
    tap(&mut s, 2, 0, 900);
    assert_eq!(s.engine.document(), &painted, "a long press is not a tap");
    finger(&mut s, 10, ContactPhase::Down, [300., 400.], 2000);
    finger(&mut s, 11, ContactPhase::Down, [400., 400.], 2010);
    finger(&mut s, 11, ContactPhase::Move, [460., 400.], 2050);
    finger(&mut s, 10, ContactPhase::Up, [300., 400.], 2100);
    finger(&mut s, 11, ContactPhase::Up, [460., 400.], 2110);
    assert_eq!(s.engine.document(), &painted, "a pinch is not a tap");
    finger(&mut s, 10, ContactPhase::Down, [300., 400.], 3000);
    finger(&mut s, 11, ContactPhase::Down, [400., 400.], 3510);
    finger(&mut s, 10, ContactPhase::Up, [300., 400.], 3050);
    finger(&mut s, 12, ContactPhase::Down, [350., 400.], 3060);
    finger(&mut s, 11, ContactPhase::Up, [400., 400.], 3100);
    finger(&mut s, 12, ContactPhase::Up, [350., 400.], 3120);
    assert_eq!(s.engine.document(), &painted, "rolling contacts are not a tap");
    finger(&mut s, 10, ContactPhase::Down, [300., 400.], 4000);
    finger(&mut s, 11, ContactPhase::Down, [400., 400.], 4010);
    finger(&mut s, 11, ContactPhase::Cancel, [400., 400.], 4020);
    finger(&mut s, 10, ContactPhase::Up, [300., 400.], 4050);
    assert_eq!(s.engine.document(), &painted, "cancellation is not a tap");
    for (id, phase) in [(10, ContactPhase::Down), (11, ContactPhase::Down), (10, ContactPhase::Up), (11, ContactPhase::Up)] {
        s.input(pointer_input(id, phase, PointerKind::Touch, PointerButton::Primary, [300., 400.], 0))
        .unwrap();
    }
    assert_eq!(s.engine.document(), &painted);
}

#[test]
fn taps_yield_to_pens_strokes_and_the_picker() {
    let mut s = painted_session();
    let painted = s.engine.document().clone();
    finger(&mut s, 10, ContactPhase::Down, [300., 400.], 0);
    finger(&mut s, 11, ContactPhase::Down, [400., 400.], 10);
    s.input(pointer_input(1, ContactPhase::Down, PointerKind::Pen, PointerButton::Primary, [500., 500.], 1))
    .unwrap();
    s.input(pointer_input(1, ContactPhase::Up, PointerKind::Pen, PointerButton::Primary, [500., 500.], 2))
    .unwrap();
    finger(&mut s, 10, ContactPhase::Up, [300., 400.], 50);
    finger(&mut s, 11, ContactPhase::Up, [400., 400.], 60);
    assert_live_artwork_eq(s.engine.document(), &painted);
    s.pen(event(&s, 10, PenPhase::Down, 1.));
    tap(&mut s, 2, 1000, 100);
    s.pen(event(&s, 11, PenPhase::Up, 1.));
    s.frame(12, 12).unwrap();
    let stroked = s.engine.document().clone();
    assert_ne!(stroked.artwork.paint, painted.artwork.paint, "a stroke owns the canvas");
    finger(&mut s, 10, ContactPhase::Down, [300., 400.], 3000);
    s.frame(4_500_000_000, 4_500_000_000).unwrap();
    assert!(s.color_picker_overlay().is_some());
    finger(&mut s, 11, ContactPhase::Down, [400., 400.], 3510);
    finger(&mut s, 11, ContactPhase::Up, [400., 400.], 3550);
    finger(&mut s, 10, ContactPhase::Up, [300., 400.], 3560);
    s.frame(13, 13).unwrap();
    assert_live_artwork_eq(s.engine.document(), &stroked);
}

fn bind(s: &mut UiSession<Recorder>, trigger: &str, id: &str) {
    s.dispatch(UiAction::Invoke { command: CommandId::KeyboardShortcuts }).unwrap();
    preference(s, PreferenceAction::OpenActionPicker { trigger: trigger.into() });
    preference(s, PreferenceAction::ChooseAction { id: id.into() });
    assert!(s.preferences().unwrap().error.is_none());
    s.dispatch(UiAction::CloseSettings).unwrap();
}

#[test]
fn tap_bindings_are_configurable_and_validated() {
    let mut s = painted_session();
    let painted = s.engine.document().clone();
    bind(&mut s, "touch.tap.2", "");
    assert_eq!(s.state.settings.gestures.get("touch.tap.2").map(String::as_str), Some(""));
    tap(&mut s, 2, 0, 100);
    assert_eq!(s.engine.document(), &painted);
    s.dispatch(UiAction::Invoke { command: CommandId::KeyboardShortcuts }).unwrap();
    preference(&mut s, PreferenceAction::OpenActionPicker { trigger: "touch.tap.3".into() });
    let picker = s.preferences().unwrap().shortcut_page.picker.unwrap();
    assert_eq!(picker.title, "Three-finger tap");
    let actions: Vec<_> = picker.sections.iter().flat_map(|s| &s.actions).collect();
    assert!(actions.iter().any(|a| a.id == "command.Redo" && a.selected));
    assert!(!actions.iter().any(|a| a.id.starts_with("hold.") || a.id == "canvas.pan"), "taps cannot hold");
    assert!(actions.len() > 100, "every instant action is available");
    preference(&mut s, PreferenceAction::SearchActionPicker { query: "search com".into() });
    let picker = s.preferences().unwrap().shortcut_page.picker.unwrap();
    assert_eq!(picker.sections.iter().flat_map(|s| &s.actions).map(|a| a.id.as_str()).collect::<Vec<_>>(), ["command.SearchCommands"]);
    preference(&mut s, PreferenceAction::ChooseAction { id: "hold.eyedropper".into() });
    assert!(s.preferences().unwrap().error.unwrap().contains("cannot hold"));
    preference(&mut s, PreferenceAction::ChooseAction { id: "command.SearchCommands".into() });
    assert!(s.preferences().unwrap().shortcut_page.picker.is_none());
    s.dispatch(UiAction::CloseSettings).unwrap();
    tap(&mut s, 3, 1000, 100);
    assert!(s.state.command_search.is_some());
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Close }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::KeyboardShortcuts }).unwrap();
    preference(&mut s, PreferenceAction::ResetTrigger { trigger: "touch.tap.2".into() });
    assert!(!s.state.settings.gestures.contains_key("touch.tap.2"));
    let mut settings = Settings::default();
    settings.gestures.insert("touch.tap.2".into(), "hold.eyedropper".into());
    assert!(settings.validate().is_err());
    settings.gestures.insert("touch.tap.2".into(), "command.Nope".into());
    assert!(settings.validate().is_err());
    settings.gestures = [("touch.tap.9".to_string(), String::new())].into();
    assert!(settings.validate().is_err());
    settings.gestures = [("pen.button.primary".to_string(), "hold.eyedropper".to_string())].into();
    settings.validate().unwrap();
    let saved = serde_json::to_value(&settings).unwrap();
    assert_eq!(serde_json::from_value::<Settings>(saved).unwrap(), settings);
    assert!(serde_json::to_value(Settings::default()).unwrap().get("gestures").is_none());
    let triggers = |platform| crate::shortcut_page::triggers(platform).map(|t| t.id).collect::<Vec<_>>();
    assert_eq!(triggers(Platform::Mac), ["pen.button.primary", "pen.button.secondary", "pen.button.tertiary"], "macOS reports tablet side buttons, not finger taps");
    assert_eq!(
        triggers(Platform::Ios),
        ["touch.tap.2", "touch.tap.3", "touch.tap.4", "pencil.double_tap", "pencil.squeeze"],
        "iPadOS reports finger taps and Apple Pencil gestures, not pen side buttons"
    );
    assert_eq!(
        triggers(Platform::Android),
        ["touch.tap.2", "touch.tap.3", "touch.tap.4", "pen.button.primary", "pen.button.secondary", "pen.button.tertiary"],
        "Android reports three side buttons and finger taps"
    );
    assert_eq!(
        triggers(Platform::Web),
        ["touch.tap.2", "touch.tap.3", "touch.tap.4", "pen.button.primary", "pen.button.secondary"],
        "Web reports two pen side buttons and finger taps"
    );
    assert_eq!(
        triggers(Platform::Windows),
        ["touch.tap.2", "touch.tap.3", "touch.tap.4", "pen.button.primary"],
        "Windows Ink reports one barrel button, and touchscreens report finger taps"
    );
    assert_eq!(triggers(Platform::Gtk).len(), 6);
}

#[test]
fn android_third_pen_button_binds_action_or_quick_menu_while_button_two_keeps_essentials() {
    let mut s = session(Platform::Android);
    let press = |s: &mut UiSession<Recorder>, button, pressed| {
        s.input(UiInput::PenButton { button, pressed, position: None }).unwrap()
    };
    assert!(!press(&mut s, PenButton::Tertiary, true).handled, "Pen button 3 has no default");
    assert!(s.state.customization.quick_menu.is_none());
    assert!(press(&mut s, PenButton::Secondary, true).handled, "Pen button 2 opens Essentials");
    assert_eq!(s.state.customization.quick_menu.as_ref().and_then(|d| d.quick_menu.as_ref()).map(|q| q.menu), Some(STARTER_QUICK_MENU_ID));
    press(&mut s, PenButton::Secondary, false);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    bind(&mut s, "pen.button.tertiary", "command.Eraser");
    assert!(press(&mut s, PenButton::Tertiary, true).handled);
    assert!(s.command(CommandId::Eraser).selected, "Pen button 3 runs its bound action");
    press(&mut s, PenButton::Tertiary, false);
    assert!(!s.command(CommandId::Eraser).selected);
    assert!(press(&mut s, PenButton::Secondary, true).handled);
    assert_eq!(s.state.customization.quick_menu.as_ref().and_then(|d| d.quick_menu.as_ref()).map(|q| q.menu), Some(STARTER_QUICK_MENU_ID));
    press(&mut s, PenButton::Secondary, false);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: COLOR_QUICK_MENU_ID,
            opener: QuickMenuOpener::Gesture { trigger: "pen.button.tertiary".into() },
            replace: true,
        },
    }).unwrap();
    assert!(press(&mut s, PenButton::Tertiary, true).handled);
    assert_eq!(s.state.customization.quick_menu.as_ref().and_then(|d| d.quick_menu.as_ref()).map(|q| q.menu), Some(COLOR_QUICK_MENU_ID));
    press(&mut s, PenButton::Tertiary, false);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();
    assert!(press(&mut s, PenButton::Secondary, true).handled);
    assert_eq!(s.state.customization.quick_menu.as_ref().and_then(|d| d.quick_menu.as_ref()).map(|q| q.menu), Some(STARTER_QUICK_MENU_ID));
    press(&mut s, PenButton::Secondary, false);
}

#[test]
fn pen_buttons_are_opt_in_and_use_the_hold_lifecycle() {
    let mut s = session(Platform::Gtk);
    let preset = s.state.brush.preset;
    let press = |s: &mut UiSession<Recorder>, button, pressed| {
        s.input(UiInput::PenButton { button, pressed, position: None }).unwrap()
    };
    assert!(press(&mut s, PenButton::Primary, true).handled, "the lower side button samples color by default");
    assert!(sampling(&s));
    assert!(press(&mut s, PenButton::Primary, false).handled);
    assert!(painting_with(&s, preset));
    assert!(press(&mut s, PenButton::Secondary, true).handled, "the upper side button opens the starter quick menu by default");
    assert!(s.state.customization.quick_menu.is_some());
    press(&mut s, PenButton::Secondary, false);
    s.dispatch(UiAction::QuickMenu { action: crate::QuickMenuAction::Close }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: crate::QuickMenuAction::RemoveOpener {
            menu: crate::STARTER_QUICK_MENU_ID,
            opener: crate::QuickMenuOpener::Gesture { trigger: "pen.button.secondary".into() },
        },
    }).unwrap();
    assert!(!press(&mut s, PenButton::Secondary, true).handled, "unbound buttons stay with the driver");
    assert!(!press(&mut s, PenButton::Secondary, false).handled);
    assert!(painting_with(&s, preset));
    bind(&mut s, "pen.button.primary", "canvas.pan");
    assert!(press(&mut s, PenButton::Primary, true).handled);
    assert!(!s.pointer_contact_paints(PointerKind::Pen, PointerButton::Primary, [500., 500.]), "choosing another action replaces the default");
    assert!(press(&mut s, PenButton::Primary, false).handled);
    bind(&mut s, "pen.button.primary", "hold.eyedropper");

    bind(&mut s, "pen.button.secondary", "canvas.pan");
    assert!(press(&mut s, PenButton::Secondary, true).handled);
    assert!(!s.pointer_contact_paints(PointerKind::Pen, PointerButton::Primary, [500., 500.]), "a held pan button turns contacts into navigation");
    press(&mut s, PenButton::Secondary, false);
    assert!(s.pointer_contact_paints(PointerKind::Pen, PointerButton::Primary, [500., 500.]));

    s.pen(event(&s, 1, PenPhase::Down, 1.));
    press(&mut s, PenButton::Primary, true);
    assert!(painting_with(&s, preset), "a button change never splits the stroke");
    s.pen(event(&s, 2, PenPhase::Move, 1.));
    s.pen(event(&s, 3, PenPhase::Up, 1.));
    s.frame(4, 4).unwrap();
    assert!(sampling(&s));
    s.input(UiInput::Blur).unwrap();
    assert!(painting_with(&s, preset));
    assert!(!press(&mut s, PenButton::Primary, false).handled);

    bind(&mut s, "pen.button.primary", "command.Undo");
    let before = s.engine.document().clone();
    assert!(press(&mut s, PenButton::Primary, true).handled);
    press(&mut s, PenButton::Primary, false);
    assert_ne!(s.engine.document(), &before);
}

#[test]
fn buttons_and_keys_preserve_an_owned_stroke() {
    for end in [Some(PenPhase::Up),Some(PenPhase::Cancel),None] {
        let mut s=session(Platform::Gtk);
        bind(&mut s,"pen.button.secondary","command.Eraser");
        let preset=s.state.brush.preset;
        let before=s.engine.checkpoint();
        let route=|s:&mut UiSession<Recorder>,sequence,phase,button| {
            let event=event(s,sequence,phase,1.);
            let contact=match phase {PenPhase::Down=>ContactPhase::Down,PenPhase::Move=>ContactPhase::Move,
                PenPhase::Up=>ContactPhase::Up,_=>ContactPhase::Cancel};
            let reply=s.input(pointer_input(1,contact,PointerKind::Pen,button,
                [event.surface_position.x,event.surface_position.y],event.timestamp_ns)).unwrap();
            if reply.paint {s.pen(event);}
            reply.paint
        };
        assert!(route(&mut s,1,PenPhase::Down,PointerButton::Primary));
        assert!(route(&mut s,2,PenPhase::Move,PointerButton::Primary));
        s.frame(30_000_000,30_000_000).unwrap();
        assert!(s.engine.has_active_stroke());
        for button in [PointerButton::Pan,PointerButton::Other] {
            for phase in [PenPhase::Down,PenPhase::Up] {
                assert!(!route(&mut s,3,phase,button),"{button:?}/{phase:?} cannot replace the tip");
            }
        }
        assert!(!route(&mut s,3,PenPhase::Down,PointerButton::Primary));
        assert!(!s.input(pointer_input(1,ContactPhase::Cancel,PointerKind::Mouse,
            PointerButton::Primary,[300.;2],30_000_000)).unwrap().paint);
        for button in [PenButton::Primary,PenButton::Secondary,PenButton::Tertiary] {
            for pressed in [true,false] {s.input(UiInput::PenButton {button,pressed, position: None }).unwrap();}
            assert!(painting_with(&s,preset),"{button:?}: the owned stroke keeps its tool");
        }
        for name in ["q","Shift","Control","Alt"," ","e","b","z","Escape"] {
            for pressed in [true,false] {key(&mut s,name,pressed,name=="z",false);}
            assert!(s.engine.has_active_stroke(),"{name}: the owned stroke stays active");
            assert_eq!(s.engine.checkpoint(),before,"{name}: no stroke or edit ends early");
        }
        assert!(route(&mut s,4,PenPhase::Move,PointerButton::Primary));
        s.frame(50_000_000,50_000_000).unwrap();
        if let Some(end)=end {assert!(route(&mut s,6,end,PointerButton::Primary));}
        else {
            assert!(s.input(UiInput::Blur).unwrap().cancel_paint);
            s.pen(event(&s,6,PenPhase::Cancel,1.));
        }
        s.frame(70_000_000,70_000_000).unwrap();
        s.frame(1_000_000_000,1_000_000_000).unwrap();
        assert_eq!(s.engine.metrics().committed_strokes,1,"{end:?}: preserve the prefix and finish once");
        assert_ne!(s.engine.checkpoint(),before);
        invoke(&mut s,CommandId::Undo);
        assert_eq!(s.engine.checkpoint(),before);
    }
}

#[test]
fn a_new_drawing_keeps_the_hosts_tap_timing() {
    let mut s = painted_session();
    s.set_touch_policy(TouchPolicy { hold_ms: 900, double_tap_ms: 300, slop: 24. }).unwrap();
    let mut next = painted_session();
    next.inherit_window_state(&s).unwrap();
    let painted = next.engine.document().clone();
    tap(&mut next, 2, 0, 700);
    assert_eq!(next.engine.document().artwork.paint, painted.artwork.paint, "700ms chord tap exceeds 500ms chord window");
    finger(&mut next, 10, ContactPhase::Down, [300., 400.], 1000);
    finger(&mut next, 11, ContactPhase::Down, [400., 400.], 1010);
    next.frame(2_909_999_999, 2_909_999_999).unwrap();
    assert_eq!(next.engine.document().artwork.paint, painted.artwork.paint, "inherited 900ms hold does not fire at 899ms");
    next.frame(2_910_000_000, 2_910_000_000).unwrap();
    assert_ne!(next.engine.document().artwork.paint, painted.artwork.paint, "inherited 900ms hold fires at 900ms");

    let mut a11y = painted_session();
    let policy = TouchPolicy { hold_ms: 2500, double_tap_ms: 300, slop: 24. };
    a11y.set_touch_policy(policy).unwrap();
    let painted_a11y = a11y.engine.document().clone();
    finger(&mut a11y, 1, ContactPhase::Down, [300., 400.], 0);
    finger(&mut a11y, 2, ContactPhase::Down, [400., 400.], 10);
    a11y.set_touch_policy(TouchPolicy { hold_ms: 200, double_tap_ms: 300, slop: 4. }).unwrap();
    a11y.frame(2_000_000_000, 2_000_000_000).unwrap();
    assert_eq!(a11y.engine.document().artwork.paint, painted_a11y.artwork.paint, "in-flight hold latches starting 2500ms policy");
    a11y.frame(3_510_000_000, 3_510_000_000).unwrap();
    assert_ne!(a11y.engine.document().artwork.paint, painted_a11y.artwork.paint, "latched 2500ms hold fires at 2500ms");
    let round_trip: TouchPolicy = serde_json::from_str(r#"{"tap_ms":650,"slop":12.0}"#).unwrap();
    assert_eq!(round_trip, TouchPolicy { hold_ms: 650, double_tap_ms: 300, slop: 12.0 });
    let json = serde_json::to_value(round_trip).unwrap();
    assert_eq!(json["tap_ms"], 650);
    assert_eq!(json["slop"], 12.0);
}

#[test]
fn stylus_actions_switch_to_the_eraser_or_the_previous_tool() {
    let mut s = session(Platform::Ios);
    s.input(UiInput::PencilSettings {
        settings: PencilSettings {
            double_tap: PencilPreferredAction::SwitchEraser,
            squeeze: PencilPreferredAction::SwitchPrevious,
        },
    })
    .unwrap();
    let pen = s.state.brush.preset;
    let pencil = |s: &mut UiSession<Recorder>, gesture| {
        s.input(UiInput::PencilGesture { gesture, position: None }).unwrap()
    };
    assert!(!pencil(&mut s, PencilGesture::Squeeze).handled, "there is no previous tool yet");
    assert!(pencil(&mut s, PencilGesture::DoubleTap).handled);
    assert!(s.command(CommandId::Eraser).selected);
    pencil(&mut s, PencilGesture::DoubleTap);
    assert!(painting_with(&s, pen), "switching again returns to the brush");

    invoke(&mut s, CommandId::Lasso);
    pencil(&mut s, PencilGesture::Squeeze);
    assert!(painting_with(&s, pen));
    pencil(&mut s, PencilGesture::Squeeze);
    assert!(s.command(CommandId::Lasso).selected);

    bind(&mut s, "pen.button.primary", "hold.eyedropper");
    s.input(UiInput::PenButton { button: PenButton::Primary, pressed: true , position: None }).unwrap();
    s.input(UiInput::PenButton { button: PenButton::Primary, pressed: false , position: None }).unwrap();
    pencil(&mut s, PencilGesture::Squeeze);
    assert!(painting_with(&s, pen), "a held tool is not the previous tool");

    s.pen(event(&s, 1, PenPhase::Down, 1.));
    pencil(&mut s, PencilGesture::DoubleTap);
    assert!(painting_with(&s, pen), "a stroke keeps its tool");
    s.pen(event(&s, 2, PenPhase::Move, 1.));
    s.pen(event(&s, 3, PenPhase::Up, 1.));
    s.frame(4, 4).unwrap();
    assert!(s.command(CommandId::Eraser).selected, "the switch follows the stroke");

    s.dispatch(UiAction::Invoke { command: CommandId::KeyboardShortcuts }).unwrap();
    assert!(!pencil(&mut s, PencilGesture::DoubleTap).handled);
    assert!(s.command(CommandId::Eraser).selected);
}

#[test]
fn remote_and_gamepad_keys_share_canonical_names() {
    for (native, canonical, label) in [
        ("AudioVolumeUp", "volumeup", "Volume Up"),
        ("AudioRaiseVolume", "volumeup", "Volume Up"),
        ("XF86AudioRaiseVolume", "volumeup", "Volume Up"),
        ("XF86AudioPlay", "mediaplaypause", "Play/Pause"),
        ("AudioLowerVolume", "volumedown", "Volume Down"),
        ("MediaPlayPause", "mediaplaypause", "Play/Pause"),
        ("AudioNext", "mediatracknext", "Next Track"),
        ("gamepad_a", "gamepad_a", "Gamepad A"),
        ("gamepad_l2", "gamepad_l2", "Gamepad L2"),
        ("gamepad_up", "gamepad_up", "Gamepad ↑"),
        ("gamepad_start", "gamepad_start", "Gamepad Start"),
        ("F13", "f13", "F13"),
    ] {
        let chord = KeyChord::new(native, Modifiers::default());
        assert_eq!(chord.key, canonical);
        assert_eq!(chord.label(Platform::Android), label);
        chord.validate().unwrap();
    }
    assert!(KeyChord::new("gamepad_z", Modifiers::default()).validate().is_err());
    let mut s = session(Platform::Android);
    s.dispatch(UiAction::Invoke { command: CommandId::KeyboardShortcuts }).unwrap();
    preference(&mut s, PreferenceAction::BeginShortcut { id: CommandId::Undo.shortcut_id() });
    key(&mut s, "volumeup", true, false, false);
    preference(&mut s, PreferenceAction::ConfirmShortcut { replace: false, shown: None });
    key(&mut s, "volumeup", false, false, false);
    preference(&mut s, PreferenceAction::BeginShortcut { id: "tool_setting.size.increase".into() });
    key(&mut s, "gamepad_r1", true, false, false);
    preference(&mut s, PreferenceAction::ConfirmShortcut { replace: false, shown: None });
    key(&mut s, "gamepad_r1", false, false, false);
    s.dispatch(UiAction::CloseSettings).unwrap();
    s.pen(event(&s, 1, PenPhase::Down, 1.));
    s.pen(event(&s, 2, PenPhase::Up, 1.));
    s.frame(3, 3).unwrap();
    let size = s.state.brush.diameter;
    let press = |s: &mut UiSession<Recorder>, name: &str, repeat: bool| {
        s.input(UiInput::Key {
            latin: None,
            key: name.into(),
            pressed: true,
            repeat,
            modifiers: Modifiers::default(),
            editing: false,
            divider: None,
        })
        .unwrap()
    };
    assert!(press(&mut s, "gamepad_r1", false).handled);
    assert!(press(&mut s, "gamepad_r1", true).handled);
    key(&mut s, "gamepad_r1", false, false, false);
    assert!(s.state.brush.diameter > size, "repeats step while the button is held");
    assert!(press(&mut s, "AudioVolumeUp", false).handled);
    assert!(!s.command(CommandId::Undo).enabled);
    assert!(!press(&mut s, "volumedown", false).handled, "unbound device keys stay with the system");
}

#[test]
fn stick_axes_navigate_with_dead_zones_and_stop_on_blur() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let axes = |s: &mut UiSession<Recorder>, pan: [f32; 2], zoom: f32| {
        s.input(UiInput::Axes { pan, zoom }).unwrap()
    };
    let camera = s.state.camera.clone();
    assert!(!axes(&mut s, [0.1, -0.1], 0.12).change.canvas_wake, "drift inside the dead zone");
    assert!(s.frame_demand() == layer_render::FrameDemand::Wait);
    assert!(axes(&mut s, [1., 0.], 0.).change.canvas_wake);
    assert!(s.frame_demand() != layer_render::FrameDemand::Wait);
    s.frame(1_000_000_000, 1_000_000_000).unwrap();
    let change = s.frame(1_016_000_000, 1_016_000_000).unwrap();
    assert!(change.regions & regions::CAMERA != 0 && change.canvas_wake);
    let moved = s.state.camera.clone();
    assert!(moved.translation[0] < camera.translation[0], "right stick deflection pans toward the right");
    assert_eq!(moved.zoom, camera.zoom);
    s.frame(1_500_000_000, 1_500_000_000).unwrap();
    let step = camera.translation[0] - moved.translation[0];
    assert!(moved.translation[0] - s.state.camera.translation[0] < step * 10., "long frame gaps are clamped");
    axes(&mut s, [0., 0.], 1.);
    s.frame(2_000_000_000, 2_000_000_000).unwrap();
    s.frame(2_100_000_000, 2_100_000_000).unwrap();
    assert!(s.state.camera.zoom > moved.zoom, "positive zoom deflection zooms in");
    s.input(UiInput::Blur).unwrap();
    assert!(s.frame_demand() == layer_render::FrameDemand::Wait);
    let stopped = s.state.camera.clone();
    s.frame(2_200_000_000, 2_200_000_000).unwrap();
    assert_eq!(s.state.camera, stopped);
    assert!(s.input(UiInput::Axes { pan: [2., 0.], zoom: 0. }).is_err());
    axes(&mut s, [1., 0.], 0.);
    s.pen(event(&s, 5, PenPhase::Down, 1.));
    s.frame(3_000_000_000, 3_000_000_000).unwrap();
    s.frame(3_050_000_000, 3_050_000_000).unwrap();
    assert_eq!(s.state.camera.translation, stopped.translation, "a stroke keeps the view still");
}

fn stroke(s: &mut UiSession<Recorder>, first: u64) {
    s.pen(event(s, first, PenPhase::Down, 1.));
    s.pen(event(s, first + 1, PenPhase::Move, 1.));
    s.pen(event(s, first + 2, PenPhase::Up, 1.));
    s.frame(first + 3, first + 3).unwrap();
}

#[test]
fn refused_brush_strokes_raise_a_notice_and_paint_nothing() {
    let mut s = session(Platform::Gtk);
    layer(&mut s, LayerAction::Lock { id: 1, value: true });
    let revision = s.engine.document().revision;
    stroke(&mut s, 1);
    assert_eq!(notice_text(&s), Some("The active layer is locked"));
    assert_eq!(s.engine.document().revision, revision, "no stroke and no history");
    let first = s.state.notice.as_ref().unwrap().id;
    stroke(&mut s, 10);
    assert!(s.state.notice.as_ref().unwrap().id > first, "a repeated refusal is shown again");
    layer(&mut s, LayerAction::Lock { id: 1, value: false });
    layer(&mut s, LayerAction::New { group: true, clipped: false });
    stroke(&mut s, 30);
    assert_eq!(notice_text(&s), Some("A group has no pixels of its own. Select a layer inside it."));
    s.dispatch(UiAction::SelectLayer { id: 1 }).unwrap();
    let revision = s.engine.document().revision;
    stroke(&mut s, 40);
    assert_eq!(s.state.notice, None, "a stroke that paints clears the notice");
    assert_ne!(s.engine.document().revision, revision);
}

#[test]
fn erasing_under_alpha_lock_is_refused_with_a_notice() {
    let mut s = session(Platform::Gtk);
    layer(&mut s, LayerAction::AlphaLock { id: 1, value: true });
    invoke(&mut s, CommandId::Eraser);
    let revision = s.engine.document().revision;
    stroke(&mut s, 1);
    assert_eq!(notice_text(&s), Some("Alpha lock keeps this layer's transparency, so erasing has no effect"));
    assert_eq!(s.engine.document().revision, revision);
    invoke(&mut s, CommandId::Pen);
    let mut down = event(&s, 10, PenPhase::Down, 1.);
    down.tool = ToolKind::Eraser;
    s.pen(down);
    assert_eq!(s.engine.stroke_refusal(&down), Some(layer_engine::StrokeRefusal::AlphaLocked));
    s.pen(PenEvent { phase: PenPhase::Up, ..down });
    s.frame(11, 11).unwrap();
    assert_eq!(s.engine.document().revision, revision, "a pen's eraser end is refused too");
    stroke(&mut s, 20);
    assert_eq!(s.state.notice, None);
    assert_ne!(s.engine.document().revision, revision, "painting keeps working under alpha lock");
}

#[test]
fn mask_strokes_explain_dry_coverage_once_per_mask_session() {
    let mut s = session(Platform::Gtk);
    layer(&mut s, LayerAction::AddMask { id: 1, replace: false });
    layer(&mut s, LayerAction::Select { id: 1, mask: true });
    stroke(&mut s, 1);
    assert_eq!(s.state.notice, None, "a dry brush paints masks as configured");
    let mut brush = s.engine.configured_brush().clone();
    brush.execution = layer_core::BrushExecution::Smudge;
    s.engine.set_brush(brush).unwrap();
    let revision = s.engine.document().revision;
    stroke(&mut s, 10);
    assert_eq!(
        notice_text(&s),
        Some("Masks take dry coverage, so this brush paints without its wet or blending behavior")
    );
    assert_ne!(s.engine.document().revision, revision, "the mask stroke still paints");
    stroke(&mut s, 20);
    assert_eq!(s.state.notice, None, "shown once per mask-editing session");
    layer(&mut s, LayerAction::Select { id: 1, mask: false });
    layer(&mut s, LayerAction::Select { id: 1, mask: true });
    stroke(&mut s, 30);
    assert!(notice_text(&s).is_some_and(|t| t.starts_with("Masks take dry coverage")));
}

#[test]
fn retouch_strokes_refuse_masks_and_offer_a_reference_for_an_empty_layer() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::Clone);
    invoke(&mut s, CommandId::SelectionEditing);
    let revision = s.engine.document().revision;
    stroke(&mut s, 1);
    assert_eq!(notice_text(&s), Some("This layer is empty, so there's nothing to copy"));
    invoke(&mut s, CommandId::SelectionReference);
    stroke(&mut s, 10);
    assert_eq!(notice_text(&s), Some("This layer is empty, and there's no layer below it to copy from"));
    assert_eq!(s.engine.document().revision, revision, "refused retouch strokes paint nothing");

    layer(&mut s, LayerAction::New { group: false, clipped: false });
    stroke(&mut s, 20);
    let notice = s.state.notice.clone().unwrap();
    assert_eq!(notice.text, "This layer is empty, and no reference layer below it is marked");
    assert_eq!(notice.actions[0].label, "Use Current ink as Reference");
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: None }).unwrap();
    assert_eq!(s.engine.document().scene().references(), [OccurrenceHandle::from_index(0)].into());
    let revision = s.engine.document().revision;
    stroke(&mut s, 30);
    assert_eq!(s.state.notice, None, "the reference below is the source");
    assert_ne!(s.engine.document().revision, revision);

    let top = occurrence_token(s.engine.document().working.occurrence.unwrap());
    layer(&mut s, LayerAction::AddMask { id: top, replace: false });
    layer(&mut s, LayerAction::Select { id: top, mask: true });
    let revision = s.engine.document().revision;
    stroke(&mut s, 40);
    assert_eq!(notice_text(&s), Some("Return to the layer's artwork first"));
    assert_eq!(s.engine.document().revision, revision, "retouching never paints a mask");
}

#[test]
fn move_and_content_tools_explain_what_they_cannot_change() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::Move);
    layer(&mut s, LayerAction::Lock { id: 1, value: true });
    stroke(&mut s, 1);
    assert_eq!(notice_text(&s), Some("The active layer is locked"));
    assert!(s.layer_interaction.path.is_empty());
    s.dispatch(UiAction::SelectLayer { id: 2 }).unwrap();
    stroke(&mut s, 10);
    assert_eq!(notice_text(&s), Some("The selected layers cannot be moved together"));
    s.dispatch(UiAction::SelectLayer { id: 1 }).unwrap();
    for (command, text) in [
        (CommandId::Gradient, "The active layer is locked"),
        (CommandId::Figure, "The active layer is locked"),
    ] {
        invoke(&mut s, command);
        s.dismiss_notice();
        stroke(&mut s, 20);
        assert_eq!(notice_text(&s), Some(text), "{command:?}");
    }
    layer(&mut s, LayerAction::Lock { id: 1, value: false });
    layer(&mut s, LayerAction::Tool { tool: LayerCanvasTool::LassoFill });
    layer(&mut s, LayerAction::New { group: true, clipped: false });
    stroke(&mut s, 30);
    assert_eq!(notice_text(&s), Some("A group has no pixels of its own. Select a layer inside it."));
    s.dispatch(UiAction::SelectLayer { id: 1 }).unwrap();
    layer(&mut s, LayerAction::AddMask { id: 1, replace: false });
    layer(&mut s, LayerAction::Select { id: 1, mask: true });
    invoke(&mut s, CommandId::Gradient);
    stroke(&mut s, 40);
    assert_eq!(notice_text(&s), Some("Return to the layer's artwork first"));
}

#[test]
fn a_fill_click_without_content_raises_a_notice_at_press_but_not_outside_the_canvas() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::Fill);
    layer(&mut s, LayerAction::New { group: true, clipped: false });
    s.pen(event(&s, 1, PenPhase::Down, 1.));
    assert_eq!(notice_text(&s),Some("A group has no pixels of its own. Select a layer inside it."));
    s.pen(event(&s, 1, PenPhase::Up, 1.));
    let change = s.frame(2, 2).unwrap();
    assert_ne!(change.regions & regions::HOST, 0);
    assert_eq!(notice_text(&s), Some("A group has no pixels of its own. Select a layer inside it."));
    assert!(s.renderer_mut().region_requests.is_empty());
    let outside = PenEvent { surface_position: Point { x: -500., y: -500. }, ..event(&s, 3, PenPhase::Down, 1.) };
    s.pen(outside);
    s.pen(PenEvent { phase: PenPhase::Up, ..outside });
    s.frame(4, 4).unwrap();
    assert_eq!(s.state.notice, None, "a click outside the canvas stays silent");
}

#[test]
fn a_fill_larger_than_the_renderer_can_label_is_refused_with_a_notice() {
    let mut s = session(Platform::Gtk);
    s.renderer_mut().region_pixels = Some(0);
    invoke(&mut s, CommandId::Fill);
    let layers = s.engine.document().scene().order().len();
    s.pen(event(&s, 1, PenPhase::Down, 1.));
    s.pen(event(&s, 1, PenPhase::Up, 1.));
    s.frame(2, 2).unwrap();
    let refusal = s.localization().text(MessageId::DOCUMENTS_TOO_LARGE_MEMORY);
    assert_eq!(notice_text(&s), Some(refusal.as_ref()));
    assert!(s.renderer_mut().region_requests.is_empty() && s.state.host_error.is_none());
    assert_eq!(s.engine.document().scene().order().len(), layers);
    assert!(!s.engine.can_undo(), "the refused fill adds no undo step");
    s.renderer_mut().region_pixels = None;
    s.pen(event(&s, 3, PenPhase::Down, 1.));
    s.pen(event(&s, 3, PenPhase::Up, 1.));
    s.frame(4, 4).unwrap();
    assert_eq!(s.renderer_mut().region_requests.len(), 1, "a fill that fits is requested");
}

#[test]
fn notices_reject_stale_answers_and_clear_at_the_next_contact() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::Move);
    layer(&mut s, LayerAction::Lock { id: 1, value: true });
    stroke(&mut s, 1);
    let id = s.state.notice.as_ref().unwrap().id;
    assert!(s.state.notice.as_ref().unwrap().actions.is_empty());
    assert!(s.dispatch(UiAction::Notice { id: id + 1, accept: false, action: None }).is_err());
    assert!(s.dispatch(UiAction::Notice { id: id - 1, accept: true, action: None }).is_err());
    assert!(s.state.notice.is_some());
    let change = s.dispatch(UiAction::Notice { id, accept: false, action: None }).unwrap();
    assert_ne!(change.regions & regions::HOST, 0);
    assert_eq!(s.state.notice, None);
    assert!(s.dispatch(UiAction::Notice { id, accept: false, action: None }).is_err(), "a dismissed notice is stale");

    stroke(&mut s, 10);
    assert!(s.state.notice.is_some());
    let reply = s
        .input(pointer_input(7, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [300., 300.], 0))
        .unwrap();
    assert_ne!(reply.change.regions & regions::HOST, 0);
    assert_eq!(s.state.notice, None, "a canvas contact clears the notice");
    finger(&mut s, 7, ContactPhase::Up, [300., 300.], 1);

    stroke(&mut s, 20);
    layer(&mut s, LayerAction::Lock { id: 1, value: false });
    assert!(s.state.notice.is_some(), "an unrelated edit keeps the notice");
    stroke(&mut s, 30);
    assert_eq!(s.state.notice, None, "a pen-down that raises nothing new clears it");

    layer(&mut s, LayerAction::Lock { id: 1, value: true });
    stroke(&mut s, 40);
    assert!(s.state.notice.is_some());
    s.state.document_file.epoch += 1;
    let change = s.frame(50, 50).unwrap();
    assert_ne!(change.regions & regions::HOST, 0);
    assert_eq!(s.state.notice, None, "a document switch clears the notice");
}

#[test]
fn row_alpha_lock_toggle_preserves_target_and_has_one_undo_step() {
    let mut s = session(Platform::Android);
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let target = s.engine.document().working.occurrence.unwrap();
    let selected = s.engine.document().working.layer_selection.clone();
    assert_eq!(s.state.layers.iter().find(|l| l.id == 1).unwrap().right_swipe, Some(LayerAction::ToggleAlphaLock { id: 1 }));
    layer(&mut s, LayerAction::ToggleAlphaLock { id: 1 });
    assert!(s.engine.document().scene().occurrence(OccurrenceHandle::from_index(0)).unwrap().alpha_locked);
    assert_eq!(s.engine.document().working.occurrence.unwrap(), target);
    assert_eq!(s.engine.document().working.layer_selection, selected);
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    assert!(!s.engine.document().scene().occurrence(OccurrenceHandle::from_index(0)).unwrap().alpha_locked);
    s.dispatch(UiAction::Invoke { command: CommandId::Redo }).unwrap();
    assert!(s.engine.document().scene().occurrence(OccurrenceHandle::from_index(0)).unwrap().alpha_locked);
    layer(&mut s, LayerAction::ToggleAlphaLock { id: 1 });
    assert!(!s.engine.document().scene().occurrence(OccurrenceHandle::from_index(0)).unwrap().alpha_locked);
    layer(&mut s, LayerAction::Lock { id: 1, value: true });
    for id in [1, 2, u64::MAX] {
        let before = s.engine.document().clone();
        assert!(s.dispatch(UiAction::Layer { action: LayerAction::ToggleAlphaLock { id } }).is_err());
        assert_eq!(s.engine.document(), &before);
    }
    assert!(s.state.layers.iter().find(|l| l.id == 1).unwrap().right_swipe.is_none());
    layer(&mut s, LayerAction::New { group: true, clipped: false });
    let id = occurrence_token(s.engine.document().working.occurrence.unwrap());
    assert_eq!(s.state.layers.iter().find(|l| l.id == id).unwrap().right_swipe, Some(LayerAction::TogglePassThrough { id }));
    assert!(s.dispatch(UiAction::Layer { action: LayerAction::ToggleAlphaLock { id } }).is_err());
}

#[test]
fn held_fingers_wait_for_their_repeat_deadline() {
    let mut s = session(Platform::Android);
    finger(&mut s, 10, ContactPhase::Down, [300., 400.], 0);
    finger(&mut s, 11, ContactPhase::Down, [400., 400.], 10);
    s.frame(1_020_000_000, 1_020_000_000).unwrap();
    let demand = s.frame_demand();
    let layer_render::FrameDemand::WaitUntil(deadline) = demand else { panic!("held fingers must wait for their repeat, not poll: {demand:?}") };
    assert_eq!(s.clock_deadline_ns(deadline, 1_020_000_000), 1_410_000_000);
}

#[test]
fn device_contact_deadlines_survive_delayed_delivery_and_first_lift_disarms_repeat() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::AddLayer);
    invoke(&mut s, CommandId::AddLayer);
    let count = s.state.layers.len();
    finger(&mut s, 1, ContactPhase::Down, [300., 400.], 0);
    finger(&mut s, 2, ContactPhase::Down, [400., 400.], 10);
    s.frame(1_409_999_999, 1_409_999_999).unwrap();
    assert_eq!(s.state.layers.len(), count);
    s.frame(1_410_000_000, 1_410_000_000).unwrap();
    assert_eq!(s.state.layers.len(), count - 1, "a delayed first frame must respect the second device Down");
    finger(&mut s, 1, ContactPhase::Up, [300., 400.], 420);
    s.frame(1_640_000_000, 1_640_000_000).unwrap();
    finger(&mut s, 2, ContactPhase::Up, [400., 400.], 650);
    assert_eq!(s.state.layers.len(), count - 1, "only one member remains after the first release");
}

#[test]
fn every_finger_order_taps_only_for_fingers_that_land_together_and_lift_before_later_ones() {
    fn visit(n: usize, events: &mut Vec<(usize, ContactPhase)>, state: &mut [u8], check: &mut impl FnMut(&[(usize, ContactPhase)])) {
        if events.len() == n * 2 { check(events); return; }
        for id in 0..n {
            let phase = match state[id] { 0 => ContactPhase::Down, 1 => ContactPhase::Up, _ => continue };
            state[id] += 1;
            events.push((id, phase));
            visit(n, events, state, check);
            events.pop();
            state[id] -= 1;
        }
    }
    for (n, expected_orders) in [(2, 6), (3, 90)] {
        let mut orders = 0;
        visit(n, &mut Vec::new(), &mut vec![0; n], &mut |events| {
            orders += 1;
            let mut s = session(Platform::Gtk);
            bind(&mut s, "touch.tap.2", "command.AddLayer");
            bind(&mut s, "touch.tap.3", "command.ZenMode");
            let layers = s.state.layers.len();
            let mut landed_together = vec![0; n];
            for (i, &(id, phase)) in events.iter().enumerate() {
                if phase == ContactPhase::Down { landed_together[id] = events[..i].iter().rposition(|(_, phase)| *phase == ContactPhase::Up).map_or(0, |lift| lift + 1); }
            }
            let mut expected_layers = layers;
            let mut expected_zen = s.state.workspace.zen_mode;
            for (i, &(id, phase)) in events.iter().enumerate() {
                let position = [300. + 90. * id as f32, 310.];
                finger(&mut s, id as u64, phase, position, 10 + i as u64 * 10);
                let lifted = |finger: usize| events[..=i].contains(&(finger, ContactPhase::Up));
                let together = |finger: &usize| landed_together[*finger] == landed_together[id];
                let later = |finger: &usize| landed_together[*finger] > landed_together[id];
                if (0..n).filter(together).all(lifted) && !(0..n).filter(later).any(lifted) && phase == ContactPhase::Up {
                    match (0..n).filter(together).count() { 2 => expected_layers += 1, 3 => expected_zen = !expected_zen, _ => {} }
                }
                assert_eq!((s.state.layers.len(), s.state.workspace.zen_mode), (expected_layers, expected_zen), "{events:?} at {i}");
            }
        });
        assert_eq!(orders, expected_orders);
    }
}

#[test]
fn tap_slop_keeps_the_live_camera_still_and_exact_boundary_excludes_history() {
    for (displacement, expect_undo) in [(31.9, true), (32.0, false), (32.1, false)] {
        let mut s = painted_session();
        s.set_touch_policy(TouchPolicy { hold_ms: 400, slop: 16., ..Default::default() }).unwrap();
        s.gesture([300., 300.], [400., 370.], 1.4, 0.5).unwrap();
        let camera = s.state.camera.clone();
        let checkpoint = s.engine.checkpoint();
        finger(&mut s, 1, ContactPhase::Down, [200., 350.], 10);
        finger(&mut s, 2, ContactPhase::Down, [600., 350.], 11);
        finger(&mut s, 1, ContactPhase::Up, [200. + displacement, 350.], 90);
        finger(&mut s, 2, ContactPhase::Up, [600., 350.], 91);
        assert_eq!(s.state.camera, camera);
        assert_eq!(s.engine.checkpoint() != checkpoint, expect_undo, "per-finger 2*s boundary disp={displacement}");
    }

    for displacement in [15., 16., 17.] {
        let mut s = painted_session();
        s.set_touch_policy(TouchPolicy { hold_ms: 400, slop: 16., ..Default::default() }).unwrap();
        s.gesture([300., 300.], [400., 370.], 1.4, 0.5).unwrap();
        let camera = s.state.camera.clone();
        let checkpoint = s.engine.checkpoint();
        for (id, x) in [(1, 300.), (2, 400.)] { finger(&mut s, id, ContactPhase::Down, [x, 350.], 10 + id); }
        for (id, x) in [(1, 300. + displacement), (2, 400. - displacement)] {
            finger(&mut s, id, ContactPhase::Move, [x, 350.], 50 + id);
            if displacement <= 16. { assert_eq!(s.state.camera, camera, "exact transform boundary stays still"); }
        }
        for (id, x) in [(1, 300. + displacement), (2, 400. - displacement)] { finger(&mut s, id, ContactPhase::Up, [x, 350.], 90 + id); }
        if displacement < 16. {
            assert_ne!(s.engine.checkpoint(), checkpoint);
            assert_eq!(s.state.camera, camera);
        } else {
            assert_eq!(s.engine.checkpoint(), checkpoint, "QuickPinch wins at and past exact transform boundary");
            assert!(s.animating_view());
            pinch_frame(&mut s, 592);
            assert_eq!(s.state.camera.rotation, 0., "the inward pair fits the canvas");
        }
    }
}

#[test]
fn continuous_canvas_navigation_ignores_late_extra_fingers_and_continues_through_lifts() {
    for lift_first_oldest in [false, true] {
        let mut s = painted_session();
        s.state.settings.finger_drawing = FingerDrawing::Off;
        bind(&mut s, "touch.tap.2", "command.AddLayer");
        let layers = s.state.layers.len();
        let checkpoint = s.engine.checkpoint();
        finger(&mut s, 1, ContactPhase::Down, [300., 400.], 10);
        finger(&mut s, 2, ContactPhase::Down, [500., 400.], 20);
        finger(&mut s, 1, ContactPhase::Move, [330., 400.], 30);
        finger(&mut s, 2, ContactPhase::Move, [530., 400.], 40);
        let after_pair = s.state.camera.clone();
        finger(&mut s, 3, ContactPhase::Down, [430., 500.], 250);
        assert_eq!(s.state.camera, after_pair, "adding a late third finger must not jump");
        finger(&mut s, 3, ContactPhase::Move, [460., 500.], 260);
        assert_eq!(s.state.camera, after_pair, "moving a late third finger must not steer");
        finger(&mut s, 4, ContactPhase::Down, [430., 300.], 265);
        assert_eq!(s.state.camera, after_pair, "adding a late fourth finger must not jump");
        finger(&mut s, 4, ContactPhase::Move, [460., 300.], 270);
        assert_eq!(s.state.camera, after_pair, "moving a late fourth finger must not steer");
        finger(&mut s, 4, ContactPhase::Cancel, [460., 300.], 272);
        assert_eq!(s.state.camera, after_pair, "cancelling an ignored finger must not jump");
        finger(&mut s, 3, ContactPhase::Up, [460., 500.], 275);
        let (lifted, survivor, pos) = if lift_first_oldest { (1, 2, [530., 400.]) } else { (2, 1, [330., 400.]) };
        finger(&mut s, lifted, ContactPhase::Up, [0., 0.], 280);
        assert_eq!(s.state.camera, after_pair, "lifting down to one finger must not jump");
        let anchor = s.state.camera.input_transform().map(Point { x: pos[0], y: pos[1] });
        finger(&mut s, survivor, ContactPhase::Move, [pos[0] + 1., pos[1]], 290);
        let moved = s.state.camera.input_transform().map(Point { x: pos[0] + 1., y: pos[1] });
        assert!((moved.x - anchor.x).hypot(moved.y - anchor.y) < 0.01, "1 pt surviving pan keeps anchor");
        assert!((s.state.camera.translation[0] - after_pair.translation[0] - 1.0).abs() < 0.01);
        let before_readd = s.state.camera.clone();
        finger(&mut s, 5, ContactPhase::Down, [pos[0] + 101., pos[1]], 300);
        assert_eq!(s.state.camera, before_readd, "re-adding a second finger must not jump");
        finger(&mut s, 5, ContactPhase::Move, [pos[0] + 131., pos[1]], 310);
        assert_ne!(s.state.camera, before_readd);
        finger(&mut s, 5, ContactPhase::Up, [pos[0] + 131., pos[1]], 320);
        finger(&mut s, survivor, ContactPhase::Up, [pos[0] + 1., pos[1]], 330);
        assert_eq!(s.state.layers.len(), layers, "rebound tap must not leak");
        assert_eq!(s.engine.checkpoint(), checkpoint, "history must not leak");
        assert!(!s.animating_view(), "quick fit must not leak");
    }

    let mut s = painted_session();
    s.state.camera.rotate_to(0.7).unwrap();
    finger(&mut s, 10, ContactPhase::Down, [300., 400.], 0);
    finger(&mut s, 11, ContactPhase::Down, [500., 400.], 10);
    finger(&mut s, 10, ContactPhase::Move, [350., 400.], 60);
    finger(&mut s, 11, ContactPhase::Move, [450., 400.], 70);
    finger(&mut s, 11, ContactPhase::Up, [450., 400.], 80);
    finger(&mut s, 10, ContactPhase::Move, [365., 400.], 90);
    finger(&mut s, 10, ContactPhase::Move, [420., 400.], 170);
    finger(&mut s, 10, ContactPhase::Up, [425., 400.], 181);
    assert!(!s.animating_view(), "a pan continuing past 100 ms after the first lift does not quick-fit");

    let mut s = painted_session();
    let start_cam = s.state.camera.clone();
    let painted = s.engine.document().clone();
    scrub_contacts(&mut s, ContactPhase::Down, [0.; 2], 0, 3);
    scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], 100, 3);
    assert_eq!(s.state.camera.view(), start_cam.view(), "view stays still during scrub leg 1");
    scrub_contacts(&mut s, ContactPhase::Move, [0., 0.], 200, 3);
    scrub_contacts(&mut s, ContactPhase::Move, [60., 0.], 300, 3);
    assert_eq!(s.state.camera.view(), start_cam.view(), "completed scrub keeps starting view");
    assert!(s.engine.document().target_operations(s.engine.document().working.target.unwrap()).unwrap().is_empty());
    scrub_contacts(&mut s, ContactPhase::Up, [60., 0.], 350, 3);
    invoke(&mut s, CommandId::Undo);
    assert_live_artwork_eq(s.engine.document(), &painted);

    let mut incomplete = painted_session();
    let start_cam = incomplete.state.camera.clone();
    let painted = incomplete.engine.document().clone();
    scrub_contacts(&mut incomplete, ContactPhase::Down, [0.; 2], 0, 3);
    scrub_contacts(&mut incomplete, ContactPhase::Move, [60., 0.], 100, 3);
    assert_eq!(incomplete.state.camera.view(), start_cam.view(), "incomplete scrub never moves the view");
    scrub_contacts(&mut incomplete, ContactPhase::Up, [60., 0.], 200, 3);
    assert_eq!(incomplete.state.camera.view(), start_cam.view(), "incomplete scrub leaves view unchanged");
    assert_live_artwork_eq(incomplete.engine.document(), &painted);
}

fn assert_under(s: &UiSession<Recorder>, document: Point, surface: [f32; 2], context: &str) {
    let moved = s.state.camera.input_transform().map(Point { x: surface[0], y: surface[1] });
    assert!((moved.x - document.x).hypot(moved.y - document.y) < 0.01, "{context}: {moved:?} != {document:?}");
}

#[test]
fn a_pinch_zooms_the_canvas_by_the_finger_span_ratio() {
    for platform in Platform::ALL {
        let spans = [(150f32, 300f32), (150., 190.), (600., 640.)];
        let anchor = session(platform).state.camera.input_transform().map(Point { x: 500., y: 400. });
        let zooms = spans.map(|(from, to)| {
            let mut s = session(platform);
            let zoom = s.state.camera.zoom;
            finger(&mut s, 10, ContactPhase::Down, [500. - from * 0.5, 400.], 0);
            finger(&mut s, 11, ContactPhase::Down, [500. + from * 0.5, 400.], 9);
            for i in 1..=30u64 {
                let half = (from + (to - from) * i as f32 / 30.) * 0.5;
                finger(&mut s, 10, ContactPhase::Move, [500. - half, 400.], 9 + i * 8);
                finger(&mut s, 11, ContactPhase::Move, [500. + half, 400.], 13 + i * 8);
                pinch_frame(&mut s, 14 + i * 8);
            }
            (s.state.camera.zoom / zoom, s)
        });
        let ratios = zooms.each_ref().map(|(zoom, _)| *zoom);
        assert!(ratios.iter().zip(spans).all(|(zoom, (from, to))| (zoom - to / from).abs() < 1e-4), "{platform:?}: zooms {ratios:?}");
        for (_, s) in &zooms { assert_under(s, anchor, [500., 400.], &format!("{platform:?}")); }
    }
}

#[test]
fn a_two_finger_pan_moves_the_canvas_as_far_as_the_fingers() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        let start = s.state.camera.clone();
        let anchor = s.state.camera.input_transform().map(Point { x: 500., y: 400. });
        finger(&mut s, 10, ContactPhase::Down, [400., 400.], 0);
        finger(&mut s, 11, ContactPhase::Down, [600., 400.], 9);
        for i in 1..=25u64 {
            let dx = 8. * i as f32;
            finger(&mut s, 10, ContactPhase::Move, [400. + dx, 400.], 9 + i * 8);
            finger(&mut s, 11, ContactPhase::Move, [600. + dx, 400.], 13 + i * 8);
            pinch_frame(&mut s, 14 + i * 8);
        }
        let moved = s.state.camera.translation[0] - start.translation[0];
        assert!((moved - 200.).abs() < 1e-3, "{platform:?}: the canvas moved {moved} pt");
        assert!((s.state.camera.zoom / start.zoom - 1.).abs() < 1e-5, "{platform:?}: zoom {}", s.state.camera.zoom);
        assert_under(&s, anchor, [700., 400.], &format!("{platform:?}"));
    }
}

#[test]
fn a_third_finger_joining_a_pending_pair_never_moves_the_canvas() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        let start = s.state.camera.clone();
        finger(&mut s, 10, ContactPhase::Down, [400., 400.], 0);
        finger(&mut s, 11, ContactPhase::Down, [600., 400.], 9);
        finger(&mut s, 10, ContactPhase::Move, [406., 400.], 20);
        finger(&mut s, 12, ContactPhase::Down, [500., 600.], 30);
        assert_eq!(s.state.camera, start, "{platform:?}: joining a pending pair stays still");
        for i in 1..=10u64 {
            let dy = 2. * i as f32;
            for (id, [x, y]) in [(10, [406., 400.]), (11, [600., 400.]), (12, [500., 600.])] {
                finger(&mut s, id, ContactPhase::Move, [x, y + dy], 20 + i * 8 + id);
            }
            pinch_frame(&mut s, 34 + i * 8);
        }
        assert_eq!(s.state.camera, start, "{platform:?}: three fingers never navigate");
        finger(&mut s, 12, ContactPhase::Up, [500., 620.], 200);
        finger(&mut s, 10, ContactPhase::Move, [440., 440.], 220);
        finger(&mut s, 11, ContactPhase::Move, [640., 440.], 225);
        assert_eq!(s.state.camera, start, "{platform:?}: lifting back to two still never navigates");
    }
}

#[test]
fn a_second_finger_after_the_hold_loupe_navigates_until_the_first_finger_moves() {
    let mut missed = Vec::new();
    for platform in [Platform::Web, Platform::Ios, Platform::Android, Platform::Gtk] {
        for (second_ms, premove, frames) in [(380u64, 0f32, true), (450, 0., true), (450, 0., false), (460, 12., true)] {
            let mut s = session(platform);
            let (zoom, colors, checkpoint, tool) = (s.state.camera.zoom, s.state.colors.clone(), s.engine.checkpoint(), s.state.layer_tools.tool);
            finger(&mut s, 10, ContactPhase::Down, [525., 400.], 0);
            let mut t = 0;
            while frames && t + 16 < second_ms { t += 16; pinch_frame(&mut s, t); }
            if !s.renderer_mut().sample_requests.is_empty() {
                picker_reply(&mut s, [0.2, 0.5, 0.1, 1.]);
                pinch_frame(&mut s, t + 1);
            }
            if premove > 0. {
                for i in 1..=4 { finger(&mut s, 10, ContactPhase::Move, [525. - premove * i as f32 / 4., 400.], t + 1 + i); }
            }
            let a0 = 525. - premove;
            finger(&mut s, 11, ContactPhase::Down, [675., 400.], second_ms);
            for i in 1..=30u64 {
                let grow = 75. * i as f32 / 30.;
                finger(&mut s, 10, ContactPhase::Move, [a0 - grow, 400.], second_ms + i * 8);
                finger(&mut s, 11, ContactPhase::Move, [675. + grow, 400.], second_ms + 4 + i * 8);
                pinch_frame(&mut s, second_ms + 6 + i * 8);
            }
            let ratio = s.state.camera.zoom / zoom;
            let picking = s.eyedropper.picking.previous.is_some();
            finger(&mut s, 10, ContactPhase::Up, [a0 - 75., 400.], second_ms + 300);
            finger(&mut s, 11, ContactPhase::Up, [750., 400.], second_ms + 306);
            pinch_frame(&mut s, second_ms + 320);
            let navigates = premove == 0.;
            let kept = s.state.colors == colors && s.engine.checkpoint() == checkpoint && s.state.layer_tools.tool == tool;
            let ok = if navigates { (ratio - 300. / 150.).abs() < 1e-4 && !picking && kept } else { ratio == 1. && picking };
            if !ok { missed.push(format!("{platform:?} second {second_ms} ms premove {premove} frames {frames}: zoom {ratio} picker {picking} colour and history kept {kept}")); }
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

const FINGER_MODES: [FingerDrawing; 3] = [FingerDrawing::On, FingerDrawing::Off, FingerDrawing::MoveCanvas];

fn hand(s: &mut UiSession<Recorder>, fingers: u64, start: u64, end: u64, path: impl Fn(u64, f32) -> [f32; 2]) {
    for id in 0..fingers { finger(s, 10 + id, ContactPhase::Down, path(id, 0.), start + id * 10); }
    for ms in (start + fingers * 10..end).step_by(8) {
        for id in 0..fingers { finger(s, 10 + id, ContactPhase::Move, path(id, (ms - start) as f32 / (end - start) as f32), ms); }
    }
    for id in 0..fingers { finger(s, 10 + id, ContactPhase::Up, path(id, 1.), end + id * 10); }
}

#[test]
fn a_tap_whose_whole_hand_drifts_undoes_once_and_puts_the_view_back() {
    let home = |id: u64| [300. + 200. * id as f32, 400.];
    for mode in FINGER_MODES {
        for (drift, taps) in [(12., true), (15.5, true), (17., false)] {
            for (way, step) in [("together", [[1., 0.]; 2]), ("up", [[0., -1.]; 2]), ("apart", [[-1., 0.], [1., 0.]]), ("twist", [[0., -1.], [0., 1.]])] {
                let mut s = painted_session();
                s.state.settings.finger_drawing = mode;
                let (view, checkpoint) = (s.state.camera.view(), s.engine.checkpoint());
                hand(&mut s, 2, 0, 120, |id, u| [0, 1].map(|axis| home(id)[axis] + drift * u * step[id as usize][axis]));
                assert_eq!(s.engine.checkpoint() != checkpoint, taps, "{mode:?} {way} {drift}");
                assert_eq!(s.state.camera.view() == view, taps, "{mode:?} {way} {drift}: only a tap puts the view back");
                assert_eq!(s.command(CommandId::Redo).enabled, taps);
            }
        }
        let mut s = painted_session();
        s.state.settings.finger_drawing = mode;
        let (view, checkpoint) = (s.state.camera.view(), s.engine.checkpoint());
        finger(&mut s, 10, ContactPhase::Down, home(0), 0);
        finger(&mut s, 10, ContactPhase::Move, [312., 400.], 30);
        finger(&mut s, 11, ContactPhase::Down, home(1), 60);
        finger(&mut s, 10, ContactPhase::Up, [312., 400.], 110);
        finger(&mut s, 11, ContactPhase::Up, home(1), 120);
        assert_ne!(s.engine.checkpoint(), checkpoint, "{mode:?}: the first finger may drift before the second lands");
        assert_eq!(s.state.camera.view(), view, "{mode:?}");
    }
}

#[test]
fn quick_repeated_taps_undo_once_each_while_the_last_finger_of_the_previous_tap_is_still_down() {
    for mode in FINGER_MODES {
        for overlap in [0, 5, 15, 30] {
            for reuse_ids in [false, true] {
                for drift in [0., 12.] {
                    let context = format!("{mode:?} overlap {overlap} reused {reuse_ids} drift {drift}");
                    let mut s = painted_session();
                    for index in 1..4 { stroke(&mut s, 1 + 10 * index); }
                    s.state.settings.finger_drawing = mode;
                    let view = s.state.camera.view();
                    let mut events = Vec::new();
                    for tap in 0..4u64 {
                        for finger in 0..2u64 {
                            let id = 100 + finger + 2 * if reuse_ids { tap % 2 } else { tap };
                            let (start, x) = (1_000 + tap * (100 - overlap) + finger, 300. + 200. * finger as f32);
                            events.push((start, id, ContactPhase::Down, [x, 400.]));
                            events.push((start + 40, id, ContactPhase::Move, [x + drift, 400.]));
                            events.push((start + 68 + 30 * finger, id, ContactPhase::Up, [x + drift, 400.]));
                        }
                    }
                    events.sort_by_key(|event| event.0);
                    let mut undone = 0;
                    for (ms, id, phase, position) in events {
                        let before = s.engine.checkpoint();
                        finger(&mut s, id, phase, position, ms);
                        undone += u32::from(s.engine.checkpoint() != before);
                    }
                    assert_eq!((undone, s.command(CommandId::Undo).enabled), (4, false), "{context}");
                    assert_eq!(s.state.camera.view(), view, "{context}");
                    assert!(!s.touch.contacts.active() && s.interaction.gesture_camera.is_none(), "{context}");
                }
            }
        }
    }
}

#[test]
fn putting_one_of_two_fingers_back_down_keeps_moving_the_canvas_and_undoes_nothing() {
    for mode in FINGER_MODES {
        let mut s = painted_session();
        s.state.settings.finger_drawing = mode;
        let (view, checkpoint) = (s.state.camera.view(), s.engine.checkpoint());
        for (ms, id, phase, position) in [
            (0, 10, ContactPhase::Down, [300., 400.]), (5, 11, ContactPhase::Down, [500., 400.]),
            (120, 10, ContactPhase::Up, [300., 400.]), (180, 12, ContactPhase::Down, [310., 410.]),
            (240, 11, ContactPhase::Move, [500., 460.]), (241, 12, ContactPhase::Move, [310., 470.]),
            (300, 11, ContactPhase::Move, [500., 520.]), (301, 12, ContactPhase::Move, [310., 530.]),
            (340, 11, ContactPhase::Up, [500., 520.]), (350, 12, ContactPhase::Up, [310., 530.]),
        ] { finger(&mut s, id, phase, position, ms); }
        assert_ne!(s.state.camera.view(), view, "{mode:?}");
        assert_eq!(s.engine.checkpoint(), checkpoint, "{mode:?}");
    }
}

#[test]
fn a_curved_scrub_with_three_or_four_fingers_clears_the_layer_once_and_puts_the_view_back() {
    for mode in FINGER_MODES {
        for fingers in 3..=4 {
            let mut s = painted_session();
            s.state.settings.finger_drawing = mode;
            let (view, painted) = (s.state.camera.view(), s.engine.document().clone());
            hand(&mut s, fingers, 0, 640, |id, u| {
                let angle = 120. * (0.5 - 0.5 * (u * 4. * std::f32::consts::PI).cos()) / 400.;
                let (x, y) = (75. * id as f32 - 37.5 * (fingers - 1) as f32, -400.);
                [400. + x * angle.cos() - y * angle.sin(), 800. + x * angle.sin() + y * angle.cos()]
            });
            let document = s.engine.document();
            assert!(document.target_operations(document.working.target.unwrap()).unwrap().is_empty(), "{mode:?} {fingers} fingers");
            assert_eq!(s.state.camera.view(), view, "{mode:?} {fingers} fingers");
            invoke(&mut s, CommandId::Undo);
            assert_live_artwork_eq(s.engine.document(), &painted);
        }
    }
}

#[test]
fn two_finger_tap_allows_12pt_single_member_drift_for_default_rebound_draw_and_disabled() {
    let mut default_undo = painted_session();
    let cam = default_undo.state.camera.clone();
    let checkpoint = default_undo.engine.checkpoint();
    finger(&mut default_undo, 1, ContactPhase::Down, [200., 400.], 10);
    finger(&mut default_undo, 2, ContactPhase::Down, [500., 400.], 12);
    finger(&mut default_undo, 1, ContactPhase::Move, [212., 400.], 50);
    assert_eq!(default_undo.state.camera, cam, "live camera stays still for 12 pt single-finger drift");
    finger(&mut default_undo, 1, ContactPhase::Up, [212., 400.], 115);
    finger(&mut default_undo, 2, ContactPhase::Up, [500., 400.], 120);
    assert_ne!(default_undo.engine.checkpoint(), checkpoint, "default 2-finger Undo fires after 12 pt drift");
    assert_eq!(default_undo.state.camera, cam, "final camera stays unchanged");

    let mut rebound = painted_session();
    bind(&mut rebound, "touch.tap.2", "command.AddLayer");
    let layers = rebound.state.layers.len();
    finger(&mut rebound, 1, ContactPhase::Down, [200., 400.], 10);
    finger(&mut rebound, 2, ContactPhase::Down, [500., 400.], 12);
    finger(&mut rebound, 1, ContactPhase::Move, [212., 400.], 50);
    finger(&mut rebound, 1, ContactPhase::Up, [212., 400.], 500);
    finger(&mut rebound, 2, ContactPhase::Up, [500., 400.], 510);
    assert_eq!(rebound.state.layers.len(), layers + 1, "rebound non-repeating 2-finger tap fires at exact 500 ms");

    let mut draw = painted_session();
    draw.state.settings.finger_drawing = FingerDrawing::On;
    let before = draw.engine.document().clone();
    let checkpoint = draw.engine.checkpoint();
    finger(&mut draw, 1, ContactPhase::Down, [200., 400.], 10);
    finger(&mut draw, 2, ContactPhase::Down, [500., 400.], 12);
    finger(&mut draw, 1, ContactPhase::Move, [212., 400.], 50);
    finger(&mut draw, 1, ContactPhase::Up, [212., 400.], 115);
    finger(&mut draw, 2, ContactPhase::Up, [500., 400.], 120);
    assert_ne!(draw.engine.checkpoint(), checkpoint, "drawing withdrawal allows 2-finger Undo after 12 pt drift");
    assert_ne!(draw.engine.document().revision, before.revision);

    let mut disabled = painted_session();
    bind(&mut disabled, "touch.tap.2", "");
    let cam = disabled.state.camera.clone();
    let checkpoint = disabled.engine.checkpoint();
    finger(&mut disabled, 1, ContactPhase::Down, [200., 400.], 10);
    finger(&mut disabled, 2, ContactPhase::Down, [500., 400.], 12);
    finger(&mut disabled, 1, ContactPhase::Move, [212., 400.], 50);
    finger(&mut disabled, 1, ContactPhase::Up, [212., 400.], 115);
    finger(&mut disabled, 2, ContactPhase::Up, [500., 400.], 120);
    assert_eq!(disabled.engine.checkpoint(), checkpoint, "disabled binding does nothing");
    assert_eq!(disabled.state.camera, cam);
}

#[test]
fn a_delayed_cancelling_touch_never_fires_a_pending_hold_or_repeat() {
    let mut s = painted_session();
    let painted = s.engine.document().clone();
    finger(&mut s, 10, ContactPhase::Down, [300., 400.], 0);
    finger(&mut s, 11, ContactPhase::Down, [400., 400.], 10);
    finger(&mut s, 10, ContactPhase::Cancel, [300., 400.], 420);
    finger(&mut s, 11, ContactPhase::Cancel, [400., 400.], 420);
    s.frame(1_800_000_000, 1_800_000_000).unwrap();
    assert_live_artwork_eq(s.engine.document(), &painted);

    let mut single = painted_session();
    finger(&mut single, 20, ContactPhase::Down, [300., 400.], 0);
    finger(&mut single, 20, ContactPhase::Cancel, [300., 400.], 420);
    assert!(single.eyedropper.picking.previous.is_none(), "delayed single-finger Cancel must not open the loupe");

    let mut loupe = painted_session();
    let prev_tool = loupe.layer_interaction.tool;
    finger(&mut loupe, 21, ContactPhase::Down, [300., 400.], 0);
    loupe.frame(1_420_000_000, 1_420_000_000).unwrap();
    assert!(loupe.eyedropper.picking.previous.is_some(), "single-finger hold opens the loupe on frame tick");
    finger(&mut loupe, 21, ContactPhase::Cancel, [300., 400.], 520);
    assert!(loupe.eyedropper.picking.previous.is_none() && loupe.layer_interaction.tool == prev_tool,
        "Cancel after loupe opens must close it and restore the previous tool");

    let mut repeated = painted_session();
    let layer = repeated.engine.document().working.target.unwrap();
    let op_count = |s: &UiSession<Recorder>| s.engine.document().target_operations(layer).unwrap().len();
    let _ = repeated.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
    let _ = repeated.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
    let layers_before = repeated.state.layers.len();
    finger(&mut repeated, 30, ContactPhase::Down, [300., 400.], 0);
    finger(&mut repeated, 31, ContactPhase::Down, [400., 400.], 10);
    repeated.frame(1_420_000_000, 1_420_000_000).unwrap();
    assert_eq!(repeated.state.layers.len(), layers_before - 1, "first hold Undo fires on frame tick");
    finger(&mut repeated, 30, ContactPhase::Cancel, [300., 400.], 520);
    finger(&mut repeated, 31, ContactPhase::Cancel, [400., 400.], 520);
    repeated.frame(1_900_000_000, 1_900_000_000).unwrap();
    assert_eq!(repeated.state.layers.len(), layers_before - 1, "delayed Cancel must not fire a repeat Undo");
    assert_eq!(op_count(&repeated), op_count(&s));

    let mut moved = painted_session();
    let before = moved.engine.checkpoint();
    finger(&mut moved, 40, ContactPhase::Down, [300., 400.], 0);
    finger(&mut moved, 41, ContactPhase::Down, [400., 400.], 10);
    finger(&mut moved, 40, ContactPhase::Move, [301., 400.], 420);
    assert_ne!(moved.engine.checkpoint(), before, "positive control: ordinary Move after hold deadline still fires Undo");
}

#[test]
fn direct_touch_navigation_cancel_restores_view_once_across_tools_blur_and_partial_cancel() {
    let mut s = painted_session();
    s.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
    let cam0 = s.state.camera.clone();
    finger(&mut s, 1, ContactPhase::Down, [400., 400.], 0);
    finger(&mut s, 1, ContactPhase::Move, [460., 430.], 30);
    assert_ne!(s.state.camera.view(), cam0.view(), "MoveCanvas 1-finger drag moves camera");
    let reply = s.input(pointer_input(1, ContactPhase::Cancel, PointerKind::Touch, PointerButton::Primary, [460., 430.], 1_050_000_000)).unwrap();
    assert_eq!(s.state.camera.view(), cam0.view(), "cancelling sole MoveCanvas drag must restore original view");
    assert_ne!(reply.change.regions & regions::CAMERA, 0);

    let mut pinch = painted_session();
    pinch.state.settings.finger_drawing = FingerDrawing::Off;
    let prev_before = pinch.navigation.previous;
    let fit_before = pinch.initial_fit;
    let p0 = pinch.state.camera.clone();
    finger(&mut pinch, 10, ContactPhase::Down, [350., 400.], 0);
    finger(&mut pinch, 11, ContactPhase::Down, [550., 400.], 5);
    finger(&mut pinch, 10, ContactPhase::Move, [310., 360.], 30);
    finger(&mut pinch, 11, ContactPhase::Move, [620., 460.], 35);
    let moved_pinch = pinch.state.camera.clone();
    assert_ne!(moved_pinch.view(), p0.view());
    finger(&mut pinch, 10, ContactPhase::Cancel, [310., 360.], 40);
    assert_eq!(pinch.state.camera.view(), moved_pinch.view(), "partial cancel must not jump while survivor remains");
    finger(&mut pinch, 11, ContactPhase::Cancel, [620., 460.], 45);
    assert_eq!(pinch.state.camera.view(), p0.view(), "all-cancel rotating pinch must restore original view once last member leaves");
    assert!(pinch.navigation.previous == prev_before);
    assert_eq!(pinch.initial_fit, fit_before);

    let mut up_then_cancel = painted_session();
    up_then_cancel.state.settings.finger_drawing = FingerDrawing::Off;
    let u0 = up_then_cancel.state.camera.clone();
    finger(&mut up_then_cancel, 20, ContactPhase::Down, [350., 400.], 0);
    finger(&mut up_then_cancel, 21, ContactPhase::Down, [550., 400.], 5);
    finger(&mut up_then_cancel, 20, ContactPhase::Move, [310., 360.], 30);
    finger(&mut up_then_cancel, 21, ContactPhase::Move, [620., 460.], 35);
    let u1 = up_then_cancel.state.camera.clone();
    assert_ne!(u1.view(), u0.view());
    finger(&mut up_then_cancel, 20, ContactPhase::Up, [310., 360.], 40);
    finger(&mut up_then_cancel, 21, ContactPhase::Cancel, [620., 460.], 45);
    assert_eq!(up_then_cancel.state.camera.view(), u1.view(), "Up then Cancel must keep the moved view");

    for command in [CommandId::Hand, CommandId::Zoom, CommandId::RotateView] {
        let mut nav = painted_session();
        nav.state.settings.finger_drawing = FingerDrawing::On;
        invoke(&mut nav, command);
        let n0 = nav.state.camera.clone();
        finger(&mut nav, 30, ContactPhase::Down, [400., 400.], 0);
        finger(&mut nav, 30, ContactPhase::Move, [490., 450.], 30);
        assert_ne!(nav.state.camera.view(), n0.view(), "{command:?}: drag moves camera");
        finger(&mut nav, 30, ContactPhase::Cancel, [490., 450.], 40);
        assert_eq!(nav.state.camera.view(), n0.view(), "{command:?}: cancelling touch NavigationContact must restore original view");
    }

    let mut blurred = painted_session();
    blurred.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
    let b0 = blurred.state.camera.clone();
    finger(&mut blurred, 40, ContactPhase::Down, [400., 400.], 0);
    finger(&mut blurred, 40, ContactPhase::Move, [470., 440.], 30);
    let moved_blur = blurred.state.camera.clone();
    assert_ne!(moved_blur.view(), b0.view());
    let blur = blurred.input(UiInput::Blur).unwrap();
    assert_eq!(blurred.state.camera.view(), moved_blur.view(), "Blur alone must leave canvas camera intact");
    assert_eq!(blur.change.regions & regions::CAMERA, 0);
    let cancel = blurred.input(pointer_input(40, ContactPhase::Cancel, PointerKind::Touch, PointerButton::Primary, [470., 440.], 1_060_000_000)).unwrap();
    assert_eq!(blurred.state.camera.view(), b0.view(), "Cancel after Blur must still restore original view once");
    assert_ne!(cancel.change.regions & regions::CAMERA, 0);
    blurred.gesture([400., 400.], [440., 420.], 1.0, 0.0).unwrap();
    let after_ext = blurred.state.camera.clone();
    finger(&mut blurred, 40, ContactPhase::Cancel, [470., 440.], 80);
    assert_eq!(blurred.state.camera.view(), after_ext.view(), "second stale Cancel after restore must have no effect");
}

#[test]
fn other_hand_opacity_slider_preserves_move_canvas_rollback_and_controls() {
    let vp = [1000.0, 1000.0];
    let touch = |s: &mut UiSession<Recorder>, id, phase, pos, ms: u64, reason| {
        s.canvas_touch(id, phase, pos, vp, false, 1_000_000_000 + ms * 1_000_000, reason).unwrap()
    };
    for (end_phase, reason, expect_restore) in [
        (ContactPhase::Cancel, TouchCancelReason::Rollback, true),
        (ContactPhase::Up, TouchCancelReason::Rollback, false),
        (ContactPhase::Cancel, TouchCancelReason::KeepView, false),
    ] {
        let mut s = painted_session();
        s.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
        let top = s.state.layers[0].id;
        let cam0 = s.state.camera.clone();
        touch(&mut s, 1, ContactPhase::Down, [400., 400.], 0, TouchCancelReason::Rollback);
        touch(&mut s, 1, ContactPhase::Move, [440., 400.], 20, TouchCancelReason::Rollback);
        let panned = s.state.camera.clone();
        assert_ne!(panned.view(), cam0.view());
        s.dispatch(UiAction::Effect {
            action: EffectAction::Gesture {
                phase: ContactPhase::Down,
                action: Box::new(EffectAction::LayerOpacity { layer: top, opacity: 0.35 }),
            },
        }).unwrap();
        s.dispatch(UiAction::Effect {
            action: EffectAction::Gesture {
                phase: ContactPhase::Move,
                action: Box::new(EffectAction::LayerOpacity { layer: top, opacity: 0.6 }),
            },
        }).unwrap();
        assert!(s.effect_gesture.is_some());
        touch(&mut s, 1, ContactPhase::Move, [455., 405.], 35, TouchCancelReason::Rollback);
        assert_eq!(s.state.camera.view(), panned.view(), "intervening Move while opacity slider is down must not move camera");
        let ended = touch(&mut s, 1, end_phase, [455., 405.], 50, reason);
        if expect_restore {
            assert_eq!(s.state.camera.view(), cam0.view(), "Cancel while opacity slider is live must restore pan");
            assert_ne!(ended.change.regions & regions::CAMERA, 0);
        } else {
            assert_eq!(s.state.camera.view(), panned.view(), "{end_phase:?}/{reason:?} while opacity slider is live must keep pan");
        }
        assert!(s.effect_gesture.is_some(), "other-hand opacity slider must stay live");
        s.dispatch(UiAction::Effect {
            action: EffectAction::Gesture {
                phase: ContactPhase::Up,
                action: Box::new(EffectAction::LayerOpacity { layer: top, opacity: 0.6 }),
            },
        }).unwrap();
        assert!((s.state.layers[0].opacity - 0.6).abs() < 0.01);
    }
}

#[test]
fn workspace_transition_swallowed_cancel_and_up_retire_gesture_camera_member() {
    let vp = [1000.0, 1000.0];
    let touch = |s: &mut UiSession<Recorder>, id, phase, pos, ms: u64, reason| {
        s.canvas_touch(id, phase, pos, vp, false, 1_000_000_000 + ms * 1_000_000, reason).unwrap()
    };
    for (end_phase, expect_restore) in [(ContactPhase::Cancel, true), (ContactPhase::Up, false)] {
        let mut s = painted_session();
        s.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
        let cam0 = s.state.camera.clone();
        touch(&mut s, 1, ContactPhase::Down, [400., 400.], 0, TouchCancelReason::Rollback);
        touch(&mut s, 1, ContactPhase::Move, [450., 420.], 20, TouchCancelReason::Rollback);
        let panned = s.state.camera.clone();
        assert_ne!(panned.view(), cam0.view());
        s.begin_workspace_transition().unwrap();
        let reply = touch(&mut s, 1, end_phase, [450., 420.], 35, TouchCancelReason::Rollback);
        if expect_restore {
            assert_eq!(s.state.camera.view(), cam0.view(), "Cancel during workspace transition must restore pan");
            assert_ne!(reply.change.regions & regions::CAMERA, 0);
        } else {
            assert_eq!(s.state.camera.view(), panned.view(), "Up during workspace transition must keep pan");
        }
        s.end_workspace_transition();
        let before_next = s.state.camera.clone();
        touch(&mut s, 2, ContactPhase::Down, [400., 400.], 60, TouchCancelReason::Rollback);
        touch(&mut s, 2, ContactPhase::Move, [460., 430.], 80, TouchCancelReason::Rollback);
        assert_ne!(s.state.camera.view(), before_next.view());
        touch(&mut s, 2, ContactPhase::Cancel, [460., 430.], 95, TouchCancelReason::Rollback);
        assert_eq!(s.state.camera.view(), before_next.view(),
            "after {end_phase:?} during workspace transition, a fresh-ID pan and Cancel must restore");
    }
}

#[test]
fn direct_touch_cancel_matrix_covers_orders_guards_switch_async_and_android_cases() {
    let vp = [1000.0, 1000.0];
    let touch = |s: &mut UiSession<Recorder>, id, phase, pos, ms: u64, reason| {
        s.canvas_touch(id, phase, pos, vp, false, 1_000_000_000 + ms * 1_000_000, reason).unwrap()
    };

    for rollback_first in [true, false] {
        let mut s = painted_session();
        s.state.settings.finger_drawing = FingerDrawing::Off;
        let c0 = s.state.camera.clone();
        touch(&mut s, 1, ContactPhase::Down, [350., 400.], 0, TouchCancelReason::Rollback);
        touch(&mut s, 2, ContactPhase::Down, [550., 400.], 5, TouchCancelReason::Rollback);
        touch(&mut s, 1, ContactPhase::Move, [300., 360.], 25, TouchCancelReason::Rollback);
        touch(&mut s, 2, ContactPhase::Move, [620., 450.], 30, TouchCancelReason::Rollback);
        let moved = s.state.camera.clone();
        assert_ne!(moved.view(), c0.view());
        let (a, b) = if rollback_first {
            ((1, TouchCancelReason::Rollback), (2, TouchCancelReason::KeepView))
        } else {
            ((2, TouchCancelReason::KeepView), (1, TouchCancelReason::Rollback))
        };
        touch(&mut s, a.0, ContactPhase::Cancel, [300., 360.], 40, a.1);
        assert_eq!(s.state.camera.view(), moved.view(), "rollback_first={rollback_first}: first cancel must not jump");
        touch(&mut s, b.0, ContactPhase::Cancel, [620., 450.], 45, b.1);
        assert_eq!(s.state.camera.view(), moved.view(), "rollback_first={rollback_first}: mixed KeepView+Rollback must keep view in either order");
    }

    let mut cancel_then_up = painted_session();
    cancel_then_up.state.settings.finger_drawing = FingerDrawing::Off;
    let c0 = cancel_then_up.state.camera.clone();
    touch(&mut cancel_then_up, 1, ContactPhase::Down, [350., 400.], 0, TouchCancelReason::Rollback);
    touch(&mut cancel_then_up, 2, ContactPhase::Down, [550., 400.], 5, TouchCancelReason::Rollback);
    touch(&mut cancel_then_up, 1, ContactPhase::Move, [310., 360.], 25, TouchCancelReason::Rollback);
    touch(&mut cancel_then_up, 2, ContactPhase::Move, [610., 440.], 30, TouchCancelReason::Rollback);
    let mid = cancel_then_up.state.camera.clone();
    touch(&mut cancel_then_up, 1, ContactPhase::Cancel, [310., 360.], 40, TouchCancelReason::Rollback);
    assert_eq!(cancel_then_up.state.camera.view(), mid.view(), "partial cancel lets survivor continue without jumping");
    touch(&mut cancel_then_up, 2, ContactPhase::Move, [650., 470.], 55, TouchCancelReason::Rollback);
    let cont = cancel_then_up.state.camera.clone();
    assert_ne!(cont.view(), mid.view(), "survivor continues panning after partial cancel");
    touch(&mut cancel_then_up, 2, ContactPhase::Up, [650., 470.], 70, TouchCancelReason::Rollback);
    assert_eq!(cancel_then_up.state.camera.view(), cont.view(), "Cancel then Up keeps continued view");
    assert_ne!(cont.view(), c0.view());

    let mut partial_then_cancel = painted_session();
    partial_then_cancel.state.settings.finger_drawing = FingerDrawing::Off;
    let p0 = partial_then_cancel.state.camera.clone();
    touch(&mut partial_then_cancel, 1, ContactPhase::Down, [350., 400.], 0, TouchCancelReason::Rollback);
    touch(&mut partial_then_cancel, 2, ContactPhase::Down, [550., 400.], 5, TouchCancelReason::Rollback);
    touch(&mut partial_then_cancel, 1, ContactPhase::Move, [310., 360.], 25, TouchCancelReason::Rollback);
    touch(&mut partial_then_cancel, 2, ContactPhase::Move, [610., 440.], 30, TouchCancelReason::Rollback);
    touch(&mut partial_then_cancel, 1, ContactPhase::Cancel, [310., 360.], 40, TouchCancelReason::Rollback);
    touch(&mut partial_then_cancel, 2, ContactPhase::Move, [650., 470.], 55, TouchCancelReason::Rollback);
    touch(&mut partial_then_cancel, 99, ContactPhase::Up, [10., 10.], 60, TouchCancelReason::Rollback);
    touch(&mut partial_then_cancel, 2, ContactPhase::Cancel, [650., 470.], 70, TouchCancelReason::Rollback);
    assert_eq!(partial_then_cancel.state.camera.view(), p0.view(),
        "unknown non-member Up must not block rollback when all real members cancel");

    let mut blur_after_cancel = painted_session();
    blur_after_cancel.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
    let b0 = blur_after_cancel.state.camera.clone();
    touch(&mut blur_after_cancel, 1, ContactPhase::Down, [400., 400.], 0, TouchCancelReason::Rollback);
    touch(&mut blur_after_cancel, 1, ContactPhase::Move, [460., 430.], 25, TouchCancelReason::Rollback);
    touch(&mut blur_after_cancel, 1, ContactPhase::Cancel, [460., 430.], 35, TouchCancelReason::Rollback);
    assert_eq!(blur_after_cancel.state.camera.view(), b0.view());
    blur_after_cancel.gesture([400., 400.], [440., 420.], 1.0, 0.0).unwrap();
    let ext = blur_after_cancel.state.camera.clone();
    let blur_reply = blur_after_cancel.input(UiInput::Blur).unwrap();
    assert_eq!(blur_reply.change.regions & regions::CAMERA, 0, "Blur after TouchCancelAll must be idempotent");
    assert_eq!(blur_after_cancel.state.camera.view(), ext.view());

    for command in [CommandId::Hand, CommandId::Zoom, CommandId::RotateView] {
        for cancel_second_first in [true, false] {
            let mut nav = painted_session();
            nav.state.settings.finger_drawing = FingerDrawing::On;
            invoke(&mut nav, command);
            let n0 = nav.state.camera.clone();
            touch(&mut nav, 71, ContactPhase::Down, [300., 350.], 0, TouchCancelReason::Rollback);
            touch(&mut nav, 71, ContactPhase::Move, [400., 390.], 20, TouchCancelReason::Rollback);
            let after1 = nav.state.camera.clone();
            assert_ne!(after1.view(), n0.view());
            touch(&mut nav, 72, ContactPhase::Down, [650., 450.], 30, TouchCancelReason::Rollback);
            assert_eq!(nav.state.camera.view(), after1.view(), "{command:?}: 2nd finger takeover must stay continuous");
            touch(&mut nav, 72, ContactPhase::Move, [750., 510.], 45, TouchCancelReason::Rollback);
            let after2 = nav.state.camera.clone();
            assert_ne!(after2.view(), after1.view());
            let (first_id, second_id) = if cancel_second_first { (72, 71) } else { (71, 72) };
            touch(&mut nav, first_id, ContactPhase::Cancel, [750., 510.], 55, TouchCancelReason::Rollback);
            assert_eq!(nav.state.camera.view(), after2.view(), "{command:?}: partial NavigationContact cancel must not jump");
            touch(&mut nav, second_id, ContactPhase::Cancel, [400., 390.], 65, TouchCancelReason::Rollback);
            assert_eq!(nav.state.camera.view(), n0.view(), "{command:?}: cancelling both transferred NavigationContacts restores pre-gesture view");
        }
    }

    let mut raw = painted_session();
    raw.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
    let r0 = raw.state.camera.clone();
    raw.touch(1, PenPhase::Down, [400., 400.]);
    raw.touch(1, PenPhase::Move, [460., 430.]);
    assert_ne!(raw.state.camera.view(), r0.view());
    raw.touch(1, PenPhase::Cancel, [460., 430.]);
    assert_eq!(raw.state.camera.view(), r0.view(), "raw UiSession::touch Cancel restores view");
    raw.touch(2, PenPhase::Down, [400., 400.]);
    raw.touch(2, PenPhase::Move, [460., 430.]);
    let kept = raw.state.camera.clone();
    raw.touch(2, PenPhase::Up, [460., 430.]);
    assert_eq!(raw.state.camera.view(), kept.view(), "raw UiSession::touch Up keeps view");

    let mut resized = painted_session();
    resized.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
    touch(&mut resized, 1, ContactPhase::Down, [400., 400.], 0, TouchCancelReason::Rollback);
    touch(&mut resized, 1, ContactPhase::Move, [470., 440.], 25, TouchCancelReason::Rollback);
    resized.set_viewport_rotated([800., 1000.], [800, 1000], 1).unwrap();
    let after_rot = resized.state.camera.clone();
    touch(&mut resized, 1, ContactPhase::Cancel, [470., 440.], 40, TouchCancelReason::Rollback);
    assert_eq!(resized.state.camera.view(), after_rot.view(), "resize/rotation discards snapshot");

    let mut ext_before = painted_session();
    ext_before.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
    touch(&mut ext_before, 1, ContactPhase::Down, [400., 400.], 0, TouchCancelReason::Rollback);
    invoke(&mut ext_before, CommandId::ZoomIn);
    let zoomed = ext_before.state.camera.clone();
    touch(&mut ext_before, 1, ContactPhase::Move, [470., 440.], 25, TouchCancelReason::Rollback);
    assert_ne!(ext_before.state.camera.view(), zoomed.view());
    touch(&mut ext_before, 1, ContactPhase::Cancel, [470., 440.], 40, TouchCancelReason::Rollback);
    assert_eq!(ext_before.state.camera.view(), zoomed.view(), "independent camera change before first touch motion becomes rollback target");

    let mut ext_after = painted_session();
    ext_after.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
    touch(&mut ext_after, 1, ContactPhase::Down, [400., 400.], 0, TouchCancelReason::Rollback);
    touch(&mut ext_after, 1, ContactPhase::Move, [470., 440.], 25, TouchCancelReason::Rollback);
    invoke(&mut ext_after, CommandId::ZoomIn);
    let zoomed_after = ext_after.state.camera.clone();
    touch(&mut ext_after, 1, ContactPhase::Cancel, [470., 440.], 40, TouchCancelReason::Rollback);
    assert_eq!(ext_after.state.camera.view(), zoomed_after.view(), "independent camera change after touch motion discards rollback snapshot");

    let mut locked = painted_session();
    locked.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
    let l0 = locked.state.camera.clone();
    touch(&mut locked, 1, ContactPhase::Down, [400., 400.], 0, TouchCancelReason::Rollback);
    touch(&mut locked, 1, ContactPhase::Move, [470., 440.], 25, TouchCancelReason::Rollback);
    locked.state.camera.zoom_locked = true;
    locked.state.camera.rotation_locked = true;
    touch(&mut locked, 1, ContactPhase::Cancel, [470., 440.], 40, TouchCancelReason::Rollback);
    assert_eq!(locked.state.camera.view(), l0.view());
    assert!(locked.state.camera.zoom_locked && locked.state.camera.rotation_locked, "restore must preserve current locks");

    let mut finger_guard = painted_session();
    finger_guard.state.settings.finger_drawing = FingerDrawing::On;
    touch(&mut finger_guard, 1, ContactPhase::Down, [400., 400.], 0, TouchCancelReason::Rollback);
    invoke(&mut finger_guard, CommandId::ZoomIn);
    finger_guard.state.camera.zoom_locked = true;
    let after_zoom = finger_guard.state.camera.clone();
    touch(&mut finger_guard, 1, ContactPhase::Cancel, [400., 400.], 30, TouchCancelReason::Rollback);
    assert_eq!(finger_guard.state.camera.view(), after_zoom.view(), "withdraw_finger must not clobber independent camera change");
    assert!(finger_guard.state.camera.zoom_locked, "withdraw_finger must preserve current locks");

    for reason in [TouchCancelReason::Rollback, TouchCancelReason::KeepView] {
        let mut prev = painted_session();
        prev.state.settings.finger_drawing = FingerDrawing::On;
        let _switch = prev.open_document_switch();
        touch(&mut prev, 1, ContactPhase::Down, [350., 400.], 0, TouchCancelReason::Rollback);
        touch(&mut prev, 2, ContactPhase::Down, [550., 400.], 5, TouchCancelReason::Rollback);
        touch(&mut prev, 1, ContactPhase::Move, [300., 360.], 25, TouchCancelReason::Rollback);
        touch(&mut prev, 2, ContactPhase::Move, [620., 450.], 30, TouchCancelReason::Rollback);
        touch(&mut prev, 1, ContactPhase::Cancel, [300., 360.], 40, reason);
        touch(&mut prev, 2, ContactPhase::Cancel, [620., 450.], 45, reason);

        let mut next = painted_session();
        next.state.settings.finger_drawing = FingerDrawing::On;
        let next0 = next.state.camera.clone();
        next.adopt_switch_contacts(&prev);
        drop(_switch);
        next.release_switch_contacts();
        assert_eq!(
            next.state.camera.view() == next0.view(),
            reason == TouchCancelReason::Rollback,
            "document-switch replay must preserve cancel_reason={reason:?}"
        );
    }

    let mut fill_s = painted_session();
    fill_s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut fill_s, CommandId::Fill);
    let fill_cp = fill_s.engine.checkpoint();
    let fill_art = fill_s.engine.document().artwork.clone();
    touch(&mut fill_s, 1, ContactPhase::Down, [200., 240.], 10, TouchCancelReason::Rollback);
    fill_s.frame(1_020_000_000, 1_020_000_000).unwrap();
    let fill_req = fill_s.renderer_mut().region_requests.last().unwrap().clone();
    touch(&mut fill_s, 1, ContactPhase::Cancel, [200., 240.], 25, TouchCancelReason::Rollback);
    let fill_px = std::sync::Arc::new(layer_core::SelectionPixels::bytes([8, 1], [0, 0, 8, 1], vec![0xffffffff; 2]).unwrap());
    fill_s.renderer_mut().region_reply = Some(layer_render::RegionResult { next: None,
        translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
        request_id: fill_req.request_id, pixels: fill_px, placement: layer_core::Affine::IDENTITY, tonal_sample: None,
    });
    fill_s.frame(1_040_000_000, 1_040_000_000).unwrap();
    assert_eq!(fill_s.engine.checkpoint(), fill_cp, "stale async fill reply after finger Cancel must not change history");
    assert_eq!(fill_s.engine.document().artwork, fill_art, "stale async fill reply after finger Cancel must not alter artwork");
    assert!(fill_s.engine.document().working.selection.is_none());

    let mut pick_s = painted_session();
    pick_s.state.settings.finger_drawing = FingerDrawing::Off;
    let pick_colors = pick_s.state.colors.clone();
    let pick_tool = pick_s.state.layer_tools.tool;
    touch(&mut pick_s, 1, ContactPhase::Down, [250., 300.], 10, TouchCancelReason::Rollback);
    pick_s.frame(1_450_000_000, 1_450_000_000).unwrap();
    assert!(pick_s.state.layer_tools.tool.picks_color(), "precondition: finger hold opened picker");
    pick_s.frame(1_455_000_000, 1_455_000_000).unwrap();
    let pick_req = pick_s.renderer_mut().sample_requests.last().unwrap().request_id;
    touch(&mut pick_s, 1, ContactPhase::Cancel, [250., 300.], 460, TouchCancelReason::Rollback);
    pick_s.renderer_mut().sample_reply = Some(layer_render::ColorSample {
        request_id: pick_req, rgba: [1.0, 0.0, 0.0, 1.0], layer: None,
    });
    pick_s.frame(1_480_000_000, 1_480_000_000).unwrap();
    assert_eq!(pick_s.state.colors, pick_colors, "stale async picker reply after finger Cancel must not change color");
    assert_eq!(pick_s.state.layer_tools.tool, pick_tool, "cancelled finger picker must restore previous tool");
}

#[test]
fn finger_landing_during_slider_is_ignored_without_panning_or_spoiling_rollback() {
    let vp = [1000.0, 1000.0];
    let send = |s: &mut UiSession<Recorder>, raw: bool, id: u64, phase: ContactPhase, pos: [f32; 2], ms: u64| {
        if raw {
            let pen_phase = match phase {
                ContactPhase::Down => PenPhase::Down,
                ContactPhase::Move => PenPhase::Move,
                ContactPhase::Up => PenPhase::Up,
                ContactPhase::Cancel => PenPhase::Cancel,
            };
            let _ = s.touch(id, pen_phase, pos);
        } else {
            let _ = s.canvas_touch(id, phase, pos, vp, false, 1_000_000_000 + ms * 1_000_000, TouchCancelReason::Rollback).unwrap();
        }
    };
    let slider = |s: &mut UiSession<Recorder>, phase: ContactPhase, opacity: f32| {
        let top = s.state.layers[0].id;
        s.dispatch(UiAction::Effect {
            action: EffectAction::Gesture {
                phase,
                action: Box::new(EffectAction::LayerOpacity { layer: top, opacity }),
            },
        }).unwrap();
    };

    for raw in [false, true] {
        let mut s = painted_session();
        s.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
        let cam0 = s.state.camera.clone();
        slider(&mut s, ContactPhase::Down, 0.4);
        send(&mut s, raw, 1, ContactPhase::Down, [400., 400.], 10);
        slider(&mut s, ContactPhase::Up, 0.4);
        send(&mut s, raw, 1, ContactPhase::Move, [450., 400.], 40);
        send(&mut s, raw, 1, ContactPhase::Up, [450., 400.], 70);
        assert_eq!(s.state.camera.view(), cam0.view(), "raw={raw}: finger Down while slider held must not pan after slider lifts");

        let mut s = painted_session();
        s.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
        let cam0 = s.state.camera.clone();
        send(&mut s, raw, 1, ContactPhase::Down, [400., 400.], 0);
        send(&mut s, raw, 1, ContactPhase::Move, [440., 400.], 20);
        let panned = s.state.camera.clone();
        assert_ne!(panned.view(), cam0.view());
        slider(&mut s, ContactPhase::Down, 0.45);
        send(&mut s, raw, 2, ContactPhase::Down, [600., 500.], 30);
        send(&mut s, raw, 2, ContactPhase::Up, [600., 500.], 40);
        send(&mut s, raw, 1, ContactPhase::Cancel, [440., 400.], 50);
        assert_eq!(s.state.camera.view(), cam0.view(), "raw={raw}: B landing and lifting during slider must not set keep_view for A");
        slider(&mut s, ContactPhase::Up, 0.45);

        let mut s = painted_session();
        s.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
        let cam0 = s.state.camera.clone();
        send(&mut s, raw, 1, ContactPhase::Down, [400., 400.], 0);
        send(&mut s, raw, 1, ContactPhase::Move, [440., 400.], 20);
        assert_ne!(s.state.camera.view(), cam0.view());
        slider(&mut s, ContactPhase::Down, 0.5);
        send(&mut s, raw, 2, ContactPhase::Down, [600., 500.], 30);
        send(&mut s, raw, 1, ContactPhase::Cancel, [440., 400.], 40);
        assert_eq!(s.state.camera.view(), cam0.view(), "raw={raw}: Cancel A before B lifts must restore immediately without waiting for B");
        let rev_after_restore = s.state.camera.revision;
        send(&mut s, raw, 2, ContactPhase::Up, [600., 500.], 55);
        assert_eq!(s.state.camera.revision, rev_after_restore, "raw={raw}: later B Up must not restore a second time");
        slider(&mut s, ContactPhase::Up, 0.5);
    }
}

#[test]
fn queued_alt_eyedropper_hold_settles_after_touch_camera_rollback_and_controls() {
    let vp = [1000.0, 1000.0];
    let touch = |s: &mut UiSession<Recorder>, id, phase, pos, ms: u64, reason| {
        s.canvas_touch(id, phase, pos, vp, false, 1_000_000_000 + ms * 1_000_000, reason).unwrap()
    };
    let send_key = |s: &mut UiSession<Recorder>, name: &str, pressed: bool, modifiers: Modifiers| {
        s.input(UiInput::Key {
            key: name.into(),
            latin: None,
            pressed,
            repeat: false,
            modifiers,
            divider: None,
            editing: false,
        }).unwrap()
    };

    for (end_phase, reason, expect_restore) in [
        (ContactPhase::Cancel, TouchCancelReason::Rollback, true),
        (ContactPhase::Up, TouchCancelReason::Rollback, false),
        (ContactPhase::Cancel, TouchCancelReason::KeepView, false),
    ] {
        let mut s = painted_session();
        s.state.settings.finger_drawing = FingerDrawing::On;
        let cam0 = s.state.camera.clone();
        send_key(&mut s, " ", true, Modifiers::default());
        touch(&mut s, 1, ContactPhase::Down, [400., 400.], 10, TouchCancelReason::Rollback);
        touch(&mut s, 1, ContactPhase::Move, [440., 400.], 25, TouchCancelReason::Rollback);
        let panned = s.state.camera.clone();
        assert_ne!(panned.view(), cam0.view());
        send_key(&mut s, " ", false, Modifiers::default());
        send_key(&mut s, "Alt", true, Modifiers { alt: true, ..Modifiers::default() });
        assert!(!s.state.layer_tools.tool.picks_color(), "Alt eyedropper hold must stay queued while pan contact is down");
        touch(&mut s, 1, end_phase, [440., 400.], 40, reason);
        assert!(s.state.layer_tools.tool.picks_color(), "{end_phase:?}/{reason:?}: queued Alt eyedropper hold must activate on terminal");
        if expect_restore {
            assert_eq!(s.state.camera.view(), cam0.view(), "rollback Cancel with queued Alt hold must restore original view before eyedropper opens");
        } else {
            assert_eq!(s.state.camera.view(), panned.view(), "{end_phase:?}/{reason:?} with queued Alt hold must keep panned view");
        }
        send_key(&mut s, "Alt", false, Modifiers::default());
    }
}

#[test]
fn positionless_cancel_prefers_last_real_position_and_cannot_sample_paint_or_record() {
    use layer_engine::recording::{self, Record, StopReason};

    let vp = [1000.0, 1000.0];
    let touch = |s: &mut UiSession<Recorder>, id, phase, pos, ms: u64| {
        s.canvas_touch(id, phase, pos, vp, false, 1_000_000_000 + ms * 1_000_000, TouchCancelReason::Rollback).unwrap()
    };

    let mut fill_s = painted_session();
    fill_s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut fill_s, CommandId::Fill);
    let cp0 = fill_s.engine.checkpoint();
    let art0 = fill_s.engine.document().artwork.clone();
    touch(&mut fill_s, 1, ContactPhase::Down, [200., 240.], 10);
    fill_s.input(UiInput::Blur).unwrap();
    fill_s.stroke_recording().start("positionless").unwrap();
    let samples_before = fill_s.renderer_mut().sample_requests.len();
    let reply = touch(&mut fill_s, 1, ContactPhase::Cancel, [f32::NAN, f32::NAN], 30);
    assert!(!reply.paint);
    for ms in [40u64, 60] {
        let now = 1_000_000_000 + ms * 1_000_000;
        fill_s.frame(now, now).unwrap();
    }
    assert_eq!(fill_s.renderer_mut().sample_requests.len(), samples_before, "positionless terminal must not sample color");
    assert!(fill_s.renderer_mut().region_requests.is_empty(), "positionless Cancel after Fill+Blur must not start a region request");
    assert_eq!(fill_s.stroke_lifecycle(), StrokeLifecycle::Idle);
    assert_eq!(fill_s.engine.checkpoint(), cp0);
    assert_eq!(fill_s.engine.document().artwork, art0);
    let raw_points: Vec<[f32; 2]> = {
        let mut rec = fill_s.stroke_recording();
        rec.stop(StopReason::Manual);
        recording::read(rec.bytes().unwrap().as_slice())
            .unwrap()
            .into_iter()
            .filter_map(|r| match r {
                Record::Raw { event, .. } => Some([event.surface_position.x, event.surface_position.y]),
                _ => None,
            })
            .collect()
    };
    assert!(raw_points.iter().all(|&p| p == [200., 240.]), "any recorded Raw point must use last real position, never [0, 0]: {raw_points:?}");

    let mut hand_s = painted_session();
    hand_s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut hand_s, CommandId::Hand);
    let cam0 = hand_s.state.camera.clone();
    touch(&mut hand_s, 71, ContactPhase::Down, [400., 400.], 10);
    touch(&mut hand_s, 71, ContactPhase::Move, [460., 420.], 20);
    touch(&mut hand_s, 72, ContactPhase::Down, [650., 450.], 30);
    touch(&mut hand_s, 72, ContactPhase::Move, [720., 490.], 40);
    let live = hand_s.live_touch_contacts();
    assert!(live.contains(&(71, [460., 420.])), "transferred Hand member must retain its last real position: {live:?}");
    hand_s.input(UiInput::Blur).unwrap();
    touch(&mut hand_s, 72, ContactPhase::Cancel, [f32::NAN, f32::NAN], 50);
    touch(&mut hand_s, 71, ContactPhase::Cancel, [f32::NAN, f32::NAN], 55);
    assert_eq!(hand_s.state.camera.view(), cam0.view(), "positionless Cancels using last real positions must restore view");
}

#[test]
fn blur_retains_fill_finger_id_so_finite_cancel_discards_deferred_fill_down() {
    let vp = [1000.0, 1000.0];
    let touch = |s: &mut UiSession<Recorder>, id, phase, pos, ms: u64| {
        s.canvas_touch(id, phase, pos, vp, false, 1_000_000_000 + ms * 1_000_000, TouchCancelReason::Rollback).unwrap()
    };

    let mut s = painted_session();
    s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut s, CommandId::Fill);
    s.renderer_mut().settling = true;
    touch(&mut s, 1, ContactPhase::Down, [200., 240.], 10);
    assert!(s.holding_input(), "precondition: pending backing holds Fill Down in deferred queue");
    s.input(UiInput::Blur).unwrap();
    touch(&mut s, 1, ContactPhase::Cancel, [200., 240.], 25);
    assert!(!s.holding_input(), "finite Cancel after Blur must discard deferred Fill Down immediately");
    s.renderer_mut().settling = false;
    for ms in [40u64, 60, 80] {
        let now = 1_000_000_000 + ms * 1_000_000;
        s.frame(now, now).unwrap();
    }
    assert!(s.renderer_mut().region_requests.is_empty(), "cancelled deferred Fill Down must not start a region request");
    assert_eq!(s.stroke_lifecycle(), StrokeLifecycle::Idle);
    assert!(!s.engine.has_active_stroke());
}

#[test]
fn nonfinite_cancel_cancels_active_fill_gesture_without_blur() {
    let vp = [1000.0, 1000.0];
    let touch = |s: &mut UiSession<Recorder>, id, phase, pos, ms: u64| {
        s.canvas_touch(id, phase, pos, vp, false, 1_000_000_000 + ms * 1_000_000, TouchCancelReason::Rollback).unwrap()
    };

    let mut s = painted_session();
    s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut s, CommandId::Fill);
    let cp0 = s.engine.checkpoint();
    let art0 = s.engine.document().artwork.clone();
    let undo0 = s.engine.can_undo();
    touch(&mut s, 1, ContactPhase::Down, [200., 240.], 10);
    s.frame(1_020_000_000, 1_020_000_000).unwrap();
    let req = s.renderer_mut().region_requests.last().unwrap().clone();
    touch(&mut s, 1, ContactPhase::Cancel, [f32::NAN, f32::NAN], 25);
    let px = std::sync::Arc::new(layer_core::SelectionPixels::bytes([8, 1], [0, 0, 8, 1], vec![0xffffffff; 2]).unwrap());
    s.renderer_mut().region_reply = Some(layer_render::RegionResult { next: None,
        translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
        request_id: req.request_id, pixels: px, placement: layer_core::Affine::IDENTITY, tonal_sample: None,
    });
    for ms in [40u64, 60] {
        let now = 1_000_000_000 + ms * 1_000_000;
        s.frame(now, now).unwrap();
    }
    assert_eq!(s.stroke_lifecycle(), StrokeLifecycle::Idle, "non-finite Cancel must cancel active Fill gesture");
    assert_eq!(s.engine.checkpoint(), cp0);
    assert_eq!(s.engine.document().artwork, art0);
    assert_eq!(s.engine.can_undo(), undo0);
    assert!(s.engine.document().working.selection.is_none());
}

#[test]
fn r3_item2_isolated_blur_and_cancel_orders_keep_cancel_as_single_touch_rollback_owner() {
    for blur_first in [false, true] {
        let mut s = session(Platform::Android);
        s.dispatch(UiAction::Preferences {
            action: PreferenceAction::Edit {
                id: PreferenceId::FingerDrawing,
                value: PreferenceValue::Choice(1),
            },
        }).unwrap();
        let send_finger = |s: &mut UiSession<Recorder>, phase: ContactPhase, pos: [f32; 2], ms: u64| {
            let reply = s.input(pointer_input(1, phase, PointerKind::Touch, PointerButton::Primary, pos, ms * 1_000_000)).unwrap();
            if reply.paint {
                let pen_phase = match phase {
                    ContactPhase::Down => PenPhase::Down,
                    ContactPhase::Move => PenPhase::Move,
                    ContactPhase::Up => PenPhase::Up,
                    ContactPhase::Cancel => PenPhase::Cancel,
                };
                s.pen(PenEvent {
                    device_id: 1,
                    sequence: ms,
                    timestamp_ns: ms * 1_000_000,
                    view_revision: s.state.camera.revision,
                    surface_position: Point { x: pos[0], y: pos[1] },
                    pressure: if matches!(pen_phase, PenPhase::Down | PenPhase::Move) { 1.0 } else { 0.0 },
                    tilt_radians: [0.0; 2],
                    twist_radians: 0.0,
                    distance: 0.0,
                    phase: pen_phase,
                    tool: layer_engine::ToolKind::Finger,
                    flags: SampleFlags::PRIMARY,
                });
            }
            reply
        };

        assert!(send_finger(&mut s, ContactPhase::Down, [195.0, 260.0], 10).paint);
        assert!(send_finger(&mut s, ContactPhase::Move, [255.0, 300.0], 20).paint);
        s.frame(20_000_000, 20_000_000).unwrap();
        assert!(s.engine.has_active_stroke());

        if blur_first {
            let blur = s.input(UiInput::Blur).unwrap();
            assert!(!blur.cancel_paint && !blur.paint_cancelled,
                "Blur before Cancel must not withdraw a live finger stroke: cancel_paint={} paint_cancelled={}",
                blur.cancel_paint, blur.paint_cancelled);
            assert!(s.engine.has_active_stroke(), "live finger stroke must remain owned until ContactPhase::Cancel");
            let cancel = send_finger(&mut s, ContactPhase::Cancel, [255.0, 300.0], 30);
            assert!(cancel.cancel_paint && cancel.paint_cancelled,
                "Cancel after Blur must own the single rollback: cancel_paint={} paint_cancelled={}",
                cancel.cancel_paint, cancel.paint_cancelled);
        } else {
            let cancel = send_finger(&mut s, ContactPhase::Cancel, [255.0, 300.0], 30);
            assert!(cancel.cancel_paint && cancel.paint_cancelled,
                "Cancel before Blur must own the single rollback: cancel_paint={} paint_cancelled={}",
                cancel.cancel_paint, cancel.paint_cancelled);
            let blur = s.input(UiInput::Blur).unwrap();
            assert!(!blur.cancel_paint && !blur.paint_cancelled,
                "Blur after Cancel must not cancel again: cancel_paint={} paint_cancelled={}",
                blur.cancel_paint, blur.paint_cancelled);
        }
        s.frame(30_000_000, 30_000_000).unwrap();
        assert!(!s.engine.has_active_stroke());
        assert_eq!(s.engine.metrics().committed_strokes, 0);
    }
}

#[test]
fn a_one_finger_canvas_tap_closes_edit_brush_only_while_one_finger_does_not_draw() {
    use crate::{BrushLibraryAction, LibraryPage};
    let edit_brush = |mode: FingerDrawing, pen_seen: bool| {
        let mut s = session(Platform::Android);
        s.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Android), ..WorkspaceState::default() }),
        }).unwrap();
        s.state.settings.finger_drawing = mode;
        s.state.settings.pen_seen = pen_seen;
        let id = s.state.workspace.layout.header.entries()
            .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } })
            .unwrap().id;
        s.dispatch(UiAction::MeasureHeader {
            height: 48.0,
            items: vec![HeaderItemBounds { id, bounds: Bounds { x: 800.0, y: 4.0, width: 40.0, height: 40.0 } }], menu: None,
        }).unwrap();
        s.dispatch(UiAction::ActivateHeaderItem { id }).unwrap();
        s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::OpenBrush { id: s.state.brush.preset } }).unwrap();
        assert_eq!(s.brush_settings.as_ref().unwrap().page, LibraryPage::Brush);
        s
    };
    let open = |s: &UiSession<Recorder>| s.state.customization.drawer.is_some();

    for (mode, pen_seen, closes) in [
        (FingerDrawing::Auto, true, true), (FingerDrawing::Off, false, true), (FingerDrawing::MoveCanvas, false, true),
        (FingerDrawing::Auto, false, false), (FingerDrawing::On, true, false),
    ] {
        let mut s = edit_brush(mode, pen_seen);
        tap(&mut s, 1, 0, 80);
        assert_eq!(open(&s), !closes, "{mode:?}, pen seen {pen_seen}");
    }

    let mut s = edit_brush(FingerDrawing::Auto, true);
    let view = s.state.camera.view();
    for id in 0..2 { finger(&mut s, 20 + id, ContactPhase::Down, [300. + 80. * id as f32, 400.], 1_000 + id * 10); }
    for id in 0..2 { finger(&mut s, 20 + id, ContactPhase::Move, [360. + 80. * id as f32, 430.], 1_100 + id * 10); }
    for id in 0..2 { finger(&mut s, 20 + id, ContactPhase::Up, [360. + 80. * id as f32, 430.], 1_200 + id * 10); }
    assert_ne!(s.state.camera.view(), view);
    assert!(open(&s), "two fingers move the canvas beside the open editor");

    finger(&mut s, 30, ContactPhase::Down, [300., 400.], 2_000);
    finger(&mut s, 30, ContactPhase::Move, [380., 440.], 2_060);
    finger(&mut s, 30, ContactPhase::Up, [380., 440.], 2_100);
    assert!(open(&s), "a one-finger drag is not a tap");

    s.pen(event(&s, 3_000_000_000, PenPhase::Down, 1.));
    s.pen(event(&s, 3_010_000_000, PenPhase::Up, 1.));
    s.frame(3_020_000_000, 3_020_000_000).unwrap();
    assert!(open(&s), "the pen paints beside the open editor");

    tap(&mut s, 1, 5_000, 80);
    assert!(!open(&s));
    assert!(s.state.brush_settings.is_none());
}

#[test]
fn indirect_scale_quick_pinch_fits_restores_and_keeps_ambiguous_or_cancelled_gestures_as_zoom() {
    let ms = 1_000_000u64;
    let run_pinch = |s: &mut UiSession<Recorder>, scales: &[f32], step_ms: u64, end_delay_ms: u64, explicit_end: bool, cancelled: bool, start_ms: u64| {
        let mut t = start_ms * ms;
        s.begin_indirect_pinch(t, explicit_end);
        let mut prev = 1.0f32;
        for &scale in scales {
            t += step_ms * ms;
            s.update_indirect_pinch([400., 300.], [400., 300.], scale / prev, scale, 0., t).unwrap();
            prev = scale;
        }
        t += end_delay_ms * ms;
        let finished = s.finish_indirect_pinch(t, t, cancelled);
        (finished, t)
    };

    for platform in [Platform::Gtk, Platform::Ios, Platform::Web, Platform::Android] {
        let mut s = session(platform);
        invoke(&mut s, CommandId::AddLayer);
        let layers_before = s.state.layers.len();
        let checkpoint = s.engine.checkpoint();
        s.dispatch(UiAction::Invoke { command: CommandId::FlipHorizontal }).unwrap();
        s.gesture([400., 300.], [330., 260.], 2.4, 0.35).unwrap();
        let saved = s.state.camera.view();

        let (fit_change, end_ns) = run_pinch(&mut s, &[0.85, 0.65], 50, 20, true, false, 100);
        assert!(fit_change.is_some(), "{platform:?}: quick inward pinch fits");
        assert!(s.animating_view());
        s.frame(end_ns + 500 * ms, end_ns + 500 * ms).unwrap();
        assert!(!s.animating_view());
        assert_eq!(s.state.camera.rotation, 0.);
        assert_eq!(s.state.camera.flipped, [true, false]);
        let fitted = s.state.camera.view();
        assert_ne!(fitted, saved);

        let (restore_change, end_ns) = run_pinch(&mut s, &[1.15, 1.50], 50, 20, true, false, 1000);
        assert!(restore_change.is_some(), "{platform:?}: quick outward pinch restores pre-pinch view");
        s.frame(end_ns + 500 * ms, end_ns + 500 * ms).unwrap();
        assert_eq!(s.state.camera.view(), saved);
        assert_eq!(s.state.layers.len(), layers_before);
        assert_eq!(s.engine.checkpoint(), checkpoint, "scale pinches never trigger taps, undo, or clear");
    }

    let mut s = session(Platform::Gtk);
    s.state.reduced_motion = true;
    s.gesture([400., 300.], [350., 280.], 2.2, 0.2).unwrap();
    let saved = s.state.camera.view();

    let (cancelled_fit, _) = run_pinch(&mut s, &[0.60], 80, 10, true, true, 100);
    assert!(cancelled_fit.is_none());
    assert!(s.navigation.quick_fit.is_none());
    let zoomed = s.state.camera.view();
    assert_ne!(zoomed, saved);

    let (implicit_fit, _) = run_pinch(&mut s, &[0.60], 80, 10, false, false, 500);
    assert!(implicit_fit.is_none(), "implicit-end sources stay ordinary zoom");
    assert!(s.navigation.quick_fit.is_none());

    let (slow_fit, _) = run_pinch(&mut s, &[0.60], 320, 10, true, false, 1000);
    assert!(slow_fit.is_none(), "slow pinch stays ordinary zoom");
    let (ambiguous, _) = run_pinch(&mut s, &[0.80], 80, 10, true, false, 1500);
    assert!(ambiguous.is_none(), "ambiguous scale stays ordinary zoom");

    let before_fit = s.state.camera.view();
    let (instant_fit, _) = run_pinch(&mut s, &[0.60], 80, 10, true, false, 2000);
    assert!(instant_fit.is_some());
    assert!(!s.animating_view(), "reduced motion snaps without animating");
    let fitted = s.state.camera.view();
    assert_ne!(fitted, before_fit);

    s.gesture([400., 300.], [420., 300.], 1.0, 0.0).unwrap();
    let (stale_restore, _) = run_pinch(&mut s, &[1.50], 80, 10, true, false, 2500);
    assert!(stale_restore.is_none(), "intervening navigation invalidates quick restore");

    s.state.settings.quick_pinch_fit = false;
    assert!(run_pinch(&mut s, &[0.55], 80, 10, true, false, 3000).0.is_none());
    s.state.settings.quick_pinch_fit = true;
    s.state.settings.quick_pinch_restore = false;
    assert!(run_pinch(&mut s, &[0.55], 80, 10, true, false, 3500).0.is_some());
    assert!(run_pinch(&mut s, &[1.55], 80, 10, true, false, 4000).0.is_none());
}

#[test]
fn three_finger_gestures_never_move_the_canvas_and_rule_three_handles_withdrawal_and_grazing() {
    let is_cleared = |s: &UiSession<Recorder>, painted_cp: u64| {
        s.engine.checkpoint() != painted_cp
            && s.engine.document().target_operations(s.engine.document().working.target.unwrap()).unwrap().is_empty()
    };

    for (name, end_pos) in [
        ("drag", [[390., 400.], [470., 400.], [550., 400.]]),
        ("pinch", [[240., 400.], [380., 400.], [520., 400.]]),
        ("rotate", [[300., 340.], [380., 400.], [460., 460.]]),
    ] {
        let mut s = painted_session();
        let cam0 = s.state.camera.view();
        let starts = [[300., 400.], [380., 400.], [460., 400.]];
        for (i, pos) in starts.into_iter().enumerate() {
            finger(&mut s, 10 + i as u64, ContactPhase::Down, pos, i as u64 * 10);
        }
        for (i, pos) in end_pos.into_iter().enumerate() {
            finger(&mut s, 10 + i as u64, ContactPhase::Move, pos, 60 + i as u64 * 5);
        }
        assert_eq!(s.state.camera.view(), cam0, "three-finger {name} must leave view unchanged");
        finger(&mut s, 12, ContactPhase::Up, end_pos[2], 120);
        finger(&mut s, 10, ContactPhase::Move, [end_pos[0][0] + 60., end_pos[0][1]], 150);
        finger(&mut s, 11, ContactPhase::Move, [end_pos[1][0] + 60., end_pos[1][1]], 155);
        assert_eq!(s.state.camera.view(), cam0, "three-finger {name} lifted to two must leave view unchanged");
        finger(&mut s, 11, ContactPhase::Up, [end_pos[1][0] + 60., end_pos[1][1]], 180);
        finger(&mut s, 10, ContactPhase::Move, [end_pos[0][0] + 120., end_pos[0][1]], 210);
        assert_eq!(s.state.camera.view(), cam0, "three-finger {name} lifted to one must leave view unchanged");
        finger(&mut s, 10, ContactPhase::Up, [end_pos[0][0] + 120., end_pos[0][1]], 240);
    }

    let mut failed_scrub = painted_session();
    let cam0 = failed_scrub.state.camera.view();
    let painted = failed_scrub.engine.document().clone();
    scrub_contacts(&mut failed_scrub, ContactPhase::Down, [0.; 2], 0, 3);
    scrub_contacts(&mut failed_scrub, ContactPhase::Move, [60., 0.], 80, 3);
    finger(&mut failed_scrub, 10, ContactPhase::Move, [330., 460.], 120);
    scrub_contacts(&mut failed_scrub, ContactPhase::Move, [0., 0.], 180, 3);
    scrub_contacts(&mut failed_scrub, ContactPhase::Move, [60., 0.], 240, 3);
    assert_eq!(failed_scrub.state.camera.view(), cam0, "failed scrub must leave view unchanged");
    finger(&mut failed_scrub, 12, ContactPhase::Up, [520., 400.], 270);
    finger(&mut failed_scrub, 10, ContactPhase::Move, [420., 400.], 300);
    finger(&mut failed_scrub, 11, ContactPhase::Move, [500., 400.], 305);
    assert_eq!(failed_scrub.state.camera.view(), cam0, "failed scrub lifted to two must leave view unchanged");
    finger(&mut failed_scrub, 11, ContactPhase::Up, [500., 400.], 330);
    finger(&mut failed_scrub, 10, ContactPhase::Move, [480., 400.], 360);
    assert_eq!(failed_scrub.state.camera.view(), cam0, "failed scrub lifted to one must leave view unchanged");
    finger(&mut failed_scrub, 10, ContactPhase::Up, [480., 400.], 390);
    assert_live_artwork_eq(failed_scrub.engine.document(), &painted);

    let mut late_scrub = painted_session();
    let cam0 = late_scrub.state.camera.view();
    let painted_cp = late_scrub.engine.checkpoint();
    finger(&mut late_scrub, 10, ContactPhase::Down, [300., 400.], 0);
    finger(&mut late_scrub, 11, ContactPhase::Down, [380., 400.], 20);
    finger(&mut late_scrub, 10, ContactPhase::Move, [380., 400.], 105);
    finger(&mut late_scrub, 11, ContactPhase::Move, [460., 400.], 110);
    assert_ne!(late_scrub.state.camera.view(), cam0, "pair moves before third lands");
    finger(&mut late_scrub, 12, ContactPhase::Down, [540., 400.], 120);
    assert_eq!(late_scrub.state.camera.view(), cam0, "third finger at 120 ms withdraws transform and returns view");
    for (step, dx) in [-40., 0., -40.].into_iter().enumerate() {
        let t = 220 + step as u64 * 100;
        finger(&mut late_scrub, 10, ContactPhase::Move, [380. + dx, 400.], t);
        finger(&mut late_scrub, 11, ContactPhase::Move, [460. + dx, 400.], t + 5);
        finger(&mut late_scrub, 12, ContactPhase::Move, [540. + dx, 400.], t + 10);
    }
    assert!(is_cleared(&late_scrub, painted_cp), "scrub armed at 120 ms clears the layer");
    assert_eq!(late_scrub.state.camera.view(), cam0, "view stays at start after scrub");
    finger(&mut late_scrub, 10, ContactPhase::Up, [340., 400.], 460);
    finger(&mut late_scrub, 11, ContactPhase::Up, [420., 400.], 465);
    finger(&mut late_scrub, 12, ContactPhase::Up, [500., 400.], 470);

    let mut staggered_pan = painted_session();
    let cam0 = staggered_pan.state.camera.view();
    finger(&mut staggered_pan, 10, ContactPhase::Down, [300., 400.], 0);
    finger(&mut staggered_pan, 11, ContactPhase::Down, [380., 400.], 165);
    finger(&mut staggered_pan, 10, ContactPhase::Move, [360., 400.], 200);
    finger(&mut staggered_pan, 11, ContactPhase::Move, [440., 400.], 205);
    assert_ne!(staggered_pan.state.camera.view(), cam0, "staggered pair pans before third lands");
    finger(&mut staggered_pan, 12, ContactPhase::Down, [520., 400.], 225);
    assert_eq!(staggered_pan.state.camera.view(), cam0, "third finger within 200 ms of second returns the view");
    finger(&mut staggered_pan, 10, ContactPhase::Move, [400., 400.], 260);
    finger(&mut staggered_pan, 11, ContactPhase::Move, [480., 400.], 265);
    finger(&mut staggered_pan, 12, ContactPhase::Move, [560., 400.], 270);
    assert_eq!(staggered_pan.state.camera.view(), cam0, "view stays fixed after withdrawal");
    finger(&mut staggered_pan, 10, ContactPhase::Up, [400., 400.], 300);
    finger(&mut staggered_pan, 11, ContactPhase::Up, [480., 400.], 305);
    finger(&mut staggered_pan, 12, ContactPhase::Up, [560., 400.], 310);

    let mut grazing = painted_session();
    let cam0 = grazing.state.camera.view();
    finger(&mut grazing, 10, ContactPhase::Down, [400., 400.], 0);
    finger(&mut grazing, 11, ContactPhase::Down, [600., 400.], 20);
    finger(&mut grazing, 10, ContactPhase::Move, [350., 400.], 125);
    finger(&mut grazing, 11, ContactPhase::Move, [650., 400.], 130);
    let after_spread = grazing.state.camera.clone();
    assert!(after_spread.zoom > cam0.document_to_surface[0] * 1.4 || (after_spread.zoom / painted_session().state.camera.zoom - 1.5).abs() < 0.05);
    finger(&mut grazing, 12, ContactPhase::Down, [500., 550.], 165);
    assert_eq!(grazing.state.camera, after_spread, "grazing third finger during pinch does not jump or return view");
    finger(&mut grazing, 12, ContactPhase::Move, [580., 620.], 180);
    assert_eq!(grazing.state.camera, after_spread, "grazing third finger does not steer the pinch");
    finger(&mut grazing, 10, ContactPhase::Move, [300., 400.], 200);
    finger(&mut grazing, 11, ContactPhase::Move, [700., 400.], 205);
    assert!(grazing.state.camera.zoom > after_spread.zoom, "pinch continues with the original pair");
    finger(&mut grazing, 10, ContactPhase::Up, [300., 400.], 240);
    finger(&mut grazing, 11, ContactPhase::Up, [700., 400.], 245);
    finger(&mut grazing, 12, ContactPhase::Up, [580., 620.], 250);

    let mut late_third = painted_session();
    finger(&mut late_third, 10, ContactPhase::Down, [350., 400.], 0);
    finger(&mut late_third, 11, ContactPhase::Down, [550., 400.], 20);
    finger(&mut late_third, 10, ContactPhase::Move, [400., 400.], 100);
    finger(&mut late_third, 11, ContactPhase::Move, [600., 400.], 110);
    let before_third = late_third.state.camera.clone();
    finger(&mut late_third, 12, ContactPhase::Down, [500., 550.], 300);
    assert_eq!(late_third.state.camera, before_third, "third finger at 300 ms does not withdraw or jump");
    finger(&mut late_third, 12, ContactPhase::Move, [600., 650.], 320);
    assert_eq!(late_third.state.camera, before_third, "third finger at 300 ms does not steer");
    finger(&mut late_third, 10, ContactPhase::Move, [350., 400.], 340);
    finger(&mut late_third, 11, ContactPhase::Move, [650., 400.], 345);
    assert!(late_third.state.camera.zoom > before_third.zoom, "pair keeps pinching after 300 ms third finger");
    let before_handoff = late_third.state.camera.clone();
    finger(&mut late_third, 10, ContactPhase::Up, [350., 400.], 360);
    assert_eq!(late_third.state.camera, before_handoff, "lifting one driver hands off without a jump");
    finger(&mut late_third, 12, ContactPhase::Move, [650., 650.], 380);
    assert_ne!(late_third.state.camera, before_handoff, "third finger takes over once a driver lifts");
    finger(&mut late_third, 11, ContactPhase::Up, [650., 400.], 400);
    let one_left = late_third.state.camera.clone();
    finger(&mut late_third, 12, ContactPhase::Move, [690., 650.], 420);
    assert_ne!(late_third.state.camera, one_left, "one finger left keeps panning");
    finger(&mut late_third, 12, ContactPhase::Up, [690., 650.], 440);

    let mut move_canvas = painted_session();
    move_canvas.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
    let cam0 = move_canvas.state.camera.view();
    finger(&mut move_canvas, 10, ContactPhase::Down, [300., 400.], 0);
    finger(&mut move_canvas, 10, ContactPhase::Move, [370., 400.], 60);
    assert_ne!(move_canvas.state.camera.view(), cam0, "Move Canvas single finger pans by 60 ms");
    finger(&mut move_canvas, 11, ContactPhase::Down, [450., 400.], 85);
    finger(&mut move_canvas, 12, ContactPhase::Down, [530., 400.], 105);
    assert_eq!(move_canvas.state.camera.view(), cam0, "Move Canvas single-finger drag withdrawn by fingers 2 and 3");
    finger(&mut move_canvas, 10, ContactPhase::Move, [420., 400.], 140);
    finger(&mut move_canvas, 11, ContactPhase::Move, [500., 400.], 145);
    finger(&mut move_canvas, 12, ContactPhase::Move, [580., 400.], 150);
    assert_eq!(move_canvas.state.camera.view(), cam0, "three fingers cannot move view after Move Canvas withdrawal");
    finger(&mut move_canvas, 12, ContactPhase::Up, [580., 400.], 180);
    finger(&mut move_canvas, 11, ContactPhase::Up, [500., 400.], 190);
    finger(&mut move_canvas, 10, ContactPhase::Move, [480., 400.], 220);
    assert_eq!(move_canvas.state.camera.view(), cam0, "last remaining finger cannot move view until all lift");
    finger(&mut move_canvas, 10, ContactPhase::Up, [480., 400.], 250);

    for tool in [CommandId::Zoom, CommandId::RotateView] {
        let mut three = painted_session();
        three.state.settings.finger_drawing = FingerDrawing::Off;
        invoke(&mut three, tool);
        let cam0 = three.state.camera.view();
        finger(&mut three, 10, ContactPhase::Down, [300., 400.], 0);
        finger(&mut three, 11, ContactPhase::Down, [420., 400.], 25);
        finger(&mut three, 12, ContactPhase::Down, [540., 400.], 55);
        finger(&mut three, 12, ContactPhase::Move, [660., 520.], 90);
        assert_eq!(three.state.camera.view(), cam0, "{tool:?}: third finger drag with three down must not move view");
        finger(&mut three, 10, ContactPhase::Up, [300., 400.], 120);
        finger(&mut three, 11, ContactPhase::Up, [420., 400.], 125);
        finger(&mut three, 12, ContactPhase::Up, [660., 520.], 130);

        let mut two = painted_session();
        two.state.settings.finger_drawing = FingerDrawing::Off;
        invoke(&mut two, tool);
        let zoom0 = two.state.camera.zoom;
        finger(&mut two, 10, ContactPhase::Down, [400., 400.], 0);
        finger(&mut two, 11, ContactPhase::Down, [600., 400.], 25);
        finger(&mut two, 10, ContactPhase::Move, [300., 400.], 70);
        finger(&mut two, 11, ContactPhase::Move, [700., 400.], 75);
        assert!((two.state.camera.zoom / zoom0 - 2.0).abs() < 0.05, "{tool:?}: two fingers pinch as usual");
        finger(&mut two, 10, ContactPhase::Up, [300., 400.], 120);
        finger(&mut two, 11, ContactPhase::Up, [700., 400.], 125);
    }

    let mut mac = painted_session();
    mac.state.platform = Platform::Mac;
    let tp = |s: &mut UiSession<Recorder>, id, phase, pos, ms: u64| {
        s.input(UiInput::TrackpadTouch { id, phase, position: pos, time_ns: 1_000_000_000 + ms * 1_000_000 }).unwrap()
    };
    let cam0 = mac.state.camera.view();
    tp(&mut mac, 1, ContactPhase::Down, [100., 100.], 0);
    tp(&mut mac, 2, ContactPhase::Down, [140., 100.], 10);
    tp(&mut mac, 3, ContactPhase::Down, [180., 100.], 20);
    tp(&mut mac, 3, ContactPhase::Up, [180., 100.], 60);
    mac.multi_touch_gesture([400., 400.], [400., 400.], 1.25, 0.1).unwrap();
    assert_eq!(mac.state.camera.view(), cam0, "three-finger trackpad gesture still suspends navigation after lifting to two");
    tp(&mut mac, 2, ContactPhase::Up, [140., 100.], 80);
    mac.multi_touch_gesture([400., 400.], [400., 400.], 1.25, 0.1).unwrap();
    assert_eq!(mac.state.camera.view(), cam0, "three-finger trackpad gesture still suspends navigation after lifting to one");
    tp(&mut mac, 1, ContactPhase::Up, [100., 100.], 100);

    tp(&mut mac, 4, ContactPhase::Down, [100., 100.], 500);
    tp(&mut mac, 5, ContactPhase::Down, [160., 100.], 510);
    tp(&mut mac, 4, ContactPhase::Move, [140., 100.], 600);
    tp(&mut mac, 5, ContactPhase::Move, [200., 100.], 605);
    tp(&mut mac, 6, ContactPhase::Down, [260., 100.], 800);
    mac.multi_touch_gesture([400., 400.], [400., 400.], 1.25, 0.1).unwrap();
    assert_ne!(mac.state.camera.view(), cam0, "late third finger on trackpad does not suspend native navigation");
    tp(&mut mac, 4, ContactPhase::Up, [140., 100.], 850);
    tp(&mut mac, 5, ContactPhase::Up, [200., 100.], 855);
    tp(&mut mac, 6, ContactPhase::Up, [260., 100.], 860);
}

fn ipad_session(double_tap: PencilPreferredAction, squeeze: PencilPreferredAction) -> UiSession<Recorder> {
    let mut s = session(Platform::Ios);
    s.input(UiInput::PencilSettings {
        settings: PencilSettings { double_tap, squeeze },
    })
    .unwrap();
    s
}

fn pencil_rows(s: &mut UiSession<Recorder>) -> (crate::TriggerRow, crate::TriggerRow) {
    s.dispatch(UiAction::OpenSettings { page: SettingsPage::Input }).unwrap();
    let view = s.preferences().unwrap();
    let input = view.pages.iter().find(|p| p.id == SettingsPage::Input).unwrap();
    let group_titles: Vec<&str> = input.groups.iter().map(|g| g.title.as_str()).collect();
    let pencil_pos = group_titles.iter().position(|t| *t == "Apple Pencil").expect("Apple Pencil group");
    let nav_pos = group_titles.iter().position(|t| *t == "Navigation").expect("Navigation group");
    assert_eq!(pencil_pos + 1, nav_pos);
    let dt = view.shortcut_page.triggers.iter().find(|t| t.id == PENCIL_DOUBLE_TAP_TRIGGER).unwrap().clone();
    let sq = view.shortcut_page.triggers.iter().find(|t| t.id == PENCIL_SQUEEZE_TRIGGER).unwrap().clone();
    s.dispatch(UiAction::CloseSettings).unwrap();
    (dt, sq)
}

#[test]
fn apple_pencil_follows_every_ipad_setting_and_updates_rows() {
    let mut s = ipad_session(PencilPreferredAction::SwitchEraser, PencilPreferredAction::ShowToolPalette);
    let pen = s.state.brush.preset;

    let (dt, sq) = pencil_rows(&mut s);
    assert_eq!((dt.section.as_str(), dt.label.as_str(), dt.action.as_str(), dt.detail.as_str()), ("Apple Pencil", "Double-tap", "Switch to Eraser", "iPad setting"));
    assert_eq!((sq.section.as_str(), sq.label.as_str(), sq.action.as_str(), sq.detail.as_str()), ("Apple Pencil", "Squeeze (Apple Pencil Pro)", "Essentials", "iPad setting"));

    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    assert!(s.command(CommandId::Eraser).selected);
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    assert!(painting_with(&s, pen));

    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: Some([320., 240.]) }).unwrap().handled);
    let drawer = s.state.customization.quick_menu.as_ref().expect("Essentials opened");
    assert_eq!(drawer.quick_menu.as_ref().unwrap().menu, STARTER_QUICK_MENU_ID);
    assert_eq!(drawer.quick_menu.as_ref().unwrap().origin, [320., 240.]);
    assert_eq!(drawer.columns[0][0], Panel::QuickMenuToolbar(STARTER_QUICK_MENU_TOOLBAR_ID));
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap().handled);
    assert!(s.state.customization.quick_menu.is_none());

    s.input(UiInput::PencilSettings {
        settings: PencilSettings {
            double_tap: PencilPreferredAction::SwitchPrevious,
            squeeze: PencilPreferredAction::ShowColorPalette,
        },
    })
    .unwrap();
    let (dt, sq) = pencil_rows(&mut s);
    assert_eq!((dt.action.as_str(), dt.detail.as_str()), ("Switch to Last Tool", "iPad setting"));
    assert_eq!((sq.action.as_str(), sq.detail.as_str()), ("Color", "iPad setting"));
    invoke(&mut s, CommandId::Lasso);
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    assert!(painting_with(&s, pen));
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap().handled);
    let drawer = s.state.customization.quick_menu.as_ref().unwrap();
    assert_eq!(drawer.quick_menu.as_ref().unwrap().menu, COLOR_QUICK_MENU_ID);
    assert_eq!(drawer.columns[0][0], Panel::Color);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    s.input(UiInput::PencilSettings {
        settings: PencilSettings {
            double_tap: PencilPreferredAction::ShowInkAttributes,
            squeeze: PencilPreferredAction::Ignore,
        },
    })
    .unwrap();
    let (dt, sq) = pencil_rows(&mut s);
    assert_eq!((dt.action.as_str(), dt.detail.as_str()), ("Essentials", "iPad setting"));
    assert_eq!((sq.action.as_str(), sq.detail.as_str()), ("Off in iPad Settings", ""));
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().columns[0][0], Panel::Brushes);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();
    assert!(!s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap().handled);

    s.input(UiInput::PencilSettings {
        settings: PencilSettings {
            double_tap: PencilPreferredAction::RunSystemShortcut,
            squeeze: PencilPreferredAction::ShowToolPalette,
        },
    })
    .unwrap();
    let (dt, _) = pencil_rows(&mut s);
    assert_eq!((dt.action.as_str(), dt.detail.as_str()), ("iPad shortcut", ""));
    assert!(!s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
}

#[test]
fn apple_pencil_handles_missing_tab_deleted_essentials_and_no_quick_menus() {
    let mut s = ipad_session(PencilPreferredAction::ShowColorPalette, PencilPreferredAction::ShowToolPalette);

    let (dt, sq) = pencil_rows(&mut s);
    assert_eq!((dt.action.as_str(), dt.detail.as_str()), ("Color", "iPad setting"));
    assert_eq!((sq.action.as_str(), sq.detail.as_str()), ("Essentials", "iPad setting"));
    s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap();
    let drawer = s.state.customization.quick_menu.as_ref().unwrap();
    assert_eq!(drawer.quick_menu.as_ref().unwrap().menu, COLOR_QUICK_MENU_ID);
    assert_eq!(drawer.columns[0][0], Panel::Color);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::DeleteMenu { menu: COLOR_QUICK_MENU_ID } }).unwrap();
    s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap();
    let drawer = s.state.customization.quick_menu.as_ref().unwrap();
    assert_eq!(drawer.quick_menu.as_ref().unwrap().menu, STARTER_QUICK_MENU_ID);
    assert_eq!(drawer.columns[0][0], Panel::Color);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::RemoveTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Color } }).unwrap();
    let (dt, _) = pencil_rows(&mut s);
    assert_eq!((dt.action.as_str(), dt.detail.as_str()), ("Essentials", "iPad setting"));
    s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap();
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().menu, STARTER_QUICK_MENU_ID);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::DeleteMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
    let (dt, sq) = pencil_rows(&mut s);
    assert_eq!((dt.action.as_str(), sq.action.as_str()), ("Layers", "Layers"));
    s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap();
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().menu, LAYERS_QUICK_MENU_ID);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::DeleteMenu { menu: LAYERS_QUICK_MENU_ID } }).unwrap();
    let (dt, sq) = pencil_rows(&mut s);
    assert_eq!((dt.action.as_str(), dt.detail.as_str()), ("Nothing", "iPad setting"));
    assert_eq!((sq.action.as_str(), sq.detail.as_str()), ("Nothing", "iPad setting"));
    assert!(!s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    assert!(!s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap().handled);
    assert!(s.state.customization.quick_menu.is_none());
}

#[test]
fn apple_pencil_off_and_system_shortcut_win_over_saved_capy_choices() {
    let mut s = ipad_session(PencilPreferredAction::SwitchEraser, PencilPreferredAction::ShowToolPalette);
    s.dispatch(UiAction::OpenSettings { page: SettingsPage::Input }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenActionPicker { trigger: PENCIL_DOUBLE_TAP_TRIGGER.into() } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::ChooseAction { id: CommandId::Eraser.shortcut_id() } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenActionPicker { trigger: PENCIL_SQUEEZE_TRIGGER.into() } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::ChooseAction { id: crate::quick_menu_action_id(STARTER_QUICK_MENU_ID) } }).unwrap();
    s.dispatch(UiAction::CloseSettings).unwrap();

    s.input(UiInput::PencilSettings {
        settings: PencilSettings {
            double_tap: PencilPreferredAction::Ignore,
            squeeze: PencilPreferredAction::RunSystemShortcut,
        },
    })
    .unwrap();
    assert!(!s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    assert!(!s.command(CommandId::Eraser).selected);
    assert!(!s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap().handled);
    assert!(s.state.customization.quick_menu.is_none());

    let (dt, sq) = pencil_rows(&mut s);
    assert_eq!((dt.action.as_str(), dt.detail.as_str()), ("Off in iPad Settings", ""));
    assert_eq!((sq.action.as_str(), sq.detail.as_str()), ("iPad shortcut", ""));

    s.dispatch(UiAction::OpenSettings { page: SettingsPage::Input }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenActionPicker { trigger: PENCIL_DOUBLE_TAP_TRIGGER.into() } }).unwrap();
    let dt_picker = s.preferences().unwrap().shortcut_page.picker.unwrap();
    assert!(dt_picker.leading.iter().all(|a| !a.selected));
    assert!(dt_picker.sections.iter().flat_map(|sec| &sec.actions).any(|a| a.id == CommandId::Eraser.shortcut_id() && a.selected));
    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenActionPicker { trigger: PENCIL_SQUEEZE_TRIGGER.into() } }).unwrap();
    let sq_picker = s.preferences().unwrap().shortcut_page.picker.unwrap();
    assert!(sq_picker.leading.iter().all(|a| !a.selected));
    assert!(sq_picker.sections[0].actions.iter().any(|a| a.id == crate::quick_menu_action_id(STARTER_QUICK_MENU_ID) && a.selected));

    s.dispatch(UiAction::Preferences { action: PreferenceAction::CloseActionPicker }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::Page { page: SettingsPage::QuickMenus } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
    let detail_openers = s.preferences().unwrap().quick_menus.detail.unwrap().openers;
    let sq_opener = detail_openers
        .iter()
        .find(|o| o.opener == QuickMenuOpener::Gesture { trigger: PENCIL_SQUEEZE_TRIGGER.into() })
        .unwrap();
    assert_eq!((sq_opener.label.as_str(), sq_opener.detail.as_str()), ("Pencil squeeze", "iPad shortcut"));
    s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None } }).unwrap();
    let cards = s.preferences().unwrap().quick_menus.opener_page.unwrap().pencil_gestures;
    assert_eq!(cards.len(), 2);
    assert_eq!((cards[0].label.as_str(), cards[0].detail.as_str(), cards[0].enabled), ("Double-tap", "Off in iPad Settings", true));
    assert_eq!((cards[1].label.as_str(), cards[1].detail.as_str(), cards[1].enabled), ("Squeeze", "iPad shortcut", false));
    s.dispatch(UiAction::CloseSettings).unwrap();

    s.input(UiInput::PencilSettings {
        settings: PencilSettings {
            double_tap: PencilPreferredAction::ShowInkAttributes,
            squeeze: PencilPreferredAction::SwitchPrevious,
        },
    })
    .unwrap();
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    assert!(s.command(CommandId::Eraser).selected);
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap().handled);
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().menu, STARTER_QUICK_MENU_ID);
}

#[test]
fn apple_pencil_menu_toggle_tab_switch_in_place_last_tab_and_origins() {
    let mut s = ipad_session(PencilPreferredAction::ShowColorPalette, PencilPreferredAction::ShowToolPalette);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::DeleteMenu { menu: COLOR_QUICK_MENU_ID } }).unwrap();
    let tools_panel = Panel::QuickMenuToolbar(STARTER_TOOLS_TOOLBAR_ID);
    let tools_key = QuickMenuTabKey::Toolbar { id: STARTER_TOOLS_TOOLBAR_ID };
    let palettes_key = QuickMenuTabKey::Panel { panel: Panel::Palettes };

    let saves = |s: &UiSession<Recorder>| s.state.requests.iter().filter(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. })).count();
    let saves0 = saves(&s);
    s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: Some([220., 180.]) }).unwrap();
    s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_none());
    assert_eq!(saves(&s), saves0, "merely opening and closing via Squeeze writes nothing");
    assert!(s.state.settings.quick_menu_tabs.is_empty());

    s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap();
    s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap();
    assert_eq!(saves(&s), saves0, "merely opening a requested tab and closing writes nothing");
    assert!(s.state.settings.quick_menu_tabs.is_empty());

    s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: Some([220., 180.]) }).unwrap();
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: tools_panel, top_left: Some([200., 150.]) } }).unwrap();
    s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_none());
    assert_eq!(s.state.settings.quick_menu_tabs.get(&STARTER_QUICK_MENU_ID), Some(&tools_key));
    let saves_after_pick = saves(&s);
    assert_eq!(saves_after_pick, saves0 + 1);

    s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: Some([220., 180.]) }).unwrap();
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().columns[0][0], tools_panel);
    s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: Some([500., 500.]) }).unwrap();
    let switched = s.state.customization.quick_menu.as_ref().unwrap();
    assert_eq!(switched.columns[0][0], Panel::Color);
    assert_eq!(switched.quick_menu.as_ref().unwrap().origin, [220., 180.]);
    assert!(switched.quick_menu.as_ref().unwrap().top_left.is_some());

    s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_none());
    assert_eq!(s.state.settings.quick_menu_tabs.get(&STARTER_QUICK_MENU_ID), Some(&tools_key));
    assert_eq!(saves(&s), saves_after_pick, "closing after gesture tab switch writes nothing");

    s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap();
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().columns[0][0], tools_panel);
    s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_none());

    s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap();
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().columns[0][0], Panel::Color);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::Palettes, top_left: None } }).unwrap();
    s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap();
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().columns[0][0], Panel::Color);
    s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap();
    assert!(s.state.customization.quick_menu.is_none());
    assert_eq!(s.state.settings.quick_menu_tabs.get(&STARTER_QUICK_MENU_ID), Some(&palettes_key));

    let mut fresh = ipad_session(PencilPreferredAction::ShowColorPalette, PencilPreferredAction::ShowToolPalette);
    let free = fresh.state.workspace.layout.free_area(fresh.quick_menu_viewport());
    let center = [free.x + free.width * 0.5, free.y + free.height * 0.5];
    fresh.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap();
    assert_eq!(fresh.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().origin, center);
    fresh.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

    let mut pen_hover = event(&fresh, 1, PenPhase::Hover, 0.);
    pen_hover.surface_position = layer_core::Point { x: 145., y: 215. };
    fresh.cursor_input(Some(pen_hover));
    fresh.cursor_input(None);
    fresh.dispatch(UiAction::OpenSettings { page: SettingsPage::Input }).unwrap();
    fresh.input(UiInput::Pointer {
        id: 1, phase: ContactPhase::Down, kind: PointerKind::Touch, button: PointerButton::Primary,
        position: [700., 600.], time_ns: 1,
    }).unwrap();
    fresh.dispatch(UiAction::CloseSettings).unwrap();
    fresh.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap();
    assert_eq!(fresh.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().origin, [145., 215.]);
    fresh.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();
    fresh.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: Some([410., 310.]) }).unwrap();
    assert_eq!(fresh.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().origin, [410., 310.]);

    let mut next_doc = session(Platform::Ios);
    next_doc.inherit_window_state(&fresh).unwrap();
    next_doc.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap();
    assert_eq!(next_doc.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().origin, center);
}

#[test]
fn apple_pencil_opener_removal_goes_to_nothing_and_undo_restores_it() {
    let mut s = ipad_session(PencilPreferredAction::SwitchEraser, PencilPreferredAction::ShowToolPalette);
    let opener = QuickMenuOpener::Gesture { trigger: PENCIL_SQUEEZE_TRIGGER.into() };
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener { menu: STARTER_QUICK_MENU_ID, opener: opener.clone(), replace: true },
    }).unwrap();
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::RemoveOpener { menu: STARTER_QUICK_MENU_ID, opener: opener.clone() },
    }).unwrap();
    assert_eq!(s.state.settings.gestures.get(PENCIL_SQUEEZE_TRIGGER).map(String::as_str), Some(""));
    let (_, sq) = pencil_rows(&mut s);
    assert_eq!((sq.action.as_str(), sq.detail.as_str()), ("Nothing", ""));
    assert!(!s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap().handled);
    assert!(s.state.customization.quick_menu.is_none());

    let notice_id = s.state.notice.as_ref().unwrap().id;
    s.dispatch(UiAction::Notice { id: notice_id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    let (_, sq) = pencil_rows(&mut s);
    assert_eq!((sq.action.as_str(), sq.detail.as_str()), ("Essentials", ""));
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap().handled);
    assert_eq!(s.state.customization.quick_menu.as_ref().unwrap().quick_menu.as_ref().unwrap().menu, STARTER_QUICK_MENU_ID);
}

#[test]
fn apple_pencil_and_finger_tap_shared_picker_lists_ipad_setting_nothing_menus_and_actions() {
    let mut s = ipad_session(PencilPreferredAction::SwitchEraser, PencilPreferredAction::ShowToolPalette);
    s.dispatch(UiAction::OpenSettings { page: SettingsPage::Input }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenActionPicker { trigger: PENCIL_SQUEEZE_TRIGGER.into() } }).unwrap();
    let picker = s.preferences().unwrap().shortcut_page.picker.unwrap();
    assert_eq!(
        picker.leading.iter().map(|a| (a.id.as_str(), a.label.as_str(), a.selected)).collect::<Vec<_>>(),
        [(PENCIL_IPAD_SETTING_ACTION, "iPad setting", true), ("", "Nothing", false)]
    );
    assert_eq!(picker.sections[0].title, "Quick Menus");
    assert_eq!(picker.sections[0].actions.iter().map(|a| a.label.as_str()).collect::<Vec<_>>(), ["Essentials", "Color", "Layers"]);

    s.dispatch(UiAction::Preferences { action: PreferenceAction::SearchActionPicker { query: "Layers".into() } }).unwrap();
    let filtered = s.preferences().unwrap().shortcut_page.picker.unwrap();
    assert!(filtered.leading.is_empty());
    assert_eq!(filtered.sections[0].title, "Quick Menus");
    assert_eq!(filtered.sections[0].actions.len(), 1);
    assert_eq!(filtered.sections[0].actions[0].label, "Layers");

    s.dispatch(UiAction::Preferences { action: PreferenceAction::ChooseAction { id: crate::quick_menu_action_id(LAYERS_QUICK_MENU_ID) } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenActionPicker { trigger: PENCIL_SQUEEZE_TRIGGER.into() } }).unwrap();
    let picked_menu = s.preferences().unwrap().shortcut_page.picker.unwrap();
    assert!(picked_menu.leading.iter().all(|a| !a.selected) && picked_menu.modified);
    assert!(picked_menu.sections[0].actions.iter().any(|a| a.id == crate::quick_menu_action_id(LAYERS_QUICK_MENU_ID) && a.selected));

    s.dispatch(UiAction::Preferences { action: PreferenceAction::ChooseAction { id: crate::quick_menu_action_id(STARTER_QUICK_MENU_ID) } }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_gesture(PENCIL_SQUEEZE_TRIGGER, Platform::Ios), Some(STARTER_QUICK_MENU_ID));
    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenActionPicker { trigger: PENCIL_SQUEEZE_TRIGGER.into() } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::ChooseAction { id: String::new() } }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_gesture(PENCIL_SQUEEZE_TRIGGER, Platform::Ios), None);
    assert_eq!(s.state.settings.gestures.get(PENCIL_SQUEEZE_TRIGGER).map(String::as_str), Some(""));

    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenActionPicker { trigger: PENCIL_SQUEEZE_TRIGGER.into() } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::ChooseAction { id: CommandId::Undo.shortcut_id() } }).unwrap();
    assert_eq!(s.state.settings.gestures.get(PENCIL_SQUEEZE_TRIGGER).map(String::as_str), Some("command.Undo"));

    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenActionPicker { trigger: PENCIL_SQUEEZE_TRIGGER.into() } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::ChooseAction { id: PENCIL_IPAD_SETTING_ACTION.into() } }).unwrap();
    assert!(!s.state.settings.gestures.contains_key(PENCIL_SQUEEZE_TRIGGER));

    s.dispatch(UiAction::Preferences { action: PreferenceAction::Page { page: SettingsPage::Touch } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::OpenActionPicker { trigger: "touch.tap.2".into() } }).unwrap();
    let tap_picker = s.preferences().unwrap().shortcut_page.picker.unwrap();
    assert_eq!(tap_picker.leading.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), [""]);
    assert_eq!(tap_picker.sections[0].title, "Quick Menus");
    s.dispatch(UiAction::Preferences { action: PreferenceAction::ChooseAction { id: crate::quick_menu_action_id(LAYERS_QUICK_MENU_ID) } }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_gesture("touch.tap.2", Platform::Ios), Some(LAYERS_QUICK_MENU_ID));
    s.dispatch(UiAction::Preferences { action: PreferenceAction::ResetTrigger { trigger: "touch.tap.2".into() } }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_gesture("touch.tap.2", Platform::Ios), None);
    assert_eq!(s.state.settings.gesture_binding("touch.tap.2"), CommandId::Undo.shortcut_id());

    let mut desktop = session(Platform::Gtk);
    desktop.dispatch(UiAction::OpenSettings { page: SettingsPage::Input }).unwrap();
    desktop.dispatch(UiAction::Preferences { action: PreferenceAction::OpenPenButtonPicker { trigger: "pen.button.primary".into(), category: None } }).unwrap();
    let pen_picker = desktop.preferences().unwrap().shortcut_page.picker.unwrap();
    assert_eq!(pen_picker.leading.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), [""]);
    assert!(pen_picker.sections.iter().all(|sec| sec.title != "Quick Menus"));
}

#[test]
fn apple_pencil_capture_on_opener_page_leaves_drawing_alone_and_uses_ipad_layout() {
    let mut s = ipad_session(PencilPreferredAction::SwitchEraser, PencilPreferredAction::ShowToolPalette);
    s.state.settings.gestures.insert(PENCIL_DOUBLE_TAP_TRIGGER.into(), CommandId::Undo.shortcut_id());
    s.pen(event(&s, 1, PenPhase::Down, 1.));
    s.pen(event(&s, 2, PenPhase::Up, 1.));
    s.frame(3, 3).unwrap();
    assert!(s.command(CommandId::Undo).enabled);

    s.dispatch(UiAction::OpenSettings { page: SettingsPage::QuickMenus }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None } }).unwrap();
    let opener_page = s.preferences().unwrap().quick_menus.opener_page.unwrap();
    assert_eq!(opener_page.title, "Add Shortcut");
    assert!(!opener_page.has_pen_buttons);
    assert_eq!(opener_page.pencil_gestures.len(), 2);
    assert_eq!((opener_page.pencil_gestures[0].label.as_str(), opener_page.pencil_gestures[0].detail.as_str()), ("Double-tap", "Now used for Undo"));
    assert_eq!((opener_page.pencil_gestures[1].label.as_str(), opener_page.pencil_gestures[1].detail.as_str()), ("Squeeze", ""));

    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    assert!(s.command(CommandId::Undo).enabled, "capture on opener page leaves the drawing alone");
    let conflict = s.preferences().unwrap().quick_menus.opener_page.unwrap().conflict.unwrap();
    assert_eq!(conflict.label, "Pencil double-tap");
    assert_eq!(conflict.detail, "Now used for Undo");
    let confirm = s.preferences().unwrap().capture.unwrap().confirm_action();
    s.dispatch(UiAction::Preferences { action: confirm }).unwrap();
    assert_eq!(s.state.settings.quick_menu_for_gesture(PENCIL_DOUBLE_TAP_TRIGGER, Platform::Ios), Some(STARTER_QUICK_MENU_ID));
    let detail = s.preferences().unwrap().quick_menus.detail.unwrap();
    assert!(detail.openers.iter().any(|o| o.label == "Pencil double-tap"));
}

#[test]
fn apple_pencil_during_stroke_defers_actions_and_blocks_menus_and_overlays() {
    let mut s = ipad_session(PencilPreferredAction::SwitchEraser, PencilPreferredAction::ShowToolPalette);
    let pen = s.state.brush.preset;
    let layers_before = s.state.layers.len();
    s.state.settings.gestures.insert(PENCIL_DOUBLE_TAP_TRIGGER.into(), "layer.duplicate".into());

    s.pen(event(&s, 1, PenPhase::Down, 1.));
    s.pen(event(&s, 2, PenPhase::Move, 1.));
    assert!(!s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap().handled);
    assert!(s.state.customization.quick_menu.is_none(), "quick menu does not open during a stroke");
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    assert_eq!(s.state.layers.len(), layers_before, "layer command waits for the stroke to finish");
    s.pen(event(&s, 3, PenPhase::Up, 1.));
    s.frame(4, 4).unwrap();
    assert_eq!(s.state.layers.len(), layers_before + 1, "deferred layer command runs after the stroke");

    s.state.settings.gestures.remove(PENCIL_DOUBLE_TAP_TRIGGER);
    s.pen(event(&s, 5, PenPhase::Down, 1.));
    s.pen(event(&s, 6, PenPhase::Move, 1.));
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    assert!(painting_with(&s, pen), "eraser switch waits during the stroke");
    s.pen(event(&s, 7, PenPhase::Up, 1.));
    s.frame(8, 8).unwrap();
    assert!(s.command(CommandId::Eraser).selected, "eraser switch runs after the stroke");

    s.state.settings.gestures.insert(PENCIL_DOUBLE_TAP_TRIGGER.into(), CommandId::Undo.shortcut_id());
    s.pen(event(&s, 9, PenPhase::Down, 1.));
    s.pen(event(&s, 10, PenPhase::Up, 1.));
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    s.frame(11, 11).unwrap();
    assert!(s.command(CommandId::Redo).enabled, "queued undo runs once the committing stroke finishes");

    s.state.settings.gestures.insert(PENCIL_DOUBLE_TAP_TRIGGER.into(), CommandId::AddLayer.shortcut_id());
    let add_layer = UiAction::Invoke { command: CommandId::AddLayer };
    s.pen(event(&s, 12, PenPhase::Down, 1.));
    s.pen(event(&s, 13, PenPhase::Up, 1.));
    assert!(!s.command(CommandId::AddLayer).enabled && s.defers(&add_layer));
    let before_add = s.state.layers.len();
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    assert_eq!(s.state.layers.len(), before_add, "disabled-while-committing command waits for stroke");
    s.frame(14, 14).unwrap();
    assert_eq!(s.state.layers.len(), before_add + 1, "disabled-while-committing command runs after stroke");

    invoke(&mut s, CommandId::SearchCommands);
    assert!(s.state.command_search.is_some());
    assert!(!s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap().handled);
    s.state.command_search = None;
    s.interaction.facts.popup_open = true;
    assert!(!s.input(UiInput::PencilGesture { gesture: PencilGesture::Squeeze, position: None }).unwrap().handled);
}

#[test]
fn finger_drawing_three_finger_tap_opens_quick_menu() {
    let mut s = session(Platform::Ios);
    s.state.settings.finger_drawing = FingerDrawing::On;
    s.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::AddOpener {
            menu: STARTER_QUICK_MENU_ID,
            opener: QuickMenuOpener::Gesture { trigger: "touch.tap.3".into() },
            replace: true,
        },
    })
    .unwrap();
    let deliver = |s: &mut UiSession<Recorder>, id: u64, phase: ContactPhase, pos: [f32; 2], ms: u64| {
        let time_ns = 1_000_000_000 + ms * 1_000_000;
        let reply = s.input(pointer_input(id, phase, PointerKind::Touch, PointerButton::Primary, pos, time_ns)).unwrap();
        let pen_phase = match phase {
            ContactPhase::Down => PenPhase::Down,
            ContactPhase::Move => PenPhase::Move,
            ContactPhase::Up => PenPhase::Up,
            ContactPhase::Cancel => PenPhase::Cancel,
        };
        if reply.paint || reply.cancel_paint {
            s.pen(PenEvent {
                device_id: 1000 + id,
                sequence: ms,
                timestamp_ns: time_ns,
                surface_position: layer_core::Point { x: pos[0], y: pos[1] },
                tool: layer_engine::ToolKind::Finger,
                phase: if reply.cancel_paint { PenPhase::Cancel } else { pen_phase },
                ..event(s, ms, pen_phase, 1.)
            });
        }
        reply
    };
    let mut started_provisional = false;
    for id in 0..3 {
        let r = deliver(&mut s, 10 + id, ContactPhase::Down, [300. + 80. * id as f32, 400.], 100 + id * 20);
        started_provisional |= r.paint;
    }
    assert!(started_provisional, "first finger starts a provisional stroke");
    for id in 0..3 {
        deliver(&mut s, 10 + id, ContactPhase::Move, [302. + 80. * id as f32, 401.], 160);
    }
    for id in 0..3 {
        deliver(&mut s, 10 + id, ContactPhase::Up, [302. + 80. * id as f32, 401.], 220 + id * 10);
    }
    assert_eq!(
        s.state.customization.quick_menu.as_ref().and_then(|d| d.quick_menu.as_ref()).map(|q| q.menu),
        Some(STARTER_QUICK_MENU_ID)
    );
    s.frame(1_300_000_000, 1_300_000_000).unwrap();
    assert_eq!(s.engine.undo_len(), 0, "provisional finger stroke was cancelled");
}

#[test]
fn apple_pencil_leaves_a_drawing_behind_the_gallery_alone() {
    let mut s = ipad_session(PencilPreferredAction::SwitchEraser, PencilPreferredAction::ShowToolPalette);
    s.state.settings.gestures.insert(PENCIL_DOUBLE_TAP_TRIGGER.into(), CommandId::Undo.shortcut_id());
    s.pen(event(&s, 1, PenPhase::Down, 1.));
    s.pen(event(&s, 2, PenPhase::Up, 1.));
    s.frame(3, 3).unwrap();
    s.set_gallery_shown(true);
    for gesture in [PencilGesture::DoubleTap, PencilGesture::Squeeze] {
        assert!(!s.input(UiInput::PencilGesture { gesture, position: None }).unwrap().handled);
    }
    assert!(s.command(CommandId::Undo).enabled);
    s.set_gallery_shown(false);
    assert!(s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled);
    assert!(!s.command(CommandId::Undo).enabled);
}

#[test]
fn resetting_all_shortcuts_returns_apple_pencil_to_the_ipad_setting() {
    let mut s = ipad_session(PencilPreferredAction::SwitchEraser, PencilPreferredAction::ShowToolPalette);
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::CreateMenu { tab: QuickMenuNewTab::Panel { panel: Panel::Layers } } }).unwrap();
    let menu = s.state.settings.effective_quick_menus().last().unwrap().id;
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::DeleteMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
    let opener = QuickMenuOpener::Gesture { trigger: PENCIL_SQUEEZE_TRIGGER.into() };
    s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::AddOpener { menu, opener: opener.clone(), replace: true } }).unwrap();
    s.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts }).unwrap();
    s.dispatch(UiAction::Preferences { action: PreferenceAction::ResetAllShortcuts }).unwrap();
    s.dispatch(UiAction::CloseSettings).unwrap();
    let menus = s.state.settings.effective_quick_menus().into_owned();
    assert!(menus.iter().all(|m| !s.state.settings.quick_menu_openers(m, Platform::Ios).contains(&opener)));
    assert_eq!(pencil_rows(&mut s).1.detail, "iPad setting");
}

#[test]
fn apple_pencil_absent_without_fact_and_settings_round_trip_every_platform() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        s.dispatch(UiAction::OpenSettings { page: SettingsPage::Input }).unwrap();
        let view = s.preferences().unwrap();
        let input = view.pages.iter().find(|p| p.id == SettingsPage::Input).unwrap();
        assert!(input.groups.iter().all(|g| g.title != "Apple Pencil"), "{platform:?}");
        assert!(view.shortcut_page.triggers.iter().all(|t| t.id != PENCIL_DOUBLE_TAP_TRIGGER && t.id != PENCIL_SQUEEZE_TRIGGER), "{platform:?}");
        s.dispatch(UiAction::Preferences { action: PreferenceAction::Page { page: SettingsPage::QuickMenus } }).unwrap();
        s.dispatch(UiAction::Preferences { action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
        s.dispatch(UiAction::Preferences { action: PreferenceAction::BeginQuickMenuOpener { menu: STARTER_QUICK_MENU_ID, replace: None } }).unwrap();
        assert!(s.preferences().unwrap().quick_menus.opener_page.unwrap().pencil_gestures.is_empty(), "{platform:?}");
        s.dispatch(UiAction::CloseSettings).unwrap();
        assert!(!s.input(UiInput::PencilGesture { gesture: PencilGesture::DoubleTap, position: None }).unwrap().handled, "{platform:?}");
    }

    let english = Localizer::shared(UiLanguage::English);
    let mut settings = Settings::default();
    settings.gestures.insert(PENCIL_DOUBLE_TAP_TRIGGER.into(), CommandId::Undo.shortcut_id());
    settings.gestures.insert(PENCIL_SQUEEZE_TRIGGER.into(), String::new());
    settings.add_quick_menu_opener(
        STARTER_QUICK_MENU_ID,
        QuickMenuOpener::Gesture { trigger: PENCIL_SQUEEZE_TRIGGER.into() },
        true,
        Platform::Ios,
        None,
        &english,
    ).unwrap();
    let json = serde_json::to_string(&settings).unwrap();
    let keymap = crate::keymaps::export(&settings);
    for platform in Platform::ALL {
        let preview = crate::keymaps::import_typed(&Settings::default(), &keymap, platform, &english).unwrap().preview;
        assert_eq!(preview.body.contains("Pencil"), platform.apple_pencil(), "{platform:?}: {}", preview.body);
        let restored = Settings::restore_for(platform, &json, &english);
        assert_eq!(restored.gestures.get(PENCIL_DOUBLE_TAP_TRIGGER).map(String::as_str), Some("command.Undo"), "{platform:?}");
        assert_eq!(restored.gestures.get(PENCIL_SQUEEZE_TRIGGER).map(String::as_str), Some(""), "{platform:?}");
        assert_eq!(
            restored.quick_menu_for_gesture(PENCIL_SQUEEZE_TRIGGER, platform),
            platform.apple_pencil().then_some(STARTER_QUICK_MENU_ID),
            "{platform:?}"
        );
        let mut s = session(platform);
        s.dispatch(UiAction::RestoreSettings { settings: Box::new(restored) }).unwrap();
        s.dispatch(UiAction::OpenSettings { page: SettingsPage::QuickMenus }).unwrap();
        s.dispatch(UiAction::Preferences { action: PreferenceAction::EditQuickMenu { menu: STARTER_QUICK_MENU_ID } }).unwrap();
        let page = s.preferences().unwrap().quick_menus;
        assert!(page.detail.unwrap().openers.iter().all(|o| !o.opener.is_pencil()), "{platform:?}");
        assert!(page.menus.iter().flat_map(|row| &row.openers).all(|label| !label.contains("Pencil")), "{platform:?}");
    }

    for bad in [
        r#"{"gestures":{"pencil.double_tap":"unknown.action"}}"#,
        r#"{"gestures":{"pencil.squeeze":"hold.eyedropper"}}"#,
        r#"{"gestures":{"pencil.squeeze":42}}"#,
    ] {
        let restored = Settings::restore(bad);
        assert!(!restored.gestures.contains_key(PENCIL_DOUBLE_TAP_TRIGGER) && !restored.gestures.contains_key(PENCIL_SQUEEZE_TRIGGER), "{bad}");
    }
}

#[test]
fn keep_view_cancel_on_canvas_pinch_keeps_view_and_stops_surviving_finger_from_panning_or_undoing() {
    let vp = [1000.0, 1000.0];
    let touch = |s: &mut UiSession<Recorder>, id, phase, pos, ms: u64, reason| {
        s.canvas_touch(id, phase, pos, vp, false, 1_000_000_000 + ms * 1_000_000, reason).unwrap()
    };
    let mut s = painted_session();
    s.state.settings.finger_drawing = FingerDrawing::Off;
    let cp0 = s.engine.checkpoint();
    let cam0 = s.state.camera.clone();
    touch(&mut s, 1, ContactPhase::Down, [350., 400.], 10, TouchCancelReason::Rollback);
    touch(&mut s, 2, ContactPhase::Down, [550., 400.], 15, TouchCancelReason::Rollback);
    touch(&mut s, 1, ContactPhase::Move, [300., 360.], 30, TouchCancelReason::Rollback);
    touch(&mut s, 2, ContactPhase::Move, [620., 450.], 35, TouchCancelReason::Rollback);
    let moved = s.state.camera.clone();
    assert_ne!(moved.view(), cam0.view());
    touch(&mut s, 1, ContactPhase::Cancel, [300., 360.], 40, TouchCancelReason::KeepView);
    touch(&mut s, 2, ContactPhase::Move, [720., 550.], 50, TouchCancelReason::Rollback);
    assert_eq!(s.state.camera.view(), moved.view(), "surviving finger does not pan after KeepView cancel");
    touch(&mut s, 2, ContactPhase::Cancel, [720., 550.], 60, TouchCancelReason::KeepView);
    assert_eq!(s.state.camera.view(), moved.view(), "canvas stays at last position after both pointers cancel");
    assert_eq!(s.engine.checkpoint(), cp0, "no undo gesture fires from a canceled pair");
    assert!(!s.animating_view(), "no quick-pinch or momentum animation starts from a canceled pair");
}
