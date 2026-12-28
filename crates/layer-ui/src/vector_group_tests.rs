fn balloon_and_text_records(balloon_id: u64, text_id: u64, x: f64, y: f64) -> (layer_core::authored::vector::Record, layer_core::authored::vector::Record, Vec<layer_core::authored::vector::Slot>) {
    use layer_core::authored::{Affine64, Resource, text::*, vector::*};
    let body = BalloonBody {
        key: 1,
        frame: [x - 60.0, y - 35.0, 120.0, 70.0],
        rotation: 0.0,
        pin: [0.0, 0.0],
        scale: 1.0,
        kind: BalloonBodyKind::Ellipse,
    };
    let recipe = BalloonRecipe { next_key: 2, bodies: Box::from([body.clone()]), tails: Box::default() };
    let (geo, rule) = body.outline().unwrap();
    let style = Arc::new(Style::new(vec![
        PaintEntry::Fill(Fill { paint: Paint::color(layer_core::color::RgbColor::WHITE), unknown: None }),
        PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 2.0)),
    ]));
    let mut path = PathItem::new(ItemId(balloon_id), Arc::new(geo), style);
    path.fill_rule = rule;
    path.balloon = Some(Arc::new(recipe));

    let mut cs = CharStyle::new(0);
    cs.size = Some(18.0);
    let story = Story::plain("Hi", FontDescriptor::new(vec!["Arimo".into()]), cs, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
    let frame = Frame::area(vec![Region {
        operands: Box::from([Operand::Linked { link: 0, part_key: 1 }]),
        padding: Padding::Disk(6.0),
    }]);
    let result = TextResult::waiting(TextRange::new(0, 2));
    let mut text = TextItem::new(ItemId(text_id), 0, 1, frame.canonical_encode().unwrap().into());
    text.placement = Affine64([1.0, 0.0, 0.0, 1.0, x - 40.0, y - 20.0]);
    text.links = Box::from([ItemId(balloon_id)]);
    let slots = vec![
        Slot::TextStory(Resource::from(story.canonical_encode().unwrap())),
        Slot::TextResult(Resource::from(layer_core::package::text_result::encode_result(&result))),
    ];
    (Record::Path(path), Record::Text(Box::new(text)), slots)
}

#[test]
fn vector_group_and_ungroup_keep_order_selection_undo_and_block_effects() {
    use layer_core::authored::{Affine64, text::*, vector::*};
    let (mut s, layer) = vector_session();
    let obj = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let sel = |s: &UiSession<Recorder>| s.selected_vector_items().map(|v| (*v.items).clone());
    let p1 = straight(1, &[[100., 100.], [200., 100.], [200., 200.]], true);
    let p2 = straight(2, &[[300., 100.], [400., 100.], [400., 200.]], true);
    let p3 = straight(3, &[[500., 100.], [600., 100.], [600., 200.]], true);
    put_paths(&mut s, layer, vec![p1, p2, p3]);
    invoke(&mut s, CommandId::Move);

    assert_eq!(s.state.settings.action_keys(&UiAction::Layer { action: LayerAction::GroupSelected }, Platform::Gtk),
        vec![KeyChord::new("g", Modifiers { command: true, ..Modifiers::default() })]);
    assert!(s.state.settings.action_keys(&UiAction::Invoke { command: CommandId::GroupObjects }, Platform::Gtk).is_empty());
    assert!(s.state.settings.action_keys(&UiAction::Invoke { command: CommandId::UngroupObjects }, Platform::Gtk).is_empty());

    s.select_vector_items(layer, [ItemId(1)].into()).unwrap();
    assert!(!s.command(CommandId::GroupObjects).enabled);
    assert_eq!(s.command(CommandId::GroupObjects).disabled_reason.as_deref(),
        Some(s.localization().text(MessageId::COMMANDS_SELECT_ITEMS_TO_GROUP).as_ref()));
    assert!(!s.command(CommandId::UngroupObjects).enabled);

    s.select_vector_items(layer, [ItemId(1), ItemId(3)].into()).unwrap();
    s.update_canvas_bar(None);
    assert!(s.command(CommandId::GroupObjects).enabled);
    let edit_menu = s.application_menu(ApplicationMenu::Edit);
    assert!(edit_menu.sections.iter().flatten().any(|i| i.action == Some(UiAction::Invoke { command: CommandId::GroupObjects })));
    let bar = s.state.canvas_bar.as_ref().expect("VectorPaths bar");
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    assert!(more.sections.iter().flatten().any(|i| i.label == s.command(CommandId::GroupObjects).label.as_ref()));
    assert!(more.sections.iter().flatten().any(|i| i.label == s.command(CommandId::UngroupObjects).label.as_ref()));

    let before = obj(&s);
    let before_bounds = before.items_bounds(&[ItemId(1), ItemId(3)].into());
    let cp = s.engine.checkpoint();
    invoke(&mut s, CommandId::GroupObjects);
    let grouped_sel = sel(&s).expect("group selected after Group");
    assert_eq!(grouped_sel.len(), 1);
    let gid = *grouped_sel.iter().next().unwrap();
    let grouped = obj(&s);
    assert!(grouped.is_group(gid));
    assert_eq!(grouped.items_bounds(&grouped_sel), before_bounds);
    let order: Vec<Option<ItemId>> = grouped.records().map(|(_, r)| r.id()).collect();
    assert_eq!(order, vec![Some(gid), Some(ItemId(1)), Some(ItemId(3)), None, Some(ItemId(2))]);
    assert!(s.command(CommandId::UngroupObjects).enabled);
    assert!(!s.command(CommandId::ReversePath).enabled);
    assert!(!s.command(CommandId::SimplifyPaths).enabled);

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.checkpoint(), cp, "Group is one undo step");
    assert_eq!(obj(&s), before);
    assert_eq!(sel(&s), Some([ItemId(1), ItemId(3)].into()));
    invoke(&mut s, CommandId::Redo);
    assert_eq!(sel(&s), Some([gid].into()));

    let shifted = obj(&s).transform_items(&[gid].into(), Affine64([1., 0., 0., 1., 40., 25.]), true).unwrap();
    s.layer_edit(s.engine.document().vector_object_edit(layer, shifted).unwrap()).unwrap();
    let moved_bounds = obj(&s).items_bounds(&[gid].into());
    let cp_u = s.engine.checkpoint();
    invoke(&mut s, CommandId::UngroupObjects);
    assert_eq!(sel(&s), Some([ItemId(1), ItemId(3)].into()), "Ungroup selects its parts");
    assert!(!obj(&s).is_group(gid));
    assert_eq!(obj(&s).items_bounds(&[ItemId(1), ItemId(3)].into()), moved_bounds);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.checkpoint(), cp_u, "Ungroup is one undo step");
    assert!(obj(&s).is_group(gid));
    assert_eq!(sel(&s), Some([gid].into()));
    invoke(&mut s, CommandId::Redo);
    assert_eq!(sel(&s), Some([ItemId(1), ItemId(3)].into()));

    invoke(&mut s, CommandId::GroupObjects);
    let gid2 = *sel(&s).unwrap().iter().next().unwrap();
    let clip_geo = PathGeometry::new(vec![Subpath::new(&[[0., 0.], [500., 0.], [500., 500.], [0., 500.]].map(Anchor::corner), true)]).unwrap();
    let step_list = Arc::new(StepList::new(vec![
        StepEntry::Map { op: Arc::new(StepOp::Affine(Affine64([1., 0., 0., 1., 5., 0.]))), unknown: None },
        StepEntry::Contents { unknown: None },
    ]));
    for blocked in [
        obj(&s).set_group_opacity(gid2, 0.5).unwrap(),
        obj(&s).set_item_clip(gid2, Some(Arc::new((clip_geo, FillRule::NonZero)))).unwrap(),
        obj(&s).set_item_steps(gid2, Some(step_list)).unwrap(),
    ] {
        s.layer_edit(s.engine.document().vector_object_edit(layer, blocked).unwrap()).unwrap();
        s.select_vector_items(layer, [gid2].into()).unwrap();
        assert!(!s.command(CommandId::UngroupObjects).enabled);
        assert_eq!(s.command(CommandId::UngroupObjects).disabled_reason.as_deref(),
            Some(s.localization().text(MessageId::COMMANDS_GROUP_CANNOT_UNGROUP).as_ref()));
    }
}

#[test]
fn vector_group_click_marquee_hover_transform_arrange_delete_and_svg() {
    use layer_core::{authored::vector::*, package::{ImmutableBacking, codec::{OpenOutcome, PreparedPackage, open}}};
    use std::sync::atomic::AtomicBool;
    let (mut s, layer) = vector_session();
    let obj = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let sel = |s: &UiSession<Recorder>| s.selected_vector_items().map(|v| (*v.items).clone());
    let p1 = straight(1, &[[100., 100.], [160., 100.], [160., 160.]], true);
    let p2 = straight(2, &[[360., 100.], [420., 100.], [420., 160.]], true);
    let p3 = straight(3, &[[100., 300.], [160., 300.], [160., 360.]], true);
    put_paths(&mut s, layer, vec![p1, p2, p3]);
    invoke(&mut s, CommandId::Move);
    s.select_vector_items(layer, [ItemId(1), ItemId(2)].into()).unwrap();
    invoke(&mut s, CommandId::GroupObjects);
    let gid = *sel(&s).unwrap().iter().next().unwrap();
    s.deselect_vector_items().unwrap();

    let click_p1 = surface_at(&s, [130., 120.]);
    press(&mut s, 100, &[click_p1, click_p1]);
    assert_eq!(sel(&s), Some([gid].into()), "click on part selects whole group");
    let frame_bounds = s.selected_vector_bounds().unwrap();
    assert!(frame_bounds[0] <= 105. && frame_bounds[2] >= 415., "frame covers whole group: {frame_bounds:?}");

    s.deselect_vector_items().unwrap();
    let m0 = surface_at(&s, [80., 80.]);
    let m1 = surface_at(&s, [180., 180.]);
    press(&mut s, 200, &[m0, m1]);
    assert_eq!(sel(&s), Some([gid].into()), "marquee over one part takes whole group");

    let mut hover = event(&s, 5, PenPhase::Hover, 0.);
    hover.tool = layer_engine::ToolKind::Mouse;
    hover.surface_position = click_p1;
    s.cursor.event = Some(hover);
    let mut segs = Vec::new();
    s.append_hovered_vector_path(layer, &mut segs);
    let p2_screen = s.document_to_logical()(Point { x: 390., y: 100. });
    assert!(segs.iter().any(|seg| (seg.from[0] - p2_screen[0]).abs() < 30. || (seg.to[0] - p2_screen[0]).abs() < 30.),
        "hovering part 1 highlights part 2 of the same group");

    let before_x = s.selected_vector_bounds().unwrap()[0];
    let d0 = surface_at(&s, [130., 120.]);
    let d1 = surface_at(&s, [180., 120.]);
    press(&mut s, 400, &[d0, d1]);
    assert!((s.selected_vector_bounds().unwrap()[0] - (before_x + 50.)).abs() < 2.0);
    s.select_vector_items(layer, [gid, ItemId(3)].into()).unwrap();
    assert!(s.command(CommandId::AlignLeft).enabled);
    invoke(&mut s, CommandId::AlignLeft);
    assert!((obj(&s).items_bounds(&[gid].into()).unwrap()[0] - obj(&s).items_bounds(&[ItemId(3)].into()).unwrap()[0]).abs() < 1.0);
    s.select_vector_items(layer, [gid].into()).unwrap();
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    invoke(&mut s, CommandId::SendBackward);
    let rec_ids: Vec<Option<ItemId>> = obj(&s).records().map(|(_, r)| r.id()).collect();
    assert_eq!(rec_ids[0], Some(ItemId(3)), "SendBackward moves group behind sibling");
    invoke(&mut s, CommandId::BringForward);
    assert_eq!(obj(&s).records().next().and_then(|(_, r)| r.id()), Some(gid));

    invoke(&mut s, CommandId::ClearSelected);
    assert!(!obj(&s).is_group(gid) && obj(&s).path_count() == 1);
    invoke(&mut s, CommandId::Undo);
    assert!(obj(&s).is_group(gid) && obj(&s).path_count() == 3);

    let cancel = AtomicBool::new(false);
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="300">
      <g id="badge" transform="translate(80,40)">
        <rect x="0" y="0" width="60" height="40" fill="#2563eb"/>
        <rect x="120" y="0" width="60" height="40" fill="#dc2626"/>
      </g>
    </svg>"##;
    let imported = layer_svg::import_svg_bytes(svg, "badge.svg", &layer_svg::SvgImportLimits::default(), &cancel).unwrap();
    let svg_vec = imported.document.artwork.vectors.iter().next().unwrap().2.clone();
    s.layer_edit(s.engine.document().vector_object_edit(layer, svg_vec).unwrap()).unwrap();
    s.deselect_vector_items().unwrap();
    let hit_svg = surface_at(&s, [110., 60.]);
    press(&mut s, 800, &[hit_svg, hit_svg]);
    let svg_gid = *sel(&s).unwrap().iter().next().unwrap();
    assert!(obj(&s).is_group(svg_gid), "click on SVG group child selects the SVG group");
    let sb = s.selected_vector_bounds().unwrap();
    assert!((sb[0] - 80.).abs() < 2. && (sb[2] - 260.).abs() < 2., "SVG group bounds cover both rects: {sb:?}");

    let mut pkg = Vec::new();
    let cap = s.capture_artwork().unwrap();
    PreparedPackage::prepare(&cap, None, &cancel).unwrap().write(&mut pkg, &cancel).unwrap();
    let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(pkg))).unwrap();
    let OpenOutcome::Candidate { artwork, .. } = open(backing, Default::default(), &cancel).unwrap() else { panic!("reopen failed"); };
    let reopened = layer_core::Document::from_artwork(artwork).unwrap();
    let reopened_vec = reopened.artwork.vectors.iter().next().unwrap().2;
    assert!(reopened_vec.is_group(svg_gid));
    assert_eq!(reopened_vec.items_bounds(&[svg_gid].into()), obj(&s).items_bounds(&[svg_gid].into()));
}

#[test]
fn vector_group_nested_double_click_edit_points_escape_and_done() {
    use layer_core::authored::{Affine64, text::GroupItem, vector::*};
    let (mut s, layer) = vector_session();
    let obj = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let sel = |s: &UiSession<Recorder>| s.selected_vector_items().map(|v| (*v.items).clone());
    let p_in = straight(1, &[[0., 0.], [60., 0.], [60., 60.]], true);
    let p_sib = straight(2, &[[200., 0.], [260., 0.], [260., 60.]], true);
    let p_out = straight(3, &[[0., 220.], [60., 220.], [60., 280.]], true);
    let mut g_inner = GroupItem::new(ItemId(10));
    g_inner.placement = Affine64([1., 0., 0., 1., 50., 40.]);
    let mut g_outer = GroupItem::new(ItemId(11));
    g_outer.placement = Affine64([1., 0., 0., 1., 100., 80.]);
    let vo = VectorObject::from_records(vec![
        Record::Group(g_outer),
        Record::Group(g_inner),
        Record::Path(p_in),
        Record::End,
        Record::Path(p_sib),
        Record::End,
        Record::Path(p_out),
    ]);
    s.layer_edit(s.engine.document().vector_object_edit(layer, vo).unwrap()).unwrap();
    invoke(&mut s, CommandId::Move);

    let pt_in = surface_at(&s, [180., 140.]);
    press(&mut s, 100, &[pt_in, pt_in]);
    assert_eq!(sel(&s), Some([ItemId(11)].into()));
    assert!(s.state.canvas_bar.as_ref().unwrap().completion.is_empty());

    press(&mut s, 106, &[pt_in, pt_in]);
    assert_eq!(s.vector_group_scope(layer), vec![ItemId(11)], "first double-click enters outer group");
    assert_eq!(sel(&s), Some([ItemId(10)].into()));
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
    assert_eq!(s.state.canvas_bar.as_ref().unwrap().completion.len(), 1, "Done button shown inside group");

    invoke(&mut s, CommandId::EditPoints);
    assert_eq!(s.vector_group_scope(layer), vec![ItemId(11), ItemId(10)], "Edit points enters inner group");
    assert_eq!(sel(&s), Some([ItemId(1)].into()), "sole child inside inner group selected");
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);

    invoke(&mut s, CommandId::EditPoints);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints, "second Edit points edits leaf path points");
    let anchor_screen = surface_at(&s, [150., 120.]);
    let dragged_screen = surface_at(&s, [170., 120.]);
    press(&mut s, 400, &[anchor_screen, dragged_screen]);
    let moved_anchor = obj(&s).record(obj(&s).find(ItemId(1)).unwrap()).unwrap().path().unwrap().geometry.subpaths()[0].anchor(0).point();
    assert!((moved_anchor[0] - 20.).abs() < 2.0, "anchor drag uses composed group placement: {moved_anchor:?}");

    key(&mut s, "Escape", true, false, false);
    key(&mut s, "Escape", false, false, false);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
    assert_eq!(s.vector_group_scope(layer), vec![ItemId(11), ItemId(10)]);

    key(&mut s, "Escape", true, false, false);
    key(&mut s, "Escape", false, false, false);
    assert_eq!(s.vector_group_scope(layer), vec![ItemId(11)]);
    assert_eq!(sel(&s), Some([ItemId(10)].into()));

    s.dispatch(UiAction::Layer { action: LayerAction::LeaveVectorGroup }).unwrap();
    assert!(s.vector_group_scope(layer).is_empty());
    assert_eq!(sel(&s), Some([ItemId(11)].into()));
    assert!(s.state.canvas_bar.as_ref().unwrap().completion.is_empty());

    let mut cs = layer_core::authored::text::CharStyle::new(0);
    cs.size = Some(18.0);
    let story = layer_core::authored::text::Story::plain(
        "Hello",
        layer_core::authored::text::FontDescriptor::new(vec!["Arimo".into()]),
        cs,
        layer_core::authored::text::ParagraphStyle::default(),
        layer_core::authored::text::WritingMode::HorizontalTb,
    ).unwrap();
    let frame = layer_core::authored::text::Frame::box_frame(100., 50.);
    let result = layer_core::authored::text::TextResult::waiting(layer_core::authored::text::TextRange::new(0, 5));
    let mut box_text = TextItem::new(ItemId(31), 0, 1, frame.canonical_encode().unwrap().into());
    box_text.placement = Affine64([1.0, 0.0, 0.0, 1.0, 250., 270.]);
    let box_slots = vec![
        Slot::TextStory(layer_core::authored::Resource::from(story.canonical_encode().unwrap())),
        Slot::TextResult(layer_core::authored::Resource::from(layer_core::package::text_result::encode_result(&result))),
    ];
    let back_path = straight(30, &[[240., 260.], [360., 260.], [360., 330.], [240., 330.]], true);
    let text_vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Group(GroupItem::new(ItemId(32))), Record::Text(Box::new(box_text)), Record::Path(back_path), Record::End]).chunks().to_vec(),
        Arc::from(box_slots),
    ).resolve_texts().unwrap();
    s.layer_edit(s.engine.document().vector_object_edit(layer, text_vo).unwrap()).unwrap();
    s.deselect_vector_items().unwrap();
    let text_pt = surface_at(&s, [295., 295.]);
    press(&mut s, 600, &[text_pt, text_pt]);
    assert_eq!(sel(&s), Some([ItemId(32)].into()));
    press(&mut s, 606, &[text_pt, text_pt]);
    assert_eq!(s.vector_group_scope(layer), vec![ItemId(32)], "double-click on grouped text steps into group first");
    assert!(!s.typing.open(), "grouped text does not open typing on first double-click");
    assert_eq!(sel(&s), Some([ItemId(31)].into()));
    press(&mut s, 700, &[text_pt, text_pt]);
    press(&mut s, 706, &[text_pt, text_pt]);
    assert!(s.typing.open(), "second double-click inside group opens text typing");
    assert_eq!(s.vector_group_scope(layer), vec![ItemId(32)], "editing grouped text keeps group scope");
    s.dispatch(UiAction::Text { action: TextAction::Done }).unwrap();
    assert!(!s.typing.open());
    assert_eq!(s.vector_group_scope(layer), vec![ItemId(32)], "leaving text stays inside group");
    assert_eq!(sel(&s), Some([ItemId(31)].into()));
    s.dispatch(UiAction::Layer { action: LayerAction::LeaveVectorGroup }).unwrap();
    assert!(s.vector_group_scope(layer).is_empty());
    assert_eq!(sel(&s), Some([ItemId(32)].into()));
}

#[test]
fn vector_group_copy_paste_duplicate_and_cross_group_balloons() {
    use layer_core::authored::{Affine64, text::*, vector::*};
    use std::collections::BTreeMap;
    let (mut s, layer) = vector_session();
    let obj = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let sel = |s: &UiSession<Recorder>| s.selected_vector_items().map(|v| (*v.items).clone());
    let (balloon_rec, text_rec, slots) = balloon_and_text_records(1, 2, 160., 120.);
    let vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Group(GroupItem::new(ItemId(10))), balloon_rec, text_rec, Record::End]).chunks().to_vec(),
        Arc::from(slots),
    ).resolve_texts().unwrap();
    s.layer_edit(s.engine.document().vector_object_edit(layer, vo).unwrap()).unwrap();
    invoke(&mut s, CommandId::Move);
    s.select_vector_items(layer, [ItemId(10)].into()).unwrap();

    invoke(&mut s, CommandId::DuplicateVectorPaths);
    let dup_gid = *sel(&s).unwrap().iter().next().unwrap();
    assert_ne!(dup_gid, ItemId(10));
    assert!(obj(&s).is_group(dup_gid), "duplicate keeps group as group");
    let dup_children: Vec<ItemId> = obj(&s).pickable_children_in_scope(&[dup_gid]).into_iter().collect();
    assert_eq!(dup_children.len(), 2);
    assert!(dup_children.iter().all(|id| *id != ItemId(1) && *id != ItemId(2)), "fresh IDs inside duplicated group");
    let dup_text = dup_children.iter().find_map(|id| obj(&s).record(obj(&s).find(*id)?)?.text().cloned()).unwrap();
    let dup_balloon = dup_children.iter().find(|id| obj(&s).record(obj(&s).find(**id).unwrap()).unwrap().path().is_some()).copied().unwrap();
    assert_eq!(&*dup_text.links, &[dup_balloon], "duplicated group's text points to duplicated balloon");

    invoke(&mut s, CommandId::Copy);
    let copy_req = s.state.requests.iter().rev().find_map(|r| matches!(&r.kind, HostRequestKind::Document { .. }).then_some(r.id)).unwrap();
    let capture = s.capture_clipboard(copy_req).unwrap();
    let extent = [capture.crop[2].max(1), capture.crop[3].max(1)];
    let clip = capture.finish("n1".into(), layer_core::color::source::rgba8_source(extent, |_, _| [0; 4]), Vec::new()).unwrap();
    s.complete_document_request(copy_req, Ok(true)).unwrap();
    s.paste_clip(&clip, PasteMode::Paste).unwrap();
    let paste_gid = *sel(&s).unwrap().iter().next().unwrap();
    assert_ne!(paste_gid, dup_gid);
    assert!(obj(&s).is_group(paste_gid), "paste keeps group as group");
    let paste_children: Vec<ItemId> = obj(&s).pickable_children_in_scope(&[paste_gid]).into_iter().collect();
    let paste_text = paste_children.iter().find_map(|id| obj(&s).record(obj(&s).find(*id)?)?.text().cloned()).unwrap();
    let paste_balloon = paste_children.iter().find(|id| obj(&s).record(obj(&s).find(**id).unwrap()).unwrap().path().is_some()).copied().unwrap();
    assert_ne!(paste_balloon, dup_balloon);
    assert_eq!(&*paste_text.links, &[paste_balloon], "pasted group's text points to pasted balloon");

    let (b_rec, t_rec, slots2) = balloon_and_text_records(1, 2, 160., 120.);
    let helper = straight(3, &[[260., 120.], [320., 120.], [320., 160.]], true);
    let mut g1 = GroupItem::new(ItemId(20));
    g1.placement = Affine64([1., 0., 0., 1., 10., 0.]);
    let mut g2 = GroupItem::new(ItemId(21));
    g2.placement = Affine64([1., 0., 0., 1., 0., 15.]);
    let cross = VectorObject::with_slots(
        VectorObject::from_records(vec![
            Record::Group(g1), b_rec, Record::Path(helper), Record::End,
            Record::Group(g2), t_rec, Record::End,
        ]).chunks().to_vec(),
        Arc::from(slots2),
    ).resolve_texts().unwrap();

    let (comp, _) = cross.compound_paths(&[ItemId(1), ItemId(3)].into()).unwrap().unwrap();
    let t_after_join = comp.record(comp.find(ItemId(2)).unwrap()).unwrap().text().unwrap();
    assert!(t_after_join.links.is_empty(), "joining balloon in G1 detaches text in G2");
    let TextState::Editable { frame, .. } = t_after_join.state() else { panic!("text stays editable"); };
    assert!(matches!(frame.regions.as_ref().unwrap()[0].operands[0], Operand::Owned { .. }));

    let (split_obj, _) = cross.split_paths(&[(ItemId(1), [AnchorRef { subpath: 0, anchor: 1 }].into())].into()).unwrap().unwrap();
    assert!(split_obj.record(split_obj.find(ItemId(2)).unwrap()).unwrap().text().unwrap().links.is_empty(), "splitting balloon in G1 detaches text in G2");

    let (copy_ids, copied_only_g2) = cross.copy_items_into(&[ItemId(21)].into(), &VectorObject::default(), None).unwrap();
    let copied_t_id = copied_only_g2.pickable_children_in_scope(&[*copy_ids.iter().next().unwrap()]).into_iter().next().unwrap();
    assert!(copied_only_g2.record(copied_only_g2.find(copied_t_id).unwrap()).unwrap().text().unwrap().links.is_empty(), "copying G2 alone detaches missing balloon");

    let after_del_anchors = cross.edit_paths_tree(BTreeMap::from([(cross.find(ItemId(1)).unwrap(), None)])).unwrap();
    assert!(after_del_anchors.record(after_del_anchors.find(ItemId(2)).unwrap()).unwrap().text().unwrap().links.is_empty(), "deleting balloon anchors detaches text in G2");

    let eraser = Eraser { from: [110., 120.], to: [230., 120.], radius: 20. };
    let after_erase = cross.erase(&mut VectorIndex::default(), &eraser, EraseMode::Whole).unwrap();
    assert!(after_erase.record(after_erase.find(ItemId(2)).unwrap()).unwrap().text().unwrap().links.is_empty(), "erasing balloon in G1 detaches text in G2");
}

#[test]
fn vector_group_marquee_and_repeated_events_build_tree_once() {
    use layer_core::authored::{Affine64, text::*, vector::*};
    let (mut s, layer) = vector_session();
    let style = straight(1, &[[0., 0.], [1., 0.]], false).style;
    let mut records = Vec::new();
    let mut next_id = 1u64;
    let mut leaf_ids = Vec::new();
    for g in 0..20u64 {
        let gid = ItemId(next_id);
        next_id += 1;
        records.push(Record::Group(GroupItem::new(gid)));
        for p in 0..5u64 {
            let x = (g % 5) as f64 * 120. + (p as f64) * 20. + 40.;
            let y = (g / 5) as f64 * 80. + 40.;
            let pid = ItemId(next_id);
            next_id += 1;
            leaf_ids.push(pid);
            let geo = PathGeometry::new(vec![Subpath::new(&[[x, y], [x + 12., y], [x + 12., y + 12.]].map(Anchor::corner), true)]).unwrap();
            records.push(Record::Path(PathItem::new(pid, Arc::new(geo), style.clone())));
        }
        records.push(Record::End);
    }
    let mut cs = CharStyle::new(0);
    cs.size = Some(16.0);
    let story = Story::plain("Hi", FontDescriptor::new(vec!["Arimo".into()]), cs, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
    let frame = Frame::box_frame(40., 24.);
    let result = TextResult::waiting(TextRange::new(0, 2));
    let mut text = TextItem::new(ItemId(next_id), 0, 1, frame.canonical_encode().unwrap().into());
    text.placement = Affine64([1., 0., 0., 1., 680., 40.]);
    let slots = vec![
        Slot::TextStory(layer_core::authored::Resource::from(story.canonical_encode().unwrap())),
        Slot::TextResult(layer_core::authored::Resource::from(layer_core::package::text_result::encode_result(&result))),
    ];
    records.push(Record::Text(Box::new(text)));
    let vo = VectorObject::with_slots(VectorObject::from_records(records).chunks().to_vec(), Arc::from(slots)).resolve_texts().unwrap();
    s.layer_edit(s.engine.document().vector_object_edit(layer, vo).unwrap()).unwrap();
    invoke(&mut s, CommandId::Move);

    let (m0, m1) = (surface_at(&s, [0., 0.]), surface_at(&s, [760., 420.]));
    let (_, marquee_builds) = count_tree_builds(|| press(&mut s, 100, &[m0, m1]));
    assert!(marquee_builds <= 1, "marquee over 20 groups (100 paths) built tree {marquee_builds} times");
    assert_eq!(s.selected_vector_items().unwrap().items.len(), 21);

    let hover_pt = surface_at(&s, [46., 46.]);
    let (_, repeat_builds) = count_tree_builds(|| {
        let mut hover = event(&s, 200, PenPhase::Hover, 0.);
        hover.tool = layer_engine::ToolKind::Mouse;
        hover.surface_position = hover_pt;
        s.cursor.event = Some(hover);
        let mut segs = Vec::new();
        s.append_hovered_vector_path(layer, &mut segs);
        press(&mut s, 210, &[hover_pt, hover_pt]);
        s.refresh_commands();
        s.update_canvas_bar(None);
        s.select_vector_items(layer, leaf_ids[..20].iter().copied().collect()).unwrap();
        invoke(&mut s, CommandId::EditPoints);
        segs.clear();
        s.append_vector_points_overlay(&mut segs);
    });
    assert_eq!(repeat_builds, 0, "hover, press, bar refresh, and points overlay reused cached tree");
}

#[test]
fn vector_group_align_and_ungroup_do_constant_tree_work() {
    use layer_core::authored::{Affine64, text::*, vector::*};
    use std::collections::BTreeSet;
    let build = |groups: usize| {
        let (mut s, layer) = vector_session();
        let style = straight(1, &[[0., 0.], [1., 0.]], false).style;
        let mut records = Vec::with_capacity(groups * 4 + 1);
        let mut next_id = 1u64;
        let mut group_ids = BTreeSet::new();
        for g in 0..groups {
            let gid = ItemId(next_id);
            next_id += 1;
            group_ids.insert(gid);
            let mut grp = GroupItem::new(gid);
            grp.placement = Affine64([1., 0., 0., 1., (g as f64) * 30. + 20., (g % 5) as f64 * 25.]);
            records.push(Record::Group(grp));
            for p in 0..2 {
                let pid = ItemId(next_id);
                next_id += 1;
                let x = p as f64 * 12.;
                let geo = PathGeometry::new(vec![Subpath::new(&[[x, 0.], [x + 8., 0.], [x + 8., 8.]].map(Anchor::corner), true)]).unwrap();
                records.push(Record::Path(PathItem::new(pid, Arc::new(geo), style.clone())));
            }
            records.push(Record::End);
        }
        let mut cs = CharStyle::new(0);
        cs.size = Some(14.0);
        let story = Story::plain("T", FontDescriptor::new(vec!["Arimo".into()]), cs, ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
        let frame = Frame::box_frame(30., 20.);
        let result = TextResult::waiting(TextRange::new(0, 1));
        let mut text = TextItem::new(ItemId(next_id), 0, 1, frame.canonical_encode().unwrap().into());
        text.placement = Affine64([1., 0., 0., 1., 10., 200.]);
        let slots = vec![
            Slot::TextStory(layer_core::authored::Resource::from(story.canonical_encode().unwrap())),
            Slot::TextResult(layer_core::authored::Resource::from(layer_core::package::text_result::encode_result(&result))),
        ];
        records.push(Record::Text(Box::new(text)));
        let vo = VectorObject::with_slots(VectorObject::from_records(records).chunks().to_vec(), Arc::from(slots)).resolve_texts().unwrap();
        s.layer_edit(s.engine.document().vector_object_edit(layer, vo).unwrap()).unwrap();
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(layer, group_ids.clone()).unwrap();
        (s, layer, group_ids)
    };

    let measure = |n: usize| {
        let (mut s, layer, gids) = build(n);
        let (_, align_trees, align_finalizes) = count_tree_work(|| invoke(&mut s, CommandId::AlignLeft));
        let aligned = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let left = aligned.item_bounds(*gids.first().unwrap()).unwrap()[0];
        for &gid in &gids {
            assert!((aligned.item_bounds(gid).unwrap()[0] - left).abs() < 1e-3);
        }
        let before_ungroup_bounds = aligned.items_bounds(&gids);
        let (_, ungroup_trees, ungroup_finalizes) = count_tree_work(|| invoke(&mut s, CommandId::UngroupObjects));
        let ungrouped = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let parts = s.selected_vector_items().unwrap().items.clone();
        assert_eq!(parts.len(), n * 2);
        assert!(gids.iter().all(|&gid| !ungrouped.is_group(gid)));
        assert_eq!(ungrouped.items_bounds(&parts), before_ungroup_bounds);
        (align_trees, align_finalizes, ungroup_trees, ungroup_finalizes)
    };

    let small = measure(2);
    let large = measure(200);
    assert_eq!(small.1, 1, "align should call finalize_tree once: {small:?}");
    assert_eq!(small.3, 1, "ungroup should call finalize_tree once: {small:?}");
    assert_eq!(small, large, "align and ungroup tree work must stay constant from 2 to 200 groups: small={small:?} large={large:?}");
}

#[test]
fn vector_group_undo_releases_cached_tables_and_rebuilds_on_use() {
    use layer_core::authored::{Affine64, text::GroupItem, vector::*};
    let (mut s, layer) = vector_session();
    let style = straight(1, &[[0., 0.], [1., 0.]], false).style;
    let mut records = Vec::with_capacity(1_100);
    let mut next_id = 1u64;
    let mut first_gid = ItemId(1);
    let mut first_pid = ItemId(2);
    for g in 0..50u64 {
        let gid = ItemId(next_id);
        if g == 0 { first_gid = gid; }
        next_id += 1;
        records.push(Record::Group(GroupItem::new(gid)));
        for p in 0..20u64 {
            let x = (g % 10) as f64 * 40. + (p % 5) as f64 * 6. + 10.;
            let y = if g == 0 { 400. } else { (g / 10) as f64 * 40. } + (p / 5) as f64 * 6. + 10.;
            let pid = ItemId(next_id);
            if g == 0 && p == 0 { first_pid = pid; }
            next_id += 1;
            let geo = PathGeometry::new(vec![Subpath::new(&[[x, y], [x + 4., y], [x + 4., y + 4.]].map(Anchor::corner), true)]).unwrap();
            records.push(Record::Path(PathItem::new(pid, Arc::new(geo), style.clone())));
        }
        records.push(Record::End);
    }
    let vo = VectorObject::from_records(records);
    s.layer_edit(s.engine.document().vector_object_edit(layer, vo).unwrap()).unwrap();
    let live = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let _ = live.draw_plan();
    let start_x = live.item_bounds(first_gid).unwrap()[0];
    let mut versions = vec![live];

    for _ in 0..100 {
        let cur = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let moved = cur.transform_items(&[first_gid].into(), Affine64([1., 0., 0., 1., 2., 0.]), false).unwrap();
        s.layer_edit(s.engine.document().vector_object_edit(layer, moved).unwrap()).unwrap();
        let shown = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let _ = shown.draw_plan();
        let _ = shown.item_bounds(first_gid);
        versions.push(shown);
    }

    let shown = versions.last().unwrap();
    assert_eq!(shown.cached_tables(), (true, true));
    assert!(versions[..100].iter().all(|v| v.cached_tables() == (false, false)), "no undo version may hold cached tables");
    assert!((shown.item_bounds(first_gid).unwrap()[0] - (start_x + 200.)).abs() < 1e-3);

    let mut index = VectorIndex::default();
    invoke(&mut s, CommandId::Undo);
    assert_eq!(versions[100].cached_tables(), (false, false), "replaced shown version releases tables into redo");
    assert!(versions[..99].iter().all(|v| v.cached_tables() == (false, false)), "older undo versions stay unloaded");
    let undone = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert!(undone.same_root(&versions[99]));
    assert!(!undone.cached_tables().0, "undone draw plan builds lazily on first draw");
    assert!(undone.draw_plan().bounds.is_some());
    assert!((undone.item_bounds(first_gid).unwrap()[0] - (start_x + 198.)).abs() < 1e-3);
    assert_eq!(index.hit(&undone, [10. + 198. + 2., 410.], 2.), Some(first_pid));
    assert_eq!(undone.cached_tables(), (true, true));

    invoke(&mut s, CommandId::Redo);
    assert!(versions[..100].iter().all(|v| v.cached_tables() == (false, false)), "undone version releases tables back into undo");
    let redone = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    assert!(redone.same_root(&versions[100]));
    assert!(!redone.cached_tables().0, "redone draw plan builds lazily on first draw");
    assert!(redone.draw_plan().bounds.is_some());
    assert!((redone.item_bounds(first_gid).unwrap()[0] - (start_x + 200.)).abs() < 1e-3);
    assert_eq!(index.hit(&redone, [10. + 200. + 2., 410.], 2.), Some(first_pid));
    assert_eq!(redone.cached_tables(), (true, true));
}

#[test]
fn vector_group_balloons_journey_rules_and_roundtrip() {
    use layer_core::authored::{text::TextState, vector::*};
    let mut s = typing_session();
    let cp0 = s.engine.checkpoint();

    invoke(&mut s, CommandId::Balloon);
    let p1 = surface_at(&s, [180.0, 180.0]);
    press(&mut s, 10, &[p1, p1]);
    lay_out(&mut s);
    write(&mut s, "Hello");
    text(&mut s, TextAction::Done);
    lay_out(&mut s);

    invoke(&mut s, CommandId::Balloon);
    let p2 = surface_at(&s, [440.0, 180.0]);
    press(&mut s, 20, &[p2, p2]);
    lay_out(&mut s);
    write(&mut s, "World");
    text(&mut s, TextAction::Done);
    lay_out(&mut s);

    let layer = balloon_paths(&s)[0].0;
    let obj = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let sel = |s: &UiSession<Recorder>| s.selected_vector_items().map(|v| (*v.items).clone());
    let balloons: Vec<ItemId> = obj(&s).paths().filter(|(_, p)| p.balloon.is_some()).map(|(_, p)| p.id).collect();
    assert_eq!(balloons.len(), 2);
    let (b1, b2) = (balloons[0], balloons[1]);
    let t1 = super::text_balloon::linked_text_for_body(&obj(&s), b1, 1).unwrap();
    let t2 = super::text_balloon::linked_text_for_body(&obj(&s), b2, 1).unwrap();

    invoke(&mut s, CommandId::Move);
    s.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: occurrence_token(layer), extend: false, toggle: false } }).unwrap();

    s.select_vector_items(layer, [b1].into()).unwrap();
    assert!(!s.command(CommandId::GroupObjects).enabled, "one bubble alone cannot group");
    s.select_vector_items(layer, [b1, t1].into()).unwrap();
    assert!(!s.command(CommandId::GroupObjects).enabled, "one bubble plus its own words cannot group");

    s.select_vector_items(layer, [t1].into()).unwrap();
    invoke(&mut s, CommandId::DuplicateVectorPaths);
    let dup_b = *sel(&s).unwrap().iter().next().unwrap();
    assert!(obj(&s).path_item(dup_b).is_some_and(|p| p.balloon.is_some()), "duplicating only words copies and selects bubble");
    assert!(super::text_balloon::linked_text_for_body(&obj(&s), dup_b, 1).is_some(), "duplicated bubble keeps linked words");
    let dup_t = super::text_balloon::linked_text_for_body(&obj(&s), dup_b, 1).unwrap();
    s.select_vector_items(layer, [dup_t].into()).unwrap();
    invoke(&mut s, CommandId::Copy);
    let copy_req = s.state.requests.iter().rev().find_map(|r| matches!(&r.kind, HostRequestKind::Document { .. }).then_some(r.id)).unwrap();
    let capture = s.capture_clipboard(copy_req).unwrap();
    let extent = [capture.crop[2].max(1), capture.crop[3].max(1)];
    let clip = capture.finish("b".into(), layer_core::color::source::rgba8_source(extent, |_, _| [0; 4]), Vec::new()).unwrap();
    s.complete_document_request(copy_req, Ok(true)).unwrap();
    invoke(&mut s, CommandId::ClearSelected);
    assert!(obj(&s).find(dup_b).is_none() && obj(&s).find(dup_t).is_none(), "deleting only words deletes bubble and words");
    s.paste_clip(&clip, PasteMode::Paste).unwrap();
    let pasted_b = *sel(&s).unwrap().iter().next().unwrap();
    assert!(obj(&s).path_item(pasted_b).is_some_and(|p| p.balloon.is_some()));
    assert!(super::text_balloon::linked_text_for_body(&obj(&s), pasted_b, 1).is_some());
    let pasted_t = super::text_balloon::linked_text_for_body(&obj(&s), pasted_b, 1).unwrap();
    s.select_vector_items(layer, [pasted_t].into()).unwrap();
    invoke(&mut s, CommandId::Cut);
    let cut_req = s.state.requests.iter().rev().find_map(|r| matches!(&r.kind, HostRequestKind::Document { .. }).then_some(r.id)).unwrap();
    let cut_cap = s.capture_clipboard(cut_req).unwrap();
    let _ = cut_cap.finish("c".into(), layer_core::color::source::rgba8_source([1, 1], |_, _| [0; 4]), Vec::new()).unwrap();
    s.complete_document_request(cut_req, Ok(true)).unwrap();
    assert!(obj(&s).find(pasted_b).is_none() && obj(&s).find(pasted_t).is_none(), "cutting only words removes bubble and words");

    s.select_vector_items(layer, [t1, b2].into()).unwrap();
    assert!(s.command(CommandId::GroupObjects).enabled);
    invoke(&mut s, CommandId::GroupObjects);
    let gid = *sel(&s).unwrap().iter().next().unwrap();
    assert!(obj(&s).is_group(gid));
    for id in [b1, t1, b2, t2] {
        assert_eq!(obj(&s).parent_of(id), Some(Some(gid)), "grouping takes both bubbles and linked words");
    }

    s.update_canvas_bar(None);
    let bar = s.state.canvas_bar.as_ref().unwrap();
    let has_action = |bar: &CanvasBarView, action: &UiAction| {
        bar.items.iter().any(|i| match &i.option {
            ToolOption::Action { state, .. } => matches!(action, UiAction::Invoke { command } if *command == state.id),
            ToolOption::Choice { items, .. } | ToolOption::Checklist { items, .. } => items.iter().any(|it| &it.action == action),
            _ => false,
        })
    };
    assert!(!has_action(bar, &UiAction::Text { action: TextAction::Edit }), "group bar hides Edit Text");
    assert!(!has_action(bar, &UiAction::Balloon { action: BalloonAction::AddTail }), "group bar hides Add Tail");
    assert!(has_action(bar, &UiAction::Invoke { command: CommandId::EditPoints }));
    assert!(has_action(bar, &UiAction::Invoke { command: CommandId::DuplicateVectorPaths }));
    assert!(has_action(bar, &UiAction::Invoke { command: CommandId::ClearSelected }));
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    assert!(find_menu_label(&more.sections, "Link Balloons").is_none(), "group More menu hides bubble commands");
    assert!(find_menu_label(&more.sections, s.command(CommandId::UngroupObjects).label.as_ref()).is_some_and(|i| i.enabled));

    let motion = super::text_balloon::motion_items_with_balloon_texts(&obj(&s), &Arc::new([gid].into()));
    assert!(motion.contains(&gid) && motion.contains(&t1) && motion.contains(&t2), "moving group includes linked words in live motion");

    let b1_before = obj(&s).item_bounds(b1).unwrap();
    let t1_before = obj(&s).item_bounds(t1).unwrap();
    drag_canvas(&mut s, 100, [180.0, 180.0], [230.0, 210.0]);
    let b1_after = obj(&s).item_bounds(b1).unwrap();
    let t1_after = obj(&s).item_bounds(t1).unwrap();
    assert!((b1_after[0] - (b1_before[0] + 50.0)).abs() < 2.0 && (b1_after[1] - (b1_before[1] + 30.0)).abs() < 2.0);
    assert!((t1_after[0] - (t1_before[0] + 50.0)).abs() < 2.0 && (t1_after[1] - (t1_before[1] + 30.0)).abs() < 2.0);

    let b1_center = [0.5 * (b1_after[0] + b1_after[2]), 0.5 * (b1_after[1] + b1_after[3])];
    let b2_after = obj(&s).item_bounds(b2).unwrap();
    let b2_center = [0.5 * (b2_after[0] + b2_after[2]), 0.5 * (b2_after[1] + b2_after[3])];
    let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
    let b1_canvas = [b1_center[0] + ox, b1_center[1] + oy];
    let b2_canvas = [b2_center[0] + ox, b2_center[1] + oy];

    s.deselect_vector_items().unwrap();
    let click1 = surface_at(&s, b1_canvas);
    press(&mut s, 200, &[click1, click1]);
    assert_eq!(sel(&s), Some([gid].into()), "single click on bubble in group picks whole group");
    assert!(s.vector_group_scope(layer).is_empty());

    press(&mut s, 206, &[click1, click1]);
    lay_out(&mut s);
    assert_eq!(s.vector_group_scope(layer), vec![gid], "double click enters group one level");
    assert!(!s.typing.open(), "first double click enters group instead of typing");
    assert_eq!(sel(&s), Some([b1].into()), "entering group picks bubble, not its linked text");
    s.update_canvas_bar(None);
    let in_bar = s.state.canvas_bar.as_ref().unwrap();
    assert!(in_bar.items.iter().any(|i| i.label.as_ref() == "Edit Text"));
    assert_eq!(in_bar.completion.len(), 1, "Done button shown inside group");
    assert!(!s.balloon_handle_grips().is_empty(), "bubble handles work inside group");

    double_click_canvas(&mut s, 300, b1_canvas);
    assert!(s.typing.open(), "double click inside group opens typing");
    assert_eq!(s.vector_group_scope(layer), vec![gid], "typing keeps group scope");
    write(&mut s, " there");
    text(&mut s, TextAction::Done);
    lay_out(&mut s);
    assert!(!s.typing.open());
    assert_eq!(s.vector_group_scope(layer), vec![gid], "finishing typing stays inside group");
    assert_eq!(sel(&s), Some([b1].into()));
    let after_retype = obj(&s);
    let TextState::Editable { story, .. } = after_retype.text_item(t1).unwrap().state() else { panic!("t1 editable") };
    assert!(story.text.contains("there"), "retyped words saved: {}", story.text);

    s.dispatch(UiAction::Balloon { action: BalloonAction::LinkBalloons }).unwrap();
    let click2 = surface_at(&s, b2_canvas);
    press(&mut s, 400, &[click2, click2]);
    lay_out(&mut s);
    assert_eq!(obj(&s).path_item(b1).unwrap().balloon.as_ref().unwrap().bodies.len(), 2, "linked both bubbles inside group");
    assert!(obj(&s).find(b2).is_none());
    assert_eq!(obj(&s).text_item(t1).unwrap().links.as_ref(), &[b1]);
    assert_eq!(obj(&s).text_item(t2).unwrap().links.as_ref(), &[b1]);
    assert_eq!(obj(&s).parent_of(t1), Some(Some(gid)));
    assert_eq!(obj(&s).parent_of(t2), Some(Some(gid)));

    let other_panel = straight(900, &[[620., 60.], [740., 60.], [740., 180.], [620., 180.]], true);
    let other_r = layer_core::authored::text::BalloonRecipe::single(BalloonBodyKind::Ellipse, [620., 220., 120., 80.], 0.0, None).unwrap();
    let other_b = PathItem::new_balloon(ItemId(901), other_r, other_panel.style.clone()).unwrap();
    let other_grp = layer_core::authored::text::GroupItem::new(ItemId(902));
    let mut recs: Vec<Record> = obj(&s).records().map(|(_, r)| r.clone()).collect();
    recs.extend([Record::Group(other_grp), Record::Path(other_panel), Record::Path(other_b), Record::End]);
    let with_other = VectorObject::with_slots(VectorObject::from_records(recs).chunks().to_vec(), obj(&s).slots().clone())
        .with_next_item(1000)
        .resolve_texts()
        .unwrap();
    let before_cross = obj(&s);
    s.layer_edit(s.engine.document().vector_object_edit(layer, with_other).unwrap()).unwrap();
    let other_b_bounds = obj(&s).item_bounds(ItemId(901)).unwrap();
    let other_p_bounds = obj(&s).item_bounds(ItemId(900)).unwrap();
    let other_b_pt = surface_at(&s, [0.5 * (other_b_bounds[0] + other_b_bounds[2]) + ox, 0.5 * (other_b_bounds[1] + other_b_bounds[3]) + oy]);
    let other_p_pt = surface_at(&s, [0.5 * (other_p_bounds[0] + other_p_bounds[2]) + ox, 0.5 * (other_p_bounds[1] + other_p_bounds[3]) + oy]);

    s.select_vector_items(layer, [b1].into()).unwrap();
    let cross_obj = obj(&s);
    s.dispatch(UiAction::Balloon { action: BalloonAction::LinkBalloons }).unwrap();
    press(&mut s, 450, &[other_b_pt, other_b_pt]);
    assert_eq!(obj(&s), cross_obj, "Link Balloons across groups does nothing");
    s.cancel_balloon_pick();
    s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap();
    press(&mut s, 460, &[other_p_pt, other_p_pt]);
    assert_eq!(obj(&s), cross_obj, "Crop at Panel across groups does nothing");
    s.cancel_balloon_pick();
    s.dispatch(UiAction::Balloon { action: BalloonAction::FlowAround }).unwrap();
    press(&mut s, 470, &[other_p_pt, other_p_pt]);
    assert_eq!(obj(&s), cross_obj, "Flow Around across groups does nothing");
    s.cancel_balloon_pick();
    let moved_onto_other = cross_obj.transform_items(&[b1].into(), layer_core::authored::Affine64([1., 0., 0., 1., 450., 60.]), true).unwrap();
    assert!(s.try_join_dropped_balloon(&moved_onto_other, &[b1].into()).is_none(), "dropping a bubble onto another group's bubble does not join");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(obj(&s), before_cross);

    s.dispatch(UiAction::Layer { action: LayerAction::LeaveVectorGroup }).unwrap();
    assert!(s.vector_group_scope(layer).is_empty());
    assert_eq!(sel(&s), Some([gid].into()));

    let grouped_reopened = reopened(&s);
    let grouped_re_layer = balloon_paths(&grouped_reopened)[0].0;
    let grouped_re_vec = grouped_reopened.engine.document().scene().vector_layer(grouped_re_layer).unwrap();
    assert!(grouped_re_vec.is_group(gid));
    assert_eq!(grouped_re_vec.text_item(t1).unwrap().links.as_ref(), &[b1]);
    assert_eq!(grouped_re_vec.text_item(t2).unwrap().links.as_ref(), &[b1]);

    invoke(&mut s, CommandId::UngroupObjects);
    assert!(!obj(&s).is_group(gid));
    assert_eq!(sel(&s), Some([b1].into()));
    assert_eq!(obj(&s).parent_of(b1), Some(None));
    assert_eq!(obj(&s).parent_of(t1), Some(None));
    assert_eq!(obj(&s).parent_of(t2), Some(None));
    assert_eq!(obj(&s).text_item(t1).unwrap().links.as_ref(), &[b1]);
    assert_eq!(obj(&s).text_item(t2).unwrap().links.as_ref(), &[b1]);
    assert!(!obj(&s).text_item(t1).unwrap().state().is_settled());
    assert!(!obj(&s).text_item(t2).unwrap().state().is_settled());

    let ungrouped_reopened = reopened(&s);
    let ungrouped_re_layer = balloon_paths(&ungrouped_reopened)[0].0;
    let ungrouped_re_vec = ungrouped_reopened.engine.document().scene().vector_layer(ungrouped_re_layer).unwrap();
    assert!(!ungrouped_re_vec.is_group(gid));
    assert_eq!(ungrouped_re_vec.path_item(b1).unwrap().balloon.as_ref().unwrap().bodies.len(), 2);
    assert_eq!(ungrouped_re_vec.text_item(t1).unwrap().links.as_ref(), &[b1]);
    assert_eq!(ungrouped_re_vec.text_item(t2).unwrap().links.as_ref(), &[b1]);

    let mut steps = 0;
    while s.engine.checkpoint() != cp0 {
        assert!(s.engine.can_undo(), "should undo back to start");
        invoke(&mut s, CommandId::Undo);
        steps += 1;
        assert!(steps < 100, "too many undo steps");
    }
    assert!(balloon_paths(&s).is_empty(), "undid everything cleanly");
}
