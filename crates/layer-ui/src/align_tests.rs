fn align_rect_path(id: u64, x0: f64, y0: f64, x1: f64, y1: f64, stroke_width: f64) -> layer_core::authored::vector::PathItem {
    use layer_core::authored::vector::{Fill, ItemId, LiveShape, Paint, PaintEntry, PathItem, ShapeKind, Stroke, Style};
    let color = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.2, 0.7, 1.]).unwrap();
    let shape = LiveShape {
        kind: ShapeKind::Rectangle { radii: [0.; 4] },
        center: [0.5 * (x0 + x1), 0.5 * (y0 + y1)],
        size: [x1 - x0, y1 - y0],
        rotation: 0.,
    };
    let mut entries = vec![PaintEntry::Fill(Fill { paint: Paint::color(color), unknown: None })];
    if stroke_width > 0. {
        entries.push(PaintEntry::Stroke(Stroke::new(Paint::color(color), stroke_width)));
    }
    PathItem::new(ItemId(id), Arc::new(shape.geometry().unwrap()), Arc::new(Style::new(entries)))
}

fn align_vector_session(size: [u32; 2], paths: Vec<layer_core::authored::vector::PathItem>) -> (UiSession<Recorder>, OccurrenceHandle) {
    use layer_core::authored::vector::{Record, VectorObject};
    let mut doc = Document::new(
        layer_core::authored::PortableId::random(),
        size[0],
        size[1],
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    let ids: std::collections::BTreeSet<_> = paths.iter().map(|p| p.id).collect();
    let object = VectorObject::from_records(paths.into_iter().map(Record::Path).collect());
    let (_, edit) = doc.create_vector_layer_edit("Shapes", object, None, 0).unwrap();
    doc.apply(edit).unwrap();
    let layer = doc.scene().order().iter().copied().find(|&h| doc.scene().vector_layer(h).is_some()).unwrap();
    let select = doc.select_occurrence_edit(layer).unwrap();
    doc.apply(select).unwrap();
    let mut s = launched(UiSession::new(Recorder { tiled_sources: true, ..Default::default() }, doc, [1600, 1000], Platform::Gtk).unwrap());
    s.select_vector_items(layer, ids).unwrap();
    invoke(&mut s, CommandId::Move);
    (s, layer)
}

fn shape_doc_bounds(s: &UiSession<Recorder>, layer: OccurrenceHandle, id: u64) -> [f64; 4] {
    let doc = s.engine.document();
    let [ox, oy] = doc.scene().occurrence_offset64(layer);
    let object = doc.scene().vector_layer(layer).unwrap();
    let path = object.paths().find(|(_, p)| p.id.0 == id).unwrap().1;
    let [x0, y0, x1, y1] = path.visual_bounds();
    [x0 + ox, y0 + oy, x1 + ox, y1 + oy]
}

#[test]
fn align_shapes_handles_wide_outlines_moved_layer_selection_canvas_undo_and_repeat() {
    let (mut s, layer) = align_vector_session(
        [200, 160],
        vec![
            align_rect_path(1, 20., 10., 40., 30., 10.),
            align_rect_path(2, 60., 40., 80., 60., 0.),
            align_rect_path(3, 120., 90., 150., 110., 4.),
        ],
    );
    assert!(!s.command(CommandId::AlignToCanvas).selected);
    let move_edit = s.engine.document().move_layers_edit(&[(layer, [10, -5])]).unwrap();
    s.layer_edit(move_edit).unwrap();

    assert_eq!(shape_doc_bounds(&s, layer, 1), [25., 0., 55., 30.]);
    assert_eq!(shape_doc_bounds(&s, layer, 2), [70., 35., 90., 55.]);
    assert_eq!(shape_doc_bounds(&s, layer, 3), [128., 83., 162., 107.]);

    invoke(&mut s, CommandId::AlignLeft);
    assert_eq!(shape_doc_bounds(&s, layer, 1)[0], 25.);
    assert_eq!(shape_doc_bounds(&s, layer, 2)[0], 25.);
    assert_eq!(shape_doc_bounds(&s, layer, 3)[0], 25.);

    let before_repeat = s.engine.document().clone();
    let checkpoint = s.engine.checkpoint();
    invoke(&mut s, CommandId::AlignLeft);
    assert_eq!(s.engine.document(), &before_repeat);
    assert_eq!(s.engine.checkpoint(), checkpoint);

    invoke(&mut s, CommandId::Undo);
    assert_eq!(shape_doc_bounds(&s, layer, 2), [70., 35., 90., 55.]);
    invoke(&mut s, CommandId::Redo);
    assert_eq!(shape_doc_bounds(&s, layer, 2)[0], 25.);
    invoke(&mut s, CommandId::Undo);

    invoke(&mut s, CommandId::SpaceEvenlyAcross);
    let b1 = shape_doc_bounds(&s, layer, 1);
    let b2 = shape_doc_bounds(&s, layer, 2);
    let b3 = shape_doc_bounds(&s, layer, 3);
    assert_eq!(b1[0], 25.);
    assert_eq!(b3[2], 162.);
    assert!(((b2[0] - b1[2]) - (b3[0] - b2[2])).abs() <= 1. / 128.);

    invoke(&mut s, CommandId::AlignToCanvas);
    assert!(s.command(CommandId::AlignToCanvas).selected);
    invoke(&mut s, CommandId::AlignRight);
    assert_eq!(shape_doc_bounds(&s, layer, 1)[2], 200.);
    assert_eq!(shape_doc_bounds(&s, layer, 2)[2], 200.);
    assert_eq!(shape_doc_bounds(&s, layer, 3)[2], 200.);

    invoke(&mut s, CommandId::AlignToCanvas);
    assert!(!s.command(CommandId::AlignToCanvas).selected);
    s.select_vector_items(layer, std::collections::BTreeSet::from([layer_core::authored::vector::ItemId(2)])).unwrap();
    let sel = layer_core::Selection::polygon(vec![
        Point { x: 40., y: 20. }, Point { x: 100., y: 20. }, Point { x: 100., y: 80. }, Point { x: 40., y: 80. },
    ]).unwrap();
    let mut working = s.engine.document().working.clone();
    working.selection = Some(sel.clone());
    s.layer_edit(layer_core::Edit::Working(working)).unwrap();
    invoke(&mut s, CommandId::AlignCenter);
    let b2 = shape_doc_bounds(&s, layer, 2);
    assert_eq!(0.5 * (b2[0] + b2[2]), 70.);
    assert_eq!(s.engine.document().working.selection.as_ref(), Some(&sel));
}

#[test]
fn align_shapes_refuses_locked_layer_and_non_alone_vector_selection() {
    let (mut s, layer) = align_vector_session(
        [200, 160],
        vec![align_rect_path(1, 20., 20., 40., 40., 0.), align_rect_path(2, 80., 20., 100., 40., 0.)],
    );
    assert!(!s.command(CommandId::SpaceEvenlyAcross).enabled);
    assert!(s.command_disabled_reason(CommandId::SpaceEvenlyAcross).is_some());

    let paint = s.engine.document().scene().order().iter().copied()
        .find(|&h| s.engine.document().scene().occurrence(h).is_some_and(|o| o.kind() == LayerKind::Paint))
        .unwrap();
    let paint_id = occurrence_token(paint);
    let before = shape_doc_bounds(&s, layer, 2);
    self::layer(&mut s, LayerAction::SelectRow { id: paint_id, extend: false, toggle: false });
    assert!(s.align_shape_layer().is_none(), "ticking only photo B must not target shapes on A");
    assert_eq!(shape_doc_bounds(&s, layer, 2), before);

    let layer_id = occurrence_token(layer);
    self::layer(&mut s, LayerAction::SelectRow { id: layer_id, extend: false, toggle: false });
    self::layer(&mut s, LayerAction::Lock { id: layer_id, value: true });
    assert!(!s.command(CommandId::AlignLeft).enabled);
    assert_eq!(
        s.command_disabled_reason(CommandId::AlignLeft).as_deref(),
        Some(s.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).as_ref())
    );
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::AlignLeft }).is_err());
    assert_eq!(shape_doc_bounds(&s, layer, 2), before);
}

#[test]
fn align_commands_have_no_default_shortcuts_and_are_shortcut_assignable() {
    let s = session(Platform::Gtk);
    for command in [
        CommandId::AlignLeft, CommandId::AlignCenter, CommandId::AlignRight,
        CommandId::AlignTop, CommandId::AlignMiddle, CommandId::AlignBottom,
        CommandId::SpaceEvenlyAcross, CommandId::SpaceEvenlyDown, CommandId::AlignToCanvas,
    ] {
        assert!(s.state.settings.keys(&command.shortcut_id()).is_empty(), "{command:?} must have no default shortcut");
    }
    let (mut s, layer) = align_vector_session(
        [200, 160],
        vec![align_rect_path(1, 20., 20., 40., 40., 0.), align_rect_path(2, 80., 20., 100., 40., 0.)],
    );
    invoke(&mut s, CommandId::KeyboardShortcuts);
    record_shortcut(&mut s, &CommandId::AlignLeft.shortcut_id(), ("l", "l"), true);
    let confirm = s.preferences().unwrap().capture.unwrap().confirm_action();
    preference(&mut s, confirm);
    s.state.settings_open = false;
    assert!(key(&mut s, ("l", "l"), true, true, false).handled);
    assert_eq!(shape_doc_bounds(&s, layer, 2)[0], 20.);
}

fn reply_align_bounds(s: &mut UiSession<Recorder>, mut map: impl FnMut(OccurrenceHandle) -> layer_core::Rect) -> Vec<OccurrenceHandle> {
    let mut requested = Vec::new();
    for tick in 1..=16 {
        if !s.content_bounds.busy() { break; }
        let req = s.engine.backend().bounds_requests.last().cloned().expect("align bounds request");
        let layer_core::ContentScope::AlignTarget(handle) = req.scope else {
            panic!("expected AlignTarget scope, got {:?}", req.scope);
        };
        requested.push(handle);
        s.engine.backend_mut().bounds_reply = Some(Ok(map(handle)));
        s.frame(tick, tick).unwrap();
    }
    assert!(!s.content_bounds.busy(), "align bounds queue did not finish");
    requested
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> layer_core::Rect {
    layer_core::Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } }
}

fn align_test_source(extent: [u32; 2]) -> std::sync::Arc<layer_core::color::source::SourceImage> {
    use layer_core::color::{ColorProfile, RgbSpace, SampleDepth, source::{SourceBuilder, SourceChannels, SourceInterpretation}};
    let interp = SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth: SampleDepth::U8,
        profile: ColorProfile::Builtin(RgbSpace::Srgb),
        profile_assumed: false,
    };
    let mut builder = SourceBuilder::new(extent, interp, 1 << 20).unwrap();
    let row = vec![255u8; extent[0] as usize * 4];
    for _ in 0..extent[1] { builder.push_row(&row).unwrap(); }
    std::sync::Arc::new(builder.finish().unwrap())
}

fn stamp_paint_marker(s: &mut UiSession<Recorder>, handle: OccurrenceHandle) {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TILE_SIZE, TileBlob, TileKey};
    let doc = s.engine.document();
    let Some(target) = doc.scene().source_target(handle).filter(|t| matches!(t, SourceTarget::Paint(_))) else {
        return;
    };
    let descriptor = doc.composition().color.paint_descriptor();
    let blob = TileBlob::encode(descriptor, &vec![255u8; (TILE_SIZE * TILE_SIZE * 4) as usize]).unwrap();
    let revision = RasterRevision::backed(RasterData {
        tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, RasterTile::backed(blob))].into(),
        watercolor: None,
    });
    s.layer_edit(layer_core::Edit::SetRaster { target, revision }).unwrap();
}

fn layer_doc_pos(s: &UiSession<Recorder>, handle: OccurrenceHandle) -> [i64; 2] {
    let doc = s.engine.document();
    let offset = doc.scene().occurrence(handle).unwrap().offset;
    let Some(SourceTarget::Paint(paint)) = doc.scene().source_target(handle) else {
        return offset;
    };
    let data = doc.artwork.paint.get(paint).unwrap().raster.try_data().unwrap().unwrap();
    let Some(tile) = data.tiles.keys().next() else {
        return offset;
    };
    [
        offset[0] + i64::from(tile.coordinate[0]) * i64::from(layer_core::raster::TILE_SIZE),
        offset[1] + i64::from(tile.coordinate[1]) * i64::from(layer_core::raster::TILE_SIZE),
    ]
}

fn add_named_paint(s: &mut UiSession<Recorder>, name: &str) -> OccurrenceHandle {
    self::layer(s, LayerAction::New { group: false, clipped: false });
    let handle = s.engine.document().working.occurrence.unwrap();
    let mut occ = s.engine.document().scene().occurrence(handle).unwrap().clone();
    occ.name = name.into();
    let edit = layer_core::Edit::Occurrence(
        layer_core::authored::RecordChange::replace(&s.engine.document().artwork.occurrences, handle, Some(occ)).unwrap(),
    );
    s.layer_edit(edit).unwrap();
    stamp_paint_marker(s, handle);
    handle
}

fn select_handles(s: &mut UiSession<Recorder>, handles: &[OccurrenceHandle]) {
    let mut working = s.engine.document().working.clone();
    working.occurrence = handles.first().copied();
    working.layer_selection = handles.iter().copied().collect();
    working.layer_anchor = working.occurrence;
    working.target = working.occurrence.and_then(|h| s.engine.document().scene().source_target(h));
    s.layer_edit(layer_core::Edit::Working(working)).unwrap();
}

#[test]
fn align_layers_covers_paint_image_vector_folder_child_clip_masks_filter_hidden_empty_paper_and_off_canvas() {
    let mut doc = Document::new(
        layer_core::authored::PortableId::random(),
        200,
        160,
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    let paint = doc.scene().order()[0];
    let paper = doc.bottom_paper().unwrap();
    let (_, vec_edit) = doc.create_vector_layer_edit(
        "VecLayer",
        layer_core::authored::vector::VectorObject::from_records(vec![
            layer_core::authored::vector::Record::Path(align_rect_path(1, 20., 20., 40., 40., 0.)),
        ]),
        None,
        0,
    ).unwrap();
    doc.apply(vec_edit).unwrap();
    let vec_layer = doc.scene().order().iter().copied().find(|&h| doc.scene().vector_layer(h).is_some()).unwrap();
    let mut s = launched(UiSession::new(Recorder { tiled_sources: true, ..Default::default() }, doc, [1600, 1000], Platform::Gtk).unwrap());
    stamp_paint_marker(&mut s, paint);

    let image_src = align_test_source([30, 20]);
    let img_obj = layer_core::authored::ImageObject {
        image: layer_core::authored::Image::new(image_src),
        affine: layer_core::authored::Affine64([1., 0., 0., 1., 10., 10.]),
        interpolation: Default::default(),
        vector: None,
    };
    let (img_roots, img_edit) = s.engine.document().import_object_layers_edit(vec![("Photo".into(), img_obj)], None, 0).unwrap();
    s.layer_edit(img_edit).unwrap();
    let image_layer = img_roots[0];

    let hidden = add_named_paint(&mut s, "Hidden");
    self::layer(&mut s, LayerAction::Visibility { id: occurrence_token(hidden), value: false });
    let empty = add_named_paint(&mut s, "Empty");
    let child = add_named_paint(&mut s, "Child");
    select_handles(&mut s, &[child]);
    self::layer(&mut s, LayerAction::GroupSelected);
    let folder = s.engine.document().working.occurrence.unwrap();

    select_handles(&mut s, &[paint]);
    let base = add_named_paint(&mut s, "Base");
    select_handles(&mut s, &[base]);
    self::layer(&mut s, LayerAction::New { group: false, clipped: true });
    let clipped_sel = s.engine.document().working.occurrence.unwrap();
    stamp_paint_marker(&mut s, clipped_sel);
    self::layer(&mut s, LayerAction::New { group: false, clipped: true });
    let clipped_unsel = s.engine.document().working.occurrence.unwrap();
    stamp_paint_marker(&mut s, clipped_unsel);

    let filter = {
        s.dispatch(UiAction::Effect {
            action: EffectAction::InsertAttached {
                effect: "gaussian_blur".into(),
                owner: occurrence_token(base),
                epoch: s.state.document_file.epoch,
            },
        }).unwrap();
        s.engine.document().working.occurrence.unwrap()
    };

    select_handles(&mut s, &[paint, vec_layer, image_layer, folder, child, base, clipped_sel, hidden, empty, paper, filter]);
    s.dispatch(UiAction::Invoke { command: CommandId::AlignLeft }).unwrap();
    let measured = reply_align_bounds(&mut s, |h| {
        if h == paint { rect(-20., 10., 10., 40.) }
        else if h == vec_layer { rect(40., 20., 60., 40.) }
        else if h == image_layer { rect(10., 10., 40., 30.) }
        else if h == folder { rect(50., 30., 80., 60.) }
        else if h == base { rect(30., 40., 70., 80.) }
        else if h == empty { layer_core::Rect::EMPTY }
        else { panic!("unexpected layer measured: {h:?}") }
    });
    assert!(!measured.contains(&child), "folder+child collapses to folder");
    assert!(!measured.contains(&clipped_sel), "selected clipped layer moves with selected base without being measured");
    assert!(!measured.contains(&hidden) && !measured.contains(&paper) && !measured.contains(&filter));

    assert_eq!(layer_doc_pos(&s, paint), [0, 0]);
    assert_eq!(layer_doc_pos(&s, vec_layer), [-60, 0]);
    assert_eq!(layer_doc_pos(&s, image_layer), [-30, 0]);
    assert_eq!(layer_doc_pos(&s, folder), [-70, 0]);
    assert_eq!(layer_doc_pos(&s, child), [0, 0]);
    assert_eq!(layer_doc_pos(&s, base), [-50, 0]);
    assert_eq!(layer_doc_pos(&s, clipped_sel), [-50, 0]);
    assert_eq!(layer_doc_pos(&s, clipped_unsel), [0, 0]);
    assert_eq!(layer_doc_pos(&s, empty), [0, 0]);
    assert!(s.engine.document().extents_cover_canvas());

    invoke(&mut s, CommandId::Undo);
    assert_eq!(layer_doc_pos(&s, base), [0, 0]);
    assert_eq!(layer_doc_pos(&s, clipped_sel), [0, 0]);
    assert_eq!(layer_doc_pos(&s, folder), [0, 0]);
    invoke(&mut s, CommandId::Redo);
    assert_eq!(layer_doc_pos(&s, base), [-50, 0]);
    assert_eq!(layer_doc_pos(&s, clipped_sel), [-50, 0]);

    select_handles(&mut s, &[clipped_sel]);
    s.dispatch(UiAction::Invoke { command: CommandId::AlignRight }).unwrap();
    let measured = reply_align_bounds(&mut s, |_| rect(10., 10., 40., 40.));
    assert_eq!(measured, [clipped_sel]);
    assert_eq!(layer_doc_pos(&s, clipped_sel), [110, 0]);
    assert_eq!(layer_doc_pos(&s, base), [-50, 0]);
    assert!(s.engine.document().extents_cover_canvas());

    self::layer(&mut s, LayerAction::AddMask { id: occurrence_token(paint), replace: false });
    select_handles(&mut s, &[paint]);
    s.dispatch(UiAction::Invoke { command: CommandId::AlignRight }).unwrap();
    reply_align_bounds(&mut s, |_| rect(-20., 10., 10., 40.));
    assert_eq!(layer_doc_pos(&s, paint), [190, 0]);
    let linked_mask_extent = s.engine.document().target_extent(
        layer_core::SourceTarget::Coverage(s.engine.document().scene().occurrence(paint).unwrap().mask.as_ref().unwrap().source),
    );
    assert!(linked_mask_extent[0] >= 200);
    assert!(s.engine.document().extents_cover_canvas());
    self::layer(&mut s, LayerAction::LinkMask { id: occurrence_token(paint), value: false });
    s.dispatch(UiAction::Invoke { command: CommandId::AlignLeft }).unwrap();
    reply_align_bounds(&mut s, |_| rect(170., 10., 200., 40.));
    assert_eq!(layer_doc_pos(&s, paint), [20, 0]);

    select_handles(&mut s, &[empty]);
    s.dispatch(UiAction::Invoke { command: CommandId::AlignCenter }).unwrap();
    reply_align_bounds(&mut s, |_| layer_core::Rect::EMPTY);
    assert_eq!(s.state.notice.as_ref().map(|n| n.text.as_ref()), Some(s.localization().text(MessageId::COMMANDS_ALIGN_NOTHING_TO_MOVE).as_ref()));

    let mut fresh = session(Platform::Gtk);
    let fresh_paint = fresh.engine.document().scene().order()[0];
    self::layer(&mut fresh, LayerAction::SelectAllLayers { selected: true });
    assert!(fresh.command(CommandId::AlignCenter).enabled);
    fresh.dispatch(UiAction::Invoke { command: CommandId::AlignCenter }).unwrap();
    let measured = reply_align_bounds(&mut fresh, |_| rect(0., 0., 100., 100.));
    assert_eq!(measured, [fresh_paint]);
}

#[test]
fn align_layers_queues_quick_commands_forgets_after_drain_and_drops_on_interrupt() {
    let doc = Document::new(
        layer_core::authored::PortableId::random(),
        200,
        160,
        layer_core::DocumentNames { paint: "A".into(), paper: "Paper".into() },
    );
    let a = doc.scene().order()[0];
    let mut s = launched(UiSession::new(Recorder { tiled_sources: true, ..Default::default() }, doc, [1600, 1000], Platform::Gtk).unwrap());
    stamp_paint_marker(&mut s, a);
    let b = add_named_paint(&mut s, "B");
    select_handles(&mut s, &[a, b]);

    s.dispatch(UiAction::Invoke { command: CommandId::AlignCenter }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::AlignMiddle }).unwrap();
    let requests_before = s.engine.backend().bounds_requests.len();
    assert_eq!(requests_before, 1);
    let measured = reply_align_bounds(&mut s, |h| if h == a { rect(0., 0., 40., 20.) } else { rect(80., 100., 120., 140.) });
    assert_eq!(measured, [b, a]);

    assert_eq!(layer_doc_pos(&s, a), [40, 60]);
    assert_eq!(layer_doc_pos(&s, b), [-40, -50]);
    assert!(s.engine.document().extents_cover_canvas());
    invoke(&mut s, CommandId::Undo);
    assert_eq!(layer_doc_pos(&s, a), [40, 0]);
    assert_eq!(layer_doc_pos(&s, b), [-40, 0]);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(layer_doc_pos(&s, a), [0, 0]);
    assert_eq!(layer_doc_pos(&s, b), [0, 0]);

    let count_after_drain = s.engine.backend().bounds_requests.len();
    s.dispatch(UiAction::Invoke { command: CommandId::AlignLeft }).unwrap();
    assert!(s.engine.backend().bounds_requests.len() > count_after_drain, "measured boxes must be forgotten once queue empties");
    let before_interrupt = s.engine.document().clone();
    let sel = layer_core::Selection::polygon(vec![
        Point { x: 10., y: 10. }, Point { x: 50., y: 10. }, Point { x: 50., y: 50. }, Point { x: 10., y: 50. },
    ]).unwrap();
    let mut working = s.engine.document().working.clone();
    working.selection = Some(sel);
    s.layer_edit(layer_core::Edit::Working(working)).unwrap();
    s.engine.backend_mut().bounds_reply = Some(Ok(rect(0., 0., 40., 20.)));
    s.frame(10, 10).unwrap();
    assert!(!s.content_bounds.busy());
    assert_eq!(layer_doc_pos(&s, a), [0, 0]);
    assert_eq!(layer_doc_pos(&s, b), [0, 0]);
    assert_eq!(s.engine.document().scene().occurrence(a).unwrap().offset, before_interrupt.scene().occurrence(a).unwrap().offset);

    s.dispatch(UiAction::Invoke { command: CommandId::AlignLeft }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::AlignTop }).unwrap();
    assert!(!s.painted_for_switch(true), "the drawing is not left before its layers are aligned");
    let _ = add_named_paint(&mut s, "EditDuringMeasure");
    s.engine.backend_mut().bounds_reply = Some(Ok(rect(0., 0., 40., 20.)));
    s.frame(11, 11).unwrap();
    assert!(!s.content_bounds.busy());
    assert_eq!(layer_doc_pos(&s, a), [0, 0]);
    assert_eq!(layer_doc_pos(&s, b), [0, 0]);
}

#[test]
fn align_layers_waits_for_wet_watercolor_refuses_any_locked_member_and_beats_shape_selection_when_photo_ticked() {
    let (mut s, wet_target, mut frame) = watercolor_session(false);
    let wet_layer = s.engine.document().target_owner(wet_target).unwrap();
    let before_domain = s.engine.document().target_extent(wet_target);
    assert!(s.engine.wet_washes().iter().any(|(t, _)| *t == wet_target));
    s.dispatch(UiAction::Invoke { command: CommandId::AlignRight }).unwrap();
    assert!(s.content_bounds.busy());
    for _ in 0..4 { frame(&mut s); }
    assert!(!s.engine.wet_washes().iter().any(|(t, _)| *t == wet_target));
    reply_align_bounds(&mut s, |_| rect(10., 10., 60., 60.));
    let canvas_w = i64::from(s.engine.document().composition().size[0]);
    let after_offset = s.engine.document().scene().occurrence(wet_layer).unwrap().offset;
    let after_domain = s.engine.document().target_extent(wet_target);
    assert_eq!(after_offset[0] + i64::from(after_domain[0] - before_domain[0]), canvas_w - 60);
    assert_eq!(after_offset[1], 0);
    assert!(s.engine.document().extents_cover_canvas());

    let (mut s, vec_layer) = align_vector_session(
        [200, 160],
        vec![align_rect_path(1, 20., 20., 40., 40., 0.), align_rect_path(2, 80., 20., 100., 40., 0.)],
    );
    let photo = s.engine.document().scene().order().iter().copied()
        .find(|&h| s.engine.document().scene().occurrence(h).is_some_and(|o| o.kind() == LayerKind::Paint))
        .unwrap();
    stamp_paint_marker(&mut s, photo);
    let shape_before = shape_doc_bounds(&s, vec_layer, 2);
    self::layer(&mut s, LayerAction::SelectRow { id: occurrence_token(photo), extend: false, toggle: false });
    s.dispatch(UiAction::Invoke { command: CommandId::AlignRight }).unwrap();
    let measured = reply_align_bounds(&mut s, |_| rect(10., 10., 50., 50.));
    assert_eq!(measured, [photo]);
    assert_eq!(layer_doc_pos(&s, photo), [150, 0]);
    assert_eq!(shape_doc_bounds(&s, vec_layer, 2), shape_before);

    invoke(&mut s, CommandId::KeyboardShortcuts);
    record_shortcut(&mut s, &CommandId::AlignLeft.shortcut_id(), ("l", "l"), true);
    let confirm = s.preferences().unwrap().capture.unwrap().confirm_action();
    preference(&mut s, confirm);
    s.state.settings_open = false;
    assert!(key(&mut s, ("l", "l"), true, true, false).handled);
    let measured = reply_align_bounds(&mut s, |_| rect(160., 10., 200., 50.));
    assert_eq!(measured, [photo]);
    assert_eq!(layer_doc_pos(&s, photo), [-10, 0]);
    assert_eq!(shape_doc_bounds(&s, vec_layer, 2), shape_before);

    self::layer(&mut s, LayerAction::Lock { id: occurrence_token(vec_layer), value: true });
    select_handles(&mut s, &[photo, vec_layer]);
    assert!(!s.command(CommandId::AlignLeft).enabled);
    assert_eq!(
        s.command_disabled_reason(CommandId::AlignLeft).as_deref(),
        Some(s.localization().text(MessageId::COMMANDS_A_SELECTED_LAYER_IS_LOCKED).as_ref())
    );
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::AlignLeft }).is_err());
    assert_eq!(layer_doc_pos(&s, photo), [-10, 0]);
}

#[test]
fn align_menus_appear_in_edit_layers_row_and_vector_bar_with_search_and_canvas_toggle() {
    fn find_submenu<'a>(sections: &'a [Vec<ContextMenuItem>], label: &str) -> Option<&'a ContextMenuItem> {
        sections.iter().flatten().find(|item| item.label == label && !item.sections.is_empty())
    }
    let (mut s, vec_layer) = align_vector_session(
        [200, 160],
        vec![align_rect_path(1, 20., 20., 40., 40., 0.), align_rect_path(2, 80., 20., 100., 40., 0.)],
    );
    let align_label = s.localization().text(MessageId::MENU_ALIGN).to_string();
    let edit = s.application_menu(ApplicationMenu::Edit);
    let edit_align = find_submenu(&edit.sections, &align_label).expect("Edit > Align submenu");
    assert_eq!(edit_align.sections.len(), 4);
    assert_eq!(edit_align.sections[3][0].selected, Some(false));
    invoke(&mut s, CommandId::AlignToCanvas);
    let edit_after = s.application_menu(ApplicationMenu::Edit);
    assert_eq!(find_submenu(&edit_after.sections, &align_label).unwrap().sections[3][0].selected, Some(true));
    assert!(find_submenu(&s.application_menu(ApplicationMenu::Layer).sections, &align_label).is_none());

    let bar = s.state.canvas_bar.clone().expect("vector paths bar");
    assert_eq!(bar.context.kind, CanvasBarKind::VectorPaths);
    let bar_more = s.canvas_bar_more_raw_sections(bar.context);
    assert!(find_submenu(&bar_more, &align_label).is_some(), "VectorPaths More menu includes Align");

    let row_menu = s.layer_menu(occurrence_token(vec_layer), false).unwrap();
    assert!(find_submenu(&row_menu.sections, &align_label).is_some(), "movable layer menu includes Align");

    let paper = s.engine.document().bottom_paper().unwrap();
    select_handles(&mut s, &[paper]);
    let paper_menu = s.layer_menu(occurrence_token(paper), false).unwrap();
    assert!(find_submenu(&paper_menu.sections, &align_label).is_none(), "solo Paper menu omits Align");

    self::layer(&mut s, LayerAction::SelectAllLayers { selected: true });
    let multi_paper_menu = s.layer_menu(occurrence_token(paper), false).unwrap();
    assert!(find_submenu(&multi_paper_menu.sections, &align_label).is_some(), "multi-selected menu includes Align");

    s.dispatch(UiAction::Effect {
        action: EffectAction::Insert { effect: "gaussian_blur".into() },
    }).unwrap();
    let filter = s.engine.document().working.occurrence.unwrap();
    select_handles(&mut s, &[filter]);
    let filter_menu = s.layer_menu(occurrence_token(filter), false).unwrap();
    assert!(find_submenu(&filter_menu.sections, &align_label).is_none(), "solo filter layer menu omits Align");

    invoke(&mut s, CommandId::SearchCommands);
    for (query, expected) in [
        ("align left", CommandId::AlignLeft),
        ("space evenly across", CommandId::SpaceEvenlyAcross),
        ("align to canvas", CommandId::AlignToCanvas),
    ] {
        s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: query.into() } }).unwrap();
        let label = expected.localized_label(s.localization());
        let results = &s.state.command_search.as_ref().unwrap().results;
        assert!(results.iter().any(|r| r.label == label.as_ref() && r.location.contains(&align_label)), "{query} missing {expected:?}");
    }
}
