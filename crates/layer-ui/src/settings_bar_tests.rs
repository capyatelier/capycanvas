#[test]
fn bar_settings_omits_empty_storage_reads_leniently_and_preserves_unknown_keys() {
    let default_layout = DockLayout::default();
    let encoded = serde_json::to_value(&default_layout).unwrap();
    assert!(encoded.get("bar_settings").is_none());

    let mut raw = encoded;
    raw["bar_settings"] = serde_json::json!({
        "fill": [
            {"id": "tolerance", "visible": false},
            {"id": "future_item", "visible": true},
            {"id": "tolerance", "visible": true},
            {"bad": 123},
            {"id": "opacity", "visible": true}
        ],
        "filter/gaussian_blur": [{"id": "radius", "visible": true}],
        "future_tool": [{"id": "x", "visible": false}],
        "not_a_list": 42
    });
    let mut restored: DockLayout = serde_json::from_value(raw).unwrap();
    restored.retain_admitted();
    restored.validate().unwrap();
    assert_eq!(restored.bar_settings["fill"].len(), 4);
    assert!(restored.bar_settings.contains_key("filter/gaussian_blur"));
    assert!(restored.bar_settings.contains_key("future_tool"));
    assert!(!restored.bar_settings.contains_key("not_a_list"));

    let resolved = resolve_bar_entries(
        restored.bar_settings.get("fill").map(Vec::as_slice),
        &[("selection-source", true), ("tolerance", true), ("opacity", false)],
    );
    assert_eq!(
        resolved,
        vec![
            BarEntry { id: "tolerance".into(), visible: false },
            BarEntry { id: "opacity".into(), visible: true },
            BarEntry { id: "selection-source".into(), visible: true },
        ]
    );

    let all_off = resolve_bar_entries(
        Some(&[BarEntry { id: "opacity".into(), visible: false }, BarEntry { id: "grain_depth".into(), visible: false }]),
        &[("opacity", true), ("grain_depth", false)],
    );
    assert!(all_off.iter().all(|entry| !entry.visible));
    assert!(is_settings_bar_key("filter/gaussian_blur"));
    assert!(!is_settings_bar_key("filter/"));
    assert!(!is_settings_bar_key("unknown_tool"));
}

#[test]
fn settings_bar_items_shares_ruler_and_gradient_keys_and_preserves_inactive_outline_width() {
    let mut s = session(Platform::Gtk);
    for kind in [RulerKind::Straight, RulerKind::Parallel, RulerKind::Radial] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind } } }).unwrap();
        let (key, entries) = s.state.settings_bar_items().expect("ruler settings");
        assert_eq!(key, "ruler");
        let visible: Vec<_> = entries.iter().filter(|e| e.visible).map(|e| e.id.as_str()).collect();
        assert_eq!(visible, vec!["show_rulers", "snap_rulers", "delete_ruler"]);
    }
    for shape in [layer_core::GradientShape::Linear, layer_core::GradientShape::Radial, layer_core::GradientShape::Reflected] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape } } }).unwrap();
        let (key, entries) = s.state.settings_bar_items().expect("gradient settings");
        assert_eq!(key, "gradient");
        let visible: Vec<_> = entries.iter().filter(|e| e.visible).map(|e| e.id.as_str()).collect();
        assert_eq!(visible, vec!["gradient", "gradient-reverse", "opacity"]);
        let reverse = entries.iter().find(|e| e.id == "gradient-reverse").and_then(|e| e.item.as_ref()).expect("reverse");
        assert!(reverse.icon_only);
        assert_eq!(reverse.icon, Some("swap-sides"));
        assert!(reverse.dropdown().is_none());
        let panel_grad = s.state.tool_extra.iter().find_map(|o| match o {
            ToolOption::Gradient(c) => c.gradient.as_ref(),
            _ => None,
        }).expect("gradient tool option");
        assert_eq!(panel_grad.reverse_item(true).icon, "flip-horizontal");
    }

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline } } }).unwrap();
    let custom = vec![
        BarEntry { id: "figure_corner_radius".into(), visible: true },
        BarEntry { id: "size".into(), visible: false },
        BarEntry { id: "figure-mode".into(), visible: true },
        BarEntry { id: "opacity".into(), visible: true },
    ];
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings { key: "figure/rectangle".into(), entries: custom },
    }).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Fill } } }).unwrap();
    let (key, filled) = s.state.settings_bar_items().expect("filled rectangle");
    assert_eq!(key, "figure/rectangle");
    assert_eq!(filled.iter().map(|e| (e.id.as_str(), e.visible, e.item.is_some())).collect::<Vec<_>>(), vec![
        ("figure_corner_radius", true, true),
        ("size", false, false),
        ("figure-mode", true, true),
        ("opacity", true, true),
    ]);
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline } } }).unwrap();
    let (_, outlined) = s.state.settings_bar_items().expect("outlined rectangle");
    assert_eq!(outlined.iter().map(|e| (e.id.as_str(), e.visible, e.item.is_some())).collect::<Vec<_>>(), vec![
        ("figure_corner_radius", true, true),
        ("size", false, true),
        ("figure-mode", true, true),
        ("opacity", true, true),
    ]);

    invoke(&mut s, CommandId::Fill);
    let (key, fill_entries) = s.state.settings_bar_items().expect("fill");
    assert_eq!(key, "fill");
    let visible: Vec<_> = fill_entries.iter().filter(|e| e.visible).map(|e| e.id.as_str()).collect();
    assert_eq!(visible, vec!["selection-source", "close-gaps", "tolerance"]);
    let edge_offset = fill_entries.iter().find(|e| e.id == "edge_offset").unwrap();
    assert!(edge_offset.item.is_none());

    invoke(&mut s, CommandId::NewVectorLayer);
    invoke(&mut s, CommandId::Eraser);
    let (key, ve) = s.state.settings_bar_items().expect("vector eraser");
    assert_eq!(key, "vector_eraser");
    assert_eq!(ve.len(), 1);
    assert!(ve[0].visible && ve[0].item.is_some());
}

#[test]
fn bar_settings_edits_commit_as_one_workspace_undo_step_and_round_trip() {
    let mut s = session(Platform::Gtk);
    let entries = vec![
        BarEntry { id: "tolerance".into(), visible: true },
        BarEntry { id: "selection-source".into(), visible: false },
    ];
    let change = s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings { key: "fill".into(), entries: entries.clone() },
    }).unwrap();
    assert_ne!(change.regions & regions::LAYOUT, 0);
    assert_eq!(s.state.workspace.layout.bar_settings.get("fill"), Some(&entries));
    let last_change = |s: &UiSession<Recorder>| {
        s.workspace_history.snapshot().capture(&s.state.workspace).head.current.description
    };
    assert_eq!(last_change(&s), LayoutChange::CanvasBar);

    let durable = crate::durable_layout(&s.state.workspace.layout);
    let reloaded: DockLayout = serde_json::from_str(&serde_json::to_string(&durable).unwrap()).unwrap();
    assert_eq!(reloaded.bar_settings.get("fill"), Some(&entries));

    invoke(&mut s, CommandId::UndoWorkspace);
    assert!(!s.state.workspace.layout.bar_settings.contains_key("fill"));
    invoke(&mut s, CommandId::RedoWorkspace);
    assert_eq!(s.state.workspace.layout.bar_settings.get("fill"), Some(&entries));

    s.dispatch(UiAction::Customize {
        action: CustomizationAction::ResetBarSettings { key: "fill".into() },
    }).unwrap();
    assert!(!s.state.workspace.layout.bar_settings.contains_key("fill"));
    assert_eq!(last_change(&s), LayoutChange::CanvasBar);
    invoke(&mut s, CommandId::UndoWorkspace);
    assert_eq!(s.state.workspace.layout.bar_settings.get("fill"), Some(&entries));
}

fn sketch_session() -> UiSession<Recorder> {
    let mut s = session(Platform::Gtk);
    s.set_viewport([1400., 900.], [1400, 900]).unwrap();
    s.adopt_workspace(
        PreparedWorkspace::new(
            WorkspaceCapture::from_template(&WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap(),
        ).unwrap(),
    ).unwrap();
    s.frame(0, 0).unwrap();
    s
}

fn admit_settings_bar(s: &mut UiSession<Recorder>, item_w: f32) -> CanvasBarMeasure {
    let bar = s.state.settings_bar.as_ref().expect("settings bar").clone();
    let measure = CanvasBarMeasure {
        context: bar.context,
        label: 0.,
        items: vec![item_w; bar.items.len()],
        completion: vec![36.; bar.completion.len()],
        more: 36.,
        height: 36.,
        gap: 2.,
        padding: 0.,
    };
    s.dispatch(UiAction::MeasureCanvasBar { measure: measure.clone() }).unwrap();
    if let Some(p) = s.settings_bar_presentation().copied()
        && p.layout.is_none()
        && p.hold.is_multiple_of(2)
    {
        s.dispatch(UiAction::RevealCanvasBar { context: p.context, hold: p.hold }).unwrap();
    }
    measure
}

#[test]
fn settings_bar_slot_policy_zen_view_switch_guide_and_polygon_stacking() {
    let mut paint = session(Platform::Gtk);
    paint.set_viewport([1400., 900.], [1400, 900]).unwrap();
    invoke(&mut paint, CommandId::Fill);
    assert!(paint.state.settings_bar.is_none());

    let mut s = sketch_session();
    invoke(&mut s, CommandId::Fill);
    assert!(s.state.settings_bar.is_some());
    admit_settings_bar(&mut s, 96.);
    assert!(s.settings_bar_presentation().and_then(|p| p.layout).is_some());

    invoke(&mut s, CommandId::ShowCanvasActionBar);
    assert!(!s.state.workspace.layout.canvas_bar);
    assert!(s.state.settings_bar.is_some());
    invoke(&mut s, CommandId::ShowCanvasActionBar);

    invoke(&mut s, CommandId::ZenMode);
    assert!(s.state.workspace.zen_mode);
    assert!(s.state.settings_bar.is_none());
    invoke(&mut s, CommandId::ZenMode);
    assert!(s.state.settings_bar.is_some());

    invoke(&mut s, CommandId::Lasso);
    assert!(s.state.settings_bar.is_none());

    invoke(&mut s, CommandId::Ruler);
    assert!(s.state.settings_bar.is_some());
    guide_pen(&mut s, 1, PenPhase::Down, [200., 400.]);
    guide_pen(&mut s, 2, PenPhase::Move, [300., 450.]);
    guide_pen(&mut s, 3, PenPhase::Up, [400., 500.]);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Guide));
    assert!(s.state.settings_bar.is_none());
    s.rulers.selected = None;
    s.refresh_tools();
    s.changed(regions::DOCUMENT | regions::COMMANDS, false);
    assert!(s.state.settings_bar.is_some());

    invoke(&mut s, CommandId::NewVectorLayer);
    s.dispatch(UiAction::Layer {
        action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } },
    }).unwrap();
    admit_settings_bar(&mut s, 96.);
    let settings_bounds = s.settings_bar_presentation().unwrap().layout.unwrap().bounds;
    let draft_pt = surface_at(&s, [200., 200.]);
    press(&mut s, 10, &[draft_pt, draft_pt]);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Polygon));
    assert!(s.state.settings_bar.is_some());
    admit_canvas_bar(&mut s);
    let poly_layout = s.canvas_bar_presentation().unwrap().layout.unwrap();
    assert_eq!(poly_layout.side, CanvasBarSide::BottomEdge);
    assert!(
        poly_layout.bounds.y + poly_layout.bounds.height <= settings_bounds.y - canvas_bar::CANVAS_BAR_MARGIN + 0.5,
        "polygon bar {:?} must lift above settings bar {:?}",
        poly_layout.bounds,
        settings_bounds,
    );

    invoke(&mut s, CommandId::ZenMode);
    assert!(s.state.settings_bar.is_none());
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Polygon));
    let zen_poly = s.canvas_bar_presentation().unwrap().layout.unwrap();
    assert!(zen_poly.bounds.y > poly_layout.bounds.y);
}

#[test]
fn settings_bar_fit_rejects_reordered_stale_measures_and_survives_drags_and_selection() {
    let mut s = sketch_session();
    invoke(&mut s, CommandId::Fill);
    admit_settings_bar(&mut s, 110.);
    let fit1 = s.settings_bar_fit().expect("settings fit").clone();
    assert_eq!(fit1.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["selection-source", "close-gaps", "tolerance"]);
    assert!(fit1.more.width > 0.);
    let ctx1 = s.state.settings_bar.as_ref().unwrap().context;

    let mut paint = session(Platform::Gtk);
    paint.set_viewport([1400., 900.], [1400, 900]).unwrap();
    invoke(&mut paint, CommandId::Fill);
    test_support::LAYOUT_RESOLVES.with(|count| count.set(0));
    paint.dispatch(UiAction::SetToolSetting { id: "tolerance".into(), value: 0.42 }).unwrap();
    let paint_resolves = test_support::LAYOUT_RESOLVES.with(|count| count.get());

    test_support::LAYOUT_RESOLVES.with(|count| count.set(0));
    s.dispatch(UiAction::CanvasBarEdit {
        context: ctx1,
        action: Box::new(UiAction::SetToolSetting { id: "tolerance".into(), value: 0.42 }),
    }).unwrap();
    assert_eq!(test_support::LAYOUT_RESOLVES.with(|count| count.get()), paint_resolves);
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, ctx1);
    assert_eq!(s.settings_bar_fit(), Some(&fit1));

    invoke(&mut s, CommandId::SelectAll);
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, ctx1);
    assert_eq!(s.settings_bar_fit(), Some(&fit1));
    invoke(&mut s, CommandId::InvertSelection);
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, ctx1);
    assert_eq!(s.settings_bar_fit(), Some(&fit1));
    invoke(&mut s, CommandId::Deselect);
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, ctx1);
    assert_eq!(s.settings_bar_fit(), Some(&fit1));

    let snap0 = UiSnapshot::from_state(s.state(), UiChange { revision: s.state.revision, regions: regions::ALL, ..Default::default() }, 0);
    let c1 = s.dispatch(UiAction::Invoke { command: CommandId::QuickMask }).unwrap();
    let snap1 = snap0.publish_session(&mut s, c1, 1);
    let c2 = s.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
    let snap2 = snap1.publish_session(&mut s, c2, 2);
    let cmd_measure = admit_canvas_bar(&mut s);
    let m_fill = admit_settings_bar(&mut s, 110.);
    let fill_ctx = s.state.settings_bar.as_ref().unwrap().context;
    let snap3 = snap2.publish_session(&mut s, UiChange { regions: regions::CANVAS_BAR | regions::SETTINGS_BAR | regions::CANVAS_BAR_GEOMETRY, ..Default::default() }, 3);
    let before_menu_ptr = snap3.canvas_bar_menu(cmd_measure.context, CanvasBarMenuId::More).map(|m| m as *const _);
    assert!(before_menu_ptr.is_some());
    let drag_before = s.settings_bar_presentation().unwrap().layout.unwrap().bounds;
    test_support::LAYOUT_RESOLVES.with(|count| count.set(0));
    let drag_change = s.dispatch(UiAction::CanvasBarEdit {
        context: fill_ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "tolerance".into(),
            value: Some(0.65),
            phase: ContactPhase::Move,
            gesture_id: 7,
        }),
    }).unwrap();
    assert_eq!(test_support::LAYOUT_RESOLVES.with(|count| count.get()), paint_resolves);
    assert_eq!(s.settings_bar_presentation().unwrap().layout.unwrap().bounds, drag_before);
    let snap4 = snap3.publish_session(&mut s, drag_change, 4);
    let after_menu_ptr = snap4.canvas_bar_menu(cmd_measure.context, CanvasBarMenuId::More).map(|m| m as *const _);
    assert_eq!(before_menu_ptr, after_menu_ptr);

    let reordered = vec![
        BarEntry { id: "tolerance".into(), visible: true },
        BarEntry { id: "close-gaps".into(), visible: true },
        BarEntry { id: "selection-source".into(), visible: true },
    ];
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings { key: "fill".into(), entries: reordered },
    }).unwrap();
    let ctx2 = s.state.settings_bar.as_ref().unwrap().context;
    assert_ne!(ctx2, fill_ctx);
    assert!(s.settings_bar_presentation().unwrap().layout.is_none());
    let stale_change = s.dispatch(UiAction::MeasureCanvasBar { measure: m_fill }).unwrap();
    assert_eq!(stale_change.regions, 0);
    assert!(s.settings_bar_presentation().unwrap().layout.is_none());

    s.set_localization(Localizer::shared(UiLanguage::Japanese));
    let ctx_ja = s.state.settings_bar.as_ref().unwrap().context;
    assert_ne!(ctx_ja, ctx2);
    assert!(s.settings_bar_presentation().unwrap().layout.is_none());
    admit_settings_bar(&mut s, 130.);
    let ja_bounds = s.settings_bar_presentation().unwrap().layout.unwrap().bounds;

    s.set_viewport([1000., 760.], [1000, 760]).unwrap();
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, ctx_ja);
    let resized_bounds = s.settings_bar_presentation().unwrap().layout.unwrap().bounds;
    assert_ne!(resized_bounds, ja_bounds);

    let viewport = [1000., 760.];
    customize(&mut s, CustomizationAction::SetPanelVisible { panel: Panel::Layers, visible: true });
    customize(&mut s, CustomizationAction::SetPanelVisible { panel: Panel::ToolSettings, visible: true });
    s.dispatch(UiAction::MovePanel {
        panel: Panel::Layers,
        target: DockTarget::Edge { edge: Edge::Right, outer: true },
        viewport,
    }).unwrap();
    let right_group = s.state.workspace.layout.panel_group(Panel::Layers).unwrap();
    s.dispatch(UiAction::MovePanel {
        panel: Panel::ToolSettings,
        target: DockTarget::Tab { group: right_group, index: None },
        viewport,
    }).unwrap();
    let measure_panels = |s: &mut UiSession<Recorder>, tool_tab_width: f32| {
        let ctx = PanelMetricContext { generation: 1, scale: 1.0, layout_grid: 1.0, text_scale: 1.0, style: "test".into() };
        let reqs = s.layout_resolve_input().panel_measurement_requests(viewport, &ctx).unwrap();
        let reports = reqs.into_iter().map(|request| PanelMeasurementReport {
            context: ctx.clone(),
            tab_widths: Some([if request.identity.panel == Panel::ToolSettings { tool_tab_width } else { 80.0 }, 36.0]),
            body: Some(PanelBodyMeasurement { actual_width: 300.0, content_height: 200.0, scroll: None }),
            request,
        }).collect();
        s.dispatch(UiAction::MeasurePanels { measurements: PanelMeasurementBatch { context: ctx, reports } }).unwrap();
    };
    measure_panels(&mut s, 320.0);
    let docked_bounds = s.settings_bar_presentation().unwrap().layout.unwrap().bounds;
    assert!(docked_bounds.x < resized_bounds.x);
    let ctx_docked = s.state.settings_bar.as_ref().unwrap().context;
    test_support::LAYOUT_RESOLVES.with(|count| count.set(0));
    s.dispatch(UiAction::CanvasBarEdit {
        context: ctx_docked,
        action: Box::new(UiAction::SetToolSetting { id: "tolerance".into(), value: 0.25 }),
    }).unwrap();
    assert_eq!(test_support::LAYOUT_RESOLVES.with(|count| count.get()), paint_resolves);
    let grow_change = invoke(&mut s, CommandId::EdgesGrowShrink);
    assert_ne!(grow_change.regions & regions::LAYOUT, 0);
    measure_panels(&mut s, 380.0);
    let wider_bounds = s.settings_bar_presentation().unwrap().layout.unwrap().bounds;
    assert!(wider_bounds.x < docked_bounds.x);
}

#[test]
fn settings_bar_edit_validates_fit_editor_step_tool_setting_and_configures_brush() {
    let mut s = sketch_session();
    s.dispatch(UiAction::Layer {
        action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Polygon, paint: FigurePaint::Outline } },
    }).unwrap();
    admit_settings_bar(&mut s, 96.);
    let ctx = s.state.settings_bar.as_ref().unwrap().context;

    let step = UiAction::StepToolSetting { id: "figure_corners".into(), steps: 1. };
    assert!(s.state.toolbar_edit_allowed(&step));
    let before_corners = s.state.tool_settings.iter().find(|f| f.id == "figure_corners").unwrap().value;
    s.dispatch(UiAction::CanvasBarEdit { context: ctx, action: Box::new(step.clone()) }).unwrap();
    let after_corners = s.state.tool_settings.iter().find(|f| f.id == "figure_corners").unwrap().value;
    assert_eq!(after_corners, before_corners + 1.);

    let hidden_opacity = UiAction::SetToolSetting { id: "opacity".into(), value: 0.5 };
    s.dispatch(UiAction::CanvasBarEdit { context: ctx, action: Box::new(hidden_opacity) }).unwrap();
    let foreign = UiAction::SetToolSetting { id: "tolerance".into(), value: 0.5 };
    assert!(s.dispatch(UiAction::CanvasBarEdit { context: ctx, action: Box::new(foreign) }).is_err());

    let stale_ctx = CanvasBarContext { generation: ctx.generation + 99, kind: CanvasBarKind::Settings };
    assert!(s.dispatch(UiAction::CanvasBarEdit {
        context: stale_ctx,
        action: Box::new(UiAction::SetToolSetting { id: "opacity".into(), value: 0.3 }),
    }).is_err());
    s.dispatch(UiAction::CanvasBarEdit {
        context: stale_ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "opacity".into(),
            value: None,
            phase: ContactPhase::Cancel,
            gesture_id: 19,
        }),
    }).unwrap();

    let wrapped_brush = UiAction::CanvasBarEdit {
        context: ctx,
        action: Box::new(UiAction::SetToolSetting { id: "size".into(), value: 24. }),
    };
    assert!(super::deferred_edits::configures_brush(&wrapped_brush));

    let all_off = vec![
        BarEntry { id: "figure-mode".into(), visible: false },
        BarEntry { id: "size".into(), visible: false },
        BarEntry { id: "figure_corners".into(), visible: false },
        BarEntry { id: "opacity".into(), visible: false },
    ];
    s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings { key: "figure/polygon".into(), entries: all_off },
    }).unwrap();
    let empty_ctx = {
        let empty_bar = s.state.settings_bar.as_ref().unwrap();
        assert!(empty_bar.items.is_empty());
        empty_bar.context
    };
    admit_settings_bar(&mut s, 96.);
    let empty_fit = s.settings_bar_fit().unwrap();
    assert!(empty_fit.items.is_empty());
    assert_eq!(empty_fit.more.width, 36.);
    assert!(s.canvas_bar_menu(empty_ctx, 0).is_none());
}

#[test]
fn command_bar_single_choice_group_keeps_its_submenu_in_more() {
    let mut s = sketch_session();
    let choice = s.state.commands.iter().find(|c| c.id == CommandId::TransformFree).unwrap().choice_item("Scale".into());
    let context = CanvasBarContext { generation: 7, kind: CanvasBarKind::Transform };
    s.state.canvas_bar = Some(CanvasBarView {
        context,
        key: None,
        label: None,
        entries: Vec::new(),
        items: vec![CanvasBarItem::plain(
            ToolOption::Choice {
                id: "transform-mode",
                label: "Mode".into(),
                segmented: true,
                labeled: false,
                columns: None,
                beside: None,
                before: None,
                heading: None,
                items: vec![choice],
            },
            "Mode".into(),
        )],
        completion: Vec::new(),
        placement: CanvasBarPlacement::BottomEdge,
        anchor: None,
    });
    let menu = s.canvas_bar_menu(context, 0).expect("command bar more menu");
    let overflow = &menu.sections[0];
    assert_eq!(overflow.len(), 1);
    assert_eq!(overflow[0].label, "Mode");
    assert!(overflow[0].action.is_none());
    assert_eq!(overflow[0].sections.len(), 1);
    assert_eq!(overflow[0].sections[0].len(), 1);
    assert_eq!(overflow[0].sections[0][0].label, "Scale");
}

#[test]
fn every_fill_shape_ruler_and_vector_eraser_option_is_named_by_its_table() {
    let assert_all_named = |s: &UiSession<Recorder>, state_label: &str| {
        let (key, entries) = s.state.settings_bar_items().unwrap_or_else(|| panic!("{state_label}: missing settings bar"));
        for option in s.state.tool_setting_options() {
            if matches!(&option, ToolOption::Choice { id: "gradient-shape", .. }) {
                continue;
            }
            let covered = entries.iter().filter_map(|e| e.item.as_ref()).any(|item| match (&option, &item.option) {
                (ToolOption::Numeric(a), ToolOption::Numeric(b)) => a.id == b.id,
                (ToolOption::Range { id: a, .. }, ToolOption::Range { id: b, .. }) => a == b,
                (ToolOption::Choice { id: a, .. }, ToolOption::Choice { id: b, .. }) => a == b,
                (ToolOption::Checklist { id: a, .. }, ToolOption::Checklist { id: b, .. }) => a == b,
                (ToolOption::Gradient(_), ToolOption::Gradient(_)) => true,
                (ToolOption::Action { state: a, .. }, ToolOption::Action { state: b, .. }) => a.id == b.id,
                _ => false,
            });
            assert!(covered, "{state_label} (key={key}): option {option:?} missing from schema table");
        }
    };

    let mut s = sketch_session();
    let ref_layer = s.engine.document().working.occurrence.unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
    s.dispatch(UiAction::Layer { action: LayerAction::Reference { id: occurrence_token(ref_layer) } }).unwrap();

    for (label, cmd) in [
        ("fill", CommandId::Fill),
        ("enclose_fill", CommandId::EncloseFill),
        ("paint_unfilled", CommandId::PaintUnfilled),
    ] {
        invoke(&mut s, cmd);
        for source in [CommandId::SelectionEditing, CommandId::SelectionVisible, CommandId::SelectionReference] {
            invoke(&mut s, source);
            for edges in [CommandId::EdgesLineMiddle, CommandId::EdgesExact, CommandId::EdgesGrowShrink] {
                invoke(&mut s, edges);
                assert_all_named(&s, &format!("{label}/{source:?}/{edges:?}"));
            }
        }
        if cmd == CommandId::Fill {
            invoke(&mut s, CommandId::FillEverywhere);
            assert_all_named(&s, "fill/everywhere");
            invoke(&mut s, CommandId::FillConnected);
        }
        invoke(&mut s, CommandId::CloseGapsOff);
        assert_all_named(&s, &format!("{label}/close-gaps-off"));
        invoke(&mut s, CommandId::CloseGapsAuto);
    }

    invoke(&mut s, CommandId::LassoFill);
    assert_all_named(&s, "lasso_fill");

    for shape in [layer_core::GradientShape::Linear, layer_core::GradientShape::Radial, layer_core::GradientShape::Reflected] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape } } }).unwrap();
        assert_all_named(&s, &format!("gradient/{shape:?}"));
    }

    for layer_kind in ["raster", "vector"] {
        if layer_kind == "vector" {
            invoke(&mut s, CommandId::NewVectorLayer);
        }
        for shape in [FigureShape::Line, FigureShape::Rectangle, FigureShape::Ellipse, FigureShape::Path, FigureShape::Polygon, FigureShape::Star] {
            let paints: &[FigurePaint] = if shape == FigureShape::Line {
                &[FigurePaint::Outline]
            } else {
                &[FigurePaint::Outline, FigurePaint::Fill, FigurePaint::Both]
            };
            for &paint in paints {
                s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape, paint } } }).unwrap();
                assert_all_named(&s, &format!("{layer_kind}/figure/{shape:?}/{paint:?}"));
            }
        }
    }

    for kind in [RulerKind::Straight, RulerKind::Parallel, RulerKind::Radial] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind } } }).unwrap();
        assert_all_named(&s, &format!("ruler/{kind:?}"));
    }

    invoke(&mut s, CommandId::Eraser);
    for mode in [CommandId::EraseTouchedPart, CommandId::EraseWholePaths, CommandId::EraseToIntersection] {
        invoke(&mut s, mode);
        assert_all_named(&s, &format!("vector_eraser/{mode:?}"));
    }
}

#[test]
fn settings_bar_context_bumps_when_choice_words_change_but_stays_stable_on_value_edits() {
    let mut s = sketch_session();
    invoke(&mut s, CommandId::Fill);
    let initial_ctx = s.state.settings_bar.as_ref().unwrap().context;

    s.dispatch(UiAction::CanvasBarEdit {
        context: initial_ctx,
        action: Box::new(UiAction::SetToolSetting { id: "tolerance".into(), value: 0.42 }),
    }).unwrap();
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, initial_ctx);

    s.dispatch(UiAction::CanvasBarEdit {
        context: initial_ctx,
        action: Box::new(UiAction::Invoke { command: CommandId::CloseGapsOff }),
    }).unwrap();
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, initial_ctx);

    let mut editing = s.editing_state();
    editing.region_gap_reach = Some(64);
    editing.region_close_gaps = true;
    s.restore_editing(editing).unwrap();
    let reached_ctx = s.state.settings_bar.as_ref().unwrap().context;
    assert_ne!(reached_ctx, initial_ctx);

    s.dispatch(UiAction::CanvasBarEdit {
        context: reached_ctx,
        action: Box::new(UiAction::Invoke { command: CommandId::CloseGapsAuto }),
    }).unwrap();
    let auto_ctx = s.state.settings_bar.as_ref().unwrap().context;
    assert_ne!(auto_ctx, reached_ctx);
}

#[test]
fn settings_bar_publishes_hidden_entries_menus_custom_actions_and_reserves_widest_paged_slider() {
    let mut s = sketch_session();
    invoke(&mut s, CommandId::Fill);
    invoke(&mut s, CommandId::EdgesGrowShrink);
    let bar = s.state.settings_bar.as_ref().expect("Fill settings bar");
    assert!(bar.entries.iter().any(|e| e.id == "opacity" && !e.visible && e.item.is_some()));
    assert!(bar.entries.iter().any(|e| e.id == "region-edges" && !e.visible && e.item.is_some()));

    let bar_context = bar.context;
    let hidden_edges = bar.entries.iter().find(|e| e.id == "region-edges").unwrap().item.as_ref().unwrap();
    let hidden_menu = hidden_edges.dropdown_in(true).expect("hidden choice has dropdown").menu;
    assert!(s.canvas_bar_choice_menu(bar_context, "region-edges").is_some(), "hidden dropdown menu is published for ⋮");
    let rev = s.state.revision;
    let snap = crate::UiSnapshot::from_state(&s.state, UiChange { revision: rev, regions: regions::ALL, ..Default::default() }, 0)
        .publish_session(&mut s, UiChange { revision: rev, regions: regions::ALL, ..Default::default() }, 0);
    assert!(snap.canvas_bar_menu(bar_context, hidden_menu).is_some(), "snapshot publishes hidden dropdown menu");

    let custom: Vec<BarEntry> = vec![
        BarEntry { id: "opacity".into(), visible: true },
        BarEntry { id: "tolerance".into(), visible: true },
        BarEntry { id: "edge_offset".into(), visible: true },
        BarEntry { id: "grain_depth".into(), visible: true },
        BarEntry { id: "selection-source".into(), visible: true },
        BarEntry { id: "close-gaps".into(), visible: true },
    ];
    let change = s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings { key: "fill".into(), entries: custom.clone() },
    }).unwrap();
    assert_ne!(change.regions & (regions::LAYOUT | regions::SETTINGS_BAR), 0);
    assert_eq!(s.state.workspace.layout.bar_settings["fill"], custom);
    assert!(s.command(CommandId::UndoWorkspace).enabled);

    let bar = s.state.settings_bar.as_ref().unwrap().clone();
    let measure = CanvasBarMeasure {
        context: bar.context,
        label: 0.,
        items: bar.items.iter().map(|i| match i.setting_id() {
            Some("opacity") => 110.,
            Some("tolerance") => 150.,
            Some("edge_offset") => 170.,
            Some("grain_depth") => 130.,
            Some("selection-source") => 36.,
            _ => 72.,
        }).collect(),
        completion: Vec::new(),
        more: 36.,
        height: 36.,
        gap: TILE_GAP,
        padding: 0.,
    };
    let wide = fit_settings_bar_in(&bar, &measure, 900., false);
    let slider_count = wide.items.iter().filter(|e| matches!(e.id.as_str(), "opacity" | "tolerance" | "edge_offset" | "grain_depth")).count();
    assert_eq!(slider_count, 3, "at most three ordinary sliders fit on the bar; surplus stays in ⋮");
    assert!(!wide.items.iter().any(|e| e.id == "grain_depth"));

    let phone = fit_settings_bar_in(&bar, &measure, 360., true);
    assert!(phone.paged_sliders.len() >= 2);
    assert_eq!(phone.items.iter().filter(|e| phone.paged_sliders.contains(&e.id)).count(), 1);

    s.dispatch(UiAction::Customize {
        action: CustomizationAction::ResetBarSettings { key: "fill".into() },
    }).unwrap();
    assert!(!s.state.workspace.layout.bar_settings.contains_key("fill"));
}

#[test]
fn sketch_selection_tools_still_reach_every_setting_on_desktop_and_phone_until_m3() {
    let mut desktop = sketch_session();
    assert!(desktop.state.workspace.layout.fixed_settings());
    let fill_id = desktop.state.workspace.layout.header.entries()
        .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::ToolSlot { slot: ToolSlotId::Fill } })
        .unwrap().id;
    let fill_drawer = ContentDrawer::for_header(&desktop.state.workspace.layout, fill_id).unwrap();
    assert_eq!(fill_drawer.picker, Some(DrawerPicker::FillAndShape));
    assert!(fill_drawer.columns.is_empty());

    let select_id = desktop.state.workspace.layout.header.entries()
        .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Select } })
        .unwrap().id;
    let select_drawer = ContentDrawer::for_header(&desktop.state.workspace.layout, select_id).unwrap();
    assert!(select_drawer.panels().any(|p| p == Panel::ToolSettings));

    let assert_every_setting_in_panel = |s: &UiSession<Recorder>, label: &str| {
        let panel = s.state.tool_settings_panel();
        for opt in s.state.tool_setting_options() {
            match opt {
                ToolOption::Numeric(field) => {
                    assert!(panel.numbers().any(|n| n.setting.id == field.id), "{label}: missing numeric {}", field.id);
                }
                ToolOption::Action { state, .. } => {
                    let found = panel.rows.iter().any(|row| match row {
                        ToolPanelRow::Check(cmd) | ToolPanelRow::Button(cmd) => cmd.command == state.id,
                        ToolPanelRow::Modes { items, .. } | ToolPanelRow::Segmented { items, .. } | ToolPanelRow::Buttons { items, .. } => {
                            items.iter().any(|cmd| cmd.command == state.id)
                        }
                        _ => false,
                    });
                    assert!(found, "{label}: missing action {:?}", state.id);
                }
                ToolOption::Choice { id, items, .. } => {
                    fn unwrap(action: &UiAction) -> &UiAction {
                        match action {
                            UiAction::ToolbarEdit { action, .. } => action.as_ref(),
                            other => other,
                        }
                    }
                    let found = items.iter().all(|choice| panel.rows.iter().any(|row| match row {
                        ToolPanelRow::Modes { items, .. } | ToolPanelRow::Segmented { items, .. } | ToolPanelRow::Buttons { items, .. } | ToolPanelRow::Dropdown { items, .. } => {
                            items.iter().any(|cmd| unwrap(&cmd.action) == &choice.action)
                        }
                        ToolPanelRow::Option(ToolOption::Choice { items, .. }, _)
                        | ToolPanelRow::Grid { choice: ToolOption::Choice { items, .. }, .. } => {
                            items.iter().any(|c| unwrap(&c.action) == &choice.action)
                        }
                        _ => false,
                    }));
                    assert!(found, "{label}: missing choice {id} in tool panel");
                }
                ToolOption::Range { bounds, .. } => {
                    assert!(bounds.iter().all(|b| panel.numbers().any(|n| n.setting.id == b.id)), "{label}: missing range");
                }
                ToolOption::Checklist { .. } | ToolOption::Gradient(_) => {}
            }
        }
    };

    desktop.dispatch(UiAction::MeasureHeader {
        height: 60.,
        items: vec![HeaderItemBounds { id: select_id, bounds: Bounds { x: 400., y: 0., width: 48., height: 48. } }],
    }).unwrap();
    for (name, cmd, expected_setting) in [
        ("auto-select", CommandId::AutoSelect, "tolerance"),
        ("lasso", CommandId::Lasso, "selection_feather"),
    ] {
        invoke(&mut desktop, cmd);
        assert!(desktop.state.settings_bar.is_none());
        desktop.dispatch(UiAction::Customize { action: CustomizationAction::ToggleHeaderDrawer { id: select_id } }).unwrap();
        let open = desktop.state.customization.drawer.as_ref().expect("desktop Select drawer opens");
        assert!(open.panels().any(|p| p == Panel::ToolSettings), "{name}: desktop drawer includes ToolSettings");
        assert!(desktop.state.tool_settings_panel().numbers().any(|n| n.setting.id == expected_setting), "{name}: desktop exposes {expected_setting}");
        assert_every_setting_in_panel(&desktop, &format!("desktop/{name}"));
        desktop.dispatch(UiAction::Customize { action: CustomizationAction::ToggleHeaderDrawer { id: select_id } }).unwrap();
    }

    let mut phone = session(Platform::Gtk);
    phone.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    phone.set_viewport([412., 891.], [412, 891]).unwrap();
    assert!(phone.phone_layout().unwrap().settings.width > 0., "Sketch phone keeps settings button until M3");
    for (name, cmd, expected_setting) in [
        ("auto-select", CommandId::AutoSelect, "tolerance"),
        ("lasso", CommandId::Lasso, "selection_feather"),
    ] {
        invoke(&mut phone, cmd);
        phone.dispatch(UiAction::Phone { action: PhoneAction::ToolSettings }).unwrap();
        let open = phone.state.customization.drawer.as_ref().expect("phone ToolSettings drawer opens");
        assert_eq!(open.columns, vec![vec![Panel::ToolSettings]]);
        assert!(phone.state.tool_settings_panel().numbers().any(|n| n.setting.id == expected_setting), "{name}: phone exposes {expected_setting}");
        assert_every_setting_in_panel(&phone, &format!("phone/{name}"));
        phone.dispatch(UiAction::Phone { action: PhoneAction::ToolSettings }).unwrap();
    }

    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut s = session(Platform::Gtk);
        s.mutate_session(|m| m.workspace.layout = preset.layout(Platform::Gtk)).unwrap();
        assert!(!s.state.workspace.layout.fixed_settings());
        invoke(&mut s, CommandId::Fill);
        assert!(s.state.settings_bar.is_none());
    }
}

#[test]
fn settings_bar_every_key_and_state_has_icons_titles_counts_gradient_extras_and_menu_reuse() {
    let mut s = sketch_session();
    let check_state = |s: &UiSession<Recorder>, expected_key: &str, state_tag: &str| {
        let bar = s.state.settings_bar.as_ref().unwrap_or_else(|| panic!("{state_tag}: missing settings bar"));
        assert_eq!(bar.key.as_deref(), Some(expected_key), "{state_tag}");
        let title = bar.label.as_deref().unwrap_or_else(|| panic!("{state_tag}: missing bar title"));
        assert!(!title.is_empty() && title != "Tool", "{state_tag}: title was {title:?}");
        for entry in &bar.entries {
            if let Some(item) = &entry.item {
                assert!(
                    item.icon.is_some_and(|i| !i.is_empty()),
                    "{state_tag}/{}: missing icon",
                    entry.id,
                );
                let name = match &item.option {
                    ToolOption::Numeric(f) => f.label.as_ref(),
                    ToolOption::Range { label, .. }
                    | ToolOption::Choice { label, .. }
                    | ToolOption::Checklist { label, .. } => label.as_ref(),
                    ToolOption::Gradient(c) => c.label.as_str(),
                    ToolOption::Action { state, .. } => state.label.as_ref(),
                };
                assert!(
                    !name.is_empty() && name != entry.id,
                    "{state_tag}/{}: invalid row label {name:?}",
                    entry.id,
                );
            }
        }
    };

    for (cmd, key) in [
        (CommandId::Fill, "fill"),
        (CommandId::EncloseFill, "enclose_fill"),
        (CommandId::PaintUnfilled, "paint_unfilled"),
    ] {
        invoke(&mut s, cmd);
        check_state(&s, key, &format!("{key}/default"));
        let bar = s.state.settings_bar.as_ref().unwrap();
        let gaps = bar.entries.iter().find(|e| e.id == "close-gaps").unwrap().item.as_ref().unwrap();
        assert_eq!(gaps.setting.as_ref().map(|x| x.face), Some(CanvasBarFace::Toggle));
        assert_eq!(gaps.icon, Some("close-gap"));
        assert!(gaps.icon_only);
        let source = bar.entries.iter().find(|e| e.id == "selection-source").unwrap().item.as_ref().unwrap();
        if let ToolOption::Choice { items, .. } = &source.option {
            let visible_item = items.iter().find(|c| matches!(c.action, UiAction::Invoke { command: CommandId::SelectionVisible })).unwrap();
            assert_eq!(visible_item.icon, "layers");
        }
        if key == "paint_unfilled" {
            let sz = bar.entries.iter().find(|e| e.id == "unfilled_size").unwrap().item.as_ref().unwrap();
            assert_eq!(sz.icon, Some("size"));
        }

        invoke(&mut s, CommandId::EdgesGrowShrink);
        check_state(&s, key, &format!("{key}/grow-shrink"));
        assert!(s.state.settings_bar.as_ref().unwrap().entries.iter().find(|e| e.id == "edge_offset").unwrap().item.is_some());

        invoke(&mut s, CommandId::SelectionReference);
        check_state(&s, key, &format!("{key}/reference"));
        assert!(s.state.settings_bar.as_ref().unwrap().entries.iter().find(|e| e.id == "reference-layers").unwrap().item.is_some());
        if key == "fill" {
            assert!(s.state.settings_bar.as_ref().unwrap().entries.iter().find(|e| e.id == "stop_at_colors").unwrap().item.is_some());
            invoke(&mut s, CommandId::FillEverywhere);
            check_state(&s, key, "fill/everywhere");
            invoke(&mut s, CommandId::FillConnected);
        }
        invoke(&mut s, CommandId::EdgesExact);
        invoke(&mut s, CommandId::SelectionEditing);
    }

    invoke(&mut s, CommandId::LassoFill);
    check_state(&s, "lasso_fill", "lasso_fill/default");

    for (shape, key) in [
        (FigureShape::Line, "figure/line"),
        (FigureShape::Rectangle, "figure/rectangle"),
        (FigureShape::Ellipse, "figure/ellipse"),
        (FigureShape::Path, "figure/path"),
        (FigureShape::Polygon, "figure/polygon"),
        (FigureShape::Star, "figure/star"),
    ] {
        let paints: &[FigurePaint] = if shape == FigureShape::Line {
            &[FigurePaint::Outline]
        } else {
            &[FigurePaint::Outline, FigurePaint::Fill, FigurePaint::Both]
        };
        for &paint in paints {
            s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape, paint } } }).unwrap();
            check_state(&s, key, &format!("{key}/{paint:?}"));
            let bar = s.state.settings_bar.as_ref().unwrap();
            if let Some(mode) = bar.entries.iter().find(|e| e.id == "figure-mode").and_then(|e| e.item.as_ref()) {
                assert_eq!(mode.label.as_ref(), "Outline or fill");
            }
            if let Some(size) = bar.entries.iter().find(|e| e.id == "size").and_then(|e| e.item.as_ref()) {
                assert_eq!(size.icon, Some("brush-size"));
            }
        }
    }

    for kind in [RulerKind::Straight, RulerKind::Parallel, RulerKind::Radial] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind } } }).unwrap();
        check_state(&s, "ruler", &format!("ruler/{kind:?}"));
    }

    for shape in [layer_core::GradientShape::Linear, layer_core::GradientShape::Radial, layer_core::GradientShape::Reflected] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape } } }).unwrap();
        check_state(&s, "gradient", &format!("gradient/{shape:?}/2-stops"));
        let bar = s.state.settings_bar.as_ref().unwrap();
        assert!(bar.entries.iter().any(|e| e.id == "gradient-interpolation" && !e.visible && e.item.is_some()));
        assert!(bar.entries.iter().any(|e| e.id == "gradient-reset" && !e.visible && e.item.is_some()));
        assert!(bar.entries.iter().any(|e| e.id == "gradient-remove-stop" && !e.visible && e.item.is_none()));
    }
    let bar = s.state.settings_bar.as_ref().unwrap().clone();
    let grad_ctx = bar.context;
    let target = GradientDestination::Tool { epoch: s.state.document_file.epoch };
    s.dispatch(UiAction::CanvasBarEdit {
        context: grad_ctx,
        action: Box::new(target.edit_action(GradientEdit::Stop { index: None, position: 0.5, color: None, remove: false }, None)),
    }).unwrap();
    check_state(&s, "gradient", "gradient/3-stops-selected");
    let bar3 = s.state.settings_bar.as_ref().unwrap().clone();
    let remove_entry = bar3.entries.iter().find(|e| e.id == "gradient-remove-stop").unwrap();
    assert!(!remove_entry.visible && remove_entry.item.is_some());
    let interp_entry = bar3.entries.iter().find(|e| e.id == "gradient-interpolation").unwrap();
    let ToolOption::Choice { items, .. } = &interp_entry.item.as_ref().unwrap().option else { panic!("interpolation choice") };
    let classic = items.iter().find(|i| matches!(
        &i.action,
        UiAction::Effect { action: EffectAction::Gradient { edit: GradientEdit::Interpolation { value: layer_core::ColorMixSpace::Classic }, .. } }
    )).unwrap().action.clone();
    s.dispatch(UiAction::CanvasBarEdit { context: bar3.context, action: Box::new(classic) }).unwrap();
    assert_eq!(s.tool_gradient().interpolation, layer_core::ColorMixSpace::Classic);
    let ToolOption::Choice { items, .. } = &remove_entry.item.as_ref().unwrap().option else { panic!("remove choice") };
    s.dispatch(UiAction::CanvasBarEdit { context: s.state.settings_bar.as_ref().unwrap().context, action: Box::new(items[0].action.clone()) }).unwrap();
    assert_eq!(s.tool_gradient().stops.len(), 2);
    let reset_entry = s.state.settings_bar.as_ref().unwrap().entries.iter().find(|e| e.id == "gradient-reset").unwrap().item.clone().unwrap();
    let ToolOption::Choice { items, .. } = &reset_entry.option else { panic!("reset choice") };
    s.dispatch(UiAction::CanvasBarEdit { context: s.state.settings_bar.as_ref().unwrap().context, action: Box::new(items[0].action.clone()) }).unwrap();
    assert_eq!(s.tool_gradient().interpolation, layer_core::ColorMixSpace::Oklab);

    invoke(&mut s, CommandId::NewVectorLayer);
    invoke(&mut s, CommandId::Eraser);
    check_state(&s, "vector_eraser", "vector_eraser/default");

    let en = Localizer::shared(UiLanguage::English);
    assert_eq!(format_bar_count("figure_corners", 1.0, &en).as_deref(), Some("1 corner"));
    assert_eq!(format_bar_count("figure_corners", 6.0, &en).as_deref(), Some("6 corners"));
    assert_eq!(format_bar_count("figure_points", 1.0, &en).as_deref(), Some("1 point"));
    assert_eq!(format_bar_count("figure_points", 5.0, &en).as_deref(), Some("5 points"));
    for lang in UiLanguage::ALL {
        let loc = Localizer::shared(lang);
        for (id, value, digit) in [("figure_corners", 6.0, "6"), ("figure_points", 5.0, "5")] {
            let text = format_bar_count(id, value, &loc).expect("localized bar count");
            assert!(text.contains(digit), "{lang:?}/{id}: {text:?}");
        }
    }

    let mut s = sketch_session();
    invoke(&mut s, CommandId::Fill);
    let fill_ctx = s.state.settings_bar.as_ref().unwrap().context;
    let source_menu = s.state.settings_bar.as_ref().unwrap().items[0].dropdown_in(true).unwrap().menu;
    let rev = s.state.revision;
    let snap1 = UiSnapshot::from_state(&s.state, UiChange { revision: rev, regions: regions::ALL, ..Default::default() }, 0)
        .publish_session(&mut s, UiChange { revision: rev, regions: regions::ALL, ..Default::default() }, 0);
    let ptr1 = snap1.canvas_bar_menu(fill_ctx, source_menu).map(|m| m as *const _);
    assert!(ptr1.is_some());
    let drag_change = s.dispatch(UiAction::CanvasBarEdit {
        context: fill_ctx,
        action: Box::new(UiAction::SetToolSetting { id: "tolerance".into(), value: 0.4 }),
    }).unwrap();
    let snap2 = snap1.publish_session(&mut s, drag_change, 1);
    assert_eq!(snap2.canvas_bar_menu(fill_ctx, source_menu).map(|m| m as *const _), ptr1, "value-only edit reuses settings bar menus");
    let source_change = s.dispatch(UiAction::CanvasBarEdit {
        context: fill_ctx,
        action: Box::new(UiAction::Invoke { command: CommandId::SelectionVisible }),
    }).unwrap();
    let snap3 = snap2.publish_session(&mut s, source_change, 2);
    assert_ne!(snap3.canvas_bar_menu(fill_ctx, source_menu).map(|m| m as *const _), ptr1, "choice change refreshes settings bar menus");
}

#[test]
fn settings_bar_context_retirement_ends_held_contacts_and_ignores_late_cancel() {
    let mut s = sketch_session();
    s.dispatch(UiAction::Layer {
        action: LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } },
    }).unwrap();
    let before_stops = s.tool_gradient().stops.clone();
    let before_checkpoint = s.engine.checkpoint();
    let grad_ctx = s.state.settings_bar.as_ref().unwrap().context;
    let target = GradientDestination::Tool { epoch: s.state.document_file.epoch };
    let stop_gesture = |phase, pos| UiAction::CanvasBarEdit {
        context: grad_ctx,
        action: Box::new(target.edit_action(
            GradientEdit::Stop { index: None, position: pos, color: None, remove: false },
            Some(phase),
        )),
    };
    s.dispatch(stop_gesture(ContactPhase::Down, 0.5)).unwrap();
    s.dispatch(stop_gesture(ContactPhase::Move, 0.75)).unwrap();
    assert!(s.layer_interaction.gradient_before.is_some());
    assert_ne!(s.tool_gradient().stops, before_stops);

    invoke(&mut s, CommandId::Brush);
    assert!(s.layer_interaction.gradient_before.is_none());
    assert_eq!(s.tool_gradient().stops, before_stops);
    assert_eq!(s.engine.checkpoint(), before_checkpoint);
    assert!(!s.command(CommandId::Undo).enabled);
    let late = s.dispatch(stop_gesture(ContactPhase::Cancel, 0.5)).unwrap();
    assert_eq!(late.regions, 0);
    assert_eq!(s.engine.checkpoint(), before_checkpoint);

    s.dispatch(UiAction::Layer {
        action: LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } },
    }).unwrap();
    let grad_ctx2 = s.state.settings_bar.as_ref().unwrap().context;
    let stop_gesture2 = |phase, pos| UiAction::CanvasBarEdit {
        context: grad_ctx2,
        action: Box::new(target.edit_action(
            GradientEdit::Stop { index: None, position: pos, color: None, remove: false },
            Some(phase),
        )),
    };
    s.dispatch(stop_gesture2(ContactPhase::Down, 0.5)).unwrap();
    s.dispatch(stop_gesture2(ContactPhase::Move, 0.75)).unwrap();
    assert!(s.layer_interaction.gradient_before.is_some());
    let retired = s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings {
            key: "gradient".into(),
            entries: vec![
                BarEntry { id: "gradient".into(), visible: true },
                BarEntry { id: "gradient-reverse".into(), visible: false },
            ],
        },
    }).unwrap();
    assert_ne!(retired.regions & regions::DOCUMENT, 0);
    assert!(s.layer_interaction.gradient_before.is_none());
    assert_eq!(s.tool_gradient().stops, before_stops);
    let bar_stops = s.state.settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Gradient(c) => match &c.value {
            layer_core::EffectValue::Gradient(g) => Some(g.stops.clone()),
            _ => None,
        },
        _ => None,
    }).expect("gradient bar view after context retirement");
    assert_eq!(bar_stops, before_stops, "retired same-key view is built from restored gradient");
    let late2 = s.dispatch(stop_gesture2(ContactPhase::Cancel, 0.5)).unwrap();
    assert_eq!(late2.regions, 0);

    invoke(&mut s, CommandId::Fill);
    let fill_ctx = s.state.settings_bar.as_ref().unwrap().context;
    let checkpoint_before_slider = s.engine.checkpoint();
    s.dispatch(UiAction::CanvasBarEdit {
        context: fill_ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "tolerance".into(),
            value: Some(0.4),
            phase: ContactPhase::Down,
            gesture_id: 99,
        }),
    }).unwrap();
    s.dispatch(UiAction::CanvasBarEdit {
        context: fill_ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "tolerance".into(),
            value: Some(0.6),
            phase: ContactPhase::Move,
            gesture_id: 99,
        }),
    }).unwrap();
    invoke(&mut s, CommandId::Brush);
    assert_eq!(s.engine.checkpoint(), checkpoint_before_slider);
    assert!(!s.command(CommandId::Undo).enabled);
    let late_slider = s.dispatch(UiAction::CanvasBarEdit {
        context: fill_ctx,
        action: Box::new(UiAction::ToolSettingContact {
            id: "tolerance".into(),
            value: None,
            phase: ContactPhase::Cancel,
            gesture_id: 99,
        }),
    }).unwrap();
    assert_eq!(late_slider.regions, 0);
}

#[test]
fn gradient_stop_color_edit_draws_on_first_canvas_drag_and_undoes_in_one_step() {
    let mut s = sketch_session();
    let viewport = [1400.0, 900.0];
    s.dispatch(UiAction::Layer {
        action: LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } },
    }).unwrap();
    let target = GradientDestination::Tool { epoch: s.state.document_file.epoch };
    let grad_ctx = s.state.settings_bar.as_ref().unwrap().context;
    s.dispatch(UiAction::CanvasBarEdit {
        context: grad_ctx,
        action: Box::new(target.edit_action(
            GradientEdit::Stop { index: None, position: 0.5, color: None, remove: false },
            None,
        )),
    }).unwrap();
    s.dispatch(UiAction::GradientColorMenu {
        target: GradientColorTarget {
            document_epoch: s.state.document_file.epoch,
            destination: target,
            index: 1,
            original: s.tool_gradient(),
        },
    }).unwrap();
    let req_id = s.state.requests.iter().rev().find_map(|r| match &r.kind {
        HostRequestKind::GradientColor { target, .. } if target.index == 1 => Some(r.id),
        _ => None,
    }).expect("gradient color request");
    let green = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [43.0 / 255.0, 188.0 / 255.0, 94.0 / 255.0, 1.0]).unwrap();
    s.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request: req_id } }).unwrap();
    s.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Edit { action: ColorEditorAction::Color { color: green } } }).unwrap();
    let expected = s.color_editor_view().unwrap().form.editor.value;
    s.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Apply }).unwrap();
    assert_eq!(s.tool_gradient().stops[1].color, expected);

    let occ = s.engine.document().working.occurrence.unwrap();
    let paint_before = s.engine.document().scene().paint_source(occ).unwrap().clone();
    assert!(!s.command(CommandId::Undo).enabled);
    let reply = s.input(UiInput::Chrome {
        event: ChromeEvent::Contact { position: [400.0, 400.0], canvas: true },
        facts: ChromeFacts::default(),
        viewport,
    }).unwrap();
    assert!(!reply.handled);
    let sample = |seq: u64, phase: PenPhase, x: f32, t: u64| PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: t,
        view_revision: 0,
        surface_position: Point { x, y: 400.0 },
        pressure: if matches!(phase, PenPhase::Up | PenPhase::Cancel) { 0.0 } else { 1.0 },
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        phase,
        tool: ToolKind::Mouse,
        flags: SampleFlags::PRIMARY,
    };
    s.pen(sample(1, PenPhase::Down, 400.0, 10_000));
    s.pen(sample(2, PenPhase::Move, 640.0, 20_000));
    s.pen(sample(3, PenPhase::Up, 640.0, 30_000));
    s.frame(40_000, 40_000).unwrap();
    assert!(s.command(CommandId::Undo).enabled);
    assert_ne!(s.engine.document().scene().paint_source(occ).unwrap(), &paint_before);

    invoke(&mut s, CommandId::Undo);
    s.frame(50_000, 50_000).unwrap();
    assert_eq!(s.engine.document().scene().paint_source(occ).unwrap(), &paint_before);
    assert!(!s.command(CommandId::Undo).enabled);
}

#[test]
fn settings_bar_drags_never_retire_their_bar_and_match_tool_panel() {
    let drag_steps = |n: &NumericControl| -> Vec<f32> {
        [0.0_f64, 0.25, 0.5, 0.75, 1.0]
            .into_iter()
            .map(|t| {
                let raw = n.min + (n.max - n.min) * t;
                (if n.digits == 0 { raw.round().clamp(n.min, n.max) } else { raw }) as f32
            })
            .collect()
    };
    let read_bar_numeric = |s: &UiSession<Recorder>, id: &str| -> f32 {
        s.state.settings_bar.as_ref().unwrap().entries.iter().filter_map(|e| e.item.as_ref()).find_map(|item| match &item.option {
            ToolOption::Numeric(f) if f.id == id => Some(f.value),
            ToolOption::Range { bounds, .. } => bounds.iter().find(|f| f.id == id).map(|f| f.value),
            _ => None,
        }).unwrap_or_else(|| panic!("bar numeric {id} missing"))
    };
    let read_tool_numeric = |s: &UiSession<Recorder>, id: &str| -> f32 {
        s.state.tool_settings.iter().find(|f| f.id == id)
            .unwrap_or_else(|| panic!("tool numeric {id} missing"))
            .value
    };

    let mut gesture_id = 100_u64;
    let mut visited_keys = std::collections::BTreeSet::new();
    let cases: Vec<(&str, &str, Vec<UiAction>)> = vec![
        ("fill", "fill", vec![
            UiAction::Invoke { command: CommandId::Fill },
            UiAction::Invoke { command: CommandId::EdgesGrowShrink },
        ]),
        ("lasso_fill", "lasso_fill", vec![UiAction::Invoke { command: CommandId::LassoFill }]),
        ("enclose_fill", "enclose_fill", vec![
            UiAction::Invoke { command: CommandId::EncloseFill },
            UiAction::Invoke { command: CommandId::EdgesGrowShrink },
        ]),
        ("paint_unfilled", "paint_unfilled", vec![
            UiAction::Invoke { command: CommandId::PaintUnfilled },
            UiAction::Invoke { command: CommandId::EdgesGrowShrink },
        ]),
        ("gradient", "gradient", vec![
            UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } } },
        ]),
        ("figure/line/raster", "figure/line", vec![
            UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Line, paint: FigurePaint::Outline } } },
        ]),
        ("figure/line/vector", "figure/line", vec![
            UiAction::Invoke { command: CommandId::NewVectorLayer },
            UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Line, paint: FigurePaint::Outline } } },
        ]),
        ("figure/rectangle/raster", "figure/rectangle", vec![
            UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline } } },
        ]),
        ("figure/rectangle/vector", "figure/rectangle", vec![
            UiAction::Invoke { command: CommandId::NewVectorLayer },
            UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline } } },
        ]),
        ("figure/ellipse/raster", "figure/ellipse", vec![
            UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Ellipse, paint: FigurePaint::Outline } } },
        ]),
        ("figure/path/raster", "figure/path", vec![
            UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline } } },
        ]),
        ("figure/polygon/raster", "figure/polygon", vec![
            UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Polygon, paint: FigurePaint::Outline } } },
        ]),
        ("figure/star/raster", "figure/star", vec![
            UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Star, paint: FigurePaint::Outline } } },
        ]),
        ("ruler", "ruler", vec![
            UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Straight } } },
        ]),
        ("vector_eraser", "vector_eraser", vec![
            UiAction::Invoke { command: CommandId::NewVectorLayer },
            UiAction::Invoke { command: CommandId::Eraser },
            UiAction::Invoke { command: CommandId::EraseTouchedPart },
        ]),
    ];

    for (label, expected_key, setup) in cases {
        let mut bar_s = sketch_session();
        let mut panel_s = session(Platform::Gtk);
        for action in &setup {
            bar_s.dispatch(action.clone()).unwrap();
            panel_s.dispatch(action.clone()).unwrap();
        }
        let bar = bar_s.state.settings_bar.as_ref().unwrap_or_else(|| panic!("{label}: missing settings bar")).clone();
        assert_eq!(bar.key.as_deref(), Some(expected_key), "{label}: unexpected bar key");
        visited_keys.insert(expected_key);

        let mut fields: Vec<(String, NumericControl, bool)> = Vec::new();
        for entry in &bar.entries {
            let Some(item) = entry.item.as_ref() else { continue };
            match &item.option {
                ToolOption::Numeric(f) => fields.push((f.id.into(), f.numeric.clone(), entry.visible)),
                ToolOption::Range { bounds, .. } => {
                    for f in bounds {
                        fields.push((f.id.into(), f.numeric.clone(), entry.visible));
                    }
                }
                _ => {}
            }
        }
        for (id, numeric, visible) in fields {
            gesture_id += 1;
            let gid = gesture_id;
            let steps = drag_steps(&numeric);
            let ctx = bar_s.state.settings_bar.as_ref().unwrap().context;
            let bar_undo_before = bar_s.engine.undo_len();
            let panel_undo_before = panel_s.engine.undo_len();
            let last = *steps.last().unwrap();
            let seq: Vec<(ContactPhase, f32)> = std::iter::once((ContactPhase::Down, steps[0]))
                .chain(steps.iter().copied().map(|v| (ContactPhase::Move, v)))
                .chain(std::iter::once((ContactPhase::Up, last)))
                .collect();
            for (phase, value) in seq {
                bar_s.dispatch(UiAction::CanvasBarEdit {
                    context: ctx,
                    action: Box::new(UiAction::ToolSettingContact {
                        id: id.clone(),
                        value: Some(value),
                        phase,
                        gesture_id: gid,
                    }),
                }).unwrap_or_else(|e| panic!("{label}/{id} (visible={visible}) {phase:?} {value}: {e}"));
                assert_eq!(
                    bar_s.state.settings_bar.as_ref().map(|b| b.context),
                    Some(ctx),
                    "{label}/{id} (visible={visible}) retired its bar during {phase:?} at {value}"
                );
                panel_s.dispatch(UiAction::ToolSettingContact {
                    id: id.clone(),
                    value: Some(value),
                    phase,
                    gesture_id: gid,
                }).unwrap();
            }
            assert!(
                (read_bar_numeric(&bar_s, &id) - last).abs() <= 1e-3,
                "{label}/{id} (visible={visible}): expected {last}, got {}",
                read_bar_numeric(&bar_s, &id)
            );
            assert!(
                (read_tool_numeric(&panel_s, &id) - last).abs() <= 1e-3,
                "{label}/{id}: panel expected {last}, got {}",
                read_tool_numeric(&panel_s, &id)
            );
            assert_eq!(
                bar_s.engine.undo_len() - bar_undo_before,
                panel_s.engine.undo_len() - panel_undo_before,
                "{label}/{id}: bar undo delta must match tool panel"
            );
        }

        if expected_key == "gradient" {
            let target_bar = GradientDestination::Tool { epoch: bar_s.state.document_file.epoch };
            let target_panel = GradientDestination::Tool { epoch: panel_s.state.document_file.epoch };
            let ctx = bar_s.state.settings_bar.as_ref().unwrap().context;
            let bar_undo_before = bar_s.engine.undo_len();
            let panel_undo_before = panel_s.engine.undo_len();
            bar_s.dispatch(UiAction::CanvasBarEdit {
                context: ctx,
                action: Box::new(target_bar.edit_action(
                    GradientEdit::Stop { index: None, position: 0.15, color: None, remove: false },
                    Some(ContactPhase::Down),
                )),
            }).unwrap();
            panel_s.dispatch(target_panel.edit_action(
                GradientEdit::Stop { index: None, position: 0.15, color: None, remove: false },
                Some(ContactPhase::Down),
            )).unwrap();
            assert_eq!(bar_s.state.settings_bar.as_ref().map(|b| b.context), Some(ctx));
            for (phase, pos) in [
                (ContactPhase::Move, 0.25_f32),
                (ContactPhase::Move, 0.50),
                (ContactPhase::Move, 0.75),
                (ContactPhase::Up, 0.85),
            ] {
                bar_s.dispatch(UiAction::CanvasBarEdit {
                    context: ctx,
                    action: Box::new(target_bar.edit_action(
                        GradientEdit::Stop { index: Some(1), position: pos, color: None, remove: false },
                        Some(phase),
                    )),
                }).unwrap();
                assert_eq!(bar_s.state.settings_bar.as_ref().map(|b| b.context), Some(ctx), "gradient stop {phase:?} at {pos} retired bar");
                panel_s.dispatch(target_panel.edit_action(
                    GradientEdit::Stop { index: Some(1), position: pos, color: None, remove: false },
                    Some(phase),
                )).unwrap();
            }
            assert!(bar_s.layer_interaction.gradient_before.is_none());
            assert!((bar_s.tool_gradient().stops[1].position - 0.85).abs() <= 1e-4);
            assert_eq!(bar_s.tool_gradient().stops, panel_s.tool_gradient().stops);
            assert_eq!(bar_s.engine.undo_len() - bar_undo_before, panel_s.engine.undo_len() - panel_undo_before);
        }

        if expected_key == "vector_eraser" {
            let size_numeric = bar_s.state.tool_settings.iter().find(|f| f.id == "size").expect("vector eraser size").numeric.clone();
            let steps = drag_steps(&size_numeric);
            let ctx = bar_s.state.settings_bar.as_ref().unwrap().context;
            let bar_undo_before = bar_s.engine.undo_len();
            let panel_undo_before = panel_s.engine.undo_len();
            gesture_id += 1;
            let gid = gesture_id;
            let last = *steps.last().unwrap();
            let seq: Vec<(ContactPhase, f32)> = std::iter::once((ContactPhase::Down, steps[0]))
                .chain(steps.iter().copied().map(|v| (ContactPhase::Move, v)))
                .chain(std::iter::once((ContactPhase::Up, last)))
                .collect();
            for (phase, value) in seq {
                bar_s.dispatch(UiAction::ToolbarEdit {
                    context: bar_s.state.toolbar_context(),
                    action: Box::new(UiAction::ToolSettingContact {
                        id: "size".into(),
                        value: Some(value),
                        phase,
                        gesture_id: gid,
                    }),
                }).unwrap();
                assert_eq!(bar_s.state.settings_bar.as_ref().map(|b| b.context), Some(ctx), "vector eraser size {phase:?} at {value} retired bar");
                panel_s.dispatch(UiAction::ToolSettingContact {
                    id: "size".into(),
                    value: Some(value),
                    phase,
                    gesture_id: gid,
                }).unwrap();
            }
            assert!((read_tool_numeric(&bar_s, "size") - last).abs() <= 1e-3);
            assert!((read_tool_numeric(&panel_s, "size") - last).abs() <= 1e-3);
            assert_eq!(bar_s.engine.undo_len() - bar_undo_before, panel_s.engine.undo_len() - panel_undo_before);
        }
    }

    assert_eq!(
        visited_keys.into_iter().collect::<Vec<_>>(),
        vec![
            "enclose_fill", "figure/ellipse", "figure/line", "figure/path", "figure/polygon",
            "figure/rectangle", "figure/star", "fill", "gradient", "lasso_fill", "paint_unfilled",
            "ruler", "vector_eraser",
        ]
    );
}


