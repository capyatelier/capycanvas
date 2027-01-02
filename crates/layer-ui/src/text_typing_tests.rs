use layer_core::authored::{text::{CharStyle, Story, TextItem, TextResult, TextState, WritingMode}, vector::{ItemId, Record, VectorObject}};
use crate::{font_files::LibraryFonts, fonts::{FontGroup, FontPick, tests::{MENU_FONT_FILE, fetch_all}}};

const TEXT_AT: [f64; 2] = [300., 300.];

static FONTS: std::sync::LazyLock<Arc<LibraryFonts>> = std::sync::LazyLock::new(|| Arc::new(LibraryFonts::new(MENU_FONT_FILE)));

fn typing_session_with(fonts: &Arc<LibraryFonts>) -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    s.install_text_layout(&(Arc::new(Typesetter::new(fonts.clone())) as Arc<dyn TextLayout>));
    s
}
fn reopened(s: &UiSession<Recorder>) -> UiSession<Recorder> { reopened_with(s, &FONTS) }
fn reopened_with(s: &UiSession<Recorder>, fonts: &Arc<LibraryFonts>) -> UiSession<Recorder> {
    let document = package_roundtrip(s.engine.document());
    let mut opened = launched(UiSession::from_project(Recorder::default(), document, crate::BeginSource::Clean, [800, 600], Platform::Gtk).unwrap());
    opened.install_text_layout(&(Arc::new(Typesetter::new(fonts.clone())) as Arc<dyn TextLayout>));
    opened
}
fn typing_session() -> UiSession<Recorder> { typing_session_with(&FONTS) }
fn lay_out(s: &mut UiSession<Recorder>) { lay_out_with(s, &FONTS); }
fn lay_out_with(s: &mut UiSession<Recorder>, fonts: &LibraryFonts) {
    while let Some(job) = s.take_text_layout() {
        let reply = job.run();
        let waits = reply.waits_for_fonts();
        s.finish_text_layout(reply).unwrap();
        if waits { fetch_all(fonts); s.fonts_arrived(); }
    }
}
fn font(s: &mut UiSession<Recorder>, id: &str) { text(s, TextAction::Font { pick: FontPick::plain(id), group: Some(FontGroup::Comic) }); }
fn fonts_view(s: &UiSession<Recorder>) -> Arc<DrawerPickerView> { s.state.brush_settings.as_ref().and_then(|view| view.drawer_picker.clone()).expect("the font drawer is open") }
fn toggle_fonts(s: &mut UiSession<Recorder>) { text(s, TextAction::Fonts { beside: Some([400, 40, 120, 32]), layer: None }); }
fn drawn_font(s: &UiSession<Recorder>, at: u64) -> Option<String> {
    let story = &saved_texts(s)[0].2;
    story.fonts[letter_style(story, at).face as usize].catalog.as_deref().map(str::to_owned)
}
fn text(s: &mut UiSession<Recorder>, action: TextAction) {
    s.dispatch(UiAction::Text { action }).unwrap();
    lay_out(s);
}
fn write(s: &mut UiSession<Recorder>, words: &str) {
    for letter in words.chars() { text(s, TextAction::Write { write: TextWrite::text(letter) }); }
}
fn step(s: &mut UiSession<Recorder>, to: TextMove, span: TextSpan, extend: bool) { text(s, TextAction::Step { to, span, extend }); }
fn click_text(s: &mut UiSession<Recorder>, first: u64, at: [f64; 2]) {
    let point = surface_at(s, at);
    press(s, first, &[point, point]);
    lay_out(s);
}
fn start_text(s: &mut UiSession<Recorder>) {
    invoke(s, CommandId::Text);
    click_text(s, 10, TEXT_AT);
    assert!(s.state.text_typing.is_some(), "a click with the Text tool starts a text");
}
fn typed(s: &UiSession<Recorder>) -> (String, [u32; 2]) {
    let view = s.state.text_typing.as_ref().expect("typing");
    (view.words.to_string(), [view.anchor, view.caret])
}
type SavedText = (OccurrenceHandle, ItemId, Arc<Story>, Arc<TextResult>);
fn saved_texts(s: &UiSession<Recorder>) -> Vec<SavedText> {
    let scene = s.engine.document().scene();
    scene.order().iter().filter_map(|&layer| Some((layer, scene.vector_layer(layer)?))).flat_map(|(layer, object)| {
        object.records().filter_map(move |(_, record)| {
            let Record::Text(text) = record else { return None };
            let TextState::Editable { story, result, .. } = text.state() else { return None };
            Some((layer, text.id, story.clone(), result.clone()?))
        }).collect::<Vec<_>>()
    }).collect()
}
fn saved_words(s: &UiSession<Recorder>) -> Vec<String> { saved_texts(s).iter().map(|(_, _, story, _)| story.text.to_string()).collect() }
fn layer_count(s: &UiSession<Recorder>) -> usize { s.engine.document().scene().order().len() }
fn letter_style(story: &Story, at: u64) -> &CharStyle {
    let mut past = 0;
    let (_, style) = story.runs.iter().find(|(len, _)| { past += len; past > at }).unwrap();
    &story.chars[*style as usize]
}

#[test]
fn a_key_after_the_press_is_a_letter_before_the_interface_has_seen_the_text() {
    let input = |s: &mut UiSession<Recorder>, key: &str, modifiers: Modifiers| {
        for pressed in [true, false] {
            s.input(UiInput::Key { key: key.into(), latin: (!key.is_ascii()).then(|| "h".into()), pressed, repeat: false, modifiers, editing: false, divider: None }).unwrap();
        }
    };
    let (plain, shift) = (Modifiers::default(), Modifiers { shift: true, ..Modifiers::default() });
    let ctrl = Modifiers { command: true, ..plain };
    for (keys, words) in [
        (&[("H", shift)][..], "H"),
        (&[("b", plain), (" ", plain), ("р", plain)], "b р"),
        (&[("a", plain), ("Enter", plain), ("c", plain), ("d", plain), ("Backspace", plain), ("ArrowLeft", plain), ("b", plain)], "a\nbc"),
    ] {
        let mut s = typing_session();
        invoke(&mut s, CommandId::Text);
        let (view, tool) = (s.state.camera.view(), s.layer_interaction.tool);
        let point = surface_at(&s, TEXT_AT);
        press(&mut s, 10, &[point, point]);
        for (key, modifiers) in keys { input(&mut s, key, *modifiers); }
        assert!(s.state.camera.view() == view && s.layer_interaction.tool == tool, "{words:?} ran a shortcut");
        lay_out(&mut s);
        assert_eq!(typed(&s).0, words);

        input(&mut s, "z", ctrl);
        lay_out(&mut s);
        assert_ne!(typed(&s).0, words, "a chord is still a shortcut");
        input(&mut s, "z", Modifiers { shift: true, ..ctrl });
        text(&mut s, TextAction::Done);
        let saved = s.engine.document().clone();
        text(&mut s, TextAction::Write { write: TextWrite::text("late") });
        assert!(s.state.text_typing.is_none() && s.engine.document() == &saved, "a letter that comes after the end is dropped");
        input(&mut s, "H", shift);
        assert!(s.state.camera.view() != view, "and the key is a shortcut again");
    }
}

#[test]
fn a_key_that_types_nothing_leaves_an_open_text_alone() {
    let mut s = typing_session();
    start_text(&mut s);
    let view = s.state.camera.view();
    for (key, latin) in [("a", None), (DEAD_KEY, Some("H")), ("é", Some("e"))] {
        let reply = s.input(UiInput::Key { key: key.into(), latin: latin.map(Into::into), pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
        assert!(reply.handled, "{key}");
    }
    lay_out(&mut s);
    assert_eq!(typed(&s).0, "aé");
    assert!(s.state.camera.view() == view, "the accent key ran a shortcut");
}

#[test]
fn a_text_gets_its_own_named_layer_above_the_current_one_and_one_undo_step() {
    let mut s = typing_session();
    let (layers, steps, below) = (layer_count(&s), s.engine.undo_len(), s.engine.document().working.occurrence.unwrap());
    start_text(&mut s);
    assert_eq!((layer_count(&s), s.engine.undo_len()), (layers, steps), "nothing is added before the first letter");
    write(&mut s, "Sea house\nby the bay");
    assert_eq!(typed(&s).0, "Sea house\nby the bay");
    assert_eq!(saved_words(&s), ["Sea house\nby the bay"], "the words are in the drawing while typing");
    text(&mut s, TextAction::Done);
    assert!(s.state.text_typing.is_none() && s.layer_interaction.tool == LayerCanvasTool::Move);
    let (layer, item, ..) = saved_texts(&s).remove(0);
    let scene = s.engine.document().scene();
    assert_eq!((layer_count(&s), &*scene.occurrence(layer).unwrap().name), (layers + 1, "Sea house"));
    let place = |layer| scene.order().iter().position(|&id| id == layer).unwrap();
    assert_eq!(place(layer).abs_diff(place(below)), 1, "the text sits next to the layer that was current");
    assert_eq!(s.selected_vector_items().map(|selected| (*selected.items).clone()), Some(std::collections::BTreeSet::from([item])), "Done leaves the text selected to move");
    assert_eq!(s.engine.undo_len(), steps + 1);
    invoke(&mut s, CommandId::Undo);
    assert_eq!((layer_count(&s), saved_words(&s).len()), (layers, 0));
    invoke(&mut s, CommandId::Redo);
    assert_eq!(saved_words(&s), ["Sea house\nby the bay"]);
}

#[test]
fn undo_while_typing_goes_back_a_word_at_a_time_and_redo_returns_it() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "one two three");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(typed(&s).0, "one two ");
    invoke(&mut s, CommandId::Undo);
    assert_eq!((typed(&s).0.as_str(), saved_words(&s)), ("one ", vec!["one ".to_owned()]));
    invoke(&mut s, CommandId::Redo);
    assert_eq!(typed(&s), ("one two ".into(), [8, 8]));
    write(&mut s, "four");
    assert_eq!(saved_words(&s), ["one two four"]);
    assert!(!s.command(CommandId::Redo).enabled, "typing again drops the redone words");
    for _ in 0..3 { invoke(&mut s, CommandId::Undo); }
    assert_eq!((typed(&s).0.as_str(), saved_words(&s).len()), ("", 0), "undo reaches the empty text and keeps it open");
}

#[test]
fn undo_never_returns_to_a_half_typed_word_however_late_its_letters_come() {
    const N: (Option<&str>, Option<&str>) = (None, Some("n"));
    let two_words = [N, (None, Some("龘")), (Some("龘靐"), None), N];
    for (start, order, seen) in [
        (&two_words[..], "uuR", &["龘靐", "", "龘靐"][..]),
        (&two_words, "fuu", &["龘靐", "龘靐", ""]),
        (&two_words, "ufu", &["龘靐", "龘靐", ""]),
        (&two_words, "uxu", &["龘靐", "龘靐x", ""]),
        (&two_words, "ufxuu", &["龘靐", "龘靐", "龘靐x", "龘靐", ""]),
        (&[N, (None, Some("ni"))], "lur", &["", "", ""]),
        (&[N, (Some("한"), Some("ㄱ")), (Some("글"), Some("ㄴ"))], "fuu", &["한글", "한글", ""]),
    ] {
        let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
        let mut s = typing_session_with(&fonts);
        let ask = |s: &mut UiSession<Recorder>, action| {
            s.dispatch(UiAction::Text { action }).unwrap();
            if let Some(job) = s.take_text_layout() { s.finish_text_layout(job.run()).unwrap(); }
        };
        let arrive = |s: &mut UiSession<Recorder>| { fetch_all(&fonts); s.fonts_arrived(); lay_out_with(s, &fonts); };
        invoke(&mut s, CommandId::Text);
        let point = surface_at(&s, TEXT_AT);
        press(&mut s, 10, &[point, point]);
        for (at, (commit, preedit)) in start.iter().enumerate() {
            let write = TextWrite { commit: commit.map(Into::into), preedit: preedit.map(Into::into), ..TextWrite::default() };
            if order.starts_with('l') && at > 0 { s.dispatch(UiAction::Text { action: TextAction::Write { write } }).unwrap(); } else { ask(&mut s, TextAction::Write { write }); }
            if at == 0 { arrive(&mut s); }
        }
        let mut late = None;
        for (at, (event, words)) in order.chars().zip(seen).enumerate() {
            match event {
                'u' => { invoke(&mut s, CommandId::Undo); }
                'R' => { invoke(&mut s, CommandId::Redo); }
                'f' => arrive(&mut s),
                'l' => late = s.take_text_layout(),
                'r' => { s.finish_text_layout(late.take().unwrap().run()).unwrap(); }
                letter => ask(&mut s, TextAction::Write { write: TextWrite::text(letter) }),
            }
            assert_eq!(typed(&s).0, *words, "{order}, step {at}");
        }
        assert!(!saved_words(&s).concat().contains("ni"), "{order}: a late reply brings the word back");
        arrive(&mut s);
        assert_eq!(saved_words(&s).concat(), *seen.last().unwrap(), "{order}, with the font");
    }
}

#[test]
fn a_text_left_empty_leaves_no_layer_and_no_undo_step() {
    let mut s = typing_session();
    let (layers, steps) = (layer_count(&s), s.engine.undo_len());
    start_text(&mut s);
    text(&mut s, TextAction::Done);
    assert_eq!((layer_count(&s), s.engine.undo_len()), (layers, steps));
    start_text(&mut s);
    write(&mut s, "Oh");
    for _ in 0..2 { text(&mut s, TextAction::Erase { forward: false, span: TextSpan::Letter }); }
    text(&mut s, TextAction::Done);
    assert_eq!((layer_count(&s), s.engine.undo_len(), saved_words(&s).len()), (layers, steps, 0));
}

#[test]
fn a_double_click_edits_a_finished_text_and_the_visit_is_one_step() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "Hello");
    text(&mut s, TextAction::Done);
    let steps = s.engine.undo_len();
    let [x0, y0, x1, y1] = s.selected_vector_bounds().unwrap().map(f64::from);
    let end = surface_at(&s, [x1 - 0.5, (y0 + y1) * 0.5]);
    assert!(x1 > x0);
    press(&mut s, 100, &[end, end]);
    press(&mut s, 110, &[end, end]);
    lay_out(&mut s);
    assert_eq!(typed(&s), ("Hello".into(), [5, 5]), "the caret lands where the second click was");
    write(&mut s, " there my friend");
    assert_eq!(saved_words(&s), ["Hello there my friend"]);
    text(&mut s, TextAction::Done);
    assert_eq!(s.engine.undo_len(), steps + 1);
    let (layer, ..) = saved_texts(&s).remove(0);
    assert_eq!(&*s.engine.document().scene().occurrence(layer).unwrap().name, "Hello there my friend", "an unchanged name follows the words");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(saved_words(&s), ["Hello"]);
}

fn click_with(s: &mut UiSession<Recorder>, tool: layer_engine::ToolKind, first: u64, clicks: u64, at: [f64; 2]) {
    let point = surface_at(s, at);
    for click in 0..clicks {
        for (after, phase) in [(0, PenPhase::Down), (3, PenPhase::Up)] {
            let at = first + click * 12 + after;
            let mut e = event(s, at, phase, 0.5);
            (e.surface_position, e.tool) = (point, tool);
            s.pen(e);
            s.frame(at * 10_000_000, at * 10_000_000).unwrap();
        }
    }
    lay_out(s);
}
const CLICKERS: [layer_engine::ToolKind; 3] = [layer_engine::ToolKind::Mouse, layer_engine::ToolKind::Pen, layer_engine::ToolKind::Finger];

#[test]
fn a_double_click_opens_a_text_where_it_lands_and_never_reshapes_it() {
    for tool in CLICKERS {
        for (near, caret) in [([0.5, 0.75], None), ([0.03, 0.2], Some(0)), ([0.98, 0.75], Some(11))] {
            let mut s = typing_session();
            start_text(&mut s);
            write(&mut s, "Hello\nthere");
            text(&mut s, TextAction::Done);
            let start = s.selected_vector_bounds().unwrap();
            let drag = [[start[0], start[1]], [start[0] + 100., start[1] + 60.]].map(|p| surface_at(&s, p.map(|v| f64::from(v) + 8.)));
            press(&mut s, 100, &[drag[0], drag[1], drag[1]]);
            let [x0, y0, x1, y1] = s.selected_vector_bounds().unwrap();
            let steps = s.engine.undo_len();
            click_with(&mut s, tool, 200, 2, [x0 + (x1 - x0) * near[0], y0 + (y1 - y0) * near[1]].map(f64::from));
            assert_eq!(s.state.text_typing.as_ref().map(|view| view.words.to_string()), Some("Hello\nthere".into()), "{tool:?} at {near:?}");
            assert_eq!(s.engine.undo_len(), steps, "{tool:?} at {near:?}");
            if let Some(caret) = caret { assert_eq!(typed(&s).1, [caret; 2], "{tool:?} at {near:?}"); }
        }
    }
}

#[test]
fn a_double_click_with_the_text_tool_opens_a_finished_text_and_selects_the_word() {
    for tool in CLICKERS {
        let mut s = typing_session();
        start_text(&mut s);
        write(&mut s, "Hello Capy");
        text(&mut s, TextAction::Done);
        let [x0, y0, x1, y1] = s.selected_vector_bounds().unwrap().map(f64::from);
        invoke(&mut s, CommandId::Text);
        click_with(&mut s, tool, 200, 2, [x0 + (x1 - x0) * 0.8, (y0 + y1) * 0.5]);
        assert_eq!(typed(&s), ("Hello Capy".into(), [6, 10]), "{tool:?}");
    }
}

#[test]
fn a_double_click_with_move_opens_a_text_on_any_visible_layer() {
    for tool in CLICKERS {
        for command in [None, Some(CommandId::AddLayer), Some(CommandId::NewVectorLayer)] {
            let mut s = typing_session();
            start_text(&mut s);
            write(&mut s, "Hello");
            text(&mut s, TextAction::Done);
            let [x0, y0, x1, y1] = s.selected_vector_bounds().unwrap().map(f64::from);
            let (layer, ..) = saved_texts(&s).remove(0);
            match command {
                Some(command) => { invoke(&mut s, command); }
                None => { let id = occurrence_token(*s.engine.document().scene().order().last().unwrap()); s.dispatch(UiAction::Layer { action: LayerAction::Select { id, mask: false } }).unwrap(); }
            }
            invoke(&mut s, CommandId::Move);
            assert_ne!(s.engine.document().working.occurrence, Some(layer));
            click_with(&mut s, tool, 200, 2, [x1 - 0.5, (y0 + y1) * 0.5]);
            assert_eq!(typed(&s), ("Hello".into(), [5, 5]), "{tool:?} after {command:?}, from {x0}");
            assert_eq!(s.engine.document().working.occurrence, Some(layer));
        }
    }
}

#[test]
fn a_click_selects_a_text_on_another_layer_and_a_drag_moves_it_only_from_a_layer_of_objects() {
    for tool in CLICKERS {
        for (command, drag_picks) in [(CommandId::AddLayer, false), (CommandId::NewVectorLayer, true)] {
            let mut s = typing_session();
            s.state.settings.finger_drawing = FingerDrawing::On;
            start_text(&mut s);
            write(&mut s, "Hello");
            text(&mut s, TextAction::Done);
            let [x0, y0, x1, y1] = s.selected_vector_bounds().unwrap().map(f64::from);
            let (layer, item, ..) = saved_texts(&s).remove(0);
            invoke(&mut s, command);
            invoke(&mut s, CommandId::Move);
            let active = s.engine.document().working.occurrence;
            let mut at = [x0 + 4., (y0 + y1) * 0.5];
            let (place, _) = saved_place(&s);
            drag_text(&mut s, 200, tool, &[[x0 - 30., y0 - 30.], [x1, y1], [x1 + 30., y1 + 30.]]);
            assert_eq!((s.engine.document().working.occurrence, saved_place(&s).0), (active, place), "{tool:?} after {command:?}: a drag from empty canvas stays in its layer");
            drag_text(&mut s, 220, tool, &[at, [at[0] + 40., at[1]], [at[0] + 80., at[1]]]);
            let dragged = if drag_picks { (Some((layer, item)), Some(layer)) } else { (None, active) };
            assert_eq!((s.selected_text(), s.engine.document().working.occurrence), dragged, "{tool:?} after {command:?}: a drag on the text");
            let shift = if drag_picks { 80. } else { 0. };
            assert!((saved_place(&s).0[0] - place[0] - shift).abs() < 0.01 && (saved_place(&s).0[1] - place[1]).abs() < 0.01, "{tool:?} after {command:?}: the text moves by {shift}");
            at[0] += shift;
            s.layer_action(LayerAction::Select { id: occurrence_token(active.unwrap()), mask: false }).unwrap();
            s.interaction.modifiers = Modifiers { shift: true, ..Default::default() };
            click_with(&mut s, tool, 300, 1, at);
            s.interaction.modifiers = Modifiers::default();
            let before = s.engine.document().artwork.clone();
            assert_eq!(s.engine.document().working.occurrence, active);
            click_with(&mut s, tool, 400, 1, at);
            assert_eq!((s.selected_text(), s.engine.document().working.occurrence), (Some((layer, item)), Some(layer)), "{tool:?} after {command:?}");
            assert!(s.state.text_typing.is_none() && s.layer_interaction.tool == LayerCanvasTool::Move && s.engine.document().artwork == before);
        }
        let mut s = typing_session();
        start_text(&mut s);
        write(&mut s, "Hello");
        text(&mut s, TextAction::Done);
        let [x0, y0, _, y1] = s.selected_vector_bounds().unwrap().map(f64::from);
        invoke(&mut s, CommandId::AddLayer);
        invoke(&mut s, CommandId::Move);
        click_with(&mut s, tool, 200, 2, [x0 + 4., (y0 + y1) * 0.5]);
        assert!(s.state.text_typing.is_some(), "{tool:?}: a second click still opens it");
    }
}

#[test]
fn a_tap_in_the_words_is_counted_and_a_drag_through_them_is_not() {
    for tool in CLICKERS {
        let mut s = typing_session();
        start_text(&mut s);
        write(&mut s, "one two");
        let [x, y, _, height] = s.state.text_typing.as_ref().unwrap().caret_rect;
        let view = s.state.camera.input_transform();
        let at = |back: f32| view.map(Point { x: (x - back) * s.surface_scale(), y: (y + height * 0.5) * s.surface_scale() });
        let [end, middle] = [at(2.), at(30.)].map(|at| [at.x, at.y].map(f64::from));
        let taps = |s: &UiSession<Recorder>| s.state.text_typing.as_ref().unwrap().taps;
        let before = taps(&s);
        click_with(&mut s, tool, 1_000, 1, end);
        assert_eq!(taps(&s), before + 1, "{tool:?}");
        drag_text(&mut s, 3_000, tool, &[end, middle, middle]);
        assert_eq!(taps(&s), before + 1, "{tool:?}");
    }
}

#[test]
fn sync_text_typing_view_publishes_canvas_text_open_and_retap_before_frame() {
    let mut s = typing_session();
    let point = surface_at(&s, TEXT_AT);
    let pen = |phase, seq| PenEvent {
        device_id: 1, sequence: seq, timestamp_ns: seq * 1_000_000, view_revision: 0,
        surface_position: point, pressure: if phase == PenPhase::Up { 0.0 } else { 0.6 },
        tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, phase,
        tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
    };
    s.pen(pen(PenPhase::Down, 1));
    s.pen(pen(PenPhase::Up, 2));
    assert!(!s.sync_text_typing_view());
    assert!(s.state.text_typing.is_none());

    invoke(&mut s, CommandId::Text);
    s.pen(pen(PenPhase::Down, 3));
    assert!(!s.sync_text_typing_view());
    s.pen(pen(PenPhase::Up, 4));
    assert!(s.sync_text_typing_view());
    assert_eq!(s.state.text_typing.as_ref().map(|v| v.taps), Some(0));
    assert!(!s.sync_text_typing_view());

    s.pen(pen(PenPhase::Down, 5));
    s.pen(pen(PenPhase::Up, 6));
    assert!(s.sync_text_typing_view());
    assert_eq!(s.state.text_typing.as_ref().map(|v| v.taps), Some(1));
}
#[test]
fn while_typing_two_clicks_take_a_word_and_three_a_paragraph() {
    for tool in CLICKERS {
        let mut s = typing_session();
        start_text(&mut s);
        write(&mut s, "one two\nthree");
        step(&mut s, TextMove::Start, TextSpan::All, false);
        step(&mut s, TextMove::Right, TextSpan::Letter, false);
        let [x, y, _, height] = s.state.text_typing.as_ref().unwrap().caret_rect;
        let view = s.state.camera.input_transform();
        let inside = view.map(Point { x: x * s.surface_scale(), y: (y + height * 0.5) * s.surface_scale() });
        for (clicks, first, selected) in [(1, 100, [1, 1]), (2, 300, [0, 3]), (3, 500, [0, 8])] {
            click_with(&mut s, tool, first, clicks, [inside.x, inside.y].map(f64::from));
            assert_eq!(typed(&s).1, selected, "{clicks} clicks with {tool:?}");
        }
    }
}

#[test]
fn a_selected_text_offers_editing_instead_of_points() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "Hello");
    text(&mut s, TextAction::Done);
    let bar = s.state.canvas_bar.clone().expect("a bar for the selected text");
    let labels: Vec<_> = bar.items.iter().map(|item| match &item.option { ToolOption::Action { state, .. } => state.id.label().to_string(), _ => item.label.to_string() }).collect();
    assert_eq!(labels[0], "Edit Text");
    assert!(!labels.iter().any(|label| label.contains("Points")), "{labels:?}");
    let more = format!("{:?}", s.canvas_bar_menu(bar.context, bar.items.len()).unwrap());
    for paths_only in ["JoinPaths", "SimplifyPaths", "EditPoints"] { assert!(!more.contains(paths_only), "{paths_only} means nothing for a text"); }
    text(&mut s, TextAction::Edit);
    assert_eq!(typed(&s).0, "Hello");
    text(&mut s, TextAction::Done);
    s.input(UiInput::Key { latin: None, key: "enter".into(), pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    assert_eq!(typed(&s).0, "Hello", "Enter edits the selected text");
}

#[test]
fn the_text_tool_shows_itself_in_the_tool_set() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    let labels: Vec<_> = s.current_tool_set().subtools.iter().map(|item| (item.label.to_string(), item.selected)).collect();
    assert_eq!(
        labels,
        [
            ("Text".to_owned(), true),
            ("Oval Balloon".to_owned(), false),
            ("Rounded Balloon".to_owned(), false),
            ("Cloud Balloon".to_owned(), false),
            ("Burst Balloon".to_owned(), false),
            ("Wavy Balloon".to_owned(), false),
        ]
    );
}

#[test]
fn moving_selecting_copying_and_pasting_work_as_in_any_text() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "red blue");
    step(&mut s, TextMove::Left, TextSpan::Word, true);
    assert_eq!(typed(&s).1, [8, 4]);
    text(&mut s, TextAction::Copy);
    assert_eq!(s.take_copied_text().as_deref(), Some("blue"));
    text(&mut s, TextAction::Cut);
    assert_eq!((typed(&s).0.as_str(), s.take_copied_text().as_deref()), ("red ", Some("blue")));
    step(&mut s, TextMove::Start, TextSpan::Line, false);
    text(&mut s, TextAction::Paste { text: "blue".into() });
    assert_eq!(typed(&s), ("bluered ".into(), [4, 4]));
    text(&mut s, TextAction::Write { write: TextWrite::text("\n") });
    step(&mut s, TextMove::Up, TextSpan::Letter, false);
    assert_eq!(typed(&s).1, [0, 0]);
    step(&mut s, TextMove::Down, TextSpan::Letter, true);
    assert_eq!(typed(&s).1, [0, 5]);
    text(&mut s, TextAction::SelectAll);
    text(&mut s, TextAction::Paste { text: "a\r\nb".into() });
    assert_eq!(typed(&s), ("a\nb".into(), [3, 3]));
}

#[test]
fn words_from_an_input_method_show_before_they_are_chosen_and_join_one_step() {
    let mut s = typing_session();
    start_text(&mut s);
    let compose = |preedit: Option<&str>, commit: Option<&str>| TextAction::Write { write: TextWrite {
        preedit: preedit.map(Into::into), commit: commit.map(Into::into), ..TextWrite::default()
    } };
    text(&mut s, compose(Some("と"), None));
    text(&mut s, compose(Some("とうきょう"), None));
    assert_eq!(saved_words(&s), ["とうきょう"], "the drawing shows the word being composed");
    assert_eq!(typed(&s), (String::new(), [0, 0]), "the keyboard still owns it");
    assert!(s.state.text_typing.as_ref().unwrap().composing);
    text(&mut s, compose(None, Some("東京")));
    assert_eq!((typed(&s), saved_words(&s)), (("東京".into(), [6, 6]), vec!["東京".to_owned()]));
    invoke(&mut s, CommandId::Undo);
    assert_eq!(typed(&s).0, "");
    text(&mut s, compose(Some("きょ"), None));
    text(&mut s, compose(None, None));
    assert_eq!((typed(&s).0.as_str(), saved_words(&s).len()), ("", 1));
    text(&mut s, TextAction::Done);
    assert!(saved_words(&s).is_empty());
}

#[test]
fn a_keyboard_that_corrects_a_word_leaves_the_look_of_its_letters() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "a loud");
    step(&mut s, TextMove::Left, TextSpan::Letter, false);
    step(&mut s, TextMove::Left, TextSpan::Letter, true);
    text(&mut s, TextAction::Look { look: TextLook::Size(90.) });
    step(&mut s, TextMove::End, TextSpan::All, false);
    let sizes = |s: &UiSession<Recorder>| {
        let story = saved_texts(s).remove(0).2;
        (0..story.text.len() as u64).map(|at| letter_style(&story, at).size == Some(90.)).collect::<Vec<_>>()
    };
    let again = |delete_before, preedit: Option<&str>, commit: Option<&str>| TextAction::Write { write: TextWrite {
        delete_before, preedit: preedit.map(Into::into), commit: commit.map(Into::into), ..TextWrite::default()
    } };
    text(&mut s, again(4, Some("loude"), None));
    text(&mut s, again(0, Some("louder"), None));
    text(&mut s, again(0, None, Some("louder")));
    assert_eq!(typed(&s), ("a louder".into(), [8, 8]));
    assert_eq!(sizes(&s), [false, false, false, false, true, false, false, false]);
    text(&mut s, again(0, None, Some("\r\n")));
    text(&mut s, again(1, None, Some("\r\n")));
    assert_eq!(typed(&s).0, "a louder\n");
}

#[test]
fn a_dragged_box_breaks_lines_at_its_width_and_grows_down() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    let corners = [[200., 200.], [300., 260.], [500., 320.]].map(|at| surface_at(&s, at));
    press(&mut s, 10, &corners);
    lay_out(&mut s);
    text(&mut s, TextAction::Look { look: TextLook::Size(60.) });
    write(&mut s, "wide words wrap into several lines here");
    let (layer, item, ..) = saved_texts(&s).remove(0);
    let object = s.engine.document().scene().vector_layer(layer).unwrap();
    let Some(Record::Text(saved)) = object.record(object.find(item).unwrap()) else { panic!("the text is saved") };
    let TextState::Editable { frame, .. } = saved.state() else { panic!("the text can be edited") };
    let [width, height] = frame.size.unwrap();
    assert!((width - 300.).abs() < 2. && height > 180., "the box keeps its width and grows: {:?}", [width, height]);
    let caret = s.state.text_typing.as_ref().unwrap().caret_rect;
    step(&mut s, TextMove::Start, TextSpan::All, false);
    assert!(caret[1] > s.state.text_typing.as_ref().unwrap().caret_rect[1], "the last line sits below the first");
}

fn saved_place(s: &UiSession<Recorder>) -> ([f64; 4], Option<[f64; 2]>) {
    let (layer, item, ..) = saved_texts(s).remove(0);
    let object = s.engine.document().scene().vector_layer(layer).unwrap();
    let Some(Record::Text(saved)) = object.record(object.find(item).unwrap()) else { panic!("the text is saved") };
    let TextState::Editable { frame, .. } = saved.state() else { panic!("the text can be edited") };
    (object.items_bounds(&std::collections::BTreeSet::from([item])).unwrap(), frame.size)
}
fn drag_text(s: &mut UiSession<Recorder>, first: u64, tool: layer_engine::ToolKind, points: &[[f64; 2]]) {
    for (at, point) in points.iter().enumerate() {
        let phase = if at == 0 { PenPhase::Down } else if at + 1 == points.len() { PenPhase::Up } else { PenPhase::Move };
        let mut e = event(s, first + at as u64, phase, 0.5);
        (e.surface_position, e.tool) = (surface_at(s, *point), tool);
        s.pen(e);
        s.frame((first + at as u64) * 10_000_000, (first + at as u64) * 10_000_000).unwrap();
        lay_out(s);
    }
}

#[test]
fn while_typing_the_border_moves_the_text_and_a_side_wraps_it_again() {
    let mouse = layer_engine::ToolKind::Mouse;
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    drag_text(&mut s, 10, mouse, &[[200., 200.], [300., 260.], [500., 320.]]);
    text(&mut s, TextAction::Look { look: TextLook::Size(40.) });
    write(&mut s, "wide words wrap here");
    let (at, Some([width, height])) = saved_place(&s) else { panic!("a box") };
    let steps = s.engine.undo_len();
    drag_text(&mut s, 30, mouse, &[[350., 197.], [360., 210.], [380., 247.]]);
    let (moved, size) = saved_place(&s);
    assert!((moved[0] - at[0] - 30.).abs() < 1. && (moved[1] - at[1] - 50.).abs() < 1., "{at:?} {moved:?}");
    assert_eq!((size, typed(&s).0.as_str()), (Some([width, height]), "wide words wrap here"));
    drag_text(&mut s, 50, mouse, &[[532., 280.], [480., 280.], [382., 280.]]);
    let (narrow, Some([narrower, taller])) = saved_place(&s) else { panic!("a box") };
    assert!((width - narrower - 150.).abs() < 1. && taller > height, "the words wrap again at the same size: {width} {narrower} {height} {taller}");
    assert!((narrow[0] - moved[0]).abs() < 1., "the other side stays");
    assert_eq!(s.engine.undo_len(), steps + 2);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(saved_place(&s).1, Some([width, height]));
    invoke(&mut s, CommandId::Undo);
    assert_eq!(saved_place(&s).0, at);
    click_text(&mut s, 70, [198., 215.]);
    assert_eq!(typed(&s).1, [0, 0], "a click on the border puts the caret beside it");
}

#[test]
fn a_box_handle_answers_over_its_whole_square_and_a_tap_on_it_still_reaches_the_letters() {
    for (tool, inside) in [(layer_engine::ToolKind::Mouse, 4.), (layer_engine::ToolKind::Finger, 10.)] {
        for end in [false, true] {
            let mut s = typing_session();
            invoke(&mut s, CommandId::Text);
            drag_text(&mut s, 10, layer_engine::ToolKind::Mouse, &[[200., 200.], [300., 260.], [500., 320.]]);
            text(&mut s, TextAction::Look { look: TextLook::Size(40.) });
            write(&mut s, "wide words wrap here and here");
            let (at, Some([width, height])) = saved_place(&s) else { panic!("a box") };
            let inward = if end { -inside } else { inside } * s.document_per_logical_point();
            let grab = [at[0] + if end { width } else { 0. } + inward, at[1] + height * 0.5];
            let to = [grab[0] + if end { -100. } else { 100. }, grab[1]];
            drag_text(&mut s, 30, tool, &[grab, to, to]);
            let (_, Some([narrower, _])) = saved_place(&s) else { panic!("a box") };
            assert!((width - narrower - 100.).abs() < 1., "{tool:?} {end}: {width} {narrower}");
            invoke(&mut s, CommandId::Undo);
            let near = [at[0] + inside * s.document_per_logical_point(), at[1] + height * 0.5];
            click_with(&mut s, tool, 100, 2, near);
            lay_out(&mut s);
            let (words, [from, to]) = typed(&s);
            assert_eq!(&words[from as usize..to as usize], "here", "{tool:?}: a double click on the handle selects the word under it");
        }
    }
}

#[test]
fn a_side_also_wraps_a_text_that_was_typed_after_a_click() {
    let mouse = layer_engine::ToolKind::Mouse;
    for flow in [TextFlow::Horizontal, TextFlow::Vertical] {
        let mut s = typing_session();
        start_text(&mut s);
        text(&mut s, TextAction::Look { look: TextLook::Size(40.) });
        text(&mut s, TextAction::Look { look: TextLook::Flow(flow) });
        write(&mut s, "words in a long line");
        let axis = usize::from(flow == TextFlow::Vertical);
        let first = |s: &mut UiSession<Recorder>| {
            step(s, TextMove::Start, TextSpan::All, false);
            s.state.text_typing.as_ref().unwrap().caret_rect
        };
        let (at, None) = saved_place(&s) else { panic!("no box yet") };
        let before = first(&mut s);
        let mut side = [(at[0] + at[2]) * 0.5, (at[1] + at[3]) * 0.5];
        side[axis] = at[2 + axis] + 2.;
        let mut to = side;
        to[axis] -= (at[2 + axis] - at[axis]) * 0.5;
        drag_text(&mut s, 30, mouse, &[side, to, to]);
        let (_, Some(size)) = saved_place(&s) else { panic!("a box") };
        assert!(size[axis] < (at[2 + axis] - at[axis]) * 0.6 && size[1 - axis] > 80., "{flow:?} wraps: {size:?}");
        let after = first(&mut s);
        assert!((0..2).all(|i| (before[i] - after[i]).abs() < 2.), "{flow:?}: the first line stays where it was: {before:?} {after:?}");
        invoke(&mut s, CommandId::Undo);
        assert_eq!(saved_place(&s).1, None);
    }
}

#[test]
fn a_finger_starts_and_leaves_a_text_whatever_fingers_do_elsewhere() {
    for (mode, pen_seen) in [(FingerDrawing::On, false), (FingerDrawing::Auto, true), (FingerDrawing::MoveCanvas, false), (FingerDrawing::Off, false)] {
        let mut s = typing_session();
        s.set_device_class(DeviceClass::Tablet);
        s.state.settings.finger_drawing = mode;
        s.state.settings.pen_seen = pen_seen;
        invoke(&mut s, CommandId::Text);
        let outside = surface_at(&s, [TEXT_AT[0], TEXT_AT[1] + 120.]);
        let mut now = 0;
        let mut touch = |s: &mut UiSession<Recorder>, id, phase, at: Point| {
            now += 40;
            finger_sample(s, id, phase, [at.x, at.y], now);
            finger_frames(s, now);
            lay_out(s);
        };
        let at = surface_at(&s, TEXT_AT);
        for phase in [ContactPhase::Down, ContactPhase::Up] { touch(&mut s, 1, phase, at); }
        if mode == FingerDrawing::Off {
            assert!(s.state.text_typing.is_none(), "Off ignores single-finger taps on empty canvas");
            click_text(&mut s, 10, TEXT_AT);
            assert!(s.state.text_typing.is_some());
        } else {
            assert!(s.state.text_typing.is_some(), "a tap starts a text when fingers are {mode:?}");
        }
        write(&mut s, "one two");
        for (phase, down) in [(ContactPhase::Down, 0.), (ContactPhase::Move, 60.), (ContactPhase::Up, 60.)] {
            for id in [2, 3] { touch(&mut s, id, phase, Point { x: outside.x + 90. * id as f32, y: outside.y + down }); }
        }
        assert!(s.state.text_typing.is_some(), "two fingers move the canvas and typing goes on when fingers are {mode:?}");
        now += 2000;
        let mut touch = |s: &mut UiSession<Recorder>, phase| {
            now += 40;
            finger_sample(s, 4, phase, [outside.x, outside.y], now);
            finger_frames(s, now);
        };
        for phase in [ContactPhase::Down, ContactPhase::Up] { touch(&mut s, phase); }
        assert_eq!(s.state.text_typing.is_none(), mode != FingerDrawing::Off, "a tap outside ends it except in Off ({mode:?})");
        assert_eq!(saved_words(&s), ["one two"]);
    }
}

#[test]
fn a_typed_emoji_keeps_its_picture_through_saving_reopening_and_editing() {
    let pictures = |s: &UiSession<Recorder>| {
        let (layer, item, _, result) = saved_texts(s).remove(0);
        let object = s.engine.document().scene().vector_layer(layer).unwrap();
        let Some(Record::Text(text)) = object.record(object.find(item).unwrap()) else { panic!("a text") };
        let drawn = result.playback.ink.iter().filter(|draw| matches!(draw, layer_core::authored::text::ResultDraw::Image { .. })).count();
        let kept = text.media.iter().filter(|slot| matches!(object.slots()[**slot], layer_core::authored::vector::Slot::Image(_))).count();
        (drawn, kept, object.slots().len())
    };
    let own = FONTS.add(include_bytes!("../../layer-text/tests/fonts/bitmap-emoji.ttf")[..].into(), [7; 32]).unwrap();
    let mut s = typing_session();
    start_text(&mut s);
    s.know_fonts(&FONTS.known());
    font(&mut s, &own);
    write(&mut s, "a😀");
    assert_eq!(pictures(&s), (1, 1, 3));
    write(&mut s, "😀");
    assert_eq!(pictures(&s), (2, 1, 3), "the same picture is kept once");
    text(&mut s, TextAction::Done);
    let mut opened = reopened(&s);
    assert_eq!(pictures(&opened), (2, 1, 3));
    let (layer, item, ..) = saved_texts(&opened).remove(0);
    opened.edit_text(layer, item, None).unwrap();
    write(&mut opened, "b");
    assert_eq!((saved_words(&opened), pictures(&opened)), (vec!["a😀😀b".to_string()], (2, 1, 3)));
    for _ in 0..3 { text(&mut opened, TextAction::Erase { forward: false, span: TextSpan::Letter }); }
    assert_eq!((saved_words(&opened), pictures(&opened)), (vec!["a".to_string()], (0, 0, 2)), "a picture nobody shows is dropped");
}

#[test]
fn a_finger_gets_round_handles_to_change_what_is_selected() {
    let finger = layer_engine::ToolKind::Finger;
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "one two three");
    let balls = |s: &mut UiSession<Recorder>| {
        let mut segments = Vec::new();
        s.append_text_overlay(&mut segments);
        let surface = |p: [f32; 2]| { let scale = s.surface_scale(); s.state.camera.input_transform().map(Point { x: p[0] * scale, y: p[1] * scale }) };
        segments.iter().filter(|segment| segment.marker == layer_render::CursorSegment::BALL)
            .map(|segment| { let p = surface([(segment.from[0] + segment.to[0]) * 0.5, (segment.from[1] + segment.to[1]) * 0.5]); [f64::from(p.x), f64::from(p.y)] }).collect::<Vec<_>>()
    };
    let [x0, y0, x1, y1] = saved_place(&s).0;
    let middle = [(x0 + x1) * 0.45, (y0 + y1) * 0.5];
    for first in [20, 24] { drag_text(&mut s, first, finger, &[middle, middle]); }
    assert_eq!(typed(&s).1, [4, 7]);
    let [start, end] = balls(&mut s)[..] else { panic!("two handles") };
    assert!(start[1] < end[1] && start[0] < end[0]);
    drag_text(&mut s, 100, finger, &[end, [end[0] + 20., end[1]], [x1 + 30., end[1]]]);
    assert_eq!(typed(&s).1, [4, 13], "the end handle takes more letters");
    let start = balls(&mut s)[0];
    drag_text(&mut s, 120, finger, &[start, [x0, start[1]], [x0 - 30., start[1]]]);
    assert_eq!(typed(&s).1, [13, 0]);
    drag_text(&mut s, 200, layer_engine::ToolKind::Mouse, &[middle, middle]);
    assert!(balls(&mut s).is_empty(), "a mouse needs no handles");
}

#[test]
fn the_canvas_makes_room_for_a_keyboard_and_returns_when_it_goes() {
    let mut s = typing_session();
    s.set_viewport([1000., 700.], [1000, 700]).unwrap();
    let keyboard = |s: &mut UiSession<Recorder>, keyboard| { s.dispatch(UiAction::Phone { action: crate::PhoneAction::Metrics {
        native: [0.; 2], native_counts: [0; 2], insets: [0.; 4], corners: [0.; 4], safe_area: [0.; 4], gesture_insets: [0.; 4],
        bars_visible: false, status_bar_top: 0., movable: false, keyboard,
    } }).unwrap(); };
    let size = s.engine.document().composition().size;
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, [f64::from(size[0]) * 0.5, f64::from(size[1]) * 0.95]);
    write(&mut s, "low");
    let before = s.state.camera.translation;
    let bottom = |s: &UiSession<Recorder>| { let [_, y, _, height] = s.state.text_typing.as_ref().unwrap().caret_rect; y + height };
    assert!(bottom(&s) > 400.);
    keyboard(&mut s, 300.);
    assert!(bottom(&s) < 400., "the caret stays above the keyboard");
    let bar = settings_bar_area(&s.layout([1000., 700.]));
    assert!(bar.y + bar.height <= 400., "and so does the typing bar");
    write(&mut s, "er");
    keyboard(&mut s, 0.);
    assert_eq!(s.state.camera.translation, before);
    text(&mut s, TextAction::Done);
}

fn long_text_over_a_keyboard(size: f32) -> UiSession<Recorder> {
    let mut s = typing_session();
    s.set_viewport([400., 800.], [400, 800]).unwrap();
    s.dispatch(UiAction::Phone { action: crate::PhoneAction::Metrics {
        native: [0.; 2], native_counts: [0; 2], insets: [0.; 4], corners: [0.; 4], safe_area: [0.; 4], gesture_insets: [0.; 4],
        bars_visible: false, status_bar_top: 0., movable: false, keyboard: 300.,
    } }).unwrap();
    invoke(&mut s, CommandId::Text);
    text(&mut s, TextAction::Look { look: TextLook::Size(size) });
    click_text(&mut s, 10, [100., 60.]);
    text(&mut s, TextAction::Write { write: TextWrite::text(["words that go on"; 30].join("\n")) });
    s
}
fn caret_in_view(s: &UiSession<Recorder>) -> bool {
    let [x, y, width, height] = s.text_typing_view().unwrap().caret_rect;
    let area = s.typing_area().unwrap();
    x >= area.x && x + width <= area.x + area.width && y >= area.y && y + height <= area.y + area.height
}

#[test]
fn the_view_stands_still_while_a_value_of_a_long_text_is_dragged() {
    type Slide = fn(&mut UiSession<Recorder>, ContactPhase, f32) -> UiChange;
    let bar: Slide = |s, phase, value| s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase, value: Some(value), gesture_id: 1 }).unwrap();
    let properties: Slide = |s, phase, value| {
        let layer = occurrence_token(saved_texts(s)[0].0);
        let action = EffectAction::Number { layer, key: "text_size".into(), operation: crate::NumericOperation::Value { value: f64::from(value) } };
        s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action: Box::new(action) } }).unwrap()
    };
    for (place, slide, all) in [("settings bar", bar, true), ("Properties", properties, true), ("Properties", properties, false)] {
        for laid_out_at_release in [true, false] {
            for sizes in [[14., 24., 43.], [43., 30., 12.]] {
                let case = format!("{place}, all selected {all}, laid out at release {laid_out_at_release}, {sizes:?}");
                let mut s = long_text_over_a_keyboard(sizes[0]);
                if all { text(&mut s, TextAction::SelectAll); }
                let before = s.state.camera.clone();
                slide(&mut s, ContactPhase::Down, sizes[0]);
                for size in sizes {
                    let mut regions = slide(&mut s, ContactPhase::Move, size).regions;
                    if size == sizes[2] && !laid_out_at_release { break; }
                    while let Some(job) = s.take_text_layout() { regions |= s.finish_text_layout(job.run()).unwrap().regions; }
                    assert_eq!((&s.state.camera, regions & regions::CAMERA), (&before, 0), "{case}: moved at {size}");
                }
                slide(&mut s, ContactPhase::Up, sizes[2]);
                lay_out(&mut s);
                assert_eq!(letter_style(&saved_texts(&s)[0].2, 0).size, Some(f64::from(sizes[2])), "{case}");
                let moves = s.state.camera.revision - before.revision;
                assert_eq!(moves, u64::from(!all || sizes[2] < sizes[0]), "{case}");
                assert!(if all { s.selected_words_in_view() } else { caret_in_view(&s) }, "{case}");
            }
        }
    }
}

#[test]
fn a_view_that_cannot_follow_the_caret_any_further_comes_back_with_it() {
    let mut s = long_text_over_a_keyboard(80.);
    let limit = s.state.camera.clone();
    assert!(!caret_in_view(&s));
    for letter in "more".chars() {
        s.dispatch(UiAction::Text { action: TextAction::Write { write: TextWrite::text(letter) } }).unwrap();
        while let Some(job) = s.take_text_layout() { assert_eq!(s.finish_text_layout(job.run()).unwrap().regions & regions::CAMERA, 0); }
    }
    assert_eq!(s.state.camera, limit);
    text(&mut s, TextAction::SelectAll);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 14. }).unwrap();
    lay_out(&mut s);
    assert!(caret_in_view(&s));
}

#[test]
fn a_caret_taller_than_the_view_leaves_the_page_where_it_is() {
    let mut s = typing_session();
    s.set_viewport([1000., 500.], [1000, 500]).unwrap();
    start_text(&mut s);
    text(&mut s, TextAction::Look { look: TextLook::Size(900.) });
    write(&mut s, "i");
    let mut camera = s.state.camera.clone();
    camera.translation[1] -= 20.;
    let center = camera.view_center();
    s.show_camera(camera, center);
    let shown = s.state.camera.clone();
    for _ in 0..3 {
        write(&mut s, "i");
        assert_eq!(s.state.camera, shown);
    }
}

#[test]
fn the_text_cursor_shows_what_a_drag_would_do() {
    use crate::CanvasSystemCursor as Cursor;
    let mut s = typing_session();
    let over = |s: &mut UiSession<Recorder>, at: [f64; 2]| {
        let mut e = event(s, 900, PenPhase::Hover, 0.);
        (e.surface_position, e.tool) = (surface_at(s, at), layer_engine::ToolKind::Mouse);
        s.cursor_input(Some(e));
        s.canvas_system_cursor()
    };
    invoke(&mut s, CommandId::Text);
    assert_eq!(over(&mut s, [100., 100.]), Cursor::Text);
    drag_text(&mut s, 10, layer_engine::ToolKind::Mouse, &[[200., 200.], [300., 260.], [500., 320.]]);
    write(&mut s, "box");
    assert_eq!([[210., 210.], [503., 215.], [350., 197.], [700., 700.]].map(|at| over(&mut s, at)), [Cursor::Text, Cursor::EwResize, Cursor::Grab, Cursor::Text]);
    invoke(&mut s, CommandId::Pencil);
    assert_eq!(over(&mut s, [210., 210.]), Cursor::Hidden);
}

#[test]
fn a_vertical_text_runs_down_and_remembers_the_choice() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    text(&mut s, TextAction::Look { look: TextLook::Flow(TextFlow::Vertical) });
    click_text(&mut s, 10, TEXT_AT);
    write(&mut s, "東京へ");
    assert_eq!(saved_texts(&s)[0].2.writing, Some(WritingMode::VerticalRl));
    let [_, _, width, height] = s.state.text_typing.as_ref().unwrap().caret_rect;
    assert!(width > height, "the caret lies across the column");
    step(&mut s, TextMove::Up, TextSpan::Letter, false);
    assert_eq!(typed(&s).1, [6, 6]);
    write(&mut s, "\n");
    step(&mut s, TextMove::Right, TextSpan::Letter, false);
    assert!(typed(&s).1[0] < 6, "Right goes to the column before");
}

#[test]
fn choosing_a_tool_a_layer_or_another_drawing_keeps_the_words() {
    let below = |s: &UiSession<Recorder>| s.engine.document().scene().order().first().copied().unwrap();
    let leaves: [fn(&mut UiSession<Recorder>, OccurrenceHandle); 3] = [
        |s, _| { invoke(s, CommandId::Pencil); },
        |s, layer| { s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(layer), mask: false } }).unwrap(); },
        |s, _| { s.prepare_document_action().unwrap(); },
    ];
    for leave in leaves {
        let mut s = typing_session();
        let layer = below(&s);
        start_text(&mut s);
        s.dispatch(UiAction::Text { action: TextAction::Write { write: TextWrite::text("keep me") } }).unwrap();
        leave(&mut s, layer);
        assert!(!s.typing.open());
        assert_eq!(saved_words(&s), ["keep me"]);
    }
}

#[test]
fn saving_while_typing_writes_every_letter_and_typing_goes_on() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "saved");
    s.dispatch(UiAction::Text { action: TextAction::Write { write: TextWrite::text("!") } }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
    assert_eq!(saved_words(&s), ["saved!"]);
    assert_eq!(typed(&s).0, "saved!");
}

#[test]
fn size_font_and_color_change_the_selected_letters_or_the_next_ones() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "big small");
    let first = s.state.tool_settings.iter().find(|setting| setting.id == "size").unwrap().value;
    step(&mut s, TextMove::Left, TextSpan::Word, true);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 20. }).unwrap();
    lay_out(&mut s);
    let size = |s: &UiSession<Recorder>, at| letter_style(&saved_texts(s)[0].2, at).size;
    assert_eq!((size(&s, 0), size(&s, 5)), (Some(f64::from(first)), Some(20.)));
    let paint = |s: &UiSession<Recorder>, at| letter_style(&saved_texts(s)[0].2, at).paint.clone();
    let before = paint(&s, 0);
    let red = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Definition { color: red } }).unwrap();
    lay_out(&mut s);
    assert_eq!(paint(&s, 0), before);
    assert_ne!(paint(&s, 5), before, "a color goes to the selected letters");
    step(&mut s, TextMove::End, TextSpan::All, false);
    font(&mut s, "bangers");
    write(&mut s, "z");
    assert_eq!((drawn_font(&s, 0).as_deref(), drawn_font(&s, 9).as_deref()), (Some("bangers"), Some("bangers")), "a font chosen with nothing selected goes to all the words and the next letters");
}

fn pick_red(s: &mut UiSession<Recorder>) {
    let color = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Definition { color } }).unwrap();
    lay_out(s);
}
fn select_letters(s: &mut UiSession<Recorder>, anchor: u32, focus: u32) {
    text(s, TextAction::Write { write: TextWrite { selection: Some([anchor, focus]), ..TextWrite::default() } });
}
fn erase_letter(s: &mut UiSession<Recorder>, forward: bool) { text(s, TextAction::Erase { forward, span: TextSpan::Letter }); }
fn with_red_in_brackets(s: &UiSession<Recorder>) -> String {
    let story = saved_texts(s)[0].2.clone();
    let red = |at: usize| letter_style(&story, at as u64).paint.as_ref().is_some_and(|paint| matches!(&*paint.entries, [layer_core::authored::vector::PaintEntry::Fill(fill)]
        if fill.paint == layer_core::authored::vector::Paint::color(s.state.colors.foreground)));
    let (mut shown, mut inside) = (String::new(), false);
    for (at, letter) in story.text.char_indices() {
        let in_red = letter != '\n' && red(at);
        if in_red != inside { shown.push(if inside { ']' } else { '[' }); inside = in_red; }
        shown.push(letter);
    }
    if inside { shown.push(']'); }
    shown
}
fn text_with_red(words: &str, red: std::ops::Range<u32>) -> UiSession<Recorder> {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, words);
    select_letters(&mut s, red.start, red.end);
    pick_red(&mut s);
    s
}

#[test]
fn letters_typed_after_a_deletion_look_like_the_deleted_ones() {
    type Way = (&'static str, fn(&mut UiSession<Recorder>, u32, u32));
    let write_with = |s: &mut UiSession<Recorder>, write| text(s, TextAction::Write { write });
    let ways: [Way; 10] = [
        ("Backspace on a selection", |s, from, to| { select_letters(s, from, to); erase_letter(s, false); }),
        ("Delete on a selection made backwards", |s, from, to| { select_letters(s, to, from); erase_letter(s, true); }),
        ("Cut", |s, from, to| { select_letters(s, to, from); text(s, TextAction::Cut); }),
        ("typing over a selection", |s, from, to| select_letters(s, from, to)),
        ("Backspace letter by letter", |s, from, to| { select_letters(s, to, to); for _ in from..to { erase_letter(s, false); } }),
        ("Backspace by a screen keyboard", |s, from, to| { select_letters(s, to, to); for _ in from..to { text(s, TextAction::Write { write: TextWrite { delete_before: 1, ..TextWrite::default() } }); } }),
        ("a word given up in an input method", |s, from, to| {
            select_letters(s, from, to);
            text(s, TextAction::Write { write: TextWrite { preedit: Some("k".into()), ..TextWrite::default() } });
            text(s, TextAction::Write { write: TextWrite::default() });
        }),
        ("undo of letters typed after it", |s, from, to| { select_letters(s, from, to); erase_letter(s, false); write(s, "x"); invoke(s, CommandId::Undo); lay_out(s); }),
        ("undo and redo of it", |s, from, to| { select_letters(s, from, to); erase_letter(s, false); for command in [CommandId::Undo, CommandId::Redo] { invoke(s, command); lay_out(s); } }),
        ("a new size after it", |s, from, to| { select_letters(s, from, to); erase_letter(s, false); s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 20. }).unwrap(); lay_out(s); }),
    ];
    let places = [("old", 0, "[new]"), ("a old", 2, "a [new]"), ("old b", 0, "[new] b"), ("a old b", 2, "a [new] b"), ("a\nold", 2, "a\n[new]"), ("old\nb", 0, "[new]\nb"), ("a\nold\nb", 2, "a\n[new]\nb")];
    for (words, from, expected) in places {
        for (way, delete) in ways {
            let mut s = text_with_red(words, from..from + 3);
            delete(&mut s, from, from + 3);
            write(&mut s, "n");
            for (preedit, commit) in [(Some("e"), None), (None, Some("ew"))] { write_with(&mut s, TextWrite { preedit: preedit.map(Into::into), commit: commit.map(Into::into), ..TextWrite::default() }); }
            assert_eq!(with_red_in_brackets(&s), expected, "{words:?}, {way}");
        }
        let mut s = text_with_red(words, from..from + 3);
        select_letters(&mut s, from, from);
        for _ in 0..3 { erase_letter(&mut s, true); }
        write(&mut s, "new");
        let starts_line = from == 0 || words.as_bytes()[from as usize - 1] == b'\n';
        assert_eq!(with_red_in_brackets(&s), if starts_line { expected.to_owned() } else { expected.replace(['[', ']'], "") }, "{words:?}, Delete letter by letter keeps the look at the caret");
    }
    let mut s = text_with_red("a old", 2..5);
    select_letters(&mut s, 2, 5);
    erase_letter(&mut s, false);
    step(&mut s, TextMove::Start, TextSpan::All, false);
    step(&mut s, TextMove::End, TextSpan::All, false);
    write(&mut s, "b");
    assert_eq!(with_red_in_brackets(&s), "a b", "the look leaves with the caret");
}

#[test]
fn a_blank_line_keeps_the_look_of_its_letters() {
    let there_and_back = |s: &mut UiSession<Recorder>| for to in [TextMove::Up, TextMove::Down] { step(s, to, TextSpan::Letter, false); };
    let mut s = text_with_red("one\ntwo", 4..7);
    erase_letter(&mut s, false);
    there_and_back(&mut s);
    write(&mut s, "x");
    assert_eq!(with_red_in_brackets(&s), "one\n[x]", "its letters were deleted");

    let mut s = text_with_red("one\n\n", 0..5);
    select_letters(&mut s, 5, 5);
    write(&mut s, "x");
    select_letters(&mut s, 4, 4);
    write(&mut s, "y");
    assert_eq!(with_red_in_brackets(&s), "[one]\n[y]\n[x]", "it was selected with the others");

    let mut s = text_with_red("one", 0..3);
    select_letters(&mut s, 0, 0);
    write(&mut s, "\n");
    select_letters(&mut s, 0, 0);
    write(&mut s, "x");
    assert_eq!(with_red_in_brackets(&s), "[x]\n[one]", "it was made in front of a line");

    let mut s = text_with_red("one", 0..3);
    write(&mut s, "a\nb");
    select_letters(&mut s, 0, 2);
    text(&mut s, TextAction::Copy);
    select_letters(&mut s, 3, 3);
    write(&mut s, "\n");
    let clip = s.take_copied_text().unwrap();
    text(&mut s, TextAction::Paste { text: clip.to_string() });
    write(&mut s, "x");
    assert_eq!(with_red_in_brackets(&s), "[a]\n[b]\n[a]\n[x]", "it was pasted");

    let mut s = text_with_red("one\n", 4..4);
    text(&mut s, TextAction::SelectAll);
    text(&mut s, TextAction::Copy);
    let clip = s.take_copied_text().unwrap();
    text(&mut s, TextAction::Paste { text: clip.to_string() });
    write(&mut s, "x");
    assert_eq!(with_red_in_brackets(&s), "one\n[x]", "it was copied with its own look");

    for reopen in [false, true] {
        let mut s = typing_session();
        start_text(&mut s);
        write(&mut s, "one\n");
        pick_red(&mut s);
        if reopen { text(&mut s, TextAction::Done); text(&mut s, TextAction::Edit); step(&mut s, TextMove::End, TextSpan::All, false); } else { there_and_back(&mut s); }
        write(&mut s, "x");
        assert_eq!(with_red_in_brackets(&s), "one\n[x]", "a color picked on it, opened again: {reopen}");
    }
}

#[test]
fn a_look_picked_at_the_caret_waits_for_the_next_letters() {
    let picked = || text_with_red("one", 3..3);
    let mut s = picked();
    erase_letter(&mut s, false);
    write(&mut s, "x");
    assert_eq!(with_red_in_brackets(&s), "on[x]", "a letter deleted first");

    let mut s = text_with_red("one\n", 4..4);
    erase_letter(&mut s, false);
    write(&mut s, "x");
    assert_eq!(with_red_in_brackets(&s), "one[x]", "a line break deleted first");

    let mut s = text_with_red("one\n\ntwo", 4..5);
    write(&mut s, "x");
    assert_eq!(with_red_in_brackets(&s), "one\n[x]two", "a line break typed over");

    let compose = |s: &mut UiSession<Recorder>, delete_before, word: &str| s.dispatch(UiAction::Text { action: TextAction::Write { write: TextWrite { delete_before, preedit: Some(word.into()), ..TextWrite::default() } } }).unwrap();
    for laid_out in [false, true] {
        let mut s = picked();
        compose(&mut s, 0, "k");
        if laid_out { lay_out(&mut s); }
        invoke(&mut s, CommandId::Undo);
        erase_letter(&mut s, false);
        write(&mut s, "x");
        assert_eq!(with_red_in_brackets(&s), "on[x]", "a composed word undone first, laid out: {laid_out}");
    }

    let mut s = picked();
    compose(&mut s, 3, "onex");
    text(&mut s, TextAction::Write { write: TextWrite::text("onex") });
    write(&mut s, "y");
    assert_eq!(with_red_in_brackets(&s), "one[xy]", "the keyboard takes the word up again");

    let mut s = text_with_red("one", 0..0);
    step(&mut s, TextMove::End, TextSpan::All, false);
    compose(&mut s, 0, "k");
    pick_red(&mut s);
    write(&mut s, "x");
    assert_eq!(with_red_in_brackets(&s), "onek[x]", "picked while a word is composed");

    let mut s = picked();
    text(&mut s, TextAction::Write { write: TextWrite { delete_before: 3, commit: Some("two ".into()), ..TextWrite::default() } });
    write(&mut s, "x");
    assert_eq!(with_red_in_brackets(&s), "two [x]", "a word corrected first");

    let mut s = picked();
    let layer = occurrence_token(saved_texts(&s)[0].0);
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "text_size".into(), value: layer_core::EffectValue::Number(50.) } }).unwrap();
    lay_out(&mut s);
    write(&mut s, "x");
    assert_eq!(with_red_in_brackets(&s), "one[x]", "the size of the text changed first");
    assert_eq!([0, 3].map(|at| letter_style(&saved_texts(&s)[0].2, at).size), [Some(50.); 2]);

    let mut s = picked();
    write(&mut s, "x");
    select_letters(&mut s, 0, 0);
    write(&mut s, "y");
    invoke(&mut s, CommandId::Undo);
    write(&mut s, "z");
    assert_eq!(with_red_in_brackets(&s), "zone[x]", "Undo brings no look from another place");
}

#[test]
fn a_look_goes_to_the_letters_selected_before_it() {
    for color in [true, false] {
        let mut s = typing_session();
        start_text(&mut s);
        write(&mut s, "a");
        for action in [TextAction::Write { write: TextWrite::text("b") }, TextAction::Step { to: TextMove::Left, span: TextSpan::Letter, extend: true }] {
            s.dispatch(UiAction::Text { action }).unwrap();
        }
        if color {
            pick_red(&mut s);
            write(&mut s, "x");
            assert_eq!(with_red_in_brackets(&s), "a[x]");
        } else {
            let layer = occurrence_token(saved_texts(&s)[0].0);
            s.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "text_size".into(), value: layer_core::EffectValue::Number(50.) } }).unwrap();
            lay_out(&mut s);
            let story = saved_texts(&s)[0].2.clone();
            assert_ne!(letter_style(&story, 0).size, Some(50.));
            assert_eq!(letter_style(&story, 1).size, Some(50.));
        }
    }
}

#[test]
fn letters_take_the_color_alone_when_the_brush_has_an_opacity() {
    let line = line_between([100., 400.], [700., 400.]);
    let square = closed_rect_subpath([200., 200., 300., 200.]);
    for (path, at) in [(None, TEXT_AT), (Some(line), [250., 402.]), (Some(square), [350., 300.])] {
        let mut s = path.map_or_else(typing_session, |path| path_session(vec![path]).0);
        s.dispatch(UiAction::SetBrushOpacity { value: 0.47 }).unwrap();
        invoke(&mut s, CommandId::Text);
        click_text(&mut s, 10, at);
        write(&mut s, "ab");
        let color = |s: &UiSession<Recorder>, at| super::text_letters::letter_paint_color(letter_style(&saved_texts(s)[0].2, at));
        assert_eq!(color(&s, 0), s.state.colors.foreground, "a new text at {at:?}");
        select_letters(&mut s, 1, 2);
        pick_red(&mut s);
        assert_eq!(with_red_in_brackets(&s), "a[b]", "a color picked while typing at {at:?}");
        assert_eq!(s.state.brush.opacity, 0.47);
    }
}

#[test]
fn a_color_picked_again_colors_the_letters_selected_since() {
    let mut s = text_with_red("one two", 4..7);
    select_letters(&mut s, 0, 3);
    pick_red(&mut s);
    assert_eq!(with_red_in_brackets(&s), "[one] [two]");
    let steps = s.engine.undo_len();
    pick_red(&mut s);
    assert_eq!(s.engine.undo_len(), steps, "red letters stay as they are");
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    select_letters(&mut s, 3, 4);
    pick_red(&mut s);
    assert_eq!(with_red_in_brackets(&s), "[one] [two]", "the background color leaves letters alone");
}

#[test]
fn the_next_letter_looks_as_shown_after_any_edits() {
    use super::text_words::Words;
    let mut seed = 0x2545_F491_4F6C_DD1D_u64;
    let mut roll = |sides: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % sides as u64) as usize };
    let story = Story::plain("one two\nthree", layer_core::authored::text::FontDescriptor { families: ["Sans".into()].into(), ..Default::default() }, CharStyle { size: Some(10.), ..CharStyle::new(0) }, Default::default(), layer_core::authored::text::WritingMode::HorizontalTb).unwrap();
    let mut words = Words::new(Arc::new(story), 0);
    let size_before = |words: &Words| letter_style(&words.story, words.selection.ordered().0 - 1).size;
    let mut clip = None;
    for turn in 0..3000 {
        let shown = words.style().size;
        let (from, to) = words.selection.ordered();
        let write = |words: &mut Words, write: TextWrite| words.write(&write, "en").unwrap();
        match roll(9) {
            0 | 1 => { let ends = [roll(words.text().len() + 1), roll(words.text().len() + 1)].map(|at| at as u32); write(&mut words, TextWrite { selection: Some(if roll(2) == 0 { ends } else { [ends[0]; 2] }), ..TextWrite::default() }); }
            2 => { let size = 20. + roll(5) as f64; words.restyle(|chars, _| chars.size = Some(size)).unwrap(); assert_eq!(words.style().size, Some(size), "turn {turn}: a size"); }
            3 => { write(&mut words, TextWrite::text("n")); assert_eq!(size_before(&words), shown, "turn {turn}: a letter"); }
            4 => {
                for preedit in ["k", "ka"] { write(&mut words, TextWrite { preedit: Some(preedit.into()), ..TextWrite::default() }); }
                if roll(2) == 0 { write(&mut words, TextWrite::text("ka")); assert_eq!(size_before(&words), shown, "turn {turn}: a composed word"); }
                else { write(&mut words, TextWrite::default()); assert_eq!(words.style().size, shown, "turn {turn}: a composed word given up"); }
            }
            5 => { write(&mut words, TextWrite::text("\n")); assert_eq!(words.style().size, shown, "turn {turn}: a new line"); }
            6 if from < to => { write(&mut words, TextWrite::text("")); assert_eq!(words.style().size, shown, "turn {turn}: a selection deleted"); }
            6 => write(&mut words, TextWrite { delete_before: 1, ..TextWrite::default() }),
            7 => { if from < to { clip = words.copy().unwrap(); } else { write(&mut words, TextWrite { delete_after: 1, ..TextWrite::default() }); assert_eq!(words.style().size, shown, "turn {turn}: Delete"); } }
            _ => if let Some(clip) = clip.as_ref().filter(|_| words.text().len() < 80) { words.paste(clip).unwrap(); },
        }
        if words.text().len() > 120 { words.select_all(); }
    }
}

#[test]
fn bold_and_italic_take_the_selected_letters_and_leave_no_trace_when_turned_off() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "plain loud");
    let marks = |s: &UiSession<Recorder>| s.state.text_typing.as_ref().map(|view| (view.bold, view.italic)).unwrap();
    let plain = saved_texts(&s)[0].2.clone();
    step(&mut s, TextMove::Left, TextSpan::Word, true);
    text(&mut s, TextAction::Look { look: TextLook::Bold(true) });
    text(&mut s, TextAction::Look { look: TextLook::Italic(true) });
    let story = saved_texts(&s)[0].2.clone();
    assert_eq!(marks(&s), (true, true));
    assert_eq!(letter_style(&story, 0), letter_style(&plain, 0), "only the selected word changes");
    assert_ne!(letter_style(&story, 7), letter_style(&plain, 7));
    text(&mut s, TextAction::Look { look: TextLook::Bold(false) });
    text(&mut s, TextAction::Look { look: TextLook::Italic(false) });
    assert_eq!((marks(&s), &*saved_texts(&s)[0].2), ((false, false), &*plain));
    step(&mut s, TextMove::End, TextSpan::All, false);
    text(&mut s, TextAction::Look { look: TextLook::Bold(true) });
    write(&mut s, "er");
    let story = saved_texts(&s)[0].2.clone();
    assert_eq!((letter_style(&story, 9), marks(&s)), (letter_style(&plain, 9), (true, false)));
    assert_ne!(letter_style(&story, 11), letter_style(&plain, 9), "Bold at the caret goes to the next letters");
}

#[test]
fn a_look_chosen_before_typing_starts_the_next_texts() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    text(&mut s, TextAction::Look { look: TextLook::Bold(true) });
    text(&mut s, TextAction::Look { look: TextLook::Align(TextSide::Center) });
    click_text(&mut s, 10, TEXT_AT);
    write(&mut s, "a");
    text(&mut s, TextAction::Look { look: TextLook::Bold(false) });
    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 40, [TEXT_AT[0], TEXT_AT[1] + 200.]);
    write(&mut s, "b");
    let looks = saved_texts(&s).iter().map(|(_, _, story, _)| (story.text.to_string(), story.fonts[letter_style(story, 0).face as usize].weight >= Some(600.), story.paragraphs[0].alignment)).collect::<Vec<_>>();
    let center = Some(layer_core::authored::text::TextAlign::Center);
    assert_eq!(looks, [("b".into(), false, center), ("a".into(), true, center)]);
}

#[test]
fn a_slow_layout_never_replaces_newer_words() {
    let mut s = typing_session();
    start_text(&mut s);
    let send = |s: &mut UiSession<Recorder>, letter: &str| s.dispatch(UiAction::Text { action: TextAction::Write { write: TextWrite::text(letter) } }).unwrap();
    send(&mut s, "a");
    let slow = s.take_text_layout().unwrap();
    assert!(s.take_text_layout().is_none(), "one layout per edit");
    send(&mut s, "b");
    let newest = s.take_text_layout().unwrap();
    s.finish_text_layout(newest.run()).unwrap();
    s.finish_text_layout(slow.run()).unwrap();
    assert_eq!(saved_words(&s), ["ab"]);
    let late = { send(&mut s, "c"); s.take_text_layout().unwrap() };
    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 40, [TEXT_AT[0], TEXT_AT[1] + 200.]);
    s.finish_text_layout(late.run()).unwrap();
    assert_eq!((typed(&s).0.as_str(), saved_words(&s)), ("", vec!["abc".to_owned()]));
}

#[test]
fn the_typing_bar_and_the_tool_offer_the_same_choices() {
    let mut s = typing_session();
    let ids = |options: Vec<&ToolOption>| options.into_iter().filter_map(|option| match option { ToolOption::Choice { id, .. } | ToolOption::Button { id, .. } if id.starts_with("text-") => Some(*id), _ => None }).collect::<Vec<_>>();
    invoke(&mut s, CommandId::Text);
    assert_eq!(ids(s.state.tool_extra.iter().collect()), ["text-font", "text-style", "text-align", "text-flow"]);
    assert!(s.state.settings_bar.as_ref().is_none_or(|bar| !bar.is_trial()));
    click_text(&mut s, 10, TEXT_AT);
    let bar = s.state.settings_bar.as_ref().expect("a bar while typing");
    assert_eq!(ids(bar.items.iter().map(|item| &item.option).collect()), ["text-font", "text-style", "text-align"]);
    let align = bar.items.iter().find(|item| matches!(item.option, ToolOption::Choice { id: "text-align", .. })).unwrap();
    let menu = s.canvas_bar_item_menu(bar.context, align).unwrap();
    assert_eq!(menu.sections.iter().map(|section| section.iter().filter(|item| item.selected == Some(true)).count()).collect::<Vec<_>>(), [1, 1, 0], "sides, direction and Reading share the Align menu");
    let reading_item = &menu.sections[2][0];
    assert_eq!((reading_item.label.as_str(), reading_item.hint.as_str(), reading_item.enabled), ("Reading…", "F2", true));
    assert!(matches!(
        &reading_item.action,
        Some(UiAction::Control { input: ControlInput::Activate { action, .. } })
            if **action == UiAction::Text { action: TextAction::OpenReading }
    ));
    assert!(bar.items.iter().any(|item| matches!(&item.option, ToolOption::Numeric(field) if field.id == "size")));
    let measure = CanvasBarMeasure { items: vec![110., 118., 72., 36.], completion: vec![36.; 2], more: 32., height: 36., gap: 4., ..measure(bar, 0.) };
    let fit = |width| fit_settings_bar_in(bar, &measure, width, true);
    let shown = |width| fit(width).items.into_iter().map(|item| item.id.to_string()).collect::<Vec<_>>();
    let phone_fit = fit(344.);
    assert_eq!(shown(344.), ["text-font", "size", "text-style", "text-align"]);
    assert!(phone_fit.items.iter().find(|i| i.id == "text-style").unwrap().compact);
    let tight_fit = fit(300.);
    assert_eq!(shown(300.), ["text-font", "size", "text-style"]);
    assert_eq!(bar.overflow_line_index(|id| tight_fit.items.iter().any(|r| r.id == id)), Some(3));
    assert_eq!(shown(700.), ["text-font", "size", "text-style", "text-align"]);
    let done = bar.completion.iter().find(|item| item.accent).expect("Done");
    let ToolOption::Choice { items, .. } = &done.option else { panic!("a button") };
    assert_eq!(items[0].action, UiAction::Text { action: TextAction::Done });
    assert!(s.state.canvas_bar.is_none(), "one bar at a time");
    let both = [TextLook::Bold(true), TextLook::Italic(true)].map(|look| {
        text(&mut s, TextAction::Look { look });
        let bar = s.state.settings_bar.as_ref().unwrap();
        bar.items.iter().find(|item| matches!(item.option, ToolOption::Choice { id: "text-style", .. })).unwrap().both_choices(&s.state.localization)
    });
    assert_eq!(both, [None, Some("Bold · Italic".into())]);
    text(&mut s, TextAction::Write { write: TextWrite::text("東京") });
    text(&mut s, TextAction::Write { write: TextWrite { preedit: Some("あ".into()), preedit_cursor: Some([0, 3]), ..Default::default() } });
    let f2 = || UiInput::Key { key: "F2".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None };
    let f2_composing = s.input(f2()).unwrap();
    assert!(f2_composing.handled && s.state.text_typing.as_ref().unwrap().reading.is_none(), "F2 waits for composition to finish");
    text(&mut s, TextAction::Write { write: TextWrite { preedit: Some(String::new()), ..Default::default() } });
    let f2_open = s.input(f2()).unwrap();
    assert!(f2_open.handled && s.state.text_typing.as_ref().unwrap().reading.as_ref().is_some_and(|r| r.base.as_ref() == "東京"), "F2 opens reading in typing outside composition");
    text(&mut s, TextAction::CancelReading);
    text(&mut s, TextAction::Done);
    assert!(s.state.settings_bar.as_ref().is_none_or(|bar| !bar.is_trial()));
    let f2_closed = s.input(f2()).unwrap();
    assert!(!f2_closed.handled && s.state.text_typing.is_none(), "F2 does not open reading outside typing");
}

#[test]
fn a_text_from_a_newer_version_can_be_picked_but_not_retyped() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "later");
    text(&mut s, TextAction::Done);
    let (layer, item, ..) = saved_texts(&s).remove(0);
    let object = s.engine.document().scene().vector_layer(layer).unwrap();
    let Some(Record::Text(known)) = object.record(object.find(item).unwrap()) else { panic!("the text is saved") };
    const LATER_FIELD: [u8; 4] = [0xe0, 0x07, 1, 0];
    let newer = TextItem::new(item, known.story_slot, known.result_slot, [&*known.frame_bytes, &LATER_FIELD].concat().into());
    let newer = VectorObject::with_slots(VectorObject::from_records(vec![Record::Text(Box::new(newer))]).chunks().to_vec(), object.slots().clone());
    let (layer, edit) = s.engine.document().create_vector_layer_edit("Newer", newer, None, 0).unwrap();
    s.engine.apply_edit(edit).unwrap();
    s.layer_action(LayerAction::SelectContent { id: occurrence_token(layer) }).unwrap();
    s.select_vector_items(layer, std::collections::BTreeSet::from([item])).unwrap();
    invoke(&mut s, CommandId::Move);
    let bar = s.state.canvas_bar.clone().expect("a bar for the selected text");
    let edit = bar.items.iter().find_map(|entry| entry.action_state(&UiAction::Text { action: TextAction::Edit })).expect("the bar still names the text");
    assert!(!edit.enabled && edit.tooltip.contains("newer version"), "{}", edit.tooltip);
    let refused = s.dispatch(UiAction::Text { action: TextAction::Edit }).unwrap_err();
    assert!(refused.contains("newer version") && s.state.text_typing.is_none(), "{refused}");
}

#[test]
fn a_text_on_a_locked_layer_stays_closed_and_says_why() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "locked");
    text(&mut s, TextAction::Done);
    let (layer, ..) = saved_texts(&s).remove(0);
    s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: occurrence_token(layer), value: true } }).unwrap();
    let bounds = s.engine.document().scene().vector_layer(layer).unwrap().items_bounds(&std::collections::BTreeSet::from([saved_texts(&s)[0].1])).unwrap();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 200, [bounds[0] + 2., (bounds[1] + bounds[3]) * 0.5]);
    text(&mut s, TextAction::Done);
    assert_eq!(saved_words(&s), ["locked"]);
}

#[test]
fn ten_fonts_tried_in_the_drawer_leave_one_undo_step_and_one_recent_font() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "Boom");
    toggle_fonts(&mut s);
    let view = fonts_view(&s);
    assert_eq!(view.source, DrawerPickerSource::Set { key: DrawerPickerSetKey::FontGroup { group: FontGroup::Comic } });
    assert!(view.rows.iter().any(|row| row.item.selected && row.key == DrawerPickerRowKey::Font { pick: FontPick::plain("comic-neue") }));
    for row in view.rows.iter().skip(1).take(10) {
        s.dispatch(row.item.action.clone()).unwrap();
        lay_out(&mut s);
        assert_eq!(fonts_view(&s).rows.iter().filter(|row| row.item.selected).count(), 1, "the drawer stays open");
    }
    let last = view.rows[10].key.clone();
    assert!(s.state.settings.fonts.recent.is_empty(), "nothing is remembered while trying");
    toggle_fonts(&mut s);
    assert!(s.state.customization.drawer.is_none());
    let recent = s.state.settings.fonts.recent.clone();
    assert_eq!(recent.iter().map(|pick| DrawerPickerRowKey::Font { pick: pick.clone() }).collect::<Vec<_>>(), [last]);
    assert_eq!(drawn_font(&s, 0).as_deref(), Some(&*recent[0].font));
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_eq!((drawn_font(&s, 0).as_deref(), saved_words(&s)), (Some("comic-neue"), vec!["Boom".to_owned()]), "one step for all of them");
    text(&mut s, TextAction::Done);
    text(&mut s, TextAction::New);
    write(&mut s, "New");
    assert_eq!(s.typing_font().as_ref(), Some(&recent[0].font), "new text starts in the font chosen last");
}

#[test]
fn a_new_text_starts_where_the_panels_leave_the_canvas_in_view() {
    let mut s = typing_session();
    let [width, height] = s.state.camera.viewport.map(|side| side as f32);
    s.state.camera.work_area = [width * 0.5, height * 0.25, width * 0.25, height * 0.5];
    s.new_text().unwrap();
    let view = s.state.camera.input_transform();
    let [start, end] = [[0.5, 0.25], [0.75, 0.75]].map(|[x, y]| view.map(Point { x: width * x, y: height * y }));
    let [left, top, right, bottom] = s.typed_bounds().unwrap();
    assert!(start.x <= left && right <= end.x && start.y <= top && bottom <= end.y, "{left} {top} {right} {bottom}");
}

#[test]
fn going_back_to_the_first_font_leaves_no_step_and_nothing_recent() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "Boom");
    toggle_fonts(&mut s);
    for id in ["bangers", "caveat", "comic-neue"] { font(&mut s, id); }
    toggle_fonts(&mut s);
    assert_eq!((drawn_font(&s, 0).as_deref(), s.state.settings.fonts.recent.len()), (Some("comic-neue"), 0));
    invoke(&mut s, CommandId::Undo);
    assert!(saved_texts(&s).is_empty(), "the first undo takes the words back, not a font");
}

#[test]
fn the_last_font_tapped_wins_and_words_keep_their_look_until_it_arrives() {
    let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
    let mut s = typing_session_with(&fonts);
    let arrive = |s: &mut UiSession<Recorder>| {
        fetch_all(&fonts);
        s.fonts_arrived();
        lay_out_with(s, &fonts);
    };
    let ask = |s: &mut UiSession<Recorder>, action| {
        s.dispatch(UiAction::Text { action }).unwrap();
        if let Some(job) = s.take_text_layout() { s.finish_text_layout(job.run()).unwrap(); }
    };
    let tap = |id: &str| TextAction::Font { pick: FontPick::plain(id), group: None };
    invoke(&mut s, CommandId::Text);
    let point = surface_at(&s, TEXT_AT);
    press(&mut s, 10, &[point, point]);
    ask(&mut s, TextAction::Write { write: TextWrite::text("Boom") });
    assert!(saved_texts(&s).is_empty(), "letters wait for their first font");
    arrive(&mut s);
    ask(&mut s, tap("bangers"));
    ask(&mut s, tap("caveat"));
    assert_eq!(drawn_font(&s, 0).as_deref(), Some("comic-neue"), "the shown letters stay until the font arrives");
    arrive(&mut s);
    assert_eq!(drawn_font(&s, 0).as_deref(), Some("caveat"));
    ask(&mut s, tap("oswald"));
    text(&mut s, TextAction::Done);
    assert_eq!((drawn_font(&s, 0).as_deref(), saved_words(&s)), (Some("caveat"), vec!["Boom".to_owned()]), "leaving keeps the font on the canvas");
}

#[test]
fn a_browser_asks_once_for_the_computers_fonts_and_the_row_leaves_with_the_answer() {
    use crate::device_fonts::DeviceFace;
    let group = DrawerPickerSetKey::FontGroup { group: FontGroup::Device };
    let last = |s: &UiSession<Recorder>| fonts_view(s).sets.last().map(|set| (set.key == group, set.label.to_string(), set.count)).unwrap();
    for (allowed, fonts_there) in [(true, 1), (false, 0)] {
        let fonts = LibraryFonts::new(MENU_FONT_FILE);
        fonts.offer_device();
        let mut s = typing_session();
        start_text(&mut s);
        write(&mut s, "Boom");
        s.know_fonts(&fonts.known());
        toggle_fonts(&mut s);
        let open = fonts_view(&s).source.clone();
        assert_eq!(last(&s), (true, "Use this computer's fonts…".into(), 0));
        s.dispatch(UiAction::BrushLibrary { action: crate::BrushLibraryAction::SelectDrawerPickerSet { key: group.clone() } }).unwrap();
        assert!(s.state.requests.iter().any(|request| matches!(request.kind, HostRequestKind::UseDeviceFonts)));
        assert_eq!((fonts_view(&s).source.clone(), fonts_view(&s).note.clone()), (open.clone(), None), "nothing moves until the browser answers");
        fonts.know_device(DeviceFace::named("Komik", "Komik", "Regular", "Komik").into_iter().filter(|_| allowed).collect());
        s.know_fonts(&fonts.known());
        s.show_device_fonts();
        let view = fonts_view(&s);
        if !allowed {
            assert!(!last(&s).0 && view.source == open);
            continue;
        }
        assert_eq!(last(&s), (true, "This device".into(), fonts_there));
        assert_eq!((view.rows.len(), view.note.as_deref()), (1, Some("These may look different on other devices.")));
        assert_eq!(view.source, DrawerPickerSource::Set { key: group.clone() });
        s.dispatch(view.rows[0].item.action.clone()).unwrap();
        assert!(s.take_text_layout().is_some());
        let used = &s.state.settings.fonts.groups;
        assert!(!used.contains_key("device-komik"), "{used:?}");
    }
}

#[test]
fn the_font_drawer_searches_and_marks_favorites() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "도망쳐!");
    toggle_fonts(&mut s);
    assert_eq!(fonts_view(&s).source, DrawerPickerSource::Set { key: DrawerPickerSetKey::FontGroup { group: FontGroup::Korean } }, "Korean words open the Korean fonts");
    let library = |action| UiAction::BrushLibrary { action };
    s.dispatch(library(crate::BrushLibraryAction::SetSearch { query: "helvetica".into() })).unwrap();
    let found = fonts_view(&s);
    assert_eq!((&found.source, found.rows[0].location.as_deref()), (&DrawerPickerSource::Search, Some("Like Helvetica")));
    text(&mut s, TextAction::FavoriteFont { pick: FontPick::plain("caveat"), favorite: true });
    s.dispatch(library(crate::BrushLibraryAction::SelectDrawerPickerSet { key: DrawerPickerSetKey::FontGroup { group: FontGroup::Recent } })).unwrap();
    let recent = fonts_view(&s);
    assert_eq!((recent.search_query.as_str(), recent.rows.len(), recent.rows[0].favorite), ("", 1, Some(true)));
    s.dispatch(library(crate::BrushLibraryAction::SetSearch { query: "noto".into() })).unwrap();
    toggle_fonts(&mut s);
    toggle_fonts(&mut s);
    assert_eq!(fonts_view(&s).search_query, "", "search is empty the next time");
}

#[test]
fn typing_a_letter_publishes_once_when_layout_arrives() {
    let mut s = typing_session();
    start_text(&mut s);
    let on_write = s
        .dispatch(UiAction::Text { action: TextAction::Write { write: TextWrite::text("a") } })
        .unwrap();
    assert_eq!((on_write.regions, on_write.canvas_wake), (0, false), "typing waits for layout before publishing");
    assert_eq!(typed(&s).0, "a");
    let job = s.take_text_layout().expect("layout job queued");
    let on_finish = s.finish_text_layout(job.run()).unwrap();
    assert_ne!(on_finish.regions & regions::DOCUMENT, 0, "layout arrival publishes once");
    assert_eq!(saved_words(&s), ["a"]);
}

#[test]
fn layer_opacity_changes_while_typing_undo_and_redo_with_words() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "Boom");
    let (layer, ..) = saved_texts(&s).remove(0);
    let tok = occurrence_token(layer);
    let opacity = |s: &UiSession<Recorder>| s.engine.document().scene().occurrence(layer).map(|occ| occ.opacity);

    s.dispatch(UiAction::Effect { action: EffectAction::LayerOpacity { layer: tok, opacity: 0.7 } }).unwrap();
    for (phase, v) in [(ContactPhase::Down, 0.5), (ContactPhase::Move, 0.4), (ContactPhase::Up, 0.3)] {
        let action = Box::new(EffectAction::LayerOpacity { layer: tok, opacity: v });
        s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action } }).unwrap();
    }
    write(&mut s, "!");
    assert_eq!((typed(&s).0.as_str(), opacity(&s)), ("Boom!", Some(0.3)));

    let expect_undo = [("Boom", Some(0.3)), ("Boom", Some(0.7)), ("Boom", Some(1.0)), ("", None)];
    for (words, op) in expect_undo {
        invoke(&mut s, CommandId::Undo);
        assert_eq!((typed(&s).0.as_str(), opacity(&s)), (words, op));
    }
    let expect_redo = [("Boom", Some(1.0)), ("Boom", Some(0.7)), ("Boom", Some(0.3)), ("Boom!", Some(0.3))];
    for (words, op) in expect_redo {
        invoke(&mut s, CommandId::Redo);
        assert_eq!((typed(&s).0.as_str(), opacity(&s)), (words, op));
    }
    text(&mut s, TextAction::Done);
    assert_eq!((saved_words(&s), opacity(&s)), (vec!["Boom!".to_owned()], Some(0.3)));
}

#[test]
fn steady_state_text_layout_matches_full_refresh_at_every_step() {
    let assert_matches_full = |s: &mut UiSession<Recorder>, step: &str| {
        let saved_steady = s.typing.steady_key.clone();
        let mut got = serde_json::to_value(s.state()).unwrap();
        got["revision"] = serde_json::Value::Null;
        s.refresh_document();
        s.refresh_commands();
        let _ = s.changed(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::CANVAS_BAR, true);
        let mut full = serde_json::to_value(s.state()).unwrap();
        full["revision"] = serde_json::Value::Null;
        s.typing.steady_key = saved_steady;
        if got != full {
            let mut diffs = Vec::new();
            if let (Some(go), Some(fo)) = (got.as_object(), full.as_object()) {
                for (k, gv) in go {
                    if fo.get(k) != Some(gv) {
                        diffs.push(format!("{k}: got={gv} vs full={:?}", fo.get(k)));
                    }
                }
            }
            panic!("UiState mismatch at step '{step}':\n{}", diffs.join("\n"));
        }
    };
    let cmd_refreshes = || test_support::COMMAND_REFRESHES.with(std::cell::Cell::get);

    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    drag_text(&mut s, 10, layer_engine::ToolKind::Mouse, &[[200., 200.], [300., 260.], [500., 320.]]);
    assert_matches_full(&mut s, "box_opened");

    for (i, ch) in "Hello world".chars().enumerate() {
        text(&mut s, TextAction::Write { write: TextWrite::text(ch) });
        assert_matches_full(&mut s, &format!("type_{i}_{ch}"));
    }

    step(&mut s, TextMove::Left, TextSpan::Word, true);
    assert_matches_full(&mut s, "select_word");
    for (i, ch) in "there".chars().enumerate() {
        text(&mut s, TextAction::Write { write: TextWrite::text(ch) });
        assert_matches_full(&mut s, &format!("type_over_selection_{i}_{ch}"));
    }

    text(&mut s, TextAction::SelectAll);
    assert_matches_full(&mut s, "select_all_for_delete");
    text(&mut s, TextAction::Erase { forward: false, span: TextSpan::Letter });
    assert_matches_full(&mut s, "delete_to_empty");

    text(&mut s, TextAction::Write { write: TextWrite::text("a") });
    assert_matches_full(&mut s, "retype_single_char");
    text(&mut s, TextAction::Erase { forward: false, span: TextSpan::Letter });
    assert_matches_full(&mut s, "delete_last_single_char");

    for (i, ch) in "one two".chars().enumerate() {
        text(&mut s, TextAction::Write { write: TextWrite::text(ch) });
        assert_matches_full(&mut s, &format!("retype_words_{i}_{ch}"));
    }
    text(&mut s, TextAction::Write { write: TextWrite::text("\n") });
    assert_matches_full(&mut s, "line_break");
    for (i, ch) in "next".chars().enumerate() {
        let before_cmds = cmd_refreshes();
        text(&mut s, TextAction::Write { write: TextWrite::text(ch) });
        if i >= 1 {
            assert_eq!(cmd_refreshes(), before_cmds, "steady letter '{ch}' on line 2 must use the fast path");
        }
        assert_matches_full(&mut s, &format!("after_line_break_{i}_{ch}"));
    }

    step(&mut s, TextMove::Left, TextSpan::Word, true);
    assert_matches_full(&mut s, "select_word_line2");
    for (i, ch) in "word".chars().enumerate() {
        let before_cmds = cmd_refreshes();
        text(&mut s, TextAction::Write { write: TextWrite::text(ch) });
        if i >= 1 {
            assert_eq!(cmd_refreshes(), before_cmds, "steady letter '{ch}' after line-2 replacement must use the fast path");
        }
        assert_matches_full(&mut s, &format!("type_over_line2_{i}_{ch}"));
    }

    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_matches_full(&mut s, "undo_in_text");
    invoke(&mut s, CommandId::Redo);
    lay_out(&mut s);
    assert_matches_full(&mut s, "redo_in_text");
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_matches_full(&mut s, "undo_before_retype");
    text(&mut s, TextAction::Write { write: TextWrite::text("!") });
    assert_matches_full(&mut s, "type_clearing_redo");

    step(&mut s, TextMove::Left, TextSpan::Word, true);
    text(&mut s, TextAction::Copy);
    assert_matches_full(&mut s, "copy_selection");
    step(&mut s, TextMove::End, TextSpan::All, false);
    text(&mut s, TextAction::Paste { text: " pasted".into() });
    assert_matches_full(&mut s, "paste_text");

    step(&mut s, TextMove::Left, TextSpan::Word, true);
    text(&mut s, TextAction::Look { look: TextLook::Bold(true) });
    assert_matches_full(&mut s, "toggle_bold_selection");
    step(&mut s, TextMove::End, TextSpan::All, false);
    text(&mut s, TextAction::Write { write: TextWrite::text("b") });
    assert_matches_full(&mut s, "type_after_bold");
    text(&mut s, TextAction::Look { look: TextLook::Bold(false) });
    assert_matches_full(&mut s, "toggle_bold_off_at_caret");
    text(&mut s, TextAction::Write { write: TextWrite::text("c") });
    assert_matches_full(&mut s, "type_after_bold_off");

    let [_x0, y0, x1, y1] = s.typed_bounds().unwrap().map(f64::from);
    let side = [x1 + 3., (y0 + y1) * 0.5];
    drag_text(&mut s, 100, layer_engine::ToolKind::Mouse, &[side, [side[0] - 80., side[1]], [side[0] - 120., side[1]]]);
    assert_matches_full(&mut s, "drag_box_side");
    let [bx0, by0, bx1, _] = s.typed_bounds().unwrap().map(f64::from);
    let top = [(bx0 + bx1) * 0.5, by0 - 3.];
    drag_text(&mut s, 140, layer_engine::ToolKind::Mouse, &[top, [top[0] + 40., top[1] + 25.], [top[0] + 60., top[1] + 40.]]);
    assert_matches_full(&mut s, "drag_box_border");
    text(&mut s, TextAction::Write { write: TextWrite::text("x") });
    assert_matches_full(&mut s, "type_after_drag_box");

    s.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
    let saving = s.state.requests.iter().find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } })).unwrap().id;
    s.capture_project_save(saving).unwrap();
    let fp = crate::DestinationFingerprint::read(&b"typed"[..]).unwrap();
    let location = DocumentLocation { uri: "file:///typed.capy".into(), name: "typed.capy".into() };
    s.complete_save(saving, Some(crate::Place::Outside(location)), crate::FileOutcome::Verified(fp), None).unwrap();
    assert!(!s.state.document_file.modified);
    assert_matches_full(&mut s, "after_save");

    text(&mut s, TextAction::Write { write: TextWrite::text("1") });
    assert!(s.state.document_file.modified);
    assert_matches_full(&mut s, "first_letter_after_save");
    let before_cmds = cmd_refreshes();
    text(&mut s, TextAction::Write { write: TextWrite::text("2") });
    assert_eq!(cmd_refreshes(), before_cmds, "second letter after save returns to fast path");
    assert_matches_full(&mut s, "second_letter_after_save");

    text(&mut s, TextAction::Done);
    assert_matches_full(&mut s, "done_typing");

    text(&mut s, TextAction::Edit);
    text(&mut s, TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false });
    text(&mut s, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: true });
    let pick = s.letter_box().unwrap().letters.at([0.5, 0.5]);
    let mut e = event(&s, 200, PenPhase::Down, 0.5);
    e.surface_position = surface_at(&s, pick);
    s.pen(e);
    s.frame(200 * 10_000_000, 200 * 10_000_000).unwrap();
    lay_out(&mut s);
    let mut e = event(&s, 201, PenPhase::Move, 0.5);
    e.surface_position = surface_at(&s, [pick[0] + 24., pick[1] + 12.]);
    s.pen(e);
    s.frame(201 * 10_000_000, 201 * 10_000_000).unwrap();
    lay_out(&mut s);
    assert!(s.quiet_preview_active() && s.quiet_refresh_owed, "live letter drag stays in quiet preview");
    let mut e = event(&s, 202, PenPhase::Up, 0.5);
    e.surface_position = surface_at(&s, [pick[0] + 24., pick[1] + 12.]);
    s.pen(e);
    s.frame(202 * 10_000_000, 202 * 10_000_000).unwrap();
    lay_out(&mut s);
    assert!(!s.quiet_preview_active() && !s.quiet_refresh_owed, "letter drag release flushes deferred refresh");
    assert_matches_full(&mut s, "letter_drag_commit");
}

#[test]
fn readings_ten_word_journey_ten_undos_redo_cancel_and_saved_bytes() {
    use layer_core::authored::text::{ReadingLayout, SpanBody};

    let reading_view = |s: &UiSession<Recorder>| s.state.text_typing.as_ref().and_then(|v| v.reading.clone());
    let reading_pairs = |s: &UiSession<Recorder>| -> Vec<(u64, u64, String, ReadingLayout)> {
        let story = &saved_texts(s)[0].2;
        story.spans.iter().flat_map(|sp| match &sp.body {
            SpanBody::Reading(r) => {
                let mut cur = sp.range.start;
                let layout = r.layout.unwrap_or(ReadingLayout::Apart);
                r.pairs.iter().map(move |p| {
                    let out = (cur, p.base_len, p.text.to_string(), layout);
                    cur += p.base_len;
                    out
                }).collect::<Vec<_>>()
            }
            _ => Vec::new(),
        }).collect()
    };

    let mut s = typing_session();
    start_text(&mut s);
    let words_str = "東京、今日、宇宙、強敵、台灣、山川、日本、大人、新約、明日";
    text(&mut s, TextAction::Write { write: TextWrite::text(words_str) });
    text(&mut s, TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false });

    let entries = [
        ("東京", "とう きょう"),
        ("今日", "きょう"),
        ("宇宙", "そら"),
        ("強敵", "とも"),
        ("台灣", "ㄊㄞˊ ㄨㄢ"),
        ("山川", "やま かわ"),
        ("日本", "に ほん"),
        ("大人", "おとな"),
        ("新約", "New York"),
        ("明日", "あした"),
    ];

    let base_undo = s.engine.undo_len();
    text(&mut s, TextAction::OpenReading);
    for (idx, (base, input)) in entries.iter().enumerate() {
        let view = reading_view(&s).expect("reading field open");
        assert_eq!(view.base.as_ref(), *base, "step {idx}");
        assert_eq!(view.can_prev, idx > 0);
        assert_eq!(view.can_next, idx + 1 < entries.len());
        assert_eq!(view.example.as_deref(), Some("とう きょう"));
        text(&mut s, TextAction::SetReadingInput { text: (*input).into() });
        text(&mut s, TextAction::ReadingNext);
    }
    assert!(reading_view(&s).is_none(), "Tab at end finishes");
    assert_eq!(s.engine.undo_len(), base_undo + 10, "each changed word gets one undo step");
    let all_pairs = reading_pairs(&s);
    assert_eq!(all_pairs.len(), 14, "4 split 2-char words + 6 whole words = 14 pairs");
    assert_eq!(all_pairs[0], (0, 3, "とう".into(), ReadingLayout::Apart));
    assert_eq!(all_pairs[1], (3, 3, "きょう".into(), ReadingLayout::Apart));
    assert_eq!(all_pairs[2].1, 6);
    assert_eq!(all_pairs[2].2, "きょう");
    assert!(all_pairs.iter().any(|p| p.2 == "ㄊㄞˊ" && p.3 == ReadingLayout::Zhuyin));
    assert!(all_pairs.iter().any(|p| p.2 == "ㄨㄢ" && p.3 == ReadingLayout::Zhuyin));
    assert!(all_pairs.iter().any(|p| p.2 == "New York" && p.3 == ReadingLayout::Apart));

    let reopened_s = reopened(&s);
    assert_eq!(saved_texts(&reopened_s)[0].2.spans, saved_texts(&s)[0].2.spans, "saved bytes preserve all 10 readings");

    for step in (0..10).rev() {
        invoke(&mut s, CommandId::Undo);
        let remaining = reading_pairs(&s).len();
        if step == 0 {
            assert_eq!(remaining, 0, "ten undos remove all ten words");
        } else {
            assert!(remaining < all_pairs.len(), "undo step {step}");
        }
    }
    for _ in 0..9 {
        invoke(&mut s, CommandId::Redo);
    }
    assert_eq!(s.engine.undo_len(), base_undo + 9);
    let ninth_pairs = reading_pairs(&s);
    assert!(!ninth_pairs.iter().any(|p| p.2 == "あした"));

    let last_start = words_str.rfind("明日").unwrap();
    text(&mut s, TextAction::Step { to: TextMove::End, span: TextSpan::All, extend: false });
    text(&mut s, TextAction::OpenReading);
    assert_eq!(reading_view(&s).unwrap().base.as_ref(), "明日");
    text(&mut s, TextAction::SetReadingInput { text: "みょうにち".into() });
    assert_eq!(reading_pairs(&s), ninth_pairs, "unaccepted draft never writes to document");
    assert_eq!(saved_texts(&reopened(&s))[0].2.spans, saved_texts(&s)[0].2.spans, "save sees only accepted readings");
    text(&mut s, TextAction::CancelReading);
    assert!(reading_view(&s).is_none());
    assert_eq!(s.engine.undo_len(), base_undo + 9, "cancelling 10th leaves 9");
    assert_eq!(reading_pairs(&s), ninth_pairs);
    let (_, [a, c]) = typed(&s);
    assert!(a as usize == words_str.len() && c as usize == words_str.len(), "cancel restores opening selection, got {a}..{c} (last_start={last_start})");
}

#[test]
fn readings_caret_affinities_soft_wrap_hard_breaks_partial_group_bulk_and_noop() {
    use layer_core::authored::text::{CaretAffinity, SpanBody};
    use layer_text::SelectionRange;

    let reading_view = |s: &UiSession<Recorder>| s.state.text_typing.as_ref().and_then(|v| v.reading.clone());
    let mut s = typing_session();
    start_text(&mut s);
    text(&mut s, TextAction::Write { write: TextWrite::text("東京 今日\n宇宙\u{2028}強敵") });

    let select_range = |s: &mut UiSession<Recorder>, a: usize, f: usize, aff: CaretAffinity| {
        s.set_typing_selection(SelectionRange { anchor: a as u64, focus: f as u64, focus_affinity: aff });
        s.refresh_document();
    };

    select_range(&mut s, 0, 6, CaretAffinity::Upstream);
    text(&mut s, TextAction::OpenReading);
    text(&mut s, TextAction::SetReadingInput { text: "とう きょう".into() });
    text(&mut s, TextAction::AcceptReading);

    select_range(&mut s, 3, 3, CaretAffinity::Upstream);
    text(&mut s, TextAction::OpenReading);
    let up = reading_view(&s).unwrap();
    assert_eq!((up.base.as_ref(), up.value.as_ref(), up.example.as_deref()), ("東", "とう", None));
    text(&mut s, TextAction::CancelReading);

    select_range(&mut s, 3, 3, CaretAffinity::Downstream);
    text(&mut s, TextAction::OpenReading);
    let down = reading_view(&s).unwrap();
    assert_eq!((down.base.as_ref(), down.value.as_ref()), ("京", "きょう"));
    let undo_before_noop = s.engine.undo_len();
    let spans_before_noop = saved_texts(&s)[0].2.spans.clone();
    text(&mut s, TextAction::AcceptReading);
    assert_eq!(s.engine.undo_len(), undo_before_noop, "unchanged accept is no-op");
    assert_eq!(saved_texts(&s)[0].2.spans, spans_before_noop);

    let kyou_start = "東京 ".len();
    select_range(&mut s, kyou_start, kyou_start + 6, CaretAffinity::Upstream);
    text(&mut s, TextAction::OpenReading);
    text(&mut s, TextAction::SetReadingInput { text: "きょう".into() });
    text(&mut s, TextAction::AcceptReading);

    select_range(&mut s, kyou_start, kyou_start + 3, CaretAffinity::Upstream);
    text(&mut s, TextAction::OpenReading);
    let partial = reading_view(&s).unwrap();
    assert_eq!((partial.base.as_ref(), partial.value.as_ref(), partial.remove_count), ("今日", "きょう", 1), "partial hit expands to whole multi-letter pair");
    text(&mut s, TextAction::SetReadingInput { text: "とう きょう えき".into() });
    assert!(!reading_view(&s).unwrap().invalid, "count mismatch waits for acceptance to show error");
    text(&mut s, TextAction::AcceptReading);
    let inv = reading_view(&s).unwrap();
    assert!(inv.invalid && inv.error.as_deref() == Some("3 readings for 2 characters."));
    assert!(inv.input_highlight.is_some());
    text(&mut s, TextAction::ReadingUndo);
    assert_eq!(reading_view(&s).unwrap().value.as_ref(), "きょう");
    text(&mut s, TextAction::ReadingRedo);
    assert_eq!(reading_view(&s).unwrap().value.as_ref(), "とう きょう えき");
    let undo_before_doc_undo = s.engine.undo_len();
    invoke(&mut s, CommandId::Undo);
    assert!(reading_view(&s).is_none(), "document Undo cancels open reading draft first");
    assert_eq!(s.engine.undo_len(), undo_before_doc_undo);

    select_range(&mut s, 0, kyou_start + 3, CaretAffinity::Upstream);
    text(&mut s, TextAction::OpenReading);
    let bulk = reading_view(&s).unwrap();
    assert_eq!((bulk.base.as_ref(), bulk.remove_count), ("東", 3), "multi-pair selection exposes bulk removal count");
    let undo_before_bulk = s.engine.undo_len();
    text(&mut s, TextAction::RemoveReading);
    assert!(reading_view(&s).is_none());
    assert_eq!(s.engine.undo_len(), undo_before_bulk + 1, "bulk removal is one undo step");
    assert!(saved_texts(&s)[0].2.spans.iter().all(|sp| !matches!(sp.body, SpanBody::Reading(_))));
    let (_, [sel_a, sel_c]) = typed(&s);
    assert_eq!((sel_a as usize, sel_c as usize), (0, kyou_start + 6), "bulk removal keeps expanded selection");

    let lf_start = "東京 今日\n".len();
    let ls_start = "東京 今日\n宇宙\u{2028}".len();
    select_range(&mut s, kyou_start, ls_start + 6, CaretAffinity::Upstream);
    text(&mut s, TextAction::OpenReading);
    assert_eq!(reading_view(&s).unwrap().base.as_ref(), "今日");
    text(&mut s, TextAction::ReadingNext);
    assert_eq!(reading_view(&s).unwrap().base.as_ref(), "宇宙", "steps across LF hard break");
    assert_eq!(typed(&s).1, [lf_start as u32, (lf_start + 6) as u32]);
    text(&mut s, TextAction::ReadingNext);
    assert_eq!(reading_view(&s).unwrap().base.as_ref(), "強敵", "steps across U+2028 hard break");
    text(&mut s, TextAction::ReadingPrevious);
    assert_eq!(reading_view(&s).unwrap().base.as_ref(), "宇宙");
    text(&mut s, TextAction::CancelReading);

    select_range(&mut s, "東京".len(), "東京 ".len(), CaretAffinity::Upstream);
    assert_eq!(s.dispatch(UiAction::Text { action: TextAction::OpenReading }).unwrap_err(), "Select the letters first.");

    let mut s_wrap = typing_session();
    invoke(&mut s_wrap, CommandId::Text);
    let p0 = surface_at(&s_wrap, [200., 200.]);
    let p1 = surface_at(&s_wrap, [242., 280.]);
    press(&mut s_wrap, 10, &[p0, p1]);
    lay_out(&mut s_wrap);
    text(&mut s_wrap, TextAction::Write { write: TextWrite::text("東京都心") });
    text(&mut s_wrap, TextAction::SelectAll);
    text(&mut s_wrap, TextAction::OpenReading);
    assert_eq!(reading_view(&s_wrap).unwrap().base.as_ref(), "東京都心", "soft-wrapped selection stays one target");
}

#[test]
fn readings_locked_target_stale_replies_preview_and_tap_across_balloons() {
    use layer_core::authored::text::SpanBody;

    let reading_view = |s: &UiSession<Recorder>| s.state.text_typing.as_ref().and_then(|v| v.reading.clone());
    let mut s = typing_session();
    start_text(&mut s);
    text(&mut s, TextAction::Write { write: TextWrite::text("東京") });
    text(&mut s, TextAction::Done);
    let (layer1, item1, ..) = saved_texts(&s)[0].clone();

    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 60, [TEXT_AT[0], TEXT_AT[1] + 180.]);
    text(&mut s, TextAction::Write { write: TextWrite::text("台灣") });
    text(&mut s, TextAction::Done);
    let (layer2, item2, ..) = saved_texts(&s).into_iter().find(|(l, ..)| *l != layer1).unwrap();

    s.layer_action(LayerAction::SelectContent { id: occurrence_token(layer1) }).unwrap();
    s.select_vector_items(layer1, [item1].into()).unwrap();
    invoke(&mut s, CommandId::Move);
    text(&mut s, TextAction::OpenReading);
    assert_eq!(reading_view(&s).unwrap().base.as_ref(), "東京", "opening from selected text object enters typing at first Han run");

    s.dispatch(UiAction::Text { action: TextAction::SetReadingInput { text: "とう".into() } }).unwrap();
    let slow = s.take_text_layout().expect("preview job 1");
    s.dispatch(UiAction::Text { action: TextAction::SetReadingInput { text: "とう きょう".into() } }).unwrap();
    let fast = s.take_text_layout().expect("preview job 2");
    s.finish_text_layout(fast.run()).unwrap();
    s.finish_text_layout(slow.run()).unwrap();
    assert_eq!(reading_view(&s).unwrap().value.as_ref(), "とう きょう");
    assert!(s.scene_preview_owner.is_some(), "live preview claims OpenText scene preview");
    assert!(saved_texts(&s).iter().find(|(l, ..)| *l == layer1).unwrap().2.spans.is_empty(), "live preview does not mutate saved document");

    let b2 = s.engine.document().scene().vector_layer(layer2).unwrap().items_bounds(&[item2].into()).unwrap();
    let off2 = s.engine.document().scene().occurrence_offset64(layer2);
    let tap2 = surface_at(&s, [(b2[0] + b2[2]) * 0.5 + off2[0], (b2[1] + b2[3]) * 0.5 + off2[1]]);
    press(&mut s, 200, &[tap2, tap2]);
    lay_out(&mut s);
    let story1 = saved_texts(&s).into_iter().find(|(l, ..)| *l == layer1).unwrap().2;
    assert!(story1.spans.iter().any(|sp| matches!(sp.body, SpanBody::Reading(_))), "tapping another balloon accepts old reading first");
    assert_eq!(reading_view(&s).unwrap().base.as_ref(), "台灣", "tapping another balloon opens its word");

    text(&mut s, TextAction::SetReadingInput { text: "ㄊㄞˊ ㄨㄢ".into() });
    let blank_pt = surface_at(&s, [20., 20.]);
    let layers_before_blank = layer_count(&s);
    press(&mut s, 300, &[blank_pt, blank_pt]);
    lay_out(&mut s);
    assert!(reading_view(&s).is_none(), "tapping blank canvas finishes reading");
    assert_eq!(layer_count(&s), layers_before_blank, "tapping blank canvas does not create a new text box");
    let story2 = saved_texts(&s).into_iter().find(|(l, ..)| *l == layer2).unwrap().2;
    assert!(story2.spans.iter().any(|sp| matches!(sp.body, SpanBody::Reading(_))), "tapping blank canvas keeps valid reading");

    text(&mut s, TextAction::OpenReading);
    assert_eq!(reading_view(&s).unwrap().base.as_ref(), "台");
    text(&mut s, TextAction::ReadingPrevious);
    assert_eq!(reading_view(&s).unwrap().base.as_ref(), "台", "Shift+Tab at start stays");
    text(&mut s, TextAction::SetReadingInput { text: String::new() });
    press(&mut s, 320, &[blank_pt, blank_pt]);
    lay_out(&mut s);
    assert!(reading_view(&s).is_none());
    assert!(saved_texts(&s).iter().find(|(l, ..)| *l == layer2).unwrap().2.spans.iter().any(|sp| matches!(sp.body, SpanBody::Reading(_))), "tapping blank canvas cancels pending deletion");

    text(&mut s, TextAction::OpenReading);
    assert_eq!(reading_view(&s).unwrap().base.as_ref(), "台");
    s.dispatch(UiAction::Text { action: TextAction::SetReadingInput { text: "ㄊㄞˋ".into() } }).unwrap();
    let cancelled_job = s.take_text_layout().expect("preview job before cancel");
    s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: occurrence_token(layer2), value: true } }).unwrap();
    assert!(reading_view(&s).is_none(), "locking active layer cancels open reading");
    s.finish_text_layout(cancelled_job.run()).unwrap();
    assert!(reading_view(&s).is_none() && s.scene_preview_owner.is_none(), "stale reply after cancel is ignored");
    assert!(s.dispatch(UiAction::Text { action: TextAction::OpenReading }).is_err(), "locked layer refuses opening reading");

    s.layer_action(LayerAction::SelectContent { id: occurrence_token(layer1) }).unwrap();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 360, [TEXT_AT[0] + 180., TEXT_AT[1]]);
    text(&mut s, TextAction::Write { write: TextWrite::text("大阪") });
    text(&mut s, TextAction::Done);
    let same_layer_items: Vec<ItemId> = saved_texts(&s).into_iter().filter(|(l, ..)| *l == layer1).map(|(_, id, ..)| id).collect();
    if same_layer_items.len() >= 2 {
        s.select_vector_items(layer1, same_layer_items.into_iter().collect()).unwrap();
        invoke(&mut s, CommandId::Move);
        assert_eq!(s.dispatch(UiAction::Text { action: TextAction::OpenReading }).unwrap_err(), "Choose one text box.");
    }
}

#[test]
fn readings_leave_text_keeps_valid_draft_drops_invalid_and_gates_examples_and_theme_error() {
    use layer_core::authored::text::SpanBody;

    let reading_view = |s: &UiSession<Recorder>| s.state.text_typing.as_ref().and_then(|v| v.reading.clone());
    let first_readings = |s: &UiSession<Recorder>| -> Vec<String> {
        saved_texts(s)[0].2.spans.iter().filter_map(|sp| match &sp.body {
            SpanBody::Reading(r) => Some(r.pairs.iter().map(|p| p.text.as_ref()).collect::<Vec<_>>().join(" ")),
            _ => None,
        }).collect()
    };

    let mut s = typing_session();
    start_text(&mut s);
    text(&mut s, TextAction::Write { write: TextWrite::text("東京") });
    text(&mut s, TextAction::OpenReading);
    text(&mut s, TextAction::SetReadingInput { text: "とう きょう".into() });
    invoke(&mut s, CommandId::Pen);
    lay_out(&mut s);
    assert!(reading_view(&s).is_none());
    assert_eq!(first_readings(&s), vec!["とう きょう"], "switching tool keeps a valid reading draft");

    let (layer1, item1, ..) = saved_texts(&s)[0].clone();
    s.edit_text(layer1, item1, None).unwrap();
    lay_out(&mut s);
    text(&mut s, TextAction::OpenReading);
    text(&mut s, TextAction::SetReadingInput { text: "とう きょ う".into() });
    invoke(&mut s, CommandId::Pen);
    lay_out(&mut s);
    assert_eq!(first_readings(&s), vec!["とう きょう"], "switching tool drops an invalid reading draft");

    s.edit_text(layer1, item1, None).unwrap();
    lay_out(&mut s);
    text(&mut s, TextAction::OpenReading);
    assert_eq!(reading_view(&s).unwrap().base.as_ref(), "京");
    text(&mut s, TextAction::SetReadingInput { text: "みやこ".into() });
    text(&mut s, TextAction::Done);
    assert_eq!(first_readings(&s), vec!["とう みやこ"], "Done in text bar keeps a valid reading draft");

    s.edit_text(layer1, item1, None).unwrap();
    lay_out(&mut s);
    text(&mut s, TextAction::OpenReading);
    text(&mut s, TextAction::SetReadingInput { text: "けい".into() });
    invoke(&mut s, CommandId::AddLayer);
    lay_out(&mut s);
    assert_eq!(first_readings(&s), vec!["とう けい"], "switching layers keeps a valid reading draft");

    s.layer_action(LayerAction::SelectContent { id: occurrence_token(layer1) }).unwrap();
    s.edit_text(layer1, item1, None).unwrap();
    lay_out(&mut s);
    text(&mut s, TextAction::OpenReading);
    text(&mut s, TextAction::SetReadingInput { text: "かえる".into() });
    text(&mut s, TextAction::CancelReading);
    text(&mut s, TextAction::Done);
    assert_eq!(first_readings(&s), vec!["とう けい"], "CancelReading still cancels the draft");

    s.edit_text(layer1, item1, None).unwrap();
    lay_out(&mut s);
    text(&mut s, TextAction::OpenReading);
    text(&mut s, TextAction::SetReadingInput { text: "かえる".into() });
    invoke(&mut s, CommandId::Undo);
    text(&mut s, TextAction::Done);
    assert_eq!(first_readings(&s), vec!["とう けい"], "Undo still cancels an open reading draft");

    let mut ex = typing_session();
    start_text(&mut ex);
    text(&mut ex, TextAction::Write { write: TextWrite::text("東京") });
    for (lang, expected) in [
        (UiLanguage::English, Some("とう きょう")),
        (UiLanguage::Japanese, Some("とう きょう")),
        (UiLanguage::TraditionalChinese, Some("ㄊㄞˊ ㄨㄢ")),
        (UiLanguage::SimplifiedChinese, None),
        (UiLanguage::Korean, None),
    ] {
        ex.set_localization(Localizer::shared(lang));
        text(&mut ex, TextAction::OpenReading);
        assert_eq!(reading_view(&ex).unwrap().example.as_deref(), expected, "example text for UI language {lang:?}");
        text(&mut ex, TextAction::CancelReading);
    }
    ex.set_localization(Localizer::shared(UiLanguage::English));
    text(&mut ex, TextAction::SelectAll);
    text(&mut ex, TextAction::Write { write: TextWrite::text("한국") });
    text(&mut ex, TextAction::OpenReading);
    assert_eq!(reading_view(&ex).unwrap().example.as_deref(), None, "Korean Hangul text shows no kana example even in English UI");
    text(&mut ex, TextAction::CancelReading);

    let mut err_s = typing_session();
    start_text(&mut err_s);
    text(&mut err_s, TextAction::Write { write: TextWrite::text("東京都") });
    text(&mut err_s, TextAction::OpenReading);
    text(&mut err_s, TextAction::SetReadingInput { text: "とう きょう".into() });
    text(&mut err_s, TextAction::AcceptReading);
    for theme in [Theme::Light, Theme::Dark] {
        err_s.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        let expected_rgb = err_s.state.palette.error.0;
        let expected_packed = layer_render::CursorSegment::band([0.; 2], [0.; 2], expected_rgb, 0.45, 1.).distance;
        let mut segs = Vec::new();
        err_s.append_text_overlay(&mut segs);
        assert!(
            segs.iter().any(|seg| (seg.distance - expected_packed).abs() < 1e-3),
            "{theme:?} error highlight must use theme palette.error {expected_rgb:?}"
        );
    }

    let mut vert = typing_session();
    start_text(&mut vert);
    text(&mut vert, TextAction::Look { look: TextLook::Flow(TextFlow::Vertical) });
    text(&mut vert, TextAction::Look { look: TextLook::Size(64.0) });
    text(&mut vert, TextAction::Write { write: TextWrite::text("東京") });
    text(&mut vert, TextAction::SelectAll);
    text(&mut vert, TextAction::OpenReading);
    let mut segs_before = Vec::new();
    vert.append_text_overlay(&mut segs_before);
    let max_y = |segs: &[layer_render::CursorSegment]| {
        segs.iter().map(|s| s.from[1].max(s.to[1])).fold(f32::NEG_INFINITY, f32::max)
    };
    let before_bottom = max_y(&segs_before);
    text(&mut vert, TextAction::SetReadingInput { text: "とう きょう".into() });
    let mut segs_after = Vec::new();
    vert.append_text_overlay(&mut segs_after);
    let after_bottom = max_y(&segs_after);
    assert!(
        after_bottom > before_bottom + 4.0,
        "vertical live reading preview expands selection highlight and dashed box to cover 京 ({before_bottom} -> {after_bottom})"
    );
}

#[test]
fn the_handles_stand_at_the_edges_of_the_selected_letters_while_a_reading_is_typed() {
    use layer_render::CursorSegment;
    use layer_text::{CaretPos, SelectionRange};
    for (flow, words, [from, to], known, reading) in [
        (TextFlow::Horizontal, "Blue sky", [5, 8], None, "so ra wo mi te"),
        (TextFlow::Vertical, "東京", [0, 6], None, "とうきょうとうきょう"),
        (TextFlow::Horizontal, "שלום", [0, 8], None, "peace and quiet"),
        (TextFlow::Horizontal, "skyline", [2, 7], Some("sora"), "sora no sakai wo miru"),
        (TextFlow::Horizontal, "skyline", [0, 3], Some("sora"), "sora no sakai wo miru"),
        (TextFlow::Horizontal, "臺灣", [0, 6], None, "ㄊㄞˊ ㄨㄢ"),
    ] {
        let mut s = typing_session();
        start_text(&mut s);
        text(&mut s, TextAction::Look { look: TextLook::Flow(flow) });
        text(&mut s, TextAction::Look { look: TextLook::Size(40.) });
        text(&mut s, TextAction::Write { write: TextWrite::text(words) });
        if let Some(known) = known {
            text(&mut s, TextAction::SelectAll);
            for action in [TextAction::OpenReading, TextAction::SetReadingInput { text: known.into() }, TextAction::AcceptReading] { text(&mut s, action); }
        }
        let [x0, y0, x1, y1] = saved_place(&s).0;
        drag_text(&mut s, 20, layer_engine::ToolKind::Finger, &[[(x0 + x1) * 0.5, (y0 + y1) * 0.5]; 2]);
        s.set_typing_selection(SelectionRange { anchor: from, ..SelectionRange::caret(CaretPos::upstream(to)) });
        let axis = usize::from(flow == TextFlow::Vertical);
        let ends = |segments: &[CursorSegment]| segments.iter().flat_map(|segment| [segment.from[axis], segment.to[axis]]).fold([f32::INFINITY, f32::NEG_INFINITY], |[low, high], at| [low.min(at), high.max(at)]);
        let drawn = |s: &UiSession<Recorder>| {
            let mut segments = Vec::new();
            s.append_text_overlay(&mut segments);
            let stems: Vec<_> = segments.windows(2).filter(|pair| pair[1].marker == CursorSegment::BALL).map(|pair| pair[0]).collect();
            let cells: Vec<_> = segments.iter().filter(|segment| segment.marker < -CursorSegment::BAND).copied().collect();
            assert_eq!(stems.len(), 2, "{words}");
            (ends(&stems), ends(&cells))
        };
        let (before, _) = drawn(&s);
        text(&mut s, TextAction::OpenReading);
        text(&mut s, TextAction::SetReadingInput { text: reading.into() });
        let (typing, _) = drawn(&s);
        text(&mut s, TextAction::AcceptReading);
        let (after, cells) = drawn(&s);
        let near = |a: [f32; 2], b: [f32; 2]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.1);
        assert!(!near(before, after), "{words}: the reading is wider than its word");
        assert!(near(typing, after) && near(after, cells), "{words} {from}..{to}: {typing:?} while typing, {after:?} after, the letters fill {cells:?}");
    }
}

#[test]
fn readings_work_inside_speech_balloons_and_text_along_a_path() {
    use layer_core::authored::{
        text::{FrameKind, ReadingLayout, SpanBody, TextState},
        vector::{Anchor, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject},
    };
    use layer_core::color::RgbColor;

    let frame_kind_of = |s: &UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId| -> FrameKind {
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        let TextState::Editable { frame, .. } = obj.text_item(item).unwrap().state() else { panic!("editable") };
        frame.kind
    };

    let mut s = typing_session();
    invoke(&mut s, CommandId::Balloon);
    let mut t = 10u64;
    for (phase, pos) in [(PenPhase::Down, [180.0, 140.0]), (PenPhase::Move, [360.0, 260.0]), (PenPhase::Up, [360.0, 260.0])] {
        t += 1;
        let mut e = event(&s, t, phase, 0.5);
        e.surface_position = surface_at(&s, pos);
        s.pen(e);
        s.frame(t * 10_000_000, t * 10_000_000).unwrap();
    }
    lay_out(&mut s);
    write(&mut s, "東京");
    text(&mut s, TextAction::Done);
    assert!(s.state.text_typing.is_none());
    s.refresh_document();
    assert!(s.state.layer_properties.controls.iter().any(|c| c.key == "text_reading"), "selected speech balloon exposes Reading in Properties");

    text(&mut s, TextAction::OpenReading);
    assert_eq!(s.state.text_typing.as_ref().and_then(|v| v.reading.as_ref()).map(|r| r.base.as_ref()), Some("東京"));
    s.dispatch(UiAction::Text { action: TextAction::SetReadingInput { text: "とう きょう".into() } }).unwrap();
    let preview_job = s.take_text_layout().expect("balloon reading preview job queued");
    s.finish_text_layout(preview_job.run()).unwrap();
    text(&mut s, TextAction::AcceptReading);
    text(&mut s, TextAction::Done);
    let balloon_texts = saved_texts(&s);
    assert_eq!(balloon_texts.len(), 1);
    assert_eq!(frame_kind_of(&s, balloon_texts[0].0, balloon_texts[0].1), FrameKind::Area);
    assert!(balloon_texts[0].3.clusters.iter().any(|c| c.source.aux.is_some()));
    let balloon_pairs: Vec<_> = balloon_texts[0].2.spans.iter().filter_map(|sp| match &sp.body {
        SpanBody::Reading(r) => Some((r.pairs.len(), r.layout.unwrap_or(ReadingLayout::Apart))),
        _ => None,
    }).collect();
    assert_eq!(balloon_pairs, [(2, ReadingLayout::Apart)]);

    let mut sp = typing_session();
    let line_path = PathItem::new(
        ItemId(10),
        Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([120.0, 260.0]), Anchor::corner([520.0, 260.0])], false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(RgbColor::BLACK), 4.0))])),
    );
    let obj = VectorObject::from_records(vec![Record::Path(line_path)]);
    let _ = sp.new_vector_layer(obj, "Curve".to_string()).unwrap();
    invoke(&mut sp, CommandId::Text);
    for (idx, phase) in [PenPhase::Down, PenPhase::Up].into_iter().enumerate() {
        let step = 20 + idx as u64;
        let mut e = event(&sp, step, phase, 0.5);
        e.surface_position = surface_at(&sp, [260.0, 260.0]);
        sp.pen(e);
        sp.frame(step * 10_000_000, step * 10_000_000).unwrap();
    }
    lay_out(&mut sp);
    write(&mut sp, "東京");
    text(&mut sp, TextAction::OpenReading);
    assert_eq!(sp.state.text_typing.as_ref().and_then(|v| v.reading.as_ref()).map(|r| r.base.as_ref()), Some("東京"));
    sp.dispatch(UiAction::Text { action: TextAction::SetReadingInput { text: "とう きょう".into() } }).unwrap();
    let path_job = sp.take_text_layout().expect("path reading preview job queued");
    sp.finish_text_layout(path_job.run()).unwrap();
    text(&mut sp, TextAction::AcceptReading);
    text(&mut sp, TextAction::Done);
    let path_texts = saved_texts(&sp);
    assert_eq!(path_texts.len(), 1);
    assert_eq!(frame_kind_of(&sp, path_texts[0].0, path_texts[0].1), FrameKind::Path);
    assert!(path_texts[0].3.clusters.iter().any(|c| c.source.aux.is_some()));
}

#[test]
fn clicking_elsewhere_in_text_finishes_open_word_and_moves_caret_on_first_click() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, TEXT_AT);
    write(&mut s, "한글 ");
    let preedit = |words: &str| TextWrite { preedit: Some(words.into()), preedit_cursor: Some([words.len() as u32; 2]), ..TextWrite::default() };
    text(&mut s, TextAction::Write { write: preedit("한") });
    let view = s.state.text_typing.as_ref().unwrap();
    assert!(view.composing && view.reset_seq == 0);
    let [x0, y0, _, y1] = s.typed_bounds().unwrap().map(f64::from);
    click_text(&mut s, 40, [x0 + 1., (y0 + y1) * 0.5]);
    let view = s.state.text_typing.as_ref().unwrap();
    assert!(!view.composing && view.reset_seq == 1, "first click finishes the open syllable and requests an IME reset");
    assert_eq!(typed(&s).0, "한글 한");
    assert_eq!(typed(&s).1, [0, 0], "caret moves to the clicked start on the very first click");
    text(&mut s, TextAction::Write { write: TextWrite { commit: Some("한".into()), ime_reset: Some(0), ..TextWrite::default() } });
    assert_eq!(typed(&s).0, "한글 한", "stale commit from before reset is ignored instead of duplicating at offset 0");
    assert_eq!(typed(&s).1, [0, 0]);
    write(&mut s, "!");
    assert_eq!(typed(&s).0, "!한글 한");
}

#[test]
fn open_word_survives_click_outside_tool_switch_font_drawer_and_platform_drop_but_not_escape() {
    let preedit = |words: &str| TextWrite { preedit: Some(words.into()), preedit_cursor: Some([0, words.len() as u32]), ..TextWrite::default() };
    let empty_drop = TextWrite::default();

    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, TEXT_AT);
    text(&mut s, TextAction::Write { write: preedit("日本語") });
    s.dispatch(UiAction::Text { action: TextAction::Write { write: empty_drop.clone() } }).unwrap();
    click_text(&mut s, 40, [TEXT_AT[0] + 400., TEXT_AT[1] + 400.]);
    assert!(s.state.text_typing.is_none());
    assert_eq!(saved_texts(&s)[0].2.text.as_ref(), "日本語", "click outside keeps a word the platform just dropped before the press");

    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, TEXT_AT);
    text(&mut s, TextAction::Write { write: preedit("日本語") });
    s.dispatch(UiAction::Text { action: TextAction::Write { write: empty_drop.clone() } }).unwrap();
    s.dispatch(UiAction::Text { action: TextAction::Write { write: empty_drop.clone() } }).unwrap();
    text(&mut s, TextAction::FinishMarked);
    invoke(&mut s, CommandId::Pencil);
    assert!(s.state.text_typing.is_none());
    assert_eq!(saved_texts(&s)[0].2.text.as_ref(), "日本語", "tool click keeps the word even after two empty platform drops");

    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, TEXT_AT);
    text(&mut s, TextAction::Write { write: preedit("日本語") });
    s.dispatch(UiAction::Text { action: TextAction::Write { write: empty_drop.clone() } }).unwrap();
    s.dispatch(UiAction::Text { action: TextAction::Fonts { beside: None, layer: None } }).unwrap();
    lay_out(&mut s);
    let view = s.state.text_typing.as_ref().unwrap();
    assert!(!view.composing && view.reset_seq == 1);
    assert_eq!(typed(&s).0, "日本語", "opening the font drawer keeps the open word");

    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, TEXT_AT);
    write(&mut s, "花");
    text(&mut s, TextAction::Write { write: preedit("桜") });
    text(&mut s, TextAction::Write { write: empty_drop });
    text(&mut s, TextAction::Done);
    assert_eq!(saved_texts(&s)[0].2.text.as_ref(), "花", "Escape canceling a preedit followed by Done does not resurrect the canceled word");
}

#[test]
fn undo_while_composing_drops_only_the_open_word_and_next_undo_undoes_previous_word() {
    let preedit = |words: &str| TextWrite { preedit: Some(words.into()), preedit_cursor: Some([words.len() as u32; 2]), ..TextWrite::default() };

    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, TEXT_AT);
    text(&mut s, TextAction::Write { write: preedit("にほんご") });
    text(&mut s, TextAction::Write { write: TextWrite::text("日本語") });
    text(&mut s, TextAction::Write { write: preedit("かく") });
    assert_eq!(saved_texts(&s)[0].2.text.as_ref(), "日本語かく");
    assert_eq!(typed(&s).0, "日本語", "surrounding text excludes the open preedit");
    let before_reset = s.state.text_typing.as_ref().unwrap().reset_seq;

    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    let view = s.state.text_typing.as_ref().unwrap();
    assert!(!view.composing && view.reset_seq == before_reset + 1);
    assert_eq!(typed(&s).0, "日本語", "first Ctrl+Z removes only the open word");
    assert!(!s.command(CommandId::Redo).enabled, "canceled preedit is not pushed to redo");

    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_eq!(typed(&s).0, "", "second Ctrl+Z undoes the accepted word before it");

    text(&mut s, TextAction::Write { write: preedit("ん") });
    assert_eq!(saved_texts(&s)[0].2.text.as_ref(), "ん");

    let mut s_fast = typing_session();
    invoke(&mut s_fast, CommandId::Text);
    click_text(&mut s_fast, 10, TEXT_AT);
    text(&mut s_fast, TextAction::Write { write: TextWrite::text("日本語") });
    s_fast.dispatch(UiAction::Text { action: TextAction::Write { write: preedit("かく") } }).unwrap();
    invoke(&mut s_fast, CommandId::Undo);
    lay_out(&mut s_fast);
    assert_eq!(typed(&s_fast).0, "日本語", "Ctrl+Z before layout completes also drops only the open word");
}

#[test]
fn window_blur_background_and_save_finish_open_word_as_ordinary_text() {
    let preedit = |words: &str| TextWrite { preedit: Some(words.into()), preedit_cursor: Some([words.len() as u32; 2]), ..TextWrite::default() };

    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, TEXT_AT);
    text(&mut s, TextAction::Write { write: preedit("にほんご") });
    text(&mut s, TextAction::Write { write: TextWrite::text("日本語") });
    s.dispatch(UiAction::Text { action: TextAction::Write { write: preedit("かく") } }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
    let view = s.state.text_typing.as_ref().unwrap();
    assert!(!view.composing && view.reset_seq == 1);
    assert_eq!(saved_texts(&s)[0].2.text.as_ref(), "日本語かく", "Ctrl+S saves with the open word finished in the drawing");
    if let Some(id) = s.files.pending {
        let _ = s.complete_document_request(id, Ok(false));
    }

    s.dispatch(UiAction::Text { action: TextAction::Write { write: preedit("よむ") } }).unwrap();
    let _ = s.keep_typed_words();
    let view = s.state.text_typing.as_ref().unwrap();
    assert!(!view.composing && view.reset_seq == 2);
    assert_eq!(saved_texts(&s)[0].2.text.as_ref(), "日本語かくよむ", "backgrounding finishes and settles the open word");

    text(&mut s, TextAction::Write { write: preedit("みる") });
    text(&mut s, TextAction::FinishMarked);
    let view = s.state.text_typing.as_ref().unwrap();
    assert!(!view.composing && view.reset_seq == 3);
    assert_eq!(saved_texts(&s)[0].2.text.as_ref(), "日本語かくよむみる");
    let noop = s.dispatch(UiAction::Text { action: TextAction::FinishMarked }).unwrap();
    assert!(noop.regions == 0 && !noop.canvas_wake && !noop.presentation_wake, "FinishMarked with nothing to finish changes no region and wakes nothing: {noop:?}");
    assert_eq!(s.state.text_typing.as_ref().unwrap().reset_seq, 3);
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_eq!(typed(&s).0, "日本語かくよむ", "finished word is one undo step");
}

#[test]
fn open_word_candidate_box_encloses_clause_or_word_across_vertical_turned_and_zoomed_views_and_underlines_active_clause() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, TEXT_AT);
    let sentence = "私は学校に行きます";
    let clause1 = "私は".len() as u32;
    let total = sentence.len() as u32;
    text(&mut s, TextAction::Write { write: TextWrite { preedit: Some(sentence.into()), preedit_cursor: Some([0, clause1]), ..TextWrite::default() } });
    let r1 = s.state.text_typing.as_ref().unwrap().caret_rect;
    assert!(r1[2] > 10.0 && r1[3] > 10.0, "clause 1 box spans width and height: {r1:?}");

    let mut segs = Vec::new();
    s.append_text_overlay(&mut segs);
    assert!(segs.iter().any(|seg| seg.marker == 1.0 && seg.scale == 1.0), "full preedit has thin underline");
    assert!(segs.iter().any(|seg| seg.marker == 1.0 && seg.scale > 1.5), "active clause has thicker underline");

    text(&mut s, TextAction::Write { write: TextWrite { preedit: Some(sentence.into()), preedit_cursor: Some([clause1, total]), ..TextWrite::default() } });
    let r2 = s.state.text_typing.as_ref().unwrap().caret_rect;
    assert!(r2[0] > r1[0], "moving to clause 2 moves candidate box right: r1={r1:?} r2={r2:?}");
    assert!(r2[2] > r1[2], "clause 2 box is wider than clause 1: r1={r1:?} r2={r2:?}");

    let zoom_before = r2;
    s.move_view(Camera { zoom: 4.0, ..s.state.camera.clone() });
    let r_zoom = s.state.text_typing.as_ref().unwrap().caret_rect;
    assert!(r_zoom[2] > zoom_before[2] * 3.0 && r_zoom[3] > zoom_before[3] * 3.0, "400% zoom scales candidate box: {zoom_before:?} -> {r_zoom:?}");

    s.move_view(Camera { zoom: 1.0, rotation: std::f32::consts::FRAC_PI_6, ..s.state.camera.clone() });
    let r_turned = s.state.text_typing.as_ref().unwrap().caret_rect;
    assert!(r_turned[3] > zoom_before[3] * 1.4, "turned canvas grows screen box vertically to enclose tilted word: {zoom_before:?} -> {r_turned:?}");

    let mut sv = typing_session();
    invoke(&mut sv, CommandId::Text);
    text(&mut sv, TextAction::Look { look: TextLook::Flow(TextFlow::Vertical) });
    click_text(&mut sv, 10, TEXT_AT);
    let word = "日本語";
    text(&mut sv, TextAction::Write { write: TextWrite { preedit: Some(word.into()), preedit_cursor: Some([word.len() as u32; 2]), ..TextWrite::default() } });
    let vv = sv.state.text_typing.as_ref().unwrap();
    assert!(vv.vertical && vv.composing);
    assert!(vv.caret_rect[3] > vv.caret_rect[2] * 1.5, "vertical open word box spans the whole column height: {:?}", vv.caret_rect);
}

#[test]
fn ipad_korean_recorded_calls_compose_hangul_on_canvas_without_doubling() {
    let mut s = typing_session();
    start_text(&mut s);
    let select = |s: &mut UiSession<Recorder>, from: u32, to: u32| {
        text(s, TextAction::Write { write: TextWrite { selection: Some([from, to]), ..TextWrite::default() } });
    };
    let delete_sel = |s: &mut UiSession<Recorder>| {
        text(s, TextAction::Write { write: TextWrite { commit: Some(String::new()), ..TextWrite::default() } });
    };
    write(&mut s, "ㅎ");
    select(&mut s, 0, "ㅎ".len() as u32);
    delete_sel(&mut s);
    write(&mut s, "하");
    select(&mut s, 0, "하".len() as u32);
    delete_sel(&mut s);
    write(&mut s, "한");
    write(&mut s, "ㄱ");
    assert_eq!(typed(&s).0, "한ㄱ");

    select(&mut s, 0, "한ㄱ".len() as u32);
    delete_sel(&mut s);
    write(&mut s, "한");
    write(&mut s, "그");
    assert_eq!(typed(&s).0, "한그");

    select(&mut s, 0, "한그".len() as u32);
    delete_sel(&mut s);
    write(&mut s, "한");
    write(&mut s, "글");
    assert_eq!(typed(&s).0, "한글");
    assert_eq!(saved_words(&s), ["한글"]);

    write(&mut s, " ");
    let w2 = "한글 ".len() as u32;
    write(&mut s, "ㅇ");
    select(&mut s, w2, w2 + "ㅇ".len() as u32);
    delete_sel(&mut s);
    write(&mut s, "아");
    select(&mut s, w2, w2 + "아".len() as u32);
    delete_sel(&mut s);
    write(&mut s, "안");
    write(&mut s, "ㄴ");
    select(&mut s, w2, w2 + "안ㄴ".len() as u32);
    delete_sel(&mut s);
    write(&mut s, "안");
    write(&mut s, "녀");
    select(&mut s, w2, w2 + "안녀".len() as u32);
    delete_sel(&mut s);
    write(&mut s, "안");
    write(&mut s, "녕");
    assert_eq!(typed(&s).0, "한글 안녕");
    assert_eq!(saved_words(&s), ["한글 안녕"]);

    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_eq!(typed(&s).0, "한글 ", "first undo takes back the whole second word");
    invoke(&mut s, CommandId::Undo);
    lay_out(&mut s);
    assert_eq!((typed(&s).0.as_str(), saved_words(&s).len()), ("", 0), "second undo takes back the whole first word");
    invoke(&mut s, CommandId::Redo);
    lay_out(&mut s);
    assert_eq!(typed(&s).0, "한글 ");
    invoke(&mut s, CommandId::Redo);
    lay_out(&mut s);
    assert_eq!(typed(&s).0, "한글 안녕");
}

fn overlay_frame_doc_bounds(s: &UiSession<Recorder>) -> Option<[f64; 4]> {
    let mut segs = Vec::new();
    s.append_text_overlay(&mut segs);
    let scale = s.surface_scale();
    let to_doc = s.state.camera.input_transform();
    let mut bounds: Option<[f64; 4]> = None;
    for seg in segs.iter().filter(|seg| seg.marker == 0.0) {
        for p in [seg.from, seg.to] {
            let d = to_doc.map(Point { x: p[0] * scale, y: p[1] * scale });
            let (x, y) = (f64::from(d.x), f64::from(d.y));
            bounds = Some(match bounds {
                Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
                None => [x, y, x, y],
            });
        }
    }
    bounds
}

fn overlay_has_caret(s: &UiSession<Recorder>) -> bool {
    let mut segs = Vec::new();
    s.append_text_overlay(&mut segs);
    segs.iter().any(|seg| seg.marker == 1.0 && seg.scale == 1.0 && (seg.from[0] - seg.to[0]).hypot(seg.from[1] - seg.to[1]) > 1.0)
}

fn send_open_text_pen(s: &mut UiSession<Recorder>, tick: u64, phase: PenPhase, doc: [f64; 2], pressure: f32) {
    let mut e = event(s, tick, phase, pressure);
    e.surface_position = surface_at(s, doc);
    s.pen(e);
    s.frame(tick * 10_000_000, tick * 10_000_000).unwrap();
}

fn open_box_for_steady_test(words: &str, flow: TextFlow, box_from: [f64; 2], box_to: [f64; 2], size: f32) -> UiSession<Recorder> {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    if flow != TextFlow::Horizontal {
        text(&mut s, TextAction::Look { look: TextLook::Flow(flow) });
    }
    let a = surface_at(&s, box_from);
    let mid = surface_at(&s, [0.5 * (box_from[0] + box_to[0]), 0.5 * (box_from[1] + box_to[1])]);
    let b = surface_at(&s, box_to);
    press(&mut s, 10, &[a, mid, b]);
    lay_out(&mut s);
    text(&mut s, TextAction::Look { look: TextLook::Size(size) });
    write(&mut s, words);
    text(&mut s, TextAction::Done);
    let mut opened = reopened(&s);
    let (layer, item, ..) = saved_texts(&opened).remove(0);
    opened.edit_text(layer, item, None).unwrap();
    lay_out(&mut opened);
    opened.frame(50_000_000, 50_000_000).unwrap();
    opened
}

fn open_point_for_steady_test(words: &str, size: f32) -> UiSession<Recorder> {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, [220.0, 260.0]);
    text(&mut s, TextAction::Look { look: TextLook::Size(size) });
    write(&mut s, words);
    text(&mut s, TextAction::Done);
    let mut opened = reopened(&s);
    let (layer, item, ..) = saved_texts(&opened).remove(0);
    opened.edit_text(layer, item, None).unwrap();
    lay_out(&mut opened);
    opened.frame(50_000_000, 50_000_000).unwrap();
    opened
}

fn open_bent_for_steady_test() -> UiSession<Recorder> {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    let (a, mid, b) = (surface_at(&s, [180.0, 220.0]), surface_at(&s, [350.0, 270.0]), surface_at(&s, [520.0, 320.0]));
    press(&mut s, 10, &[a, mid, b]);
    lay_out(&mut s);
    text(&mut s, TextAction::Look { look: TextLook::Size(36.0) });
    write(&mut s, "wide bent words wrap here");
    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::BendText);
    shape(&mut s, TextShapeAction::Apply);
    lay_out(&mut s);
    let mut opened = reopened(&s);
    let (layer, item, ..) = saved_texts(&opened).remove(0);
    opened.edit_text(layer, item, None).unwrap();
    lay_out(&mut opened);
    opened.frame(50_000_000, 50_000_000).unwrap();
    opened
}

fn open_turned_for_steady_test() -> UiSession<Recorder> {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    let (a, mid, b) = (surface_at(&s, [220.0, 240.0]), surface_at(&s, [380.0, 290.0]), surface_at(&s, [540.0, 340.0]));
    press(&mut s, 10, &[a, mid, b]);
    lay_out(&mut s);
    text(&mut s, TextAction::Look { look: TextLook::Size(36.0) });
    write(&mut s, "turned box words wrap cleanly");
    text(&mut s, TextAction::Done);
    let (layer, item, ..) = saved_texts(&s).remove(0);
    let doc = s.engine.document();
    let obj = doc.scene().vector_layer(layer).unwrap();
    let angle = std::f64::consts::FRAC_PI_6;
    let (sn, cs) = angle.sin_cos();
    let pivot = [380.0, 290.0];
    let turn = Affine64([cs, sn, -sn, cs, pivot[0] - cs * pivot[0] + sn * pivot[1], pivot[1] - sn * pivot[0] - cs * pivot[1]]);
    let rotated = obj.transform_items(&std::collections::BTreeSet::from([item]), turn, true).unwrap();
    let edit = doc.vector_object_edit(layer, rotated).unwrap();
    s.layer_edit(edit).unwrap();
    let mut opened = reopened(&s);
    let (layer, item, ..) = saved_texts(&opened).remove(0);
    opened.edit_text(layer, item, None).unwrap();
    lay_out(&mut opened);
    opened.frame(50_000_000, 50_000_000).unwrap();
    opened
}

fn open_path_for_steady_test() -> UiSession<Recorder> {
    let (mut s, _) = line_session();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, [140.0, 400.0]);
    text(&mut s, TextAction::Look { look: TextLook::Size(32.0) });
    write(&mut s, "words on a steady path");
    text(&mut s, TextAction::Done);
    let mut opened = reopened(&s);
    let (layer, item, ..) = saved_texts(&opened).remove(0);
    opened.edit_text(layer, item, None).unwrap();
    lay_out(&mut opened);
    opened.frame(50_000_000, 50_000_000).unwrap();
    opened
}

#[test]
fn steady_open_text_frame_caret_and_undo_across_every_drag_and_late_layout() {
    #[derive(Clone, Copy)]
    enum Kind {
        BoxRight,
        BoxLeft,
        BoxBorder,
        PointRight,
        PointLeft,
        VerticalBottom,
        VerticalTop,
        RtlRight,
        RtlLeft,
        PathBracket,
        BentRight,
        BentBorder,
        TurnedRight,
        TurnedBorder,
        RestingAndAlongEdge,
        SmallestWidth,
        BackToStart,
    }

    let cases: &[(&str, Kind)] = &[
        ("box-right", Kind::BoxRight),
        ("box-left", Kind::BoxLeft),
        ("box-border", Kind::BoxBorder),
        ("point-right", Kind::PointRight),
        ("point-left", Kind::PointLeft),
        ("vertical-bottom", Kind::VerticalBottom),
        ("vertical-top", Kind::VerticalTop),
        ("rtl-right", Kind::RtlRight),
        ("rtl-left", Kind::RtlLeft),
        ("path-bracket", Kind::PathBracket),
        ("bent-right", Kind::BentRight),
        ("bent-border", Kind::BentBorder),
        ("turned-right", Kind::TurnedRight),
        ("turned-border", Kind::TurnedBorder),
        ("resting-along-edge", Kind::RestingAndAlongEdge),
        ("smallest-width", Kind::SmallestWidth),
        ("back-to-start", Kind::BackToStart),
    ];

    for &(name, kind) in cases {
        for delay in [0usize, 1, 3] {
            let mut s = match kind {
                Kind::BoxRight | Kind::BoxLeft | Kind::BoxBorder | Kind::RestingAndAlongEdge | Kind::SmallestWidth | Kind::BackToStart => {
                    open_box_for_steady_test("wide words wrap nicely here", TextFlow::Horizontal, [180.0, 220.0], [560.0, 300.0], 36.0)
                }
                Kind::PointRight | Kind::PointLeft => open_point_for_steady_test("wide point words wrap here", 36.0),
                Kind::VerticalBottom | Kind::VerticalTop => {
                    open_box_for_steady_test("縦書きの文字が折り返す場所", TextFlow::Vertical, [460.0, 120.0], [560.0, 480.0], 32.0)
                }
                Kind::RtlRight | Kind::RtlLeft => {
                    open_box_for_steady_test("مرحبا بالعالم الجميل هنا", TextFlow::Horizontal, [180.0, 220.0], [560.0, 300.0], 36.0)
                }
                Kind::PathBracket => open_path_for_steady_test(),
                Kind::BentRight | Kind::BentBorder => open_bent_for_steady_test(),
                Kind::TurnedRight | Kind::TurnedBorder => open_turned_for_steady_test(),
            };

            let (layer, item, ..) = saved_texts(&s).remove(0);
            let before_obj = s.engine.document().scene().vector_layer(layer).unwrap().clone();
            let before_place = before_obj.text_item(item).unwrap().placement;
            let steps0 = s.engine.undo_len();
            let init_frame = overlay_frame_doc_bounds(&s);
            let mut last_settled_frame = init_frame;

            let (start, points, expect_no_layout, expect_border, expect_change): ([f64; 2], Vec<[f64; 2]>, bool, bool, bool) = match kind {
                Kind::BoxRight | Kind::RtlRight => {
                    let b = init_frame.unwrap();
                    let start = [b[2], 0.5 * (b[1] + b[3])];
                    let pts = (1..=8).map(|i| [start[0] - 25.0 * i as f64, start[1]]).collect();
                    (start, pts, false, false, true)
                }
                Kind::BoxLeft | Kind::RtlLeft => {
                    let b = init_frame.unwrap();
                    let start = [b[0], 0.5 * (b[1] + b[3])];
                    let pts = (1..=8).map(|i| [start[0] + 25.0 * i as f64, start[1]]).collect();
                    (start, pts, false, false, true)
                }
                Kind::BoxBorder | Kind::BentBorder | Kind::TurnedBorder => {
                    let b = init_frame.unwrap();
                    let start = if matches!(kind, Kind::TurnedBorder) {
                        let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
                        let p = before_place.map([160.0, -3.0]);
                        [p[0] + ox, p[1] + oy]
                    } else {
                        [0.5 * (b[0] + b[2]), b[1] - 3.0]
                    };
                    let pts = (1..=6).map(|i| [start[0] + 10.0 * i as f64, start[1] + 8.0 * i as f64]).collect();
                    (start, pts, true, true, true)
                }
                Kind::PointRight => {
                    let b = init_frame.unwrap();
                    let start = [b[2], 0.5 * (b[1] + b[3])];
                    let pts = (1..=8).map(|i| [start[0] - 24.0 * i as f64, start[1]]).collect();
                    (start, pts, false, false, true)
                }
                Kind::PointLeft => {
                    let b = init_frame.unwrap();
                    let start = [b[0], 0.5 * (b[1] + b[3])];
                    let pts = (1..=8).map(|i| [start[0] + 24.0 * i as f64, start[1]]).collect();
                    (start, pts, false, false, true)
                }
                Kind::VerticalBottom => {
                    let b = init_frame.unwrap();
                    let start = [0.5 * (b[0] + b[2]), b[3]];
                    let pts = (1..=8).map(|i| [start[0], start[1] - 24.0 * i as f64]).collect();
                    (start, pts, false, false, true)
                }
                Kind::VerticalTop => {
                    let b = init_frame.unwrap();
                    let start = [0.5 * (b[0] + b[2]), b[1]];
                    let pts = (1..=8).map(|i| [start[0], start[1] + 24.0 * i as f64]).collect();
                    (start, pts, false, false, true)
                }
                Kind::PathBracket => {
                    let grips = s.text_bracket_grips();
                    assert_eq!(grips.len(), 2, "path brackets present");
                    let start = grips[1];
                    let pts = vec![
                        [start[0] - 40.0, start[1]],
                        [start[0] - 80.0, start[1]],
                        [start[0] - 120.0, start[1]],
                        [start[0] - 160.0, start[1]],
                        [start[0] - 160.0, start[1]],
                        [start[0] - 200.0, start[1]],
                    ];
                    (start, pts, false, false, true)
                }
                Kind::BentRight => {
                    let mut segs = Vec::new();
                    s.append_text_overlay(&mut segs);
                    let scale = s.surface_scale();
                    let to_doc = s.state.camera.input_transform();
                    let right_handle = segs.iter().filter(|seg| seg.marker == 2.0).map(|seg| {
                        let mid = [(seg.from[0] + seg.to[0]) * 0.5, (seg.from[1] + seg.to[1]) * 0.5];
                        let d = to_doc.map(Point { x: mid[0] * scale, y: mid[1] * scale });
                        [f64::from(d.x), f64::from(d.y)]
                    }).max_by(|a, b| a[0].total_cmp(&b[0])).unwrap();
                    let pts = (1..=6).map(|i| [right_handle[0] - 22.0 * i as f64, right_handle[1]]).collect();
                    (right_handle, pts, false, false, true)
                }
                Kind::TurnedRight => {
                    let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
                    let TextState::Editable { frame, .. } = before_obj.text_item(item).unwrap().state() else { panic!() };
                    let [w, h] = frame.size.unwrap();
                    let right = before_place.map([w, h * 0.5]);
                    let start = [right[0] + ox, right[1] + oy];
                    let [ax, ay] = [before_place.0[0], before_place.0[1]];
                    let pts = (1..=6).map(|i| [start[0] - ax * 22.0 * i as f64, start[1] - ay * 22.0 * i as f64]).collect();
                    (start, pts, false, false, true)
                }
                Kind::RestingAndAlongEdge => {
                    let b = init_frame.unwrap();
                    let start = [b[2], 0.5 * (b[1] + b[3])];
                    let pts = vec![
                        start,
                        start,
                        [start[0], start[1] + 20.0],
                        [start[0], start[1] - 20.0],
                        [start[0], start[1] + 35.0],
                        [start[0], start[1] - 35.0],
                        [start[0], start[1]],
                    ];
                    (start, pts, true, false, false)
                }
                Kind::SmallestWidth => {
                    let b = init_frame.unwrap();
                    let start = [b[2], 0.5 * (b[1] + b[3])];
                    let pts = vec![
                        [start[0] - 360.0, start[1]],
                        [start[0] - 420.0, start[1]],
                        [start[0] - 480.0, start[1]],
                        [start[0] - 540.0, start[1]],
                        [start[0] - 540.0, start[1]],
                        [start[0] - 600.0, start[1]],
                    ];
                    (start, pts, false, false, true)
                }
                Kind::BackToStart => {
                    let b = init_frame.unwrap();
                    let start = [b[2], 0.5 * (b[1] + b[3])];
                    let pts = vec![
                        [start[0] - 80.0, start[1]],
                        [start[0] - 40.0, start[1]],
                        start,
                        start,
                    ];
                    (start, pts, false, false, false)
                }
            };

            let mut undo_changes = 0usize;
            let mut redo_changes = 0usize;
            let mut last_undo = s.command(CommandId::Undo).enabled;
            let mut last_redo = s.command(CommandId::Redo).enabled;
            let mut observe_history = |s: &UiSession<Recorder>| {
                let u = s.command(CommandId::Undo).enabled;
                let r = s.command(CommandId::Redo).enabled;
                if u != last_undo { undo_changes += 1; last_undo = u; }
                if r != last_redo { redo_changes += 1; last_redo = r; }
            };

            let mut inflight: std::collections::VecDeque<(usize, TextLayoutJob)> = std::collections::VecDeque::new();
            let mut clock = 100u64;
            send_open_text_pen(&mut s, clock, PenPhase::Down, start, 0.5);
            clock += 1;
            observe_history(&s);
            assert!(overlay_has_caret(&s), "{name}/d{delay}/down: caret vanished");

            let mut clamped_jobs_after_min = 0usize;
            for (idx, &pt) in points.iter().enumerate() {
                let step = idx + 1;
                let pressure = 0.4 + 0.3 * ((idx % 2) as f32);
                send_open_text_pen(&mut s, clock, PenPhase::Move, pt, pressure);
                clock += 1;
                observe_history(&s);
                assert!(overlay_has_caret(&s), "{name}/d{delay}/move{step}: caret vanished");

                if expect_no_layout {
                    assert!(s.take_text_layout().is_none(), "{name}/d{delay}/move{step}: must not queue layout");
                }
                if expect_border {
                    let live_place = s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().placement;
                    let dx_letters = live_place.0[4] - before_place.0[4];
                    let dy_letters = live_place.0[5] - before_place.0[5];
                    let expected_dx = pt[0] - start[0];
                    let expected_dy = pt[1] - start[1];
                    assert!(
                        (dx_letters - expected_dx).abs() < 1.0 && (dy_letters - expected_dy).abs() < 1.0,
                        "{name}/d{delay}/move{step}: letters lagged behind border move: got=({dx_letters},{dy_letters}) want=({expected_dx},{expected_dy})"
                    );
                    if let (Some(f0), Some(f1)) = (init_frame, overlay_frame_doc_bounds(&s)) {
                        assert!(
                            ((f1[0] - f0[0]) - expected_dx).abs() < 1.5 && ((f1[1] - f0[1]) - expected_dy).abs() < 1.5,
                            "{name}/d{delay}/move{step}: frame lagged behind border move: {f0:?} -> {f1:?}"
                        );
                    }
                } else if let (Some(settled), Some(live)) = (last_settled_frame, overlay_frame_doc_bounds(&s)) {
                    let pad = 1.5;
                    match kind {
                        Kind::BoxRight | Kind::RtlRight | Kind::PointRight | Kind::SmallestWidth | Kind::BackToStart => {
                            assert!(
                                (live[0] - settled[0]).abs() <= pad
                                    && (live[1] - settled[1]).abs() <= pad
                                    && (live[3] - settled[3]).abs() <= pad,
                                "{name}/d{delay}/move{step}: non-dragged sides jumped: settled={settled:?} live={live:?}"
                            );
                            let lo = settled[2].min(pt[0]).min(settled[0]) - 20.0;
                            let hi = settled[2].max(pt[0]) + 20.0;
                            assert!(live[2] >= lo && live[2] <= hi, "{name}/d{delay}/move{step}: right edge out of range: settled={settled:?} live={live:?} pen={pt:?}");
                        }
                        Kind::BoxLeft | Kind::RtlLeft | Kind::PointLeft => {
                            assert!(
                                (live[1] - settled[1]).abs() <= pad
                                    && (live[2] - settled[2]).abs() <= pad
                                    && (live[3] - settled[3]).abs() <= pad,
                                "{name}/d{delay}/move{step}: non-dragged sides jumped: settled={settled:?} live={live:?}"
                            );
                            let lo = settled[0].min(pt[0]) - 20.0;
                            let hi = settled[0].max(pt[0]).max(settled[2]) + 20.0;
                            assert!(live[0] >= lo && live[0] <= hi, "{name}/d{delay}/move{step}: left edge out of range: settled={settled:?} live={live:?} pen={pt:?}");
                        }
                        Kind::VerticalBottom => {
                            assert!(
                                (live[0] - settled[0]).abs() <= pad
                                    && (live[1] - settled[1]).abs() <= pad
                                    && (live[2] - settled[2]).abs() <= pad,
                                "{name}/d{delay}/move{step}: vertical non-dragged sides jumped: settled={settled:?} live={live:?}"
                            );
                        }
                        Kind::VerticalTop => {
                            assert!(
                                (live[0] - settled[0]).abs() <= pad
                                    && (live[2] - settled[2]).abs() <= pad
                                    && (live[3] - settled[3]).abs() <= pad,
                                "{name}/d{delay}/move{step}: vertical non-dragged sides jumped: settled={settled:?} live={live:?}"
                            );
                        }
                        Kind::RestingAndAlongEdge => {
                            for side in 0..4 {
                                assert!((live[side] - settled[side]).abs() <= 0.5, "{name}/d{delay}/move{step}: resting frame moved: {settled:?} -> {live:?}");
                            }
                        }
                        _ => {}
                    }
                }

                if !expect_no_layout {
                    if inflight.is_empty() && let Some(job) = s.take_text_layout() {
                        if matches!(kind, Kind::SmallestWidth) && step >= 3 {
                            clamped_jobs_after_min += 1;
                        }
                        inflight.push_back((step + delay, job));
                    }
                    while inflight.front().is_some_and(|(due, _)| *due <= step) {
                        let (_, job) = inflight.pop_front().unwrap();
                        s.finish_text_layout(job.run()).unwrap();
                        observe_history(&s);
                        assert!(overlay_has_caret(&s), "{name}/d{delay}/reply{step}: caret vanished");
                        last_settled_frame = overlay_frame_doc_bounds(&s);
                        if let Some(job) = s.take_text_layout() {
                            if matches!(kind, Kind::SmallestWidth) && step >= 3 {
                                clamped_jobs_after_min += 1;
                            }
                            inflight.push_back((step + delay.max(1), job));
                        }
                    }
                }
            }
            if matches!(kind, Kind::SmallestWidth) && delay == 0 {
                assert_eq!(clamped_jobs_after_min, 0, "smallest-width must not queue extra layouts once clamped");
            }

            let end_pt = *points.last().unwrap();
            let before_up_frame = overlay_frame_doc_bounds(&s);
            send_open_text_pen(&mut s, clock, PenPhase::Up, end_pt, 0.5);
            observe_history(&s);
            assert!(overlay_has_caret(&s), "{name}/d{delay}/up: caret vanished");
            let pulled_side = match kind {
                Kind::BoxLeft | Kind::RtlLeft | Kind::PointLeft => Some(0),
                Kind::VerticalTop => Some(1),
                Kind::BoxRight | Kind::RtlRight | Kind::PointRight => Some(2),
                Kind::VerticalBottom => Some(3),
                _ => None,
            };
            if let Some(side) = pulled_side && delay > 0
                && let (Some(before_up), Some(after_up)) = (before_up_frame, overlay_frame_doc_bounds(&s))
            {
                assert!(
                    (after_up[side] - before_up[side]).abs() <= 0.5,
                    "{name}/d{delay}/up: dragged side jumped back on Up: before={before_up:?} after={after_up:?}"
                );
            }
            if matches!(kind, Kind::BoxRight | Kind::BoxLeft)
                && let Some(drawn) = overlay_frame_doc_bounds(&s)
            {
                let mut hover = event(&s, clock + 1, PenPhase::Hover, 0.0);
                hover.surface_position = surface_at(&s, [0.5 * (drawn[0] + drawn[2]), drawn[1] - 3.0]);
                s.cursor_input(Some(hover));
                assert_eq!(s.text_cursor(), Some(CanvasSystemCursor::Grab), "{name}/d{delay}/up: hit test matches drawn top border");
            }
            while let Some((_, job)) = inflight.pop_front() {
                s.finish_text_layout(job.run()).unwrap();
                observe_history(&s);
                assert!(overlay_has_caret(&s), "{name}/d{delay}/drain: caret vanished");
            }
            lay_out(&mut s);
            observe_history(&s);
            assert!(overlay_has_caret(&s), "{name}/d{delay}/final: caret vanished");

            assert!(undo_changes <= 1, "{name}/d{delay}: Undo changed {undo_changes} times");
            assert!(redo_changes <= 1, "{name}/d{delay}: Redo changed {redo_changes} times");
            if matches!(kind, Kind::RestingAndAlongEdge) {
                assert_eq!((undo_changes, redo_changes), (0, 0), "{name}/d{delay}: resting/along-edge changed Undo/Redo");
                assert_eq!(s.engine.undo_len(), steps0);
            } else if expect_change {
                assert_eq!(s.engine.undo_len(), steps0 + 1, "{name}/d{delay}: one undo step per drag");
                invoke(&mut s, CommandId::Undo);
                lay_out(&mut s);
                assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before_obj, "{name}/d{delay}: Undo restores pre-drag state");
            }
        }
    }

    for (area_tag, mut s) in [
        ("shape", words_in_a_triangle()),
        ("balloon", {
            let mut s = typing_session();
            invoke(&mut s, CommandId::Balloon);
            let (a, mid, b) = (surface_at(&s, [180.0, 140.0]), surface_at(&s, [300.0, 200.0]), surface_at(&s, [420.0, 260.0]));
            press(&mut s, 10, &[a, mid, b]);
            lay_out(&mut s);
            s
        }),
    ] {
        write(&mut s, "Start");
        let mut undo_changes = 0usize;
        let mut last_undo = s.command(CommandId::Undo).enabled;
        for delay in [1usize, 3] {
            let mut inflight: std::collections::VecDeque<(usize, TextLayoutJob)> = std::collections::VecDeque::new();
            for (i, ch) in " words".chars().enumerate() {
                s.dispatch(UiAction::Text { action: TextAction::Write { write: TextWrite::text(ch) } }).unwrap();
                assert!(overlay_has_caret(&s), "{area_tag}/type/d{delay}/ch{i}: caret vanished while typing");
                let u = s.command(CommandId::Undo).enabled;
                if u != last_undo { undo_changes += 1; last_undo = u; }
                if inflight.is_empty() && let Some(job) = s.take_text_layout() {
                    inflight.push_back((i + delay, job));
                }
                while inflight.front().is_some_and(|(due, _)| *due <= i) {
                    let (_, job) = inflight.pop_front().unwrap();
                    s.finish_text_layout(job.run()).unwrap();
                    assert!(overlay_has_caret(&s), "{area_tag}/type/d{delay}/reply{i}: caret vanished");
                }
            }
            while let Some((_, job)) = inflight.pop_front() {
                s.finish_text_layout(job.run()).unwrap();
                assert!(overlay_has_caret(&s), "{area_tag}/type/d{delay}/drain: caret vanished");
            }
            lay_out(&mut s);
        }
        assert!(undo_changes <= 1, "{area_tag}: typing Undo changed {undo_changes} times");
    }

    let mut path_move = open_path_for_steady_test();
    text(&mut path_move, TextAction::Done);
    let mut path_reopened = reopened(&path_move);
    let (pl, pi, ..) = saved_texts(&path_reopened).remove(0);
    path_reopened.dispatch(UiAction::SelectLayer { id: occurrence_token(pl) }).unwrap();
    invoke(&mut path_reopened, CommandId::Move);
    path_reopened.select_vector_items(pl, std::collections::BTreeSet::from([pi])).unwrap();
    let p_grips = path_reopened.text_bracket_grips();
    let mut p_undo_changes = 0usize;
    let mut p_last_undo = path_reopened.command(CommandId::Undo).enabled;
    for (i, (phase, pt)) in [
        (PenPhase::Down, p_grips[1]),
        (PenPhase::Move, [p_grips[1][0] + 30.0, p_grips[1][1]]),
        (PenPhase::Move, [p_grips[1][0] + 60.0, p_grips[1][1]]),
        (PenPhase::Up, [p_grips[1][0] + 60.0, p_grips[1][1]]),
    ].into_iter().enumerate() {
        send_open_text_pen(&mut path_reopened, 800 + i as u64, phase, pt, 0.5);
        let u = path_reopened.command(CommandId::Undo).enabled;
        if u != p_last_undo { p_undo_changes += 1; p_last_undo = u; }
    }
    lay_out(&mut path_reopened);
    let u = path_reopened.command(CommandId::Undo).enabled;
    if u != p_last_undo { p_undo_changes += 1; }
    assert_eq!(p_undo_changes, 0, "clamped Move-tool path bracket never flickers Undo");

    let mut redo_s = open_box_for_steady_test("redo check words here", TextFlow::Horizontal, [180.0, 220.0], [560.0, 300.0], 36.0);
    write(&mut redo_s, " extra");
    invoke(&mut redo_s, CommandId::Undo);
    lay_out(&mut redo_s);
    assert!(redo_s.command(CommandId::Redo).enabled, "Redo starts enabled");
    let rb = overlay_frame_doc_bounds(&redo_s).unwrap();
    let r_start = [rb[2], 0.5 * (rb[1] + rb[3])];
    send_open_text_pen(&mut redo_s, 900, PenPhase::Down, r_start, 0.5);
    send_open_text_pen(&mut redo_s, 901, PenPhase::Move, [r_start[0], r_start[1] + 25.0], 0.6);
    send_open_text_pen(&mut redo_s, 902, PenPhase::Move, [r_start[0], r_start[1] - 25.0], 0.4);
    assert!(redo_s.command(CommandId::Redo).enabled, "moving along edge keeps Redo enabled");
    send_open_text_pen(&mut redo_s, 903, PenPhase::Move, [r_start[0] - 60.0, r_start[1]], 0.5);
    assert!(!redo_s.command(CommandId::Redo).enabled, "first real resize clears Redo once");
    send_open_text_pen(&mut redo_s, 904, PenPhase::Up, [r_start[0] - 60.0, r_start[1]], 0.5);
    lay_out(&mut redo_s);
    assert!(!redo_s.command(CommandId::Redo).enabled);

    let mut ime_s = open_box_for_steady_test("前", TextFlow::Horizontal, [180.0, 220.0], [560.0, 300.0], 36.0);
    let preedit = |w: &str| TextWrite { preedit: Some(w.into()), preedit_cursor: Some([w.len() as u32; 2]), ..TextWrite::default() };
    text(&mut ime_s, TextAction::Write { write: preedit("にほん") });
    ime_s.dispatch(UiAction::Text { action: TextAction::Write { write: preedit("にほんご") } }).unwrap();
    assert!(overlay_has_caret(&ime_s), "preedit underline and caret stay visible before layout arrives");
    lay_out(&mut ime_s);
    assert!(overlay_has_caret(&ime_s));

    let mut cancel_s = open_box_for_steady_test("wide words wrap nicely here", TextFlow::Horizontal, [180.0, 220.0], [560.0, 300.0], 36.0);
    let cb = overlay_frame_doc_bounds(&cancel_s).unwrap();
    let c_right = [cb[2], 0.5 * (cb[1] + cb[3])];
    send_open_text_pen(&mut cancel_s, 1000, PenPhase::Down, c_right, 0.5);
    send_open_text_pen(&mut cancel_s, 1001, PenPhase::Move, [c_right[0] - 90.0, c_right[1]], 0.5);
    let before_cancel = overlay_frame_doc_bounds(&cancel_s).unwrap();
    send_open_text_pen(&mut cancel_s, 1002, PenPhase::Cancel, [c_right[0] - 90.0, c_right[1]], 0.5);
    let after_cancel = overlay_frame_doc_bounds(&cancel_s).unwrap();
    assert!((after_cancel[2] - before_cancel[2]).abs() <= 0.5, "Cancel keeps dragged side on pen until layout arrives: {before_cancel:?} -> {after_cancel:?}");
    let first_job = cancel_s.take_text_layout().expect("pending layout after first drag");
    let c_left = [after_cancel[0], 0.5 * (after_cancel[1] + after_cancel[3])];
    send_open_text_pen(&mut cancel_s, 1003, PenPhase::Down, c_left, 0.5);
    send_open_text_pen(&mut cancel_s, 1004, PenPhase::Move, [c_left[0] + 60.0, c_left[1]], 0.5);
    let both_dragged = overlay_frame_doc_bounds(&cancel_s).unwrap();
    assert!(
        (both_dragged[0] - (c_left[0] + 60.0)).abs() <= 1.0 && (both_dragged[2] - before_cancel[2]).abs() <= 1.0,
        "second drag of other side before first reply keeps both sides on pen: {both_dragged:?} vs left={} right={}",
        c_left[0] + 60.0,
        before_cancel[2]
    );
    send_open_text_pen(&mut cancel_s, 1005, PenPhase::Up, [c_left[0] + 60.0, c_left[1]], 0.5);
    cancel_s.finish_text_layout(first_job.run()).unwrap();
    let after_first_reply = overlay_frame_doc_bounds(&cancel_s).unwrap();
    assert!(
        (after_first_reply[0] - (c_left[0] + 60.0)).abs() <= 1.0 && (after_first_reply[2] - before_cancel[2]).abs() <= 1.0,
        "first reply does not pull second side back while second reply is pending: {after_first_reply:?}"
    );
    lay_out(&mut cancel_s);
    let final_b = overlay_frame_doc_bounds(&cancel_s).unwrap();
    assert!((final_b[0] - (c_left[0] + 60.0)).abs() <= 1.5 && (final_b[2] - before_cancel[2]).abs() <= 1.5, "settled frame matches both drags: {final_b:?}");
}

#[test]
fn every_text_property_control_has_a_drawer_row_with_a_unique_existing_icon() {
    use std::collections::HashMap;

    let check_bar = |s: &UiSession<Recorder>, label: &str| {
        let bar = s.state.settings_bar.as_ref().unwrap_or_else(|| panic!("{label}: missing settings bar"));
        assert!(!bar.completion.iter().any(|i| i.setting_id() == Some("text-properties")), "{label}: Aa must be removed");
        assert!(!bar.completion.iter().any(|i| i.setting_id() == Some("text-letters")), "{label}: Letters button must be removed");
        assert!(bar.completion.len() == 1 && bar.completion[0].setting_id() == Some("text-done") && bar.completion[0].separated, "{label}: separated Done stays");
        let phone = s.phone_layout().is_some();
        let typed = s.typing_property_target().expect("typing target");
        let tp = s.story_text_properties(typed.layer).expect("story text properties");
        let controls = super::text_properties::controls(&tp, s.localization());
        let icons_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons");
        let mut seen_icons: HashMap<&str, String> = HashMap::new();
        for control in &controls {
            let expected_id = super::canvas_bar::text_property_bar_id(&control.key);
            let entry = bar.entries.iter().find(|e| e.id == expected_id)
                .unwrap_or_else(|| panic!("{label}: missing drawer row for controls() key '{}'", control.key));
            if phone && control.disabled {
                assert!(entry.item.is_none(), "{label}: phone must omit disabled row '{}'", entry.id);
            } else {
                assert!(entry.item.is_some(), "{label}: drawer row '{}' for '{}' has no bound item", entry.id, control.key);
            }
        }
        for entry in &bar.entries {
            let Some(item) = entry.item.as_ref() else { continue };
            let icon = item.icon.unwrap_or_else(|| panic!("{label}: row '{}' has no icon", entry.id));
            let svg = icons_dir.join(format!("layer-{icon}-symbolic.svg"));
            assert!(svg.is_file(), "{label}: row '{}' icon '{icon}' missing file {}", entry.id, svg.display());
            if entry.id != "text-font" {
                assert_ne!(icon, "text", "{label}: row '{}' must not reuse the generic T icon", entry.id);
            }
            if let Some(prev) = seen_icons.insert(icon, entry.id.clone()) {
                panic!("{label}: rows '{prev}' and '{}' share icon '{icon}'", entry.id);
            }
        }
    };

    let letter_keys = [
        "text_letter_offset_x",
        "text_letter_offset_y",
        "text_letter_scale_x",
        "text_letter_scale_y",
        "text_letter_rotation",
        "text_letter_send_back",
        "text_letter_bring_forward",
        "text_letter_reset",
    ];

    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "Hello");
    check_bar(&s, "point");

    let layer = s.state.layer_properties.layer.expect("text layer");
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "text_outline".into(), value: layer_core::EffectValue::Toggle(true) } }).unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "text_outline_corners".into(), value: layer_core::EffectValue::Choice(0) } }).unwrap();
    text(&mut s, TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false });
    text(&mut s, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: true });
    text(&mut s, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: true });
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "text_letter_offset_x".into(), value: layer_core::EffectValue::Number(0.25) } }).unwrap();
    lay_out(&mut s);
    check_bar(&s, "point+outline+miter+letters");
    let desk_letters_bar = s.state.settings_bar.as_ref().unwrap();
    for key in letter_keys {
        let entry = desk_letters_bar.entries.iter().find(|e| e.id == key).unwrap_or_else(|| panic!("desktop missing letter row '{key}'"));
        let Some(ToolOption::Property { control, .. }) = entry.item.as_ref().map(|i| &i.option) else {
            panic!("letter row '{key}' must bind a Property control");
        };
        assert!(!control.disabled, "letter row '{key}' must be enabled when two shifted letters are highlighted");
    }

    let mut boxed = open_box_for_steady_test("東京", TextFlow::Vertical, [180.0, 220.0], [400.0, 300.0], 48.0);
    text(&mut boxed, TextAction::SelectAll);
    text(&mut boxed, TextAction::OpenReading);
    text(&mut boxed, TextAction::SetReadingInput { text: "とう きょう".into() });
    text(&mut boxed, TextAction::AcceptReading);
    text(&mut boxed, TextAction::Step { to: TextMove::End, span: TextSpan::All, extend: false });
    write(&mut boxed, " 12");
    lay_out(&mut boxed);
    let layer = boxed.state.layer_properties.layer.expect("boxed layer");
    boxed.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "text_outline".into(), value: layer_core::EffectValue::Toggle(true) } }).unwrap();
    boxed.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "text_outline_corners".into(), value: layer_core::EffectValue::Choice(0) } }).unwrap();
    check_bar(&boxed, "vertical-box-east-asian-reading-outline");

    for (shape_label, shape, per_side) in [
        ("balloon-rounded-per-side", super::text_balloon::BalloonShape::Rounded, true),
        ("balloon-cloud", super::text_balloon::BalloonShape::Cloud, false),
    ] {
        let mut balloon = typing_session();
        invoke(&mut balloon, CommandId::Balloon);
        balloon.dispatch(UiAction::Balloon { action: super::text_balloon::BalloonAction::SetShape { shape } }).unwrap();
        for (t, (phase, pos)) in [(PenPhase::Down, [180.0, 140.0]), (PenPhase::Move, [360.0, 260.0]), (PenPhase::Up, [360.0, 260.0])].into_iter().enumerate() {
            let tick = 10 + t as u64;
            let mut e = event(&balloon, tick, phase, 0.5);
            e.surface_position = surface_at(&balloon, pos);
            balloon.pen(e);
            balloon.frame(tick * 10_000_000, tick * 10_000_000).unwrap();
        }
        write(&mut balloon, "Hi");
        lay_out(&mut balloon);
        if per_side {
            let blayer = balloon.state.layer_properties.layer.expect("balloon layer");
            balloon.dispatch(UiAction::Effect { action: EffectAction::Set { layer: blayer, key: "balloon_margin_mode".into(), value: layer_core::EffectValue::Choice(1) } }).unwrap();
            lay_out(&mut balloon);
        }
        check_bar(&balloon, shape_label);
    }

    let mut phone = UiSession::blank_on_screen(
        Recorder::default(),
        [360, 740],
        Platform::Android,
        Localizer::shared(UiLanguage::English),
        Some(crate::ScreenInfo { extent: [360, 740], ppi: Some(160) }),
        layer_core::MemoryBudget::process(),
    ).unwrap();
    phone.set_viewport([360., 740.], [360, 740]).unwrap();
    phone.install_text_layout(&(Arc::new(Typesetter::new(FONTS.clone())) as Arc<dyn TextLayout>));
    start_text(&mut phone);
    write(&mut phone, "Hi");
    check_bar(&phone, "phone-point");
    let phone_bar = phone.state.settings_bar.as_ref().unwrap();
    for omitted in ["text_leading", "text_pair_kerning", "text_last_line", "text_line_breaks", "text_letter_offset_x", "text_letter_reset"] {
        assert!(
            phone_bar.entries.iter().find(|e| e.id == omitted).is_none_or(|e| e.item.is_none()),
            "phone omits inapplicable row '{omitted}'"
        );
    }
    text(&mut phone, TextAction::SelectAll);
    let phone_layer = phone.state.layer_properties.layer.expect("phone text layer");
    phone.dispatch(UiAction::Effect { action: EffectAction::Set { layer: phone_layer, key: "text_letter_rotation".into(), value: layer_core::EffectValue::Number(15.0) } }).unwrap();
    lay_out(&mut phone);
    check_bar(&phone, "phone-letters");
    let phone_letters_bar = phone.state.settings_bar.as_ref().unwrap();
    for key in letter_keys {
        let entry = phone_letters_bar.entries.iter().find(|e| e.id == key).unwrap_or_else(|| panic!("phone missing letter row '{key}'"));
        assert!(entry.item.is_some(), "phone shows enabled letter row '{key}' when letters are highlighted");
    }
    let desk_bar = s.state.settings_bar.as_ref().unwrap();
    for dimmed in ["text_leading", "text_pair_kerning", "text_last_line", "text_line_breaks"] {
        let entry = desk_bar.entries.iter().find(|e| e.id == dimmed).expect("desktop keeps inapplicable row");
        assert!(
            matches!(entry.item.as_ref().map(|i| &i.option), Some(ToolOption::Property { control, .. }) if control.disabled),
            "desktop dims inapplicable row '{dimmed}'"
        );
    }
}

#[test]
fn saved_text_bar_from_earlier_version_opens_with_new_rows_switched_off_and_eyes_pin_live() {
    let mut s = typing_session();
    let legacy = vec![
        crate::BarEntry { id: "size".into(), visible: true },
        crate::BarEntry { id: "text-font".into(), visible: true },
        crate::BarEntry { id: "text-flow".into(), visible: true },
        crate::BarEntry { id: "text-style".into(), visible: false },
        crate::BarEntry { id: "text-align".into(), visible: true },
        crate::BarEntry { id: "text-letters".into(), visible: true },
    ];
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings { key: "text".into(), entries: legacy },
    }).unwrap();
    start_text(&mut s);
    write(&mut s, "Hello");

    let bar = s.state.settings_bar.as_ref().expect("typing bar");
    assert!(bar.resettable);
    let shown_ids: Vec<_> = bar.items.iter().filter_map(|i| i.setting_id()).collect();
    assert_eq!(shown_ids, ["size", "text-font", "text-flow", "text-align"]);
    assert!(!bar.entries.iter().any(|e| e.id == "text-letters"), "removed text-letters entry is dropped on load");
    assert!(bar.entries.iter().filter(|e| !["size", "text-font", "text-flow", "text-style", "text-align"].contains(&e.id.as_str())).all(|e| !e.visible), "all new rows join switched off");

    let mut pinned: Vec<_> = bar.entries.iter().map(|e| crate::BarEntry { id: e.id.clone(), visible: e.visible }).collect();
    for id in ["text_tracking", "text_underline"] {
        pinned.iter_mut().find(|e| e.id == id).unwrap().visible = true;
    }
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings { key: "text".into(), entries: pinned },
    }).unwrap();
    let bar = s.state.settings_bar.as_ref().unwrap();
    assert!(bar.items.iter().any(|i| i.setting_id() == Some("text_tracking")));
    assert!(bar.items.iter().any(|i| i.setting_id() == Some("text_underline")));

    let layer = s.state.layer_properties.layer.unwrap();
    s.dispatch(UiAction::Effect {
        action: EffectAction::Set { layer, key: "text_tracking".into(), value: layer_core::EffectValue::Number(0.2) },
    }).unwrap();
    lay_out(&mut s);
    let tracking = s.state.settings_bar.as_ref().unwrap().items.iter().find_map(|i| match &i.option {
        ToolOption::Property { control, .. } if control.key == "text_tracking" => Some(control.value.clone()),
        _ => None,
    });
    assert_eq!(tracking, Some(layer_core::EffectValue::Number(0.2)));

    s.dispatch(UiAction::Customize { action: CustomizationAction::ResetBarSettings { key: "text".into() } }).unwrap();
    let reset_ids: Vec<_> = s.state.settings_bar.as_ref().unwrap().items.iter().filter_map(|i| i.setting_id()).collect();
    assert_eq!(reset_ids, ["text-font", "size", "text-style", "text-align"]);
    assert!(!s.state.settings_bar.as_ref().unwrap().resettable);
}

#[test]
fn pinned_text_favorites_survive_idle_edits_base_row_reset_and_reload() {
    let mut s = typing_session();
    s.adopt_workspace(
        crate::PreparedWorkspace::new(
            crate::WorkspaceCapture::from_template(&crate::WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap(),
        ).unwrap(),
    ).unwrap();
    start_text(&mut s);
    write(&mut s, "Hello");

    let bar = s.state.settings_bar.as_ref().expect("typing bar");
    let mut pinned: Vec<_> = bar.entries.iter().map(|e| crate::BarEntry { id: e.id.clone(), visible: e.visible }).collect();
    let keep = ["text_tracking", "text_letter_reset", "text_reading", "balloon_clear_flow"];
    for id in keep {
        pinned.iter_mut().find(|e| e.id == id).unwrap_or_else(|| panic!("missing '{id}' while typing")).visible = true;
    }
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings { key: "text".into(), entries: pinned },
    }).unwrap();

    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::Text);
    assert!(!s.typing.open(), "idle Text tool");

    let idle_bar = s.state.settings_bar.as_ref().expect("idle fixed text bar");
    let mut toggled_idle: Vec<_> = idle_bar.entries.iter().map(|e| crate::BarEntry { id: e.id.clone(), visible: e.visible }).collect();
    toggled_idle.iter_mut().find(|e| e.id == "size").unwrap().visible = false;
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings { key: "text".into(), entries: toggled_idle },
    }).unwrap();
    let after_toggle = s.state.workspace.layout.bar_settings.get("text").expect("saved text bar after idle toggle");
    for id in keep {
        assert!(
            after_toggle.iter().any(|e| e.id == id && e.visible),
            "pinned '{id}' must survive toggling Size while idle: {after_toggle:?}"
        );
    }

    let idle_bar = s.state.settings_bar.as_ref().expect("idle fixed text bar");
    let mut base_restored: Vec<_> = idle_bar.entries.iter().map(|e| crate::BarEntry { id: e.id.clone(), visible: e.visible }).collect();
    base_restored.iter_mut().find(|e| e.id == "size").unwrap().visible = true;
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings { key: "text".into(), entries: base_restored },
    }).unwrap();
    let after_base_restore = s.state.workspace.layout.bar_settings.get("text")
        .expect("restoring the five base rows while extras are pinned must not reset bar_settings");
    for id in keep {
        assert!(
            after_base_restore.iter().any(|e| e.id == id && e.visible),
            "pinned '{id}' must survive returning the five base rows to defaults: {after_base_restore:?}"
        );
    }

    let saved_json = serde_json::to_string(&s.durable_workspace()).unwrap();
    let mut reloaded_ws: crate::WorkspaceState = serde_json::from_str(&saved_json).unwrap();
    reloaded_ws.layout.retain_admitted();
    let mut fresh = typing_session();
    fresh.adopt_workspace(
        crate::PreparedWorkspace::new(crate::WorkspaceCapture::from_template(&reloaded_ws.layout).unwrap()).unwrap(),
    ).unwrap();
    start_text(&mut fresh);
    write(&mut fresh, "Again");
    let reloaded_bar = fresh.state.settings_bar.as_ref().expect("reloaded typing bar");
    assert!(reloaded_bar.resettable);
    for id in keep {
        assert!(
            reloaded_bar.entries.iter().any(|e| e.id == id && e.visible),
            "pinned '{id}' must survive workspace reload"
        );
    }

    let mut phone = UiSession::blank_on_screen(
        Recorder::default(),
        [360, 740],
        Platform::Android,
        Localizer::shared(UiLanguage::English),
        Some(crate::ScreenInfo { extent: [360, 740], ppi: Some(160) }),
        layer_core::MemoryBudget::process(),
    ).unwrap();
    phone.set_viewport([360., 740.], [360, 740]).unwrap();
    phone.install_text_layout(&(Arc::new(Typesetter::new(FONTS.clone())) as Arc<dyn TextLayout>));
    phone.adopt_workspace(
        crate::PreparedWorkspace::new(crate::WorkspaceCapture::from_template(&reloaded_ws.layout).unwrap()).unwrap(),
    ).unwrap();
    start_text(&mut phone);
    write(&mut phone, "Hi");
    let phone_bar = phone.state.settings_bar.as_ref().expect("phone typing bar");
    let reset_entry = phone_bar.entries.iter().find(|e| e.id == "text_letter_reset").expect("letter reset kept on phone");
    assert!(reset_entry.visible && reset_entry.item.is_none(), "phone hides disabled pinned row without dropping its pin");
    assert!(!phone_bar.items.iter().any(|i| i.setting_id() == Some("text_letter_reset")));
    text(&mut phone, TextAction::SelectAll);
    let phone_layer = phone.state.layer_properties.layer.expect("phone text layer");
    phone.dispatch(UiAction::Effect { action: EffectAction::Set { layer: phone_layer, key: "text_letter_rotation".into(), value: layer_core::EffectValue::Number(15.0) } }).unwrap();
    lay_out(&mut phone);
    let phone_bar = phone.state.settings_bar.as_ref().expect("phone typing bar after letter shift");
    assert!(phone_bar.items.iter().any(|i| i.setting_id() == Some("text_letter_reset")), "pinned row reappears once enabled on phone");
}

#[test]
fn canvas_bar_move_entry_inserts_at_full_index_across_unavailable_rows() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "Hello");
    let bar = s.state.settings_bar.as_ref().expect("typing bar").clone();
    assert!(bar.move_entry(0, 0).is_none());
    let applicable: Vec<_> = bar.entries.iter().filter(|e| e.item.is_some()).map(|e| e.id.as_str()).collect();
    assert!(bar.move_entry(0, applicable.len()).is_none());
    assert!(bar.move_entry(applicable.len(), 0).is_none());
    let mut keyless = bar.clone();
    keyless.key = None;
    assert!(keyless.move_entry(0, 1).is_none());

    let vis_outline = applicable.iter().position(|&id| id == "text_outline").expect("text_outline available");
    let vis_kern = applicable.iter().position(|&id| id == "text_pair_kerning").expect("text_pair_kerning available");
    assert_eq!(vis_kern, vis_outline + 1, "outline sub-rows are unavailable while outline is off");
    assert!(bar.entries.iter().find(|e| e.id == "text_outline_width").unwrap().item.is_none());

    let move_down = bar.move_entry(vis_outline, vis_kern).expect("move text_outline down past unavailable sub-rows");
    s.dispatch(move_down).unwrap();
    let layer = s.state.layer_properties.layer.unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "text_outline".into(), value: layer_core::EffectValue::Toggle(true) } }).unwrap();
    lay_out(&mut s);

    let ids: Vec<_> = s.state.settings_bar.as_ref().unwrap().entries.iter().map(|e| e.id.as_str()).collect();
    let pos = |id: &str| ids.iter().position(|&x| x == id).unwrap();
    assert!(
        pos("text_outline_width") < pos("text_pair_kerning") && pos("text_pair_kerning") < pos("text_outline"),
        "full-index insertion places [X, B, A] instead of swap [B, X, A]: {:?}",
        &ids[pos("text_leading")..=pos("text_outline")]
    );

    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "text_outline".into(), value: layer_core::EffectValue::Toggle(false) } }).unwrap();
    lay_out(&mut s);
    let bar_after = s.state.settings_bar.as_ref().unwrap().clone();
    let app_after: Vec<_> = bar_after.entries.iter().filter(|e| e.item.is_some()).map(|e| e.id.as_str()).collect();
    let vis_leading = app_after.iter().position(|&id| id == "text_leading").unwrap();
    let vis_kern_after = app_after.iter().position(|&id| id == "text_pair_kerning").unwrap();
    assert_eq!(vis_kern_after, vis_leading + 1);
    let move_up = bar_after.move_entry(vis_kern_after, vis_leading).expect("move text_pair_kerning up past unavailable sub-rows");
    s.dispatch(move_up).unwrap();
    let ids_up: Vec<_> = s.state.settings_bar.as_ref().unwrap().entries.iter().map(|e| e.id.as_str()).collect();
    let pos_up = |id: &str| ids_up.iter().position(|&x| x == id).unwrap();
    assert!(
        pos_up("text_pair_kerning") < pos_up("text_leading") && pos_up("text_leading") < pos_up("text_outline_width"),
        "moving up inserts [B, A, X] before A: {:?}",
        &ids_up[pos_up("text_pair_kerning")..=pos_up("text_outline_width")]
    );
}

#[test]
fn typing_drawer_uncovers_covered_words_once_on_desktop_and_tablet_with_keyboard() {
    let run_case = |viewport: [f32; 2], keyboard: f32, click_at: [f64; 2], drawer: crate::Bounds, expect_move: bool| {
        let mut s = typing_session();
        s.set_viewport(viewport, viewport.map(|v| v as u32)).unwrap();
        if keyboard > 0. {
            s.state.phone.keyboard = keyboard;
        }
        invoke(&mut s, CommandId::Text);
        click_text(&mut s, 10, click_at);
        text(&mut s, TextAction::Look { look: TextLook::Size(48.0) });
        write(&mut s, "Hello");
        text(&mut s, TextAction::SelectAll);
        lay_out(&mut s);
        let cam_before = s.state.camera.translation;
        let words_before = s.selected_words_bounds().expect("selection bounds");
        let covered_before = crate::Bounds { x: words_before[0], y: words_before[1], width: words_before[2], height: words_before[3] }
            .intersection(drawer)
            .is_some();
        assert_eq!(covered_before, expect_move, "setup at {viewport:?} kb={keyboard}");

        let facts = crate::ChromeFacts { settings_bar_popover: Some(drawer), ..Default::default() };
        s.input(crate::UiInput::Chrome { event: crate::ChromeEvent::Refresh, facts: facts.clone(), viewport }).unwrap();
        let cam_after_open = s.state.camera.translation;
        if expect_move {
            assert_ne!(cam_after_open, cam_before, "opening drawer over covered words must pan once ({viewport:?}, kb={keyboard})");
            let words_after = s.selected_words_bounds().expect("selection bounds after open");
            let rect_after = crate::Bounds { x: words_after[0], y: words_after[1], width: words_after[2], height: words_after[3] };
            assert!(rect_after.intersection(drawer).is_none(), "words {rect_after:?} must clear drawer {drawer:?} at {viewport:?} kb={keyboard}");
        } else {
            assert_eq!(cam_after_open, cam_before, "uncovered words must not move when drawer opens");
        }

        let layer = s.state.layer_properties.layer.unwrap();
        s.dispatch(UiAction::Effect {
            action: EffectAction::Set { layer, key: "text_tracking".into(), value: layer_core::EffectValue::Number(0.1) },
        }).unwrap();
        lay_out(&mut s);
        assert_eq!(s.state.camera.translation, cam_after_open, "no further motion while open and uncovered");
    };

    let desktop_drawer = crate::Bounds { x: 560.0, y: 400.0, width: 455.0, height: 364.0 };
    run_case([1280.0, 820.0], 0.0, [640.0, 440.0], desktop_drawer, true);
    run_case([1280.0, 820.0], 0.0, [640.0, 650.0], desktop_drawer, true);
    run_case([1280.0, 820.0], 0.0, [140.0, 440.0], desktop_drawer, false);

    let tablet_drawer = crate::Bounds { x: 480.0, y: 72.0, width: 455.0, height: 296.0 };
    run_case([1000.0, 700.0], 280.0, [560.0, 220.0], tablet_drawer, true);
}
