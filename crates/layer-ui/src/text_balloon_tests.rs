use layer_core::authored::text::{
    BalloonBodyKind, BalloonTailKind, BlockAlign, FitMode, LineBreaks,
    Operand, Padding, TextAlign,
};

fn balloon_paths(s: &UiSession<Recorder>) -> Vec<(OccurrenceHandle, ItemId, PathItem)> {
    let scene = s.engine.document().scene();
    scene
        .order()
        .iter()
        .filter_map(|&layer| Some((layer, scene.vector_layer(layer)?)))
        .flat_map(|(layer, obj)| {
            obj.records()
                .filter_map(move |(_, r)| {
                    let Record::Path(p) = r else { return None };
                    p.balloon.as_ref().map(|_| (layer, p.id, p.clone()))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn drag_canvas_at_once(s: &mut UiSession<Recorder>, first: u64, from: [f64; 2], to: [f64; 2]) {
    let a = surface_at(s, from);
    let mid = surface_at(s, [0.5 * (from[0] + to[0]), 0.5 * (from[1] + to[1])]);
    let b = surface_at(s, to);
    press(s, first, &[a, mid, b]);
}

fn drag_canvas(s: &mut UiSession<Recorder>, first: u64, from: [f64; 2], to: [f64; 2]) {
    drag_canvas_at_once(s, first, from, to);
    lay_out(s);
}

fn double_click_canvas(s: &mut UiSession<Recorder>, first: u64, at: [f64; 2]) {
    let p = surface_at(s, at);
    press(s, first, &[p, p]);
    press(s, first + 10, &[p, p]);
    lay_out(s);
}

#[test]
fn balloon_sits_beside_text_in_slot_upgrades_saved_layouts_and_offers_tool_options() {
    assert_eq!(
        ToolSlotId::Text.variants(),
        &[
            ToolVariant::Command { command: CommandId::Text },
            ToolVariant::Balloon { shape: BalloonShape::Oval },
            ToolVariant::Balloon { shape: BalloonShape::Rounded },
            ToolVariant::Balloon { shape: BalloonShape::Cloud },
            ToolVariant::Balloon { shape: BalloonShape::Burst },
            ToolVariant::Balloon { shape: BalloonShape::Wavy },
        ]
    );
    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let layout = preset.layout(Platform::Gtk);
        assert!(layout.has_tool(ToolbarControl::ToolSlot { slot: ToolSlotId::Text }));
        let mut legacy = layout.clone();
        for tile in legacy.panel_mut(Panel::Toolbar).unwrap().tiles_mut().unwrap() {
            if tile.control == (ToolbarControl::ToolSlot { slot: ToolSlotId::Text }) {
                tile.control = ToolbarControl::Command { command: CommandId::Text };
            }
        }
        let mut raw = serde_json::to_value(&legacy).unwrap();
        raw["upgrades"] = serde_json::json!(5);
        let mut legacy: DockLayout = serde_json::from_value(raw).unwrap();
        assert!(!legacy.has_tool(ToolbarControl::ToolSlot { slot: ToolSlotId::Text }));
        legacy.upgrade(&crate::layout::LayoutOrigin { preset, platform: Platform::Gtk, included: None });
        assert!(legacy.has_tool(ToolbarControl::ToolSlot { slot: ToolSlotId::Text }));
    }

    let mut s = typing_session();
    invoke(&mut s, CommandId::Balloon);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Balloon);
    assert_eq!(s.state.settings_bar_key(), Some("balloon"));
    assert_eq!(s.state.tool_settings.iter().map(|t| t.id).collect::<Vec<_>>(), vec!["balloon_margin", "size"]);
    let balloon_size = s.state.tool_settings.iter().find(|t| t.id == "size").unwrap().value;
    invoke(&mut s, CommandId::Text);
    assert_eq!(s.state.tool_settings.iter().find(|t| t.id == "size").unwrap().value, balloon_size);
    invoke(&mut s, CommandId::Balloon);
    assert_eq!(s.state.tool_extra.len(), 2);
    let labels: Vec<_> = s.current_tool_set().subtools.iter().map(|i| (i.label.to_string(), i.selected)).collect();
    assert_eq!(
        labels,
        [
            ("Text".to_owned(), false),
            ("Oval Balloon".to_owned(), true),
            ("Rounded Balloon".to_owned(), false),
            ("Cloud Balloon".to_owned(), false),
            ("Burst Balloon".to_owned(), false),
            ("Wavy Balloon".to_owned(), false),
        ]
    );
    assert_eq!(s.balloons.options.margin, None);
    let def_margin = super::text_balloon::default_margin_px(s.text_size()) as f32;
    assert_eq!(s.state.tool_settings.iter().find(|t| t.id == "balloon_margin").unwrap().value, def_margin);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 24.0 }).unwrap();
    assert_eq!(s.state.tool_settings.iter().find(|t| t.id == "balloon_margin").unwrap().value, 12.0);
    s.dispatch(UiAction::Balloon { action: BalloonAction::SetShape { shape: BalloonShape::Cloud } }).unwrap();
    assert_eq!(s.balloons.options.shape, BalloonShape::Cloud);
    s.dispatch(UiAction::SetToolSetting { id: "balloon_margin".into(), value: 20.0 }).unwrap();
    assert_eq!(s.balloons.options.margin, Some(20.0));
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 40.0 }).unwrap();
    assert_eq!(s.state.tool_settings.iter().find(|t| t.id == "balloon_margin").unwrap().value, 20.0);
    s.dispatch(UiAction::ResetToolSetting { id: "balloon_margin".into() }).unwrap();
    assert_eq!(s.balloons.options.margin, None);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 30.0 }).unwrap();
    assert_eq!(s.state.tool_settings.iter().find(|t| t.id == "balloon_margin").unwrap().value, 6.0);
    s.dispatch(UiAction::Balloon { action: BalloonAction::SetShape { shape: BalloonShape::Oval } }).unwrap();
    assert_eq!(s.state.tool_settings.iter().find(|t| t.id == "balloon_margin").unwrap().value, 15.0);
    s.dispatch(UiAction::Balloon { action: BalloonAction::SetOutline { enabled: false } }).unwrap();
    assert!(!s.balloons.options.outline);
}

#[test]
fn dragging_a_balloon_creates_shape_with_linked_words_grows_and_undoes_in_one_step() {
    let mut s = typing_session();
    let (layers, steps) = (layer_count(&s), s.engine.undo_len());
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 10, [180.0, 140.0], [360.0, 240.0]);
    assert!(s.state.text_typing.is_some());
    assert_eq!(balloon_paths(&s).len(), 1);
    write(&mut s, "Hello!");
    text(&mut s, TextAction::Done);
    assert!(s.state.text_typing.is_none());
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
    assert_eq!(s.engine.undo_len(), steps + 1);

    let balloons = balloon_paths(&s);
    assert_eq!(balloons.len(), 1);
    let (layer, pid, path) = &balloons[0];
    let recipe = path.balloon.as_ref().unwrap();
    assert_eq!(recipe.bodies.len(), 1);
    assert_eq!(recipe.tails.len(), 1);
    assert!(matches!(recipe.tails[0].kind, BalloonTailKind::Pointed));
    assert_eq!(s.selected_vector_items().map(|sel| sel.items.iter().copied().collect::<Vec<_>>()), Some(vec![*pid]));

    let texts = saved_texts(&s);
    assert_eq!(texts.len(), 1);
    let obj = s.engine.document().scene().vector_layer(*layer).unwrap();
    let ti = obj.text_item(texts[0].1).unwrap();
    assert_eq!(ti.links.as_ref(), &[*pid]);
    let TextState::Editable { story, frame, result } = ti.state() else { panic!("editable") };
    assert_eq!(story.text.as_ref(), "Hello!");
    assert_eq!(story.paragraphs[0].alignment, Some(TextAlign::Center));
    assert_eq!(story.paragraphs[0].breaks, Some(LineBreaks::Even));
    assert_eq!(frame.kind, FrameKind::Area);
    assert_eq!(frame.block_align, Some(BlockAlign::Center));
    assert!(matches!(frame.fit, Some(f) if f.mode == FitMode::Grow));
    assert_eq!(frame.regions.as_ref().unwrap()[0].padding, Padding::Disk(super::text_balloon::default_margin_px(s.text_size())));
    assert!(matches!(frame.regions.as_ref().unwrap()[0].operands[0], Operand::Linked { link: 0, part_key: 1 }));
    let tip_before = recipe.resolve_tail_centerline(&recipe.tails[0]).unwrap().subpaths()[0].anchor(1).point();
    let initial_scale = recipe.body(1).unwrap().scale;
    assert_eq!(initial_scale, result.as_ref().unwrap().fit);

    double_click_canvas(&mut s, 300, [270.0, 190.0]);
    assert!(s.state.text_typing.is_some());
    write(&mut s, " This is a much longer comic line that needs more room inside the speech balloon!");
    text(&mut s, TextAction::Done);
    let grown_path = balloon_paths(&s).remove(0).2;
    let grown_recipe = grown_path.balloon.as_ref().unwrap();
    let grown_scale = grown_recipe.body(1).unwrap().scale;
    assert!(grown_scale > initial_scale, "balloon should grow with longer words, got {initial_scale} -> {grown_scale}");
    let tip_after = grown_recipe.resolve_tail_centerline(&grown_recipe.tails[0]).unwrap().subpaths()[0].anchor(1).point();
    assert!((tip_after[0] - tip_before[0]).abs() < 0.25 && (tip_after[1] - tip_before[1]).abs() < 0.25);

    assert_eq!(s.engine.undo_len(), steps + 2);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.undo_len(), steps + 1);
    assert_eq!(saved_words(&s), ["Hello!"]);
    invoke(&mut s, CommandId::Undo);
    assert_eq!((layer_count(&s), balloon_paths(&s).len(), saved_texts(&s).len(), s.engine.undo_len()), (layers, 0, 0, steps));
    invoke(&mut s, CommandId::Redo);
    assert_eq!((balloon_paths(&s).len(), saved_words(&s)), (1, vec!["Hello!".to_owned()]));
    invoke(&mut s, CommandId::Redo);
    assert!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().body(1).unwrap().scale > 1.0);
}

#[test]
fn closing_blank_balloon_keeps_empty_path_and_cloud_uses_bubbles_tail() {
    let mut s = typing_session();
    let steps = s.engine.undo_len();
    invoke(&mut s, CommandId::Balloon);
    s.dispatch(UiAction::Balloon { action: BalloonAction::SetShape { shape: BalloonShape::Cloud } }).unwrap();
    drag_canvas(&mut s, 10, [160.0, 120.0], [340.0, 230.0]);
    assert!(s.state.text_typing.is_some());
    text(&mut s, TextAction::Done);
    assert!(s.state.text_typing.is_none());
    assert_eq!(saved_texts(&s).len(), 0);
    let balloons = balloon_paths(&s);
    assert_eq!(balloons.len(), 1);
    let recipe = balloons[0].2.balloon.as_ref().unwrap();
    assert!(matches!(recipe.bodies[0].kind, BalloonBodyKind::Cloud { reps: 10, depth, .. } if (depth - 0.9).abs() < 1e-6));
    assert!(matches!(recipe.tails[0].kind, BalloonTailKind::Bubbles { count: 3, .. }));
    assert_eq!(s.engine.undo_len(), steps + 1);
}

#[test]
fn clicking_inside_closed_shape_with_text_tool_creates_area_text_and_keeps_shape() {
    let (mut s, layer) = path_session(vec![circle([300.0, 260.0], 90.0)]);
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 10, [300.0, 260.0]);
    assert!(s.state.text_typing.is_some());
    write(&mut s, "Inside");
    text(&mut s, TextAction::Done);
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    assert_eq!(obj.path_count(), 1);
    let texts = saved_texts(&s);
    assert_eq!(texts.len(), 1);
    let ti = obj.text_item(texts[0].1).unwrap();
    assert_eq!(ti.links.as_ref(), &[LINE]);
    let TextState::Editable { story, frame, result } = ti.state() else { panic!("editable") };
    assert_eq!(frame.kind, FrameKind::Area);
    assert!(matches!(frame.regions.as_ref().unwrap()[0].operands[0], Operand::Linked { link: 0, part_key: 0 }));
    assert_eq!(story.paragraphs[0].alignment, Some(layer_core::authored::text::TextAlign::Center));
    assert_eq!(story.paragraphs[0].breaks, Some(layer_core::authored::text::LineBreaks::Even));

    let mut left_story = (**story).clone();
    left_story.paragraphs[0].alignment = Some(layer_core::authored::text::TextAlign::Start);
    left_story.paragraphs[0].breaks = None;
    let updated = obj
        .replace_text(texts[0].1, &left_story, frame, result.as_ref().unwrap(), &[], ti.placement)
        .unwrap();
    let edit = s.engine.document().vector_object_edit(layer, updated).unwrap();
    s.layer_edit(edit).unwrap();
    invoke(&mut s, CommandId::Text);
    click_text(&mut s, 20, [300.0, 260.0]);
    text(&mut s, TextAction::Done);
    let obj_after = s.engine.document().scene().vector_layer(layer).unwrap();
    let TextState::Editable { story: after_story, .. } = obj_after.text_item(texts[0].1).unwrap().state() else { panic!("editable") };
    assert_eq!(after_story.paragraphs[0].alignment, None);
    assert_eq!(after_story.paragraphs[0].breaks, None);
}

#[test]
fn tail_tip_tail_middle_and_body_handles_edit_live_in_one_undo_step() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 10, [180.0, 140.0], [360.0, 240.0]);
    write(&mut s, "Aim here");
    text(&mut s, TextAction::Done);

    let (layer, pid, path, to_canvas) = s.selected_single_balloon().unwrap();
    let handles = super::text_balloon::balloon_handles(&path, 1, to_canvas);
    let tip = handles.iter().find(|h| matches!(h.kind, super::text_balloon::BalloonHandleKind::TailTip { .. })).unwrap().canvas_point;
    let mid = handles.iter().find(|h| matches!(h.kind, super::text_balloon::BalloonHandleKind::TailMid { .. })).unwrap().canvas_point;
    let right_edge = handles.iter().find(|h| matches!(h.kind, super::text_balloon::BalloonHandleKind::Body { corner: [1, 0], .. })).unwrap().canvas_point;

    let mut segs = Vec::new();
    s.append_balloon_overlay(&mut segs);
    assert!(!segs.is_empty());

    let steps = s.engine.undo_len();
    let target_tip = [tip[0] - 90.0, tip[1] + 40.0];
    drag_canvas(&mut s, 100, tip, target_tip);
    assert_eq!(s.engine.undo_len(), steps + 1);
    let (_, _, moved_tip_path, _) = s.selected_single_balloon().unwrap();
    let r1 = moved_tip_path.balloon.as_ref().unwrap();
    let cl1 = r1.resolve_tail_centerline(&r1.tails[0]).unwrap();
    let end1 = cl1.subpaths()[0].anchor(1).point();
    let tip_local = to_canvas.inverse().unwrap().map(target_tip);
    assert!((end1[0] - tip_local[0]).abs() < 1.5 && (end1[1] - tip_local[1]).abs() < 1.5);
    assert!((r1.tails[0].attach - 0.5).abs() > 0.01);

    let (_, _, _, to_canvas2) = s.selected_single_balloon().unwrap();
    let mid2 = super::text_balloon::balloon_handles(&moved_tip_path, 1, to_canvas2)
        .into_iter()
        .find(|h| matches!(h.kind, super::text_balloon::BalloonHandleKind::TailMid { .. }))
        .unwrap()
        .canvas_point;
    let bend_to = [mid2[0] + 45.0, mid2[1] + 15.0];
    let steps_b = s.engine.undo_len();
    drag_canvas(&mut s, 200, mid2, bend_to);
    assert_eq!(s.engine.undo_len(), steps_b + 1);
    let (_, _, bent_path, _) = s.selected_single_balloon().unwrap();
    let bent_cl = bent_path.balloon.as_ref().unwrap().resolve_tail_centerline(&bent_path.balloon.as_ref().unwrap().tails[0]).unwrap();
    let bent_mid = bent_cl.subpaths()[0].segment(0).point(0.5);
    let bend_local = to_canvas2.inverse().unwrap().map(bend_to);
    assert!((bent_mid[0] - bend_local[0]).abs() < 1.5 && (bent_mid[1] - bend_local[1]).abs() < 1.5);
    let _ = mid;

    let steps_r = s.engine.undo_len();
    let orig_w = bent_path.balloon.as_ref().unwrap().body(1).unwrap().frame[2];
    drag_canvas(&mut s, 300, right_edge, [right_edge[0] + 80.0, right_edge[1]]);
    assert_eq!(s.engine.undo_len(), steps_r + 1);
    let (_, _, resized_path, _) = s.selected_single_balloon().unwrap();
    let new_w = resized_path.balloon.as_ref().unwrap().body(1).unwrap().frame[2];
    assert!(new_w > orig_w + 60.0, "body width should grow: {orig_w} -> {new_w}");
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let tid = super::text_balloon::linked_text_for_body(obj, pid, 1).unwrap();
    let TextState::Editable { frame, .. } = obj.text_item(tid).unwrap().state() else { panic!("editable") };
    assert!(frame.fit.is_none(), "manual body resize switches Grow to Keep size");

    invoke(&mut s, CommandId::Undo);
    let (_, _, undone_path, _) = s.selected_single_balloon().unwrap();
    assert!((undone_path.balloon.as_ref().unwrap().body(1).unwrap().frame[2] - orig_w).abs() < 0.5);
}

#[test]
fn moving_balloon_moves_words_together_dropping_joins_and_clicking_switches_bodies() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 10, [100.0, 140.0], [260.0, 230.0]);
    write(&mut s, "First");
    text(&mut s, TextAction::Done);

    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 100, [520.0, 140.0], [680.0, 230.0]);
    write(&mut s, "Second");
    text(&mut s, TextAction::Done);

    assert_eq!(balloon_paths(&s).len(), 2);
    assert_eq!(saved_texts(&s).len(), 2);

    let first_before = balloon_paths(&s).into_iter().min_by_key(|b| b.1.0).unwrap();
    let first_center = [180.0, 185.0];
    let first_text_before = saved_texts(&s).into_iter().find(|t| t.2.text.as_ref() == "First").unwrap();
    let orig_text_x = first_text_before.3.fragments[0].origin[0];
    let obj_before = s.engine.document().scene().vector_layer(first_before.0).unwrap();
    let orig_place_x = obj_before.text_item(first_text_before.1).unwrap().placement.0[4];

    drag_canvas(&mut s, 200, first_center, [first_center[0] - 30.0, first_center[1] + 15.0]);
    let obj_after = s.engine.document().scene().vector_layer(first_before.0).unwrap();
    let moved_place_x = obj_after.text_item(first_text_before.1).unwrap().placement.0[4];
    assert!((moved_place_x - (orig_place_x - 30.0)).abs() < 1.5, "linked text must co-move with balloon ({orig_text_x})");
    assert_eq!(balloon_paths(&s).len(), 2, "non-overlapping move must not join");

    let join_steps = s.engine.undo_len();
    drag_canvas(&mut s, 300, [600.0, 185.0], [260.0, 200.0]);
    assert_eq!(s.engine.undo_len(), join_steps + 1);
    let after_join = balloon_paths(&s);
    assert_eq!(after_join.len(), 1, "dropping one balloon onto another joins them");
    let joined_recipe = after_join[0].2.balloon.as_ref().unwrap();
    assert_eq!(joined_recipe.bodies.len(), 2);
    let words: Vec<String> = saved_texts(&s).into_iter().map(|t| t.2.text.to_string()).collect();
    assert!(words.contains(&"First".to_owned()) && words.contains(&"Second".to_owned()));

    let p_b1 = surface_at(&s, [120.0, 200.0]);
    press(&mut s, 400, &[p_b1, p_b1]);
    let body1_key = s.balloons.active_body.unwrap().2;
    let p_b2 = surface_at(&s, [300.0, 200.0]);
    press(&mut s, 460, &[p_b2, p_b2]);
    let body2_key = s.balloons.active_body.unwrap().2;
    assert_ne!(body1_key, body2_key, "clicking different bodies switches active body handles");

    double_click_canvas(&mut s, 520, [120.0, 200.0]);
    assert!(s.state.text_typing.is_some());
    assert_eq!(typed(&s).0, "First");
    text(&mut s, TextAction::Done);

    double_click_canvas(&mut s, 700, [300.0, 200.0]);
    assert!(s.state.text_typing.is_some());
    assert_eq!(typed(&s).0, "Second");
    text(&mut s, TextAction::Done);

    invoke(&mut s, CommandId::Undo);
    assert_eq!(balloon_paths(&s).len(), 2, "undoing join separates both balloons cleanly");
}

fn balloon_prop_set(s: &mut UiSession<Recorder>, layer: OccurrenceHandle, key: &str, value: layer_core::EffectValue) {
    s.dispatch(UiAction::Effect {
        action: EffectAction::Set { layer: occurrence_token(layer), key: key.into(), value },
    })
    .unwrap();
    lay_out(s);
}

fn closed_rect_subpath([x, y, w, h]: [f64; 4]) -> layer_core::authored::vector::Subpath {
    use layer_core::authored::vector::{Anchor, Subpath};
    Subpath::new(
        &[
            Anchor::corner([x, y]),
            Anchor::corner([x + w, y]),
            Anchor::corner([x + w, y + h]),
            Anchor::corner([x, y + h]),
        ],
        true,
    )
}

fn add_path_on_layer(s: &mut UiSession<Recorder>, layer: OccurrenceHandle, subpath: layer_core::authored::vector::Subpath) -> ItemId {
    let doc = s.engine.document();
    let obj = doc.scene().vector_layer(layer).unwrap().clone();
    let src = VectorObject::from_records(vec![path_record(1, vec![subpath])]);
    let (added, updated) = src.copy_items_into(&std::collections::BTreeSet::from([ItemId(1)]), &obj, None).unwrap();
    let id = *added.iter().next().unwrap();
    let edit = doc.vector_object_edit(layer, updated).unwrap();
    s.layer_edit(edit).unwrap();
    id
}

#[test]
fn balloon_selected_bar_shows_approved_controls_and_runs_edit_tail_fit_margin_and_edit_points() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 10, [140.0, 140.0], [340.0, 240.0]);
    write(&mut s, "A long comic speech balloon line that triggers growth when typed!");
    text(&mut s, TextAction::Done);

    let bar = s.state.canvas_bar.as_ref().expect("balloon selected bar");
    assert_eq!(bar.context.kind, CanvasBarKind::VectorPaths);
    let labels: Vec<String> = bar.items.iter().map(|i| i.label.to_string()).collect();
    let expected_margin = format!("Margin {} px", super::text_balloon::default_margin_px(s.text_size()) as u16);
    assert_eq!(labels, vec!["Edit Text", "Add Tail", "Fit to words", expected_margin.as_str(), "Edit points"]);

    let more = s.canvas_bar_menu(bar.context, bar.items.len()).expect("more menu");
    let more_labels: Vec<String> = more.sections.iter().flatten().map(|i| i.label.clone()).collect();
    assert!(more_labels.windows(2).any(|pair| pair == ["Delete", "Duplicate paths"]), "{more_labels:?}");
    assert!(more_labels.contains(&"Flow Around".to_owned()));
    assert!(more_labels.contains(&"Link Balloons".to_owned()));
    assert!(more_labels.contains(&"Crop at Panel".to_owned()));
    assert!(!more_labels.contains(&"Separate Balloons".to_owned()));

    let steps = s.engine.undo_len();
    s.dispatch(UiAction::Balloon { action: BalloonAction::AddTail }).unwrap();
    assert_eq!(s.engine.undo_len(), steps + 1);
    assert_eq!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails.len(), 2);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails.len(), 1);

    let (layer, pid, grown_path, _) = s.selected_single_balloon().unwrap();
    let grown_scale = grown_path.balloon.as_ref().unwrap().body(1).unwrap().scale;
    let grown_w = grown_path.balloon.as_ref().unwrap().body(1).unwrap().frame[2] * grown_scale;
    assert!(grown_scale > 1.0);

    let fit_menu = s.canvas_bar_choice_menu(s.state.canvas_bar.as_ref().unwrap().context, "balloon-fit").unwrap();
    assert_eq!(fit_menu.sections[0].len(), 3);
    s.dispatch(UiAction::Balloon { action: BalloonAction::SetFit { mode: BalloonFitChoice::Keep } }).unwrap();
    lay_out(&mut s);
    let (_, _, kept_path, _) = s.selected_single_balloon().unwrap();
    let kept_body = kept_path.balloon.as_ref().unwrap().body(1).unwrap();
    assert!((kept_body.scale - 1.0).abs() < 1e-6, "leaving Grow bakes scale to 1.0");
    assert!((kept_body.frame[2] - grown_w).abs() < 1.0, "leaving Grow preserves visible size");
    assert_eq!(s.state.canvas_bar.as_ref().unwrap().items[2].label.as_ref(), "Keep size");

    let margin_menu = s.canvas_bar_choice_menu(s.state.canvas_bar.as_ref().unwrap().context, "balloon-margin").unwrap();
    assert!(margin_menu.sections[0].len() >= 5);
    let m_steps = s.engine.undo_len();
    s.dispatch(UiAction::Balloon { action: BalloonAction::SetMargin { px: 28 } }).unwrap();
    lay_out(&mut s);
    assert_eq!(s.engine.undo_len(), m_steps + 1);
    assert_eq!(s.state.canvas_bar.as_ref().unwrap().items[3].label.as_ref(), "Margin 28 px");
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let tid = super::text_balloon::linked_text_for_body(obj, pid, 1).unwrap();
    let TextState::Editable { frame, .. } = obj.text_item(tid).unwrap().state() else { panic!("editable") };
    assert_eq!(frame.regions.as_ref().unwrap()[0].padding, Padding::Disk(28.0));

    let plus_count = |s: &UiSession<Recorder>| -> usize {
        let mut segs = Vec::new();
        s.append_balloon_overlay(&mut segs);
        segs.iter().filter(|seg| seg.marker == 1.0).count()
    };
    assert_eq!(plus_count(&s), 0, "fitted balloon must not show cut plus");
    text(&mut s, TextAction::Edit);
    write(&mut s, " and many extra words that overflow the fixed balloon frame cleanly");
    lay_out(&mut s);
    assert_eq!(plus_count(&s), 2, "cut words while typing in a Keep-size balloon must show the plus");
    text(&mut s, TextAction::Done);
    lay_out(&mut s);
    assert_eq!(plus_count(&s), 2, "cut words on selected balloon must show the plus");
    s.select_vector_items(layer, std::collections::BTreeSet::from([tid])).unwrap();
    assert_eq!(plus_count(&s), 2, "cut words when selecting the text itself must show the plus");
    s.select_vector_items(layer, std::collections::BTreeSet::from([pid])).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::SetFit { mode: BalloonFitChoice::Grow } }).unwrap();
    lay_out(&mut s);
    assert_eq!(plus_count(&s), 0, "Fit to words (Grow) must clear the cut plus");

    s.dispatch(UiAction::Balloon { action: BalloonAction::SetFit { mode: BalloonFitChoice::Shrink } }).unwrap();
    lay_out(&mut s);
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let TextState::Editable { frame, .. } = obj.text_item(tid).unwrap().state() else { panic!("editable") };
    assert!(matches!(frame.fit, Some(f) if f.mode == FitMode::Shrink));

    text(&mut s, TextAction::Edit);
    assert!(s.state.text_typing.is_some());
    text(&mut s, TextAction::Done);

    invoke(&mut s, CommandId::EditPoints);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::EditPoints);
    let curve = s.balloon_body_curve(layer).expect("balloon body curve for EditPoints");
    let anchor0 = curve.records().find_map(|(_, r)| r.path()).unwrap().geometry.subpaths()[0].anchor(0).point();
    let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
    let p_canvas = [ox + curve.map_local(anchor0)[0], oy + curve.map_local(anchor0)[1]];
    let ep_steps = s.engine.undo_len();
    drag_canvas(&mut s, 400, p_canvas, [p_canvas[0], p_canvas[1] + 24.0]);
    assert_eq!(s.engine.undo_len(), ep_steps + 1);
    let edited_path = balloon_paths(&s).remove(0).2;
    let edited_recipe = edited_path.balloon.as_ref().unwrap();
    assert!(matches!(edited_recipe.body(1).unwrap().kind, BalloonBodyKind::Drawn { .. }));
    assert_eq!(edited_recipe.tails.len(), 1, "tails stay attached after Edit Points");
}

#[test]
fn balloon_properties_edit_margin_sides_size_lines_words_shape_pattern_wavy_cap_and_tail() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 16.0 }).unwrap();
    text(&mut s, TextAction::Look { look: TextLook::Italic(true) });
    assert_eq!(s.state.tool_settings.iter().find(|t| t.id == "size").unwrap().value, 16.0);
    invoke(&mut s, CommandId::Balloon);
    assert_eq!(s.state.tool_settings.iter().find(|t| t.id == "size").unwrap().value, 16.0);
    drag_canvas(&mut s, 10, [140.0, 120.0], [440.0, 320.0]);
    write(&mut s, "Balloon properties test");
    text(&mut s, TextAction::Done);

    let story0 = &saved_texts(&s)[0].2;
    let c0 = letter_style(story0, 0);
    assert_eq!(c0.size.unwrap_or(16.0), 16.0);
    assert!(s.font_shelf().emphasis(c0, &story0.fonts).italic, "italic chosen before balloon stays on balloon words");

    let (layer, pid, _, _) = s.selected_single_balloon().unwrap();
    let prop_keys: Vec<String> = s.state.layer_properties.controls.iter().map(|c| c.key.clone()).collect();
    for required in ["balloon_margin_mode", "balloon_margin_all", "balloon_size", "balloon_lines", "balloon_words", "balloon_body_shape", "balloon_tail_kind"] {
        assert!(prop_keys.contains(&required.to_owned()), "missing property {required} in {prop_keys:?}");
    }

    balloon_prop_set(&mut s, layer, "balloon_margin_mode", layer_core::EffectValue::Choice(1));
    assert!(s.state.layer_properties.controls.iter().any(|c| c.key == "balloon_margin_top"));
    balloon_prop_set(&mut s, layer, "balloon_margin_top", layer_core::EffectValue::Number(8.0));
    balloon_prop_set(&mut s, layer, "balloon_margin_right", layer_core::EffectValue::Number(20.0));
    balloon_prop_set(&mut s, layer, "balloon_margin_bottom", layer_core::EffectValue::Number(12.0));
    balloon_prop_set(&mut s, layer, "balloon_margin_left", layer_core::EffectValue::Number(24.0));
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let tid = super::text_balloon::linked_text_for_body(obj, pid, 1).unwrap();
    let TextState::Editable { frame, .. } = obj.text_item(tid).unwrap().state() else { panic!("editable") };
    assert_eq!(frame.regions.as_ref().unwrap()[0].padding, Padding::Edges([8.0, 20.0, 12.0, 24.0]));

    balloon_prop_set(&mut s, layer, "balloon_size", layer_core::EffectValue::Choice(0));
    balloon_prop_set(&mut s, layer, "balloon_words", layer_core::EffectValue::Choice(0));
    let y_top = saved_texts(&s)[0].3.fragments[0].origin[1];
    balloon_prop_set(&mut s, layer, "balloon_words", layer_core::EffectValue::Choice(1));
    let y_mid = saved_texts(&s)[0].3.fragments[0].origin[1];
    balloon_prop_set(&mut s, layer, "balloon_words", layer_core::EffectValue::Choice(2));
    let y_bot = saved_texts(&s)[0].3.fragments[0].origin[1];
    assert!(y_top < y_mid && y_mid < y_bot, "Words Top/Middle/Bottom must move text vertically: {y_top} < {y_mid} < {y_bot}");

    balloon_prop_set(&mut s, layer, "balloon_size", layer_core::EffectValue::Choice(2));
    {
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        let TextState::Editable { frame, .. } = obj.text_item(tid).unwrap().state() else { panic!("editable") };
        assert!(matches!(frame.fit, Some(f) if f.mode == FitMode::Shrink));
    }
    balloon_prop_set(&mut s, layer, "balloon_size", layer_core::EffectValue::Choice(1));
    {
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        let TextState::Editable { frame, .. } = obj.text_item(tid).unwrap().state() else { panic!("editable") };
        assert!(matches!(frame.fit, Some(f) if f.mode == FitMode::Grow));
    }

    balloon_prop_set(&mut s, layer, "balloon_lines", layer_core::EffectValue::Choice(0));
    assert_eq!(saved_texts(&s)[0].2.paragraphs[0].breaks.unwrap_or(LineBreaks::Ordinary), LineBreaks::Ordinary);
    balloon_prop_set(&mut s, layer, "balloon_lines", layer_core::EffectValue::Choice(1));
    assert_eq!(saved_texts(&s)[0].2.paragraphs[0].breaks, Some(LineBreaks::Even));

    balloon_prop_set(&mut s, layer, "balloon_body_shape", layer_core::EffectValue::Choice(1));
    assert!(matches!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().body(1).unwrap().kind, BalloonBodyKind::RoundedRect(_)));
    balloon_prop_set(&mut s, layer, "balloon_corner_radius", layer_core::EffectValue::Number(32.0));
    assert!(matches!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().body(1).unwrap().kind, BalloonBodyKind::RoundedRect(r) if (r[0] - 32.0).abs() < 1e-6));

    balloon_prop_set(&mut s, layer, "balloon_body_shape", layer_core::EffectValue::Choice(4));
    let depth_ctrl = s.state.layer_properties.controls.iter().find(|c| c.key == "balloon_pattern_depth").unwrap();
    let crate::PropertyKind::Number { numeric } = &depth_ctrl.kind else { panic!("number") };
    assert!((numeric.max - 0.5).abs() < 1e-6, "Wavy depth UI max must be capped at 0.5, got {}", numeric.max);
    balloon_prop_set(&mut s, layer, "balloon_pattern_count", layer_core::EffectValue::Number(14.0));
    balloon_prop_set(&mut s, layer, "balloon_pattern_depth", layer_core::EffectValue::Number(0.95));
    assert!(matches!(
        balloon_paths(&s)[0].2.balloon.as_ref().unwrap().body(1).unwrap().kind,
        BalloonBodyKind::Wavy { reps: 14, depth, .. } if (depth - 0.5).abs() < 1e-6
    ));

    balloon_prop_set(&mut s, layer, "balloon_tail_kind", layer_core::EffectValue::Choice(1));
    assert!(matches!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails[0].kind, BalloonTailKind::Round));
    balloon_prop_set(&mut s, layer, "balloon_tail_kind", layer_core::EffectValue::Choice(2));
    assert!(matches!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails[0].kind, BalloonTailKind::Bubbles { .. }));

    let mut s_empty = typing_session();
    invoke(&mut s_empty, CommandId::Balloon);
    drag_canvas(&mut s_empty, 10, [140.0, 120.0], [320.0, 220.0]);
    text(&mut s_empty, TextAction::Done);
    assert!(s_empty.state.layer_properties.controls.iter().any(|c| c.key == "balloon_body_shape"));
    let empty_layer = balloon_paths(&s_empty)[0].0;
    balloon_prop_set(&mut s_empty, empty_layer, "balloon_body_shape", layer_core::EffectValue::Choice(2));
    assert!(matches!(balloon_paths(&s_empty)[0].2.balloon.as_ref().unwrap().body(1).unwrap().kind, BalloonBodyKind::Cloud { .. }));
}

#[test]
fn balloon_more_flow_around_link_separate_and_crop_at_panel_work_and_undo_cleanly() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 16.0 }).unwrap();
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 10, [120.0, 120.0], [440.0, 300.0]);
    write(&mut s, "We have been over this ridge twice already and the pond was right here this morning!");
    text(&mut s, TextAction::Done);
    let (layer, pid, _, _) = s.selected_single_balloon().unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::SetFit { mode: BalloonFitChoice::Keep } }).unwrap();
    lay_out(&mut s);

    let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
    let face_center_local = [350.0 - ox, 210.0 - oy];
    let face_id = add_path_on_layer(&mut s, layer, circle(face_center_local, 42.0));
    s.select_vector_items(layer, std::collections::BTreeSet::from([pid])).unwrap();

    s.dispatch(UiAction::Balloon { action: BalloonAction::FlowAround }).unwrap();
    assert!(s.choosing_balloon_target() && s.command(CommandId::CancelTransform).enabled);
    invoke(&mut s, CommandId::CancelTransform);
    assert!(!s.choosing_balloon_target());

    let flow_steps = s.engine.undo_len();
    s.dispatch(UiAction::Balloon { action: BalloonAction::FlowAround }).unwrap();
    assert!(s.choosing_balloon_target());
    let click_face = surface_at(&s, [350.0, 210.0]);
    press(&mut s, 100, &[click_face, click_face]);
    lay_out(&mut s);
    assert!(!s.choosing_balloon_target());
    assert_eq!(s.engine.undo_len(), flow_steps + 1);
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let tid = super::text_balloon::linked_text_for_body(obj, pid, 1).unwrap();
    let ti = obj.text_item(tid).unwrap();
    assert!(ti.links.contains(&face_id));
    let TextState::Editable { frame, .. } = ti.state() else { panic!("editable") };
    assert_eq!(frame.exclusions.as_ref().unwrap().len(), 1);
    assert!((frame.exclusions.as_ref().unwrap()[0].distance - 4.0).abs() < 1e-6);

    balloon_prop_set(&mut s, layer, "balloon_flow_distance", layer_core::EffectValue::Number(18.0));
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let TextState::Editable { frame, .. } = obj.text_item(tid).unwrap().state() else { panic!("editable") };
    assert!((frame.exclusions.as_ref().unwrap()[0].distance - 18.0).abs() < 1e-6);

    balloon_prop_set(&mut s, layer, "balloon_clear_flow", layer_core::EffectValue::Toggle(true));
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let ti = obj.text_item(tid).unwrap();
    assert!(!ti.links.contains(&face_id), "clearing flow around drops unused link");
    let TextState::Editable { frame, .. } = ti.state() else { panic!("editable") };
    assert!(frame.exclusions.is_none());

    let panel_id = add_path_on_layer(&mut s, layer, closed_rect_subpath([80.0 - ox, 80.0 - oy, 200.0, 280.0]));
    s.select_vector_items(layer, std::collections::BTreeSet::from([pid])).unwrap();
    let crop_steps = s.engine.undo_len();
    s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap();
    assert!(s.choosing_balloon_target());
    let click_panel = surface_at(&s, [100.0, 100.0]);
    press(&mut s, 200, &[click_panel, click_panel]);
    lay_out(&mut s);
    assert!(!s.choosing_balloon_target());
    assert_eq!(s.engine.undo_len(), crop_steps + 1);
    let clipped_path = balloon_paths(&s).into_iter().find(|b| b.1 == pid).unwrap().2;
    assert!(clipped_path.clip.is_some());
    let clipped_text = saved_texts(&s).into_iter().find(|t| t.1 == tid).unwrap();
    let panel_right_local = 280.0 - ox;
    for frag in clipped_text.3.fragments.iter() {
        assert!(frag.origin[0] <= panel_right_local + 1.0, "cropped words must stay inside panel cut: {} > {panel_right_local}", frag.origin[0]);
    }
    let more = s.canvas_bar_menu(s.state.canvas_bar.as_ref().unwrap().context, 5).unwrap();
    assert!(more.sections.iter().flatten().any(|i| i.label == "Remove Panel Crop"));
    s.dispatch(UiAction::Balloon { action: BalloonAction::RemovePanelCrop }).unwrap();
    lay_out(&mut s);
    assert!(balloon_paths(&s).into_iter().find(|b| b.1 == pid).unwrap().2.clip.is_none());
    let _ = panel_id;

    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 300, [500.0, 140.0], [660.0, 240.0]);
    write(&mut s, "Linked");
    text(&mut s, TextAction::Done);
    assert_eq!(balloon_paths(&s).len(), 2);
    let link_steps = s.engine.undo_len();
    s.dispatch(UiAction::Balloon { action: BalloonAction::LinkBalloons }).unwrap();
    assert!(s.choosing_balloon_target());
    let click_first = surface_at(&s, [240.0, 200.0]);
    press(&mut s, 400, &[click_first, click_first]);
    assert!(!s.choosing_balloon_target());
    assert_eq!(s.engine.undo_len(), link_steps + 1);
    let linked_balloons = balloon_paths(&s);
    assert_eq!(linked_balloons.len(), 1);
    let joined_recipe = linked_balloons[0].2.balloon.as_ref().unwrap();
    assert_eq!(joined_recipe.bodies.len(), 2);
    assert!(joined_recipe.tails.iter().any(|t| matches!(t.kind, BalloonTailKind::Link { .. })));

    let more_joined = s.canvas_bar_menu(s.state.canvas_bar.as_ref().unwrap().context, 5).unwrap();
    assert!(more_joined.sections.iter().flatten().any(|i| i.label == "Separate Balloons"));
    let sep_steps = s.engine.undo_len();
    s.dispatch(UiAction::Balloon { action: BalloonAction::SeparateBalloons }).unwrap();
    assert_eq!(s.engine.undo_len(), sep_steps + 1);
    assert_eq!(balloon_paths(&s).len(), 2);
    assert_eq!(saved_texts(&s).len(), 2);
}

fn copy_selected_paths_clip(s: &mut UiSession<Recorder>) -> crate::PixelClip {
    invoke(s, CommandId::Copy);
    let req_id = s.state.requests.iter().rev()
        .find_map(|r| matches!(&r.kind, HostRequestKind::Document { .. }).then_some(r.id))
        .expect("clipboard copy request");
    let capture = s.capture_clipboard(req_id).unwrap();
    let extent = [capture.crop[2].max(1), capture.crop[3].max(1)];
    let clip = capture.finish(
        "balloon-copy".into(),
        layer_core::color::source::rgba8_source(extent, |_, _| [0; 4]),
        Vec::new(),
    ).unwrap();
    s.complete_document_request(req_id, Ok(true)).unwrap();
    clip
}

fn assert_all_balloon_words_inside_outline(s: &UiSession<Recorder>) {
    let scene = s.engine.document().scene();
    for &layer in scene.order() {
        let Some(obj) = scene.vector_layer(layer) else { continue };
        for (_, rec) in obj.records() {
            let Record::Text(ti) = rec else { continue };
            let TextState::Editable { result: Some(res), .. } = ti.state() else { continue };
            let Some((pid, _)) = super::text_balloon::balloon_for_text(obj, ti.id) else { continue };
            let path = obj.path_item(pid).unwrap();
            let [bx0, by0, bx1, by1] = path.bounds();
            let mut next_edge = 1u32;
            let flat = layer_core::authored::vector::region::flatten_geometry(
                &path.geometry,
                path.fill_rule,
                |p| p,
                0.5,
                &mut next_edge,
            );
            let rings = layer_core::authored::vector::region::normalize_shape(&flat.rings, flat.rule);
            for cluster in res.clusters.iter() {
                let Some(frag) = res.fragments.get(cluster.fragment as usize) else { continue };
                let mid_local = ti.placement.map([
                    cluster.origin[0] + cluster.advance[0] * 0.5,
                    cluster.origin[1] - (frag.ascent - frag.descent) * 0.35,
                ]);
                assert!(
                    mid_local[0] >= bx0 - 1.0 && mid_local[0] <= bx1 + 1.0
                        && mid_local[1] >= by0 - 1.0 && mid_local[1] <= by1 + 1.0,
                    "cluster midpoint {mid_local:?} escaped balloon bounds [{bx0}, {by0}, {bx1}, {by1}]"
                );
                assert!(
                    layer_core::authored::vector::region::point_in_rings(mid_local, &rings),
                    "cluster midpoint {mid_local:?} lies outside evaluated balloon outline"
                );
            }
        }
    }
}

#[test]
fn whole_balloon_journey_make_aim_join_copy_cut_flow_resize_undo_save_reopen_and_edit() {
    let mut s = typing_session();
    let start_steps = s.engine.undo_len();
    let start_layers = layer_count(&s);

    invoke(&mut s, CommandId::Balloon);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 16.0 }).unwrap();
    drag_canvas(&mut s, 10, [100.0, 100.0], [340.0, 220.0]);
    text(&mut s, TextAction::Paste { text: "Watch out! That ridge is steeper than it looked from camp.".into() });
    text(&mut s, TextAction::Done);
    let step_make = s.engine.undo_len();
    assert_eq!(step_make, start_steps + 1);
    let (layer1, _pid1, path1, to_canvas1) = s.selected_single_balloon().unwrap();
    assert!(path1.balloon.as_ref().unwrap().body(1).unwrap().scale >= 1.0);
    assert_all_balloon_words_inside_outline(&s);

    let handles1 = super::text_balloon::balloon_handles(&path1, 1, to_canvas1);
    let tip1 = handles1.iter().find(|h| matches!(h.kind, super::text_balloon::BalloonHandleKind::TailTip { .. })).unwrap().canvas_point;
    drag_canvas(&mut s, 40, tip1, [tip1[0] - 45.0, tip1[1] + 50.0]);
    let (_, _, path1_aimed, to_canvas1_aimed) = s.selected_single_balloon().unwrap();
    let mid1 = super::text_balloon::balloon_handles(&path1_aimed, 1, to_canvas1_aimed)
        .into_iter()
        .find(|h| matches!(h.kind, super::text_balloon::BalloonHandleKind::TailMid { .. }))
        .unwrap()
        .canvas_point;
    drag_canvas(&mut s, 70, mid1, [mid1[0] + 30.0, mid1[1] - 10.0]);
    s.dispatch(UiAction::Balloon { action: BalloonAction::AddTail }).unwrap();
    let step_tails = s.engine.undo_len();
    assert_eq!(step_tails, step_make + 3);
    assert_eq!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails.len(), 2);

    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 100, [420.0, 120.0], [640.0, 230.0]);
    write(&mut s, "I know!");
    text(&mut s, TextAction::Done);
    let step_second = s.engine.undo_len();
    assert_eq!(balloon_paths(&s).len(), 2);

    s.dispatch(UiAction::Balloon { action: BalloonAction::LinkBalloons }).unwrap();
    let click_b1 = surface_at(&s, [220.0, 160.0]);
    press(&mut s, 130, &[click_b1, click_b1]);
    lay_out(&mut s);
    let step_join = s.engine.undo_len();
    assert_eq!(step_join, step_second + 1);
    assert_eq!(balloon_paths(&s).len(), 1);
    let (joined_layer, joined_pid, joined_path, _) = s.selected_single_balloon().unwrap();
    assert_eq!(joined_layer, layer1);
    assert_eq!(joined_path.balloon.as_ref().unwrap().bodies.len(), 2);
    assert_eq!(saved_texts(&s).len(), 2);

    let clip = copy_selected_paths_clip(&mut s);
    let (layer2, create_l2) = s.engine.document().create_vector_layer_edit("Copy Layer", VectorObject::default(), None, 0).unwrap();
    s.layer_edit(create_l2).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: occurrence_token(layer2), extend: false, toggle: false } }).unwrap();
    s.paste_clip(&clip, crate::PasteMode::InPlace).unwrap();
    lay_out(&mut s);
    let step_copy_layer = s.engine.undo_len();
    let (pasted_layer, pasted_pid, pasted_path, _) = s.selected_single_balloon().unwrap();
    assert_eq!(pasted_layer, layer2);
    assert_eq!(pasted_path.balloon.as_ref().unwrap().bodies.len(), 2);
    let obj2 = s.engine.document().scene().vector_layer(layer2).unwrap();
    let pasted_texts = super::text_balloon::linked_texts_for_balloon(obj2, pasted_pid);
    assert_eq!(pasted_texts.len(), 2, "pasting a joined balloon to another layer carries both linked texts");
    for (tid, _) in &pasted_texts {
        assert!(obj2.text_item(*tid).unwrap().links.contains(&pasted_pid));
    }

    invoke(&mut s, CommandId::DuplicateVectorPaths);
    assert_eq!(
        s.engine.document().scene().vector_layer(layer2).unwrap().paths().filter(|(_, p)| p.balloon.is_some()).count(),
        2
    );
    invoke(&mut s, CommandId::ClearSelected);
    let obj2_after_del = s.engine.document().scene().vector_layer(layer2).unwrap();
    assert_eq!(obj2_after_del.paths().filter(|(_, p)| p.balloon.is_some()).count(), 1);
    assert_eq!(
        obj2_after_del.records().filter(|(_, r)| matches!(r, Record::Text(_))).count(),
        2,
        "deleting a duplicated balloon removes its linked texts together"
    );

    s.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: occurrence_token(layer1), extend: false, toggle: false } }).unwrap();
    s.select_vector_items(layer1, std::collections::BTreeSet::from([joined_pid])).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::SeparateBalloons }).unwrap();
    lay_out(&mut s);
    let step_separate = s.engine.undo_len();
    let obj1_sep = s.engine.document().scene().vector_layer(layer1).unwrap();
    assert_eq!(obj1_sep.paths().filter(|(_, p)| p.balloon.is_some()).count(), 2);
    let (watch_pid, watch_key) = obj1_sep
        .paths()
        .find_map(|(_, p)| {
            let bkey = p.balloon.as_ref()?.bodies[0].key;
            let tid = super::text_balloon::linked_text_for_body(obj1_sep, p.id, bkey)?;
            let TextState::Editable { story, .. } = obj1_sep.text_item(tid)?.state() else { return None };
            story.text.contains("Watch out").then_some((p.id, bkey))
        })
        .expect("separated balloon with Watch out words");

    s.select_vector_items(layer1, std::collections::BTreeSet::from([watch_pid])).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::SetFit { mode: BalloonFitChoice::Keep } }).unwrap();
    lay_out(&mut s);
    let [ox1, oy1] = s.engine.document().scene().occurrence_offset64(layer1);
    let face_id = add_path_on_layer(&mut s, layer1, circle([285.0 - ox1, 160.0 - oy1], 32.0));
    s.select_vector_items(layer1, std::collections::BTreeSet::from([watch_pid])).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::FlowAround }).unwrap();
    let click_face = surface_at(&s, [285.0, 160.0]);
    press(&mut s, 200, &[click_face, click_face]);
    lay_out(&mut s);
    balloon_prop_set(&mut s, layer1, "balloon_flow_distance", layer_core::EffectValue::Number(14.0));
    let obj1_flow = s.engine.document().scene().vector_layer(layer1).unwrap();
    let tid1 = super::text_balloon::linked_text_for_body(obj1_flow, watch_pid, watch_key).unwrap();
    assert!(obj1_flow.text_item(tid1).unwrap().links.contains(&face_id));

    let _panel_id = add_path_on_layer(&mut s, layer1, closed_rect_subpath([60.0 - ox1, 60.0 - oy1, 210.0, 260.0]));
    s.select_vector_items(layer1, std::collections::BTreeSet::from([watch_pid])).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap();
    let click_panel = surface_at(&s, [80.0, 80.0]);
    press(&mut s, 240, &[click_panel, click_panel]);
    lay_out(&mut s);
    let (_, _, cropped_path, cropped_to_canvas) = s.selected_single_balloon().unwrap();
    assert!(cropped_path.clip.is_some());

    let right_handle = super::text_balloon::balloon_handles(&cropped_path, watch_key, cropped_to_canvas)
        .into_iter()
        .find(|h| matches!(h.kind, super::text_balloon::BalloonHandleKind::Body { corner: [1, 0], .. }))
        .unwrap()
        .canvas_point;
    let width_before = cropped_path.balloon.as_ref().unwrap().body(watch_key).unwrap().frame[2];
    drag_canvas(&mut s, 280, right_handle, [right_handle[0] + 40.0, right_handle[1]]);
    let (_, _, resized_path, _) = s.selected_single_balloon().unwrap();
    assert!(resized_path.balloon.as_ref().unwrap().body(watch_key).unwrap().frame[2] > width_before + 20.0);

    let final_steps = s.engine.undo_len();
    assert!(final_steps > step_separate && step_copy_layer > step_join);
    for _ in start_steps..final_steps {
        invoke(&mut s, CommandId::Undo);
        lay_out(&mut s);
    }
    assert_eq!((layer_count(&s), balloon_paths(&s).len(), saved_texts(&s).len()), (start_layers, 0, 0));
    for _ in start_steps..final_steps {
        invoke(&mut s, CommandId::Redo);
        lay_out(&mut s);
    }
    assert_eq!(balloon_paths(&s).len(), 3);
    assert_eq!(saved_texts(&s).len(), 4);

    let mut reopened_s = reopened(&s);
    assert_eq!(balloon_paths(&reopened_s).len(), 3);
    assert_eq!(saved_texts(&reopened_s).len(), 4);
    for &layer in reopened_s.engine.document().scene().order() {
        let Some(obj) = reopened_s.engine.document().scene().vector_layer(layer) else { continue };
        assert!(obj.validate().is_ok());
        for (_, r) in obj.records() {
            if let Record::Text(ti) = r {
                assert!(matches!(ti.state(), TextState::Editable { .. }), "reopened balloon text must stay editable");
            }
        }
    }

    let (r_l2, r_p2, r_path2) = balloon_paths(&reopened_s)
        .into_iter()
        .find(|b| b.2.balloon.as_ref().unwrap().bodies.len() == 2)
        .expect("reopened joined balloon on second layer");
    let r_b2_key = r_path2.balloon.as_ref().unwrap().bodies[1].key;
    let r_b2_frame = r_path2.balloon.as_ref().unwrap().bodies[1].frame;
    let [rox2, roy2] = reopened_s.engine.document().scene().occurrence_offset64(r_l2);
    let r_m2 = reopened_s.engine.document().scene().vector_layer(r_l2).unwrap().transform();
    let b2_local = [r_b2_frame[0] + r_b2_frame[2] * 0.5, r_b2_frame[1] + r_b2_frame[3] * 0.5];
    let b2_doc = [rox2 + r_m2.map(b2_local)[0], roy2 + r_m2.map(b2_local)[1]];
    invoke(&mut reopened_s, CommandId::Move);
    reopened_s.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: occurrence_token(r_l2), extend: false, toggle: false } }).unwrap();
    reopened_s.select_vector_items(r_l2, std::collections::BTreeSet::from([r_p2])).unwrap();
    double_click_canvas(&mut reopened_s, 400, b2_doc);
    assert!(reopened_s.state.text_typing.is_some(), "reopened joined balloon body 2 opens for editing");
    write(&mut reopened_s, " Wait for me!");
    text(&mut reopened_s, TextAction::Done);
    let obj2_edited = reopened_s.engine.document().scene().vector_layer(r_l2).unwrap();
    let tid_b2 = super::text_balloon::linked_text_for_body(obj2_edited, r_p2, r_b2_key).unwrap();
    let TextState::Editable { story, result: Some(res), .. } = obj2_edited.text_item(tid_b2).unwrap().state() else { panic!("editable") };
    assert!(story.text.contains("Wait for me!"));
    let edited_scale = obj2_edited.path_item(r_p2).unwrap()
        .balloon.as_ref().unwrap().body(r_b2_key).unwrap().scale;
    assert!((edited_scale - res.fit).abs() < 1e-6);
    assert_all_balloon_words_inside_outline(&reopened_s);
}

#[test]
fn empty_balloon_and_worded_balloon_pass_capy_1_1_3_older_reader_checks() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 10, [150.0, 140.0], [370.0, 260.0]);
    text(&mut s, TextAction::Done);

    let (layer, _pid, path) = balloon_paths(&s).remove(0);
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    assert!(!obj.uses_newer_required(), "empty balloon must stay in released 1.1.3 vocabulary");
    assert!(!obj.needs_fallback(), "empty balloon must open directly as a path in Capy 1.1.3");
    let (eval_geo, eval_rule) = path.balloon.as_ref().unwrap().evaluate().unwrap();
    assert_eq!(*path.geometry, eval_geo, "V1 always stores the finished balloon outline");
    assert_eq!(path.fill_rule, eval_rule);

    let mut plain_path = path.clone();
    plain_path.balloon = None;
    let legacy_obj = VectorObject::from_records(vec![Record::Path(plain_path)]);
    assert!(!legacy_obj.uses_newer_required());
    let legacy_path = legacy_obj.paths().next().unwrap().1;
    assert_eq!(*legacy_path.geometry, eval_geo);
    assert_eq!(legacy_path.style, path.style);

    let mut reopened_empty = reopened(&s);
    let (re_layer, re_pid, re_path) = balloon_paths(&reopened_empty).remove(0);
    let re_obj = reopened_empty.engine.document().scene().vector_layer(re_layer).unwrap();
    assert!(!re_obj.uses_newer_required());
    assert!(!re_obj.needs_fallback());
    assert!(re_path.balloon.is_some());

    invoke(&mut reopened_empty, CommandId::Move);
    reopened_empty.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: occurrence_token(re_layer), extend: false, toggle: false } }).unwrap();
    reopened_empty.select_vector_items(re_layer, std::collections::BTreeSet::from([re_pid])).unwrap();
    text(&mut reopened_empty, TextAction::Edit);
    assert!(reopened_empty.state.text_typing.is_some());
    write(&mut reopened_empty, "Now it has comic words that grow!");
    text(&mut reopened_empty, TextAction::Done);
    let worded_obj = reopened_empty.engine.document().scene().vector_layer(re_layer).unwrap();
    assert!(worded_obj.uses_newer_required());
    assert!(worded_obj.needs_fallback());

    let reopened_worded = reopened(&reopened_empty);
    let (rw_layer, rw_pid, rw_path) = balloon_paths(&reopened_worded).remove(0);
    let rw_obj = reopened_worded.engine.document().scene().vector_layer(rw_layer).unwrap();
    let rw_tid = super::text_balloon::linked_text_for_body(rw_obj, rw_pid, 1).unwrap();
    let TextState::Editable { story, result: Some(res), .. } = rw_obj.text_item(rw_tid).unwrap().state() else { panic!("editable") };
    assert_eq!(story.text.as_ref(), "Now it has comic words that grow!");
    let body_scale = rw_path.balloon.as_ref().unwrap().body(1).unwrap().scale;
    assert!((body_scale - res.fit).abs() < 1e-6);
    assert_all_balloon_words_inside_outline(&reopened_worded);
}

fn typing_session_sized(w: u32, h: u32) -> UiSession<Recorder> {
    let doc = Document::new(
        layer_core::PortableId::random(),
        w,
        h,
        layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
    );
    let mut s = launched(UiSession::new(Recorder::default(), doc, [1200, 900], Platform::Gtk).unwrap());
    s.install_text_layout(&(Arc::new(Typesetter::new(FONTS.clone())) as Arc<dyn TextLayout>));
    s
}

fn centerline_bend_distance(cl: &layer_core::authored::vector::PathGeometry) -> f64 {
    let sp = &cl.subpaths()[0];
    let a = sp.anchor(0).point();
    let b = sp.anchor(sp.len() - 1).point();
    let segs: Vec<_> = sp.segments().collect();
    let mid = segs[segs.len() / 2].point(if segs.len() % 2 == 1 { 0.5 } else { 0.0 });
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx.hypot(dy).max(1e-6);
    ((mid[0] - a[0]) * -dy + (mid[1] - a[1]) * dx).abs() / len
}

#[test]
fn clicked_balloon_scales_with_em_across_canvas_sizes_and_properties_use_text_em() {
    let speech = "Wait right here by the ridge! The trail splits just past the creek. I will scout ahead and call back.";
    let mut ratios = Vec::new();
    for (w, h) in [(800u32, 600u32), (1600, 1000), (4960, 7016)] {
        let mut s = typing_session_sized(w, h);
        let em = s.default_text_size();
        assert!((em - (f64::from(w.min(h)) / 16.0).round().max(8.0)).abs() < 1e-6);
        invoke(&mut s, CommandId::Balloon);
        click_text(&mut s, 10, [f64::from(w) * 0.5, f64::from(h) * 0.5]);
        assert!(s.state.text_typing.is_some());

        let initial_path = balloon_paths(&s).remove(0).2;
        let initial_recipe = initial_path.balloon.as_ref().unwrap();
        let b0 = initial_recipe.body(1).unwrap();
        assert!((b0.frame[2] / em - 5.5).abs() < 1e-4, "{w}x{h}: click width {} vs 5.5*{em}", b0.frame[2]);
        assert!((b0.frame[3] / em - 3.2).abs() < 1e-4, "{w}x{h}: click height {} vs 3.2*{em}", b0.frame[3]);
        let stroke_w = initial_path.style.strokes().next().unwrap().width;
        assert!((stroke_w - (em / 20.0).max(1.0)).abs() < 0.05, "{w}x{h}: stroke_w={stroke_w} vs {}", (em / 20.0).max(1.0));
        let t0 = &initial_recipe.tails[0];
        let cl0 = initial_recipe.resolve_tail_centerline(t0).unwrap();
        let (ts, te) = (cl0.subpaths()[0].anchor(0).point(), cl0.subpaths()[0].anchor(cl0.subpaths()[0].len() - 1).point());
        let tail_len = (te[0] - ts[0]).hypot(te[1] - ts[1]);
        let tail_len_em = tail_len / em;
        let tail_w_em = t0.base_width / em;
        assert!((tail_len_em - 0.45 * 3.2).abs() < 1e-4, "{w}x{h}: tail len/em={tail_len_em}");
        assert!((tail_w_em - 0.18 * 3.2).abs() < 1e-4, "{w}x{h}: tail w/em={tail_w_em}");

        text(&mut s, TextAction::Paste { text: speech.into() });
        text(&mut s, TextAction::Done);
        assert_all_balloon_words_inside_outline(&s);

        let (layer, pid, _, _) = s.selected_single_balloon().unwrap();
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        let tid = super::text_balloon::linked_text_for_body(obj, pid, 1).unwrap();
        let TextState::Editable { frame, result: Some(res), .. } = obj.text_item(tid).unwrap().state() else { panic!("editable") };
        assert!(res.clusters.len() >= 80, "{w}x{h}: all three sentences must lay out, got {} clusters", res.clusters.len());
        let Padding::Disk(margin) = frame.regions.as_ref().unwrap()[0].padding else { panic!("disk padding") };
        assert!((margin - (0.5 * em).round()).abs() < 1e-6, "{w}x{h}: margin {margin} vs 0.5*{em}");
        ratios.push((tail_len_em, tail_w_em, margin / em));

        let bar_ctx = s.state.canvas_bar.as_ref().unwrap().context;
        let margin_menu = s.canvas_bar_choice_menu(bar_ctx, "balloon-margin").unwrap();
        let menu_labels: Vec<String> = margin_menu.sections[0].iter().map(|i| i.label.clone()).collect();
        let expected_labels: Vec<String> = [0.0, 0.2, 0.35, 0.5, 0.7, 1.0, 1.4]
            .into_iter()
            .map(|f| format!("{} px", (f * em).round() as u16))
            .collect();
        assert_eq!(menu_labels, expected_labels);

        let margin_ctrl = s.state.layer_properties.controls.iter().find(|c| c.key == "balloon_margin_all").unwrap();
        let crate::PropertyKind::Number { numeric } = &margin_ctrl.kind else { panic!("number") };
        assert!((numeric.max - 1000.0).abs() < 1e-6);
        assert!((numeric.soft_max - 64.0_f64.max(1.5 * em)).abs() < 1e-6);
        assert_eq!(numeric.default_value, Some((0.5 * em).round()));

        balloon_prop_set(&mut s, layer, "balloon_margin_all", layer_core::EffectValue::Number(420.0));
        s.dispatch(UiAction::Effect {
            action: EffectAction::Reset { layer: occurrence_token(layer), key: "balloon_margin_all".into() },
        }).unwrap();
        lay_out(&mut s);
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        let TextState::Editable { frame, .. } = obj.text_item(tid).unwrap().state() else { panic!("editable") };
        assert_eq!(frame.regions.as_ref().unwrap()[0].padding, Padding::Disk((0.5 * em).round()));

        balloon_prop_set(&mut s, layer, "balloon_body_shape", layer_core::EffectValue::Choice(1));
        let corner_ctrl = s.state.layer_properties.controls.iter().find(|c| c.key == "balloon_corner_radius").unwrap();
        let crate::PropertyKind::Number { numeric: c_num } = &corner_ctrl.kind else { panic!("number") };
        assert!((c_num.max - 1000.0).abs() < 1e-6);
        assert!((c_num.soft_max - 64.0_f64.max(1.5 * em)).abs() < 1e-6);
        assert_eq!(c_num.default_value, Some((0.6 * em).round()));
    }
    for r in &ratios[1..] {
        assert!((r.0 - ratios[0].0).abs() < 1e-4);
        assert!((r.1 - ratios[0].1).abs() < 1e-4);
        assert!((r.2 - ratios[0].2).abs() < 0.02);
    }
}

#[test]
fn clicked_balloon_grows_past_two_and_a_half_times_for_long_speech() {
    let mut s = typing_session_sized(1600, 1000);
    invoke(&mut s, CommandId::Balloon);
    click_text(&mut s, 10, [800.0, 500.0]);
    let long_speech = "Every single word of this long speech must still sit comfortably inside the speech balloon without clipping off the bottom edge! Even when a character launches into a full dramatic monologue about the map, the compass, the broken bridge, the rising river, the lantern oil, the missing boots, and the three shortcuts that all led straight back to the same muddy fork in the trail, the balloon keeps growing smoothly to hold the whole monologue cleanly from start to finish.";
    text(&mut s, TextAction::Paste { text: long_speech.into() });
    text(&mut s, TextAction::Done);

    let (layer, pid, path, _) = s.selected_single_balloon().unwrap();
    let scale = path.balloon.as_ref().unwrap().body(1).unwrap().scale;
    assert!(scale > 2.5 && scale <= 8.0, "expected Grow scale past 2.5x up to 8x, got {scale}");
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let tid = super::text_balloon::linked_text_for_body(obj, pid, 1).unwrap();
    let TextState::Editable { frame, result: Some(res), .. } = obj.text_item(tid).unwrap().state() else { panic!("editable") };
    assert!((frame.fit.unwrap().max_ratio - 8.0).abs() < 1e-6);
    assert!(res.clusters.len() >= 380, "all words must fit without truncation, got {} clusters", res.clusters.len());
    assert_all_balloon_words_inside_outline(&s);
}

#[test]
fn edit_points_on_balloon_body_preserves_bent_tail_and_bent_link_curves() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 10, [100.0, 120.0], [300.0, 230.0]);
    write(&mut s, "First");
    text(&mut s, TextAction::Done);

    let (_, _, path1, to_canvas1) = s.selected_single_balloon().unwrap();
    let tail1_key = path1.balloon.as_ref().unwrap().tails[0].key;
    let mid1 = super::text_balloon::balloon_handles(&path1, 1, to_canvas1)
        .into_iter()
        .find(|h| matches!(h.kind, super::text_balloon::BalloonHandleKind::TailMid { tail_key } if tail_key == tail1_key))
        .unwrap()
        .canvas_point;
    drag_canvas(&mut s, 60, mid1, [mid1[0] + 60.0, mid1[1] + 20.0]);
    let bent_tail_before = {
        let r = balloon_paths(&s)[0].2.balloon.as_ref().unwrap().clone();
        centerline_bend_distance(&r.resolve_tail_centerline(r.tail(tail1_key).unwrap()).unwrap())
    };
    assert!(bent_tail_before > 30.0, "tail should be bent before Edit Points: {bent_tail_before}");

    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 120, [500.0, 140.0], [680.0, 250.0]);
    write(&mut s, "Second");
    text(&mut s, TextAction::Done);
    s.dispatch(UiAction::Balloon { action: BalloonAction::LinkBalloons }).unwrap();
    let click_b1 = surface_at(&s, [200.0, 175.0]);
    press(&mut s, 180, &[click_b1, click_b1]);
    lay_out(&mut s);

    let (layer, _, joined_path, to_canvas_j) = s.selected_single_balloon().unwrap();
    let joined_recipe = joined_path.balloon.as_ref().unwrap();
    let link_tail = joined_recipe.tails.iter().find(|t| matches!(t.kind, BalloonTailKind::Link { .. })).unwrap();
    let link_key = link_tail.key;
    let body_a = link_tail.body_key;
    let BalloonTailKind::Link { other_body: body_b, .. } = link_tail.kind else { panic!("link") };
    let tail_on_a = joined_recipe
        .tails
        .iter()
        .find(|t| !matches!(t.kind, BalloonTailKind::Link { .. }) && centerline_bend_distance(&joined_recipe.resolve_tail_centerline(t).unwrap()) > 25.0)
        .unwrap()
        .key;
    let tail_owner = joined_recipe.tail(tail_on_a).unwrap().body_key;

    let link_mid = super::text_balloon::balloon_handles(&joined_path, body_a, to_canvas_j)
        .into_iter()
        .find(|h| matches!(h.kind, super::text_balloon::BalloonHandleKind::TailMid { tail_key } if tail_key == link_key))
        .unwrap()
        .canvas_point;
    drag_canvas(&mut s, 240, link_mid, [link_mid[0], link_mid[1] - 55.0]);
    let bent_link_before = {
        let r = balloon_paths(&s)[0].2.balloon.as_ref().unwrap().clone();
        centerline_bend_distance(&r.resolve_tail_centerline(r.tail(link_key).unwrap()).unwrap())
    };
    assert!(bent_link_before > 30.0, "link should be bent before Edit Points: {bent_link_before}");

    for &bkey in &[tail_owner, if tail_owner == body_a { body_b } else { body_a }] {
        invoke(&mut s, CommandId::Move);
        let (_, pid, _, _) = s.selected_single_balloon().unwrap();
        s.set_active_balloon_body(layer, pid, bkey);
        invoke(&mut s, CommandId::EditPoints);
        let curve = s.balloon_body_curve(layer).unwrap();
        let anchor0 = curve.records().find_map(|(_, r)| r.path()).unwrap().geometry.subpaths()[0].anchor(0).point();
        let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
        let p_canvas = [ox + curve.map_local(anchor0)[0], oy + curve.map_local(anchor0)[1]];
        drag_canvas(&mut s, 320 + bkey * 40, p_canvas, [p_canvas[0], p_canvas[1] - 20.0]);

        let after_recipe = balloon_paths(&s)[0].2.balloon.as_ref().unwrap().clone();
        let tail_bend = centerline_bend_distance(&after_recipe.resolve_tail_centerline(after_recipe.tail(tail_on_a).unwrap()).unwrap());
        let link_bend = centerline_bend_distance(&after_recipe.resolve_tail_centerline(after_recipe.tail(link_key).unwrap()).unwrap());
        assert!(tail_bend > 20.0, "Edit Points on body {bkey} must keep bent tail curve, got {tail_bend}");
        assert!(link_bend > 20.0, "Edit Points on body {bkey} must keep bent link curve, got {link_bend}");
    }
}

#[test]
fn hover_and_hit_tests_flatten_same_path_count_with_ten_thousand_paths_as_with_ten() {
    let measure = |extra_paths: usize| -> (usize, usize, usize) {
        let mut s = typing_session();
        invoke(&mut s, CommandId::Text);
        s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
        invoke(&mut s, CommandId::Balloon);
        drag_canvas(&mut s, 10, [100.0, 100.0], [260.0, 190.0]);
        write(&mut s, "Hi");
        text(&mut s, TextAction::Done);
        let (layer, pid, _, _) = s.selected_single_balloon().unwrap();
        let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);

        let mut records = Vec::with_capacity(extra_paths + 1);
        records.push(path_record(1, vec![circle([400.0 - ox, 150.0 - oy], 30.0)]));
        for i in 0..extra_paths {
            let col = (i % 100) as f64;
            let row = (i / 100) as f64;
            records.push(path_record(
                (i + 2) as u64,
                vec![closed_rect_subpath([1000.0 + col * 40.0 - ox, 1000.0 + row * 40.0 - oy, 20.0, 20.0])],
            ));
        }
        let doc = s.engine.document();
        let obj = doc.scene().vector_layer(layer).unwrap().clone();
        let src = VectorObject::from_records(records);
        let ids: std::collections::BTreeSet<ItemId> = (1..=(extra_paths as u64 + 1)).map(ItemId).collect();
        let (_, updated) = src.copy_items_into(&ids, &obj, None).unwrap();
        let edit = doc.vector_object_edit(layer, updated).unwrap();
        s.layer_edit(edit).unwrap();
        s.select_vector_items(layer, std::collections::BTreeSet::from([pid])).unwrap();

        s.dispatch(UiAction::Balloon { action: BalloonAction::FlowAround }).unwrap();
        assert!(s.choosing_balloon_target());
        let mut hover_at = |pt: [f64; 2], ts: u64| -> usize {
            let _ = super::text_balloon::take_shape_under_flattens();
            let mut e = event(&s, ts, PenPhase::Hover, 0.0);
            (e.surface_position, e.tool) = (surface_at(&s, pt), layer_engine::ToolKind::Mouse);
            s.cursor_input(Some(e));
            let mut segs = Vec::new();
            s.append_balloon_overlay(&mut segs);
            super::text_balloon::take_shape_under_flattens()
        };
        let empty = hover_at([620.0, 150.0], 1000);
        let on_target = hover_at([400.0, 150.0], 2000);
        let _ = super::text_balloon::take_shape_under_flattens();
        assert!(s.closed_shape_under([180.0, 145.0]).is_some());
        let on_balloon = super::text_balloon::take_shape_under_flattens();
        (empty, on_target, on_balloon)
    };
    let small = measure(10);
    let large = measure(10_000);
    assert_eq!(large, small, "flatten count with 10,000 paths {large:?} must equal 10 paths {small:?}");
    assert_eq!(small.0, 0, "hovering empty space must flatten 0 paths");
    assert!(small.1 <= 1 && small.2 <= 1, "hovering one shape must flatten at most 1 path: {small:?}");
}

#[test]
fn clearing_flow_around_while_typing_drops_exclusions_and_unused_links() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 16.0 }).unwrap();
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 10, [120.0, 120.0], [440.0, 300.0]);
    write(&mut s, "We have been over this ridge twice already and the pond was right here!");
    text(&mut s, TextAction::Done);
    let (layer, pid, _, _) = s.selected_single_balloon().unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::SetFit { mode: BalloonFitChoice::Keep } }).unwrap();
    lay_out(&mut s);

    let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
    let face_id = add_path_on_layer(&mut s, layer, circle([350.0 - ox, 210.0 - oy], 40.0));
    s.select_vector_items(layer, std::collections::BTreeSet::from([pid])).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::FlowAround }).unwrap();
    let click_face = surface_at(&s, [350.0, 210.0]);
    press(&mut s, 100, &[click_face, click_face]);
    lay_out(&mut s);

    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let tid = super::text_balloon::linked_text_for_body(obj, pid, 1).unwrap();
    assert!(obj.text_item(tid).unwrap().links.contains(&face_id));

    double_click_canvas(&mut s, 200, [200.0, 200.0]);
    assert!(s.state.text_typing.is_some());
    balloon_prop_set(&mut s, layer, "balloon_clear_flow", layer_core::EffectValue::Toggle(true));
    {
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        let ti = obj.text_item(tid).unwrap();
        assert_eq!(ti.links.as_ref(), &[pid], "clearing flow around while typing drops unused link immediately");
        let TextState::Editable { frame, .. } = ti.state() else { panic!("editable") };
        assert!(frame.exclusions.is_none());
    }
    write(&mut s, " Still clear!");
    text(&mut s, TextAction::Done);
    {
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        let ti = obj.text_item(tid).unwrap();
        assert_eq!(ti.links.as_ref(), &[pid], "closing typing keeps pruned links");
        let TextState::Editable { story, frame, .. } = ti.state() else { panic!("editable") };
        assert!(story.text.contains("Still clear!"));
        assert!(frame.exclusions.is_none());
    }
    invoke(&mut s, CommandId::Undo);
    {
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        let ti = obj.text_item(tid).unwrap();
        assert!(ti.links.contains(&face_id), "undoing restores flow around link");
        let TextState::Editable { frame, .. } = ti.state() else { panic!("editable") };
        assert!(frame.exclusions.is_some());
    }
    invoke(&mut s, CommandId::Redo);
    {
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        let ti = obj.text_item(tid).unwrap();
        assert_eq!(ti.links.as_ref(), &[pid]);
        let TextState::Editable { frame, .. } = ti.state() else { panic!("editable") };
        assert!(frame.exclusions.is_none());
    }
}

#[test]
fn balloon_words_whose_font_comes_late_wait_grow_and_add_no_undo_step() {
    let finishes: [fn(&mut UiSession<Recorder>); 2] = [
        |s| at_once(s, TextAction::Done),
        |s| { invoke(s, CommandId::Pencil); },
    ];
    let speech = "We have to cross the river before sundown because the bridge will wash away in the storm tonight!";
    for finish in finishes {
        let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
        let mut s = typing_session_with(&fonts);
        invoke(&mut s, CommandId::Balloon);
        drag_canvas_at_once(&mut s, 10, [140.0, 140.0], [280.0, 220.0]);
        at_once(&mut s, TextAction::Font { pick: FontPick::plain(LATE), group: None });
        type_at_once(&mut s, speech);
        finish(&mut s);
        assert!(!s.typing.open());
        assert_text(&s, speech, None);
        let (layer, pid, _) = balloon_paths(&s).remove(0);
        assert!(super::text_balloon::linked_text_for_body(s.engine.document().scene().vector_layer(layer).unwrap(), pid, 1).is_some());

        s.refresh_file_state();
        let (steps, modified) = (s.engine.undo_len(), s.state.document_file.modified);
        lay_out_with(&mut s, &fonts);
        assert_text(&s, speech, Some(LATE));
        s.refresh_file_state();
        assert_eq!((s.engine.undo_len(), s.state.document_file.modified), (steps, modified), "late layout adds no undo step or dirty state");
        let (_, _, path) = balloon_paths(&s).remove(0);
        assert!(path.balloon.as_ref().unwrap().body(1).unwrap().scale > 1.0, "growing balloon scales up once its font arrives");
        assert_all_balloon_words_inside_outline(&s);
    }
}

#[test]
fn done_on_balloon_keeps_words_whatever_their_font_waits_for() {
    let own = FontDescriptor::new(vec!["Adwaita Sans".into()]);
    let waits: [(_, Answer); 2] = [
        (own, |_| None),
        (library_font(LATE), |at_once| at_once.then(|| layer_text::Outcome::NeedAssets(Vec::new()))),
    ];
    for (font, answer) in waits {
        let seed_fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
        seed_fonts.add(ADWAITA.into(), [8; 32]).unwrap();
        let mut drawn = typing_session_with(&seed_fonts);
        drawn.know_fonts(&seed_fonts.known());
        invoke(&mut drawn, CommandId::Balloon);
        drag_canvas_at_once(&mut drawn, 10, [120.0, 120.0], [360.0, 260.0]);
        let pick = match font.catalog.as_deref() {
            Some(id) => FontPick::plain(id),
            None => FontPick::plain(seed_fonts.known().added[0].id.clone()),
        };
        at_once(&mut drawn, TextAction::Font { pick, group: None });
        type_at_once(&mut drawn, "Dear");
        lay_out_with(&mut drawn, &seed_fonts);
        at_once(&mut drawn, TextAction::Done);
        lay_out_with(&mut drawn, &seed_fonts);

        let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
        fonts.expect_fonts();
        let document = package_roundtrip(drawn.engine.document());
        let mut s = launched(UiSession::from_project(Recorder::default(), document, crate::BeginSource::Clean, [800, 600], Platform::Gtk).unwrap());
        s.install_text_layout(&(Arc::new(Answering(Typesetter::new(fonts.clone()), answer)) as Arc<dyn TextLayout>));
        let (layer, item, ..) = saved_texts(&s).remove(0);
        s.edit_text(layer, item, None).unwrap();
        let steps = s.engine.undo_len();
        type_at_once(&mut s, "!");
        at_once(&mut s, TextAction::Done);
        assert!(!s.typing.open());

        let mut opened = reopened_with(&s, &fonts);
        for check in [&s, &opened] {
            assert_text(check, "Dear!", None);
            let (l, tid, ..) = saved_texts(check).remove(0);
            assert!(!check.engine.document().scene().vector_layer(l).unwrap().text_item(tid).unwrap().links.is_empty());
        }

        fonts.add(ADWAITA.into(), [8; 32]).unwrap();
        fonts.all_known();
        let letters_come = |session: &mut UiSession<Recorder>, words: &str| {
            session.know_fonts(&fonts.known());
            lay_out_with(session, &fonts);
            let (.., story, result) = saved_texts(session).remove(0);
            assert_eq!((&*story.text, unset_texts(session).len(), result.playback.ink.is_empty()), (words, 0, false));
            let drawn = &result.faces[0].descriptor;
            assert!(if font.catalog.is_some() { drawn.catalog == font.catalog } else { drawn.digest == Some([8; 32]) }, "{drawn:?}");
            assert_all_balloon_words_inside_outline(session);
        };
        letters_come(&mut opened, "Dear!");
        letters_come(&mut s, "Dear!");
        assert_eq!(s.engine.undo_len(), steps + 1);
        for (command, words) in [(CommandId::Undo, "Dear"), (CommandId::Redo, "Dear!")] {
            invoke(&mut s, command);
            letters_come(&mut s, words);
        }
        assert_eq!(s.engine.undo_len(), steps + 1);
    }
}

#[test]
fn balloon_words_are_readable_when_all_fonts_fail_and_edit_brings_chosen_font_later() {
    let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE).with_last_resort(ADWAITA));
    let mut s = typing_session_with(&fonts);
    invoke(&mut s, CommandId::Balloon);
    drag_canvas_at_once(&mut s, 10, [120.0, 120.0], [360.0, 260.0]);
    at_once(&mut s, TextAction::Font { pick: FontPick::plain(LATE), group: None });
    type_at_once(&mut s, "Dear Ada");
    at_once(&mut s, TextAction::Done);
    while let Some(job) = s.take_text_layout() {
        s.finish_text_layout(job.run()).unwrap();
        let failed: Vec<_> = std::iter::from_fn(|| fonts.next_file().map(|file| fonts.arrived(file, None))).collect();
        if !failed.is_empty() { s.fonts_arrived(); }
    }
    for check in [&s, &reopened_with(&s, &fonts)] {
        let (.., result) = saved_texts(check).remove(0);
        assert_eq!((result.mode(), result.clusters.len(), result.playback.instances.len()), (ResultMode::Native, 8, 7));
        assert!(result.playback.instances.iter().all(|letter| letter.glyph.is_some_and(|glyph| glyph.gid != 0)), "no box");
        assert!(result.faces.iter().all(|face| *face.descriptor.families == ["Adwaita Sans".into()]));
        assert_all_balloon_words_inside_outline(check);
    }
    fonts.try_again();
    let (layer, item, ..) = saved_texts(&s).remove(0);
    s.edit_text(layer, item, None).unwrap();
    type_at_once(&mut s, "!");
    lay_out_with(&mut s, &fonts);
    assert_text(&s, "Dear Ada!", Some(LATE));
    assert_all_balloon_words_inside_outline(&s);
}

fn find_menu_label<'a>(sections: &'a [Vec<ContextMenuItem>], label: &str) -> Option<&'a ContextMenuItem> {
    for item in sections.iter().flatten() {
        if item.label == label {
            return Some(item);
        }
        if let Some(found) = find_menu_label(&item.sections, label) {
            return Some(found);
        }
    }
    None
}

#[test]
fn remove_tail_takes_last_touched_or_last_added_dims_without_tail_and_undoes_in_one_step() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 10, [140.0, 140.0], [340.0, 240.0]);
    write(&mut s, "Hey");
    text(&mut s, TextAction::Done);

    let t1 = balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails[0].key;
    s.dispatch(UiAction::Balloon { action: BalloonAction::AddTail }).unwrap();
    let t2 = balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails[1].key;
    s.dispatch(UiAction::Balloon { action: BalloonAction::AddTail }).unwrap();
    let t3 = balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails[2].key;
    assert_ne!(t3, t2);

    let remove_action = UiAction::Balloon { action: BalloonAction::RemoveTail };
    let bar = s.state.canvas_bar.as_ref().unwrap();
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    let more_item = find_menu_label(&more.sections, "Remove Tail").unwrap();
    assert!(more_item.enabled);
    assert_eq!(
        more_item.action.as_ref().map(|a| match a.unscoped() {
            UiAction::Control { input: ControlInput::Activate { action, .. } } => action.as_ref(),
            other => other,
        }),
        Some(&remove_action),
    );
    let edit_menu = s.application_menu(ApplicationMenu::Edit);
    let app_item = find_menu_label(&edit_menu.sections, "Remove Tail").unwrap();
    assert!(app_item.enabled);
    assert_eq!(app_item.action.as_ref(), Some(&remove_action));

    let steps = s.engine.undo_len();
    s.dispatch(more_item.action.clone().unwrap()).unwrap();
    assert_eq!(s.engine.undo_len(), steps + 1);
    let keys: Vec<u64> = balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails.iter().map(|t| t.key).collect();
    assert_eq!(keys, vec![t1, t2]);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails.len(), 3);
    invoke(&mut s, CommandId::Redo);
    assert_eq!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails.len(), 2);

    let (_, _, path, to_canvas) = s.selected_single_balloon().unwrap();
    let tip1 = super::text_balloon::balloon_handles(&path, 1, to_canvas)
        .into_iter()
        .find(|h| matches!(h.kind, super::text_balloon::BalloonHandleKind::TailTip { tail_key } if tail_key == t1))
        .unwrap()
        .canvas_point;
    drag_canvas(&mut s, 80, tip1, [tip1[0] - 12.0, tip1[1] + 10.0]);

    let steps = s.engine.undo_len();
    s.dispatch(remove_action.clone()).unwrap();
    assert_eq!(s.engine.undo_len(), steps + 1);
    let keys: Vec<u64> = balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails.iter().map(|t| t.key).collect();
    assert_eq!(keys, vec![t2]);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails.len(), 2);
    invoke(&mut s, CommandId::Redo);

    s.dispatch(remove_action.clone()).unwrap();
    assert!(balloon_paths(&s)[0].2.balloon.as_ref().unwrap().tails.is_empty());

    let bar = s.state.canvas_bar.as_ref().unwrap();
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    assert!(!find_menu_label(&more.sections, "Remove Tail").unwrap().enabled);
    assert!(!find_menu_label(&s.application_menu(ApplicationMenu::Edit).sections, "Remove Tail").unwrap().enabled);
    let steps = s.engine.undo_len();
    s.dispatch(remove_action.clone()).unwrap();
    assert_eq!(s.engine.undo_len(), steps);

    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 160, [460.0, 150.0], [640.0, 240.0]);
    write(&mut s, "Linked");
    text(&mut s, TextAction::Done);
    s.dispatch(UiAction::Balloon { action: BalloonAction::LinkBalloons }).unwrap();
    let click_first = surface_at(&s, [240.0, 190.0]);
    press(&mut s, 220, &[click_first, click_first]);
    lay_out(&mut s);
    s.dispatch(remove_action.clone()).unwrap();
    let joined = balloon_paths(&s);
    let tails = &joined[0].2.balloon.as_ref().unwrap().tails;
    assert_eq!(tails.len(), 1);
    assert!(matches!(tails[0].kind, BalloonTailKind::Link { .. }));
    assert!(!find_menu_label(&s.application_menu(ApplicationMenu::Edit).sections, "Remove Tail").unwrap().enabled);
}

#[test]
fn make_balloon_turns_closed_path_and_linked_text_into_balloon_in_one_undo_step() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::NewVectorLayer);
    let layer = s.engine.document().working.occurrence.unwrap();
    let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
    let closed_id = add_path_on_layer(&mut s, layer, circle([300.0 - ox, 240.0 - oy], 90.0));
    let open_sub = layer_core::authored::vector::Subpath::new(
        &[
            layer_core::authored::vector::Anchor::corner([60.0 - ox, 60.0 - oy]),
            layer_core::authored::vector::Anchor::corner([140.0 - ox, 60.0 - oy]),
        ],
        false,
    );
    let open_id = add_path_on_layer(&mut s, layer, open_sub);
    let make_action = UiAction::Balloon { action: BalloonAction::MakeBalloon };

    invoke(&mut s, CommandId::Move);
    s.select_vector_items(layer, std::collections::BTreeSet::from([open_id])).unwrap();
    s.update_canvas_bar(None);
    let bar = s.state.canvas_bar.as_ref().unwrap();
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    assert!(find_menu_label(&more.sections, "Make Balloon").is_none());
    assert!(!find_menu_label(&s.application_menu(ApplicationMenu::Edit).sections, "Make Balloon").unwrap().enabled);

    invoke(&mut s, CommandId::Text);
    let inside = surface_at(&s, [300.0, 240.0]);
    press(&mut s, 20, &[inside, inside]);
    lay_out(&mut s);
    write(&mut s, "Custom shape");
    text(&mut s, TextAction::Done);

    s.update_canvas_bar(None);
    assert_eq!(s.selected_plain_closed_path(), Some((layer, closed_id)));
    let text_bar = s.state.canvas_bar.as_ref().unwrap();
    let text_more = s.canvas_bar_menu(text_bar.context, text_bar.items.len()).unwrap();
    let text_make = find_menu_label(&text_more.sections, "Make Balloon").unwrap();
    assert!(text_make.enabled);
    assert!(find_menu_label(&s.application_menu(ApplicationMenu::Edit).sections, "Make Balloon").unwrap().enabled);
    let text_steps = s.engine.undo_len();
    s.dispatch(text_make.action.clone().unwrap()).unwrap();
    assert_eq!(s.engine.undo_len(), text_steps + 1);
    let obj_from_text = s.engine.document().scene().vector_layer(layer).unwrap();
    assert!(obj_from_text.path_item(closed_id).unwrap().balloon.is_some());
    assert!(super::text_balloon::linked_text_for_body(obj_from_text, closed_id, 1).is_some());
    assert!(!find_menu_label(&s.application_menu(ApplicationMenu::Edit).sections, "Make Balloon").unwrap().enabled);
    invoke(&mut s, CommandId::Undo);

    invoke(&mut s, CommandId::Move);
    s.select_vector_items(layer, std::collections::BTreeSet::from([closed_id])).unwrap();
    s.update_canvas_bar(None);
    let bar = s.state.canvas_bar.as_ref().unwrap();
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    let more_item = find_menu_label(&more.sections, "Make Balloon").unwrap();
    assert!(more_item.enabled);
    assert_eq!(
        more_item.action.as_ref().map(|a| match a.unscoped() {
            UiAction::Control { input: ControlInput::Activate { action, .. } } => action.as_ref(),
            other => other,
        }),
        Some(&make_action),
    );
    assert!(find_menu_label(&s.application_menu(ApplicationMenu::Edit).sections, "Make Balloon").unwrap().enabled);

    let steps = s.engine.undo_len();
    s.dispatch(more_item.action.clone().unwrap()).unwrap();
    assert_eq!(s.engine.undo_len(), steps + 1);
    let (_, pid, path, _) = s.selected_single_balloon().unwrap();
    assert_eq!(pid, closed_id);
    let recipe = path.balloon.as_ref().unwrap();
    assert!(matches!(recipe.body(1).unwrap().kind, layer_core::authored::text::BalloonBodyKind::Drawn { .. }));
    assert_eq!(recipe.tails.len(), 1);
    let bar_after = s.state.canvas_bar.as_ref().unwrap();
    assert!(bar_after.items.iter().any(|i| i.label.as_ref() == "Add Tail"));
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    assert!(super::text_balloon::linked_text_for_body(obj, closed_id, 1).is_some());
    assert!(!find_menu_label(&s.application_menu(ApplicationMenu::Edit).sections, "Make Balloon").unwrap().enabled);

    invoke(&mut s, CommandId::Undo);
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    assert!(obj.path_item(closed_id).unwrap().balloon.is_none());
    assert!(super::text_balloon::linked_text_for_body(obj, closed_id, 0).is_some());
}

#[test]
fn flow_around_exclusion_never_claims_target_shape_as_region_story() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::NewVectorLayer);
    let layer = s.engine.document().working.occurrence.unwrap();
    let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
    let rect_sub = |x: f64, y: f64, w: f64, h: f64| {
        layer_core::authored::vector::Subpath::new(
            &[
                layer_core::authored::vector::Anchor::corner([x - ox, y - oy]),
                layer_core::authored::vector::Anchor::corner([x + w - ox, y - oy]),
                layer_core::authored::vector::Anchor::corner([x + w - ox, y + h - oy]),
                layer_core::authored::vector::Anchor::corner([x - ox, y + h - oy]),
            ],
            true,
        )
    };
    let a = add_path_on_layer(&mut s, layer, rect_sub(40.0, 40.0, 120.0, 90.0));
    let b = add_path_on_layer(&mut s, layer, rect_sub(240.0, 40.0, 120.0, 90.0));

    invoke(&mut s, CommandId::Move);
    s.select_vector_items(layer, std::collections::BTreeSet::from([a])).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::MakeBalloon }).unwrap();

    invoke(&mut s, CommandId::Text);
    let in_a = surface_at(&s, [100.0, 85.0]);
    press(&mut s, 30, &[in_a, in_a]);
    lay_out(&mut s);
    write(&mut s, "LEFT");
    text(&mut s, TextAction::Done);
    lay_out(&mut s);

    invoke(&mut s, CommandId::Move);
    s.select_vector_items(layer, std::collections::BTreeSet::from([a])).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::FlowAround }).unwrap();
    let in_b = surface_at(&s, [300.0, 85.0]);
    press(&mut s, 31, &[in_b, in_b]);
    lay_out(&mut s);

    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    assert!(
        super::text_balloon::linked_texts_for_balloon(obj, b).is_empty(),
        "exclusion-only link must not claim B as a region story"
    );

    invoke(&mut s, CommandId::Text);
    press(&mut s, 32, &[in_b, in_b]);
    lay_out(&mut s);
    write(&mut s, "RIGHT");
    text(&mut s, TextAction::Done);
    lay_out(&mut s);

    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let texts = saved_texts(&s);
    assert_eq!(texts.len(), 2, "B must get its own story instead of editing A's");
    let a_tid = super::text_balloon::linked_text_for_body(obj, a, 1).unwrap();
    let b_tid = super::text_balloon::linked_text_for_body(obj, b, 0).unwrap();
    assert_ne!(a_tid, b_tid);
    let story_of = |tid| match obj.text_item(tid).unwrap().state() {
        TextState::Editable { story, .. } => story.text.clone(),
        _ => panic!("expected editable text"),
    };
    assert_eq!(story_of(a_tid).as_ref(), "LEFT");
    assert_eq!(story_of(b_tid).as_ref(), "RIGHT");
}

#[test]
fn linking_to_multi_body_balloon_links_the_body_under_the_picked_point() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::NewVectorLayer);
    let layer = s.engine.document().working.occurrence.unwrap();
    let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
    let rect_sub = |x: f64, y: f64, w: f64, h: f64| {
        layer_core::authored::vector::Subpath::new(
            &[
                layer_core::authored::vector::Anchor::corner([x - ox, y - oy]),
                layer_core::authored::vector::Anchor::corner([x + w - ox, y - oy]),
                layer_core::authored::vector::Anchor::corner([x + w - ox, y + h - oy]),
                layer_core::authored::vector::Anchor::corner([x - ox, y + h - oy]),
            ],
            true,
        )
    };
    let a = add_path_on_layer(&mut s, layer, rect_sub(40.0, 40.0, 90.0, 70.0));
    let b = add_path_on_layer(&mut s, layer, rect_sub(240.0, 40.0, 90.0, 70.0));
    let c = add_path_on_layer(&mut s, layer, rect_sub(240.0, 160.0, 90.0, 70.0));

    invoke(&mut s, CommandId::Move);
    for id in [a, b, c] {
        s.select_vector_items(layer, std::collections::BTreeSet::from([id])).unwrap();
        s.dispatch(UiAction::Balloon { action: BalloonAction::MakeBalloon }).unwrap();
        s.dispatch(UiAction::Balloon { action: BalloonAction::RemoveTail }).unwrap();
    }

    s.select_vector_items(layer, std::collections::BTreeSet::from([a])).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::LinkBalloons }).unwrap();
    let mid_b = surface_at(&s, [285.0, 75.0]);
    press(&mut s, 40, &[mid_b, mid_b]);

    s.select_vector_items(layer, std::collections::BTreeSet::from([c])).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::LinkBalloons }).unwrap();
    press(&mut s, 41, &[mid_b, mid_b]);

    let (_, _, path, _) = s.selected_single_balloon().unwrap();
    let recipe = path.balloon.as_ref().unwrap();
    assert_eq!(recipe.bodies.len(), 3);
    let body_at = |cx: f64, cy: f64| {
        recipe
            .bodies
            .iter()
            .find(|body| {
                let f = body.frame;
                ((f[0] + f[2] * 0.5) - (cx - ox)).abs() < 2.0 && ((f[1] + f[3] * 0.5) - (cy - oy)).abs() < 2.0
            })
            .unwrap()
            .key
    };
    let c_key = body_at(285.0, 195.0);
    let b_key = body_at(285.0, 75.0);
    let a_key = body_at(85.0, 75.0);
    let c_link = recipe
        .tails
        .iter()
        .find(|t| t.body_key == c_key)
        .expect("link tail from C");
    assert_eq!(
        match c_link.kind { BalloonTailKind::Link { other_body, .. } => other_body, _ => 0 },
        b_key,
        "link from C must connect to picked body B ({b_key}), not first body A ({a_key})"
    );
}

#[test]
fn resizing_drawn_balloon_scales_outline_with_frame_for_all_handles_rotated_and_saved() {
    let assert_outline_matches_frame = |path: &layer_core::authored::vector::PathItem, tag: &str| {
        let body = path.balloon.as_ref().unwrap().body(1).unwrap();
        let unrot = layer_core::authored::text::BalloonBody { rotation: 0.0, ..body.clone() };
        let (geo, _) = unrot.outline().unwrap();
        let h = geo.hull();
        let f = body.frame;
        assert!(
            (h[0] - f[0]).abs() < 1.0
                && (h[1] - f[1]).abs() < 1.0
                && ((h[2] - h[0]) - f[2]).abs() < 1.0
                && ((h[3] - h[1]) - f[3]).abs() < 1.0,
            "{tag}: outline hull {h:?} must match body frame {f:?}"
        );
        let (rot_geo, _) = body.outline().unwrap();
        assert_eq!(path.geometry.hull().map(|v| v.round()), rot_geo.hull().map(|v| v.round()), "{tag}: V1 hull matches rotated outline");
    };

    for (tag, with_words, rot) in [
        ("empty-straight", false, 0.0),
        ("words-straight", true, 0.0),
        ("empty-rotated", false, 0.35),
        ("words-rotated", true, 0.35),
    ] {
        let mut s = typing_session();
        invoke(&mut s, CommandId::NewVectorLayer);
        let layer = s.engine.document().working.occurrence.unwrap();
        let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
        let rect_sub = layer_core::authored::vector::Subpath::new(
            &[
                layer_core::authored::vector::Anchor::corner([140.0 - ox, 120.0 - oy]),
                layer_core::authored::vector::Anchor::corner([260.0 - ox, 120.0 - oy]),
                layer_core::authored::vector::Anchor::corner([260.0 - ox, 200.0 - oy]),
                layer_core::authored::vector::Anchor::corner([140.0 - ox, 200.0 - oy]),
            ],
            true,
        );
        let pid = add_path_on_layer(&mut s, layer, rect_sub);
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(layer, std::collections::BTreeSet::from([pid])).unwrap();
        s.dispatch(UiAction::Balloon { action: BalloonAction::MakeBalloon }).unwrap();
        s.dispatch(UiAction::Balloon { action: BalloonAction::RemoveTail }).unwrap();
        if rot != 0.0 {
            let obj = s.engine.document().scene().vector_layer(layer).unwrap().clone();
            let recipe = obj.path_item(pid).unwrap().balloon.as_ref().unwrap().edit_body(1, |b| b.rotation = rot).unwrap();
            let updated = obj.edit_balloon(pid, recipe, &[]).unwrap();
            let edit = s.engine.document().vector_object_edit(layer, updated).unwrap();
            s.layer_edit(edit).unwrap();
        }
        if with_words {
            invoke(&mut s, CommandId::Text);
            let inside = surface_at(&s, [200.0, 160.0]);
            press(&mut s, 50, &[inside, inside]);
            lay_out(&mut s);
            write(&mut s, "Hi");
            text(&mut s, TextAction::Done);
            lay_out(&mut s);
            invoke(&mut s, CommandId::Move);
            s.select_vector_items(layer, std::collections::BTreeSet::from([pid])).unwrap();
        }

        for (step, (corner, delta)) in [([1i8, 0i8], [45.0, 0.0]), ([-1, 1], [-25.0, 30.0])].into_iter().enumerate() {
            let (_, _, path, to_canvas) = s.selected_single_balloon().unwrap();
            let handles = super::text_balloon::balloon_handles(&path, 1, to_canvas);
            let h = handles
                .iter()
                .find(|h| matches!(h.kind, super::text_balloon::BalloonHandleKind::Body { body_key: 1, corner: c } if c == corner))
                .expect("body handle");
            let from = surface_at(&s, h.canvas_point);
            let to = surface_at(&s, [h.canvas_point[0] + delta[0], h.canvas_point[1] + delta[1]]);
            press(&mut s, 60 + step as u64, &[from, to]);
            lay_out(&mut s);
            let (_, _, resized, _) = s.selected_single_balloon().unwrap();
            assert_outline_matches_frame(&resized, &format!("{tag}/handle-{step}"));
        }

        let reopened_s = reopened(&s);
        let (_, _, reopened_path) = balloon_paths(&reopened_s).into_iter().next().unwrap();
        assert_outline_matches_frame(&reopened_path, &format!("{tag}/reopened"));
    }
}

#[test]
fn marquee_and_select_all_with_balloon_texts_keep_balloon_bar_and_link_commands() {
    let mut s = typing_session();
    invoke(&mut s, CommandId::Balloon);
    let p1 = surface_at(&s, [180.0, 180.0]);
    press(&mut s, 70, &[p1, p1]);
    lay_out(&mut s);
    write(&mut s, "First");
    text(&mut s, TextAction::Done);
    lay_out(&mut s);

    invoke(&mut s, CommandId::Balloon);
    let p2 = surface_at(&s, [440.0, 180.0]);
    press(&mut s, 71, &[p2, p2]);
    lay_out(&mut s);
    write(&mut s, "Second");
    text(&mut s, TextAction::Done);
    lay_out(&mut s);

    let layer = balloon_paths(&s)[0].0;
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let balloons: Vec<ItemId> = obj.paths().filter(|(_, p)| p.balloon.is_some()).map(|(_, p)| p.id).collect();
    assert_eq!(balloons.len(), 2);
    let (b1, b2) = (balloons[0], balloons[1]);
    let t1 = super::text_balloon::linked_text_for_body(obj, b1, 1).unwrap();
    let t2 = super::text_balloon::linked_text_for_body(obj, b2, 1).unwrap();

    invoke(&mut s, CommandId::Move);
    s.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: occurrence_token(layer), extend: false, toggle: false } }).unwrap();
    s.select_vector_items(layer, std::collections::BTreeSet::from([b1, t1])).unwrap();
    s.update_canvas_bar(None);
    assert_eq!(s.selected_single_balloon().map(|(_, id, ..)| id), Some(b1));
    let bar = s.state.canvas_bar.as_ref().unwrap();
    for label in ["Edit Text", "Add Tail"] {
        assert!(bar.items.iter().any(|i| i.label.as_ref() == label), "marquee on one bubble must show {label}");
    }
    assert!(s.selected_balloon_bar_values().is_some(), "marquee on one bubble must expose Fit and Margin");

    s.select_vector_items(layer, std::collections::BTreeSet::from([b1, t1, b2, t2])).unwrap();
    s.update_canvas_bar(None);
    assert!(s.selected_two_balloons().is_some(), "marquee around two bubbles must offer Link Balloons");
    let bar = s.state.canvas_bar.as_ref().unwrap();
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    assert!(find_menu_label(&more.sections, "Link Balloons").is_some_and(|i| i.enabled));

    invoke(&mut s, CommandId::SelectAll);
    s.update_canvas_bar(None);
    assert!(s.selected_two_balloons().is_some(), "Select All with two bubbles must offer Link Balloons");

    invoke(&mut s, CommandId::Text);
    let p_free = surface_at(&s, [300.0, 360.0]);
    press(&mut s, 72, &[p_free, p_free]);
    lay_out(&mut s);
    write(&mut s, "Free");
    text(&mut s, TextAction::Done);
    lay_out(&mut s);
    let free_layer = s.engine.document().working.occurrence.unwrap();
    let (free_story, free_frame, free_res, free_place) = {
        let fobj = s.engine.document().scene().vector_layer(free_layer).unwrap();
        let ft = fobj.records().find_map(|(_, r)| r.text()).unwrap();
        let TextState::Editable { story, frame, result } = ft.state() else { panic!("editable free text") };
        (story.clone(), frame.clone(), result.clone().unwrap(), ft.placement)
    };
    let (with_free, free_id) = s.engine.document().scene().vector_layer(layer).unwrap()
        .with_text(&free_story, &free_frame, &free_res, &[], free_place)
        .unwrap();
    let edit = s.engine.document().vector_object_edit(layer, with_free).unwrap();
    s.layer_edit(edit).unwrap();

    invoke(&mut s, CommandId::Move);
    s.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: occurrence_token(layer), extend: false, toggle: false } }).unwrap();
    invoke(&mut s, CommandId::SelectAll);
    s.update_canvas_bar(None);
    assert!(s.selected_two_balloons().is_some(), "Select All with two bubbles and free text must offer Link Balloons");
    let bar = s.state.canvas_bar.as_ref().unwrap();
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    let link_item = find_menu_label(&more.sections, "Link Balloons").expect("Link Balloons in More menu");
    assert!(link_item.enabled);
    s.dispatch(link_item.action.clone().unwrap()).unwrap();
    lay_out(&mut s);

    let obj_after = s.engine.document().scene().vector_layer(layer).unwrap();
    assert_eq!(obj_after.paths().filter(|(_, p)| p.balloon.is_some()).count(), 1);
    let free_after = obj_after.text_item(free_id).expect("free text must remain untouched");
    let TextState::Editable { story, .. } = free_after.state() else { panic!("editable free text") };
    assert_eq!(story.text.as_ref(), "Free");
}

#[test]
fn a_drawing_with_finished_words_reopens_with_its_undo_steps() {
    let mut drawings: Vec<(String, UiSession<Recorder>)> = Vec::new();
    for shape in BalloonShape::ALL {
        let mut s = typing_session();
        invoke(&mut s, CommandId::Balloon);
        s.dispatch(UiAction::Balloon { action: BalloonAction::SetShape { shape } }).unwrap();
        drag_canvas(&mut s, 10, [180., 140.], [360., 240.]);
        drawings.push((format!("{shape:?}"), s));
    }
    let mut plain = typing_session();
    invoke(&mut plain, CommandId::Text);
    click_text(&mut plain, 10, TEXT_AT);
    let mut boxed = typing_session();
    invoke(&mut boxed, CommandId::Text);
    drag_canvas(&mut boxed, 10, [180., 140.], [360., 240.]);
    let (mut path, _) = line_session();
    invoke(&mut path, CommandId::Text);
    click_text(&mut path, 10, [250., 402.]);
    drawings.extend([("text".into(), plain), ("box".into(), boxed), ("path".into(), path), ("shape".into(), words_in_a_triangle())]);
    let records = |document: &Document| {
        let scene = document.scene();
        scene.order().iter().filter_map(|&layer| scene.vector_layer(layer)).flat_map(|object| object.records().map(|(_, record)| record.clone()).collect::<Vec<_>>()).collect::<Vec<_>>()
    };
    for (name, mut s) in drawings {
        write(&mut s, "Sea");
        write(&mut s, " house");
        text(&mut s, TextAction::Done);
        let reopen = |s: &UiSession<Recorder>| crate::session_recovery::tests::checkpoint(s).load().editor;
        let mut reopened = reopen(&s);
        assert!(s.engine.undo_len() > 0 && s.engine.redo_len() == 0, "{name}: nothing is left to redo");
        while s.engine.undo().unwrap() {
            assert!(reopened.undo().unwrap() && records(reopened.document()) == records(s.engine.document()), "{name}");
        }
        let mut reopened = reopen(&s);
        while s.engine.redo().unwrap() {
            assert!(reopened.redo().unwrap() && records(reopened.document()) == records(s.engine.document()), "{name}");
        }
        assert_eq!((reopened.undo_len(), reopened.redo_len()), (s.engine.undo_len(), 0), "{name}");
    }
}

fn steady_balloon(shape: BalloonShape, keep_fit: bool) -> (UiSession<Recorder>, OccurrenceHandle, ItemId, ItemId) {
    let mut s = typing_session_sized(900, 600);
    invoke(&mut s, CommandId::Balloon);
    s.dispatch(UiAction::Balloon { action: BalloonAction::SetShape { shape } }).unwrap();
    drag_canvas(&mut s, 10, [180.0, 140.0], [460.0, 280.0]);
    write(&mut s, "Hello there my friend");
    text(&mut s, TextAction::Done);
    let (layer, pid, _) = balloon_paths(&s).remove(0);
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let tid = super::text_balloon::linked_text_for_body(obj, pid, 1).unwrap();
    if keep_fit {
        s.dispatch(UiAction::Balloon { action: BalloonAction::SetFit { mode: BalloonFitChoice::Keep } }).unwrap();
        lay_out(&mut s);
    }
    (s, layer, pid, tid)
}

fn balloon_result_matches_live_outline(s: &UiSession<Recorder>, layer: OccurrenceHandle, pid: ItemId, tid: ItemId, tag: &str) {
    let obj = s.engine.document().scene().vector_layer(layer).unwrap();
    let text = obj.text_item(tid).unwrap();
    let TextState::Editable { story, frame, result: Some(shown_res) } = text.state() else { panic!("{tag}: missing editable balloon text") };
    let area = super::text_balloon::area_sources_for(obj, tid, frame, text.placement, &text.links, None);
    let layout = s.text_layout_ref().unwrap();
    let layer_text::Outcome::Ready(expected) = super::text_balloon::compose_with_area(&**layout, story, &mut frame.clone(), area.as_ref(), text.placement, 0, false) else {
        panic!("{tag}: expected layout ready");
    };
    assert_eq!(shown_res.clusters.len(), expected.result.clusters.len(), "{tag}: cluster count mismatch");
    for (i, (a, b)) in shown_res.clusters.iter().zip(&expected.result.clusters).enumerate() {
        let dx = (a.origin[0] - b.origin[0]).abs();
        let dy = (a.origin[1] - b.origin[1]).abs();
        assert!(dx < 0.25 && dy < 0.25, "{tag}: cluster {i} belongs to another outline: shown={:?} expected={:?}", a.origin, b.origin);
    }
    if s.selected_single_balloon().is_some_and(|(l, p, ..)| l == layer && p == pid) {
        let path = obj.path_item(pid).unwrap();
        let recipe = path.balloon.as_deref().unwrap();
        let body = recipe.body(1).unwrap();
        let scene = s.engine.document().scene();
        let to_canvas = super::transform_frame::translation(scene.occurrence_offset64(layer))
            .compose(obj.outer_placement(pid).unwrap());
        let to_logical = s.document_to_logical();
        let [x, y, w, h] = [
            body.pin[0] + (body.frame[0] - body.pin[0]) * body.scale,
            body.pin[1] + (body.frame[1] - body.pin[1]) * body.scale,
            body.frame[2] * body.scale,
            body.frame[3] * body.scale,
        ];
        let expected_corners: Vec<[f32; 2]> = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
            .into_iter()
            .map(|q| {
                let [cx, cy] = to_canvas.map(q);
                to_logical(Point { x: cx as f32, y: cy as f32 })
            })
            .collect();
        let mut segs = Vec::new();
        s.append_balloon_overlay(&mut segs);
        let frame_segs: Vec<_> = segs.iter().filter(|seg| seg.marker == 0.0).collect();
        assert_eq!(frame_segs.len(), 4, "{tag}: overlay frame has 4 edges");
        for (i, seg) in frame_segs.iter().enumerate() {
            let exp_from = expected_corners[i];
            let exp_to = expected_corners[(i + 1) % 4];
            assert!(
                (seg.from[0] - exp_from[0]).abs() < 0.5
                    && (seg.from[1] - exp_from[1]).abs() < 0.5
                    && (seg.to[0] - exp_to[0]).abs() < 0.5
                    && (seg.to[1] - exp_to[1]).abs() < 0.5,
                "{tag}: overlay edge {i} disagrees with live outline"
            );
        }
    }
}

fn send_balloon_pen(s: &mut UiSession<Recorder>, tick: u64, phase: PenPhase, doc: [f64; 2], pressure: f32) {
    let mut e = event(s, tick, phase, pressure);
    e.surface_position = surface_at(s, doc);
    s.pen(e);
    s.frame(tick * 10_000_000, tick * 10_000_000).unwrap();
}

#[test]
fn balloon_handle_and_reshape_drags_keep_words_and_outline_from_one_layout() {
    for (keep_fit, fit_tag) in [(true, "keep"), (false, "grow")] {
        for (handle_corner, drag_dx, drag_dy, handle_tag) in [([1, 0], -130.0, 0.0, "right"), ([1, 1], -110.0, 45.0, "corner")] {
            for delay in [0usize, 1, 3] {
                let (mut s, layer, pid, tid) = steady_balloon(BalloonShape::Oval, keep_fit);
                let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
                let steps0 = s.engine.undo_len();
                let (_, _, path, to_canvas) = s.selected_single_balloon().unwrap();
                let start = super::text_balloon::balloon_handles(&path, 1, to_canvas)
                    .into_iter()
                    .find(|h| h.kind == super::text_balloon::BalloonHandleKind::Body { body_key: 1, corner: handle_corner })
                    .unwrap()
                    .canvas_point;

                let mut inflight: std::collections::VecDeque<(usize, TextLayoutJob)> = std::collections::VecDeque::new();
                let total_moves = 8usize;
                send_balloon_pen(&mut s, 100, PenPhase::Down, start, 0.5);
                let body_width = |obj: &VectorObject| {
                    let b = obj.path_item(pid).unwrap().balloon.as_deref().unwrap().body(1).unwrap();
                    b.frame[2] * b.scale
                };
                let mut seen_first_update_during_drag = false;
                let mut last_width = body_width(&before);

                for step in 1..=total_moves {
                    let t = step as f64 / total_moves as f64;
                    let pt = [start[0] + drag_dx * t, start[1] + drag_dy * t];
                    send_balloon_pen(&mut s, 100 + step as u64, PenPhase::Move, pt, 0.5);
                    balloon_result_matches_live_outline(&s, layer, pid, tid, &format!("{fit_tag}/{handle_tag}/d{delay}/move{step}"));

                    if inflight.is_empty() && let Some(job) = s.take_text_layout() {
                        inflight.push_back((step + delay, job));
                    }
                    while inflight.front().is_some_and(|(due, _)| *due <= step) {
                        let (_, job) = inflight.pop_front().unwrap();
                        s.finish_text_layout(job.run()).unwrap();
                        balloon_result_matches_live_outline(&s, layer, pid, tid, &format!("{fit_tag}/{handle_tag}/d{delay}/reply{step}"));
                        let live_w = body_width(s.engine.document().scene().vector_layer(layer).unwrap());
                        if (live_w - last_width).abs() > 0.5 {
                            seen_first_update_during_drag = true;
                        }
                        assert!(live_w <= last_width + 0.5, "{fit_tag}/{handle_tag}/d{delay}: width jumped backwards {last_width} -> {live_w}");
                        last_width = live_w;
                        if let Some(job) = s.take_text_layout() {
                            inflight.push_back((step + delay.max(1), job));
                        }
                    }
                }
                assert!(seen_first_update_during_drag, "{fit_tag}/{handle_tag}/d{delay}: drag must update while pen is still moving");

                let end_pt = [start[0] + drag_dx, start[1] + drag_dy];
                send_balloon_pen(&mut s, 100 + total_moves as u64 + 1, PenPhase::Up, end_pt, 0.5);
                balloon_result_matches_live_outline(&s, layer, pid, tid, &format!("{fit_tag}/{handle_tag}/d{delay}/up"));
                while let Some((_, job)) = inflight.pop_front() {
                    s.finish_text_layout(job.run()).unwrap();
                    balloon_result_matches_live_outline(&s, layer, pid, tid, &format!("{fit_tag}/{handle_tag}/d{delay}/drain"));
                }
                lay_out(&mut s);
                balloon_result_matches_live_outline(&s, layer, pid, tid, &format!("{fit_tag}/{handle_tag}/d{delay}/final"));
                assert_eq!(s.engine.undo_len(), steps0 + 1, "{fit_tag}/{handle_tag}/d{delay}: one undo step");
                invoke(&mut s, CommandId::Undo);
                assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before);
            }
        }
    }

    for delay in [1usize, 3] {
        let (mut s, layer, pid, tid) = steady_balloon(BalloonShape::Oval, true);
        let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let steps0 = s.engine.undo_len();
        invoke(&mut s, CommandId::EditPoints);
        let curve = s.balloon_body_curve(layer).unwrap();
        let anchor_local = curve.path_item(pid).unwrap().geometry.subpaths()[0].anchor(0).point();
        let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
        let anchor = curve.transform().map(anchor_local);
        let start = [anchor[0] + ox, anchor[1] + oy];
        let mut inflight: std::collections::VecDeque<(usize, TextLayoutJob)> = std::collections::VecDeque::new();
        send_balloon_pen(&mut s, 300, PenPhase::Down, start, 0.5);
        for step in 1..=6usize {
            let pt = [start[0] - 12.0 * step as f64, start[1]];
            send_balloon_pen(&mut s, 300 + step as u64, PenPhase::Move, pt, 0.5);
            balloon_result_matches_live_outline(&s, layer, pid, tid, &format!("reshape/d{delay}/move{step}"));
            if inflight.is_empty() && let Some(job) = s.take_text_layout() {
                inflight.push_back((step + delay, job));
            }
            while inflight.front().is_some_and(|(due, _)| *due <= step) {
                let (_, job) = inflight.pop_front().unwrap();
                s.finish_text_layout(job.run()).unwrap();
                balloon_result_matches_live_outline(&s, layer, pid, tid, &format!("reshape/d{delay}/reply{step}"));
            }
        }
        send_balloon_pen(&mut s, 307, PenPhase::Up, [start[0] - 72.0, start[1]], 0.5);
        balloon_result_matches_live_outline(&s, layer, pid, tid, &format!("reshape/d{delay}/up"));
        while let Some((_, job)) = inflight.pop_front() {
            s.finish_text_layout(job.run()).unwrap();
            balloon_result_matches_live_outline(&s, layer, pid, tid, &format!("reshape/d{delay}/drain"));
        }
        lay_out(&mut s);
        assert_eq!(s.engine.undo_len(), steps0 + 1, "reshape/d{delay}: one undo step");
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before);
    }
}

#[test]
fn balloon_property_scrub_keeps_words_and_outline_from_one_layout() {
    for delay in [1usize, 3] {
        let (mut s, layer, pid, tid) = steady_balloon(BalloonShape::Rounded, true);
        let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let steps0 = s.engine.undo_len();
        let tok = occurrence_token(layer);
        let mut inflight: std::collections::VecDeque<(usize, TextLayoutJob)> = std::collections::VecDeque::new();
        for (i, radius) in [8.0f32, 18.0, 28.0, 38.0, 48.0, 56.0].into_iter().enumerate() {
            let phase = if i == 0 { ContactPhase::Down } else if i == 5 { ContactPhase::Up } else { ContactPhase::Move };
            let action = Box::new(EffectAction::Set { layer: tok, key: "balloon_corner_radius".into(), value: layer_core::EffectValue::Number(radius) });
            s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action } }).unwrap();
            balloon_result_matches_live_outline(&s, layer, pid, tid, &format!("prop/d{delay}/step{i}"));
            if inflight.is_empty() && let Some(job) = s.take_text_layout() {
                inflight.push_back((i + delay, job));
            }
            while inflight.front().is_some_and(|(due, _)| *due <= i) {
                let (_, job) = inflight.pop_front().unwrap();
                s.finish_text_layout(job.run()).unwrap();
                balloon_result_matches_live_outline(&s, layer, pid, tid, &format!("prop/d{delay}/reply{i}"));
            }
        }
        while let Some((_, job)) = inflight.pop_front() {
            s.finish_text_layout(job.run()).unwrap();
            balloon_result_matches_live_outline(&s, layer, pid, tid, &format!("prop/d{delay}/drain"));
        }
        lay_out(&mut s);
        assert_eq!(s.engine.undo_len(), steps0 + 1, "prop/d{delay}: one undo step");
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before);
    }
}

#[test]
fn balloon_resize_waits_for_pending_font_on_release_and_commits_old_words_if_layout_fails() {
    let (seeded, _, _, _) = steady_balloon(BalloonShape::Oval, true);

    let pending_fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
    let mut pending = reopened_with(&seeded, &pending_fonts);
    let (layer, pid, _) = balloon_paths(&pending).remove(0);
    let tid = super::text_balloon::linked_text_for_body(pending.engine.document().scene().vector_layer(layer).unwrap(), pid, 1).unwrap();
    pending.dispatch(UiAction::SelectLayer { id: occurrence_token(layer) }).unwrap();
    invoke(&mut pending, CommandId::Move);
    pending.select_vector_items(layer, std::collections::BTreeSet::from([pid])).unwrap();
    let before_obj = pending.engine.document().scene().vector_layer(layer).unwrap().clone();
    let before_res = saved_texts(&pending)[0].3.clone();
    let steps0 = pending.engine.undo_len();
    let (_, _, path, to_canvas) = pending.selected_single_balloon().unwrap();
    let start = super::text_balloon::balloon_handles(&path, 1, to_canvas)
        .into_iter()
        .find(|h| h.kind == super::text_balloon::BalloonHandleKind::Body { body_key: 1, corner: [1, 0] })
        .unwrap()
        .canvas_point;
    let old_w = path.balloon.as_deref().unwrap().body(1).unwrap().frame[2];

    let mut saw_font_wait = false;
    for (clock, (phase, pt)) in (500u64..).zip([
        (PenPhase::Down, start),
        (PenPhase::Move, [start[0] - 50.0, start[1]]),
        (PenPhase::Move, [start[0] - 110.0, start[1]]),
        (PenPhase::Up, [start[0] - 110.0, start[1]]),
    ]) {
        send_balloon_pen(&mut pending, clock, phase, pt, 0.5);
        while let Some(job) = pending.take_text_layout() {
            let reply = job.run();
            saw_font_wait |= reply.waits_for_fonts();
            pending.finish_text_layout(reply).unwrap();
        }
    }
    assert!(saw_font_wait, "pending font reply signals wait");
    let preview_w = pending.engine.document().scene().vector_layer(layer).unwrap()
        .path_item(pid).unwrap().balloon.as_deref().unwrap().body(1).unwrap().frame[2];
    assert!(preview_w < old_w - 90.0, "outline followed handle while font was pending: {old_w} -> {preview_w}");
    assert_eq!(saved_texts(&pending)[0].3, before_res, "old words stay while font is pending");
    assert_eq!(pending.engine.undo_len(), steps0, "commit stays pending until font arrives");
    assert!(pending.text_edits.has_pending_commit(), "pending commit waits for font");
    assert!(pending.take_text_layout().is_none(), "does not spin before font arrives");

    fetch_all(&pending_fonts);
    pending.fonts_arrived();
    lay_out_with(&mut pending, &pending_fonts);
    assert_eq!(pending.engine.undo_len(), steps0 + 1, "arriving font commits outline and words in one step");
    assert!(!pending.text_edits.has_pending(), "pending edit clears after commit");
    assert_ne!(saved_texts(&pending)[0].3, before_res, "words are freshly laid out for the resized balloon");
    balloon_result_matches_live_outline(&pending, layer, pid, tid, "pending-font/committed");
    invoke(&mut pending, CommandId::Undo);
    assert_eq!(pending.engine.document().scene().vector_layer(layer).unwrap(), &before_obj);

    let document = package_roundtrip(seeded.engine.document());
    let mut failing = launched(UiSession::from_project(Recorder::default(), document, crate::BeginSource::Clean, [800, 600], Platform::Gtk).unwrap());
    let failing_layout = Answering(Typesetter::new(FONTS.clone()), |_| Some(layer_text::Outcome::Failed(layer_text::ComposeError::InvalidStory("unavailable"))));
    failing.install_text_layout(&(Arc::new(failing_layout) as Arc<dyn TextLayout>));
    let (f_layer, f_pid, _) = balloon_paths(&failing).remove(0);
    failing.dispatch(UiAction::SelectLayer { id: occurrence_token(f_layer) }).unwrap();
    invoke(&mut failing, CommandId::Move);
    failing.select_vector_items(f_layer, std::collections::BTreeSet::from([f_pid])).unwrap();
    let f_before_res = saved_texts(&failing)[0].3.clone();
    let f_steps = failing.engine.undo_len();
    let (_, _, f_path, f_to_canvas) = failing.selected_single_balloon().unwrap();
    let f_start = super::text_balloon::balloon_handles(&f_path, 1, f_to_canvas)
        .into_iter()
        .find(|h| h.kind == super::text_balloon::BalloonHandleKind::Body { body_key: 1, corner: [1, 0] })
        .unwrap()
        .canvas_point;
    let f_old_w = f_path.balloon.as_deref().unwrap().body(1).unwrap().frame[2];
    for (clock, (phase, pt)) in (600u64..).zip([
        (PenPhase::Down, f_start),
        (PenPhase::Move, [f_start[0] - 50.0, f_start[1]]),
        (PenPhase::Move, [f_start[0] - 90.0, f_start[1]]),
        (PenPhase::Up, [f_start[0] - 90.0, f_start[1]]),
    ]) {
        send_balloon_pen(&mut failing, clock, phase, pt, 0.5);
        while let Some(job) = failing.take_text_layout() {
            let reply = job.run();
            assert!(!reply.waits_for_fonts(), "failed layout does not wait for fonts");
            failing.finish_text_layout(reply).unwrap();
        }
    }
    let f_new_w = failing.engine.document().scene().vector_layer(f_layer).unwrap()
        .path_item(f_pid).unwrap().balloon.as_deref().unwrap().body(1).unwrap().frame[2];
    assert_eq!(failing.engine.undo_len(), f_steps + 1, "unlayoutable words commit resized outline in one step");
    assert_eq!(saved_texts(&failing)[0].3, f_before_res, "unlayoutable words keep old result");
    assert!(f_new_w < f_old_w - 70.0, "outline followed handle when layout failed: {f_old_w} -> {f_new_w}");
}

#[test]
fn balloon_drag_back_to_start_adds_no_step_and_never_flickers_undo() {
    let (seeded, _, _, _) = steady_balloon(BalloonShape::Oval, true);
    let mut back = reopened(&seeded);
    let (b_layer, b_pid, _) = balloon_paths(&back).remove(0);
    back.dispatch(UiAction::SelectLayer { id: occurrence_token(b_layer) }).unwrap();
    invoke(&mut back, CommandId::Move);
    back.select_vector_items(b_layer, std::collections::BTreeSet::from([b_pid])).unwrap();
    let (_, _, b_path, b_to_canvas) = back.selected_single_balloon().unwrap();
    let b_start = super::text_balloon::balloon_handles(&b_path, 1, b_to_canvas)
        .into_iter()
        .find(|h| h.kind == super::text_balloon::BalloonHandleKind::Body { body_key: 1, corner: [1, 0] })
        .unwrap()
        .canvas_point;
    let b_steps = back.engine.undo_len();
    let mut undo_changes = 0usize;
    let mut last_undo = back.command(CommandId::Undo).enabled;
    let mut check_undo = |s: &UiSession<Recorder>| {
        let now = s.command(CommandId::Undo).enabled;
        if now != last_undo {
            undo_changes += 1;
            last_undo = now;
        }
    };
    for (i, (phase, pt)) in [
        (PenPhase::Down, b_start),
        (PenPhase::Move, [b_start[0] - 60.0, b_start[1]]),
        (PenPhase::Move, [b_start[0] - 60.0, b_start[1]]),
        (PenPhase::Move, b_start),
        (PenPhase::Up, b_start),
    ].into_iter().enumerate() {
        send_balloon_pen(&mut back, 700 + i as u64, phase, pt, 0.5 + 0.1 * (i as f32 % 2.0));
        check_undo(&back);
    }
    lay_out(&mut back);
    check_undo(&back);
    assert_eq!(back.engine.undo_len(), b_steps, "back to start commits no undo step");
    assert!(undo_changes <= 1, "back to start never flickers Undo: {undo_changes}");
}

#[test]
fn balloon_late_out_of_order_layout_reply_never_reverts_newer_outline() {
    let (mut ooo, o_layer, o_pid, o_tid) = steady_balloon(BalloonShape::Oval, true);
    let (_, _, o_path, o_to_canvas) = ooo.selected_single_balloon().unwrap();
    let o_start = super::text_balloon::balloon_handles(&o_path, 1, o_to_canvas)
        .into_iter()
        .find(|h| h.kind == super::text_balloon::BalloonHandleKind::Body { body_key: 1, corner: [1, 0] })
        .unwrap()
        .canvas_point;
    send_balloon_pen(&mut ooo, 900, PenPhase::Down, o_start, 0.5);
    send_balloon_pen(&mut ooo, 901, PenPhase::Move, [o_start[0] - 40.0, o_start[1]], 0.5);
    let job1 = ooo.take_text_layout().expect("job 1");
    send_balloon_pen(&mut ooo, 902, PenPhase::Move, [o_start[0] - 110.0, o_start[1]], 0.5);
    let job2 = ooo.take_text_layout().expect("job 2");
    ooo.finish_text_layout(job2.run()).unwrap();
    let after_job2 = ooo.engine.document().scene().vector_layer(o_layer).unwrap().clone();
    balloon_result_matches_live_outline(&ooo, o_layer, o_pid, o_tid, "out-of-order/job2");
    ooo.finish_text_layout(job1.run()).unwrap();
    assert_eq!(ooo.engine.document().scene().vector_layer(o_layer).unwrap(), &after_job2, "stale reply never reverts newer balloon");
    balloon_result_matches_live_outline(&ooo, o_layer, o_pid, o_tid, "out-of-order/stale-job1");
    send_balloon_pen(&mut ooo, 903, PenPhase::Up, [o_start[0] - 110.0, o_start[1]], 0.5);
    lay_out(&mut ooo);
    balloon_result_matches_live_outline(&ooo, o_layer, o_pid, o_tid, "out-of-order/final");
}

#[test]
fn balloon_leave_copy_duplicates_single_and_joined_and_restores_on_error() {
    use layer_core::authored::text::BalloonTail;
    use layer_core::authored::vector::{Anchor, PathGeometry, Subpath};
    let mut s = typing_session();
    invoke(&mut s, CommandId::Text);
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 10, [100.0, 140.0], [260.0, 230.0]);
    write(&mut s, "First");
    text(&mut s, TextAction::Done);
    let (layer, pid, _) = balloon_paths(&s).remove(0);

    invoke(&mut s, CommandId::Move);
    invoke(&mut s, CommandId::MoveLeaveCopy);

    let before_dc = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let dc_steps = s.engine.undo_len();
    double_click_canvas(&mut s, 50, [180.0, 185.0]);
    assert!(s.state.text_typing.is_some(), "double-click opens balloon words with Leave Copy on");
    text(&mut s, TextAction::Done);
    assert_eq!((balloon_paths(&s).len(), saved_texts(&s).len(), s.engine.undo_len()), (1, 1, dc_steps));
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before_dc);

    let (_, _, path, to_canvas) = s.selected_single_balloon().unwrap();
    let handle_pt = super::text_balloon::balloon_handles(&path, 1, to_canvas)
        .into_iter()
        .find(|h| h.kind == super::text_balloon::BalloonHandleKind::Body { body_key: 1, corner: [1, 0] })
        .unwrap()
        .canvas_point;
    let h_steps = s.engine.undo_len();
    drag_canvas(&mut s, 90, handle_pt, [handle_pt[0] + 40.0, handle_pt[1]]);
    assert_eq!((balloon_paths(&s).len(), saved_texts(&s).len(), s.engine.undo_len()), (1, 1, h_steps + 1), "handle drag resizes balloon without copying");
    invoke(&mut s, CommandId::Undo);

    let single_before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let single_steps = s.engine.undo_len();
    let b_at = surface_at(&s, [180.0, 185.0]);
    let b_wobble = Point { x: b_at.x + 1.0, y: b_at.y };
    for (idx, (leave_copy, alt_held)) in [(true, false), (false, true)].into_iter().enumerate() {
        if s.operation.leave_copy != leave_copy { invoke(&mut s, CommandId::MoveLeaveCopy); }
        for (sub, preselect) in [false, true].into_iter().enumerate() {
            let init = if preselect { std::collections::BTreeSet::from([pid]) } else { std::collections::BTreeSet::new() };
            s.select_vector_items(layer, init).unwrap();
            s.interaction.modifiers = Modifiers { alt: alt_held, ..Modifiers::default() };
            press(&mut s, 150 + (idx * 2 + sub) as u64 * 100, &[b_at, b_wobble, b_wobble]);
            s.interaction.modifiers = Modifiers::default();
            assert_eq!(s.selected_vector_items().map(|v| (*v.items).clone()), Some(std::collections::BTreeSet::from([pid])), "{leave_copy}/{alt_held}/{preselect}: balloon selected");
            assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &single_before, "{leave_copy}/{alt_held}/{preselect}: 1 px wobble leaves balloon unchanged");
            assert_eq!((balloon_paths(&s).len(), saved_texts(&s).len(), s.engine.undo_len()), (1, 1, single_steps), "{leave_copy}/{alt_held}/{preselect}: 1 px wobble makes no copy or undo");
        }
    }
    if !s.operation.leave_copy { invoke(&mut s, CommandId::MoveLeaveCopy); }
    drag_canvas(&mut s, 550, [180.0, 185.0], [460.0, 185.0]);
    assert_eq!((balloon_paths(&s).len(), saved_texts(&s).len(), s.engine.undo_len()), (2, 2, single_steps + 1), "Leave Copy drags a copy of the balloon and its words");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &single_before);

    invoke(&mut s, CommandId::Balloon);
    drag_canvas(&mut s, 650, [520.0, 140.0], [680.0, 230.0]);
    write(&mut s, "Second");
    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::Move);
    invoke(&mut s, CommandId::MoveLeaveCopy);
    drag_canvas(&mut s, 750, [600.0, 185.0], [260.0, 200.0]);
    assert_eq!((balloon_paths(&s).len(), saved_texts(&s).len()), (1, 2), "joined balloon");

    invoke(&mut s, CommandId::MoveLeaveCopy);
    let joined_before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let joined_steps = s.engine.undo_len();
    drag_canvas(&mut s, 850, [160.0, 185.0], [160.0, 460.0]);
    assert_eq!((balloon_paths(&s).len(), saved_texts(&s).len(), s.engine.undo_len()), (2, 4, joined_steps + 1), "Leave Copy copies joined balloon with both texts");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &joined_before);

    invoke(&mut s, CommandId::Undo);
    let (err_layer, err_pid, _) = balloon_paths(&s).into_iter().find(|b| b.1 == pid).unwrap();
    let [ox, oy] = s.engine.document().scene().occurrence_offset64(err_layer);
    let panel_id = add_path_on_layer(&mut s, err_layer, closed_rect_subpath([60.0 - ox, 60.0 - oy, 300.0, 260.0]));
    s.select_vector_items(err_layer, std::collections::BTreeSet::from([err_pid, panel_id])).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap();
    lay_out(&mut s);
    let err_path = balloon_paths(&s).into_iter().find(|b| b.1 == err_pid).unwrap().2;
    assert!(err_path.clip.is_some());
    let mut recipe = (*err_path.balloon.unwrap()).clone();
    let tail_key = recipe.next_key;
    recipe.next_key += 1;
    let tail_geo = PathGeometry::new(vec![Subpath::new(
        &[Anchor::corner([65_520.0, 200.0]), Anchor::corner([65_520.0 + 1.0 / 256.0, 200.0])],
        false,
    )]).unwrap();
    let mut tails = recipe.tails.to_vec();
    tails.push(BalloonTail { key: tail_key, body_key: 1, attach: 0.25, centerline: Arc::new(tail_geo), base_width: 16.0, kind: BalloonTailKind::Pointed });
    recipe.tails = tails.into();
    let obj_with_tail = s.engine.document().scene().vector_layer(err_layer).unwrap()
        .edit_balloon(err_pid, recipe, &[]).unwrap();
    let edit = s.engine.document().vector_object_edit(err_layer, obj_with_tail).unwrap();
    s.layer_edit(edit).unwrap();
    s.select_vector_items(err_layer, std::collections::BTreeSet::from([err_pid])).unwrap();

    for (idx, (leave_copy, alt_held)) in [(false, true), (true, false)].into_iter().enumerate() {
        if s.operation.leave_copy != leave_copy { invoke(&mut s, CommandId::MoveLeaveCopy); }
        let before_err = s.engine.document().scene().vector_layer(err_layer).unwrap().clone();
        let err_steps = s.engine.undo_len();
        s.interaction.modifiers = Modifiers { alt: alt_held, ..Modifiers::default() };
        let start = Point { x: 180.0, y: 185.0 };
        let end = Point { x: 196.0, y: 185.0 };
        s.vector_move_pen(event(&s, 950 + idx as u64 * 100, PenPhase::Down, 0.5), start).unwrap();
        s.vector_move_pen(event(&s, 951 + idx as u64 * 100, PenPhase::Move, 0.5), end).unwrap();
        let res = s.vector_move_pen(event(&s, 952 + idx as u64 * 100, PenPhase::Up, 0.5), end);
        s.interaction.modifiers = Modifiers::default();
        assert!(res.is_err(), "{leave_copy}/{alt_held}: collapsing tail at 65536 must refuse");
        assert_eq!(s.engine.document().scene().vector_layer(err_layer).unwrap(), &before_err, "{leave_copy}/{alt_held}: failed drag restores original without previewed copy");
        assert_eq!(s.engine.undo_len(), err_steps, "{leave_copy}/{alt_held}: failed drag adds no undo step");
        assert!(s.engine.backend().vector_motion.is_none());
    }
}

fn balloon_with_words(s: &mut UiSession<Recorder>, first: u64, at: [f64; 2], words: &str) -> ItemId {
    invoke(s, CommandId::Balloon);
    click_text(s, first, at);
    write(s, words);
    text(s, TextAction::Done);
    balloon_paths(s).into_iter().map(|(_, id, _)| id).max().unwrap()
}

fn balloons_on_one_layer() -> (UiSession<Recorder>, OccurrenceHandle, [ItemId; 2]) {
    let mut s = typing_session_sized(2000, 1500);
    let first = balloon_with_words(&mut s, 10, [600., 600.], "Text object test");
    let second = balloon_with_words(&mut s, 40, [1500., 700.], "Over here");
    invoke(&mut s, CommandId::Move);
    let layer = balloon_paths(&s)[0].0;
    (s, layer, [first, second])
}

type Selected = fn(&mut UiSession<Recorder>, OccurrenceHandle, [ItemId; 2]) -> std::collections::BTreeSet<ItemId>;
const BALLOON_SELECTIONS: [(&str, Selected); 6] = [
    ("one balloon", |_, _, [a, _]| [a].into()),
    ("two balloons", |_, _, [a, b]| [a, b].into()),
    ("everything", |s, _, _| { invoke(s, CommandId::SelectAll); (*s.selected_vector_items().unwrap().items).clone() }),
    ("joined bodies", |s, _, [a, _]| { drag_canvas(s, 100, [1500., 700.], [1000., 640.]); assert_eq!(balloon_paths(s).len(), 1); [a].into() }),
    ("a group", |s, layer, [a, b]| {
        s.select_vector_items(layer, [a, b].into()).unwrap();
        invoke(s, CommandId::GroupObjects);
        (*s.selected_vector_items().unwrap().items).clone()
    }),
    ("a balloon in a group", |s, layer, [a, b]| {
        s.select_vector_items(layer, [a, b].into()).unwrap();
        invoke(s, CommandId::GroupObjects);
        [a].into()
    }),
];

fn words_and_tails(s: &UiSession<Recorder>, layer: OccurrenceHandle) -> (Vec<Affine64>, Vec<[f64; 2]>) {
    let object = s.engine.document().scene().vector_layer(layer).unwrap();
    let words = object.records().filter_map(|(_, record)| record.text()).map(|text| {
        let (balloon, key) = super::text_balloon::balloon_for_text(object, text.id).expect("words stay in their balloon");
        assert!(object.path_item(balloon).unwrap().balloon.as_ref().unwrap().body(key).is_some());
        object.effective_placement(text.id).unwrap()
    }).collect();
    let tails = object.paths().filter_map(|(_, path)| Some((object.outer_placement(path.id)?, path.balloon.as_ref()?.clone()))).flat_map(|(plane, recipe)| {
        recipe.tails.iter().map(|tail| { let line = &tail.centerline.subpaths()[0]; plane.map(line.anchor(line.len() - 1).point()) }).collect::<Vec<_>>()
    }).collect();
    (words, tails)
}

#[test]
fn flipping_and_turning_keep_balloons_whole_with_readable_words_in_one_undo_step() {
    let turns = [
        (CommandId::TransformFlipHorizontal, [-1., 0., 0., 1.]), (CommandId::TransformFlipVertical, [1., 0., 0., -1.]),
        (CommandId::TransformRotateLeft, [0., -1., 1., 0.]), (CommandId::TransformRotateRight, [0., 1., -1., 0.]),
    ];
    for (name, select) in BALLOON_SELECTIONS {
        let (mut s, layer, balloons) = balloons_on_one_layer();
        let items = select(&mut s, layer, balloons);
        s.select_vector_items(layer, items.clone()).unwrap();
        let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let (before, steps, [px, py]) = (object(&s), s.engine.undo_len(), s.vector_frame().unwrap().pivot);
        let (words, tails) = words_and_tails(&s, layer);
        for (command, [a, b, c, d]) in turns {
            let turn = |p: [f64; 2]| [px + a * (p[0] - px) + c * (p[1] - py), py + b * (p[0] - px) + d * (p[1] - py)];
            let flips = a * d - b * c < 0.;
            invoke(&mut s, command);
            let shown = words_and_tails(&s, layer).1;
            assert_eq!((s.state.notice.clone(), s.text_edits.has_pending()), (None, flips), "{name} {command:?}: only a flip lays the words out again");
            lay_out(&mut s);
            let (after, kept) = (object(&s), words_and_tails(&s, layer));
            assert_eq!((s.engine.undo_len(), &kept.1), (steps + 1, &shown), "{name} {command:?}");
            assert!(kept.1.iter().zip(&tails).any(|(new, old)| { let old = turn(*old); (new[0] - old[0]).hypot(new[1] - old[1]) < 0.05 }), "{name} {command:?}");
            for (new, old) in kept.0.iter().zip(&words) {
                let turned = if flips { *old } else { Affine64([a, b, c, d, 0., 0.]).compose(*old) };
                let same = |to: Affine64| new.0[..4].iter().zip(&to.0[..4]).all(|(x, y)| (x - y).abs() < 1e-9);
                assert!(same(turned) || (items.len() == 1 && same(*old)), "{name} {command:?}: {new:?}");
            }
            assert_all_balloon_words_inside_outline(&s);
            let opened = reopened(&s);
            assert_eq!(words_and_tails(&opened, balloon_paths(&opened)[0].0).1.len(), tails.len());
            for (command, state) in [(CommandId::Undo, &before), (CommandId::Redo, &after), (CommandId::Undo, &before)] {
                invoke(&mut s, command);
                assert!(object(&s) == *state, "{name} {command:?} takes one step");
            }
        }
    }
}

#[test]
fn the_frame_shows_balloons_as_they_will_be_and_escape_puts_them_back() {
    for (name, select) in BALLOON_SELECTIONS.into_iter().filter(|(name, _)| ["two balloons", "a group"].contains(name)) {
        let (mut s, layer, balloons) = balloons_on_one_layer();
        let items = select(&mut s, layer, balloons);
        s.select_vector_items(layer, items).unwrap();
        let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let (before, steps, frame) = (object(&s), s.engine.undo_len(), s.vector_frame().unwrap());
        for (handle, to, lays_out) in [([1., 0.5], [-0.8, 0.5], true), ([1., 0.5], [1.4, 0.5], true), ([1., 1.], [1.3, 1.3], false), ([0.5, 0.], [0.9, 0.5], false)] {
            let turns = handle == [0.5, 0.];
            let from = if turns { frame.handles(f64::from(s.ruler_unit())).into_iter().find(|(handle, _)| *handle == super::transform_frame::FrameHandle::Rotate).unwrap().1 } else { frame.unit.map(handle) };
            for end in [PenPhase::Cancel, PenPhase::Up] {
                let at = |s: &mut UiSession<Recorder>, i: u64, phase, point: [f64; 2]| {
                    let mut e = event(s, 500 + i, phase, 0.5);
                    e.surface_position = surface_at(s, point);
                    s.interaction.modifiers.shift = handle == [1., 1.];
                    s.pen(e);
                    s.frame((500 + i) * 10_000_000, (500 + i) * 10_000_000).unwrap();
                    lay_out(s);
                };
                let middle = frame.unit.map([0.5 * (handle[0] + to[0]), 0.5 * (handle[1] + to[1])]);
                let last = if lays_out && name == "two balloons" { [to[0] * 1e7, to[1]] } else { to };
                at(&mut s, 0, PenPhase::Down, from);
                at(&mut s, 1, PenPhase::Move, middle);
                at(&mut s, 2, PenPhase::Move, frame.unit.map(to));
                let shown = object(&s);
                assert_eq!((shown != before, s.renderer_mut().vector_motion.is_none()), (lays_out, lays_out), "{name} {to:?}: words are laid out while the frame is dragged");
                at(&mut s, 3, PenPhase::Move, frame.unit.map(last));
                at(&mut s, 4, end, frame.unit.map(last));
                if end == PenPhase::Cancel {
                    assert!(object(&s) == before && s.engine.undo_len() == steps, "{name} {to:?}: nothing changes");
                    continue;
                }
                assert_eq!((s.state.notice.clone(), s.engine.undo_len()), (None, steps + 1), "{name} {to:?}");
                assert!(!lays_out || object(&s) == shown, "{name} {to:?}: the result is what the drag showed");
                for placement in words_and_tails(&s, layer).0 {
                    let [a, b, c, d, ..] = placement.0;
                    assert!((a - d).abs() < 1e-9 && (b + c).abs() < 1e-9 && (turns || a > 0.), "{name} {to:?}: {placement:?}");
                }
                assert_all_balloon_words_inside_outline(&s);
                invoke(&mut s, CommandId::Undo);
                assert!(object(&s) == before, "{name} {to:?} undoes in one step");
            }
        }
    }
}

#[test]
fn pulling_balloons_through_to_the_other_side_never_makes_them_taller() {
    for (name, select) in BALLOON_SELECTIONS.into_iter().filter(|(name, _)| ["two balloons", "a group"].contains(name)) {
        let (mut s, layer, balloons) = balloons_on_one_layer();
        let items = select(&mut s, layer, balloons);
        s.select_vector_items(layer, items).unwrap();
        let sizes = |s: &UiSession<Recorder>| balloons.map(|id| {
            let object = s.engine.document().scene().vector_layer(layer).unwrap();
            let [x0, y0, x1, y1] = object.effective_placement(id).unwrap().map_bounds(object.path_item(id).unwrap().geometry.hull());
            [x1 - x0, y1 - y0]
        });
        let (before, frame) = (sizes(&s), s.vector_frame().unwrap());
        for step in 0..=20u64 {
            let mut e = event(&s, 500 + step, match step { 0 => PenPhase::Down, 20 => PenPhase::Up, _ => PenPhase::Move }, 0.5);
            e.surface_position = surface_at(&s, frame.unit.map([1. - 0.1 * step as f64, 0.5]));
            s.pen(e);
            s.frame((500 + step) * 10_000_000, (500 + step) * 10_000_000).unwrap();
            lay_out(&mut s);
            for ([w, h], [w0, h0]) in sizes(&s).into_iter().zip(before) {
                assert!((h - h0).abs() < 0.5 && w > 0.05 * w0, "{name} {step}: {w}x{h} of {w0}x{h0}");
            }
        }
        assert!(sizes(&s).into_iter().zip(before).all(|(now, was)| (now[0] - was[0]).abs() < 0.5), "{name}: pulled to its own mirror image");
        assert!(words_and_tails(&s, layer).0.iter().all(|placement| placement.0[0] > 0.), "{name}: the words stay readable");
        assert_eq!(s.state.notice, None);
        assert_eq!(saved_texts(&reopened(&s)).len(), 2, "{name}: saved and opened again without anything left over");
    }
}

#[test]
fn balloons_shrunk_to_nothing_stop_at_the_last_whole_shape() {
    let (mut s, layer, balloons) = balloons_on_one_layer();
    let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let speck = object.transform_items(&[balloons[1]].into(), Affine64([0.001, 0., 0., 0.001, 1500., 700.]), true).unwrap();
    s.show_moved_object(layer, object, speck, super::text_layout_queue::TextEditMode::Commit).unwrap();
    lay_out(&mut s);
    s.select_vector_items(layer, balloons.into()).unwrap();
    let (steps, frame) = (s.engine.undo_len(), s.vector_frame().unwrap());
    for (i, phase, at) in [(0, PenPhase::Down, [1., 1.]), (1, PenPhase::Move, [0.5, 0.5]), (2, PenPhase::Move, [0.005, 0.005]), (3, PenPhase::Up, [0.005, 0.005])] {
        let mut e = event(&s, 500 + i, phase, 0.5);
        e.surface_position = surface_at(&s, frame.unit.map(at));
        s.interaction.modifiers.shift = true;
        s.pen(e);
        s.frame((500 + i) * 10_000_000, (500 + i) * 10_000_000).unwrap();
        lay_out(&mut s);
    }
    assert_eq!((s.state.notice.clone(), s.engine.undo_len()), (None, steps + 1));
    let half = s.vector_frame().unwrap();
    assert!((half.unit.0[0] / frame.unit.0[0] - 0.5).abs() < 0.01, "{:?}", half.unit);
    assert_eq!(words_and_tails(&s, layer).0.len(), 2);
}

#[test]
fn pulled_balloons_never_swap_a_font_that_is_missing_here() {
    use crate::font_files::font_digest;
    let there = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
    let file = crate::device_fonts::tests::renamed("comic-neue", 0, &[("Comic", "Komik")]);
    let digest = font_digest(file.to_vec()).unwrap().try_into().unwrap();
    let own = there.add(file, digest).unwrap();
    let mut s = typing_session_with(&there);
    s.know_fonts(&there.known());
    invoke(&mut s, CommandId::Balloon);
    drag_canvas_at_once(&mut s, 10, [120., 120.], [360., 260.]);
    at_once(&mut s, TextAction::Font { pick: FontPick::plain(&*own), group: None });
    type_at_once(&mut s, "Text object test with many more words than fit");
    lay_out_with(&mut s, &there);
    at_once(&mut s, TextAction::Done);
    lay_out_with(&mut s, &there);
    let mut elsewhere = reopened_with(&s, &FONTS);
    let (layer, item, ..) = saved_texts(&elsewhere).remove(0);
    elsewhere.edit_text(layer, item, None).unwrap();
    type_at_once(&mut elsewhere, "s");
    lay_out(&mut elsewhere);
    at_once(&mut elsewhere, TextAction::Done);
    lay_out(&mut elsewhere);
    for (drawn, own_font) in [(&s, true), (&elsewhere, false)] {
        let written = saved_texts(drawn).remove(0);
        assert_eq!(written.3.faces[0].descriptor.families[0].as_ref() == "Komik Neue", own_font);
        for (fonts, laid_out) in [(&there, true), (&*FONTS, !own_font)] {
            let mut s = reopened_with(drawn, fonts);
            let (layer, balloon, _) = balloon_paths(&s).remove(0);
            s.dispatch(UiAction::SelectLayer { id: occurrence_token(layer) }).unwrap();
            s.select_vector_items(layer, [balloon].into()).unwrap();
            let object = s.engine.document().scene().vector_layer(layer).unwrap().clone();
            let recipe = object.path_item(balloon).unwrap().balloon.clone().unwrap();
            let [x, y, w, h] = layer_core::authored::vector::baked_body_frame(&recipe.bodies[0]);
            assert!(recipe.bodies[0].scale > 1.);
            s.preload_text_fonts(layer, &[written.1]);
            fetch_all(fonts);
            let commit = super::text_layout_queue::TextEditMode::Commit;
            for own_handle in [false, true] {
                if own_handle {
                    let resized = recipe.resize_body(recipe.bodies[0].key, [x, y, 0.8 * w, 1.4 * h]).unwrap();
                    s.queue_balloon_recipe_edit(layer, balloon, &[written.1], resized, object.clone(), commit, true, true).unwrap();
                } else {
                    let moved = object.transform_items(&[balloon].into(), Affine64([0.8, 0., 0., 1.4, 0., 0.]), true).unwrap();
                    s.show_moved_object(layer, object.clone(), moved, commit).unwrap();
                }
                lay_out_with(&mut s, fonts);
                assert!(!s.text_edits.has_pending());
                let body = balloon_paths(&s).remove(0).2.balloon.unwrap().bodies[0].clone();
                assert_eq!((body.scale, body.frame.map(f64::round)[2..].to_vec()), (1., vec![(0.8 * w).round(), (1.4 * h).round()]));
                let now = saved_texts(&s).remove(0);
                assert_eq!((&now.2.fonts, &now.2.chars, &now.3.faces), (&written.2.fonts, &written.2.chars, &written.3.faces));
                assert_eq!(now.3.clusters != written.3.clusters, laid_out, "own font {own_font}, own handle {own_handle}");
                invoke(&mut s, CommandId::Undo);
                let back = saved_texts(&s).remove(0);
                assert_eq!((back.2, back.3), (written.2.clone(), written.3.clone()));
            }
        }
    }
}

#[test]
fn a_balloon_flips_without_the_font_of_its_words() {
    let (s, _, [balloon, _]) = balloons_on_one_layer();
    let mut s = reopened_with(&s, &Arc::new(LibraryFonts::new(MENU_FONT_FILE)));
    let layer = balloon_paths(&s)[0].0;
    s.dispatch(UiAction::SelectLayer { id: occurrence_token(layer) }).unwrap();
    invoke(&mut s, CommandId::Move);
    s.select_vector_items(layer, [balloon].into()).unwrap();
    let (steps, before) = (s.engine.undo_len(), saved_texts(&s));
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    let job = s.take_text_layout().expect("the words are laid out again");
    s.finish_text_layout(job.run()).unwrap();
    assert_eq!((s.engine.undo_len(), s.text_edits.has_pending(), s.state.notice.clone()), (steps + 1, false, None));
    assert_eq!(saved_texts(&s), before, "the words stay as they were laid out");
    assert_eq!(words_and_tails(&s, layer).0.len(), 2);
    assert_all_balloon_words_inside_outline(&s);
}

fn placed_texts(s: &UiSession<Recorder>) -> Vec<(ItemId, Arc<Story>, Arc<layer_core::authored::text::TextResult>, Affine64)> {
    let scene = s.engine.document().scene();
    saved_texts(s).into_iter().map(|(layer, item, story, result)| (item, story, result, scene.vector_layer(layer).unwrap().effective_placement(item).unwrap())).collect()
}

#[test]
fn words_keep_their_lines_when_the_outline_of_any_balloon_is_erased() {
    for shape in BalloonShape::ALL {
        let mut s = typing_session_sized(2000, 1500);
        s.dispatch(UiAction::Balloon { action: BalloonAction::SetShape { shape } }).unwrap();
        let balloon = balloon_with_words(&mut s, 10, [900., 700.], "Text object test with some more words so that they fill several lines");
        let (layer, item) = (balloon_paths(&s)[0].0, saved_texts(&s)[0].1);
        let lines = |s: &UiSession<Recorder>| {
            let (_, _, result, place) = placed_texts(s).remove(0);
            result.clusters.iter().map(|cluster| (result.fragments[cluster.fragment as usize].row, place.map(cluster.origin))).collect::<Vec<_>>()
        };
        let before = lines(&s);
        assert!(before.last().unwrap().0 > 0, "{shape:?}: several lines");
        let at = s.engine.document().scene().vector_layer(layer).unwrap().path_item(balloon).unwrap().geometry.subpaths()[0].anchor(0).point();
        invoke(&mut s, CommandId::Eraser);
        invoke(&mut s, CommandId::EraseTouchedPart);
        let at = surface_at(&s, at);
        press(&mut s, 100, &[at, at]);
        lay_out(&mut s);
        assert!(s.engine.document().scene().vector_layer(layer).unwrap().paths().all(|(_, path)| path.balloon.is_none()), "{shape:?}: the outline is cut");
        assert!(lines(&s) == before, "{shape:?}: the words stay");
        invoke(&mut s, CommandId::Move);
        for change in [TextAction::Write { write: TextWrite::text("!") }, TextAction::Erase { forward: false, span: TextSpan::Letter }] {
            s.edit_text(layer, item, None).unwrap();
            text(&mut s, change);
            text(&mut s, TextAction::Done);
        }
        let after = lines(&s);
        assert_eq!(after.iter().map(|(row, _)| row).collect::<Vec<_>>(), before.iter().map(|(row, _)| row).collect::<Vec<_>>(), "{shape:?}: the same lines");
        for ((_, now), (_, was)) in after.iter().zip(&before) {
            assert!((now[0] - was[0]).hypot(now[1] - was[1]) < 0.05, "{shape:?}: {now:?} was at {was:?}");
        }
        reopened(&s);
    }
}

fn hold_eraser(s: &mut UiSession<Recorder>, points: &[Point]) {
    for (i, point) in points.iter().enumerate() {
        let mut e = event(s, 90 + i as u64, if i == 0 { PenPhase::Down } else { PenPhase::Move }, 0.5);
        e.surface_position = *point;
        s.pen(e);
        s.frame(900_000_000 + i as u64, 900_000_000 + i as u64).unwrap();
    }
}

fn type_letter_at_end(s: &mut UiSession<Recorder>, item: ItemId) -> [f64; 2] {
    let layer = saved_texts(s).iter().find(|text| text.1 == item).unwrap().0;
    invoke(s, CommandId::Move);
    s.edit_text(layer, item, None).unwrap();
    write(s, "!");
    text(s, TextAction::Done);
    let (_, story, result, place) = placed_texts(s).into_iter().find(|text| text.0 == item).unwrap();
    assert!(story.text.ends_with('!'));
    assert_eq!(result.clusters.len(), story.text.len(), "every letter has a place");
    result.clusters.iter().flat_map(|cluster| [place.map(cluster.origin)[0], place.map([cluster.origin[0] + cluster.advance[0], cluster.origin[1]])[0]])
        .fold([f64::MAX, f64::MIN], |[left, right], x| [left.min(x), right.max(x)])
}

#[test]
fn every_eraser_mode_cuts_a_balloon_outline_in_one_step_and_leaves_the_words() {
    for command in [CommandId::EraseTouchedPart, CommandId::EraseWholePaths, CommandId::EraseToIntersection] {
        for words in ["Hi", "Text object test with many more words so that the balloon grows a lot"] {
            let mut s = typing_session_sized(2000, 1500);
            balloon_with_words(&mut s, 10, [600., 600.], words);
            let layer = balloon_paths(&s)[0].0;
            let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
            let (before, steps) = (object(&s), s.engine.undo_len());
            invoke(&mut s, CommandId::Eraser);
            invoke(&mut s, command);
            let [x0, y0, x1, y1] = balloon_paths(&s)[0].2.geometry.hull();
            let points = [-20., 0., 20.].map(|dx| surface_at(&s, [x1 + dx, 0.5 * (y0 + y1)]));
            hold_eraser(&mut s, &points[..2]);
            assert!(object(&s) != before, "{command:?} {words}: the stroke shows while it is drawn");
            s.cancel_vector_erase();
            assert!(object(&s) == before, "{command:?} {words}: a cancelled stroke leaves the balloon as it was");
            press(&mut s, 100, &points);
            lay_out(&mut s);
            let after = object(&s);
            assert_eq!((s.state.notice.clone(), s.engine.undo_len()), (None, steps + 1), "{command:?} {words}");
            assert_eq!(after.path_count(), usize::from(command == CommandId::EraseTouchedPart), "{command:?} {words}");
            assert!(after.paths().all(|(_, path)| path.balloon.is_none() && !path.geometry.subpaths()[0].closed));
            assert_eq!(saved_words(&s), [words]);
            let mut opened = reopened(&s);
            assert_eq!(placed_texts(&opened), placed_texts(&s), "{command:?} {words}: opened again as it was saved");
            let item = saved_texts(&s)[0].1;
            let [left, right] = type_letter_at_end(&mut opened, item);
            assert!(left > x0 && right < x1, "{command:?} {words}: {left} {right} stays between {x0} and {x1}");
            invoke(&mut s, CommandId::Undo);
            assert!(object(&s) == before, "{command:?} {words}");
        }
    }
}

#[test]
fn a_refused_eraser_stroke_takes_back_what_it_showed() {
    let mut s = typing_session_sized(2000, 1500);
    balloon_with_words(&mut s, 10, [600., 600.], "Hi");
    let (layer, balloon) = (balloon_paths(&s)[0].0, balloon_paths(&s)[0].1);
    let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let (before, steps) = (object(&s), s.engine.undo_len());
    invoke(&mut s, CommandId::Eraser);
    let [_, y0, x1, y1] = balloon_paths(&s)[0].2.geometry.hull();
    let points = [-20., 0.].map(|dx| surface_at(&s, [x1 + dx, 0.5 * (y0 + y1)]));
    hold_eraser(&mut s, &points);
    assert!(object(&s) != before, "the stroke shows while it is drawn");
    let moved = before.path_item(balloon).unwrap().transformed(Affine64([1., 0., 0., 1., 40., 0.]), false).unwrap();
    s.vector_lines.erasing.as_mut().unwrap().current = before.replace([(before.find(balloon).unwrap(), Some(Record::Path(moved)))]);
    let mut up = event(&s, 92, PenPhase::Up, 0.5);
    up.surface_position = points[1];
    s.pen(up);
    lay_out(&mut s);
    assert!(s.state.notice.is_some(), "a balloon moved away from its words is refused");
    assert!(object(&s) == before, "the drawing is as it was");
    assert_eq!(s.engine.undo_len(), steps);
}

#[test]
fn the_outline_of_a_cropped_balloon_is_edited_and_its_words_stay_in_the_panel() {
    let commands = [CommandId::EraseTouchedPart, CommandId::EraseWholePaths, CommandId::EraseToIntersection, CommandId::ReversePath, CommandId::SplitPath, CommandId::MakeCompoundPath];
    for command in commands {
        let (mut s, layer, [balloon, _]) = balloons_on_one_layer();
        let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
        let [x0, y0, x1, y1] = balloon_paths(&s).iter().find(|path| path.1 == balloon).unwrap().2.bounds();
        let right = 0.35 * x0 + 0.65 * x1;
        let panel = add_path_on_layer(&mut s, layer, closed_rect_subpath([x0 - 50., y0 - 50., right - x0 + 50., y1 - y0 + 100.]));
        s.select_vector_items(layer, [balloon].into()).unwrap();
        s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap();
        let at = surface_at(&s, [x0 + ox - 45., y0 + oy - 45.]);
        press(&mut s, 200, &[at, at]);
        lay_out(&mut s);
        let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let letters = |s: &UiSession<Recorder>| placed_texts(s).into_iter().map(|(item, story, result, place)| (item, story, result.clusters.clone(), place)).collect::<Vec<_>>();
        let (before, words, steps) = (object(&s), letters(&s), s.engine.undo_len());
        assert!(before.path_item(balloon).unwrap().clip.is_some());
        let [x0, y0, _, y1] = before.path_item(balloon).unwrap().geometry.hull();
        let edge = [x0 + ox, 0.5 * (y0 + y1) + oy];
        match command {
            CommandId::ReversePath => { invoke(&mut s, command); }
            CommandId::SplitPath => {
                invoke(&mut s, CommandId::EditPoints);
                let anchor = before.path_item(balloon).unwrap().geometry.subpaths()[0].anchor(0).point();
                drag_canvas(&mut s, 300, [anchor[0] + ox, anchor[1] + oy], [anchor[0] + ox, anchor[1] + oy]);
                invoke(&mut s, command);
            }
            CommandId::MakeCompoundPath => { s.select_vector_items(layer, [balloon, panel].into()).unwrap(); invoke(&mut s, command); }
            _ => {
                invoke(&mut s, CommandId::Eraser);
                invoke(&mut s, command);
                let points = [-20., 0., 20.].map(|dx| surface_at(&s, [edge[0] + dx, edge[1]]));
                press(&mut s, 300, &points);
            }
        }
        lay_out(&mut s);
        assert_eq!((s.state.notice.clone(), s.engine.undo_len()), (None, steps + 1), "{command:?}");
        assert!(object(&s).path_item(balloon) != before.path_item(balloon), "{command:?}");
        assert_eq!(letters(&s), words, "{command:?}: the words stay");
        let item = words.iter().find(|text| before.text_item(text.0).unwrap().links.contains(&balloon)).unwrap().0;
        let mut opened = reopened(&s);
        assert_eq!(placed_texts(&opened), placed_texts(&s), "{command:?}: opened again as it was saved");
        for s in [&mut s, &mut opened] {
            let [_, end] = type_letter_at_end(s, item);
            assert!(end < right + 1., "{command:?}: the words stay in the panel");
            assert_eq!(placed_texts(&reopened(s)), placed_texts(s), "{command:?}");
        }
    }
}

#[test]
fn a_balloon_outside_its_panel_refuses_outline_commands_and_stays_when_a_stroke_crosses_it() {
    let (mut s, layer, [balloon, _]) = balloons_on_one_layer();
    let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
    let [x0, y0, x1, y1] = balloon_paths(&s).iter().find(|path| path.1 == balloon).unwrap().2.geometry.hull();
    let panel = layer_core::authored::vector::PathGeometry::new(vec![closed_rect_subpath([x0 - 200., y0, 100., 100.])]).unwrap();
    s.select_vector_items(layer, [balloon].into()).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::SetFit { mode: BalloonFitChoice::Keep } }).unwrap();
    lay_out(&mut s);
    s.apply_balloon_clip(layer, balloon, Some((panel, layer_core::authored::vector::FillRule::NonZero))).unwrap();
    lay_out(&mut s);
    let y = 0.5 * (y0 + y1);
    let line = add_path_on_layer(&mut s, layer, closed_rect_subpath([x1 - 5., y - 20., 40., 40.]));
    s.select_vector_items(layer, [balloon].into()).unwrap();
    let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let (before, steps) = (object(&s), s.engine.undo_len());
    assert!(before.path_item(balloon).unwrap().clip.is_some());
    let refusal = s.dispatch(UiAction::Invoke { command: CommandId::ReversePath }).unwrap_err();
    s.notify(refusal);
    assert_eq!(s.state.notice.as_ref().unwrap().text, "The balloon is completely outside its panel. Choose Remove Panel Crop first.");
    assert!(object(&s) == before && s.engine.undo_len() == steps);
    invoke(&mut s, CommandId::Eraser);
    invoke(&mut s, CommandId::EraseWholePaths);
    let points = [-20., 0., 20.].map(|dx| surface_at(&s, [x1 + ox + dx, y + oy]));
    press(&mut s, 300, &points);
    lay_out(&mut s);
    assert_eq!(s.engine.undo_len(), steps + 1);
    assert!(object(&s).path_item(line).is_none(), "the visible shape is erased");
    assert!(object(&s).path_item(balloon) == before.path_item(balloon), "the hidden balloon stays");
}

#[test]
fn the_outline_of_the_words_is_set_with_their_balloon_selected() {
    let (mut s, layer, [balloon, _]) = balloons_on_one_layer();
    s.select_vector_items(layer, [balloon].into()).unwrap();
    let steps = s.engine.undo_len();
    let widths = |s: &UiSession<Recorder>| {
        let object = s.engine.document().scene().vector_layer(layer).unwrap();
        object.records().filter_map(|(_, record)| record.text()).map(|text| (text.links.contains(&balloon), text.outline_stroke().map(|stroke| stroke.width))).collect::<Vec<_>>()
    };
    balloon_prop_set(&mut s, layer, "text_outline", layer_core::EffectValue::Toggle(true));
    assert!(widths(&s).iter().all(|(inside, width)| *inside == width.is_some()), "only the words of this balloon get an outline");
    balloon_prop_set(&mut s, layer, "text_outline_width", layer_core::EffectValue::Number(3.));
    assert_eq!(widths(&s).into_iter().find_map(|(inside, width)| inside.then_some(width)), Some(Some(6.)));
    assert_eq!((s.state.notice.clone(), s.engine.undo_len()), (None, steps + 2));
}

#[test]
fn cropping_joined_balloons_lays_out_the_words_of_each_in_one_step() {
    let (mut s, layer, [balloon, _]) = balloons_on_one_layer();
    drag_canvas(&mut s, 100, [1500., 700.], [1000., 640.]);
    let [(_, _, path)] = &balloon_paths(&s)[..] else { panic!("the balloons are joined") };
    let hulls: Vec<_> = path.balloon.as_ref().unwrap().bodies.iter().map(|body| body.outline().unwrap().0.hull()).collect();
    let (left, right) = (hulls[0][0], 0.35 * hulls[1][0] + 0.65 * hulls[1][2]);
    let ends = |s: &UiSession<Recorder>| placed_texts(s).into_iter().map(|(_, story, result, place)| {
        assert_eq!(result.clusters.len(), story.text.len(), "every letter has a place");
        result.clusters.iter().map(|cluster| place.map([cluster.origin[0] + cluster.advance[0], cluster.origin[1]])[0]).fold(f64::MIN, f64::max)
    }).fold(f64::MIN, f64::max);
    assert!(ends(&s) > right);
    let panel = add_path_on_layer(&mut s, layer, closed_rect_subpath([left - 100., 0., right - left + 100., 1400.]));
    s.select_vector_items(layer, [balloon, panel].into()).unwrap();
    let steps = s.engine.undo_len();
    s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap();
    lay_out(&mut s);
    assert_eq!((s.state.notice.clone(), s.engine.undo_len()), (None, steps + 1));
    assert!(balloon_paths(&s)[0].2.clip.is_some());
    assert!(ends(&s) < right + 1., "the words of both balloons stay in the panel");
    assert_eq!(placed_texts(&reopened(&s)), placed_texts(&s));
    s.select_vector_items(layer, [balloon].into()).unwrap();
    s.dispatch(UiAction::Balloon { action: BalloonAction::RemovePanelCrop }).unwrap();
    lay_out(&mut s);
    assert!(balloon_paths(&s)[0].2.clip.is_none() && ends(&s) > right);
    assert_eq!(s.engine.undo_len(), steps + 2);
}

#[test]
fn crop_at_panel_refuses_a_shape_that_misses_a_balloon_and_changes_nothing() {
    for (joined, place) in [(false, "beside"), (false, "only at the tail"), (true, "beside the second balloon")] {
        for tapped in [false, true] {
            let (mut s, layer, [balloon, _]) = balloons_on_one_layer();
            if joined { drag_canvas(&mut s, 100, [1500., 700.], [1000., 640.]); }
            let path = balloon_paths(&s).into_iter().find(|path| path.1 == balloon).unwrap().2;
            let [x0, y0, x1, y1] = path.balloon.as_ref().unwrap().bodies[0].outline().unwrap().0.hull();
            let tip = path.geometry.hull()[3];
            assert!(tip > y1 + 20., "the tail reaches out of the body");
            let shape = match place {
                "beside" => [x0 - 200., y0, 150., 100.],
                "only at the tail" => [x0 - 200., y1 + 5., x1 - x0 + 400., 200.],
                _ => [x0 - 200., y0 - 50., 300., y1 - y0 + 100.],
            };
            let panel = add_path_on_layer(&mut s, layer, closed_rect_subpath(shape));
            let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
            let (before, steps) = (object(&s), s.engine.undo_len());
            let crop = UiAction::Balloon { action: BalloonAction::CropAtPanel };
            s.select_vector_items(layer, if tapped { [balloon].into() } else { [balloon, panel].into() }).unwrap();
            s.dispatch(crop).unwrap();
            if tapped {
                let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
                let at = surface_at(&s, [shape[0] + ox + 5., shape[1] + oy + shape[3] - 5.]);
                press(&mut s, 200, &[at, at]);
            }
            lay_out(&mut s);
            assert_eq!(s.state.notice.as_ref().map(|notice| notice.text.as_str()), Some("Move the balloon over this shape first, then crop it."), "{place} {tapped}");
            assert!(object(&s) == before && s.engine.undo_len() == steps, "{place} {tapped}");
        }
    }
}

#[test]
fn a_cropped_balloon_grows_only_while_that_makes_room_for_its_words() {
    for (covered, words) in [([0.45, 0.45, 0.55, 0.55], "Text object test"), ([-1., -1., 0.25, 0.4], "Hi"), ([-1., -1., 0.85, 2.], "Text object test")] {
        let mut s = typing_session_sized(2000, 1500);
        let balloon = balloon_with_words(&mut s, 10, [900., 700.], words);
        let (layer, item) = (balloon_paths(&s)[0].0, saved_texts(&s)[0].1);
        invoke(&mut s, CommandId::Move);
        let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let size = |s: &UiSession<Recorder>| object(s).path_item(balloon).unwrap().balloon.as_ref().unwrap().bodies[0].scale;
        let all_fit = |s: &UiSession<Recorder>| { let (_, _, story, result) = &saved_texts(s)[0]; result.consumed.len == story.text.len() as u64 };
        let [x0, y0, x1, y1] = object(&s).path_item(balloon).unwrap().balloon.as_ref().unwrap().bodies[0].outline().unwrap().0.hull();
        let [left, top, right, bottom] = covered;
        let panel = add_path_on_layer(&mut s, layer, closed_rect_subpath([x0 + left * (x1 - x0), y0 + top * (y1 - y0), (right - left) * (x1 - x0), (bottom - top) * (y1 - y0)]));
        s.select_vector_items(layer, [balloon, panel].into()).unwrap();
        let before = size(&s);
        s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap();
        lay_out(&mut s);
        assert!(all_fit(&s) || size(&s) == before, "{words} {covered:?}: {before} became {}", size(&s));
        assert_eq!(all_fit(&s), right - left > 0.2);
        let cropped = size(&s);
        for (moved, by) in [(balloon, [400., 30.]), (panel, [-700., 30.])] {
            let was = object(&s);
            let after = was.transform_items(&[moved].into(), Affine64([1., 0., 0., 1., by[0], by[1]]), true).unwrap();
            s.show_moved_object(layer, was, after, super::text_layout_queue::TextEditMode::Commit).unwrap();
            lay_out(&mut s);
            assert_eq!(size(&s), cropped, "{words} {covered:?}");
        }
        for _ in 0..8 {
            let before = size(&s);
            type_more(&mut s, layer, item);
            assert!(all_fit(&s) || size(&s) == before, "{words} {covered:?}: {before} became {}", size(&s));
        }
        assert_eq!(placed_texts(&reopened(&s)), placed_texts(&s));
        s.edit_text(layer, item, None).unwrap();
        text(&mut s, TextAction::SelectAll);
        write(&mut s, words);
        text(&mut s, TextAction::Done);
        lay_out(&mut s);
        assert!(!all_fit(&s) || size(&s) == cropped, "{words} {covered:?}: {cropped} became {}", size(&s));
        type_more(&mut s, layer, item);
        s.select_vector_items(layer, [balloon].into()).unwrap();
        s.dispatch(UiAction::Balloon { action: BalloonAction::RemovePanelCrop }).unwrap();
        lay_out(&mut s);
        assert!(all_fit(&s) && size(&s) < 4., "without the crop all words show again: {}", size(&s));
        type_more(&mut s, layer, item);
        assert!(all_fit(&s));
    }
}

fn type_more(s: &mut UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId) {
    s.edit_text(layer, item, None).unwrap();
    write(s, " and more");
    text(s, TextAction::Done);
    lay_out(s);
}

#[test]
fn a_saved_growth_range_is_kept_with_and_without_a_crop() {
    let range = Some(layer_core::authored::text::FrameFit { mode: layer_core::authored::text::FitMode::Grow, min_ratio: 1., max_ratio: 3. });
    for cropped in [false, true] {
        let mut s = typing_session_sized(2000, 1500);
        let balloon = balloon_with_words(&mut s, 10, [900., 700.], "Hi");
        let (layer, item) = (balloon_paths(&s)[0].0, saved_texts(&s)[0].1);
        invoke(&mut s, CommandId::Move);
        let object = |s: &UiSession<Recorder>| s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let look = |s: &UiSession<Recorder>| {
            let object = object(s);
            let TextState::Editable { story, frame, result: Some(result) } = object.text_item(item).unwrap().state() else { panic!("editable") };
            (frame.fit, object.path_item(balloon).unwrap().balloon.as_ref().unwrap().bodies[0].scale, result.consumed.len == story.text.len() as u64)
        };
        let saved = object(&s);
        let TextState::Editable { story, frame, .. } = saved.text_item(item).unwrap().state() else { panic!("editable") };
        let frame = Arc::new(layer_core::authored::text::Frame { fit: range, ..(**frame).clone() });
        s.queue_text_edit((layer, item), (**story).clone(), frame, saved.text_item(item).unwrap().placement, super::text_layout_queue::TextEditMode::Commit, false).unwrap();
        lay_out(&mut s);
        if cropped {
            let [x0, y0, x1, y1] = saved.path_item(balloon).unwrap().balloon.as_ref().unwrap().bodies[0].outline().unwrap().0.hull();
            let panel = add_path_on_layer(&mut s, layer, closed_rect_subpath([x0 - 500., y0 - 500., 500. + 0.25 * (x1 - x0), 500. + 0.4 * (y1 - y0)]));
            s.select_vector_items(layer, [balloon, panel].into()).unwrap();
            s.dispatch(UiAction::Balloon { action: BalloonAction::CropAtPanel }).unwrap();
            lay_out(&mut s);
        }
        let mut grown = 0;
        while look(&s).2 {
            assert_eq!(look(&s).0, range);
            assert!(look(&s).1 <= 3.);
            grown += 1;
            assert!(grown < 40, "the words fill the balloon");
            type_more(&mut s, layer, item);
        }
        assert!(grown > 1);
        type_more(&mut s, layer, item);
        assert_eq!(look(&s), (range, 3., false), "cropped {cropped}");
    }
}

#[test]
fn a_refused_balloon_edit_says_so_and_leaves_the_drawing_as_it_was() {
    use super::text_layout_queue::{BalloonPendingEdit, TextChange, TextEditMode};
    for mode in [TextEditMode::Preview, TextEditMode::Commit] {
        let (mut s, layer, [balloon, _]) = balloons_on_one_layer();
        drag_canvas(&mut s, 100, [1500., 700.], [1000., 640.]);
        let (before, steps) = (s.engine.document().scene().vector_layer(layer).unwrap().clone(), s.engine.undo_len());
        let hull = before.path_item(balloon).unwrap().geometry.hull();
        let clip = layer_core::authored::vector::PathGeometry::new(vec![closed_rect_subpath([hull[0], hull[1], 0.8 * (hull[2] - hull[0]), hull[3] - hull[1]])]).unwrap();
        let (_, item, story, _) = saved_texts(&s).remove(0);
        let text = before.text_item(item).unwrap();
        let TextState::Editable { frame, .. } = text.state() else { panic!("editable") };
        let change = |moved: f64| vec![TextChange { item, story: story.clone(), frame: frame.clone(), placement: Affine64([1., 0., 0., 1., moved, 0.]).compose(text.placement), first_baseline: None }];
        s.queue_text_edits(layer, change(5.), TextEditMode::Preview, false).unwrap();
        lay_out(&mut s);
        assert!(*s.engine.document().scene().vector_layer(layer).unwrap() != before, "the words move while they are dragged");
        let edit = BalloonPendingEdit::Clip(balloon, Some((clip, layer_core::authored::vector::FillRule::NonZero)));
        s.queue_text_edits_with_balloon(layer, change(0.), mode, false, Some((edit, before.clone()))).unwrap();
        lay_out(&mut s);
        assert_eq!(s.state.notice.as_ref().map(|notice| notice.text.as_str()), Some("Could not complete this action"), "{mode:?}");
        assert!(s.state.host_error.is_none() && !s.text_edits.has_pending());
        assert!(*s.engine.document().scene().vector_layer(layer).unwrap() == before && s.engine.undo_len() == steps, "{mode:?}");
        let more = saved_texts(&s)[0].1;
        type_more(&mut s, layer, more);
        assert_eq!(s.engine.undo_len(), steps + 1);
    }
}

#[test]
fn cut_words_plus_shows_inside_edge_clear_of_handles_for_every_text_kind() {
    use super::text_layout_queue::TextEditMode;
    use layer_core::authored::{
        Affine64,
        text::{BoxSizing, CharStyle, FontDescriptor, Frame, FrameKind, Operand, Padding, ParagraphStyle, Region, Story, WritingMode},
        vector::{FillRule, PathGeometry},
    };
    use layer_render::CursorSegment;

    let long_words = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon phi chi psi omega extra overflow words here";
    let plain_story = |writing: WritingMode| {
        Story::plain(
            long_words,
            FontDescriptor { families: ["Comic Neue".into()].into(), ..Default::default() },
            CharStyle { size: Some(24.0), ..CharStyle::new(0) },
            ParagraphStyle::default(),
            writing,
        ).unwrap()
    };
    let result_of = |t: &layer_core::authored::text::TextItem| match t.state() {
        TextState::Editable { result: Some(r), .. } => r.clone(),
        _ => panic!("expected laid-out editable text"),
    };
    let find_pluses = |segs: &[CursorSegment]| -> Vec<[f32; 2]> {
        let arms: Vec<([f32; 2], [f32; 2])> = segs.iter().filter(|s| s.marker == 1.0).filter_map(|s| {
            let dx = s.to[0] - s.from[0];
            let dy = s.to[1] - s.from[1];
            let len = dx.hypot(dy);
            ((len - 8.0).abs() < 1.5).then_some(([(s.from[0] + s.to[0]) * 0.5, (s.from[1] + s.to[1]) * 0.5], [dx / len, dy / len]))
        }).collect();
        let mut used = vec![false; arms.len()];
        let mut centers = Vec::new();
        for i in 0..arms.len() {
            if used[i] { continue; }
            for j in (i + 1)..arms.len() {
                if used[j] { continue; }
                let d = (arms[i].0[0] - arms[j].0[0]).hypot(arms[i].0[1] - arms[j].0[1]);
                let dot = (arms[i].1[0] * arms[j].1[0] + arms[i].1[1] * arms[j].1[1]).abs();
                if d < 0.75 && dot < 0.35 {
                    used[i] = true;
                    used[j] = true;
                    centers.push(arms[i].0);
                    break;
                }
            }
        }
        centers
    };
    let inspect = |s: &UiSession<Recorder>, label: &str, expected: usize| -> Vec<[f32; 2]> {
        let mut all = Vec::new();
        s.append_layer_overlay(&mut all);
        let pluses = find_pluses(&all);
        assert_eq!(pluses.len(), expected, "{label}: expected {expected} plus(es), got {pluses:?}");
        let handles: Vec<[f32; 2]> = all.iter()
            .filter(|seg| seg.marker == 2.0 || seg.marker == 5.0)
            .map(|seg| [(seg.from[0] + seg.to[0]) * 0.5, (seg.from[1] + seg.to[1]) * 0.5])
            .collect();
        for &p in &pluses {
            for &h in &handles {
                let d = (p[0] - h[0]).hypot(p[1] - h[1]);
                assert!(d >= 10.0, "{label}: plus {p:?} too close ({d:.2} pt) to handle {h:?}");
            }
        }
        pluses
    };
    let assert_same = |a: [f32; 2], b: [f32; 2], label: &str| {
        let d = (a[0] - b[0]).hypot(a[1] - b[1]);
        assert!(d < 1.0, "{label}: plus jumped by {d:.2} pt ({a:?} vs {b:?})");
    };
    let to_logical = |s: &UiSession<Recorder>, p: [f64; 2]| -> [f32; 2] {
        let map = s.document_to_logical();
        map(layer_core::Point { x: p[0] as f32, y: p[1] as f32 })
    };

    for vertical in [false, true] {
        let tag = if vertical { "vert" } else { "horiz" };
        let writing = if vertical { WritingMode::VerticalRl } else { WritingMode::HorizontalTb };

        let mut s = typing_session();
        invoke(&mut s, CommandId::Balloon);
        let (a, m, b) = (surface_at(&s, [220., 220.]), surface_at(&s, [340., 300.]), surface_at(&s, [460., 380.]));
        press(&mut s, 10, &[a, m, b]);
        lay_out(&mut s);
        if vertical {
            text(&mut s, TextAction::Look { look: TextLook::Flow(TextFlow::Vertical) });
        }
        write(&mut s, "Hi");
        text(&mut s, TextAction::Done);
        invoke(&mut s, CommandId::Move);
        let (layer, balloon, tid) = {
            let (l, pid, _) = balloon_paths(&s).remove(0);
            let obj = s.engine.document().scene().vector_layer(l).unwrap();
            (l, pid, super::text_balloon::linked_text_for_body(obj, pid, 1).unwrap())
        };
        s.select_vector_items(layer, [balloon].into()).unwrap();
        s.dispatch(UiAction::Balloon { action: BalloonAction::SetFit { mode: BalloonFitChoice::Keep } }).unwrap();
        lay_out(&mut s);
        assert!(inspect(&s, &format!("{tag} fitted balloon"), 0).is_empty());

        text(&mut s, TextAction::Edit);
        write(&mut s, long_words);
        let open_balloon_plus = inspect(&s, &format!("{tag} open linked balloon"), 1)[0];
        let body_frame = s.engine.document().scene().vector_layer(layer).unwrap().path_item(balloon).unwrap().balloon.as_ref().unwrap().body(1).unwrap().frame;
        let offset = s.engine.document().scene().occurrence_offset64(layer);
        let edge_doc = if vertical {
            [body_frame[0] + offset[0], body_frame[1] + body_frame[3] * 0.5 + offset[1]]
        } else {
            [body_frame[0] + body_frame[2] * 0.5 + offset[0], body_frame[1] + body_frame[3] + offset[1]]
        };
        let edge_pt = to_logical(&s, edge_doc);
        let expected_inset = if vertical { [edge_pt[0] + 14.0, edge_pt[1]] } else { [edge_pt[0], edge_pt[1] - 14.0] };
        assert_same(open_balloon_plus, expected_inset, &format!("{tag} balloon inset 14pt"));
        text(&mut s, TextAction::Done);
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(layer, [balloon].into()).unwrap();
        let sel_balloon_plus = inspect(&s, &format!("{tag} selected linked balloon"), 1)[0];
        assert_same(open_balloon_plus, sel_balloon_plus, &format!("{tag} balloon open vs selected"));

        let edge_hit = [body_frame[0] + body_frame[2] + offset[0], body_frame[1] + body_frame[3] * 0.5 + offset[1]];
        invoke(&mut s, CommandId::Eraser);
        invoke(&mut s, CommandId::EraseTouchedPart);
        let pts = [-18., 0., 18.].map(|dx| surface_at(&s, [edge_hit[0] + dx, edge_hit[1]]));
        press(&mut s, 60, &pts);
        lay_out(&mut s);
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(layer, [tid].into()).unwrap();
        assert!(s.engine.document().scene().vector_layer(layer).unwrap().text_item(tid).unwrap().links.is_empty(), "{tag}: outline erase unlinks text into own area");
        let own_sel_plus = inspect(&s, &format!("{tag} selected own-area after erase"), 1)[0];
        text(&mut s, TextAction::Edit);
        let own_open_plus = inspect(&s, &format!("{tag} open own-area after erase"), 1)[0];
        assert_same(own_open_plus, own_sel_plus, &format!("{tag} own-area open vs selected"));
        text(&mut s, TextAction::Done);

        let mut bs = typing_session();
        invoke(&mut bs, CommandId::Text);
        let (p0, p1) = (surface_at(&bs, [200., 200.]), surface_at(&bs, [420., 300.]));
        press(&mut bs, 10, &[p0, p1]);
        lay_out(&mut bs);
        if vertical {
            text(&mut bs, TextAction::Look { look: TextLook::Flow(TextFlow::Vertical) });
        }
        write(&mut bs, long_words);
        text(&mut bs, TextAction::Done);
        let (blayer, bitem) = {
            let obj_l = bs.engine.document().working.occurrence.unwrap();
            let obj = bs.engine.document().scene().vector_layer(obj_l).unwrap();
            let id = obj.records().find_map(|(_, r)| r.text().map(|t| t.id)).unwrap();
            (obj_l, id)
        };
        invoke(&mut bs, CommandId::Move);
        bs.select_vector_items(blayer, [bitem].into()).unwrap();
        let set_fixed_box = |s: &mut UiSession<Recorder>, l: OccurrenceHandle, id: ItemId, size: [f64; 2], placement: Affine64| {
            let obj = s.engine.document().scene().vector_layer(l).unwrap().clone();
            let t = obj.text_item(id).unwrap();
            let TextState::Editable { story, frame, result } = t.state() else { panic!() };
            let next_frame = Frame { kind: FrameKind::Box, size: Some(size), sizing: Some(BoxSizing::Fixed), ..(**frame).clone() };
            let next_obj = obj.replace_text(id, story, &next_frame, result.as_ref().unwrap(), &[], placement).unwrap();
            s.layer_edit(s.engine.document().vector_object_edit(l, next_obj).unwrap()).unwrap();
            s.queue_text_edit((l, id), (**story).clone(), Arc::new(next_frame), placement, TextEditMode::Commit, false).unwrap();
            lay_out(s);
        };
        let orig_place = bs.engine.document().scene().vector_layer(blayer).unwrap().text_item(bitem).unwrap().placement;
        set_fixed_box(&mut bs, blayer, bitem, [180., 90.], orig_place);
        bs.select_vector_items(blayer, [bitem].into()).unwrap();
        let box_sel_plus = inspect(&bs, &format!("{tag} selected fixed box"), 1)[0];
        text(&mut bs, TextAction::Edit);
        let box_open_plus = inspect(&bs, &format!("{tag} open fixed box"), 1)[0];
        assert_same(box_open_plus, box_sel_plus, &format!("{tag} fixed box open vs selected"));
        text(&mut bs, TextAction::Done);

        let (sin_t, cos_t) = (35.0_f64.to_radians()).sin_cos();
        let turned = Affine64([cos_t, sin_t, -sin_t, cos_t, orig_place.0[4], orig_place.0[5]]);
        set_fixed_box(&mut bs, blayer, bitem, [180., 90.], turned);
        invoke(&mut bs, CommandId::Move);
        bs.select_vector_items(blayer, [bitem].into()).unwrap();
        let turned_sel_plus = inspect(&bs, &format!("{tag} selected turned box"), 1)[0];
        text(&mut bs, TextAction::Edit);
        let turned_open_plus = inspect(&bs, &format!("{tag} open turned box"), 1)[0];
        assert_same(turned_open_plus, turned_sel_plus, &format!("{tag} turned box open vs selected"));
        text(&mut bs, TextAction::Done);

        set_fixed_box(&mut bs, blayer, bitem, [180., 90.], orig_place);
        let bent_obj = bs.engine.document().scene().vector_layer(blayer).unwrap().bend_text(bitem, Some((1, false, 0.35))).unwrap();
        bs.layer_edit(bs.engine.document().vector_object_edit(blayer, bent_obj).unwrap()).unwrap();
        invoke(&mut bs, CommandId::Move);
        bs.select_vector_items(blayer, [bitem].into()).unwrap();
        let bent_sel_plus = inspect(&bs, &format!("{tag} selected bent box"), 1)[0];
        text(&mut bs, TextAction::Edit);
        let bent_open_plus = inspect(&bs, &format!("{tag} open bent box"), 1)[0];
        assert_same(bent_open_plus, bent_sel_plus, &format!("{tag} bent box open vs selected"));
        text(&mut bs, TextAction::Done);

        let unbent = bs.engine.document().scene().vector_layer(blayer).unwrap().bend_text(bitem, None).unwrap();
        bs.layer_edit(bs.engine.document().vector_object_edit(blayer, unbent).unwrap()).unwrap();
        let story2 = plain_story(writing);
        let col1 = Region { operands: Box::from([Operand::Owned { geometry: Arc::new(PathGeometry::new(vec![closed_rect_subpath([0., 0., 120., 100.])]).unwrap()), rule: FillRule::NonZero, transform: Affine64::default() }]), padding: Padding::Disk(4.) };
        let col2 = Region { operands: Box::from([Operand::Owned { geometry: Arc::new(PathGeometry::new(vec![closed_rect_subpath([180., 0., 120., 100.])]).unwrap()), rule: FillRule::NonZero, transform: Affine64::default() }]), padding: Padding::Disk(4.) };
        let cols_frame = Frame::area(vec![col1, col2]);
        let col_place = Affine64([1., 0., 0., 1., 180., 420.]);
        let res_dummy = result_of(bs.engine.document().scene().vector_layer(blayer).unwrap().text_item(bitem).unwrap());
        let (with_cols, col_id) = bs.engine.document().scene().vector_layer(blayer).unwrap().with_text(&story2, &cols_frame, &res_dummy, &[], col_place).unwrap();
        bs.layer_edit(bs.engine.document().vector_object_edit(blayer, with_cols).unwrap()).unwrap();
        bs.queue_text_edit((blayer, col_id), story2, Arc::new(cols_frame), col_place, TextEditMode::Commit, false).unwrap();
        lay_out(&mut bs);
        invoke(&mut bs, CommandId::Move);
        bs.select_vector_items(blayer, [col_id].into()).unwrap();
        let col_sel_plus = inspect(&bs, &format!("{tag} selected columns"), 1)[0];
        let col2_mid_x = to_logical(&bs, [180. + 180. + 60., 420.])[0];
        assert!((col_sel_plus[0] - col2_mid_x).abs() < 65.0, "{tag} columns plus {col_sel_plus:?} must be on second column near x={col2_mid_x}");
        text(&mut bs, TextAction::Edit);
        let col_open_plus = inspect(&bs, &format!("{tag} open columns"), 1)[0];
        assert_same(col_open_plus, col_sel_plus, &format!("{tag} columns open vs selected"));
        text(&mut bs, TextAction::Done);

        invoke(&mut bs, CommandId::Move);
        bs.select_vector_items(blayer, [bitem, col_id].into()).unwrap();
        inspect(&bs, &format!("{tag} multi-selected texts"), 2);

        let helper_path = add_path_on_layer(&mut bs, blayer, closed_rect_subpath([600., 600., 60., 60.]));
        bs.select_vector_items(blayer, [bitem, helper_path].into()).unwrap();
        invoke(&mut bs, CommandId::GroupObjects);
        let group_id = *bs.selected_vector_items().unwrap().items.iter().next().unwrap();
        assert!(bs.engine.document().scene().vector_layer(blayer).unwrap().is_group(group_id));
        inspect(&bs, &format!("{tag} selected group containing cut text"), 1);
    }

    let mut cs = typing_session();
    invoke(&mut cs, CommandId::NewVectorLayer);
    let clayer = cs.engine.document().working.occurrence.unwrap();
    let curve = Arc::new(PathGeometry::new(vec![layer_core::authored::vector::Subpath::new(
        &[
            layer_core::authored::vector::Anchor::corner([200., 300.]),
            layer_core::authored::vector::Anchor::corner([340., 300.]),
        ],
        false,
    )]).unwrap());
    let cstory = plain_story(WritingMode::HorizontalTb);
    let cframe = Frame::path(curve);
    let dummy = {
        let mut ts = typing_session();
        invoke(&mut ts, CommandId::NewText);
        write(&mut ts, "a");
        let l = ts.engine.document().working.occurrence.unwrap();
        let obj = ts.engine.document().scene().vector_layer(l).unwrap();
        obj.records().find_map(|(_, r)| r.text().map(result_of)).unwrap()
    };
    let (with_curve, cid) = cs.engine.document().scene().vector_layer(clayer).unwrap().with_text(&cstory, &cframe, &dummy, &[], Affine64::default()).unwrap();
    cs.layer_edit(cs.engine.document().vector_object_edit(clayer, with_curve).unwrap()).unwrap();
    cs.queue_text_edit((clayer, cid), cstory, Arc::new(cframe), Affine64::default(), TextEditMode::Commit, false).unwrap();
    lay_out(&mut cs);
    invoke(&mut cs, CommandId::Move);
    cs.select_vector_items(clayer, [cid].into()).unwrap();
    inspect(&cs, "selected curve text", 1);
    text(&mut cs, TextAction::Edit);
    inspect(&cs, "open curve text", 1);
}

#[test]
fn moving_balloons_and_texts_hides_handles_like_plain_shapes() {
    struct OverlayState {
        dashed: Vec<([f32; 2], [f32; 2])>,
        solid: Vec<([f32; 2], [f32; 2])>,
        handles: Vec<[f32; 2]>,
        active: usize,
    }
    let snapshot = |s: &UiSession<Recorder>| -> OverlayState {
        let mut segs = Vec::new();
        s.append_layer_overlay(&mut segs);
        let (mut dashed, mut solid, mut handles, mut active) = (Vec::new(), Vec::new(), Vec::new(), 0);
        for seg in segs {
            if seg.marker == 0.0 {
                dashed.push((seg.from, seg.to));
            } else if seg.marker == 1.0 {
                solid.push((seg.from, seg.to));
            } else if seg.marker == 2.0 || seg.marker == 5.0 {
                handles.push([(seg.from[0] + seg.to[0]) * 0.5, (seg.from[1] + seg.to[1]) * 0.5]);
                if seg.marker == 5.0 { active += 1; }
            }
        }
        OverlayState { dashed, solid, handles, active }
    };
    let bounds_of = |lines: &[([f32; 2], [f32; 2])]| -> [f32; 4] {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for &(a, b) in lines {
            for [x, y] in [a, b] {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
        [x0, y0, x1, y1]
    };
    let to_logical = |s: &UiSession<Recorder>, doc: [f64; 2]| -> [f32; 2] {
        s.document_to_logical()(Point { x: doc[0] as f32, y: doc[1] as f32 })
    };
    let logical_delta = |s: &UiSession<Recorder>, from: [f64; 2], to: [f64; 2]| -> [f32; 2] {
        let (a, b) = (to_logical(s, from), to_logical(s, to));
        [b[0] - a[0], b[1] - a[1]]
    };
    let send_pen = |s: &mut UiSession<Recorder>, at: u64, phase: PenPhase, doc: [f64; 2]| {
        let mut e = event(s, at, phase, 0.5);
        e.surface_position = surface_at(s, doc);
        e.tool = layer_engine::ToolKind::Mouse;
        s.pen(e);
        s.frame(at * 10_000_000, at * 10_000_000).unwrap();
    };
    let send_key = |s: &mut UiSession<Recorder>, key_name: &str, pressed: bool, repeat: bool| {
        s.input(UiInput::Key {
            latin: None,
            key: key_name.into(),
            pressed,
            repeat,
            modifiers: Modifiers::default(),
            editing: false,
            divider: None,
        }).unwrap();
    };
    let same_handles = |a: &[[f32; 2]], b: &[[f32; 2]], [dx, dy]: [f32; 2], label: &str| {
        assert_eq!(a.len(), b.len(), "{label}: handle count {} vs {}", a.len(), b.len());
        let mut sa: Vec<[f32; 2]> = a.iter().map(|&[x, y]| [x + dx, y + dy]).collect();
        let mut sb = b.to_vec();
        let cmp = |p: &[f32; 2], q: &[f32; 2]| p[0].total_cmp(&q[0]).then_with(|| p[1].total_cmp(&q[1]));
        sa.sort_by(cmp);
        sb.sort_by(cmp);
        for (p, q) in sa.iter().zip(&sb) {
            assert!((p[0] - q[0]).hypot(p[1] - q[1]) <= 2.0, "{label}: handle mismatch expected {p:?}, got {q:?}");
        }
    };
    let check_move_drag = |s: &mut UiSession<Recorder>, clock: &mut u64, label: &str, from: [f64; 2], to: [f64; 2], expected_handles: usize| {
        let before = snapshot(s);
        let [dx, dy] = logical_delta(s, from, to);
        let before_frame = s.vector_frame().unwrap();
        let frame_before = bounds_of(&[[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|p| {
            let q = before_frame.unit.map(p);
            (to_logical(s, q), to_logical(s, q))
        }));
        assert_eq!(before.handles.len(), expected_handles, "{label}: before handles");
        let before_doc = s.engine.document().clone();
        let before_undo = s.engine.undo_len();
        let mid = [0.5 * (from[0] + to[0]), 0.5 * (from[1] + to[1])];

        *clock += 10;
        send_pen(s, *clock, PenPhase::Down, from);
        send_pen(s, *clock + 1, PenPhase::Move, mid);
        send_pen(s, *clock + 2, PenPhase::Move, to);
        let during_esc = snapshot(s);
        assert!(during_esc.handles.is_empty(), "{label} (esc): handles must hide while moving, got {}", during_esc.handles.len());
        assert!(during_esc.solid.is_empty(), "{label} (esc): solid overlays must hide while moving, got {}", during_esc.solid.len());
        assert_eq!(during_esc.dashed.len(), 4, "{label} (esc): only one dashed frame while moving");
        let moved_b = bounds_of(&during_esc.dashed);
        assert!(
            ((moved_b[0] - frame_before[0]) - dx).abs() <= 2.0
                && ((moved_b[1] - frame_before[1]) - dy).abs() <= 2.0
                && ((moved_b[2] - frame_before[2]) - dx).abs() <= 2.0
                && ((moved_b[3] - frame_before[3]) - dy).abs() <= 2.0,
            "{label} (esc): moving dashed frame {moved_b:?} vs expected shift ({dx},{dy}) from {frame_before:?}"
        );
        send_key(s, "escape", true, false);
        send_key(s, "escape", false, false);
        let after_esc = snapshot(s);
        same_handles(&before.handles, &after_esc.handles, [0., 0.], &format!("{label} after escape"));
        assert_eq!(s.engine.undo_len(), before_undo, "{label}: escape adds no undo");
        assert!(s.engine.document().artwork == before_doc.artwork, "{label}: escape leaves artwork intact");

        *clock += 20;
        send_pen(s, *clock, PenPhase::Down, from);
        send_pen(s, *clock + 1, PenPhase::Move, mid);
        send_pen(s, *clock + 2, PenPhase::Move, to);
        let during_up = snapshot(s);
        assert!(during_up.handles.is_empty(), "{label} (up): handles must hide while moving");
        assert!(during_up.solid.is_empty(), "{label} (up): solid overlays must hide while moving");
        assert_eq!(during_up.dashed.len(), 4, "{label} (up): only one dashed frame while moving");
        send_pen(s, *clock + 3, PenPhase::Up, to);
        lay_out(s);
        let after_up = snapshot(s);
        same_handles(&before.handles, &after_up.handles, [dx, dy], &format!("{label} after release"));
        assert_eq!(s.engine.undo_len(), before_undo + 1, "{label}: release commits one step");
    };

    let (mut s, layer, [b1, b2]) = balloons_on_one_layer();
    let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
    let shape_id = add_path_on_layer(&mut s, layer, closed_rect_subpath([200. - ox, 900. - oy, 180., 140.]));
    let mut clock = 100u64;

    invoke(&mut s, CommandId::Move);
    s.select_vector_items(layer, [shape_id].into()).unwrap();
    check_move_drag(&mut s, &mut clock, "plain shape / Move", [200., 935.], [300., 995.], 9);
    invoke(&mut s, CommandId::Undo);

    s.select_vector_items(layer, [b1].into()).unwrap();
    check_move_drag(&mut s, &mut clock, "one balloon / Move", [600., 600.], [720., 680.], 10);
    invoke(&mut s, CommandId::Undo);

    invoke(&mut s, CommandId::Balloon);
    invoke(&mut s, CommandId::ScaleRotate);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
    s.select_vector_items(layer, [b1].into()).unwrap();
    check_move_drag(&mut s, &mut clock, "one balloon / Transform", [600., 600.], [700., 660.], 10);
    invoke(&mut s, CommandId::Undo);

    invoke(&mut s, CommandId::Balloon);
    assert!(snapshot(&s).handles.is_empty() && snapshot(&s).dashed.is_empty(), "one balloon / Balloon tool idle shows no move handles");
    let before_draw_count = balloon_paths(&s).len();
    clock += 10;
    send_pen(&mut s, clock, PenPhase::Down, [1100., 1100.]);
    send_pen(&mut s, clock + 1, PenPhase::Move, [1260., 1200.]);
    let during_draw = snapshot(&s);
    assert!(during_draw.handles.is_empty() && !during_draw.dashed.is_empty(), "Balloon tool draw shows outline without handles");
    send_key(&mut s, "escape", true, false);
    send_key(&mut s, "escape", false, false);
    assert!(snapshot(&s).dashed.is_empty() && balloon_paths(&s).len() == before_draw_count, "Balloon tool Escape cancels draw");
    clock += 10;
    send_pen(&mut s, clock, PenPhase::Down, [1100., 1100.]);
    send_pen(&mut s, clock + 1, PenPhase::Move, [1260., 1200.]);
    send_pen(&mut s, clock + 2, PenPhase::Up, [1260., 1200.]);
    lay_out(&mut s);
    assert_eq!(balloon_paths(&s).len(), before_draw_count + 1);
    text(&mut s, TextAction::Done);
    invoke(&mut s, CommandId::Undo);

    invoke(&mut s, CommandId::Move);
    s.select_vector_items(layer, [b1, shape_id].into()).unwrap();
    check_move_drag(&mut s, &mut clock, "balloon + plain shape / Move", [600., 600.], [680., 640.], 9);
    invoke(&mut s, CommandId::Undo);

    s.select_vector_items(layer, [b1, b2].into()).unwrap();
    check_move_drag(&mut s, &mut clock, "two balloons / Move", [600., 600.], [690., 650.], 9);
    invoke(&mut s, CommandId::Undo);

    s.select_vector_items(layer, [b1, shape_id].into()).unwrap();
    invoke(&mut s, CommandId::GroupObjects);
    let group_id = *s.selected_vector_items().unwrap().items.iter().next().unwrap();
    check_move_drag(&mut s, &mut clock, "balloon group / Move", [600., 600.], [670., 630.], 9);
    invoke(&mut s, CommandId::Undo);
    s.select_vector_items(layer, [group_id].into()).unwrap();
    invoke(&mut s, CommandId::EditPoints);
    s.select_vector_items(layer, [b1].into()).unwrap();
    check_move_drag(&mut s, &mut clock, "balloon inside entered group / Move", [600., 600.], [670., 630.], 10);
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Undo);

    s.select_vector_items(layer, [b1].into()).unwrap();
    let before_nudge = snapshot(&s);
    let nudge_undo = s.engine.undo_len();
    let nudge_doc = s.engine.document().clone();
    let step_dx = logical_delta(&s, [0., 0.], [1., 0.])[0];
    let mut prev_x = None::<f32>;
    for step in 1..=5 {
        send_key(&mut s, "arrowright", true, step > 1);
        let snap = snapshot(&s);
        assert!(snap.handles.is_empty(), "arrow nudge step {step}: handles must stay hidden without flicker");
        assert!(snap.solid.is_empty(), "arrow nudge step {step}: solid overlays must stay hidden");
        assert_eq!(snap.dashed.len(), 4, "arrow nudge step {step}: single moving dashed frame");
        let bx = bounds_of(&snap.dashed)[0];
        if let Some(px) = prev_x {
            assert!(((bx - px) - step_dx).abs() <= 0.5, "arrow nudge step {step}: frame advances monotonically ({px} -> {bx})");
        }
        prev_x = Some(bx);
    }
    send_key(&mut s, "escape", true, false);
    send_key(&mut s, "escape", false, false);
    send_key(&mut s, "arrowright", false, false);
    same_handles(&before_nudge.handles, &snapshot(&s).handles, [0., 0.], "arrow nudge after escape");
    assert_eq!(s.engine.undo_len(), nudge_undo);
    assert!(s.engine.document().artwork == nudge_doc.artwork);
    for step in 1..=5 {
        send_key(&mut s, "arrowright", true, step > 1);
        assert!(snapshot(&s).handles.is_empty(), "arrow nudge commit step {step}: handles hidden");
    }
    send_key(&mut s, "arrowright", false, false);
    same_handles(&before_nudge.handles, &snapshot(&s).handles, [step_dx * 5.0, 0.], "arrow nudge after release");
    assert_eq!(s.engine.undo_len(), nudge_undo + 1);
    invoke(&mut s, CommandId::Undo);

    s.select_vector_items(layer, [b1].into()).unwrap();
    let (_, _, b_path, b_to_canvas) = s.selected_single_balloon().unwrap();
    let b_handles = super::text_balloon::balloon_handles(&b_path, 1, b_to_canvas);
    for (tag, kind, shift) in [
        ("corner", super::text_balloon::BalloonHandleKind::Body { body_key: 1, corner: [1, 1] }, [45.0, 35.0]),
        ("side", super::text_balloon::BalloonHandleKind::Body { body_key: 1, corner: [1, 0] }, [45.0, 0.0]),
        ("tail", super::text_balloon::BalloonHandleKind::TailTip { tail_key: b_path.balloon.as_ref().unwrap().tails[0].key }, [45.0, 35.0]),
    ] {
        let start = b_handles.iter().find(|h| h.kind == kind).unwrap().canvas_point;
        let dest = [start[0] + shift[0], start[1] + shift[1]];
        let before_h = snapshot(&s);
        clock += 20;
        send_pen(&mut s, clock, PenPhase::Down, start);
        send_pen(&mut s, clock + 1, PenPhase::Move, dest);
        lay_out(&mut s);
        let during_h = snapshot(&s);
        assert_eq!((during_h.handles.len(), during_h.active), (10, 1), "balloon {tag} handle drag keeps handles visible with active handle");
        assert!(during_h.handles.iter().any(|&p| (p[0] - to_logical(&s, dest)[0]).hypot(p[1] - to_logical(&s, dest)[1]) <= 3.0), "balloon {tag} handle follows pen");
        send_key(&mut s, "escape", true, false);
        send_key(&mut s, "escape", false, false);
        lay_out(&mut s);
        same_handles(&before_h.handles, &snapshot(&s).handles, [0., 0.], &format!("balloon {tag} handle after escape"));
    }

    let mut ts = typing_session_sized(1600, 1200);
    invoke(&mut ts, CommandId::Text);
    drag_text(&mut ts, 10, layer_engine::ToolKind::Mouse, &[[300., 300.], [440., 340.]]);
    write(&mut ts, "Text alone test with enough words to overflow the fixed box height");
    text(&mut ts, TextAction::Done);
    let (tlayer, tid, ..) = saved_texts(&ts).remove(0);
    let (tstory, tplace) = {
        let obj = ts.engine.document().scene().vector_layer(tlayer).unwrap();
        let item = obj.text_item(tid).unwrap();
        let TextState::Editable { story, .. } = item.state() else { panic!() };
        ((**story).clone(), item.placement)
    };
    let fixed_frame = Arc::new(layer_core::authored::text::Frame {
        kind: layer_core::authored::text::FrameKind::Box,
        size: Some([140., 40.]),
        sizing: Some(layer_core::authored::text::BoxSizing::Fixed),
        ..layer_core::authored::text::Frame::point()
    });
    ts.queue_text_edit((tlayer, tid), tstory, fixed_frame, tplace, super::text_layout_queue::TextEditMode::Commit, false).unwrap();
    lay_out(&mut ts);
    invoke(&mut ts, CommandId::Move);
    ts.select_vector_items(tlayer, [tid].into()).unwrap();
    assert_eq!(snapshot(&ts).solid.len(), 3, "overflowing text alone shows rotate stem and cut-off plus when idle");
    let mut tclock = 100u64;
    let tc = ts.vector_frame().unwrap().pivot;
    check_move_drag(&mut ts, &mut tclock, "text alone / Move", tc, [tc[0] + 90., tc[1] + 60.], 9);
    assert_eq!(snapshot(&ts).solid.len(), 3, "cut-off plus returns after release");
    invoke(&mut ts, CommandId::Undo);
    invoke(&mut ts, CommandId::Text);
    assert!(snapshot(&ts).handles.is_empty() && snapshot(&ts).dashed.is_empty(), "text alone / Text tool closed shows no handles");
    text(&mut ts, TextAction::Edit);
    let open_before = snapshot(&ts);
    let open_b = bounds_of(&open_before.dashed);
    let to_doc = |p: [f32; 2]| {
        let sc = ts.surface_scale();
        let d = ts.state.camera.input_transform().map(Point { x: p[0] * sc, y: p[1] * sc });
        [f64::from(d.x), f64::from(d.y)]
    };
    let border_start = to_doc([(open_b[0] + open_b[2]) * 0.5, open_b[1] - 3.0]);
    let border_end = [border_start[0] + 80., border_start[1] + 50.];
    let [bdx, bdy] = logical_delta(&ts, border_start, border_end);
    tclock += 20;
    send_pen(&mut ts, tclock, PenPhase::Down, border_start);
    send_pen(&mut ts, tclock + 1, PenPhase::Move, border_end);
    let open_during = snapshot(&ts);
    let moved_open_b = bounds_of(&open_during.dashed);
    assert!(((moved_open_b[0] - open_b[0]) - bdx).abs() <= 2.0 && ((moved_open_b[1] - open_b[1]) - bdy).abs() <= 2.0, "text alone / Text tool border drag moves frame");
    same_handles(&open_before.handles, &open_during.handles, [bdx, bdy], "text alone / Text tool border drag moves handles along");
    send_pen(&mut ts, tclock + 2, PenPhase::Up, border_end);
    lay_out(&mut ts);
    text(&mut ts, TextAction::Done);

    let mut cs = typing_session_sized(1600, 1200);
    invoke(&mut cs, CommandId::NewVectorLayer);
    let clayer = cs.engine.document().working.occurrence.unwrap();
    let [cox, coy] = cs.engine.document().scene().occurrence_offset64(clayer);
    add_path_on_layer(&mut cs, clayer, Subpath::new(&[Anchor::corner([260. - cox, 400. - coy]), Anchor::corner([900. - cox, 400. - coy])], false));
    invoke(&mut cs, CommandId::Text);
    click_text(&mut cs, 10, [260., 401.]);
    write(&mut cs, "Curve");
    text(&mut cs, TextAction::Done);
    let (clayer, cid, ..) = saved_texts(&cs).remove(0);
    invoke(&mut cs, CommandId::Move);
    cs.select_vector_items(clayer, [cid].into()).unwrap();
    let mut cclock = 100u64;
    let cc = cs.vector_frame().unwrap().pivot;
    assert!(snapshot(&cs).dashed.len() > 4, "text on curve idle shows dashed curve alongside selection frame");
    check_move_drag(&mut cs, &mut cclock, "text on curve / Move", cc, [cc[0] + 100., cc[1] + 70.], 11);
    invoke(&mut cs, CommandId::Undo);
    invoke(&mut cs, CommandId::Text);
    assert!(snapshot(&cs).handles.is_empty() && snapshot(&cs).dashed.is_empty(), "text on curve / Text tool closed shows no handles");
    text(&mut cs, TextAction::Edit);
    let curve_open_before = snapshot(&cs);
    assert_eq!(curve_open_before.handles.len(), 2, "text on curve / Text tool open shows two bracket handles");
    let vb = cs.vector_items_bounds(clayer, &[cid].into()).unwrap();
    let c_start = (-40..80)
        .map(|dy| [f64::from(vb[0]) + 40.0, f64::from(vb[1]) - f64::from(dy)])
        .find(|&cand| {
            let mut h = event(&cs, cclock, PenPhase::Hover, 0.0);
            h.surface_position = surface_at(&cs, cand);
            cs.cursor_input(Some(h));
            cs.text_cursor() == Some(CanvasSystemCursor::Grab)
        })
        .expect("border grab point above curve text");
    cs.cursor_input(None);
    let c_end = [c_start[0] + 70., c_start[1] + 55.];
    let [cdx, cdy] = logical_delta(&cs, c_start, c_end);
    cclock += 20;
    send_pen(&mut cs, cclock, PenPhase::Down, c_start);
    send_pen(&mut cs, cclock + 1, PenPhase::Move, c_end);
    let curve_open_during = snapshot(&cs);
    same_handles(&curve_open_before.handles, &curve_open_during.handles, [cdx, cdy], "text on curve / Text tool border drag moves bracket handles along");
    send_pen(&mut cs, cclock + 2, PenPhase::Up, c_end);
    lay_out(&mut cs);
    text(&mut cs, TextAction::Done);
}

#[test]
fn unlinked_balloon_preview_blocks_save_and_restores_on_failure_and_shutdown() {
    let make_unlinked_rounded = || {
        let mut s = typing_session_sized(900, 600);
        invoke(&mut s, CommandId::Balloon);
        s.dispatch(UiAction::Balloon { action: BalloonAction::SetShape { shape: BalloonShape::Rounded } }).unwrap();
        drag_canvas(&mut s, 10, [180.0, 140.0], [460.0, 280.0]);
        text(&mut s, TextAction::Done);
        let (layer, pid, _) = balloon_paths(&s).remove(0);
        invoke(&mut s, CommandId::Move);
        s.select_vector_items(layer, [pid].into()).unwrap();
        (s, layer, pid)
    };

    let (mut s, layer, _pid) = make_unlinked_rounded();
    let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
    let steps = s.engine.undo_len();
    let tok = occurrence_token(layer);
    s.dispatch(UiAction::Effect {
        action: EffectAction::Gesture {
            phase: ContactPhase::Down,
            action: Box::new(EffectAction::Set { layer: tok, key: "balloon_corner_radius".into(), value: layer_core::EffectValue::Number(42.0) }),
        },
    }).unwrap();
    assert!(s.balloons.prop_preview.is_some());
    assert!(s.require_session_capture().is_err());
    assert!(!s.command(CommandId::SaveDocument).enabled);
    assert!(s.active_drafts().any(|d| d == crate::session::ActiveDraft::BalloonPreview));

    let mut locked = s.engine.document().scene().occurrence(layer).unwrap().clone();
    locked.locked = true;
    let lock_edit = layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, layer, Some(locked)).unwrap());
    s.engine.preview_edit(lock_edit).unwrap();
    assert!(s.dispatch(UiAction::Effect {
        action: EffectAction::Gesture {
            phase: ContactPhase::Up,
            action: Box::new(EffectAction::Set { layer: tok, key: "balloon_corner_radius".into(), value: layer_core::EffectValue::Number(48.0) }),
        },
    }).is_err());
    assert!(s.balloons.prop_preview.is_none());
    assert!(s.require_session_capture().is_ok());
    assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before);
    assert_eq!(s.engine.undo_len(), steps);

    for case in ["failed_release", "shutdown"] {
        let (mut s, layer, pid) = make_unlinked_rounded();
        let before = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let steps = s.engine.undo_len();
        invoke(&mut s, CommandId::EditPoints);
        let curve = s.balloon_body_curve(layer).unwrap();
        let anchor_local = curve.path_item(pid).unwrap().geometry.subpaths()[0].anchor(0).point();
        let [ox, oy] = s.engine.document().scene().occurrence_offset64(layer);
        let anchor = curve.transform().map(anchor_local);
        let start = [anchor[0] + ox, anchor[1] + oy];
        let moved = [start[0] - 40.0, start[1]];
        send_balloon_pen(&mut s, 300, PenPhase::Down, start, 0.5);
        send_balloon_pen(&mut s, 301, PenPhase::Move, moved, 0.5);
        assert!(s.balloons.prop_preview.is_some(), "{case}");
        assert!(s.require_session_capture().is_err(), "{case}");
        assert!(!s.command(CommandId::SaveDocument).enabled, "{case}");
        assert!(s.active_drafts().any(|d| d == crate::session::ActiveDraft::BalloonPreview), "{case}");
        assert_ne!(s.engine.document().scene().vector_layer(layer).unwrap(), &before, "{case}");

        if case == "failed_release" {
            let mut locked = s.engine.document().scene().occurrence(layer).unwrap().clone();
            locked.locked = true;
            let lock_edit = layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, layer, Some(locked)).unwrap());
            s.engine.preview_edit(lock_edit).unwrap();
            let mut up = event(&s, 302, PenPhase::Up, 0.5);
            up.surface_position = surface_at(&s, moved);
            assert!(s.layer_pen(up).is_err());
        } else {
            s.cancel_unfinished().unwrap();
        }
        assert!(!s.vector_points.gesturing(), "{case}");
        assert!(s.balloons.prop_preview.is_none(), "{case}");
        assert!(s.require_session_capture().is_ok(), "{case}");
        assert_eq!(s.engine.document().scene().vector_layer(layer).unwrap(), &before, "{case}");
        assert_eq!(s.engine.undo_len(), steps, "{case}");
    }
}
