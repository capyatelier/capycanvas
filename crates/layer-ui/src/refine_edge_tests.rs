mod refine_edge_checks {
    use super::*;
    use super::refine_edge::{EDGE_SIZE, EDGE_WIDTH};
    use layer_core::{Selection, SelectionMode, SelectionPixels, SelectionShape, SelectionTarget, authored::{OccurrenceHandle, SourceTarget}};
    use layer_engine::ToolKind;
    use layer_render::{RefineEdgeResult, RegionOutput, RegionRequest, RegionResult, RegionSource};
    use std::{collections::VecDeque, ops::Range, sync::Arc};

    const WIDE: usize = 32;
    type Row = [u8; WIDE];
    const FOUND: u8 = 0x80;
    const OPENED: Range<usize> = 8..24;

    fn row(filled: Range<usize>, value: u8) -> Row {
        std::array::from_fn(|x| if filled.contains(&x) { value } else { 0 })
    }
    fn with(mut base: Row, filled: Range<usize>, value: u8) -> Row {
        base[filled].fill(value);
        base
    }
    fn pixels(row: Row) -> Arc<SelectionPixels> {
        let words: Vec<u32> = row.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let bounds = if row.iter().any(|v| *v > 0) { [0, 0, WIDE as u32, 1] } else { [0; 4] };
        Arc::new(SelectionPixels::bytes([WIDE as u32, 1], bounds, words).unwrap())
    }
    fn read(selection: &Selection) -> Row {
        let SelectionShape::Pixels(pixels) = &selection.shape else {
            assert_eq!(selection.shape, Selection::empty().shape);
            return row(0..0, 0);
        };
        let bytes: Vec<u8> = pixels.words().iter().flat_map(|word| word.to_le_bytes()).collect();
        bytes.try_into().unwrap()
    }
    fn resized(row: Row, radius: i32) -> Row {
        let reach = radius.unsigned_abs() as i32;
        std::array::from_fn(|x| {
            let near = (x as i32 - reach..=x as i32 + reach).map(|x| usize::try_from(x).ok().and_then(|x| row.get(x)).copied().unwrap_or(0));
            if radius < 0 { near.min() } else { near.max() }.unwrap()
        })
    }
    fn combined(left: Row, mode: SelectionMode, right: Row) -> Row {
        std::array::from_fn(|x| match mode {
            SelectionMode::Add => left[x].max(right[x]),
            SelectionMode::Subtract => left[x].min(255 - right[x]),
            SelectionMode::Intersect => left[x].min(right[x]),
            SelectionMode::New => right[x],
        })
    }
    fn found(request: &RegionRequest) -> Row {
        match (&request.source, &request.selection) {
            (RegionSource::Selection(right), Some(refinement)) => combined(read(refinement.previous.as_ref().unwrap()), refinement.mode, read(right)),
            (RegionSource::Modify(modify), None) => {
                let [outward, inward] = &modify.steps[..] else { panic!("a ring") };
                assert!(inward.subtract && !inward.chained);
                let original = read(&modify.selection);
                combined(resized(original, outward.resize), SelectionMode::Subtract, resized(original, inward.resize))
            }
            _ => panic!("areas combine selections"),
        }
    }

    struct Mode {
        s: UiSession<Recorder>,
        now: u64,
        answered: [usize; 2],
        lifted: VecDeque<Row>,
        captured: usize,
    }
    impl Mode {
        fn new() -> Self {
            let mut s = session(Platform::Gtk);
            s.layer_edit(canvas_bar_selection_edit(s.engine.document(), Some(Selection::pixels(pixels(row(OPENED, 255)))))).unwrap();
            Self { s, now: 10, answered: [0; 2], lifted: VecDeque::new(), captured: 0 }
        }
        fn open() -> Self {
            let mut mode = Self::new();
            invoke(&mut mode.s, CommandId::RefineEdge);
            mode
        }
        fn frame(&mut self) {
            self.now += 1;
            self.s.frame(self.now, self.now).unwrap();
        }
        fn requests(&self) -> [usize; 2] {
            let renderer = self.s.engine.backend();
            [renderer.region_requests.len(), renderer.refine_edge_requests.len()]
        }
        fn answer_area(&mut self) -> bool {
            let areas = self.requests()[0];
            if areas == self.answered[0] { return false; }
            self.answered[0] = areas;
            let request = self.s.engine.backend().region_requests[areas - 1].clone();
            self.s.renderer_mut().region_reply = Some(RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None,
                underfill: None, request_id: request.request_id, tonal_sample: None, pixels: pixels(found(&request)), placement: layer_core::Affine::IDENTITY });
            true
        }
        fn find_open_area(&mut self) -> layer_render::RefineEdgeRequest {
            for _ in 0..24 {
                self.frame();
                let solves = self.requests()[1];
                if solves > self.answered[1] { return self.s.engine.backend().refine_edge_requests[solves - 1].clone(); }
                self.answer_area();
            }
            panic!("no edge was requested");
        }
        fn answer(&mut self, request: &layer_render::RefineEdgeRequest, value: u8, finished: bool) {
            self.answered[1] = if finished { self.requests()[1] } else { self.answered[1] };
            let (opening, open) = (read(&request.opening), read(&request.open));
            let colors = (request.colors && finished).then(layer_core::raster::RasterRevision::default);
            self.s.renderer_mut().region_output = Some(RegionOutput::RefineEdge(RefineEdgeResult { request_id: request.request_id, colors, finished,
                pixels: pixels(std::array::from_fn(|x| if open[x] > 0 { value } else { opening[x] })) }));
            self.frame();
        }
        fn solve(&mut self) -> layer_render::RefineEdgeRequest {
            let request = self.find_open_area();
            self.answer(&request, FOUND, true);
            self.frame();
            request
        }
        fn send(&mut self, phase: PenPhase, tool: ToolKind) {
            let mut e = event(&self.s, self.now, phase, 1.);
            (e.surface_position, e.tool) = (Point { x: 100., y: 100. }, tool);
            self.s.pen(e);
            self.frame();
        }
        fn lift(&mut self, area: Range<usize>, tool: ToolKind) {
            self.lift_footprint(row(area, 255), tool);
        }
        fn lift_footprint(&mut self, footprint: Row, tool: ToolKind) {
            self.lifted.push_back(footprint);
            self.send(PenPhase::Down, tool);
            self.send(PenPhase::Up, tool);
        }
        fn capture(&mut self) -> bool {
            let Some(request_id) = self.finished().nth(self.captured) else { return false };
            self.captured += 1;
            let footprint = self.lifted.pop_front().unwrap();
            self.s.renderer_mut().selection_reply = Some(layer_render::SelectionPaintResult { changed: footprint != row(0..0, 0), request_id, pixels: pixels(footprint) });
            self.frame();
            true
        }
        fn finished(&self) -> impl Iterator<Item = u64> {
            self.s.engine.backend().selection_updates.iter().filter(|u| u.finish).map(|u| u.id)
        }
        fn press_escape(&mut self) {
            for pressed in [true, false] { key(&mut self.s, "Escape", pressed, false, false); }
        }
        fn escape(&mut self) {
            self.press_escape();
            self.captured = self.finished().count();
            self.lifted.clear();
        }
        fn stroke_with(&mut self, area: Range<usize>, tool: ToolKind) {
            self.lift(area, tool);
            assert!(self.capture());
        }
        fn stroke(&mut self, brush: CommandId, area: Range<usize>) {
            invoke(&mut self.s, brush);
            self.stroke_with(area, ToolKind::Pen);
        }
        fn settle(&mut self) {
            for _ in 0..48 {
                for _ in 0..2 { self.frame(); }
                if self.capture() { continue; }
                if !self.s.region_tools.requesting() && !self.s.painted_selections.busy() && self.s.deferred_edits.is_empty() { return; }
                if self.requests()[1] > self.answered[1] {
                    let request = self.s.engine.backend().refine_edge_requests.last().unwrap().clone();
                    self.answer(&request, FOUND, true);
                } else {
                    self.answer_area();
                }
            }
            panic!("the edge never settled: requests {:?} answered {:?} painting {} deferred {} applying {:?}", self.requests(), self.answered,
                self.s.painted_selections.busy(), self.s.deferred_edits.len(), self.s.operation.edge.as_ref().map(|edge| (edge.applying, edge.brush, edge.view, edge.fringe)));
        }
        fn applied(mut self) -> Row {
            invoke(&mut self.s, CommandId::ApplyTransform);
            self.settle();
            assert!(!self.s.refining_edge());
            read(self.s.engine.document().working.selection.as_ref().unwrap())
        }
        fn refuse(&mut self, command: CommandId) -> String {
            self.s.dispatch(UiAction::Invoke { command }).unwrap_err()
        }
        fn source(&self) -> OccurrenceHandle {
            self.s.engine.document().working.occurrence.unwrap()
        }
        fn act(&mut self, action: LayerAction) {
            self.s.dispatch(UiAction::Layer { action }).unwrap();
        }
        fn change_picture(&mut self, layer: OccurrenceHandle) {
            let doc = self.s.engine.document();
            let Some(SourceTarget::Paint(handle)) = doc.scene().source_target(layer) else { panic!("a paint layer") };
            let mut changed = doc.artwork.paint.get(handle).unwrap().clone();
            changed.domain = [900, 900];
            let edit = layer_core::authored::RecordChange::replace(&doc.artwork.paint, handle, Some(changed)).unwrap();
            self.s.engine.apply_edit(layer_core::Edit::Paint(edit)).unwrap();
            self.s.refresh_document();
        }
        fn notice(&self) -> Option<&str> {
            self.s.state.notice.as_ref().map(|notice| notice.text.as_ref())
        }
        fn drag_width(&mut self, width: f32) {
            for (phase, value) in [(ContactPhase::Down, None), (ContactPhase::Move, Some(width)), (ContactPhase::Up, Some(width))] {
                self.s.dispatch(UiAction::ToolSettingContact { id: EDGE_WIDTH.into(), phase, value, gesture_id: 0 }).unwrap();
                if phase == ContactPhase::Move { for _ in 0..2 { self.frame(); } }
            }
        }
        fn press_bar(&mut self, command: CommandId) {
            let press = self.s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command }).unwrap();
            self.s.dispatch(press).unwrap();
            self.s.test_controls();
        }
        fn panel_width(phase: ContactPhase, value: f32) -> UiAction {
            UiAction::ToolSettingContact { id: EDGE_WIDTH.into(), phase, value: Some(value), gesture_id: 0 }
        }
        fn panel_slider(&mut self) -> ControlRef {
            self.s.test_controls().find_action(ControlSurface::ToolPanel, &Self::panel_width(ContactPhase::Down, 0.)).unwrap()
        }
        fn press_panel_slider(&mut self, slider: ControlRef, serial: u64, width: f32) -> ContactId {
            let (id, turn) = (UiSession::<Recorder>::test_contact_id(serial), self.s.state.phone.turn_generation);
            self.s.dispatch(ControlInput::down(slider, id, turn, Self::panel_width(ContactPhase::Down, width))).unwrap();
            id
        }
    }

    #[test]
    fn opening_and_cancelling_leaves_the_document_and_tool_as_they_were() {
        for strokes in [false, true] {
            let mut mode = Mode::new();
            invoke(&mut mode.s, CommandId::Lasso);
            let (tool, before, checkpoint) = (mode.s.layer_interaction.tool, mode.s.engine.document().clone(), mode.s.engine.checkpoint());
            invoke(&mut mode.s, CommandId::RefineEdge);
            assert_eq!(mode.s.layer_interaction.tool, LayerCanvasTool::RefineEdge);
            for (command, chosen) in [(CommandId::EdgeRefine, true), (CommandId::EdgeKeep, false), (CommandId::EdgeViewBelow, true), (CommandId::EdgeRemoveFringe, false)] {
                assert_eq!(mode.s.command(command).selected, chosen, "{command:?}");
            }
            assert_eq!(mode.s.state.tool_settings.iter().map(|c| (c.id, c.value)).collect::<Vec<_>>(), [(EDGE_SIZE, 32.), (EDGE_WIDTH, 0.)]);
            assert_eq!((mode.s.state.tool_set.groups.len(), mode.s.state.tool_set.subtools.len()), (0, 1));
            let views = mode.s.state.tool_settings_panel().rows.into_iter().find_map(|row| match row {
                crate::ToolPanelRow::Dropdown { id: "edge-view", items, .. } => Some(items),
                _ => None,
            }).unwrap();
            assert_eq!(views.iter().map(|item| item.label.as_ref()).collect::<Vec<_>>(), ["Original", "Overlay", "On Layers Below", "On Black", "On White", "Mask Only"]);
            if strokes {
                mode.stroke(CommandId::EdgeRefine, 6..10);
                mode.solve();
                mode.stroke(CommandId::EdgeRemove, 20..22);
            }
            invoke(&mut mode.s, CommandId::CancelTransform);
            mode.settle();
            assert!(!mode.s.operation.active());
            assert_eq!((mode.s.layer_interaction.tool, mode.s.engine.document(), mode.s.engine.checkpoint()), (tool, &before, checkpoint));
            assert!(mode.s.scene_preview_owner.is_none() && mode.s.engine.backend().fill_preview.is_none());
        }
    }

    #[test]
    fn keep_and_remove_hold_against_later_refine_strokes() {
        let mut mode = Mode::open();
        mode.stroke(CommandId::EdgeRefine, 6..10);
        let request = mode.solve();
        assert_eq!(read(&request.opening), row(OPENED, 255));
        assert_eq!(read(&request.open), row(6..10, 255));
        mode.stroke(CommandId::EdgeKeep, 4..7);
        mode.solve();
        mode.stroke(CommandId::EdgeRemove, 22..26);
        mode.solve();
        mode.stroke(CommandId::EdgeRefine, 0..WIDE);
        let request = mode.solve();
        assert_eq!(read(&request.open), with(with(row(0..WIDE, 255), 4..7, 0), 22..26, 0));
        let expected = with(with(row(0..WIDE, FOUND), 4..7, 255), 22..26, 0);
        assert_eq!(mode.applied(), expected);
    }

    #[test]
    fn alt_and_the_eraser_put_the_opening_edge_back() {
        for eraser in [false, true] {
            let mut mode = Mode::open();
            mode.stroke(CommandId::EdgeRefine, 4..12);
            mode.solve();
            mode.stroke(CommandId::EdgeRemove, 20..24);
            mode.solve();
            mode.stroke(CommandId::EdgeKeep, 26..28);
            mode.solve();
            mode.s.interaction.modifiers.alt = !eraser;
            mode.stroke_with(6..28, if eraser { ToolKind::Eraser } else { ToolKind::Pen });
            mode.s.interaction.modifiers.alt = false;
            let request = mode.solve();
            assert_eq!(read(&request.opening), row(OPENED, 255), "eraser {eraser}");
            assert_eq!(read(&request.open), row(4..6, 255), "eraser {eraser}");
            assert_eq!(mode.applied(), with(row(OPENED, 255), 4..6, FOUND));
        }
    }

    #[test]
    fn a_soft_eraser_stroke_puts_the_opening_edge_back_without_a_rim() {
        for (brush, spot) in [(CommandId::EdgeRemove, 12..16), (CommandId::EdgeKeep, 2..5)] {
            let mut mode = Mode::open();
            mode.stroke(brush, spot);
            mode.settle();
            mode.lift_footprint(with(row(1..18, 0x80), 2..16, 255), ToolKind::Eraser);
            mode.settle();
            assert_eq!(mode.applied(), row(OPENED, 255), "{brush:?}");
        }
    }

    #[test]
    fn edge_width_opens_a_third_as_far_inward_and_each_drag_is_one_step() {
        let mut mode = Mode::open();
        let set = |mode: &mut Mode, value| { mode.s.dispatch(UiAction::SetToolSetting { id: EDGE_WIDTH.into(), value }).unwrap(); };
        set(&mut mode, 6.);
        let ring = with(with(row(0..0, 0), 2..10, 255), 22..30, 255);
        assert_eq!(read(&mode.solve().open), ring);
        mode.stroke(CommandId::EdgeRefine, 14..18);
        assert_eq!(read(&mode.solve().open), with(ring, 14..18, 255), "strokes add to the width");
        set(&mut mode, 0.);
        assert_eq!(read(&mode.solve().open), row(14..18, 255));
        invoke(&mut mode.s, CommandId::Undo);
        assert_eq!(mode.s.state.tool_settings[1].value, 6.);
        assert_eq!(read(&mode.solve().open), with(ring, 14..18, 255));
        assert!(mode.s.dispatch(UiAction::SetToolSetting { id: EDGE_WIDTH.into(), value: 101. }).is_err());
    }

    #[test]
    fn undo_goes_back_one_stroke_and_stops_at_the_opening_state() {
        let mut mode = Mode::open();
        let (before, history) = (mode.s.engine.document().clone(), mode.s.engine.can_undo());
        assert!(!mode.s.command(CommandId::Undo).enabled);
        mode.stroke(CommandId::EdgeRefine, 6..10);
        mode.solve();
        mode.stroke(CommandId::EdgeRefine, 22..26);
        mode.solve();
        invoke(&mut mode.s, CommandId::Undo);
        assert_eq!(read(&mode.solve().open), row(6..10, 255));
        invoke(&mut mode.s, CommandId::Undo);
        mode.settle();
        assert!(mode.s.refining_edge() && !mode.s.command(CommandId::Undo).enabled && mode.s.command(CommandId::Redo).enabled);
        assert!(mode.s.dispatch(UiAction::Invoke { command: CommandId::Undo }).is_err() || mode.s.refining_edge());
        assert_eq!((mode.s.engine.document(), mode.s.engine.can_undo()), (&before, history));
        invoke(&mut mode.s, CommandId::Redo);
        assert_eq!(read(&mode.solve().open), row(6..10, 255));
        invoke(&mut mode.s, CommandId::ResetTransform);
        mode.settle();
        invoke(&mut mode.s, CommandId::Undo);
        assert_eq!(read(&mode.solve().open), row(6..10, 255), "reset is one step");
        invoke(&mut mode.s, CommandId::Undo);
        assert_eq!(mode.applied(), row(OPENED, 255));
    }

    #[test]
    fn steps_keep_the_newest_that_fit_and_always_one_to_undo() {
        for (budget, undone) in [(100, 4), (30, 3), (10, 1), (0, 1)] {
            let mut steps = super::transform_steps::Steps::default();
            steps.seed(0_usize);
            for step in 1..5 { steps.record_if_changed(|_| false, || step); }
            steps.keep_newest_within(budget, |before, step| { assert_eq!(step - before, 1); 10 });
            let mut reached = 0;
            while steps.peek(false).is_some() { steps.commit(false); reached += 1; }
            assert_eq!((reached, steps.current()), (undone, Some(&(4 - undone))), "{budget}");
        }
    }

    #[test]
    fn a_lifted_stroke_survives_every_command_given_before_its_answer() {
        let refined = with(row(OPENED, 255), 6..10, FOUND);
        for stage in 0..3 {
            let lifted = || {
                let mut mode = Mode::new();
                invoke(&mut mode.s, CommandId::Brush);
                invoke(&mut mode.s, CommandId::RefineEdge);
                mode.lift(6..10, ToolKind::Pen);
                if stage > 0 { assert!(mode.capture()); }
                if stage > 1 { mode.find_open_area(); }
                mode
            };
            for command in [CommandId::EdgeKeep, CommandId::EdgeViewMask, CommandId::EdgeRemoveFringe] {
                let mut mode = lifted();
                invoke(&mut mode.s, command);
                mode.settle();
                if command == CommandId::EdgeRemoveFringe {
                    assert!(mode.s.engine.backend().refine_edge_requests.last().unwrap().colors, "stage {stage}");
                    invoke(&mut mode.s, command);
                    mode.settle();
                }
                assert_eq!(mode.applied(), refined, "{command:?} at stage {stage}");
            }
            for command in [CommandId::Lasso, CommandId::Move] {
                let mut mode = lifted();
                invoke(&mut mode.s, command);
                mode.settle();
                assert!(!mode.s.refining_edge() && mode.s.command(command).selected, "{command:?} at stage {stage}");
                assert_eq!(read(mode.s.engine.document().working.selection.as_ref().unwrap()), refined, "{command:?} at stage {stage}");
            }
            let mut mode = lifted();
            invoke(&mut mode.s, CommandId::Undo);
            mode.settle();
            assert!(!mode.s.command(CommandId::Undo).enabled);
            invoke(&mut mode.s, CommandId::Redo);
            mode.settle();
            assert_eq!(mode.applied(), refined, "undo and redo at stage {stage}");

            let mut mode = lifted();
            invoke(&mut mode.s, CommandId::Undo);
            mode.lift(20..26, ToolKind::Pen);
            mode.settle();
            assert_eq!(mode.applied(), with(row(OPENED, 255), 20..26, FOUND), "a stroke after undo at stage {stage}");

            let mut mode = lifted();
            mode.lift(20..26, ToolKind::Pen);
            invoke(&mut mode.s, CommandId::Undo);
            invoke(&mut mode.s, CommandId::Undo);
            mode.settle();
            invoke(&mut mode.s, CommandId::Redo);
            mode.settle();
            assert_eq!(mode.applied(), refined, "two strokes, two undos and a redo at stage {stage}");

            let mut mode = lifted();
            let before = mode.s.engine.document().clone();
            invoke(&mut mode.s, CommandId::CancelTransform);
            for _ in 0..4 { mode.frame(); }
            assert!(!mode.s.refining_edge() && *mode.s.engine.document() == before, "cancel at stage {stage}");
        }
    }

    #[test]
    fn escape_withdraws_the_newest_lifted_stroke_before_it_closes_the_mode() {
        for captured in [false, true] {
            let mut mode = Mode::open();
            mode.stroke(CommandId::EdgeRefine, 6..10);
            mode.settle();
            mode.lift(20..26, ToolKind::Pen);
            if captured { assert!(mode.capture()); }
            mode.escape();
            mode.settle();
            assert!(mode.s.refining_edge(), "captured {captured}");
            assert_eq!(mode.applied(), with(row(OPENED, 255), 6..10, FOUND), "captured {captured}");
        }
        let mut mode = Mode::open();
        mode.escape();
        assert!(!mode.s.refining_edge());
    }

    #[test]
    fn a_stroke_that_marks_nothing_spends_the_undo_given_for_it() {
        for (combined, fringe) in [(true, false), (false, false), (true, true)] {
            let mut mode = Mode::open();
            mode.stroke(CommandId::EdgeKeep, 26..30);
            if combined { mode.settle(); }
            mode.lift(0..0, ToolKind::Pen);
            if fringe { invoke(&mut mode.s, CommandId::EdgeRemoveFringe); }
            invoke(&mut mode.s, CommandId::Undo);
            assert!(mode.capture());
            mode.settle();
            if fringe { invoke(&mut mode.s, CommandId::EdgeRemoveFringe); }
            assert_eq!(mode.applied(), with(row(OPENED, 255), 26..30, 255), "combined {combined}, fringe {fringe}");
        }
    }

    #[test]
    fn a_press_that_waits_still_counts_after_its_bar_or_panel_changed() {
        for stop in [None, Some(CommandId::Undo), Some(CommandId::CancelTransform)] {
            let mut mode = Mode::open();
            mode.stroke(CommandId::EdgeKeep, 26..30);
            mode.settle();
            mode.lift(2..6, ToolKind::Pen);
            mode.press_bar(CommandId::ApplyTransform);
            assert!(mode.s.edge_apply_pending(), "stopped by {stop:?}");
            match stop {
                Some(CommandId::Undo) => { invoke(&mut mode.s, CommandId::Undo); }
                Some(_) => mode.press_escape(),
                None => for phase in [PenPhase::Down, PenPhase::Up] { mode.send(phase, ToolKind::Pen); },
            }
            mode.settle();
            assert_eq!(mode.s.refining_edge(), stop.is_some());
            assert_eq!(mode.finished().count(), 2);
            if stop.is_some() { invoke(&mut mode.s, CommandId::ApplyTransform); mode.settle(); }
            let selection = read(mode.s.engine.document().working.selection.as_ref().unwrap());
            assert_eq!(selection, with(with(row(OPENED, 255), 26..30, 255), 2..6, 255), "stopped by {stop:?}");
        }

        let mut mode = Mode::open();
        mode.lift(14..18, ToolKind::Pen);
        let slider = mode.panel_slider();
        for (serial, width) in [(1, 3.), (2, 6.)] {
            let id = mode.press_panel_slider(slider, serial, width);
            mode.s.dispatch(ControlInput::up(id, Mode::panel_width(ContactPhase::Up, width))).unwrap();
        }
        invoke(&mut mode.s, CommandId::ApplyTransform);
        mode.press_panel_slider(slider, 3, 1.);
        mode.s.test_controls();
        mode.settle();
        let ring = with(with(row(0..0, 0), 2..10, 255), 22..30, 255);
        assert_eq!(read(&mode.s.engine.backend().refine_edge_requests.last().unwrap().open), with(ring, 14..18, 255));
        assert!(!mode.s.refining_edge());
    }

    #[test]
    fn undo_waits_for_a_width_change_given_before_it() {
        let mut mode = Mode::open();
        mode.stroke(CommandId::EdgeKeep, 26..30);
        mode.settle();
        mode.lift(2..6, ToolKind::Pen);
        mode.s.dispatch(UiAction::SetToolSetting { id: EDGE_WIDTH.into(), value: 6. }).unwrap();
        mode.press_escape();
        invoke(&mut mode.s, CommandId::Undo);
        mode.settle();
        assert_eq!(mode.s.state.tool_settings[1].value, 0.);
        assert_eq!(mode.applied(), with(row(OPENED, 255), 26..30, 255));
    }

    #[test]
    fn a_width_drag_cut_short_only_puts_its_own_value_back() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Apply { Never, Before, BeforeAndStopped, During }
        for apply in [Apply::Never, Apply::Before, Apply::BeforeAndStopped, Apply::During] {
            let mut mode = Mode::open();
            mode.settle();
            mode.stroke(CommandId::EdgeKeep, 26..30);
            let slider = mode.panel_slider();
            if matches!(apply, Apply::Before | Apply::BeforeAndStopped) { invoke(&mut mode.s, CommandId::ApplyTransform); }
            let cid = mode.press_panel_slider(slider, 1, if apply == Apply::During { 0. } else { 6. });
            if apply == Apply::BeforeAndStopped { invoke(&mut mode.s, CommandId::Undo); }
            if apply == Apply::During { invoke(&mut mode.s, CommandId::ApplyTransform); }
            mode.s.dispatch(ControlInput::cancel(cid)).unwrap();
            mode.settle();
            if mode.s.refining_edge() { invoke(&mut mode.s, CommandId::ApplyTransform); mode.settle(); }
            assert!(!mode.s.refining_edge());
            assert_eq!(read(mode.s.engine.document().working.selection.as_ref().unwrap()), with(row(OPENED, 255), 26..30, 255), "{apply:?}");
        }
    }

    #[test]
    fn nothing_joins_once_apply_is_given() {
        for captured in [false, true] {
            let mut mode = Mode::new();
            invoke(&mut mode.s, CommandId::Brush);
            invoke(&mut mode.s, CommandId::RefineEdge);
            mode.lift(6..10, ToolKind::Pen);
            let request = captured.then(|| { assert!(mode.capture()); mode.find_open_area() });
            invoke(&mut mode.s, CommandId::ApplyTransform);
            assert_eq!(mode.s.applying_edge(), captured);
            for command in [CommandId::ApplyTransform, CommandId::ResetTransform, CommandId::EdgeKeep, CommandId::EdgeViewMask, CommandId::EdgeRemoveFringe] {
                assert_eq!(mode.s.command_disabled_reason(command).as_deref(), Some("Applying Refine Edge…"), "{command:?}, captured {captured}");
            }
            for command in [CommandId::ApplyTransform, CommandId::ResetTransform] { assert_eq!(mode.refuse(command), "Applying Refine Edge…"); }
            mode.drag_width(6.);
            mode.send(PenPhase::Down, ToolKind::Pen);
            match request {
                Some(request) => mode.answer(&request, FOUND, true),
                None => assert!(mode.capture()),
            }
            mode.send(PenPhase::Move, ToolKind::Pen);
            mode.send(PenPhase::Up, ToolKind::Pen);
            mode.settle();
            assert!(!mode.s.refining_edge() && mode.s.engine.backend().dabs == 0 && mode.notice().is_none(), "captured {captured}");
            assert_eq!(mode.finished().count(), 1);
            assert_eq!(read(mode.s.engine.document().working.selection.as_ref().unwrap()), with(row(OPENED, 255), 6..10, FOUND));
        }
    }

    #[test]
    fn undo_and_escape_stop_a_queued_apply_and_keep_what_came_before_it() {
        for escape in [false, true] {
            let mut mode = Mode::open();
            mode.stroke(CommandId::EdgeRefine, 6..10);
            mode.settle();
            invoke(&mut mode.s, CommandId::EdgeKeep);
            mode.lift(26..30, ToolKind::Pen);
            invoke(&mut mode.s, CommandId::Undo);
            invoke(&mut mode.s, CommandId::ApplyTransform);
            if escape { mode.press_escape(); } else { invoke(&mut mode.s, CommandId::Undo); }
            mode.settle();
            assert!(mode.s.refining_edge(), "escape {escape}");
            invoke(&mut mode.s, CommandId::Redo);
            mode.settle();
            assert_eq!(mode.applied(), with(with(row(OPENED, 255), 6..10, FOUND), 26..30, 255), "escape {escape}");
        }
    }

    #[test]
    fn a_released_width_drag_is_its_own_step_while_a_stroke_is_still_answered() {
        for stage in 0..3 {
            let mut mode = Mode::open();
            mode.lift(14..18, ToolKind::Pen);
            if stage > 0 { assert!(mode.capture()); }
            if stage > 1 { mode.find_open_area(); }
            for width in [3., 6.] { mode.drag_width(width); }
            invoke(&mut mode.s, CommandId::Undo);
            mode.settle();
            assert_eq!(mode.s.state.tool_settings[1].value, 3., "stage {stage}");
            invoke(&mut mode.s, CommandId::Undo);
            mode.settle();
            assert_eq!(mode.s.state.tool_settings[1].value, 0., "stage {stage}");
            assert_eq!(read(&mode.s.engine.backend().refine_edge_requests.last().unwrap().open), row(14..18, 255), "stage {stage}");
            for _ in 0..2 { invoke(&mut mode.s, CommandId::Redo); mode.settle(); }
            assert_eq!(mode.s.state.tool_settings[1].value, 6., "stage {stage}");
            let ring = with(with(row(0..0, 0), 2..10, 255), 22..30, 255);
            assert_eq!(read(&mode.s.engine.backend().refine_edge_requests.last().unwrap().open), with(ring, 14..18, 255), "stage {stage}");
            for _ in 0..3 { invoke(&mut mode.s, CommandId::Undo); mode.settle(); }
            assert!(!mode.s.command(CommandId::Undo).enabled, "two drags and one stroke are three steps");
        }

        let mut mode = Mode::open();
        for width in [3., 6.] { mode.drag_width(width); }
        for width in [3., 0.] {
            invoke(&mut mode.s, CommandId::Undo);
            mode.settle();
            assert_eq!(mode.s.state.tool_settings[1].value, width);
        }
    }

    #[test]
    fn an_unfinished_answer_waits_before_it_is_shown_and_only_the_finished_one_counts() {
        const ROUGH: [u8; 3] = [0x20, 0x40, 0x60];
        const HOLD_NS: u64 = 300_000_000;
        let shown = |mode: &Mode| read(mode.s.engine.backend().fill_preview.as_ref().unwrap().operations[0].coverage.selection.as_ref().unwrap());
        let refined = |value| with(row(OPENED, 255), 6..10, value);

        let mut mode = Mode::open();
        invoke(&mut mode.s, CommandId::EdgeRemoveFringe);
        mode.stroke(CommandId::EdgeRefine, 6..10);
        let request = mode.find_open_area();
        let before = shown(&mode);
        assert!(request.colors);
        for value in ROUGH {
            mode.answer(&request, value, false);
            assert_eq!(shown(&mode), before);
        }
        mode.answer(&request, FOUND, true);
        assert_eq!((shown(&mode), mode.s.edge_selected(CommandId::EdgeRemoveFringe), mode.notice()), (refined(FOUND), true, None));
        assert!(mode.s.ui_demand() == layer_render::FrameDemand::Wait);

        let mut mode = Mode::open();
        let artwork = mode.s.engine.document().clone();
        mode.stroke(CommandId::EdgeRefine, 6..10);
        let request = mode.find_open_area();
        let asked = mode.now;
        invoke(&mut mode.s, CommandId::ApplyTransform);
        mode.answer(&request, ROUGH[0], false);
        let layer_render::FrameDemand::WaitUntil(at) = mode.s.ui_demand() else { panic!("the held answer asks for its frame") };
        let due = mode.s.clock_deadline_ns(at, mode.now);
        assert!((asked - 1..=asked).contains(&(due - HOLD_NS)));
        mode.now = due - 2;
        mode.frame();
        assert_eq!(shown(&mode), before);
        mode.frame();
        assert_eq!(shown(&mode), refined(ROUGH[0]));
        assert!(mode.s.ui_demand() == layer_render::FrameDemand::Wait);
        for value in &ROUGH[1..] {
            mode.answer(&request, *value, false);
            assert_eq!(shown(&mode), refined(*value));
            assert!(mode.s.refining_edge() && *mode.s.engine.document() == artwork);
        }
        mode.answer(&request, FOUND, true);
        mode.settle();
        assert_eq!(read(mode.s.engine.document().working.selection.as_ref().unwrap()), refined(FOUND));

        for answers in 0..=ROUGH.len() {
            let mut mode = Mode::open();
            mode.stroke(CommandId::EdgeRefine, 6..10);
            let request = mode.find_open_area();
            for value in &ROUGH[..answers] { mode.answer(&request, *value, false); }
            mode.stroke(CommandId::EdgeRefine, 20..26);
            mode.answered[1] = mode.requests()[1];
            let request = mode.solve();
            assert_eq!(read(&request.open), with(row(6..10, 255), 20..26, 255), "after {answers} answers");
            assert_eq!(mode.applied(), with(refined(FOUND), 20..26, FOUND), "after {answers} answers");
        }
    }

    #[test]
    fn apply_waits_for_the_finished_answer_and_makes_one_undo_step() {
        let mut mode = Mode::new();
        invoke(&mut mode.s, CommandId::Brush);
        let (tool, layer, before) = (mode.s.layer_interaction.tool, mode.source(), mode.s.engine.document().clone());
        invoke(&mut mode.s, CommandId::RefineEdge);
        mode.stroke(CommandId::EdgeRefine, 6..10);
        let request = mode.find_open_area();
        invoke(&mut mode.s, CommandId::ApplyTransform);
        mode.answer(&request, 0x40, false);
        mode.frame();
        assert!(mode.s.refining_edge(), "a rough answer shows but is not applied");
        assert_eq!(*mode.s.engine.document(), before);
        mode.answer(&request, FOUND, true);
        mode.frame();
        assert!(!mode.s.refining_edge());
        let refined = with(row(OPENED, 255), 6..10, FOUND);
        assert_eq!(read(mode.s.engine.document().working.selection.as_ref().unwrap()), refined);
        assert_eq!((mode.s.layer_interaction.tool, mode.source()), (tool, layer));
        invoke(&mut mode.s, CommandId::Undo);
        assert_eq!(mode.s.engine.document().working.selection, before.working.selection);
        assert_live_artwork_eq(mode.s.engine.document(), &before);
        invoke(&mut mode.s, CommandId::Redo);
        assert_eq!(read(mode.s.engine.document().working.selection.as_ref().unwrap()), refined);
    }

    #[test]
    fn quick_mask_and_selection_layers_are_refined_in_place() {
        for command in [CommandId::QuickMask, CommandId::SaveSelectionLayer] {
            let mut mode = Mode::new();
            let artwork = mode.source();
            invoke(&mut mode.s, command);
            let target = mode.s.selection_masks.target().unwrap();
            assert_eq!(matches!(target, SelectionTarget::Saved(_)), command == CommandId::SaveSelectionLayer);
            let bar = mode.s.state.canvas_bar.clone().unwrap();
            assert_eq!(bar_items(&bar.items)[0].0, CommandId::RefineEdge);
            invoke(&mut mode.s, CommandId::RefineEdge);
            mode.stroke(CommandId::EdgeRefine, 6..10);
            let request = mode.solve();
            let RegionSource::Scene { scope, .. } = &request.source else { panic!("the layer's own pixels") };
            assert_eq!(*scope, layer_core::authored::SceneScope::Raw(mode.s.engine.document().scene().source_target(artwork).unwrap()));
            assert_eq!(mode.refuse(CommandId::EdgeRemoveFringe), mode.s.command_disabled_reason(CommandId::EdgeRemoveFringe).unwrap());
            invoke(&mut mode.s, CommandId::ApplyTransform);
            mode.settle();
            assert_eq!(mode.s.selection_masks.target(), Some(target));
            assert_eq!(read(&mode.s.mask_coverage(target).unwrap()), with(row(OPENED, 255), 6..10, FOUND));
        }
    }

    #[test]
    fn quick_mask_without_a_selection_stays_open() {
        let mut mode = Mode::new();
        invoke(&mut mode.s, CommandId::Deselect);
        invoke(&mut mode.s, CommandId::QuickMask);
        invoke(&mut mode.s, CommandId::RefineEdge);
        mode.stroke(CommandId::EdgeKeep, 6..10);
        mode.settle();
        assert_eq!(mode.applied(), row(6..10, 255));
    }

    #[test]
    fn the_visible_picture_changed_anywhere_closes_the_mode() {
        let mut mode = Mode::new();
        let ink = mode.source();
        let paper = mode.s.state.layers.iter().find(|l| l.label == "Paper").unwrap().id;
        mode.s.dispatch(UiAction::SelectLayer { id: paper }).unwrap();
        invoke(&mut mode.s, CommandId::RefineEdge);
        mode.stroke(CommandId::EdgeRefine, 6..10);
        mode.solve();
        mode.change_picture(ink);
        let before = mode.s.engine.document().clone();
        mode.frame();
        assert!(!mode.s.refining_edge());
        assert_eq!(mode.notice(), Some(mode.s.localization().text(MessageId::COMMANDS_REFINE_EDGE_PICTURE_CHANGED).as_ref()));
        assert_eq!(*mode.s.engine.document(), before);
    }

    #[test]
    fn a_layer_changed_from_elsewhere_closes_the_mode_without_an_edit() {
        let mut mode = Mode::open();
        mode.stroke(CommandId::EdgeRefine, 6..10);
        mode.solve();
        let id = crate::session::occurrence_token(mode.source());
        let edit = mode.s.engine.document().clone();
        mode.s.engine.apply_edit(layer_core::Edit::Working(layer_core::WorkingState { selection: Some(rectangle([1., 1., 9., 9.])), ..edit.working.clone() })).unwrap();
        mode.s.refresh_document();
        mode.frame();
        assert!(!mode.s.refining_edge());
        assert_eq!(mode.s.engine.document().working.selection, Some(rectangle([1., 1., 9., 9.])));
        assert_eq!(mode.notice(), Some(mode.s.localization().text(MessageId::COMMANDS_REFINE_EDGE_PICTURE_CHANGED).as_ref()));
        for action in [LayerAction::Lock { id, value: true }, LayerAction::Visibility { id, value: false }] {
            let mut mode = Mode::new();
            let id = crate::session::occurrence_token(mode.source());
            mode.s.dispatch(UiAction::Layer { action: match action { LayerAction::Lock { .. } => LayerAction::Lock { id, value: true }, _ => LayerAction::Visibility { id, value: false } } }).unwrap();
            invoke(&mut mode.s, CommandId::RefineEdge);
            assert!(!mode.s.command(CommandId::EdgeRemoveFringe).enabled);
            mode.stroke(CommandId::EdgeRefine, 6..10);
            mode.solve();
            assert_eq!(mode.applied(), with(row(OPENED, 255), 6..10, FOUND), "a locked or hidden layer still guides its selection");
        }
    }

    #[test]
    fn a_document_changed_while_apply_waits_closes_the_mode_with_one_notice() {
        let mut mode = Mode::open();
        mode.stroke(CommandId::EdgeRefine, 6..10);
        let request = mode.find_open_area();
        invoke(&mut mode.s, CommandId::ApplyTransform);
        let before = mode.s.engine.document().clone();
        mode.change_picture(mode.source());
        let (after, checkpoint) = (mode.s.engine.document().clone(), mode.s.engine.checkpoint());
        mode.answer(&request, FOUND, true);
        mode.frame();
        assert!(!mode.s.refining_edge() && !mode.s.operation.active());
        assert_eq!((mode.s.engine.document(), mode.s.engine.checkpoint()), (&after, checkpoint));
        let notice = mode.s.state.notice.clone().unwrap();
        assert_eq!(notice.text, mode.s.localization().text(MessageId::COMMANDS_REFINE_EDGE_PICTURE_CHANGED).as_ref());
        mode.frame();
        assert_eq!(mode.s.state.notice.as_ref().map(|n| n.id), Some(notice.id), "one notice");
        assert_eq!(mode.requests()[1], 1);
        invoke(&mut mode.s, CommandId::Undo);
        assert_live_artwork_eq(mode.s.engine.document(), &before);
    }

    #[test]
    fn a_waiting_apply_shows_that_it_works_and_can_be_cancelled_or_undone() {
        for command in [CommandId::CancelTransform, CommandId::Undo] {
            let mut mode = Mode::open();
            let before = mode.s.engine.document().clone();
            mode.stroke(CommandId::EdgeRefine, 6..10);
            mode.find_open_area();
            let places = |mode: &Mode| {
                let bar = mode.s.state.canvas_bar.as_ref().unwrap();
                (bar.label.clone(), bar_commands(&bar.items), bar_commands(&bar.completion))
            };
            let open = places(&mode);
            invoke(&mut mode.s, CommandId::ApplyTransform);
            mode.frame();
            assert_eq!(places(&mode), open, "a second tap on Apply never meets another button");
            assert!(!mode.s.command(CommandId::ApplyTransform).enabled && mode.s.command(CommandId::CancelTransform).enabled);
            invoke(&mut mode.s, command);
            assert_eq!(mode.s.refining_edge(), command == CommandId::Undo);
            assert_eq!(*mode.s.engine.document(), before);
            if command == CommandId::Undo {
                mode.settle();
                assert_eq!(bar_commands(&mode.s.state.canvas_bar.as_ref().unwrap().completion), [CommandId::CancelTransform, CommandId::ApplyTransform]);
                assert_eq!(mode.applied(), with(row(OPENED, 255), 6..10, FOUND));
            }
        }
    }

    #[test]
    fn make_masked_copy_stores_the_coverage_once_and_undoes_in_one_step() {
        let mut mode = Mode::new();
        let (source, before) = (mode.source(), mode.s.engine.document().clone());
        invoke(&mut mode.s, CommandId::RefineEdge);
        invoke(&mut mode.s, CommandId::EdgeRemoveFringe);
        assert_eq!(mode.s.command(CommandId::ApplyTransform).label.as_ref(), "Make Masked Copy");
        mode.stroke(CommandId::EdgeRefine, 6..10);
        let request = mode.solve();
        assert!(request.colors);
        invoke(&mut mode.s, CommandId::ApplyTransform);
        mode.frame();
        assert!(!mode.s.refining_edge());
        let operations = mode.s.engine.backend().pending_operations.clone();
        let doc = mode.s.engine.document();
        let copy = doc.working.occurrence.unwrap();
        assert!(copy != source && !doc.scene().occurrence(source).unwrap().visible && doc.scene().occurrence(copy).unwrap().visible);
        assert_eq!(doc.working.selection, None);
        let (paint, mask) = (doc.scene().source_target(copy).unwrap(), doc.scene().occurrence(copy).unwrap().mask.as_ref().unwrap().source);
        let selections: Vec<_> = operations.iter().map(|(target, operation)| (*target, operation.coverage.selection.is_some())).collect();
        assert_eq!(selections, [(paint, false), (SourceTarget::Coverage(mask), true)], "the pixels stay whole and only the mask holds the edge");
        invoke(&mut mode.s, CommandId::Undo);
        assert_live_artwork_eq(mode.s.engine.document(), &before);
        assert_eq!((mode.source(), &mode.s.engine.document().working.selection), (source, &before.working.selection));
    }

    #[test]
    fn a_masked_copy_of_an_image_layer_waits_for_its_pixels_and_keeps_the_draft_on_failure() {
        let picture = || layer_core::color::source::rgba8_source([WIDE as u32, 1], |_, _| [200; 4]);
        let mut mode = Mode::new();
        mode.s.renderer_mut().tiled_sources = true;
        mode.s.import_layer_source("Photo", Arc::unwrap_or_clone(picture())).unwrap();
        invoke(&mut mode.s, CommandId::ConvertToObject);
        let (source, before, checkpoint) = (mode.source(), mode.s.engine.document().clone(), mode.s.engine.checkpoint());
        assert!(before.scene().object_layer(source).is_some());
        invoke(&mut mode.s, CommandId::RefineEdge);
        invoke(&mut mode.s, CommandId::EdgeRemoveFringe);
        mode.stroke(CommandId::EdgeRefine, 6..10);
        mode.settle();
        let captures = |mode: &Mode| mode.s.engine.backend().snapshot_requests.iter().filter(|r| matches!(r, layer_render::SnapshotRequest::Image(_))).count();
        for stop in [Some(CommandId::Undo), None] {
            let started = captures(&mode);
            invoke(&mut mode.s, CommandId::ApplyTransform);
            for _ in 0..3 { mode.frame(); }
            assert_eq!(captures(&mode), started + 1);
            assert_eq!(mode.refuse(CommandId::ResetTransform), "Applying Refine Edge…");
            match stop {
                Some(command) => { invoke(&mut mode.s, command); }
                None => mode.s.engine.backend_mut().snapshot_reply = Some(Err(layer_render::BackendError("capture failed"))),
            }
            mode.settle();
            assert!(mode.s.refining_edge() && !mode.s.conversion_busy() && !mode.s.applying_mode(), "{stop:?}");
            assert_live_artwork_eq(mode.s.engine.document(), &before);
            assert_eq!(mode.s.engine.checkpoint(), checkpoint);
            assert_eq!(mode.notice(), stop.is_none().then_some("capture failed"));
        }
        invoke(&mut mode.s, CommandId::ApplyTransform);
        mode.frame();
        mode.s.engine.backend_mut().snapshot_reply = Some(Ok(layer_render::SnapshotResult::Image(Some((picture(), [0, 0])))));
        for _ in 0..2 { mode.frame(); }
        assert!(!mode.s.refining_edge());
        assert_ne!(mode.notice(), Some(mode.s.localization().text(MessageId::COMMANDS_REFINE_EDGE_PICTURE_CHANGED).as_ref()));
        let doc = mode.s.engine.document();
        let copy = doc.scene().occurrence(mode.source()).unwrap();
        assert!(mode.source() != source && copy.mask.is_some() && !doc.scene().occurrence(source).unwrap().visible);
        invoke(&mut mode.s, CommandId::Undo);
        assert_live_artwork_eq(mode.s.engine.document(), &before);

        invoke(&mut mode.s, CommandId::RefineEdge);
        invoke(&mut mode.s, CommandId::EdgeRemoveFringe);
        mode.stroke(CommandId::EdgeRefine, 6..10);
        mode.settle();
        invoke(&mut mode.s, CommandId::ApplyTransform);
        mode.frame();
        invoke(&mut mode.s, CommandId::CancelTransform);
        assert!(!mode.s.refining_edge() && !mode.s.conversion_busy());
        assert_live_artwork_eq(mode.s.engine.document(), &before);
    }

    #[test]
    fn a_masked_copy_takes_the_place_of_its_source_inside_a_clipping_stack() {
        for clipped_source in [true, false] {
            let mut mode = Mode::new();
            let base = mode.source();
            mode.act(LayerAction::New { group: false, clipped: true });
            let clipped = mode.source();
            if !clipped_source { mode.act(LayerAction::Select { id: crate::session::occurrence_token(base), mask: false }); }
            let source = mode.source();
            let before = mode.s.engine.document().scene().children(None).to_vec();
            invoke(&mut mode.s, CommandId::RefineEdge);
            invoke(&mut mode.s, CommandId::EdgeRemoveFringe);
            mode.stroke(CommandId::EdgeRefine, 6..10);
            mode.settle();
            invoke(&mut mode.s, CommandId::ApplyTransform);
            mode.frame();
            let captured = mode.s.engine.backend().pending_operations.iter().find_map(|(_, operation)| match &operation.kind {
                layer_core::RasterOperationKind::Bake { scene, scope: layer_core::authored::SceneScope::Members(members), .. } => Some((scene.clone(), members[0])),
                _ => None,
            });
            let (scene, colors) = captured.expect("the captured layer");
            assert_eq!(scene.view().clipping_base(colors), Some(source), "clipped {clipped_source}");
            mode.frame();
            let copy = mode.source();
            let scene = mode.s.engine.document().scene();
            let mut expected = before.clone();
            expected.insert(before.iter().position(|h| *h == source).unwrap(), copy);
            assert_eq!(scene.children(None), expected);
            assert_eq!(scene.occurrence(copy).unwrap().attachment.is_clip(), clipped_source);
            assert!(scene.occurrence(clipped).unwrap().attachment.is_clip());
        }
    }

    #[test]
    fn a_vector_layer_guides_its_selection_but_makes_no_masked_copy() {
        let mut mode = Mode::new();
        mode.act(LayerAction::NewVector);
        invoke(&mut mode.s, CommandId::RefineEdge);
        assert!(mode.s.command(CommandId::EdgeViewBelow).selected);
        assert_eq!(mode.refuse(CommandId::EdgeRemoveFringe), mode.s.localization().text(MessageId::COMMANDS_REFINE_EDGE_FRINGE_LAYER).as_ref());
    }

    #[test]
    fn every_view_shows_the_answer_and_below_needs_one_layer() {
        let mut mode = Mode::open();
        mode.stroke(CommandId::EdgeRefine, 6..10);
        mode.solve();
        let before = mode.s.engine.document().clone();
        for view in [CommandId::EdgeViewOverlay, CommandId::EdgeViewBelow, CommandId::EdgeViewBlack, CommandId::EdgeViewWhite, CommandId::EdgeViewMask] {
            invoke(&mut mode.s, view);
            mode.frame();
            assert!(mode.s.command(view).selected && mode.s.scene_preview_owner.is_some(), "{view:?}");
            let preview = mode.s.engine.backend().fill_preview.clone().expect("the refined mask");
            assert_eq!(read(preview.operations[0].coverage.selection.as_ref().unwrap()), with(row(OPENED, 255), 6..10, FOUND), "{view:?}");
        }
        invoke(&mut mode.s, CommandId::EdgeViewOriginal);
        mode.frame();
        assert!(mode.s.scene_preview_owner.is_none() && mode.s.engine.backend().fill_preview.is_none());
        assert_eq!(*mode.s.engine.document(), before);
        invoke(&mut mode.s, CommandId::CancelTransform);

        let source = crate::session::occurrence_token(mode.source());
        mode.act(LayerAction::GroupSelected);
        mode.act(LayerAction::Select { id: source, mask: false });
        mode.act(LayerAction::New { group: false, clipped: true });
        mode.act(LayerAction::Select { id: source, mask: false });
        invoke(&mut mode.s, CommandId::RefineEdge);
        for view in [CommandId::EdgeViewBlack, CommandId::EdgeViewWhite, CommandId::EdgeViewBelow] {
            invoke(&mut mode.s, view);
            mode.frame();
            assert_eq!(mode.notice(), None, "{view:?} with a clipped layer above");
        }
        invoke(&mut mode.s, CommandId::CancelTransform);
        let paper = mode.s.state.layers.iter().find(|l| l.label == "Paper").unwrap().id;
        mode.s.dispatch(UiAction::SelectLayer { id: paper }).unwrap();
        invoke(&mut mode.s, CommandId::RefineEdge);
        assert!(!mode.s.command(CommandId::EdgeViewBelow).enabled && mode.s.command(CommandId::EdgeViewOverlay).selected);
    }

    #[test]
    fn a_refused_job_drops_its_stroke_and_keeps_the_mode() {
        let mut mode = Mode::open();
        mode.stroke(CommandId::EdgeRefine, 6..10);
        mode.solve();
        mode.s.renderer_mut().region_request_refusal = true;
        mode.stroke(CommandId::EdgeRefine, 20..26);
        mode.frame();
        assert_eq!(mode.s.state.notice.as_ref().unwrap().text, mode.s.localization().text(MessageId::DOCUMENTS_TOO_LARGE_MEMORY).as_ref());
        mode.settle();
        mode.s.renderer_mut().region_request_refusal = true;
        invoke(&mut mode.s, CommandId::EdgeRemoveFringe);
        mode.settle();
        assert!(!mode.s.command(CommandId::EdgeRemoveFringe).selected, "the colors were refused, not the stroke");
        assert_eq!(mode.applied(), with(row(OPENED, 255), 6..10, FOUND));
    }

    #[test]
    fn search_and_the_select_menu_offer_refine_edge_where_grow_works() {
        let mut mode = Mode::new();
        let selection = mode.s.engine.document().working.selection.clone();
        invoke(&mut mode.s, CommandId::SearchCommands);
        for query in ["select and mask", "refine selection", "refine brush", "refine edge"] {
            search_action(&mut mode.s, CommandSearchAction::Query { text: query.into() });
            assert_eq!(mode.s.state.command_search.as_ref().unwrap().results[0].id, "command.refine_edge", "{query}");
        }
        let menu = mode.s.application_menu(ApplicationMenu::Select);
        let section = menu.sections.iter().find(|s| s.iter().any(|i| i.label == "Grow Selection…")).unwrap();
        assert_eq!([section[0].label.as_str(), section[1].label.as_str()], ["Refine Edge…", "Grow Selection…"]);
        for selection in [selection, None] {
            mode.s.layer_edit(canvas_bar_selection_edit(mode.s.engine.document(), selection.clone())).unwrap();
            mode.frame();
            let [edge, grow] = [CommandId::RefineEdge, CommandId::GrowSelection].map(|id| (mode.s.command(id).enabled, mode.s.command_disabled_reason(id)));
            assert_eq!(edge, grow);
            assert_eq!(edge.0, selection.is_some());
        }
    }

    #[test]
    fn bars_offer_refine_edge_as_an_icon_and_name_its_outcome_at_every_width() {
        for (language, names) in [(UiLanguage::English, ["Apply", "Masked Copy", "Make Masked Copy"]),
            (UiLanguage::German, ["Anwenden", "Maskierte Kopie", "Maskierte Kopie erstellen"])] {
            for width in [1000_u32, 500, 360] {
                let mut mode = Mode::new();
                mode.s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
                invoke(&mut mode.s, CommandId::Lasso);
                let narrow = width < 600;
                mode.s.set_localization(crate::Localizer::shared(language));
                mode.s.set_viewport([width as f32, 800.], [width, 800]).unwrap();
                mode.frame();
                let bar = mode.s.state.canvas_bar.clone().unwrap();
                assert_eq!(bar.items[1].menu, Some(CanvasBarMenu::Copy));
                let button = &bar_items(&bar.items)[2];
                assert_eq!((button.0, button.1, bar.items[2].icon_only), (CommandId::RefineEdge, "", true), "{language:?} {width}");
                invoke(&mut mode.s, CommandId::RefineEdge);
                for fringe in [false, true] {
                    if fringe { invoke(&mut mode.s, CommandId::EdgeRemoveFringe); }
                    mode.frame();
                    let hidden = *mode.s.canvas_bar_presentation().unwrap();
                    mode.s.dispatch(UiAction::RevealCanvasBar { context: hidden.context, hold: hidden.hold }).unwrap();
                    let bar = mode.s.state.canvas_bar.clone().unwrap();
                    assert_eq!(bar.context.kind, CanvasBarKind::RefineEdge);
                    assert!(matches!(&bar.items[0].option, ToolOption::Choice { segmented, .. } if *segmented != narrow), "{language:?} {width}");
                    assert_eq!(bar.items[1].menu, Some(CanvasBarMenu::EdgeView));
                    if language == UiLanguage::English {
                        let views = mode.s.canvas_bar_choice_menu(bar.context, "edge_view").unwrap();
                        assert_eq!(menu_labels(&views), [["Original", "Overlay", "On Layers Below", "On Black", "On White", "Mask Only"]]);
                        let brushes = mode.s.canvas_bar_choice_menu(bar.context, "edge-stroke").unwrap();
                        assert_eq!(menu_labels(&brushes), [["Refine", "Keep", "Remove"]]);
                    }
                    let outcome = bar.completion.last().unwrap();
                    assert_eq!(outcome.label.as_ref(), names[if !fringe { 0 } else if narrow { 1 } else { 2 }], "{language:?} {width}");
                    assert!(!outcome.icon_only);
                }
            }
        }
    }

    #[test]
    fn refine_edge_live_size_keep_remove_cancel_and_width_unchanged() {
        for brush in [CommandId::EdgeKeep, CommandId::EdgeRemove] {
            let mut mode = Mode::open();
            mode.settle();
            invoke(&mut mode.s, brush);
            mode.s.dispatch(UiAction::SetToolSetting { id: EDGE_SIZE.into(), value: 20. }).unwrap();
            let width_before = mode.s.state.tool_settings.iter().find(|s| s.id == EDGE_WIDTH).unwrap().value;

            pen_at(&mut mode.s, 1, PenPhase::Down, [40., 40.]);
            pen_at(&mut mode.s, 2, PenPhase::Move, [100., 40.]);
            mode.s.dispatch(UiAction::ToolSettingContact { id: EDGE_SIZE.into(), phase: ContactPhase::Down, value: Some(60.), gesture_id: 3 }).unwrap();
            pen_at(&mut mode.s, 3, PenPhase::Move, [180., 40.]);
            pen_at(&mut mode.s, 4, PenPhase::Move, [260., 40.]);
            mode.s.dispatch(UiAction::ToolSettingContact { id: EDGE_SIZE.into(), phase: ContactPhase::Cancel, value: None, gesture_id: 3 }).unwrap();
            pen_at(&mut mode.s, 5, PenPhase::Move, [340., 40.]);
            pen_at(&mut mode.s, 6, PenPhase::Up, [400., 40.]);
            mode.frame();

            let dabs = &mode.s.engine.backend().selection_updates.last().unwrap().dabs;
            let early: Vec<f32> = dabs.iter().filter(|d| d.center.x <= 95.).map(|d| d.radii[0]).collect();
            let wide: Vec<f32> = dabs.iter().filter(|d| d.center.x >= 190. && d.center.x <= 255.).map(|d| d.radii[0]).collect();
            let late: Vec<f32> = dabs.iter().filter(|d| d.center.x >= 350.).map(|d| d.radii[0]).collect();
            assert!(!early.is_empty() && early.iter().all(|&r| (r - 10.).abs() < 1e-3), "{brush:?} early {early:?}");
            assert!(!wide.is_empty() && wide.iter().all(|&r| (r - 30.).abs() < 1e-3), "{brush:?} wide {wide:?}");
            assert!(!late.is_empty() && late.iter().all(|&r| (r - 10.).abs() < 1e-3), "{brush:?} late {late:?}");
            assert!((mode.s.region_tools.edge_size - 20.).abs() < 1e-3);
            let width_after = mode.s.state.tool_settings.iter().find(|s| s.id == EDGE_WIDTH).unwrap().value;
            assert_eq!(width_after, width_before, "{brush:?}: EDGE_WIDTH must stay unchanged");
        }
    }
}
