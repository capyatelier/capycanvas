fn canvas_bar_selection_edit(doc: &Document, selection: Option<layer_core::Selection>) -> layer_core::Edit {
    let mut working = doc.working.clone(); working.selection = selection;
    layer_core::Edit::Working(working)
}
fn canvas_bar_paint(doc: &Document, handle: layer_core::authored::OccurrenceHandle) -> &layer_core::authored::PaintSource {
    doc.scene().paint_source(handle).expect("paint source")
}
fn bar_area() -> Bounds {
    Bounds { x: 0., y: 0., width: 1000., height: 800. }
}

fn object(x: f32, y: f32, width: f32, height: f32) -> Option<Bounds> {
    Some(Bounds { x, y, width, height })
}

#[test]
fn canvas_bar_goes_below_the_object_then_above_then_to_the_bottom_edge() {
    let size = [300., 48.];
    let near = CanvasBarPlacement::NearObject;
    let (below, side) = place_canvas_bar(bar_area(), &[], object(400., 200., 200., 200.), size, near);
    assert_eq!(side, CanvasBarSide::Below);
    assert_eq!(below.y, 400. + canvas_bar::CANVAS_BAR_MARGIN);
    assert_eq!(below.x + below.width * 0.5, 500.);
    let (above, side) = place_canvas_bar(bar_area(), &[], object(400., 600., 200., 150.), size, near);
    assert_eq!(side, CanvasBarSide::Above);
    assert!(above.y + above.height <= 600.);
    let (_, side) = place_canvas_bar(bar_area(), &[], object(50., 50., 900., 700.), size, near);
    assert_eq!(side, CanvasBarSide::BottomEdge, "an object covering most of the area");
    let (_, side) = place_canvas_bar(bar_area(), &[], object(2000., 50., 100., 100.), size, near);
    assert_eq!(side, CanvasBarSide::BottomEdge, "an off-screen object");
    let (_, side) = place_canvas_bar(bar_area(), &[], None, size, near);
    assert_eq!(side, CanvasBarSide::BottomEdge);
    let (edge, side) = place_canvas_bar(bar_area(), &[], object(400., 200., 200., 200.), size, CanvasBarPlacement::BottomEdge);
    assert_eq!(side, CanvasBarSide::BottomEdge);
    assert_eq!(edge.y + edge.height, 800. - canvas_bar::CANVAS_BAR_MARGIN);
    let narrow = Bounds { width: 500., ..bar_area() };
    let (_, side) = place_canvas_bar(narrow, &[], object(100., 100., 100., 100.), size, near);
    assert_eq!(side, CanvasBarSide::BottomEdge, "narrow work areas use the bottom edge");
}

#[test]
fn canvas_bar_avoids_floating_panels_and_stays_inside_the_area() {
    let size = [300., 48.];
    let near = CanvasBarPlacement::NearObject;
    let panel = Bounds { x: 350., y: 400., width: 300., height: 200. };
    let (bar, side) = place_canvas_bar(bar_area(), &[panel], object(400., 200., 200., 180.), size, near);
    assert_eq!(side, CanvasBarSide::Above);
    assert!(bar.y + bar.height <= 200.);
    let (bar, _) = place_canvas_bar(bar_area(), &[], object(-150., 200., 200., 200.), size, near);
    assert!(bar.x >= canvas_bar::CANVAS_BAR_MARGIN, "clamped to the left edge");
    let (bar, _) = place_canvas_bar(bar_area(), &[], object(950., 200., 200., 200.), size, near);
    assert!(bar.x + bar.width <= 1000. - canvas_bar::CANVAS_BAR_MARGIN, "clamped to the right edge");
}

fn filled_selection_session() -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    let selection = rectangle([100., 100., 300., 300.]);
    s.fill_selection(selection.clone()).unwrap();
    s.layer_edit(canvas_bar_selection_edit(s.engine.document(), Some(selection))).unwrap();
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.frame(1, 1).unwrap();
    s
}

#[test]
fn escape_cancels_pending_transform_and_retires_its_drawer_together() {
    for viewport in [[412, 891], [1600, 1000]] {
        let mut s = filled_selection_session();
        invoke(&mut s, CommandId::Deselect);
        s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
        s.set_viewport(viewport.map(|value| value as f32), viewport).unwrap();
        let control = ToolbarControl::Command { command: CommandId::ScaleRotate };
        invoke(&mut s, CommandId::ScaleRotate);
        s.set_transform_control("transform_angle", 0.3).unwrap();
        let anchor = if viewport[0] < 480 {
            s.try_mutate_session(|m| m.workspace.layout.insert_phone_tools(WorkspacePreset::Painter, None, &[control])).unwrap();
            let tile = s.state.effective_phone_grid().tiles.iter().find(|tile| tile.kind == crate::PhoneTileKind::Control(control)).unwrap().id;
            DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(tile) }
        } else {
            let panel = s.state.workspace.layout.panel(Panel::Commands).unwrap();
            DrawerAnchor::Tile { panel: panel.id, tile: panel.tiles().iter().find(|tile| tile.control == control).unwrap().id }
        };
        s.state.customization.drawer = Some(ContentDrawer::for_control(control, anchor).unwrap());
        let checkpoint = s.engine.checkpoint();
        assert!(s.operation.active() && s.state.canvas_bar.is_some());
        let reply = key(&mut s, "Escape", true, false, false);
        assert!(reply.handled && reply.cancel_paint);
        assert!(!s.operation.active() && !s.command(CommandId::CancelTransform).enabled);
        assert!(s.state.customization.drawer.is_none(), "Escape retires the cancelled tool's drawer");
        assert!(s.state.canvas_bar.is_none());
        assert_ne!(reply.change.regions & regions::CUSTOMIZATION, 0);
        assert_eq!(s.engine.checkpoint(), checkpoint);
    }
}

#[test]
fn transforms_restore_the_previous_tool_and_cancellation_keeps_history() {
    for outline in [false, true] {
        for selection in [false, true] {
            if outline && !selection { continue; }
            for finish in [CommandId::ApplyTransform, CommandId::CancelTransform, CommandId::ImportImage] {
                let mut s = filled_selection_session();
                if !selection { invoke(&mut s, CommandId::Deselect); }
                invoke(&mut s, CommandId::Pencil);
                let checkpoint = s.engine.checkpoint();
                invoke(&mut s, if outline { CommandId::TransformSelectionOutline } else { CommandId::ScaleRotate });
                let start = s.transform_controls().into_iter().find(|c| c.id == "transform_x").unwrap().value;
                s.dispatch(UiAction::SetToolSetting { id: "transform_x".into(), value: start + 20. }).unwrap();
                assert!(!s.command(CommandId::Redo).enabled);
                invoke(&mut s, finish);
                s.frame(10, 10).unwrap();
                assert!(!s.operation.active());
                assert!(s.command(CommandId::Pencil).selected);
                if finish == CommandId::CancelTransform { assert_eq!(s.engine.checkpoint(), checkpoint); }
                else if outline { assert_ne!(s.engine.document().working.selection, Some(rectangle([100., 100., 300., 300.]))); }
                else { assert_ne!(s.engine.checkpoint(), checkpoint); }
            }

            let mut s = filled_selection_session();
            if !selection { invoke(&mut s, CommandId::Deselect); }
            invoke(&mut s, CommandId::Pencil);
            let checkpoint = s.engine.checkpoint();
            invoke(&mut s, if outline { CommandId::TransformSelectionOutline } else { CommandId::ScaleRotate });
            let start = s.transform_controls().into_iter().find(|c| c.id == "transform_x").unwrap().value;
            let start_quad = s.operation.quad();
            s.dispatch(UiAction::SetToolSetting { id: "transform_x".into(), value: start + 20. }).unwrap();
            assert!(s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled);
            invoke(&mut s, CommandId::Undo);
            s.frame(10, 10).unwrap();
            assert!(s.operation.active());
            assert_eq!(s.operation.quad(), start_quad);
            assert!(!s.command(CommandId::Undo).enabled && s.command(CommandId::Redo).enabled);
            assert_eq!(s.engine.checkpoint(), checkpoint);
            invoke(&mut s, CommandId::CancelTransform);
            s.frame(11, 11).unwrap();
            assert!(!s.operation.active() && s.command(CommandId::Pencil).selected);
            assert_eq!(s.engine.checkpoint(), checkpoint);
        }
    }
}

#[test]
fn artwork_tools_leave_quick_mask_without_changing_the_selection() {
    for platform in Platform::ALL {
        for command in [CommandId::Move, CommandId::ScaleRotate, CommandId::Crop, CommandId::LassoFill, CommandId::EncloseFill, CommandId::Figure] {
            let mut s = session(platform);
            let selection = rectangle([100., 100., 300., 300.]);
            s.fill_selection(selection.clone()).unwrap();
            s.frame(1, 1).unwrap();
            s.layer_edit(canvas_bar_selection_edit(s.engine.document(), Some(selection.clone()))).unwrap();
            invoke(&mut s, CommandId::QuickMask);
            assert!(s.command(command).enabled, "{platform:?} {command:?}");
            invoke(&mut s, command);
            assert!(s.selection_masks.target().is_none(), "{platform:?} {command:?}");
            assert_eq!(s.engine.document().working.selection.as_ref(), Some(&selection));
        }
    }
}

fn mode_choice(bar: &CanvasBarView) -> Vec<CommandId> {
    match &bar.items[0].option {
        ToolOption::Choice { items, .. } => items
            .iter()
            .map(|i| match i.action {
                UiAction::Invoke { command } => command,
                _ => panic!("mode items are commands"),
            })
            .collect(),
        _ => panic!("the transform bar starts with its mode choice"),
    }
}

fn bar_commands(items: &[CanvasBarItem]) -> Vec<CommandId> {
    items
        .iter()
        .filter_map(|item| match &item.option {
            ToolOption::Action { state, .. } => Some(state.id),
            _ => None,
        })
        .collect()
}

fn placed_photo(name: &str) -> UiSession<Recorder> {
    let mut s = UiSession::new(Recorder { tiled_sources: true, ..Default::default() },
        Document::new(layer_core::authored::PortableId::random(), 200, 150, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }), [800, 600], Platform::Gtk).unwrap();
    let photo = layer_core::color::source::rgba8_source([20, 10], |_, _| [255; 4]);
    s.place_layer_source(name, std::sync::Arc::unwrap_or_clone(photo), None).unwrap();
    s
}

fn transformed_photo(name: &str) -> UiSession<Recorder> {
    let mut s = UiSession::new(Recorder { tiled_sources: true, ..Default::default() },
        Document::new(layer_core::authored::PortableId::random(), 200, 150, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }), [800, 600], Platform::Gtk).unwrap();
    let photo = layer_core::color::source::rgba8_source([20, 10], |_, _| [255; 4]);
    s.import_layer_source(name, std::sync::Arc::unwrap_or_clone(photo)).unwrap();
    invoke(&mut s, CommandId::ScaleRotate);
    if s.content_bounds.busy() {
        s.engine.backend_mut().bounds_reply = Some(Ok(layer_core::Rect::from_extent([20, 10])));
        s.frame(1, 1).unwrap();
        s.frame(2, 2).unwrap();
    }
    assert!(s.operation.active());
    s
}

fn measure(bar: &CanvasBarView, item: f32) -> CanvasBarMeasure {
    CanvasBarMeasure {
        context: bar.context,
        label: 0.,
        items: vec![item; bar.items.len()],
        completion: vec![80.; bar.completion.len()],
        more: 40.,
        height: 48.,
        gap: 4.,
        padding: 6.,
    }
}

#[test]
fn every_command_on_a_transform_bar_is_a_tool_action() {
    let mut transform = filled_selection_session();
    invoke(&mut transform, CommandId::ScaleRotate);
    let mut placement = transformed_photo("layer transform actions");
    for (s, mode) in [(&mut transform, CommandId::TransformDistort), (&mut placement, CommandId::TransformFree)] {
        for mode in [mode, CommandId::TransformWarp] {
            let _ = s.dispatch(UiAction::Invoke { command: mode });
            let bar = s.state.canvas_bar.clone().unwrap();
            for item in bar.items.iter().chain(&bar.completion) {
                let commands = match &item.option {
                    ToolOption::Action { state, .. } => vec![state.id],
                    ToolOption::Choice { items, .. } => items.iter().filter_map(|i| match i.action {
                        UiAction::Invoke { command } => Some(command),
                        _ => None,
                    }).collect(),
                    ToolOption::Checklist { .. } | ToolOption::Button { .. } | ToolOption::Gradient(_) | ToolOption::Property { .. } | ToolOption::Levels { .. } | ToolOption::Numeric(_) | ToolOption::Range { .. } => Vec::new(),
                };
                for command in commands {
                    assert!(s.state.tool_actions.iter().any(|a| a.command == command), "{mode:?}: {command:?}");
                }
            }
        }
    }
}

#[test]
fn transform_publishes_a_bar_whose_edits_expire_with_the_transform() {
    let mut s = filled_selection_session();
    assert!(s.state.canvas_bar.is_none());
    let change = invoke(&mut s, CommandId::ScaleRotate);
    assert_ne!(change.regions & regions::CANVAS_BAR, 0);
    let bar = s.state.canvas_bar.clone().expect("transform bar");
    assert_eq!(bar.context.kind, CanvasBarKind::Transform);
    assert_eq!(mode_choice(&bar), [CommandId::TransformFree, CommandId::TransformDistort, CommandId::TransformWarp]);
    assert_eq!(bar_commands(&bar.items), [CommandId::TransformUniform, CommandId::TransformFlipHorizontal, CommandId::TransformSnapping]);
    assert_eq!(bar_commands(&bar.completion), [CommandId::CancelTransform, CommandId::ApplyTransform]);
    assert!(matches!(&bar.items[0].option, ToolOption::Choice { segmented: true, items, .. } if items.iter().all(|i| !i.icon.is_empty() && !i.label.is_empty())), "modes show icons and words");
    assert_eq!(bar.items.iter().map(|i| i.separated).collect::<Vec<_>>(), [false, false, true, false], "a divider follows the modes and their lock");
    assert!(bar.completion[0].separated && bar.completion.iter().chain(&bar.items[1..]).all(|i| i.icon_only), "icons after the modes");
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    assert_eq!(
        menu_labels(&more).into_iter().filter(|section| !section.is_empty()).take(2).collect::<Vec<_>>(),
        [vec!["Flip vertically", "Rotate 90° left", "Rotate 90° right"], vec!["Interpolation"]],
        "the rest of the transform is in More"
    );
    assert!(more.sections.concat().iter().all(|i| i.action != Some(UiAction::Invoke { command: CommandId::ResetTransform })), "Cancel already resets");
    assert!(bar.items.iter().all(|item| !item.accent));
    assert_eq!(bar.completion.iter().map(|item| item.accent).collect::<Vec<_>>(), [false, true], "Apply is the accented step");
    assert_eq!(bar.placement, CanvasBarPlacement::NearObject);
    assert_eq!(bar.anchor, s.transform_document_bounds());
    let first_controls = s.test_controls();
    assert!(first_controls.wrap_action(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::Undo }).is_none(), "only the bar's own actions are accepted");
    let stale_cancel = first_controls.wrap_action(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::CancelTransform }).unwrap();
    let apply = first_controls.wrap_action(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::ApplyTransform }).unwrap();
    s.dispatch(apply).unwrap();
    assert!(!s.operation.active());
    assert_eq!(
        s.state.canvas_bar.as_ref().map(|b| b.context.kind),
        None,
        "the previous brush returns without a selection-tool bar"
    );
    invoke(&mut s, CommandId::ScaleRotate);
    let next = s.state.canvas_bar.clone().unwrap();
    assert_ne!(next.context, bar.context);
    s.dispatch(stale_cancel).unwrap();
    assert!(s.operation.active(), "a previous transform's bar is stale");
}

#[test]
fn canvas_bar_keeps_its_view_during_a_handle_drag_and_follows_the_object_after() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let before = s.state.canvas_bar.clone().unwrap();
    s.transform_pen(event(&s, 1, PenPhase::Down, 1.), Point { x: 150., y: 180. }).unwrap();
    s.transform_pen(event(&s, 2, PenPhase::Move, 1.), Point { x: 350., y: 240. }).unwrap();
    s.frame(2, 2).unwrap();
    assert_eq!(s.state.canvas_bar.as_ref().unwrap().anchor, before.anchor);
    s.transform_pen(event(&s, 3, PenPhase::Up, 1.), Point { x: 350., y: 240. }).unwrap();
    s.frame(3, 3).unwrap();
    let after = s.state.canvas_bar.as_ref().unwrap();
    assert_eq!(after.context, before.context, "the same transform keeps its bar");
    let [x0, _, _, _] = after.anchor.unwrap();
    assert!(x0 > before.anchor.unwrap()[0] + 150.);
}

#[test]
fn the_canvas_bar_hold_covers_contacts_camera_moves_and_floating_drags() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let pointer = |phase| pointer_input(7, phase, PointerKind::Mouse, PointerButton::Primary, [500., 500.], 0);
    let idle = s.canvas_bar_hold();
    assert_eq!(idle % 2, 0);
    s.input(pointer(ContactPhase::Down)).unwrap();
    assert_eq!(s.canvas_bar_hold(), idle + 1, "a canvas contact holds the bar hidden");
    s.input(pointer(ContactPhase::Up)).unwrap();
    assert_eq!(s.canvas_bar_hold() % 2, 0, "it returns once the contact ends");
    let settled = s.canvas_bar_hold();
    invoke(&mut s, CommandId::ZoomIn);
    let zoomed = s.canvas_bar_hold();
    assert!(zoomed != settled && zoomed.is_multiple_of(2), "a camera move hides a bar beside the object until it settles");

    let viewport = [1600., 1000.];
    let group = s.layout(viewport).groups[0].id;
    s.dispatch(UiAction::MoveGroup { group, target: DockTarget::Float { position: [900., 300.] }, viewport }).unwrap();
    let float = s.layout(viewport).groups.into_iter().find(|g| g.id == group && g.floating).unwrap().bounds;
    let grab = [float.x + 20., float.y + 10.];
    let before = s.canvas_bar_hold();
    drag(&mut s, DockItem::Group { group }, ContactPhase::Down, grab, viewport);
    drag(&mut s, DockItem::Group { group }, ContactPhase::Move, [grab[0] + 40., grab[1]], viewport);
    assert_eq!(s.canvas_bar_hold(), before, "moving a floating group keeps the bar visible");
    drag(&mut s, DockItem::Group { group }, ContactPhase::Up, [grab[0] + 40., grab[1]], viewport);
    assert_eq!(s.canvas_bar_hold() % 2, 0);

    invoke(&mut s, CommandId::ShowCanvasActionBar);
    assert_eq!(s.state.canvas_bar.as_ref().unwrap().placement, CanvasBarPlacement::BottomEdge);
    let edge = s.canvas_bar_hold();
    invoke(&mut s, CommandId::ZoomIn);
    s.input(pointer(ContactPhase::Down)).unwrap();
    assert_eq!(s.canvas_bar_hold(), edge, "a bar on the bottom edge stays through contacts and camera moves");
    s.input(pointer(ContactPhase::Up)).unwrap();
}

#[test]
fn hiding_the_canvas_bar_keeps_apply_and_cancel_at_the_bottom_edge() {
    let mut s = filled_selection_session();
    assert!(s.command(CommandId::ShowCanvasActionBar).selected);
    invoke(&mut s, CommandId::ShowCanvasActionBar);
    assert!(!s.state.workspace.layout.canvas_bar);
    assert!(!s.command(CommandId::ShowCanvasActionBar).selected);
    invoke(&mut s, CommandId::ScaleRotate);
    let bar = s.state.canvas_bar.clone().unwrap();
    assert!(bar.items.is_empty());
    assert_eq!(bar_commands(&bar.completion), [CommandId::CancelTransform, CommandId::ApplyTransform]);
    assert_eq!(bar.placement, CanvasBarPlacement::BottomEdge);
    invoke(&mut s, CommandId::CancelTransform);
    invoke(&mut s, CommandId::UndoWorkspace);
    assert!(s.state.workspace.layout.canvas_bar, "the toggle is one workspace history step");
}

fn measured_bar_layout(s: &mut UiSession<Recorder>, dimensions: CanvasBarMeasure) -> Option<CanvasBarLayout> {
    measured_bar_layout_in(s, CanvasBarSlot::Command, dimensions)
}

fn measured_bar_layout_in(s: &mut UiSession<Recorder>, slot: CanvasBarSlot, dimensions: CanvasBarMeasure) -> Option<CanvasBarLayout> {
    let context = dimensions.context;
    s.dispatch(UiAction::MeasureCanvasBar { measure: dimensions }).unwrap();
    let presentation = *s.bar_presentation(slot)?;
    if presentation.context != context { return None; }
    if presentation.layout.is_none() {
        s.dispatch(UiAction::RevealCanvasBar { context, hold: presentation.hold }).unwrap();
    }
    s.bar_presentation(slot).filter(|value| value.context == context)?.layout
}

#[test]
fn canvas_bar_layout_fits_items_and_clears_the_transform_handles() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let bar = s.state.canvas_bar.clone().unwrap();
    let layout = measured_bar_layout(&mut s, measure(&bar, 80.)).expect("current context");
    assert_eq!(layout.items, bar.items.len());
    assert_eq!(layout.side, CanvasBarSide::Below);
    let lowest = s
        .transform_handle_points()
        .into_iter()
        .map(|[_, y]| y)
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(layout.bounds.y > lowest + canvas_bar::CANVAS_BAR_MARGIN);
    assert_eq!(measured_bar_layout(&mut s, measure(&bar, 5000.)).unwrap().items, 0, "items that do not fit go to More");
    let stale = CanvasBarMeasure {
        context: CanvasBarContext { generation: bar.context.generation + 1, ..bar.context },
        ..measure(&bar, 80.)
    };
    assert!(measured_bar_layout(&mut s, stale).is_none());
    let menu = s.canvas_bar_menu(bar.context, 0).unwrap();
    let first = &menu.sections[0][0];
    assert_eq!(first.label, "Mode");
    let controls = s.test_controls();
    assert_eq!(
        first.sections[0][0].action,
        controls.wrap_action(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::TransformFree })
    );
    let expected_hide = controls.wrap_action(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::ShowCanvasActionBar });
    assert!(menu
        .sections
        .iter()
        .flatten()
        .any(|item| item.action == expected_hide));
}

#[test]
fn canvas_bar_stays_in_the_window_when_docks_leave_no_work_area() {
    let mut s = filled_selection_session();
    s.state.phone.platform = Some(Platform::Windows);
    s.set_viewport([360., 640.], [360, 640]).unwrap();
    assert!(s.layout([360., 640.]).work_area.width < 200., "the docks fill a phone-width window");
    invoke(&mut s, CommandId::ScaleRotate);
    let waiting = *s.canvas_bar_presentation().unwrap();
    s.dispatch(UiAction::RevealCanvasBar { context: waiting.context, hold: waiting.hold }).unwrap();
    let bar = s.state.canvas_bar.clone().unwrap();
    let layout = measured_bar_layout(&mut s, measure(&bar, 90.)).unwrap();
    assert_eq!(layout.side, CanvasBarSide::BottomEdge);
    assert!(layout.bounds.x >= 0. && layout.bounds.x + layout.bounds.width <= 360., "{layout:?}");
    assert!(layout.items < bar.items.len(), "items that do not fit the window go to More");
}

#[test]
fn canvas_bar_uses_the_window_width_before_it_would_show_only_more() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::RectangleSelect);
    let bar = s.state.canvas_bar.clone().unwrap();
    assert_eq!(bar.context.kind, CanvasBarKind::Selection);
    let work = s.layout([1600., 1000.]).work_area;
    let wide = measure(&bar, work.width - 60.);
    let margin = canvas_bar::CANVAS_BAR_MARGIN;
    assert!(2. * (wide.padding + margin) + wide.more <= work.width, "More alone fits the work area");
    let layout = measured_bar_layout(&mut s, wide.clone()).unwrap();
    assert_eq!(layout.items, 1, "the bar leaves the work area to show its first item");
    assert_eq!(layout.side, CanvasBarSide::BottomEdge, "a bar across the docks keeps to the bottom edge");
    assert!(layout.bounds.width > work.width - 2. * margin, "{layout:?} {work:?}");
    assert!(layout.bounds.x >= 0. && layout.bounds.x + layout.bounds.width <= 1600., "{layout:?}");
}

#[test]
fn placements_hint_the_layer_their_drags_may_move() {
    let mut s = placed_photo("hinted placement");
    let photo = s.engine.document().working.occurrence.unwrap();
    assert_eq!(s.engine.backend().moving_layer, Some(photo), "a placement hints its image layer");
    invoke(&mut s, CommandId::ApplyTransform);
    assert_eq!(s.engine.backend().moving_layer, None, "finishing a placement clears the hint");
}

#[test]
fn image_placement_bar_offers_object_commands_and_counts_a_batch() {
    let mut s = placed_photo("bar placement");
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    s.frame(0, 0).unwrap();
    let waiting = *s.canvas_bar_presentation().unwrap();
    s.dispatch(UiAction::RevealCanvasBar { context: waiting.context, hold: waiting.hold }).unwrap();
    let bar = s.state.canvas_bar.clone().expect("placement bar");
    assert_eq!(bar.context.kind, CanvasBarKind::Placement);
    let [x0, y0, x1, y1] = bar.anchor.expect("the bar is anchored to the placed image");
    assert_eq!([x1 - x0, y1 - y0], [20., 10.]);
    assert_ne!(measured_bar_layout(&mut s, measure(&bar, 40.)).unwrap().side, CanvasBarSide::BottomEdge, "the bar sits beside the image");
    assert_eq!(bar_commands(&bar.items), [CommandId::TransformFlipHorizontal, CommandId::PlacementOriginalSize]);
    assert!(bar.items.iter().all(|item| item.icon_only));
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    assert_eq!(
        menu_labels(&more).into_iter().filter(|section| !section.is_empty()).take(2).collect::<Vec<_>>(),
        [vec!["Flip vertically", "Rotate 90° left", "Rotate 90° right"], vec!["Interpolation"]],
        "the rest of the image transform is in More"
    );
    assert_eq!(bar.label, None);
    assert_eq!(bar_commands(&bar.completion), [CommandId::CancelTransform, CommandId::ApplyTransform]);
    invoke(&mut s, CommandId::CancelTransform);
    let photo = layer_core::color::source::rgba8_source([20, 10], |_, _| [255; 4]);
    let source = std::sync::Arc::unwrap_or_clone(photo);
    s.place_layer_sources(vec![("First".into(), source.clone()), ("Second".into(), source)], None, None).unwrap();
    s.frame(1, 1).unwrap();
    let batch = s.state.canvas_bar.as_ref().unwrap();
    assert_eq!(batch.label.as_deref(), Some("2 layers"));
    assert_ne!(batch.context, bar.context);
    let context = batch.context;
    let caption = batch.label.as_ref().unwrap().as_ptr();
    invoke(&mut s, CommandId::ZoomIn);
    s.frame(2, 2).unwrap();
    let moved = s.state.canvas_bar.as_ref().unwrap();
    assert_eq!(moved.context, context);
    assert_eq!(moved.label.as_ref().unwrap().as_ptr(), caption);
    assert!(s.objects.placing());
    invoke(&mut s, CommandId::ApplyTransform);
    s.frame(3, 3).unwrap();
    assert!(s.state.canvas_bar.is_none());
    invoke(&mut s, CommandId::Move);
    let selected = s.state.canvas_bar.as_ref().unwrap();
    assert_eq!(selected.context.kind, CanvasBarKind::Transform);
    assert_eq!(bar_commands(&selected.items), bar_commands(&bar.items));
    assert!(selected.completion.is_empty());
    for (language, caption) in [(UiLanguage::English, "2 layers"), (UiLanguage::Japanese, "レイヤー2個")] {
        s.set_localization(Localizer::shared(language));
        s.frame(4, 4).unwrap();
        assert_eq!(s.state.canvas_bar.as_ref().unwrap().label.as_deref(), Some(caption));
    }
}

#[test]
fn transform_flips_quarter_turns_and_reset_keep_the_box_centred() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    s.dispatch(UiAction::SetToolSetting { id: "transform_angle".into(), value: 0.3 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "transform_skew".into(), value: 0.2 }).unwrap();
    s.dispatch(UiAction::SetToolSetting { id: "transform_x".into(), value: 25. }).unwrap();
    s.frame(2, 2).unwrap();
    let preview = |s: &mut UiSession<Recorder>| s.renderer_mut().transform.clone().unwrap().targets[0].transform.as_affine().unwrap();
    let settled = preview(&mut s);
    let [x0, y0, x1, y1] = s.transform_document_bounds().unwrap();
    let centre = Point { x: (x0 + x1) * 0.5, y: (y0 + y1) * 0.5 };
    let close = |a: layer_core::Affine, b: layer_core::Affine| a.0.iter().zip(b.0).all(|(x, y)| (x - y).abs() < 1e-3);
    for (command, times) in [
        (CommandId::TransformFlipHorizontal, 2),
        (CommandId::TransformFlipVertical, 2),
        (CommandId::TransformRotateRight, 4),
        (CommandId::TransformRotateLeft, 4),
    ] {
        for _ in 0..times {
            invoke(&mut s, command);
        }
        s.frame(3, 3).unwrap();
        assert!(close(preview(&mut s), settled), "{command:?} returns after {times}");
    }
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    s.frame(4, 4).unwrap();
    let flipped = preview(&mut s);
    let mirror = layer_core::Affine::translation(Point { x: -centre.x, y: -centre.y })
        .then(layer_core::Affine([-1., 0., 0., 1., 0., 0.]))
        .then(layer_core::Affine::translation(centre));
    assert!(close(flipped, settled.then(mirror)), "flip mirrors about the box centre: {flipped:?}");
    invoke(&mut s, CommandId::ResetTransform);
    s.frame(5, 5).unwrap();
    assert_eq!(preview(&mut s), layer_core::Affine::IDENTITY, "reset returns to the session start");
    assert!(s.operation.active());
}

#[test]
fn flipping_a_photo_layer_commits_one_resample_of_its_current_pixels() {
    let mut s = transformed_photo("flip placement");
    invoke(&mut s, CommandId::ApplyTransform);
    let placed = s.engine.document().clone();
    invoke(&mut s, CommandId::ScaleRotate);
    if s.content_bounds.busy() {
        s.engine.backend_mut().bounds_reply = Some(Ok(layer_core::Rect::from_extent([20, 10])));
        s.frame(3, 3).unwrap();
        s.frame(4, 4).unwrap();
    }
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    invoke(&mut s, CommandId::TransformRotateRight);
    invoke(&mut s, CommandId::ApplyTransform);
    let Some(layer_render::SnapshotRequest::TransformPixels(plan)) = s.engine.backend().snapshot_requests.last() else { panic!("a resample job") };
    let [a, b, c, d, _, _] = plan.targets[0].map.as_affine().unwrap().0;
    assert!(a.abs() < 1e-4 && d.abs() < 1e-4 && (b * c) > 0.9, "a mirrored quarter turn: {a} {b} {c} {d}");
    assert_eq!(s.engine.document(), &placed, "the document changes only when the resampled pixels arrive");
}

fn rectangle_selection(s: &mut UiSession<Recorder>, [x0, y0, x1, y1]: [f32; 4]) {
    let selection = rectangle([x0, y0, x1, y1]);
    s.layer_edit(canvas_bar_selection_edit(s.engine.document(), Some(selection))).unwrap();
    s.frame(1, 1).unwrap();
}

#[test]
fn selection_bar_follows_selection_tools_commands_and_history() {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    invoke(&mut s, CommandId::RectangleSelect);
    rectangle_selection(&mut s, [100., 100., 300., 250.]);
    let bar = s.state.canvas_bar.clone().expect("selection bar with a selection tool");
    assert_eq!(bar.context.kind, CanvasBarKind::Selection);
    assert_eq!(bar.placement, CanvasBarPlacement::NearObject);
    let [x0, y0, x1, y1] = bar.anchor.unwrap();
    assert!(x0 <= 100. && y0 <= 100. && x1 >= 300. && y1 >= 250.);
    assert_eq!(
        bar.items.iter().map(|item| (
            bar_commands(std::slice::from_ref(item)).first().copied(), item.label.as_ref(), item.menu, item.icon_only, item.separated,
        )).collect::<Vec<_>>(),
        [
            (Some(CommandId::ScaleRotate), "", None, true, false),
            (Some(CommandId::CopySelectionToLayer), "Copy and Cut", Some(CanvasBarMenu::Copy), true, false),
            (Some(CommandId::RefineEdge), "", None, true, false),
            (Some(CommandId::FillSelection), "", None, true, false),
            (Some(CommandId::ClearSelected), "", None, true, false),
            (None, "Filter", Some(CanvasBarMenu::Adjust), true, false),
            (Some(CommandId::MaskSelection), "Mask", Some(CanvasBarMenu::Mask), true, false),
            (Some(CommandId::InvertSelection), "", None, true, true),
            (Some(CommandId::FeatherSelection), "Refine", Some(CanvasBarMenu::Refine), true, false),
        ],
        "uses of the selection, then changes to it"
    );
    assert_eq!(bar_commands(&bar.completion), [CommandId::Deselect]);
    assert!(bar.completion[0].separated, "the exit follows a divider");
    assert_eq!(bar.items.iter().find(|i| i.menu == Some(CanvasBarMenu::Copy)).unwrap().icon, Some("copy"));
    assert!(bar.has_drawer() && bar.key.as_deref() == Some(SELECTION_BAR_KEY) && !bar.resettable);
    assert!(s.canvas_bar_menu(bar.context, bar.items.len()).is_none());
    let entry_ids: Vec<&str> = bar.entries.iter().map(|e| e.id.as_str()).collect();
    assert!(entry_ids.contains(&"clear_outside") && entry_ids.contains(&"select_all"));
    assert!(!entry_ids.iter().any(|id| matches!(*id, "reselect" | "deselect" | "move_leave_copy")));
    invoke(&mut s, CommandId::Brush);
    assert!(s.state.canvas_bar.is_none(), "painting inside a selection shows no bar");
    invoke(&mut s, CommandId::Move);
    assert!(s.state.canvas_bar.is_some(), "Move offers the selection bar");
    invoke(&mut s, CommandId::Eyedropper);
    assert!(s.state.canvas_bar.is_none());
    invoke(&mut s, CommandId::SelectAll);
    assert!(s.state.canvas_bar.is_some(), "a selection command arms the bar until the tool changes");
    invoke(&mut s, CommandId::Brush);
    assert!(s.state.canvas_bar.is_none());
    invoke(&mut s, CommandId::Eyedropper);
    assert!(s.state.canvas_bar.is_none(), "a tool change disarms it");
    invoke(&mut s, CommandId::Deselect);
    invoke(&mut s, CommandId::Undo);
    assert!(s.engine.document().working.selection.is_some());
    assert!(s.state.canvas_bar.is_none(), "undo restores the selection without offering the bar");
    invoke(&mut s, CommandId::InvertSelection);
    invoke(&mut s, CommandId::RectangleSelect);
    let inverted = s.state.canvas_bar.clone().unwrap();
    assert_eq!(inverted.placement, CanvasBarPlacement::BottomEdge, "an inverted selection surrounds the view");
    let deselect = s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::Deselect }).unwrap();
    s.dispatch(deselect).unwrap();
    assert!(s.engine.document().working.selection.is_none());
    assert!(s.state.canvas_bar.is_none());
}

#[test]
fn selection_bar_masks_the_active_layer_in_one_step() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::Move);
    let _bar = s.state.canvas_bar.clone().unwrap();
    let before = s.engine.document().clone();
    let mask = s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::MaskSelection }).unwrap();
    s.dispatch(mask).unwrap();
    s.frame(2, 2).unwrap();
    let doc = s.engine.document();
    assert!(doc.scene().occurrence(doc.working.occurrence.unwrap()).unwrap().mask.is_some());
    assert!(doc.working.selection.is_none(), "masking consumes the selection");
    invoke(&mut s, CommandId::Undo);
    s.frame(3, 3).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before);
    assert_eq!(s.engine.document().working.selection, before.working.selection);
}

#[test]
fn a_stroke_that_misses_the_transform_publishes_nothing() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    s.frame(2, 2).unwrap();
    let before = s.operation.quad();
    let outside = Point { x: 900., y: 800. };
    s.transform_pen(event(&s, 1, PenPhase::Down, 1.), outside).unwrap();
    for (sequence, x) in [(2, 910.), (3, 930.)] {
        s.transform_pen(event(&s, sequence, PenPhase::Move, 1.), Point { x, y: 800. }).unwrap();
        assert_eq!(s.frame(sequence, sequence).unwrap().regions, 0);
    }
    s.transform_pen(event(&s, 4, PenPhase::Up, 1.), Point { x: 930., y: 800. }).unwrap();
    assert_eq!(s.frame(4, 4).unwrap().regions, 0);
    assert_eq!(s.operation.quad(), before);
}

#[test]
fn handle_drags_publish_values_and_the_document_only_on_release() {
    {
        let mut s = filled_selection_session();
        invoke(&mut s, CommandId::ScaleRotate);
        s.frame(2, 2).unwrap();
        let value = |s: &UiSession<Recorder>| s.state.tool_settings.iter().find(|c| c.id == "transform_x").unwrap().value;
        let placement = |s: &UiSession<Recorder>| s.engine.document().scene().occurrence(s.engine.document().working.occurrence.unwrap()).unwrap().offset;
        let before = (value(&s), placement(&s));
        let quad = s.operation.quad();
        let centre = Point { x: (quad[0].x + quad[2].x) * 0.5 - 30., y: (quad[0].y + quad[2].y) * 0.5 - 20. };
        let moved = Point { x: centre.x + 40., y: centre.y + 20. };
        assert!(!s.hold_canvas_backdrop());
        s.transform_pen(event(&s, 1, PenPhase::Down, 1.), centre).unwrap();
        assert_eq!(s.frame(3, 3).unwrap().regions, 0, "a drag starts without publishing");
        assert!(s.hold_canvas_backdrop());
        assert!(!s.command(CommandId::CancelSelection).enabled, "a transform drag is not a selection gesture");
        s.transform_pen(event(&s, 2, PenPhase::Move, 1.), moved).unwrap();
        let change = s.frame(4, 4).unwrap();
        assert_eq!(change.regions & (regions::BRUSH | regions::DOCUMENT), 0, "drag samples leave the panels alone");
        assert_eq!(value(&s), before.0);
        assert!(s.renderer_mut().transform.clone().unwrap().moving);
        assert_eq!(placement(&s), before.1);
        s.transform_pen(event(&s, 3, PenPhase::Up, 1.), moved).unwrap();
        let change = s.frame(5, 5).unwrap();
        assert!(!s.hold_canvas_backdrop());
        assert_ne!(change.regions & regions::BRUSH, 0, "release publishes the new values");
        assert!(change.regions & regions::COMMANDS == 0, "release publishes values, not availability");
        assert!((value(&s) - before.0 - 40.).abs() < 0.01, "{} -> {}", before.0, value(&s));
    }
}

#[test]
fn a_finger_reaches_the_handles_of_every_transform() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let [x0, y0, x1, y1] = s.transform_document_bounds().unwrap();
    let m = s.state.camera.document_to_surface();
    let surface = |x: f32, y: f32| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
    let touch = |id, phase, position| pointer_input(id, phase, PointerKind::Touch, PointerButton::Primary, position, 0);
    let inside = surface((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    assert!(s.input(touch(1, ContactPhase::Down, inside)).unwrap().paint, "a finger inside the box moves it");
    s.input(touch(1, ContactPhase::Up, inside)).unwrap();
    let outside = surface(x1 + 300., y1 + 300.);
    assert!(!s.input(touch(2, ContactPhase::Down, outside)).unwrap().paint, "elsewhere a finger navigates");
    s.input(touch(2, ContactPhase::Up, outside)).unwrap();
}

#[test]
fn distort_moves_corners_folds_back_and_resets() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    s.frame(2, 2).unwrap();
    let preview = |s: &mut UiSession<Recorder>| s.renderer_mut().transform.as_ref().unwrap().targets[0].transform.placement.clone();
    invoke(&mut s, CommandId::TransformDistort);
    assert!(s.command(CommandId::TransformDistort).selected);
    let bar = s.state.canvas_bar.clone().unwrap();
    assert!(bar_commands(&bar.items).contains(&CommandId::TransformPerspective), "Perspective appears with Distort");
    let quad = s.operation.quad();
    let target = Point { x: quad[1].x + 40., y: quad[1].y - 30. };
    drag_to(&mut s, quad[1], target);
    s.frame(3, 3).unwrap();
    assert!(preview(&mut s).as_affine().is_none(), "a lone corner drag is perspective");
    let moved = s.operation.quad();
    for (i, corner) in moved.iter().enumerate() {
        let expected = if i == 1 { target } else { quad[i] };
        assert!((corner.x - expected.x).abs() < 0.01 && (corner.y - expected.y).abs() < 0.01, "corner {i}: {corner:?}");
    }
    invoke(&mut s, CommandId::TransformFree);
    assert!(s.operation.distorted(), "a perspective quad stays folded under Free");
    invoke(&mut s, CommandId::ResetTransform);
    s.frame(4, 4).unwrap();
    assert!(s.command(CommandId::TransformFree).selected);
    assert_eq!(preview(&mut s), layer_core::LayerPlacement::IDENTITY);
    invoke(&mut s, CommandId::TransformDistort);
    let quad = s.operation.quad();
    let edge = Point { x: (quad[0].x + quad[1].x) * 0.5, y: (quad[0].y + quad[1].y) * 0.5 };
    drag_to(&mut s, edge, Point { x: edge.x + 50., y: edge.y });
    invoke(&mut s, CommandId::TransformFree);
    s.frame(5, 5).unwrap();
    assert!(!s.operation.distorted(), "a parallelogram folds back into the pose exactly");
    assert!(s.operation.shear().abs() > 0.1, "an edge drag skews: {}", s.operation.shear());
    invoke(&mut s, CommandId::CancelTransform);
}

#[test]
fn perspective_mirrors_a_corner_drag_onto_its_neighbour() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::TransformDistort);
    invoke(&mut s, CommandId::TransformPerspective);
    let quad = s.operation.quad();
    s.transform_pen(event(&s, 1, PenPhase::Down, 1.), quad[0]).unwrap();
    s.transform_pen(event(&s, 2, PenPhase::Move, 1.), Point { x: quad[0].x + 30., y: quad[0].y + 4. }).unwrap();
    let moved = s.operation.quad();
    assert!((moved[0].x - quad[0].x - 30.).abs() < 0.01 && (moved[0].y - quad[0].y).abs() < 0.01);
    assert!((moved[1].x - quad[1].x + 30.).abs() < 0.01, "the top edge narrows symmetrically");
    assert!((moved[2].x - quad[2].x).abs() < 0.01 && (moved[3].x - quad[3].x).abs() < 0.01);
}

#[test]
fn photo_distort_and_warp_preserve_retained_source_and_geometry() {
    let mut s = transformed_photo("retained photo geometry");
    let source = canvas_bar_paint(s.engine.document(), s.engine.document().scene().order()[0]).base.clone();
    for command in [CommandId::TransformDistort, CommandId::TransformWarp, CommandId::TransformFree] {
        assert!(s.command(command).enabled);
        invoke(&mut s, command);
        assert_eq!(canvas_bar_paint(s.engine.document(), s.engine.document().scene().order()[0]).base, source);
    }
    invoke(&mut s, CommandId::CancelTransform);
}

#[test]
fn changing_transform_modes_keeps_the_accepted_transform() {
    let mut s = transformed_photo("mode cycle");
    s.frame(3, 3).unwrap();
    let preview = |s: &mut UiSession<Recorder>| s.renderer_mut().transform.as_ref().unwrap().targets[0].transform.clone();
    let accepted = preview(&mut s);
    for command in [CommandId::TransformDistort, CommandId::TransformWarp, CommandId::TransformFree] {
        invoke(&mut s, command);
        s.frame(4, 4).unwrap();
        assert!(s.command(command).selected);
        let current = preview(&mut s);
        assert_eq!(current.placement.outer, accepted.placement.outer, "{command:?} keeps the pose");
        assert!(current.placement.mesh.is_none(), "{command:?} adds no mesh until a node moves");
    }
    assert_eq!(preview(&mut s), accepted, "returning to Free restores the accepted transform");
    invoke(&mut s, CommandId::CancelTransform);
}

fn interpolation_menu(s: &UiSession<Recorder>) -> Option<Vec<ContextMenuItem>> {
    let bar = s.state.canvas_bar.as_ref()?;
    assert!(bar.items.iter().all(|item| !matches!(item.option, ToolOption::Choice { id: "transform-interpolation", .. })), "interpolation stays off the bar");
    let more = s.canvas_bar_menu(bar.context, bar.items.len())?;
    more.sections.into_iter().flatten().find(|item| item.label == "Interpolation")?.sections.into_iter().next()
}

#[test]
fn interpolation_follows_the_mode_until_chosen_and_stays_chosen() {
    use layer_core::Interpolation;
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    s.frame(2, 2).unwrap();
    let preview = |s: &mut UiSession<Recorder>| s.renderer_mut().transform.clone().unwrap().targets[0].transform.placement.interpolation;
    assert_eq!(preview(&mut s), Interpolation::Linear);
    assert_eq!(
        interpolation_menu(&s).unwrap().iter().map(|i| (i.label.as_str(), i.selected)).collect::<Vec<_>>(),
        [("Nearest neighbor", Some(false)), ("Bilinear", Some(true)), ("Bicubic", Some(false)), ("Lanczos", Some(false))]
    );
    invoke(&mut s, CommandId::TransformDistort);
    s.frame(3, 3).unwrap();
    assert_eq!(preview(&mut s), Interpolation::Bicubic, "Distort defaults to Bicubic");
    assert!(s.command(CommandId::TransformBicubic).selected);
    let quad = s.operation.quad();
    s.transform_pen(event(&s, 1, PenPhase::Down, 1.), quad[2]).unwrap();
    s.transform_pen(event(&s, 2, PenPhase::Move, 1.), Point { x: quad[2].x + 20., y: quad[2].y + 10. }).unwrap();
    s.frame(4, 4).unwrap();
    assert!(s.renderer_mut().transform.clone().unwrap().moving, "a dragged preview is moving");
    s.transform_pen(event(&s, 3, PenPhase::Up, 1.), Point { x: quad[2].x + 20., y: quad[2].y + 10. }).unwrap();
    s.frame(5, 5).unwrap();
    assert!(!s.renderer_mut().transform.clone().unwrap().moving, "the still preview draws the chosen filter");
    let menu = interpolation_menu(&s).unwrap();
    assert_eq!(
        menu.iter().map(|i| (i.label.as_str(), i.selected)).collect::<Vec<_>>(),
        [("Nearest neighbor", Some(false)), ("Bilinear", Some(false)), ("Bicubic", Some(true)), ("Lanczos", Some(false))]
    );
    s.dispatch(menu[3].action.clone().unwrap()).unwrap();
    s.frame(6, 6).unwrap();
    assert_eq!(preview(&mut s), Interpolation::Lanczos);
    assert!(s.command(CommandId::TransformLanczos).selected);
    s.dispatch(menu[0].action.clone().unwrap()).unwrap();
    s.frame(6, 6).unwrap();
    assert_eq!(preview(&mut s), Interpolation::Nearest);
    invoke(&mut s, CommandId::TransformFree);
    s.frame(7, 7).unwrap();
    assert_eq!(preview(&mut s), Interpolation::Nearest, "a chosen interpolation outlasts mode changes");
    invoke(&mut s, CommandId::CancelTransform);
    invoke(&mut s, CommandId::ScaleRotate);
    s.frame(8, 8).unwrap();
    assert_eq!(preview(&mut s), Interpolation::Nearest, "and later transforms");
    assert!(s.state.tool_actions.iter().any(|a| a.command == CommandId::TransformBicubic));
}

fn distorted_pixel_selection() -> UiSession<Recorder> {
    let mut s = filled_selection_session();
    let doc = s.engine.document();
    let extent = doc.target_extent(doc.working.target.unwrap());
    let row = extent[0].div_ceil(4) as usize;
    let mut words = vec![0u32; row * extent[1] as usize];
    for y in 100..300 {
        for x in (100..300).step_by(4) {
            words[y * row + x / 4] = u32::MAX;
        }
    }
    let pixels = layer_core::SelectionPixels::bytes(extent, [100, 100, 300, 300], words).unwrap();
    s.layer_edit(canvas_bar_selection_edit(s.engine.document(), Some(layer_core::Selection::pixels(std::sync::Arc::new(pixels)))))
        .unwrap();
    invoke(&mut s, CommandId::ScaleRotate);
    s.frame(2, 2).unwrap();
    invoke(&mut s, CommandId::TransformDistort);
    let quad = s.operation.quad();
    drag_to(&mut s, quad[1], Point { x: quad[1].x + 40., y: quad[1].y - 30. });
    s.frame(3, 3).unwrap();
    s
}

fn resampled_reply(s: &mut UiSession<Recorder>) -> layer_render::RegionResult {
    let request = s.renderer_mut().region_requests.last().cloned().expect("a coverage request");
    assert!(matches!(request.source, layer_render::RegionSource::TransformedSelection { .. }));
    let doc = s.engine.document();
    let extent = doc.target_extent(doc.working.target.unwrap());
    let words = vec![u32::MAX; extent[0].div_ceil(4) as usize * extent[1] as usize];
    layer_render::RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
        tonal_sample: None,
        placement: layer_core::Affine::IDENTITY,
        request_id: request.request_id,
        pixels: std::sync::Arc::new(layer_core::SelectionPixels::bytes(extent, [0, 0, extent[0], extent[1]], words).unwrap()),
    }
}

#[test]
fn applying_a_distorted_pixel_selection_waits_for_its_resampled_coverage() {
    let mut s = distorted_pixel_selection();
    let before = s.engine.document().clone();
    invoke(&mut s, CommandId::ApplyTransform);
    s.frame(4, 4).unwrap();
    assert!(s.operation.active(), "the transform stays open until its coverage returns");
    assert!(!s.can_park_document());
    assert!(s.park_document().is_err());
    assert!(!s.command(CommandId::ApplyTransform).enabled);
    assert_eq!(s.command_disabled_reason(CommandId::ApplyTransform).as_deref(), Some("Applying the transform"));
    assert!(s.command(CommandId::CancelTransform).enabled);
    let reply = resampled_reply(&mut s);
    s.renderer_mut().region_reply = Some(reply);
    let change = s.frame(5, 5).unwrap();
    assert!(!s.operation.active());
    assert_ne!(change.regions & regions::DOCUMENT, 0);
    assert_ne!(change.regions & regions::BRUSH, 0, "Tool Options follow the Apply in the same frame");
    assert!(s.engine.document().working.selection.is_some());
    invoke(&mut s, CommandId::Undo);
    s.frame(10, 10).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before);
}

#[test]
fn cancelling_or_editing_a_pending_apply_discards_its_coverage() {
    let mut s = distorted_pixel_selection();
    let before = s.engine.document().clone();
    invoke(&mut s, CommandId::ApplyTransform);
    s.frame(4, 4).unwrap();
    let reply = resampled_reply(&mut s);
    invoke(&mut s, CommandId::CancelTransform);
    s.renderer_mut().region_reply = Some(reply);
    s.frame(5, 5).unwrap();
    assert!(!s.operation.active());
    assert_live_artwork_eq(s.engine.document(), &before);

    let mut s = distorted_pixel_selection();
    invoke(&mut s, CommandId::ApplyTransform);
    s.frame(4, 4).unwrap();
    let reply = resampled_reply(&mut s);
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    assert!(s.command(CommandId::ApplyTransform).enabled, "an edit supersedes the pending Apply");
    s.renderer_mut().region_reply = Some(reply);
    s.frame(5, 5).unwrap();
    assert!(s.operation.active(), "the stale coverage is discarded");
}

#[test]
fn a_press_that_moves_nothing_keeps_the_pending_apply() {
    let mut s = distorted_pixel_selection();
    invoke(&mut s, CommandId::ApplyTransform);
    s.frame(4, 4).unwrap();
    let reply = resampled_reply(&mut s);
    let quad = s.operation.quad();
    let centre = Point { x: (quad[0].x + quad[2].x) * 0.5 - 30., y: (quad[0].y + quad[2].y) * 0.5 - 20. };
    for corner in [centre, quad[2]] {
        drag_to(&mut s, corner, corner);
        s.frame(5, 5).unwrap();
        assert!(!s.command(CommandId::ApplyTransform).enabled, "the Apply is still pending");
    }
    s.renderer_mut().region_reply = Some(reply);
    s.frame(6, 6).unwrap();
    assert!(!s.operation.active(), "the pending Apply completes");
}

#[test]
fn a_failed_apply_leaves_the_transform_ready_to_apply_again() {
    let mut s = distorted_pixel_selection();
    invoke(&mut s, CommandId::ApplyTransform);
    s.frame(4, 4).unwrap();
    let reply = resampled_reply(&mut s);
    s.renderer_mut().region_reply = Some(reply.clone());
    s.renderer_mut().region_fails = true;
    assert!(s.frame(5, 5).is_err(), "the failed readback is reported");
    s.renderer_mut().region_fails = false;
    assert!(s.command(CommandId::ApplyTransform).enabled, "a failed readback ends the pending Apply");
    s.frame(6, 6).unwrap();
    assert!(s.state.commands.iter().any(|c| c.id == CommandId::ApplyTransform && c.enabled));

    invoke(&mut s, CommandId::ApplyTransform);
    s.frame(7, 7).unwrap();
    let pixels = layer_core::SelectionPixels::bytes([4, 4], [0, 0, 4, 4], vec![u32::MAX; 4]).unwrap();
    s.renderer_mut().region_reply = Some(layer_render::RegionResult { translucent_seed: false, colour_on_solid: false, underfill: None,
        request_id: s.renderer_mut().region_requests.last().unwrap().request_id,
        pixels: std::sync::Arc::new(pixels),
        ..reply
    });
    let change = s.frame(8, 8).unwrap();
    assert!(s.operation.active() && s.state.host_error.is_some(), "a refused result keeps the transform open");
    assert_ne!(change.regions & regions::COMMANDS, 0, "the same frame publishes Apply again");
    assert!(s.state.commands.iter().any(|c| c.id == CommandId::ApplyTransform && c.enabled));
}

fn preview_map(s: &mut UiSession<Recorder>) -> layer_core::LayerPlacement {
    s.renderer_mut().transform.as_ref().unwrap().targets[0].transform.placement.clone()
}

fn close(a: Point, b: Point, tolerance: f32) -> bool {
    (a.x - b.x).abs() <= tolerance && (a.y - b.y).abs() <= tolerance
}

fn drag_to(s: &mut UiSession<Recorder>, from: Point, to: Point) {
    s.transform_pen(event(s, 1, PenPhase::Down, 1.), from).unwrap();
    s.transform_pen(event(s, 2, PenPhase::Move, 1.), to).unwrap();
    s.transform_pen(event(s, 3, PenPhase::Up, 1.), to).unwrap();
}

#[test]
fn warp_seeds_from_the_transform_and_bends_through_nodes_and_tangents() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::TransformRotateRight);
    s.frame(2, 2).unwrap();
    let rotated = preview_map(&mut s);
    invoke(&mut s, CommandId::TransformWarp);
    s.frame(3, 3).unwrap();
    assert!(s.command(CommandId::TransformWarp).selected);
    assert!(s.command(CommandId::WarpGridThree).selected, "three by three cells by default");
    assert_eq!(s.command_disabled_reason(CommandId::TransformPerspective).as_deref(), Some("Choose Distort first"));
    assert_eq!(s.transform_interpolation(), Some(layer_core::Interpolation::Bicubic));
    let mesh = s.operation.mesh().expect("Warp seeds a mesh");
    assert_eq!(mesh.node_count(), 16);
    for corner in [Point { x: 150., y: 150. }, Point { x: 250., y: 180. }, Point { x: 200., y: 250. }] {
        assert!(close(preview_map(&mut s).map(corner).unwrap(), rotated.map(corner).unwrap(), 0.01), "the seed keeps the quarter turn");
    }
    let bar = s.state.canvas_bar.clone().unwrap();
    let grid = bar.items.iter().find(|i| i.menu == Some(CanvasBarMenu::WarpGrid)).expect("the Warp grid menu");
    assert_eq!((grid.label.as_ref(), grid.icon_only), ("3 × 3", false), "the grid menu shows its cells");
    assert_eq!(
        menu_labels(&s.canvas_bar_choice_menu(bar.context, "warp_grid").unwrap()),
        [vec!["3 × 3 warp grid", "4 × 4 warp grid", "5 × 5 warp grid"], vec!["Split Vertically", "Split Horizontally", "Split Crosswise"], vec!["Reset Grid"]]
    );
    assert!(bar_commands(&bar.items).contains(&CommandId::WarpSelectPoints));
    assert!(s.state.tool_settings.is_empty(), "the pose fields do not apply to a mesh");

    let node = mesh.node(5).unwrap();
    let outer = preview_map(&mut s).outer;
    let node_on_canvas = outer.map(node).unwrap();
    let moved_on_canvas = Point { x: node_on_canvas.x + 30., y: node_on_canvas.y + 20. };
    let moved = outer.inverse().unwrap().map(moved_on_canvas).unwrap();
    drag_to(&mut s, node_on_canvas, moved_on_canvas);
    s.frame(4, 4).unwrap();
    let mesh = s.operation.mesh().unwrap();
    assert!(close(mesh.node(5).unwrap(), moved, 0.01), "a node follows the pen");
    assert!(preview_map(&mut s).mesh.is_some());
    let tangent = mesh.tangent(5, 0).expect("the pressed node shows its tangents");
    let pulled = Point { x: tangent.x, y: tangent.y + 25. };
    drag_to(&mut s, outer.map(tangent).unwrap(), outer.map(pulled).unwrap());
    assert!(close(s.operation.mesh().unwrap().tangent(5, 0).unwrap(), pulled, 0.01), "a tangent handle follows the pen");
    s.frame(5, 5).unwrap();

    let probe = Point { x: 200., y: 200. };
    let before = preview_map(&mut s).map(probe).unwrap();
    let original_mesh = s.operation.mesh().unwrap();
    assert!(!s.command(CommandId::WarpGridFour).enabled, "incompatible topology requires an explicit reset");
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::WarpGridFour }).is_err());
    assert_eq!(s.operation.mesh().unwrap(), original_mesh);

    invoke(&mut s, CommandId::TransformFree);
    s.frame(5, 5).unwrap();
    assert!(s.operation.mesh().is_some(), "leaving Warp keeps the mesh");
    assert!(s.command(CommandId::TransformFree).selected);
    let centre = preview_map(&mut s).outer.map(Point { x: 170., y: 180. }).unwrap();
    let before_box_map = preview_map(&mut s);
    drag_to(&mut s, centre, Point { x: centre.x + 10., y: centre.y });
    s.frame(6, 6).unwrap();
    let moved = preview_map(&mut s);
    assert!(moved.mesh.is_some(), "the mesh stays under the box");
    assert_eq!(moved.mesh, before_box_map.mesh, "Free moves outer geometry without editing the mesh");
    assert!(close(moved.map(probe).unwrap(), Point { x: before.x + 10., y: before.y }, 0.5), "the box moves the warped content: {:?} expected {:?}, {:?} -> {:?}, centre {:?}", moved.map(probe), Point { x: before.x + 10., y: before.y }, before_box_map.outer, moved.outer, centre);

    invoke(&mut s, CommandId::TransformWarp);
    let hull = layer_core::Rect::around(s.operation.quad());
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    s.frame(7, 7).unwrap();
    let flipped = preview_map(&mut s);
    assert!(close(flipped.map(probe).unwrap(), Point { x: hull.min.x + hull.max.x - before.x - 10., y: before.y }, 0.5), "a flip mirrors the mesh about its hull");

    invoke(&mut s, CommandId::ResetTransform);
    s.frame(7, 7).unwrap();
    assert!(s.operation.mesh().is_none());
    assert!(s.command(CommandId::TransformFree).selected);
    invoke(&mut s, CommandId::TransformWarp);
    invoke(&mut s, CommandId::ApplyTransform);
    assert!(!s.operation.active(), "an unbent warp applies at once");
}

fn menu_labels(menu: &ContextMenu) -> Vec<Vec<&str>> {
    menu.sections.iter().map(|section| section.iter().map(|i| i.label.as_str()).collect()).collect()
}

fn find_item<'a>(sections: &'a [Vec<ContextMenuItem>], label: &str) -> Option<&'a ContextMenuItem> {
    sections.iter().flatten().find_map(|item| {
        if item.label == label {
            Some(item)
        } else {
            find_item(&item.sections, label)
        }
    })
}

#[test]
fn selection_bar_menus_list_their_commands_and_refuse_stale_edits() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::Move);
    let bar = s.state.canvas_bar.clone().unwrap();
    let controls = s.test_controls();
    let wrapped = |command| controls.wrap_action(ControlSurface::CanvasBar, UiAction::Invoke { command });
    let copy = s.canvas_bar_choice_menu(bar.context, "copy").unwrap();
    assert_eq!(
        menu_labels(&copy),
        [vec!["Copy Selection to New Layer", "Cut Selection to New Layer"], vec!["Copy", "Copy Merged", "Cut"]]
    );
    assert_eq!(copy.sections[0][0].action, wrapped(CommandId::CopySelectionToLayer));
    assert_eq!(copy.sections[0][0].hint, "Ctrl+J", "menus show the command's keys");
    let mask = s.canvas_bar_choice_menu(bar.context, "mask").unwrap();
    assert_eq!(
        menu_labels(&mask),
        [vec!["Mask: reveal selection", "Mask: hide selection"], vec!["Quick Mask"], vec!["Save as Selection Layer"]]
    );
    assert!(mask.sections.concat().iter().all(|i| i.selected.is_none()), "the selection bar never shows during Quick Mask, so Mask has no check column");
    let refine = s.canvas_bar_choice_menu(bar.context, "refine").unwrap();
    assert_eq!(
        menu_labels(&refine),
        [vec!["Grow…", "Shrink…", "Feather…", "Border…", "Smooth…"], vec!["Transform Outline"]]
    );
    assert_eq!(refine.sections[0][2].action, wrapped(CommandId::FeatherSelection));
    assert_eq!(refine.sections[1][0].action, wrapped(CommandId::TransformSelectionOutline));
    assert!(refine.sections.concat().iter().all(|i| i.enabled));
    let primary = bar.items.iter().find(|i| i.menu == Some(CanvasBarMenu::Refine)).unwrap();
    assert!(
        matches!(&primary.option, ToolOption::Action { state, .. } if state.id == CommandId::FeatherSelection),
        "a host that cannot open the menu runs Feather"
    );
    let adjust = s.canvas_bar_choice_menu(bar.context, "adjust").unwrap();
    assert_eq!(
        adjust.sections[0].iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
        s.application_menu(ApplicationMenu::Filter).sections[0].iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
        "Adjust lists the Filter menu's categories"
    );
    let curves = find_item(&adjust.sections, "Curves").expect("Curves in its category");
    assert!(matches!(
        curves.action.as_ref(),
        Some(UiAction::Control { input: ControlInput::Activate { .. } })
    ), "adjustments attach to the editing layer");
    for item in &bar.items {
        if let (Some(menu), ToolOption::Choice { id, items, segmented, .. }) = (item.menu, &item.option) {
            assert_eq!((*id, items.is_empty(), *segmented), (menu.id(), true, false), "a menu without a primary command");
        }
    }

    assert!(s.canvas_bar_menu(bar.context, 0).is_none(), "Selection bar uses its drawer, not a popup More menu");
    assert!(bar.entries.iter().any(|e| e.id == "copy" && e.item.as_ref().is_some_and(|i| i.label.as_ref() == "Copy and Cut")));
    assert!(bar.entries.iter().any(|e| e.id == "clear_outside" && e.item.is_some()));
    let clear_outside = controls.wrap_action(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::ClearOutside }).unwrap();

    assert!(controls.wrap_action(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::ClearLayer }).is_none(), "only the bar's own actions");
    let stale = CanvasBarContext { generation: bar.context.generation + 1, ..bar.context };
    assert!(s.canvas_bar_choice_menu(stale, "copy").is_none());
    let before = s.engine.document().clone();
    s.dispatch(clear_outside).unwrap();
    s.frame(3, 3).unwrap();
    let operations = &s.engine.backend().pending_operations;
    assert!(matches!(operations[..], [(_, layer_core::RasterOperation { kind: layer_core::RasterOperationKind::Erase { .. }, .. })]));
    assert!(operations[0].1.coverage.selection.as_ref().unwrap().inverted, "Clear Outside erases the inverse");
    invoke(&mut s, CommandId::Undo);
    s.frame(10, 10).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before);
    invoke(&mut s, CommandId::Deselect);
    assert!(s.state.canvas_bar.is_none());
    assert!(s.test_controls().wrap_action(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::ClearSelected }).is_none(), "a bar that has gone");
}

#[test]
fn adjust_on_the_selection_bar_masks_the_new_effect_to_the_selection() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::Move);
    let bar = s.state.canvas_bar.clone().unwrap();
    let before = s.engine.document().clone();
    let adjust = s.canvas_bar_choice_menu(bar.context, "adjust").unwrap();
    let curves = find_item(&adjust.sections, "Curves").unwrap().action.clone().unwrap();
    s.dispatch(curves).unwrap();
    s.frame(2, 2).unwrap();
    let doc = s.engine.document();
    let effect = doc.scene().occurrence(doc.working.occurrence.unwrap()).unwrap();
    assert_eq!(effect.kind(), LayerKind::Effect);
    assert_eq!(doc.scene().effect_owner(doc.working.occurrence.unwrap()), before.working.occurrence, "the filter attaches to the editing layer");
    let mask = effect.mask.as_ref().expect("the selection becomes the effect's mask");
    let (source, default_coverage, selection) = (mask.source, doc.artwork.coverage.get(mask.source).unwrap().default_coverage, doc.working.selection.clone());
    assert_eq!(crate::session::test_support::stored_selection(&mut s, source), before.working.selection);
    assert_eq!(default_coverage, 0.);
    assert!(selection.is_none(), "the mask consumes the selection");
    assert!(s.command(CommandId::Reselect).enabled);
    invoke(&mut s, CommandId::Undo);
    s.frame(10, 10).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before);
    assert_eq!(s.engine.document().working.selection, before.working.selection, "and restores the selection");
}

fn bar_edit(s: &mut UiSession<Recorder>, command: CommandId) {
    let wrapped = s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command }).expect("canvas bar action");
    s.dispatch(wrapped).unwrap();
    s.frame(9, 9).unwrap();
}

fn bar_items(items: &[CanvasBarItem]) -> Vec<(CommandId, &str, bool)> {
    items
        .iter()
        .map(|item| match &item.option {
            ToolOption::Action { state, checkable, .. } => (state.id, item.label.as_ref(), *checkable),
            ToolOption::Choice { .. } => (CommandId::SearchCommands, item.label.as_ref(), false),
            ToolOption::Checklist { .. } | ToolOption::Button { .. } | ToolOption::Gradient(_) | ToolOption::Property { .. } | ToolOption::Levels { .. } | ToolOption::Numeric(_) | ToolOption::Range { .. } => unreachable!("bars hold no values"),
        })
        .collect()
}

fn mode_session() -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    rectangle_selection(&mut s, [100., 100., 300., 250.]);
    s
}

#[test]
fn quick_mask_bar_offers_its_actions_and_exit_under_painting_tools() {
    let mut s = mode_session();
    invoke(&mut s, CommandId::QuickMask);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint, "Quick Mask paints");
    let bar = s.state.canvas_bar.clone().expect("the Quick Mask bar");
    assert_eq!(bar.context.kind, CanvasBarKind::QuickMask);
    assert_eq!(bar.label.as_deref(), Some("Quick Mask"));
    assert_eq!((bar.placement, bar.anchor), (CanvasBarPlacement::BottomEdge, None));
    assert_eq!(
        bar_items(&bar.items),
        [
            (CommandId::RefineEdge, "", false),
            (CommandId::InvertSelection, "", false),
            (CommandId::FillSelectionMask, "", false),
            (CommandId::ClearSelectionMask, "", false),
            (CommandId::FeatherSelection, "Refine", false),
            (CommandId::SaveSelectionLayer, "", false),
        ]
    );
    assert_eq!(bar.items[4].menu, Some(CanvasBarMenu::Refine));
    assert_eq!(bar_items(&bar.completion), [(CommandId::ReturnToArtwork, "Exit", false)]);
    assert!(bar.completion[0].accent, "the exit finishes the mode");
    assert!(!bar.completion[0].separated, "a worded exit follows no divider");
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    assert!(find_item(&more.sections, "Swap Mask Colors").is_none());
    assert!(find_item(&more.sections, "Return to Artwork").is_none(), "More leaves out the bar's own exit");

    invoke(&mut s, CommandId::Eraser);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::QuickMask), "any painting tool");
    let covered = s.current_selection().unwrap();
    let context = s.state.canvas_bar.as_ref().unwrap().context;
    bar_edit(&mut s, CommandId::InvertSelection);
    assert!(s.selection_masks.quick(), "Invert stays in Quick Mask");
    assert_eq!(s.current_selection().unwrap().inverted, !covered.inverted);
    assert_eq!(s.state.canvas_bar.as_ref().unwrap().context, context, "an edit keeps the bar");
    bar_edit(&mut s, CommandId::ReturnToArtwork);
    assert!(s.selection_masks.target().is_none());
    assert_ne!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::QuickMask));
}

#[test]
fn mode_bars_hide_when_the_bar_is_turned_off() {
    let mut s = mode_session();
    invoke(&mut s, CommandId::ShowCanvasActionBar);
    invoke(&mut s, CommandId::QuickMask);
    assert!(s.state.canvas_bar.is_none(), "unlike a transform's Apply and Cancel, a mode's exit hides with the bar");
    invoke(&mut s, CommandId::ShowCanvasActionBar);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::QuickMask));
    invoke(&mut s, CommandId::SaveSelectionLayer);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::SelectionLayer));
    invoke(&mut s, CommandId::ShowCanvasActionBar);
    assert!(s.state.canvas_bar.is_none());
    invoke(&mut s, CommandId::ShowCanvasActionBar);
    invoke(&mut s, CommandId::ReturnToArtwork);
    invoke(&mut s, CommandId::MaskSelection);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::LayerMask));
    invoke(&mut s, CommandId::ShowCanvasActionBar);
    s.frame(2, 2).unwrap();
    assert!(s.state.canvas_bar.is_none());
}

#[test]
fn selection_layer_bar_inverts_loads_and_returns_to_artwork() {
    let mut s = mode_session();
    let artwork = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::SaveSelectionLayer);
    let id = s.engine.document().working.occurrence.unwrap();
    let name = s.engine.document().scene().occurrence(id).unwrap().name.to_string();
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Paint);
    let bar = s.state.canvas_bar.clone().expect("the Selection Layer bar");
    assert_eq!(bar.context.kind, CanvasBarKind::SelectionLayer);
    assert_eq!(bar.label, Some(format!("Editing {name}")));
    assert_eq!(bar.placement, CanvasBarPlacement::BottomEdge);
    let caption = s.state.canvas_bar.as_ref().unwrap().label.as_ref().unwrap().as_ptr();
    invoke(&mut s, CommandId::ZoomIn);
    s.frame(4, 4).unwrap();
    let moved = s.state.canvas_bar.as_ref().unwrap();
    assert_eq!(moved.context, bar.context);
    assert_eq!(moved.label.as_ref().unwrap().as_ptr(), caption);
    s.layer_action(LayerAction::Rename { id: occurrence_token(id), name: "Literal { $name }".into() }).unwrap();
    s.frame(5, 5).unwrap();
    let renamed = s.state.canvas_bar.as_ref().unwrap();
    assert_eq!(renamed.label.as_deref(), Some("Editing Literal { $name }"));
    assert_eq!(renamed.context, bar.context);
    assert_eq!(
        bar_items(&bar.items),
        [(CommandId::RefineEdge, "", false), (CommandId::LoadSelectionLayer, "Load", false), (CommandId::InvertSelectionLayer, "", false)]
    );
    assert_eq!(bar_items(&bar.completion), [(CommandId::ReturnToArtwork, "Return to Artwork", false)]);
    let menu = s.layer_menu(occurrence_token(id), false).unwrap();
    assert_eq!(
        find_item(&menu.sections, "Invert").and_then(|i| i.action.as_ref().map(UiAction::unscoped)),
        Some(&UiAction::Invoke { command: CommandId::InvertSelectionLayer }),
        "the edited layer's menu routes to the commands"
    );
    assert_eq!(
        find_item(&menu.sections, "Load Selection").and_then(|i| i.sections.first()).map(|l| l[0].action.as_ref().map(UiAction::unscoped)),
        Some(Some(&UiAction::Invoke { command: CommandId::LoadSelectionLayer }))
    );
    let stored = s.engine.document().saved_selection(id).unwrap();

    bar_edit(&mut s, CommandId::InvertSelectionLayer);
    assert_eq!(s.selection_masks.target(), Some(layer_core::SelectionTarget::Saved(id)), "Invert stays in the mode");
    assert_eq!(s.engine.document().saved_selection(id).unwrap().inverted, !stored.inverted);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().saved_selection(id).unwrap(), stored, "one undo step");
    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(id), mask: false } }).unwrap();

    invoke(&mut s, CommandId::Deselect);
    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(id), mask: false } }).unwrap();
    s.frame(8, 8).unwrap();
    bar_edit(&mut s, CommandId::LoadSelectionLayer);
    assert!(s.selection_masks.target().is_none(), "Load returns to the artwork");
    assert_eq!(s.engine.document().working.occurrence.unwrap(), artwork);
    assert_eq!(s.engine.document().working.selection.as_ref(), Some(&stored));
    invoke(&mut s, CommandId::Undo);
    assert!(s.engine.document().working.selection.is_none(), "one undo step");

    s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(id), mask: false } }).unwrap();
    s.frame(8, 8).unwrap();
    bar_edit(&mut s, CommandId::ReturnToArtwork);
    assert!(s.selection_masks.target().is_none());
    assert!(s.state.canvas_bar.is_none());
    assert!(!s.command(CommandId::LoadSelectionLayer).enabled);
    assert_eq!(s.command_disabled_reason(CommandId::InvertSelectionLayer).as_deref(), Some("Edit a Selection Layer first"));
}

#[test]
fn layer_mask_bar_inverts_disables_applies_and_edits_content() {
    let mut s = mode_session();
    let id = s.engine.document().working.occurrence.unwrap();
    invoke(&mut s, CommandId::MaskSelection);
    let mask = |s: &UiSession<Recorder>| s.engine.document().scene().occurrence(id).unwrap().mask.clone();
    assert!(matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))));
    let name = s.engine.document().scene().occurrence(id).unwrap().name.to_string();
    let bar = s.state.canvas_bar.clone().expect("the mask bar");
    assert_eq!(bar.context.kind, CanvasBarKind::LayerMask);
    assert_eq!(bar.label, Some(format!("Editing {name} mask")));
    assert_eq!(bar.placement, CanvasBarPlacement::BottomEdge);
    assert_eq!(
        bar_items(&bar.items),
        [
            (CommandId::InvertLayerMask, "", false),
            (CommandId::LayerMaskEnabled, "", true),
            (CommandId::ApplyLayerMask, "Apply Mask", false),
        ]
    );
    assert_eq!(bar_items(&bar.completion), [(CommandId::EditLayerContent, "Edit Content", false)]);
    assert!(s.command(CommandId::LayerMaskEnabled).checkable && s.command(CommandId::LayerMaskEnabled).selected);
    let menu = s.layer_menu(occurrence_token(id), true).unwrap();
    for (label, command) in [
        ("Edit layer content", CommandId::EditLayerContent),
        ("Enable mask", CommandId::LayerMaskEnabled),
        ("Invert mask", CommandId::InvertLayerMask),
        ("Apply mask to layer", CommandId::ApplyLayerMask),
    ] {
        let item = find_item(&menu.sections, label).unwrap();
        assert_eq!(item.action.as_ref().map(UiAction::unscoped), Some(&UiAction::Invoke { command }), "{label}");
    }
    assert_eq!(find_item(&menu.sections, "Enable mask").unwrap().selected, Some(true));

    let before = mask(&s).unwrap();
    bar_edit(&mut s, CommandId::InvertLayerMask);
    assert_eq!(mask(&s).unwrap().inverted, !before.inverted);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(mask(&s), Some(before.clone()), "Invert is one undo step");

    bar_edit(&mut s, CommandId::LayerMaskEnabled);
    assert!(!mask(&s).unwrap().enabled);
    let disabled = s.state.canvas_bar.clone().unwrap();
    assert_eq!(disabled.context, bar.context);
    assert!(matches!(&disabled.items[1].option, ToolOption::Action { state, checkable: true, .. } if !state.selected), "the eye shows the mask is off");
    assert_eq!(s.command_disabled_reason(CommandId::ApplyLayerMask).as_deref(), Some("Enable the mask before applying it"));
    invoke(&mut s, CommandId::Undo);
    assert!(mask(&s).unwrap().enabled, "Disable is one undo step");

    let layers = s.engine.document().clone();
    bar_edit(&mut s, CommandId::ApplyLayerMask);
    assert!(mask(&s).is_none());
    assert!(s
        .engine
        .backend()
        .pending_operations
        .iter()
        .any(|(layer, o)| Some(*layer) == s.engine.document().scene().source_target(id) && matches!(o.kind, layer_core::RasterOperationKind::ApplyMask)));
    invoke(&mut s, CommandId::Undo);
    assert_live_artwork_eq(s.engine.document(), &layers);

    s.layer_action(LayerAction::Select { id: occurrence_token(id), mask: true }).unwrap();
    s.frame(8, 8).unwrap();
    let steps = s.engine.can_undo();
    bar_edit(&mut s, CommandId::EditLayerContent);
    assert!(!matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))));
    assert!(s.state.canvas_bar.is_none());
    assert_eq!(s.command_disabled_reason(CommandId::EditLayerContent).as_deref(), Some("Already editing the layer content"));
    let content = s.layer_menu(occurrence_token(id), false).unwrap();
    let edit = find_item(&content.sections, "Edit mask").unwrap();
    assert_eq!(edit.action.as_ref().map(UiAction::unscoped), Some(&UiAction::Invoke { command: CommandId::EditLayerMask }));
    invoke(&mut s, CommandId::EditLayerMask);
    assert!(matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))));
    assert_eq!(s.engine.can_undo(), steps, "switching the target is navigation, not history");
    assert_eq!(s.command_disabled_reason(CommandId::EditLayerMask).as_deref(), Some("Already editing the layer mask"));
}

#[test]
fn escape_leaves_selection_layers_and_masks_after_cancelling_a_gesture() {
    let mut s = mode_session();
    invoke(&mut s, CommandId::SaveSelectionLayer);
    assert!(s.selection_masks.target().is_some());
    invoke(&mut s, CommandId::Gradient);
    s.pen(event(&s, 1, PenPhase::Down, 1.));
    s.pen(event(&s, 2, PenPhase::Move, 1.));
    assert!(key(&mut s, "Escape", true, false, false).handled);
    key(&mut s, "Escape", false, false, false);
    assert!(s.layer_interaction.path.is_empty(), "Escape cancels the gradient");
    assert!(s.selection_masks.target().is_some(), "and only the gradient");
    s.pen(event(&s, 3, PenPhase::Up, 1.));
    s.frame(3, 3).unwrap();
    assert!(key(&mut s, "Escape", true, false, false).handled);
    key(&mut s, "Escape", false, false, false);
    assert!(s.selection_masks.target().is_none(), "a second Escape leaves Selection Layer editing");

    invoke(&mut s, CommandId::MaskSelection);
    invoke(&mut s, CommandId::ScaleRotate);
    assert!(s.operation.active());
    key(&mut s, "Escape", true, false, false);
    key(&mut s, "Escape", false, false, false);
    assert!(!s.operation.active(), "Escape cancels the mask transform");
    assert!(matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))), "without leaving the mask");
    s.state.customization.header_editing = true;
    key(&mut s, "Escape", true, false, false);
    key(&mut s, "Escape", false, false, false);
    assert!(matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))), "Escape keeps closing other things first");
    s.state.customization.header_editing = false;
    assert!(key(&mut s, "Escape", true, false, true).change.regions & regions::DOCUMENT == 0);
    key(&mut s, "Escape", false, false, true);
    assert!(matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))), "a focused text field keeps Escape");
    assert!(key(&mut s, "Escape", true, false, false).handled);
    key(&mut s, "Escape", false, false, false);
    assert!(!matches!(s.engine.document().working.target, Some(layer_core::authored::SourceTarget::Coverage(_))), "Escape returns to the layer content");
}

#[test]
fn canvas_contacts_paint_nothing_and_draw_no_tool_cursor_while_the_title_bar_editor_is_open() {
    let mut s = session(Platform::Gtk);
    let contact = |s: &mut UiSession<Recorder>, kind: PointerKind| {
        let down = s.input(pointer_input(1, ContactPhase::Down, kind, PointerButton::Primary, [700., 500.], 1_000_000_000)).unwrap();
        let active = s.interaction.pointer.is_some() || s.touch.is_active();
        let _ = s.input(pointer_input(1, ContactPhase::Cancel, kind, PointerButton::Primary, [700., 500.], 1_001_000_000));
        down.handled && !down.paint && !active
    };
    let tool_cursor = |s: &mut UiSession<Recorder>| { s.cursor_input(Some(event(s, 1, PenPhase::Hover, 0.))); s.canvas_cursor().is_some() };
    for close in [HeaderAction::Edit { editing: false }, HeaderAction::Cancel] {
        assert!(!contact(&mut s, PointerKind::Pen), "the canvas takes the pen");
        assert!(tool_cursor(&mut s), "the canvas draws the tool cursor");
        s.dispatch(HeaderAction::Edit { editing: true }.action()).unwrap();
        for kind in [PointerKind::Pen, PointerKind::Touch, PointerKind::Mouse] {
            assert!(contact(&mut s, kind), "the title-bar editor consumes a {kind:?} press on the canvas");
        }
        assert!(!tool_cursor(&mut s), "and the canvas draws no tool cursor");
        assert!(s.state.customization.header_editing, "and stays open");
        s.dispatch(close.action()).unwrap();
    }
    assert!(!contact(&mut s, PointerKind::Pen), "the canvas takes the pen after Done and Cancel");
    assert!(tool_cursor(&mut s), "and draws the tool cursor again");
}

fn escape(s: &mut UiSession<Recorder>) -> InputReply {
    let reply = key(s, "Escape", true, false, false);
    key(s, "Escape", false, false, false);
    reply
}

#[test]
fn escape_does_one_thing_and_leaves_a_mode_before_closing_open_columns() {
    let mut s = mode_session();
    let group = s.state.workspace.layout.panel_group(Panel::Layers).unwrap();
    customize(&mut s, CustomizationAction::SetColumnCollapsed { group, collapsed: true });
    let column = s.state.workspace.layout.collapsed_column_for_group(group).unwrap();
    customize(&mut s, CustomizationAction::ToggleColumnDrawer { group, panel: Panel::Layers });
    let open = |s: &UiSession<Recorder>| s.state.workspace.layout.column_stack(column).open_column == Some(column);
    let kind = |s: &UiSession<Recorder>| s.state.canvas_bar.as_ref().map(|b| b.context.kind);
    assert!(open(&s));
    invoke(&mut s, CommandId::RectangleSelect);

    invoke(&mut s, CommandId::QuickMask);
    assert!(escape(&mut s).handled);
    assert_eq!(kind(&s), Some(CanvasBarKind::Selection), "Escape leaves Quick Mask");
    assert!(open(&s), "and keeps the Layers column open");

    invoke(&mut s, CommandId::SaveSelectionLayer);
    assert_eq!(kind(&s), Some(CanvasBarKind::SelectionLayer));
    escape(&mut s);
    assert!(s.selection_masks.target().is_none() && open(&s), "Escape leaves Selection Layer editing alone");

    invoke(&mut s, CommandId::MaskSelection);
    assert_eq!(kind(&s), Some(CanvasBarKind::LayerMask));
    let cancel = UiAction::Invoke { command: CommandId::CancelTransform };
    assert!(s.defers(&cancel), "the new mask is still being written");
    escape(&mut s);
    assert!(open(&s) && kind(&s) == Some(CanvasBarKind::LayerMask), "the waiting Cancel binding takes Escape, not the column");
    s.frame(5, 5).unwrap();
    assert!(!s.defers(&cancel));
    escape(&mut s);
    assert_ne!(kind(&s), Some(CanvasBarKind::LayerMask), "Escape returns to the layer content");
    assert!(open(&s), "with the column still open");

    rectangle_selection(&mut s, [100., 100., 300., 250.]);
    invoke(&mut s, CommandId::RectangleSelect);
    invoke(&mut s, CommandId::QuickMask);
    s.interaction.facts.popup_open = true;
    let reply = escape(&mut s);
    assert!(reply.handled && reply.dismiss_popups);
    assert_eq!(kind(&s), Some(CanvasBarKind::QuickMask), "an open popup takes Escape alone");
    s.interaction.facts.popup_open = false;
    open_column_drawer(&mut s);
    escape(&mut s);
    assert!(!s.state.customization.has_drawer(), "a drawer closes first");
    assert_eq!(kind(&s), Some(CanvasBarKind::QuickMask), "without leaving Quick Mask");
    assert!(open(&s));
    escape(&mut s);
    assert_eq!(kind(&s), Some(CanvasBarKind::Selection));
    assert!(open(&s));

    assert!(escape(&mut s).handled);
    assert!(!open(&s), "with nothing left to dismiss, Escape closes the column");
    assert_eq!(kind(&s), Some(CanvasBarKind::Selection), "and keeps the selection");
}

fn guide_pen(s: &mut UiSession<Recorder>, sequence: u64, phase: PenPhase, [x, y]: [f32; 2]) {
    let m = s.state.camera.document_to_surface();
    let mut e = event(s, sequence, phase, 1.);
    e.surface_position = Point { x: m[0] * x + m[2] * y + m[4], y: m[1] * x + m[3] * y + m[5] };
    s.pen(e);
    s.frame(sequence, sequence).unwrap();
}

#[test]
fn guide_bar_sits_at_the_tool_settings_place_under_ruler_and_move() {
    let mut s = mode_session();
    invoke(&mut s, CommandId::Ruler);
    guide_pen(&mut s, 1, PenPhase::Down, [200., 400.]);
    guide_pen(&mut s, 2, PenPhase::Move, [300., 450.]);
    guide_pen(&mut s, 3, PenPhase::Up, [400., 500.]);
    let bar = s.state.canvas_bar.clone().expect("the guide bar");
    assert_eq!(bar.context.kind, CanvasBarKind::Guide);
    assert_eq!(bar.label, None);
    assert_eq!((bar.placement, bar.anchor), (CanvasBarPlacement::ToolSettings, None));
    assert_eq!(
        bar_items(&bar.items),
        [
            (CommandId::SnapRulers, "", true),
            (CommandId::SearchCommands, "Parallel", false),
            (CommandId::StraightenToGuide, "Straighten", false),
            (CommandId::DeleteRuler, "", false),
        ]
    );
    assert!(bar.completion.is_empty());
    let more = s.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
    assert!(
        more.sections.concat().iter().any(|i| matches!(
            i.action.as_ref(),
            Some(UiAction::Control { input }) if s.preview_control_action(input) == Some(&UiAction::Invoke { command: CommandId::ShowRulers })
        )),
        "Guides is in More"
    );
    let layout = measured_bar_layout(&mut s, CanvasBarMeasure { completion: Vec::new(), ..measure(&bar, 80.) }).unwrap();
    let resolved = s.layout(s.logical_viewport.unwrap());
    assert_eq!(layout.bounds, place_settings_bar_box([layout.bounds.width, layout.bounds.height], &resolved));
    let actions = |s: &UiSession<Recorder>| s.state.tool_actions.iter().map(|a| a.command).collect::<Vec<_>>();
    assert_eq!(actions(&s), [CommandId::SnapRulers, CommandId::ShowRulers, CommandId::PauseRuler, CommandId::DeleteRuler]);

    invoke(&mut s, CommandId::Brush);
    assert!(s.state.canvas_bar.is_none(), "painting tools leave the guide alone");
    assert_eq!(actions(&s), [CommandId::SnapRulers, CommandId::EditLastStroke, CommandId::ResetBrush, CommandId::EditBrush]);
    invoke(&mut s, CommandId::Move);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Guide), "above the selection bar");
    assert_eq!(actions(&s), [CommandId::MoveLeaveCopy, CommandId::TransformSnapping, CommandId::ObjectAllLayers, CommandId::SnapRulers, CommandId::ShowRulers, CommandId::PauseRuler, CommandId::DeleteRuler]);
    let overlay = |s: &UiSession<Recorder>| {
        let mut segments = Vec::new();
        s.append_ruler_overlay(&mut segments);
        segments.iter().filter(|segment| segment.marker == 2. && segment.to[0] - segment.from[0] > 6.).count()
    };
    assert!(overlay(&s) > 0, "Move highlights the selected guide");

    let selected = s.rulers.selected;
    assert!(key(&mut s, "Escape", true, false, false).handled);
    key(&mut s, "Escape", false, false, false);
    assert!(s.rulers.selected.is_none() && s.state.canvas_bar.as_ref().map(|b| b.context.kind) == Some(CanvasBarKind::Selection), "Escape deselects the guide");
    s.rulers.selected = selected;
    s.refresh_tools();

    guide_pen(&mut s, 4, PenPhase::Down, [700., 150.]);
    guide_pen(&mut s, 5, PenPhase::Up, [700., 150.]);
    assert!(s.rulers.selected.is_none(), "a Move click that misses the guide deselects it");
    assert_eq!(overlay(&s), 0);
    assert_eq!(actions(&s), [CommandId::MoveLeaveCopy, CommandId::TransformSnapping, CommandId::ObjectAllLayers]);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Selection));

    invoke(&mut s, CommandId::Ruler);
    guide_pen(&mut s, 6, PenPhase::Down, [400., 500.]);
    guide_pen(&mut s, 7, PenPhase::Up, [400., 500.]);
    let reselected = s.state.canvas_bar.clone().unwrap();
    assert_eq!(reselected.context.kind, CanvasBarKind::Guide);
    let stale_delete = s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::DeleteRuler }).unwrap();
    let rulers = s.engine.document().rulers().collect::<Vec<_>>();
    bar_edit(&mut s, CommandId::DeleteRuler);
    assert!(s.engine.document().rulers().next().is_none());
    assert_ne!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Guide));
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.engine.document().rulers().collect::<Vec<_>>(), rulers, "Delete is one undo step");
    s.dispatch(stale_delete).unwrap();
    assert_eq!(s.engine.document().rulers().collect::<Vec<_>>(), rulers, "a deleted guide's bar is stale");
}

#[test]
fn new_mode_commands_follow_the_command_checklist() {
    let s = session(Platform::Gtk);
    let rows = crate::shortcuts::definitions(Platform::Gtk);
    for (command, section) in [
        (CommandId::LoadSelectionLayer, "Select"),
        (CommandId::InvertSelectionLayer, "Select"),
        (CommandId::InvertLayerMask, "Layer"),
        (CommandId::LayerMaskEnabled, "Layer"),
        (CommandId::ApplyLayerMask, "Layer"),
        (CommandId::EditLayerMask, "Layer"),
        (CommandId::EditLayerContent, "Layer"),
        (CommandId::LassoFill, "Tools"),
    ] {
        let row = rows.iter().find(|(d, _)| d.id == command.shortcut_id()).unwrap();
        assert_eq!(row.1.id(), section, "{command:?}");
        assert!(s.state.settings.keys(&command.shortcut_id()).is_empty(), "{command:?} has no direct default keys");
        assert!(!crate::customization::canonical_tool_choice(ToolbarControl::Command { command }).description.is_empty());
        let entry = s.command_catalog().into_iter().find(|d| d.id == command_catalog::identity(&UiAction::Invoke { command })).unwrap();
        assert!(!entry.description.is_empty(), "{command:?}");
        assert!(entry.disabled_reason.as_deref().is_none_or(|r| r != "Unavailable in the current tool or edit target"), "{command:?}");
    }
}

#[test]
fn lasso_fill_is_a_tool_command() {
    let mut s = session(Platform::Gtk);
    assert!(CommandId::TOOLS.contains(&CommandId::LassoFill));
    invoke(&mut s, CommandId::LassoFill);
    assert_eq!(s.layer_interaction.tool, LayerCanvasTool::LassoFill);
    assert!(s.command(CommandId::LassoFill).selected);
    let action = UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::LassoFill } };
    assert_eq!(crate::shortcuts::tool_command(&action), Some(CommandId::LassoFill));
    invoke(&mut s, CommandId::QuickMask);
    assert_eq!(s.command_disabled_reason(CommandId::LassoFill), None);
    invoke(&mut s, CommandId::LassoFill);
    assert!(s.selection_masks.target().is_none());
}

#[test]
fn localized_crop_bar_preserves_actions_and_fallback_captions() {
    for (language, apply, cancel) in [(UiLanguage::English, "Apply", "Cancel"), (UiLanguage::Japanese, "適用", "キャンセル")] {
        let mut s = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk,
            Localizer::shared(language)).unwrap();
        invoke(&mut s, CommandId::Crop);
        let bar = s.state.canvas_bar.as_ref().unwrap();
        assert_eq!(bar.context.kind, CanvasBarKind::Crop);
        let completion = bar_items(&bar.completion);
        assert!(completion.contains(&(CommandId::ApplyTransform, "", false)));
        assert!(completion.contains(&(CommandId::CancelTransform, "", false)));
        let names: Vec<_> = bar.completion.iter().map(|item| match &item.option {
            ToolOption::Action { state, .. } => state.label.to_string(),
            _ => String::new(),
        }).collect();
        assert!(names.iter().any(|n| n.contains(apply)) && names.iter().any(|n| n.contains(cancel)), "{names:?}");
        bar_edit(&mut s, CommandId::CancelTransform);
        assert!(!s.operation.active());
    }
}

#[test]
fn transform_controls_reach_the_far_edge_of_the_widest_canvas() {
    let doc = Document::new(layer_core::authored::PortableId::random(), layer_core::MAX_EXTENT, 512, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let mut s = UiSession::new(Recorder::default(), doc, [1600, 1000], Platform::Gtk).unwrap();
    let right = layer_core::MAX_EXTENT as f32;
    let selection = rectangle([right - 300., 100., right - 100., 300.]);
    s.fill_selection(selection.clone()).unwrap();
    s.layer_edit(canvas_bar_selection_edit(s.engine.document(), Some(selection))).unwrap();
    s.frame(1, 1).unwrap();
    invoke(&mut s, CommandId::ScaleRotate);
    let x = s.state.tool_settings.iter().find(|control| control.id == "transform_x").unwrap().value;
    assert!(x > right - 300.);
    s.set_transform_control("transform_x", x + 25.).unwrap();
}

#[test]
fn transform_again_replays_only_the_last_accepted_layer_delta_once_and_atomically() {
    let mut doc = Document::new(layer_core::authored::PortableId::random(), 400, 300, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let id = doc.working.occurrence.unwrap();
    let layer_core::authored::SourceTarget::Paint(paint) = doc.working.target.unwrap() else { panic!("paint") };
    let source = doc.artwork.paint.get_mut(paint).unwrap();
    source.domain = [200, 160];
    source.base = Some(layer_core::PaintBase::new(layer_core::Image::new(layer_core::color::source::rgba8_source([200, 160], |_, _| [180, 100, 40, 255]))));
    doc.artwork.occurrences.get_mut(id).unwrap().offset = [90, 70];
    let mut s = UiSession::new(Recorder { tiled_sources: true, ..Default::default() }, doc, [1600, 1000], Platform::Gtk).unwrap();
    s.frame(1, 1).unwrap();
    assert!(!s.command(CommandId::TransformAgain).enabled);
    let measured = |s: &mut UiSession<Recorder>| if s.content_bounds.busy() {
        s.engine.backend_mut().bounds_reply = Some(Ok(layer_core::Rect::from_extent([200, 160])));
        s.frame(2, 2).unwrap();
        s.frame(3, 3).unwrap();
    };
    invoke(&mut s, CommandId::ScaleRotate);
    measured(&mut s);
    let x = s.state.tool_settings.iter().find(|control| control.id == "transform_x").unwrap().value;
    s.set_transform_control("transform_x", x + 25.).unwrap();
    assert!(s.dispatch(UiAction::Invoke { command: CommandId::TransformAgain }).is_err());
    let base_origin = |doc: &Document| {
        let base = doc.scene().paint_base(doc.scene().source_target(id).unwrap()).unwrap().offset;
        layer_core::offsets::checked_add(doc.scene().layer_origin(Some(id)), base.map(i64::from)).unwrap()
    };
    invoke(&mut s, CommandId::ApplyTransform);
    assert_eq!(base_origin(s.engine.document()), [115, 70]);
    assert!(s.engine.document().extents_cover_canvas());
    let before = s.engine.document().clone();
    assert!(s.command(CommandId::TransformAgain).enabled);
    invoke(&mut s, CommandId::TransformAgain);
    let after = s.engine.document().clone();
    assert_eq!(base_origin(&after), [140, 70]);
    assert!(after.extents_cover_canvas());
    invoke(&mut s, CommandId::Undo);
    s.frame(10, 10).unwrap();
    assert_live_artwork_eq(s.engine.document(), &before);
    invoke(&mut s, CommandId::Redo);
    assert_live_artwork_eq(s.engine.document(), &after);
    let remembered = s.operation.last_transform;
    invoke(&mut s, CommandId::ScaleRotate);
    measured(&mut s);
    assert!(!s.command(CommandId::TransformAgain).enabled);
    let x = s.state.tool_settings.iter().find(|control| control.id == "transform_x").unwrap().value;
    s.set_transform_control("transform_x", x + 25.).unwrap();
    invoke(&mut s, CommandId::CancelTransform);
    assert_eq!(s.operation.last_transform, remembered);
    invoke(&mut s, CommandId::ScaleRotate);
    measured(&mut s);
    invoke(&mut s, CommandId::TransformRotateRight);
    invoke(&mut s, CommandId::ApplyTransform);
    assert_ne!(s.operation.last_transform, remembered, "a resampled quarter turn becomes the transform to repeat");
    assert!(matches!(s.engine.backend().snapshot_requests.last(), Some(layer_render::SnapshotRequest::TransformPixels(_))));
}

#[test]
fn warp_cross_split_from_pen_inserts_two_exact_full_grid_lines() {
    let mut s = filled_selection_session();
    let original = s.engine.document().clone();
    let had_undo = s.engine.can_undo();
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::TransformWarp);
    let before = s.operation.mesh().unwrap();
    let point = before.frame.map(Point { x: 0.42, y: 0.61 });
    let on_canvas = preview_map(&mut s).map(point).unwrap();
    invoke(&mut s, CommandId::WarpSplitCross);
    assert!(s.command(CommandId::WarpSplitCross).selected);
    drag_to(&mut s, on_canvas, on_canvas);
    let split = s.operation.mesh().unwrap();
    assert_eq!(split.cells(), [4, 4]);
    for axis in 0..2 {
        let unit = [0.42, 0.61][axis];
        assert!(split.breakpoints[axis].iter().any(|value| (*value - unit).abs() < 0.00001));
    }
    for y in 0..=16 {
        for x in 0..=16 {
            let source = before.frame.map(Point { x: x as f32 / 16., y: y as f32 / 16. });
            let old = before.map(source).unwrap();
            let new = split.map(source).unwrap();
            assert!(close(old, new, 0.0003), "{source:?}: {old:?} != {new:?}");
        }
    }
    assert!(!s.command(CommandId::WarpSplitCross).selected, "the insertion finishes on release");
    invoke(&mut s, CommandId::CancelTransform);
    assert_eq!(s.engine.can_undo(), had_undo, "topology preview cancellation adds no history");
    assert_eq!(s.engine.document(), &original);
}

#[test]
fn entering_untouched_warp_on_affine_artwork_preserves_redo_and_write_admission() {
    for photo in [false, true] {
        let mut s = if photo {
            let mut imported = transformed_photo("untouched warp");
            invoke(&mut imported, CommandId::ApplyTransform);
            imported
        } else {
            let mut paint = filled_selection_session();
            paint.engine.apply_edit(canvas_bar_selection_edit(paint.engine.document(), None)).unwrap();
            paint
        };
        let id = s.engine.document().working.occurrence.unwrap();
        let mut changed = s.engine.document().scene().occurrence(id).unwrap().clone();
        changed.opacity = 0.6;
        s.engine.apply_edit(layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&s.engine.document().artwork.occurrences, id, Some(changed)).unwrap())).unwrap();
        assert!(s.engine.undo().unwrap());
        let before = s.engine.document().clone();
        assert!(before.validate_content_write(before.scene().source_target(id).unwrap()).is_ok());
        assert!(s.engine.can_redo());
        invoke(&mut s, CommandId::ScaleRotate);
        invoke(&mut s, CommandId::TransformWarp);
        assert!(s.operation.mesh().is_some(), "Warp exposes controls for an untouched affine map");
        invoke(&mut s, CommandId::TransformFree);
        invoke(&mut s, CommandId::ApplyTransform);
        assert_eq!(s.engine.document(), &before);
        assert!(s.engine.can_redo());
        assert!(s.engine.document().validate_content_write(s.engine.document().scene().source_target(id).unwrap()).is_ok());
    }
}

#[test]
fn warp_selected_nodes_follow_one_pen_drag_without_repeating_shared_controls() {
    let mut s = filled_selection_session();
    let document = s.engine.document().clone();
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::TransformWarp);
    let mesh = s.operation.mesh().unwrap();
    invoke(&mut s, CommandId::WarpSelectPoints);
    for node in [5, 6] {
        let point = mesh.node(node).unwrap();
        drag_to(&mut s, point, point);
    }
    invoke(&mut s, CommandId::WarpSelectPoints);
    let start = mesh.node(5).unwrap();
    let delta = Point { x: 13., y: -9. };
    drag_to(&mut s, start, Point { x: start.x + delta.x, y: start.y + delta.y });
    let expected = mesh.move_nodes(&std::collections::BTreeSet::from([5, 6]), delta).unwrap();
    assert_eq!(*s.operation.mesh().unwrap(), expected);
    for node in [5, 6] {
        let point = mesh.node(node).unwrap();
        assert!(close(s.operation.mesh().unwrap().node(node).unwrap(), Point { x: point.x + delta.x, y: point.y + delta.y }, 0.0001));
    }
    invoke(&mut s, CommandId::CancelTransform);
    assert_eq!(s.engine.document(), &document);
}


#[test]
fn transform_mode_and_grid_controls_do_not_wait_for_unrelated_backing() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let pose = s.engine.transform_preview().unwrap().targets[0].transform.placement.outer;
    let artwork = s.engine.document().artwork.clone();
    let checkpoint = s.engine.checkpoint();
    s.renderer_mut().settling = true;
    for command in [CommandId::TransformWarp, CommandId::WarpGridFive] {
        let wrapped = s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command }).unwrap();
        s.dispatch(wrapped).unwrap();
        assert!(s.command(command).selected);
        assert!(s.deferred_edits.is_empty());
        assert!(s.engine.raster_backing_pending());
        assert_eq!(s.engine.transform_preview().unwrap().targets[0].transform.placement.outer, pose);
        assert_eq!(s.engine.document().artwork, artwork);
        assert_eq!(s.engine.checkpoint(), checkpoint);
    }
    assert_eq!(s.warp_cells(), Some(layer_core::MeshMap::PRESETS[2]));
    s.dispatch(UiAction::Invoke { command: CommandId::ApplyTransform }).unwrap();
    assert!(!s.deferred_edits.is_empty(), "pixel publication still waits for backing");
}

#[test]
fn transform_controls_do_not_overtake_an_earlier_held_contact() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let checkpoint = s.engine.checkpoint();
    s.renderer_mut().settling = true;
    s.renderer_mut().painting_unready = true;
    let position = layer_core::Affine(s.state.camera.view().document_to_surface).map(Point { x: 200., y: 200. });
    for (sequence, phase) in [(1, PenPhase::Down), (2, PenPhase::Up)] {
        let mut input = event(&s, sequence, phase, 0.5); input.surface_position = position;
        s.pen(input);
    }
    assert!(s.holding_input());
    s.dispatch(UiAction::Invoke { command: CommandId::TransformWarp }).unwrap();
    assert_eq!(s.deferred_edits.len(), 3);
    s.frame(30_000_000, 30_000_000).unwrap();
    assert!(s.command(CommandId::TransformFree).selected);
    assert_eq!(s.deferred_edits.len(), 3);
    s.renderer_mut().settling = false;
    s.renderer_mut().painting_unready = false;
    for frame in 4..8 { s.frame(frame * 10_000_000, frame * 10_000_000).unwrap(); }
    assert!(!s.holding_input() && s.deferred_edits.is_empty());
    assert!(s.command(CommandId::TransformWarp).selected, "{}; mode={:?}, contact={}", s.rendering_diagnostics(), s.transform_mode(), s.pen_contact);
    assert_eq!(s.engine.checkpoint(), checkpoint);
}

#[test]
fn transform_modes_collapse_into_a_dropdown_where_the_work_area_is_narrow() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let modes = |s: &UiSession<Recorder>| match &s.state.canvas_bar.as_ref().unwrap().items[0].option {
        ToolOption::Choice { id: "transform-mode", segmented, .. } => *segmented,
        _ => panic!("the transform bar starts with its modes"),
    };
    assert!(modes(&s));
    s.set_viewport([700., 800.], [700, 800]).unwrap();
    s.frame(2, 2).unwrap();
    let hidden = *s.canvas_bar_presentation().unwrap();
    s.dispatch(UiAction::RevealCanvasBar { context: hidden.context, hold: hidden.hold }).unwrap();
    assert!(s.layout([700., 800.]).work_area.width < canvas_bar::CANVAS_BAR_NARROW_WIDTH);
    assert!(!modes(&s), "a narrow work area shows the mode as a dropdown");
    let bar = s.state.canvas_bar.clone().unwrap();
    assert_eq!(menu_labels(&s.canvas_bar_choice_menu(bar.context, "transform-mode").unwrap()), [["Scale", "Distort", "Warp"]]);
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    s.frame(3, 3).unwrap();
    let hidden = *s.canvas_bar_presentation().unwrap();
    s.dispatch(UiAction::RevealCanvasBar { context: hidden.context, hold: hidden.hold }).unwrap();
    assert!(modes(&s));
}

#[test]
fn the_mask_menu_hides_the_selection_on_the_editing_layer() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::Move);
    let bar = s.state.canvas_bar.clone().unwrap();
    let menu = s.canvas_bar_choice_menu(bar.context, "mask").unwrap();
    s.dispatch(find_item(&menu.sections, "Mask: hide selection").unwrap().action.clone().unwrap()).unwrap();
    s.frame(2, 2).unwrap();
    let doc = s.engine.document();
    let mask = doc.scene().occurrence(doc.working.occurrence.unwrap()).unwrap().mask.as_ref().expect("the layer gains a mask");
    assert_eq!(doc.artwork.coverage.get(mask.source).unwrap().default_coverage, 1., "everything outside the selection stays visible");
    assert!(doc.working.selection.is_none(), "masking consumes the selection");
}

#[test]
fn the_warp_grid_menu_names_and_changes_the_cells() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::TransformWarp);
    s.frame(2, 2).unwrap();
    let grid = |s: &UiSession<Recorder>| {
        s.state.canvas_bar.as_ref().unwrap().items.iter().find(|i| i.menu == Some(CanvasBarMenu::WarpGrid)).map(|i| i.label.to_string())
    };
    assert_eq!(grid(&s).as_deref(), Some("3 × 3"));
    let bar = s.state.canvas_bar.clone().unwrap();
    let menu = s.canvas_bar_choice_menu(bar.context, "warp_grid").unwrap();
    assert_eq!(menu.sections[0].iter().map(|i| i.selected).collect::<Vec<_>>(), [Some(true), Some(false), Some(false)]);
    s.dispatch(menu.sections[0][1].action.clone().unwrap()).unwrap();
    s.frame(3, 3).unwrap();
    assert!(s.command(CommandId::WarpGridFour).selected);
    assert_eq!(grid(&s).as_deref(), Some("4 × 4"), "the menu button follows the grid");
}

#[test]
fn keep_proportions_is_a_lock_beside_scale() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let lock = |s: &UiSession<Recorder>| (s.command(CommandId::TransformUniform).enabled, s.command(CommandId::TransformUniform).selected);
    let on_bar = |s: &UiSession<Recorder>| bar_commands(&s.state.canvas_bar.as_ref().unwrap().items).contains(&CommandId::TransformUniform);
    assert_eq!(lock(&s), (true, false));
    assert!(on_bar(&s));
    invoke(&mut s, CommandId::TransformUniform);
    assert_eq!(lock(&s), (true, true));
    assert!(s.command(CommandId::TransformFree).selected, "the lock keeps the Scale mode");
    invoke(&mut s, CommandId::TransformDistort);
    assert!(!on_bar(&s), "the lock belongs to Scale");
    assert_eq!(s.command_disabled_reason(CommandId::TransformUniform).as_deref(), Some("Choose Scale first"));
    invoke(&mut s, CommandId::TransformFree);
    assert_eq!(lock(&s), (true, true), "Scale keeps the lock it had");
    invoke(&mut s, CommandId::TransformUniform);
    assert_eq!(lock(&s), (true, false));
}

#[test]
fn canvas_bar_presentation_is_published_without_rebuilding_content() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let bar = s.state.canvas_bar.as_ref().unwrap();
    let packet = serde_json::to_value(s.workspace_update()).unwrap();
    assert_eq!(packet["canvas_bar"]["context"], serde_json::to_value(bar.context).unwrap());
    assert!(packet["canvas_bar"]["layout"].is_null());
}

#[test]
fn a_caption_shortens_and_then_leaves_so_that_the_first_action_stays_on_the_bar() {
    let context = CanvasBarContext { generation: 1, kind: CanvasBarKind::QuickMask };
    let measure = |label| CanvasBarMeasure { context, label, items: vec![160., 100.], completion: vec![60.], more: 36., height: 36., gap: 2., padding: 0. };
    for (label, width, fitted) in [(120., 600., (2, 484.)), (120., 400., (1, 382.)), (120., 340., (1, 340.)), (120., 300., (1, 260.)), (0., 300., (1, 260.)), (120., 200., (0, 220.))] {
        assert_eq!(super::canvas_bar::fitted_bar(&measure(label), width), fitted, "{label} in {width}");
    }
}

fn admit_canvas_bar(s: &mut UiSession<Recorder>) -> CanvasBarMeasure {
    let bar = s.state.canvas_bar.as_ref().unwrap();
    let mut dimensions = measure(bar, 90.);
    dimensions.completion = vec![80.; bar.completion.len()];
    s.dispatch(UiAction::MeasureCanvasBar { measure: dimensions.clone() }).unwrap();
    dimensions
}

#[test]
fn canvas_bar_measurement_admission_and_reveal_are_context_and_hold_checked() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let model = s.workspace_model_revision();
    let content = s.workspace_content_revision();
    let dimensions = admit_canvas_bar(&mut s);
    let initial = *s.canvas_bar_presentation().unwrap();
    assert!(initial.layout.is_some());
    assert_eq!((s.workspace_model_revision(), s.workspace_content_revision()), (model, content));
    let revision = s.state.revision;
    assert_eq!(s.dispatch(UiAction::MeasureCanvasBar { measure: dimensions.clone() }).unwrap().regions, 0);
    assert_eq!(s.state.revision, revision);
    let mut stale = dimensions.clone(); stale.context.generation += 1;
    assert_eq!(s.dispatch(UiAction::MeasureCanvasBar { measure: stale }).unwrap().regions, 0);
    let mut invalid = dimensions.clone(); invalid.items[0] = f32::NAN;
    assert!(s.dispatch(UiAction::MeasureCanvasBar { measure: invalid }).is_err());
    let mut invalid = dimensions; invalid.completion.push(80.);
    assert_eq!(s.dispatch(UiAction::MeasureCanvasBar { measure: invalid }).unwrap().regions, 0);
    let pointer = |phase| pointer_input(7, phase, PointerKind::Mouse, PointerButton::Primary, [500., 500.], 0);
    s.input(pointer(ContactPhase::Down)).unwrap();
    let held = *s.canvas_bar_presentation().unwrap();
    assert!(held.hold % 2 == 1 && held.layout.is_none());
    assert_eq!(s.dispatch(UiAction::RevealCanvasBar { context: held.context, hold: held.hold }).unwrap().regions, 0);
    s.input(pointer(ContactPhase::Up)).unwrap();
    let released = *s.canvas_bar_presentation().unwrap();
    assert!(released.hold.is_multiple_of(2) && released.layout.is_none());
    assert_ne!(released.hold, initial.hold, "a completed contact gives coalesced hosts a new reveal token");
    assert_eq!(s.dispatch(UiAction::RevealCanvasBar { context: initial.context, hold: initial.hold }).unwrap().regions, 0);
    assert_eq!(s.dispatch(UiAction::RevealCanvasBar { context: initial.context, hold: held.hold }).unwrap().regions, 0);
    let shown = s.dispatch(UiAction::RevealCanvasBar { context: released.context, hold: released.hold }).unwrap();
    assert_eq!(shown.regions, regions::CANVAS_BAR_GEOMETRY);
    assert!(s.canvas_bar_presentation().unwrap().layout.is_some());
    let revision = s.state.revision;
    assert_eq!(s.dispatch(UiAction::RevealCanvasBar { context: released.context, hold: released.hold }).unwrap().regions, 0);
    assert_eq!(s.state.revision, revision);
}

#[test]
fn canvas_bar_hidden_camera_motion_defers_geometry_until_one_current_reveal() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let dimensions = admit_canvas_bar(&mut s);
    let context = dimensions.context;
    for index in 0..24 {
        invoke(&mut s, if index % 2 == 0 { CommandId::ZoomIn } else { CommandId::ZoomOut });
        assert!(s.canvas_bar_presentation().unwrap().layout.is_none());
        let skipped: Option<()> = s.canvas_bar.command.measured_when_ready(|_| panic!("hidden bar prepared native geometry"));
        assert!(skipped.is_none());
    }
    let current = *s.canvas_bar_presentation().unwrap();
    assert_eq!(s.dispatch(UiAction::RevealCanvasBar { context, hold: current.hold.wrapping_sub(2) }).unwrap().regions, 0);
    let change = s.dispatch(UiAction::RevealCanvasBar { context, hold: current.hold }).unwrap();
    assert_eq!(change.regions, regions::CANVAS_BAR_GEOMETRY);
    let layout = s.canvas_bar_presentation().unwrap().layout.unwrap();
    assert_eq!(layout.bounds.height, dimensions.height);
    let viewport = s.logical_viewport.unwrap();
    assert!(layout.bounds.x >= 0. && layout.bounds.x + layout.bounds.width <= viewport[0]);
    assert!(layout.bounds.y >= 0. && layout.bounds.y + layout.bounds.height <= viewport[1]);
    let calls = std::cell::Cell::new(0);
    s.canvas_bar.command.measured_when_ready(|_| calls.set(calls.get() + 1));
    assert_eq!(calls.get(), 1);
    let revision = s.state.revision;
    assert_eq!(s.dispatch(UiAction::RevealCanvasBar { context, hold: current.hold }).unwrap().regions, 0);
    assert_eq!(s.state.revision, revision);
}

#[test]
fn canvas_bar_published_geometry_follows_viewport_without_content_rebuild() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    invoke(&mut s, CommandId::ShowCanvasActionBar);
    admit_canvas_bar(&mut s);
    let initial = *s.canvas_bar_presentation().unwrap();
    s.set_viewport([900., 700.], [900, 700]).unwrap();
    let resized = *s.canvas_bar_presentation().unwrap();
    assert_eq!(resized.context, initial.context);
    assert_ne!(resized.layout, initial.layout);
    assert!(resized.layout.unwrap().bounds.x + resized.layout.unwrap().bounds.width <= 900.);
}

#[test]
fn canvas_bar_published_geometry_follows_a_pivot_outside_the_same_object_bounds() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    admit_canvas_bar(&mut s);
    let initial = *s.canvas_bar_presentation().unwrap();
    let bounds = s.transform_document_bounds();
    s.transform_pen(event(&s, 1, PenPhase::Down, 1.), Point { x: 200., y: 200. }).unwrap();
    s.transform_pen(event(&s, 2, PenPhase::Move, 1.), Point { x: 200., y: 600. }).unwrap();
    s.transform_pen(event(&s, 3, PenPhase::Up, 1.), Point { x: 200., y: 600. }).unwrap();
    s.frame(3, 3).unwrap();
    assert_eq!(s.transform_document_bounds(), bounds);
    assert_eq!(s.state.canvas_bar.as_ref().unwrap().context, initial.context);
    assert_ne!(s.canvas_bar_presentation().unwrap().layout, initial.layout);
}

#[test]
fn canvas_bar_published_geometry_avoids_a_moved_floating_obstacle() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let viewport = [1600., 1000.];
    let group = s.layout(viewport).groups[0].id;
    s.dispatch(UiAction::MoveGroup { group, target: DockTarget::Float { position: [10., 10.] }, viewport }).unwrap();
    admit_canvas_bar(&mut s);
    let initial = *s.canvas_bar_presentation().unwrap();
    let bounds = initial.layout.unwrap().bounds;
    s.dispatch(UiAction::MoveGroup { group, target: DockTarget::Float { position: [bounds.x, bounds.y] }, viewport }).unwrap();
    let moved = *s.canvas_bar_presentation().unwrap();
    assert_eq!(moved.context, initial.context);
    assert_ne!(moved.layout, initial.layout);
    let moved_bounds = moved.layout.unwrap().bounds;
    let float_bounds = s.layout(viewport).groups.into_iter().find(|g| g.id == group && g.floating).unwrap().bounds;
    let grab = [float_bounds.x + 20., float_bounds.y + 10.];
    let drop = [moved_bounds.x + 20., moved_bounds.y + 10.];
    drag(&mut s, DockItem::Group { group }, ContactPhase::Down, grab, viewport);
    drag(&mut s, DockItem::Group { group }, ContactPhase::Move, drop, viewport);
    let mid_drag = *s.canvas_bar_presentation().unwrap();
    assert!(!mid_drag.suppressed && mid_drag.layout == moved.layout);
    drag(&mut s, DockItem::Group { group }, ContactPhase::Up, drop, viewport);
    let after_drag = *s.canvas_bar_presentation().unwrap();
    assert!(!after_drag.suppressed);
    assert_eq!(after_drag.context, initial.context);
    assert_ne!(after_drag.layout, moved.layout);
}

#[test]
fn canvas_bar_layout_work_is_zero_while_held_or_stable_and_once_on_reveal() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let dimensions = admit_canvas_bar(&mut s);
    test_support::LAYOUT_RESOLVES.with(|count| count.set(0));
    for _ in 0..24 {
        s.gesture([500., 500.], [501., 500.], 1.001, 0.).unwrap();
    }
    assert_eq!(test_support::LAYOUT_RESOLVES.with(|count| count.get()), 0);
    let hidden = *s.canvas_bar_presentation().unwrap();
    s.dispatch(UiAction::RevealCanvasBar { context: hidden.context, hold: hidden.hold }).unwrap();
    assert_eq!(test_support::LAYOUT_RESOLVES.with(|count| count.get()), 1);
    test_support::LAYOUT_RESOLVES.with(|count| count.set(0));
    s.dispatch(UiAction::MeasureCanvasBar { measure: dimensions }).unwrap();
    s.dispatch(UiAction::RevealCanvasBar { context: hidden.context, hold: hidden.hold }).unwrap();
    s.changed(0, false);
    s.workspace_update();
    s.canvas_bar_presentation();
    assert_eq!(test_support::LAYOUT_RESOLVES.with(|count| count.get()), 0);
    invoke(&mut s, CommandId::ShowCanvasActionBar);
    admit_canvas_bar(&mut s);
    test_support::LAYOUT_RESOLVES.with(|count| count.set(0));
    for _ in 0..24 { s.gesture([500., 500.], [501., 500.], 1.001, 0.).unwrap(); }
    assert_eq!(test_support::LAYOUT_RESOLVES.with(|count| count.get()), 0);
    s.set_viewport([1200., 900.], [1200, 900]).unwrap();
    assert_eq!(test_support::LAYOUT_RESOLVES.with(|count| count.get()), 2);
}

#[test]
fn canvas_bar_reveal_refreshes_narrow_content_with_one_layout() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    admit_canvas_bar(&mut s);
    let wide = s.state.canvas_bar.as_ref().unwrap().clone();
    s.set_viewport([700., 900.], [700, 900]).unwrap();
    let hidden = *s.canvas_bar_presentation().unwrap();
    assert!(hidden.layout.is_none());
    test_support::LAYOUT_RESOLVES.with(|count| count.set(0));
    s.dispatch(UiAction::RevealCanvasBar { context: hidden.context, hold: hidden.hold }).unwrap();
    assert_eq!(test_support::LAYOUT_RESOLVES.with(|count| count.get()), 1);
    let narrow = s.state.canvas_bar.as_ref().unwrap();
    assert_ne!(narrow.items, wide.items);
    assert!(s.canvas_bar_presentation().unwrap().layout.is_none());
    admit_canvas_bar(&mut s);
    assert!(s.canvas_bar_presentation().unwrap().layout.is_some());
}

#[test]
fn panel_and_toolbar_drags_keep_bars_in_place_and_replace_once_on_drop() {
    let viewport = [1600., 1000.];
    let mut s = filled_selection_session();
    let mut ws = s.state().workspace.clone();
    ws.layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    ws.layout.tool_settings_bar = true;
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
    s.set_viewport(viewport, [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::FitCanvas);
    s.frame(1, 1).unwrap();
    invoke(&mut s, SelectionTool::Rectangle.command());
    assert!(s.state.canvas_bar.is_some(), "selection command bar present");
    assert!(s.state.settings_bar.is_some(), "brush settings bar present");
    admit_canvas_bar(&mut s);
    let settings_bar = s.state.settings_bar.as_ref().unwrap();
    let settings_measure = measure(settings_bar, 90.);
    s.dispatch(UiAction::MeasureCanvasBar { measure: settings_measure }).unwrap();

    let initial_cmd = s.canvas_bar_presentation().unwrap().layout.unwrap();
    let initial_settings = s.settings_bar_presentation().unwrap().layout.unwrap();
    let cmd_hold_before = s.canvas_bar_hold();
    let settings_hold_before = s.settings_bar_hold();

    s.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Layers, visible: true } }).unwrap();
    s.dispatch(UiAction::MovePanel { panel: Panel::Layers, target: DockTarget::Float { position: [200., 180.] }, viewport }).unwrap();
    let group = s.state.workspace.layout.panel_group(Panel::Layers).unwrap();
    let cmd_before_float = s.canvas_bar_presentation().unwrap().layout.unwrap();
    let settings_before_float = s.settings_bar_presentation().unwrap().layout.unwrap();
    let float_bounds = s.layout(viewport).groups.into_iter().find(|g| g.id == group && g.floating).unwrap().bounds;
    let grab = [float_bounds.x + 20., float_bounds.y + 10.];
    let over_cmd = [cmd_before_float.bounds.x + 20., cmd_before_float.bounds.y + 10.];
    let mid = [(grab[0] + over_cmd[0]) * 0.5, (grab[1] + over_cmd[1]) * 0.5];

    drag(&mut s, DockItem::Group { group }, ContactPhase::Down, grab, viewport);
    for pos in [mid, over_cmd] {
        drag(&mut s, DockItem::Group { group }, ContactPhase::Move, pos, viewport);
        let cmd_pres = *s.canvas_bar_presentation().unwrap();
        let set_pres = *s.settings_bar_presentation().unwrap();
        assert_eq!(s.canvas_bar_hold(), cmd_hold_before, "floating drag must not hold command bar");
        assert_eq!(s.settings_bar_hold(), settings_hold_before, "floating drag must not hold settings bar");
        assert!(!cmd_pres.suppressed && cmd_pres.layout == Some(cmd_before_float),
            "command bar keeps pre-drag place mid-drag: {cmd_pres:?}");
        assert!(!set_pres.suppressed && set_pres.layout == Some(settings_before_float),
            "settings bar keeps pre-drag place mid-drag: {set_pres:?}");
    }
    drag(&mut s, DockItem::Group { group }, ContactPhase::Up, over_cmd, viewport);
    let cmd_after_float = *s.canvas_bar_presentation().unwrap();
    let set_after_float = *s.settings_bar_presentation().unwrap();
    assert!(!cmd_after_float.suppressed && cmd_after_float.layout.is_some());
    assert_ne!(cmd_after_float.layout, Some(cmd_before_float), "command bar re-places on floating drop");
    assert!(!set_after_float.suppressed && set_after_float.layout.is_some());

    let toolbar = s.layout(viewport).groups.iter().find(|g| !g.floating).unwrap().id;
    let tb_bounds = s.layout(viewport).groups.into_iter().find(|g| g.id == toolbar).unwrap().bounds;
    let tb_grab = [tb_bounds.x + tb_bounds.width * 0.5, tb_bounds.y + 12.];
    let tb_tear = [viewport[0] * 0.5, viewport[1] * 0.4];
    let tb_dock_bottom = [viewport[0] * 0.5, viewport[1] - 12.];
    let cmd_before_dock = s.canvas_bar_presentation().unwrap().layout.unwrap();
    let set_before_dock = s.settings_bar_presentation().unwrap().layout.unwrap();
    drag(&mut s, DockItem::Group { group: toolbar }, ContactPhase::Down, tb_grab, viewport);
    for pos in [[tb_grab[0] + 10., tb_grab[1]], tb_tear, tb_dock_bottom] {
        drag(&mut s, DockItem::Group { group: toolbar }, ContactPhase::Move, pos, viewport);
        let cmd_pres = *s.canvas_bar_presentation().unwrap();
        let set_pres = *s.settings_bar_presentation().unwrap();
        assert!(!cmd_pres.suppressed && cmd_pres.layout == Some(cmd_before_dock),
            "docked toolbar drag keeps command bar fixed mid-drag: {cmd_pres:?}");
        assert!(!set_pres.suppressed && set_pres.layout == Some(set_before_dock),
            "docked toolbar drag keeps settings bar fixed mid-drag: {set_pres:?}");
    }
    drag(&mut s, DockItem::Group { group: toolbar }, ContactPhase::Up, tb_dock_bottom, viewport);
    let cmd_after_dock = *s.canvas_bar_presentation().unwrap();
    let set_after_dock = *s.settings_bar_presentation().unwrap();
    assert!(!cmd_after_dock.suppressed && cmd_after_dock.layout.is_some());
    assert!(!set_after_dock.suppressed && set_after_dock.layout.is_some());
    assert_ne!(set_after_dock.layout, Some(set_before_dock), "settings bar makes room for the toolbar docked where it was");

    s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
    let filter_bar = s.state.settings_bar.as_ref().unwrap();
    assert!(filter_bar.key.as_deref().is_some_and(|k| k.starts_with("filter/")));
    let filter_measure = measure(filter_bar, 90.);
    s.dispatch(UiAction::MeasureCanvasBar { measure: filter_measure }).unwrap();
    let filter_before = s.settings_bar_presentation().unwrap().layout.unwrap();
    let fg_bounds = s.layout(viewport).groups.into_iter().find(|g| g.id == group && g.floating).unwrap().bounds;
    let fg_grab = [fg_bounds.x + 20., fg_bounds.y + 10.];
    drag(&mut s, DockItem::Group { group }, ContactPhase::Down, fg_grab, viewport);
    drag(&mut s, DockItem::Group { group }, ContactPhase::Move, [fg_grab[0] + 100., fg_grab[1]], viewport);
    let filter_mid = *s.settings_bar_presentation().unwrap();
    assert!(!filter_mid.suppressed && filter_mid.layout == Some(filter_before),
        "filter action bar stays in place during floating panel drag: {filter_mid:?}");
    drag(&mut s, DockItem::Group { group }, ContactPhase::Up, [fg_grab[0] + 100., fg_grab[1]], viewport);
    assert!(!s.settings_bar_presentation().unwrap().suppressed);
    let serial = s.filter_trial.as_ref().unwrap().serial;
    s.dispatch(UiAction::Effect { action: EffectAction::DiscardTrial { serial } }).unwrap();

    invoke(&mut s, CommandId::ScaleRotate);
    admit_canvas_bar(&mut s);
    let xform_before = s.canvas_bar_presentation().unwrap().layout.unwrap();
    let xform_grab = [fg_grab[0] + 100., fg_grab[1]];
    drag(&mut s, DockItem::Group { group }, ContactPhase::Down, xform_grab, viewport);
    drag(&mut s, DockItem::Group { group }, ContactPhase::Move, [xform_grab[0] + 80., xform_grab[1]], viewport);
    let xform_mid = *s.canvas_bar_presentation().unwrap();
    assert!(!xform_mid.suppressed && xform_mid.layout == Some(xform_before),
        "transform command bar stays in place during floating panel drag: {xform_mid:?}");
    drag(&mut s, DockItem::Group { group }, ContactPhase::Up, [xform_grab[0] + 80., xform_grab[1]], viewport);
    assert!(!s.canvas_bar_presentation().unwrap().suppressed);

    let hold_before_contact = s.canvas_bar_hold();
    let pointer = |phase| pointer_input(9, phase, PointerKind::Mouse, PointerButton::Primary, [500., 500.], 0);
    s.input(pointer(ContactPhase::Down)).unwrap();
    assert_eq!(s.canvas_bar_hold(), hold_before_contact | 1, "canvas contact still hides near-object command bar");
    s.input(pointer(ContactPhase::Up)).unwrap();
    assert_eq!(s.canvas_bar_hold() % 2, 0);
    let _ = (initial_cmd, initial_settings);
}

#[test]
fn reported_transform_resize_rotate_undo_redo_apply_then_one_drawing_undo() {
    for whole_layer in [false, true] {
        let mut s = filled_selection_session();
        if whole_layer {
            invoke(&mut s, CommandId::Deselect);
            s.engine.backend_mut().tiled_sources = true;
        }
        let before_doc = s.engine.document().clone();
        let before_undo = s.engine.undo_len();
        invoke(&mut s, CommandId::ScaleRotate);
        let opening_quad = s.operation.quad();
        assert!(!s.command(CommandId::Undo).enabled);
        assert!(!s.command(CommandId::Redo).enabled);

        let corner = opening_quad[1];
        pen_at(&mut s, 10, PenPhase::Down, [corner.x, corner.y]);
        assert!(!s.command(CommandId::Undo).enabled);
        pen_at(&mut s, 11, PenPhase::Move, [corner.x + 60., corner.y]);
        pen_at(&mut s, 12, PenPhase::Up, [corner.x + 60., corner.y]);
        let resized_quad = s.operation.quad();
        assert_ne!(resized_quad, opening_quad);
        assert!(s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled);

        let top = Point { x: (resized_quad[0].x + resized_quad[1].x) * 0.5, y: (resized_quad[0].y + resized_quad[1].y) * 0.5 };
        let rot = Point { x: top.x, y: top.y - s.ruler_reach() * 2.5 };
        pen_at(&mut s, 20, PenPhase::Down, [rot.x, rot.y]);
        pen_at(&mut s, 21, PenPhase::Move, [rot.x + 80., rot.y + 40.]);
        pen_at(&mut s, 22, PenPhase::Up, [rot.x + 80., rot.y + 40.]);
        let rotated_quad = s.operation.quad();
        assert_ne!(rotated_quad, resized_quad);
        assert!(s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled);

        invoke(&mut s, CommandId::Undo);
        assert!(s.operation.active());
        for (a, b) in s.operation.quad().into_iter().zip(resized_quad) { assert!(close(a, b, 0.05)); }
        assert!(s.command(CommandId::Undo).enabled && s.command(CommandId::Redo).enabled);

        invoke(&mut s, CommandId::Undo);
        assert!(s.operation.active());
        for (a, b) in s.operation.quad().into_iter().zip(opening_quad) { assert!(close(a, b, 0.05)); }
        assert!(!s.command(CommandId::Undo).enabled && s.command(CommandId::Redo).enabled);
        assert_eq!(s.command_disabled_reason(CommandId::Undo).as_deref(), Some("Nothing to undo"));
        assert!(s.dispatch(UiAction::Invoke { command: CommandId::Undo }).is_err());
        assert!(s.operation.active());
        assert_eq!(s.engine.undo_len(), before_undo);

        invoke(&mut s, CommandId::Redo);
        for (a, b) in s.operation.quad().into_iter().zip(resized_quad) { assert!(close(a, b, 0.05)); }
        assert!(s.command(CommandId::Undo).enabled && s.command(CommandId::Redo).enabled);

        invoke(&mut s, CommandId::ApplyTransform);
        if whole_layer && s.content_bounds.baking() {
            let output = transform_pixels::completed_bake(&transform_pixels::frozen_plan(&s));
            transform_pixels::bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output)));
        }
        s.frame(30, 30).unwrap();
        assert!(!s.operation.active());
        assert_eq!(s.engine.undo_len(), before_undo + 1);

        invoke(&mut s, CommandId::Undo);
        s.frame(31, 31).unwrap();
        assert_eq!(s.engine.undo_len(), before_undo);
        assert_live_artwork_eq(s.engine.document(), &before_doc);
    }
}

#[test]
fn transform_steps_branching_reset_drawing_stacks_and_identity_apply() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let start_quad = s.operation.quad();
    s.dispatch(UiAction::SetToolSetting { id: "transform_width".into(), value: 1.5 }).unwrap();
    invoke(&mut s, CommandId::TransformRotateRight);
    let after_both = s.operation.quad();

    invoke(&mut s, CommandId::Undo);
    let after_width = s.operation.quad();
    assert_ne!(after_width, start_quad);
    assert_ne!(after_width, after_both);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), start_quad);
    assert!(!s.command(CommandId::Undo).enabled && s.command(CommandId::Redo).enabled);

    invoke(&mut s, CommandId::Redo);
    assert_eq!(s.operation.quad(), after_width);
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    let flipped = s.operation.quad();
    assert!(!s.command(CommandId::Redo).enabled);

    invoke(&mut s, CommandId::ResetTransform);
    assert_eq!(s.operation.quad(), start_quad);
    assert!(s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), flipped);
    invoke(&mut s, CommandId::Redo);
    assert_eq!(s.operation.quad(), start_quad);

    let checkpoint_before_identity = s.engine.checkpoint();
    let undo_before_identity = s.engine.undo_len();
    invoke(&mut s, CommandId::ApplyTransform);
    s.frame(20, 20).unwrap();
    assert!(!s.operation.active());
    assert_eq!(s.engine.checkpoint(), checkpoint_before_identity);
    assert_eq!(s.engine.undo_len(), undo_before_identity);

    let mut fresh = session(Platform::Gtk);
    fresh.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    let sel = rectangle([100., 100., 260., 260.]);
    fresh.layer_edit(canvas_bar_selection_edit(fresh.engine.document(), Some(sel))).unwrap();
    invoke(&mut fresh, CommandId::Undo);
    assert!(!fresh.engine.can_undo() && fresh.engine.can_redo());
    invoke(&mut fresh, CommandId::Redo);
    let before_cancel_undo = fresh.engine.undo_len();
    invoke(&mut fresh, CommandId::AddLayer);
    invoke(&mut fresh, CommandId::Undo);
    assert!(fresh.engine.can_undo() && fresh.engine.can_redo());
    let draw_checkpoint = fresh.engine.checkpoint();
    invoke(&mut fresh, CommandId::TransformSelectionOutline);
    let outline_start = fresh.operation.quad();
    invoke(&mut fresh, CommandId::TransformRotateRight);
    assert!(fresh.command(CommandId::Undo).enabled && !fresh.command(CommandId::Redo).enabled);
    invoke(&mut fresh, CommandId::Undo);
    assert_eq!(fresh.operation.quad(), outline_start);
    assert!(!fresh.command(CommandId::Undo).enabled && fresh.command(CommandId::Redo).enabled);
    invoke(&mut fresh, CommandId::CancelTransform);
    assert!(!fresh.operation.active());
    assert_eq!(fresh.engine.checkpoint(), draw_checkpoint);
    assert_eq!(fresh.engine.undo_len(), before_cancel_undo);
    assert!(fresh.engine.can_undo() && fresh.engine.can_redo());

    let mut empty_doc = Document::new(layer_core::PortableId::random(), 1000, 1000, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    empty_doc.working.selection = Some(rectangle([40., 40., 180., 180.]));
    let mut empty_history = launched(UiSession::new(Recorder::default(), empty_doc, [1000, 1000], Platform::Gtk).unwrap());
    assert!(!empty_history.engine.can_undo() && !empty_history.engine.can_redo());
    invoke(&mut empty_history, CommandId::TransformSelectionOutline);
    let empty_start = empty_history.operation.quad();
    invoke(&mut empty_history, CommandId::TransformRotateRight);
    assert!(empty_history.command(CommandId::Undo).enabled);
    invoke(&mut empty_history, CommandId::Undo);
    assert_eq!(empty_history.operation.quad(), empty_start);
    assert!(!empty_history.command(CommandId::Undo).enabled && empty_history.command(CommandId::Redo).enabled);
}

#[test]
fn transform_steps_gestures_sliders_nudges_and_refusals() {
    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let start_quad = s.operation.quad();
    let corner = start_quad[1];

    pen_at(&mut s, 1, PenPhase::Down, [corner.x, corner.y]);
    assert!(!s.command(CommandId::Undo).enabled);
    for step in 1..=6 {
        pen_at(&mut s, 1 + step, PenPhase::Move, [corner.x + step as f32 * 8., corner.y]);
        assert!(!s.command(CommandId::Undo).enabled);
    }
    pen_at(&mut s, 8, PenPhase::Up, [corner.x + 48., corner.y]);
    assert!(s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled);
    let published = s.frame(10, 10).unwrap();
    assert_ne!(published.regions & regions::COMMANDS, 0);
    let after_drag = s.operation.quad();

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), start_quad);
    assert!(s.command(CommandId::Redo).enabled);

    pen_at(&mut s, 10, PenPhase::Down, [start_quad[1].x, start_quad[1].y]);
    assert!(!s.command(CommandId::Redo).enabled);
    pen_at(&mut s, 11, PenPhase::Up, [start_quad[1].x, start_quad[1].y]);
    assert!(!s.command(CommandId::Undo).enabled && s.command(CommandId::Redo).enabled);

    pen_at(&mut s, 20, PenPhase::Down, [start_quad[1].x, start_quad[1].y]);
    pen_at(&mut s, 21, PenPhase::Move, [start_quad[1].x + 30., start_quad[1].y]);
    pen_at(&mut s, 22, PenPhase::Move, [start_quad[1].x, start_quad[1].y]);
    pen_at(&mut s, 23, PenPhase::Up, [start_quad[1].x, start_quad[1].y]);
    assert!(!s.command(CommandId::Undo).enabled && s.command(CommandId::Redo).enabled);

    pen_at(&mut s, 30, PenPhase::Down, [start_quad[1].x, start_quad[1].y]);
    pen_at(&mut s, 31, PenPhase::Move, [start_quad[1].x + 40., start_quad[1].y]);
    pen_at(&mut s, 32, PenPhase::Cancel, [start_quad[1].x + 40., start_quad[1].y]);
    assert_eq!(s.operation.quad(), start_quad);
    assert!(!s.command(CommandId::Undo).enabled && s.command(CommandId::Redo).enabled);

    let refused_doc = Document::new(layer_core::PortableId::random(), 2048, 2048, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let mut refused_s = launched(UiSession::new(Recorder::default(), refused_doc, [1600, 1000], Platform::Gtk).unwrap());
    refused_s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    refused_s.fill_selection(rectangle([0., 0., 2048., 2048.])).unwrap();
    invoke(&mut refused_s, CommandId::Deselect);
    invoke(&mut refused_s, CommandId::FitCanvas);
    refused_s.frame(1, 1).unwrap();
    invoke(&mut refused_s, CommandId::ScaleRotate);
    let r0_quad = refused_s.operation.quad();
    invoke(&mut refused_s, CommandId::TransformUniform);
    invoke(&mut refused_s, CommandId::TransformNearest);
    refused_s.dispatch(UiAction::SetToolSetting { id: "transform_width".into(), value: 0.00198 }).unwrap();
    let squeezed_quad = refused_s.operation.quad();
    refused_s.dispatch(UiAction::SetToolSetting { id: "transform_width".into(), value: 1.0 }).unwrap();
    let restored_quad = refused_s.operation.quad();
    invoke(&mut refused_s, CommandId::TransformLanczos);
    assert!(refused_s.dispatch(UiAction::Invoke { command: CommandId::Undo }).is_err());
    assert_eq!(refused_s.operation.quad(), restored_quad);
    assert!(refused_s.command(CommandId::Undo).enabled && !refused_s.command(CommandId::Redo).enabled);

    invoke(&mut refused_s, CommandId::TransformNearest);
    invoke(&mut refused_s, CommandId::Undo);
    assert_eq!(refused_s.operation.quad(), squeezed_quad);
    invoke(&mut refused_s, CommandId::Undo);
    assert_eq!(refused_s.operation.quad(), r0_quad);
    assert!(!refused_s.command(CommandId::Undo).enabled && refused_s.command(CommandId::Redo).enabled);

    invoke(&mut refused_s, CommandId::TransformLanczos);
    pen_at(&mut refused_s, 40, PenPhase::Down, [r0_quad[1].x, r0_quad[1].y]);
    pen_at(&mut refused_s, 41, PenPhase::Move, [r0_quad[0].x, r0_quad[3].y]);
    pen_at(&mut refused_s, 42, PenPhase::Up, [r0_quad[0].x, r0_quad[3].y]);
    assert_eq!(refused_s.operation.quad(), r0_quad);
    assert!(!refused_s.command(CommandId::Undo).enabled && refused_s.command(CommandId::Redo).enabled);

    pen_at(&mut refused_s, 50, PenPhase::Down, [r0_quad[1].x, r0_quad[1].y]);
    pen_at(&mut refused_s, 51, PenPhase::Move, [r0_quad[1].x - 200., r0_quad[1].y]);
    let good_move_quad = refused_s.operation.quad();
    assert_ne!(good_move_quad, r0_quad);
    pen_at(&mut refused_s, 52, PenPhase::Up, [r0_quad[0].x, r0_quad[3].y]);
    assert_eq!(refused_s.operation.quad(), good_move_quad);
    assert!(refused_s.command(CommandId::Undo).enabled && !refused_s.command(CommandId::Redo).enabled);
    invoke(&mut refused_s, CommandId::Undo);
    assert_eq!(refused_s.operation.quad(), r0_quad);

    let angle_ref = s.test_controls().find_action(ControlSurface::ToolPanel, &UiAction::SetToolSetting { id: "transform_angle".into(), value: 0.0 }).unwrap();
    let cid1 = UiSession::<Recorder>::test_contact_id(9101);
    s.dispatch(ControlInput::down(angle_ref, cid1, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "transform_angle".into(), phase: ContactPhase::Down, value: Some(0.4), gesture_id: 0 })).unwrap();
    assert!(s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled);
    s.dispatch(ControlInput::up(cid1, UiAction::ToolSettingContact { id: "transform_angle".into(), phase: ContactPhase::Up, value: None, gesture_id: 0 })).unwrap();
    let after_angle = s.operation.quad();
    assert_ne!(after_angle, start_quad);
    assert!(s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled);

    let width_ref = s.test_controls().find_action(ControlSurface::ToolPanel, &UiAction::SetToolSetting { id: "transform_width".into(), value: 1.0 }).unwrap();
    let cid2 = UiSession::<Recorder>::test_contact_id(9102);
    s.dispatch(ControlInput::down(width_ref, cid2, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "transform_width".into(), phase: ContactPhase::Down, value: Some(1.0), gesture_id: 0 })).unwrap();
    s.dispatch(ControlInput::moved(cid2, UiAction::ToolSettingContact { id: "transform_width".into(), phase: ContactPhase::Move, value: Some(1.6), gesture_id: 0 })).unwrap();
    assert!(s.dispatch(ControlInput::up(cid2, UiAction::ToolSettingContact { id: "transform_width".into(), phase: ContactPhase::Up, value: Some(0.0), gesture_id: 0 })).is_err());
    assert_eq!(s.operation.quad(), after_angle);

    let angle_ref2 = s.test_controls().find_action(ControlSurface::ToolPanel, &UiAction::SetToolSetting { id: "transform_angle".into(), value: 0.0 }).unwrap();
    let cid3 = UiSession::<Recorder>::test_contact_id(9103);
    s.dispatch(ControlInput::down(angle_ref2, cid3, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "transform_angle".into(), phase: ContactPhase::Down, value: Some(0.4), gesture_id: 0 })).unwrap();
    s.dispatch(ControlInput::moved(cid3, UiAction::ToolSettingContact { id: "transform_angle".into(), phase: ContactPhase::Move, value: Some(0.9), gesture_id: 0 })).unwrap();
    invoke(&mut s, CommandId::Undo);
    assert!(s.operation.active() && s.controls.active_settings.is_empty());
    assert_eq!(s.operation.quad(), after_angle);
    assert!(s.command(CommandId::Undo).enabled);
    let late = s.dispatch(ControlInput::moved(cid3, UiAction::ToolSettingContact { id: "transform_angle".into(), phase: ContactPhase::Move, value: Some(1.2), gesture_id: 0 })).unwrap();
    assert_eq!(late.regions, 0);

    let angle_ref3 = s.test_controls().find_action(ControlSurface::ToolPanel, &UiAction::SetToolSetting { id: "transform_angle".into(), value: 0.0 }).unwrap();
    let cid4 = UiSession::<Recorder>::test_contact_id(9104);
    s.dispatch(ControlInput::down(angle_ref3, cid4, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "transform_angle".into(), phase: ContactPhase::Down, value: Some(0.4), gesture_id: 0 })).unwrap();
    invoke(&mut s, CommandId::Undo);
    assert!(s.operation.active() && s.controls.active_settings.is_empty());
    assert_eq!(s.operation.quad(), start_quad);

    let angle_ref4 = s.test_controls().find_action(ControlSurface::ToolPanel, &UiAction::SetToolSetting { id: "transform_angle".into(), value: 0.0 }).unwrap();
    let cid5 = UiSession::<Recorder>::test_contact_id(9105);
    s.dispatch(ControlInput::down(angle_ref4, cid5, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "transform_angle".into(), phase: ContactPhase::Down, value: Some(0.5), gesture_id: 0 })).unwrap();
    let angled_quad = s.operation.quad();
    assert_ne!(angled_quad, start_quad);
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    assert!(s.controls.active_settings.is_empty());
    assert_ne!(s.operation.quad(), angled_quad);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), angled_quad);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), start_quad);

    for _ in 0..3 { key(&mut s, "ArrowRight", true, false, false); }
    assert!(!s.command(CommandId::Undo).enabled);
    let after_right = s.operation.quad();
    key(&mut s, "ArrowDown", true, false, false);
    assert!(!s.command(CommandId::Undo).enabled);
    key(&mut s, "ArrowRight", false, false, false);
    assert!(!s.command(CommandId::Undo).enabled);
    let _after_down = s.operation.quad();
    key(&mut s, "ArrowDown", false, false, false);
    assert!(s.command(CommandId::Undo).enabled);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), after_right);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), start_quad);

    key(&mut s, "ArrowLeft", true, false, false);
    assert!(!s.command(CommandId::Undo).enabled);
    let after_left = s.operation.quad();
    s.input(UiInput::Blur).unwrap();
    assert!(s.command(CommandId::Undo).enabled);
    assert_eq!(s.operation.quad(), after_left);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.quad(), start_quad);
    let _ = after_drag;
}

#[test]
fn transform_steps_targets_modes_warp_live_settings_and_cap() {
    let mut mask_s = transform_pixels::bake_session(false);
    invoke(&mut mask_s, CommandId::EditLayerMask);
    invoke(&mut mask_s, CommandId::ScaleRotate);
    let mask_start = mask_s.operation.quad();
    invoke(&mut mask_s, CommandId::TransformRotateRight);
    assert_ne!(mask_s.operation.quad(), mask_start);
    invoke(&mut mask_s, CommandId::Undo);
    assert_eq!(mask_s.operation.quad(), mask_start);
    invoke(&mut mask_s, CommandId::Redo);
    assert_ne!(mask_s.operation.quad(), mask_start);

    let mut linked_s = transform_pixels::bake_session(true);
    invoke(&mut linked_s, CommandId::ScaleRotate);
    let linked_start = linked_s.operation.quad();
    invoke(&mut linked_s, CommandId::TransformFlipHorizontal);
    invoke(&mut linked_s, CommandId::Undo);
    assert_eq!(linked_s.operation.quad(), linked_start);
    invoke(&mut linked_s, CommandId::Redo);
    assert_ne!(linked_s.operation.quad(), linked_start);

    let mut soft_s = filled_selection_session();
    let words: Vec<u32> = (0..100 * 400).map(|i| if (25..75).contains(&(i % 100)) { 0x8080_8080 } else { 0 }).collect();
    let soft = layer_core::Selection::pixels(std::sync::Arc::new(layer_core::SelectionPixels::bytes([400, 400], [100, 0, 300, 400], words).unwrap()));
    soft_s.layer_edit(canvas_bar_selection_edit(soft_s.engine.document(), Some(soft))).unwrap();
    invoke(&mut soft_s, CommandId::ScaleRotate);
    let soft_start = soft_s.operation.quad();
    invoke(&mut soft_s, CommandId::TransformRotateLeft);
    invoke(&mut soft_s, CommandId::Undo);
    assert_eq!(soft_s.operation.quad(), soft_start);

    let mut s = filled_selection_session();
    invoke(&mut s, CommandId::ScaleRotate);
    let s0_quad = s.operation.quad();
    let s0_pivot = s.operation.pivot();
    assert_eq!(s.transform_interpolation(), Some(layer_core::Interpolation::Linear));

    pen_at(&mut s, 1, PenPhase::Down, [s0_pivot.x, s0_pivot.y]);
    pen_at(&mut s, 2, PenPhase::Move, [s0_pivot.x + 25., s0_pivot.y - 15.]);
    pen_at(&mut s, 3, PenPhase::Up, [s0_pivot.x + 25., s0_pivot.y - 15.]);
    let s1_pivot = s.operation.pivot();
    assert!(!close(s1_pivot, s0_pivot, 1.));

    invoke(&mut s, CommandId::TransformDistort);
    assert_eq!(s.transform_mode().map(|(m, _)| m), Some(operation::TransformMode::Distort));
    assert_eq!(s.transform_interpolation(), Some(layer_core::Interpolation::Bicubic));
    let distort_c0 = s.operation.quad()[0];
    pen_at(&mut s, 10, PenPhase::Down, [distort_c0.x, distort_c0.y]);
    pen_at(&mut s, 11, PenPhase::Move, [distort_c0.x - 20., distort_c0.y + 15.]);
    pen_at(&mut s, 12, PenPhase::Up, [distort_c0.x - 20., distort_c0.y + 15.]);
    let s3_quad = s.operation.quad();

    invoke(&mut s, CommandId::TransformWarp);
    let s4_mesh = s.operation.mesh().unwrap();
    invoke(&mut s, CommandId::WarpSplitVertical);
    let outer = s.engine.transform_preview().unwrap().targets[0].transform.placement.outer;
    let split_pt = outer.map(Point { x: 180., y: 200. }).unwrap();
    pen_at(&mut s, 20, PenPhase::Down, [split_pt.x, split_pt.y]);
    pen_at(&mut s, 21, PenPhase::Up, [split_pt.x, split_pt.y]);
    let s5_mesh = s.operation.mesh().unwrap();
    assert_ne!(s5_mesh.cells(), s4_mesh.cells());

    let outer = s.engine.transform_preview().unwrap().targets[0].transform.placement.outer;
    let node_pos = outer.map(s5_mesh.node(5).unwrap()).unwrap();
    pen_at(&mut s, 30, PenPhase::Down, [node_pos.x, node_pos.y]);
    pen_at(&mut s, 31, PenPhase::Move, [node_pos.x + 18., node_pos.y + 12.]);
    pen_at(&mut s, 32, PenPhase::Up, [node_pos.x + 18., node_pos.y + 12.]);
    let s6_mesh = s.operation.mesh().unwrap();
    assert_ne!(s6_mesh, s5_mesh);
    assert!(s.operation.selected_nodes().contains(&5));

    let tang = outer.map(s6_mesh.tangent(5, 0).unwrap()).unwrap();
    pen_at(&mut s, 40, PenPhase::Down, [tang.x, tang.y]);
    pen_at(&mut s, 41, PenPhase::Move, [tang.x, tang.y + 20.]);
    pen_at(&mut s, 42, PenPhase::Up, [tang.x, tang.y + 20.]);
    let s7_mesh = s.operation.mesh().unwrap();
    assert_ne!(s7_mesh, s6_mesh);

    invoke(&mut s, CommandId::WarpSelectPoints);
    invoke(&mut s, CommandId::SnapRulers);
    invoke(&mut s, CommandId::TransformFree);
    let s8_quad = s.operation.quad();

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.transform_mode().map(|(m, _)| m), Some(operation::TransformMode::Warp));
    assert_eq!(s.operation.mesh().unwrap(), s7_mesh);
    assert!(s.command(CommandId::Redo).enabled);

    invoke(&mut s, CommandId::WarpSelectPoints);
    invoke(&mut s, CommandId::TransformNearest);
    assert_eq!(s.transform_interpolation(), Some(layer_core::Interpolation::Nearest));
    assert!(s.command(CommandId::Redo).enabled);

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.mesh().unwrap(), s6_mesh);
    assert!(s.operation.selected_nodes().contains(&5));
    assert_eq!(s.transform_interpolation(), Some(layer_core::Interpolation::Nearest));

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.mesh().unwrap(), s5_mesh);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.operation.mesh().unwrap(), s4_mesh);
    assert!(s.operation.selected_nodes().is_empty());

    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.transform_mode().map(|(m, _)| m), Some(operation::TransformMode::Distort));
    for (a, b) in s.operation.quad().into_iter().zip(s3_quad) { assert!(close(a, b, 0.05)); }
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.transform_mode().map(|(m, _)| m), Some(operation::TransformMode::Distort));
    invoke(&mut s, CommandId::Undo);
    assert_eq!(s.transform_mode().map(|(m, _)| m), Some(operation::TransformMode::Free));
    assert!(close(s.operation.pivot(), s1_pivot, 0.1));
    invoke(&mut s, CommandId::Undo);
    assert!(close(s.operation.pivot(), s0_pivot, 0.1));
    assert_eq!(s.operation.quad(), s0_quad);
    assert!(!s.command(CommandId::Undo).enabled);
    assert_eq!(s.transform_interpolation(), Some(layer_core::Interpolation::Nearest));

    for _ in 0..8 { invoke(&mut s, CommandId::Redo); }
    assert_eq!(s.transform_mode().map(|(m, _)| m), Some(operation::TransformMode::Free));
    for (a, b) in s.operation.quad().into_iter().zip(s8_quad) { assert!(close(a, b, 0.05)); }
    invoke(&mut s, CommandId::ResetTransform);
    assert_eq!(s.transform_interpolation(), Some(layer_core::Interpolation::Nearest));

    let mut default_interp = filled_selection_session();
    invoke(&mut default_interp, CommandId::ScaleRotate);
    assert_eq!(default_interp.transform_interpolation(), Some(layer_core::Interpolation::Linear));
    invoke(&mut default_interp, CommandId::TransformDistort);
    assert_eq!(default_interp.transform_interpolation(), Some(layer_core::Interpolation::Bicubic));
    invoke(&mut default_interp, CommandId::Undo);
    assert_eq!(default_interp.transform_interpolation(), Some(layer_core::Interpolation::Linear));

    let mut capped = filled_selection_session();
    invoke(&mut capped, CommandId::ScaleRotate);
    let x0 = capped.transform_controls().into_iter().find(|c| c.id == "transform_x").unwrap().value;
    for step in 1..=35 {
        capped.dispatch(UiAction::SetToolSetting { id: "transform_x".into(), value: x0 + step as f32 * 4. }).unwrap();
    }
    let mut undos = 0;
    while capped.command(CommandId::Undo).enabled {
        invoke(&mut capped, CommandId::Undo);
        undos += 1;
    }
    assert_eq!(undos, 32);
    assert!(capped.operation.active());
    let floor_x = capped.transform_controls().into_iter().find(|c| c.id == "transform_x").unwrap().value;
    assert!((floor_x - (x0 + 12.)).abs() < 0.05);

    let mut redos = 0;
    while capped.command(CommandId::Redo).enabled {
        invoke(&mut capped, CommandId::Redo);
        redos += 1;
    }
    assert_eq!(redos, 32);
    let top_x = capped.transform_controls().into_iter().find(|c| c.id == "transform_x").unwrap().value;
    assert!((top_x - (x0 + 140.)).abs() < 0.05);

    invoke(&mut capped, CommandId::ResetTransform);
    let reset_x = capped.transform_controls().into_iter().find(|c| c.id == "transform_x").unwrap().value;
    assert!((reset_x - x0).abs() < 0.05);
    invoke(&mut capped, CommandId::Undo);
    let after_undo_reset = capped.transform_controls().into_iter().find(|c| c.id == "transform_x").unwrap().value;
    assert!((after_undo_reset - top_x).abs() < 0.05);
}

#[test]
fn transform_steps_touch_keyboard_repeats_bounds_loading_and_deferred_queue() {
    let mut s = filled_selection_session();
    let draw_undo = s.engine.undo_len();
    invoke(&mut s, CommandId::ScaleRotate);
    let q0 = s.operation.quad();
    invoke(&mut s, CommandId::TransformRotateRight);
    let q1 = s.operation.quad();
    invoke(&mut s, CommandId::TransformFlipHorizontal);
    let q2 = s.operation.quad();

    finger(&mut s, 1, ContactPhase::Down, [300., 400.], 10);
    finger(&mut s, 2, ContactPhase::Down, [420., 400.], 12);
    finger(&mut s, 1, ContactPhase::Up, [300., 400.], 80);
    finger(&mut s, 2, ContactPhase::Up, [420., 400.], 85);
    assert_eq!(s.operation.quad(), q1);

    finger(&mut s, 3, ContactPhase::Down, [300., 400.], 200);
    finger(&mut s, 4, ContactPhase::Down, [420., 400.], 202);
    finger(&mut s, 5, ContactPhase::Down, [540., 400.], 204);
    finger(&mut s, 3, ContactPhase::Up, [300., 400.], 260);
    finger(&mut s, 4, ContactPhase::Up, [420., 400.], 265);
    finger(&mut s, 5, ContactPhase::Up, [540., 400.], 270);
    assert_eq!(s.operation.quad(), q2);

    finger(&mut s, 10, ContactPhase::Down, [300., 400.], 1_000);
    finger(&mut s, 11, ContactPhase::Down, [420., 400.], 1_005);
    for tick in 1..=12u64 {
        s.frame(1_000_000_000 + tick * 200_000_000, 1_000_000_000 + tick * 200_000_000).unwrap();
    }
    assert_eq!(s.operation.quad(), q0);
    assert!(s.operation.active() && !s.touch_repeat_pending());
    assert_eq!(s.engine.undo_len(), draw_undo);
    finger(&mut s, 10, ContactPhase::Up, [300., 400.], 3_600);
    finger(&mut s, 11, ContactPhase::Up, [420., 400.], 3_605);
    assert_eq!(s.operation.quad(), q0);
    assert!(s.operation.active() && s.engine.undo_len() == draw_undo);

    finger(&mut s, 20, ContactPhase::Down, [300., 400.], 4_000);
    finger(&mut s, 21, ContactPhase::Down, [420., 400.], 4_005);
    finger(&mut s, 22, ContactPhase::Down, [540., 400.], 4_010);
    for tick in 1..=12u64 {
        s.frame(4_000_000_000 + tick * 200_000_000, 4_000_000_000 + tick * 200_000_000).unwrap();
    }
    assert_eq!(s.operation.quad(), q2);
    assert!(s.operation.active() && !s.touch_repeat_pending());
    finger(&mut s, 20, ContactPhase::Up, [300., 400.], 6_600);
    finger(&mut s, 21, ContactPhase::Up, [420., 400.], 6_605);
    finger(&mut s, 22, ContactPhase::Up, [540., 400.], 6_610);
    assert_eq!(s.operation.quad(), q2);

    bind(&mut s, "touch.tap.2", "command.Redo");
    bind(&mut s, "touch.tap.3", "command.Undo");
    finger(&mut s, 30, ContactPhase::Down, [300., 400.], 7_000);
    finger(&mut s, 31, ContactPhase::Down, [420., 400.], 7_005);
    finger(&mut s, 32, ContactPhase::Down, [540., 400.], 7_010);
    finger(&mut s, 30, ContactPhase::Up, [300., 400.], 7_060);
    finger(&mut s, 31, ContactPhase::Up, [420., 400.], 7_065);
    finger(&mut s, 32, ContactPhase::Up, [540., 400.], 7_070);
    assert_eq!(s.operation.quad(), q1);
    finger(&mut s, 33, ContactPhase::Down, [300., 400.], 7_200);
    finger(&mut s, 34, ContactPhase::Down, [420., 400.], 7_205);
    finger(&mut s, 33, ContactPhase::Up, [300., 400.], 7_260);
    finger(&mut s, 34, ContactPhase::Up, [420., 400.], 7_265);
    assert_eq!(s.operation.quad(), q2);

    let send_undo_repeat = |s: &mut UiSession<Recorder>, shift: bool, repeat: bool| {
        s.input(UiInput::Key {
            key: "z".into(),
            latin: Some("z".into()),
            pressed: true,
            repeat,
            modifiers: Modifiers { command: true, shift, ..Modifiers::default() },
            editing: false,
            divider: None,
        }).unwrap()
    };
    send_undo_repeat(&mut s, false, false);
    send_undo_repeat(&mut s, false, true);
    assert_eq!(s.operation.quad(), q0);
    let notice_before = s.notice_id();
    let exhausted = send_undo_repeat(&mut s, false, true);
    assert!(exhausted.handled && s.operation.active());
    assert_eq!(s.notice_id(), notice_before);
    assert_eq!(s.engine.undo_len(), draw_undo);

    send_undo_repeat(&mut s, true, false);
    send_undo_repeat(&mut s, true, true);
    assert_eq!(s.operation.quad(), q2);
    let notice_before = s.notice_id();
    let exhausted_redo = send_undo_repeat(&mut s, true, true);
    assert!(exhausted_redo.handled && s.operation.active());
    assert_eq!(s.notice_id(), notice_before);

    let mut loading = transform_pixels::bake_session(false);
    invoke(&mut loading, CommandId::AddLayer);
    invoke(&mut loading, CommandId::AddLayer);
    invoke(&mut loading, CommandId::Undo);
    assert!(loading.engine.can_undo() && loading.engine.can_redo());
    loading.engine.backend_mut().bounds_wait = true;
    loading.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
    assert!(loading.content_bounds.opening_transform());
    assert!(!loading.command(CommandId::Undo).enabled && !loading.command(CommandId::Redo).enabled);
    assert!(!loading.defers(&UiAction::Invoke { command: CommandId::Undo }));
    assert!(!loading.defers(&UiAction::Invoke { command: CommandId::Redo }));
    key(&mut loading, "Escape", true, false, false);
    assert!(!loading.content_bounds.opening_transform());
    assert!(loading.command(CommandId::Undo).enabled && loading.command(CommandId::Redo).enabled);

    loading.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
    assert!(loading.content_bounds.opening_transform());
    loading.engine.backend_mut().bounds_wait = false;
    reply_bounds(&mut loading, [0., 0., 16., 8.]);
    assert!(loading.operation.active() && !loading.content_bounds.opening_transform());
    assert!(!loading.command(CommandId::Undo).enabled && !loading.command(CommandId::Redo).enabled);

    let mut queued = filled_selection_session();
    let queued_undo_before = queued.engine.undo_len();
    invoke(&mut queued, CommandId::ScaleRotate);
    invoke(&mut queued, CommandId::TransformRotateRight);
    assert!(queued.command(CommandId::Undo).enabled);
    queued.renderer_mut().settling = true;
    queued.dispatch(UiAction::Invoke { command: CommandId::TransformFlipHorizontal }).unwrap();
    assert!(!queued.deferred_edits.is_empty());
    assert!(queued.has_pending_preview_input());
    assert!(!queued.command(CommandId::Undo).enabled && !queued.command(CommandId::Redo).enabled);
    queued.renderer_mut().settling = false;
    queued.frame(50, 50).unwrap();
    assert!(queued.deferred_edits.is_empty());
    assert!(queued.command(CommandId::Undo).enabled);
    invoke(&mut queued, CommandId::Undo);
    invoke(&mut queued, CommandId::Undo);
    assert_eq!(queued.engine.undo_len(), queued_undo_before);

    let mut stale = filled_selection_session();
    let stale_undo_before = stale.engine.undo_len();
    let stale_doc = stale.engine.document().clone();
    stale.renderer_mut().settling = true;
    stale.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    assert_eq!(stale.deferred_edits.len(), 1);
    stale.begin_outline_transform().unwrap();
    stale.renderer_mut().settling = false;
    stale.frame(60, 60).unwrap();
    assert!(stale.deferred_edits.is_empty());
    assert!(stale.operation.active());
    assert_eq!(stale.engine.undo_len(), stale_undo_before);
    assert_live_artwork_eq(stale.engine.document(), &stale_doc);
}

#[test]
fn selection_bar_list_menus_dividers_reset_undo_and_saved_state() {
    let mut s = filled_selection_session();
    s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
    invoke(&mut s, CommandId::Move);
    let bar = s.state.canvas_bar.clone().unwrap();
    assert_eq!(bar.key.as_deref(), Some(SELECTION_BAR_KEY));
    assert!(!bar.resettable && bar.entries.len() == 34);
    let ids: Vec<(&str, bool)> = bar.entries.iter().map(|e| (e.id.as_str(), e.visible)).collect();
    assert_eq!(&ids[..10], &[
        ("transform", true), ("copy", true), ("refine_edge", true), ("fill", true), ("clear", true),
        ("filter", true), ("mask", true), ("divider/0", true), ("invert", true), ("refine", true),
    ]);
    assert!(ids[10..].iter().all(|(_, v)| !*v));
    fn entry<'a>(b: &'a CanvasBarView, id: &str) -> &'a SettingsBarEntry {
        b.entries.iter().find(|e| e.id == id).unwrap()
    }
    assert_eq!(entry(&bar, "quick_mask").item.as_ref().unwrap().icon, Some("selection-brush"));
    assert!(matches!(entry(&bar, "quick_mask").item.as_ref().unwrap().option, ToolOption::Action { checkable: false, .. }));
    assert!(matches!(entry(&bar, "selection_outline").item.as_ref().unwrap().option, ToolOption::Action { checkable: true, .. }));
    assert_eq!(entry(&bar, "mask_hide").item.as_ref().unwrap().icon, Some("mask-hide"));
    assert!(bar.entries.iter().filter_map(|e| e.item.as_ref()).all(|i| i.icon_only));
    assert!(entry(&bar, "from_layer_opacity").item.is_some());
    assert!(entry(&bar, "from_layer_mask").item.is_none());

    invoke(&mut s, CommandId::SaveSelectionLayer);
    invoke(&mut s, CommandId::ReturnToArtwork);
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::Move);
    let layer_id = s.state.layers.iter().find(|l| l.editing).unwrap().id;
    s.dispatch(UiAction::Layer { action: LayerAction::AddMask { id: layer_id, replace: false } }).unwrap();
    invoke(&mut s, CommandId::EditLayerContent);
    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::Move);
    s.frame(1, 1).unwrap();
    let bar = s.state.canvas_bar.clone().unwrap();
    assert!(entry(&bar, "from_layer_mask").item.is_some());
    for (id, expected) in [("mask_reveal", "Replace mask: reveal selection"), ("mask_hide", "Replace mask: hide selection")] {
        let item = entry(&bar, id).item.as_ref().unwrap();
        assert!(matches!(&item.option, ToolOption::Choice { items, .. } if items[0].label.as_ref() == expected));
    }
    for menu_id in ["copy", "adjust", "mask", "refine", "from_layer_opacity", "from_layer_mask", "load_selection", "replace_selection_layer"] {
        let menu = s.canvas_bar_choice_menu(bar.context, menu_id).unwrap_or_else(|| panic!("{menu_id} menu"));
        assert!(!menu.sections.is_empty(), "{menu_id} has sections");
    }
    let load = s.canvas_bar_choice_menu(bar.context, "load_selection").unwrap();
    assert_eq!(load.sections[0][0].sections[0].len(), 5, "all five ways to load a selection");
    let mask_menu = s.canvas_bar_choice_menu(bar.context, "mask").unwrap();
    assert!(mask_menu.sections.iter().flatten().any(|i| i.label.contains("Load Selection")));
    assert!(mask_menu.sections.iter().flatten().any(|i| i.label.contains("Replace Selection Layer")));

    s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: layer_id, value: true } }).unwrap();
    s.frame(2, 2).unwrap();
    let locked = s.state.canvas_bar.clone().unwrap();
    assert!(entry(&locked, "mask").item.as_ref().unwrap().is_enabled(), "Mask stays enabled on locked layers");
    assert!(!entry(&locked, "mask_reveal").item.as_ref().unwrap().is_enabled());
    assert!(!entry(&locked, "mask_hide").item.as_ref().unwrap().is_enabled());
    s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: layer_id, value: false } }).unwrap();

    let measure_bar = |s: &mut UiSession<Recorder>| {
        let b = s.state.canvas_bar.clone().unwrap();
        let m = CanvasBarMeasure {
            context: b.context, label: 0.,
            items: b.items.iter().map(|i| 36. + if i.separated { TOOLBAR_DIVIDER_SIZE + 2. } else { 0. }).collect(),
            completion: vec![36. + TOOLBAR_DIVIDER_SIZE + 2.],
            more: 36., height: 36., gap: 2., padding: 0.,
        };
        let shown = *s.canvas_bar_presentation().unwrap();
        s.dispatch(UiAction::RevealCanvasBar { context: shown.context, hold: shown.hold }).unwrap();
        s.dispatch(UiAction::MeasureCanvasBar { measure: m }).unwrap();
        s.canvas_bar_presentation().unwrap().layout.unwrap()
    };
    let layout = measure_bar(&mut s);
    assert_eq!(layout.add_divider_before, Some(layout.items - 1));
    let (div1, add_act) = s.state.canvas_bar.as_ref().unwrap().add_divider(layout.add_divider_before.unwrap()).unwrap();
    assert_eq!(div1, "divider/1");
    s.dispatch(add_act).unwrap();
    let bar = s.state.canvas_bar.clone().unwrap();
    assert!(bar.resettable && bar.entries.iter().any(|e| e.id == "divider/1"));

    let narrow_bar = {
        s.set_viewport([190., 800.], [190, 800]).unwrap();
        let l = measure_bar(&mut s);
        s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        l
    };
    assert!(narrow_bar.items == 2 && narrow_bar.add_divider_before.is_none());

    let move_top = s.state.canvas_bar.as_ref().unwrap().move_entry(
        s.state.canvas_bar.as_ref().unwrap().entries.iter().filter(|e| e.in_list()).position(|e| e.id == "divider/0").unwrap(), 0,
    ).unwrap();
    s.dispatch(move_top).unwrap();
    let moved = s.state.canvas_bar.as_ref().unwrap();
    assert_eq!(moved.entries[0].id, "divider/0");
    assert!(!moved.items[0].separated, "leading divider does not draw");

    let all_off: Vec<BarEntry> = moved.entries.iter().filter(|e| !e.is_divider()).map(|e| BarEntry { id: e.id.clone(), visible: false }).collect();
    s.dispatch(UiAction::Customize { action: CustomizationAction::SetBarSettings { key: SELECTION_BAR_KEY.into(), entries: all_off } }).unwrap();
    let empty_strip = s.state.canvas_bar.as_ref().unwrap();
    assert!(empty_strip.items.is_empty() && empty_strip.has_drawer() && empty_strip.completion[0].separated);

    s.dispatch(UiAction::Customize { action: CustomizationAction::ResetBarSettings { key: SELECTION_BAR_KEY.into() } }).unwrap();
    assert!(!s.state.canvas_bar.as_ref().unwrap().resettable);
    let rm_only = s.state.canvas_bar.as_ref().unwrap().remove_divider("divider/0").unwrap();
    s.dispatch(rm_only).unwrap();
    assert!(s.state.canvas_bar.as_ref().unwrap().resettable, "removing only divider/0 is not default");
    assert!(!s.state.canvas_bar.as_ref().unwrap().entries.iter().any(|e| e.id == "divider/0"));
    invoke(&mut s, CommandId::UndoWorkspace);
    assert!(!s.state.canvas_bar.as_ref().unwrap().resettable);
    assert!(s.state.canvas_bar.as_ref().unwrap().entries.iter().any(|e| e.id == "divider/0"));
    invoke(&mut s, CommandId::RedoWorkspace);
    assert!(!s.state.canvas_bar.as_ref().unwrap().entries.iter().any(|e| e.id == "divider/0"));

    s.adopt_workspace(
        PreparedWorkspace::new(
            WorkspaceCapture::from_template(&WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap(),
        ).unwrap(),
    ).unwrap();
    assert!(!s.state.canvas_bar.as_ref().unwrap().resettable && s.state.canvas_bar.as_ref().unwrap().entries.iter().any(|e| e.id == "divider/0"));

    let mut custom = vec![
        BarEntry { id: "transform".into(), visible: true },
        BarEntry { id: "divider/1".into(), visible: true },
        BarEntry { id: "divider/2".into(), visible: true },
        BarEntry { id: "fill".into(), visible: true },
        BarEntry { id: "future_command".into(), visible: true },
    ];
    s.dispatch(UiAction::Customize { action: CustomizationAction::SetBarSettings { key: SELECTION_BAR_KEY.into(), entries: custom.clone() } }).unwrap();
    let json = serde_json::to_string(&s.state.workspace.layout).unwrap();
    let roundtrip: DockLayout = serde_json::from_str(&json).unwrap();
    assert_eq!(roundtrip.bar_settings.get(SELECTION_BAR_KEY), Some(&custom));
    let resolved = crate::session::canvas_bar::resolve_selection_bar_entries(Some(&custom));
    assert!(resolved.iter().any(|e| e.id == "divider/1") && resolved.iter().any(|e| e.id == "divider/2"));
    assert!(!resolved.iter().any(|e| e.id == "divider/0" || e.id == "future_command"));
    assert!(!resolved.iter().find(|e| e.id == "clear").unwrap().visible, "missing commands append off");

    let defaults = crate::session::canvas_bar::resolve_selection_bar_entries(None);
    for invalid in [
        Vec::new(),
        vec![BarEntry { id: "future_only".into(), visible: true }],
        vec![BarEntry { id: "divider/0".into(), visible: true }],
    ] {
        assert_eq!(crate::session::canvas_bar::resolve_selection_bar_entries(Some(&invalid)), defaults);
    }
    custom.retain(|e| !e.id.starts_with("divider/"));
    let no_div = crate::session::canvas_bar::resolve_selection_bar_entries(Some(&custom));
    assert!(!no_div.iter().any(|e| is_bar_divider_id(&e.id)));
}
