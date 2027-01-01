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
    for kind in [RulerKind::Straight, RulerKind::Radial, RulerKind::Symmetry] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind } } }).unwrap();
        let (key, entries) = s.state.settings_bar_items().expect("ruler settings");
        assert_eq!(key, "ruler");
        let visible: Vec<_> = entries.iter().filter(|e| e.visible).map(|e| e.id.as_str()).collect();
        assert_eq!(visible, vec!["snap_rulers", "straight-parallel", "ellipse-circle", "ellipse-rings", "ruler-guide", "show_rulers", "delete_ruler"]);
        let shown: Vec<_> = entries.iter().filter(|e| e.visible && e.item.is_some()).map(|e| e.id.as_str()).collect();
        let expected = if kind == RulerKind::Straight {
            vec!["snap_rulers", "straight-parallel", "show_rulers", "delete_ruler"]
        } else {
            vec!["snap_rulers", "show_rulers", "delete_ruler"]
        };
        assert_eq!(shown, expected);
    }
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Ellipse } } }).unwrap();
    let (_, entries) = s.state.settings_bar_items().expect("ellipse ruler settings");
    let shown: Vec<_> = entries.iter().filter(|e| e.visible && e.item.is_some()).map(|e| e.id.as_str()).collect();
    assert_eq!(shown, vec!["snap_rulers", "ellipse-circle", "ellipse-rings", "ruler-guide", "show_rulers", "delete_ruler"]);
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
        ("figure_square", true, true),
        ("perspective-face", true, false),
    ]);
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline } } }).unwrap();
    let (_, outlined) = s.state.settings_bar_items().expect("outlined rectangle");
    assert_eq!(outlined.iter().map(|e| (e.id.as_str(), e.visible, e.item.is_some())).collect::<Vec<_>>(), vec![
        ("figure_corner_radius", true, true),
        ("size", false, true),
        ("figure-mode", true, true),
        ("opacity", true, true),
        ("figure_square", true, true),
        ("perspective-face", true, false),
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

    invoke(&mut s, CommandId::DrawingBrush);
    assert!(s.state.settings_bar.as_ref().and_then(|b| b.key.as_deref()).is_some_and(|k| k.starts_with("brush/")));
    invoke(&mut s, CommandId::Hand);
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

    let set_tol = s.test_wrap_control(ControlSurface::SettingsBar, UiAction::SetToolSetting { id: "tolerance".into(), value: 0.42 }).unwrap();
    test_support::LAYOUT_RESOLVES.with(|count| count.set(0));
    s.dispatch(set_tol).unwrap();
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
    let tol_ref = snap3.controls.find_action(ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: "tolerance".into(), value: 0.0 }).unwrap();
    let cid = UiSession::<Recorder>::test_contact_id(7);
    s.dispatch(ControlInput::down(tol_ref, cid, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "tolerance".into(), phase: ContactPhase::Down, value: Some(0.42), gesture_id: 0 })).unwrap();
    test_support::LAYOUT_RESOLVES.with(|count| count.set(0));
    let drag_change = s.dispatch(ControlInput::moved(cid, UiAction::ToolSettingContact { id: "tolerance".into(), phase: ContactPhase::Move, value: Some(0.65), gesture_id: 0 })).unwrap();
    assert_eq!(test_support::LAYOUT_RESOLVES.with(|count| count.get()), paint_resolves);
    assert_eq!(s.settings_bar_presentation().unwrap().layout.unwrap().bounds, drag_before);
    let snap4 = snap3.publish_session(&mut s, drag_change, 4);
    let after_menu_ptr = snap4.canvas_bar_menu(cmd_measure.context, CanvasBarMenuId::More).map(|m| m as *const _);
    assert_eq!(before_menu_ptr, after_menu_ptr);
    s.dispatch(ControlInput::up(cid, UiAction::ToolSettingContact { id: "tolerance".into(), phase: ContactPhase::Up, value: Some(0.65), gesture_id: 0 })).unwrap();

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
    let set_tol2 = s.test_wrap_control(ControlSurface::SettingsBar, UiAction::SetToolSetting { id: "tolerance".into(), value: 0.25 }).unwrap();
    test_support::LAYOUT_RESOLVES.with(|count| count.set(0));
    s.dispatch(set_tol2).unwrap();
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
    let _ctx = s.state.settings_bar.as_ref().unwrap().context;

    let step = UiAction::StepToolSetting { id: "figure_corners".into(), steps: 1. };
    let wrapped_step = s.test_controls().wrap_action(ControlSurface::SettingsBar, step).expect("settings bar offers figure_corners step");
    let before_corners = s.state.tool_settings.iter().find(|f| f.id == "figure_corners").unwrap().value;
    s.dispatch(wrapped_step).unwrap();
    let after_corners = s.state.tool_settings.iter().find(|f| f.id == "figure_corners").unwrap().value;
    assert_eq!(after_corners, before_corners + 1.);

    let hidden_opacity = s.test_wrap_control(ControlSurface::SettingsBar, UiAction::SetToolSetting { id: "opacity".into(), value: 0.5 }).unwrap();
    s.dispatch(hidden_opacity).unwrap();
    let foreign = UiAction::SetToolSetting { id: "tolerance".into(), value: 0.5 };
    assert!(s.test_controls().wrap_action(ControlSurface::SettingsBar, foreign).is_none());

    let opacity_ref = s.test_controls().find_action(ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: "opacity".into(), value: 0.0 }).unwrap();
    let stale_ref = ControlRef { revision: opacity_ref.revision + 99, ..opacity_ref };
    let opacity_before = s.state.tool_settings.iter().find(|f| f.id == "opacity").unwrap().value;
    let stale_change = s.dispatch(ControlInput::activate(stale_ref, UiAction::SetToolSetting { id: "opacity".into(), value: 0.3 })).unwrap();
    assert_eq!(stale_change.regions, 0);
    assert!(s.state.notice.is_none());
    assert_eq!(s.state.tool_settings.iter().find(|f| f.id == "opacity").unwrap().value, opacity_before);
    let late_cancel = s.dispatch(ControlInput::cancel(UiSession::<Recorder>::test_contact_id(19))).unwrap();
    assert_eq!(late_cancel.regions, 0);

    let wrapped_brush = s.test_wrap_control(ControlSurface::SettingsBar, UiAction::SetToolSetting { id: "size".into(), value: 24. }).unwrap();
    let UiAction::Control { input: ref brush_input } = wrapped_brush else { panic!("wrapped control") };
    assert!(super::deferred_edits::configures_brush(s.preview_control_action(brush_input).unwrap()));

    let all_off = vec![
        BarEntry { id: "figure-mode".into(), visible: false },
        BarEntry { id: "figure_square".into(), visible: false },
        BarEntry { id: "perspective-face".into(), visible: false },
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
        mode: BarMode::Standard,
        resettable: false,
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
                reset: None,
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

    for kind in [RulerKind::Straight, RulerKind::Radial, RulerKind::Symmetry] {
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

    let act1 = s.test_wrap_control(ControlSurface::SettingsBar, UiAction::SetToolSetting { id: "tolerance".into(), value: 0.42 }).unwrap();
    s.dispatch(act1).unwrap();
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, initial_ctx);

    let act2 = s.test_wrap_control(ControlSurface::SettingsBar, UiAction::Invoke { command: CommandId::CloseGapsOff }).unwrap();
    s.dispatch(act2).unwrap();
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, initial_ctx);

    let mut editing = s.editing_state();
    editing.region_gap_reach = Some(64);
    editing.region_close_gaps = true;
    s.restore_editing(editing).unwrap();
    let reached_ctx = s.state.settings_bar.as_ref().unwrap().context;
    assert_ne!(reached_ctx, initial_ctx);

    let act3 = s.test_wrap_control(ControlSurface::SettingsBar, UiAction::Invoke { command: CommandId::CloseGapsAuto }).unwrap();
    s.dispatch(act3).unwrap();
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
    assert_eq!(slider_count, 4, "all four ordinary sliders fit on a wide bar: {:?}", wide.items);
    assert!(wide.items.iter().any(|e| e.id == "grain_depth"));

    let shrunk = fit_settings_bar_in(&bar, &measure, 360., true);
    let shrunk_sliders = shrunk.items.iter().filter(|e| matches!(e.id.as_str(), "opacity" | "tolerance" | "edge_offset" | "grain_depth")).count();
    assert_eq!(shrunk_sliders, 3, "shrinking fits three sliders in prefix order on 360 px: {:?}", shrunk.items);
    assert_eq!(shrunk.items.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["opacity", "tolerance", "edge_offset"]);

    let narrow = fit_settings_bar_in(&bar, &measure, 260., true);
    let narrow_sliders = narrow.items.iter().filter(|e| matches!(e.id.as_str(), "opacity" | "tolerance" | "edge_offset" | "grain_depth")).count();
    assert!((1..3).contains(&narrow_sliders), "narrow bar leaves sliders that do not fit out: {:?}", narrow.items);
    assert!(narrow.more.width > 0., "More stays present when sliders are left out");

    s.dispatch(UiAction::Customize {
        action: CustomizationAction::ResetBarSettings { key: "fill".into() },
    }).unwrap();
    assert!(!s.state.workspace.layout.bar_settings.contains_key("fill"));
}

#[test]
fn sketch_selection_tools_reach_every_setting_on_bar_and_retire_tool_settings_box_and_phone_button() {
    let desktop = sketch_session();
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
    assert_eq!(select_drawer.picker, Some(DrawerPicker::Select));
    assert!(select_drawer.columns.is_empty());

    for control in [
        ToolbarControl::ToolSlot { slot: ToolSlotId::Drawing },
        ToolbarControl::ToolSlot { slot: ToolSlotId::Marquee },
    ] {
        let drawer = ContentDrawer::for_control_in(control, DrawerAnchor::Header { id: 1 }, true).unwrap();
        assert!(!drawer.panels().any(|p| p == Panel::ToolSettings), "{control:?} drops ToolSettings in fixed layouts");
    }
    assert!(ContentDrawer::for_control_in(ToolbarControl::Command { command: CommandId::ScaleRotate }, DrawerAnchor::Header { id: 1 }, true).is_err());
    let eyedropper = ContentDrawer::for_control_in(ToolbarControl::ColorPicker, DrawerAnchor::Header { id: 1 }, true).unwrap();
    assert_eq!(eyedropper.columns, vec![vec![Panel::ToolSettings]]);

    let collect_menu_actions = |sections: &[Vec<ContextMenuItem>]| -> Vec<UiAction> {
        fn visit(items: &[ContextMenuItem], out: &mut Vec<UiAction>) {
            for item in items {
                if let Some(action) = &item.action {
                    out.push(action.clone());
                }
                for section in &item.sections {
                    visit(section, out);
                }
            }
        }
        let mut out = Vec::new();
        for section in sections {
            visit(section, &mut out);
        }
        out
    };

    let assert_options_reachable = |s: &mut UiSession<Recorder>, tag: &str, brush_drawer: bool| {
        let mut bar_numeric: std::collections::BTreeSet<&'static str> = std::collections::BTreeSet::new();
        let mut bar_choices: std::collections::BTreeSet<&'static str> = std::collections::BTreeSet::new();
        let mut bar_ranges: std::collections::BTreeSet<&'static str> = std::collections::BTreeSet::new();
        let mut bar_checklists: std::collections::BTreeSet<&'static str> = std::collections::BTreeSet::new();
        let mut bar_commands: std::collections::HashSet<CommandId> = std::collections::HashSet::new();
        let mut drawer_tools: Vec<LayerCanvasTool> = Vec::new();
        let mut has_gradient = false;

        let phone = s.phone_layout().is_some();
        let fill_drawer_openable = if phone {
            s.state.effective_phone_grid().tiles.iter()
                .any(|t| t.kind.control().and_then(|c| c.drawer_picker_in(true)) == Some(DrawerPicker::FillAndShape))
        } else {
            s.state.workspace.layout.header.entries().any(|e| match e.item {
                HeaderItem::Tool { control } => control.drawer_picker_in(true) == Some(DrawerPicker::FillAndShape),
                _ => false,
            })
        };
        if fill_drawer_openable {
            for slot in [ToolSlotId::Fill, ToolSlotId::Gradient, ToolSlotId::Figure, ToolSlotId::Ruler] {
                for &variant in slot.variants() {
                    if let UiAction::Layer { action: LayerAction::Tool { tool } } = s.variant_action(variant) {
                        drawer_tools.push(tool);
                    }
                }
            }
        }

        let mut record_option = |opt: &ToolOption| match opt {
            ToolOption::Numeric(f) => { bar_numeric.insert(f.id); }
            ToolOption::Range { id, bounds, .. } => {
                bar_ranges.insert(id);
                bar_numeric.insert(bounds[0].id);
                bar_numeric.insert(bounds[1].id);
            }
            ToolOption::Choice { id, items, .. } => {
                bar_choices.insert(id);
                if items.len() == 1 { bar_checklists.insert(id); }
                for item in items {
                    if let UiAction::Invoke { command } = item.action {
                        bar_commands.insert(command);
                    }
                }
            }
            ToolOption::Checklist { id, .. } | ToolOption::Button { id, .. } => { bar_checklists.insert(id); }
            ToolOption::Gradient(_) => { has_gradient = true; }
            ToolOption::Action { state, .. } => { bar_commands.insert(state.id); }
            ToolOption::Property { .. } | ToolOption::Levels { .. } => {}
        };

        if let Some(bar) = &s.state.settings_bar {
            for entry in &bar.entries {
                if let Some(item) = &entry.item {
                    record_option(&item.option);
                }
            }
        }
        if let Some(bar) = s.state.canvas_bar.clone() {
            for item in bar.items.iter().chain(&bar.completion) {
                record_option(&item.option);
            }
            drop(record_option);
            let controls = s.test_controls();
            for item in bar.items.iter().chain(&bar.completion) {
                if let Some(menu) = s.canvas_bar_item_menu(bar.context, item) {
                    for action in collect_menu_actions(&menu.sections) {
                        let inner = match &action {
                            UiAction::Control { input } => s.preview_control_action(input).cloned(),
                            other => Some(other.clone()),
                        };
                        if let Some(UiAction::Invoke { command }) = inner {
                            bar_commands.insert(command);
                        }
                    }
                }
            }
            if let Some(more) = s.canvas_bar_menu(bar.context, bar.items.len()) {
                for action in collect_menu_actions(&more.sections) {
                    match &action {
                        UiAction::Invoke { command } => { bar_commands.insert(*command); }
                        UiAction::Control { input: ControlInput::OpenEditor { source } } => {
                            if let Some((_, group)) = controls.open_bar_editor(*source) {
                                for &id in group.setting_ids() {
                                    bar_numeric.insert(id);
                                }
                                for &id in group.option_ids() {
                                    bar_choices.insert(id);
                                    bar_checklists.insert(id);
                                }
                            }
                        }
                        UiAction::Control { input } => {
                            match s.preview_control_action(input) {
                                Some(UiAction::Invoke { command }) => { bar_commands.insert(*command); }
                                Some(UiAction::Ruler { action: RulerAction::Layer { .. } }) => { bar_choices.insert("ruler-layer"); }
                                Some(UiAction::Ruler { action: RulerAction::PerspectiveDirection { .. } }) => { bar_checklists.insert("perspective-directions"); }
                                Some(UiAction::Ruler { action: RulerAction::PerspectiveEdge { .. } }) => { bar_choices.insert("perspective-edge-sets"); }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if brush_drawer {
            let phone = s.phone_layout().is_some();
            if phone {
                let tiles = s.state.effective_phone_grid().tiles.clone();
                if crate::BrushSetFamily::of_tool(s.state.brush.tool) == Some(crate::BrushSetFamily::Sculpt) {
                    s.dispatch(UiAction::Phone {
                        action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: crate::BrushSetFamily::Sculpt } },
                    }).unwrap();
                } else {
                    let open_control = if s.is_erasing() {
                        ToolbarControl::Command { command: CommandId::Eraser }
                    } else {
                        ToolbarControl::Command { command: CommandId::DrawingBrush }
                    };
                    let tile = tiles.iter().find(|t| t.kind == crate::PhoneTileKind::Control(open_control))
                        .unwrap_or_else(|| panic!("{tag}: phone Sketch missing {open_control:?}"))
                        .id;
                    s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile } }).unwrap();
                    if s.state.customization.drawer.is_none() {
                        s.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile } }).unwrap();
                    }
                }
                let drawer = s.state.customization.drawer.as_ref().unwrap_or_else(|| panic!("{tag}: phone brush drawer failed to open"));
                let pres = s.state.tool_panel_presentation(Panel::Brushes, Some(drawer));
                let edit = UiAction::Invoke { command: CommandId::EditBrush };
                assert!(
                    drawer.brush_family().is_some()
                        || (pres.edit == Some(&edit)
                            && pres.subtools.iter().any(|item| item.selected && item.tap_action.as_ref() == Some(&edit))),
                    "{tag}: phone brush drawer cannot reach EditBrush"
                );
            } else {
                let cmd = if s.is_erasing() {
                    CommandId::Eraser
                } else if crate::BrushSetFamily::of_tool(s.state.brush.tool) == Some(crate::BrushSetFamily::Sculpt) {
                    CommandId::Sculpt
                } else {
                    CommandId::DrawingBrush
                };
                let anchor = s.state.workspace.layout.header.entries().find_map(|e| {
                    (e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: cmd } })
                        .then_some(DrawerAnchor::Header { id: e.id })
                }).unwrap_or_else(|| panic!("{tag}: desktop Sketch header missing {cmd:?}"));
                let drawer = ContentDrawer::for_control_in(ToolbarControl::Command { command: cmd }, anchor, true).unwrap();
                assert!(drawer.brush_family().is_some(), "{tag}: desktop {cmd:?} opens brush drawer");
            }
            if s.brush_editable() {
                if s.state.brush_settings.as_ref().is_none_or(|v| v.page != crate::LibraryPage::Brush) {
                    invoke(s, CommandId::EditBrush);
                }
                let view = s.state.brush_settings.as_ref().unwrap_or_else(|| panic!("{tag}: BrushSettings failed to open"));
                assert_eq!(view.page, crate::LibraryPage::Brush, "{tag}: EditBrush opens editor page");
                bar_commands.insert(CommandId::EditBrush);
                bar_commands.insert(CommandId::ResetBrush);
                bar_commands.insert(CommandId::EditLastStroke);
                for group in &view.sections {
                    for row in &group.rows {
                        bar_numeric.insert(row.setting.id);
                    }
                    for choice in &group.choices {
                        if let ToolOption::Choice { id, items, .. } = &choice.option {
                            bar_choices.insert(id);
                            for item in items {
                                if let UiAction::Invoke { command } = item.action {
                                    bar_commands.insert(command);
                                }
                            }
                        }
                    }
                    for action in &group.actions {
                        bar_commands.insert(action.command);
                    }
                }
                if s.state.brush_settings.is_some() {
                    invoke(s, CommandId::EditBrush);
                }
            }
        }

        for opt in s.state.tool_setting_options() {
            match opt {
                ToolOption::Numeric(field) => {
                    assert!(bar_numeric.contains(field.id), "{tag}: unreachable numeric {}", field.id);
                }
                ToolOption::Action { state, .. } if !state.enabled => {}
                ToolOption::Action { state, .. } => {
                    assert!(bar_commands.contains(&state.id), "{tag}: unreachable action {:?}", state.id);
                }
                ToolOption::Choice { id, items, .. } => {
                    let all_items_reachable = !items.is_empty()
                        && items.iter().all(|item| match &item.action {
                            UiAction::Invoke { command } => bar_commands.contains(command),
                            UiAction::Layer { action: LayerAction::Tool { tool } } => drawer_tools.contains(tool),
                            _ => false,
                        });
                    assert!(
                        bar_choices.contains(id) || all_items_reachable,
                        "{tag}: unreachable choice {id}",
                    );
                }
                ToolOption::Range { id, .. } => {
                    assert!(bar_ranges.contains(id), "{tag}: unreachable range {id}");
                }
                ToolOption::Checklist { id, .. } | ToolOption::Button { id, .. } => {
                    assert!(bar_checklists.contains(id), "{tag}: unreachable checklist {id}");
                }
                ToolOption::Gradient(_) => {
                    assert!(has_gradient, "{tag}: unreachable gradient");
                }
                ToolOption::Property { .. } | ToolOption::Levels { .. } => {}
            }
        }
    };

    let make_sketch = |phone: bool, vector: bool| -> UiSession<Recorder> {
        let mut s = session(Platform::Gtk);
        s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
        if phone {
            s.set_viewport([412., 891.], [412, 891]).unwrap();
            s.try_mutate_session(|m| {
                m.workspace.layout.set_phone_tool_settings_bar(WorkspacePreset::Painter, true);
                m.workspace.layout.insert_phone_tools(
                    WorkspacePreset::Painter,
                    None,
                    &[ToolbarControl::ToolSlot { slot: ToolSlotId::Fill }],
                )
            }).unwrap();
        } else {
            s.set_viewport([1280., 800.], [1280, 800]).unwrap();
        }
        if vector {
            invoke(&mut s, CommandId::NewVectorLayer);
            let a = surface_at(&s, [200., 200.]);
            let b = surface_at(&s, [420., 260.]);
            press(&mut s, 1, &[a, b]);
        }
        s
    };

    let all_tools = [
        LayerCanvasTool::Paint,
        LayerCanvasTool::Move,
        LayerCanvasTool::EditPoints,
        LayerCanvasTool::CorrectLine,
        LayerCanvasTool::Transform,
        LayerCanvasTool::Crop,
        LayerCanvasTool::RefineEdge,
        LayerCanvasTool::Select,
        LayerCanvasTool::Selection { kind: SelectionTool::Rectangle },
        LayerCanvasTool::Selection { kind: SelectionTool::Ellipse },
        LayerCanvasTool::Selection { kind: SelectionTool::Polygon },
        LayerCanvasTool::Selection { kind: SelectionTool::Tonal },
        LayerCanvasTool::Selection { kind: SelectionTool::Brush },
        LayerCanvasTool::SelectColor { source: RegionSource::Auto },
        LayerCanvasTool::LassoFill,
        LayerCanvasTool::EncloseFill { source: RegionSource::Auto },
        LayerCanvasTool::PaintUnfilled { source: RegionSource::Auto },
        LayerCanvasTool::Hand,
        LayerCanvasTool::Zoom,
        LayerCanvasTool::RotateView,
        LayerCanvasTool::PickVisible,
        LayerCanvasTool::PickLayer,
        LayerCanvasTool::Region { fill: true, source: RegionSource::Auto },
        LayerCanvasTool::Region { fill: false, source: RegionSource::Auto },
        LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear },
        LayerCanvasTool::Figure { shape: FigureShape::Line, paint: FigurePaint::Outline },
        LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline },
        LayerCanvasTool::Figure { shape: FigureShape::Ellipse, paint: FigurePaint::Outline },
        LayerCanvasTool::Figure { shape: FigureShape::Polygon, paint: FigurePaint::Outline },
        LayerCanvasTool::Figure { shape: FigureShape::Star, paint: FigurePaint::Outline },
        LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Outline },
        LayerCanvasTool::Ruler { kind: RulerKind::Straight },
        LayerCanvasTool::Text,
        LayerCanvasTool::Balloon,
    ];

    for phone in [false, true] {
        let host_tag = if phone { "phone" } else { "desktop" };
        if phone {
            let mut s = session(Platform::Gtk);
            s.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
            s.set_viewport([412., 891.], [412, 891]).unwrap();
            assert!(!s.tool_settings_bar_shown());
            assert!(s.state.settings_bar.is_none());
        }
        for vector in [false, true] {
            let layer_tag = if vector { "vector" } else { "paint" };
            for tool in all_tools {
                let tag = format!("{host_tag}/{layer_tag}/{tool:?}");
                match tool {
                    LayerCanvasTool::Paint => {
                        let brushes: Vec<(&str, UiAction)> = if vector {
                            vec![
                                ("Pen", UiAction::Invoke { command: CommandId::Pen }),
                                ("Eraser", UiAction::Invoke { command: CommandId::Eraser }),
                            ]
                        } else {
                            vec![
                                ("Pen", UiAction::Invoke { command: CommandId::Pen }),
                                ("Acrylic", UiAction::SelectBrush { id: DefaultBrushPreset::AcrylicRound as u32 }),
                                ("Watercolor", UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }),
                                ("Blend", UiAction::Invoke { command: CommandId::Blend }),
                                ("Eraser", UiAction::Invoke { command: CommandId::Eraser }),
                                ("Clone", UiAction::Invoke { command: CommandId::Clone }),
                                ("SpotHeal", UiAction::Invoke { command: CommandId::SpotHeal }),
                            ]
                        };
                        for (name, action) in brushes {
                            let mut s = make_sketch(phone, vector);
                            s.dispatch(action).unwrap();
                            let vector_eraser = vector && name == "Eraser";
                            assert_options_reachable(&mut s, &format!("{tag}/{name}"), !vector_eraser);
                        }
                    }
                    LayerCanvasTool::Move => {
                        let mut s = make_sketch(phone, vector);
                        invoke(&mut s, CommandId::Move);
                        assert_options_reachable(&mut s, &format!("{tag}/idle"), false);
                        if vector {
                            invoke(&mut s, CommandId::SelectAll);
                            let mut s2 = make_sketch(phone, true);
                            invoke(&mut s2, CommandId::Move);
                            let p = surface_at(&s2, [310., 230.]);
                            press(&mut s2, 10, &[p, p]);
                            assert_eq!(s2.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::VectorPaths), "{tag}/selected");
                            assert_options_reachable(&mut s2, &format!("{tag}/vector-paths"), false);
                        } else {
                            invoke(&mut s, CommandId::SelectAll);
                            assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Selection), "{tag}/selection");
                            assert_options_reachable(&mut s, &format!("{tag}/selection"), false);
                        }
                        let mut g = make_sketch(phone, vector);
                        g.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Straight } } }).unwrap();
                        let a = surface_at(&g, [200., 200.]);
                        let b = surface_at(&g, [420., 200.]);
                        press(&mut g, 20, &[a, b]);
                        invoke(&mut g, CommandId::Move);
                        assert_eq!(g.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Guide), "{tag}/guide");
                        assert_options_reachable(&mut g, &format!("{tag}/guide"), false);
                    }
                    LayerCanvasTool::EditPoints => {
                        let mut s = make_sketch(phone, vector);
                        let _ = s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool } });
                        assert_options_reachable(&mut s, &format!("{tag}/idle"), false);
                        if vector {
                            invoke(&mut s, CommandId::Move);
                            let p = surface_at(&s, [310., 230.]);
                            press(&mut s, 30, &[p, p]);
                            invoke(&mut s, CommandId::EditPoints);
                            assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::VectorPoints), "{tag}/points");
                            assert_options_reachable(&mut s, &format!("{tag}/points"), false);
                        }
                    }
                    LayerCanvasTool::CorrectLine => {
                        let mut s = make_sketch(phone, vector);
                        invoke(&mut s, CommandId::CorrectLine);
                        assert_options_reachable(&mut s, &format!("{tag}/thicken"), false);
                        s.dispatch(UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode: CorrectLineMode::Redraw } }).unwrap();
                        assert_options_reachable(&mut s, &format!("{tag}/redraw"), false);
                    }
                    LayerCanvasTool::Transform => {
                        if !vector {
                            for mode_cmd in [CommandId::TransformFree, CommandId::TransformDistort, CommandId::TransformWarp] {
                                let mut s = make_sketch(phone, false);
                                let p = surface_at(&s, [200., 200.]);
                                let q = surface_at(&s, [260., 260.]);
                                press(&mut s, 40, &[p, q]);
                                invoke(&mut s, CommandId::ScaleRotate);
                                invoke(&mut s, mode_cmd);
                                assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Transform), "{tag}/{mode_cmd:?}");
                                assert_options_reachable(&mut s, &format!("{tag}/{mode_cmd:?}"), false);
                            }
                            let mut s = make_sketch(phone, false);
                            invoke(&mut s, CommandId::SelectAll);
                            invoke(&mut s, CommandId::TransformSelectionOutline);
                            assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Transform), "{tag}/outline");
                            assert_options_reachable(&mut s, &format!("{tag}/outline"), false);
                        } else {
                            let mut s = make_sketch(phone, true);
                            invoke(&mut s, CommandId::ScaleRotate);
                            assert_eq!(s.layer_interaction.tool, LayerCanvasTool::Move, "{tag}: vector uses Move");
                            assert_options_reachable(&mut s, &format!("{tag}/vector"), false);
                        }
                    }
                    LayerCanvasTool::Crop => {
                        let mut s = make_sketch(phone, vector);
                        invoke(&mut s, CommandId::Crop);
                        assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Crop), "{tag}");
                        assert_options_reachable(&mut s, &tag, false);
                    }
                    LayerCanvasTool::RefineEdge => {
                        let mut s = make_sketch(phone, vector);
                        s.layer_edit(canvas_bar_selection_edit(s.engine.document(), Some(rectangle([100., 100., 300., 300.])))).unwrap();
                        invoke(&mut s, CommandId::RefineEdge);
                        assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::RefineEdge), "{tag}");
                        assert_options_reachable(&mut s, &tag, false);
                    }
                    LayerCanvasTool::Select
                    | LayerCanvasTool::Selection { .. }
                    | LayerCanvasTool::SelectColor { .. }
                    | LayerCanvasTool::Region { fill: false, .. } => {
                        let mut s = make_sketch(phone, vector);
                        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool } }).unwrap();
                        assert!(s.state.settings_bar.is_some(), "{tag}: missing settings bar");
                        assert_options_reachable(&mut s, &tag, false);
                        if matches!(tool, LayerCanvasTool::Selection { kind: SelectionTool::Polygon }) {
                            let p = surface_at(&s, [250., 250.]);
                            press(&mut s, 50, &[p, p]);
                            assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Polygon), "{tag}/draft");
                            assert_options_reachable(&mut s, &format!("{tag}/draft"), false);
                        }
                        if matches!(tool, LayerCanvasTool::Selection { kind: SelectionTool::Tonal }) {
                            s.dispatch(UiAction::Tonal { action: TonalAction::Preset { index: 7 } }).unwrap();
                            assert_options_reachable(&mut s, &format!("{tag}/custom"), false);
                        }
                    }
                    LayerCanvasTool::LassoFill
                    | LayerCanvasTool::EncloseFill { .. }
                    | LayerCanvasTool::PaintUnfilled { .. }
                    | LayerCanvasTool::Region { fill: true, .. }
                    | LayerCanvasTool::Gradient { .. }
                    | LayerCanvasTool::Text
                    | LayerCanvasTool::Balloon
                    | LayerCanvasTool::Figure { .. } => {
                        let mut s = make_sketch(phone, vector);
                        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool } }).unwrap();
                        assert!(s.state.settings_bar.is_some(), "{tag}: missing settings bar");
                        assert_options_reachable(&mut s, &tag, false);
                    }
                    LayerCanvasTool::Ruler { .. } => {
                        let mut s = make_sketch(phone, vector);
                        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool } }).unwrap();
                        assert!(s.state.settings_bar.is_some(), "{tag}/idle: missing settings bar");
                        assert_options_reachable(&mut s, &format!("{tag}/idle"), false);
                        let a = surface_at(&s, [200., 200.]);
                        let b = surface_at(&s, [420., 200.]);
                        press(&mut s, 60, &[a, b]);
                        assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Guide), "{tag}/guide");
                        assert_options_reachable(&mut s, &format!("{tag}/guide"), false);
                    }
                    LayerCanvasTool::Hand | LayerCanvasTool::RotateView => {
                        let mut s = make_sketch(phone, vector);
                        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool } }).unwrap();
                        assert!(s.state.tool_setting_options().is_empty(), "{tag}: expected empty options");
                    }
                    LayerCanvasTool::Zoom => {
                        let mut s = make_sketch(phone, vector);
                        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool } }).unwrap();
                        assert_eq!(s.state.settings_bar.as_ref().and_then(|b| b.key.as_deref()), Some("zoom"), "{tag}");
                        assert_options_reachable(&mut s, &tag, false);
                    }
                    LayerCanvasTool::PickVisible | LayerCanvasTool::PickLayer => {
                        let mut s = make_sketch(phone, vector);
                        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool } }).unwrap();
                        assert!(s.state.tool_setting_options().is_empty(), "{tag}: expected empty tool_setting_options");
                        if !phone {
                            let drawer = ContentDrawer::for_control_in(ToolbarControl::ColorPicker, DrawerAnchor::Header { id: 1 }, true).unwrap();
                            assert_eq!(drawer.columns, vec![vec![Panel::ToolSettings]], "{tag}: desktop ColorPicker keeps ToolSettings drawer");
                        }
                    }
                }
            }
        }
    }

    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut s = session(Platform::Gtk);
        s.mutate_session(|m| m.workspace.layout = preset.layout(Platform::Gtk)).unwrap();
        s.state.phone.preset = preset;
        assert!(!s.state.workspace.layout.fixed_settings());
        invoke(&mut s, CommandId::Fill);
        assert!(s.state.settings_bar.is_none());
        invoke(&mut s, CommandId::Lasso);
        assert!(s.state.settings_bar.is_none());
        s.set_viewport([412., 891.], [412, 891]).unwrap();
        assert!(s.tool_settings_bar_shown());
        assert!(s.state.settings_bar.is_some());
        s.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::ToolSettings } }).unwrap();
        assert_eq!(s.state.customization.drawer.as_ref().map(|d| d.columns.clone()), Some(vec![vec![Panel::ToolSettings]]));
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
                let icon = item.icon.filter(|i| !i.is_empty()).unwrap_or_else(|| panic!("{state_tag}/{}: missing icon", entry.id));
                assert!(crate::icon_ships(icon), "{state_tag}/{}: icon {icon:?} does not ship", entry.id);
                if let ToolOption::Choice { items, .. } | ToolOption::Checklist { items, .. } = &item.option {
                    for choice in items {
                        if !choice.icon.is_empty() {
                            assert!(crate::icon_ships(choice.icon), "{state_tag}/{}: choice icon {:?} does not ship", entry.id, choice.icon);
                        }
                    }
                }
                let name = match &item.option {
                    ToolOption::Numeric(f) => f.label.as_ref(),
                    ToolOption::Range { label, .. }
                    | ToolOption::Choice { label, .. }
                    | ToolOption::Checklist { label, .. } => label.as_ref(),
                    ToolOption::Button { item, .. } => item.label.as_ref(),
                    ToolOption::Gradient(c) => c.label.as_str(),
                    ToolOption::Property { control, .. } => control.label.as_str(),
                    ToolOption::Levels { .. } => item.label.as_ref(),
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
            let editing_item = items.iter().find(|c| matches!(c.action, UiAction::Invoke { command: CommandId::SelectionEditing })).unwrap();
            assert_eq!(visible_item.icon, "eye");
            assert_eq!(editing_item.icon, "layers");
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

    for kind in [RulerKind::Straight, RulerKind::Radial, RulerKind::Ellipse] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind } } }).unwrap();
        check_state(&s, "ruler", &format!("ruler/{kind:?}"));
    }
    for kind in [RulerKind::Symmetry, RulerKind::Perspective] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind } } }).unwrap();
        if kind == RulerKind::Perspective {
            s.dispatch(UiAction::Ruler { action: RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } }).unwrap();
        }
        let (_, entries) = s.state.settings_bar_items().expect("ruler bar items");
        for entry in &entries {
            if let Some(item) = &entry.item {
                let icon = item.icon.filter(|i| !i.is_empty()).unwrap_or_else(|| panic!("ruler/{kind:?}/{}: missing icon", entry.id));
                assert!(crate::icon_ships(icon), "ruler/{kind:?}/{}: icon {icon:?} does not ship", entry.id);
                if let ToolOption::Choice { items, .. } | ToolOption::Checklist { items, .. } = &item.option {
                    for choice in items {
                        if !choice.icon.is_empty() {
                            assert!(crate::icon_ships(choice.icon), "ruler/{kind:?}/{}: choice icon {:?} does not ship", entry.id, choice.icon);
                        }
                    }
                }
            }
        }
        for option in &s.state.tool_extra {
            if let ToolOption::Choice { id, items, .. } | ToolOption::Checklist { id, items, .. } = option {
                if let Some(icon) = crate::tool_option_icon(id, option) {
                    assert!(crate::icon_ships(icon), "ruler/{kind:?}/{id}: tool_option_icon {icon:?} does not ship");
                }
                for choice in items {
                    if !choice.icon.is_empty() {
                        assert!(crate::icon_ships(choice.icon), "ruler/{kind:?}/{id}: choice icon {:?} does not ship", choice.icon);
                    }
                }
            }
        }
    }
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline } } }).unwrap();
    check_state(&s, "figure/rectangle", "figure/rectangle/perspective");
    for id in ["close-gaps", "perspective-face", "perspective-edge-sets", "tonal-tones"] {
        let empty = ToolOption::Choice { id, label: "".into(), segmented: false, labeled: false, columns: None, beside: None, before: None, heading: None, reset: None, items: Vec::new() };
        let icon = crate::tool_option_icon(id, &empty).unwrap_or_else(|| panic!("{id}: missing tool_option_icon"));
        assert!(crate::icon_ships(icon), "{id}: tool_option_icon {icon:?} does not ship");
    }
    let checklist = ToolOption::Checklist { id: "perspective-directions", label: "".into(), before: None, items: Vec::new() };
    assert!(crate::icon_ships(crate::tool_option_icon("perspective-directions", &checklist).unwrap()));
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Perspective } } }).unwrap();
    invoke(&mut s, CommandId::DeleteRuler);
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Symmetry } } }).unwrap();
    invoke(&mut s, CommandId::DeleteRuler);

    for shape in [layer_core::GradientShape::Linear, layer_core::GradientShape::Radial, layer_core::GradientShape::Reflected] {
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape } } }).unwrap();
        check_state(&s, "gradient", &format!("gradient/{shape:?}/2-stops"));
        let bar = s.state.settings_bar.as_ref().unwrap();
        assert!(bar.entries.iter().any(|e| e.id == "gradient-interpolation" && !e.visible && e.item.is_some()));
        assert!(bar.entries.iter().any(|e| e.id == "gradient-reset" && !e.visible && e.item.is_some()));
        assert!(bar.entries.iter().any(|e| e.id == "gradient-remove-stop" && !e.visible && e.item.is_none()));
    }
    let target = GradientDestination::Tool { epoch: s.state.document_file.epoch };
    let add_stop = s.test_wrap_control(
        ControlSurface::SettingsBar,
        target.edit_action(GradientEdit::Stop { index: None, position: 0.5, color: None, remove: false }, None),
    ).unwrap();
    s.dispatch(add_stop).unwrap();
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
    let classic_wrapped = s.test_wrap_control(ControlSurface::SettingsBar, classic).unwrap();
    s.dispatch(classic_wrapped).unwrap();
    assert_eq!(s.tool_gradient().interpolation, layer_core::ColorMixSpace::Classic);
    let ToolOption::Choice { items, .. } = &remove_entry.item.as_ref().unwrap().option else { panic!("remove choice") };
    let remove_wrapped = s.test_wrap_control(ControlSurface::SettingsBar, items[0].action.clone()).unwrap();
    s.dispatch(remove_wrapped).unwrap();
    assert_eq!(s.tool_gradient().stops.len(), 2);
    let reset_entry = s.state.settings_bar.as_ref().unwrap().entries.iter().find(|e| e.id == "gradient-reset").unwrap().item.clone().unwrap();
    let ToolOption::Choice { items, .. } = &reset_entry.option else { panic!("reset choice") };
    let reset_wrapped = s.test_wrap_control(ControlSurface::SettingsBar, items[0].action.clone()).unwrap();
    s.dispatch(reset_wrapped).unwrap();
    assert_eq!(s.tool_gradient().interpolation, layer_core::ColorMixSpace::Oklab);

    invoke(&mut s, CommandId::NewVectorLayer);
    invoke(&mut s, CommandId::Eraser);
    check_state(&s, "vector_eraser", "vector_eraser/default");

    for (cmd, key) in [
        (CommandId::Lasso, "select/lasso"),
        (CommandId::RectangleSelect, "select/rectangle"),
        (CommandId::EllipseSelect, "select/ellipse"),
        (CommandId::PolygonSelect, "select/polygon"),
        (CommandId::AutoSelect, "select/auto"),
        (CommandId::ColorSelect, "select/color"),
        (CommandId::TonalSelect, "select/tonal"),
        (CommandId::SelectionBrush, "select/brush"),
    ] {
        invoke(&mut s, cmd);
        check_state(&s, key, &format!("{key}/default"));
    }
    invoke(&mut s, CommandId::RectangleSelect);
    invoke(&mut s, CommandId::SelectionFixedRatio);
    check_state(&s, "select/rectangle", "select/rectangle/ratio");
    invoke(&mut s, CommandId::SelectionFixedSize);
    check_state(&s, "select/rectangle", "select/rectangle/size");
    invoke(&mut s, CommandId::SelectionFixedSize);
    invoke(&mut s, CommandId::AutoSelect);
    invoke(&mut s, CommandId::EdgesGrowShrink);
    invoke(&mut s, CommandId::SelectionReference);
    check_state(&s, "select/auto", "select/auto/grow-reference");
    invoke(&mut s, CommandId::EdgesExact);
    invoke(&mut s, CommandId::SelectionEditing);
    invoke(&mut s, CommandId::TonalSelect);
    s.dispatch(UiAction::Tonal { action: TonalAction::Preset { index: 7 } }).unwrap();
    check_state(&s, "select/tonal", "select/tonal/custom");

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
    let drag_action = snap1.controls.wrap_action(ControlSurface::SettingsBar, UiAction::SetToolSetting { id: "tolerance".into(), value: 0.4 }).unwrap();
    let drag_change = s.dispatch(drag_action).unwrap();
    let snap2 = snap1.publish_session(&mut s, drag_change, 1);
    assert_eq!(snap2.canvas_bar_menu(fill_ctx, source_menu).map(|m| m as *const _), ptr1, "value-only edit reuses settings bar menus");
    let source_action = snap2.controls.wrap_action(ControlSurface::SettingsBar, UiAction::Invoke { command: CommandId::SelectionVisible }).unwrap();
    let source_change = s.dispatch(source_action).unwrap();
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
    let target = GradientDestination::Tool { epoch: s.state.document_file.epoch };
    let grad_ref = s.test_controls().find_action(ControlSurface::SettingsBar, &target.edit_action(GradientEdit::Reset, None)).unwrap();
    let cid1 = UiSession::<Recorder>::test_contact_id(1);
    s.dispatch(ControlInput::down(
        grad_ref,
        cid1,
        s.state.phone.turn_generation,
        target.edit_action(GradientEdit::Stop { index: None, position: 0.5, color: None, remove: false }, None),
    )).unwrap();
    s.dispatch(ControlInput::moved(
        cid1,
        target.edit_action(GradientEdit::Stop { index: None, position: 0.75, color: None, remove: false }, None),
    )).unwrap();
    assert!(s.layer_interaction.gradient_before.is_some());
    let moved_stops = s.tool_gradient().stops.clone();
    assert_ne!(moved_stops, before_stops);

    invoke(&mut s, CommandId::Brush);
    assert!(s.layer_interaction.gradient_before.is_none());
    assert_eq!(s.tool_gradient().stops, moved_stops);
    assert_eq!(s.engine.checkpoint(), before_checkpoint);
    assert!(!s.command(CommandId::Undo).enabled);
    let late = s.dispatch(ControlInput::cancel(cid1)).unwrap();
    assert_eq!(late.regions, 0);
    assert_eq!(s.engine.checkpoint(), before_checkpoint);

    s.dispatch(UiAction::Layer {
        action: LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } },
    }).unwrap();
    assert_eq!(s.tool_gradient().stops, moved_stops);
    let grad_ref2 = s.test_controls().find_action(ControlSurface::SettingsBar, &target.edit_action(GradientEdit::Reset, None)).unwrap();
    let cid2 = UiSession::<Recorder>::test_contact_id(2);
    s.dispatch(ControlInput::down(
        grad_ref2,
        cid2,
        s.state.phone.turn_generation,
        target.edit_action(GradientEdit::Stop { index: None, position: 0.4, color: None, remove: false }, None),
    )).unwrap();
    s.dispatch(ControlInput::moved(
        cid2,
        target.edit_action(GradientEdit::Stop { index: None, position: 0.65, color: None, remove: false }, None),
    )).unwrap();
    assert!(s.layer_interaction.gradient_before.is_some());
    let _ = s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetBarSettings {
            key: "gradient".into(),
            entries: vec![
                BarEntry { id: "gradient".into(), visible: true },
                BarEntry { id: "gradient-reverse".into(), visible: false },
            ],
        },
    }).unwrap();
    assert!(s.layer_interaction.gradient_before.is_some());
    s.dispatch(ControlInput::moved(
        cid2,
        target.edit_action(GradientEdit::Stop { index: None, position: 0.85, color: None, remove: false }, None),
    )).unwrap();
    s.dispatch(ControlInput::up(
        cid2,
        target.edit_action(GradientEdit::Stop { index: None, position: 0.85, color: None, remove: false }, None),
    )).unwrap();
    assert!(s.layer_interaction.gradient_before.is_none());
    let second_stops = s.tool_gradient().stops.clone();
    assert!(second_stops.iter().any(|stop| (stop.position - 0.85).abs() < 1e-3));
    let bar_stops = s.state.settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Gradient(c) => match &c.value {
            layer_core::EffectValue::Gradient(g) => Some(g.stops.clone()),
            _ => None,
        },
        _ => None,
    }).expect("gradient bar view after hiding Reverse");
    assert_eq!(bar_stops, second_stops);
    let late2 = s.dispatch(ControlInput::cancel(cid2)).unwrap();
    assert_eq!(late2.regions, 0);

    invoke(&mut s, CommandId::Fill);
    let tol_ref = s.test_controls().find_action(ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: "tolerance".into(), value: 0.0 }).unwrap();
    let cid3 = UiSession::<Recorder>::test_contact_id(99);
    let checkpoint_before_slider = s.engine.checkpoint();
    s.dispatch(ControlInput::down(tol_ref, cid3, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "tolerance".into(), phase: ContactPhase::Down, value: Some(0.4), gesture_id: 0 })).unwrap();
    s.dispatch(ControlInput::moved(cid3, UiAction::ToolSettingContact { id: "tolerance".into(), phase: ContactPhase::Move, value: Some(0.6), gesture_id: 0 })).unwrap();
    invoke(&mut s, CommandId::Brush);
    assert_eq!(s.engine.checkpoint(), checkpoint_before_slider);
    assert!(!s.command(CommandId::Undo).enabled);
    let late_slider = s.dispatch(ControlInput::cancel(cid3)).unwrap();
    assert_eq!(late_slider.regions, 0);
}

#[test]
fn the_wheel_shape_chosen_in_the_color_editor_stays_after_it_closes() {
    for platform in Platform::ALL {
        for apply in [true, false] {
            let mut s = session(platform);
            s.dispatch(UiAction::Color { action: ColorAction::ToggleReadout }).unwrap();
            let before = s.state.colors.clone();
            let shape = if before.shape == ColorShape::Square { ColorShape::Circle } else { ColorShape::Square };
            s.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
            let request = s.state.requests.last().unwrap().id;
            s.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
            let id = s.color_editor_view().unwrap().id;
            s.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Edit {
                id,
                action: ColorEditorAction::Wheel { action: ColorAction::Shape { shape } },
            } }).unwrap();
            assert_eq!(s.state.colors.shape, before.shape, "the panel follows once the editor closes");
            let close = if apply { ColorEditorDialogAction::Apply { id } } else { ColorEditorDialogAction::Cancel { id } };
            s.dispatch(UiAction::ColorEditor { action: close }).unwrap();
            assert_eq!((s.state.colors.shape, s.state.colors.readout), (shape, before.readout), "{platform:?}");
            assert_eq!(s.state.colors.definition(), before.definition());
        }
    }
}

#[test]
fn gradient_stop_color_edit_draws_on_first_canvas_drag_and_undoes_in_one_step() {
    let mut s = sketch_session();
    let viewport = [1400.0, 900.0];
    s.dispatch(UiAction::Layer {
        action: LayerAction::Tool { tool: LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } },
    }).unwrap();
    let target = GradientDestination::Tool { epoch: s.state.document_file.epoch };
    let add_stop = s.test_wrap_control(
        ControlSurface::SettingsBar,
        target.edit_action(
            GradientEdit::Stop { index: None, position: 0.5, color: None, remove: false },
            None,
        ),
    ).unwrap();
    s.dispatch(add_stop).unwrap();
    s.dispatch(UiAction::GradientColorMenu {
        target: GradientColorTarget {
            document_epoch: s.state.document_file.epoch,
            destination: target,
            index: 1,
            original: s.tool_gradient(),
            trial_serial: None,
        },
    }).unwrap();
    let req_id = s.state.requests.iter().rev().find_map(|r| match &r.kind {
        HostRequestKind::GradientColor { target, .. } if target.index == 1 => Some(r.id),
        _ => None,
    }).expect("gradient color request");
    let green = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [43.0 / 255.0, 188.0 / 255.0, 94.0 / 255.0, 1.0]).unwrap();
    s.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request: req_id } }).unwrap();
    let ce_id = s.color_editor_view().unwrap().id;
    s.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Edit { id: ce_id, action: ColorEditorAction::Color { color: green } } }).unwrap();
    let expected = s.color_editor_view().unwrap().form.editor.value;
    s.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Apply { id: ce_id } }).unwrap();
    assert_eq!(s.tool_gradient().stops[1].color, expected);

    let occ = s.engine.document().working.occurrence.unwrap();
    let paint_before = s.engine.document().scene().paint_source(occ).unwrap().clone();
    assert!(!s.command(CommandId::Undo).enabled);
    let reply = s.input(UiInput::Chrome {
        event: ChromeEvent::Contact,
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
        ("text", "text", vec![UiAction::Invoke { command: CommandId::Text }]),
        ("move", "move", vec![UiAction::Invoke { command: CommandId::Move }]),
        ("zoom", "zoom", vec![UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Zoom } }]),
        ("vector_eraser", "vector_eraser", vec![
            UiAction::Invoke { command: CommandId::NewVectorLayer },
            UiAction::Invoke { command: CommandId::Eraser },
            UiAction::Invoke { command: CommandId::EraseTouchedPart },
        ]),
        ("select/lasso", "select/lasso", vec![UiAction::Invoke { command: CommandId::Lasso }]),
        ("select/rectangle/ratio", "select/rectangle", vec![
            UiAction::Invoke { command: CommandId::RectangleSelect },
            UiAction::Invoke { command: CommandId::SelectionFixedRatio },
        ]),
        ("select/rectangle/size", "select/rectangle", vec![
            UiAction::Invoke { command: CommandId::RectangleSelect },
            UiAction::Invoke { command: CommandId::SelectionFixedSize },
        ]),
        ("select/ellipse", "select/ellipse", vec![UiAction::Invoke { command: CommandId::EllipseSelect }]),
        ("select/polygon", "select/polygon", vec![UiAction::Invoke { command: CommandId::PolygonSelect }]),
        ("select/auto", "select/auto", vec![
            UiAction::Invoke { command: CommandId::AutoSelect },
            UiAction::Invoke { command: CommandId::EdgesGrowShrink },
        ]),
        ("select/color", "select/color", vec![
            UiAction::Invoke { command: CommandId::ColorSelect },
            UiAction::Invoke { command: CommandId::EdgesGrowShrink },
        ]),
        ("select/tonal", "select/tonal", vec![
            UiAction::Invoke { command: CommandId::TonalSelect },
            UiAction::Tonal { action: TonalAction::Preset { index: 7 } },
        ]),
        ("select/brush", "select/brush", vec![UiAction::Invoke { command: CommandId::SelectionBrush }]),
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
            let steps = match id.as_str() {
                "tonal_lower" => vec![-6.0_f32, -4.5, -3.0, -2.0],
                "tonal_upper" => vec![-1.0_f32, 0.0, 1.5, 3.0],
                _ => drag_steps(&numeric),
            };
            let ctx = bar_s.state.settings_bar.as_ref().unwrap().context;
            let bar_undo_before = bar_s.engine.undo_len();
            let panel_undo_before = panel_s.engine.undo_len();
            let last = *steps.last().unwrap();
            let seq: Vec<(ContactPhase, f32)> = std::iter::once((ContactPhase::Down, steps[0]))
                .chain(steps.iter().copied().map(|v| (ContactPhase::Move, v)))
                .chain(std::iter::once((ContactPhase::Up, last)))
                .collect();
            let source = bar_s.test_controls().find_action(ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: id.clone(), value: 0.0 })
                .unwrap_or_else(|| panic!("{label}/{id} (visible={visible}) missing settings bar offer"));
            let cid = UiSession::<Recorder>::test_contact_id(gid);
            for (phase, value) in seq {
                let contact = UiAction::ToolSettingContact { id: id.clone(), phase, value: Some(value), gesture_id: 0 };
                let action = match phase {
                    ContactPhase::Down => ControlInput::down(source, cid, bar_s.state.phone.turn_generation, contact),
                    ContactPhase::Move => ControlInput::moved(cid, contact),
                    ContactPhase::Up => ControlInput::up(cid, contact),
                    ContactPhase::Cancel => ControlInput::cancel(cid),
                };
                bar_s.dispatch(action).unwrap_or_else(|e| panic!("{label}/{id} (visible={visible}) {phase:?} {value}: {e}"));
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
            let grad_ref = bar_s.test_controls().find_action(ControlSurface::SettingsBar, &target_bar.edit_action(GradientEdit::Reset, None)).unwrap();
            gesture_id += 1;
            let cid = UiSession::<Recorder>::test_contact_id(gesture_id);
            let bar_undo_before = bar_s.engine.undo_len();
            let panel_undo_before = panel_s.engine.undo_len();
            bar_s.dispatch(ControlInput::down(
                grad_ref,
                cid,
                bar_s.state.phone.turn_generation,
                target_bar.edit_action(GradientEdit::Stop { index: None, position: 0.15, color: None, remove: false }, None),
            )).unwrap();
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
                let edit = target_bar.edit_action(GradientEdit::Stop { index: Some(1), position: pos, color: None, remove: false }, None);
                let action = match phase {
                    ContactPhase::Move => ControlInput::moved(cid, edit),
                    ContactPhase::Up => ControlInput::up(cid, edit),
                    _ => unreachable!(),
                };
                bar_s.dispatch(action).unwrap();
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
            let source = bar_s.test_controls().find_action(ControlSurface::Toolbar, &UiAction::SetToolSetting { id: "size".into(), value: 0.0 }).unwrap();
            let cid = UiSession::<Recorder>::test_contact_id(gid);
            let last = *steps.last().unwrap();
            let seq: Vec<(ContactPhase, f32)> = std::iter::once((ContactPhase::Down, steps[0]))
                .chain(steps.iter().copied().map(|v| (ContactPhase::Move, v)))
                .chain(std::iter::once((ContactPhase::Up, last)))
                .collect();
            for (phase, value) in seq {
                let contact = UiAction::ToolSettingContact { id: "size".into(), phase, value: Some(value), gesture_id: 0 };
                let action = match phase {
                    ContactPhase::Down => ControlInput::down(source, cid, bar_s.state.phone.turn_generation, contact),
                    ContactPhase::Move => ControlInput::moved(cid, contact),
                    ContactPhase::Up => ControlInput::up(cid, contact),
                    ContactPhase::Cancel => ControlInput::cancel(cid),
                };
                bar_s.dispatch(action).unwrap();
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
            "figure/rectangle", "figure/star", "fill", "gradient", "lasso_fill", "move", "paint_unfilled",
            "ruler", "select/auto", "select/brush", "select/color", "select/ellipse",
            "select/lasso", "select/polygon", "select/rectangle", "select/tonal", "text", "vector_eraser", "zoom",
        ]
    );
}

#[test]
fn selection_settings_bar_defaults_and_two_bars_after_selecting() {
    let mut s = sketch_session();
    let visible_ids = |s: &UiSession<Recorder>| -> Vec<String> {
        s.state.settings_bar.as_ref().unwrap().items.iter().filter_map(|i| i.setting_id().map(str::to_owned)).collect()
    };
    let hidden_ids = |s: &UiSession<Recorder>| -> Vec<String> {
        s.state.settings_bar.as_ref().unwrap().entries.iter().filter(|e| !e.visible && e.item.is_some()).map(|e| e.id.clone()).collect()
    };

    for (cmd, expected_vis, expected_hid) in [
        (CommandId::Lasso, vec!["selection-mode", "selection_snap"], vec!["selection_snap_distance", "selection_feather", "selection_antialias"]),
        (CommandId::RectangleSelect, vec!["selection-mode"], vec!["selection_feather", "selection_antialias", "selection_fixed_ratio", "selection_fixed_size", "selection_from_center"]),
        (CommandId::EllipseSelect, vec!["selection-mode"], vec!["selection_feather", "selection_antialias", "selection_fixed_ratio", "selection_fixed_size", "selection_from_center"]),
        (CommandId::PolygonSelect, vec!["selection-mode", "selection_snap"], vec!["selection_snap_distance", "selection_feather", "selection_antialias", "selection_constrain_angles"]),
        (CommandId::AutoSelect, vec!["selection-mode", "tolerance", "close-gaps"], vec!["selection-source", "selection_feather", "selection_antialias", "region-edges"]),
        (CommandId::ColorSelect, vec!["selection-mode", "tolerance"], vec!["selection-source", "selection_feather", "selection_antialias", "region-edges"]),
        (CommandId::TonalSelect, vec!["selection-mode", "tonal-tones", "tonal_softness"], vec!["selection_feather"]),
        (CommandId::SelectionBrush, vec!["selection-mode", "selection_brush_size", "selection_snap", "selection_brush_hardness"], vec!["selection_brush_opacity", "selection_brush_pressure"]),
    ] {
        invoke(&mut s, cmd);
        assert_eq!(visible_ids(&s), expected_vis, "{cmd:?} visible");
        assert_eq!(hidden_ids(&s), expected_hid, "{cmd:?} hidden");
    }

    invoke(&mut s, CommandId::TonalSelect);
    let tonal_bar = s.state.settings_bar.as_ref().unwrap().clone();
    let tonal_ctx = tonal_bar.context;
    let tones_item = tonal_bar.items.iter().find(|i| i.setting_id() == Some("tonal-tones")).unwrap();
    assert_eq!(tones_item.setting.as_ref().map(|x| x.face), Some(CanvasBarFace::ToneStrip));
    assert_eq!(tones_item.dropdown_in(true).unwrap().caption, tones_item.label.as_ref());
    let ToolOption::Choice { items: sdr_tones, .. } = &tones_item.option else { panic!("tonal-tones choice") };
    assert_eq!(sdr_tones.len(), 6);
    let sel_add = s.test_wrap_control(ControlSurface::SettingsBar, UiAction::Invoke { command: CommandId::SelectionAdd }).unwrap();
    s.dispatch(sel_add).unwrap();
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, tonal_ctx);
    let preset2 = s.test_wrap_control(ControlSurface::SettingsBar, UiAction::Tonal { action: TonalAction::Preset { index: 2 } }).unwrap();
    s.dispatch(preset2).unwrap();
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, tonal_ctx);
    let preset7 = s.test_wrap_control(ControlSurface::SettingsBar, UiAction::Tonal { action: TonalAction::Preset { index: 7 } }).unwrap();
    s.dispatch(preset7).unwrap();
    assert!(s.state.settings_bar.as_ref().unwrap().entries.iter().any(|e| e.id == "tonal" && !e.visible && e.item.is_some()));

    let mut hdr_doc = Document::new(layer_core::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
    hdr_doc.artwork.compositions.get_mut(hdr_doc.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F16;
    let mut hdr = UiSession::new(Recorder { color: hdr_doc.composition().color, ..Default::default() }, hdr_doc, [1000, 1000], Platform::Gtk).unwrap();
    hdr = launched(hdr);
    hdr.mutate_session(|m| m.workspace.layout = WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    invoke(&mut hdr, CommandId::TonalSelect);
    let ToolOption::Choice { items: hdr_tones, .. } = &hdr.state.settings_bar.as_ref().unwrap().items[1].option else { panic!("hdr tones") };
    assert_eq!(hdr_tones.len(), 7);

    let mut s = sketch_session();
    invoke(&mut s, CommandId::AutoSelect);
    admit_settings_bar(&mut s, 96.);
    let before_bar = s.state.settings_bar.as_ref().unwrap().clone();
    let before_layout = s.settings_bar_presentation().unwrap().layout.unwrap().bounds;
    let before_items: Vec<_> = before_bar.items.iter().filter_map(|i| i.setting_id().map(str::to_owned)).collect();

    let set_sel = |s: &mut UiSession<Recorder>, rect: [f32; 4], inverted: bool| {
        let [x0, y0, x1, y1] = rect;
        let mut sel = layer_core::Selection::polygon(vec![
            Point { x: x0, y: y0 },
            Point { x: x1, y: y0 },
            Point { x: x1, y: y1 },
            Point { x: x0, y: y1 },
        ])
        .unwrap();
        sel.inverted = inverted;
        let mut working = s.engine.document().working.clone();
        working.selection = Some(sel);
        s.layer_edit(layer_core::Edit::Working(working)).unwrap();
        s.changed(regions::DOCUMENT, false);
    };
    let assert_unchanged = |s: &UiSession<Recorder>, tag: &str| {
        let cur = s.state.settings_bar.as_ref().unwrap_or_else(|| panic!("{tag}: settings bar vanished"));
        assert_eq!(cur.context, before_bar.context, "{tag}: settings bar context changed");
        let cur_items: Vec<_> = cur.items.iter().filter_map(|i| i.setting_id().map(str::to_owned)).collect();
        assert_eq!(cur_items, before_items, "{tag}: settings bar items changed");
        assert_eq!(s.settings_bar_presentation().unwrap().layout.unwrap().bounds, before_layout, "{tag}: settings bar moved or resized");
    };

    set_sel(&mut s, [100., 100., 300., 300.], false);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Selection));
    assert_unchanged(&s, "normal selection");

    set_sel(&mut s, [120., 120., 420., 420.], false);
    assert_unchanged(&s, "changed selection");

    set_sel(&mut s, [120., 120., 420., 420.], true);
    assert_unchanged(&s, "inverted selection");

    set_sel(&mut s, [0., 0., 1000., 1000.], false);
    admit_canvas_bar(&mut s);
    assert_unchanged(&s, "full canvas selection");
    let sel_layout = s.canvas_bar_presentation().unwrap().layout.unwrap();
    assert_eq!(sel_layout.side, CanvasBarSide::BottomEdge);
    assert!(sel_layout.bounds.y + sel_layout.bounds.height <= before_layout.y - super::canvas_bar::CANVAS_BAR_MARGIN + 0.5);

    invoke(&mut s, CommandId::Deselect);
    assert!(s.state.canvas_bar.is_none());
    assert_unchanged(&s, "cleared selection");

    invoke(&mut s, CommandId::SelectionBrush);
    admit_settings_bar(&mut s, 96.);
    let brush_ctx = s.state.settings_bar.as_ref().unwrap().context;
    let brush_bounds = s.settings_bar_presentation().unwrap().layout.unwrap().bounds;
    set_sel(&mut s, [50., 50., 250., 250.], false);
    assert_eq!(s.state.settings_bar.as_ref().unwrap().context, brush_ctx);
    assert_eq!(s.settings_bar_presentation().unwrap().layout.unwrap().bounds, brush_bounds);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Selection));

    let sb_ref = s.test_controls().find_action(ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: "selection_brush_size".into(), value: 0.0 }).unwrap();
    let cid = UiSession::<Recorder>::test_contact_id(701);
    s.dispatch(ControlInput::down(sb_ref, cid, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "selection_brush_size".into(), phase: ContactPhase::Down, value: Some(96.), gesture_id: 0 })).unwrap();
    invoke(&mut s, CommandId::DrawingBrush);
    assert!(s.state.settings_bar.as_ref().and_then(|b| b.key.as_deref()).is_some_and(|k| k.starts_with("brush/")));
    let selection_brush_before = s.selection_tools.options.brush.clone();
    let brush_size_before = s.state.brush.diameter;
    assert!(s.dispatch(ControlInput::moved(cid, UiAction::ToolSettingContact { id: "selection_brush_size".into(), phase: ContactPhase::Move, value: Some(120.), gesture_id: 0 })).is_ok());
    assert!(s.state.notice.is_none());
    assert_eq!(s.selection_tools.options.brush, selection_brush_before);
    assert_eq!(s.state.brush.diameter, brush_size_before);

    invoke(&mut s, CommandId::PolygonSelect);
    admit_settings_bar(&mut s, 96.);
    let poly_settings = s.settings_bar_presentation().unwrap().layout.unwrap().bounds;
    let pt = surface_at(&s, [250., 250.]);
    press(&mut s, 50, &[pt, pt]);
    assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Polygon));
    admit_canvas_bar(&mut s);
    let poly_bar = s.canvas_bar_presentation().unwrap().layout.unwrap().bounds;
    assert!(poly_bar.y + poly_bar.height <= poly_settings.y - super::canvas_bar::CANVAS_BAR_MARGIN + 0.5);
}

#[test]
fn m34_kept_bar_more_editor_groups_and_stale_context() {
    let editor_groups_in_more = |s: &mut UiSession<Recorder>| -> Vec<CanvasBarEditorGroup> {
        let controls = s.test_controls();
        let bar = s.state.canvas_bar.as_ref().expect("canvas bar");
        let more = s.canvas_bar_menu(bar.context, bar.items.len()).expect("More menu");
        more.sections
            .iter()
            .flatten()
            .filter_map(|item| match item.action {
                Some(UiAction::Control { input: ControlInput::OpenEditor { source } }) => {
                    controls.open_bar_editor(source).map(|(_, group)| group)
                }
                _ => None,
            })
            .collect()
    };

    let mut s = sketch_session();
    let a = surface_at(&s, [200., 200.]);
    let b = surface_at(&s, [300., 300.]);
    press(&mut s, 1, &[a, b]);
    invoke(&mut s, CommandId::ScaleRotate);
    let tx_ctx = s.state.canvas_bar.as_ref().unwrap().context;
    assert_eq!(tx_ctx.kind, CanvasBarKind::Transform);
    assert_eq!(
        editor_groups_in_more(&mut s),
        vec![
            CanvasBarEditorGroup::TransformPosition,
            CanvasBarEditorGroup::TransformScale,
            CanvasBarEditorGroup::TransformRotation,
            CanvasBarEditorGroup::TransformSkew,
        ]
    );
    let tx_controls = s.test_controls();
    let more = s.canvas_bar_menu(tx_ctx, s.state.canvas_bar.as_ref().unwrap().items.len()).unwrap();
    let hide_action = UiAction::Invoke { command: CommandId::ShowCanvasActionBar };
    let hide_ref = tx_controls.find_action(ControlSurface::CanvasBar, &hide_action).unwrap();
    assert_eq!(
        more.sections.last().and_then(|sec| sec.last()).and_then(|item| item.action.as_ref()),
        Some(&ControlInput::activate(hide_ref, hide_action))
    );
    for group in [
        CanvasBarEditorGroup::TransformPosition,
        CanvasBarEditorGroup::TransformScale,
        CanvasBarEditorGroup::TransformRotation,
        CanvasBarEditorGroup::TransformSkew,
    ] {
        let source = tx_controls.open_bar_editor_ref(tx_ctx, group).expect("transform editor offer");
        assert_eq!(tx_controls.open_bar_editor(source), Some((tx_ctx, group)));
        s.dispatch(ControlInput::open_editor(source)).unwrap();
    }
    let tx_ref = tx_controls.wrap_action(ControlSurface::CanvasBar, UiAction::TransformReference { reference: CanvasAnchor::TopLeft }).unwrap();
    s.dispatch(tx_ref).unwrap();
    let tx_angle_ref = tx_controls.find_action(ControlSurface::CanvasBar, &UiAction::SetToolSetting { id: "transform_angle".into(), value: 0.0 }).unwrap();
    s.dispatch(ControlInput::activate(tx_angle_ref, UiAction::SetToolSetting { id: "transform_angle".into(), value: 0.25 })).unwrap();
    assert!((s.state.tool_settings.iter().find(|f| f.id == "transform_angle").unwrap().value - 0.25).abs() < 1e-4);

    let rot_editor_ref = tx_controls.open_bar_editor_ref(tx_ctx, CanvasBarEditorGroup::TransformRotation).unwrap();
    let pos_editor_ref = tx_controls.open_bar_editor_ref(tx_ctx, CanvasBarEditorGroup::TransformPosition).unwrap();
    invoke(&mut s, CommandId::TransformWarp);
    assert!(editor_groups_in_more(&mut s).is_empty(), "Warp has no numeric transform groups");
    assert!(s.test_controls().open_bar_editor(rot_editor_ref).is_none());

    invoke(&mut s, CommandId::CancelTransform);
    assert!(s.test_controls().open_bar_editor(pos_editor_ref).is_none());
    let stale_angle = s.dispatch(ControlInput::activate(tx_angle_ref, UiAction::SetToolSetting { id: "transform_angle".into(), value: 0.4 })).unwrap();
    assert_eq!(stale_angle.regions, 0);
    assert!(s.state.notice.is_none());
    let stale_cancel = s.dispatch(ControlInput::cancel(UiSession::<Recorder>::test_contact_id(901))).unwrap();
    assert_eq!(stale_cancel.regions, 0);

    invoke(&mut s, CommandId::Crop);
    let crop_ctx = s.state.canvas_bar.as_ref().unwrap().context;
    assert_eq!(crop_ctx.kind, CanvasBarKind::Crop);
    assert_eq!(
        editor_groups_in_more(&mut s),
        vec![CanvasBarEditorGroup::CropSize, CanvasBarEditorGroup::CropAngle]
    );
    let crop_controls = s.test_controls();
    let crop_angle_editor = crop_controls.open_bar_editor_ref(crop_ctx, CanvasBarEditorGroup::CropAngle).unwrap();
    s.dispatch(ControlInput::open_editor(crop_angle_editor)).unwrap();
    let crop_angle_ref = crop_controls.find_action(ControlSurface::CanvasBar, &UiAction::SetToolSetting { id: "crop_angle".into(), value: 0.0 }).unwrap();
    s.dispatch(ControlInput::activate(crop_angle_ref, UiAction::SetToolSetting { id: "crop_angle".into(), value: 0.12 })).unwrap();
    assert!((s.state.tool_settings.iter().find(|f| f.id == "crop_angle").unwrap().value - 0.12).abs() < 1e-4);
    invoke(&mut s, CommandId::CancelTransform);
    invoke(&mut s, CommandId::Crop);
    assert_ne!(s.state.canvas_bar.as_ref().unwrap().context, crop_ctx, "restarting Crop bumps context generation");
    assert!(s.test_controls().open_bar_editor(crop_angle_editor).is_none());
    invoke(&mut s, CommandId::CancelTransform);

    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut p = session(Platform::Gtk);
        p.mutate_session(|m| m.workspace.layout = preset.layout(Platform::Gtk)).unwrap();
        let a = surface_at(&p, [200., 200.]);
        let b = surface_at(&p, [300., 300.]);
        press(&mut p, 2, &[a, b]);
        invoke(&mut p, CommandId::ScaleRotate);
        assert!(editor_groups_in_more(&mut p).is_empty(), "{preset:?} Transform More unchanged");
        invoke(&mut p, CommandId::CancelTransform);
        invoke(&mut p, CommandId::Crop);
        assert!(editor_groups_in_more(&mut p).is_empty(), "{preset:?} Crop More unchanged");
    }

    for (sketch, preset) in [(false, WorkspacePreset::Illustrator), (true, WorkspacePreset::Painter)] {
        let mut p = UiSession::new(
            Recorder { tiled_sources: true, ..Default::default() },
            Document::new(
                layer_core::authored::PortableId::random(),
                200,
                150,
                layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
            ),
            [800, 600],
            Platform::Gtk,
        ).unwrap();
        p.mutate_session(|m| m.workspace.layout = preset.layout(Platform::Gtk)).unwrap();
        let photo = layer_core::color::source::rgba8_source([20, 10], |_, _| [255; 4]);
        p.place_layer_source("Picture", std::sync::Arc::unwrap_or_clone(photo), None).unwrap();
        p.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        p.frame(0, 0).unwrap();
        assert!(p.objects.placing());
        assert_eq!(p.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Placement));
        assert!(p.state.tool_setting_options().is_empty(), "sketch={sketch}: object placement has no Tool panel controls");
        assert!(editor_groups_in_more(&mut p).is_empty(), "sketch={sketch}: object placement More has no editor groups");
        let bar = p.state.canvas_bar.as_ref().unwrap();
        let more = p.canvas_bar_menu(bar.context, bar.items.len()).unwrap();
        let mut actions = Vec::new();
        for item in more.sections.iter().flatten() {
            if let Some(a) = &item.action {
                actions.push(a.clone());
            }
            for sub in item.sections.iter().flatten() {
                if let Some(a) = &sub.action {
                    actions.push(a.clone());
                }
            }
        }
        for cmd in [
            CommandId::TransformFlipVertical,
            CommandId::TransformRotateLeft,
            CommandId::TransformRotateRight,
            CommandId::TransformNearest,
            CommandId::TransformBilinear,
        ] {
            assert!(
                actions.iter().any(|action| match action {
                    UiAction::Control { input } => p.preview_control_action(input) == Some(&UiAction::Invoke { command: cmd }),
                    other => *other == UiAction::Invoke { command: cmd },
                }),
                "sketch={sketch}: placement More keeps {cmd:?}"
            );
        }
    }
}

#[test]
fn selection_bar_changes_keep_tolerance_and_softness_live_while_transform_end_reverts_angle() {
    let set_sel = |s: &mut UiSession<Recorder>, rect: Option<[f32; 4]>| {
        let sel = rect.map(|[x0, y0, x1, y1]| {
            layer_core::Selection::polygon(vec![
                Point { x: x0, y: y0 },
                Point { x: x1, y: y0 },
                Point { x: x1, y: y1 },
                Point { x: x0, y: y1 },
            ]).unwrap()
        });
        let mut working = s.engine.document().working.clone();
        working.selection = sel;
        s.layer_edit(layer_core::Edit::Working(working)).unwrap();
        s.changed(regions::DOCUMENT, false);
    };

    for (sketch, cmd, id, mid, end_val) in [
        (true, CommandId::AutoSelect, "tolerance", 0.25_f32, 0.45_f32),
        (false, CommandId::AutoSelect, "tolerance", 0.25_f32, 0.45_f32),
        (true, CommandId::TonalSelect, "tonal_softness", 0.5_f32, 1.4_f32),
        (false, CommandId::TonalSelect, "tonal_softness", 0.5_f32, 1.4_f32),
    ] {
        let mut s = if sketch { sketch_session() } else { session(Platform::Gtk) };
        invoke(&mut s, cmd);
        let start_val = s.state.tool_settings.iter().find(|f| f.id == id).unwrap().value;
        let cid = UiSession::<Recorder>::test_contact_id(4001);
        let source = sketch.then(|| s.test_controls().find_action(ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: id.into(), value: 0.0 }).unwrap());
        let send = |s: &mut UiSession<Recorder>, phase: ContactPhase, value: f32| {
            let contact = UiAction::ToolSettingContact { id: id.into(), phase, value: Some(value), gesture_id: 0 };
            let action = if let Some(source) = source {
                match phase {
                    ContactPhase::Down => ControlInput::down(source, cid, s.state.phone.turn_generation, contact),
                    ContactPhase::Move => ControlInput::moved(cid, contact),
                    ContactPhase::Up => ControlInput::up(cid, contact),
                    ContactPhase::Cancel => ControlInput::cancel(cid),
                }
            } else {
                UiAction::ToolSettingContact { id: id.into(), phase, value: Some(value), gesture_id: 4001 }
            };
            s.dispatch(action).unwrap();
        };

        send(&mut s, ContactPhase::Down, start_val);
        send(&mut s, ContactPhase::Move, mid);
        assert!((s.state.tool_settings.iter().find(|f| f.id == id).unwrap().value - mid).abs() < 1e-3);

        set_sel(&mut s, Some([80., 80., 220., 220.]));
        assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Selection));
        set_sel(&mut s, Some([120., 120., 360., 360.]));
        invoke(&mut s, CommandId::ShowCanvasActionBar);
        assert!(s.state.canvas_bar.is_none());
        invoke(&mut s, CommandId::ShowCanvasActionBar);
        assert_eq!(s.state.canvas_bar.as_ref().map(|b| b.context.kind), Some(CanvasBarKind::Selection));
        set_sel(&mut s, None);
        assert!(s.state.canvas_bar.is_none());

        assert!(s.controls.active_settings.iter().any(|e| e.setting_id == id), "sketch={sketch} {id}: drag stayed live through selection bar changes");
        send(&mut s, ContactPhase::Move, end_val);
        send(&mut s, ContactPhase::Up, end_val);
        assert!((s.state.tool_settings.iter().find(|f| f.id == id).unwrap().value - end_val).abs() < 1e-3);
        assert!(s.controls.active_settings.is_empty());
    }

    let mut sw = sketch_session();
    invoke(&mut sw, CommandId::AutoSelect);
    let initial_tol = sw.state.tool_settings.iter().find(|f| f.id == "tolerance").unwrap().value;
    let tol_ref = sw.test_controls().find_action(ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: "tolerance".into(), value: 0.0 }).unwrap();
    let cid = UiSession::<Recorder>::test_contact_id(4050);
    sw.dispatch(ControlInput::down(tol_ref, cid, sw.state.phone.turn_generation, UiAction::ToolSettingContact { id: "tolerance".into(), phase: ContactPhase::Down, value: Some(initial_tol), gesture_id: 0 })).unwrap();
    sw.dispatch(ControlInput::moved(cid, UiAction::ToolSettingContact { id: "tolerance".into(), phase: ContactPhase::Move, value: Some(0.6), gesture_id: 0 })).unwrap();
    invoke(&mut sw, CommandId::Pen);
    assert!(sw.controls.active_settings.is_empty());
    assert!((sw.region_tools.tolerance - 0.6).abs() < 1e-3, "tool switch finishes held tolerance at its last value");
    let late = sw.dispatch(ControlInput::up(cid, UiAction::ToolSettingContact { id: "tolerance".into(), phase: ContactPhase::Up, value: Some(0.6), gesture_id: 0 })).unwrap();
    assert_eq!(late.regions, 0);

    let finish_modes = ["transform-button", "escape", "undo"];
    for mode in finish_modes {
        let mut s = sketch_session();
        let a = surface_at(&s, [200., 200.]);
        let b = surface_at(&s, [300., 300.]);
        press(&mut s, 1, &[a, b]);
        let undo_before = s.engine.undo_len();
        invoke(&mut s, CommandId::ScaleRotate);
        let angle_ref = s.test_controls().find_action(ControlSurface::CanvasBar, &UiAction::SetToolSetting { id: "transform_angle".into(), value: 0.0 }).unwrap();
        let cid = UiSession::<Recorder>::test_contact_id(5001);
        s.dispatch(ControlInput::down(angle_ref, cid, s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "transform_angle".into(), phase: ContactPhase::Down, value: Some(0.0), gesture_id: 0 })).unwrap();
        s.dispatch(ControlInput::moved(cid, UiAction::ToolSettingContact { id: "transform_angle".into(), phase: ContactPhase::Move, value: Some(0.45), gesture_id: 0 })).unwrap();
        assert!((s.state.tool_settings.iter().find(|f| f.id == "transform_angle").unwrap().value - 0.45).abs() < 1e-3);

        match mode {
            "transform-button" => {
                let id = s.state.workspace.layout.header.entries().find_map(|e| {
                    (e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::ScaleRotate } }).then_some(e.id)
                }).unwrap();
                s.dispatch(UiAction::ActivateHeaderItem { id }).unwrap();
            }
            "escape" => { invoke(&mut s, CommandId::CancelTransform); }
            "undo" => { invoke(&mut s, CommandId::Undo); }
            _ => unreachable!(),
        }
        if mode == "transform-button" && s.content_bounds.baking() {
            let output = transform_pixels::completed_bake(&transform_pixels::frozen_plan(&s));
            transform_pixels::bake_reply(&mut s, Ok(layer_render::SnapshotResult::TransformPixels(output)));
            s.frame(10, 10).unwrap();
        }
        if mode == "undo" {
            assert!(s.operation.active(), "undo: transform stays open");
            assert!(s.state.tool_settings.iter().find(|f| f.id == "transform_angle").unwrap().value.abs() < 1e-3, "undo: held angle reverted to cursor");
            assert!(!s.command(CommandId::Undo).enabled && !s.command(CommandId::Redo).enabled);
        } else {
            assert!(!s.operation.active(), "{mode}: transform ended");
        }
        assert!(s.controls.active_settings.is_empty(), "{mode}: nothing left held");
        let expected_undo = undo_before + usize::from(mode == "transform-button");
        assert_eq!(s.engine.undo_len(), expected_undo, "{mode}: transform-button applies held angle; escape and undo revert it");
        let late = s.dispatch(ControlInput::cancel(cid)).unwrap();
        assert_eq!(late.regions, 0);
    }
}

#[test]
fn brush_settings_bar_visibility_matrix_covers_workspace_halo_panel_strip_zen_and_editor() {
    let make_preset = |preset: WorkspacePreset, phone: bool| {
        let mut s = session(Platform::Gtk);
        let vp = if phone { [390., 844.] } else { [1400., 900.] };
        s.set_viewport(vp, vp.map(|v| v as u32)).unwrap();
        let layout = preset.layout(Platform::Gtk);
        let capture = WorkspaceCapture::from_template(&layout).unwrap();
        s.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
        s.state.phone.preset = preset;
        let _ = s.finish_workspace_startup();
        invoke(&mut s, CommandId::DrawingBrush);
        s
    };

    let pull_brush_bubble = |s: &mut UiSession<Recorder>, brush_id: u32| -> u32 {
        let grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: brush_id } };
        let vp = [1400., 900.];
        for (phase, pos) in [(ContactPhase::Down, [60., 60.]), (ContactPhase::Move, [300., 300.]), (ContactPhase::Up, [300., 300.])] {
            s.dispatch(UiAction::Bubble {
                action: BubbleAction::Drag { grab, phase, position: pos, viewport: vp, velocity: None, drop_under: crate::DropSurface::Canvas },
            }).unwrap();
        }
        s.state.workspace.layout.bubbles.bubbles.last().unwrap().id
    };

    let mut sketch = make_preset(WorkspacePreset::Painter, false);
    assert!(sketch.state.settings_bar.as_ref().and_then(|b| b.key.as_deref()).is_some_and(|k| k.starts_with("brush/")), "Sketch shows brush bar by default");
    let brush_id = sketch.state.brush.preset;
    let bubble_id = pull_brush_bubble(&mut sketch, brush_id);
    assert!(sketch.halo().is_some(), "dragging brush bubble opens halo");
    assert!(sketch.state.settings_bar.is_none(), "bubble halo hides brush bar");
    sketch.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: bubble_id, position: [0.; 2] } }).unwrap();
    assert!(sketch.halo().is_none(), "tapping closes halo");
    assert!(sketch.state.settings_bar.is_some(), "closing halo restores brush bar");
    sketch.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: bubble_id, position: [0.; 2] } }).unwrap();
    assert!(sketch.halo().is_some(), "tapping again reopens halo");
    assert!(sketch.state.settings_bar.is_none(), "reopening halo hides brush bar");
    sketch.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: bubble_id, position: [0.; 2] } }).unwrap();
    assert!(sketch.state.settings_bar.is_some());

    invoke(&mut sketch, CommandId::ZenMode);
    assert!(sketch.state.settings_bar.is_none(), "zen hides brush bar in Sketch");
    invoke(&mut sketch, CommandId::ZenMode);
    assert!(sketch.state.settings_bar.is_some(), "leaving zen restores brush bar");

    invoke(&mut sketch, CommandId::EditBrush);
    assert!(sketch.state.settings_bar.is_none(), "opening Brush Settings editor hides brush bar");
    invoke(&mut sketch, CommandId::EditBrush);
    assert!(sketch.state.settings_bar.is_some(), "closing Brush Settings editor restores brush bar");

    let mut paint = make_preset(WorkspacePreset::Illustrator, false);
    assert!(paint.panel_visible(Panel::ToolSettings), "Paint starts with Tool panel visible");
    assert!(paint.state.settings_bar.is_none(), "visible Tool panel hides brush bar in Paint");
    let sizes_group = paint.state.workspace.layout.panel_group(Panel::Sizes).unwrap();
    if paint.state.workspace.layout.panel_group(Panel::ToolSettings) == Some(sizes_group) {
        paint.dispatch(UiAction::SelectPanelTab { group: sizes_group, panel: Panel::Sizes }).unwrap();
        assert!(!paint.panel_visible(Panel::ToolSettings), "Tool panel tabbed away");
        assert!(paint.state.settings_bar.is_some(), "tabbing Tool panel away shows brush bar in Paint");
        invoke(&mut paint, CommandId::Fill);
        assert!(paint.state.settings_bar.is_none(), "non-brush Fill stays Sketch-only in Paint");
        invoke(&mut paint, CommandId::DrawingBrush);
        assert!(paint.state.settings_bar.is_some());
        invoke(&mut paint, CommandId::ZenMode);
        assert!(paint.state.settings_bar.is_none(), "zen hides brush bar in Paint");
        invoke(&mut paint, CommandId::ZenMode);
        assert!(paint.state.settings_bar.is_some());
        invoke(&mut paint, CommandId::EditBrush);
        assert!(paint.state.settings_bar.is_none(), "Brush Settings hides brush bar in Paint");
        invoke(&mut paint, CommandId::EditBrush);
        assert!(paint.state.settings_bar.is_some());
        paint.dispatch(UiAction::SelectPanelTab { group: sizes_group, panel: Panel::ToolSettings }).unwrap();
        assert!(paint.state.settings_bar.is_none(), "activating Tool panel tab hides brush bar again");
    }
    customize(&mut paint, CustomizationAction::SetPanelVisible { panel: Panel::ToolSettings, visible: false });
    assert!(paint.state.settings_bar.is_some(), "hiding Tool panel shows brush bar in Paint");
    customize(&mut paint, CustomizationAction::SetPanelVisible { panel: Panel::ToolSettings, visible: true });
    assert!(paint.state.settings_bar.is_none(), "showing Tool panel hides brush bar again");

    let mut photo = make_preset(WorkspacePreset::Photographer, false);
    assert!(photo.brush_settings_shown_elsewhere(), "Photo top ToolOptions strip counts as shown elsewhere");
    assert!(photo.state.settings_bar.is_none(), "Photo strip hides brush bar");
    let options_panels: Vec<_> = photo.state.workspace.layout.panels.iter()
        .filter(|p| matches!(&p.content, PanelContent::Toolbar { tiles, .. } if tiles.iter().any(|t| matches!(t.control, ToolbarControl::ToolOptions { .. }))))
        .map(|p| p.id)
        .collect();
    assert!(!options_panels.is_empty(), "Photo has a ToolOptions toolbar");
    for panel in &options_panels {
        customize(&mut photo, CustomizationAction::SetPanelVisible { panel: *panel, visible: false });
    }
    if photo.panel_visible(Panel::ToolSettings) {
        customize(&mut photo, CustomizationAction::SetPanelVisible { panel: Panel::ToolSettings, visible: false });
    }
    assert!(photo.state.settings_bar.is_some(), "hiding Photo ToolOptions strip shows brush bar");
    invoke(&mut photo, CommandId::Fill);
    assert!(photo.state.settings_bar.is_none(), "non-brush tools stay Sketch-only in Photo");
    invoke(&mut photo, CommandId::DrawingBrush);
    assert!(photo.state.settings_bar.is_some());
    for panel in &options_panels {
        customize(&mut photo, CustomizationAction::SetPanelVisible { panel: *panel, visible: true });
    }
    assert!(photo.state.settings_bar.is_none(), "restoring Photo strip hides brush bar");

    for preset in [WorkspacePreset::Painter, WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut phone = make_preset(preset, true);
        assert!(phone.phone_layout().is_some());
        if preset == WorkspacePreset::Painter {
            assert!(phone.state.settings_bar.is_none(), "phone Sketch hides tool settings bar by default");
            invoke(&mut phone, CommandId::ShowToolSettingsBar);
        }
        assert!(phone.state.settings_bar.is_some(), "phone {preset:?} shows brush bar");
        invoke(&mut phone, CommandId::ZenMode);
        assert!(phone.state.settings_bar.is_none(), "phone {preset:?} zen hides brush bar");
        invoke(&mut phone, CommandId::ZenMode);
        assert!(phone.state.settings_bar.is_some());
        invoke(&mut phone, CommandId::EditBrush);
        assert!(phone.state.settings_bar.is_none(), "phone {preset:?} brush editor hides brush bar");
        invoke(&mut phone, CommandId::EditBrush);
        assert!(phone.state.settings_bar.is_some());
    }
}

#[test]
fn brush_settings_bar_follows_bubble_ring_saves_per_brush_matches_halo_undo_and_loads_compat() {
    let mut s = sketch_session();
    invoke(&mut s, CommandId::DrawingBrush);
    let preset = s.state.brush.preset;
    let key = format!("brush/{preset}");
    assert!(is_settings_bar_key(&key));
    assert!(!is_settings_bar_key("brush/"));
    assert!(!is_settings_bar_key("brush/abc"));
    assert!(!is_settings_bar_key("brush/01"));
    assert!(!is_settings_bar_key("brush/0"));

    let bar = s.state.settings_bar.as_ref().unwrap().clone();
    assert_eq!(bar.key.as_deref(), Some(key.as_str()));
    assert_eq!(bar.label.as_deref(), s.tools.label(preset, s.localization()).as_deref());
    let ring_ids: Vec<_> = s.brush_ring_settings().into_iter().map(|f| f.id).collect();
    let bar_ids: Vec<_> = bar.items.iter().filter_map(|i| i.setting_id()).collect();
    assert_eq!(bar_ids, ring_ids, "default bar matches bubble ring in exact order");
    assert!(!bar.entries.iter().any(|e| e.id == "edit_brush"), "EditBrush is in footer, not toggleable entries");

    s.dispatch(UiAction::Bubble { action: BubbleAction::ToggleRingSetting { brush: preset, setting: "hardness".into() } }).unwrap();
    let updated_ring: Vec<_> = s.brush_ring_settings().into_iter().map(|f| f.id).collect();
    let updated_bar: Vec<_> = s.state.settings_bar.as_ref().unwrap().items.iter().filter_map(|i| i.setting_id()).collect();
    assert_eq!(updated_bar, updated_ring, "bar follows bubble ring changes before bar has its own saved choice");

    let custom_entries = vec![
        BarEntry { id: "size".into(), visible: true },
        BarEntry { id: "hardness".into(), visible: true },
    ];
    customize(&mut s, CustomizationAction::SetBarSettings { key: key.clone(), entries: custom_entries });
    let own_ids: Vec<_> = s.state.settings_bar.as_ref().unwrap().items.iter().filter_map(|i| i.setting_id()).collect();
    assert_eq!(own_ids, vec!["size", "hardness"]);

    s.dispatch(UiAction::Bubble { action: BubbleAction::ToggleRingSetting { brush: preset, setting: "hardness".into() } }).unwrap();
    let still_own: Vec<_> = s.state.settings_bar.as_ref().unwrap().items.iter().filter_map(|i| i.setting_id()).collect();
    assert_eq!(still_own, vec!["size", "hardness"], "own saved bar choice stops following ring changes");

    customize(&mut s, CustomizationAction::ResetBarSettings { key: key.clone() });
    assert!(!s.state.workspace.layout.bar_settings.contains_key(&key));
    let after_reset: Vec<_> = s.state.settings_bar.as_ref().unwrap().items.iter().filter_map(|i| i.setting_id()).collect();
    let current_ring: Vec<_> = s.brush_ring_settings().into_iter().map(|f| f.id).collect();
    assert_eq!(after_reset, current_ring, "Reset returns to bubble ring list");

    let mut halo_s = sketch_session();
    invoke(&mut halo_s, CommandId::DrawingBrush);
    let mut bar_s = sketch_session();
    invoke(&mut bar_s, CommandId::DrawingBrush);
    let h_undo_before = halo_s.engine.undo_len();
    let b_undo_before = bar_s.engine.undo_len();
    let grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: preset } };
    for (phase, pos) in [(ContactPhase::Down, [60., 60.]), (ContactPhase::Move, [300., 300.]), (ContactPhase::Up, [300., 300.])] {
        halo_s.dispatch(UiAction::Bubble {
            action: BubbleAction::Drag { grab, phase, position: pos, viewport: [1400., 900.], velocity: None, drop_under: crate::DropSurface::Canvas },
        }).unwrap();
    }
    let bubble_id = halo_s.state.workspace.layout.bubbles.bubbles.last().unwrap().id;
    assert!(halo_s.halo().is_some(), "dragged brush bubble opens halo");
    let ring = halo_s.bubbles().into_iter().find(|b| b.id == bubble_id).unwrap().rings.into_iter().find(|r| r.setting == "smoothing_strength").unwrap();
    let p0 = ring.arc.point(0.2);
    let p1 = ring.arc.point(0.8);
    halo_s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: bubble_id, phase: ContactPhase::Down, position: p0, contact: None } }).unwrap();
    halo_s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: bubble_id, phase: ContactPhase::Move, position: p1, contact: None } }).unwrap();
    halo_s.dispatch(UiAction::Bubble { action: BubbleAction::Ring { id: bubble_id, phase: ContactPhase::Up, position: p1, contact: None } }).unwrap();

    let smoothing_ref = bar_s.test_controls().find_action(ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.0 }).unwrap();
    let cid = UiSession::<Recorder>::test_contact_id(901);
    bar_s.dispatch(ControlInput::down(smoothing_ref, cid, bar_s.state.phone.turn_generation, UiAction::ToolSettingContact { id: "smoothing_strength".into(), phase: ContactPhase::Down, value: Some(0.2), gesture_id: 0 })).unwrap();
    bar_s.dispatch(ControlInput::moved(cid, UiAction::ToolSettingContact { id: "smoothing_strength".into(), phase: ContactPhase::Move, value: Some(0.8), gesture_id: 0 })).unwrap();
    bar_s.dispatch(ControlInput::up(cid, UiAction::ToolSettingContact { id: "smoothing_strength".into(), phase: ContactPhase::Up, value: Some(0.8), gesture_id: 0 })).unwrap();
    assert_eq!(bar_s.engine.undo_len() - b_undo_before, halo_s.engine.undo_len() - h_undo_before, "slider move matches halo undo history");

    let oil = DefaultBrushPreset::HogFlat as u32;
    let oil_key = format!("brush/{oil}");
    s.dispatch(UiAction::SelectBrush { id: oil }).unwrap();
    fn visible(s: &UiSession<Recorder>) -> Vec<&str> {
        s.state.settings_bar.as_ref().unwrap().items.iter().filter_map(|i| i.setting_id()).collect()
    }
    let partial = vec![BarEntry { id: "pull".into(), visible: true }];
    customize(&mut s, CustomizationAction::SetBarSettings { key: oil_key.clone(), entries: partial.clone() });
    assert_eq!(visible(&s), vec!["pull"]);
    assert!(s.state.settings_bar.as_ref().unwrap().entries.iter().any(|e| e.id == "charge" && !e.visible));
    assert_eq!(s.state.workspace.layout.bar_settings.get(&oil_key), Some(&partial));

    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Duplicate }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: crate::BrushSettingsAction::Close }).unwrap();
    let copy = s.state.brush.preset;
    assert_eq!(visible(&s), vec!["pull"], "copy inherits base saved bar");
    assert!(!s.state.workspace.layout.bar_settings.contains_key(&format!("brush/{copy}")));
    s.dispatch(UiAction::Bubble { action: BubbleAction::ToggleRingSetting { brush: copy, setting: "angle".into() } }).unwrap();
    assert_eq!(
        s.state.workspace.layout.bubbles.ring(oil),
        Some(["pull", "charge", "angle"].map(String::from).as_slice()),
        "first ring toggle on a copy seeds from its base brush defaults",
    );

    s.dispatch(UiAction::SelectBrush { id: oil }).unwrap();
    let legacy_hidden = vec![BarEntry { id: "pull".into(), visible: false }];
    customize(&mut s, CustomizationAction::SetBarSettings { key: oil_key.clone(), entries: legacy_hidden });
    assert!(visible(&s).is_empty(), "old all-hidden list missing charge stays empty");
    customize(&mut s, CustomizationAction::SetBarSettings { key: oil_key.clone(), entries: Vec::new() });
    assert!(visible(&s).is_empty(), "empty saved list stays empty");
    customize(&mut s, CustomizationAction::ResetBarSettings { key: oil_key });
    assert_eq!(visible(&s), vec!["pull", "charge", "angle"]);

    let mut raw = serde_json::to_value(WorkspacePreset::Painter.layout(Platform::Gtk)).unwrap();
    raw["bar_settings"] = serde_json::json!({
        key.clone(): [{"id": "size", "visible": true}],
        "brush/garbage": [{"id": "size", "visible": true}],
        "brush/0": [{"id": "size", "visible": true}],
        "brush/9999999": [{"id": "size", "visible": true}],
        "future_tool": [{"id": "x", "visible": true}],
    });
    let mut restored: DockLayout = serde_json::from_value(raw).unwrap();
    restored.retain_admitted();
    assert!(restored.bar_settings.contains_key(&key), "valid brush key survives");
    assert!(!restored.bar_settings.contains_key("brush/garbage"));
    assert!(!restored.bar_settings.contains_key("brush/0"));
    assert!(!restored.bar_settings.contains_key("brush/9999999"));
    assert!(restored.bar_settings.contains_key("future_tool"), "unknown non-brush keys stay intact");
}

#[test]
fn saved_brush_bar_never_lights_up_omitted_ring_defaults() {
    use crate::BrushSettingsAction;
    use layer_core::DefaultBrushPreset;

    let mut s = sketch_session();
    let oil_stick = DefaultBrushPreset::OilStick as u32;
    let key = format!("brush/{oil_stick}");
    s.dispatch(UiAction::SelectBrush { id: oil_stick }).unwrap();
    let ring_ids: Vec<_> = s.brush_ring_settings().into_iter().map(|f| f.id).collect();
    assert!(ring_ids.len() >= 2, "expected multiple default ring settings: {ring_ids:?}");
    let first = ring_ids[0];
    let second = ring_ids[1];

    fn visible_ids(s: &UiSession<Recorder>) -> Vec<&str> {
        s.state.settings_bar.as_ref().unwrap().items.iter().filter_map(|i| i.setting_id()).collect()
    }

    let partial = vec![BarEntry { id: first.into(), visible: true }];
    customize(&mut s, CustomizationAction::SetBarSettings { key: key.clone(), entries: partial.clone() });
    assert_eq!(visible_ids(&s), vec![first], "partial saved bar must not light up omitted default {second}");
    assert!(
        s.state.settings_bar.as_ref().unwrap().entries.iter().any(|e| e.id == second && !e.visible),
        "omitted default {second} stays available hidden"
    );
    assert_eq!(s.state.workspace.layout.bar_settings.get(&key), Some(&partial), "opening bar never mutates stored entries");

    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    let copy = s.state.brush.preset;
    assert_ne!(copy, oil_stick);
    assert_eq!(visible_ids(&s), vec![first], "copy inherits base saved bar without lighting up omitted defaults");
    assert!(!s.state.workspace.layout.bar_settings.contains_key(&format!("brush/{copy}")));

    s.dispatch(UiAction::SelectBrush { id: oil_stick }).unwrap();
    let all_off = vec![BarEntry { id: "size".into(), visible: false }];
    customize(&mut s, CustomizationAction::SetBarSettings { key: key.clone(), entries: all_off });
    assert!(visible_ids(&s).is_empty(), "all-off saved list lacking ring IDs stays empty");

    customize(&mut s, CustomizationAction::SetBarSettings { key: key.clone(), entries: Vec::new() });
    assert!(visible_ids(&s).is_empty(), "empty saved list stays empty");
    assert!(!s.state.settings_bar.as_ref().unwrap().entries.is_empty(), "omitted controls stay available hidden");

    let with_extra = vec![BarEntry { id: "opacity".into(), visible: true }];
    customize(&mut s, CustomizationAction::SetBarSettings { key: key.clone(), entries: with_extra });
    assert_eq!(visible_ids(&s), vec!["opacity"], "saved bound setting outside panel still binds without lighting up defaults");

    customize(&mut s, CustomizationAction::ResetBarSettings { key: key.clone() });
    assert_eq!(visible_ids(&s), ring_ids, "reset resumes default ring list");
}

#[test]
fn toolbar_header_and_settings_bar_resolve_one_icon_per_command() {
    let mut s = sketch_session();
    invoke(&mut s, CommandId::Fill);
    let source = s.state.settings_bar.as_ref().unwrap().entries.iter()
        .find(|e| e.id == "selection-source").unwrap().item.as_ref().unwrap();
    let ToolOption::Choice { items, .. } = &source.option else { panic!("selection-source choice") };
    assert_eq!(
        items.iter().find(|c| matches!(c.action, UiAction::Invoke { command: CommandId::SelectionVisible })).unwrap().icon,
        CommandId::SelectionVisible.icon().unwrap(),
    );
    assert_eq!(
        items.iter().find(|c| matches!(c.action, UiAction::Invoke { command: CommandId::SelectionEditing })).unwrap().icon,
        CommandId::SelectionEditing.icon().unwrap(),
    );

    let tile_icon = |state: &UiState, control| {
        let (choice, tooltip) = crate::customization::tile_copy(state, control);
        crate::customization::control_view(state, control, None, Some(1), Default::default(), choice, &tooltip).choice.icon
    };
    assert_eq!(
        tile_icon(s.state(), ToolbarControl::Command { command: CommandId::SelectionVisible }),
        CommandId::SelectionVisible.icon().unwrap(),
    );
    assert_eq!(
        tile_icon(s.state(), ToolbarControl::Command { command: CommandId::SelectionEditing }),
        CommandId::SelectionEditing.icon().unwrap(),
    );
    let published = s.command(CommandId::DrawingBrush).icon.unwrap();
    assert_eq!(tile_icon(s.state(), ToolbarControl::Command { command: CommandId::DrawingBrush }), published);
    assert_eq!(crate::tool_icon(s.state(), ToolbarControl::Command { command: CommandId::DrawingBrush }), published);

    invoke(&mut s, CommandId::Lasso);
    let select_group = tile_icon(s.state(), ToolbarControl::Command { command: CommandId::Select });
    assert_eq!(select_group, CommandId::Lasso.icon().unwrap());
    let header_select = s.header_view().items.into_iter()
        .find(|v| v.resolved_control == Some(ToolbarControl::Command { command: CommandId::Lasso }))
        .expect("resolved select group in Sketch header");
    assert_eq!(header_select.icon, select_group);
}

#[test]
fn show_bar_switches_publish_matching_checkmarks_everywhere() {
    let find_in_menu = |s: &UiSession<Recorder>, sections: &[Vec<ContextMenuItem>], cmd: CommandId| -> Option<bool> {
        sections.iter().flatten().find_map(|item| match &item.action {
            Some(UiAction::Invoke { command }) if *command == cmd => item.selected,
            Some(UiAction::Control { input })
                if matches!(s.preview_control_action(input), Some(UiAction::Invoke { command }) if *command == cmd) =>
            {
                item.selected
            }
            _ => None,
        })
    };
    let find_in_primary = |s: &UiSession<Recorder>, menu: &ContextMenu, cmd: CommandId| -> Option<bool> {
        let view = menu.sections.iter().flatten().find(|i| i.page == Some(MenuPageId::Application(ApplicationMenu::View)))?;
        find_in_menu(s, &view.sections, cmd)
    };
    let find_in_search = |s: &mut UiSession<Recorder>, query: &str| -> bool {
        invoke(s, CommandId::SearchCommands);
        s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: query.into() } }).unwrap();
        let selected = s.state.command_search.as_ref().unwrap().results.iter()
            .find(|r| r.label == query)
            .expect("command in search")
            .selected;
        s.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Close }).unwrap();
        selected
    };

    let mut paint = session(Platform::Gtk);
    paint.set_viewport([1400., 900.], [1400, 900]).unwrap();
    let mut sketch = sketch_session();
    let mut phone = session(Platform::Gtk);
    phone.mutate_session(|m| m.workspace.layout = WorkspacePreset::Illustrator.layout(Platform::Gtk)).unwrap();
    phone.state.phone.preset = WorkspacePreset::Illustrator;
    phone.set_viewport([390., 844.], [390, 844]).unwrap();
    let mut phone_sketch = sketch_session();
    phone_sketch.set_viewport([390., 844.], [390, 844]).unwrap();
    assert_eq!(find_in_primary(&phone_sketch, &phone_sketch.phone_menu().unwrap().list, CommandId::ShowToolSettingsBar), Some(false));

    for cmd in [CommandId::ShowCanvasActionBar, CommandId::ShowToolSettingsBar] {
        let query = cmd.label().to_string();
        for expected in [true, false, true] {
            assert_eq!(find_in_menu(&paint, &paint.application_menu(ApplicationMenu::View).sections, cmd), Some(expected), "desktop View {cmd:?}={expected}");
            assert_eq!(find_in_primary(&sketch, &sketch.application_menu(ApplicationMenu::Primary), cmd), Some(expected), "Sketch Capy menu {cmd:?}={expected}");
            assert_eq!(find_in_primary(&phone, &phone.phone_menu().unwrap().list, cmd), Some(expected), "phone menu {cmd:?}={expected}");
            assert_eq!(find_in_search(&mut paint, &query), expected, "command search {cmd:?}={expected}");
            if cmd == CommandId::ShowCanvasActionBar {
                invoke(&mut paint, CommandId::ScaleRotate);
                let bar_ctx = paint.state.canvas_bar.as_ref().unwrap().context;
                let more = paint.canvas_bar_menu(bar_ctx, paint.state.canvas_bar.as_ref().unwrap().items.len()).unwrap();
                assert_eq!(find_in_menu(&paint, &more.sections, cmd), Some(expected), "canvas bar More {cmd:?}={expected}");
                invoke(&mut paint, CommandId::CancelTransform);
            }
            invoke(&mut paint, cmd);
            invoke(&mut sketch, cmd);
            invoke(&mut phone, cmd);
        }
    }
}

#[test]
fn show_tool_settings_bar_hides_tool_and_brush_bars_keeps_filter_trials_and_is_only_in_the_view_menu() {
    let bar_offers_toggle = |s: &mut UiSession<Recorder>| s.test_controls()
        .wrap_action(ControlSurface::SettingsBar, UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).is_some();
    let mut s = sketch_session();
    assert!(s.state.workspace.layout.tool_settings_bar);
    assert!(s.state.settings_bar.is_some(), "brush bar visible by default");

    invoke(&mut s, CommandId::ShowToolSettingsBar);
    assert!(!s.state.workspace.layout.tool_settings_bar);
    assert!(s.state.settings_bar.is_none(), "Off hides brush bar");
    assert!(s.state.notice.is_none(), "View menu toggle shows no notice");

    invoke(&mut s, CommandId::Fill);
    assert!(s.state.settings_bar.is_none(), "Off hides tool settings bar");

    s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
    assert!(s.state.settings_bar.is_some(), "filter trial still shows bar when tool_settings_bar is off");
    assert!(!bar_offers_toggle(&mut s), "filter trial bar does not offer ShowToolSettingsBar");
    let serial = s.state.settings_bar.as_ref().unwrap().items.iter().find_map(|i| match &i.option {
        ToolOption::Property { trial_serial, .. } => *trial_serial,
        _ => None,
    }).expect("trial serial");
    s.dispatch(UiAction::Effect { action: EffectAction::DiscardTrial { serial } }).unwrap();
    assert!(s.state.settings_bar.is_none());

    invoke(&mut s, CommandId::ShowToolSettingsBar);
    assert!(s.state.workspace.layout.tool_settings_bar);
    assert!(s.state.settings_bar.is_some(), "On restores tool settings bar");

    assert!(!bar_offers_toggle(&mut s), "tool settings bar does not offer ShowToolSettingsBar");
    invoke(&mut s, CommandId::DrawingBrush);
    assert!(!bar_offers_toggle(&mut s), "brush bar does not offer ShowToolSettingsBar");

    let mut paint = session(Platform::Gtk);
    paint.set_viewport([1400., 900.], [1400, 900]).unwrap();
    invoke(&mut paint, CommandId::ScaleRotate);
    let hide_action_bar = paint.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::ShowCanvasActionBar }).unwrap();
    paint.dispatch(hide_action_bar).unwrap();
    assert!(!paint.state.workspace.layout.canvas_bar);
    let cnotice = paint.state.notice.clone().expect("hiding canvas bar from More shows notice");
    assert!(cnotice.text.contains("Canvas action bar"), "notice names bar: {}", cnotice.text);
    assert!(cnotice.text.contains("View") && !cnotice.text.contains("Main Menu"), "desktop notice uses View path: {}", cnotice.text);
    paint.dispatch(UiAction::Notice { id: cnotice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(paint.state.workspace.layout.canvas_bar, "Undo restores canvas action bar");

    let mut raw = serde_json::to_value(&s.state.workspace.layout).unwrap();
    raw.as_object_mut().unwrap().remove("tool_settings_bar");
    let missing: DockLayout = serde_json::from_value(raw.clone()).unwrap();
    assert!(missing.tool_settings_bar, "missing tool_settings_bar defaults to true");
    raw["tool_settings_bar"] = serde_json::json!("bogus");
    let bogus: DockLayout = serde_json::from_value(raw).unwrap();
    assert!(bogus.tool_settings_bar, "unreadable tool_settings_bar defaults to true");
}

#[test]
fn bar_hidden_notice_undo_retires_on_newer_workspace_edit_and_workspace_switch() {
    let hide_canvas_bar = |s: &mut UiSession<Recorder>| {
        invoke(s, CommandId::ScaleRotate);
        let hide = s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::ShowCanvasActionBar }).unwrap();
        s.dispatch(hide).unwrap();
        assert!(!s.state.workspace.layout.canvas_bar);
    };
    let mut s = sketch_session();
    hide_canvas_bar(&mut s);
    let notice = s.state.notice.clone().expect("hide notice");
    assert_eq!(notice.actions.len(), 1);
    assert_eq!(notice.actions[0].id, NoticeActionId::Undo);

    invoke(&mut s, CommandId::ShowToolSettingsBar);
    assert!(!s.state.workspace.layout.tool_settings_bar);
    let updated = s.state.notice.as_ref().expect("notice stays without stale Undo");
    assert!(updated.actions.is_empty(), "later workspace edit retires Undo action on notice: {:?}", updated.actions);
    assert!(
        s.dispatch(UiAction::Notice { id: notice.id, accept: true, action: Some(NoticeActionId::Undo) }).is_err(),
        "stale Undo action must be rejected"
    );
    assert!(!s.state.workspace.layout.tool_settings_bar, "unrelated settings bar toggle must not be reversed");
    assert!(!s.state.workspace.layout.canvas_bar);

    let managed = |id: &str, name: &str, baseline: DockLayout| crate::ManagedWorkspace {
        id: id.into(),
        name: name.into(),
        baseline,
        choices: Vec::new(),
        switcher: Vec::new(),
        switcher_phone_grids: Default::default(),
    };
    let mut ws = sketch_session();
    let baseline = ws.state.workspace.layout.clone();
    ws.configure_workspace_manager(managed("ws-a", "A", baseline.clone())).unwrap();
    hide_canvas_bar(&mut ws);
    let ws_gen = ws.workspace_history.generation();
    let ws_notice = ws.state.notice.clone().expect("workspace hide notice");
    ws.configure_workspace_manager(managed("ws-b", "B", baseline)).unwrap();
    assert_eq!(ws.workspace_history.generation(), ws_gen, "switch keeps equal history generation");
    assert!(ws.state.notice.as_ref().unwrap().actions.is_empty(), "switching workspace retires Undo even with equal generation");
    assert!(
        ws.dispatch(UiAction::Notice { id: ws_notice.id, accept: true, action: Some(NoticeActionId::Undo) }).is_err(),
        "retired Undo after workspace switch cannot run"
    );
    assert!(!ws.state.workspace.layout.canvas_bar);

    let mut late = sketch_session();
    hide_canvas_bar(&mut late);
    let late_notice = late.state.notice.clone().expect("late notice");
    late.managed_workspace = Some(managed("ws-late", "Late", late.state.workspace.layout.clone()));
    late.dispatch(UiAction::Notice { id: late_notice.id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
    assert!(late.state.notice.is_none(), "stale Undo consumes silently without raising an error notice");
    assert!(!late.state.workspace.layout.canvas_bar, "stale Undo must not revert layout");
}

#[test]
fn bar_hidden_notice_uses_resolved_menu_presentation_overflow_and_command_search_fallback() {
    use crate::{HeaderMenuPresentation as M, HeaderZone};

    let mut s = session(Platform::Gtk);
    s.set_viewport([1400., 900.], [1400, 900]).unwrap();
    let hide_action_bar_text = |s: &mut UiSession<Recorder>, menu: Option<M>| -> String {
        s.dispatch(UiAction::MeasureHeader { height: 48.0, items: Vec::new(), menu }).unwrap();
        invoke(s, CommandId::ScaleRotate);
        let hide_action = s.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::ShowCanvasActionBar }).unwrap();
        s.dispatch(hide_action).unwrap();
        let text = s.state.notice.as_ref().expect("hide notice").text.clone();
        let id = s.state.notice.as_ref().unwrap().id;
        s.dispatch(UiAction::Notice { id, accept: true, action: Some(NoticeActionId::Undo) }).unwrap();
        invoke(s, CommandId::CancelTransform);
        text
    };

    let wide = hide_action_bar_text(&mut s, Some(M::MenuBar));
    assert!(wide.contains("View") && !wide.contains("Main Menu"), "wide MenuLabels uses View: {wide}");

    let collapsed = hide_action_bar_text(&mut s, Some(M::MainMenu));
    assert!(collapsed.contains("Main Menu › View"), "collapsed MenuLabels uses Main Menu › View: {collapsed}");

    let overflow_labels = hide_action_bar_text(&mut s, Some(M::Overflow { zone: HeaderZone::Left, labels: true }));
    assert!(
        overflow_labels.contains("More left title-bar items › Menu Labels › View"),
        "overflowed MenuLabels names overflow menu: {overflow_labels}"
    );

    let overflow_menu = hide_action_bar_text(&mut s, Some(M::Overflow { zone: HeaderZone::Right, labels: false }));
    assert!(
        overflow_menu.contains("More right title-bar items › Main Menu › View"),
        "overflowed Main Menu names overflow menu: {overflow_menu}"
    );

    let removed = hide_action_bar_text(&mut s, Some(M::None));
    assert!(
        removed.contains("Search Commands") && !removed.contains("View"),
        "removed menu launcher falls back to command search: {removed}"
    );

    let mut mac = session(Platform::Mac);
    mac.set_viewport([1400., 900.], [1400, 900]).unwrap();
    let mac_text = hide_action_bar_text(&mut mac, Some(M::None));
    assert!(mac_text.contains("View") && !mac_text.contains("Main Menu"), "Mac native menu bar always uses View: {mac_text}");

    let mut phone = session(Platform::Gtk);
    phone.mutate_session(|m| m.workspace.layout = WorkspacePreset::Illustrator.layout(Platform::Gtk)).unwrap();
    phone.state.phone.preset = WorkspacePreset::Illustrator;
    phone.set_viewport([390., 844.], [390, 844]).unwrap();
    invoke(&mut phone, CommandId::ScaleRotate);
    let hide_phone = phone.test_wrap_control(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::ShowCanvasActionBar }).unwrap();
    phone.dispatch(hide_phone).unwrap();
    let phone_text = phone.state.notice.as_ref().expect("phone notice").text.clone();
    assert!(phone_text.contains("Main Menu › View"), "phone uses Main Menu › View: {phone_text}");

    let mut rec = session(Platform::Gtk);
    rec.set_viewport([1400., 900.], [1400, 900]).unwrap();
    let mut rec_layout = rec.state.workspace.layout.clone();
    let remove_ids: Vec<u32> = rec_layout.header.entries()
        .filter(|e| matches!(e.item, HeaderItem::Capy | HeaderItem::Workspaces | HeaderItem::Menu | HeaderItem::MenuLabels))
        .map(|e| e.id)
        .collect();
    for id in remove_ids {
        rec_layout.header.remove(id).unwrap();
    }
    rec.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout: rec_layout, ..rec.state.workspace.clone() }) }).unwrap();
    let projected = rec.state.workspace.layout.header.projected_for_host(Platform::Gtk, rec.state.gallery_available);
    assert!(projected.needs_recovery(false), "removing Capy, Workspaces, and menu items triggers recovery button");
    let inset = projected.size.recovery_inset();
    let mut geom = projected.resolve(1400., [0., inset], &[], false);
    geom.recovery = projected.needs_recovery(false).then(|| projected.size.recovery_bounds(1400., inset));
    assert!(geom.recovery.is_some_and(|b| b.width > 0. && b.height > 0.), "recovery bounds must be visible");
    assert_eq!(geom.menu_presentation(&projected, 200.0), M::MainMenu, "visible recovery button reports MainMenu");
    let rec_text = hide_action_bar_text(&mut rec, Some(geom.menu_presentation(&projected, 200.0)));
    assert!(rec_text.contains("Main Menu › View"), "recovery button layout uses Main Menu › View: {rec_text}");
    let rec_fallback = hide_action_bar_text(&mut rec, None);
    assert!(rec_fallback.contains("Main Menu › View"), "unmeasured recovery layout also uses Main Menu › View: {rec_fallback}");
}

#[test]
fn workspace_history_labels_tool_settings_bar_edits_separately_from_action_bar() {
    use crate::{LayoutChange, SettingsBarPosition};
    let mut s = sketch_session();
    let loc = s.state.localization.clone();

    invoke(&mut s, CommandId::ShowToolSettingsBar);
    let desc = s.workspace_history.snapshot().capture(&s.state.workspace).head.current.description;
    assert_eq!(desc, LayoutChange::ToolSettingsBar);
    assert_eq!(desc.display(&loc), "Changed tool settings bar");

    s.dispatch(UiAction::Customize {
        action: CustomizationAction::SetSettingsBarPosition { position: SettingsBarPosition::TopRight },
    }).unwrap();
    let pos_desc = s.workspace_history.snapshot().capture(&s.state.workspace).head.current.description;
    assert_eq!(pos_desc, LayoutChange::ToolSettingsBar);
    assert_eq!(pos_desc.display(&loc), "Changed tool settings bar");

    invoke(&mut s, CommandId::ShowCanvasActionBar);
    let action_desc = s.workspace_history.snapshot().capture(&s.state.workspace).head.current.description;
    assert_eq!(action_desc, LayoutChange::CanvasBar);
    assert_eq!(action_desc.display(&loc), "Changed canvas action bar");
}

#[test]
fn settings_bar_six_positions_clear_docks_and_floating_panels_round_trip_and_fallback() {
    use crate::SettingsBarPosition as P;
    let mut s = sketch_session();
    s.set_viewport([1440., 960.], [1440, 960]).unwrap();
    let mut layout = WorkspacePreset::Photographer.layout(Platform::Gtk);
    layout.settings_presentation = Some(SettingsPresentation::FixedBar);
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout, ..s.state.workspace.clone() }) }).unwrap();
    s.dispatch(UiAction::MovePanel {
        panel: Panel::Histogram,
        target: DockTarget::Float { position: [260., 120.] },
        viewport: [1440., 960.],
    }).unwrap();
    invoke(&mut s, CommandId::Fill);
    let bar = s.state.settings_bar.clone().expect("Fill settings bar");
    let m = CanvasBarMeasure {
        context: bar.context,
        items: vec![80.; bar.items.len()],
        completion: Vec::new(),
        label: 0.,
        more: 36.,
        height: 36.,
        gap: 6.,
        padding: 8.,
    };
    let resolved_base = s.layout([1440., 960.]);
    let floating: Vec<_> = resolved_base.groups.iter().filter(|g| g.floating).map(|g| g.bounds).collect();
    assert!(!floating.is_empty(), "desktop fixture has a floating panel");
    assert!(resolved_base.work_area.y > 0.0, "desktop fixture has top chrome/toolbar");

    let mut rects = Vec::new();
    for pos in P::ALL {
        s.dispatch(UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position: pos } }).unwrap();
        let resolved = s.layout([1440., 960.]);
        let (placed, _) = place_settings_bar(&bar, &m, &resolved);
        let b = placed.bounds;
        assert!(b.x >= resolved.work_area.x - 0.5 && b.x + b.width <= resolved.work_area.x + resolved.work_area.width + 0.5, "{pos:?} inside work_area X: {b:?}");
        assert!(b.y >= resolved.work_area.y - 0.5 && b.y + b.height <= resolved.work_area.y + resolved.work_area.height + 0.5, "{pos:?} inside work_area Y: {b:?}");
        for f in &floating {
            let overlap = b.x < f.x + f.width && b.x + b.width > f.x && b.y < f.y + f.height && b.y + b.height > f.y;
            assert!(!overlap, "{pos:?} overlaps floating panel {f:?}: {b:?}");
        }
        rects.push((pos, b));
    }
    let at = |p: P| rects.iter().find(|(k, _)| *k == p).unwrap().1;
    assert!(at(P::TopCenter).y + at(P::TopCenter).height < at(P::BottomCenter).y, "top sits above bottom");
    assert!(at(P::BottomLeft).x < at(P::BottomCenter).x && at(P::BottomCenter).x < at(P::BottomRight).x, "left < center < right");

    s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
    s.dispatch(UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position: P::TopRight } }).unwrap();
    let fbar = s.state.settings_bar.clone().expect("filter trial bar");
    let fm = CanvasBarMeasure { context: fbar.context, items: vec![80.; fbar.items.len()], completion: vec![36.; fbar.completion.len()], label: 0., more: 36., height: 36., gap: 6., padding: 8. };
    let (fplaced, _) = place_settings_bar(&fbar, &fm, &s.layout([1440., 960.]));
    assert!(fplaced.bounds.y < 300.0, "filter trial follows TopRight position: {:?}", fplaced.bounds);

    let saved = serde_json::to_value(&s.state.workspace.layout).unwrap();
    assert_eq!(saved["settings_bar_position"], serde_json::json!("top_right"));
    let round_trip: DockLayout = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(round_trip.settings_bar_position, P::TopRight);

    let mut unknown = saved.clone();
    unknown["settings_bar_position"] = serde_json::json!("middle_east");
    assert_eq!(serde_json::from_value::<DockLayout>(unknown).unwrap().settings_bar_position, P::BottomCenter);
    let mut missing = saved;
    missing.as_object_mut().unwrap().remove("settings_bar_position");
    assert_eq!(serde_json::from_value::<DockLayout>(missing).unwrap().settings_bar_position, P::BottomCenter);
}

#[test]
fn settings_bar_placement_reduces_panel_padding_before_overlap_and_minimizes_unavoidable_overlap() {
    use crate::SettingsBarPosition as P;
    let mut s = sketch_session();
    s.set_viewport([800., 600.], [800, 600]).unwrap();
    invoke(&mut s, CommandId::Fill);
    let bar = s.state.settings_bar.clone().expect("Fill bar");
    let item_w = 120.0;
    let m = CanvasBarMeasure {
        context: bar.context,
        items: vec![item_w; bar.items.len()],
        completion: Vec::new(),
        label: 0.,
        more: 36.,
        height: 36.,
        gap: 6.,
        padding: 8.,
    };
    let bar_w = fit_settings_bar_in(&bar, &m, 800. - 24., false).size[0];
    let panel_w = (800. - 12. - bar_w - 8.).round();
    let mut layout = WorkspacePreset::Photographer.layout(Platform::Gtk);
    layout.settings_presentation = Some(SettingsPresentation::FixedBar);
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(WorkspaceState { layout, ..s.state.workspace.clone() }) }).unwrap();
    s.dispatch(UiAction::MovePanel {
        panel: Panel::Histogram,
        target: DockTarget::Float { position: [0., 0.] },
        viewport: [800., 600.],
    }).unwrap();
    let mut resolved = s.layout([800., 600.]);
    resolved.work_area = Bounds { x: 0., y: 0., width: 800., height: 600. };
    resolved.status = Bounds::default();
    resolved.groups.retain(|g| g.floating);
    resolved.groups[0].bounds = Bounds { x: 0., y: 0., width: panel_w, height: 600. };
    let (placed, _) = place_settings_bar_at(&bar, &m, &resolved, P::BottomLeft);
    let b = placed.bounds;
    assert!(b.x >= panel_w, "reduced panel padding avoids overlap completely: {b:?} vs panel_w={panel_w}");
    assert!((b.x - (panel_w + 8.0)).abs() < 1.5, "keeps maximal 8px gap from panel and 12px from right edge: {b:?} vs panel_w={panel_w}");

    resolved.groups[0].bounds.width = panel_w + 120.0;
    let (tight, _) = place_settings_bar_at(&bar, &m, &resolved, P::BottomLeft);
    let tb = tight.bounds;
    let overlap_w = (tb.x + tb.width).min(panel_w + 120.0) - tb.x.max(0.0);
    assert!(overlap_w < bar_w - 50.0, "unavoidable overlap shifts right to minimize overlap area: {tb:?} overlap_w={overlap_w} bar_w={bar_w}");

    let mut vgap_m = m.clone();
    vgap_m.height = 40.0;
    let mut vgap_resolved = resolved.clone();
    let template_group = vgap_resolved.groups[0].clone();
    let mut top_panel = template_group.clone();
    top_panel.bounds = Bounds { x: 0., y: 0., width: 500., height: 260. };
    let mut bottom_panel = template_group;
    bottom_panel.bounds = Bounds { x: 0., y: 304., width: 500., height: 296. };
    vgap_resolved.groups = vec![top_panel.clone(), bottom_panel.clone()];
    let (vgap_placed, _) = place_settings_bar_at(&bar, &vgap_m, &vgap_resolved, P::TopLeft);
    let vb = vgap_placed.bounds;
    assert!(
        vb.intersection(top_panel.bounds).is_none() && vb.intersection(bottom_panel.bounds).is_none(),
        "vertical gap fallback clears both panels using unpadded edges: {vb:?}"
    );

    let mut tighter_bottom = bottom_panel;
    tighter_bottom.bounds = Bounds { x: 0., y: 290., width: 500., height: 310. };
    vgap_resolved.groups = vec![top_panel.clone(), tighter_bottom.clone()];
    let (vtight, _) = place_settings_bar_at(&bar, &vgap_m, &vgap_resolved, P::TopLeft);
    let vtb = vtight.bounds;
    let overlap_area = |b: Bounds| -> f32 {
        [top_panel.bounds, tighter_bottom.bounds].into_iter()
            .filter_map(|o| b.intersection(o))
            .map(|i| i.width * i.height)
            .sum()
    };
    let padded_only = Bounds { x: vtb.x, y: 272., width: vtb.width, height: vtb.height };
    assert!(
        overlap_area(vtb) < overlap_area(padded_only),
        "tight vertical gap least-overlap fallback uses unpadded edges: {vtb:?} vs padded y=272"
    );

    resolved.groups.clear();
    for pos in P::ALL {
        let b = place_settings_bar_at(&bar, &m, &resolved, pos).0.bounds;
        let center = [b.x + b.width * 0.5, b.y + b.height * 0.5];
        assert_eq!(nearest_settings_bar_position(&bar, &m, &resolved, center), (pos, b), "slot center resolves back to {pos:?} with matching bounds");
    }
}

#[test]
fn brush_loading_view_reports_real_progress_or_text_only_and_hides_when_ready_or_suppressed() {
    let mut s = sketch_session();
    assert_eq!(s.brush_loading(), None);

    s.renderer_mut().painting_unready = true;
    s.drawing_switch_pending = true;
    assert_eq!(s.brush_loading(), Some(BrushLoadingView { label: MessageId::COMMON_LOADING_BRUSH, progress: None }));
    s.drawing_switch_pending = false;
    assert_eq!(s.brush_loading(), Some(BrushLoadingView { label: MessageId::COMMON_LOADING_BRUSH, progress: None }));

    s.renderer_mut().brush_progress = Some((0, 1));
    assert_eq!(s.brush_loading(), Some(BrushLoadingView { label: MessageId::COMMON_LOADING_BRUSH, progress: None }));

    s.renderer_mut().brush_progress = Some((2, 8));
    assert_eq!(s.brush_loading(), Some(BrushLoadingView { label: MessageId::COMMON_LOADING_BRUSH, progress: Some(0.25) }));
    s.renderer_mut().brush_progress = Some((5, 8));
    assert_eq!(s.brush_loading(), Some(BrushLoadingView { label: MessageId::COMMON_LOADING_BRUSH, progress: Some(0.625) }));

    s.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
    assert!(!s.state().workspace.layout.tool_settings_bar);
    assert_eq!(s.brush_loading(), Some(BrushLoadingView { label: MessageId::COMMON_LOADING_BRUSH, progress: Some(0.625) }));

    s.set_viewport([390., 844.], [390, 844]).unwrap();
    assert_eq!(s.brush_loading(), Some(BrushLoadingView { label: MessageId::COMMON_LOADING_BRUSH, progress: Some(0.625) }));
    s.set_viewport([1440., 960.], [1440, 960]).unwrap();

    let mut paint = session(Platform::Gtk);
    paint.renderer_mut().painting_unready = true;
    paint.renderer_mut().brush_progress = Some((1, 4));
    assert_eq!(paint.brush_loading(), Some(BrushLoadingView { label: MessageId::COMMON_LOADING_BRUSH, progress: Some(0.25) }));

    s.renderer_mut().brush_unavailable = true;
    assert_eq!(s.brush_loading(), None);
    s.renderer_mut().brush_unavailable = false;

    s.dispatch(UiAction::Invoke { command: CommandId::Zoom }).unwrap();
    assert_eq!(s.brush_loading(), None);
    s.dispatch(UiAction::Invoke { command: CommandId::Brush }).unwrap();
    assert_eq!(s.brush_loading(), Some(BrushLoadingView { label: MessageId::COMMON_LOADING_BRUSH, progress: Some(0.625) }));

    s.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).unwrap();
    assert_eq!(s.brush_loading(), None);
    s.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).unwrap();

    s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
    assert_eq!(s.brush_loading(), None);
    let serial = s.filter_trial.as_ref().expect("filter trial").serial;
    s.dispatch(UiAction::Effect { action: EffectAction::DiscardTrial { serial } }).unwrap();
    assert_eq!(s.brush_loading(), Some(BrushLoadingView { label: MessageId::COMMON_LOADING_BRUSH, progress: Some(0.625) }));

    s.renderer_mut().painting_unready = false;
    assert_eq!(s.brush_loading(), None);
}

#[test]
fn corner_settings_bar_reaches_edge_beside_centered_compact_toolbar_without_oscillation() {
    use crate::{DockTarget, Edge, EdgeAlignment, SettingsBarPosition as P};

    let vp = [1440., 900.];
    let make_session = |edge: Option<(Edge, EdgeAlignment)>, status_on: bool| {
        let mut s = sketch_session();
        s.set_viewport(vp, [1440, 900]).unwrap();
        let mut ws = s.state.workspace.clone();
        ws.layout.canvas_info.visible = status_on;
        if let Some((edge, alignment)) = edge {
            let panel = ws.layout.add_toolbar(None, "EdgeBar", &[ToolbarControl::Color; 3]).unwrap();
            ws.layout.move_panel(vp, panel, DockTarget::CompactEdge { edge, alignment }).unwrap();
        }
        s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
        s.mutate_runtime_layout(|rt| rt.header_presentation.height = 56.);
        s
    };

    let bar_measure = |bar: &CanvasBarView, item_w: f32| CanvasBarMeasure {
        context: bar.context,
        label: 0.,
        items: vec![item_w; bar.items.len()],
        completion: vec![36.; bar.completion.len()],
        more: 36.,
        height: 36.,
        gap: 6.,
        padding: 6.,
    };

    let base_s = make_session(None, false);
    let base_resolved = base_s.layout(vp);
    assert_eq!(base_resolved.status.height, 0.);
    let bar = base_s.state.settings_bar.clone().expect("settings bar");
    let narrow = bar_measure(&bar, 80.);
    let wide = bar_measure(&bar, 650.);

    for (edge, corners, center_slot) in [
        (Edge::Bottom, [P::BottomLeft, P::BottomRight], P::BottomCenter),
        (Edge::Top, [P::TopLeft, P::TopRight], P::TopCenter),
    ] {
        let centered_s = make_session(Some((edge, EdgeAlignment::Center)), false);
        let centered = centered_s.layout(vp);
        assert_ne!(centered.work_area, base_resolved.work_area, "{edge:?} compact toolbar shrinks work_area");

        let (center_placed, center_fit) = place_settings_bar_at(&bar, &narrow, &centered, center_slot);
        let center_expected_y = if edge == Edge::Top {
            centered.work_area.y + CANVAS_BAR_MARGIN
        } else {
            centered.work_area.y + centered.work_area.height - CANVAS_BAR_MARGIN - center_fit.size[1]
        };
        assert!((center_placed.bounds.y - center_expected_y).abs() < 0.5, "{center_slot:?} stays lifted");

        for corner in corners {
            let (base_placed, _) = place_settings_bar_at(&bar, &narrow, &base_resolved, corner);
            let (placed, fit) = place_settings_bar_at(&bar, &narrow, &centered, corner);
            let (placed_again, fit_again) = place_settings_bar_at(&bar, &narrow, &centered, corner);
            assert_eq!(placed, placed_again, "idempotent placement for {corner:?}");
            assert_eq!(fit.size, fit_again.size);
            assert_eq!(fit.size, center_fit.size, "fit width does not depend on slot");
            assert_eq!(placed.bounds, base_placed.bounds, "{corner:?} reaches exact no-toolbar edge rect");

            let center_pt = [placed.bounds.x + placed.bounds.width * 0.5, placed.bounds.y + placed.bounds.height * 0.5];
            assert_eq!(nearest_settings_bar_position(&bar, &narrow, &centered, center_pt), (corner, placed.bounds));

            let (too_wide, wide_fit) = place_settings_bar_at(&bar, &wide, &centered, corner);
            assert!((too_wide.bounds.y - center_expected_y).abs() < 0.5,
                "too-wide bar ({}px) stays lifted in {corner:?}: {:?}", wide_fit.size[0], too_wide.bounds);
            let (back_narrow, _) = place_settings_bar_at(&bar, &narrow, &centered, corner);
            assert_eq!(back_narrow.bounds, base_placed.bounds, "width change moves cleanly in one step");

            let same_corner_align = if corner.horizontal() == 0 { EdgeAlignment::Start } else { EdgeAlignment::End };
            let occupied_s = make_session(Some((edge, same_corner_align)), false);
            let occupied = occupied_s.layout(vp);
            let (lifted, _) = place_settings_bar_at(&bar, &narrow, &occupied, corner);
            assert!((lifted.bounds.y - center_expected_y).abs() < 0.5,
                "toolbar in {corner:?} keeps bar lifted: {:?}", lifted.bounds);
        }

        let mut req_center = make_session(Some((edge, EdgeAlignment::Center)), false);
        req_center.dispatch(UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position: center_slot } }).unwrap();
        let mut req_corner = make_session(Some((edge, EdgeAlignment::Center)), false);
        req_corner.dispatch(UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position: corners[0] } }).unwrap();
        assert_eq!(req_center.layout(vp).measurement_requests, req_corner.layout(vp).measurement_requests);
    }

    for (label, native_header) in [("native header", 56.0f32), ("non-native header", 0.0f32)] {
        let mut s = session(Platform::Gtk);
        s.set_viewport(vp, [1440, 900]).unwrap();
        assert!(s.state.workspace.layout.canvas_info.visible, "default desktop layout shows canvas info");
        let mut ws = s.state.workspace.clone();
        let panel = ws.layout.add_toolbar(None, "EdgeBar", &[ToolbarControl::Color; 3]).unwrap();
        ws.layout.move_panel(vp, panel, DockTarget::CompactEdge { edge: Edge::Bottom, alignment: EdgeAlignment::Center }).unwrap();
        s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
        s.mutate_runtime_layout(|rt| rt.header_presentation.height = native_header);
        let res = s.layout(vp);
        assert!(res.status.height > 0., "{label}: status strip visible");
        let expected_y = vp[1] - crate::WORKSPACE_SPACING - CANVAS_BAR_MARGIN - 36.;

        let (left_placed, _) = place_settings_bar_at(&bar, &narrow, &res, P::BottomLeft);
        assert!((left_placed.bounds.y - expected_y).abs() < 0.5,
            "{label} BottomLeft reaches edge beside default-tile toolbar with canvas info visible: bar={:?} status={:?}",
            left_placed.bounds, res.status);

        let (right_placed, _) = place_settings_bar_at(&bar, &narrow, &res, P::BottomRight);
        assert!(right_placed.bounds.y + right_placed.bounds.height <= res.status.y - CANVAS_BAR_MARGIN + 0.5,
            "{label} BottomRight stays lifted above status strip for trailing canvas info pill: bar={:?} status={:?}",
            right_placed.bounds, res.status);

        for corner in [P::BottomLeft, P::BottomRight] {
            let (too_wide, _) = place_settings_bar_at(&bar, &wide, &res, corner);
            assert!(too_wide.bounds.y + too_wide.bounds.height <= res.status.y - CANVAS_BAR_MARGIN + 0.5,
                "{label} {corner:?}: too-wide bar respects status above: bar={:?} status={:?}", too_wide.bounds, res.status);
        }
    }

    let mut filter_s = make_session(Some((Edge::Bottom, EdgeAlignment::Center)), false);
    filter_s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
    let filter_bar = filter_s.state.settings_bar.clone().expect("filter bar");
    let filter_m = bar_measure(&filter_bar, 80.);
    let (filter_base, _) = place_settings_bar_at(&filter_bar, &filter_m, &base_resolved, P::BottomLeft);
    let (filter_edge, _) = place_settings_bar_at(&filter_bar, &filter_m, &filter_s.layout(vp), P::BottomLeft);
    assert_eq!(filter_edge.bounds, filter_base.bounds, "filter bar shares corner edge placement");

    let centered_bottom = make_session(Some((Edge::Bottom, EdgeAlignment::Center)), false).layout(vp);
    assert_eq!(settings_bar_area(&centered_bottom), centered_bottom.work_area, "other canvas bars stay inside work_area");

    let mut phone_s = make_session(Some((Edge::Bottom, EdgeAlignment::Center)), false);
    phone_s.set_viewport([390., 844.], [390, 844]).unwrap();
    let phone_res = phone_s.layout([390., 844.]);
    let (phone_corner, _) = place_settings_bar_at(&bar, &narrow, &phone_res, P::BottomLeft);
    let (phone_center, _) = place_settings_bar_at(&bar, &narrow, &phone_res, P::BottomCenter);
    assert_eq!(phone_corner.bounds, phone_center.bounds, "phone keeps bottom center");
}

fn sketch_with_brush_controls(at: Option<(crate::Edge, crate::EdgeAlignment)>, canvas_info: bool) -> UiSession<Recorder> {
    let vp = [1400., 900.];
    let mut s = sketch_session();
    let mut ws = s.state.workspace.clone();
    ws.layout.canvas_info.visible = canvas_info;
    let brush_controls = ws.layout.panels.iter()
        .find(|p| p.tiles().iter().any(|t| t.control == ToolbarControl::BrushSizeSlider))
        .expect("Sketch brush controls").id;
    match at {
        Some((edge, alignment)) => ws.layout.move_panel(vp, brush_controls, DockTarget::CompactEdge { edge, alignment }).unwrap(),
        None => ws.layout.delete_toolbar(brush_controls).unwrap(),
    }
    s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
    s.mutate_runtime_layout(|rt| rt.header_presentation.height = 56.);
    s
}

#[test]
fn corner_settings_bar_reaches_the_canvas_corner_on_every_edge_unless_something_sits_in_it() {
    use crate::{Edge, EdgeAlignment as A, SettingsBarPosition as P};
    let vp = [1400., 900.];
    let (spacing, margin) = (crate::WORKSPACE_SPACING, CANVAS_BAR_MARGIN);
    let canvas = Bounds { x: spacing, y: 56., width: vp[0] - 2. * spacing, height: vp[1] - 56. - spacing };
    let corners = [P::TopLeft, P::TopRight, P::BottomLeft, P::BottomRight];
    for (label, at, canvas_info, blocked) in [
        ("Sketch brush controls mid left edge", Some((Edge::Left, A::Center)), false, &[][..]),
        ("no toolbars", None, false, &[]),
        ("mid right edge", Some((Edge::Right, A::Center)), false, &[]),
        ("mid top edge", Some((Edge::Top, A::Center)), false, &[]),
        ("mid bottom edge", Some((Edge::Bottom, A::Center)), false, &[]),
        ("top of left edge", Some((Edge::Left, A::Start)), false, &[P::TopLeft]),
        ("bottom of left edge", Some((Edge::Left, A::End)), false, &[P::BottomLeft]),
        ("top of right edge", Some((Edge::Right, A::Start)), false, &[P::TopRight]),
        ("bottom of right edge", Some((Edge::Right, A::End)), false, &[P::BottomRight]),
        ("left of bottom edge", Some((Edge::Bottom, A::Start)), false, &[P::BottomLeft]),
        ("right of top edge", Some((Edge::Top, A::End)), false, &[P::TopRight]),
        ("Sketch with canvas info", Some((Edge::Left, A::Center)), true, &[]),
    ] {
        let s = sketch_with_brush_controls(at, canvas_info);
        let resolved = s.layout(vp);
        assert_eq!(resolved.status.height > 0., canvas_info, "{label}: canvas info strip");
        let bar = s.state.settings_bar.clone().expect("brush settings bar");
        let measure = CanvasBarMeasure {
            context: bar.context, label: 0., items: vec![40.; bar.items.len()], completion: vec![36.; bar.completion.len()],
            more: 36., height: 36., gap: 6., padding: 6.,
        };
        let work = resolved.work_area;
        let bar_floor = settings_bar_area(&resolved);
        let floor = if canvas_info { resolved.status.y } else { canvas.y + canvas.height };
        for position in corners {
            let (placed, fit) = place_settings_bar_at(&bar, &measure, &resolved, position);
            let [width, height] = fit.size;
            let b = placed.bounds;
            let left = position.horizontal() == 0;
            let expected = if blocked.contains(&position) {
                [
                    if left { work.x + margin } else { work.x + work.width - margin - width },
                    if position.is_top() { work.y + margin } else { bar_floor.y + bar_floor.height - margin - height },
                ]
            } else {
                [
                    if left { canvas.x + margin } else { canvas.x + canvas.width - margin - width },
                    if position.is_top() { canvas.y + margin } else { floor - margin - height },
                ]
            };
            assert!((b.x - expected[0]).abs() < 0.01 && (b.y - expected[1]).abs() < 0.01 && b.width == width,
                "{label} {position:?}: bar {b:?}, expected at {expected:?}");
            for o in resolved.groups.iter().map(|g| g.bounds).chain(canvas_info.then_some(resolved.status)) {
                let near = Bounds { x: o.x - margin + 0.01, y: o.y - margin + 0.01, width: o.width + 2. * margin - 0.02, height: o.height + 2. * margin - 0.02 };
                assert!(b.intersection(near).is_none(), "{label} {position:?}: bar {b:?} within the margin of {o:?}");
            }
            assert!(settings_bar_slot_area(&resolved).intersection(b) == Some(b), "{label} {position:?}: slot area holds {b:?}");
            let center = [b.x + b.width * 0.5, b.y + b.height * 0.5];
            assert_eq!(nearest_settings_bar_position(&bar, &measure, &resolved, center), (position, b), "{label}: dropping on the slot");
            assert_eq!(place_settings_bar_at(&bar, &measure, &resolved, position), (placed, fit), "{label} {position:?}: placing again");
        }
        for position in [P::TopCenter, P::BottomCenter] {
            let b = place_settings_bar_at(&bar, &measure, &resolved, position).0.bounds;
            assert!((b.x + b.width * 0.5 - (canvas.x + canvas.width * 0.5)).abs() <= 0.5, "{label} {position:?}: centred on the canvas {b:?}");
        }
    }
}

#[test]
fn centered_settings_bar_in_portrait_moves_aside_only_for_brush_controls_in_its_way() {
    use crate::{Edge, EdgeAlignment as A, SettingsBarPosition as P};
    let vp = [820., 1180.];
    for (edge, alignment, in_the_way) in [
        (Edge::Left, A::Center, false),
        (Edge::Right, A::Center, false),
        (Edge::Left, A::Start, false),
        (Edge::Left, A::End, true),
        (Edge::Right, A::End, true),
    ] {
        let mut s = sketch_with_brush_controls(Some((edge, alignment)), false);
        s.set_viewport(vp, [820, 1180]).unwrap();
        let resolved = s.layout(vp);
        let work = resolved.work_area;
        let size = [work.width - 2. * CANVAS_BAR_MARGIN, 36.];
        assert_eq!(resolved.settings_bar_position, P::BottomCenter);
        let b = place_settings_bar_box(size, &resolved);
        let center = if in_the_way { work.x + work.width * 0.5 } else { vp[0] * 0.5 };
        assert!((b.x + b.width * 0.5 - center).abs() <= 0.5, "{edge:?} {alignment:?}: {b:?}, expected centre {center}");
        assert!(resolved.compact_edges.iter().flat_map(|strip| &strip.toolbars).all(|t| b.intersection(*t).is_none()), "{edge:?} {alignment:?}: {b:?}");
    }
}

#[test]
fn a_painted_selections_bar_is_centered_like_the_settings_bar_below_it() {
    use crate::{Edge, EdgeAlignment as A};
    for vp in [[1400., 900.], [820., 1180.]] {
        for (edge, alignment) in [(Edge::Left, A::Center), (Edge::Right, A::Center), (Edge::Left, A::Start), (Edge::Left, A::End), (Edge::Right, A::End)] {
            let mut s = sketch_with_brush_controls(Some((edge, alignment)), false);
            s.set_viewport(vp, vp.map(|side| side as u32)).unwrap();
            invoke(&mut s, CommandId::SelectionBrush);
            let mut working = s.engine.document().working.clone();
            let corners = [[50., 50.], [250., 50.], [250., 250.], [50., 250.]];
            working.selection = Some(layer_core::Selection::polygon(corners.map(|[x, y]| Point { x, y }).to_vec()).unwrap());
            s.layer_edit(layer_core::Edit::Working(working)).unwrap();
            s.changed(regions::DOCUMENT, false);
            admit_settings_bar(&mut s, 40.);
            let label = format!("{vp:?} {edge:?} {alignment:?}");
            for wide in [false, true] {
                let resolved = s.layout(vp);
                let work = resolved.work_area;
                let bar = s.state.canvas_bar.clone().expect("selection bar");
                assert_eq!((bar.context.kind, bar.placement), (CanvasBarKind::Selection, CanvasBarPlacement::BottomEdge));
                let mut measure = CanvasBarMeasure {
                    context: bar.context, label: 0., items: vec![36.; bar.items.len()], completion: vec![36.; bar.completion.len()],
                    more: 36., height: 36., gap: 2., padding: 0.,
                };
                if wide {
                    let natural = measure.items.iter().chain(&measure.completion).map(|w| w + measure.gap).sum::<f32>() + measure.more;
                    measure.items[0] += work.width - 2. * CANVAS_BAR_MARGIN - natural;
                }
                s.dispatch(UiAction::MeasureCanvasBar { measure }).unwrap();
                let settings = s.settings_bar_presentation().unwrap().layout.unwrap().bounds;
                let layout = s.canvas_bar_presentation().unwrap().layout.unwrap();
                let selection = layout.bounds;
                assert_eq!(layout.items, bar.items.len(), "{label}: every item fits");
                assert!((selection.y + selection.height + CANVAS_BAR_MARGIN - settings.y).abs() <= 0.5, "{label}: {selection:?} sits above {settings:?}");
                let clear_by = |bar: Bounds, gap: f32| resolved.compact_edges.iter().flat_map(|strip| &strip.toolbars).all(|t| {
                    bar.intersection(Bounds { x: t.x - gap, y: t.y - gap, width: t.width + 2. * gap, height: t.height + 2. * gap }).is_none()
                });
                assert!(clear_by(selection, 0.), "{label}: {selection:?}");
                let centered = Bounds { x: (vp[0] - selection.width) * 0.5, ..selection };
                assert!(wide || clear_by(centered, CANVAS_BAR_MARGIN), "{label}: the brush sliders are not in the way");
                if clear_by(centered, CANVAS_BAR_MARGIN) {
                    assert!((selection.x - centered.x).abs() <= 0.5, "{label}, wide {wide}: {selection:?} is not at {centered:?}");
                }
            }
        }
    }
}

#[test]
fn widest_sketch_bar_in_a_narrow_window_stays_off_the_canvas_info_strip_in_bottom_corners() {
    use crate::{Edge, EdgeAlignment as A, SettingsBarPosition as P};
    let vp = [820., 1180.];
    for at in [Some((Edge::Left, A::Center)), Some((Edge::Bottom, A::Center)), Some((Edge::Bottom, A::Start))] {
        let mut s = sketch_with_brush_controls(at, true);
        s.set_viewport(vp, [820, 1180]).unwrap();
        s.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "curves".into() } }).unwrap();
        let bar = s.state.settings_bar.clone().expect("Curves bar");
        assert!(bar.items.iter().any(|i| i.setting.as_ref().is_some_and(|s| s.row == crate::CanvasBarRow::Upper)), "Curves uses the two-row bar");
        let measure = CanvasBarMeasure {
            context: bar.context, label: 0., items: vec![2000.; bar.items.len()], completion: vec![36.; bar.completion.len()],
            more: 36., height: 36., gap: 6., padding: 6.,
        };
        let resolved = s.layout(vp);
        let status = resolved.status;
        assert!(status.height > 0. && status.y + status.height <= resolved.work_area.y + resolved.work_area.height, "{at:?}: header presented, strip inside the canvas");
        for position in [P::BottomLeft, P::BottomRight] {
            let (placed, fit) = place_settings_bar_at(&bar, &measure, &resolved, position);
            let b = placed.bounds;
            assert!(fit.size[0] >= resolved.work_area.width - 2. * CANVAS_BAR_MARGIN - 1., "{at:?} {position:?}: the widest bar {fit:?}");
            assert!(b.intersection(status).is_none() || b.y >= status.y + status.height,
                "{at:?} {position:?}: bar {b:?} overlaps the canvas info strip {status:?}");
            if at == Some((Edge::Left, A::Center)) && position == P::BottomLeft {
                assert_eq!(b.x, crate::WORKSPACE_SPACING + CANVAS_BAR_MARGIN, "{position:?}: past the brush controls to the window edge");
            }
        }
    }
}

#[test]
fn sketch_corner_settings_bar_settles_once_and_survives_refreshes_and_resizes() {
    use crate::SettingsBarPosition as P;
    let vp = [1400., 900.];
    let mut s = sketch_with_brush_controls(Some((crate::Edge::Left, crate::EdgeAlignment::Center)), false);
    for position in P::ALL {
        s.dispatch(UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position } }).unwrap();
        let measure = admit_settings_bar(&mut s, 40.);
        let shown = |s: &UiSession<Recorder>| (s.settings_bar_presentation().and_then(|p| p.layout).expect("placed bar"), s.settings_bar_fit().cloned());
        let first = shown(&s);
        let bar = s.state.settings_bar.clone().unwrap();
        let (placed, fit) = place_settings_bar_at(&bar, &measure, &s.layout(vp), position);
        assert_eq!(first, (placed, Some(fit)), "{position:?}: the session shows the shared placement");
        if position.horizontal() == 0 {
            assert_eq!(first.0.bounds.x, crate::WORKSPACE_SPACING + CANVAS_BAR_MARGIN, "{position:?}: past the brush controls to the window edge");
        }
        for round in 0..3 {
            s.refresh_canvas_bar_presentation(None, true);
            assert_eq!(s.dispatch(UiAction::MeasureCanvasBar { measure: measure.clone() }).unwrap().regions, 0, "{position:?} round {round}: re-measuring is a no-op");
            s.frame(round + 2, round + 2).unwrap();
            assert_eq!(shown(&s), first, "{position:?} round {round}: refresh keeps the bar still");
        }
        s.set_viewport([1000., 700.], [1000, 700]).unwrap();
        s.frame(9, 9).unwrap();
        s.set_viewport(vp, [1400, 900]).unwrap();
        s.frame(10, 10).unwrap();
        admit_settings_bar(&mut s, 40.);
        assert_eq!(shown(&s), first, "{position:?}: a resize round trip returns to the same place");
    }
}


#[test]
fn every_stock_brush_shows_items_in_settings_bar_on_phone_and_desktop() {
    use layer_core::DefaultBrushPreset;
    use std::collections::BTreeSet;

    let catalog: Vec<_> = crate::tools::brush_catalog().map(|b| (b.id, b.label)).collect();

    let dock: &[&str] = &["size", "flow", "strength", "watercolor_strength", "taper"];
    for (host, vp) in [("desktop", [1400.0, 900.0]), ("phone", [390.0, 844.0])] {
        let mut s = sketch_session();
        s.set_viewport(vp, [vp[0] as u32, vp[1] as u32]).unwrap();
        if host == "phone" && s.state.settings_bar.is_none() {
            s.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
        }
        for &(id, ref label) in &catalog {
            let preset = crate::tools::preset(id).unwrap();
            let profile = tool_settings::profiles::control_profile(id, &crate::tools::defaults(preset));
            let (expected_primary, expected_extra) = (profile.primary, profile.panel);
            let bare = expected_primary.is_empty();
            s.dispatch(UiAction::SelectBrush { id }).unwrap();
            let bar = s.state.settings_bar.clone().unwrap_or_else(|| panic!("{host} id={id} {preset:?} ({label}) hid the bar"));
            let ring_ids: Vec<&str> = s.brush_ring_settings().into_iter().map(|f| f.id).collect();
            let bar_ids: Vec<&str> = bar.items.iter().filter_map(|i| i.setting_id()).collect();

            assert!(ring_ids.is_empty() == bare && ring_ids.len() <= 2, "{host} id={id} {preset:?} ring={ring_ids:?} expected={expected_primary:?}");
            assert!(bar_ids.is_empty() == bare && bar_ids.len() <= 2, "{host} id={id} {preset:?} bar={bar_ids:?} expected={expected_primary:?}");
            assert_eq!(ring_ids.iter().collect::<BTreeSet<_>>().len(), ring_ids.len(), "{host} id={id} {preset:?} duplicate ring={ring_ids:?}");
            assert_eq!(bar_ids.iter().collect::<BTreeSet<_>>().len(), bar_ids.len(), "{host} id={id} {preset:?} duplicate bar={bar_ids:?}");
            assert!(!ring_ids.iter().any(|x| dock.contains(x)), "{host} id={id} {preset:?} dock/taper in ring={ring_ids:?}");
            assert!(!bar_ids.iter().any(|x| dock.contains(x)), "{host} id={id} {preset:?} dock/taper in bar={bar_ids:?}");
            assert_eq!(ring_ids, expected_primary, "{host} id={id} {preset:?} ring actual={ring_ids:?} expected={expected_primary:?}");
            assert_eq!(bar_ids, expected_primary, "{host} id={id} {preset:?} bar actual={bar_ids:?} expected={expected_primary:?}");

            let visible_entries: Vec<_> = bar.entries.iter().filter(|e| e.visible).collect();
            assert_eq!(visible_entries.len(), expected_primary.len(), "{host} id={id} {preset:?} visible entries={visible_entries:?}");
            let mut seen_entry = BTreeSet::new();
            for entry in &visible_entries {
                assert!(seen_entry.insert(entry.id.as_str()), "{host} id={id} {preset:?} duplicate visible entry {}", entry.id);
                assert_eq!(entry.item.as_ref().and_then(|i| i.setting_id()), Some(entry.id.as_str()), "{host} id={id} {preset:?} entry {} binding", entry.id);
            }
            assert_eq!(seen_entry, expected_primary.iter().copied().collect::<BTreeSet<_>>(), "{host} id={id} {preset:?}");

            admit_settings_bar(&mut s, 96.0);
            let fit = s.settings_bar_fit().unwrap_or_else(|| panic!("{host} id={id} {preset:?} missing fit"));
            assert_eq!(fit.items.is_empty(), bare, "{host} id={id} {preset:?} fitted items");
            assert!(fit.size[0] <= vp[0], "{host} id={id} {preset:?} overflows width: {:?}", fit.size);

            let fixed: &[&str] = match preset {
                DefaultBrushPreset::ClearWater | DefaultBrushPreset::LiftingBrush => &["size", "drying_time", "smoothing_strength"],
                DefaultBrushPreset::WatercolorWash | DefaultBrushPreset::FlatWash | DefaultBrushPreset::WetWatercolor
                | DefaultBrushPreset::Mop | DefaultBrushPreset::WatercolorDetail | DefaultBrushPreset::WatercolorGlaze
                | DefaultBrushPreset::DryBrush | DefaultBrushPreset::Rigger | DefaultBrushPreset::Filbert
                | DefaultBrushPreset::Charger | DefaultBrushPreset::InkWash => &["size", "watercolor_strength", "drying_time", "smoothing_strength"],
                DefaultBrushPreset::LiquifyPush | DefaultBrushPreset::LiquifyTwirl | DefaultBrushPreset::LiquifyTwirlClockwise
                | DefaultBrushPreset::LiquifyPinch | DefaultBrushPreset::LiquifyExpand | DefaultBrushPreset::LiquifyCrystals
                | DefaultBrushPreset::LiquifyEdge | DefaultBrushPreset::LiquifyReconstruct => &["size", "strength", "smoothing_strength"],
                _ => &["size", "flow", "smoothing_strength"],
            };
            let offered: BTreeSet<&str> = s.state.tool_settings.iter().map(|c| c.id).collect();
            for &need in fixed.iter().chain(expected_primary).chain(expected_extra) {
                if tool_settings::panel_choice(need, s.engine.configured_brush()).is_none() {
                    assert!(offered.contains(need), "{host} id={id} {preset:?} missing offered {need}: offered={offered:?}");
                }
            }
            let expected_panel: BTreeSet<&str> = fixed.iter().chain(expected_primary).chain(expected_extra).copied().collect();
            let actual_keys = s.state.key_settings.as_ref().unwrap();
            let actual_key_set: BTreeSet<&str> = actual_keys.iter().copied().collect();
            assert_eq!(actual_keys.len(), actual_key_set.len(), "{host} id={id} {preset:?} duplicate key_settings={actual_keys:?}");
            assert_eq!(actual_key_set, expected_panel, "{host} id={id} {preset:?} key_settings actual={actual_key_set:?} expected={expected_panel:?}");

            let panel = s.state.tool_settings_panel();
            let panel_nums: Vec<&str> = panel.numbers().map(|n| n.setting.id).collect();
            let panel_num_set: BTreeSet<&str> = panel_nums.iter().copied().collect();
            let expected_nums: BTreeSet<&str> = expected_panel.iter().copied().filter(|&x| tool_settings::panel_choice(x, s.engine.configured_brush()).is_none()).collect();
            assert_eq!(panel_nums.len(), panel_num_set.len(), "{host} id={id} {preset:?} duplicate panel numbers={panel_nums:?}");
            assert_eq!(panel_num_set, expected_nums, "{host} id={id} {preset:?} panel numbers actual={panel_num_set:?} expected={expected_nums:?}");
            for choice in ["taper", "anti_aliasing", "angle_follow", "grain_placement"] {
                let shown = panel.rows.iter().filter(|row| matches!(row, crate::ToolPanelRow::Option(crate::ToolOption::Choice { id, .. }, _) if *id == choice)).count();
                assert_eq!(shown, usize::from(expected_extra.contains(&choice)), "{host} id={id} {preset:?} panel {choice} row");
            }
        }

        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::HogFlat as u32 }).unwrap();
        let key = s.state.settings_bar.as_ref().unwrap().key.as_deref().unwrap().to_owned();
        let all_off: Vec<_> = s.state.settings_bar.as_ref().unwrap().entries.iter()
            .map(|e| BarEntry { id: e.id.clone(), visible: false }).collect();
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetBarSettings { key, entries: all_off },
        }).unwrap();
        let bar = s.state.settings_bar.as_ref().expect("explicitly cleared bar keeps the overflow pill");
        assert!(bar.items.is_empty(), "{host} user-cleared bar stays dots-only");
        assert!(!bar.entries.is_empty(), "{host} overflow popover keeps brush controls");
    }
}

#[test]
fn stale_brush_size_move_with_other_gesture_id_preserves_vector_width_scrub() {
    use layer_core::authored::vector::{
        Anchor, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath,
        VectorObject,
    };

    let mut s = sketch_session();
    admit_settings_bar(&mut s, 96.);
    let _brush_size_ref = s.test_controls().find_action(ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: "size".into(), value: 0.0 }).expect("brush settings bar size");
    let cid_a = UiSession::<Recorder>::test_contact_id(901);

    layer(&mut s, LayerAction::NewVector);
    let handle = s.engine.document().working.occurrence.expect("vector layer");
    let geom = PathGeometry::new(vec![Subpath::new(
        &[Anchor::corner([150., 220.]), Anchor::corner([450., 220.])],
        false,
    )])
    .unwrap();
    let style = Style::new(vec![PaintEntry::Stroke(Stroke::new(
        Paint::color(layer_core::color::RgbColor::BLACK),
        24.,
    ))]);
    let path = PathItem::new(ItemId(1), Arc::new(geom), Arc::new(style));
    let edit = s
        .engine
        .document()
        .vector_object_edit(handle, VectorObject::from_records(vec![Record::Path(path)]))
        .unwrap();
    s.engine.apply_edit(edit).unwrap();
    s.refresh_document();

    invoke(&mut s, CommandId::Move);
    let on_path = surface_at(&s, [300., 220.]);
    press(&mut s, 10, &[on_path, on_path]);
    assert_eq!(s.selected_vector_outline_width(), Some(24.));
    let doc_rev_before = s.engine.document().revision;

    let gid_b = 902_u64;
    s.dispatch(UiAction::ToolSettingContact {
        id: "size".into(),
        value: Some(40.),
        phase: ContactPhase::Down,
        gesture_id: gid_b,
    })
    .unwrap();
    assert!(s.vector_moves.width_scrub.is_some());
    assert_eq!(s.engine.document().revision, doc_rev_before);
    assert_eq!(s.selected_vector_outline_width(), Some(40.));

    assert!(s
        .dispatch(ControlInput::moved(cid_a, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(80.), gesture_id: 0 }))
        .is_ok());
    assert!(s.state.notice.is_none());
    assert!(s.vector_moves.width_scrub.is_some());
    assert_eq!(s.engine.document().revision, doc_rev_before);
    assert_eq!(s.selected_vector_outline_width(), Some(40.));

    s.dispatch(UiAction::ToolSettingContact {
        id: "size".into(),
        value: Some(55.),
        phase: ContactPhase::Move,
        gesture_id: gid_b,
    })
    .unwrap();
    assert!(s.vector_moves.width_scrub.is_some());
    assert_eq!(s.engine.document().revision, doc_rev_before);
    assert_eq!(s.selected_vector_outline_width(), Some(55.));

    s.dispatch(UiAction::ToolSettingContact {
        id: "size".into(),
        value: Some(55.),
        phase: ContactPhase::Up,
        gesture_id: gid_b,
    })
    .unwrap();
    assert!(s.vector_moves.width_scrub.is_none());
    assert!(s.engine.document().revision > doc_rev_before);
    assert_eq!(s.selected_vector_outline_width(), Some(55.));
}

#[test]
fn settings_bar_shrink_sheds_idle_readout_padding_before_shrinking_below_tight_floor() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::HogFlat as u32 }).unwrap();
    let bar = s.state.settings_bar.as_ref().expect("oil paint settings bar").clone();
    assert_eq!(
        bar.items.iter().filter_map(|i| i.setting_id()).collect::<Vec<_>>(),
        vec!["pull", "charge"]
    );
    let slack = PANEL_CONTROL_METRICS.field_padding;

    let oil_measure = CanvasBarMeasure {
        context: bar.context,
        label: 0.,
        items: vec![177., 139.],
        completion: Vec::new(),
        more: 36.,
        height: 36.,
        gap: TILE_GAP,
        padding: 0.,
    };
    let wide = fit_settings_bar_in(&bar, &oil_measure, 626., false);
    assert_eq!(
        wide.items.iter().map(|i| (i.id.as_str(), i.bounds.width)).collect::<Vec<_>>(),
        vec![("pull", 177.), ("charge", 139.)],
    );
    assert_eq!(wide.size[0], 356.);

    let asymmetric = CanvasBarMeasure {
        items: vec![260., 139.],
        ..oil_measure.clone()
    };
    let stage1 = fit_settings_bar_in(&bar, &asymmetric, 429., false);
    let stage1_widths: Vec<_> = stage1.items.iter().map(|i| (i.id.as_str(), i.bounds.width)).collect();
    assert!(
        stage1_widths[0].1 >= 260. - slack && stage1_widths[1].1 >= 139. - slack,
        "stage-1 shrink must shed idle readout padding before any pill crosses its tight floor: {stage1_widths:?}"
    );
    assert!(stage1.size[0] <= 429.5, "stage-1 fit stays within max_width: {}", stage1.size[0]);

    let stage2 = fit_settings_bar_in(&bar, &asymmetric, 419., false);
    let stage2_widths: Vec<_> = stage2.items.iter().map(|i| (i.id.as_str(), i.bounds.width)).collect();
    assert!(
        stage2_widths[0].1 < 260. - slack && stage2_widths[1].1 < 139. - slack,
        "stage-2 shrink resumes proportionally once idle readout padding is exhausted: {stage2_widths:?}"
    );
    assert!(stage2.size[0] <= 419.5, "stage-2 fit stays within max_width: {}", stage2.size[0]);

    let mut mixed_bar = bar.clone();
    mixed_bar.items[1].setting.as_mut().unwrap().face = CanvasBarFace::ChoiceWord;
    let mixed_measure = CanvasBarMeasure {
        items: vec![177., 120.],
        ..oil_measure
    };
    let mixed = fit_settings_bar_in(&mixed_bar, &mixed_measure, 333., false);
    let mixed_widths: Vec<_> = mixed.items.iter().map(|i| (i.id.as_str(), i.bounds.width)).collect();
    assert_eq!(
        mixed_widths,
        vec![("pull", 173.), ("charge", 120.)],
        "slider idle readout padding sheds before a sibling non-slider choice pill shrinks"
    );
}

#[test]
fn settings_bar_reset_engine_sync_for_rulers_clone_and_enclose_fill() {
    let mut s = sketch_session();
    let mut seq = 1u64;
    let mut pen_at = |s: &mut UiSession<Recorder>, phase: PenPhase, [x, y]: [f32; 2]| {
        let m = s.state.camera.document_to_surface();
        let mut e = event(s, seq, phase, if matches!(phase, PenPhase::Up | PenPhase::Cancel) { 0. } else { 0.8 });
        e.surface_position = layer_core::Point { x: m[0] * x + m[2] * y + m[4], y: m[1] * x + m[3] * y + m[5] };
        let ts = e.timestamp_ns;
        s.pen(e);
        s.frame(ts, ts).unwrap();
        if matches!(phase, PenPhase::Up | PenPhase::Cancel) {
            s.frame(ts + 100_000_000, ts + 100_000_000).unwrap();
        }
        seq += 1;
    };
    let double_tap_reset = |s: &mut UiSession<Recorder>, id: &str| {
        let binding = s.test_controls().resolve_bar_reset(CanvasBarSlot::Settings, id)
            .unwrap_or_else(|| panic!("expected reset binding for {id}"));
        s.dispatch(ControlInput::tap(binding.control)).unwrap();
        s.dispatch(ControlInput::double_tap_reset(binding.control, None)).unwrap();
    };

    invoke(&mut s, CommandId::Ruler);
    pen_at(&mut s, PenPhase::Down, [400., 450.]);
    pen_at(&mut s, PenPhase::Move, [800., 450.]);
    pen_at(&mut s, PenPhase::Up, [800., 450.]);
    assert_eq!(s.engine.document().rulers().count(), 1);
    s.rulers.selected = None;
    s.refresh_tools();
    s.changed(regions::DOCUMENT | regions::COMMANDS, false);
    invoke(&mut s, CommandId::SnapRulers);
    assert!(!s.command(CommandId::SnapRulers).selected);
    double_tap_reset(&mut s, "snap_rulers");
    assert!(s.command(CommandId::SnapRulers).selected);
    invoke(&mut s, CommandId::DrawingBrush);
    pen_at(&mut s, PenPhase::Down, [600., 452.]);
    assert!(s.engine.active_ruler_constraint().is_some(), "Finding 3: engine snaps to ruler 2px off guide");
    pen_at(&mut s, PenPhase::Cancel, [600., 452.]);

    invoke(&mut s, CommandId::SelectAll);
    invoke(&mut s, CommandId::FillSelection);
    invoke(&mut s, CommandId::Deselect);
    invoke(&mut s, CommandId::Clone);
    invoke(&mut s, CommandId::SelectionEditing);
    pen_at(&mut s, PenPhase::Down, [520., 460.]);
    pen_at(&mut s, PenPhase::Move, [540., 460.]);
    pen_at(&mut s, PenPhase::Up, [540., 460.]);
    let orig_offset = s.engine.clone_source().offset.expect("Finding 4: aligned stroke establishes offset");
    invoke(&mut s, CommandId::CloneFlipHorizontal);
    assert!(s.command(CommandId::CloneFlipHorizontal).selected);
    double_tap_reset(&mut s, "clone_flip_horizontal");
    let after_flip = s.engine.clone_source();
    assert!(!after_flip.flip[0], "Finding 4: horizontal flip returns to false");
    let restored = after_flip.offset.expect("Finding 4: aligned offset preserved");
    assert!((restored[0] - orig_offset[0]).abs() < 1e-2 && (restored[1] - orig_offset[1]).abs() < 1e-2,
        "Finding 4: offset restored from {:?} to {:?}", orig_offset, restored);
    double_tap_reset(&mut s, "clone_aligned");
    assert!(s.engine.clone_source().aligned && s.engine.clone_source().offset == Some(restored),
        "Finding 4: resetting already-aligned Clone preserves offset");

    invoke(&mut s, CommandId::EncloseFill);
    invoke(&mut s, CommandId::FillAreasAnyColour);
    pen_at(&mut s, PenPhase::Down, [400., 400.]);
    pen_at(&mut s, PenPhase::Move, [460., 420.]);
    assert!(s.test_controls().resolve_bar_reset(CanvasBarSlot::Settings, "fill-areas").is_none(),
        "Finding 8: fill-areas offers no reset during active enclosure");
    assert!(s.dispatch(UiAction::ResetToolSetting { id: "fill-areas".into() }).is_err(),
        "Finding 8: direct ResetToolSetting rejects fill-areas during active enclosure");
    assert!(s.command(CommandId::FillAreasAnyColour).selected, "Finding 8: fill-areas stays AnyColour during enclosure");
    pen_at(&mut s, PenPhase::Cancel, [460., 420.]);
}

#[test]
fn settings_bar_restarts_from_natural_widths_after_dropping_a_slot() {
    let slider = |id: &'static str| {
        CanvasBarItem::plain(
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
        )
        .with_setting(id, CanvasBarFace::ScalarName, CanvasBarRow::Bottom)
    };
    let mode = CanvasBarItem::plain(
        ToolOption::Choice {
            id: "mode",
            label: "Mode".into(),
            segmented: true,
            labeled: false,
            columns: None,
            beside: None,
            before: None,
            heading: None,
            reset: None,
            items: Vec::new(),
        },
        "Mode".into(),
    )
    .with_setting("mode", CanvasBarFace::ChoiceMode, CanvasBarRow::Bottom);
    let scope = CanvasBarItem::plain(
        ToolOption::Choice {
            id: "filter-scope",
            label: "Scope".into(),
            segmented: false,
            labeled: false,
            columns: None,
            beside: None,
            before: None,
            heading: None,
            reset: None,
            items: Vec::new(),
        },
        "Scope".into(),
    )
    .with_setting("filter-scope", CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom);
    let toggle = CanvasBarItem::plain(
        ToolOption::Checklist {
            id: "wide-toggle",
            label: "Wide".into(),
            before: None,
            items: Vec::new(),
        },
        "Wide".into(),
    )
    .with_setting("wide-toggle", CanvasBarFace::Toggle, CanvasBarRow::Bottom);
    let bar = CanvasBarView {
        context: CanvasBarContext { kind: CanvasBarKind::Settings, generation: 1 },
        key: Some("test".into()),
        mode: BarMode::Standard,
        label: None,
        items: vec![mode, slider("first"), toggle, scope],
        entries: Vec::new(),
        completion: Vec::new(),
        resettable: false,
        placement: CanvasBarPlacement::BottomEdge,
        anchor: None,
    };
    let measure = CanvasBarMeasure {
        context: bar.context,
        label: 0.,
        items: vec![108., 150., 200., 96.],
        completion: Vec::new(),
        more: 36.,
        height: 36.,
        gap: 4.,
        padding: 0.,
    };
    let fit = fit_settings_bar_in(&bar, &measure, 404., false);
    let widths: Vec<(&str, f32, bool)> = fit.items.iter().map(|r| (r.id.as_str(), r.bounds.width, r.compact)).collect();
    assert_eq!(widths, vec![("mode", 108., false), ("first", 150., false), ("filter-scope", 96., false)]);
}

#[test]
fn command_bar_with_registered_key_and_rows_shares_offers_menus_resets_and_phone_sheet() {
    let mut s = sketch_session();
    s.dispatch(UiAction::Invoke { command: CommandId::RectangleSelect }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
    let settings_bar = s.state.settings_bar.clone().expect("settings bar active alongside selection");
    let mut sel = s.state.canvas_bar.clone().expect("selection command bar");
    assert!(sel.has_drawer() && sel.key.as_deref() == Some(SELECTION_BAR_KEY) && sel.mode == BarMode::Standard);
    sel.entries[0].item.as_mut().unwrap().reset_plan = Some(crate::control_offers::ResetPlan::Action(UiAction::Invoke { command: CommandId::InvertSelection }));
    if let Some(refine) = sel.entries.iter_mut().find(|e| e.id == "refine") { refine.visible = false; }
    sel.mode = BarMode::KeepClear;
    sel.items = sel.entries.iter().filter(|e| e.visible).filter_map(|e| e.item.clone()).collect();
    sel.anchor = Some([100.0, 100.0, 400.0, 300.0]);
    assert!(sel.has_drawer() && sel.stays_in_zen() && !sel.is_trial() && !sel.mode.blocks_canvas() && !sel.mode.fits_phone_sheet());
    let sel_ctx = sel.context;
    let item_count = sel.items.len();
    let comp_count = sel.completion.len();
    s.state.canvas_bar = Some(sel);
    let measured = s.dispatch(UiAction::MeasureCanvasBar {
        measure: CanvasBarMeasure { context: sel_ctx, label: 0.0, items: vec![44.0; item_count], completion: vec![44.0; comp_count], more: 36.0, height: 36.0, gap: 4.0, padding: 6.0 },
    }).unwrap();
    let all = UiChange { revision: s.state.revision + 1, regions: regions::ALL, ..measured };
    let snap = UiSnapshot::from_state(&s.state, all, 0).publish_session(&mut s, all, 1);

    assert!(snap.canvas_bar_menu(sel_ctx, CanvasBarMenuId::More).is_none(), "opted-in bar drops popup More menu");
    assert!(snap.canvas_bar_menu(sel_ctx, CanvasBarMenuId::Named(CanvasBarMenu::Copy)).is_some());
    assert!(snap.canvas_bar_menu(sel_ctx, CanvasBarMenuId::Named(CanvasBarMenu::Refine)).is_some(), "hidden row submenu published");
    assert!(snap.controls.resolve_bar_reset(CanvasBarSlot::Command, "transform").is_some(), "command slot reset bound");
    assert!(snap.controls.resolve_bar_reset(CanvasBarSlot::Settings, "transform").is_none(), "resets stay slot-scoped");
    assert_ne!(settings_bar.context, sel_ctx);

    s.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: Some(settings_bar.context), sheet: None } }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), Some(PhoneSheetKind::Bar { slot: CanvasBarSlot::Settings }));
    let serial_settings = s.state.phone.sheet_serial;

    s.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: Some(sel_ctx), sheet: Some(serial_settings) } }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), Some(PhoneSheetKind::Bar { slot: CanvasBarSlot::Command }));
    let serial_command = s.state.phone.sheet_serial;
    assert_ne!(serial_command, serial_settings, "switching phone bar sheet owner advances serial");

    s.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: Some(serial_settings) } }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), Some(PhoneSheetKind::Bar { slot: CanvasBarSlot::Command }), "stale DismissSheet leaves new owner open");

    let _ = s.retire_settings_bar();
    assert_eq!(s.state.active_phone_sheet(), Some(PhoneSheetKind::Bar { slot: CanvasBarSlot::Command }), "retiring settings bar keeps command sheet");
    s.dispatch(UiAction::Invoke { command: CommandId::QuickMask }).unwrap();
    assert!(!s.state.canvas_bar.as_ref().unwrap().has_drawer(), "Quick Mask keeps its popup More menu");
    assert_eq!(s.state.active_phone_sheet(), None, "entering Quick Mask closes command bar phone sheet");
    s.dispatch(UiAction::Invoke { command: CommandId::QuickMask }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::Deselect }).unwrap();
    assert_eq!(s.state.active_phone_sheet(), None);

    let mut phone = UiSession::blank_on_screen(
        Recorder::default(), [360, 740], Platform::Android, Localizer::shared(UiLanguage::English),
        Some(crate::ScreenInfo { extent: [360, 740], ppi: Some(160) }), layer_core::MemoryBudget::process(),
    ).unwrap();
    let _ = phone.finish_workspace_startup();
    phone.set_viewport([360., 740.], [360, 740]).unwrap();
    phone.dispatch(UiAction::Invoke { command: CommandId::RectangleSelect }).unwrap();
    phone.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
    phone.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
    let psel_ctx = phone.state.canvas_bar.as_ref().expect("phone selection bar").context;
    phone.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: Some(psel_ctx), sheet: None } }).unwrap();
    assert_eq!(phone.state.active_phone_sheet(), Some(PhoneSheetKind::Bar { slot: CanvasBarSlot::Command }));
    phone.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
    assert_eq!(phone.state.active_phone_sheet(), Some(PhoneSheetKind::Bar { slot: CanvasBarSlot::Command }), "hiding tool settings bar keeps command bar sheet open");
    phone.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
    let pset_ctx = phone.state.settings_bar.as_ref().expect("phone settings bar").context;
    phone.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: Some(pset_ctx), sheet: None } }).unwrap();
    assert_eq!(phone.state.active_phone_sheet(), Some(PhoneSheetKind::Bar { slot: CanvasBarSlot::Settings }));
    phone.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
    assert_eq!(phone.state.active_phone_sheet(), None, "hiding tool settings bar closes settings owner sheet");
}

#[test]
fn five_sliders_fit_on_wide_bar_and_overflow_line_marks_exact_prefix() {
    let mut s = sketch_session();
    s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 }).unwrap();
    let default_bar = s.state.settings_bar.as_ref().expect("pencil settings bar").clone();
    let key = default_bar.key.as_deref().unwrap().to_owned();
    let bar_ids: Vec<&str> = default_bar.items.iter().filter_map(|i| i.setting_id()).collect();
    let entry_vis: Vec<&str> = default_bar.entries.iter().filter(|e| e.visible && e.item.is_some()).map(|e| e.id.as_str()).collect();
    assert_eq!(bar_ids, entry_vis, "unsaved brush bar and list share one order");

    let slider_ids: Vec<String> = default_bar.entries.iter()
        .filter(|e| e.item.as_ref().and_then(|i| i.setting.as_ref()).is_some_and(|st| matches!(st.face, CanvasBarFace::ScalarGlyph | CanvasBarFace::ScalarName)))
        .map(|e| e.id.clone())
        .take(5)
        .collect();
    assert_eq!(slider_ids.len(), 5, "pencil exposes at least five sliders: {slider_ids:?}");
    let entries: Vec<BarEntry> = slider_ids.iter().map(|id| BarEntry { id: id.clone(), visible: true }).collect();
    customize(&mut s, CustomizationAction::SetBarSettings { key: key.clone(), entries });
    let bar = s.state.settings_bar.as_ref().unwrap().clone();
    let measure = CanvasBarMeasure {
        context: bar.context,
        label: 0.,
        items: vec![140.; bar.items.len()],
        completion: Vec::new(),
        more: 36.,
        height: 36.,
        gap: TILE_GAP,
        padding: 0.,
    };
    let wide = fit_settings_bar_in(&bar, &measure, 1000., false);
    assert_eq!(wide.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), slider_ids.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(bar.overflow_line_index(|id| wide.items.iter().any(|r| r.id == id)), None);

    let narrow = fit_settings_bar_in(&bar, &measure, 360., false);
    assert_eq!(narrow.items.len(), 3);
    assert_eq!(bar.overflow_line_index(|id| narrow.items.iter().any(|r| r.id == id)), Some(3));

    let gapped = vec![
        BarEntry { id: slider_ids[0].clone(), visible: true },
        BarEntry { id: slider_ids[1].clone(), visible: false },
        BarEntry { id: slider_ids[2].clone(), visible: false },
        BarEntry { id: slider_ids[3].clone(), visible: true },
        BarEntry { id: slider_ids[4].clone(), visible: true },
    ];
    customize(&mut s, CustomizationAction::SetBarSettings { key, entries: gapped });
    let gbar = s.state.settings_bar.as_ref().unwrap().clone();
    let gmeasure = CanvasBarMeasure { items: vec![140.; gbar.items.len()], context: gbar.context, ..measure };
    let one_fit = fit_settings_bar_in(&gbar, &gmeasure, 180., false);
    assert_eq!(one_fit.items.len(), 1);
    assert_eq!(gbar.overflow_line_index(|id| one_fit.items.iter().any(|r| r.id == id)), Some(1));

    let mut f = sketch_session();
    f.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "selective_color".into() } }).unwrap();
    let sc = f.state.settings_bar.as_ref().expect("selective color bar").clone();
    let sc_measure = CanvasBarMeasure {
        context: sc.context,
        label: 0.,
        items: vec![120.; sc.items.len()],
        completion: vec![36.; sc.completion.len()],
        more: 36.,
        height: 36.,
        gap: TILE_GAP,
        padding: 0.,
    };
    let phone_sc = fit_settings_bar_in(&sc, &sc_measure, 360., true);
    assert!(!phone_sc.items.iter().any(|r| r.id == "black"));
    assert_eq!(sc.overflow_line_index(|id| phone_sc.items.iter().any(|r| r.id == id)), Some(4));

    let mut sc_with_bottom: Vec<BarEntry> = sc.entries.iter().map(|e| BarEntry { id: e.id.clone(), visible: e.visible }).collect();
    let extra_idx = sc_with_bottom.iter().position(|e| !e.visible).expect("a hidden bottom control");
    sc_with_bottom[extra_idx].visible = true;
    customize(&mut f, CustomizationAction::SetBarSettings { key: "filter/selective_color".into(), entries: sc_with_bottom });
    let sc2 = f.state.settings_bar.as_ref().unwrap().clone();
    let sc2_measure = CanvasBarMeasure {
        context: sc2.context,
        items: sc2.items.iter().map(|i| if i.setting_id() == Some("filter-scope") { 72. } else if i.setting.as_ref().is_some_and(|st| st.row == CanvasBarRow::Bottom) { 36. } else { 120. }).collect(),
        completion: vec![36.; sc2.completion.len()],
        ..sc_measure
    };
    let phone_sc2 = fit_settings_bar_in(&sc2, &sc2_measure, 360., true);
    assert!(!phone_sc2.items.iter().any(|r| r.id == "black"));
    assert!(phone_sc2.items.iter().any(|r| r.id == sc2.entries[extra_idx].id));
    assert_eq!(sc2.overflow_line_index(|id| phone_sc2.items.iter().any(|r| r.id == id)), None);
}

#[test]
fn setting_route_places_and_edit_kind_cover_every_variant() {
    use crate::control_offers::{BarTap, ContactId, EditPlaces, SettingEditKind};
    use crate::session::SettingRoute;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Kind { VectorWidth, Liquify, Brush { figure_outline: bool }, Setting }

    let route_index = |r: SettingRoute| -> usize {
        use SettingRoute::*;
        match r {
            Simplify => 0, TextBend => 1, OutlineWidth => 2, TextSize => 3, BalloonMargin => 4,
            FigurePen(_) => 5, CorrectLine => 6, Liquify => 7, DryingTime => 8, Tonal => 9,
            Region => 10, SelectionBrush => 11, Selection => 12, Transform => 13, Figure => 14,
            Crop => 15, RefineEdge => 16, GuideLook => 17, Ruler => 18, Brush => 19,
        }
    };
    fn vector_session() -> UiSession<Recorder> {
        use layer_core::authored::vector::{
            Anchor, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject,
        };
        let mut s = session(Platform::Gtk);
        layer(&mut s, LayerAction::NewVector);
        let handle = s.engine.document().working.occurrence.unwrap();
        let geom = PathGeometry::new(vec![Subpath::new(&[Anchor::corner([150., 220.]), Anchor::corner([450., 220.])], false)]).unwrap();
        let style = Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 24.))]);
        let edit = s.engine.document()
            .vector_object_edit(handle, VectorObject::from_records(vec![Record::Path(PathItem::new(ItemId(1), Arc::new(geom), Arc::new(style)))]))
            .unwrap();
        s.engine.apply_edit(edit).unwrap();
        s.refresh_document();
        s
    }
    fn selected_outline_session() -> UiSession<Recorder> {
        let mut s = vector_session();
        invoke(&mut s, CommandId::Move);
        let pt = surface_at(&s, [300., 220.]);
        press(&mut s, 10, &[pt, pt]);
        assert!(s.selected_vector_outline_width().is_some());
        s
    }
    fn figure_pen_session() -> UiSession<Recorder> {
        let mut s = vector_session();
        invoke(&mut s, CommandId::Figure);
        s
    }
    fn refine_edge_session() -> UiSession<Recorder> {
        let mut s = filled_selection_session();
        invoke(&mut s, CommandId::RefineEdge);
        assert!(s.refining_edge());
        s
    }
    let tool_session = |cmd: CommandId| move || {
        let mut s = session(Platform::Gtk);
        invoke(&mut s, cmd);
        s
    };
    let vector_tool_session = |cmd: CommandId| move || {
        let mut s = vector_session();
        invoke(&mut s, cmd);
        s
    };
    let expected_pen = figure_pen_session().vector_figure_pen().expect("vector figure pen");

    type MakeSession = Box<dyn Fn() -> UiSession<Recorder>>;
    let cases: Vec<(&str, &str, MakeSession, SettingRoute, EditPlaces, Kind)> = vec![
        ("simplify", SIMPLIFY_AMOUNT, Box::new(|| session(Platform::Gtk)), SettingRoute::Simplify, EditPlaces::DRAWING, Kind::Setting),
        ("text_bend", TEXT_BEND, Box::new(|| session(Platform::Gtk)), SettingRoute::TextBend, EditPlaces::DRAWING, Kind::Setting),
        ("outline_width", "size", Box::new(selected_outline_session), SettingRoute::OutlineWidth, EditPlaces::DRAWING, Kind::VectorWidth),
        ("text_size", "size", Box::new(tool_session(CommandId::Text)), SettingRoute::TextSize, EditPlaces::DRAWING, Kind::Setting),
        ("balloon_margin", text_balloon::BALLOON_MARGIN, Box::new(tool_session(CommandId::Balloon)), SettingRoute::BalloonMargin, EditPlaces::DRAWING, Kind::Setting),
        ("figure_pen", "size", Box::new(figure_pen_session), SettingRoute::FigurePen(expected_pen), EditPlaces::BRUSH, Kind::Brush { figure_outline: true }),
        ("correct_line", "size", Box::new(vector_tool_session(CommandId::CorrectLine)), SettingRoute::CorrectLine, EditPlaces::BRUSH, Kind::Setting),
        ("liquify", "liquify_amount", Box::new(tool_session(CommandId::Liquify)), SettingRoute::Liquify, EditPlaces::DRAWING, Kind::Liquify),
        ("drying_time", "drying_time", Box::new(|| { let mut s = session(Platform::Gtk); s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap(); s }), SettingRoute::DryingTime, EditPlaces::BRUSH, Kind::Setting),
        ("tonal", "tonal_tolerance", Box::new(tool_session(CommandId::TonalSelect)), SettingRoute::Tonal, EditPlaces::DRAWING, Kind::Setting),
        ("region_fill", "tolerance", Box::new(tool_session(CommandId::Fill)), SettingRoute::Region, EditPlaces::BRUSH, Kind::Setting),
        ("region_unfilled_size", "unfilled_size", Box::new(tool_session(CommandId::PaintUnfilled)), SettingRoute::Region, EditPlaces::SIZE, Kind::Setting),
        ("region_lasso_grain", "grain_depth", Box::new(tool_session(CommandId::LassoFill)), SettingRoute::Region, EditPlaces::BRUSH, Kind::Setting),
        ("region_gradient_grain", "grain_depth", Box::new(tool_session(CommandId::Gradient)), SettingRoute::Region, EditPlaces::BRUSH, Kind::Setting),
        ("selection_brush", "selection_brush_size", Box::new(tool_session(CommandId::SelectionBrush)), SettingRoute::SelectionBrush, EditPlaces::SIZE, Kind::Setting),
        ("selection", "selection_feather", Box::new(tool_session(CommandId::Select)), SettingRoute::Selection, EditPlaces::BRUSH, Kind::Setting),
        ("transform", "transform_scale", Box::new(|| session(Platform::Gtk)), SettingRoute::Transform, EditPlaces::DRAWING, Kind::Setting),
        ("figure", "figure_roundness", Box::new(tool_session(CommandId::Figure)), SettingRoute::Figure, EditPlaces::BRUSH, Kind::Setting),
        ("crop", "crop_angle", Box::new(tool_session(CommandId::Crop)), SettingRoute::Crop, EditPlaces::DRAWING, Kind::Setting),
        ("refine_edge", "size", Box::new(refine_edge_session), SettingRoute::RefineEdge, EditPlaces::DRAWING, Kind::Setting),
        ("refine_edge_size", crate::session::refine_edge::EDGE_SIZE, Box::new(refine_edge_session), SettingRoute::RefineEdge, EditPlaces::SIZE, Kind::Setting),
        ("refine_edge_drying_places", "drying_time", Box::new(refine_edge_session), SettingRoute::DryingTime, EditPlaces::DRAWING, Kind::Setting),
        ("guide_look", rulers::GUIDE_OPACITY, Box::new(|| session(Platform::Gtk)), SettingRoute::GuideLook, EditPlaces::DRAWING, Kind::Setting),
        ("ruler", "ruler_divisions", Box::new(|| session(Platform::Gtk)), SettingRoute::Ruler, EditPlaces::DRAWING, Kind::Setting),
        ("brush", "size", Box::new(|| session(Platform::Gtk)), SettingRoute::Brush, EditPlaces::SIZE, Kind::Brush { figure_outline: false }),
        ("brush_flow", "flow", Box::new(|| session(Platform::Gtk)), SettingRoute::Brush, EditPlaces::STRENGTH, Kind::Brush { figure_outline: false }),
        ("watercolor_strength", "watercolor_strength", Box::new(|| { let mut s = session(Platform::Gtk); s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap(); s }), SettingRoute::Brush, EditPlaces::STRENGTH, Kind::Brush { figure_outline: false }),
        ("liquify_strength", "strength", Box::new(tool_session(CommandId::Liquify)), SettingRoute::Brush, EditPlaces::STRENGTH, Kind::Brush { figure_outline: false }),
        ("region_opacity_brush", "opacity", Box::new(tool_session(CommandId::Fill)), SettingRoute::Brush, EditPlaces::BRUSH, Kind::Brush { figure_outline: false }),
    ];

    let mut seen = [false; 20];
    let cid = ContactId::new(1, std::num::NonZeroU64::new(1).unwrap());
    for (name, id, make, want_route, want_places, want_kind) in cases {
        let mut s = make();
        let route = s.setting_route(id);
        assert_eq!(route, want_route, "{name}: route");
        assert_eq!(s.setting_places_for(id, None), want_places, "{name}: places");
        seen[route_index(route)] = true;
        s.begin_setting_edit(ControlSurface::Toolbar, id.into(), cid, None, false, None, BarTap::default(), None).unwrap();
        let got_kind = match &s.controls.setting(cid).expect("active setting").kind {
            SettingEditKind::VectorWidth { .. } => Kind::VectorWidth,
            SettingEditKind::Liquify => Kind::Liquify,
            SettingEditKind::Brush(b) => Kind::Brush { figure_outline: b.figure_outline },
            SettingEditKind::LiveBrush { .. } => Kind::Brush { figure_outline: false },
            SettingEditKind::Setting { .. } => Kind::Setting,
        };
        assert_eq!(got_kind, want_kind, "{name}: kind");
    }
    assert!(seen.iter().all(|&hit| hit), "every SettingRoute variant covered: {seen:?}");

    {
        use crate::control_offers::StartDeps;
        let mut s = session(Platform::Gtk);
        assert_eq!(s.edit_action(&UiAction::SetBrushSize { value: 24.0 }).start, StartDeps::SIZE);
        assert_eq!(s.edit_action(&UiAction::SetBrushStrength { value: 0.5 }).start, StartDeps::STRENGTH);
        assert_eq!(s.edit_action(&UiAction::SetBrushOpacity { value: 0.5 }).start, StartDeps::BRUSH);

        s.pen(crate::session::test_support::event(&s, 1, PenPhase::Down, 1.0));
        s.pen(crate::session::test_support::event(&s, 2, PenPhase::Move, 1.0));
        s.pen(crate::session::test_support::event(&s, 3, PenPhase::Up, 1.0));
        for f in 1..20 { s.frame(f * 16_000_000, f * 16_000_000).unwrap(); }
        invoke(&mut s, CommandId::EditLastStroke);
        assert!(s.edit_last_stroke.enabled);
        assert_eq!(s.engine.live_edit_preset_id(), Some(s.state.brush.preset));
        let broad = EditPlaces::BRUSH.union(EditPlaces::DRAWING);
        assert_eq!(s.setting_places_for("size", None), broad, "real amendment takes BRUSH | DRAWING");
        assert_eq!(s.edit_action(&UiAction::SetBrushSize { value: 24.0 }).places, broad);
        assert_eq!(s.edit_action(&UiAction::SetBrushOpacity { value: 0.5 }).places, broad);
        assert_eq!(s.edit_action(&UiAction::SetBrushStrength { value: 0.5 }).places, broad);
    }

    let mut scrub = selected_outline_session();
    scrub.begin_vector_width_scrub(77);
    scrub.layer_interaction.tool = LayerCanvasTool::Paint;
    assert!(scrub.selected_vector_outline_width().is_none());
    assert_eq!(scrub.setting_route("size"), SettingRoute::OutlineWidth);
    assert_eq!(scrub.setting_places_for("size", None), EditPlaces::DRAWING);
    scrub.begin_setting_edit(ControlSurface::Toolbar, "size".into(), cid, None, false, None, BarTap::default(), None).unwrap();
    assert!(matches!(scrub.controls.setting(cid).unwrap().kind, SettingEditKind::VectorWidth { .. }));
}

#[test]
fn unoffered_brush_setting_down_refuses_before_editing_in_normal_and_live_modes() {
    use crate::control_offers::{BarTap, ContactId};
    use crate::session_gate::GateError;

    let cid = ContactId::new(1, std::num::NonZeroU64::new(1).unwrap());
    for live in [false, true] {
        let mut s = session(Platform::Gtk);
        let preset = s.state.brush.preset;
        s.dispatch(UiAction::SetBrushSize { value: 32.0 }).unwrap();
        if live {
            s.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
            invoke(&mut s, CommandId::EditLastStroke);
        }
        let stored_before = s.tools.brush(preset).unwrap().diameter;
        let shown_before = s.state.brush.diameter;
        assert!((stored_before - 32.0).abs() < 1e-3);
        assert!((shown_before - 32.0).abs() < 1e-3);

        invoke(&mut s, CommandId::Move);
        if live { s.edit_last_stroke.enabled = true; }
        let err = s.begin_setting_edit(ControlSurface::Toolbar, "size".into(), cid, Some(90.0), false, None, BarTap::default(), None).unwrap_err();
        assert!(matches!(err, GateError::Failed(ref msg) if msg == "This setting is not used by the selected tool"), "live={live}: {err:?}");
        assert!(s.controls.active_settings.is_empty(), "live={live}: no active setting left behind");
        assert!((s.tools.brush(preset).unwrap().diameter - stored_before).abs() < 1e-3, "live={live}: stored size unchanged");
        assert!((s.state.brush.diameter - shown_before).abs() < 1e-3, "live={live}: shown size unchanged");
        assert!((s.engine.configured_brush().diameter - shown_before).abs() < 1e-3, "live={live}: engine brush unchanged");
    }
}
