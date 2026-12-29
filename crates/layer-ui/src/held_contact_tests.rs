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

    let mut s = session(Platform::Android);
    s.files.unpublished = true;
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
    let project = s
        .capture_project_save(
            ids[0],
            DocumentLocation { uri: "file:///after-a.capy".into(), name: "after-a.capy".into() },
        )
        .unwrap();
    let saved_root = project.artwork.paint.get(paint).unwrap().raster.identity();
    assert_eq!(saved_root, after_a_root, "saved project must hold stroke A and not stroke B");
    assert_eq!(project.checkpoint.edit_checkpoint, s.engine.checkpoint());
    let dabs_before_b = s.renderer_mut().recorded_dabs.len();

    s.complete_document_request(ids[0], Ok(true)).unwrap();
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
        if hold_in_deferred {
            s.renderer_mut().painting_unready = true;
        }
        s.pen(event(&s, 3, PenPhase::Down, 0.5));
        s.pen(event(&s, 4, PenPhase::Move, 0.5));
        s.pen(event(&s, 5, PenPhase::Up, 0.5));
        if hold_in_deferred {
            assert!(s.holding_input(), "Paint selection stroke must be held in deferred_edits");
        } else {
            assert!(s.painted_selections.busy(), "Paint selection stroke must be active in painted_selections");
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

        s.renderer_mut().painting_unready = false;
        s.renderer_mut().hold_captures = false;
        let mut now = 40_000_000u64;
        for _ in 0..20 {
            s.frame(now, now).unwrap();
            now += 16_000_000;
            if let Some(id) = s.engine.backend().selection_updates.last().filter(|u| u.finish).map(|u| u.id)
                && s.engine.backend().selection_reply.is_none()
            {
                s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult {
                    changed: true,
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
