fn ink_through(stroke: u64, through_ms: u64) -> Option<InkMark> {
    Some(InkMark {
        stroke: StrokeId(stroke),
        through_ns: through_ms * 1_000_000,
    })
}

fn ink_engine(
    preset: DefaultBrushPreset,
    feedback: bool,
) -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>) {
    let (input, mut engine) = engine("ink", 512, 64);
    engine
        .set_instant_feedback(InstantFeedbackConfig {
            enabled: feedback,
            ..Default::default()
        })
        .unwrap();
    engine.set_brush(default_brush(preset)).unwrap();
    engine.observe_ink(true);
    engine.render_frame_at(1).unwrap();
    engine.backend_mut().inks.clear();
    (input, engine)
}

fn ink_sample(sequence: u64, phase: PenPhase) -> PenEvent {
    event(sequence, phase, 20. + sequence as f32 * 6.)
}

fn ink_samples(input: &mut InputProducer<PenEvent>, sequences: impl IntoIterator<Item = u64>) {
    for sequence in sequences {
        input
            .push(ink_sample(
                sequence,
                if sequence == 1 {
                    PenPhase::Down
                } else {
                    PenPhase::Move
                },
            ))
            .unwrap();
    }
}

fn ink_frame(engine: &mut CanvasEngine<RecordingRenderer>, at_ms: u64) -> Vec<Option<InkMark>> {
    engine
        .render_frame_for(at_ms * 1_000_000, at_ms * 1_000_000 + 8_000_000)
        .unwrap();
    std::mem::take(&mut engine.backend_mut().inks)
        .into_iter()
        .map(|ink| ink.mark)
        .collect()
}

#[test]
fn held_steps_resend_their_frozen_mark_and_a_frame_without_dabs_keeps_it() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::Pencil, false);
    ink_samples(&mut input, [1, 2, 3]);
    assert_eq!(ink_frame(&mut engine, 4), [ink_through(1, 3)]);
    engine.backend_mut().held = true;
    ink_samples(&mut input, [5]);
    assert_eq!(ink_frame(&mut engine, 6), []);
    ink_samples(&mut input, [7]);
    assert_eq!(
        ink_frame(&mut engine, 8),
        [],
        "a held step submits nothing and processes no newer input"
    );
    engine.backend_mut().held = false;
    assert_eq!(
        ink_frame(&mut engine, 9),
        [ink_through(1, 5)],
        "the held step keeps the mark it was prepared with"
    );
    assert_eq!(ink_frame(&mut engine, 10), [ink_through(1, 7)]);
    let painted = engine.backend().persistent_dabs;
    assert_eq!(ink_frame(&mut engine, 11), [ink_through(1, 7)]);
    assert_eq!(
        engine.backend().persistent_dabs,
        painted,
        "the repeated frame drew no paint"
    );
}

#[test]
fn a_frame_that_processes_part_of_the_queue_marks_only_that_prefix() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::OpaqueGouache, false);
    ink_samples(&mut input, 1..=6);
    engine.paint_grant.cells = 1;
    assert_eq!(ink_frame(&mut engine, 7), [ink_through(1, 2)]);
    assert!(
        !engine.input.is_empty(),
        "later samples stay queued behind the processed prefix"
    );
}

fn ink_frames(
    engine: &mut CanvasEngine<RecordingRenderer>,
    at_ms: u64,
) -> Vec<layer_render::InkFrame> {
    engine
        .render_frame_for(at_ms * 1_000_000, at_ms * 1_000_000 + 8_000_000)
        .unwrap();
    std::mem::take(&mut engine.backend_mut().inks)
}

fn far_sample(sequence: u64, x: f32) -> PenEvent {
    PenEvent {
        surface_position: Point { x, y: 40. },
        ..ink_sample(sequence, PenPhase::Move)
    }
}

#[test]
fn split_steps_mark_every_sample_they_complete_before_the_last_step() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::OpaqueGouache, false);
    input.push(ink_sample(1, PenPhase::Down)).unwrap();
    ink_frame(&mut engine, 2);
    for (sequence, x) in [(3, 180.), (5, 340.), (7, 500.)] {
        input.push(far_sample(sequence, x)).unwrap();
    }
    let mut steps = Vec::new();
    for at in 8..40 {
        engine.paint_grant.cells = 1;
        let marks = ink_frame(&mut engine, at);
        let completes = engine.backend().packets.last().unwrap().1;
        steps.push((marks, completes));
        if completes && engine.input.is_empty() {
            break;
        }
    }
    let marks: Vec<_> = steps
        .iter()
        .flat_map(|(marks, _)| {
            marks
                .iter()
                .flatten()
                .map(|mark| mark.through_ns / 1_000_000)
        })
        .collect();
    assert!(marks.is_sorted(), "{steps:?}");
    assert!(
        steps.iter().any(|(marks, completes)| !completes
            && marks
                .iter()
                .flatten()
                .any(|mark| mark.through_ns < 7_000_000 && mark.through_ns >= 3_000_000)),
        "a step that finishes a sample's dabs marks it before the frame's last step: {steps:?}"
    );
    assert_eq!(steps.last().unwrap().0, [ink_through(1, 7)], "{steps:?}");
}

#[test]
fn a_down_without_a_dab_keeps_the_previous_stroke_mark_until_its_first_dab_is_drawn() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::OpaqueGouache, false);
    ink_samples(&mut input, [1, 2, 3]);
    input.push(ink_sample(4, PenPhase::Up)).unwrap();
    for at in [5, 60, 120] {
        ink_frame(&mut engine, at);
    }
    let stroke_one = engine.ink;
    assert_eq!(stroke_one.map(|mark| mark.stroke), Some(StrokeId(1)));
    input
        .push(PenEvent {
            timestamp_ns: 130_000_000,
            ..ink_sample(130, PenPhase::Down)
        })
        .unwrap();
    let painted = engine.backend().persistent_dabs;
    let down = ink_frames(&mut engine, 131);
    assert_eq!(
        engine.backend().persistent_dabs,
        painted,
        "the Down draws no dab"
    );
    assert_eq!(
        down,
        [layer_render::InkFrame {
            mark: stroke_one,
            ..Default::default()
        }],
        "a Down that draws nothing keeps the last drawn mark and updates nothing"
    );
    for at in (134..200).step_by(4) {
        input
            .push(PenEvent {
                timestamp_ns: at * 1_000_000,
                ..far_sample(at, 20. + (at - 130) as f32 * 6.)
            })
            .unwrap();
        let painted = engine.backend().persistent_dabs;
        let frame = ink_frames(&mut engine, at + 1);
        if frame[0].mark == stroke_one {
            assert!(
                !frame[0].canvas_update && engine.backend().persistent_dabs == painted,
                "{at}: {frame:?}"
            );
            continue;
        }
        assert!(
            engine.backend().persistent_dabs > painted && frame[0].canvas_update,
            "{at}: {frame:?}"
        );
        assert!(frame[0].mark.is_some_and(|mark| mark.stroke == StrokeId(2) && mark.through_ns <= at * 1_000_000), "{at}: {frame:?}");
        return;
    }
    panic!("the second stroke never drew");
}

#[test]
fn a_stroke_whose_late_work_finishes_after_the_next_down_carries_one_final() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::OpaqueGouache, false);
    let row = |y: f32| {
        move |sequence: u64, phase, x: f32| PenEvent {
            surface_position: Point { x, y },
            ..ink_sample(sequence, phase)
        }
    };
    let (first, second) = (row(20.), row(48.));
    let mut frames = Vec::new();
    let mut run = |engine: &mut CanvasEngine<RecordingRenderer>, from: u64| {
        for at in (from..from + 80).step_by(8) {
            frames.extend(ink_frames(engine, at));
        }
    };
    input.push(first(1, PenPhase::Down, 20.)).unwrap();
    for (sequence, x) in [(3, 180.), (5, 340.)] {
        input.push(first(sequence, PenPhase::Move, x)).unwrap();
    }
    input.push(first(6, PenPhase::Up, 340.)).unwrap();
    (
        engine.backend_mut().unrelated_submission,
        engine.backend_mut().keep_pending_on_poll,
    ) = (true, true);
    run(&mut engine, 8);
    input.push(second(100, PenPhase::Down, 20.)).unwrap();
    input.push(second(102, PenPhase::Move, 180.)).unwrap();
    run(&mut engine, 104);
    (
        engine.backend_mut().unrelated_submission,
        engine.backend_mut().keep_pending_on_poll,
    ) = (false, false);
    input.push(second(190, PenPhase::Move, 340.)).unwrap();
    run(&mut engine, 192);
    input.push(second(280, PenPhase::Up, 340.)).unwrap();
    run(&mut engine, 282);
    let finals: Vec<_> = frames
        .iter()
        .filter_map(|ink| {
            ink.final_stroke
                .map(|stroke| (stroke, ink.mark.map(|mark| mark.stroke)))
        })
        .collect();
    assert_eq!(
        finals,
        [
            (StrokeId(1), Some(StrokeId(2))),
            (StrokeId(2), Some(StrokeId(2)))
        ],
        "the first stroke's final rides on the second stroke's present, once: {frames:?}"
    );
}

#[test]
fn a_move_inside_the_spacing_and_a_cursor_redraw_keep_the_mark() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::Airbrush, false);
    input.push(ink_sample(1, PenPhase::Down)).unwrap();
    input.push(far_sample(2, 120.)).unwrap();
    let drawn = ink_frames(&mut engine, 3);
    assert!(
        drawn[0].canvas_update && drawn[0].mark.is_some(),
        "{drawn:?}"
    );
    input.push(far_sample(4, 120.5)).unwrap();
    let painted = engine.backend().persistent_dabs;
    let moved = ink_frames(&mut engine, 5);
    assert_eq!(
        engine.backend().persistent_dabs,
        painted,
        "the move stays inside the spacing"
    );
    let redraw = ink_frames(&mut engine, 6);
    let kept = layer_render::InkFrame {
        mark: drawn[0].mark,
        ..Default::default()
    };
    assert_eq!(
        (moved, redraw),
        (vec![kept], vec![kept]),
        "no paint, no new mark, no update"
    );
}

#[test]
fn predictions_corrections_and_lift_never_advance_the_mark() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::Pencil, true);
    let flagged = |sequence, flag: SampleFlags, timestamp_ms: u64| PenEvent {
        flags: SampleFlags(SampleFlags::PRIMARY.0 | flag.0),
        timestamp_ns: timestamp_ms * 1_000_000,
        ..ink_sample(sequence, PenPhase::Move)
    };
    ink_samples(&mut input, [1, 2]);
    input.push(flagged(3, SampleFlags::ESTIMATED, 3)).unwrap();
    ink_samples(&mut input, [4]);
    assert_eq!(
        ink_frame(&mut engine, 5),
        [ink_through(1, 2)],
        "a live estimate stops the previewed mark"
    );
    input.push(flagged(6, SampleFlags::PREDICTED, 30)).unwrap();
    assert_eq!(
        ink_frame(&mut engine, 7),
        [ink_through(1, 2)],
        "a predicted sample adds no real input"
    );
    assert_eq!(
        ink_frame(&mut engine, 8),
        [ink_through(1, 2)],
        "a prediction-only redraw keeps the mark"
    );
    input.push(flagged(3, SampleFlags::CORRECTION, 20)).unwrap();
    assert_eq!(
        ink_frame(&mut engine, 9),
        [ink_through(1, 4)],
        "the correction releases the estimate, never its own time"
    );
    input.push(ink_sample(10, PenPhase::Up)).unwrap();
    assert_eq!(
        ink_frame(&mut engine, 11),
        [ink_through(1, 4)],
        "lift is not a sample"
    );
    assert_eq!(ink_frame(&mut engine, 40), [ink_through(1, 4)]);
    input.push(ink_sample(41, PenPhase::Down)).unwrap();
    assert_eq!(
        ink_frame(&mut engine, 42),
        [ink_through(2, 41)],
        "the next stroke starts its own mark"
    );
}

#[derive(Debug)]
struct InkStep {
    mark: Option<InkMark>,
    update: bool,
    last: bool,
    processed: Option<InkMark>,
    wet: usize,
    shown: usize,
    painted: usize,
}

fn ink_stroke(
    engine: &mut CanvasEngine<RecordingRenderer>,
    input: &mut InputProducer<PenEvent>,
    moves: u64,
    x: impl Fn(u64) -> f32,
) -> Vec<InkStep> {
    let mut steps = Vec::new();
    let mut mark = None;
    for at_ms in (1..=moves + 1).map(|seq| seq * 4).chain([120, 240, 480]) {
        let seq = at_ms / 4;
        if seq <= moves + 1 {
            let phase = match seq {
                1 => PenPhase::Down,
                _ if seq == moves + 1 => PenPhase::Up,
                _ => PenPhase::Move,
            };
            input
                .push(PenEvent {
                    timestamp_ns: at_ms * 1_000_000,
                    ..event(seq, phase, x(seq))
                })
                .unwrap();
        }
        let painted = engine.backend().persistent_dabs;
        engine
            .render_frame_for(at_ms * 1_000_000 + 1, at_ms * 1_000_000 + 8_000_000)
            .unwrap();
        let inks = std::mem::take(&mut engine.backend_mut().inks);
        mark = inks.last().map_or(mark, |ink| ink.mark);
        let processed = engine
            .active_stroke
            .as_ref()
            .zip(engine.finalized_real_points.checked_sub(1))
            .and_then(|(active, last)| {
                Some(InkMark {
                    stroke: active.id,
                    through_ns: engine.builder.sample_ns_through(last)?,
                })
            });
        steps.push(InkStep {
            mark,
            update: inks.iter().any(|ink| ink.canvas_update),
            last: inks.iter().any(|ink| ink.final_stroke == Some(StrokeId(1))),
            processed,
            wet: engine
                .active_stroke
                .as_ref()
                .map_or(0, |active| active.wet.pending.len()),
            shown: engine.backend().preview.len(),
            painted: engine.backend().persistent_dabs - painted,
        });
    }
    steps
}

fn assert_mark_follows_paint(class: &str, steps: &[InkStep], last_move_ms: u64) {
    let (contact, lifted) = steps.split_at(steps.len() - 4);
    let mut previous = None;
    for (frame, step) in steps.iter().enumerate() {
        let advanced = step.mark != previous;
        if step.painted == 0 && step.shown == 0 {
            assert!(
                !advanced && !step.update,
                "{class} frame {frame}: a frame without paint keeps the mark: {step:?}"
            );
        }
        assert_eq!(
            step.update,
            step.painted > 0 || step.shown > 0 && advanced,
            "{class} frame {frame}: {step:?}"
        );
        if frame < contact.len() {
            assert!(
                step.mark.is_none_or(|mark| step
                    .processed
                    .is_some_and(|processed| mark.through_ns <= processed.through_ns)),
                "{class} frame {frame}: the mark never passes the processed input: {step:?}"
            );
        }
        previous = step.mark;
    }
    let finals: Vec<usize> = steps
        .iter()
        .enumerate()
        .filter(|(_, step)| step.last)
        .map(|(frame, _)| frame)
        .collect();
    assert!(
        finals.len() == 1 && finals[0] >= contact.len(),
        "{class}: one lifted frame carries the final paint: {finals:?} {lifted:?}"
    );
    let last = steps[finals[0]].mark;
    assert!(
        lifted[finals[0] - contact.len()..]
            .iter()
            .all(|step| step.mark == last),
        "{class}: {lifted:?}"
    );
    assert!(
        last.is_some_and(|mark| mark.stroke == StrokeId(1)
            && mark.through_ns + 16_000_000 >= last_move_ms * 1_000_000),
        "{class}: the final mark ends near the last move at {last_move_ms} ms: {lifted:?}"
    );
    assert!(
        lifted.iter().map(|step| step.painted).sum::<usize>() > 0,
        "{class}: the stroke commits its paint after the lift"
    );
}

#[test]
fn every_engine_class_marks_a_sample_on_the_frame_that_submits_or_shows_its_paint() {
    for (class, preset) in [
        ("contact ink", DefaultBrushPreset::GPen),
        ("contact dry", DefaultBrushPreset::Pencil),
        ("dry stamp", DefaultBrushPreset::Airbrush),
        ("wet stamp", DefaultBrushPreset::BristleDab),
        ("smudge", DefaultBrushPreset::Smudge),
        ("watercolor", DefaultBrushPreset::WetWatercolor),
        ("wet reservoir", DefaultBrushPreset::WetBlender),
        ("liquify", DefaultBrushPreset::LiquifyPush),
    ] {
        let (mut input, mut engine) = ink_engine(preset, false);
        let steps = ink_stroke(&mut engine, &mut input, 23, |seq| 20. + seq as f32 * 6.);
        assert_mark_follows_paint(class, &steps, 92);
        if matches!(
            preset,
            DefaultBrushPreset::Smudge | DefaultBrushPreset::LiquifyPush
        ) {
            assert!(
                steps
                    .iter()
                    .any(|step| step.painted == 0 && step.shown > 0 && step.update),
                "{class}: chunked dabs are marked while only the preview shows them"
            );
        }
    }
}

#[test]
fn a_wet_remainder_withholds_only_the_samples_it_has_not_dispatched() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::BristleDab, false);
    let mut brush = default_brush(DefaultBrushPreset::BristleDab);
    brush.spacing = 0.02;
    engine.set_brush(brush).unwrap();
    let steps = ink_stroke(&mut engine, &mut input, 23, |seq| 20. + seq as f32 * 6.);
    assert_mark_follows_paint("wet stamp microbatch", &steps, 92);
    let mut previous = None;
    let advanced_with_remainder = steps.iter().filter(|step| {
        let advanced = step.wet > 0 && step.mark != previous;
        previous = step.mark;
        advanced
    });
    assert!(
        advanced_with_remainder.count() > 1,
        "dispatched samples are marked while later exchanges stay pending: {steps:?}"
    );
}

#[test]
fn a_clone_stroke_marks_each_sample_it_copies() {
    let (mut input, mut engine) = engine_with(
        RecordingRenderer::default(),
        retouch_document(),
        view(64, 64),
        TRANSFORM,
    );
    engine
        .apply_edit(references(engine.document(), [photo_handle()].into()))
        .unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig {
            enabled: false,
            ..Default::default()
        })
        .unwrap();
    engine
        .set_brush(default_brush(DefaultBrushPreset::CloneStamp))
        .unwrap();
    engine.observe_ink(true);
    engine.set_retouch(Some(RetouchSource::References));
    engine.set_clone_source(CloneSource {
        point: Some(Point { x: 40., y: 30. }),
        ..CloneSource::default()
    });
    engine.render_frame_at(1).unwrap();
    engine.backend_mut().inks.clear();
    let steps = ink_stroke(&mut engine, &mut input, 23, |seq| 4. + seq as f32 * 1.5);
    assert_mark_follows_paint("retouch", &steps, 92);
}

#[test]
fn each_engine_frame_records_how_long_it_took() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::GPen, false);
    ink_samples(&mut input, [1, 2, 3]);
    ink_frame(&mut engine, 4);
    let painted = engine.metrics().frame_ms;
    ink_frame(&mut engine, 8);
    assert!(
        painted > 0. && engine.metrics().frame_ms > 0.,
        "{painted} then {}",
        engine.metrics().frame_ms
    );
}

#[test]
fn an_unobserved_engine_keeps_no_pen_sample_times_and_marks_nothing() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::GPen, false);
    engine.observe_ink(false);
    ink_samples(&mut input, [1, 2, 3]);
    let frames = ink_frames(&mut engine, 4);
    assert!(engine.backend().persistent_dabs > 0);
    assert!(
        !engine.builder.records_sample_times(),
        "the shipped engine stores no per-sample times"
    );
    assert_eq!(frames, [layer_render::InkFrame::default()]);
}

fn finals(frames: &[layer_render::InkFrame]) -> Vec<StrokeId> {
    frames.iter().filter_map(|ink| ink.final_stroke).collect()
}

#[test]
fn a_stroke_detached_and_reattached_mid_contact_drops_its_pending_evidence_and_still_settles() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::Pencil, false);
    ink_samples(&mut input, [1, 2, 3]);
    ink_frame(&mut engine, 4);
    engine.backend_mut().held = true;
    ink_samples(&mut input, [5]);
    ink_frame(&mut engine, 6);
    assert!(
        engine.ink_ledger.holds(0, StrokeId(1)),
        "the held frame leaves the sample's paint pending"
    );
    engine.observe_ink(false);
    assert!(
        !engine.ink_ledger.holds(0, StrokeId(1)) && engine.preview_ink.is_none(),
        "a detached engine keeps no evidence it can no longer credit"
    );
    engine.backend_mut().held = false;
    ink_frame(&mut engine, 8);
    engine.observe_ink(true);
    input
        .push(PenEvent {
            surface_position: ink_sample(5, PenPhase::Move).surface_position,
            ..ink_sample(9, PenPhase::Up)
        })
        .unwrap();
    let frames: Vec<_> = [10, 20, 40]
        .into_iter()
        .flat_map(|at| ink_frames(&mut engine, at))
        .collect();
    assert_eq!(
        finals(&frames),
        [StrokeId(1)],
        "evidence from before the detach never holds the final back: {frames:?}"
    );
}

#[test]
fn a_withdrawn_stroke_never_settles_while_the_next_stroke_paints() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::OpaqueGouache, false);
    let mut frames = Vec::new();
    ink_samples(&mut input, [1, 2, 3]);
    input.push(ink_sample(4, PenPhase::Up)).unwrap();
    (
        engine.backend_mut().unrelated_submission,
        engine.backend_mut().keep_pending_on_poll,
    ) = (true, true);
    frames.extend(ink_frames(&mut engine, 5));
    input
        .push(PenEvent {
            surface_position: Point { x: 20., y: 48. },
            ..ink_sample(10, PenPhase::Down)
        })
        .unwrap();
    frames.extend(ink_frames(&mut engine, 11));
    engine.withdraw_operation(StrokeId(1));
    (
        engine.backend_mut().unrelated_submission,
        engine.backend_mut().keep_pending_on_poll,
    ) = (false, false);
    for (sequence, x) in [(12, 180.), (14, 340.)] {
        input
            .push(PenEvent {
                surface_position: Point { x, y: 48. },
                ..ink_sample(sequence, PenPhase::Move)
            })
            .unwrap();
        frames.extend(ink_frames(&mut engine, sequence + 1));
    }
    input
        .push(PenEvent {
            surface_position: Point { x: 340., y: 48. },
            ..ink_sample(16, PenPhase::Up)
        })
        .unwrap();
    for at in [17, 40, 80] {
        frames.extend(ink_frames(&mut engine, at));
    }
    assert_eq!(
        finals(&frames),
        [StrokeId(2)],
        "only the stroke that kept its paint settles: {frames:?}"
    );
}

#[test]
fn a_held_taper_keeps_each_prefix_it_releases_pending_until_it_is_submitted() {
    let taper = layer_core::BrushTaper {
        mode: layer_core::TaperMode::Fixed,
        fixed_widths: [2., 3.],
        ..Default::default()
    };
    let (mut input, mut engine) = tapered_engine(taper, false);
    engine.observe_ink(true);
    let events = circle(240);
    let released = |engine: &CanvasEngine<RecordingRenderer>| {
        engine
            .active_stroke
            .as_ref()
            .and_then(|active| active.taper.as_ref())
            .map_or(0, |taper| taper.released())
    };
    let mut prefixes = 0;
    for samples in events[..events.len() - 1].chunks(4) {
        samples
            .iter()
            .for_each(|sample| input.push(*sample).unwrap());
        let before = released(&engine);
        let at_ns = samples.last().unwrap().timestamp_ns;
        engine.backend_mut().held = true;
        engine.render_frame_at(at_ns).unwrap();
        if released(&engine) > before {
            assert!(
                engine.ink_ledger.holds(0, StrokeId(1)),
                "the released prefix waits for the frame that submits it"
            );
            prefixes += 1;
        }
        engine.backend_mut().held = false;
        engine.render_frame_at(at_ns + 1).unwrap();
        assert!(!engine.ink_ledger.holds(0, StrokeId(1)));
    }
    assert!(prefixes >= 2, "{prefixes} released prefixes");
}

#[test]
fn a_sealed_tail_reports_only_samples_no_dab_ever_covers() {
    let target = SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(0));
    let at = |ms| ink_through(1, ms).unwrap();
    let mut tail = crate::ink_ledger::InkLedger::default();
    tail.paint_through(target, 3, at(2));
    tail.paint_through(target, 3, at(4));
    assert_eq!(
        tail.seal(StrokeId(1)),
        Some((2_000_000, at(4))),
        "the last move waited for a dab that never came after the paint through 2 ms"
    );
    let mut covered = crate::ink_ledger::InkLedger::default();
    for (dabs, ms) in [(3, 2), (3, 4), (4, 4), (4, 4)] {
        covered.paint_through(target, dabs, at(ms));
    }
    assert_eq!(
        covered.seal(StrokeId(1)),
        None,
        "the lift's dab covers the last move"
    );
}

#[test]
fn an_unpainted_tail_starts_at_the_first_sample_after_the_paint() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::Airbrush, false);
    input.push(ink_sample(1, PenPhase::Down)).unwrap();
    input.push(far_sample(2, 120.)).unwrap();
    input.push(far_sample(4, 120.5)).unwrap();
    ink_frames(&mut engine, 5);
    let ms = |ms: u64| ms * 1_000_000;
    assert_eq!(
        [ms(1), ms(2), ms(3), ms(4)].map(|painted| engine.first_sample_after(painted)),
        [Some(ms(2)), Some(ms(4)), Some(ms(4)), None]
    );
}

#[test]
fn a_lift_whose_dab_covers_the_last_move_reports_no_unpainted_tail() {
    let (mut input, mut engine) = ink_engine(DefaultBrushPreset::Airbrush, false);
    input.push(ink_sample(1, PenPhase::Down)).unwrap();
    input.push(far_sample(2, 120.)).unwrap();
    let mut frames = ink_frames(&mut engine, 3);
    input.push(far_sample(4, 120.5)).unwrap();
    input
        .push(PenEvent {
            surface_position: far_sample(5, 120.5).surface_position,
            ..ink_sample(5, PenPhase::Up)
        })
        .unwrap();
    for at in [6, 20, 40] {
        frames.extend(ink_frames(&mut engine, at));
    }
    let shown = frames
        .iter()
        .filter_map(|ink| ink.mark)
        .max_by_key(|mark| mark.through_ns);
    assert_eq!(
        (shown, finals(&frames)),
        (ink_through(1, 4), vec![StrokeId(1)])
    );
    assert_eq!(engine.take_unpainted_ink(), None, "{frames:?}");
}
