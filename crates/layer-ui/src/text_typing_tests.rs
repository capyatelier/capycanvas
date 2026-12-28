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
    let mut opened = launched(UiSession::from_project(Recorder::default(), document, None, [800, 600], Platform::Gtk).unwrap());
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
fn a_click_with_move_selects_a_text_on_another_layer_and_a_drag_does_not() {
    for tool in CLICKERS {
        for command in [CommandId::AddLayer, CommandId::NewVectorLayer] {
            let mut s = typing_session();
            start_text(&mut s);
            write(&mut s, "Hello");
            text(&mut s, TextAction::Done);
            let [x0, y0, x1, y1] = s.selected_vector_bounds().unwrap().map(f64::from);
            let (layer, item, ..) = saved_texts(&s).remove(0);
            invoke(&mut s, command);
            invoke(&mut s, CommandId::Move);
            let active = s.engine.document().working.occurrence;
            let at = [x0 + 4., (y0 + y1) * 0.5];
            drag_text(&mut s, 200, tool, &[[x0 - 30., y0 - 30.], [x1, y1], [x1 + 30., y1 + 30.]]);
            drag_text(&mut s, 220, tool, &[at, [at[0] + 40., at[1]], [at[0] + 80., at[1]]]);
            assert_eq!(s.engine.document().working.occurrence, active, "{tool:?} after {command:?}: a drag stays in its layer");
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
    for mode in [FingerDrawing::On, FingerDrawing::Off, FingerDrawing::MoveCanvas] {
        let mut s = typing_session();
        s.state.settings.finger_drawing = mode;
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
        assert!(s.state.text_typing.is_some(), "a tap starts a text when fingers are {mode:?}");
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
        assert!(s.state.text_typing.is_none(), "a tap outside ends it when fingers are {mode:?}");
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
    drag_text(&mut s, 120, finger, &[start, [x0, start[1]], [x0 - 5., start[1]]]);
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
fn all_text_settings_open_beside_the_words_without_ending_them() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "open");
    let offered = |s: &UiSession<Recorder>| s.state.settings_bar.as_ref().unwrap().action(0, &UiAction::Text { action: TextAction::Properties }).unwrap().enabled;
    let in_view = |s: &UiSession<Recorder>| (s.panel_is_presented(Panel::Properties), offered(s));
    let group = |s: &UiSession<Recorder>| s.state.workspace.layout.panel_group(Panel::Properties).unwrap();
    text(&mut s, TextAction::Properties);
    let layout = &s.state.workspace.layout;
    let beside = layout.panels.iter().map(|panel| panel.id).find(|panel| *panel != Panel::Properties && layout.panel_group(*panel) == Some(group(&s))).unwrap();
    let customize = |action| UiAction::Customize { action };
    type Close<'a> = &'a dyn Fn(&UiSession<Recorder>) -> UiAction;
    let ways: [Close; 3] = [
        &|s| UiAction::SelectPanelTab { group: group(s), panel: beside },
        &|s| customize(CustomizationAction::SetColumnCollapsed { group: group(s), collapsed: true }),
        &|_| customize(CustomizationAction::SetPanelVisible { panel: Panel::Properties, visible: false }),
    ];
    for close in ways {
        text(&mut s, TextAction::Properties);
        assert_eq!(in_view(&s), (true, false));
        let close = close(&s);
        s.dispatch(close.clone()).unwrap();
        assert_eq!(in_view(&s), (false, true), "{close:?}");
    }
    text(&mut s, TextAction::Properties);
    assert_eq!(in_view(&s), (true, false));
    write(&mut s, "ed");
    assert_eq!(typed(&s).0, "opened");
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
    assert_eq!(menu.sections.iter().map(|section| section.iter().filter(|item| item.selected == Some(true)).count()).collect::<Vec<_>>(), [1, 1], "sides and direction share the Align menu");
    assert!(bar.items.iter().any(|item| matches!(&item.option, ToolOption::Numeric(field) if field.id == "size")));
    let measure = CanvasBarMeasure { items: vec![110., 118., 72., 36.], completion: vec![36.; 2], more: 32., height: 36., gap: 4., ..measure(bar, 0.) };
    let shown = |width| fit_settings_bar_in(bar, &measure, width, true).items.into_iter().map(|item| item.id.to_string()).collect::<Vec<_>>();
    assert_eq!(shown(344.), ["text-font", "size", "text-align"], "a phone keeps Align and leaves B and I to Aa");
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
    text(&mut s, TextAction::Done);
    assert!(s.state.settings_bar.as_ref().is_none_or(|bar| !bar.is_trial()));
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
fn the_phone_button_for_all_text_settings_dims_only_while_they_are_on_screen() {
    let mut s = typing_session();
    start_text(&mut s);
    write(&mut s, "open");
    let offered = |s: &UiSession<Recorder>| s.state.settings_bar.as_ref().unwrap().action(0, &UiAction::Text { action: TextAction::Properties }).unwrap().enabled;
    text(&mut s, TextAction::Properties);
    assert!(!offered(&s), "the docked panel shows them");
    s.set_viewport([420., 900.], [420, 900]).unwrap();
    s.update_settings_bar();
    assert!(offered(&s), "a phone shows no docked panel");
    text(&mut s, TextAction::Properties);
    s.update_settings_bar();
    assert_eq!((s.state.active_phone_sheet(), offered(&s)), (Some(PhoneSheetKind::Drawer(crate::PhoneDrawerAnchor::Sheet)), false));
    s.dispatch(UiAction::Phone { action: crate::PhoneAction::DismissSheet { sheet: None } }).unwrap();
    assert_eq!((s.state.active_phone_sheet(), offered(&s), typed(&s).0.as_str()), (None, true, "open"));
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
    s.capture_project_save(saving, DocumentLocation { uri: "file:///typed.capy".into(), name: "typed.capy".into() }).unwrap();
    s.complete_document_request(saving, Ok(true)).unwrap();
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

    text(&mut s, TextAction::AdjustLetters);
    let [lx0, ly0, lx1, ly1] = s.selected_vector_bounds().unwrap().map(f64::from);
    let pick = [lx0 + (lx1 - lx0) * 0.1, ly0 + (ly1 - ly0) * 0.3];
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
    assert_matches_full(&mut s, "adjust_letters_live_preview");
    let mut e = event(&s, 202, PenPhase::Up, 0.5);
    e.surface_position = surface_at(&s, [pick[0] + 24., pick[1] + 12.]);
    s.pen(e);
    s.frame(202 * 10_000_000, 202 * 10_000_000).unwrap();
    lay_out(&mut s);
    assert_matches_full(&mut s, "adjust_letters_commit");
}
