use super::*;
use crate::operation_test_support as fixture;
use fixture::*;
fn document(names: &[&str]) -> Document {
    fixture::document([600, 400], names)
}
fn baked(doc: &Document, kind: MergeKind) -> Vec<String> {
    let plan = doc.merge_plan(kind).unwrap();
    let RasterOperationKind::Bake { scene, scope, .. } = &plan.operation.kind else { panic!("Bake") };
    let SceneScope::Members(members) = scope else { panic!("Members") };
    members.iter().map(|h| scene.view().occurrence(*h).unwrap().name.to_string()).collect()
}
fn merged(doc: &mut Document, kind: MergeKind) -> Edit {
    let plan = doc.merge_plan(kind).unwrap();
    let mut edits = plan.edits;
    for edit in &mut edits {
        if let Edit::Paint(change) = edit
            && Some(SourceTarget::Paint(change.handle)) == Some(plan.target) {
            Arc::make_mut(&mut change.value.as_mut().unwrap().operations).push(plan.operation.clone());
        }
    }
    doc.apply(Edit::Batch(edits)).unwrap()
}
fn references(doc: &Document) -> BTreeSet<OccurrenceHandle> {
    doc.scene().references()
}

#[test]
fn merge_range_bakes_only_the_inclusive_range_in_one_reversible_edit() {
    for reverse in [false, true] {
        let mut doc = document(&["Top", "Upper", "Middle", "Lower", "Bottom"]);
        let (first, last) = (id(&doc, "Upper"), id(&doc, "Lower"));
        let kind = if reverse { MergeKind::Range { first: last, last: first } } else { MergeKind::Range { first, last } };
        assert_eq!(baked(&doc, kind), ["Upper", "Middle", "Lower"]);
        let before = doc.clone();
        let undo = merged(&mut doc, kind);
        assert_eq!(names(&doc), ["Top", "Lower", "Bottom", "Paper"]);
        doc.apply(undo).unwrap();
        restored(&before, &doc);
    }
}

#[test]
fn merge_range_refuses_locked_hidden_selection_and_partial_clipping_roots() {
    for case in 0..4 {
        let mut doc = document(&["Top", "Middle", "Bottom"]);
        let kind = MergeKind::Range { first: id(&doc, "Top"), last: id(&doc, "Middle") };
        let expected = match case {
            0 => { occurrence_mut(&mut doc, "Middle").locked = true; MergeRefusal::Locked(LayerLock::Editing, id(&doc, "Middle")) }
            1 => { occurrence_mut(&mut doc, "Middle").visible = false; MergeRefusal::Hidden }
            2 => { saved(&mut doc, "Middle", Selection::empty()); MergeRefusal::SelectionLayersInside }
            _ => { occurrence_mut(&mut doc, "Middle").attachment = Attachment::Clip; refresh(&mut doc); MergeRefusal::BelowClipped }
        };
        assert_eq!(doc.merge_refusal(kind), Some(expected));
    }
}
#[test]
fn merge_range_refuses_outside_clips_on_a_member() {
    for reverse in [false, true] {
        let mut doc = document(&["Clip", "Base", "Below"]);
        occurrence_mut(&mut doc, "Clip").attachment = Attachment::Clip;
        refresh(&mut doc);
        let (clip, base, below) = (id(&doc, "Clip"), id(&doc, "Base"), id(&doc, "Below"));
        assert_eq!(doc.scene().clipping_base(clip), Some(base));
        let kind = if reverse { MergeKind::Range { first: below, last: base } } else { MergeKind::Range { first: base, last: below } };
        assert_eq!(doc.merge_refusal(kind), Some(MergeRefusal::BelowClipped));
    }
}
#[test]
fn merge_range_bakes_attached_effects_of_a_member_outside_the_endpoints() {
    let mut doc = document(&["Levels", "Base", "Below"]);
    effect(&mut doc, "Levels", "levels");
    occurrence_mut(&mut doc, "Levels").attachment = Attachment::Effect;
    refresh(&mut doc);
    let base = id(&doc, "Base");
    assert_eq!(doc.scene().effect_owner(id(&doc, "Levels")), Some(base));
    let kind = MergeKind::Range { first: base, last: id(&doc, "Below") };
    assert_eq!(baked(&doc, kind), ["Levels", "Base", "Below"]);
    let before = doc.clone();
    let undo = merged(&mut doc, kind);
    assert_eq!(names(&doc), ["Below", "Paper"]);
    doc.apply(undo).unwrap();
    restored(&before, &doc);
}
#[test]
fn merge_down_replaces_both_layers_in_one_reversible_edit_and_transfers_references() {
    let mut doc = document(&["Top", "Upper", "Lower", "Bottom"]);
    activate(&mut doc, "Upper");
    occurrence_mut(&mut doc, "Upper").opacity = 0.4;
    occurrence_mut(&mut doc, "Lower").alpha_locked = true;
    for name in ["Upper", "Bottom"] {
        occurrence_mut(&mut doc, name).reference = true;
    }
    let before = doc.clone();
    assert_eq!(baked(&doc, MergeKind::Down), ["Upper", "Lower"]);
    let undo = merged(&mut doc, MergeKind::Down);
    assert_eq!(names(&doc), ["Top", "Lower", "Bottom", "Paper"]);
    let result = doc.working.occurrence.unwrap();
    let o = doc.scene().occurrence(result).unwrap();
    assert_eq!((o.opacity, o.blend, o.mask.is_none()), (1., LayerBlend::Normal, true));
    assert!(o.alpha_locked);
    assert_eq!(doc.scene().local_extent(result), doc.composition().size);
    assert_eq!(references(&doc), [result, id(&before, "Bottom")].into());
    doc.apply(undo).unwrap();
    restored(&before, &doc);
    assert_eq!(references(&doc), references(&before));
}
#[test]
fn merge_down_refuses_with_a_reason() {
    use MergeRefusal as R;
    let refusal = |edit: &dyn Fn(&mut Document)| {
        let mut doc = document(&["Upper", "Lower"]);
        edit(&mut doc);
        doc.merge_refusal(MergeKind::Down)
    };
    assert_eq!(refusal(&|_| {}), None);
    assert_eq!(
        refusal(&|d| {
            let h = id(d, "Lower");
            let root = d.composition().result;
            d.artwork.stacks.get_mut(root).unwrap().entries.retain(|v| *v != h);
            refresh(d);
        }),
        None
    );
    assert_eq!(refusal(&|d| activate(d, "Lower")), None);
    assert_eq!(refusal(&|d| activate(d, "Paper")), Some(R::NoLayerBelow));
    assert_eq!(refusal(&|d| d.working.occurrence = Some(OccurrenceHandle::INVALID)), Some(R::NoLayer));
    assert_eq!(refusal(&|d| occurrence_mut(d, "Upper").visible = false), Some(R::Hidden));
    assert_eq!(refusal(&|d| occurrence_mut(d, "Upper").blend = LayerBlend::Multiply), Some(R::NotNormal));
    assert!(matches!(refusal(&|d| occurrence_mut(d, "Upper").locked = true), Some(R::Locked(LayerLock::Editing, _))));
    assert_eq!(refusal(&|d| occurrence_mut(d, "Lower").visible = false), Some(R::BelowHidden));
    assert!(matches!(refusal(&|d| occurrence_mut(d, "Lower").locked = true), Some(R::BelowLocked(LayerLock::Editing, _))));
    assert_eq!(refusal(&|d| occurrence_mut(d, "Lower").blend = LayerBlend::Screen), Some(R::BelowNotNormal));
    assert_eq!(refusal(&|d| effect(d, "Lower", "levels")), Some(R::BelowEffect));
    assert_eq!(refusal(&|d| saved(d, "Upper", Selection::empty())), Some(R::SelectionLayer));
    let mut doc = document(&["Upper", "Lower"]);
    insert_paint(&mut doc, "Group", 0, None);
    nest(&mut doc, "Group", &["Upper"]);
    assert_eq!(doc.merge_refusal(MergeKind::Down), Some(R::NoLayerBelow));
    occurrence_mut(&mut doc, "Group").locked = true;
    assert_eq!(doc.merge_refusal(MergeKind::Down), Some(R::Locked(LayerLock::Editing, id(&doc, "Group"))));
}
#[test]
fn clipping_bases_bake_their_visible_stack_and_keep_hidden_clips() {
    let mut doc = document(&["Hidden clip", "Shade", "Base", "Below"]);
    for name in ["Hidden clip", "Shade"] {
        occurrence_mut(&mut doc, name).attachment = crate::Attachment::Clip;
    }
    refresh(&mut doc);
    occurrence_mut(&mut doc, "Hidden clip").visible = false;
    occurrence_mut(&mut doc, "Shade").blend = LayerBlend::Multiply;
    activate(&mut doc, "Base");
    assert_eq!(doc.merge_down(), MergeDown::ClippingStack);
    assert_eq!(baked(&doc, MergeKind::Down), ["Shade", "Base"]);
    merged(&mut doc, MergeKind::Down);
    assert_eq!(names(&doc), ["Hidden clip", "Base", "Below", "Paper"]);
    let result = doc.working.occurrence.unwrap();
    assert_eq!(doc.clipping_base(id(&doc, "Hidden clip")), Some(result));
    assert!(!doc.scene().occurrence(result).unwrap().attachment.is_clip());
    let mut doc = document(&["Shade", "Base"]);
    occurrence_mut(&mut doc, "Shade").attachment = crate::Attachment::Clip;
    refresh(&mut doc);
    occurrence_mut(&mut doc, "Shade").visible = false;
    activate(&mut doc, "Base");
    assert_eq!(doc.merge_refusal(MergeKind::Down), Some(MergeRefusal::ClipsHidden));
    occurrence_mut(&mut doc, "Shade").visible = true;
    occurrence_mut(&mut doc, "Base").blend = LayerBlend::Multiply;
    assert_eq!(doc.merge_refusal(MergeKind::Down), Some(MergeRefusal::NotNormal));
}
#[test]
fn clipped_layers_merge_within_their_stack() {
    let mut doc = document(&["Upper", "Lower", "Base", "Free"]);
    for name in ["Upper", "Lower"] {
        occurrence_mut(&mut doc, name).attachment = crate::Attachment::Clip;
    }
    refresh(&mut doc);
    assert_eq!(doc.merge_down(), MergeDown::Layer);
    let plan = doc.merge_plan(MergeKind::Down).unwrap();
    let RasterOperationKind::Bake { scene, scope, .. } = &plan.operation.kind else { panic!("Bake") };
    let SceneScope::Members(members) = scope else { panic!("members") };
    assert_eq!(members.iter().map(|h| scene.view().occurrence(*h).unwrap().name.as_ref()).collect::<Vec<_>>(), ["Upper", "Lower"]);
    assert!(members.iter().all(|h| !scene.view().with_scope(scope).effective_clipped(*h)));
    assert!(!members.contains(&id(&doc, "Base")));
    merged(&mut doc, MergeKind::Down);
    let result = doc.working.occurrence.unwrap();
    assert!(doc.scene().occurrence(result).unwrap().attachment.is_clip());
    assert_eq!(doc.clipping_base(result), Some(id(&doc, "Base")));
    let mut doc = document(&["Upper", "Base", "Other"]);
    occurrence_mut(&mut doc, "Upper").attachment = crate::Attachment::Clip;
    refresh(&mut doc);
    assert_eq!(baked(&doc, MergeKind::Down), ["Upper", "Base"]);
    let mut doc = document(&["Upper", "Clip", "Base"]);
    occurrence_mut(&mut doc, "Clip").attachment = crate::Attachment::Clip;
    refresh(&mut doc);
    assert_eq!(doc.merge_refusal(MergeKind::Down), Some(MergeRefusal::BelowClipped));
}
#[test]
fn effects_apply_to_the_layer_below_or_bake_their_clipping_stack() {
    let mut doc = document(&["Levels", "Photo", "Backdrop"]);
    effect(&mut doc, "Levels", "levels");
    assert_eq!(doc.merge_down(), MergeDown::ApplyEffect);
    assert_eq!(baked(&doc, MergeKind::Down), ["Levels", "Photo"]);
    let plan = doc.merge_plan(MergeKind::Down).unwrap();
    let source = plan
        .edits
        .iter()
        .find_map(|e| match e {
            Edit::Paint(c) => c.value.as_ref(),
            _ => None,
        })
        .unwrap();
    assert_eq!(source.domain, doc.composition().size);
    let mut doc = document(&["Levels", "Shade", "Base", "Below"]);
    effect(&mut doc, "Levels", "levels");
    occurrence_mut(&mut doc,"Levels").attachment=Attachment::Effect;
    occurrence_mut(&mut doc,"Shade").attachment=Attachment::Clip;
    refresh(&mut doc);
    assert_eq!(doc.merge_down(), MergeDown::ClippingStack);
    assert_eq!(baked(&doc, MergeKind::Down), ["Levels", "Shade", "Base"]);
    occurrence_mut(&mut doc, "Base").visible = false;
    assert_eq!(doc.merge_refusal(MergeKind::Down), Some(MergeRefusal::BaseHidden));
}
#[test]
fn merge_group_keeps_the_groups_blend_and_opacity_and_bakes_its_mask() {
    let mut doc = document(&["Group", "Inside", "Hidden", "Outside"]);
    let group = nest(&mut doc, "Group", &["Inside", "Hidden"]);
    occurrence_mut(&mut doc, "Hidden").visible = false;
    add_mask(&mut doc, group, [600, 400], [0; 2]);
    occurrence_mut(&mut doc, "Group").opacity = 0.5;
    occurrence_mut(&mut doc, "Group").blend = LayerBlend::Screen;
    assert_eq!(doc.merge_refusal(MergeKind::Group), None);
    let plan = doc.merge_plan(MergeKind::Group).unwrap();
    let RasterOperationKind::Bake { scene, .. } = &plan.operation.kind else { panic!("Bake") };
    let baked = scene.view().occurrence(group).unwrap();
    assert_eq!((baked.opacity, baked.blend, baked.mask.is_some()), (1., LayerBlend::Normal, true));
    merged(&mut doc, MergeKind::Group);
    assert_eq!(names(&doc), ["Group", "Outside", "Paper"]);
    let result = occurrence(&doc, "Group");
    assert_eq!((result.kind(), result.opacity, result.blend), (LayerKind::Paint, 0.5, LayerBlend::Screen));
    activate(&mut doc, "Outside");
    assert_eq!(doc.merge_refusal(MergeKind::Group), Some(MergeRefusal::NotGroup));
    let mut doc = document(&["Group", "Inside", "Outside"]);
    let group = nest(&mut doc, "Group", &["Inside"]);
    occurrence_mut(&mut doc, "Group").blend = LayerBlend::PassThrough;
    occurrence_mut(&mut doc, "Group").opacity = 0.5;
    activate(&mut doc, "Group");
    let plan = doc.merge_plan(MergeKind::Group).unwrap();
    let RasterOperationKind::Bake { scene, .. } = &plan.operation.kind else { panic!("Bake") };
    assert_eq!(scene.view().occurrence(group).unwrap().blend, LayerBlend::Normal);
    merged(&mut doc, MergeKind::Group);
    let result = occurrence(&doc, "Group");
    assert_eq!((result.opacity, result.blend), (0.5, LayerBlend::Normal));
    let mut doc = document(&["Group", "Selection"]);
    nest(&mut doc, "Group", &["Selection"]);
    saved(&mut doc, "Selection", Selection::empty());
    assert_eq!(doc.merge_refusal(MergeKind::Group), Some(MergeRefusal::SelectionLayersInside));
}
#[test]
fn merge_visible_keeps_hidden_layers_and_releases_their_clipping() {
    let mut doc = document(&["Top", "Hidden clip", "Base", "Hidden", "Bottom"]);
    occurrence_mut(&mut doc, "Hidden clip").attachment = crate::Attachment::Clip;
    refresh(&mut doc);
    for name in ["Hidden clip", "Hidden"] {
        occurrence_mut(&mut doc, name).visible = false;
    }
    occurrence_mut(&mut doc, "Top").blend = LayerBlend::Multiply;
    assert_eq!(baked(&doc, MergeKind::Visible), ["Top", "Base", "Bottom"], "the bottom Paper stays the drawing's surface");
    merged(&mut doc, MergeKind::Visible);
    assert_eq!(names(&doc), ["Hidden clip", "Hidden", "Bottom", "Paper"]);
    assert!(crate::paper::is_paper(&doc.scene().effect_application(id(&doc, "Paper")).unwrap().program));
    assert!(!occurrence(&doc, "Hidden clip").attachment.is_clip());
    assert_eq!(doc.scene().occurrence(doc.working.occurrence.unwrap()).unwrap().name.as_ref(), "Bottom");
    let mut doc = document(&["Clip", "Base"]);
    occurrence_mut(&mut doc, "Clip").attachment = crate::Attachment::Clip;
    refresh(&mut doc);
    occurrence_mut(&mut doc, "Base").visible = false;
    occurrence_mut(&mut doc, "Paper").visible = false;
    assert_eq!(doc.merge_refusal(MergeKind::Visible), Some(MergeRefusal::NothingVisible), "a hidden base hides its clips");
    occurrence_mut(&mut doc, "Base").visible = true;
    occurrence_mut(&mut doc, "Clip").locked = true;
    assert_eq!(doc.merge_refusal(MergeKind::Visible), Some(MergeRefusal::Locked(LayerLock::Editing, id(&doc, "Clip"))));
    assert_eq!(doc.merge_refusal(MergeKind::Stamp), None);
}
#[test]
fn flatten_bakes_fill_layers_and_keeps_selection_layers() {
    let mut doc = document(&["Visible", "Hidden", "Group", "Hidden child", "Shown child", "Saved"]);
    nest(&mut doc, "Group", &["Hidden child", "Shown child"]);
    for name in ["Group", "Hidden", "Hidden child"] {
        occurrence_mut(&mut doc, name).visible = false;
    }
    saved(&mut doc, "Saved", Selection::polygon(vec![Point { x: 0., y: 0. }, Point { x: 10., y: 0. }, Point { x: 10., y: 10. }]).unwrap());
    assert_eq!(doc.flatten_discards(), 2);
    let before = doc.clone();
    let undo = merged(&mut doc, MergeKind::Flatten);
    assert_eq!(names(&doc), ["Visible", "Saved", "Paper"]);
    assert_eq!(doc.target_extent(doc.working.target.unwrap()), doc.composition().size);
    doc.apply(undo).unwrap();
    restored(&before, &doc);
    occurrence_mut(&mut doc, "Hidden").locked = true;
    assert_eq!(doc.merge_refusal(MergeKind::Flatten), Some(MergeRefusal::Locked(LayerLock::Editing, id(&doc, "Hidden"))));
    let mut empty = document(&["Hidden"]);
    occurrence_mut(&mut empty, "Hidden").visible = false;
    occurrence_mut(&mut empty, "Paper").visible = false;
    assert_eq!(empty.merge_refusal(MergeKind::Flatten), Some(MergeRefusal::NothingVisible));
}
#[test]
fn stamp_visible_adds_a_top_layer_and_keeps_every_member() {
    let mut doc = document(&["Top", "Hidden", "Bottom"]);
    occurrence_mut(&mut doc, "Hidden").visible = false;
    occurrence_mut(&mut doc, "Bottom").locked = true;
    occurrence_mut(&mut doc, "Top").reference = true;
    activate(&mut doc, "Bottom");
    assert_eq!(baked(&doc, MergeKind::Stamp), ["Top", "Bottom", "Paper"]);
    merged(&mut doc, MergeKind::Stamp);
    assert_eq!(names(&doc), ["Visible", "Top", "Hidden", "Bottom", "Paper"]);
    assert_eq!(doc.working.occurrence, Some(id(&doc, "Visible")));
    assert_eq!(references(&doc), [id(&doc, "Top")].into());
}
#[test]
fn bakes_keep_pixels_outside_the_canvas_on_whole_pages() {
    let mut doc = document(&["Upper", "Lower"]);
    occurrence_mut(&mut doc, "Upper").offset = [-100, 30];
    paint_mut(&mut doc, "Lower").domain = [900, 400];
    let plan = doc.merge_plan(MergeKind::Down).unwrap();
    let result = plan
        .edits
        .iter()
        .find_map(|e| match e {
            Edit::Occurrence(c) if c.handle == plan.result => c.value.as_ref(),
            _ => None,
        })
        .unwrap();
    let p = plan
        .edits
        .iter()
        .find_map(|e| match e {
            Edit::Paint(c) => c.value.as_ref(),
            _ => None,
        })
        .unwrap();
    assert_eq!(result.offset, [-256, 0]);
    assert_eq!(p.domain, [1156, 430]);
    let RasterOperationKind::Bake { scene, offset, .. } = &plan.operation.kind else { panic!("Bake") };
    assert_eq!(*offset, Point { x: 256., y: 0. });
    assert_eq!(Affine::translation(*offset).map(offsets::point(scene.view().target_offset(target(&doc, "Upper")))), Point { x: 156., y: 30. });
    assert_eq!(Affine::translation(*offset).map(offsets::point(scene.view().target_offset(target(&doc, "Lower")))), Point { x: 256., y: 0. });
    let mut after = doc.clone();
    merged(&mut after, MergeKind::Down);
    assert!(after.extents_cover_canvas());
    let flatten = doc.merge_plan(MergeKind::Flatten).unwrap();
    assert!(flatten.edits.iter().any(|e| matches!(e,Edit::Paint(c) if c.value.as_ref().is_some_and(|p|p.domain==[1156, 430]))), "Flatten keeps off-frame paint");
    assert!(flatten.edits.iter().any(
        |e| matches!(e,Edit::Occurrence(c) if c.handle==flatten.result&&c.value.as_ref().is_some_and(|o|o.offset==[-256, 0]))
    ));
}
#[test]
fn bake_bounds_follow_content_photos_and_effects() {
    let extent = [1024, 768];
    let descriptor = raster::RasterPlane::Color.descriptor(Default::default());
    let tiles = |coordinates: &[[u32; 2]]| {
        raster::RasterRevision::backed(raster::RasterData {
            tiles: coordinates
                .iter()
                .map(|&coordinate| {
                    (raster::TileKey { plane: raster::RasterPlane::Color, coordinate }, raster::RasterTile::pending(descriptor))
                })
                .collect(),
            watercolor: None,
        })
    };
    let bounds = |doc: &Document, members: &[&str]| {
        let scope = SceneScope::Members(members.iter().map(|n| id(doc, n)).collect::<Vec<_>>().into());
        RasterOperation {
            placement: Affine::IDENTITY,
            coverage: CoverageSnapshot::reveal_all(doc.artwork.coverage.next_handle(), extent, [0; 2]),
            kind: RasterOperationKind::Bake { scene: doc.snapshot(), scope, offset: Point { x: 100., y: 0. } },
        }
        .bounds(extent)
    };
    let mut doc = fixture::document(extent, &["Upper", "Lower"]);
    paint_mut(&mut doc, "Upper").raster = tiles(&[[1, 0]]);
    occurrence_mut(&mut doc, "Upper").offset = [10, 20];
    assert!(bounds(&doc, &["Lower"]).is_empty());
    let expected = Rect { min: Point { x: 366., y: 20. }, max: Point { x: 622., y: 276. } };
    assert_eq!(bounds(&doc, &["Upper", "Lower"]), expected);
    occurrence_mut(&mut doc, "Upper").visible = false;
    assert!(bounds(&doc, &["Upper"]).is_empty());
    occurrence_mut(&mut doc, "Upper").visible = true;
    paint_mut(&mut doc, "Lower").raster = raster::RasterRevision::pending();
    assert_eq!(bounds(&doc, &["Lower"]), Rect { min: Point { x: 100., y: 0. }, max: Point { x: 1024., y: 768. } });
    insert_paint(&mut doc, "Levels", 0, None);
    effect(&mut doc, "Levels", "levels");
    assert_eq!(bounds(&doc, &["Levels", "Upper"]), expected);
    effect(&mut doc, "Levels", "gaussian_blur");
    assert_eq!(bounds(&doc, &["Levels", "Upper"]), Rect { min: Point { x: 246., y: 0. }, max: Point { x: 742., y: 396. } });
    effect(&mut doc, "Levels", "swirl");
    assert_eq!(bounds(&doc, &["Levels", "Upper"]), Rect { min: Point { x: 100., y: 0. }, max: Point { x: 1024., y: 768. } }, "a distortion can move ink anywhere on the canvas");
    assert!(bounds(&doc, &["Levels"]).is_empty(), "a distortion of nothing draws nothing");
    effect(&mut doc, "Levels", "solid_color");
    assert_eq!(bounds(&doc, &["Levels", "Upper"]), Rect { min: Point { x: 100., y: 0. }, max: Point { x: 1024., y: 768. } }, "a fill reaches its authored frame, not the whole bake");
}
#[test]
fn bakes_above_the_publication_limit_are_refused_and_bakes_need_history_room() {
    let mut doc = document(&["Upper", "Lower"]);
    let composition = doc.artwork.compositions.get_mut(doc.artwork.root).unwrap();
    composition.size = [16384; 2];
    composition.color.depth = color::SampleDepth::F32;
    for name in ["Upper", "Lower"] {
        let p = paint_mut(&mut doc, name);
        p.domain = [16384; 2];
        p.raster = raster::RasterRevision::pending();
    }
    assert_eq!(doc.merge_refusal(MergeKind::Down), None);
    assert_eq!(doc.merge_plan(MergeKind::Down).unwrap_err(), MergeRefusal::TooLarge);
    let doc = document(&["Upper", "Lower"]);
    let plan = doc.merge_plan(MergeKind::Down).unwrap();
    let mut insert = plan.edits.iter().find(|e| matches!(e,Edit::Paint(c) if c.value.is_some())).unwrap().clone();
    assert!(!insert.requires_history_admission(&doc));
    if let Edit::Paint(c) = &mut insert {
        Arc::make_mut(&mut c.value.as_mut().unwrap().operations).push(plan.operation);
    }
    assert!(insert.requires_history_admission(&doc));
}
#[test]
fn a_merge_is_refused_whole_only_where_undo_history_cannot_hold_it() {
    const GIB: u64 = 1 << 30;
    for (facts, fits) in [
        (MemoryFacts { total_bytes: Some(4 * GIB), tablet: true, ..Default::default() }, false),
        (MemoryFacts { total_bytes: Some(32 * GIB), ..Default::default() }, true),
    ] {
        let mut doc = document(&["Upper", "Lower"]).with_memory(DocumentMemory::new(MemoryBudget::with_facts(facts), None));
        let composition = doc.artwork.compositions.get_mut(doc.artwork.root).unwrap();
        composition.size = [8192; 2];
        composition.color.depth = color::SampleDepth::F32;
        let descriptor = raster::RasterPlane::Color.descriptor(doc.composition().color);
        paint_mut(&mut doc, "Lower").domain = [8192; 2];
        paint_mut(&mut doc, "Lower").raster = raster::RasterRevision::backed(raster::RasterData {
            tiles: (0..32u32)
                .flat_map(|x| (0..20u32).map(move |y| [x, y]))
                .map(|coordinate| (raster::TileKey { plane: raster::RasterPlane::Color, coordinate }, raster::RasterTile::pending(descriptor)))
                .collect(),
            watercolor: None,
        });
        let mut editor = Editor::new(doc.clone());
        let plan = doc.merge_plan(MergeKind::Down).unwrap();
        let mut edits = plan.edits;
        for edit in &mut edits {
            if let Edit::Paint(c) = edit
                && let Some(p) = c.value.as_mut() {
                p.raster = raster::RasterRevision::pending();
                Arc::make_mut(&mut p.operations).push(plan.operation.clone());
            }
        }
        let result = editor.perform(Edit::Batch(edits));
        if fits {
            assert_eq!(result, Ok(()), "{facts:?}");
            assert!(editor.can_undo());
        } else {
            assert_eq!(result, Err(DocumentError::MemoryBudgetExceeded), "{facts:?}");
            assert_eq!(editor.document(), &doc);
        }
    }
}
#[test]
fn merging_a_vector_layer_down_bakes_its_paths() {
    use crate::authored::vector::*;
    let mut doc = document(&["Lower"]);
    let stroke = Stroke::new(Paint::color(crate::color::RgbColor::BLACK), 4.);
    let path = PathItem::new(ItemId(1), Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([20., 30.]), Anchor::corner([300., 90.])], false)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])));
    let (layer, edit) = doc.create_vector_layer_edit("Ink", VectorObject::from_records(vec![Record::Path(path)]), None, 0).unwrap();
    doc.apply(edit).unwrap();
    doc.working.occurrence = Some(layer);
    doc.working.target = None;
    assert_eq!(baked(&doc, MergeKind::Down), ["Ink", "Lower"]);
    let damage = doc.merge_plan(MergeKind::Down).unwrap().operation.bounds(doc.composition().size);
    assert!(damage.min.x <= 18. && damage.min.y <= 28. && damage.max.x >= 302. && damage.max.y >= 92., "the merge bakes the stroked path: {damage:?}");
}
#[test]
fn merge_down_keeps_paths_only_when_the_upper_vector_layer_holds_nothing_unknown() {
    use crate::authored::vector::*;
    let line = |id: u64| PathItem::new(ItemId(id), Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([20., 30.]), Anchor::corner([300., 90.])], false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(crate::color::RgbColor::BLACK), 4.))])));
    let unknown: Unknown = Some(Arc::from([UnknownProperty { tag: (40 << 4) | IGNORABLE | COPY_SAFE, value: Arc::from([1u8, 2]) }]));
    let opaque = Record::Opaque(OpaqueRecord { kind: (900 << 4) | IGNORABLE, id: 77, properties: Arc::from([]) });
    let marked = PathItem { unknown: unknown.clone(), ..line(2) };
    let mut painted = line(3);
    if let PaintEntry::Stroke(stroke) = &mut Arc::make_mut(&mut painted.style).entries[0] { stroke.paint = Paint::Color { color: crate::color::RgbColor::BLACK, unknown: unknown.clone() }; }
    let image: crate::Image = crate::color::source::rgba8_source([1, 1], |_, _| [0, 0, 0, 255]).into();
    let slotted = VectorObject::with_slots(VectorObject::from_records(vec![Record::Path(line(4))]).chunks().to_vec(), Arc::from([Slot::Image(image)]));
    for (upper, merges) in [
        (VectorObject::from_records(vec![Record::Path(line(1))]), true),
        (VectorObject::from_records(vec![Record::Path(line(1)), opaque]), false),
        (VectorObject::from_records(vec![Record::Path(marked)]), false),
        (VectorObject::from_records(vec![Record::Path(painted)]), false),
        (slotted, false),
    ] {
        let mut doc = document(&[]);
        let (lower, edit) = doc.create_vector_layer_edit("Lower", VectorObject::from_records(vec![Record::Path(line(1))]), None, 0).unwrap();
        doc.apply(edit).unwrap();
        let (layer, edit) = doc.create_vector_layer_edit("Upper", upper.clone(), None, 0).unwrap();
        doc.apply(edit).unwrap();
        doc.working.occurrence = Some(layer);
        doc.working.target = None;
        assert_eq!(doc.vector_merge_down().is_some(), merges, "{upper:?}");
        assert_eq!(doc.merge_rasterizes(MergeKind::Down), if merges { Vec::new() } else { vec![layer, lower] }, "content the merge can't keep turns into pixels after the notice");
    }
}

#[test]
fn merge_selected_anchors_at_the_topmost_selected_root_across_gaps_and_groups() {
    let mut doc = document(&["Top", "Keep1", "Mid", "Keep2", "Bot"]);
    let (top, mid, bot) = (id(&doc, "Top"), id(&doc, "Mid"), id(&doc, "Bot"));
    activate(&mut doc, "Bot");
    doc.working.layer_selection = BTreeSet::from([top, mid, bot]);
    assert_eq!(doc.merge_down_kind(), MergeKind::Selected);
    assert_eq!(doc.merge_down(), MergeDown::Selected);
    assert_eq!(baked(&doc, MergeKind::Selected), ["Top", "Mid", "Bot"]);
    let before = doc.clone();
    let undo = merged(&mut doc, MergeKind::Selected);
    assert_eq!(names(&doc), ["Top", "Keep1", "Keep2", "Paper"]);
    assert_eq!(doc.scene().occurrence(doc.working.occurrence.unwrap()).unwrap().attachment, Attachment::None);
    doc.apply(undo).unwrap();
    restored(&before, &doc);

    let mut grouped = document(&["GroupA", "A1", "A2", "Between", "GroupB", "B1", "B2"]);
    let group_a = nest(&mut grouped, "GroupA", &["A1", "A2"]);
    let group_b = nest(&mut grouped, "GroupB", &["B1", "B2"]);
    let (a1, a2, b1) = (id(&grouped, "A1"), id(&grouped, "A2"), id(&grouped, "B1"));
    activate(&mut grouped, "B1");
    grouped.working.layer_selection = BTreeSet::from([a2, b1]);
    assert_eq!(baked(&grouped, MergeKind::Selected), ["A2", "B1"]);
    let before_leaves = grouped.clone();
    let undo_leaves = merged(&mut grouped, MergeKind::Selected);
    let merged_leaf = grouped.working.occurrence.unwrap();
    assert_eq!(grouped.scene().parent(merged_leaf), Some(group_a));
    assert_eq!(names(&grouped), ["GroupA", "A1", "A2", "Between", "GroupB", "B2", "Paper"]);
    grouped.apply(undo_leaves).unwrap();
    restored(&before_leaves, &grouped);

    activate(&mut grouped, "GroupB");
    grouped.working.layer_selection = BTreeSet::from([a1, group_b]);
    assert_eq!(baked(&grouped, MergeKind::Selected), ["A1", "GroupB", "B1", "B2"]);
    let before_group = grouped.clone();
    let undo_group = merged(&mut grouped, MergeKind::Selected);
    let merged_group = grouped.working.occurrence.unwrap();
    assert_eq!(grouped.scene().parent(merged_group), Some(group_a));
    assert_eq!(names(&grouped), ["GroupA", "A1", "A2", "Between", "Paper"]);
    grouped.apply(undo_group).unwrap();
    restored(&before_group, &grouped);
}

#[test]
fn merge_selected_refuses_single_hidden_locked_selection_and_split_clipping_members() {
    let mut doc = document(&["Top", "Clip", "Base", "Bottom"]);
    let (top, clip, base, bottom) = (id(&doc, "Top"), id(&doc, "Clip"), id(&doc, "Base"), id(&doc, "Bottom"));
    doc.working.layer_selection = BTreeSet::from([top]);
    assert_eq!(doc.merge_refusal(MergeKind::Selected), Some(MergeRefusal::NoLayerBelow));

    for case in 0..5 {
        let mut doc = doc.clone();
        doc.working.layer_selection = BTreeSet::from([top, bottom]);
        let expected = match case {
            0 => { occurrence_mut(&mut doc, "Bottom").visible = false; MergeRefusal::Hidden }
            1 => { occurrence_mut(&mut doc, "Top").locked = true; MergeRefusal::Locked(LayerLock::Editing, top) }
            2 => { saved(&mut doc, "Bottom", Selection::empty()); MergeRefusal::SelectionLayersInside }
            3 => {
                occurrence_mut(&mut doc, "Clip").attachment = Attachment::Clip;
                refresh(&mut doc);
                doc.working.layer_selection = BTreeSet::from([clip, bottom]);
                MergeRefusal::BelowClipped
            }
            _ => {
                occurrence_mut(&mut doc, "Clip").attachment = Attachment::Clip;
                refresh(&mut doc);
                doc.working.layer_selection = BTreeSet::from([base, bottom]);
                MergeRefusal::BelowClipped
            }
        };
        assert_eq!(doc.merge_refusal(MergeKind::Selected), Some(expected), "case {case}");
    }
}

#[test]
fn guides_of_one_layer_follow_it_through_groups_deletion_and_merging() {
    let mut doc = document(&["Head", "Ink", "Face", "Bottom"]);
    let (ink, bottom) = (id(&doc, "Ink"), id(&doc, "Bottom"));
    let group = nest(&mut doc, "Head", &["Ink", "Face"]);
    let identity = |doc: &Document, at| doc.artwork.occurrences.id(at).unwrap();
    let guide = |value, layer| crate::Ruler {
        layer, ..crate::Ruler::new(crate::PortableId::from_bytes([value; 16]), crate::RulerGeometry::Radial { center: Point { x: f32::from(value), y: 2. } })
    };
    let all = [guide(1, None), guide(2, Some(identity(&doc, ink))), guide(3, Some(identity(&doc, group)))];
    doc.apply(doc.ruler_edit(all.to_vec()).unwrap()).unwrap();
    assert_eq!(roundtrip(&doc).rulers().collect::<Vec<_>>(), all);
    let reaching = |doc: &Document, name: &str| {
        let mut doc = doc.clone();
        activate(&mut doc, name);
        doc.rulers().filter(|r| doc.ruler_reaches_active_layer(r)).map(|r| r.id.bytes()[0]).collect::<Vec<_>>()
    };
    let working = |doc: &Document, name: &str| {
        let mut doc = doc.clone();
        activate(&mut doc, name);
        doc.working_rulers().map(|r| r.id.bytes()[0]).collect::<Vec<_>>()
    };
    for (name, reached, active) in [("Ink", vec![1, 2, 3], vec![2]), ("Face", vec![1, 3], vec![3]), ("Head", vec![1, 3], vec![3]), ("Bottom", vec![1], vec![1])] {
        assert_eq!(reaching(&doc, name), reached, "{name}");
        assert_eq!(working(&doc, name), active, "{name}");
    }

    let undo = doc.apply(doc.delete_layers_edit(&[ink]).unwrap()).unwrap();
    assert_eq!(doc.rulers().collect::<Vec<_>>(), [all[0], all[2]]);
    assert!(roundtrip(&doc).rulers().eq([all[0], all[2]]));
    doc.apply(undo).unwrap();
    assert!(doc.rulers().eq(all));

    activate(&mut doc, "Ink");
    let undo = merged(&mut doc, MergeKind::Down);
    let result = doc.working.occurrence.unwrap();
    assert!(doc.rulers().eq([all[0], guide(2, Some(identity(&doc, result))), all[2]]), "a merged layer keeps its guide");
    doc.apply(undo).unwrap();
    assert!(doc.rulers().eq(all));

    merged(&mut doc, MergeKind::Flatten);
    let flat = Some(identity(&doc, doc.working.occurrence.unwrap()));
    assert!(doc.rulers().eq([all[0], guide(2, flat), guide(3, flat)]) && doc.scene().occurrence(bottom).is_none());
}

#[test]
fn merge_down_keeps_paths_only_when_relative_vector_transform_is_similarity() {
    use crate::authored::vector::*;
    let (sin, cos) = (30.0f64.to_radians().sin(), 30.0f64.to_radians().cos());
    let similarity = Affine64([-2. * cos, -2. * sin, -2. * sin, 2. * cos, 15., -8.]);
    let stretch = Affine64([2., 0., 0., 1., 0., 0.]);
    let shear = Affine64([1., 0., 0.5, 1., 0., 0.]);
    assert!(Affine64::default().is_similarity());
    assert!(similarity.is_similarity());
    assert!(!stretch.is_similarity());
    assert!(!shear.is_similarity());
    assert!(!Affine64([1., 0., 1., 0., 0., 0.]).is_similarity());

    let line = |id: u64| PathItem::new(
        ItemId(id),
        Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([20., 30.]), Anchor::corner([80., 30.])], false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(crate::color::RgbColor::BLACK), 4.))])),
    );

    for (lower_w, upper_w, keeps_paths) in [
        (similarity, Affine64::default(), true),
        (stretch, stretch, true),
        (stretch, Affine64::default(), false),
        (Affine64::default(), stretch, false),
        (shear, Affine64::default(), false),
    ] {
        let mut doc = document(&[]);
        let lower_obj = VectorObject::from_records(vec![Record::Path(line(1))]).with_transform(lower_w).unwrap();
        let upper_obj = VectorObject::from_records(vec![Record::Path(line(2))]).with_transform(upper_w).unwrap();
        let (lower, edit) = doc.create_vector_layer_edit("Lower", lower_obj, None, 0).unwrap();
        doc.apply(edit).unwrap();
        let (upper, edit) = doc.create_vector_layer_edit("Upper", upper_obj, None, 0).unwrap();
        doc.apply(edit).unwrap();
        doc.working.occurrence = Some(upper);
        doc.working.target = None;
        assert_eq!(doc.vector_merge_down().is_some(), keeps_paths, "{lower_w:?} <- {upper_w:?}");
        assert_eq!(doc.merge_rasterizes(MergeKind::Down), if keeps_paths { Vec::new() } else { vec![upper, lower] });
    }
}
