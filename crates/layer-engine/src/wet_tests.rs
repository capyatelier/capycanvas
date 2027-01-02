fn watercolor_engine(name: &str) -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>, SourceTarget) {
    let (input, mut engine) = engine(name, 64, 64);
    engine.set_brush(default_brush(DefaultBrushPreset::WatercolorWash)).unwrap();
    engine.render_frame().unwrap();
    let target = engine.document().working.target.unwrap();
    (input, engine, target)
}

fn wet_stroke(input: &mut InputProducer<PenEvent>, engine: &mut CanvasEngine<RecordingRenderer>, first: u64) {
    for (sequence, phase, x) in [(first, PenPhase::Down, 8.), (first + 1, PenPhase::Move, 20.), (first + 2, PenPhase::Up, 30.)] {
        input.push(event(sequence, phase, x)).unwrap();
        engine.render_frame().unwrap();
    }
    engine.render_frame().unwrap();
}

fn finish(engine: &mut CanvasEngine<RecordingRenderer>, capture: WetCapture) -> Option<Result<(), WetCaptureError>> {
    engine.take_wet_capture(capture).map(|result| result.map(drop))
}

fn root(engine: &CanvasEngine<RecordingRenderer>, target: SourceTarget) -> u64 {
    engine.document().target_raster(target).unwrap().identity()
}

fn navigate(engine: &mut CanvasEngine<RecordingRenderer>, redo: bool) -> bool {
    for _ in 0..6 {
        match if redo { engine.redo() } else { engine.undo() } {
            Err(DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit")) => engine.render_frame().unwrap(),
            result => return result.unwrap(),
        }
    }
    panic!("navigation never ran")
}

#[test]
fn a_quiet_wash_is_ended_once_without_a_history_step() {
    let (mut input, mut engine, target) = watercolor_engine("Quiet refresh");
    let empty = root(&engine, target);
    wet_stroke(&mut input, &mut engine, 1);
    assert!(engine.is_wet(), "a sent Watercolor stroke keeps the layer wet");
    let (stroke, checkpoint) = (root(&engine, target), engine.checkpoint());
    engine.backend_mut().wet.quiet.extend([(target, 4), (target, 4)]);
    engine.render_frame().unwrap();
    let refreshed = root(&engine, target);
    assert_ne!(refreshed, stroke, "Quiet captures the wash as the layer's root");
    assert_eq!(engine.backend().ended, [(target, refreshed)], "the quiet capture ends the wash");
    assert_eq!(engine.checkpoint(), checkpoint, "a refresh keeps the checkpoint");
    for _ in 0..2 {
        engine.backend_mut().wet.quiet.push((target, 4));
        engine.render_frame().unwrap();
    }
    assert!(!engine.wet_refresh_pending() && !engine.is_wet());
    assert_eq!((root(&engine, target), engine.backend().ended.len()), (refreshed, 1), "one frozen episode is ended once");
    assert!(engine.undo().unwrap());
    assert_eq!(root(&engine, target), empty);
    assert!(!engine.can_undo(), "the refresh added no Undo step");
    assert!(engine.redo().unwrap());
    assert_eq!(root(&engine, target), refreshed, "Redo returns to the refreshed wash");
}

#[test]
fn quiet_waits_for_the_contact_on_its_layer_and_a_thawed_wash_keeps_flowing() {
    let (mut input, mut engine, target) = watercolor_engine("Quiet at Up");
    wet_stroke(&mut input, &mut engine, 1);
    input.push(event(4, PenPhase::Down, 8.)).unwrap();
    engine.render_frame().unwrap();
    let stroke = root(&engine, target);
    engine.backend_mut().wet.quiet.push((target, 1));
    engine.render_frame().unwrap();
    assert!(root(&engine, target) == stroke && engine.backend().ended.is_empty(), "quiet waits while a contact paints the layer");
    for (sequence, phase, x) in [(5, PenPhase::Move, 40.), (6, PenPhase::Up, 50.)] {
        input.push(event(sequence, phase, x)).unwrap();
        engine.render_frame().unwrap();
    }
    for _ in 0..2 { engine.render_frame().unwrap(); }
    assert!(engine.backend().ended.is_empty() && engine.is_wet(), "dabs after the quiet thawed the wash, so Up drops the old quiet");
    engine.backend_mut().wet.quiet.push((target, 2));
    engine.render_frame().unwrap();
    assert_eq!(engine.backend().ended, [(target, root(&engine, target))], "the next frozen episode ends at its own quiet");
}

#[test]
fn only_cancel_restores_a_submitted_watercolor_stroke_root() {
    for watercolor in [true, false] {
        let (mut input, mut engine) = engine("Watercolor cancel", 64, 64);
        if watercolor { engine.set_brush(default_brush(DefaultBrushPreset::WatercolorWash)).unwrap(); }
        engine.render_frame().unwrap();
        let target = engine.document().working.target.unwrap();
        let before = root(&engine, target);
        for (sequence, phase, x) in [(1, PenPhase::Down, 8.), (10, PenPhase::Move, 20.), (20, PenPhase::Move, 30.)] {
            input.push(event(sequence, phase, x)).unwrap();
            engine.render_frame().unwrap();
        }
        assert!(engine.backend().persistent_dabs > 0, "watercolor {watercolor}");
        engine.rebuild_all = true;
        input.push(event(30, PenPhase::Move, 40.)).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.backend().saw_reset && engine.backend().restored_rasters.is_empty(), "a display rebuild keeps the live wash");
        input.push(event(40, PenPhase::Cancel, 40.)).unwrap();
        engine.render_frame().unwrap();
        let restored = engine.backend().restored_rasters.clone();
        if watercolor {
            assert_eq!(restored, [(target, before)], "Cancel drops the wash through one explicit restore");
        } else {
            assert!(restored.is_empty(), "a Dry stroke cancels through a display reset");
        }
    }
}

#[test]
fn a_capture_waits_for_the_wet_contact_and_completes_once() {
    let (mut input, mut engine, target) = watercolor_engine("Wet capture");
    wet_stroke(&mut input, &mut engine, 1);
    for (sequence, phase, x) in [(4, PenPhase::Down, 8.), (5, PenPhase::Move, 20.)] {
        input.push(event(sequence, phase, x)).unwrap();
        engine.render_frame().unwrap();
    }
    let capture = engine.request_wet_capture(None, None).unwrap().unwrap();
    engine.render_frame().unwrap();
    assert_eq!(engine.wet_capture(capture), None, "the capture waits for the accepted contact on the wet layer");
    input.push(event(6, PenPhase::Up, 30.)).unwrap();
    engine.render_frame().unwrap();
    let stroke = root(&engine, target);
    engine.render_frame().unwrap();
    assert_ne!(root(&engine, target), stroke, "the capture refreshes after the contact's capture");
    engine.render_frame().unwrap();
    assert_eq!(finish(&mut engine, capture), Some(Ok(())));
    assert_eq!(finish(&mut engine, capture), None, "each capture completes once");
    assert!(engine.backend().ended.is_empty() && engine.is_wet(), "a Save capture keeps a flowing wash");

    engine.backend_mut().hold_captures = true;
    let before = root(&engine, target);
    let failed = engine.request_wet_capture(None, None).unwrap().unwrap();
    engine.render_frame().unwrap();
    engine.document().target_raster(target).unwrap().publish(Err("refused".into())).unwrap();
    engine.render_frame().unwrap();
    assert_eq!(finish(&mut engine, failed), Some(Err(WetCaptureError::Failed("refused".into()))), "a failed refresh fails its capture");
    assert_eq!(root(&engine, target), before, "the failed refresh restores the root it replaced");
}

#[test]
fn a_capture_ends_a_frozen_wash_it_refreshes() {
    let (mut input, mut engine, target) = watercolor_engine("Frozen capture");
    wet_stroke(&mut input, &mut engine, 1);
    engine.hold_wet_refreshes(true);
    engine.backend_mut().wet.quiet.push((target, 1));
    engine.render_frame().unwrap();
    assert!(engine.backend().ended.is_empty(), "held refreshes leave the frozen wash alone");
    let capture = engine.request_wet_capture(None, Some(1)).unwrap().unwrap();
    for _ in 0..3 { engine.render_frame().unwrap(); }
    assert!(finish(&mut engine, capture) == Some(Ok(())) && engine.backend().ended == [(target, root(&engine, target))], "a capture of a frozen wash ends it");
    assert!(!engine.is_wet());
}

#[test]
fn a_watercolor_stroke_refused_before_drawing_leaves_earlier_paint_wet_and_itself_dry() {
    let (mut input, mut engine, target) = watercolor_engine("Refused wet stroke");
    for (sequence, phase, x) in [(1, PenPhase::Down, 8.), (2, PenPhase::Move, 20.)] {
        input.push(event(sequence, phase, x)).unwrap();
        engine.render_frame().unwrap();
    }
    assert!(engine.is_wet());
    engine.backend_mut().refuse_queued = true;
    for frame in 2..6 { engine.render_frame_at(frame * 1_000_000_000).unwrap(); }
    assert!(!engine.has_active_stroke());
    assert!(!engine.is_wet(), "a stroke the renderer refused before drawing never wet the layer");
    wet_stroke(&mut input, &mut engine, 10);
    for (sequence, phase, x) in [(20, PenPhase::Down, 8.), (21, PenPhase::Move, 20.)] {
        input.push(event(sequence, phase, x)).unwrap();
        engine.render_frame().unwrap();
    }
    engine.backend_mut().refuse_queued = true;
    for frame in 7..11 { engine.render_frame_at(frame * 1_000_000_000).unwrap(); }
    assert!(engine.is_wet(), "the earlier stroke on {target:?} keeps its wash");
}

#[test]
fn a_contact_waits_for_a_refresh_submission_and_navigation_for_its_backing() {
    let (mut input, mut engine, target) = watercolor_engine("Pending refresh");
    wet_stroke(&mut input, &mut engine, 1);
    engine.backend_mut().hold_captures = true;
    let capture = engine.request_wet_capture(None, None).unwrap().unwrap();
    let refresh = engine.document().target_raster(target).unwrap().clone();
    assert!(engine.wet_refresh_pending() && refresh.try_data().is_none());
    input.push(event(10, PenPhase::Down, 8.)).unwrap();
    engine.render_frame().unwrap();
    assert!(!engine.has_active_stroke() && engine.has_pending_input(), "a contact waits for the packet that carries the refresh");
    assert_eq!(engine.undo(), Err(DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit")));
    engine.render_frame().unwrap();
    assert!(engine.has_active_stroke(), "the contact starts once the refresh is submitted, before its backing");
    input.push(event(11, PenPhase::Up, 20.)).unwrap();
    engine.render_frame().unwrap();
    assert_eq!(engine.undo(), Err(DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit")), "navigation waits for the refresh's backing");
    refresh.publish(Ok(layer_core::raster::RasterData::default())).unwrap();
    engine.backend_mut().hold_captures = false;
    engine.render_frame().unwrap();
    assert_eq!(finish(&mut engine, capture), Some(Ok(())));
    assert!(navigate(&mut engine, false));
    assert_eq!(root(&engine, target), refresh.identity(), "Undo returns to the refreshed root");
}

#[test]
fn a_dry_contact_on_a_flowing_layer_is_held_until_its_handoff_is_submitted() {
    let (mut input, mut engine, target) = watercolor_engine("Dry handoff");
    wet_stroke(&mut input, &mut engine, 1);
    let stroke = root(&engine, target);
    engine.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
    engine.backend_mut().hold_captures = true;
    input.push(event(10, PenPhase::Down, 8.)).unwrap();
    engine.render_frame().unwrap();
    let handoff = engine.document().target_raster(target).unwrap().clone();
    let handoff_id = handoff.identity();
    assert!(handoff_id != stroke && engine.backend().ended == [(target, handoff_id)], "the Down asks for an ending capture of the wet layer");
    assert!(!engine.has_active_stroke() && engine.has_pending_input(), "the original Down is held in the input queue");
    engine.render_frame().unwrap();
    assert!(engine.has_active_stroke() && !engine.is_wet(), "the Down runs after the handoff packet, before its backing");
    for (sequence, phase, x) in [(11, PenPhase::Move, 20.), (12, PenPhase::Up, 30.)] {
        input.push(event(sequence, phase, x)).unwrap();
        engine.render_frame().unwrap();
    }
    engine.backend_mut().hold_captures = false;
    handoff.publish(Ok(layer_core::raster::RasterData::default())).unwrap();
    engine.render_frame().unwrap();
    assert!(navigate(&mut engine, false));
    assert_eq!(root(&engine, target), handoff_id, "Undo of the Dry stroke shows the wash as it was handed over");
    assert_eq!(engine.backend().ended.len(), 1);
}

#[test]
fn the_next_watercolor_stroke_undoes_to_its_own_pen_down() {
    let (mut input, mut engine, target) = watercolor_engine("Wet predecessor");
    wet_stroke(&mut input, &mut engine, 1);
    let first_up = root(&engine, target);
    let checkpoint = engine.checkpoint();
    engine.backend_mut().hold_captures = true;
    input.push(event(10, PenPhase::Down, 8.)).unwrap();
    engine.render_frame().unwrap();
    let down = engine.document().target_raster(target).unwrap().clone();
    assert_ne!(down.identity(), first_up);
    assert_eq!(engine.checkpoint(), checkpoint);
    assert!(!engine.has_active_stroke());
    engine.render_frame().unwrap();
    assert!(engine.has_active_stroke());
    assert!(engine.backend().ended.is_empty());
    down.publish(Ok(layer_core::raster::RasterData::default())).unwrap();
    engine.backend_mut().hold_captures = false;
    input.push(event(11, PenPhase::Move, 20.)).unwrap();
    input.push(event(12, PenPhase::Up, 30.)).unwrap();
    engine.render_frame().unwrap();
    engine.render_frame().unwrap();
    assert!(navigate(&mut engine, false));
    assert_eq!(root(&engine, target), down.identity());
}

#[test]
fn a_compatible_watercolor_contact_keeps_its_wash_and_a_new_context_ends_it() {
    let (mut input, mut engine, target) = watercolor_engine("Compatible contact");
    wet_stroke(&mut input, &mut engine, 1);
    wet_stroke(&mut input, &mut engine, 4);
    assert!(engine.backend().ended.is_empty() && engine.is_wet(), "a compatible contact continues the wash");
    let mut working = engine.document().working.clone();
    working.selection = Some(layer_core::Selection::polygon(Rect::from_extent([32, 32]).corners().to_vec()).unwrap());
    engine.apply_edit(Edit::Working(working)).unwrap();
    engine.render_frame().unwrap();
    let before = root(&engine, target);
    input.push(event(10, PenPhase::Down, 8.)).unwrap();
    engine.render_frame().unwrap();
    assert!(!engine.has_active_stroke() && engine.backend().ended == [(target, root(&engine, target))] && root(&engine, target) != before,
        "a Watercolor contact with another selection hands the old wash over first");
}

#[test]
fn undo_of_a_wet_entry_ends_its_wash_and_redo_restores_what_was_shown() {
    let (mut input, mut engine, target) = watercolor_engine("Navigation handoff");
    let empty = root(&engine, target);
    wet_stroke(&mut input, &mut engine, 1);
    let stroke = root(&engine, target);
    assert_eq!(engine.history_handoff(false), [target]);
    engine.backend_mut().hold_captures = true;
    assert_eq!(engine.undo(), Err(DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit")), "Undo asks for the handoff first");
    let handoff = root(&engine, target);
    assert!(handoff != stroke && engine.backend().ended == [(target, handoff)]);
    engine.render_frame().unwrap();
    assert!(engine.undo().is_err(), "Undo waits for the handoff's backing, not only its submission");
    engine.document().target_raster(target).unwrap().publish(Ok(layer_core::raster::RasterData::default())).unwrap();
    engine.backend_mut().hold_captures = false;
    engine.render_frame().unwrap();
    assert!(engine.undo().unwrap());
    assert_eq!(root(&engine, target), empty);
    assert!(engine.redo().unwrap());
    assert_eq!(root(&engine, target), handoff, "Redo restores the wash as it was on screen at Undo");
    engine.backend_mut().wet.quiet.push((target, 1));
    engine.render_frame().unwrap();
    assert_eq!((root(&engine, target), engine.backend().ended.len()), (handoff, 1), "a late quiet for the ended wash is harmless");
}

#[test]
fn rewind_can_navigate_after_publication_while_the_outgoing_tiles_are_being_backed() {
    use layer_core::raster::{RasterData, RasterPlane, RasterTile, TileKey};
    let (mut input, mut engine, target) = watercolor_engine("Undo before backing");
    engine.backend_mut().wet.restores = Some(Vec::new());
    wet_stroke(&mut input, &mut engine, 1);
    engine.backend_mut().hold_captures = true;
    assert!(engine.undo().is_err());
    engine.render_frame().unwrap();
    let handoff = engine.document().target_raster(target).unwrap().clone();
    assert!(engine.history_waits_for_wet());
    let tile = RasterTile::pending(RasterPlane::Color.descriptor(engine.document().composition().color));
    handoff.publish(Ok(RasterData { tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, tile)].into_iter().collect(), watercolor: None })).unwrap();
    assert!(!handoff.host_backed() && !engine.history_waits_for_wet());
    assert!(engine.undo().unwrap());
    assert!(engine.can_redo());
}

fn undo_two_watercolor_contacts(name: &str) -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>, SourceTarget, u64, StrokeId) {
    let (mut input, mut engine, target) = watercolor_engine(name);
    engine.backend_mut().wet.restores = Some(Vec::new());
    engine.render_frame().unwrap();
    wet_stroke(&mut input, &mut engine, 1);
    let first = engine.backend().persistent_batches.iter().find(|(_, start, _, count)| *start && *count != 0).unwrap().0;
    wet_stroke(&mut input, &mut engine, 4);
    let outgoing = root(&engine, target);
    assert!(navigate(&mut engine, false));
    assert_ne!(root(&engine, target), outgoing);
    assert_eq!((engine.undo_len(), engine.redo_len()), (1, 1));
    assert!(engine.is_wet(), "Undo must protect its pending restore before the backend confirms it");
    (input, engine, target, outgoing, first)
}

#[test]
fn save_after_undo_waits_for_its_matching_wet_restore_receipt() {
    let (_, mut engine, target, old, stroke) = undo_two_watercolor_contacts("Save after wet Undo");
    let restored = root(&engine, target);
    let checkpoint = engine.checkpoint();
    let end_count = engine.backend().ended.len();
    let context = layer_render::WetContext {
        paper: Some(engine.document().paper_binding(target)), selection: None, alpha_locked: false,
    };
    engine.backend_mut().hold_captures = true;
    let save = engine.request_wet_capture(None, Some(1)).unwrap().expect("the queued restore is a wet boundary");
    assert_eq!(engine.wet_capture(save), None);
    engine.render_frame().unwrap();
    assert_eq!(engine.backend().restored_rasters, [(target, restored)]);
    assert_eq!(root(&engine, target), restored);
    engine.backend_mut().wet.restores.as_mut().unwrap().push(layer_render::WetRestore { target, revision: old, wash: Ok(None) });
    engine.backend_mut().wet.quiet.push((target, 1));
    engine.render_frame().unwrap();
    assert_eq!(engine.wet_capture(save), None, "an old receipt cannot release the Save");
    assert_eq!(root(&engine, target), restored, "old quiet cannot capture a wash while its restore is unresolved");
    assert_eq!(engine.backend().ended.len(), end_count);
    engine.backend_mut().wet.wet = vec![layer_render::WetLayerStatus { target, stroke, current_capture: None }];
    engine.backend_mut().wet.restores.as_mut().unwrap().push(layer_render::WetRestore { target, revision: restored, wash: Ok(Some((stroke, context))) });
    engine.render_frame().unwrap();
    let captured = engine.document().target_raster(target).unwrap().clone();
    assert_ne!(captured.identity(), restored, "Save captures the restored live wash, not its old raster");
    assert_eq!(engine.wet_capture(save), None, "Save waits for its newly captured backing");
    assert_eq!(engine.backend().ended.len(), end_count, "matching receipt clears the old wash's quiet state");
    assert_eq!(engine.wet_washes(), [(target, Some(stroke))]);
    captured.publish(Ok(layer_core::raster::RasterData::default())).unwrap();
    engine.backend_mut().hold_captures = false;
    engine.render_frame().unwrap();
    let snapshot = engine.take_wet_capture(save).expect("Save completed").unwrap().expect("Save snapshot");
    assert_eq!(paint_raster(&snapshot, target), captured.identity());
    assert_eq!(engine.checkpoint(), checkpoint);
    assert!(engine.take_wet_capture(save).is_none() && engine.is_wet());
}

#[test]
fn save_after_undo_of_an_evicted_wash_uses_its_dry_receipt() {
    let (_, mut engine, target, old, _) = undo_two_watercolor_contacts("Save after dry fallback");
    let restored = root(&engine, target);
    let checkpoint = engine.checkpoint();
    let save = engine.request_wet_capture(None, Some(1)).unwrap().expect("the restore has not been acknowledged");
    engine.render_frame().unwrap();
    assert_eq!(engine.backend().restored_rasters, [(target, restored)]);
    engine.backend_mut().wet.restores.as_mut().unwrap().push(layer_render::WetRestore { target, revision: old, wash: Ok(None) });
    engine.render_frame().unwrap();
    assert_eq!(engine.wet_capture(save), None, "the old dry receipt is not this restore");
    engine.backend_mut().wet.restores.as_mut().unwrap().push(layer_render::WetRestore { target, revision: restored, wash: Ok(None) });
    engine.render_frame().unwrap();
    let snapshot = engine.take_wet_capture(save).expect("a dry fallback is already backed").unwrap().expect("Save snapshot");
    assert_eq!(paint_raster(&snapshot, target), restored);
    assert_eq!((engine.checkpoint(), root(&engine, target)), (checkpoint, restored));
    assert!(!engine.is_wet() && engine.take_wet_capture(save).is_none());
}

#[test]
fn save_after_a_queued_restore_is_refused_does_not_wait_forever() {
    let (_, mut engine, target, old, _) = undo_two_watercolor_contacts("Refused wet restore");
    let restored = root(&engine, target);
    let save = engine.request_wet_capture(None, Some(1)).unwrap().expect("the restore has not been acknowledged");
    engine.backend_mut().operation = StrokeId(0);
    engine.backend_mut().refuse_queued = true;
    engine.render_frame().unwrap();
    assert_eq!(engine.backend().restored_rasters, [(target, restored)]);
    assert_eq!(engine.wet_capture(save), None);
    engine.backend_mut().wet.restores.as_mut().unwrap().push(layer_render::WetRestore { target, revision: old, wash: Err(()) });
    engine.render_frame().unwrap();
    assert_eq!(engine.wet_capture(save), None, "an old refusal cannot fail a newer restore");
    engine.backend_mut().wet.restores.as_mut().unwrap().push(layer_render::WetRestore { target, revision: restored, wash: Err(()) });
    engine.backend_mut().refuse_queued = true;
    engine.render_frame().unwrap();
    assert!(matches!(engine.take_wet_capture(save), Some(Err(_))), "a definitively refused restore must resolve the waiting Save with a failure");
    assert!(!engine.wet_refresh_pending() && !engine.is_wet(), "the refused restore must not keep a permanent wet fence");
}

#[test]
fn a_writer_edit_on_a_wet_layer_is_refused_until_it_is_handed_over() {
    let (mut input, mut engine, target) = watercolor_engine("Edit staging");
    wet_stroke(&mut input, &mut engine, 1);
    let selection = layer_core::Selection::polygon(Rect::from_extent([32, 32]).corners().to_vec()).unwrap();
    let operation = erase(&mut engine, &selection);
    assert_eq!(engine.append_raster_operation(target, operation.clone()), Err(DocumentError::WetLayer(target)), "an operation on a wet layer needs its handoff");
    let handoff = root(&engine, target);
    assert_eq!(engine.backend().ended, [(target, handoff)], "the refusal asks for the handoff");
    engine.render_frame().unwrap();
    engine.append_raster_operation(target, operation).unwrap();
    engine.render_frame().unwrap();
    assert!(navigate(&mut engine, false));
    assert_eq!(root(&engine, target), handoff, "the edit's predecessor is the handed-over wash");
}

#[test]
fn a_renderer_backstop_refuses_the_edit_that_read_the_wash() {
    let (mut input, mut engine, target) = watercolor_engine("Backstop");
    let empty = root(&engine, target);
    engine.backend_mut().hold_captures = true;
    wet_stroke(&mut input, &mut engine, 1);
    assert!(engine.document().target_raster(target).unwrap().try_data().is_none());
    engine.backend_mut().wet.unowned.push(target);
    engine.render_frame().unwrap();
    assert_eq!(engine.take_wet_refusals(), [target], "the refusal reaches the UI once");
    assert!(engine.take_wet_refusals().is_empty());
    assert!(!engine.is_wet() && root(&engine, target) == empty, "the edit that read the wash fails and must be prepared again");
}

#[test]
fn a_pending_refresh_asks_for_work_until_it_settles() {
    let (mut input, mut engine, target) = watercolor_engine("Refresh demand");
    wet_stroke(&mut input, &mut engine, 1);
    assert_eq!(engine.frame_demand(), layer_render::FrameDemand::Animate, "a flowing wash animates");
    engine.backend_mut().hold_captures = true;
    engine.backend_mut().wet.quiet.push((target, 1));
    engine.render_frame().unwrap();
    engine.render_frame().unwrap();
    assert!(engine.wet_refresh_pending() && !engine.is_wet());
    assert_eq!(engine.frame_demand(), layer_render::FrameDemand::Work, "a pending capture keeps the host working");
    engine.document().target_raster(target).unwrap().publish(Ok(layer_core::raster::RasterData::default())).unwrap();
    engine.render_frame().unwrap();
    assert_eq!(engine.frame_demand(), layer_render::FrameDemand::Wait);
}

fn paint_raster(capture: &layer_core::authored::ArtworkCapture, target: SourceTarget) -> u64 {
    let SourceTarget::Paint(handle) = target else { panic!("paint target") };
    capture.artwork.paint.get(handle).unwrap().raster.identity()
}

#[test]
fn watercolor_input_queued_before_a_capture_is_part_of_it() {
    let (mut input, mut engine, wet) = watercolor_engine("Queued boundary");
    let empty = root(&engine, wet);
    for (sequence, phase, x) in [(1, PenPhase::Down, 8.), (2, PenPhase::Move, 20.)] { input.push(event(sequence, phase, x)).unwrap(); }
    let capture = engine.request_wet_capture(None, Some(1)).unwrap().expect("Watercolor input queued before the capture is part of it");
    input.push(event(3, PenPhase::Up, 30.)).unwrap();
    for _ in 0..8 { engine.render_frame().unwrap(); }
    let snapshot = engine.take_wet_capture(capture).unwrap().unwrap().unwrap();
    assert!(paint_raster(&snapshot, wet) != empty && paint_raster(&snapshot, wet) == root(&engine, wet), "the capture holds the refreshed queued wash");
    assert_eq!(snapshot.checkpoint.edit_checkpoint, engine.checkpoint());
}

#[test]
fn a_later_dry_stroke_on_another_layer_stays_out_of_a_capture() {
    let (mut input, mut engine) = engine("Later Dry stroke", 64, 64);
    let dry = default_brush(DefaultBrushPreset::GPen);
    engine.set_brush(default_brush(DefaultBrushPreset::WatercolorWash)).unwrap();
    engine.render_frame().unwrap();
    let wet = engine.document().working.target.unwrap();
    wet_stroke(&mut input, &mut engine, 1);
    let (occurrence, other, edits) = paint_insert(engine.document(), empty_paint(engine.document()), "Dry", 1);
    engine.apply_edit(Edit::Batch(edits)).unwrap();
    let mut working = engine.document().working.clone();
    (working.occurrence, working.target) = (Some(occurrence), Some(other));
    engine.apply_edit(Edit::Working(working)).unwrap();
    engine.set_brush(dry).unwrap();
    for _ in 0..2 { engine.render_frame().unwrap(); }
    let (checkpoint, before) = (engine.checkpoint(), root(&engine, other));
    engine.backend_mut().hold_captures = true;
    let capture = engine.request_wet_capture(None, Some(1)).unwrap().unwrap();
    engine.render_frame().unwrap();
    let pending = engine.document().target_raster(wet).unwrap().clone();
    assert!(pending.try_data().is_none(), "the wet layer's refresh is in flight");
    for (sequence, phase, x) in [(10, PenPhase::Down, 8.), (11, PenPhase::Move, 20.), (12, PenPhase::Up, 30.)] {
        input.push(event(sequence, phase, x)).unwrap();
        engine.render_frame().unwrap();
    }
    for frame in 2..6 { engine.render_frame_at(frame * 1_000_000_000).unwrap(); }
    assert!(engine.checkpoint() != checkpoint && engine.wet_capture(capture).is_none(), "a Dry contact on another layer proceeds while the capture waits");
    assert!(engine.backend().ended.is_empty(), "a contact on another layer needs no handoff");
    pending.publish(Ok(layer_core::raster::RasterData::default())).unwrap();
    engine.backend_mut().hold_captures = false;
    for frame in 6..9 { engine.render_frame_at(frame * 1_000_000_000).unwrap(); }
    let snapshot = engine.take_wet_capture(capture).unwrap().unwrap().unwrap();
    assert_eq!((paint_raster(&snapshot, other), snapshot.checkpoint.edit_checkpoint), (before, checkpoint), "the later Dry stroke stays out of the capture");
    assert_eq!(paint_raster(&snapshot, wet), pending.identity());
}

#[test]
fn a_capture_still_waiting_when_the_renderer_stops_fails() {
    let (mut input, mut engine, _) = watercolor_engine("Stopped capture");
    for (sequence, phase, x) in [(1, PenPhase::Down, 8.), (2, PenPhase::Move, 20.)] {
        input.push(event(sequence, phase, x)).unwrap();
        engine.render_frame().unwrap();
    }
    let capture = engine.request_wet_capture(None, Some(1)).unwrap().unwrap();
    engine.discard_unsubmitted_input();
    assert!(matches!(engine.take_wet_capture(capture), Some(Err(WetCaptureError::RendererStopped))), "a capture still waiting when the renderer stops fails");
}

#[test]
fn a_failed_wet_root_fails_its_capture() {
    let (mut input, mut engine, target) = watercolor_engine("Failed wet root");
    engine.backend_mut().hold_captures = true;
    wet_stroke(&mut input, &mut engine, 10);
    let pending = engine.document().target_raster(target).unwrap().clone();
    assert!(engine.is_wet() && pending.try_data().is_none());
    let capture = engine.request_wet_capture(None, Some(1)).unwrap().unwrap();
    pending.publish(Err("refused".into())).unwrap();
    engine.settle_wet().unwrap();
    assert_eq!(finish(&mut engine, capture), Some(Err(WetCaptureError::Failed("refused".into()))), "a failed wet root fails the capture instead of leaving it empty");
}

#[test]
fn a_cancelled_capture_leaves_no_record() {
    let (mut input, mut engine, _) = watercolor_engine("Cancelled capture");
    wet_stroke(&mut input, &mut engine, 1);
    for _ in 0..3 {
        let waiting = engine.request_wet_capture(None, None).unwrap().unwrap();
        engine.cancel_wet_capture(waiting);
        let finished = engine.request_wet_capture(None, None).unwrap().unwrap();
        for _ in 0..6 { engine.render_frame().unwrap(); }
        assert_eq!((engine.wet_capture(waiting), engine.wet_capture(finished)), (None, Some(Ok(()))), "a ticket cancelled in flight leaves no record");
        engine.cancel_wet_capture(finished);
        assert!(engine.wet_capture(finished).is_none() && !engine.wet_refresh_pending(), "a cancelled completion leaves no record");
    }
}

#[test]
fn a_capture_during_a_wet_stroke_holds_the_whole_stroke_and_its_checkpoint() {
    let (mut input, mut engine) = engine("Save during a wet stroke", 64, 64);
    let dry = default_brush(DefaultBrushPreset::GPen);
    let (other_occurrence, other, edits) = paint_insert(engine.document(), empty_paint(engine.document()), "Dry", 1);
    engine.apply_edit(Edit::Batch(edits)).unwrap();
    engine.set_brush(default_brush(DefaultBrushPreset::WatercolorWash)).unwrap();
    engine.render_frame().unwrap();
    let wet = engine.document().working.target.unwrap();
    for (sequence, phase, x) in [(1, PenPhase::Down, 8.), (2, PenPhase::Move, 20.)] {
        input.push(event(sequence, phase, x)).unwrap();
        engine.render_frame().unwrap();
    }
    let started = engine.checkpoint();
    let capture = engine.request_wet_capture(None, Some(1)).unwrap().unwrap();
    for (sequence, phase, x) in [(3, PenPhase::Move, 50.), (4, PenPhase::Up, 60.)] { input.push(event(sequence, phase, x)).unwrap(); }
    for _ in 0..4 { if !engine.has_active_stroke() && engine.document().target_raster(wet).unwrap().host_backed() { break; } engine.render_frame().unwrap(); }
    engine.backend_mut().hold_captures = true;
    for _ in 0..4 { if engine.document().target_raster(wet).unwrap().try_data().is_none() { break; } engine.render_frame().unwrap(); }
    let pending = engine.document().target_raster(wet).unwrap().clone();
    let stroke = engine.checkpoint();
    assert!(pending.try_data().is_none() && stroke != started, "the wash refresh follows the end of the contact");
    let mut working = engine.document().working.clone();
    (working.occurrence, working.target) = (Some(other_occurrence), Some(other));
    engine.apply_edit(Edit::Working(working)).unwrap();
    engine.set_brush(dry).unwrap();
    let before = root(&engine, other);
    for (sequence, phase, x) in [(10, PenPhase::Down, 8.), (11, PenPhase::Move, 20.), (12, PenPhase::Up, 30.)] {
        input.push(event(sequence, phase, x)).unwrap();
        engine.render_frame().unwrap();
    }
    for frame in 2..6 { engine.render_frame_at(frame * 1_000_000_000).unwrap(); }
    assert!(root(&engine, other) != before && engine.wet_capture(capture).is_none(), "the later Dry stroke lands while the capture waits");
    pending.publish(Ok(layer_core::raster::RasterData::default())).unwrap();
    engine.backend_mut().hold_captures = false;
    for frame in 6..9 { engine.render_frame_at(frame * 1_000_000_000).unwrap(); }
    let snapshot = engine.take_wet_capture(capture).unwrap().unwrap().unwrap();
    assert!(snapshot.checkpoint.edit_checkpoint == stroke && snapshot.checkpoint.artwork_generation < engine.document().revision, "the capture is labelled with the stroke's own checkpoint");
    assert_eq!((paint_raster(&snapshot, wet), paint_raster(&snapshot, other)), (pending.identity(), before), "the whole wet stroke is captured and the later Dry stroke is not");
}

#[test]
fn a_parking_capture_ends_the_wash_at_its_capture() {
    let (mut input, mut engine, target) = watercolor_engine("Parking dries");
    wet_stroke(&mut input, &mut engine, 1);
    let stroke = root(&engine, target);
    let parking = engine.request_ending_capture(None, &[]).unwrap().unwrap();
    for _ in 0..4 { engine.render_frame().unwrap(); if engine.wet_capture(parking).is_some() { break; } }
    let captured = root(&engine, target);
    assert!(engine.wet_capture(parking) == Some(Ok(())) && captured != stroke, "parking refreshes the wash");
    assert_eq!(engine.backend().ended, [(target, captured)], "the wash ends at the parking capture");
    assert!(!engine.is_wet() && engine.backend().restored_rasters.is_empty(), "the wash ends without an explicit restore");
}

#[test]
fn the_display_rate_follows_the_median_of_sixteen_presentation_intervals() {
    let (_input, mut engine, _) = watercolor_engine("Display rate");
    let mut presented = 1_000_000_000;
    let mut frames = |engine: &mut CanvasEngine<RecordingRenderer>, interval: u64, count: usize| for _ in 0..count {
        presented += interval;
        engine.render_frame_for(presented, presented).unwrap();
    };
    frames(&mut engine, 8_333_333, 16);
    assert!(engine.backend().display_rates.is_empty(), "fifteen intervals choose no rate");
    frames(&mut engine, 8_333_333, 1);
    frames(&mut engine, 1_000_000_000, 1);
    frames(&mut engine, 8_333_333, 7);
    assert_eq!(engine.backend().display_rates, [120], "one long gap does not move the median");
    for (interval, hertz) in [(16_683_350, 60), (6_944_444, 120), (13_333_333, 60), (11_111_111, 90), (22_222_222, 45), (33_333_333, 30), (50_000_000, 30)] {
        frames(&mut engine, interval, 16);
        assert_eq!(engine.backend().display_rates.last(), Some(&hertz), "{interval} ns");
    }
    assert_eq!(engine.backend().display_rates, [120, 60, 120, 60, 90, 45, 30], "a rate is sent when its bucket changes");
    engine.replace_backend(RecordingRenderer::default()).unwrap();
    assert_eq!(engine.backend().display_rates, [30], "a replacement renderer takes the current rate");
}

#[test]
fn a_host_reported_display_period_sets_the_rate_ahead_of_the_interval_estimate() {
    let (_input, mut engine, _) = watercolor_engine("Reported display");
    engine.set_display_period(Some(11_111_111));
    assert_eq!(engine.backend().display_rates, [90], "the reported refresh is calibrated before any presentation");
    let mut presented = 1_000_000_000;
    for _ in 0..17 {
        presented += 16_683_350;
        engine.render_frame_for(presented, presented).unwrap();
    }
    engine.set_display_period(Some(11_111_111));
    assert_eq!(engine.backend().display_rates, [90], "presentation intervals do not override a reported refresh");
    engine.set_display_period(Some(6_944_444));
    engine.set_display_period(Some(8_333_333));
    assert_eq!(engine.backend().display_rates, [90, 120], "a 144 Hz panel calibrates to 120 and a changed mode is sent once");
    engine.set_display_period(None);
    assert_eq!(engine.backend().display_rates, [90, 120, 60], "with no report the interval estimate applies");
    engine.set_display_period(Some(13_333_333));
    engine.replace_backend(RecordingRenderer::default()).unwrap();
    assert_eq!(engine.backend().display_rates, [60], "a replacement renderer takes the reported rate");
}

#[test]
fn a_watercolor_dab_reserves_every_tile_its_wash_can_reach() {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey, TILE_SIZE};
    let mut document = Document::new(layer_core::authored::PortableId::random(), 512, 512, layer_core::DocumentNames { paint: "Wash".into(), paper: "Paper".into() });
    let descriptor = document.composition().color.paint_descriptor();
    let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![0; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap());
    let side = layer_core::MAX_EXTENT / TILE_SIZE;
    let filled = layer_core::ProjectLimits::default().tile_capacity() - document.saved_tiles() - 1;
    let tiles = (0..filled as u32).map(|index| (TileKey { plane: RasterPlane::Color, coordinate: [index % side, index / side] }, tile.clone())).collect();
    document.artwork.paint.insert(layer_core::authored::PortableId::random(), layer_core::authored::PaintSource {
        domain: [layer_core::MAX_EXTENT; 2], raster: RasterRevision::backed(RasterData { tiles, watercolor: None }), base: None, operations: Default::default() }).unwrap();
    let (mut input, mut engine) = engine_with(RecordingRenderer::default(), document, view(512, 512), TRANSFORM);
    engine.set_brush(BrushSnapshot { diameter: 200., hardness: 1., mappings: Arc::from([]), ..default_brush(DefaultBrushPreset::WatercolorWash) }).unwrap();
    for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Up)] {
        input.push(PenEvent { surface_position: layer_core::Point { x: 128., y: 128. }, ..event(sequence, phase, 128.) }).unwrap();
        engine.render_frame().unwrap();
    }
    assert_eq!((engine.metrics().saved_tile_refusals, engine.backend().persistent_dabs), (1, 0),
        "a wash that can reach four new tiles is refused when the drawing can save one more");
}

#[test]
fn an_undo_whose_handoff_fails_reports_it_and_navigates_nothing() {
    use layer_core::raster::RasterFailure;
    type FailureCase = (RasterFailure, fn(SourceTarget) -> DocumentError);
    let failures: [FailureCase; 2] = [
        (RasterFailure::Failed("refused".into()), DocumentError::WetLayer),
        (RasterFailure::Stopped("GPU worker stopped before raster capture".into()), |_| DocumentError::RendererStopped),
    ];
    for (failed, error) in failures {
        let (mut input, mut engine, target) = watercolor_engine("Failed navigation handoff");
        wet_stroke(&mut input, &mut engine, 1);
        let (stroke, checkpoint) = (root(&engine, target), engine.checkpoint());
        engine.backend_mut().hold_captures = true;
        assert!(engine.undo().is_err(), "Undo hands the wash off first");
        engine.render_frame().unwrap();
        let handoff = engine.document().target_raster(target).unwrap().clone();
        assert_ne!(handoff.identity(), stroke, "the handoff refresh replaced the root");
        handoff.fail(failed.clone()).unwrap();
        engine.render_frame().unwrap();
        engine.backend_mut().hold_captures = false;
        assert_eq!(engine.undo(), Err(error(target)), "the Undo that waited on the failed handoff reports its cause: {failed:?}");
        assert_eq!((root(&engine, target), engine.checkpoint()), (stroke, checkpoint), "nothing was navigated: {failed:?}");
        assert!(navigate(&mut engine, false), "a later Undo starts from the restored root: {failed:?}");
    }
}

#[test]
fn a_stopped_renderer_fails_the_captures_its_refresh_already_holds() {
    let (mut input, mut engine, _) = watercolor_engine("Stopped during a refresh");
    wet_stroke(&mut input, &mut engine, 1);
    engine.backend_mut().hold_captures = true;
    let capture = engine.request_wet_capture(None, None).unwrap().unwrap();
    engine.render_frame().unwrap();
    assert!(engine.wet_refresh_pending() && engine.wet_capture(capture).is_none(), "the capture waits on its submitted refresh");
    engine.discard_unsubmitted_input();
    assert_eq!(finish(&mut engine, capture), Some(Err(WetCaptureError::RendererStopped)), "the stopped renderer fails the waiting capture at once");
}

#[test]
fn a_renderer_stopped_during_a_refresh_ends_the_wait_and_keeps_prior_paint() {
    for submitted in [true, false] {
        let (mut input, mut engine, target) = watercolor_engine("Stopped for good during refresh");
        let empty = root(&engine, target);
        wet_stroke(&mut input, &mut engine, 1);
        let (stroke, checkpoint) = (root(&engine, target), engine.checkpoint());
        engine.backend_mut().hold_captures = true;
        let capture = engine.request_wet_capture(None, None).unwrap().unwrap();
        if submitted { engine.render_frame().unwrap(); }
        assert!(engine.wet_refresh_pending() && engine.history_waits_for_wet() && !engine.can_park(), "submitted={submitted}");
        assert_ne!(root(&engine, target), stroke, "submitted={submitted}");

        engine.discard_unsubmitted_input();
        assert_eq!(finish(&mut engine, capture), Some(Err(WetCaptureError::RendererStopped)), "submitted={submitted}");
        assert!(!engine.wet_refresh_pending(), "a stopped renderer leaves no pending wet refresh (submitted={submitted})");
        assert!(!engine.history_waits_for_wet(), "history does not wait on a stopped refresh (submitted={submitted})");
        assert!(engine.can_park(), "a stopped refresh does not block parking (submitted={submitted})");
        assert_eq!(engine.wet.demand(), None, "submitted={submitted}");
        assert!(!engine.is_wet(), "submitted={submitted}");
        assert_eq!((root(&engine, target), engine.checkpoint()), (stroke, checkpoint), "submitted={submitted}");
        assert!(engine.document().target_raster(target).unwrap().host_backed(), "submitted={submitted}");
        assert_eq!(engine.recover_failed_rasters().unwrap(), 0, "submitted={submitted}");
        assert!(!engine.wet_refresh_pending() && root(&engine, target) == stroke, "submitted={submitted}");
        assert!(engine.undo().unwrap(), "submitted={submitted}");
        assert_eq!(root(&engine, target), empty, "submitted={submitted}");
        assert!(engine.redo().unwrap(), "submitted={submitted}");
        assert_eq!(root(&engine, target), stroke, "submitted={submitted}");
    }

    let (mut input, mut engine, target) = watercolor_engine("Stopped during quiet refresh");
    wet_stroke(&mut input, &mut engine, 1);
    let stroke = root(&engine, target);
    engine.backend_mut().hold_captures = true;
    engine.backend_mut().wet.quiet.push((target, 1));
    engine.render_frame().unwrap();
    assert!(engine.wet_refresh_pending() && root(&engine, target) != stroke);
    engine.discard_unsubmitted_input();
    assert!(!engine.wet_refresh_pending() && !engine.history_waits_for_wet() && engine.can_park());
    assert_eq!(engine.wet.demand(), None);
    assert_eq!(root(&engine, target), stroke);

    for discard_first in [true, false] {
        let (mut input, mut engine, target) = watercolor_engine("Stopped then replaced during refresh");
        wet_stroke(&mut input, &mut engine, 1);
        let (stroke, checkpoint) = (root(&engine, target), engine.checkpoint());
        engine.backend_mut().hold_captures = true;
        let capture = engine.request_wet_capture(None, None).unwrap().unwrap();
        engine.render_frame().unwrap();
        assert!(engine.wet_refresh_pending() && root(&engine, target) != stroke);
        if discard_first {
            engine.discard_unsubmitted_input();
            assert_eq!(engine.recover_failed_rasters().unwrap(), 0);
        }
        engine.replace_backend(RecordingRenderer::default()).unwrap();
        assert_eq!(finish(&mut engine, capture), Some(Err(WetCaptureError::RendererStopped)), "discard_first={discard_first}");
        assert!(!engine.wet_refresh_pending() && !engine.history_waits_for_wet() && engine.wet.demand().is_none(), "discard_first={discard_first}");
        assert_eq!((root(&engine, target), engine.checkpoint()), (stroke, checkpoint), "discard_first={discard_first}");
        engine.render_frame().unwrap();
        assert!(engine.can_park() && root(&engine, target) == stroke, "discard_first={discard_first}");

        wet_stroke(&mut input, &mut engine, 10);
        let retry = engine.request_wet_capture(None, Some(1)).unwrap().unwrap();
        for _ in 0..4 { engine.render_frame().unwrap(); }
        let snapshot = engine.take_wet_capture(retry).unwrap().unwrap().unwrap();
        assert_ne!(root(&engine, target), stroke, "discard_first={discard_first}");
        assert_eq!(paint_raster(&snapshot, target), root(&engine, target), "discard_first={discard_first}");
        assert!(!engine.wet_refresh_pending(), "discard_first={discard_first}");
    }
}

#[test]
fn a_new_renderer_after_a_stopped_refresh_keeps_every_backed_refresh_root() {
    use layer_core::raster::{RasterData, RasterFailure, RasterPlane, RasterTile, TileBlob, TileKey, TILE_SIZE};
    let tile_key = TileKey { plane: RasterPlane::Color, coordinate: [0, 0] };
    let blob_for = |engine: &CanvasEngine<RecordingRenderer>, fill: u8| {
        let descriptor = RasterPlane::Color.descriptor(engine.document().composition().color);
        TileBlob::encode(descriptor, &vec![fill; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap()
    };

    for backed_before_stop in [true, false] {
        let (mut input, mut engine, target) = watercolor_engine("Backed refresh survives stop");
        wet_stroke(&mut input, &mut engine, 1);
        let stroke = root(&engine, target);
        engine.backend_mut().hold_captures = true;
        let capture = engine.request_wet_capture(None, None).unwrap().unwrap();
        engine.render_frame().unwrap();
        let refreshed = engine.document().target_raster(target).unwrap().clone();
        assert_ne!(refreshed.identity(), stroke);
        let descriptor = RasterPlane::Color.descriptor(engine.document().composition().color);
        let tile = if backed_before_stop { RasterTile::backed(blob_for(&engine, 7)) } else { RasterTile::pending(descriptor) };
        refreshed.publish(Ok(RasterData { tiles: [(tile_key, tile.clone())].into(), watercolor: None })).unwrap();

        engine.discard_unsubmitted_input();
        assert_eq!(finish(&mut engine, capture), Some(Err(WetCaptureError::RendererStopped)), "backed_before_stop={backed_before_stop}");
        assert!(!engine.wet_refresh_pending() && !engine.history_waits_for_wet() && engine.can_park(), "backed_before_stop={backed_before_stop}");
        assert_eq!(engine.recover_failed_rasters().unwrap(), 0, "backed_before_stop={backed_before_stop}");
        assert_eq!(root(&engine, target), refreshed.identity(), "backed_before_stop={backed_before_stop}");

        if !backed_before_stop { tile.publish(Ok(blob_for(&engine, 7))).unwrap(); }
        let expected_fp = refreshed.content_fingerprint().unwrap();
        engine.replace_backend(RecordingRenderer::default()).unwrap();
        engine.render_frame().unwrap();
        let current = engine.document().target_raster(target).unwrap();
        assert_eq!(current.identity(), refreshed.identity(), "a new renderer keeps the backed refresh paint (backed_before_stop={backed_before_stop})");
        assert!(current.host_backed() && current.content_fingerprint() == Some(expected_fp), "backed_before_stop={backed_before_stop}");
    }

    let (mut input, mut engine, target) = watercolor_engine("Failed tile after stop restores prior paint");
    wet_stroke(&mut input, &mut engine, 1);
    let stroke = root(&engine, target);
    engine.backend_mut().hold_captures = true;
    let capture = engine.request_wet_capture(None, None).unwrap().unwrap();
    engine.render_frame().unwrap();
    let refreshed = engine.document().target_raster(target).unwrap().clone();
    let descriptor = RasterPlane::Color.descriptor(engine.document().composition().color);
    let tile = RasterTile::pending(descriptor);
    refreshed.publish(Ok(RasterData { tiles: [(tile_key, tile.clone())].into(), watercolor: None })).unwrap();
    engine.discard_unsubmitted_input();
    assert_eq!(finish(&mut engine, capture), Some(Err(WetCaptureError::RendererStopped)));
    assert!(!engine.wet_refresh_pending() && !engine.history_waits_for_wet() && engine.can_park());
    assert_eq!(engine.recover_failed_rasters().unwrap(), 0);
    tile.fail(RasterFailure::Stopped("GPU worker stopped before raster capture".into())).unwrap();
    engine.replace_backend(RecordingRenderer::default()).unwrap();
    engine.render_frame().unwrap();
    assert_eq!(root(&engine, target), stroke);
    assert!(engine.document().target_raster(target).unwrap().host_backed());
}

#[test]
fn a_handoff_with_any_stopped_root_reports_the_stop_and_otherwise_its_first_failed_target() {
    use layer_core::raster::{RasterFailure, RasterRevision};
    let root = |failed: Option<RasterFailure>| { let root = RasterRevision::pending(); if let Some(failed) = failed { root.fail(failed).unwrap(); } root };
    let refused = || Some(RasterFailure::Failed(layer_core::MEMORY_BUDGET_EXCEEDED.into()));
    let stopped = || Some(RasterFailure::Stopped("GPU worker stopped before raster capture".into()));
    let [first, second, third] = [0, 1, 2].map(|index| SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(index)));
    for (handoff, error) in [
        ([(first, refused()), (second, stopped()), (third, None)], DocumentError::RendererStopped),
        ([(first, stopped()), (second, refused()), (third, None)], DocumentError::RendererStopped),
        ([(first, None), (second, refused()), (third, refused())], DocumentError::WetLayer(second)),
    ] {
        let navigation: Vec<_> = handoff.iter().map(|(target, failed)| (*target, root(failed.clone()))).collect();
        assert_eq!(super::wet::handoff_failure(&navigation), Some(error.clone()), "{handoff:?}");
    }
    assert_eq!(super::wet::handoff_failure(&[(first, root(None))]), None, "a pending handoff has not failed");
}

#[test]
fn a_waiting_capture_reports_the_cause_its_root_recorded_whichever_reaches_the_engine_first() {
    use layer_core::raster::{RasterFailure, RasterRevision};
    type ProducerCase = (fn(&mut CanvasEngine<RecordingRenderer>, &RasterRevision), WetCaptureError);
    let producers: [ProducerCase; 2] = [
        (|_, root| root.fail(RasterFailure::Stopped("GPU worker stopped before raster capture".into())).unwrap(), WetCaptureError::RendererStopped),
        (|engine, root| { root.publish(Err(layer_core::MEMORY_BUDGET_EXCEEDED.into())).unwrap(); engine.discard_unsubmitted_input(); },
            WetCaptureError::Failed(layer_core::MEMORY_BUDGET_EXCEEDED.into())),
    ];
    for (producer, cause) in producers {
        let (mut input, mut engine, target) = watercolor_engine("Producer between reads");
        wet_stroke(&mut input, &mut engine, 1);
        engine.backend_mut().hold_captures = true;
        let capture = engine.request_wet_capture(None, None).unwrap().unwrap();
        engine.render_frame().unwrap();
        assert!(engine.wet_refresh_pending() && engine.wet_capture(capture).is_none(), "the capture read its submitted refresh as pending");
        let root = engine.document().target_raster(target).unwrap().clone();
        producer(&mut engine, &root);
        engine.render_frame().unwrap();
        assert_eq!(finish(&mut engine, capture), Some(Err(cause.clone())), "the capture reports the cause its root recorded: {cause:?}");
    }
}

#[test]
fn a_queued_save_keeps_the_refusal_its_boundary_roots_recorded_when_the_renderer_stops() {
    let refused = || Some(Err(WetCaptureError::Failed(layer_core::MEMORY_BUDGET_EXCEEDED.into())));
    let (mut input, mut engine, target) = watercolor_engine("Queued Save before a stop");
    engine.backend_mut().hold_captures = true;
    wet_stroke(&mut input, &mut engine, 1);
    let queued = engine.request_wet_capture(None, None).unwrap().unwrap();
    engine.render_frame().unwrap();
    engine.document().target_raster(target).unwrap().publish(Err(layer_core::MEMORY_BUDGET_EXCEEDED.into())).unwrap();
    engine.discard_unsubmitted_input();
    assert_eq!(finish(&mut engine, queued), refused(), "a Save waiting on its pen-up root keeps the refusal");

    let (mut input, mut engine, target) = watercolor_engine("Two Saves before a stop");
    wet_stroke(&mut input, &mut engine, 1);
    engine.backend_mut().hold_captures = true;
    let refreshing = engine.request_wet_capture(None, None).unwrap().unwrap();
    engine.render_frame().unwrap();
    let queued = engine.request_wet_capture(None, None).unwrap().unwrap();
    engine.render_frame().unwrap();
    engine.document().target_raster(target).unwrap().publish(Err(layer_core::MEMORY_BUDGET_EXCEEDED.into())).unwrap();
    engine.discard_unsubmitted_input();
    assert_eq!((finish(&mut engine, refreshing), finish(&mut engine, queued)), (refused(), refused()), "both Saves keep the refusal");
}

#[test]
fn an_ending_capture_for_a_command_completes_when_its_handoff_submits() {
    let (mut input, mut engine, target) = watercolor_engine("Handoff at submission");
    wet_stroke(&mut input, &mut engine, 1);
    engine.backend_mut().hold_captures = true;
    let handoff = engine.request_ending_capture(Some(&[target]), &[]).unwrap().unwrap();
    let keeping = engine.request_wet_capture(None, Some(1)).unwrap().unwrap();
    engine.render_frame().unwrap();
    assert!(engine.document().target_raster(target).unwrap().try_data().is_none(), "the handoff root is still being captured");
    assert_eq!(finish(&mut engine, handoff), Some(Ok(())), "the command waits only for its handoff packet's submission");
    assert_eq!(engine.wet_capture(keeping), None, "a Save snapshot still waits for backing");
}

#[test]
fn a_save_snapshot_holds_the_root_its_boundary_captured_and_not_a_later_contact() {
    use layer_core::raster::{RasterData, RasterPlane, RasterTile, TileBlob, TileKey, TILE_SIZE};
    let (mut input, mut engine, target) = watercolor_engine("Save boundary root");
    wet_stroke(&mut input, &mut engine, 1);
    engine.backend_mut().hold_captures = true;
    let save = engine.request_wet_capture(None, Some(1)).unwrap().unwrap();
    engine.render_frame().unwrap();
    let saved = engine.document().target_raster(target).unwrap().clone();
    assert!(saved.try_data().is_none() && engine.wet_capture(save).is_none(), "the save's refresh is still being captured");
    wet_stroke(&mut input, &mut engine, 4);
    assert_ne!(root(&engine, target), saved.identity(), "a later contact replaced the layer's root");
    let descriptor = RasterPlane::Color.descriptor(engine.document().composition().color);
    let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![1; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap());
    saved.publish(Ok(RasterData { tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, tile)].into(), watercolor: None })).unwrap();
    engine.render_frame().unwrap();
    let capture = engine.take_wet_capture(save).expect("the save completes").unwrap().expect("a snapshot");
    let SourceTarget::Paint(handle) = target else { panic!("paint target") };
    assert_eq!(capture.artwork.paint.get(handle).unwrap().raster.identity(), saved.identity(), "the snapshot holds the root its boundary captured");
}

#[test]
fn a_generic_restore_submission_failure_releases_the_waiting_save_and_wet_fence() {
    let (_, mut engine, target, _, _) = undo_two_watercolor_contacts("Failed wet restore");
    let restored = root(&engine, target);
    let save = engine.request_wet_capture(None, Some(1)).unwrap().expect("Save waits for the queued restore");
    assert_eq!(engine.wet_capture(save), None);
    engine.backend_mut().fail_submit = true;
    assert!(engine.render_frame().is_err(), "the restore frame fails generically, not as a memory refusal");
    engine.backend_mut().fail_submit = false;
    assert!(matches!(engine.take_wet_capture(save), Some(Err(_))), "the failed restore must resolve its waiting Save");
    assert!(!engine.is_wet() && !engine.wet_refresh_pending(), "a failed restore must release the wet fence");
    assert_eq!(root(&engine, target), restored, "the native restored root remains the document root");
    engine.render_frame().unwrap();
    assert!(engine.can_redo(), "history navigation remains available after the restore failure");
}

#[test]
fn a_current_published_wash_starts_the_next_contact_in_its_first_frame() {
    let (mut input, mut engine, target) = watercolor_engine("Current pen-down");
    wet_stroke(&mut input, &mut engine, 1);
    let capture = root(&engine, target);
    engine.backend_mut().wet.wet = vec![layer_render::WetLayerStatus { target, stroke: StrokeId(1), current_capture: Some(capture) }];
    input.push(event(10, PenPhase::Down, 12.)).unwrap();
    engine.render_frame().unwrap();
    assert!(engine.has_active_stroke());
    assert_eq!(root(&engine, target), capture);
}

#[test]
fn cancelling_a_submitted_watercolor_stroke_waits_for_cancel_before_navigation_and_keeps_dry_roots() {
    for rewind_capable in [false, true] {
        let (mut input, mut engine) = engine("Cancel wet before navigate", 64, 64);
        if rewind_capable {
            engine.backend_mut().wet.restores = Some(Vec::new());
        }
        engine.render_frame().unwrap();
        let target = engine.document().working.target.unwrap();
        let empty = root(&engine, target);
        wet_stroke(&mut input, &mut engine, 1);
        let dry_stroke = root(&engine, target);
        assert!(!engine.is_wet());

        engine.set_brush(default_brush(DefaultBrushPreset::WetWatercolor)).unwrap();
        input.push(event(10, PenPhase::Down, 16.)).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.has_active_stroke() && engine.is_wet());

        input.push(event(11, PenPhase::Cancel, 16.)).unwrap();
        assert_eq!(engine.undo(), Err(DocumentError::InvalidLayerOperation("Finish the stroke first")), "rewind_capable={rewind_capable}");
        engine.render_frame().unwrap();
        assert_eq!(engine.backend().restored_rasters, [(target, dry_stroke)], "rewind_capable={rewind_capable}");
        if rewind_capable {
            assert!(engine.is_wet(), "rewind_capable waits for restore receipt");
            engine.backend_mut().wet.restores.as_mut().unwrap().push(layer_render::WetRestore {
                target,
                revision: dry_stroke,
                wash: Ok(None),
            });
            engine.render_frame().unwrap();
        }
        assert!(!engine.is_wet(), "cancelled wet stroke on dry layer leaves no wash: rewind_capable={rewind_capable}");
        assert!(engine.backend().ended.is_empty(), "no wet handoff needed for cancelled stroke: rewind_capable={rewind_capable}");
        assert!(engine.undo().unwrap(), "rewind_capable={rewind_capable}");
        assert_eq!(root(&engine, target), empty);
        if rewind_capable {
            engine.render_frame().unwrap();
            engine.backend_mut().wet.restores.as_mut().unwrap().push(layer_render::WetRestore {
                target,
                revision: empty,
                wash: Ok(None),
            });
            engine.render_frame().unwrap();
        }
        assert!(engine.redo().unwrap(), "rewind_capable={rewind_capable}");
        assert_eq!(root(&engine, target), dry_stroke, "prior dry raster survives cancel + undo + redo: rewind_capable={rewind_capable}");
    }

    let (mut input, mut engine, _target) = watercolor_engine("Cancel second wet stroke");
    wet_stroke(&mut input, &mut engine, 1);
    assert!(engine.is_wet());
    for (sequence, phase, x) in [(10, PenPhase::Down, 8.), (11, PenPhase::Move, 20.)] {
        input.push(event(sequence, phase, x)).unwrap();
        engine.render_frame().unwrap();
    }
    assert!(engine.has_active_stroke());
    input.push(event(12, PenPhase::Cancel, 20.)).unwrap();
    engine.render_frame().unwrap();
    assert!(engine.is_wet(), "cancelling a second wet stroke preserves the earlier committed wash");
}

#[test]
fn b2_on_unbacked_b1_tile_accepts_next_dab_after_unrelated_amendment_rollback() {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey, TILE_SIZE};
    let mut document = Document::new(
        layer_core::authored::PortableId::random(),
        512,
        256,
        layer_core::DocumentNames { paint: "Layer A".into(), paper: "Paper".into() },
    );
    let descriptor = document.composition().color.paint_descriptor();
    let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![0; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap());
    let side = layer_core::MAX_EXTENT / TILE_SIZE;
    let filled = layer_core::ProjectLimits::default().tile_capacity() - document.saved_tiles() - 1;
    let tiles = (0..filled as u32)
        .map(|index| (TileKey { plane: RasterPlane::Color, coordinate: [index % side, index / side] }, tile.clone()))
        .collect();
    document.artwork.paint.insert(
        layer_core::authored::PortableId::random(),
        layer_core::authored::PaintSource {
            domain: [layer_core::MAX_EXTENT; 2],
            raster: RasterRevision::backed(RasterData { tiles, watercolor: None }),
            base: None,
            operations: Default::default(),
        },
    ).unwrap();
    let (mut input, mut engine) = engine_with(RecordingRenderer::default(), document, view(512, 256), TRANSFORM);
    let color = engine.document().composition().color;
    let a_layer = engine.document().working.occurrence.unwrap();
    let a_target = engine.document().working.target.unwrap();
    let (b_layer, _b_target, edits) = paint_insert(engine.document(), empty_paint(engine.document()), "Layer B", 0);
    engine.apply_edit(Edit::Batch(edits)).unwrap();
    engine.set_active_layer(a_layer).unwrap();
    engine.render_frame().unwrap();

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 24.0;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    engine.set_brush(brush).unwrap();
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, use_platform_prediction: false, ..Default::default() }).unwrap();
    engine.set_active_layer(b_layer).unwrap();
    engine.backend_mut().hold_captures = true;

    for (seq, phase, x) in [(1, PenPhase::Down, 20.0), (2, PenPhase::Move, 40.0), (3, PenPhase::Up, 60.0)] {
        input.push(event(seq, phase, x)).unwrap();
    }
    engine.render_frame().unwrap();
    let pub1 = engine.stamp_journal.head().unwrap().publication.clone().unwrap();
    let _tile1 = publish_unbacked(&pub1, color);
    assert!(pub1.try_data().is_some() && !pub1.host_backed());

    input.push(event(4, PenPhase::Down, 30.0)).unwrap();
    engine.render_frame().unwrap();
    assert!(engine.has_active_stroke());
    assert_eq!(engine.active_stroke.as_ref().unwrap().room.free, 0);
    assert!(!engine.active_stroke.as_ref().unwrap().room.refused);

    let amend_rev = RasterRevision::pending();
    engine.amend_edit(Edit::SetRaster { target: a_target, revision: amend_rev.clone() }).unwrap();
    amend_rev.publish(Err("refused".into())).unwrap();
    assert_eq!(engine.recover_failed_rasters().unwrap(), 0);

    engine.backend_mut().persistent.clear();
    input.push(event(5, PenPhase::Move, 80.0)).unwrap();
    engine.render_frame().unwrap();
    assert!(!engine.active_stroke.as_ref().unwrap().room.refused, "next dab on B1's tile must be accepted after unrelated amendment rollback");
    assert_eq!(engine.metrics().saved_tile_refusals, 0);
    assert!(!engine.backend().persistent.is_empty());
}

#[test]
fn refused_watercolor_stack_fails_displaced_unsubmitted_refresh_on_other_layer() {
    for ending in [true, false] {
        let (mut input, mut engine, a_target) = watercolor_engine("Displaced unsubmitted refresh on B");
        let a_layer = engine.document().working.occurrence.unwrap();
        let (b_layer, b_target, edits) = paint_insert(engine.document(), empty_paint(engine.document()), "Layer B", 0);
        engine.apply_edit(Edit::Batch(edits)).unwrap();
        engine.set_active_layer(a_layer).unwrap();
        engine.render_frame().unwrap();

        engine.backend_mut().hold_captures = true;
        wet_stroke(&mut input, &mut engine, 1);
        assert!(engine.document().target_raster(a_target).unwrap().try_data().is_none());

        engine.set_active_layer(b_layer).unwrap();
        wet_stroke(&mut input, &mut engine, 10);
        let b_wash = engine.document().target_raster(b_target).unwrap().clone();
        publish_backed(&b_wash, layer_core::raster::RasterPlane::Color, engine.document().composition().color);

        let capture = if ending {
            engine.request_ending_capture(Some(&[b_target]), &[]).unwrap().expect("ending refresh waits for B")
        } else {
            engine.request_wet_capture(Some(&[b_target]), Some(1)).unwrap().expect("save waits for B refresh")
        };
        assert!(engine.wet_refresh_pending(), "ending={ending}");
        assert!(engine.wet_capture(capture).is_none(), "ending={ending}");

        engine.backend_mut().wet.unowned.push(a_target);
        engine.render_frame().unwrap();
        assert!(!engine.wet_refresh_pending(), "ending={ending}: displaced unsubmitted refresh must not hang");
        assert!(matches!(engine.wet_capture(capture), Some(Err(_))), "ending={ending}: waiter receives failure instead of hanging");
    }
}

#[test]
fn refused_watercolor_stack_drops_rolled_back_fill_from_batches() {
    let make_fill = |engine: &mut CanvasEngine<RecordingRenderer>| layer_core::RasterOperation {
        placement: layer_core::Affine::IDENTITY,
        coverage: layer_core::CoverageSnapshot::reveal_all(engine.allocate_coverage_handle(), [64, 64], [0; 2]),
        kind: layer_core::RasterOperationKind::Fill {
            color: [1.0, 0.0, 0.0, 1.0],
            texture: Default::default(),
            alpha_locked: false,
            edges: None,
            underfill: None,
        },
    };

    let (mut input, mut engine, wet_target) = watercolor_engine("Unowned wet with sibling fill");
    let wet_layer = engine.document().working.occurrence.unwrap();
    let (_, fill_target, edits) = paint_insert(engine.document(), empty_paint(engine.document()), "Fill layer", 0);
    engine.apply_edit(Edit::Batch(edits)).unwrap();
    let empty_fill_root = engine.document().target_raster(fill_target).unwrap().clone();
    let seed_fill = make_fill(&mut engine);
    engine.append_raster_operation(fill_target, seed_fill).unwrap();
    engine.set_active_layer(wet_layer).unwrap();
    engine.render_frame().unwrap();
    let surviving_fill_root = root(&engine, fill_target);
    assert_ne!(surviving_fill_root, empty_fill_root.identity());

    engine.backend_mut().hold_captures = true;
    wet_stroke(&mut input, &mut engine, 1);
    assert!(engine.document().target_raster(wet_target).unwrap().try_data().is_none());

    engine.apply_edit(Edit::SetRaster { target: fill_target, revision: empty_fill_root.clone() }).unwrap();
    assert!(engine.undo().unwrap());
    assert!(engine.redo().unwrap());
    let fill_op = make_fill(&mut engine);
    engine.append_raster_operation(fill_target, fill_op).unwrap();
    engine.backend_mut().operation_batches.clear();
    engine.backend_mut().restored_rasters.clear();
    engine.backend_mut().wet.unowned.push(wet_target);
    engine.render_frame().unwrap();
    assert_eq!(root(&engine, fill_target), surviving_fill_root);
    assert!(engine.document().target_operations(fill_target).unwrap().is_empty());
    assert!(engine.backend().operation_batches.is_empty());
    assert!(!engine.backend().restored_rasters.contains(&(fill_target, empty_fill_root.identity())));

    let (mut input, mut engine, target) = watercolor_engine("Unowned wet with fill on same layer");
    wet_stroke(&mut input, &mut engine, 1);
    engine.backend_mut().wet.quiet.push((target, 1));
    engine.render_frame().unwrap();
    engine.render_frame().unwrap();
    assert!(!engine.wet_refresh_pending() && !engine.is_wet());
    let washed = root(&engine, target);

    let fill_op = make_fill(&mut engine);
    engine.append_raster_operation(target, fill_op).unwrap();
    engine.backend_mut().operation_batches.clear();
    engine.backend_mut().wet.unowned.push(target);
    engine.render_frame().unwrap();
    assert_eq!(root(&engine, target), washed);
    assert!(engine.document().target_operations(target).unwrap().is_empty());
    assert!(engine.backend().operation_batches.is_empty());
}

#[test]
fn refused_watercolor_stack_cancels_split_bake_between_tiles() {
    let (mut input, mut engine) = engine("Split bake on sibling", 1280, 64);
    engine.set_brush(default_brush(DefaultBrushPreset::WatercolorWash)).unwrap();
    engine.render_frame().unwrap();
    let wet_target = engine.document().working.target.unwrap();
    let wet_layer = engine.document().working.occurrence.unwrap();
    let (_, other_target, edits) = paint_insert(engine.document(), empty_paint(engine.document()), "Bake B", 0);
    engine.apply_edit(Edit::Batch(edits)).unwrap();
    engine.set_active_layer(wet_layer).unwrap();
    engine.render_frame().unwrap();
    let before_other = root(&engine, other_target);

    engine.backend_mut().hold_captures = true;
    wet_stroke(&mut input, &mut engine, 1);
    assert!(engine.document().target_raster(wet_target).unwrap().try_data().is_none());

    let bake = layer_core::RasterOperation {
        placement: layer_core::Affine::IDENTITY,
        coverage: layer_core::CoverageSnapshot::reveal_all(engine.allocate_coverage_handle(), [1280, 64], [0; 2]),
        kind: layer_core::RasterOperationKind::Bake {
            scene: engine.scene_snapshot(),
            scope: layer_core::SceneScope::All,
            offset: Point { x: 0., y: 0. },
        },
    };
    engine.backend_mut().operation_batches.clear();
    engine.append_raster_operation(other_target, bake).unwrap();
    engine.render_frame().unwrap();
    assert_eq!(engine.backend().operation_batches.len(), 1, "first tile of split bake submitted");
    assert!(!engine.backend().operation_batches[0].3, "first tile leaves commit_rasters false");
    assert!(engine.pending_frame.is_some());

    engine.backend_mut().operation_batches.clear();
    engine.backend_mut().saw_reset = false;
    engine.backend_mut().wet.unowned.push(wet_target);
    engine.render_frame().unwrap();
    assert_eq!(root(&engine, other_target), before_other);
    assert!(engine.document().target_operations(other_target).unwrap().is_empty());
    assert!(engine.backend().operation_batches.is_empty());
    assert!(engine.backend().saw_reset);
}

#[test]
fn refused_watercolor_stack_cancels_active_contact_on_removed_layer() {
    let (mut input, mut engine, wet_target) = watercolor_engine("Active wash on removed layer");
    let wet_layer = engine.document().working.occurrence.unwrap();
    engine.backend_mut().hold_captures = true;
    wet_stroke(&mut input, &mut engine, 1);
    assert!(engine.document().target_raster(wet_target).unwrap().try_data().is_none());

    let (other_layer, other_target, edits) = paint_insert(engine.document(), empty_paint(engine.document()), "Layer B", 0);
    engine.apply_edit(Edit::Batch(edits)).unwrap();
    engine.set_active_layer(other_layer).unwrap();
    for (seq, phase, x) in [(10, PenPhase::Down, 8.), (11, PenPhase::Move, 24.)] {
        input.push(event(seq, phase, x)).unwrap();
        engine.render_frame().unwrap();
    }
    assert!(engine.has_active_stroke());
    assert_eq!(engine.active_stroke.as_ref().unwrap().target, other_target);

    engine.backend_mut().persistent.clear();
    engine.backend_mut().wet.unowned.push(wet_target);
    engine.render_frame().unwrap();
    assert!(engine.document().target_raster(other_target).is_none());
    assert!(!engine.has_active_stroke());
    assert!(engine.backend().persistent.is_empty(), "removed layer must not submit dabs");

    input.push(event(12, PenPhase::Up, 30.)).unwrap();
    engine.render_frame().unwrap();
    assert!(engine.backend().persistent.is_empty());

    engine.set_active_layer(wet_layer).unwrap();
    engine.backend_mut().hold_captures = false;
    let before_next = root(&engine, wet_target);
    wet_stroke(&mut input, &mut engine, 20);
    assert_ne!(root(&engine, wet_target), before_next);
    assert!(engine.can_undo());
}

#[test]
fn held_paintbrush_end_on_other_layer_survives_rolled_back_amendment() {
    let mut paintbrush = default_brush(DefaultBrushPreset::Paintbrush);
    paintbrush.diameter = 24.0;
    paintbrush.stabilization.strength = 0.0;
    paintbrush.taper.mode = layer_core::TaperMode::Off;
    let make_fill = |engine: &mut CanvasEngine<RecordingRenderer>, color: [f32; 4]| layer_core::RasterOperation {
        placement: layer_core::Affine::IDENTITY,
        coverage: layer_core::CoverageSnapshot::reveal_all(engine.allocate_coverage_handle(), [64, 64], [0; 2]),
        kind: layer_core::RasterOperationKind::Fill {
            color,
            texture: Default::default(),
            alpha_locked: false,
            edges: None,
            underfill: None,
        },
    };

    let (mut input, mut engine) = self::engine("Held Paintbrush end beside rolled-back amendment", 64, 64);
    let a_layer = engine.document().working.occurrence.unwrap();
    let a_target = engine.document().working.target.unwrap();
    let (other_layer, other_target, edits) = paint_insert(engine.document(), empty_paint(engine.document()), "Layer B", 0);
    engine.apply_edit(Edit::Batch(edits)).unwrap();
    engine.set_active_layer(a_layer).unwrap();
    engine.render_frame().unwrap();
    let before_b = root(&engine, other_target);

    let fill1 = make_fill(&mut engine, [1.0, 0.0, 0.0, 1.0]);
    engine.append_raster_operation(a_target, fill1).unwrap();
    engine.render_frame().unwrap();
    let a_after_fill1 = root(&engine, a_target);
    engine.set_active_layer(other_layer).unwrap();
    let undo_after_fill = engine.undo_len();

    engine.backend_mut().hold_captures = true;
    engine.backend_mut().pending_preparation = true;
    engine.set_brush(paintbrush).unwrap();
    for (seq, phase, x) in [(20, PenPhase::Down, 12.), (21, PenPhase::Move, 28.), (22, PenPhase::Up, 44.)] {
        input.push(event(seq, phase, x)).unwrap();
    }
    engine.render_frame().unwrap();
    assert!(engine.pending_frame.is_some(), "Paintbrush end frame is held before submission");
    assert!(engine.stamp_journal.closed().is_some_and(|h| !h.sealed), "stroke is closing but not yet sealed");

    let amend_rev = layer_core::raster::RasterRevision::pending();
    engine.amend_edit(Edit::SetRaster { target: a_target, revision: amend_rev.clone() }).unwrap();
    amend_rev.publish(Err("refused".into())).unwrap();

    assert_eq!(engine.recover_failed_rasters().unwrap(), 0);
    assert!(engine.pending_frame.is_some(), "held Paintbrush end frame stays queued across unrelated amendment rollback");

    engine.backend_mut().pending_preparation = false;
    engine.render_frame().unwrap();
    let sealed_pub = engine.stamp_journal.closed().filter(|h| h.sealed)
        .and_then(|h| h.publication.clone())
        .expect("held Paintbrush end frame submits and seals next turn");
    publish_backed(&sealed_pub, layer_core::raster::RasterPlane::Color, engine.document().composition().color);
    engine.render_frame().unwrap();

    assert_eq!(root(&engine, a_target), a_after_fill1);
    assert_eq!(root(&engine, other_target), sealed_pub.identity());
    assert!(engine.undo().unwrap());
    assert_eq!(root(&engine, other_target), before_b);
    assert_eq!(engine.undo_len(), undo_after_fill);
}
