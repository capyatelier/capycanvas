use super::text_convert::CONVERSIONS;
use layer_core::authored::text::{BoxSizing, ReadingPair, ReadingSpan, Span, SpanBody, TextRange};
use std::sync::atomic::{AtomicBool, Ordering};

struct LayoutBesideCommands { typesetter: Typesetter, in_command: AtomicBool }
impl TextLayout for LayoutBesideCommands {
    fn fonts(&self) -> &dyn layer_text::FontSource { self.typesetter.fonts() }
    fn compose(&self, input: &layer_text::ComposeInput, work: &mut layer_text::Work<'_>, at_once: bool) -> layer_text::Outcome {
        assert!(!self.in_command.load(Ordering::Relaxed), "a command laid out words itself");
        self.typesetter.compose(input, work, at_once)
    }
}

fn boxed_text(words: &str, flow: TextFlow, side: TextSide) -> UiSession<Recorder> {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    text(&mut s, TextAction::Look { look: TextLook::Flow(flow) });
    drag_text(&mut s, 10, layer_engine::ToolKind::Mouse, &[[200., 200.], [300., 260.], [420., 420.]]);
    text(&mut s, TextAction::Look { look: TextLook::Size(40.) });
    text(&mut s, TextAction::Look { look: TextLook::Align(side) });
    write(&mut s, words);
    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::Move);
    s
}
fn convert(s: &mut UiSession<Recorder>, command: CommandId) {
    assert!(s.command(command).enabled, "{command:?}: {:?}", s.command(command).disabled_reason);
    let layout = Arc::new(LayoutBesideCommands { typesetter: Typesetter::new(FONTS.clone()), in_command: true.into() });
    s.install_text_layout(&(layout.clone() as Arc<dyn TextLayout>));
    invoke(s, command);
    layout.in_command.store(false, Ordering::Relaxed);
    lay_out(s);
}
type Standing = ([f64; 2], [f64; 2]);
fn stay(before: &[Standing], after: &[Standing]) -> bool {
    before.len() == after.len() && before.iter().zip(after).all(|((a, up), (b, way))| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.05 && (up[0] - way[0]).abs() < 1e-6 && (up[1] - way[1]).abs() < 1e-6)
}

#[test]
fn a_box_becomes_point_text_with_every_line_where_it_was() {
    for (flow, side) in [(TextFlow::Horizontal, TextSide::Start), (TextFlow::Horizontal, TextSide::Center), (TextFlow::Horizontal, TextSide::End), (TextFlow::Vertical, TextSide::Start), (TextFlow::Vertical, TextSide::Center)] {
        let words = if flow == TextFlow::Vertical { "東京へ行く長い道の途中で少し休む\n二人" } else { "some wide words wrap right here\nand end" };
        let mut s = boxed_text(words, flow, side);
        let (before, steps, was) = (letters(&s), s.engine.undo_len(), saved_texts(&s).remove(0).2);
        convert(&mut s, CommandId::ConvertToPointText);
        assert_eq!((frame_of(&s).kind, s.engine.undo_len()), (FrameKind::Point, steps + 1), "{flow:?} {side:?}");
        let story = saved_texts(&s).remove(0).2;
        assert_eq!(story.text.replace('\u{2028}', ""), *was.text);
        assert!(story.text.matches('\u{2028}').count() >= 2, "{:?}", story.text);
        assert!(stay(&before, &letters(&s)), "{flow:?} {side:?}: {before:?} {:?}", letters(&s));
        assert_eq!(s.text_convert_refusal(CommandId::ConvertToPointText), Err(Some(MessageId::TEXT_ALREADY_POINT_TEXT)));
        invoke(&mut s, CommandId::Undo);
        assert!(frame_of(&s).kind == FrameKind::Box && saved_texts(&s).remove(0).2 == was);
    }
}

#[test]
fn point_text_becomes_a_box_around_its_longest_line() {
    for (flow, side) in [(TextFlow::Horizontal, TextSide::Start), (TextFlow::Horizontal, TextSide::Center), (TextFlow::Horizontal, TextSide::End), (TextFlow::Vertical, TextSide::Start), (TextFlow::Vertical, TextSide::End)] {
        let mut s = typing_session();
        start_text(&mut s);
        for look in [TextLook::Size(40.), TextLook::Flow(flow), TextLook::Align(side)] { text(&mut s, TextAction::Look { look }); }
        write(&mut s, "the longest line\nshort");
        text(&mut s, TextAction::Done);
        invoke(&mut s, CommandId::Move);
        let (before, was) = (letters(&s), shaped_text(&s));
        convert(&mut s, CommandId::ConvertToTextBox);
        let frame = frame_of(&s);
        assert_eq!((frame.kind, frame.sizing), (FrameKind::Box, Some(BoxSizing::AutoBlock)));
        assert!(stay(&before, &letters(&s)), "{flow:?} {side:?}: {before:?} {:?}", letters(&s));
        assert_eq!(s.text_convert_refusal(CommandId::ConvertToTextBox), Err(Some(MessageId::TEXT_ALREADY_TEXT_BOX)));
        convert(&mut s, CommandId::ConvertToPointText);
        assert!(stay(&before, &letters(&s)) && saved_words(&s) == ["the longest line\nshort"], "and back without a break it does not need");
        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::Undo);
        assert!(shaped_text(&s) == was);
    }
}

#[test]
fn readings_and_space_above_a_paragraph_stay_through_both_conversions() {
    for flow in [TextFlow::Horizontal, TextFlow::Vertical] {
        let mut s = finished_text("東京の山\n二人", flow);
        invoke(&mut s, CommandId::Move);
        let (layer, item, ..) = saved_texts(&s).remove(0);
        let now = s.editable_text_with_transforms(layer, item).unwrap();
        let mut story = now.story.restyle_paragraphs(0, 0, |paragraph| paragraph.spacing = Some([Length::px(12.), Length::px(0.)])).unwrap();
        let reading = ReadingSpan { pairs: [ReadingPair { base_len: 6, text: "とうきょう".into() }].into(), layout: None, style: None, side: None, overhang: None };
        (story.spans, story.next_mark) = ([Span { mark: 1, range: TextRange::new(0, 6), body: SpanBody::Reading(reading) }].into(), Some(2));
        s.queue_text_edit((layer, item), story, now.frame, now.placement, super::text_layout_queue::TextEditMode::Commit, false).unwrap();
        lay_out(&mut s);
        let before = letters(&s);
        assert!(before.len() > 6 + 2, "the reading is drawn");
        for command in [CommandId::ConvertToTextBox, CommandId::ConvertToPointText] {
            convert(&mut s, command);
            assert!(stay(&before, &letters(&s)), "{flow:?} {command:?}: {before:?} {:?}", letters(&s));
        }
    }
}

#[test]
fn words_leave_a_path_straight_from_their_first_letter() {
    for command in [CommandId::ConvertToPointText, CommandId::ConvertToTextBox] {
        let (mut s, _) = path_session(vec![line_between([100., 100.], [900., 700.])]);
        invoke(&mut s, CommandId::Text);
        click_text(&mut s, 10, [180., 160.]);
        write(&mut s, "Sea");
        text(&mut s, TextAction::Done);
        invoke(&mut s, CommandId::Move);
        let (before, was) = (letters(&s), shaped_text(&s));
        convert(&mut s, command);
        assert_ne!(frame_of(&s).kind, FrameKind::Path);
        assert!(stay(&before, &letters(&s)), "{before:?} {:?}", letters(&s));
        if let Some(size) = frame_of(&s).size { assert!((size[0] - 900.).abs() < 6., "the box is as wide as the path was long: {size:?}"); }
        invoke(&mut s, CommandId::Undo);
        assert!(shaped_text(&s) == was);
    }
    let (mut s, _) = write_on_line("Sea");
    invoke(&mut s, CommandId::DistortText);
    pull_handle(&mut s, 1, [10., -20.]);
    shape(&mut s, TextShapeAction::Apply);
    assert_eq!(s.text_convert_refusal(CommandId::ConvertToTextBox), Err(Some(MessageId::TEXT_RESET_SHAPE_FIRST)));
    assert!(s.text_convert_refusal(CommandId::ConvertToPaths).is_ok());
}

#[test]
fn bent_words_without_their_font_become_paths_with_their_points_open() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    let (first, _, story, result) = saved_texts(&s).remove(0);
    let missing = Story { fonts: [FontDescriptor::new(vec!["Font Nobody Has".into()])].into(), ..(*story).clone() };
    let (object, item) = TextObject::default().with_text(&missing, &TextFrame::point(), &result, &[], TextPlace([1., 0., 0., 1., 80., 90.])).unwrap();
    s.new_vector_layer(object.bend_text(item, Some((1, false, 0.4))).unwrap(), "Sign".into()).unwrap();
    s.layer_action(LayerAction::Delete { id: occurrence_token(first) }).unwrap();
    let layer = saved_texts(&s)[0].0;
    s.layer_action(LayerAction::SelectContent { id: occurrence_token(layer) }).unwrap();
    s.select_vector_items(layer, std::collections::BTreeSet::from([item])).unwrap();
    invoke(&mut s, CommandId::Move);
    let (before, steps) = (s.engine.document().artwork.clone(), s.engine.undo_len());
    let room = |s: &UiSession<Recorder>| {
        let document = s.engine.document();
        document.scene().vector_layer(layer).unwrap().items_bounds(&document.working.vector_items.as_ref().unwrap().items).unwrap()
    };
    let was = room(&s);
    convert(&mut s, CommandId::ConvertToPaths);
    assert_eq!((s.engine.undo_len(), s.layer_interaction.tool), (steps + 1, LayerCanvasTool::EditPoints));
    let document = s.engine.document();
    assert_eq!((document.scene().vector_layer(layer).unwrap().path_count(), document.working.vector_items.as_ref().unwrap().items.len()), (8, 8), "one path for each letter, all picked");
    let is = room(&s);
    assert!(is[0] >= was[0] - 0.1 && is[1] >= was[1] - 0.1 && is[2] <= was[2] + 0.1 && is[3] <= was[3] + 0.1, "{was:?} {is:?}");
    assert!((0..4).all(|side| (was[side] - is[side]).abs() < 30.), "{was:?} {is:?}");
    invoke(&mut s, CommandId::Undo);
    assert!(s.engine.document().artwork == before);
}

#[test]
fn paths_are_made_beside_the_interface_and_land_as_one_step() {
    let mut s = finished_text("Sea house", TextFlow::Horizontal);
    invoke(&mut s, CommandId::Move);
    let (layer, item, ..) = saved_texts(&s).remove(0);
    let (before, steps) = (s.engine.document().artwork.clone(), s.engine.undo_len());
    let paths = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().path_count();
    invoke(&mut s, CommandId::ConvertToPaths);
    let job = s.take_text_layout().expect("the paths are made elsewhere");
    assert!(s.engine.document().artwork == before);
    assert!(!s.painted_for_switch(true), "the drawing is not left before its text is paths");
    invoke(&mut s, CommandId::Undo);
    assert!(s.painted_for_switch(true));
    s.finish_text_layout(job.run()).unwrap();
    assert!(s.engine.document().artwork == before && s.engine.undo_len() == steps, "Undo stops what has not landed yet");
    invoke(&mut s, CommandId::ConvertToPaths);
    let late = s.take_text_layout().unwrap();
    let document = s.engine.document();
    let bent = document.scene().vector_layer(layer).unwrap().bend_text(item, Some((1, false, 0.5))).unwrap();
    let edit = document.vector_object_edit(layer, bent).unwrap();
    s.engine.apply_edit(edit).unwrap();
    s.finish_text_layout(late.run()).unwrap();
    assert_eq!((paths(&s), saved_texts(&s).len()), (0, 1), "paths of the old shape are not put over the new one");
    lay_out(&mut s);
    assert_eq!((paths(&s), saved_texts(&s).len(), s.engine.undo_len()), (8, 0, steps + 2));
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::ConvertToPaths);
    invoke(&mut s, CommandId::Deselect);
    assert_eq!((paths(&s), s.engine.undo_len()), (8, steps + 1), "the next command waits for the paths");
}

#[test]
fn a_command_does_not_wait_for_the_paths_of_a_very_long_text() {
    let words = ".".repeat(text_convert::LETTERS_AT_ONCE + 1);
    let mut s = finished_text(&words, TextFlow::Horizontal);
    invoke(&mut s, CommandId::Move);
    let (before, steps) = (s.engine.document().artwork.clone(), s.engine.undo_len());
    invoke(&mut s, CommandId::ConvertToPaths);
    assert!(s.take_text_layout().is_some());
    invoke(&mut s, CommandId::Deselect);
    assert_eq!(notice_text(&s), Some("Convert to Paths was stopped because it was not finished yet. Choose it again and wait for the paths."));
    assert!(s.typing.to_paths.is_none() && s.engine.document().artwork == before && s.engine.undo_len() == steps);
}

#[test]
fn a_text_offers_only_the_conversions_that_change_it() {
    let mut s = finished_text("Sea", TextFlow::Horizontal);
    invoke(&mut s, CommandId::Move);
    let offered = |s: &UiSession<Recorder>| CONVERSIONS.into_iter().filter(|id| s.command(*id).enabled).collect::<Vec<_>>();
    assert_eq!(offered(&s), [CommandId::ConvertToTextBox, CommandId::ConvertToPaths]);
    assert_eq!(s.command(CommandId::ConvertToPointText).disabled_reason.as_deref(), Some("This is already point text"));
    convert(&mut s, CommandId::ConvertToTextBox);
    assert_eq!(offered(&s), [CommandId::ConvertToPointText, CommandId::ConvertToPaths]);
    invoke(&mut s, CommandId::Deselect);
    assert!(offered(&s).is_empty());
}
