#[test]
fn transform_rotation_snap_table_across_objects_pointers_angles_and_views() {
    use layer_core::authored::{
        Affine64,
        text::{StepEntry, StepList, StepOp, TextRange, TextState},
        vector::{Fill, ItemId, LiveShape, Paint, PaintEntry, PathItem, ShapeKind, Style},
    };
    use crate::session::transform_frame::{FrameHandle, about};

    #[derive(Clone, Copy, Debug)]
    enum ObjKind { Text, BentText, Image, Shape, PlainPath, TwoTexts, Letter, Transform }
    #[derive(Clone, Copy, Debug)]
    enum ViewKind { Upright, Turned30, Mirrored }

    let norm_diff = |a: f64, b: f64| (a - b + 180.0).rem_euclid(360.0) - 180.0;
    let logical_to_doc = |s: &UiSession<Recorder>, pt: [f32; 2]| s.pointer64(pt.map(|v| v * s.surface_scale()));
    let set_view = |s: &mut UiSession<Recorder>, view: ViewKind| {
        let mut cam = s.state.camera.clone();
        cam.zoom = 1.0;
        cam.rotation = if matches!(view, ViewKind::Turned30) { 30.0_f32.to_radians() } else { 0.0 };
        cam.flipped = [matches!(view, ViewKind::Mirrored), false];
        cam.revision += 1;
        s.state.camera = cam;
    };
    let send_step = |s: &mut UiSession<Recorder>, kind: PointerKind, id: u64, phase: ContactPhase, doc_pt: [f64; 2], ms: u64, seq: u64| {
        let sp = surface_at(s, doc_pt);
        let pos = [sp.x, sp.y];
        let t = 1_000_000_000 + ms * 1_000_000;
        if kind == PointerKind::Touch {
            finger_sample(s, id, phase, pos, ms);
            s.frame(t + 2_000_000, t + 2_000_000).unwrap();
        } else {
            let tool = if kind == PointerKind::Pen { ToolKind::Pen } else { ToolKind::Mouse };
            let reply = s.input(pointer_input(id, phase, kind, PointerButton::Primary, pos, t)).unwrap();
            if reply.paint {
                s.pen(PenEvent {
                    device_id: id, sequence: seq, timestamp_ns: t,
                    surface_position: Point { x: pos[0], y: pos[1] }, tool, phase: pen_phase(phase),
                    ..event(s, seq, pen_phase(phase), 1.)
                });
            }
            s.frame(t + 2_000_000, t + 2_000_000).unwrap();
        }
    };
    let make_base = || {
        let mut s = session(Platform::Gtk);
        s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        s.install_text_layout(&(Arc::new(Typesetter::new(FONTS.clone())) as Arc<dyn TextLayout>));
        s.state.settings.finger_drawing = FingerDrawing::Object;
        s
    };
    let text_angle_of = |text: &layer_core::authored::text::TextItem| -> f64 {
        let mut steps = Affine64::default();
        for entry in text.steps.iter().flat_map(|l| l.entries.iter()) {
            if let StepEntry::Map { op, .. } = entry && let StepOp::Affine(m) = op.as_ref() { steps = m.compose(steps); }
        }
        let m = text.placement.compose(steps);
        m.0[1].atan2(m.0[0]).to_degrees()
    };
    let rot_about = |c: [f64; 2], deg: f64| {
        let (s, cs) = deg.to_radians().sin_cos();
        about(c, [cs, s, -s, cs])
    };
    let make_text = |s: &mut UiSession<Recorder>, words: &str, deg: f64, bent: bool, shift_y: f64| -> (OccurrenceHandle, ItemId) {
        start_text(s);
        text(s, TextAction::Look { look: TextLook::Size(36.) });
        write(s, words);
        text(s, TextAction::Done);
        let layer = s.engine.document().working.occurrence.unwrap();
        let obj = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let tid = obj.texts().map(|t| t.id).max().unwrap();
        let b = obj.item_bounds(tid).unwrap();
        let c = [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5];
        let mut next = obj.transform_items(&[tid].into(), Affine64([1., 0., 0., 1., 600. - c[0], 450. + shift_y - c[1]]), true).unwrap();
        if bent {
            next = next.bend_text(tid, Some((1, false, 0.3))).unwrap();
            let ti = next.text_item(tid).unwrap();
            let mut entries = ti.steps.as_ref().unwrap().entries.to_vec();
            let (s1, c1) = (deg * 0.5).to_radians().sin_cos();
            entries.push(StepEntry::Map { op: Arc::new(StepOp::Affine(Affine64([c1, s1, -s1, c1, 0., 0.]))), unknown: None });
            next = next.set_item_steps(tid, Some(Arc::new(StepList::new(entries)))).unwrap();
            let b2 = next.item_bounds(tid).unwrap();
            let c2 = [(b2[0] + b2[2]) * 0.5, (b2[1] + b2[3]) * 0.5];
            next = next.transform_items(&[tid].into(), rot_about(c2, deg * 0.5), true).unwrap();
        } else if deg != 0.0 {
            let b2 = next.item_bounds(tid).unwrap();
            let c2 = [(b2[0] + b2[2]) * 0.5, (b2[1] + b2[3]) * 0.5];
            next = next.transform_items(&[tid].into(), rot_about(c2, deg), true).unwrap();
        }
        let edit = s.engine.document().vector_object_edit(layer, next).unwrap();
        s.layer_edit(edit).unwrap();
        s.frame(1, 1).unwrap();
        (layer, tid)
    };
    let set_transform_angle = |s: &mut UiSession<Recorder>, deg: f64| {
        s.dispatch(UiAction::SetToolSetting { id: "transform_angle".into(), value: deg.to_radians() as f32 }).unwrap();
        s.frame(2, 2).unwrap();
    };
    let get_transform_angle = |s: &UiSession<Recorder>| -> f64 {
        f64::from(s.transform_controls().into_iter().find(|c| c.id == "transform_angle").unwrap().value).to_degrees()
    };

    for obj_kind in [ObjKind::Text, ObjKind::BentText, ObjKind::Image, ObjKind::Shape, ObjKind::PlainPath, ObjKind::TwoTexts, ObjKind::Letter, ObjKind::Transform] {
        let has_own_angle = !matches!(obj_kind, ObjKind::TwoTexts | ObjKind::PlainPath);
        for start_deg in [0.0_f64, 2.0, 7.0, 44.0] {
            let mut s = make_base();
            let mut v_layer = None;
            let mut v_ids: Vec<ItemId> = Vec::new();
            let mut img_handle = None;
            let mut img_layer = None;
            match obj_kind {
                ObjKind::Text => {
                    let (l, id) = make_text(&mut s, "Hi", start_deg, false, 0.);
                    v_layer = Some(l); v_ids.push(id);
                }
                ObjKind::BentText => {
                    let (l, id) = make_text(&mut s, "Hi", start_deg, true, 0.);
                    v_layer = Some(l); v_ids.push(id);
                }
                ObjKind::TwoTexts => {
                    let (l, id1) = make_text(&mut s, "A", start_deg, false, -12.);
                    let obj = s.engine.document().scene().vector_layer(l).unwrap().clone();
                    let (copies, copied) = obj.copy_items_into_parent(&[id1].into(), &obj, None, None).unwrap();
                    let id2 = *copies.iter().next().unwrap();
                    let moved = copied.transform_items(&[id2].into(), Affine64([1., 0., 0., 1., 0., 24.]), true).unwrap();
                    let edit = s.engine.document().vector_object_edit(l, moved).unwrap();
                    s.layer_edit(edit).unwrap();
                    s.frame(2, 2).unwrap();
                    assert_ne!(id1, id2);
                    v_layer = Some(l); v_ids.extend([id1, id2]);
                }
                ObjKind::Shape | ObjKind::PlainPath => {
                    invoke(&mut s, CommandId::NewVectorLayer);
                    let l = s.engine.document().working.occurrence.unwrap();
                    let live = LiveShape { kind: ShapeKind::Rectangle { radii: [0.; 4] }, center: [600., 450.], size: [76., 40.], rotation: start_deg.to_radians() };
                    let geom = live.geometry().unwrap();
                    let fill = Fill { paint: Paint::color(layer_core::color::RgbColor::BLACK), unknown: None };
                    let mut path = PathItem::new(ItemId(50), Arc::new(geom), Arc::new(Style::new(vec![PaintEntry::Fill(fill)])));
                    if matches!(obj_kind, ObjKind::Shape) { path.shape = Some(Arc::new(live)); }
                    put_paths(&mut s, l, vec![path]);
                    v_layer = Some(l); v_ids.push(ItemId(50));
                }
                ObjKind::Image => {
                    let (sn, cs) = start_deg.to_radians().sin_cos();
                    let mut img = layer_core::ImageObject::new(layer_core::authored::Image::new(rgba8_source([90, 44], |_, _| [80, 120, 200, 255])));
                    img.affine = Affine64([cs, sn, -sn, cs, 555., 428.]);
                    let (l, edit) = s.engine.document().create_object_layer_edit("Pic", img, None, 0).unwrap();
                    s.engine.apply_edit(edit).unwrap();
                    img_handle = s.engine.document().scene().object_handle(l);
                    img_layer = Some(l);
                }
                ObjKind::Letter => {
                    let (l, id) = make_text(&mut s, "A B", 0.0, false, 0.);
                    invoke(&mut s, CommandId::Move);
                    s.select_vector_items(l, [id].into()).unwrap();
                    invoke(&mut s, CommandId::AdjustLetters);
                    let pick_pt = {
                        let ed = s.editable_text_with_transforms(l, id).unwrap();
                        let geom = super::text_letters::build_letter_geometry(&ed.story, &ed.result);
                        let q = geom.units[0].treated_quads[0];
                        ed.plane.map([(q[0][0] + q[2][0]) * 0.5, (q[0][1] + q[2][1]) * 0.5]).unwrap()
                    };
                    send_step(&mut s, PointerKind::Mouse, 2, ContactPhase::Down, pick_pt, 5, 1);
                    send_step(&mut s, PointerKind::Mouse, 2, ContactPhase::Up, pick_pt, 15, 2);
                    assert_eq!(s.letters.picked(), Some(TextRange::new(0, 1)));
                    if start_deg != 0.0 {
                        s.dispatch(UiAction::Effect {
                            action: EffectAction::Set { layer: occurrence_token(l), key: "text_letter_rotation".into(), value: layer_core::EffectValue::Number(start_deg as f32) },
                        }).unwrap();
                        lay_out(&mut s);
                    }
                    v_layer = Some(l); v_ids.push(id);
                }
                ObjKind::Transform => {
                    let area = rectangle([555., 428., 645., 472.]);
                    s.fill_selection(area.clone()).unwrap();
                    s.layer_edit({ let mut working = s.engine.document().working.clone(); working.selection = Some(area); layer_core::Edit::Working(working) }).unwrap();
                    s.frame(1, 1).unwrap();
                    invoke(&mut s, CommandId::ScaleRotate);
                    s.frame(2, 2).unwrap();
                    set_transform_angle(&mut s, start_deg);
                }
            }

            let read_angle = |s: &UiSession<Recorder>, preview: bool| -> f64 {
                match obj_kind {
                    ObjKind::Text | ObjKind::BentText | ObjKind::TwoTexts => {
                        let obj = s.engine.document().scene().vector_layer(v_layer.unwrap()).unwrap();
                        let base = text_angle_of(obj.text_item(v_ids[0]).unwrap());
                        if preview && let Some(m) = s.engine.backend().vector_motion.as_ref() {
                            return base + m.transform.0[1].atan2(m.transform.0[0]).to_degrees();
                        }
                        base
                    }
                    ObjKind::Shape => {
                        let obj = s.engine.document().scene().vector_layer(v_layer.unwrap()).unwrap();
                        let base = obj.path_item(v_ids[0]).unwrap().shape.as_deref().unwrap().rotation.to_degrees();
                        if preview && let Some(m) = s.engine.backend().vector_motion.as_ref() {
                            return base + m.transform.0[1].atan2(m.transform.0[0]).to_degrees();
                        }
                        base
                    }
                    ObjKind::PlainPath => {
                        let obj = s.engine.document().scene().vector_layer(v_layer.unwrap()).unwrap();
                        let path = obj.path_item(v_ids[0]).unwrap();
                        let subs = path.geometry.subpaths();
                        let p0 = subs[0].anchor(0).point();
                        let p1 = subs[0].anchor(1).point();
                        let base = (p1[1] - p0[1]).atan2(p1[0] - p0[0]).to_degrees();
                        if preview && let Some(m) = s.engine.backend().vector_motion.as_ref() {
                            return base + m.transform.0[1].atan2(m.transform.0[0]).to_degrees();
                        }
                        base
                    }
                    ObjKind::Image => {
                        if preview {
                            let pts = s.object_handle_points();
                            let tl = logical_to_doc(s, pts[0]);
                            let tr = logical_to_doc(s, pts[2]);
                            (tr[1] - tl[1]).atan2(tr[0] - tl[0]).to_degrees()
                        } else {
                            let a = s.engine.document().scene().object(img_handle.unwrap()).unwrap().affine;
                            a.0[1].atan2(a.0[0]).to_degrees()
                        }
                    }
                    ObjKind::Letter => {
                        let obj = s.engine.document().scene().vector_layer(v_layer.unwrap()).unwrap();
                        let story = match obj.text_item(v_ids[0]).unwrap().state() { TextState::Editable { story, .. } => story, _ => unreachable!() };
                        story.treatment_at(TextRange::new(0, 1)).and_then(|t| t.transform).map_or(0.0, |t| t.turn.to_degrees())
                    }
                    ObjKind::Transform => get_transform_angle(s),
                }
            };

            let (own_start, turn_deg, caught_own, shift_turn_deg, shift_own) = if has_own_angle {
                match start_deg as i32 {
                    0 => (0.0, 2.0, 0.0, 10.0, 15.0),
                    2 => (2.0, -4.0, 0.0, 10.0, 15.0),
                    7 => (7.0, 36.0, 45.0, 10.0, 15.0),
                    44 => (44.0, 3.0, 45.0, 2.0, 45.0),
                    _ => unreachable!(),
                }
            } else {
                (0.0, 2.0, 0.0, 10.0, 15.0)
            };
            let free_delta = turn_deg;
            let caught_delta = caught_own - own_start;
            let mid_delta = free_delta + 0.5 * (caught_delta - free_delta);
            let shift_delta = shift_own - own_start;

            let mut ms = 100u64;
            for view in [ViewKind::Upright, ViewKind::Turned30, ViewKind::Mirrored] {
                set_view(&mut s, view);
                for kind in [PointerKind::Touch, PointerKind::Pen, PointerKind::Mouse] {
                    match obj_kind {
                        ObjKind::Text | ObjKind::BentText | ObjKind::Shape | ObjKind::PlainPath => {
                            let l = v_layer.unwrap();
                            s.dispatch(UiAction::SelectLayer { id: occurrence_token(l) }).unwrap();
                            invoke(&mut s, CommandId::Move);
                            s.select_vector_items(l, v_ids.iter().copied().collect()).unwrap();
                            if kind == PointerKind::Touch {
                                s.state.settings.finger_drawing = FingerDrawing::Object;
                                invoke(&mut s, CommandId::Brush);
                                let b = s.engine.document().scene().vector_layer(l).unwrap().item_bounds(v_ids[0]).unwrap();
                                let sp = surface_at(&s, [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5]);
                                finger_tap(&mut s, 10, [sp.x, sp.y], ms);
                                ms += 100;
                                assert!(s.finger_object_held(), "{obj_kind:?}/{start_deg}/{view:?}: finger hold");
                            }
                        }
                        ObjKind::TwoTexts => {
                            let l = v_layer.unwrap();
                            s.state.settings.finger_drawing = FingerDrawing::On;
                            s.dispatch(UiAction::SelectLayer { id: occurrence_token(l) }).unwrap();
                            invoke(&mut s, CommandId::Move);
                            s.select_vector_items(l, v_ids.iter().copied().collect()).unwrap();
                        }
                        ObjKind::Image => {
                            let l = img_layer.unwrap();
                            if kind == PointerKind::Touch {
                                s.state.settings.finger_drawing = FingerDrawing::Object;
                                invoke(&mut s, CommandId::Brush);
                                let a = s.engine.document().scene().object(img_handle.unwrap()).unwrap().affine;
                                let sp = surface_at(&s, a.map([45., 22.]));
                                finger_tap(&mut s, 11, [sp.x, sp.y], ms);
                                ms += 100;
                                assert!(s.finger_object_held(), "Image/{start_deg}/{view:?}: finger hold");
                            } else {
                                s.dispatch(UiAction::SelectLayer { id: occurrence_token(l) }).unwrap();
                                invoke(&mut s, CommandId::Move);
                            }
                        }
                        ObjKind::Letter => { s.state.settings.finger_drawing = FingerDrawing::On; }
                        ObjKind::Transform => {
                            s.state.settings.finger_drawing = FingerDrawing::On;
                            set_transform_angle(&mut s, start_deg);
                        }
                    }

                    let (pivot, press) = match obj_kind {
                        ObjKind::Text | ObjKind::BentText | ObjKind::Shape | ObjKind::PlainPath | ObjKind::TwoTexts => {
                            let f = s.vector_frame().unwrap();
                            let rot = f.handles(f64::from(s.ruler_reach())).into_iter().find(|(h, _)| *h == FrameHandle::Rotate).unwrap().1;
                            (f.pivot, rot)
                        }
                        ObjKind::Image => {
                            let pts = s.object_handle_points();
                            (logical_to_doc(&s, pts[9]), logical_to_doc(&s, pts[8]))
                        }
                        ObjKind::Letter => {
                            let ed = s.editable_text_with_transforms(v_layer.unwrap(), v_ids[0]).unwrap();
                            let geom = super::text_letters::build_letter_geometry(&ed.story, &ed.result);
                            let info = super::text_letters::compute_picked_frame(&ed.story, &geom, TextRange::new(0, 1), &ed.plane).unwrap();
                            let rot = info.frame.handles(f64::from(s.ruler_reach())).into_iter().find(|(h, _)| *h == FrameHandle::Rotate).unwrap().1;
                            (info.frame.pivot, rot)
                        }
                        ObjKind::Transform => {
                            let pts = s.transform_handle_points();
                            (logical_to_doc(&s, pts[9]), logical_to_doc(&s, pts[8]))
                        }
                    };
                    let unit = f64::from(s.ruler_unit());
                    let r0 = (press[0] - pivot[0]).hypot(press[1] - pivot[1]);
                    let a0 = (press[1] - pivot[1]).atan2(press[0] - pivot[0]);
                    assert!(r0 / unit <= 76.0, "{obj_kind:?}/{start_deg}: R={} px > 76", r0 / unit);
                    let pt = |deg: f64, radius: f64| {
                        let (sn, cs) = (a0 + deg.to_radians()).sin_cos();
                        [pivot[0] + radius * cs, pivot[1] + radius * sn]
                    };

                    let base_angle = read_angle(&s, false);
                    let id = 200 + ms;
                    send_step(&mut s, kind, id, ContactPhase::Down, press, ms, 1);
                    ms += 20;
                    send_step(&mut s, kind, id, ContactPhase::Move, pt(0.0, r0 + 10.0 * unit), ms, 2);
                    if matches!(obj_kind, ObjKind::Letter) { lay_out(&mut s); }
                    assert!(norm_diff(read_angle(&s, true), base_angle).abs() < 0.05, "{obj_kind:?}/{start_deg}/{view:?}/{kind:?}: at press nothing moves");
                    for (tag, rad, want_delta) in [
                        ("inside", r0 * 0.5, caught_delta),
                        ("circle", r0, caught_delta),
                        ("out40", r0 + 40.0 * unit, caught_delta),
                        ("out80", r0 + 80.0 * unit, mid_delta),
                        ("out120", r0 + 120.0 * unit, free_delta),
                        ("back80", r0 + 80.0 * unit, mid_delta),
                    ] {
                        ms += 20;
                        send_step(&mut s, kind, id, ContactPhase::Move, pt(turn_deg, rad), ms, 3);
                        if matches!(obj_kind, ObjKind::Letter) { lay_out(&mut s); }
                        let got = read_angle(&s, true);
                        assert!(norm_diff(got, base_angle + want_delta).abs() < 0.15, "{obj_kind:?}/{start_deg}/{view:?}/{kind:?}/{tag}: got {got:.3}, want {:.3}", base_angle + want_delta);
                    }
                    let preview_end = read_angle(&s, true);
                    ms += 20;
                    send_step(&mut s, kind, id, ContactPhase::Up, pt(turn_deg, r0 + 80.0 * unit), ms, 4);
                    if matches!(obj_kind, ObjKind::Letter) { lay_out(&mut s); }
                    let committed = read_angle(&s, false);
                    assert!(norm_diff(committed, preview_end).abs() < 0.15, "{obj_kind:?}/{start_deg}/{view:?}/{kind:?}: preview {preview_end:.3} != commit {committed:.3}");

                    if matches!(obj_kind, ObjKind::Transform) {
                        set_transform_angle(&mut s, start_deg);
                    } else {
                        invoke(&mut s, CommandId::Undo);
                        if matches!(obj_kind, ObjKind::Letter) { lay_out(&mut s); }
                        s.frame(1_000_000_000 + (ms + 10) * 1_000_000, 1_000_000_000 + (ms + 10) * 1_000_000).unwrap();
                    }
                    if kind == PointerKind::Touch && matches!(obj_kind, ObjKind::Text | ObjKind::BentText | ObjKind::Shape | ObjKind::PlainPath | ObjKind::Image) && !s.finger_object_held() {
                        let tap_doc = if matches!(obj_kind, ObjKind::Image) {
                            s.engine.document().scene().object(img_handle.unwrap()).unwrap().affine.map([45., 22.])
                        } else {
                            let b = s.engine.document().scene().vector_layer(v_layer.unwrap()).unwrap().item_bounds(v_ids[0]).unwrap();
                            [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5]
                        };
                        let sp = surface_at(&s, tap_doc);
                        ms += 40;
                        finger_tap(&mut s, 12, [sp.x, sp.y], ms);
                        ms += 80;
                    }

                    let sid = 300 + ms;
                    send_step(&mut s, kind, sid, ContactPhase::Down, press, ms, 1);
                    key(&mut s, "Shift_L", true, false, false);
                    ms += 20;
                    send_step(&mut s, kind, sid, ContactPhase::Move, pt(shift_turn_deg, r0 + 25.0 * unit), ms, 2);
                    for (tag, rad) in [("shift_circle", r0), ("shift_out140", r0 + 140.0 * unit)] {
                        ms += 20;
                        send_step(&mut s, kind, sid, ContactPhase::Move, pt(shift_turn_deg, rad), ms, 3);
                        if matches!(obj_kind, ObjKind::Letter) { lay_out(&mut s); }
                        let got = read_angle(&s, true);
                        assert!(norm_diff(got, base_angle + shift_delta).abs() < 0.15, "{obj_kind:?}/{start_deg}/{view:?}/{kind:?}/{tag}: got {got:.3}, want {:.3}", base_angle + shift_delta);
                    }
                    let shift_preview = read_angle(&s, true);
                    ms += 20;
                    send_step(&mut s, kind, sid, ContactPhase::Up, pt(shift_turn_deg, r0 + 140.0 * unit), ms, 3);
                    key(&mut s, "Shift_L", false, false, false);
                    if matches!(obj_kind, ObjKind::Letter) { lay_out(&mut s); }
                    let shift_commit = read_angle(&s, false);
                    assert!(norm_diff(shift_commit, shift_preview).abs() < 0.15, "{obj_kind:?}/{start_deg}/{view:?}/{kind:?}: shift preview {shift_preview:.3} != commit {shift_commit:.3}");

                    if matches!(obj_kind, ObjKind::Transform) {
                        set_transform_angle(&mut s, start_deg);
                    } else {
                        invoke(&mut s, CommandId::Undo);
                        if matches!(obj_kind, ObjKind::Letter) { lay_out(&mut s); }
                        s.frame(1_000_000_000 + (ms + 10) * 1_000_000, 1_000_000_000 + (ms + 10) * 1_000_000).unwrap();
                    }
                    ms += 60;
                }
            }
        }
    }
}

#[test]
fn transform_rotation_snap_sweeps_are_smooth_and_monotonic() {
    let norm_diff = |a: f64, b: f64| (a - b + 180.0).rem_euclid(360.0) - 180.0;
    let logical_to_doc = |s: &UiSession<Recorder>, pt: [f32; 2]| s.pointer64(pt.map(|v| v * s.surface_scale()));
    let mut s = session(Platform::Gtk);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    let mut cam = s.state.camera.clone();
    cam.zoom = 1.0;
    cam.revision += 1;
    s.state.camera = cam;
    let area = rectangle([555., 428., 645., 472.]);
    s.fill_selection(area.clone()).unwrap();
    s.layer_edit({ let mut working = s.engine.document().working.clone(); working.selection = Some(area); layer_core::Edit::Working(working) }).unwrap();
    s.frame(1, 1).unwrap();
    invoke(&mut s, CommandId::ScaleRotate);
    s.frame(2, 2).unwrap();

    let set_angle = |s: &mut UiSession<Recorder>, deg: f64| {
        s.dispatch(UiAction::SetToolSetting { id: "transform_angle".into(), value: deg.to_radians() as f32 }).unwrap();
        s.frame(2, 2).unwrap();
    };
    let get_angle = |s: &UiSession<Recorder>| -> f64 {
        f64::from(s.transform_controls().into_iter().find(|c| c.id == "transform_angle").unwrap().value).to_degrees()
    };
    let send = |s: &mut UiSession<Recorder>, phase: ContactPhase, doc_pt: [f64; 2], ms: u64, seq: u64| {
        let sp = surface_at(s, doc_pt);
        let t = 1_000_000_000 + ms * 1_000_000;
        let reply = s.input(pointer_input(55, phase, PointerKind::Mouse, PointerButton::Primary, [sp.x, sp.y], t)).unwrap();
        if reply.paint {
            s.pen(PenEvent {
                device_id: 55, sequence: seq, timestamp_ns: t,
                surface_position: sp, tool: ToolKind::Mouse, phase: pen_phase(phase),
                ..event(s, seq, pen_phase(phase), 1.)
            });
        }
        s.frame(t + 1_000_000, t + 1_000_000).unwrap();
    };

    let mut ms = 100u64;
    for start_deg in [0.0_f64, 2.0, 7.0, 44.0] {
        set_angle(&mut s, start_deg);
        let pts = s.transform_handle_points();
        let (pivot, press) = (logical_to_doc(&s, pts[9]), logical_to_doc(&s, pts[8]));
        let r0 = (press[0] - pivot[0]).hypot(press[1] - pivot[1]);
        let a0 = (press[1] - pivot[1]).atan2(press[0] - pivot[0]);
        let pt = |deg: f64, radius: f64| {
            let (sn, cs) = (a0 + deg.to_radians()).sin_cos();
            [pivot[0] + radius * cs, pivot[1] + radius * sn]
        };

        for rad in [r0 * 0.5, r0, r0 + 40.0, r0 + 80.0, r0 + 120.0] {
            set_angle(&mut s, start_deg);
            send(&mut s, ContactPhase::Down, press, ms, 1);
            let mut prev = get_angle(&s);
            let step = 1.0_f64;
            for k in 1..=360 {
                ms += 4;
                send(&mut s, ContactPhase::Move, pt(k as f64 * step, rad), ms, k as u64 + 1);
                let cur = get_angle(&s);
                let d = norm_diff(cur, prev);
                assert!(d >= -1e-3, "full turn backwards at start={start_deg}, rad={rad:.0}, k={k}: d={d:.4}");
                assert!(d <= 2.0 * step + 0.05, "full turn jumped at start={start_deg}, rad={rad:.0}, k={k}: d={d:.4}");
                prev = cur;
            }
            ms += 4;
            send(&mut s, ContactPhase::Up, pt(360.0, rad), ms, 400);
        }

        for fixed_turn in [2.0_f64, -4.0, 20.0, 43.0] {
            set_angle(&mut s, start_deg);
            send(&mut s, ContactPhase::Down, press, ms, 1);
            let mut vals = Vec::new();
            for step_px in (20..=(r0 as i32 + 150)).step_by(2) {
                ms += 4;
                send(&mut s, ContactPhase::Move, pt(fixed_turn, step_px as f64), ms, step_px as u64);
                vals.push(get_angle(&s));
            }
            ms += 4;
            send(&mut s, ContactPhase::Up, pt(fixed_turn, r0 + 150.0), ms, 999);
            let mut sign = 0.0_f64;
            for w in vals.windows(2) {
                let d = norm_diff(w[1], w[0]);
                assert!(d.abs() < 0.5, "outward sweep jumped at start={start_deg}, turn={fixed_turn}: d={d:.4}");
                if d.abs() > 1e-3 {
                    if sign == 0.0 { sign = d.signum(); }
                    assert_eq!(d.signum(), sign, "outward sweep reversed at start={start_deg}, turn={fixed_turn}: d={d:.4}");
                }
            }
            if start_deg == 0.0 && fixed_turn == 2.0 {
                assert!(vals[0].abs() < 0.05, "near circle pulls 2 deg to 0, got {:.3}", vals[0]);
            }
            assert!(norm_diff(*vals.last().unwrap(), start_deg + fixed_turn).abs() < 0.05, "outward sweep reaches free angle");
        }
    }
}

#[test]
fn the_pull_of_the_rotate_handle_fits_a_finger_and_leaves_small_turns_of_large_frames() {
    use crate::session::transform_frame::rotate_turn;
    for (radius, held, freed) in [(47., 3., 10.), (205., 2., 8.), (450., 1., 4.)] {
        for unit in [0.25, 1., 3.] {
            let at = |degrees: f64| { let (sin, cos) = degrees.to_radians().sin_cos(); [radius * unit * sin, -radius * unit * cos] };
            let turned = |degrees: f64| rotate_turn(0., [0.; 2], at(0.), at(degrees), false, unit).to_degrees();
            for target in [0., 45., 90.] {
                for side in [-1., 1.] {
                    assert!((turned(target + side * held) - target).abs() < 1e-9, "{radius} px, {target}° {side}: caught");
                    let free = target + side * freed;
                    assert!((turned(free) - free).abs() < 1e-9, "{radius} px, {target}° {side}: free");
                }
            }
        }
    }
}
