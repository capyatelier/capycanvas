fn vector_session() -> (UiSession<Recorder>, OccurrenceHandle) { vector_session_on(Platform::Gtk) }

#[test]
fn picking_a_tool_finishes_a_valid_path_draft_and_drops_an_incomplete_one() {
    for count in [1, 3] {
        let (mut s, layer) = vector_session();
        s.object_tool(LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline }).unwrap();
        for (i, at) in [[100., 100.], [300., 120.], [200., 300.]][..count].iter().enumerate() {
            let point = surface_at(&s, *at);
            press(&mut s, 10 + i as u64 * 5, &[point, point]);
        }
        assert!(s.vector_paths.drafting());
        invoke(&mut s, CommandId::Pencil);
        assert!(!s.vector_paths.drafting());
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), usize::from(count > 1));
    }
}

#[test]
fn explicit_path_finish_reports_a_locked_draft_and_implicit_finish_drops_it() {
    for explicit in [false, true] {
        let (mut s, layer) = vector_session();
        s.object_tool(LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline }).unwrap();
        for (i, at) in [[100., 100.], [300., 120.]].into_iter().enumerate() {
            let point = surface_at(&s, at);
            press(&mut s, 10 + i as u64 * 5, &[point, point]);
        }
        let doc = s.engine.document();
        let mut occurrence = doc.scene().occurrence(layer).unwrap().clone(); occurrence.locked = true;
        let edit = layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&doc.artwork.occurrences, layer, Some(occurrence)).unwrap());
        s.engine.apply_edit(edit).unwrap();
        let result = s.dispatch(UiAction::Invoke { command: if explicit { CommandId::FinishPath } else { CommandId::Pencil } });
        if explicit { assert_eq!(result.unwrap_err(), s.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).as_ref()); }
        else { result.unwrap(); }
        assert!(!s.vector_paths.drafting());
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), 0);
    }
}
fn vector_session_on(platform: Platform) -> (UiSession<Recorder>, OccurrenceHandle) {
    let mut s = session(platform);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    layer(&mut s, LayerAction::NewVector);
    let layer = s.engine.document().working.occurrence.unwrap();
    assert!(s.engine.document().scene().vector_layer(layer).is_some());
    (s, layer)
}
fn saved_settings(s: &UiSession<Recorder>) -> Option<crate::Settings> {
    s.state.requests.iter().rev().find_map(|r| match &r.kind { HostRequestKind::SaveSettings { settings } => Some((**settings).clone()), _ => None })
}
fn point_edit_session(platform: Platform) -> (UiSession<Recorder>, OccurrenceHandle) {
    use layer_core::authored::vector::*;
    let (mut s, layer) = vector_session_on(platform);
    let paths = [300., 700.].into_iter().enumerate().map(|(i, y)| {
        let geometry = PathGeometry::new(vec![Subpath::new(&[
            Anchor::new([100., y], [0.; 2], [100., -100.], AnchorKind::CORNER),
            Anchor::new([500., y], [-100., -100.], [0.; 2], AnchorKind::CORNER),
        ], false)]).unwrap();
        Record::Path(PathItem::new(ItemId(i as u64 + 1), Arc::new(geometry), Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 4.))]))))
    }).collect();
    let edit = s.engine.document().vector_object_edit(layer, VectorObject::from_records(paths)).unwrap();
    s.layer_edit(edit).unwrap();
    s.select_vector_items(layer, [ItemId(1)].into()).unwrap();
    (s, layer)
}

#[test]
fn vector_point_handles_belong_to_the_selected_paths_and_current_layer() {
    use layer_core::authored::vector::ItemId;
    for platform in Platform::ALL {
        let (mut s, layer) = point_edit_session(platform);
        invoke(&mut s, CommandId::EditPoints);
        let click = surface_at(&s, [100., 300.]);
        press(&mut s, 100, &[click, click]);
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(layer, [ItemId(2)].into()).unwrap();
        invoke(&mut s, CommandId::EditPoints);
        let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let points = [[200., 200.], [225., 175.], [250., 150.]].map(|p| surface_at(&s, p));
        press(&mut s, 300, &points);
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before, "{platform:?}: invisible handles cannot edit a deselected path");
        s.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
        let other = s.engine.document().working.occurrence.unwrap();
        let edit = s.engine.document().vector_object_edit(other, before.clone()).unwrap();
        s.layer_edit(edit).unwrap();
        let points = [[200., 200.], [225., 175.], [250., 150.]].map(|p| surface_at(&s, p));
        press(&mut s, 500, &points);
        assert_eq!(s.engine.document().scene().vector_layer(other).unwrap(), &before, "{platform:?}: local path IDs do not carry anchor selection between layers");
    }
}

#[test]
fn vector_point_undo_does_not_retarget_delete_and_unchanged_drags_add_no_history() {
    for platform in Platform::ALL {
        let (mut s, layer) = point_edit_session(platform);
        invoke(&mut s, CommandId::EditPoints);
        let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let checkpoint = s.engine.checkpoint();
        let points = [[100., 300.], [150., 350.], [100., 300.]].map(|p| surface_at(&s, p));
        press(&mut s, 100, &points);
        assert_eq!(s.engine.checkpoint(), checkpoint, "{platform:?}: returning an anchor adds no edit");
        let on_curve = surface_at(&s, [300., 225.]);
        press(&mut s, 200, &[on_curve, on_curve]);
        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::ClearSelected);
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before, "{platform:?}: Undo cannot transfer selected anchor indices to another anchor");
    }
}

#[test]
fn vector_point_drags_back_preserve_live_shapes_and_smooth_segments() {
    use layer_core::authored::vector::*;
    for shape in [ShapeKind::Rectangle { radii: [20.; 4] }, ShapeKind::Ellipse] {
        let (mut s, layer) = point_edit_session(Platform::Gtk);
        let object = s.engine.document().scene().vector_layer(layer).unwrap();
        let (position, path) = object.paths().next().unwrap();
        let path = path.with_shape(LiveShape { kind: shape, center: [300., 300.], size: [200., 160.], rotation: 0. }).unwrap();
        let edit = s.engine.document().vector_object_edit(layer, object.replace([(position, Some(Record::Path(path)))])).unwrap();
        s.layer_edit(edit).unwrap();
        invoke(&mut s, CommandId::EditPoints);
        let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let subpath = &before.paths().next().unwrap().1.geometry.subpaths()[0];
        for at in [subpath.anchor(0).point(), subpath.segment(0).point(0.5)] {
            let checkpoint = s.engine.checkpoint();
            let points = [at, [at[0] + 50., at[1] + 50.], at].map(|p| surface_at(&s, p));
            press(&mut s, 100, &points);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before, "a returned drag preserves the live shape and anchor kinds");
        }
    }
}

#[test]
fn vector_move_double_clicks_require_the_same_layer_and_location() {
    for platform in Platform::ALL {
        let (mut s, layer) = point_edit_session(platform);
        invoke(&mut s, CommandId::Move);
        let first = surface_at(&s, [200., 243.]);
        press(&mut s, 100, &[first, first]);
        let far = surface_at(&s, [400., 243.]);
        press(&mut s, 120, &[far, far]);
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move, "{platform:?}: distant clicks are not double-clicks");
        let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        s.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
        let other = s.engine.document().working.occurrence.unwrap();
        let edit = s.engine.document().vector_object_edit(other, object).unwrap();
        s.layer_edit(edit).unwrap();
        invoke(&mut s, CommandId::Move);
        press(&mut s, 130, &[far, far]);
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move, "{platform:?}: clicks on different layers are separate");
    }
}

#[test]
fn vector_transform_handles_leave_history_alone_when_returned() {
    let (mut s, layer) = point_edit_session(Platform::Gtk);
    invoke(&mut s, CommandId::Move);
    let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let checkpoint = s.engine.checkpoint();
    let frame = s.vector_frame().unwrap();
    let at = frame.unit.map([1., 1.]);
    let points = [at, [at[0] + 50., at[1] + 50.], at].map(|p| surface_at(&s, p));
    press(&mut s, 100, &points);
    assert_eq!(s.engine.checkpoint(), checkpoint);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before);
}

#[test]
fn rapid_vector_drags_remain_drags_on_every_platform() {
    for platform in Platform::ALL {
        for tool in [CommandId::Move, CommandId::EditPoints] {
            let (mut s, layer) = point_edit_session(platform);
            invoke(&mut s, tool);
            let start = if tool == CommandId::Move { [190.625, 243.75] } else { [100., 300.] };
            for (first, delta) in [(100, 0.), (120, 40.)] {
                let points = [[start[0] + delta, start[1] + delta], [start[0] + delta + 20., start[1] + delta + 20.], [start[0] + delta + 40., start[1] + delta + 40.]].map(|p| surface_at(&s, p));
                press(&mut s, first, &points);
            }
            let object = s.engine.document().scene().vector_layer(layer).unwrap();
            let anchor = object.paths().find(|(_, p)| p.id.0 == 1).unwrap().1.geometry.subpaths()[0].anchor(0);
            assert_eq!(anchor.point(), [180., 380.], "{platform:?} {tool:?}: both drags move");
            assert_eq!(anchor.out_handle(), [100., -100.], "{platform:?} {tool:?}: a drag does not retract handles");
        }
    }
}

#[test]
fn vector_path_handles_follow_the_release_back_to_the_anchor() {
    for platform in Platform::ALL {
        let (mut s, layer) = vector_session_on(platform);
        s.object_tool(LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline }).unwrap();
        let points = [[100., 100.], [200., 100.], [100., 100.]].map(|p| surface_at(&s, p));
        press(&mut s, 100, &points);
        let end = surface_at(&s, [100., 400.]);
        press(&mut s, 200, &[end, end]);
        invoke(&mut s, CommandId::FinishPath);
        let object = s.engine.document().scene().vector_layer(layer).unwrap();
        let first = object.paths().next().unwrap().1.geometry.subpaths()[0].anchor(0);
        assert_eq!((first.in_handle(), first.out_handle()), ([0.; 2], [0.; 2]), "{platform:?}: release at the anchor retracts handles");
    }
}
fn draw_line(s: &mut UiSession<Recorder>, first: u64, samples: u64) {
    for i in 0..samples {
        let phase = if i == 0 { PenPhase::Down } else if i + 1 == samples { PenPhase::Up } else { PenPhase::Move };
        let mut e = event(s, first + i, phase, 0.3 + 0.6 * (i as f32 / samples as f32 * 3.1).sin());
        e.surface_position.y += (i as f32 * 0.15).sin() * 60.;
        e.surface_position.x = 150. + i as f32 * 6.;
        s.pen(e);
        s.frame((first + i) * 10_000_000, (first + i) * 10_000_000).unwrap();
    }
}

#[test]
fn vector_layers_draw_fitted_lines_with_one_undo_step() {
    let (mut s, layer) = vector_session();
    let revision = s.engine.document().revision;
    draw_line(&mut s, 1, 80);
    let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert_eq!(object.path_count(), 1, "a pen stroke becomes one path");
    let (_, path) = object.paths().next().unwrap();
    let anchors = path.geometry.anchor_count();
    let stroke = path.style.strokes().next().unwrap();
    assert!((2..=8).contains(&anchors), "fitting keeps few anchors: {anchors}");
    assert!(stroke.profile.is_some(), "pressure becomes a width profile");
    assert_ne!(s.engine.document().revision, revision);
    assert_eq!(s.state.notice, None);
    draw_line(&mut s, 200, 40);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), 2);
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(5_000_000_000, 5_000_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), 1, "undo removes the last line only");
    s.dispatch(UiAction::Invoke { command: CommandId::Redo }).unwrap();
    s.frame(5_100_000_000, 5_100_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), 2);
}

#[test]
fn vector_lines_land_under_the_pen_on_moved_layers() {
    use layer_core::{Edit, authored::RecordChange};
    let (mut s, layer) = vector_session();
    let document = s.engine.document();
    let mut occurrence = document.scene().occurrence(layer).unwrap().clone();
    occurrence.offset = [40, -25];
    let edit = Edit::Occurrence(RecordChange::replace(&document.artwork.occurrences, layer, Some(occurrence)).unwrap());
    s.engine.apply_edit(edit).unwrap();
    let points: Vec<Point> = (0..=12).map(|i| surface_at(&s, [300. + f64::from(i) * 10., 200. + f64::from(i) * 5.])).collect();
    press(&mut s, 1, &points);
    let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let (_, path) = object.paths().next().unwrap();
    let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
    let anchors = path.geometry.subpaths()[0].to_vec();
    let [start, end] = [anchors[0].point(), anchors[anchors.len() - 1].point()].map(|[x, y]| [x + ox, y + oy]);
    assert!((start[0] - 300.).hypot(start[1] - 200.) < 1.5, "{start:?}");
    assert!((end[0] - 420.).hypot(end[1] - 260.) < 1.5, "{end:?}");
}

#[test]
fn sensor_corrections_reshape_only_the_live_vector_line() {
    let estimated = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
    let update = |sample: &PenEvent, pressure: f32| PenEvent { pressure, flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0), ..*sample };
    let line = |s: &UiSession<Recorder>, first: u64, from: [f64; 2]| -> Vec<PenEvent> {
        (0..40u64).map(|i| {
            let phase = if i == 0 { PenPhase::Down } else if i == 39 { PenPhase::Up } else { PenPhase::Move };
            PenEvent { surface_position: surface_at(s, [from[0] + i as f64 * 6., from[1]]), flags: estimated, ..event(s, first + i, phase, 0.15) }
        }).collect()
    };
    let draw = |s: &mut UiSession<Recorder>, events: &[PenEvent], live: bool, clock: &mut u64| {
        for (i, e) in events.iter().enumerate() {
            s.pen(*e);
            if live && i > 0 { s.pen(update(&events[i - 1], 0.9)); }
            *clock += 10_000_000;
            s.frame(*clock, *clock).unwrap();
        }
    };
    let late = |s: &mut UiSession<Recorder>, events: &[PenEvent], clock: &mut u64| {
        for e in events {
            s.pen(update(e, 0.5));
            *clock += 10_000_000;
            s.frame(*clock, *clock).unwrap();
        }
    };
    let width = |s: &UiSession<Recorder>, layer| {
        let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        object.paths().next().map(|(_, path)| path.style.strokes().next().unwrap().width)
    };
    let mut clock = 0;
    let (mut reference, reference_layer) = vector_session();
    let events = line(&reference, 1, [150., 300.]);
    draw(&mut reference, &events, false, &mut clock);
    let (mut s, layer) = vector_session();
    let events = line(&s, 1, [150., 300.]);
    clock = 0;
    draw(&mut s, &events, true, &mut clock);
    assert!(width(&s, layer).unwrap() > width(&reference, reference_layer).unwrap() * 2., "live updates reshape the line before it commits");
    let committed = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let checkpoint = s.engine.checkpoint();
    late(&mut s, &events, &mut clock);
    invoke(&mut s, CommandId::Move);
    late(&mut s, &events, &mut clock);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &committed, "a committed path ignores later updates");
    assert_eq!(s.engine.checkpoint(), checkpoint);
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(clock + 10_000_000, clock + 10_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), 0, "the line is one undo step");
    late(&mut s, &events, &mut clock);
    assert!(s.engine.can_redo(), "a stale update keeps Redo");
    s.dispatch(UiAction::Invoke { command: CommandId::Redo }).unwrap();
    s.frame(clock + 20_000_000, clock + 20_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &committed);

    let first = committed.paths().next().unwrap().1.clone();
    let [_, end] = first.open_ends().unwrap();
    let on = surface_at(&s, first.geometry.subpaths()[0].anchor(0).point());
    press(&mut s, 200, &[on, on]);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    let continuation = line(&s, 300, end);
    clock = clock.max(3_000_000_000);
    draw(&mut s, &continuation, false, &mut clock);
    let continued = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert_eq!(continued.path_count(), 1, "the line continues the selected path");
    let checkpoint = s.engine.checkpoint();
    late(&mut s, &continuation, &mut clock);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &continued, "a continued path ignores later updates");
    assert_eq!(s.engine.checkpoint(), checkpoint);
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(clock + 10_000_000, clock + 10_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().paths().next().unwrap().1, &first, "one undo step restores the line");
}

#[test]
fn vector_line_previews_reach_predicted_samples_without_drawing_them() {
    let (mut s, layer) = vector_session_on(Platform::Android);
    s.set_platform_prediction_available(true);
    s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.06 }).unwrap();
    let farthest = |path: &layer_core::authored::vector::PathItem, axis: usize, sign: f64| path.geometry.subpaths()[0].to_vec().iter().map(|anchor| anchor.point()[axis] * sign).fold(f64::MIN, f64::max) * sign;
    let document = |s: &UiSession<Recorder>, point: Point| { let p = s.state.camera.input_transform().map(point); [f64::from(p.x), f64::from(p.y)] };
    let (mut real, mut predicted_reach) = ([0.; 2], [0.; 2]);
    for i in 0..30u64 {
        let mut e = event(&s, i + 1, if i == 0 { PenPhase::Down } else { PenPhase::Move }, 0.6);
        e.surface_position.x = 150. + i as f32 * 6.;
        s.pen(e);
        let mut predicted = PenEvent { sequence: e.sequence + 1_000, timestamp_ns: e.timestamp_ns + 10_000_000, flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::PREDICTED.0), ..e };
        predicted.surface_position.x += 6.;
        predicted.surface_position.y -= if i >= 20 { 6. } else { 0. };
        if i > 0 { s.pen(predicted); }
        s.frame(e.timestamp_ns, predicted.timestamp_ns).unwrap();
        real = document(&s, e.surface_position);
        predicted_reach = document(&s, predicted.surface_position);
    }
    let preview = &s.engine.backend().vector_preview.as_ref().expect("the line is previewed").paths[0];
    let shown = [farthest(preview, 0, 1.), farthest(preview, 1, -1.)];
    assert!(shown[0] > real[0] + (predicted_reach[0] - real[0]) * 0.5, "the preview reaches ahead: {shown:?} vs {real:?}..{predicted_reach:?}");
    assert!(shown[1] < real[1] + (predicted_reach[1] - real[1]) * 0.5, "the preview turns with the platform prediction: {shown:?} vs {real:?}..{predicted_reach:?}");
    let up = PenEvent { phase: PenPhase::Up, ..event(&s, 31, PenPhase::Up, 0.6) };
    s.pen(PenEvent { surface_position: Point { x: 150. + 29. * 6., y: 300. }, ..up });
    s.frame(up.timestamp_ns, up.timestamp_ns).unwrap();
    let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let (_, path) = object.paths().next().unwrap();
    let drawn = [farthest(path, 0, 1.), farthest(path, 1, -1.)];
    assert!((drawn[0] - real[0]).abs() < 1. && (drawn[1] - real[1]).abs() < 0.5, "the drawn line ends at the pen: {drawn:?} vs {real:?}");
    assert!(s.engine.backend().vector_preview.is_none());
}

pub(super) fn surface_at(s: &UiSession<Recorder>, doc: [f64; 2]) -> Point {
    let [a, b, c, d, x, y] = s.state.camera.view().document_to_surface;
    let [px, py] = doc.map(|v| v as f32);
    Point { x: a * px + c * py + x, y: b * px + d * py + y }
}
fn press(s: &mut UiSession<Recorder>, first: u64, points: &[Point]) {
    for (i, point) in points.iter().enumerate() {
        let phase = if i == 0 { PenPhase::Down } else if i + 1 == points.len() { PenPhase::Up } else { PenPhase::Move };
        let mut e = event(s, first + i as u64, phase, 0.5);
        e.surface_position = *point;
        s.pen(e);
        s.frame((first + i as u64) * 10_000_000, (first + i as u64) * 10_000_000).unwrap();
    }
}

#[test]
fn the_eraser_cuts_or_removes_vector_paths_in_one_undo_step() {
    let (mut s, layer) = vector_session();
    let prohibited = |s: &mut UiSession<Recorder>| { s.cursor_input(Some(event(s, 1, PenPhase::Hover, 0.))); s.canvas_cursor().is_some_and(|c| c.segments.iter().any(|segment| segment.marker == 6.)) };
    assert!(!prohibited(&mut s), "G-Pen draws on a vector layer");
    let revision = |s: &UiSession<Recorder>| s.state.layers.iter().find(|row| row.id == occurrence_token(layer)).unwrap().paint_revision;
    let before = revision(&s);
    draw_line(&mut s, 1, 30);
    assert_ne!(revision(&s), before, "a new path refreshes the layer thumbnail");
    let drawn = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let subpath = &drawn.paths().next().unwrap().1.geometry.subpaths()[0];
    let middle = subpath.segment(subpath.segment_count() / 2).point(0.5);
    invoke(&mut s, CommandId::Eraser);
    s.dispatch(UiAction::SetBrushSize { value: 8. }).unwrap();
    assert!(!prohibited(&mut s), "the eraser works on vector layers");
    let modes: Vec<_> = s.state.tool_panels.tools.subtools.iter().take(3).map(|item| (item.action.clone(), item.selected)).collect();
    assert_eq!(modes, [CommandId::EraseTouchedPart, CommandId::EraseWholePaths, CommandId::EraseToIntersection].map(|command| (UiAction::Invoke { command }, command == CommandId::EraseTouchedPart)), "the eraser modes lead the tool panel");
    let across = |s: &UiSession<Recorder>| [-40., 0., 40.].map(|dy| surface_at(s, [middle[0], middle[1] + dy]));
    let points = across(&s);
    press(&mut s, 100, &points);
    let cut = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert_eq!(cut.path_count(), 2, "Touched Part splits the line where the eraser crosses it");
    assert_eq!(s.state.notice, None);
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(5_000_000_000, 5_000_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &drawn, "one undo step restores the line");
    invoke(&mut s, CommandId::EraseWholePaths);
    assert_eq!(s.state.settings.vector_eraser, crate::settings::VectorEraser::WholePaths);
    let points = across(&s);
    press(&mut s, 200, &points);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), 0, "Whole Path removes the touched line");
}

#[test]
fn move_tool_selects_drags_and_deletes_vector_paths() {
    let (mut s, layer) = vector_session();
    draw_line(&mut s, 1, 40);
    draw_line(&mut s, 200, 40);
    let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let (front, back) = { let mut paths = object.paths().map(|(_, p)| p.clone()); (paths.next().unwrap(), paths.next().unwrap()) };
    invoke(&mut s, CommandId::Move);
    let on_front = front.geometry.subpaths()[0].anchor(0).point();
    let start = surface_at(&s, on_front);
    let revision = s.engine.document().revision;
    press(&mut s, 400, &[start, Point { x: start.x + 20., y: start.y }, Point { x: start.x + 40., y: start.y + 10. }]);
    let selected = s.engine.document().working.vector_items.clone().expect("pressing a path selects it");
    assert_eq!(*selected.items, [front.id].into());
    let moved = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let delta = |id: layer_core::authored::vector::ItemId| { let p = moved.record(moved.find(id).unwrap()).unwrap().path().unwrap().geometry.subpaths()[0].anchor(0).point(); let q = if id == front.id { on_front } else { back.geometry.subpaths()[0].anchor(0).point() }; [p[0] - q[0], p[1] - q[1]] };
    let scale = f64::from(s.state.camera.input_transform().surface_to_document[0]);
    let grid = 0.5 / layer_core::authored::vector::GRID;
    assert!((delta(front.id)[0] - 40. * scale).abs() <= grid && (delta(front.id)[1] - 10. * scale).abs() <= grid, "{:?}", delta(front.id));
    assert_eq!(delta(back.id), [0., 0.], "other paths stay");
    assert_eq!(moved.path_count(), 2);
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(6_000_000_000, 6_000_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &object, "one undo step restores the move");
    assert!(s.engine.document().revision > revision);
    let empty = surface_at(&s, [3000., 2000.]);
    press(&mut s, 500, &[empty, empty]);
    assert!(s.engine.document().working.vector_items.is_none(), "a click on empty canvas clears the selection");
    let [x0, y0, x1, y1] = back.bounds();
    let corners = [surface_at(&s, [x0 - 5., y0 - 5.]), surface_at(&s, [x1 + 5., y1 + 5.])];
    press(&mut s, 600, &corners);
    let marquee = s.engine.document().working.vector_items.clone().expect("a marquee selects enclosed paths");
    assert!(marquee.items.contains(&back.id));
    invoke(&mut s, CommandId::ClearSelected);
    let left = s.engine.document().scene().vector_layer(layer).unwrap();
    assert!(left.find(back.id).is_none() && left.path_count() == 2 - marquee.items.len());
    assert!(s.engine.document().working.vector_items.is_none());
}

#[test]
fn arrange_commands_restack_selected_paths_one_step_at_a_time() {
    let (mut s, layer) = vector_session();
    for first in [1, 100, 200] { draw_line(&mut s, first, 30); }
    let order = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().paths().map(|(_, p)| p.id).collect::<Vec<_>>();
    let drawn = order(&s);
    invoke(&mut s, CommandId::Move);
    assert!(!s.command(CommandId::BringToFront).enabled, "arranging needs selected paths");
    let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let at = surface_at(&s, object.paths().next().unwrap().1.geometry.subpaths()[0].anchor(0).point());
    press(&mut s, 300, &[at, at]);
    assert_eq!(s.engine.document().working.vector_items.as_ref().map(|selection| (*selection.items).clone()), Some([drawn[0]].into()), "a click picks the front path");
    assert!(s.command(CommandId::BringToFront).enabled);
    assert!(s.state.tool_actions.iter().any(|action| action.command == CommandId::SendToBack), "the Move tool offers arranging");
    invoke(&mut s, CommandId::SendBackward);
    assert_eq!(order(&s), [drawn[1], drawn[0], drawn[2]]);
    invoke(&mut s, CommandId::SendToBack);
    assert_eq!(order(&s), [drawn[1], drawn[2], drawn[0]]);
    invoke(&mut s, CommandId::BringToFront);
    assert_eq!(order(&s), drawn);
    invoke(&mut s, CommandId::BringForward);
    assert_eq!(order(&s), drawn, "the front path stays in front");
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(2_000_000_000, 2_000_000_000).unwrap();
    assert_eq!(order(&s), [drawn[1], drawn[2], drawn[0]], "each arrange is one undo step");
}

#[test]
fn figure_shapes_on_vector_layers_become_selected_editable_paths() {
    use layer_core::authored::vector::{Cap, Join, PaintEntry, ShapeKind};
    let (mut s, layer) = vector_session();
    let prohibited = |s: &mut UiSession<Recorder>| { s.cursor_input(Some(event(s, 1, PenPhase::Hover, 0.))); s.canvas_cursor().is_some_and(|c| c.segments.iter().any(|segment| segment.marker == 6.)) };
    let drag = |s: &mut UiSession<Recorder>, first: u64, from: [f64; 2], to: [f64; 2]| { let points = [surface_at(s, from), surface_at(s, [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5]), surface_at(s, to)]; press(s, first, &points); };
    let front = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().paths().next().map(|(_, p)| p.clone());
    for (shape, paint, first) in [(FigureShape::Rectangle, FigurePaint::Both, 100), (FigureShape::Ellipse, FigurePaint::Fill, 200), (FigureShape::Line, FigurePaint::Outline, 300), (FigureShape::Polygon, FigurePaint::Outline, 400), (FigureShape::Star, FigurePaint::Fill, 500)] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape, paint } } }).unwrap();
        assert!(!prohibited(&mut s), "{shape:?} works on a vector layer");
        drag(&mut s, first, [100., 120.], [260., 200.]);
        let path = front(&s).expect("the figure becomes a path");
        assert_eq!(s.engine.document().working.vector_items.as_ref().map(|selection| (*selection.items).clone()), Some([path.id].into()), "the new path is selected");
        let [x0, y0, x1, y1] = path.geometry.hull();
        let spans = (x0 - 100.).abs() < 1e-3 && (x1 - 260.).abs() < 1e-3 && (y1 - 200.).abs() < 1e-3 || matches!(shape, FigureShape::Polygon | FigureShape::Star) && x0 >= 100. && x1 <= 260. && y1 <= 200.;
        assert!((y0 - 120.).abs() < 1e-3 && spans, "{shape:?} spans the drag: {:?}", path.geometry.hull());
        match shape {
            FigureShape::Rectangle => {
                assert!(matches!(path.shape.as_deref(), Some(layer_core::authored::vector::LiveShape { kind: ShapeKind::Rectangle { .. }, .. })));
                assert!(matches!(path.style.entries[..], [PaintEntry::Fill(_), PaintEntry::Stroke(ref s)] if s.join == Join::Miter), "Both fills below the outline");
            }
            FigureShape::Ellipse => {
                assert!(matches!(path.shape.as_deref(), Some(layer_core::authored::vector::LiveShape { kind: ShapeKind::Ellipse, .. })));
                assert!(matches!(path.style.entries[..], [PaintEntry::Fill(_)]));
            }
            FigureShape::Polygon => assert!(matches!(path.shape.as_deref(), Some(layer_core::authored::vector::LiveShape { kind: ShapeKind::Polygon { corners: 5 }, .. })) && path.geometry.anchor_count() == 5),
            FigureShape::Star => assert!(matches!(path.shape.as_deref(), Some(layer_core::authored::vector::LiveShape { kind: ShapeKind::Star { points: 5, .. }, .. })) && path.geometry.anchor_count() == 10),
            FigureShape::Line | FigureShape::Path => assert!(path.shape.is_none() && matches!(path.style.entries[..], [PaintEntry::Stroke(ref s)] if s.cap == Cap::Round)),
        }
    }
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), 5);
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(9_000_000_000, 9_000_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), 4, "each figure is one undo step");
}

#[test]
fn move_tool_nudges_duplicates_and_copies_paths() {
    let (mut s, layer) = vector_session();
    draw_line(&mut s, 1, 30);
    let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let start = |s: &UiSession<Recorder>, id| { let o = object(s); o.record(o.find(id).unwrap()).unwrap().path().unwrap().geometry.subpaths()[0].anchor(0).point() };
    let id = object(&s).paths().next().unwrap().1.id;
    let origin = start(&s, id);
    invoke(&mut s, CommandId::Move);
    let at = surface_at(&s, origin);
    press(&mut s, 100, &[at, at]);
    let nudge = |s: &mut UiSession<Recorder>, shift: bool| for pressed in [true, false] {
        s.input(UiInput::Key { latin: None, key: "arrowright".into(), pressed, repeat: false, modifiers: Modifiers { shift, ..Modifiers::default() }, editing: false, divider: None }).unwrap();
    };
    nudge(&mut s, false);
    nudge(&mut s, true);
    assert_eq!(start(&s, id), [origin[0] + 11., origin[1]], "arrows nudge by one pixel, ten with Shift");
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(2_000_000_000, 2_000_000_000).unwrap();
    assert_eq!(start(&s, id), [origin[0] + 1., origin[1]], "each nudge is one undo step");

    let middle = |s: &UiSession<Recorder>, id| { let o = object(s); let subpath = &o.record(o.find(id).unwrap()).unwrap().path().unwrap().geometry.subpaths()[0]; subpath.segment(subpath.segment_count() / 2).point(0.5) };
    let at = surface_at(&s, middle(&s, id));
    s.interaction.modifiers = Modifiers { alt: true, ..Modifiers::default() };
    press(&mut s, 200, &[at, Point { x: at.x + 10., y: at.y }, Point { x: at.x + 30., y: at.y + 20. }]);
    s.interaction.modifiers = Modifiers::default();
    let copied = object(&s);
    assert_eq!(copied.path_count(), 2, "Alt-drag leaves the original and drags a copy");
    assert_eq!(start(&s, id), [origin[0] + 1., origin[1]], "the original stays");
    let copy = *s.engine.document().working.vector_items.as_ref().unwrap().items.iter().next().unwrap();
    assert_ne!(copy, id, "the copy is selected");
    assert_eq!(copied.paths().next().unwrap().1.id, copy, "the copy is in front");
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(3_000_000_000, 3_000_000_000).unwrap();
    assert_eq!(object(&s).path_count(), 1, "one undo removes the dragged copy");

    let at = surface_at(&s, middle(&s, id));
    press(&mut s, 300, &[at, at]);
    let request = |s: &UiSession<Recorder>| s.state.requests.iter().find_map(|r| match &r.kind { HostRequestKind::Document { request } => Some((r.id, request.clone())), _ => None }).unwrap().0;
    let copy_clip = |s: &mut UiSession<Recorder>, command| {
        invoke(s, command);
        let id = request(s);
        let capture = s.capture_clipboard(id).unwrap();
        let extent = [capture.crop[2], capture.crop[3]];
        let clip = capture.finish("paths".into(), layer_core::color::source::rgba8_source(extent, |_, _| [0; 4]), vec![]).unwrap();
        s.complete_document_request(id, Ok(true)).unwrap();
        clip
    };
    let clip = copy_clip(&mut s, CommandId::Copy);
    assert!(clip.layers.as_ref().is_some_and(|layers| layers.paths && layers.scene.view().vector_layer(layers.roots[0]).unwrap().path_count() == 1));
    s.paste_clip(&clip, PasteMode::InPlace).unwrap();
    let pasted = object(&s);
    assert_eq!(pasted.path_count(), 2, "pasting onto a vector layer adds the paths");
    let new = *s.engine.document().working.vector_items.as_ref().unwrap().items.iter().next().unwrap();
    assert_ne!(new, id);
    assert_eq!(start(&s, new), start(&s, id), "Paste in Place keeps the position");
    copy_clip(&mut s, CommandId::Cut);
    assert_eq!(object(&s).path_count(), 1, "Cut removes the selected paths");
    assert!(object(&s).find(new).is_none());
    s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
    s.paste_clip(&clip, PasteMode::InPlace).unwrap();
    let pasted_layer = s.engine.document().working.occurrence.unwrap();
    assert_ne!(pasted_layer, layer);
    assert_eq!(s.engine.document().scene().vector_layer(pasted_layer).map(|o| o.path_count()), Some(1), "pasting elsewhere makes a vector layer");
}

#[test]
fn move_leave_copy_duplicates_vector_items_and_restores_on_cancel_or_error() {
    use layer_core::authored::vector::ItemId;
    let mut s = typing_session();
    layer(&mut s, LayerAction::NewVector);
    let vec_layer = s.engine.document().working.occurrence.unwrap();
    put_paths(&mut s, vec_layer, vec![
        straight(1, &[[100., 200.], [260., 200.]], false),
        straight(2, &[[100., 340.], [260., 340.]], false),
        straight(3, &[[420., 200.], [580., 200.]], false),
        straight(4, &[[420., 340.], [580., 340.]], false),
    ]);
    let obj = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(vec_layer).unwrap().clone();
    let p0 = |s: &UiSession<Recorder>, id: ItemId| obj(s).path_item(id).unwrap().geometry.subpaths()[0].anchor(0).point();
    let selected = |s: &UiSession<Recorder>| s.selected_vector_items().map(|v| (*v.items).clone());
    let drag_pts = |s: &mut UiSession<Recorder>, t: u64, from: [f64; 2], to: [f64; 2]| {
        let a = surface_at(s, from);
        let m = surface_at(s, [0.5 * (from[0] + to[0]), 0.5 * (from[1] + to[1])]);
        let b = surface_at(s, to);
        press(s, t, &[a, m, b]);
    };

    invoke(&mut s, CommandId::Move);
    for (i, (leave_copy, alt_held, expects_copy)) in [(false, false, false), (true, false, true), (false, true, true), (true, true, false)].into_iter().enumerate() {
        if s.operation.leave_copy != leave_copy { invoke(&mut s, CommandId::MoveLeaveCopy); }
        let before = obj(&s);
        let steps = s.engine.undo_len();
        let a = surface_at(&s, [180., 200.]);
        let b = surface_at(&s, [220., 230.]);
        s.interaction.modifiers = Modifiers { alt: alt_held, ..Modifiers::default() };
        let mut down = event(&s, 10 + i as u64 * 10, PenPhase::Down, 0.5);
        down.surface_position = a;
        s.pen(down);
        s.interaction.modifiers = Modifiers { alt: !alt_held, ..Modifiers::default() };
        let mut mv = event(&s, 11 + i as u64 * 10, PenPhase::Move, 0.5);
        mv.surface_position = b;
        s.pen(mv);
        let mut up = event(&s, 12 + i as u64 * 10, PenPhase::Up, 0.5);
        up.surface_position = b;
        s.pen(up);
        s.interaction.modifiers = Modifiers::default();
        assert_eq!(s.engine.undo_len(), steps + 1, "{leave_copy}/{alt_held}: one undo step");
        if expects_copy {
            assert_eq!(obj(&s).path_count(), before.path_count() + 1, "{leave_copy}/{alt_held}: leaves original and copies");
            assert_eq!(p0(&s, ItemId(1)), [100., 200.], "{leave_copy}/{alt_held}: original stays put");
            let copy = *selected(&s).unwrap().iter().next().unwrap();
            assert_ne!(copy, ItemId(1));
        } else {
            assert_eq!(obj(&s).path_count(), before.path_count(), "{leave_copy}/{alt_held}: moves without copying");
            assert!((p0(&s, ItemId(1))[0] - 140.).abs() < 1.5);
        }
        invoke(&mut s, CommandId::Undo);
        assert_eq!(obj(&s), before, "{leave_copy}/{alt_held}: undo restores");
    }

    if !s.operation.leave_copy { invoke(&mut s, CommandId::MoveLeaveCopy); }
    let before = obj(&s);
    let steps = s.engine.undo_len();
    let click = surface_at(&s, [180., 200.]);
    press(&mut s, 100, &[click, click]);
    assert_eq!((obj(&s), s.engine.undo_len(), selected(&s)), (before.clone(), steps, Some([ItemId(1)].into())), "click without drag with Leave Copy on selects with no copy or undo");

    let on_first = surface_at(&s, [140., 200.]);
    let wobbled = Point { x: on_first.x + 1., y: on_first.y };
    if s.operation.leave_copy { invoke(&mut s, CommandId::MoveLeaveCopy); }
    s.select_vector_items(vec_layer, [ItemId(1), ItemId(2)].into()).unwrap();
    let mut down = event(&s, 104, PenPhase::Down, 0.5);
    down.surface_position = on_first;
    s.pen(down);
    let mut mv = event(&s, 105, PenPhase::Move, 0.5);
    mv.surface_position = wobbled;
    s.pen(mv);
    assert!(s.engine.backend().vector_motion.as_ref().is_some_and(|m| m.transform.0[4] > 0.), "normal multi-selection drag previews from the first pixel");
    let mut cancel = event(&s, 106, PenPhase::Cancel, 0.5);
    cancel.surface_position = wobbled;
    s.pen(cancel);

    for (idx, (leave_copy, alt_held, expects_narrow)) in [(true, false, true), (false, true, false)].into_iter().enumerate() {
        if s.operation.leave_copy != leave_copy { invoke(&mut s, CommandId::MoveLeaveCopy); }
        s.select_vector_items(vec_layer, [ItemId(1), ItemId(2)].into()).unwrap();
        s.interaction.modifiers = Modifiers { alt: alt_held, ..Modifiers::default() };
        press(&mut s, 110 + idx as u64 * 10, &[on_first, wobbled, wobbled]);
        s.interaction.modifiers = Modifiers::default();
        let expect = if expects_narrow { [ItemId(1)].into() } else { [ItemId(1), ItemId(2)].into() };
        assert_eq!(selected(&s), Some(expect), "{leave_copy}/{alt_held}: 1 px wobble on multi-selection keeps selection rule");
        assert_eq!((obj(&s), s.engine.undo_len()), (before.clone(), steps), "{leave_copy}/{alt_held}: 1 px wobble leaves no copy or undo");
    }
    if !s.operation.leave_copy { invoke(&mut s, CommandId::MoveLeaveCopy); }

    let p2 = surface_at(&s, [140., 340.]);
    press(&mut s, 130, &[p2, p2]);
    press(&mut s, 140, &[p2, p2]);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints, "double-click with Leave Copy on opens Edit Points");
    assert_eq!((obj(&s), s.engine.undo_len()), (before.clone(), steps));
    invoke(&mut s, CommandId::Move);

    s.select_vector_items(vec_layer, [ItemId(1), ItemId(2)].into()).unwrap();
    let steps = s.engine.undo_len();
    drag_pts(&mut s, 150, [140., 200.], [190., 240.]);
    assert_eq!((obj(&s).path_count(), s.engine.undo_len()), (6, steps + 1), "dragging several items copies all in one step");
    invoke(&mut s, CommandId::Undo);

    s.select_vector_items(vec_layer, [ItemId(3), ItemId(4)].into()).unwrap();
    invoke(&mut s, CommandId::GroupObjects);
    let group_id = *selected(&s).unwrap().iter().next().unwrap();
    let before_group_drag = obj(&s);
    let steps = s.engine.undo_len();
    drag_pts(&mut s, 170, [460., 200.], [510., 240.]);
    assert_eq!((obj(&s).path_count(), s.engine.undo_len()), (6, steps + 1), "dragging a group copies it in one step");
    assert_ne!(selected(&s), Some([group_id].into()));
    invoke(&mut s, CommandId::Undo);
    assert_eq!(obj(&s), before_group_drag);

    let g_pt = surface_at(&s, [460., 200.]);
    press(&mut s, 190, &[g_pt, g_pt]);
    press(&mut s, 200, &[g_pt, g_pt]);
    assert_eq!(s.vector_group_scope(vec_layer), vec![group_id], "double-click enters group with Leave Copy on");
    let steps = s.engine.undo_len();
    drag_pts(&mut s, 210, [460., 200.], [500., 230.]);
    assert_eq!((obj(&s).path_count(), s.engine.undo_len()), (5, steps + 1), "dragging inside opened group copies inside it");
    let copied_in_group = *selected(&s).unwrap().iter().next().unwrap();
    assert_eq!(obj(&s).parent_of(copied_in_group), Some(Some(group_id)));
    invoke(&mut s, CommandId::Undo);
    s.leave_vector_group().unwrap();

    s.select_vector_items(vec_layer, [ItemId(1)].into()).unwrap();
    let frame = s.vector_frame().unwrap();
    let corner = frame.unit.map([1., 1.]);
    let steps = s.engine.undo_len();
    drag_pts(&mut s, 230, corner, [corner[0] + 40., corner[1] + 20.]);
    assert_eq!((obj(&s).path_count(), s.engine.undo_len()), (4, steps + 1), "corner handle scales without copying");
    invoke(&mut s, CommandId::Undo);

    let before_nudge = obj(&s);
    for pressed in [true, false] {
        s.input(UiInput::Key { latin: None, key: "arrowright".into(), pressed, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    }
    assert_eq!(obj(&s).path_count(), before_nudge.path_count(), "arrow keys nudge without copying when Leave Copy is on");
    assert!((p0(&s, ItemId(1))[0] - 101.).abs() < 1e-4);
    invoke(&mut s, CommandId::Undo);

    let before_cancel = obj(&s);
    let steps = s.engine.undo_len();
    for (idx, how) in ["escape", "cancel", "blur"].into_iter().enumerate() {
        let a = surface_at(&s, [140., 200.]);
        let b = surface_at(&s, [210., 250.]);
        let mut down = event(&s, 300 + idx as u64 * 10, PenPhase::Down, 0.5);
        down.surface_position = a;
        s.pen(down);
        let mut mv = event(&s, 301 + idx as u64 * 10, PenPhase::Move, 0.5);
        mv.surface_position = b;
        s.pen(mv);
        assert_eq!(obj(&s).path_count(), before_cancel.path_count() + 1, "{how}: copy is previewed mid-drag");
        match how {
            "escape" => { s.input(UiInput::Key { latin: None, key: "escape".into(), pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap(); }
            "cancel" => { let mut c = event(&s, 302 + idx as u64 * 10, PenPhase::Cancel, 0.5); c.surface_position = b; s.pen(c); }
            _ => { s.input(UiInput::Blur).unwrap(); }
        }
        assert_eq!((obj(&s), s.engine.undo_len()), (before_cancel.clone(), steps), "{how} restores drawing with no copy");
    }

    for lock_action in [LayerAction::Lock { id: occurrence_token(vec_layer), value: true }, LayerAction::PositionLock { id: occurrence_token(vec_layer), value: true }] {
        layer(&mut s, lock_action);
        let steps = s.engine.undo_len();
        drag_pts(&mut s, 360, [140., 200.], [200., 240.]);
        assert_eq!((obj(&s), s.engine.undo_len()), (before_cancel.clone(), steps), "locked layer refuses Leave Copy drag");
        layer(&mut s, LayerAction::Lock { id: occurrence_token(vec_layer), value: false });
        layer(&mut s, LayerAction::PositionLock { id: occurrence_token(vec_layer), value: false });
    }

    invoke(&mut s, CommandId::Text);
    let t_pt = surface_at(&s, [200., 500.]);
    press(&mut s, 400, &[t_pt, t_pt]);
    lay_out(&mut s);
    write(&mut s, "Hello");
    text(&mut s, TextAction::Done);
    let text_layer = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::Move);
    let t_before = s.engine.document().scene().vector_layer(text_layer).unwrap().clone();
    let t_id = saved_texts(&s)[0].1;
    let t_b = t_before.item_bounds(t_id).unwrap();
    let t_mid = [0.5 * (t_b[0] + t_b[2]), 0.5 * (t_b[1] + t_b[3])];
    let t_steps = s.engine.undo_len();
    let t_at = surface_at(&s, t_mid);
    let t_wobble = Point { x: t_at.x + 1., y: t_at.y };
    for (idx, (leave_copy, alt_held)) in [(true, false), (false, true)].into_iter().enumerate() {
        if s.operation.leave_copy != leave_copy { invoke(&mut s, CommandId::MoveLeaveCopy); }
        for (sub, preselect) in [false, true].into_iter().enumerate() {
            let init = if preselect { [t_id].into() } else { std::collections::BTreeSet::new() };
            s.select_vector_items(text_layer, init).unwrap();
            s.interaction.modifiers = Modifiers { alt: alt_held, ..Modifiers::default() };
            press(&mut s, 410 + (idx * 2 + sub) as u64 * 100, &[t_at, t_wobble, t_wobble]);
            s.interaction.modifiers = Modifiers::default();
            assert_eq!(s.selected_vector_items().map(|v| (*v.items).clone()), Some([t_id].into()), "{leave_copy}/{alt_held}/{preselect}: text selected");
            assert_eq!(s.engine.document().scene().vector_layer(text_layer).unwrap(), &t_before, "{leave_copy}/{alt_held}/{preselect}: 1 px wobble leaves text unchanged");
            assert_eq!((saved_texts(&s).len(), s.engine.undo_len()), (1, t_steps), "{leave_copy}/{alt_held}/{preselect}: 1 px wobble makes no copy or undo");
        }
    }
    if !s.operation.leave_copy { invoke(&mut s, CommandId::MoveLeaveCopy); }
    double_click_canvas(&mut s, 820, t_mid);
    assert!(s.state.text_typing.is_some(), "double-click with Leave Copy on opens text");
    text(&mut s, TextAction::Done);
    assert_eq!((saved_texts(&s).len(), s.engine.undo_len()), (1, t_steps), "double-click text makes no copy");
    drag_pts(&mut s, 900, t_mid, [t_mid[0] + 60., t_mid[1] + 30.]);
    assert_eq!((saved_texts(&s).len(), s.engine.undo_len()), (2, t_steps + 1), "dragging text with Leave Copy on copies it in one step");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().vector_layer(text_layer).unwrap(), &t_before);
}

#[test]
fn properties_restyle_every_selected_path_in_one_undo_step() {
    use layer_core::{EffectValue, authored::vector::{Cap, Join, PaintEntry}};
    let (mut s, layer) = vector_session();
    for (first, size) in [(1, 10.), (100, 30.)] {
        s.dispatch(UiAction::SetBrushSize { value: size }).unwrap();
        draw_line(&mut s, first, 30);
    }
    let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert!(s.state.layer_properties.controls.iter().all(|c| !c.key.starts_with("path_")), "path properties need selected paths");
    let label = |s: &UiSession<Recorder>, key: &str| s.state.layer_properties.controls.iter().find(|c| c.key == key).map(|c| c.label.clone()).unwrap();
    let keys_of = |s: &UiSession<Recorder>| s.state.layer_properties.controls.iter().map(|c| c.key.clone()).collect::<Vec<_>>();
    let ids: std::collections::BTreeSet<_> = object(&s).paths().map(|(_, p)| p.id).collect();
    invoke(&mut s, CommandId::Move);
    let corners = { let [x0, y0, x1, y1] = object(&s).bounds().unwrap(); [surface_at(&s, [x0 - 5., y0 - 5.]), surface_at(&s, [x1 + 5., y1 + 5.])] };
    press(&mut s, 50, &corners);
    assert_eq!(s.engine.document().working.vector_items.as_ref().map(|selection| (*selection.items).clone()), Some(ids.clone()));
    let keys: Vec<&str> = s.state.layer_properties.controls.iter().map(|c| c.key.as_str()).filter(|k| k.starts_with("path_")).collect();
    assert_eq!(keys, ["path_fill", "path_outline", "path_outline_color", "path_width", "path_ends", "path_corners"]);
    assert_eq!((label(&s, "path_width"), label(&s, "path_outline_color")), ("Outline width (mixed)".to_string(), "Outline color".to_string()), "differing values say so");
    let token = occurrence_token(layer);
    let set = |s: &mut UiSession<Recorder>, key: &str, value: EffectValue| s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: token, key: key.into(), value } }).unwrap();
    let red = layer_core::color::RgbColor::new(Default::default(), [0.9, 0.1, 0.1, 1.]).unwrap();
    set(&mut s, "path_outline_color", EffectValue::Color(red));
    set(&mut s, "path_corners", EffectValue::Choice(2));
    set(&mut s, "path_fill", EffectValue::Toggle(true));
    let styled = object(&s);
    for (_, path) in styled.paths() {
        assert!(matches!(path.style.entries[..], [PaintEntry::Fill(_), PaintEntry::Stroke(ref stroke)] if stroke.paint.rgb() == Some(red) && stroke.join == Join::Bevel && stroke.cap == Cap::Round), "{:?}", path.style);
    }
    for (phase, width) in [(ContactPhase::Down, 6.), (ContactPhase::Move, 9.), (ContactPhase::Up, 12.)] {
        s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action: Box::new(EffectAction::Set { layer: token, key: "path_width".into(), value: EffectValue::Number(width) }) } }).unwrap();
    }
    assert!(object(&s).paths().all(|(_, p)| p.style.strokes().last().unwrap().width == 12.), "a width drag sets every selected path");
    assert_eq!(label(&s, "path_width"), "Outline width");
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(8_000_000_000, 8_000_000_000).unwrap();
    assert_eq!(object(&s), styled, "a drag is one undo step");
    set(&mut s, "path_overlaps", EffectValue::Choice(1));
    assert!(object(&s).paths().all(|(_, p)| p.fill_rule == layer_core::authored::vector::FillRule::EvenOdd), "Overlaps: Holes cuts overlaps out of every selected fill");
    assert!(!keys_of(&s).contains(&"path_miter_limit".to_string()), "round corners have no limit");
    set(&mut s, "path_corners", EffectValue::Choice(0));
    assert!(keys_of(&s).contains(&"path_miter_limit".to_string()), "sharp corners show their limit");
    set(&mut s, "path_miter_limit", EffectValue::Number(8.));
    assert!(object(&s).paths().all(|(_, p)| p.style.strokes().last().unwrap().miter_limit == 8.));
    set(&mut s, "path_outline", EffectValue::Toggle(false));
    assert!(object(&s).paths().all(|(_, p)| matches!(p.style.entries[..], [PaintEntry::Fill(_)])), "turning the outline off keeps the fill");
}

#[test]
fn rasterize_layer_turns_a_vector_layer_into_paint_in_one_undo_step() {
    let (mut s, layer) = vector_session();
    draw_line(&mut s, 1, 30);
    assert!(s.command(CommandId::RasterizeLayer).enabled);
    invoke(&mut s, CommandId::RasterizeLayer);
    for t in 0..20 { s.frame(1_000_000_000 + t * 16_000_000, 1_000_000_000 + t * 16_000_000).unwrap(); }
    let document = s.engine.document();
    assert!(document.scene().paint_source(layer).is_some() && document.scene().vector_layer(layer).is_none(), "the layer holds paint");
    assert!(document.artwork.vectors.is_empty());
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(3_000_000_000, 3_000_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).map(|o| o.path_count()), Some(1), "undo restores the paths");
}

#[test]
fn monoline_draws_constant_width_vector_lines() {
    let (mut s, layer) = vector_session();
    s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
    draw_line(&mut s, 1, 40);
    let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert_eq!(object.path_count(), 1);
    let (_, path) = object.paths().next().unwrap();
    let stroke = path.style.strokes().next().unwrap();
    assert!(stroke.profile.is_none(), "pressure does not change Monoline's width");
    assert_eq!(stroke.width, f64::from(s.engine.configured_brush().diameter));
}

#[test]
fn move_frame_scales_and_rotates_selected_paths_in_one_undo_step() {
    let (mut s, layer) = vector_session();
    draw_line(&mut s, 1, 30);
    let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let drawn = object(&s);
    let id = drawn.paths().next().unwrap().1.id;
    let bounds = |s: &UiSession<Recorder>| object(s).paths().find(|(_, p)| p.id == id).unwrap().1.visual_bounds();
    invoke(&mut s, CommandId::Move);
    let at = surface_at(&s, drawn.paths().next().unwrap().1.geometry.subpaths()[0].anchor(0).point());
    press(&mut s, 50, &[at, at]);
    let mut overlay = Vec::new();
    s.append_layer_overlay(&mut overlay);
    assert_eq!(overlay.iter().filter(|segment| segment.marker == 2.).count(), 9, "the selection shows eight scale handles and a rotate handle");
    let [x0, y0, x1, y1] = bounds(&s);
    let corner = surface_at(&s, [x1, y1]);
    let far = surface_at(&s, [x1 + (x1 - x0), y1 + (y1 - y0)]);
    press(&mut s, 100, &[corner, Point { x: (corner.x + far.x) * 0.5, y: (corner.y + far.y) * 0.5 }, far]);
    let [a0, b0, a1, b1] = bounds(&s);
    assert!((a0 - x0).abs() < 0.5 && (b0 - y0).abs() < 0.5, "the opposite corner stays put");
    assert!(((a1 - a0) / (x1 - x0) - 2.).abs() < 0.05 && ((b1 - b0) / (y1 - y0) - 2.).abs() < 0.05, "dragging a corner scales: {:?} -> {:?}", [x0, y0, x1, y1], [a0, b0, a1, b1]);
    let stroke = |s: &UiSession<Recorder>| object(s).paths().next().unwrap().1.style.strokes().next().unwrap().width;
    assert!(stroke(&s) > drawn.paths().next().unwrap().1.style.strokes().next().unwrap().width * 1.9, "strokes scale with the paths");
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(2_000_000_000, 2_000_000_000).unwrap();
    assert_eq!(object(&s), drawn, "a frame drag is one undo step");
    let [x0, y0, x1, _] = bounds(&s);
    let rotate = [(x0 + x1) * 0.5, y0 - 30. * f64::from(s.ruler_unit())];
    let centre = { let [x0, y0, x1, y1] = bounds(&s); [(x0 + x1) * 0.5, (y0 + y1) * 0.5] };
    let quarter = [centre[0] + (centre[1] - rotate[1]), centre[1]];
    let turn = [surface_at(&s, rotate), surface_at(&s, [rotate[0] + 10., rotate[1]]), surface_at(&s, quarter)];
    press(&mut s, 200, &turn);
    let first = |o: &layer_core::authored::vector::VectorObject| o.paths().next().unwrap().1.geometry.subpaths()[0].anchor(0).point();
    let (before, after) = (first(&drawn), first(&object(&s)));
    let expected = [centre[0] - (before[1] - centre[1]), centre[1] + (before[0] - centre[0])];
    assert!((after[0] - expected[0]).abs() < 0.5 && (after[1] - expected[1]).abs() < 0.5, "the rotate handle turns the paths about their centre: {after:?} vs {expected:?}");
}

#[test]
fn path_drafts_reserve_backspace_without_swallowing_forward_delete() {
    for platform in Platform::ALL {
        for remove in [false, true] {
            let (mut s, layer) = vector_session_on(platform);
            s.dispatch(UiAction::Layer { action: LayerAction::Tool {
                tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline },
            } }).unwrap();
            for (i, at) in [[100., 100.], [300., 100.], [300., 300.]].into_iter().enumerate() {
                let point = surface_at(&s, at);
                press(&mut s, 10 + i as u64 * 10, &[point, point]);
            }
            let keys: &[&str] = if remove { &["delete", "backspace", "enter"] } else { &["delete", "enter"] };
            for name in keys {
                key(&mut s, *name, true, false, false);
                key(&mut s, *name, false, false, false);
            }
            let object = s.engine.document().scene().vector_layer(layer).unwrap();
            let (_, path) = object.paths().next().unwrap();
            assert_eq!(path.geometry.subpaths()[0].len(), if remove { 2 } else { 3 },
                "{platform:?}: only Backspace removes a draft anchor");
        }
    }
}

#[test]
fn path_tool_builds_open_and_closed_paths_anchor_by_anchor() {
    use layer_core::authored::vector::AnchorKind;
    let (mut s, layer) = vector_session();
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } } }).unwrap();
    let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let click = |s: &mut UiSession<Recorder>, first: u64, at: [f64; 2]| { let p = surface_at(s, at); press(s, first, &[p, p]); };
    click(&mut s, 10, [100., 100.]);
    let (smooth, handle) = (surface_at(&s, [200., 150.]), surface_at(&s, [240., 150.]));
    press(&mut s, 20, &[smooth, handle]);
    click(&mut s, 30, [300., 100.]);
    click(&mut s, 40, [350., 300.]);
    assert_eq!(object(&s).path_count(), 0, "nothing is added while drawing");
    assert!(s.command(CommandId::FinishPath).enabled && s.command(CommandId::RemoveSelectionPoint).enabled);
    let mut overlay = Vec::new();
    s.append_layer_overlay(&mut overlay);
    assert!(overlay.iter().filter(|segment| segment.marker == 2.).count() >= 4, "anchors and handles show while drawing");
    invoke(&mut s, CommandId::RemoveSelectionPoint);
    key(&mut s, "enter", true, false, false);
    let open = object(&s);
    assert_eq!(open.path_count(), 1);
    let (_, path) = open.paths().next().unwrap();
    let subpath = &path.geometry.subpaths()[0];
    assert!(!subpath.closed && subpath.len() == 3, "Remove Point drops the last anchor and Enter finishes an open path");
    assert_eq!(subpath.anchor(1).kind, AnchorKind::SYMMETRIC, "dragging makes a smooth anchor");
    assert!((subpath.anchor(1).out_handle()[0] - 40.).abs() < 0.5, "{:?}", subpath.anchor(1).out_handle());
    assert_eq!(s.engine.document().working.vector_items.as_ref().map(|selection| (*selection.items).clone()), Some([path.id].into()));
    for (i, at) in [[400., 400.], [500., 400.], [450., 480.]].into_iter().enumerate() { click(&mut s, 100 + i as u64 * 5, at); }
    click(&mut s, 200, [401., 401.]);
    let closed = object(&s);
    assert_eq!(closed.path_count(), 2);
    assert!(closed.paths().next().unwrap().1.geometry.subpaths()[0].closed, "clicking the first anchor closes the path");
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(9_000_000_000, 9_000_000_000).unwrap();
    assert_eq!(object(&s).path_count(), 1, "each path is one undo step");
    s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } } }).unwrap();
    let paint = s.engine.document().drawing_content().unwrap();
    let operations = |s: &UiSession<Recorder>| s.engine.document().target_operations(paint).map_or(0, <[_]>::len);
    let before = operations(&s);
    click(&mut s, 300, [100., 100.]);
    click(&mut s, 310, [300., 120.]);
    click(&mut s, 320, [200., 300.]);
    let mut overlay = Vec::new();
    s.append_layer_overlay(&mut overlay);
    assert!(overlay.iter().any(|segment| segment.marker == 0.), "the drafted outline shows on a paint layer");
    key(&mut s, "enter", true, false, false);
    assert_eq!(s.state.notice, None);
    assert_eq!(operations(&s), before + 1, "Finish paints the path into the paint layer");
    assert!(matches!(s.engine.document().target_operations(paint).unwrap().last().unwrap().kind, layer_core::RasterOperationKind::Bake { .. }));
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(12_000_000_000, 12_000_000_000).unwrap();
    assert_eq!(operations(&s), before, "one undo step");
}

#[test]
fn edit_points_moves_adds_deletes_and_switches_anchors() {
    use layer_core::authored::vector::AnchorKind;
    let (mut s, layer) = vector_session();
    draw_line(&mut s, 1, 30);
    let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let id = object(&s).paths().next().unwrap().1.id;
    let subpath = |s: &UiSession<Recorder>| { let o = object(s); o.record(o.find(id).unwrap()).unwrap().path().unwrap().geometry.subpaths()[0].clone() };
    invoke(&mut s, CommandId::Move);
    let middle = { let sp = subpath(&s); sp.segment(sp.segment_count() / 2).point(0.5) };
    let at = surface_at(&s, middle);
    press(&mut s, 50, &[at, at]);
    invoke(&mut s, CommandId::EditPoints);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints);
    let count = subpath(&s).len();
    let mut overlay = Vec::new();
    s.append_layer_overlay(&mut overlay);
    assert_eq!(overlay.iter().filter(|segment| segment.marker == 1.).count(), count * 4, "every anchor of the selected path shows");
    let first = subpath(&s).anchor(0).point();
    let from = surface_at(&s, first);
    let to = surface_at(&s, [first[0] + 30., first[1] + 20.]);
    press(&mut s, 100, &[from, Point { x: (from.x + to.x) * 0.5, y: (from.y + to.y) * 0.5 }, to]);
    let moved = subpath(&s).anchor(0).point();
    assert!((moved[0] - first[0] - 30.).abs() < 0.5 && (moved[1] - first[1] - 20.).abs() < 0.5, "dragging an anchor moves it: {moved:?}");
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(2_000_000_000, 2_000_000_000).unwrap();
    assert_eq!(subpath(&s).anchor(0).point(), first, "an anchor drag is one undo step");
    let on_segment = { let sp = subpath(&s); sp.segment(0).point(0.5) };
    let click = surface_at(&s, on_segment);
    press(&mut s, 200, &[click, click]);
    assert_eq!(subpath(&s).len(), count + 1, "clicking a segment adds an anchor");
    invoke(&mut s, CommandId::ClearSelected);
    assert_eq!(subpath(&s).len(), count, "Delete removes the selected anchor");
    let second = surface_at(&s, subpath(&s).anchor(1).point());
    let kind = subpath(&s).anchor(1).kind;
    press(&mut s, 300, &[second, second]);
    press(&mut s, 306, &[second, second]);
    assert_ne!(subpath(&s).anchor(1).kind, kind, "a double click switches corner and smooth");
    assert!(matches!(subpath(&s).anchor(1).kind, AnchorKind::CORNER | AnchorKind::SMOOTH));
    let [x0, y0, x1, y1] = object(&s).items_bounds(&[id].into()).unwrap();
    let corners = [surface_at(&s, [x0 - 20., y0 - 20.]), surface_at(&s, [(x0 + x1) * 0.5, y1 + 20.])];
    press(&mut s, 400, &corners);
    let expected = subpath(&s).anchors().filter(|a| a.point()[0] <= (x0 + x1) * 0.5).count();
    invoke(&mut s, CommandId::ClearSelected);
    assert_eq!(subpath(&s).len(), count - expected, "a marquee selects the anchors it encloses");
}

#[test]
fn bending_a_segment_keeps_smooth_and_symmetric_neighbors_smooth() {
    use layer_core::authored::vector::{Anchor, AnchorKind, ItemId, PathGeometry, PathItem, Subpath};
    let (mut s, layer) = vector_session();
    let anchors = [
        Anchor::new([100., 300.], [-20., -10.], [25., 0.], AnchorKind::CORNER),
        Anchor::new([250., 300.], [-40., 0.], [30., 0.], AnchorKind::SMOOTH),
        Anchor::new([450., 300.], [-35., 0.], [35., 0.], AnchorKind::SYMMETRIC),
        Anchor::new([600., 300.], [-25., 0.], [20., 15.], AnchorKind::CORNER),
    ];
    let path = PathItem::new(
        ItemId(1),
        Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()),
        straight(1, &[[0., 0.], [1., 0.]], false).style,
    );
    put_paths(&mut s, layer, vec![path]);
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::EditPoints);
    let subpath = |s: &UiSession<Recorder>| {
        s.engine.document().scene().vector_layer(layer).unwrap().paths().next().unwrap().1.geometry.subpaths()[0].clone()
    };
    let mid = subpath(&s).segment(1).point(0.5);
    let from = surface_at(&s, mid);
    let to = surface_at(&s, [mid[0], mid[1] - 40.]);
    press(&mut s, 100, &[from, Point { x: from.x, y: (from.y + to.y) * 0.5 }, to]);
    let sp = subpath(&s);
    let collinear = |a: [f64; 2], b: [f64; 2]| {
        let (la, lb) = (a[0].hypot(a[1]), b[0].hypot(b[1]));
        let cross = (a[0] * b[1] - a[1] * b[0]).abs() / (la * lb);
        let dot = (a[0] * b[0] + a[1] * b[1]) / (la * lb);
        cross < 0.02 && dot < -0.99
    };
    let a1 = *sp.anchor(1);
    let a2 = *sp.anchor(2);
    assert_eq!(a1.kind, AnchorKind::SMOOTH, "smooth neighbor stays smooth");
    assert_eq!(a2.kind, AnchorKind::SMOOTH, "symmetric neighbor stays smooth");
    assert!(collinear(a1.in_handle(), a1.out_handle()), "smooth opposite handle stays collinear: {:?} / {:?}", a1.in_handle(), a1.out_handle());
    assert!((a1.in_handle()[0].hypot(a1.in_handle()[1]) - 40.).abs() < 0.5, "smooth opposite handle keeps its length");
    assert!(collinear(a2.in_handle(), a2.out_handle()), "symmetric opposite handle stays collinear: {:?} / {:?}", a2.in_handle(), a2.out_handle());
    assert!((a2.out_handle()[0].hypot(a2.out_handle()[1]) - 35.).abs() < 0.5, "symmetric opposite handle keeps its length");

    let mid0 = sp.segment(0).point(0.5);
    let from0 = surface_at(&s, mid0);
    let to0 = surface_at(&s, [mid0[0], mid0[1] + 35.]);
    press(&mut s, 200, &[from0, Point { x: from0.x, y: (from0.y + to0.y) * 0.5 }, to0]);
    let sp = subpath(&s);
    assert_eq!(sp.anchor(0).kind, AnchorKind::CORNER, "corner anchor stays corner");
    assert_eq!(sp.anchor(0).in_handle(), [-20., -10.], "corner opposite handle stays untouched");
    assert_eq!(sp.anchor(1).kind, AnchorKind::SMOOTH, "smooth neighbor stays smooth");
    assert!(collinear(sp.anchor(1).in_handle(), sp.anchor(1).out_handle()));
}

#[test]
#[ignore = "crowded vector layer session costs"]
fn crowded_vector_layer_session_costs() {
    use layer_core::authored::vector::*;
    for count in [10_000u64, 50_000] {
        let (mut s, layer) = vector_session();
        let records: Vec<Record> = (0..count).map(|i| {
            let x = (i % 400) as f64 * 10.;
            let y = (i / 400) as f64 * 6.;
            let anchors: Vec<_> = (0..4).map(|k| Anchor::new([x + k as f64 * 12., y + (k % 2) as f64 * 5.], [-4., 0.], [4., 0.], AnchorKind::SMOOTH)).collect();
            let mut stroke = Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 3.);
            stroke.cap = Cap::Round; stroke.join = Join::Round;
            Record::Path(PathItem::new(ItemId(i + 1), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)]))))
        }).collect();
        let edit = s.engine.document().vector_object_edit(layer, VectorObject::from_records(records)).unwrap();
        let start = std::time::Instant::now();
        s.engine.apply_edit(edit).unwrap();
        let populate = start.elapsed().as_secs_f64() * 1e3;
        let mut commits = Vec::new();
        for line in 0..20u64 {
            let first = 1000 + line * 100;
            for i in 0..30u64 {
                let phase = if i == 0 { PenPhase::Down } else if i + 1 == 30 { PenPhase::Up } else { PenPhase::Move };
                let mut e = event(&s, first + i, phase, 0.7);
                e.surface_position.x = 150. + i as f32 * 6.;
                e.surface_position.y = 100. + line as f32 * 20.;
                let start = std::time::Instant::now();
                s.pen(e);
                s.frame((first + i) * 10_000_000, (first + i) * 10_000_000).unwrap();
                if phase == PenPhase::Up { commits.push(start.elapsed().as_secs_f64() * 1e3); }
            }
        }
        commits.sort_by(f64::total_cmp);
        let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let mut path = object.paths().next().unwrap().1.clone();
        path.id = object.allocate_id();
        let edit = s.engine.document().vector_object_edit(layer, object.insert_front(vec![Record::Path(path)])).unwrap();
        let mut document = s.engine.document().clone();
        let start = std::time::Instant::now();
        document.apply(edit.clone()).unwrap();
        let apply = start.elapsed().as_secs_f64() * 1e3;
        let start = std::time::Instant::now();
        s.engine.apply_edit(edit).unwrap();
        let engine_apply = start.elapsed().as_secs_f64() * 1e3;
        let start = std::time::Instant::now();
        s.frame(9_000_000_000, 9_000_000_000).unwrap();
        let frame = start.elapsed().as_secs_f64() * 1e3;
        let start = std::time::Instant::now();
        s.frame(9_010_000_000, 9_010_000_000).unwrap();
        let idle = start.elapsed().as_secs_f64() * 1e3;
        eprintln!("document apply {apply:.2} ms, engine apply {engine_apply:.2} ms, next frame {frame:.2} ms, idle frame {idle:.2} ms");
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let path = std::env::temp_dir().join(format!("capy-ui-vector-session-{}", layer_core::PortableId::random()));
        let mut store = pollster::block_on(layer_core::package::session_store::SessionStore::open(&path)).unwrap();
        let start = std::time::Instant::now();
        let capture = s.capture_session().unwrap();
        pollster::block_on(capture.checkpoint(&mut store, &cancel)).unwrap();
        let autosave = start.elapsed().as_secs_f64() * 1e3;
        let start = std::time::Instant::now();
        let capture = s.capture_session().unwrap();
        pollster::block_on(capture.checkpoint(&mut store, &cancel)).unwrap();
        let again = start.elapsed().as_secs_f64() * 1e3;
        let start = std::time::Instant::now();
        s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        let undo = start.elapsed().as_secs_f64() * 1e3;
        drop(store);std::fs::remove_dir_all(path).unwrap();
        eprintln!("{count} paths: populate {populate:.1} ms; pen-up commit p50 {:.2} max {:.2} ms; autosave {autosave:.1} ms, repeated {again:.1} ms; undo {undo:.2} ms",
            commits[commits.len() / 2], commits[commits.len() - 1]);
    }
}

#[test]
fn vector_layer_masks_take_brush_strokes_while_paths_stay() {
    for linked in [true, false] {
        let (mut s, handle) = vector_session();
        draw_line(&mut s, 1, 30);
        let paths = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(handle).unwrap().clone();
        let drawn = paths(&s);
        let id = occurrence_token(handle);
        layer(&mut s, LayerAction::AddMask { id, replace: false });
        layer(&mut s, LayerAction::LinkMask { id, value: linked });
        layer(&mut s, LayerAction::Select { id, mask: true });
        let mask = s.engine.document().working.target;
        assert!(matches!(mask, Some(SourceTarget::Coverage(_))));
        let revision = s.engine.document().revision;
        draw_line(&mut s, 100, 30);
        assert_eq!(paths(&s), drawn, "mask strokes leave the paths");
        assert_ne!(s.engine.document().revision, revision, "the stroke paints the mask");
        assert_eq!(s.state.notice, None);

        invoke(&mut s, CommandId::Move);
        let path = drawn.paths().next().unwrap().1.clone();
        let on_path = |s: &UiSession<Recorder>| {
            let (point, offset) = (path.geometry.subpaths()[0].anchor(0).point(), s.engine.document().layer_offset(handle));
            surface_at(s, [point[0] + offset[0] as f64, point[1] + offset[1] as f64])
        };
        let drag_path = |s: &mut UiSession<Recorder>, first: u64| {
            let at = on_path(s);
            press(s, first, &[at, Point { x: at.x + 20., y: at.y + 10. }, Point { x: at.x + 40., y: at.y + 20. }]);
        };
        let mask_at = |s: &UiSession<Recorder>| s.engine.document().scene().target_origin(mask.unwrap());
        let mask_shown = |s: &UiSession<Recorder>| s.state.layers.iter().find(|row| row.id == id).unwrap().mask_selected;
        let home = mask_at(&s);
        drag_path(&mut s, 200);
        let moved = mask_at(&s);
        assert_ne!(moved, home, "linked={linked}: a drag moves the mask");
        assert_eq!(s.engine.document().layer_offset(handle) != [0, 0], linked, "only a linked mask takes its layer along");
        assert_eq!((paths(&s) == drawn, s.engine.document().working.vector_items.is_none(), s.engine.document().working.target, mask_shown(&s)), (true, true, mask, true), "linked={linked}: a drag on the mask picks nothing");

        let at = on_path(&s);
        press(&mut s, 300, &[at, at]);
        assert_eq!(s.selected_vector_items().map(|selected| (*selected.items).clone()), Some([path.id].into()), "linked={linked}: a tap picks the path");
        assert_eq!((mask_shown(&s), s.vector_frame().is_some()), (false, true), "linked={linked}: the layer row and the frame show the path as target");
        drag_path(&mut s, 400);
        assert_eq!((paths(&s) != drawn, mask_at(&s)), (true, moved), "linked={linked}: the next drag moves the path in the frame");
        invoke(&mut s, CommandId::Pen);
        draw_line(&mut s, 500, 30);
        assert_eq!((paths(&s).path_count(), mask_at(&s)), (2, moved), "linked={linked}: the next stroke draws a path");
        let both = paths(&s);
        layer(&mut s, LayerAction::Select { id, mask: true });
        let revision = s.engine.document().revision;
        draw_line(&mut s, 600, 30);
        assert_eq!((mask_shown(&s), paths(&s) == both, s.engine.document().revision != revision), (true, true, true), "linked={linked}: with the mask chosen again the stroke paints the mask");
    }
}

#[test]
fn move_and_edit_points_reach_paths_while_pixels_are_selected() {
    let (mut s, handle) = vector_session();
    draw_line(&mut s, 1, 40);
    let path = s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.clone();
    select(&mut s, rectangle([0., 0., 50., 50.]));
    invoke(&mut s, CommandId::Move);
    let start = surface_at(&s, path.geometry.subpaths()[0].anchor(0).point());
    press(&mut s, 100, &[start, start]);
    assert_eq!(s.engine.document().working.vector_items.as_ref().map(|selected| (*selected.items).clone()), Some([path.id].into()));
    assert_eq!(s.state.notice, None);
    invoke(&mut s, CommandId::EditPoints);
    let mut overlay = Vec::new();
    s.append_layer_overlay(&mut overlay);
    assert_eq!(overlay.iter().filter(|segment| segment.marker == 1.).count(), path.geometry.subpaths()[0].len() * 4, "Edit Points shows the anchors");
}

#[test]
fn clear_layer_removes_every_path_in_one_undo_step() {
    let (mut s, handle) = vector_session();
    draw_line(&mut s, 1, 30);
    draw_line(&mut s, 100, 30);
    let drawn = s.engine.document().scene().vector_layer(handle).unwrap().clone();
    assert!(s.command(CommandId::ClearLayer).enabled);
    invoke(&mut s, CommandId::ClearLayer);
    s.frame(3_000_000_000, 3_000_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(handle).map(|object| object.path_count()), Some(0), "the layer stays a vector layer");
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(4_000_000_000, 4_000_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap(), &drawn, "one undo step restores the paths");
    select(&mut s, rectangle([0., 0., 500., 500.]));
    assert!(!s.command(CommandId::FillSelection).enabled, "vector layers hold no pixels to fill");
}

#[test]
fn copy_and_the_wand_read_what_a_vector_layer_shows() {
    let (mut s, handle) = vector_session();
    draw_line(&mut s, 1, 30);
    select(&mut s, rectangle([0., 0., 2000., 2000.]));
    invoke(&mut s, CommandId::Copy);
    assert_eq!(s.state.notice, None);
    let copy = s.state.requests.iter().find_map(|r| match &r.kind {
        HostRequestKind::Document { request: DocumentRequest::Copy { .. } } => Some(r.id),
        _ => None,
    }).expect("a copy request");
    assert_eq!(s.capture_clipboard(copy).unwrap().scope, SceneScope::RawObjects(handle));
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: false, source: crate::RegionSource::Editing } }).unwrap();
    let point = surface_at(&s, [600., 600.]);
    press(&mut s, 100, &[point, point]);
    let request = s.renderer_mut().region_requests.last().cloned().expect("the wand reads the layer");
    assert!(matches!(request.source, layer_render::RegionSource::Scene { scope: SceneScope::RawObjects(layer), .. } if layer == handle));
}

#[test]
fn new_vector_layers_switch_to_a_pen_and_paint_layers_switch_back() {
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::Pencil as u32).unwrap();
    let paint = s.engine.document().working.occurrence.unwrap();
    let command = s.command(CommandId::NewVectorLayer);
    assert!(command.enabled);
    assert_eq!((command.icon, command.shortcut.as_str()), (Some("add-vector-layer"), "Shift+Ctrl+Alt+N"));
    invoke(&mut s, CommandId::NewVectorLayer);
    let vector = s.engine.document().working.occurrence.unwrap();
    assert!(s.engine.document().scene().vector_layer(vector).is_some());
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::GPen as u32, "a new vector layer picks a pen that draws paths");
    let row = s.state.layers.iter().find(|row| row.id == occurrence_token(vector)).unwrap();
    assert_eq!(row.content_icon.as_deref(), Some("layer-path-symbolic"));
    assert_eq!(s.state.layer_properties.layer_type, s.localization().text(MessageId::RESOURCES_LAYER_TYPE_VECTOR).as_ref());
    assert_eq!(s.state.layer_properties.title, row.label);
    let usable = |s: &UiSession<Recorder>, preset: DefaultBrushPreset| s.state.tool_set.subtools.iter()
        .find(|item| item.action == UiAction::SelectBrush { id: preset as u32 }).map(|item| item.disabled_reason.is_none());
    assert_eq!((usable(&s, DefaultBrushPreset::GPen), usable(&s, DefaultBrushPreset::Monoline), usable(&s, DefaultBrushPreset::RoughGPen)), (Some(true), Some(true), None));
    s.dispatch(UiAction::ToggleOtherBrushes).unwrap();
    assert_eq!(usable(&s, DefaultBrushPreset::RoughGPen), Some(false));
    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Pencil as u32, "a paint layer brings the painting brush back");
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    assert_eq!(usable(&s, DefaultBrushPreset::RoughGPen), Some(true), "paint layers take every brush");
    layer(&mut s, LayerAction::Select { id: occurrence_token(vector), mask: false });
    s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Monoline as u32, "a pen the painter chose stays");
    s.select_brush(DefaultBrushPreset::Pencil as u32).unwrap();
    layer(&mut s, LayerAction::Select { id: occurrence_token(vector), mask: false });
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Monoline as u32, "the last pen used on paths comes back");
}

#[test]
fn the_layer_menu_offers_new_vector_layer_in_every_state() {
    let mut s = session(Platform::Gtk);
    let finds = |s: &UiSession<Recorder>| s.application_menu(ApplicationMenu::Layer).sections.iter().flatten()
        .flat_map(|item| item.sections.iter().flatten())
        .find(|item| item.action.as_ref().map(UiAction::unscoped) == Some(&UiAction::Layer { action: LayerAction::NewVector }))
        .map(|item| (item.label.clone(), item.enabled));
    let label = CommandId::NewVectorLayer.localized_label(s.localization()).to_string();
    assert_eq!(finds(&s), Some((label.clone(), true)));
    let id = occurrence_token(s.engine.document().working.occurrence.unwrap());
    layer(&mut s, LayerAction::AddMask { id, replace: false });
    layer(&mut s, LayerAction::Select { id, mask: true });
    assert_eq!(finds(&s), Some((label.clone(), true)), "while a mask is edited");
    layer(&mut s, LayerAction::Select { id, mask: false });
    select(&mut s, rectangle([10., 10., 60., 60.]));
    invoke(&mut s, CommandId::NewSelectionLayer);
    assert!(s.engine.document().working.occurrence.and_then(|h| s.engine.document().scene().occurrence(h)).is_some_and(|l| l.kind() == LayerKind::Selection));
    assert_eq!(finds(&s), Some((label.clone(), true)), "while a selection layer is active");
    let mut working = s.engine.document().working.clone();
    working.occurrence = None;
    working.target = None;
    s.layer_edit(layer_core::Edit::Working(working)).unwrap();
    assert_eq!(finds(&s), Some((label, true)), "with no active layer");
    invoke(&mut s, CommandId::NewVectorLayer);
    assert!(s.engine.document().working.occurrence.is_some_and(|h| s.engine.document().scene().vector_layer(h).is_some()));
}

#[test]
fn painting_brushes_on_vector_layers_offer_a_pen_a_paint_layer_or_rasterizing() {
    let (mut s, handle) = vector_session();
    draw_line(&mut s, 1, 20);
    s.select_brush(DefaultBrushPreset::Pencil as u32).unwrap();
    let refused = |s: &mut UiSession<Recorder>, first: u64| {
        let revision = s.engine.document().revision;
        draw_line(s, first, 10);
        assert_eq!(s.engine.document().revision, revision, "nothing reaches the paths");
        s.state.notice.clone().expect("a vector refusal")
    };
    let notice = refused(&mut s, 100);
    assert_eq!(notice.text, "Pencil doesn’t work on vector layers.");
    assert!(notice.actions[0].accent && notice.actions[1..].iter().all(|a| !a.accent), "the suggested way forward comes first");
    assert_eq!(notice.actions.iter().map(|a| (a.id, a.label.as_str(), a.enabled)).collect::<Vec<_>>(),
        [(NoticeActionId::UseVectorPen, "Use G-Pen", true), (NoticeActionId::NewPaintLayer, "New Paint Layer", true), (NoticeActionId::RasterizeLayer, "Rasterize Layer", true)]);
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::UseVectorPen) }).unwrap();
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::GPen as u32);
    draw_line(&mut s, 200, 20);
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().path_count(), 2, "the pen draws a path");
    s.select_brush(DefaultBrushPreset::Pencil as u32).unwrap();
    let notice = refused(&mut s, 300);
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::NewPaintLayer) }).unwrap();
    let paint = s.engine.document().working.occurrence.unwrap();
    assert!(s.engine.document().scene().paint_source(paint).is_some());
    assert_eq!(s.engine.document().scene().children(None).iter().position(|h| *h == paint).unwrap() + 1,
        s.engine.document().scene().children(None).iter().position(|h| *h == handle).unwrap(), "the paint layer sits above the lines");
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Pencil as u32, "the brush stays");
    layer(&mut s, LayerAction::Select { id: occurrence_token(handle), mask: false });
    s.select_brush(DefaultBrushPreset::Pencil as u32).unwrap();
    let notice = refused(&mut s, 400);
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::RasterizeLayer) }).unwrap();
    for t in 0..20 { s.frame(9_000_000_000 + t * 16_000_000, 9_000_000_000 + t * 16_000_000).unwrap(); }
    assert!(s.engine.document().scene().paint_source(handle).is_some(), "the lines become paint");
}

#[test]
fn a_pen_setting_that_stops_paths_is_named_and_reset_from_the_refusal() {
    let (mut s, handle) = vector_session();
    s.dispatch(UiAction::SetToolSetting { id: "size_jitter".into(), value: 0.5 }).unwrap();
    assert_eq!(s.state.tool_set.subtools.iter().find(|item| item.action == UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).map(|item| item.disabled_reason.is_some()), Some(true));
    let revision = s.engine.document().revision;
    draw_line(&mut s, 1, 10);
    assert_eq!(s.engine.document().revision, revision);
    let notice = s.state.notice.clone().expect("a vector refusal");
    let label = s.state.tool_settings.iter().find(|setting| setting.id == "size_jitter").unwrap().label.clone();
    let mut args = FluentArgs::new(); args.set("layer", s.engine.document().scene().occurrence(handle).unwrap().name.to_string()); args.set("setting", label.as_ref()); args.set("brush", "G-Pen");
    assert_eq!(notice.text, s.localization().format(MessageId::OBJECTS_VECTOR_REFUSAL_SETTING, &args));
    assert_eq!(notice.actions[0].id, NoticeActionId::ResetSetting);
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::ResetSetting) }).unwrap();
    draw_line(&mut s, 100, 20);
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().path_count(), 1);
}

#[test]
fn gradient_on_vector_layers_offers_a_paint_layer_below() {
    let (mut s, handle) = vector_session();
    draw_line(&mut s, 1, 20);
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } }).unwrap();
    let start = surface_at(&s, [100., 100.]);
    press(&mut s, 100, &[start, Point { x: start.x + 80., y: start.y }]);
    let notice = s.state.notice.clone().expect("a vector refusal");
    assert_eq!(notice.text, "Gradient doesn’t work on vector layers.");
    assert_eq!(notice.actions.iter().map(|a| a.id).collect::<Vec<_>>(), [NoticeActionId::NewPaintLayerBelow, NoticeActionId::RasterizeLayer]);
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::NewPaintLayerBelow) }).unwrap();
    let paint = s.engine.document().working.occurrence.unwrap();
    let order = s.engine.document().scene().children(None).to_vec();
    assert!(s.engine.document().scene().paint_source(paint).is_some());
    assert_eq!(order.iter().position(|h| *h == paint), order.iter().position(|h| *h == handle).map(|i| i + 1), "the paint layer sits under the lines");
    assert!(matches!(s.layer_interaction.tool, LayerCanvasTool::Gradient { .. }), "the tool stays");
}

#[test]
fn select_all_transform_flip_escape_and_delete_act_on_paths() {
    let (mut s, handle) = vector_session();
    draw_line(&mut s, 1, 30);
    draw_line(&mut s, 100, 30);
    let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(handle).unwrap().clone();
    let drawn = object(&s);
    let all: std::collections::BTreeSet<_> = drawn.paths().map(|(_, path)| path.id).collect();
    assert!(!s.command(CommandId::Deselect).enabled);
    invoke(&mut s, CommandId::SelectAll);
    assert_eq!(s.engine.document().working.vector_items.as_ref().map(|v| (*v.items).clone()), Some(all.clone()));
    assert!(s.engine.document().working.selection.is_none(), "Select All selects paths, not pixels");
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
    assert_eq!(s.command(CommandId::ClearSelected).label.as_ref(), "Delete");
    for command in [CommandId::TransformFlipHorizontal, CommandId::TransformFlipVertical, CommandId::TransformRotateLeft, CommandId::TransformRotateRight, CommandId::ScaleOutlineWidths] {
        assert!(s.state.tool_actions.iter().any(|action| action.command == command), "{command:?} is a Move option for paths");
    }
    assert!(s.command(CommandId::ScaleOutlineWidths).selected, "outline widths scale by default");
    let [x0, _, x1, _] = drawn.paths().map(|(_, path)| path.visual_bounds()).fold(None, |bounds, path| Some(layer_core::authored::vector::union(bounds, path))).unwrap();
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    let flipped = object(&s);
    for ((_, before), (_, after)) in drawn.paths().zip(flipped.paths()) {
        let [a, b] = [before.geometry.subpaths()[0].anchor(0).point(), after.geometry.subpaths()[0].anchor(0).point()];
        assert!((b[0] - (x0 + x1 - a[0])).abs() <= 1. / 256. && (b[1] - a[1]).abs() < 1e-6, "{a:?} mirrors to {b:?}");
    }
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(5_000_000_000, 5_000_000_000).unwrap();
    assert_eq!(object(&s), drawn, "one undo step restores the flip");
    invoke(&mut s, CommandId::SelectAll);
    key(&mut s, "escape", true, false, false);
    key(&mut s, "escape", false, false, false);
    assert!(s.engine.document().working.vector_items.is_none(), "Escape clears the path selection");
    invoke(&mut s, CommandId::SelectAll);
    assert!(s.command(CommandId::Deselect).enabled);
    invoke(&mut s, CommandId::Deselect);
    assert!(s.engine.document().working.vector_items.is_none());
    let start = surface_at(&s, drawn.paths().next().unwrap().1.geometry.subpaths()[0].segment(0).point(0.3));
    press(&mut s, 300, &[start, start]);
    key(&mut s, "enter", true, false, false);
    key(&mut s, "enter", false, false, false);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints, "Enter edits the selected path's points");
    key(&mut s, "escape", true, false, false);
    key(&mut s, "escape", false, false, false);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move, "Escape leaves Edit Points");
    assert!(s.engine.document().working.vector_items.is_some());
    let frame = s.vector_frame().unwrap();
    let body = drawn.paths().next().unwrap().1.geometry.subpaths()[0].segments()
        .flat_map(|segment| (1..10).map(move |i| segment.point(f64::from(i) / 10.)))
        .find(|point| !matches!(frame.hit(*point, f64::from(s.ruler_unit()), s.handle_reach(layer_engine::ToolKind::Pen)), Some(super::transform_frame::FrameHandle::Scale(_) | super::transform_frame::FrameHandle::Rotate))).unwrap();
    let start = surface_at(&s, body);
    press(&mut s, 400, &[start, start]);
    press(&mut s, 406, &[start, start]);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints, "a double-click edits the path's points");
    invoke(&mut s, CommandId::Move);
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::ClearSelected);
    assert_eq!(object(&s).path_count(), 0, "Delete removes the selected paths");
}

#[test]
fn edit_transform_shows_the_move_frame_and_outline_widths_can_stay() {
    let (mut s, handle) = vector_session();
    draw_line(&mut s, 1, 30);
    let width = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.style.strokes().next().unwrap().width;
    let before = width(&s);
    assert!(s.command(CommandId::ScaleRotate).enabled, "Scale/rotate picks paths before any are selected");
    invoke(&mut s, CommandId::SelectAll);
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Paint }).unwrap();
    assert!(s.command(CommandId::ScaleRotate).enabled);
    invoke(&mut s, CommandId::ScaleRotate);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move, "Edit › Transform shows the Move frame");
    invoke(&mut s, CommandId::ScaleOutlineWidths);
    assert!(!s.command(CommandId::ScaleOutlineWidths).selected);
    assert_eq!(saved_settings(&s).map(|saved| saved.keep_outline_widths), Some(true), "the choice is saved");
    let frame = s.vector_frame().unwrap();
    let corner = frame.unit.map([1., 1.]);
    let from = surface_at(&s, corner);
    let to = surface_at(&s, [corner[0] + (corner[0] - frame.unit.map([0., 0.])[0]), corner[1] + (corner[1] - frame.unit.map([0., 0.])[1])]);
    press(&mut s, 100, &[from, Point { x: (from.x + to.x) * 0.5, y: (from.y + to.y) * 0.5 }, to]);
    assert_eq!(width(&s), before, "outline widths stay while the path doubles");
    invoke(&mut s, CommandId::ScaleOutlineWidths);
    let frame = s.vector_frame().unwrap();
    let corner = frame.unit.map([1., 1.]);
    let from = surface_at(&s, corner);
    let to = surface_at(&s, [corner[0] + (corner[0] - frame.unit.map([0., 0.])[0]), corner[1] + (corner[1] - frame.unit.map([0., 0.])[1])]);
    press(&mut s, 200, &[from, Point { x: (from.x + to.x) * 0.5, y: (from.y + to.y) * 0.5 }, to]);
    assert!((width(&s) - before * 2.).abs() < before * 0.05, "{} scales with the path", width(&s));
}

#[test]
fn path_commands_are_disabled_on_paint_layers() {
    let commands = [CommandId::JoinPaths, CommandId::ClosePath, CommandId::SplitPath,
        CommandId::ReversePath, CommandId::MakeCompoundPath, CommandId::ReleaseCompoundPath];
    for platform in Platform::ALL {
        let mut s = session(platform);
        let checkpoint = s.engine.checkpoint();
        assert_eq!(commands.map(|command| s.command(command).enabled), [false; 6], "{platform:?}");
        let reason = s.localization().text(MessageId::COMMANDS_SELECT_PATHS_ON_A_VECTOR_LAYER).to_string();
        for command in commands {
            assert_eq!(s.command(command).disabled_reason.as_deref(), Some(reason.as_str()), "{platform:?}: {command:?}");
            assert_eq!(s.dispatch(UiAction::Invoke { command }).err(), Some(reason.clone()), "{platform:?}: {command:?}");
            assert_eq!(s.engine.checkpoint(), checkpoint, "{platform:?}: {command:?}");
        }
    }
}

#[test]
fn path_command_eligibility_keeps_open_closed_and_compound_selections() {
    use layer_core::authored::vector::PathItem;
    let commands = [CommandId::JoinPaths, CommandId::ClosePath, CommandId::SplitPath,
        CommandId::ReversePath, CommandId::MakeCompoundPath, CommandId::ReleaseCompoundPath];
    for platform in Platform::ALL {
        let (mut s, handle) = vector_session_on(platform);
        let open = straight(1, &[[100., 300.], [300., 300.], [500., 300.]], false);
        let other_open = straight(2, &[[600., 300.], [700., 300.], [700., 500.]], false);
        let closed = straight(3, &[[100., 500.], [300., 500.], [200., 650.]], true);
        let other_closed = straight(4, &[[600., 600.], [800., 600.], [700., 750.]], true);
        let cases = [
            ("empty", vec![], [false; 6]),
            ("one open", vec![open.clone()], [true, true, false, true, false, false]),
            ("one closed", vec![closed.clone()], [false, false, false, true, false, false]),
            ("two open", vec![open.clone(), other_open.clone()], [true, true, false, true, true, false]),
            ("two closed", vec![closed.clone(), other_closed.clone()], [false, false, false, true, true, false]),
            ("mixed", vec![open.clone(), closed.clone()], [false, true, false, true, true, false]),
            ("three paths", vec![open.clone(), other_open.clone(), closed.clone()], [false, true, false, true, true, false]),
            ("open compound", vec![PathItem::compound(&[open.clone(), other_open]).unwrap()], [true, true, false, true, false, true]),
            ("closed compound", vec![PathItem::compound(&[closed, other_closed]).unwrap()], [false, false, false, true, false, true]),
        ];
        for (name, paths, expected) in cases {
            put_paths(&mut s, handle, paths);
            let items = path_ids(&s, handle).into_iter().collect();
            s.select_vector_items(handle, items).unwrap();
            assert_eq!(commands.map(|command| s.command(command).enabled), expected, "{platform:?}: {name}");
        }
        put_paths(&mut s, handle, vec![open]);
        s.select_vector_items(handle, path_ids(&s, handle).into_iter().collect()).unwrap();
        invoke(&mut s, CommandId::EditPoints);
        let middle = surface_at(&s, [300., 300.]);
        press(&mut s, 100, &[middle, middle]);
        assert_eq!(commands.map(|command| s.command(command).enabled), [true, true, true, true, false, false], "{platform:?}: selected interior anchor");
    }
}

#[test]
fn path_commands_join_split_close_reverse_and_compound_selected_paths() {
    let (mut s, handle) = vector_session();
    draw_line(&mut s, 1, 30);
    draw_line(&mut s, 100, 30);
    let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(handle).unwrap().clone();
    let edit = s.application_menu(ApplicationMenu::Edit);
    let path_menu = edit.sections.iter().flatten().find(|item| item.label == s.localization().text(MessageId::MENU_PATH).as_ref()).expect("Edit › Path");
    let commands: Vec<_> = path_menu.sections.iter().flatten().filter_map(|item| match item.action { Some(UiAction::Invoke { command }) => Some(command), _ => None }).collect();
    assert_eq!(commands, [CommandId::JoinPaths, CommandId::ClosePath, CommandId::SplitPath, CommandId::ReversePath, CommandId::MakeCompoundPath, CommandId::ReleaseCompoundPath, CommandId::SimplifyPaths]);
    assert!(!s.command(CommandId::JoinPaths).enabled);
    invoke(&mut s, CommandId::SelectAll);
    for (command, enabled) in [(CommandId::JoinPaths, true), (CommandId::ClosePath, true), (CommandId::SplitPath, false), (CommandId::ReversePath, true), (CommandId::MakeCompoundPath, true), (CommandId::ReleaseCompoundPath, false)] {
        assert_eq!(s.command(command).enabled, enabled, "{command:?}");
    }
    let before = object(&s);
    invoke(&mut s, CommandId::JoinPaths);
    let joined = object(&s);
    assert_eq!(joined.path_count(), 1, "two open lines join into one");
    let path = joined.paths().next().unwrap().1.clone();
    let anchors = path.geometry.subpaths()[0].len();
    assert_eq!(s.engine.document().working.vector_items.as_ref().map(|v| (*v.items).clone()), Some([path.id].into()));
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(5_000_000_000, 5_000_000_000).unwrap();
    assert_eq!(object(&s), before, "one undo step restores both lines");
    s.dispatch(UiAction::Invoke { command: CommandId::Redo }).unwrap();
    s.frame(5_100_000_000, 5_100_000_000).unwrap();
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::ReversePath);
    let reversed = object(&s).paths().next().unwrap().1.clone();
    assert_eq!(reversed.geometry.subpaths()[0].anchor(0).point(), path.geometry.subpaths()[0].anchor(anchors - 1).point());
    invoke(&mut s, CommandId::EditPoints);
    let middle = reversed.geometry.subpaths()[0].anchor(anchors / 2).point();
    let at = surface_at(&s, middle);
    press(&mut s, 300, &[at, at]);
    assert!(s.command(CommandId::SplitPath).enabled, "a selected anchor can be split");
    invoke(&mut s, CommandId::SplitPath);
    assert_eq!(object(&s).path_count(), 2);
    assert_eq!(s.engine.document().working.vector_items.as_ref().map(|v| v.items.len()), Some(2), "both pieces stay selected");
    invoke(&mut s, CommandId::Move);
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::MakeCompoundPath);
    assert_eq!(object(&s).path_count(), 1);
    assert!(s.command(CommandId::ReleaseCompoundPath).enabled);
    invoke(&mut s, CommandId::ReleaseCompoundPath);
    assert_eq!(object(&s).path_count(), 2);
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::ClosePath);
    assert!(object(&s).paths().all(|(_, path)| path.geometry.subpaths()[0].closed));
}

#[test]
fn pens_and_the_path_tool_continue_a_selected_paths_open_end() {
    let (mut s, handle) = vector_session();
    let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(handle).unwrap().clone();
    let stroke = |s: &mut UiSession<Recorder>, first: u64, from: [f64; 2], to: [f64; 2]| {
        let points: Vec<Point> = (0..=20).map(|i| { let u = f64::from(i) / 20.; surface_at(s, [from[0] + (to[0] - from[0]) * u, from[1] + (to[1] - from[1]) * u + (u * 3.1).sin() * 20.]) }).collect();
        press(s, first, &points);
    };
    stroke(&mut s, 1, [200., 200.], [600., 200.]);
    let first = object(&s).paths().next().unwrap().1.clone();
    let [_, end] = first.open_ends().unwrap();
    stroke(&mut s, 100, end, [900., 400.]);
    assert_eq!(object(&s).path_count(), 2, "without a selection a new line starts");
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(2_000_000_000, 2_000_000_000).unwrap();
    invoke(&mut s, CommandId::Move);
    let on = surface_at(&s, first.geometry.subpaths()[0].anchor(0).point());
    press(&mut s, 200, &[on, on]);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    stroke(&mut s, 300, end, [900., 400.]);
    let continued = object(&s);
    assert_eq!(continued.path_count(), 1, "a line from the selected path's end continues it");
    let path = continued.paths().next().unwrap().1;
    assert_eq!(path.id, first.id);
    assert!(path.geometry.subpaths()[0].len() > first.geometry.subpaths()[0].len());
    let [start, far] = path.open_ends().unwrap();
    assert_eq!(start, first.open_ends().unwrap()[0]);
    assert!((far[0] - 900.).abs() < 2. && (far[1] - 400.).abs() < 2., "{far:?}");
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(3_000_000_000, 3_000_000_000).unwrap();
    assert_eq!(object(&s).paths().next().unwrap().1, &first, "one undo step restores the line");
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } } }).unwrap();
    let click = |s: &mut UiSession<Recorder>, first: u64, at: [f64; 2]| { let p = surface_at(s, at); press(s, first, &[p, p]); };
    click(&mut s, 400, end);
    click(&mut s, 410, [700., 500.]);
    click(&mut s, 420, first.open_ends().unwrap()[0]);
    let closed = object(&s);
    assert_eq!(closed.path_count(), 1, "the Path tool continues the selected path");
    let path = closed.paths().next().unwrap().1;
    assert!(path.geometry.subpaths()[0].closed, "clicking the path's other end closes it");
    assert_eq!(path.geometry.subpaths()[0].len(), first.geometry.subpaths()[0].len() + 1);
}

#[test]
fn figure_options_shape_rectangles_polygons_and_stars_on_both_layer_kinds() {
    use layer_core::authored::vector::{LiveShape, ShapeKind};
    let (mut s, layer) = vector_session();
    let ids = |s: &UiSession<Recorder>| s.state.tool_settings.iter().map(|c| c.id).filter(|id| id.starts_with("figure_")).collect::<Vec<_>>();
    let tool = |s: &mut UiSession<Recorder>, shape| s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape, paint: FigurePaint::Outline } } }).unwrap();
    let drag = |s: &mut UiSession<Recorder>, first: u64| { let points = [surface_at(s, [100., 100.]), surface_at(s, [200., 160.]), surface_at(s, [300., 260.])]; press(s, first, &points); };
    let front = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().paths().next().unwrap().1.shape.as_deref().copied();
    tool(&mut s, FigureShape::Rectangle);
    assert_eq!(ids(&s), ["figure_corner_radius"]);
    s.dispatch(UiAction::SetToolSetting { id: "figure_corner_radius".into(), value: 24. }).unwrap();
    drag(&mut s, 10);
    assert!(matches!(front(&s), Some(LiveShape { kind: ShapeKind::Rectangle { radii: [24., 24., 24., 24.] }, .. })));
    tool(&mut s, FigureShape::Polygon);
    assert_eq!(ids(&s), ["figure_corners"]);
    s.dispatch(UiAction::SetToolSetting { id: "figure_corners".into(), value: 7. }).unwrap();
    assert!(s.dispatch(UiAction::SetToolSetting { id: "figure_corners".into(), value: 2. }).is_err());
    drag(&mut s, 30);
    assert!(matches!(front(&s), Some(LiveShape { kind: ShapeKind::Polygon { corners: 7 }, .. })));
    tool(&mut s, FigureShape::Star);
    assert_eq!(ids(&s), ["figure_points", "figure_inner_radius"]);
    s.dispatch(UiAction::SetToolSetting { id: "figure_inner_radius".into(), value: 0.3 }).unwrap();
    s.dispatch(UiAction::ResetToolSetting { id: "figure_points".into() }).unwrap();
    drag(&mut s, 40);
    assert!(matches!(front(&s), Some(LiveShape { kind: ShapeKind::Star { points: 5, inner }, .. }) if (inner - 0.3).abs() < 1e-6));
    s.layer_action(LayerAction::New { group: false, clipped: false }).unwrap();
    let paint = s.engine.document().drawing_content().unwrap();
    let last = |s: &UiSession<Recorder>| s.engine.backend().pending_operations.last().filter(|(target, _)| *target == paint).map(|(_, op)| op.kind.clone());
    for (shape, first) in [(FigureShape::Polygon, 50), (FigureShape::Star, 60), (FigureShape::Rectangle, 70)] {
        tool(&mut s, shape);
        drag(&mut s, first);
        assert!(matches!(last(&s), Some(layer_core::RasterOperationKind::Bake { .. })), "{shape:?} paints through a bake");
    }
    s.dispatch(UiAction::SetToolSetting { id: "figure_corner_radius".into(), value: 0. }).unwrap();
    drag(&mut s, 80);
    assert!(matches!(last(&s), Some(layer_core::RasterOperationKind::Figure(_))), "square rectangles keep the raster figure");
}

#[test]
fn painted_path_shapes_and_path_tool_carry_the_translated_selection() {
    let mut s = session(Platform::Gtk);
    let layer = s.engine.document().working.occurrence.unwrap();
    let offset = [24i64, -16];
    let mut moved = s.engine.document().scene().occurrence(layer).unwrap().clone();
    moved.offset = offset;
    let edit = layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&s.engine.document().artwork.occurrences, layer, Some(moved)).unwrap());
    s.engine.apply_edit(edit).unwrap();
    let selection = layer_core::Selection::polygon(vec![
        Point { x: 0., y: 0. },
        Point { x: 200., y: 0. },
        Point { x: 200., y: 300. },
        Point { x: 0., y: 300. },
    ]).unwrap();
    let mut working = s.engine.document().working.clone();
    working.selection = Some(selection.clone());
    s.engine.apply_edit(layer_core::Edit::Working(working)).unwrap();
    let expected = selection.translated(Point { x: -offset[0] as f32, y: -offset[1] as f32 });
    let paint = s.engine.document().drawing_content().unwrap();
    for (shape, seq) in [(FigureShape::Polygon, 10u64), (FigureShape::Star, 20), (FigureShape::Rectangle, 30)] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape, paint: FigurePaint::Fill } } }).unwrap();
        if shape == FigureShape::Rectangle {
            s.dispatch(UiAction::SetToolSetting { id: "figure_corner_radius".into(), value: 16. }).unwrap();
        }
        let (a, b) = (surface_at(&s, [80., 80.]), surface_at(&s, [280., 240.]));
        press(&mut s, seq, &[a, b]);
        let (_, op) = s.engine.backend().pending_operations.last().unwrap();
        assert!(matches!(op.kind, layer_core::RasterOperationKind::Bake { .. }), "{shape:?} paints via bake");
        assert_eq!(op.coverage.selection.as_ref(), Some(&expected), "{shape:?} carries the translated selection");
        assert_eq!(op.coverage.source.default_coverage, 0., "{shape:?} keeps non-inverted default coverage");
    }
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Fill } } }).unwrap();
    for (i, at) in [[80., 80.], [280., 160.], [80., 240.]].into_iter().enumerate() {
        let p = surface_at(&s, at);
        press(&mut s, 50 + i as u64 * 4, &[p, p]);
    }
    invoke(&mut s, CommandId::FinishPath);
    let op = s.engine.document().target_operations(paint).unwrap().last().unwrap();
    assert!(matches!(op.kind, layer_core::RasterOperationKind::Bake { .. }), "Path tool paints via bake");
    assert_eq!(op.coverage.selection.as_ref(), Some(&expected), "Path tool carries the translated selection");
    assert_eq!(op.coverage.source.default_coverage, 0., "Path tool keeps non-inverted default coverage");
}

#[test]
fn erasing_up_to_intersection_stops_at_crossing_lines() {
    let (mut s, handle) = vector_session();
    let line = |s: &mut UiSession<Recorder>, first: u64, from: [f64; 2], to: [f64; 2]| {
        let points: Vec<Point> = (0..=12).map(|i| { let u = f64::from(i) / 12.; surface_at(s, [from[0] + (to[0] - from[0]) * u, from[1] + (to[1] - from[1]) * u]) }).collect();
        press(s, first, &points);
    };
    line(&mut s, 1, [100., 300.], [700., 300.]);
    line(&mut s, 100, [300., 100.], [300., 500.]);
    line(&mut s, 200, [500., 100.], [500., 500.]);
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().path_count(), 3);
    invoke(&mut s, CommandId::Eraser);
    invoke(&mut s, CommandId::EraseToIntersection);
    assert!(s.command(CommandId::EraseToIntersection).selected && !s.command(CommandId::EraseTouchedPart).selected);
    assert_eq!(saved_settings(&s).map(|saved| saved.vector_eraser), Some(crate::VectorEraser::ToIntersection), "the eraser mode is saved");
    let highlighted: Vec<_> = s.state.tool_panels.tools.subtools.iter().take(3).map(|item| item.selected).collect();
    assert_eq!(highlighted, [false, false, true], "the Tools list highlights the chosen mode");
    s.dispatch(UiAction::SetBrushSize { value: 6. }).unwrap();
    line(&mut s, 300, [400., 290.], [400., 310.]);
    let object = s.engine.document().scene().vector_layer(handle).unwrap().clone();
    let spans: Vec<[f64; 4]> = object.paths().filter(|(_, p)| { let h = p.geometry.hull(); (h[1] - h[3]).abs() < 5. }).map(|(_, p)| p.visual_bounds()).collect();
    assert_eq!(spans.len(), 2, "{spans:?}");
    assert!(spans.iter().any(|h| (h[2] - 300.).abs() < 2.) && spans.iter().any(|h| (h[0] - 500.).abs() < 2.), "the line loses only the span between the crossings: {spans:?}");
}

#[test]
fn fill_colors_closed_paths_without_adding_a_layer() {
    let (mut s, handle) = vector_session();
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Ellipse, paint: FigurePaint::Outline } } }).unwrap();
    let drag = [surface_at(&s, [200., 200.]), surface_at(&s, [300., 260.]), surface_at(&s, [400., 320.])];
    press(&mut s, 1, &drag);
    let ellipse = s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.clone();
    s.dispatch(UiAction::SetColor { rgba: [0.2, 0.6, 0.3, 1.] }).unwrap();
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Visible } }).unwrap();
    let prohibited = |s: &mut UiSession<Recorder>| { s.cursor_input(Some(event(s, 1, PenPhase::Hover, 0.))); s.canvas_cursor().is_some_and(|c| c.segments.iter().any(|segment| segment.marker == 6.)) };
    assert!(!prohibited(&mut s), "Fill works on a vector layer");
    let layers = s.engine.document().scene().children(None).len();
    let inside = surface_at(&s, [300., 260.]);
    press(&mut s, 10, &[inside, inside]);
    let filled = s.engine.document().scene().vector_layer(handle).unwrap().find(ellipse.id).map(|p| s.engine.document().scene().vector_layer(handle).unwrap().record(p).unwrap().path().unwrap().clone()).unwrap();
    assert!(matches!(filled.style.entries[..], [layer_core::authored::vector::PaintEntry::Fill(_), layer_core::authored::vector::PaintEntry::Stroke(_)]), "a click inside a closed path fills it under its outline");
    assert_eq!(s.engine.document().scene().children(None).len(), layers, "no layer is added");
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(5_000_000_000, 5_000_000_000).unwrap();
    assert!(s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.style.entries.len() == 1, "one undo step");
}

#[test]
fn lasso_fill_adds_a_filled_path_on_vector_layers() {
    let (mut s, handle) = vector_session();
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::LassoFill } }).unwrap();
    s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.)));
    assert!(!s.canvas_cursor().is_some_and(|c| c.segments.iter().any(|segment| segment.marker == 6.)), "Lasso Fill works on a vector layer");
    let corners = [[300., 200.], [500., 200.], [500., 400.], [300., 400.], [300., 200.]];
    let ring: Vec<Point> = corners.windows(2).flat_map(|w| (0..20).map(move |i| { let u = f64::from(i) / 20.; [w[0][0] + (w[1][0] - w[0][0]) * u, w[0][1] + (w[1][1] - w[0][1]) * u] })).map(|p| surface_at(&s, p)).collect();
    press(&mut s, 1, &ring);
    let object = s.engine.document().scene().vector_layer(handle).unwrap().clone();
    assert_eq!(object.path_count(), 1);
    let path = object.paths().next().unwrap().1;
    assert!(path.geometry.subpaths()[0].closed && matches!(path.style.entries[..], [layer_core::authored::vector::PaintEntry::Fill(_)]));
    assert!(path.geometry.anchor_count() <= 6, "straight sides keep only their corners: {}", path.geometry.anchor_count());
    assert_eq!(s.engine.document().working.vector_items.as_ref().map(|v| (*v.items).clone()), Some([path.id].into()));
}

#[test]
fn merging_vector_layers_keeps_paths_and_baking_them_asks_first() {
    let (mut s, lower) = vector_session();
    draw_line(&mut s, 1, 20);
    layer(&mut s, LayerAction::NewVector);
    draw_line(&mut s, 100, 20);
    invoke(&mut s, CommandId::MergeDown);
    assert_eq!(s.state.notice, None);
    let merged = s.engine.document().scene().vector_layer(lower).expect("vector onto vector stays vector");
    assert_eq!(merged.path_count(), 2);
    s.layer_action(LayerAction::NewBelow).unwrap();
    layer(&mut s, LayerAction::Select { id: occurrence_token(lower), mask: false });
    invoke(&mut s, CommandId::MergeDown);
    let notice = s.state.notice.clone().expect("merging into paint asks first");
    let name = s.engine.document().scene().occurrence(lower).unwrap().name.to_string();
    assert!(notice.text.contains(&name), "{}", notice.text);
    assert_eq!(notice.actions.iter().map(|a| (a.id, a.label.as_str())).collect::<Vec<_>>(), [(NoticeActionId::Merge, CommandId::MergeDown.localized_label(s.localization()).as_ref())]);
    assert!(s.engine.document().scene().vector_layer(lower).is_some(), "nothing changes before the answer");
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::Merge) }).unwrap();
    assert!(s.engine.document().scene().vector_layer(lower).is_none(), "accepting bakes the paths into the paint layer");
}

fn straight(id: u64, points: &[[f64; 2]], closed: bool) -> layer_core::authored::vector::PathItem {
    use layer_core::authored::vector::*;
    let anchors: Vec<Anchor> = points.iter().map(|p| Anchor::corner(*p)).collect();
    let stroke = Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 4.);
    PathItem::new(ItemId(id), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, closed)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])))
}
fn put_paths(s: &mut UiSession<Recorder>, layer: OccurrenceHandle, paths: Vec<layer_core::authored::vector::PathItem>) {
    let object = layer_core::authored::vector::VectorObject::from_records(paths.into_iter().map(layer_core::authored::vector::Record::Path).collect());
    let edit = s.engine.document().vector_object_edit(layer, object).unwrap();
    s.layer_edit(edit).unwrap();
    s.frame(1, 1).unwrap();
}
fn path_ids(s: &UiSession<Recorder>, layer: OccurrenceHandle) -> Vec<layer_core::authored::vector::ItemId> {
    s.engine.document().scene().vector_layer(layer).unwrap().paths().map(|(_, path)| path.id).collect()
}

#[test]
fn vector_fill_prefers_painted_paths_at_equal_area_without_skipping_inner_outlines() {
    use layer_core::authored::vector::{Cap,Join,PaintEntry};
    for platform in Platform::ALL {
        let (mut s,layer)=vector_session_on(platform);
        s.dispatch(UiAction::SetColor {rgba:[0.1,0.7,0.3,1.]}).unwrap();
        let outline=straight(1,&[[100.,100.],[400.,100.],[400.,400.],[100.,400.]],true);
        let mut painted=outline.clone();painted.id=layer_core::authored::vector::ItemId(2);
        painted.style=Arc::new(s.vector_figure_style(FigurePaint::Fill,Cap::Butt,Join::Miter).unwrap());
        let inner=straight(3,&[[200.,200.],[300.,200.],[300.,300.],[200.,300.]],true);
        put_paths(&mut s,layer,vec![outline.clone(),painted.clone(),inner.clone()]);
        s.layer_action(LayerAction::Tool {tool:LayerCanvasTool::Region {fill:true,source:crate::RegionSource::Editing}}).unwrap();
        let original=s.engine.document().scene().vector_layer(layer).unwrap().clone();let checkpoint=s.engine.checkpoint();
        let point=surface_at(&s,[150.,150.]);press(&mut s,10,&[point,point]);
        assert_eq!(s.engine.checkpoint(),checkpoint,"{platform:?}: painted face repeat is a no-op");
        assert_eq!(s.engine.document().scene().vector_layer(layer),Some(&original));
        s.dispatch(UiAction::SetColor {rgba:[0.8,0.2,0.1,1.]}).unwrap();
        let point=surface_at(&s,[250.,250.]);press(&mut s,20,&[point,point]);
        let changed=s.engine.document().scene().vector_layer(layer).unwrap();
        assert_eq!(changed.paths().find(|(_,p)|p.id==outline.id).unwrap().1,&outline);
        assert_eq!(changed.paths().find(|(_,p)|p.id==painted.id).unwrap().1,&painted);
        assert!(matches!(changed.paths().find(|(_,p)|p.id==inner.id).unwrap().1.style.entries[..],[PaintEntry::Fill(_),PaintEntry::Stroke(_)]));
        invoke(&mut s,CommandId::Undo);assert_eq!(s.engine.checkpoint(),checkpoint);
        assert_eq!(s.engine.document().scene().vector_layer(layer),Some(&original));
    }
}

#[test]
fn fill_ignores_clicks_off_the_canvas_and_fills_that_change_nothing() {
    for platform in Platform::ALL {for source in [crate::RegionSource::Visible,crate::RegionSource::Editing] {
        let (mut s, handle) = vector_session_on(platform);
        put_paths(&mut s, handle, vec![straight(1, &[[-100., 100.], [400., 100.], [400., 400.], [-100., 400.]], true)]);
        s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source } }).unwrap();
        let steps = |s: &UiSession<Recorder>| (s.engine.document().scene().children(None).len(), s.engine.checkpoint());
        let click = |s: &mut UiSession<Recorder>, first: u64, at: [f64; 2]| { let p = surface_at(s, at); press(s, first, &[p, p]); };
        let before = steps(&s);
        click(&mut s, 10, [-50., 250.]);
        assert_eq!(steps(&s), before, "a click off the canvas adds no layer");
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
        click(&mut s, 20, [250., 250.]);
        assert_eq!(steps(&s), before, "transparent paint inside an unfilled outline has nothing to remove");
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
        click(&mut s, 30, [250., 250.]);
        let filled = steps(&s);
        assert!(filled.0 == before.0 && filled.1 != before.1, "a click inside fills the outline");
        click(&mut s, 40, [250., 250.]);
        assert_eq!(steps(&s), filled, "{platform:?} {source:?}: the same fill again adds no undo step");
    }}
}

#[test]
fn select_all_takes_only_the_paths_the_move_tool_can_pick() {
    use layer_core::authored::vector::ItemId;
    let (mut s, handle) = vector_session();
    let mut hidden = straight(2, &[[100., 400.], [600., 400.]], false);
    hidden.hidden = true;
    let mut locked = straight(3, &[[100., 500.], [600., 500.]], false);
    locked.locked = true;
    put_paths(&mut s, handle, vec![straight(1, &[[100., 300.], [600., 300.]], false), hidden, locked]);
    invoke(&mut s, CommandId::SelectAll);
    assert_eq!(s.engine.document().working.vector_items.as_ref().map(|v| (*v.items).clone()), Some([ItemId(1)].into()));
    invoke(&mut s, CommandId::ClearSelected);
    assert_eq!(path_ids(&s, handle), [ItemId(2), ItemId(3)], "Delete leaves hidden and locked paths");
    invoke(&mut s, CommandId::SelectAll);
    assert!(s.engine.document().working.vector_items.is_none() && s.engine.document().working.selection.is_some(), "with nothing to pick Select All selects pixels");
}

#[test]
fn delete_removes_paths_only_while_their_unlocked_layer_is_edited() {
    let (mut s, handle) = vector_session();
    put_paths(&mut s, handle, vec![straight(1, &[[100., 300.], [300., 300.], [500., 300.], [700., 300.]], false), straight(2, &[[100., 500.], [700., 500.]], false)]);
    let id = occurrence_token(handle);
    let anchors = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(handle).unwrap().anchor_count();
    invoke(&mut s, CommandId::SelectAll);
    select(&mut s, rectangle([0., 0., 50., 50.]));
    assert_eq!(s.command(CommandId::ClearSelected).label.as_ref(), "Delete", "with pixels selected too, Delete names what it removes");
    layer(&mut s, LayerAction::Lock { id, value: true });
    let command = s.command(CommandId::ClearSelected);
    assert_eq!((command.enabled, command.disabled_reason.as_deref()), (false, Some(s.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).as_ref())));
    layer(&mut s, LayerAction::Lock { id, value: false });
    layer(&mut s, LayerAction::AddMask { id, replace: false });
    layer(&mut s, LayerAction::Select { id, mask: true });
    let _ = s.dispatch(UiAction::Invoke { command: CommandId::ClearSelected });
    s.frame(2_000_000_000, 2_000_000_000).unwrap();
    assert_eq!(anchors(&s), 6, "editing the mask leaves the paths alone");
    layer(&mut s, LayerAction::Select { id, mask: false });
    invoke(&mut s, CommandId::EditPoints);
    let at = surface_at(&s, [300., 300.]);
    press(&mut s, 10, &[at, at]);
    invoke(&mut s, CommandId::Deselect);
    select(&mut s, rectangle([0., 0., 50., 50.]));
    let _ = s.dispatch(UiAction::Invoke { command: CommandId::ClearSelected });
    s.frame(3_000_000_000, 3_000_000_000).unwrap();
    assert_eq!(anchors(&s), 6, "an anchor of a path that is no longer selected stays");
}

#[test]
fn undo_waits_for_vector_lines_erasing_and_drags_to_finish() {
    let (mut s, handle) = vector_session();
    put_paths(&mut s, handle, vec![straight(1, &[[100., 300.], [700., 300.]], false), straight(2, &[[100., 500.], [700., 500.]], false)]);
    let hold = |s: &mut UiSession<Recorder>, first: u64, points: &[[f64; 2]]| for (i, point) in points.iter().enumerate() {
        let mut e = event(s, first + i as u64, if i == 0 { PenPhase::Down } else { PenPhase::Move }, 0.5);
        e.surface_position = surface_at(s, *point);
        s.pen(e);
        s.frame(e.timestamp_ns, e.timestamp_ns).unwrap();
    };
    let release = |s: &mut UiSession<Recorder>, sequence: u64, point: [f64; 2]| {
        let mut e = event(s, sequence, PenPhase::Up, 0.5);
        e.surface_position = surface_at(s, point);
        s.pen(e);
        s.frame(e.timestamp_ns, e.timestamp_ns).unwrap();
    };
    let held = |s: &UiSession<Recorder>| !s.command(CommandId::Undo).enabled && !s.command(CommandId::SelectAll).enabled;
    hold(&mut s, 10, &[[200., 700.], [300., 720.], [400., 740.]]);
    assert!(held(&s), "drawing a path holds Undo");
    release(&mut s, 13, [500., 750.]);
    assert_eq!(path_ids(&s, handle).len(), 3);
    invoke(&mut s, CommandId::Eraser);
    invoke(&mut s, CommandId::EraseWholePaths);
    hold(&mut s, 20, &[[400., 250.], [400., 350.]]);
    assert!(held(&s), "erasing holds Undo");
    release(&mut s, 22, [400., 360.]);
    invoke(&mut s, CommandId::Move);
    hold(&mut s, 30, &[[100., 500.], [150., 520.]]);
    assert!(held(&s), "dragging paths holds Undo");
    release(&mut s, 32, [200., 540.]);
    let ids = path_ids(&s, handle);
    assert_eq!(ids.len(), 2, "the erased line is gone");
    for count in [2, 3, 2] {
        s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        s.frame(9_000_000_000, 9_000_000_000).unwrap();
        assert_eq!(path_ids(&s, handle).len(), count, "each gesture is one undo step in order");
    }
}

#[test]
fn split_needs_an_anchor_inside_a_path_and_reverse_takes_a_dot() {
    let (mut s, handle) = vector_session();
    let at = surface_at(&s, [800., 800.]);
    press(&mut s, 1, &[at, at]);
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().anchor_count(), 1, "a tap draws a dot");
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::ReversePath);
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().anchor_count(), 1, "a dot reverses to itself");
    put_paths(&mut s, handle, vec![straight(1, &[[100., 300.], [300., 300.], [500., 300.]], false)]);
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::EditPoints);
    let click = |s: &mut UiSession<Recorder>, first: u64, point: [f64; 2]| { let p = surface_at(s, point); press(s, first, &[p, p]); };
    click(&mut s, 10, [100., 300.]);
    assert!(!s.command(CommandId::SplitPath).enabled, "an open end is not a place to split");
    click(&mut s, 20, [300., 300.]);
    assert!(s.command(CommandId::SplitPath).enabled);
    invoke(&mut s, CommandId::SplitPath);
    assert_eq!(path_ids(&s, handle).len(), 2);
    put_paths(&mut s, handle, vec![straight(1, &[[500., 500.]], false)]);
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::EditPoints);
    let checkpoint = s.engine.checkpoint();
    click(&mut s, 30, [500., 500.]);
    click(&mut s, 32, [500., 500.]);
    assert_eq!(s.engine.checkpoint(), checkpoint, "a dot's anchor has no smooth form, so a double-click adds no undo step");
}

#[test]
fn a_setting_refusal_closes_when_another_brush_is_chosen() {
    let (mut s, _) = vector_session();
    s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size_jitter".into(), value: 0.4 }).unwrap();
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size_jitter".into(), value: 0.5 }).unwrap();
    draw_line(&mut s, 1, 10);
    let notice = s.state.notice.clone().expect("a vector refusal");
    assert_eq!(notice.actions[0].id, NoticeActionId::ResetSetting);
    s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
    assert_eq!(s.state.notice, None, "the refusal names G-Pen's setting");
    assert!(s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::ResetSetting) }).is_err());
    assert_eq!(s.tools.brush(DefaultBrushPreset::Monoline as u32).unwrap().shape.size_jitter, 0.4, "Monoline keeps its own setting");
}

#[test]
fn every_vector_tool_result_reopens_from_a_package_unchanged() {
    use layer_core::{EffectValue, authored::vector::PathItem};
    let (mut s, handle) = vector_session();
    let token = occurrence_token(handle);
    let drag = |s: &mut UiSession<Recorder>, first: u64, from: [f64; 2], to: [f64; 2]| { let points = [surface_at(s, from), surface_at(s, [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5]), surface_at(s, to)]; press(s, first, &points); };
    let click = |s: &mut UiSession<Recorder>, first: u64, at: [f64; 2]| { let p = surface_at(s, at); press(s, first, &[p, p]); };
    let pen_line = |s: &UiSession<Recorder>| -> PathItem { s.engine.document().scene().vector_layer(handle).unwrap().paths().map(|(_, p)| p.clone()).find(|p| p.style.strokes().next().is_some_and(|s| s.profile.is_some())).expect("the pen line") };
    draw_line(&mut s, 1, 60);
    click(&mut s, 70, [900., 900.]);
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Both } } }).unwrap();
    for (i, at) in [[600., 100.], [700., 160.], [650., 240.]].into_iter().enumerate() { click(&mut s, 80 + i as u64 * 5, at); }
    click(&mut s, 99, [601., 101.]);
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::MakeCompoundPath);
    invoke(&mut s, CommandId::ReleaseCompoundPath);
    for (shape, paint, first) in [(FigureShape::Rectangle, FigurePaint::Both, 100), (FigureShape::Ellipse, FigurePaint::Outline, 110), (FigureShape::Polygon, FigurePaint::Fill, 120), (FigureShape::Star, FigurePaint::Both, 130), (FigureShape::Line, FigurePaint::Outline, 140)] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape, paint } } }).unwrap();
        if shape == FigureShape::Rectangle { s.dispatch(UiAction::SetToolSetting { id: "figure_corner_radius".into(), value: 12. }).unwrap(); }
        drag(&mut s, first, [20. + (first - 100) as f64 * 9., 600.], [100. + (first - 100) as f64 * 9., 680.]);
    }
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::TransformFlipVertical);
    invoke(&mut s, CommandId::TransformRotateRight);
    for (key, value) in [("path_corners", EffectValue::Choice(0)), ("path_miter_limit", EffectValue::Number(9.)), ("path_overlaps", EffectValue::Choice(1))] {
        s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: token, key: key.into(), value } }).unwrap();
    }
    invoke(&mut s, CommandId::EditPoints);
    let line = pen_line(&s);
    click(&mut s, 300, line.geometry.subpaths()[0].anchor(line.geometry.subpaths()[0].len() / 2).point());
    invoke(&mut s, CommandId::SplitPath);
    invoke(&mut s, CommandId::Eraser);
    invoke(&mut s, CommandId::EraseTouchedPart);
    s.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
    let [x, y] = { let line = pen_line(&s); line.geometry.subpaths()[0].segment(0).point(0.5) };
    let across = [surface_at(&s, [x - 10., y - 10.]), surface_at(&s, [x + 10., y + 10.])];
    press(&mut s, 400, &across);
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::LassoFill }).unwrap();
    let ring: Vec<Point> = [[700., 700.], [820., 700.], [700., 820.], [820., 820.], [700., 700.]].windows(2).flat_map(|w| (0..10).map(move |i| { let u = f64::from(i) / 10.; [w[0][0] + (w[1][0] - w[0][0]) * u, w[0][1] + (w[1][1] - w[0][1]) * u] })).map(|p| surface_at(&s, p)).collect();
    press(&mut s, 500, &ring);
    for t in 0..20 { s.frame(9_000_000_000 + t * 16_000_000, 9_000_000_000 + t * 16_000_000).unwrap(); }
    let document = s.engine.document();
    let object = document.scene().vector_layer(handle).unwrap();
    object.validate().unwrap();
    let count = |test: fn(&PathItem) -> bool| object.paths().filter(|(_, p)| test(p)).count();
    assert!(count(|p| p.shape.is_some()) == 4 && count(|p| p.geometry.anchor_count() == 1) == 1 && count(|p| p.style.strokes().next().is_some_and(|s| s.profile.is_some())) >= 3 && count(|p| p.fill_rule == layer_core::authored::vector::FillRule::EvenOdd) >= 1,
        "shapes, a dot, cut pen lines and holes are all in the layer: {} paths", object.path_count());
    let reopened = package_roundtrip(document);
    assert_eq!(reopened.scene().order().iter().find_map(|h| reopened.scene().vector_layer(*h)), Some(object), "the paths reopen unchanged");
}

#[test]
fn every_tool_shows_the_refusal_cursor_on_a_locked_vector_layer() {
    let (mut s, handle) = vector_session();
    let prohibited = |s: &mut UiSession<Recorder>| { s.cursor_input(Some(event(s, 1, PenPhase::Hover, 0.))); s.canvas_cursor().is_some_and(|c| c.segments.iter().any(|segment| segment.marker == 6.)) };
    let tools: [fn(&mut UiSession<Recorder>); 5] = [
        |s| s.select_brush(DefaultBrushPreset::GPen as u32).unwrap(),
        |s| { invoke(s, CommandId::Eraser); },
        |s| s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline } }).unwrap(),
        |s| s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::LassoFill }).unwrap(),
        |s| s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Visible } }).unwrap(),
    ];
    for (i, tool) in tools.iter().enumerate() {
        tool(&mut s);
        assert!(!prohibited(&mut s), "tool {i} works on the unlocked layer");
        layer(&mut s, LayerAction::Lock { id: occurrence_token(handle), value: true });
        assert!(prohibited(&mut s), "tool {i} shows the refusal before contact on the locked layer");
        layer(&mut s, LayerAction::Lock { id: occurrence_token(handle), value: false });
    }
}

#[test]
fn explicitly_cancelled_vector_gestures_leave_the_paths_and_history_alone() {
    let (mut s, handle) = vector_session();
    put_paths(&mut s, handle, vec![straight(1, &[[100., 300.], [400., 300.], [700., 300.]], false), straight(2, &[[100., 500.], [700., 500.]], false)]);
    let before = (s.engine.document().scene().vector_layer(handle).unwrap().clone(), s.engine.checkpoint());
    let state = |s: &UiSession<Recorder>| (s.engine.document().scene().vector_layer(handle).unwrap().clone(), s.engine.checkpoint());
    let cancel_after = |s: &mut UiSession<Recorder>, first: u64, points: &[[f64; 2]]| {
        for (i, point) in points.iter().enumerate() {
            let mut e = event(s, first + i as u64, if i == 0 { PenPhase::Down } else { PenPhase::Move }, 0.5);
            e.surface_position = surface_at(s, *point);
            s.pen(e);
            s.frame(e.timestamp_ns, e.timestamp_ns).unwrap();
        }
        let mut e=event(s,first+points.len() as u64,PenPhase::Cancel,0.5);
        e.surface_position=surface_at(s,points[points.len()-1]);
        s.admit_pen(e);
        s.frame(e.timestamp_ns,e.timestamp_ns).unwrap();
    };
    cancel_after(&mut s, 10, &[[100., 700.], [300., 720.], [500., 760.]]);
    assert_eq!(state(&s), before, "a cancelled line adds no path");
    assert!(s.engine.backend().vector_preview.is_none());
    invoke(&mut s, CommandId::Eraser);
    invoke(&mut s, CommandId::EraseWholePaths);
    cancel_after(&mut s, 20, &[[400., 250.], [400., 550.]]);
    assert_eq!(state(&s), before, "a cancelled erase puts the paths back");
    invoke(&mut s, CommandId::Move);
    s.interaction.modifiers = Modifiers { alt: true, ..Modifiers::default() };
    cancel_after(&mut s, 30, &[[100., 500.], [200., 560.]]);
    s.interaction.modifiers = Modifiers::default();
    assert_eq!(state(&s), before, "a cancelled Alt-drag leaves no copies");
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::EditPoints);
    cancel_after(&mut s, 40, &[[400., 300.], [450., 350.], [500., 400.]]);
    assert_eq!(state(&s), before, "a cancelled anchor drag puts the anchor back");
    assert!(s.command(CommandId::Undo).enabled, "the canvas is idle again");
}

#[test]
fn join_paths_merges_ends_within_six_screen_pixels() {
    for (gap, anchors) in [(4.5, 3), (8., 4)] {
        let (mut s, handle) = vector_session();
        let px = s.document_per_surface_pixel();
        put_paths(&mut s, handle, vec![straight(1, &[[100., 300.], [400., 300.]], false), straight(2, &[[400. + gap * px, 300.], [700., 300.]], false)]);
        invoke(&mut s, CommandId::SelectAll);
        invoke(&mut s, CommandId::JoinPaths);
        assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().anchor_count(), anchors, "ends {gap} screen pixels apart");
    }
}

#[test]
fn polygon_and_star_options_hold_three_to_a_hundred_corners_and_inner_radii_up_to_one() {
    use layer_core::authored::vector::{LiveShape, ShapeKind};
    let (mut s, handle) = vector_session();
    let set = |s: &mut UiSession<Recorder>, id: &str, value: f32| s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).is_ok();
    let drag = |s: &mut UiSession<Recorder>, first: u64| { let points = [surface_at(s, [100., 100.]), surface_at(s, [200., 160.]), surface_at(s, [300., 260.])]; press(s, first, &points); };
    let front = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.clone();
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Polygon, paint: FigurePaint::Outline } } }).unwrap();
    assert_eq!([2.4, 3., 100., 100.6, 0.].map(|v| set(&mut s, "figure_corners", v)), [false, true, true, false, false]);
    drag(&mut s, 10);
    assert!(matches!(front(&s).shape.as_deref(), Some(LiveShape { kind: ShapeKind::Polygon { corners: 100 }, .. })) && front(&s).geometry.anchor_count() == 100);
    assert!(set(&mut s, "figure_corners", 6.6));
    drag(&mut s, 20);
    assert!(matches!(front(&s).shape.as_deref(), Some(LiveShape { kind: ShapeKind::Polygon { corners: 7 }, .. })), "corners round to whole numbers");
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Star, paint: FigurePaint::Outline } } }).unwrap();
    assert_eq!([0., 0.04, 1., 1.01].map(|v| set(&mut s, "figure_inner_radius", v)), [false, false, true, false]);
    assert!(set(&mut s, "figure_points", 100.));
    drag(&mut s, 30);
    let star = front(&s);
    assert!(matches!(star.shape.as_deref(), Some(LiveShape { kind: ShapeKind::Star { points: 100, inner }, .. }) if *inner == 1.) && star.geometry.anchor_count() == 200);
    star.validate().unwrap();
}

#[test]
fn the_eraser_mode_and_outline_width_choice_come_back_with_the_preferences() {
    let (mut s, handle) = vector_session();
    put_paths(&mut s, handle, vec![straight(1, &[[100., 300.], [700., 300.]], false), straight(2, &[[400., 100.], [400., 500.]], false)]);
    invoke(&mut s, CommandId::Eraser);
    invoke(&mut s, CommandId::EraseToIntersection);
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::ScaleOutlineWidths);
    let saved = serde_json::to_string(&saved_settings(&s).expect("the choices are saved")).unwrap();
    let (mut restored, layer) = vector_session();
    restored.dispatch(UiAction::RestoreSettings { settings: Box::new(serde_json::from_str(&saved).unwrap()) }).unwrap();
    put_paths(&mut restored, layer, vec![straight(1, &[[100., 300.], [700., 300.]], false), straight(2, &[[400., 100.], [400., 500.]], false)]);
    invoke(&mut restored, CommandId::Eraser);
    assert!(restored.command(CommandId::EraseToIntersection).selected);
    restored.dispatch(UiAction::SetBrushSize { value: 6. }).unwrap();
    let across = [surface_at(&restored, [200., 290.]), surface_at(&restored, [200., 310.])];
    press(&mut restored, 10, &across);
    let spans: Vec<[f64; 4]> = restored.engine.document().scene().vector_layer(layer).unwrap().paths().map(|(_, p)| p.geometry.hull()).filter(|h| h[1] == h[3]).collect();
    assert!(spans.len() == 1 && (spans[0][0] - 400.).abs() < 0.5, "the restored eraser stops at the crossing: {spans:?}");
    invoke(&mut restored, CommandId::SelectAll);
    assert!(!restored.command(CommandId::ScaleOutlineWidths).selected, "outline widths stay as chosen");
}

#[test]
fn layer_changes_finish_the_path_before_switching_or_locking() {
    for lock in [false, true] {
        let (mut s, layer_id) = vector_session();
        s.object_tool(LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline }).unwrap();
        for (i, at) in [[100., 100.], [300., 120.], [200., 300.]].into_iter().enumerate() {
            let point = surface_at(&s, at);
            press(&mut s, 10 + i as u64 * 5, &[point, point]);
        }
        layer(&mut s, if lock { LayerAction::Lock { id: occurrence_token(layer_id), value: true } } else { LayerAction::New { group: false, clipped: false } });
        assert!(!s.vector_paths.drafting());
        assert_eq!(s.engine.document().scene().vector_layer(layer_id).unwrap().path_count(), 1);
    }
}

#[test]
fn vector_refusal_actions_check_the_layer_when_pressed() {
    let (mut s, handle) = vector_session();
    let text = |s: &UiSession<Recorder>, id| s.localization().text(id).to_string();
    draw_line(&mut s, 1, 20);
    let refusal = |s: &mut UiSession<Recorder>, first: u64| {
        s.select_brush(DefaultBrushPreset::Pencil as u32).unwrap();
        draw_line(s, first, 10);
        s.state.notice.clone().expect("a vector refusal")
    };
    let notice = refusal(&mut s, 100);
    let count = s.engine.document().scene().children(None).len();
    layer(&mut s, LayerAction::Lock { id: occurrence_token(handle), value: true });
    let change = s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::RasterizeLayer) }).unwrap();
    assert_ne!(change.regions & regions::HOST, 0);
    assert_eq!(s.state.notice.as_ref().map(|n| n.text.clone()), Some(text(&s, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED)));
    assert!(s.engine.document().scene().vector_layer(handle).is_some(), "a locked layer keeps its paths");
    layer(&mut s, LayerAction::Lock { id: occurrence_token(handle), value: false });
    let notice = refusal(&mut s, 200);
    let revision = s.engine.document().revision;
    layer(&mut s, LayerAction::Delete { id: occurrence_token(handle) });
    let deleted = s.engine.document().clone();
    let change = s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::NewPaintLayer) }).unwrap();
    assert_ne!(change.regions & regions::HOST, 0);
    let stale = s.state.notice.clone().expect("the stale action explains itself");
    assert_eq!(stale.text, text(&s, MessageId::OBJECTS_NOTICE_STALE));
    assert!(stale.actions.is_empty());
    for action in [NoticeActionId::UseVectorPen, NoticeActionId::NewPaintLayer, NoticeActionId::RasterizeLayer] {
        assert!(s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(action) }).is_err(), "the old notice is gone");
    }
    assert_ne!(deleted.revision, revision);
    assert_eq!(s.engine.document().scene().children(None).len(), count - 1, "no action reaches a deleted layer");
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Pencil as u32);
}

#[test]
fn path_tools_with_transparent_paint_ask_for_a_color() {
    let (mut s, handle) = vector_session();
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
    let ask = s.localization().text(MessageId::COMMANDS_PATHS_NEED_A_COLOR).to_string();
    for (first, tool) in [(10, LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline }), (20, LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline }), (30, LayerCanvasTool::LassoFill)] {
        s.layer_action(LayerAction::Tool { tool }).unwrap();
        let points = [surface_at(&s, [100., 100.]), surface_at(&s, [200., 160.]), surface_at(&s, [300., 260.])];
        press(&mut s, first, &points);
        assert_eq!(s.state.notice.as_ref().map(|n| (n.text.as_str(), n.actions.len())), Some((ask.as_str(), 0)), "{tool:?}");
        s.dismiss_notice();
    }
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().path_count(), 0);
}

#[test]
fn the_pens_eraser_end_erases_paths_and_hands_back_the_pen() {
    let (mut s, handle) = vector_session();
    put_paths(&mut s, handle, vec![straight(1, &[[100., 300.], [700., 300.]], false)]);
    for (i, y) in [250., 300., 350.].into_iter().enumerate() {
        let phase = [PenPhase::Down, PenPhase::Move, PenPhase::Up][i];
        let mut e = PenEvent { tool: ToolKind::Eraser, ..event(&s, 10 + i as u64, phase, 0.8) };
        e.surface_position = surface_at(&s, [400., y]);
        s.pen(e);
        s.frame(e.timestamp_ns, e.timestamp_ns).unwrap();
    }
    s.pen(PenEvent { tool: ToolKind::Eraser, ..event(&s, 20, PenPhase::Hover, 0.) });
    s.pen(event(&s, 21, PenPhase::Hover, 0.));
    s.frame(300_000_000, 300_000_000).unwrap();
    assert_eq!(path_ids(&s, handle).len(), 2, "the eraser end cuts the path");
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::GPen as u32, "the pen tip draws paths again");
    draw_line(&mut s, 100, 20);
    assert_eq!(path_ids(&s, handle).len(), 3);
}

#[test]
fn soft_or_light_pens_name_hardness_or_flow_in_the_refusal_and_other_settings_still_draw() {
    for (setting, value) in [("hardness", 0.5), ("flow", 0.6)] {
        let (mut s, handle) = vector_session();
        s.dispatch(UiAction::SetToolSetting { id: setting.into(), value }).unwrap();
        assert_eq!(s.state.tool_set.subtools.iter().find(|item| item.action == UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).map(|item| item.disabled_reason.is_some()), Some(true), "{setting} dims G-Pen");
        draw_line(&mut s, 1, 10);
        let notice = s.state.notice.clone().expect("a vector refusal");
        let label = s.state.tool_settings.iter().find(|control| control.id == setting).unwrap().label.clone();
        let mut args = FluentArgs::new(); args.set("layer", s.engine.document().scene().occurrence(handle).unwrap().name.to_string()); args.set("setting", label.as_ref()); args.set("brush", "G-Pen");
        assert_eq!(notice.text, s.localization().format(MessageId::OBJECTS_VECTOR_REFUSAL_SETTING, &args));
        assert_eq!(notice.actions[0].id, NoticeActionId::ResetSetting);
        s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::ResetSetting) }).unwrap();
        draw_line(&mut s, 100, 20);
        assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().path_count(), 1, "after Reset G-Pen draws a path");
    }
    let (mut s, handle) = vector_session();
    let paint = s.engine.document().scene().children(None).iter().copied().find(|h| s.engine.document().scene().paint_source(*h).is_some()).unwrap();
    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    s.dispatch(UiAction::SetToolSetting { id: "rotation_jitter".into(), value: 0.5 }).unwrap();
    layer(&mut s, LayerAction::Select { id: occurrence_token(handle), mask: false });
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 1. }).unwrap();
    draw_line(&mut s, 1, 20);
    assert_eq!((s.engine.document().scene().vector_layer(handle).unwrap().path_count(), s.state.notice.as_ref()), (1, None), "rotation variation and harder edges still draw paths");
}

#[test]
fn fill_takes_the_innermost_path_around_the_click() {
    use layer_core::authored::vector::{ItemId, PaintEntry};
    let (mut s, handle) = vector_session();
    let square = |id: u64, [x0, y0, x1, y1]: [f64; 4]| straight(id, &[[x0, y0], [x1, y0], [x1, y1], [x0, y1]], true);
    put_paths(&mut s, handle, vec![square(1, [100., 100., 600., 600.]), square(2, [200., 200., 300., 300.]), square(3, [400., 400., 700., 700.])]);
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Visible } }).unwrap();
    let filled = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(handle).unwrap().paths()
        .filter(|(_, p)| p.style.entries.iter().any(|e| matches!(e, PaintEntry::Fill(_)))).map(|(_, p)| p.id).collect::<Vec<_>>();
    let click = |s: &mut UiSession<Recorder>, first: u64, at: [f64; 2]| { let p = surface_at(s, at); press(s, first, &[p, p]); };
    click(&mut s, 10, [250., 250.]);
    assert_eq!(filled(&s), [ItemId(2)], "a click inside a nested path fills it, though the outer path is in front");
    click(&mut s, 20, [150., 150.]);
    assert_eq!(filled(&s), [ItemId(1), ItemId(2)]);
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(5_000_000_000, 5_000_000_000).unwrap();
    click(&mut s, 30, [500., 500.]);
    assert_eq!(filled(&s), [ItemId(2), ItemId(3)], "where paths overlap, the smaller one around the click fills");
}

#[test]
fn the_new_paint_layer_below_notice_action_preserves_the_vector_clip() {
    let mut s = session(Platform::Gtk);
    let base = s.engine.document().working.occurrence.unwrap();
    layer(&mut s, LayerAction::NewVector);
    let vector = s.engine.document().working.occurrence.unwrap();
    let document = s.engine.document();
    let mut clipped = document.scene().occurrence(vector).unwrap().clone();
    clipped.attachment = layer_core::Attachment::Clip;
    s.engine.apply_edit(layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&document.artwork.occurrences, vector, Some(clipped)).unwrap())).unwrap();
    s.refresh_document();
    put_paths(&mut s, vector, vec![straight(1, &[[100., 100.], [400., 100.], [400., 400.], [100., 400.]], true)]);
    let placed = |s: &UiSession<Recorder>| {
        let doc = s.engine.document();
        let new = doc.working.occurrence.unwrap();
        let order = doc.scene().children(None).to_vec();
        let at = |h| order.iter().position(|o| *o == h).unwrap();
        assert!(doc.scene().paint_source(new).is_some());
        assert_eq!(at(new), at(vector) + 1, "the paint layer sits directly under the lines");
        assert_eq!(doc.clipping_base(new), Some(base), "and clips to the same base");
    };
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } }).unwrap();
    let start = surface_at(&s, [100., 100.]);
    press(&mut s, 20, &[start, Point { x: start.x + 80., y: start.y }]);
    let notice = s.state.notice.clone().expect("a vector refusal");
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::NewPaintLayerBelow) }).unwrap();
    placed(&s);
}

#[test]
fn one_flatten_notice_names_hidden_layers_and_vector_layers() {
    let (mut s, vector) = vector_session();
    draw_line(&mut s, 1, 20);
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let hidden = s.engine.document().working.occurrence.unwrap();
    layer(&mut s, LayerAction::Visibility { id: occurrence_token(hidden), value: false });
    invoke(&mut s, CommandId::FlattenImage);
    let notice = s.state.notice.clone().expect("Flatten asks first");
    let mut args = FluentArgs::new();
    args.set("count", 1);
    args.set("layers", s.engine.document().scene().occurrence(vector).unwrap().name.to_string());
    assert_eq!(notice.text, s.localization().format(MessageId::OBJECTS_FLATTEN_DISCARDS_HIDDEN_LAYERS_AND_PATHS, &args));
    assert_eq!(notice.actions.iter().map(|a| a.id).collect::<Vec<_>>(), [NoticeActionId::Flatten]);
    s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::Flatten) }).unwrap();
    assert_eq!(s.state.notice, None, "accepting flattens without asking again");
    assert!(s.engine.document().scene().vector_layer(vector).is_none());
}

#[test]
fn choosing_a_tool_that_cannot_change_a_vector_layer_explains_at_once() {
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::Pencil as u32).unwrap();
    let paint = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::Move);
    layer(&mut s, LayerAction::NewVector);
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Pencil as u32, "the Move tool keeps the brush");
    assert_eq!(s.state.notice, None, "making the layer explains nothing");
    let actions = |s: &UiSession<Recorder>| s.state.notice.as_ref().map(|n| n.actions.iter().map(|a| a.id).collect::<Vec<_>>());
    let brush = Some(vec![NoticeActionId::UseVectorPen, NoticeActionId::NewPaintLayer, NoticeActionId::RasterizeLayer]);
    layer(&mut s, LayerAction::Tool { tool: LayerCanvasTool::Paint });
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::Pencil as u32, "the chosen brush stays");
    assert_eq!(actions(&s), brush, "before any stroke");
    invoke(&mut s, CommandId::Pen);
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::GPen as u32);
    assert_eq!(s.state.notice, None, "a pen that draws paths clears the explanation");
    for (command, expected) in [(CommandId::Brush, brush.clone()), (CommandId::Sculpt, brush.clone()), (CommandId::Pen, None), (CommandId::Brush, brush.clone()),
        (CommandId::Gradient, Some(vec![NoticeActionId::NewPaintLayerBelow, NoticeActionId::RasterizeLayer])), (CommandId::Eraser, None),
        (CommandId::Airbrush, brush.clone()), (CommandId::Fill, None), (CommandId::Brush, brush.clone()), (CommandId::EncloseFill, None),
        (CommandId::Brush, brush.clone()), (CommandId::PaintUnfilled, None), (CommandId::Brush, brush),
        (CommandId::Figure, None), (CommandId::Move, None), (CommandId::EditPoints, None)] {
        invoke(&mut s, command);
        assert_eq!(actions(&s), expected, "{command:?}");
    }
    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    invoke(&mut s, CommandId::Brush);
    assert_eq!(s.state.notice, None, "paint layers take every brush");
}

#[test]
fn choosing_pen_after_leaving_a_vector_layer_keeps_the_pen() {
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::Pencil as u32).unwrap();
    let paint = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::NewVectorLayer);
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::GPen as u32, "a new vector layer picks a pen that draws paths");
    invoke(&mut s, CommandId::Move);
    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    invoke(&mut s, CommandId::Pen);
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::GPen as u32, "Pen gives the pen, not the brush held before the vector layer");
}

#[test]
fn sketch_reaches_paths_from_select_and_scale_rotate() {
    let (mut s, handle) = vector_session();
    let paint = s.engine.document().scene().children(None).iter().copied().find(|h| s.engine.document().scene().paint_source(*h).is_some()).unwrap();
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    draw_line(&mut s, 1, 20);
    assert!(s.command(CommandId::ScaleRotate).enabled, "Scale/rotate works before any path is selected");
    invoke(&mut s, CommandId::Select);
    let rows = |s: &UiSession<Recorder>| s.state.tool_panels.tools.subtools.iter().map(|item| (item.label.to_string(), item.action.clone())).collect::<Vec<_>>();
    assert_eq!(rows(&s)[..2], [("Object".to_string(), UiAction::Invoke { command: CommandId::Move }), ("Edit points".to_string(), UiAction::Invoke { command: CommandId::EditPoints })]);
    s.dispatch(rows(&s)[0].1.clone()).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
    assert!(!s.command(CommandId::ScaleRotate).selected, "Select owns Move chosen from Select");
    let path = s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.clone();
    let on = surface_at(&s, path.geometry.subpaths()[0].segment(0).point(0.3));
    press(&mut s, 100, &[on, on]);
    assert!(s.selected_vector_items().is_some(), "a tap picks the path");
    invoke(&mut s, CommandId::EditPoints);
    assert!(!s.command(CommandId::ScaleRotate).selected);
    invoke(&mut s, CommandId::DrawingBrush);
    assert!(!s.command(CommandId::ScaleRotate).selected);
    invoke(&mut s, CommandId::Deselect);
    invoke(&mut s, CommandId::ScaleRotate);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move, "Scale/rotate picks paths");
    assert!(s.command(CommandId::ScaleRotate).selected);
    invoke(&mut s, CommandId::ScaleRotate);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
    assert!(!s.command(CommandId::ScaleRotate).selected);
    layer(&mut s, LayerAction::Lock { id: occurrence_token(handle), value: true });
    let locked = s.command(CommandId::ScaleRotate);
    assert_eq!((locked.enabled, locked.disabled_reason.as_deref()), (false, Some(s.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).as_ref())));
    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    invoke(&mut s, CommandId::Select);
    assert!(rows(&s).iter().all(|(_, action)| !matches!(action, UiAction::Invoke { command: CommandId::Move | CommandId::EditPoints })), "paint layers list only selection tools");
}

#[test]
fn dimmed_tools_rows_tiles_and_title_bar_items_say_why() {
    let (mut s, handle) = vector_session();
    let row = |s: &UiSession<Recorder>, preset: DefaultBrushPreset| s.state.tool_set.subtools.iter()
        .find(|item| item.action == UiAction::SelectBrush { id: preset as u32 }).map(|item| (item.enabled, item.disabled_reason.as_deref().map(str::to_string)));
    let unavailable = s.localization().text(MessageId::OBJECTS_VECTOR_UNAVAILABLE).to_string();
    assert_eq!(row(&s, DefaultBrushPreset::GPen), Some((true, None)));
    assert_eq!(row(&s, DefaultBrushPreset::RoughGPen), None, "unavailable brushes fold until expanded");
    s.dispatch(UiAction::ToggleOtherBrushes).unwrap();
    assert_eq!(row(&s, DefaultBrushPreset::RoughGPen), Some((true, Some(unavailable.clone()))), "dimmed but still choosable once expanded");
    let dimmed: Vec<_> = s.state.tool_panels.brush_sets.groups.iter().filter(|group| group.disabled_reason.is_some()).collect();
    assert!(!dimmed.is_empty() && dimmed.iter().all(|group| group.enabled && group.disabled_reason.as_deref() == Some(unavailable.as_str())), "dimmed brush groups say why and stay choosable");
    let rough = s.state.tool_set.subtools.iter().find(|item| item.action == UiAction::SelectBrush { id: DefaultBrushPreset::RoughGPen as u32 }).unwrap().action.clone();
    s.dispatch(rough).unwrap();
    assert_eq!(s.state.brush.preset, DefaultBrushPreset::RoughGPen as u32, "choosing a dimmed pen selects it");
    assert_eq!(s.state.notice.as_ref().map(|n| n.actions[0].id), Some(NoticeActionId::UseVectorPen), "and explains at once");
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "size_jitter".into(), value: 0.5 }).unwrap();
    let mut args = FluentArgs::new(); args.set("setting", s.state.tool_settings.iter().find(|setting| setting.id == "size_jitter").unwrap().label.as_ref());
    assert_eq!(row(&s, DefaultBrushPreset::GPen), Some((true, Some(s.localization().format(MessageId::OBJECTS_VECTOR_UNAVAILABLE_SETTING, &args)))), "a pen a setting stops names it");
    s.dispatch(UiAction::ResetToolSetting { id: "size_jitter".into() }).unwrap();
    layer(&mut s, LayerAction::Lock { id: occurrence_token(handle), value: true });
    let locked = s.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string();
    let scale_rotate = ToolbarControl::Command { command: CommandId::ScaleRotate };
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Illustrator.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    let tile = s.panel_view(Panel::Commands).unwrap().tiles.into_iter().find(|tile| tile.resolved_control == scale_rotate).unwrap();
    assert_eq!((tile.enabled, tile.disabled_reason.as_deref()), (false, Some(locked.as_str())));
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    let item = s.header_view().items.into_iter().find(|item| item.resolved_control == Some(scale_rotate)).unwrap();
    assert_eq!((item.enabled, item.disabled_reason.as_deref()), (false, Some(locked.as_str())));
    layer(&mut s, LayerAction::Lock { id: occurrence_token(handle), value: false });
    let item = s.header_view().items.into_iter().find(|item| item.resolved_control == Some(scale_rotate)).unwrap();
    assert_eq!((item.enabled, item.disabled_reason), (true, None), "enabled items keep their plain tooltip");
}

#[test]
fn pen_and_eraser_settings_on_vector_layers_show_only_what_shapes_paths() {
    let (mut s, handle) = vector_session();
    let ids = |s: &UiSession<Recorder>| s.state.tool_settings.iter().map(|setting| setting.id).collect::<Vec<_>>();
    let pen = ids(&s);
    assert!(pen.contains(&"size") && pen.contains(&"size_jitter") && pen.contains(&"hardness"), "{pen:?}");
    assert!(!pen.iter().any(|id| matches!(*id, "spacing" | "angle" | "rotation_jitter")), "{pen:?}");
    invoke(&mut s, CommandId::Eraser);
    assert_eq!(ids(&s), ["size"]);
    for action in [UiAction::SetToolSetting { id: "hardness".into(), value: 0.5 }, UiAction::ResetToolSetting { id: "spacing".into() }] {
        assert!(s.test_wrap_control(ControlSurface::ToolPanel, action.clone()).is_none(), "{action:?} on a vector layer's eraser");
    }
    layer(&mut s, LayerAction::AddMask { id: occurrence_token(handle), replace: false });
    layer(&mut s, LayerAction::Select { id: occurrence_token(handle), mask: true });
    assert!(ids(&s).contains(&"hardness"), "a vector layer's mask takes the whole eraser");
    layer(&mut s, LayerAction::Select { id: occurrence_token(handle), mask: false });
    invoke(&mut s, CommandId::Pen);
    let paint = s.engine.document().scene().children(None).iter().copied().find(|h| s.engine.document().scene().paint_source(*h).is_some()).unwrap();
    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    assert!(ids(&s).contains(&"rotation_jitter"), "paint layers keep every pen setting");
}

#[test]
fn undo_while_drafting_a_path_removes_its_last_point_without_touching_history() {
    let (mut s, handle) = vector_session();
    draw_line(&mut s, 1, 20);
    let (drawn, checkpoint) = (s.engine.document().scene().vector_layer(handle).unwrap().clone(), s.engine.checkpoint());
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } } }).unwrap();
    let click = |s: &mut UiSession<Recorder>, first: u64, at: [f64; 2]| { let p = surface_at(s, at); press(s, first, &[p, p]); };
    for (i, at) in [[100., 100.], [300., 120.], [200., 300.]].into_iter().enumerate() { click(&mut s, 100 + i as u64 * 5, at); }
    let mut e = event(&s, 120, PenPhase::Down, 0.5);
    e.surface_position = surface_at(&s, [400., 400.]);
    s.pen(e);
    s.frame(e.timestamp_ns, e.timestamp_ns).unwrap();
    assert!(!s.command(CommandId::Undo).enabled, "Undo waits while an anchor is being placed");
    s.pen(PenEvent { phase: PenPhase::Up, ..e });
    s.frame(e.timestamp_ns + 1, e.timestamp_ns + 1).unwrap();
    let anchors = |s: &mut UiSession<Recorder>| { let mut overlay = Vec::new(); s.append_layer_overlay(&mut overlay); overlay.iter().filter(|segment| segment.marker == 2.).count() };
    let placed = anchors(&mut s);
    for remaining in (0..4).rev() {
        assert!(s.command(CommandId::Undo).enabled);
        s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        assert_eq!((s.engine.checkpoint(), s.engine.document().scene().vector_layer(handle).unwrap()), (checkpoint, &drawn), "no history step is undone");
        assert_eq!(s.command(CommandId::FinishPath).enabled || s.command(CommandId::CancelPath).enabled, remaining > 0, "the draft goes with its last point");
        if remaining > 0 { assert!(anchors(&mut s) < placed); }
    }
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(9_000_000_000, 9_000_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().path_count(), 0, "with the draft gone Undo undoes the line");
}

#[test]
fn path_commands_say_what_to_select_when_they_cannot_apply() {
    let (mut s, handle) = vector_session();
    let triangle = straight(2, &[[100., 500.], [300., 500.], [200., 650.]], true);
    put_paths(&mut s, handle, vec![straight(1, &[[100., 300.], [300., 300.], [500., 300.]], false), triangle.clone(), straight(3, &[[600., 300.], [700., 300.]], false)]);
    let reason = |s: &UiSession<Recorder>, command| { let state = s.command(command); (!state.enabled).then(|| state.disabled_reason.unwrap_or_default().to_string()) };
    let text = |s: &UiSession<Recorder>, id| Some(s.localization().text(id).to_string());
    invoke(&mut s, CommandId::SelectAll);
    assert_eq!(reason(&s, CommandId::JoinPaths), text(&s, MessageId::COMMANDS_SELECT_OPEN_PATHS_TO_JOIN), "three paths are too many to join");
    assert_eq!(reason(&s, CommandId::ReleaseCompoundPath), text(&s, MessageId::COMMANDS_SELECT_A_COMPOUND_PATH_TO_RELEASE));
    assert_eq!(reason(&s, CommandId::SplitPath), text(&s, MessageId::COMMANDS_SELECT_AN_ANCHOR_INSIDE_A_PATH_TO_SPLIT));
    invoke(&mut s, CommandId::Deselect);
    let at = surface_at(&s, [200., 500.]);
    press(&mut s, 10, &[at, at]);
    assert_eq!(s.engine.document().working.vector_items.as_ref().map(|v| (*v.items).clone()), Some([triangle.id].into()));
    assert_eq!(reason(&s, CommandId::ClosePath), text(&s, MessageId::COMMANDS_SELECT_AN_OPEN_PATH_TO_CLOSE));
    assert_eq!(reason(&s, CommandId::MakeCompoundPath), text(&s, MessageId::COMMANDS_SELECT_PATHS_TO_MAKE_A_COMPOUND_PATH));
    assert_eq!(reason(&s, CommandId::JoinPaths), text(&s, MessageId::COMMANDS_SELECT_OPEN_PATHS_TO_JOIN), "a closed path has no ends to join");
    assert_eq!(s.dispatch(UiAction::Invoke { command: CommandId::ClosePath }).err(), text(&s, MessageId::COMMANDS_SELECT_AN_OPEN_PATH_TO_CLOSE));
    invoke(&mut s, CommandId::Deselect);
    assert_eq!(reason(&s, CommandId::JoinPaths), text(&s, MessageId::COMMANDS_SELECT_PATHS_ON_A_VECTOR_LAYER));
}

#[test]
fn reversing_flipping_or_turning_a_lone_dot_adds_no_undo_step() {
    let (mut s, handle) = vector_session();
    let at = surface_at(&s, [413.7, 288.1]);
    press(&mut s, 1, &[at, at]);
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().anchor_count(), 1);
    invoke(&mut s, CommandId::SelectAll);
    let checkpoint = s.engine.checkpoint();
    for command in [CommandId::ReversePath, CommandId::TransformFlipHorizontal, CommandId::TransformFlipVertical, CommandId::TransformRotateLeft, CommandId::TransformRotateRight] {
        assert!(s.command(command).enabled, "{command:?}");
        s.dispatch(UiAction::Invoke { command }).unwrap();
        assert_eq!(s.engine.checkpoint(), checkpoint, "{command:?} leaves a lone dot as it was");
    }
    put_paths(&mut s, handle, vec![straight(1, &[[100., 100.], [300., 160.]], false)]);
    invoke(&mut s, CommandId::SelectAll);
    let checkpoint = s.engine.checkpoint();
    invoke(&mut s, CommandId::ReversePath);
    assert_ne!(s.engine.checkpoint(), checkpoint, "a line reverses in one step");
}

#[test]
fn double_clicking_a_selected_path_edits_the_points_of_the_whole_selection() {
    use layer_core::authored::vector::ItemId;
    let (mut s, handle) = vector_session();
    put_paths(&mut s, handle, vec![straight(1, &[[100., 250.], [500., 350.]], false), straight(2, &[[100., 550.], [500., 450.]], false), straight(3, &[[100., 700.], [500., 800.]], false)]);
    let selected = |s: &UiSession<Recorder>| s.engine.document().working.vector_items.as_ref().map(|v| (*v.items).clone());
    let double = |s: &mut UiSession<Recorder>, first: u64, at: [f64; 2]| { let p = surface_at(s, at); press(s, first, &[p, p]); press(s, first + 6, &[p, p]); };
    invoke(&mut s, CommandId::Move);
    let first = surface_at(&s, [300., 300.]);
    press(&mut s, 10, &[first, first]);
    s.interaction.modifiers = Modifiers { shift: true, ..Modifiers::default() };
    let second = surface_at(&s, [300., 500.]);
    press(&mut s, 20, &[second, second]);
    s.interaction.modifiers = Modifiers::default();
    assert_eq!(selected(&s), Some([ItemId(1), ItemId(2)].into()));
    double(&mut s, 30, [300., 300.]);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints);
    assert_eq!(selected(&s), Some([ItemId(1), ItemId(2)].into()), "Edit Points opens for the whole selection");
    invoke(&mut s, CommandId::Move);
    double(&mut s, 50, [300., 750.]);
    assert_eq!((s.layer_interaction.tool, selected(&s)), (LayerCanvasTool::EditPoints, Some([ItemId(3)].into())), "a path outside the selection is edited alone");
}

fn crowded_hatching(extent: [f64; 2], count: u64) -> Vec<layer_core::authored::vector::Record> {
    use layer_core::authored::vector::*;
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed >> 11) as f64 / (1u64 << 53) as f64 };
    (0..count).map(|i| {
        let start = [next() * extent[0], next() * extent[1]];
        let (angle, length, bend) = (0.4 + 0.5 * next(), 40. + 180. * next(), 40. * next() - 20.);
        let anchors: Vec<Anchor> = (0..4).map(|k| { let t = f64::from(k) / 3.; Anchor::corner([start[0] + angle.cos() * length * t - angle.sin() * bend * t * (1. - t) * 4., start[1] + angle.sin() * length * t + angle.cos() * bend * t * (1. - t) * 4.]) }).collect();
        let mut stroke = Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 2. + 4. * next());
        (stroke.cap, stroke.join) = (Cap::Round, Join::Round);
        stroke.profile = Some(Arc::new(WidthProfile::new(vec![WidthKnot::new(0, 0., 0.1, 0.1), WidthKnot::new(1, 0.5, 1., 1.), WidthKnot::new(2, 1., 0.05, 0.05)]).unwrap()));
        Record::Path(PathItem::new(ItemId(i + 1), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)]))))
    }).collect()
}

#[test]
#[ignore = "crowded vector gesture costs"]
fn crowded_vector_gesture_costs() {
    use layer_core::authored::vector::*;
    const SAMPLE_NS: u64 = 5_000_000;
    const FRAME_NS: u64 = 16_666_667;
    let crowded = |selected: usize| {
        let document = Document::new(layer_core::PortableId::random(), 6000, 4000, layer_core::DocumentNames { paint: "Base".into(), paper: "Paper".into() });
        let mut s = UiSession::new(Recorder::default(), document, [1920, 1200], Platform::Android).unwrap();
        s.set_viewport([1920., 1200.], [1920, 1200]).unwrap();
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        layer(&mut s, LayerAction::NewVector);
        let layer = s.engine.document().working.occurrence.unwrap();
        let edit = s.engine.document().vector_object_edit(layer, VectorObject::from_records(crowded_hatching([6000., 4000.], 20_000))).unwrap();
        s.engine.apply_edit(edit).unwrap();
        s.frame(1, 1).unwrap();
        invoke(&mut s, CommandId::Move);
        let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let mut ids: Vec<(f64, ItemId)> = object.paths().map(|(_, p)| { let [x0, y0, x1, y1] = p.bounds(); ((x0 + x1 - 6000.).hypot(y0 + y1 - 4000.), p.id) }).collect();
        ids.sort_by(|a, b| a.0.total_cmp(&b.0));
        if selected > 0 { s.select_vector_items(layer, ids.iter().take(selected).map(|(_, id)| *id).collect()).unwrap(); }
        s.frame(2, 2).unwrap();
        (s, layer)
    };
    struct Costs { input: f64, frames: f64, publish: f64, inputs: usize, count: usize, published: usize, release: f64 }
    type InputStep = Box<dyn FnMut(&mut UiSession<Recorder>, usize, u64)>;
    let run = |s: &mut UiSession<Recorder>, inputs: usize, mut input: InputStep| {
        let mut costs = Costs { input: 0., frames: 0., publish: 0., inputs: 0, count: 0, published: 0, release: 0. };
        let mut model = s.workspace_model_revision();
        let mut now = 10_000_000_000u64;
        let mut next_frame = now;
        for i in 0..inputs {
            let start = std::time::Instant::now();
            input(s, i, now);
            let elapsed = start.elapsed().as_secs_f64() * 1e3;
            if i + 1 == inputs { costs.release += elapsed; } else { costs.input += elapsed; costs.inputs += 1; }
            now += SAMPLE_NS;
            if now >= next_frame || i + 1 == inputs {
                next_frame += FRAME_NS;
                let start = std::time::Instant::now();
                s.frame(now, now + FRAME_NS).unwrap();
                let mut overlay = Vec::new();
                s.append_layer_overlay(&mut overlay);
                let elapsed = start.elapsed().as_secs_f64() * 1e3;
                let start = std::time::Instant::now();
                if s.workspace_model_revision() != model {
                    model = s.workspace_model_revision();
                    costs.published += 1;
                    for menu in ApplicationMenu::ALL { std::hint::black_box(s.application_menu(menu)); }
                    std::hint::black_box(serde_json::to_vec(s.state()).unwrap());
                }
                let publish = start.elapsed().as_secs_f64() * 1e3;
                if i + 1 == inputs { costs.release += elapsed + publish; } else { costs.frames += elapsed; costs.publish += publish; costs.count += 1; }
            }
        }
        costs
    };
    let pen = |s: &mut UiSession<Recorder>, phase: PenPhase, at: [f64; 2], now: u64| {
        let mut e = event(s, now / SAMPLE_NS, phase, 0.5);
        e.timestamp_ns = now;
        e.surface_position = surface_at(s, at);
        s.pen(e);
    };
    let drag = move |from: [f64; 2], to: [f64; 2], samples: usize| Box::new(move |s: &mut UiSession<Recorder>, i: usize, now: u64| {
        let t = i as f64 / (samples - 1) as f64;
        let phase = if i == 0 { PenPhase::Down } else if i + 1 == samples { PenPhase::Up } else { PenPhase::Move };
        pen(s, phase, [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t + 40. * (t * 9.).sin()], now);
    }) as Box<dyn FnMut(&mut UiSession<Recorder>, usize, u64)>;
    let report = |name: &str, c: Costs| eprintln!("{name:<34} per input {:7.3} ms ({:4} inputs) | per frame: frame {:7.3} ms, publish {:7.3} ms, total CPU {:7.3} ms ({:3} frames, {:3} published) | release {:8.2} ms",
        c.input / c.inputs.max(1) as f64, c.inputs, c.frames / c.count.max(1) as f64, c.publish / c.count.max(1) as f64, (c.input + c.frames + c.publish) / c.count.max(1) as f64, c.count, c.published, c.release);
    const SAMPLES: usize = 200;
    for selected in [100usize, 5000] {
        for rotate in [false, true] {
            let (mut s, _) = crowded(selected);
            let frame = s.vector_frame().unwrap();
            let (from, to) = if rotate {
                let [x, y] = frame.unit.map([0.5, 0.]);
                ([x, y - 30. * f64::from(s.ruler_unit())], [x + 600., y + 300.])
            } else { let corner = frame.unit.map([1., 1.]); (corner, [corner[0] + 400., corner[1] + 250.]) };
            let costs = run(&mut s, SAMPLES, drag(from, to, SAMPLES));
            report(&format!("{} {selected} paths", if rotate { "rotate" } else { "scale" }), costs);
        }
        let (mut s, layer) = crowded(selected);
        let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let items = s.selected_vector_items().unwrap().items.clone();
        let path = object.selected(&items).into_iter().next().unwrap();
        let start = path.geometry.subpaths()[0].anchor(1).point();
        let costs = run(&mut s, SAMPLES, drag(start, [start[0] + 300., start[1] + 200.], SAMPLES));
        report(&format!("move {selected} paths"), costs);
        let (mut s, layer) = crowded(selected);
        let token = occurrence_token(layer);
        let costs = run(&mut s, 120, Box::new(move |s: &mut UiSession<Recorder>, i: usize, _| {
            let phase = if i == 0 { ContactPhase::Down } else if i + 1 == 120 { ContactPhase::Up } else { ContactPhase::Move };
            s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action: Box::new(EffectAction::Set { layer: token, key: "path_width".into(), value: layer_core::EffectValue::Number(2. + i as f32 * 0.1) }) } }).unwrap();
        }));
        report(&format!("outline width scrub {selected} paths"), costs);
        let (mut s, layer) = crowded(selected);
        let token = occurrence_token(layer);
        let costs = run(&mut s, 120, Box::new(move |s: &mut UiSession<Recorder>, i: usize, now: u64| {
            let phase = if i == 0 { ContactPhase::Down } else if i + 1 == 120 { ContactPhase::Up } else { ContactPhase::Move };
            s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action: Box::new(EffectAction::Number { layer: token, key: "path_width".into(), operation: crate::NumericOperation::Value { value: 4. + 3. * (i as f64 * 0.005 * std::f64::consts::PI).sin() } }) } }).unwrap();
            s.frame(now, now + FRAME_NS).unwrap();
        }));
        report(&format!("width scrub, frame per update, {selected}"), costs);
        let (mut s, _) = crowded(selected);
        let costs = run(&mut s, 120, Box::new(move |s: &mut UiSession<Recorder>, i: usize, _| {
            let change = s.gesture([960., 600.], [960. + if i.is_multiple_of(2) { 3. } else { -3. }, 600.], 1., 0.).unwrap();
            std::hint::black_box(change);
        }));
        report(&format!("pan, {selected} paths selected"), costs);
    }
    let (mut s, layer) = crowded(1);
    invoke(&mut s, CommandId::EditPoints);
    let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let path = object.selected(&s.selected_vector_items().unwrap().items).into_iter().next().unwrap();
    let anchor = path.geometry.subpaths()[0].anchor(1).point();
    let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
    let anchor = [anchor[0] + ox, anchor[1] + oy];
    let costs = run(&mut s, SAMPLES, drag(anchor, [anchor[0] + 300., anchor[1] + 200.], SAMPLES));
    report("edit points anchor drag, 1 path", costs);
    for mode in [CommandId::EraseTouchedPart, CommandId::EraseWholePaths, CommandId::EraseToIntersection] {
        let (mut s, _) = crowded(0);
        invoke(&mut s, CommandId::Eraser);
        invoke(&mut s, mode);
        s.dispatch(UiAction::SetBrushSize { value: 64. }).unwrap();
        let costs = run(&mut s, SAMPLES, drag([2000., 1500.], [4000., 2500.], SAMPLES));
        report(&format!("eraser {mode:?}"), costs);
    }
}

fn hatched_session(count: u64) -> (UiSession<Recorder>, OccurrenceHandle) {
    let (mut s, layer) = vector_session();
    let object = layer_core::authored::vector::VectorObject::from_records(crowded_hatching([1000., 1000.], count));
    let edit = s.engine.document().vector_object_edit(layer, object).unwrap();
    s.layer_edit(edit).unwrap();
    s.frame(1, 1).unwrap();
    (s, layer)
}
fn drag_in_bursts(s: &mut UiSession<Recorder>, first: u64, points: &[[f64; 2]], per_frame: usize) {
    for (i, point) in points.iter().enumerate() {
        let phase = if i == 0 { PenPhase::Down } else if i + 1 == points.len() { PenPhase::Up } else { PenPhase::Move };
        let mut e = event(s, first + i as u64, phase, 0.5);
        e.surface_position = surface_at(s, *point);
        let revision = s.engine.document().revision;
        s.pen(e);
        if phase == PenPhase::Move { assert_eq!(s.engine.document().revision, revision, "a sample waits for the next frame"); }
        if (i + 1) % per_frame == 0 || phase == PenPhase::Up {
            let revision = s.engine.document().revision;
            s.frame(e.timestamp_ns, e.timestamp_ns).unwrap();
            assert!(s.engine.document().revision <= revision + 1, "a frame previews once");
        }
    }
}

#[test]
fn sample_bursts_preview_once_per_frame_and_commit_what_frame_by_frame_previews_commit() {
    use layer_core::authored::vector::*;
    let (mut s, layer) = hatched_session(400);
    let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let original = object(&s);
    let line = |from: [f64; 2], to: [f64; 2]| (0..=24).map(|i| { let t = f64::from(i) / 24.; [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t + 30. * (t * 7.).sin()] }).collect::<Vec<_>>();
    let committed = |s: &mut UiSession<Recorder>, first: u64, points: &[[f64; 2]]| -> [VectorObject; 2] {
        [1, 5].map(|per_frame| {
            drag_in_bursts(s, first + per_frame as u64 * 100, points, per_frame);
            let result = object(s);
            s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
            s.frame(first * 1_000_000_000, first * 1_000_000_000).unwrap();
            assert_eq!(object(s), original, "each gesture is one undo step");
            result
        })
    };
    invoke(&mut s, CommandId::Move);
    let chosen: std::collections::BTreeSet<ItemId> = original.paths().filter(|(_, p)| { let [x0, y0, x1, y1] = p.bounds(); x0 > 300. && y0 > 300. && x1 < 700. && y1 < 700. }).map(|(_, p)| p.id).collect();
    assert!(chosen.len() > 20);
    s.select_vector_items(layer, chosen.clone()).unwrap();
    s.frame(2, 2).unwrap();
    let frame = s.vector_frame().unwrap();
    let corner = frame.unit.map([1., 1.]);
    let [scaled, scaled_in_bursts] = committed(&mut s, 1_000, &line(corner, [corner[0] + 150., corner[1] + 90.]));
    assert_ne!(scaled, original);
    assert_eq!(scaled, scaled_in_bursts, "scaling commits the same paths however samples share frames");
    let [x, y] = frame.unit.map([0.5, 0.]);
    let handle = [x, y - 30. * f64::from(s.ruler_unit())];
    let [turned, turned_in_bursts] = committed(&mut s, 2_000, &line(handle, [handle[0] + 300., handle[1] + 200.]));
    assert_ne!(turned, original);
    assert_eq!(turned, turned_in_bursts, "rotating commits the same paths however samples share frames");
    let anchor = original.selected(&chosen)[0].geometry.subpaths()[0].anchor(1).point();
    s.select_vector_items(layer, [original.selected(&chosen)[0].id].into()).unwrap();
    invoke(&mut s, CommandId::EditPoints);
    let [edited, edited_in_bursts] = committed(&mut s, 3_000, &line(anchor, [anchor[0] + 60., anchor[1] + 40.]));
    assert_ne!(edited, original);
    assert_eq!(edited, edited_in_bursts, "an anchor drag commits the same path however samples share frames");
    invoke(&mut s, CommandId::Eraser);
    invoke(&mut s, CommandId::EraseToIntersection);
    s.dispatch(UiAction::SetBrushSize { value: 12. }).unwrap();
    let shapes = |o: &VectorObject| o.paths().map(|(_, p)| (p.geometry.clone(), p.style.clone())).collect::<Vec<_>>();
    let [erased, erased_in_bursts] = committed(&mut s, 4_000, &line([250., 250.], [750., 700.]));
    assert!(erased.path_count() != original.path_count() || shapes(&erased) != shapes(&original));
    assert_eq!(shapes(&erased), shapes(&erased_in_bursts), "erasing cuts along every sample however samples share frames");
    s.select_vector_items(layer, chosen.clone()).unwrap();
    s.frame(3, 3).unwrap();
    let token = occurrence_token(layer);
    let scrub = |s: &mut UiSession<Recorder>, every: usize| {
        for i in 0..12 {
            let phase = if i == 0 { ContactPhase::Down } else if i == 11 { ContactPhase::Up } else { ContactPhase::Move };
            let revision = s.engine.document().revision;
            s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action: Box::new(EffectAction::Set { layer: token, key: "path_width".into(), value: layer_core::EffectValue::Number(2. + i as f32) }) } }).unwrap();
            if phase == ContactPhase::Move { assert_eq!(s.engine.document().revision, revision, "a width update waits for the next frame"); }
            if i % every == 0 {
                let revision = s.engine.document().revision;
                s.frame(5_000 + i as u64, 5_000 + i as u64).unwrap();
                assert!(s.engine.document().revision <= revision + 1, "a frame previews once");
            }
        }
        let result = object(s);
        s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        s.frame(6_000, 6_000).unwrap();
        result
    };
    let [widened, widened_in_bursts] = [1, 4].map(|every| scrub(&mut s, every));
    assert!(widened.selected(&chosen).iter().all(|p| p.style.strokes().last().unwrap().width == 13.));
    assert_eq!(widened, widened_in_bursts, "a width scrub commits its last value however updates share frames");
}

#[test]
fn moving_or_turning_a_large_path_selection_republishes_nothing_until_release() {
    let (mut s, layer) = hatched_session(2_000);
    invoke(&mut s, CommandId::SelectAll);
    s.frame(2, 2).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::ScaleOutlineWidths }).unwrap();
    assert!(s.state.settings.keep_outline_widths);
    for (first, scale) in [(100, false), (200, true)] {
        let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let from = if scale { s.vector_frame().unwrap().unit.map([1., 1.]) } else {
            object.paths().map(|(_, p)| p.geometry.subpaths()[0].anchor(0).point()).find(|p| p.iter().all(|v| (300. ..700.).contains(v))).unwrap()
        };
        let to = [from[0] + 80., from[1] + 50.];
        let revision = s.engine.document().revision;
        let mut published = None;
        for i in 0..=20u64 {
            let phase = if i == 0 { PenPhase::Down } else if i == 20 { PenPhase::Up } else { PenPhase::Move };
            let t = i as f64 / 20.;
            let mut e = event(&s, first + i, phase, 0.5);
            e.surface_position = surface_at(&s, [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t]);
            s.pen(e);
            let change = s.frame(e.timestamp_ns, e.timestamp_ns).unwrap();
            if phase == PenPhase::Move {
                assert_eq!(change.regions & (regions::DOCUMENT | regions::COMMANDS | regions::LAYOUT), 0, "sample {i} of the drag from {from:?}");
                assert_eq!(*published.get_or_insert(s.workspace_model_revision()), s.workspace_model_revision(), "the menus, layers and Properties stay published as they were");
            }
        }
        assert_ne!(s.engine.document().revision, revision, "the drag commits");
        assert_ne!(published, Some(s.workspace_model_revision()), "release publishes the result");
    }
}

#[test]
fn scaling_and_turning_paths_preview_through_their_motion_and_commit_at_release() {
    let (mut s, layer) = hatched_session(400);
    invoke(&mut s, CommandId::Move);
    let original = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let chosen: std::collections::BTreeSet<_> = original.paths().filter(|(_, p)| { let [x0, y0, x1, y1] = p.bounds(); x0 > 300. && y0 > 300. && x1 < 700. && y1 < 700. }).map(|(_, p)| p.id).collect();
    let items = s.select_vector_items(layer, chosen.clone()).unwrap();
    s.frame(2, 2).unwrap();
    for (first, rotate) in [(100, false), (200, true)] {
        let frame = s.vector_frame().unwrap();
        let from = if rotate { let [x, y] = frame.unit.map([0.5, 0.]); [x, y - 30. * f64::from(s.ruler_unit())] } else { frame.unit.map([1., 1.]) };
        let to = [from[0] + 140., from[1] + 90.];
        let revision = s.engine.document().revision;
        let mut shown = None;
        for i in 0..=12u64 {
            let phase = if i == 0 { PenPhase::Down } else if i == 12 { PenPhase::Up } else { PenPhase::Move };
            let t = (i.min(11) as f64) / 11.;
            let mut e = event(&s, first + i, phase, 0.5);
            e.surface_position = surface_at(&s, [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t]);
            s.pen(e);
            s.frame(e.timestamp_ns, e.timestamp_ns).unwrap();
            if phase == PenPhase::Up { break; }
            assert_eq!(s.engine.document().revision, revision, "the paths stay as they were until release");
            let motion = s.engine.backend().vector_motion.clone().expect("the selection moves as one image");
            assert!(motion.owner == layer && Arc::ptr_eq(&motion.items, &items));
            shown = Some(motion.transform);
        }
        let shown = shown.unwrap();
        assert_ne!(shown, layer_core::authored::Affine64([1., 0., 0., 1., 0., 0.]), "the frame's affine moves the image");
        assert!(s.engine.backend().vector_motion.is_none(), "release ends the motion");
        let committed = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        assert_eq!(committed, original.transform_items(&chosen, shown, true).unwrap(), "release derives the paths the image showed");
        s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        s.frame(first * 1_000_000_000, first * 1_000_000_000).unwrap();
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &original, "one undo step");
    }
}

#[test]
fn path_scrubs_and_anchor_drags_preview_through_motion_paths_until_release() {
    use layer_core::authored::vector::{ItemId, PathItem};
    let (mut s, layer) = hatched_session(400);
    invoke(&mut s, CommandId::Move);
    let original = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let chosen: std::collections::BTreeSet<ItemId> = original.paths().filter(|(_, p)| { let [x0, y0, x1, y1] = p.bounds(); x0 > 300. && y0 > 300. && x1 < 700. && y1 < 700. }).map(|(_, p)| p.id).collect();
    let items = s.select_vector_items(layer, chosen.clone()).unwrap();
    s.frame(2, 2).unwrap();
    let token = occurrence_token(layer);
    let width = |path: &PathItem| path.style.strokes().last().unwrap().width;
    let revision = s.engine.document().revision;
    let updates = s.engine.backend().motion_path_updates;
    let mut frames = 0;
    for i in 0..=12 {
        let phase = if i == 0 { ContactPhase::Down } else if i == 12 { ContactPhase::Up } else { ContactPhase::Move };
        s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action: Box::new(EffectAction::Set { layer: token, key: "path_width".into(), value: layer_core::EffectValue::Number(if i == 12 { 9. } else { 2. + i as f32 * 0.5 }) }) } }).unwrap();
        if phase == ContactPhase::Up { break; }
        assert_eq!(s.engine.document().revision, revision, "update {i} leaves the layer as it was");
        if i % 4 == 3 {
            s.frame(10 + i as u64, 10 + i as u64).unwrap();
            frames += 1;
            assert_eq!(s.engine.document().revision, revision, "frame {i} previews without editing the layer");
            let shown = s.engine.backend().vector_motion_paths.clone().expect("the selection draws its preview paths");
            assert!(shown.iter().map(|p| p.id).eq(original.selected(&chosen).iter().map(|p| p.id)) && shown.iter().all(|p| width(p) == 2. + i as f64 * 0.5));
            assert!(s.engine.backend().vector_motion.as_ref().is_some_and(|motion| motion.owner == layer && Arc::ptr_eq(&motion.items, &items)));
        }
    }
    assert!(s.engine.backend().motion_path_updates - updates <= frames + 1, "one preview for the press and one per frame");
    assert!(s.engine.backend().vector_motion.is_none() && s.engine.backend().vector_motion_paths.is_none(), "release ends the preview");
    let scrubbed = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert!(scrubbed.selected(&chosen).iter().all(|p| width(p) == 9.));
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(100, 100).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &original, "the scrub is one undo step");
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: token, key: "path_width".into(), value: layer_core::EffectValue::Number(9.) } }).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &scrubbed, "a scrub commits what setting its last value commits");
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(200, 200).unwrap();
    let path = original.selected(&chosen)[0].clone();
    s.select_vector_items(layer, [path.id].into()).unwrap();
    invoke(&mut s, CommandId::EditPoints);
    let anchor = path.geometry.subpaths()[0].anchor(1).point();
    let revision = s.engine.document().revision;
    let updates = s.engine.backend().motion_path_updates;
    let mut frames = 0;
    for i in 0..=20u64 {
        let phase = if i == 0 { PenPhase::Down } else if i == 20 { PenPhase::Up } else { PenPhase::Move };
        let t = i.min(19) as f64 / 19.;
        let mut e = event(&s, 300 + i, phase, 0.5);
        e.surface_position = surface_at(&s, [anchor[0] + 60. * t, anchor[1] + 40. * t]);
        s.pen(e);
        if phase == PenPhase::Up { break; }
        assert_eq!(s.engine.document().revision, revision, "sample {i} leaves the layer as it was");
        if i % 5 == 4 || i == 19 {
            s.frame(e.timestamp_ns, e.timestamp_ns).unwrap();
            frames += 1;
            assert_eq!(s.engine.document().revision, revision, "frame {i} previews without editing the layer");
        }
    }
    let shown = s.engine.backend().vector_motion_paths.clone();
    assert!(s.engine.backend().motion_path_updates - updates <= frames, "at most one preview per frame");
    let committed = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert_ne!(committed, original);
    assert!(s.engine.backend().vector_motion.is_none() && s.engine.backend().vector_motion_paths.is_none(), "release ends the preview");
    assert!(shown.is_none(), "release clears the preview in the same frame");
    let moved = committed.selected(&[path.id].into());
    assert!((moved[0].geometry.subpaths()[0].anchor(1).point()[0] - anchor[0] - 60.).abs() < 0.5, "the anchor lands where it was dragged");
}

#[test]
fn scrub_values_rebuild_the_preview_once_per_presentation_target() {
    use crate::NumericOperation;
    let (mut s, layer) = hatched_session(400);
    invoke(&mut s, CommandId::Move);
    let original = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let chosen: std::collections::BTreeSet<_> = original.paths().filter(|(_, p)| { let [x0, y0, x1, y1] = p.bounds(); x0 > 200. && y0 > 200. && x1 < 800. && y1 < 800. }).map(|(_, p)| p.id).collect();
    s.select_vector_items(layer, chosen.clone()).unwrap();
    s.frame(2, 2).unwrap();
    let token = occurrence_token(layer);
    let number = |value: f64| EffectAction::Number { layer: token, key: "path_width".into(), operation: NumericOperation::Value { value } };
    let gesture = |phase, value| UiAction::Effect { action: EffectAction::Gesture { phase, action: Box::new(number(value)) } };
    let width = |i: u64| 4. + 3. * (i as f64 * 0.005 * std::f64::consts::PI).sin();
    let revision = s.engine.document().revision;
    const VSYNC_120: u64 = 8_333_333;
    let start = 1_000_000_000u64;
    let updates = s.engine.backend().motion_path_updates;
    s.dispatch(gesture(ContactPhase::Down, 4.)).unwrap();
    for k in 1..=60u64 {
        s.dispatch(gesture(ContactPhase::Move, width(k))).unwrap();
        let now = start + k * VSYNC_120 + [2_900_000, 200_000, 2_700_000, 400_000][k as usize % 4];
        s.frame(now, start + (k + 1) * VSYNC_120).unwrap();
        assert_eq!(s.engine.document().revision, revision, "frame {k} leaves the layer as it was");
    }
    assert_eq!(s.engine.backend().motion_path_updates - updates, 61, "at 120 Hz the press and every frame build, however callbacks jitter");
    s.dispatch(gesture(ContactPhase::Up, width(60))).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(start * 2, start * 2).unwrap();
    const VSYNC_60: u64 = 16_666_667;
    let start = start * 3;
    let revision = s.engine.document().revision;
    let updates = s.engine.backend().motion_path_updates;
    let mut targets = std::collections::BTreeSet::new();
    s.dispatch(gesture(ContactPhase::Down, 4.)).unwrap();
    for i in 1..=120u64 {
        let now = start + i * 5_000_000;
        let update = if i % 7 == 0 { UiAction::Effect { action: EffectAction::Set { layer: token, key: "path_width".into(), value: layer_core::EffectValue::Number(width(i) as f32) } } } else { gesture(ContactPhase::Move, width(i)) };
        s.dispatch(update).unwrap();
        let target = (now / VSYNC_60 + 1) * VSYNC_60;
        targets.insert(target);
        s.frame(now, target).unwrap();
        assert_eq!(s.engine.document().revision, revision, "update {i} leaves the layer as it was");
    }
    assert_eq!(s.engine.backend().motion_path_updates - updates, targets.len() + 1, "frames after each 5 ms update build once per vsync target");
    s.dispatch(gesture(ContactPhase::Up, width(120))).unwrap();
    assert!(s.engine.backend().vector_motion_paths.is_none());
    let scrubbed = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    s.frame(start * 2, start * 2).unwrap();
    s.dispatch(UiAction::Effect { action: number(width(120)) }).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &scrubbed, "the scrub commits its last value once");
}

#[test]
fn vector_fill_honors_the_selected_source_on_every_platform() {
    for platform in Platform::ALL {
        for source in [crate::RegionSource::Visible, crate::RegionSource::Editing, crate::RegionSource::Reference] {
            let (mut s, vector) = vector_session_on(platform);
            put_paths(&mut s, vector, vec![straight(1, &[[100., 100.], [400., 100.], [400., 400.], [100., 400.]], true)]);
            let original = s.engine.document().scene().vector_layer(vector).unwrap().clone();
            let reference = *s.engine.document().scene().children(None).iter().find(|h| **h != vector).unwrap();
            layer(&mut s, LayerAction::Reference { id: occurrence_token(reference) });
            s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source } }).unwrap();
            let checkpoint = s.engine.checkpoint();
            let p = surface_at(&s, if source == crate::RegionSource::Reference { [250., 250.] } else { [700., 600.] });
            press(&mut s, 10, &[p, p]);
            assert_eq!(s.engine.document().scene().vector_layer(vector).unwrap(), &original, "{platform:?}: source-based fills do not restyle the vector path");
            if source == crate::RegionSource::Editing {
                assert_eq!(s.engine.checkpoint(), checkpoint, "vector-only open space adds no paint layer or history");
                assert!(s.renderer_mut().region_requests.is_empty());
                continue;
            }
            let request = s.renderer_mut().region_requests.last().unwrap();
            let layer_render::RegionSource::Scene { scope, .. } = &request.source.sources()[0] else { panic!("a scene source is required") };
            let expected = match source {
                crate::RegionSource::Visible => SceneScope::All,
                crate::RegionSource::Editing => SceneScope::RawObjects(vector),
                crate::RegionSource::Reference => SceneScope::Reference(reference),
                crate::RegionSource::Auto => unreachable!(),
            };
            assert_eq!(scope, &expected, "{platform:?}: {source:?}");
        }
        let (mut s, _) = vector_session_on(platform);
        s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Reference } }).unwrap();
        let before = s.engine.checkpoint();
        let p = surface_at(&s, [700., 600.]);
        press(&mut s, 10, &[p, p]);
        assert_eq!(s.engine.checkpoint(), before, "{platform:?}: a missing reference cannot add a paint layer");
        assert!(s.renderer_mut().region_requests.is_empty());
        assert!(s.state.notice.is_some());
    }
}

#[test]
fn path_figure_cursors_match_transparent_paint_refusals_on_every_platform() {
    for platform in Platform::ALL {
        let mut s = session(platform);
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
        for shape in [FigureShape::Path, FigureShape::Polygon, FigureShape::Star, FigureShape::Rectangle, FigureShape::Ellipse, FigureShape::Line] {
            for radius in [0., 20.] {
                s.figure_options.edit("figure_corner_radius", radius, &s.state.localization).unwrap();
                s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Figure { shape, paint: FigurePaint::Outline } }).unwrap();
                s.cursor_input(Some(event(&s, 1, PenPhase::Hover, 0.)));
                let blocked = s.canvas_cursor().unwrap().segments.iter().any(|segment| segment.marker == 6.);
                assert_eq!(blocked, s.figure_options.needs_path(shape), "{platform:?}: {shape:?} radius {radius}");
            }
        }
    }
}

#[test]
fn vector_face_fill_keeps_strokes_above_its_style_and_roundtrips_history() {
    use layer_core::authored::vector::PaintEntry;
    for platform in Platform::ALL {
        let (mut s, handle) = vector_session_on(platform);
        put_paths(&mut s, handle, vec![
            straight(1, &[[800., 100.], [900., 100.]], false),
            straight(2, &[[100., 100.], [400., 100.]], false),
            straight(3, &[[400., 100.], [400., 400.]], false),
            straight(4, &[[400., 400.], [100., 400.]], false),
            straight(5, &[[100., 400.], [100., 100.]], false),
            straight(6, &[[200., 220.], [300., 220.]], false),
        ]);
        let original = s.engine.document().scene().vector_layer(handle).unwrap().clone();
        let order = s.engine.document().scene().order().to_vec();
        s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Editing } }).unwrap();
        let p = surface_at(&s, [250., 250.]);
        press(&mut s, 10, &[p, p]);
        let filled = s.engine.document().scene().vector_layer(handle).unwrap().clone();
        let paths: Vec<_> = filled.paths().map(|(_, path)| path).collect();
        assert_eq!(paths.len(), 7, "{platform:?}");
        assert_eq!(paths[0].id, layer_core::authored::vector::ItemId(1));
        assert!(matches!(paths[6].style.entries[..], [PaintEntry::Fill(_)]));
        assert!(paths[6].encloses([250., 250.], 0.01));
        assert_eq!(paths[..6].iter().map(|p| p.id).collect::<Vec<_>>(), original.paths().map(|(_, p)| p.id).collect::<Vec<_>>());
        assert_eq!(s.engine.document().scene().order(), &order[..]);
        assert!(s.renderer_mut().region_requests.is_empty());
        let reopened = package_roundtrip(s.engine.document());
        assert_eq!(reopened.scene().order().iter().find_map(|id| reopened.scene().vector_layer(*id)), Some(&filled));
        invoke(&mut s, CommandId::Undo);
        s.frame(120_000_000, 120_000_000).unwrap();
        assert_eq!(s.engine.document().scene().vector_layer(handle), Some(&original));
        invoke(&mut s, CommandId::Redo);
        s.frame(130_000_000, 130_000_000).unwrap();
        assert_eq!(s.engine.document().scene().vector_layer(handle), Some(&filled));
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
        press(&mut s, 20, &[p, p]);
        assert!(s.engine.document().scene().vector_layer(handle).unwrap().paths().all(|(_, path)| path.style.entries.iter().all(|entry| !matches!(entry, PaintEntry::Fill(_)))));
    }
}

#[test]
fn vector_face_fill_translates_reference_lines_into_the_target_layer() {
    use layer_core::{Edit, authored::RecordChange};
    for source in [crate::RegionSource::Reference, crate::RegionSource::Visible] {
        let (mut s, target) = vector_session();
        put_paths(&mut s, target, vec![straight(1, &[[800., 800.], [900., 800.]], false)]);
        layer(&mut s, LayerAction::NewVector);
        let reference = s.engine.document().working.occurrence.unwrap();
        put_paths(&mut s, reference, vec![
            straight(1, &[[0., 0.], [100., 0.]], false),
            straight(2, &[[100., 0.], [100., 100.]], false),
            straight(3, &[[100., 100.], [0., 100.]], false),
            straight(4, &[[0., 100.], [0., 0.]], false),
        ]);
        for (id, offset) in [(target, [40, -25]), (reference, [200, 100])] {
            let doc = s.engine.document();
            let mut occurrence = doc.scene().occurrence(id).unwrap().clone();
            occurrence.offset = offset;
            s.engine.apply_edit(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, id, Some(occurrence)).unwrap())).unwrap();
        }
        s.set_references([reference].into()).unwrap();
        layer(&mut s, LayerAction::Select { id: occurrence_token(target), mask: false });
        s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source } }).unwrap();
        let p = surface_at(&s, [250., 150.]);
        press(&mut s, 10, &[p, p]);
        let object = s.engine.document().scene().vector_layer(target).unwrap().clone();
        assert_eq!(object.path_count(), 2, "{source:?}");
        assert_eq!(object.paths().next().unwrap().1.id, layer_core::authored::vector::ItemId(1));
        let path = object.paths().last().unwrap().1;
        assert_eq!(path.geometry.hull(), [160., 125., 260., 225.]);
        assert!(path.encloses([210., 175.], 0.01));
        assert!(path.style.strokes().next().is_none());
        assert!(s.renderer_mut().region_requests.is_empty());
        s.select_brush(DefaultBrushPreset::Pencil as u32).unwrap();
        assert_eq!(s.engine.document().scene().vector_layer(target), Some(&object));
        assert_eq!(s.engine.document().scene().vector_layer(reference).unwrap().path_count(), 4);
    }
}

#[test]
fn vector_face_fill_holes_accept_separate_fills_with_independent_undo() {
    let (mut s, target) = vector_session();
    let mut paths = Vec::new();
    for (lo, hi) in [(100., 700.), (300., 500.), (350., 450.)] {
        let corners = [[lo, lo], [hi, lo], [hi, hi], [lo, hi]];
        for i in 0..4 { paths.push(straight(paths.len() as u64 + 1, &[corners[i], corners[(i + 1) % 4]], false)); }
    }
    put_paths(&mut s, target, paths);
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Editing } }).unwrap();
    let p = surface_at(&s, [200., 200.]);
    press(&mut s, 10, &[p, p]);
    let object = s.engine.document().scene().vector_layer(target).unwrap().clone();
    let filled = object.paths().find(|(_, p)| p.style.strokes().next().is_none()).unwrap().1;
    assert_eq!(filled.fill_rule, layer_core::authored::vector::FillRule::EvenOdd);
    assert_eq!(filled.geometry.subpaths().len(), 2);
    assert!(filled.encloses([200., 200.], 0.01));
    assert!(!filled.encloses([320., 320.], 0.01));
    assert!(!filled.encloses([400., 400.], 0.01));
    let original_fill = filled.clone();
    let mut previous = object;
    for (first, at, hull, subpaths) in [(20, [320., 320.], [300., 300., 500., 500.], 2), (30, [400., 400.], [350., 350., 450., 450.], 1)] {
        let p = surface_at(&s, at);
        press(&mut s, first, &[p, p]);
        let changed = s.engine.document().scene().vector_layer(target).unwrap().clone();
        assert_eq!(changed.path_count(), previous.path_count() + 1);
        assert_eq!(changed.paths().find(|(_, p)| p.id == original_fill.id).unwrap().1, &original_fill);
        let added = changed.paths().find(|(_, p)| previous.find(p.id).is_none()).unwrap().1;
        assert_eq!(added.geometry.hull(), hull);
        assert_eq!(added.geometry.subpaths().len(), subpaths);
        assert!(added.encloses(at, 0.01));
        invoke(&mut s, CommandId::Undo);
        s.frame((first + 2) * 10_000_000, (first + 2) * 10_000_000).unwrap();
        assert_eq!(s.engine.document().scene().vector_layer(target), Some(&previous));
        invoke(&mut s, CommandId::Redo);
        s.frame((first + 3) * 10_000_000, (first + 3) * 10_000_000).unwrap();
        assert_eq!(s.engine.document().scene().vector_layer(target), Some(&changed));
        previous = changed;
    }
    let reopened = package_roundtrip(s.engine.document());
    assert_eq!(reopened.scene().order().iter().find_map(|id| reopened.scene().vector_layer(*id)), Some(&previous));
}

#[test]
fn transparent_vector_face_fill_removes_the_record_and_undo_restores_it() {
    use layer_core::authored::vector::{Fill, Paint, PaintEntry, Style};
    let (mut s, target) = vector_session();
    let mut path = straight(1, &[[100., 100.], [400., 100.], [400., 400.], [100., 400.]], true);
    path.style = Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(layer_core::color::RgbColor::BLACK), unknown: None })]));
    put_paths(&mut s, target, vec![path]);
    let original = s.engine.document().scene().vector_layer(target).unwrap().clone();
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Editing } }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
    let p = surface_at(&s, [250., 250.]);
    press(&mut s, 10, &[p, p]);
    assert_eq!(s.engine.document().scene().vector_layer(target).unwrap().path_count(), 0);
    invoke(&mut s, CommandId::Undo);
    s.frame(120_000_000, 120_000_000).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(target), Some(&original));
}

fn raster_reference_vector_target(platform: Platform) -> (UiSession<Recorder>, OccurrenceHandle) {
    let mut s = session(platform);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    let reference = s.engine.document().working.occurrence.unwrap();
    draw_line(&mut s, 1, 3);
    for tick in 4..=8 {
        if !s.engine.has_pending_document_edits() { break; }
        s.frame(tick * 10_000_000, tick * 10_000_000).unwrap();
    }
    assert!(!s.engine.has_pending_document_edits());
    layer(&mut s, LayerAction::Reference { id: occurrence_token(reference) });
    layer(&mut s, LayerAction::NewVector);
    let target = s.engine.document().working.occurrence.unwrap();
    assert!(s.engine.document().scene().vector_layer(target).is_some());
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Reference } }).unwrap();
    (s, target)
}

fn vector_trace_reply(s: &mut UiSession<Recorder>, size: u32) {
    let request = s.renderer_mut().region_requests.last().unwrap().clone();
    let pixels = Arc::new(layer_core::SelectionPixels::bytes([size, size], [0, 0, size, size], vec![u32::MAX; size.div_ceil(4) as usize * size as usize]).unwrap());
    s.renderer_mut().region_reply = Some(layer_render::RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None, tonal_sample: None,
        placement: layer_core::Affine::IDENTITY, request_id: request.request_id, pixels });
    s.frame(2_000_000_000, 2_000_000_000).unwrap();
}

fn finish_vector_trace(s: &mut UiSession<Recorder>) {
    for tick in 1..=32 {
        s.frame(2_000_000_000 + tick * 16_000_000, 2_000_000_000 + tick * 16_000_000).unwrap();
        if !s.region_tools.busy() { return; }
    }
    panic!("The bounded trace fixture did not finish");
}

#[test]
fn raster_reference_fill_traces_one_path_on_the_vector_target_with_one_undo() {
    use layer_core::authored::vector::PaintEntry;
    for platform in Platform::ALL {
        let (mut s, target) = raster_reference_vector_target(platform);
        let layers = s.engine.document().scene().children(None).to_vec();
        let checkpoint = s.engine.checkpoint();
        let point = surface_at(&s, [16., 16.]);
        press(&mut s, 100, &[point, point]);
        assert_eq!(s.engine.document().working.occurrence, Some(target));
        assert_eq!(s.engine.document().scene().children(None), layers);
        vector_trace_reply(&mut s, 32);
        finish_vector_trace(&mut s);
        let object = s.engine.document().scene().vector_layer(target).unwrap();
        assert_eq!(object.path_count(), 1);
        let path = object.paths().next().unwrap().1;
        assert!(matches!(path.style.entries[..], [PaintEntry::Fill(_)]));
        assert!(path.encloses([16., 16.], 0.01));
        assert_eq!(s.engine.document().working.occurrence, Some(target));
        assert_eq!(s.engine.document().scene().children(None), layers);
        assert!(s.state.notice.is_none());
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(s.engine.document().scene().vector_layer(target).unwrap().path_count(), 0);
    }
}

#[test]
fn revision_change_and_undo_discard_pending_vector_traces() {
    for undo in [false, true] {
        let (mut s, target) = raster_reference_vector_target(Platform::Gtk);
        put_paths(&mut s, target, vec![straight(1, &[[100., 100.], [300., 100.]], false)]);
        let point = surface_at(&s, [16., 16.]);
        press(&mut s, 100, &[point, point]);
        vector_trace_reply(&mut s, 2000);
        assert!(s.region_tools.busy());
        if undo {
            invoke(&mut s, CommandId::Undo);
        } else {
            let object = layer_core::authored::vector::VectorObject::from_records(vec![layer_core::authored::vector::Record::Path(straight(2, &[[200., 200.], [400., 200.]], false))]);
            let edit = s.engine.document().vector_object_edit(target, object).unwrap();
            s.engine.apply_edit(edit).unwrap();
        }
        let checkpoint = s.engine.checkpoint();
        let object = s.engine.document().scene().vector_layer(target).unwrap().clone();
        finish_vector_trace(&mut s);
        assert!(!s.region_tools.busy());
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(s.engine.document().scene().vector_layer(target), Some(&object));
    }
}

#[test]
fn vector_enclosure_skips_grazed_faces_and_paint_unfilled_adds_only_the_remaining_face() {
    for platform in Platform::ALL {
        let (mut s, target) = vector_session_on(platform);
        let paths = [(100., 250.), (300., 450.), (550., 750.)].into_iter().enumerate().map(|(i, (left, right))|
            straight(i as u64 + 1, &[[left, 100.], [right, 100.], [right, 250.], [left, 250.]], true)).collect();
        put_paths(&mut s, target, paths);
        let original = s.engine.document().scene().vector_layer(target).unwrap().clone();
        let checkpoint = s.engine.checkpoint();
        invoke(&mut s, CommandId::EncloseFill);
        invoke(&mut s, CommandId::SelectionEditing);
        let enclosure = [[80., 80.], [650., 80.], [650., 300.], [80., 300.]].map(|point| surface_at(&s, point));
        press(&mut s, 100, &enclosure);
        assert!(s.renderer_mut().region_requests.is_empty());
        let enclosed = s.engine.document().scene().vector_layer(target).unwrap().clone();
        assert_eq!(enclosed.path_count(), original.path_count() + 2);
        let fills: Vec<_> = enclosed.paths().filter(|(_, path)| path.style.strokes().next().is_none()).map(|(_, path)| path).collect();
        assert_eq!(fills.len(), 2);
        for point in [[175., 175.], [375., 175.]] { assert!(fills.iter().any(|path| path.encloses(point, 0.01))); }
        assert!(!fills.iter().any(|path| path.encloses([650., 175.], 0.01)));
        invoke(&mut s, CommandId::PaintUnfilled);
        invoke(&mut s, CommandId::SelectionEditing);
        s.dispatch(UiAction::SetBrushSize { value: 400. }).unwrap();
        let enclosure = [[80., 80.], [780., 80.], [780., 300.], [80., 300.]].map(|point| surface_at(&s, point));
        press(&mut s, 200, &enclosure);
        let update = s.renderer_mut().selection_updates.last().unwrap().clone();
        assert!(update.finish);
        let pixels = Arc::new(layer_core::SelectionPixels::bytes([800, 400], [0, 0, 800, 400], vec![u32::MAX; 800 * 400 / 4]).unwrap());
        s.renderer_mut().selection_reply = Some(layer_render::SelectionPaintResult { request_id: update.id, pixels, changed: true });
        s.frame(3_000_000_000, 3_000_000_000).unwrap();
        let painted = s.engine.document().scene().vector_layer(target).unwrap();
        assert_eq!(painted.path_count(), enclosed.path_count() + 1);
        assert!(painted.paths().any(|(_, path)| path.style.strokes().next().is_none() && path.encloses([650., 175.], 0.01)));
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().scene().vector_layer(target), Some(&enclosed));
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.checkpoint(), checkpoint);
        assert_eq!(s.engine.document().scene().vector_layer(target), Some(&original));
    }
}

#[test]
fn a_traced_region_fits_two_hundred_holes_within_one_shared_point_budget() {
    let (mut s, target) = raster_reference_vector_target(Platform::Gtk);
    let point = surface_at(&s, [2., 2.]);
    press(&mut s, 100, &[point, point]);
    let request = s.renderer_mut().region_requests.last().unwrap().clone();
    let extent = [128_u32, 80_u32];
    let stride = extent[0].div_ceil(8) as usize;
    let mut words = vec![0x4444_4444_u32; stride * extent[1] as usize];
    for hole in 0..200_u32 {
        let left = 4 + hole % 20 * 6;
        let top = 4 + hole / 20 * 6;
        for y in top..top + 3 { for x in left..left + 3 {
            words[y as usize * stride + (x / 8) as usize] &= !(0xf << (x % 8 * 4));
        }}
    }
    let pixels = Arc::new(layer_core::SelectionPixels::new(extent, [0, 0, extent[0], extent[1]], words).unwrap());
    let mut marching = layer_core::authored::vector::ContourTrace::new((*pixels).clone());
    let mut marching_calls = 0;
    loop {
        marching_calls += 1;
        if let Some(contours) = marching.advance(262_144) {
            assert_eq!(contours.len(), 201);
            assert!(contours.iter().map(Vec::len).sum::<usize>() <= 20_000);
            break;
        }
    }
    s.renderer_mut().region_reply = Some(layer_render::RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None, tonal_sample: None,
        placement: layer_core::Affine::IDENTITY, request_id: request.request_id, pixels });
    s.frame(2_000_000_000, 2_000_000_000).unwrap();
    assert!(s.region_tools.busy());
    for call in 1..=marching_calls + 2 {
        s.frame(2_000_000_000 + call * 16_000_000, 2_000_000_000 + call * 16_000_000).unwrap();
        if !s.region_tools.busy() { break; }
    }
    assert!(!s.region_tools.busy(), "201 contours must finish within {marching_calls} marching calls plus two advances");
    let object = s.engine.document().scene().vector_layer(target).unwrap();
    assert_eq!(object.path_count(), 1);
    assert_eq!(object.paths().next().unwrap().1.geometry.subpaths().len(), 201);
}

#[test]
fn a_large_antialiased_disc_trace_finishes_within_the_existing_frame_quota() {
    let (mut s, target) = raster_reference_vector_target(Platform::Gtk);
    let extent = s.engine.document().composition().size;
    let center = extent.map(|size| f64::from(size) * 0.5);
    let radius = f64::from(extent[0].min(extent[1])) * 0.35;
    let point = surface_at(&s, center);
    press(&mut s, 100, &[point, point]);
    let request = s.renderer_mut().region_requests.last().unwrap().clone();
    let stride = extent[0].div_ceil(4) as usize;
    let mut words = vec![0_u32; stride * extent[1] as usize];
    for y in 0..extent[1] { for x in 0..extent[0] {
        let distance = (f64::from(x) + 0.5 - center[0]).hypot(f64::from(y) + 0.5 - center[1]);
        let coverage = ((radius + 0.5 - distance).clamp(0., 1.) * 255.).round() as u32;
        words[y as usize * stride + (x / 4) as usize] |= coverage << (x % 4 * 8);
    }}
    let pixels = Arc::new(layer_core::SelectionPixels::bytes(extent, [0, 0, extent[0], extent[1]], words).unwrap());
    s.renderer_mut().region_reply = Some(layer_render::RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None, tonal_sample: None,
        placement: layer_core::Affine::IDENTITY, request_id: request.request_id, pixels });
    s.frame(2_000_000_000, 2_000_000_000).unwrap();
    finish_vector_trace(&mut s);
    let object = s.engine.document().scene().vector_layer(target).unwrap();
    assert_eq!(object.path_count(), 1);
    let path = object.paths().next().unwrap().1;
    assert_eq!(path.geometry.subpaths().len(), 1);
    assert!(path.geometry.subpaths()[0].closed);
    assert!(path.encloses(center, 0.01));
}

#[test]
fn vector_everywhere_recolors_equal_paints_and_transparent_removes_them_in_one_undo() {
    use layer_core::authored::vector::{Cap, Fill, Join, Paint, PaintEntry, Style, UnknownProperty, COPY_SAFE, IGNORABLE};
    for platform in Platform::ALL {
        for transparent in [false, true] {
            let (mut s, target) = vector_session_on(platform);
            let red = layer_core::color::RgbColor::new(Default::default(), [0.8, 0.1, 0.2, 1.]).unwrap();
            let blue = layer_core::color::RgbColor::new(Default::default(), [0.1, 0.2, 0.8, 1.]).unwrap();
            let paths = (1..=4).map(|id| {
                let left = 100. + (id - 1) as f64 * 200.;
                let mut path = straight(id, &[[left, 100.], [left + 120., 100.], [left + 120., 300.], [left, 300.]], true);
                let unknown = (id != 1).then(|| vec![UnknownProperty { tag: 256 | COPY_SAFE | IGNORABLE, value: vec![id as u8].into() }].into());
                let mut entries = vec![PaintEntry::Fill(Fill { paint: Paint::color(if id == 4 { blue } else { red }), unknown })];
                if id == 2 { entries.extend(path.style.entries.iter().cloned()); }
                path.style = Arc::new(Style::new(entries));path
            }).collect();
            put_paths(&mut s, target, paths);
            let original = s.engine.document().scene().vector_layer(target).unwrap().clone();
            let checkpoint = s.engine.checkpoint();
            s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Editing } }).unwrap();
            invoke(&mut s, CommandId::FillEverywhere);
            let expected = if transparent {
                s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();None
            } else {
                s.dispatch(UiAction::SetColor { rgba: [0.1, 0.7, 0.3, 1.] }).unwrap();
                let style = s.vector_figure_style(FigurePaint::Fill, Cap::Butt, Join::Miter).unwrap();
                let PaintEntry::Fill(fill) = &style.entries[0] else { unreachable!() };Some(fill.paint.clone())
            };
            assert!(s.uses_fill_gesture());
            pen_at(&mut s,100,PenPhase::Down,[160.,200.]);s.frame(1_000_000_000,1_000_000_000).unwrap();
            assert!(s.state.fill_gesture.is_none());assert_eq!(s.engine.checkpoint(),checkpoint);
            assert_eq!(s.engine.document().scene().vector_layer(target),Some(&original));
            pen_at(&mut s,101,PenPhase::Up,[160.,200.]);s.frame(1_010_000_000,1_010_000_000).unwrap();
            assert_ne!(s.engine.checkpoint(),checkpoint);
            let changed = s.engine.document().scene().vector_layer(target).unwrap();
            assert_eq!(changed.path_count(), if transparent { 2 } else { 4 });
            for (_, before) in original.paths() {
                let after = changed.paths().find(|(_, path)| path.id == before.id).map(|(_, path)| path);
                if before.id.0 == 4 { assert_eq!(after, Some(before));continue; }
                if transparent && before.id.0 != 2 { assert!(after.is_none());continue; }
                let after = after.unwrap();
                assert_eq!(after.geometry, before.geometry);
                let strokes = |path: &layer_core::authored::vector::PathItem| path.style.entries.iter().filter(|entry|matches!(entry, PaintEntry::Stroke(_))).cloned().collect::<Vec<_>>();
                assert_eq!(strokes(after), strokes(before));
                let paints: Vec<_> = after.style.entries.iter().filter_map(|entry|if let PaintEntry::Fill(fill)=entry {Some(fill.paint.clone())}else{None}).collect();
                assert_eq!(paints, expected.iter().cloned().collect::<Vec<_>>());
            }
            assert!(s.renderer_mut().region_requests.is_empty());
            assert!(s.state.fill_gesture.is_none());
            invoke(&mut s, CommandId::Undo);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            assert_eq!(s.engine.document().scene().vector_layer(target), Some(&original));
        }
    }
}

#[test]
fn vector_everywhere_unfilled_and_empty_hits_match_connected() {
    use layer_core::authored::vector::{Fill, Paint, PaintEntry, Style};
    for platform in Platform::ALL {
        for hit in [[160., 200.], [900., 900.]] {
            let mut results = Vec::new();
            for scope in [CommandId::FillConnected, CommandId::FillEverywhere] {
                let (mut s, target) = vector_session_on(platform);
                let paths = (1..=3).map(|id| {
                    let left = 100. + (id - 1) as f64 * 300.;
                    let mut path = straight(id, &[[left, 100.], [left + 120., 100.], [left + 120., 300.], [left, 300.]], true);
                    if id == 2 { path.style = Arc::new(Style::new(vec![PaintEntry::Fill(Fill {paint:Paint::color(layer_core::color::RgbColor::BLACK),unknown:None})])); }
                    path
                }).collect();
                put_paths(&mut s, target, paths);
                let original = s.engine.document().scene().vector_layer(target).unwrap().clone();
                let checkpoint = s.engine.checkpoint();
                s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Editing } }).unwrap();
                invoke(&mut s, scope);
                s.dispatch(UiAction::SetColor { rgba: [0.1, 0.7, 0.3, 1.] }).unwrap();
                let point = surface_at(&s, hit);press(&mut s, 100, &[point, point]);
                let changed = s.engine.document().scene().vector_layer(target).unwrap().clone();
                if hit[0] == 900. { assert_eq!(changed, original);assert_eq!(s.engine.checkpoint(), checkpoint); }
                else {
                    assert_eq!(changed.path_count(),original.path_count());
                    let first=changed.paths().find(|(_,path)|path.id.0==1).unwrap().1;
                    assert!(matches!(first.style.entries[..],[PaintEntry::Fill(_),PaintEntry::Stroke(_)]));
                    assert_eq!(first.geometry,original.paths().find(|(_,path)|path.id.0==1).unwrap().1.geometry);
                    for (_, before) in original.paths().filter(|(_,path)|path.id.0!=1) {assert_eq!(changed.paths().find(|(_,path)|path.id==before.id).map(|(_,path)|path),Some(before));}
                }
                assert!(s.renderer_mut().region_requests.is_empty());results.push(changed);
            }
            assert_eq!(results[0], results[1]);
        }
    }
}

#[test]
fn vector_fill_gestures_use_settled_gap_reach_off_and_auto() {
    for platform in Platform::ALL {
        for (reach, close, fills) in [(Some(32),true,false),(Some(48),true,true),(None,false,false),(None,true,true),(Some(48),false,true)] {
            let (mut s, target) = vector_session_on(platform);
            let segments = [[[100.,100.],[180.,100.]],[[220.,100.],[300.,100.]],[[300.,100.],[300.,300.]],[[300.,300.],[100.,300.]],[[100.,300.],[100.,100.]]];
            put_paths(&mut s, target, segments.into_iter().enumerate().map(|(i, points)|straight(i as u64+1,&points,false)).collect());
            let original = s.engine.document().scene().vector_layer(target).unwrap().clone();
            let checkpoint = s.engine.checkpoint();
            s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: crate::RegionSource::Editing } }).unwrap();
            let mut editing=s.editing_state();editing.region_gap_reach=reach;editing.region_close_gaps=close;s.restore_editing(editing).unwrap();
            assert!(s.uses_fill_gesture());
            let point=surface_at(&s,[200.,200.]);press(&mut s,100,&[point,point]);
            let object=s.engine.document().scene().vector_layer(target).unwrap();
            assert_eq!(object.path_count(),original.path_count()+usize::from(fills),"{platform:?} reach={reach:?} close={close}");
            if fills {assert!(object.paths().any(|(_, path)|path.style.strokes().next().is_none()&&path.encloses([200.,200.],0.01)));assert!(!s.state.fill_gesture.as_ref().unwrap().seals.is_empty());invoke(&mut s,CommandId::Undo);s.frame(1_020_000_000,1_020_000_000).unwrap();}
            assert_eq!(s.engine.checkpoint(),checkpoint);
            assert!(s.state.fill_gesture.is_none());
            assert!(s.renderer_mut().fill_preview.is_none());assert!(s.renderer_mut().fill_reveal.is_none());
            assert!(s.renderer_mut().region_requests.is_empty());
        }
    }
}

pub(super) fn vector_gap_fill_session(platform:Platform,origins:&[[f64;2]],outer:bool)->(UiSession<Recorder>,OccurrenceHandle) {
    let (mut s,target)=vector_session_on(platform);let mut paths=Vec::new();
    for &[x,y] in origins {
        for points in [[[x,y],[x+80.,y]],[[x+120.,y],[x+200.,y]],[[x+200.,y],[x+200.,y+200.]],[[x+200.,y+200.],[x,y+200.]],[[x,y+200.],[x,y]]] {
            paths.push(straight(paths.len() as u64+1,&points,false));
        }
    }
    if outer {paths.push(straight(paths.len() as u64+1,&[[20.,20.],[380.,20.],[380.,380.],[20.,380.]],true));}
    put_paths(&mut s,target,paths);
    s.layer_action(LayerAction::Tool {tool:LayerCanvasTool::Region {fill:true,source:crate::RegionSource::Editing}}).unwrap();
    s.dispatch(UiAction::SetColor {rgba:[0.1,0.7,0.3,1.]}).unwrap();
    (s,target)
}

#[test]
fn vector_fill_press_previews_half_alpha_and_lift_commits_one_undo() {
    use layer_core::authored::vector::PaintEntry;
    for platform in Platform::ALL {
        let (mut s,target)=vector_gap_fill_session(platform,&[[100.,100.]],false);
        let before=s.engine.document().artwork.clone();let original=s.engine.document().scene().vector_layer(target).unwrap().clone();let checkpoint=s.engine.checkpoint();
        pen_at(&mut s,10,PenPhase::Down,[200.,200.]);s.frame(100_000_000,100_000_000).unwrap();
        let object=s.engine.document().scene().vector_layer(target).unwrap();assert_eq!(object.path_count(),original.path_count()+1);
        let path=object.paths().find(|(_,path)|original.find(path.id).is_none()).unwrap().1;
        let [PaintEntry::Fill(fill)]=&path.style.entries[..] else {panic!("fill-only preview")};
        assert_eq!(fill.paint.rgb().unwrap().rgba[3],0.5);assert!(path.encloses([200.,200.],0.01));assert_eq!(s.engine.checkpoint(),checkpoint);
        assert!(s.renderer_mut().region_requests.is_empty());assert!(s.renderer_mut().fill_preview.is_none());assert!(s.renderer_mut().fill_reveal.is_none());
        pen_at(&mut s,11,PenPhase::Up,[200.,200.]);s.frame(110_000_000,110_000_000).unwrap();
        let object=s.engine.document().scene().vector_layer(target).unwrap();assert_eq!(object.path_count(),original.path_count()+1);
        let path=object.paths().find(|(_,path)|original.find(path.id).is_none()).unwrap().1;
        let [PaintEntry::Fill(fill)]=&path.style.entries[..] else {panic!("committed fill")};assert_eq!(fill.paint.rgb().unwrap().rgba[3],1.);
        assert_ne!(s.engine.checkpoint(),checkpoint);invoke(&mut s,CommandId::Undo);assert_eq!(s.engine.checkpoint(),checkpoint);assert_eq!(s.engine.document().artwork,before);
    }
}

#[test]
fn vector_fill_hold_uses_auto_48_and_slides_off_then_back_to_48() {
    for platform in Platform::ALL {
        let (mut s,target)=vector_gap_fill_session(platform,&[[100.,100.]],false);
        let original=s.engine.document().scene().vector_layer(target).unwrap().clone();let checkpoint=s.engine.checkpoint();
        pen_at(&mut s,10,PenPhase::Down,[200.,200.]);s.frame(100_000_000,100_000_000).unwrap();s.frame(700_000_000,700_000_000).unwrap();
        let view=s.state.fill_gesture.as_ref().unwrap();let pill=view.pill.as_ref().unwrap();
        assert_eq!(pill.value.as_ref(),NumericControl::whole_pixels(0.,64.).compact_text(48.));assert_eq!(s.region_tools.gap_reach,None);
        let tip=view.tip;let off=pill.track[0];
        let mut movement=event(&s,71,PenPhase::Move,1.);movement.surface_position=Point {x:off,y:tip[1]};s.pen(movement);s.frame(710_000_000,710_000_000).unwrap();
        assert_eq!(s.region_tools.gap_reach,None);assert!(!s.region_tools.refinement.close_gaps);assert_eq!(s.engine.document().scene().vector_layer(target),Some(&original));assert_eq!(s.engine.checkpoint(),checkpoint);
        movement=event(&s,72,PenPhase::Move,1.);movement.surface_position=Point {x:tip[0],y:tip[1]};s.pen(movement);s.frame(720_000_000,720_000_000).unwrap();
        assert_eq!(s.region_tools.gap_reach,Some(48));assert!(s.region_tools.refinement.close_gaps);assert_eq!(s.engine.document().scene().vector_layer(target).unwrap().path_count(),original.path_count()+1);
        movement=event(&s,73,PenPhase::Up,1.);movement.surface_position=Point {x:tip[0],y:tip[1]};s.pen(movement);s.frame(730_000_000,730_000_000).unwrap();
        assert_eq!(s.editing_state().region_gap_reach,Some(48));assert_eq!(s.engine.document().scene().vector_layer(target).unwrap().path_count(),original.path_count()+1);
        invoke(&mut s,CommandId::Undo);assert_eq!(s.engine.checkpoint(),checkpoint);assert_eq!(s.engine.document().scene().vector_layer(target),Some(&original));
    }
}

#[test]
fn vector_fill_cancel_escape_and_second_contact_restore_artwork_and_settled_values() {
    for platform in Platform::ALL {for cancel in 0..3 {
        let (mut s,_)=vector_gap_fill_session(platform,&[[100.,100.]],false);
        let mut editing=s.editing_state();editing.region_gap_reach=Some(64);s.restore_editing(editing).unwrap();
        let before=s.engine.document().artwork.clone();let checkpoint=s.engine.checkpoint();let saved=s.editing_state();
        pen_at(&mut s,10,PenPhase::Down,[200.,200.]);s.frame(100_000_000,100_000_000).unwrap();s.frame(700_000_000,700_000_000).unwrap();
        let view=s.state.fill_gesture.as_ref().unwrap();let off=view.pill.as_ref().unwrap().track[0];let y=view.tip[1];
        let mut movement=event(&s,71,PenPhase::Move,1.);movement.surface_position=Point {x:off,y};s.pen(movement);s.frame(710_000_000,710_000_000).unwrap();
        assert_eq!(s.region_tools.gap_reach,None);assert!(!s.region_tools.refinement.close_gaps);assert_eq!(s.editing_state(),saved);
        match cancel {
            0=>{movement=event(&s,72,PenPhase::Cancel,0.);movement.surface_position=Point {x:off,y};s.pen(movement);},
            1=>{key(&mut s,"escape",true,false,false);key(&mut s,"escape",false,false,false);},
            _=>{s.input(UiInput::Pointer {id:42,kind:PointerKind::Touch,button:PointerButton::Primary,position:[off,y],time_ns:720_000_000,phase:ContactPhase::Down}).unwrap();},
        }
        s.frame(730_000_000,730_000_000).unwrap();
        assert_eq!(s.engine.document().artwork,before,"{platform:?} cancellation {cancel}");assert_eq!(s.engine.checkpoint(),checkpoint);assert_eq!(s.editing_state(),saved);
        assert_eq!(s.region_tools.gap_reach,Some(64));assert!(s.region_tools.refinement.close_gaps);assert!(s.state.fill_gesture.is_none());assert!(s.renderer_mut().region_requests.is_empty());
    }}
}

#[test]
fn vector_fill_drag_crosses_three_gappy_faces_in_one_undo() {
    for platform in Platform::ALL {for painted in [false,true] {
        let (mut s,target)=vector_gap_fill_session(platform,&[[100.,100.],[400.,100.],[700.,100.]],false);
        if painted {let p=surface_at(&s,[500.,200.]);press(&mut s,10,&[p,p]);}
        let original=s.engine.document().scene().vector_layer(target).unwrap().clone();let checkpoint=s.engine.checkpoint();
        pen_at(&mut s,30,PenPhase::Down,[200.,200.]);s.frame(300_000_000,300_000_000).unwrap();
        let first=s.engine.document().scene().vector_layer(target).unwrap().clone();assert_eq!(first.path_count(),original.path_count()+1);
        pen_at(&mut s,31,PenPhase::Move,[500.,200.]);assert_eq!(s.engine.document().scene().vector_layer(target),Some(&first));
        s.frame(310_000_000,310_000_000).unwrap();
        let second=s.engine.document().scene().vector_layer(target).unwrap().clone();assert_eq!(second.path_count(),original.path_count()+if painted {1}else{2});
        if painted {assert_eq!(second,first);}
        pen_at(&mut s,32,PenPhase::Move,[800.,200.]);assert_eq!(s.engine.document().scene().vector_layer(target),Some(&second));
        s.frame(320_000_000,320_000_000).unwrap();
        pen_at(&mut s,33,PenPhase::Up,[800.,200.]);s.frame(330_000_000,330_000_000).unwrap();
        let changed=s.engine.document().scene().vector_layer(target).unwrap();assert_eq!(changed.path_count(),original.path_count()+if painted {2}else{3});
        for point in [[200.,200.],[500.,200.],[800.,200.]] {assert_eq!(changed.paths().filter(|(_,p)|original.find(p.id).is_none()&&p.encloses(point,0.01)).count(),usize::from(!painted||point[0]!=500.));}
        for (_,path) in original.paths() {assert_eq!(changed.paths().find(|(_,p)|p.id==path.id).map(|(_,p)|p),Some(path));}
        assert!(s.renderer_mut().region_requests.is_empty());invoke(&mut s,CommandId::Undo);assert_eq!(s.engine.checkpoint(),checkpoint);assert_eq!(s.engine.document().scene().vector_layer(target),Some(&original));
    }}
}

#[test]
fn vector_fill_seal_amends_to_outer_face_or_preserves_an_unfillable_exclusion() {
    for platform in Platform::ALL {for outer in [false,true] {
        let (mut s,target)=vector_gap_fill_session(platform,&[[100.,100.]],outer);
        if outer {let mut editing=s.editing_state();editing.region_gap_reach=Some(48);s.restore_editing(editing).unwrap();}
        let original=s.engine.document().scene().vector_layer(target).unwrap().clone();let checkpoint=s.engine.checkpoint();
        let p=surface_at(&s,[200.,200.]);press(&mut s,10,&[p,p]);
        let filled=s.engine.document().scene().vector_layer(target).unwrap().clone();let first=s.engine.checkpoint();
        let path=filled.paths().find(|(_,p)|original.find(p.id).is_none()).unwrap().1;let id=path.id;assert!(!path.encloses([30.,30.],0.01));
        let seals=s.state.fill_gesture.as_ref().unwrap().seals.clone();assert!(!seals.is_empty());
        if outer {invoke(&mut s,CommandId::SelectionReference);}
        let [a,b]=seals[0];
        let scale=s.logical_viewport.map_or(1.,|logical|s.state.camera.viewport[0] as f32/logical[0]);
        let p=Point {x:(a[0]+b[0])*0.5*scale,y:(a[1]+b[1])*0.5*scale};press(&mut s,20,&[p,p]);
        let changed=s.engine.document().scene().vector_layer(target).unwrap();assert_eq!(changed.path_count(),filled.path_count());
        if outer {let amended=changed.paths().find(|(_,p)|p.id==id).unwrap().1;assert!(amended.encloses([30.,30.],0.01));assert_ne!(amended.geometry,filled.paths().find(|(_,p)|p.id==id).unwrap().1.geometry);}
        else {assert_eq!(changed,&filled);assert_eq!(s.engine.checkpoint(),first);assert_eq!(s.state.fill_gesture.as_ref().unwrap().seals,seals);}
        invoke(&mut s,CommandId::Undo);assert_eq!(s.engine.checkpoint(),checkpoint);assert_eq!(s.engine.document().scene().vector_layer(target),Some(&original));
    }}
}

#[test]
fn raster_reference_vector_fill_stays_tap_only() {
    for platform in Platform::ALL {
        let (mut s,target)=raster_reference_vector_target(platform);let original=s.engine.document().scene().vector_layer(target).unwrap().clone();
        assert!(!s.uses_fill_gesture());pen_at(&mut s,10,PenPhase::Down,[200.,200.]);s.frame(100_000_000,100_000_000).unwrap();
        assert!(s.state.fill_gesture.is_none());assert!(s.renderer_mut().region_requests.is_empty());assert_eq!(s.engine.document().scene().vector_layer(target),Some(&original));
        pen_at(&mut s,11,PenPhase::Up,[200.,200.]);s.frame(110_000_000,110_000_000).unwrap();assert_eq!(s.renderer_mut().region_requests.len(),1);
    }
}

#[test]
#[ignore="workstation vector Fill dispatch and slot timing"]
fn vector_fill_busy_page_timings() {
    use layer_core::authored::vector::{FaceLine,Paint,PaintEntry,Stroke,Style,vector_face};
    for (name,point,expected) in [("small",[50.,50.],true),("large",[1000.,1400.],true),("miss",[150.,150.],false)] {
        let (mut s,target)=vector_session();
        let doc=s.engine.document();let mut composition=doc.composition().clone();composition.size=[2000,2000];
        let edit=layer_core::Edit::Composition(layer_core::authored::RecordChange::replace(&doc.artwork.compositions,doc.artwork.root,Some(composition)).unwrap());s.engine.apply_edit(edit).unwrap();
        let mut paths=vec![straight(1,&[[0.,0.],[100.,0.],[100.,100.],[0.,100.]],true),straight(2,&[[200.,200.],[1800.,200.],[1800.,1800.],[200.,1800.]],true)];
        paths.extend((0..2000).map(|i|{let x=300.+f64::from(i%50)*20.;let y=300.+f64::from(i/50)*20.;straight(i as u64+3,&[[x,y],[x+10.,y+10.]],false)}));
        for path in &mut paths {path.style=Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK),2.))]));}
        put_paths(&mut s,target,paths.clone());invoke(&mut s,CommandId::FitCanvas);
        s.layer_action(LayerAction::Tool {tool:LayerCanvasTool::Region {fill:true,source:crate::RegionSource::Editing}}).unwrap();
        let lines=paths.iter().map(|path|FaceLine::translated(path,[0.;2])).collect::<Vec<_>>();
        let checkpoint=s.engine.checkpoint();let start=std::time::Instant::now();
        pen_at(&mut s,10,PenPhase::Down,point.map(|n|n as f32));s.frame(100_000_000,100_000_000).unwrap();let micros=start.elapsed().as_micros();
        assert_eq!(s.engine.document().scene().vector_layer(target).unwrap().path_count(),2002);assert_eq!(s.engine.checkpoint(),checkpoint);
        eprintln!("vector_fill_busy_page {name} down_frame_us={micros} path_count=2002");
        let start=std::time::Instant::now();pen_at(&mut s,11,PenPhase::Up,point.map(|n|n as f32));s.frame(110_000_000,110_000_000).unwrap();let micros=start.elapsed().as_micros();
        assert_eq!(s.engine.document().scene().vector_layer(target).unwrap().path_count(),2002);assert_eq!(s.engine.checkpoint()!=checkpoint,expected);
        if expected {assert!(s.engine.document().scene().vector_layer(target).unwrap().paths().any(|(_,p)|matches!(p.style.entries[..],[PaintEntry::Fill(_),PaintEntry::Stroke(_)])&&p.encloses(point,0.01)));}
        eprintln!("vector_fill_busy_page {name} lift_frame_us={micros} path_count=2002");
        for reach in [0,16,32,48,64] {
            let start=std::time::Instant::now();let face=vector_face(&lines,point,Some(reach),&[]);let micros=start.elapsed().as_micros();
            assert_eq!(face.is_some(),expected);eprintln!("vector_fill_busy_page {name} slot={reach} elapsed_us={micros}");
        }
    }
}

#[test]
fn vector_fill_far_from_a_completed_seal_adds_an_independent_undo() {
    for platform in Platform::ALL {
        let (mut s,target)=vector_gap_fill_session(platform,&[[100.,100.],[400.,100.]],false);
        let original=s.engine.document().scene().vector_layer(target).unwrap().clone();let checkpoint=s.engine.checkpoint();
        let p=surface_at(&s,[200.,200.]);press(&mut s,10,&[p,p]);
        let first=s.engine.document().scene().vector_layer(target).unwrap().clone();let first_checkpoint=s.engine.checkpoint();
        let first_fill=first.paths().find(|(_,p)|original.find(p.id).is_none()).unwrap().1.clone();assert!(!s.state.fill_gesture.as_ref().unwrap().seals.is_empty());
        let p=surface_at(&s,[500.,200.]);press(&mut s,20,&[p,p]);
        let second=s.engine.document().scene().vector_layer(target).unwrap();assert_eq!(second.path_count(),original.path_count()+2);
        assert_eq!(second.paths().find(|(_,p)|p.id==first_fill.id).unwrap().1,&first_fill);
        assert!(second.paths().any(|(_,p)|first.find(p.id).is_none()&&p.encloses([500.,200.],0.01)));assert_ne!(s.engine.checkpoint(),first_checkpoint);
        invoke(&mut s,CommandId::Undo);s.frame(300_000_000,300_000_000).unwrap();assert_eq!(s.engine.checkpoint(),first_checkpoint);assert_eq!(s.engine.document().scene().vector_layer(target),Some(&first));
        invoke(&mut s,CommandId::Undo);s.frame(400_000_000,400_000_000).unwrap();assert_eq!(s.engine.checkpoint(),checkpoint);assert_eq!(s.engine.document().scene().vector_layer(target),Some(&original));
    }
}

#[test]
fn vector_fill_taps_apply_on_lift_and_a_second_contact_discards_them() {
    for platform in Platform::ALL {for seal in [true,false] {for finger in [true,false] {
        let (mut s,target)=vector_gap_fill_session(platform,&[[100.,100.]],true);
        let mut editing=s.editing_state();editing.region_gap_reach=Some(48);s.restore_editing(editing).unwrap();
        let original=s.engine.document().artwork.clone();let original_checkpoint=s.engine.checkpoint();
        let p=surface_at(&s,[200.,200.]);press(&mut s,10,&[p,p]);
        let point=if seal {
            let seals=&s.state.fill_gesture.as_ref().unwrap().seals;assert!(!seals.is_empty());let [a,b]=seals[0];
            let scale=s.logical_viewport.map_or(1.,|logical|s.state.camera.viewport[0] as f32/logical[0]);
            Point {x:(a[0]+b[0])*0.5*scale,y:(a[1]+b[1])*0.5*scale}
        } else {s.dispatch(UiAction::SetColor {rgba:[0.9,0.2,0.1,1.]}).unwrap();surface_at(&s,[200.,200.])};
        let before=s.engine.document().artwork.clone();let checkpoint=s.engine.checkpoint();
        if finger {
            let pointer=|id,phase,time_ns|UiInput::Pointer {id,kind:PointerKind::Touch,button:PointerButton::Primary,position:[point.x+if id==42 {40.}else{0.},point.y],time_ns,phase};
            s.input(pointer(41,ContactPhase::Down,1_000_000_000)).unwrap();s.frame(1_000_000_000,1_000_000_000).unwrap();
            assert_eq!(s.engine.checkpoint(),checkpoint,"{platform:?} seal={seal}: finger Down");assert_eq!(s.engine.document().artwork,before);
            s.input(pointer(42,ContactPhase::Down,1_010_000_000)).unwrap();s.frame(1_020_000_000,1_020_000_000).unwrap();
            assert_eq!(s.engine.checkpoint(),checkpoint,"{platform:?} seal={seal}: second contact");assert_eq!(s.engine.document().artwork,before);
            continue;
        }
        let mut pen=event(&s,200,PenPhase::Down,1.);pen.surface_position=point;s.pen(pen);s.frame(2_000_000_000,2_000_000_000).unwrap();
        assert_eq!(s.engine.document().artwork,before,"{platform:?} seal={seal}: pen Down");assert_eq!(s.engine.checkpoint(),checkpoint);
        pen=event(&s,201,PenPhase::Up,1.);pen.surface_position=point;s.pen(pen);s.frame(2_010_000_000,2_010_000_000).unwrap();
        assert_ne!(s.engine.document().artwork,before);assert_ne!(s.engine.checkpoint(),checkpoint);
        if seal {
            assert!(s.engine.document().scene().vector_layer(target).unwrap().paths().any(|(_,p)|p.style.strokes().next().is_none()&&p.encloses([30.,30.],0.01)));
            invoke(&mut s,CommandId::Undo);assert_eq!(s.engine.checkpoint(),original_checkpoint);assert_eq!(s.engine.document().artwork,original);
        } else {invoke(&mut s,CommandId::Undo);assert_eq!(s.engine.checkpoint(),checkpoint);assert_eq!(s.engine.document().artwork,before);}
        assert!(s.renderer_mut().region_requests.is_empty());
    }}}
}

#[test]
fn vector_command_search_aliases_find_tools_and_path_actions() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::NewVectorLayer);
    let search = |s: &mut UiSession<Recorder>, query: &str| -> Vec<String> {
        s.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
        s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: query.into() } }).unwrap();
        let ids: Vec<_> = s.state.command_search.as_ref().unwrap().results.iter().map(|r| r.id.clone()).collect();
        s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Close }).unwrap();
        ids
    };
    for query in ["direct selection", "node", "anchor", "bezier", "handles"] {
        let ids = search(&mut s, query);
        assert!(ids.iter().any(|id| id == "command.edit_points"), "{query:?} -> {ids:?}");
    }
    for query in ["pen tool", "bezier", "curve"] {
        let ids = search(&mut s, query);
        assert!(ids.iter().any(|id| id.contains("\"shape\":\"path\"")), "{query:?} -> {ids:?}");
    }
    for query in ["trim", "intersection"] {
        let ids = search(&mut s, query);
        assert!(ids.iter().any(|id| id == "command.eraser"), "{query:?} -> {ids:?}");
    }
    for query in ["select", "selection"] {
        let ids = search(&mut s, query);
        assert!(
            ids.iter().any(|id| matches!(id.as_str(), "command.move" | "command.scale_rotate")),
            "{query:?} -> {ids:?}"
        );
    }
    assert_eq!(
        UiSession::<Recorder>::tool_category(LayerCanvasTool::EditPoints, Tool::Brush),
        ToolCategory::MoveTransform
    );
}

#[test]
fn transform_selects_lines_on_vector_layers_and_tap_narrows_selection() {
    use layer_core::authored::vector::ItemId;
    let (mut s, handle) = vector_session();
    let paint = s.engine.document().scene().children(None).iter().copied()
        .find(|h| s.engine.document().scene().paint_source(*h).is_some()).unwrap();
    put_paths(&mut s, handle, vec![
        straight(1, &[[100., 250.], [500., 350.]], false),
        straight(2, &[[100., 550.], [500., 450.]], false),
    ]);

    let scale_rotate = ToolbarControl::Command { command: CommandId::ScaleRotate };
    let move_control = ToolbarControl::Command { command: CommandId::Move };

    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Painter.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    let header_tile = s.header_view().items.into_iter().find(|item| item.resolved_control == Some(scale_rotate)).unwrap();
    assert_eq!((header_tile.label.as_str(), header_tile.icon), ("Transform", "transform"));

    let paint_tiles = WorkspacePreset::Illustrator.phone_grid_tiles();
    assert_eq!(paint_tiles.len(), 10);
    assert_eq!(paint_tiles[4], crate::PhoneTileKind::Control(scale_rotate));
    s.state.phone.preset = WorkspacePreset::Illustrator;
    let phone_tile = s.state.phone_tools().into_iter().find(|tile| tile.resolved_control == scale_rotate).unwrap();
    assert_eq!((phone_tile.choice.label.as_str(), phone_tile.choice.icon), ("Transform", "transform"));

    let mut saved_layout = WorkspacePreset::Illustrator.layout(Platform::Gtk);
    let remove_id = saved_layout.effective_phone_grid(WorkspacePreset::Illustrator).tiles.iter()
        .find(|tile| tile.kind == crate::PhoneTileKind::Control(scale_rotate)).unwrap().id;
    saved_layout.remove_phone_tool(WorkspacePreset::Illustrator, remove_id).unwrap();
    let saved_json = serde_json::to_string(&saved_layout).unwrap();
    let restored_layout: DockLayout = serde_json::from_str(&saved_json).unwrap();
    assert_eq!(restored_layout.phone_grid.as_ref().unwrap().tiles.len(), 9);
    assert!(restored_layout.phone_grid.as_ref().unwrap().tiles.iter().all(|tile| tile.kind != crate::PhoneTileKind::Control(scale_rotate)));

    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: WorkspacePreset::Illustrator.layout(Platform::Gtk), ..WorkspaceState::default() }) }).unwrap();
    let op_tile = s.panel_view(Panel::Toolbar).unwrap().tiles.into_iter()
        .find(|tile| tile.choice.control == ToolbarControl::ToolSlot { slot: ToolSlotId::Operation }).unwrap();
    assert_eq!(op_tile.resolved_control, move_control);

    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    let paint_op = s.panel_view(Panel::Toolbar).unwrap().tiles.into_iter()
        .find(|tile| tile.choice.control == ToolbarControl::ToolSlot { slot: ToolSlotId::Operation }).unwrap();
    assert_eq!(paint_op.resolved_control, scale_rotate);
    layer(&mut s, LayerAction::Select { id: occurrence_token(handle), mask: false });

    let selected = |s: &UiSession<Recorder>| s.selected_vector_items().map(|v| (*v.items).clone());
    assert_eq!(selected(&s), None);
    invoke(&mut s, CommandId::ScaleRotate);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
    assert_eq!(selected(&s), Some([ItemId(1), ItemId(2)].into()));

    let anchor = |s: &UiSession<Recorder>, id: u64| {
        s.engine.document().scene().vector_layer(handle).unwrap().paths()
            .find(|(_, p)| p.id == ItemId(id)).unwrap().1.geometry.subpaths()[0].anchor(0).point()
    };
    let a1 = anchor(&s, 1);
    let a2 = anchor(&s, 2);
    let drag_from = surface_at(&s, [300., 300.]);
    let drag_to = surface_at(&s, [340., 320.]);
    press(&mut s, 10, &[drag_from, drag_to]);
    assert_eq!(selected(&s), Some([ItemId(1), ItemId(2)].into()));
    assert!((anchor(&s, 1)[0] - (a1[0] + 40.)).abs() < 1e-4);
    assert!((anchor(&s, 2)[0] - (a2[0] + 40.)).abs() < 1e-4);

    let tap = surface_at(&s, [340., 320.]);
    press(&mut s, 100, &[tap, tap]);
    assert_eq!(selected(&s), Some([ItemId(1)].into()));

    s.interaction.modifiers = Modifiers { shift: true, ..Modifiers::default() };
    let second = surface_at(&s, [340., 520.]);
    press(&mut s, 200, &[second, second]);
    assert_eq!(selected(&s), Some([ItemId(1), ItemId(2)].into()));
    press(&mut s, 300, &[second, second]);
    s.interaction.modifiers = Modifiers::default();
    assert_eq!(selected(&s), Some([ItemId(1)].into()));
}

#[test]
fn vector_canvas_bars_cover_selected_paths_and_points() {
    use layer_core::authored::vector::{Anchor, AnchorKind, ItemId, PathGeometry, PathItem, Subpath};
    let (mut s, handle) = vector_session();
    let anchors = [
        Anchor::new([100., 300.], [0., 0.], [40., 0.], AnchorKind::CORNER),
        Anchor::new([250., 300.], [-40., 0.], [40., 0.], AnchorKind::SMOOTH),
        Anchor::new([400., 300.], [-40., 0.], [0., 0.], AnchorKind::CORNER),
    ];
    let path = PathItem::new(
        ItemId(1),
        Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()),
        straight(1, &[[0., 0.], [1., 0.]], false).style,
    );
    put_paths(&mut s, handle, vec![path]);
    assert!(s.state.canvas_bar.is_none(), "no canvas bar until paths are selected");

    invoke(&mut s, CommandId::ScaleRotate);
    let bar = s.state.canvas_bar.as_ref().expect("VectorPaths bar opens for selected paths");
    assert_eq!(bar.context.kind, CanvasBarKind::VectorPaths);
    assert_eq!(bar.placement, CanvasBarPlacement::NearObject);
    assert!(bar.completion.is_empty(), "no Cancel or Apply on vector paths bar");
    let cmds: Vec<_> = bar.items.iter().filter_map(|item| match &item.option {
        ToolOption::Action { state, .. } => Some(state.id),
        _ => None,
    }).collect();
    assert_eq!(cmds, [CommandId::EditPoints, CommandId::TransformFlipHorizontal, CommandId::ClearSelected, CommandId::DuplicateVectorPaths]);

    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    let flat_items: Vec<_> = more.sections.iter().flatten().flat_map(|item| {
        std::iter::once(item).chain(item.sections.iter().flatten())
    }).collect();
    for expected in [
        CommandId::TransformFlipVertical, CommandId::TransformRotateLeft, CommandId::TransformRotateRight,
        CommandId::BringToFront, CommandId::BringForward, CommandId::SendBackward, CommandId::SendToBack,
        CommandId::JoinPaths, CommandId::ClosePath, CommandId::ReversePath,
        CommandId::MakeCompoundPath, CommandId::ReleaseCompoundPath, CommandId::SimplifyPaths,
    ] {
        let cmd = s.command(expected);
        let found = if cmd.enabled {
            flat_items.iter().any(|item| matches!(
                item.action.as_ref(),
                Some(UiAction::Control { input }) if s.preview_control_action(input) == Some(&UiAction::Invoke { command: expected })
            ))
        } else {
            flat_items.iter().any(|item| !item.enabled && item.action.is_none() && item.label.as_str() == cmd.label.as_ref())
        };
        assert!(found, "More missing {expected:?}");
    }

    let checkpoint = s.engine.checkpoint();
    invoke(&mut s, CommandId::DuplicateVectorPaths);
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().path_count(), 2);
    assert_ne!(s.engine.checkpoint(), checkpoint);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.checkpoint(), checkpoint, "Duplicate is one undo step");
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().path_count(), 1);

    invoke(&mut s, CommandId::ScaleRotate);
    let edit_points = s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::EditPoints }).unwrap();
    s.dispatch(edit_points).unwrap();
    let points_bar = s.state.canvas_bar.as_ref().expect("VectorPoints bar opens in EditPoints");
    assert_eq!(points_bar.context.kind, CanvasBarKind::VectorPoints);
    let point_cmds: Vec<_> = points_bar.items.iter().filter_map(|item| match &item.option {
        ToolOption::Action { state, .. } => Some(state.id),
        _ => None,
    }).collect();
    assert_eq!(point_cmds, [CommandId::SmoothPoints, CommandId::CornerPoints, CommandId::ClearSelected]);
    assert_eq!(points_bar.completion.len(), 1);
    assert_eq!(points_bar.completion[0].label.as_ref(), "Done");
    assert!(points_bar.completion[0].accent);

    let pt_more = s.canvas_bar_menu(points_bar.context, points_bar.items.len()).unwrap();
    let pt_items: Vec<_> = pt_more.sections.iter().flatten().collect();
    for expected in [CommandId::SplitPath, CommandId::JoinPaths, CommandId::ClosePath, CommandId::ReversePath, CommandId::SimplifyPaths] {
        let cmd = s.command(expected);
        let found = if cmd.enabled {
            pt_items.iter().any(|item| matches!(
                item.action.as_ref(),
                Some(UiAction::Control { input }) if s.preview_control_action(input) == Some(&UiAction::Invoke { command: expected })
            ))
        } else {
            pt_items.iter().any(|item| !item.enabled && item.action.is_none() && item.label.as_str() == cmd.label.as_ref())
        };
        assert!(found, "Points More missing {expected:?}");
    }

    let mid = surface_at(&s, [250., 300.]);
    press(&mut s, 100, &[mid, mid]);
    assert!(s.command(CommandId::SmoothPoints).selected);
    assert!(!s.command(CommandId::CornerPoints).selected);

    let before_corner = s.engine.checkpoint();
    invoke(&mut s, CommandId::CornerPoints);
    let anchor = *s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.geometry.subpaths()[0].anchor(1);
    assert_eq!(anchor.kind, AnchorKind::CORNER);
    assert_eq!(anchor.in_handle(), [0., 0.], "Corner retracts handles immediately");
    assert_eq!(anchor.out_handle(), [0., 0.]);
    assert!(s.command(CommandId::CornerPoints).selected);

    let seg_start = surface_at(&s, [325., 300.]);
    let seg_end = surface_at(&s, [325., 260.]);
    press(&mut s, 200, &[seg_start, seg_end]);
    let bent = *s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.geometry.subpaths()[0].anchor(1);
    assert_eq!(bent.in_handle(), [0., 0.], "bending a segment beside a corner pulls an independent handle");
    assert!(bent.out_handle()[0].hypot(bent.out_handle()[1]) > 1.);

    press(&mut s, 250, &[mid, mid]);
    invoke(&mut s, CommandId::SmoothPoints);
    let smoothed = *s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.geometry.subpaths()[0].anchor(1);
    assert_eq!(smoothed.kind, AnchorKind::SMOOTH);
    let (a, b) = (smoothed.in_handle(), smoothed.out_handle());
    assert!(a != [0., 0.] && b != [0., 0.], "Smooth pulls retracted handles back out");
    let dot = (a[0] * b[0] + a[1] * b[1]) / (a[0].hypot(a[1]) * b[0].hypot(b[1]));
    assert!(dot < -0.99, "Smooth aligns handles collinearly");

    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.checkpoint(), before_corner);

    let done = s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::Move }).unwrap();
    s.dispatch(done).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::VectorPaths));

    let empty = surface_at(&s, [10., 10.]);
    press(&mut s, 300, &[empty, empty]);
    assert!(s.selected_vector_items().is_none() && s.state.canvas_bar.is_none(), "tapping empty canvas in Move deselects");

    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::EditPoints);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::VectorPoints));
    press(&mut s, 400, &[empty, empty]);
    assert!(s.selected_vector_items().is_none() && s.state.canvas_bar.is_none(), "tapping empty canvas in EditPoints deselects");

    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    s.set_viewport([412., 891.], [412, 891]).unwrap();
    invoke(&mut s, CommandId::ScaleRotate);
    assert_eq!(s.state.canvas_bar.as_ref().unwrap().placement, CanvasBarPlacement::BottomEdge, "phone places vector bar on bottom edge");
}

#[test]
fn vector_hover_cues_highlight_paths_preview_curves_and_show_close_ring() {
    let (mut s, handle) = vector_session();
    put_paths(&mut s, handle, vec![straight(1, &[[100., 250.], [500., 250.]], false)]);

    let hover_at = |s: &mut UiSession<Recorder>, doc: [f64; 2], tool: layer_engine::ToolKind| {
        let pos = surface_at(s, doc);
        s.cursor_input(Some(PenEvent {
            device_id: 1,
            sequence: 1,
            timestamp_ns: 1_000_000,
            view_revision: s.state.camera.revision,
            surface_position: pos,
            pressure: 0.,
            tilt_radians: [0.; 2],
            twist_radians: 0.,
            distance: 0.,
            phase: PenPhase::Hover,
            tool,
            flags: layer_engine::SampleFlags::PRIMARY,
        }));
    };
    let overlay = |s: &UiSession<Recorder>| {
        let mut segments = Vec::new();
        s.append_layer_overlay(&mut segments);
        segments
    };

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Move } }).unwrap();
    hover_at(&mut s, [300., 600.], layer_engine::ToolKind::Mouse);
    assert!(overlay(&s).is_empty(), "empty space emits no hover highlight in Move");
    hover_at(&mut s, [300., 250.], layer_engine::ToolKind::Mouse);
    assert!(overlay(&s).iter().any(|seg| seg.marker == 1.), "hovering a path in Move highlights it");
    hover_at(&mut s, [300., 250.], layer_engine::ToolKind::Finger);
    assert!(overlay(&s).is_empty(), "touch cursor does not trigger hover highlight");

    invoke(&mut s, CommandId::EditPoints);
    hover_at(&mut s, [300., 600.], layer_engine::ToolKind::Pen);
    let base_marker1 = overlay(&s).iter().filter(|seg| seg.marker == 1.).count();
    hover_at(&mut s, [300., 250.], layer_engine::ToolKind::Pen);
    let hover_marker1 = overlay(&s).iter().filter(|seg| seg.marker == 1.).count();
    assert!(hover_marker1 > base_marker1, "hovering a path in Edit Points highlights it");

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } } }).unwrap();
    let a0 = surface_at(&s, [200., 300.]);
    let a0_drag = surface_at(&s, [200., 180.]);
    press(&mut s, 100, &[a0, a0_drag]);
    hover_at(&mut s, [400., 300.], layer_engine::ToolKind::Mouse);
    let curved: Vec<_> = overlay(&s).into_iter().filter(|seg| seg.marker == 0.).collect();
    assert!(curved.len() > 2, "Path tool previews a flattened Bezier curve when last anchor has an outgoing handle, got {}", curved.len());
    let first_seg = curved[0];
    assert!(first_seg.to[1] < first_seg.from[1], "curve departs upward along the outgoing handle");

    let a1 = surface_at(&s, [400., 300.]);
    press(&mut s, 200, &[a1, a1]);
    hover_at(&mut s, [450., 450.], layer_engine::ToolKind::Mouse);
    let open_marker1 = overlay(&s).iter().filter(|seg| seg.marker == 1.).count();
    hover_at(&mut s, [200., 300.], layer_engine::ToolKind::Mouse);
    let close_marker1 = overlay(&s).iter().filter(|seg| seg.marker == 1.).count();
    assert_eq!(close_marker1, open_marker1 + 12, "hovering the first anchor with >=2 points shows the 12-segment close ring");
}

#[test]
fn familiar_color_size_and_live_shape_controls_restyle_selected_vector_paths() {
    use layer_core::authored::vector::{Fill, ItemId, LiveShape, Paint, PaintEntry, PathItem, ShapeKind, Stroke, Style};
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::EffectValue;
    let (mut s, handle) = vector_session();
    let red = RgbColor::new(RgbSpace::Srgb, [0.9, 0.1, 0.1, 1.]).unwrap();
    let green = RgbColor::new(RgbSpace::Srgb, [0.1, 0.8, 0.2, 1.]).unwrap();
    let blue = RgbColor::new(RgbSpace::Srgb, [0.1, 0.2, 0.9, 1.]).unwrap();
    let gold = RgbColor::new(RgbSpace::Srgb, [0.95, 0.75, 0.1, 1.]).unwrap();

    let outline_only = PathItem::new(
        ItemId(1),
        straight(1, &[[100., 100.], [300., 100.]], false).geometry,
        Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(RgbColor::BLACK), 6.))])),
    );
    let fill_only = PathItem::new(
        ItemId(2),
        straight(2, &[[100., 200.], [300., 200.], [300., 300.]], true).geometry,
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })])),
    );
    let both = PathItem::new(
        ItemId(3),
        straight(3, &[[100., 350.], [300., 350.], [300., 450.]], true).geometry,
        Arc::new(Style::new(vec![
            PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::WHITE), unknown: None }),
            PaintEntry::Stroke(Stroke::new(Paint::color(RgbColor::BLACK), 8.)),
        ])),
    );
    put_paths(&mut s, handle, vec![outline_only, fill_only, both]);

    let path_by = |s: &UiSession<Recorder>, id: u64| {
        s.engine.document().scene().vector_layer(handle).unwrap().paths().find(|(_, p)| p.id == ItemId(id)).unwrap().1.clone()
    };
    let stroke_rgb = |p: &PathItem| p.style.strokes().last().and_then(|st| st.paint.rgb()).unwrap();
    let fill_rgb = |p: &PathItem| p.style.entries.iter().find_map(|e| if let PaintEntry::Fill(f) = e { f.paint.rgb() } else { None }).unwrap();

    s.dispatch(UiAction::SetColor { rgba: [0.9, 0.1, 0.1, 1.] }).unwrap();
    assert_eq!(stroke_rgb(&path_by(&s, 1)), RgbColor::BLACK, "Paint tool does not recolor paths");

    invoke(&mut s, CommandId::ScaleRotate);
    assert_eq!(ToolbarNumericBinding::BrushSize.field(&s.state).map(|f| f.value), Some(6.));

    let cp = s.engine.checkpoint();
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Definition { color: red } }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Definition { color: green } }).unwrap();
    assert_eq!(s.engine.checkpoint(), cp, "color scrub previews before committing");
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Up }).unwrap();
    assert_ne!(s.engine.checkpoint(), cp);
    assert_eq!(stroke_rgb(&path_by(&s, 1)), green, "outline-only recolors outline");
    assert_eq!(fill_rgb(&path_by(&s, 2)), green, "fill-only recolors fill");
    assert_eq!(stroke_rgb(&path_by(&s, 3)), green, "both: foreground recolors outline");
    assert_eq!(fill_rgb(&path_by(&s, 3)), RgbColor::WHITE, "both: foreground leaves fill alone");

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.checkpoint(), cp, "entire color scrub is one undo step");

    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Definition { color: green } }).unwrap();
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Cancel }).unwrap();
    assert_eq!(s.engine.checkpoint(), cp, "cancelling a color scrub leaves paths and undo stack unchanged");
    assert_eq!(stroke_rgb(&path_by(&s, 1)), RgbColor::BLACK);

    s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot: ColorSlot::Background, color: blue } }).unwrap();
    assert_eq!(stroke_rgb(&path_by(&s, 1)), blue, "outline-only follows background color change too");
    assert_eq!(fill_rgb(&path_by(&s, 2)), blue, "fill-only follows background color change too");
    assert_eq!(fill_rgb(&path_by(&s, 3)), blue, "both: background recolors fill");
    assert_eq!(stroke_rgb(&path_by(&s, 3)), RgbColor::BLACK, "both: background leaves outline alone");

    let palette_swatch = s.state.color_library.active_palette().swatches[0].clone();
    s.dispatch(UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id: palette_swatch.id } } }).unwrap();
    assert_eq!(stroke_rgb(&path_by(&s, 1)), palette_swatch.color, "palette swatch recolors selection");

    let picked_linear = [0.25_f32, 0.5, 0.75, 1.];
    let picked = RgbColor::from_linear(s.engine.document().composition().color.space, picked_linear).unwrap();
    s.eyedropper.queue(layer_render::ColorSampleSource::Composite, [32, 32]);
    s.frame(10_000_000, 10_000_000).unwrap();
    let request = *s.renderer_mut().sample_requests.last().unwrap();
    s.renderer_mut().sample_reply = Some(layer_render::ColorSample { request_id: request.request_id, rgba: picked_linear, layer: None });
    s.frame(20_000_000, 20_000_000).unwrap();
    assert_eq!(stroke_rgb(&path_by(&s, 1)), picked, "eyedropper recolors selection");

    let temp_linear = [0.8_f32, 0.3, 0.2, 1.];
    let temp_picked = RgbColor::from_linear(s.engine.document().composition().color.space, temp_linear).unwrap();
    invoke(&mut s, CommandId::Eyedropper);
    let p = surface_at(&s, [150., 150.]);
    s.input(pointer_input(99, ContactPhase::Down, PointerKind::Pen, PointerButton::Primary, [p.x, p.y], 25)).unwrap();
    s.frame(30_000_000, 30_000_000).unwrap();
    let req2 = *s.renderer_mut().sample_requests.last().unwrap();
    s.renderer_mut().sample_reply = Some(layer_render::ColorSample { request_id: req2.request_id, rgba: temp_linear, layer: None });
    s.frame(40_000_000, 40_000_000).unwrap();
    s.input(pointer_input(99, ContactPhase::Up, PointerKind::Pen, PointerButton::Primary, [p.x, p.y], 45)).unwrap();
    assert!(!s.painted_for_switch(true), "the drawing is not left before the picked color is on its paths");
    s.frame(50_000_000, 50_000_000).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move, "temporary eyedropper returns to Move");
    assert_eq!(stroke_rgb(&path_by(&s, 1)), temp_picked, "temporary eyedropper recolors selection");

    let before_size = s.engine.checkpoint();
    let size_slider = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
    let cid = UiSession::<Recorder>::test_contact_id(1);
    let sz = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    s.dispatch(ControlInput::down(size_slider, cid, 0, sz(ContactPhase::Down, None))).unwrap();
    s.dispatch(ControlInput::moved(cid, sz(ContactPhase::Move, Some(14.)))).unwrap();
    s.dispatch(ControlInput::moved(cid, sz(ContactPhase::Move, Some(22.)))).unwrap();
    assert_eq!(s.engine.checkpoint(), before_size, "size scrub previews before committing");
    s.dispatch(ControlInput::up(cid, sz(ContactPhase::Up, None))).unwrap();
    assert_ne!(s.engine.checkpoint(), before_size);
    assert_eq!(path_by(&s, 1).style.strokes().last().unwrap().width, 22.);
    assert_eq!(path_by(&s, 3).style.strokes().last().unwrap().width, 22.);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.checkpoint(), before_size, "entire size scrub is one undo step");

    s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(12.), gesture_id: 0 }).unwrap();
    s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(18.), gesture_id: 0 }).unwrap();
    assert_eq!(s.engine.checkpoint(), before_size, "tool-setting contact previews before committing");
    s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Cancel, value: None, gesture_id: 0 }).unwrap();
    assert_eq!(s.engine.checkpoint(), before_size, "cancelling tool-setting contact leaves width unchanged");
    assert_eq!(path_by(&s, 1).style.strokes().last().unwrap().width, 6.);
    s.dispatch(UiAction::SetBrushSize { value: 15. }).unwrap();
    assert_eq!(path_by(&s, 1).style.strokes().last().unwrap().width, 15., "SetBrushSize restyles selected outline width");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.checkpoint(), before_size);

    let layer_id = occurrence_token(handle);
    let shape_cases = [
        (ShapeKind::Rectangle { radii: [0.; 4] }, "path_corner_radius", 24.0_f32),
        (ShapeKind::Polygon { corners: 5 }, "path_shape_corners", 7.0_f32),
        (ShapeKind::Star { points: 5, inner: 0.5 }, "path_shape_points", 8.0_f32),
    ];
    for (kind, key, next) in shape_cases {
        let shape = LiveShape { kind, center: [300., 300.], size: [200., 160.], rotation: 0. };
        let item = PathItem::new(ItemId(10), Arc::new(shape.geometry().unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(gold), 4.))]))).with_shape(shape).unwrap();
        put_paths(&mut s, handle, vec![item]);
        invoke(&mut s, CommandId::SelectAll);
        assert!(s.state.layer_properties.controls.iter().any(|c| c.key == key), "Properties exposes {key}");
        s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: layer_id, key: key.into(), value: EffectValue::Number(next) } }).unwrap();
        let updated = path_by(&s, 10);
        match (key, updated.shape.as_deref().unwrap().kind) {
            ("path_corner_radius", ShapeKind::Rectangle { radii }) => assert_eq!(radii, [24.; 4]),
            ("path_shape_corners", ShapeKind::Polygon { corners }) => assert_eq!(corners, 7),
            ("path_shape_points", ShapeKind::Star { points, .. }) => {
                assert_eq!(points, 8);
                s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: layer_id, key: "path_inner_radius".into(), value: EffectValue::Number(0.3) } }).unwrap();
                assert!(matches!(path_by(&s, 10).shape.as_deref().unwrap().kind, ShapeKind::Star { points: 8, inner } if (inner - 0.3).abs() < 1e-4));
            }
            other => panic!("unexpected shape: {other:?}"),
        }
    }
    invoke(&mut s, CommandId::EditPoints);
    let anchor = path_by(&s, 10).geometry.subpaths()[0].anchor(0).point();
    let from = surface_at(&s, anchor);
    let to = surface_at(&s, [anchor[0] + 30., anchor[1] + 20.]);
    press(&mut s, 500, &[from, to]);
    assert!(path_by(&s, 10).shape.is_none(), "point edit clears LiveShape");
    assert!(!s.state.layer_properties.controls.iter().any(|c| matches!(c.key.as_str(), "path_corner_radius" | "path_shape_corners" | "path_shape_points" | "path_inner_radius")));
}

#[test]
fn brush_list_follows_vector_layer_and_expands_folded_brushes() {
    let mut s = session(Platform::Gtk);
    let paint = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::Pen);
    let paint_subtools: Vec<_> = s.state.tool_set.subtools.iter().map(|i| i.action.clone()).collect();
    assert!(!paint_subtools.contains(&UiAction::ToggleOtherBrushes), "paint layers never fold brushes");
    assert!(paint_subtools.contains(&UiAction::SelectBrush { id: DefaultBrushPreset::RoughGPen as u32 }));

    invoke(&mut s, CommandId::NewVectorLayer);
    let fold_label = s.localization().text(MessageId::TOOL_OTHER_BRUSHES);
    let fold_tip = s.localization().text(MessageId::TOOL_OTHER_BRUSHES_PAINT_ON_PAINT_LAYER);
    let collapsed = &s.state.tool_set.subtools;
    assert_eq!(collapsed.len(), 5, "vector pens and one folded row: {:?}", collapsed.iter().map(|i| &i.label).collect::<Vec<_>>());
    assert_eq!(collapsed[0].action, UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
    assert_eq!(collapsed[1].action, UiAction::SelectBrush { id: DefaultBrushPreset::MaruPen as u32 });
    assert_eq!(collapsed[2].action, UiAction::SelectBrush { id: DefaultBrushPreset::KaburaPen as u32 });
    assert_eq!(collapsed[3].action, UiAction::SelectBrush { id: DefaultBrushPreset::Monoline as u32 });
    assert_eq!(collapsed[4].action, UiAction::ToggleOtherBrushes);
    assert_eq!(collapsed[4].label, fold_label);
    assert_eq!(collapsed[4].tooltip.as_deref(), Some(fold_tip.as_ref()));
    assert_eq!(collapsed[4].icon, "go-next");
    assert!(s.state.tool_set.groups.is_empty(), "dimmed brush group chips stay folded while collapsed");

    s.dispatch(UiAction::ToggleOtherBrushes).unwrap();
    let expanded = &s.state.tool_set.subtools;
    assert!(expanded.len() > 5);
    assert_eq!(expanded[4].action, UiAction::ToggleOtherBrushes);
    assert_eq!(expanded[4].icon, "chevron-down");
    let rough = expanded.iter().find(|i| i.action == UiAction::SelectBrush { id: DefaultBrushPreset::RoughGPen as u32 }).expect("folded brush revealed");
    assert!(rough.disabled_reason.is_some());
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::RoughGPen as u32 }).unwrap();
    assert_eq!(s.state.notice.as_ref().map(|n| n.actions[0].id), Some(NoticeActionId::UseVectorPen), "picking a folded brush keeps the refusal notice");

    s.dispatch(UiAction::ToggleOtherBrushes).unwrap();
    assert_eq!(s.state.tool_set.subtools.len(), 5, "toggling again folds back");

    layer(&mut s, LayerAction::Select { id: occurrence_token(paint), mask: false });
    invoke(&mut s, CommandId::Pen);
    let restored_paint: Vec<_> = s.state.tool_set.subtools.iter().map(|i| i.action.clone()).collect();
    assert_eq!(restored_paint, paint_subtools, "paint layer brush list is completely unchanged");
}

type Step<'a> = &'a dyn Fn(&mut UiSession<Recorder>);
type Drag<'a> = &'a dyn Fn(&mut UiSession<Recorder>, ContactPhase, f32);

fn simplify_bar(s: &UiSession<Recorder>) -> (f32, &str, bool) {
    let bar = s.state.settings_bar.as_ref().filter(|bar| bar.is_trial()).expect("Simplify shows its bar");
    let (ToolOption::Numeric(amount), ToolOption::Choice { items: apply, .. }) = (&bar.items[0].option, &bar.completion[1].option) else { panic!("{bar:?}") };
    (amount.value, &bar.items[1].label, apply[0].enabled)
}

fn set_simplify(s: &mut UiSession<Recorder>, value: f32) -> UiChange {
    s.dispatch(UiAction::SetToolSetting { id: "simplify_amount".into(), value }).unwrap()
}

fn finish_simplify(s: &mut UiSession<Recorder>, action: SimplifyPathsAction) {
    let id = s.vector_simplify.as_ref().unwrap().id;
    s.dispatch(UiAction::SimplifyPaths { id, action }).unwrap();
}

fn shaky_line_session() -> (UiSession<Recorder>, OccurrenceHandle) {
    use layer_core::authored::vector::{Anchor, ItemId, PathGeometry, PathItem, Subpath};
    let (mut s, handle) = vector_session();
    let anchors: Vec<Anchor> = (0..36)
        .map(|i| {
            let x = 100. + f64::from(i) * 14.;
            let y = 240. + (f64::from(i) * 0.25).sin() * 28. + if i % 2 == 0 { 1.5 } else { -1.5 };
            Anchor::corner([x, y])
        })
        .collect();
    let shaky = PathItem::new(
        ItemId(5),
        Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()),
        straight(1, &[[0., 0.], [1., 0.]], false).style,
    );
    put_paths(&mut s, handle, vec![shaky]);
    invoke(&mut s, CommandId::ScaleRotate);
    (s, handle)
}

#[test]
fn simplify_paths_previews_cancels_and_applies_in_one_undo_step() {
    let (mut s, handle) = shaky_line_session();
    assert!(s.command(CommandId::SimplifyPaths).enabled);

    let before_undo = s.engine.undo_len();
    invoke(&mut s, CommandId::SimplifyPaths);
    let (amount, _, can_apply) = simplify_bar(&s);
    assert!(amount == 0.5 && can_apply);
    assert!(s.renderer_mut().vector_motion_paths.is_some(), "Simplify previews live on canvas");

    let change = set_simplify(&mut s, 0.6);
    assert_eq!(change.regions, regions::SETTINGS_BAR, "the bar's value is published with the change");
    let preview_anchors = s.renderer_mut().vector_motion_paths.as_ref().unwrap()[0].geometry.anchor_count();
    assert!(preview_anchors < 15, "preview reduced points: {preview_anchors}");
    assert_eq!(simplify_bar(&s), (0.6, format!("Points: 36 → {preview_anchors}").as_str(), true));
    set_simplify(&mut s, 0.);
    assert!(s.renderer_mut().vector_motion_paths.is_none(), "zero shows the layer itself");
    assert_eq!(simplify_bar(&s).1, "Points: 36 → 36");

    finish_simplify(&mut s, SimplifyPathsAction::Cancel);
    assert!(s.vector_simplify.is_none());
    assert!(s.renderer_mut().vector_motion_paths.is_none());
    assert_eq!(s.engine.undo_len(), before_undo, "Cancel leaves zero undo steps");
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.geometry.anchor_count(), 36);

    invoke(&mut s, CommandId::SimplifyPaths);
    set_simplify(&mut s, 0.6);
    finish_simplify(&mut s, SimplifyPathsAction::Apply);
    assert!(s.vector_simplify.is_none());
    assert!(s.renderer_mut().vector_motion_paths.is_none());
    assert_eq!(s.engine.undo_len(), before_undo + 1, "Apply is one undo step");
    let final_anchors = s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.geometry.anchor_count();
    assert!(final_anchors < 15, "applied path simplified to {final_anchors} anchors");

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.geometry.anchor_count(), 36);
}

#[test]
fn simplify_shows_the_bar_a_filter_try_shows() {
    use crate::CanvasBarKind;
    let (mut s, handle) = shaky_line_session();
    let anchors = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.geometry.anchor_count();
    let kind = |s: &UiSession<Recorder>| s.state.canvas_bar.as_ref().map(|bar| bar.context.kind);
    assert_eq!(kind(&s), Some(CanvasBarKind::VectorPaths));

    invoke(&mut s, CommandId::SimplifyPaths);
    let bar = s.state.settings_bar.clone().unwrap();
    assert!(kind(&s).is_none() && bar.is_trial() && bar.key.is_none());
    assert_eq!(&*crate::UiSnapshot::from_state(s.state(), UiChange::default(), 0).tool_setting("simplify_amount").unwrap().label, "Simplify");
    assert_eq!(bar.completion.iter().map(|item| (item.setting_id().unwrap(), item.accent)).collect::<Vec<_>>(), [("simplify-cancel", false), ("simplify-apply", true)]);

    let drag = |s: &mut UiSession<Recorder>, phase, value| {
        s.dispatch(UiAction::ToolSettingContact { id: "simplify_amount".into(), phase, value, gesture_id: 0 }).unwrap();
        simplify_bar(s).0
    };
    assert_eq!(drag(&mut s, ContactPhase::Down, Some(0.7)), 0.7);
    assert_eq!(drag(&mut s, ContactPhase::Move, Some(1.)), 1.);
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, bar.context, "a new count keeps the bar being dragged");
    assert_eq!(drag(&mut s, ContactPhase::Cancel, None), 0.5);
    drag(&mut s, ContactPhase::Down, Some(0.9));
    assert_eq!(drag(&mut s, ContactPhase::Up, Some(0.8)), 0.8);
    s.dispatch(UiAction::ResetToolSetting { id: "simplify_amount".into() }).unwrap();
    assert_eq!(simplify_bar(&s).0, 0.5);

    let undo = s.engine.undo_len();
    let selected = s.selected_vector_items().unwrap().items.clone();
    let [from, to] = [[340., 240.], [340., 400.]].map(|at| surface_at(&s, at));
    press(&mut s, 100, &[from, to]);
    for pressed in [true, false] { key(&mut s, "arrowleft", pressed, false, false); }
    assert!(s.vector_simplify.is_some() && s.engine.undo_len() == undo, "presses and arrow keys leave the paths alone");
    assert!(s.renderer_mut().vector_motion_paths.is_some());

    let closes: [(&str, Step); 4] = [
        ("Escape", &|s| for pressed in [true, false] { key(s, "escape", pressed, false, false); }),
        ("Undo", &|s| { invoke(s, CommandId::Undo); }),
        ("another tool", &|s| { invoke(s, CommandId::Pencil); }),
        ("a filter", &|s| { s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap(); }),
    ];
    for (how, close) in closes {
        if s.vector_simplify.is_none() { invoke(&mut s, CommandId::ScaleRotate); invoke(&mut s, CommandId::SimplifyPaths); }
        close(&mut s);
        assert!(s.vector_simplify.is_none() && s.renderer_mut().vector_motion_paths.is_none(), "{how} cancels");
        assert_eq!((s.engine.undo_len(), anchors(&s)), (undo, 36), "{how}");
        if how != "another tool" { assert_eq!(s.selected_vector_items().map(|chosen| &chosen.items), Some(&selected), "{how} keeps the selection"); }
    }
    invoke(&mut s, CommandId::SimplifyPaths);
    assert!(s.filter_trial.is_none() && s.vector_simplify.is_some());
    invoke(&mut s, CommandId::ZenMode);
    assert_eq!(simplify_bar(&s).0, 0.5);
    finish_simplify(&mut s, SimplifyPathsAction::Cancel);
    assert!(s.state.settings_bar.is_none());
}

#[test]
fn simplify_ends_when_something_else_takes_over_its_preview() {
    use layer_core::color::RgbColor;
    let size = |s: &mut UiSession<Recorder>, phase, value| { s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 }).unwrap(); };
    let takeovers: [(&str, Step); 6] = [
        ("a width drag that comes back", &|s| {
            let width = s.selected_vector_outline_width();
            for (phase, value) in [(ContactPhase::Down, Some(12.)), (ContactPhase::Move, width), (ContactPhase::Up, width)] { size(s, phase, value); }
        }),
        ("a press on the width slider", &|s| for phase in [ContactPhase::Down, ContactPhase::Cancel] { size(s, phase, None); }),
        ("a cancelled color drag", &|s| {
            s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
            s.dispatch(UiAction::Color { action: ColorAction::Definition { color: RgbColor::WHITE } }).unwrap();
            s.dispatch(UiAction::ColorContact { phase: ContactPhase::Cancel }).unwrap();
        }),
        ("saving", &|s| { invoke(s, CommandId::SaveDocument); }),
        ("a new graphics device", &|s| { s.replace_renderer(Recorder::default()).unwrap(); }),
        ("Escape during a press on the canvas", &|s| {
            pointer(s, 77, ContactPhase::Down, [340., 240.], PointerButton::Primary);
            key(s, "escape", true, false, false);
        }),
    ];
    for (what, take_over) in takeovers {
        let (mut s, handle) = shaky_line_session();
        let undo = s.engine.undo_len();
        invoke(&mut s, CommandId::SimplifyPaths);
        take_over(&mut s);
        assert!(s.renderer_mut().vector_motion_paths.is_none(), "{what} shows the paths as they are");
        assert!(s.vector_simplify.is_none() && !s.state.settings_bar.as_ref().is_some_and(crate::CanvasBarView::is_trial), "{what} closes the bar");
        let anchors = s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.geometry.anchor_count();
        assert_eq!((s.engine.undo_len(), anchors), (undo, 36), "{what} changes nothing");
    }
}

#[test]
fn an_edit_that_ends_simplify_keeps_its_own_drag() {
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::EffectValue;
    let token = |s: &UiSession<Recorder>| s.state.layer_properties.layer.unwrap();
    let width = |s: &mut UiSession<Recorder>, gesture_id, phase, value| { s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id }).unwrap(); };
    let drags: [(&str, Drag); 4] = [
        ("size slider", &|s, phase, value| width(s, 0, phase, matches!(phase, ContactPhase::Move | ContactPhase::Up).then_some(value))),
        ("size slider with its own contact", &|s, phase, value| width(s, 7, phase, matches!(phase, ContactPhase::Move | ContactPhase::Up).then_some(value))),
        ("color", &|s, phase, value| {
            if phase == ContactPhase::Move { s.dispatch(UiAction::Color { action: ColorAction::Definition { color: RgbColor::new(RgbSpace::Srgb, [value / 20., 0., 0., 1.]).unwrap() } }).unwrap(); }
            else { s.dispatch(UiAction::ColorContact { phase }).unwrap(); }
        }),
        ("path property", &|s, phase, value| {
            let action = Box::new(EffectAction::Set { layer: token(s), key: "path_width".into(), value: EffectValue::Number(value) });
            s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action } }).unwrap();
        }),
    ];
    for (what, drag) in drags {
        for release in [ContactPhase::Cancel, ContactPhase::Up] {
            let (mut s, handle) = shaky_line_session();
            let style = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.style.clone();
            let (undo, before) = (s.engine.undo_len(), style(&s));
            invoke(&mut s, CommandId::SimplifyPaths);
            drag(&mut s, ContactPhase::Down, 12.);
            for value in [12., 18.] {
                drag(&mut s, ContactPhase::Move, value);
                s.frame(1, 1).unwrap();
                assert!(s.renderer_mut().vector_motion_paths.is_some(), "{what} previews");
                assert_eq!((s.engine.undo_len(), style(&s)), (undo, before.clone()), "{what} commits nothing while held");
            }
            assert!(s.vector_simplify.is_none() && !s.state.settings_bar.as_ref().is_some_and(crate::CanvasBarView::is_trial), "{what} ends Simplify");
            drag(&mut s, release, 18.);
            assert!(s.renderer_mut().vector_motion_paths.is_none(), "{what} ends its preview");
            let committed = release == ContactPhase::Up;
            assert_eq!((s.engine.undo_len() - undo, style(&s) != before), (usize::from(committed), committed), "{what} {release:?}");
        }
    }
}

#[test]
fn a_try_started_during_a_press_shows_its_own_bar() {
    let (mut s, _) = shaky_line_session();
    invoke(&mut s, CommandId::Pen);
    pointer(&mut s, 77, ContactPhase::Down, [900., 700.], PointerButton::Primary);
    for _ in 0..2 {
        invoke(&mut s, CommandId::SimplifyPaths);
        assert!(!s.has_filter_trial());
        assert_eq!(simplify_bar(&s).0, 0.5);
        s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
        assert!(s.has_filter_trial() && s.vector_simplify.is_none());
        assert_eq!(s.state.settings_bar.as_ref().and_then(|bar| bar.key.as_deref()), Some("filter/gaussian_blur"));
    }
    key(&mut s, "escape", true, false, false);
    assert!(!s.trying() && !s.state.settings_bar.as_ref().is_some_and(crate::CanvasBarView::is_trial));
}

#[test]
fn simplify_leaves_the_active_brush_alone() {
    for edit_last_stroke in [false, true] {
        let (mut s, _) = shaky_line_session();
        invoke(&mut s, CommandId::Pen);
        if edit_last_stroke { invoke(&mut s, CommandId::EditLastStroke); }
        invoke(&mut s, CommandId::SimplifyPaths);
        let contact = |s: &mut UiSession<Recorder>, phase, value| {
            s.dispatch(UiAction::ToolSettingContact { id: "simplify_amount".into(), phase, value, gesture_id: 0 }).unwrap();
            simplify_bar(s).0
        };
        contact(&mut s, ContactPhase::Down, Some(0.7));
        assert_eq!(contact(&mut s, ContactPhase::Move, Some(0.8)), 0.8);
        assert_eq!(contact(&mut s, ContactPhase::Cancel, None), 0.5);
        set_simplify(&mut s, 0.8);
        let Some(crate::control_offers::ResetPlan::Action(reset)) = s.state.settings_bar.as_ref().unwrap().items[0].reset_plan.clone() else { panic!("the slider resets") };
        s.dispatch(reset).unwrap();
        assert_eq!(simplify_bar(&s).0, 0.5);
        set_simplify(&mut s, 1.);
        invoke(&mut s, CommandId::SimplifyPaths);
        assert_eq!(simplify_bar(&s).0, 1., "choosing Simplify again keeps the open one");
    }
}

#[test]
fn simplify_refuses_paths_with_nothing_to_remove() {
    use layer_core::authored::vector::{ItemId, LiveShape, PathItem, ShapeKind};
    let (mut s, handle) = vector_session();
    let line = straight(1, &[[100., 100.], [300., 100.]], false);
    let octagon = PathItem { id: ItemId(2), ..line.with_shape(LiveShape { kind: ShapeKind::Polygon { corners: 8 }, center: [300., 300.], size: [200., 160.], rotation: 0. }).unwrap() };
    put_paths(&mut s, handle, vec![line, octagon]);
    invoke(&mut s, CommandId::ScaleRotate);
    assert_eq!(s.dispatch(UiAction::Invoke { command: CommandId::SimplifyPaths }).unwrap_err(), "No points can be removed here");
    assert!(s.vector_simplify.is_none());
}

#[test]
fn simplify_in_edit_points_changes_only_a_run_of_selected_points() {
    use layer_core::authored::vector::{Anchor, ItemId, PathGeometry, PathItem, Subpath};
    let (mut s, handle) = vector_session();
    let anchors: Vec<Anchor> = (0..20).map(|i| Anchor::corner([100. + f64::from(i) * 20., 200. + f64::from(i % 2)])).collect();
    let path = PathItem::new(ItemId(5), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()), straight(1, &[[0., 0.], [1., 0.]], false).style);
    let other = PathItem { id: ItemId(6), ..path.with_geometry(Arc::new(path.geometry.transformed(|[x, y]| [x, y + 200.]).unwrap())) };
    put_paths(&mut s, handle, vec![path, other]);
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::EditPoints);
    let geometry = |s: &UiSession<Recorder>, id| s.engine.document().scene().vector_layer(handle).unwrap().paths().find(|(_, path)| path.id == ItemId(id)).unwrap().1.geometry.clone();
    let choose = |s: &mut UiSession<Recorder>, at: u64, [first, last]: [f64; 2]| {
        let corners = [surface_at(s, [90. + first * 20., 140.]), surface_at(s, [110. + last * 20., 260.])];
        press(s, at, &corners);
    };

    choose(&mut s, 100, [4., 5.]);
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::SimplifyPaths }).is_err());
    assert!(s.vector_simplify.is_none());

    choose(&mut s, 400, [4., 9.]);
    invoke(&mut s, CommandId::SimplifyPaths);
    set_simplify(&mut s, 1.);
    assert_eq!(simplify_bar(&s).1, "Points: 6 → 2");
    let marked = |s: &UiSession<Recorder>, anchor: usize| {
        let [x, y] = s.document_to_logical()(Point { x: anchors[anchor].point()[0] as f32, y: anchors[anchor].point()[1] as f32 });
        let mut segments = Vec::new();
        s.append_layer_overlay(&mut segments);
        segments.iter().any(|segment| ((segment.from[0] + segment.to[0]) * 0.5 - x).hypot((segment.from[1] + segment.to[1]) * 0.5 - y) < 8.)
    };
    assert!(marked(&s, 4) && !marked(&s, 6) && marked(&s, 9), "the canvas shows the points that remain");
    set_simplify(&mut s, 0.);
    assert!(marked(&s, 6));
    set_simplify(&mut s, 1.);
    finish_simplify(&mut s, SimplifyPathsAction::Apply);
    assert_eq!(geometry(&s, 6).anchor_count(), 20);
    let left: Vec<Anchor> = geometry(&s, 5).subpaths()[0].anchors().copied().collect();
    assert_eq!(left.len(), 16);
    assert_eq!((&left[..4], &left[6..]), (&anchors[..4], &anchors[10..]));
}

#[test]
fn simplify_spreads_a_large_selection_over_frames_before_it_can_apply() {
    use layer_core::authored::vector::{Anchor, ItemId, PathGeometry, PathItem, Subpath};
    let (mut s, handle) = vector_session();
    let paths = (0..60u32).map(|p| {
        let anchors: Vec<Anchor> = (0..60).map(|i| Anchor::corner([100. + f64::from(i) * 6., 100. + f64::from(p) * 5. + f64::from(i * 7 % 5) * 0.5])).collect();
        PathItem::new(ItemId(u64::from(p) + 5), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()), straight(1, &[[0., 0.], [1., 0.]], false).style)
    }).collect();
    put_paths(&mut s, handle, paths);
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::SimplifyPaths);
    let undo = s.engine.undo_len();
    assert_eq!(simplify_bar(&s), (0.5, "Points: 3600 → …", false));
    assert!(s.renderer_mut().vector_motion_paths.is_none());
    finish_simplify(&mut s, SimplifyPathsAction::Apply);
    assert_eq!(s.engine.undo_len(), undo);
    let mut frames = 0;
    while !simplify_bar(&s).2 {
        assert_eq!(s.frame_demand(), FrameDemand::Work);
        frames += 1;
        assert!(s.frame(frames, frames).unwrap().canvas_wake);
        assert!(frames < 200);
    }
    assert!(frames > 1);
    assert!(s.renderer_mut().vector_motion_paths.as_ref().unwrap().iter().all(|path| path.geometry.anchor_count() < 60));
    finish_simplify(&mut s, SimplifyPathsAction::Apply);
    assert_eq!(s.engine.undo_len(), undo + 1);
}

#[test]
fn holding_a_vector_pen_stroke_snaps_to_shape_and_edit_shape_swaps_close_fits() {
    use layer_core::authored::vector::ShapeKind;
    let (mut s, handle) = vector_session();
    let mut seq = 1u64;
    let mut t = 1_000_000_000u64;
    let mut send = |s: &mut UiSession<Recorder>, phase: PenPhase, doc_pt: [f64; 2], time_ns: u64| {
        let mut e = event(s, seq, phase, 0.7);
        seq += 1;
        e.timestamp_ns = time_ns;
        e.surface_position = surface_at(s, doc_pt);
        s.pen(e);
    };

    let n = 48;
    for i in 0..n {
        let a = std::f64::consts::TAU * (f64::from(i) / f64::from(n)) * 0.98;
        let pt = [420. + 130. * a.cos(), 340. + 120. * a.sin()];
        send(&mut s, if i == 0 { PenPhase::Down } else { PenPhase::Move }, pt, t);
        s.frame(t, t).unwrap();
        t += 10_000_000;
    }
    let hold_pt = [420. + 130. * (std::f64::consts::TAU * 0.98).cos(), 340. + 120. * (std::f64::consts::TAU * 0.98).sin()];
    s.frame(t + 200_000_000, t + 200_000_000).unwrap();
    assert!(s.renderer_mut().vector_preview.as_ref().is_some_and(|p| p.paths[0].shape.is_none()), "short pause does not snap yet");

    s.input_complete_until(t);
    t += 550_000_000;
    s.frame(t, t).unwrap();
    assert!(s.renderer_mut().vector_preview.as_ref().is_some_and(|p| p.paths[0].shape.is_none()), "a late frame does not know yet whether the pen moved on");
    s.input_complete_until(t);
    s.frame(t, t).unwrap();
    let preview = s.renderer_mut().vector_preview.as_ref().expect("snapped shape previews before pen-up");
    assert!(matches!(preview.paths[0].shape.as_deref().map(|sh| sh.kind), Some(ShapeKind::Ellipse)));

    let before_undo = s.engine.undo_len();
    send(&mut s, PenPhase::Up, hold_pt, t + 10_000_000);
    s.frame(t + 20_000_000, t + 20_000_000).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint, "stays on pen tool after snap");
    assert_eq!(s.engine.undo_len(), before_undo + 1, "snap commit is one undo step");
    let committed = s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.clone();
    let committed_shape = committed.shape.as_deref().expect("committed as live shape");
    assert_eq!(committed_shape.kind, ShapeKind::Ellipse);
    assert!((committed_shape.size[0] - committed_shape.size[1]).abs() < 1e-3, "near-round stroke snaps to circle first");

    let bar = s.state.canvas_bar.as_ref().expect("Edit shape bar appears after snap");
    assert_eq!(bar.context.kind, CanvasBarKind::VectorSnap);
    assert_eq!(bar.items.len(), 1);
    assert_eq!(bar.items[0].menu, Some(CanvasBarMenu::EditShape));
    assert!(!bar.items[0].icon_only);
    let menu = s.canvas_bar_choice_menu(bar.context, "edit_shape").expect("Edit shape dropdown");
    let labels: Vec<&str> = menu.sections[0].iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels[0], "Circle");
    assert_eq!(labels[1], "Ellipse");
    assert_eq!(menu.sections[0][0].selected, Some(true));

    let swap_action = menu.sections[0][1].action.clone().unwrap();
    s.dispatch(swap_action).unwrap();
    s.frame(t + 40_000_000, t + 40_000_000).unwrap();
    let swapped = s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.clone();
    assert_eq!(swapped.id, committed.id, "swap replaces the snapped shape in place");
    let swapped_shape = swapped.shape.as_deref().unwrap();
    assert_eq!(swapped_shape.kind, ShapeKind::Ellipse);
    assert!((swapped_shape.size[0] - swapped_shape.size[1]).abs() > 4., "swapped to ellipse proportions");

    invoke(&mut s, CommandId::Undo);
    let undone = s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.clone();
    assert!((undone.shape.as_deref().unwrap().size[0] - undone.shape.as_deref().unwrap().size[1]).abs() < 1e-3, "undo reverts swap in one step");
    assert!(s.state.canvas_bar.is_none(), "undo clears recent snap bar");
}

fn make_stroke_path(id: u64, anchors: &[layer_core::authored::vector::Anchor], width: f64) -> layer_core::authored::vector::PathItem {
    use layer_core::authored::vector::*;
    let geometry = PathGeometry::new(vec![Subpath::new(anchors, false)]).unwrap();
    let style = Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), width))]);
    PathItem::new(ItemId(id), Arc::new(geometry), Arc::new(style))
}

#[test]
fn mouse_double_click_and_touch_double_tap_on_unselected_path_open_edit_points() {
    use layer_core::authored::vector::{Anchor, AnchorKind, ItemId, Record, VectorObject};
    let (mut s, handle) = vector_session();
    let arch = make_stroke_path(
        1,
        &[
            Anchor::new([220., 400.], [0., 0.], [60., -120.], AnchorKind::CORNER),
            Anchor::new([420., 400.], [-60., -120.], [0., 0.], AnchorKind::CORNER),
        ],
        10.,
    );
    let apex = arch.geometry.segments().next().unwrap().point(0.5);
    let object = VectorObject::from_records(vec![Record::Path(arch)]);
    let edit = s.engine.document().vector_object_edit(handle, object).unwrap();
    s.engine.apply_edit(edit).unwrap();
    s.refresh_document();

    let send_click = |s: &mut UiSession<Recorder>, kind: PointerKind, tool: layer_engine::ToolKind, at_surface: layer_core::Point, seq: u64| {
        let t0 = seq * 10_000_000;
        let t1 = (seq + 1) * 10_000_000;
        let pos = [at_surface.x, at_surface.y];
        let down = s.input(test_support::pointer_input(1, ContactPhase::Down, kind, PointerButton::Primary, pos, t0)).unwrap();
        assert!(down.paint, "{kind:?} press on path routes to vector Move");
        let mut e = event(s, seq, PenPhase::Down, 0.5);
        e.tool = tool;
        e.surface_position = at_surface;
        s.pen(e);
        s.frame(t0, t0).unwrap();
        let mut up = event(s, seq + 1, PenPhase::Up, 0.);
        up.tool = tool;
        up.surface_position = at_surface;
        s.pen(up);
        s.frame(t1, t1).unwrap();
        s.input(test_support::pointer_input(1, ContactPhase::Up, kind, PointerButton::Primary, pos, t1)).unwrap();
    };

    for (i, (kind, tool)) in [
        (PointerKind::Mouse, layer_engine::ToolKind::Mouse),
        (PointerKind::Touch, layer_engine::ToolKind::Finger),
    ].into_iter().enumerate() {
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(handle, std::collections::BTreeSet::new()).unwrap();
        s.refresh_document();
        assert!(s.selected_vector_items().is_none());

        let base_seq = 100 * (i as u64 + 1);
        let at = surface_at(&s, apex);
        send_click(&mut s, kind, tool, at, base_seq);
        assert!(s.selected_vector_items().is_some(), "{kind:?} first tap selects path");
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);

        send_click(&mut s, kind, tool, at, base_seq + 12);
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints, "{kind:?} double click on arch apex opens Edit points");
        assert!(s.selected_vector_items().is_some_and(|sel| sel.items.contains(&ItemId(1))));
    }
}

fn press_change(s: &mut UiSession<Recorder>, first: u64, points: &[Point]) -> UiChange {
    let mut combined = UiChange::default();
    for (i, point) in points.iter().enumerate() {
        let phase = if i == 0 { PenPhase::Down } else if i + 1 == points.len() { PenPhase::Up } else { PenPhase::Move };
        let mut e = event(s, first + i as u64, phase, 0.5);
        e.surface_position = *point;
        s.pen(e);
        let c = s.frame((first + i as u64) * 10_000_000, (first + i as u64) * 10_000_000).unwrap();
        combined = combined.merged(c);
    }
    combined
}

#[test]
fn selected_path_width_uses_outline_span_and_syncs_brush_snapshot_on_reselection_and_resize() {
    use layer_core::authored::vector::{Anchor, Record, VectorObject};
    let (mut s, handle) = vector_session();
    let p1 = make_stroke_path(1, &[Anchor::corner([150., 220.]), Anchor::corner([450., 220.])], 66.);
    let p2 = make_stroke_path(2, &[Anchor::corner([150., 420.]), Anchor::corner([450., 420.])], 18.);
    let object = VectorObject::from_records(vec![Record::Path(p1), Record::Path(p2)]);
    let edit = s.engine.document().vector_object_edit(handle, object).unwrap();
    s.engine.apply_edit(edit).unwrap();
    s.refresh_document();

    invoke(&mut s, CommandId::Move);
    let mut snap = UiSnapshot::from_state(&s.state, UiChange::default(), 0);

    let on_p1 = surface_at(&s, [300., 220.]);
    let change = press_change(&mut s, 10, &[on_p1, on_p1]);
    snap = snap.publish_session(&mut s, change, 1);
    assert_ne!(change.regions & regions::BRUSH, 0);
    let size = ToolbarNumericBinding::BrushSize.field(&s.state).expect("size bound to selection");
    assert_eq!(size.label.as_ref(), "Outline width");
    assert_eq!(size.numeric, NumericControl::outline_width());
    assert_eq!(size.numeric.soft_max, 100.0);
    assert!((snap.brush.setting("size").unwrap().value - 66.).abs() < 0.01);

    let drag_top = size.numeric.resolve(66., NumericOperation::Position { position: 1.0 }).unwrap().value;
    assert_eq!(drag_top, 100.0, "dragging cannot jump past 100 px");
    let typed = size.numeric.resolve(66., NumericOperation::Expression { text: "250".into() }).unwrap().value;
    assert_eq!(typed, 250.0, "typed values stay exact past slider max");

    let on_p2 = surface_at(&s, [300., 420.]);
    let change = press_change(&mut s, 50, &[on_p2, on_p2]);
    snap = snap.publish_session(&mut s, change, 2);
    assert_ne!(change.regions & regions::BRUSH, 0, "selecting another path publishes BRUSH");
    assert!((snap.brush.setting("size").unwrap().value - 18.).abs() < 0.01);

    let prop_change = s.dispatch(UiAction::Effect {
        action: EffectAction::Set { layer: occurrence_token(handle), key: "path_width".into(), value: layer_core::EffectValue::Number(34.5) },
    }).unwrap();
    snap = snap.publish_session(&mut s, prop_change, 3);
    assert_ne!(prop_change.regions & regions::BRUSH, 0, "editing Properties outline width publishes BRUSH");
    assert!((snap.brush.setting("size").unwrap().value - 34.5).abs() < 0.01);
}

#[test]
fn figure_on_vector_layer_uses_vector_pen_width_not_eraser_size() {
    let (mut s, handle) = vector_session();
    let pen_width = s.state.brush.diameter;
    invoke(&mut s, CommandId::Eraser);
    s.dispatch(UiAction::SetBrushSize { value: 180. }).unwrap();
    assert_eq!(s.state.brush.diameter, 180.);

    s.dispatch(UiAction::Layer {
        action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Ellipse, paint: FigurePaint::Outline } },
    }).unwrap();
    let setting = s.state.tool_settings.iter().find(|setting| setting.id == "size").expect("Figure outline width");
    assert!((setting.value - pen_width).abs() < 0.01, "Figure uses vector pen width ({pen_width}), not 180 px eraser: {}", setting.value);

    let start = surface_at(&s, [200., 200.]);
    let end = surface_at(&s, [420., 360.]);
    press(&mut s, 20, &[start, end]);
    let ellipse = s.engine.document().scene().vector_layer(handle).unwrap().paths().next().expect("ellipse created").1;
    let width = ellipse.style.strokes().last().expect("outline stroke").width as f32;
    assert!((width - pen_width).abs() < 0.01, "ellipse stroke width is {width}, expected {pen_width}");

    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 12. }).unwrap();
    assert!((s.state.tool_settings.iter().find(|setting| setting.id == "size").unwrap().value - 12.).abs() < 0.01);
    invoke(&mut s, CommandId::Eraser);
    assert_eq!(s.state.brush.diameter, 180., "editing Figure width does not alter Eraser diameter");
}

#[test]
fn held_figure_width_keeps_vector_pen_unchanged_until_lift_without_changing_eraser() {
    let (mut s, _) = vector_session();
    let pen = s.state.brush.preset;
    s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
    assert!((s.tools.brush(pen).unwrap().diameter - 18.0).abs() < 1e-3);

    invoke(&mut s, CommandId::Eraser);
    s.dispatch(UiAction::SetBrushSize { value: 180.0 }).unwrap();
    assert!((s.state.brush.diameter - 180.0).abs() < 1e-3);

    s.dispatch(UiAction::Layer {
        action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Ellipse, paint: FigurePaint::Outline } },
    }).unwrap();
    let contact = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let controls = s.test_controls();
    let width_ref = controls.find_action(ControlSurface::SettingsBar, &contact(ContactPhase::Down, None))
        .or_else(|| controls.find_action(ControlSurface::ToolPanel, &contact(ContactPhase::Down, None)))
        .or_else(|| controls.find_action(ControlSurface::Toolbar, &contact(ContactPhase::Down, None)))
        .expect("Figure width offer");
    let shown_width = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|f| f.id == "size").unwrap().value;

    let cid = ContactId::new(1, std::num::NonZeroU64::new(1).unwrap());
    assert!(s.dispatch(ControlInput::down(width_ref, cid, 0, contact(ContactPhase::Down, Some(18.0)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(cid, contact(ContactPhase::Move, Some(12.0)))).unwrap().control_admitted);
    assert!((shown_width(&s) - 12.0).abs() < 1e-2, "Figure shows preview width 12");
    assert!((s.tools.brush(pen).unwrap().diameter - 18.0).abs() < 1e-3, "stored pen remains 18 until lift");
    assert!((s.state.brush.diameter - 180.0).abs() < 1e-3, "Eraser stays 180");

    assert!(s.dispatch(ControlInput::up(cid, contact(ContactPhase::Up, Some(12.0)))).unwrap().control_admitted);
    assert!((shown_width(&s) - 12.0).abs() < 1e-2);
    assert!((s.tools.brush(pen).unwrap().diameter - 12.0).abs() < 1e-3, "lift commits 12 to pen");
    invoke(&mut s, CommandId::Eraser);
    assert!((s.state.brush.diameter - 180.0).abs() < 1e-3, "Eraser remains 180 after lift");
}

#[test]
fn move_label_and_outline_width_copy_match_across_surfaces() {
    let mut s = session(Platform::Gtk);
    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Illustrator.layout(Platform::Gtk)).unwrap();
    invoke(&mut s, CommandId::Move);
    let paint_move = s.state.tool_set.subtools.iter().find(|i| i.action == UiAction::Invoke { command: CommandId::Move }
        || matches!(i.action, UiAction::ChooseToolVariant { variant: ToolVariant::Command { command: CommandId::Move }, .. })).expect("Move in Operation Tool Set");
    assert_eq!(paint_move.label.as_ref(), "Move");
    let op_tile = s.state.resolve_slot(ToolSlotId::Operation);
    assert!(op_tile.2.contains("Move · Operation"), "Operation tile keeps group name: {}", op_tile.2);

    invoke(&mut s, CommandId::NewVectorLayer);
    invoke(&mut s, CommandId::Move);
    let vector_move = s.state.tool_set.subtools.iter().find(|i| i.action == UiAction::Invoke { command: CommandId::Move }
        || matches!(i.action, UiAction::ChooseToolVariant { variant: ToolVariant::Command { command: CommandId::Move }, .. })).expect("Object in Operation Tool Set");
    assert_eq!(vector_move.label.as_ref(), "Object");
    let op_tile = s.state.resolve_slot(ToolSlotId::Operation);
    assert!(op_tile.2.contains("Object · Operation"), "Operation tile keeps group name on vector layer: {}", op_tile.2);

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Ellipse, paint: FigurePaint::Outline } } }).unwrap();
    let figure_size = s.state.tool_settings.iter().find(|setting| setting.id == "size").expect("Figure width setting");
    assert_eq!(figure_size.label.as_ref(), "Outline width");
    assert_eq!(figure_size.numeric, NumericControl::outline_width());
}

#[test]
fn pen_drawer_on_paint_layer_ends_with_new_vector_layer_and_numbers_from_vector_1() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::Pen);
    let last = s.state.tool_set.subtools.last().expect("Pen tool set has items");
    assert_eq!(last.action, UiAction::Invoke { command: CommandId::NewVectorLayer });
    assert_eq!(last.label.as_ref(), "New vector layer");

    let tile = s.state.workspace.layout.panel(Panel::Toolbar).unwrap().tiles().iter()
        .find(|t| t.control.has_drawer()).unwrap().id;
    s.state.customization.drawer = Some(ContentDrawer {
        picker: None,
        layer_properties: None,
        anchor: DrawerAnchor::Tile { panel: Panel::Toolbar, tile },
        columns: vec![vec![Panel::Brushes]],
        tool_set: None,
        sets_column: false,
        dismissal: DrawerDismissal::OutsideContact,
        tabs: None,
        compact: false,
        quick_menu: None,
        opener: None,
    });
    invoke(&mut s, CommandId::NewVectorLayer);
    assert!(s.state.customization.drawer.is_none(), "New vector layer from Pen drawer closes the tool drawer");
    let first_name = s.state.layer_tools.editing_layer.as_ref().expect("editing vector layer").label.clone();
    assert_eq!(first_name, "Vector 1");
    assert!(!s.state.tool_set.subtools.iter().any(|i| i.action == UiAction::Invoke { command: CommandId::NewVectorLayer }));

    invoke(&mut s, CommandId::NewVectorLayer);
    let second_name = s.state.layer_tools.editing_layer.as_ref().expect("second vector layer").label.clone();
    assert_eq!(second_name, "Vector 2");
}

#[test]
fn erase_to_intersection_follows_pen_tip_even_with_a_180px_eraser() {
    use layer_core::authored::vector::{Anchor, ItemId, Record, VectorObject};
    let (mut s, handle) = vector_session();
    let horizontal = make_stroke_path(1, &[Anchor::corner([200., 300.]), Anchor::corner([500., 300.])], 8.);
    let vertical = make_stroke_path(2, &[Anchor::corner([350., 180.]), Anchor::corner([350., 420.])], 8.);
    let object = VectorObject::from_records(vec![Record::Path(horizontal), Record::Path(vertical)]);
    let edit = s.engine.document().vector_object_edit(handle, object).unwrap();
    s.engine.apply_edit(edit).unwrap();
    s.refresh_document();

    invoke(&mut s, CommandId::Eraser);
    s.dispatch(UiAction::SetBrushSize { value: 180. }).unwrap();
    invoke(&mut s, CommandId::EraseToIntersection);
    assert!(s.state.tool_settings.iter().all(|setting| setting.id != "size"));
    let hover = surface_at(&s, [350., 265.]);
    let mut cursor_event = event(&s, 5, PenPhase::Hover, 0.);
    cursor_event.surface_position = hover;
    s.cursor_input(Some(cursor_event));
    assert!(s.canvas_cursor().is_some_and(|cursor| cursor.segments.iter().all(|seg| seg.marker != 0.)));

    let swipe_from = surface_at(&s, [335., 265.]);
    let swipe_to = surface_at(&s, [365., 265.]);
    press(&mut s, 10, &[swipe_from, swipe_to]);

    let after = s.engine.document().scene().vector_layer(handle).unwrap();
    let h_path = after.paths().find(|(_, p)| p.id == ItemId(1)).expect("horizontal path intact").1;
    let v_path = after.paths().find(|(_, p)| p.id == ItemId(2)).expect("bottom vertical branch survives").1;
    let h_sub = &h_path.geometry.subpaths()[0];
    let v_sub = &v_path.geometry.subpaths()[0];
    assert!((h_sub.anchor(0).point()[0] - 200.).abs() < 2. && (h_sub.anchor(h_sub.len() - 1).point()[0] - 500.).abs() < 2.);
    let v_ys = [v_sub.anchor(0).point()[1], v_sub.anchor(v_sub.len() - 1).point()[1]];
    assert!((v_ys[0].min(v_ys[1]) - 300.).abs() < 2. && (v_ys[0].max(v_ys[1]) - 420.).abs() < 2., "only top overshoot removed: {v_ys:?}");
}

#[test]
fn phone_drawer_stays_open_on_vector_eraser_mode_and_brush_choice() {
    let mut s = session(Platform::Gtk);
    s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    s.set_viewport([412., 891.], [412, 891]).unwrap();
    invoke(&mut s, CommandId::NewVectorLayer);

    let eraser_tile = s.state.effective_phone_grid().tiles.iter()
        .find(|t| t.kind == crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Eraser })).unwrap().id;
    s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: eraser_tile } }).unwrap();
    s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: eraser_tile } }).unwrap();
    assert!(s.state.customization.drawer.is_some(), "second tap opens phone eraser drawer");

    s.dispatch(UiAction::Invoke { command: CommandId::EraseToIntersection }).unwrap();
    assert!(s.state.customization.drawer.is_some(), "picking eraser mode leaves phone drawer open");

    let brush_tile = s.state.effective_phone_grid().tiles.iter()
        .find(|t| t.kind == crate::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush })).unwrap().id;
    s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: brush_tile } }).unwrap();
    if s.state.customization.drawer.is_none() {
        s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: brush_tile } }).unwrap();
    }
    assert!(s.state.customization.drawer.is_some());
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Monoline as u32 }).unwrap();
    assert!(s.state.customization.drawer.is_some(), "picking a brush leaves phone drawer open");
}

fn scaled_vector_session(scale: u32, zoom: f32) -> (Box<UiSession<Recorder>>, OccurrenceHandle) {
    let (mut s, layer) = point_edit_session(Platform::Ios);
    s.state.settings.finger_drawing = FingerDrawing::Auto;
    s.state.settings.pen_seen = true;
    s.set_viewport([800.0, 600.0], [800 * scale, 600 * scale]).unwrap();
    s.state.camera.zoom = zoom * scale as f32;
    s.apply_camera();
    (Box::new(s), layer)
}

fn send_vector_pen(s: &mut UiSession<Recorder>, tool: layer_engine::ToolKind, phase: PenPhase, at: Point, seq: u64, t_ns: u64) {
    let mut e = event(s, seq, phase, if phase == PenPhase::Up { 0.0 } else { 0.5 });
    e.tool = tool;
    e.surface_position = at;
    e.timestamp_ns = t_ns;
    s.pen(e);
    s.frame(t_ns, t_ns).unwrap();
}

fn send_vector_contact(s: &mut UiSession<Recorder>, kind: PointerKind, tool: layer_engine::ToolKind, [down_at, up_at]: [Point; 2], seq: u64, [d_ns, u_ns]: [u64; 2]) -> bool {
    let down = s.input(test_support::pointer_input(1, ContactPhase::Down, kind, PointerButton::Primary, [down_at.x, down_at.y], d_ns)).unwrap();
    if down.paint {
        send_vector_pen(s, tool, PenPhase::Down, down_at, seq, d_ns);
        if down_at != up_at {
            send_vector_pen(s, tool, PenPhase::Move, up_at, seq + 1, (d_ns + u_ns) / 2);
        }
        send_vector_pen(s, tool, PenPhase::Up, up_at, seq + 2, u_ns);
    }
    s.input(test_support::pointer_input(1, ContactPhase::Up, kind, PointerButton::Primary, [up_at.x, up_at.y], u_ns)).unwrap();
    down.paint
}

#[test]
fn vector_picking_and_double_tap_use_logical_screen_points_and_completed_taps() {
    use layer_core::authored::vector::ItemId;
    use layer_engine::ToolKind;

    let ms = 1_000_000u64;
    for scale in [1u32, 2, 3] {
        for zoom in [0.5_f32, 1.0, 2.0] {
            let stroke_half_pt = 2.0 * zoom;
            let (mut s, layer) = scaled_vector_session(scale, zoom);
            invoke(&mut s, CommandId::EditPoints);
            let anchor0 = s.engine.document().scene().vector_layer(layer).unwrap()
                .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).point();
            let base = surface_at(&s, anchor0);
            let at_pt = |dx_pt: f32, dy_pt: f32| Point { x: base.x + dx_pt * scale as f32, y: base.y + dy_pt * scale as f32 };

            assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [at_pt(-10.0, 0.0); 2], 10, [100 * ms, 180 * ms]),
                "scale={scale} zoom={zoom}: finger 10 pt from anchor must admit and pick");
            assert!(s.vector_point_anchor_kinds().is_some(), "scale={scale} zoom={zoom}: finger 10 pt selects anchor");
            assert!(!send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [at_pt(-(22.5 + stroke_half_pt), 0.0); 2], 20, [900 * ms, 950 * ms]),
                "scale={scale} zoom={zoom}: finger outside 22 pt does not admit");

            let (mut s, _) = scaled_vector_session(scale, zoom);
            invoke(&mut s, CommandId::EditPoints);
            send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, at_pt(-22.5, 0.0), 10, 100 * ms);
            send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Up, at_pt(-22.5, 0.0), 11, 150 * ms);
            assert!(s.vector_point_anchor_kinds().is_none(), "scale={scale} zoom={zoom}: finger 22.5 pt misses anchor");

            let (mut s, layer) = scaled_vector_session(scale, zoom);
            invoke(&mut s, CommandId::EditPoints);
            let anchor_kind = |s: &UiSession<Recorder>, l: OccurrenceHandle| s.engine.document().scene().vector_layer(l).unwrap()
                .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).kind;
            let before_kind = anchor_kind(&s, layer);
            assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 10, [100 * ms, 250 * ms]));
            let d2_pos = at_pt(-10.0, 0.0);
            let down2 = s.input(test_support::pointer_input(2, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [d2_pos.x, d2_pos.y], 550 * ms)).unwrap();
            assert!(down2.paint, "scale={scale} zoom={zoom}: second finger tap 10 pt away admits");
            send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, d2_pos, 15, 550 * ms);
            let switched_kind = anchor_kind(&s, layer);
            assert_ne!(switched_kind, before_kind, "scale={scale} zoom={zoom}: finger double tap 10 pt away at 300 ms switches anchor kind at Down2");
            send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Move, at_pt(-40.0, 0.0), 16, 620 * ms);
            send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Up, at_pt(-40.0, 0.0), 17, 700 * ms);
            s.input(test_support::pointer_input(2, ContactPhase::Up, PointerKind::Touch, PointerButton::Primary, [at_pt(-40.0, 0.0).x, at_pt(-40.0, 0.0).y], 700 * ms)).unwrap();
            let after_tail = s.engine.document().scene().vector_layer(layer).unwrap()
                .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0);
            assert_eq!(after_tail.kind, switched_kind);
            assert!((after_tail.point()[0] - anchor0[0]).abs() < 1e-3, "scale={scale} zoom={zoom}: motion after matched Down2 is drained");
            assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [d2_pos; 2], 20, [750 * ms, 800 * ms]));
            assert_eq!(anchor_kind(&s, layer), switched_kind, "scale={scale} zoom={zoom}: third tap does not re-trigger consumed pair");

            let (mut s, layer) = scaled_vector_session(scale, zoom);
            invoke(&mut s, CommandId::EditPoints);
            assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 10, [100 * ms, 120 * ms]));
            assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [at_pt(-10.0, 0.0), at_pt(-40.0, 0.0)], 20, [500 * ms, 560 * ms]));
            let moved_anchor = s.engine.document().scene().vector_layer(layer).unwrap()
                .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0);
            assert_eq!(moved_anchor.kind, before_kind, "drag outside double-tap pair must not switch anchor kind");
            assert!((moved_anchor.point()[0] - anchor0[0]).abs() > 5.0, "drag outside pair moves anchor");

            for (kind, tool) in [(PointerKind::Mouse, ToolKind::Mouse), (PointerKind::Pen, ToolKind::Pen)] {
                let (mut s, _) = scaled_vector_session(scale, zoom);
                invoke(&mut s, CommandId::EditPoints);
                send_vector_contact(&mut s, kind, tool, [at_pt(-6.5, 0.0); 2], 10, [100 * ms, 120 * ms]);
                assert!(s.vector_point_anchor_kinds().is_none(), "{kind:?} scale={scale} zoom={zoom}: 6.5 pt misses");
                send_vector_contact(&mut s, kind, tool, [at_pt(-5.5, 0.0); 2], 20, [500 * ms, 520 * ms]);
                assert!(s.vector_point_anchor_kinds().is_some(), "{kind:?} scale={scale} zoom={zoom}: 5.5 pt picks");
            }

            let (mut s, layer) = scaled_vector_session(scale, zoom);
            invoke(&mut s, CommandId::Move);
            s.select_vector_items(layer, std::collections::BTreeSet::new()).unwrap();
            s.refresh_document();
            let on_path = surface_at(&s, [300.0, 225.0]);
            let move_pt = |dx_pt: f32, dy_pt: f32| Point { x: on_path.x + dx_pt * scale as f32, y: on_path.y + dy_pt * scale as f32 };
            assert!(!send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [move_pt(0.0, -(12.5 + stroke_half_pt)); 2], 5, [50 * ms, 80 * ms]),
                "scale={scale} zoom={zoom}: Move finger outside 12 pt does not admit");
            assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [move_pt(0.0, -10.0); 2], 10, [100 * ms, 150 * ms]),
                "scale={scale} zoom={zoom}: Move finger 10 pt from path admits");
            assert!(s.selected_vector_items().is_some());
            let d2 = move_pt(0.0, -10.0);
            let down2 = s.input(test_support::pointer_input(2, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [d2.x, d2.y], 450 * ms)).unwrap();
            assert!(down2.paint);
            send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, d2, 20, 450 * ms);
            assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints, "scale={scale} zoom={zoom}: Move finger double tap at 10 pt & 300 ms opens Edit Points at Down2");
            send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Move, move_pt(30.0, -10.0), 21, 520 * ms);
            send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Up, move_pt(30.0, -10.0), 22, 600 * ms);
            s.input(test_support::pointer_input(2, ContactPhase::Up, PointerKind::Touch, PointerButton::Primary, [move_pt(30.0, -10.0).x, move_pt(30.0, -10.0).y], 600 * ms)).unwrap();
            assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints);
        }
    }
}

#[test]
fn vector_double_tap_respects_source_intervals_devices_layers_and_cancel() {
    use layer_core::authored::vector::ItemId;
    use layer_engine::ToolKind;

    let ms = 1_000_000u64;
    for (gap_ms, expect_switch) in [(39, false), (40, true), (300, true), (301, false)] {
        let (mut s, layer) = scaled_vector_session(2, 1.0);
        invoke(&mut s, CommandId::EditPoints);
        let anchor0 = *s.engine.document().scene().vector_layer(layer).unwrap()
            .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0);
        let base = surface_at(&s, anchor0.point());
        send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 10, [100 * ms, 200 * ms]);
        send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 20, [(200 + gap_ms) * ms, (200 + gap_ms + 50) * ms]);
        let after = s.engine.document().scene().vector_layer(layer).unwrap()
            .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).kind;
        assert_eq!(after != anchor0.kind, expect_switch, "finger Up1-to-Down2 {gap_ms} ms");
    }

    for (shell_ms, gap_ms, expect_switch) in [(None, 350, true), (None, 351, false), (Some(600), 550, true), (Some(600), 601, false)] {
        let (mut s, layer) = scaled_vector_session(2, 1.0);
        if let Some(interval) = shell_ms { s.set_mouse_double_click_ns(interval * ms); }
        invoke(&mut s, CommandId::EditPoints);
        let anchor0 = *s.engine.document().scene().vector_layer(layer).unwrap()
            .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0);
        let base = surface_at(&s, anchor0.point());
        send_vector_contact(&mut s, PointerKind::Mouse, ToolKind::Mouse, [base; 2], 10, [100 * ms, 200 * ms]);
        send_vector_contact(&mut s, PointerKind::Mouse, ToolKind::Mouse, [base; 2], 20, [(200 + gap_ms - 50) * ms, (200 + gap_ms) * ms]);
        let after = s.engine.document().scene().vector_layer(layer).unwrap()
            .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).kind;
        assert_eq!(after != anchor0.kind, expect_switch, "mouse shell={shell_ms:?} gap={gap_ms} ms");
    }

    let (mut s, layer) = scaled_vector_session(2, 1.0);
    invoke(&mut s, CommandId::EditPoints);
    let anchor0 = *s.engine.document().scene().vector_layer(layer).unwrap()
        .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0);
    let base = surface_at(&s, anchor0.point());
    send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 10, [100 * ms, 150 * ms]);
    send_vector_contact(&mut s, PointerKind::Mouse, ToolKind::Mouse, [base; 2], 20, [200 * ms, 250 * ms]);
    let after = s.engine.document().scene().vector_layer(layer).unwrap()
        .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).kind;
    assert_eq!(after, anchor0.kind, "mixed Finger then Mouse does not double-tap");

    let (mut s, layer) = scaled_vector_session(2, 1.0);
    invoke(&mut s, CommandId::EditPoints);
    let anchor0 = *s.engine.document().scene().vector_layer(layer).unwrap()
        .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0);
    let base = surface_at(&s, anchor0.point());
    send_vector_contact(&mut s, PointerKind::Mouse, ToolKind::Mouse, [base; 2], 10, [100 * ms, 150 * ms]);
    send_vector_pen(&mut s, ToolKind::Mouse, PenPhase::Down, base, 20, 200 * ms);
    send_vector_pen(&mut s, ToolKind::Mouse, PenPhase::Cancel, base, 21, 210 * ms);
    send_vector_contact(&mut s, PointerKind::Mouse, ToolKind::Mouse, [base; 2], 30, [250 * ms, 280 * ms]);
    let after = s.engine.document().scene().vector_layer(layer).unwrap()
        .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).kind;
    assert_eq!(after, anchor0.kind, "EditPoints cancel clears pending double-tap candidate");

    let (mut s, layer) = scaled_vector_session(2, 1.0);
    s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut s, CommandId::EditPoints);
    let anchor0 = *s.engine.document().scene().vector_layer(layer).unwrap()
        .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0);
    let base = surface_at(&s, anchor0.point());
    let undo_before = s.engine.undo_len();
    send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 10, [100 * ms, 150 * ms]);
    let down2 = s.input(test_support::pointer_input(2, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [base.x, base.y], 230 * ms)).unwrap();
    assert!(down2.paint);
    send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, base, 20, 230 * ms);
    assert_ne!(s.engine.document().scene().vector_layer(layer).unwrap().paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).kind, anchor0.kind);
    let _ = s.input(test_support::pointer_input(3, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [base.x + 80.0, base.y], 260 * ms)).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).kind, anchor0.kind, "provisional finger withdrawal restores anchor kind");
    assert_eq!(s.engine.undo_len(), undo_before, "provisional withdrawal leaves zero undo steps");

    let (mut s, layer) = scaled_vector_session(2, 1.0);
    s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut s, CommandId::EditPoints);
    let anchor0 = *s.engine.document().scene().vector_layer(layer).unwrap()
        .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0);
    let base = surface_at(&s, anchor0.point());
    let undo_before = s.engine.undo_len();
    send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 10, [100 * ms, 150 * ms]);
    send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 20, [230 * ms, 280 * ms]);
    assert_eq!(s.engine.undo_len(), undo_before + 1, "completed finger anchor switch records exactly one undo step");

    let (mut s, layer) = scaled_vector_session(2, 1.0);
    invoke(&mut s, CommandId::EditPoints);
    let anchor0 = *s.engine.document().scene().vector_layer(layer).unwrap()
        .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0);
    let base = surface_at(&s, anchor0.point());
    send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 10, [100 * ms, 150 * ms]);
    let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    s.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
    let other = s.engine.document().working.occurrence.unwrap();
    let edit = s.engine.document().vector_object_edit(other, object).unwrap();
    s.layer_edit(edit).unwrap();
    s.select_vector_items(other, [ItemId(1)].into()).unwrap();
    invoke(&mut s, CommandId::EditPoints);
    send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 20, [200 * ms, 250 * ms]);
    let after_other = s.engine.document().scene().vector_layer(other).unwrap()
        .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).kind;
    assert_eq!(after_other, anchor0.kind, "EditPoints taps on different layers are separate");

    let (mut s, _) = scaled_vector_session(2, 1.0);
    s.state.settings.finger_drawing = FingerDrawing::On;
    invoke(&mut s, CommandId::Move);
    let p = surface_at(&s, [190.625, 243.75]);
    send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [p; 2], 10, [100 * ms, 120 * ms]);
    let down2 = s.input(test_support::pointer_input(2, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [p.x, p.y], 200 * ms)).unwrap();
    assert!(down2.paint);
    send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, p, 20, 200 * ms);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints);
    let _ = s.input(test_support::pointer_input(3, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [p.x + 80.0, p.y], 230 * ms)).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move, "provisional Move->EditPoints withdraws on second finger");
    send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [p; 2], 30, [280 * ms, 300 * ms]);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move, "Move cancel clears pending double-tap candidate");
}

#[test]
fn vector_pick_reach_stays_separate_from_drag_hover_close_and_eraser_thresholds() {
    use layer_core::authored::vector::{AnchorKind, ItemId};
    use layer_engine::ToolKind;

    let ms = 1_000_000u64;
    let (mut s, _) = scaled_vector_session(2, 1.0);
    invoke(&mut s, CommandId::Move);
    let on_path = surface_at(&s, [190.625, 243.75]);
    let nudge_small = Point { x: on_path.x + 3.0, y: on_path.y };
    send_vector_contact(&mut s, PointerKind::Mouse, ToolKind::Mouse, [on_path, nudge_small], 10, [100 * ms, 120 * ms]);
    send_vector_contact(&mut s, PointerKind::Mouse, ToolKind::Mouse, [nudge_small; 2], 20, [160 * ms, 180 * ms]);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move, "a committed small move (< 3 pt) must disqualify tap and prevent double-tap");

    let (mut s, layer) = scaled_vector_session(3, 1.0);
    invoke(&mut s, CommandId::Move);
    s.select_vector_items(layer, std::collections::BTreeSet::new()).unwrap();
    let on_path = surface_at(&s, [190.625, 243.75]);
    for (dy_pt, expect_hover) in [(-5.0, true), (-9.0, false)] {
        let mut hover = event(&s, 5, PenPhase::Hover, 0.0);
        hover.tool = ToolKind::Mouse;
        hover.surface_position = Point { x: on_path.x, y: on_path.y + dy_pt * 3.0 };
        s.cursor_input(Some(hover));
        let mut segs = Vec::new();
        s.append_hovered_vector_path(layer, &mut segs);
        assert_eq!(!segs.is_empty(), expect_hover, "3x mouse hover at {dy_pt} pt");
    }

    let (mut s, layer) = scaled_vector_session(3, 1.0);
    invoke(&mut s, CommandId::EditPoints);
    let anchor0 = s.engine.document().scene().vector_layer(layer).unwrap()
        .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).point();
    let base = surface_at(&s, anchor0);
    let small_drag_end = Point { x: base.x + 4.0 * 3.0, y: base.y };
    assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base, small_drag_end], 10, [100 * ms, 160 * ms]));
    let moved_pt = s.engine.document().scene().vector_layer(layer).unwrap()
        .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).point();
    assert!((moved_pt[0] - anchor0[0] - 4.0).abs() < 0.5, "3x finger 4 pt drag moves anchor using 3 pt threshold, not 6 pt half-reach");

    let (mut s, _) = scaled_vector_session(3, 1.0);
    s.object_tool(LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline }).unwrap();
    let p0 = surface_at(&s, [200.0, 200.0]);
    let p1 = surface_at(&s, [350.0, 200.0]);
    let p1_handle = Point { x: p1.x + 4.0 * 3.0, y: p1.y };
    let close_finger = Point { x: p0.x + 10.0 * 3.0, y: p0.y };
    send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, p0, 1, 10 * ms);
    send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Up, p0, 2, 20 * ms);
    send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, p1, 3, 50 * ms);
    send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Move, p1_handle, 4, 55 * ms);
    send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Up, p1_handle, 5, 60 * ms);
    let mut hover = event(&s, 6, PenPhase::Hover, 0.0);
    hover.tool = ToolKind::Mouse;
    hover.surface_position = Point { x: p0.x + 5.0 * 3.0, y: p0.y };
    s.cursor_input(Some(hover));
    let mut segs = Vec::new();
    s.append_vector_path_overlay(&mut segs);
    assert!(segs.iter().filter(|seg| seg.marker == 1.0).count() >= 12, "3x close preview ring appears at 5 logical pt for mouse");
    send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, close_finger, 7, 100 * ms);
    send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Up, close_finger, 8, 120 * ms);
    let path_layer = s.engine.document().working.occurrence.unwrap();
    let closed_path = s.engine.document().scene().vector_layer(path_layer).unwrap().paths().next().unwrap().1;
    assert!(closed_path.geometry.subpaths()[0].closed, "3x finger 10 logical pt closes path");
    assert_eq!(closed_path.geometry.subpaths()[0].anchor(1).kind, AnchorKind::SYMMETRIC, "3x finger 4 pt handle drag pulls symmetric handles using 3 pt threshold");

    let (mut s, layer) = scaled_vector_session(3, 1.0);
    put_paths(&mut s, layer, vec![
        straight(1, &[[200., 300.], [500., 300.]], false),
        straight(2, &[[350., 220.], [350., 420.]], false),
    ]);
    s.state.settings.vector_eraser = VectorEraser::ToIntersection;
    invoke(&mut s, CommandId::Eraser);
    let top_branch = surface_at(&s, [350., 250.]);
    let far_from_branch = Point { x: top_branch.x + 5.0 * 3.0, y: top_branch.y };
    send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, far_from_branch, 10, 100 * ms);
    send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Move, Point { x: far_from_branch.x, y: far_from_branch.y + 10.0 }, 11, 110 * ms);
    send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Up, Point { x: far_from_branch.x, y: far_from_branch.y + 10.0 }, 12, 120 * ms);
    let untouched = s.engine.document().scene().vector_layer(layer).unwrap().paths().find(|(_, p)| p.id == ItemId(2)).unwrap().1;
    let min_y = untouched.geometry.subpaths()[0].anchors().map(|a| a.point()[1]).fold(f64::INFINITY, f64::min);
    assert!((min_y - 220.0).abs() < 1.0, "3x ToIntersection eraser stays isolated from 12 pt finger pick (5 pt miss leaves branch intact)");
}

#[test]
fn mouse_vector_stale_seed_does_not_suppress_scale_handle_and_inclusive_reach_matches_6pt() {
    use layer_core::authored::vector::{AnchorKind, ItemId};
    let ms = 1_000_000u64;

    let (mut s, layer) = scaled_vector_session(1, 1.0);
    put_paths(&mut s, layer, vec![straight(1, &[[200., 200.], [400., 400.]], false)]);
    invoke(&mut s, CommandId::Move);
    let mid = surface_at(&s, [300., 300.]);
    let corner = surface_at(&s, [200., 200.]);
    assert!(send_vector_contact(&mut s, PointerKind::Mouse, ToolKind::Mouse, [mid; 2], 10, [100 * ms, 120 * ms]));
    let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let drag_to = Point { x: corner.x + 2.0, y: corner.y };
    assert!(send_vector_contact(&mut s, PointerKind::Mouse, ToolKind::Mouse, [corner, drag_to], 20, [600 * ms, 640 * ms]));
    assert_ne!(
        s.engine.document().scene().vector_layer(layer).unwrap(),
        &before,
        "stale mouse seed past timeout must not suppress 2 pt overlapping scale handle drag"
    );

    let (mut s, layer) = scaled_vector_session(1, 1.0);
    put_paths(&mut s, layer, vec![straight(1, &[[200., 200.], [400., 200.]], false)]);
    s.select_vector_items(layer, [ItemId(1)].into()).unwrap();
    invoke(&mut s, CommandId::EditPoints);
    let anchor = surface_at(&s, [200., 200.]);
    let kind_before = s.engine.document().scene().vector_layer(layer).unwrap()
        .paths().next().unwrap().1.geometry.subpaths()[0].anchor(0).kind;
    let left3 = Point { x: anchor.x - 3.0, y: anchor.y };
    let right3 = Point { x: anchor.x + 3.0, y: anchor.y };
    assert!(send_vector_contact(&mut s, PointerKind::Mouse, ToolKind::Mouse, [left3; 2], 10, [100 * ms, 120 * ms]));
    assert!(send_vector_contact(&mut s, PointerKind::Mouse, ToolKind::Mouse, [right3; 2], 20, [200 * ms, 220 * ms]));
    let kind_after = s.engine.document().scene().vector_layer(layer).unwrap()
        .paths().next().unwrap().1.geometry.subpaths()[0].anchor(0).kind;
    assert_ne!(kind_after, kind_before, "mouse clicks at +/-3 pt (exact 6 pt inclusive reach) must switch anchor kind");
    assert!(matches!(kind_after, AnchorKind::CORNER | AnchorKind::SMOOTH));
}

#[test]
fn finger_off_mode_vector_edits_commit_on_up_and_restore_on_cancel() {
    use layer_core::authored::vector::ItemId;
    use layer_engine::ToolKind;

    let ms = 1_000_000u64;
    for (mode, pen_seen, effective) in [(FingerDrawing::Auto, true, FingerDrawing::Object), (FingerDrawing::Off, false, FingerDrawing::Off)] {
        let (mut s, layer) = scaled_vector_session(2, 1.0);
        s.set_device_class(DeviceClass::Tablet);
        s.state.settings.finger_drawing = mode;
        s.state.settings.pen_seen = pen_seen;
        assert_eq!(s.finger_mode(), effective);
        put_paths(&mut s, layer, vec![
            straight(1, &[[100., 300.], [300., 300.], [300., 500.]], false),
            straight(2, &[[500., 300.], [700., 300.]], false),
        ]);
        s.select_vector_items(layer, [ItemId(1)].into()).unwrap();
        invoke(&mut s, CommandId::EditPoints);

        let anchor0 = s.engine.document().scene().vector_layer(layer).unwrap()
            .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).point();
        let kind_of = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap()
            .paths().find(|(_, p)| p.id == ItemId(1)).unwrap().1.geometry.subpaths()[0].anchor(0).kind;
        let base = surface_at(&s, anchor0);
        let kind_before = kind_of(&s);
        let undo_before = s.engine.undo_len();
        let checkpoint_before = s.engine.checkpoint();

        if effective == FingerDrawing::Off {
            assert!(!send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 10, [100 * ms, 150 * ms]));
            assert_eq!((kind_of(&s), s.engine.undo_len(), s.engine.checkpoint()), (kind_before, undo_before, checkpoint_before));
            invoke(&mut s, CommandId::Move);
            let on_path2 = surface_at(&s, [600., 300.]);
            assert!(!send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [on_path2; 2], 20, [300 * ms, 350 * ms]));
            assert_eq!(s.selected_vector_items().map(|sel| (*sel.items).clone()), Some([ItemId(1)].into()));
            assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
            invoke(&mut s, CommandId::AddLayer);
            invoke(&mut s, CommandId::Pen);
            let freehand = s.input(test_support::pointer_input(11, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [400., 400.], 500 * ms)).unwrap();
            assert!(!freehand.paint);
            continue;
        }

        assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 10, [100 * ms, 150 * ms]));
        assert!(s.vector_point_anchor_kinds().is_some());
        let down2 = s.input(test_support::pointer_input(2, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [base.x, base.y], 230 * ms)).unwrap();
        assert!(down2.paint, "{mode:?}: Off-mode EditPoints double-tap Down must admit on anchor");
        send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, base, 20, 230 * ms);
        assert_ne!(kind_of(&s), kind_before, "{mode:?}: Down2 must show immediate anchor kind switch feedback");
        assert_eq!(s.engine.undo_len(), undo_before, "{mode:?}: Off-mode anchor switch must stay provisional before Up");
        assert!(!s.command(CommandId::ReversePath).enabled && !s.command(CommandId::Undo).enabled);
        let cancel = s.input(test_support::pointer_input(2, ContactPhase::Cancel, PointerKind::Touch, PointerButton::Primary, [base.x, base.y], 260 * ms)).unwrap();
        assert!(cancel.cancel_paint && cancel.paint_cancelled);
        assert_eq!(kind_of(&s), kind_before, "{mode:?}: Cancel must restore anchor kind");
        assert_eq!(s.engine.undo_len(), undo_before, "{mode:?}: Cancel must leave zero history entries");
        assert_eq!(s.engine.checkpoint(), checkpoint_before);

        assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 30, [400 * ms, 440 * ms]));
        assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [base; 2], 40, [520 * ms, 560 * ms]));
        assert_ne!(kind_of(&s), kind_before, "{mode:?}: real Up must commit anchor kind switch");
        assert_eq!(s.engine.undo_len(), undo_before + 1, "{mode:?}: real Up must record one undo step");

        let on_path2 = surface_at(&s, [600., 300.]);
        let pts_before = s.vector_point_anchor_kinds();
        assert!(pts_before.is_some());
        let down_p2 = s.input(test_support::pointer_input(5, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [on_path2.x, on_path2.y], 900 * ms)).unwrap();
        assert!(down_p2.paint);
        send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, on_path2, 50, 900 * ms);
        assert_eq!(s.selected_vector_items().map(|sel| (*sel.items).clone()), Some([ItemId(2)].into()));
        let cancel_p2 = s.input(test_support::pointer_input(5, ContactPhase::Cancel, PointerKind::Touch, PointerButton::Primary, [on_path2.x, on_path2.y], 930 * ms)).unwrap();
        assert!(cancel_p2.cancel_paint && cancel_p2.paint_cancelled);
        assert_eq!(s.selected_vector_items().map(|sel| (*sel.items).clone()), Some([ItemId(1)].into()),
            "{mode:?}: EditPoints Cancel must restore selected vector items");
        assert_eq!(s.vector_point_anchor_kinds(), pts_before, "{mode:?}: EditPoints Cancel must restore selected points");

        invoke(&mut s, CommandId::Move);
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
        let down_sel = s.input(test_support::pointer_input(6, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [on_path2.x, on_path2.y], 1300 * ms)).unwrap();
        assert!(down_sel.paint);
        send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, on_path2, 60, 1300 * ms);
        assert_eq!(s.selected_vector_items().map(|sel| (*sel.items).clone()), Some([ItemId(2)].into()),
            "{mode:?}: Move Down must show selection feedback");
        let cancel_sel = s.input(test_support::pointer_input(6, ContactPhase::Cancel, PointerKind::Touch, PointerButton::Primary, [on_path2.x, on_path2.y], 1330 * ms)).unwrap();
        assert!(cancel_sel.cancel_paint && cancel_sel.paint_cancelled);
        assert_eq!(s.selected_vector_items().map(|sel| (*sel.items).clone()), Some([ItemId(1)].into()),
            "{mode:?}: Move Cancel must restore previous selection");

        let on_path1 = surface_at(&s, [150., 300.]);
        assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [on_path1; 2], 70, [1700 * ms, 1740 * ms]));
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
        let down_edit = s.input(test_support::pointer_input(8, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [on_path1.x, on_path1.y], 1820 * ms)).unwrap();
        assert!(down_edit.paint);
        send_vector_pen(&mut s, ToolKind::Finger, PenPhase::Down, on_path1, 80, 1820 * ms);
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints, "{mode:?}: Move double-tap Down must show EditPoints feedback");
        let cancel_edit = s.input(test_support::pointer_input(8, ContactPhase::Cancel, PointerKind::Touch, PointerButton::Primary, [on_path1.x, on_path1.y], 1850 * ms)).unwrap();
        assert!(cancel_edit.cancel_paint && cancel_edit.paint_cancelled);
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move, "{mode:?}: Move double-tap Cancel must restore Move tool");

        assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [on_path1; 2], 90, [2200 * ms, 2240 * ms]));
        assert!(send_vector_contact(&mut s, PointerKind::Touch, ToolKind::Finger, [on_path1; 2], 100, [2320 * ms, 2360 * ms]));
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints, "{mode:?}: Move double-tap real Up must enter EditPoints");

        invoke(&mut s, CommandId::AddLayer);
        invoke(&mut s, CommandId::Pen);
        let freehand = s.input(test_support::pointer_input(11, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [400., 400.], 2800 * ms)).unwrap();
        assert!(!freehand.paint, "{mode:?}: Off mode must never enable freehand finger painting");
    }
}

#[test]
fn vector_layer_with_outer_transform_supports_pick_handles_edit_points_align_paste_out_and_clear() {
    use layer_core::authored::{Affine64, vector::{Anchor, Fill, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Style, Subpath, VectorObject}};
    let (mut s, layer) = vector_session();
    let w = Affine64([2., 0., 0., 1., 40., 10.]);
    let square = PathItem::new(
        ItemId(1),
        Arc::new(PathGeometry::new(vec![Subpath::new(&[[10., 20.], [30., 20.], [30., 40.], [10., 40.]].map(Anchor::corner), true)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(layer_core::color::RgbColor::BLACK), unknown: None })])),
    );
    let anchored = VectorObject::from_records(vec![Record::Path(square)]).with_transform(w).unwrap();
    let edit = s.engine.document().vector_object_edit(layer, anchored).unwrap();
    s.layer_edit(edit).unwrap();
    invoke(&mut s, CommandId::Move);

    pen_at(&mut s, 1, PenPhase::Down, [20., 30.]);
    pen_at(&mut s, 2, PenPhase::Up, [20., 30.]);
    assert!(s.selected_vector_items().is_none());

    pen_at(&mut s, 3, PenPhase::Down, [80., 40.]);
    pen_at(&mut s, 4, PenPhase::Up, [80., 40.]);
    assert_eq!(s.selected_vector_items().map(|sel| (*sel.items).clone()), Some([ItemId(1)].into()));
    let bounds = s.selected_vector_bounds().unwrap();
    assert!((bounds[0] - 60.).abs() < 0.5 && (bounds[1] - 30.).abs() < 0.5 && (bounds[2] - 100.).abs() < 0.5 && (bounds[3] - 50.).abs() < 0.5, "{bounds:?}");

    pen_at(&mut s, 5, PenPhase::Down, [80., 40.]);
    pen_at(&mut s, 6, PenPhase::Move, [90., 45.]);
    pen_at(&mut s, 7, PenPhase::Up, [90., 45.]);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().transform(), w);
    let moved_bounds = s.selected_vector_bounds().unwrap();
    assert!((moved_bounds[0] - 70.).abs() < 0.5 && (moved_bounds[1] - 35.).abs() < 0.5, "{moved_bounds:?}");

    invoke(&mut s, CommandId::EditPoints);
    pen_at(&mut s, 8, PenPhase::Down, [70., 35.]);
    pen_at(&mut s, 9, PenPhase::Move, [90., 45.]);
    pen_at(&mut s, 10, PenPhase::Up, [90., 45.]);
    let after_pt = s.engine.document().scene().vector_layer(layer).unwrap().paths().next().unwrap().1.geometry.subpaths()[0].anchor(0).point();
    assert!((w.map(after_pt)[0] - 90.).abs() < 0.5 && (w.map(after_pt)[1] - 45.).abs() < 0.5, "{after_pt:?}");

    invoke(&mut s, CommandId::Move);
    invoke(&mut s, CommandId::AlignLeft);
    let aligned_bounds = s.selected_vector_bounds().unwrap();
    assert!(aligned_bounds[0].abs() < 0.5, "{aligned_bounds:?}");

    invoke(&mut s, CommandId::Copy);
    let copy_req = s.state.requests.iter().find_map(|r| matches!(&r.kind, HostRequestKind::Document { .. }).then_some(r.id)).unwrap();
    let capture = s.capture_clipboard(copy_req).unwrap();
    let extent = [capture.crop[2].max(1), capture.crop[3].max(1)];
    let clip = capture.finish("paths".into(), layer_core::color::source::rgba8_source(extent, |_, _| [0; 4]), vec![]).unwrap();
    s.complete_document_request(copy_req, Ok(true)).unwrap();
    let (plain_layer, add_plain) = s.engine.document().create_vector_layer_edit("Plain", VectorObject::default(), None, 0).unwrap();
    s.layer_edit(add_plain).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: occurrence_token(plain_layer), extend: false, toggle: false } }).unwrap();
    s.paste_clip(&clip, PasteMode::InPlace).unwrap();
    let pasted_vec = s.engine.document().scene().vector_layer(plain_layer).unwrap();
    assert_eq!(pasted_vec.transform(), Affine64::default());
    let pasted_bounds = pasted_vec.bounds().unwrap();
    assert!(((pasted_bounds[2] - pasted_bounds[0]) - (aligned_bounds[2] - aligned_bounds[0]) as f64).abs() < 1., "{pasted_bounds:?} vs {aligned_bounds:?}");

    s.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: occurrence_token(layer), extend: false, toggle: false } }).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Clear { id: occurrence_token(layer) } }).unwrap();
    let cleared_vec = s.engine.document().scene().vector_layer(layer).unwrap();
    assert_eq!(cleared_vec.transform(), w);
    assert_eq!(cleared_vec.record_count(), 0);
    assert_eq!(cleared_vec.next_item(), 2);

    s.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: occurrence_token(plain_layer), extend: false, toggle: false } }).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Clear { id: occurrence_token(plain_layer) } }).unwrap();
    let cleared_plain = s.engine.document().scene().vector_layer(plain_layer).unwrap();
    assert_eq!(cleared_plain, &VectorObject::default());
    assert_eq!(cleared_plain.next_item(), 1);
}

#[test]
fn pasting_slotted_vector_path_into_plain_layer_detaches_foreign_slots_and_reopens() {
    use layer_core::{authored::vector::VectorObject, package::{ImmutableBacking, codec::{OpenOutcome, PreparedPackage, open}}};
    use std::sync::atomic::AtomicBool;
    let cancel = AtomicBool::new(false);
    let bytes = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../layer-core/src/package/codec/fixtures/vector-future.capy")).unwrap();
    let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
    let artwork = match open(backing, Default::default(), &cancel).unwrap() {
        OpenOutcome::Candidate { artwork, .. } => artwork,
        other => panic!("{other:?}"),
    };
    let mut doc = layer_core::Document::from_artwork(artwork).unwrap();
    let source_layer = *doc.scene().order().iter().find(|h| doc.scene().vector_layer(**h).is_some()).unwrap();
    let source_vec = doc.scene().vector_layer(source_layer).unwrap();
    assert!(!source_vec.slots().is_empty());
    let path_id = source_vec.paths().next().unwrap().1.id;
    doc.apply(doc.select_occurrence_edit(source_layer).unwrap()).unwrap();
    doc.working.vector_items = Some(layer_core::authored::VectorItemSelection { layer: source_layer, items: Arc::new([path_id].into()) });
    let mut s = UiSession::new(Recorder { tiled_sources: true, ..Recorder::default() }, doc, [1024, 768], Platform::Gtk).unwrap();

    invoke(&mut s, CommandId::Copy);
    let copy_req = s.state.requests.iter().find_map(|r| matches!(&r.kind, HostRequestKind::Document { .. }).then_some(r.id)).unwrap();
    let capture = s.capture_clipboard(copy_req).unwrap();
    let extent = [capture.crop[2].max(1), capture.crop[3].max(1)];
    let clip = capture.finish("slotted".into(), layer_core::color::source::rgba8_source(extent, |_, _| [0; 4]), vec![]).unwrap();
    s.complete_document_request(copy_req, Ok(true)).unwrap();

    s.paste_clip(&clip, PasteMode::InPlace).unwrap();
    let same_layer_vec = s.engine.document().scene().vector_layer(source_layer).unwrap();
    assert_eq!(same_layer_vec.path_count(), 2);
    assert!(same_layer_vec.paths().all(|(_, p)| p.unknown.as_ref().is_some_and(|u| !u.is_empty())));

    let (plain_layer, add_plain) = s.engine.document().create_vector_layer_edit("Plain", VectorObject::default(), None, 0).unwrap();
    s.layer_edit(add_plain).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: occurrence_token(plain_layer), extend: false, toggle: false } }).unwrap();
    s.paste_clip(&clip, PasteMode::InPlace).unwrap();
    let plain_vec = s.engine.document().scene().vector_layer(plain_layer).unwrap();
    assert_eq!(plain_vec.slots().len(), 0);
    assert!(plain_vec.validate().is_ok());

    let mut saved = Vec::new();
    let cap = s.capture_artwork().unwrap();
    PreparedPackage::prepare(&cap, None, &cancel).unwrap().write(&mut saved, &cancel).unwrap();
    let reopen_backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(saved))).unwrap();
    match open(reopen_backing, Default::default(), &cancel).unwrap() {
        OpenOutcome::Candidate { artwork, .. } => assert_eq!(artwork.vectors.iter().count(), 2),
        other => panic!("{other:?}"),
    }
}

#[test]
fn large_flat_selection_with_own_styles_refreshes_linearly() {
    use layer_core::authored::vector::*;
    let geo = Arc::new(PathGeometry::new(vec![Subpath::new(&[[0., 0.], [10., 0.], [10., 10.]].map(Anchor::corner), true)]).unwrap());
    let paths: Vec<PathItem> = (1..=60_000u64).map(|i| {
        let style = Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
            paint: Paint::color(layer_core::color::RgbColor::BLACK),
            unknown: None,
        })]));
        PathItem::new(ItemId(i), geo.clone(), style)
    }).collect();
    let (mut s, layer) = vector_session();
    let vo = VectorObject::from_records(paths.iter().cloned().map(Record::Path).collect());
    s.layer_edit(s.engine.document().vector_object_edit(layer, vo).unwrap()).unwrap();
    invoke(&mut s, CommandId::Move);
    let all: std::collections::BTreeSet<ItemId> = (1..=60_000u64).map(ItemId).collect();

    let start = std::time::Instant::now();
    assert!(super::vector_properties::PathStyles::of(paths.iter()).is_some());
    s.select_vector_items(layer, all).unwrap();
    s.refresh_commands();
    s.update_canvas_bar(None);
    let elapsed = start.elapsed();
    assert!(elapsed < std::time::Duration::from_secs(5), "60,000 own-style paths refresh took {elapsed:?}");

    let (balloon_rec, text_rec, slots) = balloon_and_text_records(60_001, 60_002, 200., 200.);
    let mut mixed_recs = Vec::with_capacity(60_002);
    mixed_recs.push(text_rec);
    mixed_recs.push(balloon_rec);
    mixed_recs.extend(paths.into_iter().map(Record::Path));
    let mixed = VectorObject::with_slots(
        VectorObject::from_records(mixed_recs).chunks().to_vec(),
        Arc::from(slots),
    ).resolve_texts().unwrap();
    s.layer_edit(s.engine.document().vector_object_edit(layer, mixed).unwrap()).unwrap();
    let all_with_bubble: std::collections::BTreeSet<ItemId> = (1..=60_002u64).map(ItemId).collect();

    let start_mixed = std::time::Instant::now();
    s.select_vector_items(layer, all_with_bubble).unwrap();
    s.refresh_commands();
    s.update_canvas_bar(None);
    let mut segs = Vec::new();
    s.append_balloon_overlay(&mut segs);
    drag_canvas_at_once(&mut s, 100, [200., 200.], [240., 220.]);
    let elapsed_mixed = start_mixed.elapsed();
    let after = s.engine.document().scene().vector_layer(layer).unwrap();
    let after_balloon = after.item_bounds(ItemId(60_001)).unwrap();
    let after_p1 = after.item_bounds(ItemId(1)).unwrap();
    let after_t = after.text_item(ItemId(60_002)).unwrap().placement;
    assert!((after_balloon[0] - 179.).abs() < 4.0 && (after_balloon[1] - 184.).abs() < 4.0, "balloon moved: {after_balloon:?}");
    assert!((after_p1[0] - 40.).abs() < 2.0 && (after_p1[1] - 20.).abs() < 2.0, "path 1 moved: {after_p1:?}");
    assert!((after_t.0[4] - 200.).abs() < 2.0 && (after_t.0[5] - 200.).abs() < 2.0, "balloon words moved: {after_t:?}");
    assert!(elapsed_mixed < std::time::Duration::from_secs(5), "60,000 paths + worded bubble refresh and drag took {elapsed_mixed:?}");
}

#[test]
fn captured_vector_line_and_eraser_keep_down_opacity_flow_diameter_and_live_lock() {
    use layer_core::authored::vector::PaintEntry;
    let (mut s, layer) = vector_session();
    s.frame(1, 1).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 16. }).unwrap();
    s.dispatch(UiAction::SetColor { rgba: [1., 0., 0., 1.] }).unwrap();
    let op_cid = UiSession::<Recorder>::setting_contact_id(1).unwrap();
    s.dispatch(UiAction::ToolSettingContact { id: "opacity".into(), phase: ContactPhase::Down, value: Some(0.6), gesture_id: 1 }).unwrap();
    s.renderer_mut().settling = true;
    for (seq, phase, pt) in [(1, PenPhase::Down, [120., 160.]), (2, PenPhase::Move, [260., 160.]), (3, PenPhase::Up, [260., 160.])] {
        let mut e = event(&s, seq, phase, 1.);
        e.surface_position = surface_at(&s, pt);
        s.pen(e);
    }
    assert!(s.holding_input());
    s.dispatch(ControlInput::cancel(op_cid)).unwrap();
    assert!((s.state.brush.opacity - 1.0).abs() < 1e-4);
    for (seq, phase, pt) in [(4, PenPhase::Down, [120., 260.]), (5, PenPhase::Move, [260., 260.]), (6, PenPhase::Up, [260., 260.])] {
        let mut e = event(&s, seq, phase, 1.);
        e.surface_position = surface_at(&s, pt);
        s.pen(e);
    }
    s.renderer_mut().settling = false;
    for f in 2..30 { s.frame(f * 16_000_000, f * 16_000_000).unwrap(); }
    let vo = s.engine.document().scene().vector_layer(layer).unwrap();
    let space = s.engine.document().composition().color.space;
    let mut by_y: Vec<(f64, f32)> = vo.paths().map(|(_, p)| {
        let alpha = match &p.style.entries[0] {
            PaintEntry::Stroke(st) => st.paint.rgb().unwrap().linear_in(space).unwrap()[3],
            PaintEntry::Fill(f) => f.paint.rgb().unwrap().linear_in(space).unwrap()[3],
            PaintEntry::Opaque(_) => panic!("unexpected opaque paint entry"),
        };
        (vo.item_bounds(p.id).unwrap()[1], alpha)
    }).collect();
    by_y.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(by_y.len(), 2);
    assert!((by_y[0].1 - 0.6).abs() < 0.02, "first vector path must keep captured opacity 0.6: {by_y:?}");
    assert!((by_y[1].1 - 1.0).abs() < 0.02, "second vector path must use restored opacity 1.0: {by_y:?}");

    let (mut fl, fl_layer) = vector_session();
    fl.frame(1, 1).unwrap();
    let flow_cid = UiSession::<Recorder>::setting_contact_id(2).unwrap();
    fl.dispatch(UiAction::ToolSettingContact { id: "flow".into(), phase: ContactPhase::Down, value: Some(0.6), gesture_id: 2 }).unwrap();
    fl.renderer_mut().painting_unready = true;
    for (seq, phase, pt) in [(1, PenPhase::Down, [120., 160.]), (2, PenPhase::Move, [260., 160.]), (3, PenPhase::Up, [260., 160.])] {
        let mut e = event(&fl, seq, phase, 1.);
        e.surface_position = surface_at(&fl, pt);
        fl.pen(e);
    }
    assert!(fl.holding_input());
    fl.dispatch(ControlInput::cancel(flow_cid)).unwrap();
    fl.renderer_mut().painting_unready = false;
    for f in 2..30 { fl.frame(f * 16_000_000, f * 16_000_000).unwrap(); }
    assert_eq!(fl.engine.document().scene().vector_layer(fl_layer).unwrap().path_count(), 0, "flow 0.6 captured at Down stays ineligible after Cancel to 1.0");

    let (mut er, er_layer) = vector_session();
    er.frame(1, 1).unwrap();
    for (seq, phase, pt) in [(1, PenPhase::Down, [100., 200.]), (2, PenPhase::Move, [300., 200.]), (3, PenPhase::Up, [300., 200.])] {
        let mut e = event(&er, seq, phase, 1.);
        e.surface_position = surface_at(&er, pt);
        er.pen(e);
    }
    for f in 2..20 { er.frame(f * 16_000_000, f * 16_000_000).unwrap(); }
    assert_eq!(er.engine.document().scene().vector_layer(er_layer).unwrap().path_count(), 1);
    invoke(&mut er, CommandId::Eraser);
    invoke(&mut er, CommandId::EraseWholePaths);
    er.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
    let er_cid = UiSession::<Recorder>::setting_contact_id(3).unwrap();
    er.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(60.), gesture_id: 3 }).unwrap();
    er.renderer_mut().settling = true;
    for (seq, phase, pt) in [(4, PenPhase::Down, [200., 224.]), (5, PenPhase::Up, [200., 224.])] {
        let mut e = event(&er, seq, phase, 1.);
        e.surface_position = surface_at(&er, pt);
        er.pen(e);
    }
    assert!(er.holding_input());
    er.dispatch(ControlInput::cancel(er_cid)).unwrap();
    assert_eq!(er.state.brush.diameter, 4.);
    er.renderer_mut().settling = false;
    for f in 20..40 { er.frame(f * 16_000_000, f * 16_000_000).unwrap(); }
    assert_eq!(er.engine.document().scene().vector_layer(er_layer).unwrap().path_count(), 0, "vector eraser must use captured 60px diameter after Cancel to 4px");

    let (mut lk, lk_layer) = vector_session();
    lk.frame(1, 1).unwrap();
    lk.renderer_mut().settling = true;
    for (seq, phase, pt) in [(1, PenPhase::Down, [120., 160.]), (2, PenPhase::Move, [260., 160.]), (3, PenPhase::Up, [260., 160.])] {
        let mut e = event(&lk, seq, phase, 1.);
        e.surface_position = surface_at(&lk, pt);
        lk.pen(e);
    }
    assert!(lk.holding_input());
    lk.renderer_mut().settling = false;
    let doc = lk.engine.document();
    let mut occ = doc.scene().occurrence(lk_layer).unwrap().clone();
    occ.locked = true;
    let edit = layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&doc.artwork.occurrences, lk_layer, Some(occ)).unwrap());
    lk.engine.apply_edit(edit).unwrap();
    for f in 2..30 { lk.frame(f * 16_000_000, f * 16_000_000).unwrap(); }
    assert_eq!(lk.engine.document().scene().vector_layer(lk_layer).unwrap().path_count(), 0, "live lock check must still refuse queued vector line");
}

#[test]
fn vector_line_live_size_ramps_previews_snaps_undoes_cancels_and_reopens() {
    use layer_core::authored::vector::{ItemId, ShapeKind};
    let (mut s, handle) = vector_session();
    s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 8. }).unwrap();
    let mirror = layer_core::Ruler::new(
        layer_core::authored::PortableId::random(),
        layer_core::RulerGeometry::Symmetry { center: Point { x: 400., y: 300. }, end: Point { x: 400., y: 100. }, mode: layer_core::SymmetryMode::Mirror, sections: 2 },
    );
    s.layer_edit(s.engine.document().ruler_edit(vec![mirror]).unwrap()).unwrap();
    s.frame(1_000_000, 1_000_000).unwrap();
    let base_ink = layer_core::StrokeInk::from_brush(s.engine.configured_brush());
    let send_line = |s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, pt: [f64; 2], ts: u64, ink: Option<layer_core::StrokeInk>| {
        let mut e = event(s, seq, phase, 0.8);
        e.timestamp_ns = ts;
        e.surface_position = surface_at(s, pt);
        s.vector_line_pen(e, None, ink).unwrap();
    };
    send_line(&mut s, 1, PenPhase::Down, [120., 220.], 10_000_000, None);
    send_line(&mut s, 2, PenPhase::Move, [200., 220.], 20_000_000, None);
    s.sync_vector_line_preview(20_000_000, 20_000_000);
    let early_prev = s.renderer_mut().vector_preview.as_ref().unwrap().paths[0].style.strokes().next().unwrap().width;
    assert!((early_prev - 8.).abs() < 0.5, "preview starts at 8: {early_prev}");
    send_line(&mut s, 3, PenPhase::Move, [280., 220.], 30_000_000, Some(layer_core::StrokeInk { diameter: 24., ..base_ink }));
    s.sync_vector_line_preview(30_000_000, 30_000_000);
    let wide_prev = s.renderer_mut().vector_preview.as_ref().unwrap().paths[0].style.strokes().next().unwrap().width;
    assert!(wide_prev > 20., "preview grows with live Size: {wide_prev}");
    send_line(&mut s, 4, PenPhase::Up, [340., 220.], 40_000_000, None);
    let drawn = s.engine.document().scene().vector_layer(handle).unwrap().clone();
    assert_eq!(drawn.path_count(), 2, "symmetry adds both copies");
    for (_, path) in drawn.paths() {
        let st = path.style.strokes().next().unwrap();
        assert!(st.profile.is_some(), "live Size creates width profile");
        assert!((st.width - 24.).abs() < 0.5, "peak width 24: {}", st.width);
    }
    let reopened_unsnapped = package_roundtrip(s.engine.document());
    let re_layer = reopened_unsnapped.scene().order().iter().copied().find(|h| reopened_unsnapped.scene().vector_layer(*h).is_some()).unwrap();
    let re_vec = reopened_unsnapped.scene().vector_layer(re_layer).unwrap();
    assert_eq!(re_vec.path_count(), 2);
    let drawn_profiles: Vec<_> = drawn.paths().map(|(_, p)| {
        let st = p.style.strokes().next().unwrap();
        (st.width, st.profile.clone())
    }).collect();
    let re_profiles: Vec<_> = re_vec.paths().map(|(_, p)| {
        let st = p.style.strokes().next().unwrap();
        (st.width, st.profile.clone())
    }).collect();
    assert_eq!(re_profiles, drawn_profiles, "unsnapped varied paths round-trip width and profile knots");
    let mut rs = UiSession::new(Recorder::default(), reopened_unsnapped, [1000, 1000], Platform::Gtk).unwrap();
    layer(&mut rs, LayerAction::Select { id: occurrence_token(re_layer), mask: false });
    invoke(&mut rs, CommandId::Move);
    let re_ids: Vec<_> = rs.engine.document().scene().vector_layer(re_layer).unwrap().paths().map(|(_, p)| p.id).collect();
    rs.select_vector_items(re_layer, [re_ids[0]].into()).unwrap();
    rs.dispatch(UiAction::SetBrushSize { value: 36. }).unwrap();
    let after_scale = rs.engine.document().scene().vector_layer(re_layer).unwrap();
    let p0 = after_scale.paths().find(|(_, p)| p.id == re_ids[0]).unwrap().1;
    let p1 = after_scale.paths().find(|(_, p)| p.id == re_ids[1]).unwrap().1;
    let (s0, s1) = (p0.style.strokes().next().unwrap(), p1.style.strokes().next().unwrap());
    assert!((s0.width - 36.).abs() < 0.01 && s0.profile == drawn_profiles[0].1, "selected reopened line scales base width to 36 keeping relative profile");
    assert!((s1.width - drawn_profiles[1].0).abs() < 0.01 && s1.profile == drawn_profiles[1].1, "mirror line stays put at 24");
    invoke(&mut rs, CommandId::Undo);
    let undone_vec = rs.engine.document().scene().vector_layer(re_layer).unwrap();
    let undone_s0 = undone_vec.paths().find(|(_, p)| p.id == re_ids[0]).unwrap().1.style.strokes().next().unwrap();
    assert!((undone_s0.width - drawn_profiles[0].0).abs() < 0.01 && undone_s0.profile == drawn_profiles[0].1, "Undo restores reopened line width");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap().path_count(), 0);
    invoke(&mut s, CommandId::Redo);
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap(), &drawn);

    send_line(&mut s, 10, PenPhase::Down, [120., 340.], 100_000_000, None);
    send_line(&mut s, 11, PenPhase::Move, [240., 340.], 110_000_000, Some(layer_core::StrokeInk { diameter: 28., ..base_ink }));
    s.sync_vector_line_preview(110_000_000, 110_000_000);
    assert!(s.renderer_mut().vector_preview.is_some());
    send_line(&mut s, 12, PenPhase::Cancel, [240., 340.], 120_000_000, None);
    assert!(s.renderer_mut().vector_preview.is_none());
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap(), &drawn, "Cancel leaves no line");

    let four_mean = (2. * [4., 4., 12., 12.].into_iter().sum::<f64>() / 4.).clamp(0.5, 24.);
    assert_eq!(four_mean, 16.);

    let (mut snap, snap_layer) = vector_session();
    snap.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
    snap.dispatch(UiAction::SetBrushSize { value: 8. }).unwrap();
    let snap_base = layer_core::StrokeInk::from_brush(snap.engine.configured_brush());
    let mut t = 1_000_000_000u64;
    let n = 48u32;
    for i in 0..n {
        let a = std::f64::consts::TAU * (f64::from(i) / f64::from(n)) * 0.98;
        let pt = [420. + 130. * a.cos(), 340. + 120. * a.sin()];
        let ink = (i == n / 2).then_some(layer_core::StrokeInk { diameter: 24., ..snap_base });
        send_line(&mut snap, i as u64 + 1, if i == 0 { PenPhase::Down } else { PenPhase::Move }, pt, t, ink);
        t += 10_000_000;
    }
    let samples = snap.vector_lines.active_samples_for_test();
    let expected_mean = (2. * samples.iter().map(|s| s.1).sum::<f64>() / samples.len() as f64).clamp(0.5, 24.);
    assert!(expected_mean > 12. && expected_mean < 22., "ramped circle mean {expected_mean}");
    snap.snap_held_vector_line(t);
    snap.snap_held_vector_line(t + 550_000_000);
    let hold_pt = [420. + 130. * (std::f64::consts::TAU * 0.98).cos(), 340. + 120. * (std::f64::consts::TAU * 0.98).sin()];
    send_line(&mut snap, 100, PenPhase::Move, [hold_pt[0] + 5., hold_pt[1]], t + 560_000_000, Some(layer_core::StrokeInk { diameter: 60., ..snap_base }));
    send_line(&mut snap, 101, PenPhase::Up, hold_pt, t + 570_000_000, Some(layer_core::StrokeInk { diameter: 60., ..snap_base }));
    let committed = snap.engine.document().scene().vector_layer(snap_layer).unwrap().paths().next().unwrap().1.clone();
    assert_eq!(committed.shape.as_deref().unwrap().kind, ShapeKind::Ellipse);
    let snapped_w = committed.style.strokes().next().unwrap().width;
    let grid = 0.5 / layer_core::authored::vector::GRID;
    assert!((snapped_w - expected_mean).abs() <= grid, "snapped width {snapped_w} vs mean {expected_mean}");
    snap.choose_snapped_shape(1).unwrap();
    let swapped1 = snap.engine.document().scene().vector_layer(snap_layer).unwrap().paths().next().unwrap().1.clone();
    assert_eq!(swapped1.style.strokes().next().unwrap().width, snapped_w);
    snap.choose_snapped_shape(0).unwrap();
    let swapped2 = snap.engine.document().scene().vector_layer(snap_layer).unwrap().paths().next().unwrap().1.clone();
    assert_eq!(swapped2.style.strokes().next().unwrap().width, snapped_w);
    let reopened = package_roundtrip(snap.engine.document());
    let re_path = reopened.scene().order().iter().find_map(|h| reopened.scene().vector_layer(*h)).unwrap().paths().next().unwrap().1.clone();
    assert_eq!(re_path.style.strokes().next().unwrap().width, snapped_w);

    let (mut fl, fl_layer) = vector_session();
    fl.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    fl.dispatch(UiAction::SetBrushSize { value: 10. }).unwrap();
    let fl_base = layer_core::StrokeInk::from_brush(fl.engine.configured_brush());
    send_line(&mut fl, 1, PenPhase::Down, [100., 200.], 10_000_000, None);
    fl.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.6 }).unwrap();
    send_line(&mut fl, 2, PenPhase::Move, [200., 200.], 20_000_000, Some(layer_core::StrokeInk { diameter: 20., flow: 0.6, ..fl_base }));
    send_line(&mut fl, 3, PenPhase::Up, [300., 200.], 30_000_000, None);
    let fl_vec = fl.engine.document().scene().vector_layer(fl_layer).unwrap();
    assert_eq!(fl_vec.path_count(), 1, "active line stays eligible after flow drop");
    let fl_stops = fl_vec.paths().next().unwrap().1.style.strokes().next().unwrap().ink_profile.as_deref().unwrap().stops();
    assert!((fl_stops.last().unwrap().flow - 0.6).abs() < 1e-4, "tail keeps 0.6 flow: {fl_stops:?}");
    draw_line(&mut fl, 10, 10);
    assert!(fl.state.notice.is_some(), "next Down is refused at flow 0.6");
    assert_eq!(fl.engine.document().scene().vector_layer(fl_layer).unwrap().path_count(), 1);

    let (mut pub_s, pub_layer) = vector_session();
    pub_s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
    pub_s.dispatch(UiAction::SetBrushSize { value: 8. }).unwrap();
    pub_s.dispatch(UiAction::SetColor { rgba: [0.95, 0.08, 0.08, 1.] }).unwrap();
    pub_s.frame(1_000_000, 1_000_000).unwrap();
    let pub_pen = |s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, pt: [f64; 2], ts: u64| {
        let mut e = event(s, seq, phase, 0.8);
        e.timestamp_ns = ts;
        e.surface_position = surface_at(s, pt);
        s.pen(e);
    };
    pub_pen(&mut pub_s, 1, PenPhase::Down, [100., 200.], 10_000_000);
    pub_pen(&mut pub_s, 2, PenPhase::Move, [180., 200.], 20_000_000);
    pub_s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.0 }).unwrap();
    pub_s.dispatch(UiAction::SetColor { rgba: [0.08, 0.08, 0.95, 1.] }).unwrap();
    pub_pen(&mut pub_s, 3, PenPhase::Move, [260., 200.], 30_000_000);
    pub_s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 1.0 }).unwrap();
    pub_s.dispatch(UiAction::SetBrushSize { value: 24. }).unwrap();
    pub_pen(&mut pub_s, 4, PenPhase::Move, [340., 200.], 40_000_000);
    pub_pen(&mut pub_s, 5, PenPhase::Up, [400., 200.], 50_000_000);
    pub_s.frame(60_000_000, 60_000_000).unwrap();
    let pv = pub_s.engine.document().scene().vector_layer(pub_layer).unwrap().clone();
    assert_eq!(pv.path_count(), 1, "flow 1->0->1 keeps one line");
    let pst = pv.paths().next().unwrap().1.style.strokes().next().unwrap();
    let pstops = pst.ink_profile.as_deref().unwrap().stops();
    assert!(pstops.iter().any(|st| st.flow < 0.05), "zero flow recorded: {pstops:?}");
    assert!(pstops.last().unwrap().flow > 0.95 && pstops.last().unwrap().rgba[2] > 0.5, "returns to full flow and blue: {pstops:?}");
    assert!(pst.width > 20., "live Size 24 applied via public input");
    let pub_reopened = package_roundtrip(pub_s.engine.document());
    let pub_re_layer = pub_reopened.scene().order().iter().copied().find(|h| pub_reopened.scene().vector_layer(*h).is_some()).unwrap();
    assert_eq!(pub_reopened.scene().vector_layer(pub_re_layer).unwrap().paths().next().unwrap().1, pv.paths().next().unwrap().1);

    let (mut stat, stat_layer) = vector_session();
    stat.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
    stat.dispatch(UiAction::SetBrushSize { value: 6. }).unwrap();
    stat.dispatch(UiAction::SetColor { rgba: [0.95, 0.1, 0.1, 1.] }).unwrap();
    stat.frame(1_000_000, 1_000_000).unwrap();
    pub_pen(&mut stat, 1, PenPhase::Down, [120., 200.], 10_000_000);
    stat.dispatch(UiAction::SetBrushSize { value: 22. }).unwrap();
    stat.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.4 }).unwrap();
    stat.dispatch(UiAction::SetColor { rgba: [0.1, 0.85, 0.1, 1.] }).unwrap();
    pub_pen(&mut stat, 2, PenPhase::Move, [280., 200.], 20_000_000);
    pub_pen(&mut stat, 3, PenPhase::Up, [340., 200.], 30_000_000);
    stat.frame(40_000_000, 40_000_000).unwrap();
    let st_path = stat.engine.document().scene().vector_layer(stat_layer).unwrap().paths().next().unwrap().1.clone();
    let st_stroke = st_path.style.strokes().next().unwrap();
    assert!(st_stroke.width > 18. && st_stroke.ink_profile.as_deref().unwrap().stops().last().unwrap().rgba[1] > 0.5);
    assert!((st_stroke.ink_profile.as_deref().unwrap().stops().last().unwrap().flow - 0.4).abs() < 0.05);

    stat.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 1.0 }).unwrap();
    pub_pen(&mut stat, 10, PenPhase::Down, [120., 300.], 100_000_000);
    stat.dispatch(UiAction::SetColor { rgba: [0.1, 0.1, 0.95, 1.] }).unwrap();
    pub_pen(&mut stat, 11, PenPhase::Move, [260., 300.], 110_000_000);
    stat.sync_vector_line_preview(110_000_000, 110_000_000);
    assert!(stat.renderer_mut().vector_preview.is_some());
    for pressed in [true, false] { key(&mut stat, "escape", pressed, false, false); }
    assert!(stat.renderer_mut().vector_preview.is_none());
    assert!(stat.live_stroke.is_none());
    assert_eq!(stat.engine.document().scene().vector_layer(stat_layer).unwrap().path_count(), 1);
    pub_pen(&mut stat, 12, PenPhase::Up, [260., 300.], 120_000_000);
    assert_eq!(stat.engine.document().scene().vector_layer(stat_layer).unwrap().path_count(), 1);

    invoke(&mut stat, CommandId::Move);
    stat.select_vector_items(stat_layer, [st_path.id].into()).unwrap();
    stat.dispatch(UiAction::SetColor { rgba: [0.15, 0.2, 0.98, 1.] }).unwrap();
    let recolored = stat.engine.document().scene().vector_layer(stat_layer).unwrap().paths().next().unwrap().1.style.strokes().next().unwrap();
    let rec_stops = recolored.ink_profile.as_deref().unwrap().stops();
    assert!(recolored.paint.rgb().unwrap().linear_in(layer_core::color::RgbSpace::Srgb).unwrap()[2] > 0.8);
    assert!(rec_stops.iter().all(|st| st.rgba[2] > 0.8) && rec_stops[0].flow > 0.95 && (rec_stops.last().unwrap().flow - 0.4).abs() < 0.05);
    invoke(&mut stat, CommandId::Undo);
    assert_eq!(stat.engine.document().scene().vector_layer(stat_layer).unwrap().paths().next().unwrap().1, &st_path);
    invoke(&mut stat, CommandId::Undo);
    assert_eq!(stat.engine.document().scene().vector_layer(stat_layer).unwrap().path_count(), 0);
    invoke(&mut stat, CommandId::Redo);
    assert_eq!(stat.engine.document().scene().vector_layer(stat_layer).unwrap().paths().next().unwrap().1, &st_path);

    let (mut sn, sn_layer) = vector_session();
    sn.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
    sn.dispatch(UiAction::SetBrushSize { value: 10. }).unwrap();
    sn.dispatch(UiAction::SetColor { rgba: [0.95, 0.05, 0.05, 1.] }).unwrap();
    sn.frame(1_000_000, 1_000_000).unwrap();
    let mut ts = 1_000_000_000u64;
    let steps = 48u32;
    for i in 0..steps {
        let a = std::f64::consts::TAU * (f64::from(i) / f64::from(steps)) * 0.98;
        let pt = [420. + 120. * a.cos(), 340. + 120. * a.sin()];
        if i == steps / 2 {
            sn.dispatch(UiAction::SetColor { rgba: [0.05, 0.05, 0.95, 1.] }).unwrap();
            sn.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.45 }).unwrap();
        }
        pub_pen(&mut sn, i as u64 + 1, if i == 0 { PenPhase::Down } else { PenPhase::Move }, pt, ts);
        ts += 10_000_000;
    }
    sn.snap_held_vector_line(ts);
    sn.snap_held_vector_line(ts + 550_000_000);
    let end_pt = [420. + 120. * (std::f64::consts::TAU * 0.98).cos(), 340. + 120. * (std::f64::consts::TAU * 0.98).sin()];
    pub_pen(&mut sn, 100, PenPhase::Up, end_pt, ts + 560_000_000);
    sn.frame(ts + 570_000_000, ts + 570_000_000).unwrap();
    let sn0 = sn.engine.document().scene().vector_layer(sn_layer).unwrap().paths().next().unwrap().1.clone();
    assert!(sn0.style.strokes().next().unwrap().ink_profile.is_some());
    sn.choose_snapped_shape(1).unwrap();
    let sn1 = sn.engine.document().scene().vector_layer(sn_layer).unwrap().paths().next().unwrap().1.clone();
    assert!(sn1.style.strokes().next().unwrap().ink_profile.is_some());
    sn.choose_snapped_shape(0).unwrap();
    let sn2 = sn.engine.document().scene().vector_layer(sn_layer).unwrap().paths().next().unwrap().1.clone();
    assert_eq!(sn2, sn0);
    let sn_re = package_roundtrip(sn.engine.document());
    let sn_re_layer = sn_re.scene().order().iter().copied().find(|h| sn_re.scene().vector_layer(*h).is_some()).unwrap();
    assert_eq!(sn_re.scene().vector_layer(sn_re_layer).unwrap().paths().next().unwrap().1, &sn0);

    for preset in [DefaultBrushPreset::Monoline, DefaultBrushPreset::GPen] {
        let (mut a, la) = vector_session();
        let (mut b, lb) = vector_session();
        a.select_brush(preset as u32).unwrap();
        b.select_brush(preset as u32).unwrap();
        let down_ink = layer_core::StrokeInk::from_brush(b.engine.configured_brush());
        for (i, pt) in [[100., 180.], [180., 210.], [280., 170.]].into_iter().enumerate() {
            let phase = [PenPhase::Down, PenPhase::Move, PenPhase::Up][i];
            send_line(&mut a, i as u64 + 1, phase, pt, (i as u64 + 1) * 10_000_000, None);
            send_line(&mut b, i as u64 + 1, phase, pt, (i as u64 + 1) * 10_000_000, (i > 0).then_some(down_ink));
        }
        let ra = package_roundtrip(a.engine.document());
        let rb = package_roundtrip(b.engine.document());
        let va = ra.scene().vector_layer(ra.scene().order().iter().copied().find(|h| ra.scene().vector_layer(*h).is_some()).unwrap()).unwrap();
        let vb = rb.scene().vector_layer(rb.scene().order().iter().copied().find(|h| rb.scene().vector_layer(*h).is_some()).unwrap()).unwrap();
        assert_eq!(va, vb, "{preset:?} unchanged reopened vector matches");
        assert_eq!(
            va.chunks().iter().map(|c| layer_core::package::vector_records::encode_chunk(c)).collect::<Vec<_>>(),
            vb.chunks().iter().map(|c| layer_core::package::vector_records::encode_chunk(c)).collect::<Vec<_>>(),
            "{preset:?} unchanged bytes match",
        );
        let _ = (la, lb, ItemId(1));
    }
}

#[test]
fn vector_erase_live_size_sweeps_drains_guides_transforms_symmetry_modes_cancel_and_undo() {
    use layer_core::authored::vector::{ItemId, Record, VectorObject};
    let ink_d = |d: f32| layer_core::StrokeInk { diameter: d, flow: 1., color: [0., 0., 0., 1.], secondary: [0., 0., 0., 1.], tip: Default::default(), linked: Default::default() };
    let witness_paths = || vec![
        make_stroke_path(1, &[layer_core::authored::vector::Anchor::corner([10., 7.]), layer_core::authored::vector::Anchor::corner([10., 20.])], 0.5),
        make_stroke_path(2, &[layer_core::authored::vector::Anchor::corner([30., 3.]), layer_core::authored::vector::Anchor::corner([30., 20.])], 0.5),
    ];
    let send_er = |s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, pt: [f64; 2], tool: ToolKind, mode: VectorEraser, ink: Option<layer_core::StrokeInk>| {
        let mut e = PenEvent { tool, ..event(s, seq, phase, 0.8) };
        e.surface_position = surface_at(s, pt);
        s.vector_erase_pen(e, None, mode, ink).unwrap();
    };
    let tip_y = |s: &UiSession<Recorder>, layer: OccurrenceHandle, id: ItemId| -> f64 {
        s.engine.document().scene().vector_layer(layer).unwrap().paths().find(|(_, p)| p.id == id).unwrap().1.geometry.hull()[1]
    };

    for separate in [false, true] {
        let (mut s, layer) = vector_session();
        put_paths(&mut s, layer, witness_paths());
        let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        invoke(&mut s, CommandId::Eraser);
        s.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
        send_er(&mut s, 1, PenPhase::Down, [0., 0.], ToolKind::Pen, VectorEraser::TouchedPart, None);
        assert!(s.vector_lines.erasing_tail_is_none_for_test());
        if separate { s.sync_vector_erase().unwrap(); }
        send_er(&mut s, 2, PenPhase::Move, [5., 0.], ToolKind::Pen, VectorEraser::TouchedPart, Some(ink_d(4.)));
        assert!(s.vector_lines.erasing_tail_is_none_for_test(), "equal radius does not open tail");
        send_er(&mut s, 3, PenPhase::Move, [8., 0.], ToolKind::Pen, VectorEraser::TouchedPart, Some(ink_d(f32::NAN)));
        assert!(s.vector_lines.erasing_tail_is_none_for_test(), "nonfinite does not open tail");
        send_er(&mut s, 4, PenPhase::Move, [20., 0.], ToolKind::Pen, VectorEraser::TouchedPart, Some(ink_d(16.)));
        assert!(!s.vector_lines.erasing_tail_is_none_for_test());
        if separate {
            assert!(s.vector_lines.erase_waiting());
            s.sync_vector_erase().unwrap();
            assert!(!s.vector_lines.erase_waiting());
            send_er(&mut s, 5, PenPhase::Move, [20., 0.], ToolKind::Pen, VectorEraser::TouchedPart, None);
            assert!(s.vector_lines.erase_waiting(), "empty tail keeps waiting check");
            s.sync_vector_erase().unwrap();
        }
        send_er(&mut s, 6, PenPhase::Move, [30., 0.], ToolKind::Pen, VectorEraser::TouchedPart, Some(ink_d(4.)));
        if separate { s.sync_vector_erase().unwrap(); }
        send_er(&mut s, 7, PenPhase::Up, [40., 0.], ToolKind::Pen, VectorEraser::TouchedPart, None);
        assert!(tip_y(&s, layer, ItemId(1)) > 7.5, "separate={separate}: (10,7) cut by r=8: {}", tip_y(&s, layer, ItemId(1)));
        assert!((tip_y(&s, layer, ItemId(2)) - 3.).abs() < 0.1, "separate={separate}: (30,3) missed by r=2: {}", tip_y(&s, layer, ItemId(2)));
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before, "one undo restores sweep");
    }

    let (mut whole, wl) = vector_session();
    put_paths(&mut whole, wl, witness_paths());
    invoke(&mut whole, CommandId::Eraser);
    invoke(&mut whole, CommandId::EraseWholePaths);
    whole.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
    send_er(&mut whole, 1, PenPhase::Down, [0., 0.], ToolKind::Pen, VectorEraser::WholePaths, None);
    send_er(&mut whole, 2, PenPhase::Move, [20., 0.], ToolKind::Pen, VectorEraser::WholePaths, Some(ink_d(16.)));
    send_er(&mut whole, 3, PenPhase::Up, [40., 0.], ToolKind::Pen, VectorEraser::WholePaths, Some(ink_d(4.)));
    assert_eq!(path_ids(&whole, wl), vec![ItemId(2)], "WholePaths removes path 1 whole and keeps path 2 untouched");

    let (mut inter, il) = vector_session();
    put_paths(&mut inter, il, vec![straight(1, &[[10., 7.], [10., 30.]], false)]);
    invoke(&mut inter, CommandId::Eraser);
    invoke(&mut inter, CommandId::EraseToIntersection);
    inter.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
    send_er(&mut inter, 1, PenPhase::Down, [0., 0.], ToolKind::Pen, VectorEraser::ToIntersection, None);
    send_er(&mut inter, 2, PenPhase::Move, [20., 0.], ToolKind::Pen, VectorEraser::ToIntersection, Some(ink_d(180.)));
    assert!(inter.vector_lines.erasing_tail_is_none_for_test(), "ToIntersection ignores live Size");
    send_er(&mut inter, 3, PenPhase::Up, [40., 0.], ToolKind::Pen, VectorEraser::ToIntersection, Some(ink_d(180.)));
    assert_eq!(path_ids(&inter, il), vec![ItemId(1)]);

    let (mut tr, tl) = vector_session();
    let scaled_obj = VectorObject::from_records(vec![
        Record::Path(make_stroke_path(1, &[layer_core::authored::vector::Anchor::corner([5., 3.5]), layer_core::authored::vector::Anchor::corner([5., 10.])], 0.25)),
        Record::Path(make_stroke_path(2, &[layer_core::authored::vector::Anchor::corner([15., 1.5]), layer_core::authored::vector::Anchor::corner([15., 10.])], 0.25)),
    ]).with_transform(layer_core::Affine64([2., 0., 0., 2., 0., 0.])).unwrap();
    let edit = tr.engine.document().vector_object_edit(tl, scaled_obj).unwrap();
    tr.layer_edit(edit).unwrap();
    tr.frame(1, 1).unwrap();
    invoke(&mut tr, CommandId::Eraser);
    tr.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
    send_er(&mut tr, 1, PenPhase::Down, [0., 0.], ToolKind::Pen, VectorEraser::WholePaths, None);
    send_er(&mut tr, 2, PenPhase::Move, [20., 0.], ToolKind::Pen, VectorEraser::WholePaths, Some(ink_d(16.)));
    send_er(&mut tr, 3, PenPhase::Up, [40., 0.], ToolKind::Pen, VectorEraser::WholePaths, Some(ink_d(4.)));
    assert_eq!(path_ids(&tr, tl), vec![ItemId(2)], "transformed group scales live radii");

    let (mut sym, sl) = vector_session();
    put_paths(&mut sym, sl, vec![
        make_stroke_path(1, &[layer_core::authored::vector::Anchor::corner([190., 7.]), layer_core::authored::vector::Anchor::corner([190., 20.])], 0.5),
        make_stroke_path(2, &[layer_core::authored::vector::Anchor::corner([170., 3.]), layer_core::authored::vector::Anchor::corner([170., 20.])], 0.5),
    ]);
    let mirror = layer_core::Ruler::new(
        layer_core::authored::PortableId::random(),
        layer_core::RulerGeometry::Symmetry { center: Point { x: 100., y: 0. }, end: Point { x: 100., y: 100. }, mode: layer_core::SymmetryMode::Mirror, sections: 2 },
    );
    sym.layer_edit(sym.engine.document().ruler_edit(vec![mirror]).unwrap()).unwrap();
    sym.frame(1, 1).unwrap();
    invoke(&mut sym, CommandId::Eraser);
    sym.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
    send_er(&mut sym, 1, PenPhase::Down, [0., 0.], ToolKind::Pen, VectorEraser::WholePaths, None);
    send_er(&mut sym, 2, PenPhase::Move, [20., 0.], ToolKind::Pen, VectorEraser::WholePaths, Some(ink_d(16.)));
    send_er(&mut sym, 3, PenPhase::Up, [40., 0.], ToolKind::Pen, VectorEraser::WholePaths, Some(ink_d(4.)));
    assert_eq!(path_ids(&sym, sl), vec![ItemId(2)], "symmetry reflects live radii");

    let (mut curved, cl) = vector_session();
    let circle = layer_core::Ruler::new(
        layer_core::authored::PortableId::random(),
        layer_core::RulerGeometry::Ellipse { center: Point { x: 200., y: 200. }, axis_a: Point { x: 100., y: 0. }, axis_b: Point { x: 0., y: 100. }, rings: false, wall_center: None },
    );
    curved.layer_edit(curved.engine.document().ruler_edit(vec![circle]).unwrap()).unwrap();
    curved.sync_ruler_snapping();
    let mid_r = 100. + 7.;
    let mid_a = std::f64::consts::FRAC_PI_4;
    let far_a = std::f64::consts::FRAC_PI_4 * 3.;
    put_paths(&mut curved, cl, vec![
        make_stroke_path(1, &[layer_core::authored::vector::Anchor::corner([200. + mid_r * mid_a.cos(), 200. + mid_r * mid_a.sin()]), layer_core::authored::vector::Anchor::corner([200. + 130. * mid_a.cos(), 200. + 130. * mid_a.sin()])], 0.5),
        make_stroke_path(2, &[layer_core::authored::vector::Anchor::corner([200. + 104. * far_a.cos(), 200. + 104. * far_a.sin()]), layer_core::authored::vector::Anchor::corner([200. + 130. * far_a.cos(), 200. + 130. * far_a.sin()])], 0.5),
    ]);
    invoke(&mut curved, CommandId::Eraser);
    curved.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
    send_er(&mut curved, 1, PenPhase::Down, [300., 200.], ToolKind::Pen, VectorEraser::WholePaths, None);
    send_er(&mut curved, 2, PenPhase::Move, [200., 300.], ToolKind::Pen, VectorEraser::WholePaths, Some(ink_d(16.)));
    send_er(&mut curved, 3, PenPhase::Up, [100., 200.], ToolKind::Pen, VectorEraser::WholePaths, Some(ink_d(4.)));
    assert_eq!(path_ids(&curved, cl), vec![ItemId(2)], "curved guide fills get arriving radius 8 then return to 2");

    for use_transparent in [true, false] {
        let (mut m, ml) = vector_session();
        put_paths(&mut m, ml, witness_paths());
        if use_transparent {
            m.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
            m.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
        } else {
            m.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
        }
        let tool = if use_transparent { ToolKind::Pen } else { ToolKind::Eraser };
        send_er(&mut m, 1, PenPhase::Down, [0., 0.], tool, VectorEraser::WholePaths, None);
        send_er(&mut m, 2, PenPhase::Move, [20., 0.], tool, VectorEraser::WholePaths, Some(ink_d(16.)));
        send_er(&mut m, 3, PenPhase::Up, [40., 0.], tool, VectorEraser::WholePaths, Some(ink_d(4.)));
        assert_eq!(path_ids(&m, ml), vec![ItemId(2)], "transparent={use_transparent} applies live erase Size");
    }

    let (mut can, can_l) = vector_session();
    put_paths(&mut can, can_l, witness_paths());
    let orig = can.engine.document().scene().vector_layer(can_l).unwrap().clone();
    invoke(&mut can, CommandId::Eraser);
    can.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
    send_er(&mut can, 1, PenPhase::Down, [0., 0.], ToolKind::Pen, VectorEraser::WholePaths, None);
    send_er(&mut can, 2, PenPhase::Move, [20., 0.], ToolKind::Pen, VectorEraser::WholePaths, Some(ink_d(16.)));
    can.sync_vector_erase().unwrap();
    assert_eq!(path_ids(&can, can_l), vec![ItemId(2)]);
    send_er(&mut can, 3, PenPhase::Cancel, [20., 0.], ToolKind::Pen, VectorEraser::WholePaths, None);
    assert_eq!(can.engine.document().scene().vector_layer(can_l).unwrap(), &orig, "Cancel restores original paths");

    for later_d in [4.0f32, 60.0] {
        let (mut opp, ol) = vector_session();
        put_paths(&mut opp, ol, vec![straight(1, &[[100., 200.], [300., 200.]], false)]);
        invoke(&mut opp, CommandId::Eraser);
        opp.dispatch(UiAction::SetBrushSize { value: 60. }).unwrap();
        send_er(&mut opp, 1, PenPhase::Down, [200., 300.], ToolKind::Pen, VectorEraser::WholePaths, None);
        send_er(&mut opp, 2, PenPhase::Move, [200., 224.], ToolKind::Pen, VectorEraser::WholePaths, Some(ink_d(later_d)));
        send_er(&mut opp, 3, PenPhase::Up, [200., 224.], ToolKind::Pen, VectorEraser::WholePaths, Some(ink_d(later_d)));
        let expected = usize::from(later_d < 20.);
        assert_eq!(opp.engine.document().scene().vector_layer(ol).unwrap().path_count(), expected, "later_d={later_d}: 4px misses where 60px cuts");
    }
}

#[test]
fn selected_vector_ink_recolors_stops_folds_constants_shares_styles_and_validates_mixed_edits() {
    use layer_core::authored::vector::{Fill, InkProfile, InkStop, ItemId, Paint, PaintEntry, PathItem, Stroke, Style, UnknownProperty, WidthKnot, WidthProfile, COPY_SAFE, IGNORABLE};
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::EffectValue;

    let (mut s, handle) = vector_session();
    let red = RgbColor::new(RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap();
    let green = RgbColor::new(RgbSpace::Srgb, [0., 1., 0., 1.]).unwrap();
    let blue = RgbColor::new(RgbSpace::Srgb, [0., 0., 1., 1.]).unwrap();
    let red_lin = red.linear_in(RgbSpace::Srgb).unwrap();
    let green_lin = green.linear_in(RgbSpace::Srgb).unwrap();
    let blue_lin = blue.linear_in(RgbSpace::Srgb).unwrap();
    let st = |segment, t, rgba, flow| InkStop { segment, t, rgba, flow };
    let geo2 = straight(1, &[[100., 100.], [200., 100.], [300., 100.]], false).geometry;
    let keep_u = UnknownProperty { tag: 512 | COPY_SAFE | IGNORABLE, value: vec![7].into() };
    let drop_u = UnknownProperty { tag: 516 | IGNORABLE, value: vec![9].into() };
    let both_u: Option<Arc<[UnknownProperty]>> = Some(vec![keep_u.clone(), drop_u].into());

    let mut varying = Stroke::new(Paint::Color { color: red, unknown: both_u.clone() }, 10.);
    varying.profile = Some(Arc::new(WidthProfile::new(vec![WidthKnot::new(0, 0., 0.5, 0.5), WidthKnot::new(1, 1., 1., 1.)]).unwrap()));
    varying.ink_profile = Some(Arc::new(InkProfile::new(vec![
        st(0, 0., red_lin, 1.), st(0, 0.5, [0.5, 0., 0.5, 1.], 0.6), st(1, 1., blue_lin, 0.25),
    ]).unwrap()));
    varying.unknown = both_u.clone();
    let p1 = PathItem::new(ItemId(1), geo2.clone(), Arc::new(Style::new(vec![
        PaintEntry::Fill(Fill { paint: Paint::color(blue), unknown: None }),
        PaintEntry::Stroke(varying),
    ])));

    let mut const_flow = Stroke::new(Paint::color(red), 8.);
    const_flow.ink_profile = Some(Arc::new(InkProfile::new(vec![st(0, 0., red_lin, 0.5), st(1, 1., blue_lin, 0.5)]).unwrap()));
    let p2 = PathItem::new(ItemId(2), geo2.clone(), Arc::new(Style::new(vec![PaintEntry::Stroke(const_flow)])));

    let mut shared_st = Stroke::new(Paint::color(red), 6.);
    shared_st.ink_profile = Some(Arc::new(InkProfile::new(vec![st(0, 0., red_lin, 1.), st(1, 1., blue_lin, 0.4)]).unwrap()));
    let shared_arc = Arc::new(Style::new(vec![PaintEntry::Stroke(shared_st)]));
    let p3 = PathItem::new(ItemId(3), geo2.clone(), shared_arc.clone());
    let p4 = PathItem::new(ItemId(4), straight(4, &[[100., 220.], [200., 220.], [300., 220.]], false).geometry, shared_arc);

    let mut uniform_st = Stroke::new(Paint::Color { color: green, unknown: both_u.clone() }, 7.);
    let uniform_ip = Arc::new(InkProfile::new(vec![st(0, 0., green_lin, 0.5), st(1, 1., green_lin, 0.5)]).unwrap());
    uniform_st.ink_profile = Some(uniform_ip.clone());
    uniform_st.unknown = both_u.clone();
    let p5_style = Arc::new(Style::new(vec![PaintEntry::Stroke(uniform_st)]));
    let p5 = PathItem::new(ItemId(5), geo2.clone(), p5_style.clone());

    let mut diff_base_st = Stroke::new(Paint::Color { color: red, unknown: both_u.clone() }, 9.);
    let diff_base_ip = Arc::new(InkProfile::new(vec![st(0, 0., green_lin, 1.), st(1, 1., green_lin, 0.25)]).unwrap());
    diff_base_st.ink_profile = Some(diff_base_ip.clone());
    diff_base_st.unknown = both_u;
    let p6 = PathItem::new(ItemId(6), geo2.clone(), Arc::new(Style::new(vec![PaintEntry::Stroke(diff_base_st)])));

    put_paths(&mut s, handle, vec![p1.clone(), p2.clone(), p3.clone(), p4.clone(), p5.clone(), p6.clone()]);
    let original = s.engine.document().scene().vector_layer(handle).unwrap().clone();
    let path_by = |s: &UiSession<Recorder>, id: u64| s.engine.document().scene().vector_layer(handle).unwrap().paths().find(|(_, p)| p.id == ItemId(id)).unwrap().1.clone();
    invoke(&mut s, CommandId::Move);

    s.select_vector_items(handle, [ItemId(5)].into()).unwrap();
    let cp_u = s.engine.checkpoint();
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Definition { color: red } }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Definition { color: green } }).unwrap();
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Up }).unwrap();
    assert_eq!(s.engine.checkpoint(), cp_u, "unchanged scrub on decoded uniform creates no undo");
    let p5_after = path_by(&s, 5);
    assert!(Arc::ptr_eq(&p5_after.style, &p5_style), "unchanged decoded uniform keeps original style Arc");
    assert!(Arc::ptr_eq(p5_after.style.strokes().last().unwrap().ink_profile.as_ref().unwrap(), &uniform_ip), "unchanged decoded uniform keeps original ink Arc");

    s.select_vector_items(handle, (1..=6).map(ItemId).collect()).unwrap();
    let cp_all = s.engine.checkpoint();
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Definition { color: green } }).unwrap();
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Cancel }).unwrap();
    assert_eq!(s.engine.checkpoint(), cp_all, "Cancel keeps checkpoint unchanged");
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap(), &original);
    assert!(Arc::ptr_eq(&path_by(&s, 5).style, &p5_style));

    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Definition { color: blue } }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Definition { color: green } }).unwrap();
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Up }).unwrap();
    assert_ne!(s.engine.checkpoint(), cp_all);

    let a1 = path_by(&s, 1);
    let a1_fill = match &a1.style.entries[0] { PaintEntry::Fill(f) => f.paint.rgb().unwrap(), _ => panic!() };
    assert_eq!(a1_fill, blue, "unrelated fill entry preserved");
    let a1_st = a1.style.strokes().last().unwrap();
    assert_eq!(a1_st.paint.rgb(), Some(green));
    assert_eq!(a1_st.width, 10.);
    assert_eq!(a1_st.profile, p1.style.strokes().last().unwrap().profile);
    assert_eq!(a1_st.unknown.as_deref(), Some(&[keep_u.clone()][..]));
    let a1_stops = a1_st.ink_profile.as_deref().unwrap().stops();
    assert_eq!(a1_stops, &[st(0, 0., green_lin, 1.), st(0, 0.5, green_lin, 0.6), st(1, 1., green_lin, 0.25)]);

    let a2_st = path_by(&s, 2).style.strokes().last().unwrap().clone();
    assert!(a2_st.ink_profile.is_none(), "new constant folds to plain Color");
    let expected_folded = RgbColor::from_linear(RgbSpace::Srgb, [green_lin[0], green_lin[1], green_lin[2], 0.5]).unwrap();
    assert_eq!(a2_st.paint.rgb(), Some(expected_folded));

    let (a3, a4) = (path_by(&s, 3), path_by(&s, 4));
    assert!(Arc::ptr_eq(&a3.style, &a4.style), "equivalent edit preserves style sharing");

    let a5 = path_by(&s, 5);
    assert!(Arc::ptr_eq(&a5.style, &p5_style), "unchanged decoded uniform in batch keeps original Arc");

    let a6_st = path_by(&s, 6).style.strokes().last().unwrap().clone();
    assert_eq!(a6_st.paint.rgb(), Some(green), "base-only change honored even when profile equals");
    assert!(Arc::ptr_eq(a6_st.ink_profile.as_ref().unwrap(), &diff_base_ip));
    assert_eq!(a6_st.unknown.as_deref(), Some(&[keep_u][..]));

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.checkpoint(), cp_all);
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap(), &original);

    let plain_p = PathItem::new(ItemId(7), straight(7, &[[100., 300.], [200., 300.]], false).geometry, Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(red), 6.))])));
    put_paths(&mut s, handle, vec![plain_p.clone(), p1.clone()]);
    let before_mixed = s.engine.document().scene().vector_layer(handle).unwrap().clone();
    s.select_vector_items(handle, [ItemId(7), ItemId(1)].into()).unwrap();
    let cp_bad = s.engine.checkpoint();
    let overflow_color = RgbColor::new(RgbSpace::Srgb, [1e20, 0., 0., 1.]).unwrap();
    assert!(s.set_path_property(handle, "path_outline_color", &EffectValue::Color(overflow_color)).is_err(), "failed mixed property edit returns Err");
    assert_eq!(s.engine.checkpoint(), cp_bad, "failed mixed property edit publishes nothing");
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap(), &before_mixed);

    let before_snap = s.vector_color_snapshot(Some(ColorSlot::Foreground));
    s.state.colors.foreground = overflow_color;
    assert!(s.recolor_selected_vector_paths(before_snap).is_err(), "failed mixed recolor returns Err");
    assert_eq!(s.engine.checkpoint(), cp_bad, "failed mixed recolor publishes nothing");
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap(), &before_mixed);

    s.state.colors.foreground = red;
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
    let scrub_snap = s.vector_color_snapshot(Some(ColorSlot::Foreground));
    s.state.colors.foreground = overflow_color;
    assert!(s.recolor_selected_vector_paths(scrub_snap).is_err(), "failed mixed scrub recolor returns Err");
    assert!(s.renderer_mut().vector_motion_paths.is_none(), "failed mixed scrub publishes no preview");
    s.dispatch(UiAction::ColorContact { phase: ContactPhase::Cancel }).unwrap();
    assert_eq!(s.engine.document().scene().vector_layer(handle).unwrap(), &before_mixed);
}

#[test]
fn vector_ink_reshape_closed_seam_reversed_snap_mirrored_continuation_and_dot() {
    use layer_core::authored::vector::{InkProfile, InkStop, ItemId, LiveShape, Paint, PaintEntry, PathItem, ShapeKind, Stroke, Style};
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::EffectValue;

    let (mut s, handle) = vector_session();
    let red = RgbColor::new(RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap();
    let red_lin = red.linear_in(RgbSpace::Srgb).unwrap();
    let yellow_lin = [1., 1., 0., 1.];
    let green_lin = [0., 1., 0., 1.];
    let blue_lin = [0., 0., 1., 1.];
    let purple_lin = [0.6, 0., 0.8, 1.];
    let st = |segment, t, rgba, flow| InkStop { segment, t, rgba, flow };

    let rect0 = LiveShape { kind: ShapeKind::Rectangle { radii: [0.; 4] }, center: [300., 300.], size: [200., 120.], rotation: 0. };
    let mut rect_st = Stroke::new(Paint::color(red), 8.);
    rect_st.ink_profile = Some(Arc::new(InkProfile::new(vec![
        st(0, 0., red_lin, 1.), st(1, 0.5, green_lin, 0.6), st(3, 1., blue_lin, 0.2),
    ]).unwrap()));
    let rect_item = PathItem::new(ItemId(1), Arc::new(rect0.geometry().unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(rect_st)]))).with_shape(rect0).unwrap();
    put_paths(&mut s, handle, vec![rect_item.clone()]);
    invoke(&mut s, CommandId::Move);
    s.select_vector_items(handle, [ItemId(1)].into()).unwrap();
    s.set_path_property(handle, "path_corner_radius", &EffectValue::Number(20.)).unwrap();
    let r20 = s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.clone();
    assert_eq!(r20.geometry.segment_count(), 8);
    assert!(matches!(r20.shape.as_deref().map(|sh| sh.kind), Some(ShapeKind::Rectangle { radii: [20., 20., 20., 20.] })));
    let r20_ip = r20.style.strokes().last().unwrap().ink_profile.as_deref().unwrap();
    assert!(r20_ip.validate_for(8).is_ok());
    assert!(r20_ip.stops().iter().any(|k| (k.rgba[0] - 1.).abs() < 1e-4 && (k.flow - 1.).abs() < 1e-4), "closed seam keeps red leaving side: {:?}", r20_ip.stops());
    assert!(r20_ip.stops().iter().any(|k| (k.rgba[2] - 1.).abs() < 1e-4 && (k.flow - 0.2).abs() < 1e-4), "closed seam keeps blue arriving side: {:?}", r20_ip.stops());

    s.set_path_property(handle, "path_corner_radius", &EffectValue::Number(40.)).unwrap();
    let r40 = s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.clone();
    assert_eq!(r40.geometry.segment_count(), 8);
    assert_ne!(r40.style.strokes().last().unwrap().ink_profile, r20.style.strokes().last().unwrap().ink_profile, "equal segment count reshape still remaps ink");

    let poly6 = LiveShape { kind: ShapeKind::Polygon { corners: 6 }, center: [300., 300.], size: [160., 160.], rotation: 0. };
    let mut poly_st = Stroke::new(Paint::color(red), 6.);
    poly_st.ink_profile = Some(Arc::new(InkProfile::new(vec![st(0, 0., red_lin, 1.), st(5, 1., blue_lin, 0.3)]).unwrap()));
    let poly_item = PathItem::new(ItemId(2), Arc::new(poly6.geometry().unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(poly_st)]))).with_shape(poly6).unwrap();
    put_paths(&mut s, handle, vec![poly_item]);
    s.select_vector_items(handle, [ItemId(2)].into()).unwrap();
    s.set_path_property(handle, "path_shape_corners", &EffectValue::Number(4.)).unwrap();
    let poly4 = s.engine.document().scene().vector_layer(handle).unwrap().paths().next().unwrap().1.clone();
    assert_eq!(poly4.geometry.segment_count(), 4);
    let poly4_ip = poly4.style.strokes().last().unwrap().ink_profile.as_deref().unwrap();
    assert!(poly4_ip.validate_for(4).is_ok());
    assert!((poly4_ip.at(0, 0.).rgba[0] - 1.).abs() < 1e-4 && (poly4_ip.at(3, 1.).rgba[2] - 1.).abs() < 1e-4);

    let send_line = |s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, pt: [f64; 2], ts: u64, ink: Option<layer_core::StrokeInk>| {
        let mut e = event(s, seq, phase, 0.8);
        e.timestamp_ns = ts;
        e.surface_position = surface_at(s, pt);
        s.vector_line_pen(e, None, ink).unwrap();
    };
    let ink_near = |path: &PathItem, target: [f64; 2]| {
        let ip = path.style.strokes().last().unwrap().ink_profile.as_deref().unwrap();
        let hit = path.nearest_segment(target, 0.5).unwrap();
        ip.at(hit.segment, hit.t)
    };

    for ccw in [false, true] {
        let (mut snap, sl) = vector_session();
        snap.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
        snap.dispatch(UiAction::SetColor { rgba: [1., 0., 0., 1.] }).unwrap();
        let base = layer_core::StrokeInk::from_brush(snap.engine.configured_brush());
        let mut t = 1_000_000_000u64;
        let n = 48u32;
        for i in 0..n {
            let frac = f64::from(i) / f64::from(n) * 0.98;
            let a = std::f64::consts::FRAC_PI_2 + if ccw { -std::f64::consts::TAU * frac } else { std::f64::consts::TAU * frac };
            let pt = [420. + 120. * a.cos(), 340. + 115. * a.sin()];
            let ink = match i {
                12 => Some(layer_core::StrokeInk { color: yellow_lin, flow: 0.8, ..base }),
                24 => Some(layer_core::StrokeInk { color: green_lin, flow: 0.6, ..base }),
                36 => Some(layer_core::StrokeInk { color: blue_lin, flow: 0.4, ..base }),
                47 => Some(layer_core::StrokeInk { color: purple_lin, flow: 0.2, ..base }),
                _ => None,
            };
            send_line(&mut snap, i as u64 + 1, if i == 0 { PenPhase::Down } else { PenPhase::Move }, pt, t, ink);
            t += 10_000_000;
        }
        snap.snap_held_vector_line(t);
        snap.snap_held_vector_line(t + 550_000_000);
        let end_a = std::f64::consts::FRAC_PI_2 + if ccw { -std::f64::consts::TAU * 0.98 } else { std::f64::consts::TAU * 0.98 };
        send_line(&mut snap, 100, PenPhase::Up, [420. + 120. * end_a.cos(), 340. + 115. * end_a.sin()], t + 560_000_000, None);
        let snapped = snap.engine.document().scene().vector_layer(sl).unwrap().paths().next().unwrap().1.clone();
        let top = ink_near(&snapped, [420., 225.]);
        assert!(top.rgba[1] > 0.7 && (top.flow - 0.6).abs() < 0.15, "ccw={ccw}: top stays green at seam: {top:?}");
        let right = ink_near(&snapped, [540., 340.]);
        let left = ink_near(&snapped, [300., 340.]);
        if ccw {
            assert!(right.rgba[0] > 0.6 && right.rgba[1] > 0.6, "reversed ccw snap keeps yellow on right: {right:?}");
            assert!(left.rgba[2] > 0.6, "reversed ccw snap keeps blue on left: {left:?}");
        } else {
            assert!(left.rgba[0] > 0.6 && left.rgba[1] > 0.6, "cw snap keeps yellow on left: {left:?}");
            assert!(right.rgba[2] > 0.6, "cw snap keeps blue on right: {right:?}");
        }
        let ip = snapped.style.strokes().last().unwrap().ink_profile.as_deref().unwrap();
        assert!(ip.stops().iter().any(|k| (k.rgba[0] - 1.).abs() < 0.05 && k.rgba[2] < 0.05), "ccw={ccw}: keeps drawn start red at bottom seam");
        assert!(ip.stops().iter().any(|k| (k.rgba[0] - 0.6).abs() < 0.05 && (k.rgba[2] - 0.8).abs() < 0.05), "ccw={ccw}: keeps drawn end purple at bottom seam");
        snap.choose_snapped_shape(1).unwrap();
        let swapped = snap.engine.document().scene().vector_layer(sl).unwrap().paths().next().unwrap().1.clone();
        assert!(ink_near(&swapped, [420., 225.]).rgba[1] > 0.7, "ccw={ccw}: swap preserves remapped ink");
    }

    let (mut rline, rl) = vector_session();
    rline.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
    rline.dispatch(UiAction::SetColor { rgba: [1., 0., 0., 1.] }).unwrap();
    let rbase = layer_core::StrokeInk::from_brush(rline.engine.configured_brush());
    let mut t = 1_000_000_000u64;
    for i in 0..=20u32 {
        let pt = [500. - f64::from(i) * 15., 240.];
        let ink = (i == 20).then_some(layer_core::StrokeInk { color: blue_lin, flow: 0.25, ..rbase });
        send_line(&mut rline, i as u64 + 1, if i == 0 { PenPhase::Down } else { PenPhase::Move }, pt, t, ink);
        t += 10_000_000;
    }
    rline.snap_held_vector_line(t);
    rline.snap_held_vector_line(t + 550_000_000);
    send_line(&mut rline, 30, PenPhase::Up, [200., 240.], t + 560_000_000, None);
    let snapped_line = rline.engine.document().scene().vector_layer(rl).unwrap().paths().next().unwrap().1.clone();
    assert!(ink_near(&snapped_line, [500., 240.]).rgba[0] > 0.9, "reversed open snap keeps red at right start");
    let end_l = ink_near(&snapped_line, [200., 240.]);
    assert!(end_l.rgba[2] > 0.9 && (end_l.flow - 0.25).abs() < 0.05, "reversed open snap keeps blue/0.25 at left end: {end_l:?}");

    let (mut mir, ml) = vector_session();
    mir.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
    mir.dispatch(UiAction::SetColor { rgba: [1., 0., 0., 1.] }).unwrap();
    let mirror = layer_core::Ruler::new(
        layer_core::authored::PortableId::random(),
        layer_core::RulerGeometry::Symmetry { center: Point { x: 400., y: 300. }, end: Point { x: 400., y: 100. }, mode: layer_core::SymmetryMode::Mirror, sections: 2 },
    );
    mir.layer_edit(mir.engine.document().ruler_edit(vec![mirror]).unwrap()).unwrap();
    let mbase = layer_core::StrokeInk::from_brush(mir.engine.configured_brush());
    send_line(&mut mir, 1, PenPhase::Down, [160., 240.], 10_000_000, None);
    send_line(&mut mir, 2, PenPhase::Move, [220., 240.], 20_000_000, Some(layer_core::StrokeInk { color: green_lin, flow: 0.5, ..mbase }));
    send_line(&mut mir, 3, PenPhase::Up, [280., 240.], 30_000_000, None);
    let ids: Vec<_> = mir.engine.document().scene().vector_layer(ml).unwrap().paths().map(|(_, p)| p.id).collect();
    assert_eq!(ids.len(), 2);
    mir.select_vector_items(ml, ids.into_iter().collect()).unwrap();
    let before_cont = mir.engine.document().scene().vector_layer(ml).unwrap().clone();
    send_line(&mut mir, 10, PenPhase::Down, [280., 240.], 40_000_000, None);
    send_line(&mut mir, 11, PenPhase::Move, [330., 240.], 50_000_000, Some(layer_core::StrokeInk { color: blue_lin, flow: 0.25, ..mbase }));
    send_line(&mut mir, 12, PenPhase::Up, [370., 240.], 60_000_000, None);
    let after_cont = mir.engine.document().scene().vector_layer(ml).unwrap().clone();
    assert_eq!(after_cont.path_count(), 2, "mirrored continuation extends both halves");
    for (_, p) in after_cont.paths() {
        let ip = p.style.strokes().last().unwrap().ink_profile.as_deref().unwrap();
        assert!(ip.validate_for(p.geometry.segment_count()).is_ok());
        assert!(ip.stops().iter().any(|k| k.rgba[2] > 0.9 && (k.flow - 0.25).abs() < 0.05), "mirrored continuation carries new blue/0.25 tail: {:?}", ip.stops());
    }
    invoke(&mut mir, CommandId::Undo);
    assert_eq!(mir.engine.document().scene().vector_layer(ml).unwrap(), &before_cont);

    send_line(&mut mir, 20, PenPhase::Down, [280., 240.], 70_000_000, None);
    send_line(&mut mir, 21, PenPhase::Move, [360., 240.], 80_000_000, Some(layer_core::StrokeInk { color: blue_lin, flow: 0.25, ..mbase }));
    send_line(&mut mir, 22, PenPhase::Up, [420., 240.], 90_000_000, None);
    let joined_cont = mir.engine.document().scene().vector_layer(ml).unwrap().clone();
    assert_eq!(joined_cont.path_count(), 1, "overlapping mirrored translucent continuation joins into one compound path");
    let joined_p = joined_cont.paths().next().unwrap().1;
    assert_eq!(joined_p.geometry.subpaths().len(), 2);
    assert!(joined_p.style.strokes().last().unwrap().ink_profile.as_deref().unwrap().validate_for(joined_p.geometry.segment_count()).is_ok());

    let (mut ds, dl) = vector_session();
    ds.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
    ds.dispatch(UiAction::SetColor { rgba: [1., 0., 0., 1.] }).unwrap();
    ds.dispatch(UiAction::SetToolSetting { id: "opacity".into(), value: 0.4 }).unwrap();
    let dbase = layer_core::StrokeInk::from_brush(ds.engine.configured_brush());
    send_line(&mut ds, 1, PenPhase::Down, [200., 200.], 10_000_000, None);
    ds.sync_vector_line_preview(10_000_000, 10_000_000);
    let prev_rev0 = ds.renderer_mut().vector_preview.as_ref().unwrap().revision;
    send_line(&mut ds, 2, PenPhase::Move, [200., 200.], 20_000_000, Some(layer_core::StrokeInk { color: [0., 1., 0., 0.5], flow: 0.5, ..dbase }));
    ds.sync_vector_line_preview(20_000_000, 20_000_000);
    assert!(ds.renderer_mut().vector_preview.as_ref().unwrap().revision > prev_rev0, "stationary paint change updates preview even with identical samples");
    send_line(&mut ds, 3, PenPhase::Up, [200., 200.], 30_000_000, Some(layer_core::StrokeInk { color: [0., 1., 0., 0.5], flow: 0.5, ..dbase }));
    let dot_path = ds.engine.document().scene().vector_layer(dl).unwrap().paths().next().unwrap().1.clone();
    assert_eq!(dot_path.geometry.segment_count(), 0);
    let dot_st = dot_path.style.strokes().last().unwrap();
    assert!(dot_st.ink_profile.is_none(), "dot folds flow into plain Color");
    let dot_lin = dot_st.paint.rgb().unwrap().linear_in(RgbSpace::Srgb).unwrap();
    assert!((dot_lin[1] - 1.).abs() < 1e-4 && (dot_lin[3] - 0.1).abs() < 1e-4, "dot alpha = 0.5 * 0.4 * 0.5 = 0.1: {dot_lin:?}");
}

#[test]
fn public_vector_live_input_queues_rulers_cancel_transparent_inverted_and_mask() {
    use layer_core::authored::vector::{Anchor, ItemId, Record, VectorObject};
    use layer_core::{Perspective, PerspectivePreset, Ruler, RulerGeometry};

    let pen_pt = |s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, pt: [f64; 2], ts: u64, flags: layer_engine::SampleFlags| {
        let mut e = event(s, seq, phase, 0.9);
        e.timestamp_ns = ts;
        e.flags = flags;
        e.surface_position = surface_at(s, pt);
        s.pen(e);
    };
    let settle_vec = |s: &mut UiSession<Recorder>, start_ns: u64| {
        for i in 0..24 {
            let t = start_ns + i * 16_000_000;
            s.frame(t, t).unwrap();
        }
    };

    {
        let (mut s, layer) = vector_session();
        s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 8. }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.95, 0.1, 0.1, 1.] }).unwrap();
        settle_vec(&mut s, 1_000_000);
        s.renderer_mut().settling = true;
        pen_pt(&mut s, 1, PenPhase::Down, [120., 200.], 10_000_000, layer_engine::SampleFlags::PRIMARY);
        let sz_cid = UiSession::<Recorder>::setting_contact_id(11).unwrap();
        let fl_cid = UiSession::<Recorder>::setting_contact_id(12).unwrap();
        s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(24.), gesture_id: 11 }).unwrap();
        s.dispatch(UiAction::ToolSettingContact { id: "flow".into(), phase: ContactPhase::Down, value: Some(0.4), gesture_id: 12 }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.1, 0.1, 0.95, 1.] }).unwrap();
        pen_pt(&mut s, 2, PenPhase::Move, [240., 200.], 20_000_000, layer_engine::SampleFlags::PRIMARY);
        s.dispatch(ControlInput::cancel(sz_cid)).unwrap();
        pen_pt(&mut s, 3, PenPhase::Move, [340., 200.], 30_000_000, layer_engine::SampleFlags::PRIMARY);
        pen_pt(&mut s, 4, PenPhase::Up, [380., 200.], 40_000_000, layer_engine::SampleFlags::PRIMARY);
        s.dispatch(ControlInput::up(fl_cid, UiAction::ToolSettingContact { id: "flow".into(), phase: ContactPhase::Up, value: Some(0.4), gesture_id: 12 })).unwrap();

        invoke(&mut s, CommandId::Eraser);
        invoke(&mut s, CommandId::EraseWholePaths);
        s.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
        pen_pt(&mut s, 10, PenPhase::Down, [240., 224.], 100_000_000, layer_engine::SampleFlags::PRIMARY);
        s.dispatch(UiAction::SetBrushSize { value: 64. }).unwrap();
        pen_pt(&mut s, 11, PenPhase::Move, [260., 224.], 110_000_000, layer_engine::SampleFlags::PRIMARY);
        pen_pt(&mut s, 12, PenPhase::Up, [280., 224.], 120_000_000, layer_engine::SampleFlags::PRIMARY);

        s.renderer_mut().settling = false;
        settle_vec(&mut s, 200_000_000);
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), 0, "queued line then widened erase removes line");
        invoke(&mut s, CommandId::Undo);
        let drawn = s.engine.document().scene().vector_layer(layer).unwrap().paths().next().unwrap().1.clone();
        let st = drawn.style.strokes().next().unwrap();
        let stops = st.ink_profile.as_deref().unwrap().stops();
        assert!(stops.last().unwrap().rgba[2] > 0.5 && (stops.last().unwrap().flow - 0.4).abs() < 0.06, "line kept color & strength after Size cancel: {stops:?}");
        assert!(st.width > 18., "peak width reflects 24 before Size cancel: {}", st.width);
    }

    {
        let (mut s, layer) = vector_session();
        put_paths(&mut s, layer, vec![make_stroke_path(1, &[Anchor::corner([120., 200.]), Anchor::corner([340., 200.])], 4.)]);
        invoke(&mut s, CommandId::Eraser);
        invoke(&mut s, CommandId::EraseWholePaths);
        s.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
        settle_vec(&mut s, 1_000_000);
        s.renderer_mut().settling = true;
        pen_pt(&mut s, 1, PenPhase::Down, [200., 222.], 10_000_000, layer_engine::SampleFlags::PRIMARY);
        s.dispatch(UiAction::SetBrushSize { value: 60. }).unwrap();
        pen_pt(&mut s, 2, PenPhase::Move, [240., 222.], 20_000_000, layer_engine::SampleFlags::PRIMARY);
        pen_pt(&mut s, 3, PenPhase::Up, [260., 222.], 30_000_000, layer_engine::SampleFlags::PRIMARY);

        invoke(&mut s, CommandId::Brush);
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Monoline as u32 }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 10. }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.95, 0.1, 0.1, 1.] }).unwrap();
        pen_pt(&mut s, 10, PenPhase::Down, [120., 320.], 100_000_000, layer_engine::SampleFlags::PRIMARY);
        s.dispatch(UiAction::SetColor { rgba: [0.1, 0.85, 0.1, 1.] }).unwrap();
        pen_pt(&mut s, 11, PenPhase::Move, [260., 320.], 110_000_000, layer_engine::SampleFlags::PRIMARY);
        pen_pt(&mut s, 12, PenPhase::Up, [320., 320.], 120_000_000, layer_engine::SampleFlags::PRIMARY);

        s.renderer_mut().settling = false;
        settle_vec(&mut s, 200_000_000);
        let vo = s.engine.document().scene().vector_layer(layer).unwrap();
        assert_eq!(vo.path_count(), 1, "erase then line leaves only the new line");
        let p = vo.paths().next().unwrap().1;
        assert_ne!(p.id, ItemId(1));
        assert!(p.style.strokes().next().unwrap().ink_profile.as_deref().unwrap().stops().last().unwrap().rgba[1] > 0.5);
    }

    {
        let (mut s, layer) = vector_session();
        s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 8. }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.95, 0.1, 0.1, 1.] }).unwrap();
        let [w, h] = s.engine.document().composition().size;
        let persp = Perspective::preset(PerspectivePreset::TwoPoint, Point { x: w as f32, y: h as f32 }, None);
        let ruler = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(persp));
        s.layer_edit(s.engine.document().ruler_edit(vec![ruler]).unwrap()).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Perspective } } }).unwrap();
        s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
        s.set_ruler_control("ruler_grid_size", 64., true).unwrap();
        s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGridSnap }).unwrap();
        invoke(&mut s, CommandId::Brush);
        s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
        s.sync_ruler_snapping();
        settle_vec(&mut s, 1_000_000);

        pen_pt(&mut s, 1, PenPhase::Down, [400., 400.], 10_000_000, layer_engine::SampleFlags::PRIMARY);
        s.dispatch(UiAction::SetColor { rgba: [0.1, 0.1, 0.95, 1.] }).unwrap();
        pen_pt(&mut s, 2, PenPhase::Up, [400., 400.], 20_000_000, layer_engine::SampleFlags::PRIMARY);
        settle_vec(&mut s, 30_000_000);
        let dot_vo = s.engine.document().scene().vector_layer(layer).unwrap();
        assert_eq!(dot_vo.path_count(), 1, "grid tap commits delayed dot");
        assert!(dot_vo.paths().next().unwrap().1.style.strokes().next().unwrap().paint.rgb().unwrap().linear_in(layer_core::color::RgbSpace::Srgb).unwrap()[2] > 0.8);
        assert!(s.live_stroke.is_none());

        let plain_ruler = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(persp));
        s.layer_edit(s.engine.document().ruler_edit(vec![plain_ruler]).unwrap()).unwrap();
        s.sync_ruler_snapping();
        s.dispatch(UiAction::SetColor { rgba: [0.95, 0.1, 0.1, 1.] }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 1.0 }).unwrap();
        let unit = s.ruler_unit() as f64;
        let start = [400., 700.];
        pen_pt(&mut s, 10, PenPhase::Down, start, 200_000_000, layer_engine::SampleFlags::PRIMARY);
        pen_pt(&mut s, 11, PenPhase::Move, [start[0] + 10. * unit, start[1] - 3. * unit], 210_000_000, layer_engine::SampleFlags::PRIMARY);
        s.dispatch(UiAction::SetColor { rgba: [0.1, 0.1, 0.95, 1.] }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.7 }).unwrap();
        pen_pt(&mut s, 12, PenPhase::Move, [start[0] + 14. * unit, start[1] - 6. * unit], 220_000_000, layer_engine::SampleFlags::PRIMARY);
        s.dispatch(UiAction::SetColor { rgba: [0.1, 0.9, 0.1, 1.] }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.4 }).unwrap();
        pen_pt(&mut s, 13, PenPhase::Move, [start[0] + 3. * unit, start[1] - 42. * unit], 230_000_000, layer_engine::SampleFlags::PRIMARY);
        pen_pt(&mut s, 14, PenPhase::Move, [start[0], start[1] - 110. * unit], 240_000_000, layer_engine::SampleFlags::PRIMARY);
        pen_pt(&mut s, 15, PenPhase::Up, [start[0], start[1] - 110. * unit], 250_000_000, layer_engine::SampleFlags::PRIMARY);
        settle_vec(&mut s, 260_000_000);
        let vo = s.engine.document().scene().vector_layer(layer).unwrap();
        assert_eq!(vo.path_count(), 2, "perspective redirect commits one redirected path");
        let last = vo.paths().max_by_key(|(_, p)| p.id.0).unwrap().1;
        let hull = last.geometry.hull();
        assert!(hull[3] - hull[1] > 80. * unit && hull[2] - hull[0] < 10. * unit, "redirected onto vertical hook: {hull:?}");
        let ip = last.style.strokes().next().unwrap().ink_profile.as_deref().unwrap();
        let stops = ip.stops();
        assert!(stops[0].rgba[0] > 0.5 && stops[0].flow > 0.95, "start keeps down ink: {stops:?}");
        assert!(stops.iter().any(|st| st.rgba[2] > 0.5 && (st.flow - 0.7).abs() < 0.08), "replayed move keeps recorded ink: {stops:?}");
        assert!(stops.last().unwrap().rgba[1] > 0.5 && (stops.last().unwrap().flow - 0.4).abs() < 0.06, "tail keeps redirected ink: {stops:?}");
        assert!(s.live_stroke.is_none());
    }

    {
        let (mut s, layer) = vector_session();
        let doc = s.engine.document();
        let mut occ = doc.scene().occurrence(layer).unwrap().clone();
        occ.locked = true;
        s.engine.apply_edit(layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&doc.artwork.occurrences, layer, Some(occ)).unwrap())).unwrap();
        pen_pt(&mut s, 1, PenPhase::Down, [120., 200.], 10_000_000, layer_engine::SampleFlags::PRIMARY);
        pen_pt(&mut s, 2, PenPhase::Move, [240., 200.], 20_000_000, layer_engine::SampleFlags::PRIMARY);
        pen_pt(&mut s, 3, PenPhase::Up, [260., 200.], 30_000_000, layer_engine::SampleFlags::PRIMARY);
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), 0);
        assert!(s.live_stroke.is_none());
    }

    {
        let (mut s, layer) = vector_session();
        s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
        put_paths(&mut s, layer, vec![
            make_stroke_path(1, &[Anchor::corner([100., 200.]), Anchor::corner([300., 200.])], 4.),
            make_stroke_path(2, &[Anchor::corner([100., 350.]), Anchor::corner([300., 350.])], 4.),
        ]);
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
        invoke(&mut s, CommandId::EraseWholePaths);
        pen_pt(&mut s, 1, PenPhase::Down, [200., 224.], 10_000_000, layer_engine::SampleFlags::PRIMARY);
        assert_eq!(s.working_write(Some("size"), s.state.brush.preset, false), crate::session::deferred_edits::WorkingWrite::Feeds);
        assert_eq!(s.working_write(Some("flow"), s.state.brush.preset, false), crate::session::deferred_edits::WorkingWrite::Ordinary);
        s.dispatch(UiAction::SetBrushSize { value: 64. }).unwrap();
        pen_pt(&mut s, 2, PenPhase::Move, [220., 224.], 20_000_000, layer_engine::SampleFlags::PRIMARY);
        pen_pt(&mut s, 3, PenPhase::Up, [240., 224.], 30_000_000, layer_engine::SampleFlags::PRIMARY);
        settle_vec(&mut s, 40_000_000);
        let rem1: Vec<_> = s.engine.document().scene().vector_layer(layer).unwrap().paths().map(|(_, p)| p.id.0).collect();
        assert_eq!(rem1, [2], "Transparent widens radius erase under Brush preset ownership");

        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
        let inv = layer_engine::SampleFlags(layer_engine::SampleFlags::PRIMARY.0 | layer_engine::SampleFlags::INVERTED.0);
        pen_pt(&mut s, 10, PenPhase::Down, [200., 374.], 100_000_000, inv);
        assert_eq!(s.working_write(Some("size"), s.state.brush.preset, false), crate::session::deferred_edits::WorkingWrite::Feeds);
        assert_eq!(s.working_write(Some("flow"), s.state.brush.preset, false), crate::session::deferred_edits::WorkingWrite::Ordinary);
        s.dispatch(UiAction::SetBrushSize { value: 64. }).unwrap();
        pen_pt(&mut s, 11, PenPhase::Move, [220., 374.], 110_000_000, inv);
        pen_pt(&mut s, 12, PenPhase::Up, [240., 374.], 120_000_000, inv);
        settle_vec(&mut s, 130_000_000);
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), 0, "inverted pen widens radius erase under Brush preset ownership");
    }

    {
        let (mut s, layer) = vector_session();
        put_paths(&mut s, layer, vec![make_stroke_path(1, &[Anchor::corner([100., 200.]), Anchor::corner([300., 200.])], 4.)]);
        invoke(&mut s, CommandId::Eraser);
        invoke(&mut s, CommandId::EraseToIntersection);
        s.dispatch(UiAction::SetBrushSize { value: 4. }).unwrap();
        pen_pt(&mut s, 1, PenPhase::Down, [200., 240.], 10_000_000, layer_engine::SampleFlags::PRIMARY);
        assert_eq!(s.working_write(Some("size"), s.state.brush.preset, true), crate::session::deferred_edits::WorkingWrite::Ordinary);
        s.dispatch(UiAction::SetBrushSize { value: 120. }).unwrap();
        pen_pt(&mut s, 2, PenPhase::Move, [220., 240.], 20_000_000, layer_engine::SampleFlags::PRIMARY);
        pen_pt(&mut s, 3, PenPhase::Up, [240., 240.], 30_000_000, layer_engine::SampleFlags::PRIMARY);
        settle_vec(&mut s, 40_000_000);
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap().path_count(), 1, "Size leaves ToIntersection unchanged");
    }

    {
        let (mut s, vec_layer) = vector_session();
        layer(&mut s, LayerAction::AddMask { id: occurrence_token(vec_layer), replace: false });
        s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 12. }).unwrap();
        settle_vec(&mut s, 1_000_000);
        s.renderer_mut().recorded_dabs.clear();
        pen_pt(&mut s, 1, PenPhase::Down, [120., 200.], 10_000_000, layer_engine::SampleFlags::PRIMARY);
        s.dispatch(UiAction::SetBrushSize { value: 48. }).unwrap();
        pen_pt(&mut s, 2, PenPhase::Move, [260., 200.], 20_000_000, layer_engine::SampleFlags::PRIMARY);
        pen_pt(&mut s, 3, PenPhase::Up, [300., 200.], 30_000_000, layer_engine::SampleFlags::PRIMARY);
        settle_vec(&mut s, 40_000_000);
        let dabs = &s.renderer_mut().recorded_dabs;
        assert!(dabs.len() >= 2 && dabs.last().unwrap().radii[0] > dabs.first().unwrap().radii[0] * 2.0, "vector-layer mask keeps raster live Size");
        let _ = (Record::End, VectorObject::default());
    }
}

#[test]
fn vector_line_keeps_panel_primary_and_ignores_tip_controls() {
    use layer_core::color::RgbSpace;
    let pen_pt = |s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, pt: [f64; 2], ts: u64| {
        let mut e = event(s, seq, phase, 0.8);
        e.device_id = 1;
        e.timestamp_ns = ts;
        e.surface_position = surface_at(s, pt);
        s.pen(e);
    };
    let settle_vec = |s: &mut UiSession<Recorder>, ts: u64| {
        for i in 0..6 {
            let t = ts + i * 16_000_000;
            s.frame(t, t).unwrap();
        }
    };
    let setup_panel_secondary = |select_bg: bool| {
        let (mut s, layer) = vector_session();
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        let preset = s.state.brush.preset;
        s.try_mutate_session(|m| {
            m.tools.set_override(preset, tool_settings::SECOND_COLOR_SOURCE, f32::from(layer_core::SecondColorSource::ColorPanel as u8), m.localization)?;
            m.tools.set_override(preset, "second_color_mix", 0.5, m.localization)
        }).unwrap();
        s.reconfigure_active_brush().unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 8. }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.95, 0.08, 0.08, 1.] }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.08, 0.08, 0.95, 1.] }).unwrap();
        if !select_bg {
            s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
        }
        settle_vec(&mut s, 1_000_000);
        (s, layer)
    };
    let pick_on_wheel = |s: &mut UiSession<Recorder>, cid_num: u64, point: [f32; 2]| {
        let wheel_id = UiSession::<Recorder>::test_contact_id(cid_num);
        let scope = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(wheel_id));
        for phase in [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up] {
            s.dispatch(UiAction::ScopedColorContact {
                scope,
                phase,
                action: Some(ColorAction::PickWheel { part: ColorWheelPart::Hue, point, size: 160. }),
            }).unwrap();
        }
    };
    let ring_blue = [80.0 - 74.0 * 0.5, 80.0 + 74.0 * 0.866];
    let ring_warm = [80.0 - 74.0 * 0.5, 80.0 - 74.0 * 0.866];

    {
        let (mut s, layer) = setup_panel_secondary(true);
        pen_pt(&mut s, 1, PenPhase::Down, [100., 200.], 10_000_000);
        pen_pt(&mut s, 2, PenPhase::Move, [200., 200.], 20_000_000);
        s.dispatch(UiAction::SetBrushSize { value: 32. }).unwrap();
        pen_pt(&mut s, 3, PenPhase::Move, [300., 200.], 30_000_000);
        pen_pt(&mut s, 4, PenPhase::Up, [380., 200.], 40_000_000);
        settle_vec(&mut s, 50_000_000);
        let check = |path: &layer_core::authored::vector::PathItem, label: &str| {
            let st = path.style.strokes().next().unwrap();
            assert!(st.profile.is_some() && st.width > 24., "{label}: width varies: {}", st.width);
            assert!(st.ink_profile.is_none(), "{label}: no ink profile: {:?}", st.ink_profile);
            let rgb = st.paint.rgb().unwrap().linear_in(RgbSpace::Srgb).unwrap();
            assert!(rgb[0] > 0.7 && rgb[2] < 0.1, "{label}: solid red: {rgb:?}");
        };
        let path = s.engine.document().scene().vector_layer(layer).unwrap().paths().next().unwrap().1.clone();
        check(&path, "before save");
        let reopened = package_roundtrip(s.engine.document());
        let re_layer = reopened.scene().order().iter().copied().find(|h| reopened.scene().vector_layer(*h).is_some()).unwrap();
        let re_path = reopened.scene().vector_layer(re_layer).unwrap().paths().next().unwrap().1;
        assert_eq!(re_path, &path);
        check(re_path, "after reopen");
    }

    {
        let (mut bg, bg_layer) = setup_panel_secondary(true);
        pen_pt(&mut bg, 1, PenPhase::Down, [100., 200.], 10_000_000);
        pen_pt(&mut bg, 2, PenPhase::Move, [200., 200.], 20_000_000);
        let bg_before = bg.state.colors.background;
        pick_on_wheel(&mut bg, 11, ring_warm);
        assert_ne!(bg.state.colors.background, bg_before, "wheel moved Background color");
        pen_pt(&mut bg, 3, PenPhase::Move, [300., 200.], 30_000_000);
        pen_pt(&mut bg, 4, PenPhase::Up, [380., 200.], 40_000_000);
        settle_vec(&mut bg, 50_000_000);
        let bg_st = bg.engine.document().scene().vector_layer(bg_layer).unwrap().paths().next().unwrap().1.style.strokes().next().unwrap();
        assert!(bg_st.ink_profile.is_none(), "wheel on Background keeps no ink profile");
        let bg_rgb = bg_st.paint.rgb().unwrap().linear_in(RgbSpace::Srgb).unwrap();
        assert!(bg_rgb[0] > 0.7 && bg_rgb[1] < 0.1 && bg_rgb[2] < 0.1, "wheel on Background keeps solid red: {bg_rgb:?}");

        let (mut fg, fg_layer) = setup_panel_secondary(false);
        pen_pt(&mut fg, 1, PenPhase::Down, [100., 200.], 10_000_000);
        pen_pt(&mut fg, 2, PenPhase::Move, [200., 200.], 20_000_000);
        pick_on_wheel(&mut fg, 12, ring_blue);
        pen_pt(&mut fg, 3, PenPhase::Move, [300., 200.], 30_000_000);
        pen_pt(&mut fg, 4, PenPhase::Up, [380., 200.], 40_000_000);
        settle_vec(&mut fg, 50_000_000);
        let fg_stops = fg.engine.document().scene().vector_layer(fg_layer).unwrap().paths().next().unwrap().1.style.strokes().next().unwrap().ink_profile.as_deref().unwrap().stops();
        assert!(fg_stops[0].rgba[0] > 0.7 && fg_stops.last().unwrap().rgba[2] > 0.5, "wheel on Foreground changes line color: {fg_stops:?}");
    }

    {
        let draw = |move_tip: bool| {
            let (mut s, layer) = vector_session();
            s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
            s.dispatch(UiAction::SetBrushSize { value: 10. }).unwrap();
            s.dispatch(UiAction::SetColor { rgba: [0.95, 0.1, 0.1, 1.] }).unwrap();
            settle_vec(&mut s, 1_000_000);
            pen_pt(&mut s, 1, PenPhase::Down, [100., 200.], 10_000_000);
            pen_pt(&mut s, 2, PenPhase::Move, [200., 200.], 20_000_000);
            if move_tip {
                s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.4 }).unwrap();
                s.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 0.5 }).unwrap();
            }
            s.dispatch(UiAction::SetColor { rgba: [0.1, 0.1, 0.95, 1.] }).unwrap();
            pen_pt(&mut s, 3, PenPhase::Move, [300., 200.], 30_000_000);
            pen_pt(&mut s, 4, PenPhase::Up, [380., 200.], 40_000_000);
            settle_vec(&mut s, 50_000_000);
            let path = s.engine.document().scene().vector_layer(layer).unwrap().paths().next().unwrap().1.clone();
            (s, layer, path)
        };
        let (_, _, baseline) = draw(false);
        let (mut moved, layer, changed) = draw(true);
        assert_eq!(changed, baseline, "Hardness and Roundness during line leave path and ink identical");
        assert!((moved.engine.configured_brush().hardness - 0.4).abs() < 1e-4);
        assert!((moved.engine.configured_brush().aspect - 2.0).abs() < 1e-4);
        assert!(!moved.engine.configured_brush().draws_vector_lines());
        pen_pt(&mut moved, 10, PenPhase::Down, [100., 300.], 100_000_000);
        pen_pt(&mut moved, 11, PenPhase::Move, [240., 300.], 110_000_000);
        pen_pt(&mut moved, 12, PenPhase::Up, [280., 300.], 120_000_000);
        settle_vec(&mut moved, 130_000_000);
        assert_eq!(moved.engine.document().scene().vector_layer(layer).unwrap().path_count(), 1, "subsequent Down is refused after tip settings changed");
        assert!(moved.state.notice.is_some());
    }
}

#[test]
fn vector_line_hold_snap_pauses_while_line_control_held() {
    use crate::control_offers::EditPlaces;

    let step_frame = |s: &mut UiSession<Recorder>, ms: u64| {
        let t = (1_000 + ms) * 1_000_000;
        s.input_complete_until(t);
        s.frame(t, t).unwrap();
    };
    let pen_at = |s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, pt: [f64; 2], ms: u64| {
        let mut e = event(s, seq, phase, if phase == PenPhase::Up { 0.0 } else { 0.8 });
        e.timestamp_ns = (1_000 + ms) * 1_000_000;
        e.surface_position = surface_at(s, pt);
        s.pen(e);
        step_frame(s, ms);
    };
    let open_line_with = |smoothing: f32| {
        let (mut s, layer) = vector_session();
        s.select_brush(DefaultBrushPreset::Monoline as u32).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: smoothing }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.95, 0.1, 0.1, 1.0] }).unwrap();
        step_frame(&mut s, 0);
        for (i, pt) in [[120., 200.], [180., 200.], [240., 200.], [260., 240.], [260., 280.]].into_iter().enumerate() {
            pen_at(&mut s, i as u64 + 1, if i == 0 { PenPhase::Down } else { PenPhase::Move }, pt, (i as u64 + 1) * 20);
        }
        (s, layer)
    };
    let open_line = || open_line_with(0.0);
    let last_pt = |p: &layer_core::authored::vector::PathItem| p.geometry.subpaths()[0].to_vec().last().unwrap().point();
    let ring_blue = [80.0 - 74.0 * 0.5, 80.0 + 74.0 * 0.866];

    for kind in ["size", "size_drag_then_rest", "strength", "wheel"] {
        let (mut s, layer) = open_line();
        step_frame(&mut s, 250);
        let cid = UiSession::<Recorder>::test_contact_id(501);
        let mut wheel_scope = None;
        match kind {
            "size" | "size_drag_then_rest" => {
                let slider = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
                let init = if kind == "size_drag_then_rest" { Some(28.0) } else { Some(8.0) };
                let act = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: init, gesture_id: 0 };
                assert!(s.dispatch(ControlInput::down(slider, cid, s.state.phone.turn_generation, act)).unwrap().control_admitted);
            }
            "strength" => {
                let slider = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).unwrap().edit;
                let act = UiAction::ToolSettingContact { id: "flow".into(), phase: ContactPhase::Down, value: Some(1.0), gesture_id: 0 };
                assert!(s.dispatch(ControlInput::down(slider, cid, s.state.phone.turn_generation, act)).unwrap().control_admitted);
            }
            _ => {
                let scope = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(cid));
                s.dispatch(UiAction::ScopedColorContact {
                    scope,
                    phase: ContactPhase::Down,
                    action: Some(ColorAction::PickWheel { part: ColorWheelPart::Hue, point: ring_blue, size: 160.0 }),
                }).unwrap();
                wheel_scope = Some(scope);
            }
        }
        for ms in (266..=1050).step_by(16) {
            if ms == 602 {
                match kind {
                    "size" => {
                        let act = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(28.0), gesture_id: 0 };
                        assert!(s.dispatch(ControlInput::moved(cid, act)).unwrap().control_admitted);
                    }
                    "strength" => {
                        let act = UiAction::ToolSettingContact { id: "flow".into(), phase: ContactPhase::Move, value: Some(0.35), gesture_id: 0 };
                        assert!(s.dispatch(ControlInput::moved(cid, act)).unwrap().control_admitted);
                    }
                    "wheel" => {
                        s.dispatch(UiAction::ScopedColorContact {
                            scope: wheel_scope.unwrap(),
                            phase: ContactPhase::Move,
                            action: Some(ColorAction::PickWheel { part: ColorWheelPart::Hue, point: ring_blue, size: 160.0 }),
                        }).unwrap();
                    }
                    _ => {}
                }
            }
            step_frame(&mut s, ms);
        }
        match kind {
            "size" => {
                let act = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: Some(28.0), gesture_id: 0 };
                assert!(s.dispatch(ControlInput::up(cid, act)).unwrap().control_admitted);
            }
            "size_drag_then_rest" => {
                let act = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: None, gesture_id: 0 };
                assert!(s.dispatch(ControlInput::up(cid, act)).unwrap().control_admitted);
            }
            "strength" => {
                let act = UiAction::ToolSettingContact { id: "flow".into(), phase: ContactPhase::Up, value: Some(0.35), gesture_id: 0 };
                assert!(s.dispatch(ControlInput::up(cid, act)).unwrap().control_admitted);
            }
            _ => {
                s.dispatch(UiAction::ScopedColorContact {
                    scope: wheel_scope.unwrap(),
                    phase: ContactPhase::Up,
                    action: Some(ColorAction::PickWheel { part: ColorWheelPart::Hue, point: ring_blue, size: 160.0 }),
                }).unwrap();
            }
        }
        pen_at(&mut s, 10, PenPhase::Move, [263., 280.], 1070);
        for (i, x) in [300., 360., 420.].into_iter().enumerate() {
            pen_at(&mut s, 11 + i as u64, PenPhase::Move, [x, 280.], 1250 + i as u64 * 20);
        }
        pen_at(&mut s, 20, PenPhase::Up, [420., 280.], 1310);
        for i in 1..=6 { step_frame(&mut s, 1310 + i * 16); }

        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        assert_eq!(obj.path_count(), 1, "{kind}: one vector path");
        let path = obj.paths().next().unwrap().1;
        let end = last_pt(path);
        assert!((end[0] - 420.0).abs() < 2.0 && (end[1] - 280.0).abs() < 2.0, "{kind}: line reached [420, 280], got {end:?}");
        let st = path.style.strokes().next().unwrap();
        match kind {
            "size" | "size_drag_then_rest" => assert!(st.width > 20.0 && st.profile.is_some(), "{kind} changed line width: {}", st.width),
            "strength" => assert!(st.ink_profile.as_deref().unwrap().stops().last().unwrap().flow < 0.45, "strength changed line flow"),
            "wheel" => assert!(st.ink_profile.as_deref().unwrap().stops().last().unwrap().rgba[2] > 0.5, "wheel changed line color"),
            _ => {}
        }
    }

    {
        let (mut s, layer) = open_line();
        step_frame(&mut s, 250);
        let sz = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let fl = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).unwrap().edit;
        let (c1, c2) = (UiSession::<Recorder>::test_contact_id(510), UiSession::<Recorder>::test_contact_id(511));
        assert!(s.dispatch(ControlInput::down(sz, c1, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: None, gesture_id: 0 })).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::down(fl, c2, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "flow".into(), phase: ContactPhase::Down, value: None, gesture_id: 0 })).unwrap().control_admitted);
        for ms in (266..=650).step_by(16) { step_frame(&mut s, ms); }
        assert!(s.dispatch(ControlInput::up(c1, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: None, gesture_id: 0 })).unwrap().control_admitted);
        for ms in (666..=1050).step_by(16) { step_frame(&mut s, ms); }
        assert!(s.dispatch(ControlInput::up(c2, UiAction::ToolSettingContact { id: "flow".into(), phase: ContactPhase::Up, value: None, gesture_id: 0 })).unwrap().control_admitted);
        step_frame(&mut s, 1060);
        for ms in (1076..=1540).step_by(16) { step_frame(&mut s, ms); }
        assert!(s.vector_lines.recent_snap.is_none());
        pen_at(&mut s, 30, PenPhase::Move, [262., 280.], 1550);
        step_frame(&mut s, 1560);
        pen_at(&mut s, 31, PenPhase::Move, [420., 280.], 1600);
        pen_at(&mut s, 32, PenPhase::Up, [420., 280.], 1620);
        for i in 1..=6 { step_frame(&mut s, 1620 + i * 16); }
        let path = s.engine.document().scene().vector_layer(layer).unwrap().paths().next().unwrap().1;
        let end = last_pt(path);
        assert!((end[0] - 260.0).abs() < 6.0, "staying still for 0.5 s after release snaps line at [260, 280], got {end:?}");
    }

    {
        let (mut s, layer) = open_line();
        let layer_id = occurrence_token(layer);
        let op_ref = s.test_controls().find_action(
            ControlSurface::LayerProperties,
            &UiAction::Effect { action: EffectAction::LayerOpacity { layer: layer_id, opacity: 0.0 } },
        ).unwrap();
        let cid_op = UiSession::<Recorder>::test_contact_id(520);
        let op_act = |phase, opacity| UiAction::Effect {
            action: EffectAction::Gesture { phase, action: Box::new(EffectAction::LayerOpacity { layer: layer_id, opacity }) },
        };
        step_frame(&mut s, 250);
        let _ = s.dispatch(ControlInput::down(op_ref, cid_op, s.state.phone.turn_generation, op_act(ContactPhase::Down, 0.8)));
        for ms in (266..=850).step_by(16) { step_frame(&mut s, ms); }
        let _ = s.dispatch(ControlInput::up(cid_op, op_act(ContactPhase::Up, 0.8)));
        pen_at(&mut s, 40, PenPhase::Move, [420., 280.], 870);
        pen_at(&mut s, 41, PenPhase::Up, [420., 280.], 890);
        for i in 1..=6 { step_frame(&mut s, 890 + i * 16); }
        let path = s.engine.document().scene().vector_layer(layer).unwrap().paths().next().unwrap().1;
        let end = last_pt(path);
        assert!((end[0] - 260.0).abs() < 6.0, "layer opacity control still snaps at [260, 280], got {end:?}");
    }

    for (setting, expected_place) in [("opacity", EditPlaces::BRUSH), ("hardness", EditPlaces::HARDNESS)] {
        let (mut s, layer) = open_line();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        let ctrl_ref = s.test_controls().find_action(
            ControlSurface::BrushSettings,
            &UiAction::ToolSettingContact { id: setting.into(), phase: ContactPhase::Down, value: Some(0.0), gesture_id: 0 },
        ).unwrap();
        let cid = UiSession::<Recorder>::test_contact_id(530);
        let act = |phase, value| UiAction::ToolSettingContact { id: setting.into(), phase, value, gesture_id: 0 };
        step_frame(&mut s, 250);
        assert!(s.dispatch(ControlInput::down(ctrl_ref, cid, s.state.phone.turn_generation, act(ContactPhase::Down, None))).unwrap().control_admitted);
        assert!(s.held_edits().iter().any(|e| e.places == expected_place), "{setting} is actively held with {expected_place:?}");
        for ms in (266..=850).step_by(16) { step_frame(&mut s, ms); }
        assert!(s.dispatch(ControlInput::up(cid, act(ContactPhase::Up, None))).unwrap().control_admitted);
        pen_at(&mut s, 50, PenPhase::Move, [420., 280.], 870);
        pen_at(&mut s, 51, PenPhase::Up, [420., 280.], 890);
        for i in 1..=6 { step_frame(&mut s, 890 + i * 16); }
        let path = s.engine.document().scene().vector_layer(layer).unwrap().paths().next().unwrap().1;
        let end = last_pt(path);
        assert!((end[0] - 260.0).abs() < 6.0, "held {setting} ({expected_place:?}) does not affect line and still snaps at [260, 280], got {end:?}");
    }

    {
        let (mut s, layer) = open_line();
        step_frame(&mut s, 120);
        step_frame(&mut s, 480);
        let slider = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid = UiSession::<Recorder>::test_contact_id(540);
        assert!(s.dispatch(ControlInput::down(slider, cid, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(8.0), gesture_id: 0 })).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(cid, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(28.0), gesture_id: 0 })).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(cid, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: Some(28.0), gesture_id: 0 })).unwrap().control_admitted);
        step_frame(&mut s, 520);
        step_frame(&mut s, 650);
        pen_at(&mut s, 60, PenPhase::Move, [263., 280.], 660);
        for (i, x) in [300., 360., 420.].into_iter().enumerate() {
            pen_at(&mut s, 61 + i as u64, PenPhase::Move, [x, 280.], 700 + i as u64 * 20);
        }
        pen_at(&mut s, 70, PenPhase::Up, [420., 280.], 760);
        for i in 1..=6 { step_frame(&mut s, 760 + i * 16); }
        let path = s.engine.document().scene().vector_layer(layer).unwrap().paths().next().unwrap().1;
        let end = last_pt(path);
        assert!((end[0] - 420.0).abs() < 2.0 && (end[1] - 280.0).abs() < 2.0, "between-frame drag restarts both hold clocks: {end:?}");
        assert!(path.style.strokes().next().unwrap().width > 20.0, "between-frame drag carries new Size");
    }

    {
        let (mut s, layer) = open_line();
        step_frame(&mut s, 250);
        let slider = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid = UiSession::<Recorder>::test_contact_id(550);
        assert!(s.dispatch(ControlInput::down(slider, cid, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(24.0), gesture_id: 0 })).unwrap().control_admitted);
        s.renderer_mut().settling = true;
        s.dispatch(UiAction::SetBrushOpacity { value: 0.9 }).unwrap();
        let mut up = event(&s, 80, PenPhase::Up, 0.0);
        up.timestamp_ns = 1_300_000_000;
        up.surface_position = surface_at(&s, [260., 280.]);
        s.pen(up);
        assert!(s.has_queued_pen_end(1) && s.vector_lines.active(), "pen Up is queued while line is still active");
        let preview_rev = s.engine.backend().vector_preview.as_ref().map(|p| p.revision);
        assert!(s.dispatch(ControlInput::up(cid, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: Some(24.0), gesture_id: 0 })).unwrap().control_admitted);
        for ms in (316..=1000).step_by(16) { step_frame(&mut s, ms); }
        assert_eq!(s.engine.backend().vector_preview.as_ref().map(|p| p.revision), preview_rev, "queued pen Up must not snap during later frames");
        s.renderer_mut().settling = false;
        for ms in (1016..=1120).step_by(16) { step_frame(&mut s, ms); }
        assert!(!s.vector_lines.active() && s.vector_lines.recent_snap.is_none(), "queued pen Up finishes without snapping");
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        assert_eq!(obj.path_count(), 1);
        let path = obj.paths().next().unwrap().1;
        assert!(path.shape.is_none(), "queued pen Up commits drawn path, not a snapped shape");
    }

    for smoothing in [0.0, 0.1] {
        for held_move_dx in [0.0, 12.0] {
            let (mut s, layer) = open_line_with(smoothing);
            step_frame(&mut s, 250);
            let slider = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
            let cid = UiSession::<Recorder>::test_contact_id(560);
            assert!(s.dispatch(ControlInput::down(slider, cid, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(24.0), gesture_id: 0 })).unwrap().control_admitted);
            let held_x = 260.0 + held_move_dx;
            let mut m1 = event(&s, 90, PenPhase::Move, 0.8);
            m1.timestamp_ns = (1_000 + 630) * 1_000_000;
            m1.surface_position = surface_at(&s, [held_x, 280.]);
            s.pen(m1);
            assert!(s.dispatch(ControlInput::up(cid, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: Some(24.0), gesture_id: 0 })).unwrap().control_admitted);
            let mut m2 = event(&s, 91, PenPhase::Move, 0.8);
            m2.timestamp_ns = (1_000 + 1417) * 1_000_000;
            m2.surface_position = surface_at(&s, [held_x + 3.0, 280.]);
            s.pen(m2);
            step_frame(&mut s, 1417);
            for (i, x) in [320., 370., 420.].into_iter().enumerate() {
                pen_at(&mut s, 92 + i as u64, PenPhase::Move, [x, 280.], 1440 + i as u64 * 20);
            }
            pen_at(&mut s, 98, PenPhase::Up, [420., 280.], 1500);
            for i in 1..=6 { step_frame(&mut s, 1500 + i * 16); }
            let path = s.engine.document().scene().vector_layer(layer).unwrap().paths().next().unwrap().1;
            let end = last_pt(path);
            assert!((end[0] - 420.0).abs() < 2.0 && (end[1] - 280.0).abs() < 2.0, "smoothing={smoothing} dx={held_move_dx}: held Move then release without frame must not snap, got {end:?}");
            assert!(path.shape.is_none(), "smoothing={smoothing} dx={held_move_dx}: committed drawn path, not a snapped shape");
        }
    }
}
