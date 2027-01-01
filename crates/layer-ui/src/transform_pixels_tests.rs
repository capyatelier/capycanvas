use layer_core::authored::{CoverageHandle, OccurrenceHandle, PaintHandle, PortableId, RecordChange, SourceTarget};

#[test]
fn preferences_open_while_earlier_raster_edits_wait_in_order() {
    for platform in [Platform::Gtk, Platform::Web, Platform::Android, Platform::Mac, Platform::Ios, Platform::Windows] {
        for command in [CommandId::Settings, CommandId::KeyboardShortcuts] {
            let mut s = session(platform);
            s.frame(1, 1).unwrap();
            invoke(&mut s, CommandId::SelectAll);
            invoke(&mut s, CommandId::FillSelection);
            invoke(&mut s, CommandId::Deselect);
            assert!(s.engine.raster_backing_pending());
            assert_eq!(s.deferred_edits.len(), 1);
            invoke(&mut s, command);
            assert!(s.state.settings_open, "{platform:?} {command:?} must open before pending raster work finishes");
            assert_eq!(s.deferred_edits.len(), 1);
            s.dispatch(UiAction::CloseSettings).unwrap();
            s.frame(2, 2).unwrap();
            assert!(s.deferred_edits.is_empty());
            assert!(s.engine.document().working.selection.is_none());
            invoke(&mut s, CommandId::Undo);
            assert!(s.engine.document().working.selection.is_some());
        }
    }
}

#[test]
fn fill_then_deselect_before_a_frame_keeps_raster_work_and_history_ordered() {
    let mut s = session(Platform::Gtk);
    s.frame(1, 1).unwrap();
    invoke(&mut s, CommandId::SelectAll);
    let selection = s.engine.document().working.selection.clone().unwrap();
    invoke(&mut s, CommandId::FillSelection);
    assert!(s.engine.raster_backing_pending());
    invoke(&mut s, CommandId::Deselect);
    assert_eq!(s.engine.document().working.selection.as_ref(), Some(&selection));
    assert_eq!(s.deferred_edits.len(), 1);
    s.frame(2, 2).unwrap();
    assert!(!s.engine.raster_backing_pending());
    assert!(s.engine.document().working.selection.is_none());
    assert!(s.deferred_edits.is_empty());
    assert_eq!(s.engine.backend().pending_operations.len(), 1);
    let target = s.engine.document().working.target.unwrap();
    let filled = s.engine.document().scene().raster(target).unwrap().clone();
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().working.selection.as_ref(), Some(&selection));
    assert_eq!(s.engine.document().scene().raster(target), Some(&filled));
    invoke(&mut s, CommandId::Undo);
    assert_ne!(s.engine.document().scene().raster(target), Some(&filled));
}

pub(super) fn raw_revision(color: layer_core::color::DocumentColor, planes: &[layer_core::raster::RasterPlane], seed: u8) -> layer_core::raster::RasterRevision {
    use layer_core::raster::{RasterData, RasterTile, TileBlob, TileKey, TILE_SIZE};
    layer_core::raster::RasterRevision::backed(RasterData {
        tiles: planes.iter().enumerate().map(|(i, plane)| {
            let descriptor = plane.descriptor(color);
            let bytes = vec![seed + i as u8; descriptor.byte_len([TILE_SIZE; 2]).unwrap()];
            (TileKey { plane: *plane, coordinate: [0, 0] }, RasterTile::backed(TileBlob::encode(descriptor, &bytes).unwrap()))
        }).collect(),
        watercolor: planes.contains(&layer_core::raster::RasterPlane::WatercolorWetness)
            .then_some(layer_core::raster::RasterWatercolor { wet_edge: 0.5, burnt_edge: 0.5, edge_width: 2. }),
    })
}

fn bake_owner(doc: &Document) -> OccurrenceHandle {
    doc.scene().order().iter().copied().find(|h| doc.scene().paint_source(*h).is_some()).unwrap()
}
fn bake_paint_handle(doc: &Document) -> PaintHandle {
    match doc.scene().source_target(bake_owner(doc)).unwrap() { SourceTarget::Paint(h) => h, _ => unreachable!() }
}
fn bake_paint(doc: &Document) -> &layer_core::authored::PaintSource {
    doc.artwork.paint.get(bake_paint_handle(doc)).unwrap()
}
fn rename_bake(s: &mut UiSession<Recorder>) {
    let doc = s.engine.document();
    let h = bake_owner(doc);
    let mut occurrence = doc.artwork.occurrences.get(h).unwrap().clone();
    occurrence.name = "redoable".into();
    let edit = layer_core::Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences,h,Some(occurrence)).unwrap());
    s.engine.apply_edit(edit).unwrap();
}

pub(super) fn bake_session(linked: bool) -> UiSession<Recorder> {
    use layer_core::color::source::*;
    use layer_core::raster::RasterPlane;
    let mut doc = Document::new(PortableId::random(), 128, 96, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let mut source = SourceBuilder::new([16, 8], SourceInterpretation {
        channels: SourceChannels::Rgba, depth: layer_core::color::SampleDepth::U8,
        profile: Default::default(), profile_assumed: false,
    }, 1024 * 1024).unwrap();
    for _ in 0..8 { source.push_row(&[120; 16 * 4]).unwrap(); }
    let owner = bake_owner(&doc);
    let paint = bake_paint_handle(&doc);
    let color = doc.composition().color;
    let p = doc.artwork.paint.get_mut(paint).unwrap();
    p.base = Some(layer_core::PaintBase::new(layer_core::Image::new(std::sync::Arc::new(source.finish().unwrap()))));
    p.domain = [16, 8];
    p.raster = raw_revision(color, &[RasterPlane::Color, RasterPlane::WatercolorWetness], 20);
    doc.artwork.occurrences.get_mut(owner).unwrap().offset = [-17, 13];
    let mask_handle = doc.artwork.coverage.next_handle();
    let mut mask = layer_core::CoverageSnapshot::reveal_all(mask_handle, [16, 8], [5, 7]);
    mask.use_.linked = linked;
    mask.source.raster = raw_revision(color, &[RasterPlane::Mask], 90);
    assert_eq!(doc.artwork.coverage.insert(PortableId::random(),mask.source).unwrap(),mask_handle);
    doc.artwork.occurrences.get_mut(owner).unwrap().mask = Some(mask.use_);
    let working = doc.working.clone();
    let mut doc = Document::from_artwork(doc.artwork).unwrap();
    doc.working = working;
    let mut s = launched(UiSession::new(Recorder { tiled_sources: true, ..Default::default() }, doc, [800, 600], Platform::Gtk).unwrap());
    s.frame(1, 1).unwrap();
    s
}

fn start_bake(s: &mut UiSession<Recorder>) -> Result<(), String> {
    invoke(s, CommandId::ScaleRotate);
    if s.content_bounds.busy() { reply_bounds(s, [0., 0., 16., 8.]); }
    s.set_transform_control("transform_width", 2.)?;
    s.dispatch(UiAction::Invoke { command: CommandId::ApplyTransform }).map(drop)
}

pub(super) fn frozen_plan(s: &UiSession<Recorder>) -> layer_core::TransformPixelsPlan {
    match s.engine.backend().snapshot_requests.last().unwrap() {
        layer_render::SnapshotRequest::TransformPixels(plan) => plan.clone(),
        _ => panic!("expected pixel bake request"),
    }
}

pub(super) fn completed_bake(plan: &layer_core::TransformPixelsPlan) -> layer_core::Edit {
    use layer_core::raster::RasterPlane;
    fn complete(edit: &mut layer_core::Edit, color: layer_core::color::DocumentColor, paint: Option<PaintHandle>, coverage: Option<CoverageHandle>) {
        match edit {
            layer_core::Edit::Paint(change) if Some(change.handle) == paint => {
                change.value.as_mut().unwrap().raster = raw_revision(color, &[RasterPlane::Color, RasterPlane::WatercolorWetness], 150);
            }
            layer_core::Edit::Coverage(change) if Some(change.handle) == coverage => {
                change.value.as_mut().unwrap().raster = raw_revision(color, &[RasterPlane::Mask], 210);
            }
            layer_core::Edit::Batch(edits) => for edit in edits { complete(edit,color,paint,coverage); },
            _ => {}
        }
    }
    let mut output = plan.output.clone();
    let color = plan.scene.view().composition().color;
    for entry in &plan.targets {
        complete(&mut output, color, entry.paint, entry.coverage);
    }
    output
}
fn corrupt_bake_destination(edit: &mut layer_core::Edit) {
    match edit {
        layer_core::Edit::Paint(change) => change.handle = PaintHandle::from_index(999),
        layer_core::Edit::Batch(edits) => for edit in edits { corrupt_bake_destination(edit); },
        _ => {}
    }
}

pub(super) fn bake_reply(s: &mut UiSession<Recorder>, reply: Result<layer_render::SnapshotResult, layer_render::BackendError>) {
    s.engine.backend_mut().snapshot_reply = Some(reply);
    s.frame(20, 20).unwrap();
    s.frame(21, 21).unwrap();
}

#[test]
fn a_distorted_stroke_commits_though_its_perspective_folds_beyond_the_layer() {
    use layer_core::raster::RasterPlane;
    let mut doc = Document::new(PortableId::random(), 2000, 1500, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let color = doc.composition().color;
    doc.artwork.paint.get_mut(bake_paint_handle(&doc)).unwrap().raster = raw_revision(color, &[RasterPlane::Color], 20);
    let mut s = launched(UiSession::new(Recorder { tiled_sources: true, ..Default::default() }, doc, [1600, 1000], Platform::Gtk).unwrap());
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.frame(1, 1).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
    reply_bounds(&mut s, [100., 100., 160., 140.]);
    invoke(&mut s, CommandId::TransformDistort);
    for (corner, to) in [(1, Point { x: 160., y: 115. }), (2, Point { x: 160., y: 125. })] {
        let from = s.operation.quad()[corner];
        s.transform_pen(event(&s, 1, PenPhase::Down, 1.), from).unwrap();
        s.transform_pen(event(&s, 2, PenPhase::Move, 1.), to).unwrap();
        s.transform_pen(event(&s, 3, PenPhase::Up, 1.), to).unwrap();
    }
    s.dispatch(UiAction::Invoke { command: CommandId::ApplyTransform }).unwrap();
    let plan = frozen_plan(&s);
    let entry = &plan.targets[0];
    assert_eq!(entry.source, Some(layer_core::Rect { min: Point { x: 100., y: 100. }, max: Point { x: 160., y: 140. } }));
    assert!(entry.extent.iter().all(|n| *n <= 4000), "the output covers the moved content, not the folded layer: {:?}", entry.extent);
}

#[test]
fn a_distort_corner_stops_where_its_pixels_would_squeeze_past_one_pass() {
    use layer_core::raster::RasterPlane;
    let mut doc = Document::new(PortableId::random(), 2048, 2048, layer_core::DocumentNames { paint: "Photo".into(), paper: "Paper".into() });
    let color = doc.composition().color;
    doc.artwork.paint.get_mut(bake_paint_handle(&doc)).unwrap().raster = raw_revision(color, &[RasterPlane::Color], 40);
    let mut s = launched(UiSession::new(Recorder { tiled_sources: true, ..Default::default() }, doc, [1600, 1000], Platform::Gtk).unwrap());
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.frame(1, 1).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
    reply_bounds(&mut s, [0., 0., 2048., 2048.]);
    invoke(&mut s, CommandId::TransformDistort);
    let from = s.operation.quad()[0];
    s.transform_pen(event(&s, 1, PenPhase::Down, 1.), from).unwrap();
    let kept = Point { x: 400., y: 300. };
    s.transform_pen(event(&s, 2, PenPhase::Move, 1.), kept).unwrap();
    let accepted = s.engine.transform_preview().cloned().unwrap();
    s.transform_pen(event(&s, 3, PenPhase::Move, 1.), Point { x: 1022.9555, y: 1022.9555 }).unwrap();
    assert_eq!(s.operation.quad()[0], kept, "the corner stays at its last drawable pose");
    assert_eq!(s.engine.transform_preview(), Some(&accepted));
    assert_eq!(notice_text(&s), Some("The pixels can't be squeezed this far"));
    let back = Point { x: 300., y: 200. };
    s.transform_pen(event(&s, 4, PenPhase::Up, 1.), back).unwrap();
    assert_eq!(s.operation.quad()[0], back, "moving back out draws again");
    s.dispatch(UiAction::Invoke { command: CommandId::ApplyTransform }).unwrap();
    let plan = frozen_plan(&s);
    let entry = &plan.targets[0];
    assert!(entry.geometry.fits_source_pages(layer_core::Rect::from_extent([2048, 2048]), layer_core::Rect::from_extent(entry.extent)));
}

#[test]
fn layer_transform_is_pending_then_one_atomic_undo_restores_all_native_roots() {
    for linked in [false, true] {
        let mut s = bake_session(linked);
        let before = s.engine.document().clone();
        start_bake(&mut s).unwrap();
        assert!(s.content_bounds.busy());
        assert!(s.operation.transforming(), "the preview stays until the resampled pixels arrive");
        assert_eq!(s.engine.document(), &before);
        assert!(!s.engine.can_undo());
        let plan = frozen_plan(&s);
        let output = completed_bake(&plan);
        bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output.clone())));
        assert!(!s.content_bounds.busy());
        let mut expected = before.clone();
        expected.apply(output).unwrap();
        assert_live_artwork_eq(s.engine.document(), &expected);
        assert!(!s.operation.transforming());
        assert!(bake_paint(s.engine.document()).base.is_none());
        let after = s.engine.document().clone();
        assert!(s.engine.undo().unwrap());
        assert_live_artwork_eq(s.engine.document(), &before);
        assert!(std::sync::Arc::ptr_eq(bake_paint(s.engine.document()).base.as_ref().unwrap().image.storage(), bake_paint(&before).base.as_ref().unwrap().image.storage()));
        assert!(!s.engine.can_undo(), "one undo restores color, scalar planes, source and mask together");
        assert!(s.engine.redo().unwrap());
        assert_live_artwork_eq(s.engine.document(), &after);
    }
}

#[test]
fn layer_transform_retries_unaccepted_work_and_cancel_discards_late_result() {
    let mut s = bake_session(true);
    let before = s.engine.document().clone();
    s.engine.backend_mut().snapshot_wait = true;
    start_bake(&mut s).unwrap();
    s.frame(2, 2).unwrap();
    assert!(s.content_bounds.busy());
    assert!(s.engine.backend().snapshot_requests.is_empty());
    s.engine.backend_mut().snapshot_wait = false;
    s.frame(3, 3).unwrap();
    assert_eq!(s.engine.backend().snapshot_requests.len(), 1);
    let output = completed_bake(&frozen_plan(&s));
    s.dispatch(UiAction::Invoke { command: CommandId::CancelTransform }).unwrap();
    assert!(!s.content_bounds.busy());
    assert!(s.engine.backend().snapshot_cancels > 0);
    bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output)));
    assert_eq!(s.engine.document(), &before);
    assert!(!s.engine.can_undo());
}

#[test]
fn layer_transform_rejects_stale_target_and_renderer_results() {
    for invalidation in 0..4 {
        let mut s = bake_session(true);
        start_bake(&mut s).unwrap();
        let output = completed_bake(&frozen_plan(&s));
        match invalidation {
            0 => { s.replace_renderer(Recorder { tiled_sources: true, ..Default::default() }).unwrap(); },
            1 => {
                let mut working = s.engine.document().working.clone();
                let owner = bake_owner(s.engine.document());
                working.target = Some(SourceTarget::Coverage(s.engine.document().artwork.occurrences.get(owner).unwrap().mask.as_ref().unwrap().source));
                s.engine.apply_edit(layer_core::Edit::Working(working)).unwrap();
            },
            2 => {
                let doc = s.engine.document();
                let paper = occurrence_handle(2).unwrap();
                let mut working = doc.working.clone();
                working.occurrence = Some(paper);
                working.target = None;
                s.engine.apply_edit(layer_core::Edit::Working(working)).unwrap();
            },
            _ => { s.state.document_file.epoch += 1; },
        }
        let changed = s.engine.document().clone();
        bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output)));
        assert!(!s.content_bounds.busy());
        assert_eq!(s.engine.document(), &changed);
        assert!(!s.engine.can_undo());
    }
}

#[test]
fn layer_transform_failures_preserve_existing_redo_and_original_backing() {
    for failure in 0..5 {
        let mut s = bake_session(true);
        rename_bake(&mut s);
        s.engine.undo().unwrap();
        assert!(s.engine.can_redo());
        let before = s.engine.document().clone();
        if failure == 0 { s.engine.backend_mut().snapshot_fails = true; }
        if failure == 1 { s.engine.backend_mut().snapshot_wait = true; }
        let started = start_bake(&mut s);
        if failure == 0 { assert!(started.is_err()); } else { started.unwrap(); }
        if failure == 1 {
            s.engine.backend_mut().snapshot_fails = true;
            s.frame(2, 2).unwrap();
        } else if failure >= 2 {
            let mut output = completed_bake(&frozen_plan(&s));
            let result = match failure {
                2 => Err(layer_render::BackendError("bake failed")),
                3 => Ok(layer_render::SnapshotResult::Bounds(layer_core::Rect::EMPTY)),
                _ => { corrupt_bake_destination(&mut output); Ok(layer_render::SnapshotResult::TransformPixels(output)) },
            };
            bake_reply(&mut s, result);
        }
        assert!(!s.content_bounds.busy());
        s.dispatch(UiAction::Invoke { command: CommandId::CancelTransform }).ok();
        assert_eq!(s.engine.document(), &before);
        assert!(s.engine.can_redo(), "failed bake must retain redo");
        assert!(s.engine.redo().unwrap());
        assert_eq!(s.engine.document().artwork.occurrences.get(bake_owner(s.engine.document())).unwrap().name.as_ref(), "redoable");
    }
}

#[test]
fn renderer_replacement_cancels_the_accepted_bake_on_the_retired_renderer() {
    let mut s = bake_session(true);
    let before = s.engine.document().clone();
    start_bake(&mut s).unwrap();
    assert_eq!(s.engine.backend().snapshot_requests.len(), 1);
    let (retired, _) = s.replace_renderer(Recorder { tiled_sources: true, ..Default::default() }).unwrap();
    assert!(retired.snapshot_cancels > 0, "cancel the worker on its owning renderer before retiring it");
    assert!(!s.content_bounds.busy());
    assert_eq!(s.engine.document(), &before);
    assert!(!s.engine.can_undo());
}

#[test]
fn source_less_move_rejected_motion_and_release_commit_last_valid_preview_once() {
    let seeded = bake_session(true);
    let mut doc = seeded.engine.document().clone();
    let owner = bake_owner(&doc);
    let paint = bake_paint_handle(&doc);
    let domain = doc.composition().size;
    let source = doc.artwork.paint.get_mut(paint).unwrap();
    source.base = None;
    source.domain = domain;
    let coverage = doc.artwork.occurrences.get(owner).unwrap().mask.as_ref().unwrap().source;
    doc.artwork.coverage.get_mut(coverage).unwrap().domain = domain;
    doc.artwork.occurrences.get_mut(owner).unwrap().offset = [0, 0];
    let mut s = launched(UiSession::new(Recorder::default(), doc,
        [800, 600], Platform::Gtk).unwrap());
    s.frame(1, 1).unwrap();
    s.layer_interaction.tool = LayerCanvasTool::Move;
    s.state.layer_tools.tool = LayerCanvasTool::Move;
    let before = s.engine.document().clone();
    let send = |s: &mut UiSession<Recorder>, sequence, phase, point| {
        let mut input = event(s, sequence, phase, 1.);
        input.surface_position = on_surface(s, point);
        s.layer_pen(input)
    };
    send(&mut s, 1, PenPhase::Down, Point { x: 20., y: 20. }).unwrap();
    if s.content_bounds.busy() { reply_bounds(&mut s, [0., 0., 32., 32.]); }
    send(&mut s, 2, PenPhase::Move, Point { x: 30., y: 30. }).unwrap();
    let valid = s.engine.document().artwork.occurrences.get(bake_owner(s.engine.document())).unwrap().clone();
    let moved_origin = s.engine.document().target_offset(before.active_target().unwrap());
    let original_origin = before.target_offset(before.active_target().unwrap());
    assert_eq!(moved_origin, original_origin.map(|v| v + 10));
    assert!(!s.engine.can_undo());
    send(&mut s, 3, PenPhase::Move, Point { x: 200000., y: 200000. }).unwrap();
    assert_eq!(s.engine.document().artwork.occurrences.get(bake_owner(s.engine.document())).unwrap(), &valid);
    send(&mut s, 4, PenPhase::Up, Point { x: 200000., y: 200000. }).unwrap();
    assert!(s.layer_interaction.path.is_empty());
    assert!(!s.operation.active());
    let owner = SourceTarget::Paint(bake_paint_handle(&before));
    let mask = SourceTarget::Coverage(before.artwork.occurrences.get(bake_owner(&before)).unwrap().mask.as_ref().unwrap().source);
    for target in [owner, mask] {
        let old = before.target_raster(target).unwrap().wait_data().unwrap();
        let new = s.engine.document().target_raster(target).unwrap().wait_data().unwrap();
        assert_eq!(old.tiles.len(), new.tiles.len());
        for (key, tile) in &old.tiles {
            let moved = new.tiles.iter().find(|(next, value)| next.plane == key.plane && value.same_capture(tile)).unwrap().0;
            let original_world = before.local_to_document(target).map(Point { x: key.coordinate[0] as f32 * 256., y: key.coordinate[1] as f32 * 256. });
            let moved_world = s.engine.document().local_to_document(target).map(Point { x: moved.coordinate[0] as f32 * 256., y: moved.coordinate[1] as f32 * 256. });
            assert!((moved_world.x - original_world.x - 10.).abs() < 0.001);
            assert!((moved_world.y - original_world.y - 10.).abs() < 0.001);
        }
    }
    assert!(bake_paint(s.engine.document()).base.is_none());
    assert!(bake_paint(s.engine.document()).domain.iter().all(|axis| *axis <= 512));
    let after = s.engine.document().clone();
    assert!(s.engine.undo().unwrap());
    assert_live_artwork_eq(s.engine.document(), &before);
    assert!(!s.engine.can_undo());
    assert!(s.engine.redo().unwrap());
    assert_live_artwork_eq(s.engine.document(), &after);
}

#[test]
fn source_less_move_click_keeps_canvas_domain_and_existing_redo() {
    let mut doc = Document::new(PortableId::random(), 128, 96, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let h = bake_paint_handle(&doc);
    let color = doc.composition().color;
    doc.artwork.paint.get_mut(h).unwrap().raster = raw_revision(color, &[layer_core::raster::RasterPlane::Color], 30);
    let mut s = launched(UiSession::new(Recorder::default(), doc, [800, 600], Platform::Gtk).unwrap());
    s.frame(1, 1).unwrap();
    rename_bake(&mut s);
    s.engine.undo().unwrap();
    assert!(s.engine.can_redo());
    let before = s.engine.document().clone();
    assert_eq!(bake_paint(&before).domain, before.composition().size);
    s.layer_interaction.tool = LayerCanvasTool::Move;
    s.state.layer_tools.tool = LayerCanvasTool::Move;
    for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Up)] {
        let mut input = event(&s, sequence, phase, 1.);
        input.surface_position = on_surface(&s, Point { x: 20., y: 20. });
        s.layer_pen(input).unwrap();
    }
    assert!(s.layer_interaction.path.is_empty());
    assert_eq!(s.engine.document(), &before);
    assert!(!s.engine.can_undo());
    assert!(s.engine.can_redo());
    assert!(s.engine.redo().unwrap());
    assert_eq!(s.engine.document().artwork.occurrences.get(bake_owner(s.engine.document())).unwrap().name.as_ref(), "redoable");
}

#[test]
fn rotated_backed_layer_tool_switches_accept_once_before_activating() {
    for pending in [false, true] {
        for command in [CommandId::Pencil, CommandId::Brush, CommandId::Eraser, CommandId::Hand, CommandId::RectangleSelect] {
            let mut s = bake_session(true);
            invoke(&mut s, CommandId::Pencil);
            let mut workspace = s.state.workspace.clone();
            let panel = workspace.layout.add_toolbar(None, "Switch", &[ToolbarControl::Command { command }]).unwrap();
            let tile = workspace.layout.panel(panel).unwrap().tiles()[0].id;
            s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(workspace) }).unwrap();
            let before = s.engine.document().clone();
            invoke(&mut s, CommandId::ScaleRotate);
            if s.content_bounds.busy() { reply_bounds(&mut s, [0., 0., 16., 8.]); }
            invoke(&mut s, CommandId::TransformRotateRight);
            if pending {
                invoke(&mut s, CommandId::ApplyTransform);
            }
            assert!(!s.command(CommandId::Pencil).selected);
            s.dispatch(UiAction::ActivateTile { panel, tile }).unwrap();
            assert!(s.operation.transforming());
            assert!(s.content_bounds.baking());
            assert!(!s.command(command).selected, "{command:?}, pending={pending}");
            assert_eq!(s.engine.backend().snapshot_requests.len(), 1);
            assert_live_artwork_eq(s.engine.document(), &before);
            assert!(!s.engine.can_undo());
            let output = completed_bake(&frozen_plan(&s));
            let mut expected = before.clone();
            expected.apply(output.clone()).unwrap();
            bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output)));
            assert!(!s.operation.active());
            assert!(s.command(command).selected, "{command:?}, pending={pending}");
            assert_live_artwork_eq(s.engine.document(), &expected);
            assert!(s.engine.undo().unwrap());
            assert_live_artwork_eq(s.engine.document(), &before);
            assert!(!s.engine.can_undo());
        }
    }
}

#[test]
fn cancelling_pending_backed_layer_bake_closes_its_preview() {
    let mut s = bake_session(true);
    let before = s.engine.document().clone();
    start_bake(&mut s).unwrap();
    let output = completed_bake(&frozen_plan(&s));
    invoke(&mut s, CommandId::CancelTransform);
    assert!(!s.content_bounds.busy());
    assert!(!s.operation.active(), "Cancel ended the bake but retained the transform");
    bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output)));
    assert_live_artwork_eq(s.engine.document(), &before);
}

#[test]
fn tool_switches_cancel_unstarted_transform_bounds_and_accept_selection_coverage() {
    for command in [CommandId::Pencil, CommandId::Eraser, CommandId::Hand, CommandId::RectangleSelect] {
        let mut s = filled_selection_session();
        s.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
        assert!(s.content_bounds.busy());
        let before = s.engine.document().clone();
        invoke(&mut s, command);
        assert!(!s.content_bounds.busy());
        s.engine.backend_mut().bounds_reply = Some(Ok(layer_core::Rect { min: Point { x: 100., y: 100. }, max: Point { x: 300., y: 300. } }));
        s.frame(10, 10).unwrap();
        assert!(!s.operation.active());
        assert!(s.command(command).selected);
        assert_live_artwork_eq(s.engine.document(), &before);

        let mut s = distorted_pixel_selection();
        let before = s.engine.document().clone();
        invoke(&mut s, CommandId::ApplyTransform);
        s.frame(4, 4).unwrap();
        let reply = resampled_reply(&mut s);
        invoke(&mut s, command);
        assert!(s.operation.active());
        assert!(s.region_tools.applying_transform());
        assert!(!s.command(command).selected);
        s.renderer_mut().region_reply = Some(reply);
        s.frame(5, 5).unwrap();
        assert!(!s.operation.active());
        assert!(s.command(command).selected);
        assert!(s.engine.document().artwork != before.artwork);
    }
}

#[test]
fn pending_transform_runs_queued_tool_choices_after_applying() {
    let mut s = bake_session(true);
    start_bake(&mut s).unwrap();
    let output = completed_bake(&frozen_plan(&s));
    for command in [CommandId::Pencil, CommandId::Eraser, CommandId::Brush] {
        invoke(&mut s, command);
        assert!(!s.command(command).selected);
    }
    assert_eq!(s.engine.backend().snapshot_requests.len(), 1);
    bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output)));
    assert!(s.command(CommandId::Brush).selected);
    assert!(s.deferred_edits.is_empty());
}

#[test]
fn deferred_apply_keeps_document_actions_in_order_until_the_transform_lands() {
    let mut s = bake_session(true);
    invoke(&mut s, CommandId::Pencil);
    invoke(&mut s, CommandId::ScaleRotate);
    if s.content_bounds.busy() { reply_bounds(&mut s, [0., 0., 16., 8.]); }
    s.set_transform_control("transform_width", 2.).unwrap();
    s.renderer_mut().settling = true;
    invoke(&mut s, CommandId::ApplyTransform);
    for command in [CommandId::SelectAll, CommandId::Deselect, CommandId::Eraser] {
        s.dispatch(UiAction::Invoke { command }).unwrap();
    }
    assert!(s.operation.active());
    s.renderer_mut().settling = false;
    s.frame(10, 10).unwrap();
    let output = completed_bake(&frozen_plan(&s));
    assert!(s.engine.document().working.selection.is_none());
    bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output)));
    assert!(!s.operation.active());
    assert!(s.deferred_edits.is_empty());
    assert!(s.command(CommandId::Eraser).selected);
    assert!(s.engine.document().working.selection.is_none());
    invoke(&mut s, CommandId::Undo);
    assert!(s.engine.document().working.selection.is_some(), "Select All lands before Deselect");
}

#[test]
fn cancelling_an_async_apply_retires_its_drop_before_manual_import() {
    for command in [CommandId::CancelTransform, CommandId::Undo] {
        let mut s = bake_session(true);
        start_bake(&mut s).unwrap();
        let (drop, _) = s.request_file_drop(ImportIntent::Place).unwrap();
        assert!(s.file_drop_pending(drop));
        invoke(&mut s, command);
        assert!(!s.file_drop_pending(drop));
        assert!(s.deferred_edits.is_empty());
        invoke(&mut s, CommandId::ImportImage);
        let request = s.state.requests.iter().find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Place })).unwrap();
        assert_ne!(request.id, drop, "the manual request cannot claim the retired drop");
    }
}

#[test]
fn abandoned_or_failed_transform_never_activates_its_requested_tool() {
    for reason in 0..7 {
        let mut s = bake_session(true);
        let before = s.engine.document().clone();
        start_bake(&mut s).unwrap();
        let output = completed_bake(&frozen_plan(&s));
        invoke(&mut s, CommandId::Eraser);
        match reason {
            0 => { invoke(&mut s, CommandId::CancelTransform); }
            1 => { key(&mut s, "Escape", true, false, false); }
            2 => { invoke(&mut s, CommandId::ResetTransform); }
            3 => { s.replace_renderer(Recorder { tiled_sources: true, ..Default::default() }).unwrap(); }
            4 => { s.state.document_file.epoch += 1; }
            5 => { s.suspend_renderer().unwrap(); }
            _ => {}
        }
        let reply = if reason == 6 { Err(layer_render::BackendError("GPU worker failed")) }
            else { Ok(layer_render::SnapshotResult::TransformPixels(output)) };
        bake_reply(&mut s, reply);
        assert!(s.deferred_edits.is_empty(), "reason={reason}");
        assert!(!s.command(CommandId::Eraser).selected, "reason={reason}");
        assert_live_artwork_eq(s.engine.document(), &before);
        assert!(!s.engine.can_undo());
    }
}

#[test]
fn temporary_pan_leaves_transform_open_and_keyboard_tool_choice_accepts_it() {
    let mut s = bake_session(true);
    invoke(&mut s, CommandId::ScaleRotate);
    s.set_transform_control("transform_width", 2.).unwrap();
    let before = s.engine.document().clone();
    let camera = s.state.camera.clone();
    key(&mut s, " ", true, false, false);
    for (phase, position) in [(ContactPhase::Down, [300., 300.]), (ContactPhase::Move, [350., 310.]), (ContactPhase::Up, [350., 310.])] {
        assert!(!pointer(&mut s, 42, phase, position, PointerButton::Primary).paint);
    }
    key(&mut s, " ", false, false, false);
    assert_ne!(s.state.camera, camera);
    assert!(s.operation.transforming());
    assert!(s.engine.backend().snapshot_requests.is_empty());
    assert_live_artwork_eq(s.engine.document(), &before);
    key(&mut s, "b", true, false, false);
    key(&mut s, "b", false, false, false);
    assert!(s.content_bounds.baking());
    let output = completed_bake(&frozen_plan(&s));
    bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output)));
    assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Paint);
    assert!(s.engine.can_undo());
}

#[test]
fn undo_cancels_a_pending_bake_before_stepping_history() {
    let mut s = bake_session(true);
    let before = s.engine.document().clone();
    rename_bake(&mut s);
    let renamed = s.engine.document().clone();
    start_bake(&mut s).unwrap();
    let output = completed_bake(&frozen_plan(&s));
    invoke(&mut s, CommandId::Undo);
    bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output)));
    assert!(!s.content_bounds.busy());
    assert!(!s.operation.active());
    assert_live_artwork_eq(s.engine.document(), &renamed);
    invoke(&mut s, CommandId::Undo);
    assert_live_artwork_eq(s.engine.document(), &before);
    assert!(s.engine.can_redo());
    invoke(&mut s, CommandId::Redo);
    assert_eq!(s.engine.document().artwork.occurrences.get(bake_owner(s.engine.document())).unwrap().name.as_ref(), "redoable");
}

#[test]
fn pending_layer_bake_does_not_submit_a_second_apply() {
    let mut s = bake_session(true);
    start_bake(&mut s).unwrap();
    let requests = s.engine.backend().snapshot_requests.len();
    let output = completed_bake(&frozen_plan(&s));
    s.engine.backend_mut().snapshot_wait = true;
    assert!(!s.command(CommandId::ApplyTransform).enabled);
    assert_eq!(s.command(CommandId::ApplyTransform).disabled_reason.as_deref(), Some("Applying the transform"));
    let repeat = s.dispatch(UiAction::Invoke { command: CommandId::ApplyTransform });
    assert_eq!(s.engine.backend().snapshot_requests.len(), requests, "Repeated Apply submitted another snapshot; result={repeat:?}");
    assert!(repeat.is_err(), "Apply remained enabled while the layer bake was pending");
    bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output)));
    assert!(!s.content_bounds.busy(), "The original accepted result must finish despite the busy snapshot slot");
    assert!(!s.operation.active());
    assert!(s.engine.can_undo());
}

#[test]
fn editing_pending_layer_bake_supersedes_its_frozen_pixels() {
    for command in [CommandId::ResetTransform, CommandId::TransformRotateRight] {
        let mut s = bake_session(true);
        start_bake(&mut s).unwrap();
        let output = completed_bake(&frozen_plan(&s));
        let before = s.engine.document().clone();
        s.frame(3, 3).unwrap();
        let preview = preview_map(&mut s);
        invoke(&mut s, command);
        s.frame(4, 4).unwrap();
        assert_ne!(preview_map(&mut s), preview);
        bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output)));
        assert!(s.engine.document().artwork == before.artwork, "{command:?} changed the preview, but completion committed the superseded bake");
        assert!(s.operation.active());
    }
}

#[test]
fn sketch_transform_button_toggles_remembers_mode_and_skips_untouched_warp_and_distort() {
    let setup_sketch = |s: &mut UiSession<Recorder>| -> (u32, u32) {
        let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        s.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState { layout, ..WorkspaceState::default() }),
        }).unwrap();
        let transform_id = s.state.workspace.layout.header.entries().find_map(|e| match e.item {
            HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::ScaleRotate } } => Some(e.id),
            _ => None,
        }).unwrap();
        let select_id = s.state.workspace.layout.header.entries().find_map(|e| match e.item {
            HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Select } } => Some(e.id),
            _ => None,
        }).unwrap();
        s.dispatch(UiAction::MeasureHeader {
            height: 60.,
            items: vec![
                HeaderItemBounds { id: select_id, bounds: Bounds { x: 350., y: 6., width: 48., height: 48. } },
                HeaderItemBounds { id: transform_id, bounds: Bounds { x: 410., y: 6., width: 48., height: 48. } },
            ], menu: None,
        }).unwrap();
        (transform_id, select_id)
    };

    let mut s = bake_session(true);
    let (transform_id, _) = setup_sketch(&mut s);
    let header_item = |s: &UiSession<Recorder>, id: u32| s.header_view().items.into_iter().find(|i| i.id == id).unwrap();
    let initial = header_item(&s, transform_id);
    assert!(!initial.has_variants);
    assert_eq!(initial.icon, "transform");
    assert!(!ToolbarControl::Command { command: CommandId::ScaleRotate }.has_drawer_in(true));
    assert!(ToolbarControl::Command { command: CommandId::ScaleRotate }.has_drawer_in(false));
    assert!(ContentDrawer::for_header(&s.state.workspace.layout, transform_id).is_err());

    let before_doc = s.engine.document().clone();
    let before_undo = s.engine.undo_len();
    s.dispatch(UiAction::ActivateHeaderItem { id: transform_id }).unwrap();
    if s.content_bounds.busy() { reply_bounds(&mut s, [0., 0., 16., 8.]); }
    assert!(s.operation.transforming());
    assert!(s.state.customization.drawer.is_none());
    assert_eq!(s.transform_mode().map(|(m, _)| m), Some(operation::TransformMode::Free));
    assert!(header_item(&s, transform_id).selected);
    assert_eq!(header_item(&s, transform_id).icon, "transform");

    invoke(&mut s, CommandId::TransformDistort);
    invoke(&mut s, CommandId::TransformPerspective);
    assert_eq!(s.tools.transform_mode, Some(operation::TransformMode::Distort));
    s.dispatch(UiAction::ActivateHeaderItem { id: transform_id }).unwrap();
    assert!(!s.operation.active());
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
    assert_eq!(s.engine.undo_len(), before_undo);
    assert_live_artwork_eq(s.engine.document(), &before_doc);

    s.dispatch(UiAction::ActivateHeaderItem { id: transform_id }).unwrap();
    if s.content_bounds.busy() { reply_bounds(&mut s, [0., 0., 16., 8.]); }
    assert_eq!(s.transform_mode().map(|(m, _)| m), Some(operation::TransformMode::Distort));

    invoke(&mut s, CommandId::TransformWarp);
    invoke(&mut s, CommandId::WarpGridFour);
    assert_eq!(s.tools.transform_mode, Some(operation::TransformMode::Warp));
    s.dispatch(UiAction::ActivateHeaderItem { id: transform_id }).unwrap();
    assert!(!s.operation.active());
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
    assert_eq!(s.engine.undo_len(), before_undo);
    assert_live_artwork_eq(s.engine.document(), &before_doc);

    let saved = s.editing_state();
    let json = serde_json::to_value(&saved).unwrap();
    assert_eq!(json["tools"]["transform_mode"], "warp");
    let mut restored = bake_session(true);
    let (r_transform, _) = setup_sketch(&mut restored);
    restored.restore_editing(serde_json::from_value(json.clone()).unwrap()).unwrap();
    restored.dispatch(UiAction::ActivateHeaderItem { id: r_transform }).unwrap();
    if restored.content_bounds.busy() { reply_bounds(&mut restored, [0., 0., 16., 8.]); }
    assert_eq!(restored.transform_mode().map(|(m, _)| m), Some(operation::TransformMode::Warp));
    restored.dispatch(UiAction::ActivateHeaderItem { id: r_transform }).unwrap();
    assert_eq!(restored.engine.undo_len(), 0);

    let mut bad_json = json;
    bad_json["tools"]["transform_mode"] = serde_json::json!("unknown_future_mode");
    let bad_state: EditingState = serde_json::from_value(bad_json).unwrap();
    assert_eq!(bad_state.tools.transform_mode, None);

    let mut sel_s = filled_selection_session();
    let (sel_t, _) = setup_sketch(&mut sel_s);
    sel_s.mutate_session(|m| m.tools.transform_mode = Some(operation::TransformMode::Warp)).unwrap();
    let sel_undo = sel_s.engine.undo_len();
    sel_s.dispatch(UiAction::ActivateHeaderItem { id: sel_t }).unwrap();
    if sel_s.content_bounds.busy() { reply_bounds(&mut sel_s, [100., 100., 300., 300.]); }
    assert_eq!(sel_s.transform_mode().map(|(m, _)| m), Some(operation::TransformMode::Warp));
    invoke(&mut sel_s, CommandId::WarpGridFive);
    sel_s.dispatch(UiAction::ActivateHeaderItem { id: sel_t }).unwrap();
    assert!(!sel_s.operation.active());
    assert_eq!(sel_s.engine.undo_len(), sel_undo);

    invoke(&mut sel_s, CommandId::TransformSelectionOutline);
    assert_eq!(sel_s.transform_mode().map(|(m, _)| m), Some(operation::TransformMode::Free));
    assert_eq!(sel_s.tools.transform_mode, Some(operation::TransformMode::Warp));
    sel_s.dispatch(UiAction::ActivateHeaderItem { id: sel_t }).unwrap();
    assert!(!sel_s.operation.active());
    assert_eq!(sel_s.tools.transform_mode, Some(operation::TransformMode::Warp));

    let mut placed = bake_session(true);
    setup_sketch(&mut placed);
    placed.mutate_session(|m| m.tools.transform_mode = Some(operation::TransformMode::Warp)).unwrap();
    placed.begin_move_transform(Point { x: 8., y: 4. }, false).unwrap();
    assert_eq!(placed.transform_mode().map(|(m, _)| m), Some(operation::TransformMode::Free));
    assert_eq!(placed.tools.transform_mode, Some(operation::TransformMode::Warp));
    placed.cancel_transform().unwrap();

    let mut baking = bake_session(true);
    let (bake_t, _) = setup_sketch(&mut baking);
    baking.dispatch(UiAction::ActivateHeaderItem { id: bake_t }).unwrap();
    if baking.content_bounds.busy() { reply_bounds(&mut baking, [0., 0., 16., 8.]); }
    invoke(&mut baking, CommandId::TransformRotateRight);
    baking.dispatch(UiAction::ActivateHeaderItem { id: bake_t }).unwrap();
    assert!(baking.content_bounds.baking());
    let reqs = baking.engine.backend().snapshot_requests.len();
    assert!(!baking.command(CommandId::ScaleRotate).enabled);
    assert!(baking.dispatch(UiAction::ActivateHeaderItem { id: bake_t }).is_err());
    assert_eq!(baking.engine.backend().snapshot_requests.len(), reqs);
    let output = completed_bake(&frozen_plan(&baking));
    bake_reply(&mut baking, Ok(layer_render::SnapshotResult::TransformPixels(output)));
    assert!(!baking.operation.active());
    assert_eq!(baking.layer_interaction.tool, LayerCanvasTool::Paint);
    assert_eq!(baking.engine.undo_len(), 1);

    let mut vec_s = session(Platform::Gtk);
    let (vt, vs) = setup_sketch(&mut vec_s);
    invoke(&mut vec_s, CommandId::NewVectorLayer);
    let vec_layer = vec_s.engine.document().working.occurrence.unwrap();
    let paint_layer = vec_s.engine.document().scene().children(None).iter().copied()
        .find(|&h| h != vec_layer).unwrap();
    vec_s.dispatch(UiAction::ActivateHeaderItem { id: vt }).unwrap();
    assert_eq!(vec_s.layer_interaction.tool, LayerCanvasTool::Move);
    assert!(header_item(&vec_s, vt).selected);
    assert!(!header_item(&vec_s, vs).selected);
    vec_s.dispatch(UiAction::ActivateHeaderItem { id: vt }).unwrap();
    assert_eq!(vec_s.layer_interaction.tool, LayerCanvasTool::Paint);
    assert!(!header_item(&vec_s, vt).selected);
    assert!(!header_item(&vec_s, vs).selected);

    invoke(&mut vec_s, CommandId::Move);
    assert!(!header_item(&vec_s, vt).selected);
    assert!(header_item(&vec_s, vs).selected);
    invoke(&mut vec_s, CommandId::EditPoints);
    assert!(!header_item(&vec_s, vt).selected);
    assert!(header_item(&vec_s, vs).selected);

    invoke(&mut vec_s, CommandId::DrawingBrush);
    vec_s.dispatch(UiAction::ActivateHeaderItem { id: vt }).unwrap();
    assert!(header_item(&vec_s, vt).selected && !header_item(&vec_s, vs).selected);
    layer(&mut vec_s, LayerAction::Select { id: occurrence_token(paint_layer), mask: false });
    assert!(!header_item(&vec_s, vt).selected);
    layer(&mut vec_s, LayerAction::Select { id: occurrence_token(vec_layer), mask: false });
    assert!(!header_item(&vec_s, vt).selected);
    assert!(header_item(&vec_s, vs).selected);

    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut classic = bake_session(true);
        classic.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState { layout: preset.layout(Platform::Gtk), ..WorkspaceState::default() }),
        }).unwrap();
        assert!(ContentDrawer::for_control_in(
            ToolbarControl::Command { command: CommandId::ScaleRotate },
            DrawerAnchor::Tile { panel: Panel::Toolbar, tile: 1 },
            classic.state.workspace.layout.fixed_settings(),
        ).is_ok());
    }
}

#[test]
fn editing_state_keeps_previous_tool_during_transform_so_a_second_session_paints() {
    let mut s = bake_session(true);
    assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Paint);
    invoke(&mut s, CommandId::ScaleRotate);
    if s.content_bounds.busy() { reply_bounds(&mut s, [0., 0., 16., 8.]); }
    assert!(s.operation.transforming());
    assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Transform);

    let editing = s.editing_state();
    assert_eq!(editing.canvas_tool, LayerCanvasTool::Paint);

    let mut second = session(Platform::Gtk);
    second.restore_editing(editing).unwrap();
    assert_eq!(second.state.layer_tools.tool, LayerCanvasTool::Paint);
    assert!(!second.engine.can_undo());
    second.pen(event(&second, 1, PenPhase::Down, 0.5));
    second.pen(event(&second, 2, PenPhase::Move, 0.6));
    second.pen(event(&second, 3, PenPhase::Up, 0.0));
    second.frame(10_000_000, 18_000_000).unwrap();
    assert!(second.engine.can_undo());
}
