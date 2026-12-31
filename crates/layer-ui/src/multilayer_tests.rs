use layer_core::authored::{OccurrenceContent, OccurrenceHandle, RecordChange, SceneScope, SourceTarget};
use layer_core::{Affine, ImageTransform, Interpolation, LayerBlend, Point, RasterOperationKind};
use std::collections::BTreeMap;

fn paint_revision(doc: &Document, seed: u8) -> layer_core::raster::RasterRevision {
    transform_pixels::raw_revision(doc.composition().color, &[layer_core::raster::RasterPlane::Color], seed)
}

fn mask_revision(doc: &Document, seed: u8) -> layer_core::raster::RasterRevision {
    transform_pixels::raw_revision(doc.composition().color, &[layer_core::raster::RasterPlane::Mask], seed)
}

fn set_paint_pixels(s: &mut UiSession<Recorder>, id: OccurrenceHandle, offset: [i64; 2], seed: u8) {
    let doc = s.engine.document();
    let OccurrenceContent::Paint(handle) = doc.scene().occurrence(id).unwrap().content else { panic!("paint") };
    let mut paint = doc.artwork.paint.get(handle).unwrap().clone();
    paint.raster = paint_revision(doc, seed);
    let mut occ = doc.scene().occurrence(id).unwrap().clone();
    occ.offset = offset;
    s.engine.apply_edit(layer_core::Edit::Batch(vec![
        layer_core::Edit::Paint(RecordChange::replace(&doc.artwork.paint, handle, Some(paint)).unwrap()),
        layer_core::Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, id, Some(occ)).unwrap()),
    ])).unwrap();
    s.refresh_document();
}

fn add_linked_mask(s: &mut UiSession<Recorder>, id: OccurrenceHandle, offset: [i64; 2], seed: u8) -> SourceTarget {
    let doc = s.engine.document();
    let handle = doc.artwork.coverage.next_handle();
    let mut snap = layer_core::CoverageSnapshot::reveal_all(handle, doc.composition().size, offset);
    snap.source.raster = mask_revision(doc, seed);
    snap.use_.linked = true;
    let mut occ = doc.scene().occurrence(id).unwrap().clone();
    occ.mask = Some(snap.use_);
    s.engine.apply_edit(layer_core::Edit::Batch(vec![
        layer_core::Edit::Coverage(RecordChange::insert(&doc.artwork.coverage, snap.source)),
        layer_core::Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, id, Some(occ)).unwrap()),
    ])).unwrap();
    s.refresh_document();
    SourceTarget::Coverage(handle)
}

fn select_layers(s: &mut UiSession<Recorder>, layers: &[OccurrenceHandle]) {
    layer(s, LayerAction::Select { id: occurrence_token(layers[0]), mask: false });
    for &item in &layers[1..] {
        layer(s, LayerAction::SelectRow { id: occurrence_token(item), extend: false, toggle: true });
    }
}

fn reply_all_bounds(s: &mut UiSession<Recorder>, map: &BTreeMap<SourceTarget, [f32; 4]>) {
    for _ in 0..16 {
        if !s.content_bounds.busy() { break; }
        let Some(req) = s.engine.backend().bounds_requests.last() else { break };
        let layer_core::ContentScope::Target(target) = req.scope else { break };
        let values = map.get(&target).copied().unwrap_or([0.; 4]);
        reply_bounds(s, values);
    }
}

fn send_surface(s: &mut UiSession<Recorder>, sequence: u64, phase: PenPhase, doc_point: [f32; 2]) {
    let m = s.state.camera.document_to_surface();
    let x = m[0] * doc_point[0] + m[2] * doc_point[1] + m[4];
    let y = m[1] * doc_point[0] + m[3] * doc_point[1] + m[5];
    s.pen(PenEvent { surface_position: Point { x, y }, ..event(s, sequence, phase, 1.) });
}

fn completed_multibake(plan: &layer_core::TransformPixelsPlan) -> layer_core::Edit {
    use layer_core::raster::RasterPlane;
    fn complete(edit: &mut layer_core::Edit, color: layer_core::color::DocumentColor, paint: Option<layer_core::authored::PaintHandle>, coverage: Option<layer_core::authored::CoverageHandle>) {
        match edit {
            layer_core::Edit::Paint(change) if Some(change.handle) == paint => {
                change.value.as_mut().unwrap().raster = transform_pixels::raw_revision(color, &[RasterPlane::Color], 150);
            }
            layer_core::Edit::Coverage(change) if Some(change.handle) == coverage => {
                change.value.as_mut().unwrap().raster = transform_pixels::raw_revision(color, &[RasterPlane::Mask], 210);
            }
            layer_core::Edit::Batch(edits) => for edit in edits { complete(edit, color, paint, coverage); },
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

#[test]
fn multi_paint_and_group_transform_previews_all_members_and_commits_in_one_step() {
    let mut s = content_session([400, 300]);
    let untouched = s.engine.document().working.occurrence.unwrap();
    set_paint_pixels(&mut s, untouched, [0, 0], 10);

    s.layer_action(LayerAction::New { group: true, clipped: false }).unwrap();
    let group = s.engine.document().working.occurrence.unwrap();
    {
        let doc = s.engine.document();
        let mut g = doc.scene().occurrence(group).unwrap().clone();
        g.offset = [40, 30];
        s.engine.apply_edit(layer_core::Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, group, Some(g)).unwrap())).unwrap();
    }
    let group_mask = add_linked_mask(&mut s, group, [5, 5], 60);

    invoke(&mut s, CommandId::AddLayer);
    let child_c = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(child_c), parent: Some(occurrence_token(group)), index: 0 }).unwrap();
    set_paint_pixels(&mut s, child_c, [10, 5], 30);

    invoke(&mut s, CommandId::AddLayer);
    let hidden_b = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(hidden_b), parent: Some(occurrence_token(group)), index: 0 }).unwrap();
    set_paint_pixels(&mut s, hidden_b, [0, 0], 20);
    s.layer_action(LayerAction::Visibility { id: occurrence_token(hidden_b), value: false }).unwrap();

    invoke(&mut s, CommandId::AddLayer);
    let top_a = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(top_a), parent: None, index: 0 }).unwrap();
    set_paint_pixels(&mut s, top_a, [20, 10], 40);
    let mask_a = add_linked_mask(&mut s, top_a, [4, 2], 50);

    let target_a = s.engine.document().scene().source_target(top_a).unwrap();
    let target_b = s.engine.document().scene().source_target(hidden_b).unwrap();
    let target_c = s.engine.document().scene().source_target(child_c).unwrap();
    let target_untouched = s.engine.document().scene().source_target(untouched).unwrap();

    select_layers(&mut s, &[top_a, group]);
    assert!(s.command(CommandId::ScaleRotate).enabled);
    assert!(s.transform_refusal().is_none());

    let before = s.engine.document().clone();
    s.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
    let mut bounds_map = BTreeMap::new();
    bounds_map.insert(target_a, [0., 0., 40., 30.]);
    bounds_map.insert(target_b, [10., 10., 30., 25.]);
    bounds_map.insert(target_c, [0., 0., 70., 60.]);
    reply_all_bounds(&mut s, &bounds_map);
    assert!(s.operation.transforming());

    let quad = s.operation.quad();
    assert!((quad[0].x - 0.).abs() < 0.01 && (quad[0].y - 0.).abs() < 0.01, "primary-local min {quad:?}");
    assert!((quad[2].x - 100.).abs() < 0.01 && (quad[2].y - 85.).abs() < 0.01, "union covers child_c at doc [50..120, 35..95]: {quad:?}");

    s.frame(2, 2).unwrap();
    let preview = s.renderer_mut().transform.clone().unwrap();
    let preview_ids: Vec<_> = preview.targets.iter().map(|t| t.target).collect();
    assert_eq!(preview_ids, vec![target_a, mask_a, target_b, target_c, group_mask]);
    assert!(!preview_ids.contains(&target_untouched));

    s.set_transform_control("transform_width", 1.25).unwrap();
    s.set_transform_control("transform_angle", 0.25).unwrap();
    s.set_transform_control("transform_skew", 0.15).unwrap();
    invoke(&mut s, CommandId::FlipHorizontal);
    invoke(&mut s, CommandId::FlipVertical);
    invoke(&mut s, CommandId::TransformRotateRight);
    invoke(&mut s, CommandId::TransformDistort);
    assert!(s.operation.transforming());
    invoke(&mut s, CommandId::TransformPerspective);
    assert!(s.operation.transforming());
    invoke(&mut s, CommandId::TransformWarp);
    let mesh_before = s.operation.mesh().expect("one shared warp mesh");
    assert_eq!(mesh_before.cells(), [3, 3]);
    let outer = s.engine.transform_preview().unwrap().targets[0].transform.placement.outer;
    let local_node = outer.map(mesh_before.node(5).unwrap()).unwrap();
    let node_point = Point { x: local_node.x + 20., y: local_node.y + 10. };
    s.transform_pen(event(&s, 1, PenPhase::Down, 1.), node_point).unwrap();
    s.transform_pen(event(&s, 2, PenPhase::Move, 1.), Point { x: node_point.x + 18., y: node_point.y - 12. }).unwrap();
    s.transform_pen(event(&s, 3, PenPhase::Up, 1.), Point { x: node_point.x + 18., y: node_point.y - 12. }).unwrap();
    s.frame(3, 3).unwrap();
    let warped = s.renderer_mut().transform.clone().unwrap();
    assert_eq!(warped.targets.len(), 5);
    assert!(warped.targets.iter().all(|t| t.transform.placement.mesh.is_some()));

    invoke(&mut s, CommandId::ApplyTransform);
    let plan = match s.engine.backend().snapshot_requests.last().unwrap() {
        layer_render::SnapshotRequest::TransformPixels(plan) => plan.clone(),
        other => panic!("expected TransformPixels, got {other:?}"),
    };
    let plan_targets: Vec<_> = plan.targets.iter().map(|t| t.target).collect();
    assert_eq!(plan_targets, vec![target_a, target_b, target_c, group_mask]);
    assert_eq!(plan.targets[0].scope, layer_core::TransformPixelsScope::Paint { linked_mask: true });
    assert_eq!(plan.targets[3].scope, layer_core::TransformPixelsScope::Mask);
    let output = completed_multibake(&plan);
    s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::TransformPixels(output)));
    s.frame(20, 20).unwrap();
    s.frame(21, 21).unwrap();
    assert!(!s.operation.transforming());
    assert_eq!(s.engine.document().scene().raster(target_untouched), before.scene().raster(target_untouched));
    for target in [target_a, mask_a, target_b, target_c, group_mask] {
        assert_ne!(s.engine.document().scene().raster(target), before.scene().raster(target), "{target:?} transformed");
    }

    let after = s.engine.document().clone();
    invoke(&mut s, CommandId::Undo);
    s.frame(22, 22).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before);
    invoke(&mut s, CommandId::Redo);
    s.frame(23, 23).unwrap();
    assert_live_artwork_eq(s.engine.document(), &after);

    invoke(&mut s, CommandId::ScaleRotate);
    reply_all_bounds(&mut s, &bounds_map);
    invoke(&mut s, CommandId::TransformFree);
    s.set_transform_control("transform_width", 1.1).unwrap();
    invoke(&mut s, CommandId::ApplyTransform);
    let affine_plan = match s.engine.backend().snapshot_requests.last().unwrap() {
        layer_render::SnapshotRequest::TransformPixels(plan) => plan.clone(),
        other => panic!("expected TransformPixels, got {other:?}"),
    };
    s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::TransformPixels(completed_multibake(&affine_plan))));
    s.frame(24, 24).unwrap();
    s.frame(25, 25).unwrap();
    assert!(s.command(CommandId::TransformAgain).enabled);
    invoke(&mut s, CommandId::TransformAgain);
    let again_plan = match s.engine.backend().snapshot_requests.last().unwrap() {
        layer_render::SnapshotRequest::TransformPixels(plan) => plan.clone(),
        other => panic!("expected TransformPixels, got {other:?}"),
    };
    assert_eq!(again_plan.targets.len(), 4);
    s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::TransformPixels(completed_multibake(&again_plan))));
    s.frame(26, 26).unwrap();
    s.frame(27, 27).unwrap();

    s.layer_action(LayerAction::Lock { id: occurrence_token(hidden_b), value: true }).unwrap();
    assert!(!s.command(CommandId::ScaleRotate).enabled);
    assert_eq!(s.transform_refusal().as_deref(), Some("A selected layer is locked"));
    s.layer_action(LayerAction::Lock { id: occurrence_token(hidden_b), value: false }).unwrap();
    s.layer_action(LayerAction::Lock { id: occurrence_token(group), value: true }).unwrap();
    assert_eq!(s.transform_refusal().as_deref(), Some("The active layer is locked"));
}

fn full_revision(extent: [u32; 2], blob: &std::sync::Arc<layer_core::raster::TileBlob>) -> layer_core::raster::RasterRevision {
    use layer_core::raster::{RasterData, RasterPlane, RasterTile, TileKey, TILE_SIZE};
    layer_core::raster::RasterRevision::backed(RasterData {
        tiles: (0..extent[1].div_ceil(TILE_SIZE)).flat_map(|y| (0..extent[0].div_ceil(TILE_SIZE)).map(move |x| [x, y]))
            .map(|coordinate| (TileKey { plane: RasterPlane::Color, coordinate }, RasterTile::backed_shared(blob.clone()))).collect(),
        watercolor: None,
    })
}

fn moving_full_layers(count: usize, budget: &layer_core::MemoryBudget) -> (UiSession<Recorder>, Vec<OccurrenceHandle>, std::sync::Arc<layer_core::raster::TileBlob>) {
    use layer_core::raster::{RasterPlane, TileBlob, TILE_SIZE};
    let doc = Document::new(PortableId::random(), 6000, 4000, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() })
        .with_memory(layer_core::DocumentMemory::new(budget.clone(), None));
    let mut s = launched(UiSession::new(Recorder { tiled_sources: true, ..Default::default() }, doc, [1600, 1000], Platform::Gtk).unwrap());
    s.frame(1, 1).unwrap();
    let descriptor = RasterPlane::Color.descriptor(s.engine.document().composition().color);
    let blob = std::sync::Arc::new(TileBlob::encode(descriptor, &vec![90; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap());
    let mut layers = vec![s.engine.document().working.occurrence.unwrap()];
    for _ in 1..count {
        invoke(&mut s, CommandId::AddLayer);
        layers.push(s.engine.document().working.occurrence.unwrap());
    }
    for &id in &layers {
        let doc = s.engine.document();
        let OccurrenceContent::Paint(handle) = doc.scene().occurrence(id).unwrap().content else { panic!("paint") };
        let mut paint = doc.artwork.paint.get(handle).unwrap().clone();
        paint.raster = full_revision([6000, 4000], &blob);
        s.engine.apply_edit(layer_core::Edit::Paint(RecordChange::replace(&doc.artwork.paint, handle, Some(paint)).unwrap())).unwrap();
    }
    s.refresh_document();
    select_layers(&mut s, &layers);
    open_moved_transform(&mut s, &layers);
    (s, layers, blob)
}

fn open_moved_transform(s: &mut UiSession<Recorder>, layers: &[OccurrenceHandle]) {
    s.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
    let bounds: BTreeMap<_, _> = layers.iter().map(|&id| (s.engine.document().scene().source_target(id).unwrap(), [0., 0., 6000., 4000.])).collect();
    reply_all_bounds(s, &bounds);
    let x = s.transform_controls().into_iter().find(|c| c.id == "transform_x").unwrap().value;
    s.set_transform_control("transform_x", x + 160.5).unwrap();
}

#[test]
fn twelve_full_24_megapixel_layers_transform_within_device_memory_and_undo_in_one_step() {
    use layer_core::raster::{RasterPlane, TileBlob, TILE_SIZE};
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { host_default_bytes: Some(8 << 30), override_bytes: Some(8 << 30), ..Default::default() });
    let (mut s, layers, blob) = moving_full_layers(12, &budget);
    let before = s.engine.document().clone();
    let reserved = budget.snapshot().reserved_bytes;
    invoke(&mut s, CommandId::ApplyTransform);
    assert_eq!(notice_text(&s), None);
    let plan = match s.engine.backend().snapshot_requests.last() {
        Some(layer_render::SnapshotRequest::TransformPixels(plan)) => plan.clone(),
        other => panic!("expected TransformPixels, got {other:?}"),
    };
    assert_eq!(plan.targets.len(), 12);
    let pages: u64 = plan.targets.iter().map(|t| t.extent.iter().map(|v| u64::from(v.div_ceil(TILE_SIZE))).product::<u64>()).sum();
    let color = TileBlob::max_compressed_len(RasterPlane::Color.descriptor(before.composition().color)).unwrap() as u64 + 96;
    assert_eq!(budget.snapshot().reserved_bytes - reserved, pages * color, "plain Paint layers reserve their color plane only");
    let layer_core::Edit::Batch(mut edits) = plan.output.clone() else { panic!("batch") };
    for edit in &mut edits {
        if let layer_core::Edit::Paint(change) = edit {
            let paint = change.value.as_mut().unwrap();
            paint.raster = full_revision(paint.domain, &blob);
        }
    }
    s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::TransformPixels(layer_core::Edit::Batch(edits))));
    s.frame(20, 20).unwrap();
    s.frame(21, 21).unwrap();
    assert_eq!(notice_text(&s), None);
    assert!(!s.operation.transforming());
    assert_eq!(budget.snapshot().reserved_bytes, reserved, "applying releases the output reservation");
    for &id in &layers {
        let target = s.engine.document().scene().source_target(id).unwrap();
        assert_ne!(s.engine.document().scene().raster(target), before.scene().raster(target), "{target:?} transformed");
    }
    invoke(&mut s, CommandId::Undo);
    s.frame(22, 22).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before);
}

#[test]
fn a_layer_transform_beyond_device_memory_is_refused_before_any_pixels_move() {
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { host_default_bytes: Some(64 << 20), override_bytes: Some(64 << 20), ..Default::default() });
    let (mut s, _, _) = moving_full_layers(4, &budget);
    let before = s.engine.document().clone();
    let reserved = budget.snapshot().reserved_bytes;
    s.dispatch_user_action(UiAction::Invoke { command: CommandId::ApplyTransform }).unwrap();
    let refusal = s.localization().text(MessageId::DOCUMENTS_REFUSAL_ADMISSION_BUDGET).to_string();
    assert_eq!(notice_text(&s), Some(refusal.as_str()));
    assert!(s.engine.backend().snapshot_requests.is_empty(), "no pixels are resampled");
    assert!(!s.content_bounds.busy());
    assert_live_artwork_eq(s.engine.document(), &before);
    assert_eq!(budget.snapshot().reserved_bytes, reserved);
}

#[test]
fn cancelled_or_failed_layer_bakes_return_their_memory() {
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { host_default_bytes: Some(8 << 30), override_bytes: Some(8 << 30), ..Default::default() });
    let (mut s, layers, _) = moving_full_layers(2, &budget);
    let before = s.engine.document().clone();
    let reserved = budget.snapshot().reserved_bytes;
    invoke(&mut s, CommandId::ApplyTransform);
    assert!(budget.snapshot().reserved_bytes > reserved);
    invoke(&mut s, CommandId::CancelTransform);
    assert_eq!(budget.snapshot().reserved_bytes, reserved, "cancelling returns the reservation");
    open_moved_transform(&mut s, &layers);
    invoke(&mut s, CommandId::ApplyTransform);
    assert!(budget.snapshot().reserved_bytes > reserved);
    s.engine.backend_mut().snapshot_reply = Some(Err(layer_render::BackendError("The operation stopped")));
    s.frame(20, 20).unwrap();
    s.frame(21, 21).unwrap();
    assert_eq!(budget.snapshot().reserved_bytes, reserved, "a failed bake returns the reservation");
    assert_live_artwork_eq(s.engine.document(), &before);
}

#[test]
fn selection_transform_and_move_drag_on_several_layers_move_outline_once_in_one_step() {
    let mut s = content_session([400, 300]);
    let layer_a = s.engine.document().working.occurrence.unwrap();
    set_paint_pixels(&mut s, layer_a, [0, 0], 11);
    s.layer_action(LayerAction::New { group: true, clipped: false }).unwrap();
    let group = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let layer_b = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(layer_b), parent: Some(occurrence_token(group)), index: 0 }).unwrap();
    set_paint_pixels(&mut s, layer_b, [16, 12], 22);

    let target_a = s.engine.document().scene().source_target(layer_a).unwrap();
    let target_b = s.engine.document().scene().source_target(layer_b).unwrap();

    rectangle_selection(&mut s, [50., 40., 150., 120.]);
    let initial_selection = s.engine.document().working.selection.clone().unwrap();
    select_layers(&mut s, &[layer_a, group]);

    let before_transform = s.engine.document().clone();
    let mut bounds_map = BTreeMap::new();
    bounds_map.insert(target_a, [50., 40., 150., 120.]);
    bounds_map.insert(target_b, [34., 28., 134., 108.]);
    s.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
    reply_all_bounds(&mut s, &bounds_map);
    assert!(s.operation.transforming());
    s.set_transform_control("transform_x", 120.).unwrap();
    s.frame(2, 2).unwrap();
    let preview = s.renderer_mut().transform.clone().unwrap();
    assert_eq!(preview.targets.len(), 2);
    assert_eq!(preview.targets[0].target, target_b);
    assert_eq!(preview.targets[1].target, target_a);
    assert_eq!(preview.targets[0].selection.as_ref(), Some(&initial_selection.translated(Point { x: -16., y: -12. })));
    assert_eq!(preview.targets[1].selection.as_ref(), Some(&initial_selection));

    invoke(&mut s, CommandId::ApplyTransform);
    let ops = &s.engine.backend().pending_operations;
    let before_ops = ops.len();
    s.frame(3, 3).unwrap();
    let expected_selection = initial_selection.translated(Point { x: 20., y: 0. });
    assert_eq!(s.engine.document().working.selection.as_ref(), Some(&expected_selection));
    let committed: Vec<_> = s.engine.backend().pending_operations[before_ops..].iter().map(|(t, _)| *t).collect();
    assert_eq!(committed, vec![target_b, target_a]);
    invoke(&mut s, CommandId::Undo);
    s.frame(4, 4).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before_transform);
    assert_eq!(s.engine.document().working.selection.as_ref(), Some(&initial_selection));

    invoke(&mut s, CommandId::Move);
    s.frame(5, 5).unwrap();
    assert_eq!(
        s.renderer_mut().moving_pixels,
        vec![
            (target_b, initial_selection.translated(Point { x: -16., y: -12. })),
            (target_a, initial_selection.clone()),
        ],
    );
    let before_move = s.engine.document().clone();
    let move_ops = s.engine.backend().pending_operations.len();
    send_surface(&mut s, 1, PenPhase::Down, [80., 70.]);
    reply_all_bounds(&mut s, &bounds_map);
    send_surface(&mut s, 2, PenPhase::Move, [110.4, 82.6]);
    s.frame(5, 5).unwrap();
    let drag_preview = s.renderer_mut().transform.clone().unwrap();
    assert_eq!(drag_preview.targets.len(), 2);
    assert!(drag_preview.moving);
    let expected_shift = ImageTransform {
        placement: layer_core::LayerPlacement { interpolation: Interpolation::Nearest, ..layer_core::LayerPlacement::from_affine(Affine::translation(Point { x: 30., y: 13. })) },
        keep_source: false,
        source_from_owner: None,
        source_base: None,
    };
    assert_eq!(drag_preview.targets[0].transform, expected_shift);
    assert_eq!(drag_preview.targets[1].transform, expected_shift);
    send_surface(&mut s, 3, PenPhase::Up, [110.4, 82.6]);
    s.frame(6, 6).unwrap();
    assert_eq!(s.engine.document().working.selection.as_ref().unwrap().affine, Affine::translation(Point { x: 30., y: 13. }));
    let moved_targets: Vec<_> = s.engine.backend().pending_operations[move_ops..].iter().map(|(t, _)| *t).collect();
    assert_eq!(moved_targets, vec![target_b, target_a]);
    invoke(&mut s, CommandId::Undo);
    s.frame(7, 7).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before_move);
    assert_eq!(s.engine.document().working.selection.as_ref(), Some(&initial_selection));

    invoke(&mut s, CommandId::MoveLeaveCopy);
    let copy_ops = s.engine.backend().pending_operations.len();
    send_surface(&mut s, 4, PenPhase::Down, [80., 70.]);
    send_surface(&mut s, 5, PenPhase::Move, [95., 80.]);
    send_surface(&mut s, 6, PenPhase::Up, [95., 80.]);
    s.frame(8, 8).unwrap();
    let copied = &s.engine.backend().pending_operations[copy_ops..];
    assert_eq!(copied.len(), 2);
    for ((target, op), expected_target) in copied.iter().zip([target_b, target_a]) {
        assert_eq!(*target, expected_target);
        assert!(matches!(&op.kind, RasterOperationKind::Transform(t) if t.keep_source));
    }
    assert_eq!(s.engine.document().working.selection.as_ref().unwrap().affine, Affine::translation(Point { x: 15., y: 10. }));
    invoke(&mut s, CommandId::Undo);
    s.frame(9, 9).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before_move);
}

#[test]
fn clear_selected_clear_outside_and_clear_layer_act_on_every_selected_paint_layer_in_one_step() {
    let mut s = content_session([256, 256]);
    let untouched = s.engine.document().working.occurrence.unwrap();
    set_paint_pixels(&mut s, untouched, [0, 0], 1);
    s.layer_action(LayerAction::New { group: true, clipped: false }).unwrap();
    let group = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let in_group = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(in_group), parent: Some(occurrence_token(group)), index: 0 }).unwrap();
    set_paint_pixels(&mut s, in_group, [0, 0], 2);
    invoke(&mut s, CommandId::AddLayer);
    let top = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(top), parent: None, index: 0 }).unwrap();
    set_paint_pixels(&mut s, top, [0, 0], 3);

    let (t_top, t_group, t_untouched) = (
        s.engine.document().scene().source_target(top).unwrap(),
        s.engine.document().scene().source_target(in_group).unwrap(),
        s.engine.document().scene().source_target(untouched).unwrap(),
    );
    rectangle_selection(&mut s, [20., 20., 80., 80.]);
    select_layers(&mut s, &[top, group]);

    let before = s.engine.document().clone();
    let op_start = s.engine.backend().pending_operations.len();
    invoke(&mut s, CommandId::ClearSelected);
    s.frame(2, 2).unwrap();
    let erased = &s.engine.backend().pending_operations[op_start..];
    assert_eq!(erased.iter().map(|(t, _)| *t).collect::<Vec<_>>(), vec![t_top, t_group]);
    assert!(erased.iter().all(|(_, op)| matches!(op.kind, RasterOperationKind::Erase { alpha_locked: false }) && !op.coverage.selection.as_ref().unwrap().inverted));
    assert!(!erased.iter().any(|(t, _)| *t == t_untouched));
    invoke(&mut s, CommandId::Undo);
    s.frame(3, 3).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before);

    let out_start = s.engine.backend().pending_operations.len();
    invoke(&mut s, CommandId::ClearOutside);
    s.frame(4, 4).unwrap();
    let erased_out = &s.engine.backend().pending_operations[out_start..];
    assert_eq!(erased_out.iter().map(|(t, _)| *t).collect::<Vec<_>>(), vec![t_top, t_group]);
    assert!(erased_out.iter().all(|(_, op)| matches!(op.kind, RasterOperationKind::Erase { alpha_locked: false }) && op.coverage.selection.as_ref().unwrap().inverted));
    assert!(!erased_out.iter().any(|(t, _)| *t == t_untouched));
    invoke(&mut s, CommandId::Undo);
    s.frame(5, 5).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before);

    invoke(&mut s, CommandId::ClearLayer);
    s.frame(6, 6).unwrap();
    assert!(s.engine.document().scene().paint_source(top).unwrap().raster.is_empty());
    assert!(s.engine.document().scene().paint_source(in_group).unwrap().raster.is_empty());
    assert!(!s.engine.document().scene().paint_source(untouched).unwrap().raster.is_empty());
    invoke(&mut s, CommandId::Undo);
    s.frame(7, 7).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before);

    s.layer_action(LayerAction::Clear { id: occurrence_token(top) }).unwrap();
    assert!(s.engine.document().scene().paint_source(top).unwrap().raster.is_empty());
    assert!(s.engine.document().scene().paint_source(in_group).unwrap().raster.is_empty());
    invoke(&mut s, CommandId::Undo);

    s.layer_action(LayerAction::Lock { id: occurrence_token(in_group), value: true }).unwrap();
    for command in [CommandId::ClearSelected, CommandId::ClearOutside, CommandId::ClearLayer] {
        assert!(!s.command(command).enabled, "{command:?} disabled when member locked");
    }
    assert_eq!(s.clear_refusal().as_deref(), Some("The active layer is locked"));
    assert_eq!(s.clear_layer_refusal().as_deref(), Some("The active layer is locked"));
    s.layer_action(LayerAction::Lock { id: occurrence_token(in_group), value: false }).unwrap();

    s.layer_action(LayerAction::AlphaLock { id: occurrence_token(in_group), value: true }).unwrap();
    for command in [CommandId::ClearSelected, CommandId::ClearOutside, CommandId::ClearLayer] {
        assert!(!s.command(command).enabled, "{command:?} disabled when member alpha-locked");
    }
    let expected_alpha = s.localization().text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_ALPHA_LOCK_KEEPS_TRANSPARENCY_UNLOCK_THE_LAYER_FIRST);
    assert_eq!(s.clear_refusal(), Some(expected_alpha.clone()));
    assert_eq!(s.clear_layer_refusal(), Some(expected_alpha));
}

#[test]
fn merge_down_with_multiple_roots_merges_selected_at_topmost_root_with_merge_selected_label() {
    let mut s = content_session([256, 256]);
    let bottom = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let middle = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let top = s.engine.document().working.occurrence.unwrap();
    assert_eq!(s.command(CommandId::MergeDown).label.as_ref(), "Merge Down");

    select_layers(&mut s, &[top, bottom]);
    assert_eq!(s.command(CommandId::MergeDown).label.as_ref(), "Merge Selected");
    assert!(s.command(CommandId::MergeDown).enabled);
    let menu = s.layer_menu_with(occurrence_token(top), false, true).unwrap();
    assert!(menu.sections.iter().flatten().any(|item| item.label == "Merge Selected" && item.enabled));

    let before = s.engine.document().clone();
    invoke(&mut s, CommandId::MergeDown);
    s.frame(2, 2).unwrap();
    let order = s.engine.document().scene().order();
    assert_eq!(order.len(), 2);
    assert_eq!(order[1], middle, "merged layer lands at topmost selected root above Middle");
    assert_eq!(s.engine.document().working.occurrence, Some(order[0]));
    invoke(&mut s, CommandId::Undo);
    s.frame(3, 3).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before);

    s.layer_action(LayerAction::Visibility { id: occurrence_token(bottom), value: false }).unwrap();
    assert!(!s.command(CommandId::MergeDown).enabled);
    s.layer_action(LayerAction::Visibility { id: occurrence_token(bottom), value: true }).unwrap();

    s.layer_action(LayerAction::Clip { id: occurrence_token(top), value: true }).unwrap();
    select_layers(&mut s, &[top, bottom]);
    assert!(!s.command(CommandId::MergeDown).enabled, "splitting a clipping stack is refused");
}

#[test]
fn bulk_lock_opacity_and_blend_apply_to_selected_rows_while_visibility_stays_per_row() {
    let mut s = content_session([256, 256]);
    let outside = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::New { group: true, clipped: false }).unwrap();
    let group = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let layer_b = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let layer_a = s.engine.document().working.occurrence.unwrap();

    select_layers(&mut s, &[layer_a, layer_b, group]);

    let before_lock = s.engine.document().clone();
    s.layer_action(LayerAction::Lock { id: occurrence_token(layer_a), value: true }).unwrap();
    for h in [layer_a, layer_b, group] {
        assert!(s.engine.document().scene().occurrence(h).unwrap().locked);
    }
    assert!(!s.engine.document().scene().occurrence(outside).unwrap().locked);
    invoke(&mut s, CommandId::Undo);
    assert_live_artwork_eq(s.engine.document(), &before_lock);

    s.layer_action(LayerAction::Lock { id: occurrence_token(outside), value: true }).unwrap();
    assert!(s.engine.document().scene().occurrence(outside).unwrap().locked);
    assert!(!s.engine.document().scene().occurrence(layer_a).unwrap().locked);
    invoke(&mut s, CommandId::Undo);

    let before_opacity = s.engine.document().clone();
    s.dispatch(UiAction::SetLayerOpacity { id: Some(occurrence_token(layer_a)), opacity: 0.4 }).unwrap();
    for h in [layer_a, layer_b, group] {
        assert!((s.engine.document().scene().occurrence(h).unwrap().opacity - 0.4).abs() < 1e-6);
    }
    assert!((s.engine.document().scene().occurrence(outside).unwrap().opacity - 1.).abs() < 1e-6);
    invoke(&mut s, CommandId::Undo);
    assert_live_artwork_eq(s.engine.document(), &before_opacity);

    let gesture = |phase, opacity| UiAction::Effect {
        action: EffectAction::Gesture {
            phase,
            action: Box::new(EffectAction::LayerOpacity { layer: occurrence_token(layer_a), opacity }),
        },
    };
    s.dispatch(gesture(ContactPhase::Down, 0.8)).unwrap();
    s.dispatch(gesture(ContactPhase::Move, 0.35)).unwrap();
    for h in [layer_a, layer_b, group] {
        assert!((s.engine.document().scene().occurrence(h).unwrap().opacity - 0.35).abs() < 1e-6);
    }
    s.dispatch(gesture(ContactPhase::Up, 0.35)).unwrap();
    for h in [layer_a, layer_b, group] {
        assert!((s.engine.document().scene().occurrence(h).unwrap().opacity - 0.35).abs() < 1e-6);
    }
    invoke(&mut s, CommandId::Undo);
    assert_live_artwork_eq(s.engine.document(), &before_opacity);

    let before_blend = s.engine.document().clone();
    s.layer_action(LayerAction::Blend { id: occurrence_token(layer_a), value: LayerBlend::Multiply.code() }).unwrap();
    for h in [layer_a, layer_b, group] {
        assert_eq!(s.engine.document().scene().occurrence(h).unwrap().blend, LayerBlend::Multiply);
    }
    assert_eq!(s.engine.document().scene().occurrence(outside).unwrap().blend, LayerBlend::Normal);
    invoke(&mut s, CommandId::Undo);
    assert_live_artwork_eq(s.engine.document(), &before_blend);

    s.layer_action(LayerAction::Blend { id: occurrence_token(outside), value: LayerBlend::Screen.code() }).unwrap();
    assert_eq!(s.engine.document().scene().occurrence(outside).unwrap().blend, LayerBlend::Screen);
    assert_eq!(s.engine.document().scene().occurrence(layer_a).unwrap().blend, LayerBlend::Normal);
    invoke(&mut s, CommandId::Undo);

    s.layer_action(LayerAction::Blend { id: occurrence_token(group), value: LayerBlend::Multiply.code() }).unwrap();
    s.layer_action(LayerAction::Blend { id: occurrence_token(layer_a), value: LayerBlend::PassThrough.code() }).unwrap();
    assert_eq!(s.engine.document().scene().occurrence(group).unwrap().blend, LayerBlend::PassThrough);
    assert_eq!(s.engine.document().scene().occurrence(layer_a).unwrap().blend, LayerBlend::Multiply);
    assert_eq!(s.engine.document().scene().occurrence(layer_b).unwrap().blend, LayerBlend::Multiply);
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Undo);

    invoke(&mut s, CommandId::NewSelectionLayer);
    let sel_layer = s.engine.document().working.occurrence.unwrap();
    select_layers(&mut s, &[layer_a, sel_layer]);
    s.layer_action(LayerAction::Blend { id: occurrence_token(sel_layer), value: LayerBlend::Screen.code() }).unwrap();
    assert_eq!(s.engine.document().scene().occurrence(layer_a).unwrap().blend, LayerBlend::Screen);
    s.dispatch(UiAction::SetLayerOpacity { id: Some(occurrence_token(sel_layer)), opacity: 0.5 }).unwrap();
    assert!((s.engine.document().scene().occurrence(layer_a).unwrap().opacity - 0.5).abs() < 1e-6);
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Undo);
    select_layers(&mut s, &[layer_a, layer_b, group]);

    s.layer_action(LayerAction::Visibility { id: occurrence_token(layer_a), value: false }).unwrap();
    assert!(!s.engine.document().scene().occurrence(layer_a).unwrap().visible);
    assert!(s.engine.document().scene().occurrence(layer_b).unwrap().visible);
    assert!(s.engine.document().scene().occurrence(group).unwrap().visible);
}

#[test]
fn selection_this_layer_samples_active_group_members() {
    let mut s = content_session([256, 256]);
    let outside = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::New { group: true, clipped: false }).unwrap();
    let group = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let child_a = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(child_a), parent: Some(occurrence_token(group)), index: 0 }).unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let child_b = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(child_b), parent: Some(occurrence_token(group)), index: 0 }).unwrap();

    invoke(&mut s, CommandId::ColorSelect);
    invoke(&mut s, CommandId::SelectionEditing);
    layer(&mut s, LayerAction::Select { id: occurrence_token(group), mask: false });
    let prep = s.renderer_mut().region_preparation.clone().expect("non-empty group prepares region sampling");
    let layer_render::RegionSource::Scene { scope: SceneScope::Members(members), .. } = prep.source else {
        panic!("expected SceneScope::Members, got {:?}", prep.source);
    };
    assert!(members.contains(&group) && members.contains(&child_a) && members.contains(&child_b));
    assert!(!members.contains(&outside));

    layer(&mut s, LayerAction::Visibility { id: occurrence_token(group), value: false });
    let hidden_prep = s.renderer_mut().region_preparation.clone().expect("hidden group still samples its members");
    let layer_render::RegionSource::Scene { snapshot, scope: SceneScope::Members(members) } = hidden_prep.source else {
        panic!("expected SceneScope::Members");
    };
    assert!(members.contains(&child_a) && members.contains(&child_b));
    assert!(snapshot.view().occurrence(group).unwrap().visible);
}

#[test]
fn all_object_transform_and_mixed_selection_refusal_and_move_without_selection() {
    let mut s = content_session([400, 300]);
    let paint = s.engine.document().working.occurrence.unwrap();
    set_paint_pixels(&mut s, paint, [0, 0], 5);

    let source = || layer_core::color::source::rgba8_source([64, 64], |_, _| [200, 100, 50, 255]);
    s.place_layer_sources(vec![("Obj1".into(), std::sync::Arc::unwrap_or_clone(source()))], Some(Point { x: 100., y: 100. }), None).unwrap();
    invoke(&mut s, CommandId::ApplyTransform);
    let obj1 = s.engine.document().working.occurrence.unwrap();

    s.place_layer_sources(vec![("Obj2".into(), std::sync::Arc::unwrap_or_clone(source()))], Some(Point { x: 200., y: 120. }), None).unwrap();
    invoke(&mut s, CommandId::ApplyTransform);
    let obj2 = s.engine.document().working.occurrence.unwrap();

    select_layers(&mut s, &[obj1, obj2]);
    assert!(s.command(CommandId::ScaleRotate).enabled, "all-Object selection keeps object transform path");

    let expected_refusal = s.localization().text(MessageId::COMMANDS_TRANSFORM_GROUPS_MOVE_ONLY);
    select_layers(&mut s, &[paint, obj1]);
    assert!(!s.command(CommandId::ScaleRotate).enabled);
    assert_eq!(s.transform_refusal(), Some(expected_refusal.clone()));

    let before_move = s.engine.document().clone();
    let obj1_before = before_move.scene().occurrence(obj1).unwrap().offset;
    invoke(&mut s, CommandId::Move);
    send_surface(&mut s, 1, PenPhase::Down, [100., 100.]);
    send_surface(&mut s, 2, PenPhase::Move, [130., 115.]);
    send_surface(&mut s, 3, PenPhase::Up, [130., 115.]);
    s.frame(5, 5).unwrap();
    let paint_after = s.engine.document().scene().occurrence(paint).unwrap().offset;
    assert_eq!([paint_after[0].rem_euclid(256), paint_after[1].rem_euclid(256)], [30, 15]);
    assert_eq!(s.engine.document().scene().occurrence(obj1).unwrap().offset, [obj1_before[0] + 30, obj1_before[1] + 15]);
    invoke(&mut s, CommandId::Undo);
    assert_live_artwork_eq(s.engine.document(), &before_move);

    s.layer_action(LayerAction::NewVector).unwrap();
    let vector = s.engine.document().working.occurrence.unwrap();
    select_layers(&mut s, &[paint, vector]);
    assert!(!s.command(CommandId::ScaleRotate).enabled);
    assert_eq!(s.transform_refusal(), Some(expected_refusal.clone()));

    s.layer_action(LayerAction::New { group: true, clipped: false }).unwrap();
    let mixed_group = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(vector), parent: Some(occurrence_token(mixed_group)), index: 0 }).unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let paint_in_group = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(paint_in_group), parent: Some(occurrence_token(mixed_group)), index: 0 }).unwrap();
    select_layers(&mut s, &[mixed_group]);
    assert!(!s.command(CommandId::ScaleRotate).enabled);
    assert_eq!(s.transform_refusal(), Some(expected_refusal.clone()));

    invoke(&mut s, CommandId::NewSelectionLayer);
    let sel_layer = s.engine.document().working.occurrence.unwrap();
    select_layers(&mut s, &[paint, sel_layer]);
    assert!(!s.command(CommandId::ScaleRotate).enabled);
    assert_eq!(s.transform_refusal(), Some(expected_refusal.clone()));

    s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "gaussian_blur".into() } }).unwrap();
    let effect_layer = s.engine.document().working.occurrence.unwrap();
    select_layers(&mut s, &[paint, effect_layer]);
    assert!(!s.command(CommandId::ScaleRotate).enabled);
    assert_eq!(s.transform_refusal(), Some(expected_refusal));
}

#[test]
fn group_with_adjustment_layer_transforms_and_clears_paint_leaves_while_keeping_adjustment_in_place() {
    let mut s = content_session([400, 300]);
    let untouched = s.engine.document().working.occurrence.unwrap();
    set_paint_pixels(&mut s, untouched, [0, 0], 1);

    s.layer_action(LayerAction::New { group: true, clipped: false }).unwrap();
    let group = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::AddLayer);
    let paint = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(paint), parent: Some(occurrence_token(group)), index: 0 }).unwrap();
    set_paint_pixels(&mut s, paint, [12, 8], 2);

    s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }).unwrap();
    let curves = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(curves), parent: Some(occurrence_token(group)), index: 0 }).unwrap();

    let paint_target = s.engine.document().scene().source_target(paint).unwrap();
    let untouched_target = s.engine.document().scene().source_target(untouched).unwrap();
    select_layers(&mut s, &[group]);
    assert!(s.command(CommandId::ScaleRotate).enabled);
    assert_eq!(s.transform_refusal(), None);

    let before_transform = s.engine.document().clone();
    let mut bounds_map = BTreeMap::new();
    bounds_map.insert(paint_target, [20., 20., 120., 100.]);
    s.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
    reply_all_bounds(&mut s, &bounds_map);
    assert!(s.operation.transforming());
    s.set_transform_control("transform_angle", 0.2).unwrap();
    s.frame(2, 2).unwrap();
    let preview = s.renderer_mut().transform.clone().unwrap();
    assert_eq!(preview.targets.len(), 1);
    assert_eq!(preview.targets[0].target, paint_target);

    invoke(&mut s, CommandId::ApplyTransform);
    let plan = match s.engine.backend().snapshot_requests.last().unwrap() {
        layer_render::SnapshotRequest::TransformPixels(plan) => plan.clone(),
        other => panic!("expected TransformPixels, got {other:?}"),
    };
    assert_eq!(plan.targets.len(), 1);
    assert_eq!(plan.targets[0].target, paint_target);
    let output = completed_multibake(&plan);
    s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::TransformPixels(output)));
    s.frame(3, 3).unwrap();
    s.frame(4, 4).unwrap();
    assert!(!s.operation.transforming());
    assert_ne!(s.engine.document().scene().raster(paint_target), before_transform.scene().raster(paint_target));
    assert_eq!(s.engine.document().scene().raster(untouched_target), before_transform.scene().raster(untouched_target));
    assert_eq!(s.engine.document().scene().parent(curves), Some(group));
    assert_eq!(s.engine.document().scene().occurrence(curves), before_transform.scene().occurrence(curves));
    invoke(&mut s, CommandId::Undo);
    s.frame(5, 5).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before_transform);

    rectangle_selection(&mut s, [30., 30., 90., 90.]);
    let ops_before = s.engine.backend().pending_operations.len();
    invoke(&mut s, CommandId::ClearSelected);
    s.frame(6, 6).unwrap();
    let cleared: Vec<_> = s.engine.backend().pending_operations[ops_before..].iter().map(|(t, _)| *t).collect();
    assert_eq!(cleared, vec![paint_target]);
    assert_eq!(s.engine.document().scene().parent(curves), Some(group));
    invoke(&mut s, CommandId::Undo);

    invoke(&mut s, CommandId::Deselect);
    let before_clear = s.engine.document().clone();
    invoke(&mut s, CommandId::ClearLayer);
    s.frame(7, 7).unwrap();
    assert!(s.engine.document().scene().paint_source(paint).unwrap().raster.is_empty());
    assert!(!s.engine.document().scene().paint_source(untouched).unwrap().raster.is_empty());
    assert_eq!(s.engine.document().scene().parent(curves), Some(group));
    invoke(&mut s, CommandId::Undo);
    assert_live_artwork_eq(s.engine.document(), &before_clear);

    s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "solid_color".into() } }).unwrap();
    let generator = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(generator), parent: Some(occurrence_token(group)), index: 0 }).unwrap();
    select_layers(&mut s, &[group]);
    assert!(!s.command(CommandId::ScaleRotate).enabled);
    assert_eq!(s.transform_refusal(), Some(s.localization().text(MessageId::COMMANDS_TRANSFORM_GROUPS_MOVE_ONLY)));
}

#[test]
fn top_level_clear_layer_acts_on_checked_rows_when_active_row_is_unchecked_and_publishes_damage() {
    let mut s = content_session([400, 300]);
    let blue = s.engine.document().working.occurrence.unwrap();
    set_paint_pixels(&mut s, blue, [0, 0], 1);
    invoke(&mut s, CommandId::AddLayer);
    let yellow = s.engine.document().working.occurrence.unwrap();
    set_paint_pixels(&mut s, yellow, [0, 0], 2);
    invoke(&mut s, CommandId::AddLayer);
    let green = s.engine.document().working.occurrence.unwrap();
    set_paint_pixels(&mut s, green, [0, 0], 3);
    invoke(&mut s, CommandId::AddLayer);
    let red = s.engine.document().working.occurrence.unwrap();
    set_paint_pixels(&mut s, red, [0, 0], 4);

    layer(&mut s, LayerAction::Select { id: occurrence_token(blue), mask: false });
    layer(&mut s, LayerAction::ToggleSelection { id: occurrence_token(blue) });
    for row in [red, green, yellow] {
        layer(&mut s, LayerAction::ToggleSelection { id: occurrence_token(row) });
    }
    assert_eq!(s.engine.document().working.occurrence, Some(blue));
    assert!(!s.selected_layers().contains(&blue));
    assert_eq!(s.selected_layers().len(), 3);

    let clear_label = CommandId::ClearLayer.localized_label(s.localization());
    let find_clear = |menu: ContextMenu| {
        menu.sections.into_iter().flatten()
            .find(|item| item.label == clear_label.as_ref())
            .expect("Clear Entire Layer menu item")
    };
    let top_clear = find_clear(s.application_menu(ApplicationMenu::Layer));
    assert!(top_clear.enabled);
    assert_eq!(top_clear.action.as_ref().map(UiAction::unscoped), Some(&UiAction::Invoke { command: CommandId::ClearLayer }));

    let paint_rev = |s: &UiSession<Recorder>, id: OccurrenceHandle| {
        s.state.layers.iter().find(|row| row.id == occurrence_token(id)).unwrap().paint_revision
    };
    let before_revs = [blue, yellow, green, red].map(|h| paint_rev(&s, h));
    let before = s.engine.document().clone();
    let change = s.dispatch(top_clear.action.unwrap()).unwrap();
    assert_ne!(change.regions & regions::DOCUMENT, 0);
    assert!(change.canvas_wake);
    s.frame(10, 10).unwrap();

    assert!(!s.engine.document().scene().paint_source(blue).unwrap().raster.is_empty(), "unchecked active row stays intact");
    for cleared in [yellow, green, red] {
        assert!(s.engine.document().scene().paint_source(cleared).unwrap().raster.is_empty(), "checked row {cleared:?} cleared");
    }
    assert_eq!(paint_rev(&s, blue), before_revs[0]);
    for (index, cleared) in [yellow, green, red].into_iter().enumerate() {
        assert_ne!(paint_rev(&s, cleared), before_revs[index + 1], "cleared row publishes a new paint_revision");
    }

    invoke(&mut s, CommandId::Undo);
    assert_live_artwork_eq(s.engine.document(), &before);

    let blue_row_clear = find_clear(s.layer_menu(occurrence_token(blue), false).unwrap());
    assert_eq!(blue_row_clear.action.as_ref().map(UiAction::unscoped), Some(&UiAction::Layer { action: LayerAction::Clear { id: occurrence_token(blue) } }));
    s.dispatch(blue_row_clear.action.unwrap()).unwrap();
    assert!(s.engine.document().scene().paint_source(blue).unwrap().raster.is_empty(), "row context menu keeps the row rule for unchecked Blue");
    for kept in [yellow, green, red] {
        assert!(!s.engine.document().scene().paint_source(kept).unwrap().raster.is_empty());
    }
    invoke(&mut s, CommandId::Undo);

    let red_row_clear = find_clear(s.layer_menu(occurrence_token(red), false).unwrap());
    s.dispatch(red_row_clear.action.unwrap()).unwrap();
    assert!(!s.engine.document().scene().paint_source(blue).unwrap().raster.is_empty());
    for cleared in [yellow, green, red] {
        assert!(s.engine.document().scene().paint_source(cleared).unwrap().raster.is_empty());
    }
    invoke(&mut s, CommandId::Undo);

    layer(&mut s, LayerAction::ToggleSelection { id: occurrence_token(green) });
    layer(&mut s, LayerAction::ToggleSelection { id: occurrence_token(yellow) });
    assert_eq!(s.engine.document().working.occurrence, Some(blue));
    assert_eq!(s.selected_layers().iter().copied().collect::<Vec<_>>(), vec![red]);
    invoke(&mut s, CommandId::ClearLayer);
    assert!(!s.engine.document().scene().paint_source(blue).unwrap().raster.is_empty(), "single checked row clears that row, not unchecked active Blue");
    assert!(s.engine.document().scene().paint_source(red).unwrap().raster.is_empty());
}

#[test]
fn aligned_two_layer_flip_horizontal_keeps_preview_targets_and_commits_cleanly() {
    let mut s = content_session([800, 600]);
    let first = s.engine.document().working.occurrence.unwrap();
    set_paint_pixels(&mut s, first, [0, 0], 11);
    invoke(&mut s, CommandId::AddLayer);
    let second = s.engine.document().working.occurrence.unwrap();
    set_paint_pixels(&mut s, second, [0, 0], 22);

    let first_target = s.engine.document().scene().source_target(first).unwrap();
    let second_target = s.engine.document().scene().source_target(second).unwrap();
    select_layers(&mut s, &[first, second]);

    let mut bounds_map = BTreeMap::new();
    bounds_map.insert(first_target, [100., 140., 190., 240.]);
    bounds_map.insert(second_target, [215., 140., 305., 240.]);
    invoke(&mut s, CommandId::ScaleRotate);
    reply_all_bounds(&mut s, &bounds_map);
    assert!(s.operation.transforming());

    for (id, value) in [("transform_width", 1.1), ("transform_angle", 0.18), ("transform_skew", 0.12)] {
        s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
    }
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    assert!(s.operation.transforming());
    assert!(s.command(CommandId::ApplyTransform).enabled);
    s.frame(10, 10).unwrap();
    let preview = s.renderer_mut().transform.clone().expect("multi-target flip preview");
    let targets: Vec<_> = preview.targets.iter().map(|entry| entry.target).collect();
    assert_eq!(targets.len(), 2);
    assert!(targets.contains(&first_target) && targets.contains(&second_target));

    invoke(&mut s, CommandId::ApplyTransform);
    let plan = match s.engine.backend().snapshot_requests.last().unwrap() {
        layer_render::SnapshotRequest::TransformPixels(plan) => plan.clone(),
        other => panic!("expected TransformPixels, got {other:?}"),
    };
    assert_eq!(plan.targets.len(), 2);
    let output = completed_multibake(&plan);
    s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::TransformPixels(output)));
    s.frame(11, 11).unwrap();
    s.frame(12, 12).unwrap();
    assert!(!s.operation.transforming());
}

#[test]
fn clock_owner_8d_moving_warp_does_not_resend_region_preparation_on_time_ticks() {
    let mut s = content_session([64, 64]);
    let paint = s.engine.document().working.occurrence.unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "domain_warp".into() } }).unwrap();
    let warp = s.engine.document().working.occurrence.unwrap();
    let warp_h = s.engine.document().scene().effect_handle(warp).unwrap();
    let warp_tok = occurrence_token(warp);
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: warp_tok, key: "animate".into(), value: layer_core::EffectValue::Toggle(true) } }).unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: warp_tok, key: "time".into(), value: layer_core::EffectValue::Number(0.) } }).unwrap();
    s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: warp_tok, key: "speed".into(), value: layer_core::EffectValue::Number(1.) } }).unwrap();

    invoke(&mut s, CommandId::ColorSelect);
    s.frame(1_000_000_000, 1_000_000_000).unwrap();
    s.prepare_region_tools();
    assert!(s.renderer_mut().region_preparation.is_some());
    let sends = s.renderer_mut().region_preparation_sends;
    let prep = s.renderer_mut().region_preparation.clone();
    let phase_at_1s = s.engine.evaluation_context(&s.engine.document().artwork).phases[0].1;
    for ts in [2_000_000_000u64, 3_000_000_000, 4_000_000_000] {
        s.frame(ts, ts).unwrap();
        s.prepare_region_tools();
        assert_eq!(s.renderer_mut().region_preparation_sends, sends);
        assert_eq!(s.renderer_mut().region_preparation, prep);
    }
    assert_eq!(s.engine.evaluation_context(&s.engine.document().artwork).phases.as_slice(), &[(warp_h, phase_at_1s + 3.)]);

    s.layer_action(LayerAction::New { group: true, clipped: false }).unwrap();
    let group = s.engine.document().working.occurrence.unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(paint), parent: Some(occurrence_token(group)), index: 0 }).unwrap();
    s.layer_action(LayerAction::Reparent { id: occurrence_token(warp), parent: Some(occurrence_token(group)), index: 0 }).unwrap();
    invoke(&mut s, CommandId::SelectionEditing);
    layer(&mut s, LayerAction::Select { id: occurrence_token(group), mask: false });
    s.frame(4_000_000_000, 4_000_000_000).unwrap();
    s.prepare_region_tools();
    assert!(matches!(
        s.renderer_mut().region_preparation.as_ref().map(|p| &p.source),
        Some(layer_render::RegionSource::Scene { scope: SceneScope::Members(_), .. })
    ));
    let group_sends = s.renderer_mut().region_preparation_sends;
    let group_prep = s.renderer_mut().region_preparation.clone();
    for ts in [5_000_000_000u64, 6_000_000_000, 7_000_000_000] {
        s.frame(ts, ts).unwrap();
        s.prepare_region_tools();
        assert_eq!(s.renderer_mut().region_preparation_sends, group_sends);
        assert_eq!(s.renderer_mut().region_preparation, group_prep);
    }
    assert_eq!(s.engine.evaluation_context(&s.engine.document().artwork).phases.as_slice(), &[(warp_h, phase_at_1s + 6.)]);
}
