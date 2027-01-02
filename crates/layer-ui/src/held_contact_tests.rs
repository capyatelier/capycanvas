use super::*;
use super::super::test_support::*;
use layer_engine::SampleFlags;
use std::sync::Arc;

fn held_session() -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    s.renderer_mut().painting_unready = true;
    s
}

fn settle(s: &mut UiSession<Recorder>) {
    for frame in 2..40 {
        s.frame(frame * 10_000_000, frame * 10_000_000).unwrap();
    }
}

fn predicted(s: &UiSession<Recorder>, sequence: u64) -> PenEvent {
    PenEvent { flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::PREDICTED.0), ..event(s, sequence, PenPhase::Move, 0.5) }
}

#[test]
fn invalid_pen_samples_preserve_valid_siblings_and_finish_invalid_release() {
    for field in 0..7 {
        for (terminal,held) in [(false,false),(true,false),(false,true),(true,true)] {
            let mut s=if held {held_session()} else {session(Platform::Gtk)};
            s.frame(1,1).unwrap();
            let checkpoint=s.engine.checkpoint();
            s.pen(event(&s,1,PenPhase::Down,0.5));
            let mut bad=event(&s,2,if terminal {PenPhase::Up} else {PenPhase::Move},0.5);
            match field {
                0=>bad.surface_position.x=f32::NAN,1=>bad.surface_position.y=f32::INFINITY,
                2=>bad.pressure=f32::NAN,3=>bad.tilt_radians[0]=f32::NAN,
                4=>bad.tilt_radians[1]=f32::INFINITY,5=>bad.twist_radians=f32::NAN,
                _=>bad.distance=f32::NAN,
            }
            s.pen(bad);
            if !terminal {s.pen(event(&s,3,PenPhase::Up,0.5));}
            s.renderer_mut().painting_unready=false;
            settle(&mut s);
            assert!(!s.pen_contact && !s.engine.has_active_stroke() && !s.holding_input(),"field={field} terminal={terminal}");
            assert_ne!(s.engine.checkpoint(),checkpoint);
            assert_eq!(s.engine.metrics().committed_strokes,1);
            for (sequence,phase) in [(4,PenPhase::Down),(5,PenPhase::Move),(6,PenPhase::Up)] {s.pen(event(&s,sequence,phase,0.5));}
            settle(&mut s);
            assert_eq!(s.engine.metrics().committed_strokes,2);
            assert!(s.engine.can_undo());
            s.engine.undo().unwrap();
            assert!(s.engine.can_redo());
            s.engine.redo().unwrap();
            assert!(s.engine.capture_artwork(0).is_ok());
        }
    }
}

#[test]
fn a_completed_contact_waits_for_painting_before_the_edits_that_follow_it() {
    let mut s = held_session();
    let committed = s.engine.metrics().committed_strokes;
    let diameter = s.state.brush.diameter;
    for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] {
        s.pen(event(&s, sequence, phase, 0.5));
    }
    s.pen(predicted(&s, 4));
    assert!(s.holding_input());
    assert_eq!(s.deferred_edits.len(), 3, "predictions of a held contact are dropped");
    s.dispatch(UiAction::SetBrushSize { value: diameter * 4. }).unwrap();
    assert_eq!(s.state.brush.diameter, diameter, "a later brush change waits behind the held contact");
    assert!(!s.command(CommandId::SaveDocument).enabled);
    assert!(!s.can_park_document());
    settle(&mut s);
    assert!(s.holding_input(), "the contact waits while painting is not ready");
    assert_eq!(s.engine.metrics().committed_strokes, committed);
    s.renderer_mut().painting_unready = false;
    settle(&mut s);
    assert!(!s.holding_input() && s.deferred_edits.is_empty());
    assert_eq!(s.engine.metrics().committed_strokes, committed + 1);
    assert_eq!(s.state.brush.diameter, diameter * 4.);
    let radius = s.renderer_mut().recorded_dabs.iter().map(|dab| dab.radii[0]).fold(0., f32::max);
    assert!(radius > 0. && radius <= diameter * 0.5 + 0.01, "the stroke used the brush of its contact: {radius}");
}

#[test]
fn the_view_moves_while_a_finished_contact_waits_for_painting() {
    let drag = |s: &mut UiSession<Recorder>, button| {
        for (phase, position) in [(ContactPhase::Down, [300., 300.]), (ContactPhase::Move, [360., 340.]), (ContactPhase::Up, [360., 340.])] {
            assert!(!s.input(pointer_input(71, phase, PointerKind::Mouse, button, position, 0)).unwrap().paint);
        }
    };
    let space = |s: &mut UiSession<Recorder>, pressed| s.input(UiInput::Key { latin: None, key: " ".into(), pressed, repeat: false,
        modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    type ViewMove<'a> = (&'a str, &'a dyn Fn(&mut UiSession<Recorder>));
    let moves: [ViewMove; 5] = [
        ("Space drag", &|s| { space(s, true); drag(s, PointerButton::Primary); space(s, false); }),
        ("middle button", &|s| drag(s, PointerButton::Pan)),
        ("wheel zoom", &|s| { s.scroll([300., 300.], [0., -40.], 1., true, false).unwrap(); }),
        ("trackpad pan", &|s| { s.scroll([300., 300.], [20., 40.], 1., false, false).unwrap(); }),
        ("two fingers", &|s| {
            for (phase, y) in [(PenPhase::Down, 300.), (PenPhase::Move, 380.), (PenPhase::Up, 380.)] {
                for id in [81, 82] { s.touch(id, phase, [id as f32 * 5., y]); }
            }
        }),
    ];
    let (mut still, mut painted) = (Vec::new(), None);
    for (name, move_view) in moves {
        let mut s = held_session();
        for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] { s.pen(event(&s, sequence, phase, 0.5)); }
        assert!(s.holding_input());
        let before = s.state.camera.clone();
        move_view(&mut s);
        if s.state.camera.translation == before.translation && s.state.camera.zoom == before.zoom { still.push(name); }
        s.renderer_mut().painting_unready = false;
        settle(&mut s);
        assert_eq!(s.engine.metrics().committed_strokes, 1, "{name}");
        let centers: Vec<_> = s.renderer_mut().recorded_dabs.iter().map(|dab| [dab.center.x, dab.center.y]).collect();
        assert!(!centers.is_empty());
        assert_eq!(painted.get_or_insert_with(|| centers.clone()), &centers, "{name} moved the waiting stroke");
    }
    assert!(still.is_empty(), "the view stands still for {still:?}");
}

#[test]
fn a_held_contact_asks_for_no_frame_until_painting_is_ready() {
    let mut s = held_session();
    for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] {
        s.pen(event(&s, sequence, phase, 0.5));
    }
    settle(&mut s);
    assert!(s.holding_input());
    assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait, "a contact waiting for painting asks for no frame");
    s.renderer_mut().painting_unready = false;
    assert_ne!(s.frame_demand(), layer_render::FrameDemand::Wait, "painting becoming ready resumes the held contact");
    settle(&mut s);
    assert!(!s.holding_input() && s.deferred_edits.is_empty());
    assert_eq!(s.frame_demand(), layer_render::FrameDemand::Wait, "the painted stroke leaves no deadline");
}

#[test]
fn a_contact_waiting_eight_seconds_after_undo_keeps_every_sample() {
    let mut s=session(Platform::Gtk);
    s.frame(1,1).unwrap();
    s.engine.set_instant_feedback(layer_engine::InstantFeedbackConfig {enabled:false,..Default::default()}).unwrap();
    for (sequence,phase) in [(1,PenPhase::Down),(2,PenPhase::Move),(3,PenPhase::Up)] {s.pen(event(&s,sequence,phase,0.5));}
    settle(&mut s);
    assert_eq!(s.engine.metrics().committed_strokes,1);
    s.dispatch(UiAction::Invoke {command:CommandId::Undo}).unwrap();
    settle(&mut s);
    let before=s.engine.metrics();
    let original=s.renderer_mut().recorded_dabs.len();
    s.renderer_mut().painting_unready=true;
    for (sequence,phase) in [(4,PenPhase::Down),(5,PenPhase::Move)] {s.pen(event(&s,sequence,phase,0.5));}
    let start=std::time::Instant::now();
    while start.elapsed()<std::time::Duration::from_secs(8) {
        let now=1_000_000_000+start.elapsed().as_nanos() as u64;
        s.frame(now,now).unwrap();
        assert!(s.holding_input(),"an unresolved selected destination must retain the whole contact");
        assert_eq!(s.engine.metrics().input_events,before.input_events);
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    s.pen(event(&s,6,PenPhase::Up,0.5));
    s.renderer_mut().painting_unready=false;
    settle(&mut s);
    assert!(!s.holding_input());
    assert_eq!(s.engine.metrics().input_events-before.input_events,3);
    assert_eq!(s.engine.metrics().committed_strokes-before.committed_strokes,1);
    let actual=s.renderer_mut().recorded_dabs[original..].to_vec();
    let mut replay=session(Platform::Gtk);
    replay.frame(1,1).unwrap();
    replay.engine.set_instant_feedback(layer_engine::InstantFeedbackConfig {enabled:false,..Default::default()}).unwrap();
    assert_eq!(replay.engine.allocate_stroke_id(),layer_core::StrokeId(1));
    for (sequence,phase) in [(4,PenPhase::Down),(5,PenPhase::Move),(6,PenPhase::Up)] {replay.pen(event(&replay,sequence,phase,0.5));}
    settle(&mut replay);
    assert!(!actual.is_empty());
    assert_eq!(actual,replay.renderer_mut().recorded_dabs,"every retained sample must produce the same stroke as immediate replay");
}

#[test]
fn a_held_contact_and_the_tool_chosen_after_it_keep_their_order() {
    let mut s = held_session();
    let committed = s.engine.metrics().committed_strokes;
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.pen(event(&s, 2, PenPhase::Move, 0.5));
    invoke(&mut s, CommandId::Eraser);
    assert_ne!(s.state.brush.tool, Tool::Eraser, "the tool change waits behind the held stroke");
    s.pen(event(&s, 3, PenPhase::Up, 0.5));
    s.renderer_mut().painting_unready = false;
    settle(&mut s);
    assert_eq!(s.engine.metrics().committed_strokes, committed + 1);
    assert_eq!(s.renderer_mut().last_style.as_ref().unwrap().mode, layer_render::DabMode::Paint);
    assert_eq!(s.state.brush.tool, Tool::Eraser);
}

#[test]
fn queued_color_selection_rejects_an_older_hdr_contact_and_its_rollback() {
    use layer_core::color::SampleDepth;
    let mut document = Document::new(layer_core::PortableId::random(), 1000, 1000, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F32;
    let mut s = UiSession::new(Recorder { color: document.composition().color, ..Default::default() }, document, [1000, 1000], Platform::Gtk).unwrap();
    for (slot, rgba, stops) in [(ColorSlot::Background, [0.6, 0.3, 0.1, 1.], -1.), (ColorSlot::Foreground, [0.2, 0.4, 0.6, 1.], 1.)] {
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot } }).unwrap();
        s.dispatch(UiAction::SetColor { rgba }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::HdrIntensity { stops } }).unwrap();
    }
    let paint = |colors: &ColorState, slot| {
        let mut colors = colors.clone();
        colors.apply(ColorAction::Select { slot }).unwrap();
        (colors.definition(), colors.hdr_intensity())
    };
    let before = [paint(&s.state.colors, ColorSlot::Foreground), paint(&s.state.colors, ColorSlot::Background)];
    let context = s.color_edit_context();
    s.frame(1, 1).unwrap();
    s.renderer_mut().painting_unready = true;
    for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] {
        s.pen(event(&s, sequence, phase, 0.5));
    }
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    for stops in [3., before[0].1] {
        s.dispatch(UiAction::ColorEdit { context, action: ColorAction::HdrIntensity { stops } }).unwrap();
    }
    assert!(s.holding_input());
    assert_eq!(s.state.colors.slot, ColorSlot::Foreground);
    s.renderer_mut().painting_unready = false;
    settle(&mut s);
    assert!(!s.holding_input() && s.deferred_edits.is_empty());
    assert_eq!(s.state.colors.slot, ColorSlot::Background);
    assert_eq!([paint(&s.state.colors, ColorSlot::Foreground), paint(&s.state.colors, ColorSlot::Background)], before);
}

#[test]
fn queued_transparent_selection_rejects_an_older_hdr_contact_and_its_rollback() {
    use layer_core::color::SampleDepth;
    let mut document = Document::new(layer_core::PortableId::random(), 1000, 1000, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F32;
    let mut s = UiSession::new(Recorder { color: document.composition().color, ..Default::default() }, document, [1000, 1000], Platform::Gtk).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::HdrIntensity { stops: 1. } }).unwrap();
    let context = s.color_edit_context();
    let mut expected = s.state.colors.clone();
    expected.apply(ColorAction::Select { slot: ColorSlot::Transparent }).unwrap();
    s.frame(1, 1).unwrap();
    s.renderer_mut().painting_unready = true;
    for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] {
        s.pen(event(&s, sequence, phase, 0.5));
    }
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
    for stops in [3., 1.] {
        s.dispatch(UiAction::ColorEdit { context, action: ColorAction::HdrIntensity { stops } }).unwrap();
    }
    assert!(s.holding_input());
    assert_eq!(s.state.colors.slot, ColorSlot::Foreground);
    s.renderer_mut().painting_unready = false;
    settle(&mut s);
    assert!(!s.holding_input() && s.deferred_edits.is_empty());
    assert_eq!(s.state.colors.slot, ColorSlot::Transparent);
    assert_eq!(s.state.colors, expected);
}

#[test]
fn interrupted_held_ink_commits_while_oversized_contacts_are_discarded() {
    let mut s = held_session();
    let committed = s.engine.metrics().committed_strokes;
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.pen(event(&s, 2, PenPhase::Cancel, 0.5));
    assert!(s.holding_input(), "the interrupted prefix waits for painting");
    s.renderer_mut().painting_unready=false;
    settle(&mut s);
    assert_eq!(s.engine.metrics().committed_strokes,committed+1);
    let committed=s.engine.metrics().committed_strokes;
    s.renderer_mut().painting_unready=true;

    s.pen(fixed_event(&s, 6, PenPhase::Down));
    for sequence in 7..8 + HELD_SAMPLES as u64 {
        s.pen(fixed_event(&s, sequence, PenPhase::Move));
    }
    assert!(s.holding_input() && s.deferred_edits.len() == HELD_SAMPLES);
    assert!(s.discarded_contacts.contains(&1));
    s.pen(fixed_event(&s, 9 + HELD_SAMPLES as u64, PenPhase::Up));
    assert!(s.discarded_contacts.is_empty());
    s.renderer_mut().painting_unready = false;
    settle(&mut s);
    assert!(!s.holding_input());
    assert_eq!(s.engine.metrics().committed_strokes, committed + 1);
    s.pen(fixed_event(&s, 10 + HELD_SAMPLES as u64, PenPhase::Down));
    s.pen(fixed_event(&s, 11 + HELD_SAMPLES as u64, PenPhase::Up));
    settle(&mut s);
    assert_eq!(s.engine.metrics().committed_strokes, committed + 2, "the device paints again after its capped contact ends");
}

#[test]
fn completed_contacts_keep_the_held_queue_bounded() {
    let mut s = held_session();
    let committed = s.engine.metrics().committed_strokes;
    let mut seq = 0u64;
    for _ in 0..HELD_QUEUE_LIMIT / 64 {
        s.pen(fixed_event(&s, seq, PenPhase::Down));
        seq += 1;
        for _ in 0..62 {
            s.pen(fixed_event(&s, seq, PenPhase::Move));
            seq += 1;
        }
        s.pen(fixed_event(&s, seq, PenPhase::Up));
        seq += 1;
    }
    s.pen(fixed_event(&s, seq, PenPhase::Down));
    s.pen(fixed_event(&s, seq + 1, PenPhase::Up));
    assert_eq!(s.deferred_edits.len(), HELD_QUEUE_LIMIT);
    assert!(matches!(&s.deferred_edits.front().unwrap().input, EditInput::Pen { event, .. } if event.sequence == 0));
    assert!(s.discarded_contacts.is_empty());
    assert_eq!(s.notice_message(), Some(MessageId::COMMANDS_WAIT_FOR_CURRENT_EDIT));
    assert_eq!(
        notice_text(&s),
        Some(s.localization().text(MessageId::COMMANDS_WAIT_FOR_CURRENT_EDIT).as_ref()),
    );
    assert_eq!(s.engine.metrics().committed_strokes, committed);
}

#[test]
fn suspension_retires_held_input_with_its_queue() {
    let mut s = held_session();
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.pen(event(&s, 2, PenPhase::Up, 0.5));
    assert!(s.require_raster_snapshot().is_err());
    s.suspend_renderer().unwrap();
    assert!(!s.holding_input());
    assert!(s.require_raster_snapshot().is_ok());
}

fn paper_source() -> layer_core::color::source::SourceImage {
    use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
    let interpretation = SourceInterpretation { channels: SourceChannels::Gray, depth: layer_core::color::SampleDepth::U8,
        profile: Default::default(), profile_assumed: false };
    let mut builder = SourceBuilder::new([4, 4], interpretation, 1 << 20).unwrap();
    for row in 0..4u8 { builder.push_row(&[row * 40; 4]).unwrap(); }
    let mut source = builder.finish().unwrap();
    source.resolution = Some(layer_core::ImageResolution::ppi(300));
    source
}

#[test]
fn a_paper_that_loads_during_a_stroke_applies_after_it() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let paper = crate::occurrence_token(s.engine.document().bottom_paper().unwrap());
    let id = "01".repeat(32);
    s.papers.pending = Some(crate::paper_library::PendingPaper { id: id.clone(), layer: paper, epoch: s.state.document_file.epoch, trial_serial: None, image: None });
    assert!(s.frame_demand() == layer_render::FrameDemand::Wait, "Waiting for the Paper image does not poll frames");
    assert!(s.painted_for_switch(true), "a paper that could not be read holds nothing back");
    let load = s.request(HostRequestKind::Paper { request: crate::paper_library::PaperRequest::Load { id: id.clone() } });
    assert!(load.is_ok() && !s.painted_for_switch(true), "the drawing is not left before its chosen paper");
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.frame(2, 2).unwrap();
    s.paper_loaded(&id, paper_source(), None).unwrap();
    assert!(s.papers.pending.is_some(), "the chosen paper waits for the stroke");
    assert!(s.paper_image(paper).is_none());
    s.pen(event(&s, 2, PenPhase::Up, 0.5));
    let mut wake = true;
    let mut frame = 2;
    while s.papers.pending.is_some() && (wake || s.frame_demand() != layer_render::FrameDemand::Wait) {
        assert!(frame < 40, "Paper completion must settle within the existing frame budget");
        wake = s.frame(frame * 10_000_000, frame * 10_000_000).unwrap().canvas_wake;
        frame += 1;
    }
    assert!(s.papers.pending.is_none());
    assert!(s.paper_image(paper).is_some(), "the chosen paper applies once the stroke ends");
    let expired = frame * 10_000_000 + 1_300_000_000;
    s.frame(expired, expired).unwrap();
    assert!(s.frame_demand() == layer_render::FrameDemand::Wait, "Completed Paper work stops polling after its relief preview");
}

#[test]
fn layer_choices_that_overtake_the_pen_up_apply_once_the_stroke_lands() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let masked = s.engine.document().working.occurrence.unwrap();
    let id = crate::occurrence_token(masked);
    layer(&mut s, LayerAction::AddMask { id, replace: false });
    layer(&mut s, LayerAction::New { group: true, clipped: false });
    let group = s.engine.document().working.occurrence.unwrap();
    let group_id = crate::occurrence_token(group);
    layer(&mut s, LayerAction::Select { id, mask: false });
    settle(&mut s);
    let target = s.engine.document().working.target.unwrap();
    let painted = s.engine.document().target_raster(target).unwrap().identity();
    let strokes = s.engine.metrics().committed_strokes;
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.pen(event(&s, 2, PenPhase::Move, 0.5));
    s.frame(2, 2).unwrap();
    let opacity = s.test_wrap_control(
        crate::ControlSurface::LayerProperties,
        UiAction::Effect { action: crate::EffectAction::LayerOpacity { layer: id, opacity: 0.5 } },
    ).unwrap();
    for action in [UiAction::Layer { action: LayerAction::SelectRow { id: group_id, extend: false, toggle: false } },
        UiAction::SetLayerVisibility { id: group_id, visible: false },
        opacity] {
        s.dispatch_user_action(action).unwrap();
    }
    s.frame(3, 3).unwrap();
    s.pen(event(&s, 3, PenPhase::Move, 0.5));
    assert_eq!(s.deferred_edits.len(), 3, "the live contact's samples reach the engine ahead of the queued choices");
    s.pen(event(&s, 4, PenPhase::Up, 0.5));
    s.renderer_mut().settling = true;
    settle(&mut s);
    assert_eq!(s.engine.document().working.occurrence, Some(masked), "the choices wait for the stroke's raster work");
    land(&mut s);
    let doc = s.engine.document();
    assert_eq!(doc.working.occurrence, Some(group), "the row choice applies once the stroke lands");
    assert_eq!(s.state.layer_tools.editing_layer.as_ref().map(|layer| layer.id), Some(group_id), "Properties follows the chosen layer");
    assert!(!doc.scene().occurrence(group).unwrap().visible);
    assert_eq!(doc.scene().occurrence(masked).unwrap().opacity, 0.5);
    assert_eq!(s.engine.metrics().committed_strokes, strokes + 1);
    assert_ne!(doc.target_raster(target).unwrap().identity(), painted, "the stroke lands on the layer it started on");
    assert_eq!(notice_text(&s), None);
    assert!(s.deferred_edits.is_empty());
}

#[test]
fn a_paste_lands_before_the_undo_queued_behind_its_request() {
    let mut s = session(Platform::Gtk);
    s.renderer_mut().tiled_sources = true;
    s.frame(1, 1).unwrap();
    let checkpoint = s.engine.checkpoint();
    invoke(&mut s, CommandId::PasteImage);
    let id = s.state.requests.iter().find_map(|request| matches!(request.kind, HostRequestKind::Document { .. }).then_some(request.id)).unwrap();
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.deferred_edits.len(), 1, "Undo waits behind the Paste request");
    assert!(!s.finishing_paint() && !s.painted_for_switch(true), "the drawing is not left before its queued commands");
    let source = Arc::new(Arc::unwrap_or_clone(layer_core::color::source::rgba8_source([8, 8], |_, _| [90, 120, 200, 255])));
    let clip = PixelClip { nonce: "clip".into(), name: "Ink".into(), source, policy: layer_core::PaintBasePolicy::WorkingPixels,
        origin: [0, 0], color: s.engine.document().composition().color, blend: layer_core::BlendSpace::Linear,
        png: Arc::from(&b"png"[..]), layers: None };
    s.paste_clip(&clip, PasteMode::Paste).unwrap();
    s.complete_document_request(id, Ok(true)).unwrap();
    assert_ne!(s.engine.checkpoint(), checkpoint);
    settle(&mut s);
    assert!(s.deferred_edits.is_empty());
    assert_eq!(s.engine.checkpoint(), checkpoint, "the queued Undo removes the paste that preceded it");
    s.suspend_renderer().unwrap();
    assert!(s.paste_clip(&clip, PasteMode::Paste).is_err(), "a completion cannot leave raster work without a renderer");
}

#[test]
fn held_contacts_keep_their_pressure_and_tilt_calibration_at_admission() {
    use layer_core::{TiltAxes,TiltCalibration,TiltResponse};
    use layer_engine::recording::{Record,Event,StopReason};
    let mut s=held_session();
    let pressure=layer_core::PressureResponse::try_from(vec![[0.,0.],[0.5,0.1],[1.,1.]]).unwrap();
    let tilt=layer_engine::TiltCurve::new(&TiltCalibration{response:TiltResponse::default(),axes:TiltAxes{reverse_horizontal:true,..Default::default()}},TiltAxes::default());
    s.state.settings.tilt_calibrations.insert("held".into(),TiltCalibration{response:TiltResponse::default(),axes:TiltAxes{reverse_horizontal:true,..Default::default()}});
    s.register_pen_device(&PenDeviceInfo{id:1,key:"held".into(),label:"Held pen".into(),native_to_surface:TiltAxes::default()});
    s.engine.set_pressure_curve(pressure.clone().into());s.engine.set_tilt_curve(tilt.clone());
    s.stroke_recording().start("held-calibration").unwrap();
    for (sequence,phase) in [(1,PenPhase::Down),(2,PenPhase::Move),(3,PenPhase::Up)] {
        s.pen(PenEvent{tilt_radians:[0.4,0.],..event(&s,sequence,phase,0.5)});
    }
    s.engine.set_pressure_curve(layer_engine::PressureCurve::default());s.engine.set_tilt_curve(layer_engine::TiltCurve::default());
    s.renderer_mut().painting_unready=false;settle(&mut s);
    let records={let mut recorder=s.stroke_recording();recorder.stop(StopReason::Manual);layer_engine::recording::read(recorder.bytes().unwrap().as_slice()).unwrap()};
    let samples:Vec<_>=records.iter().filter_map(|record|if let Record::Predictor(Event::Sample(point))=record{Some(layer_core::StrokePoint::from(*point))}else{None}).collect();
    assert!(!samples.is_empty());
    assert!(samples.iter().all(|point|(point.pressure-pressure.map(0.5)).abs()<1e-5 && point.tilt[0]<0.));
    assert_eq!(s.engine.configured_tilt_curve(),&layer_engine::TiltCurve::default());
}

#[derive(Clone, Copy, Debug)]
enum Landing { Pipelines, Submission }

fn edits(s: &UiSession<Recorder>) -> (u64, u64) {
    (s.engine.checkpoint(), s.engine.document().working.generation)
}

fn land(s: &mut UiSession<Recorder>) {
    s.renderer_mut().settling = false;
    s.renderer_mut().raster_dependencies_blocked = false;
    settle(s);
}

fn region_reply(s: &mut UiSession<Recorder>) {
    let request = s.renderer_mut().region_requests.last().unwrap().request_id;
    s.renderer_mut().region_reply = Some(layer_render::RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None, request_id: request, tonal_sample: None,
        pixels: Arc::new(layer_core::SelectionPixels::bytes([8, 1], [0, 0, 8, 1], vec![0xffffffff; 2]).unwrap()),
        placement: layer_core::Affine::IDENTITY });
}

#[test]
fn tool_contacts_wait_for_raster_backing_and_commit_once_it_lands() {
    use layer_core::{FigurePaint, FigureShape, GradientShape, RulerKind};
    let tools = [
        LayerCanvasTool::Gradient { shape: GradientShape::Linear },
        LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Fill },
        LayerCanvasTool::Figure { shape: FigureShape::Line, paint: FigurePaint::Outline },
        LayerCanvasTool::LassoFill,
        LayerCanvasTool::Select,
        LayerCanvasTool::Selection { kind: SelectionTool::Rectangle },
        LayerCanvasTool::Selection { kind: SelectionTool::Ellipse },
        LayerCanvasTool::Ruler { kind: RulerKind::Straight },
    ];
    for landing in [Landing::Pipelines, Landing::Submission] {
        for tool in tools {
            let mut s = session(Platform::Gtk);
            s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
            invoke(&mut s, CommandId::FitCanvas);
            select(&mut s, rectangle([100., 100., 900., 900.]));
            s.layer_action(LayerAction::Tool { tool }).unwrap();
            if let Landing::Pipelines = landing {
                s.dispatch(UiAction::Invoke { command: CommandId::FillSelection }).unwrap();
                s.renderer_mut().raster_dependencies_blocked = true;
                s.frame(2, 2).unwrap();
            }
            let before = edits(&s);
            pen_at(&mut s, 1, PenPhase::Down, [200., 200.]);
            pen_at(&mut s, 2, PenPhase::Move, [400., 250.]);
            pen_at(&mut s, 3, PenPhase::Move, [350., 450.]);
            if let Landing::Submission = landing {
                s.frame(3, 3).unwrap();
                s.renderer_mut().settling = true;
            }
            pen_at(&mut s, 4, PenPhase::Up, [350., 450.]);
            assert!(s.engine.raster_backing_pending());
            assert_eq!(notice_text(&s), None, "{landing:?} {tool:?}");
            assert_eq!(edits(&s), before, "{landing:?} {tool:?}: the release waits for the earlier work");
            land(&mut s);
            assert_eq!(notice_text(&s), None, "{landing:?} {tool:?}");
            assert!(s.deferred_edits.is_empty(), "{landing:?} {tool:?}");
            assert_ne!(edits(&s), before, "{landing:?} {tool:?}: the release commits once the work lands");
        }
    }
}

#[test]
fn vector_contacts_wait_for_raster_backing_and_commit_once_it_lands() {
    use layer_core::{FigurePaint, FigureShape};
    let mut s = session(Platform::Gtk);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    layer(&mut s, LayerAction::NewVector);
    let layer = s.engine.document().working.occurrence.unwrap();
    let paths = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().path_count();
    let waits = |s: &mut UiSession<Recorder>, first: u64, points: &[[f32; 2]], commit: PenPhase| {
        let before = edits(s);
        for (index, point) in points.iter().enumerate() {
            let phase = if index == 0 { PenPhase::Down } else if index + 1 == points.len() { PenPhase::Up } else { PenPhase::Move };
            if phase == commit { s.renderer_mut().settling = true; }
            pen_at(s, first + index as u64, phase, *point);
        }
        assert_eq!(notice_text(s), None);
        assert_eq!(edits(s), before, "the {commit:?} waits for the earlier work");
        land(s);
        assert_eq!(notice_text(s), None);
        assert_ne!(edits(s), before, "the {commit:?} commits once the work lands");
    };
    let line: Vec<[f32; 2]> = (0..16).map(|i| [200. + i as f32 * 20., 300. + (i as f32 * 0.6).sin() * 40.]).collect();
    waits(&mut s, 10, &line, PenPhase::Up);
    assert_eq!(paths(&s), 1);
    invoke(&mut s, CommandId::Move);
    settle(&mut s);
    assert!(s.engine.document().working.vector_items.is_none());
    waits(&mut s, 40, &[line[0], line[0]], PenPhase::Down);
    assert!(s.engine.document().working.vector_items.is_some(), "the press selects the path");
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } }).unwrap();
    for (index, point) in [[400., 500.], [500., 500.], [450., 580.]].into_iter().enumerate() {
        pen_at(&mut s, 50 + index as u64 * 2, PenPhase::Down, point);
        pen_at(&mut s, 51 + index as u64 * 2, PenPhase::Up, point);
    }
    settle(&mut s);
    waits(&mut s, 60, &[[401., 501.], [401., 501.]], PenPhase::Down);
    assert_eq!(paths(&s), 2, "clicking the first anchor closes the path");
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: RegionSource::Visible } }).unwrap();
    waits(&mut s, 70, &[[450., 520.], [450., 520.]], PenPhase::Up);
    invoke(&mut s, CommandId::Eraser);
    waits(&mut s, 80, &[[300., 200.], [300., 400.], [300., 400.]], PenPhase::Up);
}

#[test]
fn region_and_selection_brush_results_wait_for_raster_backing() {
    for tool in [LayerCanvasTool::Region { fill: true, source: RegionSource::Visible },
        LayerCanvasTool::Region { fill: false, source: RegionSource::Visible }] {
        let mut s = session(Platform::Gtk);
        s.layer_action(LayerAction::Tool { tool }).unwrap();
        let before = edits(&s);
        pen_at(&mut s, 1, PenPhase::Down, [200., 200.]);
        pen_at(&mut s, 2, PenPhase::Up, [200., 200.]);
        s.frame(2, 2).unwrap();
        s.renderer_mut().settling = true;
        region_reply(&mut s);
        s.frame(3, 3).unwrap();
        assert_eq!(edits(&s), before, "{tool:?}: the result waits for the earlier work");
        land(&mut s);
        assert_eq!(notice_text(&s), None);
        assert_ne!(edits(&s), before, "{tool:?}: the result commits once the work lands");
    }
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::SelectionBrush);
    pen_at(&mut s, 1, PenPhase::Down, [100., 100.]);
    pen_at(&mut s, 2, PenPhase::Up, [100., 100.]);
    s.frame(2, 2).unwrap();
    let id = s.engine.backend().selection_updates.last().unwrap().id;
    s.renderer_mut().settling = true;
    s.renderer_mut().selection_reply = Some(layer_render::SelectionPaintResult { changed: true, request_id: id,
        pixels: Arc::new(layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0x80808080]).unwrap()) });
    s.frame(3, 3).unwrap();
    assert!(s.engine.document().working.selection.is_none(), "the capture waits for the earlier work");
    land(&mut s);
    assert!(s.engine.document().working.selection.is_some(), "the capture commits once the work lands");
}

#[test]
fn a_waiting_selection_press_that_is_cancelled_leaves_no_selection_mode_behind() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    select(&mut s, rectangle([100., 100., 300., 300.]));
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Selection { kind: SelectionTool::Rectangle } }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::FillSelection }).unwrap();
    s.renderer_mut().raster_dependencies_blocked = true;
    s.frame(2, 2).unwrap();
    s.interaction.modifiers.shift = true;
    pen_at(&mut s, 1, PenPhase::Down, [500., 500.]);
    pen_at(&mut s, 2, PenPhase::Cancel, [500., 500.]);
    s.interaction.modifiers.shift = false;
    land(&mut s);
    pen_at(&mut s, 3, PenPhase::Down, [500., 500.]);
    pen_at(&mut s, 4, PenPhase::Move, [700., 700.]);
    pen_at(&mut s, 5, PenPhase::Up, [700., 700.]);
    settle(&mut s);
    let bounds = s.engine.document().working.selection.as_ref().unwrap().coverage_bounds();
    assert!(bounds.min.x >= 499., "the later drag replaces the selection instead of adding to it: {bounds:?}");
}

fn contact(s: &mut UiSession<Recorder>, samples: &[(u64, PenPhase)]) {
    for (sequence, phase) in samples {
        let event = event(s, *sequence, *phase, 0.5);
        let phase = match phase { PenPhase::Down => ContactPhase::Down, PenPhase::Up => ContactPhase::Up, _ => ContactPhase::Move };
        let reply = s.input(UiInput::Pointer { id: event.device_id, phase, kind: PointerKind::Pen, button: PointerButton::Primary,
            position: [event.surface_position.x, event.surface_position.y], time_ns: event.timestamp_ns }).unwrap();
        if reply.paint { s.pen(event); }
    }
}

#[test]
fn a_contact_during_a_switch_paints_every_sample_into_the_drawing_switched_to() {
    let samples = [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Move), (4, PenPhase::Move), (5, PenPhase::Up)];
    let mut reference = session(Platform::Gtk);
    reference.frame(1, 1).unwrap();
    contact(&mut reference, &samples);
    settle(&mut reference);
    let (mut outgoing, mut incoming) = (session(Platform::Gtk), session(Platform::Gtk));
    outgoing.frame(1, 1).unwrap();
    incoming.frame(1, 1).unwrap();
    incoming.park_document().unwrap();
    let switch = outgoing.prepare_document_switch().unwrap();
    contact(&mut outgoing, &samples[..2]);
    settle(&mut outgoing);
    outgoing.park_document().unwrap();
    incoming.inherit_window_state(&outgoing).unwrap();
    incoming.replace_renderer(Recorder::default()).unwrap();
    drop(switch);
    contact(&mut incoming, &samples[2..]);
    settle(&mut incoming);
    assert_eq!(outgoing.engine.metrics().committed_strokes, 0);
    assert!(outgoing.renderer_mut().recorded_dabs.is_empty());
    assert_eq!(incoming.engine.metrics().committed_strokes, 1);
    assert_eq!(incoming.renderer_mut().recorded_dabs, reference.renderer_mut().recorded_dabs);
}

#[test]
fn a_contact_held_for_an_abandoned_switch_paints_into_the_current_drawing() {
    let samples = [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Move), (4, PenPhase::Up)];
    let mut reference = session(Platform::Gtk);
    reference.frame(1, 1).unwrap();
    contact(&mut reference, &samples);
    settle(&mut reference);
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let switch = s.prepare_document_switch().unwrap();
    contact(&mut s, &samples[..2]);
    settle(&mut s);
    assert!(s.renderer_mut().recorded_dabs.is_empty());
    drop(switch);
    contact(&mut s, &samples[2..]);
    settle(&mut s);
    assert_eq!(s.engine.metrics().committed_strokes, 1);
    assert_eq!(s.renderer_mut().recorded_dabs, reference.renderer_mut().recorded_dabs);
}

#[test]
fn a_contact_held_during_a_cancelled_close_paints_into_the_drawing_kept_open() {
    let samples = [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Move), (4, PenPhase::Up)];
    let mut reference = session(Platform::Web);
    reference.frame(1, 1).unwrap();
    contact(&mut reference, &samples);
    settle(&mut reference);
    let mut s = session(Platform::Web);
    s.frame(1, 1).unwrap();
    let switch = s.prepare_document_switch().unwrap();
    s.park_document().unwrap();
    contact(&mut s, &samples);
    drop(switch);
    s.cancel_document_park().unwrap();
    settle(&mut s);
    assert_eq!(s.engine.metrics().committed_strokes, 1, "a contact accepted during a cancelled close is lost from the drawing that stays open");
    assert_eq!(s.renderer_mut().recorded_dabs, reference.renderer_mut().recorded_dabs);
}

#[test]
fn a_predicted_sample_of_a_held_contact_after_a_live_touch_stays_out_of_the_outgoing_drawing() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let switch = s.prepare_document_switch().unwrap();
    contact(&mut s, &[(1, PenPhase::Down), (2, PenPhase::Move)]);
    let reply = s.input(pointer_input(9, ContactPhase::Down, PointerKind::Touch, PointerButton::Primary, [700., 500.], 25_000_000)).unwrap();
    assert!(!reply.paint);
    s.pen(predicted(&s, 3));
    assert!(!s.engine.has_pending_input() && s.can_park_document(), "a predicted sample of a held pen contact reached the outgoing drawing");
    s.input(pointer_input(9, ContactPhase::Up, PointerKind::Touch, PointerButton::Primary, [700., 500.], 26_000_000)).unwrap();
    drop(switch);
}

#[test]
fn a_deferred_sensor_update_reaches_the_parked_lift_once_the_ring_drains() {
    use layer_engine::recording::{self, Event, Record, StopReason};
    for saturated in [false, true] {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 1. }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 8. }).unwrap();
        s.frame(1, 1).unwrap();
        s.stroke_recording().start("deferred sensor update").unwrap();
        let mut last = event(&s, 1, PenPhase::Down, 0.5);
        let mut estimated = Vec::new();
        for index in 0..2248u64 {
            let x = if index < 2048 { 100. + (index % 100) as f32 * 4. } else { 100. + (index - 2048) as f32 * 4. };
            last = PenEvent {
                sequence: index + 1,
                timestamp_ns: 1_000_000_000 + index * 4_000_000,
                phase: if index == 0 { PenPhase::Down } else { PenPhase::Move },
                surface_position: layer_core::Point { x, y: 300. },
                flags: if index < 2048 { SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0) } else { SampleFlags::PRIMARY },
                ..last
            };
            if index < 2048 { estimated.push(last); }
            s.pen(last);
            s.frame(last.timestamp_ns, last.timestamp_ns + 8_000_000).unwrap();
        }
        let up = PenEvent {
            phase: PenPhase::Up,
            sequence: last.sequence + 1,
            timestamp_ns: last.timestamp_ns + 1_000_000,
            surface_position: layer_core::Point { x: last.surface_position.x, y: last.surface_position.y + 30. },
            flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
            ..last
        };
        s.pen(up);
        s.frame(up.timestamp_ns, up.timestamp_ns + 8_000_000).unwrap();
        assert!(s.engine.has_active_stroke() && s.engine.raster_backing_pending(), "the lift is parked");
        for index in 0..(8191 + usize::from(saturated)) {
            let partial = index % 4 != 3;
            s.pen(PenEvent {
                flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0 | if partial { SampleFlags::ESTIMATED.0 } else { 0 }),
                pressure: 0.5 + 0.05 * (index % 4 + 1) as f32,
                ..estimated[index / 4]
            });
        }
        assert!(!s.holding_input(), "saturated={saturated}");
        s.pen(PenEvent { pressure: 0.85, flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0), ..up });
        assert_eq!(s.holding_input(), saturated, "only the wanted update waits outside the full ring");
        let mut frames = 0;
        while s.holding_input() || s.engine.has_pending_input() {
            frames += 1;
            assert!(frames <= 4, "saturated={saturated}: the deferred update drains while the lift settles");
            let now = up.timestamp_ns + frames * 1_000_000;
            s.frame(now, now + 8_000_000).unwrap();
        }
        assert!(s.engine.has_active_stroke() && s.engine.metrics().committed_strokes == 0, "saturated={saturated}: the update arrives before the lift commits");
        for ms in [32, 34, 36, 60, 64] {
            let now = up.timestamp_ns + ms * 1_000_000;
            s.frame(now, now + 8_000_000).unwrap();
        }
        assert!(!s.holding_input() && !s.engine.has_active_stroke(), "saturated={saturated}");
        assert_eq!(s.engine.metrics().committed_strokes, 1);
        let mut recording = s.stroke_recording();
        recording.stop(StopReason::Manual);
        let records = recording::read(recording.bytes().unwrap().as_slice()).unwrap();
        let replaced = records.iter().filter(|record| matches!(record, Record::Predictor(Event::Replace(..)))).count();
        let raw = records.iter().filter(|record| matches!(record, Record::Raw { event, .. } if event.flags.contains(SampleFlags::CORRECTION))).count();
        assert_eq!(raw, 8192 + usize::from(saturated), "saturated={saturated}: every update is received");
        assert_eq!(replaced, 1, "saturated={saturated}: only the update to the parked lift changes a sample");
    }
}

#[test]
fn an_update_queued_behind_its_held_original_applies_and_stale_ones_have_no_side_effects() {
    use layer_engine::recording::{self, Event, Record, StopReason};
    let mut s = held_session();
    s.stroke_recording().start("routing").unwrap();
    let estimated = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
    let a = [PenEvent { flags: estimated, ..event(&s, 1, PenPhase::Down, 0.3) }, PenEvent { flags: estimated, ..event(&s, 2, PenPhase::Move, 0.3) },
        event(&s, 3, PenPhase::Up, 0.3)];
    let update = |sample: PenEvent, pressure: f32| PenEvent { pressure, flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0), ..sample };
    s.pen(a[0]);
    s.pen(update(a[0], 0.9));
    assert!(s.holding_input() && !s.engine.has_active_stroke(), "the update waits behind its held original");
    s.renderer_mut().painting_unready = false;
    s.pen(a[1]);
    s.pen(a[2]);
    settle(&mut s);
    assert!(!s.holding_input() && s.engine.metrics().committed_strokes == 1);
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    settle(&mut s);
    assert!(s.engine.can_redo());
    invoke(&mut s, CommandId::Lasso);
    s.pen(update(a[0], 0.5));
    assert!(s.selection_tools.gesture_mode.is_none() && s.layer_interaction.path.is_empty(), "a stale Down-phase update starts no selection");
    s.pen(update(a[2], 0.5));
    settle(&mut s);
    assert!(s.engine.can_redo(), "stale updates keep Redo");
    assert!(!s.engine.has_pending_input() && !s.holding_input());
    let mut recording = s.stroke_recording();
    recording.stop(StopReason::Manual);
    let records = recording::read(recording.bytes().unwrap().as_slice()).unwrap();
    let replaced: Vec<_> = records.iter().filter_map(|record| match record { Record::Predictor(Event::Replace(index, _)) => Some(*index), _ => None }).collect();
    assert_eq!(replaced, [0], "only the update queued behind its original reaches the ink");
    let raw = records.iter().filter(|record| matches!(record, Record::Raw { event, .. } if event.flags.contains(SampleFlags::CORRECTION))).count();
    assert_eq!(raw, 3, "every delivered update is recorded once");
}

#[test]
fn a_deferred_edit_wakes_on_the_first_poll_when_the_backend_scan_publishes_its_raster_root() {
    use layer_render::FrameDemand;
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    assert_eq!(s.frame_demand(), FrameDemand::Wait);
    let layer = s.engine.document().working.occurrence.unwrap();
    let before = s.engine.document().scene().occurrence(layer).unwrap().opacity;
    s.renderer_mut().pending_root_publishes_on_scan.set(true);
    assert!(s.engine.raster_backing_pending());
    s.dispatch(UiAction::SetLayerOpacity { id: None, opacity: 0.5 }).unwrap();
    assert_eq!(s.deferred_edits.len(), 1);
    assert_eq!(s.engine.document().scene().occurrence(layer).unwrap().opacity, before);
    assert_eq!(s.frame_demand(), FrameDemand::Work, "a deferred edit whose raster root publishes during next_frame must request Work on the first poll");
    assert!(!s.renderer_mut().pending_root_publishes_on_scan.get());
    s.frame(2, 2).unwrap();
    assert!(s.deferred_edits.is_empty());
    assert_eq!(s.engine.document().scene().occurrence(layer).unwrap().opacity, 0.5);
    s.renderer_mut().showing_navigator = true;
    s.begin_canvas_transition();
    s.frame(1_000_000_000, 1_000_000_000).unwrap();
    s.renderer_mut().pending_root_publishes_on_scan.set(true);
    assert_eq!(s.frame_demand(), FrameDemand::Animate, "UI animation keeps its shortcut");
    assert!(s.renderer_mut().pending_root_publishes_on_scan.get(), "UI animation skips scanning the engine");
}

#[test]
fn layer_selection_behind_held_pen_down_queues_after_contact_instead_of_rejecting() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let layer_a = s.engine.document().working.occurrence.unwrap();
    let layer_a_id = crate::occurrence_token(layer_a);
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let layer_b = s.engine.document().working.occurrence.unwrap();
    let layer_b_id = crate::occurrence_token(layer_b);
    let target_b = s.engine.document().working.target.unwrap();
    layer(&mut s, LayerAction::Select { id: layer_a_id, mask: false });
    settle(&mut s);
    let target_a = s.engine.document().working.target.unwrap();
    let before_a = s.engine.document().target_raster(target_a).unwrap().identity();
    let before_b = s.engine.document().target_raster(target_b).unwrap().identity();

    s.renderer_mut().painting_unready = true;
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    assert_eq!(s.deferred_contact(), Some(true));
    s.dispatch_user_action(UiAction::Layer {
        action: LayerAction::Select { id: layer_b_id, mask: false },
    })
    .unwrap();
    assert_eq!(notice_text(&s), None);
    s.pen(event(&s, 2, PenPhase::Move, 0.5));
    s.pen(event(&s, 3, PenPhase::Up, 0.5));

    s.renderer_mut().painting_unready = false;
    land(&mut s);
    assert_eq!(s.engine.document().working.occurrence, Some(layer_b));
    assert_ne!(s.engine.document().target_raster(target_a).unwrap().identity(), before_a);
    assert_eq!(s.engine.document().target_raster(target_b).unwrap().identity(), before_b);
    assert!(s.deferred_edits.is_empty());
}

#[test]
fn provisional_history_hides_stale_redo_while_pending_stamp_will_clear_it() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    s.frame(1, 1).unwrap();
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.pen(event(&s, 2, PenPhase::Up, 0.5));
    settle(&mut s);
    assert_eq!(s.engine.undo_len(), 1);

    invoke(&mut s, CommandId::Undo);
    settle(&mut s);
    assert_eq!(s.engine.undo_len(), 0);
    assert_eq!(s.engine.redo_len(), 1);
    assert!(s.command(CommandId::Redo).enabled);

    s.renderer_mut().hold_captures = true;
    s.pen(event(&s, 3, PenPhase::Down, 0.5));
    s.pen(event(&s, 4, PenPhase::Up, 0.5));
    s.frame(20_000_000, 20_000_000).unwrap();
    assert!(s.engine.raster_edit_pending());
    assert!(s.command(CommandId::Undo).enabled);
    assert!(!s.command(CommandId::Redo).enabled);

    s.renderer_mut().hold_captures = false;
    settle(&mut s);
    assert!(!s.engine.raster_edit_pending());
    assert_eq!(s.engine.undo_len(), 1);
    assert_eq!(s.engine.redo_len(), 0);
    assert!(s.command(CommandId::Undo).enabled);
    assert!(!s.command(CommandId::Redo).enabled);
}

#[test]
fn provisional_display_predicts_pure_undo_redo_and_hides_pending_on_mixed_queue() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    s.frame(1, 1).unwrap();
    s.renderer_mut().hold_captures = true;
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.pen(event(&s, 2, PenPhase::Up, 0.5));
    s.frame(20_000_000, 20_000_000).unwrap();
    assert!(s.engine.raster_edit_pending());
    let s1_id = s.engine.stamp_display_chain().1;
    assert!(s1_id.is_some());
    assert!(s.renderer_mut().stamp_display.is_empty());

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.renderer_mut().stamp_display.hidden, s1_id);
    assert!(!s.command(CommandId::Undo).enabled);
    assert!(s.command(CommandId::Redo).enabled);

    s.dispatch_user_action(UiAction::Layer {
        action: LayerAction::SelectAllLayers { selected: true },
    })
    .unwrap();
    assert_eq!(s.renderer_mut().stamp_display.hidden, s1_id);

    s.renderer_mut().hold_captures = false;
    settle(&mut s);
    assert!(!s.engine.raster_edit_pending());
    assert_eq!(s.engine.undo_len(), 0);
    assert_eq!(s.engine.redo_len(), 1);
    assert!(s.renderer_mut().stamp_display.is_empty());

    s.renderer_mut().hold_captures = true;
    s.pen(event(&s, 3, PenPhase::Down, 0.5));
    s.pen(event(&s, 4, PenPhase::Up, 0.5));
    s.frame(40_000_000, 40_000_000).unwrap();
    assert!(s.engine.raster_edit_pending());
    let s2_id = s.engine.stamp_display_chain().1;
    assert!(s2_id.is_some());
    invoke(&mut s, CommandId::DiscardPaintEdits);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.renderer_mut().stamp_display.hidden, s2_id);

    s.renderer_mut().hold_captures = false;
    settle(&mut s);
    assert!(s.renderer_mut().stamp_display.is_empty());

    s.renderer_mut().hold_captures = true;
    s.pen(event(&s, 5, PenPhase::Down, 0.5));
    s.pen(event(&s, 6, PenPhase::Up, 0.5));
    s.frame(60_000_000, 60_000_000).unwrap();
    assert!(s.engine.raster_edit_pending());
    let s3_id = s.engine.stamp_display_chain().1;
    assert!(s3_id.is_some());
    s.pen(event(&s, 7, PenPhase::Down, 0.5));
    s.pen(event(&s, 8, PenPhase::Up, 0.5));
    let size = s.state.brush.diameter;
    s.dispatch(UiAction::SetBrushSize { value: size * 2. }).unwrap();
    assert!(s.renderer_mut().stamp_display.is_empty(), "a brush change behind a waiting contact hides nothing");
    s.deferred_edits.pop_back();
    invoke(&mut s, CommandId::Undo);
    assert!(s.renderer_mut().stamp_display.is_empty(), "the first Undo takes back the waiting contact, not the shown stroke");
    assert!(s.command(CommandId::Undo).enabled && s.command(CommandId::Redo).enabled);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.renderer_mut().stamp_display.hidden, s3_id);
    invoke(&mut s, CommandId::Redo);
    assert!(s.renderer_mut().stamp_display.is_empty(), "Redo shows the stroke again before the waiting contact");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.renderer_mut().stamp_display.hidden, s3_id);

    s.renderer_mut().hold_captures = false;
    settle(&mut s);
    assert!(!s.engine.raster_edit_pending());
    assert!(s.deferred_edits.is_empty());
    assert!(s.renderer_mut().stamp_display.is_empty());
}

#[test]
fn async_stamp_publication_between_frames_refreshes_document_and_advances_state_revision() {
    use layer_core::raster::{RasterData, RasterPlane, RasterTile, TILE_SIZE, TileBlob, TileKey};

    let doc = session(Platform::Android).engine.document().clone();
    let mut s = UiSession::from_project(Recorder::default(), doc, crate::BeginSource::Unowned, [1000, 1000], Platform::Android).unwrap();
    s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    s.frame(1_000_000, 1_000_000).unwrap();

    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.pen(event(&s, 2, PenPhase::Up, 0.5));
    settle(&mut s);
    invoke(&mut s, CommandId::Undo);
    settle(&mut s);

    s.renderer_mut().hold_captures = true;
    s.pen(event(&s, 3, PenPhase::Down, 0.5));
    s.pen(event(&s, 4, PenPhase::Up, 0.5));
    s.frame(50_000_000, 50_000_000).unwrap();
    s.frame(60_000_000, 60_000_000).unwrap();
    assert!(s.engine.has_pending_document_edits());
    assert_eq!(s.renderer_mut().held_publications.len(), 1);

    let state_rev_before = s.state.revision;
    let doc_rev_before = s.state.document_file.revision;
    let active_id = s.state.layers.iter().find(|l| l.selected).unwrap().id;
    let paint_rev_before = s.state.layers.iter().find(|l| l.id == active_id).unwrap().paint_revision;

    let (_, pub_rev) = s.renderer_mut().held_publications.pop().unwrap();
    let descriptor = RasterPlane::Color.descriptor(s.engine.document().composition().color);
    let bytes = vec![128; descriptor.byte_len([TILE_SIZE; 2]).unwrap()];
    let mut data = RasterData::default();
    data.tiles.insert(
        TileKey { plane: RasterPlane::Color, coordinate: [0, 0] },
        RasterTile::backed(TileBlob::encode(descriptor, &bytes).unwrap()),
    );
    pub_rev.publish(Ok(data)).unwrap();

    assert_eq!(s.frame_demand(), layer_render::FrameDemand::Work);
    let change = s.frame(70_000_000, 70_000_000).unwrap();
    assert!(!s.engine.has_pending_document_edits());
    assert_ne!(change.regions & regions::DOCUMENT, 0);
    assert!(s.state.revision > state_rev_before);
    assert!(s.state.document_file.revision > doc_rev_before);
    assert_eq!(s.state.document_file.revision, s.engine.document().revision);
    let paint_rev_after = s.state.layers.iter().find(|l| l.id == active_id).unwrap().paint_revision;
    assert_ne!(paint_rev_after, paint_rev_before);
}

#[test]
fn queued_scoped_color_contact_preserves_owner_identity_through_deferred_ink() {
    use layer_core::color::SampleDepth;
    let mut document = Document::new(layer_core::PortableId::random(), 1000, 1000, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F32;
    let mut s = UiSession::new(Recorder { color: document.composition().color, ..Default::default() }, document, [1000, 1000], Platform::Gtk).unwrap();
    let old = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Intensity);
    let expected = s.state.colors.clone();
    s.frame(1, 1).unwrap();
    s.renderer_mut().painting_unready = true;
    for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] {
        s.pen(event(&s, sequence, phase, 0.5));
    }
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    for (phase, action) in [(ContactPhase::Down, Some(ColorAction::HdrIntensity { stops: 2. })),
        (ContactPhase::Move, Some(ColorAction::HdrIntensity { stops: 4. })), (ContactPhase::Cancel, None)] {
        s.dispatch(UiAction::ScopedColorContact { scope: old, phase, action }).unwrap();
    }
    assert!(s.holding_input());
    s.renderer_mut().painting_unready = false;
    settle(&mut s);
    assert!(!s.holding_input() && s.deferred_edits.is_empty());
    let mut selected = expected;
    selected.apply(ColorAction::Select { slot: ColorSlot::Background }).unwrap();
    assert_eq!(s.state.colors, selected);
}

#[test]
fn a_contact_with_a_brush_this_device_cannot_compile_is_refused_with_a_notice_and_another_brush_paints() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let checkpoint = s.engine.checkpoint();
    s.renderer_mut().painting_unready = true;
    s.renderer_mut().brush_unavailable = true;
    for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] { s.pen(event(&s, sequence, phase, 0.5)); }
    settle(&mut s);
    assert_eq!(s.state.notice.as_ref().map(|notice| notice.text.as_str()), Some(s.localization().text(MessageId::COMMON_BRUSH_UNAVAILABLE).as_ref()));
    assert!(!s.holding_input() && !s.pen_contact && !s.engine.has_active_stroke());
    assert_eq!(s.engine.checkpoint(), checkpoint);
    s.renderer_mut().painting_unready = false;
    s.renderer_mut().brush_unavailable = false;
    for (sequence, phase) in [(4, PenPhase::Down), (5, PenPhase::Move), (6, PenPhase::Up)] { s.pen(event(&s, sequence, phase, 0.5)); }
    settle(&mut s);
    assert_eq!(s.engine.metrics().committed_strokes, 1);
    assert_ne!(s.engine.checkpoint(), checkpoint);
}

#[test]
fn first_stroke_on_unloaded_tip_holds_tap_and_lift_until_ready_and_preserves_brush_on_switch() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let pb = layer_core::DefaultBrushPreset::Paintbrush as u32;
    let pencil = layer_core::DefaultBrushPreset::Pencil as u32;
    let tip_pixels: Arc<[u8]> = vec![220u8; 16 * 16].into();
    let tip_id = layer_core::tip_masks::tip_identity(16, 16, &tip_pixels);
    let tip_asset = layer_core::tip_masks::tip_asset_id(&tip_id);
    s.try_mutate_session(|m| {
        m.tools.set_tip(pb, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTip::image(tip_asset.clone()))
    })
    .unwrap();
    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    assert!(!s.paint_ready());
    assert!(s.state.requests.iter().any(|r| matches!(
        &r.kind,
        HostRequestKind::Paper { request: crate::paper_library::PaperRequest::LoadTip { id } } if id == &tip_id
    )));

    for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] {
        s.pen(event(&s, sequence, phase, 0.5));
    }
    assert!(s.holding_input());
    assert_eq!(s.engine.metrics().committed_strokes, 0);

    s.dispatch(UiAction::SelectBrush { id: pencil }).unwrap();
    assert_eq!(s.state.brush.preset, pb);

    s.tip_loaded(&tip_id, 16, 16, tip_pixels).unwrap();
    assert!(s.paint_ready());
    settle(&mut s);
    assert!(!s.holding_input() && s.deferred_edits.is_empty());
    assert_eq!(s.engine.metrics().committed_strokes, 1);
    assert_eq!(
        s.renderer_mut().last_style.as_ref().map(|style| &style.tip),
        Some(&layer_core::BrushTip::Mask(layer_core::AssetId::from(tip_asset.as_str())))
    );
    assert_eq!(s.state.brush.preset, pencil);
}

#[test]
fn first_stroke_waiting_for_tip_handles_cancel_failure_timeout_drawing_switch_and_pinned_eviction() {
    let pb = layer_core::DefaultBrushPreset::Paintbrush as u32;
    let tip_pixels: Arc<[u8]> = vec![190u8; 16 * 16].into();
    let tip_id = layer_core::tip_masks::tip_identity(16, 16, &tip_pixels);
    let tip_asset = layer_core::tip_masks::tip_asset_id(&tip_id);
    let setup = || {
        let mut s = session(Platform::Gtk);
        s.frame(1_000_000, 1_000_000).unwrap();
        s.try_mutate_session(|m| {
            m.tools.set_tip(pb, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTip::image(tip_asset.clone()))
        })
        .unwrap();
        s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
        s
    };

    let mut cancelled = setup();
    cancelled.pen(event(&cancelled, 1, PenPhase::Down, 0.5));
    cancelled.pen(event(&cancelled, 2, PenPhase::Move, 0.5));
    cancelled.pen(event(&cancelled, 3, PenPhase::Cancel, 0.5));
    assert!(!cancelled.holding_input());
    cancelled.tip_loaded(&tip_id, 16, 16, tip_pixels.clone()).unwrap();
    settle(&mut cancelled);
    assert_eq!(cancelled.engine.metrics().committed_strokes, 0);
    assert_eq!(notice_text(&cancelled), None);

    let mut load_failed = setup();
    let req = load_failed.state.requests.iter().find_map(|r| matches!(
        &r.kind,
        HostRequestKind::Paper { request: crate::paper_library::PaperRequest::LoadTip { id } } if id == &tip_id
    ).then_some(r.id)).unwrap();
    load_failed.pen(event(&load_failed, 1, PenPhase::Down, 0.5));
    load_failed.pen(event(&load_failed, 2, PenPhase::Up, 0.5));
    load_failed.dispatch(UiAction::CompleteRequest { id: req, error: Some("missing".into()) }).unwrap();
    settle(&mut load_failed);
    assert_eq!(load_failed.engine.metrics().committed_strokes, 0);
    assert_eq!(
        notice_text(&load_failed),
        Some(load_failed.localization().text(MessageId::BRUSH_LIBRARY_TIP_LOAD_FAILED).as_ref())
    );

    let mut upload_failed = setup();
    upload_failed.renderer_mut().prepare_asset_fails = true;
    upload_failed.pen(event(&upload_failed, 1, PenPhase::Down, 0.5));
    upload_failed.pen(event(&upload_failed, 2, PenPhase::Up, 0.5));
    upload_failed.tip_loaded(&tip_id, 16, 16, tip_pixels.clone()).unwrap();
    settle(&mut upload_failed);
    assert_eq!(upload_failed.engine.metrics().committed_strokes, 0);
    assert_eq!(
        notice_text(&upload_failed),
        Some(upload_failed.localization().text(MessageId::BRUSH_LIBRARY_TIP_LOAD_FAILED).as_ref())
    );

    let mut timed_out = setup();
    timed_out.pen(event(&timed_out, 1, PenPhase::Down, 0.5));
    timed_out.pen(event(&timed_out, 2, PenPhase::Up, 0.5));
    timed_out.frame(500_000_000, 500_000_000).unwrap();
    assert!(timed_out.holding_input());
    timed_out.frame(1_001_000_000, 1_001_000_000).unwrap();
    assert!(!timed_out.holding_input());
    assert_eq!(timed_out.engine.metrics().committed_strokes, 0);
    assert_eq!(
        notice_text(&timed_out),
        Some(timed_out.localization().text(MessageId::BRUSH_LIBRARY_TIP_LOAD_FAILED).as_ref())
    );

    let mut switched = setup();
    switched.pen(event(&switched, 1, PenPhase::Down, 0.5));
    switched.pen(event(&switched, 2, PenPhase::Up, 0.5));
    switched.state.document_file.epoch += 1;
    switched.tip_loaded(&tip_id, 16, 16, tip_pixels.clone()).unwrap();
    settle(&mut switched);
    assert_eq!(switched.engine.metrics().committed_strokes, 0);

    let mut pinned = setup();
    pinned.tip_loaded(&tip_id, 16, 16, tip_pixels).unwrap();
    pinned.pen(event(&pinned, 1, PenPhase::Down, 0.5));
    let filler: Arc<[u8]> = vec![42u8; 4096 * 4096].into();
    for index in 0..5u8 {
        let mut bytes = vec![index.wrapping_add(1); 4096 * 4096];
        bytes[0] = index;
        let other_id = layer_core::tip_masks::tip_identity(4096, 4096, &bytes);
        pinned.tip_loaded(&other_id, 4096, 4096, bytes.into()).unwrap();
    }
    drop(filler);
    let pinned_asset = layer_core::AssetId::from(tip_asset.as_str());
    assert!(!pinned.renderer_mut().released_assets.is_empty());
    assert!(!pinned.renderer_mut().released_assets.contains(&pinned_asset));
    assert!(pinned.papers.uploaded_tips.contains(&tip_id));
    assert!(pinned.papers.resident_mask_bytes() <= crate::paper_library::RESIDENT_MASK_BYTES + 16 * 16);
}

#[test]
fn brush_kernel_failure_after_held_down_retires_contact_with_notice_and_unblocks_queued_action() {
    let mut s = held_session();
    let diameter = s.state.brush.diameter;
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.pen(event(&s, 2, PenPhase::Move, 0.5));
    assert!(s.holding_input());
    s.dispatch(UiAction::SetBrushSize { value: diameter * 4. }).unwrap();
    assert_eq!(s.state.brush.diameter, diameter, "action waits behind held Down");

    s.renderer_mut().brush_unavailable = true;
    assert_ne!(s.frame_demand(), layer_render::FrameDemand::Wait);
    s.frame(20_000_000, 20_000_000).unwrap();
    assert!(!s.holding_input());
    assert_eq!(
        s.state.notice.as_ref().map(|n| n.text.as_str()),
        Some(s.localization().text(MessageId::COMMON_BRUSH_UNAVAILABLE).as_ref())
    );
    assert_eq!(s.state.brush.diameter, diameter * 4., "queued action ran after failed contact retired");
    assert_eq!(s.engine.metrics().committed_strokes, 0);

    s.pen(event(&s, 3, PenPhase::Move, 0.5));
    s.pen(event(&s, 4, PenPhase::Up, 0.5));
    assert!(!s.holding_input());
    assert_eq!(s.engine.metrics().committed_strokes, 0);
}

#[test]
fn held_contact_becoming_ready_during_render_stays_held_until_next_frame_renders_it() {
    let mut s = held_session();
    let checkpoint = s.engine.checkpoint();
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.pen(event(&s, 2, PenPhase::Cancel, 0.5));
    assert!(s.holding_input());

    s.renderer_mut().clear_painting_unready_on_submit = true;
    s.frame(20_000_000, 20_000_000).unwrap();
    assert!(!s.renderer_mut().painting_unready);
    assert!(s.holding_input());
    assert!(!s.engine.has_pending_input());
    assert_eq!(s.frame_demand(), layer_render::FrameDemand::Work);

    s.frame(30_000_000, 30_000_000).unwrap();
    assert!(!s.holding_input());
    assert!(!s.engine.has_active_stroke());
    assert_eq!(s.engine.metrics().committed_strokes, 1);
    assert_ne!(s.engine.checkpoint(), checkpoint);
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    assert_eq!(s.engine.checkpoint(), checkpoint);

    s.pen(event(&s, 3, PenPhase::Down, 0.5));
    s.frame(40_000_000, 40_000_000).unwrap();
    s.pen(event(&s, 4, PenPhase::Up, 0.5));
    s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    assert_eq!(s.deferred_edits.len(), 1);
    s.frame(50_000_000, 50_000_000).unwrap();
    assert!(s.deferred_edits.is_empty());
    assert_eq!(s.engine.checkpoint(), checkpoint);
}

#[test]
fn held_colored_strip_swap_and_failure_preserve_pinning_phase_and_inks() {
    use layer_core::tip_masks::PictureKind;

    let pb = layer_core::DefaultBrushPreset::Paintbrush as u32;
    let brush_b = layer_core::DefaultBrushPreset::Airbrush as u32;
    let loc = Localizer::shared(UiLanguage::English);
    let strip_a: Arc<[u8]> = [240u8, 40, 20, 255].repeat(16 * 8).into();
    let strip_b: Arc<[u8]> = [180u8, 255].repeat(16 * 8).into();
    let id_a = layer_core::tip_masks::picture_identity(PictureKind::Rgba, 16, 8, &strip_a);
    let id_b = layer_core::tip_masks::picture_identity(PictureKind::GrayAlpha, 16, 8, &strip_b);
    let asset_a = layer_core::paper::paper_asset_id(&id_a);
    let asset_b = layer_core::paper::paper_asset_id(&id_b);

    let setup = || {
        let mut s = session(Platform::Gtk);
        s.frame(1_000_000, 1_000_000).unwrap();
        s.try_mutate_session(|m| {
            m.tools.textures.insert(pb, crate::SavedBrushTexture::Image {
                asset: asset_a.clone(),
                color: Some(layer_core::PictureColor::Picture),
            });
            m.tools.set_override(pb, "grain_placement", f32::from(layer_core::GrainPlacement::FollowsStroke as u8), &loc)?;
            m.tools.set_override(pb, "grain_repeat_length", 3.0, &loc)?;
            m.tools.set_override(pb, "grain_start_at_stroke_start", 1.0, &loc)?;
            m.tools.textures.insert(brush_b, crate::SavedBrushTexture::Image {
                asset: asset_b.clone(),
                color: Some(layer_core::PictureColor::SecondColor),
            });
            m.tools.set_override(brush_b, "grain_placement", f32::from(layer_core::GrainPlacement::FollowsStroke as u8), &loc)?;
            m.tools.set_override(brush_b, "grain_repeat_length", 7.0, &loc)?;
            m.tools.set_override(brush_b, "grain_start_at_stroke_start", 0.0, &loc)?;
            Ok(())
        })
        .unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.1, 0.3, 0.9, 1.0] }).unwrap();
        s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
        s
    };

    let mut s = setup();
    assert!(!s.paint_ready());
    for (seq, phase) in [(1, PenPhase::Down), (2, PenPhase::Move), (3, PenPhase::Up)] {
        s.pen(event(&s, seq, phase, 0.5));
    }
    assert!(s.holding_input());
    assert!(s.papers.stroke_pinned_textures.contains(&id_a));

    s.dispatch(UiAction::SelectBrush { id: brush_b }).unwrap();
    s.dispatch(UiAction::SetColor { rgba: [0.1, 0.8, 0.2, 1.0] }).unwrap();
    for (seq, phase) in [(4, PenPhase::Down), (5, PenPhase::Move), (6, PenPhase::Up)] {
        s.pen(event(&s, seq, phase, 0.5));
    }
    assert_eq!(s.state.brush.preset, pb);
    assert_eq!(s.engine.metrics().committed_strokes, 0);

    s.texture_picture_loaded(&id_b, PictureKind::GrayAlpha, 16, 8, strip_b.clone()).unwrap();
    assert!(s.papers.uploaded_textures.contains(&id_b));
    for index in 0..5u8 {
        let mut filler = vec![index.wrapping_add(1); 4096 * 4096];
        filler[0] = index;
        let filler_id = layer_core::tip_masks::tip_identity(4096, 4096, &filler);
        s.tip_loaded(&filler_id, 4096, 4096, filler.into()).unwrap();
    }
    assert!(!s.papers.uploaded_textures.contains(&id_b));
    assert!(s.renderer_mut().released_assets.contains(&layer_core::AssetId::from(asset_b.as_str())));
    s.texture_picture_loaded(&id_a, PictureKind::Rgba, 16, 8, strip_a.clone()).unwrap();
    for index in 5..10u8 {
        let mut filler = vec![index.wrapping_add(1); 4096 * 4096];
        filler[0] = index;
        let filler_id = layer_core::tip_masks::tip_identity(4096, 4096, &filler);
        s.tip_loaded(&filler_id, 4096, 4096, filler.into()).unwrap();
    }
    assert!(s.papers.uploaded_textures.contains(&id_a));
    assert!(!s.renderer_mut().released_assets.contains(&layer_core::AssetId::from(asset_a.as_str())));

    settle(&mut s);
    assert_eq!(s.engine.metrics().committed_strokes, 1);
    assert_eq!(s.state.brush.preset, brush_b);
    assert!(!s.paint_ready());
    assert!(s.holding_input());
    s.texture_picture_loaded(&id_b, PictureKind::GrayAlpha, 16, 8, strip_b.clone()).unwrap();
    assert!(s.paint_ready());
    settle(&mut s);
    assert!(!s.holding_input() && s.deferred_edits.is_empty());
    assert_eq!(s.engine.metrics().committed_strokes, 2);
    let mut strokes: Vec<(layer_core::StrokeId, layer_render::DabStyle)> = Vec::new();
    for (sid, style, _) in &s.renderer_mut().canvas_batches {
        if strokes.last().is_none_or(|(prev, _)| prev != sid) {
            strokes.push((*sid, style.clone()));
        }
    }
    assert_eq!(strokes.len(), 2);
    let ga = strokes[0].1.grain.as_ref().unwrap();
    let gb = strokes[1].1.grain.as_ref().unwrap();
    assert_eq!(ga.texture.as_ref().map(|a| a.0.as_ref()), Some(asset_a.as_str()));
    assert_eq!(ga.color, Some(layer_core::PictureColor::Picture));
    assert_eq!((ga.repeat_length, ga.start_at_stroke_start), (3.0, true));
    assert!(strokes[0].1.stroke_color.unwrap()[2] > 0.7);
    assert_eq!(gb.texture.as_ref().map(|a| a.0.as_ref()), Some(asset_b.as_str()));
    assert_eq!(gb.color, Some(layer_core::PictureColor::SecondColor));
    assert_eq!((gb.repeat_length, gb.start_at_stroke_start), (7.0, false));
    assert!(strokes[1].1.stroke_color.unwrap()[1] > 0.5);

    let mut failed = setup();
    let req_a = failed.state.requests.iter().find_map(|r| matches!(
        &r.kind,
        HostRequestKind::Paper { request: crate::paper_library::PaperRequest::Load { id } } if id == &id_a
    ).then_some(r.id)).unwrap();
    for (seq, phase) in [(1, PenPhase::Down), (2, PenPhase::Up)] {
        failed.pen(event(&failed, seq, phase, 0.5));
    }
    failed.dispatch(UiAction::SelectBrush { id: brush_b }).unwrap();
    failed.dispatch(UiAction::SetColor { rgba: [0.1, 0.8, 0.2, 1.0] }).unwrap();
    for (seq, phase) in [(3, PenPhase::Down), (4, PenPhase::Up)] {
        failed.pen(event(&failed, seq, phase, 0.5));
    }
    failed.texture_picture_loaded(&id_b, PictureKind::GrayAlpha, 16, 8, strip_b).unwrap();
    failed.dispatch(UiAction::CompleteRequest { id: req_a, error: Some("missing".into()) }).unwrap();
    assert_eq!(
        notice_text(&failed),
        Some(failed.localization().text(MessageId::BRUSH_LIBRARY_TIP_LOAD_FAILED).as_ref())
    );
    settle(&mut failed);
    assert_eq!(failed.engine.metrics().committed_strokes, 1);
    assert!(failed.renderer_mut().canvas_batches.iter().all(|(_, st, _)| {
        st.grain.as_ref().and_then(|g| g.texture.as_ref()).map(|a| a.0.as_ref()) == Some(asset_b.as_str())
    }));
}

#[test]
fn keyboard_redo_behind_paint_stroke_undo_and_layer_action_restores_paint_stroke() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    s.frame(1, 1).unwrap();
    s.renderer_mut().hold_captures = true;
    s.pen(event(&s, 1, PenPhase::Down, 0.5));
    s.pen(event(&s, 2, PenPhase::Up, 0.5));
    s.frame(20_000_000, 20_000_000).unwrap();
    assert!(s.engine.raster_edit_pending());

    invoke(&mut s, CommandId::Undo);
    s.dispatch_user_action(UiAction::Layer {
        action: LayerAction::SelectAllLayers { selected: true },
    })
    .unwrap();
    assert!(!s.command(CommandId::Redo).enabled);

    let redo_reply = s
        .input(UiInput::Key {
            key: "z".into(),
            latin: Some("z".into()),
            pressed: true,
            repeat: false,
            modifiers: Modifiers { command: true, shift: true, ..Modifiers::default() },
            editing: false,
            divider: None,
        })
        .unwrap();
    assert!(redo_reply.handled, "Redo shortcut behind ordinary paint queue must be accepted");

    s.renderer_mut().hold_captures = false;
    settle(&mut s);
    assert!(!s.engine.raster_edit_pending());
    assert_eq!(s.engine.undo_len(), 1, "keyboard Redo behind Paint+Undo+SelectAllLayers must restore stroke A");
    assert_eq!(s.engine.redo_len(), 0, "stroke A must no longer remain in redo");
}

#[test]
fn live_pen_up_goes_ahead_of_queued_layer_select_for_selection_and_other_tools() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let layer_a = s.engine.document().working.occurrence.unwrap();
    let layer_a_id = crate::occurrence_token(layer_a);
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let layer_b = s.engine.document().working.occurrence.unwrap();
    let layer_b_id = crate::occurrence_token(layer_b);
    layer(&mut s, LayerAction::Select { id: layer_a_id, mask: false });
    settle(&mut s);

    invoke(&mut s, CommandId::SelectionBrush);
    let pen_at = |s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, x: f32| {
        let mut e = event(s, seq, phase, 1.0);
        e.surface_position = layer_core::Point { x, y: 100.0 };
        s.pen(e);
    };
    let reply_paint = |s: &mut UiSession<Recorder>, value: u32| {
        let id = s.engine.backend().selection_updates.last().unwrap().id;
        s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
            changed: true,
            request_id: id,
            pixels: std::sync::Arc::new(
                layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![value]).unwrap(),
            ),
        });
    };

    pen_at(&mut s, 1, PenPhase::Down, 100.0);
    pen_at(&mut s, 2, PenPhase::Up, 110.0);
    s.frame(2, 2).unwrap();
    invoke(&mut s, CommandId::SelectionEditing);
    pen_at(&mut s, 3, PenPhase::Down, 140.0);
    s.dispatch_user_action(UiAction::Layer {
        action: LayerAction::Select { id: layer_b_id, mask: false },
    })
    .unwrap();

    reply_paint(&mut s, 0xff00_00ff);
    s.frame(3, 3).unwrap();
    s.frame(4, 4).unwrap();
    assert!(s.painted_selections.has_contact(), "stroke B must be live in painted_selections");
    assert_eq!(s.deferred_edits.len(), 1, "LayerAction::Select must still wait for stroke B");

    pen_at(&mut s, 4, PenPhase::Move, 155.0);
    pen_at(&mut s, 5, PenPhase::Up, 160.0);
    s.frame(5, 5).unwrap();
    assert!(!s.painted_selections.has_contact(), "B's Up must go ahead of waiting LayerAction::Select");
    reply_paint(&mut s, 0x8080_8080);
    s.frame(6, 6).unwrap();
    s.frame(7, 7).unwrap();
    assert!(!s.painted_selections.busy());
    assert!(s.deferred_edits.is_empty());
    assert_eq!(s.engine.document().working.occurrence, Some(layer_b));

    layer(&mut s, LayerAction::Select { id: layer_a_id, mask: false });
    invoke(&mut s, CommandId::Deselect);
    invoke(&mut s, CommandId::SelectionBrush);
    pen_at(&mut s, 6, PenPhase::Down, 100.0);
    pen_at(&mut s, 7, PenPhase::Up, 110.0);
    s.frame(8, 8).unwrap();
    invoke(&mut s, CommandId::RectangleSelect);
    pen_at(&mut s, 8, PenPhase::Down, 80.0);
    s.dispatch_user_action(UiAction::Layer {
        action: LayerAction::Select { id: layer_b_id, mask: false },
    })
    .unwrap();
    reply_paint(&mut s, 0xff00_00ff);
    s.frame(9, 9).unwrap();
    s.frame(10, 10).unwrap();
    assert_eq!(s.deferred_edits.len(), 1, "LayerAction::Select must wait behind live Rectangle contact");
    assert_eq!(s.engine.document().working.occurrence, Some(layer_a));
    pen_at(&mut s, 9, PenPhase::Move, 140.0);
    pen_at(&mut s, 10, PenPhase::Up, 140.0);
    s.frame(11, 11).unwrap();
    assert!(s.deferred_edits.is_empty(), "Rectangle Up must go ahead of waiting LayerAction::Select");
    assert_eq!(s.engine.document().working.occurrence, Some(layer_b));
}

#[test]
fn opacity_slider_drag_finishes_cleanly_after_queued_selection_capture() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let layer_a = s.engine.document().working.occurrence.unwrap();
    let layer_a_id = crate::occurrence_token(layer_a);
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let layer_b = s.engine.document().working.occurrence.unwrap();
    let layer_b_id = crate::occurrence_token(layer_b);
    layer(&mut s, LayerAction::Select { id: layer_a_id, mask: false });
    settle(&mut s);

    invoke(&mut s, CommandId::SelectionBrush);
    let extent = s.engine.document().composition().size;
    let pen_at = |s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, x: f32| {
        let mut e = event(s, seq, phase, 1.0);
        e.surface_position = layer_core::Point { x, y: 100.0 };
        s.pen(e);
    };
    pen_at(&mut s, 1, PenPhase::Down, 100.0);
    pen_at(&mut s, 2, PenPhase::Up, 110.0);
    s.frame(2, 2).unwrap();
    assert!(s.painted_selections.busy(), "selection capture must be pending");

    let opacity_offer = s
        .test_controls()
        .find_action(
            ControlSurface::LayerProperties,
            &UiAction::Effect { action: EffectAction::LayerOpacity { layer: layer_a_id, opacity: 0.0 } },
        )
        .expect("layer opacity offer");
    let cid = UiSession::<Recorder>::test_contact_id(7);
    let gesture = |phase, opacity| UiAction::Effect {
        action: EffectAction::Gesture {
            phase,
            action: Box::new(EffectAction::LayerOpacity { layer: layer_a_id, opacity }),
        },
    };
    s.dispatch_user_action(ControlInput::down(
        opacity_offer,
        cid,
        s.state.phone.turn_generation,
        gesture(ContactPhase::Down, 0.8),
    ))
    .unwrap();
    s.dispatch_user_action(ControlInput::moved(cid, gesture(ContactPhase::Move, 0.4))).unwrap();
    s.dispatch_user_action(ControlInput::up(cid, gesture(ContactPhase::Up, 0.4))).unwrap();
    s.dispatch_user_action(UiAction::Layer {
        action: LayerAction::Select { id: layer_b_id, mask: false },
    })
    .unwrap();
    assert!(s.deferred_edits.len() >= 4, "opacity gesture and follow-up must wait for selection capture");

    let id = s.engine.backend().selection_updates.last().unwrap().id;
    let words = vec![u32::MAX; (extent[0].div_ceil(4) * extent[1]) as usize];
    s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
        changed: true,
        request_id: id,
        pixels: Arc::new(layer_core::SelectionPixels::bytes(extent, [0, 0, extent[0], extent[1]], words).unwrap()),
    });
    settle(&mut s);

    assert!(s.effect_gesture.is_none(), "opacity slider gesture must finish instead of deadlocking on its own Down");
    assert!(s.deferred_edits.is_empty(), "queued opacity tail and follow-up LayerAction::Select must drain");
    assert!(
        (s.engine.document().artwork.occurrences.get(layer_a).unwrap().opacity - 0.4).abs() < 1e-4,
        "opacity drag must apply to layer A"
    );
    assert_eq!(s.engine.document().working.occurrence, Some(layer_b), "later command after opacity drag must run");
}

#[test]
fn fill_up_goes_ahead_of_queued_layer_select_after_selection_capture() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let layer_a = s.engine.document().working.occurrence.unwrap();
    let layer_a_id = crate::occurrence_token(layer_a);
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let layer_b = s.engine.document().working.occurrence.unwrap();
    let layer_b_id = crate::occurrence_token(layer_b);
    layer(&mut s, LayerAction::Select { id: layer_a_id, mask: false });
    settle(&mut s);

    let extent = s.engine.document().composition().size;
    let [a, b, c, d, tx, ty] = s.camera().document_to_surface();
    let doc_point = layer_core::Point {
        x: (extent[0] as f32 * 0.5).floor() + 0.5,
        y: (extent[1] as f32 * 0.5).floor() + 0.5,
    };
    let surface_seed = layer_core::Point {
        x: a * doc_point.x + c * doc_point.y + tx,
        y: b * doc_point.x + d * doc_point.y + ty,
    };
    let pen_seed = |s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase| {
        let mut e = event(s, seq, phase, 1.0);
        e.surface_position = surface_seed;
        s.pen(e);
    };

    invoke(&mut s, CommandId::SelectionBrush);
    pen_seed(&mut s, 1, PenPhase::Down);
    pen_seed(&mut s, 2, PenPhase::Up);
    s.frame(2, 2).unwrap();
    assert!(s.painted_selections.busy());

    invoke(&mut s, CommandId::Fill);
    pen_seed(&mut s, 3, PenPhase::Down);
    s.dispatch_user_action(UiAction::Layer {
        action: LayerAction::Select { id: layer_b_id, mask: false },
    })
    .unwrap();

    let id = s.engine.backend().selection_updates.last().unwrap().id;
    let words = vec![u32::MAX; (extent[0].div_ceil(4) * extent[1]) as usize];
    s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
        changed: true,
        request_id: id,
        pixels: Arc::new(layer_core::SelectionPixels::bytes(extent, [0, 0, extent[0], extent[1]], words.clone()).unwrap()),
    });
    s.frame(3, 3).unwrap();
    s.frame(4, 4).unwrap();
    assert!(s.region_tools.publishing_edit(), "Fill Down must start a live Fill gesture");
    assert_eq!(s.deferred_edits.len(), 1, "LayerAction::Select must wait behind live Fill gesture");
    assert_eq!(s.engine.document().working.occurrence, Some(layer_a));

    let fill_req = s.renderer_mut().region_requests.last().expect("Fill region request").request_id;
    s.renderer_mut().region_reply = Some(layer_render::RegionResult {
        next: None,
        translucent_seed: false,
        colour_on_solid: false,
        gaps: None,
        underfill: None,
        request_id: fill_req,
        tonal_sample: None,
        pixels: Arc::new(layer_core::SelectionPixels::bytes(extent, [0, 0, extent[0], extent[1]], words).unwrap()),
        placement: layer_core::Affine::IDENTITY,
    });
    s.frame(5, 5).unwrap();
    assert!(s.region_tools.publishing_edit(), "Fill preview waits for Up before committing");

    let checkpoint_before_up = s.engine.checkpoint();
    pen_seed(&mut s, 4, PenPhase::Up);
    settle(&mut s);
    assert!(!s.region_tools.publishing_edit(), "Fill Up must jump ahead of Select and commit the Fill");
    assert_ne!(s.engine.checkpoint(), checkpoint_before_up, "Fill must commit to layer A");
    assert!(s.deferred_edits.is_empty(), "queued LayerAction::Select must drain after Fill commits");
    assert_eq!(s.engine.document().working.occurrence, Some(layer_b));
}

#[test]
fn held_stroke_uses_direct_input_budget_and_notifies_when_exceeded() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    invoke(&mut s, CommandId::SelectionBrush);
    let pen_at = |s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, x: f32| {
        let mut e = event(s, seq, phase, 1.0);
        e.surface_position = layer_core::Point { x, y: 100.0 };
        s.pen(e);
    };
    let reply_paint = |s: &mut UiSession<Recorder>, value: u32| {
        let id = s.engine.backend().selection_updates.last().unwrap().id;
        s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
            changed: true,
            request_id: id,
            pixels: std::sync::Arc::new(
                layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![value]).unwrap(),
            ),
        });
    };

    pen_at(&mut s, 1, PenPhase::Down, 100.0);
    pen_at(&mut s, 2, PenPhase::Up, 110.0);
    s.frame(2, 2).unwrap();
    invoke(&mut s, CommandId::SelectionEditing);

    pen_at(&mut s, 3, PenPhase::Down, 120.0);
    for seq in 4..5002u64 {
        pen_at(&mut s, seq, PenPhase::Move, 120.0 + (seq % 40) as f32);
    }
    pen_at(&mut s, 5002, PenPhase::Up, 160.0);
    assert!(s.holding_input(), "5000-sample held stroke B must remain queued behind A");
    assert_eq!(notice_text(&s), None);

    reply_paint(&mut s, 0xff00_00ff);
    s.frame(3, 3).unwrap();
    s.frame(4, 4).unwrap();
    assert!(s.painted_selections.busy(), "stroke B must start painting after A finishes");
    reply_paint(&mut s, 0x8080_8080);
    s.frame(5, 5).unwrap();
    assert!(!s.painted_selections.busy());
    assert_eq!(s.engine.undo_len(), 2, "both A and 5000-sample held stroke B must commit");

    let mut held = held_session();
    held.pen(fixed_event(&held, 1, PenPhase::Down));
    for seq in 2..=131_073u64 {
        held.pen(fixed_event(&held, seq, PenPhase::Move));
    }
    assert!(held.holding_input() && held.deferred_edits.len() == HELD_SAMPLES);
    assert_eq!(held.notice_message(), Some(MessageId::COMMON_STROKE_INPUT_LIMIT));
    assert_eq!(
        notice_text(&held),
        Some(held.localization().text(MessageId::COMMON_STROKE_INPUT_LIMIT).as_ref()),
        "user must be told when held stroke exceeds the input limit"
    );
    held.pen(fixed_event(&held, 131_074, PenPhase::Up));
    held.renderer_mut().painting_unready = false;
    settle(&mut held);
    assert!(!held.holding_input() && held.deferred_edits.is_empty());
    assert_eq!(held.engine.metrics().committed_strokes, 1);
}

fn fixed_event(session: &UiSession<Recorder>, sequence: u64, phase: PenPhase) -> PenEvent {
    PenEvent {
        surface_position: layer_core::Point { x: 200.0, y: 300.0 },
        ..event(session, sequence, phase, 0.5)
    }
}

fn fixed_contact_sample(s: &mut UiSession<Recorder>, sequence: u64, phase: PenPhase) {
    let event = fixed_event(s, sequence, phase);
    let contact_phase = match phase {
        PenPhase::Down => ContactPhase::Down,
        PenPhase::Up => ContactPhase::Up,
        PenPhase::Cancel => ContactPhase::Cancel,
        _ => ContactPhase::Move,
    };
    let reply = s
        .input(UiInput::Pointer {
            id: event.device_id,
            phase: contact_phase,
            kind: PointerKind::Pen,
            button: PointerButton::Primary,
            position: [event.surface_position.x, event.surface_position.y],
            time_ns: event.timestamp_ns,
        })
        .unwrap();
    if reply.paint {
        s.pen(event);
    }
}

#[test]
fn held_per_contact_allowance_preserves_earlier_contact_and_undo_order() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    s.pen(fixed_event(&s, 1, PenPhase::Down));
    s.pen(fixed_event(&s, 2, PenPhase::Up));
    settle(&mut s);
    assert_eq!(s.engine.undo_len(), 1);
    let after_first = s.engine.checkpoint();

    s.renderer_mut().painting_unready = true;
    s.pen(fixed_event(&s, 10, PenPhase::Down));
    s.pen(fixed_event(&s, 11, PenPhase::Up));
    invoke(&mut s, CommandId::Undo);

    s.pen(fixed_event(&s, 100, PenPhase::Down));
    for seq in 101..100 + (HELD_SAMPLES - 2) as u64 {
        s.pen(fixed_event(&s, seq, PenPhase::Move));
    }
    for c in 0..25u64 {
        let mut corr = fixed_event(&s, 101 + c, PenPhase::Move);
        corr.flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0);
        s.pen(corr);
    }
    s.pen(fixed_event(&s, 100 + (HELD_SAMPLES - 2) as u64, PenPhase::Up));

    assert_eq!(notice_text(&s), None, "each contact fits within the per-contact real-sample allowance");
    assert!(
        matches!(&s.deferred_edits.front().unwrap().input, EditInput::Pen { event, .. } if event.sequence == 10),
        "first held contact must remain at the front instead of being discarded"
    );

    s.renderer_mut().painting_unready = false;
    settle(&mut s);
    assert!(s.deferred_edits.is_empty());
    assert_eq!(s.engine.undo_len(), 2, "Undo must reverse the first held contact, not the earlier committed edit");
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.checkpoint(), after_first);
}

#[test]
fn held_over_budget_contact_keeps_prefix_without_disturbing_earlier_contacts_or_undo() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    s.pen(fixed_event(&s, 1, PenPhase::Down));
    s.pen(fixed_event(&s, 2, PenPhase::Up));
    settle(&mut s);
    let after_first = s.engine.checkpoint();

    s.renderer_mut().painting_unready = true;
    s.pen(fixed_event(&s, 10, PenPhase::Down));
    s.pen(fixed_event(&s, 11, PenPhase::Up));
    invoke(&mut s, CommandId::Undo);

    s.pen(fixed_event(&s, 100, PenPhase::Down));
    for seq in 101..101 + HELD_SAMPLES as u64 + 5 {
        s.pen(fixed_event(&s, seq, PenPhase::Move));
    }
    assert_eq!(s.notice_message(), Some(MessageId::COMMON_STROKE_INPUT_LIMIT));
    assert_eq!(
        notice_text(&s),
        Some(s.localization().text(MessageId::COMMON_STROKE_INPUT_LIMIT).as_ref()),
    );
    assert!(s.discarded_contacts.contains(&1));
    assert!(
        matches!(&s.deferred_edits.front().unwrap().input, EditInput::Pen { event, .. } if event.sequence == 10),
        "over-budget second contact must not evict the first contact"
    );
    assert_eq!(s.deferred_edits.len(), 2 + 1 + HELD_SAMPLES);

    s.pen(fixed_event(&s, 101 + HELD_SAMPLES as u64 + 5, PenPhase::Up));
    assert!(s.discarded_contacts.is_empty());

    s.renderer_mut().painting_unready = false;
    settle(&mut s);
    assert!(s.deferred_edits.is_empty());
    assert_eq!(s.engine.undo_len(), 2, "kept prefix of contact 2 must commit while Undo reverses contact 1");
    assert!(s.engine.undo().unwrap());
    assert_eq!(s.engine.checkpoint(), after_first);
}

#[test]
fn document_switch_counts_paired_sample_once_and_keeps_earlier_strokes_and_prefix() {
    let (mut outgoing, mut incoming) = (session(Platform::Gtk), session(Platform::Gtk));
    outgoing.frame(1, 1).unwrap();
    incoming.frame(1, 1).unwrap();
    incoming.park_document().unwrap();
    let switch = outgoing.prepare_document_switch().unwrap();

    fixed_contact_sample(&mut outgoing, 1, PenPhase::Down);
    fixed_contact_sample(&mut outgoing, 2, PenPhase::Up);
    fixed_contact_sample(&mut outgoing, 10, PenPhase::Down);
    for seq in 11..10 + 65_537u64 {
        fixed_contact_sample(&mut outgoing, seq, PenPhase::Move);
    }
    assert_eq!(notice_text(&outgoing), None, "65,537 paired samples must not hit the 131,072 contact limit");
    assert_eq!(outgoing.switch_contacts.held.len(), (2 + 65_537) * 2);

    for seq in 10 + 65_537u64..11 + HELD_SAMPLES as u64 + 10 {
        fixed_contact_sample(&mut outgoing, seq, PenPhase::Move);
    }
    assert_eq!(outgoing.notice_message(), Some(MessageId::COMMON_STROKE_INPUT_LIMIT));
    assert_eq!(
        notice_text(&outgoing),
        Some(outgoing.localization().text(MessageId::COMMON_STROKE_INPUT_LIMIT).as_ref()),
    );
    assert_eq!(outgoing.switch_contacts.held.len(), (2 + HELD_SAMPLES) * 2);
    let mut prev_pointer = false;
    for (_, entry) in &outgoing.switch_contacts.held {
        match entry {
            SwitchInput::Pointer(_, _) => prev_pointer = true,
            SwitchInput::Pen(_) => {
                assert!(prev_pointer, "every held Pen event must follow its paired Pointer event");
                prev_pointer = false;
            }
        }
    }
    fixed_contact_sample(&mut outgoing, 11 + HELD_SAMPLES as u64 + 10, PenPhase::Up);

    outgoing.park_document().unwrap();
    incoming.inherit_window_state(&outgoing).unwrap();
    incoming.replace_renderer(Recorder::default()).unwrap();
    drop(switch);
    settle(&mut incoming);
    assert_eq!(incoming.engine.metrics().committed_strokes, 2);
}

#[test]
fn direct_ring_overflow_caps_at_contact_budget_without_unbounded_queue_growth() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    s.pen(fixed_event(&s, 1, PenPhase::Down));
    for seq in 2..=HELD_SAMPLES as u64 + 128 {
        s.pen(fixed_event(&s, seq, PenPhase::Move));
    }
    assert_eq!(s.deferred_edits.len(), HELD_SAMPLES - 8_192);
    assert!(s.discarded_contacts.contains(&1));
    assert_eq!(s.notice_message(), Some(MessageId::COMMON_STROKE_INPUT_LIMIT));
    assert_eq!(
        notice_text(&s),
        Some(s.localization().text(MessageId::COMMON_STROKE_INPUT_LIMIT).as_ref()),
    );
    s.pen(fixed_event(&s, HELD_SAMPLES as u64 + 129, PenPhase::Up));
    assert!(s.discarded_contacts.is_empty());
    settle(&mut s);
    assert!(s.deferred_edits.is_empty());
    assert_eq!(s.engine.metrics().committed_strokes, 1);
}

#[test]
fn held_queue_storage_overflow_refuses_only_incoming_contact_with_truthful_notice_and_spends_retired_undo() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    s.pen(fixed_event(&s, 1, PenPhase::Down));
    s.pen(fixed_event(&s, 2, PenPhase::Up));
    settle(&mut s);

    s.renderer_mut().painting_unready = true;
    s.pen(fixed_event(&s, 10, PenPhase::Down));
    s.pen(fixed_event(&s, 11, PenPhase::Up));
    invoke(&mut s, CommandId::Undo);
    let mut seq = 100u64;
    s.pen(fixed_event(&s, seq, PenPhase::Down));
    seq += 1;
    for _ in 0..(HELD_SAMPLES - 4) {
        s.pen(fixed_event(&s, seq, PenPhase::Move));
        seq += 1;
    }
    s.pen(fixed_event(&s, seq, PenPhase::Up));
    seq += 1;
    s.pen(fixed_event(&s, seq, PenPhase::Down));
    seq += 1;
    for _ in 0..(HELD_SAMPLES - 2) {
        s.pen(fixed_event(&s, seq, PenPhase::Move));
        seq += 1;
    }
    s.pen(fixed_event(&s, seq, PenPhase::Up));
    seq += 1;
    assert_eq!(notice_text(&s), None);

    s.pen(fixed_event(&s, seq, PenPhase::Down));
    s.pen(fixed_event(&s, seq + 1, PenPhase::Move));
    s.pen(fixed_event(&s, seq + 2, PenPhase::Up));
    assert_eq!(s.deferred_edits.len(), HELD_SAMPLES * 2 + 1);
    assert!(
        matches!(&s.deferred_edits.front().unwrap().input, EditInput::Pen { event, .. } if event.sequence == 10),
        "queue storage overflow must preserve the earliest admitted contact"
    );
    assert!(matches!(
        &s.deferred_edits[2].input,
        EditInput::Action(UiAction::Invoke { command: CommandId::Undo })
    ));
    assert_eq!(s.notice_message(), Some(MessageId::COMMANDS_WAIT_FOR_CURRENT_EDIT));
    assert_eq!(
        notice_text(&s),
        Some(s.localization().text(MessageId::COMMANDS_WAIT_FOR_CURRENT_EDIT).as_ref()),
        "refused contact with no kept paint must not claim the paint was kept"
    );
    assert!(s.discarded_contacts.is_empty());

    let mut retired = session(Platform::Gtk);
    retired.frame(1, 1).unwrap();
    retired.pen(fixed_event(&retired, 1, PenPhase::Down));
    retired.pen(fixed_event(&retired, 2, PenPhase::Up));
    settle(&mut retired);
    let retired_after_first = retired.engine.checkpoint();
    retired.renderer_mut().painting_unready = true;
    retired.pen(fixed_event(&retired, 10, PenPhase::Down));
    retired.pen(fixed_event(&retired, 11, PenPhase::Up));
    invoke(&mut retired, CommandId::Undo);
    retired.renderer_mut().brush_unavailable = true;
    retired.renderer_mut().painting_unready = false;
    settle(&mut retired);
    assert!(retired.deferred_edits.is_empty());
    assert_eq!(retired.engine.undo_len(), 1, "retiring a held contact must spend its queued Undo");
    assert_eq!(retired.engine.checkpoint(), retired_after_first);
}

#[test]
fn queued_save_as_between_strokes_saves_first_stroke_only_and_draws_second_after() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let target = s.engine.document().working.target.unwrap();
    let SourceTarget::Paint(paint) = target else { panic!("paint target") };
    let empty_root = s.engine.document().target_raster(target).unwrap().identity();
    let save_requests = |s: &UiSession<Recorder>| {
        s.state
            .requests
            .iter()
            .filter_map(|r| {
                matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } })
                    .then_some(r.id)
            })
            .collect::<Vec<_>>()
    };

    pen_at(&mut s, 1, PenPhase::Down, [200., 300.]);
    pen_at(&mut s, 2, PenPhase::Up, [200., 300.]);
    s.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs }).unwrap();
    pen_at(&mut s, 3, PenPhase::Down, [420., 300.]);
    pen_at(&mut s, 4, PenPhase::Up, [420., 300.]);

    settle(&mut s);
    let ids = save_requests(&s);
    assert_eq!(ids.len(), 1, "Save As queued ahead of stroke B must emit one save request");
    assert_eq!(notice_text(&s), None);
    assert_eq!(s.engine.metrics().committed_strokes, 1, "only stroke A must be committed before Save As");
    assert!(s.holding_input(), "stroke B must wait behind Save As");

    let after_a_root = s.engine.document().target_raster(target).unwrap().identity();
    assert_ne!(after_a_root, empty_root);
    let project = s.capture_project_save(ids[0]).unwrap();
    let saved_root = project.artwork.paint.get(paint).unwrap().raster.identity();
    assert_eq!(saved_root, after_a_root, "saved project must hold stroke A and not stroke B");
    assert_eq!(project.checkpoint.edit_checkpoint, s.engine.checkpoint());
    let dabs_before_b = s.renderer_mut().recorded_dabs.len();

    let fp = crate::DestinationFingerprint::read(&b"after-a"[..]).unwrap();
    let location = DocumentLocation { uri: "file:///after-a.capy".into(), name: "after-a.capy".into() };
    s.complete_save(ids[0], Some(crate::Place::Outside(location)), crate::FileOutcome::Verified(fp), None).unwrap();
    settle(&mut s);
    assert!(s.deferred_edits.is_empty());
    assert_eq!(s.engine.metrics().committed_strokes, 2, "stroke B must draw and commit after Save As completes");
    assert!(s.renderer_mut().recorded_dabs.len() > dabs_before_b);
    assert_ne!(s.engine.document().target_raster(target).unwrap().identity(), saved_root);
    assert!(save_requests(&s).is_empty(), "completed save request clears without emitting another");
}

#[test]
fn queued_export_between_strokes_exports_first_stroke_only_and_draws_second_after() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    let target = s.engine.document().working.target.unwrap();
    let SourceTarget::Paint(paint) = target else { panic!("paint target") };
    let empty_root = s.engine.document().target_raster(target).unwrap().identity();
    let export_requests = |s: &UiSession<Recorder>| {
        s.state
            .requests
            .iter()
            .filter_map(|r| {
                matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Export { .. } })
                    .then_some(r.id)
            })
            .collect::<Vec<_>>()
    };

    pen_at(&mut s, 1, PenPhase::Down, [200., 300.]);
    pen_at(&mut s, 2, PenPhase::Up, [200., 300.]);
    s.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
    pen_at(&mut s, 3, PenPhase::Down, [420., 300.]);
    pen_at(&mut s, 4, PenPhase::Up, [420., 300.]);

    settle(&mut s);
    let ids = export_requests(&s);
    assert_eq!(ids.len(), 1, "Export queued ahead of stroke B must emit one export request");
    assert_eq!(notice_text(&s), None);
    assert_eq!(s.engine.metrics().committed_strokes, 1, "only stroke A must be committed before Export");
    assert!(s.holding_input(), "stroke B must wait behind Export");

    let after_a_root = s.engine.document().target_raster(target).unwrap().identity();
    assert_ne!(after_a_root, empty_root);
    let exported = s.capture_project_export(ids[0]).unwrap();
    let exported_root = exported.capture.artwork.paint.get(paint).unwrap().raster.identity();
    assert_eq!(exported_root, after_a_root, "exported project must hold stroke A and not stroke B");
    let dabs_before_b = s.renderer_mut().recorded_dabs.len();

    s.complete_document_request(ids[0], Ok(true)).unwrap();
    settle(&mut s);
    assert!(s.deferred_edits.is_empty());
    assert_eq!(s.engine.metrics().committed_strokes, 2, "stroke B must draw and commit after Export completes");
    assert!(s.renderer_mut().recorded_dabs.len() > dabs_before_b);
    assert_ne!(s.engine.document().target_raster(target).unwrap().identity(), exported_root);
    assert!(export_requests(&s).is_empty());
}

#[test]
fn retiring_unready_brush_contact_drops_trailing_correction_and_spends_undo() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    s.pen(fixed_event(&s, 1, PenPhase::Down));
    s.pen(fixed_event(&s, 2, PenPhase::Up));
    settle(&mut s);
    assert_eq!(s.engine.undo_len(), 1);
    let after_a = s.engine.checkpoint();

    s.renderer_mut().painting_unready = true;
    s.pen(fixed_event(&s, 10, PenPhase::Down));
    let up = PenEvent {
        flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
        ..fixed_event(&s, 11, PenPhase::Up)
    };
    s.pen(up);
    invoke(&mut s, CommandId::Undo);
    s.pen(PenEvent {
        pressure: 0.8,
        flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0),
        ..up
    });

    s.renderer_mut().brush_unavailable = true;
    s.renderer_mut().painting_unready = false;
    settle(&mut s);
    assert!(s.deferred_edits.is_empty());
    assert_eq!(s.engine.undo_len(), 1, "B's late correction must retire with B so B's Undo is spent");
    assert_eq!(s.engine.checkpoint(), after_a);

    let mut next = session(Platform::Gtk);
    next.frame(1, 1).unwrap();
    next.pen(fixed_event(&next, 1, PenPhase::Down));
    next.pen(fixed_event(&next, 2, PenPhase::Up));
    settle(&mut next);
    let after_first = next.engine.checkpoint();

    let pb = layer_core::DefaultBrushPreset::Paintbrush as u32;
    let pencil = layer_core::DefaultBrushPreset::Pencil as u32;
    let tip_pixels: Arc<[u8]> = vec![220u8; 16 * 16].into();
    let tip_id = layer_core::tip_masks::tip_identity(16, 16, &tip_pixels);
    let tip_asset = layer_core::tip_masks::tip_asset_id(&tip_id);
    next.try_mutate_session(|m| {
        m.tools.set_tip(pb, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTip::image(tip_asset.clone()))
    })
    .unwrap();
    next.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    next.pen(fixed_event(&next, 10, PenPhase::Down));
    let up_b = PenEvent {
        flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
        ..fixed_event(&next, 11, PenPhase::Up)
    };
    next.pen(up_b);
    invoke(&mut next, CommandId::Undo);
    next.pen(PenEvent {
        pressure: 0.8,
        flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0),
        ..up_b
    });
    next.dispatch(UiAction::SelectBrush { id: pencil }).unwrap();
    next.pen(fixed_event(&next, 20, PenPhase::Down));
    let up_c = PenEvent {
        flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
        ..fixed_event(&next, 21, PenPhase::Up)
    };
    next.pen(up_c);
    next.pen(PenEvent {
        pressure: 0.9,
        flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0),
        ..up_c
    });

    let tip_req = next
        .state
        .requests
        .iter()
        .find_map(|r| {
            matches!(&r.kind, HostRequestKind::Paper { request: crate::paper_library::PaperRequest::LoadTip { id } } if id == &tip_id)
                .then_some(r.id)
        })
        .unwrap();
    next.dispatch(UiAction::CompleteRequest { id: tip_req, error: Some("missing".into()) }).unwrap();
    settle(&mut next);
    assert!(next.deferred_edits.is_empty());
    assert_eq!(next.engine.undo_len(), 2, "C on the same device must survive past B's retirement");
    assert!(next.engine.undo().unwrap());
    assert_eq!(next.engine.checkpoint(), after_first);
}

#[test]
fn refused_wet_capture_contact_drops_trailing_correction_and_spends_undo() {
    let mut s = session(Platform::Gtk);
    s.renderer_mut().wet.restores = Some(Vec::new());
    s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
    let target = s.engine.document().working.target.unwrap();
    let mut now = 16_000_000u64;
    let mut step = |s: &mut UiSession<Recorder>| {
        now += 16_000_000;
        s.frame(now, now).unwrap();
    };
    step(&mut s);
    for (sequence, phase, point) in [(1, PenPhase::Down, [100., 100.]), (2, PenPhase::Move, [200., 200.]), (3, PenPhase::Up, [200., 200.])] {
        pen_at(&mut s, sequence, phase, point);
        step(&mut s);
    }
    for _ in 0..33 { step(&mut s); }
    assert_eq!(s.engine.undo_len(), 1);
    let after_a = s.engine.checkpoint();
    for (sequence, phase, point) in [(4, PenPhase::Down, [300., 100.]), (5, PenPhase::Move, [400., 200.]), (6, PenPhase::Up, [400., 200.])] {
        pen_at(&mut s, sequence, phase, point);
        step(&mut s);
    }
    for _ in 0..33 { step(&mut s); }
    assert_eq!(s.engine.undo_len(), 2);

    invoke(&mut s, CommandId::Undo);
    for _ in 0..10 {
        if s.engine.undo_len() == 1 { break; }
        step(&mut s);
    }
    assert_eq!(s.engine.undo_len(), 1);
    assert_eq!(s.engine.checkpoint(), after_a);
    assert!(s.engine.is_wet(), "rewound watercolor wash awaits restore receipt");
    let restored = s.engine.document().target_raster(target).unwrap().identity();

    invoke(&mut s, CommandId::Fill);
    let down = PenEvent {
        flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
        ..fixed_event(&s, 20, PenPhase::Down)
    };
    let up = PenEvent {
        flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
        ..fixed_event(&s, 21, PenPhase::Up)
    };
    s.pen(down);
    s.pen(up);
    invoke(&mut s, CommandId::Undo);
    s.pen(PenEvent {
        pressure: 0.85,
        flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::CORRECTION.0),
        ..up
    });
    assert!(s.renderer_mut().region_requests.is_empty(), "Fill tap waits for the wet restore");

    s.renderer_mut()
        .wet
        .restores
        .as_mut()
        .unwrap()
        .push(layer_render::WetRestore { target, revision: restored, wash: Err(()) });
    for _ in 0..10 { step(&mut s); }
    assert!(s.deferred_edits.is_empty(), "refused wet-capture contact, its trailing correction, and its Undo must clear");
    assert!(s.renderer_mut().region_requests.is_empty(), "refused Fill tap must not issue a region request");
    assert_eq!(s.engine.undo_len(), 1, "refused wet capture must spend its queued Undo instead of undoing A");
    assert_eq!(s.engine.checkpoint(), after_a);
}

#[test]
fn provisional_display_keeps_pending_stroke_when_undo_stands_behind_held_selection_paint() {
    for hold_in_deferred in [true, false] {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        s.frame(1, 1).unwrap();
        s.renderer_mut().hold_captures = true;
        s.pen(event(&s, 1, PenPhase::Down, 0.5));
        s.pen(event(&s, 2, PenPhase::Up, 0.5));
        s.frame(20_000_000, 20_000_000).unwrap();
        assert!(s.engine.raster_edit_pending());
        let s1_id = s.engine.stamp_display_chain().1;
        assert!(s1_id.is_some());

        invoke(&mut s, CommandId::SelectionBrush);
        let mut first_sel_id = None;
        if hold_in_deferred {
            s.pen(event(&s, 20, PenPhase::Down, 0.5));
            s.pen(event(&s, 21, PenPhase::Up, 0.5));
            s.frame(25_000_000, 25_000_000).unwrap();
            first_sel_id = s.engine.backend().selection_updates.last().filter(|u| u.finish).map(|u| u.id);
            assert!(first_sel_id.is_some());
            invoke(&mut s, CommandId::SelectionEditing);
        }
        s.pen(event(&s, 3, PenPhase::Down, 0.5));
        s.pen(event(&s, 4, PenPhase::Move, 0.5));
        s.pen(event(&s, 5, PenPhase::Up, 0.5));
        if hold_in_deferred {
            assert!(s.holding_input(), "Paint selection stroke must be held in deferred_edits");
        } else {
            assert!(s.painted_selections.busy(), "Paint selection stroke must be active in painted_selections even with pending backing");
        }

        invoke(&mut s, CommandId::Undo);
        assert!(
            s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled,
            "hold_in_deferred={hold_in_deferred}: Redo must stay off while a selection paint stroke waits"
        );
        invoke(&mut s, CommandId::Redo);
        assert!(
            !s.command(CommandId::Redo).enabled,
            "hold_in_deferred={hold_in_deferred}: disabled Redo behind a waiting selection stroke must stay off"
        );

        s.renderer_mut().hold_captures = false;
        let mut now = 40_000_000u64;
        let mut answered = 0u64;
        for _ in 0..20 {
            s.frame(now, now).unwrap();
            now += 16_000_000;
            if let Some(id) = s.engine.backend().selection_updates.last().filter(|u| u.finish).map(|u| u.id)
                && id != answered
                && s.engine.backend().selection_reply.is_none()
            {
                answered = id;
                let changed = Some(id) != first_sel_id;
                s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
                    changed,
                    request_id: id,
                    pixels: std::sync::Arc::new(
                        layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0xff00_00ff]).unwrap(),
                    ),
                });
            }
            if !s.engine.raster_edit_pending() && !s.painted_selections.busy() && s.deferred_edits.is_empty() {
                break;
            }
        }
        assert!(!s.engine.raster_edit_pending());
        assert!(s.deferred_edits.is_empty());
        assert!(s.renderer_mut().stamp_display.is_empty());
        assert_eq!(s.engine.undo_len(), 1, "hold_in_deferred={hold_in_deferred}: Paint stroke must stay committed");
        assert_eq!(s.engine.redo_len(), 1, "hold_in_deferred={hold_in_deferred}: selection stroke must be in redo");
    }
}

#[test]
fn captured_down_keeps_held_preview_across_cancel_and_blocked_delivery() {
    let mut solo_big = session(Platform::Gtk);
    solo_big.frame(1, 1).unwrap();
    solo_big.dispatch(UiAction::SetBrushSize { value: 42. }).unwrap();
    pen_at(&mut solo_big, 1, PenPhase::Down, [160., 160.]);
    pen_at(&mut solo_big, 2, PenPhase::Move, [200., 160.]);
    pen_at(&mut solo_big, 3, PenPhase::Up, [200., 160.]);
    settle(&mut solo_big);
    let expected_big = solo_big.renderer_mut().recorded_dabs.iter().map(|d| d.radii[0]).fold(0.0f32, f32::max);

    let mut solo_small = session(Platform::Gtk);
    solo_small.frame(1, 1).unwrap();
    solo_small.dispatch(UiAction::SetBrushSize { value: 18. }).unwrap();
    pen_at(&mut solo_small, 1, PenPhase::Down, [160., 280.]);
    pen_at(&mut solo_small, 2, PenPhase::Move, [200., 280.]);
    pen_at(&mut solo_small, 3, PenPhase::Up, [200., 280.]);
    settle(&mut solo_small);
    let expected_small = solo_small.renderer_mut().recorded_dabs.iter().map(|d| d.radii[0]).fold(0.0f32, f32::max);
    assert!(expected_big > expected_small * 1.8);

    let mut s = held_session();
    s.dispatch(UiAction::SetBrushSize { value: 18. }).unwrap();
    let size_cid = UiSession::<Recorder>::setting_contact_id(1).unwrap();
    s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(42.), gesture_id: 1 }).unwrap();
    assert_eq!(s.state.brush.diameter, 42.);
    pen_at(&mut s, 1, PenPhase::Down, [160., 160.]);
    pen_at(&mut s, 2, PenPhase::Move, [200., 160.]);
    pen_at(&mut s, 3, PenPhase::Up, [200., 160.]);
    s.dispatch(ControlInput::cancel(size_cid)).unwrap();
    assert_eq!(s.state.brush.diameter, 18.);
    pen_at(&mut s, 4, PenPhase::Down, [160., 280.]);
    pen_at(&mut s, 5, PenPhase::Move, [200., 280.]);
    pen_at(&mut s, 6, PenPhase::Up, [200., 280.]);

    s.renderer_mut().painting_unready = false;
    settle(&mut s);
    assert_eq!(s.engine.metrics().committed_strokes, 2);
    let top_max = s.renderer_mut().recorded_dabs.iter().filter(|d| d.center.y < 220.).map(|d| d.radii[0]).fold(0.0f32, f32::max);
    let bot_max = s.renderer_mut().recorded_dabs.iter().filter(|d| d.center.y > 220.).map(|d| d.radii[0]).fold(0.0f32, f32::max);
    assert!((top_max - expected_big).abs() < 0.05, "first stroke must keep 42 after Cancel: got {top_max}, expected {expected_big}");
    assert!((bot_max - expected_small).abs() < 0.05, "second stroke must use restored 18: got {bot_max}, expected {expected_small}");
}

#[test]
fn independent_brush_and_color_freeze_while_the_other_waits() {
    let mut s = held_session();
    s.dispatch(UiAction::SetBrushSize { value: 18. }).unwrap();
    s.dispatch(UiAction::SetColor { rgba: [1., 0., 0., 1.] }).unwrap();
    let color_tile = s.state.workspace.layout.panels.iter().find_map(|cfg| {
        let PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
        tiles.iter().find(|t| t.control == ToolbarControl::Color).map(|t| BubbleGrab::Tile { panel: cfg.id, tile: t.id })
    }).unwrap();
    for phase in [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up] {
        s.dispatch(UiAction::Bubble { action: BubbleAction::Drag {
            grab: color_tile, phase, position: [400., 400.], viewport: [800., 600.], velocity: None, drop_under: DropSurface::Canvas,
        } }).unwrap();
    }
    let bubble_id = s.bubbles().into_iter().find(|b| b.color.is_some()).unwrap().id;
    let wheel_cid = ContactId::new(8, std::num::NonZeroU64::new(1).unwrap());
    s.dispatch(UiAction::Bubble { action: BubbleAction::Wheel {
        id: bubble_id, phase: ContactPhase::Down, part: ColorWheelPart::Hue, position: [0., 30.], pointer: None, contact: Some(wheel_cid),
    } }).unwrap();
    let wheel_rgb = s.state.colors.definition().linear_in(s.engine.document().composition().color.space).unwrap();
    assert!((wheel_rgb[0] - 1.).abs() > 0.2 || wheel_rgb[1] > 0.2 || wheel_rgb[2] > 0.2);

    pen_at(&mut s, 1, PenPhase::Down, [100., 100.]);
    pen_at(&mut s, 2, PenPhase::Up, [100., 100.]);
    s.dispatch(UiAction::SetBrushSize { value: 48. }).unwrap();
    pen_at(&mut s, 3, PenPhase::Down, [300., 300.]);
    pen_at(&mut s, 4, PenPhase::Up, [300., 300.]);
    s.dispatch(ControlInput::cancel(wheel_cid)).unwrap();
    assert!(s.state.colors.rgba()[0] > 0.9 && s.state.colors.rgba()[1] < 0.1 && s.state.colors.rgba()[2] < 0.1);

    s.renderer_mut().painting_unready = false;
    settle(&mut s);
    assert_eq!(s.engine.metrics().committed_strokes, 2);
    let second: Vec<_> = s.renderer_mut().recorded_dabs.iter().filter(|d| d.center.y > 200.).copied().collect();
    assert!(!second.is_empty());
    let radius = second.iter().map(|d| d.radii[0]).fold(0.0f32, f32::max);
    assert!(radius > 20., "queued Size setter must apply to stroke 2: {radius}");
    for c in 0..3 {
        assert!((second[0].color_rgba_linear[c] - wheel_rgb[c]).abs() < 0.05, "independent wheel must freeze color despite Cancel: got {:?}, expected {:?}", second[0].color_rgba_linear, wheel_rgb);
    }

    let mut s2 = held_session();
    s2.dispatch(UiAction::SetBrushSize { value: 18. }).unwrap();
    s2.dispatch(UiAction::SetColor { rgba: [1., 0., 0., 1.] }).unwrap();
    s2.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    s2.dispatch(UiAction::SetColor { rgba: [0., 0., 1., 1.] }).unwrap();
    s2.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
    let size_cid = UiSession::<Recorder>::setting_contact_id(2).unwrap();
    s2.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(44.), gesture_id: 2 }).unwrap();
    assert_eq!(s2.state.brush.diameter, 44.);
    pen_at(&mut s2, 1, PenPhase::Down, [100., 100.]);
    pen_at(&mut s2, 2, PenPhase::Up, [100., 100.]);
    s2.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    pen_at(&mut s2, 3, PenPhase::Down, [300., 300.]);
    pen_at(&mut s2, 4, PenPhase::Up, [300., 300.]);
    s2.dispatch(ControlInput::cancel(size_cid)).unwrap();
    assert_eq!(s2.state.brush.diameter, 18.);

    s2.renderer_mut().painting_unready = false;
    settle(&mut s2);
    assert_eq!(s2.engine.metrics().committed_strokes, 2);
    let second2: Vec<_> = s2.renderer_mut().recorded_dabs.iter().filter(|d| d.center.y > 200.).copied().collect();
    assert!(!second2.is_empty());
    let radius2 = second2.iter().map(|d| d.radii[0]).fold(0.0f32, f32::max);
    assert!(radius2 > 18., "independent Size slider must freeze 44 despite Cancel: {radius2}");
    assert!(second2[0].color_rgba_linear[2] > 0.9 && second2[0].color_rgba_linear[0] < 0.1, "queued Background switch must color stroke 2 blue: {:?}", second2[0].color_rgba_linear);

    let mut s3 = held_session();
    s3.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    s3.dispatch(UiAction::SetBrushSize { value: 18. }).unwrap();
    s3.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
    let sz_cid = UiSession::<Recorder>::setting_contact_id(10).unwrap();
    s3.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(42.), gesture_id: 10 }).unwrap();
    pen_at(&mut s3, 1, PenPhase::Down, [100., 100.]);
    pen_at(&mut s3, 2, PenPhase::Up, [100., 100.]);
    s3.dispatch(UiAction::SetBrushStrength { value: 0.25 }).unwrap();
    pen_at(&mut s3, 3, PenPhase::Down, [260., 260.]);
    pen_at(&mut s3, 4, PenPhase::Up, [260., 260.]);
    s3.dispatch(ControlInput::cancel(sz_cid)).unwrap();
    assert_eq!(s3.state.brush.diameter, 18.);
    s3.renderer_mut().painting_unready = false;
    settle(&mut s3);
    pen_at(&mut s3, 5, PenPhase::Down, [420., 420.]);
    pen_at(&mut s3, 6, PenPhase::Up, [420., 420.]);
    settle(&mut s3);
    let band = |s: &UiSession<Recorder>, lo: f32, hi: f32| -> (f32, f32) {
        let dabs: Vec<_> = s.engine.backend().recorded_dabs.iter().filter(|d| d.center.y > lo && d.center.y < hi).copied().collect();
        assert!(!dabs.is_empty(), "expected dabs in y=({lo}..{hi})");
        let r = dabs.iter().map(|d| d.radii[0]).fold(0.0f32, f32::max);
        let a = dabs.iter().map(|d| d.flow).fold(0.0f32, f32::max);
        (r, a)
    };
    let (r2, a2) = band(&s3, 200., 340.);
    let (r3, a3) = band(&s3, 360., 500.);
    assert!(r2 > 18. && a2 < 0.4, "stroke 2 must freeze held Size 42 with queued Strength 0.25: r={r2} a={a2}");
    assert!(r3 < 12. && a3 < 0.4, "stroke 3 must use restored Size 18 with Strength 0.25: r={r3} a={a3}");

    let mut s4 = held_session();
    s4.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    s4.dispatch(UiAction::SetBrushSize { value: 18. }).unwrap();
    s4.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
    let st_cid = UiSession::<Recorder>::setting_contact_id(11).unwrap();
    s4.dispatch(UiAction::ToolSettingContact { id: "flow".into(), phase: ContactPhase::Down, value: Some(0.25), gesture_id: 11 }).unwrap();
    pen_at(&mut s4, 1, PenPhase::Down, [100., 100.]);
    pen_at(&mut s4, 2, PenPhase::Up, [100., 100.]);
    s4.dispatch(UiAction::SetBrushSize { value: 42. }).unwrap();
    pen_at(&mut s4, 3, PenPhase::Down, [260., 260.]);
    pen_at(&mut s4, 4, PenPhase::Up, [260., 260.]);
    s4.dispatch(ControlInput::cancel(st_cid)).unwrap();
    s4.renderer_mut().painting_unready = false;
    settle(&mut s4);
    pen_at(&mut s4, 5, PenPhase::Down, [420., 420.]);
    pen_at(&mut s4, 6, PenPhase::Up, [420., 420.]);
    settle(&mut s4);
    let (r2, a2) = band(&s4, 200., 340.);
    let (r3, a3) = band(&s4, 360., 500.);
    assert!(r2 > 18. && a2 < 0.4, "reversed stroke 2 must freeze held Strength 0.25 with queued Size 42: r={r2} a={a2}");
    assert!(r3 > 18. && a3 > 0.7, "reversed stroke 3 must use Size 42 with restored Strength 1.0: r={r3} a={a3}");

    let mut s5 = held_session();
    s5.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    s5.dispatch(UiAction::SetBrushSize { value: 18. }).unwrap();
    s5.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
    s5.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: None, gesture_id: 12 }).unwrap();
    pen_at(&mut s5, 1, PenPhase::Down, [100., 100.]);
    pen_at(&mut s5, 2, PenPhase::Up, [100., 100.]);
    s5.dispatch(UiAction::SetBrushStrength { value: 0.25 }).unwrap();
    pen_at(&mut s5, 3, PenPhase::Down, [260., 260.]);
    pen_at(&mut s5, 4, PenPhase::Up, [260., 260.]);
    s5.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(42.), gesture_id: 12 }).unwrap();
    s5.renderer_mut().painting_unready = false;
    settle(&mut s5);
    pen_at(&mut s5, 5, PenPhase::Down, [420., 420.]);
    pen_at(&mut s5, 6, PenPhase::Up, [420., 420.]);
    settle(&mut s5);
    let (r2, a2) = band(&s5, 200., 340.);
    let (r3, a3) = band(&s5, 360., 500.);
    assert!(r2 < 12. && a2 < 0.4, "valueless Size moved after Down must leave stroke 2 at 18 / 0.25: r={r2} a={a2}");
    assert!(r3 > 18. && a3 < 0.4, "stroke 3 pressed after Move must use 42 / 0.25: r={r3} a={a3}");
}

#[test]
fn captured_down_preserves_transparent_secondary_eraser_finger_live_edit_and_stale_scope() {
    let mut tr = held_session();
    tr.dispatch(UiAction::SetColor { rgba: [0., 1., 0., 1.] }).unwrap();
    tr.dispatch(UiAction::Color { action: ColorAction::ToggleTransparent }).unwrap();
    assert!(tr.state.colors.transparent());
    let color_tile = tr.state.workspace.layout.panels.iter().find_map(|cfg| {
        let PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
        tiles.iter().find(|t| t.control == ToolbarControl::Color).map(|t| BubbleGrab::Tile { panel: cfg.id, tile: t.id })
    }).unwrap();
    for phase in [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up] {
        tr.dispatch(UiAction::Bubble { action: BubbleAction::Drag {
            grab: color_tile, phase, position: [400., 400.], viewport: [800., 600.], velocity: None, drop_under: DropSurface::Canvas,
        } }).unwrap();
    }
    let bubble_id = tr.bubbles().into_iter().find(|b| b.color.is_some()).unwrap().id;
    let wheel_cid = ContactId::new(9, std::num::NonZeroU64::new(1).unwrap());
    tr.dispatch(UiAction::Bubble { action: BubbleAction::Wheel {
        id: bubble_id, phase: ContactPhase::Down, part: ColorWheelPart::Field, position: [10., -10.], pointer: None, contact: Some(wheel_cid),
    } }).unwrap();
    assert!(!tr.state.colors.transparent());
    let wheel_rgb = tr.state.colors.definition().linear_in(tr.engine.document().composition().color.space).unwrap();
    pen_at(&mut tr, 1, PenPhase::Down, [200., 200.]);
    pen_at(&mut tr, 2, PenPhase::Up, [200., 200.]);
    tr.dispatch(ControlInput::cancel(wheel_cid)).unwrap();
    assert!(tr.state.colors.transparent());
    tr.renderer_mut().painting_unready = false;
    settle(&mut tr);
    assert_eq!(tr.engine.metrics().committed_strokes, 1);
    let dab = tr.renderer_mut().recorded_dabs[0];
    assert!(dab.color_rgba_linear[3] > 0.5 && (dab.color_rgba_linear[0] - wheel_rgb[0]).abs() < 0.05);

    let make_sec = || {
        let mut s = session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [1., 0., 0., 1.] }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0., 0., 1., 1.] }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
        let preset = s.state.brush.preset;
        s.try_mutate_session(|m| {
            m.tools.set_override(preset, tool_settings::SECOND_COLOR_SOURCE, f32::from(layer_core::SecondColorSource::ColorPanel as u8), m.localization)?;
            m.tools.set_override(preset, "stamp_secondary_jitter", 1., m.localization)
        }).unwrap();
        s.reconfigure_active_brush().unwrap();
        s
    };
    let mut solo_sec = make_sec();
    pen_at(&mut solo_sec, 1, PenPhase::Down, [200., 200.]);
    pen_at(&mut solo_sec, 2, PenPhase::Up, [200., 200.]);
    settle(&mut solo_sec);
    let expected_sec = solo_sec.renderer_mut().recorded_dabs[0].color_rgba_linear;
    let mut sec = make_sec();
    sec.renderer_mut().painting_unready = true;
    pen_at(&mut sec, 1, PenPhase::Down, [200., 200.]);
    pen_at(&mut sec, 2, PenPhase::Up, [200., 200.]);
    sec.dispatch(UiAction::Color { action: ColorAction::Swap }).unwrap();
    sec.renderer_mut().painting_unready = false;
    settle(&mut sec);
    let got_sec = sec.renderer_mut().recorded_dabs[0].color_rgba_linear;
    for c in 0..4 {
        assert!((got_sec[c] - expected_sec[c]).abs() < 1e-4, "secondary slot must match solo result: got {got_sec:?}, expected {expected_sec:?}");
    }

    let mut er = held_session();
    er.dispatch(UiAction::SetColor { rgba: [1., 0., 0., 1.] }).unwrap();
    let inv = PenEvent { flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::INVERTED.0), ..fixed_event(&er, 1, PenPhase::Down) };
    er.pen(inv);
    er.pen(PenEvent { phase: PenPhase::Up, ..inv });
    er.renderer_mut().painting_unready = false;
    settle(&mut er);
    assert_eq!(er.engine.metrics().committed_strokes, 1);
    assert!(!er.renderer_mut().canvas_batches.is_empty());
    assert!(er.renderer_mut().canvas_batches.iter().all(|(_, style, _)| style.mode == layer_render::DabMode::Erase));

    let mut bor = session(Platform::Gtk);
    bor.frame(1, 1).unwrap();
    bor.input(UiInput::Key { latin: None, key: "e".into(), pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    bor.renderer_mut().painting_unready = true;
    pen_at(&mut bor, 1, PenPhase::Down, [200., 200.]);
    pen_at(&mut bor, 2, PenPhase::Up, [200., 200.]);
    bor.input(UiInput::Key { latin: None, key: "e".into(), pressed: false, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
    bor.renderer_mut().painting_unready = false;
    settle(&mut bor);
    assert_eq!(bor.engine.metrics().committed_strokes, 1);
    assert!(!bor.renderer_mut().canvas_batches.is_empty());
    assert!(bor.renderer_mut().canvas_batches.iter().all(|(_, style, _)| style.mode == layer_render::DabMode::Erase));

    let mut stale = held_session();
    stale.dispatch(UiAction::SetColor { rgba: [1., 0., 0., 1.] }).unwrap();
    let old_scope = ColorContactScope::new(1, stale.color_edit_context(), ColorContactKind::Wheel);
    stale.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    stale.dispatch(UiAction::SetColor { rgba: [0., 0., 1., 1.] }).unwrap();
    pen_at(&mut stale, 1, PenPhase::Down, [100., 100.]);
    pen_at(&mut stale, 2, PenPhase::Up, [100., 100.]);
    stale.dispatch(UiAction::ScopedColorContact {
        scope: old_scope, phase: ContactPhase::Down,
        action: Some(ColorAction::SetSlot { slot: ColorSlot::Foreground, color: layer_core::color::RgbColor::from_linear(layer_core::color::RgbSpace::Srgb, [0., 1., 0., 1.]).unwrap() }),
    }).unwrap();
    pen_at(&mut stale, 3, PenPhase::Down, [300., 300.]);
    pen_at(&mut stale, 4, PenPhase::Up, [300., 300.]);
    stale.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
    stale.renderer_mut().painting_unready = false;
    settle(&mut stale);
    let second_stale = stale.renderer_mut().recorded_dabs.iter().find(|d| d.center.y > 200.).unwrap();
    assert!(second_stale.color_rgba_linear[2] > 0.9 && second_stale.color_rgba_linear[0] < 0.1, "stale scope must not stop freezing Background blue: {:?}", second_stale.color_rgba_linear);

    let mut fg = session(Platform::Gtk);
    fg.frame(1, 1).unwrap();
    fg.dispatch(UiAction::Preferences { action: PreferenceAction::Edit { id: PreferenceId::FingerDrawing, value: PreferenceValue::Choice(2) } }).unwrap();
    fg.renderer_mut().painting_unready = true;
    pen_at(&mut fg, 1, PenPhase::Down, [120., 120.]);
    pen_at(&mut fg, 2, PenPhase::Up, [120., 120.]);
    let fdown = PenEvent { tool: layer_engine::ToolKind::Finger, device_id: 7, ..fixed_event(&fg, 3, PenPhase::Down) };
    fg.pen(fdown);
    fg.pen(PenEvent { phase: PenPhase::Up, ..fdown });
    fg.renderer_mut().painting_unready = false;
    settle(&mut fg);
    assert_eq!(fg.engine.metrics().committed_strokes, 2);

    let mut els = session(Platform::Gtk);
    els.frame(1, 1).unwrap();
    els.dispatch(UiAction::SetBrushSize { value: 18. }).unwrap();
    pen_at(&mut els, 1, PenPhase::Down, [140., 140.]);
    pen_at(&mut els, 2, PenPhase::Move, [180., 140.]);
    pen_at(&mut els, 3, PenPhase::Up, [180., 140.]);
    settle(&mut els);
    els.dispatch(UiAction::Invoke { command: CommandId::EditLastStroke }).unwrap();
    els.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(42.), gesture_id: 1 }).unwrap();
    pen_at(&mut els, 4, PenPhase::Down, [140., 280.]);
    pen_at(&mut els, 5, PenPhase::Move, [180., 280.]);
    pen_at(&mut els, 6, PenPhase::Up, [180., 280.]);
    let mut now = 500_000_000u64;
    for _ in 0..40 {
        els.frame(now, now).unwrap();
        now += 16_000_000;
        if let Some(job) = els.engine.take_live_edit_dab_job() {
            let id = job.id;
            let out = job.run();
            els.engine.complete_live_edit_dab_job(id, out);
        }
        if !els.engine.live_edit_settle_pending() && els.deferred_edits.is_empty() && els.engine.metrics().committed_strokes >= 2 { break; }
    }
    assert_eq!(els.engine.metrics().committed_strokes, 2);
    let second_radius = els.renderer_mut().recorded_dabs.iter().filter(|d| d.center.y > 220.).map(|d| d.radii[0]).fold(0.0f32, f32::max);
    assert!(second_radius > 18., "stroke 2 after Edit Last Stroke live slider must keep captured 42: {second_radius}");

    let mut unavail = held_session();
    let pencil = layer_core::DefaultBrushPreset::Pencil as u32;
    pen_at(&mut unavail, 1, PenPhase::Down, [100., 100.]);
    pen_at(&mut unavail, 2, PenPhase::Up, [100., 100.]);
    unavail.dispatch(UiAction::SelectBrush { id: pencil }).unwrap();
    unavail.renderer_mut().brush_unavailable = true;
    pen_at(&mut unavail, 3, PenPhase::Down, [260., 260.]);
    pen_at(&mut unavail, 4, PenPhase::Up, [260., 260.]);
    assert!(unavail.state.notice.is_none(), "unresolved brush must not reject against outgoing unavailable brush");
    unavail.renderer_mut().brush_unavailable = false;
    unavail.renderer_mut().painting_unready = false;
    settle(&mut unavail);
    assert_eq!(unavail.engine.metrics().committed_strokes, 2);

    let mut ren = held_session();
    ren.configure_workspace_manager(ManagedWorkspace {
        id: "test".into(), name: "Painting".into(), baseline: durable_layout(&ren.state.workspace.layout),
        switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
    }).unwrap();
    ren.dispatch(UiAction::SetBrushSize { value: 18. }).unwrap();
    ren.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
    assert!(ren.has_pending_brush_op());
    let ren_cid = UiSession::<Recorder>::setting_contact_id(3).unwrap();
    ren.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(42.), gesture_id: 3 }).unwrap();
    pen_at(&mut ren, 1, PenPhase::Down, [200., 200.]);
    pen_at(&mut ren, 2, PenPhase::Up, [200., 200.]);
    ren.dispatch(ControlInput::cancel(ren_cid)).unwrap();
    assert_eq!(ren.state.brush.diameter, 18.);
    ren.renderer_mut().painting_unready = false;
    settle(&mut ren);
    let r = ren.renderer_mut().recorded_dabs.iter().map(|d| d.radii[0]).fold(0.0f32, f32::max);
    assert!(r > 18., "pending rename alone must not delay ink freeze: {r}");
    let op = ren.state.requests.iter().rev().find_map(|req| match &req.kind {
        HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
        _ => None,
    }).unwrap();
    let loc = ren.localization().clone();
    let receipt = op.apply(&mut ren.tools.snapshot(), &mut ren.state.tool_slots.clone(), &loc).unwrap();
    ren.apply_accepted_brush_op(None, None, receipt).unwrap();
    assert!(!ren.has_pending_brush_op());
}

#[test]
fn blocked_commands_between_taps_match_unblocked_guides_and_clone_source() {
    let run_symmetry = |command: CommandId, blocked: bool| -> Option<layer_render::DabSymmetry> {
        let mut s = session(Platform::Gtk);
        s.set_viewport([1000., 1000.], [1000, 1000]).unwrap();
        s.frame(1, 1).unwrap();
        invoke(&mut s, CommandId::NewSymmetryRuler);
        invoke(&mut s, CommandId::Brush);
        s.frame(2, 2).unwrap();
        if blocked { s.renderer_mut().painting_unready = true; }
        pen_at(&mut s, 1, PenPhase::Down, [220., 220.]);
        pen_at(&mut s, 2, PenPhase::Up, [220., 220.]);
        if !blocked { settle(&mut s); }
        invoke(&mut s, command);
        pen_at(&mut s, 3, PenPhase::Down, [300., 300.]);
        pen_at(&mut s, 4, PenPhase::Up, [300., 300.]);
        s.renderer_mut().painting_unready = false;
        settle(&mut s);
        assert_eq!(s.engine.metrics().committed_strokes, 2, "{command:?} blocked={blocked}");
        let mut per_stroke: Vec<(layer_core::StrokeId, Option<layer_render::DabSymmetry>)> = Vec::new();
        for (sid, style, _) in &s.renderer_mut().canvas_batches {
            if per_stroke.last().is_none_or(|(prev, _)| prev != sid) {
                per_stroke.push((*sid, style.symmetry));
            }
        }
        assert_eq!(per_stroke.len(), 2, "{command:?} blocked={blocked}");
        assert!(per_stroke[0].1.is_some(), "{command:?} blocked={blocked}: first stroke must be mirrored");
        per_stroke.pop().unwrap().1
    };
    for command in [CommandId::SnapRulers, CommandId::ShowRulers] {
        let direct = run_symmetry(command, false);
        let blocked = run_symmetry(command, true);
        assert_eq!(blocked, direct, "{command:?}: blocked second stroke must match unblocked");
        assert!(blocked.is_none(), "{command:?}: second stroke must not be mirrored");
    }

    let mut ind = session(Platform::Gtk);
    ind.set_viewport([1000., 1000.], [1000, 1000]).unwrap();
    ind.frame(1, 1).unwrap();
    invoke(&mut ind, CommandId::NewSymmetryRuler);
    invoke(&mut ind, CommandId::Brush);
    ind.dispatch(UiAction::SetBrushSize { value: 18. }).unwrap();
    ind.dispatch(UiAction::SetColor { rgba: [1., 0., 0., 1.] }).unwrap();
    let color_tile = ind.state.workspace.layout.panels.iter().find_map(|cfg| {
        let PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
        tiles.iter().find(|t| t.control == ToolbarControl::Color).map(|t| BubbleGrab::Tile { panel: cfg.id, tile: t.id })
    }).unwrap();
    for phase in [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up] {
        ind.dispatch(UiAction::Bubble { action: BubbleAction::Drag {
            grab: color_tile, phase, position: [400., 400.], viewport: [1000., 1000.], velocity: None, drop_under: DropSurface::Canvas,
        } }).unwrap();
    }
    let bubble_id = ind.bubbles().into_iter().find(|b| b.color.is_some()).unwrap().id;
    let wheel_cid = ContactId::new(11, std::num::NonZeroU64::new(1).unwrap());
    ind.dispatch(UiAction::Bubble { action: BubbleAction::Wheel {
        id: bubble_id, phase: ContactPhase::Down, part: ColorWheelPart::Hue, position: [0., 30.], pointer: None, contact: Some(wheel_cid),
    } }).unwrap();
    let wheel_rgb = ind.state.colors.definition().linear_in(ind.engine.document().composition().color.space).unwrap();
    let size_cid = UiSession::<Recorder>::setting_contact_id(9).unwrap();
    ind.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(42.), gesture_id: 9 }).unwrap();
    ind.renderer_mut().painting_unready = true;
    pen_at(&mut ind, 1, PenPhase::Down, [220., 220.]);
    pen_at(&mut ind, 2, PenPhase::Up, [220., 220.]);
    invoke(&mut ind, CommandId::SnapRulers);
    pen_at(&mut ind, 3, PenPhase::Down, [300., 300.]);
    pen_at(&mut ind, 4, PenPhase::Up, [300., 300.]);
    ind.dispatch(ControlInput::cancel(size_cid)).unwrap();
    ind.dispatch(ControlInput::cancel(wheel_cid)).unwrap();
    ind.renderer_mut().painting_unready = false;
    settle(&mut ind);
    let mut ind_strokes: Vec<(layer_core::StrokeId, Option<layer_render::DabSymmetry>, Vec<layer_render::Dab>)> = Vec::new();
    for (sid, style, dabs) in &ind.renderer_mut().canvas_batches {
        if ind_strokes.last().is_none_or(|(prev, _, _)| prev != sid) {
            ind_strokes.push((*sid, style.symmetry, Vec::new()));
        }
        ind_strokes.last_mut().unwrap().2.extend(dabs.iter().copied());
    }
    assert_eq!(ind_strokes.len(), 2);
    assert!(ind_strokes[0].1.is_some(), "first stroke must be mirrored");
    assert!(ind_strokes[1].1.is_none(), "SnapRulers off must apply to second stroke");
    assert!(ind_strokes[1].2[0].radii[0] > 18., "waiting for SnapRulers must not drop frozen Size 42");
    for c in 0..3 {
        assert!((ind_strokes[1].2[0].color_rgba_linear[c] - wheel_rgb[c]).abs() < 0.05, "waiting for SnapRulers must not drop frozen Color");
    }

    let run_clone = |command: CommandId, blocked: bool| -> (layer_render::DabStyle, Option<[f32; 2]>) {
        let mut s = session(Platform::Gtk);
        s.set_viewport([1000., 1000.], [1000, 1000]).unwrap();
        s.frame(1, 1).unwrap();
        pen_at(&mut s, 1, PenPhase::Down, [500., 500.]);
        pen_at(&mut s, 2, PenPhase::Up, [500., 500.]);
        settle(&mut s);
        invoke(&mut s, CommandId::Clone);
        s.frame(3, 3).unwrap();
        s.renderer_mut().canvas_batches.clear();
        if blocked { s.renderer_mut().painting_unready = true; }
        pen_at(&mut s, 10, PenPhase::Down, [220., 220.]);
        pen_at(&mut s, 11, PenPhase::Up, [220., 220.]);
        if !blocked { settle(&mut s); }
        invoke(&mut s, command);
        pen_at(&mut s, 12, PenPhase::Down, [300., 300.]);
        pen_at(&mut s, 13, PenPhase::Up, [300., 300.]);
        s.renderer_mut().painting_unready = false;
        settle(&mut s);
        let mut styles: Vec<(layer_core::StrokeId, layer_render::DabStyle)> = Vec::new();
        for (sid, style, _) in &s.renderer_mut().canvas_batches {
            if styles.last().is_none_or(|(prev, _)| prev != sid) {
                styles.push((*sid, style.clone()));
            }
        }
        assert_eq!(styles.len(), 2, "{command:?} blocked={blocked}");
        (styles.pop().unwrap().1, s.engine.clone_source().offset)
    };
    for command in [
        CommandId::CloneFlipHorizontal,
        CommandId::CloneFlipVertical,
        CommandId::SelectionEditing,
        CommandId::CloneResetOffset,
        CommandId::SnapRulers,
    ] {
        let direct = run_clone(command, false);
        let blocked = run_clone(command, true);
        assert_eq!(blocked.0.retouch, direct.0.retouch, "{command:?}: blocked retouch style must match unblocked");
        assert_eq!(blocked.1, direct.1, "{command:?}: blocked stored clone offset must match unblocked");
    }
}

#[test]
fn captured_brush_assets_preserve_tip_order_pinning_callbacks_and_timeout_after_switch() {
    let pb = layer_core::DefaultBrushPreset::Paintbrush as u32;
    let pencil = layer_core::DefaultBrushPreset::Pencil as u32;
    let tip1_px: Arc<[u8]> = vec![210u8; 16 * 16].into();
    let tip2_px: Arc<[u8]> = vec![140u8; 16 * 16].into();
    let sec_px: Arc<[u8]> = vec![90u8; 16 * 16].into();
    let tip1_id = layer_core::tip_masks::tip_identity(16, 16, &tip1_px);
    let tip2_id = layer_core::tip_masks::tip_identity(16, 16, &tip2_px);
    let sec_id = layer_core::tip_masks::tip_identity(16, 16, &sec_px);
    let tip1_asset = layer_core::tip_masks::tip_asset_id(&tip1_id);
    let tip2_asset = layer_core::tip_masks::tip_asset_id(&tip2_id);
    let sec_asset = layer_core::tip_masks::tip_asset_id(&sec_id);

    let setup_multi = || {
        let mut s = session(Platform::Gtk);
        s.frame(10_000_000, 10_000_000).unwrap();
        s.try_mutate_session(|m| {
            m.tools.set_tip(pb, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTip::Images {
                assets: vec![tip1_asset.clone(), tip2_asset.clone()],
                order: layer_core::BrushTipOrder::Reverse,
                weights: vec![Some(0.3), Some(0.7)],
                colors: Vec::new(),
                slot_ids: Vec::new(),
            })
        }).unwrap();
        s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
        s
    };

    let mut s = setup_multi();
    pen_at(&mut s, 1, PenPhase::Down, [200., 200.]);
    pen_at(&mut s, 2, PenPhase::Move, [240., 200.]);
    pen_at(&mut s, 3, PenPhase::Up, [240., 200.]);
    assert!(s.holding_input());
    let deadline_before = s.brush_asset_hold_deadline();
    assert_eq!(deadline_before, Some(Some(10_000_000 + BRUSH_ASSET_HOLD_TIMEOUT_NS)));

    s.select_brush(pencil).unwrap();
    assert_eq!(s.state.brush.preset, pencil);
    assert_eq!(s.brush_asset_hold_deadline(), deadline_before, "brush switch must preserve original timeout");

    s.tip_loaded(&tip1_id, 16, 16, tip1_px.clone()).unwrap();
    for index in 0..5u8 {
        let mut filler = vec![index.wrapping_add(11); 4096 * 4096];
        filler[0] = index;
        let fid = layer_core::tip_masks::tip_identity(4096, 4096, &filler);
        s.tip_loaded(&fid, 4096, 4096, filler.into()).unwrap();
    }
    assert!(s.papers.uploaded_tips.contains(&tip1_id), "queued brush tip must stay pinned after switch");
    assert!(s.holding_input(), "must still wait for second authored primary tip");

    let ch = s.tip_loaded(&tip2_id, 16, 16, tip2_px.clone()).unwrap();
    assert!(ch.canvas_wake, "tip callback after selection switch must wake canvas");
    settle(&mut s);
    assert_eq!(s.engine.metrics().committed_strokes, 1);
    let expected_tip = layer_core::BrushTip::Masks {
        assets: Arc::from([layer_core::AssetId::from(tip1_asset.as_str()), layer_core::AssetId::from(tip2_asset.as_str())]),
        order: layer_core::BrushTipOrder::Reverse,
    };
    assert_eq!(s.renderer_mut().last_style.as_ref().map(|st| &st.tip), Some(&expected_tip));

    let mut failed = setup_multi();
    let req1 = failed.state.requests.iter().find_map(|r| matches!(
        &r.kind,
        HostRequestKind::Paper { request: crate::paper_library::PaperRequest::LoadTip { id } } if id == &tip1_id
    ).then_some(r.id)).unwrap();
    pen_at(&mut failed, 1, PenPhase::Down, [200., 200.]);
    pen_at(&mut failed, 2, PenPhase::Up, [200., 200.]);
    failed.select_brush(pencil).unwrap();
    failed.dispatch(UiAction::CompleteRequest { id: req1, error: Some("missing".into()) }).unwrap();
    settle(&mut failed);
    assert_eq!(failed.engine.metrics().committed_strokes, 0);
    assert_eq!(notice_text(&failed), Some(failed.localization().text(MessageId::BRUSH_LIBRARY_TIP_LOAD_FAILED).as_ref()));

    let mut second_tip_eraser = session(Platform::Gtk);
    second_tip_eraser.frame(10_000_000, 10_000_000).unwrap();
    second_tip_eraser.try_mutate_session(|m| {
        m.tools.set_override(pb, "second_mode", f32::from(tool_settings::SECOND_MODE_TWO_COLORS), m.localization)?;
        m.tools.set_tip(pb, crate::TipTarget::Second, crate::brush_settings::SavedBrushTip::image(sec_asset.clone()))
    }).unwrap();
    second_tip_eraser.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    let inv = PenEvent { flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::INVERTED.0), ..fixed_event(&second_tip_eraser, 1, PenPhase::Down) };
    second_tip_eraser.pen(inv);
    second_tip_eraser.pen(PenEvent { phase: PenPhase::Up, ..inv });
    settle(&mut second_tip_eraser);
    assert_eq!(second_tip_eraser.engine.metrics().committed_strokes, 1, "inverted eraser must not wait for missing paint-only second tip");
}

#[test]
fn ordinary_press_uses_engine_brush_without_start_while_held_size_carries_one() {
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 12. }).unwrap();
    settle(&mut s);

    let mut big_paint = s.engine.configured_brush().clone();
    big_paint.diameter = 44.;
    s.engine.set_brush(big_paint).unwrap();
    s.engine.backend_mut().canvas_batches.clear();
    pen_at(&mut s, 1, PenPhase::Down, [180., 200.]);
    pen_at(&mut s, 2, PenPhase::Move, [240., 200.]);
    pen_at(&mut s, 3, PenPhase::Up, [240., 200.]);
    settle(&mut s);
    let paint_r = s.engine.backend().canvas_batches.iter().flat_map(|(_, _, dabs)| dabs.iter()).map(|d| d.radii[0]).fold(0.0f32, f32::max);
    assert!(paint_r > 18., "ordinary Paint press must keep engine brush diameter 44 instead of rebuilding preset 12: {paint_r}");

    invoke(&mut s, CommandId::Eraser);
    s.dispatch(UiAction::SetBrushSize { value: 12. }).unwrap();
    settle(&mut s);
    let mut big_eraser = s.engine.configured_brush().clone();
    big_eraser.diameter = 50.;
    s.engine.set_brush(big_eraser).unwrap();
    s.engine.backend_mut().canvas_batches.clear();
    pen_at(&mut s, 4, PenPhase::Down, [180., 240.]);
    pen_at(&mut s, 5, PenPhase::Move, [240., 240.]);
    pen_at(&mut s, 6, PenPhase::Up, [240., 240.]);
    settle(&mut s);
    let eraser_r = s.engine.backend().canvas_batches.iter().flat_map(|(_, _, dabs)| dabs.iter()).map(|d| d.radii[0]).fold(0.0f32, f32::max);
    assert!(eraser_r > 20., "ordinary Eraser press must keep engine brush diameter 50 instead of rebuilding preset 12: {eraser_r}");

    invoke(&mut s, CommandId::Liquify);
    pen_at(&mut s, 7, PenPhase::Down, [180., 280.]);
    pen_at(&mut s, 8, PenPhase::Move, [240., 280.]);
    pen_at(&mut s, 9, PenPhase::Up, [240., 280.]);
    settle(&mut s);
    s.engine.set_brush(layer_core::default_brush(DefaultBrushPreset::LiquifyReconstruct)).unwrap();
    s.engine.backend_mut().recorded_liquify_batches.clear();
    pen_at(&mut s, 10, PenPhase::Down, [180., 280.]);
    pen_at(&mut s, 11, PenPhase::Move, [240., 280.]);
    pen_at(&mut s, 12, PenPhase::Up, [240., 280.]);
    settle(&mut s);
    assert!(
        s.engine.backend().recorded_liquify_batches.iter()
            .any(|b| b.kind == layer_render::DabBatchKind::Persistent && b.style.deform.mode == layer_core::LiquifyMode::Reconstruct),
        "ordinary Liquify press must keep Reconstruct brush set on engine"
    );

    invoke(&mut s, CommandId::Brush);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 12. }).unwrap();
    settle(&mut s);
    let cid = UiSession::<Recorder>::setting_contact_id(1).unwrap();
    s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(36.), gesture_id: 1 }).unwrap();
    s.engine.backend_mut().canvas_batches.clear();
    pen_at(&mut s, 13, PenPhase::Down, [180., 340.]);
    s.dispatch(ControlInput::cancel(cid)).unwrap();
    assert_eq!(s.state.brush.diameter, 12.);
    pen_at(&mut s, 14, PenPhase::Move, [240., 340.]);
    pen_at(&mut s, 15, PenPhase::Up, [240., 340.]);
    settle(&mut s);
    let held_r = s.engine.backend().canvas_batches.iter().flat_map(|(_, _, dabs)| dabs.iter()).map(|d| d.radii[0]).fold(0.0f32, f32::max);
    assert!(held_r > 15., "press during held Size must carry captured 36 after Cancel: {held_r}");
}

#[test]
fn stroke_with_image_tip_and_texture_keeps_pinned_set_unchanged_through_moves_and_frames() {
    let mut s = session(Platform::Gtk);
    s.frame(10_000_000, 10_000_000).unwrap();
    let tip1_px: Arc<[u8]> = vec![200u8; 16 * 16].into();
    let tip2_px: Arc<[u8]> = vec![170u8; 16 * 16].into();
    let tex_px: Arc<[u8]> = vec![150u8; 16 * 16].into();
    let tip1_id = layer_core::tip_masks::tip_identity(16, 16, &tip1_px);
    let tip2_id = layer_core::tip_masks::tip_identity(16, 16, &tip2_px);
    let tex_id = layer_core::tip_masks::tip_identity(16, 16, &tex_px);
    s.tip_loaded(&tip1_id, 16, 16, tip1_px.clone()).unwrap();
    s.tip_loaded(&tip2_id, 16, 16, tip2_px.clone()).unwrap();
    s.texture_loaded(&tex_id, 16, 16, tex_px).unwrap();
    let pb = DefaultBrushPreset::Paintbrush as u32;
    let pencil = DefaultBrushPreset::Pencil as u32;
    s.try_mutate_session(|m| {
        m.tools.set_tip(pb, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTip::Images {
            assets: vec![layer_core::tip_masks::tip_asset_id(&tip1_id), layer_core::tip_masks::tip_asset_id(&tip2_id)],
            order: layer_core::BrushTipOrder::Reverse,
            weights: vec![None, None],
            colors: Vec::new(),
            slot_ids: Vec::new(),
        })?;
        m.tools.set_texture(pb, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTexture::image(layer_core::paper::paper_asset_id(&tex_id)))
    }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    settle(&mut s);
    assert!(s.papers.stroke_pinned_tips.is_empty() && s.papers.stroke_pinned_textures.is_empty());

    let flood_fillers = |s: &mut UiSession<Recorder>, base: u8| {
        for index in 0..5u8 {
            let mut filler = vec![index.wrapping_add(base); 4096 * 4096];
            filler[0] = index;
            let fid = layer_core::tip_masks::tip_identity(4096, 4096, &filler);
            s.tip_loaded(&fid, 4096, 4096, filler.into()).unwrap();
        }
    };

    pen_at(&mut s, 1, PenPhase::Down, [180., 200.]);
    let tip1_ptr = s.papers.stroke_pinned_tips.get(&tip1_id).expect("tip1 pinned on Down").as_ptr();
    let tip2_ptr = s.papers.stroke_pinned_tips.get(&tip2_id).expect("tip2 pinned on Down").as_ptr();
    let tex_ptr = s.papers.stroke_pinned_textures.get(&tex_id).expect("texture pinned on Down").as_ptr();
    for (i, x) in [200., 220., 240., 260.].into_iter().enumerate() {
        pen_at(&mut s, i as u64 + 2, PenPhase::Move, [x, 200.]);
        assert_eq!(s.papers.stroke_pinned_tips.get(&tip1_id).map(|v| v.as_ptr()), Some(tip1_ptr), "Move must not rebuild pinned tip set");
        assert_eq!(s.papers.stroke_pinned_tips.get(&tip2_id).map(|v| v.as_ptr()), Some(tip2_ptr), "Move must not rebuild pinned tip set");
        assert_eq!(s.papers.stroke_pinned_textures.get(&tex_id).map(|v| v.as_ptr()), Some(tex_ptr), "Move must not rebuild pinned texture set");
        let ts = 20_000_000 + i as u64 * 16_000_000;
        s.frame(ts, ts).unwrap();
        assert_eq!(s.papers.stroke_pinned_tips.get(&tip1_id).map(|v| v.as_ptr()), Some(tip1_ptr), "frame during stroke must not rebuild pinned tip set");
        assert_eq!(s.papers.stroke_pinned_textures.get(&tex_id).map(|v| v.as_ptr()), Some(tex_ptr), "frame during stroke must not rebuild pinned texture set");
    }
    pen_at(&mut s, 10, PenPhase::Up, [260., 200.]);
    settle(&mut s);
    s.select_brush(pencil).unwrap();
    assert!(s.papers.stroke_pinned_tips.is_empty() && s.papers.stroke_pinned_textures.is_empty(), "pins must clear after Up settles");
    flood_fillers(&mut s, 41);
    assert!(!s.papers.uploaded_tips.contains(&tip1_id) && !s.papers.uploaded_tips.contains(&tip2_id), "finished stroke tips must evict after switch");

    s.tip_loaded(&tip1_id, 16, 16, tip1_px).unwrap();
    s.tip_loaded(&tip2_id, 16, 16, tip2_px).unwrap();
    s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
    settle(&mut s);
    pen_at(&mut s, 20, PenPhase::Down, [180., 240.]);
    pen_at(&mut s, 21, PenPhase::Cancel, [180., 240.]);
    settle(&mut s);
    s.select_brush(pencil).unwrap();
    assert!(s.papers.stroke_pinned_tips.is_empty() && s.papers.stroke_pinned_textures.is_empty(), "pins must clear after Cancel settles");
    flood_fillers(&mut s, 61);
    assert!(!s.papers.uploaded_tips.contains(&tip1_id) && !s.papers.uploaded_tips.contains(&tip2_id), "cancelled stroke tips must evict after switch");
}

#[test]
fn stroke_controls_participate_across_rename_replies_edit_last_stroke_and_detachment() {
    use crate::{BrushLibraryAction, BrushSettingsAction, LibraryKey};
    let size_act = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let answer_rename = |s: &mut UiSession<Recorder>, kept: bool| {
        let op = s.state.requests.iter().rev().find_map(|r| match &r.kind {
            HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
            _ => None,
        }).unwrap();
        if kept {
            let loc = s.localization().clone();
            let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
            s.apply_accepted_brush_op(None, None, receipt).unwrap();
        } else {
            s.finish_rejected_brush_op(op.history_step_id());
        }
    };
    let manage = |s: &mut UiSession<Recorder>| {
        s.configure_workspace_manager(ManagedWorkspace {
            id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
            switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
        }).unwrap();
    };

    for kept in [false, true] {
        for (release_before_lift, unchanged_up) in [(true, false), (true, true), (false, false)] {
            let mut s = session(Platform::Gtk);
            s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
            let preset = s.state.brush.preset;
            s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
            invoke(&mut s, CommandId::EditLastStroke);
            pen_at(&mut s, 1, PenPhase::Down, [120., 120.]);
            pen_at(&mut s, 2, PenPhase::Move, [180., 120.]);
            pen_at(&mut s, 3, PenPhase::Up, [180., 120.]);
            settle(&mut s);
            assert_eq!(s.engine.live_edit_preset_id(), Some(preset));
            s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
            assert!(!s.brush_history.can(false));
            manage(&mut s);
            s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
            assert!(s.has_pending_brush_op());
            let settles_before = s.engine.backend().live_settle_submits;

            pen_at(&mut s, 10, PenPhase::Down, [120., 220.]);
            pen_at(&mut s, 11, PenPhase::Move, [160., 220.]);
            let size_ref = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
            let cid = UiSession::<Recorder>::test_contact_id(301);
            assert!(s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, size_act(ContactPhase::Down, Some(18.0)))).unwrap().control_admitted);
            assert!(matches!(s.controls.setting(cid).unwrap().kind, control_offers::SettingEditKind::Brush(ref b) if b.participated));
            let moved = if unchanged_up { 64.0 } else { 42.0 };
            assert!(s.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(moved)))).unwrap().control_admitted);
            if release_before_lift {
                let up = s.dispatch(ControlInput::up(cid, size_act(ContactPhase::Up, Some(64.0)))).unwrap();
                assert!(up.control_admitted);
                if unchanged_up { assert_eq!(up.regions, 0); }
                assert!((s.state.brush.diameter - 64.0).abs() < 1e-3);
                assert!((s.tools.brush(preset).unwrap().diameter - 18.0).abs() < 1e-3);
                pen_at(&mut s, 12, PenPhase::Up, [200., 220.]);
                settle(&mut s);
            } else {
                pen_at(&mut s, 12, PenPhase::Up, [200., 220.]);
                settle(&mut s);
                let up = s.dispatch(ControlInput::up(cid, size_act(ContactPhase::Up, Some(64.0)))).unwrap();
                assert!(up.control_admitted);
            }
            assert_eq!(s.queued_brush_actions().count(), 1);
            assert!(!s.dispatch(ControlInput::lost(cid)).unwrap().control_admitted);
            assert_eq!(s.queued_brush_actions().count(), 1);
            answer_rename(&mut s, kept);
            settle(&mut s);
            assert!((s.tools.brush(preset).unwrap().diameter - 64.0).abs() < 1e-3, "kept={kept} before={release_before_lift} unchanged={unchanged_up}");
            assert!((s.state.brush.diameter - 64.0).abs() < 1e-3);
            assert!(!s.has_queued_brush_input() && s.controls.active_settings.is_empty());
            assert_eq!(s.engine.backend().live_settle_submits, settles_before, "no amendment settle");
            assert_eq!(s.engine.live_edit_preset_id(), Some(preset), "stroke remains editable");
        }
    }

    for kept in [false, true] {
        let mut sealed = session(Platform::Gtk);
        sealed.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        let preset = sealed.state.brush.preset;
        sealed.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
        manage(&mut sealed);
        sealed.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
        let size_ref = sealed.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid = UiSession::<Recorder>::test_contact_id(305);
        assert!(sealed.dispatch(ControlInput::down(size_ref, cid, sealed.state.phone.turn_generation, size_act(ContactPhase::Down, Some(18.0)))).unwrap().control_admitted);
        assert!(sealed.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(42.0)))).unwrap().control_admitted);
        assert!(sealed.dispatch(ControlInput::up(cid, size_act(ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
        assert!(matches!(sealed.controls.setting(cid).unwrap().kind, control_offers::SettingEditKind::Brush(ref b) if !b.participated));
        pen_at(&mut sealed, 1, PenPhase::Down, [120., 220.]);
        assert!(matches!(sealed.controls.setting(cid).unwrap().kind, control_offers::SettingEditKind::Brush(ref b) if b.participated));
        pen_at(&mut sealed, 2, PenPhase::Move, [180., 220.]);
        pen_at(&mut sealed, 3, PenPhase::Up, [180., 220.]);
        settle(&mut sealed);
        answer_rename(&mut sealed, kept);
        settle(&mut sealed);
        assert!((sealed.tools.brush(preset).unwrap().diameter - 64.0).abs() < 1e-3);
        assert_eq!(sealed.engine.live_edit_preset_id(), Some(preset), "kept={kept}: sealed preview marked at pen Down keeps stroke editable");
    }

    let mut direct = session(Platform::Gtk);
    direct.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    let preset = direct.state.brush.preset;
    direct.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
    direct.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
    invoke(&mut direct, CommandId::EditLastStroke);
    pen_at(&mut direct, 1, PenPhase::Down, [120., 120.]);
    pen_at(&mut direct, 2, PenPhase::Move, [180., 120.]);
    pen_at(&mut direct, 3, PenPhase::Up, [180., 120.]);
    settle(&mut direct);
    let settles_before = direct.engine.backend().live_settle_submits;
    pen_at(&mut direct, 10, PenPhase::Down, [120., 220.]);
    let ch_size = direct.dispatch(UiAction::SetBrushSize { value: 48.0 }).unwrap();
    assert!(!ch_size.canvas_wake);
    let ch_str = direct.dispatch(UiAction::SetBrushStrength { value: 0.5 }).unwrap();
    assert!(!ch_str.canvas_wake);
    pen_at(&mut direct, 11, PenPhase::Move, [180., 220.]);
    pen_at(&mut direct, 12, PenPhase::Up, [180., 220.]);
    settle(&mut direct);
    assert_eq!(direct.engine.backend().live_settle_submits, settles_before);
    assert_eq!(direct.engine.live_edit_preset_id(), Some(preset));
    assert!((direct.tools.brush(preset).unwrap().diameter - 48.0).abs() < 1e-3);

    let mut detach = session(Platform::Gtk);
    detach.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    let gpen = detach.state.brush.preset;
    let pencil = DefaultBrushPreset::Pencil as u32;
    manage(&mut detach);
    pen_at(&mut detach, 1, PenPhase::Down, [150., 150.]);
    assert_eq!(detach.working_write(None, gpen, false), WorkingWrite::Feeds);
    assert!(detach.dispatch(UiAction::SelectBrush { id: u32::MAX }).is_err());
    assert_eq!(detach.working_write(None, gpen, false), WorkingWrite::Feeds, "rejected choice keeps attachment");
    detach.dispatch(UiAction::SelectBrush { id: gpen }).unwrap();
    assert_eq!(detach.working_write(None, gpen, false), WorkingWrite::Feeds, "same-preset refresh keeps attachment");
    detach.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
    detach.dispatch(UiAction::SelectBrush { id: pencil }).unwrap();
    assert_eq!(detach.state.brush.preset, gpen);
    assert_eq!(detach.working_write(None, gpen, false), WorkingWrite::Feeds, "delayed choice keeps attachment until installed");
    answer_rename(&mut detach, true);
    assert_eq!(detach.state.brush.preset, pencil);
    assert_eq!(detach.working_write(None, gpen, false), WorkingWrite::Ordinary, "installed choice detaches without slider");
    assert_eq!(detach.working_write(None, pencil, false), WorkingWrite::Ordinary, "installed choice detaches without slider");
    detach.dispatch(UiAction::SelectBrush { id: gpen }).unwrap();
    assert_eq!(detach.working_write(None, gpen, false), WorkingWrite::Ordinary, "away and back does not reattach");
    pen_at(&mut detach, 2, PenPhase::Up, [160., 150.]);
    settle(&mut detach);

    pen_at(&mut detach, 3, PenPhase::Down, [150., 180.]);
    assert_eq!(detach.working_write(None, gpen, false), WorkingWrite::Feeds);
    invoke(&mut detach, CommandId::Lasso);
    assert_eq!(detach.working_write(None, gpen, false), WorkingWrite::Ordinary, "tool switch detaches");
    detach.dispatch(UiAction::SelectBrush { id: gpen }).unwrap();
    assert_eq!(detach.working_write(None, gpen, false), WorkingWrite::Ordinary, "tool switch away and back does not reattach");
    pen_at(&mut detach, 4, PenPhase::Up, [160., 180.]);
    settle(&mut detach);

    let mut eraser = session(Platform::Gtk);
    eraser.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    eraser.state.settings.eraser_end = crate::EraserEnd { tool: Some(CommandId::Eraser), erase: true };
    let e_down = PenEvent { tool: layer_engine::ToolKind::Eraser, ..fixed_event(&eraser, 1, PenPhase::Down) };
    eraser.pen(e_down);
    let eraser_preset = eraser.state.brush.preset;
    assert!(eraser.is_erasing() && eraser.working_write(None, eraser_preset, true) == WorkingWrite::Feeds);
    eraser.dispatch(UiAction::SetBrushSize { value: 36.0 }).unwrap();
    eraser.pen(PenEvent { phase: PenPhase::Up, sequence: 2, ..e_down });
    settle(&mut eraser);
    assert_eq!(eraser.engine.live_edit_preset_id(), Some(eraser_preset));

    let mut swap = session(Platform::Android);
    swap.set_device_class(DeviceClass::Tablet);
    swap.state.settings.finger_drawing = FingerDrawing::Eraser;
    invoke(&mut swap, CommandId::Eraser);
    let ep = swap.state.brush.preset;
    swap.dispatch(UiAction::SetBrushSize { value: 20.0 }).unwrap();
    invoke(&mut swap, CommandId::EditLastStroke);
    pen_at(&mut swap, 1, PenPhase::Down, [120., 120.]);
    pen_at(&mut swap, 2, PenPhase::Up, [160., 120.]);
    settle(&mut swap);
    let fdown = PenEvent { tool: layer_engine::ToolKind::Finger, device_id: 9, ..fixed_event(&swap, 10, PenPhase::Down) };
    swap.pen(fdown);
    assert!(swap.finger_tool_held());
    swap.dispatch(UiAction::SetBrushSize { value: 44.0 }).unwrap();
    assert!(swap.live_stroke.is_none());
    swap.pen(PenEvent { phase: PenPhase::Up, sequence: 11, ..fdown });
    settle(&mut swap);
    assert!((swap.tools.brush(ep).unwrap().diameter - 44.0).abs() < 1e-3);
}

fn drain_live_edit_jobs(s: &mut UiSession<Recorder>, start_ns: u64) {
    let mut now = start_ns;
    for _ in 0..24 {
        while let Some(job) = s.take_live_edit_dab_job() {
            let id = job.id;
            let out = job.run();
            let _ = s.complete_live_edit_dab_job(id, out, now);
        }
        s.frame(now, now).unwrap();
        now += 16_000_000;
        while let Some(job) = s.take_live_edit_dab_job() {
            let id = job.id;
            let out = job.run();
            let _ = s.complete_live_edit_dab_job(id, out, now);
        }
        if !s.engine.live_edit_settle_pending() && !s.engine.has_pending_document_edits() && s.deferred_edits.is_empty() {
            break;
        }
    }
}

#[test]
fn waiting_lasso_tap_keeps_next_pens_binding() {
    for choice in [DefaultBrushPreset::GPen, DefaultBrushPreset::Pencil] {
        let mut s = session(Platform::Gtk);
        let preset = choice as u32;
        s.select_brush(preset).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
        assert!(!s.edit_last_stroke.enabled);
        invoke(&mut s, CommandId::Lasso);
        s.frame(20_000_000, 20_000_000).unwrap();
        s.renderer_mut().settling = true;

        s.pen(fixed_event(&s, 1, PenPhase::Down));
        s.pen(fixed_event(&s, 2, PenPhase::Up));
        assert!(s.holding_input(), "pending backing holds Lasso tap");
        s.dispatch(UiAction::SelectBrush { id: preset }).unwrap();
        s.pen(fixed_event(&s, 10, PenPhase::Down));

        s.renderer_mut().settling = false;
        s.frame(40_000_000, 40_000_000).unwrap();
        s.frame(60_000_000, 60_000_000).unwrap();
        assert_eq!(s.working_write(None, preset, false), WorkingWrite::Feeds);

        s.dispatch(UiAction::SetBrushSize { value: 43.0 }).unwrap();
        s.pen(fixed_event(&s, 11, PenPhase::Up));
        settle(&mut s);

        assert_eq!(s.engine.metrics().committed_strokes, 1);
        assert_eq!(s.engine.live_edit_preset_id(), Some(preset), "preset={preset}");
        assert!((s.tools.brush(preset).unwrap().diameter - 43.0).abs() < 1e-3);

        s.dispatch(UiAction::SetBrushSize { value: 29.0 }).unwrap();
        assert_eq!(s.engine.live_edit_preset_id(), None, "after-Up write invalidates");
    }
}

#[test]
fn failed_contact_stranded_working_writes_only_update_settings() {
    let size_act = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };

    for edit_last in [true, false] {
        for kind in ["size", "strength", "wrapped_size"] {
            let mut s = session(Platform::Gtk);
            let preset = DefaultBrushPreset::GPen as u32;
            s.select_brush(preset).unwrap();
            s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
            s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
            if edit_last { invoke(&mut s, CommandId::EditLastStroke); }
            pen_at(&mut s, 1, PenPhase::Down, [120., 120.]);
            pen_at(&mut s, 2, PenPhase::Move, [180., 120.]);
            pen_at(&mut s, 3, PenPhase::Up, [180., 120.]);
            settle(&mut s);
            assert_eq!(s.engine.live_edit_preset_id(), Some(preset));
            let settles_before = s.engine.backend().live_settle_submits;

            s.renderer_mut().painting_unready = true;
            pen_at(&mut s, 10, PenPhase::Down, [120., 220.]);
            pen_at(&mut s, 11, PenPhase::Move, [160., 220.]);
            match kind {
                "size" => { s.dispatch(UiAction::SetBrushSize { value: 43.0 }).unwrap(); }
                "strength" => { s.dispatch(UiAction::SetBrushStrength { value: 0.4 }).unwrap(); }
                _ => {
                    let size_ref = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
                    let cid = UiSession::<Recorder>::test_contact_id(401);
                    assert!(s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, size_act(ContactPhase::Down, Some(18.0)))).unwrap().control_admitted);
                    assert!(s.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(43.0)))).unwrap().control_admitted);
                    assert!(s.dispatch(ControlInput::up(cid, size_act(ContactPhase::Up, Some(43.0)))).unwrap().control_admitted);
                }
            }
            s.renderer_mut().brush_unavailable = true;
            s.frame(60_000_000, 60_000_000).unwrap();
            s.renderer_mut().brush_unavailable = false;
            s.renderer_mut().painting_unready = false;
            drain_live_edit_jobs(&mut s, 80_000_000);

            assert_eq!(s.engine.metrics().committed_strokes, 1, "edit_last={edit_last} kind={kind}");
            assert_eq!(s.engine.backend().live_settle_submits, settles_before, "edit_last={edit_last} kind={kind}");
            assert_eq!(s.engine.live_edit_preset_id(), Some(preset), "edit_last={edit_last} kind={kind}");
            let accepted = s.engine.live_edit_accepted_brush().unwrap();
            assert!((accepted.diameter - 18.0).abs() < 1e-3, "edit_last={edit_last} kind={kind}");
            assert!((accepted.flow - 1.0).abs() < 1e-3, "edit_last={edit_last} kind={kind}");
            if kind == "strength" {
                assert!((s.tools.brush(preset).unwrap().flow - 0.4).abs() < 1e-3);
            } else {
                assert!((s.tools.brush(preset).unwrap().diameter - 43.0).abs() < 1e-3);
                assert!((s.state.brush.diameter - 43.0).abs() < 1e-3);
            }

            pen_at(&mut s, 20, PenPhase::Down, [120., 260.]);
            assert_eq!(s.working_write(None, preset, false), WorkingWrite::Feeds);
            s.dispatch(UiAction::SetBrushSize { value: 55.0 }).unwrap();
            pen_at(&mut s, 21, PenPhase::Move, [180., 260.]);
            pen_at(&mut s, 22, PenPhase::Up, [180., 260.]);
            drain_live_edit_jobs(&mut s, 500_000_000);
            assert_eq!(s.engine.metrics().committed_strokes, 2);
            assert_eq!(s.engine.live_edit_preset_id(), Some(preset));
            assert!((s.tools.brush(preset).unwrap().diameter - 55.0).abs() < 1e-3);

            let settles_after_two = s.engine.backend().live_settle_submits;
            s.dispatch(UiAction::SetBrushSize { value: 29.0 }).unwrap();
            drain_live_edit_jobs(&mut s, 900_000_000);
            if edit_last {
                assert!(s.engine.backend().live_settle_submits > settles_after_two, "genuine after-Up edit amends");
                assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 29.0).abs() < 1e-3);
            } else {
                assert_eq!(s.engine.live_edit_preset_id(), None, "genuine after-Up edit invalidates");
            }
        }
    }
}

#[test]
fn older_eraser_end_delivery_keeps_later_press_binding() {
    let gpen = DefaultBrushPreset::GPen as u32;
    let pencil = DefaultBrushPreset::Pencil as u32;

    for delivery in 0u8..3 {
        for with_setter in [true, false] {
            for with_hover in [false, true] {
                let label = format!("delivery={delivery} setter={with_setter} hover={with_hover}");
                let mut s = session(Platform::Gtk);
                s.select_brush(gpen).unwrap();
                s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
                invoke(&mut s, CommandId::Eraser);
                let eraser_preset = s.state.brush.preset;
                s.dispatch(UiAction::SetBrushSize { value: 180.0 }).unwrap();
                s.select_brush(gpen).unwrap();
                s.state.settings.eraser_end = crate::EraserEnd { tool: Some(CommandId::Eraser), erase: true };
                s.engine.recording.lock().unwrap().start("eraser_end").unwrap();
                if delivery == 0 { s.renderer_mut().painting_unready = true; }

                let e_down = PenEvent { tool: layer_engine::ToolKind::Eraser, ..fixed_event(&s, 1, PenPhase::Down) };
                let e_up = PenEvent { phase: PenPhase::Up, sequence: 2, ..e_down };
                s.pen(e_down);
                s.pen(e_up);
                if delivery == 2 {
                    s.frame(25_000_000, 25_000_000).unwrap();
                    s.frame(30_000_000, 30_000_000).unwrap();
                }
                if with_hover {
                    let mut hover = fixed_event(&s, 5, PenPhase::Hover);
                    hover.surface_position = layer_core::Point { x: 120.0, y: 220.0 };
                    s.cursor_input(Some(hover));
                }
                pen_at(&mut s, 10, PenPhase::Down, [120.0, 220.0]);

                if delivery == 0 { s.renderer_mut().painting_unready = false; }
                for ms in [40u64, 60, 80, 100] {
                    s.frame(ms * 1_000_000, ms * 1_000_000).unwrap();
                }

                assert_eq!(s.live_stroke.map(|l| (l.key, l.target)), Some(((1, 10), Some((gpen, false)))), "{label}");
                assert!(s.contact_samples.iter().any(|(d, _, p)| *d == 1 && p.map(|p| (p.key, p.target, p.eligibility)) == Some(((1, 10), Some((gpen, false)), InkEligibility::Eligible))), "{label}");
                assert_eq!(s.state.brush.preset, gpen, "{label}: installed preset during tip must be G-Pen");
                assert!(!s.is_erasing(), "{label}: must not be erasing during tip");
                assert_eq!(s.working_write(None, gpen, false), WorkingWrite::Feeds, "{label}");

                pen_at(&mut s, 11, PenPhase::Move, [150.0, 220.0]);
                s.frame(120_000_000, 120_000_000).unwrap();
                if with_setter {
                    s.dispatch(UiAction::SetBrushSize { value: 43.0 }).unwrap();
                }
                pen_at(&mut s, 12, PenPhase::Up, [180.0, 220.0]);
                for f in 14u64..40 {
                    s.frame(f * 10_000_000, f * 10_000_000).unwrap();
                }
                s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);

                let recs = layer_engine::recording::read(s.engine.recording.lock().unwrap().bytes().unwrap().as_slice()).unwrap();
                let diams: Vec<f32> = recs.iter().filter_map(|r| match r {
                    layer_engine::recording::Record::Contact(json) => Some(serde_json::from_str::<layer_engine::recording::Contact>(json).unwrap().brush.diameter),
                    _ => None,
                }).collect();
                assert_eq!(diams.len(), 2, "{label}: two recorded strokes, got {diams:?}");
                assert!((diams[0] - 180.0).abs() < 1e-2 && (diams[1] - 18.0).abs() < 1e-2, "{label}: recorded Down diameters {diams:?}");
                let want_gpen = if with_setter { 43.0 } else { 18.0 };
                let got_gpen = s.tools.brush(gpen).unwrap().diameter;
                let got_eraser = s.tools.brush_in_for(eraser_preset, layer_core::color::RgbSpace::Srgb, true).unwrap().diameter;
                assert!((got_gpen - want_gpen).abs() < 1e-2 && (got_eraser - 180.0).abs() < 1e-2,
                    "{label}: stored G-Pen={got_gpen} (want {want_gpen}), Eraser={got_eraser} (want 180)");
                assert_eq!(s.engine.live_edit_preset_id(), Some(gpen), "{label}: tip stroke stays editable");

                if delivery == 0 && with_setter && !with_hover {
                    s.pen(fixed_event(&s, 20, PenPhase::Down));
                    assert_eq!(s.working_write(None, gpen, false), WorkingWrite::Feeds);
                    s.dispatch(UiAction::SelectBrush { id: pencil }).unwrap();
                    assert_eq!(s.working_write(None, gpen, false), WorkingWrite::Ordinary);
                    s.dispatch(UiAction::SelectBrush { id: gpen }).unwrap();
                    assert_eq!(s.working_write(None, gpen, false), WorkingWrite::Ordinary);
                    s.pen(fixed_event(&s, 21, PenPhase::Up));
                    settle(&mut s);
                }
            }
        }
    }
}

#[test]
fn library_queue_preserves_open_stroke_tag_across_replies() {
    use crate::{BrushLibraryAction, LibraryKey};
    let answer_rename = |s: &mut UiSession<Recorder>, kept: bool| {
        let op = s.state.requests.iter().rev().find_map(|r| match &r.kind {
            HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
            _ => None,
        }).unwrap();
        if kept {
            let loc = s.localization().clone();
            let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
            s.apply_accepted_brush_op(None, None, receipt).unwrap();
        } else {
            s.finish_rejected_brush_op(op.history_step_id());
        }
    };

    for edit_last in [true, false] {
        for kept in [false, true] {
            let mut s = session(Platform::Gtk);
            let preset = DefaultBrushPreset::GPen as u32;
            s.select_brush(preset).unwrap();
            s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
            if edit_last { invoke(&mut s, CommandId::EditLastStroke); }
            s.configure_workspace_manager(ManagedWorkspace {
                id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
                switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
            }).unwrap();
            s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
            assert!(s.has_pending_brush_op());
            let settles_before = s.engine.backend().live_settle_submits;

            pen_at(&mut s, 10, PenPhase::Down, [120., 220.]);
            pen_at(&mut s, 11, PenPhase::Move, [160., 220.]);
            s.dispatch(UiAction::SetBrushSize { value: 43.0 }).unwrap();
            pen_at(&mut s, 12, PenPhase::Up, [180., 220.]);
            settle(&mut s);

            answer_rename(&mut s, kept);
            drain_live_edit_jobs(&mut s, 400_000_000);

            assert!((s.tools.brush(preset).unwrap().diameter - 43.0).abs() < 1e-3, "edit_last={edit_last} kept={kept}");
            assert!((s.state.brush.diameter - 43.0).abs() < 1e-3);
            assert_eq!(s.engine.backend().live_settle_submits, settles_before, "edit_last={edit_last} kept={kept}");
            assert_eq!(s.engine.live_edit_preset_id(), Some(preset), "edit_last={edit_last} kept={kept}");
            assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 18.0).abs() < 1e-3, "edit_last={edit_last} kept={kept}");

            s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Studio".into() } }).unwrap();
            let settles_after_up = s.engine.backend().live_settle_submits;
            s.dispatch(UiAction::SetBrushSize { value: 52.0 }).unwrap();
            answer_rename(&mut s, kept);
            drain_live_edit_jobs(&mut s, 800_000_000);
            assert!((s.tools.brush(preset).unwrap().diameter - 52.0).abs() < 1e-3);
            if edit_last {
                assert!(s.engine.backend().live_settle_submits > settles_after_up, "after-Up queued write still amends");
                assert!((s.engine.live_edit_accepted_brush().unwrap().diameter - 52.0).abs() < 1e-3);
            } else {
                assert_eq!(s.engine.live_edit_preset_id(), None, "after-Up queued write still invalidates");
            }
        }
    }
}

fn recorded_contact_and_inks(s: &UiSession<Recorder>) -> (layer_engine::recording::Contact, Vec<(u32, layer_core::StrokeInk)>) {
    let recs = layer_engine::recording::read(s.engine.recording.lock().unwrap().bytes().unwrap().as_slice()).unwrap();
    let mut contacts = Vec::new();
    for r in &recs {
        if let layer_engine::recording::Record::Contact(json) = r {
            contacts.push(serde_json::from_str::<layer_engine::recording::Contact>(json).unwrap());
        }
    }
    let last_id = contacts.len() as u64;
    assert!(last_id >= 1);
    let inks = recs.iter().filter_map(|r| match *r {
        layer_engine::recording::Record::Ink { contact, ordinal, ink } if contact == last_id => Some((ordinal, ink)),
        _ => None,
    }).collect();
    (contacts.pop().unwrap(), inks)
}

#[test]
fn dry_stroke_slider_cancel_before_and_after_up_rename_and_wheel_rollback() {
    use crate::{BrushLibraryAction, LibraryKey};
    let size_act = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };

    for blocked in [false, true] {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
        settle(&mut s);
        s.engine.recording.lock().unwrap().start("test").unwrap();
        if blocked { s.renderer_mut().painting_unready = true; }
        pen_at(&mut s, 1, PenPhase::Down, [100., 120.]);
        pen_at(&mut s, 2, PenPhase::Move, [130., 120.]);
        let size_ref = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid = UiSession::<Recorder>::test_contact_id(601);
        assert!(s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, size_act(ContactPhase::Down, Some(8.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(24.0)))).unwrap().control_admitted);
        pen_at(&mut s, 3, PenPhase::Move, [160., 120.]);
        assert!(s.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted);
        pen_at(&mut s, 4, PenPhase::Move, [190., 120.]);
        pen_at(&mut s, 5, PenPhase::Up, [190., 120.]);
        s.renderer_mut().painting_unready = false;
        settle(&mut s);
        s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (contact, inks) = recorded_contact_and_inks(&s);
        assert!((contact.brush.diameter - 8.0).abs() < 1e-3, "blocked={blocked}");
        let got: Vec<_> = inks.into_iter().map(|(o, i)| (o, i.diameter)).collect();
        assert_eq!(got, vec![(2, 24.0), (3, 8.0)], "8->8->24->8 cancel before Up (blocked={blocked})");
    }

    let mut after_up = session(Platform::Gtk);
    after_up.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    after_up.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
    settle(&mut after_up);
    after_up.engine.recording.lock().unwrap().start("test").unwrap();
    pen_at(&mut after_up, 1, PenPhase::Down, [100., 120.]);
    pen_at(&mut after_up, 2, PenPhase::Move, [130., 120.]);
    let size_ref = after_up.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
    let cid = UiSession::<Recorder>::test_contact_id(602);
    assert!(after_up.dispatch(ControlInput::down(size_ref, cid, after_up.state.phone.turn_generation, size_act(ContactPhase::Down, Some(8.0)))).unwrap().control_admitted);
    assert!(after_up.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(24.0)))).unwrap().control_admitted);
    pen_at(&mut after_up, 3, PenPhase::Move, [160., 120.]);
    pen_at(&mut after_up, 4, PenPhase::Up, [190., 120.]);
    assert!(after_up.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted);
    settle(&mut after_up);
    after_up.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
    let (contact, inks) = recorded_contact_and_inks(&after_up);
    assert!((contact.brush.diameter - 8.0).abs() < 1e-3);
    assert!((after_up.state.brush.diameter - 8.0).abs() < 1e-3);
    let got: Vec<_> = inks.into_iter().map(|(o, i)| (o, i.diameter)).collect();
    assert_eq!(got, vec![(2, 24.0)], "cancel after Up leaves whole admitted stroke alone");

    for kept in [false, true] {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
        s.configure_workspace_manager(ManagedWorkspace {
            id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
            switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
        }).unwrap();
        s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
        s.engine.recording.lock().unwrap().start("test").unwrap();
        pen_at(&mut s, 1, PenPhase::Down, [100., 120.]);
        let size_ref = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid = UiSession::<Recorder>::test_contact_id(603);
        assert!(s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, size_act(ContactPhase::Down, Some(18.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(64.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(cid, size_act(ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
        pen_at(&mut s, 2, PenPhase::Move, [140., 120.]);
        s.frame(20_000_000, 20_000_000).unwrap();
        let op = s.state.requests.iter().rev().find_map(|r| match &r.kind {
            HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
            _ => None,
        }).unwrap();
        if kept {
            let loc = s.localization().clone();
            let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
            s.apply_accepted_brush_op(None, None, receipt).unwrap();
        } else {
            s.finish_rejected_brush_op(op.history_step_id());
        }
        pen_at(&mut s, 3, PenPhase::Move, [180., 120.]);
        pen_at(&mut s, 4, PenPhase::Up, [180., 120.]);
        settle(&mut s);
        s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (contact, inks) = recorded_contact_and_inks(&s);
        assert!((contact.brush.diameter - 18.0).abs() < 1e-3);
        let got: Vec<_> = inks.into_iter().map(|(o, i)| (o, i.diameter)).collect();
        assert_eq!(got, vec![(1, 64.0)], "64 projected before reply with no duplicate after (kept={kept})");
    }

    let mut wheel = session(Platform::Gtk);
    wheel.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    wheel.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
    wheel.dispatch(UiAction::SetColor { rgba: [1.0, 0.0, 0.0, 1.0] }).unwrap();
    let red = wheel.engine.configured_brush().color_rgba_linear;
    invoke(&mut wheel, CommandId::AddLayer);
    wheel.frame(20_000_000, 20_000_000).unwrap();
    wheel.renderer_mut().settling = true;
    invoke(&mut wheel, CommandId::Undo);
    wheel.engine.recording.lock().unwrap().start("test").unwrap();
    pen_at(&mut wheel, 10, PenPhase::Down, [100., 120.]);
    wheel.dispatch(UiAction::SetBrushSize { value: 43.0 }).unwrap();
    let wheel_cid = UiSession::<Recorder>::test_contact_id(604);
    let wheel_scope = ColorContactScope::new(1, wheel.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(wheel_cid));
    let pick = |point| Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point, size: 160. });
    wheel.dispatch(UiAction::ScopedColorContact { scope: wheel_scope, phase: ContactPhase::Down, action: pick([60., 120.]) }).unwrap();
    wheel.dispatch(UiAction::ScopedColorContact { scope: wheel_scope, phase: ContactPhase::Move, action: pick([50., 130.]) }).unwrap();
    wheel.renderer_mut().settling = false;
    settle(&mut wheel);
    let mid_color = wheel.state.colors.definition().linear_in(wheel.engine.document().composition().color.space).unwrap();
    assert!((0..3).any(|c| (mid_color[c] - red[c]).abs() > 0.05), "wheel move must change preview color before cancel: {mid_color:?} vs {red:?}");
    wheel.dispatch(ControlInput::cancel(wheel_cid)).unwrap();
    pen_at(&mut wheel, 11, PenPhase::Move, [160., 120.]);
    pen_at(&mut wheel, 12, PenPhase::Up, [160., 120.]);
    settle(&mut wheel);
    wheel.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
    let (contact, inks) = recorded_contact_and_inks(&wheel);
    assert!((contact.brush.diameter - 18.0).abs() < 1e-3);
    assert_eq!(inks.len(), 1, "wheel rollback beside queued Size 43 retains 43: {inks:?}");
    assert_eq!(inks[0].0, 1);
    assert!((inks[0].1.diameter - 43.0).abs() < 1e-3);
    for c in 0..4 { assert!((inks[0].1.color[c] - red[c]).abs() < 1e-4); }
}

#[test]
fn dry_stroke_engine_field_gating_secondary_sources_and_unchanged_silence() {
    let mut er = session(Platform::Gtk);
    invoke(&mut er, CommandId::Eraser);
    let ep = er.state.brush.preset;
    er.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
    er.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
    er.dispatch(UiAction::SetColor { rgba: [1.0, 0.0, 0.0, 1.0] }).unwrap();
    er.engine.recording.lock().unwrap().start("test").unwrap();
    pen_at(&mut er, 1, PenPhase::Down, [100., 120.]);
    er.dispatch(UiAction::SetColor { rgba: [0.0, 0.0, 1.0, 1.0] }).unwrap();
    pen_at(&mut er, 2, PenPhase::Move, [130., 120.]);
    er.dispatch(UiAction::SetBrushSize { value: 36.0 }).unwrap();
    er.dispatch(UiAction::SetBrushStrength { value: 0.5 }).unwrap();
    pen_at(&mut er, 3, PenPhase::Move, [160., 120.]);
    pen_at(&mut er, 4, PenPhase::Up, [160., 120.]);
    settle(&mut er);
    er.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
    let (ec, einks) = recorded_contact_and_inks(&er);
    assert_eq!(er.state.brush.preset, ep);
    assert!((ec.brush.diameter - 18.0).abs() < 1e-3);
    assert_eq!(einks.len(), 1, "eraser ignores pigment-only Move 1 and records Size/Strength on Move 2: {einks:?}");
    assert_eq!(einks[0].0, 2);
    assert!((einks[0].1.diameter - 36.0).abs() < 1e-3 && (einks[0].1.flow - 0.5).abs() < 1e-3);

    for mode in ["plain", "primary_cutoff", "second_cutoff"] {
        let mut st = session(Platform::Gtk);
        st.select_brush(DefaultBrushPreset::Airbrush as u32).unwrap();
        let sp = st.state.brush.preset;
        st.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
        st.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
        st.dispatch(UiAction::SetColor { rgba: [1.0, 0.0, 0.0, 1.0] }).unwrap();
        match mode {
            "primary_cutoff" => {
                st.try_mutate_session(|m| {
                    m.tools.set_override(sp, "overlap", f32::from(layer_core::BrushAccumulation::Uniform as u8), m.localization)?;
                    m.tools.set_override(sp, "alpha_threshold", 0.3, m.localization)
                }).unwrap();
                st.reconfigure_active_brush().unwrap();
                assert!(st.engine.configured_brush().has_strength_scaled_cutoff());
            }
            "second_cutoff" => {
                st.try_mutate_session(|m| {
                    m.tools.set_override(sp, "second_mode", f32::from(layer_core::SecondBrushJoin::Multiply as u8), m.localization)?;
                    m.tools.set_override(sp, "second_overlap", f32::from(layer_core::BrushAccumulation::Uniform as u8), m.localization)?;
                    m.tools.set_override(sp, "second_alpha_threshold", 0.3, m.localization)
                }).unwrap();
                st.reconfigure_active_brush().unwrap();
                assert!(st.engine.configured_brush().active_second_brush().unwrap().brush.has_strength_scaled_cutoff());
            }
            _ => { assert!(!st.engine.configured_brush().has_strength_scaled_cutoff()); }
        }
        let st_down_color = st.engine.configured_brush().color_rgba_linear;
        st.renderer_mut().recorded_dabs.clear();
        st.engine.recording.lock().unwrap().start("test").unwrap();
        pen_at(&mut st, 1, PenPhase::Down, [100., 120.]);
        st.dispatch(UiAction::SetColor { rgba: [0.0, 0.0, 1.0, 1.0] }).unwrap();
        pen_at(&mut st, 2, PenPhase::Move, [120., 120.]);
        st.dispatch(UiAction::SetBrushStrength { value: 0.5 }).unwrap();
        pen_at(&mut st, 3, PenPhase::Move, [140., 120.]);
        st.dispatch(UiAction::SetBrushSize { value: 36.0 }).unwrap();
        pen_at(&mut st, 4, PenPhase::Move, [160., 120.]);
        pen_at(&mut st, 5, PenPhase::Up, [160., 120.]);
        settle(&mut st);
        st.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let blue = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.0, 0.0, 1.0, 1.0])
            .unwrap().linear_in(st.engine.document().composition().color.space).unwrap();
        let (_, sinks) = recorded_contact_and_inks(&st);
        let ords: Vec<u32> = sinks.iter().map(|(o, _)| *o).collect();
        if mode == "plain" {
            assert_eq!(ords, vec![1, 2, 3], "stamp records color on Move 1, Strength on Move 2 and Size on Move 3");
            for c in 0..4 { assert!((sinks[0].1.color[c] - blue[c]).abs() < 1e-4); }
            assert!((sinks[1].1.flow - 0.5).abs() < 1e-3);
            assert!((sinks[2].1.diameter - 36.0).abs() < 1e-3);
        } else {
            assert_eq!(ords, vec![1, 3], "scaled cutoff ({mode}) records color on Move 1, ignores Strength on Move 2, records Size on Move 3");
            for c in 0..4 { assert!((sinks[0].1.color[c] - blue[c]).abs() < 1e-4); }
            assert!((sinks[1].1.diameter - 36.0).abs() < 1e-3);
        }
        let primary_dabs: Vec<_> = st.renderer_mut().recorded_dabs.iter().filter(|d| !d.is_second_tip()).collect();
        assert!(primary_dabs.iter().any(|d| (0..4).all(|c| (d.color_rgba_linear[c] - st_down_color[c]).abs() < 1e-4)), "initial stamp dabs start red (mode={mode})");
        assert!(primary_dabs.last().is_some_and(|d| (0..4).all(|c| (d.color_rgba_linear[c] - blue[c]).abs() < 1e-4)), "stamp prints blue after Move 1 (mode={mode})");
    }

    let mut quiet = session(Platform::Gtk);
    quiet.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    quiet.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
    quiet.dispatch(UiAction::SetColor { rgba: [1.0, 0.0, 0.0, 1.0] }).unwrap();
    quiet.engine.recording.lock().unwrap().start("test").unwrap();
    pen_at(&mut quiet, 1, PenPhase::Down, [100., 120.]);
    pen_at(&mut quiet, 2, PenPhase::Move, [140., 120.]);
    quiet.reconfigure_active_brush().unwrap();
    quiet.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
    quiet.dispatch(UiAction::SetColor { rgba: [1.0, 0.0, 0.0, 1.0] }).unwrap();
    pen_at(&mut quiet, 3, PenPhase::Move, [180., 120.]);
    pen_at(&mut quiet, 4, PenPhase::Up, [180., 120.]);
    settle(&mut quiet);
    quiet.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
    let (_, qinks) = recorded_contact_and_inks(&quiet);
    assert!(qinks.is_empty(), "unchanged ink and display refresh emit zero Record::Ink entries: {qinks:?}");

    for source in [layer_core::SecondColorSource::ColorPanel, layer_core::SecondColorSource::Brush] {
        let mut sec = session(Platform::Gtk);
        sec.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        let gp = sec.state.brush.preset;
        sec.dispatch(UiAction::SetColor { rgba: [1.0, 0.0, 0.0, 1.0] }).unwrap();
        sec.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
        sec.dispatch(UiAction::SetColor { rgba: [0.0, 1.0, 0.0, 1.0] }).unwrap();
        sec.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
        sec.try_mutate_session(|m| {
            m.tools.set_override(gp, tool_settings::SECOND_COLOR_SOURCE, f32::from(source as u8), m.localization)?;
            m.tools.set_override(gp, "stamp_secondary_jitter", 1.0, m.localization)
        }).unwrap();
        sec.reconfigure_active_brush().unwrap();
        sec.engine.recording.lock().unwrap().start("test").unwrap();
        pen_at(&mut sec, 1, PenPhase::Down, [100., 120.]);
        sec.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
        sec.dispatch(UiAction::SetColor { rgba: [0.0, 0.0, 1.0, 1.0] }).unwrap();
        sec.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
        let blue = sec.state.colors.background.linear_in(sec.engine.document().composition().color.space).unwrap();
        pen_at(&mut sec, 2, PenPhase::Move, [160., 120.]);
        pen_at(&mut sec, 3, PenPhase::Up, [160., 120.]);
        settle(&mut sec);
        sec.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (_, sinks) = recorded_contact_and_inks(&sec);
        if source == layer_core::SecondColorSource::ColorPanel {
            assert_eq!(sinks.len(), 1, "ColorPanel secondary follows background");
            for c in 0..4 { assert!((sinks[0].1.secondary[c] - blue[c]).abs() < 1e-4); }
        } else {
            assert!(sinks.is_empty(), "fixed secondary ignores background change: {sinks:?}");
        }
    }
}

fn accept_pending_brush_op(s: &mut UiSession<Recorder>) {
    let op = s.state.requests.iter().rev().find_map(|r| match &r.kind {
        HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
        _ => None,
    }).expect("pending brush op");
    let loc = s.localization().clone();
    let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
    s.apply_accepted_brush_op(None, None, receipt).unwrap();
}

fn start_rename_main_to_desk(s: &mut UiSession<Recorder>) {
    use crate::{BrushLibraryAction, LibraryKey};
    s.configure_workspace_manager(ManagedWorkspace {
        id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
        switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
    }).unwrap();
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
    assert!(s.has_pending_brush_op());
}

fn hold_size_slider(s: &mut UiSession<Recorder>, id_num: u64, from: f32, to: f32) -> ContactId {
    let size_act = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
    let size_ref = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
    let cid = UiSession::<Recorder>::test_contact_id(id_num);
    assert!(s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, size_act(ContactPhase::Down, Some(from)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(to)))).unwrap().control_admitted);
    cid
}

#[test]
fn replayed_queued_action_carries_only_its_own_ink_change() {
    let run = |action: UiAction, delayed: bool, workspace_wait: bool| {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [1.0, 0.0, 0.0, 1.0] }).unwrap();
        if workspace_wait { start_rename_main_to_desk(&mut s); }
        let size_id = hold_size_slider(&mut s, 610, 18.0, 64.0);
        s.renderer_mut().recorded_dabs.clear();
        s.engine.recording.lock().unwrap().start("test").unwrap();
        if delayed { s.renderer_mut().painting_unready = true; }
        pen_at(&mut s, 1, PenPhase::Down, [90., 120.]);
        s.dispatch(action).unwrap();
        pen_at(&mut s, 2, PenPhase::Move, [230., 120.]);
        assert!(s.dispatch(ControlInput::cancel(size_id)).unwrap().control_admitted);
        pen_at(&mut s, 3, PenPhase::Move, [370., 120.]);
        pen_at(&mut s, 4, PenPhase::Up, [470., 120.]);
        s.renderer_mut().painting_unready = false;
        settle(&mut s);
        if workspace_wait { accept_pending_brush_op(&mut s); settle(&mut s); }
        s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (contact, inks) = recorded_contact_and_inks(&s);
        let dabs = s.renderer_mut().recorded_dabs.clone();
        (contact.brush.diameter, contact.brush.flow, contact.brush.color_rgba_linear, inks, dabs)
    };

    let (imm_d, imm_f, imm_c, imm_color_inks, imm_color_dabs) = run(UiAction::SetColor { rgba: [0.0, 0.0, 1.0, 1.0] }, false, false);
    assert!((imm_d - 64.0).abs() < 1e-3 && (imm_f - 1.0).abs() < 1e-3);
    assert_eq!(imm_color_inks.len(), 2, "immediate color: {imm_color_inks:?}");
    assert_eq!(imm_color_inks[0].0, 1);
    assert!((imm_color_inks[0].1.diameter - 64.0).abs() < 1e-3 && imm_color_inks[0].1.color[2] > 0.9 && imm_color_inks[0].1.color[0] < 0.05);
    assert_eq!(imm_color_inks[1].0, 2);
    assert!((imm_color_inks[1].1.diameter - 18.0).abs() < 1e-3 && imm_color_inks[1].1.color[2] > 0.9 && imm_color_inks[1].1.color[0] < 0.05);

    for (label, workspace_wait) in [("delayed", false), ("workspace", true)] {
        let (d, f, c, inks, dabs) = run(UiAction::SetColor { rgba: [0.0, 0.0, 1.0, 1.0] }, true, workspace_wait);
        assert_eq!((d, f, c), (imm_d, imm_f, imm_c), "{label} start differs");
        assert_eq!(inks, imm_color_inks, "{label} color inks must match immediate");
        assert_eq!(dabs.len(), imm_color_dabs.len(), "{label} color dab count");
        for (got, want) in dabs.iter().zip(&imm_color_dabs) {
            assert!((got.radii[0] - want.radii[0]).abs() < 1e-3 && (0..4).all(|k| (got.color_rgba_linear[k] - want.color_rgba_linear[k]).abs() < 1e-4),
                "{label} dab mismatch: {got:?} vs {want:?}");
        }
    }

    let (imm_sd, imm_sf, imm_sc, imm_str_inks, _) = run(UiAction::SetBrushStrength { value: 0.4 }, false, false);
    assert_eq!(imm_str_inks.len(), 2, "immediate strength: {imm_str_inks:?}");
    assert_eq!(imm_str_inks[0].0, 1);
    assert!((imm_str_inks[0].1.diameter - 64.0).abs() < 1e-3 && (imm_str_inks[0].1.flow - 0.4).abs() < 1e-3);
    assert_eq!(imm_str_inks[1].0, 2);
    assert!((imm_str_inks[1].1.diameter - 18.0).abs() < 1e-3 && (imm_str_inks[1].1.flow - 0.4).abs() < 1e-3);

    let (d, f, c, inks, _) = run(UiAction::SetBrushStrength { value: 0.4 }, true, false);
    assert_eq!((d, f, c), (imm_sd, imm_sf, imm_sc), "delayed_strength start differs");
    assert_eq!(inks, imm_str_inks, "delayed_strength inks must match immediate");
}

#[test]
fn held_wheel_cancel_returns_to_captured_preset_gray() {
    let run = |delayed: bool| {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
        let space = s.engine.document().composition().color.space;
        let gray = [0.006f32, 0.006, 0.006, 1.0];
        let gray_def = layer_core::color::RgbColor::from_linear(space, gray).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Definition { color: gray_def } }).unwrap();
        let wheel_id = UiSession::<Recorder>::test_contact_id(620);
        let scope = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(wheel_id));
        let pick = |point| Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point, size: 160. });
        s.dispatch(UiAction::ScopedColorContact { scope, phase: ContactPhase::Down, action: pick([110., 40.]) }).unwrap();
        s.dispatch(UiAction::ScopedColorContact { scope, phase: ContactPhase::Move, action: pick([110., 40.]) }).unwrap();
        let wheel_color = s.state.colors.definition().linear_in(space).unwrap();
        assert!((0..3).any(|c| (wheel_color[c] - gray[c]).abs() > 0.1), "wheel preview must differ from preset gray: {wheel_color:?}");

        s.renderer_mut().recorded_dabs.clear();
        s.engine.recording.lock().unwrap().start("test").unwrap();
        if delayed { s.renderer_mut().painting_unready = true; }
        pen_at(&mut s, 1, PenPhase::Down, [90., 120.]);
        pen_at(&mut s, 2, PenPhase::Move, [130., 120.]);
        assert!(s.dispatch(ControlInput::cancel(wheel_id)).unwrap().control_admitted);
        pen_at(&mut s, 3, PenPhase::Move, [230., 120.]);
        pen_at(&mut s, 4, PenPhase::Up, [300., 120.]);
        s.renderer_mut().painting_unready = false;
        settle(&mut s);
        s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (contact, inks) = recorded_contact_and_inks(&s);
        let last_dab = s.renderer_mut().recorded_dabs.last().unwrap().color_rgba_linear;
        (contact.brush.color_rgba_linear, inks, last_dab, wheel_color, gray)
    };

    let (imm_start, imm_inks, imm_last, wheel_color, gray) = run(false);
    let (del_start, del_inks, del_last, _, _) = run(true);
    assert_eq!(del_start, imm_start);
    assert_eq!(del_inks, imm_inks, "delayed wheel cancel inks must match immediate");
    for c in 0..4 {
        assert!((imm_start[c] - wheel_color[c]).abs() < 1e-4, "Down uses wheel color");
        assert!((imm_last[c] - gray[c]).abs() < 1e-3, "immediate last dab returns to gray");
        assert!((del_last[c] - gray[c]).abs() < 1e-3, "delayed last dab returns to gray");
    }
    assert_eq!(imm_inks.len(), 1);
    assert_eq!(imm_inks[0].0, 2);
    for c in 0..4 { assert!((imm_inks[0].1.color[c] - gray[c]).abs() < 1e-3); }
}

#[test]
fn queued_action_carries_pending_press_patch_in_input_order() {
    let run_wait = |target: f32| {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
        let size_id = hold_size_slider(&mut s, 630, 18.0, 64.0);
        s.engine.recording.lock().unwrap().start("test").unwrap();
        s.renderer_mut().painting_unready = true;
        pen_at(&mut s, 1, PenPhase::Down, [90., 120.]);
        pen_at(&mut s, 2, PenPhase::Move, [150., 120.]);
        assert!(s.dispatch(ControlInput::cancel(size_id)).unwrap().control_admitted);
        s.dispatch(UiAction::SetBrushSize { value: target }).unwrap();
        pen_at(&mut s, 3, PenPhase::Move, [220., 120.]);
        pen_at(&mut s, 4, PenPhase::Move, [290., 120.]);
        pen_at(&mut s, 5, PenPhase::Up, [340., 120.]);
        s.renderer_mut().painting_unready = false;
        settle(&mut s);
        s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        recorded_contact_and_inks(&s)
    };

    let (c43, inks43) = run_wait(43.0);
    assert!((c43.brush.diameter - 64.0).abs() < 1e-3);
    assert_eq!(inks43.iter().map(|(o, i)| (*o, i.diameter)).collect::<Vec<_>>(), vec![(2, 43.0)], "43 overrides older cancel without sample in between");

    let (c64, inks64) = run_wait(64.0);
    assert!((c64.brush.diameter - 64.0).abs() < 1e-3);
    assert!(inks64.is_empty(), "setter back to 64 emits no ink entry: {inks64:?}");

    for (target, preview55) in [(43.0, false), (64.0, false), (43.0, true)] {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
        start_rename_main_to_desk(&mut s);
        let size_id = hold_size_slider(&mut s, 631, 18.0, 64.0);
        s.engine.recording.lock().unwrap().start("test").unwrap();
        pen_at(&mut s, 1, PenPhase::Down, [90., 120.]);
        pen_at(&mut s, 2, PenPhase::Move, [150., 120.]);
        assert!(s.dispatch(ControlInput::cancel(size_id)).unwrap().control_admitted);
        s.dispatch(UiAction::SetBrushSize { value: target }).unwrap();
        accept_pending_brush_op(&mut s);
        let _held55 = preview55.then(|| hold_size_slider(&mut s, 632, target, 55.0));
        pen_at(&mut s, 3, PenPhase::Move, [220., 120.]);
        pen_at(&mut s, 4, PenPhase::Move, [290., 120.]);
        pen_at(&mut s, 5, PenPhase::Up, [340., 120.]);
        settle(&mut s);
        s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (contact, inks) = recorded_contact_and_inks(&s);
        assert!((contact.brush.diameter - 64.0).abs() < 1e-3);
        let got: Vec<_> = inks.iter().map(|(o, i)| (*o, i.diameter)).collect();
        if preview55 {
            assert_eq!(got, vec![(2, 55.0)], "new preview of 55 after reply wins on Move 3");
        } else if (target - 64.0).abs() < 1e-3 {
            assert!(got.is_empty(), "behind Main->Desk back to 64 emits no ink: {got:?}");
        } else {
            assert_eq!(got, vec![(2, 43.0)], "behind Main->Desk reply before Move 3 gives 43");
        }
    }

    let mut timed = session(Platform::Gtk);
    timed.select_brush(DefaultBrushPreset::Airbrush as u32).unwrap();
    let ap = timed.state.brush.preset;
    timed.try_mutate_session(|m| m.tools.set_override(ap, "timed_emission", 100.0, m.localization)).unwrap();
    timed.reconfigure_active_brush().unwrap();
    timed.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
    start_rename_main_to_desk(&mut timed);
    let size_id = hold_size_slider(&mut timed, 633, 18.0, 64.0);
    let t0 = 1_000_000_000u64;
    let at = |s: &UiSession<Recorder>, seq, phase, pos: [f32; 2], ns| PenEvent {
        timestamp_ns: ns,
        surface_position: layer_core::Point { x: pos[0], y: pos[1] },
        ..fixed_event(s, seq, phase)
    };
    timed.engine.recording.lock().unwrap().start("timed").unwrap();
    timed.pen(at(&timed, 1, PenPhase::Down, [90., 120.], t0));
    timed.pen(at(&timed, 2, PenPhase::Move, [150., 120.], t0 + 10_000_000));
    timed.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
    assert!(timed.dispatch(ControlInput::cancel(size_id)).unwrap().control_admitted);
    timed.dispatch(UiAction::SetBrushSize { value: 43.0 }).unwrap();
    accept_pending_brush_op(&mut timed);
    timed.frame(t0 + 130_000_000, t0 + 130_000_000).unwrap();
    timed.renderer_mut().canvas_batches.clear();
    timed.frame(t0 + 200_000_000, t0 + 200_000_000).unwrap();
    let rest_dabs: Vec<_> = timed.renderer_mut().canvas_batches.iter().flat_map(|(_, _, d)| d.iter()).copied().collect();
    assert!(!rest_dabs.is_empty(), "timed brush at rest must emit persistent spray dabs after reply");
    let diameters: Vec<f32> = rest_dabs.iter().map(|d| d.radii[0] * 2.0).collect();
    assert!(diameters.iter().all(|&d| (d - 43.0).abs() < 2.0), "timed brush at rest sprays at 43 after reply: {diameters:?}");
    timed.pen(at(&timed, 3, PenPhase::Up, [150., 120.], t0 + 210_000_000));
    settle(&mut timed);
    timed.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
    let recs = layer_engine::recording::read(timed.engine.recording.lock().unwrap().bytes().unwrap().as_slice()).unwrap();
    let timed_inks: Vec<f32> = recs.iter().filter_map(|r| match r {
        layer_engine::recording::Record::TimedInk { entry: Some(change), .. } => Some(change.ink.diameter),
        _ => None,
    }).collect();
    assert_eq!(timed_inks, vec![43.0], "timed brush at rest records 43 (not 18): {timed_inks:?}");

    for reply_at in ["before_m3", "after_m3", "after_up"] {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
        start_rename_main_to_desk(&mut s);
        let size_id = hold_size_slider(&mut s, 635, 18.0, 64.0);
        s.engine.recording.lock().unwrap().start("test").unwrap();
        pen_at(&mut s, 1, PenPhase::Down, [90., 120.]);
        pen_at(&mut s, 2, PenPhase::Move, [150., 120.]);
        assert!(s.dispatch(ControlInput::cancel(size_id)).unwrap().control_admitted);
        s.dispatch(UiAction::SetBrushSize { value: 43.0 }).unwrap();
        if reply_at == "before_m3" { accept_pending_brush_op(&mut s); }
        pen_at(&mut s, 3, PenPhase::Move, [220., 120.]);
        if reply_at == "after_m3" { accept_pending_brush_op(&mut s); }
        pen_at(&mut s, 4, PenPhase::Move, [290., 120.]);
        pen_at(&mut s, 5, PenPhase::Up, [340., 120.]);
        settle(&mut s);
        if reply_at == "after_up" { accept_pending_brush_op(&mut s); settle(&mut s); }
        s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (contact, inks) = recorded_contact_and_inks(&s);
        assert!((contact.brush.diameter - 64.0).abs() < 1e-3, "reply_at={reply_at}");
        let got: Vec<_> = inks.iter().map(|(o, i)| (*o, i.diameter)).collect();
        match reply_at {
            "before_m3" => assert_eq!(got, vec![(2, 43.0)], "reply before Move 3 gives 43 from ordinal 2"),
            "after_m3" => assert_eq!(got, vec![(2, 18.0), (3, 43.0)], "reply after Move 3 gives 18 at ordinal 2 and 43 at ordinal 3"),
            _ => {
                assert_eq!(got, vec![(2, 18.0)], "reply after Up keeps 18 at ordinal 2");
                s.engine.recording.lock().unwrap().saved();
                s.engine.recording.lock().unwrap().start("next").unwrap();
                pen_at(&mut s, 10, PenPhase::Down, [90., 160.]);
                pen_at(&mut s, 11, PenPhase::Up, [140., 160.]);
                settle(&mut s);
                s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
                let (next_contact, next_inks) = recorded_contact_and_inks(&s);
                assert!((next_contact.brush.diameter - 43.0).abs() < 1e-3, "next stroke starts at 43 after reply");
                assert!(next_inks.is_empty());
            }
        }
    }

    let mut after_m3 = session(Platform::Gtk);
    after_m3.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    after_m3.dispatch(UiAction::SetBrushSize { value: 18.0 }).unwrap();
    let size_id = hold_size_slider(&mut after_m3, 634, 18.0, 64.0);
    after_m3.engine.recording.lock().unwrap().start("test").unwrap();
    after_m3.renderer_mut().painting_unready = true;
    pen_at(&mut after_m3, 1, PenPhase::Down, [90., 120.]);
    pen_at(&mut after_m3, 2, PenPhase::Move, [150., 120.]);
    assert!(after_m3.dispatch(ControlInput::cancel(size_id)).unwrap().control_admitted);
    pen_at(&mut after_m3, 3, PenPhase::Move, [220., 120.]);
    after_m3.dispatch(UiAction::SetBrushSize { value: 43.0 }).unwrap();
    pen_at(&mut after_m3, 4, PenPhase::Move, [290., 120.]);
    pen_at(&mut after_m3, 5, PenPhase::Up, [340., 120.]);
    after_m3.renderer_mut().painting_unready = false;
    settle(&mut after_m3);
    after_m3.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
    let (_, after_inks) = recorded_contact_and_inks(&after_m3);
    assert_eq!(after_inks.iter().map(|(o, i)| (*o, i.diameter)).collect::<Vec<_>>(), vec![(2, 18.0), (3, 43.0)], "setter after Move 3 gives 18 at ordinal 2 and 43 at ordinal 3");
}

#[test]
fn held_size_drag_with_panel_background_switch_and_cancel_keeps_new_secondary_without_retroactive_change() {
    let setup = || {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::DoubleLoadedAcrylicFlat as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.95, 0.1, 0.1, 1.0] }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.1, 0.85, 0.15, 1.0] }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
        settle(&mut s);
        s.renderer_mut().recorded_dabs.clear();
        s
    };

    let mut s = setup();
    let size_cid = UiSession::<Recorder>::setting_contact_id(7).unwrap();
    pen_at(&mut s, 1, PenPhase::Down, [100., 200.]);
    pen_at(&mut s, 2, PenPhase::Move, [160., 200.]);
    s.frame(1, 1).unwrap();
    s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(64.0), gesture_id: 7 }).unwrap();
    pen_at(&mut s, 3, PenPhase::Move, [240., 200.]);
    s.frame(2, 1).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    s.dispatch(UiAction::SetColor { rgba: [0.1, 0.2, 0.95, 1.0] }).unwrap();
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
    pen_at(&mut s, 4, PenPhase::Move, [320., 200.]);
    s.frame(3, 1).unwrap();
    s.dispatch(ControlInput::cancel(size_cid)).unwrap();
    assert!((s.state.brush.diameter - 24.0).abs() < 0.5);
    pen_at(&mut s, 5, PenPhase::Move, [420., 200.]);
    pen_at(&mut s, 6, PenPhase::Up, [460., 200.]);
    settle(&mut s);
    let dabs = &s.renderer_mut().recorded_dabs;
    let early = dabs.iter().find(|d| d.center.x < 150.).unwrap();
    let wide = dabs.iter().filter(|d| (200.0..300.0).contains(&d.center.x)).map(|d| d.radii[0]).fold(0.0f32, f32::max);
    let after_cancel = dabs.iter().rev().find(|d| d.center.x > 400.).unwrap();
    assert!(early.live.base_colors().is_none(), "opening prints stay at Down secondary");
    assert!(wide > after_cancel.radii[0] * 1.6, "held Size grew then Cancel restored width: wide={wide} tail={}", after_cancel.radii[0]);
    let tail_sec = after_cancel.live.base_colors().expect("tail keeps new blue secondary after Size Cancel")[1];
    assert!(tail_sec[2] > 0.8 && tail_sec[1] < 0.3, "new secondary stays blue: {tail_sec:?}");

    let mut s2 = setup();
    let size_cid2 = UiSession::<Recorder>::setting_contact_id(8).unwrap();
    pen_at(&mut s2, 1, PenPhase::Down, [100., 200.]);
    pen_at(&mut s2, 2, PenPhase::Move, [160., 200.]);
    s2.frame(1, 1).unwrap();
    s2.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(64.0), gesture_id: 8 }).unwrap();
    s2.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    s2.dispatch(UiAction::SetColor { rgba: [0.1, 0.2, 0.95, 1.0] }).unwrap();
    s2.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
    pen_at(&mut s2, 3, PenPhase::Move, [280., 200.]);
    pen_at(&mut s2, 4, PenPhase::Up, [320., 200.]);
    s2.frame(2, 1).unwrap();
    s2.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    s2.dispatch(UiAction::SetColor { rgba: [0.95, 0.9, 0.05, 1.0] }).unwrap();
    s2.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();
    s2.dispatch(ControlInput::cancel(size_cid2)).unwrap();
    settle(&mut s2);
    let dabs2 = &s2.renderer_mut().recorded_dabs;
    let first2 = dabs2.iter().find(|d| d.center.x < 150.).unwrap();
    let last2 = dabs2.last().unwrap();
    assert!(first2.live.base_colors().is_none(), "opening prints are not retroactively recolored");
    let end_sec = last2.live.base_colors().expect("tail keeps blue secondary")[1];
    assert!(end_sec[2] > 0.8 && end_sec[0] < 0.2, "lifting pen before later background switch prevents retroactive yellow: {end_sec:?}");
}

#[test]
fn liquify_held_size_and_strength_cancel_rename_and_frozen_momentum_coast() {
    let setup = |momentum: f32| {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::Liquify);
        s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 16.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "strength".into(), value: 0.2 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "momentum".into(), value: momentum }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        settle(&mut s);
        let b = s.engine.configured_brush();
        assert!((b.flow - 1.0).abs() < 1e-5 && (b.deform.strength - 0.2).abs() < 1e-4);
        s.renderer_mut().recorded_dabs.clear();
        s.renderer_mut().canvas_batches.clear();
        s
    };
    let at = |s: &UiSession<Recorder>, seq: u64, phase: PenPhase, pos: [f32; 2], ns: u64| PenEvent {
        timestamp_ns: ns, surface_position: layer_core::Point { x: pos[0], y: pos[1] },
        ..fixed_event(s, seq, phase)
    };
    let sz_act = |phase, value, g| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: g };
    let st_act = |phase, value, g| UiAction::ToolSettingContact { id: "strength".into(), phase, value, gesture_id: g };

    for behind_rename in [false, true] {
        let mut s = setup(0.0);
        if behind_rename { start_rename_main_to_desk(&mut s); }
        let scid = UiSession::<Recorder>::setting_contact_id(11).unwrap();
        let fcid = UiSession::<Recorder>::setting_contact_id(12).unwrap();
        s.pen(at(&s, 1, PenPhase::Down, [100., 200.], 10_000_000));
        s.pen(at(&s, 2, PenPhase::Move, [140., 200.], 20_000_000));
        s.frame(20_000_000, 20_000_000).unwrap();
        s.dispatch(sz_act(ContactPhase::Down, Some(64.0), 11)).unwrap();
        s.dispatch(st_act(ContactPhase::Down, Some(0.8), 12)).unwrap();
        s.pen(at(&s, 3, PenPhase::Move, [200., 200.], 30_000_000));
        s.dispatch(sz_act(ContactPhase::Move, Some(48.0), 11)).unwrap();
        s.pen(at(&s, 4, PenPhase::Move, [260., 200.], 40_000_000));
        s.dispatch(ControlInput::cancel(scid)).unwrap();
        s.pen(at(&s, 5, PenPhase::Move, [320., 200.], 50_000_000));
        s.pen(at(&s, 6, PenPhase::Up, [340., 200.], 60_000_000));
        s.dispatch(ControlInput::up(fcid, st_act(ContactPhase::Up, Some(0.8), 12))).unwrap();
        if behind_rename { accept_pending_brush_op(&mut s); }
        settle(&mut s);
        let dabs: Vec<_> = s.renderer_mut().canvas_batches.iter()
            .filter(|(_, st, _)| st.execution == layer_core::BrushExecution::Liquify)
            .flat_map(|(_, _, d)| d.iter()).copied().collect();
        let early = dabs.iter().find(|d| d.center.x < 135.).expect("opening dab");
        let mid_wide = dabs.iter().find(|d| (180.0..220.0).contains(&d.center.x)).expect("wide dab");
        let mid_48 = dabs.iter().find(|d| (240.0..270.0).contains(&d.center.x)).expect("48 dab");
        let after_cancel = dabs.iter().rev().find(|d| d.center.x > 315.).expect("post-cancel dab");
        assert!((early.material[3] - 0.2).abs() < 0.05, "rename={behind_rename}: Down force is 0.2: {}", early.material[3]);
        assert!(mid_wide.radii[0] > 24. && (mid_wide.material[3] - 0.8).abs() < 0.08, "rename={behind_rename}: wide dab keeps 0.8: {mid_wide:?}");
        assert!((mid_48.radii[0] - 24.0).abs() < 5. && (mid_48.material[3] - 0.8).abs() < 0.08, "rename={behind_rename}: Size-only Move keeps force 0.8, not flow 1.0: {mid_48:?}");
        assert!((after_cancel.radii[0] - 8.0).abs() < 2. && (after_cancel.material[3] - 0.8).abs() < 0.08, "rename={behind_rename}: Cancel Size restores width and keeps force 0.8: {after_cancel:?}");

        let mut rev = setup(0.0);
        if behind_rename { start_rename_main_to_desk(&mut rev); }
        let scid2 = UiSession::<Recorder>::setting_contact_id(13).unwrap();
        let fcid2 = UiSession::<Recorder>::setting_contact_id(14).unwrap();
        rev.pen(at(&rev, 1, PenPhase::Down, [100., 200.], 10_000_000));
        rev.pen(at(&rev, 2, PenPhase::Move, [140., 200.], 20_000_000));
        rev.dispatch(sz_act(ContactPhase::Down, Some(64.0), 13)).unwrap();
        rev.dispatch(st_act(ContactPhase::Down, Some(0.8), 14)).unwrap();
        rev.pen(at(&rev, 3, PenPhase::Move, [200., 200.], 30_000_000));
        rev.dispatch(ControlInput::cancel(fcid2)).unwrap();
        rev.pen(at(&rev, 4, PenPhase::Move, [280., 200.], 40_000_000));
        rev.pen(at(&rev, 5, PenPhase::Up, [300., 200.], 50_000_000));
        rev.dispatch(ControlInput::up(scid2, sz_act(ContactPhase::Up, Some(64.0), 13))).unwrap();
        if behind_rename { accept_pending_brush_op(&mut rev); }
        settle(&mut rev);
        let rev_dabs: Vec<_> = rev.renderer_mut().canvas_batches.iter()
            .filter(|(_, st, _)| st.execution == layer_core::BrushExecution::Liquify)
            .flat_map(|(_, _, d)| d.iter()).copied().collect();
        let rev_tail = rev_dabs.iter().rev().find(|d| d.center.x > 275.).expect("post-strength-cancel dab");
        assert!(rev_tail.radii[0] > 28. && (rev_tail.material[3] - 0.2).abs() < 0.08, "rename={behind_rename}: Cancel Strength restores 0.2 at new width 64: {rev_tail:?}");

        let mut both_after = setup(0.5);
        if behind_rename { start_rename_main_to_desk(&mut both_after); }
        let scid3 = UiSession::<Recorder>::setting_contact_id(15).unwrap();
        let fcid3 = UiSession::<Recorder>::setting_contact_id(16).unwrap();
        both_after.pen(at(&both_after, 1, PenPhase::Down, [100., 200.], 10_000_000));
        both_after.pen(at(&both_after, 2, PenPhase::Move, [160., 200.], 20_000_000));
        both_after.dispatch(sz_act(ContactPhase::Down, Some(32.0), 15)).unwrap();
        both_after.dispatch(st_act(ContactPhase::Down, Some(0.8), 16)).unwrap();
        both_after.pen(at(&both_after, 3, PenPhase::Move, [240., 200.], 30_000_000));
        both_after.pen(at(&both_after, 4, PenPhase::Up, [246., 200.], 32_000_000));
        both_after.frame(32_000_000, 32_000_000).unwrap();
        both_after.dispatch(sz_act(ContactPhase::Move, Some(128.0), 15)).unwrap();
        both_after.dispatch(st_act(ContactPhase::Move, Some(0.0), 16)).unwrap();
        both_after.dispatch(ControlInput::cancel(scid3)).unwrap();
        both_after.dispatch(ControlInput::cancel(fcid3)).unwrap();
        if behind_rename { accept_pending_brush_op(&mut both_after); }
        let mut now = 32_000_000u64;
        for _ in 0..30 {
            now += 16_666_667;
            both_after.frame(now, now).unwrap();
            if !both_after.engine.has_active_stroke() && !both_after.holding_input() { break; }
        }
        settle(&mut both_after);
        let coast_dabs: Vec<_> = both_after.renderer_mut().canvas_batches.iter()
            .filter(|(_, st, _)| st.execution == layer_core::BrushExecution::Liquify)
            .flat_map(|(_, _, d)| d.iter()).copied().collect();
        assert!(coast_dabs.len() > 18, "rename={behind_rename}: expected body plus 18 coast steps, got {}", coast_dabs.len());
        let tail = &coast_dabs[coast_dabs.len() - 18..];
        let sum_dx: f32 = tail.iter().map(|d| d.motion[0]).sum();
        assert!((sum_dx - 16.0).abs() < 1e-3, "rename={behind_rename}: frozen coast keeps 32*0.5=16px travel cap: {sum_dx}");
        assert!(tail.windows(2).all(|w| (w[0].motion[0] - w[1].motion[0]).abs() < 1e-4 && w[0].material[3] > w[1].material[3]), "rename={behind_rename}: frozen coast decays monotonically across all 18 steps");
        assert!(tail.iter().all(|d| (d.radii[0] - 16.0).abs() < 1e-3), "rename={behind_rename}: late Size 128/Cancel cannot rewrite coast radii");
        assert!(tail[0].material[3] > 0.7, "rename={behind_rename}: late Strength 0/Cancel cannot zero frozen coast: {}", tail[0].material[3]);
    }
}

#[test]
fn unready_live_colors_keep_old_color_while_size_follows_and_apply_when_ready() {
    let pick_blue_on_wheel = |s: &mut UiSession<Recorder>, cid_num: u64| {
        let space = s.engine.document().composition().color.space;
        let wheel_id = UiSession::<Recorder>::test_contact_id(cid_num);
        let scope = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(wheel_id));
        let ring_blue = [80.0 - 74.0 * 0.5, 80.0 + 74.0 * 0.866];
        s.dispatch(UiAction::ScopedColorContact {
            scope,
            phase: ContactPhase::Down,
            action: Some(ColorAction::PickWheel { part: ColorWheelPart::Hue, point: ring_blue, size: 160. }),
        }).unwrap();
        s.dispatch(UiAction::ScopedColorContact {
            scope,
            phase: ContactPhase::Move,
            action: Some(ColorAction::PickWheel { part: ColorWheelPart::Hue, point: ring_blue, size: 160. }),
        }).unwrap();
        s.dispatch(UiAction::ScopedColorContact {
            scope,
            phase: ContactPhase::Up,
            action: Some(ColorAction::PickWheel { part: ColorWheelPart::Hue, point: ring_blue, size: 160. }),
        }).unwrap();
        let linear = s.state.colors.definition().linear_in(space).unwrap();
        assert!(linear[2] > 0.5 && linear[0] < 0.25, "wheel pick must be blue: {linear:?}");
        linear
    };
    let is_red = |c: [f32; 4]| c[0] > 0.6 && c[2] < 0.2;
    let is_blue = |c: [f32; 4]| c[2] > 0.5 && c[0] < 0.25;
    let setup = |preset: DefaultBrushPreset, timed_hz: Option<f32>| {
        let mut s = session(Platform::Gtk);
        s.select_brush(preset as u32).unwrap();
        if let Some(hz) = timed_hz {
            let p = s.state.brush.preset;
            s.try_mutate_session(|m| m.tools.set_override(p, "timed_emission", hz, m.localization)).unwrap();
            s.reconfigure_active_brush().unwrap();
        }
        s.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.95, 0.08, 0.08, 1.0] }).unwrap();
        settle(&mut s);
        s.state.color_library.history.clear();
        s.renderer_mut().recorded_dabs.clear();
        s.renderer_mut().canvas_batches.clear();
        s
    };

    {
        let mut s = setup(DefaultBrushPreset::Paintbrush, None);
        s.renderer_mut().live_colors_unready = true;
        pen_at(&mut s, 1, PenPhase::Down, [80., 120.]);
        pen_at(&mut s, 2, PenPhase::Move, [140., 120.]);
        s.frame(10_000_000, 10_000_000).unwrap();
        let early_r = s.renderer_mut().recorded_dabs.last().unwrap().radii[0];
        assert!(s.renderer_mut().recorded_dabs.iter().all(|d| is_red(d.color_rgba_linear)));

        pick_blue_on_wheel(&mut s, 701);
        s.dispatch(UiAction::SetBrushSize { value: 72.0 }).unwrap();
        let before_wide = s.renderer_mut().recorded_dabs.len();
        pen_at(&mut s, 3, PenPhase::Move, [240., 120.]);
        s.frame(20_000_000, 20_000_000).unwrap();
        let mid_dabs = &s.renderer_mut().recorded_dabs[before_wide..];
        assert!(!mid_dabs.is_empty());
        assert!(mid_dabs.iter().any(|d| d.radii[0] > early_r * 1.8), "Size must follow immediately while colors are unready: early={early_r} mid={mid_dabs:?}");
        assert!(mid_dabs.iter().all(|d| is_red(d.color_rgba_linear)), "color must stay red while unready");

        s.renderer_mut().live_colors_unready = false;
        let before_blue = s.renderer_mut().recorded_dabs.len();
        pen_at(&mut s, 4, PenPhase::Move, [340., 120.]);
        s.frame(30_000_000, 30_000_000).unwrap();
        let late_dabs = &s.renderer_mut().recorded_dabs[before_blue..];
        assert!(late_dabs.iter().any(|d| is_blue(d.color_rgba_linear)), "next sample must switch to blue once ready: {late_dabs:?}");
        pen_at(&mut s, 5, PenPhase::Up, [380., 120.]);
        settle(&mut s);
    }

    {
        let mut s = setup(DefaultBrushPreset::Paintbrush, None);
        s.renderer_mut().live_colors_unready = true;
        pen_at(&mut s, 1, PenPhase::Down, [80., 120.]);
        pen_at(&mut s, 2, PenPhase::Move, [140., 120.]);
        s.frame(10_000_000, 10_000_000).unwrap();
        pick_blue_on_wheel(&mut s, 702);
        s.dispatch(UiAction::SetBrushSize { value: 72.0 }).unwrap();
        pen_at(&mut s, 3, PenPhase::Move, [240., 120.]);
        pen_at(&mut s, 4, PenPhase::Up, [280., 120.]);
        settle(&mut s);
        assert!(!s.renderer_mut().recorded_dabs.is_empty());
        assert!(s.renderer_mut().recorded_dabs.iter().all(|d| is_red(d.color_rgba_linear)), "stroke lifted before ready stays red");
        let space = s.engine.document().composition().color.space;
        let recent: Vec<[f32; 4]> = s.state.color_library.history.iter().map(|c| c.linear_in(space).unwrap()).collect();
        assert!(!recent.is_empty() && recent.iter().all(|&c| is_red(c)), "Recent colors record only red: {recent:?}");

        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 10, PenPhase::Down, [80., 200.]);
        pen_at(&mut s, 11, PenPhase::Move, [200., 200.]);
        pen_at(&mut s, 12, PenPhase::Up, [240., 200.]);
        settle(&mut s);
        assert!(!s.renderer_mut().recorded_dabs.is_empty());
        assert!(s.renderer_mut().recorded_dabs.iter().all(|d| is_blue(d.color_rgba_linear)), "next Down takes the panel blue");
    }

    let at = |s: &UiSession<Recorder>, seq: u64, phase: PenPhase, pos: [f32; 2], ns: u64| PenEvent {
        timestamp_ns: ns,
        surface_position: layer_core::Point { x: pos[0], y: pos[1] },
        ..fixed_event(s, seq, phase)
    };
    let t0 = 1_000_000_000u64;

    {
        let mut s = setup(DefaultBrushPreset::Airbrush, Some(100.0));
        s.renderer_mut().live_colors_unready = true;
        s.pen(at(&s, 1, PenPhase::Down, [120., 120.], t0));
        s.frame(t0 + 20_000_000, t0 + 20_000_000).unwrap();
        let early_r = s.renderer_mut().recorded_dabs.last().unwrap().radii[0];
        assert!(s.renderer_mut().recorded_dabs.iter().all(|d| is_red(d.color_rgba_linear)));

        pick_blue_on_wheel(&mut s, 703);
        s.dispatch(UiAction::SetBrushSize { value: 72.0 }).unwrap();
        s.renderer_mut().canvas_batches.clear();
        s.frame(t0 + 160_000_000, t0 + 160_000_000).unwrap();
        let rest_unready: Vec<_> = s.renderer_mut().canvas_batches.iter().flat_map(|(_, _, d)| d.iter()).copied().collect();
        assert!(!rest_unready.is_empty(), "resting Airbrush must keep spraying while unready");
        assert!(rest_unready.iter().any(|d| d.radii[0] > early_r * 1.8), "resting Airbrush Size follows immediately");
        assert!(rest_unready.iter().all(|d| is_red(d.color_rgba_linear)), "resting Airbrush stays red while unready");

        s.renderer_mut().live_colors_unready = false;
        s.renderer_mut().canvas_batches.clear();
        s.frame(t0 + 240_000_000, t0 + 240_000_000).unwrap();
        let rest_ready: Vec<_> = s.renderer_mut().canvas_batches.iter().flat_map(|(_, _, d)| d.iter()).copied().collect();
        assert!(!rest_ready.is_empty(), "resting Airbrush must spray once ready");
        assert!(rest_ready.iter().any(|d| is_blue(d.color_rgba_linear)), "resting Airbrush switches to blue once ready: {rest_ready:?}");
        s.pen(at(&s, 2, PenPhase::Up, [120., 120.], t0 + 260_000_000));
        settle(&mut s);
    }

    {
        let mut s = setup(DefaultBrushPreset::Airbrush, Some(100.0));
        s.renderer_mut().live_colors_unready = true;
        s.pen(at(&s, 1, PenPhase::Down, [120., 120.], t0));
        s.frame(t0 + 20_000_000, t0 + 20_000_000).unwrap();
        pick_blue_on_wheel(&mut s, 704);
        s.dispatch(UiAction::SetBrushSize { value: 72.0 }).unwrap();
        s.frame(t0 + 160_000_000, t0 + 160_000_000).unwrap();
        s.pen(at(&s, 2, PenPhase::Up, [120., 120.], t0 + 180_000_000));
        settle(&mut s);
        assert!(s.renderer_mut().recorded_dabs.iter().all(|d| is_red(d.color_rgba_linear)), "resting Airbrush lifted before ready stays red");
        let space = s.engine.document().composition().color.space;
        let recent: Vec<[f32; 4]> = s.state.color_library.history.iter().map(|c| c.linear_in(space).unwrap()).collect();
        assert!(!recent.is_empty() && recent.iter().all(|&c| is_red(c)), "resting Airbrush Recent colors record only red: {recent:?}");

        s.renderer_mut().recorded_dabs.clear();
        s.pen(at(&s, 10, PenPhase::Down, [120., 200.], t0 + 300_000_000));
        s.frame(t0 + 340_000_000, t0 + 340_000_000).unwrap();
        s.pen(at(&s, 11, PenPhase::Up, [120., 200.], t0 + 360_000_000));
        settle(&mut s);
        assert!(!s.renderer_mut().recorded_dabs.is_empty());
        assert!(s.renderer_mut().recorded_dabs.iter().all(|d| is_blue(d.color_rgba_linear)), "next Airbrush Down takes panel blue");
    }
}

fn setup_two_layer_stamp_copy_session(pooled: bool) -> (
    UiSession<Recorder>,
    OccurrenceHandle,
    SourceTarget,
    OccurrenceHandle,
    SourceTarget,
) {
    let mut s = session(Platform::Gtk);
    s.renderer_mut().tiled_sources = true;
    s.engine
        .set_instant_feedback(layer_engine::InstantFeedbackConfig {
            enabled: false,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();
    s.frame(1, 1).unwrap();
    let layer_a = s.engine.document().working.occurrence.unwrap();
    let target_a = s.engine.document().working.target.unwrap();
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let layer_b = s.engine.document().working.occurrence.unwrap();
    let target_b = s.engine.document().working.target.unwrap();
    layer(&mut s, LayerAction::Select { id: occurrence_token(layer_a), mask: false });
    if pooled {
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 2400.0 }).unwrap();
    } else {
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 32.0 }).unwrap();
    }
    s.dispatch(UiAction::SetColor { rgba: [1.0, 0.0, 0.0, 1.0] }).unwrap();
    settle(&mut s);
    (s, layer_a, target_a, layer_b, target_b)
}
#[test]
fn pending_stamp_copy_allows_ordered_layer_select_color_and_eligible_down_and_same_layer() {
    let blue = [0.0, 0.0, 1.0, 1.0];
    for pooled in [true, false] {
        for queued_during_settle in [false, true] {
            let tag = format!("pooled={pooled} queued={queued_during_settle}");
            let (mut s, _layer_a, target_a, layer_b, target_b) = setup_two_layer_stamp_copy_session(pooled);
            let layer_b_id = occurrence_token(layer_b);
            let undo_base = s.engine.undo_len();
            s.renderer_mut().hold_captures = true;
            pen_at(&mut s, 1, PenPhase::Down, [180., 220.]);
            pen_at(&mut s, 2, PenPhase::Move, [240., 220.]);
            pen_at(&mut s, 3, PenPhase::Up, [280., 220.]);
            s.frame(20_000_000, 20_000_000).unwrap();
            assert!(s.engine.raster_backing_pending(), "{tag}");
            let tile1 = if queued_during_settle {
                s.renderer_mut().settling = true;
                s.dispatch(UiAction::SelectLayer { id: layer_b_id }).unwrap();
                s.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
                pen_at(&mut s, 4, PenPhase::Down, [320., 300.]);
                pen_at(&mut s, 5, PenPhase::Move, [380., 300.]);
                pen_at(&mut s, 6, PenPhase::Up, [420., 300.]);
                assert_ne!(s.engine.document().working.occurrence, Some(layer_b), "{tag}");
                assert!(!s.engine.has_active_stroke(), "{tag}");
                let (_, _, tile1) = publish_unbacked_held(&mut s);
                s.renderer_mut().settling = false;
                assert!(s.engine.settled_stamp_copy_pending(), "{tag}");
                assert_eq!(s.frame_demand(), layer_render::FrameDemand::Work, "{tag}");
                s.renderer_mut().recorded_dabs.clear();
                s.frame(40_000_000, 40_000_000).unwrap();
                assert!(s.holding_input(), "{tag}: Up stays in deferred_edits until host copy completes");
                tile1
            } else {
                let (_, _, tile1) = publish_unbacked_held(&mut s);
                assert!(s.engine.settled_stamp_copy_pending(), "{tag}");
                s.dispatch(UiAction::SelectLayer { id: layer_b_id }).unwrap();
                s.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
                assert_eq!(s.engine.document().working.occurrence, Some(layer_b), "{tag}");
                s.renderer_mut().recorded_dabs.clear();
                pen_at(&mut s, 4, PenPhase::Down, [320., 300.]);
                pen_at(&mut s, 5, PenPhase::Move, [380., 300.]);
                pen_at(&mut s, 6, PenPhase::Up, [420., 300.]);
                s.frame(40_000_000, 40_000_000).unwrap();
                tile1
            };
            assert_eq!(s.engine.document().working.occurrence, Some(layer_b), "{tag}");
            assert!(s.engine.has_active_stroke(), "{tag}: second contact starts without waiting for host copy");
            assert_eq!(s.engine.metrics().committed_strokes, 1, "{tag}: second Up stays behind host copy");
            assert_eq!(s.engine.undo_len(), undo_base, "{tag}");
            assert!(!s.renderer_mut().recorded_dabs.is_empty(), "{tag}");
            let blue_linear = s.engine.configured_brush().color_rgba_linear;
            assert!(
                s.renderer_mut().recorded_dabs.iter().all(|d| (d.color_rgba_linear[2] - blue_linear[2]).abs() < 1e-4),
                "{tag}: second stroke uses new color"
            );
            back_held_tile(&tile1, 77);
            s.renderer_mut().hold_captures = false;
            settle(&mut s);
            assert!(!s.engine.has_active_stroke() && !s.holding_input() && s.deferred_edits.is_empty(), "{tag}");
            assert_eq!(s.engine.metrics().committed_strokes, 2, "{tag}");
            assert_eq!(s.engine.undo_len(), undo_base + 2, "{tag}");
            assert_ne!(s.engine.document().target_raster(target_a).unwrap().identity(), 0);
            assert_ne!(s.engine.document().target_raster(target_b).unwrap().identity(), 0);
        }
        let (mut same, layer_a, target_a, _layer_b, _target_b) = setup_two_layer_stamp_copy_session(pooled);
        let undo_base = same.engine.undo_len();
        same.renderer_mut().hold_captures = true;
        pen_at(&mut same, 1, PenPhase::Down, [180., 220.]);
        pen_at(&mut same, 2, PenPhase::Move, [240., 220.]);
        pen_at(&mut same, 3, PenPhase::Up, [280., 220.]);
        same.frame(20_000_000, 20_000_000).unwrap();
        let (_, pub1, tile1) = publish_unbacked_held(&mut same);
        assert!(same.engine.settled_stamp_copy_pending());
        same.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
        same.renderer_mut().recorded_dabs.clear();
        pen_at(&mut same, 4, PenPhase::Down, [320., 300.]);
        pen_at(&mut same, 5, PenPhase::Move, [380., 300.]);
        pen_at(&mut same, 6, PenPhase::Up, [420., 300.]);
        same.frame(40_000_000, 40_000_000).unwrap();
        assert_eq!(same.engine.document().working.occurrence, Some(layer_a));
        assert!(same.engine.has_active_stroke());
        assert!(!same.renderer_mut().recorded_dabs.is_empty());
        assert_eq!(same.engine.metrics().committed_strokes, 1);
        back_held_tile(&tile1, 91);
        same.renderer_mut().hold_captures = false;
        settle(&mut same);
        assert_eq!(same.engine.undo_len(), undo_base + 2);
        assert_ne!(same.engine.document().target_raster(target_a).unwrap().identity(), pub1.identity());
        let (mut edit_wait, layer_a, _ta, _lb, _tb) = setup_two_layer_stamp_copy_session(pooled);
        let before_opacity = edit_wait.engine.document().scene().occurrence(layer_a).unwrap().opacity;
        edit_wait.renderer_mut().hold_captures = true;
        pen_at(&mut edit_wait, 1, PenPhase::Down, [180., 220.]);
        pen_at(&mut edit_wait, 2, PenPhase::Up, [260., 220.]);
        edit_wait.frame(20_000_000, 20_000_000).unwrap();
        let (_, _, edit_tile) = publish_unbacked_held(&mut edit_wait);
        assert!(edit_wait.engine.settled_stamp_copy_pending());
        edit_wait.dispatch(UiAction::SetLayerOpacity { id: None, opacity: 0.4 }).unwrap();
        assert_eq!(edit_wait.engine.document().scene().occurrence(layer_a).unwrap().opacity, before_opacity);
        back_held_tile(&edit_tile, 55);
        edit_wait.renderer_mut().hold_captures = false;
        settle(&mut edit_wait);
        assert!((edit_wait.engine.document().scene().occurrence(layer_a).unwrap().opacity - 0.4).abs() < 1e-4);
    }
}
#[test]
fn pending_stamp_copy_undo_between_strokes_and_failed_copy_keep_clean_paint() {
    let blue = [0.0, 0.0, 1.0, 1.0];
    for pooled in [true, false] {
        let (mut s, _layer_a, target_a, layer_b, target_b) = setup_two_layer_stamp_copy_session(pooled);
        let s0_a = s.engine.document().target_raster(target_a).unwrap().identity();
        let s0_b = s.engine.document().target_raster(target_b).unwrap().identity();
        let layer_b_id = occurrence_token(layer_b);
        let undo_base = s.engine.undo_len();
        s.renderer_mut().hold_captures = true;
        pen_at(&mut s, 1, PenPhase::Down, [180., 220.]);
        pen_at(&mut s, 2, PenPhase::Move, [240., 220.]);
        pen_at(&mut s, 3, PenPhase::Up, [280., 220.]);
        s.frame(20_000_000, 20_000_000).unwrap();
        let (_, _, tile1) = publish_unbacked_held(&mut s);
        assert!(s.engine.settled_stamp_copy_pending());
        invoke(&mut s, CommandId::Undo);
        s.dispatch(UiAction::SelectLayer { id: layer_b_id }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
        pen_at(&mut s, 4, PenPhase::Down, [320., 300.]);
        pen_at(&mut s, 5, PenPhase::Move, [380., 300.]);
        pen_at(&mut s, 6, PenPhase::Up, [420., 300.]);
        s.frame(40_000_000, 40_000_000).unwrap();
        assert!(!s.engine.has_active_stroke(), "pooled={pooled}: Undo must stay ahead of later selection and Down");
        assert_ne!(s.engine.document().working.occurrence, Some(layer_b));
        back_held_tile(&tile1, 64);
        s.renderer_mut().hold_captures = false;
        settle(&mut s);
        assert_eq!(s.engine.undo_len(), undo_base + 1, "pooled={pooled}: Undo undid S1 before S2 ran");
        assert_eq!(s.engine.document().target_raster(target_a).unwrap().identity(), s0_a);
        assert_ne!(s.engine.document().target_raster(target_b).unwrap().identity(), s0_b);
        let (mut s2, _la, target_a2, layer_b2, target_b2) = setup_two_layer_stamp_copy_session(pooled);
        let s0_b2 = s2.engine.document().target_raster(target_b2).unwrap().identity();
        let layer_b2_id = occurrence_token(layer_b2);
        let undo_base2 = s2.engine.undo_len();
        s2.renderer_mut().hold_captures = true;
        pen_at(&mut s2, 1, PenPhase::Down, [180., 220.]);
        pen_at(&mut s2, 2, PenPhase::Move, [240., 220.]);
        pen_at(&mut s2, 3, PenPhase::Up, [280., 220.]);
        s2.frame(20_000_000, 20_000_000).unwrap();
        let (_, pub1_2, tile1_2) = publish_unbacked_held(&mut s2);
        s2.dispatch(UiAction::SelectLayer { id: layer_b2_id }).unwrap();
        s2.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
        pen_at(&mut s2, 4, PenPhase::Down, [320., 300.]);
        pen_at(&mut s2, 5, PenPhase::Move, [380., 300.]);
        pen_at(&mut s2, 6, PenPhase::Up, [420., 300.]);
        invoke(&mut s2, CommandId::Undo);
        s2.frame(40_000_000, 40_000_000).unwrap();
        assert!(s2.engine.has_active_stroke());
        back_held_tile(&tile1_2, 64);
        s2.renderer_mut().hold_captures = false;
        settle(&mut s2);
        assert_eq!(s2.engine.undo_len(), undo_base2 + 1, "pooled={pooled}: Undo after S2 Up must undo S2 and keep S1");
        assert_eq!(s2.engine.document().target_raster(target_a2).unwrap().identity(), pub1_2.identity());
        assert_eq!(s2.engine.document().target_raster(target_b2).unwrap().identity(), s0_b2);
        for same_layer in [false, true] {
            let (mut f, _fa, fta, fb, ftb) = setup_two_layer_stamp_copy_session(pooled);
            let fs0_a = f.engine.document().target_raster(fta).unwrap().identity();
            let fs0_b = f.engine.document().target_raster(ftb).unwrap().identity();
            let fbase = f.engine.undo_len();
            f.renderer_mut().hold_captures = true;
            pen_at(&mut f, 1, PenPhase::Down, [180., 220.]);
            pen_at(&mut f, 2, PenPhase::Move, [240., 220.]);
            pen_at(&mut f, 3, PenPhase::Up, [280., 220.]);
            f.frame(20_000_000, 20_000_000).unwrap();
            let (_, fpub1, ftile1) = publish_unbacked_held(&mut f);
            if !same_layer {
                f.dispatch(UiAction::SelectLayer { id: occurrence_token(fb) }).unwrap();
            }
            f.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
            pen_at(&mut f, 4, PenPhase::Down, [320., 300.]);
            pen_at(&mut f, 5, PenPhase::Move, [380., 300.]);
            pen_at(&mut f, 6, PenPhase::Up, [420., 300.]);
            f.frame(40_000_000, 40_000_000).unwrap();
            assert!(f.engine.has_active_stroke());
            ftile1.publish(Err("host copy failed".into())).unwrap();
            f.renderer_mut().hold_captures = false;
            f.renderer_mut().reset_submits = 0;
            f.renderer_mut().restored_rasters.clear();
            settle(&mut f);
            assert!(!f.engine.has_active_stroke() && f.deferred_edits.is_empty());
            assert_eq!(f.engine.undo_len(), fbase + 1, "pooled={pooled} same_layer={same_layer}");
            assert!(f.renderer_mut().restored_rasters.contains(&(fta, fs0_a)));
            if same_layer {
                assert!(f.renderer_mut().reset_submits > 0);
                assert_ne!(f.engine.document().target_raster(fta).unwrap().identity(), fs0_a);
                assert_ne!(f.engine.document().target_raster(fta).unwrap().identity(), fpub1.identity());
                invoke(&mut f, CommandId::Undo);
                settle(&mut f);
                assert_eq!(f.engine.document().target_raster(fta).unwrap().identity(), fs0_a);
            } else {
                assert_eq!(f.engine.document().target_raster(fta).unwrap().identity(), fs0_a);
                assert_ne!(f.engine.document().target_raster(ftb).unwrap().identity(), fs0_b);
            }
        }
    }
}
#[test]
fn pending_stamp_copy_save_close_and_ineligible_brush_wait_for_host_copy() {
    let blue = [0.0, 0.0, 1.0, 1.0];
    let save_ids = |s: &UiSession<Recorder>| {
        s.state
            .requests
            .iter()
            .filter_map(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } }).then_some(r.id))
            .collect::<Vec<_>>()
    };
    let close_ids = |s: &UiSession<Recorder>| {
        s.state
            .requests
            .iter()
            .filter_map(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::ConfirmClose { .. } }).then_some(r.id))
            .collect::<Vec<_>>()
    };
    for pooled in [true, false] {
        let (mut s, _la, target_a, layer_b, target_b) = setup_two_layer_stamp_copy_session(pooled);
        let SourceTarget::Paint(paint_a) = target_a else { panic!("paint a") };
        let SourceTarget::Paint(paint_b) = target_b else { panic!("paint b") };
        let s0_b = s.engine.document().target_raster(target_b).unwrap().identity();
        s.renderer_mut().hold_captures = true;
        pen_at(&mut s, 1, PenPhase::Down, [180., 220.]);
        pen_at(&mut s, 2, PenPhase::Move, [240., 220.]);
        pen_at(&mut s, 3, PenPhase::Up, [280., 220.]);
        s.frame(20_000_000, 20_000_000).unwrap();
        let (_, pub1, tile1) = publish_unbacked_held(&mut s);
        s.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs }).unwrap();
        s.dispatch(UiAction::SelectLayer { id: occurrence_token(layer_b) }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
        pen_at(&mut s, 4, PenPhase::Down, [320., 300.]);
        pen_at(&mut s, 5, PenPhase::Up, [400., 300.]);
        s.frame(40_000_000, 40_000_000).unwrap();
        assert!(!s.engine.has_active_stroke(), "pooled={pooled}: nothing passes an earlier Save");
        assert!(save_ids(&s).is_empty());
        back_held_tile(&tile1, 70);
        s.renderer_mut().hold_captures = false;
        settle(&mut s);
        let ids = save_ids(&s);
        assert_eq!(ids.len(), 1, "pooled={pooled}");
        let project = s.capture_project_save(ids[0]).unwrap();
        assert_eq!(project.artwork.paint.get(paint_a).unwrap().raster.identity(), pub1.identity());
        assert_eq!(project.artwork.paint.get(paint_b).unwrap().raster.identity(), s0_b);
        let fp = crate::DestinationFingerprint::read(&b"stamp-copy"[..]).unwrap();
        let location = DocumentLocation { uri: "file:///stamp-copy.capy".into(), name: "stamp-copy.capy".into() };
        s.complete_save(ids[0], Some(crate::Place::Outside(location)), crate::FileOutcome::Verified(fp), None).unwrap();
        settle(&mut s);
        assert_ne!(s.engine.document().target_raster(target_b).unwrap().identity(), s0_b);
        for closing in [false, true] {
            let (mut s2, _la, target_a2, layer_b2, target_b2) = setup_two_layer_stamp_copy_session(pooled);
            let SourceTarget::Paint(paint_a2) = target_a2 else { panic!("paint a") };
            let SourceTarget::Paint(paint_b2) = target_b2 else { panic!("paint b") };
            s2.renderer_mut().hold_captures = true;
            pen_at(&mut s2, 1, PenPhase::Down, [180., 220.]);
            pen_at(&mut s2, 2, PenPhase::Move, [240., 220.]);
            pen_at(&mut s2, 3, PenPhase::Up, [280., 220.]);
            s2.frame(20_000_000, 20_000_000).unwrap();
            let (_, pub1_2, tile1_2) = publish_unbacked_held(&mut s2);
            s2.dispatch(UiAction::SelectLayer { id: occurrence_token(layer_b2) }).unwrap();
            s2.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
            pen_at(&mut s2, 4, PenPhase::Down, [320., 300.]);
            pen_at(&mut s2, 5, PenPhase::Move, [380., 300.]);
            pen_at(&mut s2, 6, PenPhase::Up, [420., 300.]);
            s2.dispatch(UiAction::Invoke {
                command: if closing { CommandId::CloseDocument } else { CommandId::SaveDocumentAs },
            })
            .unwrap();
            s2.frame(40_000_000, 40_000_000).unwrap();
            assert!(s2.engine.has_active_stroke());
            assert!(save_ids(&s2).is_empty() && close_ids(&s2).is_empty());
            assert!(!s2.can_close_session() && !s2.can_park_document());
            assert!(s2.capture_artwork().is_err());
            back_held_tile(&tile1_2, 80);
            for step in 0..8u64 {
                let ts = 60_000_000 + step * 20_000_000;
                s2.frame(ts, ts).unwrap();
                if !s2.renderer_mut().held_publications.is_empty() {
                    break;
                }
            }
            let (_, pub2_2, tile2_2) = publish_unbacked_held(&mut s2);
            s2.frame(240_000_000, 240_000_000).unwrap();
            s2.poll_document_close();
            assert!(
                save_ids(&s2).is_empty() && close_ids(&s2).is_empty() && !s2.state.document_file.close_ready,
                "pooled={pooled} closing={closing}: must still wait for S2 host copy"
            );
            assert!(!s2.can_close_session() && !s2.can_park_document());
            back_held_tile(&tile2_2, 81);
            s2.renderer_mut().hold_captures = false;
            settle(&mut s2);
            if closing {
                s2.poll_document_close();
                assert_eq!(close_ids(&s2).len(), 1, "pooled={pooled}: close prompt fires after both strokes back");
                assert_eq!(s2.engine.document().target_raster(target_a2).unwrap().identity(), pub1_2.identity());
                assert_eq!(s2.engine.document().target_raster(target_b2).unwrap().identity(), pub2_2.identity());
            } else {
                let ids = save_ids(&s2);
                assert_eq!(ids.len(), 1, "pooled={pooled}: save fires after both strokes back");
                let project = s2.capture_project_save(ids[0]).unwrap();
                assert_eq!(project.artwork.paint.get(paint_a2).unwrap().raster.identity(), pub1_2.identity());
                assert_eq!(project.artwork.paint.get(paint_b2).unwrap().raster.identity(), pub2_2.identity());
            }
        }
        for (ineligible_preset, ineligible_size) in [
            (DefaultBrushPreset::GPen, 48.0),
            (DefaultBrushPreset::Pencil, 32.0),
        ] {
            let (mut s3, _la, _ta, layer_b3, target_b3) = setup_two_layer_stamp_copy_session(pooled);
            let s0_b3 = s3.engine.document().target_raster(target_b3).unwrap().identity();
            s3.renderer_mut().hold_captures = true;
            pen_at(&mut s3, 1, PenPhase::Down, [180., 220.]);
            pen_at(&mut s3, 2, PenPhase::Up, [280., 220.]);
            s3.frame(20_000_000, 20_000_000).unwrap();
            s3.renderer_mut().settling = true;
            s3.dispatch(UiAction::SelectLayer { id: occurrence_token(layer_b3) }).unwrap();
            s3.dispatch(UiAction::SelectBrush { id: ineligible_preset as u32 }).unwrap();
            s3.dispatch(UiAction::SetBrushSize { value: ineligible_size }).unwrap();
            s3.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
            pen_at(&mut s3, 3, PenPhase::Down, [320., 300.]);
            pen_at(&mut s3, 4, PenPhase::Move, [380., 300.]);
            pen_at(&mut s3, 5, PenPhase::Up, [420., 300.]);
            let (_, _, tile1_3) = publish_unbacked_held(&mut s3);
            s3.renderer_mut().settling = false;
            s3.renderer_mut().recorded_dabs.clear();
            s3.frame(40_000_000, 40_000_000).unwrap();
            assert_eq!(s3.engine.document().working.occurrence, Some(layer_b3));
            assert!(!s3.engine.has_active_stroke(), "pooled={pooled} {ineligible_preset:?}: ineligible brush must wait");
            assert!(s3.holding_input());
            assert!(s3.renderer_mut().recorded_dabs.is_empty());
            back_held_tile(&tile1_3, 99);
            s3.renderer_mut().hold_captures = false;
            settle(&mut s3);
            assert!(!s3.holding_input() && s3.deferred_edits.is_empty());
            assert_ne!(s3.engine.document().target_raster(target_b3).unwrap().identity(), s0_b3);
        }
    }
    for queued_during_settle in [false, true] {
        let tag = format!("alpha-locked-after-layer-change queued={queued_during_settle}");
        let (mut s, layer_a, _ta, layer_b, target_b) = setup_two_layer_stamp_copy_session(true);
        let layer_a_id = occurrence_token(layer_a);
        let layer_b_id = occurrence_token(layer_b);
        layer(&mut s, LayerAction::AlphaLock { id: layer_b_id, value: true });
        layer(&mut s, LayerAction::Select { id: layer_a_id, mask: false });
        settle(&mut s);
        let s0_b = s.engine.document().target_raster(target_b).unwrap().identity();
        let (mut reference, _, _, ref_b, _) = setup_two_layer_stamp_copy_session(true);
        let ref_b_id = occurrence_token(ref_b);
        layer(&mut reference, LayerAction::AlphaLock { id: ref_b_id, value: true });
        layer(&mut reference, LayerAction::Select { id: ref_b_id, mask: false });
        reference.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
        settle(&mut reference);
        reference.renderer_mut().recorded_dabs.clear();
        pen_at(&mut reference, 10, PenPhase::Down, [320., 300.]);
        pen_at(&mut reference, 11, PenPhase::Move, [380., 300.]);
        pen_at(&mut reference, 12, PenPhase::Up, [420., 300.]);
        settle(&mut reference);
        let expected_first = reference.renderer_mut().recorded_dabs.first().expect("reference first dab").center;
        s.renderer_mut().hold_captures = true;
        pen_at(&mut s, 1, PenPhase::Down, [180., 220.]);
        pen_at(&mut s, 2, PenPhase::Move, [240., 220.]);
        pen_at(&mut s, 3, PenPhase::Up, [280., 220.]);
        s.frame(20_000_000, 20_000_000).unwrap();
        let tile1 = if queued_during_settle {
            s.renderer_mut().settling = true;
            s.dispatch(UiAction::SelectLayer { id: layer_b_id }).unwrap();
            s.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
            pen_at(&mut s, 10, PenPhase::Down, [320., 300.]);
            pen_at(&mut s, 11, PenPhase::Move, [380., 300.]);
            pen_at(&mut s, 12, PenPhase::Up, [420., 300.]);
            let (_, _, tile1) = publish_unbacked_held(&mut s);
            s.renderer_mut().settling = false;
            s.renderer_mut().recorded_dabs.clear();
            s.frame(40_000_000, 40_000_000).unwrap();
            assert!(s.holding_input(), "{tag}");
            tile1
        } else {
            let (_, _, tile1) = publish_unbacked_held(&mut s);
            assert!(s.engine.settled_stamp_copy_pending(), "{tag}");
            s.dispatch(UiAction::SelectLayer { id: layer_b_id }).unwrap();
            s.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
            s.renderer_mut().recorded_dabs.clear();
            pen_at(&mut s, 10, PenPhase::Down, [320., 300.]);
            pen_at(&mut s, 11, PenPhase::Move, [380., 300.]);
            pen_at(&mut s, 12, PenPhase::Up, [420., 300.]);
            s.frame(40_000_000, 40_000_000).unwrap();
            assert!(s.engine.has_pending_input(), "{tag}");
            tile1
        };
        assert_eq!(s.engine.document().working.occurrence, Some(layer_b), "{tag}");
        assert!(!s.engine.has_active_stroke(), "{tag}: alpha-locked paint layer makes giant G-Pen ineligible");
        assert!(s.renderer_mut().recorded_dabs.is_empty(), "{tag}");
        back_held_tile(&tile1, 101);
        s.renderer_mut().hold_captures = false;
        settle(&mut s);
        assert!(!s.holding_input() && s.deferred_edits.is_empty(), "{tag}");
        assert_ne!(s.engine.document().target_raster(target_b).unwrap().identity(), s0_b, "{tag}");
        let actual_first = s.renderer_mut().recorded_dabs.first().expect("kept first dab").center;
        assert!(
            (actual_first.x - expected_first.x).abs() < 1e-3 && (actual_first.y - expected_first.y).abs() < 1e-3,
            "{tag}: first point must be kept: actual={actual_first:?} expected={expected_first:?}"
        );
    }

    for (start_size, before_down, during_press, expect_admit) in [
        (2400.0f32, Some(48.0f32), None, false),
        (48.0f32, Some(2400.0f32), None, true),
        (48.0f32, None, Some(2400.0f32), false),
    ] {
        let tag = format!("size start={start_size} before={before_down:?} during={during_press:?}");
        let (mut s, _layer_a, _ta, layer_b, target_b) = setup_two_layer_stamp_copy_session(true);
        let s0_b = s.engine.document().target_raster(target_b).unwrap().identity();
        let layer_b_id = occurrence_token(layer_b);
        let expected_first = layer_core::Point { x: 320., y: 300. };

        s.renderer_mut().hold_captures = true;
        pen_at(&mut s, 1, PenPhase::Down, [180., 220.]);
        pen_at(&mut s, 2, PenPhase::Move, [240., 220.]);
        pen_at(&mut s, 3, PenPhase::Up, [280., 220.]);
        s.frame(20_000_000, 20_000_000).unwrap();

        s.renderer_mut().settling = true;
        if (start_size - 2400.0).abs() > 1.0 {
            s.dispatch(UiAction::SetBrushSize { value: start_size }).unwrap();
        }
        s.dispatch(UiAction::SelectLayer { id: layer_b_id }).unwrap();
        if let Some(size) = before_down {
            s.dispatch(UiAction::SetBrushSize { value: size }).unwrap();
        }
        pen_at(&mut s, 10, PenPhase::Down, [320., 300.]);
        if let Some(size) = during_press {
            s.dispatch(UiAction::SetBrushSize { value: size }).unwrap();
        }
        pen_at(&mut s, 11, PenPhase::Move, [380., 300.]);
        pen_at(&mut s, 12, PenPhase::Up, [420., 300.]);

        let (_, _, tile1) = publish_unbacked_held(&mut s);
        s.renderer_mut().settling = false;
        s.renderer_mut().recorded_dabs.clear();
        s.frame(40_000_000, 40_000_000).unwrap();

        assert_eq!(s.engine.document().working.occurrence, Some(layer_b), "{tag}");
        assert_eq!(s.engine.has_active_stroke(), expect_admit, "{tag}");
        if !expect_admit {
            assert!(s.renderer_mut().recorded_dabs.is_empty(), "{tag}");
        }

        back_held_tile(&tile1, 103);
        s.renderer_mut().hold_captures = false;
        settle(&mut s);
        assert!(!s.holding_input() && s.deferred_edits.is_empty(), "{tag}");
        assert_ne!(s.engine.document().target_raster(target_b).unwrap().identity(), s0_b, "{tag}");
        if !expect_admit {
            let actual_first = s.renderer_mut().recorded_dabs.first().expect("kept first dab").center;
            assert!(
                (actual_first.x - expected_first.x).abs() < 1e-3 && (actual_first.y - expected_first.y).abs() < 1e-3,
                "{tag}: first point must be kept: actual={actual_first:?} expected={expected_first:?}"
            );
        }
    }
}

#[test]
fn pending_stamp_copy_refused_move_raises_memory_notice() {
    let blue = [0.0, 0.0, 1.0, 1.0];
    let (mut s, _layer_a, target_a, layer_b, target_b) = setup_two_layer_stamp_copy_session(true);
    let s0_b = s.engine.document().target_raster(target_b).unwrap().identity();
    s.renderer_mut().hold_captures = true;

    pen_at(&mut s, 1, PenPhase::Down, [180., 220.]);
    pen_at(&mut s, 2, PenPhase::Move, [240., 220.]);
    pen_at(&mut s, 3, PenPhase::Up, [280., 220.]);
    s.frame(20_000_000, 20_000_000).unwrap();
    let (_, pub1, tile1) = publish_unbacked_held(&mut s);

    s.dispatch(UiAction::SelectLayer { id: occurrence_token(layer_b) }).unwrap();
    s.renderer_mut().recorded_dabs.clear();
    s.renderer_mut().canvas_batches.clear();
    pen_at(&mut s, 10, PenPhase::Down, [300., 220.]);
    pen_at(&mut s, 11, PenPhase::Move, [360., 220.]);
    s.frame(40_000_000, 40_000_000).unwrap();
    assert!(s.engine.has_active_stroke());
    let b_id = s.renderer_mut().canvas_batches.last().expect("B batch").0;
    let drawn_red = s.renderer_mut().recorded_dabs.len() as u64;
    assert!(drawn_red > 0);

    s.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
    pen_at(&mut s, 12, PenPhase::Move, [400., 220.]);
    s.frame(60_000_000, 60_000_000).unwrap();

    back_held_tile(&tile1, 70);
    s.renderer_mut().memory_refusals.push(layer_render::Refusal {
        stroke: b_id,
        drawn: drawn_red,
        hits: 0,
    });
    s.frame(80_000_000, 80_000_000).unwrap();

    assert_eq!(
        s.state.notice.as_ref().map(|n| n.text.as_str()),
        Some(s.localization().text(MessageId::COMMON_STROKE_MEMORY).as_ref())
    );
    assert_eq!(s.engine.document().target_raster(target_a).unwrap().identity(), pub1.identity());
    assert!(s.engine.raster_backing_pending());
    assert!(s.renderer_mut().held_publications.iter().any(|(t, _)| *t == target_b));
    assert!(s.renderer_mut().canvas_batches.iter().any(|(id, _, _)| *id == b_id));

    s.renderer_mut().hold_captures = false;
    settle(&mut s);
    assert_ne!(s.engine.document().target_raster(target_b).unwrap().identity(), s0_b);
}

#[test]
fn pending_stamp_copy_waiting_small_down_checks_stamp_storage_first() {
    let (mut s, _layer_a, _ta, layer_b, _tb) = setup_two_layer_stamp_copy_session(false);
    s.dispatch(UiAction::SetBrushSize { value: 512.0 }).unwrap();
    s.renderer_mut().hold_captures = true;

    pen_at(&mut s, 1, PenPhase::Down, [180., 220.]);
    pen_at(&mut s, 2, PenPhase::Up, [280., 220.]);
    s.frame(20_000_000, 20_000_000).unwrap();
    s.renderer_mut().settling = true;

    s.dispatch(UiAction::SelectLayer { id: occurrence_token(layer_b) }).unwrap();
    s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 48.0 }).unwrap();
    pen_at(&mut s, 10, PenPhase::Down, [320., 300.]);
    let (_, _, tile1) = publish_unbacked_held(&mut s);
    s.renderer_mut().settling = false;
    s.frame(40_000_000, 40_000_000).unwrap();
    assert!(s.holding_input() && !s.deferred_edits.is_empty());

    tile1.publish(Err("probe failed scan order".into())).unwrap();
    s.renderer_mut().supports_tiled_sources_calls.set(0);
    assert!(s.deferred_edit_waits(s.deferred_edits.front().unwrap()));
    assert_eq!(
        s.renderer_mut().supports_tiled_sources_calls.get(),
        1,
        "waiting small Down must check stamp storage before scanning tiles in settled_stamp_copy_pending"
    );
}

#[test]
fn bubble_rings_feed_live_dry_stroke_independently_across_cancel_and_rename_replies() {
    use crate::{BrushLibraryAction, BubbleAction, BubbleGrab, LibraryKey, ToolbarControl};
    let setup = || {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
        s.dispatch(UiAction::SetBrushStrength { value: 1.0 }).unwrap();
        s.configure_workspace_manager(ManagedWorkspace {
            id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
            switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
        }).unwrap();
        let panel = s.layout([960., 720.]).groups.iter().flat_map(|g| g.panels.clone()).find(|p| p.kind() == crate::PanelKind::Tiles).unwrap();
        let tile_id = s.try_mutate_session(|m| {
            m.workspace.layout.insert_tools(panel, None, &[ToolbarControl::ColorPicker])?;
            Ok(m.workspace.layout.panels.iter().find_map(|cfg| {
                let crate::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
                (cfg.id == panel).then(|| tiles.last().map(|t| t.id)).flatten()
            }).unwrap())
        }).unwrap();
        for (phase, position) in [
            (ContactPhase::Down, [40., 40.]),
            (ContactPhase::Move, [520., 360.]),
            (ContactPhase::Up, [520., 360.]),
        ] {
            s.dispatch(UiAction::Bubble {
                action: BubbleAction::Drag {
                    grab: BubbleGrab::Tile { panel, tile: tile_id },
                    phase, position, viewport: [960., 720.], velocity: None, drop_under: crate::DropSurface::Canvas,
                },
            }).unwrap();
        }
        let b = s.bubbles().into_iter().find(|b| b.kind == crate::BubbleKind::Controls).unwrap();
        let size_arc = b.rings.iter().find(|r| r.setting == "size" && r.enabled).unwrap().arc;
        let flow_arc = b.rings.iter().find(|r| r.setting == "flow" && r.enabled).unwrap().arc;
        let frac_for = |id: &str, target: f64| {
            let n = &s.state.tool_settings.iter().find(|f| f.id == id).unwrap().numeric;
            n.resolve(target, crate::NumericOperation::Format).unwrap().fill as f32
        };
        let p_size = size_arc.point(frac_for("size", 40.0));
        let p_flow = flow_arc.point(frac_for("flow", 0.4));
        settle(&mut s);
        (s, b.id, p_size, p_flow)
    };
    let run = |rename_kept: Option<bool>, reply_after_up: bool| {
        let (mut s, bid, p_size, p_flow) = setup();
        if rename_kept.is_some() {
            s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
        }
        s.engine.backend_mut().recorded_dabs.clear();
        s.engine.recording.lock().unwrap().start("test").unwrap();
        pen_at(&mut s, 1, PenPhase::Down, [100., 120.]);
        let (c_sz, c_fl) = (UiSession::<Recorder>::test_contact_id(901), UiSession::<Recorder>::test_contact_id(902));
        assert!(s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: bid, phase: ContactPhase::Down, position: p_size, contact: Some(c_sz) } }).unwrap().control_admitted);
        let s_val = s.state.brush.diameter;
        assert!((s_val - 40.0).abs() < 4.0, "resolved Size near 40: {s_val}");
        pen_at(&mut s, 2, PenPhase::Move, [140., 120.]);
        assert!(s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: bid, phase: ContactPhase::Down, position: p_flow, contact: Some(c_fl) } }).unwrap().control_admitted);
        let f_val = s.state.tool_settings.iter().find(|f| f.id == "flow").unwrap().value;
        assert!((f_val - 0.4).abs() < 0.08, "resolved Strength near 0.4: {f_val}");
        pen_at(&mut s, 3, PenPhase::Move, [180., 120.]);
        assert!(s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: bid, phase: ContactPhase::Cancel, position: p_size, contact: Some(c_sz) } }).unwrap().control_admitted);
        pen_at(&mut s, 4, PenPhase::Move, [220., 120.]);
        let answer = |s: &mut UiSession<Recorder>, kept: bool| {
            let op = s.state.requests.iter().rev().find_map(|r| match &r.kind {
                HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()), _ => None,
            }).unwrap();
            if kept {
                let loc = s.localization().clone();
                let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
                s.apply_accepted_brush_op(None, None, receipt).unwrap();
            } else {
                s.finish_rejected_brush_op(op.history_step_id());
            }
        };
        if let Some(kept) = rename_kept && !reply_after_up { answer(&mut s, kept); }
        pen_at(&mut s, 5, PenPhase::Up, [220., 120.]);
        if let Some(kept) = rename_kept && reply_after_up { answer(&mut s, kept); }
        assert!(s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: bid, phase: ContactPhase::Cancel, position: p_flow, contact: Some(c_fl) } }).unwrap().control_admitted);
        settle(&mut s);
        s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let (contact, inks) = recorded_contact_and_inks(&s);
        let got: Vec<_> = inks.into_iter().map(|(o, i)| (o, i.diameter, i.flow)).collect();
        assert!((contact.brush.diameter - 8.0).abs() < 1e-3 && (contact.brush.flow - 1.0).abs() < 1e-3);
        assert_eq!(got, vec![(1, s_val, 1.0), (2, s_val, f_val), (3, 8.0, f_val)], "rename={rename_kept:?} after_up={reply_after_up}");
        assert!((s.state.tool_settings.iter().find(|f| f.id == "flow").unwrap().value - 1.0).abs() < 1e-3);
        (got, s.engine.backend().recorded_dabs.clone())
    };

    let (base_inks, base_dabs) = run(None, false);
    for kept in [false, true] {
        for after_up in [false, true] {
            let (inks, dabs) = run(Some(kept), after_up);
            assert_eq!(inks, base_inks, "kept={kept} after_up={after_up}: recorded ink changes match immediate");
            assert_eq!(dabs.len(), base_dabs.len(), "kept={kept} after_up={after_up}: dab count matches immediate");
            for (a, b) in dabs.iter().zip(&base_dabs) {
                assert!((a.radii[0] - b.radii[0]).abs() < 1e-3 && (a.flow - b.flow).abs() < 1e-3);
            }
        }
    }
}

#[test]
fn queued_wash_uses_prepared_brush_and_down_load() {
    let red = [0.9, 0.1, 0.1, 1.0];
    let blue = [0.1, 0.1, 0.9, 1.0];
    let green = [0.1, 0.85, 0.15, 1.0];
    let srgb = layer_core::color::RgbSpace::Srgb;
    let lin = |rgba: [f32; 4]| layer_core::color::RgbColor::new(srgb, rgba).unwrap().linear_in(srgb).unwrap();

    for strength_first in [true, false] {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
        s.dispatch(UiAction::SetColor { rgba: red }).unwrap();
        let down_strength = 0.25_f32;
        let next_strength = 0.85_f32;
        let down_amount = layer_core::watercolor_paint_amount(down_strength);
        let next_amount = layer_core::watercolor_paint_amount(next_strength);
        s.dispatch(UiAction::SetToolSetting { id: "watercolor_strength".into(), value: down_strength }).unwrap();
        let prepared = s.engine.configured_brush().clone();
        s.renderer_mut().ready_brush = Some(prepared);
        settle(&mut s);

        pen_at(&mut s, 1, PenPhase::Down, [100., 120.]);
        pen_at(&mut s, 2, PenPhase::Move, [160., 120.]);
        pen_at(&mut s, 3, PenPhase::Up, [200., 120.]);
        s.frame(20_000_000, 20_000_000).unwrap();

        s.renderer_mut().settling = true;
        s.renderer_mut().painting_unready = true;
        invoke(&mut s, CommandId::Undo);
        if strength_first {
            s.dispatch(UiAction::SetToolSetting { id: "watercolor_strength".into(), value: next_strength }).unwrap();
        } else {
            s.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
        }
        s.renderer_mut().recorded_dabs.clear();
        s.renderer_mut().canvas_batches.clear();
        pen_at(&mut s, 10, PenPhase::Down, [120., 220.]);
        if strength_first {
            s.dispatch(UiAction::SetColor { rgba: blue }).unwrap();
        } else {
            s.dispatch(UiAction::SetToolSetting { id: "watercolor_strength".into(), value: next_strength }).unwrap();
        }
        pen_at(&mut s, 11, PenPhase::Move, [240., 220.]);
        pen_at(&mut s, 12, PenPhase::Up, [300., 220.]);
        assert!(s.holding_input());

        s.renderer_mut().settling = false;
        s.renderer_mut().painting_unready = false;
        settle(&mut s);
        assert!(s.deferred_edits.is_empty() && !s.holding_input(), "strength_first={strength_first}: queues must drain");
        let dabs = s.renderer_mut().recorded_dabs.clone();
        assert!(dabs.len() >= 2, "strength_first={strength_first}: stroke B must emit dabs");
        let first = dabs.first().unwrap();
        let last = dabs.last().unwrap();
        let expected_down_rgb = if strength_first { lin(red) } else { lin(blue) };
        let expected_down_amt = if strength_first { next_amount } else { down_amount };
        let b_style = &s.renderer_mut().canvas_batches.first().unwrap().1;
        assert!((b_style.wet_mix.amount_of_paint - expected_down_amt).abs() < 1e-4,
            "strength_first={strength_first}: B opening style amount {} vs {expected_down_amt}", b_style.wet_mix.amount_of_paint);
        assert!((first.color_rgba_linear[0] - expected_down_rgb[0]).abs() < 1e-3 && (first.color_rgba_linear[2] - expected_down_rgb[2]).abs() < 1e-3,
            "strength_first={strength_first}: first dab color {:?} vs {expected_down_rgb:?}", first.color_rgba_linear);
        assert_eq!(first.live.base_strength(), None, "strength_first={strength_first}: first dab uses Down load");
        assert!((last.color_rgba_linear[2] - lin(blue)[2]).abs() < 1e-3, "strength_first={strength_first}: last dab blue");
        if strength_first {
            assert_eq!(last.live.base_strength(), None);
        } else {
            assert!((last.live.base_strength().unwrap() - next_amount).abs() < 1e-4, "strength_first={strength_first}: last dab load {next_amount}, got {:?}", last.live.base_strength());
        }

        s.renderer_mut().recorded_dabs.clear();
        s.renderer_mut().canvas_batches.clear();
        pen_at(&mut s, 20, PenPhase::Down, [120., 300.]);
        pen_at(&mut s, 21, PenPhase::Up, [140., 300.]);
        settle(&mut s);
        let next_down = s.renderer_mut().recorded_dabs[0];
        let next_style = &s.renderer_mut().canvas_batches.first().unwrap().1;
        assert!((next_style.wet_mix.amount_of_paint - next_amount).abs() < 1e-4,
            "strength_first={strength_first}: next stroke opening amount {} vs {next_amount}", next_style.wet_mix.amount_of_paint);
        assert_eq!(next_down.live.base_strength(), None);
        assert!((next_down.color_rgba_linear[2] - lin(blue)[2]).abs() < 1e-3);
    }

    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    s.dispatch(UiAction::SetColor { rgba: red }).unwrap();
    pen_at(&mut s, 1, PenPhase::Down, [100., 100.]);
    s.dispatch(UiAction::SetToolSetting { id: "flow".into(), value: 0.4 }).unwrap();
    pen_at(&mut s, 2, PenPhase::Move, [200., 100.]);
    pen_at(&mut s, 3, PenPhase::Up, [220., 100.]);
    settle(&mut s);
    assert!(matches!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::Ready { .. }));

    s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
    let undo_before_wash = s.engine.undo_len();
    pen_at(&mut s, 10, PenPhase::Down, [100., 220.]);
    s.dispatch(UiAction::SetToolSetting { id: "watercolor_strength".into(), value: 0.9 }).unwrap();
    s.dispatch(UiAction::SetColor { rgba: green }).unwrap();
    pen_at(&mut s, 11, PenPhase::Move, [220., 220.]);
    pen_at(&mut s, 12, PenPhase::Up, [260., 220.]);
    settle(&mut s);
    assert_eq!(s.engine.live_edit_status(), layer_engine::LiveEditStatus::NoStroke, "wash stroke invalidates previous editable dry line");
    assert_eq!(s.engine.undo_len(), undo_before_wash + 1);
    assert!((s.state.tool_settings.iter().find(|f| f.id == "watercolor_strength").unwrap().value - 0.9).abs() < 1e-4);

    let mut s = session(Platform::Gtk);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::ZoomIn);
    s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "watercolor_strength".into(), value: 0.4 }).unwrap();
    let prepared = s.engine.configured_brush().clone();
    s.renderer_mut().ready_brush = Some(prepared);
    settle(&mut s);

    pen_at(&mut s, 1, PenPhase::Down, [100., 120.]);
    pen_at(&mut s, 2, PenPhase::Up, [140., 120.]);
    s.frame(20_000_000, 20_000_000).unwrap();

    s.renderer_mut().settling = true;
    s.renderer_mut().painting_unready = true;
    s.dispatch(UiAction::SetBrushSize { value: 48.0 }).unwrap();
    s.renderer_mut().recorded_dabs.clear();
    s.renderer_mut().canvas_batches.clear();
    pen_at(&mut s, 10, PenPhase::Down, [120., 200.]);
    s.dispatch(UiAction::SetBrushSize { value: 96.0 }).unwrap();
    pen_at(&mut s, 11, PenPhase::Move, [260., 200.]);
    pen_at(&mut s, 12, PenPhase::Up, [300., 200.]);
    s.renderer_mut().settling = false;
    s.renderer_mut().painting_unready = false;
    settle(&mut s);
    let dabs = s.renderer_mut().recorded_dabs.clone();
    assert!(dabs.len() >= 2);
    let open_style = &s.renderer_mut().canvas_batches.first().unwrap().1;
    assert!((open_style.diameter - 48.0).abs() < 0.1, "opening style keeps Down Size 48 at non-unit zoom, got {}", open_style.diameter);
    assert_eq!(dabs.first().unwrap().live.size_scale, 1.0, "first dab uses Down Size 48");
    assert!((dabs.last().unwrap().live.size_scale - 2.0).abs() < 0.05, "subsequent dab widens 48 -> 96 (2x), got {}", dabs.last().unwrap().live.size_scale);

    s.dispatch(UiAction::SetBrushSize { value: 32.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "watercolor_strength".into(), value: 0.5 }).unwrap();
    pen_at(&mut s, 20, PenPhase::Down, [120., 280.]);
    s.dispatch(UiAction::SetToolSetting { id: "watercolor_strength".into(), value: 0.85 }).unwrap();
    s.dispatch(UiAction::SetBrushSize { value: 64.0 }).unwrap();
    pen_at(&mut s, 21, PenPhase::Move, [200., 280.]);
    pen_at(&mut s, 22, PenPhase::Cancel, [200., 280.]);
    settle(&mut s);
    s.renderer_mut().recorded_dabs.clear();
    pen_at(&mut s, 30, PenPhase::Down, [120., 340.]);
    pen_at(&mut s, 31, PenPhase::Move, [240., 340.]);
    pen_at(&mut s, 32, PenPhase::Up, [260., 340.]);
    settle(&mut s);
    let reused = s.renderer_mut().recorded_dabs.clone();
    assert!(!reused.is_empty(), "reusing device after Cancel with Strength held emits dabs");
    assert_eq!(reused.first().unwrap().live.size_scale, 1.0);

    s.select_brush(DefaultBrushPreset::ClearWater as u32).unwrap();
    assert!(!s.state.tool_settings.iter().any(|f| f.id == "watercolor_strength"), "ClearWater hides watercolor_strength");
    s.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
    settle(&mut s);
    s.renderer_mut().recorded_dabs.clear();
    pen_at(&mut s, 40, PenPhase::Down, [120., 400.]);
    s.dispatch(UiAction::SetBrushSize { value: 72.0 }).unwrap();
    pen_at(&mut s, 41, PenPhase::Move, [260., 400.]);
    pen_at(&mut s, 42, PenPhase::Up, [280., 400.]);
    settle(&mut s);
    let cw = s.renderer_mut().recorded_dabs.clone();
    assert!(cw.len() >= 2 && (cw.last().unwrap().live.size_scale - 3.0).abs() < 0.05, "ClearWater widens 24 -> 72 (3x)");

    let ring_blue = [80.0 - 74.0 * 0.5, 80.0 + 74.0 * 0.866];
    let is_red = |c: [f32; 4]| c[0] > 0.6 && c[2] < 0.2;
    let is_blue = |c: [f32; 4]| c[2] > 0.5 && c[0] < 0.25;
    let is_green = |c: [f32; 4]| c[1] > 0.5 && c[0] < 0.2 && c[2] < 0.2;
    let setup_sec_wash = || {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_color_mix".into(), value: 1.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "watercolor_strength".into(), value: 0.3 }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: green }).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: [0.95, 0.08, 0.08, 1.0] }).unwrap();
        let prepared = s.engine.configured_brush().clone();
        assert!(prepared.follows_live_secondary());
        s.renderer_mut().ready_brush = Some(prepared);
        settle(&mut s);
        pen_at(&mut s, 1, PenPhase::Down, [100., 100.]);
        pen_at(&mut s, 2, PenPhase::Up, [140., 100.]);
        s.frame(20_000_000, 20_000_000).unwrap();
        s.renderer_mut().recorded_dabs.clear();
        s.renderer_mut().canvas_batches.clear();
        s
    };

    let mut sw = setup_sec_wash();
    let down_amt = layer_core::watercolor_paint_amount(0.3);
    let next_amt = layer_core::watercolor_paint_amount(0.85);
    sw.renderer_mut().settling = true;
    sw.renderer_mut().painting_unready = true;
    sw.renderer_mut().live_colors_unready = true;
    invoke(&mut sw, CommandId::Undo);
    pen_at(&mut sw, 10, PenPhase::Down, [100., 220.]);
    pen_at(&mut sw, 11, PenPhase::Move, [160., 220.]);
    let wheel_id = UiSession::<Recorder>::test_contact_id(801);
    let wheel_scope = ColorContactScope::new(1, sw.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(wheel_id));
    let str_cid = UiSession::<Recorder>::setting_contact_id(802).unwrap();
    sw.dispatch(UiAction::ToolSettingContact { id: "watercolor_strength".into(), phase: ContactPhase::Down, value: Some(0.85), gesture_id: 802 }).unwrap();
    sw.dispatch(UiAction::ScopedColorContact {
        scope: wheel_scope, phase: ContactPhase::Down,
        action: Some(ColorAction::PickWheel { part: ColorWheelPart::Hue, point: ring_blue, size: 160. }),
    }).unwrap();
    sw.dispatch(UiAction::ScopedColorContact {
        scope: wheel_scope, phase: ContactPhase::Move,
        action: Some(ColorAction::PickWheel { part: ColorWheelPart::Hue, point: ring_blue, size: 160. }),
    }).unwrap();
    sw.dispatch(UiAction::ScopedColorContact {
        scope: wheel_scope, phase: ContactPhase::Up,
        action: Some(ColorAction::PickWheel { part: ColorWheelPart::Hue, point: ring_blue, size: 160. }),
    }).unwrap();
    pen_at(&mut sw, 12, PenPhase::Move, [240., 220.]);
    pen_at(&mut sw, 13, PenPhase::Move, [280., 220.]);
    sw.renderer_mut().settling = false;
    sw.renderer_mut().painting_unready = false;
    settle(&mut sw);
    let unready_dabs = sw.renderer_mut().recorded_dabs.clone();
    assert!(unready_dabs.len() >= 2);
    assert!(is_red(unready_dabs[0].color_rgba_linear) && unready_dabs[0].live.base_colors().is_none() && unready_dabs[0].live.base_strength().is_none());
    assert!(unready_dabs.iter().all(|d| is_red(d.color_rgba_linear)), "unready live colors keep opening red: {unready_dabs:?}");
    let unready_strength = unready_dabs.last().unwrap().live.base_strength();
    assert!(unready_strength.is_some_and(|v| (v - next_amt).abs() < 1e-4), "Strength follows immediately while color is unready: got {unready_strength:?}, want {next_amt}");

    sw.renderer_mut().live_colors_unready = false;
    let before_ready = sw.renderer_mut().recorded_dabs.len();
    pen_at(&mut sw, 14, PenPhase::Move, [340., 220.]);
    pen_at(&mut sw, 15, PenPhase::Up, [380., 220.]);
    sw.dispatch(ControlInput::up(str_cid, UiAction::ToolSettingContact { id: "watercolor_strength".into(), phase: ContactPhase::Up, value: Some(0.85), gesture_id: 802 })).unwrap();
    settle(&mut sw);
    let ready_dabs = &sw.renderer_mut().recorded_dabs[before_ready..];
    let tail = ready_dabs.last().unwrap();
    assert!(is_blue(tail.color_rgba_linear), "subsequent pigment turns blue once ready: {:?}", tail.color_rgba_linear);
    let [tail_pri, tail_sec] = tail.live.base_colors().unwrap();
    assert!(is_green(tail_pri) && is_blue(tail_sec), "primary stays independent foreground green while secondary is blue: pri={tail_pri:?} sec={tail_sec:?}");
    assert!((tail.live.base_strength().unwrap() - next_amt).abs() < 1e-4);

    sw.renderer_mut().recorded_dabs.clear();
    sw.renderer_mut().canvas_batches.clear();
    pen_at(&mut sw, 20, PenPhase::Down, [100., 320.]);
    pen_at(&mut sw, 21, PenPhase::Move, [160., 320.]);
    pen_at(&mut sw, 22, PenPhase::Up, [180., 320.]);
    settle(&mut sw);
    let next_dabs = sw.renderer_mut().recorded_dabs.clone();
    assert!(!next_dabs.is_empty());
    assert!(is_blue(next_dabs[0].color_rgba_linear) && next_dabs[0].live.base_colors().is_none() && next_dabs[0].live.base_strength().is_none());
    assert!((sw.renderer_mut().canvas_batches.first().unwrap().1.wet_mix.amount_of_paint - next_amt).abs() < 1e-4);
    assert!(is_green(sw.state.colors.primary_for(sw.engine.configured_brush()).linear_in(srgb).unwrap()));

    let mut sc = setup_sec_wash();
    sc.renderer_mut().settling = true;
    sc.renderer_mut().painting_unready = true;
    invoke(&mut sc, CommandId::Undo);
    pen_at(&mut sc, 10, PenPhase::Down, [100., 220.]);
    let wcid = UiSession::<Recorder>::test_contact_id(803);
    let wscope = ColorContactScope::new(1, sc.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(wcid));
    let scid = UiSession::<Recorder>::setting_contact_id(804).unwrap();
    sc.dispatch(UiAction::ToolSettingContact { id: "watercolor_strength".into(), phase: ContactPhase::Down, value: Some(0.85), gesture_id: 804 }).unwrap();
    sc.dispatch(UiAction::ScopedColorContact {
        scope: wscope, phase: ContactPhase::Down,
        action: Some(ColorAction::PickWheel { part: ColorWheelPart::Hue, point: ring_blue, size: 160. }),
    }).unwrap();
    sc.dispatch(UiAction::ScopedColorContact {
        scope: wscope, phase: ContactPhase::Move,
        action: Some(ColorAction::PickWheel { part: ColorWheelPart::Hue, point: ring_blue, size: 160. }),
    }).unwrap();
    pen_at(&mut sc, 11, PenPhase::Move, [200., 220.]);
    pen_at(&mut sc, 12, PenPhase::Move, [240., 220.]);
    sc.renderer_mut().settling = false;
    sc.renderer_mut().painting_unready = false;
    settle(&mut sc);
    let mid_blue = sc.renderer_mut().recorded_dabs.last().unwrap().color_rgba_linear;
    assert!(is_blue(mid_blue), "queued wheel drag turns wash blue before cancel: {mid_blue:?}");
    sc.dispatch(ControlInput::cancel(wcid)).unwrap();
    sc.dispatch(ControlInput::cancel(scid)).unwrap();
    let before_cancel_tail = sc.renderer_mut().recorded_dabs.len();
    pen_at(&mut sc, 13, PenPhase::Move, [300., 220.]);
    pen_at(&mut sc, 14, PenPhase::Up, [340., 220.]);
    settle(&mut sc);
    let after_cancel = sc.renderer_mut().recorded_dabs[before_cancel_tail..].last().unwrap();
    assert!(is_red(after_cancel.color_rgba_linear), "canceling held wheel restores red secondary: {:?}", after_cancel.color_rgba_linear);
    assert_eq!(after_cancel.live.base_colors(), None);
    assert_eq!(after_cancel.live.base_strength(), None);
    sc.renderer_mut().recorded_dabs.clear();
    sc.renderer_mut().canvas_batches.clear();
    pen_at(&mut sc, 20, PenPhase::Down, [100., 320.]);
    pen_at(&mut sc, 21, PenPhase::Move, [160., 320.]);
    pen_at(&mut sc, 22, PenPhase::Up, [180., 320.]);
    settle(&mut sc);
    let clean_next = sc.renderer_mut().recorded_dabs[0];
    assert!(is_red(clean_next.color_rgba_linear) && clean_next.live.base_colors().is_none() && clean_next.live.base_strength().is_none());
    assert!((sc.renderer_mut().canvas_batches.first().unwrap().1.wet_mix.amount_of_paint - down_amt).abs() < 1e-4);
    assert!(is_green(sc.state.colors.primary_for(sc.engine.configured_brush()).linear_in(srgb).unwrap()));

    let detach_controls = |s: &mut UiSession<Recorder>| -> u32 {
        s.configure_workspace_manager(ManagedWorkspace {
            id: "wash-tip".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
            switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
        }).unwrap();
        let panel = s.layout([960., 720.]).groups.iter().flat_map(|g| g.panels.clone()).find(|p| p.kind() == crate::PanelKind::Tiles).unwrap();
        let tile_id = s.try_mutate_session(|m| {
            m.workspace.layout.insert_tools(panel, None, &[ToolbarControl::Command { command: CommandId::Brush }])?;
            Ok(m.workspace.layout.panels.iter().find_map(|cfg| {
                let crate::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
                (cfg.id == panel).then(|| tiles.last().map(|t| t.id)).flatten()
            }).unwrap())
        }).unwrap();
        for (phase, position) in [(ContactPhase::Down, [40., 40.]), (ContactPhase::Move, [520., 360.]), (ContactPhase::Up, [520., 360.])] {
            s.dispatch(UiAction::Bubble {
                action: BubbleAction::Drag {
                    grab: BubbleGrab::Tile { panel, tile: tile_id },
                    phase, position, viewport: [960., 720.], velocity: None, drop_under: crate::DropSurface::Canvas,
                },
            }).unwrap();
        }
        s.bubbles().into_iter().last().unwrap().id
    };
    let ring_point = |s: &UiSession<Recorder>, bid: u32, id: &str, target: f64| -> [f32; 2] {
        let b = s.bubbles().into_iter().find(|b| b.id == bid).unwrap();
        let arc = b.rings.iter().find(|r| r.setting == id && r.enabled).unwrap().arc;
        let n = &s.state.tool_settings.iter().find(|f| f.id == id).unwrap().numeric;
        arc.point(n.resolve(target, crate::NumericOperation::Format).unwrap().fill as f32)
    };
    let act = |id: &str, phase: ContactPhase, value: Option<f32>| UiAction::ToolSettingContact { id: id.into(), phase, value, gesture_id: 0 };

    for preset in [DefaultBrushPreset::FlatWash, DefaultBrushPreset::Filbert] {
        let mut s = session(Platform::Gtk);
        s.select_brush(preset as u32).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "follow_direction".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "angle".into(), value: 170_f32.to_radians() }).unwrap();
        let bid = detach_controls(&mut s);
        settle(&mut s);
        assert!(s.bubbles().into_iter().find(|b| b.id == bid).unwrap().rings.iter().any(|r| r.setting == "angle" && r.enabled), "{preset:?}: Angle ring present");
        let p_neg = ring_point(&s, bid, "angle", f64::from((-170_f32).to_radians()));
        let cid = UiSession::<Recorder>::test_contact_id(710);
        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 1, PenPhase::Down, [100., 180.]);
        assert!(s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: bid, phase: ContactPhase::Down, position: p_neg, contact: Some(cid) } }).unwrap().control_admitted);
        pen_at(&mut s, 2, PenPhase::Move, [200., 180.]);
        assert!(s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: bid, phase: ContactPhase::Up, position: p_neg, contact: Some(cid) } }).unwrap().control_admitted);
        pen_at(&mut s, 3, PenPhase::Up, [280., 180.]);
        settle(&mut s);
        let dabs = s.renderer_mut().recorded_dabs.clone();
        assert!(dabs.iter().any(|d| d.live.wash_tip & layer_core::StrokeInkTip::ANGLE != 0), "{preset:?}: Angle ring sets ANGLE bit");
        let end_ang = dabs.last().unwrap().rotation[1].atan2(dabs.last().unwrap().rotation[0]);
        let target_ang = (-170_f32).to_radians();
        assert!((end_ang - target_ang).sin().atan2((end_ang - target_ang).cos()).abs() < 0.2, "{preset:?}: Angle crossed ±π: {}", end_ang.to_degrees());

        let committed_ang = s.engine.configured_brush().angle_radians;
        let p_zero = ring_point(&s, bid, "angle", 0.0);
        let cid2 = UiSession::<Recorder>::test_contact_id(711);
        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 10, PenPhase::Down, [100., 260.]);
        assert!(s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: bid, phase: ContactPhase::Down, position: p_zero, contact: Some(cid2) } }).unwrap().control_admitted);
        pen_at(&mut s, 11, PenPhase::Move, [180., 260.]);
        assert!(s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: bid, phase: ContactPhase::Cancel, position: p_zero, contact: Some(cid2) } }).unwrap().control_admitted);
        pen_at(&mut s, 12, PenPhase::Move, [260., 260.]);
        pen_at(&mut s, 13, PenPhase::Up, [300., 260.]);
        settle(&mut s);
        assert!((s.engine.configured_brush().angle_radians - committed_ang).abs() < 1e-4, "{preset:?}: Angle cancel restores committed angle");
        assert_eq!(s.renderer_mut().recorded_dabs.last().unwrap().live.wash_tip & layer_core::StrokeInkTip::ANGLE, 0);

        s.dispatch(UiAction::SetToolSetting { id: "watercolor_tip".into(), value: f32::from(layer_core::WatercolorTip::Round as u8) }).unwrap();
        assert!(!s.bubbles().into_iter().find(|b| b.id == bid).unwrap().rings.iter().any(|r| r.setting == "angle"), "{preset:?}: switching to Round hides Angle ring");
    }

    for edge_lifts_first in [true, false] {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "watercolor_edge_softness".into(), value: 0.1 }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        let prepared = s.engine.configured_brush().clone();
        s.renderer_mut().ready_brush = Some(prepared);
        settle(&mut s);
        let controls = s.test_controls();
        let edge_ref = controls.find_action(ControlSurface::BrushSettings, &act("watercolor_edge_softness", ContactPhase::Down, Some(0.0))).unwrap();
        let sz_ref = controls.find_action(ControlSurface::Toolbar, &act("size", ContactPhase::Down, Some(0.0))).unwrap();
        let (c_e, c_s) = (UiSession::<Recorder>::test_contact_id(720), UiSession::<Recorder>::test_contact_id(721));

        s.renderer_mut().settling = true;
        s.renderer_mut().painting_unready = true;
        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 1, PenPhase::Down, [100., 180.]);
        assert!(s.dispatch(ControlInput::down(edge_ref, c_e, s.state.phone.turn_generation, act("watercolor_edge_softness", ContactPhase::Down, Some(0.8)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::down(sz_ref, c_s, s.state.phone.turn_generation, act("size", ContactPhase::Down, Some(56.0)))).unwrap().control_admitted);
        pen_at(&mut s, 2, PenPhase::Move, [180., 180.]);
        if edge_lifts_first {
            assert!(s.dispatch(ControlInput::up(c_e, act("watercolor_edge_softness", ContactPhase::Up, Some(0.85)))).unwrap().control_admitted);
            pen_at(&mut s, 3, PenPhase::Move, [250., 180.]);
            assert!(s.dispatch(ControlInput::up(c_s, act("size", ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
        } else {
            assert!(s.dispatch(ControlInput::up(c_s, act("size", ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
            pen_at(&mut s, 3, PenPhase::Move, [250., 180.]);
            assert!(s.dispatch(ControlInput::up(c_e, act("watercolor_edge_softness", ContactPhase::Up, Some(0.85)))).unwrap().control_admitted);
        }
        pen_at(&mut s, 4, PenPhase::Up, [320., 180.]);
        s.renderer_mut().settling = false;
        s.renderer_mut().painting_unready = false;
        settle(&mut s);
        let dabs = s.renderer_mut().recorded_dabs.clone();
        assert!(dabs.len() >= 2 && (dabs.last().unwrap().hardness - 0.15).abs() < 0.05 && dabs.last().unwrap().live.wash_tip & layer_core::StrokeInkTip::HARDNESS != 0, "edge_lifts_first={edge_lifts_first}: edge softness applies with Size");
        assert!((dabs.last().unwrap().live.size_scale - 64.0 / 24.0).abs() < 0.1);

        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 20, PenPhase::Down, [100., 280.]);
        pen_at(&mut s, 21, PenPhase::Up, [140., 280.]);
        settle(&mut s);
        assert!((s.renderer_mut().recorded_dabs[0].hardness - 0.15).abs() < 0.05 && s.renderer_mut().recorded_dabs[0].live.wash_tip == 0);
    }

    let mut rnd = session(Platform::Gtk);
    rnd.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
    rnd.dispatch(UiAction::SetBrushSize { value: 32.0 }).unwrap();
    rnd.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    rnd.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 1.0 }).unwrap();
    rnd.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    settle(&mut rnd);
    let r_ref = rnd.test_controls().find_action(ControlSurface::BrushSettings, &act("roundness", ContactPhase::Down, Some(0.0))).unwrap();
    let c_r = UiSession::<Recorder>::test_contact_id(730);
    rnd.renderer_mut().recorded_dabs.clear();
    pen_at(&mut rnd, 1, PenPhase::Down, [100., 180.]);
    assert!(rnd.dispatch(ControlInput::down(r_ref, c_r, rnd.state.phone.turn_generation, act("roundness", ContactPhase::Down, Some(0.35)))).unwrap().control_admitted);
    pen_at(&mut rnd, 2, PenPhase::Move, [200., 180.]);
    rnd.frame(20_000_000, 20_000_000).unwrap();
    let mid_r = rnd.renderer_mut().recorded_dabs.last().unwrap();
    assert!(mid_r.live.wash_tip & layer_core::StrokeInkTip::ASPECT != 0 && mid_r.radii[1] < mid_r.radii[0] * 0.6);
    assert!(rnd.dispatch(ControlInput::cancel(c_r)).unwrap().control_admitted);
    pen_at(&mut rnd, 3, PenPhase::Move, [280., 180.]);
    pen_at(&mut rnd, 4, PenPhase::Up, [320., 180.]);
    settle(&mut rnd);
    assert_eq!(rnd.renderer_mut().recorded_dabs.last().unwrap().live.wash_tip, 0);
    assert!((rnd.engine.configured_brush().aspect - 1.0).abs() < 1e-4);

    let mut mask_w = session(Platform::Gtk);
    let layer_h = mask_w.engine.document().scene().order()[0];
    mask_w.dispatch(UiAction::Layer { action: LayerAction::AddMask { id: occurrence_token(layer_h), replace: false } }).unwrap();
    mask_w.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
    assert_eq!(mask_w.live_brush_setting_place("size", mask_w.state.brush.preset, false), Some(crate::control_offers::EditPlaces::SIZE));
    for id in ["roundness", "watercolor_edge_softness", "angle"] {
        assert_eq!(mask_w.live_brush_setting_place(id, mask_w.state.brush.preset, false), None, "wash on mask excludes {id}");
    }
}

#[test]
fn hardness_profile_keeps_prepared_brush_and_worker_style() {
    use layer_core::{StrokeInk, StrokeInkTip};
    use layer_engine::{LiveEditDabJob, live_edit_dabs_worker_job};

    let mk = |s: &UiSession<Recorder>, seq: u64, phase: PenPhase, pos: [f32; 2], ts: u64| PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: ts,
        view_revision: s.state.camera.revision,
        surface_position: layer_core::Point { x: pos[0], y: pos[1] },
        pressure: 1.0,
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        phase,
        tool: layer_engine::ToolKind::Pen,
        flags: layer_engine::SampleFlags::PRIMARY,
    };

    for undo_before_down in [true, false] {
        let mut s = session(Platform::Gtk);
        s.renderer_mut().tiled_sources = true;
        s.engine.set_instant_feedback(layer_engine::InstantFeedbackConfig { enabled: false, use_platform_prediction: false, ..Default::default() }).unwrap();
        s.frame(1, 1).unwrap();
        s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 32.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 1.0 }).unwrap();
        let prepared = s.engine.configured_brush().clone();
        let prepared_key = layer_render_wgpu::ShaderBrushKey::new(s.engine.document(), &prepared);
        s.renderer_mut().ready_brush = Some(prepared.clone());
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "scatter_across".into(), value: 0.6 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "shift_along".into(), value: 0.25 }).unwrap();
        assert!(layer_render_wgpu::ShaderBrushKey::new(s.engine.document(), s.engine.configured_brush()) == prepared_key);
        s.dispatch(UiAction::SetToolSetting { id: "scatter_across".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "shift_along".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.4 }).unwrap();
        settle(&mut s);

        let target = s.engine.document().working.target.unwrap();
        let before_a = s.engine.document().target_raster(target).unwrap().identity();
        s.renderer_mut().hold_captures = true;
        for (seq, ph, pos) in [(1, PenPhase::Down, [80., 120.]), (2, PenPhase::Move, [160., 120.]), (3, PenPhase::Up, [200., 120.])] {
            let ev = mk(&s, seq, ph, pos, seq * 10_000_000);
            s.pen(ev);
        }
        s.frame(50_000_000, 50_000_000).unwrap();
        let (_, _, tile_a) = publish_unbacked_held(&mut s);
        assert!(s.engine.settled_stamp_copy_pending());

        s.renderer_mut().settling = true;
        s.renderer_mut().painting_unready = true;
        let expected_down = if undo_before_down { 1.0 } else { 0.7 };
        if undo_before_down {
            s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
        } else {
            s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.7 }).unwrap();
        }
        let mut down_brush = prepared.clone();
        down_brush.hardness = expected_down;
        let b_down_ink = StrokeInk::from_brush(&down_brush);
        s.pen(mk(&s, 10, PenPhase::Down, [160., 220.], 400_000_000));
        if undo_before_down {
            s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.7 }).unwrap();
        } else {
            s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
        }

        s.renderer_mut().recorded_dabs.clear();
        s.renderer_mut().canvas_batches.clear();
        s.renderer_mut().settling = false;
        s.renderer_mut().painting_unready = false;
        s.frame(420_000_000, 420_000_000).unwrap();
        assert!(s.engine.has_active_stroke(), "undo_before_down={undo_before_down}: B started while A copy is held");
        assert!((s.renderer_mut().recorded_dabs[0].hardness - expected_down).abs() < 1e-4, "initial held Down dab uses {expected_down}");
        s.renderer_mut().recorded_dabs.clear();
        s.renderer_mut().canvas_batches.clear();
        for (seq, ph, pos, tip) in [
            (11, PenPhase::Move, [220., 220.], Some(StrokeInkTip::with_hardness(0.0))),
            (12, PenPhase::Move, [270., 220.], Some(StrokeInkTip::with_hardness(0.0))),
            (13, PenPhase::Move, [330., 220.], Some(StrokeInkTip::with_hardness(expected_down))),
            (14, PenPhase::Move, [370., 220.], Some(StrokeInkTip::with_hardness(expected_down))),
            (15, PenPhase::Up, [390., 220.], None),
        ] {
            let ev = mk(&s, seq, ph, pos, (35 + seq) * 10_000_000);
            s.pen(ev);
            if let Some(t) = tip { s.engine.queue_ink_change(ev, StrokeInk { tip: t, ..b_down_ink }); }
        }
        s.frame(520_000_000, 520_000_000).unwrap();
        assert!(s.engine.has_active_stroke(), "undo_before_down={undo_before_down}: B sweeps while A copy is held");
        assert!(s.engine.raster_backing_pending() && s.engine.metrics().committed_strokes == 1, "A copy stays held through B sweep");
        let live_dabs = s.renderer_mut().recorded_dabs.clone();
        let live_style = s.renderer_mut().canvas_batches.first().unwrap().1.clone();
        assert!(live_dabs.len() >= 3);
        assert!((live_dabs.first().unwrap().hardness - expected_down).abs() < 1e-4, "first dab uses Down hardness {expected_down}");
        assert!(live_dabs.iter().any(|d| d.hardness <= 0.05), "live B swept to 0.0");
        assert!((live_dabs.last().unwrap().hardness - expected_down).abs() < 1e-4, "live B returned to {expected_down}");
        assert!(layer_render_wgpu::ShaderBrushKey::new(s.engine.document(), s.engine.configured_brush()) == prepared_key);

        s.renderer_mut().recorded_dabs.clear();
        s.renderer_mut().canvas_batches.clear();
        s.renderer_mut().reset_submits = 0;
        s.renderer_mut().restored_rasters.clear();
        tile_a.publish(Err("A copy failed".into())).unwrap();
        s.renderer_mut().hold_captures = false;
        settle(&mut s);
        assert!(!s.engine.has_active_stroke() && s.deferred_edits.is_empty());
        assert!(s.renderer_mut().reset_submits > 0 && s.renderer_mut().restored_rasters.contains(&(target, before_a)));
        let rebuilt_dabs = s.renderer_mut().recorded_dabs.clone();
        let rebuilt_style = s.renderer_mut().canvas_batches.first().unwrap().1.clone();
        assert!(rebuilt_dabs.len() >= live_dabs.len());
        assert_eq!(&rebuilt_dabs[..live_dabs.len()], live_dabs.as_slice(), "rebuilt prefix matches live sweep bitwise");
        assert!((rebuilt_dabs.last().unwrap().hardness - expected_down).abs() < 1e-4);
        assert!((rebuilt_style.diameter - live_style.diameter).abs() < 1e-4);
        let expected_after = if undo_before_down { 0.7 } else { 1.0 };
        assert!((s.engine.configured_brush().hardness - expected_after).abs() < 1e-4, "post-Down edit applied after B");

        let cancel_down_ink = StrokeInk::from_brush(s.engine.configured_brush());
        for (seq, ph, pos, tip) in [
            (20, PenPhase::Down, [100., 300.], None),
            (21, PenPhase::Move, [180., 300.], Some(StrokeInkTip::with_hardness(0.1))),
            (22, PenPhase::Cancel, [180., 300.], None),
        ] {
            let ev = mk(&s, seq, ph, pos, (80 + seq) * 10_000_000);
            s.pen(ev);
            if let Some(t) = tip { s.engine.queue_ink_change(ev, StrokeInk { tip: t, ..cancel_down_ink }); }
        }
        settle(&mut s);

        s.renderer_mut().recorded_dabs.clear();
        for (seq, ph, pos) in [(30, PenPhase::Down, [100., 360.]), (31, PenPhase::Move, [200., 360.]), (32, PenPhase::Up, [240., 360.])] {
            let ev = mk(&s, seq, ph, pos, (120 + seq) * 10_000_000);
            s.pen(ev);
        }
        settle(&mut s);
        let fresh = s.renderer_mut().recorded_dabs.clone();
        assert!(!fresh.is_empty() && fresh.iter().all(|d| (d.hardness - expected_after).abs() < 1e-4), "fresh stroke after Cancel keeps clean Down hardness");

        invoke(&mut s, CommandId::EditLastStroke);
        s.renderer_mut().recorded_dabs.clear();
        s.renderer_mut().canvas_batches.clear();
        let c_down_ink = StrokeInk::from_brush(s.engine.configured_brush());
        for (seq, ph, pos, tip) in [
            (40, PenPhase::Down, [160., 260.], None),
            (41, PenPhase::Move, [220., 260.], Some(StrokeInkTip::with_hardness(0.0))),
            (42, PenPhase::Move, [270., 260.], Some(StrokeInkTip::with_hardness(0.0))),
            (43, PenPhase::Move, [330., 260.], Some(StrokeInkTip::with_hardness(expected_after))),
            (44, PenPhase::Up, [380., 260.], None),
        ] {
            let ev = mk(&s, seq, ph, pos, (160 + seq) * 10_000_000);
            s.pen(ev);
            if let Some(t) = tip { s.engine.queue_ink_change(ev, StrokeInk { tip: t, ..c_down_ink }); }
        }
        settle(&mut s);
        let c_dabs = s.renderer_mut().recorded_dabs.clone();
        let c_style = s.renderer_mut().canvas_batches.first().unwrap().1.clone();
        assert!(c_dabs.iter().any(|d| d.hardness <= 0.05) && (c_dabs.last().unwrap().hardness - expected_after).abs() < 1e-4);

        s.renderer_mut().recorded_dabs.clear();
        s.renderer_mut().canvas_batches.clear();
        s.engine.settle_last_stroke(layer_engine::LiveBrushEdit::Apply(Box::new(|b| Some(b.clone()))));
        s.frame(2_500_000_000, 2_500_000_000).unwrap();
        let job = s.engine.take_live_edit_dab_job().unwrap();
        let worker_out = LiveEditDabJob::decode_reply(live_edit_dabs_worker_job(job.encode_request().unwrap()));
        s.engine.complete_live_edit_dab_job(job.id, worker_out);
        settle(&mut s);
        let worker_dabs = s.renderer_mut().recorded_dabs.clone();
        let worker_style = s.renderer_mut().canvas_batches.first().unwrap().1.clone();
        assert_eq!(worker_dabs, c_dabs, "worker live edit matches original sweep bitwise");
        assert!((worker_style.diameter - c_style.diameter).abs() < 1e-4);

        s.renderer_mut().recorded_dabs.clear();
        s.engine.settle_last_stroke(layer_engine::LiveBrushEdit::Apply(Box::new(|b| Some(b.clone()))));
        s.frame(2_600_000_000, 2_600_000_000).unwrap();
        let local_job = s.engine.take_live_edit_dab_job().unwrap();
        let local_id = local_job.id;
        s.engine.complete_live_edit_dab_job(local_id, local_job.run());
        settle(&mut s);
        assert_eq!(s.renderer_mut().recorded_dabs, worker_dabs, "local live edit matches worker bitwise");

        let mut sp = session(Platform::Gtk);
        sp.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
        sp.dispatch(UiAction::SetBrushSize { value: 28.0 }).unwrap();
        sp.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        sp.dispatch(UiAction::SetToolSetting { id: "timed_emission".into(), value: 60.0 }).unwrap();
        sp.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.9 }).unwrap();
        sp.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 1.0 }).unwrap();
        sp.dispatch(UiAction::SetToolSetting { id: "angle".into(), value: 0.0 }).unwrap();
        settle(&mut sp);
        sp.renderer_mut().recorded_dabs.clear();
        sp.engine.recording.lock().unwrap().start("held-tip").unwrap();
        sp.pen(mk(&sp, 50, PenPhase::Down, [140., 220.], 500_000_000));
        sp.frame(510_000_000, 510_000_000).unwrap();
        let first_print = sp.renderer_mut().recorded_dabs[0];
        assert!((first_print.hardness - 0.9).abs() < 1e-3 && (first_print.radii[0] - first_print.radii[1]).abs() < 1e-2);
        sp.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.2 }).unwrap();
        sp.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 0.4 }).unwrap();
        sp.dispatch(UiAction::SetToolSetting { id: "angle".into(), value: 0.65 }).unwrap();
        sp.dispatch(UiAction::SetToolSetting { id: "scatter_along".into(), value: 0.2 }).unwrap();
        sp.dispatch(UiAction::SetToolSetting { id: "scatter_across".into(), value: 0.4 }).unwrap();
        sp.dispatch(UiAction::SetToolSetting { id: "shift_along".into(), value: 0.25 }).unwrap();
        sp.dispatch(UiAction::SetToolSetting { id: "shift_across".into(), value: -0.3 }).unwrap();
        sp.frame(660_000_000, 660_000_000).unwrap();
        sp.pen(mk(&sp, 51, PenPhase::Up, [140., 220.], 700_000_000));
        sp.frame(720_000_000, 720_000_000).unwrap();
        let held_dabs = sp.renderer_mut().recorded_dabs.clone();
        assert!(held_dabs.iter().any(|d| {
            let prop = d.radii[0].min(d.radii[1]) / d.radii[0].max(d.radii[1]);
            (d.hardness - 0.2).abs() < 1e-3 && prop < 0.6 && d.rotation[1].atan2(d.rotation[0]).abs() > 0.3
                && (d.center.x - first_print.center.x).hypot(d.center.y - first_print.center.y) > 2.0
        }));
        sp.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let recs = layer_engine::recording::read(sp.engine.recording.lock().unwrap().bytes().unwrap().as_slice()).unwrap();
        assert!(recs.iter().any(|r| matches!(r, layer_engine::recording::Record::TimedInkTip { tip, .. } if tip.mask == StrokeInkTip::ALL)));
    }
}

#[test]
fn first_paint_release_or_failure_keeps_order_before_queued_selection_and_return_clip() {
    let custom_px: Arc<[u8]> = vec![205u8; 16 * 16].into();
    let custom_id = layer_core::tip_masks::tip_identity(16, 16, &custom_px);
    let custom_asset = layer_core::tip_masks::tip_asset_id(&custom_id);
    let pb = DefaultBrushPreset::Paintbrush as u32;

    for first_fails in [false, true] {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
        s.renderer_mut().painting_unready = true;
        pen_at(&mut s, 1, PenPhase::Down, [120., 120.]);
        pen_at(&mut s, 2, PenPhase::Move, [180., 120.]);
        pen_at(&mut s, 3, PenPhase::Up, [200., 120.]);
        assert!(s.holding_input());

        invoke(&mut s, CommandId::SelectionBrush);
        pen_at(&mut s, 10, PenPhase::Down, [120., 220.]);
        pen_at(&mut s, 11, PenPhase::Move, [240., 220.]);
        pen_at(&mut s, 12, PenPhase::Up, [280., 220.]);
        assert!(s.engine.backend().selection_updates.is_empty(), "first_fails={first_fails}: selection waits behind first paint");

        let notice_before = s.last_notice_id();
        if first_fails {
            s.renderer_mut().brush_unavailable = true;
        } else {
            s.renderer_mut().painting_unready = false;
        }
        s.frame(20_000_000, 20_000_000).unwrap();
        s.frame(40_000_000, 40_000_000).unwrap();
        if first_fails {
            assert_eq!(s.engine.metrics().committed_strokes, 0, "failed first paint commits nothing");
            assert_eq!(s.last_notice_id(), notice_before + 1, "failed first paint raised brush notice before selection stroke ran");
        } else {
            assert_eq!(s.engine.metrics().committed_strokes, 1, "released first paint commits first");
            assert_eq!(s.last_notice_id(), notice_before);
        }
        assert!(s.engine.backend().selection_updates.iter().any(|u| u.finish), "first_fails={first_fails}: queued selection ran after first paint");
        let finish_id = s.engine.backend().selection_updates.iter().rev().find(|u| u.finish).unwrap().id;
        s.renderer_mut().selection_reply = Some(layer_render::SelectionPaintResult {
            changed: true,
            request_id: finish_id,
            pixels: Arc::new(layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0xff00_00ff]).unwrap()),
        });
        s.frame(60_000_000, 60_000_000).unwrap();
        assert!(s.engine.document().working.selection.is_some());

        s.renderer_mut().brush_unavailable = false;
        s.renderer_mut().painting_unready = true;
        s.try_mutate_session(|m| {
            m.tools.set_tip(pb, crate::TipTarget::Primary, crate::brush_settings::SavedBrushTip::image(custom_asset.clone()))
        }).unwrap();
        invoke(&mut s, CommandId::Brush);
        s.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
        s.renderer_mut().canvas_batches.clear();
        let undo_before_return = s.engine.undo_len();
        let strokes_before_return = s.engine.metrics().committed_strokes;

        pen_at(&mut s, 20, PenPhase::Down, [120., 300.]);
        pen_at(&mut s, 21, PenPhase::Move, [180., 300.]);
        pen_at(&mut s, 22, PenPhase::Move, [240., 300.]);
        pen_at(&mut s, 23, PenPhase::Up, [280., 300.]);
        assert!(s.holding_input(), "first_fails={first_fails}: return stroke waits whole for its own inputs");
        assert_eq!(s.engine.metrics().committed_strokes, strokes_before_return);

        s.renderer_mut().painting_unready = false;
        s.frame(80_000_000, 80_000_000).unwrap();
        assert!(s.holding_input(), "first_fails={first_fails}: still waits for its custom tip");
        s.tip_loaded(&custom_id, 16, 16, custom_px.clone()).unwrap();
        settle(&mut s);
        assert!(!s.holding_input() && s.deferred_edits.is_empty());
        assert_eq!(s.engine.metrics().committed_strokes, strokes_before_return + 1, "one committed stroke on return");
        assert_eq!(s.engine.undo_len(), undo_before_return + 1, "one changed commit");
        let last = s.renderer_mut().canvas_batches.last().expect("return stroke batches");
        assert!(last.1.selection.is_some(), "return stroke runs under the new clip");
        assert_eq!(last.1.tip.primary_asset().map(|a| a.0.as_ref()), Some(custom_asset.as_str()));
        let xs: Vec<f32> = s.renderer_mut().canvas_batches.iter().flat_map(|(_, _, d)| d.iter().map(|dab| dab.center.x)).collect();
        assert!(xs.iter().any(|&x| x <= 140.) && xs.iter().any(|&x| x >= 260.), "whole stroke preserved: {xs:?}");
    }

    let mut notice_only = session(Platform::Gtk);
    notice_only.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
    notice_only.renderer_mut().painting_unready = true;
    pen_at(&mut notice_only, 1, PenPhase::Down, [120., 120.]);
    pen_at(&mut notice_only, 2, PenPhase::Up, [160., 120.]);
    invoke(&mut notice_only, CommandId::SelectionBrush);
    notice_only.renderer_mut().brush_unavailable = true;
    notice_only.frame(20_000_000, 20_000_000).unwrap();
    assert_eq!(notice_text(&notice_only), Some(notice_only.localization().text(MessageId::COMMON_BRUSH_UNAVAILABLE).as_ref()));
    assert_eq!(notice_only.layer_interaction.tool, LayerCanvasTool::Selection { kind: SelectionTool::Brush });
}

#[test]
fn finger_borrowing_and_eraser_end_remaps_test_only_receiving_route_with_and_without_hover() {
    use crate::session::tests::surface_at;
    let touch_sample = |s: &mut UiSession<Recorder>, id: u64, phase: ContactPhase, pt: [f32; 2], ms: u64| {
        let time_ns = 1_000_000_000 + ms * 1_000_000;
        let reply = s.input(pointer_input(id, phase, PointerKind::Touch, PointerButton::Primary, pt, time_ns)).unwrap();
        if reply.paint {
            let pphase = match phase { ContactPhase::Down => PenPhase::Down, ContactPhase::Move => PenPhase::Move, ContactPhase::Up => PenPhase::Up, ContactPhase::Cancel => PenPhase::Cancel };
            let ev = PenEvent { device_id: 1000 + id, sequence: 0, timestamp_ns: time_ns, surface_position: layer_core::Point { x: pt[0], y: pt[1] }, tool: layer_engine::ToolKind::Finger, phase: pphase, ..event(s, 0, pphase, 1.) };
            s.pen(ev);
        }
    };
    let mut borrow_out = session(Platform::Gtk);
    borrow_out.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
    borrow_out.state.settings.finger_drawing = FingerDrawing::Lasso;
    borrow_out.renderer_mut().painting_unready = true;
    borrow_out.renderer_mut().brush_unavailable = true;
    let p0 = surface_at(&borrow_out, [120., 120.]);
    let p1 = surface_at(&borrow_out, [240., 120.]);
    let p2 = surface_at(&borrow_out, [180., 240.]);
    for (phase, pos, t) in [(ContactPhase::Down, p0, 10), (ContactPhase::Move, p1, 20), (ContactPhase::Move, p2, 30), (ContactPhase::Up, p2, 40)] {
        touch_sample(&mut borrow_out, 1, phase, [pos.x, pos.y], t);
    }
    borrow_out.frame(50_000_000, 50_000_000).unwrap();
    assert!(!borrow_out.holding_input() && borrow_out.state.notice.is_none());
    assert!(borrow_out.engine.document().working.selection.is_some(), "borrowed finger Lasso acted despite cold/failed Wash");
    assert_eq!(borrow_out.state.brush.preset, DefaultBrushPreset::WatercolorWash as u32, "outgoing Wash restored on lift");

    let mut borrow_in = session(Platform::Gtk);
    invoke(&mut borrow_in, CommandId::SelectionBrush);
    borrow_in.state.settings.finger_drawing = FingerDrawing::Eraser;
    borrow_in.renderer_mut().painting_unready = true;
    let p0 = surface_at(&borrow_in, [120., 120.]);
    let p1 = surface_at(&borrow_in, [220., 120.]);
    touch_sample(&mut borrow_in, 2, ContactPhase::Down, [p0.x, p0.y], 10);
    touch_sample(&mut borrow_in, 2, ContactPhase::Move, [p1.x, p1.y], 20);
    touch_sample(&mut borrow_in, 2, ContactPhase::Up, [p1.x, p1.y], 30);
    assert!(borrow_in.holding_input(), "borrowed finger Eraser waits on its own shaders");
    borrow_in.renderer_mut().painting_unready = false;
    settle(&mut borrow_in);
    assert_eq!(borrow_in.engine.metrics().committed_strokes, 1);
    assert_eq!(borrow_in.layer_interaction.tool, LayerCanvasTool::Selection { kind: SelectionTool::Brush }, "SelectionBrush restored after borrowed Eraser");

    for with_hover in [false, true] {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
        s.state.settings.eraser_end = crate::EraserEnd { tool: Some(CommandId::SelectionBrush), erase: false };
        s.renderer_mut().painting_unready = true;
        s.renderer_mut().brush_unavailable = true;
        let eraser_evt = |s: &UiSession<Recorder>, seq, phase, pt| PenEvent {
            tool: layer_engine::ToolKind::Eraser,
            surface_position: surface_at(s, pt),
            ..event(s, seq, phase, 0.8)
        };
        if with_hover {
            s.cursor_input(Some(eraser_evt(&s, 1, PenPhase::Hover, [120., 220.])));
        }
        s.pen(eraser_evt(&s, 2, PenPhase::Down, [120., 220.]));
        s.pen(eraser_evt(&s, 3, PenPhase::Move, [200., 220.]));
        s.pen(eraser_evt(&s, 4, PenPhase::Up, [220., 220.]));
        s.frame(20_000_000, 20_000_000).unwrap();
        assert!(!s.holding_input() && s.state.notice.is_none(), "with_hover={with_hover}: eraser end mapped to SelectionBrush never tests outgoing Wash");
        let id = s.engine.backend().selection_updates.iter().rev().find(|u| u.finish).unwrap().id;
        s.renderer_mut().selection_reply = Some(layer_render::SelectionPaintResult {
            changed: true,
            request_id: id,
            pixels: Arc::new(layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0xff00_00ff]).unwrap()),
        });
        s.frame(40_000_000, 40_000_000).unwrap();
        assert!(s.engine.document().working.selection.is_some());

        if with_hover {
            s.cursor_input(Some(PenEvent { surface_position: surface_at(&s, [120., 260.]), ..event(&s, 9, PenPhase::Hover, 0.0) }));
        }
        pen_at(&mut s, 10, PenPhase::Down, [120., 260.]);
        pen_at(&mut s, 11, PenPhase::Up, [140., 260.]);
        assert_eq!(notice_text(&s), Some(s.localization().text(MessageId::COMMON_BRUSH_UNAVAILABLE).as_ref()), "with_hover={with_hover}: tip return tests incoming Wash");

        let mut rev = session(Platform::Gtk);
        invoke(&mut rev, CommandId::SelectionBrush);
        rev.state.settings.eraser_end = crate::EraserEnd { tool: Some(CommandId::Eraser), erase: true };
        rev.renderer_mut().painting_unready = true;
        if with_hover {
            rev.cursor_input(Some(eraser_evt(&rev, 1, PenPhase::Hover, [120., 220.])));
        }
        rev.pen(eraser_evt(&rev, 2, PenPhase::Down, [120., 220.]));
        rev.pen(eraser_evt(&rev, 3, PenPhase::Up, [160., 220.]));
        assert!(rev.holding_input(), "with_hover={with_hover}: eraser end mapped to cold Eraser waits for Eraser");
        rev.renderer_mut().brush_unavailable = true;
        rev.frame(20_000_000, 20_000_000).unwrap();
        assert!(!rev.holding_input());
        assert_eq!(notice_text(&rev), Some(rev.localization().text(MessageId::COMMON_BRUSH_UNAVAILABLE).as_ref()));
        rev.state.notice = None;
        if with_hover {
            rev.cursor_input(Some(PenEvent { surface_position: surface_at(&rev, [120., 260.]), ..event(&rev, 9, PenPhase::Hover, 0.0) }));
        }
        pen_at(&mut rev, 10, PenPhase::Down, [120., 260.]);
        pen_at(&mut rev, 11, PenPhase::Move, [200., 260.]);
        pen_at(&mut rev, 12, PenPhase::Up, [220., 260.]);
        rev.frame(40_000_000, 40_000_000).unwrap();
        assert!(!rev.holding_input() && rev.state.notice.is_none(), "with_hover={with_hover}: returning to SelectionBrush never tests outgoing failed Eraser");
        assert!(rev.engine.backend().selection_updates.iter().any(|u| u.finish));
    }
}

#[test]
fn gpen_pooling_cutoff_at_2048_and_2049_px() {
    for (diameter, expect_pooled) in [(2048.0_f32, false), (2049.0_f32, true)] {
        let mut s = session(Platform::Gtk);
        s.renderer_mut().tiled_sources = true;
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: diameter }).unwrap();
        settle(&mut s);
        s.renderer_mut().canvas_batches.clear();
        pen_at(&mut s, 1, PenPhase::Down, [300., 300.]);
        pen_at(&mut s, 2, PenPhase::Move, [340., 300.]);
        pen_at(&mut s, 3, PenPhase::Up, [340., 300.]);
        settle(&mut s);
        let style = &s.renderer_mut().canvas_batches.first().expect("stroke batch").1;
        assert_eq!(style.pooled_contact, expect_pooled, "artwork G-Pen at {diameter} px");
    }

    let mut mask_s = session(Platform::Gtk);
    mask_s.renderer_mut().tiled_sources = true;
    mask_s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    mask_s.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.0 }).unwrap();
    mask_s.dispatch(UiAction::SetBrushSize { value: 2049.0 }).unwrap();
    let occ = mask_s.engine.document().working.occurrence.unwrap();
    layer(&mut mask_s, LayerAction::AddMask { id: occurrence_token(occ), replace: false });
    settle(&mut mask_s);
    mask_s.renderer_mut().canvas_batches.clear();
    pen_at(&mut mask_s, 1, PenPhase::Down, [300., 300.]);
    pen_at(&mut mask_s, 2, PenPhase::Up, [320., 300.]);
    settle(&mut mask_s);
    assert!(!mask_s.renderer_mut().canvas_batches.first().expect("mask batch").1.pooled_contact, "layer mask never pools at 2049 px");
}

#[test]
fn live_tip_controls_drag_return_queues_rollback_cancellation_and_ownership() {
    use crate::{BrushLibraryAction, BrushSettingsAction, BubbleAction, ControlSurface, LibraryKey};

    let act = |id: &str, phase: ContactPhase, value: Option<f32>| UiAction::ToolSettingContact { id: id.into(), phase, value, gesture_id: 0 };
    let find_ref = |s: &mut UiSession<Recorder>, surface: ControlSurface, id: &str| {
        s.test_controls().find_action(surface, &act(id, ContactPhase::Down, Some(0.0))).unwrap()
    };
    let answer_rename = |s: &mut UiSession<Recorder>, kept: bool| {
        let op = s.state.requests.iter().rev().find_map(|r| match &r.kind {
            HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
            _ => None,
        }).unwrap();
        if kept {
            let loc = s.localization().clone();
            let receipt = op.apply(&mut s.tools.snapshot(), &mut s.state.tool_slots.clone(), &loc).unwrap();
            s.apply_accepted_brush_op(None, None, receipt).unwrap();
        } else {
            s.finish_rejected_brush_op(op.history_step_id());
        }
    };
    let manage = |s: &mut UiSession<Recorder>| {
        s.configure_workspace_manager(ManagedWorkspace {
            id: "test".into(), name: "Painting".into(), baseline: durable_layout(&s.state.workspace.layout),
            switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
        }).unwrap();
    };

    for corrected_down in [false, true] {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.8 }).unwrap();
        settle(&mut s);
        s.renderer_mut().recorded_dabs.clear();
        s.engine.recording.lock().unwrap().start("return").unwrap();
        if corrected_down {
            s.renderer_mut().settling = true;
            s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.6 }).unwrap();
            pen_at(&mut s, 1, PenPhase::Down, [80., 160.]);
            s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.8 }).unwrap();
            s.renderer_mut().settling = false;
            settle(&mut s);
        } else {
            pen_at(&mut s, 1, PenPhase::Down, [80., 160.]);
        }
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.2 }).unwrap();
        pen_at(&mut s, 2, PenPhase::Move, [150., 160.]);
        s.dispatch(UiAction::SetColor { rgba: [0.1, 0.2, 0.9, 1.0] }).unwrap();
        pen_at(&mut s, 3, PenPhase::Move, [210., 160.]);
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.2 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.8 }).unwrap();
        pen_at(&mut s, 4, PenPhase::Move, [280., 160.]);
        pen_at(&mut s, 5, PenPhase::Up, [320., 160.]);
        settle(&mut s);
        s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let recs = layer_engine::recording::read(s.engine.recording.lock().unwrap().bytes().unwrap().as_slice()).unwrap();
        let last_tip_rec = recs.iter().rev().find(|r| matches!(r, layer_engine::recording::Record::Ink { .. } | layer_engine::recording::Record::InkTip { .. })).unwrap();
        if corrected_down {
            assert!(matches!(last_tip_rec, layer_engine::recording::Record::InkTip { tip, .. } if tip.hardness().is_some_and(|h| (h - 0.8).abs() < 1e-4)), "corrected Down 0.6 keeps 0.8 override");
        } else {
            assert!(matches!(last_tip_rec, layer_engine::recording::Record::Ink { .. }), "actual Down 0.8 clears override on return to 0.8");
        }
    }

    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    let preset = s.state.brush.preset;
    s.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 1.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 1.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "angle".into(), value: 0.0 }).unwrap();
    invoke(&mut s, CommandId::EditLastStroke);
    pen_at(&mut s, 1, PenPhase::Down, [80., 80.]);
    pen_at(&mut s, 2, PenPhase::Move, [140., 80.]);
    pen_at(&mut s, 3, PenPhase::Up, [140., 80.]);
    settle(&mut s);
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    manage(&mut s);
    let settles_before = s.engine.backend().live_settle_submits;
    let doc_undos_before = s.engine.undo_len();
    s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();

    s.renderer_mut().recorded_dabs.clear();
    pen_at(&mut s, 10, PenPhase::Down, [80., 200.]);
    let h_ref = find_ref(&mut s, ControlSurface::BrushSettings, "hardness");
    let cid1 = UiSession::<Recorder>::test_contact_id(801);
    let cid_dup = UiSession::<Recorder>::test_contact_id(802);
    assert!(s.dispatch(ControlInput::down(h_ref, cid1, s.state.phone.turn_generation, act("hardness", ContactPhase::Down, Some(1.0)))).unwrap().control_admitted);
    assert!(matches!(s.controls.setting(cid1).unwrap().kind, control_offers::SettingEditKind::Brush(ref b) if b.participated));
    assert!(!s.dispatch(ControlInput::down(h_ref, cid_dup, s.state.phone.turn_generation, act("hardness", ContactPhase::Down, Some(0.5)))).unwrap().control_admitted, "duplicate owner rejected");
    assert!(s.dispatch(ControlInput::moved(cid1, act("hardness", ContactPhase::Move, Some(0.0)))).unwrap().control_admitted);
    pen_at(&mut s, 11, PenPhase::Move, [160., 200.]);
    assert!(s.dispatch(ControlInput::moved(cid1, act("hardness", ContactPhase::Move, Some(1.0)))).unwrap().control_admitted);
    pen_at(&mut s, 12, PenPhase::Move, [240., 200.]);
    assert!(s.dispatch(ControlInput::moved(cid1, act("hardness", ContactPhase::Move, Some(0.35)))).unwrap().control_admitted);
    pen_at(&mut s, 13, PenPhase::Move, [300., 200.]);
    pen_at(&mut s, 14, PenPhase::Up, [320., 200.]);
    settle(&mut s);
    let dabs = s.renderer_mut().recorded_dabs.clone();
    assert!(dabs.iter().any(|d| (d.hardness - 1.0).abs() < 1e-3) && dabs.iter().any(|d| d.hardness <= 0.05) && dabs.iter().any(|d| (d.hardness - 0.35).abs() < 0.05));
    assert!(s.dispatch(ControlInput::up(cid1, act("hardness", ContactPhase::Up, Some(0.35)))).unwrap().control_admitted, "release after lift admitted");
    assert!(!s.dispatch(ControlInput::lost(cid1)).unwrap().control_admitted, "late tail rejected");
    answer_rename(&mut s, true);
    settle(&mut s);
    assert_eq!(s.engine.backend().live_settle_submits, settles_before, "release after lift does not redraw finished line");
    assert_eq!(s.engine.undo_len(), doc_undos_before + 1, "one Undo for changed paint");
    assert!((s.tools.brush(preset).unwrap().hardness - 0.35).abs() < 1e-3);

    let cid_amend = UiSession::<Recorder>::test_contact_id(803);
    assert!(s.dispatch(ControlInput::down(h_ref, cid_amend, s.state.phone.turn_generation, act("hardness", ContactPhase::Down, Some(0.55)))).unwrap().control_admitted);
    assert!(matches!(s.controls.setting(cid_amend).unwrap().kind, control_offers::SettingEditKind::LiveBrush { .. }), "fresh drag after lift with EditLastStroke amends");
    assert!(s.dispatch(ControlInput::cancel(cid_amend)).unwrap().control_admitted);
    invoke(&mut s, CommandId::EditLastStroke);

    let r_ref = find_ref(&mut s, ControlSurface::BrushSettings, "roundness");
    let cid_pre = UiSession::<Recorder>::test_contact_id(804);
    assert!(s.dispatch(ControlInput::down(r_ref, cid_pre, s.state.phone.turn_generation, act("roundness", ContactPhase::Down, Some(0.5)))).unwrap().control_admitted);
    s.renderer_mut().recorded_dabs.clear();
    pen_at(&mut s, 20, PenPhase::Down, [80., 260.]);
    assert!(matches!(s.controls.setting(cid_pre).unwrap().kind, control_offers::SettingEditKind::Brush(ref b) if b.participated));
    assert!(s.dispatch(ControlInput::cancel(cid_pre)).unwrap().control_admitted, "rollback before lift");
    pen_at(&mut s, 21, PenPhase::Move, [180., 260.]);
    pen_at(&mut s, 22, PenPhase::Up, [220., 260.]);
    settle(&mut s);
    let rb = s.renderer_mut().recorded_dabs.clone();
    let rb_first = rb.first().unwrap();
    let rb_prop = rb_first.radii[0].min(rb_first.radii[1]) / rb_first.radii[0].max(rb_first.radii[1]);
    assert!(rb_prop < 0.7 && (rb.last().unwrap().radii[0] - rb.last().unwrap().radii[1]).abs() < 0.5);

    let a_ref = find_ref(&mut s, ControlSurface::BrushSettings, "angle");
    let cid_post = UiSession::<Recorder>::test_contact_id(805);
    pen_at(&mut s, 30, PenPhase::Down, [80., 320.]);
    assert!(s.dispatch(ControlInput::down(a_ref, cid_post, s.state.phone.turn_generation, act("angle", ContactPhase::Down, Some(0.8)))).unwrap().control_admitted);
    pen_at(&mut s, 31, PenPhase::Move, [180., 320.]);
    pen_at(&mut s, 32, PenPhase::Up, [220., 320.]);
    settle(&mut s);
    let settles_mid = s.engine.backend().live_settle_submits;
    assert!(s.dispatch(ControlInput::cancel(cid_post)).unwrap().control_admitted, "rollback after lift");
    settle(&mut s);
    assert_eq!(s.engine.backend().live_settle_submits, settles_mid);
    assert!((s.engine.configured_brush().angle_radians - 0.0).abs() < 1e-4);

    let cid_lost = UiSession::<Recorder>::test_contact_id(806);
    pen_at(&mut s, 35, PenPhase::Down, [80., 360.]);
    assert!(s.dispatch(ControlInput::down(a_ref, cid_lost, s.state.phone.turn_generation, act("angle", ContactPhase::Down, Some(0.5)))).unwrap().control_admitted);
    assert!(s.dispatch(ControlInput::lost(cid_lost)).unwrap().control_admitted);
    assert!(s.dispatch(UiAction::StepToolSetting { id: "hardness".into(), steps: 1.0 }).is_ok());
    assert!(s.dispatch(UiAction::ResetToolSetting { id: "hardness".into() }).is_ok());
    pen_at(&mut s, 36, PenPhase::Up, [160., 360.]);
    settle(&mut s);

    s.dispatch(UiAction::SelectEraserBrush { id: DefaultBrushPreset::BlockEraser as u32 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "thickness".into(), value: 1.0 }).unwrap();
    settle(&mut s);
    s.renderer_mut().recorded_dabs.clear();
    pen_at(&mut s, 40, PenPhase::Down, [80., 180.]);
    s.dispatch(UiAction::SetToolSetting { id: "thickness".into(), value: 0.25 }).unwrap();
    pen_at(&mut s, 41, PenPhase::Move, [200., 180.]);
    pen_at(&mut s, 42, PenPhase::Up, [260., 180.]);
    settle(&mut s);
    assert!(s.renderer_mut().recorded_dabs.iter().any(|d| d.radii[1] < d.radii[0] * 0.4), "rectangular thickness applies live");
    use crate::control_offers::EditPlaces;
    assert_eq!(s.live_brush_setting_place("roundness", s.state.brush.preset, true), None, "rectangular brush excludes roundness");
    assert_eq!(s.live_brush_setting_place("thickness", s.state.brush.preset, true), Some(EditPlaces::ASPECT));

    s.select_brush(DefaultBrushPreset::Pencil as u32).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    assert_eq!(s.live_brush_setting_place("hardness", s.state.brush.preset, false), None, "dry media excludes hardness");
    assert_eq!(s.live_brush_setting_place("roundness", s.state.brush.preset, false), Some(EditPlaces::ASPECT));
    assert_eq!(s.live_brush_setting_place("angle", s.state.brush.preset, false), Some(EditPlaces::ANGLE));

    s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
    assert_eq!(s.live_brush_setting_place("roundness", s.state.brush.preset, false), Some(EditPlaces::ASPECT), "Round watercolor admits roundness");
    assert_eq!(s.live_brush_setting_place("watercolor_edge_softness", s.state.brush.preset, false), Some(EditPlaces::HARDNESS), "Round watercolor admits edge softness");
    for id in ["hardness", "thickness", "angle", "scatter_along", "scatter_across", "shift_along", "shift_across"] {
        assert_eq!(s.live_brush_setting_place(id, s.state.brush.preset, false), None, "Round watercolor excludes {id}");
    }
    for id in ["roundness", "watercolor_edge_softness", "angle"] {
        assert_eq!(s.live_brush_setting_place(id, s.state.brush.preset, true), None, "erasing watercolor excludes {id}");
    }
    for preset in [DefaultBrushPreset::FlatWash, DefaultBrushPreset::Filbert] {
        s.select_brush(preset as u32).unwrap();
        assert_eq!(s.live_brush_setting_place("angle", s.state.brush.preset, false), Some(EditPlaces::ANGLE), "{preset:?} admits angle");
        assert_eq!(s.live_brush_setting_place("watercolor_edge_softness", s.state.brush.preset, false), Some(EditPlaces::HARDNESS), "{preset:?} admits edge softness");
        for id in ["roundness", "hardness", "thickness"] {
            assert_eq!(s.live_brush_setting_place(id, s.state.brush.preset, false), None, "{preset:?} excludes {id}");
        }
    }

    s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(layer_core::SecondBrushJoin::Normal as u8) }).unwrap();
    let dual_preset = s.state.brush.preset;
    assert_eq!(s.live_brush_setting_place("roundness", dual_preset, false), Some(EditPlaces::ASPECT), "linked roundness participates");
    assert_eq!(s.live_brush_setting_place("second_roundness", dual_preset, false), None, "secondary write never participates");

    let mut wrapped = session(Platform::Gtk);
    wrapped.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    wrapped.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let w_ref = find_ref(&mut wrapped, ControlSurface::BrushSettings, "hardness");
    let cid_w = UiSession::<Recorder>::test_contact_id(810);
    pen_at(&mut wrapped, 60, PenPhase::Down, [80., 180.]);
    assert!(wrapped.dispatch(ControlInput::down(w_ref, cid_w, wrapped.state.phone.turn_generation, act("hardness", ContactPhase::Down, Some(0.2)))).unwrap().control_admitted);
    let after_cancel = UiAction::Bubble {
        action: BubbleAction::AfterCancel {
            contact: cid_w,
            then: Box::new(BubbleAction::ResetRing { id: 1, position: [0.0, 0.0] }),
        },
    };
    assert_eq!(wrapped.deferred_stroke_tag(&after_cancel, None, control_offers::EditPlaces::NONE), Some((1, 60)), "wrapped non-tool AfterCancel preserves stroke tag");
    wrapped.dispatch(ControlInput::cancel(cid_w)).unwrap();
    pen_at(&mut wrapped, 61, PenPhase::Up, [140., 180.]);
    settle(&mut wrapped);
}

#[test]
fn tip_places_allow_angle_with_size_refuse_second_hardness_and_move_linked_roundness_live() {
    use crate::{BrushSettingsAction, ControlSurface};

    let act = |id: &str, phase: ContactPhase, value: Option<f32>| UiAction::ToolSettingContact { id: id.into(), phase, value, gesture_id: 0 };
    let find_ref = |s: &mut UiSession<Recorder>, surface: ControlSurface, id: &str| {
        s.test_controls().find_action(surface, &act(id, ContactPhase::Down, Some(0.0))).unwrap()
    };

    for (angle_first, angle_lifts_first) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 0.35 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "angle".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        settle(&mut s);
        let controls = s.test_controls();
        let a_ref = controls.find_action(ControlSurface::BrushSettings, &act("angle", ContactPhase::Down, Some(0.0))).unwrap();
        let sz_ref = controls.find_action(ControlSurface::Toolbar, &act("size", ContactPhase::Down, Some(0.0))).unwrap();
        let cid_1 = UiSession::<Recorder>::test_contact_id(901);
        let cid_2 = UiSession::<Recorder>::test_contact_id(902);
        let (cid_a, cid_s) = if angle_first { (cid_1, cid_2) } else { (cid_2, cid_1) };

        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 1, PenPhase::Down, [80., 180.]);
        let (first, second) = if angle_first {
            ((a_ref, cid_a, "angle", 0.9_f32), (sz_ref, cid_s, "size", 56.0_f32))
        } else {
            ((sz_ref, cid_s, "size", 56.0_f32), (a_ref, cid_a, "angle", 0.9_f32))
        };
        assert!(s.dispatch(ControlInput::down(first.0, first.1, s.state.phone.turn_generation, act(first.2, ContactPhase::Down, Some(first.3)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::down(second.0, second.1, s.state.phone.turn_generation, act(second.2, ContactPhase::Down, Some(second.3)))).unwrap().control_admitted);
        pen_at(&mut s, 2, PenPhase::Move, [180., 180.]);
        let (lift1, lift2) = if angle_lifts_first {
            ((cid_a, "angle", 1.1_f32), (cid_s, "size", 64.0_f32))
        } else {
            ((cid_s, "size", 64.0_f32), (cid_a, "angle", 1.1_f32))
        };
        assert!(s.dispatch(ControlInput::up(lift1.0, act(lift1.1, ContactPhase::Up, Some(lift1.2)))).unwrap().control_admitted);
        pen_at(&mut s, 3, PenPhase::Move, [260., 180.]);
        assert!(s.dispatch(ControlInput::up(lift2.0, act(lift2.1, ContactPhase::Up, Some(lift2.2)))).unwrap().control_admitted);
        pen_at(&mut s, 4, PenPhase::Up, [320., 180.]);
        settle(&mut s);

        let dabs = s.renderer_mut().recorded_dabs.clone();
        assert!(dabs.iter().any(|d| d.radii[0].max(d.radii[1]) > 24.0), "size grew during stroke ({angle_first}, {angle_lifts_first})");
        let a0 = dabs.first().unwrap().rotation[1].atan2(dabs.first().unwrap().rotation[0]);
        let a1 = dabs.last().unwrap().rotation[1].atan2(dabs.last().unwrap().rotation[0]);
        assert!((a1 - a0).abs() > 0.3, "angle turned during stroke ({angle_first}, {angle_lifts_first}): {a0} -> {a1}");
        assert!((s.engine.configured_brush().angle_radians - 1.1).abs() < 1e-3);
        assert!((s.engine.configured_brush().diameter - 64.0).abs() < 0.5);
    }

    let mut dup = session(Platform::Gtk);
    dup.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    dup.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let h_ref = find_ref(&mut dup, ControlSurface::BrushSettings, "hardness");
    let cid_h1 = UiSession::<Recorder>::test_contact_id(910);
    let cid_h2 = UiSession::<Recorder>::test_contact_id(911);
    assert!(dup.dispatch(ControlInput::down(h_ref, cid_h1, dup.state.phone.turn_generation, act("hardness", ContactPhase::Down, Some(0.4)))).unwrap().control_admitted);
    assert!(!dup.dispatch(ControlInput::down(h_ref, cid_h2, dup.state.phone.turn_generation, act("hardness", ContactPhase::Down, Some(0.2)))).unwrap().control_admitted, "second Hardness refused");
    dup.dispatch(ControlInput::cancel(cid_h1)).unwrap();

    for cancel in [false, true] {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 32.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(layer_core::SecondBrushJoin::Normal as u8) }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "roundness".into() } }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 0.9 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_roundness".into(), value: 0.8 }).unwrap();
        settle(&mut s);
        let base_p = s.engine.configured_brush().aspect;
        let base_s = s.engine.configured_brush().active_second_brush().unwrap().brush.aspect;
        let r_ref = find_ref(&mut s, ControlSurface::Toolbar, "roundness");
        let cid_r = UiSession::<Recorder>::test_contact_id(920);
        let prop = |d: &layer_render::Dab| d.radii[0].min(d.radii[1]) / d.radii[0].max(d.radii[1]);

        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 10, PenPhase::Down, [80., 180.]);
        assert!(s.dispatch(ControlInput::down(r_ref, cid_r, s.state.phone.turn_generation, act("roundness", ContactPhase::Down, Some(0.3)))).unwrap().control_admitted);
        pen_at(&mut s, 11, PenPhase::Move, [180., 180.]);
        if cancel {
            assert!(s.dispatch(ControlInput::cancel(cid_r)).unwrap().control_admitted);
        } else {
            assert!(s.dispatch(ControlInput::up(cid_r, act("roundness", ContactPhase::Up, Some(0.3)))).unwrap().control_admitted);
        }
        pen_at(&mut s, 12, PenPhase::Move, [260., 180.]);
        pen_at(&mut s, 13, PenPhase::Up, [320., 180.]);
        settle(&mut s);

        let running = s.renderer_mut().recorded_dabs.clone();
        let prim: Vec<_> = running.iter().filter(|d| !d.is_second_tip()).collect();
        let sec: Vec<_> = running.iter().filter(|d| d.is_second_tip()).collect();
        assert!(!prim.is_empty() && !sec.is_empty());
        assert!(prim.iter().any(|d| prop(d) < 0.4), "cancel={cancel}: running main tip moved during linked drag");
        assert!(sec.iter().any(|d| prop(d) < 0.4), "cancel={cancel}: running second tip moved during linked drag");

        if cancel {
            assert!((prop(prim.last().unwrap()) - 0.9).abs() < 0.05, "Cancel rolled running main tip back to 0.9");
            assert!((prop(sec.last().unwrap()) - 0.8).abs() < 0.05, "Cancel rolled running second tip back to 0.8");
            assert!((s.engine.configured_brush().aspect - base_p).abs() < 1e-4, "Cancel restored main roundness");
            assert!((s.engine.configured_brush().active_second_brush().unwrap().brush.aspect - base_s).abs() < 1e-4, "Cancel restored second roundness");
        } else {
            assert!(prop(prim.last().unwrap()) < 0.4, "committed main tip kept moved roundness");
            assert!(prop(sec.last().unwrap()) < 0.4, "committed second tip kept moved roundness");
            s.renderer_mut().recorded_dabs.clear();
            pen_at(&mut s, 20, PenPhase::Down, [80., 260.]);
            pen_at(&mut s, 21, PenPhase::Move, [220., 260.]);
            pen_at(&mut s, 22, PenPhase::Up, [280., 260.]);
            settle(&mut s);
            let next = s.renderer_mut().recorded_dabs.clone();
            assert!(next.iter().filter(|d| !d.is_second_tip()).all(|d| prop(d) < 0.4), "next stroke uses new main roundness");
            assert!(next.iter().filter(|d| d.is_second_tip()).all(|d| prop(d) < 0.4), "next stroke uses new second roundness");
        }
    }

    let mut rst = session(Platform::Gtk);
    rst.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    rst.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    rst.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(layer_core::SecondBrushJoin::Normal as u8) }).unwrap();
    let default_sec = crate::tool_settings::value(rst.engine.configured_brush(), "second_roundness").unwrap();
    rst.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 0.3 }).unwrap();
    rst.dispatch(UiAction::SetToolSetting { id: "second_roundness".into(), value: default_sec }).unwrap();
    settle(&mut rst);
    rst.renderer_mut().recorded_dabs.clear();
    pen_at(&mut rst, 30, PenPhase::Down, [80., 180.]);
    rst.dispatch(UiAction::ResetToolSetting { id: "roundness".into() }).unwrap();
    pen_at(&mut rst, 31, PenPhase::Move, [220., 180.]);
    pen_at(&mut rst, 32, PenPhase::Up, [280., 180.]);
    settle(&mut rst);
    let prop = |d: &layer_render::Dab| d.radii[0].min(d.radii[1]) / d.radii[0].max(d.radii[1]);
    assert!(rst.renderer_mut().recorded_dabs.iter().filter(|d| !d.is_second_tip()).all(|d| (prop(d) - 0.3).abs() < 0.05), "linked single-key reset stays off running main tip");

    let mut prs = session(Platform::Gtk);
    prs.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    prs.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    let default_r = crate::tool_settings::value(prs.engine.configured_brush(), "roundness").unwrap();
    prs.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 0.3 }).unwrap();
    prs.dispatch(UiAction::SetToolSetting { id: "roundness_by_pressure".into(), value: 0.5 }).unwrap();
    prs.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    settle(&mut prs);
    let reset_act = UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "roundness".into() } };
    let reset_ref = prs.test_controls().find_action(ControlSurface::BrushSettings, &reset_act).unwrap();
    prs.renderer_mut().recorded_dabs.clear();
    pen_at(&mut prs, 40, PenPhase::Down, [80., 180.]);
    pen_at(&mut prs, 41, PenPhase::Move, [160., 180.]);
    assert!(prs.dispatch(ControlInput::activate(reset_ref, reset_act)).unwrap().control_admitted);
    pen_at(&mut prs, 42, PenPhase::Move, [260., 180.]);
    pen_at(&mut prs, 43, PenPhase::Up, [320., 180.]);
    settle(&mut prs);
    let pd = prs.renderer_mut().recorded_dabs.clone();
    assert!((prop(pd.first().unwrap()) - 0.3).abs() < 0.05, "opening dab uses 0.3 roundness");
    assert!((prop(pd.last().unwrap()) - default_r).abs() < 0.05, "post-reset dabs use default roundness {default_r}, got {}", prop(pd.last().unwrap()));
}

#[test]
fn live_placement_places_multi_drag_masks_and_linked_toolbar() {
    use crate::control_offers::EditPlaces;
    use crate::{BrushSettingsAction, ControlSurface};

    let act = |id: &str, phase: ContactPhase, value: Option<f32>| UiAction::ToolSettingContact { id: id.into(), phase, value, gesture_id: 0 };
    let find_ref = |s: &mut UiSession<Recorder>, surface: ControlSurface, id: &str| {
        s.test_controls().find_action(surface, &act(id, ContactPhase::Down, Some(0.0))).unwrap()
    };

    let mut places_s = session(Platform::Gtk);
    places_s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    let pb_p = places_s.state.brush.preset;
    assert_eq!(places_s.live_brush_setting_place("scatter_along", pb_p, false), Some(EditPlaces::SCATTER_ALONG));
    assert_eq!(places_s.live_brush_setting_place("scatter_across", pb_p, false), Some(EditPlaces::SCATTER_ACROSS));
    assert_eq!(places_s.live_brush_setting_place("shift_along", pb_p, false), Some(EditPlaces::SHIFT_ALONG));
    assert_eq!(places_s.live_brush_setting_place("shift_across", pb_p, false), Some(EditPlaces::SHIFT_ACROSS));
    assert_eq!(EditPlaces::SCATTER_ALONG.union(EditPlaces::SHIFT_ACROSS).tip_bit(), 0);
    for (preset, name) in [
        (DefaultBrushPreset::GPen, "GPen"),
        (DefaultBrushPreset::Pencil, "Pencil"),
        (DefaultBrushPreset::WatercolorWash, "WatercolorWash"),
    ] {
        places_s.select_brush(preset as u32).unwrap();
        let p = places_s.state.brush.preset;
        for id in ["scatter_along", "scatter_across", "shift_along", "shift_across"] {
            assert_eq!(places_s.live_brush_setting_place(id, p, false), None, "{name} excludes {id}");
        }
    }
    let occ0 = places_s.engine.document().working.occurrence.unwrap();
    layer(&mut places_s, LayerAction::AddMask { id: occurrence_token(occ0), replace: false });
    places_s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
    let wash_p = places_s.state.brush.preset;
    for id in ["scatter_along", "scatter_across", "shift_along", "shift_across"] {
        assert_eq!(places_s.live_brush_setting_place(id, wash_p, false), None, "wash on layer mask excludes {id}");
    }

    for reverse_release in [false, true] {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 0.4 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "angle".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        settle(&mut s);
        let controls = s.test_controls();
        let sc_ref = controls.find_action(ControlSurface::BrushSettings, &act("scatter_across", ContactPhase::Down, Some(0.0))).unwrap();
        let sh_ref = controls.find_action(ControlSurface::BrushSettings, &act("shift_across", ContactPhase::Down, Some(0.0))).unwrap();
        let sz_ref = controls.find_action(ControlSurface::Toolbar, &act("size", ContactPhase::Down, Some(0.0))).unwrap();
        let an_ref = controls.find_action(ControlSurface::BrushSettings, &act("angle", ContactPhase::Down, Some(0.0))).unwrap();
        let (c1, c2, dup_c, c3, c4) = (
            UiSession::<Recorder>::test_contact_id(950),
            UiSession::<Recorder>::test_contact_id(951),
            UiSession::<Recorder>::test_contact_id(952),
            UiSession::<Recorder>::test_contact_id(953),
            UiSession::<Recorder>::test_contact_id(954),
        );

        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 1, PenPhase::Down, [80., 220.]);
        assert!(s.dispatch(ControlInput::down(sc_ref, c1, s.state.phone.turn_generation, act("scatter_across", ContactPhase::Down, Some(0.6)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::down(sh_ref, c2, s.state.phone.turn_generation, act("shift_across", ContactPhase::Down, Some(-0.75)))).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::down(sc_ref, dup_c, s.state.phone.turn_generation, act("scatter_across", ContactPhase::Down, Some(0.2)))).unwrap().control_admitted, "duplicate scatter_across refused");
        assert!(s.dispatch(ControlInput::down(sz_ref, c3, s.state.phone.turn_generation, act("size", ContactPhase::Down, Some(52.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::down(an_ref, c4, s.state.phone.turn_generation, act("angle", ContactPhase::Down, Some(0.9)))).unwrap().control_admitted);
        pen_at(&mut s, 2, PenPhase::Move, [200., 220.]);
        let releases = [
            (c1, "scatter_across", 0.6_f32),
            (c2, "shift_across", -0.75_f32),
            (c3, "size", 52.0_f32),
            (c4, "angle", 0.9_f32),
        ];
        if reverse_release {
            pen_at(&mut s, 3, PenPhase::Up, [260., 220.]);
            settle(&mut s);
            let commits_before = s.engine.metrics().committed_strokes;
            for (cid, id, val) in releases.into_iter().rev() {
                assert!(s.dispatch(ControlInput::up(cid, act(id, ContactPhase::Up, Some(val)))).unwrap().control_admitted);
            }
            settle(&mut s);
            assert_eq!(s.engine.metrics().committed_strokes, commits_before, "releasing controls after pen lift triggers no redraw");
        } else {
            for (cid, id, val) in releases {
                assert!(s.dispatch(ControlInput::up(cid, act(id, ContactPhase::Up, Some(val)))).unwrap().control_admitted);
            }
            pen_at(&mut s, 3, PenPhase::Up, [260., 220.]);
            settle(&mut s);
        }
        let dabs = s.renderer_mut().recorded_dabs.clone();
        assert!(dabs.iter().any(|d| d.radii[0].max(d.radii[1]) > 20.0), "size grew");
        assert!(dabs.iter().any(|d| (d.center.y - 220.0).abs() > 12.0), "placement displaced dabs");
        let a0 = dabs.first().unwrap().rotation[1].atan2(dabs.first().unwrap().rotation[0]);
        let a1 = dabs.last().unwrap().rotation[1].atan2(dabs.last().unwrap().rotation[0]);
        assert!((a1 - a0).abs() > 0.3, "angle turned");
        assert!((s.engine.configured_brush().displayed_scatter(1) - 0.6).abs() < 1e-3);
        assert!((s.engine.configured_brush().path.shift[1] + 0.75).abs() < 1e-3);
    }

    let mut cancel_s = session(Platform::Gtk);
    cancel_s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
    cancel_s.dispatch(UiAction::SetBrushSize { value: 32.0 }).unwrap();
    cancel_s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    cancel_s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    settle(&mut cancel_s);
    let ctrls = cancel_s.test_controls();
    let sc_r = ctrls.find_action(ControlSurface::BrushSettings, &act("scatter_across", ContactPhase::Down, Some(0.0))).unwrap();
    let sh_r = ctrls.find_action(ControlSurface::BrushSettings, &act("shift_across", ContactPhase::Down, Some(0.0))).unwrap();
    let (cc1, cc2) = (UiSession::<Recorder>::test_contact_id(960), UiSession::<Recorder>::test_contact_id(961));
    pen_at(&mut cancel_s, 10, PenPhase::Down, [80., 220.]);
    assert!(cancel_s.dispatch(ControlInput::down(sc_r, cc1, cancel_s.state.phone.turn_generation, act("scatter_across", ContactPhase::Down, Some(0.8)))).unwrap().control_admitted);
    assert!(cancel_s.dispatch(ControlInput::down(sh_r, cc2, cancel_s.state.phone.turn_generation, act("shift_across", ContactPhase::Down, Some(0.5)))).unwrap().control_admitted);
    assert!(cancel_s.dispatch(ControlInput::cancel(cc1)).unwrap().control_admitted);
    pen_at(&mut cancel_s, 11, PenPhase::Move, [180., 220.]);
    assert!(cancel_s.dispatch(ControlInput::up(cc2, act("shift_across", ContactPhase::Up, Some(0.5)))).unwrap().control_admitted);
    cancel_s.dispatch(UiAction::ResetToolSetting { id: "shift_across".into() }).unwrap();
    pen_at(&mut cancel_s, 12, PenPhase::Move, [260., 220.]);
    pen_at(&mut cancel_s, 13, PenPhase::Up, [300., 220.]);
    settle(&mut cancel_s);
    assert_eq!(cancel_s.engine.configured_brush().displayed_scatter(1), 0.0);
    assert_eq!(cancel_s.engine.configured_brush().path.shift[1], 0.0);
    let cc3 = UiSession::<Recorder>::test_contact_id(962);
    assert!(cancel_s.dispatch(ControlInput::down(sh_r, cc3, cancel_s.state.phone.turn_generation, act("shift_across", ContactPhase::Down, Some(-0.4)))).unwrap().control_admitted);
    assert!(cancel_s.dispatch(ControlInput::up(cc3, act("shift_across", ContactPhase::Up, Some(-0.4)))).unwrap().control_admitted);
    assert!((cancel_s.engine.configured_brush().path.shift[1] + 0.4).abs() < 1e-3);

    for cancel in [false, true] {
        let mut linked = session(Platform::Gtk);
        linked.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
        linked.dispatch(UiAction::SetBrushSize { value: 32.0 }).unwrap();
        linked.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        linked.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(layer_core::SecondBrushJoin::Normal as u8) }).unwrap();
        linked.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        linked.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "scatter_across".into() } }).unwrap();
        linked.dispatch(UiAction::SetToolSetting { id: "scatter_across".into(), value: 0.0 }).unwrap();
        linked.dispatch(UiAction::SetToolSetting { id: "second_scatter_across".into(), value: 0.0 }).unwrap();
        settle(&mut linked);
        assert_eq!(linked.live_brush_setting_place("scatter_across", linked.state.brush.preset, false), Some(EditPlaces::SCATTER_ACROSS));
        let tb_ref = find_ref(&mut linked, ControlSurface::Toolbar, "scatter_across");
        let cid = UiSession::<Recorder>::test_contact_id(970);
        linked.renderer_mut().recorded_dabs.clear();
        pen_at(&mut linked, 20, PenPhase::Down, [80., 220.]);
        assert!(linked.dispatch(ControlInput::down(tb_ref, cid, linked.state.phone.turn_generation, act("scatter_across", ContactPhase::Down, Some(1.2)))).unwrap().control_admitted);
        pen_at(&mut linked, 21, PenPhase::Move, [200., 220.]);
        if cancel {
            assert!(linked.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted);
        } else {
            assert!(linked.dispatch(ControlInput::up(cid, act("scatter_across", ContactPhase::Up, Some(1.2)))).unwrap().control_admitted);
        }
        pen_at(&mut linked, 22, PenPhase::Move, [260., 220.]);
        pen_at(&mut linked, 23, PenPhase::Up, [320., 220.]);
        settle(&mut linked);
        let run_dabs = linked.renderer_mut().recorded_dabs.clone();
        let prim: Vec<_> = run_dabs.iter().filter(|d| !d.is_second_tip()).collect();
        let sec: Vec<_> = run_dabs.iter().filter(|d| d.is_second_tip()).collect();
        assert!(prim.iter().any(|d| (d.center.y - 220.0).abs() > 8.0), "cancel={cancel}: linked toolbar scatter moves main tip");
        assert!(sec.iter().any(|d| (d.center.y - 220.0).abs() > 8.0), "cancel={cancel}: linked toolbar scatter moves second tip");
        if cancel {
            assert!((prim.last().unwrap().center.y - 220.0).abs() < 1e-2, "Cancel restores straight main line");
            assert!((sec.last().unwrap().center.y - 220.0).abs() < 1e-2, "Cancel restores straight second line");
            assert_eq!(linked.engine.configured_brush().displayed_scatter(1), 0.0);
            assert_eq!(linked.engine.configured_brush().active_second_brush().unwrap().brush.displayed_scatter(1), 0.0);
        } else {
            assert!(linked.engine.configured_brush().displayed_scatter(1) > 1.0);
            assert!(linked.engine.configured_brush().active_second_brush().unwrap().brush.displayed_scatter(1) > 1.0);
        }
    }

    for vector_mask in [false, true] {
        let mut ms = session(Platform::Gtk);
        if vector_mask {
            ms.layer_action(LayerAction::NewVector).unwrap();
        }
        let occ = ms.engine.document().working.occurrence.unwrap();
        layer(&mut ms, LayerAction::AddMask { id: occurrence_token(occ), replace: false });
        ms.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
        ms.dispatch(UiAction::SetBrushSize { value: 40.0 }).unwrap();
        settle(&mut ms);
        ms.renderer_mut().recorded_dabs.clear();
        pen_at(&mut ms, 30, PenPhase::Down, [80., 220.]);
        ms.dispatch(UiAction::SetToolSetting { id: "shift_across".into(), value: 0.75 }).unwrap();
        pen_at(&mut ms, 31, PenPhase::Move, [200., 220.]);
        pen_at(&mut ms, 32, PenPhase::Up, [260., 220.]);
        settle(&mut ms);
        let md = ms.renderer_mut().recorded_dabs.clone();
        assert!(md.iter().any(|d| d.center.y > 240.0), "vector_mask={vector_mask}: layer mask applies live shift");
    }
}

#[test]
fn linked_tip_live_controls_verify_matrix() {
    use crate::{BrushSettingsAction, ControlSurface};

    let act = |id: &str, phase: ContactPhase, value: Option<f32>| UiAction::ToolSettingContact { id: id.into(), phase, value, gesture_id: 0 };
    let find_ref = |s: &mut UiSession<Recorder>, surface: ControlSurface, id: &str| {
        s.test_controls().find_action(surface, &act(id, ContactPhase::Down, Some(0.0))).unwrap()
    };
    let dual_session = |pin: &[&str]| {
        let mut s = session(Platform::Gtk);
        s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 32.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_mode".into(), value: f32::from(layer_core::SecondBrushJoin::Normal as u8) }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        for &id in pin {
            s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: id.into() } }).unwrap();
        }
        settle(&mut s);
        s
    };
    let angle_of = |d: &layer_render::Dab| d.rotation[1].atan2(d.rotation[0]);
    let ang_diff = |a: f32, b: f32| (a - b).sin().atan2((a - b).cos()).abs();
    let prop = |d: &layer_render::Dab| d.radii[0].min(d.radii[1]) / d.radii[0].max(d.radii[1]);

    {
        let mut s = dual_session(&["roundness"]);
        s.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 0.8 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "squash_direction".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_roundness".into(), value: 0.6 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_squash_direction".into(), value: 1.0 }).unwrap();
        settle(&mut s);
        let r_tb = find_ref(&mut s, ControlSurface::Toolbar, "roundness");
        let r_bs = find_ref(&mut s, ControlSurface::BrushSettings, "roundness");
        let cid1 = UiSession::<Recorder>::test_contact_id(1101);
        let cid2 = UiSession::<Recorder>::test_contact_id(1102);

        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 1, PenPhase::Down, [60., 180.]);
        assert!(s.dispatch(ControlInput::down(r_tb, cid1, s.state.phone.turn_generation, act("roundness", ContactPhase::Down, Some(0.4)))).unwrap().control_admitted);
        assert!(!s.dispatch(ControlInput::down(r_bs, cid2, s.state.phone.turn_generation, act("roundness", ContactPhase::Down, Some(0.9)))).unwrap().control_admitted, "same-field BrushSettings roundness refused while Toolbar roundness held");
        pen_at(&mut s, 2, PenPhase::Move, [180., 180.]);
        assert!(s.dispatch(ControlInput::up(cid1, act("roundness", ContactPhase::Up, Some(0.4)))).unwrap().control_admitted);
        pen_at(&mut s, 3, PenPhase::Up, [260., 180.]);
        settle(&mut s);

        let dabs = s.renderer_mut().recorded_dabs.clone();
        let prim: Vec<_> = dabs.iter().filter(|d| !d.is_second_tip()).collect();
        let sec: Vec<_> = dabs.iter().filter(|d| d.is_second_tip()).collect();
        assert!(prim.last().unwrap().radii[0] > prim.last().unwrap().radii[1] && (prop(prim.last().unwrap()) - 0.4).abs() < 0.05, "main keeps wide squash axis at 0.4");
        assert!(sec.last().unwrap().radii[1] > sec.last().unwrap().radii[0] && (prop(sec.last().unwrap()) - 0.3).abs() < 0.05, "child keeps opposite tall squash axis scaled to 0.3");

        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 4, PenPhase::Down, [60., 260.]);
        pen_at(&mut s, 5, PenPhase::Move, [180., 260.]);
        pen_at(&mut s, 6, PenPhase::Up, [260., 260.]);
        settle(&mut s);
        let next = s.renderer_mut().recorded_dabs.clone();
        assert!(next.iter().filter(|d| !d.is_second_tip()).all(|d| d.radii[0] > d.radii[1] && (prop(d) - 0.4).abs() < 0.05));
        assert!(next.iter().filter(|d| d.is_second_tip()).all(|d| d.radii[1] > d.radii[0] && (prop(d) - 0.3).abs() < 0.05));
    }

    {
        let mut s = dual_session(&["angle"]);
        s.dispatch(UiAction::SetToolSetting { id: "roundness".into(), value: 0.35 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_roundness".into(), value: 0.35 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "angle".into(), value: 2.8 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_angle".into(), value: -2.9 }).unwrap();
        settle(&mut s);
        let a_ref = find_ref(&mut s, ControlSurface::Toolbar, "angle");
        let cid = UiSession::<Recorder>::test_contact_id(1110);

        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 10, PenPhase::Down, [60., 180.]);
        assert!(s.dispatch(ControlInput::down(a_ref, cid, s.state.phone.turn_generation, act("angle", ContactPhase::Down, Some(-2.6)))).unwrap().control_admitted);
        pen_at(&mut s, 11, PenPhase::Move, [180., 180.]);
        assert!(s.dispatch(ControlInput::up(cid, act("angle", ContactPhase::Up, Some(-2.6)))).unwrap().control_admitted);
        pen_at(&mut s, 12, PenPhase::Up, [260., 180.]);
        settle(&mut s);

        let dabs = s.renderer_mut().recorded_dabs.clone();
        let prim: Vec<_> = dabs.iter().filter(|d| !d.is_second_tip()).collect();
        let sec: Vec<_> = dabs.iter().filter(|d| d.is_second_tip()).collect();
        let want_child = (-2.9_f32 + (-2.6_f32 - 2.8_f32) + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        assert!(ang_diff(angle_of(prim.last().unwrap()), -2.6) < 0.08, "main wrapped across ±π");
        assert!(ang_diff(angle_of(sec.last().unwrap()), want_child) < 0.08, "child wrapped across ±π to {want_child}, got {}", angle_of(sec.last().unwrap()));
    }

    {
        let mut s = dual_session(&["hardness"]);
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.35 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_hardness".into(), value: 0.85 }).unwrap();
        settle(&mut s);
        let h_tb = find_ref(&mut s, ControlSurface::Toolbar, "hardness");
        let h_bs = find_ref(&mut s, ControlSurface::BrushSettings, "hardness");
        let cid_l = UiSession::<Recorder>::test_contact_id(1120);
        let cid_m = UiSession::<Recorder>::test_contact_id(1121);

        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 20, PenPhase::Down, [40., 180.]);
        assert!(s.dispatch(ControlInput::down(h_tb, cid_l, s.state.phone.turn_generation, act("hardness", ContactPhase::Down, Some(0.65)))).unwrap().control_admitted);
        pen_at(&mut s, 21, PenPhase::Move, [100., 180.]);
        assert!(s.dispatch(ControlInput::moved(cid_l, act("hardness", ContactPhase::Move, Some(0.85)))).unwrap().control_admitted);
        pen_at(&mut s, 22, PenPhase::Move, [160., 180.]);
        pen_at(&mut s, 23, PenPhase::Move, [200., 180.]);
        assert!(s.dispatch(ControlInput::moved(cid_l, act("hardness", ContactPhase::Move, Some(0.35)))).unwrap().control_admitted);
        pen_at(&mut s, 24, PenPhase::Move, [250., 180.]);
        pen_at(&mut s, 25, PenPhase::Move, [290., 180.]);
        assert!(s.dispatch(ControlInput::up(cid_l, act("hardness", ContactPhase::Up, Some(0.55)))).unwrap().control_admitted);
        pen_at(&mut s, 26, PenPhase::Move, [340., 180.]);
        pen_at(&mut s, 27, PenPhase::Move, [380., 180.]);
        assert!(s.dispatch(ControlInput::down(h_bs, cid_m, s.state.phone.turn_generation, act("hardness", ContactPhase::Down, Some(0.15)))).unwrap().control_admitted);
        pen_at(&mut s, 28, PenPhase::Move, [430., 180.]);
        assert!(s.dispatch(ControlInput::up(cid_m, act("hardness", ContactPhase::Up, Some(0.15)))).unwrap().control_admitted);
        pen_at(&mut s, 29, PenPhase::Up, [470., 180.]);
        settle(&mut s);

        let dabs = s.renderer_mut().recorded_dabs.clone();
        let prim: Vec<_> = dabs.iter().filter(|d| !d.is_second_tip()).collect();
        let sec: Vec<_> = dabs.iter().filter(|d| d.is_second_tip()).collect();
        assert!(sec.iter().any(|d| (d.hardness - 1.0).abs() < 1e-3), "child clamped at 1.0 during linked drag");
        assert!(sec.iter().skip(1).any(|d| (d.hardness - 0.85).abs() < 1e-3) && prim.iter().any(|d| (d.hardness - 0.85).abs() < 1e-3), "explicit return restored opening child hardness");
        assert!((prim.last().unwrap().hardness - 0.15).abs() < 1e-3, "main-only BrushSettings move changed main hardness");
        assert!((sec.last().unwrap().hardness - 1.0).abs() < 1e-3, "main-only move kept child's moved hardness 1.0");
        let child_only_patch = deferred_edits::InkPatch { linked: layer_core::StrokeInkTip::with_hardness(0.42), ..Default::default() };
        assert!(!child_only_patch.is_empty(), "child-only tip delta counts as non-empty");
    }

    {
        let mut s = dual_session(&["scatter_along", "scatter_across"]);
        s.dispatch(UiAction::SetToolSetting { id: "scatter_along".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_scatter_along".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "scatter_across".into(), value: 0.0 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_scatter_across".into(), value: 0.0 }).unwrap();
        settle(&mut s);
        let sa_ref = find_ref(&mut s, ControlSurface::Toolbar, "scatter_along");
        let sc_ref = find_ref(&mut s, ControlSurface::Toolbar, "scatter_across");
        let sz_ref = find_ref(&mut s, ControlSurface::Toolbar, "size");
        let (c1, c2, c3) = (
            UiSession::<Recorder>::test_contact_id(1130),
            UiSession::<Recorder>::test_contact_id(1131),
            UiSession::<Recorder>::test_contact_id(1132),
        );
        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 30, PenPhase::Down, [60., 220.]);
        assert!(s.dispatch(ControlInput::down(sa_ref, c1, s.state.phone.turn_generation, act("scatter_along", ContactPhase::Down, Some(1.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::down(sc_ref, c2, s.state.phone.turn_generation, act("scatter_across", ContactPhase::Down, Some(1.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::down(sz_ref, c3, s.state.phone.turn_generation, act("size", ContactPhase::Down, Some(64.0)))).unwrap().control_admitted);
        pen_at(&mut s, 31, PenPhase::Move, [220., 220.]);
        assert!(s.dispatch(ControlInput::up(c1, act("scatter_along", ContactPhase::Up, Some(1.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(c2, act("scatter_across", ContactPhase::Up, Some(1.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::up(c3, act("size", ContactPhase::Up, Some(64.0)))).unwrap().control_admitted);
        pen_at(&mut s, 32, PenPhase::Up, [300., 220.]);
        settle(&mut s);

        let dabs = s.renderer_mut().recorded_dabs.clone();
        let prim: Vec<_> = dabs.iter().filter(|d| !d.is_second_tip()).collect();
        let sec: Vec<_> = dabs.iter().filter(|d| d.is_second_tip()).collect();
        assert!(prim.iter().any(|d| d.radii[0] > 28.0) && prim.iter().any(|d| (d.center.y - 220.0).abs() > 10.0));
        assert!(sec.iter().any(|d| (d.center.y - 220.0).abs() > 10.0));
        assert!((s.engine.configured_brush().displayed_scatter(0) - 1.0).abs() < 1e-3);
        assert!((s.engine.configured_brush().active_second_brush().unwrap().brush.displayed_scatter(0) - 1.0).abs() < 1e-3);
        assert!((s.engine.configured_brush().displayed_scatter(1) - 1.0).abs() < 1e-3);
        assert!((s.engine.configured_brush().active_second_brush().unwrap().brush.displayed_scatter(1) - 1.0).abs() < 1e-3);
    }

    for pen_lifts_first in [false, true] {
        let mut s = dual_session(&["hardness"]);
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.9 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_hardness".into(), value: 0.7 }).unwrap();
        settle(&mut s);
        let h_ref = find_ref(&mut s, ControlSurface::Toolbar, "hardness");
        let cid = UiSession::<Recorder>::test_contact_id(1140);
        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 40, PenPhase::Down, [60., 180.]);
        assert!(s.dispatch(ControlInput::down(h_ref, cid, s.state.phone.turn_generation, act("hardness", ContactPhase::Down, Some(0.5)))).unwrap().control_admitted);
        pen_at(&mut s, 41, PenPhase::Move, [180., 180.]);
        if pen_lifts_first {
            pen_at(&mut s, 42, PenPhase::Up, [260., 180.]);
            assert!(s.dispatch(ControlInput::up(cid, act("hardness", ContactPhase::Up, Some(0.4)))).unwrap().control_admitted);
        } else {
            assert!(s.dispatch(ControlInput::up(cid, act("hardness", ContactPhase::Up, Some(0.4)))).unwrap().control_admitted);
            pen_at(&mut s, 42, PenPhase::Move, [240., 180.]);
            pen_at(&mut s, 43, PenPhase::Up, [280., 180.]);
        }
        settle(&mut s);
        let first_sec: Vec<_> = s.renderer_mut().recorded_dabs.iter().filter(|d| d.is_second_tip()).copied().collect();
        assert!(first_sec.iter().any(|d| d.hardness < 0.35), "pen_lifts_first={pen_lifts_first}: child hardness moved live");
        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 50, PenPhase::Down, [60., 260.]);
        pen_at(&mut s, 51, PenPhase::Move, [180., 260.]);
        pen_at(&mut s, 52, PenPhase::Up, [240., 260.]);
        settle(&mut s);
        assert!(s.renderer_mut().recorded_dabs.iter().filter(|d| !d.is_second_tip()).all(|d| (d.hardness - 0.4).abs() < 1e-3));
        assert!(s.renderer_mut().recorded_dabs.iter().filter(|d| d.is_second_tip()).all(|d| (d.hardness - 0.2).abs() < 1e-3));
    }

    {
        let mut s = dual_session(&["hardness"]);
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.9 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_hardness".into(), value: 0.7 }).unwrap();
        settle(&mut s);
        s.renderer_mut().recorded_dabs.clear();
        pen_at(&mut s, 55, PenPhase::Down, [60., 180.]);
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.4 }).unwrap();
        pen_at(&mut s, 56, PenPhase::Move, [180., 180.]);
        pen_at(&mut s, 57, PenPhase::Up, [260., 180.]);
        settle(&mut s);
        assert!(s.renderer_mut().recorded_dabs.iter().filter(|d| !d.is_second_tip()).any(|d| (d.hardness - 0.4).abs() < 1e-3), "direct linked write moves main tip");
        assert!(s.renderer_mut().recorded_dabs.iter().filter(|d| d.is_second_tip()).any(|d| (d.hardness - 0.2).abs() < 1e-3), "direct linked write moves child tip");
    }

    {
        let mut s = dual_session(&["hardness"]);
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.9 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_hardness".into(), value: 0.8 }).unwrap();
        settle(&mut s);
        let h_ref = find_ref(&mut s, ControlSurface::Toolbar, "hardness");
        let cid = UiSession::<Recorder>::test_contact_id(1150);
        s.renderer_mut().recorded_dabs.clear();
        s.renderer_mut().painting_unready = true;
        pen_at(&mut s, 60, PenPhase::Down, [60., 180.]);
        assert!(s.holding_input());
        assert!(s.dispatch(ControlInput::down(h_ref, cid, s.state.phone.turn_generation, act("hardness", ContactPhase::Down, Some(0.4)))).unwrap().control_admitted);
        pen_at(&mut s, 61, PenPhase::Move, [180., 180.]);
        assert!(s.dispatch(ControlInput::up(cid, act("hardness", ContactPhase::Up, Some(0.4)))).unwrap().control_admitted);
        pen_at(&mut s, 62, PenPhase::Up, [260., 180.]);
        s.renderer_mut().painting_unready = false;
        settle(&mut s);
        let dabs = s.renderer_mut().recorded_dabs.clone();
        assert!(dabs.iter().filter(|d| !d.is_second_tip()).any(|d| (d.hardness - 0.4).abs() < 1e-3), "queued Down applies main hardness");
        assert!(dabs.iter().filter(|d| d.is_second_tip()).any(|d| (d.hardness - 0.3).abs() < 1e-3), "queued Down applies child hardness");
    }

    {
        let mut s = dual_session(&["hardness"]);
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.9 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_hardness".into(), value: 0.8 }).unwrap();
        settle(&mut s);
        let vec_meta = deferred_edits::StrokeInkMeta { vector: Some(deferred_edits::VectorInk::Line), ..Default::default() };
        let paired = deferred_edits::InkPatch {
            diameter: Some(40.0),
            tip: layer_core::StrokeInkTip::with_hardness(0.3),
            linked: layer_core::StrokeInkTip::with_hardness(0.2),
            ..Default::default()
        };
        let filtered_vec = vec_meta.filter_patch(paired);
        assert!(filtered_vec.tip.is_empty() && filtered_vec.linked.is_empty() && filtered_vec.diameter == Some(40.0), "vector line clears both tips");
        let erase_meta = deferred_edits::StrokeInkMeta { vector: Some(deferred_edits::VectorInk::RadiusErase), ..Default::default() };
        let filtered_erase = erase_meta.filter_patch(paired);
        assert!(filtered_erase.tip.is_empty() && filtered_erase.linked.is_empty() && filtered_erase.diameter == Some(40.0));
        let cov_meta = deferred_edits::StrokeInkMeta { coverage: true, ..Default::default() };
        let filtered_cov = cov_meta.filter_patch(paired);
        assert!(!filtered_cov.tip.is_empty() && filtered_cov.linked.is_empty(), "layer mask keeps main tip and drops linked");
        let qm_meta = deferred_edits::StrokeInkMeta::for_mask();
        let filtered_qm = qm_meta.filter_patch(paired);
        assert!(!filtered_qm.tip.is_empty() && filtered_qm.linked.is_empty(), "quick mask keeps main tip and drops linked");

        let h_ref = find_ref(&mut s, ControlSurface::Toolbar, "hardness");
        let sz_ref = find_ref(&mut s, ControlSurface::Toolbar, "size");
        let cid_h = UiSession::<Recorder>::test_contact_id(1160);
        let cid_sz = UiSession::<Recorder>::test_contact_id(1161);
        assert!(s.dispatch(ControlInput::down(h_ref, cid_h, s.state.phone.turn_generation, act("hardness", ContactPhase::Down, None))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::down(sz_ref, cid_sz, s.state.phone.turn_generation, act("size", ContactPhase::Down, None))).unwrap().control_admitted);
        let mut down_ev = event(&s, 70, PenPhase::Down, 1.0);
        down_ev.surface_position = on_surface(&s, layer_core::Point { x: 80.0, y: 180.0 });
        s.renderer_mut().painting_unready = true;
        s.pen(down_ev);
        assert!(s.dispatch(ControlInput::moved(cid_h, act("hardness", ContactPhase::Move, Some(0.4)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(cid_sz, act("size", ContactPhase::Move, Some(48.0)))).unwrap().control_admitted);
        let before_retarget = s.contact_samples.iter().find_map(|(_, _, p)| *p).unwrap();
        assert!(!before_retarget.pending.tip.is_empty() && !before_retarget.pending.linked.is_empty() && before_retarget.pending.diameter == Some(48.0), "queued press holds paired tips and size before retarget");
        let base_ink = layer_core::StrokeInk::from_brush(s.engine.configured_brush());
        s.confirm_raster_paint(&down_ev, None);
        s.finish_confirmed_stroke(Some((s.state.brush.preset, false)), vec_meta, base_ink, false);
        let after_retarget = s.contact_samples.iter().find_map(|(_, _, p)| *p).unwrap();
        assert!(after_retarget.pending.tip.is_empty() && after_retarget.pending.linked.is_empty() && after_retarget.pending.diameter == Some(48.0), "retarget to vector line empties both tips and keeps size");
        assert!(after_retarget.physical.tip.is_empty() && after_retarget.physical.linked.is_empty());
        assert!(after_retarget.observed.unwrap().tip.is_empty() && after_retarget.observed.unwrap().linked.is_empty());
        let composed_vec = s.effective_stroke_ink(down_ev.device_id, Some(paired)).unwrap();
        assert!(composed_vec.tip.is_empty() && composed_vec.linked.is_empty() && (composed_vec.diameter - 40.0).abs() < 1e-4, "vector effective_stroke_ink clears both tips");
        s.dispatch(ControlInput::cancel(cid_h)).unwrap();
        s.dispatch(ControlInput::cancel(cid_sz)).unwrap();
        s.renderer_mut().painting_unready = false;
        settle(&mut s);
    }

    {
        let mut s = dual_session(&["hardness"]);
        s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.9 }).unwrap();
        s.dispatch(UiAction::SetToolSetting { id: "second_hardness".into(), value: 0.8 }).unwrap();
        let occ = s.engine.document().working.occurrence.unwrap();
        layer(&mut s, LayerAction::AddMask { id: occurrence_token(occ), replace: false });
        settle(&mut s);
        let h_ref = find_ref(&mut s, ControlSurface::Toolbar, "hardness");
        let cid = UiSession::<Recorder>::test_contact_id(1170);
        pen_at(&mut s, 80, PenPhase::Down, [80., 180.]);
        assert!(s.dispatch(ControlInput::down(h_ref, cid, s.state.phone.turn_generation, act("hardness", ContactPhase::Down, Some(0.3)))).unwrap().control_admitted);
        let mask_press = s.contact_samples.iter().find_map(|(_, _, p)| *p).unwrap();
        assert!(!mask_press.pending.tip.is_empty() && mask_press.pending.linked.is_empty(), "layer mask drops linked side while keeping main tip");
        assert!(s.dispatch(ControlInput::up(cid, act("hardness", ContactPhase::Up, Some(0.3)))).unwrap().control_admitted);
        pen_at(&mut s, 81, PenPhase::Up, [180., 180.]);
        settle(&mut s);
    }
}
