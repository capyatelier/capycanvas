mod selection_tools_checks {
    use super::*;

    #[test]
    fn choosing_selection_tools_prepares_the_brush_once_until_leaving() {
        for platform in Platform::ALL { for command in [CommandId::Lasso, CommandId::RectangleSelect] {
            let mut s=session(platform);
            assert_eq!(s.engine.backend().contexts.iter().filter(|c| c.next.selection_strokes).count(),0);
            invoke(&mut s,command);
            assert_eq!(s.engine.backend().contexts.iter().filter(|c| c.next.selection_strokes).count(),1,"{platform:?}/{command:?}");
            invoke(&mut s,command);invoke(&mut s,CommandId::SelectionAdd);s.frame(1,1).unwrap();
            invoke(&mut s,if command==CommandId::Lasso {CommandId::RectangleSelect}else{CommandId::Lasso});
            assert_eq!(s.engine.backend().contexts.iter().filter(|c| c.next.selection_strokes).count(),1);
            invoke(&mut s,CommandId::Brush);invoke(&mut s,command);
            assert_eq!(s.engine.backend().contexts.iter().filter(|c| c.next.selection_strokes).count(),2);
            invoke(&mut s,CommandId::SelectAll);
            assert!(s.engine.document().working.selection.is_some());
            invoke(&mut s,CommandId::Brush);invoke(&mut s,command);s.frame(2,2).unwrap();
            assert_eq!(s.engine.backend().contexts.iter().filter(|c| c.next.selection_strokes).count(),2,"an existing selection needs no speculative preparation");
        }}
    }

    #[test]
    fn region_radio_bars_place_whole_pixel_value_under_edges() {
        for platform in Platform::ALL {
        let mut s = session(platform);
        for tool in [CommandId::Fill, CommandId::AutoSelect, CommandId::EncloseFill] {
            invoke(&mut s, tool);
            assert!(!s.state.tool_settings.iter().any(|c| matches!(c.id, "gap_closing" | "expansion")));
            for (id, commands) in [
                ("selection-source", &[CommandId::SelectionReference, CommandId::SelectionVisible, CommandId::SelectionEditing][..]),
                ("close-gaps", &[CommandId::CloseGapsAuto, CommandId::CloseGapsOff][..]),
                ("region-edges", &[CommandId::EdgesLineMiddle, CommandId::EdgesExact, CommandId::EdgesGrowShrink][..]),
            ] {
                let items = s.state.tool_extra.iter().find_map(|option| match option {
                    ToolOption::Choice { id: current, segmented, labeled, columns, beside, items, .. } if *current == id => {
                        assert!(*segmented); assert_eq!(*labeled,beside.is_none()); assert_eq!(*columns,None); Some(items)
                    },
                    _ => None,
                }).unwrap();
                assert_eq!(items.iter().map(|item| item.action.clone()).collect::<Vec<_>>(),
                    commands.iter().map(|command| UiAction::Invoke { command: *command }).collect::<Vec<_>>());
                assert_eq!(items.iter().map(|item|item.icon).collect::<std::collections::HashSet<_>>().len(),items.len());
                for command in commands {
                    invoke(&mut s, *command);
                    for other in commands { assert_eq!(s.command(*other).selected, command == other); }
                    let selected = s.state.tool_extra.iter().find_map(|option| match option {
                        ToolOption::Choice { id: current, items, .. } if *current == id => Some(items.iter().map(|item| item.selected).collect::<Vec<_>>()),
                        _ => None,
                    }).unwrap();
                    assert_eq!(selected, commands.iter().map(|other| command == other).collect::<Vec<_>>());
                    assert_eq!(s.state.tool_settings.iter().any(|c| c.id == "edge_offset"),
                        matches!(s.region_tools.refinement.edges, layer_render::RegionEdges::GrowShrink(_)));
                    let placement=s.state.tool_extra.iter().find_map(|option| match option {
                        ToolOption::Choice { id:"region-edges", beside, .. }=>Some(*beside),_=>None,
                    }).unwrap();
                    assert_eq!(placement,matches!(s.region_tools.refinement.edges,layer_render::RegionEdges::GrowShrink(_)).then_some("edge_offset"));
                }
            }
            let control = s.state.tool_settings.iter().find(|c| c.id == "edge_offset").unwrap().clone();
            assert_eq!(control.group_id,MessageId::TOOL_CONTROL_GROUP_EDGES.key());
            let fill = control.numeric.resolve(5.5, NumericOperation::Format).unwrap().fill;
            for operation in [NumericOperation::Position { position: fill },
                NumericOperation::Scrub { origin: 5., pixels: 2., fine: false }, NumericOperation::Expression { text: "5.5".into() }] {
                let result = control.numeric.resolve(5., operation).unwrap();
                assert_eq!(result.value, 6.);
                s.dispatch(UiAction::SetToolSetting { id: control.id.into(), value: result.value as f32 }).unwrap();
                assert_eq!(s.region_tools.refinement.edges, layer_render::RegionEdges::GrowShrink(6));
            }
        }
        }
    }

    fn send(s: &mut UiSession<Recorder>, phase: PenPhase, p: [f32; 2]) {
        pen_at(s, 1, phase, p);
        s.frame(1, 1).unwrap();
        assert!(s.state.host_error.is_none(), "{:?}", s.state.host_error);
    }
    fn click(s: &mut UiSession<Recorder>, p: [f32; 2]) {
        send(s, PenPhase::Down, p);
        send(s, PenPhase::Up, p);
    }
    fn bounds(s: &UiSession<Recorder>) -> [f32; 4] {
        let selection = s.engine.document().working.selection.as_ref().unwrap();
        let points = selection.contours()[0].iter();
        points.fold(
            [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ],
            |mut b, p| {
                b[0] = b[0].min(p.x);
                b[1] = b[1].min(p.y);
                b[2] = b[2].max(p.x);
                b[3] = b[3].max(p.y);
                b
            },
        )
    }
    #[test]
    fn the_polygonal_lasso_draws_its_line_to_the_hovering_pointer() {
        for kind in [layer_engine::ToolKind::Mouse, layer_engine::ToolKind::Pen] {
            let mut s = session(Platform::Gtk);
            invoke(&mut s, CommandId::PolygonSelect);
            let hover = |s: &mut UiSession<Recorder>, [x, y]: [f32; 2]| {
                let surface_position = on_surface(s, Point { x, y });
                s.cursor_input(Some(PenEvent { tool: kind, surface_position, ..event(s, 1, PenPhase::Hover, 0.) }));
                s.frame(1, 1).unwrap();
            };
            hover(&mut s, [300., 300.]);
            assert!(s.selection_outline().is_empty(), "nothing before the first point");
            click(&mut s, [400., 400.]);
            for place in [[600., 450.], [420., 700.]] {
                hover(&mut s, place);
                let outline = s.selection_outline();
                assert_eq!(outline.len(), 2);
                for (point, [x, y]) in outline.iter().zip([[400., 400.], place]) {
                    assert!((point.x - x).hypot(point.y - y) < 0.01, "{outline:?}");
                }
            }
            assert_eq!(s.layer_interaction.path.len(), 1, "hovering places no point");
        }
    }
    #[test]
    fn geometric_selection_constraints_history_cancel_and_workspace_memory() {
        for platform in Platform::ALL {
            for command in [CommandId::RectangleSelect, CommandId::EllipseSelect] {
                let mut s = session(platform);
                invoke(&mut s, command);
                // Reversed drags work under a transformed camera.
                s.state.camera.zoom = 2.;
                s.state.camera.rotation = 0.4;
                s.sync_camera();
                send(&mut s, PenPhase::Down, [180., 140.]);
                send(&mut s, PenPhase::Move, [60., 40.]);
                assert!(s.engine.document().working.selection.is_none());
                assert!(!s.selection_outline().is_empty());
                send(&mut s, PenPhase::Up, [60., 40.]);
                let b = bounds(&s);
                for (actual, expected) in b.into_iter().zip([60., 40., 180., 140.]) {
                    assert!((actual - expected).abs() < 0.3, "{b:?}");
                }
                let selection = s.engine.document().working.selection.clone();
                invoke(&mut s, CommandId::Undo);
                assert!(s.engine.document().working.selection.is_none());
                invoke(&mut s, CommandId::Redo);
                assert_eq!(s.engine.document().working.selection, selection);
                send(&mut s, PenPhase::Down, [0., 0.]);
                send(&mut s, PenPhase::Cancel, [20., 20.]);
                assert_eq!(s.engine.document().working.selection, selection);
                click(&mut s, [80., 80.]);
                assert_eq!(s.engine.document().working.selection, selection);
                invoke(&mut s, CommandId::SelectionFixedSize);
                for (id, value) in [("selection_width", 80.), ("selection_height", 40.)] {
                    s.dispatch(UiAction::SetToolSetting {
                        id: id.into(),
                        value,
                    })
                    .unwrap();
                }
                assert!(
                    s.dispatch(UiAction::SetToolSetting {
                        id: "selection_width".into(),
                        value: 1.5
                    })
                    .is_err()
                );
                invoke(&mut s, CommandId::SelectionFromCenter);
                click(&mut s, [200., 200.]);
                let b = bounds(&s);
                for (actual, expected) in b.into_iter().zip([160., 180., 240., 220.]) {
                    assert!((actual - expected).abs() < 0.3, "{b:?}");
                }
                let capture = s.capture_workspace().unwrap();
                let saved = serde_json::to_string(&capture).unwrap();
                let mut restored = session(platform);
                restored.restore_editing(s.editing_state()).unwrap();
                restored
                    .adopt_workspace(
                        PreparedWorkspace::new(serde_json::from_str(&saved).unwrap()).unwrap(),
                    )
                    .unwrap();
                invoke(&mut restored, CommandId::Brush);
                assert!(!restored.command(CommandId::Select).selected);
                assert_eq!(restored.command(CommandId::Select).icon, command.icon());
                invoke(&mut restored, CommandId::Select);
                assert!(restored.command(command).selected);
                assert_eq!(restored.command(CommandId::Select).icon, command.icon());
                assert_eq!(restored.selection_tools.options, s.selection_tools.options);
                invoke(&mut s, CommandId::SelectionFixedRatio);
                s.dispatch(UiAction::SetToolSetting {
                    id: "selection_ratio_width".into(),
                    value: 2.,
                })
                .unwrap();
                send(&mut s, PenPhase::Down, [200., 200.]);
                send(&mut s, PenPhase::Up, [230., 240.]);
                let b = bounds(&s);
                assert!(((b[2] - b[0]) / (b[3] - b[1]) - 2.).abs() < 0.02);
                send(&mut s, PenPhase::Down, [200., 200.]);
                s.interaction.modifiers.shift = true;
                send(&mut s, PenPhase::Up, [230., 240.]);
                let b = bounds(&s);
                assert!(((b[2] - b[0]) / (b[3] - b[1]) - 1.).abs() < 0.02);
            }
        }
    }
    #[test]
    fn polygon_selection_points_finish_backspace_blur_and_history() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::PolygonSelect);
        click(&mut s, [20., 20.]);
        click(&mut s, [150., 20.]);
        click(&mut s, [150., 160.]);
        assert!(s.engine.document().working.selection.is_none());
        assert!(s.command(CommandId::CompleteSelection).enabled);
        s.selection_key("backspace").unwrap();
        assert_eq!(s.layer_interaction.path.len(), 2);
        assert!(!s.command(CommandId::CompleteSelection).enabled);
        click(&mut s, [120., 140.]);
        let mut predicted = event(&s, 5, PenPhase::Move, 1.);
        predicted.flags = SampleFlags::PREDICTED;
        s.pen(predicted);
        assert_eq!(s.layer_interaction.path.len(), 3);
        s.selection_key("enter").unwrap();
        s.frame(2, 2).unwrap();
        let selection = s.engine.document().working.selection.clone();
        assert_eq!(selection.as_ref().unwrap().contours()[0].len(), 3);
        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().working.selection.is_none());
        invoke(&mut s, CommandId::Redo);
        assert_eq!(s.engine.document().working.selection, selection);
        click(&mut s, [40., 40.]);
        click(&mut s, [100., 40.]);
        assert!(s.waits_for_painter().is_some(), "closing the window would lose the placed points");
        s.input(UiInput::Blur).unwrap();
        assert!(s.layer_interaction.path.is_empty() && s.waits_for_painter().is_none());
        assert_eq!(s.engine.document().working.selection, selection);
        click(&mut s, [60., 60.]);
        click(&mut s, [200., 60.]);
        click(&mut s, [200., 200.]);
        click(&mut s, [60., 60.]);
        assert!(s.layer_interaction.path.is_empty());
        assert_ne!(s.engine.document().working.selection, selection);
        click(&mut s, [20., 20.]);
        invoke(&mut s, CommandId::Brush);
        assert!(s.layer_interaction.path.is_empty());
    }
    #[test]
    fn polygon_bar_finishes_removes_and_cancels_without_a_keyboard() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::PolygonSelect);
        assert!(s.state.canvas_bar.is_none());
        click(&mut s, [20., 20.]);
        let published = |s: &UiSession<Recorder>, id: CommandId| s.state.commands.iter().find(|c| c.id == id).unwrap().enabled;
        let items = |s: &UiSession<Recorder>| {
            let bar = s.state.canvas_bar.as_ref().expect("polygon bar");
            bar.items.iter().chain(&bar.completion).filter_map(|i| match &i.option {
                ToolOption::Action { state, .. } => Some((state.id, state.enabled)),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let bar = s.state.canvas_bar.clone().unwrap();
        assert_eq!(bar.context.kind, CanvasBarKind::Polygon);
        assert_eq!(bar.placement, CanvasBarPlacement::BottomEdge);
        assert_eq!(items(&s), [
            (CommandId::RemoveSelectionPoint, true),
            (CommandId::CancelSelection, true),
            (CommandId::CompleteSelection, false),
        ]);
        click(&mut s, [150., 20.]);
        click(&mut s, [150., 160.]);
        assert!(items(&s).contains(&(CommandId::CompleteSelection, true)), "construction commands follow the path live");
        assert!(published(&s, CommandId::CompleteSelection), "Tool Options shows Finish once three points exist");
        let first_controls = s.test_controls();
        let edit = |command| first_controls.wrap_action(ControlSurface::CanvasBar, UiAction::Invoke { command }).unwrap();
        s.dispatch(edit(CommandId::RemoveSelectionPoint)).unwrap();
        assert_eq!(s.layer_interaction.path.len(), 2);
        assert!(!published(&s, CommandId::CompleteSelection));
        click(&mut s, [120., 140.]);
        let finish_bar = s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::CompleteSelection }).unwrap();
        s.dispatch(finish_bar).unwrap();
        s.frame(2, 2).unwrap();
        assert_eq!(s.engine.document().working.selection.as_ref().unwrap().contours()[0].len(), 3);
        assert!(s.state.canvas_bar.is_none() || s.state.canvas_bar.as_ref().unwrap().context.kind != CanvasBarKind::Polygon);
        click(&mut s, [40., 40.]);
        s.dispatch(edit(CommandId::CancelSelection)).unwrap();
        assert_eq!(s.layer_interaction.path.len(), 1, "the finished polygon's bar is stale");
        let live_cancel = s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::CancelSelection }).unwrap();
        s.dispatch(live_cancel).unwrap();
        assert!(s.layer_interaction.path.is_empty());
    }
    #[test]
    fn undo_waits_for_a_completed_selection_contact_to_publish() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            invoke(&mut s, CommandId::RectangleSelect);
            send(&mut s, PenPhase::Down, [20., 20.]);
            send(&mut s, PenPhase::Up, [80., 80.]);
            let rectangle = s.engine.document().working.selection.clone();
            invoke(&mut s, CommandId::SelectionSubtract);
            send(&mut s, PenPhase::Down, [40., 40.]);
            send(&mut s, PenPhase::Up, [60., 60.]);
            let request = s.renderer_mut().region_requests.last().unwrap().clone();
            invoke(&mut s, CommandId::Undo);
            assert_eq!(s.engine.document().working.selection, rectangle);
            let pixels = std::sync::Arc::new(
                layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0xff0000ff]).unwrap(),
            );
            let subtracted = Some(layer_core::Selection::pixels(pixels.clone()));
            s.renderer_mut().region_reply = Some(layer_render::RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
                tonal_sample: None, placement: layer_core::Affine::IDENTITY,
                request_id: request.request_id, pixels,
            });
            s.frame(2, 2).unwrap();
            s.frame(3, 3).unwrap();
            assert_eq!(s.engine.document().working.selection, rectangle);
            invoke(&mut s, CommandId::Redo);
            assert_eq!(s.engine.document().working.selection, subtracted);
            invoke(&mut s, CommandId::Undo);
            invoke(&mut s, CommandId::Undo);
            assert!(s.engine.document().working.selection.is_none());
        }
    }
    #[test]
    fn global_color_selection_uses_sources_and_rejects_stale_results() {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::ColorSelect);
        assert_eq!(s.state.tool_set.subtools.len(), 8);
        assert!(!s.state.tool_settings.iter().any(|c| c.id == "gap_closing"));
        s.region_tools.refinement.close_gaps = true;
        for command in [
            CommandId::SelectionVisible,
            CommandId::SelectionEditing,
            CommandId::SelectionReference,
        ] {
            if command == CommandId::SelectionReference {
                layer(&mut s, LayerAction::ReferenceSelection);
            }
            invoke(&mut s, command);
            click(&mut s, [40., 60.]);
            let request = s.renderer_mut().region_requests.last().unwrap().clone();
            assert!(!request.contiguous);
            assert!(!request.refinement.close_gaps);
            assert!(s.command(command).selected);
            invoke(&mut s, CommandId::Lasso);
            s.renderer_mut().region_reply = Some(layer_render::RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
                tonal_sample: None,
                placement: layer_core::Affine::IDENTITY,
                request_id: request.request_id,
                pixels: std::sync::Arc::new(
                    layer_core::SelectionPixels::new([8, 1], [0, 0, 8, 1], vec![0x44444444])
                        .unwrap(),
                ),
            });
            s.frame(4, 4).unwrap();
            assert!(s.engine.document().working.selection.is_none());
            invoke(&mut s, CommandId::ColorSelect);
        }
        invoke(&mut s, CommandId::AutoSelect);
        click(&mut s, [40., 60.]);
        assert!(s.renderer_mut().region_requests.last().unwrap().contiguous);
        assert!(s.renderer_mut().region_requests.last().unwrap().refinement.close_gaps);
    }
    #[test]
    fn path_drag_samples_do_not_republish_the_document() {
        for command in [CommandId::Lasso, CommandId::RectangleSelect] {
            let mut s = session(Platform::Gtk);
            invoke(&mut s, command);
            s.frame(1, 1).unwrap();
            s.pen(event(&s, 1, PenPhase::Down, 1.));
            s.frame(2, 2).unwrap();
            for sequence in 2..6 {
                let mut sample = event(&s, sequence, PenPhase::Move, 1.);
                sample.surface_position.y += sequence as f32 * 20.;
                s.pen(sample);
                let change = s.frame(sequence * 10, sequence * 10).unwrap();
                assert_eq!(change.regions & regions::DOCUMENT, 0, "{command:?} sample {sequence}");
            }
            let mut up = event(&s, 6, PenPhase::Up, 1.);
            up.surface_position.y += 120.;
            s.pen(up);
            let change = s.frame(100, 100).unwrap();
            assert_ne!(change.regions & regions::DOCUMENT, 0, "{command:?} publishes its selection");
            assert!(s.engine.document().working.selection.is_some(), "{command:?}");
        }
    }
    #[test]
    fn sampling_sources_require_a_selection_tool() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            for command in [CommandId::SelectionVisible, CommandId::SelectionEditing, CommandId::SelectionReference] {
                assert!(!s.command(command).enabled);
            }
            invoke(&mut s, CommandId::ColorSelect);
            for command in [CommandId::SelectionVisible, CommandId::SelectionEditing, CommandId::SelectionReference] {
                assert!(s.command(command).enabled);
                invoke(&mut s, command);
                assert!(s.command(command).selected);
            }
        }
    }
    #[test]
    fn selection_defaults_and_tools_follow_platform_rollout() {
        for platform in Platform::ALL {
            let layout = WorkspacePreset::Painter.layout(platform);
            assert!(layout.header.entries().any(|e| e.item
                == HeaderItem::Tool {
                    control: ToolbarControl::Command {
                        command: CommandId::Select
                    }
                }));
            assert!(CommandId::TonalSelect.available_on(platform));
            for preset in WorkspacePreset::ALL {
                let layout = preset.layout(platform);
                assert!(!layout.panels.iter().flat_map(|p| p.tiles()).any(|t| t.control
                    == ToolbarControl::Command { command: CommandId::TonalSelect }), "{platform:?} {}", preset.name());
            }
            let photo = WorkspacePreset::Photographer.layout(platform);
            for command in [
                CommandId::RectangleSelect,
                CommandId::EllipseSelect,
                CommandId::PolygonSelect,
                CommandId::ColorSelect,
            ] {
                assert!(command.available_on(platform));
                assert!(photo
                    .panel(Panel::Toolbar)
                    .unwrap()
                    .tiles()
                    .iter()
                    .any(|t| match t.control {
                        ToolbarControl::Command { command: id } => id == command,
                        ToolbarControl::ToolSlot { slot } => slot.variants().iter().any(|variant| variant.command() == command),
                        _ => false,
                    }));
            }
        }
    }
    #[test]
    fn all_selection_tools_share_options_with_atomic_history_and_persistence() {
        use std::sync::Arc;
        for tool in SelectionTool::ALL.into_iter().filter(|t| !matches!(t, SelectionTool::Brush | SelectionTool::Tonal)) {
            let mut s = session(Platform::Gtk);
            invoke(&mut s, tool.command());
            for command in [
                CommandId::SelectionNew,
                CommandId::SelectionAdd,
                CommandId::SelectionSubtract,
                CommandId::SelectionIntersect,
                CommandId::SelectionAntialias,
            ] {
                assert!(
                    s.state.tool_actions.iter().any(|a| a.command == command),
                    "{tool:?}"
                );
            }
            assert!(
                s.state
                    .tool_settings
                    .iter()
                    .any(|c| c.id == "selection_feather")
            );
            assert_eq!(
                s.state.tool_extra.iter().any(|option| matches!(option, ToolOption::Choice { id: "close-gaps", .. })),
                tool == SelectionTool::Wand
            );
            invoke(&mut s, CommandId::SelectAll);
            let original = s.engine.document().working.selection.clone();
            invoke(&mut s, CommandId::SelectionAdd);
            invoke(&mut s, CommandId::SelectionAntialias);
            assert!(!s.command(CommandId::SelectionAntialias).selected);
            assert!(!s.state.tool_settings.iter().any(|c| c.id == "smoothing"));
            s.dispatch(UiAction::SetToolSetting {
                id: "selection_feather".into(),
                value: 8.,
            })
            .unwrap();
            for value in [-1., 101., f32::NAN, f32::INFINITY] {
                assert!(
                    s.dispatch(UiAction::SetToolSetting {
                        id: "selection_feather".into(),
                        value
                    })
                    .is_err()
                );
            }
            assert_eq!(s.selection_tools.options.feather, 8.);
            match tool {
                SelectionTool::Polygon => {
                    for p in [[20., 20.], [80., 20.], [80., 80.]] {
                        click(&mut s, p);
                    }
                    invoke(&mut s, CommandId::CompleteSelection);
                    s.frame(1, 1).unwrap();
                }
                SelectionTool::Lasso => {
                    send(&mut s, PenPhase::Down, [20., 20.]);
                    send(&mut s, PenPhase::Move, [80., 20.]);
                    send(&mut s, PenPhase::Up, [80., 80.]);
                }
                SelectionTool::Rectangle | SelectionTool::Ellipse => {
                    send(&mut s, PenPhase::Down, [20., 20.]);
                    send(&mut s, PenPhase::Up, [80., 80.]);
                }
                _ => click(&mut s, [40., 40.]),
            }
            let request = s.renderer_mut().region_requests.last().unwrap().clone();
            let options = request.selection.as_ref().unwrap();
            assert_eq!(options.mode, SelectionMode::Add);
            assert_eq!(options.feather, 8.);
            assert!(!options.antialias);
            assert_eq!(options.previous.as_deref(), original.as_ref());
            assert_eq!(
                s.engine.document().working.selection,
                original,
                "no partial history entry"
            );
            s.renderer_mut().region_reply = Some(layer_render::RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
                tonal_sample: None,
                placement: layer_core::Affine::IDENTITY,
                request_id: request.request_id,
                pixels: Arc::new(
                    layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0xff804020])
                        .unwrap(),
                ),
            });
            s.frame(1, 1).unwrap();
            let result = s.engine.document().working.selection.clone();
            assert_ne!(result, original);
            invoke(&mut s, CommandId::Undo);
            assert_eq!(s.engine.document().working.selection, original);
            invoke(&mut s, CommandId::Redo);
            assert_eq!(s.engine.document().working.selection, result);
            let working = s.editing_state();
            let restored: EditingState =
                serde_json::from_str(&serde_json::to_string(&working).unwrap()).unwrap();
            assert_eq!(restored.selection, s.selection_tools.options);
        }
    }
    #[test]
    fn selection_options_defaults_stale_results_and_polygon_angle_constraint() {
        let old: SelectionOptions=serde_json::from_str(r#"{"tool":"rectangle","constraint":"free","from_center":false,"ratio":[1,1],"size":[256,256]}"#).unwrap();
        assert_eq!(old.mode, SelectionMode::New);
        assert!(old.antialias);
        assert_eq!(old.feather, 0.);
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::PolygonSelect);
        invoke(&mut s, CommandId::SelectionConstrainAngles);
        click(&mut s, [20., 20.]);
        click(&mut s, [160., 24.]);
        assert!((s.layer_interaction.path[1].y - 20.).abs() < 0.001);
        click(&mut s, [162., 50.]);
        assert!((s.layer_interaction.path[2].x - s.layer_interaction.path[1].x).abs() < 0.001);
        click(&mut s, [20., 20.]);
        assert!(
            s.layer_interaction.path.is_empty(),
            "first vertex closes even when the closing edge is not at 45 degrees"
        );
        assert!(s.engine.document().working.selection.is_some());
        invoke(&mut s, CommandId::Deselect);
        invoke(&mut s, CommandId::RectangleSelect);
        invoke(&mut s, CommandId::SelectionAdd);
        send(&mut s, PenPhase::Down, [20., 20.]);
        send(&mut s, PenPhase::Up, [80., 80.]);
        let id = s.renderer_mut().region_requests.last().unwrap().request_id;
        invoke(&mut s, CommandId::SelectionSubtract);
        s.renderer_mut().region_reply = Some(layer_render::RegionResult { next: None, translucent_seed: false, colour_on_solid: false, gaps: None, underfill: None,
                tonal_sample: None,
                placement: layer_core::Affine::IDENTITY,
            request_id: id,
            pixels: std::sync::Arc::new(
                layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0xffffffff]).unwrap(),
            ),
        });
        s.frame(1, 1).unwrap();
        assert!(s.engine.document().working.selection.is_none());
    }
    #[test]
    fn selection_modifier_input_publishes_commands_after_saved_mask_reselect() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            invoke(&mut s, CommandId::SelectAll);
            invoke(&mut s, CommandId::SaveSelectionLayer);
            let id = s.engine.document().scene().order().iter().copied().find(|id|
                matches!(s.engine.document().scene().source_target(*id), Some(layer_core::authored::SourceTarget::Selection(_)))).unwrap();
            invoke(&mut s, CommandId::ClearSelectionMask);
            invoke(&mut s, CommandId::ReturnToArtwork);
            s.dispatch(UiAction::Selection { action: SelectionAction::LoadLayer {
                id: occurrence_token(id), mode: SelectionMode::New, inverted: false,
            } }).unwrap();
            for command in [CommandId::Deselect, CommandId::Reselect, CommandId::Deselect,
                CommandId::RectangleSelect, CommandId::SelectionNew] { invoke(&mut s, command); }
            let document = s.engine.document().clone();
            for (name, shift, alt, expected) in [
                ("Shift", true, false, CommandId::SelectionAdd),
                ("Alt", false, true, CommandId::SelectionSubtract),
                ("Shift", true, true, CommandId::SelectionIntersect),
            ] {
                for blur in [false, true] {
                    let pressed = s.input(UiInput::Key { latin: None, key: name.into(), pressed: true, repeat: false,
                        modifiers: Modifiers { shift, alt, ..Default::default() }, editing: false, divider: None }).unwrap();
                    assert!(s.command(expected).selected, "{platform:?}/{name}/{alt}");
                    let selected: Vec<_> = s.state.commands.iter().filter(|command| command.selected && matches!(command.id,
                        CommandId::SelectionNew | CommandId::SelectionAdd | CommandId::SelectionSubtract | CommandId::SelectionIntersect))
                        .map(|command| command.id).collect();
                    assert_eq!(selected, [expected], "{platform:?}/{name}/{alt}: key down publishes selection mode");
                    assert_ne!(pressed.change.regions & regions::COMMANDS, 0);
                    let released = s.input(if blur { UiInput::Blur } else { UiInput::Key {
                        latin: None,
                        key: name.into(), pressed: false, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None,
                    } }).unwrap();
                    assert!(s.command(CommandId::SelectionNew).selected);
                    let selected: Vec<_> = s.state.commands.iter().filter(|command| command.selected && matches!(command.id,
                        CommandId::SelectionNew | CommandId::SelectionAdd | CommandId::SelectionSubtract | CommandId::SelectionIntersect))
                        .map(|command| command.id).collect();
                    assert_eq!(selected, [CommandId::SelectionNew], "{platform:?}/{name}/{alt}/{blur}: release publishes configured mode");
                    assert_ne!(released.change.regions & regions::COMMANDS, 0);
                    assert_eq!(s.engine.document(), &document);
                }
            }
        }
    }

    #[test]
    fn selection_modifier_publication_survives_shortcut_capture() {
        for platform in Platform::ALL {
            let mut s = session(platform);
            invoke(&mut s, CommandId::RectangleSelect);
            invoke(&mut s, CommandId::KeyboardShortcuts);
            preference(&mut s, PreferenceAction::AddModifierKey);
            let document = s.engine.document().clone();
            let reply = s.input(UiInput::Key { latin: None, key: "Shift".into(), pressed: true, repeat: false,
                modifiers: Modifiers { shift: true, ..Default::default() }, editing: false, divider: None }).unwrap();
            assert!(reply.handled);
            assert!(s.preferences().unwrap().capture.unwrap().chord.is_some());
            assert_ne!(reply.change.regions & regions::SETTINGS, 0);
            assert!(s.command(CommandId::SelectionAdd).selected);
            assert!(s.state.commands.iter().find(|command| command.id == CommandId::SelectionAdd).unwrap().selected);
            assert_ne!(reply.change.regions & regions::COMMANDS, 0, "{platform:?}: recording a modifier preserves command publication");
            assert_eq!(s.engine.document(), &document);
        }
    }

    #[test]
    fn held_selection_modifiers_latch_per_contact_and_preserve_configured_mode() {
        for (shift, alt, expected) in [(true,false,SelectionMode::Add),(false,true,SelectionMode::Subtract),(true,true,SelectionMode::Intersect)] {
            for tool in [CommandId::RectangleSelect, CommandId::EllipseSelect, CommandId::Lasso] {
                let mut s = session(Platform::Gtk);
                invoke(&mut s, tool);
                s.interaction.modifiers.shift = shift; s.interaction.modifiers.alt = alt;
                assert_eq!(s.effective_selection_mode(), expected);
                send(&mut s, PenPhase::Down, [20.,20.]);
                s.interaction.modifiers = Default::default();
                send(&mut s, PenPhase::Move, [80.,20.]);
                send(&mut s, PenPhase::Up, [80.,60.]);
                let request = s.renderer_mut().region_requests.last().unwrap();
                assert_eq!(request.selection.as_ref().unwrap().mode, expected);
                assert_eq!(s.selection_tools.options.mode, SelectionMode::New);
                assert_eq!(s.effective_selection_mode(), SelectionMode::New);
            }
        }
        let mut s = session(Platform::Gtk);
        invoke(&mut s, CommandId::SelectionBrush);
        s.interaction.modifiers.alt = true;
        assert_eq!(s.effective_selection_mode(), SelectionMode::Subtract);
        s.interaction.modifiers = Default::default();
        assert_eq!(s.effective_selection_mode(), SelectionMode::Add);
    }

    #[test]
    fn missing_references_offer_the_nearest_layer_above_in_one_step() {
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        let top = s.engine.document().working.occurrence.unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        let ink = s.engine.document().working.occurrence.unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Rename { id: occurrence_token(ink), name: "Fine ink".into() } }).unwrap();
        s.dispatch(UiAction::SelectLayer { id: occurrence_token(top) }).unwrap();
        invoke(&mut s, CommandId::AutoSelect);
        invoke(&mut s, CommandId::SelectionReference);
        send(&mut s, PenPhase::Down, [48., 72.]);
        let mut up = event(&s, 1, PenPhase::Up, 1.);
        let m = s.state.camera.document_to_surface();
        up.surface_position = Point { x: m[0] * 48. + m[2] * 72. + m[4], y: m[1] * 48. + m[3] * 72. + m[5] };
        s.pen(up);
        let change = s.frame(2, 2).unwrap();
        assert!(s.renderer_mut().region_requests.is_empty());
        assert_ne!(change.regions & regions::HOST, 0);
        let notice = s.state.notice.clone().expect("a nearby reference offer");
        assert_eq!(notice.text, "This tool samples reference layers, and none is marked");
        assert_eq!(notice.actions[0].label, "Use Fine ink as Reference");
        assert!(s.command(CommandId::UseReferenceBelow).enabled);

        assert!(s.dispatch(UiAction::Notice { id: notice.id + 1, accept: true, action: None }).is_err());
        let before = s.engine.document().clone();
        let change = s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: None }).unwrap();
        assert_ne!(change.regions & regions::HOST, 0);
        assert_eq!(s.state.notice, None);
        assert_eq!(s.engine.document().scene().references(), [ink].into());
        assert_eq!(s.engine.document().working.occurrence.unwrap(), top);
        assert!(s.command(CommandId::UseReferenceBelow).enabled, "retouching still offers the layer below");
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.document().scene().references(), before.scene().references());
        assert!(s.engine.document().scene().occurrence(top).is_some());
        invoke(&mut s, CommandId::Redo);
        assert_eq!(s.engine.document().scene().references(), [ink].into());

        click(&mut s, [48., 72.]);
        assert_eq!(s.state.notice, None);
        assert_eq!(s.renderer_mut().region_requests.len(), 1, "the wand now samples the reference");
    }

    #[test]
    fn use_reference_below_needs_a_visible_paint_layer_below() {
        let mut s = session(Platform::Gtk);
        assert_eq!(
            s.command_disabled_reason(CommandId::UseReferenceBelow).as_deref(),
            Some("No visible photo or paint layer below")
        );
        invoke(&mut s, CommandId::AutoSelect);
        invoke(&mut s, CommandId::SelectionReference);
        click(&mut s, [48., 72.]);
        let notice = s.state.notice.clone().unwrap();
        assert!(notice.actions.is_empty(), "nothing below to offer");
        assert_eq!(notice.text, "This tool samples reference layers. Mark one in the Layers panel first.");
        s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Visibility { id: 1, value: false } }).unwrap();
        assert!(!s.command(CommandId::UseReferenceBelow).enabled, "a hidden layer is not offered");
        s.dispatch(UiAction::Layer { action: LayerAction::Visibility { id: 1, value: true } }).unwrap();
        let menu = s.application_menu(ApplicationMenu::Layer);
        let settings = menu
            .sections
            .iter()
            .flatten()
            .find(|i| i.label == "Layer Settings")
            .unwrap();
        let item = settings
            .sections
            .iter()
            .flatten()
            .find(|i| i.action.as_ref().map(UiAction::unscoped) == Some(&UiAction::Invoke { command: CommandId::UseReferenceBelow }))
            .expect("Layer Settings offers the command");
        assert!(item.enabled);
        assert!(
            s.command_catalog().iter().any(|d| d.id == "command.use_reference_below" && d.enabled),
            "command search offers the command"
        );
    }

    #[test]
    fn polygon_selection_accepts_eraser_end_corner_and_closes() {
        let mut s = session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        s.state.settings.eraser_end = crate::EraserEnd { tool: Some(CommandId::Eraser), erase: true };
        s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Selection { kind: SelectionTool::Polygon } }).unwrap();
        let mut seq = 1u64;
        let mut tap = |s: &mut UiSession<Recorder>, tool: layer_engine::ToolKind, pos: [f32; 2]| {
            for phase in [PenPhase::Down, PenPhase::Up] {
                let mut e = event(s, seq, phase, 0.8);
                seq += 1;
                e.tool = tool;
                e.surface_position = Point { x: pos[0], y: pos[1] };
                s.pen(e);
            }
        };
        tap(&mut s, layer_engine::ToolKind::Pen, [40., 40.]);
        assert!(!s.holding_input() && s.layer_interaction.path.len() == 1);
        tap(&mut s, layer_engine::ToolKind::Eraser, [140., 40.]);
        assert!(!s.holding_input() && s.layer_interaction.path.len() == 2, "eraser end corner must not block polygon");
        tap(&mut s, layer_engine::ToolKind::Pen, [140., 140.]);
        assert!(!s.holding_input() && s.layer_interaction.path.len() == 3, "tip corner after eraser end must not queue");
        tap(&mut s, layer_engine::ToolKind::Pen, [40., 40.]);
        s.frame(10_000_000, 10_000_000).unwrap();
        assert!(!s.holding_input() && s.layer_interaction.path.is_empty());
        assert!(s.engine.document().working.selection.is_some(), "polygon closed cleanly into selection");
    }

    #[test]
    fn captured_polygon_eraser_end_corner_delivers_after_color_contact_release() {
        let mut s = session(Platform::Gtk);
        s.frame(1, 1).unwrap();
        s.state.settings.eraser_end = crate::EraserEnd { tool: Some(CommandId::Eraser), erase: true };
        s.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Selection { kind: SelectionTool::Polygon } }).unwrap();
        let mut seq = 1u64;
        let mut tap = |s: &mut UiSession<Recorder>, tool: layer_engine::ToolKind, pos: [f32; 2]| {
            for phase in [PenPhase::Down, PenPhase::Up] {
                let mut e = event(s, seq, phase, 0.8);
                seq += 1;
                e.tool = tool;
                e.surface_position = Point { x: pos[0], y: pos[1] };
                s.pen(e);
            }
        };
        tap(&mut s, layer_engine::ToolKind::Pen, [40., 40.]);
        assert!(!s.holding_input() && s.layer_interaction.path.len() == 1);
        s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
        tap(&mut s, layer_engine::ToolKind::Eraser, [140., 40.]);
        s.dispatch(UiAction::ColorContact { phase: ContactPhase::Up }).unwrap();
        tap(&mut s, layer_engine::ToolKind::Pen, [140., 140.]);
        tap(&mut s, layer_engine::ToolKind::Pen, [40., 40.]);
        s.frame(10_000_000, 10_000_000).unwrap();
        assert!(!s.holding_input() && s.layer_interaction.path.is_empty(), "captured eraser-end corner must not stay held");
        assert!(s.engine.document().working.selection.is_some(), "polygon closed cleanly into selection");
    }
}
