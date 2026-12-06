fn tool_panel_signature(view: &ToolPanelView) -> Vec<String> {
    let commands = |items: &[ToolPanelCommand]| items.iter().map(|i| format!("{:?}", i.command)).collect::<Vec<_>>().join(",");
    let entry = |n: &ToolPanelNumber| format!("{}:{:?}", n.setting.id, n.entry);
    let option = |o: &ToolOption| match o {
        ToolOption::Choice { id, segmented, columns, .. } => format!("{id}{}{}", if *segmented { "|seg" } else { "" }, columns.map_or(String::new(), |c| format!("|{c}col"))),
        ToolOption::Checklist { id, .. } => format!("{id}|checks"),
        ToolOption::Gradient(_) => "gradient".into(),
        other => format!("{other:?}"),
    };
    view.rows.iter().map(|row| match row {
        ToolPanelRow::Modes { items, .. } => format!("Modes {}", commands(items)),
        ToolPanelRow::SelectMenu { .. } => "SelectMenu".into(),
        ToolPanelRow::Sampler { source, size } => format!("Sampler {}/{}", source.as_ref().map_or(0, |c| c.items.len()), size.items.len()),
        ToolPanelRow::Option(o) => format!("Option {}", option(o)),
        ToolPanelRow::Heading { id, .. } => format!("Heading {id}"),
        ToolPanelRow::Number(n) => format!("Number {}", entry(n)),
        ToolPanelRow::Range { id, bounds, .. } => format!("Range {id} {}", bounds.iter().map(entry).collect::<Vec<_>>().join(",")),
        ToolPanelRow::Grid { choice, numbers } => format!("Grid {} {}", option(choice), numbers.iter().map(entry).collect::<Vec<_>>().join(",")),
        ToolPanelRow::Dropdown { id, items, .. } => format!("Dropdown {id} {}", commands(items)),
        ToolPanelRow::Check(c) => format!("Check {:?}", c.command),
        ToolPanelRow::Button(c) => format!("Button {:?}", c.command),
        ToolPanelRow::Buttons { row, items } => format!("Buttons {} {}", row.id(), commands(items)),
    }).collect()
}

fn assert_tool_panel_actions_are_scoped(view: &ToolPanelView) {
    let scoped = |action: &UiAction| matches!(action, UiAction::ToolbarEdit { context, .. } if *context == view.context);
    let items = |o: &ToolOption| match o {
        ToolOption::Choice { items, .. } | ToolOption::Checklist { items, .. } => items.iter().all(|i| scoped(&i.action)),
        _ => true,
    };
    for row in &view.rows {
        let ok = match row {
            ToolPanelRow::Modes { items, .. } | ToolPanelRow::Dropdown { items, .. } | ToolPanelRow::Buttons { items, .. } => items.iter().all(|i| scoped(&i.action)),
            ToolPanelRow::Check(c) | ToolPanelRow::Button(c) => scoped(&c.action),
            ToolPanelRow::Sampler { source, size } => source.iter().chain([size]).all(|c| c.items.iter().all(|i| scoped(&i.action))),
            ToolPanelRow::Option(o) => items(o),
            ToolPanelRow::Grid { choice, .. } => items(choice),
            _ => true,
        };
        assert!(ok, "{row:?}");
    }
    for number in view.numbers() {
        assert!(matches!(&number.reset, UiAction::ToolbarEdit { context, action } if *context == view.context
            && matches!(&**action, UiAction::ResetToolSetting { id } if id == number.setting.id)), "{number:?}");
    }
}

#[test]
fn tool_panel_declares_every_tool_row_in_host_order() {
    let table: [(&str, CommandId, &str); 11] = [
        ("pen", CommandId::Pen, "Number size:Slider | Number flow:Slider | Number hardness:Slider | Number smoothing_strength:Slider | Buttons brush EditBrush,ResetBrush"),
        ("clone", CommandId::Clone, "Number size:Slider | Number flow:Slider | Number hardness:Slider | Number smoothing_strength:Slider | Check CloneAligned | Dropdown selection-source SelectionReference,SelectionEditing | Check CloneFlipHorizontal | Check CloneFlipVertical | Button CloneResetOffset | Check CloneSourceArm | Buttons brush EditBrush,ResetBrush"),
        ("heal", CommandId::Heal, "Number size:Slider | Number flow:Slider | Number hardness:Slider | Number smoothing_strength:Slider | Check CloneAligned | Dropdown selection-source SelectionReference,SelectionEditing | Check CloneFlipHorizontal | Check CloneFlipVertical | Button CloneResetOffset | Check CloneSourceArm | Buttons brush EditBrush,ResetBrush"),
        ("eyedropper", CommandId::Eyedropper, "Sampler 2/5"),
        ("polygon", CommandId::PolygonSelect, "Modes SelectionNew,SelectionAdd,SelectionSubtract,SelectionIntersect | SelectMenu | Number selection_feather:Slider | Check SelectionAntialias | Check SelectionConstrainAngles | Button RemoveSelectionPoint | Buttons completion CompleteSelection,CancelSelection"),
        ("tonal", CommandId::TonalSelect, "Modes SelectionNew,SelectionAdd,SelectionSubtract,SelectionIntersect | Option tonal-tones|seg | Number tonal_softness:Inline | Number selection_feather:Inline"),
        ("fill", CommandId::Fill, "Option selection-source|seg | Option close-gaps|seg | Option region-edges|seg | Number grain_depth:Slider | Number tolerance:Slider | Number opacity:Slider | Check SmoothRegionEdges | Dropdown fill-scope FillConnected,FillEverywhere"),
        ("crop", CommandId::Crop, "Heading crop_width | Number crop_width:Slider | Number crop_height:Slider | Number crop_angle:Slider | Dropdown crop-ratio CropRatioFree,CropRatioOriginal,CropRatioSquare,CropRatioFourFive,CropRatioTwoThree,CropRatioFiveSeven,CropRatioSixteenNine | Button CropSwapOrientation | Button CropFitContent | Dropdown crop-overlay CropOverlayThirds,CropOverlayGrid,CropOverlayDiagonal,CropOverlayGolden | Check CropStraighten | Check CropDeleteCroppedPixels | Button ResetTransform | Buttons completion ApplyTransform,CancelTransform"),
        ("move", CommandId::Move, "Check MoveLeaveCopy | Check TransformSnapping"),
        ("transform", CommandId::ScaleRotate, "Modes TransformFree,TransformDistort,TransformWarp | Heading transform_x | Grid transform-reference|seg|3col transform_x:Spin,transform_y:Spin | Heading transform_width | Number transform_width:Slider | Number transform_height:Slider | Heading transform_angle | Number transform_angle:Slider | Heading transform_skew | Number transform_skew:Slider | Check TransformUniform | Check TransformSnapping | Buttons transform-flip TransformFlipHorizontal,TransformFlipVertical | Buttons transform-rotate TransformRotateLeft,TransformRotateRight | Dropdown transform-interpolation TransformNearest,TransformBilinear,TransformBicubic,TransformLanczos | Buttons completion ApplyTransform,CancelTransform"),
        ("gradient", CommandId::Gradient, "Option gradient-shape|seg | Option gradient | Number opacity:Slider | Number grain_depth:Slider"),
    ];
    let mut failures = Vec::new();
    for (name, command, expected) in table {
        let mut s = filled_selection_session();
        invoke(&mut s, command);
        s.frame(2, 2).unwrap();
        let view = s.state.tool_settings_panel();
        assert_tool_panel_actions_are_scoped(&view);
        let actual = tool_panel_signature(&view).join(" | ");
        if actual != expected { failures.push(format!("{name}: {actual}")); }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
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
