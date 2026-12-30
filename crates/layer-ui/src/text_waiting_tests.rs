use layer_core::authored::{Affine64 as TextPlace, text::{FontDescriptor, Frame as TextFrame, ParagraphStyle, ResultMode}, vector::VectorObject as TextObject};

fn library_font(id: &str) -> FontDescriptor {
    let font = font_library::library().font(id).unwrap();
    crate::fonts::described(&font.id, &font.name, &font.faces[0])
}
fn unset_object(words: &[(String, [f64; 2])], font: &FontDescriptor) -> TextObject {
    words.iter().fold(TextObject::default(), |object, (words, at)| {
        let chars = CharStyle { size: Some(20.), ..CharStyle::new(0) };
        let story = Story::plain(words, font.clone(), chars, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
        let result = TextResult::waiting(TextRange::new(0, words.len() as u64));
        object.with_text(&story, &TextFrame::point(), &result, &[], TextPlace([1., 0., 0., 1., at[0], at[1]])).unwrap().0
    })
}
fn unset_page(layers: usize, on_each: usize) -> UiSession<Recorder> {
    let mut s = typing_session();
    for layer in 0..layers {
        let far = if layer % 2 == 0 { 0. } else { 90_000. };
        let words: Vec<_> = (0..on_each).map(|at| (format!("Word {layer} {at}"), [far + 40. * at as f64, 20. + 8. * layer as f64])).collect();
        let object = unset_object(&words, &library_font("noto-sans-cjk"));
        s.new_vector_layer(object, format!("Page {layer}")).unwrap();
    }
    s
}
fn first_turn(s: &mut UiSession<Recorder>) -> TextLayoutReply {
    loop {
        let turn = s.take_text_layout().expect("texts are laid out without being asked for").run();
        if !turn.waits_for_fonts() { return turn; }
        s.finish_text_layout(turn).unwrap();
        fetch_all(&FONTS);
        s.fonts_arrived();
    }
}
fn unset_texts(s: &UiSession<Recorder>) -> Vec<(OccurrenceHandle, ItemId, [f64; 4])> {
    let scene = s.engine.document().scene();
    scene.order().iter().filter_map(|&layer| Some((layer, scene.vector_layer(layer)?)))
        .flat_map(|(layer, object)| object.unset_texts().into_iter().map(move |(item, room)| (layer, item, room))).collect()
}

#[test]
fn a_thousand_texts_without_a_layout_get_one_after_opening_while_one_is_edited() {
    let mut s = unset_page(10, 100);
    assert_eq!(unset_texts(&s).len(), 1000);
    s.refresh_file_state();
    let (steps, modified) = (s.engine.undo_len(), s.state.document_file.modified);
    let first = first_turn(&mut s);
    assert!(s.take_text_layout().is_none(), "one turn at a time");
    s.finish_text_layout(first).unwrap();
    let left = unset_texts(&s);
    assert!(left.len() < 1000 && left.iter().filter(|(.., room)| room[0] >= 90_000.).count() == 500, "those in view come first");

    let (layer, item, _) = left[0];
    let words = saved_texts(&s).iter().find(|text| (text.0, text.1) == (layer, item)).unwrap().2.text.to_string();
    let turn = s.take_text_layout().unwrap();
    s.edit_text(layer, item, None).unwrap();
    let typed = s.take_text_layout().expect("typing goes ahead of the rest");
    s.finish_text_layout(typed.run()).unwrap();
    text(&mut s, TextAction::Write { write: TextWrite::text("!") });
    assert_eq!(s.engine.undo_len(), steps + 1);
    s.finish_text_layout(turn.run()).unwrap();
    lay_out(&mut s);
    assert_eq!(unset_texts(&s).len(), 0);
    assert!(saved_texts(&s).iter().all(|(.., result)| result.playback.stamp.mode == ResultMode::Native));
    let now = saved_texts(&s).iter().find(|text| (text.0, text.1) == (layer, item)).unwrap().2.text.to_string();
    assert_eq!((typed_words(&s), now), (format!("{words}!"), format!("{words}!")));
    assert_eq!((s.engine.undo_len(), s.state.document_file.modified), (steps + 1, true));
    invoke(&mut s, CommandId::Undo);
    text(&mut s, TextAction::Done);
    lay_out(&mut s);
    assert_eq!((unset_texts(&s).len(), s.engine.undo_len()), (0, steps));
    s.refresh_file_state();
    assert_eq!(s.state.document_file.modified, modified, "layouts alone leave nothing to save");
}
fn typed_words(s: &UiSession<Recorder>) -> String { typed(s).0 }

#[test]
fn layouts_wait_until_the_stroke_is_finished() {
    let mut s = typing_session();
    let paint = s.engine.document().working.occurrence.unwrap();
    let object = unset_object(&[("Under the pen".into(), [40., 60.])], &library_font("noto-sans-cjk"));
    s.new_vector_layer(object, "Text".into()).unwrap();
    s.layer_action(LayerAction::Select { id: occurrence_token(paint), mask: false }).unwrap();
    let turn = first_turn(&mut s);
    s.pen(event(&s, 1, PenPhase::Down, 1.));
    s.pen(event(&s, 2, PenPhase::Move, 1.));
    s.frame(2, 2).unwrap();
    s.finish_text_layout(turn).unwrap();
    assert_eq!(unset_texts(&s).len(), 1);
    assert!(s.take_text_layout().is_none());
    s.pen(event(&s, 3, PenPhase::Up, 1.));
    for ms in [3, 62, 100, 200] { s.frame(ms * 1_000_000, ms * 1_000_000).unwrap(); }
    assert_eq!(unset_texts(&s).len(), 0);
}

#[test]
fn a_text_waits_for_the_list_of_fonts_before_another_font_stands_in() {
    let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
    fonts.expect_fonts();
    let mut s = typing_session_with(&fonts);
    let object = unset_object(&[("Not here".into(), [40., 60.])], &FontDescriptor::new(vec!["Font Nobody Has".into()]));
    s.new_vector_layer(object, "Text".into()).unwrap();
    s.refresh_file_state();
    let (before, steps, modified) = (s.engine.document().revision, s.engine.undo_len(), s.state.document_file.modified);
    let turn = s.take_text_layout().unwrap().run();
    s.finish_text_layout(turn).unwrap();
    assert_eq!((unset_texts(&s).len(), s.engine.document().revision), (1, before));
    assert!(s.take_text_layout().is_none(), "it is tried once");
    fonts.all_known();
    s.fonts_arrived();
    lay_out_with(&mut s, &fonts);
    s.refresh_file_state();
    assert_eq!((unset_texts(&s).len(), s.engine.undo_len(), s.state.document_file.modified), (0, steps, modified));
    assert!(letter_style(&saved_texts(&s)[0].2, 0).stand_in.is_some());
}

#[test]
fn a_font_that_stands_in_stays_when_the_drawing_is_opened_and_edited_with_the_original_installed() {
    let mut s = typing_session();
    for (name, words, at) in [("Lato", "Dear Reader", 60.), ("Adwaita Sans", "Yours", 300.)] {
        s.new_vector_layer(unset_object(&[(words.into(), [40., at])], &FontDescriptor::new(vec![name.into()])), name.into()).unwrap();
    }
    lay_out(&mut s);
    let looks = |s: &UiSession<Recorder>| saved_texts(s).iter().map(|(.., story, result)| {
        let style = letter_style(story, 0);
        let stand_in = style.stand_in.as_ref().expect("another font stands in");
        (story.fonts[style.face as usize].families[0].to_string(), story.fonts[stand_in.face as usize].catalog.as_deref().unwrap().to_owned(), stand_in.size_ratio, result.faces.len())
    }).collect::<Vec<_>>();
    let before = looks(&s);
    assert_eq!(before.iter().map(|(name, font, size, faces)| (name.as_str(), font.as_str(), (size * 100.).round(), *faces)).collect::<Vec<_>>(), [("Adwaita Sans", "roboto", 107., 1), ("Lato", "carlito", 110., 1)]);

    let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
    fonts.add(include_bytes!("../../layer-ui-kit/fonts/adwaita-sans/AdwaitaSans-Regular.ttf")[..].into(), [8; 32]).unwrap();
    let mut s = reopened_with(&s, &fonts);
    s.know_fonts(&fonts.known());
    let steps = s.engine.undo_len();
    for (at, (layer, item, ..)) in saved_texts(&s).into_iter().enumerate() {
        s.edit_text(layer, item, None).unwrap();
        lay_out_with(&mut s, &fonts);
        assert_eq!(s.engine.undo_len(), steps + at, "opening a text is no step");
        s.dispatch(UiAction::Text { action: TextAction::Write { write: TextWrite::text("!") } }).unwrap();
        lay_out_with(&mut s, &fonts);
        s.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
        assert_eq!(s.engine.undo_len(), steps + at + 1);
    }
    assert_eq!((looks(&s), saved_words(&s).iter().all(|words| words.contains('!'))), (before, true));
}

#[test]
fn a_font_that_stands_in_belongs_to_the_first_edit_of_an_opened_text() {
    let mut s = typing_session();
    s.new_vector_layer(unset_object(&[("Dear".into(), [40., 60.])], &FontDescriptor::new(vec!["Lato".into()])), "Lato".into()).unwrap();
    let (steps, (layer, item, before, _)) = (s.engine.undo_len(), saved_texts(&s).remove(0));
    s.edit_text(layer, item, None).unwrap();
    lay_out(&mut s);
    assert_eq!(s.engine.undo_len(), steps, "opening a text is no step");
    text(&mut s, TextAction::Write { write: TextWrite::text("!") });
    text(&mut s, TextAction::Done);
    assert_eq!((s.engine.undo_len(), letter_style(&saved_texts(&s)[0].2, 0).stand_in.is_some()), (steps + 1, true));
    invoke(&mut s, CommandId::Undo);
    assert_eq!((saved_words(&s), s.engine.undo_len()), (vec![before.text.to_string()], steps));
}

#[test]
fn a_hundred_texts_get_their_letters_however_late_their_fonts_arrive() {
    let wanted = [library_font("bangers"), library_font("caveat"), library_font("oswald"), FontDescriptor::new(vec!["Adwaita Sans".into()])];
    for before_own in 0..=3 {
        let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
        fonts.expect_fonts();
        let mut s = typing_session_with(&fonts);
        assert!(!s.uses_fonts());
        for (layer, font) in wanted.iter().enumerate() {
            let words: Vec<_> = (0..25).map(|at| (format!("Word {layer} {at}"), [40. * f64::from(at), 20. + 8. * layer as f64])).collect();
            s.new_vector_layer(unset_object(&words, font), format!("Page {layer}")).unwrap();
        }
        s.refresh_file_state();
        let (steps, modified) = (s.engine.undo_len(), s.state.document_file.modified);
        assert!(s.uses_fonts(), "texts that wait ask for the painter's own fonts");
        let mut files = 0;
        for turn in 0.. {
            assert!(turn < 1000, "texts still wait: {}", unset_texts(&s).len());
            let reply = s.take_text_layout().map(TextLayoutJob::run);
            let idle = reply.is_none();
            if files == before_own && fonts.known().added.is_empty() {
                fonts.add(ADWAITA.into(), [8; 32]).unwrap();
                fonts.all_known();
                s.know_fonts(&fonts.known());
            } else if let Some(file) = fonts.next_file() {
                files += 1;
                let crate::font_files::FontPlace::Packaged(name) = file.place.clone() else { panic!("{file:?}") };
                let path = format!("{}/../../assets/{}", env!("CARGO_MANIFEST_DIR"), name.replace("fonts/", "fonts/library/"));
                fonts.arrived(file, crate::font_files::unpack_font(std::fs::read(path).unwrap()).ok().map(Into::into));
                s.fonts_arrived();
            } else if idle { break; }
            if let Some(reply) = reply { s.finish_text_layout(reply).unwrap(); }
        }
        assert_eq!((unset_texts(&s).len(), files, s.uses_fonts()), (0, 3, false));
        for (_, _, story, result) in saved_texts(&s) {
            let own = story.fonts[0].catalog.is_none();
            assert_eq!(result.faces.len(), 1);
            assert_eq!(result.faces[0].descriptor.digest == Some([8; 32]), own, "{}", story.text);
        }
        s.refresh_file_state();
        assert_eq!((s.engine.undo_len(), s.state.document_file.modified), (steps, modified), "nothing to undo and nothing to save");
    }
}

const LATE: &str = "bangers";
const ADWAITA: &[u8] = include_bytes!("../../layer-ui-kit/fonts/adwaita-sans/AdwaitaSans-Regular.ttf");
fn before_its_font(words: &str) -> (UiSession<Recorder>, Arc<LibraryFonts>) {
    let mut drawn = typing_session();
    drawn.new_vector_layer(unset_object(&[(words.into(), [40., 60.])], &library_font(LATE)), words.into()).unwrap();
    lay_out(&mut drawn);
    let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
    let mut s = reopened_with(&drawn, &fonts);
    let (layer, item, ..) = saved_texts(&s).remove(0);
    s.edit_text(layer, item, None).unwrap();
    (s, fonts)
}
fn at_once(s: &mut UiSession<Recorder>, action: TextAction) { s.dispatch(UiAction::Text { action }).unwrap(); }
fn compose_at_once(s: &mut UiSession<Recorder>, write: TextWrite) { at_once(s, TextAction::Write { write }); }
fn type_at_once(s: &mut UiSession<Recorder>, words: &str) { compose_at_once(s, TextWrite::text(words)); }
#[track_caller]
fn assert_text(s: &UiSession<Recorder>, words: &str, font: Option<&str>) {
    let (.., story, result) = saved_texts(s).remove(0);
    assert_eq!(&*story.text, words);
    let mut drawn: Vec<_> = result.faces.iter().filter_map(|face| face.descriptor.catalog.as_deref()).collect();
    drawn.dedup();
    assert_eq!((drawn, result.playback.ink.is_empty(), unset_texts(s).len()), (font.into_iter().collect(), font.is_none(), usize::from(font.is_none())));
}

#[test]
fn words_finished_before_their_font_came_get_their_letters_when_it_does() {
    let finishes: [fn(&mut UiSession<Recorder>); 2] = [|s| at_once(s, TextAction::Done), |s| { invoke(s, CommandId::Pencil); }];
    for finish in finishes {
        let (mut s, fonts) = before_its_font("Dear");
        let steps = s.engine.undo_len();
        type_at_once(&mut s, "!");
        finish(&mut s);
        assert!(!s.typing.open());
        assert_text(&s, "Dear!", None);
        let [x0, y0, x1, y1] = unset_texts(&s)[0].2;
        assert!(x1 - x0 > 20. && y1 - y0 > 15., "the words keep their room");
        lay_out_with(&mut s, &fonts);
        assert_text(&s, "Dear!", Some(LATE));
        assert_eq!(s.engine.undo_len(), steps + 1);
        for (command, words) in [(CommandId::Undo, "Dear"), (CommandId::Redo, "Dear!")] {
            invoke(&mut s, command);
            lay_out_with(&mut s, &fonts);
            assert_text(&s, words, Some(LATE));
        }
        assert_eq!(s.engine.undo_len(), steps + 1);
    }
}

#[test]
fn a_text_whose_font_comes_late_is_the_text_it_would_have_been() {
    let typed_with = |fonts: &Arc<LibraryFonts>| {
        let mut s = typing_session_with(fonts);
        at_once(&mut s, TextAction::New);
        at_once(&mut s, TextAction::Font { pick: FontPick::plain(LATE), group: None });
        for words in ["Dear", "\nreader of this very long line that has to be broken more than once"] { type_at_once(&mut s, words); }
        at_once(&mut s, TextAction::Done);
        assert!(!s.typing.open());
        s
    };
    let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
    let mut late = typed_with(&fonts);
    let words = "Dear\nreader of this very long line that has to be broken more than once";
    assert_text(&late, words, None);
    lay_out_with(&mut late, &fonts);
    assert_text(&late, words, Some(LATE));
    let ready = typed_with(&fonts);
    let texts = [&late, &ready].map(|s| { let (layer, item, ..) = saved_texts(s).remove(0); s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().clone() });
    assert!(texts[0].state() == texts[1].state() && texts[0].placement == texts[1].placement, "{texts:#?}");
}

#[test]
fn typing_goes_on_while_a_font_is_on_its_way_and_the_letters_appear_without_another_key() {
    let (mut s, fonts) = before_its_font("Dear");
    let steps = s.engine.undo_len();
    type_at_once(&mut s, "!");
    invoke(&mut s, CommandId::Undo);
    assert_text(&s, "Dear", Some(LATE));
    invoke(&mut s, CommandId::Redo);
    assert_text(&s, "Dear!", None);
    compose_at_once(&mut s, TextWrite { preedit: Some("s".into()), ..TextWrite::default() });
    invoke(&mut s, CommandId::ZoomIn);
    assert_text(&s, "Dear!s", None);
    let before = s.engine.undo_len();
    lay_out_with(&mut s, &fonts);
    assert_text(&s, "Dear!s", Some(LATE));
    compose_at_once(&mut s, TextWrite::text("sir"));
    lay_out_with(&mut s, &fonts);
    assert_text(&s, "Dear!sir", Some(LATE));
    assert_eq!((typed_words(&s).as_str(), s.engine.undo_len()), ("Dear!sir", before), "letters that come late add no step");
    invoke(&mut s, CommandId::Undo);
    lay_out_with(&mut s, &fonts);
    assert_text(&s, "Dear!", Some(LATE));
    invoke(&mut s, CommandId::Redo);
    at_once(&mut s, TextAction::Done);
    lay_out_with(&mut s, &fonts);
    assert_text(&s, "Dear!sir", Some(LATE));
    assert_eq!(s.engine.undo_len(), steps + 1);
    invoke(&mut s, CommandId::Undo);
    assert_text(&s, "Dear", Some(LATE));
}

#[test]
fn words_saved_before_their_font_came_get_their_letters_after_opening() {
    let keeps: [fn(&mut UiSession<Recorder>); 2] = [|s| s.prepare_document_action().unwrap(), |s| { s.keep_typed_words(); }];
    for keep in keeps {
        let (mut s, _) = before_its_font("Dear");
        type_at_once(&mut s, "!");
        keep(&mut s);
        let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
        let mut opened = reopened_with(&s, &fonts);
        assert_text(&opened, "Dear!", None);
        lay_out_with(&mut opened, &fonts);
        assert_text(&opened, "Dear!", Some(LATE));
    }
}

type Answer = fn(bool) -> Option<layer_text::Outcome>;
struct Answering(Typesetter, Answer);
impl TextLayout for Answering {
    fn fonts(&self) -> &dyn layer_text::FontSource { self.0.fonts() }
    fn compose(&self, input: &layer_text::ComposeInput, work: &mut layer_text::Work<'_>, at_once: bool) -> layer_text::Outcome {
        (self.1)(at_once).unwrap_or_else(|| self.0.compose(input, work, at_once))
    }
}
fn typed_in(font: &FontDescriptor, fonts: &Arc<LibraryFonts>, answer: Answer) -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    s.install_text_layout(&(Arc::new(Answering(Typesetter::new(fonts.clone()), answer)) as Arc<dyn TextLayout>));
    s.new_vector_layer(unset_object(&[("Dear".into(), [40., 60.])], font), "Dear".into()).unwrap();
    let (layer, item, ..) = saved_texts(&s).remove(0);
    s.edit_text(layer, item, None).unwrap();
    type_at_once(&mut s, "!");
    s
}

#[test]
fn done_keeps_the_words_whatever_their_letters_wait_for() {
    let own = FontDescriptor::new(vec!["Adwaita Sans".into()]);
    let waits: [(_, Answer); 2] = [(own, |_| None), (library_font(LATE), |at_once| at_once.then(|| layer_text::Outcome::NeedAssets(Vec::new())))];
    for (font, answer) in waits {
        let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
        fonts.expect_fonts();
        let mut s = typed_in(&font, &fonts, answer);
        let steps = s.engine.undo_len();
        at_once(&mut s, TextAction::Done);
        assert!(!s.typing.open());
        let mut opened = reopened_with(&s, &fonts);
        for s in [&s, &opened] { assert_text(s, "Dear!", None); }
        fonts.add(ADWAITA.into(), [8; 32]).unwrap();
        fonts.all_known();
        let letters_come = |s: &mut UiSession<Recorder>, words: &str| {
            s.know_fonts(&fonts.known());
            lay_out_with(s, &fonts);
            let (.., story, result) = saved_texts(s).remove(0);
            assert_eq!((&*story.text, unset_texts(s).len(), result.playback.ink.is_empty()), (words, 0, false));
            let drawn = &result.faces[0].descriptor;
            assert!(if font.catalog.is_some() { drawn.catalog == font.catalog } else { drawn.digest == Some([8; 32]) }, "{drawn:?}");
        };
        letters_come(&mut opened, "Dear!");
        letters_come(&mut s, "Dear!");
        assert_eq!(s.engine.undo_len(), steps + 1);
        for (command, words) in [(CommandId::Undo, "Dear"), (CommandId::Redo, "Dear!")] {
            invoke(&mut s, command);
            letters_come(&mut s, words);
        }
        assert_eq!(s.engine.undo_len(), steps + 1);
    }
}

#[test]
fn words_that_cannot_be_laid_out_stay_open_with_their_message() {
    fn refused() -> layer_text::Outcome { layer_text::Outcome::Failed(layer_text::ComposeError::InvalidStory("too long")) }
    let refusals: [Answer; 2] = [|_| Some(refused()), |at_once| at_once.then(refused)];
    for refusal in refusals {
        let mut s = typed_in(&library_font(LATE), &Arc::new(LibraryFonts::new(MENU_FONT_FILE)), refusal);
        let steps = s.engine.undo_len();
        for _ in 0..2 {
            let answer = s.dispatch(UiAction::Text { action: TextAction::Done });
            assert_eq!(answer.err().as_deref(), Some("The words have no layout"));
            assert_eq!((s.typing.open(), typed_words(&s).as_str(), saved_words(&s), s.engine.undo_len()), (true, "Dear!", vec!["Dear".to_string()], steps));
        }
    }
}

#[test]
fn a_font_that_cannot_be_fetched_leaves_the_words_in_another_font() {
    let (mut s, fonts) = before_its_font("Dear");
    type_at_once(&mut s, "!");
    at_once(&mut s, TextAction::Done);
    assert_text(&s, "Dear!", None);
    let file = fonts.next_file().unwrap();
    fonts.arrived(file, None);
    s.fonts_arrived();
    lay_out_with(&mut s, &fonts);
    let (.., result) = saved_texts(&s).remove(0);
    assert!(unset_texts(&s).is_empty() && !result.playback.ink.is_empty());
    let steps = s.engine.undo_len();
    let (layer, item, ..) = saved_texts(&s).remove(0);
    s.edit_text(layer, item, None).unwrap();
    type_at_once(&mut s, "?");
    at_once(&mut s, TextAction::Done);
    assert!(unset_texts(&s).is_empty() && s.engine.undo_len() == steps + 1, "a font that is gone for good is not waited for");
}

#[test]
fn words_are_readable_when_no_font_can_be_fetched_and_an_edit_brings_the_chosen_font_later() {
    let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE).with_last_resort(ADWAITA));
    let mut s = typing_session_with(&fonts);
    at_once(&mut s, TextAction::New);
    at_once(&mut s, TextAction::Font { pick: FontPick::plain(LATE), group: None });
    type_at_once(&mut s, "Dear Ada");
    at_once(&mut s, TextAction::Done);
    while let Some(job) = s.take_text_layout() {
        s.finish_text_layout(job.run()).unwrap();
        let failed: Vec<_> = std::iter::from_fn(|| fonts.next_file().map(|file| fonts.arrived(file, None))).collect();
        if !failed.is_empty() { s.fonts_arrived(); }
    }
    for s in [&s, &reopened_with(&s, &fonts)] {
        let (.., result) = saved_texts(s).remove(0);
        assert_eq!((result.mode(), result.clusters.len(), result.playback.instances.len()), (ResultMode::Native, 8, 7));
        assert!(result.playback.instances.iter().all(|letter| letter.glyph.is_some_and(|glyph| glyph.gid != 0)), "no box");
        assert!(result.faces.iter().all(|face| *face.descriptor.families == ["Adwaita Sans".into()]));
    }
    fonts.try_again();
    let (layer, item, ..) = saved_texts(&s).remove(0);
    s.edit_text(layer, item, None).unwrap();
    type_at_once(&mut s, "!");
    lay_out_with(&mut s, &fonts);
    assert_text(&s, "Dear Ada!", Some(LATE));
}

#[test]
fn finished_blank_source_pixels_results_are_kept_until_edited() {
    use layer_core::authored::{
        text::{CoverageRef, OutlineContour, OutlineSegment, ResultInstance, TextOutline},
        vector::FillRule,
    };
    let mut s = typing_session();
    let font = library_font("noto-sans-cjk");
    let chars = CharStyle { size: Some(20.), ..CharStyle::new(0) };
    let story = Story::plain("Hello", font, chars, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();

    let mut stamped = TextResult::waiting(TextRange::new(0, 5));
    stamped.playback.stamp.composer = Arc::from("finished/1");
    let stamped_obj = TextObject::default().with_text(&story, &TextFrame::point(), &stamped, &[], TextPlace::default()).unwrap().0;
    let stamped_layer = s.new_vector_layer(stamped_obj, "Stamped".into()).unwrap();

    let mut sil_only = TextResult::waiting(TextRange::new(0, 5));
    sil_only.playback.outlines = Box::from([TextOutline {
        rule: FillRule::NonZero,
        contours: Arc::from([OutlineContour {
            start: [0.0, 0.0],
            segments: Box::from([OutlineSegment::Line([10.0, 0.0]), OutlineSegment::Line([10.0, 10.0]), OutlineSegment::Line([0.0, 10.0])]),
        }]),
    }]);
    sil_only.playback.instances = Box::from([ResultInstance { outline: 0, glyph: None, cluster: None, transform: TextPlace::default() }]);
    sil_only.playback.silhouette = Box::from([CoverageRef::Instance(0)]);
    let sil_obj = TextObject::default().with_text(&story, &TextFrame::point(), &sil_only, &[], TextPlace::default()).unwrap().0;
    let sil_layer = s.new_vector_layer(sil_obj, "Silhouette".into()).unwrap();

    assert!(unset_texts(&s).is_empty(), "neither finished blank counts as waiting");
    assert!(s.take_text_layout().is_none(), "opening does not schedule layout for finished blanks");

    let item = saved_texts(&s).into_iter().find(|t| t.0 == stamped_layer).unwrap().1;
    s.edit_text(stamped_layer, item, None).unwrap();
    text(&mut s, TextAction::Write { write: TextWrite::text("!") });
    text(&mut s, TextAction::Done);
    lay_out(&mut s);

    let after = saved_texts(&s);
    let edited = after.iter().find(|t| t.0 == stamped_layer).unwrap();
    let untouched = after.iter().find(|t| t.0 == sil_layer).unwrap();
    assert_eq!(edited.3.mode(), ResultMode::Native);
    assert_eq!(edited.3.stamp().composer.as_ref(), "capy-text/2");
    assert!(!edited.3.playback.ink.is_empty());
    assert_eq!(untouched.3.mode(), ResultMode::SourcePixels);
    assert!(untouched.3.playback.ink.is_empty() && untouched.3.playback.silhouette.len() == 1);

    let mut beta_result = (*edited.3).clone();
    beta_result.playback.stamp.composer = Arc::from("capy-text/0.1");
    let beta_obj = TextObject::default().with_text(&edited.2, &TextFrame::point(), &beta_result, &[], TextPlace::default()).unwrap().0;
    let beta_layer = s.new_vector_layer(beta_obj, "Beta".into()).unwrap();
    assert!(unset_texts(&s).is_empty(), "older composer stamp never triggers re-layout");
    assert!(s.take_text_layout().is_none());
    let beta_saved = saved_texts(&s).into_iter().find(|t| t.0 == beta_layer).unwrap();
    assert_eq!(beta_saved.3.stamp().composer.as_ref(), "capy-text/0.1");
}
