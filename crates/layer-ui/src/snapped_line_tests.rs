mod snapped_line_checks {
    use super::*;

    const CENTER: f32 = 500.;
    const RADIUS: f32 = 200.;

    fn on_disc(degrees: f32, away: f32) -> [f32; 2] {
        let angle = degrees.to_radians();
        [CENTER + (RADIUS + away) * angle.cos(), CENTER + (RADIUS + away) * angle.sin()]
    }
    fn from_edge(point: &Point) -> f32 { ((point.x - CENTER).hypot(point.y - CENTER) - RADIUS).abs() }
    fn disc_colors(strip: &layer_render::EdgeStrip) -> Vec<[f32; 4]> {
        let side = strip.side as i32;
        strip.rows.iter().flat_map(|&[x, y, nx, ny]| (-side..=side).map(move |column| {
            let away = column as f32 * strip.spacing;
            let inside = (RADIUS + 0.5 - (x + nx * away - CENTER).hypot(y + ny * away - CENTER)).clamp(0., 1.);
            [30. + 45. * inside, -10. + 35. * inside, 20. - 50. * inside, 100.]
        })).collect()
    }
    fn answer(s: &mut UiSession<Recorder>) -> Option<layer_render::EdgeStrip> {
        let request = std::mem::take(&mut s.engine.backend_mut().strip_requests).pop()?;
        s.engine.backend_mut().region_output = Some(layer_render::RegionOutput::EdgeStrip { request_id: request.request_id, colors: disc_colors(&request.strip) });
        frame(s);
        Some(request.strip)
    }
    fn answer_all(s: &mut UiSession<Recorder>) -> Vec<layer_render::EdgeStrip> {
        let strips: Vec<_> = std::iter::from_fn(|| answer(s)).take(100).collect();
        assert!(strips.len() < 100, "requests never end");
        assert!(!s.region_tools.busy());
        strips
    }
    fn frame(s: &mut UiSession<Recorder>) {
        s.frame(1, 1).unwrap();
        assert!(s.state.host_error.is_none(), "{:?}", s.state.host_error);
    }
    fn hover(s: &mut UiSession<Recorder>, at: [f32; 2]) {
        let mut hover = event(s, 1, PenPhase::Hover, 0.);
        hover.surface_position = on_surface(s, Point { x: at[0], y: at[1] });
        s.cursor_input(Some(hover));
        frame(s);
    }
    fn send(s: &mut UiSession<Recorder>, phase: PenPhase, at: [f32; 2]) {
        pen_at(s, 1, phase, at);
        frame(s);
    }
    fn click(s: &mut UiSession<Recorder>, at: [f32; 2]) {
        send(s, PenPhase::Down, at);
        send(s, PenPhase::Up, at);
    }
    fn snapping(platform: Platform, tool: CommandId) -> UiSession<Recorder> {
        let mut s = session(platform);
        invoke(&mut s, tool);
        assert!(!s.command(CommandId::SelectionSnap).selected, "off at first");
        invoke(&mut s, CommandId::SelectionSnap);
        assert!(s.command(CommandId::SelectionSnap).selected);
        s
    }
    fn selection(s: &UiSession<Recorder>) -> Option<Vec<Point>> {
        s.engine.document().working.selection.as_ref().map(|selection| selection.contours()[0].to_vec())
    }
    fn selected(s: &UiSession<Recorder>) -> bool { s.engine.document().working.selection.is_some() }
    fn placed(s: &UiSession<Recorder>) -> Vec<Point> { s.region_tools.lines.open().unwrap().outline(&[], None) }
    fn click_ring(s: &mut UiSession<Recorder>, away: f32) {
        for step in 0..10 { click(s, on_disc(step as f32 * 36., away)); }
    }
    fn hand(from: f32, to: f32) -> Vec<[f32; 2]> {
        (0..=120).map(|step| on_disc(from + (to - from) * step as f32 / 120., 4. * (step as f32 / 9.).sin())).collect()
    }

    #[test]
    fn hovering_draws_the_edge_between_the_last_point_and_the_pointer_whatever_the_way_there() {
        let route = |way: &[[f32; 2]]| {
            let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
            click(&mut s, on_disc(0., 3.));
            answer_all(&mut s);
            let start = s.layer_interaction.path[0];
            for &at in way {
                hover(&mut s, at);
                let strips = answer_all(&mut s);
                assert_eq!(strips.len(), 1, "one line for one place of the pointer");
                let (first, last) = (strips[0].rows[0], strips[0].rows[strips[0].rows.len() - 1]);
                assert_eq!([first[0], first[1]], [start.x, start.y], "every line starts at the last point");
                assert!((last[0] - at[0]).hypot(last[1] - at[1]) < 0.01, "and ends at the pointer");
                let normals = strips[0].rows.iter().map(|row| [row[2], row[3]]);
                assert!(normals.clone().all(|normal| (normal[0] - first[2]).hypot(normal[1] - first[3]) < 1e-3), "it searches along the straight line");
            }
            s.selection_outline()
        };
        let end = on_disc(35., 0.);
        let direct = route(&[end]);
        assert!(direct.iter().filter(|point| from_edge(point) < 1.5).count() > direct.len() * 9 / 10);
        assert_eq!(direct, route(&[on_disc(20., 90.), on_disc(200., 0.), [900., 100.], on_disc(34., -40.), end]));
    }

    #[test]
    fn the_straight_line_shows_until_the_first_answer_and_the_line_always_reaches_the_pointer() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        click(&mut s, on_disc(0., 0.));
        answer_all(&mut s);
        let start = s.layer_interaction.path[0];
        let reaches = |s: &UiSession<Recorder>, [x, y]: [f32; 2]| s.selection_outline().last().is_some_and(|end| (end.x - x).hypot(end.y - y) < 0.01);
        let first = on_disc(40., 0.);
        hover(&mut s, first);
        let outline = s.selection_outline();
        assert_eq!(outline.len(), 2);
        assert_eq!(outline[0], start);
        assert!(reaches(&s, first));
        for step in 1..5 {
            let at = on_disc(40. + step as f32, 0.);
            hover(&mut s, at);
            assert!(reaches(&s, at));
            assert!(s.engine.backend().strip_requests.len() <= 1, "one request at a time");
        }
        answer(&mut s);
        let newest = &s.engine.backend().strip_requests[0].strip;
        let last = newest.rows[newest.rows.len() - 1];
        let [x, y] = on_disc(44., 0.);
        assert!((last[0] - x).hypot(last[1] - y) < 0.01, "the newest place of the pointer is next");
        assert!(s.selection_outline().len() > 20, "the last answer stays while the pointer is near it");
        assert!(reaches(&s, [x, y]));
    }

    #[test]
    fn a_line_for_another_place_is_never_reused() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        click(&mut s, on_disc(0., 0.));
        answer_all(&mut s);
        hover(&mut s, on_disc(120., 0.));
        answer_all(&mut s);
        let start = s.layer_interaction.path[0];
        let near = on_disc(10., 0.);
        hover(&mut s, near);
        assert!(s.selection_outline().iter().all(|point| (point.x - start.x).hypot(point.y - start.y) < 60.), "no way round by the old pointer");
        click(&mut s, near);
        assert_eq!(placed(&s).len(), 2, "straight until its own answer");
        for degrees in [120., 240.] { click(&mut s, on_disc(degrees, 0.)); }
        answer_all(&mut s);
        hover(&mut s, on_disc(200., 0.));
        answer_all(&mut s);
        let corners = placed(&s).len();
        s.selection_key("enter").unwrap();
        assert_eq!(s.region_tools.lines.waiting_outlines().next().unwrap().0.len(), corners);
    }

    #[test]
    fn a_preview_the_pointer_has_left_is_dropped() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        click(&mut s, [60., 60.]);
        answer_all(&mut s);
        hover(&mut s, [160., 60.]);
        answer_all(&mut s);
        hover(&mut s, [160., 160.]);
        assert_eq!(s.selection_outline().len(), 2, "straight to the pointer, not by the old place");
    }

    #[test]
    fn placed_points_snap_once_and_are_shared_by_both_lines() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        for degrees in [0., 30., 60.] { click(&mut s, on_disc(degrees, 5.)); }
        let mut strips = answer_all(&mut s);
        strips.retain(|strip| strip.rows.len() != strip.columns() as usize);
        let points = s.layer_interaction.path.clone();
        assert!(points.iter().all(|point| from_edge(point) < 1.6), "{points:?}");
        let ends: Vec<_> = strips.iter().map(|strip| [strip.rows[0], strip.rows[strip.rows.len() - 1]].map(|row| Point { x: row[0], y: row[1] })).collect();
        for pair in points.windows(2) {
            assert!(ends.iter().any(|[from, to]| *from == pair[0] && (to.x - pair[1].x).hypot(to.y - pair[1].y) < 0.01));
        }
        let outline = placed(&s);
        assert!(points.iter().all(|point| outline.iter().any(|at| (at.x - point.x).hypot(at.y - point.y) < 0.01)));
        hover(&mut s, on_disc(90., 0.));
        answer_all(&mut s);
        assert_eq!(s.layer_interaction.path, points);
        assert_eq!(placed(&s), outline, "placed lines stay as they are");
        assert!(s.selection_outline().starts_with(&outline));
    }

    #[test]
    fn removing_a_point_takes_its_line_and_leaves_the_others() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        for degrees in [0., 70.] { click(&mut s, on_disc(degrees, 0.)); }
        answer_all(&mut s);
        let before = placed(&s);
        let points = s.layer_interaction.path.clone();
        click(&mut s, on_disc(150., 0.));
        s.selection_key("backspace").unwrap();
        frame(&mut s);
        answer_all(&mut s);
        assert_eq!(s.layer_interaction.path, points);
        assert_eq!(placed(&s), before);
        click(&mut s, on_disc(150., 0.));
        answer_all(&mut s);
        assert_eq!(s.layer_interaction.path.len(), 3);
        invoke(&mut s, CommandId::RemoveSelectionPoint);
        s.selection_key("delete").unwrap();
        s.selection_key("backspace").unwrap();
        frame(&mut s);
        assert!(no_lines(&s) && s.selection_outline().is_empty());
        assert!(!s.region_tools.busy());
    }

    #[test]
    fn closing_waits_for_every_line_and_makes_one_selection() {
        for enter in [false, true] {
            let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
            click_ring(&mut s, 4.);
            if enter { s.selection_key("enter").unwrap(); } else { click(&mut s, on_disc(0., 4.)); }
            frame(&mut s);
            assert!(s.layer_interaction.path.is_empty());
            assert!(!selected(&s), "the selection waits for its lines");
            assert!(s.region_tools.publishing_edit());
            assert_eq!(s.stroke_lifecycle(), StrokeLifecycle::Committing);
            let mut overlay = Vec::new();
            s.append_layer_overlay(&mut overlay);
            assert!(overlay.len() >= 10, "the finished line shows while it waits");
            answer_all(&mut s);
            let outline = selection(&s).unwrap();
            assert!(outline.iter().filter(|point| from_edge(point) < 1.6).count() > outline.len() * 95 / 100);
            for degrees in (0..360).step_by(15) {
                let [x, y] = on_disc(degrees as f32, 0.);
                assert!(outline.iter().any(|point| (point.x - x).hypot(point.y - y) < 3.), "the edge at {degrees} degrees");
            }
            assert!(!s.region_tools.publishing_edit());
            invoke(&mut s, CommandId::Undo);
            assert!(!selected(&s), "one history step");
        }
    }

    fn no_lines(s: &UiSession<Recorder>) -> bool { s.region_tools.lines.open().is_none() && !s.region_tools.lines.waiting() }
    fn escape(s: &mut UiSession<Recorder>) {
        s.input(UiInput::Key { key: "Escape".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
        frame(s);
    }
    fn land(s: &mut UiSession<Recorder>) -> bool {
        if answer(s).is_some() { return true; }
        let refining = s.region_tools.requesting().then(|| s.engine.backend().region_requests.last().unwrap().request_id);
        s.engine.backend_mut().region_reply = refining.map(|request_id| layer_render::RegionResult {
            next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None, request_id, tonal_sample: None,
            pixels: Arc::new(layer_core::SelectionPixels::bytes([8, 1], [0, 0, 8, 1], vec![0xffffffff; 2]).unwrap()),
            placement: layer_core::Affine::IDENTITY,
        });
        frame(s);
        refining.is_some() || s.region_tools.publishing_edit() || !s.deferred_edits.is_empty()
    }
    fn land_all(s: &mut UiSession<Recorder>) -> usize {
        let steps = (0..100).take_while(|_| land(s)).count();
        assert!(steps < 100, "the lines never land");
        steps
    }
    fn close(s: &mut UiSession<Recorder>, tool: CommandId) {
        if tool == CommandId::PolygonSelect {
            for degrees in [0., 120., 240., 0.] { click(s, on_disc(degrees, 0.)); }
        } else {
            let hand = hand(0., 300.);
            send(s, PenPhase::Down, hand[0]);
            for &at in &hand[1..] { pen_at(s, 1, PenPhase::Move, at); }
            send(s, PenPhase::Up, hand[hand.len() - 1]);
        }
        assert!(s.region_tools.lines.waiting());
    }

    #[test]
    fn later_commands_never_lose_a_closed_lasso() {
        let started = |tool, mode| {
            let mut s = snapping(Platform::Gtk, tool);
            invoke(&mut s, mode);
            close(&mut s, tool);
            s
        };
        for tool in [CommandId::PolygonSelect, CommandId::Lasso] {
            for mode in [CommandId::SelectionNew, CommandId::SelectionAdd] {
                let steps = land_all(&mut started(tool, mode));
                assert!(steps >= 2);
                for later in [
                    CommandId::Undo, CommandId::SelectionAdd, CommandId::SelectionSubtract, CommandId::SelectionSnap,
                    CommandId::SelectionEditing, CommandId::QuickMask, CommandId::Brush, CommandId::Deselect,
                ] {
                    for ready in [0, steps / 2, steps - 1] {
                        let mut s = started(tool, mode);
                        for _ in 0..ready { land(&mut s); }
                        let landed = !s.region_tools.publishing_edit();
                        invoke(&mut s, later);
                        land_all(&mut s);
                        let case = format!("{tool:?} {mode:?}, {later:?} after {ready} of {steps} steps, landed {landed}");
                        let history = (s.engine.undo_len(), s.engine.redo_len());
                        match later {
                            CommandId::Undo => assert_eq!(history, (0, 1), "{case}"),
                            CommandId::Deselect => assert_eq!((history, !selected(&s)), ((2, 0), true), "{case}"),
                            _ => assert_eq!((history, selected(&s)), ((1, 0), true), "{case}"),
                        }
                        if !landed && mode == CommandId::SelectionAdd {
                            assert_eq!(s.engine.backend().region_requests.last().unwrap().selection.as_ref().unwrap().mode, layer_core::SelectionMode::Add, "{case}");
                        }
                        match later {
                            CommandId::SelectionSnap => assert!(!s.command(CommandId::SelectionSnap).selected, "{case}"),
                            CommandId::Brush => assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint, "{case}"),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn escape_drops_the_newest_line_only() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::SelectionAdd);
        for _ in 0..2 { close(&mut s, CommandId::PolygonSelect); }
        click(&mut s, on_disc(30., 0.));
        for waiting in [2, 1] {
            escape(&mut s);
            assert!(s.layer_interaction.path.is_empty());
            assert_eq!(s.region_tools.lines.waiting_outlines().count(), waiting);
        }
        land_all(&mut s);
        assert_eq!(s.engine.undo_len(), 1);
        for ready in 0..8 {
            close(&mut s, CommandId::PolygonSelect);
            for _ in 0..ready { land(&mut s); }
            if !s.region_tools.lines.waiting() { break; }
            escape(&mut s);
            land_all(&mut s);
            assert_eq!(s.engine.undo_len(), 1, "after {ready} steps");
        }
    }

    #[test]
    fn hovering_over_the_next_line_never_holds_up_a_closed_one() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        close(&mut s, CommandId::PolygonSelect);
        click(&mut s, on_disc(180., 0.));
        for step in 0..40 {
            hover(&mut s, on_disc(182. + step as f32, 0.));
            land(&mut s);
        }
        assert!(selected(&s));
        assert_eq!((s.engine.undo_len(), s.layer_interaction.path.len()), (1, 1));
    }

    #[test]
    fn leaving_the_window_keeps_a_closed_lasso_and_losing_the_renderer_drops_it() {
        for mode in [CommandId::SelectionNew, CommandId::SelectionAdd] {
            for ready in 0..3 {
                for suspended in [false, true] {
                    let mut s = snapping(Platform::Gtk, CommandId::Lasso);
                    invoke(&mut s, mode);
                    close(&mut s, CommandId::Lasso);
                    for _ in 0..ready { land(&mut s); }
                    if suspended {
                        s.suspend_renderer().unwrap();
                        assert!(no_lines(&s) && !s.region_tools.publishing_edit());
                    } else {
                        s.input(UiInput::Blur).unwrap();
                        land_all(&mut s);
                        assert!(selected(&s), "{mode:?} after {ready} steps");
                    }
                }
            }
        }
    }

    #[test]
    fn an_undo_meant_for_a_lasso_that_changed_nothing_is_spent() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::SelectAll);
        invoke(&mut s, CommandId::Deselect);
        let depth = s.engine.undo_len();
        assert!(depth > 0);
        close(&mut s, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::Undo);
        escape(&mut s);
        land_all(&mut s);
        assert_eq!((s.engine.undo_len(), s.engine.redo_len()), (depth, 0), "taken back with Escape");
        for setting in [CommandId::SelectionEditing, CommandId::SelectionAntialias, CommandId::SelectionConstrainAngles] {
            for x in [20., 40., 60.] { click(&mut s, [x, 20.]); }
            s.selection_key("enter").unwrap();
            assert!(s.region_tools.lines.waiting());
            invoke(&mut s, setting);
            invoke(&mut s, CommandId::Undo);
            land_all(&mut s);
            assert_eq!((s.engine.undo_len(), s.engine.redo_len()), (depth, 0), "all corners on one line, then {setting:?}");
        }
    }

    #[test]
    fn escape_leaves_an_undo_meant_for_the_lasso_before() {
        for tool in [CommandId::Lasso, CommandId::PolygonSelect] {
            for undone in [false, true] {
                let mut s = snapping(Platform::Gtk, tool);
                close(&mut s, tool);
                invoke(&mut s, CommandId::Undo);
                close(&mut s, tool);
                if undone { invoke(&mut s, CommandId::Undo); }
                escape(&mut s);
                land_all(&mut s);
                assert_eq!((s.engine.undo_len(), s.engine.redo_len(), selected(&s)), (0, 1, false), "{tool:?}, undone {undone}");
                assert!(no_lines(&s) && s.layer_interaction.path.is_empty());
            }
        }
    }

    #[test]
    fn refine_edge_opens_after_a_closed_lasso_and_escape_drops_the_newest_of_both() {
        for tool in [CommandId::Lasso, CommandId::PolygonSelect] {
            for escapes in 0..4 {
                let mut s = snapping(Platform::Gtk, tool);
                invoke(&mut s, CommandId::SelectAll);
                let before = selection(&s);
                close(&mut s, tool);
                invoke(&mut s, CommandId::RefineEdge);
                for at in [[500., 300.], [700., 500.]] { click(&mut s, at); }
                assert!(!s.refining_edge() && s.region_tools.lines.waiting());
                for _ in 0..escapes { escape(&mut s); }
                land_all(&mut s);
                let mut strokes = 0;
                for _ in 0..8 {
                    if let Some(request_id) = s.engine.backend().selection_updates.iter().filter(|update| update.finish).map(|update| update.id).nth(strokes) {
                        let pixels = Arc::new(layer_core::SelectionPixels::bytes([8, 1], [0; 4], vec![0; 2]).unwrap());
                        s.engine.backend_mut().selection_reply = Some(layer_render::SelectionPaintResult { changed: false, request_id, pixels });
                        strokes += 1;
                    }
                    frame(&mut s);
                }
                assert_eq!((s.refining_edge(), strokes, selection(&s) != before), (true, 2_usize.saturating_sub(escapes), escapes < 3), "{tool:?}, {escapes} escapes");
                assert!(no_lines(&s) && s.deferred_edits.is_empty() && !s.painting_selection());
            }
        }
    }

    #[test]
    fn escape_and_undo_reach_the_strokes_that_wait_when_refine_edge_has_just_opened() {
        for escapes in [true, false] {
            let mut s = snapping(Platform::Gtk, CommandId::Lasso);
            close(&mut s, CommandId::Lasso);
            invoke(&mut s, CommandId::RefineEdge);
            for at in [[500., 300.], [700., 500.]] { click(&mut s, at); }
            while !s.refining_edge() { assert!(answer(&mut s).is_some()); }
            assert!(s.holding_input() && !s.painting_selection());
            if escapes { escape(&mut s); } else { invoke(&mut s, CommandId::Undo); }
            for _ in 0..2 { frame(&mut s); }
            assert!(s.refining_edge());
            assert_eq!((s.painted_selections.busy(), s.has_deferred_edits()), (true, !escapes));
            assert_eq!(s.engine.backend().selection_updates.iter().map(|update| update.id).collect::<std::collections::BTreeSet<_>>().len(), 1);
            if escapes { escape(&mut s); }
            assert_eq!(s.painting_selection(), !escapes);
        }
    }

    #[test]
    fn two_undos_take_back_two_lassos_even_when_the_first_changed_nothing() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::SelectAll);
        invoke(&mut s, CommandId::Deselect);
        let depth = s.engine.undo_len();
        for x in [20., 40., 60.] { click(&mut s, [x, 20.]); }
        s.selection_key("enter").unwrap();
        close(&mut s, CommandId::PolygonSelect);
        assert_eq!(s.region_tools.lines.closed(), 2);
        for _ in 0..2 { invoke(&mut s, CommandId::Undo); }
        land_all(&mut s);
        assert_eq!((s.engine.undo_len(), s.engine.redo_len()), (depth, 1));
        assert!(!selected(&s));
    }

    #[test]
    fn escape_withdraws_a_lasso_that_waits_behind_a_setting() {
        for ready in 0..4 {
            let mut s = snapping(Platform::Gtk, CommandId::Lasso);
            invoke(&mut s, CommandId::SelectionAdd);
            close(&mut s, CommandId::Lasso);
            for _ in 0..ready { land(&mut s); }
            if !s.region_tools.lines.waiting() { break; }
            invoke(&mut s, CommandId::SelectionEditing);
            close(&mut s, CommandId::Lasso);
            assert_eq!(s.region_tools.lines.closed(), 1);
            escape(&mut s);
            assert_eq!(s.region_tools.lines.closed(), 1, "the first lasso stays");
            land_all(&mut s);
            assert!(selected(&s) && no_lines(&s) && s.layer_interaction.path.is_empty());
            assert_eq!(s.engine.undo_len(), 1, "after {ready} steps");
            assert!(s.command(CommandId::SelectionEditing).selected);
        }
    }

    #[test]
    fn escape_withdraws_every_corner_of_the_newest_polygon_that_waits() {
        let corners = [0., 120., 240.].map(|degrees| on_disc(degrees, 0.));
        for finish in ["tap", "enter", "removed", "open"] {
            for (earlier, placed) in [(0, 0), (1, 0), (0, 1)] {
                let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
                close(&mut s, CommandId::PolygonSelect);
                for &at in &corners[..placed] { click(&mut s, at); }
                invoke(&mut s, CommandId::SelectionEditing);
                if earlier == 1 { for degrees in [0., 120., 240., 0.] { click(&mut s, on_disc(degrees, 60.)); } }
                for &at in &corners[placed..] { click(&mut s, at); }
                match finish {
                    "tap" => click(&mut s, corners[0]),
                    "enter" => { invoke(&mut s, CommandId::CompleteSelection); }
                    "removed" => { invoke(&mut s, CommandId::RemoveSelectionPoint); }
                    _ => {}
                }
                escape(&mut s);
                land_all(&mut s);
                let case = format!("{finish}, {earlier} waiting before it, {placed} placed");
                assert!(no_lines(&s) && s.layer_interaction.path.is_empty(), "{case}");
                assert_eq!(s.engine.undo_len(), 1 + earlier, "{case}");
                assert!(s.command(CommandId::SelectionEditing).selected, "{case}");
            }
        }
    }

    fn key(s: &mut UiSession<Recorder>, key: &str) {
        for pressed in [true, false] {
            s.input(UiInput::Key { key: key.into(), latin: None, pressed, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
        }
        frame(s);
    }
    fn press_bar(s: &mut UiSession<Recorder>, command: CommandId) {
        let action = s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command }).expect("on the canvas bar");
        s.dispatch(action).unwrap();
        frame(s);
    }

    #[test]
    fn keys_belong_to_the_polygon_that_waits() {
        let corners = [[100., 60.], [260., 60.], [260., 200.], [60., 300.]];
        for remove in ["Backspace", "Delete"] {
            for placed in [0, 1] {
                for finish in ["Escape", "Enter"] {
                    let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
                    close(&mut s, CommandId::PolygonSelect);
                    for &at in &corners[..placed] { click(&mut s, at); }
                    invoke(&mut s, CommandId::SelectionEditing);
                    for &at in &corners[placed..] { click(&mut s, at); }
                    key(&mut s, remove);
                    key(&mut s, finish);
                    land_all(&mut s);
                    let case = format!("{remove}, {finish}, {placed} placed");
                    assert!(no_lines(&s) && s.layer_interaction.path.is_empty(), "{case}");
                    assert_eq!(s.engine.undo_len(), if finish == "Enter" { 2 } else { 1 }, "{case}");
                    let outline = selection(&s).unwrap();
                    let near = |[x, y]: [f32; 2]| outline.iter().any(|point| (point.x - x).hypot(point.y - y) < 40.);
                    assert_eq!(corners.map(near), [finish == "Enter", finish == "Enter", finish == "Enter", false], "{case}");
                }
            }
        }
    }

    #[test]
    fn backspace_belongs_to_a_polygon_whose_tool_was_chosen_from_a_tile() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        let panel = s.try_mutate_session(|m| m.workspace.layout.add_toolbar(None, "Select", &[ToolbarControl::ToolSlot { slot: ToolSlotId::Lasso }])).unwrap();
        s.changed(regions::LAYOUT, false);
        let tile = s.state.workspace.layout.panel(panel).unwrap().tiles()[0].id;
        close(&mut s, CommandId::Lasso);
        s.dispatch(UiAction::ChooseToolVariant { anchor: DrawerAnchor::Tile { panel, tile }, variant: ToolVariant::Command { command: CommandId::PolygonSelect } }).unwrap();
        for at in [[100., 60.], [260., 60.], [260., 200.]] { click(&mut s, at); }
        key(&mut s, "Backspace");
        land_all(&mut s);
        assert_eq!((s.engine.undo_len(), s.layer_interaction.path.len()), (1, 2));
    }

    #[test]
    fn the_canvas_bar_finishes_and_shortens_the_polygon_it_shows() {
        let corners = [[100., 60.], [260., 60.], [260., 200.]];
        for next in [false, true] {
            for command in [CommandId::CompleteSelection, CommandId::RemoveSelectionPoint] {
                let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
                close(&mut s, CommandId::PolygonSelect);
                for at in corners { click(&mut s, at); }
                assert_eq!(s.layer_interaction.path.len(), 3);
                press_bar(&mut s, command);
                if next { for at in [[60., 700.], [200., 760.]] { click(&mut s, at); } }
                escape(&mut s);
                land_all(&mut s);
                let case = format!("{command:?}, next {next}");
                assert!(no_lines(&s) && s.layer_interaction.path.is_empty(), "{case}");
                assert_eq!(s.engine.undo_len(), if next && command == CommandId::CompleteSelection { 2 } else { 1 }, "{case}");
            }
        }
    }

    #[test]
    fn a_closed_lasso_keeps_the_feather_it_was_drawn_with() {
        let feather = |s: &mut UiSession<Recorder>, value| s.dispatch(UiAction::SetToolSetting { id: "selection_feather".into(), value }).unwrap();
        for (drawn, later) in [(0., 12.), (12., 0.)] {
            let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
            feather(&mut s, drawn);
            close(&mut s, CommandId::PolygonSelect);
            feather(&mut s, later);
            land_all(&mut s);
            assert!(selected(&s));
            let refined: Vec<_> = s.engine.backend().region_requests.iter().map(|request| request.selection.as_ref().unwrap().feather).collect();
            assert_eq!(refined, if drawn == 0. { vec![] } else { vec![drawn] });
            assert_eq!(s.selection_tools.options.feather, later);
        }
    }

    #[test]
    fn a_line_never_lands_in_another_drawing() {
        for closed in [true, false] {
            let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
            if closed { close(&mut s, CommandId::PolygonSelect); } else { click(&mut s, on_disc(0., 0.)); }
            s.discard_closed_document(layer_core::Document::new(
                layer_core::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
            ), crate::BeginSource::Clean, false);
            land_all(&mut s);
            assert!(no_lines(&s) && s.layer_interaction.path.is_empty() && !selected(&s), "closed {closed}");
        }
    }

    #[test]
    fn another_tool_drops_an_open_line() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        for degrees in [0., 120., 240.] { click(&mut s, on_disc(degrees, 0.)); }
        invoke(&mut s, CommandId::Brush);
        assert!(no_lines(&s));
        land_all(&mut s);
        assert!(!selected(&s) && s.selection_outline().is_empty());
    }

    #[test]
    fn shift_and_fixed_angles_draw_straight_lines() {
        for shift in [true, false] {
            let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
            if !shift { invoke(&mut s, CommandId::SelectionConstrainAngles); }
            click(&mut s, [700., 300.]);
            answer_all(&mut s);
            if shift { s.interaction.modifiers.shift = true; }
            hover(&mut s, [705., 500.]);
            click(&mut s, [705., 500.]);
            assert!(answer(&mut s).is_none());
            let points = s.layer_interaction.path.clone();
            assert!((points[1].x - points[0].x).abs() < 0.01, "{points:?}");
            let mut outline = s.selection_outline();
            outline.dedup();
            assert_eq!(outline, points);
            s.interaction.modifiers.shift = false;
            if shift {
                click(&mut s, on_disc(30., 0.));
                answer_all(&mut s);
                assert!(s.selection_outline().len() > 20, "the next line snaps again");
            }
        }
    }

    #[test]
    fn fixed_angles_hold_from_the_corner_that_snaps_later() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        let tapped = on_disc(0., 12.);
        click(&mut s, tapped);
        s.interaction.modifiers.shift = true;
        for at in [[tapped[0] + 3., tapped[1] + 90.], [tapped[0] + 103., tapped[1] + 95.]] { click(&mut s, at); }
        answer_all(&mut s);
        let points = &s.layer_interaction.path;
        assert!((points[0].x - tapped[0]).abs() > 5., "the first corner moves to the edge");
        assert!((points[1].x - points[0].x).abs() < 0.01 && (points[2].y - points[1].y).abs() < 0.01, "{points:?}");
        assert_eq!(points, &placed(&s));
    }

    #[test]
    fn each_line_keeps_the_distance_and_place_it_was_made_with() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        click(&mut s, on_disc(0., 0.));
        answer_all(&mut s);
        click(&mut s, on_disc(40., 0.));
        let zoom = s.state.camera.zoom;
        let reach = |strip: &layer_render::EdgeStrip| (strip.side - 14) as f32 * strip.spacing;
        let first = answer_all(&mut s);
        let line = first.iter().find(|strip| strip.rows.len() != strip.columns() as usize).unwrap();
        assert!((reach(line) - 16. / zoom).abs() <= line.spacing, "{} at zoom {zoom}", reach(line));
        let made = placed(&s);
        invoke(&mut s, CommandId::ZoomIn);
        invoke(&mut s, CommandId::ZoomIn);
        frame(&mut s);
        let closer = s.state.camera.zoom;
        assert!(closer > zoom * 1.2);
        assert_eq!(placed(&s), made);
        answer_all(&mut s);
        assert_eq!(placed(&s), made);
        click(&mut s, on_disc(70., 0.));
        let next = answer_all(&mut s);
        let line = next.iter().find(|strip| strip.rows.len() != strip.columns() as usize).unwrap();
        assert!((reach(line) - 16. / closer).abs() <= line.spacing);
        assert!(placed(&s).starts_with(&made));
    }

    #[test]
    fn the_lasso_sticks_while_drawing_and_shows_the_hand_until_answers_arrive() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        invoke(&mut s, CommandId::ActualPixels);
        frame(&mut s);
        let hand = hand(0., 350.);
        send(&mut s, PenPhase::Down, hand[0]);
        for (index, &at) in hand.iter().enumerate().skip(1) {
            send(&mut s, PenPhase::Move, at);
            let tip = *s.snapped_hand_outline().last().unwrap();
            assert!((tip.x - at[0]).hypot(tip.y - at[1]) < 40., "the line follows the hand without an answer: {tip:?} {at:?}");
            if index % 5 == 0 { answer(&mut s); }
        }
        let drawn = s.snapped_hand_outline();
        assert!(drawn.iter().filter(|point| from_edge(point) < 1.6).count() > drawn.len() * 8 / 10, "it sticks before the pen lifts");
        assert!(!selected(&s));
        send(&mut s, PenPhase::Up, hand[hand.len() - 1]);
        answer_all(&mut s);
        let outline = selection(&s).unwrap();
        assert!(outline.iter().filter(|point| from_edge(point) < 1.6).count() > outline.len() * 95 / 100);
        let settled = drawn.len() / 4;
        assert!(drawn[..settled].iter().all(|point| outline.contains(point)), "the settled part never changes");
    }

    #[test]
    fn quick_lassos_land_in_order_with_the_mode_they_were_drawn_in() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        for (mode, from) in [(CommandId::SelectionNew, 0.), (CommandId::SelectionAdd, 180.)] {
            invoke(&mut s, mode);
            let hand = hand(from, from + 90.);
            send(&mut s, PenPhase::Down, hand[0]);
            for &at in &hand[1..] { pen_at(&mut s, 1, PenPhase::Move, at); }
            send(&mut s, PenPhase::Up, hand[hand.len() - 1]);
        }
        invoke(&mut s, CommandId::SelectionSubtract);
        assert!(!selected(&s));
        while !selected(&s) { assert!(answer(&mut s).is_some()); }
        let first = selection(&s).unwrap();
        assert!(first.iter().all(|point| point.y > CENTER - 10.), "the first line lands first");
        while s.engine.backend().region_requests.is_empty() { assert!(answer(&mut s).is_some()); }
        let added = s.engine.backend().region_requests[0].selection.clone().unwrap();
        assert_eq!(added.mode, layer_core::SelectionMode::Add);
        assert!(added.previous.is_some());
        assert_eq!(s.effective_selection_mode(), layer_core::SelectionMode::Subtract);
    }

    #[test]
    fn a_plain_lasso_waits_for_the_snapped_one_before_it() {
        for tool in [CommandId::PolygonSelect, CommandId::Lasso] {
            let mut s = snapping(Platform::Gtk, tool);
            close(&mut s, tool);
            invoke(&mut s, CommandId::SelectionSnap);
            let corners = [[20., 20.], [60., 20.], [60., 60.]];
            if tool == CommandId::PolygonSelect {
                for at in corners { click(&mut s, at); }
                s.selection_key("enter").unwrap();
            } else {
                send(&mut s, PenPhase::Down, corners[0]);
                send(&mut s, PenPhase::Move, corners[1]);
                send(&mut s, PenPhase::Up, corners[2]);
            }
            assert!(!selected(&s));
            land_all(&mut s);
            assert_eq!(s.engine.undo_len(), 2, "{tool:?}");
            assert!(selection(&s).unwrap().iter().all(|point| point.x <= 61. && point.y <= 61.), "{tool:?}");
        }
    }

    #[test]
    fn a_tap_with_the_lasso_leaves_the_selection_alone() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        click(&mut s, on_disc(0., 0.));
        assert!(no_lines(&s));
        assert!(answer(&mut s).is_none() && !selected(&s));
    }

    #[test]
    fn lines_stay_straight_without_a_picture_to_read_or_memory_to_read_it() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::SelectionReference);
        click(&mut s, on_disc(0., 0.));
        assert!(s.state.notice.is_some());
        for degrees in [120., 240.] { click(&mut s, on_disc(degrees, 0.)); }
        s.selection_key("enter").unwrap();
        frame(&mut s);
        assert!(s.engine.backend().strip_requests.is_empty());
        assert_eq!(selection(&s).unwrap().len(), 3);

        for tool in [CommandId::PolygonSelect, CommandId::Lasso] {
            let mut s = snapping(Platform::Gtk, tool);
            s.engine.backend_mut().region_request_refusal = true;
            if tool == CommandId::Lasso {
                let hand = hand(0., 300.);
                send(&mut s, PenPhase::Down, hand[0]);
                for &at in &hand[1..] { send(&mut s, PenPhase::Move, at); }
                send(&mut s, PenPhase::Up, hand[hand.len() - 1]);
            } else {
                for degrees in [0., 120., 240.] { click(&mut s, on_disc(degrees, 0.)); }
                s.selection_key("enter").unwrap();
                frame(&mut s);
            }
            assert!(answer(&mut s).is_none());
            assert!(selected(&s), "{tool:?}");
        }
    }

    #[test]
    fn an_answer_for_an_older_picture_is_asked_again() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        for degrees in [0., 120., 240.] { click(&mut s, on_disc(degrees, 0.)); }
        let old = s.engine.backend().strip_requests.last().unwrap().clone();
        let owner = s.engine.document().working.occurrence.unwrap();
        let mut moved = s.engine.document().scene().occurrence(owner).unwrap().clone();
        moved.offset = [3, 0];
        let edit = layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, owner, Some(moved)).unwrap());
        s.engine.apply_edit(edit).unwrap();
        answer(&mut s);
        let again = s.engine.backend().strip_requests.last().unwrap().clone();
        assert_ne!(again.request_id, old.request_id);
        assert_eq!(again.strip, old.strip);
        s.selection_key("enter").unwrap();
        land_all(&mut s);
        assert!(selected(&s));
    }

    #[test]
    fn a_finger_draws_with_both_lassos_and_a_second_finger_takes_the_line_back() {
        let mut s = finger_session();
        let at = |s: &UiSession<Recorder>, [x, y]: [f32; 2]| { let p = on_surface(s, Point { x, y }); [p.x, p.y] };
        invoke(&mut s, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::SelectionSnap);
        for (index, degrees) in [0., 100.].into_iter().enumerate() {
            let place = at(&s, on_disc(degrees, 4.));
            finger_sample(&mut s, 1, ContactPhase::Down, place, 10 + index as u64 * 600);
            finger_sample(&mut s, 1, ContactPhase::Up, place, 40 + index as u64 * 600);
            finger_frames(&mut s, 60 + index as u64 * 600);
        }
        answer_all(&mut s);
        let points = s.layer_interaction.path.clone();
        assert_eq!(points.len(), 2);
        assert!(points.iter().all(|point| from_edge(point) < 1.6));
        let place = at(&s, on_disc(200., 0.));
        finger_sample(&mut s, 1, ContactPhase::Down, place, 2000);
        finger_sample(&mut s, 2, ContactPhase::Down, [600., 400.], 2030);
        finger_sample(&mut s, 1, ContactPhase::Up, place, 2090);
        finger_sample(&mut s, 2, ContactPhase::Up, [600., 400.], 2110);
        finger_frames(&mut s, 2112);
        assert_eq!(s.layer_interaction.path, points);

        invoke(&mut s, CommandId::Lasso);
        invoke(&mut s, CommandId::SelectionSnap);
        let hand = hand(0., 200.);
        for (index, &place) in hand.iter().enumerate() {
            let phase = if index == 0 { ContactPhase::Down } else { ContactPhase::Move };
            let place = at(&s, place);
            finger_sample(&mut s, 1, phase, place, 4000 + index as u64 * 4);
        }
        finger_frames(&mut s, 4500);
        assert!(s.region_tools.lines.open().is_some());
        let last = at(&s, hand[hand.len() - 1]);
        finger_sample(&mut s, 1, ContactPhase::Up, last, 4510);
        finger_frames(&mut s, 4520);
        answer_all(&mut s);
        let outline = selection(&s).unwrap();
        assert!(outline.iter().filter(|point| from_edge(point) < 1.6).count() > outline.len() * 6 / 10);
    }

    fn finger_tap(s: &mut UiSession<Recorder>, at: [f32; 2], ms: u64) {
        let at = on_surface(s, Point { x: at[0], y: at[1] });
        for (phase, ms) in [(ContactPhase::Down, ms), (ContactPhase::Up, ms + 30)] { finger_sample(s, 1, phase, [at.x, at.y], ms); }
        finger_frames(s, ms + 50);
    }
    fn pinch(s: &mut UiSession<Recorder>, at: [f32; 2], ms: u64, between: impl FnOnce(&mut UiSession<Recorder>)) {
        let at = on_surface(s, Point { x: at[0], y: at[1] });
        finger_sample(s, 1, ContactPhase::Down, [at.x, at.y], ms);
        between(s);
        finger_sample(s, 2, ContactPhase::Down, [at.x + 150., at.y], ms + 30);
        for step in 1..5 { finger_sample(s, 2, ContactPhase::Move, [at.x + 150. + 20. * step as f32, at.y], ms + 30 + step * 10); }
        for id in [1, 2] { finger_sample(s, id, ContactPhase::Up, [at.x + 230. * (id - 1) as f32, at.y], ms + 90 + id); }
        finger_frames(s, ms + 100);
    }

    #[test]
    fn a_pinch_leaves_the_open_polygon_as_it_was() {
        for answered in [true, false] {
            let mut s = finger_session();
            invoke(&mut s, CommandId::PolygonSelect);
            invoke(&mut s, CommandId::SelectionSnap);
            for step in 0..10 { finger_tap(&mut s, on_disc(step as f32 * 36., 0.), 600 * step); }
            if answered { answer_all(&mut s); }
            let zoom = s.state.camera.zoom;
            pinch(&mut s, on_disc(340., 0.), 7000, |_| ());
            assert_ne!(s.state.camera.zoom, zoom);
            answer_all(&mut s);
            assert_eq!(s.layer_interaction.path.len(), 10);
            assert!(placed(&s).len() > 100, "the lines keep their edges");
            invoke(&mut s, CommandId::CompleteSelection);
            land_all(&mut s);
            let outline = selection(&s).unwrap();
            assert!(outline.iter().filter(|point| from_edge(point) < 1.6).count() > outline.len() * 9 / 10, "answered {answered}");
        }
    }

    #[test]
    fn a_pinch_keeps_a_lasso_that_lands_between_its_fingers() {
        for tool in [CommandId::PolygonSelect, CommandId::Lasso] {
            let mut s = finger_session();
            invoke(&mut s, tool);
            invoke(&mut s, CommandId::SelectionSnap);
            close(&mut s, tool);
            pinch(&mut s, on_disc(300., 0.), 3000, |s| { land_all(s); assert!(selected(s)); });
            assert!(selected(&s) && no_lines(&s), "{tool:?}");
            assert_eq!(s.engine.undo_len(), 1);
            invoke(&mut s, CommandId::Undo);
            assert!(!selected(&s));
        }
    }

    #[test]
    fn removing_the_last_corner_of_a_finger_polygon_removes_its_line() {
        let mut s = finger_session();
        invoke(&mut s, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::SelectionSnap);
        for (index, degrees) in [0., 60., 120., 180.].into_iter().enumerate() { finger_tap(&mut s, on_disc(degrees, 0.), 600 * index as u64); }
        answer_all(&mut s);
        invoke(&mut s, CommandId::RemoveSelectionPoint);
        frame(&mut s);
        answer_all(&mut s);
        assert_eq!(s.selection_outline(), placed(&s));
        assert!(s.selection_outline().iter().all(|point| point.x > CENTER - RADIUS * 0.6), "nothing runs to the removed corner");
    }

    #[test]
    fn the_circle_around_the_pointer_shows_the_snap_distance() {
        for tool in [CommandId::Lasso, CommandId::PolygonSelect] {
            let mut s = snapping(Platform::Gtk, tool);
            let width = |s: &mut UiSession<Recorder>| {
                hover(s, [CENTER, CENTER]);
                let segments = s.canvas_cursor().unwrap().segments;
                let (low, high) = segments.iter().flat_map(|segment| [segment.from[1], segment.to[1]]).fold((f32::MAX, f32::MIN), |(low, high), y| (low.min(y), high.max(y)));
                high - low
            };
            let circle = width(&mut s);
            assert!((circle - 32.).abs() < 2., "{circle}");
            s.dispatch(UiAction::SetToolSetting { id: "selection_snap_distance".into(), value: 64. }).unwrap();
            let circle = width(&mut s);
            assert!((circle - 128.).abs() < 3., "{circle}");
            let size = crate::ToolbarNumericBinding::BrushSize.field(&s.state).unwrap();
            assert_eq!(size.value * size.preview_scale(s.state.camera.zoom, s.surface_scale()), 128., "the slider's preview is the same circle");
            assert_eq!(s.brush_in_hand().tip, layer_core::BrushTip::AnalyticEllipse);
            let physical = s.state.camera.viewport;
            s.set_viewport(physical.map(|side| side as f32 / 2.), physical).unwrap();
            let circle = width(&mut s);
            assert!((circle - 128.).abs() < 3., "the same size on a high-density screen: {circle}");
            invoke(&mut s, CommandId::SelectionSnap);
            let plain = s.canvas_cursor().map_or(0, |cursor| cursor.segments.len());
            assert!(plain < 40, "no circle without Snap: {plain}");
        }
    }

    #[test]
    fn every_size_control_sets_the_snap_distance_while_snap_is_on() {
        use crate::ToolbarNumericBinding::BrushSize;
        for tool in [CommandId::Lasso, CommandId::PolygonSelect] {
            let mut s = snapping(Platform::Gtk, tool);
            let paint = s.state.brush.diameter;
            let distance = |s: &UiSession<Recorder>| BrushSize.field(&s.state).map(|field| (field.id, field.value));
            assert_eq!(distance(&s), Some(("selection_snap_distance", 16.)));
            s.dispatch(UiAction::SetBrushSize { value: 40. }).unwrap();
            assert_eq!(distance(&s).unwrap().1, 40.);
            s.dispatch(UiAction::StepToolSetting { id: "size".into(), steps: 1. }).unwrap();
            assert_eq!(distance(&s).unwrap().1, 41.);
            assert!(s.dispatch(UiAction::SetBrushSize { value: 100. }).is_err());
            assert_eq!((distance(&s).unwrap().1, s.state.brush.diameter), (41., paint));
            invoke(&mut s, CommandId::SelectionSnap);
            assert_eq!(distance(&s), None);
            assert!(s.dispatch(UiAction::StepToolSetting { id: "size".into(), steps: 1. }).is_err());
        }
    }

    #[test]
    fn snap_is_dimmed_in_quick_mask_and_where_it_cannot_run() {
        for tool in [CommandId::Lasso, CommandId::PolygonSelect] {
            let mut s = snapping(Platform::Gtk, tool);
            invoke(&mut s, CommandId::QuickMask);
            assert!(!s.command(CommandId::SelectionSnap).enabled && !s.snap_active());
            let mut s = snapping(Platform::Gtk, tool);
            s.engine.backend_mut().snap_unavailable = true;
            s.refresh_tools();
            assert!(!s.command(CommandId::SelectionSnap).enabled && !s.snap_active());
            let distance = s.state.tool_settings.iter().find(|setting| setting.id == "selection_snap_distance").unwrap();
            assert!(distance.details.disabled);
            click(&mut s, on_disc(0., 0.));
            assert!(answer(&mut s).is_none());
        }
    }

    #[test]
    fn fixed_angles_dim_snap_and_keep_it_for_later() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        let distance_dimmed = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|setting| setting.id == "selection_snap_distance").unwrap().details.disabled;
        for fixed in [true, false] {
            invoke(&mut s, CommandId::SelectionConstrainAngles);
            let snap = s.command(CommandId::SelectionSnap);
            assert_eq!((snap.enabled, snap.selected, distance_dimmed(&s)), (!fixed, true, fixed));
        }
        invoke(&mut s, CommandId::SelectionConstrainAngles);
        invoke(&mut s, CommandId::Lasso);
        assert!(s.command(CommandId::SelectionSnap).enabled, "fixed angles belong to the Polygonal lasso");
        invoke(&mut s, CommandId::SearchCommands);
        s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "magnetic lasso".into() } }).unwrap();
        let found = s.state.command_search.as_ref().unwrap().results.iter().find(|result| result.label.starts_with("Polygonal lasso")).unwrap().clone();
        assert_eq!((found.enabled, found.disabled_reason.as_deref()), (false, Some("Turn off Constrain edges to 45° to snap to edges")));
    }

    #[test]
    fn hidden_reference_layers_ask_to_be_shown() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        let layer = s.engine.document().working.occurrence.unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Reference { id: occurrence_token(layer) } }).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Visibility { id: occurrence_token(layer), value: false } }).unwrap();
        invoke(&mut s, CommandId::SelectionReference);
        click(&mut s, on_disc(0., 0.));
        assert_eq!(s.state.notice.as_ref().unwrap().text, Localizer::shared(UiLanguage::English).text(MessageId::RESOURCES_REFERENCE_TOOL_ALL_HIDDEN).as_ref());
    }

    #[test]
    fn each_tool_keeps_its_own_saved_settings() {
        let english = Localizer::shared(UiLanguage::English);
        let mut s = session(Platform::Gtk);
        let saved: serde_json::Value = serde_json::to_value(s.editing_state()).unwrap();
        assert!(saved["selection"].get("lasso").is_none() && saved["selection"].get("polygon").is_none());
        let distance = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|setting| setting.id == "selection_snap_distance").map(|setting| (setting.value, setting.details.disabled));
        let offers_source = |s: &UiSession<Recorder>| s.state.tool_extra.iter().any(|option| matches!(option, ToolOption::Choice { id: "selection-source", .. }));
        for (tool, value) in [(CommandId::Lasso, 24.), (CommandId::PolygonSelect, 8.)] {
            invoke(&mut s, tool);
            assert_eq!(distance(&s), Some((16., true)));
            assert!(!offers_source(&s));
            invoke(&mut s, CommandId::SelectionSnap);
            assert!(offers_source(&s));
            s.dispatch(UiAction::SetToolSetting { id: "selection_snap_distance".into(), value }).unwrap();
            assert_eq!(distance(&s), Some((value, false)));
            assert!(s.dispatch(UiAction::SetToolSetting { id: "selection_snap_distance".into(), value: 65. }).is_err());
            assert_eq!(s.tool_numeric_default("selection_snap_distance"), Some(16.));
        }
        invoke(&mut s, CommandId::SelectionEditing);
        assert!(s.command(CommandId::SelectionEditing).selected);
        assert_eq!(s.layer_interaction.tool.selection_tool(), Some(SelectionTool::Polygon));
        invoke(&mut s, CommandId::SelectionBrush);
        assert!(!s.command(CommandId::SelectionSnap).selected);
        assert!(distance(&s).is_none());
        let restored = EditingState::restore(&serde_json::to_string(&s.editing_state()).unwrap(), &english).selection;
        assert_eq!(restored.lasso, EdgeSnapOptions { snap: true, distance: 24. });
        assert_eq!(restored.polygon, EdgeSnapOptions { snap: true, distance: 8. });
        assert!(!restored.brush.snap);
    }

    #[test]
    fn command_search_finds_the_magnetic_lasso_and_a_phone_shows_its_settings() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SearchCommands);
        s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Commit { text: "magnetic lasso".into() } }).unwrap();
        assert_eq!(s.layer_interaction.tool.selection_tool(), Some(SelectionTool::Polygon));
        assert!(s.snap_active());
        assert!(!s.selection_tools.options.brush.snap && !s.selection_tools.options.lasso.snap);
        s.selection_tools.options.polygon.snap = false;
        invoke(&mut s, CommandId::Brush);
        let offered = |s: &mut UiSession<Recorder>| {
            invoke(s, CommandId::SearchCommands);
            s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "snap to edges".into() } }).unwrap();
            let results = s.state.command_search.as_ref().unwrap().results.clone();
            let mut found: Vec<_> = results.into_iter().filter(|result| result.enabled && result.label.ends_with("Snap to edges")).map(|result| (result.label, result.description)).collect();
            found.sort();
            invoke(s, CommandId::SearchCommands);
            found
        };
        let paint = "Paint inside the subject to select it up to its edges.";
        let draw = "Draw around the subject and the line follows its edges.";
        let found = offered(&mut s);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].0.starts_with("Paint selection") && found[0].1 == paint, "{found:?}");
        assert!(found[1].0.starts_with("Polygonal lasso") && found[1].1 == draw, "{found:?}");
        assert!(!s.command(CommandId::SelectionSnap).enabled);
        invoke(&mut s, CommandId::Lasso);
        assert!(offered(&mut s).contains(&("Snap to edges".into(), draw.into())));
        invoke(&mut s, CommandId::SelectionBrush);
        assert!(offered(&mut s).contains(&("Snap to edges".into(), paint.into())));

        let mut phone = session(Platform::Gtk);
        phone.set_viewport([360., 780.], [360, 780]).unwrap();
        phone.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap()).unwrap()).unwrap();
        for (tool, key) in [(CommandId::Lasso, "select/lasso"), (CommandId::PolygonSelect, "select/polygon")] {
            invoke(&mut phone, tool);
            phone.frame(1, 1).unwrap();
            phone.dispatch(UiAction::Phone { action: PhoneAction::SelectionToolBar }).unwrap();
            phone.frame(2, 2).unwrap();
            let bar = phone.state.settings_bar.as_ref().expect("phone selection settings bar");
            assert_eq!(bar.key.as_deref(), Some(key));
            assert!(["selection_snap", "selection_snap_distance"].iter().all(|id| bar.entries.iter().any(|entry| entry.id == *id && entry.item.is_some())));
            invoke(&mut phone, CommandId::SelectionSnap);
            for degrees in [0., 120., 240.] { click(&mut phone, on_disc(degrees, 0.)); }
            if tool == CommandId::PolygonSelect {
                answer_all(&mut phone);
                assert_eq!(phone.layer_interaction.path.len(), 3);
                invoke(&mut phone, CommandId::CompleteSelection);
                frame(&mut phone);
                answer_all(&mut phone);
                assert!(selection(&phone).unwrap().len() > 100);
            }
        }
    }

    #[test]
    fn corners_and_lines_near_the_page_border_follow_it() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::ActualPixels);
        frame(&mut s);
        let [w, h] = s.engine.document().composition().size;
        let plain_answer = |s: &mut UiSession<Recorder>| {
            while let Some(request) = std::mem::take(&mut s.engine.backend_mut().strip_requests).pop() {
                let cells = request.strip.rows.len() * request.strip.columns() as usize;
                s.engine.backend_mut().region_output = Some(layer_render::RegionOutput::EdgeStrip {
                    request_id: request.request_id,
                    colors: vec![[50., 0., 0., 100.]; cells],
                });
                frame(s);
            }
        };
        click(&mut s, [4., 120.]);
        click(&mut s, [w as f32 - 4., h as f32 - 120.]);
        plain_answer(&mut s);
        assert!(s.layer_interaction.path[0].x.abs() < 0.01, "{:?}", s.layer_interaction.path[0]);
        assert!((s.layer_interaction.path[1].x - w as f32).abs() < 0.01, "{:?}", s.layer_interaction.path[1]);
    }

    fn rim_colors(strip: &layer_render::EdgeStrip) -> Vec<[f32; 4]> {
        let side = strip.side as i32;
        strip.rows.iter().flat_map(|&[x, y, nx, ny]| (-side..=side).map(move |column| {
            let away = column as f32 * strip.spacing;
            let r = (x + nx * away - CENTER).hypot(y + ny * away - CENTER);
            let inside = if r > RADIUS { 0. } else if r > RADIUS - 8. { 0.28 } else { 1. };
            [30. + 45. * inside, -10. + 35. * inside, 20. - 50. * inside, 100.]
        })).collect()
    }

    fn answer_rim(s: &mut UiSession<Recorder>) -> Option<layer_render::EdgeStrip> {
        let request = std::mem::take(&mut s.engine.backend_mut().strip_requests).pop()?;
        s.engine.backend_mut().region_output = Some(layer_render::RegionOutput::EdgeStrip {
            request_id: request.request_id,
            colors: rim_colors(&request.strip),
        });
        frame(s);
        Some(request.strip)
    }

    fn land_rim(s: &mut UiSession<Recorder>) -> bool {
        if answer_rim(s).is_some() { return true; }
        let refining = s.region_tools.requesting().then(|| s.engine.backend().region_requests.last().unwrap().request_id);
        s.engine.backend_mut().region_reply = refining.map(|request_id| layer_render::RegionResult {
            next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None, request_id, tonal_sample: None,
            pixels: Arc::new(layer_core::SelectionPixels::bytes([8, 1], [0, 0, 8, 1], vec![0xffffffff; 2]).unwrap()),
            placement: layer_core::Affine::IDENTITY,
        });
        frame(s);
        refining.is_some() || s.region_tools.publishing_edit() || !s.deferred_edits.is_empty()
    }

    fn land_all_rim(s: &mut UiSession<Recorder>) {
        let steps = (0..100).take_while(|_| land_rim(s)).count();
        assert!(steps < 100, "rim lines never landed");
    }

    fn rim_edge_map(region: [u32; 4], side: u32) -> std::sync::Arc<layer_engine::EdgeMap> {
        let [rx, ry, rw, rh] = region;
        let max_side = rw.max(rh).max(1);
        let k = f64::from(side) / f64::from(max_side);
        let mw = ((f64::from(rw) * k).round_ties_even().max(1.) as u32).min(side);
        let mh = ((f64::from(rh) * k).round_ties_even().max(1.) as u32).min(side);
        let scale = [mw as f32 / rw as f32, mh as f32 / rh as f32];
        let mut cells = vec![0u8; (mw as usize) * (mh as usize)];
        for cy in 0..mh {
            let y = ry as f32 + (cy as f32 + 0.5) / scale[1] - 0.5;
            for cx in 0..mw {
                let x = rx as f32 + (cx as f32 + 0.5) / scale[0] - 0.5;
                let d = ((x - CENTER).hypot(y - CENTER) - RADIUS).abs();
                cells[(cy * mw + cx) as usize] = ((-(d * d) / (2. * 1.4 * 1.4)).exp() * 255.).round().clamp(0., 255.) as u8;
            }
        }
        std::sync::Arc::new(layer_engine::EdgeMap::new(cells, mw, mh, [rx as f32, ry as f32], scale).unwrap())
    }

    fn deliver_rim_map(s: &mut UiSession<Recorder>) {
        let wish = s.engine.backend().outline_map_wish.clone().expect("expected outline map wish");
        let map = rim_edge_map(wish.region, 768);
        s.engine.backend_mut().outline_map_reply = Some(layer_render::OutlineMap { source: wish.source, map });
        frame(s);
    }

    fn mean_radius(points: &[Point]) -> f32 {
        points.iter().map(|p| (p.x - CENTER).hypot(p.y - CENTER)).sum::<f32>() / points.len() as f32
    }

    fn draw_rim_hand(s: &mut UiSession<Recorder>, from: f32, to: f32) {
        let stroke: Vec<[f32; 2]> = (0..=90)
            .map(|step| on_disc(from + (to - from) * step as f32 / 90., -4.))
            .collect();
        send(s, PenPhase::Down, stroke[0]);
        for &at in &stroke[1..] { pen_at(s, 1, PenPhase::Move, at); }
        send(s, PenPhase::Up, stroke[stroke.len() - 1]);
    }

    #[test]
    fn rapid_release_before_a_map_arrives_keeps_colors_and_next_lasso_uses_the_map() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        invoke(&mut s, CommandId::ActualPixels);
        frame(&mut s);
        let wish = s.engine.backend().outline_map_wish.clone().expect("lasso requests outline map");
        assert!(!wish.paused);

        let stroke: Vec<[f32; 2]> = (0..=120).map(|step| on_disc(step as f32 * 1.5, -4.)).collect();
        send(&mut s, PenPhase::Down, stroke[0]);
        assert!(s.engine.backend().outline_map_wish.as_ref().is_some_and(|w| w.paused), "map pauses while pen is down");
        for &at in &stroke[1..] { pen_at(&mut s, 1, PenPhase::Move, at); }
        send(&mut s, PenPhase::Up, stroke[stroke.len() - 1]);
        assert!(s.engine.backend().outline_map_wish.as_ref().is_some_and(|w| !w.paused), "map resumes after pen lifts");
        assert!(s.region_tools.lines.waiting());

        deliver_rim_map(&mut s);
        assert!(s.engine.backend().outline_map_wish.is_none(), "cached map satisfies wish");
        land_all_rim(&mut s);
        let first = selection(&s).unwrap();
        let arc_first: Vec<Point> = first.iter().copied().filter(|p| p.y > CENTER + 40.).collect();
        assert!((mean_radius(&arc_first) - (RADIUS - 8.)).abs() < 2., "first lasso stayed colors-only: {}", mean_radius(&arc_first));

        draw_rim_hand(&mut s, 0., 180.);
        land_all_rim(&mut s);
        let second = selection(&s).unwrap();
        let arc_second: Vec<Point> = second.iter().copied().filter(|p| p.y > CENTER + 40.).collect();
        assert!((mean_radius(&arc_second) - RADIUS).abs() < 2., "second lasso uses cached map: {}", mean_radius(&arc_second));
    }

    #[test]
    fn a_queued_second_lasso_keeps_its_own_map_across_the_first_selection() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        invoke(&mut s, CommandId::ActualPixels);
        frame(&mut s);

        draw_rim_hand(&mut s, 0., 180.);
        deliver_rim_map(&mut s);
        invoke(&mut s, CommandId::SelectionAdd);
        draw_rim_hand(&mut s, 180., 360.);
        assert_eq!(s.region_tools.lines.closed(), 2);

        while !selected(&s) { assert!(answer_rim(&mut s).is_some()); }
        let first = selection(&s).unwrap();
        let first_arc: Vec<Point> = first.iter().copied().filter(|p| p.y > CENTER + 40.).collect();
        assert!((mean_radius(&first_arc) - (RADIUS - 8.)).abs() < 2., "first queued lasso had no map: {}", mean_radius(&first_arc));

        while s.engine.backend().region_requests.is_empty() { assert!(answer_rim(&mut s).is_some()); }
        let added = s.engine.backend().region_requests.last().unwrap().source.clone();
        let layer_render::RegionSource::Selection(poly) = added else { panic!("expected polygon selection") };
        let second_arc: Vec<Point> = poly.contours()[0].iter().copied().filter(|p| p.y < CENTER - 40.).collect();
        assert!((mean_radius(&second_arc) - RADIUS).abs() < 2., "second queued lasso kept its map: {}", mean_radius(&second_arc));
        land_all_rim(&mut s);

        let mut both = snapping(Platform::Gtk, CommandId::Lasso);
        invoke(&mut both, CommandId::ActualPixels);
        frame(&mut both);
        deliver_rim_map(&mut both);
        draw_rim_hand(&mut both, 0., 180.);
        invoke(&mut both, CommandId::SelectionAdd);
        draw_rim_hand(&mut both, 180., 360.);
        while !selected(&both) { assert!(answer_rim(&mut both).is_some()); }
        while both.engine.backend().region_requests.is_empty() { assert!(answer_rim(&mut both).is_some()); }
        let layer_render::RegionSource::Selection(poly) = both.engine.backend().region_requests.last().unwrap().source.clone() else { panic!() };
        let second_arc: Vec<Point> = poly.contours()[0].iter().copied().filter(|p| p.y < CENTER - 40.).collect();
        assert!((mean_radius(&second_arc) - RADIUS).abs() < 2., "selection edit kept second lasso's map: {}", mean_radius(&second_arc));
    }

    #[test]
    fn an_edit_in_the_middle_of_a_lasso_switches_the_rest_to_colors_only() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::ActualPixels);
        frame(&mut s);
        deliver_rim_map(&mut s);

        click(&mut s, on_disc(0., -4.));
        click(&mut s, on_disc(30., -4.));
        while answer_rim(&mut s).is_some() {}
        let first_side = placed(&s);
        let settled_r = mean_radius(&first_side);
        assert!((settled_r - RADIUS).abs() < 2., "settled first side used map: {settled_r}");

        let owner = s.engine.document().working.occurrence.unwrap();
        let mut moved = s.engine.document().scene().occurrence(owner).unwrap().clone();
        moved.offset = [2, 0];
        let edit = layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, owner, Some(moved)).unwrap());
        s.engine.apply_edit(edit).unwrap();
        frame(&mut s);
        assert!(s.engine.backend().outline_map_wish.is_some(), "sampled edit invalidates cached map");
        deliver_rim_map(&mut s);

        click(&mut s, on_disc(60., -4.));
        while answer_rim(&mut s).is_some() {}
        let all = placed(&s);
        assert!(all.starts_with(&first_side), "already-settled part stays");
        let second_side = &all[first_side.len()..];
        assert!((mean_radius(second_side) - (RADIUS - 8.)).abs() < 2., "rest of polygon uses colors only without adopting new map midway: {}", mean_radius(second_side));
    }

    #[test]
    fn an_unrelated_layer_edit_keeps_the_cached_map_and_the_in_progress_lasso() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::ActualPixels);
        let first_layer = s.engine.document().working.occurrence.unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Reference { id: occurrence_token(first_layer) } }).unwrap();
        invoke(&mut s, CommandId::AddLayer);
        let second_layer = s.engine.document().working.occurrence.unwrap();
        assert_ne!(first_layer, second_layer);
        invoke(&mut s, CommandId::SelectionReference);
        frame(&mut s);
        deliver_rim_map(&mut s);
        let requests_before = s.engine.backend().outline_map_requests;

        click(&mut s, on_disc(0., -4.));
        click(&mut s, on_disc(30., -4.));
        while answer_rim(&mut s).is_some() {}
        let first_side = placed(&s);
        assert!((mean_radius(&first_side) - RADIUS).abs() < 2.);

        let mut moved = s.engine.document().scene().occurrence(second_layer).unwrap().clone();
        moved.offset = [5, 0];
        let edit = layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, second_layer, Some(moved)).unwrap());
        s.engine.apply_edit(edit).unwrap();
        frame(&mut s);
        assert!(s.engine.backend().outline_map_wish.is_none(), "unrelated layer edit keeps cached map");
        assert_eq!(s.engine.backend().outline_map_requests, requests_before);

        click(&mut s, on_disc(60., -4.));
        while answer_rim(&mut s).is_some() {}
        let second_side = &placed(&s)[first_side.len()..];
        assert!((mean_radius(second_side) - RADIUS).abs() < 2., "unrelated layer edit keeps pinned map: {}", mean_radius(second_side));
    }

    #[test]
    fn an_off_center_non_square_crop_guides_inside_and_falls_back_past_its_edge() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        s.set_viewport([420., 240.], [420, 240]).unwrap();
        s.state.camera.zoom_to(1.).unwrap();
        s.state.camera.place([660., 500.], [210., 120.]);
        s.state.camera.revision += 1;
        frame(&mut s);
        let wish = s.engine.backend().outline_map_wish.clone().expect("crop wish");
        assert_eq!(wish.region, [450, 380, 420, 240]);
        deliver_rim_map(&mut s);
        assert!(s.engine.backend().outline_map_wish.is_none());

        draw_rim_hand(&mut s, -20., 20.);
        land_all_rim(&mut s);
        let inside = selection(&s).unwrap();
        let arc: Vec<Point> = inside.iter().copied().filter(|p| p.x > CENTER + 170.).collect();
        assert!((mean_radius(&arc) - RADIUS).abs() < 2., "off-center non-square crop guides to rim: {}", mean_radius(&arc));

        let crossing: Vec<[f32; 2]> = (0..=90).map(|step| on_disc(35. + 55. * step as f32 / 90., -4.)).collect();
        send(&mut s, PenPhase::Down, crossing[0]);
        for &at in &crossing[1..] { pen_at(&mut s, 1, PenPhase::Move, at); }
        send(&mut s, PenPhase::Up, crossing[crossing.len() - 1]);
        land_all_rim(&mut s);
        let out = selection(&s).unwrap();
        let below_crop: Vec<Point> = out.iter().copied().filter(|p| p.y > 640.).collect();
        assert!(!below_crop.is_empty());
        assert!((mean_radius(&below_crop) - (RADIUS - 8.)).abs() < 2., "rows past crop edge fall back to colors: {}", mean_radius(&below_crop));
        assert!(out.iter().filter(|p| (p.y - 620.).abs() < 1.5).count() < out.len() / 5, "crop edge never acts as a border");
    }

    #[test]
    fn outline_map_making_and_reusing_enforce_both_sides_of_every_limit() {
        let mut big = session(Platform::Gtk);
        big.discard_closed_document(layer_core::Document::new(
            layer_core::PortableId::random(), 6000, 6000,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        ), crate::BeginSource::Clean, false);
        invoke(&mut big, CommandId::Lasso);
        invoke(&mut big, CommandId::SelectionSnap);
        big.set_viewport([6000., 6000.], [6000, 6000]).unwrap();
        big.state.camera.zoom_to(1.).unwrap();
        big.state.camera.place([3000., 3000.], [3000., 3000.]);
        frame(&mut big);

        big.dispatch(UiAction::SetToolSetting { id: "selection_snap_distance".into(), value: 7. }).unwrap();
        frame(&mut big);
        assert!(big.engine.backend().outline_map_wish.is_none(), "fresh cell 7.81 > 7 skips making a map");

        big.dispatch(UiAction::SetToolSetting { id: "selection_snap_distance".into(), value: 8. }).unwrap();
        frame(&mut big);
        let full_wish = big.engine.backend().outline_map_wish.clone().expect("fresh cell 7.81 <= 8 makes a map");
        assert_eq!(full_wish.region, [0, 0, 6000, 6000]);
        let full_map = layer_render::OutlineMap {
            source: full_wish.source.clone(),
            map: rim_edge_map([0, 0, 6000, 6000], 768),
        };
        big.engine.backend_mut().outline_map_reply = Some(full_map.clone());
        frame(&mut big);
        assert!(big.engine.backend().outline_map_wish.is_none());

        big.set_viewport([4200., 4200.], [4200, 4200]).unwrap();
        big.state.camera.zoom_to(1.).unwrap();
        big.state.camera.place([3000., 3000.], [2100., 2100.]);
        frame(&mut big);
        assert!(big.engine.backend().outline_map_wish.is_none(), "cached 7.81 <= 1.5 * 5.47 and <= 8 is reused");
        assert!(big.lasso_outline_map(8.).is_some());

        big.dispatch(UiAction::SetToolSetting { id: "selection_snap_distance".into(), value: 7. }).unwrap();
        frame(&mut big);
        assert!(big.lasso_outline_map(7.).is_none(), "cached 7.81 > 7 is not used");
        assert_eq!(big.engine.backend().outline_map_wish.as_ref().map(|w| w.region), Some([900, 900, 4200, 4200]), "fresh 5.47 <= 7 requests a new map");

        big.dispatch(UiAction::SetToolSetting { id: "selection_snap_distance".into(), value: 5. }).unwrap();
        frame(&mut big);
        assert!(big.lasso_outline_map(5.).is_none());
        assert!(big.engine.backend().outline_map_wish.is_none(), "fresh 5.47 > 5 skips making a map");

        big.dispatch(UiAction::SetToolSetting { id: "selection_snap_distance".into(), value: 16. }).unwrap();
        big.set_viewport([3800., 3800.], [3800, 3800]).unwrap();
        big.state.camera.zoom_to(1.).unwrap();
        big.state.camera.place([3000., 3000.], [1900., 1900.]);
        frame(&mut big);
        assert!(big.lasso_outline_map(16.).is_none(), "cached 7.81 > 1.5 * 4.95 fails 1.5x limit");
        assert_eq!(big.engine.backend().outline_map_wish.as_ref().map(|w| w.region), Some([1100, 1100, 3800, 3800]));

        big.set_viewport([400., 400.], [400, 400]).unwrap();
        big.state.camera.zoom_to(1.).unwrap();
        big.state.camera.place([450., 450.], [200., 200.]);
        frame(&mut big);
        let source = big.snap_reading_source().unwrap();
        big.engine.backend_mut().outline_map_reply = Some(layer_render::OutlineMap {
            source: source.clone(),
            map: rim_edge_map([200, 200, 500, 500], 768),
        });
        frame(&mut big);
        assert!(big.engine.backend().outline_map_wish.is_none());
        let requests = big.engine.backend().outline_map_requests;

        big.state.camera.place([410., 410.], [200., 200.]);
        frame(&mut big);
        assert!(big.engine.backend().outline_map_wish.is_none(), "pan inside cached map reuses it");
        assert_eq!(big.engine.backend().outline_map_requests, requests);

        big.state.camera.place([390., 410.], [200., 200.]);
        frame(&mut big);
        assert_eq!(big.engine.backend().outline_map_wish.as_ref().map(|w| w.region), Some([190, 210, 400, 400]), "pan outside cached map starts a new one");
        assert!(big.engine.backend().outline_map_requests > requests);

        big.engine.backend_mut().outline_map_reply = Some(layer_render::OutlineMap {
            source,
            map: rim_edge_map([200, 200, 500, 500], 768),
        });
        frame(&mut big);
        assert!(big.engine.backend().outline_map_wish.is_some(), "late map for old view is dropped");

        let _ = big.quick_pinch_from(big.state.camera.clone(), false, 10);
        assert!(big.animating_view());
        frame(&mut big);
        assert!(big.engine.backend().outline_map_wish.is_none(), "moving view pauses/drops outline map wish");

        big.navigation.pinch = None;
        invoke(&mut big, CommandId::SelectionSnap);
        frame(&mut big);
        assert!(big.engine.backend().outline_map_wish.is_none(), "Snap off clears wish");

        invoke(&mut big, CommandId::PolygonSelect);
        invoke(&mut big, CommandId::SelectionSnap);
        frame(&mut big);
        assert!(big.engine.backend().outline_map_wish.is_some());
        invoke(&mut big, CommandId::SelectionConstrainAngles);
        frame(&mut big);
        assert!(big.engine.backend().outline_map_wish.is_none(), "constrain angles clears wish");

        invoke(&mut big, CommandId::SelectionBrush);
        invoke(&mut big, CommandId::SelectionSnap);
        frame(&mut big);
        assert!(big.engine.backend().outline_map_wish.is_none());
        assert!(big.engine.backend().look_wish.as_ref().is_some_and(|w| w.stroke == 0 && w.points.is_empty()), "Paint selection pre-reads the whole page when Snap turns on");
    }

    #[test]
    fn first_tap_held_while_a_map_arrives_keeps_that_lasso_without_it_and_next_uses_it() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::ActualPixels);
        frame(&mut s);
        assert!(s.engine.backend().outline_map_wish.as_ref().is_some_and(|w| !w.paused));

        send(&mut s, PenPhase::Down, on_disc(0., -4.));
        assert!(s.engine.backend().outline_map_wish.as_ref().is_some_and(|w| w.paused), "first polygon press pauses map making");
        deliver_rim_map(&mut s);
        assert!(s.engine.backend().outline_map_wish.is_none(), "cached map satisfies wish");
        send(&mut s, PenPhase::Up, on_disc(0., -4.));

        click(&mut s, on_disc(30., -4.));
        click(&mut s, on_disc(60., -4.));
        while answer_rim(&mut s).is_some() {}
        let first_arc = placed(&s);
        assert!((mean_radius(&first_arc) - (RADIUS - 8.)).abs() < 2., "first polygon stayed colors-only: {}", mean_radius(&first_arc));
        click(&mut s, on_disc(0., -4.));
        land_all_rim(&mut s);

        click(&mut s, on_disc(0., -4.));
        click(&mut s, on_disc(30., -4.));
        click(&mut s, on_disc(60., -4.));
        while answer_rim(&mut s).is_some() {}
        let second_arc = placed(&s);
        assert!((mean_radius(&second_arc) - RADIUS).abs() < 2., "next polygon uses cached map: {}", mean_radius(&second_arc));
        click(&mut s, on_disc(0., -4.));
        land_all_rim(&mut s);
    }

    #[test]
    fn a_subtract_stroke_queued_behind_an_edit_keeps_its_pen_down_map_and_undoes_cleanly() {
        let mut without_map = snapping(Platform::Gtk, CommandId::Lasso);
        invoke(&mut without_map, CommandId::ActualPixels);
        frame(&mut without_map);
        draw_rim_hand(&mut without_map, 0., 180.);
        invoke(&mut without_map, CommandId::InvertSelection);
        invoke(&mut without_map, CommandId::SelectionSubtract);
        draw_rim_hand(&mut without_map, 180., 360.);
        assert!(!without_map.deferred_edits.is_empty());

        deliver_rim_map(&mut without_map);
        while !selected(&without_map) { assert!(answer_rim(&mut without_map).is_some()); }
        while without_map.engine.backend().region_requests.is_empty() { assert!(land_rim(&mut without_map)); }
        let layer_render::RegionSource::Selection(poly) = without_map.engine.backend().region_requests.last().unwrap().source.clone() else { panic!() };
        let sub_arc: Vec<Point> = poly.contours()[0].iter().copied().filter(|p| p.y < CENTER - 40.).collect();
        assert!((mean_radius(&sub_arc) - (RADIUS - 8.)).abs() < 2., "queued subtract stroke kept pen-down None: {}", mean_radius(&sub_arc));
        land_all_rim(&mut without_map);
        assert_eq!(without_map.engine.undo_len(), 3);
        for left in [2, 1, 0] {
            invoke(&mut without_map, CommandId::Undo);
            assert_eq!(without_map.engine.undo_len(), left);
        }
        assert!(!selected(&without_map));

        let mut with_map = snapping(Platform::Gtk, CommandId::Lasso);
        invoke(&mut with_map, CommandId::ActualPixels);
        frame(&mut with_map);
        deliver_rim_map(&mut with_map);
        draw_rim_hand(&mut with_map, 0., 180.);
        invoke(&mut with_map, CommandId::InvertSelection);
        invoke(&mut with_map, CommandId::SelectionSubtract);
        draw_rim_hand(&mut with_map, 180., 360.);
        assert!(!with_map.deferred_edits.is_empty());

        with_map.region_tools.outline_map = None;
        while !selected(&with_map) { assert!(answer_rim(&mut with_map).is_some()); }
        while with_map.engine.backend().region_requests.is_empty() { assert!(land_rim(&mut with_map)); }
        let layer_render::RegionSource::Selection(poly) = with_map.engine.backend().region_requests.last().unwrap().source.clone() else { panic!() };
        let sub_arc: Vec<Point> = poly.contours()[0].iter().copied().filter(|p| p.y < CENTER - 40.).collect();
        assert!((mean_radius(&sub_arc) - RADIUS).abs() < 2., "queued subtract stroke kept pen-down map: {}", mean_radius(&sub_arc));
        land_all_rim(&mut with_map);
        assert_eq!(with_map.engine.undo_len(), 3);
        for left in [2, 1, 0] {
            invoke(&mut with_map, CommandId::Undo);
            assert_eq!(with_map.engine.undo_len(), left);
        }
    }

    #[test]
    fn undo_of_a_layer_move_refuses_a_late_map_and_undo_of_a_selection_keeps_the_map() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        invoke(&mut s, CommandId::ActualPixels);
        frame(&mut s);

        let owner = s.engine.document().working.occurrence.unwrap();
        let mut moved = s.engine.document().scene().occurrence(owner).unwrap().clone();
        moved.offset = [12, 0];
        let edit = layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, owner, Some(moved)).unwrap());
        s.engine.apply_edit(edit).unwrap();
        frame(&mut s);
        let moved_wish = s.engine.backend().outline_map_wish.clone().expect("wish for moved layer");

        invoke(&mut s, CommandId::Undo);
        s.engine.backend_mut().outline_map_reply = Some(layer_render::OutlineMap {
            source: moved_wish.source,
            map: rim_edge_map(moved_wish.region, 768),
        });
        frame(&mut s);
        assert!(s.region_tools.outline_map.is_none(), "late map for undone layer move is refused");
        assert!(s.engine.backend().outline_map_wish.is_some());

        deliver_rim_map(&mut s);
        assert!(s.region_tools.outline_map.is_some());
        assert!(s.engine.backend().outline_map_wish.is_none());
        let requests_before = s.engine.backend().outline_map_requests;

        let poly = layer_core::Selection::polygon(vec![
            Point { x: 100., y: 100. },
            Point { x: 200., y: 100. },
            Point { x: 150., y: 200. },
        ]).unwrap();
        s.set_mask_coverage(layer_core::SelectionTarget::Current, poly).unwrap();
        frame(&mut s);
        assert!(s.region_tools.outline_map.is_some());
        invoke(&mut s, CommandId::Undo);
        frame(&mut s);
        assert!(s.region_tools.outline_map.is_some(), "undo of a selection only keeps the cached map");
        assert!(s.engine.backend().outline_map_wish.is_none());
        assert_eq!(s.engine.backend().outline_map_requests, requests_before);
    }

    #[test]
    fn zooming_in_during_a_cornered_lasso_keeps_placed_sides_and_uses_colors_for_new_ones() {
        let mut s = session(Platform::Gtk);
        s.discard_closed_document(layer_core::Document::new(
            layer_core::PortableId::random(), 6144, 6144,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        ), crate::BeginSource::Clean, false);
        invoke(&mut s, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::SelectionSnap);
        s.dispatch(UiAction::SetToolSetting { id: "selection_snap_distance".into(), value: 28. }).unwrap();
        s.set_viewport([6144., 6144.], [6144, 6144]).unwrap();
        s.state.camera.zoom_to(1.).unwrap();
        s.state.camera.place([3072., 3072.], [3072., 3072.]);
        frame(&mut s);

        let center = 3072f32;
        let radius = 200f32;
        let at_angle = |deg: f32, away: f32| {
            let a = deg.to_radians();
            [center + (radius + away) * a.cos(), center + (radius + away) * a.sin()]
        };
        let rim_at = |strip: &layer_render::EdgeStrip| -> Vec<[f32; 4]> {
            let side = strip.side as i32;
            strip.rows.iter().flat_map(|&[x, y, nx, ny]| (-side..=side).map(move |column| {
                let away = column as f32 * strip.spacing;
                let d = ((x + nx * away) - center).hypot((y + ny * away) - center);
                let inside = if d > radius { 0. } else if d > radius - 8. { 0.28 } else { 1. };
                [30. + 45. * inside, -10. + 35. * inside, 20. - 50. * inside, 100.]
            })).collect()
        };
        let answer_big = |s: &mut UiSession<Recorder>| -> bool {
            let Some(request) = std::mem::take(&mut s.engine.backend_mut().strip_requests).pop() else { return false; };
            s.engine.backend_mut().region_output = Some(layer_render::RegionOutput::EdgeStrip {
                request_id: request.request_id,
                colors: rim_at(&request.strip),
            });
            frame(s);
            true
        };

        let wish = s.engine.backend().outline_map_wish.clone().expect("wish at zoom 1");
        let [rx, ry, rw, rh] = wish.region;
        let scale = [768. / rw as f32, 768. / rh as f32];
        let mut cells = vec![0u8; 768 * 768];
        for cy in 0..768u32 {
            let y = ry as f32 + (cy as f32 + 0.5) / scale[1] - 0.5;
            for cx in 0..768u32 {
                let x = rx as f32 + (cx as f32 + 0.5) / scale[0] - 0.5;
                let d = ((x - center).hypot(y - center) - radius).abs();
                cells[(cy * 768 + cx) as usize] = ((-(d * d) / (2. * 3.6 * 3.6)).exp() * 255.).round().clamp(0., 255.) as u8;
            }
        }
        s.engine.backend_mut().outline_map_reply = Some(layer_render::OutlineMap {
            source: wish.source,
            map: std::sync::Arc::new(layer_engine::EdgeMap::new(cells, 768, 768, [rx as f32, ry as f32], scale).unwrap()),
        });
        frame(&mut s);

        click(&mut s, at_angle(0., -5.));
        click(&mut s, at_angle(30., -5.));
        while answer_big(&mut s) {}
        let first_side = placed(&s);
        let first_r = first_side.iter().map(|p| (p.x - center).hypot(p.y - center)).sum::<f32>() / first_side.len() as f32;
        assert!((first_r - radius).abs() < 2.5, "first side at zoom 1 uses map: {first_r}");

        s.state.camera.zoom_to(4.).unwrap();
        s.state.camera.place([center, center], [3072., 3072.]);
        s.state.camera.revision += 1;
        frame(&mut s);
        assert!(s.lasso_snap_distance().unwrap() < 8.);

        click(&mut s, at_angle(60., -5.));
        while answer_big(&mut s) {}
        let all = placed(&s);
        assert!(all.starts_with(&first_side), "placed side stays after 4x zoom");
        let second_side = &all[first_side.len()..];
        let second_r = second_side.iter().map(|p| (p.x - center).hypot(p.y - center)).sum::<f32>() / second_side.len() as f32;
        assert!((second_r - (radius - 8.)).abs() < 2.5, "new side after 4x zoom uses colors only: {second_r}");
        let corner = *all.last().unwrap();
        let corner_r = (corner.x - center).hypot(corner.y - center);
        assert!((corner_r - (radius - 8.)).abs() < 2.5, "new corner after 4x zoom uses colors only: {corner_r}");
    }

    #[test]
    fn a_turned_off_center_view_wishes_a_region_covering_all_four_corners() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        s.set_viewport([400., 300.], [400, 300]).unwrap();
        s.state.camera.zoom_to(1.5).unwrap();
        s.state.camera.rotation = 37f32.to_radians();
        s.state.camera.place([620., 430.], [200., 150.]);
        s.state.camera.revision += 1;
        frame(&mut s);

        let wish = s.engine.backend().outline_map_wish.clone().expect("turned view wishes map");
        let [rx, ry, rw, rh] = wish.region;
        let extent = s.engine.document().composition().size;
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for corner in [[0., 0.], [400., 0.], [0., 300.], [400., 300.]] {
            let p = s.state.camera.surface_to_document64(corner);
            let cx = p[0].clamp(0., f64::from(extent[0]));
            let cy = p[1].clamp(0., f64::from(extent[1]));
            assert!(cx >= f64::from(rx) && cx <= f64::from(rx + rw), "corner x {cx} inside [{rx}, {}]", rx + rw);
            assert!(cy >= f64::from(ry) && cy <= f64::from(ry + rh), "corner y {cy} inside [{ry}, {}]", ry + rh);
            min_x = min_x.min(cx);
            min_y = min_y.min(cy);
            max_x = max_x.max(cx);
            max_y = max_y.max(cy);
        }
        assert!((f64::from(rx) - min_x.floor()).abs() < 1e-6);
        assert!((f64::from(ry) - min_y.floor()).abs() < 1e-6);
        assert!((f64::from(rx + rw) - max_x.ceil()).abs() < 1e-6);
        assert!((f64::from(ry + rh) - max_y.ceil()).abs() < 1e-6);
    }

    #[test]
    fn losing_a_map_or_changing_artwork_drops_the_cached_hover_preview() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::ActualPixels);
        frame(&mut s);
        deliver_rim_map(&mut s);

        click(&mut s, on_disc(0., -4.));
        while answer_rim(&mut s).is_some() {}
        let target = on_disc(35., -4.);
        hover(&mut s, target);
        while answer_rim(&mut s).is_some() {}
        let guided_hover = s.selection_outline();
        let guided_mid: Vec<Point> = guided_hover.iter().copied().filter(|p| p.y > CENTER + 20. && p.y < CENTER + 90.).collect();
        assert!((mean_radius(&guided_mid) - RADIUS).abs() < 2., "hover used map: {}", mean_radius(&guided_mid));

        let owner = s.engine.document().working.occurrence.unwrap();
        let mut moved = s.engine.document().scene().occurrence(owner).unwrap().clone();
        moved.offset = [2, 0];
        let edit = layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, owner, Some(moved)).unwrap());
        s.engine.apply_edit(edit).unwrap();
        frame(&mut s);
        assert!(answer_rim(&mut s).is_some(), "artwork change invalidates cached hover and re-asks");
        while answer_rim(&mut s).is_some() {}
        let plain_hover = s.selection_outline();
        let plain_mid: Vec<Point> = plain_hover.iter().copied().filter(|p| p.y > CENTER + 20. && p.y < CENTER + 90.).collect();
        assert!((mean_radius(&plain_mid) - (RADIUS - 8.)).abs() < 2., "re-solved hover uses colors only: {}", mean_radius(&plain_mid));
    }

    #[test]
    fn an_animated_drawing_asks_for_no_outline_map_and_keeps_paint_selection_source_unchanged() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        invoke(&mut s, CommandId::ActualPixels);
        frame(&mut s);
        deliver_rim_map(&mut s);
        assert!(s.lasso_outline_map(16.).is_some());

        s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "film_grain".into() } }).unwrap();
        let effect = s.engine.document().working.occurrence.unwrap();
        s.dispatch(UiAction::Effect {
            action: EffectAction::Set { layer: occurrence_token(effect), key: "animate".into(), value: layer_core::EffectValue::Toggle(true) },
        }).unwrap();
        s.frame(1, 1).unwrap();
        assert!(s.engine.document().has_animated_effects());
        assert!(s.engine.backend().outline_map_wish.is_none(), "animated drawing asks for no outline map");
        assert!(s.lasso_outline_map(16.).is_none(), "animated drawing uses colors alone");

        let before = s.snap_reading_source().unwrap();
        s.frame(5_000_000_000, 5_000_000_000).unwrap();
        assert!(s.engine.animation_time() > 0.);
        let after = s.snap_reading_source().unwrap();
        assert_eq!(before, after, "Paint selection's reading source is unchanged across animation ticks");
        assert!(s.engine.backend().outline_map_wish.is_none());
    }

    #[test]
    fn hovering_on_a_large_document_skips_redundant_outline_map_syncs() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::ActualPixels);
        for _ in 1..200 {
            invoke(&mut s, CommandId::AddLayer);
        }
        frame(&mut s);
        deliver_rim_map(&mut s);
        let key_before = s.region_tools.outline_map_key;
        let reqs_before = s.engine.backend().outline_map_requests;
        for i in 0..50 {
            hover(&mut s, on_disc(i as f32, -4.));
            frame(&mut s);
        }
        assert_eq!(s.region_tools.outline_map_key, key_before);
        assert_eq!(s.engine.backend().outline_map_requests, reqs_before);

        click(&mut s, on_disc(0., -4.));
        while answer_rim(&mut s).is_some() {}
        let snapshot_of = |source: &layer_render::RegionSource| -> *const layer_core::SceneSnapshot {
            match source {
                layer_render::RegionSource::Scene { snapshot, .. } => std::sync::Arc::as_ptr(snapshot),
                _ => panic!("expected Scene region source"),
            }
        };
        let mut first_snap = None;
        for i in 1..=10 {
            hover(&mut s, on_disc(i as f32 * 4., -4.));
            let request = s.engine.backend().strip_requests.last().expect("hover strip requested").clone();
            let ptr = snapshot_of(&request.source);
            let first = *first_snap.get_or_insert(ptr);
            assert_eq!(ptr, first, "hover strip {i} must reuse the same SceneSnapshot pointer");
            assert!(answer_rim(&mut s).is_some());
            while answer_rim(&mut s).is_some() {}
            let map_ptr = snapshot_of(&s.region_tools.lines.open().unwrap().map.as_ref().unwrap().source);
            assert_eq!(map_ptr, first, "open line map must keep the same SceneSnapshot pointer for O(1) checks");
        }

        let owner = s.engine.document().working.occurrence.unwrap();
        let mut renamed = s.engine.document().scene().occurrence(owner).unwrap().clone();
        renamed.name = "Renamed".into();
        let rename_edit = layer_core::Edit::Occurrence(
            layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, owner, Some(renamed)).unwrap(),
        );
        s.engine.apply_edit(rename_edit).unwrap();
        frame(&mut s);
        hover(&mut s, on_disc(50., -4.));
        let after_rename = snapshot_of(&s.engine.backend().strip_requests.last().unwrap().source);
        assert_ne!(after_rename, first_snap.unwrap());
        while answer_rim(&mut s).is_some() {}
        assert_eq!(snapshot_of(&s.region_tools.lines.open().unwrap().map.as_ref().unwrap().source), after_rename);
        hover(&mut s, on_disc(56., -4.));
        assert_eq!(snapshot_of(&s.engine.backend().strip_requests.last().unwrap().source), after_rename);
        while answer_rim(&mut s).is_some() {}

        let mut moved = s.engine.document().scene().occurrence(owner).unwrap().clone();
        moved.offset = [6, 0];
        let edit = layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&s.engine.document().artwork.occurrences, owner, Some(moved)).unwrap());
        s.engine.apply_edit(edit).unwrap();
        frame(&mut s);
        assert!(s.region_tools.lines.open().unwrap().map.is_none(), "artwork change invalidates open line map");
    }

    #[test]
    fn constrained_first_polygon_tap_preserves_first_down_map_choice() {
        let mut s = snapping(Platform::Gtk, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::ActualPixels);
        frame(&mut s);
        assert!(s.region_tools.outline_map.is_none());

        send(&mut s, PenPhase::Down, on_disc(0., -4.));
        s.interaction.modifiers.shift = true;
        send(&mut s, PenPhase::Up, on_disc(0., -4.));
        s.interaction.modifiers.shift = false;
        frame(&mut s);
        assert!(s.region_tools.lines.open().is_none(), "constrained first tap leaves no open SnappedLine yet");

        deliver_rim_map(&mut s);
        click(&mut s, on_disc(30., -4.));
        click(&mut s, on_disc(60., -4.));
        while answer_rim(&mut s).is_some() {}
        let arc_without = placed(&s);
        assert!(
            (mean_radius(&arc_without) - (RADIUS - 8.)).abs() < 2.,
            "polygon started without map must stay colors-only even after constrained first tap: {}",
            mean_radius(&arc_without)
        );
        click(&mut s, on_disc(0., -4.));
        land_all_rim(&mut s);

        let mut s2 = snapping(Platform::Gtk, CommandId::PolygonSelect);
        invoke(&mut s2, CommandId::ActualPixels);
        frame(&mut s2);
        deliver_rim_map(&mut s2);

        send(&mut s2, PenPhase::Down, on_disc(0., -4.));
        s2.interaction.modifiers.shift = true;
        send(&mut s2, PenPhase::Up, on_disc(0., -4.));
        s2.interaction.modifiers.shift = false;
        s2.region_tools.outline_map = None;

        click(&mut s2, on_disc(30., -4.));
        click(&mut s2, on_disc(60., -4.));
        while answer_rim(&mut s2).is_some() {}
        let arc_with = placed(&s2);
        assert!(
            (mean_radius(&arc_with) - RADIUS).abs() < 2.,
            "polygon started with map must keep first-down map even if cache drops during constrained first tap: {}",
            mean_radius(&arc_with)
        );
    }

    #[test]
    fn inactive_outline_map_cache_releases_removed_artwork_while_queued_lines_keep_theirs() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        invoke(&mut s, CommandId::ActualPixels);
        let source = layer_core::color::source::rgba8_source([64, 64], |_, _| [200, 80, 60, 255]);
        let image = layer_core::Image::from(source);
        let weak = std::sync::Arc::downgrade(image.storage());
        let (_photo, edit) = s.engine.document().create_object_layer_edit(
            "Photo",
            layer_core::authored::ImageObject::new(image),
            None,
            0,
        ).unwrap();
        s.layer_edit(edit).unwrap();
        frame(&mut s);
        deliver_rim_map(&mut s);
        assert!(s.region_tools.outline_map.is_some());
        assert!(weak.upgrade().is_some());

        invoke(&mut s, CommandId::Brush);
        frame(&mut s);
        assert!(s.region_tools.outline_map.is_some(), "switching away without editing keeps the cache");

        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::AddLayer);
        frame(&mut s);
        assert!(s.region_tools.outline_map.is_none(), "artwork edit while tool is inactive drops cached outline map");
        assert!(weak.upgrade().is_none(), "dropping idle cache releases old image artwork");

        invoke(&mut s, CommandId::Lasso);
        frame(&mut s);
        let source2 = layer_core::color::source::rgba8_source([64, 64], |_, _| [180, 90, 50, 255]);
        let image2 = layer_core::Image::from(source2);
        let weak2 = std::sync::Arc::downgrade(image2.storage());
        let (photo2, edit2) = s.engine.document().create_object_layer_edit(
            "Photo2",
            layer_core::authored::ImageObject::new(image2),
            None,
            0,
        ).unwrap();
        s.layer_edit(edit2).unwrap();
        frame(&mut s);
        deliver_rim_map(&mut s);
        draw_rim_hand(&mut s, 0., 180.);
        assert!(s.region_tools.lines.waiting());

        s.select_brush(layer_core::DefaultBrushPreset::Paintbrush as u32).unwrap();
        let extra_layer = s.engine.document().move_layers_edit(&[(photo2, [1, 0])]).unwrap();
        s.engine.apply_edit(extra_layer).unwrap();
        frame(&mut s);
        assert!(s.region_tools.outline_map.is_none(), "idle cache drops on edit");
        assert!(weak2.upgrade().is_some(), "queued snapped line keeps its own map until settled");
        land_all_rim(&mut s);
        while s.engine.document().scene().occurrence(photo2).is_some() {
            s.engine.undo().unwrap();
        }
        invoke(&mut s, CommandId::AddLayer);
        frame(&mut s);
        assert!(weak2.upgrade().is_none(), "once queued line finishes and history releases it, old image is released");
    }

    #[test]
    fn moving_a_parent_group_invalidates_editing_outline_map_for_child_image_object() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        invoke(&mut s, CommandId::ActualPixels);
        s.dispatch(UiAction::Layer { action: LayerAction::New { group: true, clipped: false } }).unwrap();
        let group = s.engine.document().working.occurrence.unwrap();
        let image = layer_core::authored::ImageObject::new(
            layer_core::color::source::rgba8_source([64, 64], |_, _| [200, 60, 40, 255]).into(),
        );
        let (photo, edit) = s.engine.document().create_object_layer_edit("Photo", image, Some(group), 0).unwrap();
        s.engine.apply_edit(edit).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: crate::session::occurrence_token(photo), mask: false } }).unwrap();
        invoke(&mut s, CommandId::SelectionEditing);
        frame(&mut s);
        deliver_rim_map(&mut s);
        assert!(s.engine.backend().outline_map_wish.is_none());

        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: crate::session::occurrence_token(group), mask: false } }).unwrap();
        let move_edit = s.engine.document().move_layers_edit(&[(group, [24, 0])]).unwrap();
        s.engine.apply_edit(move_edit).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: crate::session::occurrence_token(photo), mask: false } }).unwrap();
        frame(&mut s);
        assert!(s.engine.backend().outline_map_wish.is_some(), "moving only the parent group must invalidate Editing outline map");
    }

    #[test]
    fn active_reference_map_releases_removed_unrelated_artwork_and_animation_drops_kept_map() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        invoke(&mut s, CommandId::ActualPixels);
        let base_layer = s.engine.document().working.occurrence.unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Reference { id: crate::session::occurrence_token(base_layer) } }).unwrap();
        invoke(&mut s, CommandId::SelectionReference);

        let img1 = layer_core::Image::from(layer_core::color::source::rgba8_source([64, 64], |_, _| [200, 80, 60, 255]));
        let weak1 = std::sync::Arc::downgrade(img1.storage());
        let (_photo1, edit1) = s.engine.document().create_object_layer_edit(
            "Unrelated1",
            layer_core::authored::ImageObject::new(img1),
            None,
            0,
        ).unwrap();
        s.layer_edit(edit1).unwrap();
        frame(&mut s);
        deliver_rim_map(&mut s);
        let map_ptr = std::sync::Arc::as_ptr(&s.region_tools.outline_map.as_ref().unwrap().2.map);
        let reqs_before = s.engine.backend().outline_map_requests;
        assert!(weak1.upgrade().is_some());

        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::AddLayer);
        frame(&mut s);
        assert!(weak1.upgrade().is_none(), "equal kept Reference map must take over the new source and release removed unrelated artwork");
        let (_, rev, kept) = s.region_tools.outline_map.as_ref().expect("equal Reference map stays cached");
        assert_eq!(*rev, s.engine.document().revision);
        assert_eq!(std::sync::Arc::as_ptr(&kept.map), map_ptr);
        assert_eq!(s.engine.backend().outline_map_requests, reqs_before);

        s.region_tools.outline_map = None;
        s.region_tools.outline_map_key = None;
        let img2 = layer_core::Image::from(layer_core::color::source::rgba8_source([64, 64], |_, _| [180, 90, 50, 255]));
        let weak2 = std::sync::Arc::downgrade(img2.storage());
        let (_photo2, edit2) = s.engine.document().create_object_layer_edit(
            "Unrelated2",
            layer_core::authored::ImageObject::new(img2),
            None,
            0,
        ).unwrap();
        s.layer_edit(edit2).unwrap();
        frame(&mut s);
        let old_wish = s.engine.backend().outline_map_wish.clone().expect("wish holds snapshot with Unrelated2");

        invoke(&mut s, CommandId::Undo);
        invoke(&mut s, CommandId::AddLayer);
        s.engine.backend_mut().outline_map_reply = Some(layer_render::OutlineMap {
            source: old_wish.source,
            map: rim_edge_map(old_wish.region, layer_render::OUTLINE_MAP_SIDE),
        });
        frame(&mut s);
        assert!(s.region_tools.outline_map.is_some());
        assert!(weak2.upgrade().is_none(), "pickup must take over the current source instead of retaining an older snapshot");

        s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "film_grain".into() } }).unwrap();
        let effect = s.engine.document().working.occurrence.unwrap();
        s.dispatch(UiAction::Effect {
            action: EffectAction::Set {
                layer: crate::session::occurrence_token(effect),
                key: "animate".into(),
                value: layer_core::EffectValue::Toggle(true),
            },
        }).unwrap();
        frame(&mut s);
        assert!(s.engine.document().has_animated_effects());
        assert!(s.region_tools.outline_map.is_none(), "turning on animation must drop the unusable kept outline map");
    }

    #[test]
    fn enabling_lasso_snap_after_model_load_failure_retries_load() {
        for tool in [CommandId::Lasso, CommandId::PolygonSelect] {
            let mut s = session(Platform::Gtk);
            s.engine.backend_mut().object_weights_loaded = Some(false);
            invoke(&mut s, tool);
            invoke(&mut s, CommandId::SelectionSnap);
            invoke(&mut s, CommandId::ActualPixels);
            frame(&mut s);
            let req_id = s.state.requests.iter()
                .find(|req| matches!(req.kind, HostRequestKind::LoadSelectionModel))
                .expect("initial load request")
                .id;
            s.complete_selection_model_load(req_id, None).unwrap();
            assert!(s.region_tools.selection_model_failed);
            frame(&mut s);
            assert!(
                !s.state.requests.iter().any(|req| matches!(req.kind, HostRequestKind::LoadSelectionModel)),
                "{tool:?}: failed model load suppresses retries until Snap is turned on again"
            );

            invoke(&mut s, CommandId::SelectionSnap);
            assert!(!s.command(CommandId::SelectionSnap).selected);
            invoke(&mut s, CommandId::SelectionSnap);
            assert!(s.command(CommandId::SelectionSnap).selected);
            assert!(!s.region_tools.selection_model_failed, "{tool:?}: turning Snap on must clear selection_model_failed");
            frame(&mut s);
            assert!(
                s.state.requests.iter().any(|req| matches!(req.kind, HostRequestKind::LoadSelectionModel)),
                "{tool:?}: re-enabling Snap must request the selection model again"
            );
        }
    }

    #[test]
    fn inactive_tool_skips_outline_map_sync_after_clearing_previous_wish() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::Brush);
        frame(&mut s);
        assert!(s.region_tools.outline_map_key.is_none(), "ordinary painting leaves outline_map_key unset");
        assert_eq!(s.engine.backend().outline_map_requests, 0);

        invoke(&mut s, CommandId::Lasso);
        invoke(&mut s, CommandId::SelectionSnap);
        invoke(&mut s, CommandId::ActualPixels);
        frame(&mut s);
        assert!(s.region_tools.outline_map_key.is_some());
        assert!(s.engine.backend().outline_map_wish.is_some());

        invoke(&mut s, CommandId::Brush);
        frame(&mut s);
        assert!(s.engine.backend().outline_map_wish.is_none(), "leaving snapping lasso clears backend wish");
        assert!(s.region_tools.outline_map_key.is_none(), "leaving snapping lasso clears outline_map_key once");
    }

    #[test]
    fn snap_becoming_unavailable_after_edit_cancels_running_outline_map_wish() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        s.set_viewport([400., 400.], [400, 400]).unwrap();
        s.state.camera.zoom_to(1.).unwrap();
        s.state.camera.place([300., 300.], [200., 200.]);
        frame(&mut s);
        deliver_rim_map(&mut s);
        assert!(s.region_tools.outline_map.is_some());
        assert!(s.engine.backend().outline_map_wish.is_none());

        s.state.camera.place([750., 300.], [200., 200.]);
        frame(&mut s);
        assert!(s.region_tools.outline_map.is_some());
        assert!(s.engine.backend().outline_map_wish.is_some());

        s.engine.backend_mut().region_pixels = Some(1000 * 1000);
        invoke(&mut s, CommandId::CanvasSize);
        let id = s.state.layer_tools.canvas_size.as_ref().unwrap().id;
        s.dispatch(UiAction::CanvasSize { id, action: CanvasSizeAction::Width { value: 2000. } }).unwrap();
        s.dispatch(UiAction::CanvasSize { id, action: CanvasSizeAction::Apply }).unwrap();
        frame(&mut s);
        assert!(s.region_tools.outline_map.is_none());
        assert!(
            s.engine.backend().outline_map_wish.is_none(),
            "Snap becoming unavailable after resize must cancel the running outline map wish"
        );
    }

    #[test]
    fn a_moving_view_keeps_its_outline_map_and_asks_for_nothing() {
        let mut s = snapping(Platform::Gtk, CommandId::Lasso);
        s.set_viewport([400., 400.], [400, 400]).unwrap();
        s.state.camera.zoom_to(1.).unwrap();
        s.state.camera.place([300., 300.], [200., 200.]);
        frame(&mut s);
        assert!(s.engine.backend().outline_map_wish.is_some());

        let _ = s.quick_pinch_from(s.state.camera.clone(), false, 10);
        assert!(s.animating_view());
        for step in 1..=5 {
            s.state.camera.place([300. + step as f32 * 40., 300.], [200., 200.]);
            frame(&mut s);
            assert!(s.engine.backend().outline_map_wish.is_none());
            assert!(s.region_tools.outline_map_key.is_none(), "a moving view compares no pictures");
        }

        s.navigation.pinch = None;
        frame(&mut s);
        assert!(s.engine.backend().outline_map_wish.is_some());
        deliver_rim_map(&mut s);
        let map_ptr = std::sync::Arc::as_ptr(&s.region_tools.outline_map.as_ref().unwrap().2.map);

        let _ = s.quick_pinch_from(s.state.camera.clone(), false, 10);
        assert!(s.animating_view());
        for step in 1..=5 {
            s.state.camera.place([500. + step as f32 * 40., 300.], [200., 200.]);
            frame(&mut s);
            assert!(s.engine.backend().outline_map_wish.is_none());
            assert!(s.region_tools.outline_map_key.is_none(), "a moving view compares no pictures");
        }
        assert_eq!(
            std::sync::Arc::as_ptr(&s.region_tools.outline_map.as_ref().expect("cached map kept while moving").2.map),
            map_ptr
        );

        s.navigation.pinch = None;
        frame(&mut s);
        assert!(s.engine.backend().outline_map_wish.is_some(), "stopping outside cached map requests a new wish");
    }
}
