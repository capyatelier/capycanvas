use layer_core::authored::{text::StepOp, vector::map::PlaneMap};

fn shaped_text(s: &UiSession<Recorder>) -> TextItem {
    let (layer, item, ..) = saved_texts(s).remove(0);
    s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().clone()
}
fn finished_text(words: &str, flow: TextFlow) -> UiSession<Recorder> {
    let mut s = typing_session();
    start_text(&mut s);
    text(&mut s, TextAction::Look { look: TextLook::Size(60.) });
    text(&mut s, TextAction::Look { look: TextLook::Flow(flow) });
    write(&mut s, words);
    text(&mut s, TextAction::Done);
    s
}
fn shape(s: &mut UiSession<Recorder>, action: TextShapeAction) {
    let id = s.text_shape.as_ref().expect("Bend or Distort is open").id;
    s.dispatch(UiAction::TextShape { id, action }).unwrap();
}
fn set_bend(s: &mut UiSession<Recorder>, value: f32) { s.dispatch(UiAction::SetToolSetting { id: "text_bend".into(), value }).unwrap(); }
fn shape_bar(s: &mut UiSession<Recorder>) -> Vec<CanvasBarItem> {
    s.update_settings_bar();
    let bar = s.state.settings_bar.as_ref().expect("the bar of the try");
    bar.items.iter().chain(&bar.completion).cloned().collect()
}
fn shape_bar_ids(s: &mut UiSession<Recorder>) -> Vec<String> {
    shape_bar(s).iter().map(|item| item.setting.as_ref().map_or_else(String::new, |setting| setting.id.to_string())).collect()
}
fn bend_of(text: &TextItem) -> Option<(u8, bool, f64)> {
    match text.bend()? { StepOp::Bend { style, vertical, bend, .. } => Some((*style, *vertical, *bend)), _ => None }
}
fn tried(s: &UiSession<Recorder>) -> TextItem {
    assert!(s.engine.has_scene_preview(), "the try is shown");
    let (layer, item, ..) = saved_texts(s).remove(0);
    s.text_shape.as_ref().unwrap().candidate.scene().vector_layer(layer).unwrap().text_item(item).unwrap().clone()
}
fn shape_handles(s: &UiSession<Recorder>) -> Vec<[f64; 2]> {
    s.text_shape_handles().into_iter().map(|at| s.pointer64(at.map(|v| v * s.surface_scale()))).collect()
}
fn pull_handle(s: &mut UiSession<Recorder>, index: usize, by: [f64; 2]) -> Vec<[f64; 2]> {
    let [x, y] = shape_handles(s)[index];
    let (from, to) = (surface_at(s, [x, y]), surface_at(s, [x + by[0], y + by[1]]));
    filter_handles_tests::drag_pointer(s, 40, PointerKind::Pen, [from.x, from.y], [to.x, to.y], ContactPhase::Up);
    shape_handles(s)
}
fn same_spot(a: [f64; 2], b: [f64; 2]) -> bool { (a[0] - b[0]).hypot(a[1] - b[1]) < 1.5 }

#[test]
fn bending_a_text_is_tried_first_and_kept_as_one_step() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let (before, steps) = (s.engine.document().clone(), s.engine.undo_len());
    let offered = |s: &UiSession<Recorder>, command| s.state.canvas_bar.as_ref().unwrap().items.iter().any(|item| matches!(&item.option, ToolOption::Action { state, .. } if state.id == command && state.enabled));
    assert!(offered(&s, CommandId::BendText) && offered(&s, CommandId::DistortText), "the bar of a selected text has both");
    invoke(&mut s, CommandId::BendText);
    assert_eq!(shape_bar_ids(&mut s), ["text-shape", "text-bend-style", "text_bend", "text-bend-reset", "text-shape-cancel", "text-shape-apply"]);
    let opened = tried(&s);
    assert_eq!(bend_of(&opened).map(|(style, down, _)| (style, down)), Some((1, false)), "it opens as an arc");
    assert!(s.engine.document() == &before, "a try leaves the drawing as it is");
    shape(&mut s, TextShapeAction::Style { style: 8 });
    set_bend(&mut s, 0.42);
    assert_eq!(bend_of(&tried(&s)), Some((8, false, 0.42)));
    shape(&mut s, TextShapeAction::Apply);
    assert_eq!((bend_of(&shaped_text(&s)), saved_words(&s)), (Some((8, false, 0.42)), vec!["Sea house".to_owned()]));
    assert!(s.text_shape.is_none() && !s.engine.has_scene_preview());
    assert_eq!(s.engine.undo_len(), steps + 1);
    let bent = shaped_text(&s);
    invoke(&mut s, CommandId::Undo);
    assert!(shaped_text(&s).bend().is_none());
    invoke(&mut s, CommandId::Redo);
    assert!(shaped_text(&s) == bent);
}

#[test]
fn cancel_escape_and_an_untouched_try_leave_no_trace() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let (before, steps) = (s.engine.document().clone(), s.engine.undo_len());
    invoke(&mut s, CommandId::BendText);
    pull_handle(&mut s, 0, [0., -30.]);
    shape(&mut s, TextShapeAction::Cancel);
    assert!(s.text_shape.is_none() && !s.engine.has_scene_preview() && s.engine.document() == &before);
    invoke(&mut s, CommandId::DistortText);
    pull_handle(&mut s, 2, [40., 30.]);
    escape(&mut s);
    assert!(s.text_shape.is_none() && s.engine.document() == &before);
    invoke(&mut s, CommandId::DistortText);
    shape(&mut s, TextShapeAction::Apply);
    invoke(&mut s, CommandId::BendText);
    set_bend(&mut s, 0.);
    shape(&mut s, TextShapeAction::Apply);
    assert!(s.engine.undo_len() == steps && s.engine.document() == &before, "nothing changed, so there is nothing to undo");
}

#[test]
fn the_grip_and_the_slider_move_together_and_stop_before_letters_fold() {
    for (flow, down) in [(TextFlow::Horizontal, false), (TextFlow::Vertical, true)] {
        let mut s = finished_text("Sea\nhouse", flow);
        invoke(&mut s, CommandId::BendText);
        for style in 1..=layer_core::authored::vector::BEND_STYLES {
            shape(&mut s, TextShapeAction::Style { style });
            shape(&mut s, TextShapeAction::Down { down });
            set_bend(&mut s, 0.);
            let start = shape_handles(&s)[0];
            let slider = s.text_bend_setting().unwrap().numeric;
            set_bend(&mut s, (slider.max as f32 * 0.5 * 100.).round() / 100.);
            let (half, amount) = (shape_handles(&s)[0], bend_of(&tried(&s)).unwrap().2);
            assert!(!same_spot(start, half), "style {style} moves its grip");
            set_bend(&mut s, 0.);
            let pulled = pull_handle(&mut s, 0, [half[0] - start[0], half[1] - start[1]]);
            assert!(same_spot(pulled[0], half) && (bend_of(&tried(&s)).unwrap().2 - amount).abs() < 0.021, "style {style}: the bend follows the grip");
            for far in [40., -40.] {
                pull_handle(&mut s, 0, [(half[0] - start[0]) * far, (half[1] - start[1]) * far]);
                let bend = bend_of(&tried(&s)).unwrap().2;
                assert!(bend >= slider.min - 1e-9 && bend <= slider.max + 1e-9, "style {style} stops at {bend}");
            }
        }
    }
}

#[test]
fn distort_moves_one_corner_or_mirrors_it_and_resets() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    invoke(&mut s, CommandId::DistortText);
    assert_eq!(shape_bar_ids(&mut s), ["text-shape", "text-perspective", "text-corners-reset", "text-shape-cancel", "text-shape-apply"], "no guide, so nothing to snap to");
    let mirrored = s.command(CommandId::TransformPerspective);
    assert!(mirrored.enabled);
    if mirrored.selected { invoke(&mut s, CommandId::TransformPerspective); }
    let start = shape_handles(&s);
    let free = pull_handle(&mut s, 1, [30., -24.]);
    assert!(same_spot(free[1], [start[1][0] + 30., start[1][1] - 24.]) && [0, 2, 3].iter().all(|&i| same_spot(free[i], start[i])), "{start:?} {free:?}");
    let before = free.clone();
    let folded = pull_handle(&mut s, 1, [-900., 700.]);
    let turn = |c: &[[f64; 2]], i: usize| { let (a, b, d) = (c[i], c[(i + 1) % 4], c[(i + 2) % 4]); (b[0] - a[0]) * (d[1] - b[1]) - (b[1] - a[1]) * (d[0] - b[0]) };
    assert!((0..4).all(|i| turn(&folded, i) > 0.), "the corners never cross: {before:?} {folded:?}");
    shape(&mut s, TextShapeAction::Reset);
    assert!(shape_handles(&s).iter().zip(&start).all(|(a, b)| same_spot(*a, *b)));
    assert!(tried(&s).steps.is_none());
    invoke(&mut s, CommandId::TransformPerspective);
    let mirror = pull_handle(&mut s, 1, [4., -30.]);
    assert!(same_spot(mirror[1], [start[1][0], start[1][1] - 30.]) && same_spot(mirror[2], [start[2][0], start[2][1] + 30.]) && same_spot(mirror[0], start[0]), "{start:?} {mirror:?}");
    shape(&mut s, TextShapeAction::Bend);
    assert_eq!(bend_of(&tried(&s)), None, "a look at Bend changes nothing");
    set_bend(&mut s, 0.3);
    shape(&mut s, TextShapeAction::Apply);
    let kept = shaped_text(&s);
    assert!(kept.bend().is_some() && kept.corners().is_some());
    invoke(&mut s, CommandId::Undo);
    assert!(shaped_text(&s).steps.is_none(), "one step for both");
}

#[test]
fn corners_land_on_a_wall_of_the_guide_only_while_snap_is_on() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let guide = setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    let (layer, item, ..) = saved_texts(&s).remove(0);
    s.layer_action(LayerAction::SelectContent { id: occurrence_token(layer) }).unwrap();
    s.select_vector_items(layer, std::collections::BTreeSet::from([item])).unwrap();
    invoke(&mut s, CommandId::Move);
    if !s.command(CommandId::SnapRulers).selected { invoke(&mut s, CommandId::SnapRulers); }
    let before = s.engine.document().clone();
    invoke(&mut s, CommandId::DistortText);
    assert!(shape_bar_ids(&mut s).contains(&"text-snap".to_owned()));
    let start = shape_handles(&s);
    let landed = pull_handle(&mut s, 2, [30., 26.]);
    assert!(same_spot(landed[0], start[0]) && same_spot(landed[2], [start[2][0] + 30., start[2][1] + 26.]), "the pulled corner stays under the pointer: {start:?} {landed:?}");
    let points: Vec<[f64; 2]> = guide.targets().iter().filter_map(|target| match target { layer_core::PerspectiveTarget::Point(at) => Some([f64::from(at.x), f64::from(at.y)]), _ => None }).collect();
    assert_eq!(points.len(), 2);
    for (from, to) in (0..4).map(|i| (landed[i], landed[(i + 1) % 4])) {
        let (along, length) = ([to[0] - from[0], to[1] - from[1]], (to[0] - from[0]).hypot(to[1] - from[1]));
        let misses = |at: &[f64; 2]| (along[0] * (at[1] - from[1]) - along[1] * (at[0] - from[0])).abs() / length / (at[0] - from[0]).hypot(at[1] - from[1]);
        assert!(along[0].abs() < length * 0.01 || points.iter().any(|at| misses(at) < 0.01), "every side runs to a point of the guide or upright: {landed:?}");
    }
    shape(&mut s, TextShapeAction::Cancel);
    assert!(s.engine.document() == &before);
    invoke(&mut s, CommandId::SnapRulers);
    invoke(&mut s, CommandId::DistortText);
    if s.command(CommandId::TransformPerspective).selected { invoke(&mut s, CommandId::TransformPerspective); }
    let free = pull_handle(&mut s, 2, [30., 26.]);
    assert!([0, 1, 3].iter().all(|&i| same_spot(free[i], start[i])), "without Snap the other corners stay");
}

#[test]
fn a_text_without_its_font_bends_and_one_on_a_locked_layer_says_why() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let (_, _, story, result) = saved_texts(&s).remove(0);
    let missing = Story { fonts: [FontDescriptor::new(vec!["Font Nobody Has".into()])].into(), ..(*story).clone() };
    let (object, item) = TextObject::default().with_text(&missing, &TextFrame::point(), &result, &[], TextPlace([1., 0., 0., 1., 80., 90.])).unwrap();
    let first = saved_texts(&s)[0].0;
    s.new_vector_layer(object, "Sign".into()).unwrap();
    s.layer_action(LayerAction::Delete { id: occurrence_token(first) }).unwrap();
    let layer = saved_texts(&s)[0].0;
    s.layer_action(LayerAction::SelectContent { id: occurrence_token(layer) }).unwrap();
    s.select_vector_items(layer, std::collections::BTreeSet::from([item])).unwrap();
    invoke(&mut s, CommandId::Move);
    invoke(&mut s, CommandId::BendText);
    set_bend(&mut s, -0.2);
    shape(&mut s, TextShapeAction::Apply);
    let bent = shaped_text(&s);
    assert_eq!(bend_of(&bent), Some((1, false, -0.2)));
    assert!(saved_texts(&s)[0].3 == result, "the letters are the ones that were saved");
    s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: occurrence_token(layer), value: true } }).unwrap();
    let locked = s.command(CommandId::BendText);
    assert!(!locked.enabled && locked.disabled_reason.as_deref().is_some_and(|reason| reason.contains("locked")));
}

fn drawn_at(s: &UiSession<Recorder>, at: [f64; 2]) -> [f64; 2] {
    let (layer, item, ..) = saved_texts(s).remove(0);
    let scene = s.engine.document().scene();
    let ([ox, oy], object) = (scene.occurrence_offset64(layer), scene.vector_layer(layer).unwrap());
    let text = object.text_item(item).unwrap();
    let bent = text.maps().iter().try_fold(at, |at, map| map.map(at)).unwrap();
    let [x, y] = object.outer_placement(item).unwrap().compose(text.placement).map(bent);
    [x + ox, y + oy]
}
fn letter_on_canvas(s: &UiSession<Recorder>, letter: usize) -> [f64; 2] {
    let cluster = saved_texts(s)[0].3.clusters[letter].clone();
    drawn_at(s, [cluster.origin[0] + cluster.advance[0] * 0.2, cluster.origin[1] - 6.])
}
fn wall_on_canvas(s: &UiSession<Recorder>) -> [[f64; 2]; 4] {
    let text = shaped_text(s);
    let Some(StepOp::Perspective { rect: [x, y, w, h], .. }) = text.steps.as_ref().unwrap().entries.iter().find_map(|entry| match entry {
        layer_core::authored::text::StepEntry::Map { op, .. } if matches!(**op, StepOp::Perspective { .. }) => Some((**op).clone()),
        _ => None,
    }) else { panic!("no wall") };
    [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|at| drawn_at(s, at))
}

#[test]
fn typing_inside_bent_words_finds_the_letters_and_the_bend_follows() {
    for (flow, down) in [(TextFlow::Horizontal, false), (TextFlow::Vertical, true)] {
        let mut s = finished_text("Sea house", flow);
        invoke(&mut s, CommandId::BendText);
        shape(&mut s, TextShapeAction::Down { down });
        set_bend(&mut s, 0.5);
        shape(&mut s, TextShapeAction::Apply);
        let before = shaped_text(&s);
        let Some(StepOp::Bend { rect: was, .. }) = before.bend().cloned() else { panic!("no bend") };
        invoke(&mut s, CommandId::Text);
        let at = letter_on_canvas(&s, 4);
        click_text(&mut s, 60, at);
        assert_eq!(typed(&s), ("Sea house".to_owned(), [4, 4]), "{flow:?}: the caret lands in front of the bent letter");
        let to_logical = s.document_to_logical();
        let near = to_logical(layer_core::Point { x: at[0] as f32, y: at[1] as f32 });
        let [x, y, w, h] = s.state.text_typing.as_ref().unwrap().caret_rect;
        assert!((x + w * 0.5 - near[0]).hypot(y + h * 0.5 - near[1]) < 40., "{flow:?}: the caret is drawn there");
        write(&mut s, "big ");
        assert_eq!(saved_words(&s), ["Sea big house"]);
        let after = shaped_text(&s);
        let Some(StepOp::Bend { rect: now, .. }) = after.bend().cloned() else { panic!("no bend") };
        assert!(bend_of(&after) == bend_of(&before) && now[2 + usize::from(down)] > was[2 + usize::from(down)] + 30., "{flow:?}: {was:?} {now:?}");
        invoke(&mut s, CommandId::Undo);
        assert!(shaped_text(&s) == before);
    }
}

#[test]
fn the_caret_waits_at_the_horizon_while_the_words_go_on() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    s.set_viewport([1000., 700.], [1000, 700]).unwrap();
    invoke(&mut s, CommandId::DistortText);
    if !s.command(CommandId::TransformPerspective).selected { invoke(&mut s, CommandId::TransformPerspective); }
    pull_handle(&mut s, 1, [0., -60.]);
    shape(&mut s, TextShapeAction::Apply);
    let text = shaped_text(&s);
    let [PlaneMap::Perspective(plane)] = text.maps()[..] else { panic!("no wall") };
    let [across, .., slope, down, start] = plane.matrix;
    assert_eq!(down, 0.);
    let edge = text.placement.0[4] + across * (plane.least - start) / slope / plane.least;
    invoke(&mut s, CommandId::Text);
    let at = letter_on_canvas(&s, 4);
    click_text(&mut s, 60, at);
    step(&mut s, TextMove::End, TextSpan::Line, false);
    let before = s.state.camera.translation;
    let mut waited = 0;
    for _ in 0..12 {
        write(&mut s, "e");
        let last = saved_texts(&s)[0].3.clusters.last().map(|last| last.origin[0] + last.advance[0]).unwrap();
        let mut segments = Vec::new();
        s.append_text_overlay(&mut segments);
        let drawn: Vec<_> = segments.iter().filter(|segment| segment.marker == 1.).map(|segment| (segment.from, segment.to)).collect();
        let [([x, top], [x1, bottom])] = drawn[..] else { panic!("one caret: {drawn:?}") };
        assert_eq!(s.state.text_typing.as_ref().unwrap().caret_rect, [x, top, 1., bottom - top], "the input method is told the same place");
        assert!(x == x1 && bottom > top && s.state.camera.translation[0] <= before[0], "the page follows the caret");
        if plane.weight([last, 0.]) >= plane.least { continue; }
        waited += 1;
        let [wanted, _] = s.document_to_logical()(layer_core::Point { x: edge as f32, y: 0. });
        assert!((x - wanted).abs() < 0.1, "{last}: {x} {wanted}");
    }
    assert!(waited > 3);
}

fn as_picture(s: &mut UiSession<Recorder>, frame: TextFrame, area: [f64; 4]) {
    let (layer, item, story, result) = saved_texts(s).remove(0);
    let text = shaped_text(s);
    let mut picture = (*result).clone();
    picture.playback.stamp.mode = layer_core::authored::text::ResultMode::SourcePixels;
    for letter in &mut picture.playback.instances { (letter.glyph, letter.cluster) = (None, None); }
    (picture.fragments, picture.clusters, picture.faces) = Default::default();
    let (object, new) = TextObject::default().with_text(&story, &frame, &picture, &[], text.placement).unwrap();
    let bend = StepOp::Bend { style: 1, vertical: false, bend: 0.5, hd: 0., vd: 0., rect: area };
    let steps = layer_core::authored::text::StepList::new([layer_core::authored::text::StepEntry::Map { op: Arc::new(bend), unknown: None }, layer_core::authored::text::StepEntry::Contents { unknown: None }].into());
    let object = object.set_item_steps(new, Some(Arc::new(steps))).unwrap();
    let outer = s.engine.document().scene().vector_layer(layer).unwrap().outer_placement(item).unwrap();
    assert_eq!(outer, TextPlace::default());
    let edit = s.engine.document().vector_object_edit(layer, object).unwrap();
    s.layer_edit(edit).unwrap();
}
fn area_of(s: &UiSession<Recorder>) -> [f64; 4] {
    let Some(StepOp::Bend { rect, .. }) = shaped_text(s).bend().cloned() else { panic!("no bend") };
    rect
}
fn closely(a: [f64; 4], b: [f64; 4]) -> bool { a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6) }

#[test]
fn an_imported_bend_grows_with_its_words() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let long = saved_texts(&s)[0].3.clusters.last().map(|last| last.origin[0] + last.advance[0]).unwrap();
    let area = [-6., -47., long + 9., 52.];
    as_picture(&mut s, TextFrame::point(), area);
    let before = shaped_text(&s);
    let (layer, item, ..) = saved_texts(&s).remove(0);
    s.edit_text(layer, item, None).unwrap();
    lay_out(&mut s);
    assert!(shaped_text(&s) == before, "opening it changes nothing");
    write(&mut s, "s");
    let typed = saved_texts(&s)[0].3.clusters.last().map(|last| last.origin[0] + last.advance[0]).unwrap();
    let share = typed / long;
    assert!(share > 1.05, "{long} {typed}");
    assert!(closely(area_of(&s), [-6. * share, -47., (long + 9.) * share, 52.]), "{area:?} {:?}", area_of(&s));
    invoke(&mut s, CommandId::Undo);
    assert!(shaped_text(&s) == before);
    text(&mut s, TextAction::SelectAll);
    text(&mut s, TextAction::Look { look: TextLook::Size(120.) });
    assert!(closely(area_of(&s), area.map(|v| v * 2.)), "{:?}", area_of(&s));
    text(&mut s, TextAction::Look { look: TextLook::Size(60.) });
    assert!(closely(area_of(&s), area), "{:?}", area_of(&s));
}

#[test]
fn a_size_from_properties_grows_an_imported_bend_with_its_words() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let long = saved_texts(&s)[0].3.clusters.last().map(|last| last.origin[0] + last.advance[0]).unwrap();
    let area = [-6., -47., long + 9., 52.];
    as_picture(&mut s, TextFrame::point(), area);
    s.refresh_document();
    let (before, layer, steps) = (shaped_text(&s), saved_texts(&s)[0].0, s.engine.undo_len());
    let size = |s: &mut UiSession<Recorder>, phase: Option<ContactPhase>, size: f32| {
        let set = EffectAction::Set { layer: occurrence_token(layer), key: "text_size".into(), value: layer_core::EffectValue::Number(size) };
        let action = phase.map_or(set.clone(), |phase| EffectAction::Gesture { phase, action: Box::new(set) });
        s.dispatch(UiAction::Effect { action }).unwrap();
        lay_out(s);
    };
    let grown = |s: &UiSession<Recorder>, by: f64| assert!(closely(area_of(s), area.map(|v| v * by)), "{by}: {area:?} {:?}", area_of(s));

    size(&mut s, None, 120.);
    grown(&s, 2.);
    assert_eq!(s.engine.undo_len(), steps + 1);
    invoke(&mut s, CommandId::Undo);
    assert!(shaped_text(&s) == before, "undo brings the picture and its bend back");

    size(&mut s, Some(ContactPhase::Down), 90.);
    grown(&s, 1.5);
    size(&mut s, Some(ContactPhase::Move), 30.);
    grown(&s, 0.5);
    size(&mut s, Some(ContactPhase::Cancel), 30.);
    assert!(shaped_text(&s) == before, "leaving the slider brings them back too");

    size(&mut s, Some(ContactPhase::Down), 90.);
    size(&mut s, Some(ContactPhase::Move), 30.);
    size(&mut s, Some(ContactPhase::Up), 120.);
    grown(&s, 2.);
    assert_eq!(s.engine.undo_len(), steps + 1, "a drag of the slider is one step");
    invoke(&mut s, CommandId::Undo);
    assert!(shaped_text(&s) == before);
}

#[test]
fn a_click_on_an_imported_bend_finds_the_letter_before_anything_is_typed() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let clusters = saved_texts(&s)[0].3.clusters.clone();
    let long = clusters.last().map(|last| last.origin[0] + last.advance[0]).unwrap();
    as_picture(&mut s, TextFrame::point(), [-6., -47., long + 9., 52.]);
    let (layer, item, ..) = saved_texts(&s).remove(0);
    let picture = shaped_text(&s);
    for (press, letter) in [1, 4, 7].into_iter().enumerate() {
        let under = |[x, y]: [f64; 2]| picture.placement.map(picture.maps_under_picture().unwrap().iter().try_fold([x, y], |at, map| map.map(at)).unwrap());
        let [x, y] = clusters[letter].origin;
        let at = under([x + clusters[letter].advance[0] * 0.2, y - 12.]);
        assert!(far_apart(at, picture.placement.map([x, y - 12.])), "the letters are bent away from their line");
        if press == 0 { s.edit_text(layer, item, Some(at)).unwrap(); lay_out(&mut s); } else { click_text(&mut s, 100 + 1000 * press as u64, at); }
        assert_eq!(typed(&s).1, [letter as u32; 2]);
        assert!(caret_stands_at(&s, at), "{letter}: {at:?} {:?}", s.state.text_typing.as_ref().unwrap().caret_rect);
        assert!(shaped_text(&s) == picture);
    }
}
#[test]
fn an_opened_picture_shows_the_words_the_caret_stands_in_until_it_closes() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let long = saved_texts(&s)[0].3.clusters.last().map(|last| last.origin[0] + last.advance[0]).unwrap();
    as_picture(&mut s, TextFrame::point(), [-6., -47., long + 9., 52.]);
    let (layer, item, ..) = saved_texts(&s).remove(0);
    let (before, steps) = (s.engine.document().artwork.clone(), s.engine.undo_len());
    let mut now = 100;
    let mut drawn = std::collections::BTreeMap::new();
    let mut shows_lines = |s: &mut UiSession<Recorder>| {
        now += 10;
        s.frame(now, now).unwrap();
        let scene = s.engine.backend().frame_scene.as_ref().unwrap();
        let shown = scene.view().vector_layer(layer).unwrap().text_item(item).unwrap().clone();
        let TextState::Editable { story, result: Some(result), .. } = shown.state() else { panic!("no words") };
        let known = drawn.entry(scene.revision).or_insert_with(|| shown.clone());
        assert!(*known == shown, "two pictures share revision {}", scene.revision);
        (story.text.to_string(), !result.clusters.is_empty(), s.engine.has_scene_preview())
    };
    let picture = ("Sea house".to_string(), false, false);
    let words = ("Sea house".to_string(), true, true);
    assert_eq!(shows_lines(&mut s), picture);

    s.edit_text(layer, item, None).unwrap();
    assert_eq!(shows_lines(&mut s), picture, "until the words are laid out");
    lay_out(&mut s);
    assert_eq!(shows_lines(&mut s), words);
    assert!(s.engine.document().artwork == before && s.engine.undo_len() == steps, "nothing is written");

    write(&mut s, "s");
    assert_eq!(shows_lines(&mut s), ("Sea houses".to_string(), true, false));
    invoke(&mut s, CommandId::Undo);
    assert_eq!(shows_lines(&mut s), words);
    assert!(s.engine.document().artwork == before);

    text(&mut s, TextAction::Done);
    assert_eq!(shows_lines(&mut s), picture);
    assert!(s.engine.document().artwork == before && s.engine.undo_len() == steps);
}

#[test]
fn bend_and_distort_start_from_the_words_of_a_picture_and_cancel_brings_it_back() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let long = saved_texts(&s)[0].3.clusters.last().map(|last| last.origin[0] + last.advance[0]).unwrap();
    let area = [-6., -47., long + 9., 52.];
    as_picture(&mut s, TextFrame::point(), area);
    let (layer, item, ..) = saved_texts(&s).remove(0);
    let select = |s: &mut UiSession<Recorder>| {
        s.select_vector_items(layer, [item].into()).unwrap();
        s.refresh_document();
        s.refresh_commands();
    };
    let lines = |text: &TextItem| matches!(text.state(), TextState::Editable { result: Some(result), .. } if !result.clusters.is_empty());
    select(&mut s);
    let (before, steps) = (s.engine.document().artwork.clone(), s.engine.undo_len());
    let untouched = |s: &UiSession<Recorder>| s.engine.document().artwork == before && s.engine.undo_len() == steps;
    for command in [CommandId::BendText, CommandId::DistortText] {
        assert!(s.command(command).enabled, "{command:?}");
        for end in [TextShapeAction::Cancel, TextShapeAction::Apply] {
            invoke(&mut s, command);
            assert!(s.text_shape.is_none(), "the words are laid out off the screen's thread");
            lay_out(&mut s);
            let words = tried(&s);
            assert!(lines(&words) && bend_of(&words) == Some((1, false, 0.5)) && untouched(&s));
            shape(&mut s, end);
            assert!(s.text_shape.is_none() && !s.engine.has_scene_preview() && untouched(&s), "{command:?} {end:?}");
        }
    }

    type Happens<'a> = &'a dyn Fn(&mut UiSession<Recorder>);
    let meanwhile: [Happens; 3] = [
        &|s| { invoke(s, CommandId::Undo); },
        &|s| { s.select_vector_items(layer, [].into()).unwrap(); },
        &|s| {
            let picture = shaped_text(s);
            let on_a_letter = picture.maps_under_picture().unwrap().iter().try_fold([long / 2., -12.], |at, map| map.map(at)).unwrap();
            let point = surface_at(s, picture.placement.map(on_a_letter));
            press(s, 400, &[point]);
            assert!(s.require_document_idle().is_err() && s.selected_text() == Some((layer, item)));
        },
    ];
    invoke(&mut s, CommandId::Move);
    select(&mut s);
    for happens in meanwhile {
        invoke(&mut s, CommandId::BendText);
        happens(&mut s);
        lay_out(&mut s);
        assert!(s.text_shape.is_none() && !s.text_edits.has_pending() && !s.engine.has_scene_preview() && untouched(&s));
        let up = event(&s, 500, PenPhase::Cancel, 0.);
        s.pen(up);
        select(&mut s);
    }
    invoke(&mut s, CommandId::BendText);
    invoke(&mut s, CommandId::DistortText);
    lay_out(&mut s);
    assert_eq!(shape_handles(&s).len(), 4, "the last press counts");
    shape(&mut s, TextShapeAction::Cancel);

    invoke(&mut s, CommandId::BendText);
    lay_out(&mut s);
    set_bend(&mut s, 0.2);
    shape(&mut s, TextShapeAction::Apply);
    let bent = shaped_text(&s);
    assert!(lines(&bent) && bend_of(&bent) == Some((1, false, 0.2)) && s.engine.undo_len() == steps + 1);
    invoke(&mut s, CommandId::Undo);
    assert!(s.engine.document().artwork == before);

    invoke(&mut s, CommandId::BendText);
    let size = EffectAction::Set { layer: occurrence_token(layer), key: "text_size".into(), value: layer_core::EffectValue::Number(120.) };
    s.dispatch(UiAction::Effect { action: size }).unwrap();
    lay_out(&mut s);
    assert!(s.text_shape.is_none() && closely(area_of(&s), area.map(|v| v * 2.)) && s.engine.undo_len() == steps + 1);
    invoke(&mut s, CommandId::Undo);

    let straight = s.engine.document().scene().vector_layer(layer).unwrap().set_item_steps(item, None).unwrap();
    let edit = s.engine.document().vector_object_edit(layer, straight).unwrap();
    s.layer_edit(edit).unwrap();
    select(&mut s);
    invoke(&mut s, CommandId::BendText);
    lay_out(&mut s);
    assert_eq!(bend_of(&tried(&s)), Some((1, false, 0.3)), "a straight picture opens as an arc");
}

fn far_apart(a: [f64; 2], b: [f64; 2]) -> bool { (a[0] - b[0]).hypot(a[1] - b[1]) > 8. }

#[test]
fn a_wall_stays_while_the_words_on_it_wrap_again_and_moves_with_the_border() {
    let mouse = layer_engine::ToolKind::Mouse;
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    drag_text(&mut s, 10, mouse, &[[200., 200.], [300., 260.], [500., 320.]]);
    text(&mut s, TextAction::Look { look: TextLook::Size(40.) });
    write(&mut s, "wide words wrap here");
    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::DistortText);
    if s.command(CommandId::TransformPerspective).selected { invoke(&mut s, CommandId::TransformPerspective); }
    pull_handle(&mut s, 1, [20., 40.]);
    pull_handle(&mut s, 2, [10., -30.]);
    shape(&mut s, TextShapeAction::Apply);
    let (wall, before) = (wall_on_canvas(&s), shaped_text(&s));
    invoke(&mut s, CommandId::Text);
    let inside = letter_on_canvas(&s, 1);
    click_text(&mut s, 60, inside);
    assert_eq!(typed(&s).1, [1, 1]);
    let (_, Some([width, height])) = saved_place(&s) else { panic!("a box") };
    let [from, middle, to] = [-1., 30., 90.].map(|x| drawn_at(&s, [x, height * 0.5]));
    drag_text(&mut s, 80, mouse, &[from, middle, to]);
    let (_, Some([narrow, _])) = saved_place(&s) else { panic!("a box") };
    assert!((width - narrow - 91.).abs() < 1., "the side follows the pointer on the wall: {width} {narrow}");
    let same = |a: [[f64; 2]; 4], b: [[f64; 2]; 4]| a.iter().zip(b).all(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.01);
    assert!(same(wall_on_canvas(&s), wall), "{wall:?} {:?}", wall_on_canvas(&s));
    let top = drawn_at(&s, [narrow * 0.5, -1.]);
    drag_text(&mut s, 100, mouse, &[top, [top[0] + 10., top[1] + 10.], [top[0] + 30., top[1] + 50.]]);
    assert!(same(wall_on_canvas(&s), wall.map(|[x, y]| [x + 30., y + 50.])), "the border moves words and wall together");
    write(&mut s, "x");
    assert!(same(wall_on_canvas(&s), wall.map(|[x, y]| [x + 30., y + 50.])));
    text(&mut s, TextAction::Done);
    assert!(same(wall_on_canvas(&s), wall.map(|[x, y]| [x + 30., y + 50.])), "one step for the whole visit keeps the wall too");
    invoke(&mut s, CommandId::Undo);
    assert!(shaped_text(&s) == before);
}

#[test]
fn a_phone_keeps_the_bend_slider_and_the_styles() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    invoke(&mut s, CommandId::BendText);
    s.update_settings_bar();
    let bar = s.state.settings_bar.clone().unwrap();
    let measure = CanvasBarMeasure { items: vec![150., 110., 170., 36.], completion: vec![36.; 2], more: 0., height: 36., gap: 4., ..measure(&bar, 0.) };
    let shown = |width| fit_settings_bar_in(&bar, &measure, width, true).items.into_iter().map(|item| (item.id.to_string(), item.compact, item.bounds.width)).collect::<Vec<_>>();
    let (wide, narrow) = (shown(700.), shown(344.));
    assert!(wide.iter().all(|(_, compact, _)| !compact));
    assert_eq!(narrow.iter().map(|(id, compact, _)| (id.as_str(), *compact)).collect::<Vec<_>>(), [("text-shape", true), ("text-bend-style", false), ("text_bend", false)]);
    assert!(narrow[2].2 >= 84., "the slider can still be dragged: {narrow:?}");
    let styles = bar.items.iter().find(|item| item.setting_id() == Some("text-bend-style")).unwrap();
    let menu = s.canvas_bar_item_menu(bar.context, styles).unwrap();
    assert_eq!(menu.sections.iter().map(|section| section.len()).collect::<Vec<_>>(), [15, 2], "the styles and the way they bend share a menu");
    assert_eq!(menu.sections[1].iter().map(|item| item.selected).collect::<Vec<_>>(), [Some(true), Some(false)]);
}

fn stretch(s: &mut UiSession<Recorder>, first: u64, handle: [f64; 2], by: [f64; 2]) {
    let [x, y] = s.vector_frame().unwrap().unit.map(handle);
    drag_text(s, first, layer_engine::ToolKind::Mouse, &[[x, y], [x + by[0] * 0.5, y + by[1] * 0.5], [x + by[0], y + by[1]]]);
}

#[test]
fn the_squares_of_move_stretch_letters_and_keep_their_lines() {
    for flow in [TextFlow::Horizontal, TextFlow::Vertical] {
        let mut s = finished_text("Sea house\nby the sea", flow);
        let (_, _, story, result) = saved_texts(&s).remove(0);
        let missing = Story { fonts: [FontDescriptor::new(vec!["Font Nobody Has".into()])].into(), ..(*story).clone() };
        let (object, item) = TextObject::default().with_text(&missing, &TextFrame::point(), &result, &[], TextPlace([1., 0., 0., 1., 300., 200.])).unwrap();
        let first = saved_texts(&s)[0].0;
        s.new_vector_layer(object, "Sign".into()).unwrap();
        s.layer_action(LayerAction::Delete { id: occurrence_token(first) }).unwrap();
        let layer = saved_texts(&s)[0].0;
        s.layer_action(LayerAction::SelectContent { id: occurrence_token(layer) }).unwrap();
        s.select_vector_items(layer, std::collections::BTreeSet::from([item])).unwrap();
        invoke(&mut s, CommandId::Move);
        let (before, steps) = (shaped_text(&s), s.engine.undo_len());
        let sides = |s: &UiSession<Recorder>| { let [a, b, c, d, ..] = s.vector_frame().unwrap().unit.0; [a.hypot(b), c.hypot(d)] };
        let was = sides(&s);
        stretch(&mut s, 30, [1., 0.5], [60., 0.]);
        let (wide, after) = (sides(&s), shaped_text(&s));
        assert!((wide[0] - was[0] - 60.).abs() < 1. && (wide[1] - was[1]).abs() < 0.1, "{flow:?}: {was:?} {wide:?}");
        assert!(saved_texts(&s)[0].3 == result && saved_texts(&s)[0].2.text == story.text, "{flow:?}: the letters and lines are the ones that were saved");
        assert!((after.placement.0[0] - wide[0] / was[0]).abs() < 0.01 && (after.placement.0[3] - 1.).abs() < 1e-6, "{flow:?}: {:?}", after.placement);
        s.interaction.modifiers.shift = true;
        stretch(&mut s, 50, [1., 1.], [30., 80.]);
        s.interaction.modifiers.shift = false;
        let even = sides(&s);
        assert!(even[1] > wide[1] + 20. && (even[0] / wide[0] - even[1] / wide[1]).abs() < 0.01, "{flow:?}: Shift keeps the proportions: {wide:?} {even:?}");
        assert_eq!(s.engine.undo_len(), steps + 2);
        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::Undo);
        assert!(shaped_text(&s) == before);
    }
}

#[test]
fn a_picked_text_is_not_called_a_path() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let words = |s: &mut UiSession<Recorder>| {
        s.update_canvas_bar(None);
        let bar = s.state.canvas_bar.clone().expect("the bar of the selection");
        let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
        let mut shown: Vec<String> = bar.items.iter().map(|item| item.label.to_string()).collect();
        shown.extend([CommandId::DuplicateVectorPaths, CommandId::ClearSelected, CommandId::ScaleRotate].map(|id| s.command(id).tooltip.to_string()));
        shown.extend(more.sections.iter().flatten().map(|item| item.label.to_string()));
        shown.extend(s.state.tool_panels.tools.subtools.iter().map(|item| item.label.to_string()));
        shown.extend(s.state.tool_actions.iter().map(|item| s.command(item.command).label.to_string()));
        shown
    };
    let about_paths = |words: &[String]| words.iter().filter(|word| (word.contains("path") || word.contains("outline")) && !word.contains("Text")).cloned().collect::<Vec<_>>();
    let text_words = words(&mut s);
    assert!(text_words.iter().any(|word| word == "Duplicate"), "{text_words:?}");
    assert_eq!(about_paths(&text_words), Vec::<String>::new());
    assert_eq!(s.command(CommandId::DuplicateVectorPaths).label.as_ref(), "Duplicate");
    let commands: Vec<_> = s.state.canvas_bar.iter().flat_map(|bar| &bar.items).filter_map(|item| match &item.option { ToolOption::Action { state, .. } => Some(state.id), _ => None }).collect();
    assert!(commands.ends_with(&[CommandId::ClearSelected, CommandId::DuplicateVectorPaths]), "{commands:?}");
    assert_eq!(ToolVariant::Command { command: CommandId::Move }.label_in(&s.state), "Object");

    let (mut s, _) = shaky_line_session();
    let layer = s.engine.document().working.occurrence.unwrap();
    s.select_vector_items(layer, [ItemId(5)].into()).unwrap();
    s.refresh_document();
    s.refresh_commands();
    assert_eq!(s.command(CommandId::DuplicateVectorPaths).label.as_ref(), "Duplicate paths");
    assert_eq!(ToolVariant::Command { command: CommandId::Move }.label_in(&s.state), "Object");
    assert!(s.command(CommandId::ScaleOutlineWidths).enabled);
}

fn words_in_a_triangle() -> UiSession<Recorder> {
    use layer_core::authored::{text::{Frame, Operand, Padding, Region}, vector::{Anchor, AnchorKind, FillRule, PathGeometry, Subpath}};
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let corners = [[150., 0.], [300., 250.], [0., 250.]].map(|at| Anchor::new(at, [0.; 2], [0.; 2], AnchorKind::CORNER));
    let geometry = Arc::new(PathGeometry::new(vec![Subpath::new(&corners, true)]).unwrap());
    let operand = Operand::Owned { geometry, rule: FillRule::NonZero, transform: Default::default() };
    as_picture(&mut s, Frame::area(vec![Region { operands: Box::from([operand]), padding: Padding::Edges([0.; 4]) }]), [0., 0., 300., 250.]);
    let (layer, item, ..) = saved_texts(&s).remove(0);
    s.edit_text(layer, item, None).unwrap();
    lay_out(&mut s);
    s
}

#[test]
fn words_in_an_imported_shape_stay_in_it_when_edited() {
    use layer_core::authored::text::FrameKind;
    let mut s = words_in_a_triangle();
    write(&mut s, " by the bay");
    text(&mut s, TextAction::Done);
    let (_, _, story, result) = saved_texts(&s).remove(0);
    let edited = shaped_text(&s);
    let TextState::Editable { frame, .. } = edited.state() else { panic!("no words") };
    assert_eq!((&*story.text, frame.kind, result.fragments.len()), ("Sea house by the bay", FrameKind::Area, 2));
    for letter in &result.clusters {
        let ([x, y], [along, _]) = (letter.origin, letter.advance);
        assert!(x >= 150. - 0.6 * y && x + along <= 150. + 0.6 * y, "{:?} leaves the shape", letter.origin);
    }
}
