fn transformed_document(linked: bool) -> Document {
    let mut doc = fixture::document([128, 96], &["Ink"]);
    let owner = fixture::id(&doc, "Ink");
    let color = doc.composition().color;
    let p = fixture::paint_mut(&mut doc, "Ink");
    p.base = Some(PaintBase::new(Arc::new(photo_source([24, 12])).into()));
    p.domain = [768, 512];
    let mut data = raster(RasterPlane::Color, color, &[[0, 0], [1, 0]]).wait_data().unwrap().as_ref().clone();
    let plane = RasterPlane::WatercolorWetness;
    data.tiles.insert(TileKey { plane, coordinate: [1, 0] }, tile(plane, color, 7));
    fixture::paint_mut(&mut doc, "Ink").raster = RasterRevision::backed(data);
    fixture::occurrence_mut(&mut doc, "Ink").offset = [-40, 10];
    let h = fixture::add_mask(&mut doc, owner, [768, 512], [30, -25]);
    doc.artwork.occurrences.get_mut(owner).unwrap().mask.as_mut().unwrap().linked = linked;
    let c = doc.artwork.coverage.get_mut(h).unwrap();
    c.raster = raster(RasterPlane::Mask, color, &[[0, 0], [2, 1]]);
    doc
}
fn stretch() -> LayerPlacement { LayerPlacement::from_affine(Affine([2., 0., 0., 3., 0., 0.])) }
#[test]
fn layer_transform_plan_needs_a_perspective_valid_only_over_the_content_it_moves() {
    let horizon = LayerPlacement::from_projective(Projective([1., 0., 0., 0., 1., 0., -1. / 300., 0., 1.]));
    let stroke = Rect { min: Point { x: 100., y: 20. }, max: Point { x: 160., y: 60. } };
    for linked in [false, true] {
        let doc = transformed_document(linked);
        let target = fixture::target(&doc, "Ink");
        assert!(doc.layer_transform_plan(target, &horizon, None, Default::default()).is_err(), "the whole layer reaches the horizon");
        let plan = doc.layer_transform_plan(target, &horizon, Some(stroke), Default::default()).unwrap();
        let entry = &plan.targets[0];
        for corner in stroke.corners() {
            let placed = entry.geometry.map(corner).unwrap();
            assert!(placed.x >= 0. && placed.y >= 0. && placed.x <= entry.extent[0] as f32 && placed.y <= entry.extent[1] as f32,
                "{corner:?} lands at {placed:?} inside {:?}", entry.extent);
        }
    }
}
#[test]
fn transforms_whose_pixels_read_past_one_pass_are_refused_before_they_change_the_document() {
    let content = Rect::from_extent([2048, 2048]);
    let corner = |at: [f32; 2]| Projective::rect_to_quad(content, [at, [2048., 0.], [2048., 2048.], [0., 2048.]].map(|[x, y]| Point { x, y })).unwrap();
    let (collapsed, mild) = (corner([1021.5251, 1021.5251]), corner([400., 300.]));
    let mut doc = fixture::document([2048, 2048], &["Ink"]);
    let color = doc.composition().color;
    fixture::paint_mut(&mut doc, "Ink").raster = raster(RasterPlane::Color, color, &[[0, 0], [7, 7]]);
    let target = fixture::target(&doc, "Ink");
    let refused = doc.layer_transform_plan(target, &LayerPlacement::from_projective(collapsed), Some(content), Default::default());
    assert_eq!(refused.err().as_deref(), Some(crate::affine::TOO_SQUEEZED));
    doc.layer_transform_plan(target, &LayerPlacement::from_projective(mild), Some(content), Default::default()).unwrap();
    let selection = Selection::polygon(content.corners().to_vec()).unwrap();
    for (map, fits) in [(collapsed, false), (mild, true), (Projective::from_affine(Affine([1. / 600., 0., 0., 1. / 600., 0., 0.])), false)] {
        let mut operation = RasterOperation { placement: Affine::IDENTITY, coverage: CoverageSnapshot::reveal_all(CoverageHandle::from_index(3), [2048, 2048], [0; 2]),
            kind: RasterOperationKind::Transform(ImageTransform { placement: LayerPlacement::from_projective(map), ..Default::default() }) };
        operation.coverage.source.default_coverage = 0.;
        operation.coverage.selection = Some(selection.clone());
        assert_eq!(operation.validate([2048, 2048]).is_ok(), fits, "{map:?}");
        let SourceTarget::Paint(handle) = target else { unreachable!() };
        let mut paint = doc.artwork.paint.get(handle).unwrap().clone();
        Arc::make_mut(&mut paint.operations).push(operation);
        let mut candidate = doc.clone();
        let edit = Edit::Paint(RecordChange::replace(&doc.artwork.paint, handle, Some(paint)).unwrap());
        assert_eq!(candidate.apply(edit).is_ok(), fits, "{map:?}");
        if !fits { assert_eq!(candidate.revision, doc.revision); }
    }
}
#[test]
fn layer_transform_plan_freezes_raw_planes_and_preserves_unlinked_mask_identity() {
    for linked in [false, true] {
        let doc = transformed_document(linked);
        let before = doc.clone();
        let target = fixture::target(&doc, "Ink");
        let owner = fixture::id(&doc, "Ink");
        let old = fixture::occurrence(&doc, "Ink");
        let mask = old.mask.as_ref().unwrap();
        let plan = doc.layer_transform_plan(target, &stretch(), None, Default::default()).unwrap();
        let entry = &plan.targets[0];
        assert_eq!(doc, before);
        assert_eq!(matches!(entry.scope, TransformPixelsScope::Paint { linked_mask: true }), linked);
        assert_eq!(entry.geometry.placement.interpolation, Interpolation::Linear);
        let frozen = plan.scene.view().paint_source(owner).unwrap();
        assert!(Arc::ptr_eq(frozen.base.as_ref().unwrap().image.storage(), fixture::paint(&doc, "Ink").base.as_ref().unwrap().image.storage()));
        assert_eq!(frozen.raster, fixture::paint(&doc, "Ink").raster);
        assert_eq!(plan.scene.artwork.coverage.get(mask.source).unwrap().raster, doc.artwork.coverage.get(mask.source).unwrap().raster);
        let mut after = doc.clone();
        after.apply(plan.output.clone()).unwrap();
        let output = fixture::occurrence(&after, "Ink");
        let p = fixture::paint(&after, "Ink");
        assert_eq!(output.offset, entry.origin);
        assert!(p.base.is_none());
        assert!(p.raster.wait_data().unwrap().tiles.is_empty());
        for point in [Point { x: 0., y: 0. }, Point { x: 7., y: 5. }] {
            let placed = entry.geometry.map(point).unwrap();
            let expected = Affine([2., 0., 0., 3., (-40 - entry.origin[0]) as f32, (10 - entry.origin[1]) as f32]).map(point);
            assert!((placed.x - expected.x).abs() < 0.001 && (placed.y - expected.y).abs() < 0.001);
        }
        if linked {
            let mask = output.mask.as_ref().unwrap();
            let c = after.artwork.coverage.get(mask.source).unwrap();
            assert_eq!(mask.offset, [0, 0]);
            assert!(c.raster.wait_data().unwrap().tiles.is_empty());
        } else {
            assert_eq!(output.mask, old.mask);
            assert_eq!(after.artwork.coverage.get(mask.source), doc.artwork.coverage.get(mask.source));
        }
        assert_eq!(plan.scene.artwork, doc.artwork);
    }
}
#[test]
fn layer_transform_plan_admission_failure_never_changes_source_raster_or_mask() {
    let doc = transformed_document(true);
    let before = doc.clone();
    for limit in [
        ProjectLimits { dimension: 32, ..Default::default() },
        ProjectLimits { raster_bytes: 1, ..Default::default() },
    ] {
        assert!(doc.layer_transform_plan(fixture::target(&doc, "Ink"), &stretch(), None, limit).is_err());
        assert_eq!(doc, before);
    }
}
#[test]
fn layer_transform_plan_refuses_locked_pending_and_nonpaint_targets() {
    let mut doc = transformed_document(true);
    let target = fixture::target(&doc, "Ink");
    fixture::occurrence_mut(&mut doc, "Ink").locked = true;
    assert!(doc.layer_transform_plan(target, &stretch(), None, Default::default()).is_err());
    assert_eq!(doc.layer_transform_refusal(SourceTarget::Paint(PaintHandle::INVALID)), Some(TransformPixelsRefusal::Target));
    fixture::occurrence_mut(&mut doc, "Ink").locked = false;
    let coverage = CoverageSnapshot::reveal_all(doc.artwork.coverage.next_handle(), [768, 512], [0; 2]);
    Arc::make_mut(&mut fixture::paint_mut(&mut doc, "Ink").operations).push(RasterOperation { placement: Affine::IDENTITY, coverage, kind: RasterOperationKind::Erase { alpha_locked: false } });
    assert_eq!(doc.layer_transform_refusal(target), Some(TransformPixelsRefusal::Pending));
    let fill = fixture::id(&doc, "Paper");
    assert!(doc.scene().effect(fill).is_some_and(|effect| effect.constant_color().is_some()));
    assert_eq!(doc.scene().source_target(fill), None);
}
#[test]
fn layer_transform_plan_keeps_nested_color_and_linked_mask_in_one_world_frame() {
    let mut doc = transformed_document(true);
    let owner = fixture::id(&doc, "Ink");
    let target = fixture::target(&doc, "Ink");
    let mask = SourceTarget::Coverage(fixture::occurrence(&doc, "Ink").mask.as_ref().unwrap().source);
    fixture::insert_paint(&mut doc, "Group", 0, None);
    let group = fixture::nest(&mut doc, "Group", &["Ink"]);
    fixture::occurrence_mut(&mut doc, "Group").offset = [25, 35];
    fixture::occurrence_mut(&mut doc, "Ink").offset = [7, 9];
    let before = doc.clone();
    let plan = doc.layer_transform_plan(target, &stretch(), None, Default::default()).unwrap();
    let entry = &plan.targets[0];
    let mut after = doc.clone();
    after.apply(plan.output.clone()).unwrap();
    assert_eq!(after.scene().layer_origin(Some(owner)), entry.origin);
    assert_eq!(after.scene().target_origin(mask), after.scene().target_origin(target));
    assert_eq!(after.scene().occurrence(owner).unwrap().offset, offsets::checked_sub(entry.origin, [25, 35]).unwrap());
    assert_eq!(after.scene().parent(owner), Some(group));
    assert_eq!(plan.scene.view().parent(owner), Some(group));
    assert_eq!(doc, before);
}
#[test]
fn scalar_mask_plan_keeps_owner_paint_and_moves_only_the_mask_origin() {
    for linked in [false, true] {
        let mut doc = transformed_document(linked);
        fixture::paint_mut(&mut doc, "Ink").raster = Default::default();
        let mask = fixture::occurrence(&doc, "Ink").mask.clone().unwrap();
        let target = SourceTarget::Coverage(mask.source);
        let use_ = fixture::occurrence_mut(&mut doc, "Ink").mask.as_mut().unwrap();
        use_.inverted = true;
        use_.enabled = false;
        let original = fixture::occurrence(&doc, "Ink").clone();
        let plan = doc.layer_transform_plan(target, &stretch(), None, Default::default()).unwrap();
        let entry = &plan.targets[0];
        assert_eq!(entry.scope, TransformPixelsScope::Mask);
        let mut after = doc.clone();
        after.apply(plan.output.clone()).unwrap();
        let output = fixture::occurrence(&after, "Ink");
        assert_eq!(output.offset, original.offset);
        assert!(output.mask.as_ref().unwrap().inverted && !output.mask.as_ref().unwrap().enabled);
        assert_eq!(after.scene().target_origin(target), entry.origin);
        assert_eq!(fixture::paint(&after, "Ink"), fixture::paint(&doc, "Ink"));
    }
}
#[test]
fn layer_transforms_plan_conjugates_multiple_layers_linked_masks_and_group_masks_in_one_world_frame() {
    let mut doc = transformed_document(true);
    fixture::insert_paint(&mut doc, "Second", 0, None);
    let second_owner = fixture::id(&doc, "Second");
    fixture::occurrence_mut(&mut doc, "Second").offset = [18, -12];
    let second_mask = fixture::add_mask(&mut doc, second_owner, [256, 256], [9, -6]);
    doc.artwork.occurrences.get_mut(second_owner).unwrap().mask.as_mut().unwrap().linked = true;
    fixture::insert_paint(&mut doc, "Group", 0, None);
    let group = fixture::nest(&mut doc, "Group", &["Second"]);
    fixture::occurrence_mut(&mut doc, "Group").offset = [10, 20];
    let group_mask = fixture::add_mask(&mut doc, group, [256, 256], [5, 7]);
    doc.artwork.occurrences.get_mut(group).unwrap().mask.as_mut().unwrap().linked = true;
    let first = fixture::target(&doc, "Ink");
    let second = fixture::target(&doc, "Second");
    let group_mask_target = SourceTarget::Coverage(group_mask);
    let second_mask_target = SourceTarget::Coverage(second_mask);
    let mesh = MeshMap::identity(Rect::from_extent([200, 200]), [2, 2]).unwrap();
    let moved = mesh.move_nodes(&std::collections::BTreeSet::from([4]), Point { x: 14., y: -9. }).unwrap();
    let placement = LayerPlacement { mesh: Some(Arc::new(moved)), ..LayerPlacement::from_affine(Affine::translation(Point { x: 12., y: -5. })) };
    let plan = doc.layer_transforms_plan(&[first, second, group_mask_target], &placement, None, Default::default()).unwrap();
    assert_eq!(plan.targets.len(), 3);
    let scene = plan.scene.view();
    let first_origin = offsets::point(scene.target_offset(first));
    let sample_world = Point { x: 30., y: 25. };
    let expected_world = {
        let p0 = Point { x: sample_world.x - first_origin.x, y: sample_world.y - first_origin.y };
        let q0 = plan.targets[0].geometry.map(p0).unwrap();
        let out0 = offsets::point(plan.targets[0].origin);
        Point { x: q0.x + out0.x, y: q0.y + out0.y }
    };
    for (entry, plane_target) in [(&plan.targets[1], second), (&plan.targets[1], second_mask_target), (&plan.targets[2], group_mask_target)] {
        let origin = offsets::point(scene.target_offset(plane_target));
        let local = Point { x: sample_world.x - origin.x, y: sample_world.y - origin.y };
        let mapped = entry.plane_geometry(scene, plane_target).map(local).unwrap();
        let out = offsets::point(entry.origin);
        let world = Point { x: mapped.x + out.x, y: mapped.y + out.y };
        assert!((world.x - expected_world.x).abs() < 0.01 && (world.y - expected_world.y).abs() < 0.01,
            "{plane_target:?}: {world:?} != {expected_world:?}");
    }
    let mut after = doc.clone();
    after.apply(plan.output.clone()).unwrap();
    assert_eq!(after.scene().target_origin(first), plan.targets[0].origin);
    assert_eq!(after.scene().target_origin(second), plan.targets[1].origin);
    assert_eq!(after.scene().target_origin(second_mask_target), plan.targets[1].origin);
    assert_eq!(after.scene().target_origin(group_mask_target), plan.targets[2].origin);
}

#[test]
fn worst_case_output_reserves_only_the_planes_each_layer_has() {
    let page = |doc: &Document, plane: RasterPlane| TileBlob::max_compressed_len(plane.descriptor(doc.composition().color)).unwrap() as u64 + 96;
    let pages = |plan: &TransformPixelsPlan| plan.targets[0].extent.iter().map(|v| u64::from(v.div_ceil(TILE_SIZE))).product::<u64>();
    let mut plain = fixture::document([1024, 768], &["Ink"]);
    let color = plain.composition().color;
    fixture::paint_mut(&mut plain, "Ink").raster = raster(RasterPlane::Color, color, &[[0, 0], [3, 2]]);
    let plan = plain.layer_transform_plan(fixture::target(&plain, "Ink"), &stretch(), None, Default::default()).unwrap();
    assert_eq!(plan.worst_case_output_bytes(), pages(&plan) * page(&plain, RasterPlane::Color));
    for linked in [false, true] {
        let doc = transformed_document(linked);
        let plan = doc.layer_transform_plan(fixture::target(&doc, "Ink"), &stretch(), None, Default::default()).unwrap();
        let mask = if linked { page(&doc, RasterPlane::Mask) } else { 0 };
        assert_eq!(plan.worst_case_output_bytes(), pages(&plan) * (page(&doc, RasterPlane::Color) + page(&doc, RasterPlane::WatercolorWetness) + mask));
    }
}

#[test]
fn paint_leaves_resolves_groups_in_scene_order_and_refuses_locked_or_non_paint_members() {
    let mut doc = fixture::document([128, 128], &["Top", "Outer", "Inner", "Child", "Bottom", "Empty"]);
    let outer = fixture::nest(&mut doc, "Outer", &["Inner"]);
    let _inner = fixture::nest(&mut doc, "Inner", &["Child"]);
    let empty = fixture::nest(&mut doc, "Empty", &[]);
    let (top, child, bottom) = (fixture::id(&doc, "Top"), fixture::id(&doc, "Child"), fixture::id(&doc, "Bottom"));

    assert_eq!(doc.paint_leaves(&[]), Err(DrawingRefusal::NoLayer));
    assert_eq!(doc.paint_leaves(&[bottom, outer, top]), Ok(vec![top, child, bottom]));
    assert_eq!(doc.paint_leaves(&[outer, child]), Ok(vec![child]));
    assert_eq!(doc.paint_leaves(&[empty]), Err(DrawingRefusal::Group));
    assert_eq!(doc.paint_leaves(&[top, empty]), Err(DrawingRefusal::Group));

    let attached = fixture::insert_paint(&mut doc, "Blur", 0, None);
    fixture::effect(&mut doc, "Blur", "gaussian_blur");
    let edit = doc.attach_effect_edit(attached, top, 0, false).unwrap();
    doc.apply(edit).unwrap();
    assert_eq!(doc.paint_leaves(&[top, bottom]), Ok(vec![top, bottom]));
    assert_eq!(doc.paint_leaves(&[attached]), Err(DrawingRefusal::EffectWithoutBase));

    let mut locked = doc.clone();
    fixture::occurrence_mut(&mut locked, "Outer").locked = true;
    assert_eq!(locked.paint_leaves(&[top, child]), Err(DrawingRefusal::Locked));

    let mut with_vector = doc.clone();
    let (vector, edit) = with_vector.create_vector_layer_edit("Vec", crate::authored::vector::VectorObject::from_records(Vec::new()), None, 0).unwrap();
    with_vector.apply(edit).unwrap();
    assert_eq!(with_vector.paint_leaves(&[top, vector]), Err(DrawingRefusal::Vector));

    let mut with_selection = doc.clone();
    let sel = fixture::insert_paint(&mut with_selection, "Sel", 0, None);
    fixture::saved(&mut with_selection, "Sel", Selection::empty());
    assert_eq!(with_selection.paint_leaves(&[top, sel]), Err(DrawingRefusal::SelectionLayer));

    let mut with_fill = doc.clone();
    let fill = fixture::insert_paint(&mut with_fill, "Fill", 0, None);
    fixture::effect(&mut with_fill, "Fill", "solid_color");
    assert_eq!(with_fill.paint_leaves(&[top, fill]), Err(DrawingRefusal::Fill));

    let mut with_curves_group = doc.clone();
    let inner = fixture::id(&with_curves_group, "Inner");
    let curves = fixture::insert_paint(&mut with_curves_group, "Curves", 0, Some(inner));
    fixture::effect(&mut with_curves_group, "Curves", "curves");
    assert_eq!(with_curves_group.paint_leaves(&[outer]), Ok(vec![child]));
    assert_eq!(with_curves_group.paint_leaves(&[curves]), Err(DrawingRefusal::EffectWithoutBase));
    let curves_only = fixture::insert_paint(&mut with_curves_group, "CurvesOnly", 0, Some(empty));
    fixture::effect(&mut with_curves_group, "CurvesOnly", "curves");
    assert_eq!(with_curves_group.paint_leaves(&[empty]), Err(DrawingRefusal::Group));
    let _ = curves_only;
}
