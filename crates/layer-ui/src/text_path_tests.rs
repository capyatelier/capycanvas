use layer_core::authored::text::{Frame, FrameKind, Length, LengthUnit};
use layer_core::authored::vector::{Anchor, AnchorKind, PaintEntry, PathGeometry, PathItem, Stroke, Style, Subpath};

const LINE: ItemId = ItemId(1);

fn path_record(id: u64, subpaths: Vec<Subpath>) -> Record {
    let style = Style::new(vec![PaintEntry::Stroke(Stroke::new(layer_core::authored::vector::Paint::color(layer_core::color::RgbColor::BLACK), 4.))]);
    Record::Path(PathItem::new(ItemId(id), Arc::new(PathGeometry::new(subpaths).unwrap()), Arc::new(style)))
}
fn line_between(from: [f64; 2], to: [f64; 2]) -> Subpath { Subpath::new(&[from, to].map(|at| Anchor::new(at, [0.; 2], [0.; 2], AnchorKind::CORNER)), false) }
fn circle([x, y]: [f64; 2], r: f64) -> Subpath {
    let k = r * 0.5522847498;
    Subpath::new(&[
        Anchor::new([x, y - r], [-k, 0.], [k, 0.], AnchorKind::CORNER),
        Anchor::new([x + r, y], [0., -k], [0., k], AnchorKind::CORNER),
        Anchor::new([x, y + r], [k, 0.], [-k, 0.], AnchorKind::CORNER),
        Anchor::new([x - r, y], [0., k], [0., -k], AnchorKind::CORNER),
    ], true)
}
fn path_session(subpaths: Vec<Subpath>) -> (UiSession<Recorder>, OccurrenceHandle) {
    let mut s = typing_session();
    layer(&mut s, LayerAction::NewVector);
    let layer = s.engine.document().working.occurrence.unwrap();
    let edit = s.engine.document().vector_object_edit(layer, VectorObject::from_records(vec![path_record(LINE.0, subpaths)])).unwrap();
    s.layer_edit(edit).unwrap();
    (s, layer)
}
fn line_session() -> (UiSession<Recorder>, OccurrenceHandle) { path_session(vec![line_between([100., 400.], [700., 400.])]) }
fn frame_of(s: &UiSession<Recorder>) -> Arc<Frame> {
    let text = shaped_text(s);
    let TextState::Editable { frame, .. } = text.state() else { panic!("the text can be edited") };
    frame.clone()
}
fn window_of(s: &UiSession<Recorder>) -> [Option<f64>; 2] {
    let frame = frame_of(s);
    [frame.start, frame.end].map(|at| at.map(|Length { unit, value }| { assert_eq!(unit, LengthUnit::Fraction); value }))
}
fn about(value: Option<f64>, wanted: f64) -> bool { value.is_some_and(|value| (value - wanted).abs() < 0.004) }
fn letters(s: &UiSession<Recorder>) -> Vec<([f64; 2], [f64; 2])> {
    let (layer, item, _, result) = saved_texts(s).remove(0);
    let scene = s.engine.document().scene();
    let [ox, oy] = scene.occurrence_offset64(layer);
    let object = scene.vector_layer(layer).unwrap();
    let place = Affine64([1., 0., 0., 1., ox, oy]).compose(object.outer_placement(item).unwrap()).compose(object.text_item(item).unwrap().placement);
    result.playback.instances.iter().map(|letter| {
        let at = place.compose(letter.transform);
        let ([x, y], [tx, ty]) = (at.map([0., 0.]), at.map([0., 1.]));
        let far = (tx - x).hypot(ty - y);
        ([x, y], [(tx - x) / far, (ty - y) / far])
    }).collect()
}
fn first_letter(s: &UiSession<Recorder>) -> [f64; 2] { letters(s)[0].0 }
fn write_on_line(words: &str) -> (UiSession<Recorder>, OccurrenceHandle) {
    let (mut s, layer) = line_session();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, [100., 401.]);
    write(&mut s, words);
    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::Move);
    assert_eq!(frame_of(&s).kind, FrameKind::Path);
    (s, layer)
}
fn grips(s: &UiSession<Recorder>) -> Vec<[f64; 2]> { let grips = s.text_bracket_grips(); assert_eq!(grips.len(), 2); grips }

#[test]
fn clicking_a_path_writes_along_it_and_the_words_take_its_place() {
    let (mut s, layer) = line_session();
    let (before, steps, layers) = (s.engine.document().clone(), s.engine.undo_len(), layer_count(&s));
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, [250., 402.]);
    assert!(s.state.text_typing.is_some() && s.engine.document().artwork == before.artwork, "the path stays until there are words");
    write(&mut s, "Sea");
    let saved = saved_texts(&s);
    assert_eq!((saved.len(), saved[0].0, layer_count(&s)), (1, layer, layers));
    assert!(s.engine.document().scene().vector_layer(layer).unwrap().path_count() == 0, "the path is now the guide of the text");
    let window = window_of(&s);
    assert!(about(window[0], 0.25) && window[1].is_none(), "the words start where the path was clicked: {window:?}");
    assert!(same_spot(first_letter(&s), [250., 400.]), "{:?}", letters(&s));
    text(&mut s, TextAction::Done);
    while s.engine.undo_len() > steps { invoke(&mut s, CommandId::Undo); }
    assert!(s.engine.document().artwork == before.artwork);
}

fn caret_stands_at(s: &UiSession<Recorder>, at: [f64; 2]) -> bool {
    let near = s.document_to_logical()(layer_core::Point { x: at[0] as f32, y: at[1] as f32 });
    let [x, y, w, h] = s.state.text_typing.as_ref().unwrap().caret_rect;
    (x + w * 0.5 - near[0]).hypot(y + h * 0.5 - near[1]) < 20.
}

#[test]
fn a_click_finds_the_letters_around_a_circle_also_after_opening_the_drawing() {
    let (mut s, _) = path_session(vec![circle([400., 300.], 120.)]);
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, [400., 180.]);
    write(&mut s, "Words around a circle");
    text(&mut s, TextAction::Done);
    let mut opened = reopened(&s);
    for s in [&mut s, &mut opened] {
        invoke(s, CommandId::Text);
        for (press, letter) in [2, 9, 15, 19].into_iter().enumerate() {
            let result = saved_texts(s)[0].3.clone();
            let cluster = &result.clusters[letter];
            let ([x, y], [dx, dy]) = (cluster.origin, cluster.advance);
            let long = dx.hypot(dy);
            let at = drawn_at(s, [x + dx * 0.2 + dy / long * 8., y + dy * 0.2 - dx / long * 8.]);
            click_text(s, 100 + 1000 * press as u64, at);
            assert_eq!(typed(s).1, [letter as u32; 2]);
            assert!(caret_stands_at(s, at), "{letter}: {at:?} {:?}", s.state.text_typing.as_ref().unwrap().caret_rect);
        }
    }
}

#[test]
fn a_path_lights_up_under_the_text_tool_and_words_that_do_not_fit_are_marked() {
    let (mut s, _) = line_session();
    let shown = |s: &UiSession<Recorder>| { let mut segments = Vec::new(); s.append_text_path_overlay(&mut segments); segments };
    let hover = |s: &mut UiSession<Recorder>, at| {
        let mut e = event(s, 5, PenPhase::Hover, 0.);
        (e.surface_position, e.tool) = (surface_at(s, at), layer_engine::ToolKind::Mouse);
        s.cursor_input(Some(e));
        shown(s).len()
    };
    invoke(&mut s, CommandId::Text);
    assert_eq!(hover(&mut s, [400., 300.]), 0);
    assert!(hover(&mut s, [400., 402.]) > 0, "the path lights up");
    click_text(&mut s, 10, [640., 400.]);
    write(&mut s, "S");
    let whole = shown(&s).len();
    write(&mut s, "easide");
    assert_eq!(shown(&s).len(), whole + 2, "a plus at the end says that there are more words");
}

#[test]
fn leaving_a_path_without_words_keeps_the_path() {
    let (mut s, _) = line_session();
    let (before, steps) = (s.engine.document().clone(), s.engine.undo_len());
    s.select_vector_items(before.working.occurrence.unwrap(), [LINE].into()).unwrap();
    invoke(&mut s, CommandId::TextOnPath);
    assert!(s.state.text_typing.is_some(), "the command starts on the selected path");
    text(&mut s, TextAction::Done);
    assert!(s.state.text_typing.is_none() && s.engine.document().artwork == before.artwork && s.engine.undo_len() == steps);
}

#[test]
fn a_box_can_still_be_drawn_across_a_path() {
    let (mut s, _) = line_session();
    invoke(&mut s, CommandId::Text);
    drag_text(&mut s, 10, layer_engine::ToolKind::Mouse, &[[200., 400.], [300., 460.], [500., 520.]]);
    write(&mut s, "box");
    assert_eq!(frame_of(&s).kind, FrameKind::Box);
}

#[test]
fn a_finished_text_goes_on_a_chosen_path_and_the_path_stays() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let (text_layer, item, ..) = saved_texts(&s).remove(0);
    layer(&mut s, LayerAction::NewVector);
    let drawn = s.engine.document().working.occurrence.unwrap();
    let edit = s.engine.document().vector_object_edit(drawn, VectorObject::from_records(vec![path_record(7, vec![circle([400., 600.], 120.)])])).unwrap();
    s.layer_edit(edit).unwrap();
    layer(&mut s, LayerAction::Select { id: occurrence_token(text_layer), mask: false });
    s.select_vector_items(text_layer, [item].into()).unwrap();
    let (before, steps) = (s.engine.document().clone(), s.engine.undo_len());
    invoke(&mut s, CommandId::TextOnPath);
    assert!(s.choosing_text_path() && s.command(CommandId::CancelTransform).enabled);
    escape(&mut s);
    assert!(!s.choosing_text_path() && s.engine.document() == &before);
    invoke(&mut s, CommandId::TextOnPath);
    click_text(&mut s, 40, [900., 200.]);
    assert!(s.choosing_text_path(), "a click beside every path chooses nothing");
    click_text(&mut s, 60, [520., 600.]);
    assert!(!s.choosing_text_path());
    assert_eq!((frame_of(&s).kind, s.engine.undo_len(), saved_words(&s)), (FrameKind::Path, steps + 1, vec!["Sea house".to_owned()]));
    assert!(s.engine.document().scene().vector_layer(drawn) == before.scene().vector_layer(drawn), "the chosen path stays as it is");
    assert!(letters(&s).iter().all(|([x, y], _)| ((x - 400.).hypot(y - 600.) - 120.).abs() < 2.), "the words lie along the circle: {:?}", letters(&s));
    invoke(&mut s, CommandId::Undo);
    assert!(s.engine.document().artwork == before.artwork);
}

#[test]
fn brackets_slide_the_words_along_the_path_as_one_step() {
    let (mut s, _) = write_on_line("Sea");
    let (before, steps) = (s.engine.document().clone(), s.engine.undo_len());
    let ([x, y], at) = (grips(&s)[0], first_letter(&s));
    let mouse = layer_engine::ToolKind::Mouse;
    drag_text(&mut s, 40, mouse, &[[x, y], [x + 60., y + 20.], [x + 150., y + 5.]]);
    assert!(about(window_of(&s)[0], 0.25), "{:?}", window_of(&s));
    assert!(same_spot(first_letter(&s), [at[0] + 150., at[1]]) && s.engine.undo_len() == steps + 1);
    let [x, y] = grips(&s)[1];
    drag_text(&mut s, 60, mouse, &[[x, y], [x - 60., y], [x - 150., y]]);
    assert!(about(window_of(&s)[0], 0.25) && about(window_of(&s)[1], 0.75), "{:?}", window_of(&s));
    let [x, y] = grips(&s)[0];
    drag_text(&mut s, 80, mouse, &[[x, y], [x + 200., y], [x + 900., y]]);
    assert!(about(window_of(&s)[0], 0.73), "the brackets never cross: {:?}", window_of(&s));
    for _ in 0..3 { invoke(&mut s, CommandId::Undo); }
    assert!(s.engine.document().artwork == before.artwork);
}

#[test]
fn a_cancelled_bracket_leaves_the_text_as_it_was() {
    let (mut s, _) = write_on_line("Sea");
    let (before, steps) = (s.engine.document().clone(), s.engine.undo_len());
    let [x, y] = grips(&s)[0];
    for (at, phase, by) in [(40, PenPhase::Down, 0.), (41, PenPhase::Move, 90.), (42, PenPhase::Move, 180.)] {
        let mut e = event(&s, at, phase, 0.5);
        (e.surface_position, e.tool) = (surface_at(&s, [x + by, y]), layer_engine::ToolKind::Mouse);
        s.pen(e);
        s.frame(at * 10_000_000, at * 10_000_000).unwrap();
        lay_out(&mut s);
    }
    assert!(same_spot(first_letter(&s), [280., 400.]), "the words follow while the bracket is held");
    escape(&mut s);
    lay_out(&mut s);
    assert!(s.engine.document().artwork == before.artwork && s.engine.undo_len() == steps);
}

#[test]
fn a_bracket_slides_the_words_while_they_are_typed() {
    let (mut s, _) = line_session();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, [100., 401.]);
    write(&mut s, "Sea");
    let steps = s.engine.undo_len();
    let [x, y] = grips(&s)[0];
    drag_text(&mut s, 40, layer_engine::ToolKind::Mouse, &[[x, y], [x + 60., y], [x + 300., y]]);
    assert!(about(window_of(&s)[0], 0.5) && s.engine.undo_len() == steps + 1);
    write(&mut s, "s");
    assert_eq!(typed(&s).0, "Seas");
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Undo);
    assert_eq!((window_of(&s), typed(&s).0.as_str()), ([None, None], "Sea"));
}

#[test]
fn flip_side_puts_the_words_across_the_path_and_back() {
    for flow in [TextFlow::Horizontal, TextFlow::Vertical] {
        let (mut s, _) = line_session();
        invoke(&mut s, CommandId::Text);
        text(&mut s, TextAction::Look { look: TextLook::Flow(flow) });
        click_text(&mut s, 10, [250., 401.]);
        write(&mut s, "Sea");
        text(&mut s, TextAction::Done);
        invoke(&mut s, CommandId::Move);
        let at = letters(&s);
        assert!(s.command(CommandId::FlipTextSide).enabled);
        invoke(&mut s, CommandId::FlipTextSide);
        lay_out(&mut s);
        for ((_, was), ([x, _], now)) in at.iter().zip(letters(&s)) {
            assert!(was[0] * now[0] + was[1] * now[1] < -0.99, "{flow:?}: the letters stand on the other side");
            assert!((249. ..=701.).contains(&x), "{flow:?}: the words keep their part of the path");
        }
        invoke(&mut s, CommandId::FlipTextSide);
        lay_out(&mut s);
        assert!(at.iter().zip(letters(&s)).all(|(a, b)| same_spot(a.0, b.0) && a.1 == b.1), "{flow:?}: {at:?} {:?}", letters(&s));
        assert_eq!(frame_of(&s).path_flags, None);
    }
}

#[test]
fn the_start_bracket_turns_words_around_a_circle() {
    let (mut s, _) = path_session(vec![circle([400., 400.], 150.)]);
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, [400., 250.]);
    write(&mut s, "Sea");
    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::Move);
    let [first, second] = grips(&s)[..] else { panic!() };
    assert!((first[0] - second[0]).abs() > 10., "both grips can be reached on a full circle");
    drag_text(&mut s, 40, layer_engine::ToolKind::Mouse, &[first, [480., 320.], [550. - (first[1] - 250.), 400. + first[0] - 400.]]);
    let window = window_of(&s);
    assert!(window[0].is_some_and(|start| (0.22..0.28).contains(&start)) && window[1].is_none(), "{window:?}");
    assert!(first_letter(&s)[0] > 540., "the words now stand at the right: {:?}", letters(&s));
}

#[test]
fn edit_points_moves_the_path_and_the_words_follow() {
    let (mut s, _) = write_on_line("Sea");
    let (before, steps) = (s.engine.document().clone(), s.engine.undo_len());
    invoke(&mut s, CommandId::EditPoints);
    let points = [[100., 400.], [100., 460.], [100., 550.]];
    click_text(&mut s, 30, points[0]);
    drag_text(&mut s, 50, layer_engine::ToolKind::Mouse, &points);
    assert!(same_spot(first_letter(&s), [100., 550.]) && s.engine.undo_len() == steps + 1, "{:?}", letters(&s));
    let curve = frame_of(&s).curve.clone().unwrap();
    assert_eq!(curve.subpaths()[0].anchors().next().unwrap().point(), [100., 550.]);
    invoke(&mut s, CommandId::Undo);
    assert!(s.engine.document().artwork == before.artwork);
    invoke(&mut s, CommandId::DistortText);
    pull_handle(&mut s, 2, [40., 30.]);
    shape(&mut s, TextShapeAction::Apply);
    assert!(!s.command(CommandId::EditPoints).enabled && !s.command(CommandId::TextOnPath).enabled && !s.command(CommandId::BendText).enabled);
}

#[test]
fn a_path_text_in_a_moved_group_stays_where_its_path_was() {
    let (mut s, layer) = line_session();
    let object = s.engine.document().scene().vector_layer(layer).unwrap().with_transform(Affine64([1., 0., 0., 1., 40., 60.])).unwrap();
    let edit = s.engine.document().vector_object_edit(layer, object).unwrap();
    s.layer_edit(edit).unwrap();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, [140., 461.]);
    write(&mut s, "Sea");
    assert!(same_spot(first_letter(&s), [140., 460.]), "{:?}", letters(&s));
    text(&mut s, TextAction::Done);
    let [x, y] = letters(&s)[1].0;
    click_text(&mut s, 40, [x, y - 8.]);
    write(&mut s, "s");
    assert_eq!(saved_words(&s).len(), 1);
    assert!(same_spot(first_letter(&s), [140., 460.]), "opening it again keeps it on the line: {:?}", letters(&s));
}

#[test]
fn text_on_path_says_what_is_missing() {
    let (mut s, layer) = path_session(vec![line_between([100., 300.], [500., 300.]), line_between([100., 500.], [500., 500.])]);
    s.select_vector_items(layer, [LINE].into()).unwrap();
    assert!(!s.command(CommandId::TextOnPath).enabled);
    assert_eq!(s.text_path_refusal(CommandId::TextOnPath), Err(Some(MessageId::TEXT_RELEASE_COMPOUND_FIRST)));
    assert_eq!(s.text_path_refusal(CommandId::FlipTextSide), Err(Some(MessageId::COMMANDS_SELECT_A_TEXT)));
    let mut s = finished_text("Sea", TextFlow::Horizontal);
    assert_eq!(s.text_path_refusal(CommandId::FlipTextSide), Err(Some(MessageId::TEXT_NOT_ON_A_PATH)));
    invoke(&mut s, CommandId::BendText);
    shape(&mut s, TextShapeAction::Apply);
    assert_eq!(s.text_path_refusal(CommandId::TextOnPath), Err(Some(MessageId::TEXT_RESET_SHAPE_FIRST)));
}
