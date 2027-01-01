#[derive(Clone, Copy, Debug, PartialEq)]
enum TextDragKind { BalloonCorner, BalloonTail, BalloonSlider, BalloonStretch, BoxSide, SizeSlider, CurveStart, OpenSize, OpenColor }
const TEXT_DRAGS: [TextDragKind; 9] = [TextDragKind::BalloonCorner, TextDragKind::BalloonTail, TextDragKind::BalloonSlider, TextDragKind::BalloonStretch, TextDragKind::BoxSide, TextDragKind::SizeSlider, TextDragKind::CurveStart, TextDragKind::OpenSize, TextDragKind::OpenColor];

struct TextDrag { s: Box<UiSession<Recorder>>, kind: TextDragKind, layer: OccurrenceHandle, start: [f64; 2], step: [f64; 2], before: VectorObject, clock: u64 }

fn text_drag(kind: TextDragKind) -> TextDrag {
    use super::text_balloon::BalloonHandleKind;
    fn balloon_handle(s: &UiSession<Recorder>, wanted: fn(BalloonHandleKind) -> bool) -> [f64; 2] {
        let (_, _, path, to_canvas) = s.selected_single_balloon().unwrap();
        super::text_balloon::balloon_handles(&path, 1, to_canvas).into_iter().find(|handle| wanted(handle.kind)).unwrap().canvas_point
    }
    type Prepared = (Box<UiSession<Recorder>>, [f64; 2], [f64; 2]);
    let prepare: fn() -> Prepared = match kind {
        TextDragKind::BalloonCorner => || {
            let (s, ..) = steady_balloon(BalloonShape::Oval, true);
            let start = balloon_handle(&s, |kind| matches!(kind, BalloonHandleKind::Body { corner: [1, 1], .. }));
            (Box::new(s), start, [-14., 6.])
        },
        TextDragKind::BalloonTail => || {
            let (s, ..) = steady_balloon(BalloonShape::Oval, true);
            let start = balloon_handle(&s, |kind| matches!(kind, BalloonHandleKind::TailTip { .. }));
            (Box::new(s), start, [12., 6.])
        },
        TextDragKind::BalloonSlider => || (Box::new(steady_balloon(BalloonShape::Rounded, true).0), [8., 0.], [8., 0.]),
        TextDragKind::BalloonStretch => || {
            let (mut s, layer, balloons) = balloons_on_one_layer();
            s.select_vector_items(layer, balloons.into()).unwrap();
            let unit = s.vector_frame().unwrap().unit;
            let (start, wider) = (unit.map([1., 0.5]), unit.map([1.1, 0.5]));
            (Box::new(s), start, [wider[0] - start[0], wider[1] - start[1]])
        },
        TextDragKind::BoxSide => || {
            let s = open_box_for_steady_test("wide words wrap nicely here", TextFlow::Horizontal, [180., 220.], [560., 300.], 36.);
            let [_, top, right, bottom] = overlay_frame_doc_bounds(&s).unwrap();
            (Box::new(s), [right, 0.5 * (top + bottom)], [-30., 0.])
        },
        TextDragKind::OpenSize | TextDragKind::OpenColor => || {
            let mut s = open_box_for_steady_test("wide words wrap nicely here", TextFlow::Horizontal, [180., 220.], [560., 300.], 36.);
            text(&mut s, TextAction::SelectAll);
            (Box::new(s), [40., 0.], [5., 0.])
        },
        TextDragKind::SizeSlider => || {
            let mut s = typing_session();
            start_text(&mut s);
            write(&mut s, "Dear");
            text(&mut s, TextAction::Done);
            (Box::new(s), [30., 0.], [5., 0.])
        },
        TextDragKind::CurveStart => || {
            let (s, _) = write_on_line("Sea");
            let start = grips(&s)[0];
            (Box::new(s), start, [20., 0.])
        },
    };
    let (mut s, start, step) = prepare();
    s.frame(900_000_000, 900_000_000).unwrap();
    let layer = saved_texts(&s)[0].0;
    let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    TextDrag { s, kind, layer, start, step, before, clock: 100 }
}

impl TextDrag {
    fn send(&mut self, phase: PenPhase, step: usize) {
        self.clock += 1;
        let at: [f64; 2] = std::array::from_fn(|axis| self.start[axis] + self.step[axis] * step as f64);
        let key = match self.kind {
            TextDragKind::BalloonSlider => "balloon_corner_radius",
            TextDragKind::SizeSlider => "text_size",
            TextDragKind::OpenSize | TextDragKind::OpenColor => "",
            _ => return send_open_text_pen(&mut self.s, self.clock, phase, at, 0.5),
        };
        let phase = match phase { PenPhase::Down => ContactPhase::Down, PenPhase::Up => ContactPhase::Up, PenPhase::Cancel => ContactPhase::Cancel, _ => ContactPhase::Move };
        if self.kind == TextDragKind::OpenSize {
            let _ = self.s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase, value: Some(at[0] as f32), gesture_id: 1 });
            return self.frame();
        }
        if self.kind == TextDragKind::OpenColor {
            let _ = self.s.dispatch(UiAction::ColorContact { phase });
            if matches!(phase, ContactPhase::Move) { let _ = self.s.dispatch(UiAction::SetColor { rgba: [at[0] as f32 / 100., 0.2, 0.4, 1.] }); }
            return self.frame();
        }
        let action = Box::new(EffectAction::Set { layer: occurrence_token(self.layer), key: key.into(), value: layer_core::EffectValue::Number(at[0] as f32) });
        let _ = self.s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action } });
        self.frame();
    }
    fn frame(&mut self) {
        self.clock += 1;
        self.s.frame(self.clock * 10_000_000, self.clock * 10_000_000).unwrap();
        let shown = self.s.engine.document().scene().vector_layer(self.layer);
        let backend = self.s.engine.backend();
        assert_eq!(backend.scene_preview_active, backend.edited_layer.is_some(), "{:?}: the resting layer and its moving picture come and go together", self.kind);
        if let Some(edited) = &backend.edited_layer {
            assert!(edited.owner == self.layer && shown.is_some_and(|shown| edited.layer.items_edited_in_place(shown).is_some_and(|items| items.is_empty())), "{:?}: the moving picture shows the drawing as it is", self.kind);
            assert!(self.s.text_motion.as_ref().unwrap().scene.view().vector_layer(self.layer).unwrap().same_root(&self.before), "{:?}: the tiles keep the layer from before the drag", self.kind);
        }
    }
    fn moves(&self) -> bool { self.s.engine.backend().edited_layer.is_some() }
    fn answer(&mut self, job: Option<TextLayoutJob>) {
        if let Some(job) = job { self.s.finish_text_layout(job.run()).unwrap(); }
        self.frame();
    }
    fn drag_until_it_moves(&mut self) -> Option<TextLayoutJob> {
        self.send(PenPhase::Down, 0);
        for step in 1..=3 {
            self.send(PenPhase::Move, step);
            let job = self.s.take_text_layout();
            self.answer(job);
        }
        assert!(self.moves(), "{:?}: the drag shows its moving picture", self.kind);
        let shown = self.s.engine.backend().edited_layer.clone();
        self.send(PenPhase::Move, 5);
        assert!(self.kind != TextDragKind::BoxSide || self.s.engine.backend().edited_layer == shown, "a wider box without its new lines draws nothing new");
        self.s.take_text_layout()
    }
}

#[test]
fn text_drags_move_a_picture_until_release_and_a_late_layout_still_shows() {
    for kind in TEXT_DRAGS {
        for late in [false, true] {
            let mut drag = text_drag(kind);
            let steps = drag.s.engine.undo_len();
            let job = drag.drag_until_it_moves();
            assert_eq!(job.is_some(), kind != TextDragKind::BalloonTail, "{kind:?}: the last step waits for its layout");
            let mut late_job = job;
            if !late { let job = late_job.take(); drag.answer(job); }
            assert!(drag.moves());
            drag.send(PenPhase::Up, 5);
            assert!(!drag.moves(), "{kind:?}, late {late}: the moving picture ends with the drag");
            let released = drag.s.engine.document().scene().vector_layer(drag.layer).unwrap().clone();
            assert!(!released.same_root(&drag.before), "{kind:?}, late {late}: the drawing never steps back to the picture from before the drag");
            let answered = late_job.is_some();
            drag.answer(late_job);
            lay_out(&mut drag.s);
            drag.frame();
            assert!(!drag.moves());
            let settled = drag.s.engine.document().scene().vector_layer(drag.layer).unwrap().clone();
            assert!(!answered || settled != released, "{kind:?}: the layout that came after the release shows");
            assert_eq!(drag.s.engine.undo_len(), steps + 1, "{kind:?}, late {late}: one undo step");
            invoke(&mut drag.s, CommandId::Undo);
            drag.frame();
            assert!(!drag.moves() && *drag.s.engine.document().scene().vector_layer(drag.layer).unwrap() == drag.before, "{kind:?}: Undo returns the layer from before the drag");
        }
    }
}

#[test]
fn every_way_out_of_a_text_drag_ends_its_moving_picture() {
    type Leave = fn(&mut TextDrag);
    let ways: [(&str, Leave); 10] = [
        ("Escape", |drag| { key(&mut drag.s, "Escape", true, false, false); key(&mut drag.s, "Escape", false, false, false); }),
        ("Cancel", |drag| drag.send(PenPhase::Cancel, 5)),
        ("lost focus", |drag| { drag.s.input(UiInput::Blur).unwrap(); }),
        ("another tool", |drag| { let _ = drag.s.dispatch(UiAction::Invoke { command: CommandId::Pencil }); }),
        ("Undo", |drag| { let _ = drag.s.dispatch(UiAction::Invoke { command: CommandId::Undo }); }),
        ("deleted layer", |drag| { let _ = drag.s.dispatch(UiAction::Layer { action: LayerAction::Delete { id: occurrence_token(drag.layer) } }); }),
        ("locked layer", |drag| { let _ = drag.s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: occurrence_token(drag.layer), value: true } }); }),
        ("hidden layer", |drag| { let _ = drag.s.dispatch(UiAction::Layer { action: LayerAction::Visibility { id: occurrence_token(drag.layer), value: false } }); }),
        ("another drawing", |drag| { let _ = drag.s.hold_document_switch(); }),
        ("failed layout", |drag| {
            let failing = Answering(Typesetter::new(FONTS.clone()), |_| Some(layer_text::Outcome::Failed(layer_text::ComposeError::InvalidStory("unavailable"))));
            drag.s.install_text_layout(&(Arc::new(failing) as Arc<dyn TextLayout>));
        }),
    ];
    for kind in [TextDragKind::BalloonCorner, TextDragKind::BalloonStretch, TextDragKind::BoxSide, TextDragKind::SizeSlider, TextDragKind::CurveStart, TextDragKind::OpenSize, TextDragKind::OpenColor] {
        for (way, leave) in ways {
            let mut drag = text_drag(kind);
            let late = drag.drag_until_it_moves();
            leave(&mut drag);
            drag.frame();
            match way {
                "lost focus" if matches!(kind, TextDragKind::OpenColor | TextDragKind::OpenSize) => (),
                "Cancel" | "lost focus" | "another tool" => assert!(!drag.moves(), "{kind:?}: {way} ends the moving picture at once"),
                "another drawing" => assert!(!drag.moves() || !drag.s.can_park_document(), "{kind:?}: the drawing is not put away during the drag"),
                _ => (),
            }
            drag.send(PenPhase::Up, 5);
            assert!(!drag.moves(), "{kind:?}: {way}, then release");
            drag.answer(late);
            assert!(!drag.moves(), "{kind:?}: {way}, then a late layout");
            lay_out(&mut drag.s);
            drag.frame();
            assert!(!drag.moves() && drag.s.text_motion.is_none(), "{kind:?}: {way} leaves nothing behind");
        }
    }
}

#[test]
fn typing_and_trying_fonts_use_no_moving_picture() {
    let mut s = typing_session();
    start_text(&mut s);
    for (step, letter) in "Dear".chars().enumerate() {
        s.dispatch(UiAction::Text { action: TextAction::Write { write: TextWrite::text(letter) } }).unwrap();
        let job = s.take_text_layout().unwrap();
        s.frame(step as u64 * 20_000_000 + 1_000_000_000, 0).unwrap();
        s.finish_text_layout(job.run()).unwrap();
        s.frame(step as u64 * 20_000_000 + 1_010_000_000, 0).unwrap();
        assert!(s.engine.backend().edited_layer.is_none(), "typing has no release that would end a moving picture");
    }
    text(&mut s, TextAction::Done);
    let layer = saved_texts(&s)[0].0;
    text(&mut s, TextAction::Fonts { beside: Some([400, 40, 120, 32]), layer: Some(occurrence_token(layer)) });
    font(&mut s, "kalam");
    s.frame(2_000_000_000, 2_000_000_000).unwrap();
    assert!(s.text_edits.has_pending() && s.engine.backend().edited_layer.is_none(), "a font under the pointer has no release either");
}

#[test]
fn a_text_drag_keeps_showing_changes_to_other_layers() {
    let mut drag = text_drag(TextDragKind::SizeSlider);
    drag.drag_until_it_moves();
    let below = drag.s.engine.document().scene().order().iter().copied().find(|below| *below != drag.layer).unwrap();
    let visible = |drag: &TextDrag| drag.s.text_motion.as_ref().unwrap().scene.view().occurrence(below).unwrap().visible;
    assert!(visible(&drag));
    let mut hidden = drag.s.engine.document().scene().occurrence(below).unwrap().clone();
    hidden.visible = false;
    let edit = drag.s.occurrence_change(below, hidden).unwrap();
    drag.s.engine.preview_edit(edit).unwrap();
    drag.frame();
    assert!(drag.moves() && !visible(&drag));
}
