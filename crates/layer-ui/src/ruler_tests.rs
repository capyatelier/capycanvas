fn page_session() -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s
}

fn pick_ruler(s: &mut UiSession<Recorder>, kind: RulerKind) {
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind } } }).unwrap();
}

fn guide_drag(s: &mut UiSession<Recorder>, points: &[[f32; 2]]) {
    guide_pen(s, 1, PenPhase::Down, points[0]);
    for &point in &points[1..] { guide_pen(s, 2, PenPhase::Move, point); }
    guide_pen(s, 3, PenPhase::Up, points[points.len() - 1]);
}

fn guides(s: &UiSession<Recorder>) -> Vec<layer_core::Ruler> { s.engine.document().rulers().collect() }

fn selected_symmetry(s: &UiSession<Recorder>) -> layer_core::Symmetry { s.selected_ruler().unwrap().geometry.symmetry().unwrap() }

fn page_middle(s: &UiSession<Recorder>) -> Point {
    let [w, h] = s.engine.document().composition().size;
    Point { x: w as f32 * 0.5, y: h as f32 * 0.5 }
}

fn rests_at(a: f32, b: f32) -> bool { (a - b).abs() < 0.01 }

#[test]
fn choosing_symmetry_places_one_centered_mirror_and_then_selects_it() {
    let mut s = page_session();
    let middle = page_middle(&s);
    pick_ruler(&mut s, RulerKind::Symmetry);
    let placed = guides(&s);
    assert_eq!(placed.len(), 1);
    let guide = selected_symmetry(&s);
    assert_eq!((guide.mode, guide.sections, guide.center), (layer_core::SymmetryMode::Mirror, 2, middle));
    assert!(rests_at(guide.axis.x, 0.), "the mirror line stands upright");

    invoke(&mut s, CommandId::Brush);
    s.rulers.selected = None;
    invoke(&mut s, CommandId::ShowRulers);
    pick_ruler(&mut s, RulerKind::Symmetry);
    assert_eq!(guides(&s), placed, "choosing it again adds nothing");
    assert!(s.rulers.visible && s.rulers.selected == Some(placed[0].id));

    invoke(&mut s, CommandId::Undo);
    assert!(guides(&s).is_empty(), "one undo step");
    invoke(&mut s, CommandId::Brush);
    invoke(&mut s, CommandId::Ruler);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Ruler { kind: RulerKind::Symmetry });
    assert!(guides(&s).is_empty(), "returning to the tool places nothing");
    guide_drag(&mut s, &[[300., 300.], [300., 200.]]);
    assert_eq!(guides(&s).len(), 1, "a drag places one");
    let placed = guides(&s);
    guide_drag(&mut s, &[[600., 300.], [700., 200.]]);
    assert_eq!(guides(&s), placed, "a drag on the empty page leaves the guide alone");
    assert_eq!(s.rulers.selected, Some(placed[0].id));
}

#[test]
fn a_picked_symmetry_tile_places_the_guide_and_a_returned_to_one_does_not() {
    let ruler = ToolbarControl::Command { command: CommandId::Ruler };
    let (mut s, anchors) = phone_tile_session(WorkspacePreset::Illustrator, &[ruler]);
    s.dispatch(UiAction::ChooseToolVariant { anchor: anchors[0], variant: ToolVariant::Ruler { kind: RulerKind::Symmetry } }).unwrap();
    assert_eq!(guides(&s).len(), 1);
    invoke(&mut s, CommandId::DeleteRuler);
    invoke(&mut s, CommandId::Brush);
    tap_anchor(&mut s, anchors[0]).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Ruler { kind: RulerKind::Symmetry });
    assert!(guides(&s).is_empty());
    let eyedropper = crate::interaction::Restore::Tool(s.current_tool_choice());
    invoke(&mut s, CommandId::Hand);
    s.restore(eyedropper).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Ruler { kind: RulerKind::Symmetry });
    assert!(guides(&s).is_empty(), "nor does releasing a held tool key");
}

#[test]
fn choosing_symmetry_prefers_a_working_guide() {
    let mut s = page_session();
    let guide = |x, paused| {
        let mut guide = layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::from_drag(RulerKind::Symmetry, Point { x, y: 50. }, Point { x, y: 20. }));
        guide.paused = paused;
        guide
    };
    let [first, second] = [guide(40., true), guide(80., false)];
    s.layer_edit(s.engine.document().ruler_edit(vec![first, second]).unwrap()).unwrap();
    pick_ruler(&mut s, RulerKind::Symmetry);
    assert_eq!(s.rulers.selected, Some(second.id));
    invoke(&mut s, CommandId::PauseRuler);
    assert!(s.command(CommandId::PauseRuler).selected);
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: first.id } }).unwrap();
    pick_ruler(&mut s, RulerKind::Straight);
    pick_ruler(&mut s, RulerKind::Symmetry);
    assert_eq!(s.rulers.selected, Some(first.id), "else the one selected last");
    assert!(guides(&s).iter().all(|g| g.paused), "selecting never resumes");
}

#[test]
fn a_new_symmetry_guide_never_hides_an_earlier_one() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let angles = |s: &UiSession<Recorder>| guides(s).iter().map(|g| (f64::from(g.geometry.angle().unwrap()).to_degrees() * 2.).round().rem_euclid(360.) / 2.).collect::<Vec<_>>();
    for _ in 0..4 { invoke(&mut s, CommandId::NewSymmetryRuler); }
    assert_eq!(angles(&s), [90., 0., 45., 135., 22.5], "each new line takes the middle of the widest free angle");
    for sections in [2, 4, 6, 16] {
        let mut s = page_session();
        pick_ruler(&mut s, RulerKind::Symmetry);
        s.dispatch(UiAction::Ruler { action: RulerAction::Symmetry { mode: layer_core::SymmetryMode::Mirror, sections } }).unwrap();
        invoke(&mut s, CommandId::NewSymmetryRuler);
        let clear = 180. / f64::from(sections);
        let apart = (angles(&s)[1] - 90.).rem_euclid(clear * 2.);
        assert!((apart - clear).abs() < 0.5, "×{sections} already draws a line at {}°", angles(&s)[1]);
    }
}

#[test]
fn a_working_mirror_line_shows_over_a_paused_one() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let working = guides(&s)[0];
    let over = layer_core::Ruler { paused: true, ..layer_core::Ruler::new(layer_core::authored::PortableId::random(), working.geometry) };
    s.layer_edit(s.engine.document().ruler_edit(vec![working, over]).unwrap()).unwrap();
    invoke(&mut s, CommandId::Brush);
    let mut segments = Vec::new();
    s.append_ruler_overlay(&mut segments);
    let shades: Vec<_> = segments.iter().map(|line| line.distance).collect();
    assert_ne!(shades.first(), shades.last());
    s.layer_edit(s.engine.document().ruler_edit(vec![working]).unwrap()).unwrap();
    segments.clear();
    s.append_ruler_overlay(&mut segments);
    assert_eq!(shades.last(), segments.last().map(|line| &line.distance));
}

#[test]
fn merging_layers_pauses_the_guide_that_gives_way() {
    let mut s = page_session();
    layer(&mut s, LayerAction::NewVector);
    let below = s.engine.document().working.occurrence.unwrap();
    layer(&mut s, LayerAction::NewVector);
    let above = s.engine.document().working.occurrence.unwrap();
    pick_ruler(&mut s, RulerKind::Symmetry);
    invoke(&mut s, CommandId::NewSymmetryRuler);
    let doc = s.engine.document();
    let bound: Vec<_> = guides(&s).into_iter().zip([below, above]).map(|(guide, layer)| layer_core::Ruler { paused: false, layer: doc.artwork.occurrences.id(layer), ..guide }).collect();
    s.layer_edit(doc.ruler_edit(bound.clone()).unwrap()).unwrap();
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    let working = s.working_symmetry();
    assert_eq!(working, bound[1].geometry.symmetry());
    invoke(&mut s, CommandId::MergeDown);
    assert_eq!(guides(&s).iter().map(|g| (g.id, g.paused, g.layer)).collect::<Vec<_>>(), [(bound[0].id, true, bound[0].layer), (bound[1].id, false, bound[0].layer)]);
    assert_eq!(s.working_symmetry(), working, "strokes keep repeating as they did before the merge");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(guides(&s), bound);
}

#[test]
fn a_new_guide_can_be_added_with_the_canvas_bar_hidden() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let offers = |s: &UiSession<Recorder>| s.state.tool_actions.iter().any(|action| action.command == CommandId::NewSymmetryRuler);
    assert!(offers(&s));
    pick_ruler(&mut s, RulerKind::Straight);
    assert!(!offers(&s));
}

#[test]
fn one_symmetry_guide_works_on_a_layer_at_a_time() {
    let mut s = page_session();
    let paused = |s: &UiSession<Recorder>| guides(s).iter().map(|g| g.paused).collect::<Vec<_>>();
    let act = |s: &mut UiSession<Recorder>, action| { s.dispatch(UiAction::Ruler { action }).unwrap(); };
    let active = |s: &UiSession<Recorder>| { let doc = s.engine.document(); doc.artwork.occurrences.id(doc.working.occurrence.unwrap()) };
    pick_ruler(&mut s, RulerKind::Symmetry);
    invoke(&mut s, CommandId::NewSymmetryRuler);
    assert_eq!(paused(&s), [true, false], "a new guide takes over");
    let [first, second] = guides(&s)[..] else { panic!() };
    assert_eq!(s.rulers.selected, Some(second.id));
    invoke(&mut s, CommandId::Undo);
    assert_eq!(paused(&s), [false], "in one undo step");
    invoke(&mut s, CommandId::Redo);
    act(&mut s, RulerAction::Select { guide: first.id });
    assert_eq!(paused(&s), [true, false], "selecting never resumes");
    invoke(&mut s, CommandId::PauseRuler);
    assert_eq!(paused(&s), [false, true], "resuming one pauses the other");
    act(&mut s, RulerAction::Symmetry { mode: layer_core::SymmetryMode::Rotate, sections: 5 });
    assert_eq!(paused(&s), [false, true]);

    let below = active(&s);
    act(&mut s, RulerAction::Layer { layer: below });
    invoke(&mut s, CommandId::AddLayer);
    let ink = active(&s);
    act(&mut s, RulerAction::Select { guide: second.id });
    act(&mut s, RulerAction::Layer { layer: ink });
    invoke(&mut s, CommandId::PauseRuler);
    assert_eq!(paused(&s), [false, false], "guides on separate layers leave each other alone");
    invoke(&mut s, CommandId::Brush);
    assert_eq!(s.working_symmetry().unwrap().sections, 2);
    let mut segments = Vec::new();
    s.append_ruler_overlay(&mut segments);
    let shades: std::collections::BTreeSet<_> = segments.iter().map(|line| line.distance.to_bits()).collect();
    assert_eq!(shades.len(), 2, "only the guide of this layer is colored");
    let owner = s.engine.document().artwork.occurrences.resolve(below.unwrap()).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(owner), mask: false } }).unwrap();
    assert_eq!(s.working_symmetry().unwrap().sections, 5);
    pick_ruler(&mut s, RulerKind::Symmetry);
    assert_eq!(s.rulers.selected, Some(first.id), "Symmetry finds the guide of this layer");
    act(&mut s, RulerAction::Layer { layer: None });
    assert_eq!(paused(&s), [false, true], "reaching every layer takes over from the other");
}

#[test]
fn a_mirror_line_catches_the_page_middle_and_keeps_its_place_on_pickup() {
    let mut s = page_session();
    let middle = page_middle(&s);
    let unit = 1. / s.state.camera.zoom;
    pick_ruler(&mut s, RulerKind::Symmetry);
    let along = middle.y * 0.2;
    guide_drag(&mut s, &[[middle.x, along], [middle.x + 60. * unit, along]]);
    let moved = selected_symmetry(&s).center;
    assert!(rests_at(moved.x, middle.x + 60. * unit) && rests_at(moved.y, middle.y), "{moved:?}");
    let grab = moved.x + 5. * unit;
    guide_drag(&mut s, &[[grab, along], [grab - 57. * unit, along + 30. * unit]]);
    let caught = selected_symmetry(&s).center;
    assert!(rests_at(caught.x, middle.x), "within reach it rests on the middle: {caught:?}");
    assert!(rests_at(caught.y, middle.y + 30. * unit), "and slides freely along its line");
    let before = guides(&s);
    guide_drag(&mut s, &[[middle.x + 3. * unit, along], [middle.x + 5. * unit, along]]);
    assert_eq!(guides(&s), before, "a tap moves nothing");
}

#[test]
fn turning_a_guide_catches_every_eighth_turn_and_shift_is_exact() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let angle = |s: &UiSession<Recorder>| { let a = selected_symmetry(s).axis; a.y.atan2(a.x).to_degrees().rem_euclid(180.) };
    let turn = |s: &mut UiSession<Recorder>, degrees: f32| {
        let (center, end) = s.selected_ruler().unwrap().geometry.handles();
        let end = end.unwrap();
        let length = (end.x - center.x).hypot(end.y - center.y);
        let to = degrees.to_radians();
        guide_drag(s, &[[end.x, end.y], [center.x + length * to.cos(), center.y + length * to.sin()]]);
    };
    turn(&mut s, -88.);
    assert!(rests_at(angle(&s), 90.), "{}", angle(&s));
    turn(&mut s, -70.);
    assert!(rests_at(angle(&s), 110.), "{}", angle(&s));
    turn(&mut s, -46.);
    assert!(rests_at(angle(&s), 135.), "{}", angle(&s));
    s.dispatch(UiAction::SetToolSetting { id: "ruler_angle".into(), value: 92f32.to_radians() }).unwrap();
    assert!(rests_at(angle(&s), 92.), "a typed angle is exact: {}", angle(&s));
    let typed = guides(&s);
    let end = typed[0].geometry.handles().1.unwrap();
    guide_drag(&mut s, &[[end.x, end.y], [end.x + 0.5, end.y]]);
    assert_eq!(guides(&s), typed, "a tap keeps it");
    key(&mut s, "Shift_L", true, false, false);
    turn(&mut s, -80.);
    key(&mut s, "Shift_L", false, false, false);
    assert!(rests_at(angle(&s) % 15., 0.) || rests_at(angle(&s) % 15., 15.), "{}", angle(&s));
}

#[test]
fn repeated_taps_reach_every_guide_under_the_pointer() {
    let mut s = page_session();
    let guides_here: Vec<_> = [([20., 100.], [180., 100.]), ([100., 20.], [100., 180.]), ([20., 20.], [180., 180.])].map(|([ax, ay], [bx, by])| {
        layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::Straight { start: Point { x: ax, y: ay }, end: Point { x: bx, y: by }, parallel: false })
    }).into();
    s.layer_edit(s.engine.document().ruler_edit(guides_here.clone()).unwrap()).unwrap();
    invoke(&mut s, CommandId::Ruler);
    let mut seen = Vec::new();
    for _ in 0..4 {
        guide_drag(&mut s, &[[100., 100.], [100., 100.]]);
        seen.push(s.rulers.selected.unwrap());
    }
    assert_eq!(seen[3], seen[0]);
    seen.truncate(3);
    assert!(guides_here.iter().all(|g| seen.contains(&g.id)));
    assert_eq!(guides(&s), guides_here);
}

#[test]
fn a_tapped_guide_is_the_one_the_tool_shows_and_its_commands_change() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let middle = page_middle(&s);
    let mut stacked = guides(&s);
    stacked.push(layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::Radial { center: middle }));
    stacked.push(layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::Straight {
        start: Point { x: 20., y: middle.y }, end: Point { x: 500., y: middle.y }, parallel: false,
    }));
    s.layer_edit(s.engine.document().ruler_edit(stacked.clone()).unwrap()).unwrap();
    let mut paused = Vec::new();
    for _ in 0..3 {
        guide_drag(&mut s, &[[middle.x, middle.y]; 2]);
        let kind = s.selected_ruler().unwrap().geometry.kind();
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Ruler { kind });
        assert!(s.state.tool_set.subtools.iter().any(|item| item.selected && item.action == UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind } } }));
        invoke(&mut s, CommandId::PauseRuler);
        paused.push(kind);
        assert!(guides(&s).iter().all(|r| r.paused == paused.contains(&r.geometry.kind())), "{paused:?}");
    }
    assert!(guides(&s).iter().all(|r| r.paused), "three taps reach all three");

    let held = s.selected_ruler().unwrap().geometry.kind();
    pick_ruler(&mut s, held);
    assert!(s.selected_ruler().is_some(), "the same row keeps its guide");
    pick_ruler(&mut s, RulerKind::Ellipse);
    assert!(s.selected_ruler().is_none() && !s.command(CommandId::DeleteRuler).enabled, "another row lets go of it");
}

#[test]
fn a_press_takes_the_nearer_handle_and_only_the_line_that_shows() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let middle = page_middle(&s);
    let reach = rulers::HIT_DISTANCE * s.ruler_unit();
    let id = guides(&s)[0].id;
    let place = |s: &mut UiSession<Recorder>, end: Point| {
        let geometry = layer_core::RulerGeometry::from_drag(RulerKind::Symmetry, middle, end);
        s.layer_edit(s.engine.document().ruler_edit(vec![layer_core::Ruler::new(id, geometry)]).unwrap()).unwrap();
    };
    let drag = |s: &mut UiSession<Recorder>, from: Point, to: Point| {
        guide_drag(s, &[[from.x, from.y], [to.x, to.y]]);
    };
    place(&mut s, Point { x: middle.x, y: middle.y - reach * 0.8 });
    drag(&mut s, Point { x: middle.x, y: middle.y - reach * 0.8 }, Point { x: middle.x + 200., y: middle.y });
    let turned = selected_symmetry(&s);
    assert_eq!(turned.center, middle, "the turn square stays apart from the center");
    assert!(turned.axis.x.abs() > 0.9);

    let dots = [0., reach * 0.8].map(|x| layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::Radial { center: Point { x: middle.x + x, y: middle.y } }));
    s.layer_edit(s.engine.document().ruler_edit(dots.to_vec()).unwrap()).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: dots[0].id } }).unwrap();
    let press = dots[1].geometry.center().unwrap();
    drag(&mut s, press, Point { x: press.x + 200., y: press.y + 100. });
    assert_eq!(guides(&s)[0], dots[0], "the dot under the pointer moves, not the picked one beside it");
    assert_ne!(guides(&s)[1], dots[1]);
    for (gap, moves) in [(1.6, 1), (0.2, 0)] {
        let pair = [dots[0], layer_core::Ruler { geometry: layer_core::RulerGeometry::Radial { center: Point { x: middle.x + reach * gap, y: middle.y } }, ..dots[1] }];
        s.layer_edit(s.engine.document().ruler_edit(pair.to_vec()).unwrap()).unwrap();
        s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: dots[0].id } }).unwrap();
        let press = Point { x: middle.x + reach * gap * 0.55, y: middle.y };
        drag(&mut s, press, Point { x: press.x + 200., y: press.y + 100. });
        let after = guides(&s);
        assert!(after[moves] != pair[moves] && after[1 - moves] == pair[1 - moves], "only overlapping handles favor the picked guide");
    }

    pick_ruler(&mut s, RulerKind::Symmetry);
    place(&mut s, Point { x: middle.x + 100., y: middle.y - 100. });
    let before = guides(&s);
    let above = Point { x: middle.x + middle.y + 60., y: -60. };
    assert!(before[0].geometry.distance(above) < 0.01);
    drag(&mut s, above, Point { x: above.x + 80., y: above.y + 30. });
    assert_eq!(guides(&s), before, "the line ends at the page edge");
}

#[test]
fn one_angle_drag_is_one_undo_step_and_a_canceled_one_is_none() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let placed = guides(&s);
    let angle = |s: &UiSession<Recorder>| s.ruler_controls().iter().find(|c| c.id == "ruler_angle").unwrap().value;
    let started = angle(&s);
    let slide = |s: &mut UiSession<Recorder>, gesture_id, phase, value| {
        s.dispatch(UiAction::ToolSettingContact { id: "ruler_angle".into(), phase, value, gesture_id }).unwrap();
    };
    for (gesture, end) in [(1, ContactPhase::Up), (2, ContactPhase::Cancel)] {
        slide(&mut s, gesture, ContactPhase::Down, Some(started));
        for value in [1.7, 1.9, 2.1] {
            slide(&mut s, gesture, ContactPhase::Move, Some(value));
            assert!((angle(&s) - value).abs() < 1e-4, "the guide follows the slider");
            assert_eq!(guides(&s), placed, "nothing is saved until release");
        }
        slide(&mut s, gesture, end, (end == ContactPhase::Up).then_some(2.2));
        if end == ContactPhase::Up {
            assert!((angle(&s) - 2.2).abs() < 1e-4 && guides(&s) != placed);
            invoke(&mut s, CommandId::Undo);
        }
        assert_eq!(guides(&s), placed);
        assert!((angle(&s) - started).abs() < 1e-4);
    }

    let half = std::f32::consts::PI;
    for (mode, sections, limit) in [(layer_core::SymmetryMode::Mirror, 4, half), (layer_core::SymmetryMode::Rotate, 5, 2. * half)] {
        s.dispatch(UiAction::Ruler { action: RulerAction::Symmetry { mode, sections } }).unwrap();
        let shown = angle(&s);
        slide(&mut s, 3, ContactPhase::Down, Some(shown));
        let ends: Vec<_> = [(ContactPhase::Move, limit - 0.01), (ContactPhase::Move, limit), (ContactPhase::Up, limit)].into_iter().map(|(phase, value)| {
            slide(&mut s, 3, phase, Some(value));
            s.selected_ruler().unwrap().geometry.handles().1.unwrap()
        }).collect();
        assert!(ends.windows(2).all(|at| (at[0].x - at[1].x).hypot(at[0].y - at[1].y) < 10.), "{mode:?} turns smoothly up to the end of the slider: {ends:?}");
        slide(&mut s, 4, ContactPhase::Up, Some(limit));
        let turned = guides(&s);
        slide(&mut s, 4, ContactPhase::Up, Some(limit));
        assert_eq!(guides(&s), turned, "{mode:?}: the same angle again changes nothing");
    }

    let turned = guides(&s);
    invoke(&mut s, CommandId::PauseRuler);
    slide(&mut s, 5, ContactPhase::Down, Some(0.));
    slide(&mut s, 5, ContactPhase::Move, Some(1.));
    let paused = guides(&s);
    invoke(&mut s, CommandId::Undo);
    assert!(paused[0].paused && guides(&s) == paused && s.selected_ruler().unwrap() == paused[0], "undo lets go of the slider first");
    let _ = s.dispatch(UiAction::ToolSettingContact { id: "ruler_angle".into(), phase: ContactPhase::Up, value: Some(1.), gesture_id: 5 });
    assert_eq!(guides(&s), paused);
    invoke(&mut s, CommandId::Undo);
    assert!(!guides(&s)[0].paused);

    slide(&mut s, 6, ContactPhase::Down, Some(0.));
    slide(&mut s, 6, ContactPhase::Move, Some(1.));
    invoke(&mut s, CommandId::DeleteRuler);
    let mut drawn = Vec::new();
    s.append_ruler_overlay(&mut drawn);
    assert!(drawn.is_empty() && s.rulers.preview.is_none(), "a deleted guide leaves the canvas at once");
    let _ = s.dispatch(UiAction::ToolSettingContact { id: "ruler_angle".into(), phase: ContactPhase::Up, value: Some(1.), gesture_id: 6 });
    assert!(guides(&s).is_empty());
    invoke(&mut s, CommandId::Undo);
    assert_eq!(guides(&s), turned);
}

#[test]
fn ruler_settings_reach_any_saved_guide() {
    let mut s = page_session();
    let saved = |s: &UiSession<Recorder>| s.state.tool_settings_panel().rows.into_iter().find_map(|row| match row {
        ToolPanelRow::Option(ToolOption::Choice { id: "ruler-guide", items, .. }, _) => Some(items),
        _ => None,
    });
    invoke(&mut s, CommandId::Ruler);
    assert!(saved(&s).is_none(), "nothing to choose yet");
    let radial = |x: f32| layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::Radial { center: Point { x, y: -5000. } });
    let rulers = vec![radial(0.), radial(100.)];
    s.layer_edit(s.engine.document().ruler_edit(rulers.clone()).unwrap()).unwrap();
    invoke(&mut s, CommandId::Ruler);
    assert!(s.selected_ruler().is_none(), "returning to the tool picks nothing");
    pick_ruler(&mut s, RulerKind::Radial);
    assert_eq!(s.selected_ruler().unwrap().id, rulers[1].id, "a row brings back its newest guide");
    let bar = s.state.canvas_bar.clone().unwrap();
    let menu = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap().sections.concat();
    let others = &menu.iter().find(|item| item.label == "Guide").unwrap().sections[0];
    s.dispatch(others[0].action.clone().unwrap()).unwrap();
    assert_eq!(s.selected_ruler().unwrap().id, rulers[0].id, "the guide bar's menu reaches the others");
    pick_ruler(&mut s, RulerKind::Straight);
    let items = saved(&s).unwrap();
    assert_eq!(items.iter().map(|i| i.label.as_ref()).collect::<Vec<_>>(), ["Radial 1", "Radial 2"]);
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: rulers[0].id } }).unwrap();
    invoke(&mut s, CommandId::PauseRuler);
    assert_eq!(saved(&s).unwrap()[0].label.as_ref(), "Paused · Radial 1", "a narrow field shows why it rests");
    invoke(&mut s, CommandId::Undo);
    pick_ruler(&mut s, RulerKind::Straight);
    assert!(s.state.settings_bar_items().unwrap().1.iter().any(|entry| entry.id == "ruler-guide" && entry.visible && entry.item.is_some()), "the fixed bar offers it");
    invoke(&mut s, CommandId::ShowRulers);
    s.dispatch(items[1].action.clone()).unwrap();
    assert!(s.rulers.visible, "a chosen guide shows");
    assert_eq!(s.selected_ruler().unwrap().id, rulers[1].id);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Ruler { kind: RulerKind::Radial });
    assert!(saved(&s).unwrap()[1].selected);
    invoke(&mut s, CommandId::CenterRuler);
    assert_eq!(s.selected_ruler().unwrap().geometry.center(), Some(page_middle(&s)));
    invoke(&mut s, CommandId::DeleteRuler);
    assert_eq!(guides(&s), rulers[..1]);
    s.dispatch(saved(&s).unwrap()[0].action.clone()).unwrap();
    assert!(saved(&s).is_none(), "the only guide is already selected");
}

#[test]
fn a_guide_is_gray_when_it_has_no_effect() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    invoke(&mut s, CommandId::Brush);
    let lines = |s: &UiSession<Recorder>| {
        let mut segments = Vec::new();
        s.append_ruler_overlay(&mut segments);
        segments
    };
    let working = lines(&s);
    assert_eq!(working.len(), 1, "one line and no handles while painting");
    assert!(working[0].marker < 0.);
    invoke(&mut s, CommandId::SnapRulers);
    let off = lines(&s);
    assert_ne!(off[0].distance, working[0].distance);
    invoke(&mut s, CommandId::SnapRulers);
    pick_ruler(&mut s, RulerKind::Symmetry);
    invoke(&mut s, CommandId::PauseRuler);
    invoke(&mut s, CommandId::Brush);
    assert_eq!(lines(&s), off);
    pick_ruler(&mut s, RulerKind::Symmetry);
    invoke(&mut s, CommandId::PauseRuler);
    for (tool, colored) in [
        (LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Fill }, &working),
        (LayerCanvasTool::LassoFill, &working),
        (LayerCanvasTool::Hand, &working),
        (LayerCanvasTool::Region { fill: true, source: RegionSource::Auto }, &working),
        (LayerCanvasTool::Region { fill: false, source: RegionSource::Auto }, &working),
        (LayerCanvasTool::EncloseFill { source: RegionSource::Auto }, &working),
        (LayerCanvasTool::Select, &working),
        (LayerCanvasTool::Selection { kind: SelectionTool::Brush }, &working),
        (LayerCanvasTool::Selection { kind: SelectionTool::Tonal }, &off),
        (LayerCanvasTool::SelectColor { source: RegionSource::Auto }, &off),
        (LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear }, &off),
    ] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool } }).unwrap();
        assert_eq!(&lines(&s), colored, "{tool:?}");
    }
    for (command, colored) in [(CommandId::Eraser, &working), (CommandId::Clone, &off), (CommandId::Liquify, &working), (CommandId::Brush, &working)] {
        invoke(&mut s, command);
        assert_eq!(&lines(&s), colored, "{command:?}");
    }
    invoke(&mut s, CommandId::SnapRulers);
    let guide = guides(&s)[0];
    let straight = layer_core::Ruler { geometry: layer_core::RulerGeometry::from_drag(RulerKind::Straight, guide.geometry.handles().0, guide.geometry.handles().1.unwrap()), ..guide };
    for (ruler, snapping, aligning, colored) in [(straight, false, true, &working), (straight, true, false, &off), (guide, false, true, &off)] {
        s.rulers.snapping = snapping;
        s.layer_edit(s.engine.document().ruler_edit(vec![ruler]).unwrap()).unwrap();
        s.layer_interaction.tool = LayerCanvasTool::Move;
        s.operation.snapping = aligning;
        assert_eq!(lines(&s)[0].distance, colored[0].distance, "objects align to a line by their own switch");
    }
    s.rulers.snapping = true;
    pick_ruler(&mut s, RulerKind::Symmetry);
    invoke(&mut s, CommandId::ShowRulers);
    assert!(lines(&s).is_empty());
    for command in [CommandId::DeleteRuler, CommandId::PauseRuler, CommandId::CenterRuler] {
        assert!(!s.command(command).enabled, "{command:?} leaves a hidden guide alone");
    }
    assert!(!s.command(CommandId::SnapRulers).enabled && s.command(CommandId::SnapRulers).selected, "Snap keeps its setting while guides are hidden");
}

#[test]
fn many_sections_draw_each_boundary_once_and_leave_the_center_open() {
    for sections in 2..=layer_core::MAX_SYMMETRY_SECTIONS {
        for mode in [layer_core::SymmetryMode::Mirror, layer_core::SymmetryMode::Rotate] {
            if !mode.admits(sections) { continue; }
            let center = Point { x: 100., y: 80. };
            let geometry = layer_core::RulerGeometry::Symmetry { center, end: Point { x: 100., y: 20. }, mode, sections };
            let lines = crate::session::rulers::guide_lines(geometry, layer_core::Rect { min: Point::default(), max: Point { x: 200., y: 160. } }, 1., true);
            assert_eq!(lines.len(), if sections == 2 { 1 } else { usize::from(sections) }, "{mode:?} {sections}");
            if sections == 2 { continue; }
            let starts: Vec<_> = lines.iter().map(|l| l[0]).collect();
            for (i, a) in starts.iter().enumerate() {
                for b in &starts[..i] { assert!((a.x - b.x).hypot(a.y - b.y) > 2.9, "{mode:?} {sections}"); }
            }
        }
    }
}

#[test]
fn semicolon_switches_snapping_and_reverses_it_while_drawing() {
    let mut s = page_session();
    let snapping = |s: &UiSession<Recorder>| s.command(CommandId::SnapRulers).selected;
    assert!(snapping(&s));
    key(&mut s, ";", true, false, false);
    key(&mut s, ";", false, false, false);
    assert!(!snapping(&s), "a tap switches");
    key(&mut s, ";", true, false, false);
    key(&mut s, ";", false, false, false);
    assert!(snapping(&s));
    invoke(&mut s, CommandId::Brush);
    key(&mut s, ";", true, false, false);
    assert!(!snapping(&s));
    guide_drag(&mut s, &[[50., 50.], [80., 60.], [120., 70.]]);
    key(&mut s, ";", false, false, false);
    s.frame(1_000_000_000, 1_000_000_000).unwrap();
    s.frame(1_020_000_000, 1_020_000_000).unwrap();
    assert!(snapping(&s), "held through a stroke, it comes back");
}

#[test]
fn a_drawing_that_comes_back_keeps_snap_and_show_guides_as_they_were() {
    use crate::session_recovery::tests::{checkpoint, restore};
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let middle = page_middle(&s).x;
    invoke(&mut s, CommandId::Brush);
    s.frame(9, 9).unwrap();
    let (checkpointed, authored) = (s.engine.checkpoint(), guides(&s));
    let mut stamps = vec![s.session_stamp()];
    for (command, shown, snapping) in [(CommandId::SnapRulers, true, false), (CommandId::ShowRulers, false, false), (CommandId::ShowRulers, true, false),
        (CommandId::SnapRulers, true, true), (CommandId::ShowRulers, false, true)] {
        invoke(&mut s, command);
        assert!(s.session_stamp() != *stamps.last().unwrap(), "the change is saved by itself");
        assert_eq!((s.engine.checkpoint(), guides(&s)), (checkpointed, authored.clone()), "without an edit to undo");
        stamps.push(s.session_stamp());
        let mut back = restore(&checkpoint(&s), true);
        assert_eq!((back.rulers.visible, back.rulers.snapping), (shown, snapping));
        invoke(&mut back, CommandId::Brush);
        back.engine.backend_mut().last_style = None;
        guide_drag(&mut back, &[[middle - 60., 60.], [middle - 50., 70.], [middle - 40., 90.]]);
        back.frame(1_000_000_000, 1_000_000_000).unwrap();
        let painted = back.engine.backend().last_style.as_ref().unwrap();
        assert_eq!(painted.symmetry.is_some(), shown && snapping, "the first stroke mirrors only as it did before");
    }
}

#[test]
fn a_held_semicolon_is_never_the_remembered_setting() {
    let mut s = page_session();
    invoke(&mut s, CommandId::Brush);
    let remembered = |s: &UiSession<Recorder>| !s.session_stamp().state.guides_unsnapped;
    key(&mut s, ";", true, false, false);
    assert!(!s.rulers.snapping && remembered(&s));
    guide_drag(&mut s, &[[50., 50.], [80., 60.], [120., 70.]]);
    key(&mut s, ";", false, false, false);
    assert!(remembered(&s), "nor while the stroke it was held for finishes");
    s.frame(1_000_000_000, 1_000_000_000).unwrap();
    s.frame(1_020_000_000, 1_020_000_000).unwrap();
    key(&mut s, ";", true, false, false);
    key(&mut s, ";", false, false, false);
    assert!(!s.rulers.snapping && !remembered(&s), "a tap is");
}

#[test]
fn the_symmetry_menu_changes_mode_and_sections_in_one_step() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let button = |s: &UiSession<Recorder>| s.state.canvas_bar.as_ref().unwrap().items[1].label.to_string();
    let menu = |s: &UiSession<Recorder>| {
        let bar = s.state.canvas_bar.clone().unwrap();
        s.canvas_bar_choice_menu(bar.context, CanvasBarMenu::Symmetry.id()).unwrap()
    };
    let choose = |s: &mut UiSession<Recorder>, label: &str| {
        let item = menu(s).sections.concat().into_iter().find(|i| i.label == label).unwrap();
        s.dispatch(item.action.unwrap()).unwrap();
        s.frame(9, 9).unwrap();
    };
    let bar = s.state.canvas_bar.clone().unwrap();
    assert_eq!(bar_items(&bar.items).iter().map(|i| i.0).collect::<Vec<_>>(), [CommandId::SnapRulers, CommandId::SearchCommands, CommandId::DeleteRuler]);
    assert_eq!(button(&s), "Mirror ×2");
    let labels = |s: &UiSession<Recorder>| menu(s).sections.iter().map(|section| section.iter().map(|i| i.label.clone()).collect::<Vec<_>>()).collect::<Vec<_>>();
    assert_eq!(labels(&s), [vec!["Mirror", "Rotate"], vec!["×2", "×4", "×6", "×8", "×10", "×12", "×14", "×16"]]);
    choose(&mut s, "Rotate");
    choose(&mut s, "×5");
    assert_eq!(button(&s), "Rotate ×5");
    assert_eq!(labels(&s)[1].len(), 15);
    let rotated = guides(&s);
    choose(&mut s, "Mirror");
    assert_eq!(button(&s), "Mirror ×6", "mirrors come in pairs");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(guides(&s), rotated);
    let ids = |s: &UiSession<Recorder>| s.state.tool_settings.iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(&s)[..2], ["ruler_sections", "ruler_angle"]);
    assert!(s.state.tool_extra.iter().any(|o| matches!(o, ToolOption::Choice { id: "symmetry-mode", items, .. } if items[1].selected)));
    s.dispatch(UiAction::SetToolSetting { id: "ruler_sections".into(), value: 9. }).unwrap();
    assert_eq!(selected_symmetry(&s).sections, 9);
}

#[test]
fn the_guide_bar_offers_what_each_guide_can_do() {
    let mut s = page_session();
    let middle = page_middle(&s);
    let more = |s: &UiSession<Recorder>| {
        let bar = s.state.canvas_bar.clone().unwrap();
        s.canvas_bar_menu(bar.context, bar.items.len()).unwrap().sections.concat().into_iter().map(|i| i.label).collect::<Vec<_>>()
    };
    for (kind, own, rest) in [
        (RulerKind::Straight, vec!["Parallel", "Straighten"], vec!["Pause guide", "Show guides"]),
        (RulerKind::Radial, vec![], vec!["Pause guide", "Center on page", "Show guides"]),
        (RulerKind::Symmetry, vec!["Mirror ×2"], vec!["Pause guide", "Center on page", "Show guides"]),
        (RulerKind::Perspective, vec!["1 point"], vec!["Pause guide", "Center on page", "Show guides"]),
        (RulerKind::Ellipse, vec!["1:1", "Rings"], vec!["Pause guide", "Center on page", "Show guides"]),
    ] {
        pick_ruler(&mut s, kind);
        if !matches!(kind, RulerKind::Symmetry | RulerKind::Perspective) { guide_drag(&mut s, &[[30., 40.], [90., 160.]]); }
        let bar = s.state.canvas_bar.clone().unwrap();
        let labels: Vec<_> = bar.items.iter().map(|i| i.label.as_ref()).filter(|l| !l.is_empty()).collect();
        assert_eq!(labels, own, "{kind:?}");
        assert_eq!(more(&s)[..rest.len()], rest, "{kind:?}");
        assert_eq!(more(&s).iter().any(|label| label == "New symmetry guide"), kind == RulerKind::Symmetry, "{kind:?}: {:?}", more(&s));
        assert_eq!(more(&s).iter().any(|label| label == "New perspective guide"), kind == RulerKind::Perspective, "{kind:?}: {:?}", more(&s));
        assert_eq!(CanvasBarEditorGroup::GuideAngle.offered_in(&s.state), kind != RulerKind::Radial, "{kind:?}");
        assert!(CanvasBarEditorGroup::GuideLook.offered_in(&s.state));
        assert_eq!(s.state.tool_settings.iter().any(|c| c.id == rulers::GUIDE_LINES), kind == RulerKind::Perspective, "{kind:?}");
        assert_eq!(s.command(CommandId::CenterRuler).enabled, s.selected_ruler().unwrap().geometry.center().is_some());
        if kind == RulerKind::Radial {
            invoke(&mut s, CommandId::CenterRuler);
            assert_eq!(s.selected_ruler().unwrap().geometry.center(), Some(middle));
        }
        invoke(&mut s, CommandId::DeleteRuler);
    }
}

#[test]
fn delete_never_lands_where_snap_was() {
    for viewport in [[1600, 1000], [1024, 768]] {
        let mut s = sketch_session();
        s.set_viewport(viewport.map(|v| v as f32), viewport).unwrap();
        invoke(&mut s, CommandId::Ruler);
        let snap = |bar: &CanvasBarView, layout: CanvasBarLayout, id: CommandId| {
            let index = bar.items.iter().position(|i| matches!(&i.option, ToolOption::Action { state, .. } if state.id == id))?;
            let x = layout.bounds.x + 6. + 44. * index as f32;
            Some([x, x + 40.])
        };
        let idle = s.state.settings_bar.clone().unwrap();
        let idle_layout = measured_bar_layout_in(&mut s, CanvasBarSlot::Settings, measure(&idle, 40.)).unwrap();
        for kind in [RulerKind::Straight, RulerKind::Radial, RulerKind::Symmetry, RulerKind::Perspective, RulerKind::Ellipse] {
            pick_ruler(&mut s, kind);
            if !matches!(kind, RulerKind::Symmetry | RulerKind::Perspective) { guide_drag(&mut s, &[[30., 40.], [90., 160.]]); }
            let bar = s.state.canvas_bar.clone().unwrap();
            let layout = measured_bar_layout(&mut s, CanvasBarMeasure { completion: Vec::new(), ..measure(&bar, 40.) }).unwrap();
            let was = snap(&idle, idle_layout, CommandId::SnapRulers).unwrap();
            let delete = snap(&bar, layout, CommandId::DeleteRuler).unwrap();
            assert!(delete[0] >= was[1] || delete[1] <= was[0], "{viewport:?} {kind:?}: {delete:?} over {was:?}");
            invoke(&mut s, CommandId::DeleteRuler);
        }
    }
}

#[test]
fn a_finger_grabs_guides_while_a_pen_does_the_drawing() {
    let mut s = page_session();
    s.state.settings.finger_drawing = FingerDrawing::Auto;
    s.state.settings.pen_seen = true;
    pick_ruler(&mut s, RulerKind::Symmetry);
    let middle = page_middle(&s);
    let (_, turn) = s.selected_ruler().unwrap().geometry.handles();
    let on_line = Point { x: middle.x, y: middle.y + 300. };
    let away = Point { x: middle.x + 400., y: middle.y + 300. };
    let grabs = |s: &mut UiSession<Recorder>, p: Point| {
        let at = on_surface(s, p);
        let mut touch = |phase, time_ns| s.input(UiInput::Pointer {
            id: 7, phase, kind: PointerKind::Touch, button: PointerButton::Primary, position: [at.x, at.y], time_ns,
        }).unwrap();
        let down = touch(ContactPhase::Down, 1);
        touch(ContactPhase::Cancel, 2);
        down.paint
    };
    assert_eq!([middle, turn.unwrap(), on_line, away].map(|p| grabs(&mut s, p)), [true, true, true, false], "Ruler");
    s.state.settings.finger_drawing = FingerDrawing::Off;
    assert_eq!([middle, turn.unwrap(), on_line, away].map(|p| grabs(&mut s, p)), [false, false, false, false], "Off");
    s.state.settings.finger_drawing = FingerDrawing::Auto;
    invoke(&mut s, CommandId::Move);
    assert_eq!([middle, turn.unwrap(), on_line, away].map(|p| grabs(&mut s, p)), [true, true, false, false], "Move");
    invoke(&mut s, CommandId::ShowRulers);
    assert!(!grabs(&mut s, middle), "hidden");
    invoke(&mut s, CommandId::ShowRulers);
    invoke(&mut s, CommandId::Brush);
    assert!(!grabs(&mut s, middle), "Brush");
}

#[test]
fn a_phone_reaches_rulers_from_its_menu_when_the_grid_has_no_button_for_them() {
    let row = |s: &UiSession<Recorder>| s.phone_menu().unwrap().list.sections.concat().into_iter().find(|i| i.label == "Fill, Shape & Text");
    for (preset, offered) in [(WorkspacePreset::Painter, true), (WorkspacePreset::Illustrator, true), (WorkspacePreset::Photographer, false)] {
        let mut s = phone_session_for(Platform::Android, preset, [390, 844]);
        let Some(item) = row(&s) else { assert!(!offered, "{preset:?}"); continue };
        assert!(offered, "{preset:?}");
        s.dispatch(item.action.unwrap()).unwrap();
        let drawer = s.state.customization.drawer.clone().unwrap();
        assert_eq!(drawer.picker, Some(DrawerPicker::FillAndShape), "{preset:?}");
        s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectDrawerPickerSet { key: DrawerPickerSetKey::Slot { slot: ToolSlotId::Ruler } } }).unwrap();
        assert_eq!(shown_picker(&s).unwrap().3, ["Straight", "Radial", "Symmetry", "Perspective", "Ellipse"], "{preset:?} lists all five rulers");
        let picker = s.state.brush_settings.as_ref().unwrap().drawer_picker.clone().unwrap();
        let symmetry = picker.rows.iter().find(|row| row.item.label.as_ref() == "Symmetry").unwrap();
        s.dispatch(symmetry.item.action.clone()).unwrap();
        assert_eq!(s.selected_ruler().map(|r| r.geometry.kind()), Some(RulerKind::Symmetry), "{preset:?}");
        assert!(s.state.customization.drawer.is_none(), "{preset:?} closes the phone sheet when picking a ruler");
        assert!(s.state.active_phone_sheet().is_none(), "{preset:?} clears active phone sheet");
        assert!(s.state.brush_settings.is_none(), "{preset:?} clears anchored picker view");
    }
}

#[test]
fn picking_a_ruler_closes_drawer_in_sketch_and_on_phone_tiles() {
    let mut sketch = sketch_session();
    sketch.set_viewport([1440., 900.], [1440, 900]).unwrap();
    let fill_id = sketch.state.workspace.layout.header.entries()
        .find(|e| matches!(e.item, HeaderItem::Tool { control: ToolbarControl::ToolSlot { slot: ToolSlotId::Fill } }))
        .unwrap().id;
    sketch.dispatch(UiAction::MeasureHeader { height: 60., items: vec![HeaderItemBounds {
        id: fill_id, bounds: Bounds { x: 800., y: 0., width: 48., height: 48. },
    }], menu: None }).unwrap();
    let anchor = DrawerAnchor::Header { id: fill_id };
    sketch.dispatch(UiAction::ActivateHeaderItem { id: fill_id }).unwrap();
    sketch.dispatch(UiAction::ActivateHeaderItem { id: fill_id }).unwrap();
    assert_eq!(sketch.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::FillAndShape));

    sketch.dispatch(UiAction::ChooseToolVariant { anchor, variant: ToolVariant::Figure { shape: FigureShape::Rectangle } }).unwrap();
    assert!(sketch.state.customization.drawer.is_some(), "picking a shape keeps Sketch drawer open");

    sketch.dispatch(UiAction::ChooseToolVariant { anchor, variant: ToolVariant::Ruler { kind: RulerKind::Straight } }).unwrap();
    assert_eq!(sketch.layer_interaction.tool, LayerCanvasTool::Ruler { kind: RulerKind::Straight });
    assert!(sketch.state.customization.drawer.is_none(), "picking a ruler closes Sketch drawer");
    assert!(sketch.state.brush_settings.is_none(), "Sketch anchored picker clears on ruler pick");

    sketch.dispatch(UiAction::ActivateHeaderItem { id: fill_id }).unwrap();
    assert_eq!(sketch.state.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::FillAndShape));
    sketch.dispatch(UiAction::ChooseToolVariant { anchor, variant: ToolVariant::Ruler { kind: RulerKind::Straight } }).unwrap();
    assert!(sketch.state.customization.drawer.is_none(), "re-picking the same ruler also closes Sketch drawer");

    let ruler_tile = ToolbarControl::ToolSlot { slot: ToolSlotId::Ruler };
    let (mut phone, anchors) = phone_tile_session(WorkspacePreset::Illustrator, &[ruler_tile]);
    let tile_anchor = anchors[0];
    let DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(tile_id) } = tile_anchor else { panic!() };
    phone.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: tile_id } }).unwrap();
    phone.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: tile_id } }).unwrap();
    assert!(phone.state.customization.drawer.is_some(), "phone ruler tile opens its drawer");
    phone.dispatch(UiAction::ChooseToolVariant { anchor: tile_anchor, variant: ToolVariant::Ruler { kind: RulerKind::Radial } }).unwrap();
    assert_eq!(phone.layer_interaction.tool, LayerCanvasTool::Ruler { kind: RulerKind::Radial });
    assert!(phone.state.customization.drawer.is_none(), "picking a ruler closes the phone tile drawer");
    assert!(phone.state.active_phone_sheet().is_none());
}

#[test]
fn search_finds_symmetry_by_the_names_other_apps_use() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    for (text, found) in [("mirror drawing", "Symmetry"), ("drawing guide", "Symmetry"), ("symmetrical ruler", "Symmetry"), ("turn off symmetry", "Pause guide")] {
        invoke(&mut s, CommandId::SearchCommands);
        search_for(&mut s, text);
        let labels: Vec<_> = search_view(&s).results.iter().map(|r| r.label.to_string()).collect();
        assert!(labels.iter().any(|l| l.contains(found)), "{text}: {labels:?}");
        search_action(&mut s, CommandSearchAction::Close);
    }
}

#[test]
fn shapes_and_lasso_fills_keep_the_symmetry_they_started_with() {
    let repeats = |s: &UiSession<Recorder>| {
        let operation = s.engine.backend().pending_operations.last().unwrap().1.clone();
        match operation.kind {
            layer_core::RasterOperationKind::Figure(figure) => figure.symmetry.is_some(),
            _ => operation.coverage.selection.unwrap().copies().count() > 1,
        }
    };
    let corners = [[60., 60.], [120., 60.], [120., 110.], [60., 110.], [60., 62.]];
    for (tool, drag) in [(LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Fill }, &corners[..3]), (LayerCanvasTool::LassoFill, &corners[..])] {
        let mut s = page_session();
        pick_ruler(&mut s, RulerKind::Symmetry);
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool } }).unwrap();
        guide_drag(&mut s, drag);
        assert!(repeats(&s), "{tool:?}");
        guide_pen(&mut s, 1, PenPhase::Down, drag[0]);
        for &point in &drag[1..] { guide_pen(&mut s, 2, PenPhase::Move, point); }
        s.rulers.snapping = false;
        guide_pen(&mut s, 3, PenPhase::Up, drag[drag.len() - 1]);
        assert!(repeats(&s), "{tool:?} keeps its guide");
        guide_drag(&mut s, drag);
        assert!(!repeats(&s), "{tool:?} without snapping");
    }
}

#[test]
fn a_repeated_polygon_keeps_one_winding() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let symmetry = selected_symmetry(&s);
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Polygon, paint: FigurePaint::Fill } } }).unwrap();
    s.layer_interaction.path = vec![Point { x: 60., y: 60. }, Point { x: 140., y: 140. }];
    let figure = s.current_figure().unwrap();
    let path = s.figure_path(&figure, layer_core::authored::vector::ItemId(1)).unwrap();
    let repeated = crate::session::figures::repeated_path(&path, symmetry).unwrap();
    let turns: Vec<bool> = repeated.geometry.subpaths().iter().map(|subpath| {
        let points: Vec<_> = subpath.anchors().map(|a| a.point()).collect();
        points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f64>() > 0.
    }).collect();
    assert_eq!(turns, [turns[0]; 2]);
    let [left, _, right, _] = repeated.geometry.hull();
    assert!((left + right - 2. * f64::from(symmetry.center.x)).abs() < 0.01);
}

#[test]
fn a_guide_can_belong_to_one_layer_or_the_group_around_it() {
    let mut s = page_session();
    let layer = |s: &mut UiSession<Recorder>, action| { s.dispatch(UiAction::Layer { action }).unwrap(); };
    let active = |s: &UiSession<Recorder>| s.engine.document().working.occurrence.unwrap();
    let options = |s: &UiSession<Recorder>| s.state.tool_settings_panel().rows.into_iter().find_map(|row| match row {
        ToolPanelRow::Option(ToolOption::Choice { id: "ruler-layer", items, .. }, _) => Some(items),
        _ => None,
    }).unwrap();
    let labels = |s: &UiSession<Recorder>| options(s).into_iter().map(|i| (i.label.to_string(), i.enabled, i.selected)).collect::<Vec<_>>();
    let below = active(&s);
    invoke(&mut s, CommandId::AddLayer);
    let ink = active(&s);
    layer(&mut s, LayerAction::Rename { id: occurrence_token(ink), name: "Ink".into() });
    pick_ruler(&mut s, RulerKind::Symmetry);
    assert_eq!(labels(&s), [("All layers".into(), true, true), ("Layer · Ink".into(), true, false), ("Group".into(), false, false)]);
    let own = options(&s)[1].action.clone();
    s.dispatch(own).unwrap();
    let mirrors = |s: &mut UiSession<Recorder>| { invoke(s, CommandId::Brush); let on = s.working_symmetry().is_some(); invoke(s, CommandId::Ruler); on };
    assert!(mirrors(&mut s));

    layer(&mut s, LayerAction::GroupSelected);
    let group = active(&s);
    layer(&mut s, LayerAction::Rename { id: occurrence_token(group), name: "Head".into() });
    layer(&mut s, LayerAction::Select { id: occurrence_token(ink), mask: false });
    assert_eq!(labels(&s), [("All layers".into(), true, false), ("Layer · Ink".into(), true, true), ("Group · Head".into(), true, false)]);

    layer(&mut s, LayerAction::Select { id: occurrence_token(below), mask: false });
    assert!(!mirrors(&mut s), "another layer paints one side");
    pick_ruler(&mut s, RulerKind::Symmetry);
    assert_eq!(options(&s)[1].label.as_ref(), "Layer · Ink", "the row says where the guide works");
    assert!(options(&s)[1].selected);
    layer(&mut s, LayerAction::Select { id: occurrence_token(ink), mask: false });
    let around = options(&s)[2].action.clone();
    s.dispatch(around).unwrap();
    assert!(mirrors(&mut s));
    let saved = guides(&s);
    layer(&mut s, LayerAction::Select { id: occurrence_token(group), mask: false });
    invoke(&mut s, CommandId::DeleteLayer);
    assert!(guides(&s).is_empty() && s.selected_ruler().is_none(), "a guide goes with its group");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(guides(&s), saved);
}

#[test]
fn guide_color_opacity_and_thickness_are_kept_for_every_drawing() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let line = |s: &UiSession<Recorder>| { let mut segments = Vec::new(); s.append_ruler_overlay(&mut segments); segments[0] };
    let plain = line(&s);
    let colors = s.state.tool_settings_panel().rows.into_iter().find_map(|row| match row {
        ToolPanelRow::Option(ToolOption::Choice { id: "guide-color", items, .. }, _) => Some(items),
        _ => None,
    }).unwrap();
    assert_eq!(colors.iter().map(|i| i.label.as_ref()).collect::<Vec<_>>(), ["Blue", "Teal", "Green", "Yellow", "Orange", "Red", "Pink", "Purple"]);
    assert!(colors[0].selected);
    let rows = s.state.tool_settings_panel().rows;
    let look: Vec<_> = rows.iter().filter(|row| CanvasBarEditorGroup::GuideLook.matches_row(row)).collect();
    assert_eq!(look.len(), 3, "color, opacity and thickness open together from the bar");
    let place = |id| rows.iter().position(|row| matches!(row, ToolPanelRow::Option(ToolOption::Choice { id: found, .. }, _) | ToolPanelRow::Heading { id: found, .. } if *found == id)).unwrap();
    assert!(place("ruler-layer") < place("guide-color"), "Layers stays with the guide, above Appearance");
    s.dispatch(colors[5].action.clone()).unwrap();
    assert_ne!(line(&s).distance, plain.distance);
    for (id, value, gesture_id) in [("guide_opacity", 0.4, 7), ("guide_thickness", 3., 8)] {
        s.dispatch(UiAction::ToolSettingContact { id: id.into(), phase: ContactPhase::Down, value: None, gesture_id }).unwrap();
        s.dispatch(UiAction::ToolSettingContact { id: id.into(), phase: ContactPhase::Move, value: Some(value), gesture_id }).unwrap();
        s.dispatch(UiAction::ToolSettingContact { id: id.into(), phase: ContactPhase::Up, value: None, gesture_id }).unwrap();
    }
    assert_eq!(line(&s).marker, -3.);
    let saved: Settings = serde_json::from_value(serde_json::to_value(&s.state.settings).unwrap()).unwrap();
    assert_eq!(saved.guide_look, GuideLook { color: crate::ACCENTS[5].1, opacity: 0.4, thickness: 3., ..GuideLook::default() });
    assert!(serde_json::to_value(Settings::default()).unwrap().get("guide_look").is_none());
    let mut broken = serde_json::to_value(&saved).unwrap();
    broken["guide_look"]["opacity"] = 9.into();
    assert!(serde_json::from_value::<Settings>(broken).unwrap().validate().is_err());
}

#[test]
fn a_gray_guide_says_why() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let shown = |s: &UiSession<Recorder>| s.saved_guides().and_then(|option| match option {
        ToolOption::Choice { items, .. } => items.iter().find(|item| item.selected).map(|item| item.label.to_string()),
        _ => None,
    });
    assert_eq!(shown(&s), None, "a guide at work needs no words");
    invoke(&mut s, CommandId::PauseRuler);
    assert_eq!(shown(&s).as_deref(), Some("Paused"), "one guide needs no name");
    invoke(&mut s, CommandId::SnapRulers);
    assert_eq!(shown(&s).as_deref(), Some("Paused"), "with Snap off, resuming still matters");
    invoke(&mut s, CommandId::SnapRulers);
    invoke(&mut s, CommandId::PauseRuler);
    let layer = s.engine.document().artwork.occurrences.id(s.engine.document().working.occurrence.unwrap());
    let name = s.engine.document().scene().occurrence(s.engine.document().working.occurrence.unwrap()).unwrap().name.clone();
    s.dispatch(UiAction::Ruler { action: RulerAction::Layer { layer } }).unwrap();
    assert_eq!(shown(&s), None);
    invoke(&mut s, CommandId::AddLayer);
    let offered = |s: &UiSession<Recorder>| s.state.tool_extra.iter().find_map(|option| match option {
        ToolOption::Choice { id: "ruler-guide", items, .. } => Some(items[0].label.to_string()),
        _ => None,
    });
    assert_eq!(offered(&s), Some(format!("Only on {name}")), "Tool Settings follows the active layer");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(offered(&s), None);
    invoke(&mut s, CommandId::SnapRulers);
    assert_eq!(shown(&s), None, "Snap itself shows that it is off");
}

#[test]
fn a_mirror_line_out_of_view_leaves_a_mark_at_the_edge() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let drawn = |s: &UiSession<Recorder>| { let mut segments = Vec::new(); s.append_ruler_overlay(&mut segments); segments };
    invoke(&mut s, CommandId::Brush);
    assert_eq!(drawn(&s).len(), 1);
    let [x, y, width, height] = s.state.camera.work_area;
    let resting = s.state.camera.translation[0];
    s.state.camera.translation[0] += 2. * (x + width);
    let away = drawn(&s);
    assert_eq!(away.len(), 3, "the line, out of view, and an arrow");
    let look = s.state.settings.guide_look;
    s.state.settings.guide_look.opacity = 0.1;
    let faint = drawn(&s);
    assert_ne!(faint[0].distance, away[0].distance);
    s.state.settings.guide_look.opacity = 0.6;
    assert_eq!(faint[1].distance, drawn(&s)[1].distance, "the arrow never fades with the line");
    s.state.settings.guide_look = look;
    let scale = s.logical_viewport.map_or(1., |v| v[0] / s.state.camera.viewport[0] as f32);
    for arm in &away[1..] {
        assert!((arm.to[0] - ((x + width) * scale - 12.)).abs() < 0.01 && arm.from[0] < arm.to[0], "it points right, toward the line: {arm:?}");
        assert!((arm.to[1] - (y + height * 0.5) * scale).abs() < 0.01);
    }
    let viewport = s.logical_viewport.unwrap();
    let group = s.layout(viewport).groups[0].id;
    let [right, middle] = away[1].to;
    s.dispatch(UiAction::MoveGroup { group, target: DockTarget::Float { position: [right - 60., middle - 20.] }, viewport }).unwrap();
    let panel = s.layout(viewport).groups.into_iter().find(|g| g.id == group && g.floating).unwrap().bounds;
    for arm in &drawn(&s)[1..] {
        assert!(arm.to[0] <= panel.x - 12. && arm.to[0] > panel.x - 24., "it stays clear of a panel over the edge: {arm:?} {panel:?}");
    }
    invoke(&mut s, CommandId::Clone);
    assert_eq!(drawn(&s).len(), 1, "a tool that doesn't mirror has nothing to point out");
    invoke(&mut s, CommandId::Brush);
    invoke(&mut s, CommandId::SnapRulers);
    assert_eq!(drawn(&s).len(), 1);
    s.state.camera.translation[0] = resting;
    invoke(&mut s, CommandId::SnapRulers);
    pick_ruler(&mut s, RulerKind::Radial);
    guide_drag(&mut s, &[[100., 100.]]);
    let beside = drawn(&s).len();
    s.state.camera.translation[0] -= 2. * (x + width);
    let away = drawn(&s);
    assert_eq!(away.len(), beside + 2, "a selected guide out of view is pointed out while it is edited");
    invoke(&mut s, CommandId::PauseRuler);
    let paused = drawn(&s);
    assert_eq!(paused.len(), away.len());
    assert!(paused.iter().zip(&away).filter(|(paused, away)| paused.distance != away.distance).count() >= 2, "and turns gray with its guide");
}

fn mirrored_vector_page() -> (UiSession<Recorder>, OccurrenceHandle, layer_core::Symmetry) {
    let mut s = page_session();
    layer(&mut s, LayerAction::NewVector);
    let target = s.engine.document().working.occurrence.unwrap();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let guide = selected_symmetry(&s);
    (s, target, guide)
}

fn page_drag(s: &mut UiSession<Recorder>, first: u64, points: &[[f64; 2]]) {
    let points: Vec<Point> = points.iter().map(|p| surface_at(s, *p)).collect();
    press(s, first, &points);
}

fn vector_paths_on(s: &UiSession<Recorder>, target: OccurrenceHandle) -> Vec<layer_core::authored::vector::PathItem> {
    s.engine.document().scene().vector_layer(target).unwrap().paths().map(|(_, path)| path.clone()).collect()
}

fn hulls_mirror(paths: &[layer_core::authored::vector::PathItem], guide: layer_core::Symmetry) {
    let hulls: Vec<_> = paths.iter().map(|path| path.geometry.hull()).collect();
    let across = 2. * f64::from(guide.center.x);
    for [left, top, right, bottom] in &hulls {
        let twin = [across - right, *top, across - left, *bottom];
        assert!(hulls.iter().any(|hull| hull.iter().zip(&twin).all(|(a, b)| (a - b).abs() < 0.05)), "{twin:?} in {hulls:?}");
    }
}

#[test]
fn every_vector_tool_draws_separate_mirrored_paths_in_one_step() {
    for expected in [1, 2] {
        for tool in [
            LayerCanvasTool::Paint,
            LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Both },
            LayerCanvasTool::Figure { shape: FigureShape::Polygon, paint: FigurePaint::Fill },
            LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline },
            LayerCanvasTool::LassoFill,
        ] {
            let (mut s, target, guide) = mirrored_vector_page();
            if expected == 1 { invoke(&mut s, CommandId::DeleteRuler); }
            if tool == LayerCanvasTool::Paint { s.select_brush(DefaultBrushPreset::GPen as u32).unwrap(); }
            else { s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool } }).unwrap(); }
            let checkpoint = s.engine.checkpoint();
            let x = f64::from(guide.center.x);
            if matches!(tool, LayerCanvasTool::Figure { shape: FigureShape::Path, .. }) {
                for (i, at) in [[x - 300., 200.], [x - 120., 240.]].into_iter().enumerate() { page_drag(&mut s, 10 + 5 * i as u64, &[at, at]); }
                let previews = s.engine.backend().vector_preview.as_ref().unwrap().paths.len();
                assert_eq!(previews, expected, "{tool:?} previews every copy");
                invoke(&mut s, CommandId::FinishPath);
            } else {
                page_drag(&mut s, 10, &[[x - 300., 200.], [x - 200., 210.], [x - 120., 320.], [x - 260., 400.]]);
            }
            let paths = vector_paths_on(&s, target);
            assert_eq!(paths.len(), expected, "{tool:?}");
            if expected == 2 { hulls_mirror(&paths, guide); }
            if tool != LayerCanvasTool::Paint {
                assert_eq!(s.engine.document().working.vector_items.as_ref().unwrap().items.len(), expected, "{tool:?} selects every copy");
            }
            invoke(&mut s, CommandId::Undo);
            assert_eq!(s.engine.checkpoint(), checkpoint, "{tool:?} is one undo step");
        }
    }
}

#[test]
fn a_mirrored_vector_line_continues_on_both_sides() {
    let (mut s, target, guide) = mirrored_vector_page();
    let x = f64::from(guide.center.x);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    page_drag(&mut s, 10, &[[x - 400., 200.], [x - 350., 230.], [x - 300., 200.]]);
    let first = vector_paths_on(&s, target);
    let checkpoint = s.engine.checkpoint();
    s.select_vector_items(target, first.iter().map(|path| path.id).collect()).unwrap();
    page_drag(&mut s, 30, &[[x - 300., 200.], [x - 250., 170.], [x - 200., 240.]]);
    let longer = vector_paths_on(&s, target);
    assert_eq!(longer.iter().map(|path| path.id).collect::<Vec<_>>(), first.iter().map(|path| path.id).collect::<Vec<_>>());
    assert!(longer.iter().zip(&first).all(|(after, before)| after.geometry.subpaths()[0].len() > before.geometry.subpaths()[0].len()));
    hulls_mirror(&longer, guide);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.checkpoint(), checkpoint);

    s.select_vector_items(target, [first[0].id].into()).unwrap();
    page_drag(&mut s, 50, &[[x - 300., 200.], [x - 250., 170.], [x - 200., 240.]]);
    assert_eq!(vector_paths_on(&s, target).len(), 3, "a side left out of the selection gets its own line");
}

#[test]
fn closing_a_path_that_starts_on_the_mirror_closes_its_twin() {
    for (reversed, opacity, items) in [(false, 1., 2), (true, 1., 2), (false, 0.5, 1), (true, 0.5, 1)] {
        let (mut s, target, guide) = mirrored_vector_page();
        let x = f64::from(guide.center.x);
        let mut corners = [[x - 300., 200.], [x, 300.], [x - 250., 420.]];
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } } }).unwrap();
        s.dispatch(UiAction::SetBrushOpacity { value: opacity }).unwrap();
        let tap = |s: &mut UiSession<Recorder>, first, at| page_drag(s, first, &[at, at]);
        if reversed { corners.swap(0, 1); }
        tap(&mut s, 10, corners[0]);
        tap(&mut s, 20, corners[1]);
        invoke(&mut s, CommandId::FinishPath);
        if reversed { corners.swap(0, 1); }
        for (first, at) in [(30, corners[1]), (40, corners[2]), (50, corners[0])] { tap(&mut s, first, at); }
        let paths = vector_paths_on(&s, target);
        assert_eq!(paths.len(), items, "at {opacity}");
        let sides: Vec<_> = paths.iter().flat_map(|path| path.released().unwrap()).collect();
        assert_eq!(sides.len(), 2);
        assert!(sides.iter().all(|path| path.geometry.subpaths()[0].closed && path.geometry.subpaths()[0].len() == 3), "{paths:?}");
        hulls_mirror(&sides, guide);
    }
}

#[test]
fn closing_one_selected_side_draws_the_whole_way_on_the_other() {
    let (mut s, target, guide) = mirrored_vector_page();
    let x = f64::from(guide.center.x);
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } } }).unwrap();
    let tap = |s: &mut UiSession<Recorder>, first, at| page_drag(s, first, &[at, at]);
    let corners = [[x - 300., 200.], [x - 200., 300.], [x - 100., 180.]];
    tap(&mut s, 10, corners[0]);
    tap(&mut s, 20, corners[1]);
    invoke(&mut s, CommandId::FinishPath);
    let [near, other] = vector_paths_on(&s, target).try_into().unwrap();
    s.select_vector_items(target, [near.id].into()).unwrap();
    for (first, at) in [(30, corners[1]), (40, corners[2]), (50, corners[0])] { tap(&mut s, first, at); }
    let paths = vector_paths_on(&s, target);
    assert_eq!(paths.len(), 3);
    let find = |id| paths.iter().find(|path| path.id == id).unwrap();
    assert!(find(near.id).geometry.subpaths()[0].closed);
    assert_eq!(find(other.id), &other);
    let added = paths.iter().find(|path| ![near.id, other.id].contains(&path.id)).unwrap();
    let points: Vec<_> = added.geometry.subpaths()[0].anchors().map(|anchor| anchor.point()).collect();
    assert_eq!(points, [corners[1], corners[2], corners[0]].map(|[px, y]| [2. * x - px, y]));
}

#[test]
fn a_translucent_path_continued_over_the_mirror_stays_even() {
    let (mut s, target, guide) = mirrored_vector_page();
    let x = f64::from(guide.center.x);
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } } }).unwrap();
    s.dispatch(UiAction::SetBrushOpacity { value: 0.5 }).unwrap();
    let tap = |s: &mut UiSession<Recorder>, first, at| page_drag(s, first, &[at, at]);
    tap(&mut s, 10, [x - 300., 200.]);
    tap(&mut s, 20, [x - 200., 300.]);
    invoke(&mut s, CommandId::FinishPath);
    let apart = vector_paths_on(&s, target);
    assert_eq!(apart.len(), 2);
    let checkpoint = s.engine.checkpoint();
    tap(&mut s, 30, [x - 200., 300.]);
    tap(&mut s, 40, [x + 100., 300.]);
    let shapes = |paths: &[layer_core::authored::vector::PathItem]| paths.iter().map(|path| path.geometry.subpaths().len()).collect::<Vec<_>>();
    assert_eq!(shapes(&s.engine.backend().vector_preview.as_ref().unwrap().paths), [2]);
    invoke(&mut s, CommandId::FinishPath);
    let over = vector_paths_on(&s, target);
    assert_eq!(shapes(&over), [2]);
    assert_eq!(over[0].id, apart[0].id);
    tap(&mut s, 50, [x + 100., 300.]);
    tap(&mut s, 60, [x + 100., 400.]);
    invoke(&mut s, CommandId::FinishPath);
    let longer = vector_paths_on(&s, target);
    assert_eq!(shapes(&longer), [2]);
    assert!(longer[0].geometry.subpaths().iter().all(|line| line.len() == 4));
    hulls_mirror(&longer[0].released().unwrap(), guide);
    for _ in 0..2 { invoke(&mut s, CommandId::Undo); }
    assert_eq!(s.engine.checkpoint(), checkpoint);
}

#[test]
fn lines_that_share_an_end_each_continue_with_their_own_copy() {
    for (opacity, items) in [(1., 4), (0.5, 1)] {
        let (mut s, target, guide) = mirrored_vector_page();
        s.dispatch(UiAction::Ruler { action: RulerAction::Symmetry { mode: layer_core::SymmetryMode::Mirror, sections: 4 } }).unwrap();
        let [x, y] = [guide.center.x, guide.center.y].map(f64::from);
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } } }).unwrap();
        s.dispatch(UiAction::SetBrushOpacity { value: opacity }).unwrap();
        for (first, at) in [(10, [x, y]), (20, [x - 200., y - 60.])] { page_drag(&mut s, first, &[at, at]); }
        invoke(&mut s, CommandId::FinishPath);
        for (first, at) in [(30, [x, y]), (40, [x + 40., y + 180.]), (50, [x + 200., y + 60.])] { page_drag(&mut s, first, &[at, at]); }
        let paths = vector_paths_on(&s, target);
        assert_eq!(paths.len(), items, "at {opacity}");
        let wedges: Vec<_> = paths.iter().flat_map(|path| path.released().unwrap()).collect();
        assert_eq!(wedges.len(), 4);
        for wedge in &wedges {
            assert!(wedge.geometry.subpaths()[0].closed);
            let [left, top, right, bottom] = wedge.geometry.hull();
            assert!((right - left - 200.).abs() < 0.5 && (bottom - top - 180.).abs() < 0.5, "{wedges:?}");
        }
    }
}

#[test]
fn translucent_copies_that_meet_are_one_even_shape() {
    let (mut s, target, guide) = mirrored_vector_page();
    let x = f64::from(guide.center.x);
    let figure = |shape, paint| LayerCanvasTool::Figure { shape, paint };
    for (tool, points, opacity, expected) in [
        (figure(FigureShape::Rectangle, FigurePaint::Fill), vec![[x - 100., 200.], [x + 40., 300.]], 0.5, 1),
        (figure(FigureShape::Rectangle, FigurePaint::Fill), vec![[x - 100., 200.], [x + 40., 300.]], 1., 2),
        (figure(FigureShape::Rectangle, FigurePaint::Fill), vec![[x - 100., 200.], [x - 40., 300.]], 0.5, 2),
        (figure(FigureShape::Line, FigurePaint::Outline), vec![[x - 100., 200.], [x + 40., 300.]], 0.5, 1),
        (LayerCanvasTool::LassoFill, vec![[x - 100., 200.], [x + 40., 210.], [x + 40., 300.], [x - 100., 300.]], 0.5, 1),
        (LayerCanvasTool::LassoFill, vec![[x - 100., 200.], [x - 40., 210.], [x - 40., 300.], [x - 100., 300.]], 0.5, 2),
    ] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool } }).unwrap();
        s.dispatch(UiAction::SetBrushOpacity { value: opacity }).unwrap();
        page_drag(&mut s, 10, &points);
        let paths = vector_paths_on(&s, target);
        assert_eq!(paths.len(), expected, "{tool:?} at {opacity}");
        if expected == 1 && tool != figure(FigureShape::Line, FigurePaint::Outline) {
            let middle = [x, 250.];
            assert!(paths[0].encloses(middle, 0.01), "the overlap stays filled: {tool:?}");
        }
        invoke(&mut s, CommandId::Undo);
        s.frame(5_000_000_000, 5_000_000_000).unwrap();
    }
}

#[test]
fn only_translucent_copies_that_overlap_become_one_shape() {
    use layer_core::{SymmetryMode::{Mirror, Rotate}, authored::vector::*};
    let center = Point { x: 200., y: 200. };
    let line = |points: &[[f64; 2]], width| {
        let paint = Paint::color(layer_core::color::RgbColor::new(Default::default(), [0., 0., 0., 0.5]).unwrap());
        let stroke = Stroke { cap: Cap::Round, join: Join::Round, ..Stroke::new(paint, width) };
        let anchors: Vec<_> = points.iter().map(|p| Anchor::new([200. + p[0], 200. + p[1]], [0.; 2], [0.; 2], AnchorKind::CORNER)).collect();
        PathItem::new(ItemId(1), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])))
    };
    let hook: &[[f64; 2]] = &[[-60., -20.], [40., -20.], [40., -60.]];
    for (points, width, mode, sections, expected) in [
        (hook, 8., Rotate, 2, vec![1, 1]),
        (hook, 44., Rotate, 2, vec![2]),
        (&[[-60., 30.], [-4., 30.]], 6., Mirror, 2, vec![1, 1]),
        (&[[-60., 30.], [-4., 30.]], 9., Mirror, 2, vec![2]),
        (&[[-60., 30.], [10., 30.]], 6., Mirror, 4, vec![2, 2]),
        (&[[-60., 30.], [-60., -10.]], 6., Mirror, 4, vec![2, 2]),
        (&[[-60., 30.], [-60., -10.], [10., -10.]], 6., Mirror, 4, vec![4]),
        (&[[-60., 0.], [-60., -80.]], 6., Rotate, 4, vec![1; 4]),
        (&[[-60., 0.], [-60., -80.], [-80., -80.], [90., -80.]], 6., Rotate, 4, vec![4]),
    ] {
        let guide = layer_core::Symmetry { center, axis: Point { x: 0., y: 1. }, mode, sections };
        let paths = crate::session::figures::drawn_paths(&line(points, width), Some(guide)).unwrap();
        let joined: Vec<_> = paths.iter().map(|path| path.geometry.subpaths().len()).collect();
        assert_eq!(joined, expected, "{points:?} {width} px wide, {mode:?} {sections}");
        let ids: std::collections::BTreeSet<_> = paths.iter().map(|path| path.id).collect();
        assert_eq!(ids.len(), paths.len());
    }
}

#[test]
fn a_line_held_into_a_shape_and_its_edit_change_every_copy() {
    use layer_core::authored::vector::ShapeKind;
    let (mut s, target, guide) = mirrored_vector_page();
    let x = f64::from(guide.center.x);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    let around = |i: u64| { let a = std::f64::consts::TAU * i as f64 / 48. * 0.98; [x - 300. + 130. * a.cos(), 340. + 120. * a.sin()] };
    let at = |s: &mut UiSession<Recorder>, i: u64, phase, time: u64| {
        let mut e = event(s, i + 1, phase, 0.7);
        (e.timestamp_ns, e.surface_position) = (time, surface_at(s, around(i.min(47))));
        s.pen(e);
        s.frame(time, time).unwrap();
    };
    for i in 0..48 { at(&mut s, i, if i == 0 { PenPhase::Down } else { PenPhase::Move }, 1_000_000_000 + i * 10_000_000); }
    s.frame(2_500_000_000, 2_500_000_000).unwrap();
    at(&mut s, 48, PenPhase::Up, 2_600_000_000);
    let kinds = |s: &UiSession<Recorder>| vector_paths_on(s, target).iter().map(|path| path.shape.as_deref().map(|shape| shape.kind)).collect::<Vec<_>>();
    assert_eq!(kinds(&s), [Some(ShapeKind::Ellipse); 2]);
    hulls_mirror(&vector_paths_on(&s, target), guide);
    let round = vector_paths_on(&s, target);
    s.choose_snapped_shape(1).unwrap();
    let oval = vector_paths_on(&s, target);
    assert!(oval.iter().zip(&round).all(|(after, before)| after.id == before.id && after.geometry != before.geometry));
    hulls_mirror(&oval, guide);
}

#[test]
fn the_eraser_reaches_vector_paths_on_both_sides() {
    let (mut s, target, guide) = mirrored_vector_page();
    let x = f64::from(guide.center.x);
    let posts = [x - 200., x + 200.];
    put_paths(&mut s, target, posts.iter().zip(1..).map(|(&x, id)| straight(id, &[[x, 100.], [x, 500.]], false)).collect());
    let checkpoint = s.engine.checkpoint();
    invoke(&mut s, CommandId::Eraser);
    s.dispatch(UiAction::SetBrushSize { value: 8. }).unwrap();
    for (mode, left) in [(CommandId::EraseTouchedPart, 4), (CommandId::EraseWholePaths, 0)] {
        invoke(&mut s, mode);
        page_drag(&mut s, 10, &[[x - 240., 300.], [x - 200., 300.], [x - 160., 300.]]);
        assert_eq!(vector_paths_on(&s, target).len(), left, "{mode:?}");
        invoke(&mut s, CommandId::Undo);
        s.frame(5_000_000_000, 5_000_000_000).unwrap();
        assert_eq!(s.engine.checkpoint(), checkpoint, "{mode:?} is one undo step");
    }
}

#[test]
fn a_fill_on_a_vector_layer_fills_every_copy() {
    use layer_core::authored::vector::PaintEntry;
    let (mut s, target, guide) = mirrored_vector_page();
    let x = f64::from(guide.center.x);
    let sides = [[x - 200., 200.], [x + 200., 200.], [x - 200., 400.], [x + 200., 400.], [x, 600.]].into_iter().flat_map(|[x, y]| {
        [[[x - 50., y - 50.], [x + 50., y - 50.]], [[x + 50., y - 50.], [x + 50., y + 50.]], [[x + 50., y + 50.], [x - 50., y + 50.]], [[x - 50., y + 50.], [x - 50., y - 50.]]]
    }).zip(1..).map(|(side, id)| straight(id, &side, false)).collect();
    put_paths(&mut s, target, sides);
    let checkpoint = s.engine.checkpoint();
    let fills = |s: &UiSession<Recorder>| vector_paths_on(s, target).iter().flat_map(|path| path.style.entries.iter())
        .filter_map(|entry| match entry { PaintEntry::Fill(fill) => Some(fill.paint.rgb().unwrap().rgba), _ => None }).collect::<Vec<_>>();
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: RegionSource::Editing } }).unwrap();
    for (points, filled) in [(vec![[x - 200., 200.]; 2], 2), (vec![[x - 200., 200.], [x - 200., 300.], [x - 200., 400.]], 4), (vec![[x - 10., 600.]; 2], 1)] {
        page_drag(&mut s, 10, &points);
        assert_eq!(fills(&s).len(), filled, "{points:?}");
        invoke(&mut s, CommandId::Undo);
        s.frame(5_000_000_000, 5_000_000_000).unwrap();
        assert_eq!(s.engine.checkpoint(), checkpoint, "one undo step");
    }
    page_drag(&mut s, 10, &[[x - 200., 200.]; 2]);
    s.dispatch(UiAction::SetColor { rgba: [0.9, 0.1, 0.2, 1.] }).unwrap();
    page_drag(&mut s, 20, &[[x + 200., 200.]; 2]);
    assert!(fills(&s).len() == 2 && fills(&s).iter().all(|color| color[0] > 0.8), "a tap on one side recolors both: {:?}", fills(&s));
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::EncloseFill { source: RegionSource::Editing } }).unwrap();
    page_drag(&mut s, 30, &[[x - 280., 320.], [x - 120., 320.], [x - 120., 480.], [x - 280., 480.], [x - 280., 330.]]);
    s.frame(6_000_000_000, 6_000_000_000).unwrap();
    assert_eq!(fills(&s).len(), 4, "{:?}", s.state.notice);
}

fn trace_boxes(s: &mut UiSession<Recorder>, boxes: &[[u32; 4]]) {
    let size = s.engine.document().composition().size;
    let mut pixels = vec![0u8; (size[0].next_multiple_of(4) * size[1]) as usize];
    for &[left, top, right, bottom] in boxes {
        for y in top..bottom { for x in left..right { pixels[(y * size[0].next_multiple_of(4) + x) as usize] = 255; } }
    }
    let words: Vec<u32> = pixels.as_chunks::<4>().0.iter().map(|bytes| u32::from_le_bytes(*bytes)).collect();
    let request_id = s.renderer_mut().region_requests.last().unwrap().request_id;
    s.renderer_mut().region_reply = Some(layer_render::RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None, tonal_sample: None,
        placement: layer_core::Affine::IDENTITY, request_id, pixels: Arc::new(layer_core::SelectionPixels::bytes(size, [0, 0, size[0], size[1]], words).unwrap()) });
    s.frame(2_000_000_000, 2_000_000_000).unwrap();
    finish_vector_trace(s);
}

type TracePage = (UiSession<Recorder>, OccurrenceHandle, [[f64; 2]; 2], [[u32; 4]; 2]);
fn mirrored_trace_page() -> TracePage {
    let (mut s, target) = raster_reference_vector_target(Platform::Gtk);
    pick_ruler(&mut s, RulerKind::Symmetry);
    let x = selected_symmetry(&s).center.x;
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: RegionSource::Reference } }).unwrap();
    let boxes = [[x as u32 - 120, 100, x as u32 - 40, 160], [x as u32 + 40, 100, x as u32 + 120, 160]];
    (s, target, [[f64::from(x) - 80., 130.], [f64::from(x) + 80., 130.]], boxes)
}

#[test]
fn a_traced_fill_keeps_each_mirrored_area_its_own_shape() {
    let (mut s, target, points, boxes) = mirrored_trace_page();
    let checkpoint = s.engine.checkpoint();
    page_drag(&mut s, 200, &[points[0]; 2]);
    trace_boxes(&mut s, &boxes);
    let paths = vector_paths_on(&s, target);
    assert_eq!(paths.len(), 2);
    for (path, enclosed) in paths.iter().zip([[true, false], [false, true]]) { assert_eq!(points.map(|p| path.encloses(p, 0.01)), enclosed); }
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.checkpoint(), checkpoint);
    invoke(&mut s, CommandId::EncloseFill);
    invoke(&mut s, CommandId::SelectionReference);
    let [left, top, right, bottom] = boxes[0].map(f64::from);
    page_drag(&mut s, 300, &[[left - 20., top - 20.], [right + 20., top - 20.], [right + 20., bottom + 20.], [left - 20., bottom + 20.]]);
    trace_boxes(&mut s, &boxes);
    assert_eq!(vector_paths_on(&s, target).len(), 2, "enclosed areas are separate too");
}

#[test]
fn one_tap_recolors_a_shape_and_traces_its_empty_twin() {
    use layer_core::authored::vector::{Fill, Paint, PaintEntry, Style};
    for tapped in [0, 1] {
        let (mut s, target, points, boxes) = mirrored_trace_page();
        let [left, top, right, bottom] = boxes[0].map(f64::from);
        let mut filled = straight(1, &[[left, top], [right, top], [right, bottom], [left, bottom]], true);
        filled.style = Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(layer_core::color::RgbColor::BLACK), unknown: None })]));
        put_paths(&mut s, target, vec![filled]);
        let original = vector_paths_on(&s, target);
        let checkpoint = s.engine.checkpoint();
        s.dispatch(UiAction::SetColor { rgba: [0.9, 0.1, 0.2, 1.] }).unwrap();
        page_drag(&mut s, 200, &[points[tapped]; 2]);
        trace_boxes(&mut s, &boxes[1..]);
        let paths = vector_paths_on(&s, target);
        assert_eq!(paths.len(), 2, "tapped side {tapped}");
        assert!(points.iter().all(|p| paths.iter().any(|path| path.encloses(*p, 0.01))));
        assert!(paths.iter().all(|path| matches!(&path.style.entries[..], [PaintEntry::Fill(fill)] if fill.paint.rgb().unwrap().rgba[0] > 0.8)));
        invoke(&mut s, CommandId::Undo);
        assert_eq!((s.engine.checkpoint(), vector_paths_on(&s, target)), (checkpoint, original), "one undo step");
    }
}

#[test]
fn a_tap_keeps_the_symmetry_it_started_with() {
    for tool in [LayerCanvasTool::Region { fill: false, source: RegionSource::Visible }, LayerCanvasTool::Region { fill: true, source: RegionSource::Visible }] {
        for vector in [false, true] {
            for snapped in [false, true] {
                let mut s = page_session();
                if vector { layer(&mut s, LayerAction::NewVector); }
                pick_ruler(&mut s, RulerKind::Symmetry);
                s.layer_action(LayerAction::Tool { tool }).unwrap();
                s.rulers.snapping = snapped;
                pen_at(&mut s, 10, PenPhase::Down, [100., 100.]);
                s.rulers.snapping = !snapped;
                pen_at(&mut s, 11, PenPhase::Up, [100., 100.]);
                s.frame(300_000_000, 300_000_000).unwrap();
                let taps = s.renderer_mut().region_requests.last().unwrap().trail.as_ref().map_or(1, |trail| trail.segments.len());
                assert_eq!(taps, if snapped { 2 } else { 1 }, "{tool:?} on a vector layer: {vector}");
            }
        }
    }
}

#[test]
fn opening_a_gap_on_one_side_keeps_the_twin_in_the_same_step() {
    let (mut s, target) = vector_gap_fill_session(Platform::Gtk, &[[100., 100.]], false);
    pick_ruler(&mut s, RulerKind::Symmetry);
    let x = f64::from(selected_symmetry(&s).center.x);
    let mut lines = vector_paths_on(&s, target);
    lines.push(straight(20, &[[20., 20.], [x - 20., 20.], [x - 20., 380.], [20., 380.]], true));
    let twins: Vec<_> = lines.iter().zip(30..).map(|(line, id)| straight(id, &line.geometry.subpaths()[0].anchors().map(|a| [2. * x - a.point()[0], a.point()[1]]).collect::<Vec<_>>(), line.geometry.subpaths()[0].closed)).collect();
    lines.extend(twins);
    put_paths(&mut s, target, lines.clone());
    s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: RegionSource::Editing } }).unwrap();
    let mut editing = s.editing_state();
    editing.region_gap_reach = Some(48);
    s.restore_editing(editing).unwrap();
    let checkpoint = s.engine.checkpoint();
    page_drag(&mut s, 10, &[[200., 200.]; 2]);
    let fills = |s: &UiSession<Recorder>| vector_paths_on(s, target).into_iter().filter(|path| path.style.strokes().next().is_none()).collect::<Vec<_>>();
    let before = fills(&s);
    assert_eq!(before.len(), 2);
    assert_eq!(s.state.fill_gesture.as_ref().unwrap().seals.len(), 2, "both sides show their closed gap");
    for (first, gap, opened) in [(20, [200., 100.], [true, false]), (30, [2. * x - 200., 100.], [true, true])] {
        page_drag(&mut s, first, &[gap; 2]);
        let after = fills(&s);
        assert_eq!(after.len(), 2);
        let reaches = |p: [f64; 2]| after.iter().any(|path| path.encloses(p, 0.01));
        assert_eq!([reaches([40., 40.]), reaches([2. * x - 40., 40.])], opened);
        assert!(reaches([200., 200.]) && reaches([2. * x - 200., 200.]));
    }
    invoke(&mut s, CommandId::Undo);
    s.frame(5_000_000_000, 5_000_000_000).unwrap();
    assert_eq!((s.engine.checkpoint(), vector_paths_on(&s, target).len()), (checkpoint, lines.len()), "one undo step");
}

#[test]
fn selection_tools_mirror_what_they_select() {
    let area = [[60., 60.], [160., 60.], [160., 140.], [60., 140.], [60., 62.]];
    for command in [CommandId::RectangleSelect, CommandId::EllipseSelect, CommandId::Lasso, CommandId::PolygonSelect, CommandId::SelectionBrush, CommandId::QuickMask] {
        for mirrored in [true, false] {
            let mut s = page_session();
            pick_ruler(&mut s, RulerKind::Symmetry);
            let guide = selected_symmetry(&s);
            invoke(&mut s, command);
            s.rulers.snapping = mirrored;
            assert_eq!(s.working_symmetry(), mirrored.then_some(guide), "{command:?}");
            if command == CommandId::PolygonSelect {
                for (i, at) in area[..4].iter().enumerate() { page_drag(&mut s, 10 + 5 * i as u64, &[*at; 2]); }
                invoke(&mut s, CommandId::CompleteSelection);
                s.frame(1_000_000_000, 1_000_000_000).unwrap();
            } else {
                page_drag(&mut s, 10, if command == CommandId::RectangleSelect || command == CommandId::EllipseSelect { &area[..3] } else { &area });
            }
            let backend = s.engine.backend();
            let twin = |p: Point| Point { x: 2. * guide.center.x - p.x, y: p.y };
            let near = |a: Point, b: Point| (a.x - b.x).hypot(a.y - b.y) < 0.1;
            let both = if let Some(update) = backend.selection_updates.last() {
                let spots: Vec<Point> = update.dabs.iter().map(|dab| dab.center).collect();
                spots.iter().all(|&p| spots.iter().any(|&q| near(twin(p), q)))
            } else if let Some(request) = backend.region_requests.last() {
                let layer_render::RegionSource::Selection(selection) = &request.source else { panic!("{command:?}") };
                [110., 2. * guide.center.x - 110.].iter().all(|&x| selection.coverage_at(Point { x, y: 100. }) == 1.)
            } else {
                let selection = s.engine.document().working.selection.as_ref().unwrap();
                selection.coverage_at(Point { x: 110., y: 100. }) == 1. && selection.coverage_at(twin(Point { x: 110., y: 100. })) == 1.
            };
            assert_eq!(both, mirrored, "{command:?}");
        }
    }
}

fn selected_perspective(s: &UiSession<Recorder>) -> layer_core::Perspective {
    s.selected_ruler().unwrap().geometry.perspective().unwrap()
}

#[test]
fn perspective_menu_presets_directions_edge_sets_delete_point_lines_angle_and_search() {
    let mut s = page_session();
    assert_eq!(ToolSlotId::Ruler.variants()[3], ToolVariant::Ruler { kind: RulerKind::Perspective });
    assert_eq!(ToolSlotId::Ruler.variants().last().copied(), Some(ToolVariant::Ruler { kind: RulerKind::Ellipse }));

    for (query, found) in [("perspective", "Perspective"), ("vanishing point", "Perspective")] {
        invoke(&mut s, CommandId::SearchCommands);
        search_for(&mut s, query);
        let labels: Vec<_> = search_view(&s).results.iter().map(|r| r.label.to_string()).collect();
        assert!(labels.iter().any(|l| l.contains(found)), "{query}: {labels:?}");
        search_action(&mut s, CommandSearchAction::Close);
    }

    pick_ruler(&mut s, RulerKind::Perspective);
    let button = |s: &UiSession<Recorder>| s.state.canvas_bar.as_ref().unwrap().items[1].label.to_string();
    let points_menu = |s: &UiSession<Recorder>| {
        let bar = s.state.canvas_bar.clone().unwrap();
        s.canvas_bar_choice_menu(bar.context, CanvasBarMenu::Perspective.id()).unwrap()
    };
    let choose_points = |s: &mut UiSession<Recorder>, label: &str| {
        let item = points_menu(s).sections.concat().into_iter().find(|i| i.label == label).unwrap();
        s.dispatch(item.action.unwrap()).unwrap();
        s.frame(9, 9).unwrap();
    };

    assert_eq!(button(&s), "1 point");
    assert!(s.state.tool_extra.iter().all(|o| !matches!(o, ToolOption::Choice { id: "perspective-edge-sets", .. })), "1 point hides Edge sets in Tool panel");
    let lines_control = s.state.tool_settings.iter().find(|c| c.id == rulers::GUIDE_LINES).unwrap();
    assert_eq!(lines_control.numeric.kind, NumericKind::Slider, "Lines uses slider kind");
    assert_eq!((lines_control.numeric.min, lines_control.numeric.max, lines_control.numeric.step, lines_control.numeric.digits), (0., 24., 1., 0));
    assert_eq!(NumericControl::number(0., 24., 1., 0).kind, NumericKind::Number, "NumericControl::number itself stays unchanged");
    let menu = points_menu(&s);
    assert_eq!(menu.sections.len(), 2, "Match picture sits after a divider");
    let menu_labels: Vec<_> = menu.sections.concat().into_iter().map(|i| (i.label, i.selected)).collect();
    assert_eq!(menu_labels, vec![
        ("1 point".into(), Some(true)),
        ("2 points".into(), Some(false)),
        ("3 points".into(), Some(false)),
        ("Isometric".into(), Some(false)),
        ("Fisheye".into(), Some(false)),
        ("Match picture".into(), None),
        ("Add point".into(), None),
    ]);

    let horizon_y = selected_perspective(&s).origin().y;
    choose_points(&mut s, "2 points");
    assert_eq!(button(&s), "2 points");
    assert!((selected_perspective(&s).origin().y - horizon_y).abs() < 1e-3);
    choose_points(&mut s, "3 points");
    assert_eq!(button(&s), "3 points");
    let p3 = selected_perspective(&s);
    choose_points(&mut s, "2 points");
    assert_eq!(button(&s), "2 points");
    let p2 = selected_perspective(&s);
    assert!((p2.origin().y - p3.origin().y).abs() < 1e-3);
    choose_points(&mut s, "1 point");
    assert_eq!(button(&s), "1 point");
    assert!((selected_perspective(&s).origin().y - p2.origin().y).abs() < 1e-3);

    choose_points(&mut s, "2 points");
    let dir_items = |s: &UiSession<Recorder>| match s.state.tool_extra.iter().find(|o| matches!(o, ToolOption::Checklist { id: "perspective-directions", .. })).unwrap() {
        ToolOption::Checklist { items, .. } => items.clone(),
        _ => unreachable!(),
    };
    let edge_items = |s: &UiSession<Recorder>| match s.state.tool_extra.iter().find(|o| matches!(o, ToolOption::Choice { id: "perspective-edge-sets", .. })).unwrap() {
        ToolOption::Choice { items, .. } => items.clone(),
        _ => unreachable!(),
    };
    assert_eq!(dir_items(&s).iter().map(|i| (i.label.as_ref(), i.selected)).collect::<Vec<_>>(), vec![("Left", true), ("Right", true), ("Upright", true)]);
    assert_eq!(edge_items(&s).iter().map(|i| (i.label.as_ref(), i.selected)).collect::<Vec<_>>(), vec![("Nearest", true), ("Left", false), ("Right", false)]);

    let undo_before = s.engine.undo_len();
    s.dispatch(dir_items(&s)[0].action.clone()).unwrap();
    assert_eq!(s.engine.undo_len(), undo_before + 1, "Directions toggle is an Undo step");
    assert_eq!(dir_items(&s).iter().map(|i| (i.label.as_ref(), i.selected)).collect::<Vec<_>>(), vec![("Left", false), ("Right", true), ("Upright", true)]);

    let off_pt_before = selected_perspective(&s).targets()[0];
    invoke(&mut s, CommandId::FlipImageHorizontal);
    assert!(selected_perspective(&s).sides_swapped());
    assert_eq!(dir_items(&s).iter().map(|i| (i.label.as_ref(), i.selected)).collect::<Vec<_>>(), vec![("Left", true), ("Right", false), ("Upright", true)], "flipped picture keeps same line off and swaps Left/Right labels");
    if let (layer_core::PerspectiveTarget::Point(before), layer_core::PerspectiveTarget::Point(after)) = (off_pt_before, selected_perspective(&s).targets()[0]) {
        let width = s.engine.document().composition().size[0] as f32;
        assert!((after.x - (width - before.x)).abs() < 1e-2 && (after.y - before.y).abs() < 1e-2);
    } else {
        panic!("expected vanishing point");
    }
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Undo);
    assert!(selected_perspective(&s).off.is_empty());

    s.dispatch(edge_items(&s)[1].action.clone()).unwrap();
    assert_eq!(edge_items(&s).iter().map(|i| (i.label.as_ref(), i.selected)).collect::<Vec<_>>(), vec![("Nearest", false), ("Left", true), ("Right", false)]);
    let more_items = |s: &UiSession<Recorder>| {
        let bar = s.state.canvas_bar.clone().unwrap();
        s.canvas_bar_menu(bar.context, bar.items.len()).unwrap().sections.concat()
    };
    assert!(!more_items(&s).iter().any(|i| i.label == "Directions" || i.label == "Edge sets"), "desktop Tool panel owns Directions and Edge sets");
    let delete_pt = more_items(&s).into_iter().find(|i| i.label == "Delete point").expect("Delete point offered when point selected");
    s.dispatch(delete_pt.action.unwrap()).unwrap();
    assert_eq!(button(&s), "1 point", "bar counts remaining points");
    assert_eq!(dir_items(&s).len(), 3);
    assert_eq!(edge_items(&s).len(), 3, "both sides stay listed");
    assert!(!more_items(&s).iter().any(|i| i.label == "Delete point"), "cannot delete last remaining side");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(button(&s), "2 points");

    choose_points(&mut s, "Isometric");
    assert_eq!(button(&s), "Isometric");
    assert!(s.state.tool_extra.iter().all(|o| !matches!(o, ToolOption::Choice { id: "perspective-edge-sets", .. })), "Edge sets hidden for Isometric");

    let angle_val = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|c| c.id == "ruler_angle").unwrap().value;
    s.dispatch(UiAction::ToolSettingContact { id: "ruler_angle".into(), phase: ContactPhase::Down, value: Some(15f32.to_radians()), gesture_id: 41 }).unwrap();
    s.dispatch(UiAction::ToolSettingContact { id: "ruler_angle".into(), phase: ContactPhase::Move, value: Some(1.2f32.to_radians()), gesture_id: 41 }).unwrap();
    s.dispatch(UiAction::ToolSettingContact { id: "ruler_angle".into(), phase: ContactPhase::Up, value: Some(1.2f32.to_radians()), gesture_id: 41 }).unwrap();
    assert!(angle_val(&s).abs() < 1e-4, "Angle slider catches at level");

    s.dispatch(UiAction::SetToolSetting { id: "ruler_angle".into(), value: 20f32.to_radians() }).unwrap();
    assert!((angle_val(&s) - 20f32.to_radians()).abs() < 1e-3);
    invoke(&mut s, CommandId::CenterRuler);
    assert!(angle_val(&s).abs() < 1e-4 && (selected_perspective(&s).origin().x - page_middle(&s).x).abs() < 1e-2 && (selected_perspective(&s).origin().y - page_middle(&s).y).abs() < 1e-2);

    let fan_count = |s: &UiSession<Recorder>| {
        let mut segs = Vec::new();
        s.append_ruler_overlay(&mut segs);
        segs.iter().filter(|seg| (seg.distance as u32 & 63) < 40).count()
    };
    assert!(fan_count(&s) > 0);
    s.dispatch(UiAction::SetToolSetting { id: rulers::GUIDE_LINES.into(), value: 0. }).unwrap();
    assert_eq!(s.state.settings.guide_look.lines, 0);
    assert_eq!(fan_count(&s), 0, "Lines=0 hides fan");
    s.dispatch(UiAction::SetToolSetting { id: rulers::GUIDE_LINES.into(), value: 16. }).unwrap();
    assert_eq!(s.state.settings.guide_look.lines, 16);
    let saved: Settings = serde_json::from_value(serde_json::to_value(&s.state.settings).unwrap()).unwrap();
    assert_eq!(saved.guide_look.lines, 16);
    let mut broken = serde_json::to_value(&saved).unwrap();
    broken["guide_look"]["lines"] = 99.into();
    assert!(serde_json::from_value::<Settings>(broken).unwrap().validate().is_err());

    let mut tablet = sketch_session();
    pick_ruler(&mut tablet, RulerKind::Perspective);
    let tablet_more = |tablet: &UiSession<Recorder>| {
        let bar = tablet.state.canvas_bar.clone().unwrap();
        tablet.canvas_bar_menu(bar.context, bar.items.len()).unwrap().sections.concat().into_iter().map(|i| i.label).collect::<Vec<_>>()
    };
    let more_1pt = tablet_more(&tablet);
    assert!(more_1pt.iter().any(|l| l == "Directions") && !more_1pt.iter().any(|l| l == "Edge sets"), "1 point hides Edge sets in ⋮: {more_1pt:?}");
    tablet.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } }).unwrap();
    let more_2pt = tablet_more(&tablet);
    assert!(more_2pt.iter().any(|l| l == "Directions") && more_2pt.iter().any(|l| l == "Edge sets"), "2 points shows Directions and Edge sets in ⋮: {more_2pt:?}");
    tablet.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Move } }).unwrap();
    let more_move = tablet_more(&tablet);
    assert!(more_move.iter().any(|l| l == "Directions") && !more_move.iter().any(|l| l == "Edge sets"), "Move ⋮ keeps Directions and hides Edge sets: {more_move:?}");
    tablet.dispatch(UiAction::Invoke { command: CommandId::Ruler }).unwrap();
    tablet.dispatch(UiAction::Ruler { action: RulerAction::DeletePerspectivePoint { slot: 1 } }).unwrap();
    let more_2pt_one_parallel = tablet_more(&tablet);
    assert!(more_2pt_one_parallel.iter().any(|l| l == "Edge sets"), "2 points with one side parallel keeps Edge sets in ⋮: {more_2pt_one_parallel:?}");
}

#[test]
fn perspective_direct_manipulation_dragging_edges_rest_and_away_arrows() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Perspective);
    let unit = s.ruler_unit();
    let mid = page_middle(&s);

    let drag_doc = |s: &mut UiSession<Recorder>, pts: &[[f32; 2]]| {
        for (i, &[x, y]) in pts.iter().enumerate() {
            let phase = if i == 0 { PenPhase::Down } else if i + 1 == pts.len() { PenPhase::Up } else { PenPhase::Move };
            pen_at(s, 100 + i as u64, phase, [x, y]);
        }
    };

    let edge_choice = |s: &UiSession<Recorder>| match s.perspective_edge_sets().unwrap() {
        ToolOption::Choice { items, .. } => items.into_iter().find(|i| i.selected).unwrap().label.to_string(),
        _ => unreachable!(),
    };
    let undo_before = s.engine.undo_len();
    assert!(s.perspective_edge_sets().is_none(), "1 point offers no Edge sets");
    drag_doc(&mut s, &[[mid.x, mid.y], [mid.x, mid.y]]);
    assert_eq!(s.engine.undo_len(), undo_before, "tapping 1-point Depth makes no undo step");
    assert_eq!(s.active_edge_target(selected_perspective(&s)), None, "tapping the sole point on 1 point picks nothing");

    drag_doc(&mut s, &[[mid.x, mid.y], [mid.x + 120., mid.y + 60.]]);
    assert_eq!(s.engine.undo_len(), undo_before + 1);
    let layer_core::PerspectiveTarget::Point(vp) = selected_perspective(&s).targets()[0] else { panic!() };
    assert!((vp.x - (mid.x + 120.)).abs() < 1. && (vp.y - (mid.y + 60.)).abs() < 1.);
    assert!((selected_perspective(&s).origin().y - (mid.y + 60.)).abs() < 1., "1-point drag brings horizon along");

    let horizon_before = selected_perspective(&s).origin();
    drag_doc(&mut s, &[[mid.x - 100., horizon_before.y], [mid.x - 100. + 3. * unit, horizon_before.y - 80.]]);
    let horizon_after = selected_perspective(&s).origin();
    assert!((horizon_after.x - horizon_before.x).abs() < 1e-2, "horizon drag catches straight up and down");
    assert!((horizon_after.y - (horizon_before.y - 80.)).abs() < 1.);

    invoke(&mut s, CommandId::CenterRuler);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } }).unwrap();
    let mut segs = Vec::new();
    s.append_ruler_overlay(&mut segs);
    let away_tips: Vec<[f32; 2]> = segs.windows(2).filter_map(|w| {
        let short = |seg: &layer_render::CursorSegment| (seg.from[0] - seg.to[0]).hypot(seg.from[1] - seg.to[1]) < 12.;
        (w[0].marker < 0. && w[1].marker < 0. && short(&w[0]) && short(&w[1]) && w[0].to == w[1].to).then_some(w[0].to)
    }).collect();
    assert_eq!(away_tips.len(), 2, "both 2-point vanishing points start out of view with arrows");
    let tip0 = away_tips[0];
    let scale = s.logical_viewport.map_or(1., |v| s.state.camera.viewport[0] as f32 / v[0]);
    let tip_doc = s.state.camera.input_transform().map(Point { x: tip0[0] * scale, y: tip0[1] * scale });
    let undo_tap = s.engine.undo_len();
    drag_doc(&mut s, &[[tip_doc.x, tip_doc.y], [tip_doc.x + 25. * unit, tip_doc.y + 25. * unit]]);
    assert_eq!(s.engine.undo_len(), undo_tap);
    assert_eq!(edge_choice(&s), "Nearest", "pulling away from an away arrow does not pick its point");
    drag_doc(&mut s, &[[tip_doc.x, tip_doc.y], [tip_doc.x, tip_doc.y]]);
    assert_eq!(s.engine.undo_len(), undo_tap);
    assert_eq!(edge_choice(&s), "Left", "tapping out-of-view arrow selects its point");
    drag_doc(&mut s, &[[tip_doc.x, tip_doc.y], [tip_doc.x, tip_doc.y]]);
    assert_eq!(edge_choice(&s), "Nearest");

    let p_before = selected_perspective(&s);
    let start = [mid.x, mid.y + 120.];
    let undo_edge = s.engine.undo_len();
    pen_at(&mut s, 200, PenPhase::Down, start);
    pen_at(&mut s, 201, PenPhase::Move, [start[0] - 80. * unit, start[1] - 40. * unit]);
    pen_at(&mut s, 202, PenPhase::Move, [start[0] - 2. * unit, start[1] - 1. * unit]);
    s.frame(1_000_000_000, 1_000_000_000).unwrap();
    s.frame(1_200_000_000, 1_200_000_000).unwrap();
    assert_eq!(selected_perspective(&s), p_before, "resting at start resets edge preview");
    pen_at(&mut s, 203, PenPhase::Move, [start[0] + 90. * unit, start[1] - 45. * unit]);
    pen_at(&mut s, 204, PenPhase::Up, [start[0] + 90. * unit, start[1] - 45. * unit]);
    assert_eq!(s.engine.undo_len(), undo_edge + 1, "completed edge is one Undo step");
    assert_ne!(selected_perspective(&s), p_before);

    let after_edge = selected_perspective(&s);
    let undo_discard = s.engine.undo_len();
    pen_at(&mut s, 210, PenPhase::Down, start);
    pen_at(&mut s, 211, PenPhase::Move, [start[0] + 60. * unit, start[1] - 30. * unit]);
    pen_at(&mut s, 212, PenPhase::Up, [start[0] + 3. * unit, start[1]]);
    assert_eq!(s.engine.undo_len(), undo_discard, "lifting near start discards edge without Undo");
    assert_eq!(selected_perspective(&s), after_edge);

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveEdge { slot: Some(0) } }).unwrap();
    drag_doc(&mut s, &[start, [start[0] + 100. * unit, start[1]]]);
    assert_eq!(selected_perspective(&s).point_count(), 1, "chosen side becomes parallel on level edge");
    assert!(s.perspective_edge_sets().is_some(), "2 points with one parallel side keeps Edge sets");

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } }).unwrap();
    let page = s.page_size();
    let two_in_view = layer_core::Perspective::new(
        layer_core::Affine::translation(mid),
        layer_core::PerspectivePoints::Two { left: Some(-page.x * 0.25), right: Some(page.x * 0.25) },
    );
    let id = s.selected_ruler().unwrap().id;
    s.put_ruler(layer_core::Ruler::new(id, layer_core::RulerGeometry::Perspective(two_in_view))).unwrap();
    let [layer_core::PerspectiveTarget::Point(left_pt), layer_core::PerspectiveTarget::Point(right_pt), _] = selected_perspective(&s).targets() else { panic!() };
    let map = s.document_to_logical();
    let left_log = map(left_pt);
    let right_log = map(right_pt);
    let mut unpicked_segs = Vec::new();
    s.append_ruler_overlay(&mut unpicked_segs);
    assert_eq!(unpicked_segs.iter().filter(|seg| seg.marker == 2.).count(), 2, "both points are white squares when none is picked");

    drag_doc(&mut s, &[[left_pt.x, left_pt.y], [left_pt.x, left_pt.y]]);
    assert_eq!(edge_choice(&s), "Left");
    let mut picked_segs = Vec::new();
    s.append_ruler_overlay(&mut picked_segs);
    assert!(picked_segs.iter().all(|seg| seg.marker != 5.), "picked point never turns into a center sight");
    let squares: Vec<_> = picked_segs.iter().filter(|seg| seg.marker == 2.).collect();
    assert_eq!(squares.len(), 1, "only the picked point is a filled white square");
    assert!(((squares[0].from[0] + squares[0].to[0]) * 0.5 - left_log[0]).abs() < 1.);
    let outline_near = |at: [f32; 2]| picked_segs.iter().filter(|seg| seg.marker == 1.
        && ((seg.from[0] + seg.to[0]) * 0.5 - at[0]).abs() <= 10.
        && ((seg.from[1] + seg.to[1]) * 0.5 - at[1]).abs() <= 10.).count();
    assert_eq!(outline_near(left_log), 4, "picked point has one outer outline around its square");
    assert_eq!(outline_near(right_log), 4, "unpicked point is drawn as an outline like vector_points");
    drag_doc(&mut s, &[[left_pt.x, left_pt.y], [left_pt.x, left_pt.y]]);
    assert_eq!(edge_choice(&s), "Nearest");
}

#[test]
fn perspective_side_arrows_sit_on_the_horizon_and_fall_back_when_horizon_leaves_view() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Perspective);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::ThreePoint } }).unwrap();
    let mid = page_middle(&s);
    let id = s.selected_ruler().unwrap().id;
    let tilted = layer_core::Perspective::new(
        layer_core::Affine::around(Point::default(), [1., 1.], 12f32.to_radians(), Point { x: mid.x, y: mid.y - 260. }),
        layer_core::PerspectivePoints::Three { left: Some(-2400.), right: Some(2400.), upright: Some(Point { x: 0., y: 2400. }) },
    );
    s.put_ruler(layer_core::Ruler::new(id, layer_core::RulerGeometry::Perspective(tilted))).unwrap();

    let view = s.logical_work_area();
    let view_mid_y = (view.min.y + view.max.y) * 0.5;
    let map = s.document_to_logical();
    let o = { let [x, y] = map(tilted.origin()); Point { x, y } };
    let u_doc = tilted.horizon_axis().unwrap();
    let u_next = { let [x, y] = map(Point { x: tilted.origin().x + u_doc.x, y: tilted.origin().y + u_doc.y }); Point { x, y } };
    let u_len = (u_next.x - o.x).hypot(u_next.y - o.y);
    let u = Point { x: (u_next.x - o.x) / u_len, y: (u_next.y - o.y) / u_len };

    let marks = s.perspective_away_marks(tilted);
    assert_eq!(marks.len(), 3, "Left, Right and Upright all have away arrows");
    for (slot, tip, wings) in &marks {
        if *slot < 2 {
            let perp = ((tip.x - o.x) * u.y - (tip.y - o.y) * u.x).abs();
            assert!(perp < 1., "side slot {slot} arrow tip sits on the tilted horizon (perp={perp})");
            assert!((tip.y - view_mid_y).abs() > 25., "side slot {slot} arrow follows moved horizon instead of view middle");
            let avg_tail = Point { x: (wings[0][0].x + wings[1][0].x) * 0.5, y: (wings[0][0].y + wings[1][0].y) * 0.5 };
            let aim_len = (tip.x - avg_tail.x).hypot(tip.y - avg_tail.y);
            let aim = Point { x: (tip.x - avg_tail.x) / aim_len, y: (tip.y - avg_tail.y) / aim_len };
            assert!((aim.x * u.x + aim.y * u.y).abs() > 0.99, "side slot {slot} arrow points along horizon");
        }
    }

    let offscreen_horizon = layer_core::Perspective::new(
        layer_core::Affine::translation(Point { x: mid.x, y: -5000. }),
        layer_core::PerspectivePoints::Two { left: Some(-2400.), right: Some(2400.) },
    );
    s.put_ruler(layer_core::Ruler::new(id, layer_core::RulerGeometry::Perspective(offscreen_horizon))).unwrap();
    let fallback_marks = s.perspective_away_marks(offscreen_horizon);
    assert_eq!(fallback_marks.len(), 2, "side arrows still appear via fallback when horizon is out of view");
}

#[test]
fn one_perspective_guide_works_per_layer_with_pause_layers_merge_and_semicolon() {
    let mut s = page_session();
    let base = s.engine.document().artwork.occurrences.id(s.engine.document().working.occurrence.unwrap());
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let top = s.engine.document().artwork.occurrences.id(s.engine.document().working.occurrence.unwrap());

    pick_ruler(&mut s, RulerKind::Perspective);
    invoke(&mut s, CommandId::CenterRuler);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } }).unwrap();
    let first = s.selected_ruler().unwrap();
    invoke(&mut s, CommandId::NewPerspectiveRuler);
    let second = s.selected_ruler().unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(second.geometry, first.geometry, "New perspective guide keeps horizon, uprights and points");
    assert!(!guides(&s).iter().find(|r| r.id == first.id).unwrap().paused, "first stays unpaused when second shares layer");
    assert!(!guides(&s).iter().find(|r| r.id == second.id).unwrap().paused);
    assert!(s.guide_works(&second) && !s.guide_works(&first), "second works while first rests in gray");

    s.dispatch(UiAction::Ruler { action: RulerAction::Layer { layer: top } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: first.id } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::Layer { layer: base } }).unwrap();
    assert!(guides(&s).iter().all(|r| !r.paused), "separate layers let both stay active");

    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(s.engine.document().artwork.occurrences.resolve(top.unwrap()).unwrap()), mask: false } }).unwrap();
    assert_eq!(s.engine.document().page_guide(s.active_guide()).map(|r| r.id), Some(second.id));
    invoke(&mut s, CommandId::MergeDown);
    s.frame(1, 1).unwrap();
    assert!(guides(&s).iter().all(|r| !r.paused), "merging layers does not auto-pause perspective guides");
    assert_eq!(guides(&s).iter().filter(|r| s.guide_works(r)).count(), 1, "merging layers leaves one working perspective guide");

    invoke(&mut s, CommandId::Brush);
    key(&mut s, ";", true, false, false);
    assert!(!s.rulers.snapping);
    key(&mut s, ";", false, false, false);
    assert!(!s.rulers.snapping);
    key(&mut s, ";", true, false, false);
    key(&mut s, ";", false, false, false);
    assert!(s.rulers.snapping);
}

#[test]
fn paused_unsnapped_hidden_and_hidden_layer_perspective_guides() {
    let mut s = page_session();
    let base_occ = s.engine.document().working.occurrence.unwrap();
    let base_id = s.engine.document().artwork.occurrences.id(base_occ);
    layer(&mut s, LayerAction::New { group: false, clipped: false });
    let top_occ = s.engine.document().working.occurrence.unwrap();

    pick_ruler(&mut s, RulerKind::Perspective);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } }).unwrap();
    invoke(&mut s, CommandId::Brush);

    let quiet_color = (layer_render::CursorSegment::guide([0., 0.], [1., 1.], [0x77, 0x76, 0x7b], 1., 1.).distance as u32) >> 6;
    let active_color = (layer_render::CursorSegment::guide([0., 0.], [1., 1.], [0x1c, 0x71, 0xd8], 1., 1.).distance as u32) >> 6;
    let inspect = |s: &mut UiSession<Recorder>| {
        let p = on_surface(s, Point { x: 400., y: 350. });
        let e = layer_engine::PenEvent {
            device_id: 1, sequence: 1, phase: PenPhase::Hover, surface_position: p,
            pressure: 0., tilt_radians: [0.; 2], twist_radians: 0., distance: 0., timestamp_ns: 1_000_000,
            tool: layer_engine::ToolKind::Pen, view_revision: s.state.camera.revision, flags: layer_engine::SampleFlags::PRIMARY,
        };
        s.cursor_input(Some(e));
        let mut segs = Vec::new();
        s.append_ruler_overlay(&mut segs);
        let strong = segs.iter().filter(|seg| seg.marker < 0. && (seg.distance as u32 & 63) >= 62).count();
        let live = segs.iter().filter(|seg| seg.marker == 0.).count();
        let faint = segs.iter().filter(|seg| seg.marker < 0. && (seg.distance as u32 & 63) < 40).count();
        let colors: Vec<_> = segs.iter().filter(|seg| seg.marker < 0.).map(|seg| (seg.distance as u32) >> 6).collect();
        (segs.len(), strong + live, faint, colors)
    };

    let (_, strong, faint, colors) = inspect(&mut s);
    assert_eq!(strong, 4, "active: horizon + 3 hover directions");
    assert!(faint >= 10 && colors.iter().all(|&c| c == active_color));

    invoke(&mut s, CommandId::SnapRulers);
    let (_, strong, faint, colors) = inspect(&mut s);
    assert_eq!(strong, 1, "snap off: horizon only, no hover lines");
    assert!(faint >= 10 && colors.iter().all(|&c| c == quiet_color), "snap off draws fan and horizon in quiet gray");
    invoke(&mut s, CommandId::SnapRulers);

    pick_ruler(&mut s, RulerKind::Perspective);
    invoke(&mut s, CommandId::PauseRuler);
    invoke(&mut s, CommandId::Brush);
    let (_, strong, faint, colors) = inspect(&mut s);
    assert_eq!(strong, 1, "paused: horizon only, no hover lines");
    assert!(faint >= 10 && colors.iter().all(|&c| c == quiet_color), "paused draws fan and horizon in quiet gray");
    pick_ruler(&mut s, RulerKind::Perspective);
    invoke(&mut s, CommandId::PauseRuler);

    invoke(&mut s, CommandId::ShowRulers);
    invoke(&mut s, CommandId::Brush);
    assert_eq!(inspect(&mut s).0, 0, "Show guides off hides everything");
    invoke(&mut s, CommandId::ShowRulers);

    pick_ruler(&mut s, RulerKind::Symmetry);
    s.dispatch(UiAction::Ruler { action: RulerAction::Layer { layer: base_id } }).unwrap();
    pick_ruler(&mut s, RulerKind::Perspective);
    s.dispatch(UiAction::Ruler { action: RulerAction::Layer { layer: base_id } }).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Visibility { id: occurrence_token(base_occ), value: false } }).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(base_occ), mask: false } }).unwrap();
    invoke(&mut s, CommandId::Brush);
    assert!(s.working_symmetry().is_some(), "symmetry stays active on its own hidden layer");
    let (_, strong_hidden_active, faint_hidden_active, colors_hidden_active) = inspect(&mut s);
    assert_eq!(strong_hidden_active, 5, "perspective matches symmetry on its own hidden layer: symmetry axis + horizon + 3 hover directions");
    assert!(faint_hidden_active >= 10 && colors_hidden_active.iter().all(|&c| c == active_color));

    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(top_occ), mask: false } }).unwrap();
    assert!(s.working_symmetry().is_none(), "symmetry bound to hidden base layer rests on visible top layer");
    let (_, strong_other, faint_other, colors_other) = inspect(&mut s);
    assert_eq!(strong_other, 2, "guide bound to hidden base layer rests on visible top layer: symmetry axis + horizon only");
    assert!(faint_other >= 10 && colors_other.iter().all(|&c| c == quiet_color));
}

#[test]
fn switching_layers_selects_the_leading_exclusive_guide_while_manual_choice_sticks() {
    let mut s = page_session();
    let layer_a = s.engine.document().working.occurrence.unwrap();
    let layer_a_id = s.engine.document().artwork.occurrences.id(layer_a);
    invoke(&mut s, CommandId::AddLayer);
    let layer_b = s.engine.document().working.occurrence.unwrap();
    let layer_b_id = s.engine.document().artwork.occurrences.id(layer_b);
    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(layer_a), mask: false } }).unwrap();

    pick_ruler(&mut s, RulerKind::Perspective);
    s.dispatch(UiAction::Ruler { action: RulerAction::Layer { layer: layer_a_id } }).unwrap();
    let guide_a = s.selected_ruler().unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(layer_b), mask: false } }).unwrap();
    invoke(&mut s, CommandId::NewPerspectiveRuler);
    let guide_b = s.selected_ruler().unwrap();
    assert_ne!(guide_a.id, guide_b.id);
    assert_eq!(guide_b.layer, layer_b_id);
    assert!(!s.engine.document().rulers().find(|r| r.id == guide_a.id).unwrap().paused);

    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(layer_a), mask: false } }).unwrap();
    assert_eq!(s.selected_ruler().map(|r| r.id), Some(guide_a.id));

    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(layer_b), mask: false } }).unwrap();
    assert_eq!(s.selected_ruler().map(|r| r.id), Some(guide_b.id));

    let before_a = s.engine.document().rulers().find(|r| r.id == guide_a.id).unwrap();
    let before_b = s.engine.document().rulers().find(|r| r.id == guide_b.id).unwrap();
    guide_drag(&mut s, &[[250., 450.], [340., 360.]]);
    assert_eq!(s.engine.document().rulers().find(|r| r.id == guide_a.id).unwrap(), before_a);
    assert_ne!(s.engine.document().rulers().find(|r| r.id == guide_b.id).unwrap(), before_b);

    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: guide_a.id } }).unwrap();
    assert_eq!(s.selected_ruler().map(|r| r.id), Some(guide_a.id));
    s.force_refresh_document_for_test();
    assert_eq!(s.selected_ruler().map(|r| r.id), Some(guide_a.id));

    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(layer_a), mask: false } }).unwrap();
    assert_eq!(s.selected_ruler().map(|r| r.id), Some(guide_a.id));
    invoke(&mut s, CommandId::ShowRulers);
    assert!(!s.rulers.visible);
    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(layer_b), mask: false } }).unwrap();
    assert!(!s.rulers.visible && s.rulers.selected == Some(guide_b.id));
    invoke(&mut s, CommandId::ShowRulers);

    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(layer_a), mask: false } }).unwrap();
    pick_ruler(&mut s, RulerKind::Symmetry);
    s.dispatch(UiAction::Ruler { action: RulerAction::Layer { layer: layer_a_id } }).unwrap();
    let sym_a = s.selected_ruler().unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(layer_b), mask: false } }).unwrap();
    invoke(&mut s, CommandId::NewSymmetryRuler);
    let sym_b = s.selected_ruler().unwrap();
    assert_eq!(sym_b.layer, layer_b_id);
    assert!(!s.engine.document().rulers().find(|r| r.id == sym_a.id).unwrap().paused);
    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(layer_a), mask: false } }).unwrap();
    assert_eq!(s.selected_ruler().map(|r| r.id), Some(sym_a.id));
    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(layer_b), mask: false } }).unwrap();
    assert_eq!(s.selected_ruler().map(|r| r.id), Some(sym_b.id));
}

#[test]
fn new_exclusive_guide_inherits_leading_layer_scope_and_undoes_in_one_step() {
    for (kind, new_cmd) in [
        (RulerKind::Perspective, CommandId::NewPerspectiveRuler),
        (RulerKind::Symmetry, CommandId::NewSymmetryRuler),
    ] {
        let mut s = page_session();
        let layer_a = s.engine.document().working.occurrence.unwrap();
        let layer_a_id = s.engine.document().artwork.occurrences.id(layer_a);
        s.dispatch(UiAction::Layer { action: LayerAction::New { group: true, clipped: false } }).unwrap();
        let folder = s.engine.document().working.occurrence.unwrap();
        let folder_id = s.engine.document().artwork.occurrences.id(folder);
        s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        let child_1 = s.engine.document().working.occurrence.unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        let child_2 = s.engine.document().working.occurrence.unwrap();
        assert_eq!(s.engine.document().scene().parent(child_1), Some(folder));
        assert_eq!(s.engine.document().scene().parent(child_2), Some(folder));

        let ruler_of = |s: &UiSession<Recorder>, id| s.engine.document().rulers().find(|r| r.id == id);

        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(layer_a), mask: false } }).unwrap();
        pick_ruler(&mut s, kind);
        let all_1 = s.selected_ruler().unwrap();
        assert_eq!(all_1.layer, None);
        invoke(&mut s, new_cmd);
        let all_2 = s.selected_ruler().unwrap();
        assert_eq!(all_2.layer, None, "{kind:?}: replacing all-layers guide stays all-layers");
        assert_eq!(ruler_of(&s, all_1.id).unwrap().paused, kind.exclusive());
        assert!(s.guide_works(&all_2) && !s.guide_works(&all_1));
        invoke(&mut s, CommandId::Undo);
        assert!(ruler_of(&s, all_2.id).is_none());
        assert!(!ruler_of(&s, all_1.id).unwrap().paused && s.guide_works(&ruler_of(&s, all_1.id).unwrap()), "{kind:?}: undo wakes replaced all-layers guide");

        s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: all_1.id } }).unwrap();
        s.dispatch(UiAction::Ruler { action: RulerAction::Layer { layer: layer_a_id } }).unwrap();
        invoke(&mut s, new_cmd);
        let one_2 = s.selected_ruler().unwrap();
        assert_eq!(one_2.layer, layer_a_id, "{kind:?}: replacing single-layer guide keeps that layer");
        assert_eq!(ruler_of(&s, all_1.id).unwrap().paused, kind.exclusive());
        assert!(s.guide_works(&one_2) && !s.guide_works(&all_1));
        invoke(&mut s, CommandId::Undo);
        assert!(ruler_of(&s, one_2.id).is_none());
        assert!(!ruler_of(&s, all_1.id).unwrap().paused && s.guide_works(&ruler_of(&s, all_1.id).unwrap()), "{kind:?}: undo wakes replaced single-layer guide");

        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(child_1), mask: false } }).unwrap();
        s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: all_1.id } }).unwrap();
        s.dispatch(UiAction::Ruler { action: RulerAction::Layer { layer: folder_id } }).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(child_2), mask: false } }).unwrap();
        invoke(&mut s, new_cmd);
        let folder_2 = s.selected_ruler().unwrap();
        assert_eq!(folder_2.layer, folder_id, "{kind:?}: replacing folder guide from sibling keeps folder");
        assert_eq!(ruler_of(&s, all_1.id).unwrap().paused, kind.exclusive());
        assert!(s.guide_works(&folder_2) && !s.guide_works(&all_1));
        invoke(&mut s, CommandId::Undo);
        assert!(ruler_of(&s, folder_2.id).is_none());
        assert!(!ruler_of(&s, all_1.id).unwrap().paused && s.guide_works(&ruler_of(&s, all_1.id).unwrap()), "{kind:?}: undo wakes replaced folder guide");

        s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: all_1.id } }).unwrap();
        invoke(&mut s, CommandId::PauseRuler);
        assert!(s.engine.document().rulers().all(|r| r.paused));
        invoke(&mut s, new_cmd);
        let fresh = s.selected_ruler().unwrap();
        assert_eq!(fresh.layer, None, "{kind:?}: all paused gives all layers");
    }
}

#[test]
fn choosing_two_points_from_stripped_three_points_updates_the_bar() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Perspective);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::ThreePoint } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::DeletePerspectivePoint { slot: 2 } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::DeletePerspectivePoint { slot: 0 } }).unwrap();
    let bar_label = |s: &UiSession<Recorder>| s.state.canvas_bar.as_ref().unwrap().items.iter().find_map(|i| (!i.label.is_empty()).then(|| i.label.to_string())).unwrap();
    assert_eq!(bar_label(&s), "1 point");
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } }).unwrap();
    assert_eq!(bar_label(&s), "2 points");
}

fn setup_perspective(s: &mut UiSession<Recorder>, preset: layer_core::PerspectivePreset) -> layer_core::Perspective {
    pick_ruler(s, RulerKind::Perspective);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset } }).unwrap();
    s.selected_ruler().unwrap().geometry.perspective().unwrap()
}

fn pick_figure(s: &mut UiSession<Recorder>, shape: FigureShape, paint: FigurePaint) {
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape, paint } } }).unwrap();
}

fn shape_pen_at(s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, doc: [f32; 2], time_ns: u64) {
    let mut e = event(s, seq, phase, if matches!(phase, PenPhase::Hover | PenPhase::Up) { 0. } else { 1. });
    e.device_id = 1;
    e.timestamp_ns = time_ns;
    e.surface_position = on_surface(s, Point { x: doc[0], y: doc[1] });
    if phase == PenPhase::Hover { s.cursor_input(Some(e)); } else { s.pen(e); }
}

fn drag_shape(s: &mut UiSession<Recorder>, pts: &[[f32; 2]]) {
    shape_pen_at(s, 1, PenPhase::Down, pts[0], 1_000_000);
    for (i, &pt) in pts[1..].iter().enumerate() {
        shape_pen_at(s, 2 + i as u64, PenPhase::Move, pt, 2_000_000 + i as u64 * 1_000_000);
    }
    shape_pen_at(s, 50, PenPhase::Up, *pts.last().unwrap(), 90_000_000);
    s.frame(91_000_000, 91_000_000).unwrap();
}

fn baked_path_points(s: &UiSession<Recorder>) -> Vec<Point> {
    let (_, op) = s.engine.backend().pending_operations.last().unwrap();
    let layer_core::RasterOperationKind::Bake { scene, .. } = &op.kind else { panic!("expected Bake, got {:?}", op.kind) };
    let path = scene.artwork.vectors.iter().next().unwrap().2.paths().next().unwrap().1;
    let mut pts = Vec::new();
    for seg in path.geometry.segments() { seg.flatten(0.25, |p, _| pts.push(Point { x: p[0] as f32, y: p[1] as f32 })); }
    pts
}

#[test]
fn perspective_shape_bend_vs_start_hook_and_return_to_start() {
    let mut s = page_session();
    let guide = setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    let unit = s.ruler_unit();
    let start = Point { x: 420., y: 680. };
    let targets = guide.targets();
    let d_left = layer_core::Perspective::target_direction(targets[0], start).unwrap();
    let d_right = layer_core::Perspective::target_direction(targets[1], start).unwrap();
    let elbow = Point { x: start.x + d_left.x * 36. * unit, y: start.y + d_left.y * 36. * unit };
    let bent_end = Point { x: elbow.x + d_right.x * 40. * unit, y: elbow.y + d_right.y * 40. * unit };

    shape_pen_at(&mut s, 1, PenPhase::Down, [start.x, start.y], 10_000_000);
    shape_pen_at(&mut s, 2, PenPhase::Move, [start.x + d_left.x * 16. * unit, start.y + d_left.y * 16. * unit], 20_000_000);
    shape_pen_at(&mut s, 3, PenPhase::Move, [elbow.x, elbow.y], 30_000_000);
    let mut leg_overlay = Vec::new();
    s.append_ruler_overlay(&mut leg_overlay);
    let strong_leg = leg_overlay.iter().filter(|seg| seg.marker == 0.).count();
    assert_eq!(strong_leg, 3, "first leg + 2 remaining striped lines at elbow");

    shape_pen_at(&mut s, 4, PenPhase::Move, [bent_end.x, bent_end.y], 40_000_000);
    assert_eq!(s.shape_face(start, bent_end, false).map(|(f, _, _)| f), Some(layer_core::PerspectiveFace::Floor));
    let mut face_overlay = Vec::new();
    s.append_ruler_overlay(&mut face_overlay);
    assert_eq!(face_overlay.iter().filter(|seg| seg.marker == 0.).count(), 2, "2 striped face lines");

    let t_back = 100_000_000u64;
    shape_pen_at(&mut s, 5, PenPhase::Move, [start.x + 2. * unit, start.y], t_back);
    s.frame(t_back, t_back).unwrap();
    assert!(s.current_figure().is_some());
    s.frame(t_back + 200_000_000, t_back + 200_000_000).unwrap();
    assert!(s.current_figure().is_none(), "ReturnToStart clears shape preview");
    let mut reset_overlay = Vec::new();
    s.append_ruler_overlay(&mut reset_overlay);
    assert_eq!(reset_overlay.iter().filter(|seg| seg.marker == 0.).count(), 3, "3 striped directions after ReturnToStart");

    let wall_end = Point { x: start.x + d_right.x * 50. * unit, y: start.y - 60. * unit };
    shape_pen_at(&mut s, 6, PenPhase::Move, [wall_end.x, wall_end.y], t_back + 210_000_000);
    assert_eq!(s.shape_face(start, wall_end, false).map(|(f, _, _)| f), Some(layer_core::PerspectiveFace::Right));
    let before_ops = s.engine.backend().pending_operations.len();
    shape_pen_at(&mut s, 7, PenPhase::Move, [start.x + 2. * unit, start.y], t_back + 220_000_000);
    shape_pen_at(&mut s, 8, PenPhase::Up, [start.x + 2. * unit, start.y], t_back + 230_000_000);
    assert_eq!(s.engine.backend().pending_operations.len(), before_ops, "lifting near start discards shape");

    let perp_left = Point { x: -d_left.y, y: d_left.x };
    let hook = Point { x: start.x + d_left.x * 12. * unit + perp_left.x * 10. * unit, y: start.y + d_left.y * 12. * unit + perp_left.y * 10. * unit };
    let hook_end = Point { x: start.x + d_left.x * 50. * unit, y: start.y - 50. * unit };
    shape_pen_at(&mut s, 20, PenPhase::Down, [start.x, start.y], 500_000_000);
    shape_pen_at(&mut s, 21, PenPhase::Move, [hook.x, hook.y], 510_000_000);
    shape_pen_at(&mut s, 22, PenPhase::Move, [elbow.x, elbow.y], 520_000_000);
    shape_pen_at(&mut s, 23, PenPhase::Move, [hook_end.x, hook_end.y], 530_000_000);
    assert_eq!(s.shape_face(start, hook_end, false).map(|(f, _, _)| f), Some(layer_core::PerspectiveFace::Left), "hook at start never bends onto floor");
    shape_pen_at(&mut s, 24, PenPhase::Cancel, [hook_end.x, hook_end.y], 540_000_000);
}

#[test]
fn perspective_shape_same_outline_for_preview_paint_vector_and_selection() {
    let mut s = page_session();
    let guide = setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    let horizon_y = guide.origin().y;
    let start = [360., 700.];
    let end = [520., 560.];

    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    shape_pen_at(&mut s, 1, PenPhase::Down, start, 1_000_000);
    shape_pen_at(&mut s, 2, PenPhase::Move, end, 2_000_000);
    let preview = s.figure_guide(&s.current_figure().unwrap());
    assert_eq!(preview.len(), 4);
    assert!(preview.iter().any(|p| (p.y - start[1]).abs() > 1. && (p.y - end[1]).abs() > 1.), "perspective quad is not axis-aligned: {preview:?}");
    shape_pen_at(&mut s, 3, PenPhase::Up, end, 3_000_000);
    s.frame(4_000_000, 4_000_000).unwrap();
    let painted = baked_path_points(&s);
    assert_eq!(preview.len(), painted.len());
    for (a, b) in preview.iter().zip(&painted) { assert!(a.distance(*b) < 1e-3, "preview vs paint: {a:?} vs {b:?}"); }

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Selection { kind: SelectionTool::Rectangle } } }).unwrap();
    drag_shape(&mut s, &[start, end]);
    let sel_pts = s.engine.document().working.selection.as_ref().unwrap().contours()[0].clone();
    assert_eq!(sel_pts.len(), preview.len());
    for (a, b) in preview.iter().zip(sel_pts.iter()) { assert!(a.distance(*b) < 1e-3, "preview vs selection: {a:?} vs {b:?}"); }

    s.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
    let vec_layer = s.engine.document().working.occurrence.unwrap();
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    drag_shape(&mut s, &[start, end]);
    let vec_path = s.engine.document().scene().vector_layer(vec_layer).unwrap().paths().next().unwrap().1.clone();
    assert!(vec_path.shape.is_none());
    let vec_pts: Vec<Point> = vec_path.geometry.subpaths()[0].anchors().map(|a| Point { x: a.point()[0] as f32, y: a.point()[1] as f32 }).collect();
    assert_eq!(vec_pts.len(), 4);
    for a in &preview { assert!(vec_pts.iter().any(|b| a.distance(*b) < 1e-3), "preview vs vector: {a:?} not in {vec_pts:?}"); }

    invoke(&mut s, CommandId::FigureSquare);
    assert!(s.command(CommandId::FigureSquare).selected);
    pick_figure(&mut s, FigureShape::Ellipse, FigurePaint::Outline);
    drag_shape(&mut s, &[start, end]);
    let wheel = s.engine.document().scene().vector_layer(vec_layer).unwrap().paths().next().unwrap().1.clone();
    assert!(matches!(wheel.shape.as_deref(), Some(layer_core::authored::vector::LiveShape { kind: layer_core::authored::vector::ShapeKind::Ellipse, .. })), "wheel on wall stays an editable Ellipse");
    invoke(&mut s, CommandId::FigureSquare);

    s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
    let clip_sel = layer_core::Selection::polygon(vec![Point { x: 0., y: 0. }, Point { x: 450., y: 0. }, Point { x: 450., y: 800. }, Point { x: 0., y: 800. }]).unwrap();
    let mut working = s.engine.document().working.clone();
    working.selection = Some(clip_sel.clone());
    s.engine.apply_edit(layer_core::Edit::Working(working)).unwrap();
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Fill);
    drag_shape(&mut s, &[start, end]);
    assert_eq!(s.engine.backend().pending_operations.last().unwrap().1.coverage.selection.as_ref(), Some(&clip_sel), "paint shape obeys selection");

    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
    shape_pen_at(&mut s, 10, PenPhase::Hover, [400., 600.], 10_000_000);
    let mut cursor = CanvasCursor::default();
    s.update_canvas_cursor(&mut cursor);
    assert_eq!(cursor.mode, CursorShape::Cross, "transparent color blocks perspective shape on paint layer");
    let undo_before = s.engine.undo_len();
    drag_shape(&mut s, &[start, end]);
    assert_eq!(s.engine.undo_len(), undo_before);
    assert!(s.engine.backend().pending_operations.is_empty());
    assert!(s.state.notice.is_some());
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Foreground } }).unwrap();

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveFace { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    shape_pen_at(&mut s, 30, PenPhase::Down, [400., 700.], 30_000_000);
    shape_pen_at(&mut s, 31, PenPhase::Move, [520., horizon_y - 120.], 31_000_000);
    let held = s.figure_guide(&s.current_figure().unwrap());
    assert_eq!(held.len(), 4);
    assert!(held.iter().all(|p| p.y.is_finite() && p.y > horizon_y), "floor end held short of horizon: {held:?}");
    shape_pen_at(&mut s, 32, PenPhase::Cancel, [520., horizon_y - 120.], 32_000_000);

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Selection { kind: SelectionTool::Rectangle } } }).unwrap();
    invoke(&mut s, CommandId::SelectionFromCenter);
    drag_shape(&mut s, &[[400., 700.], [460., 660.]]);
    let centered = s.engine.document().working.selection.as_ref().unwrap().contours()[0].clone();
    assert!(centered.iter().any(|p| p.y > 700.) && centered.iter().any(|p| p.y < 700.), "From Center grows across start on face");
    invoke(&mut s, CommandId::SelectionFromCenter);

    invoke(&mut s, CommandId::SelectionFixedSize);
    s.dispatch(UiAction::SetToolSetting { id: "selection_width".into(), value: 120. }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "selection_height".into(), value: 80. }).unwrap();
    assert!(s.state.tool_extra.iter().all(|o| !matches!(o, ToolOption::Choice { id: "perspective-face", .. })), "Fixed Size hides Face");
    drag_shape(&mut s, &[[300., 600.], [360., 650.]]);
    let fixed = s.engine.document().working.selection.as_ref().unwrap().contours()[0].clone();
    let want_fixed = [Point { x: 300., y: 600. }, Point { x: 420., y: 600. }, Point { x: 420., y: 680. }, Point { x: 300., y: 680. }];
    assert_eq!(fixed.len(), 4);
    for (a, b) in fixed.iter().zip(want_fixed) { assert!(a.distance(b) < 1e-3, "fixed size: {a:?} vs {b:?}"); }
    invoke(&mut s, CommandId::SelectionFixedSize);
}

#[test]
fn perspective_face_setting_labels_flip_hover_shared_rule_and_flat_fallback() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::OnePoint);
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    let face_labels = |s: &UiSession<Recorder>| -> Option<Vec<(String, Option<layer_core::PerspectiveFace>)>> {
        s.state.tool_extra.iter().find_map(|o| match o {
            ToolOption::Choice { id: "perspective-face", items, .. } => Some(items.iter().map(|i| {
                let UiAction::Ruler { action: RulerAction::PerspectiveFace { face } } = i.action else { panic!() };
                (i.label.to_string(), face)
            }).collect()),
            _ => None,
        })
    };
    assert_eq!(
        face_labels(&s).unwrap(),
        vec![
            ("Auto".into(), None),
            ("Floor".into(), Some(layer_core::PerspectiveFace::Floor)),
            ("Side wall".into(), Some(layer_core::PerspectiveFace::Left)),
            ("Front".into(), Some(layer_core::PerspectiveFace::Right)),
        ],
    );

    pick_ruler(&mut s, RulerKind::Perspective);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } }).unwrap();
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    assert_eq!(
        face_labels(&s).unwrap(),
        vec![
            ("Auto".into(), None),
            ("Floor".into(), Some(layer_core::PerspectiveFace::Floor)),
            ("Left wall".into(), Some(layer_core::PerspectiveFace::Left)),
            ("Right wall".into(), Some(layer_core::PerspectiveFace::Right)),
        ],
    );
    invoke(&mut s, CommandId::FlipImageHorizontal);
    assert_eq!(
        face_labels(&s).unwrap(),
        vec![
            ("Auto".into(), None),
            ("Floor".into(), Some(layer_core::PerspectiveFace::Floor)),
            ("Left wall".into(), Some(layer_core::PerspectiveFace::Right)),
            ("Right wall".into(), Some(layer_core::PerspectiveFace::Left)),
        ],
        "flipping the image swaps Left wall and Right wall with display_slots",
    );
    invoke(&mut s, CommandId::FlipImageHorizontal);

    shape_pen_at(&mut s, 1, PenPhase::Hover, [400., 680.], 1_000_000);
    let count_strong = |s: &UiSession<Recorder>| {
        let mut segs = Vec::new();
        s.append_ruler_overlay(&mut segs);
        segs.iter().filter(|seg| seg.marker == 0.).count()
    };
    assert_eq!(count_strong(&s), 3, "hover with shape tool shows 3 striped directions");
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveFace { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    assert_eq!(count_strong(&s), 2, "locked Face hover shows 2 striped face lines");

    let guide = s.working_perspective().unwrap();
    let horizon_y = guide.origin().y;
    shape_pen_at(&mut s, 2, PenPhase::Down, [400., horizon_y], 2_000_000);
    shape_pen_at(&mut s, 3, PenPhase::Move, [520., horizon_y + 80.], 3_000_000);
    let flat_guide = s.figure_guide(&s.current_figure().unwrap());
    let want_flat = [Point { x: 400., y: horizon_y }, Point { x: 520., y: horizon_y }, Point { x: 520., y: horizon_y + 80. }, Point { x: 400., y: horizon_y + 80. }];
    assert_eq!(flat_guide.len(), 4);
    for (a, b) in flat_guide.iter().zip(want_flat) { assert!(a.distance(b) < 1e-3, "edge-on start draws flat: {a:?} vs {b:?}"); }
    shape_pen_at(&mut s, 4, PenPhase::Cancel, [520., horizon_y + 80.], 4_000_000);

    invoke(&mut s, CommandId::SnapRulers);
    assert!(face_labels(&s).is_none(), "Snap off hides Face");
    assert!(s.hover_ruler_constraint().is_none(), "Snap off hides hover lines");
    invoke(&mut s, CommandId::SnapRulers);
    assert!(face_labels(&s).is_some());

    pick_ruler(&mut s, RulerKind::Perspective);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveDirection { slot: 0 } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveDirection { slot: 1 } }).unwrap();
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    drag_shape(&mut s, &[[200., 200.], [340., 300.]]);
    assert!(matches!(s.engine.backend().pending_operations.last().unwrap().1.kind, layer_core::RasterOperationKind::Figure(_)), "<2 directions draws flat");

    invoke(&mut s, CommandId::FigureSquare);
    for shape in [FigureShape::Rectangle, FigureShape::Ellipse, FigureShape::Polygon, FigureShape::Star] {
        pick_figure(&mut s, shape, FigurePaint::Outline);
        shape_pen_at(&mut s, 10, PenPhase::Down, [200., 200.], 10_000_000);
        shape_pen_at(&mut s, 11, PenPhase::Move, [360., 260.], 11_000_000);
        let fig = s.current_figure().unwrap();
        assert!(((fig.end.x - fig.start.x).abs() - (fig.end.y - fig.start.y).abs()).abs() < 1e-3, "{shape:?}: 1:1 constrains flat");
        shape_pen_at(&mut s, 12, PenPhase::Cancel, [360., 260.], 12_000_000);
    }
}

#[test]
fn line_and_path_follow_every_ruler_and_snapped_tap_stays_a_corner() {
    let put_single = |s: &mut UiSession<Recorder>, geometry: layer_core::RulerGeometry| {
        let r = layer_core::Ruler::new(layer_core::authored::PortableId::random(), geometry);
        s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
        s.sync_ruler_snapping();
    };

    for case in ["straight", "parallel", "radial", "perspective"] {
        let mut s = page_session();
        match case {
            "straight" => put_single(&mut s, layer_core::RulerGeometry::Straight { start: Point { x: 100., y: 400. }, end: Point { x: 900., y: 400. }, parallel: false }),
            "parallel" => put_single(&mut s, layer_core::RulerGeometry::Straight { start: Point { x: 100., y: 200. }, end: Point { x: 900., y: 200. }, parallel: true }),
            "radial" => put_single(&mut s, layer_core::RulerGeometry::Radial { center: Point { x: 200., y: 400. } }),
            _ => { setup_perspective(&mut s, layer_core::PerspectivePreset::OnePoint); }
        }
        pick_figure(&mut s, FigureShape::Line, FigurePaint::Outline);
        let start = if case == "straight" { [300., 404.] } else { [400., 400.] };
        let end = [600., 430.];
        drag_shape(&mut s, &[start, end]);
        let layer_core::RasterOperationKind::Figure(fig) = &s.engine.backend().pending_operations.last().unwrap().1.kind else { panic!("expected Figure") };
        if case == "straight" {
            assert!((fig.start.y - 400.).abs() < 1e-3 && (fig.end.y - 400.).abs() < 1e-3, "Straight puts both ends on the ruler: {fig:?}");
        } else {
            assert!((fig.start.y - 400.).abs() < 1e-3 && (fig.end.y - 400.).abs() < 1e-3, "{case} snaps Line along direction: {fig:?}");
        }

        s.interaction.modifiers.shift = true;
        drag_shape(&mut s, &[[400., 400.], [520., 515.]]);
        let layer_core::RasterOperationKind::Figure(shifted) = &s.engine.backend().pending_operations.last().unwrap().1.kind else { panic!() };
        assert!(((shifted.end.x - shifted.start.x).abs() - (shifted.end.y - shifted.start.y).abs()).abs() < 1e-2, "{case}: Shift 45° wins");
        s.interaction.modifiers.shift = false;

        s.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
        let vec_layer = s.engine.document().working.occurrence.unwrap();
        pick_figure(&mut s, FigureShape::Path, FigurePaint::Outline);
        let p0 = if case == "straight" { [300., 404.] } else { [400., 400.] };
        let p1 = [600., 460.];
        shape_pen_at(&mut s, 10, PenPhase::Down, p0, 10_000_000);
        shape_pen_at(&mut s, 11, PenPhase::Up, p0, 11_000_000);
        shape_pen_at(&mut s, 12, PenPhase::Hover, p1, 12_000_000);
        let mut hover_segs = Vec::new();
        s.append_vector_path_overlay(&mut hover_segs);
        let preview_to = hover_segs.last().unwrap().to;
        shape_pen_at(&mut s, 13, PenPhase::Down, p1, 13_000_000);
        shape_pen_at(&mut s, 14, PenPhase::Up, p1, 14_000_000);
        s.finish_vector_path(false).unwrap();
        let path = s.engine.document().scene().vector_layer(vec_layer).unwrap().paths().next().unwrap().1.clone();
        let a0 = path.geometry.subpaths()[0].anchor(0);
        let a1 = path.geometry.subpaths()[0].anchor(1);
        assert_eq!(a1.in_handle(), [0., 0.], "{case}: snapped tap stays a corner (in)");
        assert_eq!(a1.out_handle(), [0., 0.], "{case}: snapped tap stays a corner (out)");
        if case == "straight" { assert!((a0.point()[1] - 400.).abs() < 1e-3); }
        assert!((a1.point()[1] - a0.point()[1]).abs() < 1e-3, "{case}: Path follows ruler direction: {a0:?} -> {a1:?}");
        let placed_logical = s.document_to_logical()(Point { x: a1.point()[0] as f32, y: a1.point()[1] as f32 });
        assert!((preview_to[0] - placed_logical[0]).hypot(preview_to[1] - placed_logical[1]) < 1., "{case}: hover preview matches placed anchor");
    }

    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::OnePoint);
    s.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
    let vec_layer = s.engine.document().working.occurrence.unwrap();
    pick_figure(&mut s, FigureShape::Path, FigurePaint::Outline);
    shape_pen_at(&mut s, 1, PenPhase::Down, [300., 600.], 1_000_000);
    shape_pen_at(&mut s, 2, PenPhase::Up, [300., 600.], 2_000_000);
    shape_pen_at(&mut s, 3, PenPhase::Down, [500., 635.], 3_000_000);
    shape_pen_at(&mut s, 4, PenPhase::Move, [540., 635.], 4_000_000);
    shape_pen_at(&mut s, 5, PenPhase::Up, [540., 635.], 5_000_000);
    shape_pen_at(&mut s, 6, PenPhase::Down, [575., 712.], 6_000_000);
    shape_pen_at(&mut s, 7, PenPhase::Up, [575., 712.], 7_000_000);
    shape_pen_at(&mut s, 8, PenPhase::Down, [301., 601.], 8_000_000);
    shape_pen_at(&mut s, 9, PenPhase::Up, [301., 601.], 9_000_000);
    let path = s.engine.document().scene().vector_layer(vec_layer).unwrap().paths().next().unwrap().1.clone();
    assert!(path.geometry.subpaths()[0].closed, "closing at first anchor wins over snapping");
    let a1 = path.geometry.subpaths()[0].anchor(1);
    let a2 = path.geometry.subpaths()[0].anchor(2);
    assert!((a1.point()[0] - 500.).hypot(a1.point()[1] - 635.) < 1e-3, "curve anchor moves to raw press off guide: {:?}", a1.point());
    assert!(a1.out_handle()[0].hypot(a1.out_handle()[1]) > 20., "dragging after snapped press creates curve handle");
    assert!((a2.point()[0] - 575.).hypot(a2.point()[1] - 712.) < 1e-3, "point after curve stays free");

    s.interaction.modifiers.shift = true;
    shape_pen_at(&mut s, 20, PenPhase::Down, [300., 400.], 20_000_000);
    shape_pen_at(&mut s, 21, PenPhase::Up, [300., 400.], 21_000_000);
    shape_pen_at(&mut s, 22, PenPhase::Down, [500., 412.], 22_000_000);
    shape_pen_at(&mut s, 23, PenPhase::Move, [540., 412.], 23_000_000);
    shape_pen_at(&mut s, 24, PenPhase::Up, [540., 412.], 24_000_000);
    s.interaction.modifiers.shift = false;
    s.finish_vector_path(false).unwrap();
    let shifted_curve = s.engine.document().scene().vector_layer(vec_layer).unwrap().paths().next().unwrap().1.clone();
    let sa1 = shifted_curve.geometry.subpaths()[0].anchor(1);
    assert!((sa1.point()[1] - 400.).abs() < 1e-3, "Shift curve stays on Shift-constrained point: {:?}", sa1.point());
    assert!(sa1.out_handle()[0] > 20.);

    let cont_near = [sa1.point()[0] as f32 + 3., sa1.point()[1] as f32 + 2.];
    shape_pen_at(&mut s, 30, PenPhase::Down, cont_near, 30_000_000);
    shape_pen_at(&mut s, 31, PenPhase::Move, [cont_near[0] + 40., cont_near[1]], 31_000_000);
    shape_pen_at(&mut s, 32, PenPhase::Up, [cont_near[0] + 40., cont_near[1]], 32_000_000);
    shape_pen_at(&mut s, 33, PenPhase::Down, [700., 400.], 33_000_000);
    shape_pen_at(&mut s, 34, PenPhase::Up, [700., 400.], 34_000_000);
    s.finish_vector_path(false).unwrap();
    let joined = s.engine.document().scene().vector_layer(vec_layer).unwrap().paths().next().unwrap().1.clone();
    let joined_at = joined.geometry.subpaths()[0].anchor(1);
    assert!((joined_at.point()[0] - sa1.point()[0]).hypot(joined_at.point()[1] - sa1.point()[1]) < 1e-3, "continuing an open line keeps endpoint on curve drag");
}

#[test]
fn perspective_symmetry_on_top_of_face_and_flat_shapes_unchanged_without_guide() {
    let mut s = page_session();
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    drag_shape(&mut s, &[[200., 200.], [340., 300.]]);
    assert!(matches!(s.engine.backend().pending_operations.last().unwrap().1.kind, layer_core::RasterOperationKind::Figure(_)), "flat Rectangle without perspective keeps RasterOperationKind::Figure");
    pick_figure(&mut s, FigureShape::Ellipse, FigurePaint::Fill);
    drag_shape(&mut s, &[[200., 200.], [340., 300.]]);
    assert!(matches!(s.engine.backend().pending_operations.last().unwrap().1.kind, layer_core::RasterOperationKind::Figure(_)), "flat Ellipse without perspective keeps RasterOperationKind::Figure");

    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    pick_ruler(&mut s, RulerKind::Symmetry);
    let sym = selected_symmetry(&s);
    let start = [220., 700.];
    let end = [360., 560.];

    s.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
    let vec_layer = s.engine.document().working.occurrence.unwrap();
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    drag_shape(&mut s, &[start, end]);
    let paths: Vec<_> = s.engine.document().scene().vector_layer(vec_layer).unwrap().paths().map(|(_, p)| p.clone()).collect();
    assert_eq!(paths.len(), 2, "symmetry duplicates perspective shape on vector layer");
    let mirror = sym.copies().nth(1).unwrap();
    for anchor in paths[0].geometry.subpaths()[0].anchors() {
        let m = mirror.point(Point { x: anchor.point()[0] as f32, y: anchor.point()[1] as f32 });
        assert!(paths[1].geometry.subpaths()[0].anchors().any(|b| Point { x: b.point()[0] as f32, y: b.point()[1] as f32 }.distance(m) < 0.5));
    }

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Selection { kind: SelectionTool::Rectangle } } }).unwrap();
    drag_shape(&mut s, &[start, end]);
    let layer_render::RegionSource::Selection(sel) = &s.engine.backend().region_requests.last().unwrap().source else { panic!("expected selection request") };
    assert_eq!(sel.copies().count(), 2, "symmetry mirrors perspective selection");
    assert_eq!(sel.contours()[0].len(), 4);
    assert!(sel.contours()[0].iter().any(|p| (p.y - start[1]).abs() > 1. && (p.y - end[1]).abs() > 1.), "mirrored selection is a perspective quad");
}

#[test]
fn perspective_straight_drag_never_bends_even_with_one_pixel_rounded_steps() {
    for rounded in [false, true] {
        let mut s = UiSession::new(
            Recorder::default(),
            Document::new(layer_core::PortableId::random(), 800, 600, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }),
            [800, 600],
            Platform::Gtk,
        ).unwrap();
        s.set_viewport([800., 600.], [800, 600]).unwrap();
        invoke(&mut s, CommandId::ActualPixels);
        setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
        pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
        let start = [400., 420.];
        let end = [500., 400.];
        shape_pen_at(&mut s, 1, PenPhase::Down, start, 1_000_000);
        for step in 1..=100 {
            let t = step as f32 / 100.;
            let mut pt = [start[0] + (end[0] - start[0]) * t, start[1] + (end[1] - start[1]) * t];
            if rounded { pt = [pt[0].round(), pt[1].round()]; }
            shape_pen_at(&mut s, 1 + step as u64, PenPhase::Move, pt, 1_000_000 + step as u64 * 1_000_000);
            if Point::default().distance(Point { x: pt[0] - start[0], y: pt[1] - start[1] }) > layer_core::PERSPECTIVE_CHOOSE_PX + 1. {
                let face = s.shape_face(Point { x: start[0], y: start[1] }, Point { x: pt[0], y: pt[1] }, false).map(|(f, _, _)| f);
                assert_eq!(face, Some(layer_core::PerspectiveFace::Right), "rounded={rounded} step={step} pt={pt:?}");
            }
        }
        shape_pen_at(&mut s, 200, PenPhase::Cancel, end, 200_000_000);
    }
}

#[test]
fn perspective_face_respects_directions_keeps_choice_and_bar_shows_face_or_choice_and_1_1() {
    let mut s = sketch_session();
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);

    let bar_face = |s: &UiSession<Recorder>| {
        let bar = s.state.settings_bar.as_ref().unwrap();
        let item = bar.items.iter().find(|i| i.setting_id() == Some("perspective-face")).unwrap();
        (item.dropdown_in(true).unwrap().caption.to_string(), item.icon)
    };
    let bar_square = |s: &UiSession<Recorder>| {
        let bar = s.state.settings_bar.as_ref().unwrap();
        let item = bar.items.iter().find(|i| i.setting_id() == Some("figure_square")).unwrap();
        let ToolOption::Action { state, .. } = &item.option else { panic!() };
        (item.label.to_string(), item.icon_only, state.label.to_string(), item.icon)
    };
    assert_eq!(bar_face(&s), ("Face".into(), Some("ruler-perspective")));
    assert_eq!(bar_square(&s), ("1:1".into(), false, "Lock shapes to 1:1".into(), Some("aspect-ratio")));

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveFace { face: Some(layer_core::PerspectiveFace::Left) } }).unwrap();
    assert_eq!(bar_face(&s).0, "Left wall");

    pick_ruler(&mut s, RulerKind::Perspective);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveDirection { slot: 2 } }).unwrap();
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    assert_eq!(bar_face(&s).0, "Face", "disabled Left wall falls back to Auto caption");
    let ToolOption::Choice { items, .. } = s.state.tool_extra.iter().find(|o| matches!(o, ToolOption::Choice { id: "perspective-face", .. })).unwrap() else { panic!() };
    assert!(items[0].selected && items[0].label.as_ref() == "Auto");
    assert!(items[1].enabled && !items[2].enabled && !items[3].enabled, "walls dimmed when Upright is off");
    shape_pen_at(&mut s, 1, PenPhase::Hover, [400., 680.], 1_000_000);
    assert_eq!(s.hover_ruler_constraint().unwrap().clipped_lines(layer_core::Rect { min: Point::default(), max: s.page_size() }, 1.).len(), 2);
    shape_pen_at(&mut s, 2, PenPhase::Down, [400., 680.], 2_000_000);
    shape_pen_at(&mut s, 3, PenPhase::Move, [320., 600.], 3_000_000);
    assert_eq!(s.shape_face(Point { x: 400., y: 680. }, Point { x: 320., y: 600. }, false).map(|(f, _, _)| f), Some(layer_core::PerspectiveFace::Floor));
    shape_pen_at(&mut s, 4, PenPhase::Cancel, [320., 600.], 4_000_000);

    pick_ruler(&mut s, RulerKind::Perspective);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveDirection { slot: 2 } }).unwrap();
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    assert_eq!(bar_face(&s).0, "Left wall", "kept Left wall returns when Upright is back on");

    pick_ruler(&mut s, RulerKind::Perspective);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveDirection { slot: 0 } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveDirection { slot: 1 } }).unwrap();
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    assert!(s.state.tool_extra.iter().all(|o| !matches!(o, ToolOption::Choice { id: "perspective-face", .. })), "<2 directions hides Face");
    s.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Transparent } }).unwrap();
    shape_pen_at(&mut s, 5, PenPhase::Hover, [400., 600.], 5_000_000);
    assert!(!s.tool_cursor_blocked(&s.cursor.event.unwrap()), "<2 directions allows flat transparent rectangle");
    drag_shape(&mut s, &[[200., 200.], [340., 300.]]);
    assert!(matches!(s.engine.backend().pending_operations.last().unwrap().1.kind, layer_core::RasterOperationKind::Figure(_)));
}

#[test]
fn perspective_return_to_start_rest_and_lift_draws_nothing_within_rest_circle() {
    for shape in [FigureShape::Line, FigureShape::Rectangle] {
        let mut s = page_session();
        setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
        pick_figure(&mut s, shape, FigurePaint::Outline);
        let unit = s.ruler_unit();
        let start = [400., 680.];
        let rest = [start[0] + 5. * unit, start[1] - 4. * unit];
        let tremble = [start[0] + 7. * unit, start[1]];
        let undo_before = s.engine.undo_len();

        shape_pen_at(&mut s, 1, PenPhase::Down, start, 10_000_000);
        shape_pen_at(&mut s, 2, PenPhase::Move, [start[0] + 60. * unit, start[1]], 20_000_000);
        shape_pen_at(&mut s, 3, PenPhase::Move, rest, 30_000_000);
        s.frame(30_000_000, 30_000_000).unwrap();
        s.frame(230_000_000, 230_000_000).unwrap();
        assert!(s.current_figure().is_none(), "{shape:?}: ReturnToStart clears preview");
        shape_pen_at(&mut s, 4, PenPhase::Move, tremble, 240_000_000);
        assert!(s.current_figure().is_none(), "{shape:?}: 7px tremble inside rest circle stays waiting");
        shape_pen_at(&mut s, 5, PenPhase::Up, rest, 250_000_000);
        s.frame(260_000_000, 260_000_000).unwrap();
        assert_eq!(s.engine.undo_len(), undo_before, "{shape:?}: lifting after ReturnToStart draws nothing");
        assert!(s.engine.backend().pending_operations.is_empty());

        shape_pen_at(&mut s, 10, PenPhase::Down, start, 400_000_000);
        shape_pen_at(&mut s, 11, PenPhase::Move, [start[0] + 60. * unit, start[1]], 410_000_000);
        shape_pen_at(&mut s, 12, PenPhase::Move, rest, 420_000_000);
        s.frame(420_000_000, 420_000_000).unwrap();
        s.frame(620_000_000, 620_000_000).unwrap();
        shape_pen_at(&mut s, 13, PenPhase::Move, [start[0] + 50. * unit, start[1] - 50. * unit], 630_000_000);
        assert!(s.current_figure().is_some(), "{shape:?}: leaving rest circle restarts cleanly");
        shape_pen_at(&mut s, 14, PenPhase::Up, [start[0] + 50. * unit, start[1] - 50. * unit], 640_000_000);
        s.frame(650_000_000, 650_000_000).unwrap();
        assert_eq!(s.engine.undo_len(), undo_before + 1);
    }
}

#[test]
fn perspective_lens_and_turn_follow_angle_in_tool_panel_and_more_menu() {
    let mut s = sketch_session();
    let setting_ids = |s: &UiSession<Recorder>| s.state.tool_settings.iter().map(|c| c.id).collect::<Vec<_>>();
    let more_labels = |s: &UiSession<Recorder>| {
        let bar = s.state.canvas_bar.clone().unwrap();
        s.canvas_bar_menu(bar.context, bar.items.len()).unwrap().sections.concat().into_iter().map(|i| i.label).collect::<Vec<_>>()
    };

    setup_perspective(&mut s, layer_core::PerspectivePreset::OnePoint);
    assert_eq!(setting_ids(&s), vec!["ruler_angle", "ruler_lens", "guide_opacity", "guide_thickness", "guide_lines"]);
    assert!(CanvasBarEditorGroup::GuideAngle.offered_in(&s.state));
    let labels_1 = more_labels(&s);
    assert!(labels_1.iter().any(|l| l == "Angle, Lens"), "1-point joins Angle and Lens: {labels_1:?}");
    assert!(!labels_1.iter().any(|l| matches!(l.as_str(), "Angle" | "Lens" | "Turn")));

    for preset in [layer_core::PerspectivePreset::TwoPoint, layer_core::PerspectivePreset::ThreePoint] {
        s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset } }).unwrap();
        assert_eq!(setting_ids(&s), vec!["ruler_angle", "ruler_lens", "ruler_turn", "guide_opacity", "guide_thickness", "guide_lines"]);
        let labels = more_labels(&s);
        assert!(labels.iter().any(|l| l == "Angle, Lens, Turn"), "{preset:?} joins all three sliders: {labels:?}");
        assert!(!labels.iter().any(|l| matches!(l.as_str(), "Angle" | "Lens" | "Turn" | "Angle, Lens")));
    }

    let mut open = page_session();
    setup_perspective(&mut open, layer_core::PerspectivePreset::TwoPoint);
    let open_more = more_labels(&open);
    assert!(!open_more.iter().any(|l| l.starts_with("Angle")));

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::Isometric } }).unwrap();
    assert_eq!(setting_ids(&s), vec!["ruler_angle", "guide_opacity", "guide_thickness", "guide_lines"]);
    let labels_iso = more_labels(&s);
    assert!(labels_iso.iter().any(|l| l == "Angle"));
    assert!(!labels_iso.iter().any(|l| l == "Angle, Lens" || l == "Angle, Lens, Turn"));

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } }).unwrap();
    let mut guide = s.selected_ruler().unwrap();
    if let layer_core::RulerGeometry::Perspective(p) = &mut guide.geometry {
        p.points = layer_core::PerspectivePoints::Two { left: Some(60.), right: Some(260.) };
    }
    s.put_ruler(guide).unwrap();
    s.refresh_tools();
    for id in ["ruler_lens", "ruler_turn"] {
        let field = s.state.tool_settings.iter().find(|c| c.id == id).unwrap();
        assert!(field.numeric.unset, "{id} should be unset for non-camera points");
        assert_eq!(field.numeric.resolve(f64::from(field.value), crate::NumericOperation::Format).unwrap().text, "–");
    }
    s.dispatch(UiAction::SetToolSetting { id: "ruler_lens".into(), value: 35. }).unwrap();
    let lens_field = s.state.tool_settings.iter().find(|c| c.id == "ruler_lens").unwrap();
    assert!(!lens_field.numeric.unset && (lens_field.value - 35.).abs() < 0.1);
    assert!(!s.state.tool_settings.iter().find(|c| c.id == "ruler_turn").unwrap().numeric.unset);

    s.put_ruler(guide).unwrap();
    s.refresh_tools();
    assert!(s.state.tool_settings.iter().find(|c| c.id == "ruler_turn").unwrap().numeric.unset);
    s.dispatch(UiAction::SetToolSetting { id: "ruler_turn".into(), value: 30f32.to_radians() }).unwrap();
    let turn_field = s.state.tool_settings.iter().find(|c| c.id == "ruler_turn").unwrap();
    assert!(!turn_field.numeric.unset && (turn_field.value - 30f32.to_radians()).abs() < 1e-3);
}

#[test]
fn perspective_turn_and_lens_drags_hold_limits_and_undo_in_one_step() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::ThreePoint);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveDirection { slot: 0 } }).unwrap();
    let before = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    let lens_before = before.lens_mm(s.page_size()).unwrap();
    let undo_before = s.engine.undo_len();

    let turn_field = s.state.tool_settings.iter().find(|c| c.id == "ruler_turn").unwrap();
    assert_eq!((turn_field.numeric.min, turn_field.numeric.soft_min), (0., 0.));
    assert!((turn_field.numeric.max - std::f64::consts::FRAC_PI_2).abs() < 1e-6);
    assert!((turn_field.numeric.soft_max - std::f64::consts::FRAC_PI_2).abs() < 1e-6);
    assert!(s.set_ruler_control("ruler_turn", (-5f32).to_radians(), true).is_err());
    assert!(s.set_ruler_control("ruler_turn", 95f32.to_radians(), true).is_err());

    let preview_turn = |s: &mut UiSession<Recorder>, deg: f32, commit: bool| {
        s.set_ruler_control("ruler_turn", deg.to_radians(), commit).unwrap();
    };
    preview_turn(&mut s, 0., false);
    let at_zero = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert!(matches!(at_zero.points, layer_core::PerspectivePoints::Three { left: None, right: Some(_), .. }));
    assert!((at_zero.lens_mm(s.page_size()).unwrap() - lens_before).abs() < 0.1);
    assert!(at_zero.off.contains(0) && !at_zero.off.contains(1));

    preview_turn(&mut s, 90., true);
    let at_ninety = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert!(matches!(at_ninety.points, layer_core::PerspectivePoints::Three { left: Some(_), right: None, .. }));
    assert!((at_ninety.lens_mm(s.page_size()).unwrap() - lens_before).abs() < 0.1);
    assert!(at_ninety.off.contains(0) && !at_ninety.off.contains(1));
    assert_eq!(s.engine.undo_len(), undo_before + 1);

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.selected_ruler().unwrap().geometry.perspective().unwrap(), before);

    let undo_lens = s.engine.undo_len();
    for (mm, commit) in [(24., false), (70., false), (85., true)] {
        s.set_ruler_control("ruler_lens", mm, commit).unwrap();
    }
    assert!((s.selected_ruler().unwrap().geometry.perspective().unwrap().lens_mm(s.page_size()).unwrap() - 85.).abs() < 0.1);
    assert_eq!(s.engine.undo_len(), undo_lens + 1);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.selected_ruler().unwrap().geometry.perspective().unwrap(), before);
}

#[test]
fn perspective_station_point_switch_in_view_and_away_arrow_drag_only_change_lens() {
    let mut s = page_session();
    let more_items = |s: &UiSession<Recorder>| {
        let bar = s.state.canvas_bar.clone().unwrap();
        s.canvas_bar_menu(bar.context, bar.items.len()).unwrap().sections.concat()
    };
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    let bar = s.state.canvas_bar.clone().unwrap();
    let more_menu = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    let show_section = more_menu.sections.iter().find(|sec| sec.iter().any(|i| i.label == "Show guides")).unwrap();
    let show_idx = show_section.iter().position(|i| i.label == "Show guides").unwrap();
    assert_eq!(show_section[show_idx + 1].label, "Station point", "Station point sits under Show guides in the same section");
    assert_eq!(show_section[show_idx + 1].selected, Some(false));

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::Isometric } }).unwrap();
    assert!(!more_items(&s).iter().any(|i| i.label == "Station point"), "Isometric hides Station point");

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } }).unwrap();
    let overlay_len = |s: &UiSession<Recorder>| { let mut segs = Vec::new(); s.append_ruler_overlay(&mut segs); segs.len() };
    let segs_off = overlay_len(&s);
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleStationPoint }).unwrap();
    assert_eq!(more_items(&s).into_iter().find(|i| i.label == "Station point").unwrap().selected, Some(true));
    assert!(overlay_len(&s) > segs_off, "out-of-view Station point adds chevron arrow");

    let arrow_doc = s.station_mark().expect("out-of-view Station point arrow mark").at;
    assert!(s.station_mark().unwrap().away.is_some());
    assert!(s.guide_hits().unwrap().contains(arrow_doc));
    let before = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    let lens_before = before.lens_mm(s.page_size()).unwrap();
    let turn_before = before.turn_angle(s.page_size().x).unwrap();
    let undo_before = s.engine.undo_len();
    guide_drag(&mut s, &[[arrow_doc.x, arrow_doc.y], [arrow_doc.x + 120., arrow_doc.y - 240.]]);
    let after_arrow = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert!(after_arrow.lens_mm(s.page_size()).unwrap() < lens_before - 5., "dragging arrow up widens Lens");
    assert!((after_arrow.turn_angle(s.page_size().x).unwrap() - turn_before).abs() < 1e-3, "arrow drag keeps Turn");
    assert_eq!(s.engine.undo_len(), undo_before + 1);

    s.dispatch(UiAction::SetToolSetting { id: "ruler_lens".into(), value: 12. }).unwrap();
    let wide = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    let sp = wide.station_point(s.page_size().x).unwrap();
    let in_view = s.station_mark().expect("wide Lens puts Station point in view");
    assert_eq!(in_view.at, sp);
    assert!(in_view.away.is_none());
    let undo_in_view = s.engine.undo_len();
    guide_drag(&mut s, &[[sp.x, sp.y], [sp.x - 100., sp.y + 80.]]);
    let after_handle = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert!(after_handle.lens_mm(s.page_size()).unwrap() > wide.lens_mm(s.page_size()).unwrap() + 2.);
    assert!((after_handle.turn_angle(s.page_size().x).unwrap() - turn_before).abs() < 1e-3);
    assert_eq!(s.engine.undo_len(), undo_in_view + 1);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.selected_ruler().unwrap().geometry.perspective().unwrap(), wide);

    invoke(&mut s, CommandId::Move);
    assert!(s.station_mark().is_none(), "Move tool hides Station point");
    assert!(!more_items(&s).iter().any(|i| i.label == "Station point"), "Move tool hides Station point switch");
    invoke(&mut s, CommandId::Brush);
    assert!(s.station_mark().is_none(), "Brush tool hides Station point");
    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    assert!(s.station_mark().is_none(), "Shape tool hides Station point");
}

#[test]
fn perspective_station_point_out_of_view_clears_third_point_arrow_and_picks_nearer_press() {
    for (label, platform, viewport) in [
        ("desktop", Platform::Gtk, [1440u32, 900]),
        ("phone", Platform::Android, [412, 860]),
    ] {
        let mut s = if platform == Platform::Android {
            phone_session_for(Platform::Android, WorkspacePreset::Painter, viewport)
        } else {
            let mut s = session(Platform::Gtk);
            s.set_viewport(viewport.map(|v| v as f32), viewport).unwrap();
            s
        };
        if platform == Platform::Android {
            invoke(&mut s, CommandId::ActualPixels);
        } else {
            invoke(&mut s, CommandId::FitCanvas);
        }
        setup_perspective(&mut s, layer_core::PerspectivePreset::ThreePoint);
        s.dispatch(UiAction::Ruler { action: RulerAction::ToggleStationPoint }).unwrap();
        s.frame(10, 10).unwrap();

        let guide = s.selected_ruler().unwrap().geometry.perspective().unwrap();
        let (_, up_tip, _) = s.perspective_away_marks(guide).into_iter().find(|(slot, _, _)| *slot == 2)
            .unwrap_or_else(|| panic!("{label}: expected out-of-view 3rd point arrow"));
        let mark = s.station_mark().unwrap_or_else(|| panic!("{label}: expected out-of-view station mark"));
        let away = mark.away.unwrap_or_else(|| panic!("{label}: station point should be out of view"));
        let station_tip = away[0][1];
        let map = s.document_to_logical();
        let [cx, cy] = map(mark.at);
        let station_cross = Point { x: cx, y: cy };
        assert!(station_tip.distance(up_tip) >= 28. - 1e-3, "{label}: chevron tip too close ({} px)", station_tip.distance(up_tip));
        assert!(station_cross.distance(up_tip) >= 28. - 1e-3, "{label}: station cross too close ({} px)", station_cross.distance(up_tip));

        let mut segs = Vec::new();
        s.append_ruler_overlay(&mut segs);
        assert!(segs.iter().any(|seg| seg.marker == 5.), "{label}: out-of-view station point draws its cross");

        let dpi = s.surface_scale();
        let to_doc = |pt: Point| s.state.camera.input_transform().map(Point { x: pt.x * dpi, y: pt.y * dpi });
        let up_doc = to_doc(up_tip);
        guide_drag(&mut s, &[[up_doc.x, up_doc.y], [up_doc.x, up_doc.y]]);
        assert_eq!(s.rulers.edge_target, Some(2), "{label}: pressing 3rd point arrow picks Upright");

        let lens_before = s.selected_ruler().unwrap().geometry.perspective().unwrap().lens_mm(s.page_size()).unwrap();
        let unit = s.ruler_unit();
        guide_drag(&mut s, &[[mark.at.x, mark.at.y], [mark.at.x, mark.at.y - 120. * unit]]);
        let lens_after = s.selected_ruler().unwrap().geometry.perspective().unwrap().lens_mm(s.page_size()).unwrap();
        assert!(lens_after < lens_before - 2., "{label}: pressing and dragging station mark changes Lens");
        assert_eq!(s.rulers.edge_target, Some(2), "{label}: station drag did not steal 3rd point toggle");
    }
}

#[test]
fn perspective_match_picture_prompts_pairs_adjust_undo_rejects_and_single_step_commit() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::OnePoint);
    let original = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    let undo_before = s.engine.undo_len();
    let bar_prompt = |s: &UiSession<Recorder>| s.state.canvas_bar.as_ref().unwrap().label.as_ref().unwrap().to_string();

    s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
    s.frame(10, 10).unwrap();
    let bar = s.state.canvas_bar.as_ref().unwrap();
    assert_eq!(bar.context.kind, CanvasBarKind::Picker);
    assert_eq!(bar.placement, CanvasBarPlacement::BottomEdge);
    assert!(s.canvas_bar_menu(bar.context, bar.items.len()).is_none(), "prompt bar has no ⋮ menu");
    assert!(s.state.settings_bar.is_none(), "matching hides the ruler settings bar");
    assert_eq!(bar_prompt(&s), "Draw along an edge");
    assert!(s.command(CommandId::CancelTransform).enabled);
    assert!(!s.command(CommandId::ApplyTransform).enabled);
    assert!(!s.command(CommandId::Undo).enabled);
    assert_eq!(
        s.state.tool_settings.iter().map(|c| c.id).collect::<Vec<_>>(),
        vec!["guide_opacity", "guide_thickness", "guide_lines"],
        "while matching, Tool panel shows only look rows"
    );
    assert_eq!(
        s.state.tool_extra.iter().filter_map(crate::option_setting_id).collect::<Vec<_>>(),
        vec!["guide-color"]
    );

    guide_drag(&mut s, &[[200., 400.], [205., 400.]]);
    assert_eq!(bar_prompt(&s), "Draw along an edge", "very short edge is rejected");

    guide_drag(&mut s, &[[200., 400.], [0., 350.]]);
    assert_eq!(bar_prompt(&s), "Another edge the same way");
    assert!(!s.command(CommandId::ApplyTransform).enabled);
    assert!(s.command(CommandId::Undo).enabled);

    guide_drag(&mut s, &[[140., 385.], [50., 362.5]]);
    assert_eq!(bar_prompt(&s), "Another edge the same way", "edge drawn over the last is rejected");

    guide_drag(&mut s, &[[200., 200.], [0., 250.]]);
    assert_eq!(bar_prompt(&s), "Now the other side");
    assert!(s.command(CommandId::ApplyTransform).enabled);
    let one = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert_eq!(one.active_preset(), layer_core::PerspectivePreset::OnePoint);
    assert!(one.shown_angle().abs() < 1e-4);
    let layer_core::PerspectiveTarget::Point(vp1) = one.targets()[0] else { panic!() };
    assert!(vp1.distance(Point { x: -200., y: 300. }) < 1.);

    let unit = s.ruler_unit();
    let e0 = s.rulers.matching.as_ref().unwrap().edges[0];
    let len0 = e0[0].distance(e0[1]);
    let inset0 = (32. * unit).min(len0 / 3.);
    let sq0 = Point { x: e0[0].x + (e0[1].x - e0[0].x) * (inset0 / len0), y: e0[0].y + (e0[1].y - e0[0].y) * (inset0 / len0) };
    guide_drag(&mut s, &[[sq0.x, sq0.y + 12. * unit], [sq0.x, sq0.y + 17. * unit]]);
    let moved_end = s.rulers.matching.as_ref().unwrap().edges[0][0];
    assert!(moved_end.distance(Point { x: 200., y: 400. + 5. * unit }) < 1e-3, "grabbing 12 px beside square keeps offset and moves 5 px, got {moved_end:?}");
    invoke(&mut s, CommandId::Undo);
    assert!(s.rulers.matching.as_ref().unwrap().edges[0][0].distance(Point { x: 200., y: 400. }) < 1e-3, "Undo takes back the correction drag");

    guide_drag(&mut s, &[[600., 400.], [800., 340.]]);
    assert_eq!(bar_prompt(&s), "Another edge the same way");
    assert!(!s.command(CommandId::ApplyTransform).enabled, "Done dimmed with an unfinished pair");
    s.match_picture_key("enter").unwrap();
    assert!(s.rulers.matching.is_some(), "Enter refuses unfinished pair");
    guide_drag(&mut s, &[[600., 160.], [800., 180.]]);
    assert_eq!(bar_prompt(&s), "Now the uprights");
    assert!(s.command(CommandId::ApplyTransform).enabled);
    let two_ruler = s.selected_ruler().unwrap();
    let two = two_ruler.geometry.perspective().unwrap();
    assert_eq!(two.active_preset(), layer_core::PerspectivePreset::TwoPoint);
    assert!(two.shown_angle().abs() > 0.01);
    assert_eq!(s.picked_perspective_slot(&two_ruler, two), Some(1), "second pair is strong");
    let mut match_segs = Vec::new();
    s.append_match_overlay(&mut match_segs);
    let small_marks = match_segs.iter().filter(|seg| seg.marker == 2. && (seg.to[0] - seg.from[0] - 4.).abs() < 1e-3).count();
    assert_eq!(small_marks, 4, "quiet pair ends use the small unselected guide mark");

    let mut full_segs = Vec::new();
    s.append_ruler_overlay(&mut full_segs);
    let map = s.document_to_logical();
    let vp1_log = map(vp1);
    assert!(
        !full_segs.iter().any(|seg| seg.marker == 1. && (seg.from[0]..=seg.to[0]).contains(&vp1_log[0]) && (seg.from[1]..=seg.to[1]).contains(&vp1_log[1])),
        "computed vanishing point uses small mark, not a draggable square"
    );

    assert!(s.guide_hits().unwrap().contains(sq0));
    guide_drag(&mut s, &[[sq0.x, sq0.y], [sq0.x, sq0.y + 40.]]);
    let adjusted_ruler = s.selected_ruler().unwrap();
    let adjusted = adjusted_ruler.geometry.perspective().unwrap();
    assert_eq!(s.picked_perspective_slot(&adjusted_ruler, adjusted), Some(0), "adjusting pair 0 makes pair 0 strong");
    assert_ne!(adjusted.targets()[0], two.targets()[0]);

    let e0_adj = s.rulers.matching.as_ref().unwrap().edges[0];
    let len_adj = e0_adj[0].distance(e0_adj[1]);
    let in_adj = (32. * unit).min(len_adj / 3.);
    let sq0_adj = Point { x: e0_adj[0].x + (e0_adj[1].x - e0_adj[0].x) * (in_adj / len_adj), y: e0_adj[0].y + (e0_adj[1].y - e0_adj[0].y) * (in_adj / len_adj) };
    guide_drag(&mut s, &[[sq0_adj.x, sq0_adj.y], [sq0_adj.x + (e0_adj[1].x - e0_adj[0].x), sq0_adj.y + (e0_adj[1].y - e0_adj[0].y)]]);
    assert_eq!(s.selected_ruler().unwrap().geometry.perspective().unwrap().targets()[0], adjusted.targets()[0], "dragging endpoint onto other end snaps back");

    guide_drag(&mut s, &[[300., 100.], [340., 300.]]);
    assert!(!s.command(CommandId::ApplyTransform).enabled, "5th edge dims Done");
    guide_drag(&mut s, &[[500., 100.], [460., 300.]]);
    assert_eq!(bar_prompt(&s), "Adjust the edges");
    assert!(s.command(CommandId::ApplyTransform).enabled);
    assert_eq!(s.selected_ruler().unwrap().geometry.perspective().unwrap().active_preset(), layer_core::PerspectivePreset::ThreePoint);

    invoke(&mut s, CommandId::Undo);
    assert_eq!(bar_prompt(&s), "Another edge the same way");
    assert!(!s.command(CommandId::ApplyTransform).enabled);
    assert_eq!(s.selected_ruler().unwrap().geometry.perspective().unwrap().active_preset(), layer_core::PerspectivePreset::TwoPoint);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(bar_prompt(&s), "Now the uprights");
    assert!(s.command(CommandId::ApplyTransform).enabled);

    invoke(&mut s, CommandId::ApplyTransform);
    assert!(s.rulers.matching.is_none());
    assert_eq!(s.engine.undo_len(), undo_before + 1);
    assert_eq!(s.selected_ruler().unwrap().geometry.perspective().unwrap(), adjusted);

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.selected_ruler().unwrap().geometry.perspective().unwrap(), original);
}

#[test]
fn perspective_match_picture_corner_draws_square_corrects_across_mouse_finger_three_edges_and_40px() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::OnePoint);
    s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
    let unit = s.ruler_unit();
    let corner = Point { x: 400., y: 300. };

    guide_drag(&mut s, &[[corner.x, corner.y], [200., 360.]]);
    guide_drag(&mut s, &[[400., 500.], [200., 460.]]);
    let c0 = s.rulers.matching.as_ref().unwrap().edges[0][0];
    assert!(c0.distance(corner) < 1e-3);
    assert_eq!(s.rulers.matching.as_ref().unwrap().edges.len(), 2);

    guide_drag(&mut s, &[[c0.x + 3. * unit, c0.y], [600., 350.]]);
    let edges_3 = s.rulers.matching.as_ref().unwrap().edges.clone();
    assert_eq!(edges_3.len(), 3, "pressing near finished corner tip starts next edge");
    assert_eq!(edges_3[0][0], c0, "old corner end stayed put");
    assert_eq!(edges_3[2][0], c0, "new edge starts exactly at corner tip");

    guide_drag(&mut s, &[[c0.x, c0.y], [c0.x + 10., c0.y - 10.]]);
    let edges_corr = s.rulers.matching.as_ref().unwrap().edges.clone();
    assert_eq!(edges_corr.len(), 3, "pair being drawn keeps square on tip and wins right after drawing");
    assert_eq!(edges_corr[0][0], c0, "finished pair corner untouched");
    assert!(edges_corr[2][0].distance(Point { x: c0.x + 10., y: c0.y - 10. }) < 1e-3);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.rulers.matching.as_ref().unwrap().edges[2][0], c0);

    guide_drag(&mut s, &[[400., 500.], [600., 450.]]);
    assert_eq!(s.rulers.matching.as_ref().unwrap().edges.len(), 4);

    let touch_drag = |s: &mut UiSession<Recorder>, from: Point, to: Point| -> bool {
        let (a, b) = (on_surface(s, from), on_surface(s, to));
        let mut painted = false;
        for (seq, (phase, pen_phase, pos)) in [
            (ContactPhase::Down, PenPhase::Down, a),
            (ContactPhase::Move, PenPhase::Move, b),
            (ContactPhase::Up, PenPhase::Up, b),
        ].into_iter().enumerate() {
            let r = s.input(UiInput::Pointer {
                id: 9, phase, kind: PointerKind::Touch, button: PointerButton::Primary,
                position: [pos.x, pos.y], time_ns: (seq as u64 + 1) * 10_000_000,
            }).unwrap();
            if r.paint {
                painted = true;
                let mut e = event(s, seq as u64 + 1, pen_phase, 1.);
                e.tool = layer_engine::ToolKind::Finger;
                e.surface_position = pos;
                s.pen(e);
                s.frame(seq as u64 + 1, seq as u64 + 1).unwrap();
            }
        }
        painted
    };
    s.state.settings.finger_drawing = FingerDrawing::Auto;
    s.state.settings.pen_seen = true;
    let e0 = s.rulers.matching.as_ref().unwrap().edges[0];
    let e0_len = e0[0].distance(e0[1]);
    let e0_sq = Point { x: e0[0].x + (e0[1].x - e0[0].x) * (32. * unit / e0_len), y: e0[0].y + (e0[1].y - e0[0].y) * (32. * unit / e0_len) };
    assert!(touch_drag(&mut s, e0_sq, Point { x: e0_sq.x, y: e0_sq.y - 15. }));
    assert!(s.rulers.matching.as_ref().unwrap().edges[0][0].distance(Point { x: c0.x, y: c0.y - 15. }) < 1e-2, "finger on inward square corrects end");
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.rulers.matching.as_ref().unwrap().edges[0][0], c0);

    s.state.settings.finger_drawing = FingerDrawing::Off;
    assert!(!touch_drag(&mut s, e0_sq, Point { x: e0_sq.x, y: e0_sq.y - 15. }), "Off ignores perspective match handle");
    assert_eq!(s.rulers.matching.as_ref().unwrap().edges[0][0], c0);
    s.state.settings.finger_drawing = FingerDrawing::Auto;

    assert!(touch_drag(&mut s, c0, Point { x: 410., y: 520. }));
    let edges_5 = s.rulers.matching.as_ref().unwrap().edges.clone();
    assert_eq!(edges_5.len(), 5, "finger at shared corner draws 3rd edge from the exact same corner");
    assert_eq!(edges_5[0][0], c0);
    assert_eq!(edges_5[2][0], c0);
    assert_eq!(edges_5[4][0], c0);
    assert!(!touch_drag(&mut s, Point { x: 600., y: 260. }, Point { x: 590., y: 500. }), "finger off handles does not draw in Auto after pen");
    s.state.settings.finger_drawing = FingerDrawing::On;
    assert!(touch_drag(&mut s, Point { x: 600., y: 260. }, Point { x: 590., y: 500. }));
    assert_eq!(s.rulers.matching.as_ref().unwrap().edges.len(), 6);
    for edge_idx in [0usize, 2, 4] {
        let e = s.rulers.matching.as_ref().unwrap().edges[edge_idx];
        let len = e[0].distance(e[1]);
        let sq = Point {
            x: e[0].x + (e[1].x - e[0].x) * (32. * unit / len),
            y: e[0].y + (e[1].y - e[0].y) * (32. * unit / len),
        };
        guide_drag(&mut s, &[[sq.x, sq.y], [sq.x, sq.y - 14.]]);
        let after = s.rulers.matching.as_ref().unwrap().edges.clone();
        assert_eq!(after.len(), 6);
        assert!(after[edge_idx][0].distance(Point { x: c0.x, y: c0.y - 14. }) < 1e-2, "edge {edge_idx} corrected by its own inset square after all three pairs");
        for other in [0usize, 2, 4].into_iter().filter(|&o| o != edge_idx) {
            assert_eq!(after[other][0], c0, "edge {other} untouched when correcting edge {edge_idx}");
        }
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.rulers.matching.as_ref().unwrap().edges[edge_idx][0], c0);
    }
    guide_drag(&mut s, &[[c0.x, c0.y], [c0.x, c0.y - 12.]]);
    let edges_6 = s.rulers.matching.as_ref().unwrap().edges.clone();
    assert_eq!(edges_6.len(), 6, "once full, tips correct instead of drawing");
    assert!(edges_6[4][0].distance(Point { x: c0.x, y: c0.y - 12. }) < 1e-2);
    invoke(&mut s, CommandId::CancelTransform);

    s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
    let short_a = Point { x: 300., y: 300. };
    let short_b = Point { x: 300. + 40. * unit, y: 300. };
    guide_drag(&mut s, &[[short_a.x, short_a.y], [short_b.x, short_b.y]]);
    guide_drag(&mut s, &[[300., 380.], [300. + 40. * unit, 370.]]);
    let sa0 = s.rulers.matching.as_ref().unwrap().edges[0][0];
    let sq_40 = Point { x: sa0.x + (40. / 3.) * unit, y: sa0.y };
    guide_drag(&mut s, &[[sq_40.x, sq_40.y], [sq_40.x, sq_40.y - 12.]]);
    assert!(s.rulers.matching.as_ref().unwrap().edges[0][0].distance(Point { x: sa0.x, y: sa0.y - 12. }) < 1e-2, "40 px edge inward square at 1/3 corrects its end");
    invoke(&mut s, CommandId::Undo);
    guide_drag(&mut s, &[[sa0.x, sa0.y], [sa0.x - 80., sa0.y + 40.]]);
    assert_eq!(s.rulers.matching.as_ref().unwrap().edges.len(), 3, "40 px edge tip draws next edge");
    assert_eq!(s.rulers.matching.as_ref().unwrap().edges[2][0], sa0);
}

#[test]
fn perspective_match_picture_parallel_cancel_keys_move_tool_and_edge_sets() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::ThreePoint);
    let original = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    let undo_before = s.engine.undo_len();
    let bar_prompt = |s: &UiSession<Recorder>| s.state.canvas_bar.as_ref().unwrap().label.as_ref().unwrap().to_string();

    s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
    guide_drag(&mut s, &[[100., 200.], [300., 240.]]);
    guide_drag(&mut s, &[[100., 300.], [300., 340.]]);
    assert!(!s.command(CommandId::ApplyTransform).enabled, "parallel pair alone cannot finish");
    assert_eq!(bar_prompt(&s), "Now the other side");

    guide_drag(&mut s, &[[200., 400.], [0., 350.]]);
    guide_drag(&mut s, &[[200., 200.], [0., 250.]]);
    assert!(s.command(CommandId::ApplyTransform).enabled);
    let tilted = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert!((tilted.shown_angle() - (40f32).atan2(200.)).abs() < 1e-4);
    assert_eq!(tilted.active_preset(), layer_core::PerspectivePreset::OnePoint);
    assert!(matches!(tilted.points, layer_core::PerspectivePoints::Two { .. }), "parallel side stays Two with Turn and Edge sets");
    assert!(tilted.turn_angle(s.page_size().x).is_some());

    invoke(&mut s, CommandId::CancelTransform);
    assert!(s.rulers.matching.is_none());
    assert_eq!(s.engine.undo_len(), undo_before);
    assert_eq!(s.selected_ruler().unwrap().geometry.perspective().unwrap(), original);

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveEdge { slot: Some(2) } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
    assert_eq!(bar_prompt(&s), "Draw an edge for Upright");
    assert!(!s.command(CommandId::ApplyTransform).enabled);
    guide_drag(&mut s, &[[520., 100.], [570., 600.]]);
    assert_eq!(bar_prompt(&s), "Another edge for Upright");
    guide_drag(&mut s, &[[720., 100.], [670., 600.]]);
    assert_eq!(bar_prompt(&s), "Adjust the edges");
    assert!(s.command(CommandId::ApplyTransform).enabled);
    guide_drag(&mut s, &[[100., 100.], [200., 120.]]);
    assert_eq!(s.rulers.matching.as_ref().unwrap().edges.len(), 2, "single direction stops at one pair");
    let matched_up = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert_eq!(matched_up.place, original.place);
    assert_eq!(matched_up.targets()[0], original.targets()[0]);
    assert_eq!(matched_up.targets()[1], original.targets()[1]);
    let layer_core::PerspectiveTarget::Point(up_pt) = matched_up.targets()[2] else { panic!() };
    assert!(up_pt.distance(Point { x: 620., y: 1100. }) < 1.);

    s.match_picture_key("enter").unwrap();
    assert!(s.rulers.matching.is_none());
    assert_eq!(s.engine.undo_len(), undo_before + 1);
    assert_eq!(s.selected_ruler().unwrap().geometry.perspective().unwrap(), matched_up);

    s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
    guide_drag(&mut s, &[[520., 100.], [570., 600.]]);
    s.match_picture_key("backspace").unwrap();
    assert!(s.rulers.matching.as_ref().unwrap().edges.is_empty());
    invoke(&mut s, CommandId::Brush);
    assert!(s.rulers.matching.is_none(), "switching tools cancels Match picture");
    assert_eq!(s.selected_ruler().unwrap().geometry.perspective().unwrap(), matched_up);

    pick_ruler(&mut s, RulerKind::Perspective);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveEdge { slot: Some(0) } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::OnePoint } }).unwrap();
    s.rulers.edge_target = Some(0);
    s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
    assert_eq!(bar_prompt(&s), "Draw along an edge", "1-point guide starts plain order even with a leftover edge_target");
    invoke(&mut s, CommandId::CancelTransform);

    let mut phone = phone_session_for(Platform::Android, WorkspacePreset::Painter, [412, 860]);
    setup_perspective(&mut phone, layer_core::PerspectivePreset::OnePoint);
    phone.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
    phone.frame(10, 10).unwrap();
    assert!(phone.state.settings_bar.is_none(), "phone hides ruler settings bar while matching");
    assert!(phone.canvas_bar_menu(phone.state.canvas_bar.as_ref().unwrap().context, 0).is_none());
    invoke(&mut phone, CommandId::CancelTransform);

    invoke(&mut s, CommandId::Move);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move);
    s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Ruler { kind: RulerKind::Perspective });
    assert_eq!(s.state.layer_tools.tool, LayerCanvasTool::Ruler { kind: RulerKind::Perspective });
    guide_drag(&mut s, &[[200., 400.], [0., 350.]]);
    guide_drag(&mut s, &[[200., 200.], [0., 250.]]);
    invoke(&mut s, CommandId::ApplyTransform);
    assert!(s.rulers.matching.is_none());
}

#[test]
fn perspective_grid_replaces_fan_keeps_horizon_and_bounds_segments_when_moving_large_page() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    s.state.settings.guide_look.lines = 12;
    let mut fan_segs = Vec::new();
    s.append_ruler_overlay(&mut fan_segs);

    let ruler = s.selected_ruler().unwrap();
    let p = ruler.geometry.perspective().unwrap()
        .with_grid_face(Some(layer_core::PerspectiveFace::Floor), s.page_size())
        .with_grid_size_px(64., s.page_size().x);
    s.put_ruler(layer_core::Ruler { geometry: layer_core::RulerGeometry::Perspective(p), ..ruler }).unwrap();
    let mut grid_segs = Vec::new();
    s.append_ruler_overlay(&mut grid_segs);
    let mid_y = s.document_to_logical()(Point { x: 0., y: s.page_size().y * 0.5 })[1];
    assert!(grid_segs.iter().any(|seg| seg.marker < 0. && (seg.from[1] - mid_y).abs() < 1. && (seg.to[1] - mid_y).abs() < 1.), "horizon stays when grid shows");
    assert_eq!(grid_segs.iter().filter(|seg| seg.marker < 0. && seg.from[1] < mid_y - 2. && seg.to[1] < mid_y - 2.).count(), 0, "fan lines above horizon disappear when Floor grid shows");
    assert!(fan_segs.iter().filter(|seg| seg.marker < 0. && seg.from[1] < mid_y - 2.).count() > 0, "without grid, fan lines cross above horizon");

    s.state.settings.guide_look.lines = 0;
    let mut grid_zero_lines = Vec::new();
    s.append_ruler_overlay(&mut grid_zero_lines);
    assert_eq!(grid_zero_lines.len(), grid_segs.len(), "grid ignores Lines setting");

    let mut s = UiSession::new(
        Recorder::default(),
        Document::new(layer_core::PortableId::random(), 4000, 4000, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }),
        [1200, 800],
        Platform::Gtk,
    ).unwrap();
    s.set_viewport([1200., 800.], [1200, 800]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    let ruler = s.selected_ruler().unwrap();
    let small = ruler.geometry.perspective().unwrap()
        .with_grid_face(Some(layer_core::PerspectiveFace::Floor), s.page_size())
        .with_grid_size_px(40., s.page_size().x);
    s.put_ruler(layer_core::Ruler { geometry: layer_core::RulerGeometry::Perspective(small), ..ruler }).unwrap();
    for (zoom, target) in [(0.2f32, Point { x: 2000., y: 2000. }), (1., Point { x: 2000., y: 3200. }), (3., Point { x: 2000., y: 3200. })] {
        s.state.camera.zoom = zoom;
        let at = on_surface(&s, target);
        s.state.camera.translation[0] += 600. - at.x;
        s.state.camera.translation[1] += 400. - at.y;
        let mut segs = Vec::new();
        s.append_ruler_overlay(&mut segs);
        let line_count = segs.iter().filter(|seg| seg.marker < 0.).count();
        assert!(line_count > 10 && line_count < 400, "zoom {zoom} at {target:?}: expected visible bounded grid segments, got {line_count}");
    }
}

#[test]
fn perspective_grid_tool_panel_more_popover_names_dimming_and_lines_hiding() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    let panel_ids = |s: &UiSession<Recorder>| -> Vec<&'static str> {
        s.state.tool_settings_panel().rows.into_iter().filter_map(|row| match row {
            ToolPanelRow::Number(n) => Some(n.setting.id),
            ToolPanelRow::Option(ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } | ToolOption::Button { id, .. }, _) => Some(id),
            _ => None,
        }).collect()
    };
    let grid_choice = |s: &UiSession<Recorder>| match s.state.tool_extra.iter().find(|o| matches!(o, ToolOption::Choice { id: "perspective-grid", .. })).unwrap() {
        ToolOption::Choice { items, .. } => items.clone(),
        _ => unreachable!(),
    };
    let ids = panel_ids(&s);
    let edge_i = ids.iter().position(|&id| id == "perspective-edge-sets").unwrap();
    let grid_i = ids.iter().position(|&id| id == "perspective-grid").unwrap();
    assert_eq!(grid_i, edge_i + 1, "Grid sits right under Edge sets");
    assert!(ids.contains(&super::rulers::GUIDE_LINES), "Lines shows when grid is off");
    assert!(!ids.contains(&"ruler_grid_size") && !ids.contains(&"perspective-grid-snap") && !ids.contains(&"perspective-grid-square"));
    let items2 = grid_choice(&s);
    let labels = |items: &[ToolSetItem]| items.iter().map(|i| i.label.to_string()).collect::<Vec<_>>();
    assert_eq!(labels(&items2), ["Off", "Floor", "Left wall", "Right wall"]);
    assert!(items2[0].selected);

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveDirection { slot: 1 } }).unwrap();
    let dimmed: Vec<bool> = grid_choice(&s).iter().map(|i| i.enabled).collect();
    assert_eq!(dimmed, [true, false, true, false], "Grid shares Face dimming when a direction is off");
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveDirection { slot: 1 } }).unwrap();

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::OnePoint } }).unwrap();
    assert_eq!(labels(&grid_choice(&s)), ["Off", "Floor", "Side wall", "Front"]);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::Isometric } }).unwrap();
    assert_eq!(labels(&grid_choice(&s)), ["Off", "Floor", "Left wall", "Right wall"]);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } }).unwrap();

    assert!(CanvasBarEditorGroup::GuideGrid.offered_in(&s.state), "more menu offers Grid even when off");
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    let ids_on = panel_ids(&s);
    let gi = ids_on.iter().position(|&id| id == "perspective-grid").unwrap();
    assert_eq!(&ids_on[gi..gi + 5], ["perspective-grid", "ruler_grid_size", "perspective-grid-square", "perspective-grid-snap", "ruler_angle"]);
    assert!(!ids_on.contains(&super::rulers::GUIDE_LINES), "Lines hides while grid shows");
    let snap_checked = match s.state.tool_extra.iter().find(|o| matches!(o, ToolOption::Checklist { id: "perspective-grid-snap", .. })).unwrap() {
        ToolOption::Checklist { items, .. } => items[0].selected,
        _ => unreachable!(),
    };
    assert!(!snap_checked, "Snap to grid starts off");
    let square_label = match s.state.tool_extra.iter().find(|o| matches!(o, ToolOption::Button { id: "perspective-grid-square", .. })).unwrap() {
        ToolOption::Button { item, .. } => item.label.to_string(),
        _ => unreachable!(),
    };
    assert_eq!(square_label, "Fit grid to a square…");

    let rows = s.state.tool_settings_panel().rows;
    let group_ids: Vec<&'static str> = rows.iter().filter(|row| CanvasBarEditorGroup::GuideGrid.matches_row(row)).filter_map(|row| match row {
        ToolPanelRow::Number(n) => Some(n.setting.id),
        ToolPanelRow::Option(ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } | ToolOption::Button { id, .. }, _) => Some(id),
        _ => None,
    }).collect();
    assert_eq!(group_ids, ["perspective-grid", "ruler_grid_size", "perspective-grid-square", "perspective-grid-snap"]);

    let grid_control = s.state.tool_settings.iter().find(|c| c.id == "ruler_grid_size").unwrap().numeric.clone();
    assert_eq!(grid_control.max, 65_536.);
    assert_eq!(grid_control.soft_max, f64::from(s.page_size().x.min(s.page_size().y)) * 0.5);
    assert_eq!(grid_control.resolve(291.6, NumericOperation::Format).unwrap().text, "292 px");
    let big = (grid_control.soft_max + 200.) as f32;
    s.set_ruler_control("ruler_grid_size", big, true).unwrap();
    let after_big = s.state.tool_settings.iter().find(|c| c.id == "ruler_grid_size").unwrap();
    assert!((after_big.value - big).abs() < 0.5);
    let formatted_big = after_big.numeric.resolve(f64::from(after_big.value), NumericOperation::Format).unwrap();
    assert_eq!(formatted_big.fill, 1.0);
    let at_end = after_big.numeric.resolve(f64::from(after_big.value), NumericOperation::Position { position: 1.0 }).unwrap();
    assert!((at_end.value - f64::from(after_big.value)).abs() < 1e-3, "slider at end does not pull down larger size");
    invoke(&mut s, CommandId::Undo);

    let mut closed = sketch_session();
    setup_perspective(&mut closed, layer_core::PerspectivePreset::TwoPoint);
    let more_labels = |s: &UiSession<Recorder>| {
        let bar = s.state.canvas_bar.as_ref().unwrap();
        s.canvas_bar_menu(bar.context, bar.items.len()).unwrap().sections.concat().into_iter().map(|i| i.label).collect::<Vec<_>>()
    };
    assert!(more_labels(&closed).iter().any(|l| l == "Grid"), "closed tool panel has Grid row when off");
    closed.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    assert!(more_labels(&closed).iter().any(|l| l == "Grid"), "closed tool panel keeps one Grid row when on");

    let undo_before = s.engine.undo_len();
    s.set_ruler_control("ruler_grid_size", 80., false).unwrap();
    s.set_ruler_control("ruler_grid_size", 96., true).unwrap();
    assert_eq!(s.engine.undo_len(), undo_before + 1);
    assert!((s.selected_ruler().unwrap().geometry.perspective().unwrap().grid_size_px(s.page_size().x).unwrap() - 96.).abs() < 0.5);
    invoke(&mut s, CommandId::Undo);
    assert!((s.selected_ruler().unwrap().geometry.perspective().unwrap().grid_size_px(s.page_size().x).unwrap() - 96.).abs() > 1.);
}

#[test]
fn perspective_grid_corner_handle_drag_cutoff_and_move_tool() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    s.set_ruler_control("ruler_grid_size", 64., true).unwrap();
    let p0 = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    let c0 = p0.grid_corner().unwrap();
    let map0 = p0.grid_map(s.page_size().x).unwrap();
    let s0 = p0.grid.unwrap().size;

    let has_corner_square = |s: &UiSession<Recorder>, at: Point| {
        let log = s.document_to_logical()(at);
        let mut segs = Vec::new();
        s.append_ruler_overlay(&mut segs);
        segs.iter().any(|seg| seg.marker == 2. && ((seg.from[0] + seg.to[0]) * 0.5 - log[0]).abs() < 2. && ((seg.from[1] + seg.to[1]) * 0.5 - log[1]).abs() < 2.)
    };
    assert!(has_corner_square(&s, c0), "Ruler tool shows corner handle");

    let next_c = map0.map(Point { x: s0 * 2., y: s0 }).unwrap();
    let undo_before = s.engine.undo_len();
    guide_drag(&mut s, &[[c0.x, c0.y], [next_c.x, next_c.y]]);
    assert_eq!(s.engine.undo_len(), undo_before + 1, "corner drag is one undo step");
    let p1 = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert!(p1.grid_corner().unwrap().distance(next_c) < 1.);
    assert!(p1.grid_size_px(s.page_size().x).unwrap() < 64., "size at corner shrinks toward horizon");
    let map1 = p1.grid_map(s.page_size().x).unwrap();
    let s1 = p1.grid.unwrap().size;
    assert!(map1.map(Point { x: s1, y: s1 }).unwrap().distance(map0.map(Point { x: s0 * 3., y: s0 * 2. }).unwrap()) < 1., "squares keep their real size");
    invoke(&mut s, CommandId::Undo);
    assert!(s.selected_ruler().unwrap().geometry.perspective().unwrap().grid_corner().unwrap().distance(c0) < 1.);

    let mid_y = s.page_size().y * 0.5;
    guide_drag(&mut s, &[[c0.x, c0.y], [c0.x, mid_y + 2.]]);
    let held = s.selected_ruler().unwrap().geometry.perspective().unwrap().grid_corner().unwrap();
    assert!(held.y > mid_y + 5., "corner stays held off the horizon on the pen's side");
    invoke(&mut s, CommandId::Undo);

    let mirror_y = s.page_size().y - c0.y;
    guide_pen(&mut s, 21, PenPhase::Down, [c0.x, c0.y]);
    guide_pen(&mut s, 22, PenPhase::Move, [c0.x, mirror_y]);
    let ceil = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert!(ceil.grid_corner().unwrap().distance(Point { x: c0.x, y: mirror_y }) < 1.);
    assert!((ceil.grid_size_px(s.page_size().x).unwrap() - 64.).abs() < 0.5, "mirrored ceiling keeps real size");
    let ceil_lines = ceil.grid_lines(layer_core::Rect { min: Point::default(), max: s.page_size() }, s.page_size().x, s.ruler_unit());
    assert!(!ceil_lines.is_empty() && ceil_lines.iter().all(|(_, [a, b])| a.y < mid_y && b.y < mid_y), "ceiling grid lies above horizon");
    guide_pen(&mut s, 23, PenPhase::Move, [c0.x, c0.y]);
    guide_pen(&mut s, 24, PenPhase::Up, [c0.x, c0.y]);
    let back_floor = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert!(back_floor.grid_corner().unwrap().distance(c0) < 1.);
    assert!((back_floor.grid_size_px(s.page_size().x).unwrap() - 64.).abs() < 0.5);
    let floor_lines = back_floor.grid_lines(layer_core::Rect { min: Point::default(), max: s.page_size() }, s.page_size().x, s.ruler_unit());
    assert!(!floor_lines.is_empty() && floor_lines.iter().all(|(_, [a, b])| a.y > mid_y && b.y > mid_y), "dragging back puts grid below horizon");

    invoke(&mut s, CommandId::Move);
    assert!(!has_corner_square(&s, c0), "Move tool hides grid corner handle");
    guide_drag(&mut s, &[[c0.x, c0.y], [c0.x + 60., c0.y + 40.]]);
    assert!(guides(&s)[0].geometry.perspective().unwrap().grid_corner().unwrap().distance(c0) < 1., "Move tool cannot drag grid corner");

    invoke(&mut s, CommandId::Ruler);
    s.select_ruler(guides(&s)[0]);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::OnePoint } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: None } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    let one0 = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    let vp0 = one0.targets()[0];
    let c1 = one0.grid_corner().unwrap();
    guide_drag(&mut s, &[[c1.x, c1.y], [c1.x + 50., c1.y - 30.]]);
    let one1 = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert_eq!(one1.targets()[0], vp0, "dragging 1-point floor corner leaves the vanishing point untouched");
    assert!(one1.grid_corner().unwrap().distance(Point { x: c1.x + 50., y: c1.y - 30. }) < 1.);

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: None } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Left) } }).unwrap();
    let side0 = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    let sc0 = side0.grid_corner().unwrap();
    let spx0 = side0.grid_size_px(s.page_size().x).unwrap();
    let mid_x = s.page_size().x * 0.5;
    let mirror_x = s.page_size().x - sc0.x;
    guide_pen(&mut s, 31, PenPhase::Down, [sc0.x, sc0.y]);
    guide_pen(&mut s, 32, PenPhase::Move, [mirror_x, sc0.y]);
    let right_side = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert!(right_side.grid_corner().unwrap().distance(Point { x: mirror_x, y: sc0.y }) < 1.);
    assert!((right_side.grid_size_px(s.page_size().x).unwrap() - spx0).abs() < 0.5, "mirrored 1-point side wall keeps real size");
    let right_lines = right_side.grid_lines(layer_core::Rect { min: Point::default(), max: s.page_size() }, s.page_size().x, s.ruler_unit());
    assert!(!right_lines.is_empty() && right_lines.iter().all(|(_, [a, b])| a.x > mid_x && b.x > mid_x), "right wall grid lies on pen's side");
    guide_pen(&mut s, 33, PenPhase::Move, [sc0.x, sc0.y]);
    guide_pen(&mut s, 34, PenPhase::Up, [sc0.x, sc0.y]);
    let back_side = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert!(back_side.grid_corner().unwrap().distance(sc0) < 1.);
    assert!((back_side.grid_size_px(s.page_size().x).unwrap() - spx0).abs() < 0.5);
    let left_lines = back_side.grid_lines(layer_core::Rect { min: Point::default(), max: s.page_size() }, s.page_size().x, s.ruler_unit());
    assert!(!left_lines.is_empty() && left_lines.iter().all(|(_, [a, b])| a.x < mid_x && b.x < mid_x), "dragging back puts side wall grid on left");
}

#[test]
fn perspective_grid_mark_square_prompt_overlay_face_1_1_reset_and_match_carry() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    let ruler_id = s.selected_ruler().unwrap().id;
    let no_cam = layer_core::Perspective::new(
        layer_core::Affine::translation(page_middle(&s)),
        layer_core::PerspectivePoints::Two { left: Some(50.), right: Some(250.) },
    ).with_grid_face(Some(layer_core::PerspectiveFace::Floor), s.page_size());
    s.put_ruler(layer_core::Ruler::new(ruler_id, layer_core::RulerGeometry::Perspective(no_cam))).unwrap();
    s.refresh_tools();
    assert!(s.selected_ruler().unwrap().geometry.perspective().unwrap().camera(s.page_size().x).is_none());

    s.dispatch(UiAction::Ruler { action: RulerAction::StartMarkSquare }).unwrap();
    let bar = s.state.canvas_bar.as_ref().unwrap();
    assert_eq!(bar.context.kind, CanvasBarKind::Picker);
    assert_eq!(bar.label.as_deref(), Some("Drag across something square"));
    assert_eq!(bar.completion.len(), 1);
    assert!(s.canvas_bar_menu(bar.context, 0).is_none(), "prompt bar has no more menu");
    assert!(s.state.settings_bar.is_none());

    key(&mut s, "escape", true, false, false);
    assert!(s.rulers.prompt.is_none());
    assert_eq!(s.state.canvas_bar.as_ref().unwrap().context.kind, CanvasBarKind::Guide);

    s.dispatch(UiAction::Ruler { action: RulerAction::StartMarkSquare }).unwrap();
    let undo_before = s.engine.undo_len();
    let (start, end) = (Point { x: 400., y: 480. }, Point { x: 560., y: 420. });
    guide_pen(&mut s, 1, PenPhase::Down, [start.x, start.y]);
    guide_pen(&mut s, 2, PenPhase::Move, [end.x, end.y]);
    let mut segs = Vec::new();
    s.append_ruler_overlay(&mut segs);
    let quad = no_cam.mark_square_quad(start, end, s.page_size().x, s.ruler_unit()).unwrap();
    let map = s.document_to_logical();
    for i in 0..4 {
        let (a, b) = (map(quad[i]), map(quad[(i + 1) % 4]));
        assert!(segs.iter().any(|seg| (seg.from[0] - a[0]).hypot(seg.from[1] - a[1]) < 1. && (seg.to[0] - b[0]).hypot(seg.to[1] - b[1]) < 1.), "side {i} shows while dragging Mark square");
    }
    guide_pen(&mut s, 3, PenPhase::Up, [end.x, end.y]);
    assert!(s.rulers.prompt.is_none(), "lifting ends Mark square prompt");
    assert_eq!(s.engine.undo_len(), undo_before + 1, "Mark square commits in one undo step");

    let marked = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert!(marked.has_square_mark(layer_core::PerspectiveFace::Floor));
    assert!(marked.grid_corner().unwrap().distance(start) < 1.);
    let square_btn = |s: &UiSession<Recorder>| match s.state.tool_extra.iter().find(|o| matches!(o, ToolOption::Button { id: "perspective-grid-square", .. })).unwrap() {
        ToolOption::Button { item, .. } => item.label.to_string(),
        _ => unreachable!(),
    };
    assert_eq!(square_btn(&s), "Reset proportions");
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Left) } }).unwrap();
    assert_eq!(square_btn(&s), "Fit grid to a square…", "other face without mark still says Fit grid to a square…");
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    assert_eq!(square_btn(&s), "Reset proportions");

    let face_map = marked.face(layer_core::PerspectiveFace::Floor, start, s.page_size().x).unwrap();
    let flat_end = face_map.inverse().unwrap().map(end).unwrap();
    assert!((flat_end.x.abs() - flat_end.y.abs()).abs() < 1e-2, "1:1 shape on marked face uses the mark even when Lens is unset");

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: None } }).unwrap();
    assert!(s.selected_ruler().unwrap().geometry.perspective().unwrap().has_square_mark(layer_core::PerspectiveFace::Floor), "mark survives turning grid off");
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::ResetPerspectiveSquare }).unwrap();
    assert!(!s.selected_ruler().unwrap().geometry.perspective().unwrap().has_square_mark(layer_core::PerspectiveFace::Floor));
    assert_eq!(square_btn(&s), "Fit grid to a square…");

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGridSnap }).unwrap();
    let px_before = s.selected_ruler().unwrap().geometry.perspective().unwrap().grid_size_px(s.page_size().x).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
    guide_drag(&mut s, &[[200., 400.], [0., 350.]]);
    guide_drag(&mut s, &[[200., 200.], [0., 250.]]);
    guide_drag(&mut s, &[[600., 400.], [800., 340.]]);
    guide_drag(&mut s, &[[600., 160.], [800., 180.]]);
    let preview_g = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert!(preview_g.grid.is_some(), "tracing preview already carries over the grid");
    assert!(preview_g.grid.unwrap().snap);
    assert!((preview_g.grid_size_px(s.page_size().x).unwrap() - px_before).abs() < 0.5);
    invoke(&mut s, CommandId::ApplyTransform);
    let done_g = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    assert_eq!(done_g.grid.unwrap().face, layer_core::PerspectiveFace::Floor);
    assert!(done_g.grid.unwrap().snap);
    assert_eq!(done_g.squares, layer_core::Perspective::DEFAULT_SQUARES, "full Match picture resets marked squares");

    s.dispatch(UiAction::Ruler { action: RulerAction::StartMarkSquare }).unwrap();
    invoke(&mut s, CommandId::Undo);
    assert!(s.rulers.prompt.is_none() || s.selected_ruler().unwrap().geometry.perspective().unwrap().grid.is_some(), "Undo acts on document while prompt is up");

    let mut s1 = page_session();
    setup_perspective(&mut s1, layer_core::PerspectivePreset::OnePoint);
    s1.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    let unit = s1.ruler_unit();
    let mid = page_middle(&s1);
    let floor_before = s1.selected_ruler().unwrap().geometry.perspective().unwrap();
    let undo_before = s1.engine.undo_len();
    let prompt_segs = |s: &UiSession<Recorder>| {
        let mut out = Vec::new();
        s.append_prompt_overlay(&mut out);
        out.len()
    };
    s1.dispatch(UiAction::Ruler { action: RulerAction::StartMarkSquare }).unwrap();
    let start = Point { x: mid.x - 40. * unit, y: mid.y + 28. * unit };
    for (label, end) in [
        ("past horizon", Point { x: mid.x + 60. * unit, y: mid.y - 22. * unit }),
        ("3 px below horizon", Point { x: mid.x + 60. * unit, y: mid.y + 3. * unit }),
    ] {
        guide_pen(&mut s1, 41, PenPhase::Down, [start.x, start.y]);
        guide_pen(&mut s1, 42, PenPhase::Move, [end.x, end.y]);
        assert_eq!(prompt_segs(&s1), 0, "{label}: invalid drag shows no preview");
        guide_pen(&mut s1, 43, PenPhase::Up, [end.x, end.y]);
        assert!(s1.rulers.prompt.is_some(), "{label}: prompt stays up");
        assert_eq!(s1.engine.undo_len(), undo_before, "{label}: leaves undo unchanged");
        assert_eq!(s1.selected_ruler().unwrap().geometry.perspective().unwrap(), floor_before, "{label}: leaves grid and squares unchanged");
    }
    let down_end = Point { x: mid.x + 80. * unit, y: mid.y + 120. * unit };
    guide_pen(&mut s1, 44, PenPhase::Down, [start.x, start.y]);
    guide_pen(&mut s1, 45, PenPhase::Move, [down_end.x, down_end.y]);
    assert_eq!(prompt_segs(&s1), 4, "same start ending further down shows 4-side preview");
    guide_pen(&mut s1, 46, PenPhase::Up, [down_end.x, down_end.y]);
    assert!(s1.rulers.prompt.is_none(), "valid drag commits and closes prompt");
    assert_eq!(s1.engine.undo_len(), undo_before + 1);
    assert!(s1.selected_ruler().unwrap().geometry.perspective().unwrap().has_square_mark(layer_core::PerspectiveFace::Floor));

    s1.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Left) } }).unwrap();
    let wall_before = s1.selected_ruler().unwrap().geometry.perspective().unwrap();
    let wall_undo = s1.engine.undo_len();
    s1.dispatch(UiAction::Ruler { action: RulerAction::StartMarkSquare }).unwrap();
    let w_start = Point { x: mid.x - 28. * unit, y: mid.y + 40. * unit };
    let w_past = Point { x: mid.x + 22. * unit, y: mid.y + 120. * unit };
    guide_pen(&mut s1, 51, PenPhase::Down, [w_start.x, w_start.y]);
    guide_pen(&mut s1, 52, PenPhase::Move, [w_past.x, w_past.y]);
    assert_eq!(prompt_segs(&s1), 0, "wall end past vanishing point shows no preview");
    guide_pen(&mut s1, 53, PenPhase::Up, [w_past.x, w_past.y]);
    assert!(s1.rulers.prompt.is_some(), "wall end past point leaves prompt up");
    assert_eq!(s1.engine.undo_len(), wall_undo);
    assert_eq!(s1.selected_ruler().unwrap().geometry.perspective().unwrap(), wall_before);
}

#[test]
fn perspective_grid_snap_strokes_zero_hook_tap_rechoose_shapes_selections_line_path_and_auto() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    s.set_ruler_control("ruler_grid_size", 64., true).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGridSnap }).unwrap();
    let guide = s.selected_ruler().unwrap().geometry.perspective().unwrap();
    let page_w = s.page_size().x;
    let unit = s.ruler_unit();
    let map = guide.grid_map(page_w).unwrap();
    let inv = map.inverse().unwrap();
    let gsize = guide.grid.unwrap().size;
    let is_grid_coord = |v: f32| (v / gsize - (v / gsize).round()).abs() < 0.03;

    s.select_brush(layer_core::DefaultBrushPreset::GPen as u32).unwrap();
    invoke(&mut s, CommandId::Brush);
    for step in 0..8 { s.frame(step * 16_000_000, step * 16_000_000).unwrap(); }
    let press = map.map(Point { x: gsize * 0.35, y: gsize * 0.35 }).unwrap();
    let pen_at = |s: &UiSession<Recorder>, seq, phase, pt: Point, ts| {
        let mut e = event(s, seq, phase, 0.8);
        e.device_id = 1;
        e.timestamp_ns = ts;
        e.surface_position = on_surface(s, pt);
        e.flags = layer_engine::SampleFlags::PRIMARY;
        e
    };

    s.cursor_input(Some(pen_at(&s, 1, PenPhase::Hover, press, 1_000_000)));
    let hover = s.hover_ruler_constraint().unwrap();
    assert!(hover.has_grid_snap(), "hover snaps grid directions to nearest visible grid lines");
    let mut hover_segs = Vec::new();
    s.append_ruler_overlay(&mut hover_segs);
    let horizon_count = hover_segs.iter().filter(|seg| seg.marker < 0. && ((seg.distance as u32 & 63) as f32 / 63.) >= 0.99).count();
    let live_count = hover_segs.iter().filter(|seg| seg.marker == 0.).count();
    assert_eq!((horizon_count, live_count), (1, 3), "horizon + 3 striped hover lines");

    let dir0 = layer_core::Perspective::target_direction(guide.targets()[0], press).unwrap();
    s.engine.backend_mut().recorded_dabs.clear();
    let t0 = 500_000_000u64;
    s.pen(pen_at(&s, 10, PenPhase::Down, press, t0));
    assert!(s.held_perspective_constraint().is_some(), "Waiting holds Down until direction is chosen");
    let move1 = Point { x: press.x + dir0.x * 16. * unit, y: press.y + dir0.y * 16. * unit };
    let move2 = Point { x: press.x + dir0.x * 70. * unit, y: press.y + dir0.y * 70. * unit };
    s.pen(pen_at(&s, 11, PenPhase::Move, move1, t0 + 8_000_000));
    s.pen(pen_at(&s, 12, PenPhase::Move, move2, t0 + 16_000_000));
    s.frame(t0 + 20_000_000, t0 + 20_000_000).unwrap();
    assert!(s.active_ruler_constraint().is_some_and(|c| c.direction.is_some()), "drawing shows resolved grid line strong");
    s.pen(pen_at(&s, 13, PenPhase::Up, move2, t0 + 24_000_000));
    for step in 0..8 { s.frame(t0 + 32_000_000 + step * 16_000_000, t0 + 32_000_000 + step * 16_000_000).unwrap(); }
    assert!(!s.engine.backend().recorded_dabs.is_empty());
    for dab in &s.engine.backend().recorded_dabs {
        let flat = inv.map(dab.center).unwrap();
        assert!(is_grid_coord(flat.y), "every dab including first lies on grid line with zero hook: flat={flat:?} gsize={gsize}");
    }

    s.engine.backend_mut().recorded_dabs.clear();
    let t1 = t0 + 500_000_000;
    s.pen(pen_at(&s, 20, PenPhase::Down, press, t1));
    s.pen(pen_at(&s, 21, PenPhase::Up, press, t1 + 10_000_000));
    for step in 0..8 { s.frame(t1 + 20_000_000 + step * 16_000_000, t1 + 20_000_000 + step * 16_000_000).unwrap(); }
    assert!(!s.engine.backend().recorded_dabs.is_empty(), "tap still paints");
    let tap_dab = s.engine.backend().recorded_dabs[0].center;
    assert!(tap_dab.distance(press) < 1., "tap stays at exact real press");

    s.engine.backend_mut().canvas_batches.clear();
    let t2 = t1 + 500_000_000;
    s.pen(pen_at(&s, 30, PenPhase::Down, press, t2));
    s.pen(pen_at(&s, 31, PenPhase::Move, move2, t2 + 10_000_000));
    s.pen(pen_at(&s, 32, PenPhase::Move, press, t2 + 20_000_000));
    s.frame(t2 + 30_000_000, t2 + 30_000_000).unwrap();
    s.frame(t2 + 250_000_000, t2 + 250_000_000).unwrap();
    assert!(s.held_perspective_constraint().is_some(), "returning to real press pauses with candidates shown");
    let dir1 = layer_core::Perspective::target_direction(guide.targets()[1], press).unwrap();
    let other_end = Point { x: press.x + dir1.x * 60. * unit, y: press.y + dir1.y * 60. * unit };
    s.pen(pen_at(&s, 33, PenPhase::Move, other_end, t2 + 260_000_000));
    s.pen(pen_at(&s, 34, PenPhase::Up, other_end, t2 + 270_000_000));
    for step in 0..8 { s.frame(t2 + 280_000_000 + step * 16_000_000, t2 + 280_000_000 + step * 16_000_000).unwrap(); }
    let final_dabs: Vec<_> = s.engine.backend().canvas_batches.iter().flat_map(|(_, _, dabs)| dabs.iter()).collect();
    assert!(!final_dabs.is_empty());
    for dab in final_dabs {
        let flat = inv.map(dab.center).unwrap();
        assert!(is_grid_coord(flat.x), "rechosen direction starts on grid line with zero hook: flat={flat:?}");
    }

    let past_cutoff = Point { x: s.page_size().x * 0.5, y: s.page_size().y * 0.5 + 2. };
    s.cursor_input(Some(pen_at(&s, 39, PenPhase::Hover, past_cutoff, t2 + 395_000_000)));
    assert!(s.hover_ruler_constraint().is_some_and(|c| !c.has_grid_snap()), "hover past cutoff catches no grid line");

    invoke(&mut s, CommandId::SnapRulers);
    assert!(s.hover_ruler_constraint().is_none(), "Snap to guides off disables grid snapping");
    invoke(&mut s, CommandId::SnapRulers);

    layer(&mut s, LayerAction::NewVector);
    let vlayer = s.engine.document().working.occurrence.unwrap();
    let shape_a = map.map(Point { x: gsize * 0.25, y: gsize * 0.25 }).unwrap();
    let shape_b = map.map(Point { x: gsize * 1.85, y: gsize * 1.15 }).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline } } }).unwrap();
    guide_drag(&mut s, &[[shape_a.x, shape_a.y], [shape_b.x, shape_b.y]]);
    let paths: Vec<_> = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().map(|(_, p)| p.clone()).collect();
    assert_eq!(paths.len(), 1, "Auto places shape on grid face immediately");
    for anchor in paths[0].geometry.subpaths()[0].anchors() {
        let flat = inv.map(Point { x: anchor.point()[0] as f32, y: anchor.point()[1] as f32 }).unwrap();
        assert!(is_grid_coord(flat.x) && is_grid_coord(flat.y), "shape corner snaps to grid crossing: {flat:?}");
    }

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveFace { face: Some(layer_core::PerspectiveFace::Left) } }).unwrap();
    for step in 0..4 { s.frame(t2 + 400_000_000 + step * 16_000_000, t2 + 400_000_000 + step * 16_000_000).unwrap(); }
    assert_eq!(s.effective_face(guide), Some(layer_core::PerspectiveFace::Left), "explicit Face wins over Grid");
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveFace { face: None } }).unwrap();
    assert_eq!(s.effective_face(guide), Some(layer_core::PerspectiveFace::Floor), "Auto uses Grid face");
    let mut off_guide = guide;
    off_guide.off.set(0, true);
    assert_eq!(s.effective_face(off_guide), None, "Auto drops Grid face if one of its directions is off");

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Selection { kind: SelectionTool::Rectangle } } }).unwrap();
    guide_drag(&mut s, &[[shape_a.x, shape_a.y], [shape_b.x, shape_b.y]]);
    assert!(s.engine.document().working.selection.is_some(), "Selection on grid face commits");

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Line, paint: FigurePaint::Outline } } }).unwrap();
    let line_end = Point { x: press.x + dir0.x * 120. * unit, y: press.y + dir0.y * 120. * unit };
    guide_drag(&mut s, &[[press.x, press.y], [line_end.x, line_end.y]]);
    let line_path = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().last().unwrap().1.clone();
    for anchor in line_path.geometry.subpaths()[0].anchors() {
        let flat = inv.map(Point { x: anchor.point()[0] as f32, y: anchor.point()[1] as f32 }).unwrap();
        assert!(is_grid_coord(flat.x) && is_grid_coord(flat.y), "Line lands on grid crossings: {flat:?}");
    }

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } } }).unwrap();
    guide_drag(&mut s, &[[shape_a.x, shape_a.y], [shape_a.x, shape_a.y]]);
    let path_next = map.map(Point { x: gsize * 1.9, y: gsize * 0.1 }).unwrap();
    guide_drag(&mut s, &[[path_next.x, path_next.y], [path_next.x, path_next.y]]);
    invoke(&mut s, CommandId::FinishPath);
    let drawn_path = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().last().unwrap().1.clone();
    for anchor in drawn_path.geometry.subpaths()[0].anchors() {
        let flat = inv.map(Point { x: anchor.point()[0] as f32, y: anchor.point()[1] as f32 }).unwrap();
        assert!(is_grid_coord(flat.x) && is_grid_coord(flat.y), "straight Path anchors snap to grid crossings: {flat:?}");
    }
}

#[test]
fn perspective_extra_points_add_snap_match_delete_and_stroke() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    let id = s.selected_ruler().unwrap().id;
    let mid = page_middle(&s);
    let two = layer_core::Perspective::new(
        layer_core::Affine::translation(mid),
        layer_core::PerspectivePoints::Two { left: Some(-200.), right: Some(200.) },
    );
    s.put_ruler(layer_core::Ruler::new(id, layer_core::RulerGeometry::Perspective(two))).unwrap();
    s.refresh_tools();
    let unit = s.ruler_unit();

    let points_menu = |s: &UiSession<Recorder>| {
        let bar = s.state.canvas_bar.clone().unwrap();
        s.canvas_bar_choice_menu(bar.context, CanvasBarMenu::Perspective.id()).unwrap().sections.concat()
    };
    let add_item = points_menu(&s).into_iter().find(|i| i.label == "Add point").unwrap();
    assert!(add_item.enabled);
    let undo0 = s.engine.undo_len();
    s.dispatch(add_item.action.unwrap()).unwrap();
    let bar = s.state.canvas_bar.as_ref().unwrap();
    assert_eq!(bar.context.kind, CanvasBarKind::Picker);
    assert_eq!(bar.label.as_deref(), Some("Tap where the point goes"));
    assert_eq!(bar.completion.len(), 1);
    assert!(s.state.settings_bar.is_none());

    key(&mut s, "escape", true, false, false);
    assert!(s.rulers.prompt.is_none() && s.engine.undo_len() == undo0);

    s.dispatch(UiAction::Ruler { action: RulerAction::StartAddPoint }).unwrap();
    invoke(&mut s, CommandId::Brush);
    assert!(s.rulers.prompt.is_none() && s.engine.undo_len() == undo0, "changing tool cancels Add point without Undo");
    pick_ruler(&mut s, RulerKind::Perspective);

    s.dispatch(UiAction::Ruler { action: RulerAction::StartAddPoint }).unwrap();
    let layer_core::PerspectiveTarget::Point(left_pt) = selected_perspective(&s).targets()[0] else { panic!() };
    let near_up = [left_pt.x + 4. * unit, left_pt.y - 180.];
    guide_pen(&mut s, 1, PenPhase::Down, near_up);
    guide_pen(&mut s, 2, PenPhase::Move, near_up);
    let mut segs = Vec::new();
    s.append_ruler_overlay(&mut segs);
    assert!(segs.iter().any(|seg| seg.marker == 2.), "preview shows handle under pen");
    guide_pen(&mut s, 3, PenPhase::Up, near_up);
    assert!(s.rulers.prompt.is_none());
    assert_eq!(s.engine.undo_len(), undo0 + 1, "Add point lands in one Undo step");
    let layer_core::PerspectiveTarget::Point(p4) = selected_perspective(&s).target(3).unwrap() else { panic!() };
    assert!((p4.x - left_pt.x).abs() < 0.5 && (p4.y - (left_pt.y - 180.)).abs() < 0.5, "extra point catches upright through Left");

    let edge_items = |s: &UiSession<Recorder>| match s.state.tool_extra.iter().find(|o| matches!(o, ToolOption::Choice { id: "perspective-edge-sets", .. })).unwrap() {
        ToolOption::Choice { items, .. } => items.iter().map(|i| (i.label.to_string(), i.selected)).collect::<Vec<_>>(),
        _ => unreachable!(),
    };
    let dir_items = |s: &UiSession<Recorder>| match s.state.tool_extra.iter().find(|o| matches!(o, ToolOption::Checklist { id: "perspective-directions", .. })).unwrap() {
        ToolOption::Checklist { items, .. } => items.iter().map(|i| (i.label.to_string(), i.selected)).collect::<Vec<_>>(),
        _ => unreachable!(),
    };
    assert!(edge_items(&s).iter().any(|(l, sel)| l == "Point 4" && *sel), "Point 4 is chosen under Edge sets after adding");
    assert!(dir_items(&s).iter().any(|(l, sel)| l == "Point 4" && *sel));

    s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
    let target_p4 = Point { x: left_pt.x + 120., y: left_pt.y - 160. };
    guide_drag(&mut s, &[[target_p4.x - 100., target_p4.y + 100.], [target_p4.x - 40., target_p4.y + 40.]]);
    guide_drag(&mut s, &[[target_p4.x + 100., target_p4.y + 100.], [target_p4.x + 40., target_p4.y + 40.]]);
    invoke(&mut s, CommandId::ApplyTransform);
    let layer_core::PerspectiveTarget::Point(matched_p4) = selected_perspective(&s).target(3).unwrap() else { panic!() };
    assert!(matched_p4.distance(target_p4) < 2., "Match picture sets Point 4 from two edges");
    assert_eq!(selected_perspective(&s).targets()[0], layer_core::PerspectiveTarget::Point(left_pt), "Left stays untouched");

    for at in [[mid.x + 80., mid.y - 170.], [mid.x + 220., mid.y - 150.]] {
        s.dispatch(UiAction::Ruler { action: RulerAction::StartAddPoint }).unwrap();
        guide_pen(&mut s, 10, PenPhase::Down, at);
        guide_pen(&mut s, 11, PenPhase::Up, at);
    }
    assert!(!points_menu(&s).into_iter().find(|i| i.label == "Add point").unwrap().enabled, "Add point dims at 3 extra points");
    assert!(s.dispatch(UiAction::Ruler { action: RulerAction::StartAddPoint }).is_err());

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveDirection { slot: 4 } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleLockPoint { slot: 4 } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::StartAddLine { slot: 4 } }).unwrap();
    guide_pen(&mut s, 12, PenPhase::Down, [mid.x, mid.y + 80.]);
    guide_pen(&mut s, 13, PenPhase::Up, [mid.x, mid.y + 80.]);

    s.dispatch(UiAction::Ruler { action: RulerAction::DeletePerspectivePoint { slot: 3 } }).unwrap();
    let after = selected_perspective(&s);
    assert!(after.extra[0].is_none() && after.extra[1].is_some() && after.extra[2].is_some());
    assert!(after.off.contains(4) && after.locked.contains(4) && after.line_count() == 1, "deleting Point 4 leaves Point 5 off, lock and line alone");
    assert_eq!(dir_items(&s).into_iter().map(|(l, _)| l).collect::<Vec<_>>(), ["Left", "Right", "Upright", "Point 5", "Point 6"]);

    s.dispatch(UiAction::Ruler { action: RulerAction::StartAddPoint }).unwrap();
    let roof = [mid.x, mid.y - 220.];
    guide_pen(&mut s, 14, PenPhase::Down, roof);
    guide_pen(&mut s, 15, PenPhase::Up, roof);
    let p4_pos = match selected_perspective(&s).target(3).unwrap() { layer_core::PerspectiveTarget::Point(p) => p, _ => panic!() };
    let grid_labels: Vec<_> = match s.state.tool_extra.iter().find(|o| matches!(o, ToolOption::Choice { id: "perspective-grid", .. })).unwrap() {
        ToolOption::Choice { items, .. } => items.iter().map(|i| i.label.to_string()).collect(),
        _ => unreachable!(),
    };
    assert_eq!(grid_labels, ["Off", "Floor", "Left wall", "Right wall"], "extra points never become a face");

    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    for step in 0..4 { s.frame(10_000_000 + step * 16_000_000, 10_000_000 + step * 16_000_000).unwrap(); }
    s.engine.backend_mut().recorded_dabs.clear();
    let stroke_start = Point { x: mid.x + 140., y: mid.y + 140. };
    let dir4 = layer_core::Perspective::target_direction(layer_core::PerspectiveTarget::Point(p4_pos), stroke_start).unwrap();
    let stroke_end = Point { x: stroke_start.x + dir4.x * 120., y: stroke_start.y + dir4.y * 120. };
    let t0 = 500_000_000u64;
    let pen_at = |s: &UiSession<Recorder>, seq, phase, pt: Point, t| {
        let mut e = event(s, seq, phase, 0.7);
        e.timestamp_ns = t;
        e.surface_position = on_surface(s, pt);
        e
    };
    s.pen(pen_at(&s, 20, PenPhase::Down, stroke_start, t0));
    s.pen(pen_at(&s, 21, PenPhase::Move, stroke_end, t0 + 20_000_000));
    s.pen(pen_at(&s, 22, PenPhase::Up, stroke_end, t0 + 40_000_000));
    for step in 0..8 { s.frame(t0 + 50_000_000 + step * 16_000_000, t0 + 50_000_000 + step * 16_000_000).unwrap(); }
    let dabs = &s.engine.backend().recorded_dabs;
    assert!(!dabs.is_empty());
    for dab in dabs {
        let perp = ((dab.center.x - stroke_start.x) * dir4.y - (dab.center.y - stroke_start.y) * dir4.x).abs();
        assert!(perp < 1.5, "brush stroke follows Point 4 (perp={perp})");
    }

    layer(&mut s, LayerAction::NewVector);
    let vlayer = s.engine.document().working.occurrence.unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Line, paint: FigurePaint::Outline } } }).unwrap();
    guide_drag(&mut s, &[[stroke_start.x, stroke_start.y], [stroke_end.x + 2., stroke_end.y - 2.]]);
    let line_path = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().last().unwrap().1.clone();
    let end_a = line_path.geometry.subpaths()[0].anchors().nth(1).unwrap().point();
    let line_perp = ((end_a[0] as f32 - stroke_start.x) * dir4.y - (end_a[1] as f32 - stroke_start.y) * dir4.x).abs();
    assert!(line_perp < 1., "Line tool snaps to Point 4 (perp={line_perp})");

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } } }).unwrap();
    guide_drag(&mut s, &[[stroke_start.x, stroke_start.y], [stroke_start.x, stroke_start.y]]);
    guide_drag(&mut s, &[[stroke_end.x + 2., stroke_end.y - 2.], [stroke_end.x + 2., stroke_end.y - 2.]]);
    invoke(&mut s, CommandId::FinishPath);
    let path_item = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().last().unwrap().1.clone();
    let path_end = path_item.geometry.subpaths()[0].anchors().nth(1).unwrap().point();
    let path_perp = ((path_end[0] as f32 - stroke_start.x) * dir4.y - (path_end[1] as f32 - stroke_start.y) * dir4.x).abs();
    assert!(path_perp < 1., "Path tool snaps to Point 4 (perp={path_perp})");
}

#[test]
fn perspective_point_locks_block_moves_dim_controls_and_follow_horizon() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::OnePoint);
    let more_items = |s: &UiSession<Recorder>| {
        let bar = s.state.canvas_bar.clone().unwrap();
        s.canvas_bar_more_raw_sections(bar.context).concat()
    };
    let points_menu = |s: &UiSession<Recorder>| {
        let bar = s.state.canvas_bar.clone().unwrap();
        s.canvas_bar_choice_menu(bar.context, CanvasBarMenu::Perspective.id()).unwrap().sections.concat()
    };

    let layer_core::PerspectiveTarget::Point(depth_pt) = selected_perspective(&s).targets()[0] else { panic!() };
    guide_drag(&mut s, &[[depth_pt.x, depth_pt.y], [depth_pt.x, depth_pt.y]]);
    assert_eq!(s.rulers.edge_target, Some(0), "1-point single point stays chosen on tap");
    let more1 = more_items(&s);
    assert!(more1.iter().all(|i| i.label != "Delete point"), "1-point Depth cannot be deleted");
    let lock1 = more1.iter().find(|i| i.label == "Lock point").unwrap();
    assert_eq!(lock1.selected, Some(false));
    assert!(more1.iter().any(|i| i.label == "Add line" && i.enabled));

    let undo0 = s.engine.undo_len();
    s.dispatch(lock1.action.clone().unwrap()).unwrap();
    assert_eq!(s.engine.undo_len(), undo0 + 1, "Lock point is one Undo step");
    assert_eq!(more_items(&s).iter().find(|i| i.label == "Lock point").unwrap().selected, Some(true));
    assert!(!points_menu(&s).into_iter().find(|i| i.label == "Match picture").unwrap().enabled, "1-point Match picture dims when Depth is locked");
    assert!(s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).is_err());
    let before1 = selected_perspective(&s);
    guide_drag(&mut s, &[[depth_pt.x, depth_pt.y], [depth_pt.x + 100., depth_pt.y + 40.]]);
    assert_eq!(selected_perspective(&s), before1, "dragging locked 1-point Depth does nothing");
    assert!(!s.state.tool_settings.iter().find(|c| c.id == "ruler_lens").unwrap().details.disabled, "1-point Lens still works because it does not move Depth");
    guide_drag(&mut s, &[[depth_pt.x, depth_pt.y], [depth_pt.x, depth_pt.y]]);
    assert_eq!(s.rulers.edge_target, None, "tapping 1-point Depth again deselects it");

    let mid = page_middle(&s);
    let id = s.selected_ruler().unwrap().id;
    let two = layer_core::Perspective::new(
        layer_core::Affine::translation(mid),
        layer_core::PerspectivePoints::Two { left: Some(-200.), right: Some(200.) },
    );
    s.put_ruler(layer_core::Ruler::new(id, layer_core::RulerGeometry::Perspective(two))).unwrap();
    s.refresh_tools();
    let [layer_core::PerspectiveTarget::Point(left_pt), layer_core::PerspectiveTarget::Point(right_pt), _] = selected_perspective(&s).targets() else { panic!() };
    guide_drag(&mut s, &[[left_pt.x, left_pt.y], [left_pt.x, left_pt.y]]);
    let more2 = more_items(&s);
    assert!(more2.iter().any(|i| i.label == "Delete point") && more2.iter().any(|i| i.label == "Lock point") && more2.iter().any(|i| i.label == "Add line"));
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleLockPoint { slot: 0 } }).unwrap();
    let locked2 = selected_perspective(&s);

    let mut segs = Vec::new();
    s.append_ruler_overlay(&mut segs);
    let map = s.document_to_logical();
    let left_log = map(left_pt);
    let left_dot = segs.iter().find(|seg| seg.marker == 2. && ((seg.from[0] + seg.to[0]) * 0.5 - left_log[0]).abs() < 1.).unwrap();
    assert!(((left_dot.to[0] - left_dot.from[0]) - 4.).abs() < 0.1, "locked point draws as a 4px dot instead of an 8px square");

    assert!(s.state.tool_settings.iter().find(|c| c.id == "ruler_lens").unwrap().details.disabled, "Lens dims when Left is locked");
    assert!(s.state.tool_settings.iter().find(|c| c.id == "ruler_turn").unwrap().details.disabled, "Turn dims when Left is locked");
    assert!(s.set_ruler_control("ruler_lens", 35., true).is_err());
    assert!(s.set_ruler_control("ruler_turn", 0.5, true).is_err());
    assert!(!more_items(&s).iter().find(|i| i.label == "Station point").unwrap().enabled, "Station point dims when Left is locked");
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleStationPoint }).unwrap();
    assert!(s.station_mark().is_none(), "station point handle stays hidden when it would move a locked point");
    assert!(!points_menu(&s).into_iter().find(|i| i.label == "Match picture").unwrap().enabled, "Match picture dims for locked Left");

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveEdge { slot: None } }).unwrap();
    assert!(!points_menu(&s).into_iter().find(|i| i.label == "Match picture").unwrap().enabled, "full Match picture dims under Nearest when Left is locked");
    guide_drag(&mut s, &[[left_pt.x, left_pt.y], [left_pt.x - 80., left_pt.y]]);
    assert_eq!(selected_perspective(&s), locked2, "dragging locked Left does not move it");

    let edge_start = [mid.x - 100., mid.y + 150.];
    guide_drag(&mut s, &[edge_start, [edge_start[0] - 80., edge_start[1] - 40.]]);
    assert_eq!(selected_perspective(&s).targets()[0], layer_core::PerspectiveTarget::Point(left_pt), "Nearest edge drag never moves locked Left");

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveEdge { slot: Some(1) } }).unwrap();
    assert!(points_menu(&s).into_iter().find(|i| i.label == "Match picture").unwrap().enabled, "Match picture enables for unlocked Right");
    s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).unwrap();
    let new_r = Point { x: right_pt.x + 120., y: right_pt.y - 40. };
    guide_drag(&mut s, &[[new_r.x - 140., new_r.y + 80.], [new_r.x - 70., new_r.y + 40.]]);
    guide_drag(&mut s, &[[new_r.x - 140., new_r.y - 40.], [new_r.x - 70., new_r.y - 20.]]);
    invoke(&mut s, CommandId::ApplyTransform);
    let layer_core::PerspectiveTarget::Point(kept_l) = selected_perspective(&s).targets()[0] else { panic!() };
    assert!(kept_l.distance(left_pt) < 1.5, "matching unlocked Right keeps locked Left in place");

    let mut off_view = layer_core::Perspective::new(
        layer_core::Affine::translation(mid),
        layer_core::PerspectivePoints::Two { left: Some(-2400.), right: Some(2400.) },
    ).toggle_lock(0);
    s.put_ruler(layer_core::Ruler::new(id, layer_core::RulerGeometry::Perspective(off_view))).unwrap();
    assert!(s.perspective_away_marks(off_view).iter().any(|(slot, _, _)| *slot == 0), "locked off-screen point keeps its away arrow");

    guide_drag(&mut s, &[[mid.x, mid.y], [mid.x, mid.y + 60.]]);
    assert!((selected_perspective(&s).origin().y - (mid.y + 60.)).abs() < 1., "moving horizon still moves locked points along");
    s.set_ruler_control("ruler_angle", 0.2, true).unwrap();
    assert!((selected_perspective(&s).shown_angle() - 0.2).abs() < 1e-2, "Angle still turns locked guide");
    invoke(&mut s, CommandId::CenterRuler);
    assert!(selected_perspective(&s).origin().distance(mid) < 1., "Center still moves locked guide");

    off_view = selected_perspective(&s);
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    for step in 0..4 { s.frame(10_000_000 + step * 16_000_000, 10_000_000 + step * 16_000_000).unwrap(); }
    s.engine.backend_mut().recorded_dabs.clear();
    let start = Point { x: mid.x + 80., y: mid.y + 150. };
    let dir_l = layer_core::Perspective::target_direction(off_view.targets()[0], start).unwrap();
    let end = Point { x: start.x + dir_l.x * 120., y: start.y + dir_l.y * 120. };
    let t0 = 500_000_000u64;
    let pen_at = |s: &UiSession<Recorder>, seq, phase, pt: Point, t| {
        let mut e = event(s, seq, phase, 0.7);
        e.timestamp_ns = t;
        e.surface_position = on_surface(s, pt);
        e
    };
    s.pen(pen_at(&s, 30, PenPhase::Down, start, t0));
    s.pen(pen_at(&s, 31, PenPhase::Move, end, t0 + 20_000_000));
    s.pen(pen_at(&s, 32, PenPhase::Up, end, t0 + 40_000_000));
    for step in 0..8 { s.frame(t0 + 50_000_000 + step * 16_000_000, t0 + 50_000_000 + step * 16_000_000).unwrap(); }
    assert!(!s.engine.backend().recorded_dabs.is_empty());
    for dab in &s.engine.backend().recorded_dabs {
        let perp = ((dab.center.x - start.x) * dir_l.y - (dab.center.y - start.y) * dir_l.x).abs();
        assert!(perp < 1.5, "locked Left is still drawn toward (perp={perp})");
    }
}

#[test]
fn perspective_added_lines_prompt_swing_delete_stroke_and_limit() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::OnePoint);
    let mid = page_middle(&s);
    let id = s.selected_ruler().unwrap().id;
    let more_items = |s: &UiSession<Recorder>| {
        let bar = s.state.canvas_bar.clone().unwrap();
        s.canvas_bar_more_raw_sections(bar.context).concat()
    };

    guide_drag(&mut s, &[[mid.x, mid.y], [mid.x, mid.y]]);
    let add_line = more_items(&s).into_iter().find(|i| i.label == "Add line").unwrap();
    assert!(add_line.enabled);
    let undo0 = s.engine.undo_len();
    s.dispatch(add_line.action.unwrap()).unwrap();
    let bar = s.state.canvas_bar.as_ref().unwrap();
    assert_eq!(bar.context.kind, CanvasBarKind::Picker);
    assert_eq!(bar.label.as_deref(), Some("Tap where the line goes"));
    assert!(s.state.settings_bar.is_none());

    key(&mut s, "escape", true, false, false);
    assert!(s.rulers.prompt.is_none() && s.engine.undo_len() == undo0);

    s.dispatch(UiAction::Ruler { action: RulerAction::StartAddLine { slot: 0 } }).unwrap();
    let through = [mid.x + 120., mid.y + 120.];
    guide_pen(&mut s, 1, PenPhase::Down, through);
    guide_pen(&mut s, 2, PenPhase::Move, through);
    let mut preview = Vec::new();
    s.append_prompt_overlay(&mut preview);
    assert_eq!(preview.len(), 1, "Add line preview draws one full ray across the page");
    guide_pen(&mut s, 3, PenPhase::Up, through);
    assert!(s.rulers.prompt.is_none());
    assert_eq!(s.engine.undo_len(), undo0 + 1, "Add line commits in one Undo step");
    assert_eq!(selected_perspective(&s).line_count(), 1);

    let swing_to = [mid.x + 120., mid.y + 60.];
    let undo_swing = s.engine.undo_len();
    guide_drag(&mut s, &[through, swing_to]);
    assert_eq!(s.engine.undo_len(), undo_swing + 1, "swinging a line is one Undo step");
    let (_, dir) = selected_perspective(&s).line_ray(0).unwrap();
    let expected = layer_core::Perspective::target_direction(layer_core::PerspectiveTarget::Point(mid), Point { x: swing_to[0], y: swing_to[1] }).unwrap();
    assert!((dir.x * expected.y - dir.y * expected.x).abs() < 1e-3, "line swung to new angle");

    let on_other_side = Point { x: mid.x - dir.x * 160., y: mid.y - dir.y * 160. };
    let on_pos_side = Point { x: mid.x + dir.x * 160., y: mid.y + dir.y * 160. };
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGridSnap }).unwrap();
    s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
    for step in 0..4 { s.frame(10_000_000 + step * 16_000_000, 10_000_000 + step * 16_000_000).unwrap(); }
    let pen_at = |s: &UiSession<Recorder>, seq, phase, pt: Point, t| {
        let mut e = event(s, seq, phase, 0.7);
        e.timestamp_ns = t;
        e.surface_position = on_surface(s, pt);
        e
    };
    for (idx, start) in [on_other_side, on_pos_side].into_iter().enumerate() {
        s.engine.backend_mut().recorded_dabs.clear();
        let t0 = 600_000_000u64 + idx as u64 * 400_000_000;
        let end = Point { x: start.x + dir.x * 80. - dir.y * 35., y: start.y + dir.y * 80. + dir.x * 35. };
        s.pen(pen_at(&s, 40 + idx as u64 * 3, PenPhase::Down, start, t0));
        s.pen(pen_at(&s, 41 + idx as u64 * 3, PenPhase::Move, end, t0 + 20_000_000));
        s.pen(pen_at(&s, 42 + idx as u64 * 3, PenPhase::Up, end, t0 + 40_000_000));
        for step in 0..8 { s.frame(t0 + 50_000_000 + step * 16_000_000, t0 + 50_000_000 + step * 16_000_000).unwrap(); }
        let dabs = &s.engine.backend().recorded_dabs;
        assert!(!dabs.is_empty());
        for dab in dabs {
            let perp = ((dab.center.x - mid.x) * dir.y - (dab.center.y - mid.y) * dir.x).abs();
            assert!(perp < 1.5, "stroke on side {idx} follows added line over grid (perp={perp})");
        }
    }

    pick_ruler(&mut s, RulerKind::Perspective);
    guide_drag(&mut s, &[[on_pos_side.x, on_pos_side.y], [on_pos_side.x, on_pos_side.y]]);
    assert_eq!(s.rulers.selected_line, Some(0), "tapping an added line selects it");
    let del_line = more_items(&s).into_iter().find(|i| i.label == "Delete line").unwrap();
    let undo_del = s.engine.undo_len();
    s.dispatch(del_line.action.unwrap()).unwrap();
    assert_eq!(s.engine.undo_len(), undo_del + 1);
    assert_eq!(selected_perspective(&s).line_count(), 0);

    let mut far_two = layer_core::Perspective::new(
        layer_core::Affine::translation(mid),
        layer_core::PerspectivePoints::Two { left: Some(-2400.), right: Some(2400.) },
    );
    for k in 0..layer_core::MAX_PERSPECTIVE_LINES {
        far_two = far_two.add_line(usize::from(k >= 6), Point { x: mid.x, y: mid.y + 40. + 15. * k as f32 }).unwrap();
    }
    s.put_ruler(layer_core::Ruler::new(id, layer_core::RulerGeometry::Perspective(far_two))).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveEdge { slot: Some(0) } }).unwrap();
    assert!(!more_items(&s).iter().find(|i| i.label == "Add line").unwrap().enabled, "Add line dims at 12 lines");
    assert!(s.dispatch(UiAction::Ruler { action: RulerAction::StartAddLine { slot: 0 } }).is_err());

    s.dispatch(UiAction::Ruler { action: RulerAction::DeletePerspectivePoint { slot: 0 } }).unwrap();
    assert_eq!(selected_perspective(&s).line_count(), 6, "deleting Left removes its 6 lines and keeps Right's 6");
    assert!(selected_perspective(&s).lines.iter().flatten().all(|l| l.slot == 1));
}

#[test]
fn perspective_distort_corners_catch_neighbour_lines_crossings_and_grid() {
    let mut s = page_session();
    let page = s.page_size();
    let mid = page_middle(&s);
    let mut base = layer_core::Perspective::preset(layer_core::PerspectivePreset::TwoPoint, page, None)
        .with_grid_face(Some(layer_core::PerspectiveFace::Floor), page)
        .with_grid_size_px(64., page.x);
    let ruler_id = layer_core::authored::PortableId::random();
    s.put_ruler(layer_core::Ruler::new(ruler_id, layer_core::RulerGeometry::Perspective(base))).unwrap();
    s.select_ruler(layer_core::Ruler::new(ruler_id, layer_core::RulerGeometry::Perspective(base)));
    s.state.camera.zoom_to(2.).unwrap();
    let unit = s.ruler_unit();
    assert!((unit - 0.5).abs() < 0.05, "zoomed in so logical px != document px (unit={unit})");

    let poster = [
        Point { x: mid.x - 160., y: mid.y + 80. },
        Point { x: mid.x + 60., y: mid.y + 80. },
        Point { x: mid.x + 60., y: mid.y + 220. },
        Point { x: mid.x - 160., y: mid.y + 220. },
    ];
    let start_distort = |s: &mut UiSession<Recorder>| {
        let was_snap = s.operation.snapping;
        s.operation.snapping = false;
        invoke(s, CommandId::ScaleRotate);
        invoke(s, CommandId::TransformDistort);
        for (i, to) in poster.into_iter().enumerate() {
            let from = s.operation.quad()[i];
            s.transform_pen(event(s, 1, PenPhase::Down, 1.), from).unwrap();
            s.transform_pen(event(s, 2, PenPhase::Move, 1.), to).unwrap();
            s.transform_pen(event(s, 3, PenPhase::Up, 1.), to).unwrap();
        }
        s.operation.snapping = was_snap;
    };
    let same_others = |q: [Point; 4]| {
        q[0].distance(poster[0]) < 1e-2 && q[2].distance(poster[2]) < 1e-2 && q[3].distance(poster[3]) < 1e-2
    };

    start_distort(&mut s);
    let [n0, c1, n2, _] = poster;
    let dir_r = layer_core::Perspective::target_direction(base.targets()[1], n0).unwrap();
    let perp_r = Point { x: -dir_r.y, y: dir_r.x };
    let on_n0_line = Point { x: n0.x + dir_r.x * 140., y: n0.y + dir_r.y * 140. };
    let crossing = Point { x: n2.x, y: n0.y + dir_r.y * ((n2.x - n0.x) / dir_r.x) };

    let off_4px = Point { x: crossing.x + 3. * unit, y: crossing.y - 3. * unit };
    s.transform_pen(event(&s, 1, PenPhase::Down, 1.), c1).unwrap();
    s.transform_pen(event(&s, 2, PenPhase::Move, 1.), off_4px).unwrap();
    assert!(s.operation.quad()[1].distance(off_4px) < 1e-2, "TransformSnapping off leaves Distort corner unsnapped");
    s.transform_pen(event(&s, 3, PenPhase::Up, 1.), c1).unwrap();

    invoke(&mut s, CommandId::TransformSnapping);
    assert!(s.operation.snapping);
    let near_line = Point { x: on_n0_line.x + perp_r.x * 4. * unit, y: on_n0_line.y + perp_r.y * 4. * unit };
    let hold_line = Point { x: on_n0_line.x + perp_r.x * 8. * unit, y: on_n0_line.y + perp_r.y * 8. * unit };
    let free_line = Point { x: on_n0_line.x + perp_r.x * 12. * unit, y: on_n0_line.y + perp_r.y * 12. * unit };
    s.transform_pen(event(&s, 10, PenPhase::Down, 1.), c1).unwrap();
    s.transform_pen(event(&s, 11, PenPhase::Move, 1.), near_line).unwrap();
    let snapped_line = s.operation.quad()[1];
    assert!(snapped_line.distance(on_n0_line) < 0.5, "within 6 logical px catches neighbour line: {snapped_line:?} vs {on_n0_line:?}");
    assert!(same_others(s.operation.quad()), "corners stay independent");

    s.transform_pen(event(&s, 12, PenPhase::Move, 1.), hold_line).unwrap();
    assert!(s.operation.quad()[1].distance(on_n0_line) < 0.5, "8 logical px stays held inside 10 px hysteresis");
    s.transform_pen(event(&s, 13, PenPhase::Move, 1.), free_line).unwrap();
    assert!(s.operation.quad()[1].distance(free_line) < 0.5, "12 logical px releases snap");

    s.transform_pen(event(&s, 14, PenPhase::Move, 1.), near_line).unwrap();
    let near_cross = Point { x: crossing.x + 3. * unit, y: crossing.y + 3. * unit };
    s.transform_pen(event(&s, 15, PenPhase::Move, 1.), near_cross).unwrap();
    assert!(s.operation.quad()[1].distance(crossing) < 0.5, "sliding onto crossing upgrades and snaps to crossing");
    let hold_cross = Point { x: crossing.x + 8. * unit, y: crossing.y };
    s.transform_pen(event(&s, 16, PenPhase::Move, 1.), hold_cross).unwrap();
    assert!(s.operation.quad()[1].distance(crossing) < 0.5, "8 logical px holds crossing");
    let free_cross = Point { x: crossing.x + 12. * unit, y: crossing.y };
    s.transform_pen(event(&s, 17, PenPhase::Move, 1.), free_cross).unwrap();
    assert!(s.operation.quad()[1].distance(free_cross) < 0.5, "12 logical px releases crossing");
    s.transform_pen(event(&s, 18, PenPhase::Up, 1.), crossing).unwrap();
    assert!(s.operation.quad()[1].distance(crossing) < 0.5);
    assert!(same_others(s.operation.quad()));
    invoke(&mut s, CommandId::CancelTransform);

    base = base.move_grid_corner(Point { x: mid.x + 120., y: mid.y + 135. }, page.x, unit);
    s.put_ruler(layer_core::Ruler::new(ruler_id, layer_core::RulerGeometry::Perspective(base))).unwrap();
    let grid_pt = base.grid_corner().unwrap();
    let near_grid = Point { x: grid_pt.x + 3. * unit, y: grid_pt.y - 3. * unit };
    start_distort(&mut s);
    s.transform_pen(event(&s, 20, PenPhase::Down, 1.), c1).unwrap();
    s.transform_pen(event(&s, 21, PenPhase::Move, 1.), near_grid).unwrap();
    assert!(s.operation.quad()[1].distance(near_grid) < 0.5, "grid crossing ignored when Snap to grid is off");
    s.transform_pen(event(&s, 22, PenPhase::Up, 1.), c1).unwrap();
    invoke(&mut s, CommandId::CancelTransform);

    base.grid.as_mut().unwrap().snap = true;
    let (with_extra, _) = base.add_extra_point(Point { x: mid.x + 100., y: mid.y - 180. }).unwrap();
    s.put_ruler(layer_core::Ruler::new(ruler_id, layer_core::RulerGeometry::Perspective(with_extra))).unwrap();
    start_distort(&mut s);
    s.transform_pen(event(&s, 30, PenPhase::Down, 1.), c1).unwrap();
    s.transform_pen(event(&s, 31, PenPhase::Move, 1.), near_grid).unwrap();
    assert!(s.operation.quad()[1].distance(grid_pt) < 0.5, "Snap to grid catches visible grid crossing: {:?} vs {:?}", s.operation.quad()[1], grid_pt);

    let dir4 = layer_core::Perspective::target_direction(with_extra.target(3).unwrap(), n0).unwrap();
    let perp4 = Point { x: -dir4.y, y: dir4.x };
    let on_p4 = Point { x: n0.x + dir4.x * 130., y: n0.y + dir4.y * 130. };
    let near_p4 = Point { x: on_p4.x + perp4.x * 3. * unit, y: on_p4.y + perp4.y * 3. * unit };
    s.transform_pen(event(&s, 32, PenPhase::Move, 1.), Point { x: mid.x + 250., y: mid.y + 30. }).unwrap();
    s.transform_pen(event(&s, 33, PenPhase::Move, 1.), near_p4).unwrap();
    assert!(s.operation.quad()[1].distance(on_p4) < 0.5, "Distort catches lines toward extra Point 4");
    s.transform_pen(event(&s, 34, PenPhase::Up, 1.), near_p4).unwrap();
    invoke(&mut s, CommandId::CancelTransform);

    let mut near_cross_grid = with_extra.move_grid_corner(Point { x: crossing.x + 2. * unit, y: crossing.y }, page.x, unit);
    near_cross_grid.grid.as_mut().unwrap().snap = true;
    s.put_ruler(layer_core::Ruler::new(ruler_id, layer_core::RulerGeometry::Perspective(near_cross_grid))).unwrap();
    start_distort(&mut s);
    let probe_both = Point { x: crossing.x + 3. * unit, y: crossing.y };
    s.transform_pen(event(&s, 35, PenPhase::Down, 1.), c1).unwrap();
    s.transform_pen(event(&s, 36, PenPhase::Move, 1.), probe_both).unwrap();
    assert!(s.operation.quad()[1].distance(crossing) < 0.5, "neighbour crossing wins before a closer grid crossing");
    s.transform_pen(event(&s, 37, PenPhase::Up, 1.), probe_both).unwrap();
    invoke(&mut s, CommandId::CancelTransform);

    let mut paused = layer_core::Ruler::new(ruler_id, layer_core::RulerGeometry::Perspective(with_extra));
    paused.paused = true;
    s.put_ruler(paused).unwrap();
    start_distort(&mut s);
    s.transform_pen(event(&s, 40, PenPhase::Down, 1.), c1).unwrap();
    s.transform_pen(event(&s, 41, PenPhase::Move, 1.), near_cross).unwrap();
    assert!(s.operation.quad()[1].distance(near_cross) < 0.5, "paused perspective guide does not snap Distort corners");
    s.transform_pen(event(&s, 42, PenPhase::Up, 1.), near_cross).unwrap();
    invoke(&mut s, CommandId::CancelTransform);
}

#[test]
fn perspective_prompt_and_match_picture_show_cross_cursor_for_mouse_and_pen() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    let cursor_for = |s: &mut UiSession<Recorder>, tool: layer_engine::ToolKind, flags: layer_engine::SampleFlags| {
        let mut e = event(s, 1, PenPhase::Hover, 0.);
        e.tool = tool;
        e.flags = flags;
        s.cursor_input(Some(e));
        s.canvas_cursor().unwrap()
    };
    let pointers = [
        (layer_engine::ToolKind::Mouse, layer_engine::SampleFlags::PRIMARY),
        (layer_engine::ToolKind::Pen, layer_engine::SampleFlags::INDIRECT_POINTER),
    ];
    for (tool, flags) in pointers {
        let normal = cursor_for(&mut s, tool, flags);
        assert_eq!(normal.mode, CursorShape::Tool);
        assert!(normal.segments.iter().any(|seg| seg.marker >= 7.));
    }
    let touch_cross = cursor_for(&mut s, layer_engine::ToolKind::Finger, layer_engine::SampleFlags::PRIMARY);
    assert_eq!(touch_cross.mode, CursorShape::Cross);

    for action in [
        RulerAction::StartMatchPicture,
        RulerAction::StartMarkSquare,
        RulerAction::StartAddPoint,
        RulerAction::StartAddLine { slot: 0 },
    ] {
        s.dispatch(UiAction::Ruler { action }).unwrap();
        for (tool, flags) in pointers {
            let placing = cursor_for(&mut s, tool, flags);
            assert_eq!(placing.mode, CursorShape::Cross, "{action:?} {tool:?}");
            assert_eq!(placing.segments, touch_cross.segments, "{action:?} {tool:?} draws the touch cross");
        }
        key(&mut s, "escape", true, false, false);
    }

    for (tool, flags) in pointers {
        assert_eq!(cursor_for(&mut s, tool, flags).mode, CursorShape::Tool);
    }
}

#[test]
fn perspective_picked_point_and_line_get_their_own_more_menu_section() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    let mid = page_middle(&s);
    let id = s.selected_ruler().unwrap().id;
    let two = layer_core::Perspective::new(
        layer_core::Affine::translation(mid),
        layer_core::PerspectivePoints::Two { left: Some(-200.), right: Some(200.) },
    ).add_line(0, Point { x: mid.x, y: mid.y + 120. }).unwrap();
    s.put_ruler(layer_core::Ruler::new(id, layer_core::RulerGeometry::Perspective(two))).unwrap();
    s.refresh_tools();
    let sections = |s: &UiSession<Recorder>| -> Vec<Vec<String>> {
        let bar = s.state.canvas_bar.clone().unwrap();
        s.canvas_bar_menu(bar.context, bar.items.len()).unwrap().sections
            .into_iter().map(|sec| sec.into_iter().map(|i| i.label).collect()).collect()
    };

    let base = sections(&s);
    let new_idx = base.iter().position(|sec| sec.iter().any(|l| l == "New perspective guide")).unwrap();
    assert!(base[new_idx].iter().all(|l| !["Delete point", "Lock point", "Add line", "Delete line"].contains(&l.as_str())));

    let layer_core::PerspectiveTarget::Point(left_pt) = two.targets()[0] else { panic!() };
    guide_drag(&mut s, &[[left_pt.x, left_pt.y], [left_pt.x, left_pt.y]]);
    let with_pt = sections(&s);
    let pt_new = with_pt.iter().position(|sec| sec.iter().any(|l| l == "New perspective guide")).unwrap();
    assert!(with_pt[pt_new].iter().all(|l| l != "Delete point" && l != "Lock point" && l != "Add line"));
    assert_eq!(with_pt[pt_new + 1], ["Delete point", "Lock point", "Add line"]);

    guide_drag(&mut s, &[[mid.x, mid.y + 120.], [mid.x, mid.y + 120.]]);
    let with_line = sections(&s);
    let line_new = with_line.iter().position(|sec| sec.iter().any(|l| l == "New perspective guide")).unwrap();
    assert!(with_line[line_new].iter().all(|l| l != "Delete line"));
    assert_eq!(with_line[line_new + 1], ["Delete line"]);
}

#[test]
fn ellipse_ruler_creation_square_perspective_face_handles_compact_grips_and_line_exclusion() {
    let mut s = page_session();
    let mid = page_middle(&s);
    pick_ruler(&mut s, RulerKind::Ellipse);
    let check_square_pos = |s: &UiSession<Recorder>, after_angle: bool| {
        let rows = s.state.tool_settings_panel().rows;
        let sq = rows.iter().position(|r| matches!(r, crate::ToolPanelRow::Option(ToolOption::Checklist { id: "ellipse-circle", .. }, _))).expect("1:1 in tool panel");
        let look = rows.iter().position(|r| matches!(r, crate::ToolPanelRow::Heading { id, .. } if *id == rulers::GUIDE_COLOR)).expect("appearance heading");
        assert!(sq < look, "1:1 sits before Appearance, not at the bottom: sq={sq} look={look}");
        if after_angle {
            let angle = rows.iter().position(|r| matches!(r, crate::ToolPanelRow::Number(n) if n.setting.id == "ruler_angle")).expect("angle slider");
            assert_eq!(sq, angle + 1, "1:1 sits right after Angle");
        }
    };
    check_square_pos(&s, false);
    guide_drag(&mut s, &[[200., 220.], [440., 340.]]);
    check_square_pos(&s, true);
    let guide_bar = s.state.canvas_bar.as_ref().expect("guide bar");
    let bar_cmds: Vec<_> = guide_bar.items.iter().filter_map(|i| match &i.option { ToolOption::Action { state, .. } => Some(state.id), _ => None }).collect();
    assert_eq!(bar_cmds, [CommandId::SnapRulers, CommandId::DeleteRuler]);
    let bar_circle = guide_bar.items.iter().find(|i| matches!(&i.option, ToolOption::Choice { id: "ellipse-circle", segmented: true, .. })).expect("1:1 toggle on guide bar");
    assert_eq!(bar_circle.label.as_ref(), "1:1");
    assert!(bar_circle.icon.is_none(), "the 1:1 button shows only its ratio");
    let (center, axis_a, axis_b) = s.selected_ruler().unwrap().geometry.ellipse().unwrap();
    assert!((center.x - 320.).abs() < 0.5 && (center.y - 280.).abs() < 0.5);
    assert!((axis_a.x.hypot(axis_a.y) - 120.).abs() < 0.5 && (axis_b.x.hypot(axis_b.y) - 60.).abs() < 0.5);

    guide_drag(&mut s, &[[320. + 4., 280. - 3.], [360. + 4., 295. - 3.]]);
    let (moved_c, _, _) = s.selected_ruler().unwrap().geometry.ellipse().unwrap();
    assert!((moved_c.x - 360.).abs() < 1. && (moved_c.y - 295.).abs() < 1., "center drag preserves finger offset: {moved_c:?}");

    guide_drag(&mut s, &[[360. + 120. + 3., 295.], [360. + 160. + 3., 295. + 40.]]);
    let (c2, a2, b2) = s.selected_ruler().unwrap().geometry.ellipse().unwrap();
    assert!((c2.x - 360.).abs() < 0.5 && (c2.y - 295.).abs() < 0.5);
    let len_a2 = a2.x.hypot(a2.y);
    let len_b2 = b2.x.hypot(b2.y);
    assert!(len_a2 > 155. && (len_b2 - 60.).abs() < 1. && (a2.x * b2.x + a2.y * b2.y).abs() < 1e-2 * len_a2 * len_b2);
    assert!(a2.y.atan2(a2.x).abs() > 0.15, "axis end turns the oval");

    let toggle_circle = |s: &mut UiSession<Recorder>| s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseCircle }).unwrap();
    let circle_on = |s: &UiSession<Recorder>| {
        s.state.canvas_bar.as_ref().and_then(|b| b.items.iter().find_map(|i| match &i.option {
            ToolOption::Choice { id: "ellipse-circle", items, .. } => items.first().map(|c| c.selected),
            _ => None,
        })) == Some(true)
    };
    toggle_circle(&mut s);
    assert!(circle_on(&s));
    let handle_end = Point { x: c2.x + a2.x, y: c2.y + a2.y };
    let ratio_before = len_b2 / len_a2;
    guide_drag(&mut s, &[[handle_end.x, handle_end.y], [c2.x + a2.x * 1.5, c2.y + a2.y * 1.5]]);
    let (_, a3, b3) = s.selected_ruler().unwrap().geometry.ellipse().unwrap();
    assert!((a3.x.hypot(a3.y) / len_a2 - 1.5).abs() < 0.05);
    assert!((b3.x.hypot(b3.y) / a3.x.hypot(a3.y) - ratio_before).abs() < 0.02, "1:1 scales both axes together");

    let first_id = s.selected_ruler().unwrap().id;
    guide_drag(&mut s, &[[50., 50.], [210., 120.]]);
    let (_, sq_a, sq_b) = s.selected_ruler().unwrap().geometry.ellipse().unwrap();
    assert!((sq_a.x.hypot(sq_a.y) - sq_b.x.hypot(sq_b.y)).abs() < 0.5, "1:1 creation locks circle");
    toggle_circle(&mut s);
    assert!(!circle_on(&s));
    invoke(&mut s, CommandId::DeleteRuler);
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: first_id } }).unwrap();
    invoke(&mut s, CommandId::DeleteRuler);

    let small_id = layer_core::authored::PortableId::random();
    let small = layer_core::Ruler::new(small_id, layer_core::RulerGeometry::Ellipse {
        center: mid,
        axis_a: Point { x: 16., y: 0. },
        axis_b: Point { x: 0., y: 10. },
        rings: false,
        wall_center: None,
    });
    s.put_ruler(small).unwrap();
    s.select_ruler(small);
    let unit = s.ruler_unit();
    let remote_x = mid.x + 48. * unit;
    guide_drag(&mut s, &[[remote_x + 4. * unit, mid.y], [remote_x + 24. * unit, mid.y]]);
    let (_, sa, sb) = s.selected_ruler().unwrap().geometry.ellipse().unwrap();
    assert!((sa.x.hypot(sa.y) - (16. + 20. * unit)).abs() < 1., "remote grip along axis stretches keeping offset: {sa:?}");
    assert!((sb.x.hypot(sb.y) - 10.).abs() < 0.5);
    let new_remote = mid.x + sa.x.hypot(sa.y).max(48. * unit);
    guide_drag(&mut s, &[[new_remote, mid.y], [mid.x, mid.y + (new_remote - mid.x)]]);
    let (_, sa_turn, _) = s.selected_ruler().unwrap().geometry.ellipse().unwrap();
    assert!(sa_turn.y.atan2(sa_turn.x).abs() > 1.2, "remote grip sideways turns: {sa_turn:?}");
    invoke(&mut s, CommandId::DeleteRuler);

    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    let persp_id = s.selected_ruler().unwrap().id;
    pick_ruler(&mut s, RulerKind::Ellipse);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveFace { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    toggle_circle(&mut s);
    guide_drag(&mut s, &[[mid.x - 60., mid.y + 80.], [mid.x + 60., mid.y + 180.]]);
    let face_ellipse = s.selected_ruler().unwrap();
    let (_, fa, fb) = face_ellipse.geometry.ellipse().unwrap();
    assert!(fa.x.hypot(fa.y) > 10. && fb.x.hypot(fb.y) > 5.);
    assert!((fa.x.hypot(fa.y) - fb.x.hypot(fb.y)).abs() > 5., "perspective floor wheel foreshortens into an oval: {fa:?} {fb:?}");
    toggle_circle(&mut s);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveFace { face: None } }).unwrap();

    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: persp_id } }).unwrap();
    invoke(&mut s, CommandId::DeleteRuler);
    let remaining: Vec<_> = s.engine.document().rulers().collect();
    assert_eq!(remaining, vec![face_ellipse], "deleting perspective guide leaves ellipse ruler unchanged");

    pick_figure(&mut s, FigureShape::Line, FigurePaint::Outline);
    assert!(!s.tool_uses_ruler(RulerKind::Ellipse), "Line ignores Ellipse ruler");
    pick_figure(&mut s, FigureShape::Path, FigurePaint::Outline);
    assert!(!s.tool_uses_ruler(RulerKind::Ellipse), "Path ignores Ellipse ruler");

    let large_ellipse = layer_core::RulerGeometry::Ellipse { center: mid, axis_a: Point { x: 240., y: 0. }, axis_b: Point { x: 0., y: 160. }, rings: false, wall_center: None };
    let segs = crate::session::rulers::guide_lines(large_ellipse, layer_core::Rect { min: Point::default(), max: s.page_size() }, 1., true);
    let curve = layer_core::GuideCurve::Ellipse { center: mid, axis_a: Point { x: 240., y: 0. }, axis_b: Point { x: 0., y: 160. } };
    for [a, b] in &segs {
        let m = Point { x: 0.5 * (a.x + b.x), y: 0.5 * (a.y + b.y) };
        assert!(curve.at(curve.follow(None, m)).distance(m) <= 0.26);
    }
    let tiny_ellipse = layer_core::RulerGeometry::Ellipse { center: mid, axis_a: Point { x: 4., y: 0. }, axis_b: Point { x: 0., y: 3. }, rings: false, wall_center: None };
    assert!(crate::session::rulers::guide_lines(tiny_ellipse, layer_core::Rect { min: Point::default(), max: s.page_size() }, 1., true).len() < 24);
}

#[test]
fn ellipse_ruler_guides_painting_vector_lines_and_vector_eraser_and_disables_shape_snap() {
    let mut s = page_session();
    let mid = page_middle(&s);
    let oval = layer_core::GuideCurve::Ellipse {
        center: mid,
        axis_a: Point { x: 140., y: 0. },
        axis_b: Point { x: 0., y: 90. },
    };
    let guide = layer_core::Ruler::new(
        layer_core::authored::PortableId::random(),
        layer_core::RulerGeometry::Ellipse { center: mid, axis_a: Point { x: 140., y: 0. }, axis_b: Point { x: 0., y: 90. }, rings: false, wall_center: None },
    );
    s.put_ruler(guide).unwrap();
    invoke(&mut s, CommandId::Pen);

    let dist = |p: Point| oval.at(oval.follow(None, p)).distance(p);
    let mut seq = 1u64;
    let send = |s: &mut UiSession<Recorder>, seq: &mut u64, phase: PenPhase, p: Point, t: u64| {
        let mut ev = event(s, *seq, phase, 0.8);
        ev.device_id = 1;
        ev.surface_position = on_surface(s, p);
        ev.timestamp_ns = t;
        ev.flags = layer_engine::SampleFlags::PRIMARY;
        s.pen(ev);
        s.frame(t, t).unwrap();
        *seq += 1;
    };
    let stroke = |s: &mut UiSession<Recorder>, seq: &mut u64, pts: &[Point]| {
        for (i, &p) in pts.iter().enumerate() {
            let phase = if i == 0 { PenPhase::Down } else if i + 1 == pts.len() { PenPhase::Up } else { PenPhase::Move };
            let t = *seq * 10_000_000;
            send(s, seq, phase, p, t);
        }
        let end_t = *seq * 10_000_000 + 80_000_000;
        s.frame(end_t, end_t).unwrap();
    };

    s.engine.backend_mut().recorded_dabs.clear();
    let guided_pts: Vec<_> = (0..=12).map(|i| {
        let a = f64::from(i) * (2.5 / 12.);
        let on = oval.at(a);
        if i == 0 { Point { x: on.x + 4., y: on.y } } else { Point { x: on.x + 25., y: on.y - 18. } }
    }).collect();
    stroke(&mut s, &mut seq, &guided_pts);
    assert!(s.engine.backend().recorded_dabs.len() > 10);
    for dab in &s.engine.backend().recorded_dabs {
        assert!(dist(dab.center) <= 0.25, "painted stroke left oval: {:?}", dab.center);
    }

    s.engine.backend_mut().recorded_dabs.clear();
    let free_pts = [Point { x: mid.x - 10., y: mid.y }, Point { x: mid.x + 20., y: mid.y + 10. }, Point { x: mid.x + 40., y: mid.y + 15. }];
    stroke(&mut s, &mut seq, &free_pts);
    assert!(!s.engine.backend().recorded_dabs.is_empty());
    assert!(dist(s.engine.backend().recorded_dabs[0].center) > 40., "stroke outside reach draws freely");

    layer(&mut s, LayerAction::NewVector);
    let vlayer = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::Pen);
    let vpts: Vec<_> = (0..=10).map(|i| oval.at(f64::from(i) * (2.0 / 10.))).collect();
    for (i, &p) in vpts.iter().enumerate() {
        let phase = if i == 0 { PenPhase::Down } else { PenPhase::Move };
        let t = seq * 10_000_000;
        send(&mut s, &mut seq, phase, p, t);
    }
    let hold_t = seq * 10_000_000 + 800_000_000;
    s.frame(hold_t, hold_t).unwrap();
    send(&mut s, &mut seq, PenPhase::Up, *vpts.last().unwrap(), hold_t + 10_000_000);
    let paths: Vec<_> = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().map(|(_, p)| p.clone()).collect();
    assert_eq!(paths.len(), 1);
    assert!(paths[0].shape.is_none(), "hold-for-shape stays off on Ellipse ruler");
    for seg in paths[0].geometry.segments() {
        let p = seg.point(0.5);
        assert!(dist(Point { x: p[0] as f32, y: p[1] as f32 }) <= 1.0, "vector line follows oval");
    }

    invoke(&mut s, CommandId::Eraser);
    let erase_pts = [oval.at(0.2), oval.at(1.0), oval.at(1.8)];
    stroke(&mut s, &mut seq, &erase_pts);
    let remaining: Vec<_> = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().map(|(_, p)| p.clone()).collect();
    assert!(remaining.is_empty() || remaining[0].geometry != paths[0].geometry, "vector eraser follows oval and cuts the arc");
}

#[test]
fn perspective_fisheye_menu_bend_slider_circle_handles_remember_undo_and_disabled_modes() {
    let mut s = page_session();
    let page = s.page_size();
    let mid = page_middle(&s);
    pick_ruler(&mut s, RulerKind::Perspective);
    assert!(s.state.tool_settings.iter().all(|c| c.id != "ruler_bend"));

    let points_menu = |s: &UiSession<Recorder>| {
        let bar = s.state.canvas_bar.clone().unwrap();
        s.canvas_bar_choice_menu(bar.context, CanvasBarMenu::Perspective.id()).unwrap()
    };
    let choose_points = |s: &mut UiSession<Recorder>, label: &str| {
        let item = points_menu(s).sections.concat().into_iter().find(|i| i.label == label).unwrap();
        s.dispatch(item.action.unwrap()).unwrap();
        s.frame(9, 9).unwrap();
    };

    for preset_name in ["1 point", "2 points", "3 points", "Isometric"] {
        choose_points(&mut s, preset_name);
        let menu = points_menu(&s);
        let item = menu.sections[1].iter().find(|i| i.label == "Fisheye").expect("Fisheye in points menu");
        assert_eq!(item.selected, Some(false), "{preset_name}");
        assert!(item.enabled);
    }

    choose_points(&mut s, "2 points");
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleFisheye }).unwrap();
    let g = selected_perspective(&s);
    let fe = g.active_fisheye().unwrap();
    assert!((fe.bend - 1.).abs() < 1e-5);
    assert!(g.place.map(fe.center).distance(mid) < 1e-2);
    assert!((fe.radius - 0.45 * page.x.min(page.y)).abs() < 1e-2);

    let menu = points_menu(&s);
    assert_eq!(menu.sections[1].iter().find(|i| i.label == "Fisheye").unwrap().selected, Some(true));
    assert!(!menu.sections[1].iter().find(|i| i.label == "Match picture").unwrap().enabled);
    assert!(s.dispatch(UiAction::Ruler { action: RulerAction::StartMatchPicture }).is_err());

    let ids: Vec<_> = s.state.tool_settings.iter().map(|c| c.id).collect();
    let bend_pos = ids.iter().position(|&id| id == "ruler_bend").unwrap();
    let turn_pos = ids.iter().position(|&id| id == "ruler_turn").unwrap();
    assert_eq!(bend_pos, turn_pos + 1);
    let bend_ctrl = &s.state.tool_settings[bend_pos];
    assert_eq!((bend_ctrl.numeric.min, bend_ctrl.numeric.max, bend_ctrl.value), (0., 1., 1.));
    let angle_group = CanvasBarEditorGroup::GuideAngle;
    let group_ids: Vec<_> = s.state.tool_settings.iter().filter(|c| angle_group.setting_ids().contains(&c.id)).map(|c| c.id).collect();
    assert_eq!(group_ids, vec!["ruler_angle", "ruler_lens", "ruler_turn", "ruler_bend"]);
    assert!(angle_group.title(s.state.tool_settings.iter().filter(|c| angle_group.setting_ids().contains(&c.id)).map(|c| c.label.as_ref()), s.localization()).contains("Bend"));

    s.dispatch(UiAction::SetToolSetting { id: "ruler_bend".into(), value: 0.6 }).unwrap();
    assert!((selected_perspective(&s).active_fisheye().unwrap().bend - 0.6).abs() < 1e-5);

    let vp_before = selected_perspective(&s).targets()[0];
    guide_drag(&mut s, &[[mid.x, mid.y], [mid.x + 55., mid.y - 30.]]);
    let moved = selected_perspective(&s);
    assert!(moved.place.map(moved.active_fisheye().unwrap().center).distance(Point { x: mid.x + 55., y: mid.y - 30. }) < 2.0);
    assert_eq!(moved.targets()[0], vp_before);

    let c_now = moved.place.map(moved.active_fisheye().unwrap().center);
    let r_now = moved.active_fisheye().unwrap().radius;
    guide_drag(&mut s, &[[c_now.x + r_now, c_now.y], [c_now.x + r_now - 45., c_now.y]]);
    let sized = selected_perspective(&s);
    assert!((sized.active_fisheye().unwrap().radius - (r_now - 45.)).abs() < 2.0);

    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleFisheye }).unwrap();
    assert!(!selected_perspective(&s).fisheye_active());
    assert!(s.state.tool_settings.iter().all(|c| c.id != "ruler_bend"));
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleFisheye }).unwrap();
    assert_eq!(selected_perspective(&s).active_fisheye(), sized.active_fisheye());
    invoke(&mut s, CommandId::Undo);
    assert!(!selected_perspective(&s).fisheye_active());
    invoke(&mut s, CommandId::Redo);
    assert!(selected_perspective(&s).fisheye_active());

    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    let mark_btn = s.state.tool_extra.iter().find_map(|o| match o {
        ToolOption::Button { id: "perspective-grid-square", item, .. } => Some(item.enabled),
        _ => None,
    }).unwrap();
    assert!(!mark_btn, "Fit grid to a square dimmed while Fisheye is on");
    assert!(s.dispatch(UiAction::Ruler { action: RulerAction::StartMarkSquare }).is_err());

    let mut overlay = Vec::new();
    s.append_ruler_overlay(&mut overlay);
    assert!(overlay.len() > 30, "fisheye circle, bent horizon and bent grid drawn as segments");

    let fisheye_guide = selected_perspective(&s);
    let unit = s.ruler_unit();
    let poster = [
        Point { x: mid.x - 160., y: mid.y + 80. },
        Point { x: mid.x + 60., y: mid.y + 80. },
        Point { x: mid.x + 60., y: mid.y + 220. },
        Point { x: mid.x - 160., y: mid.y + 220. },
    ];
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::TransformDistort);
    s.operation.snapping = false;
    for (i, to) in poster.into_iter().enumerate() {
        let from = s.operation.quad()[i];
        s.transform_pen(event(&s, 1, PenPhase::Down, 1.), from).unwrap();
        s.transform_pen(event(&s, 2, PenPhase::Move, 1.), to).unwrap();
        s.transform_pen(event(&s, 3, PenPhase::Up, 1.), to).unwrap();
    }
    invoke(&mut s, CommandId::TransformSnapping);
    let dir_r = layer_core::Perspective::target_direction(fisheye_guide.targets()[1], poster[0]).unwrap();
    let perp_r = Point { x: -dir_r.y, y: dir_r.x };
    let on_line = Point { x: poster[0].x + dir_r.x * 140., y: poster[0].y + dir_r.y * 140. };
    let near_line = Point { x: on_line.x + perp_r.x * 4. * unit, y: on_line.y + perp_r.y * 4. * unit };
    s.transform_pen(event(&s, 10, PenPhase::Down, 1.), poster[1]).unwrap();
    s.transform_pen(event(&s, 11, PenPhase::Move, 1.), near_line).unwrap();
    assert!(s.operation.quad()[1].distance(near_line) < 1e-2, "Distort ignores perspective guide while Fisheye is on");
    s.transform_pen(event(&s, 12, PenPhase::Up, 1.), near_line).unwrap();
    invoke(&mut s, CommandId::CancelTransform);

    pick_ruler(&mut s, RulerKind::Ellipse);
    assert!(s.shape_perspective().is_none(), "Ellipse ruler lies flat under Fisheye");
    guide_drag(&mut s, &[[mid.x - 40., mid.y - 20.], [mid.x + 60., mid.y + 40.]]);
    let ellipse = s.selected_ruler().unwrap().geometry.ellipse().unwrap();
    assert!((ellipse.1.y).abs() < 1e-3 && (ellipse.2.x).abs() < 1e-3, "Ellipse ruler stays axis-aligned flat");

    pick_figure(&mut s, FigureShape::Line, FigurePaint::Outline);
    assert!(s.choose_tool_ruler(mid, true).is_none());
    pick_figure(&mut s, FigureShape::Path, FigurePaint::Outline);
    assert!(s.choose_tool_ruler(mid, true).is_none());
}

#[test]
fn perspective_fisheye_strokes_rim_stop_rechoose_and_bent_shapes_and_selections() {
    let mut s = page_session();
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleFisheye }).unwrap();
    let g = selected_perspective(&s);
    let fe = g.active_fisheye().unwrap();
    let center = g.place.map(fe.center);

    let mut seq = 1u64;
    let send = |s: &mut UiSession<Recorder>, seq: &mut u64, phase: PenPhase, p: Point, t: u64| {
        let mut ev = event(s, *seq, phase, 0.8);
        ev.device_id = 1;
        ev.surface_position = on_surface(s, p);
        ev.timestamp_ns = t;
        ev.flags = layer_engine::SampleFlags::PRIMARY;
        s.pen(ev);
        s.frame(t, t).unwrap();
        *seq += 1;
    };

    invoke(&mut s, CommandId::Pen);
    s.engine.backend_mut().recorded_dabs.clear();
    let outside = Point { x: 20., y: 20. };
    send(&mut s, &mut seq, PenPhase::Down, outside, 10_000_000);
    send(&mut s, &mut seq, PenPhase::Move, Point { x: 60., y: 35. }, 20_000_000);
    send(&mut s, &mut seq, PenPhase::Up, Point { x: 90., y: 45. }, 30_000_000);
    s.frame(100_000_000, 100_000_000).unwrap();
    assert!(!s.engine.backend().recorded_dabs.is_empty());
    assert!(s.engine.backend().recorded_dabs[0].center.distance(outside) < 2.0, "stroke outside circle is free");

    s.engine.backend_mut().recorded_dabs.clear();
    let start = Point { x: center.x, y: center.y + fe.radius * 0.45 };
    send(&mut s, &mut seq, PenPhase::Down, start, 200_000_000);
    send(&mut s, &mut seq, PenPhase::Move, Point { x: start.x + 80., y: start.y - 10. }, 210_000_000);
    let curve = s.engine.active_ruler_constraint().unwrap().curve().expect("inside stroke chose bent curve");
    let rim_end = curve.at(curve.limit().unwrap());
    let beyond = Point { x: center.x + (rim_end.x - center.x) * 1.6, y: center.y + (rim_end.y - center.y) * 1.6 };
    send(&mut s, &mut seq, PenPhase::Move, beyond, 220_000_000);
    send(&mut s, &mut seq, PenPhase::Move, curve.at(0.2), 230_000_000);
    send(&mut s, &mut seq, PenPhase::Up, curve.at(0.2), 240_000_000);
    s.frame(320_000_000, 320_000_000).unwrap();
    assert!(s.engine.backend().recorded_dabs.len() > 10);
    for dab in &s.engine.backend().recorded_dabs {
        assert!(curve.at(curve.follow(None, dab.center)).distance(dab.center) <= 0.3, "dab off fisheye curve: {:?}", dab.center);
        assert!(dab.center.distance(center) <= fe.radius + 0.5, "dab stayed within rim");
    }

    layer(&mut s, LayerAction::NewVector);
    let vlayer = s.engine.document().working.occurrence.unwrap();
    for shape in [FigureShape::Rectangle, FigureShape::Ellipse, FigureShape::Polygon, FigureShape::Star] {
        pick_figure(&mut s, shape, FigurePaint::Outline);
        let before = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().count();
        guide_drag(&mut s, &[[center.x - 90., center.y + 40.], [center.x + 90., center.y + 130.]]);
        let paths: Vec<_> = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().map(|(_, p)| p.clone()).collect();
        assert_eq!(paths.len(), before + 1, "{shape:?} committed");
        let item = &paths[0];
        assert!(item.shape.is_none(), "{shape:?} under Fisheye becomes a bent path");
        if shape == FigureShape::Ellipse {
            assert!(item.geometry.subpaths()[0].anchors().all(|a| a.kind != layer_core::authored::vector::AnchorKind::CORNER), "bent face ellipse keeps smooth anchors");
        }
        assert!(item.geometry.segments().any(|seg| {
            let chord_mid = [0.5 * (seg.from[0] + seg.to[0]), 0.5 * (seg.from[1] + seg.to[1])];
            let curve_mid = seg.point(0.5);
            (curve_mid[0] - chord_mid[0]).hypot(curve_mid[1] - chord_mid[1]) > 0.2
        }), "{shape:?} has bent edges");
    }

    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    let before_out = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().count();
    guide_drag(&mut s, &[[10., 10.], [70., 60.]]);
    let out_item = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().next().unwrap().1.clone();
    assert_eq!(s.engine.document().scene().vector_layer(vlayer).unwrap().paths().count(), before_out + 1);
    assert!(out_item.shape.is_some(), "shape starting outside circle stays flat");

    for sel_kind in [SelectionTool::Rectangle, SelectionTool::Ellipse] {
        layer(&mut s, LayerAction::Tool { tool: LayerCanvasTool::Selection { kind: sel_kind } });
        let p0 = Point { x: center.x - 80., y: center.y + 40. };
        let p1 = Point { x: center.x + 80., y: center.y + 120. };
        let mut ev0 = event(&s, seq, PenPhase::Down, 1.0);
        ev0.surface_position = on_surface(&s, p0);
        s.pen(ev0);
        seq += 1;
        let mut ev1 = event(&s, seq, PenPhase::Move, 1.0);
        ev1.surface_position = on_surface(&s, p1);
        s.pen(ev1);
        seq += 1;
        let outline = s.selection_outline();
        assert!(outline.len() > 8, "{sel_kind:?} bent selection outline has curved segments");
        let mut ev2 = event(&s, seq, PenPhase::Up, 1.0);
        ev2.surface_position = on_surface(&s, p1);
        s.pen(ev2);
        seq += 1;
        assert!(s.engine.document().working.selection.is_some(), "{sel_kind:?} selection committed");
    }
}

#[test]
fn ellipse_ruler_one_to_one_is_independent_from_figure_tools() {
    let mut s = sketch_session();
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);

    pick_ruler(&mut s, RulerKind::Ellipse);
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseCircle }).unwrap();
    assert!(!s.command(CommandId::FigureSquare).selected);

    let bar = s.state.settings_bar.as_ref().expect("ruler settings bar");
    let circle_entry = bar.items.iter().find(|i| i.setting_id() == Some("ellipse-circle")).expect("ellipse-circle in settings bar");
    assert_eq!(circle_entry.setting.as_ref().map(|x| x.face), Some(CanvasBarFace::Toggle));
    assert_eq!(circle_entry.label.as_ref(), "1:1");
    let ToolOption::Checklist { items, .. } = &circle_entry.option else { panic!("expected Checklist") };
    assert!(items.len() == 1 && items[0].selected);

    guide_drag(&mut s, &[[100., 100.], [260., 180.]]);
    let (_, a, b) = s.selected_ruler().unwrap().geometry.ellipse().unwrap();
    assert!((a.x.hypot(a.y) - b.x.hypot(b.y)).abs() < 0.5, "Ellipse 1:1 makes a circle");

    let guide_bar = s.state.canvas_bar.as_ref().expect("guide bar");
    let overflow = s.canvas_bar_menu(guide_bar.context, 0).expect("overflow menu");
    let circle_menu = overflow.sections[0].iter().find(|i| i.label == "1:1").expect("1:1 in overflow menu");
    assert_eq!(circle_menu.selected, Some(true));
    assert!(circle_menu.sections.is_empty(), "1:1 overflows as a direct check item");

    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    assert!(!s.command(CommandId::FigureSquare).selected, "Ellipse 1:1 does not turn on Rectangle 1:1");
    shape_pen_at(&mut s, 1, PenPhase::Down, [200., 200.], 10_000_000);
    shape_pen_at(&mut s, 2, PenPhase::Move, [360., 260.], 11_000_000);
    let rect = s.current_figure().unwrap();
    assert!(((rect.end.x - rect.start.x).abs() - (rect.end.y - rect.start.y).abs()).abs() > 50., "Rectangle stays unconstrained");
    shape_pen_at(&mut s, 3, PenPhase::Cancel, [360., 260.], 12_000_000);

    invoke(&mut s, CommandId::FigureSquare);
    assert!(s.command(CommandId::FigureSquare).selected);
    pick_ruler(&mut s, RulerKind::Ellipse);
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseCircle }).unwrap();
    assert!(s.command(CommandId::FigureSquare).selected, "turning off Ellipse 1:1 keeps Rectangle 1:1 on");
    guide_drag(&mut s, &[[300., 200.], [540., 300.]]);
    let (_, oa, ob) = s.selected_ruler().unwrap().geometry.ellipse().unwrap();
    assert!((oa.x.hypot(oa.y) - ob.x.hypot(ob.y)).abs() > 50., "Rectangle 1:1 does not lock Ellipse ruler");
}

#[test]
fn ellipse_rings_toggle_wall_center_faint_rings_painting_vector_and_symmetry() {
    let mut s = page_session();
    let mid = page_middle(&s);
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    let persp_id = s.selected_ruler().unwrap().id;
    pick_ruler(&mut s, RulerKind::Ellipse);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveFace { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseCircle }).unwrap();
    guide_drag(&mut s, &[[mid.x - 60., mid.y + 80.], [mid.x + 60., mid.y + 180.]]);
    let wall_ruler = s.selected_ruler().unwrap();
    assert!(!wall_ruler.geometry.ellipse_rings(), "Rings starts off");
    let wc = wall_ruler.geometry.ellipse_wall_center().expect("wall_center saved even when Rings is off");
    assert!(!s.state.tool_settings.iter().any(|c| c.id == rulers::GUIDE_LINES), "Lines hidden while Rings is off");

    let rows = s.state.tool_settings_panel().rows;
    let sq = rows.iter().position(|r| matches!(r, crate::ToolPanelRow::Option(ToolOption::Checklist { id: "ellipse-circle", .. }, _))).unwrap();
    let rings_row = rows.iter().position(|r| matches!(r, crate::ToolPanelRow::Option(ToolOption::Checklist { id: "ellipse-rings", .. }, _))).unwrap();
    assert_eq!(rings_row, sq + 1, "Rings sits right after 1:1 in Tool panel");
    let guide_bar = s.state.canvas_bar.as_ref().unwrap();
    let labels: Vec<_> = guide_bar.items.iter().map(|i| i.label.as_ref()).filter(|l| !l.is_empty()).collect();
    assert_eq!(labels, ["1:1", "Rings"]);

    let mut segs_off = Vec::new();
    s.append_ruler_overlay(&mut segs_off);
    let faint_count = |segs: &[layer_render::CursorSegment]| segs.iter().filter(|seg| (seg.distance as u32 & 63) > 0 && ((seg.distance as u32 & 63) as f32 / 63.) < 0.5).count();
    let faint_off = faint_count(&segs_off);

    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();
    assert!(s.selected_ruler().unwrap().geometry.ellipse_rings());
    assert!(s.state.tool_settings.iter().any(|c| c.id == rulers::GUIDE_LINES), "Lines shown when Rings is on");

    invoke(&mut s, CommandId::Undo);
    assert!(!s.selected_ruler().unwrap().geometry.ellipse_rings(), "Rings toggle is saved and undoable");
    invoke(&mut s, CommandId::Redo);
    assert!(s.selected_ruler().unwrap().geometry.ellipse_rings());

    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: persp_id } }).unwrap();
    invoke(&mut s, CommandId::DeleteRuler);
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: wall_ruler.id } }).unwrap();

    let mut segs_on = Vec::new();
    s.append_ruler_overlay(&mut segs_on);
    assert!(faint_count(&segs_on) > faint_off + 20, "faint rings appear when Rings is on");

    s.set_guide_look(rulers::GUIDE_LINES, 0.).unwrap();
    let mut segs_zero = Vec::new();
    s.append_ruler_overlay(&mut segs_zero);
    assert_eq!(faint_count(&segs_zero), 0, "Lines=0 hides faint rings");
    s.set_guide_look(rulers::GUIDE_LINES, 10.).unwrap();

    let ring_start = Point { x: wc.x + 150., y: wc.y + 30. };
    let expected_curve = s.selected_ruler().unwrap().geometry.ellipse_ring_curve(ring_start, s.ruler_unit()).expect("wall ring curve");

    invoke(&mut s, CommandId::Pen);
    s.engine.backend_mut().canvas_batches.clear();
    let mut seq = 1u64;
    let send = |s: &mut UiSession<Recorder>, seq: &mut u64, phase: PenPhase, p: Point, t: u64| {
        let mut ev = event(s, *seq, phase, 0.8);
        ev.device_id = 1;
        ev.surface_position = on_surface(s, p);
        ev.timestamp_ns = t;
        ev.flags = layer_engine::SampleFlags::PRIMARY;
        s.pen(ev);
        *seq += 1;
    };
    let t0 = expected_curve.follow(None, ring_start);
    send(&mut s, &mut seq, PenPhase::Down, ring_start, 10_000_000);
    for step in 1..=10 {
        let pt = expected_curve.at(t0 + step as f64 * 0.12);
        send(&mut s, &mut seq, PenPhase::Move, Point { x: pt.x + 18., y: pt.y - 12. }, 10_000_000 + step * 8_000_000);
        s.frame(10_000_000 + step * 8_000_000, 10_000_000 + step * 8_000_000).unwrap();
    }
    let end_pt = expected_curve.at(t0 + 1.2);
    send(&mut s, &mut seq, PenPhase::Up, end_pt, 120_000_000);
    for step in 0..6 { s.frame(130_000_000 + step * 16_000_000, 130_000_000 + step * 16_000_000).unwrap(); }
    let dabs: Vec<_> = s.engine.backend().canvas_batches.iter().flat_map(|(_, _, d)| d.iter()).copied().collect();
    assert!(dabs.len() > 5);
    for dab in &dabs {
        let on = expected_curve.at(expected_curve.follow(None, dab.center));
        assert!(on.distance(dab.center) < 0.5, "painted dab follows perspective wall ring: err={}", on.distance(dab.center));
    }

    s.engine.backend_mut().canvas_batches.clear();
    send(&mut s, &mut seq, PenPhase::Down, wc, 300_000_000);
    send(&mut s, &mut seq, PenPhase::Move, Point { x: wc.x + 80., y: wc.y + 40. }, 320_000_000);
    send(&mut s, &mut seq, PenPhase::Up, Point { x: wc.x + 80., y: wc.y + 40. }, 340_000_000);
    for step in 0..6 { s.frame(350_000_000 + step * 16_000_000, 350_000_000 + step * 16_000_000).unwrap(); }
    assert!(s.engine.backend().canvas_batches.iter().flat_map(|(_, _, d)| d.iter()).any(|d| d.center.distance(wc) > 50.), "start at wall center draws freehand");

    layer(&mut s, LayerAction::NewVector);
    let vlayer = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::Pen);
    send(&mut s, &mut seq, PenPhase::Down, ring_start, 500_000_000);
    for step in 1..=8 {
        let pt = expected_curve.at(t0 + step as f64 * 0.14);
        send(&mut s, &mut seq, PenPhase::Move, Point { x: pt.x + 15., y: pt.y + 10. }, 500_000_000 + step * 8_000_000);
        s.frame(500_000_000 + step * 8_000_000, 500_000_000 + step * 8_000_000).unwrap();
    }
    send(&mut s, &mut seq, PenPhase::Up, expected_curve.at(t0 + 1.12), 580_000_000);
    for step in 0..4 { s.frame(590_000_000 + step * 16_000_000, 590_000_000 + step * 16_000_000).unwrap(); }
    let vpath = s.engine.document().scene().vector_layer(vlayer).unwrap().paths().next().unwrap().1.clone();
    for seg in vpath.geometry.segments() {
        let pt = Point { x: seg.point(0.5)[0] as f32, y: seg.point(0.5)[1] as f32 };
        let on = expected_curve.at(expected_curve.follow(None, pt));
        assert!(on.distance(pt) < 1.0, "vector layer follows perspective wall ring: err={}", on.distance(pt));
    }

    layer(&mut s, LayerAction::New { group: false, clipped: false });
    pick_ruler(&mut s, RulerKind::Symmetry);
    invoke(&mut s, CommandId::Pen);
    s.engine.backend_mut().canvas_batches.clear();
    send(&mut s, &mut seq, PenPhase::Down, ring_start, 700_000_000);
    send(&mut s, &mut seq, PenPhase::Move, expected_curve.at(t0 + 0.5), 720_000_000);
    send(&mut s, &mut seq, PenPhase::Up, expected_curve.at(t0 + 0.5), 740_000_000);
    for step in 0..6 { s.frame(750_000_000 + step * 16_000_000, 750_000_000 + step * 16_000_000).unwrap(); }
    assert!(s.engine.backend().last_style.as_ref().unwrap().symmetry.is_some(), "symmetry copies work with Rings");
}

#[test]
fn wall_ellipse_center_mark_draws_and_grabs_at_wall_center_and_moves_whole_guide() {
    let mut s = page_session();
    let mid = page_middle(&s);
    setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    let persp_id = s.selected_ruler().unwrap().id;
    pick_ruler(&mut s, RulerKind::Ellipse);
    s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveFace { face: Some(layer_core::PerspectiveFace::Left) } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseCircle }).unwrap();
    guide_drag(&mut s, &[[mid.x - 160., mid.y - 120.], [mid.x + 140., mid.y + 160.]]);
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();

    let wall_ruler = s.selected_ruler().unwrap();
    let (center, _, _) = wall_ruler.geometry.ellipse().unwrap();
    let wc = wall_ruler.geometry.ellipse_wall_center().expect("wall ellipse keeps projected hub");
    assert!(wc.distance(center) > 5.0, "foreshortened wall hub differs from geometric midpoint");
    assert_eq!(wall_ruler.geometry.center(), Some(wc));

    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: persp_id } }).unwrap();
    invoke(&mut s, CommandId::DeleteRuler);
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: wall_ruler.id } }).unwrap();

    let mut segs = Vec::new();
    s.append_ruler_overlay(&mut segs);
    let map = s.document_to_logical();
    let sight_centers: Vec<Point> = segs
        .iter()
        .filter(|seg| (seg.marker - 5.).abs() < 0.01)
        .map(|seg| Point { x: (seg.from[0] + seg.to[0]) * 0.5, y: (seg.from[1] + seg.to[1]) * 0.5 })
        .collect();
    let wc_screen = { let [x, y] = map(wc); Point { x, y } };
    let center_screen = { let [x, y] = map(center); Point { x, y } };
    assert!(sight_centers.iter().any(|p| p.distance(wc_screen) < 0.5), "center cross draws at wall_center: {sight_centers:?} vs {wc_screen:?}");
    assert!(sight_centers.iter().all(|p| p.distance(center_screen) > 1.0), "center cross does not draw at geometric midpoint");
    assert!(s.rulers_at(wc, true, layer_engine::ToolKind::Pen).iter().any(|(r, g)| r.id == wall_ruler.id && matches!(g, rulers::Grab::EllipseCenter)));
    assert!(wall_ruler.geometry.ellipse_ring_curve(wc, s.ruler_unit()).is_none(), "drawn cross sits inside the hub dead zone");

    let delta = Point { x: 45., y: -30. };
    let from = Point { x: wc.x + (wc.x - center.x).signum() * 2., y: wc.y };
    guide_drag(&mut s, &[[from.x, from.y], [from.x + delta.x, from.y + delta.y]]);
    let moved = s.selected_ruler().unwrap();
    let (moved_center, _, _) = moved.geometry.ellipse().unwrap();
    let moved_wc = moved.geometry.ellipse_wall_center().unwrap();
    assert!(moved_wc.distance(Point { x: wc.x + delta.x, y: wc.y + delta.y }) < 1.0, "dragging from wall_center moves hub");
    assert!(moved_center.distance(Point { x: center.x + delta.x, y: center.y + delta.y }) < 1.0, "dragging from wall_center moves whole ellipse");
}

#[test]
fn choosing_a_guide_works_without_undo_or_dirty_state_and_undo_removes_only_creation() {
    let mut s = page_session();
    let quiet_color = (layer_render::CursorSegment::guide([0., 0.], [1., 1.], [0x77, 0x76, 0x7b], 1., 1.).distance as u32) >> 6;
    let active_color = (layer_render::CursorSegment::guide([0., 0.], [1., 1.], [0x1c, 0x71, 0xd8], 1., 1.).distance as u32) >> 6;

    pick_ruler(&mut s, RulerKind::Straight);
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    guide_drag(&mut s, &[[100., 120.], [220., 120.]]);
    let guide_a = s.selected_ruler().unwrap();
    s.rulers.selected = None;
    guide_drag(&mut s, &[[620., 400.], [620., 520.]]);
    let guide_b = s.selected_ruler().unwrap();
    assert_ne!(guide_a.id, guide_b.id);
    assert!(!guide_a.paused && !guide_b.paused);
    assert!(s.guide_works(&guide_b) && !s.guide_works(&guide_a));

    let work = s.saving_work();
    s.files.saving = crate::session::saving::Saving::begin(&work, crate::BeginSource::Clean, false);
    s.refresh_file_state();
    let checkpoint = s.engine.checkpoint();
    assert!(!s.state.document_file.modified);

    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: guide_a.id } }).unwrap();
    assert_eq!(s.engine.checkpoint(), checkpoint, "choosing a guide adds no undo step");
    assert!(!s.state.document_file.modified, "choosing a guide does not mark drawing changed");
    assert!(guides(&s).iter().all(|r| !r.paused), "choosing a guide never writes paused");
    assert!(s.guide_works(&guide_a) && !s.guide_works(&guide_b));

    let mut segs = Vec::new();
    s.append_ruler_overlay(&mut segs);
    assert!(segs.iter().any(|seg| ((seg.distance as u32) >> 6) == active_color));
    assert!(segs.iter().any(|seg| ((seg.distance as u32) >> 6) == quiet_color));

    invoke(&mut s, CommandId::Undo);
    assert_eq!(guides(&s).iter().map(|r| r.id).collect::<Vec<_>>(), vec![guide_a.id], "undo removes only B's creation");
    assert!(!guides(&s)[0].paused && s.guide_works(&guides(&s)[0]));

    invoke(&mut s, CommandId::Redo);
    assert_eq!(guides(&s).len(), 2);
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: guide_a.id } }).unwrap();

    invoke(&mut s, CommandId::Pen);
    let mut seq = 1u64;
    let paint_diag = |s: &mut UiSession<Recorder>, seq: &mut u64, start: Point, end: Point, t0: u64| {
        s.engine.backend_mut().canvas_batches.clear();
        for (i, (phase, pt)) in [
            (PenPhase::Down, start),
            (PenPhase::Move, Point { x: (start.x + end.x) * 0.5, y: (start.y + end.y) * 0.5 }),
            (PenPhase::Move, end),
            (PenPhase::Up, end),
        ].into_iter().enumerate() {
            let mut ev = event(s, *seq, phase, if phase == PenPhase::Up { 0. } else { 0.8 });
            ev.device_id = 1;
            ev.surface_position = on_surface(s, pt);
            ev.timestamp_ns = t0 + i as u64 * 10_000_000;
            ev.flags = layer_engine::SampleFlags::PRIMARY;
            s.pen(ev);
            *seq += 1;
        }
        for step in 0..6 {
            let t = t0 + 50_000_000 + step * 16_000_000;
            s.frame(t, t).unwrap();
        }
        s.engine.backend().canvas_batches.iter().flat_map(|(_, _, d)| d.iter()).copied().collect::<Vec<_>>()
    };

    let dabs = paint_diag(&mut s, &mut seq, Point { x: 610., y: 420. }, Point { x: 700., y: 500. }, 10_000_000);
    assert!(dabs.len() > 3);
    assert!(dabs.iter().all(|d| (d.center.y - 420.).abs() < 1.5), "active guide A wins even near B's origin");
}

fn paint_straight_stroke(
    s: &mut UiSession<Recorder>,
    seq: &mut u64,
    start: Point,
    end: Point,
    t0: u64,
) -> Vec<layer_render::Dab> {
    s.engine.backend_mut().canvas_batches.clear();
    s.engine.backend_mut().last_style = None;
    for (i, (phase, pt)) in [
        (PenPhase::Down, start),
        (PenPhase::Move, Point { x: (start.x + end.x) * 0.5, y: (start.y + end.y) * 0.5 }),
        (PenPhase::Move, end),
        (PenPhase::Up, end),
    ].into_iter().enumerate() {
        let mut ev = event(s, *seq, phase, if phase == PenPhase::Up { 0. } else { 0.8 });
        ev.device_id = 1;
        ev.surface_position = on_surface(s, pt);
        ev.timestamp_ns = t0 + i as u64 * 10_000_000;
        ev.flags = layer_engine::SampleFlags::PRIMARY;
        s.pen(ev);
        *seq += 1;
    }
    for step in 0..6 {
        let t = t0 + 50_000_000 + step * 16_000_000;
        s.frame(t, t).unwrap();
    }
    s.engine.backend().canvas_batches.iter().flat_map(|(_, _, d)| d.iter()).copied().collect()
}

#[test]
fn page_wide_competition_local_reach_rings_symmetry_none_and_reopen() {
    use crate::session_recovery::tests::{checkpoint, restore};

    let mut s = page_session();
    let paint_stroke = paint_straight_stroke;

    pick_ruler(&mut s, RulerKind::Straight);
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    guide_drag(&mut s, &[[80., 80.], [180., 80.]]);
    let parallel = s.selected_ruler().unwrap();

    pick_ruler(&mut s, RulerKind::Radial);
    guide_drag(&mut s, &[[700., 500.], [700., 500.]]);
    let radial = s.selected_ruler().unwrap();
    assert!(s.guide_works(&radial) && !s.guide_works(&parallel));

    pick_ruler(&mut s, RulerKind::Ellipse);
    guide_drag(&mut s, &[[350., 250.], [470., 350.]]);
    let ellipse = s.selected_ruler().unwrap();
    assert!(s.guide_works(&radial) && s.guide_works(&ellipse) && !s.guide_works(&parallel));

    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();
    let ellipse_rings = s.selected_ruler().unwrap();
    assert!(ellipse_rings.geometry.ellipse_rings());
    assert!(s.guide_works(&ellipse_rings) && !s.guide_works(&radial) && !s.guide_works(&parallel));

    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();
    let ellipse_single = s.selected_ruler().unwrap();
    assert!(!ellipse_single.geometry.ellipse_rings());
    assert!(s.guide_works(&radial) && s.guide_works(&ellipse_single) && !s.guide_works(&parallel));

    pick_ruler(&mut s, RulerKind::Straight);
    s.rulers.selected = None;
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    guide_drag(&mut s, &[[100., 450.], [500., 450.]]);
    let straight = s.selected_ruler().unwrap();

    pick_ruler(&mut s, RulerKind::Perspective);
    let persp = s.selected_ruler().unwrap();
    assert!(s.guide_works(&persp) && !s.guide_works(&radial) && !s.guide_works(&parallel));
    assert!(s.guide_works(&straight) && s.guide_works(&persp));
    assert!(guides(&s).iter().all(|r| !r.paused));

    pick_ruler(&mut s, RulerKind::Symmetry);
    let sym = s.selected_ruler().unwrap();
    assert!(s.guide_works(&sym) && s.guide_works(&persp));

    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: parallel.id } }).unwrap();
    assert!(s.guide_works(&parallel) && !s.guide_works(&persp) && !s.guide_works(&radial));
    assert!(s.guide_works(&straight) && s.guide_works(&ellipse_single) && s.guide_works(&sym));

    let mut seq = 1u64;
    invoke(&mut s, CommandId::Pen);
    let on_straight = paint_stroke(&mut s, &mut seq, Point { x: 200., y: 454. }, Point { x: 320., y: 490. }, 10_000_000);
    assert!(on_straight.len() > 3 && on_straight.iter().all(|d| (d.center.y - 450.).abs() < 1.5), "Straight wins within reach");

    let on_parallel = paint_stroke(&mut s, &mut seq, Point { x: 200., y: 180. }, Point { x: 300., y: 260. }, 200_000_000);
    assert!(on_parallel.len() > 3 && on_parallel.iter().all(|d| (d.center.y - 180.).abs() < 1.5), "active Parallel catches outside local reach");
    assert!(s.engine.backend().last_style.as_ref().unwrap().symmetry.is_some());

    let restored_stamp = s.session_stamp();
    assert_eq!(restored_stamp.state.active_guide, Some(SavedGuideChoice::Guide(parallel.id)));
    let mut back = restore(&checkpoint(&s), true);
    assert_eq!(back.engine.document().page_guide(back.active_guide()).map(|r| r.id), Some(parallel.id));
    invoke(&mut back, CommandId::Pen);
    let mut back_seq = 1u64;
    let back_dabs = paint_stroke(&mut back, &mut back_seq, Point { x: 200., y: 180. }, Point { x: 300., y: 260. }, 10_000_000);
    assert!(back_dabs.len() > 3 && back_dabs.iter().all(|d| (d.center.y - 180.).abs() < 1.5), "reopened session keeps chosen guide");

    let reopened_doc = s.engine.document().clone();
    let mut fresh = page_session();
    fresh.discard_closed_document(reopened_doc, crate::BeginSource::Clean, false);
    assert_eq!(fresh.engine.document().page_guide(fresh.active_guide()).map(|r| r.id), Some(persp.id), "reopening drawing without session picks sensible latest page-wide guide");

    s.rulers.choice = rulers::GuideChoice::None;
    s.sync_ruler_snapping();
    assert!(!s.guide_works(&parallel) && !s.guide_works(&straight) && !s.guide_works(&ellipse_single) && s.guide_works(&sym));
    let free = paint_stroke(&mut s, &mut seq, Point { x: 200., y: 454. }, Point { x: 300., y: 534. }, 400_000_000);
    assert!(free.iter().any(|d| (d.center.y - 450.).abs() > 30.), "None stops page-wide and local guides");
    assert!(s.engine.backend().last_style.as_ref().unwrap().symmetry.is_some(), "None keeps Symmetry mirroring");

    invoke(&mut s, CommandId::SnapRulers);
    invoke(&mut s, CommandId::SnapRulers);
    assert_eq!(s.rulers.choice, rulers::GuideChoice::None, "Snap off and on keeps None");

    let back_none = restore(&checkpoint(&s), true);
    assert_eq!(back_none.rulers.choice, rulers::GuideChoice::None);

    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: straight.id } }).unwrap();
    assert_ne!(s.rulers.choice, rulers::GuideChoice::None, "choosing a guide ends None");
    assert!(s.guide_works(&straight));

    let mut paused_doc = s.engine.document().clone();
    let mut paused_rulers: Vec<_> = paused_doc.rulers().collect();
    for r in &mut paused_rulers {
        if r.id == persp.id { r.paused = true; }
    }
    let edit = paused_doc.ruler_edit(paused_rulers).unwrap();
    paused_doc.apply(edit).unwrap();
    fresh.discard_closed_document(paused_doc, crate::BeginSource::Clean, false);
    assert_eq!(fresh.engine.document().page_guide(fresh.active_guide()).map(|r| r.id), Some(radial.id), "paused guides stay paused on reopen");
}

#[test]
fn brush_guides_appear_last_before_more_never_save_into_bar_settings_and_keep_priority_at_360px() {
    let mut s = page_session();
    let sketch = WorkspacePreset::Painter.layout(Platform::Gtk);
    s.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&sketch).unwrap()).unwrap()).unwrap();
    let _ = s.finish_workspace_startup();
    if !s.command(CommandId::ShowToolSettingsBar).selected {
        invoke(&mut s, CommandId::ShowToolSettingsBar);
    }

    let baseline_ids: Vec<String> = s
        .state()
        .settings_bar
        .as_ref()
        .expect("sketch brush bar")
        .items
        .iter()
        .filter_map(|i| i.setting_id().map(str::to_owned))
        .collect();
    assert!(!baseline_ids.iter().any(|id| id == BRUSH_GUIDES_SETTING_ID));
    assert!(s.brush_guides_menu().is_none());
    assert!(!s.state().tool_actions.iter().any(|a| a.command == CommandId::SnapRulers));

    pick_ruler(&mut s, RulerKind::Straight);
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    guide_drag(&mut s, &[[80., 80.], [180., 80.]]);
    let parallel = s.selected_ruler().unwrap();
    let layer1 = s.engine.document().working.occurrence.and_then(|at| s.engine.document().artwork.occurrences.id(at));
    s.dispatch(UiAction::Ruler { action: RulerAction::Layer { layer: layer1 } }).unwrap();
    invoke(&mut s, CommandId::Pen);

    let bar = s.state().settings_bar.as_ref().expect("sketch brush bar with guide");
    let with_guide_ids: Vec<String> = bar.items.iter().filter_map(|i| i.setting_id().map(str::to_owned)).collect();
    assert_eq!(&with_guide_ids[..baseline_ids.len()], baseline_ids.as_slice());
    assert_eq!(with_guide_ids.last().map(String::as_str), Some(BRUSH_GUIDES_SETTING_ID));
    assert_eq!(bar.items.last().unwrap().menu, Some(CanvasBarMenu::Guides));
    assert!(!bar.entries.iter().any(|e| e.id == BRUSH_GUIDES_SETTING_ID));
    assert!(!bar.resettable);
    assert!(s.state().workspace.layout.bar_settings.is_empty());

    let mut widths: Vec<f32> = vec![120.0; 3];
    widths.push(60.0);
    let mut fit_items = Vec::new();
    for id in ["size", "opacity", "flow"] {
        fit_items.push(CanvasBarItem::plain(
            ToolOption::Numeric(ToolSetting {
                preview: false,
                id,
                label: id.into(),
                label_id: MessageId::TOOL_SETTING_SIZE,
                group_id: "",
                group: "".into(),
                numeric: NumericControl::percent(),
                value: 0.5,
                details: Default::default(),
            }),
            id.into(),
        ).with_setting(id, CanvasBarFace::ScalarName, CanvasBarRow::Bottom));
    }
    fit_items.push(bar.items.last().unwrap().clone());
    let fit_bar = CanvasBarView {
        context: bar.context,
        key: bar.key.clone(),
        mode: bar.mode,
        label: None,
        items: fit_items,
        entries: Vec::new(),
        completion: Vec::new(),
        resettable: false,
        placement: CanvasBarPlacement::BottomEdge,
        anchor: None,
    };
    let measure = CanvasBarMeasure {
        context: bar.context,
        label: 0.0,
        items: widths,
        completion: Vec::new(),
        more: 36.0,
        height: 36.0,
        gap: 6.0,
        padding: 0.0,
    };
    let phone_fit = fit_settings_bar_in(&fit_bar, &measure, 336.0, true);
    let fitted_ids: Vec<&str> = phone_fit.items.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(fitted_ids, vec!["size", "opacity", BRUSH_GUIDES_SETTING_ID]);
    assert!(phone_fit.more.width > 0.0);

    let layer1_row = s.state().layers.iter().find(|l| l.selected).unwrap().id;
    invoke(&mut s, CommandId::AddLayer);
    assert!(!s.has_brush_guides());
    assert!(s.brush_guides_menu().is_none());
    let other_layer_ids: Vec<String> = s
        .state()
        .settings_bar
        .as_ref()
        .unwrap()
        .items
        .iter()
        .filter_map(|i| i.setting_id().map(str::to_owned))
        .collect();
    assert_eq!(other_layer_ids, baseline_ids);

    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: layer1_row, mask: false } }).unwrap();
    assert!(s.has_brush_guides());
    assert_eq!(s.engine.document().page_guide(s.active_guide()).map(|r| r.id), Some(parallel.id));

    let paint = WorkspacePreset::Illustrator.layout(Platform::Gtk);
    s.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&paint).unwrap()).unwrap()).unwrap();
    assert!(s.state().tool_settings_panel().rows.iter().any(|row| {
        matches!(row, ToolPanelRow::Check(cmd) if cmd.command == CommandId::SnapRulers)
    }));
    assert!(s.brush_guides_menu().is_some());

    invoke(&mut s, CommandId::AddLayer);
    assert!(!s.state().tool_settings_panel().rows.iter().any(|row| {
        matches!(row, ToolPanelRow::Check(cmd) if cmd.command == CommandId::SnapRulers)
    }));
    assert!(s.brush_guides_menu().is_none());
}

#[test]
fn brush_guides_menu_switches_guides_none_perspective_directions_and_returns_to_same_brush() {
    let mut s = page_session();
    let sketch = WorkspacePreset::Painter.layout(Platform::Gtk);
    s.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&sketch).unwrap()).unwrap()).unwrap();
    let _ = s.finish_workspace_startup();
    if !s.command(CommandId::ShowToolSettingsBar).selected {
        invoke(&mut s, CommandId::ShowToolSettingsBar);
    }

    let chosen_brush = layer_core::DefaultBrushPreset::HogFlat as u32;
    s.dispatch(UiAction::SelectBrush { id: chosen_brush }).unwrap();
    assert_eq!(s.state().brush.preset, chosen_brush);

    pick_ruler(&mut s, RulerKind::Straight);
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    guide_drag(&mut s, &[[80., 80.], [180., 80.]]);
    let parallel = s.selected_ruler().unwrap();
    pick_ruler(&mut s, RulerKind::Perspective);
    let persp = s.selected_ruler().unwrap();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let sym = s.selected_ruler().unwrap();

    s.dispatch(UiAction::SelectBrush { id: chosen_brush }).unwrap();
    s.rulers.selected = None;

    let ctx = s.state().settings_bar.as_ref().expect("brush bar").context;
    let menu = s.canvas_bar_choice_menu(ctx, CanvasBarMenu::Guides.id()).expect("guides menu");
    assert_eq!(menu.sections.len(), 3);
    assert_eq!(menu.sections[0].len(), 3);
    assert_eq!(menu.sections[0][0].selected, Some(false));
    assert_eq!(menu.sections[0][1].selected, Some(true));
    assert_eq!(menu.sections[0][2].selected, Some(false));
    assert!(!menu.sections[0].iter().any(|item| item.action.as_ref().is_some_and(|a| {
        let inner = match a.unscoped() {
            UiAction::Control { input } => input.inner_action().unwrap_or(a),
            other => other,
        };
        *inner == UiAction::Ruler { action: RulerAction::Select { guide: sym.id } }
    })));
    assert!(menu.sections[1].len() >= 2 && menu.sections[1].iter().all(|item| item.selected == Some(true)));
    assert_eq!(menu.sections[2].len(), 1);

    let toggle_dir = menu.sections[1][0].action.clone().unwrap();
    s.dispatch(toggle_dir).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
    let updated_persp = s.engine.document().rulers().find(|r| r.id == persp.id).unwrap();
    assert!(updated_persp.geometry.perspective().unwrap().off.contains(0));

    let work = s.saving_work();
    s.files.saving = crate::session::saving::Saving::begin(&work, crate::BeginSource::Clean, false);
    s.refresh_file_state();
    let undo_before = s.engine.undo_len();

    let ctx = s.state().settings_bar.as_ref().unwrap().context;
    let menu = s.canvas_bar_choice_menu(ctx, CanvasBarMenu::Guides.id()).unwrap();
    let pick_parallel = menu.sections[0][0].action.clone().unwrap();
    s.dispatch(pick_parallel).unwrap();
    assert_eq!(s.engine.undo_len(), undo_before);
    assert!(!s.state().document_file.modified);
    assert!(s.guide_works(&parallel) && !s.guide_works(&updated_persp));

    let ctx = s.state().settings_bar.as_ref().unwrap().context;
    let menu = s.canvas_bar_choice_menu(ctx, CanvasBarMenu::Guides.id()).unwrap();
    assert_eq!(menu.sections.len(), 2);
    let pick_none = menu.sections[0].last().unwrap().action.clone().unwrap();
    s.dispatch(pick_none).unwrap();
    assert_eq!(s.engine.undo_len(), undo_before);
    assert!(!s.state().document_file.modified);
    assert_eq!(s.rulers.choice, rulers::GuideChoice::None);
    assert!(!s.guide_works(&parallel) && s.guide_works(&sym));

    let mut seq = 1u64;
    let free = paint_straight_stroke(&mut s, &mut seq, Point { x: 200., y: 200. }, Point { x: 300., y: 280. }, 10_000_000);
    assert!(free.iter().any(|d| (d.center.y - 200.).abs() > 30.));
    assert!(s.engine.backend().last_style.as_ref().unwrap().symmetry.is_some());

    invoke(&mut s, CommandId::SnapRulers);
    invoke(&mut s, CommandId::SnapRulers);
    assert_eq!(s.rulers.choice, rulers::GuideChoice::None);

    invoke(&mut s, CommandId::SnapRulers);
    assert!(!s.rulers.snapping && !s.command(CommandId::SnapRulers).selected);
    let ctx = s.state().settings_bar.as_ref().unwrap().context;
    let menu = s.canvas_bar_choice_menu(ctx, CanvasBarMenu::Guides.id()).unwrap();
    let pick_none_again = menu.sections[0].last().unwrap().action.clone().unwrap();
    s.dispatch(pick_none_again).unwrap();
    assert!(!s.rulers.snapping, "picking None while Snap is off keeps Snap off");

    let ctx = s.state().settings_bar.as_ref().unwrap().context;
    let menu = s.canvas_bar_choice_menu(ctx, CanvasBarMenu::Guides.id()).unwrap();
    let pick_parallel_on = menu.sections[0][0].action.clone().unwrap();
    s.dispatch(pick_parallel_on).unwrap();
    assert!(s.rulers.snapping && s.command(CommandId::SnapRulers).selected, "picking a guide in magnet menu turns Snap on");
    assert!(s.guide_works(&parallel));
    let snapped = paint_straight_stroke(&mut s, &mut seq, Point { x: 200., y: 200. }, Point { x: 300., y: 280. }, 100_000_000);
    assert!(snapped.iter().filter(|d| !d.is_second_tip()).all(|d| (d.center.y - 200.).abs() < 1.0), "stroke catches newly chosen guide immediately");

    invoke(&mut s, CommandId::SnapRulers);
    assert!(!s.rulers.snapping);
    let ctx = s.state().settings_bar.as_ref().unwrap().context;
    let menu = s.canvas_bar_choice_menu(ctx, CanvasBarMenu::Guides.id()).unwrap();
    let pick_same_parallel = menu.sections[0][0].action.clone().unwrap();
    s.dispatch(pick_same_parallel).unwrap();
    assert!(s.rulers.snapping && s.guide_works(&parallel), "picking the already-active guide while Snap is off turns Snap on");

    let ctx = s.state().settings_bar.as_ref().unwrap().context;
    let menu = s.canvas_bar_choice_menu(ctx, CanvasBarMenu::Guides.id()).unwrap();
    let adjust = menu.sections.last().unwrap()[0].action.clone().unwrap();
    s.dispatch(adjust).unwrap();
    assert!(matches!(s.layer_interaction.tool, LayerCanvasTool::Ruler { .. }));
    assert!(s.selected_ruler().is_some());

    invoke(&mut s, CommandId::SnapRulers);
    assert!(!s.rulers.snapping);
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: persp.id } }).unwrap();
    assert!(!s.rulers.snapping, "selecting a guide in Ruler tool leaves Snap off");
    invoke(&mut s, CommandId::SnapRulers);

    pick_ruler(&mut s, RulerKind::Radial);
    s.dispatch(UiAction::PreviousTool).unwrap();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
    assert_eq!(s.state().brush.preset, chosen_brush);
}

#[test]
fn parallel_and_rings_switches_control_next_guide_faint_lines_names_search_straighten_and_move() {
    let mut s = page_session();
    let switch_selected = |s: &UiSession<Recorder>, id: &str| {
        s.state.tool_extra.iter().find_map(|o| match o {
            ToolOption::Checklist { id: opt, items, .. } if *opt == id => items.first().map(|i| i.selected),
            _ => None,
        })
    };
    let bar_selected = |s: &UiSession<Recorder>, id: &str| {
        s.state.canvas_bar.as_ref().and_then(|b| {
            b.items.iter().find_map(|i| match &i.option {
                ToolOption::Choice { id: opt, items, .. } if *opt == id => items.first().map(|item| item.selected),
                _ => None,
            })
        })
    };

    pick_ruler(&mut s, RulerKind::Straight);
    assert_eq!(switch_selected(&s, "straight-parallel"), Some(false));
    let (_, entries) = s.state.settings_bar_items().unwrap();
    assert!(entries.iter().any(|e| e.id == "straight-parallel" && e.visible && e.item.is_some()));

    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    assert_eq!(switch_selected(&s, "straight-parallel"), Some(true));
    guide_drag(&mut s, &[[100., 200.], [400., 200.]]);
    let p1 = s.selected_ruler().unwrap();
    assert!(p1.geometry.is_parallel());
    assert_eq!(bar_selected(&s, "straight-parallel"), Some(true));
    assert!(s.state.tool_settings.iter().any(|c| c.id == rulers::GUIDE_LINES));

    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    assert!(!s.selected_ruler().unwrap().geometry.is_parallel());
    assert_eq!(bar_selected(&s, "straight-parallel"), Some(false));
    invoke(&mut s, CommandId::Undo);
    assert!(s.selected_ruler().unwrap().geometry.is_parallel());
    assert_eq!(switch_selected(&s, "straight-parallel"), Some(true));
    guide_drag(&mut s, &[[100., 350.], [400., 350.]]);
    let p2 = s.selected_ruler().unwrap();
    assert!(p2.geometry.is_parallel());

    invoke(&mut s, CommandId::Undo);
    assert_eq!(guides(&s).len(), 1);
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: p1.id } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    assert!(!s.selected_ruler().unwrap().geometry.is_parallel());
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Redo);
    assert_eq!(switch_selected(&s, "straight-parallel"), Some(false));
    guide_drag(&mut s, &[[100., 450.], [400., 450.]]);
    let s1 = s.selected_ruler().unwrap();
    assert!(!s1.geometry.is_parallel());

    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    let p_active = s.selected_ruler().unwrap();
    assert!(p_active.geometry.is_parallel());
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: p1.id } }).unwrap();
    assert_eq!(switch_selected(&s, "straight-parallel"), Some(false));
    guide_drag(&mut s, &[[100., 550.], [400., 550.]]);
    assert!(!s.selected_ruler().unwrap().geometry.is_parallel());

    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: p_active.id } }).unwrap();
    assert_eq!(switch_selected(&s, "straight-parallel"), Some(true));
    guide_drag(&mut s, &[[100., 650.], [400., 650.]]);
    let p_second = s.selected_ruler().unwrap();
    assert!(p_second.geometry.is_parallel());

    let menu_names: Vec<_> = s.brush_guides_menu_sections()[0]
        .iter()
        .take(4)
        .map(|item| item.label.clone())
        .collect();
    assert_eq!(menu_names, vec!["Straight 1", "Parallel 1", "Straight 2", "Parallel 2"]);

    let faint_count = |s: &UiSession<Recorder>| {
        let mut segs = Vec::new();
        s.append_ruler_overlay(&mut segs);
        segs.iter().filter(|seg| seg.marker < 0. && ((seg.distance as u32) & 63) < 32).count()
    };
    let with_two = faint_count(&s);
    assert!(with_two > 0);
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: p_active.id } }).unwrap();
    assert_eq!(faint_count(&s), with_two);

    invoke(&mut s, CommandId::SearchCommands);
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "parallel".into() } }).unwrap();
    let hits: Vec<_> = s.state.command_search.as_ref().unwrap().results.iter().map(|d| d.label.clone()).collect();
    s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Close }).unwrap();
    assert!(hits.iter().any(|label| label.contains("Straight")), "parallel search finds Straight: {hits:?}");

    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: p_second.id } }).unwrap();
    assert!(s.command(CommandId::StraightenToGuide).enabled);
    invoke(&mut s, CommandId::StraightenToGuide);
    assert!(s.cropping());
    invoke(&mut s, CommandId::CancelTransform);

    let mut snap_straight = operation::Snapping::new(
        vec![],
        vec![layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::Straight { start: Point { x: 0., y: 200. }, end: Point { x: 800., y: 200. }, parallel: false })],
    );
    let bounds_far = layer_core::Rect { min: Point { x: 100., y: 400. }, max: Point { x: 120., y: 420. } };
    assert_eq!(snap_straight.correction(bounds_far, Point::default(), None, None, 1.), Point::default());
    let mut snap_parallel = operation::Snapping::new(
        vec![],
        vec![layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::Straight { start: Point { x: 0., y: 200. }, end: Point { x: 800., y: 200. }, parallel: true })],
    );
    let offset = snap_parallel.correction(bounds_far, Point { x: 110., y: 408. }, None, None, 1.);
    assert!((offset.y + 2.).abs() < 1e-5);

    pick_ruler(&mut s, RulerKind::Ellipse);
    assert_eq!(switch_selected(&s, "ellipse-rings"), Some(false));
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();
    assert_eq!(switch_selected(&s, "ellipse-rings"), Some(true));
    guide_drag(&mut s, &[[700., 250.], [820., 330.]]);
    let e1 = s.selected_ruler().unwrap();
    assert!(e1.geometry.ellipse_rings());
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();
    assert!(!s.selected_ruler().unwrap().geometry.ellipse_rings());
    invoke(&mut s, CommandId::Undo);
    assert!(s.selected_ruler().unwrap().geometry.ellipse_rings());
    guide_drag(&mut s, &[[700., 400.], [820., 480.]]);
    assert!(s.selected_ruler().unwrap().geometry.ellipse_rings());
    invoke(&mut s, CommandId::Undo);
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: e1.id } }).unwrap();
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();
    assert!(!s.selected_ruler().unwrap().geometry.ellipse_rings());
    guide_drag(&mut s, &[[700., 400.], [820., 480.]]);
    assert!(!s.selected_ruler().unwrap().geometry.ellipse_rings());

    let mut wall = page_session();
    let mid = page_middle(&wall);
    setup_perspective(&mut wall, layer_core::PerspectivePreset::TwoPoint);
    pick_ruler(&mut wall, RulerKind::Ellipse);
    wall.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveFace { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
    wall.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();
    guide_drag(&mut wall, &[[mid.x - 60., mid.y + 80.], [mid.x + 60., mid.y + 180.]]);
    let wall_ellipse = wall.selected_ruler().unwrap();
    assert!(wall_ellipse.geometry.ellipse_rings());
    assert!(wall_ellipse.geometry.ellipse_wall_center().is_some());
}

#[test]
fn saved_parallel_workspace_opens_as_straight_with_switch_on() {
    let english = Localizer::shared(UiLanguage::English);
    let default_json = serde_json::to_value(EditingState::default()).unwrap();
    assert!(default_json["tool_slots"].get("ruler_parallel").is_none());

    for (case, patch) in [
        ("choices.ruler", serde_json::json!({ "tool_slots": { "choices": { "ruler": { "type": "ruler", "kind": "parallel" } } } })),
        ("fill_and_shape", serde_json::json!({ "tool_slots": { "choices": {}, "fill_and_shape": { "type": "ruler", "kind": "parallel" } } })),
        ("canvas_tool", serde_json::json!({ "canvas_tool": { "ruler": { "kind": "parallel" } } })),
    ] {
        let mut raw = serde_json::to_value(EditingState::default()).unwrap();
        for (k, v) in patch.as_object().unwrap() {
            raw[k] = v.clone();
        }
        let saved_text = serde_json::to_string(&raw).unwrap();
        let loaded = EditingState::restore(&saved_text, &english);

        loaded.validate().unwrap();
        assert!(loaded.tool_slots.ruler_parallel, "{case}");
        if case == "choices.ruler" {
            assert_eq!(loaded.tool_slots.choices.get(&ToolSlotId::Ruler), Some(&ToolVariant::Ruler { kind: RulerKind::Straight }));
        } else if case == "fill_and_shape" {
            assert_eq!(loaded.tool_slots.fill_and_shape, Some(ToolVariant::Ruler { kind: RulerKind::Straight }));
        } else {
            assert_eq!(loaded.canvas_tool, LayerCanvasTool::Ruler { kind: RulerKind::Straight });
        }

        let mut s = page_session();
        s.restore_editing(loaded).unwrap();
        invoke(&mut s, CommandId::Ruler);
        assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Ruler { kind: RulerKind::Straight }, "{case}");
        assert!(s.repeat_on(RulerKind::Straight), "{case}: opens with Parallel switch on");
        guide_drag(&mut s, &[[100., 200.], [300., 200.]]);
        assert!(s.selected_ruler().unwrap().geometry.is_parallel(), "{case}: dragged guide is parallel");

        let resaved = serde_json::to_string(&s.editing_state()).unwrap();
        let reloaded = EditingState::restore(&resaved, &english);
        reloaded.validate().unwrap();
        assert!(reloaded.tool_slots.ruler_parallel, "{case}: persists after save");
        let mut reopened = page_session();
        reopened.restore_editing(reloaded).unwrap();
        assert!(reopened.repeat_on(RulerKind::Straight), "{case}: reopened session keeps switch on");
    }
}

#[test]
fn hover_preview_matches_pen_down_for_every_guide_and_tool_and_uses_stable_stripes() {
    let put = |s: &mut UiSession<Recorder>, list: Vec<layer_core::Ruler>| {
        s.layer_edit(s.engine.document().ruler_edit(list).unwrap()).unwrap();
        s.sync_ruler_snapping();
    };
    let hover_at = |s: &mut UiSession<Recorder>, doc: Point| {
        let mut e = event(s, 1, PenPhase::Hover, 0.);
        e.device_id = 1;
        e.surface_position = on_surface(s, doc);
        e.timestamp_ns = 1_000_000;
        e.flags = layer_engine::SampleFlags::PRIMARY;
        s.cursor_input(Some(e));
    };
    let live_segments = |s: &UiSession<Recorder>| -> Vec<layer_render::CursorSegment> {
        let mut segs = Vec::new();
        s.append_ruler_overlay(&mut segs);
        segs.into_iter().filter(|seg| seg.marker == 0.).collect()
    };
    let assert_same_stripes = |a: &[layer_render::CursorSegment], b: &[layer_render::CursorSegment], label: &str| {
        assert_eq!(a.len(), b.len(), "{label}: segment count differs");
        for (sa, sb) in a.iter().zip(b) {
            assert!((sa.from[0] - sb.from[0]).hypot(sa.from[1] - sb.from[1]) < 1e-2, "{label}: from differs");
            assert!((sa.to[0] - sb.to[0]).hypot(sa.to[1] - sb.to[1]) < 1e-2, "{label}: to differs");
            let diff = (sa.distance - sb.distance).rem_euclid(6.);
            assert!(diff < 1e-2 || (6. - diff) < 1e-2, "{label}: distance differs ({} vs {})", sa.distance, sb.distance);
        }
    };

    let page = page_session().page_size();
    let persp_2pt = layer_core::Perspective::preset(layer_core::PerspectivePreset::TwoPoint, page, None);
    let persp_fe = persp_2pt.toggle_fisheye(page);
    let wall_ellipse = {
        let mut w = page_session();
        let mid = page_middle(&w);
        setup_perspective(&mut w, layer_core::PerspectivePreset::TwoPoint);
        pick_ruler(&mut w, RulerKind::Ellipse);
        w.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveFace { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
        w.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();
        guide_drag(&mut w, &[[mid.x - 60., mid.y + 80.], [mid.x + 60., mid.y + 180.]]);
        w.selected_ruler().unwrap().geometry
    };

    let guide_cases: Vec<(&str, layer_core::RulerGeometry, Point, Point)> = vec![
        ("straight", layer_core::RulerGeometry::Straight { start: Point { x: 100., y: 400. }, end: Point { x: 900., y: 400. }, parallel: false }, Point { x: 350., y: 404. }, Point { x: 460., y: 404. }),
        ("parallel", layer_core::RulerGeometry::Straight { start: Point { x: 100., y: 200. }, end: Point { x: 900., y: 200. }, parallel: true }, Point { x: 350., y: 480. }, Point { x: 470., y: 480. }),
        ("radial", layer_core::RulerGeometry::Radial { center: Point { x: 200., y: 400. } }, Point { x: 420., y: 400. }, Point { x: 540., y: 400. }),
        ("perspective", layer_core::RulerGeometry::Perspective(persp_2pt), Point { x: 420., y: 520. }, Point { x: 420., y: 440. }),
        ("fisheye", layer_core::RulerGeometry::Perspective(persp_fe), Point { x: 460., y: 440. }, Point { x: 460., y: 380. }),
        ("ellipse", layer_core::RulerGeometry::Ellipse { center: Point { x: 500., y: 400. }, axis_a: Point { x: 140., y: 0. }, axis_b: Point { x: 0., y: 90. }, rings: false, wall_center: None }, Point { x: 643., y: 400. }, Point { x: 600., y: 460. }),
        ("rings_flat", layer_core::RulerGeometry::Ellipse { center: Point { x: 500., y: 400. }, axis_a: Point { x: 120., y: 0. }, axis_b: Point { x: 0., y: 80. }, rings: true, wall_center: None }, Point { x: 680., y: 400. }, Point { x: 630., y: 490. }),
        ("rings_wall", wall_ellipse, Point { x: page.x * 0.5 + 80., y: page.y * 0.5 + 150. }, Point { x: page.x * 0.5 + 30., y: page.y * 0.5 + 170. }),
    ];

    for (name, geometry, at, move_to) in &guide_cases {
        for mode in ["raster_paint", "vector_pen", "vector_eraser"] {
            let mut s = page_session();
            if mode != "raster_paint" {
                layer(&mut s, LayerAction::NewVector);
            }
            put(&mut s, vec![layer_core::Ruler::new(layer_core::authored::PortableId::random(), *geometry)]);
            match mode {
                "raster_paint" => { invoke(&mut s, CommandId::Pen); }
                "vector_pen" => { s.select_brush(layer_core::DefaultBrushPreset::GPen as u32).unwrap(); }
                _ => {
                    invoke(&mut s, CommandId::Eraser);
                    invoke(&mut s, CommandId::EraseWholePaths);
                }
            }
            hover_at(&mut s, *at);
            let hover_snap = s.hover_ruler_constraint().unwrap_or_else(|| panic!("{name}/{mode}: expected hover snap"));
            let hover_segs = live_segments(&s);
            assert!(!hover_segs.is_empty(), "{name}/{mode}: expected striped hover");
            if *name == "straight" {
                assert_eq!(hover_segs.len(), 1, "no extra tick on single Straight");
            }
            assert!(hover_segs.iter().all(|seg| seg.marker == 0. && (6. ..12.).contains(&seg.distance)));

            let mut down = event(&s, 10, PenPhase::Down, 0.8);
            down.device_id = 1;
            down.surface_position = on_surface(&s, *at);
            down.timestamp_ns = 10_000_000;
            down.flags = layer_engine::SampleFlags::PRIMARY;
            s.pen(down);
            s.frame(12_000_000, 12_000_000).unwrap();
            let active_snap = s.active_ruler_constraint().unwrap_or_else(|| panic!("{name}/{mode}: expected active snap"));
            assert_eq!(hover_snap.clipped_lines(s.page_bounds(), s.ruler_unit()), active_snap.clipped_lines(s.page_bounds(), s.ruler_unit()), "{name}/{mode}: hover equals pen-down");
            let down_segs = live_segments(&s);
            assert_same_stripes(&hover_segs, &down_segs, &format!("{name}/{mode} down"));

            if !hover_snap.has_choices() {
                let mut mv = event(&s, 11, PenPhase::Move, 0.8);
                mv.device_id = 1;
                mv.surface_position = on_surface(&s, *move_to);
                mv.timestamp_ns = 20_000_000;
                mv.flags = layer_engine::SampleFlags::PRIMARY;
                s.pen(mv);
                s.frame(22_000_000, 22_000_000).unwrap();
                let moved_segs = live_segments(&s);
                assert_same_stripes(&down_segs, &moved_segs, &format!("{name}/{mode} still while drawing"));
            }

            if *name == "rings_flat" && mode == "raster_paint" {
                let len2 = |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);
                for w in hover_segs.windows(2) {
                    if len2(w[0].to, w[1].from) < 1e-2 {
                        let expected = 6. + (w[0].distance + len2(w[0].from, w[0].to)).rem_euclid(6.);
                        let diff = (expected - w[1].distance).rem_euclid(6.);
                        assert!(diff < 1e-2 || (6. - diff) < 1e-2, "ring stripe continuity broken");
                    }
                }
            }
            if *name == "perspective" && mode == "raster_paint" {
                let mut m1 = event(&s, 13, PenPhase::Move, 0.8);
                m1.device_id = 1;
                m1.surface_position = on_surface(&s, Point { x: at.x, y: at.y - 30. });
                m1.timestamp_ns = 20_000_000;
                m1.flags = layer_engine::SampleFlags::PRIMARY;
                s.pen(m1);
                s.frame(22_000_000, 22_000_000).unwrap();
                let resolved_segs = live_segments(&s);
                assert_eq!(resolved_segs.len(), 1, "resolved perspective shows only chosen striped line");
                let mut m2 = m1;
                m2.sequence = 14;
                m2.surface_position = on_surface(&s, Point { x: at.x, y: at.y - 90. });
                m2.timestamp_ns = 30_000_000;
                s.pen(m2);
                s.frame(32_000_000, 32_000_000).unwrap();
                assert_same_stripes(&resolved_segs, &live_segments(&s), "resolved perspective stays still");
            }

            let mut cancel = event(&s, 12, PenPhase::Cancel, 0.);
            cancel.device_id = 1;
            cancel.surface_position = on_surface(&s, *move_to);
            cancel.timestamp_ns = 30_000_000;
            s.pen(cancel);
        }
    }

    for (name, geometry, at, _) in &guide_cases {
        if matches!(*name, "ellipse" | "rings_flat" | "rings_wall" | "fisheye") { continue; }
        let mut s = page_session();
        put(&mut s, vec![layer_core::Ruler::new(layer_core::authored::PortableId::random(), *geometry)]);
        pick_figure(&mut s, FigureShape::Line, FigurePaint::Outline);
        hover_at(&mut s, *at);
        let hover_segs = live_segments(&s);
        assert!(!hover_segs.is_empty(), "{name}/line: expected hover");

        s.interaction.modifiers.shift = true;
        assert!(s.hover_ruler_constraint().is_none(), "{name}/line: Shift hides hover");
        assert!(live_segments(&s).is_empty(), "{name}/line: Shift hides striped overlay");
        shape_pen_at(&mut s, 2, PenPhase::Down, [at.x, at.y], 2_000_000);
        assert!(live_segments(&s).is_empty(), "{name}/line: Shift hides overlay at pen-down");
        shape_pen_at(&mut s, 3, PenPhase::Cancel, [at.x, at.y], 3_000_000);
        s.interaction.modifiers.shift = false;

        hover_at(&mut s, *at);
        let before = live_segments(&s);
        shape_pen_at(&mut s, 4, PenPhase::Down, [at.x, at.y], 4_000_000);
        let at_down = live_segments(&s);
        assert_same_stripes(&before, &at_down, &format!("{name}/line hover vs down"));
        shape_pen_at(&mut s, 5, PenPhase::Cancel, [at.x, at.y], 5_000_000);

        layer(&mut s, LayerAction::NewVector);
        pick_figure(&mut s, FigureShape::Path, FigurePaint::Outline);
        hover_at(&mut s, *at);
        let path_hover = s.hover_ruler_constraint().unwrap_or_else(|| panic!("{name}/path: expected hover"));
        s.interaction.modifiers.shift = true;
        assert!(s.hover_ruler_constraint().is_none(), "{name}/path: Shift hides hover before first anchor");
        s.interaction.modifiers.shift = false;

        shape_pen_at(&mut s, 10, PenPhase::Down, [at.x, at.y], 10_000_000);
        shape_pen_at(&mut s, 11, PenPhase::Up, [at.x, at.y], 11_000_000);
        let next = Point { x: at.x + 120., y: at.y + 40. };
        hover_at(&mut s, next);
        assert!(s.hover_ruler_constraint().is_some(), "{name}/path: hover shows line from placed anchor");
        s.interaction.modifiers.shift = true;
        assert!(s.hover_ruler_constraint().is_none(), "{name}/path: Shift hides hover while drafting");
        s.interaction.modifiers.shift = false;

        shape_pen_at(&mut s, 12, PenPhase::Down, [next.x, next.y], 12_000_000);
        shape_pen_at(&mut s, 13, PenPhase::Up, [next.x, next.y], 13_000_000);
        let anchor0 = if path_hover.is_perspective() { path_hover.origin } else { path_hover.project(*at) };
        hover_at(&mut s, anchor0);
        assert!(s.hover_ruler_constraint().is_none(), "{name}/path: closing path hides ruler preview");
        hover_at(&mut s, Point { x: -40., y: at.y });
        assert!(s.hover_ruler_constraint().is_none(), "{name}/path: outside page hides ruler preview");
    }

    let mut s = page_session();
    let straight_id = layer_core::authored::PortableId::random();
    let parallel_id = layer_core::authored::PortableId::random();
    let mut paused_parallel = layer_core::Ruler::new(
        parallel_id,
        layer_core::RulerGeometry::Straight { start: Point { x: 100., y: 200. }, end: Point { x: 900., y: 200. }, parallel: true },
    );
    put(&mut s, vec![
        paused_parallel,
        layer_core::Ruler::new(straight_id, layer_core::RulerGeometry::Straight { start: Point { x: 100., y: 400. }, end: Point { x: 900., y: 400. }, parallel: false }),
    ]);
    invoke(&mut s, CommandId::Pen);
    hover_at(&mut s, Point { x: 300., y: 403. });
    let near_hover = s.hover_ruler_constraint().unwrap();
    assert!((near_hover.origin.y - 400.).abs() < 1e-2, "near local Straight beats Parallel");
    hover_at(&mut s, Point { x: 300., y: 550. });
    let far_hover = s.hover_ruler_constraint().unwrap();
    assert!((far_hover.origin.y - 550.).abs() < 1e-2, "away from Straight uses Parallel");

    hover_at(&mut s, Point { x: -20., y: 550. });
    assert!(s.hover_ruler_constraint().is_none(), "outside page hides hover");

    paused_parallel.paused = true;
    put(&mut s, vec![paused_parallel]);
    hover_at(&mut s, Point { x: 300., y: 550. });
    assert!(s.hover_ruler_constraint().is_none(), "paused guide hides hover");

    put(&mut s, vec![layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::Radial { center: Point { x: 400., y: 400. } })]);
    hover_at(&mut s, Point { x: 402., y: 401. });
    assert!(live_segments(&s).is_empty(), "within 6px of Radial center hides preview");

    put(&mut s, vec![layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::Ellipse { center: Point { x: 400., y: 400. }, axis_a: Point { x: 120., y: 0. }, axis_b: Point { x: 0., y: 80. }, rings: true, wall_center: None })]);
    hover_at(&mut s, Point { x: 401., y: 401. });
    assert!(s.hover_ruler_constraint().is_none(), "inside Rings dead zone hides preview");

    let mut rect_s = page_session();
    setup_perspective(&mut rect_s, layer_core::PerspectivePreset::TwoPoint);
    pick_figure(&mut rect_s, FigureShape::Rectangle, FigurePaint::Outline);
    let p_rect = Point { x: 420., y: 620. };
    hover_at(&mut rect_s, p_rect);
    let hover_rect = live_segments(&rect_s);
    assert_eq!(hover_rect.len(), 3);
    shape_pen_at(&mut rect_s, 2, PenPhase::Down, [p_rect.x, p_rect.y], 2_000_000);
    let down_rect = live_segments(&rect_s);
    assert_same_stripes(&hover_rect, &down_rect, "rectangle perspective hover vs down");
    shape_pen_at(&mut rect_s, 3, PenPhase::Cancel, [p_rect.x, p_rect.y], 3_000_000);
}

#[test]
fn shift_refreshes_striped_preview_and_modifier_overlays_without_moving() {
    let hover_at = |s: &mut UiSession<Recorder>, doc: Point| {
        let mut e = event(s, 1, PenPhase::Hover, 0.);
        e.device_id = 1;
        e.surface_position = on_surface(s, doc);
        e.timestamp_ns = 1_000_000;
        e.flags = layer_engine::SampleFlags::PRIMARY;
        s.cursor_input(Some(e));
    };
    let live_count = |s: &UiSession<Recorder>| {
        let mut segs = Vec::new();
        s.append_ruler_overlay(&mut segs);
        segs.into_iter().filter(|seg| seg.marker == 0.).count()
    };

    let mut s = page_session();
    let parallel = layer_core::Ruler::new(
        layer_core::authored::PortableId::random(),
        layer_core::RulerGeometry::Straight { start: Point { x: 100., y: 200. }, end: Point { x: 900., y: 200. }, parallel: true },
    );
    s.layer_edit(s.engine.document().ruler_edit(vec![parallel]).unwrap()).unwrap();
    s.sync_ruler_snapping();

    pick_figure(&mut s, FigureShape::Line, FigurePaint::Outline);
    hover_at(&mut s, Point { x: 350., y: 480. });
    assert!(s.layer_interaction.path.is_empty());
    assert_eq!(live_count(&s), 1);
    assert!(key(&mut s, "Shift_L", true, false, false).change.canvas_wake);
    assert_eq!(live_count(&s), 0);
    assert!(key(&mut s, "Shift_L", false, false, false).change.canvas_wake);
    assert_eq!(live_count(&s), 1);

    layer(&mut s, LayerAction::NewVector);
    pick_figure(&mut s, FigureShape::Path, FigurePaint::Outline);
    hover_at(&mut s, Point { x: 350., y: 480. });
    assert!(s.layer_interaction.path.is_empty());
    assert_eq!(live_count(&s), 1);
    assert!(key(&mut s, "Shift_L", true, false, false).change.canvas_wake);
    assert_eq!(live_count(&s), 0);
    assert!(key(&mut s, "Shift_L", false, false, false).change.canvas_wake);
    assert_eq!(live_count(&s), 1);

    shape_pen_at(&mut s, 10, PenPhase::Down, [350., 480.], 10_000_000);
    shape_pen_at(&mut s, 11, PenPhase::Up, [350., 480.], 11_000_000);
    hover_at(&mut s, Point { x: 520., y: 515. });
    assert!(s.layer_interaction.path.is_empty());
    assert_eq!(live_count(&s), 1);
    let mut path_before = Vec::new();
    s.append_vector_path_overlay(&mut path_before);
    assert!(key(&mut s, "Shift_L", true, false, false).change.canvas_wake);
    assert_eq!(live_count(&s), 0);
    let mut path_shifted = Vec::new();
    s.append_vector_path_overlay(&mut path_shifted);
    assert_ne!(path_before, path_shifted);
    assert!(key(&mut s, "Shift_L", false, false, false).change.canvas_wake);
    assert_eq!(live_count(&s), 1);
    s.finish_vector_path(false).unwrap();

    s.layer_edit(s.engine.document().ruler_edit(Vec::new()).unwrap()).unwrap();
    s.sync_ruler_snapping();
    pick_figure(&mut s, FigureShape::Line, FigurePaint::Outline);
    hover_at(&mut s, Point { x: 350., y: 480. });
    assert!(!key(&mut s, "Shift_L", true, false, false).change.canvas_wake);
    assert!(!key(&mut s, "Shift_L", false, false, false).change.canvas_wake);

    invoke(&mut s, CommandId::Zoom);
    assert_eq!(s.canvas_system_cursor(), crate::CanvasSystemCursor::ZoomIn);
    assert!(key(&mut s, "Alt_L", true, false, false).change.canvas_wake);
    assert_eq!(s.canvas_system_cursor(), crate::CanvasSystemCursor::ZoomOut);
    assert!(key(&mut s, "Alt_L", false, false, false).change.canvas_wake);
    assert_eq!(s.canvas_system_cursor(), crate::CanvasSystemCursor::ZoomIn);
}

#[test]
fn remembered_parallel_and_rings_switches_follow_selected_ruler_undo_redo_and_save() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Straight);
    guide_drag(&mut s, &[[100., 200.], [300., 200.]]);
    let g1 = s.selected_ruler().unwrap();
    assert!(!g1.geometry.is_parallel());
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    assert!(s.selected_ruler().unwrap().geometry.is_parallel());
    assert!(s.editing_state().tool_slots.ruler_parallel);
    invoke(&mut s, CommandId::Undo);
    assert!(!s.selected_ruler().unwrap().geometry.is_parallel());
    key(&mut s, "Escape", true, false, false);
    assert!(s.selected_ruler().is_none());
    assert!(!s.repeat_on(RulerKind::Straight));
    assert!(!s.editing_state().tool_slots.ruler_parallel);
    guide_drag(&mut s, &[[100., 350.], [300., 350.]]);
    let g2 = s.selected_ruler().unwrap();
    assert!(!g2.geometry.is_parallel());

    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    assert!(s.selected_ruler().unwrap().geometry.is_parallel());
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: g1.id } }).unwrap();
    key(&mut s, "Escape", true, false, false);
    assert!(!s.repeat_on(RulerKind::Straight));
    assert!(!s.editing_state().tool_slots.ruler_parallel);
    guide_drag(&mut s, &[[100., 500.], [300., 500.]]);
    assert!(!s.selected_ruler().unwrap().geometry.is_parallel());

    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: g2.id } }).unwrap();
    key(&mut s, "Escape", true, false, false);
    assert!(s.repeat_on(RulerKind::Straight));
    assert!(s.editing_state().tool_slots.ruler_parallel);
    guide_drag(&mut s, &[[100., 650.], [300., 650.]]);
    assert!(s.selected_ruler().unwrap().geometry.is_parallel());

    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    invoke(&mut s, CommandId::Undo);
    invoke(&mut s, CommandId::Redo);
    key(&mut s, "Escape", true, false, false);
    assert!(!s.repeat_on(RulerKind::Straight));
    assert!(!s.editing_state().tool_slots.ruler_parallel);
    guide_drag(&mut s, &[[100., 760.], [300., 760.]]);
    assert!(!s.selected_ruler().unwrap().geometry.is_parallel());

    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Ellipse);
    guide_drag(&mut s, &[[650., 200.], [770., 280.]]);
    let e1 = s.selected_ruler().unwrap();
    assert_eq!(e1.geometry.kind(), RulerKind::Ellipse);
    assert!(!e1.geometry.ellipse_rings());
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();
    assert!(s.selected_ruler().unwrap().geometry.ellipse_rings());
    invoke(&mut s, CommandId::Undo);
    assert!(!s.selected_ruler().unwrap().geometry.ellipse_rings());
    key(&mut s, "Escape", true, false, false);
    assert!(s.selected_ruler().is_none());
    assert!(!s.repeat_on(RulerKind::Ellipse));
    guide_drag(&mut s, &[[650., 360.], [770., 440.]]);
    let e2 = s.selected_ruler().unwrap();
    assert!(!e2.geometry.ellipse_rings());

    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();
    assert!(s.selected_ruler().unwrap().geometry.ellipse_rings());
    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: e1.id } }).unwrap();
    key(&mut s, "Escape", true, false, false);
    assert!(!s.repeat_on(RulerKind::Ellipse));
    guide_drag(&mut s, &[[650., 520.], [770., 600.]]);
    assert!(!s.selected_ruler().unwrap().geometry.ellipse_rings());

    s.dispatch(UiAction::Ruler { action: RulerAction::Select { guide: e2.id } }).unwrap();
    key(&mut s, "Escape", true, false, false);
    assert!(s.repeat_on(RulerKind::Ellipse));
    guide_drag(&mut s, &[[650., 680.], [770., 760.]]);
    assert!(s.selected_ruler().unwrap().geometry.ellipse_rings());
}

#[test]
fn first_entry_to_ruler_tool_via_command_selects_existing_parallel_guide() {
    let mut s = page_session();
    let parallel = layer_core::Ruler::new(
        layer_core::authored::PortableId::random(),
        layer_core::RulerGeometry::Straight { start: Point { x: 100., y: 260. }, end: Point { x: 860., y: 260. }, parallel: true },
    );
    s.layer_edit(s.engine.document().ruler_edit(vec![parallel]).unwrap()).unwrap();
    assert!(s.selected_ruler().is_none());
    assert!(!s.repeat_on(RulerKind::Straight));

    invoke(&mut s, CommandId::Ruler);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Ruler { kind: RulerKind::Straight });
    assert_eq!(s.selected_ruler().map(|r| r.id), Some(parallel.id));
    assert!(s.repeat_on(RulerKind::Straight));
    assert!(s.editing_state().tool_slots.ruler_parallel);
    let parallel_selected = s.state.tool_extra.iter().find_map(|o| match o {
        ToolOption::Checklist { id: "straight-parallel", items, .. } => items.first().map(|i| i.selected),
        _ => None,
    });
    assert_eq!(parallel_selected, Some(true));
}

#[test]
fn dragging_new_repeating_ruler_hides_old_faint_lines_during_drag() {
    let faint_segments = |s: &UiSession<Recorder>| -> Vec<layer_render::CursorSegment> {
        let mut segs = Vec::new();
        s.append_ruler_overlay(&mut segs);
        segs.into_iter().filter(|seg| seg.marker < 0. && (seg.distance as u32 & 63) < 40).collect()
    };

    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Straight);
    s.dispatch(UiAction::Ruler { action: RulerAction::ToggleParallel }).unwrap();
    guide_drag(&mut s, &[[100., 200.], [900., 200.]]);
    let guide_a = s.selected_ruler().unwrap();
    let before_faint = faint_segments(&s);
    assert!(!before_faint.is_empty());
    assert!(before_faint.iter().all(|seg| (seg.from[1] - seg.to[1]).abs() < 1e-2));

    shape_pen_at(&mut s, 1, PenPhase::Down, [600., 300.], 1_000_000);
    shape_pen_at(&mut s, 2, PenPhase::Move, [600., 540.], 2_000_000);
    assert!(!s.guide_works(&guide_a));
    let during_faint = faint_segments(&s);
    assert!(!during_faint.is_empty());
    assert!(during_faint.iter().all(|seg| (seg.from[0] - seg.to[0]).abs() < 1e-2));
    shape_pen_at(&mut s, 3, PenPhase::Cancel, [600., 540.], 3_000_000);
    assert!(s.guide_works(&guide_a));
    let restored_faint = faint_segments(&s);
    assert!(!restored_faint.is_empty());
    assert!(restored_faint.iter().all(|seg| (seg.from[1] - seg.to[1]).abs() < 1e-2));

    let mut e = page_session();
    pick_ruler(&mut e, RulerKind::Ellipse);
    e.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();
    guide_drag(&mut e, &[[200., 200.], [320., 320.]]);
    let rings_a = e.selected_ruler().unwrap();
    assert!(!faint_segments(&e).is_empty());
    shape_pen_at(&mut e, 1, PenPhase::Down, [660., 560.], 1_000_000);
    shape_pen_at(&mut e, 2, PenPhase::Move, [780., 680.], 2_000_000);
    assert!(!e.guide_works(&rings_a));
    let drag_faint = faint_segments(&e);
    assert!(!drag_faint.is_empty());
    let mut single_b = page_session();
    pick_ruler(&mut single_b, RulerKind::Ellipse);
    single_b.dispatch(UiAction::Ruler { action: RulerAction::ToggleEllipseRings }).unwrap();
    shape_pen_at(&mut single_b, 1, PenPhase::Down, [660., 560.], 1_000_000);
    shape_pen_at(&mut single_b, 2, PenPhase::Move, [780., 680.], 2_000_000);
    assert_eq!(drag_faint, faint_segments(&single_b));
    shape_pen_at(&mut e, 3, PenPhase::Cancel, [780., 680.], 3_000_000);
    assert!(e.guide_works(&rings_a));
}

#[test]
fn perspective_shape_hover_hides_extra_vanishing_points_in_auto_and_locked_face() {
    let hover_at = |s: &mut UiSession<Recorder>, doc: Point| {
        let mut e = event(s, 1, PenPhase::Hover, 0.);
        e.device_id = 1;
        e.surface_position = on_surface(s, doc);
        e.timestamp_ns = 1_000_000;
        e.flags = layer_engine::SampleFlags::PRIMARY;
        s.cursor_input(Some(e));
    };
    let live_segments = |s: &UiSession<Recorder>| -> Vec<layer_render::CursorSegment> {
        let mut segs = Vec::new();
        s.append_ruler_overlay(&mut segs);
        segs.into_iter().filter(|seg| seg.marker == 0.).collect()
    };

    let mut s = page_session();
    let mut guide = setup_perspective(&mut s, layer_core::PerspectivePreset::TwoPoint);
    let id = s.selected_ruler().unwrap().id;
    guide.extra[0] = Some(Point { x: 850., y: 120. });
    s.put_ruler(layer_core::Ruler::new(id, layer_core::RulerGeometry::Perspective(guide))).unwrap();

    let at = Point { x: 420., y: 620. };
    invoke(&mut s, CommandId::Pen);
    hover_at(&mut s, at);
    assert_eq!(live_segments(&s).len(), 4);

    pick_figure(&mut s, FigureShape::Rectangle, FigurePaint::Outline);
    for (face, expected) in [
        (None, 3usize),
        (Some(layer_core::PerspectiveFace::Floor), 2),
        (Some(layer_core::PerspectiveFace::Left), 2),
    ] {
        s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveFace { face } }).unwrap();
        hover_at(&mut s, at);
        let hover = live_segments(&s);
        assert_eq!(hover.len(), expected, "face={face:?}");
        shape_pen_at(&mut s, 2, PenPhase::Down, [at.x, at.y], 2_000_000);
        let down = live_segments(&s);
        assert_eq!(hover, down, "face={face:?}: hover equals pen-down");
        shape_pen_at(&mut s, 3, PenPhase::Cancel, [at.x, at.y], 3_000_000);
    }
}
