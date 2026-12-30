fn tool_panel_signature(view: &ToolPanelView) -> Vec<String> {
    let commands = |items: &[ToolPanelCommand]| items.iter().map(|i| format!("{:?}", i.command)).collect::<Vec<_>>().join(",");
    let entry = |n: &ToolPanelNumber| format!("{}:{:?}", n.setting.id, n.entry);
    let option = |o: &ToolOption| match o {
        ToolOption::Choice { id, segmented, columns, .. } => format!("{id}{}{}", if *segmented { "|seg" } else { "" }, columns.map_or(String::new(), |c| format!("|{c}col"))),
        ToolOption::Checklist { id, .. } => format!("{id}|checks"),
        ToolOption::Button { id, .. } => format!("{id}|btn"),
        ToolOption::Gradient(_) => "gradient".into(),
        other => format!("{other:?}"),
    };
    view.rows.iter().map(|row| match row {
        ToolPanelRow::Modes { items, .. } => format!("Modes {}", commands(items)),
        ToolPanelRow::SelectMenu { .. } => "SelectMenu".into(),
        ToolPanelRow::Sampler { source, size } => format!("Sampler {}/{}", source.as_ref().map_or(0, |c| c.items.len()), size.items.len()),
        ToolPanelRow::Option(o, _) => format!("Option {}", option(o)),
        ToolPanelRow::Heading { id, .. } => format!("Heading {id}"),
        ToolPanelRow::Number(n) => format!("Number {}", entry(n)),
        ToolPanelRow::Range { id, bounds, .. } => format!("Range {id} {}", bounds.iter().map(entry).collect::<Vec<_>>().join(",")),
        ToolPanelRow::Grid { choice, numbers } => format!("Grid {} {}", option(choice), numbers.iter().map(entry).collect::<Vec<_>>().join(",")),
        ToolPanelRow::Dropdown { id, items, .. } => format!("Dropdown {id} {}", commands(items)),
        ToolPanelRow::Segmented { id, items, .. } => format!("Segmented {id} {}", commands(items)),
        ToolPanelRow::Check(c) => format!("Check {:?}", c.command),
        ToolPanelRow::Button(c) => format!("Button {:?}", c.command),
        ToolPanelRow::Buttons { row, items } => format!("Buttons {} {}", row.id(), commands(items)),
    }).collect()
}

fn assert_tool_panel_actions_are_scoped(s: &mut UiSession<Recorder>, view: &ToolPanelView) {
    let controls = s.test_controls();
    let scoped = |action: &UiAction| controls.wrap_action(ControlSurface::ToolPanel, action.clone()).is_some();
    let items = |o: &ToolOption| match o {
        ToolOption::Choice { items, .. } | ToolOption::Checklist { items, .. } => items.iter().filter(|i| i.enabled).all(|i| scoped(&i.action)),
        ToolOption::Button { item, .. } => !item.enabled || scoped(&item.action),
        _ => true,
    };
    for row in &view.rows {
        let ok = match row {
            ToolPanelRow::Modes { items, .. } | ToolPanelRow::Dropdown { items, .. } | ToolPanelRow::Segmented { items, .. } | ToolPanelRow::Buttons { items, .. } => items.iter().filter(|i| i.enabled).all(|i| scoped(&i.action)),
            ToolPanelRow::Check(c) | ToolPanelRow::Button(c) => !c.enabled || scoped(&c.action),
            ToolPanelRow::Sampler { source, size } => source.iter().chain([size]).all(|c| c.items.iter().filter(|i| i.enabled).all(|i| scoped(&i.action))),
            ToolPanelRow::Option(o, _) => items(o),
            ToolPanelRow::Grid { choice, .. } => items(choice),
            _ => true,
        };
        assert!(ok, "{row:?}");
    }
    let resets = view.numbers().map(|number| &number.reset).chain(view.rows.iter().map(|row| match row {
        ToolPanelRow::Option(_, reset) | ToolPanelRow::Dropdown { reset, .. } | ToolPanelRow::Segmented { reset, .. } => reset,
        _ => &None,
    }));
    for reset in resets.flatten() {
        assert!(scoped(&reset.action), "{reset:?}");
    }
}

#[test]
fn tool_panel_declares_every_tool_row_in_host_order() {
    let table: [(&str, CommandId, &str); 11] = [
        ("pen", CommandId::Pen, "Number size:Slider | Number flow:Slider | Number smoothing_strength:Slider | Option anti_aliasing|seg | Heading taper | Option taper|seg | Heading thinnest_line | Number thinnest_line:Slider | Check EditLastStroke | Buttons brush ResetBrush,EditBrush"),
        ("clone", CommandId::Clone, "Number size:Slider | Number flow:Slider | Number hardness:Slider | Number smoothing_strength:Slider | Check CloneAligned | Dropdown selection-source SelectionReference,SelectionEditing | Check CloneFlipHorizontal | Check CloneFlipVertical | Button CloneResetOffset | Check CloneSourceArm | Check EditLastStroke | Buttons brush ResetBrush,EditBrush"),
        ("heal", CommandId::Heal, "Number size:Slider | Number flow:Slider | Number hardness:Slider | Number smoothing_strength:Slider | Check CloneAligned | Dropdown selection-source SelectionReference,SelectionEditing | Check CloneFlipHorizontal | Check CloneFlipVertical | Button CloneResetOffset | Check CloneSourceArm | Check EditLastStroke | Buttons brush ResetBrush,EditBrush"),
        ("eyedropper", CommandId::Eyedropper, "Sampler 2/5"),
        ("polygon", CommandId::PolygonSelect, "Modes SelectionNew,SelectionAdd,SelectionSubtract,SelectionIntersect | SelectMenu | Check SelectionSnap | Number selection_snap_distance:Slider | Number selection_feather:Slider | Check SelectionAntialias | Check SelectionConstrainAngles | Button RemoveSelectionPoint | Buttons completion CompleteSelection,CancelSelection"),
        ("tonal", CommandId::TonalSelect, "Modes SelectionNew,SelectionAdd,SelectionSubtract,SelectionIntersect | Option tonal-tones|seg | Number tonal_softness:Inline | Number selection_feather:Inline"),
        ("fill", CommandId::Fill, "Option selection-source|seg | Option close-gaps|seg | Option region-edges|seg | Number grain_depth:Slider | Number tolerance:Slider | Number opacity:Slider | Check SmoothRegionEdges | Dropdown fill-scope FillConnected,FillEverywhere"),
        ("crop", CommandId::Crop, "Heading crop_width | Number crop_width:Slider | Number crop_height:Slider | Number crop_angle:Slider | Dropdown crop-ratio CropRatioFree,CropRatioOriginal,CropRatioSquare,CropRatioFourFive,CropRatioTwoThree,CropRatioFiveSeven,CropRatioSixteenNine | Button CropSwapOrientation | Button CropFitContent | Dropdown crop-overlay CropOverlayThirds,CropOverlayGrid,CropOverlayDiagonal,CropOverlayGolden | Check CropStraighten | Check CropDeleteCroppedPixels | Button ResetTransform | Buttons completion ApplyTransform,CancelTransform"),
        ("move", CommandId::Move, "Check MoveLeaveCopy | Check TransformSnapping | Check ObjectAllLayers"),
        ("transform", CommandId::ScaleRotate, "Modes TransformFree,TransformDistort,TransformWarp | Heading transform_x | Grid transform-reference|seg|3col transform_x:Spin,transform_y:Spin | Heading transform_width | Number transform_width:Slider | Number transform_height:Slider | Heading transform_angle | Number transform_angle:Slider | Heading transform_skew | Number transform_skew:Slider | Check TransformUniform | Check TransformSnapping | Buttons transform-flip TransformFlipHorizontal,TransformFlipVertical | Buttons transform-rotate TransformRotateLeft,TransformRotateRight | Dropdown transform-interpolation TransformNearest,TransformBilinear,TransformBicubic,TransformLanczos | Buttons completion ApplyTransform,CancelTransform"),
        ("gradient", CommandId::Gradient, "Option gradient-shape|seg | Option gradient | Number opacity:Slider | Number grain_depth:Slider"),
    ];
    let mut failures = Vec::new();
    for (name, command, expected) in table {
        let mut s = filled_selection_session();
        invoke(&mut s, command);
        s.frame(2, 2).unwrap();
        let view = s.state.tool_settings_panel();
        assert_tool_panel_actions_are_scoped(&mut s, &view);
        let actual = tool_panel_signature(&view).join(" | ");
        if actual != expected { failures.push(format!("{name}: {actual}")); }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_tool_panel_shows_the_taper_lengths_for_every_type_that_has_them() {
    use crate::BrushSettingsAction::ShowInToolPanel;
    let gpen = DefaultBrushPreset::GPen as u32;
    let taper = |s: &UiSession<Recorder>| tool_panel_signature(&s.state.tool_settings_panel()).into_iter().filter(|row| row.starts_with("Number taper_") || row.starts_with("Option taper")).collect::<Vec<_>>();
    let whole = ["Option taper|seg", "Number taper_start:Slider", "Number taper_end:Slider"];
    for saved in [None, Some(vec!["taper".to_owned()]), Some(vec!["taper_end".to_owned()])] {
        let mut s = open_brush_settings(DefaultBrushPreset::GPen);
        if let Some(saved) = &saved { s.mutate_session(|m| m.tools.panel.insert(gpen, saved.clone())).unwrap(); }
        for (command, rows) in [(CommandId::TaperFixed, 3), (CommandId::TaperOff, 1), (CommandId::TaperProportional, 3), (CommandId::TaperAuto, 1)] {
            invoke(&mut s, command);
            assert_eq!(taper(&s), whole[..rows], "{saved:?} {command:?}");
        }
    }

    let mut s = open_brush_settings(DefaultBrushPreset::GPen);
    invoke(&mut s, CommandId::TaperFixed);
    let eyes = |s: &UiSession<Recorder>| {
        let page = s.state.brush_settings.as_ref().unwrap().group(crate::BrushSettingsSection::Smoothing).unwrap();
        page.choices.iter().filter(|choice| choice.id() == Some("taper")).map(|choice| choice.in_tool_panel)
            .chain(page.rows.iter().filter(|row| ["taper_start", "taper_end"].contains(&row.setting.id)).map(|row| row.in_tool_panel)).collect::<Vec<_>>()
    };
    assert!(main_page(&s).ends_with(&["taper", "taper_start", "taper_end"]), "{:?}", main_page(&s));
    for id in ["taper_start", "taper", "taper_end"] {
        assert_eq!(eyes(&s), [Some(true); 3], "{id}");
        edit_brush(&mut s, ShowInToolPanel { setting: id.into() });
        assert_eq!((taper(&s), eyes(&s)), (vec![], vec![Some(false); 3]), "{id} hides the whole Taper section");
        edit_brush(&mut s, ShowInToolPanel { setting: id.into() });
        assert_eq!(taper(&s), whole, "{id} shows the whole Taper section");
    }
}

#[test]
fn brush_settings_mark_the_taper_type_and_color_mixing_just_chosen() {
    for (preset, commands) in [(DefaultBrushPreset::GPen, tool_settings::TAPERS.map(|(_, command, _)| command)), (DefaultBrushPreset::MixingBrush, tool_settings::COLOR_MIXING_COMMANDS)] {
        let mut s = open_brush_settings(preset);
        for command in commands {
            invoke(&mut s, command);
            let action = UiAction::Invoke { command };
            let view = s.state.brush_settings.as_ref().unwrap();
            let marked: Vec<_> = view.sections.iter().flat_map(|group| &group.choices).filter_map(|choice| match &choice.option {
                ToolOption::Choice { items, .. } if items.iter().any(|item| item.action == action) => Some(items.iter().filter(|item| item.selected).map(|item| &item.action).collect::<Vec<_>>()),
                _ => None,
            }).collect();
            assert!(!marked.is_empty() && marked.iter().all(|marked| *marked == [&action]), "{command:?}: {marked:?}");
        }
    }
}

#[test]
fn tool_panel_marks_edit_brush_changed_except_for_working_settings() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::Pen);
    let edit = |s: &UiSession<Recorder>| s.state.tool_settings_panel().rows.iter().find_map(|row| match row {
        ToolPanelRow::Buttons { items, .. } => items.iter().find(|i| i.command == CommandId::EditBrush).map(|i| i.changed),
        _ => None,
    });
    assert_eq!(edit(&s), Some(false));
    s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 40. }).unwrap();
    assert_eq!(edit(&s), Some(false));
    s.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.2 }).unwrap();
    assert_eq!(edit(&s), Some(true));
}

#[test]
fn tool_panel_dots_settings_changed_from_the_brush_default_except_working_settings() {
    let mut s = session(Platform::Gtk);
    s.select_brush(DefaultBrushPreset::NaturalBlender as u32).unwrap();
    let number = |s: &UiSession<Recorder>, id: &str| s.state.tool_settings_panel().numbers().find(|n| n.setting.id == id).map(|n| n.reset.clone());
    let mixing = |s: &UiSession<Recorder>| s.state.tool_settings_panel().rows.into_iter().find_map(|row| match row {
        ToolPanelRow::Segmented { id: "color-mixing", reset, .. } => Some(reset),
        _ => None,
    });
    let panel = s.state.tool_settings_panel();
    let setting = panel.numbers().map(|n| n.setting.clone()).find(|f| !crate::tool_settings::is_working_setting(f.id)).unwrap();
    assert_eq!(number(&s, setting.id), Some(None));
    assert_eq!(mixing(&s), Some(None));
    for working in panel.numbers().filter(|n| crate::tool_settings::is_working_setting(n.setting.id)) {
        let id = working.setting.id;
        s.dispatch(UiAction::SetToolSetting { id: id.into(), value: (working.setting.value + working.setting.numeric.min as f32) * 0.5 }).unwrap();
        assert_eq!(number(&s, id), Some(None), "{id} never shows a changed dot");
    }
    let value = if setting.value > setting.numeric.min as f32 { (setting.value + setting.numeric.min as f32) * 0.5 } else { setting.numeric.soft_max as f32 };
    s.dispatch(UiAction::SetToolSetting { id: setting.id.into(), value }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::ColorMixClassic }).unwrap();
    let changed = number(&s, setting.id).flatten().expect("a changed setting shows a dot");
    assert!(changed.tooltip.starts_with("Default: "), "{}", changed.tooltip);
    let mix = mixing(&s).flatten().expect("changed Color mixing shows a dot");
    assert_eq!(mix.tooltip.as_ref(), "Default: Pigment (Kubelka–Munk). Click to reset.");
    s.dispatch(changed.action).unwrap();
    s.dispatch(mixing(&s).flatten().unwrap().action).unwrap();
    assert_eq!(number(&s, setting.id), Some(None), "the dot resets the setting");
    assert_eq!(mixing(&s), Some(None), "the dot resets the choice");
}

#[test]
fn tool_setting_options_groups_published_modes_gradient_reverse_and_single_bar_item() {
    let mut s = session(Platform::Gtk);
    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline } } }).unwrap();
    let rect_opts = s.state.tool_setting_options();
    assert!(rect_opts.iter().any(|o| matches!(o, ToolOption::Choice { id: "figure-mode", segmented: true, items, .. } if items.len() == 3)));
    assert!(rect_opts.iter().any(|o| matches!(o, ToolOption::Numeric(f) if f.id == "size")));
    assert!(rect_opts.iter().any(|o| matches!(o, ToolOption::Numeric(f) if f.id == "figure_corner_radius")));

    s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Line, paint: FigurePaint::Outline } } }).unwrap();
    let line_opts = s.state.tool_setting_options();
    assert!(!line_opts.iter().any(|o| matches!(o, ToolOption::Choice { id: "figure-mode", .. })));

    invoke(&mut s, CommandId::NewVectorLayer);
    invoke(&mut s, CommandId::Eraser);
    let eraser_opts = s.state.tool_setting_options();
    assert!(eraser_opts.iter().any(|o| matches!(o, ToolOption::Choice { id: "vector-eraser-mode", segmented: true, items, .. } if items.len() == 3)));

    invoke(&mut s, CommandId::Gradient);
    let grad_opts = s.state.tool_setting_options();
    let controls = grad_opts.iter().find_map(|o| match o { ToolOption::Gradient(p) => p.gradient.as_ref(), _ => None }).expect("gradient control");
    let reverse = controls.reverse_item(true);
    assert_eq!(reverse.icon, "flip-horizontal");
    assert_eq!(reverse.label.as_ref(), controls.reverse_label);
    let item = CanvasBarItem::from_item("gradient-reverse", reverse.clone(), true, false);
    assert!(item.dropdown().is_none());
    let view = CanvasBarView {
        context: CanvasBarContext { generation: 1, kind: CanvasBarKind::Picker },
        key: None, mode: BarMode::Standard, label: None, items: vec![item], entries: Vec::new(), completion: Vec::new(),
        resettable: false, placement: CanvasBarPlacement::BottomEdge, anchor: None,
    };
    let state = view.action(1, &reverse.action).expect("single ToolSetItem action resolves");
    assert!(state.enabled);
    assert_eq!(state.tooltip, controls.reverse_label);
}

#[test]
fn the_shown_select_menu_stays_bound_between_a_new_selection_and_its_frame() {
    let mut s = session(Platform::Gtk);
    invoke(&mut s, CommandId::RectangleSelect);
    let all = UiChange { revision: s.state.revision, regions: regions::ALL, ..Default::default() };
    let shown = UiSnapshot::from_state(&s.state, all, 0).publish_session(&mut s, all, 0);
    for (phase, at) in [(PenPhase::Down, [160., 180.]), (PenPhase::Up, [420., 250.])] {
        let mut pen = event(&s, 1, phase, 0.5);
        pen.surface_position = surface_at(&s, at);
        s.pen(pen);
    }
    assert_ne!(s.engine.document().working.generation, shown.document.layer_tools.working_generation);
    let quiet = UiChange { revision: s.state.revision, ..Default::default() };
    let published = shown.publish_session(&mut s, quiet, 0);
    assert!(published.tool_panel.rows.iter().any(|row| matches!(row, ToolPanelRow::SelectMenu { .. })));
    let menu = published.application_menu(crate::ApplicationMenu::Select).unwrap();
    control_offers::visit_enabled_menu_actions(&menu.sections, &mut |action| {
        assert!(published.controls.wrap_action(ControlSurface::ToolPanel, action.clone()).is_some(), "{action:?}");
    });
}

#[test]
fn a_brush_tapers_as_soon_as_pressure_changes_its_size() {
    use crate::BrushSettingsAction::ResetSetting;
    use layer_core::TaperMode;
    let needs_pressure = |preset: &DefaultBrushPreset| {
        let brush = crate::tools::defaults(*preset);
        tool_settings::taper_blocked(&brush).is_some() && tool_settings::supports(&brush, "size@pressure")
    };
    let mut tried = 0;
    for preset in DefaultBrushPreset::ALL.into_iter().filter(needs_pressure) {
        let mut s = open_brush_settings(preset);
        let set = |s: &mut UiSession<Recorder>, id: &str, value| { s.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap(); };
        let (stock, before) = (s.engine.configured_brush().taper, s.tools.overrides.clone());
        set(&mut s, "size@pressure", 0.5);
        if !layer_engine::can_taper(s.engine.configured_brush()) { continue; }
        tried += 1;
        invoke(&mut s, CommandId::TaperFixed);
        set(&mut s, "taper_start_widths", 3.0);
        set(&mut s, "taper_pointiness", 0.75);
        let taper = s.engine.configured_brush().taper;
        assert_eq!((taper.mode, taper.fixed_widths[0], taper.pointiness), (TaperMode::Fixed, 3.0, 0.75), "{preset:?}");
        for id in ["taper_start_widths", "taper_pointiness", "taper", "size@pressure"] { edit_brush(&mut s, ResetSetting { id: id.into() }); }
        assert_eq!((s.engine.configured_brush().taper, &s.tools.overrides), (stock, &before), "{preset:?}");
    }
    assert!(tried > 0);
}
