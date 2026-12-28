use layer_core::authored::{
    Affine64, Resource, text::*,
    vector::{
        Anchor, Fill, ItemId, LiveShape, Paint, PaintEntry, PathGeometry, PathItem, Record, ShapeKind, Slot, Stroke,
        Style, Subpath, VectorObject, WidthKnot, WidthProfile,
    },
};
use std::collections::BTreeSet;

fn stroked_line(id: u64, pts: &[[f64; 2]], width: f64, profile: Option<WidthProfile>) -> PathItem {
    let anchors: Vec<Anchor> = pts.iter().map(|&p| Anchor::corner(p)).collect();
    let geo = PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap();
    let mut stroke = Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), width);
    stroke.profile = profile.map(Arc::new);
    PathItem::new(ItemId(id), Arc::new(geo), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])))
}

fn fill_only_rect(id: u64, x: f64, y: f64, w: f64, h: f64) -> PathItem {
    let anchors = vec![
        Anchor::corner([x, y]),
        Anchor::corner([x + w, y]),
        Anchor::corner([x + w, y + h]),
        Anchor::corner([x, y + h]),
    ];
    let geo = PathGeometry::new(vec![Subpath::new(&anchors, true)]).unwrap();
    PathItem::new(
        ItemId(id),
        Arc::new(geo),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
            paint: Paint::color(layer_core::color::RgbColor::BLACK),
            unknown: None,
        })])),
    )
}

fn balloon_with_text(balloon_id: u64, text_id: u64, cx: f64, cy: f64) -> (Record, Record, Vec<Slot>) {
    let body = BalloonBody {
        key: 1,
        frame: [cx - 80.0, cy - 45.0, 160.0, 90.0],
        rotation: 0.0,
        pin: [0.0, 0.0],
        scale: 1.0,
        kind: BalloonBodyKind::Ellipse,
    };
    let recipe = BalloonRecipe { next_key: 2, bodies: Box::from([body.clone()]), tails: Box::default() };
    let (geo, rule) = body.outline().unwrap();
    let style = Arc::new(Style::new(vec![
        PaintEntry::Fill(Fill { paint: Paint::color(layer_core::color::RgbColor::WHITE), unknown: None }),
        PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 4.0)),
    ]));
    let mut path = PathItem::new(ItemId(balloon_id), Arc::new(geo), style);
    path.fill_rule = rule;
    path.balloon = Some(Arc::new(recipe));

    let mut cs = CharStyle::new(0);
    cs.size = Some(18.0);
    let story = Story::plain(
        "Hello",
        FontDescriptor::new(vec!["Arimo".into()]),
        cs,
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
    )
    .unwrap();
    let frame = Frame::area(vec![Region {
        operands: Box::from([Operand::Linked { link: 0, part_key: 1 }]),
        padding: Padding::Disk(6.0),
    }]);
    let result = TextResult::waiting(TextRange::new(0, 5));
    let mut text = TextItem::new(ItemId(text_id), 0, 1, frame.canonical_encode().unwrap().into());
    text.placement = Affine64([1.0, 0.0, 0.0, 1.0, cx - 50.0, cy - 20.0]);
    text.links = Box::from([ItemId(balloon_id)]);
    let slots = vec![
        Slot::TextStory(Resource::from(story.canonical_encode().unwrap())),
        Slot::TextResult(Resource::from(layer_core::package::text_result::encode_result(&result))),
    ];
    (Record::Path(path), Record::Text(Box::new(text)), slots)
}

fn correct_drag(s: &mut UiSession<Recorder>, first: u64, tool: ToolKind, pts: &[[f64; 2]], pressure: f32) {
    correct_press(s, first, tool, pts, pressure);
    correct_lift(s, first, tool, pts, pressure);
}

fn correct_press(s: &mut UiSession<Recorder>, first: u64, tool: ToolKind, pts: &[[f64; 2]], pressure: f32) {
    for (i, &doc_p) in pts.iter().enumerate() {
        let phase = if i == 0 { PenPhase::Down } else { PenPhase::Move };
        let mut e = event(s, first + i as u64, phase, pressure);
        e.tool = tool;
        e.surface_position = surface_at(s, doc_p);
        s.pen(e);
        let t = (first + i as u64) * 16_000_000;
        s.frame(t, t + 16_000_000).unwrap();
    }
}

fn correct_lift(s: &mut UiSession<Recorder>, first: u64, tool: ToolKind, pts: &[[f64; 2]], pressure: f32) {
    let last_seq = first + pts.len() as u64;
    let mut up = event(s, last_seq, PenPhase::Up, pressure);
    up.tool = tool;
    up.surface_position = surface_at(s, *pts.last().unwrap());
    s.pen(up);
    let t = last_seq * 16_000_000;
    s.frame(t, t + 16_000_000).unwrap();
}

#[test]
fn correct_line_placement_settings_size_independence_and_redraw_dimming() {
    let mut s = session(Platform::Gtk);
    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    assert!(layer_render::tool_cursor_marker("correct-line").is_some());
    assert!(ToolSlotId::Operation.variants().contains(&ToolVariant::Command { command: CommandId::CorrectLine }));

    invoke(&mut s, CommandId::Pen);
    let pen_size = s.state.brush.diameter;

    invoke(&mut s, CommandId::NewVectorLayer);
    invoke(&mut s, CommandId::CorrectLine);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::CorrectLine);
    assert_eq!(s.vector_correct.mode, CorrectLineMode::Thicken);
    assert_eq!(s.vector_correct.size, 100.0);
    assert!(s.resolve_slider_field(ToolbarNumericBinding::BrushSize).is_some());
    let size_field = s.state.tool_settings.iter().find(|f| f.id == "size").expect("size setting");
    assert_eq!(size_field.value, 100.0);
    assert_eq!(size_field.numeric.soft_max, 500.0);

    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 84.0 }).unwrap();
    assert_eq!(s.vector_correct.size, 84.0);
    assert_eq!(s.state.brush.diameter, pen_size);

    invoke(&mut s, CommandId::Pen);
    assert_eq!(s.state.brush.diameter, pen_size);
    invoke(&mut s, CommandId::CorrectLine);
    assert_eq!(s.vector_correct.size, 84.0);

    s.dispatch(UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode: CorrectLineMode::Redraw } }).unwrap();
    assert!(s.state.tool_settings.iter().all(|f| f.id != "size"));
    assert!(s.resolve_slider_field(ToolbarNumericBinding::BrushSize).is_none());
    let slider_view = s.state.toolbar_component(ToolbarControl::BrushSizeSlider).expect("desktop size rail stays mounted");
    assert!(slider_view.numeric.is_none());

    s.set_viewport([390.0, 844.0], [390, 844]).unwrap();
    assert!(!s.bound_phone_sliders()[0]);
    s.dispatch(UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode: CorrectLineMode::Thin } }).unwrap();
    assert!(s.bound_phone_sliders()[0]);
}

#[test]
fn correct_line_thicken_and_thin_with_hover_preview_undo_and_cancel() {
    let (mut s, layer) = vector_session();
    let profile = WidthProfile::new(vec![
        WidthKnot::new(0, 0.0, 0.0, 0.0),
        WidthKnot::new(0, 0.5, 1.0, 0.5),
        WidthKnot::new(0, 1.0, 1.0, 1.0),
    ])
    .unwrap();
    let line = stroked_line(1, &[[100.0, 200.0], [500.0, 200.0]], 8.0, Some(profile));
    put_paths(&mut s, layer, vec![line]);
    invoke(&mut s, CommandId::CorrectLine);

    let mut hover = event(&s, 1, PenPhase::Hover, 0.0);
    hover.tool = ToolKind::Mouse;
    hover.surface_position = surface_at(&s, [300.0, 200.0]);
    s.cursor_input(Some(hover));
    let mut overlay = Vec::new();
    s.append_layer_overlay(&mut overlay);
    assert!(overlay.len() > 48, "hover draws both ring and stretch highlight");

    s.cursor_input(None);
    let mut cleared = Vec::new();
    s.append_layer_overlay(&mut cleared);
    assert!(cleared.is_empty());

    let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let undo_before = s.engine.undo_len();
    correct_drag(&mut s, 10, ToolKind::Mouse, &[[280.0, 200.0], [300.0, 200.0], [320.0, 200.0]], 1.0);
    assert_eq!(s.engine.undo_len(), undo_before + 1);

    let after = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let p = after.path_item(ItemId(1)).unwrap();
    let stroke = p.style.strokes().last().unwrap();
    assert_eq!(stroke.width, 8.0);
    let prof = stroke.profile.as_deref().unwrap();
    assert_eq!(prof.at(0, 0.0), [0.0, 0.0]);
    let [ml, mr] = prof.at(0, 0.5);
    assert!((ml - 1.25).abs() < 0.03 && (mr - 0.625).abs() < 0.03, "got [{ml}, {mr}]");
    assert!((prof.at(0, 0.25)[0] - before.path_item(ItemId(1)).unwrap().style.strokes().last().unwrap().profile.as_deref().unwrap().at(0, 0.25)[0]).abs() < 0.01);

    s.dispatch(UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode: CorrectLineMode::Thin } }).unwrap();
    correct_drag(&mut s, 30, ToolKind::Mouse, &[[280.0, 200.0], [300.0, 200.0], [320.0, 200.0]], 1.0);
    let thinned = s.engine.document().scene().vector_layer(layer).unwrap().path_item(ItemId(1)).unwrap();
    let [tl, tr] = thinned.style.strokes().last().unwrap().profile.as_deref().unwrap().at(0, 0.5);
    assert!((tl - 1.0).abs() < 0.04 && (tr - 0.5).abs() < 0.03, "Thin reverses Thicken: [{tl}, {tr}]");

    let undo_now = s.engine.undo_len();
    let sp = surface_at(&s, [300.0, 200.0]);
    for (idx, phase) in [PenPhase::Down, PenPhase::Move, PenPhase::Cancel, PenPhase::Up].into_iter().enumerate() {
        let seq = 50 + idx as u64;
        let mut e = event(&s, seq, phase, 1.0);
        e.tool = ToolKind::Mouse;
        e.surface_position = sp;
        s.pen(e);
        s.frame(seq * 16_000_000, (seq + 1) * 16_000_000).unwrap();
    }
    assert_eq!(s.engine.undo_len(), undo_now, "cancel + late lift writes zero edits");

    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before);
}

#[test]
fn correct_line_honors_selection_locks_skips_uneditable_and_balloons_and_edits_groups() {
    let (mut s, layer) = vector_session();
    let p_a = stroked_line(1, &[[100.0, 120.0], [300.0, 120.0]], 6.0, None);
    let p_b = stroked_line(2, &[[100.0, 120.0], [300.0, 120.0]], 6.0, None);
    let fill_only = fill_only_rect(3, 100.0, 100.0, 200.0, 40.0);
    let live = LiveShape { kind: ShapeKind::Rectangle { radii: [0.0; 4] }, center: [200.0, 120.0], size: [120.0, 40.0], rotation: 0.0 };
    let live_shape = PathItem::new(
        ItemId(4),
        Arc::new(live.geometry().unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 6.0))])),
    )
    .with_shape(live)
    .unwrap();
    let mut locked_group = GroupItem::new(ItemId(10));
    locked_group.locked = true;
    let in_locked = stroked_line(5, &[[100.0, 200.0], [300.0, 200.0]], 6.0, None);

    let mut moved_group = GroupItem::new(ItemId(11));
    moved_group.placement = Affine64([1.0, 0.0, 0.0, 1.0, 0.0, 150.0]);
    let in_moved = stroked_line(6, &[[100.0, 150.0], [300.0, 150.0]], 6.0, None);

    let (balloon_rec, text_rec, slots) = balloon_with_text(20, 21, 500.0, 300.0);
    let behind_balloon = stroked_line(22, &[[420.0, 255.0], [580.0, 255.0]], 6.0, None);

    let base = VectorObject::from_records(vec![
        Record::Path(fill_only),
        Record::Path(live_shape),
        Record::Path(p_a),
        Record::Path(p_b),
        Record::Group(locked_group),
        Record::Path(in_locked),
        Record::End,
        Record::Group(moved_group),
        Record::Path(in_moved),
        Record::End,
        balloon_rec,
        text_rec,
        Record::Path(behind_balloon),
    ]);
    let obj = VectorObject::with_slots(base.chunks().to_vec(), slots.into());
    let edit = s.engine.document().vector_object_edit(layer, obj).unwrap();
    s.layer_edit(edit).unwrap();
    invoke(&mut s, CommandId::CorrectLine);

    correct_drag(&mut s, 10, ToolKind::Mouse, &[[200.0, 120.0]], 1.0);
    let obj1 = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert!(obj1.path_item(ItemId(1)).unwrap().style.strokes().last().unwrap().profile.is_some(), "frontmost editable path wins tie over p_b and skips fill-only and live shape");
    assert!(obj1.path_item(ItemId(2)).unwrap().style.strokes().last().unwrap().profile.is_none());

    s.select_vector_items(layer, [ItemId(2)].into()).unwrap();
    correct_drag(&mut s, 20, ToolKind::Mouse, &[[200.0, 120.0]], 1.0);
    let obj2 = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert!(obj2.path_item(ItemId(2)).unwrap().style.strokes().last().unwrap().profile.is_some(), "selection restricts targeting to selected path");

    s.select_vector_items(layer, BTreeSet::new()).unwrap();
    let undo_before_locked = s.engine.undo_len();
    correct_drag(&mut s, 30, ToolKind::Mouse, &[[200.0, 200.0]], 1.0);
    assert_eq!(s.engine.undo_len(), undo_before_locked, "ancestor-locked group path is skipped");

    correct_press(&mut s, 40, ToolKind::Mouse, &[[200.0, 300.0]], 1.0);
    let previewed = s.engine.backend().vector_motion_paths.clone().expect("the line changes under the pen");
    correct_lift(&mut s, 40, ToolKind::Mouse, &[[200.0, 300.0]], 1.0);
    let obj3 = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert!(obj3.path_item(ItemId(6)).unwrap().style.strokes().last().unwrap().profile.is_some(), "grouped path hit through group placement");
    assert_eq!(obj3.parent_of(ItemId(6)), Some(Some(ItemId(11))));
    assert_eq!(*previewed, [obj3.path_item(ItemId(6)).unwrap().clone()], "the preview keeps the line in its group's coordinates");

    let balloon_before = obj3.path_item(ItemId(20)).unwrap().clone();
    correct_drag(&mut s, 50, ToolKind::Mouse, &[[500.0, 255.0]], 1.0);
    let obj4 = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert_eq!(obj4.path_item(ItemId(20)).unwrap(), &balloon_before, "balloon under pen stays untouched");
    let txt = obj4.records().find_map(|(_, r)| r.text().filter(|t| t.id == ItemId(21))).expect("balloon text stays linked");
    assert_eq!(txt.links.as_ref(), &[ItemId(20)]);
    assert!(obj4.path_item(ItemId(22)).unwrap().style.strokes().last().unwrap().profile.is_some(), "ordinary line behind balloon is picked and edited");
}

#[test]
fn correct_line_finger_respects_preference_and_two_finger_cancels() {
    let (mut s, layer) = vector_session();
    let line = stroked_line(1, &[[100.0, 200.0], [400.0, 200.0]], 6.0, None);
    put_paths(&mut s, layer, vec![line]);
    invoke(&mut s, CommandId::CorrectLine);

    s.state.settings.finger_drawing = FingerDrawing::Off;
    let sp = surface_at(&s, [250.0, 200.0]);
    let undo0 = s.engine.undo_len();
    let r = s
        .input(UiInput::Pointer {
            id: 10,
            phase: ContactPhase::Down,
            kind: PointerKind::Touch,
            button: PointerButton::Primary,
            position: [sp.x, sp.y],
            time_ns: 1_000_000,
        })
        .unwrap();
    assert!(!r.paint, "FingerDrawing::Off does not draw with Correct line");
    let _ = s.input(UiInput::Pointer {
        id: 10,
        phase: ContactPhase::Up,
        kind: PointerKind::Touch,
        button: PointerButton::Primary,
        position: [sp.x, sp.y],
        time_ns: 20_000_000,
    });
    assert_eq!(s.engine.undo_len(), undo0);

    s.state.settings.finger_drawing = FingerDrawing::On;
    let r1 = s
        .input(UiInput::Pointer {
            id: 20,
            phase: ContactPhase::Down,
            kind: PointerKind::Touch,
            button: PointerButton::Primary,
            position: [sp.x, sp.y],
            time_ns: 100_000_000,
        })
        .unwrap();
    assert!(r1.paint);
    let mut fe = event(&s, 20, PenPhase::Down, 1.0);
    fe.device_id = 20;
    fe.tool = ToolKind::Finger;
    fe.timestamp_ns = 100_000_000;
    fe.surface_position = sp;
    s.pen(fe);
    s.frame(100_000_000, 116_000_000).unwrap();
    assert!(s.vector_correct.gesturing());

    let r2 = s
        .input(UiInput::Pointer {
            id: 21,
            phase: ContactPhase::Down,
            kind: PointerKind::Touch,
            button: PointerButton::Primary,
            position: [sp.x + 60.0, sp.y],
            time_ns: 110_000_000,
        })
        .unwrap();
    assert!(r2.cancel_paint);
    assert!(!s.vector_correct.gesturing());
    assert_eq!(s.engine.undo_len(), undo0, "two-finger cancel leaves zero edits");
}

#[test]
fn correct_line_smooth_and_pinch_snap_tips_keeping_paths_separate_and_balloon_words() {
    let (mut s, layer) = vector_session();
    let mut wobble_anchors = Vec::new();
    for i in 0..=14 {
        let x = 100.0 + i as f64 * 16.0;
        let y = 160.0 + if i == 0 || i == 14 { 0.0 } else if i % 2 == 0 { 6.0 } else { -6.0 };
        wobble_anchors.push(Anchor::new([x, y], [0.0, 0.0], [0.0, 0.0], layer_core::authored::vector::AnchorKind::SMOOTH));
    }
    let wobbly = PathItem::new(
        ItemId(1),
        Arc::new(PathGeometry::new(vec![Subpath::new(&wobble_anchors, false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 6.0))])),
    );
    let left_line = stroked_line(2, &[[100.0, 280.0], [240.0, 280.0]], 6.0, None);
    let right_line = stroked_line(3, &[[260.0, 290.0], [400.0, 290.0]], 6.0, None);
    let (balloon_rec, text_rec, slots) = balloon_with_text(20, 21, 560.0, 260.0);

    let base = VectorObject::from_records(vec![
        Record::Path(wobbly),
        Record::Path(left_line),
        Record::Path(right_line),
        balloon_rec,
        text_rec,
    ]);
    let obj = VectorObject::with_slots(base.chunks().to_vec(), slots.into());
    let edit = s.engine.document().vector_object_edit(layer, obj).unwrap();
    s.layer_edit(edit).unwrap();

    invoke(&mut s, CommandId::CorrectLine);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 72.0 }).unwrap();
    s.dispatch(UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode: CorrectLineMode::Smooth } }).unwrap();
    correct_drag(&mut s, 10, ToolKind::Mouse, &[[130.0, 160.0], [210.0, 160.0], [290.0, 160.0]], 1.0);
    let after_smooth = s.engine.document().scene().vector_layer(layer).unwrap().path_item(ItemId(1)).unwrap().clone();
    let sub0 = &after_smooth.geometry.subpaths()[0];
    assert_eq!(sub0.anchor(0).point(), [100.0, 160.0]);
    assert_eq!(sub0.anchor(sub0.len() - 1).point(), [324.0, 160.0]);
    let max_dev = sub0
        .anchors()
        .filter(|a| a.point()[0] > 150.0 && a.point()[0] < 270.0)
        .map(|a| (a.point()[1] - 160.0).abs())
        .fold(0.0f64, f64::max);
    assert!(max_dev < 2.5, "Smooth reduces wobble on canvas, max_dev={max_dev}");

    s.dispatch(UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode: CorrectLineMode::Pinch } }).unwrap();
    let undo_before_pinch = s.engine.undo_len();
    let mut down = event(&s, 40, PenPhase::Down, 1.0);
    down.tool = ToolKind::Mouse;
    down.surface_position = surface_at(&s, [240.0, 280.0]);
    s.pen(down);
    s.frame(40 * 16_000_000, 41 * 16_000_000).unwrap();
    let mut mv = event(&s, 41, PenPhase::Move, 1.0);
    mv.tool = ToolKind::Mouse;
    mv.surface_position = surface_at(&s, [259.0, 289.5]);
    s.pen(mv);
    s.frame(41 * 16_000_000, 42 * 16_000_000).unwrap();

    let mut overlay = Vec::new();
    s.append_layer_overlay(&mut overlay);
    assert!(overlay.iter().any(|seg| seg.marker == layer_render::CursorSegment::BALL), "Pinch tip snap shows a dot overlay");

    let mut up = event(&s, 42, PenPhase::Up, 1.0);
    up.tool = ToolKind::Mouse;
    up.surface_position = surface_at(&s, [259.0, 289.5]);
    s.pen(up);
    s.frame(42 * 16_000_000, 43 * 16_000_000).unwrap();
    assert_eq!(s.engine.undo_len(), undo_before_pinch + 1);

    let after_snap = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert_eq!(after_snap.path_count(), 4, "Pinch tip snap keeps the two paths separate");
    let snapped_end = after_snap.path_item(ItemId(2)).unwrap().geometry.subpaths()[0].anchors().last().unwrap().point();
    assert!((snapped_end[0] - 260.0).abs() < 1e-2 && (snapped_end[1] - 290.0).abs() < 1e-2, "snapped to exact tip: {snapped_end:?}");
    assert_eq!(after_snap.path_item(ItemId(3)).unwrap().geometry.subpaths()[0].anchor(0).point(), [260.0, 290.0]);

    let balloon_before = after_snap.path_item(ItemId(20)).unwrap().clone();
    correct_drag(&mut s, 60, ToolKind::Mouse, &[[560.0, 215.0], [560.0, 195.0]], 1.0);
    let after_balloon = s.engine.document().scene().vector_layer(layer).unwrap();
    assert_eq!(after_balloon.path_item(ItemId(20)).unwrap(), &balloon_before, "Pinch skips balloon");
}

#[test]
fn correct_line_redraw_marks_joins_cancels_missed_join_and_supports_tapped_free_tip() {
    let (mut s, layer) = vector_session();
    let line = stroked_line(1, &[[100.0, 200.0], [420.0, 200.0]], 8.0, None);
    let (balloon_rec, text_rec, slots) = balloon_with_text(20, 21, 560.0, 320.0);
    let base = VectorObject::from_records(vec![Record::Path(line), balloon_rec, text_rec]);
    let obj = VectorObject::with_slots(base.chunks().to_vec(), slots.into());
    let edit = s.engine.document().vector_object_edit(layer, obj).unwrap();
    s.layer_edit(edit).unwrap();

    invoke(&mut s, CommandId::CorrectLine);
    s.dispatch(UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode: CorrectLineMode::Redraw } }).unwrap();

    let undo0 = s.engine.undo_len();
    correct_drag(&mut s, 10, ToolKind::Mouse, &[[180.0, 200.0], [240.0, 140.0], [320.0, 120.0]], 1.0);
    assert_eq!(s.engine.undo_len(), undo0, "missing second join without marked tip cancels and preserves tail");
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_item(ItemId(1)).unwrap().geometry.subpaths()[0].anchors().last().unwrap().point(), [420.0, 200.0]);

    let mut d = event(&s, 25, PenPhase::Down, 1.0);
    d.tool = ToolKind::Mouse;
    d.surface_position = surface_at(&s, [160.0, 200.0]);
    s.pen(d);
    s.frame(25 * 16_000_000, 26 * 16_000_000).unwrap();
    for (k, pt) in [[210.0, 160.0], [260.0, 160.0], [320.0, 200.0]].into_iter().enumerate() {
        let seq = 26 + k as u64;
        let mut mv = event(&s, seq, PenPhase::Move, 1.0);
        mv.tool = ToolKind::Mouse;
        mv.surface_position = surface_at(&s, pt);
        s.pen(mv);
        s.frame(seq * 16_000_000, (seq + 1) * 16_000_000).unwrap();
    }
    let mut overlay = Vec::new();
    s.append_layer_overlay(&mut overlay);
    let balls = overlay.iter().filter(|seg| seg.marker == layer_render::CursorSegment::BALL).count();
    assert_eq!(balls, 2, "Redraw marks both joins while active");
    let mut u = event(&s, 29, PenPhase::Up, 1.0);
    u.tool = ToolKind::Mouse;
    u.surface_position = surface_at(&s, [320.0, 200.0]);
    s.pen(u);
    s.frame(29 * 16_000_000, 30 * 16_000_000).unwrap();
    assert_eq!(s.engine.undo_len(), undo0 + 1);
    let p_joined = s.engine.document().scene().vector_layer(layer).unwrap().path_item(ItemId(1)).unwrap();
    assert!(p_joined.geometry.hull()[1] < 175.0, "joined redraw arches upward");

    correct_drag(&mut s, 40, ToolKind::Mouse, &[[420.0, 200.0]], 1.0);
    assert_eq!(s.engine.undo_len(), undo0 + 1, "tapping tip writes no undo step");
    let mut mark_overlay = Vec::new();
    s.append_layer_overlay(&mut mark_overlay);
    assert!(mark_overlay.iter().any(|seg| seg.marker == layer_render::CursorSegment::BALL), "tapped tip shows mark");

    correct_drag(&mut s, 45, ToolKind::Mouse, &[[420.0, 200.0]], 1.0);
    let mut unmark_overlay = Vec::new();
    s.append_layer_overlay(&mut unmark_overlay);
    assert!(unmark_overlay.iter().all(|seg| seg.marker != layer_render::CursorSegment::BALL), "second tap unmarks tip");

    correct_drag(&mut s, 50, ToolKind::Mouse, &[[420.0, 200.0]], 1.0);
    correct_drag(&mut s, 60, ToolKind::Mouse, &[[340.0, 200.0], [390.0, 170.0], [450.0, 140.0]], 1.0);
    assert_eq!(s.engine.undo_len(), undo0 + 2);
    let p_free = s.engine.document().scene().vector_layer(layer).unwrap().path_item(ItemId(1)).unwrap();
    let new_end = p_free.geometry.subpaths()[0].anchors().last().unwrap().point();
    assert!((new_end[0] - 450.0).abs() < 1.0 && (new_end[1] - 140.0).abs() < 1.0, "free finish moved tip to {new_end:?}");

    let balloon_before = s.engine.document().scene().vector_layer(layer).unwrap().path_item(ItemId(20)).unwrap().clone();
    correct_drag(&mut s, 80, ToolKind::Mouse, &[[520.0, 281.0], [560.0, 250.0], [600.0, 281.0]], 1.0);
    let after_b = s.engine.document().scene().vector_layer(layer).unwrap();
    assert_eq!(after_b.path_item(ItemId(20)).unwrap(), &balloon_before, "Redraw skips balloon");
}

fn crowded_paths(count: u64, width: f64, height: f64) -> (Vec<Record>, [f64; 2], [f64; 2]) {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut records = Vec::with_capacity(count as usize);
    let mut target_start = [0.0; 2];
    let mut target_end = [0.0; 2];
    let target_idx = count / 2;
    for i in 0..count {
        let start = [next() * width, next() * height];
        let angle = 0.4 + next() * 0.5;
        let len = 40.0 + next() * 180.0;
        let bend = -20.0 + next() * 40.0;
        let pts: Vec<[f64; 2]> = (0..4)
            .map(|k| {
                let t = f64::from(k) / 3.0;
                [
                    start[0] + angle.cos() * len * t - angle.sin() * bend * t * (1.0 - t) * 4.0,
                    start[1] + angle.sin() * len * t + angle.cos() * bend * t * (1.0 - t) * 4.0,
                ]
            })
            .collect();
        if i == target_idx {
            target_start = pts[0];
            target_end = pts[3];
        }
        let anchors: Vec<Anchor> = pts.iter().map(|&p| Anchor::corner(p)).collect();
        let mut stroke = Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 2.0 + next() * 4.0);
        stroke.profile = Some(Arc::new(
            WidthProfile::new(vec![
                WidthKnot::new(0, 0.0, 0.1, 0.1),
                WidthKnot::new(1, 0.5, 1.0, 1.0),
                WidthKnot::new(2, 1.0, 0.05, 0.05),
            ])
            .unwrap(),
        ));
        records.push(Record::Path(PathItem::new(
            ItemId(i + 1),
            Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])),
        )));
    }
    (records, target_start, target_end)
}

#[test]
fn correct_line_shares_untouched_chunks_on_crowded_layer() {
    let (mut s, layer) = vector_session();
    let (records, p0, p1) = crowded_paths(600, 1200.0, 800.0);
    let obj = VectorObject::from_records(records);
    let before_chunks = obj.chunks().to_vec();
    assert!(before_chunks.len() >= 3);
    let edit = s.engine.document().vector_object_edit(layer, obj).unwrap();
    s.layer_edit(edit).unwrap();

    invoke(&mut s, CommandId::CorrectLine);
    let mid = [(p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5];
    correct_drag(&mut s, 10, ToolKind::Mouse, &[p0, mid, p1], 1.0);

    let after = s.engine.document().scene().vector_layer(layer).unwrap();
    let shared = before_chunks
        .iter()
        .zip(after.chunks().iter())
        .filter(|(a, b)| a.id() == b.id())
        .count();
    assert!(shared >= before_chunks.len() - 1, "untouched chunks must stay shared: {shared}/{}", before_chunks.len());
}
