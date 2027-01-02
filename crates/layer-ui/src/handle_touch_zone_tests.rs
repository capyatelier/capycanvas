mod handle_touch_zone_suite {
    use super::*;
    use crate::session::operation::TransformMode;
    use layer_core::authored::text::{BalloonBody, BalloonBodyKind, BalloonRecipe, BalloonTail, BalloonTailKind};
    use layer_core::authored::vector::{Anchor, AnchorKind, Fill, FillRule, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Stroke, Style, Subpath};
    use layer_core::{DocumentNames, EffectValue, Perspective, PerspectivePreset, Point, Ruler, RulerGeometry};
    use layer_engine::ToolKind;

    fn configure(s: &mut UiSession<Recorder>, scale: u32, finger_mode: FingerDrawing) {
        s.set_device_class(DeviceClass::Tablet);
        s.state.settings.finger_drawing = finger_mode;
        s.state.settings.pen_seen = true;
        s.set_viewport([1200., 800.], [1200 * scale, 800 * scale]).unwrap();
        s.state.camera.zoom = 1.0;
        s.state.camera.translation = [0., 0.];
        s.apply_camera();
        s.frame(1, 1).unwrap();
    }

    fn probe_surface(s: &UiSession<Recorder>, doc: [f64; 2], dir: [f64; 2], dist_pt: f64) -> [f32; 2] {
        let base = surface_at(s, doc);
        let sc = f64::from(s.surface_scale());
        [(f64::from(base.x) + dir[0] * dist_pt * sc) as f32, (f64::from(base.y) + dir[1] * dist_pt * sc) as f32]
    }

    fn real_drag(s: &mut UiSession<Recorder>, id: u64, kind: PointerKind, from: [f32; 2], to: [f32; 2], t0: u64) -> InputReply {
        let tool = match kind {
            PointerKind::Touch => ToolKind::Finger,
            PointerKind::Pen => ToolKind::Pen,
            PointerKind::Mouse => ToolKind::Mouse,
        };
        let down = s.input(test_support::pointer_input(id, ContactPhase::Down, kind, PointerButton::Primary, from, t0)).unwrap();
        let mid = [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5];
        let send_pen = |s: &mut UiSession<Recorder>, phase: PenPhase, pos: [f32; 2], seq: u64, t: u64| {
            let mut e = event(s, seq, phase, if phase == PenPhase::Up { 0. } else { 0.5 });
            e.tool = tool;
            e.surface_position = Point { x: pos[0], y: pos[1] };
            e.timestamp_ns = t;
            s.pen(e);
            s.frame(t, t).unwrap();
        };
        if down.paint { send_pen(s, PenPhase::Down, from, id * 10 + 1, t0); }
        let _ = s.input(test_support::pointer_input(id, ContactPhase::Move, kind, PointerButton::Primary, mid, t0 + 10_000_000)).unwrap();
        if down.paint { send_pen(s, PenPhase::Move, mid, id * 10 + 2, t0 + 10_000_000); }
        let _ = s.input(test_support::pointer_input(id, ContactPhase::Move, kind, PointerButton::Primary, to, t0 + 20_000_000)).unwrap();
        if down.paint { send_pen(s, PenPhase::Move, to, id * 10 + 3, t0 + 20_000_000); }
        if down.paint { send_pen(s, PenPhase::Up, to, id * 10 + 4, t0 + 30_000_000); }
        let _ = s.input(test_support::pointer_input(id, ContactPhase::Up, kind, PointerButton::Primary, to, t0 + 30_000_000)).unwrap();
        s.frame(t0 + 40_000_000, t0 + 40_000_000).unwrap();
        lay_out(s);
        down
    }

    fn make_doc_session(scale: u32, w: u32, h: u32, mode: FingerDrawing) -> Box<UiSession<Recorder>> {
        let doc = Document::new(layer_core::authored::PortableId::random(), w, h, DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        let mut s = Box::new(launched(UiSession::from_project(Recorder { tiled_sources: true, ..Default::default() }, doc, crate::BeginSource::Clean, [1200 * scale, 800 * scale], Platform::Gtk).unwrap()));
        s.install_text_layout(&(Arc::new(Typesetter::new(FONTS.clone())) as Arc<dyn TextLayout>));
        configure(&mut s, scale, mode);
        s
    }

    fn transform_box_session(scale: u32, rect_pt: [f32; 4], mode_opt: Option<TransformMode>, finger_mode: FingerDrawing) -> Box<UiSession<Recorder>> {
        let u = scale as f32;
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, finger_mode);
        let sel = rectangle(rect_pt.map(|v| v * u));
        s.fill_selection(sel.clone()).unwrap();
        s.layer_edit(canvas_bar_selection_edit(s.engine.document(), Some(sel))).unwrap();
        s.frame(2, 2).unwrap();
        invoke(&mut s, CommandId::ScaleRotate);
        if let Some(m) = mode_opt {
            s.set_transform_mode(m).unwrap();
        }
        s.frame(3, 3).unwrap();
        s
    }

    fn placed_image_session(scale: u32, size_pt: [u32; 2], at_pt: [f32; 2], commit: bool, finger_mode: FingerDrawing) -> (Box<UiSession<Recorder>>, ImageObjectHandle) {
        let u = scale as f32;
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, finger_mode);
        let src = std::sync::Arc::unwrap_or_clone(rgba8_source([size_pt[0] * scale, size_pt[1] * scale], |_, _| [200, 120, 80, 255]));
        s.place_layer_sources(vec![("Photo".into(), src)], Some(Point { x: at_pt[0] * u, y: at_pt[1] * u }), None).unwrap();
        let obj = *s.engine.document().selected_objects().iter().next().unwrap();
        if commit {
            invoke(&mut s, CommandId::ApplyTransform);
            let layer = s.engine.document().scene().object_owner(obj).unwrap();
            s.select_objects(layer, [obj].into()).unwrap();
            invoke(&mut s, CommandId::Move);
        }
        s.frame(2, 2).unwrap();
        (s, obj)
    }

    fn shape_session(scale: u32, rect_pt: [f64; 4], finger_mode: FingerDrawing) -> (Box<UiSession<Recorder>>, OccurrenceHandle) {
        let u = f64::from(scale);
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, finger_mode);
        layer(&mut s, LayerAction::NewVector);
        let vlayer = s.engine.document().working.occurrence.unwrap();
        let [x0, y0, x1, y1] = rect_pt.map(|v| v * u);
        let anchors = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(Anchor::corner);
        let geo = PathGeometry::new(vec![Subpath::new(&anchors, true)]).unwrap();
        let style = Style::new(vec![
            PaintEntry::Fill(Fill { paint: Paint::color(layer_core::color::RgbColor::BLACK), unknown: Default::default() }),
            PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 2.)),
        ]);
        let mut path = PathItem::new(ItemId(1), Arc::new(geo), Arc::new(style));
        path.fill_rule = FillRule::NonZero;
        put_paths(&mut s, vlayer, vec![path]);
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(vlayer, [ItemId(1)].into()).unwrap();
        s.frame(2, 2).unwrap();
        (s, vlayer)
    }

    fn balloon_session(scale: u32, body_pt: [f64; 4], tail_mid_pt: [f64; 2], tail_tip_pt: [f64; 2], finger_mode: FingerDrawing) -> (Box<UiSession<Recorder>>, OccurrenceHandle) {
        let u = f64::from(scale);
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, finger_mode);
        layer(&mut s, LayerAction::NewVector);
        let vlayer = s.engine.document().working.occurrence.unwrap();
        let frame = body_pt.map(|v| v * u);
        let attach_pt = [frame[0] + frame[2] * 0.5, frame[1] + frame[3]];
        let mid = tail_mid_pt.map(|v| v * u);
        let tip = tail_tip_pt.map(|v| v * u);
        let body = BalloonBody {
            key: 1,
            frame,
            rotation: 0.,
            pin: [frame[0] + frame[2] * 0.5, frame[1] + frame[3] * 0.5],
            scale: 1.,
            kind: BalloonBodyKind::Ellipse,
        };
        let tail_geo = PathGeometry::new(vec![Subpath::new(&[
            Anchor::new(attach_pt, [0.; 2], [(mid[0] - attach_pt[0]) * 0.5, (mid[1] - attach_pt[1]) * 0.5], AnchorKind::CORNER),
            Anchor::new(tip, [(mid[0] - tip[0]) * 0.5, (mid[1] - tip[1]) * 0.5], [0.; 2], AnchorKind::CORNER),
        ], false)]).unwrap();
        let tail = BalloonTail {
            key: 2,
            body_key: 1,
            attach: 0.75,
            centerline: Arc::new(tail_geo),
            base_width: 16. * u,
            kind: BalloonTailKind::Pointed,
        };
        let recipe = BalloonRecipe { next_key: 3, bodies: vec![body].into(), tails: vec![tail].into() };
        let (geo, _) = recipe.bodies[0].outline().unwrap();
        let mut path = PathItem::new(ItemId(1), Arc::new(geo), Arc::new(Style::new(vec![])));
        path.balloon = Some(Arc::new(recipe));
        put_paths(&mut s, vlayer, vec![path]);
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(vlayer, [ItemId(1)].into()).unwrap();
        s.frame(2, 2).unwrap();
        (s, vlayer)
    }

    fn edit_points_session(scale: u32, anchors_pt: &[([f64; 2], [f64; 2], [f64; 2])], finger_mode: FingerDrawing) -> (Box<UiSession<Recorder>>, OccurrenceHandle) {
        let u = f64::from(scale);
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, finger_mode);
        layer(&mut s, LayerAction::NewVector);
        let vlayer = s.engine.document().working.occurrence.unwrap();
        let anchors: Vec<_> = anchors_pt.iter().map(|&(p, i, o)| Anchor::new(p.map(|v| v * u), i.map(|v| v * u), o.map(|v| v * u), AnchorKind::CORNER)).collect();
        let geo = PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap();
        let style = Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 4.))]);
        put_paths(&mut s, vlayer, vec![PathItem::new(ItemId(1), Arc::new(geo), Arc::new(style))]);
        s.select_vector_items(vlayer, [ItemId(1)].into()).unwrap();
        invoke(&mut s, CommandId::EditPoints);
        s.frame(2, 2).unwrap();
        (s, vlayer)
    }

    fn quad_size(q: [Point; 4]) -> [f32; 2] { [q[0].distance(q[1]), q[0].distance(q[3])] }

    fn run_scale(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let mut s = transform_box_session(scale, [200., 200., 400., 400.], None, mode);
        let before = quad_size(s.operation.quad());
        let u = f64::from(scale);
        let from = probe_surface(&s, [400. * u, 300. * u], [1., 0.], dist_pt);
        let to = [from[0] + 50. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        (quad_size(s.operation.quad())[0] - before[0]).abs() > 10.
    }

    fn run_rotate(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let mut s = transform_box_session(scale, [200., 200., 400., 400.], None, mode);
        let before = s.operation.quad();
        let u = f64::from(scale);
        let from = probe_surface(&s, [300. * u, (200. - 30.) * u], [0., -1.], dist_pt);
        let to = [from[0] + 60. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        let after = s.operation.quad();
        ((after[0].x - before[0].x) - (after[2].x - before[2].x)).abs() > 5.
    }

    fn check_pivot_crosshair(scale: u32) {
        let u = f64::from(scale);
        let sf = scale as f32;
        for (label, mode_opt) in [("scale", None), ("distort", Some(TransformMode::Distort))] {
            for kind in [PointerKind::Touch, PointerKind::Pen, PointerKind::Mouse] {
                let mut s = transform_box_session(scale, [200., 200., 400., 400.], mode_opt, FingerDrawing::Object);
                let q0 = s.operation.quad();
                let from = probe_surface(&s, [300. * u, 300. * u], [1., 0.], 16.);
                real_drag(&mut s, 1, kind, from, [from[0] + 40. * sf, from[1] + 20. * sf], 100_000_000);
                let q1 = s.operation.quad();
                let d0 = [q1[0].x - q0[0].x, q1[0].y - q0[0].y];
                assert!(d0[0].hypot(d0[1]) > 15. * sf, "scale={scale} {label} {kind:?}: 16 pt from centre moves box");
                for i in 1..4 {
                    assert!(((q1[i].x - q0[i].x) - d0[0]).hypot((q1[i].y - q0[i].y) - d0[1]) < 2. * sf, "scale={scale} {label} {kind:?}: 16 pt pure translation");
                }

                let mut s2 = transform_box_session(scale, [200., 200., 400., 400.], mode_opt, FingerDrawing::Object);
                let q0 = s2.operation.quad();
                let p0 = s2.transform_handle_points().last().copied().unwrap();
                let from = probe_surface(&s2, [300. * u, 300. * u], [1., 0.], 10.);
                real_drag(&mut s2, 1, kind, from, [from[0] + 40. * sf, from[1]], 100_000_000);
                let q1 = s2.operation.quad();
                let p1 = s2.transform_handle_points().last().copied().unwrap();
                assert!(q0.iter().zip(q1).all(|(a, b)| a.distance(b) < 1.), "scale={scale} {label} {kind:?}: 10 pt leaves box put");
                assert!((p1[0] - p0[0]).abs() > 10., "scale={scale} {label} {kind:?}: 10 pt moves crosshair");
            }
        }
        for kind in [PointerKind::Touch, PointerKind::Pen, PointerKind::Mouse] {
            let (mut s, obj) = placed_image_session(scale, [200, 200], [300., 300.], true, FingerDrawing::Object);
            let a0 = s.engine.document().scene().object(obj).unwrap().affine;
            let from = probe_surface(&s, [300. * u, 300. * u], [1., 0.], 16.);
            real_drag(&mut s, 1, kind, from, [from[0] + 40. * sf, from[1] + 20. * sf], 100_000_000);
            let a1 = s.engine.document().scene().object(obj).unwrap().affine;
            assert!((a1.0[0] - a0.0[0]).abs() < 1e-4 && (a1.0[3] - a0.0[3]).abs() < 1e-4, "scale={scale} selected_image {kind:?}: 16 pt does not scale");
            assert!((a1.0[4] - a0.0[4]).hypot(a1.0[5] - a0.0[5]) > 15. * u, "scale={scale} selected_image {kind:?}: 16 pt moves image");

            let (mut s2, obj2) = placed_image_session(scale, [200, 200], [300., 300.], true, FingerDrawing::Object);
            let a0 = s2.engine.document().scene().object(obj2).unwrap().affine;
            let p0 = s2.object_handle_points().last().copied().unwrap();
            let from = probe_surface(&s2, [300. * u, 300. * u], [1., 0.], 10.);
            real_drag(&mut s2, 1, kind, from, [from[0] + 40. * sf, from[1]], 100_000_000);
            let a1 = s2.engine.document().scene().object(obj2).unwrap().affine;
            let p1 = s2.object_handle_points().last().copied().unwrap();
            assert_eq!(a1, a0, "scale={scale} selected_image {kind:?}: 10 pt leaves image put");
            assert!((p1[0] - p0[0]).abs() > 10., "scale={scale} selected_image {kind:?}: 10 pt moves crosshair");
        }
        {
            let mut s = transform_box_session(scale, [200., 200., 400., 400.], None, FingerDrawing::Object);
            let ctr = probe_surface(&s, [300. * u, 300. * u], [0., 0.], 0.);
            let outside = probe_surface(&s, [520. * u, 300. * u], [0., 0.], 0.);
            real_drag(&mut s, 1, PointerKind::Pen, ctr, outside, 50_000_000);
            let hit10 = probe_surface(&s, [520. * u, 300. * u], [1., 0.], 10.);
            let miss16 = probe_surface(&s, [520. * u, 300. * u], [1., 0.], 16.);
            assert!(s.object_touch_hit(hit10), "scale={scale}: outside pivot hits snapshot at 10 pt");
            assert!(!s.object_touch_hit(miss16), "scale={scale}: outside pivot misses snapshot at 16 pt");
        }
    }

    fn run_distort(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let mut s = transform_box_session(scale, [200., 200., 400., 400.], Some(TransformMode::Distort), mode);
        let before = s.operation.quad();
        let u = f64::from(scale);
        let from = probe_surface(&s, [400. * u, 200. * u], [1., 0.], dist_pt);
        let to = [from[0] + 45. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        let after = s.operation.quad();
        after[1].distance(before[1]) > 10. && after[3].distance(before[3]) < 1.
    }

    fn run_warp_point(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let mut s = transform_box_session(scale, [200., 200., 400., 400.], Some(TransformMode::Warp), mode);
        let before = s.transform_handle_points();
        let u = f64::from(scale);
        let from = probe_surface(&s, [400. * u, 200. * u], [1., 0.], dist_pt);
        let to = [from[0] + 40. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        let after = s.transform_handle_points();
        before.iter().zip(after.iter()).any(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]) > 10.)
    }

    fn run_warp_arm(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let mut s = transform_box_session(scale, [200., 200., 400., 400.], Some(TransformMode::Warp), mode);
        let u = f64::from(scale);
        let node_pos = probe_surface(&s, [400. * u, 200. * u], [0., 0.], 0.);
        real_drag(&mut s, 1, PointerKind::Pen, node_pos, node_pos, 50_000_000);
        let pts_before = s.transform_handle_points();
        let tangent_doc = [400. * u - (200. * u) / 9., 200. * u];
        let from = probe_surface(&s, tangent_doc, [0., -1.], dist_pt);
        let to = [from[0], from[1] - 35. * scale as f32];
        real_drag(&mut s, 2, kind, from, to, 200_000_000);
        let pts_after = s.transform_handle_points();
        pts_before.len() == pts_after.len()
            && pts_before.iter().zip(pts_after.iter()).any(|(a, b)| (a[1] - b[1]).abs() > 10.)
    }

    fn run_placed_image(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let (mut s, obj) = placed_image_session(scale, [200, 200], [300., 300.], false, mode);
        let before = s.engine.document().scene().object(obj).unwrap().affine;
        let u = f64::from(scale);
        let from = probe_surface(&s, [400. * u, 300. * u], [1., 0.], dist_pt);
        let to = [from[0] + 50. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        let after = s.engine.document().scene().object(obj).unwrap().affine;
        (after.0[0] - before.0[0]).abs() > 0.05
    }

    fn run_selected_object(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let (mut s, obj) = placed_image_session(scale, [200, 200], [300., 300.], true, mode);
        let before = s.engine.document().scene().object(obj).unwrap().affine;
        let u = f64::from(scale);
        let from = probe_surface(&s, [400. * u, 300. * u], [1., 0.], dist_pt);
        let to = [from[0] + 50. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        let after = s.engine.document().scene().object(obj).unwrap().affine;
        (after.0[0] - before.0[0]).abs() > 0.05
    }

    fn run_vector_frame(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let (mut s, _) = shape_session(scale, [200., 200., 400., 400.], mode);
        let before = s.selected_vector_bounds().unwrap();
        let u = f64::from(scale);
        let from = probe_surface(&s, [400. * u, 300. * u], [1., 0.], dist_pt);
        let to = [from[0] + 50. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        s.selected_vector_bounds().is_some_and(|after| ((after[2] - after[0]) - (before[2] - before[0])).abs() > 10.)
    }

    fn run_crop(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let u = scale as f32;
        let mut s = make_doc_session(scale, 1000 * scale, 800 * scale, mode);
        invoke(&mut s, CommandId::Crop);
        s.dispatch(UiAction::SetToolSetting { id: "crop_width".into(), value: 400. * u }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "crop_height".into(), value: 400. * u }).unwrap();
        let before = s.operation.crop.as_ref().unwrap().frame.size[0];
        let right = s.operation.crop.as_ref().unwrap().frame.center.x + before * 0.5;
        let cy = s.operation.crop.as_ref().unwrap().frame.center.y;
        let from = probe_surface(&s, [f64::from(right), f64::from(cy)], [1., 0.], dist_pt);
        let to = [from[0] + 50. * u, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        (s.operation.crop.as_ref().unwrap().frame.size[0] - before).abs() > 10.
    }

    fn run_filter(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let mut s = make_doc_session(scale, 1000 * scale, 800 * scale, mode);
        s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "swirl".into() } }).unwrap();
        let overlay = s.filter_handle_overlay().unwrap();
        let handle_doc = overlay.handles[0].document;
        let before = overlay.handles[0].logical[0];
        let from = probe_surface(&s, handle_doc, [1., 0.], dist_pt);
        let to = [from[0] + 40. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        let after = s.filter_handle_overlay().unwrap().handles[0].logical[0];
        (after - before).abs() > 10.
    }

    fn run_distort_text(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, mode);
        let u = f64::from(scale);
        invoke(&mut s, CommandId::Text);
        click_text(&mut s, 10, [300. * u, 300. * u]);
        text(&mut s, TextAction::Look { look: TextLook::Size(60. * scale as f32) });
        write(&mut s, "Sea");
        text(&mut s, TextAction::Done);
        invoke(&mut s, CommandId::DistortText);
        let handles_before = shape_handles(&s);
        let tr = handles_before[1];
        let from = probe_surface(&s, tr, [1., 0.], dist_pt);
        let to = [from[0] + 45. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        let handles_after = shape_handles(&s);
        (handles_after[1][0] - tr[0]).abs() > 10.
    }

    fn run_text_side(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, mode);
        let u = f64::from(scale);
        invoke(&mut s, CommandId::Text);
        drag_canvas(&mut s, 10, [200. * u, 200. * u], [420. * u, 320. * u]);
        text(&mut s, TextAction::Look { look: TextLook::Size(36. * scale as f32) });
        write(&mut s, "Hello");
        lay_out(&mut s);
        let mut segs = Vec::new();
        s.append_layer_overlay(&mut segs);
        let right_logical = segs.into_iter()
            .filter(|seg| (seg.marker - 2.).abs() < 0.01)
            .map(|seg| [(seg.from[0] + seg.to[0]) * 0.5, (seg.from[1] + seg.to[1]) * 0.5])
            .max_by(|a, b| a[0].total_cmp(&b[0]))
            .unwrap();
        let right_doc = s.pointer64(right_logical.map(|v| v * s.surface_scale()));
        let before_w = 220. * u;
        let from = probe_surface(&s, right_doc, [1., 0.], dist_pt);
        let to = [from[0] + 50. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        if !s.typing.open() { return false; }
        text(&mut s, TextAction::Done);
        frame_of(&s).size.is_some_and(|sz| (sz[0] - before_w).abs() > 10. * u)
    }

    fn run_text_bracket(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let u = f64::from(scale);
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, mode);
        layer(&mut s, LayerAction::NewVector);
        let vlayer = s.engine.document().working.occurrence.unwrap();
        let edit = s.engine.document().vector_object_edit(
            vlayer,
            VectorObject::from_records(vec![path_record(LINE.0, vec![line_between([200. * u, 400. * u], [700. * u, 400. * u])])]),
        ).unwrap();
        s.layer_edit(edit).unwrap();
        invoke(&mut s, CommandId::Text);
        click_text(&mut s, 10, [200. * u, 401. * u]);
        write(&mut s, "Hello");
        text(&mut s, TextAction::Done);
        invoke(&mut s, CommandId::Move);
        let grip = s.text_bracket_grips()[0];
        let before = window_of(&s)[0].unwrap_or(0.);
        let from = probe_surface(&s, grip, [-1., 0.], dist_pt);
        let to = [from[0] + 80. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        (window_of(&s)[0].unwrap_or(0.) - before).abs() > 0.05
    }

    fn run_balloon_body(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let (mut s, _) = balloon_session(scale, [200., 200., 200., 140.], [300., 400.], [300., 460.], mode);
        let u = f64::from(scale);
        let before = balloon_paths(&s)[0].2.balloon.as_ref().unwrap().bodies[0].frame[2];
        let from = probe_surface(&s, [400. * u, 270. * u], [1., 0.], dist_pt);
        let to = [from[0] + 50. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        let after = balloon_paths(&s)[0].2.balloon.as_ref().unwrap().bodies[0].frame[2];
        (after - before).abs() > 10.
    }

    fn run_balloon_tail_tip(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let (mut s, _) = balloon_session(scale, [200., 200., 200., 140.], [300., 400.], [300., 460.], mode);
        let tip_of = |s: &UiSession<Recorder>| {
            let r = balloon_paths(s)[0].2.balloon.as_ref().unwrap().clone();
            r.resolve_tail_centerline(&r.tails[0]).unwrap().subpaths()[0].anchor(1).point()
        };
        let before = tip_of(&s);
        let from = probe_surface(&s, before, [0., 1.], dist_pt);
        let to = [from[0] + 50. * scale as f32, from[1] + 20. * scale as f32];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        let after = tip_of(&s);
        (after[0] - before[0]).hypot(after[1] - before[1]) > 10.
    }

    fn run_balloon_tail_mid(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let (mut s, _) = balloon_session(scale, [200., 200., 200., 140.], [300., 400.], [300., 460.], mode);
        let mid_of = |s: &UiSession<Recorder>| {
            let r = balloon_paths(s)[0].2.balloon.as_ref().unwrap().clone();
            r.resolve_tail_centerline(&r.tails[0]).unwrap().subpaths()[0].segment(0).point(0.5)
        };
        let before = mid_of(&s);
        let from = probe_surface(&s, before, [1., 0.], dist_pt);
        let to = [from[0] + 45. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        let after = mid_of(&s);
        (after[0] - before[0]).hypot(after[1] - before[1]) > 10.
    }

    fn run_edit_point(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let (mut s, vlayer) = edit_points_session(scale, &[([200., 300.], [0., 0.], [0., -60.]), ([450., 300.], [0., 0.], [0., 0.])], mode);
        let u = f64::from(scale);
        let before = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().next().unwrap().1.geometry.subpaths()[0].anchor(0).point();
        let from = probe_surface(&s, before, [-1., 0.], dist_pt);
        let to = [from[0] - 40. * scale as f32, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        let after = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().next().unwrap().1.geometry.subpaths()[0].anchor(0).point();
        (after[0] - before[0]).abs() > 10. * u
    }

    fn run_edit_arm(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let (mut s, vlayer) = edit_points_session(scale, &[([200., 300.], [0., 0.], [0., -60.]), ([450., 300.], [0., 0.], [0., 0.])], mode);
        let u = f64::from(scale);
        let a0_pos = probe_surface(&s, [200. * u, 300. * u], [0., 0.], 0.);
        real_drag(&mut s, 1, PointerKind::Pen, a0_pos, a0_pos, 50_000_000);
        let before = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().next().unwrap().1.geometry.subpaths()[0].anchor(0).outgoing();
        let from = probe_surface(&s, before, [0., -1.], dist_pt);
        let to = [from[0] + 40. * scale as f32, from[1] - 20. * scale as f32];
        real_drag(&mut s, 2, kind, from, to, 200_000_000);
        let after = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().next().unwrap().1.geometry.subpaths()[0].anchor(0).outgoing();
        (after[0] - before[0]).hypot(after[1] - before[1]) > 10. * u
    }

    fn run_ruler_end(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let u = scale as f32;
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, mode);
        pick_ruler(&mut s, RulerKind::Straight);
        let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::from_drag(RulerKind::Straight, Point { x: 200. * u, y: 300. * u }, Point { x: 400. * u, y: 300. * u }));
        s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
        s.select_ruler(r);
        let before = s.selected_ruler().unwrap().geometry.handles().1.unwrap();
        let from = probe_surface(&s, [f64::from(before.x), f64::from(before.y)], [0., -1.], dist_pt);
        let to = [from[0], from[1] - 80. * u];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        s.selected_ruler().is_some_and(|after| after.id == r.id && after.geometry.handles().1.unwrap().distance(before) > 10. * u)
    }

    fn run_ruler_center(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let u = scale as f32;
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, mode);
        pick_ruler(&mut s, RulerKind::Radial);
        let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Radial { center: Point { x: 350. * u, y: 300. * u } });
        s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
        s.select_ruler(r);
        let before = s.selected_ruler().unwrap().geometry.center().unwrap();
        let from = probe_surface(&s, [f64::from(before.x), f64::from(before.y)], [1., 0.], dist_pt);
        let to = [from[0] + 50. * u, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        s.selected_ruler().is_some_and(|after| after.id == r.id && after.geometry.center().unwrap().distance(before) > 10. * u)
    }

    fn run_ellipse_handle(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let u = scale as f32;
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, mode);
        pick_ruler(&mut s, RulerKind::Ellipse);
        let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Ellipse {
            center: Point { x: 350. * u, y: 300. * u },
            axis_a: Point { x: 120. * u, y: 0. },
            axis_b: Point { x: 0., y: 80. * u },
            rings: false,
            wall_center: None,
        });
        s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
        s.select_ruler(r);
        let before_a = s.selected_ruler().unwrap().geometry.ellipse().unwrap().1;
        let from = probe_surface(&s, [f64::from(350. * u + before_a.x), f64::from(300. * u)], [1., 0.], dist_pt);
        let to = [from[0] + 50. * u, from[1]];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        s.selected_ruler().is_some_and(|after| after.id == r.id && (after.geometry.ellipse().unwrap().1.x - before_a.x).abs() > 10. * u)
    }

    fn run_perspective_point(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let u = scale as f32;
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, mode);
        pick_ruler(&mut s, RulerKind::Perspective);
        let p = Perspective::preset(PerspectivePreset::OnePoint, s.page_size(), None);
        let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(p));
        s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
        s.select_ruler(r);
        let vp_of = |s: &UiSession<Recorder>| {
            let g = s.selected_ruler().unwrap().geometry.perspective().unwrap();
            let layer_core::PerspectiveTarget::Point(pt) = g.target(0).unwrap() else { panic!("vp") };
            pt
        };
        let before = vp_of(&s);
        let from = probe_surface(&s, [f64::from(before.x), f64::from(before.y)], [0., -1.], dist_pt);
        let to = [from[0] + 50. * u, from[1] - 40. * u];
        real_drag(&mut s, 1, kind, from, to, 100_000_000);
        s.selected_ruler().is_some_and(|after| after.id == r.id && (vp_of(&s).y - before.y).abs() > 10. * u)
    }

    fn run_match_handle(scale: u32, kind: PointerKind, dist_pt: f64, mode: FingerDrawing) -> bool {
        let u = scale as f32;
        let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, mode);
        pick_ruler(&mut s, RulerKind::Perspective);
        let p = Perspective::preset(PerspectivePreset::OnePoint, s.page_size(), None);
        let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(p));
        s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
        s.select_ruler(r);
        s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
        let e0 = probe_surface(&s, [200. * f64::from(scale), 300. * f64::from(scale)], [0., 0.], 0.);
        let e1 = probe_surface(&s, [400. * f64::from(scale), 300. * f64::from(scale)], [0., 0.], 0.);
        real_drag(&mut s, 1, PointerKind::Pen, e0, e1, 50_000_000);
        let before_edges = s.rulers.matching.as_ref().unwrap().edges.clone();
        assert_eq!(before_edges.len(), 1);
        let tip = before_edges[0][1];
        let from = probe_surface(&s, [f64::from(tip.x), f64::from(tip.y)], [1., 0.], dist_pt);
        let to = [from[0] + 50. * u, from[1] + 20. * u];
        real_drag(&mut s, 2, kind, from, to, 200_000_000);
        let after_edges = &s.rulers.matching.as_ref().unwrap().edges;
        after_edges.len() == 1 && after_edges[0][1].distance(tip) > 10. * u
    }

    fn check_unchanged_lines_and_borders(scale: u32) {
        let u = f64::from(scale);
        let sf = scale as f32;
        {
            let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, FingerDrawing::On);
            invoke(&mut s, CommandId::Text);
            drag_canvas(&mut s, 10, [200. * u, 200. * u], [420. * u, 320. * u]);
            text(&mut s, TextAction::Look { look: TextLook::Size(24. * sf) });
            write(&mut s, "Hi");
            lay_out(&mut s);
            let (_, box_corners) = s.active_text_box().unwrap();
            let top_y = box_corners[0][1];
            let mid_x = (box_corners[0][0] + box_corners[1][0]) * 0.5;
            let outside_top = probe_surface(&s, [mid_x, top_y], [0., -1.], 20.);
            real_drag(&mut s, 1, PointerKind::Touch, outside_top, outside_top, 1_000_000_000);
            assert!(!s.typing.open(), "scale={scale}: tap 20 pt outside text top border still closes text");
        }
        {
            let (mut s, vlayer) = edit_points_session(scale, &[([200., 300.], [0., 0.], [0., 0.]), ([450., 300.], [0., 0.], [0., 0.])], FingerDrawing::On);
            let far_from_line = probe_surface(&s, [325. * u, 300. * u], [0., -1.], 15.);
            real_drag(&mut s, 1, PointerKind::Touch, far_from_line, [far_from_line[0], far_from_line[1] - 30. * sf], 100_000_000);
            let mid_y = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().next().unwrap().1.geometry.subpaths()[0].segment(0).point(0.5)[1];
            assert!((mid_y - 300. * u).abs() < 1., "scale={scale}: edit points line stays at 12 pt (15 pt misses)");
        }
        {
            let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, FingerDrawing::Object);
            pick_ruler(&mut s, RulerKind::Straight);
            let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::from_drag(RulerKind::Straight, Point { x: 200. * sf, y: 300. * sf }, Point { x: 450. * sf, y: 300. * sf }));
            s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
            s.select_ruler(r);
            assert!(!s.object_touch_hit(probe_surface(&s, [325. * u, 300. * u], [0., -1.], 15.)), "scale={scale}: ruler line stays at 12 pt (15 pt misses)");
            assert!(s.object_touch_hit(probe_surface(&s, [325. * u, 300. * u], [0., -1.], 10.)), "scale={scale}: ruler line hits at 10 pt");
        }
        {
            let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, FingerDrawing::Object);
            pick_ruler(&mut s, RulerKind::Perspective);
            let p = Perspective::preset(PerspectivePreset::OnePoint, s.page_size(), None);
            let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(p));
            s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
            s.select_ruler(r);
            let origin = p.origin();
            let horizon_pt = [f64::from(origin.x) + 180. * u, f64::from(origin.y)];
            assert!(!s.object_touch_hit(probe_surface(&s, horizon_pt, [0., -1.], 14.)), "scale={scale}: perspective horizon stays at 11 pt (14 pt misses)");
            assert!(s.object_touch_hit(probe_surface(&s, horizon_pt, [0., -1.], 9.)), "scale={scale}: perspective horizon hits at 9 pt");
        }
    }

    fn check_balloon_priority(scale: u32) {
        let u = f64::from(scale);
        let tip_of = |s: &UiSession<Recorder>| {
            let r = balloon_paths(s)[0].2.balloon.as_ref().unwrap().clone();
            r.resolve_tail_centerline(&r.tails[0]).unwrap().subpaths()[0].anchor(1).point()
        };
        {
            let (mut s, _) = balloon_session(scale, [200., 200., 200., 140.], [407., 340.], [414., 340.], FingerDrawing::Object);
            let body_before = balloon_paths(&s)[0].2.balloon.as_ref().unwrap().bodies[0].frame;
            let tip_before = tip_of(&s);
            let near_both = probe_surface(&s, [404. * u, 340. * u], [0., 0.], 0.);
            real_drag(&mut s, 1, PointerKind::Touch, near_both, [near_both[0] + 40. * scale as f32, near_both[1]], 100_000_000);
            assert!(tip_of(&s)[0] - tip_before[0] > 10. * u, "scale={scale}: balloon tail beats body within near");
            assert_eq!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().bodies[0].frame, body_before);
        }
        {
            let (mut s, _) = balloon_session(scale, [200., 200., 200., 140.], [407., 340.], [414., 340.], FingerDrawing::Object);
            let body_before = balloon_paths(&s)[0].2.balloon.as_ref().unwrap().bodies[0].frame;
            let tip_before = tip_of(&s);
            let beyond_near = probe_surface(&s, [400. * u, 354. * u], [0., 0.], 0.);
            real_drag(&mut s, 1, PointerKind::Touch, beyond_near, [beyond_near[0], beyond_near[1] + 40. * scale as f32], 100_000_000);
            assert!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().bodies[0].frame[3] - body_before[3] > 10. * u, "scale={scale}: balloon nearer body beats tail beyond near");
            assert!((tip_of(&s)[0] - tip_before[0]).abs() < 1.);
        }
    }

    fn check_small_boxes(scale: u32) {
        let u = f64::from(scale);
        let assert_moved_box = |before: [[f64; 2]; 4], after: [[f64; 2]; 4], label: &str| {
            let d0 = [after[0][0] - before[0][0], after[0][1] - before[0][1]];
            assert!(d0[0].hypot(d0[1]) > 15. * u, "scale={scale} {label}: moved");
            for i in 1..4 {
                let di = [after[i][0] - before[i][0], after[i][1] - before[i][1]];
                assert!((di[0] - d0[0]).hypot(di[1] - d0[1]) < 2. * u, "scale={scale} {label}: pure translation");
            }
        };
        for (label, mode_opt, press_pt) in [
            ("small_scale", None, [230., 215.]),
            ("small_distort", Some(TransformMode::Distort), [230., 215.]),
            ("small_warp", Some(TransformMode::Warp), [260., 215.]),
        ] {
            let mut s = transform_box_session(scale, [200., 200., 320., 230.], mode_opt, FingerDrawing::Object);
            let before = s.operation.quad().map(|p| [f64::from(p.x), f64::from(p.y)]);
            let from = probe_surface(&s, [press_pt[0] * u, press_pt[1] * u], [0., 0.], 0.);
            let to = [from[0] + 40. * scale as f32, from[1] + 25. * scale as f32];
            real_drag(&mut s, 1, PointerKind::Touch, from, to, 100_000_000);
            let after = s.operation.quad().map(|p| [f64::from(p.x), f64::from(p.y)]);
            assert_moved_box(before, after, label);
        }
        {
            let (mut s, obj) = placed_image_session(scale, [120, 30], [260., 215.], false, FingerDrawing::Object);
            let before = s.engine.document().scene().object(obj).unwrap().affine;
            let from = probe_surface(&s, [230. * u, 215. * u], [0., 0.], 0.);
            let to = [from[0] + 40. * scale as f32, from[1] + 25. * scale as f32];
            real_drag(&mut s, 1, PointerKind::Touch, from, to, 100_000_000);
            let after = s.engine.document().scene().object(obj).unwrap().affine;
            assert!((after.0[0] - before.0[0]).abs() < 1e-4 && (after.0[3] - before.0[3]).abs() < 1e-4, "scale={scale} small_placed_image: no scale");
            assert!((after.0[4] - before.0[4]).hypot(after.0[5] - before.0[5]) > 15. * u, "scale={scale} small_placed_image: moved");
        }
        {
            let (mut s, _) = shape_session(scale, [200., 200., 320., 230.], FingerDrawing::Object);
            let before = s.selected_vector_bounds().unwrap();
            let from = probe_surface(&s, [260. * u, 215. * u], [0., 0.], 0.);
            let to = [from[0] + 40. * scale as f32, from[1] + 25. * scale as f32];
            real_drag(&mut s, 1, PointerKind::Touch, from, to, 100_000_000);
            let after = s.selected_vector_bounds().unwrap();
            assert!(((after[2] - after[0]) - (before[2] - before[0])).abs() < 1. && ((after[3] - after[1]) - (before[3] - before[1])).abs() < 1., "scale={scale} small_shape: no scale");
            assert!((after[0] - before[0]).hypot(after[1] - before[1]) > 15. * scale as f32, "scale={scale} small_shape: moved");
        }
    }

    fn check_rotate_handle_drawn_same(scale: u32) {
        let rotate_square = |s: &UiSession<Recorder>| -> [f32; 2] {
            let mut segs = Vec::new();
            s.append_layer_overlay(&mut segs);
            segs.into_iter()
                .filter(|seg| (seg.marker - 2.).abs() < 0.01)
                .map(|seg| [(seg.from[0] + seg.to[0]) * 0.5, (seg.from[1] + seg.to[1]) * 0.5])
                .min_by(|a, b| a[1].total_cmp(&b[1]))
                .unwrap()
        };
        let inside = |s: &UiSession<Recorder>| probe_surface(s, [300. * f64::from(scale), 300. * f64::from(scale)], [0., 0.], 0.);
        {
            let mut s = transform_box_session(scale, [200., 200., 400., 400.], None, FingerDrawing::Object);
            let p = inside(&s);
            real_drag(&mut s, 1, PointerKind::Mouse, p, p, 50_000_000);
            let mouse_rot = rotate_square(&s);
            real_drag(&mut s, 2, PointerKind::Touch, p, p, 100_000_000);
            let finger_rot = rotate_square(&s);
            assert_eq!(mouse_rot, finger_rot, "scale={scale}: transform rotate handle drawn at same place");
            assert!((mouse_rot[1] - (200. - 30.)).abs() < 0.5, "scale={scale}: transform rotate handle stays 30 pt above box");
        }
        {
            let (mut s, _) = shape_session(scale, [200., 200., 400., 400.], FingerDrawing::Object);
            let p = inside(&s);
            real_drag(&mut s, 1, PointerKind::Mouse, p, p, 50_000_000);
            let mouse_rot = rotate_square(&s);
            real_drag(&mut s, 2, PointerKind::Touch, p, p, 100_000_000);
            let finger_rot = rotate_square(&s);
            assert_eq!(mouse_rot, finger_rot, "scale={scale}: vector rotate handle drawn at same place");
            let top_logical = s.selected_vector_bounds().unwrap()[1] / scale as f32;
            assert!((mouse_rot[1] - (top_logical - 30.)).abs() < 0.5, "scale={scale}: vector rotate handle stays 30 pt above box");
        }
    }

    fn check_nearest_of_two_30pt_apart(scale: u32) {
        let u = f64::from(scale);
        for nearer_second in [false, true] {
            let mut s = make_doc_session(scale, 300 * scale, 240 * scale, FingerDrawing::Object);
            s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gradient_fill".into() } }).unwrap();
            let layer = s.filter_trial.as_ref().unwrap().properties.layer.unwrap();
            s.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "style".into(), value: EffectValue::Choice(1) } }).unwrap();
            let diag = (300.0_f64 * u).hypot(240.0 * u) * 0.5;
            let scale_pct = (30. * u / diag * 100.) as f32;
            s.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "scale".into(), value: EffectValue::Number(scale_pct) } }).unwrap();
            let overlay = s.filter_handle_overlay().unwrap();
            let end_h = overlay.handles.iter().find(|h| h.kind == super::super::filter_handles::FilterHandleKind::GradientEnd).unwrap();
            let ctr_h = overlay.handles.iter().find(|h| h.kind == super::super::filter_handles::FilterHandleKind::Center).unwrap();
            let sep = (end_h.logical[0] - ctr_h.logical[0]).hypot(end_h.logical[1] - ctr_h.logical[1]);
            assert!((sep - 30.).abs() < 1., "scale={scale}: filter handles 30 pt apart (got {sep})");
            let frac = if nearer_second { 0.4 } else { 0.6 };
            let at_doc = [
                ctr_h.document[0] + (end_h.document[0] - ctr_h.document[0]) * frac,
                ctr_h.document[1] + (end_h.document[1] - ctr_h.document[1]) * frac,
            ];
            let from = probe_surface(&s, at_doc, [0., 0.], 0.);
            let to = [from[0], from[1] + 50. * scale as f32];
            let before_ctr = ctr_h.logical;
            let before_end = end_h.logical;
            real_drag(&mut s, 1, PointerKind::Touch, from, to, 100_000_000);
            let after = s.filter_handle_overlay().unwrap();
            let after_end = after.handles.iter().find(|h| h.kind == super::super::filter_handles::FilterHandleKind::GradientEnd).unwrap().logical;
            let after_ctr = after.handles.iter().find(|h| h.kind == super::super::filter_handles::FilterHandleKind::Center).unwrap().logical;
            if nearer_second {
                assert!((after_ctr[1] - before_ctr[1]).abs() > 10., "scale={scale}: nearer Center wins over earlier GradientEnd");
            } else {
                assert!((after_ctr[1] - before_ctr[1]).abs() < 0.5 && (after_end[1] - before_end[1]).abs() > 10., "scale={scale}: nearer GradientEnd wins");
            }
        }
        for nearer_second in [false, true] {
            let mut s = make_doc_session(scale, 1200 * scale, 800 * scale, FingerDrawing::Object);
            invoke(&mut s, CommandId::Text);
            click_text(&mut s, 10, [300. * u, 300. * u]);
            text(&mut s, TextAction::Look { look: TextLook::Size(28. * scale as f32) });
            write(&mut s, "I");
            text(&mut s, TextAction::Done);
            invoke(&mut s, CommandId::DistortText);
            let mut hs = shape_handles(&s);
            let dx = hs[0][0] + 30. * u - hs[1][0];
            let dy = hs[0][1] - hs[1][1];
            let h1_s = probe_surface(&s, hs[1], [0., 0.], 0.);
            let h1_t = probe_surface(&s, [hs[1][0] + dx, hs[1][1] + dy], [0., 0.], 0.);
            real_drag(&mut s, 1, PointerKind::Pen, h1_s, h1_t, 50_000_000);
            hs = shape_handles(&s);
            let sep = (hs[1][0] - hs[0][0]).hypot(hs[1][1] - hs[0][1]) / u;
            assert!((sep - 30.).abs() < 2., "scale={scale}: distort corners 30 pt apart (got {sep})");
            let frac = if nearer_second { 0.6 } else { 0.4 };
            let probe = [hs[0][0] + (hs[1][0] - hs[0][0]) * frac, hs[0][1] + (hs[1][1] - hs[0][1]) * frac - 4. * u];
            let from = probe_surface(&s, probe, [0., 0.], 0.);
            let to = [from[0], from[1] - 40. * scale as f32];
            real_drag(&mut s, 2, PointerKind::Touch, from, to, 200_000_000);
            let after = shape_handles(&s);
            let moved_0 = (after[0][1] - hs[0][1]).abs() > 10. * u;
            let moved_1 = (after[1][1] - hs[1][1]).abs() > 10. * u;
            if nearer_second {
                assert!(moved_1 && !moved_0, "scale={scale}: distort text nearer corner 1 wins");
            } else {
                assert!(moved_0 && !moved_1, "scale={scale}: distort text nearer corner 0 wins");
            }
        }
    }

    fn check_short_segment(scale: u32) {
        let u = f64::from(scale);
        let (mut s, vlayer) = edit_points_session(scale, &[([200., 300.], [0., 0.], [0., 0.]), ([230., 300.], [0., 0.], [0., 0.])], FingerDrawing::Object);
        let from = probe_surface(&s, [215. * u, 300. * u], [0., 0.], 0.);
        let to = [from[0], from[1] - 30. * scale as f32];
        real_drag(&mut s, 1, PointerKind::Touch, from, to, 100_000_000);
        let path = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().next().unwrap().1;
        let sub = &path.geometry.subpaths()[0];
        assert!((sub.anchor(0).point()[1] - 300. * u).abs() < 1. && (sub.anchor(1).point()[1] - 300. * u).abs() < 1., "scale={scale}: short segment anchors stay put");
        let mid_y = sub.segment(0).point(0.5)[1];
        assert!(mid_y < 290. * u, "scale={scale}: short segment middle bent by finger (mid_y={mid_y})");
    }

    fn check_snapshot_press_grid(scale: u32, grid_case: &str) {
        let u = f64::from(scale);
        let delta = [32. * scale as f32, 22. * scale as f32];
        for gx in (168..=300).step_by(24) {
            for gy in (136..=300).step_by(24) {
                let doc_pt = [f64::from(gx) * u, f64::from(gy) * u];
                let (snap, pressed) = match grid_case {
                    "transform_scale" => {
                        let mut s = transform_box_session(scale, [200., 200., 400., 400.], None, FingerDrawing::On);
                        let surf = probe_surface(&s, doc_pt, [0., 0.], 0.);
                        let snap = s.object_touch_hit(surf);
                        let q0 = s.operation.quad();
                        let p0 = s.transform_handle_points().last().copied().unwrap();
                        real_drag(&mut s, 1, PointerKind::Touch, surf, [surf[0] + delta[0], surf[1] + delta[1]], 100_000_000);
                        let moved = s.operation.quad() != q0 || s.transform_handle_points().last().copied().unwrap() != p0;
                        (snap, moved)
                    }
                    "crop" => {
                        let mut s = make_doc_session(scale, 1000 * scale, 800 * scale, FingerDrawing::On);
                        invoke(&mut s, CommandId::Crop);
                        s.dispatch(UiAction::SetToolSetting { id: "crop_width".into(), value: 200. * scale as f32 }).unwrap();
                        s.dispatch(UiAction::SetToolSetting { id: "crop_height".into(), value: 200. * scale as f32 }).unwrap();
                        let f = s.operation.crop.as_ref().unwrap().frame;
                        let pt = [
                            f64::from(f.center.x - 100. * scale as f32) + f64::from(gx - 200) * u,
                            f64::from(f.center.y - 100. * scale as f32) + f64::from(gy - 200) * u,
                        ];
                        let surf = probe_surface(&s, pt, [0., 0.], 0.);
                        let snap = s.object_touch_hit(surf);
                        let sz0 = f.size;
                        real_drag(&mut s, 1, PointerKind::Touch, surf, [surf[0] + delta[0], surf[1] + delta[1]], 100_000_000);
                        let sz1 = s.operation.crop.as_ref().unwrap().frame.size;
                        (snap, (sz1[0] - sz0[0]).abs() > 1. || (sz1[1] - sz0[1]).abs() > 1.)
                    }
                    "placed_image" => {
                        let (mut s, obj) = placed_image_session(scale, [200, 200], [300., 300.], false, FingerDrawing::On);
                        let surf = probe_surface(&s, doc_pt, [0., 0.], 0.);
                        let snap = s.object_touch_hit(surf);
                        let a0 = s.engine.document().scene().object(obj).unwrap().affine;
                        let p0 = s.object_handle_points().last().copied().unwrap();
                        real_drag(&mut s, 1, PointerKind::Touch, surf, [surf[0] + delta[0], surf[1] + delta[1]], 100_000_000);
                        let a1 = s.engine.document().scene().object(obj).unwrap().affine;
                        let p1 = s.object_handle_points().last().copied().unwrap();
                        (snap, a1 != a0 || p1 != p0)
                    }
                    _ => {
                        let (mut s, vlayer) = shape_session(scale, [200., 200., 400., 400.], FingerDrawing::On);
                        let surf = probe_surface(&s, doc_pt, [0., 0.], 0.);
                        let snap = s.object_touch_hit(surf);
                        let obj0 = s.engine.document().scene().vector_layer(vlayer).unwrap().clone();
                        real_drag(&mut s, 1, PointerKind::Touch, surf, [surf[0] + delta[0], surf[1] + delta[1]], 100_000_000);
                        let obj1 = s.engine.document().scene().vector_layer(vlayer).unwrap();
                        (snap, obj1 != &obj0)
                    }
                };
                assert_eq!(snap, pressed, "scale={scale} {grid_case} at ({gx},{gy}): snapshot={snap} != press={pressed}");
            }
        }
    }

    fn run_table_at_scale(scale: u32) {
        struct Row {
            name: &'static str,
            pen_hit_pt: f64,
            pen_miss_pt: f64,
            check: fn(u32, PointerKind, f64, FingerDrawing) -> bool,
        }

        let rows = [
            Row { name: "transform_scale", pen_hit_pt: 11., pen_miss_pt: 20., check: run_scale },
            Row { name: "transform_rotate", pen_hit_pt: 11., pen_miss_pt: 20., check: run_rotate },
            Row { name: "transform_distort", pen_hit_pt: 11., pen_miss_pt: 20., check: run_distort },
            Row { name: "transform_warp_point", pen_hit_pt: 11., pen_miss_pt: 20., check: run_warp_point },
            Row { name: "transform_warp_arm", pen_hit_pt: 11., pen_miss_pt: 20., check: run_warp_arm },
            Row { name: "placed_image", pen_hit_pt: 11., pen_miss_pt: 20., check: run_placed_image },
            Row { name: "selected_object", pen_hit_pt: 11., pen_miss_pt: 20., check: run_selected_object },
            Row { name: "selected_vector", pen_hit_pt: 11., pen_miss_pt: 20., check: run_vector_frame },
            Row { name: "crop", pen_hit_pt: 11., pen_miss_pt: 20., check: run_crop },
            Row { name: "filter_handle", pen_hit_pt: 11., pen_miss_pt: 20., check: run_filter },
            Row { name: "distort_text", pen_hit_pt: 11., pen_miss_pt: 20., check: run_distort_text },
            Row { name: "text_side", pen_hit_pt: 11., pen_miss_pt: 20., check: run_text_side },
            Row { name: "text_bracket", pen_hit_pt: 11., pen_miss_pt: 20., check: run_text_bracket },
            Row { name: "balloon_body", pen_hit_pt: 11., pen_miss_pt: 20., check: run_balloon_body },
            Row { name: "balloon_tail_tip", pen_hit_pt: 11., pen_miss_pt: 20., check: run_balloon_tail_tip },
            Row { name: "balloon_tail_mid", pen_hit_pt: 11., pen_miss_pt: 20., check: run_balloon_tail_mid },
            Row { name: "edit_points_anchor", pen_hit_pt: 5., pen_miss_pt: 20., check: run_edit_point },
            Row { name: "edit_points_arm", pen_hit_pt: 5., pen_miss_pt: 20., check: run_edit_arm },
            Row { name: "ruler_end", pen_hit_pt: 11., pen_miss_pt: 20., check: run_ruler_end },
            Row { name: "ruler_center", pen_hit_pt: 11., pen_miss_pt: 20., check: run_ruler_center },
            Row { name: "ellipse_handle", pen_hit_pt: 11., pen_miss_pt: 20., check: run_ellipse_handle },
            Row { name: "perspective_point", pen_hit_pt: 11., pen_miss_pt: 21., check: run_perspective_point },
            Row { name: "match_handle", pen_hit_pt: 11., pen_miss_pt: 21., check: run_match_handle },
        ];

        for row in &rows {
            assert!((row.check)(scale, PointerKind::Touch, 20., FingerDrawing::Object), "scale={scale} {}: finger 20 pt grabs", row.name);
            assert!(!(row.check)(scale, PointerKind::Touch, 24., FingerDrawing::Object), "scale={scale} {}: finger 24 pt misses (Object)", row.name);
            assert!(!(row.check)(scale, PointerKind::Touch, 24., FingerDrawing::On), "scale={scale} {}: finger 24 pt misses (On)", row.name);
            for kind in [PointerKind::Pen, PointerKind::Mouse] {
                assert!(!(row.check)(scale, kind, row.pen_miss_pt, FingerDrawing::Object), "scale={scale} {}: {kind:?} at {} pt misses", row.name, row.pen_miss_pt);
                assert!((row.check)(scale, kind, row.pen_hit_pt, FingerDrawing::Object), "scale={scale} {}: {kind:?} at {} pt grabs", row.name, row.pen_hit_pt);
            }
        }
        for kind in [PointerKind::Pen, PointerKind::Mouse] {
            assert!(run_perspective_point(scale, kind, 19., FingerDrawing::Object), "scale={scale}: {kind:?} keeps 20 pt on perspective point");
            assert!(run_match_handle(scale, kind, 19., FingerDrawing::Object), "scale={scale}: {kind:?} keeps 20 pt on match handle");
        }
        assert!(run_perspective_point(scale, PointerKind::Touch, 21., FingerDrawing::Object), "scale={scale}: finger 21 pt grabs perspective point");
        assert!(run_match_handle(scale, PointerKind::Touch, 21., FingerDrawing::Object), "scale={scale}: finger 21 pt grabs match handle");
    }

    #[test]
    fn handle_touch_zone_table_scale_1() { run_table_at_scale(1); }

    #[test]
    fn handle_touch_zone_table_scale_2() { run_table_at_scale(2); }

    #[test]
    fn handle_touch_zone_pivot_crosshair() { for scale in [1, 2] { check_pivot_crosshair(scale); } }

    #[test]
    fn handle_touch_zone_lines_and_borders_unchanged() { for scale in [1, 2] { check_unchanged_lines_and_borders(scale); } }

    #[test]
    fn handle_touch_zone_balloon_tail_priority() { for scale in [1, 2] { check_balloon_priority(scale); } }

    #[test]
    fn handle_touch_zone_small_boxes_move_in_middle() { for scale in [1, 2] { check_small_boxes(scale); } }

    #[test]
    fn handle_touch_zone_rotate_handle_drawn_same() { for scale in [1, 2] { check_rotate_handle_drawn_same(scale); } }

    #[test]
    fn handle_touch_zone_nearest_of_two_30pt_apart() { for scale in [1, 2] { check_nearest_of_two_30pt_apart(scale); } }

    #[test]
    fn handle_touch_zone_edit_points_short_segment() { for scale in [1, 2] { check_short_segment(scale); } }

    #[test]
    fn handle_touch_zone_snapshot_grid_transform_scale() { check_snapshot_press_grid(2, "transform_scale"); }

    #[test]
    fn handle_touch_zone_snapshot_grid_crop() { check_snapshot_press_grid(2, "crop"); }

    #[test]
    fn handle_touch_zone_snapshot_grid_placed_image() { check_snapshot_press_grid(2, "placed_image"); }

    #[test]
    fn handle_touch_zone_snapshot_grid_selected_shape() { check_snapshot_press_grid(2, "selected_shape"); }
}
