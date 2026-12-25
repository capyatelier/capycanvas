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
    s.rulers.selected = Some(first.id);
    pick_ruler(&mut s, RulerKind::Symmetry);
    assert_eq!(s.rulers.selected, Some(first.id), "else the one selected last");
    assert!(guides(&s).iter().all(|g| g.paused), "selecting never resumes");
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
        layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::Straight { start: Point { x: ax, y: ay }, end: Point { x: bx, y: by } })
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
        start: Point { x: 20., y: middle.y }, end: Point { x: 500., y: middle.y },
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
    pick_ruler(&mut s, RulerKind::Parallel);
    assert!(s.selected_ruler().is_none() && !s.command(CommandId::DeleteRuler).enabled, "another row lets go of it");
}

#[test]
fn a_press_takes_the_nearer_handle_and_only_the_line_that_shows() {
    let mut s = page_session();
    pick_ruler(&mut s, RulerKind::Symmetry);
    let middle = page_middle(&s);
    let reach = s.ruler_reach();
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
    assert_eq!(items.iter().map(|i| i.label.as_ref()).collect::<Vec<_>>(), ["Radial", "Radial 2"]);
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
        (LayerCanvasTool::Region { fill: true, source: RegionSource::Auto }, &off),
        (LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear }, &off),
    ] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool } }).unwrap();
        assert_eq!(&lines(&s), colored, "{tool:?}");
    }
    for (command, colored) in [(CommandId::Eraser, &working), (CommandId::Clone, &off), (CommandId::Liquify, &off), (CommandId::Brush, &working)] {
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
            let lines = crate::session::rulers::guide_lines(geometry, layer_core::Rect { min: Point::default(), max: Point { x: 200., y: 160. } }, 1.5);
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
    assert_eq!(ids(&s), ["ruler_sections", "ruler_angle"]);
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
        (RulerKind::Straight, Some("Straighten"), vec!["Pause guide", "Show guides"]),
        (RulerKind::Parallel, None, vec!["Pause guide", "Show guides"]),
        (RulerKind::Radial, None, vec!["Pause guide", "Center on page", "Show guides"]),
        (RulerKind::Symmetry, Some("Mirror ×2"), vec!["Pause guide", "Center on page", "Show guides"]),
    ] {
        pick_ruler(&mut s, kind);
        if kind != RulerKind::Symmetry { guide_drag(&mut s, &[[30., 40.], [90., 160.]]); }
        let bar = s.state.canvas_bar.clone().unwrap();
        let labels: Vec<_> = bar.items.iter().map(|i| i.label.as_ref()).filter(|l| !l.is_empty()).collect();
        assert_eq!(labels, own.into_iter().collect::<Vec<_>>(), "{kind:?}");
        assert_eq!(more(&s)[..rest.len()], rest, "{kind:?}");
        let angle = CanvasBarEditorGroup::for_bar_kind(CanvasBarKind::Guide)[0];
        assert_eq!(angle.offered_in(&s.state), kind != RulerKind::Radial, "{kind:?}");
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
        for kind in [RulerKind::Straight, RulerKind::Parallel, RulerKind::Radial, RulerKind::Symmetry] {
            pick_ruler(&mut s, kind);
            if kind != RulerKind::Symmetry { guide_drag(&mut s, &[[30., 40.], [90., 160.]]); }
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
    s.state.settings.finger_drawing = FingerDrawing::Off;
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
    let row = |s: &UiSession<Recorder>| s.phone_menu().unwrap().list.sections.concat().into_iter().find(|i| i.label == "Fill, Shape & Ruler");
    for (preset, offered) in [(WorkspacePreset::Painter, true), (WorkspacePreset::Illustrator, true), (WorkspacePreset::Photographer, false)] {
        let mut s = phone_session_for(Platform::Android, preset, [390, 844]);
        let Some(item) = row(&s) else { assert!(!offered, "{preset:?}"); continue };
        assert!(offered, "{preset:?}");
        s.dispatch(item.action.unwrap()).unwrap();
        let drawer = s.state.customization.drawer.clone().unwrap();
        assert_eq!(drawer.picker, Some(DrawerPicker::FillAndShape), "{preset:?}");
        s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectDrawerPickerSet { key: DrawerPickerSetKey::Slot { slot: ToolSlotId::Ruler } } }).unwrap();
        let picker = s.state.brush_settings.as_ref().unwrap().drawer_picker.clone().unwrap();
        let symmetry = picker.rows.iter().find(|row| row.item.label.as_ref() == "Symmetry").unwrap();
        s.dispatch(symmetry.item.action.clone()).unwrap();
        assert_eq!(s.selected_ruler().map(|r| r.geometry.kind()), Some(RulerKind::Symmetry), "{preset:?}");
        assert_eq!(shown_picker(&s).unwrap().3, ["Straight", "Parallel", "Radial", "Symmetry"], "{preset:?} keeps the picker open");
    }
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
